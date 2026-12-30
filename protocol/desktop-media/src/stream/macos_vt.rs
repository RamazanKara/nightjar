//! Direct VideoToolbox hardware decode path for macOS and iOS: Annex-B to AVCC/HVCC/AV1 framing,
//! parameter-set extraction, zero-reorder output queue (`depth <= 1`), pixel-format selection
//! (4:2:0 and 4:4:4, 8-bit and 10-bit), and the `VTDecompressionSession` FFI bridge.
//!
//! `NIGHTJAR_MACOS_VT_DIRECT=0` disables the direct VideoToolbox bridge and falls back to FFmpeg's
//! VideoToolbox decoder without restarting the session.

use std::sync::OnceLock;

use crate::native_decode::{Codec, SeiMetadata, framing::nal_units, hdr};

/// Environment switch to disable the direct VideoToolbox decode path (`=0`).
pub const VT_DIRECT_ENV: &str = "NIGHTJAR_MACOS_VT_DIRECT";

/// Whether the direct VideoToolbox path is enabled (`NIGHTJAR_MACOS_VT_DIRECT=0` disables it).
pub fn vt_direct_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| vt_direct_wanted(std::env::var(VT_DIRECT_ENV).ok().as_deref()))
}

/// Pure policy check for [`VT_DIRECT_ENV`].
pub fn vt_direct_wanted(setting: Option<&str>) -> bool {
    setting.map(str::trim) != Some("0")
}

/// Codec family handled by the direct VideoToolbox path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VtCodec {
    H264,
    Hevc,
    Av1,
}

impl VtCodec {
    /// Short lowercase codec name for logs and overlay labels.
    pub const fn label(self) -> &'static str {
        match self {
            Self::H264 => "h264",
            Self::Hevc => "hevc",
            Self::Av1 => "av1",
        }
    }
}

/// What VideoToolbox reports about the decoder behind a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VtAcceleration {
    /// Not reported: iOS and tvOS before 17, or the property could not be read.
    Unknown,
    Hardware,
    Software,
}

impl VtAcceleration {
    /// From the bridge's `NJVT_ACCELERATION_*` code (`macos_vt.m`); any other value is unknown.
    pub const fn from_code(code: i32) -> Self {
        match code {
            1 => Self::Hardware,
            2 => Self::Software,
            _ => Self::Unknown,
        }
    }

    /// Whether a session reporting this may be used. Only a reported software decoder is
    /// refused when hardware is required.
    pub const fn satisfies(self, require_hw: bool) -> bool {
        !(require_hw && matches!(self, Self::Software))
    }
}

/// Maps a Moonlight `VIDEO_FORMAT_*` bitmask to its direct VideoToolbox codec family,
/// returning `None` for PyroWave.
pub const fn codec_for_format(format: u32) -> Option<VtCodec> {
    if format & nightjar_core::sdp::VIDEO_FORMAT_MASK_PYROWAVE != 0 {
        None
    } else if format & nightjar_core::sdp::VIDEO_FORMAT_MASK_AV1 != 0 {
        Some(VtCodec::Av1)
    } else if format & nightjar_core::sdp::VIDEO_FORMAT_MASK_H265 != 0 {
        Some(VtCodec::Hevc)
    } else {
        Some(VtCodec::H264)
    }
}

/// Whether a stream may open the direct VideoToolbox decode path on macOS: enabled via
/// [`vt_direct_enabled`], hardware decoding requested (`!software_only`), and a format the
/// [`select_pixel_format`] table covers — 4:2:0 or native 4:4:4, 8-bit or 10-bit
/// H.264/HEVC/AV1. VideoToolbox delivers native 4:4:4 unpacked only, as biplanar
/// CVPixelBuffers (`444v`/`444f` 8-bit, `x444`/`xf44` 10-bit: full-resolution luma in
/// plane 0, full-resolution interleaved CbCr in plane 1), which the Metal biplanar
/// presenter in `src/metal/vt444_presenter.m` draws (see [`vt_present_route`]); an
/// HDR (PQ/HLG) 4:4:4 picture is refused by that presenter visibly and takes the
/// sticky FFmpeg fallback, exactly as a format VideoToolbox refuses at session
/// creation does — never a silent downconversion to 4:2:0. Packed 4:4:4
/// (`chroma_packing != 0`) and PyroWave stay excluded: packed host 4:4:4 is not a
/// plain CVPixelBuffer surface VideoToolbox can be asked for here (the VT rung has
/// never handled packing, for 4:2:0 either), and FFmpeg's packed path decodes it;
/// the pipeline says so once per stream.
pub const fn direct_eligible(
    format: u32,
    chroma_packing: u8,
    software_only: bool,
    direct_enabled: bool,
) -> Option<VtCodec> {
    if !direct_enabled || software_only || chroma_packing != 0 {
        return None;
    }
    codec_for_format(format)
}

/// Canonical parameter-set key extracted from an access unit when it carries complete
/// codec headers (SPS+PPS for H.264, VPS+SPS+PPS for HEVC, `av1C` for AV1). Returns
/// `None` for inter frames without headers.
pub fn parameter_set_key(codec: VtCodec, bitstream: &[u8]) -> Option<Vec<u8>> {
    match codec {
        VtCodec::H264 => {
            let sets = extract_h264_parameter_sets(bitstream);
            if !sets.is_complete() {
                return None;
            }
            let mut key = Vec::new();
            for unit in sets.sps.iter().chain(sets.pps.iter()) {
                key.extend_from_slice(&(unit.len() as u32).to_be_bytes());
                key.extend_from_slice(unit);
            }
            Some(key)
        }
        VtCodec::Hevc => {
            let sets = extract_hevc_parameter_sets(bitstream);
            if !sets.is_complete() {
                return None;
            }
            let mut key = Vec::new();
            for unit in sets
                .vps
                .iter()
                .chain(sets.sps.iter())
                .chain(sets.pps.iter())
            {
                key.extend_from_slice(&(unit.len() as u32).to_be_bytes());
                key.extend_from_slice(unit);
            }
            Some(key)
        }
        VtCodec::Av1 => extract_av1c_config(bitstream).map(|cfg| cfg.bytes),
    }
}

/// Per-buffer CoreVideo facts read from a decoded `CVPixelBufferRef` (`0` / `None`
/// indicates the attachment was absent and the caller should fall back to `VideoSetup`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VtColorInfo {
    pub color_space: i32,
    pub color_range: i32,
    pub color_trc: i32,
    pub ten_bit: Option<i32>,
    /// The buffer's actual pixel format (`OSType` FourCC,
    /// `CVPixelBufferGetPixelFormatType`), or `0` when absent.
    pub pixel_format: u32,
}

/// The parts of a Dolby Vision RPU the tone map takes, mirroring the Windows-only
/// `media::DolbyVision` the FFmpeg path builds from `AVDOVIMetadata`: the frame's peak in
/// nits (L1's maximum PQ, else the source display's maximum) and whether it is profile 5
/// (IPT pictures without an HDR10 base layer).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VtDolbyVision {
    /// The frame's peak in nits: L1's maximum PQ, else the source display's maximum.
    pub peak: Option<f32>,
    /// Profile 5: IPT pictures without an HDR10 base layer (FFmpeg's
    /// `ff_dovi_guess_profile_hevc`: RPU profile 0 with a full-range base layer).
    pub ipt: bool,
}

impl VtDolbyVision {
    /// From the RPU's profile and base-layer range, and its L1 and source maximum in 12-bit
    /// PQ, exactly as `media::DolbyVision::of` maps the FFmpeg-parsed values.
    pub fn of(
        vdr_rpu_profile: u8,
        full_range_base: u8,
        l1_max_pq: Option<u16>,
        source_max_pq: u16,
    ) -> Self {
        let nits = |pq: u16| (pq > 0).then(|| pq_to_nits(f64::from(pq.min(4095)) / 4095.0) as f32);
        Self {
            peak: l1_max_pq.and_then(nits).or_else(|| nits(source_max_pq)),
            ipt: vdr_rpu_profile == 0 && full_range_base != 0,
        }
    }
}

/// Nits of a PQ code value (SMPTE ST 2084), mirroring `stream::direct::pq_nits` so this
/// module stays free of the presenting stack.
fn pq_to_nits(code: f64) -> f64 {
    let p = code.clamp(0.0, 1.0).powf(1.0 / 78.84375);
    10000.0 * ((p - 0.8359375).max(0.0) / (18.8515625 - 18.6875 * p)).powf(1.0 / 0.1593017578125)
}

/// Thread-safe (`Send + Sync + Copy`) picture metadata for a direct VideoToolbox `CVPixelBuffer`,
/// convertible into [`crate::media::FrameInfo`] on the presenting thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VtFrameMeta {
    pub width: i32,
    pub height: i32,
    pub ten_bit: i32,
    pub pts: i64,
    pub color_space: i32,
    pub color_range: i32,
    pub color_trc: i32,
    /// CoreVideo pixel format (`OSType` FourCC, [`VtPixelFormat::fourcc`]) of this picture's
    /// buffer: the buffer's actual `CVPixelBufferGetPixelFormatType`, read by the ObjC bridge
    /// and stamped by the sink (which refuses a buffer whose actual format differs from the
    /// session-requested one — see [`vt_actual_format_matches`]). `0` is the legacy unknown
    /// value (presenters fall back to inferring NV12/P010 from `ten_bit`).
    pub pixel_format: u32,
    /// The picture's HDR10+ (ST 2094-40) scene peak in nits from its SEI message, as
    /// `media::Frame::hdr10_plus_peak` reports for FFmpeg pictures. `None` without HDR10+
    /// (SDR, static HDR10, or H.264/AV1, whose extraction is not implemented here).
    pub hdr10_plus_peak: Option<f32>,
    /// The picture's Dolby Vision RPU summary, as `media::Frame::dolby_vision` reports for
    /// FFmpeg pictures. `None` without an RPU (or a profile this extractor cannot walk).
    pub dolby_vision: Option<VtDolbyVision>,
}

