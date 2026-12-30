//! Colour spaces, HDR metadata/transfer decisions, and plane shader parameters.

use sdl3_sys::everything::*;

use crate::media::{self, FrameInfo};

/// Whether the session negotiated HDR: the client asked for it and the host chose a 10-bit format.
/// With "10-bit color (SDR)" a 10-bit format alone is SDR.
pub fn hdr_negotiated(asked_hdr: bool, negotiated_format: u32) -> bool {
    asked_hdr && negotiated_format & nightjar_core::sdp::VIDEO_FORMAT_MASK_10BIT != 0
}

/// FFmpeg's AVCOL_TRC_SMPTE2084 (PQ) and AVCOL_TRC_ARIB_STD_B67 (HLG).
pub(super) const TRC_PQ: i32 = 16;
pub(super) const TRC_HLG: i32 = 18;

/// Whether a picture is shown as HDR: as the host's HDR mode says once it has, else when it
/// carries the PQ or HLG transfer or the session negotiated HDR. A 10-bit format alone is not HDR.
pub(super) fn shows_hdr(hdr_mode: Option<bool>, hdr_stream: bool, color_trc: i32) -> bool {
    hdr_mode.unwrap_or(hdr_stream || color_trc == TRC_PQ || color_trc == TRC_HLG)
}

/// Until the host reports its mode, negotiation fills in only a missing transfer.
pub(super) fn picture_hdr(mode: Option<bool>, negotiated: bool, trc: i32) -> bool {
    shows_hdr(mode, negotiated && matches!(trc, 0 | 2), trc)
}

/// Whether `next` changes any structural plane/pipeline parameter relative to `previous`,
/// ignoring dynamic per-frame HLG display floats (`[4]` peak, `[5]` gamma, `[7]` white / 80
/// when HLG flag `128` is active on both) so EDR/HDR headroom changes update uniforms in place
/// without tearing down GPU textures or passes.
pub(super) fn planar_format_changed(previous: [u32; 8], next: [u32; 8]) -> bool {
    const HLG_FLAG: u32 = 1 << 7;
    if previous[6] & HLG_FLAG != 0 && next[6] & HLG_FLAG != 0 {
        previous[0..4] != next[0..4] || previous[6] != next[6]
    } else {
        previous != next
    }
}

/// The plane shader's constants for a software-decoded planar picture: its colour description is
/// FFmpeg's, read as `colorspace` reads it (the shader's matrix 0 is BT.601, 2 BT.2020, else BT.709).
/// An HDR picture with the HLG transfer gets the shader's HLG flag (128), never PQ, with the
/// display it is drawn for (`planar_hlg`) in place of the wavelet pass's level and operation,
/// and that display's white as the SDR white.
pub(in crate::stream) fn planar_parameters(
    info: &FrameInfo,
    layout: media::PlanarLayout,
    hdr: bool,
    white_level: f32,
    headroom: f32,
) -> [u32; 8] {
    let matrix = match info.color_space {
        5 | 6 => 0,
        9 | 10 => 2,
        _ => 1,
    };
    let hlg = planar_hlg(info, hdr, white_level, headroom);
    let flags = u32::from(info.color_range == 2)
        | (u32::from(hdr) << 1)
        | (matrix << 2)
        | (u32::from(layout.ten_bit) << 4)
        | (u32::from(layout.chroma444) << 5)
        | (u32::from(layout.ten_bit) << 6)
        | (u32::from(hlg.is_some()) << 7)
        | (u32::from(info.centred_chroma) << 14);
    match hlg {
        Some(display) => [
            layout.width,
            layout.height,
            layout.width,
            layout.height,
            display.peak.to_bits(),
            display.gamma.to_bits(),
            flags,
            (display.white / 80.0).to_bits(),
        ],
        None => [
            layout.width,
            layout.height,
            layout.width,
            layout.height,
            0,
            3,
            flags,
            white_level.to_bits(),
        ],
    }
}

/// Whether a packed picture takes the other reconstruction than the one made: from planes for a
/// Vulkan picture (mapped VAAPI or Vulkan video, `vulkan_picture`) where the made one reads memory
/// (no `planes`), or the reverse, as when a new decoder's map fails.
// Only Linux uses the Vulkan plane reconstruction path; tested everywhere.
#[cfg(any(target_os = "linux", test))]
pub(super) fn packed_path_changed(
    reconstruction: bool,
    vulkan_picture: bool,
    planes: bool,
) -> bool {
    reconstruction && vulkan_picture != planes
}

