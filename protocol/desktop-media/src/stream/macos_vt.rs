//! Direct VideoToolbox hardware decode path for macOS: Annex-B to AVCC/HVCC/AV1 framing,
//! parameter-set extraction, zero-reorder output queue (`depth <= 1`), pixel-format selection
//! (4:2:0 and 4:4:4, 8-bit and 10-bit), and the `VTDecompressionSession` FFI bridge.
//!
//! `NIGHTJAR_MACOS_VT_DIRECT=0` disables the direct VideoToolbox bridge and falls back to FFmpeg's
//! VideoToolbox decoder without restarting the session.

use std::sync::OnceLock;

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
/// [`vt_direct_enabled`], hardware decoding requested (`!software_only`), standard 4:2:0
/// H.264/HEVC/AV1 (not PyroWave, not packed 4:4:4, not native 4:4:4).
pub const fn direct_eligible(
    format: u32,
    chroma_packing: u8,
    software_only: bool,
    direct_enabled: bool,
) -> Option<VtCodec> {
    if !direct_enabled
        || software_only
        || chroma_packing != 0
        || format & nightjar_core::sdp::VIDEO_FORMAT_MASK_YUV444 != 0
    {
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

/// Per-buffer CoreVideo color attachments read from a decoded `CVPixelBufferRef` (`0` / `None`
/// indicates the attachment was absent and the caller should fall back to `VideoSetup`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VtColorInfo {
    pub color_space: i32,
    pub color_range: i32,
    pub color_trc: i32,
    pub ten_bit: Option<i32>,
}

/// Thread-safe (`Send + Sync + Copy`) picture metadata for a direct VideoToolbox `CVPixelBuffer`,
/// convertible into [`crate::media::FrameInfo`] on the presenting thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VtFrameMeta {
    pub width: i32,
    pub height: i32,
    pub ten_bit: i32,
    pub pts: i64,
    pub color_space: i32,
    pub color_range: i32,
    pub color_trc: i32,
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
        Self {
            width,
            height,
            ten_bit,
            pts,
            color_space,
            color_range,
            color_trc,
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

/// One NAL unit slice extracted from an Annex-B bitstream (start code stripped).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnnexBUnit<'a> {
    pub payload: &'a [u8],
}

/// Zero-allocation Annex-B NAL unit scanner (`0x000001` / `0x00000001` start codes) returning the
/// number of start codes found.
fn for_each_annex_b_unit<'a>(
    bitstream: &'a [u8],
    mut visit: impl FnMut(&'a [u8]) -> Result<(), &'static str>,
) -> Result<usize, &'static str> {
    let mut count = 0usize;
    let mut payload_start: Option<usize> = None;
    let mut i = 0usize;
    while i + 2 < bitstream.len() {
        let sc_len = if bitstream[i] == 0 && bitstream[i + 1] == 0 {
            if bitstream[i + 2] == 1 {
                3
            } else if i + 3 < bitstream.len() && bitstream[i + 2] == 0 && bitstream[i + 3] == 1 {
                4
            } else {
                0
            }
        } else {
            0
        };
        if sc_len > 0 {
            if let Some(start) = payload_start {
                let mut end = i;
                // Trim Annex-B trailing_zero_8bits padding between NAL units.
                while end > start && bitstream[end - 1] == 0 {
                    end -= 1;
                }
                if start < end {
                    visit(&bitstream[start..end])?;
                }
            }
            count += 1;
            payload_start = Some(i + sc_len);
            i += sc_len;
            continue;
        }
        i += 1;
    }
    if let Some(start) = payload_start {
        let mut end = bitstream.len();
        while end > start && bitstream[end - 1] == 0 {
            end -= 1;
        }
        if start < end {
            visit(&bitstream[start..end])?;
        }
    }
    Ok(count)
}

