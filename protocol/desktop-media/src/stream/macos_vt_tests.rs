//! Cross-platform unit tests for macOS VideoToolbox framing, zero-reorder queueing,
//! display-change tracking, and `CADisplayLink` phase-lock timing (#116).

use crate::mac_display::{DisplayLatch, DisplayTiming, DisplayTracker};
use crate::stream::macos_metal_present::PromotionPacer;
use crate::stream::macos_vt::{
    VtAcceleration, VtCodec, VtColorInfo, VtDolbyVision, VtFrameMeta, VtPixelFormat,
    VtPresentRoute, ZeroReorderQueue, annex_b_to_length_prefixed, direct_eligible,
    extract_av1c_config, extract_dynamic_metadata, extract_h264_parameter_sets,
    extract_hevc_parameter_sets, parameter_set_key, prepare_sample, select_pixel_format,
    split_annex_b, tells_av1_color, vt_actual_format_matches, vt_direct_wanted, vt_present_route,
    vt_rung_admits, vt444_kernel_parameters,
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
fn av1_borrows_contiguous_samples_and_gathers_only_split_payloads() {
    let mut scratch = Vec::new();
    let frame = [0x32, 2, 0xab, 0xcd];
    let prefixed = [0x12, 0, 0x16, 0, 0, 0x32, 2, 0xab, 0xcd];
    let surrounded = [0x12, 0, 0x32, 2, 0xab, 0xcd, 0x12, 0, 0x12, 0];
    for (input, expected) in [
        (&frame[..], &frame[..]),
        (&prefixed, &prefixed[5..]),
        (&prefixed[..5], &prefixed[5..5]),
        (&surrounded, &surrounded[2..6]),
    ] {
        let (bytes, _) = prepare_sample(VtCodec::Av1, input, &mut scratch).unwrap();
        assert_eq!(bytes, expected);
        assert_eq!(bytes.as_ptr(), expected.as_ptr());
        assert_eq!(scratch.capacity(), 0);
    }

    let split = [0x0a, 1, 0x55, 0x12, 0, 0x32, 2, 0xab, 0xcd];
    let (bytes, _) = prepare_sample(VtCodec::Av1, &split, &mut scratch).unwrap();
    assert_eq!(bytes, [0x0a, 1, 0x55, 0x32, 2, 0xab, 0xcd]);
    // A bad final OBU after a gap must restore even the delimiters.
    for tail in [&[0x80][..], &[0x36], &[0x32, 0x80], &[0x32, 2, 0xab]] {
        let malformed = [&split[..], tail].concat();
        let (bytes, _) = prepare_sample(VtCodec::Av1, &malformed, &mut scratch).unwrap();
        assert_eq!(bytes, malformed);
    }
}

#[test]
fn av1_frames_in_two_parts_reach_videotoolbox_as_one() {
    let mut scratch = vec![9; 40];
    let parts = [
        0x12, 0, 0x0a, 1, 0x55, 0x1a, 2, 0x10, 0x88, 0x2a, 2, 1, 0x80, 0x22, 3, 7, 0, 0x80,
    ];
    let (bytes, _) = prepare_sample(VtCodec::Av1, &parts, &mut scratch).unwrap();
    let joined = [0x0a, 1, 0x55, 0x2a, 2, 1, 0x80, 0x32, 5, 0x10, 0x80, 7, 0, 0x80];
    assert_eq!(bytes, joined);
}

#[test]
fn sample_preparation_resets_metadata_and_skips_header_only_frames() {
    let mut scratch = Vec::new();
    let mut hdr = hevc_hdr10plus_sei_au([9200, 100, 100]);
    hdr.extend(hevc_hdr10plus_sei_au([5000, 100, 100]));
    let (_, metadata) = prepare_sample(VtCodec::Hevc, &hdr, &mut scratch).unwrap();
    assert_eq!(metadata.hdr10_plus_peak, Some(920.0));
    let (bytes, metadata) =
        prepare_sample(VtCodec::Hevc, &[0, 0, 1, 2, 1, 3], &mut scratch).unwrap();
    assert_eq!(bytes, [0, 0, 0, 3, 2, 1, 3]);
    assert_eq!(metadata, Default::default());
    let (bytes, _) = prepare_sample(VtCodec::H264, &[0, 0, 1, 0x67, 1], &mut scratch).unwrap();
    assert!(bytes.is_empty());
    assert!(prepare_sample(VtCodec::Hevc, &[0, 0, 1], &mut scratch).is_err());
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
    assert_eq!(
        av1c_hdr10.color,
        [9, 16, 9],
        "BT.2020, PQ, BT.2020 for the format description"
    );
    // VideoToolbox marks an AV1 picture as SDR unless told, so every device tells an HDR stream's.
    assert!(tells_av1_color(av1c_hdr10.color, false), "PQ");
    assert!(tells_av1_color([9, 18, 9], false), "HLG");
    assert!(!tells_av1_color([1, 1, 1], false), "SDR as before");
    assert!(tells_av1_color([1, 1, 1], true), "iPhone Duo tells both");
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
fn vt_present_route_sends_sdr_444_to_the_metal_presenter_and_refuses_hdr_444() {
    // Every native 4:4:4 fourcc VideoToolbox delivers, SDR on the `"metal"` renderer:
    // the Metal presenter. On the `"gpu"` renderer every transfer takes the plane
    // shader instead (it converts HDR/HLG itself).
    for format in [
        VtPixelFormat::Yuv444_8Video,
        VtPixelFormat::Yuv444_8Full,
        VtPixelFormat::Yuv444_10Video,
        VtPixelFormat::Yuv444_10Full,
    ] {
        assert_eq!(
            vt_present_route(format.fourcc(), 1, false, false),
            VtPresentRoute::MetalBiplanar444,
            "{format:?} SDR on metal"
        );
        for (trc, hdr) in [(1, false), (16, false), (18, false), (1, true), (16, true)] {
            assert_eq!(
                vt_present_route(format.fourcc(), trc, hdr, true),
                VtPresentRoute::GpuPlanes444,
                "{format:?} trc {trc} hdr {hdr} on gpu"
            );
        }
        // On `"metal"`, shown as HDR or carrying a PQ/HLG transfer even when not shown
        // as HDR: refused visibly (sticky FFmpeg), never drawn through the SDR kernel.
        assert_eq!(
            vt_present_route(format.fourcc(), 16, false, false),
            VtPresentRoute::RefuseHdr444,
            "{format:?} PQ"
        );
        assert_eq!(
            vt_present_route(format.fourcc(), 18, false, false),
            VtPresentRoute::RefuseHdr444,
            "{format:?} HLG"
        );
        assert_eq!(
            vt_present_route(format.fourcc(), 1, true, false),
            VtPresentRoute::RefuseHdr444,
            "{format:?} shown as HDR"
        );
    }
    // 4:2:0, the legacy unknown and an unrecognized fourcc keep the SDL wrap in every
    // transfer on either renderer: inferring NV12/P010 there is the pre-existing
    // behaviour (the wrap's Metal-renderer requirement refuses visibly on `"gpu"`).
    for fourcc in [
        VtPixelFormat::Nv12Video.fourcc(),
        VtPixelFormat::Nv12Full.fourcc(),
        VtPixelFormat::P010Video.fourcc(),
        VtPixelFormat::P010Full.fourcc(),
        0,
        u32::from_be_bytes(*b"zzzz"),
    ] {
        for (trc, hdr) in [(1, false), (16, true), (18, true)] {
            for gpu in [false, true] {
                assert_eq!(
                    vt_present_route(fourcc, trc, hdr, gpu),
                    VtPresentRoute::SdlWrap,
                    "fourcc {fourcc:#x} trc {trc} hdr {hdr} gpu {gpu}"
                );
            }
        }
    }
}

#[test]
fn vt_rung_admits_metal_always_and_gpu_only_native_444() {
    use nightjar_core::sdp::*;
    // The `"metal"` renderer admits every format (`direct_eligible` decides codecs
    // and packing); the `"gpu"` renderer admits native 4:4:4 only, because its
    // presenter there is the plane shader and a 4:2:0 picture has no route on it.
    for format in [
        VIDEO_FORMAT_H264,
        VIDEO_FORMAT_H265_MAIN10,
        VIDEO_FORMAT_AV1_MAIN8,
        VIDEO_FORMAT_H264_HIGH8_444,
        VIDEO_FORMAT_H265_REXT8_444,
        VIDEO_FORMAT_H265_REXT10_444,
        VIDEO_FORMAT_AV1_HIGH10_444,
    ] {
        assert!(
            vt_rung_admits(true, false, format),
            "metal format {format:#x}"
        );
        assert!(
            vt_rung_admits(true, true, format),
            "metal+gpu format {format:#x}"
        );
    }
    for format in [
        VIDEO_FORMAT_H264_HIGH8_444,
        VIDEO_FORMAT_H265_REXT8_444,
        VIDEO_FORMAT_H265_REXT10_444,
        VIDEO_FORMAT_AV1_HIGH8_444,
        VIDEO_FORMAT_AV1_HIGH10_444,
    ] {
        assert!(
            vt_rung_admits(false, true, format),
            "gpu 444 format {format:#x}"
        );
    }
    for format in [
        VIDEO_FORMAT_H264,
        VIDEO_FORMAT_H265,
        VIDEO_FORMAT_H265_MAIN10,
        VIDEO_FORMAT_AV1_MAIN8,
        VIDEO_FORMAT_AV1_MAIN10,
    ] {
        assert!(
            !vt_rung_admits(false, true, format),
            "gpu 420 format {format:#x}"
        );
    }
    assert!(!vt_rung_admits(false, false, VIDEO_FORMAT_H265_REXT10_444));
    assert!(!vt_rung_admits(false, false, VIDEO_FORMAT_H264));
}

#[test]
fn vt444_kernel_parameters_map_8_and_10_bit_ranges_onto_code_values() {
    use nightjar_core::sdp::*;
    use nightjar_core::session::VideoSetup;
    // The kernel's luma and chroma: (sample - offset) * scale, as `vt444_presenter.m`
    // computes it, for the meta `from_setup` builds from each negotiated shape.
    let luma = |p: &[f32; 8], sample: f32| (sample - p[0]) * p[1];
    let chroma = |p: &[f32; 8], sample: f32| (sample - p[2]) * p[3];
    let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let setup = |format: u32, range: i32| VideoSetup {
        format,
        width: 3840,
        height: 2160,
        fps: 60,
        chroma_packing: 0,
        logical_width: 3840,
        logical_height: 2160,
        color_space: COLORSPACE_REC_709,
        color_range: range,
    };
    // 8-bit native 4:4:4, limited and full range.
    let video = vt444_kernel_parameters(&VtFrameMeta::from_setup(
        3840,
        2160,
        &setup(VIDEO_FORMAT_H264_HIGH8_444, COLOR_RANGE_LIMITED),
        1,
    ));
    assert!(close(luma(&video, 16.0 / 255.0), 0.0) && close(luma(&video, 235.0 / 255.0), 1.0));
    assert!(close(chroma(&video, 128.0 / 255.0), 0.0) && close(chroma(&video, 240.0 / 255.0), 0.5));
    let full = vt444_kernel_parameters(&VtFrameMeta::from_setup(
        3840,
        2160,
        &setup(VIDEO_FORMAT_H264_HIGH8_444, COLOR_RANGE_FULL),
        2,
    ));
    assert!(close(luma(&full, 0.0), 0.0) && close(luma(&full, 1.0), 1.0));
    assert!(close(chroma(&full, 128.0 / 255.0), 0.0));
    // 10-bit native 4:4:4: samples sit in the high ten bits of the 16-bit planes, so a
    // code v arrives as (v << 6) / 65535 — the same fact MetalFX's conversion relies on.
    let sample10 = |v: f32| v * 64.0 / 65535.0;
    let video10 = vt444_kernel_parameters(&VtFrameMeta::from_setup(
        3840,
        2160,
        &setup(VIDEO_FORMAT_H265_REXT10_444, COLOR_RANGE_LIMITED),
        3,
    ));
    assert!(
        close(luma(&video10, sample10(64.0)), 0.0) && close(luma(&video10, sample10(940.0)), 1.0)
    );
    assert!(
        close(chroma(&video10, sample10(512.0)), 0.0)
            && close(chroma(&video10, sample10(960.0)), 0.5)
    );
    let full10 = vt444_kernel_parameters(&VtFrameMeta::from_setup(
        3840,
        2160,
        &setup(VIDEO_FORMAT_AV1_HIGH10_444, COLOR_RANGE_FULL),
        4,
    ));
    assert!(
        close(luma(&full10, sample10(0.0)), 0.0) && close(luma(&full10, sample10(1023.0)), 1.0)
    );
    // Matrices: BT.601 for spaces 5/6, BT.2020 for spaces 9/10, and BT.709 otherwise.
    for (space, expected) in [
        (5, [1.402, -0.3441, -0.7141, 1.772]),
        (6, [1.402, -0.3441, -0.7141, 1.772]),
        (9, [1.4746, -0.1646, -0.5714, 1.8814]),
        (10, [1.4746, -0.1646, -0.5714, 1.8814]),
        (1, [1.5748, -0.1873, -0.4681, 1.8556]),
        (2, [1.5748, -0.1873, -0.4681, 1.8556]),
    ] {
        let mut meta = VtFrameMeta::from_setup(
            3840,
            2160,
            &setup(VIDEO_FORMAT_H264_HIGH8_444, COLOR_RANGE_LIMITED),
            5,
        );
        meta.color_space = space;
        let p = vt444_kernel_parameters(&meta);
        for (got, want) in p[4..].iter().zip(expected) {
            assert!(
                close(*got, want),
                "space {space}: {:?} against {expected:?}",
                &p[4..]
            );
        }
    }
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
fn promotion_phase_tracks_actual_cadence_on_a_120_hz_panel() {
    let mut phase = Phase::default();
    let mut now_us = 1_000_000;
    for (hz, expected_ns) in [
        (120, 8_333_333),
        (60, 16_666_667),
        (80, 12_500_000),
        (120, 8_333_333),
    ] {
        let mut last_report = None;
        for frame in 0..hz {
            now_us += 1_000_000 / hz;
            let now = now_us as f64 / 1e6;
            // Alternating rounding errors must not continually reset SlackWindow.
            let jitter = if frame % 2 == 0 { 1e-9 } else { -1e-9 };
            let latch = DisplayLatch {
                timestamp_secs: now,
                target_timestamp_secs: now + 1.0 / hz as f64 + jitter,
                duration_secs: 1.0 / 120.0,
            };
            let timing = PromotionPacer::phase_timing(latch, now, now_us);
            assert_eq!(timing, Some((now_us as i64, expected_ns)));
            if let Some(report) = phase.sample(now_us - 1500, now_us, timing, 0) {
                last_report = Some(report.period_ns);
            }
        }
        assert_eq!(last_report, Some(expected_ns as u32));
    }
}

#[test]
fn display_link_keeps_the_nominal_fallback_but_rejects_bad_samples() {
    let latch = DisplayLatch {
        timestamp_secs: 1.0,
        target_timestamp_secs: 1.0,
        duration_secs: 1.0 / 60.0,
    };
    assert_eq!(latch.to_phase_timing(1.0, 1000), Some((1000, 16_666_667)));
    assert_eq!(latch.to_phase_timing(1.2, 1000), None);
    for target_timestamp_secs in [0.99, 1.0001, 1.25, f64::NAN] {
        let bad = DisplayLatch {
            target_timestamp_secs,
            ..latch
        };
        assert_eq!(bad.to_phase_timing(1.0, 1000), None);
    }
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

    // Native unpacked 4:4:4 is admitted in every codec at 8 and 10 bits: VideoToolbox
    // delivers it biplanar (444v/444f/x444/xf44) and the Metal biplanar presenter
    // draws it (an HDR picture is refused at present time, not here).
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_H264_HIGH8_444, 0, false, true),
        Some(VtCodec::H264)
    );
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_H265_REXT8_444, 0, false, true),
        Some(VtCodec::Hevc)
    );
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_H265_REXT10_444, 0, false, true),
        Some(VtCodec::Hevc)
    );
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_AV1_HIGH8_444, 0, false, true),
        Some(VtCodec::Av1)
    );
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_AV1_HIGH10_444, 0, false, true),
        Some(VtCodec::Av1)
    );

    // Excluded modes: PyroWave (444 included), packed 4:4:4 (in 420 too: packing is
    // never a plain CVPixelBuffer surface), software-only, env opt-out.
    assert_eq!(direct_eligible(VIDEO_FORMAT_PYROWAVE, 0, false, true), None);
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_PYROWAVE_MAIN10_444, 0, false, true),
        None
    );
    assert_eq!(
        direct_eligible(VIDEO_FORMAT_H265_REXT8_444, 1, false, true),
        None,
        "packed native 4:4:4 stays with FFmpeg's packed path"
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
    assert_eq!(
        info.color_trc, 0,
        "BT.2020 10-bit setup alone does not prove PQ (10-bit SDR uses the same shape)"
    );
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
            pixel_format: 0,
        },
        &hdr_setup,
        99,
    );
    assert_eq!(
        (hlg.color_space, hlg.color_range, hlg.color_trc, hlg.ten_bit),
        (9, 1, 18, 1)
    );
    let sdr10 = VtFrameMeta::from_buffer_or_setup(
        2560,
        1440,
        VtColorInfo {
            color_space: 9,
            color_range: 1,
            color_trc: 1,
            ten_bit: Some(1),
            pixel_format: 0,
        },
        &hdr_setup,
        100,
    );
    assert_eq!(
        sdr10.color_trc, 1,
        "10-bit BT.2020 SDR keeps BT.709 transfer"
    );
    let sdr10_bt2020_trc = VtFrameMeta::from_buffer_or_setup(
        2560,
        1440,
        VtColorInfo {
            color_space: 9,
            color_range: 1,
            color_trc: 14,
            ten_bit: Some(1),
            pixel_format: 0,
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
            pixel_format: 0,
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
            pixel_format: 0,
        },
        &hdr_setup,
        103,
    );
    assert_eq!(
        unspecified.color_trc, 0,
        "no transfer anywhere stays unspecified, never fabricated PQ"
    );

    // Trailing 0x00 padding trimmed in Annex-B, and param-set-only AU yields Ok(None).
    let param_only = [
        0x00, 0x00, 0x00, 0x01, 0x67, 0x64, 0x00, 0x2A, 0x00, 0x00, 0x00, 0x00, 0x01, 0x68, 0xEE,
        0x3C, 0x80, 0x00,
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

#[test]
fn vt_frame_meta_carries_the_session_pixel_format_and_no_dynamic_metadata_by_default() {
    use nightjar_core::sdp::*;
    use nightjar_core::session::VideoSetup;
    let base = VideoSetup {
        format: VIDEO_FORMAT_H265_REXT10_444,
        width: 3840,
        height: 2160,
        fps: 60,
        chroma_packing: 0,
        logical_width: 3840,
        logical_height: 2160,
        color_space: COLORSPACE_REC_709,
        color_range: COLOR_RANGE_LIMITED,
    };
    // 10-bit native 4:4:4, limited range.
    let meta = VtFrameMeta::from_setup(3840, 2160, &base, 1);
    assert_eq!(meta.pixel_format, VtPixelFormat::Yuv444_10Video.fourcc());
    assert_eq!(meta.ten_bit, 1);
    assert_eq!(meta.hdr10_plus_peak, None);
    assert_eq!(meta.dolby_vision, None);

    // The same format at full range, and 8-bit 4:4:4 in the other two codecs.
    let full = VideoSetup {
        color_range: COLOR_RANGE_FULL,
        ..base
    };
    assert_eq!(
        VtFrameMeta::from_setup(3840, 2160, &full, 2).pixel_format,
        VtPixelFormat::Yuv444_10Full.fourcc()
    );
    for (format, want) in [
        (VIDEO_FORMAT_H265_REXT8_444, VtPixelFormat::Yuv444_8Video),
        (VIDEO_FORMAT_H264_HIGH8_444, VtPixelFormat::Yuv444_8Video),
        (VIDEO_FORMAT_AV1_HIGH8_444, VtPixelFormat::Yuv444_8Video),
        (VIDEO_FORMAT_AV1_HIGH10_444, VtPixelFormat::Yuv444_10Video),
        (VIDEO_FORMAT_H265_MAIN10, VtPixelFormat::P010Video),
        (VIDEO_FORMAT_H264, VtPixelFormat::Nv12Video),
    ] {
        let setup = VideoSetup { format, ..base };
        assert_eq!(
            VtFrameMeta::from_setup(3840, 2160, &setup, 3).pixel_format,
            want.fourcc(),
            "format {format:#x}"
        );
    }

    // FourCC round-trip for every table entry; legacy unknown stays unknown.
    for format in [
        VtPixelFormat::Nv12Video,
        VtPixelFormat::Nv12Full,
        VtPixelFormat::P010Video,
        VtPixelFormat::P010Full,
        VtPixelFormat::Yuv444_8Video,
        VtPixelFormat::Yuv444_8Full,
        VtPixelFormat::Yuv444_10Video,
        VtPixelFormat::Yuv444_10Full,
    ] {
        assert_eq!(VtPixelFormat::from_fourcc(format.fourcc()), Some(format));
    }
    assert_eq!(VtPixelFormat::from_fourcc(0), None);
    assert_eq!(
        VtPixelFormat::from_fourcc(u32::from_be_bytes(*b"zzzz")),
        None
    );
}

#[test]
fn vt_actual_format_match_is_exact_and_unknown_never_matches() {
    use nightjar_core::sdp::*;
    use nightjar_core::session::VideoSetup;
    for format in [
        VtPixelFormat::Nv12Video,
        VtPixelFormat::Nv12Full,
        VtPixelFormat::P010Video,
        VtPixelFormat::P010Full,
        VtPixelFormat::Yuv444_8Video,
        VtPixelFormat::Yuv444_8Full,
        VtPixelFormat::Yuv444_10Video,
        VtPixelFormat::Yuv444_10Full,
    ] {
        assert!(
            vt_actual_format_matches(format, format.fourcc()),
            "{format:?} matches its own FourCC"
        );
        assert!(
            !vt_actual_format_matches(format, 0),
            "{format:?} never matches the unknown format"
        );
    }
    // One step away in depth or range is a mismatch, never a presentation.
    assert!(!vt_actual_format_matches(
        VtPixelFormat::Nv12Video,
        VtPixelFormat::Nv12Full.fourcc()
    ));
    assert!(!vt_actual_format_matches(
        VtPixelFormat::P010Video,
        VtPixelFormat::Nv12Video.fourcc()
    ));
    assert!(!vt_actual_format_matches(
        VtPixelFormat::Yuv444_8Video,
        VtPixelFormat::Nv12Video.fourcc()
    ));

    // The actual buffer format is stamped into the frame meta; absent falls back.
    let setup = VideoSetup {
        format: VIDEO_FORMAT_H265,
        width: 1920,
        height: 1080,
        fps: 60,
        chroma_packing: 0,
        logical_width: 1920,
        logical_height: 1080,
        color_space: COLORSPACE_REC_709,
        color_range: COLOR_RANGE_LIMITED,
    };
    let actual = VtFrameMeta::from_buffer_or_setup(
        1920,
        1080,
        VtColorInfo {
            color_space: 1,
            color_range: 1,
            color_trc: 1,
            ten_bit: Some(0),
            pixel_format: VtPixelFormat::Nv12Full.fourcc(),
        },
        &setup,
        7,
    );
    assert_eq!(actual.pixel_format, VtPixelFormat::Nv12Full.fourcc());
    let absent = VtFrameMeta::from_buffer_or_setup(
        1920,
        1080,
        VtColorInfo {
            color_space: 1,
            color_range: 1,
            color_trc: 1,
            ten_bit: Some(0),
            pixel_format: 0,
        },
        &setup,
        8,
    );
    assert_eq!(absent.pixel_format, VtPixelFormat::Nv12Video.fourcc());
}

/// Inserts emulation-prevention bytes the way an encoder would, so crafted RBSP payloads
/// (long zero runs from HDR10+ targeted-luminance fields) survive Annex-B scanning.
fn escape_rbsp(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 8);
    let mut zeros = 0u8;
    for &byte in raw {
        if zeros >= 2 && byte <= 3 {
            out.push(3);
            zeros = 0;
        }
        out.push(byte);
        zeros = if byte == 0 { zeros + 1 } else { 0 };
    }
    out
}

