//! Cross-platform unit tests for macOS VideoToolbox framing, zero-reorder queueing,
//! display-change tracking, and `CADisplayLink` phase-lock timing (#116).

use crate::mac_display::{DisplayLatch, DisplayTiming, DisplayTracker};
use crate::stream::macos_metal_present::PromotionPacer;
use crate::stream::macos_vt::{
    VtCodec, VtFrameMeta, VtPixelFormat, ZeroReorderQueue, annex_b_to_length_prefixed,
    direct_eligible, extract_av1c_config, extract_h264_parameter_sets, extract_hevc_parameter_sets,
    parameter_set_key, select_pixel_format, split_annex_b, vt_direct_wanted,
};
use crate::stream::phase::Phase;

#[test]
fn annex_b_to_avcc_extracts_h264_parameter_sets_and_frames_vcl_slices() {
    // 4-byte start code SPS (0x67), 3-byte start code PPS (0x68), 4-byte start code IDR (0x65).
    let bitstream = [
        0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x2A, // SPS
        0x00, 0x00, 0x01, 0x68, 0xEE, 0x3C, 0x80, // PPS
        0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21, 0xA0, // IDR slice
    ];
    assert_eq!(split_annex_b(&bitstream).len(), 3);
    let sets = extract_h264_parameter_sets(&bitstream);
    assert!(sets.is_complete());
    assert_eq!(sets.sps, vec![vec![0x67, 0x64, 0x00, 0x2A]]);
    assert_eq!(sets.pps, vec![vec![0x68, 0xEE, 0x3C, 0x80]]);

    let avcc = annex_b_to_length_prefixed(VtCodec::H264, &bitstream, true).unwrap();
    assert_eq!(
        avcc,
        vec![0x00, 0x00, 0x00, 0x05, 0x65, 0x88, 0x84, 0x21, 0xA0],
        "SPS/PPS stripped and IDR prefixed with 4-byte big-endian length"
    );
}

#[test]
fn annex_b_to_hvcc_extracts_hevc_parameter_sets_and_strips_aud() {
    // HEVC NAL header byte 0 = (nal_type << 1): VPS=32 (0x40), SPS=33 (0x42), PPS=34 (0x44),
    // AUD=35 (0x46), IDR_W_RADL=19 (0x26).
    let bitstream = [
        0x00, 0x00, 0x00, 0x01, 0x46, 0x01, 0x50, // AUD
        0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0x0C, 0x01, // VPS
        0x00, 0x00, 0x00, 0x01, 0x42, 0x01, 0x01, 0x01, 0x60, // SPS
        0x00, 0x00, 0x01, 0x44, 0x01, 0xC1, 0x72, // PPS
        0x00, 0x00, 0x00, 0x01, 0x26, 0x01, 0xAF, 0x01, 0x02, 0x03, // IDR slice
    ];
    let sets = extract_hevc_parameter_sets(&bitstream);
    assert!(sets.is_complete());
    assert_eq!(sets.vps.len(), 1);
    assert_eq!(sets.sps.len(), 1);
    assert_eq!(sets.pps.len(), 1);

    let hvcc = annex_b_to_length_prefixed(VtCodec::Hevc, &bitstream, true).unwrap();
    assert_eq!(
        hvcc,
        vec![0x00, 0x00, 0x00, 0x06, 0x26, 0x01, 0xAF, 0x01, 0x02, 0x03]
    );
    assert!(annex_b_to_length_prefixed(VtCodec::Av1, &bitstream, true).is_err());
}

#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    bit_pos: usize,
}

impl BitWriter {
    fn write_bits(&mut self, value: u32, count: usize) {
        for i in (0..count).rev() {
            let bit = ((value >> i) & 1) as u8;
            if self.bit_pos.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let shift = 7 - (self.bit_pos % 8);
            *self.bytes.last_mut().unwrap() |= bit << shift;
            self.bit_pos += 1;
        }
    }

    fn write_bool(&mut self, value: bool) {
        self.write_bits(u32::from(value), 1);
    }

    fn finish_obu(mut self) -> Vec<u8> {
        // AV1 trailing_bits(): one '1' bit followed by zero-padding to byte boundary.
        self.write_bool(true);
        let payload = self.bytes;
        assert!(payload.len() < 128);
        let mut obu = vec![0x12, 0x00, 0x0A, payload.len() as u8];
        obu.extend_from_slice(&payload);
        obu
    }
}

