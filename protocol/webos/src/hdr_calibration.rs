//! On-TV HDR10 display calibration for LG webOS (`Screen::HdrCalibration`).
//!
//! webOS's GLES 2.0 UI surface is 8-bit SDR, so true 10-bit ST 2084 PQ test patterns are drawn
//! on NDL DirectMedia's hardware video plane behind the transparent calibration HUD. Each
//! pattern update synthesizes a self-contained 1920x1080 HEVC Main 10 (10-bit 4:2:0, BT.2020
//! PQ, limited range) IDR frame in pure Rust (~1.7 KiB, < 0.2 ms) and submits it alongside
//! neutral HDR10 static metadata (`NDL_DirectVideoSetHDRInfo`) matching Nightjar's live HDR10
//! stream pipeline.

use nightjar_policy::hdr_calibration::PatternLevels;

/// Coded frame width in pixels (60 CTUs of 32x32).
pub const PATTERN_WIDTH: u32 = 1920;
/// Displayed frame height in pixels (cropped from 1088 = 34 CTUs of 32x32).
pub const PATTERN_HEIGHT: u32 = 1080;

const CTU_SIZE: u32 = 32;
const CODED_HEIGHT: u32 = 1088;
const CTU_COLS: usize = (PATTERN_WIDTH / CTU_SIZE) as usize; // 60
const CTU_ROWS: usize = (CODED_HEIGHT / CTU_SIZE) as usize; // 34

/// 10-bit narrow-range (ITU-R BT.2100 / HEVC `video_full_range_flag = 0`) luma black level.
pub const Y10_LIMITED_MIN: u16 = 64;
/// 10-bit narrow-range luma span (`940 - 64 = 876`, matching live `COLOR_RANGE_LIMITED` streams).
pub const Y10_LIMITED_SPAN: f64 = 876.0;
/// 10-bit neutral achromatic chroma level (`512`).
pub const CHROMA10_NEUTRAL: u16 = 512;

/// Converts a normalized ST 2084 PQ signal `[0.0, 1.0]` into a 10-bit narrow-range luma code
/// (`64..=940`), matching the BT.2020 limited-range pipeline used by live HDR10 streams on webOS.
#[must_use]
pub fn pq_to_y10_limited(pq: f32) -> u16 {
    let clamped = if pq.is_finite() {
        f64::from(pq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (f64::from(Y10_LIMITED_MIN) + clamped * Y10_LIMITED_SPAN)
        .round()
        .clamp(
            f64::from(Y10_LIMITED_MIN),
            f64::from(Y10_LIMITED_MIN) + Y10_LIMITED_SPAN,
        ) as u16
}

/// Dirty key avoiding redundant frame re-encoding and NDL submissions while idle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PatternKey {
    pub full_frame: bool,
    pub surround_y: u16,
    pub outer_y: u16,
    pub inner_y: u16,
}

impl PatternKey {
    #[must_use]
    pub fn of(pattern: &PatternLevels) -> Self {
        Self {
            full_frame: pattern.full_frame,
            surround_y: pq_to_y10_limited(pattern.surround.pq),
            outer_y: pq_to_y10_limited(pattern.outer_patch.pq),
            inner_y: pq_to_y10_limited(pattern.inner_target.pq),
        }
    }
}

/// CTU-aligned `[col0..col1, row0..row1]` bounds for the outer comparison patch and centered
/// inner clip target on the 60x34 CTU grid (`1920x1080` visible).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CtuRect {
    pub col0: usize,
    pub row0: usize,
    pub col1: usize,
    pub row1: usize,
}

impl CtuRect {
    #[must_use]
    pub const fn contains(self, col: usize, row: usize) -> bool {
        col >= self.col0 && col < self.col1 && row >= self.row0 && row < self.row1
    }
}

/// Outer and inner CTU rectangles matching `hdr_calibration_render::pattern_rects` geometry
/// (`~10%` area window for steps 1 & 2, full-frame field for step 3), centered above the TV's
/// zoomed bottom HUD bar (`y = 160..608` out of `1080`, leaving clear space above the HUD).
#[must_use]
pub const fn pattern_ctu_rects(full_frame: bool) -> (CtuRect, CtuRect) {
    // Inner target: 6x6 CTUs = 192x192 px, centered horizontally (27..33 of 60) and at y = 384
    // (9..15 of 34 visible 1080p height, cleanly above the TV-scaled bottom HUD bar).
    let inner = CtuRect {
        col0: 27,
        row0: 9,
        col1: 33,
        row1: 15,
    };
    if full_frame {
        let outer = CtuRect {
            col0: 0,
            row0: 0,
            col1: CTU_COLS,
            row1: CTU_ROWS,
        };
        (outer, inner)
    } else {
        // Outer patch: 14x14 CTUs = 448x448 px (9.68% of 1920x1080 area), symmetric around inner.
        let outer = CtuRect {
            col0: 23,
            row0: 5,
            col1: 37,
            row1: 19,
        };
        (outer, inner)
    }
}

/// Returns the target 10-bit narrow-range luma value for CTU `(col, row)`.
#[must_use]
pub const fn ctu_luma(key: PatternKey, col: usize, row: usize) -> u16 {
    let (outer, inner) = pattern_ctu_rects(key.full_frame);
    if inner.contains(col, row) {
        key.inner_y
    } else if outer.contains(col, row) {
        key.outer_y
    } else {
        key.surround_y
    }
}

/// Synthesizes one self-contained Annex-B HEVC Main 10 IDR access unit (`VPS + SPS + PPS +
/// IDR_W_RADL`) for `key`.
///
/// Every 32x32 CTU is encoded as a flat `INTRA_DC` 32x32 transform block with neutral 10-bit
/// chroma (`Cb = Cr = 512`), deblocking and SAO disabled, and `SliceQpY = 22` (`Qp'Y = 34`,
/// where `levelScale[4] = 64` gives an exact 1:1 DC transform residual `r[x][y] = c[0][0]`).
/// Every pixel in the decoded 1920x1080 10-bit YUV420 frame matches `ctu_luma` bit-for-bit.
#[must_use]
pub fn encode_key_frame(key: PatternKey) -> Vec<u8> {
    let mut out = Vec::with_capacity(2048);
    append_nal(&mut out, 32, &build_vps());
    append_nal(&mut out, 33, &build_sps());
    append_nal(&mut out, 34, &build_pps());
    append_nal(&mut out, 19, &build_idr_slice(key));
    out
}

/// Appends one Annex-B start code (`00 00 00 01`), 2-byte HEVC NAL header, and RBSP payload
/// with `0x03` emulation-prevention bytes.
fn append_nal(out: &mut Vec<u8>, nal_unit_type: u8, rbsp: &[u8]) {
    out.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
    // forbidden_zero_bit(1)=0, nal_unit_type(6), nuh_layer_id(6)=0, nuh_temporal_id_plus1(3)=1
    out.push((nal_unit_type & 0x3F) << 1);
    out.push(0x01);
    let mut zeros = 0u8;
    for &byte in rbsp {
        if zeros == 2 && byte <= 0x03 {
            out.push(0x03);
            zeros = 0;
        }
        out.push(byte);
        if byte == 0 {
            zeros = zeros.saturating_add(1);
        } else {
            zeros = 0;
        }
    }
}

/// Bit-level RBSP writer for VPS/SPS/PPS/slice headers.
struct BitWriter {
    bytes: Vec<u8>,
    cur: u8,
    bits: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self {
            bytes: Vec::with_capacity(64),
            cur: 0,
            bits: 0,
        }
    }

    fn bit(&mut self, v: bool) {
        self.cur = (self.cur << 1) | u8::from(v);
        self.bits += 1;
        if self.bits == 8 {
            self.bytes.push(self.cur);
            self.cur = 0;
            self.bits = 0;
        }
    }

    fn bits(&mut self, value: u32, count: u8) {
        for shift in (0..count).rev() {
            self.bit(((value >> shift) & 1) != 0);
        }
    }

    fn ue(&mut self, value: u32) {
        let code = u64::from(value) + 1;
        let len = 64 - code.leading_zeros();
        for _ in 0..(len - 1) {
            self.bit(false);
        }
        for shift in (0..len).rev() {
            self.bit(((code >> shift) & 1) != 0);
        }
    }

    fn se(&mut self, value: i32) {
        let mapped = if value <= 0 {
            (-2i64 * i64::from(value)) as u32
        } else {
            (2i64 * i64::from(value) - 1) as u32
        };
        self.ue(mapped);
    }

    fn rbsp_trailing_bits(&mut self) {
        self.bit(true);
        while self.bits != 0 {
            self.bit(false);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        self.rbsp_trailing_bits();
        self.bytes
    }
}