/// `planar_parameters` for Vulkan video's copied planes when `vulkan`: flag 256 (the chroma
/// interleaved, 10-bit samples in the high bits) in place of 64 (in the low bits).
pub(in crate::stream) fn vulkan_flags(mut parameters: [u32; 8], vulkan: bool) -> [u32; 8] {
    if vulkan {
        parameters[6] = parameters[6] & !64 | 256;
    }
    parameters
}

/// `vulkan_flags` for the one copied image of a mapped 4:4:4 VAAPI picture when `interleaved`
/// (`media::FRAME_VULKAN_INTERLEAVED444`): flag 2048 in place of 256, Y, Cb and Cr read from one
/// texel, its 10-bit samples whole.
pub(in crate::stream) fn interleaved_flags(
    mut parameters: [u32; 8],
    interleaved: bool,
) -> [u32; 8] {
    if interleaved {
        parameters[6] = parameters[6] & !256 | 2048;
    }
    parameters
}

/// The plane shader's constants for PyroWave's planes: whole samples (neither flag 64 nor 256), and its
/// 4:2:0 chroma always centred (flag 16384).
pub(super) fn pyrowave_parameters(
    setup: &nightjar_core::session::VideoSetup,
    hdr: bool,
    white_level: f32,
) -> [u32; 8] {
    use nightjar_core::sdp::{VIDEO_FORMAT_MASK_10BIT, VIDEO_FORMAT_MASK_YUV444};
    let has = |mask: u32| u32::from(setup.format & mask != 0);
    let flags = u32::from(setup.color_range != 0)
        | (u32::from(hdr) << 1)
        | ((setup.color_space as u32) << 2)
        | (has(VIDEO_FORMAT_MASK_10BIT) << 4)
        | (has(VIDEO_FORMAT_MASK_YUV444) << 5)
        | (1 << 14);
    let (width, height) = (setup.width as u32, setup.height as u32);
    let white = white_level.to_bits();
    [width, height, width, height, 0, 3, flags, white]
}

/// Whether the plane shader reads 10-bit codes in the low bits of 16 with these constants (flag 64), 64 times
/// darker than whole samples: software decoding's. P010's are in the high bits, PyroWave's samples are whole.
#[cfg(any(target_os = "linux", test))]
pub(super) fn low_samples(parameters: &[u32; 8]) -> bool {
    parameters[6] & 64 != 0
}

/// The display a plane shader picture shown as HDR with the HLG transfer is drawn for, as the
/// Windows draw pass draws it (`hlg::hlg_display`): an HDR output's own peak (`headroom` over the
/// SDR white of `white_level` x 80 nits), else HLG's 1000-nit reference display with its
/// reference white at SDR white, which SDL's tone map brings into SDR. None for other pictures.
pub(in crate::stream) fn planar_hlg(
    info: &FrameInfo,
    hdr: bool,
    white_level: f32,
    headroom: f32,
) -> Option<crate::stream::hlg::HlgDisplay> {
    (hdr && info.color_trc == TRC_HLG)
        .then(|| crate::stream::hlg::hlg_display(headroom, 80.0 * white_level))
}

/// Whether a picture SDL would show (NV12 or P010 from memory, an imported VAAPI surface, or a
/// VideoToolbox surface) goes to the plane shader instead: SDL reads P010 as PQ and knows no HLG,
/// so an HLG picture is drawn as a 4:2:0 semi-planar picture with the shader's HLG flag whenever
/// SDL's `"gpu"` renderer is active. On non-GPU renderers (`"metal"`, `"opengl"`), returns `false`
/// so upload falls back safely instead of failing every frame inside `PlanesPass`. SDR and PQ
/// pictures keep SDL's upload or import as they are.
// Linux and macOS (unix) route HLG hardware surfaces through the plane shader when GPU renderer is active; tested everywhere.
#[cfg(any(unix, test))]
pub(in crate::stream) fn hlg_through_planes(info: &FrameInfo, gpu_renderer: bool) -> bool {
    gpu_renderer
        && info.color_trc == TRC_HLG
        && matches!(
            info.kind,
            media::FRAME_NV12 | media::FRAME_P010 | media::FRAME_DMABUF | media::FRAME_VIDEOTOOLBOX
        )
}