impl VtFrameMeta {
    /// Builds metadata from coded pixel-buffer dimensions and the negotiated [`VideoSetup`].
    pub const fn from_setup(
        width: i32,
        height: i32,
        setup: &nightjar_core::session::VideoSetup,
        pts: i64,
    ) -> Self {
        let ten_bit = if setup.format & nightjar_core::sdp::VIDEO_FORMAT_MASK_10BIT != 0 {
            1
        } else {
            0
        };
        let color_space = match setup.color_space {
            nightjar_core::sdp::COLORSPACE_REC_601 => 5, // AVCOL_SPC_BT470BG
            nightjar_core::sdp::COLORSPACE_REC_2020 => 9, // AVCOL_SPC_BT2020_NCL
            _ => 1,                                      // AVCOL_SPC_BT709
        };
        let color_range = if setup.color_range == nightjar_core::sdp::COLOR_RANGE_FULL {
            2 // AVCOL_RANGE_JPEG
        } else {
            1 // AVCOL_RANGE_MPEG
        };
        // BT.2020 with 10 bits says nothing about the transfer: HDR10 pictures signal PQ in
        // their bitstream (or the session negotiated HDR, which the presenter reads), and
        // 10-bit SDR BT.2020 must not be dressed as PQ. Unspecified (0) keeps both apart;
        // the presenter derives PQ from the negotiated HDR for HDR10 without a VUI transfer.
        let color_trc =
            if setup.color_space == nightjar_core::sdp::COLORSPACE_REC_2020 && ten_bit != 0 {
                0 // unspecified
            } else {
                1 // AVCOL_TRC_BT709
            };
        let full_range = setup.color_range == nightjar_core::sdp::COLOR_RANGE_FULL;
        let yuv444 = setup.format & nightjar_core::sdp::VIDEO_FORMAT_MASK_YUV444 != 0;
        Self {
            width,
            height,
            ten_bit,
            pts,
            color_space,
            color_range,
            color_trc,
            pixel_format: select_pixel_format(ten_bit != 0, yuv444, full_range).fourcc(),
            hdr10_plus_peak: None,
            dolby_vision: None,
        }
    }

    /// Builds metadata preferring per-frame CoreVideo buffer attachments (`color`) and falling back
    /// to [`VideoSetup`] only for fields absent from the decoded pixel buffer.
    pub const fn from_buffer_or_setup(
        width: i32,
        height: i32,
        color: VtColorInfo,
        setup: &nightjar_core::session::VideoSetup,
        pts: i64,
    ) -> Self {
        let fallback = Self::from_setup(width, height, setup, pts);
        let ten_bit = match color.ten_bit {
            Some(v) => v,
            None => fallback.ten_bit,
        };
        let color_space = if color.color_space > 0 {
            color.color_space
        } else {
            fallback.color_space
        };
        let color_range = if color.color_range > 0 {
            color.color_range
        } else {
            fallback.color_range
        };
        let color_trc = if color.color_trc > 0 {
            color.color_trc
        } else {
            fallback.color_trc
        };
        Self {
            width,
            height,
            ten_bit,
            pts,
            color_space,
            color_range,
            color_trc,
            // The buffer's actual format when the bridge reported one; the
            // session-requested fallback otherwise.
            pixel_format: if color.pixel_format != 0 {
                color.pixel_format
            } else {
                fallback.pixel_format
            },
            hdr10_plus_peak: None,
            dolby_vision: None,
        }
    }

    /// Converts into the presenter's [`crate::media::FrameInfo`].
    pub const fn to_frame_info(self) -> crate::media::FrameInfo {
        crate::media::FrameInfo {
            width: self.width,
            height: self.height,
            kind: crate::media::FRAME_VIDEOTOOLBOX,
            ten_bit: self.ten_bit,
            pts: self.pts,
            data: [std::ptr::null_mut(); 3],
            linesize: [0; 3],
            color_space: self.color_space,
            color_range: self.color_range,
            color_trc: self.color_trc,
            centred_chroma: false,
        }
    }
}

/// CoreVideo pixel format (`OSType` FourCC) requested from `VTDecompressionSession`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VtPixelFormat {
    /// `kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange` (`'420v'`).
    Nv12Video,
    /// `kCVPixelFormatType_420YpCbCr8BiPlanarFullRange` (`'420f'`).
    Nv12Full,
    /// `kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange` (`'x420'`).
    P010Video,
    /// `kCVPixelFormatType_420YpCbCr10BiPlanarFullRange` (`'xf20'`).
    P010Full,
    /// `kCVPixelFormatType_444YpCbCr8BiPlanarVideoRange` (`'444v'`).
    Yuv444_8Video,
    /// `kCVPixelFormatType_444YpCbCr8BiPlanarFullRange` (`'444f'`).
    Yuv444_8Full,
    /// `kCVPixelFormatType_444YpCbCr10BiPlanarVideoRange` (`'x444'`).
    Yuv444_10Video,
    /// `kCVPixelFormatType_444YpCbCr10BiPlanarFullRange` (`'xf44'`).
    Yuv444_10Full,
}

impl VtPixelFormat {
    /// Four-character CoreVideo `OSType` code passed to `kCVPixelBufferPixelFormatTypeKey`.
    pub const fn fourcc(self) -> u32 {
        match self {
            Self::Nv12Video => u32::from_be_bytes(*b"420v"),
            Self::Nv12Full => u32::from_be_bytes(*b"420f"),
            Self::P010Video => u32::from_be_bytes(*b"x420"),
            Self::P010Full => u32::from_be_bytes(*b"xf20"),
            Self::Yuv444_8Video => u32::from_be_bytes(*b"444v"),
            Self::Yuv444_8Full => u32::from_be_bytes(*b"444f"),
            Self::Yuv444_10Video => u32::from_be_bytes(*b"x444"),
            Self::Yuv444_10Full => u32::from_be_bytes(*b"xf44"),
        }
    }

    /// The format with this CoreVideo `OSType` FourCC, or `None` for an unknown value
    /// (including the legacy `0` in [`VtFrameMeta::pixel_format`]).
    pub const fn from_fourcc(fourcc: u32) -> Option<Self> {
        if fourcc == Self::Nv12Video.fourcc() {
            Some(Self::Nv12Video)
        } else if fourcc == Self::Nv12Full.fourcc() {
            Some(Self::Nv12Full)
        } else if fourcc == Self::P010Video.fourcc() {
            Some(Self::P010Video)
        } else if fourcc == Self::P010Full.fourcc() {
            Some(Self::P010Full)
        } else if fourcc == Self::Yuv444_8Video.fourcc() {
            Some(Self::Yuv444_8Video)
        } else if fourcc == Self::Yuv444_8Full.fourcc() {
            Some(Self::Yuv444_8Full)
        } else if fourcc == Self::Yuv444_10Video.fourcc() {
            Some(Self::Yuv444_10Video)
        } else if fourcc == Self::Yuv444_10Full.fourcc() {
            Some(Self::Yuv444_10Full)
        } else {
            None
        }
    }

    /// Whether the surface carries 10-bit components.
    pub const fn is_ten_bit(self) -> bool {
        matches!(
            self,
            Self::P010Video | Self::P010Full | Self::Yuv444_10Video | Self::Yuv444_10Full
        )
    }

    /// Whether the surface carries 4:4:4 chroma subsampling.
    pub const fn is_yuv444(self) -> bool {
        matches!(
            self,
            Self::Yuv444_8Video | Self::Yuv444_8Full | Self::Yuv444_10Video | Self::Yuv444_10Full
        )
    }
}

/// Selects the CoreVideo pixel format matching the negotiated bit depth, chroma subsampling,
/// and color range.
pub const fn select_pixel_format(ten_bit: bool, yuv444: bool, full_range: bool) -> VtPixelFormat {
    match (yuv444, ten_bit, full_range) {
        (false, false, false) => VtPixelFormat::Nv12Video,
        (false, false, true) => VtPixelFormat::Nv12Full,
        (false, true, false) => VtPixelFormat::P010Video,
        (false, true, true) => VtPixelFormat::P010Full,
        (true, false, false) => VtPixelFormat::Yuv444_8Video,
        (true, false, true) => VtPixelFormat::Yuv444_8Full,
        (true, true, false) => VtPixelFormat::Yuv444_10Video,
        (true, true, true) => VtPixelFormat::Yuv444_10Full,
    }
}

/// Whether a decoded buffer's actual pixel format (`CVPixelBufferGetPixelFormatType` FourCC)
/// is exactly the format the session was created with. `0` (absent/unknown) never matches: a
/// buffer whose actual format differs from the requested one must be refused (visible
/// fallback), never presented under the requested format's interpretation.
pub const fn vt_actual_format_matches(requested: VtPixelFormat, actual_fourcc: u32) -> bool {
    actual_fourcc != 0 && actual_fourcc == requested.fourcc()
}

/// AVCOL_TRC_SMPTE2084 (PQ) and AVCOL_TRC_ARIB_STD_B67 (HLG), as FFmpeg reports them in
/// [`VtFrameMeta::color_trc`] (the ObjC bridge maps the same values in `macos_vt.m`).
const VT_TRC_PQ: i32 = 16;
const VT_TRC_HLG: i32 = 18;