/// Main 10 profile (`profile_idc = 2`), Level 4.0 (`general_level_idc = 120`).
fn write_profile_tier_level(w: &mut BitWriter) {
    w.bits(0, 2); // general_profile_space
    w.bit(false); // general_tier_flag (Main tier)
    w.bits(2, 5); // general_profile_idc = Main 10
    // general_profile_compatibility_flag[0..32]: bit 2 set (Main 10)
    w.bits(1u32 << (31 - 2), 32);
    w.bit(true); // general_progressive_source_flag
    w.bit(false); // general_interlaced_source_flag
    w.bit(false); // general_non_packed_constraint_flag
    w.bit(true); // general_frame_only_constraint_flag
    w.bits(0, 32); // general_reserved_zero_44bits (high 32)
    w.bits(0, 12); // general_reserved_zero_44bits (low 12)
    w.bits(120, 8); // general_level_idc = 120 (Level 4.0)
}

fn build_vps() -> Vec<u8> {
    let mut w = BitWriter::new();
    w.bits(0, 4); // vps_video_parameter_set_id
    w.bit(true); // vps_base_layer_internal_flag
    w.bit(true); // vps_base_layer_available_flag
    w.bits(0, 6); // vps_max_layers_minus1
    w.bits(0, 3); // vps_max_sub_layers_minus1
    w.bit(true); // vps_temporal_id_nesting_flag
    w.bits(0xFFFF, 16); // vps_reserved_0xffff_16bits
    write_profile_tier_level(&mut w);
    w.bit(false); // vps_sub_layer_ordering_info_present_flag
    w.ue(0); // vps_max_dec_pic_buffering_minus1[0]
    w.ue(0); // vps_max_num_reorder_pics[0]
    w.ue(0); // vps_max_latency_increase_plus1[0]
    w.bits(0, 6); // vps_max_layer_id
    w.ue(0); // vps_num_layer_sets_minus1
    w.bit(false); // vps_timing_info_present_flag
    w.bit(false); // vps_extension_flag
    w.finish()
}

fn build_sps() -> Vec<u8> {
    let mut w = BitWriter::new();
    w.bits(0, 4); // sps_video_parameter_set_id
    w.bits(0, 3); // sps_max_sub_layers_minus1
    w.bit(true); // sps_temporal_id_nesting_flag
    write_profile_tier_level(&mut w);
    w.ue(0); // sps_seq_parameter_set_id
    w.ue(1); // chroma_format_idc = 1 (4:2:0)
    w.ue(PATTERN_WIDTH); // pic_width_in_luma_samples = 1920
    w.ue(CODED_HEIGHT); // pic_height_in_luma_samples = 1088
    w.bit(true); // conformance_window_flag (crop 1088 -> 1080)
    w.ue(0); // conf_win_left_offset
    w.ue(0); // conf_win_right_offset
    w.ue(0); // conf_win_top_offset
    w.ue(4); // conf_win_bottom_offset = 4 * SubHeightC(2) = 8 luma rows
    w.ue(2); // bit_depth_luma_minus8 = 2 (10-bit)
    w.ue(2); // bit_depth_chroma_minus8 = 2 (10-bit)
    w.ue(0); // log2_max_pic_order_cnt_lsb_minus4 = 0 (4 bits)
    w.bit(false); // sps_sub_layer_ordering_info_present_flag
    w.ue(0); // sps_max_dec_pic_buffering_minus1[0] = 0 (DPB size 1, immediate output)
    w.ue(0); // sps_max_num_reorder_pics[0] = 0
    w.ue(0); // sps_max_latency_increase_plus1[0] = 0
    // Standard CB/TB hierarchy (MinCb=8, Ctb=32, MinTb=4, MaxTb=32, intra depth 0 -> single 32x32 TB).
    w.ue(0); // log2_min_luma_coding_block_size_minus3 = 0 (MinCb = 8)
    w.ue(2); // log2_diff_max_min_luma_coding_block_size = 2 (Ctb = 32)
    w.ue(0); // log2_min_luma_transform_block_size_minus2 = 0 (MinTb = 4)
    w.ue(3); // log2_diff_max_min_luma_transform_block_size = 3 (MaxTb = 32)
    w.ue(0); // max_transform_hierarchy_depth_inter
    w.ue(0); // max_transform_hierarchy_depth_intra = 0 (32x32 CU -> single 32x32 luma TB)
    w.bit(false); // scaling_list_enabled_flag
    w.bit(false); // amp_enabled_flag
    w.bit(false); // sample_adaptive_offset_enabled_flag
    w.bit(false); // pcm_enabled_flag
    w.ue(0); // num_short_term_ref_pic_sets
    w.bit(false); // long_term_ref_pics_present_flag
    w.bit(false); // sps_temporal_mvp_enabled_flag
    w.bit(false); // strong_intra_smoothing_enabled_flag
    // VUI: BT.2020 primaries, SMPTE ST 2084 PQ transfer, BT.2020 NCL matrix, limited range.
    w.bit(true); // vui_parameters_present_flag
    w.bit(false); // aspect_ratio_info_present_flag
    w.bit(false); // overscan_info_present_flag
    w.bit(true); // video_signal_type_present_flag
    w.bits(5, 3); // video_format = 5 (Unspecified)
    w.bit(false); // video_full_range_flag = 0 (limited range 64..=940)
    w.bit(true); // colour_description_present_flag
    w.bits(9, 8); // colour_primaries = 9 (BT.2020)
    w.bits(16, 8); // transfer_characteristics = 16 (SMPTE ST 2084 PQ)
    w.bits(9, 8); // matrix_coeffs = 9 (BT.2020 non-constant luminance)
    w.bit(false); // chroma_loc_info_present_flag
    w.bit(false); // neutral_chroma_indication_flag
    w.bit(false); // field_seq_flag
    w.bit(false); // frame_field_info_present_flag
    w.bit(false); // default_display_window_flag
    w.bit(false); // vui_timing_info_present_flag
    w.bit(false); // vui_hrd_parameters_present_flag
    w.bit(false); // bitstream_restriction_flag
    w.bit(false); // sps_extension_present_flag
    w.finish()
}

/// `SliceQpY = 22` (`init_qp_minus26 = -4`), so `Qp'Y = 22 + QpBdOffsetY(12) = 34`:
/// `levelScale[34 % 6] = levelScale[4] = 64` and `34 / 6 = 5` yield `d[0][0] = 32 * coeff` for a
/// 32x32 TB (`bdShift = 10`), whose 2D inverse DCT yields `r[x][y] = coeff` bit-exact.
const SLICE_QP_Y: i32 = 22;

fn build_pps() -> Vec<u8> {
    let mut w = BitWriter::new();
    w.ue(0); // pps_pic_parameter_set_id
    w.ue(0); // pps_seq_parameter_set_id
    w.bit(false); // dependent_slice_segments_enabled_flag
    w.bit(false); // output_flag_present_flag
    w.bits(0, 3); // num_extra_slice_header_bits
    w.bit(false); // sign_data_hiding_enabled_flag
    w.bit(false); // cabac_init_present_flag
    w.ue(0); // num_ref_idx_l0_default_active_minus1
    w.ue(0); // num_ref_idx_l1_default_active_minus1
    w.se(SLICE_QP_Y - 26); // init_qp_minus26 = -4 -> SliceQpY = 22 -> Qp'Y = 34
    w.bit(false); // constrained_intra_pred_flag
    w.bit(false); // transform_skip_enabled_flag
    w.bit(false); // cu_qp_delta_enabled_flag
    w.se(0); // pps_cb_qp_offset
    w.se(0); // pps_cr_qp_offset
    w.bit(false); // pps_slice_chroma_qp_offsets_present_flag
    w.bit(false); // weighted_pred_flag
    w.bit(false); // weighted_bipred_flag
    w.bit(false); // transquant_bypass_enabled_flag
    w.bit(false); // tiles_enabled_flag
    w.bit(false); // entropy_coding_sync_enabled_flag
    w.bit(false); // pps_loop_filter_across_slices_enabled_flag
    w.bit(true); // deblocking_filter_control_present_flag
    w.bit(false); // deblocking_filter_override_enabled_flag
    w.bit(true); // pps_deblocking_filter_disabled_flag = 1 (razor-sharp pattern edges)
    w.bit(false); // pps_scaling_list_data_present_flag
    w.bit(false); // lists_modification_present_flag
    w.ue(0); // log2_parallel_merge_level_minus2
    w.bit(false); // slice_segment_header_extension_present_flag
    w.bit(false); // pps_extension_present_flag
    w.finish()
}