/// One HEVC user_data_registered_itu_t_t35 SEI message in a prefix-SEI NAL (type 39), with
/// the given MaxSCL triple (17-bit values, FFmpeg's `raw/100000` of the 10000-nit peak).
fn hevc_hdr10plus_sei_au(maxscl: [u32; 3]) -> Vec<u8> {
    let mut bits = BitWriter::default();
    bits.bytes
        .extend_from_slice(&[0xB5, 0x00, 0x3C, 0x00, 0x01, 0x04, 0x01]);
    bits.bit_pos = 7 * 8;
    bits.write_bits(1, 2); // num_windows
    bits.write_bits(0, 27); // targeted_system_display_maximum_luminance
    bits.write_bool(false); // targeted_system_display_actual_peak_luminance_flag
    for value in maxscl {
        bits.write_bits(value, 17);
    }
    let mut payload = bits.bytes;
    let mut message = vec![0x04, payload.len() as u8];
    message.append(&mut payload);
    message.push(0x80); // rbsp_trailing_bits
    let mut au = vec![0x00, 0x00, 0x00, 0x01, 39 << 1, 0x01];
    au.extend(escape_rbsp(&message));
    // A slice NAL after the SEI, as in a real access unit.
    au.extend_from_slice(&[0x00, 0x00, 0x01, 0x26, 0x01, 0xAF, 0x02]);
    au
}