/// Whether an AV1 session is told the stream's `color` (CICP primaries, transfer, matrix): an HDR
/// one everywhere, an SDR one on iPhone Duo (`foldable`) alone, where it was tried.
pub const fn tells_av1_color(color: [u8; 3], foldable: bool) -> bool {
    foldable || matches!(color[1] as i32, VT_TRC_PQ | VT_TRC_HLG)
}

/// How the presenter shows one direct VideoToolbox picture, decided from the buffer's own
/// stored format ([`VtFrameMeta::pixel_format`]), transfer and renderer kind: the SDL
/// texture wrap every 4:2:0 picture takes, the Metal biplanar presenter an SDR native
/// 4:4:4 picture takes on the `"metal"` renderer, the plane-shader presenter a native
/// 4:4:4 picture takes on the `"gpu"` renderer (the renderer a 4:4:4 stream is given:
/// its FFmpeg/software fallback presents through the plane shader there, so switching
/// it to `"metal"` for VideoToolbox would break that fallback), or a visible refusal
/// of an HDR 4:4:4 picture on the `"metal"` renderer (its kernel converts SDR only,
/// like MetalFX's; FFmpeg then decodes the stream stickily). Pure, so the matrix tests
/// on any host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VtPresentRoute {
    /// SDL wraps the CVPixelBuffer itself (NV12/P010, or the legacy inference from the
    /// bit depth when the meta carries no format): the 4:2:0 route, unchanged. Needs
    /// the `"metal"` renderer.
    SdlWrap,
    /// A native 4:4:4 biplanar picture shown as SDR on the `"metal"` renderer: the
    /// Metal presenter (`src/metal/vt444_presenter.m`) converts its two planes through
    /// `CVMetalTextureCache` into an IOSurface the same SDL wrap then textures.
    MetalBiplanar444,
    /// A native 4:4:4 biplanar picture on the `"gpu"` renderer, any transfer: its
    /// locked planes go through the plane shader (`PlanesPass`, flag 256), which
    /// already converts HDR/HLG as it does for software-decoded 4:4:4.
    GpuPlanes444,
    /// A native 4:4:4 picture shown as HDR (PQ or HLG transfer, or an HDR session
    /// without one) on the `"metal"` renderer: refused visibly instead of being drawn
    /// through the SDR kernel.
    RefuseHdr444,
}

/// The [`VtPresentRoute`] for a picture with this buffer FourCC and transfer, shown as
/// HDR or not, on the `"gpu"` renderer or not. Only a known native 4:4:4 FourCC
/// (`444v`/`444f`/`x444`/`xf44`) leaves the SDL wrap; the legacy unknown (`0`) and
/// every 4:2:0 format stay on it.
pub const fn vt_present_route(
    pixel_format: u32,
    color_trc: i32,
    hdr_shown: bool,
    gpu_renderer: bool,
) -> VtPresentRoute {
    match VtPixelFormat::from_fourcc(pixel_format) {
        Some(format) if format.is_yuv444() => {
            if gpu_renderer {
                VtPresentRoute::GpuPlanes444
            } else if hdr_shown || color_trc == VT_TRC_PQ || color_trc == VT_TRC_HLG {
                VtPresentRoute::RefuseHdr444
            } else {
                VtPresentRoute::MetalBiplanar444
            }
        }
        _ => VtPresentRoute::SdlWrap,
    }
}

/// Whether the direct VideoToolbox rung may open on this renderer for a stream of
/// `format`: the `"metal"` renderer admits every format its presenters cover
/// ([`direct_eligible`] decides the rest), and the `"gpu"` renderer admits native
/// 4:4:4 only — its presenter there is the plane shader, while a 4:2:0 picture has
/// no route on it (SDL wraps CVPixelBuffers only on `"metal"`). Renderer selection
/// is unchanged: a 4:4:4 stream keeps the `"gpu"` renderer its FFmpeg/software
/// fallback needs, and a 4:2:0 stream keeps `"metal"`.
pub const fn vt_rung_admits(metal_renderer: bool, gpu_renderer: bool, format: u32) -> bool {
    metal_renderer || (gpu_renderer && format & nightjar_core::sdp::VIDEO_FORMAT_MASK_YUV444 != 0)
}

/// The conversion constants of the Metal biplanar presenter's kernel for `meta`'s colour
/// description, in the layout `vt444_presenter.m` reads: luma offset and scale, chroma
/// offset and scale, then the four YCbCr-to-RGB coefficients (Cr to R, Cb to G, Cr to G,
/// Cb to B). The same formula as MetalFX's conversion (`stream::metalfx`), single-sourced
/// here for the 4:4:4 presenter: plane extent never enters it, because both planes are
/// sampled at the same normalized position — full-size chroma for 4:4:4, half-size for
/// 4:2:0 — and 10-bit samples sit in the high ten bits of the 16-bit plane texture, as
/// P010's do. SDR only, matching [`VtPresentRoute::RefuseHdr444`].
pub fn vt444_kernel_parameters(meta: &VtFrameMeta) -> [f32; 8] {
    let (kr, kb) = match meta.color_space {
        5 | 6 => (0.299, 0.114),
        9 | 10 => (0.2627, 0.0593),
        _ => (0.2126, 0.0722),
    };
    let kg = 1.0 - kr - kb;
    let unit = if meta.ten_bit != 0 {
        64.0 / 65535.0
    } else {
        1.0 / 255.0
    };
    let scale = if meta.ten_bit != 0 { 4.0 } else { 1.0 };
    let (offset, yscale, cscale) = if meta.color_range == 2 {
        (
            0.0,
            1.0 / ((256.0 * scale - 1.0) * unit),
            1.0 / ((256.0 * scale - 1.0) * unit),
        )
    } else {
        (
            16.0 * scale * unit,
            1.0 / (219.0 * scale * unit),
            1.0 / (224.0 * scale * unit),
        )
    };
    [
        offset,
        yscale,
        128.0 * scale * unit,
        cscale,
        2.0 * (1.0 - kr),
        -2.0 * kb * (1.0 - kb) / kg,
        -2.0 * kr * (1.0 - kr) / kg,
        2.0 * (1.0 - kb),
    ]
}

/// Whether `color_space` (`AVCOL_SPC_*` in [`VtFrameMeta::color_space`]) carries BT.2020
/// primaries (`AVCOL_SPC_BT2020_NCL = 9` or `AVCOL_SPC_BT2020_CL = 10`) so the Metal
/// biplanar 4:4:4 presenter inverts the BT.2020 10-bit OETF and converts primaries to sRGB.
pub const fn vt444_is_bt2020(color_space: i32) -> bool {
    matches!(color_space, 9 | 10)
}

/// One NAL unit slice extracted from an Annex-B bitstream (start code stripped).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnnexBUnit<'a> {
    pub payload: &'a [u8],
}

/// Splits an Annex-B H.264/HEVC bitstream (`0x000001` or `0x00000001` start codes) into raw NAL
/// payloads with start codes stripped and empty units ignored.
pub fn split_annex_b(bitstream: &[u8]) -> Vec<AnnexBUnit<'_>> {
    nal_units(bitstream)
        .map(|unit| AnnexBUnit {
            payload: unit.payload,
        })
        .collect()
}

/// Extracted H.264 parameter sets (`SPS` = NAL type 7, `PPS` = NAL type 8).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct H264ParameterSets {
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
}

impl H264ParameterSets {
    /// Whether both SPS and PPS are present so a `CMVideoFormatDescription` can be created.
    pub fn is_complete(&self) -> bool {
        !self.sps.is_empty() && !self.pps.is_empty()
    }
}

/// Extracts H.264 SPS (7) and PPS (8) NAL units from an Annex-B access unit.
pub fn extract_h264_parameter_sets(bitstream: &[u8]) -> H264ParameterSets {
    let mut sets = H264ParameterSets::default();
    for unit in nal_units(bitstream) {
        match unit.payload[0] & 0x1F {
            7 => sets.sps.push(unit.payload.to_vec()),
            8 => sets.pps.push(unit.payload.to_vec()),
            _ => {}
        }
    }
    sets
}

/// Extracted HEVC parameter sets (`VPS` = 32, `SPS` = 33, `PPS` = 34).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HevcParameterSets {
    pub vps: Vec<Vec<u8>>,
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
}

impl HevcParameterSets {
    /// Whether VPS, SPS, and PPS are all present for `CMVideoFormatDescriptionCreateFromHEVCParameterSets`.
    pub fn is_complete(&self) -> bool {
        !self.vps.is_empty() && !self.sps.is_empty() && !self.pps.is_empty()
    }
}

/// Extracts HEVC VPS (32), SPS (33), and PPS (34) NAL units from an Annex-B access unit.
pub fn extract_hevc_parameter_sets(bitstream: &[u8]) -> HevcParameterSets {
    let mut sets = HevcParameterSets::default();
    for unit in nal_units(bitstream) {
        let nal_type = (unit.payload[0] >> 1) & 0x3F;
        match nal_type {
            32 => sets.vps.push(unit.payload.to_vec()),
            33 => sets.sps.push(unit.payload.to_vec()),
            34 => sets.pps.push(unit.payload.to_vec()),
            _ => {}
        }
    }
    sets
}