/// Whether a picture read into memory (NVDEC's or VAAPI's when neither can be copied into the
/// renderer's Vulkan images) goes to the plane shader although it is not HLG: SDL's `"gpu"`
/// renderer decodes every P010 texture as PQ whatever its colorspace says, which shows 10-bit SDR
/// far too bright. `pq` is `hdr_pq_frame`.
// Linux and macOS (unix) upload hardware pictures from memory; tested everywhere.
#[cfg(any(unix, test))]
pub(in crate::stream) fn sdr_p010_through_planes(
    info: &FrameInfo,
    pq: bool,
    gpu_renderer: bool,
) -> bool {
    gpu_renderer && !pq && info.kind == media::FRAME_P010
}

/// YCbCr BT.2020 SDR colorspaces (`SDL_TRANSFER_CHARACTERISTICS_BT2020_10BIT` instead of `PQ`,
/// matching SDL3's `SDL_DEFINE_COLORSPACE` layout: `type=YCBCR(2)`, `range=LIMITED(1)/FULL(2)`,
/// `chroma=LEFT(1)`, `primaries=BT2020(9)`, `transfer=BT2020_10BIT(14)`, `matrix=BT2020_NCL(9)`).
/// Using these when `hdr == false` prevents SDL3's Metal shader from running `PQtoLinear` on
/// 10-bit SDR BT.2020 pictures (`nightjar#337`).
pub(in crate::stream) const SDL_COLORSPACE_BT2020_SDR_LIMITED: SDL_Colorspace =
    SDL_Colorspace(0x2110_25C9);
pub(in crate::stream) const SDL_COLORSPACE_BT2020_SDR_FULL: SDL_Colorspace =
    SDL_Colorspace(0x2210_25C9);

/// Fills unspecified FFmpeg frame colour metadata (`AVCOL_RANGE_UNSPECIFIED = 0`,
/// `AVCOL_SPC_UNSPECIFIED = 2`) from the negotiated stream `setup`, while preserving any
/// range or matrix explicitly signalled by the bitstream (including identity `AVCOL_SPC_RGB = 0`).
pub(super) fn apply_setup_color_defaults(
    info: &mut FrameInfo,
    setup: &nightjar_core::session::VideoSetup,
) {
    if info.color_range == 0 {
        info.color_range = if setup.color_range == nightjar_core::sdp::COLOR_RANGE_FULL {
            2
        } else {
            1
        };
    }
    if info.color_space == 2 {
        info.color_space = match setup.color_space {
            nightjar_core::sdp::COLORSPACE_REC_601 => 5,
            nightjar_core::sdp::COLORSPACE_REC_2020 => 9,
            _ => 1,
        };
    }
}

/// Preserves already-resolved colour metadata from `resolved` when a mapped hardware frame
/// (`VAAPI` / `VideoToolbox`) reports unspecified range (`0`), matrix (`2`), or transfer
/// (internal `0` or FFmpeg `AVCOL_TRC_UNSPECIFIED = 2`).
// Linux (VAAPI) and macOS/iOS (VideoToolbox) HLG plane-shader mapping; tested everywhere.
#[cfg(any(unix, test))]
pub(super) fn merge_mapped_color_info(mut mapped: FrameInfo, resolved: &FrameInfo) -> FrameInfo {
    if mapped.color_range == 0 {
        mapped.color_range = resolved.color_range;
    }
    if mapped.color_space == 2 {
        mapped.color_space = resolved.color_space;
    }
    if matches!(mapped.color_trc, 0 | 2) {
        mapped.color_trc = resolved.color_trc;
    }
    mapped
}