#[test]
fn hdr10plus_sei_extracts_the_first_windows_largest_maxscl_in_nits() {
    // FFmpeg maps MaxSCL raw/100000 back with 10000 * num/den: raw 9000 is 900 nits.
    let au = hevc_hdr10plus_sei_au([4000, 9000, 2500]);
    let found = extract_dynamic_metadata(VtCodec::Hevc, &au);
    assert_eq!(found.hdr10_plus_peak, Some(900.0));
    assert_eq!(found.dolby_vision, None);

    // A zero peak is no peak, mirroring media::Frame::hdr10_plus_peak.
    let au = hevc_hdr10plus_sei_au([0, 0, 0]);
    assert_eq!(
        extract_dynamic_metadata(VtCodec::Hevc, &au).hdr10_plus_peak,
        None
    );

    // Another provider's T.35 payload (and a plain slice-only AU) carries no HDR10+.
    let mut wrong = hevc_hdr10plus_sei_au([4000, 9000, 2500]);
    let at = wrong
        .iter()
        .position(|&b| b == 0x3C)
        .expect("provider byte");
    wrong[at] = 0x3D;
    assert_eq!(
        extract_dynamic_metadata(VtCodec::Hevc, &wrong).hdr10_plus_peak,
        None
    );
    let sdr = [0x00, 0x00, 0x00, 0x01, 0x26, 0x01, 0xAF, 0x02];
    let found = extract_dynamic_metadata(VtCodec::Hevc, &sdr);
    assert_eq!(found.hdr10_plus_peak, None);
    assert_eq!(found.dolby_vision, None);

    // Truncated mid-MaxSCL: malformed safely to None, never a partial peak.
    let mut truncated = hevc_hdr10plus_sei_au([4000, 9000, 2500]);
    let slice_at = truncated
        .windows(4)
        .position(|w| w == [0x00, 0x00, 0x01, 0x26])
        .expect("slice start code");
    truncated.truncate(slice_at - 3);
    assert_eq!(
        extract_dynamic_metadata(VtCodec::Hevc, &truncated).hdr10_plus_peak,
        None
    );

    // The extractor is HEVC-only: the same bytes under AV1/H.264 are not guessed at.
    let au = hevc_hdr10plus_sei_au([4000, 9000, 2500]);
    assert_eq!(
        extract_dynamic_metadata(VtCodec::Av1, &au).hdr10_plus_peak,
        None
    );
    assert_eq!(
        extract_dynamic_metadata(VtCodec::H264, &au).hdr10_plus_peak,
        None
    );
}