/// Converts an Annex-B H.264 or HEVC access unit into 4-byte big-endian length-prefixed AVCC/HVCC
/// sample data inside the caller's reusable `out` scratch buffer, returning `Ok(false)` when the
/// access unit contained only stripped parameter sets / AUDs.
pub fn annex_b_to_length_prefixed_au_into(
    codec: VtCodec,
    bitstream: &[u8],
    strip_param_sets: bool,
    out: &mut Vec<u8>,
) -> Result<bool, &'static str> {
    frame_annex_b(codec, bitstream, strip_param_sets, out, None)
}

/// Read dynamic metadata while framing the sample for VideoToolbox. Standalone
/// framing callers can omit it.
fn frame_annex_b(
    codec: VtCodec,
    bitstream: &[u8],
    strip_param_sets: bool,
    out: &mut Vec<u8>,
    mut sei: Option<&mut SeiMetadata>,
) -> Result<bool, &'static str> {
    if codec == VtCodec::Av1 {
        return Err("AV1 uses raw OBU framing rather than 4-byte length-prefixed NAL units");
    }
    out.clear();
    out.reserve(bitstream.len());
    let mut saw_unit = false;
    for unit in nal_units(bitstream) {
        saw_unit = true;
        let payload = unit.payload;
        let is_param = match codec {
            VtCodec::H264 => matches!(payload[0] & 0x1F, 7..=9),
            VtCodec::Hevc => {
                if let Some(metadata) = sei.as_deref_mut() {
                    metadata.observe_hevc(payload);
                }
                matches!((payload[0] >> 1) & 0x3F, 32..=35)
            }
            VtCodec::Av1 => unreachable!(),
        };
        if strip_param_sets && is_param {
            continue;
        }
        let len = u32::try_from(payload.len()).map_err(|_| "NAL unit exceeds u32::MAX bytes")?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(payload);
    }
    if !saw_unit {
        return Err("no Annex-B NAL start codes in access unit");
    }
    Ok(!out.is_empty())
}

/// Converts an Annex-B H.264 or HEVC access unit into 4-byte big-endian length-prefixed AVCC/HVCC
/// sample data, returning `Ok(None)` when the access unit contained only stripped parameter sets /
/// AUDs so callers can update `CMVideoFormatDescription` without flagging a decode error.
pub fn annex_b_to_length_prefixed_au(
    codec: VtCodec,
    bitstream: &[u8],
    strip_param_sets: bool,
) -> Result<Option<Vec<u8>>, &'static str> {
    let mut out = Vec::new();
    if annex_b_to_length_prefixed_au_into(codec, bitstream, strip_param_sets, &mut out)? {
        Ok(Some(out))
    } else {
        Ok(None)
    }
}

/// Converts an Annex-B H.264 or HEVC access unit into 4-byte big-endian length-prefixed AVCC/HVCC
/// sample data, stripping in-band parameter sets and AUDs when `strip_param_sets` is
/// set so `VTDecompressionSessionDecodeFrame` sees clean VCL slices.
pub fn annex_b_to_length_prefixed(
    codec: VtCodec,
    bitstream: &[u8],
    strip_param_sets: bool,
) -> Result<Vec<u8>, &'static str> {
    annex_b_to_length_prefixed_au(codec, bitstream, strip_param_sets)?
        .ok_or("access unit contained only stripped parameter sets")
}

/// Per-frame dynamic HDR metadata extracted from an access unit before VideoToolbox submission:
/// the HDR10+ scene peak and the Dolby Vision summary, mirroring what the FFmpeg path reads
/// from frame side data (`media::Frame::hdr10_plus_peak` / `dolby_vision`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VtDynamicMetadata {
    pub hdr10_plus_peak: Option<f32>,
    pub dolby_vision: Option<VtDolbyVision>,
}

impl From<SeiMetadata> for VtDynamicMetadata {
    fn from(sei: SeiMetadata) -> Self {
        Self {
            hdr10_plus_peak: sei.hdr10_plus_peak,
            dolby_vision: sei.dolby_vision.map(|dv| {
                VtDolbyVision::of(
                    dv.vdr_rpu_profile,
                    u8::from(dv.bl_video_full_range_flag),
                    dv.l1_max_pq,
                    dv.source_max_pq,
                )
            }),
        }
    }
}

/// Standalone HEVC metadata query. Live submissions fold this into sample framing.
pub fn extract_dynamic_metadata(codec: VtCodec, bitstream: &[u8]) -> VtDynamicMetadata {
    match codec {
        VtCodec::Hevc => hdr::sei_metadata(Codec::Hevc, bitstream).into(),
        _ => VtDynamicMetadata::default(),
    }
}

/// CoreMedia copies these bytes during submission. AV1 usually needs only a
/// borrowed slice, while H.264 and HEVC need their start codes rewritten.
pub(super) fn prepare_sample<'a>(
    codec: VtCodec,
    bitstream: &'a [u8],
    scratch: &'a mut Vec<u8>,
) -> Result<(&'a [u8], VtDynamicMetadata), &'static str> {
    if codec == VtCodec::Av1 {
        let bytes = av1_sample(bitstream, scratch).unwrap_or(scratch);
        return Ok((bytes, VtDynamicMetadata::default()));
    }
    let mut sei = SeiMetadata::default();
    frame_annex_b(codec, bitstream, true, scratch, Some(&mut sei))?;
    Ok((scratch, sei.into()))
}

/// Strips `OBU_TEMPORAL_DELIMITER` (`obu_type == 2`) OBUs from an AV1 temporal unit into a
/// reusable `out` scratch buffer before wrapping in a CoreMedia `CMSampleBuffer`.
pub fn strip_av1_temporal_delimiters_into(obu_stream: &[u8], out: &mut Vec<u8>) {
    if let Some(bytes) = av1_sample(obu_stream, out) {
        out.clear();
        out.extend_from_slice(bytes);
    }
}

/// Return a borrowed sample when contiguous. Only delimiters between payloads
/// require gathering into `out` (None). Malformed streams pass through intact.
fn av1_sample<'a>(stream: &'a [u8], out: &mut Vec<u8>) -> Option<&'a [u8]> {
    out.clear();
    let mut run = stream.len()..stream.len();
    let mut offset = 0;
    while offset < stream.len() {
        let header = stream[offset];
        let mut cursor = offset + 1 + usize::from(header & 0x04 != 0);
        if header & 0x80 != 0 || cursor > stream.len() {
            return Some(stream);
        }
        let end = if header & 0x02 != 0 {
            let Some((len, used)) = read_leb128(&stream[cursor..]) else {
                return Some(stream);
            };
            cursor += used;
            let Some(end) = cursor.checked_add(len).filter(|&end| end <= stream.len()) else {
                return Some(stream);
            };
            end
        } else {
            stream.len()
        };
        if (header >> 3) & 0x0F != 2 {
            if run.end == offset {
                run.end = end;
            } else {
                // Only commit the previous run once another payload follows.
                // Leading and trailing delimiters need no copy.
                out.extend_from_slice(&stream[run]);
                run = offset..end;
            }
        }
        offset = end;
    }
    if out.is_empty() {
        Some(&stream[run])
    } else {
        out.extend_from_slice(&stream[run]);
        None
    }
}

/// Strips `OBU_TEMPORAL_DELIMITER` (`obu_type == 2`) OBUs from an AV1 temporal unit before
/// wrapping it in a CoreMedia `CMSampleBuffer` (per AV1 ISO BMFF / CoreMedia sample rules).
pub fn strip_av1_temporal_delimiters(obu_stream: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    strip_av1_temporal_delimiters_into(obu_stream, &mut out);
    out
}

/// Minimal ISO BMFF `av1C` codec configuration record built from an AV1 temporal unit's Sequence
/// Header OBU (`obu_type == 1`), used to construct `CMVideoFormatDescription` for `'av01'`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Av1ConfigRecord {
    pub seq_profile: u8,
    pub seq_level_idx_0: u8,
    pub seq_tier_0: u8,
    pub max_frame_width: u32,
    pub max_frame_height: u32,
    pub high_bitdepth: bool,
    pub twelve_bit: bool,
    pub monochrome: bool,
    pub chroma_subsampling_x: bool,
    pub chroma_subsampling_y: bool,
    pub chroma_sample_position: u8,
    /// The header's colour primaries, transfer and matrix (CICP codes; 2 where it names none).
    pub color: [u8; 3],
    pub bytes: Vec<u8>,
}

/// Reads an unsigned LEB128 integer from `data` (at most 8 bytes, per AV1 spec §4.10.5).
fn read_leb128(data: &[u8]) -> Option<(usize, usize)> {
    let mut value: u64 = 0;
    for (i, &byte) in data.iter().take(8).enumerate() {
        value |= u64::from(byte & 0x7F) << (i * 7);
        if byte & 0x80 == 0 {
            return usize::try_from(value).ok().map(|v| (v, i + 1));
        }
    }
    None
}

/// MSB-first bounds-checked bit reader for AV1 Sequence Header OBUs (§5.5.1 / §5.5.2).
struct BitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { data, bit_pos: 0 }
    }

    fn read_bit(&mut self) -> Option<bool> {
        let byte_idx = self.bit_pos / 8;
        let byte = *self.data.get(byte_idx)?;
        let shift = 7 - (self.bit_pos % 8);
        self.bit_pos += 1;
        Some(((byte >> shift) & 1) != 0)
    }

    fn read_bits(&mut self, count: usize) -> Option<u32> {
        debug_assert!(count <= 32);
        let mut value = 0u32;
        for _ in 0..count {
            value = (value << 1) | u32::from(self.read_bit()?);
        }
        Some(value)
    }

    fn skip_bits(&mut self, count: usize) -> Option<()> {
        let end = self.bit_pos.checked_add(count)?;
        if end > self.data.len().saturating_mul(8) {
            return None;
        }
        self.bit_pos = end;
        Some(())
    }

    /// Reads an AV1 unsigned variable-length code `uvlc()` (§4.10.3).
    fn read_uvlc(&mut self) -> Option<u32> {
        let mut leading_zeros = 0usize;
        while !self.read_bit()? {
            leading_zeros += 1;
        }
        if leading_zeros >= 32 {
            return Some(u32::MAX);
        }
        let value = self.read_bits(leading_zeros)?;
        Some(value.wrapping_add((1u32 << leading_zeros) - 1))
    }
}