/// FFmpeg's colour description as an SDL colorspace, using the presenter's `hdr` decision so
/// 10-bit SDR BT.2020 frames never receive SDL's PQ-carrying `SDL_COLORSPACE_BT2020_*` spaces.
pub(super) fn colorspace_for(info: &FrameInfo, hdr: bool) -> SDL_Colorspace {
    // AVCOL_RANGE_JPEG = 2; AVCOL_SPC_BT709 = 1, BT470BG = 5, SMPTE170M = 6, BT2020_NCL = 9;
    // AVCOL_TRC_SMPTE2084 = 16.
    let full = info.color_range == 2;
    // A PQ picture is YCbCr BT.2020 (SDL's BT2020_* spaces carry the PQ transfer). SDL_COLORSPACE_HDR10
    // is an RGB space with the identity matrix: SDL's D3D11 renderer cannot make a P010 texture in it
    // ("Unsupported YUV colorspace"), which showed as "Cannot show d3d11 pictures".
    // SDL's BT2020 spaces carry the PQ transfer, so they are only for a PQ picture or one
    // with no transfer signaled in an HDR session. An explicit transfer (HLG, or an SDR
    // transfer in an HDR-negotiated session, e.g. before the host's HDR mode arrives or
    // after it toggles back) keeps its own space below instead of being PQ-decoded.
    if hdr
        && (info.color_trc == TRC_PQ
            || (matches!(info.color_trc, 0 | 2) && matches!(info.color_space, 9 | 10)))
    {
        return if full {
            SDL_COLORSPACE_BT2020_FULL
        } else {
            SDL_COLORSPACE_BT2020_LIMITED
        };
    }
    match (info.color_space, full) {
        (9 | 10, false) => SDL_COLORSPACE_BT2020_SDR_LIMITED,
        (9 | 10, true) => SDL_COLORSPACE_BT2020_SDR_FULL,
        (5 | 6, false) => SDL_COLORSPACE_BT601_LIMITED,
        (5 | 6, true) => SDL_COLORSPACE_BT601_FULL,
        (_, true) => SDL_COLORSPACE_BT709_FULL,
        _ => SDL_COLORSPACE_BT709_LIMITED,
    }
}

/// Whether an HDR-shown picture is a PQ picture for the presenter's HDR path: it signals
/// PQ, or it signals no transfer and is 10-bit (HDR10 without a VUI transfer, shown as PQ
/// because the session negotiated HDR). An explicit HLG or SDR transfer is never PQ, even
/// in an HDR session.
pub(super) fn hdr_pq_frame(hdr: bool, info: &FrameInfo) -> bool {
    hdr && (info.color_trc == TRC_PQ || (matches!(info.color_trc, 0 | 2) && info.ten_bit != 0))
}

/// FFmpeg's colour description as an SDL colorspace, inferring HDR from the frame's VUI transfer.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn colorspace(info: &FrameInfo) -> SDL_Colorspace {
    let hdr = info.color_trc == TRC_PQ
        || info.color_trc == TRC_HLG
        || (matches!(info.color_trc, 0 | 2) && matches!(info.color_space, 9 | 10));
    colorspace_for(info, hdr)
}

/// The YCbCr matrix (0 BT.601, 1 BT.709, 2 BT.2020) and full range of an SDL colorspace from
/// `colorspace`, for `stream::direct`.
#[cfg(windows)]
pub(super) fn direct_matrix(space: SDL_Colorspace) -> (u32, bool) {
    match space {
        SDL_COLORSPACE_BT601_LIMITED => (0, false),
        SDL_COLORSPACE_BT601_FULL => (0, true),
        SDL_COLORSPACE_BT2020_LIMITED | SDL_COLORSPACE_BT2020_SDR_LIMITED => (2, false),
        SDL_COLORSPACE_BT2020_FULL | SDL_COLORSPACE_BT2020_SDR_FULL => (2, true),
        SDL_COLORSPACE_BT709_FULL => (1, true),
        _ => (1, false),
    }
}

/// A decoded picture's transfer, one decision for every path that shows it. When the stream
/// shows HDR (`shows_hdr`: the host's HDR mode, else the PQ or HLG transfer or the negotiated
/// HDR), a picture with the HLG transfer is HLG and any other P010 picture PQ, even when the
/// bitstream does not signal PQ. Everything else is SDR: an NV12 picture is never PQ.
#[cfg(windows)]
pub(super) fn picture_transfer(
    format: SDL_PixelFormat,
    hdr_mode: Option<bool>,
    hdr_stream: bool,
    hdr_frame: bool,
    hlg_frame: bool,
) -> crate::stream::direct::Transfer {
    use crate::stream::direct::Transfer;
    let trc = if hlg_frame {
        TRC_HLG
    } else if hdr_frame {
        TRC_PQ
    } else {
        0
    };
    if !matches!(format, SDL_PIXELFORMAT_P010 | SDL_PIXELFORMAT_NV12)
        || !shows_hdr(hdr_mode, hdr_stream, trc)
    {
        Transfer::Sdr
    } else if hlg_frame {
        Transfer::Hlg
    } else if format == SDL_PIXELFORMAT_P010 {
        Transfer::Pq
    } else {
        Transfer::Sdr
    }
}