#[test]
fn av1_obu_extracts_sequence_header_into_av1c_record() {
    // 1. Live (reduced_still=0) 10-bit 4:2:0 HDR10 Main Profile (seq_profile=0, level=5.1, tier=0).
    let mut hdr10 = BitWriter::default();
    hdr10.write_bits(0, 3); // seq_profile = 0 (Main)
    hdr10.write_bool(false); // still_picture
    hdr10.write_bool(false); // reduced_still_picture_header
    hdr10.write_bool(true); // timing_info_present_flag
    hdr10.write_bits(1001, 32); // num_units_in_display_tick
    hdr10.write_bits(120_000, 32); // time_scale
    hdr10.write_bool(true); // equal_picture_interval
    hdr10.write_bits(0b1, 1); // num_ticks_per_picture_minus_1 = 0 (uvlc)
    hdr10.write_bool(false); // decoder_model_info_present_flag
    hdr10.write_bool(false); // initial_display_delay_present_flag
    hdr10.write_bits(0, 5); // operating_points_cnt_minus_1 = 0
    hdr10.write_bits(0, 12); // operating_point_idc[0]
    hdr10.write_bits(13, 5); // seq_level_idx[0] = 13 (Level 5.1)
    hdr10.write_bits(0, 1); // seq_tier[0] = 0 (Main)
    hdr10.write_bits(11, 4); // frame_width_bits_minus_1 = 11 (12 bits)
    hdr10.write_bits(11, 4); // frame_height_bits_minus_1 = 11 (12 bits)
    hdr10.write_bits(3839, 12); // max_frame_width_minus_1
    hdr10.write_bits(2159, 12); // max_frame_height_minus_1
    hdr10.write_bool(false); // frame_id_numbers_present_flag
    hdr10.write_bits(0, 3); // superblock, filter_intra, intra_edge
    hdr10.write_bits(0, 4); // interintra, masked, warped, dual_filter
    hdr10.write_bool(true); // enable_order_hint
    hdr10.write_bits(0, 2); // jnt_comp, ref_frame_mvs
    hdr10.write_bool(true); // seq_choose_screen_content_tools
    hdr10.write_bool(true); // seq_choose_integer_mv
    hdr10.write_bits(6, 3); // order_hint_bits_minus_1
    hdr10.write_bits(0, 3); // superres, cdef, restoration
    // color_config(): 10-bit HDR10 (BT.2020 / PQ / BT.2020 NCL, colocated chroma)
    hdr10.write_bool(true); // high_bitdepth = true
    hdr10.write_bool(false); // mono_chrome = false
    hdr10.write_bool(true); // color_description_present_flag
    hdr10.write_bits(9, 8); // CP_BT_2020
    hdr10.write_bits(16, 8); // TC_SMPTE_2084 (PQ)
    hdr10.write_bits(9, 8); // MC_BT_2020_NCL
    hdr10.write_bool(false); // color_range (studio)
    hdr10.write_bits(2, 2); // chroma_sample_position = CSP_COLOCATED
    hdr10.write_bool(false); // separate_uv_delta_q
    hdr10.write_bool(false); // film_grain_params_present
    let hdr10_obu = hdr10.finish_obu();
    let av1c_hdr10 =
        extract_av1c_config(&hdr10_obu).expect("live 10-bit 4:2:0 HDR10 Sequence Header");
    assert_eq!(av1c_hdr10.seq_profile, 0);
    assert_eq!(av1c_hdr10.seq_level_idx_0, 13);
    assert_eq!(av1c_hdr10.seq_tier_0, 0);
    assert!(
        av1c_hdr10.high_bitdepth,
        "Main profile 10-bit HDR10 must set high_bitdepth"
    );
    assert!(!av1c_hdr10.twelve_bit && !av1c_hdr10.monochrome);
    assert!(av1c_hdr10.chroma_subsampling_x && av1c_hdr10.chroma_subsampling_y);
    assert_eq!(av1c_hdr10.chroma_sample_position, 2);
    assert_eq!(&av1c_hdr10.bytes[..4], &[0x81, 0x0D, 0x4E, 0x00]);
    assert_eq!(&av1c_hdr10.bytes[4..], &hdr10_obu[2..]);

    // 2. Live (reduced_still=0) 8-bit 4:4:4 High Profile (seq_profile=1, level=4.1, tier=1).
    let mut yuv444_8 = BitWriter::default();
    yuv444_8.write_bits(1, 3); // seq_profile = 1 (High / 4:4:4)
    yuv444_8.write_bool(false); // still_picture
    yuv444_8.write_bool(false); // reduced_still_picture_header
    yuv444_8.write_bool(false); // timing_info_present_flag
    yuv444_8.write_bool(false); // initial_display_delay_present_flag
    yuv444_8.write_bits(0, 5); // operating_points_cnt_minus_1 = 0
    yuv444_8.write_bits(0, 12); // operating_point_idc[0]
    yuv444_8.write_bits(9, 5); // seq_level_idx[0] = 9 (Level 4.1)
    yuv444_8.write_bits(1, 1); // seq_tier[0] = 1 (High)
    yuv444_8.write_bits(10, 4); // frame_width_bits_minus_1 = 10 (11 bits)
    yuv444_8.write_bits(10, 4); // frame_height_bits_minus_1 = 10 (11 bits)
    yuv444_8.write_bits(1919, 11);
    yuv444_8.write_bits(1079, 11);
    yuv444_8.write_bool(false); // frame_id_numbers_present_flag
    yuv444_8.write_bits(0, 3); // superblock, filter_intra, intra_edge
    yuv444_8.write_bits(0, 4); // interintra, masked, warped, dual_filter
    yuv444_8.write_bool(false); // enable_order_hint
    yuv444_8.write_bool(false); // seq_choose_screen_content_tools = 0
    yuv444_8.write_bits(0, 1); // seq_force_screen_content_tools = 0
    yuv444_8.write_bits(0, 3); // superres, cdef, restoration
    // color_config(): 8-bit 4:4:4 (seq_profile == 1 omits mono_chrome bit)
    yuv444_8.write_bool(false); // high_bitdepth = false
    yuv444_8.write_bool(false); // color_description_present_flag
    yuv444_8.write_bool(true); // color_range (full)
    yuv444_8.write_bool(false); // separate_uv_delta_q
    yuv444_8.write_bool(false); // film_grain_params_present
    let yuv444_obu = yuv444_8.finish_obu();
    let av1c_444 = extract_av1c_config(&yuv444_obu).expect("live 8-bit 4:4:4 Sequence Header");
    assert_eq!(av1c_444.seq_profile, 1);
    assert_eq!(av1c_444.seq_level_idx_0, 9);
    assert_eq!(av1c_444.seq_tier_0, 1);
    assert!(
        !av1c_444.high_bitdepth,
        "High profile 8-bit 4:4:4 must NOT set high_bitdepth"
    );
    assert!(!av1c_444.chroma_subsampling_x && !av1c_444.chroma_subsampling_y);
    assert_eq!(av1c_444.chroma_sample_position, 0);
    assert_eq!(&av1c_444.bytes[..4], &[0x81, 0x29, 0x80, 0x00]);
    assert_eq!(&av1c_444.bytes[4..], &yuv444_obu[2..]);

    // 3. Reduced-still (reduced_still=1) 10-bit 4:4:4 High Profile.
    let mut still = BitWriter::default();
    still.write_bits(1, 3); // seq_profile = 1
    still.write_bool(true); // still_picture
    still.write_bool(true); // reduced_still_picture_header
    still.write_bits(13, 5); // seq_level_idx[0] = 13
    still.write_bits(7, 4); // width bits = 8
    still.write_bits(7, 4); // height bits = 8
    still.write_bits(255, 8);
    still.write_bits(255, 8);
    still.write_bits(0, 3); // superblock, filter_intra, intra_edge
    still.write_bits(0, 3); // superres, cdef, restoration
    still.write_bool(true); // high_bitdepth = true
    still.write_bool(false); // color_description_present_flag
    still.write_bool(true); // color_range
    still.write_bool(false); // separate_uv_delta_q
    still.write_bool(false); // film_grain_params_present
    let still_obu = still.finish_obu();
    let av1c_still = extract_av1c_config(&still_obu).expect("reduced-still Sequence Header");
    assert_eq!(av1c_still.seq_profile, 1);
    assert_eq!(av1c_still.seq_level_idx_0, 13);
    assert_eq!(av1c_still.seq_tier_0, 0);
    assert!(av1c_still.high_bitdepth);
    assert!(!av1c_still.chroma_subsampling_x && !av1c_still.chroma_subsampling_y);

    // Corrupt forbidden bit and truncated Sequence Header OBU must fail cleanly.
    assert!(extract_av1c_config(&[0x8A, 0x04, 0, 0, 0, 0]).is_none());
    assert!(extract_av1c_config(&[0x0A, 0x02, 0x00, 0x00]).is_none());
}