struct ParsedSeqHeader {
    seq_profile: u8,
    seq_level_idx_0: u8,
    seq_tier_0: u8,
    max_frame_width: u32,
    max_frame_height: u32,
    high_bitdepth: bool,
    twelve_bit: bool,
    monochrome: bool,
    chroma_subsampling_x: bool,
    chroma_subsampling_y: bool,
    chroma_sample_position: u8,
    color: [u8; 3],
}

/// Parses an AV1 Sequence Header OBU payload per AV1 Bitstream Specification §5.5.1–§5.5.5.
fn parse_av1_sequence_header(payload: &[u8]) -> Option<ParsedSeqHeader> {
    let mut br = BitReader::new(payload);
    let seq_profile = br.read_bits(3)? as u8;
    if seq_profile > 2 {
        return None;
    }
    let _still_picture = br.read_bit()?;
    let reduced_still = br.read_bit()?;

    let (seq_level_idx_0, seq_tier_0) = if reduced_still {
        (br.read_bits(5)? as u8, 0u8)
    } else {
        let timing_info_present = br.read_bit()?;
        let mut decoder_model_info_present = false;
        let mut buffer_delay_length_minus_1 = 0usize;
        if timing_info_present {
            br.skip_bits(64)?; // num_units_in_display_tick(32) + time_scale(32)
            if br.read_bit()? {
                // equal_picture_interval -> num_ticks_per_picture_minus_1
                let _ = br.read_uvlc()?;
            }
            decoder_model_info_present = br.read_bit()?;
            if decoder_model_info_present {
                buffer_delay_length_minus_1 = br.read_bits(5)? as usize;
                br.skip_bits(32 + 5 + 5)?;
            }
        }
        let initial_display_delay_present = br.read_bit()?;
        let operating_points_cnt_minus_1 = br.read_bits(5)? as usize;
        let mut level_0 = 0u8;
        let mut tier_0 = 0u8;
        for i in 0..=operating_points_cnt_minus_1 {
            br.skip_bits(12)?; // operating_point_idc
            let level = br.read_bits(5)? as u8;
            let tier = if level > 7 { br.read_bits(1)? as u8 } else { 0 };
            if i == 0 {
                level_0 = level;
                tier_0 = tier;
            }
            if decoder_model_info_present && br.read_bit()? {
                let n = buffer_delay_length_minus_1 + 1;
                br.skip_bits(n * 2 + 1)?;
            }
            if initial_display_delay_present && br.read_bit()? {
                br.skip_bits(4)?; // initial_display_delay_minus_1
            }
        }
        (level_0, tier_0)
    };

    let frame_width_bits_minus_1 = br.read_bits(4)? as usize;
    let frame_height_bits_minus_1 = br.read_bits(4)? as usize;
    let max_frame_width = br
        .read_bits(frame_width_bits_minus_1 + 1)?
        .saturating_add(1);
    let max_frame_height = br
        .read_bits(frame_height_bits_minus_1 + 1)?
        .saturating_add(1);

    let frame_id_numbers_present = if reduced_still { false } else { br.read_bit()? };
    if frame_id_numbers_present {
        br.skip_bits(4 + 3)?; // delta_frame_id_length_minus_2 + additional_frame_id_length_minus_1
    }
    // use_128x128_superblock(1) + enable_filter_intra(1) + enable_intra_edge_filter(1)
    br.skip_bits(3)?;

    if !reduced_still {
        // enable_interintra_compound, enable_masked_compound, enable_warped_motion, enable_dual_filter
        br.skip_bits(4)?;
        let enable_order_hint = br.read_bit()?;
        if enable_order_hint {
            br.skip_bits(2)?; // enable_jnt_comp, enable_ref_frame_mvs
        }
        let seq_force_screen_content_tools = if br.read_bit()? { 2 } else { br.read_bits(1)? };
        if seq_force_screen_content_tools > 0 && !br.read_bit()? {
            // seq_choose_integer_mv == 0 -> seq_force_integer_mv
            br.skip_bits(1)?;
        }
        if enable_order_hint {
            br.skip_bits(3)?; // order_hint_bits_minus_1
        }
    }
    // enable_superres(1) + enable_cdef(1) + enable_restoration(1)
    br.skip_bits(3)?;

    // color_config() (§5.5.2)
    let high_bitdepth = br.read_bit()?;
    let twelve_bit = if seq_profile == 2 && high_bitdepth {
        br.read_bit()?
    } else {
        false
    };
    let monochrome = if seq_profile == 1 {
        false
    } else {
        br.read_bit()?
    };
    let (color_primaries, transfer_characteristics, matrix_coefficients) = if br.read_bit()? {
        (
            br.read_bits(8)? as u8,
            br.read_bits(8)? as u8,
            br.read_bits(8)? as u8,
        )
    } else {
        (2, 2, 2)
    };

    let (chroma_subsampling_x, chroma_subsampling_y, chroma_sample_position) = if monochrome {
        br.skip_bits(1)?; // color_range
        (true, true, 0u8)
    } else if color_primaries == 1 && transfer_characteristics == 13 && matrix_coefficients == 0 {
        (false, false, 0u8)
    } else {
        br.skip_bits(1)?; // color_range
        let (sub_x, sub_y) = match seq_profile {
            0 => (true, true),
            1 => (false, false),
            _ if twelve_bit => {
                let sx = br.read_bit()?;
                let sy = if sx { br.read_bit()? } else { false };
                (sx, sy)
            }
            _ => (true, false),
        };
        let csp = if sub_x && sub_y {
            br.read_bits(2)? as u8
        } else {
            0u8
        };
        (sub_x, sub_y, csp)
    };
    if !monochrome {
        br.skip_bits(1)?; // separate_uv_delta_q
    }
    br.skip_bits(1)?; // film_grain_params_present

    Some(ParsedSeqHeader {
        seq_profile,
        seq_level_idx_0,
        seq_tier_0,
        max_frame_width,
        max_frame_height,
        high_bitdepth,
        twelve_bit,
        monochrome,
        chroma_subsampling_x,
        chroma_subsampling_y,
        chroma_sample_position,
        color: [
            color_primaries,
            transfer_characteristics,
            matrix_coefficients,
        ],
    })
}

/// Extracts the Sequence Header OBU from an AV1 OBU stream and encodes a standard 4-byte + OBU
/// `av1C` box payload for CoreMedia (`kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms`).
pub fn extract_av1c_config(obu_stream: &[u8]) -> Option<Av1ConfigRecord> {
    let mut offset = 0usize;
    while offset < obu_stream.len() {
        let header = obu_stream[offset];
        // Forbidden bit (bit 7) must be zero.
        if header & 0x80 != 0 {
            return None;
        }
        let obu_type = (header >> 3) & 0x0F;
        let has_extension = (header & 0x04) != 0;
        let has_size = (header & 0x02) != 0;
        let mut cursor = offset + 1;
        if has_extension {
            if cursor >= obu_stream.len() {
                return None;
            }
            cursor += 1;
        }
        let payload_len = if has_size {
            let (len, used) = read_leb128(&obu_stream[cursor..])?;
            cursor += used;
            len
        } else {
            obu_stream.len().checked_sub(cursor)?
        };
        let end = cursor.checked_add(payload_len)?;
        if end > obu_stream.len() {
            return None;
        }
        if obu_type == 1 {
            let parsed = parse_av1_sequence_header(&obu_stream[cursor..end])?;
            let mut bytes = Vec::with_capacity(4 + (end - offset));
            // marker=1 (1b) | version=1 (7b)
            bytes.push(0x81);
            // seq_profile(3b) | seq_level_idx_0(5b)
            bytes.push((parsed.seq_profile << 5) | (parsed.seq_level_idx_0 & 0x1F));
            // seq_tier_0(1b) | high_bitdepth(1b) | twelve_bit(1b) | monochrome(1b) |
            // chroma_subsampling_x(1b) | chroma_subsampling_y(1b) | chroma_sample_position(2b)
            bytes.push(
                ((parsed.seq_tier_0 & 1) << 7)
                    | (u8::from(parsed.high_bitdepth) << 6)
                    | (u8::from(parsed.twelve_bit) << 5)
                    | (u8::from(parsed.monochrome) << 4)
                    | (u8::from(parsed.chroma_subsampling_x) << 3)
                    | (u8::from(parsed.chroma_subsampling_y) << 2)
                    | (parsed.chroma_sample_position & 0x03),
            );
            // reserved(3b)=0 | initial_presentation_delay_present(1b)=0 | reserved(4b)=0
            bytes.push(0x00);
            // Exact Sequence Header OBU bytes as `configOBUs`.
            bytes.extend_from_slice(&obu_stream[offset..end]);
            return Some(Av1ConfigRecord {
                seq_profile: parsed.seq_profile,
                seq_level_idx_0: parsed.seq_level_idx_0,
                seq_tier_0: parsed.seq_tier_0,
                max_frame_width: parsed.max_frame_width,
                max_frame_height: parsed.max_frame_height,
                high_bitdepth: parsed.high_bitdepth,
                twelve_bit: parsed.twelve_bit,
                monochrome: parsed.monochrome,
                chroma_subsampling_x: parsed.chroma_subsampling_x,
                chroma_subsampling_y: parsed.chroma_subsampling_y,
                chroma_sample_position: parsed.chroma_sample_position,
                color: parsed.color,
                bytes,
            });
        }
        offset = end;
    }
    None
}