#[test]
fn dolby_vision_rpu_extracts_l1_peak_and_marks_profile5_ipt() {
    // The FFmpeg-validated profile 8.1 RPU fixture: L1 max PQ 3079 is 1000 nits, over the
    // source display's 4000 (mirrors media/tests' dolby_vision() assertion on this bytes).
    let rpu = include_bytes!("../../tests/fixtures/dovi-81-rpu.bin");
    let found = extract_dynamic_metadata(VtCodec::Hevc, rpu);
    let dv = found.dolby_vision.expect("the fixture RPU parses");
    assert!(!dv.ipt, "an HDR10 base layer");
    let peak = dv.peak.expect("L1 peak");
    assert!((peak - 1000.0).abs() < 2.0, "L1's 1000 nits: {peak}");

    // Truncated RPU and a type-62 NAL without the 0x19 prefix yield no summary.
    assert_eq!(
        extract_dynamic_metadata(VtCodec::Hevc, &rpu[..24]).dolby_vision,
        None
    );
    let mut broken = rpu.to_vec();
    broken[6] = 0x18;
    assert_eq!(
        extract_dynamic_metadata(VtCodec::Hevc, &broken).dolby_vision,
        None
    );

    // The of() mapping itself, as media::DolbyVision::of: L1 else source, profile 5 is IPT.
    let peak = |l1, source| VtDolbyVision::of(1, 0, l1, source).peak;
    assert!((peak(Some(3079), 3696).unwrap() - 1000.0).abs() < 2.0);
    assert!(
        (peak(None, 3696).unwrap() - 4000.0).abs() < 10.0,
        "no L1: the source maximum"
    );
    assert!(
        (peak(Some(0), 3079).unwrap() - 1000.0).abs() < 2.0,
        "an empty L1 is no peak"
    );
    assert_eq!(peak(None, 0), None);
    assert!(VtDolbyVision::of(0, 1, Some(3079), 0).ipt);
    assert!(!VtDolbyVision::of(1, 1, Some(3079), 0).ipt);
    assert!(!VtDolbyVision::of(0, 0, Some(3079), 0).ipt);

    // HDR10+ SEI and an RPU in one AU are both found in the single bounded scan.
    let mut both = hevc_hdr10plus_sei_au([9400, 100, 100]);
    both.extend_from_slice(rpu);
    let found = extract_dynamic_metadata(VtCodec::Hevc, &both);
    assert_eq!(found.hdr10_plus_peak, Some(940.0));
    assert!(found.dolby_vision.is_some());
    let mut scratch = Vec::new();
    let (bytes, metadata) = prepare_sample(VtCodec::Hevc, &both, &mut scratch).unwrap();
    assert_eq!(metadata, found);
    assert_eq!(
        bytes,
        annex_b_to_length_prefixed(VtCodec::Hevc, &both, true).unwrap()
    );
}

