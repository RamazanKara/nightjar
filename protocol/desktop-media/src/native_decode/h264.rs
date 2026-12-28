//! H.264 access-unit parsing for the native decoders. SPS/PPS/slice-header syntax (scaling
//! lists, VUI skipping, prediction-weight and reference-list-modification tables, MMCO
//! parsing) is delegated to `cros-codecs` 0.0.6's stateless parser with default features
//! only — no backend (VA-API/V4L2) code is linked. This module maps its results onto
//! `PictureInfo`: codec parameters from the active SPS/PPS, slice NAL ranges in AU
//! coordinates, normalised reference marking, and the POC from `poc.rs` (the crate computes
//! final POC only inside its reorder-oriented DPB, so the value is derived here). Probe
//! evidence for the route decision lives in `native_decode.rs`'s header.
//!
//! Panic guards (the workspace is `panic = "abort"`): cros's `visible_rectangle` already
//! returns `max` as the cropped extent (`coded - left - right`, the convention its own
//! VA-API backend uses at `decoder/stateless/h264/vaapi.rs:111`), so this module recomputes
//! the display size with checked arithmetic instead of `max - min` (which double-subtracts
//! the left/top crop and can underflow). And cros's type-1 POC path sums up to 254 unbounded
//! `read_se` offsets in `i32` (`parser.rs:2073-2081`, debug panic / release wrap on overflow),
//! so `validate_sps_pic_order_cnt_cycle` pre-scans the SPS and rejects a cycle whose
//! partial sums would overflow before cros sees it.

use cros_codecs::codec::h264::parser::{
    Nalu, NaluHeader, NaluType, Parser as CrosParser, SliceType as CrosSliceType,
};

use super::framing::CrosAnnexB;
use super::hdr;
use super::poc::{PocInput, PocState};
use super::types::{
    Codec, CodecParamSet, CodecParams, H264Params, H264PredWeightTable, MmcoOp, ParseError,
    PictureInfo, RefMarking, RefPicListModification, SliceInfo, SliceKind,
};

/// Upper bound on slices per picture accepted in one access unit; real streams use a
/// handful, and the bound keeps a corrupt AU from allocating without limit.
const MAX_SLICES_PER_PICTURE: usize = 4096;

/// Stateful H.264 parser: parameter sets register as their NAL units are seen and stay
/// active across access units, as do the POC derivation's cross-picture values.
#[derive(Debug)]
pub struct H264Parser {
    cros: CrosParser,
    poc: PocState,
    params: Option<CodecParams>,
    /// SPS id the cached `params` (and POC state) belong to; a change resets POC state.
    sequence_sps_id: Option<u8>,
    /// A SPS/PPS NAL was parsed since `params` was built.
    params_dirty: bool,
}

impl Default for H264Parser {
    fn default() -> Self {
        Self {
            cros: CrosParser::default(),
            poc: PocState::new(),
            params: None,
            sequence_sps_id: None,
            params_dirty: false,
        }
    }
}

/// The pic-wide slice-header fields `PictureInfo` is built from (the first slice's).
struct FirstSlice {
    slice_type: SliceKind,
    frame_num: u32,
    pic_order_cnt_lsb: u16,
    delta_pic_order_cnt_bottom: i32,
    delta_pic_order_cnt0: i32,
    delta_pic_order_cnt1: i32,
    field_pic_flag: bool,
    bottom_field_flag: bool,
    is_idr: bool,
    idr_pic_id: u16,
    nal_ref_idc: u8,
    pic_parameter_set_id: u8,
    first_mb_in_slice: u32,
    num_ref_idx_l0_active: u8,
    num_ref_idx_l1_active: u8,
    ref_marking: RefMarking,
    ref_list_modification_l0: Vec<RefPicListModification>,
    ref_list_modification_l1: Vec<RefPicListModification>,
}