#[test]
fn zero_reorder_queue_bounds_depth_at_one_and_drops_stale_or_out_of_order_frames() {
    let mut queue = ZeroReorderQueue::default();
    assert!(queue.is_empty());
    assert!(!queue.push(10_000, "f1"));
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.dropped(), 0);
    // Newer frame evicts unconsumed stale frame immediately.
    assert!(queue.push(20_000, "f2"));
    assert_eq!(queue.len(), 1);
    assert_eq!(queue.dropped(), 1);
    // Out-of-order older PTS is discarded without replacing f2.
    assert!(queue.push(15_000, "stale"));
    assert_eq!(queue.dropped(), 2);
    assert_eq!(queue.take(), Some((20_000, "f2")));
    assert!(queue.is_empty());
}

#[test]
fn pixel_format_selection_covers_420_and_444_eight_and_ten_bit() {
    assert_eq!(
        select_pixel_format(false, false, false),
        VtPixelFormat::Nv12Video
    );
    assert_eq!(
        select_pixel_format(false, false, true),
        VtPixelFormat::Nv12Full
    );
    assert_eq!(
        select_pixel_format(true, false, false),
        VtPixelFormat::P010Video
    );
    assert_eq!(
        select_pixel_format(true, false, true),
        VtPixelFormat::P010Full
    );
    assert_eq!(
        select_pixel_format(false, true, false),
        VtPixelFormat::Yuv444_8Video
    );
    assert_eq!(
        select_pixel_format(false, true, true),
        VtPixelFormat::Yuv444_8Full
    );
    assert_eq!(
        select_pixel_format(true, true, false),
        VtPixelFormat::Yuv444_10Video
    );
    assert_eq!(
        select_pixel_format(true, true, true),
        VtPixelFormat::Yuv444_10Full
    );
    assert_eq!(
        VtPixelFormat::Yuv444_10Video.fourcc(),
        u32::from_be_bytes(*b"x444")
    );
    assert!(VtPixelFormat::Yuv444_10Full.is_ten_bit() && VtPixelFormat::Yuv444_10Full.is_yuv444());
    assert!(vt_direct_wanted(None) && vt_direct_wanted(Some("1")) && !vt_direct_wanted(Some("0")));
}