// ----------------------------------------------------------------------------- HEVC CABAC encoder

/// ITU-T H.265 Table 9-40 (`rangeTabLps`).
#[rustfmt::skip]
const RANGE_TAB_LPS: [[u8; 4]; 64] = [
    [128, 176, 208, 240], [128, 167, 197, 227], [128, 158, 187, 216], [123, 150, 178, 205],
    [116, 142, 169, 195], [111, 135, 160, 185], [105, 128, 152, 175], [100, 122, 144, 166],
    [ 95, 116, 137, 158], [ 90, 110, 130, 150], [ 85, 104, 123, 142], [ 81,  99, 117, 135],
    [ 77,  94, 111, 128], [ 73,  89, 105, 122], [ 69,  85, 100, 116], [ 66,  80,  95, 110],
    [ 62,  76,  90, 104], [ 59,  72,  86,  99], [ 56,  69,  81,  94], [ 53,  65,  77,  89],
    [ 51,  62,  73,  85], [ 48,  59,  69,  80], [ 46,  56,  66,  76], [ 43,  53,  63,  72],
    [ 41,  50,  59,  69], [ 39,  48,  56,  65], [ 37,  45,  54,  62], [ 35,  43,  51,  59],
    [ 33,  41,  48,  56], [ 32,  39,  46,  53], [ 30,  37,  43,  50], [ 29,  35,  41,  48],
    [ 27,  33,  39,  45], [ 26,  31,  37,  43], [ 24,  30,  35,  41], [ 23,  28,  33,  39],
    [ 22,  27,  32,  37], [ 21,  26,  30,  35], [ 20,  24,  29,  33], [ 19,  23,  27,  31],
    [ 18,  22,  26,  30], [ 17,  21,  25,  28], [ 16,  20,  23,  27], [ 15,  19,  22,  25],
    [ 14,  18,  21,  24], [ 14,  17,  20,  23], [ 13,  16,  19,  22], [ 12,  15,  18,  21],
    [ 12,  14,  17,  20], [ 11,  14,  16,  19], [ 11,  13,  15,  18], [ 10,  12,  15,  17],
    [ 10,  12,  14,  16], [  9,  11,  13,  15], [  9,  11,  12,  14], [  8,  10,  12,  14],
    [  8,   9,  11,  13], [  7,   9,  11,  12], [  7,   9,  10,  12], [  7,   8,  10,  11],
    [  6,   8,   9,  11], [  6,   7,   9,  10], [  6,   7,   8,   9], [  2,   2,   2,   2],
];

/// ITU-T H.265 Table 9-41 (`transIdxLps`).
#[rustfmt::skip]
const TRANS_IDX_LPS: [u8; 64] = [
     0,  0,  1,  2,  2,  4,  4,  5,  6,  7,  8,  9,  9, 11, 11, 12,
    13, 13, 15, 15, 16, 16, 18, 18, 19, 19, 21, 21, 22, 22, 23, 24,
    24, 25, 26, 26, 27, 27, 28, 29, 29, 30, 30, 30, 31, 32, 32, 33,
    33, 33, 34, 34, 35, 35, 35, 36, 36, 36, 37, 37, 37, 38, 38, 63,
];

#[derive(Clone, Copy)]
struct CtxModel {
    state: u8,
    mps: u8,
}

impl CtxModel {
    /// ITU-T H.265 §9.3.2.2 context variable initialization.
    fn init(init_value: u8, slice_qp: i32) -> Self {
        let slope_idx = i32::from(init_value >> 4);
        let offset_idx = i32::from(init_value & 0x0F);
        let m = slope_idx * 5 - 45;
        let n = (offset_idx << 3) - 16;
        let pre = (((m * slice_qp.clamp(0, 51)) >> 4) + n).clamp(1, 126);
        if pre <= 63 {
            Self {
                state: (63 - pre) as u8,
                mps: 0,
            }
        } else {
            Self {
                state: (pre - 64) as u8,
                mps: 1,
            }
        }
    }
}

/// Minimal ITU-T H.265 arithmetic encoder (Table 9-40/9-41 + carry-propagating byte buffer).
struct CabacEncoder {
    low: u32,
    range: u32,
    bits_left: i32,
    buffered_byte: u8,
    num_buffered_bytes: u32,
    out: Vec<u8>,
}

impl CabacEncoder {
    fn new(out: Vec<u8>) -> Self {
        Self {
            low: 0,
            range: 510,
            bits_left: 23,
            buffered_byte: 0xFF,
            num_buffered_bytes: 0,
            out,
        }
    }

    fn test_and_write_out(&mut self) {
        if self.bits_left < 12 {
            self.write_out();
        }
    }

    fn write_out(&mut self) {
        let lead_byte = self.low >> (24 - self.bits_left);
        self.bits_left += 8;
        self.low &= 0xFFFF_FFFFu32 >> self.bits_left;

        if lead_byte == 0xFF {
            self.num_buffered_bytes += 1;
        } else {
            if self.num_buffered_bytes > 0 {
                let carry = (lead_byte >> 8) as u8;
                let byte = self.buffered_byte.wrapping_add(carry);
                self.buffered_byte = (lead_byte & 0xFF) as u8;
                self.out.push(byte);
                let fill = 0xFFu8.wrapping_add(carry);
                while self.num_buffered_bytes > 1 {
                    self.out.push(fill);
                    self.num_buffered_bytes -= 1;
                }
            } else {
                self.num_buffered_bytes = 1;
                self.buffered_byte = (lead_byte & 0xFF) as u8;
            }
        }
    }

    fn encode_bin(&mut self, ctx: &mut CtxModel, bin: u8) {
        let q_range_idx = ((self.range >> 6) & 3) as usize;
        let r_lps = u32::from(RANGE_TAB_LPS[usize::from(ctx.state)][q_range_idx]);
        self.range -= r_lps;

        if bin != ctx.mps {
            self.low += self.range;
            self.range = r_lps;
            if ctx.state == 0 {
                ctx.mps ^= 1;
            }
            ctx.state = TRANS_IDX_LPS[usize::from(ctx.state)];
        } else if ctx.state < 62 {
            ctx.state += 1;
        }

        while self.range < 256 {
            self.range <<= 1;
            self.low <<= 1;
            self.bits_left -= 1;
            self.test_and_write_out();
        }
    }

    fn encode_bypass(&mut self, bin: u8) {
        self.low <<= 1;
        if bin != 0 {
            self.low += self.range;
        }
        self.bits_left -= 1;
        self.test_and_write_out();
    }

    fn encode_terminate(&mut self, bin: u8) {
        self.range -= 2;
        if bin != 0 {
            self.low += self.range;
            self.range = 2;
        }
        while self.range < 256 {
            self.range <<= 1;
            self.low <<= 1;
            self.bits_left -= 1;
            self.test_and_write_out();
        }
    }