impl H264Parser {
    /// Parses one Annex-B H.264 access unit. Malformed input returns `Err` (never panics);
    /// `params_dirty` tracking means a truncated AU that fails mid-way simply leaves the
    /// previously registered sets active for the next unit.
    pub fn parse_access_unit(&mut self, au: &[u8]) -> Result<PictureInfo, ParseError> {
        let mut first: Option<FirstSlice> = None;
        let mut slices: Vec<SliceInfo> = Vec::new();
        // The type, active counts and list changes of the slice read first.
        let mut references = None;
        let mut slices_differ = false;
        let mut sei = hdr::SeiMetadata::default();
        for nalu in CrosAnnexB::<NaluHeader>::new(au) {
            match nalu.header.type_ {
                NaluType::Sei => {
                    if sei.hdr10_plus_peak.is_none() {
                        sei.hdr10_plus_peak = nalu
                            .as_ref()
                            .get(1..)
                            .and_then(hdr::hdr10_plus_peak_from_sei_payload);
                    }
                }
                NaluType::Sps => {
                    // Bounded type-1 POC pre-validation before cros sums the cycle
                    // offsets in i32 (see the module header).
                    let payload = nalu
                        .as_ref()
                        .get(1..)
                        .ok_or_else(|| ParseError::Malformed("truncated SPS NAL unit".into()))?;
                    validate_sps_pic_order_cnt_cycle(payload)?;
                    self.cros
                        .parse_sps(&nalu)
                        .map_err(|e| ParseError::Malformed(brief(e)))?;
                    self.params_dirty = true;
                }
                NaluType::Pps => {
                    self.cros
                        .parse_pps(&nalu)
                        .map_err(|e| ParseError::Malformed(brief(e)))?;
                    self.params_dirty = true;
                }
                NaluType::Slice | NaluType::SliceIdr => {
                    if slices.len() >= MAX_SLICES_PER_PICTURE {
                        return Err(ParseError::Malformed(
                            "too many slices in one access unit".into(),
                        ));
                    }
                    let nal_range = cros_nal_range(au, &nalu)?;
                    let nal_ref_idc = nalu.header.ref_idc;
                    let is_idr = nalu.header.idr_pic_flag;
                    let slice = match self.cros.parse_slice_header(nalu) {
                        Ok(slice) => slice,
                        Err(e) => {
                            return Err(if self.params.is_none() && !self.params_dirty {
                                ParseError::MissingParameterSets
                            } else {
                                ParseError::Malformed(brief(e))
                            });
                        }
                    };
                    let header = &slice.header;
                    // The pred-weight table cros parsed (zeroed when weighted prediction
                    // does not apply to this slice, mirroring cros's own condition):
                    // mirrored only where it applies, so a builder never signals the
                    // zeroed defaults as a real table.
                    let weighted_applies = self
                        .cros
                        .get_pps(header.pic_parameter_set_id)
                        .is_some_and(|pps| {
                            (pps.weighted_pred_flag
                                && matches!(
                                    header.slice_type,
                                    CrosSliceType::P | CrosSliceType::Sp
                                ))
                                || (pps.weighted_bipred_idc == 1
                                    && header.slice_type == CrosSliceType::B)
                        });
                    let pred_weight_table = weighted_applies.then(|| {
                        let table = &header.pred_weight_table;
                        H264PredWeightTable {
                            luma_log2_weight_denom: table.luma_log2_weight_denom,
                            chroma_log2_weight_denom: table.chroma_log2_weight_denom,
                            luma_weight_l0: table.luma_weight_l0,
                            luma_offset_l0: table.luma_offset_l0,
                            chroma_weight_l0: table.chroma_weight_l0,
                            chroma_offset_l0: table.chroma_offset_l0,
                            luma_weight_l1: table.luma_weight_l1,
                            luma_offset_l1: table.luma_offset_l1,
                            chroma_weight_l1: table.chroma_weight_l1,
                            chroma_offset_l1: table.chroma_offset_l1,
                        }
                    });
                    let slice_type = match header.slice_type {
                        CrosSliceType::P => SliceKind::P,
                        CrosSliceType::B => SliceKind::B,
                        CrosSliceType::I => SliceKind::I,
                        CrosSliceType::Sp => SliceKind::Sp,
                        CrosSliceType::Si => SliceKind::Si,
                    };
                    slices.push(SliceInfo {
                        nal_range,
                        slice_type,
                        first_mb_in_slice: header.first_mb_in_slice,
                        header_bit_size: header.header_bit_size,
                        header_emulation_prevention_bytes: header.n_emulation_prevention_bytes,
                        direct_spatial_mv_pred_flag: header.direct_spatial_mv_pred_flag,
                        cabac_init_idc: header.cabac_init_idc,
                        slice_qp_delta: header.slice_qp_delta,
                        disable_deblocking_filter_idc: header.disable_deblocking_filter_idc,
                        slice_alpha_c0_offset_div2: header.slice_alpha_c0_offset_div2,
                        slice_beta_offset_div2: header.slice_beta_offset_div2,
                        field_pic_flag: header.field_pic_flag,
                        bottom_field_flag: header.bottom_field_flag,
                        pred_weight_table,
                    });
                    let own = (
                        header.slice_type,
                        header.num_ref_idx_l0_active_minus1,
                        header.num_ref_idx_l1_active_minus1,
                        map_ref_mods(&header.ref_pic_list_modification_l0),
                        map_ref_mods(&header.ref_pic_list_modification_l1),
                    );
                    match &references {
                        Some(references) => slices_differ |= *references != own,
                        None => references = Some(own),
                    }
                    let replace = match &first {
                        None => true,
                        Some(previous) => {
                            previous.first_mb_in_slice != 0 && header.first_mb_in_slice == 0
                        }
                    };
                    if replace {
                        first = Some(FirstSlice {
                            slice_type,
                            frame_num: u32::from(header.frame_num),
                            pic_order_cnt_lsb: header.pic_order_cnt_lsb,
                            delta_pic_order_cnt_bottom: header.delta_pic_order_cnt_bottom,
                            delta_pic_order_cnt0: header.delta_pic_order_cnt[0],
                            delta_pic_order_cnt1: header.delta_pic_order_cnt[1],
                            field_pic_flag: header.field_pic_flag,
                            bottom_field_flag: header.bottom_field_flag,
                            is_idr,
                            idr_pic_id: header.idr_pic_id,
                            nal_ref_idc,
                            pic_parameter_set_id: header.pic_parameter_set_id,
                            first_mb_in_slice: header.first_mb_in_slice,
                            num_ref_idx_l0_active: active_count(
                                header.num_ref_idx_l0_active_minus1,
                            ),
                            num_ref_idx_l1_active: active_count(
                                header.num_ref_idx_l1_active_minus1,
                            ),
                            ref_marking: RefMarking {
                                adaptive: header
                                    .dec_ref_pic_marking
                                    .adaptive_ref_pic_marking_mode_flag,
                                no_output_of_prior_pics_flag: header
                                    .dec_ref_pic_marking
                                    .no_output_of_prior_pics_flag,
                                long_term_reference_flag: header
                                    .dec_ref_pic_marking
                                    .long_term_reference_flag,
                                ops: header
                                    .dec_ref_pic_marking
                                    .inner
                                    .iter()
                                    .map(|op| MmcoOp {
                                        operation: op.memory_management_control_operation,
                                        difference_of_pic_nums_minus1: op
                                            .difference_of_pic_nums_minus1,
                                        long_term_pic_num: op.long_term_pic_num,
                                        long_term_frame_idx: op.long_term_frame_idx,
                                        max_long_term_frame_idx_plus1: op
                                            .max_long_term_frame_idx
                                            .to_value_plus1(),
                                    })
                                    .collect(),
                            },
                            ref_list_modification_l0: map_ref_mods(
                                &header.ref_pic_list_modification_l0,
                            ),
                            ref_list_modification_l1: map_ref_mods(
                                &header.ref_pic_list_modification_l1,
                            ),
                        });
                    }
                }
                _ => {}
            }
        }
        let first = first.ok_or(ParseError::NoVclNal)?;
        // A complete picture must cover macroblock zero, even with arbitrary slice order.
        if first.first_mb_in_slice != 0 {
            return Err(ParseError::Malformed("missing initial H.264 slice".into()));
        }
        let params = self.active_params(first.pic_parameter_set_id)?;
        let is_reference = first.nal_ref_idc != 0;
        let current_has_mmco_5 = first.ref_marking.ops.iter().any(|op| op.operation == 5);
        let poc = {
            let h264_params = params
                .h264
                .as_ref()
                .ok_or(ParseError::MissingParameterSets)?;
            self.poc.compute(
                h264_params,
                PocInput {
                    frame_num: first.frame_num,
                    pic_order_cnt_lsb: first.pic_order_cnt_lsb,
                    delta_pic_order_cnt_bottom: first.delta_pic_order_cnt_bottom,
                    delta_pic_order_cnt0: first.delta_pic_order_cnt0,
                    delta_pic_order_cnt1: first.delta_pic_order_cnt1,
                    is_idr: first.is_idr,
                    is_reference,
                    field_pic_flag: first.field_pic_flag,
                    bottom_field_flag: first.bottom_field_flag,
                    current_has_mmco_5,
                },
            )
        };
        Ok(PictureInfo {
            codec: Codec::H264,
            params,
            frame_num: first.frame_num,
            poc: poc.picture,
            poc_lsb: poc.lsb,
            poc_msb: poc.msb,
            delta_poc_bottom: poc.bottom - poc.top,
            slice_type: first.slice_type,
            is_idr: first.is_idr,
            idr_pic_id: first.idr_pic_id,
            nal_ref_idc: first.nal_ref_idc,
            is_reference,
            ref_marking: first.ref_marking,
            num_ref_idx_l0_active: first.num_ref_idx_l0_active,
            num_ref_idx_l1_active: first.num_ref_idx_l1_active,
            ref_list_modification_l0: first.ref_list_modification_l0,
            ref_list_modification_l1: first.ref_list_modification_l1,
            slices_differ,
            slices,
            sei,
        })
    }