/// SDL's D3D11 shaders decode every P010 texture as PQ and NV12 as gamma, and know no HLG: a
/// picture whose `picture_transfer` differs reaches SDL converted to RGB by the pass.
#[cfg(windows)]
pub(super) fn sdl_needs_rgb(
    format: SDL_PixelFormat,
    transfer: crate::stream::direct::Transfer,
) -> bool {
    use crate::stream::direct::Transfer;
    let sdl_reads = if format == SDL_PIXELFORMAT_P010 {
        Transfer::Pq
    } else {
        Transfer::Sdr
    };
    sdl_reads != transfer
}

/// The HDR properties of a texture request.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct HdrProperties {
    /// `SDL_PROP_TEXTURE_CREATE_SDR_WHITE_POINT_FLOAT`, in nits (HDR10 textures only).
    pub(super) white_point: Option<f32>,
    /// `SDL_PROP_TEXTURE_CREATE_HDR_HEADROOM_FLOAT`, relative to the SDR white.
    pub(super) headroom: Option<f32>,
}

/// ITU-R BT.2408 / SDL3 default PQ SDR reference white (`203` nits in `SDL_surface.c`), in
/// 80-nit units. On macOS, SDL3 always reports `SDL_PROP_RENDERER_SDR_WHITE_POINT_FLOAT = 1.0`
/// because macOS EDR maps `1.0` directly to the display's SDR white rather than Windows' 80-nit
/// scRGB baseline.
pub(super) const MACOS_PQ_SDR_WHITE_LEVEL: f32 = 203.0 / 80.0;

/// iOS only. Store the stream's white level in the same 80-nit units as the shader uniforms.
#[cfg(target_os = "ios")]
const HDR_WHITE_PROPERTY: &std::ffi::CStr = c"nightjar.renderer.hdr_white_level";

/// Set the reference white once per stream, including when a reconnect reuses the renderer.
///
/// # Safety
/// `renderer` must be a live `SDL_Renderer` owned by the presenting thread.
#[cfg(target_os = "ios")]
pub unsafe fn set_hdr_white_nits(renderer: *mut SDL_Renderer, nits: u32) {
    // SAFETY: Caller guarantees the renderer is live on the presenting thread.
    unsafe {
        SDL_SetFloatProperty(
            SDL_GetRendererProperties(renderer),
            HDR_WHITE_PROPERTY.as_ptr(),
            nightjar_policy::hdr_white::level(nits),
        );
    }
}

/// Converts the renderer's reported `SDL_PROP_RENDERER_SDR_WHITE_POINT_FLOAT` into Nightjar's
/// 80-nit-unit `white_level` for PQ/HLG shaders and `hdr_properties`. `edr_white` is the white
/// level taken where EDR reports 1.0.
pub(super) fn hdr_white_level_for(reported: f32, apple: bool, edr_white: f32) -> f32 {
    if apple && (reported - 1.0).abs() < 1e-4 {
        edr_white
    } else {
        reported.max(0.001)
    }
}

/// Reads the renderer's HDR white level in 80-nit units.
///
/// # Safety
/// `renderer` must be a live `SDL_Renderer` owned by the presenting thread.
pub(in crate::stream) unsafe fn hdr_white_level(renderer: *mut SDL_Renderer) -> f32 {
    // SAFETY: Caller guarantees `renderer` is live on the presenting thread.
    let (reported, edr_white) = unsafe {
        let properties = SDL_GetRendererProperties(renderer);
        let reported =
            SDL_GetFloatProperty(properties, SDL_PROP_RENDERER_SDR_WHITE_POINT_FLOAT, 1.0);
        #[cfg(target_os = "ios")]
        let edr_white = SDL_GetFloatProperty(
            properties,
            HDR_WHITE_PROPERTY.as_ptr(),
            MACOS_PQ_SDR_WHITE_LEVEL,
        );
        #[cfg(not(target_os = "ios"))]
        let edr_white = MACOS_PQ_SDR_WHITE_LEVEL;
        (reported, edr_white)
    };
    hdr_white_level_for(
        reported,
        cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )),
        edr_white,
    )
}