/// Zero-reorder single-slot output queue (`depth <= 1`): pushing a newly decoded picture evicts
/// any unconsumed stale picture immediately so decode-to-present latency never builds a multi-frame
/// backlog.
#[derive(Debug)]
pub struct ZeroReorderQueue<T> {
    slot: Option<(u64, T)>,
    dropped: u64,
}

impl<T> Default for ZeroReorderQueue<T> {
    fn default() -> Self {
        Self {
            slot: None,
            dropped: 0,
        }
    }
}

impl<T> ZeroReorderQueue<T> {
    /// Stores `frame` stamped with `pts_us`, dropping any older unread frame in the slot and
    /// returning `true` when a stale frame was evicted. Frames strictly older than the currently
    /// queued `pts_us` are discarded immediately so out-of-order callbacks never step backward.
    pub fn push(&mut self, pts_us: u64, frame: T) -> bool {
        if let Some((queued_pts, _)) = &self.slot {
            if pts_us < *queued_pts {
                self.dropped = self.dropped.saturating_add(1);
                return true;
            }
            self.slot = Some((pts_us, frame));
            self.dropped = self.dropped.saturating_add(1);
            return true;
        }
        self.slot = Some((pts_us, frame));
        false
    }

    /// Takes the newest decoded frame, leaving the queue empty.
    pub fn take(&mut self) -> Option<(u64, T)> {
        self.slot.take()
    }

    /// Current occupancy (`0` or `1`).
    pub fn len(&self) -> usize {
        usize::from(self.slot.is_some())
    }

    /// Whether no frame is currently queued.
    pub fn is_empty(&self) -> bool {
        self.slot.is_none()
    }

    /// Total frames dropped due to stale eviction or out-of-order arrival.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }
}

/// Returns true for VideoToolbox `OSStatus` codes indicating that iOS/macOS invalidated the
/// active decompression session (`kVTInvalidSessionErr = -12903`,
/// `kVTVideoDecoderMalfunctionErr = -12911`).
pub const fn is_vt_session_invalidated(status: i32) -> bool {
    matches!(status, -12903 | -12911)
}

/// Apple `VTDecompressionSession` FFI wrapper (`src/stream/macos_vt.m`).
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
pub mod native {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use super::{
        VtAcceleration, VtCodec, VtColorInfo, VtDynamicMetadata, VtPixelFormat, ZeroReorderQueue,
        extract_av1c_config, extract_h264_parameter_sets, extract_hevc_parameter_sets,
        is_vt_session_invalidated, prepare_sample, tells_av1_color,
    };

    /// Failure submitting an access unit to `VTDecompressionSessionDecodeFrame`.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum VtDecodeError {
        /// Annex-B bitstream framing/conversion error before calling VideoToolbox.
        Bitstream(&'static str),
        /// Synchronous `OSStatus` returned by `VTDecompressionSessionDecodeFrame`.
        Status(i32),
    }

    impl VtDecodeError {
        /// True when VideoToolbox reported an invalidated or malfunctioning session.
        pub const fn is_session_invalidated(&self) -> bool {
            matches!(self, Self::Status(status) if is_vt_session_invalidated(*status))
        }
    }