    /// The cached session parameters for `pps_id`, rebuilding from the registered SPS/PPS
    /// when a parameter set arrived (or a different PPS is now in use). A new SPS id starts
    /// a new sequence, which resets POC state before the picture that uses it is derived.
    fn active_params(&mut self, pps_id: u8) -> Result<CodecParams, ParseError> {
        let stale = self.params_dirty
            || self
                .params
                .as_ref()
                .is_none_or(|p| p.h264.as_ref().is_none_or(|h| h.pps_id != pps_id));
        if !stale {
            return Ok(self.params.as_ref().expect("checked above").clone());
        }
        let pps = self
            .cros
            .get_pps(pps_id)
            .ok_or(ParseError::MissingParameterSets)?;
        let sps = self
            .cros
            .get_sps(pps.seq_parameter_set_id)
            .ok_or(ParseError::MissingParameterSets)?;
        let params = build_params(sps, pps)?;
        if self.sequence_sps_id
            != Some(params.h264.as_ref().expect("h264 params just built").sps_id)
        {
            self.poc = PocState::new();
            self.sequence_sps_id = params.h264.as_ref().map(|h| h.sps_id);
        }
        self.params = Some(params.clone());
        self.params_dirty = false;
        Ok(params)
    }
}

/// `num_ref_idx_*_active_minus1` (u8 in the header) to the active count, saturating.
fn active_count(minus1: u8) -> u8 {
    u16::from(minus1).saturating_add(1).min(u16::from(u8::MAX)) as u8
}

fn map_ref_mods(
    mods: &[cros_codecs::codec::h264::parser::RefPicListModification],
) -> Vec<RefPicListModification> {
    mods.iter()
        .map(|m| RefPicListModification {
            modification_of_pic_nums_idc: u32::from(m.modification_of_pic_nums_idc),
            abs_diff_pic_num_minus1: m.abs_diff_pic_num_minus1,
            long_term_pic_num: m.long_term_pic_num,
        })
        .collect()
}

/// Trims a cros-codecs error string to a bounded message for `ParseError::Malformed`.
fn brief(error: String) -> String {
    error.chars().take(160).collect()
}

fn malformed(message: &str) -> ParseError {
    ParseError::Malformed(message.into())
}

/// Strips emulation-prevention bytes exactly as cros's `BitReader` does
/// (`bitstream_utils.rs` `move_to_next_byte`): a `0x03` following two emitted zero
/// bytes is dropped, and suppression of the next check is reset via `0xffff`.
fn h264_rbsp(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len());
    let mut prev_two_bytes: u16 = 0xffff;
    let mut index = 0usize;
    while index < payload.len() {
        let mut byte = payload[index];
        index += 1;
        if prev_two_bytes == 0 && byte == 0x03 {
            if index >= payload.len() {
                break;
            }
            byte = payload[index];
            index += 1;
            prev_two_bytes = 0xffff;
        }
        out.push(byte);
        prev_two_bytes = (prev_two_bytes << 8) | u16::from(byte);
    }
    out
}

/// MSB-first bit reader over RBSP bytes for the SPS pre-scan; every read is
/// bounds-checked and `ue`/`se` mirror cros's `BitReader` limits.
struct SpsBitScan<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> SpsBitScan<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_bits(&mut self, count: u32) -> Result<u32, ParseError> {
        let mut value = 0u32;
        for _ in 0..count {
            let byte = self
                .data
                .get(self.pos / 8)
                .ok_or_else(|| malformed("truncated SPS in POC pre-scan"))?;
            let bit = (byte >> (7 - (self.pos % 8))) & 1;
            value = (value << 1) | u32::from(bit);
            self.pos += 1;
        }
        Ok(value)
    }

    fn read_bit(&mut self) -> Result<bool, ParseError> {
        Ok(self.read_bits(1)? == 1)
    }

    fn skip_bits(&mut self, count: u32) -> Result<(), ParseError> {
        self.read_bits(count)?;
        Ok(())
    }

    fn read_ue(&mut self) -> Result<u32, ParseError> {
        let mut leading_zeroes = 0u32;
        while !self.read_bit()? {
            leading_zeroes += 1;
            if leading_zeroes > 31 {
                return Err(malformed("invalid ue in SPS POC pre-scan"));
            }
        }
        let suffix = self.read_bits(leading_zeroes)?;
        u32::try_from((1u64 << leading_zeroes) - 1 + u64::from(suffix))
            .map_err(|_| malformed("ue in SPS POC pre-scan exceeds u32"))
    }

    fn read_ue_max(&mut self, max: u32) -> Result<u32, ParseError> {
        let value = self.read_ue()?;
        if value > max {
            return Err(malformed("ue in SPS POC pre-scan out of bounds"));
        }
        Ok(value)
    }

    /// Signed Exp-Golomb mirroring cros, with one added safe bound: a codeNum above
    /// `i32::MAX` is refused, because cros casts it to `i32` with wrap-around, after
    /// which the mathematical and cros values diverge. Legitimate POC offsets are
    /// orders of magnitude below this bound.
    fn read_se(&mut self) -> Result<i32, ParseError> {
        let code_num = self.read_ue()?;
        if code_num > i32::MAX as u32 {
            return Err(malformed("se in SPS POC pre-scan exceeds the safe bound"));
        }
        let half = i64::from(code_num / 2);
        let value = if code_num % 2 == 0 { -half } else { half + 1 };
        i32::try_from(value).map_err(|_| malformed("se in SPS POC pre-scan exceeds i32"))
    }
}