#[test]
fn display_tracker_detects_display_timing_changes() {
    let promotion = DisplayTiming {
        maximum_frames_per_second: 120,
        minimum_refresh_interval: 1.0 / 120.0,
        maximum_refresh_interval: 1.0 / 24.0,
        display_update_granularity: 1.0 / 240.0,
    };
    let mut tracker = DisplayTracker::default();
    assert!(tracker.update(Some(promotion)));
    assert!(!tracker.update(Some(promotion)));
    let fixed_60 = DisplayTiming {
        maximum_frames_per_second: 60,
        minimum_refresh_interval: 1.0 / 60.0,
        maximum_refresh_interval: 1.0 / 60.0,
        display_update_granularity: 1.0 / 60.0,
    };
    assert!(tracker.update(Some(fixed_60)));
    assert_eq!(tracker.current(), Some(fixed_60));
}

#[test]
fn cadisplaylink_latch_feeds_phase_lock_reports_for_issue_116() {
    let mut phase = Phase::default();
    let period_secs = 1.0 / 120.0;
    let mut reported = None;
    for frame in 0..80u64 {
        let now_us = 1_000_000 + frame * 8_333;
        let ready_us = now_us - 1_500;
        let now_media = 500.0 + frame as f64 * period_secs;
        let latch = DisplayLatch {
            timestamp_secs: now_media - 0.001,
            target_timestamp_secs: now_media + period_secs - 0.001,
            duration_secs: period_secs,
        };
        let timing = PromotionPacer::phase_timing(latch, now_media, now_us);
        assert!(
            timing.is_some(),
            "valid CADisplayLink latch converts to session phase timing"
        );
        if let Some(report) = phase.sample(ready_us, now_us, timing, 0) {
            reported = Some(report);
        }
    }
    let report = reported.expect("phase lock emits report from CADisplayLink latches (#116)");
    assert!(
        report.period_ns.abs_diff(8_333_333) < 20_000,
        "120 Hz period: {:?}",
        report.period_ns
    );
}