/// The peak in nits the static HDR10 metadata names: the content's, else the mastering display's.
pub(super) fn static_peak(metadata: nightjar_core::control::HdrMetadata) -> Option<f32> {
    let peak = if metadata.max_content_light_level != 0 {
        metadata.max_content_light_level
    } else {
        metadata.max_display_luminance
    };
    (peak > 0).then(|| f32::from(peak))
}

/// The white point and headroom a texture is created with. `white_level` is the renderer's SDR
/// white as a multiple of 80 nits; a value that is not a positive finite number is not passed on.
pub(super) fn hdr_properties(
    hdr10: bool,
    white_level: f32,
    metadata: Option<nightjar_core::control::HdrMetadata>,
) -> HdrProperties {
    let white_nits = 80.0 * white_level;
    if !white_nits.is_finite() || white_nits <= 0.0 {
        return HdrProperties {
            white_point: None,
            headroom: None,
        };
    }
    let headroom = metadata.and_then(static_peak).map(|peak| peak / white_nits);
    HdrProperties {
        white_point: hdr10.then_some(white_nits),
        headroom,
    }
}

/// The peak taken for a PQ picture whose stream names none: what most HDR10 is mastered for.
const UNNAMED_PEAK_NITS: f32 = 1000.0;

/// The headroom of a PQ picture on an output without HDR whose stream names no peak
/// (`metadata`). Without one SDL has nothing to tone map from and cuts off all that is brighter
/// than SDR white. None where the stream names a peak ([`hdr_properties`]) and on HDR output,
/// which shows the picture as it is.
pub(super) fn unnamed_headroom(
    output_hdr: bool,
    white_level: f32,
    metadata: Option<nightjar_core::control::HdrMetadata>,
) -> Option<f32> {
    let named = hdr_properties(true, white_level, metadata);
    named
        .white_point
        .filter(|_| !output_hdr && named.headroom.is_none())
        .map(|white_nits| UNNAMED_PEAK_NITS / white_nits)
}

/// The peak in nits a PQ picture without one of its own is tone mapped from: the one the stream
/// names, else on an output without HDR the one [`unnamed_headroom`] takes. For the packed 4:4:4
/// shader, which gets a peak where SDL gets a headroom.
pub(super) fn stream_peak(
    output_hdr: bool,
    white_level: f32,
    metadata: Option<nightjar_core::control::HdrMetadata>,
) -> Option<f32> {
    metadata
        .and_then(static_peak)
        .or_else(|| unnamed_headroom(output_hdr, white_level, metadata).map(|_| UNNAMED_PEAK_NITS))
}

/// The headroom of a VideoToolbox picture's own texture where SDL does not follow the picture's
/// peak (`followed_headroom`): from the peak the stream names, else from the picture's
/// (`dynamic_peak_nits`, HDR10+ or Dolby Vision), else a PQ picture's [`unnamed_headroom`].
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", test))]
pub(super) fn videotoolbox_headroom(
    pq: bool,
    output_hdr: bool,
    white_level: f32,
    metadata: Option<nightjar_core::control::HdrMetadata>,
    dynamic_peak_nits: Option<f32>,
) -> Option<f32> {
    let named = hdr_properties(pq, white_level, metadata).headroom;
    if !pq {
        return named;
    }
    named
        .or_else(|| {
            dynamic_peak_nits
                .filter(|peak| white_level > 0.0 && peak.is_finite() && *peak > 0.0)
                .map(|peak| peak / (80.0 * white_level))
        })
        .or_else(|| unnamed_headroom(output_hdr, white_level, metadata))
}

/// Whether a packed 4:4:4 PQ picture can be drawn straight into an output of `headroom`: its
/// peak, named by the stream or not ([`unnamed_headroom`]), fits. Else SDL's texture path tone
/// maps it.
#[cfg(any(windows, test))]
pub(super) fn packed_peak_fits(
    output_hdr: bool,
    headroom: f32,
    white_level: f32,
    metadata: Option<nightjar_core::control::HdrMetadata>,
) -> bool {
    hdr_properties(true, white_level, metadata)
        .headroom
        .or_else(|| unnamed_headroom(output_hdr, white_level, metadata))
        .is_none_or(|peak| peak <= headroom)
}