/// Skips one scaling list the way cros's `parse_scaling_list` reads it (only the
/// bit consumption matters here, including the `use_default` early return).
fn skip_scaling_list(r: &mut SpsBitScan<'_>, size: usize) -> Result<(), ParseError> {
    let mut last_scale: i64 = 8;
    let mut next_scale: i64 = 8;
    for j in 0..size {
        if next_scale != 0 {
            let delta = i64::from(r.read_se()?);
            // cros: ((last_scale as i32 + delta_scale + 256) % 256) as u8. The
            // euclidean remainder gives the same u8 for the values involved.
            next_scale = (last_scale + delta + 256).rem_euclid(256);
            if j == 0 && next_scale == 0 {
                return Ok(());
            }
        }
        last_scale = if next_scale == 0 {
            last_scale
        } else {
            next_scale
        };
    }
    Ok(())
}

/// Pre-validates a SPS's type-1 pic-order-count cycle before cros parses it.
/// Mirrors cros `parse_sps` syntax up to the cycle (including the high-profile
/// branch and its scaling lists); for `pic_order_cnt_type == 1` it replays the
/// `offset_acc` summation with checked `i32` addition and rejects the SPS if a
/// partial sum would overflow, which is exactly the point cros would panic (debug)
/// or wrap (release) at `parser.rs:2078`. Other POC types return `Ok` untouched.
fn validate_sps_pic_order_cnt_cycle(payload: &[u8]) -> Result<(), ParseError> {
    let rbsp = h264_rbsp(payload);
    let mut r = SpsBitScan::new(&rbsp);
    let profile_idc = r.read_bits(8)?;
    r.skip_bits(8)?; // six constraint-set flags + reserved_zero_2bits
    r.skip_bits(8)?; // level_idc (cros range-checks it; position only here)
    r.read_ue_max(31)?; // seq_parameter_set_id
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        let chroma_format_idc = r.read_ue_max(3)?;
        if chroma_format_idc == 3 {
            r.skip_bits(1)?; // separate_colour_plane_flag
        }
        r.read_ue_max(6)?; // bit_depth_luma_minus8
        r.read_ue_max(6)?; // bit_depth_chroma_minus8
        r.skip_bits(1)?; // qpprime_y_zero_transform_bypass_flag
        if r.read_bit()? {
            // seq_scaling_matrix_present_flag
            for _ in 0..6 {
                if r.read_bit()? {
                    skip_scaling_list(&mut r, 16)?;
                }
            }
            let num_8x8 = if chroma_format_idc != 3 { 2 } else { 6 };
            for _ in 0..num_8x8 {
                if r.read_bit()? {
                    skip_scaling_list(&mut r, 64)?;
                }
            }
        }
    }
    r.read_ue_max(12)?; // log2_max_frame_num_minus4
    if r.read_ue_max(2)? != 1 {
        return Ok(());
    }
    r.skip_bits(1)?; // delta_pic_order_always_zero_flag
    r.read_se()?; // offset_for_non_ref_pic (bounded by read_se, not summed)
    r.read_se()?; // offset_for_top_to_bottom_field (ditto)
    let count = r.read_ue_max(254)?;
    let mut offset_acc: i32 = 0;
    for _ in 0..count {
        let offset = r.read_se()?;
        offset_acc = offset_acc.checked_add(offset).ok_or_else(|| {
            malformed("H.264 type-1 POC offset cycle overflows i32 (parser panic guard)")
        })?;
    }
    Ok(())
}

/// The NAL payload's range in AU coordinates, derived from the borrowed backing slice the
/// cros-codecs `Nalu` was scanned from (the same `au` the cursor reads).
fn cros_nal_range(au: &[u8], nalu: &Nalu<'_>) -> Result<std::ops::Range<usize>, ParseError> {
    let base = au.as_ptr() as usize;
    let start = (nalu.data.as_ptr() as usize)
        .checked_sub(base)
        .ok_or_else(|| ParseError::Malformed("nal unit outside access unit".into()))?
        + nalu.offset;
    let end = start
        .checked_add(nalu.size)
        .ok_or_else(|| ParseError::Malformed("nal unit overflows access unit".into()))?;
    if end > au.len() {
        return Err(ParseError::Malformed(
            "nal unit overruns access unit".into(),
        ));
    }
    Ok(start..end)
}

/// Coded picture size from the SPS macroblock counts, checked (the counts are
/// `u16`, so this cannot actually overflow; the checks keep the no-panic claim
/// independent of that fact).
fn coded_size(sps: &cros_codecs::codec::h264::parser::Sps) -> Result<(u32, u32), ParseError> {
    let width = (u32::from(sps.pic_width_in_mbs_minus1))
        .checked_add(1)
        .and_then(|mb| mb.checked_mul(16))
        .ok_or_else(|| malformed("H.264 coded width overflows u32"))?;
    let height_factor = if sps.frame_mbs_only_flag { 1 } else { 2 };
    let height = (u32::from(sps.pic_height_in_map_units_minus1))
        .checked_add(1)
        .and_then(|units| units.checked_mul(16))
        .and_then(|px| px.checked_mul(height_factor))
        .ok_or_else(|| malformed("H.264 coded height overflows u32"))?;
    Ok((width, height))
}