    /// Flushes the remaining CABAC bits, then `rbsp_slice_segment_trailing_bits` (`1` + zero pad).
    fn finish(mut self) -> Vec<u8> {
        if (self.low >> (32 - self.bits_left)) != 0 {
            if self.num_buffered_bytes > 0 {
                self.out.push(self.buffered_byte.wrapping_add(1));
                while self.num_buffered_bytes > 1 {
                    self.out.push(0x00);
                    self.num_buffered_bytes -= 1;
                }
            }
            self.low -= 1u32 << (32 - self.bits_left);
        } else if self.num_buffered_bytes > 0 {
            self.out.push(self.buffered_byte);
            while self.num_buffered_bytes > 1 {
                self.out.push(0xFF);
                self.num_buffered_bytes -= 1;
            }
        }
        let rem_bits = (24 - self.bits_left) as u32;
        let mut bit_buf = BitWriter::new();
        for shift in (0..rem_bits).rev() {
            bit_buf.bit(((self.low >> (shift + 8)) & 1) != 0);
        }
        // The decoder has read this stop bit already when it ends the slice (H.265 §9.3.4.3.5), so
        // without it the last CTU can read past the end, and the NAL unit may end in 0x00.
        bit_buf.rbsp_trailing_bits();
        self.out.extend_from_slice(&bit_buf.bytes);
        self.out
    }
}

/// Encodes `coeff_abs_level_remaining` for `cRiceParam = 0` (H.265 §9.3.3.11, `cTRMax = 4`).
fn encode_abs_level_remaining_rice0(cabac: &mut CabacEncoder, syn_val: u32) {
    if syn_val < 4 {
        for _ in 0..syn_val {
            cabac.encode_bypass(1);
        }
        cabac.encode_bypass(0);
    } else {
        // Prefix = 4 ones (`cTRMax = 4`), followed by EGk(k = cRiceParam + 1 = 1) of (syn_val - 4).
        for _ in 0..4 {
            cabac.encode_bypass(1);
        }
        let mut rem = syn_val - 4;
        let mut k = 1u32;
        while rem >= (1u32 << k) {
            cabac.encode_bypass(1);
            rem -= 1u32 << k;
            k += 1;
        }
        cabac.encode_bypass(0);
        for shift in (0..k).rev() {
            cabac.encode_bypass(((rem >> shift) & 1) as u8);
        }
    }
}

/// Builds the `IDR_W_RADL` slice RBSP (header + CABAC slice data for all 60x34 CTUs).
fn build_idr_slice(key: PatternKey) -> Vec<u8> {
    let mut header = BitWriter::new();
    header.bit(true); // first_slice_segment_in_pic_flag
    header.bit(false); // no_output_of_prior_pics_flag
    header.ue(0); // slice_pic_parameter_set_id
    header.ue(2); // slice_type = 2 (I-slice)
    header.se(0); // slice_qp_delta = 0 -> SliceQpY = 22 -> Qp'Y = 34
    // byte_alignment() before CABAC slice data
    header.bit(true);
    while header.bits != 0 {
        header.bit(false);
    }

    // I-slice (`initType = 0`) CABAC contexts from ITU-T H.265 Tables 9-10..9-32.
    let mut ctx_split_cu = CtxModel::init(139, SLICE_QP_Y); // Table 9-10, ctxIdx 0
    let mut ctx_prev_intra = CtxModel::init(184, SLICE_QP_Y); // Table 9-15, ctxIdx 0
    let mut ctx_chroma_mode = CtxModel::init(63, SLICE_QP_Y); // Table 9-16, ctxIdx 0
    let mut ctx_cbf_chroma = CtxModel::init(94, SLICE_QP_Y); // Table 9-25, ctxIdx 0
    let mut ctx_cbf_luma = CtxModel::init(141, SLICE_QP_Y); // Table 9-24, ctxIdx 1 (trafoDepth=0)
    let mut ctx_last_x = CtxModel::init(111, SLICE_QP_Y); // Table 9-27, ctxIdx 10 (32x32 luma)
    let mut ctx_last_y = CtxModel::init(111, SLICE_QP_Y); // Table 9-27, ctxIdx 10 (32x32 luma)
    let mut ctx_gt1 = CtxModel::init(92, SLICE_QP_Y); // Table 9-31, ctxSet=0, greater1Ctx=1
    let mut ctx_gt2 = CtxModel::init(138, SLICE_QP_Y); // Table 9-32, ctxSet=0

    let mut cabac = CabacEncoder::new(header.bytes);
    let mut above_row = [CHROMA10_NEUTRAL; CTU_COLS];

    for row in 0..CTU_ROWS {
        let mut left_val = CHROMA10_NEUTRAL;
        for (col, above_slot) in above_row.iter_mut().enumerate() {
            // H.265 §8.4.4.2.5 INTRA_DC prediction for a 32x32 luma TB (no boundary filtering).
            let pred = match (col > 0, row > 0) {
                (false, false) => CHROMA10_NEUTRAL,
                (true, false) => left_val,
                (false, true) => *above_slot,
                (true, true) => (left_val + *above_slot + 1) >> 1,
            };
            let target = ctu_luma(key, col, row);
            let delta = i32::from(target) - i32::from(pred);

            // coding_quadtree(log2CbSize=5, cqtDepth=0): do not split 32x32 CTU.
            cabac.encode_bin(&mut ctx_split_cu, 0);
            // prev_intra_luma_pred_flag = 1; MPM list for all-INTRA_DC neighbors is
            // [PLANAR(0), DC(1), ANGULAR26(26)], so mpm_idx = 1 -> truncated unary `10`.
            cabac.encode_bin(&mut ctx_prev_intra, 1);
            cabac.encode_bypass(1);
            cabac.encode_bypass(0);
            // intra_chroma_pred_mode = 4 (DM -> INTRA_DC, bin 0).
            cabac.encode_bin(&mut ctx_chroma_mode, 0);
            // transform_tree(trafoDepth=0): chroma Cb/Cr are constant 512 everywhere (cbf = 0).
            cabac.encode_bin(&mut ctx_cbf_chroma, 0);
            cabac.encode_bin(&mut ctx_cbf_chroma, 0);

            if delta == 0 {
                cabac.encode_bin(&mut ctx_cbf_luma, 0);
            } else {
                cabac.encode_bin(&mut ctx_cbf_luma, 1);
                // residual_coding(log2TrafoSize=5, cIdx=0): single DC coeff at (0, 0).
                cabac.encode_bin(&mut ctx_last_x, 0);
                cabac.encode_bin(&mut ctx_last_y, 0);
                let abs = delta.unsigned_abs();
                if abs == 1 {
                    cabac.encode_bin(&mut ctx_gt1, 0);
                    cabac.encode_bypass(u8::from(delta < 0));
                } else if abs == 2 {
                    cabac.encode_bin(&mut ctx_gt1, 1);
                    cabac.encode_bin(&mut ctx_gt2, 0);
                    cabac.encode_bypass(u8::from(delta < 0));
                } else {
                    cabac.encode_bin(&mut ctx_gt1, 1);
                    cabac.encode_bin(&mut ctx_gt2, 1);
                    cabac.encode_bypass(u8::from(delta < 0));
                    encode_abs_level_remaining_rice0(&mut cabac, abs - 3);
                }
            }

            left_val = target;
            *above_slot = target;

            let is_last = row + 1 == CTU_ROWS && col + 1 == CTU_COLS;
            cabac.encode_terminate(u8::from(is_last));
        }
    }

    cabac.finish()
}

// ----------------------------------------------------------------------------- webOS NDL presenter

#[cfg(target_os = "linux")]
mod live {
    use std::time::{Duration, Instant};

    use nightjar_policy::hdr_calibration::PatternLevels;

    use super::{PATTERN_HEIGHT, PATTERN_WIDTH, PatternKey, encode_key_frame};
    use crate::logf;
    use crate::ndl::{self, HdrInfo, MediaPath};

    /// Number of initial IDR frames pushed when opening or updating a pattern so hardware decoders
    /// that hold a 1–2 frame display pipeline flush the new pattern to screen immediately.
    const UPDATE_BURST: usize = 3;
    /// Delay between burst frames on load/update so NDL's appsrc accepts every frame cleanly.
    const BURST_SPACING: Duration = Duration::from_millis(16);
    /// Some TVs' players take over half a second to get ready after the load, and may never show a
    /// picture fed before (see `load_watch`). Until the player answers, at most this long, the
    /// picture goes out again and a refused one is no failure.
    const READY_WITHIN: Duration = Duration::from_secs(3);
    const READY_SPACING: Duration = Duration::from_millis(100);

    /// When the page's picture goes to the TV's player.
    #[derive(Default)]
    pub(super) struct Feed {
        left: usize,
        next_at: Option<Instant>,
        ready_by: Option<Instant>,
        /// The player answered the load before a picture was sent.
        ready: bool,
    }