    impl std::fmt::Display for VtDecodeError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match self {
                Self::Bitstream(msg) => f.write_str(msg),
                Self::Status(status) => {
                    write!(f, "VTDecompressionSessionDecodeFrame status {status}")
                }
            }
        }
    }

    /// `kVTDecodeInfo_FrameDropped` (`1 << 1`) from `<VideoToolbox/VTErrors.h>`.
    const VT_DECODE_INFO_FRAME_DROPPED: u32 = 1 << 1;

    type VtOutputCallback = unsafe extern "C" fn(
        ctx: *mut c_void,
        pixel_buffer: *mut c_void,
        pts_us: u64,
        status: i32,
        info_flags: u32,
    );

    unsafe extern "C" {
        fn nj_vt_create_h264(
            sps: *const *const u8,
            sps_sizes: *const usize,
            sps_count: usize,
            pps: *const *const u8,
            pps_sizes: *const usize,
            pps_count: usize,
            pixel_format: u32,
            require_hw: bool,
            cb: VtOutputCallback,
            cb_ctx: *mut c_void,
        ) -> *mut c_void;

        fn nj_vt_create_hevc(
            vps: *const *const u8,
            vps_sizes: *const usize,
            vps_count: usize,
            sps: *const *const u8,
            sps_sizes: *const usize,
            sps_count: usize,
            pps: *const *const u8,
            pps_sizes: *const usize,
            pps_count: usize,
            pixel_format: u32,
            require_hw: bool,
            cb: VtOutputCallback,
            cb_ctx: *mut c_void,
        ) -> *mut c_void;

        fn nj_vt_create_av1(
            width: i32,
            height: i32,
            av1c: *const u8,
            av1c_len: usize,
            color: *const u8,
            pixel_format: u32,
            require_hw: bool,
            cb: VtOutputCallback,
            cb_ctx: *mut c_void,
        ) -> *mut c_void;

        fn nj_vt_acceleration(session: *mut c_void) -> i32;
        fn nj_vt_decode(session: *mut c_void, data: *const u8, len: usize, pts_us: u64) -> i32;
        fn nj_vt_retain_pixel_buffer(pixel_buffer: *mut c_void) -> *mut c_void;
        fn nj_vt_pixel_buffer_size(pixel_buffer: *mut c_void, width: *mut i32, height: *mut i32);
        fn nj_vt_pixel_buffer_clean_rect(
            pixel_buffer: *mut c_void,
            width: *mut i32,
            height: *mut i32,
        );
        fn nj_vt_pixel_buffer_color(
            pixel_buffer: *mut c_void,
            color_space: *mut i32,
            color_range: *mut i32,
            color_trc: *mut i32,
            ten_bit: *mut i32,
            pixel_format: *mut u32,
        );
        fn nj_vt_release_pixel_buffer(pixel_buffer: *mut c_void);
        fn nj_vt_destroy(session: *mut c_void);
        // The Metal biplanar 4:4:4 presenter (`src/metal/vt444_presenter.m`): converts one
        // native 4:4:4 biplanar `CVPixelBufferRef` through `CVMetalTextureCache` into the
        // presenter's next BGRA IOSurface ring slot, returning 0 with the slot's buffer in
        // `out_slot_buffer` (owned by the presenter's ring, never released by the caller),
        // or -1 when the picture or the conversion cannot be made.
        fn nj_vt444_draw(
            metal_layer: *mut c_void,
            shared_queue: *mut c_void,
            pixel_buffer: *mut c_void,
            parameters: *const f32,
            bt2020: bool,
            out_slot_buffer: *mut *mut c_void,
        ) -> i32;
        fn nj_vt444_release_ring();
        // Read-only plane access for the `"gpu"` renderer's plane-shader presenter
        // (`vt444_presenter.m`): locks the buffer (balanced by `nj_vt444_unlock` in
        // the guard's drop) and returns both plane bases and row bytes, or -1.
        fn nj_vt444_lock_planes(
            pixel_buffer: *mut c_void,
            plane0: *mut *mut c_void,
            plane1: *mut *mut c_void,
            row_bytes0: *mut i32,
            row_bytes1: *mut i32,
        ) -> i32;
        fn nj_vt444_unlock(pixel_buffer: *mut c_void);
        // Zero-copy GPU-to-GPU blit of a native 4:4:4 biplanar CVPixelBuffer into SDL GPU's
        // cycled semi-planar Metal textures on SDL's shared command queue (`vt444_presenter.m`).
        // Returns 0 on success, -2 when unavailable for these inputs, or -1 on GPU error.
        fn nj_vt444_gpu_blit(
            gpu_device: *mut c_void,
            command_queue: *mut c_void,
            for_write: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void,
            dst_plane0: *mut c_void,
            dst_plane1: *mut c_void,
            pixel_buffer: *mut c_void,
        ) -> i32;
    }

    /// Outcome of [`blit_vt444_gpu`].
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Vt444GpuBlit {
        /// Blit committed asynchronously on SDL's shared Metal command queue.
        Committed,
        /// GPU blit unavailable for these inputs; caller may fall back to [`lock_vt444_planes`].
        Unavailable,
        /// Metal GPU execution error; caller should fail visibly and fall back to FFmpeg.
        GpuError,
    }

    /// Copies a native 4:4:4 biplanar `CVPixelBufferRef` directly on the GPU into SDL GPU's
    /// cycled semi-planar textures on SDL's shared `MTLCommandQueue`.
    ///
    /// # Safety
    /// `gpu_device`, `command_queue`, `dst_plane0`, `dst_plane1`, and `buffer` must be live on
    /// the presenting thread, and `for_write` must be SDL's `SDL.gpu.device.metal.texture_for_write`
    /// callback.
    pub unsafe fn blit_vt444_gpu(
        gpu_device: *mut c_void,
        command_queue: *mut c_void,
        for_write: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void,
        dst_plane0: *mut c_void,
        dst_plane1: *mut c_void,
        buffer: *mut c_void,
    ) -> Vt444GpuBlit {
        // SAFETY: caller upholds all pointer and thread invariants above.
        match unsafe {
            nj_vt444_gpu_blit(
                gpu_device,
                command_queue,
                for_write,
                dst_plane0,
                dst_plane1,
                buffer,
            )
        } {
            0 => Vt444GpuBlit::Committed,
            -1 => Vt444GpuBlit::GpuError,
            _ => Vt444GpuBlit::Unavailable,
        }
    }

    /// A native 4:4:4 biplanar picture locked read-only for the plane shader: both
    /// plane bases and row bytes, valid until dropped (the drop unlocks). The plane
    /// shader reads them synchronously into its transfer buffer, so the lock is held
    /// only across that copy; CoreVideo may synchronize the IOSurface on lock.
    pub struct Vt444LockedPlanes {
        pub plane0: *mut u8,
        pub plane1: *mut u8,
        pub row_bytes: [i32; 2],
        raw: *mut c_void,
    }

    /// Locks `buffer`'s planes read-only (see [`Vt444LockedPlanes`]), or `None` when
    /// it is not a two-plane buffer or cannot be locked.
    ///
    /// # Safety
    /// `buffer` must be a live retained `CVPixelBufferRef` of a native 4:4:4 biplanar
    /// format, locked and read on the presenting thread while the guard lives.
    pub unsafe fn lock_vt444_planes(buffer: *mut c_void) -> Option<Vt444LockedPlanes> {
        let (mut plane0, mut plane1) = (std::ptr::null_mut(), std::ptr::null_mut());
        let (mut row0, mut row1) = (0, 0);
        // SAFETY: the caller guarantees the live retained buffer above.
        let locked =
            unsafe { nj_vt444_lock_planes(buffer, &mut plane0, &mut plane1, &mut row0, &mut row1) };
        (locked == 0 && !plane0.is_null() && !plane1.is_null()).then_some(Vt444LockedPlanes {
            plane0: plane0.cast(),
            plane1: plane1.cast(),
            row_bytes: [row0, row1],
            raw: buffer,
        })
    }

    impl Drop for Vt444LockedPlanes {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                // SAFETY: locked by `lock_vt444_planes` for this guard, unlocked once here.
                unsafe { nj_vt444_unlock(self.raw) };
                self.raw = std::ptr::null_mut();
            }
        }
    }

    /// On the presenting thread between draws, after dropping SDL's wrapped pictures.
    pub(crate) fn release_vt444_ring() {
        // SAFETY: stream shutdown and suspension run on the same thread as draw_vt444.
        unsafe { nj_vt444_release_ring() };
    }

    /// Converts one native 4:4:4 biplanar picture into the Metal presenter's next output
    /// slot and returns that slot's `CVPixelBufferRef` (owned by the presenter's ring
    /// until the slot is reused, so SDL's texture wraps it exactly as a MetalFX slot), or
    /// `None` when the conversion cannot be made.
    ///
    /// # Safety
    /// `layer` must be the live Metal renderer's `CAMetalLayer` (or null for the system
    /// default device), `shared_queue` its shared `MTLCommandQueue` (or null for the
    /// presenter's private, waited queue), and `buffer` a live retained `CVPixelBufferRef`
    /// of a native 4:4:4 biplanar format, all on the presenting thread.
    pub unsafe fn draw_vt444(
        layer: *mut c_void,
        shared_queue: *mut c_void,
        buffer: *mut c_void,
        parameters: &[f32; 8],
        bt2020: bool,
    ) -> Option<*mut c_void> {
        let mut slot = std::ptr::null_mut();
        // SAFETY: the caller guarantees the layer, queue, buffer and parameters above.
        let drawn = unsafe {
            nj_vt444_draw(
                layer,
                shared_queue,
                buffer,
                parameters.as_ptr(),
                bt2020,
                &mut slot,
            )
        };
        (drawn == 0 && !slot.is_null()).then_some(slot)
    }

    /// Retained `CVPixelBufferRef` owned by Rust; releases via `CFRelease` on drop.
    pub struct RetainedPixelBuffer {
        raw: *mut c_void,
    }

    // SAFETY: CoreVideo `CVPixelBufferRef` is thread-safe for ownership transfer and `CFRelease`.
    unsafe impl Send for RetainedPixelBuffer {}

    impl RetainedPixelBuffer {
        /// Retains an existing non-null `CVPixelBufferRef`.
        ///
        /// # Safety
        /// `raw` must be null or a live `CVPixelBufferRef`.
        pub unsafe fn retain_raw(raw: *mut c_void) -> Option<Self> {
            if raw.is_null() {
                return None;
            }
            // SAFETY: caller guarantees `raw` is a live `CVPixelBufferRef`.
            let retained = unsafe { nj_vt_retain_pixel_buffer(raw) };
            (!retained.is_null()).then_some(Self { raw: retained })
        }

        /// Returns the raw `CVPixelBufferRef` pointer for Metal/AVSampleBufferDisplayLayer handoff.
        pub fn as_ptr(&self) -> *mut c_void {
            self.raw
        }

        /// Retains an additional reference to the underlying `CVPixelBufferRef`.
        pub fn clone_ref(&self) -> Self {
            // SAFETY: `self.raw` is a live retained `CVPixelBufferRef`.
            let raw = unsafe { nj_vt_retain_pixel_buffer(self.raw) };
            Self { raw }
        }

        /// Coded width and height of the underlying `CVPixelBufferRef`.
        pub fn size(&self) -> (i32, i32) {
            let (mut width, mut height) = (0, 0);
            // SAFETY: `self.raw` is a live retained `CVPixelBufferRef` and outputs are valid locals.
            unsafe { nj_vt_pixel_buffer_size(self.raw, &mut width, &mut height) };
            (width, height)
        }

        /// Visible clean aperture dimensions from `CVImageBufferGetCleanRect`, if positive.
        pub fn clean_size(&self) -> Option<(i32, i32)> {
            let (mut width, mut height) = (0, 0);
            // SAFETY: `self.raw` is a live retained `CVPixelBufferRef` and outputs are valid locals.
            unsafe { nj_vt_pixel_buffer_clean_rect(self.raw, &mut width, &mut height) };
            (width > 0 && height > 0).then_some((width, height))
        }

        /// Per-buffer CoreVideo facts (`YCbCrMatrix`, `TransferFunction`, `ColorPrimaries`,
        /// pixel-format full-vs-video range / bit depth, and the buffer's actual pixel format).
        pub fn color_info(&self) -> VtColorInfo {
            let (mut color_space, mut color_range, mut color_trc, mut ten_bit) = (0, 0, 0, -1);
            let mut pixel_format = 0u32;
            // SAFETY: `self.raw` is a live retained `CVPixelBufferRef` and outputs are valid locals.
            unsafe {
                nj_vt_pixel_buffer_color(
                    self.raw,
                    &mut color_space,
                    &mut color_range,
                    &mut color_trc,
                    &mut ten_bit,
                    &mut pixel_format,
                );
            }
            VtColorInfo {
                color_space,
                color_range,
                color_trc,
                ten_bit: (ten_bit >= 0).then_some(ten_bit),
                pixel_format,
            }
        }
    }

    impl Drop for RetainedPixelBuffer {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                // SAFETY: `raw` was retained by `nj_vt_*` output callback for this owner.
                unsafe { nj_vt_release_pixel_buffer(self.raw) };
                self.raw = std::ptr::null_mut();
            }
        }
    }

    type OutputSink = Box<dyn Fn(u64, RetainedPixelBuffer) + Send + Sync>;

    struct CallbackState {
        queue: Mutex<ZeroReorderQueue<RetainedPixelBuffer>>,
        last_error: Mutex<Option<i32>>,
        dropped_frames: AtomicU64,
        sink: Option<OutputSink>,
    }

    unsafe extern "C" fn on_vt_output(
        ctx: *mut c_void,
        pixel_buffer: *mut c_void,
        pts_us: u64,
        status: i32,
        info_flags: u32,
    ) {
        if ctx.is_null() {
            if !pixel_buffer.is_null() {
                // SAFETY: release unmatched retained buffer.
                unsafe { nj_vt_release_pixel_buffer(pixel_buffer) };
            }
            return;
        }
        // SAFETY: `ctx` is an `Arc::as_ptr` kept alive by `VtSession` until `nj_vt_destroy`
        // completes `VTDecompressionSessionWaitForAsynchronousFrames` and invalidates the session.
        let state = unsafe { &*(ctx as *const CallbackState) };
        if status == 0 && pixel_buffer.is_null() && (info_flags & VT_DECODE_INFO_FRAME_DROPPED) != 0
        {
            // Real-time frame drop reported with `noErr`: session is still responsive.
            state.dropped_frames.fetch_add(1, Ordering::Relaxed);
            return;
        }
        if status != 0 || pixel_buffer.is_null() {
            if let Ok(mut err) = state.last_error.lock() {
                *err = Some(if status != 0 { status } else { -1 });
            }
            if !pixel_buffer.is_null() {
                // SAFETY: release buffer on error status.
                unsafe { nj_vt_release_pixel_buffer(pixel_buffer) };
            }
            return;
        }
        let retained = RetainedPixelBuffer { raw: pixel_buffer };
        if let Some(sink) = &state.sink {
            sink(pts_us, retained);
        } else if let Ok(mut queue) = state.queue.lock() {
            let _ = queue.push(pts_us, retained);
        }
    }

    /// Live `VTDecompressionSession` handle paired with a depth-1 zero-reorder output slot
    /// or a direct callback sink for immediate async handoff.
    pub struct VtSession {
        raw: *mut c_void,
        codec: VtCodec,
        acceleration: VtAcceleration,
        state: Arc<CallbackState>,
        scratch: Vec<u8>,
    }

    // SAFETY: `VtSession` serializes calls on the decoder thread; the async callback only locks
    // `state`.
    unsafe impl Send for VtSession {}

    impl VtSession {
        /// Creates a direct VideoToolbox session from an initial IDR/keyframe bitstream.
        pub fn from_keyframe(
            codec: VtCodec,
            width: i32,
            height: i32,
            bitstream: &[u8],
            pixel_format: VtPixelFormat,
            require_hw: bool,
        ) -> Result<Self, String> {
            Self::from_keyframe_with_sink(
                codec,
                width,
                height,
                bitstream,
                pixel_format,
                require_hw,
                None,
            )
        }

        /// Creates a direct VideoToolbox session that hands each decoded `CVPixelBufferRef`
        /// directly to `sink` on VideoToolbox's async callback thread when provided.
        pub fn from_keyframe_with_sink(
            codec: VtCodec,
            width: i32,
            height: i32,
            bitstream: &[u8],
            pixel_format: VtPixelFormat,
            require_hw: bool,
            sink: Option<OutputSink>,
        ) -> Result<Self, String> {
            // Acceleration is diagnostic on mobile Apple platforms.
            let require_hw = require_hw && cfg!(target_os = "macos");
            let state = Arc::new(CallbackState {
                queue: Mutex::new(ZeroReorderQueue::default()),
                last_error: Mutex::new(None),
                dropped_frames: AtomicU64::new(0),
                sink,
            });
            let ctx = Arc::as_ptr(&state) as *mut c_void;
            let fourcc = pixel_format.fourcc();
            let raw = match codec {
                VtCodec::H264 => {
                    let sets = extract_h264_parameter_sets(bitstream);
                    if !sets.is_complete() {
                        return Err("H.264 keyframe missing SPS/PPS parameter sets".into());
                    }
                    let sps_ptrs: Vec<*const u8> = sets.sps.iter().map(|v| v.as_ptr()).collect();
                    let sps_lens: Vec<usize> = sets.sps.iter().map(Vec::len).collect();
                    let pps_ptrs: Vec<*const u8> = sets.pps.iter().map(|v| v.as_ptr()).collect();
                    let pps_lens: Vec<usize> = sets.pps.iter().map(Vec::len).collect();
                    // SAFETY: pointer slices remain valid for the duration of `nj_vt_create_h264`;
                    // `state` outlives `raw` because `Drop` destroys `raw` first.
                    unsafe {
                        nj_vt_create_h264(
                            sps_ptrs.as_ptr(),
                            sps_lens.as_ptr(),
                            sps_ptrs.len(),
                            pps_ptrs.as_ptr(),
                            pps_lens.as_ptr(),
                            pps_ptrs.len(),
                            fourcc,
                            require_hw,
                            on_vt_output,
                            ctx,
                        )
                    }
                }
                VtCodec::Hevc => {
                    let sets = extract_hevc_parameter_sets(bitstream);
                    if !sets.is_complete() {
                        return Err("HEVC keyframe missing VPS/SPS/PPS parameter sets".into());
                    }
                    let vps_ptrs: Vec<*const u8> = sets.vps.iter().map(|v| v.as_ptr()).collect();
                    let vps_lens: Vec<usize> = sets.vps.iter().map(Vec::len).collect();
                    let sps_ptrs: Vec<*const u8> = sets.sps.iter().map(|v| v.as_ptr()).collect();
                    let sps_lens: Vec<usize> = sets.sps.iter().map(Vec::len).collect();
                    let pps_ptrs: Vec<*const u8> = sets.pps.iter().map(|v| v.as_ptr()).collect();
                    let pps_lens: Vec<usize> = sets.pps.iter().map(Vec::len).collect();
                    // SAFETY: pointer slices remain valid during session creation; `state` outlives `raw`.
                    unsafe {
                        nj_vt_create_hevc(
                            vps_ptrs.as_ptr(),
                            vps_lens.as_ptr(),
                            vps_ptrs.len(),
                            sps_ptrs.as_ptr(),
                            sps_lens.as_ptr(),
                            sps_ptrs.len(),
                            pps_ptrs.as_ptr(),
                            pps_lens.as_ptr(),
                            pps_ptrs.len(),
                            fourcc,
                            require_hw,
                            on_vt_output,
                            ctx,
                        )
                    }
                }
                VtCodec::Av1 => {
                    let av1c = extract_av1c_config(bitstream)
                        .ok_or_else(|| "AV1 keyframe missing Sequence Header OBU".to_owned())?;
                    let av1_width = i32::try_from(av1c.max_frame_width)
                        .ok()
                        .filter(|&w| w > 0)
                        .unwrap_or(width);
                    let av1_height = i32::try_from(av1c.max_frame_height)
                        .ok()
                        .filter(|&h| h > 0)
                        .unwrap_or(height);
                    // VideoToolbox does not read the colour from an AV1 stream: without a colour in
                    // the format description it marks every picture as SDR (BT.601 or BT.709), so an
                    // HDR stream was drawn gray. Null leaves the colour out.
                    let color = if tells_av1_color(av1c.color, crate::ios_bridge::known_foldable())
                    {
                        av1c.color.as_ptr()
                    } else {
                        std::ptr::null()
                    };
                    // SAFETY: `av1c` stays alive across `nj_vt_create_av1`; `state` outlives `raw`.
                    unsafe {
                        nj_vt_create_av1(
                            av1_width,
                            av1_height,
                            av1c.bytes.as_ptr(),
                            av1c.bytes.len(),
                            color,
                            fourcc,
                            require_hw,
                            on_vt_output,
                            ctx,
                        )
                    }
                }
            };
            if raw.is_null() {
                return Err(format!("VideoToolbox setup failed for {codec:?}"));
            }
            // SAFETY: `raw` is the live session just created.
            let acceleration = VtAcceleration::from_code(unsafe { nj_vt_acceleration(raw) });
            // Owns `raw` before the check below, so a refusal destroys the session.
            let session = Self {
                raw,
                codec,
                acceleration,
                state,
                scratch: Vec::new(),
            };
            if !acceleration.satisfies(require_hw) {
                return Err(format!(
                    "VideoToolbox chose a software decoder for {codec:?} although hardware was required"
                ));
            }
            Ok(session)
        }

        /// What VideoToolbox reported about this session's decoder when it was created.
        pub fn acceleration(&self) -> VtAcceleration {
            self.acceleration
        }

        /// Submits one Annex-B (H.264/HEVC) or OBU (AV1) access unit for real-time hardware decode.
        /// Returns `Ok(false)` when the access unit carried only stripped parameter sets /
        /// temporal delimiters and did not submit a picture.
        pub fn decode(&mut self, bitstream: &[u8], pts_us: u64) -> Result<bool, VtDecodeError> {
            self.decode_with_metadata(bitstream, pts_us, |_| {})
        }

        /// Publish the matching metadata just before submission: VideoToolbox can
        /// deliver the output callback before `nj_vt_decode` returns.
        pub(crate) fn decode_with_metadata(
            &mut self,
            bitstream: &[u8],
            pts_us: u64,
            before_submit: impl FnOnce(VtDynamicMetadata),
        ) -> Result<bool, VtDecodeError> {
            let (bytes, metadata) = prepare_sample(self.codec, bitstream, &mut self.scratch)
                .map_err(VtDecodeError::Bitstream)?;
            if bytes.is_empty() {
                return Ok(false);
            }
            before_submit(metadata);
            // SAFETY: the session and sample are live through the call. The bridge
            // copies the sample into its own CMBlockBuffer before async decoding.
            let status = unsafe { nj_vt_decode(self.raw, bytes.as_ptr(), bytes.len(), pts_us) };
            if status != 0 {
                return Err(VtDecodeError::Status(status));
            }
            Ok(true)
        }

        /// Takes the latest decoded `CVPixelBufferRef` from the zero-reorder queue.
        pub fn take_latest(&self) -> Option<(u64, RetainedPixelBuffer)> {
            self.state.queue.lock().ok()?.take()
        }

        /// Returns and clears the most recent asynchronous decode error status, if any.
        pub fn take_last_error(&self) -> Option<i32> {
            self.state.last_error.lock().ok()?.take()
        }

        /// Total frames reported with `kVTDecodeInfo_FrameDropped` (real-time drop, `noErr`).
        pub fn dropped_frames(&self) -> u64 {
            self.state.dropped_frames.load(Ordering::Relaxed)
        }
    }

    impl Drop for VtSession {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                // SAFETY: `nj_vt_destroy` waits for pending async callbacks and invalidates the
                // session before `self.state` is dropped.
                unsafe { nj_vt_destroy(self.raw) };
                self.raw = std::ptr::null_mut();
            }
        }
    }
}

#[cfg(test)]
mod bt2020_tests {
    use super::vt444_is_bt2020;

    #[test]
    fn vt444_bt2020_flag_matches_only_bt2020_color_spaces() {
        assert!(vt444_is_bt2020(9), "AVCOL_SPC_BT2020_NCL");
        assert!(vt444_is_bt2020(10), "AVCOL_SPC_BT2020_CL");
        for other in [0, 1, 2, 5, 6, 7, 8, 11] {
            assert!(!vt444_is_bt2020(other), "space {other} is not BT.2020");
        }
    }
}