/// Crop units from spec equations 7-19..7-22, mirroring cros's private
/// `crop_unit_x_y` (including its `(1, 1)` fallback for undefined chroma formats).
fn crop_units(sps: &cros_codecs::codec::h264::parser::Sps) -> (u32, u32) {
    let chroma_array_type = if sps.separate_colour_plane_flag {
        0
    } else {
        sps.chroma_format_idc
    };
    match chroma_array_type {
        0 => (1, 2 - u32::from(sps.frame_mbs_only_flag)),
        _ => {
            let (sub_width_c, sub_height_c) =
                match (sps.chroma_format_idc, sps.separate_colour_plane_flag) {
                    (1, false) => (2, 2),
                    (2, false) => (2, 1),
                    (3, false) => (1, 1),
                    _ => (1, 1),
                };
            (
                sub_width_c,
                sub_height_c * (2 - u32::from(sps.frame_mbs_only_flag)),
            )
        }
    }
}

/// Display (visible) size after SPS frame cropping, with checked arithmetic.
/// cros's `visible_rectangle().max` is already the cropped extent
/// (`coded - left - right` per axis): its VA-API backend uses `max` directly as
/// the width/height (`decoder/stateless/h264/vaapi.rs:111`). Computing
/// `max - min` here double-subtracted the left/top crop and underflowed when
/// `2 * left + right > coded` (legal when `left + right <= coded`). Crops are
/// therefore recomputed from the coded size, and an oversize (or zero-result)
/// crop is refused rather than underflowed. cros's `parse_sps` also validates
/// crops, but this guard does not rely on it (and never calls the unchecked
/// `visible_rectangle` subtraction).
fn display_size(
    sps: &cros_codecs::codec::h264::parser::Sps,
    coded_width: u32,
    coded_height: u32,
) -> Result<(u32, u32), ParseError> {
    if !sps.frame_cropping_flag {
        return Ok((coded_width, coded_height));
    }
    let (crop_unit_x, crop_unit_y) = crop_units(sps);
    let crop_x = sps
        .frame_crop_left_offset
        .checked_add(sps.frame_crop_right_offset)
        .and_then(|offsets| offsets.checked_mul(crop_unit_x))
        .ok_or_else(|| malformed("H.264 frame crop exceeds the coded size"))?;
    let crop_y = sps
        .frame_crop_top_offset
        .checked_add(sps.frame_crop_bottom_offset)
        .and_then(|offsets| offsets.checked_mul(crop_unit_y))
        .ok_or_else(|| malformed("H.264 frame crop exceeds the coded size"))?;
    let display_width = coded_width
        .checked_sub(crop_x)
        .filter(|&width| width > 0)
        .ok_or_else(|| malformed("H.264 frame crop exceeds the coded size"))?;
    let display_height = coded_height
        .checked_sub(crop_y)
        .filter(|&height| height > 0)
        .ok_or_else(|| malformed("H.264 frame crop exceeds the coded size"))?;
    Ok((display_width, display_height))
}