#[test]
fn vt_acceleration_refuses_only_reported_software_when_hardware_is_required() {
    assert_eq!(VtAcceleration::from_code(0), VtAcceleration::Unknown);
    assert_eq!(VtAcceleration::from_code(1), VtAcceleration::Hardware);
    assert_eq!(VtAcceleration::from_code(2), VtAcceleration::Software);
    assert_eq!(VtAcceleration::from_code(-1), VtAcceleration::Unknown);
    assert_eq!(VtAcceleration::from_code(3), VtAcceleration::Unknown);
    for acceleration in [
        VtAcceleration::Unknown,
        VtAcceleration::Hardware,
        VtAcceleration::Software,
    ] {
        assert!(acceleration.satisfies(false));
        assert_eq!(
            acceleration.satisfies(true),
            acceleration != VtAcceleration::Software
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs a Mac with a hardware HEVC decoder"]
fn required_hardware_session_decodes_hevc_and_reports_hardware() {
    use crate::stream::macos_vt::native::VtSession;
    use std::time::{Duration, Instant};

    let picture = include_bytes!("../../tests/fixtures/hevc-420-8.bin");
    let mut session =
        VtSession::from_keyframe(VtCodec::Hevc, 0, 0, picture, VtPixelFormat::Nv12Video, true)
            .expect("hardware HEVC session");
    assert_eq!(session.acceleration(), VtAcceleration::Hardware);
    assert_eq!(session.decode(picture, 42), Ok(true));

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some((pts_us, _)) = session.take_latest() {
            assert_eq!(pts_us, 42);
            break;
        }
        assert_eq!(session.take_last_error(), None);
        assert!(Instant::now() < deadline, "no decoded picture within 5 s");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Four HDR frames in two parts with their metadata in between, on both ways to VideoToolbox.
/// Passed on as they come, it answers every one with -12911 (macOS 27.3, M5).
#[cfg(target_os = "macos")]
#[test]
#[ignore = "needs a Mac with a hardware AV1 decoder"]
fn av1_frames_in_two_parts_decode_directly_and_through_ffmpeg() {
    use crate::media::{Codec, Hardware, Received, VideoDecoder};
    use crate::stream::macos_vt::native::VtSession;
    use std::time::{Duration, Instant};

    let stream = include_bytes!("../../tests/fixtures/av1-hdr-two-parts.obu");
    let mut starts: Vec<_> =
        (0..stream.len() - 1).filter(|&at| stream[at..].starts_with(&[0x12, 0])).collect();
    starts.push(stream.len());
    let units: Vec<_> = starts.windows(2).map(|w| &stream[w[0]..w[1]]).collect();
    assert_eq!(units.len(), 4);

    let format = VtPixelFormat::P010Video;
    let mut session =
        VtSession::from_keyframe(VtCodec::Av1, 0, 0, units[0], format, true).expect("AV1 session");
    for (pts, unit) in (1..).zip(&units) {
        assert_eq!(session.decode(unit, pts), Ok(true));
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.take_latest().is_none_or(|(got, _)| got != pts) {
            assert_eq!(session.take_last_error(), None, "frame {pts}");
            assert!(Instant::now() < deadline, "no picture for frame {pts}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    let mut decoder =
        VideoDecoder::open(Codec::Av1, Hardware::VideoToolbox, 1, true).expect("FFmpeg's decoder");
    for (pts, unit) in (1..).zip(&units) {
        assert_eq!(decoder.send(unit, pts), 0, "frame {pts}");
        let Received::Frame(frame) = decoder.receive() else { panic!("no picture for frame {pts}") };
        assert_eq!(frame.info().pts, pts);
    }
}