    impl Feed {
        pub(super) fn loaded(now: Instant) -> Self {
            Self {
                ready_by: Some(now + READY_WITHIN),
                ..Self::default()
            }
        }

        pub(super) fn show(&mut self, now: Instant) {
            self.left = UPDATE_BURST;
            self.next_at = Some(now);
        }

        pub(super) fn next_at(&self) -> Option<Instant> {
            self.next_at.filter(|_| self.left > 0)
        }

        /// The TV took a picture; `ready`: its player had answered the load before.
        pub(super) fn taken(&mut self, ready: bool, now: Instant) {
            if ready && !self.ready {
                // What went out before may be lost: all of them again, this one included.
                self.ready = true;
                self.left = UPDATE_BURST;
            }
            self.left = self.left.saturating_sub(1);
            let mut spacing = BURST_SPACING;
            if self.left == 0 && !ready && self.ready_by.is_some_and(|by| now < by) {
                self.left = 1;
                spacing = READY_SPACING;
            }
            self.next_at = Some(now + spacing);
        }

        /// The TV refused a picture. Whether to try again.
        pub(super) fn refused(&mut self, now: Instant) -> bool {
            self.next_at = Some(now + READY_SPACING);
            self.ready_by.is_some_and(|by| now < by)
        }
    }

    /// Whether this TV's NDL library can render 10-bit HDR10 calibration patterns (webOS 5+
    /// DirectMedia v2 with `NDL_DirectVideoSetHDRInfo`). Legacy webOS 4 NDL v1 lacks HEVC/HDR10.
    pub fn supported() -> bool {
        ndl::media_path() == MediaPath::DirectMedia
            && ndl::ndl().is_ok_and(ndl::Ndl::supports_hdr_info)
    }

    /// Reads the TV's model identifier from webOS NYX (`product_id`) for the calibration HUD
    /// label, returning an empty string when unavailable (falling back to `"Current display"`).
    pub fn display_name() -> String {
        std::fs::read_to_string("/var/run/nyx/device_info.json")
            .ok()
            .and_then(|raw| parse_product_id(&raw))
            .unwrap_or_default()
    }

    pub(super) fn parse_product_id(json: &str) -> Option<String> {
        let value: serde_json::Value = serde_json::from_str(json).ok()?;
        let id = value.get("product_id")?.as_str()?.trim();
        (!id.is_empty()).then(|| id.to_owned())
    }

    /// Neutral Rec.2020 ST 2084 HDR10 metadata for calibration (`max_display = 10000 nits`,
    /// `min = 0`, `MaxCLL = 0`, `MaxFALL = 0`) so the TV exposes its true hardware clip points.
    #[must_use]
    pub const fn calibration_hdr_info() -> HdrInfo {
        const LUMINANCE_SCALE: u32 = 10_000;
        HdrInfo {
            // SMPTE ST 2086 order: Green, Blue, Red (Rec.2020 primaries in 1/50000 units).
            display_primaries_x0: 8_500,
            display_primaries_y0: 39_850,
            display_primaries_x1: 6_550,
            display_primaries_y1: 2_300,
            display_primaries_x2: 35_400,
            display_primaries_y2: 14_600,
            // D65 white point (0.3127, 0.3290).
            white_point_x: 15_635,
            white_point_y: 16_450,
            max_display_mastering_luminance: 10_000 * LUMINANCE_SCALE,
            min_display_mastering_luminance: 0,
            max_content_light_level: 0,
            max_pic_average_light_level: 0,
            transfer_characteristics: 16, // SMPTE ST 2084 PQ
            color_primaries: 9,           // BT.2020
            matrix_coeffs: 9,             // BT.2020 NCL
        }
    }

    /// Owns an active NDL DirectMedia HDR10 calibration load while `Screen::HdrCalibration` is
    /// open and unloads it cleanly on exit, backgrounding, stream launch, or shutdown.
    #[derive(Default)]
    pub struct Presenter {
        load_gen: Option<u64>,
        last_key: Option<PatternKey>,
        cached_frame: Vec<u8>,
        feed: Feed,
        failed: bool,
    }

    impl Presenter {
        /// Whether the NDL HDR10 video plane is currently active (so the GLES UI window should be
        /// cleared transparent to let the HDR10 video plane show through).
        pub fn active(&self) -> bool {
            self.load_gen.is_some()
        }

        /// Next wake deadline if additional burst frames are still queued to flush the decoder.
        pub fn next_flush_at(&self) -> Option<Instant> {
            self.load_gen.and(self.feed.next_at())
        }

        /// Whether the HDR picture could not start or stopped, until the page is opened again.
        pub fn failed(&self) -> bool {
            self.failed
        }

        /// Reconciles NDL calibration plane ownership with whether `Screen::HdrCalibration` is
        /// currently visible in the foreground. Returns `true` while true HDR10 output is active.
        pub fn sync(&mut self, want_active: bool, pattern: &PatternLevels) -> bool {
            if !want_active {
                self.close();
                return false;
            }
            match ndl::ndl() {
                Ok(ndl) => self.sync_on(ndl, pattern, Instant::now()),
                Err(_) => {
                    self.failed = true;
                    false
                }
            }
        }

        pub(super) fn sync_on(
            &mut self,
            ndl: &ndl::Ndl,
            pattern: &PatternLevels,
            now: Instant,
        ) -> bool {
            if self.failed {
                return false;
            }
            let ready = if self.load_gen.is_none() {
                self.open(ndl, now)
            } else if let Some(error) = ndl.take_player_error() {
                Err(format!("the TV's player reported error {error}"))
            } else {
                Ok(())
            };
            if let Err(why) = ready.and_then(|()| self.show(ndl, pattern, now)) {
                logf!("hdr calibration: no HDR10 picture: {why}");
                self.close_on(ndl);
                self.failed = true;
            }
            self.active()
        }

        /// Sends the page's picture if it is due, without blocking the UI thread.
        fn show(
            &mut self,
            ndl: &ndl::Ndl,
            pattern: &PatternLevels,
            now: Instant,
        ) -> Result<(), String> {
            let key = PatternKey::of(pattern);
            if self.last_key != Some(key) {
                self.cached_frame = encode_key_frame(key);
                self.last_key = Some(key);
                self.feed.show(now);
            }
            if self.next_flush_at().is_none_or(|at| now < at) {
                return Ok(());
            }
            let ready = ndl.load_confirmed();
            match ndl.play_video_checked(&self.cached_frame, || true) {
                Ok(_) => self.feed.taken(ready, now),
                Err(_) if self.feed.refused(now) => {}
                Err(why) => return Err(why),
            }
            Ok(())
        }

        /// On `Err` the caller gives back what is loaded already.
        fn open(&mut self, ndl: &ndl::Ndl, now: Instant) -> Result<(), String> {
            let generation = ndl.load(
                PATTERN_WIDTH as i32,
                PATTERN_HEIGHT as i32,
                ndl::VIDEO_H265,
                2,
            )?;
            self.load_gen = Some(generation);
            self.last_key = None;
            self.feed = Feed::loaded(now);
            ndl.start_hdr(generation, calibration_hdr_info())?;
            logf!(
                "hdr calibration: opened NDL HDR10 video plane ({PATTERN_WIDTH}x{PATTERN_HEIGHT} HEVC Main10, gen={generation})"
            );
            Ok(())
        }

        /// Tears down the NDL HDR10 calibration plane and clears retry suppression for the next
        /// entry into `Screen::HdrCalibration`.
        pub fn close(&mut self) {
            if self.load_gen.is_some()
                && let Ok(ndl) = ndl::ndl()
            {
                self.close_on(ndl);
            }
            self.failed = false;
        }

        fn close_on(&mut self, ndl: &ndl::Ndl) {
            if let Some(generation) = self.load_gen.take() {
                ndl.unload_generation(generation);
                logf!("hdr calibration: closed NDL HDR10 video plane (gen={generation})");
            }
            self.last_key = None;
            self.cached_frame.clear();
            self.feed = Feed::default();
        }
    }

    impl Drop for Presenter {
        fn drop(&mut self) {
            self.close();
        }
    }