/// Mirrors the active SPS/PPS into `CodecParams` (owned copies; the cros types stay borrowed
/// from the parser's registry for Phase 2's remaining session fields).
fn build_params(
    sps: &cros_codecs::codec::h264::parser::Sps,
    pps: &cros_codecs::codec::h264::parser::Pps,
) -> Result<CodecParams, ParseError> {
    let (coded_width, coded_height) = coded_size(sps)?;
    let (display_width, display_height) = display_size(sps, coded_width, coded_height)?;
    Ok(CodecParams::new(CodecParamSet {
        codec: Codec::H264,
        profile_idc: u32::from(sps.profile_idc),
        level_idc: sps.level_idc as u32,
        chroma_format_idc: sps.chroma_format_idc,
        bit_depth_luma: sps.bit_depth_luma_minus8 + 8,
        bit_depth_chroma: sps.bit_depth_chroma_minus8 + 8,
        coded_width,
        coded_height,
        display_width,
        display_height,
        max_num_ref_frames: u32::from(sps.max_num_ref_frames),
        h264: Some(H264Params {
            sps_id: sps.seq_parameter_set_id,
            pps_id: pps.pic_parameter_set_id,
            constraint_set0_flag: sps.constraint_set0_flag,
            constraint_set1_flag: sps.constraint_set1_flag,
            constraint_set2_flag: sps.constraint_set2_flag,
            constraint_set3_flag: sps.constraint_set3_flag,
            constraint_set4_flag: sps.constraint_set4_flag,
            constraint_set5_flag: sps.constraint_set5_flag,
            separate_colour_plane_flag: sps.separate_colour_plane_flag,
            qpprime_y_zero_transform_bypass_flag: sps.qpprime_y_zero_transform_bypass_flag,
            pic_width_in_mbs_minus1: u32::from(sps.pic_width_in_mbs_minus1),
            pic_height_in_map_units_minus1: u32::from(sps.pic_height_in_map_units_minus1),
            frame_cropping_flag: sps.frame_cropping_flag,
            frame_crop_left_offset: sps.frame_crop_left_offset,
            frame_crop_right_offset: sps.frame_crop_right_offset,
            frame_crop_top_offset: sps.frame_crop_top_offset,
            frame_crop_bottom_offset: sps.frame_crop_bottom_offset,
            seq_scaling_matrix_present_flag: sps.seq_scaling_matrix_present_flag,
            scaling_lists_4x4: sps.scaling_lists_4x4,
            scaling_lists_8x8: sps.scaling_lists_8x8,
            pic_scaling_matrix_present_flag: pps.pic_scaling_matrix_present_flag,
            pps_scaling_lists_4x4: pps.scaling_lists_4x4,
            pps_scaling_lists_8x8: pps.scaling_lists_8x8,
            vui: sps.vui_parameters_present_flag.then(|| {
                let vui = &sps.vui_parameters;
                super::types::H264VuiParams {
                    aspect_ratio_info_present_flag: vui.aspect_ratio_info_present_flag,
                    aspect_ratio_idc: vui.aspect_ratio_idc,
                    sar_width: vui.sar_width,
                    sar_height: vui.sar_height,
                    overscan_info_present_flag: vui.overscan_info_present_flag,
                    overscan_appropriate_flag: vui.overscan_appropriate_flag,
                    video_signal_type_present_flag: vui.video_signal_type_present_flag,
                    video_format: vui.video_format,
                    video_full_range_flag: vui.video_full_range_flag,
                    colour_description_present_flag: vui.colour_description_present_flag,
                    colour_primaries: vui.colour_primaries,
                    transfer_characteristics: vui.transfer_characteristics,
                    matrix_coefficients: vui.matrix_coefficients,
                    chroma_loc_info_present_flag: vui.chroma_loc_info_present_flag,
                    chroma_sample_loc_type_top_field: vui.chroma_sample_loc_type_top_field,
                    chroma_sample_loc_type_bottom_field: vui.chroma_sample_loc_type_bottom_field,
                    timing_info_present_flag: vui.timing_info_present_flag,
                    num_units_in_tick: vui.num_units_in_tick,
                    time_scale: vui.time_scale,
                    fixed_frame_rate_flag: vui.fixed_frame_rate_flag,
                    nal_hrd_parameters_present_flag: vui.nal_hrd_parameters_present_flag,
                    vcl_hrd_parameters_present_flag: vui.vcl_hrd_parameters_present_flag,
                    low_delay_hrd_flag: vui.low_delay_hrd_flag,
                    pic_struct_present_flag: vui.pic_struct_present_flag,
                    bitstream_restriction_flag: vui.bitstream_restriction_flag,
                    motion_vectors_over_pic_boundaries_flag: vui
                        .motion_vectors_over_pic_boundaries_flag,
                    max_bytes_per_pic_denom: vui.max_bytes_per_pic_denom,
                    max_bits_per_mb_denom: vui.max_bits_per_mb_denom,
                    log2_max_mv_length_horizontal: vui.log2_max_mv_length_horizontal,
                    log2_max_mv_length_vertical: vui.log2_max_mv_length_vertical,
                    max_num_reorder_frames: vui.max_num_reorder_frames,
                    max_dec_frame_buffering: vui.max_dec_frame_buffering,
                }
            }),
            log2_max_frame_num_minus4: sps.log2_max_frame_num_minus4,
            pic_order_cnt_type: sps.pic_order_cnt_type,
            log2_max_pic_order_cnt_lsb_minus4: sps.log2_max_pic_order_cnt_lsb_minus4,
            delta_pic_order_always_zero_flag: sps.delta_pic_order_always_zero_flag,
            offset_for_non_ref_pic: sps.offset_for_non_ref_pic,
            offset_for_top_to_bottom_field: sps.offset_for_top_to_bottom_field,
            num_ref_frames_in_pic_order_cnt_cycle: sps.num_ref_frames_in_pic_order_cnt_cycle,
            offset_for_ref_frame: sps
                .offset_for_ref_frame
                .iter()
                .take(usize::from(sps.num_ref_frames_in_pic_order_cnt_cycle))
                .copied()
                .collect(),
            expected_delta_per_pic_order_cnt_cycle: sps.expected_delta_per_pic_order_cnt_cycle,
            frame_mbs_only_flag: sps.frame_mbs_only_flag,
            mb_adaptive_frame_field_flag: sps.mb_adaptive_frame_field_flag,
            direct_8x8_inference_flag: sps.direct_8x8_inference_flag,
            gaps_in_frame_num_value_allowed_flag: sps.gaps_in_frame_num_value_allowed_flag,
            entropy_coding_mode_flag: pps.entropy_coding_mode_flag,
            bottom_field_pic_order_in_frame_present_flag: pps
                .bottom_field_pic_order_in_frame_present_flag,
            weighted_pred_flag: pps.weighted_pred_flag,
            weighted_bipred_idc: pps.weighted_bipred_idc,
            num_ref_idx_l0_default_active_minus1: pps.num_ref_idx_l0_default_active_minus1,
            num_ref_idx_l1_default_active_minus1: pps.num_ref_idx_l1_default_active_minus1,
            deblocking_filter_control_present_flag: pps.deblocking_filter_control_present_flag,
            redundant_pic_cnt_present_flag: pps.redundant_pic_cnt_present_flag,
            constrained_intra_pred_flag: pps.constrained_intra_pred_flag,
            transform_8x8_mode_flag: pps.transform_8x8_mode_flag,
            pic_init_qp_minus26: pps.pic_init_qp_minus26,
            pic_init_qs_minus26: pps.pic_init_qs_minus26,
            chroma_qp_index_offset: pps.chroma_qp_index_offset,
            second_chroma_qp_index_offset: pps.second_chroma_qp_index_offset,
        }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cros_codecs::codec::h264::parser::Sps;

    /// 4:2:0, frame-MBs-only SPS (crop units 2x2) with the given crop offsets.
    fn cropped_sps(left: u32, right: u32, top: u32, bottom: u32) -> Sps {
        Sps {
            chroma_format_idc: 1,
            frame_mbs_only_flag: true,
            frame_cropping_flag: true,
            frame_crop_left_offset: left,
            frame_crop_right_offset: right,
            frame_crop_top_offset: top,
            frame_crop_bottom_offset: bottom,
            ..Default::default()
        }
    }

    #[test]
    fn display_size_subtracts_each_crop_side_once() {
        // cros's Rect.max already is coded-minus-crops; the old max-min
        // computation subtracted the left/top crop a second time.
        let cases = [
            // (left, right, top, bottom, expected width, expected height)
            (10, 0, 0, 0, 1900, 1080),
            (0, 10, 0, 0, 1900, 1080),
            (0, 0, 10, 0, 1920, 1060),
            (0, 0, 0, 10, 1920, 1060),
            (10, 5, 10, 5, 1890, 1050),
            // The old underflow case: left alone exceeds max.x
            // (2*1200 + 0 > 1920), yet left+right fits the coded width.
            (600, 0, 0, 0, 720, 1080),
            (0, 0, 400, 0, 1920, 280),
        ];
        for (left, right, top, bottom, width, height) in cases {
            let sps = cropped_sps(left, right, top, bottom);
            assert_eq!(
                display_size(&sps, 1920, 1080),
                Ok((width, height)),
                "crop L{left} R{right} T{top} B{bottom}"
            );
        }
        // No cropping flag: offsets are ignored entirely.
        let mut sps = cropped_sps(10, 10, 10, 10);
        sps.frame_cropping_flag = false;
        assert_eq!(display_size(&sps, 1920, 1080), Ok((1920, 1080)));
    }

    #[test]
    fn display_size_refuses_oversize_zero_and_huge_crops() {
        // Left+right past the coded width.
        assert!(matches!(
            display_size(&cropped_sps(1000, 0, 0, 0), 1920, 1080),
            Err(ParseError::Malformed(_))
        ));
        // Top+bottom past the coded height.
        assert!(matches!(
            display_size(&cropped_sps(0, 0, 600, 0), 1920, 1080),
            Err(ParseError::Malformed(_))
        ));
        // Exactly consuming the coded size leaves no picture.
        assert!(matches!(
            display_size(&cropped_sps(480, 480, 0, 0), 1920, 1080),
            Err(ParseError::Malformed(_))
        ));
        // A near-u32-max offset must be refused by checked arithmetic, not wrap.
        assert!(matches!(
            display_size(&cropped_sps(u32::MAX, 0, 0, 0), 1920, 1080),
            Err(ParseError::Malformed(_))
        ));
        assert!(matches!(
            display_size(&cropped_sps(0, 0, u32::MAX, 0), 1920, 1080),
            Err(ParseError::Malformed(_))
        ));
    }

    /// MSB-first bit writer for crafting SPS RBSP payloads.
    #[derive(Default)]
    struct BitWriter {
        bytes: Vec<u8>,
        bit_pos: usize,
    }

    impl BitWriter {
        fn write_bit(&mut self, bit: bool) {
            if self.bit_pos / 8 == self.bytes.len() {
                self.bytes.push(0);
            }
            if bit {
                self.bytes[self.bit_pos / 8] |= 0x80 >> (self.bit_pos % 8);
            }
            self.bit_pos += 1;
        }

        fn write_bits(&mut self, value: u64, count: u32) {
            for written in 0..count {
                let shift = count - 1 - written;
                self.write_bit((value >> shift) & 1 == 1);
            }
        }

        fn write_ue(&mut self, code_num: u64) {
            let value = code_num + 1;
            let leading_zeroes = 63 - i64::from(value.leading_zeros());
            debug_assert!(leading_zeroes >= 0);
            self.write_bits(0, leading_zeroes as u32);
            self.write_bit(true);
            self.write_bits(value - (1u64 << leading_zeroes), leading_zeroes as u32);
        }

        fn write_se(&mut self, value: i64) {
            let code_num = if value > 0 {
                (2 * value - 1) as u64
            } else {
                (-2 * value) as u64
            };
            self.write_ue(code_num);
        }

        fn finish(mut self) -> Vec<u8> {
            self.write_bit(true); // rbsp_stop_one_bit
            while !self.bit_pos.is_multiple_of(8) {
                self.write_bit(false);
            }
            self.bytes
        }
    }

    /// Inserts emulation-prevention bytes the way an encoder would, so the
    /// parser-side RBSP stripping sees exactly the crafted RBSP.
    fn emulation_prevent(rbsp: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(rbsp.len() + 2);
        let mut zero_run = 0usize;
        for &byte in rbsp {
            if zero_run >= 2 && byte <= 3 {
                out.push(0x03);
                zero_run = 0;
            }
            out.push(byte);
            zero_run = if byte == 0 { zero_run + 1 } else { 0 };
        }
        out
    }

    /// A high-profile SPS payload (after the NAL header, emulation prevention
    /// inserted) reaching the POC fields; `offsets` are the type-1 cycle.
    fn crafted_sps_payload(poc_type: u64, offsets: &[i64], scaling_present: bool) -> Vec<u8> {
        let mut w = BitWriter::default();
        w.write_bits(100, 8); // profile_idc (high)
        w.write_bits(0, 8); // constraint flags + reserved
        w.write_bits(40, 8); // level_idc
        w.write_ue(0); // seq_parameter_set_id
        w.write_ue(1); // chroma_format_idc
        w.write_ue(0); // bit_depth_luma_minus8
        w.write_ue(0); // bit_depth_chroma_minus8
        w.write_bit(false); // qpprime_y_zero_transform_bypass_flag
        w.write_bit(scaling_present);
        if scaling_present {
            // First 4x4 list present (16 zero deltas), the rest absent;
            // 4:2:0 has two 8x8 lists, both absent.
            w.write_bit(true);
            for _ in 0..16 {
                w.write_se(0);
            }
            for _ in 0..5 {
                w.write_bit(false);
            }
            for _ in 0..2 {
                w.write_bit(false);
            }
        }
        w.write_ue(0); // log2_max_frame_num_minus4
        w.write_ue(poc_type);
        if poc_type == 1 {
            w.write_bit(false); // delta_pic_order_always_zero_flag
            w.write_se(0); // offset_for_non_ref_pic
            w.write_se(0); // offset_for_top_to_bottom_field
            w.write_ue(offsets.len() as u64);
            for &offset in offsets {
                w.write_se(offset);
            }
        } else {
            w.write_ue(0); // log2_max_pic_order_cnt_lsb_minus4
        }
        emulation_prevent(&w.finish())
    }

    #[test]
    fn poc_pre_scan_accepts_benign_type_1_and_type_0() {
        assert_eq!(
            validate_sps_pic_order_cnt_cycle(&crafted_sps_payload(1, &[2, -4, 6], false)),
            Ok(())
        );
        assert_eq!(
            validate_sps_pic_order_cnt_cycle(&crafted_sps_payload(0, &[], false)),
            Ok(())
        );
        // Scaling-list skipping reaches the POC fields correctly.
        assert_eq!(
            validate_sps_pic_order_cnt_cycle(&crafted_sps_payload(1, &[2, -4, 6], true)),
            Ok(())
        );
    }

    #[test]
    fn poc_pre_scan_rejects_overflowing_type_1_cycles() {
        // Each offset's codeNum is just under the read_se safe bound; the
        // third partial sum crosses i32::MAX (and i32::MIN below).
        for offsets in [
            [1_000_000_000i64, 1_000_000_000, 1_000_000_000].as_slice(),
            [-1_000_000_000i64, -1_000_000_000, -1_000_000_000].as_slice(),
        ] {
            match validate_sps_pic_order_cnt_cycle(&crafted_sps_payload(1, offsets, false)) {
                Err(ParseError::Malformed(message)) => {
                    assert!(message.contains("overflows i32"), "{message}");
                }
                other => panic!("overflowing cycle must be refused, got {other:?}"),
            }
        }
        // One offset whose codeNum exceeds i32::MAX hits the safe bound in
        // read_se (cros would cast the codeNum to i32 with wrap-around).
        match validate_sps_pic_order_cnt_cycle(&crafted_sps_payload(1, &[2_000_000_000], false)) {
            Err(ParseError::Malformed(message)) => {
                assert!(message.contains("safe bound"), "{message}");
            }
            other => panic!("oversize se must be refused, got {other:?}"),
        }
    }

    #[test]
    fn poc_pre_scan_rejects_truncated_sps_without_panicking() {
        assert!(matches!(
            validate_sps_pic_order_cnt_cycle(&[0x64]),
            Err(ParseError::Malformed(_))
        ));
        assert!(matches!(
            validate_sps_pic_order_cnt_cycle(&[]),
            Err(ParseError::Malformed(_))
        ));
    }

    #[test]
    fn overflowing_type_1_sps_is_refused_before_cros() {
        let mut au = vec![0x00, 0x00, 0x00, 0x01, 0x67];
        au.extend_from_slice(&crafted_sps_payload(
            1,
            &[1_000_000_000, 1_000_000_000, 1_000_000_000],
            false,
        ));
        let mut parser = H264Parser::default();
        match parser.parse_access_unit(&au) {
            Err(ParseError::Malformed(message)) => {
                assert!(message.contains("overflows i32"), "{message}");
            }
            other => panic!("crafted SPS must be refused before cros, got {other:?}"),
        }
    }

    #[test]
    fn h264_sei_gating_matches_full_scan_with_and_without_sei_nalu() {
        let clip = crate::mp4::read(crate::latency_bench::H264_CLIP).expect("bundled H.264 clip");
        let au = &clip.samples[0];

        // Strip any existing type-6 SEI NALs (such as x264 user-data SEI) from sample 0 so the
        // baseline genuinely exercises the `has_sei == false` fast path.
        let mut no_sei_au = Vec::with_capacity(au.len());
        let mut saw_stripped_sei = false;
        let mut i = 0usize;
        while i < au.len() {
            let start_len = if au[i..].starts_with(&[0, 0, 0, 1]) {
                4
            } else if au[i..].starts_with(&[0, 0, 1]) {
                3
            } else {
                i += 1;
                continue;
            };
            let nal_start = i + start_len;
            let mut next = nal_start;
            while next < au.len() {
                if au[next..].starts_with(&[0, 0, 0, 1]) || au[next..].starts_with(&[0, 0, 1]) {
                    break;
                }
                next += 1;
            }
            if nal_start < next && (au[nal_start] & 0x1F) == 6 {
                saw_stripped_sei = true;
            } else {
                no_sei_au.extend_from_slice(&au[i..next]);
            }
            i = next;
        }
        assert!(
            saw_stripped_sei && !no_sei_au.is_empty(),
            "baseline fixture must strip x264 SEI so no-SEI fast path is exercised"
        );
        // Confirm zero type-6 SEI NALs remain in `no_sei_au`.
        let mut check = 0usize;
        while check + 4 < no_sei_au.len() {
            if no_sei_au[check..].starts_with(&[0, 0, 0, 1]) {
                assert_ne!(no_sei_au[check + 4] & 0x1F, 6, "no SEI NAL may remain");
                check += 4;
            } else if no_sei_au[check..].starts_with(&[0, 0, 1]) {
                assert_ne!(no_sei_au[check + 3] & 0x1F, 6, "no SEI NAL may remain");
                check += 3;
            } else {
                check += 1;
            }
        }

        let mut parser = H264Parser::default();
        let plain = parser
            .parse_access_unit(&no_sei_au)
            .expect("SEI-free H.264 AU parses");
        assert_eq!(plain.sei, hdr::sei_metadata(Codec::H264, &no_sei_au));
        assert!(plain.sei.hdr10_plus_peak.is_none());

        // Prepend a type-6 SEI NAL carrying an HDR10+ T.35 payload (MaxSCL = 1000 nits) and
        // confirm the gated parse extracts the exact same metadata as the unconditional scan.
        let t35_payload = [
            0xB5, // itu_t_t35_country_code (US)
            0x00, 0x3C, // provider code (Samsung / HDR10+)
            0x00, 0x01, // provider oriented code
            0x04, // application_identifier (4 = HDR10+)
            0x00, // application_version (0)
            0x40, // num_windows=1 (2b=01), targeted_system_display_max_luminance=0 (27b)
            0x00, 0x00, 0x00, // ...
            0x00, // targeted_max_lum low + targeted_actual_peak_flag=0
            0x27, 0x10, 0x00, // maxscl[0]=10000 (1000.0 nits, 17b: 00010_01110001_0000)
            0x00, 0x00, 0x00, // maxscl[1]=0
            0x00, 0x00, 0x00, // maxscl[2]=0
            0x00, 0x00, 0x00, // average_maxrgb + num_distributions=0
            0x80, // trailing bits
        ];
        let mut with_sei = Vec::with_capacity(no_sei_au.len() + 64);
        with_sei.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x06, 0x04, t35_payload.len() as u8]);
        with_sei.extend_from_slice(&t35_payload);
        with_sei.push(0x80);
        with_sei.extend_from_slice(&no_sei_au);

        let expected = hdr::sei_metadata(Codec::H264, &with_sei);
        assert!(
            expected.hdr10_plus_peak.is_some(),
            "synthetic HDR10+ SEI fixture must parse"
        );
        let parsed = parser
            .parse_access_unit(&with_sei)
            .expect("H.264 AU with SEI parses");
        assert_eq!(parsed.sei, expected);
    }
}