/// Splits an Annex-B H.264/HEVC bitstream (`0x000001` or `0x00000001` start codes) into raw NAL
/// payloads with start codes stripped and empty units ignored.
pub fn split_annex_b(bitstream: &[u8]) -> Vec<AnnexBUnit<'_>> {
    let mut units = Vec::new();
    let _ = for_each_annex_b_unit(bitstream, |payload| {
        units.push(AnnexBUnit { payload });
        Ok(())
    });
    units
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
    for unit in split_annex_b(bitstream) {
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
    for unit in split_annex_b(bitstream) {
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
    if codec == VtCodec::Av1 {
        return Err("AV1 uses raw OBU framing rather than 4-byte length-prefixed NAL units");
    }
    out.clear();
    out.reserve(bitstream.len());
    let mut saw_stripped = false;
    let mut saw_unit = false;
    let count = for_each_annex_b_unit(bitstream, |payload| {
        saw_unit = true;
        let is_param = match codec {
            VtCodec::H264 => matches!(payload[0] & 0x1F, 7..=9),
            VtCodec::Hevc => matches!((payload[0] >> 1) & 0x3F, 32..=35),
            VtCodec::Av1 => false,
        };
        if strip_param_sets && is_param {
            saw_stripped = true;
            return Ok(());
        }
        let len = u32::try_from(payload.len()).map_err(|_| "NAL unit exceeds u32::MAX bytes")?;
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(payload);
        Ok(())
    })?;
    if count == 0 || !saw_unit {
        return Err("no Annex-B NAL start codes in access unit");
    }
    if out.is_empty() {
        return if saw_stripped {
            Ok(false)
        } else {
            Err("access unit contained no decodable NAL units")
        };
    }
    Ok(true)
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
/// sample data, stripping in-band parameter sets and AUD/SEI prefixes when `strip_param_sets` is
/// set so `VTDecompressionSessionDecodeFrame` sees clean VCL slices.
pub fn annex_b_to_length_prefixed(
    codec: VtCodec,
    bitstream: &[u8],
    strip_param_sets: bool,
) -> Result<Vec<u8>, &'static str> {
    annex_b_to_length_prefixed_au(codec, bitstream, strip_param_sets)?
        .ok_or("access unit contained only stripped parameter sets")
}

/// Strips `OBU_TEMPORAL_DELIMITER` (`obu_type == 2`) OBUs from an AV1 temporal unit into a
/// reusable `out` scratch buffer before wrapping in a CoreMedia `CMSampleBuffer`.
pub fn strip_av1_temporal_delimiters_into(obu_stream: &[u8], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(obu_stream.len());
    let mut offset = 0usize;
    while offset < obu_stream.len() {
        let header = obu_stream[offset];
        if header & 0x80 != 0 {
            out.clear();
            out.extend_from_slice(obu_stream);
            return;
        }
        let obu_type = (header >> 3) & 0x0F;
        let has_extension = (header & 0x04) != 0;
        let has_size = (header & 0x02) != 0;
        let mut cursor = offset + 1;
        if has_extension {
            if cursor >= obu_stream.len() {
                out.clear();
                out.extend_from_slice(obu_stream);
                return;
            }
            cursor += 1;
        }
        let payload_len = if has_size {
            let Some((len, used)) = read_leb128(&obu_stream[cursor..]) else {
                out.clear();
                out.extend_from_slice(obu_stream);
                return;
            };
            cursor += used;
            len
        } else {
            obu_stream.len() - cursor
        };
        let Some(end) = cursor.checked_add(payload_len) else {
            out.clear();
            out.extend_from_slice(obu_stream);
            return;
        };
        if end > obu_stream.len() {
            out.clear();
            out.extend_from_slice(obu_stream);
            return;
        }
        if obu_type != 2 {
            out.extend_from_slice(&obu_stream[offset..end]);
        }
        offset = end;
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
    let max_frame_width = br.read_bits(frame_width_bits_minus_1 + 1)?.saturating_add(1);
    let max_frame_height = br.read_bits(frame_height_bits_minus_1 + 1)?.saturating_add(1);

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
#[cfg(any(target_os = "macos", target_os = "ios"))]
pub mod native {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    use super::{
        VtCodec, VtColorInfo, VtPixelFormat, ZeroReorderQueue, annex_b_to_length_prefixed_au_into,
        extract_av1c_config, extract_h264_parameter_sets, extract_hevc_parameter_sets,
        is_vt_session_invalidated, strip_av1_temporal_delimiters_into,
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
            pixel_format: u32,
            require_hw: bool,
            cb: VtOutputCallback,
            cb_ctx: *mut c_void,
        ) -> *mut c_void;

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
        );
        fn nj_vt_release_pixel_buffer(pixel_buffer: *mut c_void);
        fn nj_vt_destroy(session: *mut c_void);
    }

    /// Retained `CVPixelBufferRef` owned by Rust; releases via `CFRelease` on drop.
    pub struct RetainedPixelBuffer {
        raw: *mut c_void,
    }

    // SAFETY: CoreVideo `CVPixelBufferRef` is thread-safe for ownership transfer and `CFRelease`.
    unsafe impl Send for RetainedPixelBuffer {}

    impl RetainedPixelBuffer {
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

        /// Per-buffer CoreVideo color attachments (`YCbCrMatrix`, `TransferFunction`,
        /// `ColorPrimaries`, and pixel-format full-vs-video range / bit depth).
        pub fn color_info(&self) -> VtColorInfo {
            let (mut color_space, mut color_range, mut color_trc, mut ten_bit) = (0, 0, 0, -1);
            // SAFETY: `self.raw` is a live retained `CVPixelBufferRef` and outputs are valid locals.
            unsafe {
                nj_vt_pixel_buffer_color(
                    self.raw,
                    &mut color_space,
                    &mut color_range,
                    &mut color_trc,
                    &mut ten_bit,
                );
            }
            VtColorInfo {
                color_space,
                color_range,
                color_trc,
                ten_bit: (ten_bit >= 0).then_some(ten_bit),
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
        if status == 0
            && pixel_buffer.is_null()
            && (info_flags & VT_DECODE_INFO_FRAME_DROPPED) != 0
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
                    // SAFETY: `av1c.bytes` stays alive across `nj_vt_create_av1`; `state` outlives `raw`.
                    unsafe {
                        nj_vt_create_av1(
                            av1_width,
                            av1_height,
                            av1c.bytes.as_ptr(),
                            av1c.bytes.len(),
                            fourcc,
                            require_hw,
                            on_vt_output,
                            ctx,
                        )
                    }
                }
            };
            if raw.is_null() {
                return Err(format!("VTDecompressionSessionCreate failed for {codec:?}"));
            }
            Ok(Self {
                raw,
                codec,
                state,
                scratch: Vec::new(),
            })
        }

        /// Submits one Annex-B (H.264/HEVC) or OBU (AV1) access unit for real-time hardware decode.
        /// Returns `Ok(false)` when the access unit carried only stripped parameter sets /
        /// temporal delimiters and did not submit a picture.
        pub fn decode(&mut self, bitstream: &[u8], pts_us: u64) -> Result<bool, VtDecodeError> {
            match self.codec {
                VtCodec::Av1 => {
                    strip_av1_temporal_delimiters_into(bitstream, &mut self.scratch);
                    if self.scratch.is_empty() {
                        return Ok(false);
                    }
                }
                VtCodec::H264 | VtCodec::Hevc => {
                    let has_vcl = annex_b_to_length_prefixed_au_into(
                        self.codec,
                        bitstream,
                        true,
                        &mut self.scratch,
                    )
                    .map_err(VtDecodeError::Bitstream)?;
                    if !has_vcl {
                        return Ok(false);
                    }
                }
            }
            // SAFETY: `self.raw` is a live session and `self.scratch` stays alive across the call.
            let status = unsafe {
                nj_vt_decode(self.raw, self.scratch.as_ptr(), self.scratch.len(), pts_us)
            };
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