    /// Black, as the TV's video before its first picture, until the decoder is free.
    pub fn paint_waiting(ctx: &egui::Context) {
        ctx.layer_painter(egui::LayerId::background()).rect_filled(
            ctx.content_rect(),
            0.0,
            egui::Color32::BLACK,
        );
    }

    /// Paints an 8-bit SDR preview behind the calibration HUD when NDL HDR10 output is
    /// unavailable (fallback parity with desktop's `hdr_calibration_render`).
    pub fn paint_sdr_fallback(ctx: &egui::Context, pattern: &PatternLevels) {
        let rect = ctx.content_rect();
        let painter = ctx.layer_painter(egui::LayerId::background());
        let gray = |v: u8| egui::Color32::from_gray(v);
        painter.rect_filled(rect, 0.0, gray(pattern.surround.sdr_preview));
        let (outer_ctu, inner_ctu) = super::pattern_ctu_rects(pattern.full_frame);
        let to_rect = |ctu: super::CtuRect| {
            let x0 = rect.left()
                + (ctu.col0 as f32 * super::CTU_SIZE as f32 / super::PATTERN_WIDTH as f32)
                    * rect.width();
            let x1 = rect.left()
                + (ctu.col1 as f32 * super::CTU_SIZE as f32 / super::PATTERN_WIDTH as f32)
                    * rect.width();
            let y0 = rect.top()
                + (ctu.row0 as f32 * super::CTU_SIZE as f32 / super::PATTERN_HEIGHT as f32)
                    * rect.height();
            let y1 = rect.top()
                + (ctu.row1 as f32 * super::CTU_SIZE as f32 / super::PATTERN_HEIGHT as f32)
                    * rect.height();
            egui::Rect::from_min_max(egui::pos2(x0, y0), egui::pos2(x1, y1)).intersect(rect)
        };
        if !pattern.full_frame {
            painter.rect_filled(
                to_rect(outer_ctu),
                0.0,
                gray(pattern.outer_patch.sdr_preview),
            );
        }
        painter.rect_filled(
            to_rect(inner_ctu),
            0.0,
            gray(pattern.inner_target.sdr_preview),
        );
    }
}