#[test]
fn direct_vt_eligibility_filters_codecs_and_chroma_modes() {
    use nightjar_core::sdp::*;
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_H264, 0, false, true),
        Some(VtCodec::H264)
    );
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_H265, 0, false, true),
        Some(VtCodec::Hevc)
    );
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_H265_MAIN10, 0, false, true),
        Some(VtCodec::Hevc)
    );
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_AV1_MAIN8, 0, false, true),
        Some(VtCodec::Av1)
    );
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_AV1_MAIN10, 0, false, true),
        Some(VtCodec::Av1)
    );

    // Excluded modes: PyroWave, native 4:4:4, packed 4:4:4, software-only, env opt-out.
    assert_eq!(direct_eligible(VIDEO_FORMAT_PYROWAVE, 0, false, true), None);
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_H265_REXT8_444, 0, false, true),
        None
    );
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_H265_REXT10_444, 0, false, true),
        None
    );
    assert_eq!(direct_eligible(VIDEO_FORMAT_H265, 1, false, true), None);
    assert_eq!(direct_eligible(VIDEO_FORMAT_H265, 0, true, true), None);
    assert_eq!(direct_eligible(VIDEO_FORMAT_H265, 0, false, false), None);
}

#[test]
fn parameter_set_key_detects_headers_and_changes() {
    let hevc_a = [
        0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0x0C, 0x01, // VPS
        0x00, 0x00, 0x00, 0x01, 0x42, 0x01, 0x01, 0x01, 0x60, // SPS A
        0x00, 0x00, 0x01, 0x44, 0x01, 0xC1, 0x72, // PPS
        0x00, 0x00, 0x00, 0x01, 0x26, 0x01, 0xAF, // IDR
    ];
    let hevc_b = [
        0x00, 0x00, 0x00, 0x01, 0x40, 0x01, 0x0C, 0x01, // VPS
        0x00, 0x00, 0x00, 0x01, 0x42, 0x01, 0x01, 0x01, 0x61, // SPS B
        0x00, 0x00, 0x01, 0x44, 0x01, 0xC1, 0x72, // PPS
        0x00, 0x00, 0x00, 0x01, 0x26, 0x01, 0xAF, // IDR
    ];
    let p_frame = [0x00, 0x00, 0x00, 0x01, 0x02, 0x01, 0x55];
    let key_a = parameter_set_key(VtCodec::Hevc, &hevc_a).expect("keyframe has VPS/SPS/PPS");
    let key_b =
        parameter_set_key(VtCodec::Hevc, &hevc_b).expect("updated keyframe has VPS/SPS/PPS");
    assert_ne!(key_a, key_b);
    assert_eq!(parameter_set_key(VtCodec::Hevc, &p_frame), None);
}