pub(super) fn pixel_format_name(format: SDL_PixelFormat) -> String {
    let name = SDL_GetPixelFormatName(format);
    if name.is_null() {
        return format!("format {:#x}", format.0);
    }
    // SAFETY: checked non-null above.
    unsafe { std::ffi::CStr::from_ptr(name) }
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frame generation's search reads the luma plane as the plane shader does.
    #[test]
    fn only_software_decoding_has_its_codes_in_the_low_bits() {
        use nightjar_core::sdp::{
            VIDEO_FORMAT_PYROWAVE, VIDEO_FORMAT_PYROWAVE_444, VIDEO_FORMAT_PYROWAVE_MAIN10,
            VIDEO_FORMAT_PYROWAVE_MAIN10_444,
        };
        let info = |kind: i32, ten_bit: i32| FrameInfo {
            kind,
            width: 1920,
            height: 1080,
            ten_bit,
            pts: 0,
            color_range: 1,
            color_space: 9,
            color_trc: TRC_PQ,
            centred_chroma: false,
            data: [std::ptr::null_mut(); 3],
            linesize: [0; 3],
        };
        let decoded = |kind: i32, ten_bit: bool, high: bool| {
            let layout = media::PlanarLayout {
                width: 1920,
                height: 1080,
                chroma444: false,
                ten_bit,
            };
            let info = info(kind, i32::from(ten_bit));
            low_samples(&vulkan_flags(
                planar_parameters(&info, layout, ten_bit, 1.0, 1.0),
                high,
            ))
        };
        // Software decoding, and NVDEC's 4:4:4, which the upload brings into the same form.
        for kind in [media::FRAME_YUV420P10, media::FRAME_YUV444P16] {
            assert!(decoded(kind, true, false));
        }
        assert!(!decoded(media::FRAME_YUV420P, false, false));
        // From memory, and the graphics chip's own planes.
        assert!(!decoded(media::FRAME_P010, true, true));
        assert!(!decoded(media::FRAME_NV12, false, true));
        // PyroWave, in 8 bits and in HDR.
        for (format, ten_bit) in [
            (VIDEO_FORMAT_PYROWAVE, false),
            (VIDEO_FORMAT_PYROWAVE_444, false),
            (VIDEO_FORMAT_PYROWAVE_MAIN10, true),
            (VIDEO_FORMAT_PYROWAVE_MAIN10_444, true),
        ] {
            let setup = nightjar_core::session::VideoSetup {
                format,
                width: 1920,
                height: 1080,
                fps: 60,
                chroma_packing: 0,
                logical_width: 1920,
                logical_height: 1080,
                color_space: 2,
                color_range: 0,
            };
            let parameters = pyrowave_parameters(&setup, ten_bit, 1.0);
            assert_eq!(parameters[6] & 16 != 0, ten_bit, "{format:#x}");
            assert!(!low_samples(&parameters), "{format:#x}");
        }
    }

    #[test]
    fn hlg_headroom_changes_do_not_invalidate_structural_planar_format() {
        let info = FrameInfo {
            kind: media::FRAME_P010,
            width: 3840,
            height: 2160,
            ten_bit: 1,
            pts: 0,
            color_range: 1,
            color_space: 9,
            color_trc: TRC_HLG,
            centred_chroma: false,
            data: [std::ptr::null_mut(); 3],
            linesize: [0; 3],
        };
        let layout = media::PlanarLayout {
            width: 3840,
            height: 2160,
            chroma444: false,
            ten_bit: true,
        };
        let p_low = planar_parameters(&info, layout, true, 1.0, 2.5);
        let p_high = planar_parameters(&info, layout, true, 2.0, 5.0);
        assert_ne!(p_low, p_high, "dynamic HLG display floats differ");
        assert!(
            !planar_format_changed(p_low, p_high),
            "HLG headroom/white changes must update uniforms without destroying VideoTexture"
        );

        let pq_info = FrameInfo {
            color_trc: TRC_PQ,
            ..info
        };
        let pq = planar_parameters(&pq_info, layout, true, 1.0, 2.5);
        assert!(
            planar_format_changed(p_low, pq),
            "transfer change is structural"
        );

        let resized = media::PlanarLayout {
            width: 1920,
            height: 1080,
            ..layout
        };
        let p_small = planar_parameters(&info, resized, true, 1.0, 2.5);
        assert!(
            planar_format_changed(p_low, p_small),
            "dimensions change is structural"
        );
    }
}