#[cfg(target_os = "linux")]
pub use live::{Presenter, display_name, paint_sdr_fallback, paint_waiting, supported};

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::hdr_calibration::{CalibrationStep, HdrCalibrationVolume, pattern_for};

    #[test]
    fn pq_maps_to_exact_bt2100_narrow_range_10bit_codes() {
        assert_eq!(pq_to_y10_limited(0.0), 64);
        assert_eq!(pq_to_y10_limited(1.0), 940);
        assert_eq!(pq_to_y10_limited(-1.0), 64);
        assert_eq!(pq_to_y10_limited(2.0), 940);
        assert_eq!(pq_to_y10_limited(f32::NAN), 64);
        // 1000 nits is ~0.7518 PQ -> 64 + 876 * 0.7518 ≈ 723.
        let p = pattern_for(
            CalibrationStep::PeakLuminance,
            HdrCalibrationVolume::DEFAULT,
        );
        assert_eq!(pq_to_y10_limited(p.outer_patch.pq), 723);
        assert!(pq_to_y10_limited(p.inner_target.pq) > 723);
    }

    #[test]
    fn pattern_ctu_rects_cover_10_percent_window_and_full_frame() {
        let (outer, inner) = pattern_ctu_rects(false);
        let outer_w = (outer.col1 - outer.col0) as f64 * f64::from(CTU_SIZE);
        let outer_h = (outer.row1 - outer.row0) as f64 * f64::from(CTU_SIZE);
        let area_ratio =
            (outer_w * outer_h) / (f64::from(PATTERN_WIDTH) * f64::from(PATTERN_HEIGHT));
        assert!((area_ratio - 0.10).abs() < 0.01, "area_ratio={area_ratio}");
        assert!(inner.col0 > outer.col0 && inner.col1 < outer.col1);
        assert!(inner.row0 > outer.row0 && inner.row1 < outer.row1);

        let (full_outer, full_inner) = pattern_ctu_rects(true);
        assert_eq!(
            (
                full_outer.col0,
                full_outer.row0,
                full_outer.col1,
                full_outer.row1
            ),
            (0, 0, CTU_COLS, CTU_ROWS)
        );
        assert_eq!(full_inner, inner);
    }

    /// The arithmetic decoder of ITU-T H.265 §9.3.4.3. It panics where a strict one reads past the end.
    struct CabacDecoder<'a> {
        bytes: &'a [u8],
        bitpos: usize,
        range: u32,
        offset: u32,
    }

    impl<'a> CabacDecoder<'a> {
        fn new(bytes: &'a [u8]) -> Self {
            let mut decoder = Self {
                bytes,
                bitpos: 0,
                range: 510,
                offset: 0,
            };
            for _ in 0..9 {
                decoder.shift();
            }
            decoder
        }

        fn bit_at(&self, at: usize) -> u32 {
            u32::from((self.bytes[at >> 3] >> (7 - (at & 7))) & 1)
        }

        fn shift(&mut self) {
            assert!(self.bitpos < self.bytes.len() * 8, "read past the end");
            self.offset = (self.offset << 1) | self.bit_at(self.bitpos);
            self.bitpos += 1;
        }

        fn renormalize(&mut self) {
            while self.range < 256 {
                self.range <<= 1;
                self.shift();
            }
        }

        fn bin(&mut self, ctx: &mut CtxModel) -> u8 {
            let r_lps =
                u32::from(RANGE_TAB_LPS[usize::from(ctx.state)][((self.range >> 6) & 3) as usize]);
            self.range -= r_lps;
            let mut bin = ctx.mps;
            if self.offset >= self.range {
                self.offset -= self.range;
                self.range = r_lps;
                bin ^= 1;
                if ctx.state == 0 {
                    ctx.mps ^= 1;
                }
                ctx.state = TRANS_IDX_LPS[usize::from(ctx.state)];
            } else if ctx.state < 62 {
                ctx.state += 1;
            }
            self.renormalize();
            bin
        }

        fn bypass(&mut self) -> u8 {
            self.shift();
            let bin = self.offset >= self.range;
            if bin {
                self.offset -= self.range;
            }
            u8::from(bin)
        }

        fn terminate(&mut self) -> u8 {
            self.range -= 2;
            if self.offset >= self.range {
                return 1;
            }
            self.renormalize();
            0
        }

        /// After the last `terminate`: the last bit read is the stop bit, only its padding follows.
        fn assert_ends_here(&self) {
            assert_eq!(self.bit_at(self.bitpos - 1), 1, "no stop bit");
            assert!(self.bytes.len() * 8 - self.bitpos < 8, "bytes left over");
            assert!((self.bitpos..self.bytes.len() * 8).all(|at| self.bit_at(at) == 0));
        }
    }

    #[test]
    fn cabac_encoder_round_trips_against_h265_decoder() {
        // Kinds: 0 with context, 1 bypass, 2 terminate.
        let fixed = [
            (0, 0),
            (0, 1),
            (0, 1),
            (1, 1),
            (1, 0),
            (0, 0),
            (1, 1),
            (0, 1),
            (2, 0),
            (0, 1),
            (1, 0),
            (0, 0),
        ];
        // Every end the low bits can have: a few hundred short runs of all lengths and values.
        for run in 0..512u32 {
            let tail = (0..run % 23).map(|i| {
                let bits = run.wrapping_mul(0x9E37_79B9) >> (i % 29);
                ((bits & 1) as u8, ((bits >> 1) & 1) as u8)
            });
            let ops: Vec<(u8, u8)> = fixed.into_iter().chain(tail).chain([(2, 1)]).collect();
            let mut encoder = CabacEncoder::new(Vec::new());
            let mut ctx = CtxModel::init(141, SLICE_QP_Y);
            for &(kind, bin) in &ops {
                match kind {
                    0 => encoder.encode_bin(&mut ctx, bin),
                    1 => encoder.encode_bypass(bin),
                    _ => encoder.encode_terminate(bin),
                }
            }
            let bytes = encoder.finish();
            let mut decoder = CabacDecoder::new(&bytes);
            let mut ctx = CtxModel::init(141, SLICE_QP_Y);
            for (index, &(kind, want)) in ops.iter().enumerate() {
                let got = match kind {
                    0 => decoder.bin(&mut ctx),
                    1 => decoder.bypass(),
                    _ => decoder.terminate(),
                };
                assert_eq!(got, want, "run {run}, step {index}");
            }
            decoder.assert_ends_here();
        }
    }

    /// Reads a whole slice as the standard says, down to its last bit.
    fn assert_slice_is_strict(key: PatternKey) {
        let slice = build_idr_slice(key);
        assert_ne!(slice.last(), Some(&0), "{key:?} ends in a zero byte");
        // The header with its alignment is one byte: flags, PPS 0, I slice, QP 0.
        assert_eq!(slice[0], 0b1010_1111);
        let mut cabac = CabacDecoder::new(&slice[1..]);
        let ctx = |value| CtxModel::init(value, SLICE_QP_Y);
        let (mut split, mut mpm, mut chroma_mode) = (ctx(139), ctx(184), ctx(63));
        let (mut cbf_chroma, mut cbf_luma) = (ctx(94), ctx(141));
        let (mut last_x, mut last_y) = (ctx(111), ctx(111));
        let (mut gt1, mut gt2) = (ctx(92), ctx(138));
        let mut above = [CHROMA10_NEUTRAL; CTU_COLS];
        for row in 0..CTU_ROWS {
            let mut left = CHROMA10_NEUTRAL;
            for (col, above) in above.iter_mut().enumerate() {
                assert_eq!(cabac.bin(&mut split), 0);
                assert_eq!(cabac.bin(&mut mpm), 1);
                assert_eq!([cabac.bypass(), cabac.bypass()], [1, 0]);
                assert_eq!(cabac.bin(&mut chroma_mode), 0);
                assert_eq!(cabac.bin(&mut cbf_chroma), 0);
                assert_eq!(cabac.bin(&mut cbf_chroma), 0);
                let mut delta = 0;
                if cabac.bin(&mut cbf_luma) == 1 {
                    assert_eq!(cabac.bin(&mut last_x), 0);
                    assert_eq!(cabac.bin(&mut last_y), 0);
                    let mut size = 1 + i32::from(cabac.bin(&mut gt1));
                    if size == 2 {
                        size += i32::from(cabac.bin(&mut gt2));
                    }
                    let negative = cabac.bypass() == 1;
                    if size == 3 {
                        // coeff_abs_level_remaining: up to four ones, then Exp-Golomb of order 1.
                        let mut ones = 0;
                        while cabac.bypass() == 1 {
                            ones += 1;
                        }
                        size += if ones < 4 {
                            ones
                        } else {
                            let low = (0..ones - 3)
                                .fold(0, |low, _| (low << 1) | i32::from(cabac.bypass()));
                            4 + (1 << (ones - 3)) - 2 + low
                        };
                    }
                    delta = if negative { -size } else { size };
                }
                let predicted = match (col > 0, row > 0) {
                    (false, false) => CHROMA10_NEUTRAL,
                    (true, false) => left,
                    (false, true) => *above,
                    (true, true) => (left + *above + 1) >> 1,
                };
                left = u16::try_from(i32::from(predicted) + delta).expect("a luma code");
                *above = left;
                assert_eq!(left, ctu_luma(key, col, row), "{key:?} at {col},{row}");
                let last = row + 1 == CTU_ROWS && col + 1 == CTU_COLS;
                assert_eq!(cabac.terminate() == 1, last, "{key:?} at {col},{row}");
            }
        }
        cabac.assert_ends_here();
    }

    /// Every value of the three steps, as the page can show them.
    fn every_value() -> impl Iterator<Item = (CalibrationStep, HdrCalibrationVolume)> {
        let volume = |min_millinits, peak_nits, max_fall_nits| HdrCalibrationVolume {
            min_millinits,
            peak_nits,
            max_fall_nits,
        };
        (0..=500)
            .map(move |min| (CalibrationStep::MinLuminance, volume(min, 1000, 400)))
            .chain(
                (200..=4000)
                    .map(move |peak| (CalibrationStep::PeakLuminance, volume(0, peak, 200))),
            )
            .chain(
                (100..=2000)
                    .map(move |fall| (CalibrationStep::MaxFullFrame, volume(0, 4000, fall))),
            )
    }

    fn assert_strict((step, volume): (CalibrationStep, HdrCalibrationVolume)) {
        assert_eq!(volume.normalized(), volume);
        assert_slice_is_strict(PatternKey::of(&pattern_for(step, volume)));
    }

    #[test]
    fn a_strict_decoder_reads_the_slices_to_their_stop_bit() {
        every_value().step_by(97).for_each(assert_strict);
        // Without the stop bit these read past the end or never ended.
        every_value()
            .filter(|(step, volume)| {
                *step == CalibrationStep::MaxFullFrame
                    && matches!(volume.max_fall_nits, 102 | 104 | 105 | 114 | 222)
            })
            .for_each(assert_strict);
    }

    #[test]
    #[ignore = "all 6203 values, slow in a debug build"]
    fn a_strict_decoder_reads_every_slice_to_its_stop_bit() {
        assert_eq!(every_value().count(), 6203);
        every_value().for_each(assert_strict);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_refusal_or_a_player_error_gives_the_decoder_back() {
        use crate::ndl::test_support::{
            LOAD_CALLS, REJECT_HDR, REJECT_LOAD, TEST_LOCK, UNLOAD_CALLS, VIDEO_PLAY_CALLS,
            fake_ndl, player_says,
        };
        use std::sync::atomic::Ordering::SeqCst;
        use std::time::Instant;

        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let pattern = pattern_for(
            CalibrationStep::PeakLuminance,
            HdrCalibrationVolume::DEFAULT,
        );
        let now = Instant::now();
        let gave_up = |page: &mut live::Presenter, ndl: &crate::ndl::Ndl, loads| {
            assert!(page.failed() && !page.active() && page.next_flush_at().is_none());
            // It stays with the preview instead of loading again and again.
            assert!(!page.sync_on(ndl, &pattern, now));
            assert_eq!(LOAD_CALLS.load(SeqCst), loads);
        };

        // The TV takes the load but not HDR: no picture goes out.
        let ndl = fake_ndl();
        REJECT_HDR.store(true, SeqCst);
        let mut page = live::Presenter::default();
        assert!(!page.sync_on(&ndl, &pattern, now));
        assert_eq!(UNLOAD_CALLS.load(SeqCst), 1);
        assert_eq!(VIDEO_PLAY_CALLS.load(SeqCst), 0);
        gave_up(&mut page, &ndl, 1);

        // No load, nothing to give back.
        let ndl = fake_ndl();
        REJECT_LOAD.store(true, SeqCst);
        let mut page = live::Presenter::default();
        assert!(!page.sync_on(&ndl, &pattern, now));
        assert_eq!(UNLOAD_CALLS.load(SeqCst), 0);
        let loads = LOAD_CALLS.load(SeqCst);
        gave_up(&mut page, &ndl, loads);

        // The player fails while the picture stands.
        let ndl = fake_ndl();
        let mut page = live::Presenter::default();
        assert!(page.sync_on(&ndl, &pattern, now));
        assert!(page.sync_on(&ndl, &pattern, now) && !page.failed());
        assert_eq!(VIDEO_PLAY_CALLS.load(SeqCst), 1);
        player_says(0x12, 600);
        assert!(!page.sync_on(&ndl, &pattern, now));
        assert_eq!(UNLOAD_CALLS.load(SeqCst), 1);
        gave_up(&mut page, &ndl, 1);

        // The page opened again tries again.
        page.close();
        assert!(!page.failed());
    }

    #[test]
    fn encoded_access_unit_contains_vps_sps_pps_and_idr_nals_without_emulation_hazards() {
        for step in CalibrationStep::ALL {
            let pattern = pattern_for(step, HdrCalibrationVolume::DEFAULT);
            let au = encode_key_frame(PatternKey::of(&pattern));
            assert!(
                au.len() < 4096,
                "step {step:?} unexpectedly large: {} B",
                au.len()
            );
            let mut nal_types = Vec::new();
            let mut i = 0;
            while i + 5 < au.len() {
                if au[i..i + 4] == [0, 0, 0, 1] {
                    nal_types.push((au[i + 4] >> 1) & 0x3F);
                    i += 4;
                } else {
                    // No raw `00 00 00`, `00 00 01`, `00 00 02` inside a NAL payload.
                    if i + 2 < au.len() && au[i] == 0 && au[i + 1] == 0 && au[i + 2] <= 2 {
                        // Only valid if this is the next 4-byte start code (`00 00 00 01`).
                        assert!(
                            i + 3 < au.len() && au[i..i + 4] == [0, 0, 0, 1],
                            "unescaped start code emulation at {i} in {step:?}"
                        );
                    }
                    i += 1;
                }
            }
            assert_eq!(nal_types, vec![32, 33, 34, 19], "step {step:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parses_nyx_device_info_product_id() {
        assert_eq!(
            live::parse_product_id(r#"{"product_id": "OLED65C11LB", "device_name": "o20n"}"#),
            Some("OLED65C11LB".to_owned())
        );
        assert_eq!(live::parse_product_id(r#"{"product_id": "  "}"#), None);
        assert_eq!(live::parse_product_id("not json"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_picture_goes_out_again_until_a_slow_player_is_ready() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let ms = |n| start + Duration::from_millis(n);

        // Ready at once: three pictures, then rest.
        let mut feed = live::Feed::loaded(start);
        assert_eq!(feed.next_at(), None);
        feed.show(start);
        for at in [0, 16, 32] {
            assert_eq!(feed.next_at(), Some(ms(at)));
            feed.taken(true, ms(at));
        }
        assert_eq!(feed.next_at(), None);

        // Ready later, in the middle of the first three or long after: three more from then on.
        for ready_at in [10, 600] {
            let mut feed = live::Feed::loaded(start);
            feed.show(start);
            let mut after = Vec::new();
            while let Some(at) = feed.next_at() {
                let ready = at >= ms(ready_at);
                if ready {
                    after.push(at);
                }
                feed.taken(ready, at);
            }
            assert_eq!(after.len(), 3);
            assert!(after[0] < ms(ready_at + 150));
            assert_eq!(after[2] - after[0], Duration::from_millis(32));
        }

        // A TV that never answers is not fed for ever.
        let mut feed = live::Feed::loaded(start);
        feed.show(start);
        while let Some(at) = feed.next_at() {
            assert!(at < ms(3200));
            feed.taken(false, at);
        }

        // A refusal counts only once the player had time to get ready.
        let mut feed = live::Feed::loaded(start);
        feed.show(start);
        assert!(feed.refused(ms(10)));
        assert_eq!(feed.next_at(), Some(ms(110)));
        assert!(!feed.refused(ms(3000)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn calibration_hdr_metadata_uses_neutral_rec2020_st2084() {
        let info = live::calibration_hdr_info();
        assert_eq!(info.transfer_characteristics, 16);
        assert_eq!(info.color_primaries, 9);
        assert_eq!(info.matrix_coeffs, 9);
        assert_eq!(info.max_display_mastering_luminance, 100_000_000);
        assert_eq!(info.min_display_mastering_luminance, 0);
        assert_eq!(info.max_content_light_level, 0);
        assert_eq!(info.max_pic_average_light_level, 0);
    }

    #[test]
    #[ignore = "requires ffmpeg and ffprobe on PATH"]
    fn ffmpeg_decodes_every_pattern_bit_exact() {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let cases = [
            (
                CalibrationStep::MinLuminance,
                HdrCalibrationVolume {
                    min_millinits: 0,
                    peak_nits: 1000,
                    max_fall_nits: 400,
                },
            ),
            (
                CalibrationStep::MinLuminance,
                HdrCalibrationVolume {
                    min_millinits: 5,
                    peak_nits: 1000,
                    max_fall_nits: 400,
                },
            ),
            (
                CalibrationStep::MinLuminance,
                HdrCalibrationVolume {
                    min_millinits: 500,
                    peak_nits: 1000,
                    max_fall_nits: 400,
                },
            ),
            (
                CalibrationStep::PeakLuminance,
                HdrCalibrationVolume {
                    min_millinits: 0,
                    peak_nits: 200,
                    max_fall_nits: 200,
                },
            ),
            (
                CalibrationStep::PeakLuminance,
                HdrCalibrationVolume {
                    min_millinits: 0,
                    peak_nits: 800,
                    max_fall_nits: 200,
                },
            ),
            (
                CalibrationStep::PeakLuminance,
                HdrCalibrationVolume {
                    min_millinits: 0,
                    peak_nits: 4000,
                    max_fall_nits: 2000,
                },
            ),
            (
                CalibrationStep::MaxFullFrame,
                HdrCalibrationVolume {
                    min_millinits: 0,
                    peak_nits: 1000,
                    max_fall_nits: 100,
                },
            ),
            (
                CalibrationStep::MaxFullFrame,
                HdrCalibrationVolume {
                    min_millinits: 0,
                    peak_nits: 4000,
                    max_fall_nits: 2000,
                },
            ),
        ];

        for (step, vol) in cases {
            let pattern = pattern_for(step, vol);
            let key = PatternKey::of(&pattern);
            let au = encode_key_frame(key);

            // Check VUI / stream metadata with ffprobe.
            let mut probe = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-f",
                    "hevc",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=codec_name,profile,width,height,pix_fmt,color_range,color_space,color_transfer,color_primaries",
                    "-of",
                    "default=nw=1",
                    "-i",
                    "pipe:0",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn ffprobe");
            probe.stdin.take().unwrap().write_all(&au).unwrap();
            let probe_out = probe.wait_with_output().unwrap();
            assert!(
                probe_out.status.success(),
                "ffprobe failed: {}",
                String::from_utf8_lossy(&probe_out.stderr)
            );
            let meta = String::from_utf8_lossy(&probe_out.stdout);
            for expected in [
                "codec_name=hevc",
                "profile=Main 10",
                "width=1920",
                "height=1080",
                "pix_fmt=yuv420p10le",
                "color_range=tv",
                "color_space=bt2020nc",
                "color_transfer=smpte2084",
                "color_primaries=bt2020",
            ] {
                assert!(meta.contains(expected), "missing {expected} in:\n{meta}");
            }

            // Decode to raw 10-bit 4:2:0 pixels with strict error checking.
            let mut dec = Command::new("ffmpeg")
                .args([
                    "-v",
                    "error",
                    "-err_detect",
                    "explode",
                    "-f",
                    "hevc",
                    "-i",
                    "pipe:0",
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "yuv420p10le",
                    "pipe:1",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn ffmpeg");
            dec.stdin.take().unwrap().write_all(&au).unwrap();
            let dec_out = dec.wait_with_output().unwrap();
            assert!(
                dec_out.status.success(),
                "ffmpeg decode failed for {step:?}: {}",
                String::from_utf8_lossy(&dec_out.stderr)
            );
            assert!(
                dec_out.stderr.is_empty(),
                "ffmpeg warnings for {step:?}: {}",
                String::from_utf8_lossy(&dec_out.stderr)
            );

            let y_count = (PATTERN_WIDTH * PATTERN_HEIGHT) as usize;
            let uv_count = y_count / 4;
            assert_eq!(dec_out.stdout.len(), (y_count + 2 * uv_count) * 2);

            for py in 0..PATTERN_HEIGHT as usize {
                let row = py / CTU_SIZE as usize;
                for px in 0..PATTERN_WIDTH as usize {
                    let col = px / CTU_SIZE as usize;
                    let idx = (py * PATTERN_WIDTH as usize + px) * 2;
                    let got = u16::from_le_bytes([dec_out.stdout[idx], dec_out.stdout[idx + 1]]);
                    let want = ctu_luma(key, col, row);
                    assert_eq!(
                        got, want,
                        "luma mismatch at ({px},{py}) CTU ({col},{row}) for {step:?} {vol:?}"
                    );
                }
            }
            let uv_bytes = &dec_out.stdout[y_count * 2..];
            for (i, chunk) in uv_bytes.as_chunks::<2>().0.iter().enumerate() {
                let got = u16::from_le_bytes([chunk[0], chunk[1]]);
                assert_eq!(
                    got, CHROMA10_NEUTRAL,
                    "chroma mismatch at sample {i} for {step:?} {vol:?}"
                );
            }
        }
    }
}