#[test]
fn vt_frame_meta_maps_sdr_and_hdr_setup_into_frame_info() {
    use nightjar_core::sdp::*;
    use nightjar_core::session::VideoSetup;
    let hdr_setup = VideoSetup {
        format: VIDEO_FORMAT_H265_MAIN10,
        width: 2560,
        height: 1440,
        fps: 120,
        chroma_packing: 0,
        logical_width: 2560,
        logical_height: 1440,
        color_space: COLORSPACE_REC_2020,
        color_range: COLOR_RANGE_FULL,
    };
    let info = VtFrameMeta::from_setup(2560, 1440, &hdr_setup, 42).to_frame_info();
    assert_eq!(info.kind, crate::media::FRAME_VIDEOTOOLBOX);
    assert_eq!(info.ten_bit, 1);
    assert_eq!(info.color_space, 9);
    assert_eq!(info.color_range, 2);
    assert_eq!(info.color_trc, 0, "BT.2020 10-bit setup alone does not prove PQ (10-bit SDR uses the same shape)");
    assert_eq!(info.pts, 42);

    let sdr_setup = VideoSetup {
        format: VIDEO_FORMAT_H265,
        color_space: COLORSPACE_REC_709,
        color_range: COLOR_RANGE_LIMITED,
        ..hdr_setup
    };
    let sdr = VtFrameMeta::from_setup(1920, 1088, &sdr_setup, 7).to_frame_info();
    assert_eq!(sdr.ten_bit, 0);
    assert_eq!(sdr.width, 1920);
    assert_eq!(sdr.height, 1088);
    assert_eq!(sdr.color_space, 1);
    assert_eq!(sdr.color_range, 1);
    assert_eq!(sdr.color_trc, 1);

    // CoreVideo buffer attachments override setup (HLG and 10-bit BT.2020 SDR).
    use crate::stream::macos_vt::{
        VtColorInfo, annex_b_to_length_prefixed_au, strip_av1_temporal_delimiters,
    };
    let hlg = VtFrameMeta::from_buffer_or_setup(
        2560,
        1440,
        VtColorInfo {
            color_space: 9,
            color_range: 1,
            color_trc: 18,
            ten_bit: Some(1),
        },
        &hdr_setup,
        99,
    );
    assert_eq!((hlg.color_space, hlg.color_range, hlg.color_trc, hlg.ten_bit), (9, 1, 18, 1));
    let sdr10 = VtFrameMeta::from_buffer_or_setup(
        2560,
        1440,
        VtColorInfo {
            color_space: 9,
            color_range: 1,
            color_trc: 1,
            ten_bit: Some(1),
        },
        &hdr_setup,
        100,
    );
    assert_eq!(sdr10.color_trc, 1, "10-bit BT.2020 SDR keeps BT.709 transfer");
    let sdr10_bt2020_trc = VtFrameMeta::from_buffer_or_setup(
        2560,
        1440,
        VtColorInfo {
            color_space: 9,
            color_range: 1,
            color_trc: 14,
            ten_bit: Some(1),
        },
        &hdr_setup,
        101,
    );
    assert_eq!(
        sdr10_bt2020_trc.color_trc, 14,
        "10-bit BT.2020 SDR preserves ITU-R BT.2020 transfer (14) instead of falling back to PQ (16)"
    );
    let linear_trc = VtFrameMeta::from_buffer_or_setup(
        2560,
        1440,
        VtColorInfo {
            color_space: 9,
            color_range: 1,
            color_trc: 8,
            ten_bit: Some(1),
        },
        &hdr_setup,
        102,
    );
    assert_eq!(
        linear_trc.color_trc, 8,
        "Linear transfer (8) is preserved instead of falling back to PQ (16)"
    );
    let unspecified = VtFrameMeta::from_buffer_or_setup(
        2560,
        1440,
        VtColorInfo {
            color_space: 9,
            color_range: 1,
            color_trc: 0,
            ten_bit: Some(1),
        },
        &hdr_setup,
        103,
    );
    assert_eq!(unspecified.color_trc, 0, "no transfer anywhere stays unspecified, never fabricated PQ");

    // Trailing 0x00 padding trimmed in Annex-B, and param-set-only AU yields Ok(None).
    let param_only = [
        0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x2A, 0x00, 0x00,
        0x00, 0x00, 0x01, 0x68, 0xEE, 0x3C, 0x80, 0x00,
    ];
    let units = split_annex_b(&param_only);
    assert_eq!(units.len(), 2);
    assert_eq!(units[0].payload, &[0x67, 0x64, 0x00, 0x2A]);
    assert_eq!(units[1].payload, &[0x68, 0xEE, 0x3C, 0x80]);
    assert_eq!(
        annex_b_to_length_prefixed_au(VtCodec::H264, &param_only, true),
        Ok(None)
    );

    // AV1 temporal delimiter OBU (0x12, 0x00) is stripped while preserving payload OBUs.
    let av1_with_td = [0x12, 0x00, 0x0A, 0x02, 0xAA, 0xBB];
    assert_eq!(
        strip_av1_temporal_delimiters(&av1_with_td),
        vec![0x0A, 0x02, 0xAA, 0xBB]
    );
}
