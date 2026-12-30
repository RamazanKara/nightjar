//! Unit tests for the native HEVC Vulkan Video decoder (`native_decode/vk_decode_hevc.rs`).

use super::super::vk_common::test_helpers::{
    bench_stats, display_order_hashes, ffmpeg_luma_hashes, ffmpeg_luma10_hashes,
    vk10_luma_code_bytes,
};
use super::super::vk_decode::plane0_bytes_per_sample;
use super::*;
use crate::latency_bench::HEVC_CLIP;
use crate::native_decode::HevcParser;
use crate::native_decode::types::SliceKind;

fn clip_samples() -> Vec<Vec<u8>> {
    crate::mp4::read(HEVC_CLIP).unwrap().samples
}

/// The 10-bit Main10 counterpart of the bundled bench clip: 1920x1080@60, 24 frames,
/// generated with libx265 (`-pix_fmt yuv420p10le -profile:v main10`; ffprobe reports
/// profile Main 10 / `yuv420p10le`). Kept under desktop-media's own fixtures so it
/// never ships in the Android APK's bench assets the way `HEVC_CLIP` does.
const HEVC_MAIN10_CLIP: &[u8] = include_bytes!("../../tests/fixtures/hevc-main10.mp4");

fn clip10_samples() -> Vec<Vec<u8>> {
    crate::mp4::read(HEVC_MAIN10_CLIP).unwrap().samples
}

/// The 8-bit 4:4:4 counterpart clip (256x256, libx265 `high444` / `yuv444p`;
/// ffprobe reports profile Rext), shared with the D3D12 packed-4:4:4 wave.
const HEVC_MAIN444_CLIP: &[u8] = include_bytes!("../../tests/fixtures/hevc-main444.mp4");
/// The 10-bit 4:4:4 counterpart (`yuv444p10le`, profile Rext).
const HEVC_MAIN444_10BIT_CLIP: &[u8] =
    include_bytes!("../../tests/fixtures/hevc-main444-10bit.mp4");

fn clip444_samples(ten_bit: bool) -> Vec<Vec<u8>> {
    let clip = if ten_bit {
        HEVC_MAIN444_10BIT_CLIP
    } else {
        HEVC_MAIN444_CLIP
    };
    crate::mp4::read(clip).unwrap().samples
}

/// The 4:4:4 fixtures parse as 4:4:4 at their depths and admit at the
/// session-open checks (capacity params + probed profile): the CPU half of
/// the ignored Vulkan 4:4:4 gates below, run everywhere so a stale fixture
/// fails fast.
#[test]
fn hevc_444_fixtures_parse_as_444_and_admit() {
    for (ten_bit, minus8) in [(false, 0u8), (true, 2u8)] {
        let samples = clip444_samples(ten_bit);
        let mut parser = HevcParser::new();
        let info = parser
            .parse_access_unit(&samples[0])
            .expect("first AU parses");
        assert_eq!(info.params.chroma_format_idc, 3, "HEVC 4:4:4 fixture");
        assert_eq!(
            (
                info.params.bit_depth_luma_minus8,
                info.params.bit_depth_chroma_minus8
            ),
            (minus8, minus8),
            "HEVC 444 fixture depth"
        );
        assert_eq!(
            info.params.profile_tier_level.general_profile_idc, 4,
            "RExt fixture profile"
        );
        assert!(
            open_params(&info.params).is_ok(),
            "HEVC 4:4:4 admits at session open"
        );
        let (profile, _, _) = video_profile_hevc(&info.params).unwrap();
        assert!(
            profile.chroma_subsampling == vk::VideoChromaSubsamplingFlagsKHR::TYPE_444,
            "probed profile is 4:4:4"
        );
        assert!(
            to_std_ptl(&info.params.profile_tier_level).is_ok(),
            "RExt PTL converts to the std profile"
        );
    }
}

#[test]
fn display_order_hashes_sorts_by_poc_and_takes_the_first_count() {
    // The Main10 fixture's real first decode-order POCs: native decode
    // returns hashes for POCs [0, 5, 3, 1, 2, ...] while FFmpeg's first
    // five are POCs [0, 1, 2, 3, 4] — sorting by POC makes them compare,
    // and POC 4 (decoded sixth) displaces POC 5 (decoded second).
    let reordered = vec![
        (0, "p0".to_owned()),
        (5, "p5".to_owned()),
        (3, "p3".to_owned()),
        (1, "p1".to_owned()),
        (2, "p2".to_owned()),
        (4, "p4".to_owned()),
        (10, "p10".to_owned()),
        (8, "p8".to_owned()),
    ];
    assert_eq!(
        display_order_hashes(&reordered, 5),
        ["p0", "p1", "p2", "p3", "p4"],
        "first five in display (POC) order, late-decode pictures excluded"
    );
    // Already-ordered input (the 8-bit bench clip) is unchanged.
    let in_order = vec![
        (0, "A".to_owned()),
        (2, "B".to_owned()),
        (4, "C".to_owned()),
    ];
    assert_eq!(display_order_hashes(&in_order, 5), ["A", "B", "C"]);
}

/// The Main10 fixture really reorders: its first pictures' POCs in decode
/// order are not ascending, so the gate's display-order sort is exercised
/// (the sorted first pictures are the POCs the FFmpeg reference emits first).
#[test]
fn hevc_main10_clip_first_pocs_reorder() {
    let samples = clip10_samples();
    let mut parser = HevcParser::new();
    let mut pocs = Vec::new();
    for au in &samples {
        let info = parser.parse_access_unit(au).expect("clip AU parses");
        pocs.push(info.poc);
        if pocs.len() >= 8 {
            break;
        }
    }
    eprintln!("hevc-main10 first 8 POCs in decode order: {pocs:?}");
    let mut sorted = pocs.clone();
    sorted.sort_unstable();
    eprintln!("hevc-main10 first 8 POCs in display order: {sorted:?}");
    assert_eq!(pocs[0], 0, "IDR opens at POC 0");
    assert_eq!(
        pocs,
        [0, 5, 3, 1, 2, 4, 10, 8],
        "x265 Main10 decode order: POC 5 decodes second, POC 4 sixth"
    );
    assert_eq!(sorted, [0, 1, 2, 3, 4, 5, 8, 10], "display (POC) order");
    assert_ne!(pocs, sorted, "the Main10 clip reorders B-frames");
    // The 8-bit bench clip codes in display order, which is why the
    // 8-bit gate passed with a decode-order compare (the sort is a
    // no-op there).
    let samples = clip_samples();
    let mut parser = HevcParser::new();
    let mut pocs8 = Vec::new();
    for au in &samples {
        pocs8.push(parser.parse_access_unit(au).expect("clip AU parses").poc);
        if pocs8.len() >= 8 {
            break;
        }
    }
    eprintln!("hevc 8-bit first 8 POCs in decode order: {pocs8:?}");
    assert!(
        pocs8.windows(2).all(|w| w[0] < w[1]),
        "8-bit bench clip POCs ascend in decode order: {pocs8:?}"
    );
}

/// The Main10 fixture is what the 10-bit gates claim it is (Main10, 10-bit luma and
/// chroma, 1080p60 shape) and the software reference path decodes it to 10-bit
/// pictures — the frames `vk_decode_hevc_main10_clip_luma10_matches_ffmpeg` hashes
/// against. A host without the software decoder reports that instead of passing.
#[test]
fn hevc_main10_clip_is_main10_and_decodes_in_software() {
    let clip = crate::mp4::read(HEVC_MAIN10_CLIP).expect("Main10 clip parses as mp4");
    assert_eq!(clip.codec, crate::mp4::Codec::Hevc);
    assert_eq!((clip.width, clip.height, clip.fps), (1920, 1080, 60));
    assert_eq!(clip.samples.len(), 24);
    let mut parser = HevcParser::new();
    let first = parser
        .parse_access_unit(&clip.samples[0])
        .expect("first AU parses");
    assert_eq!(
        first.params.profile_tier_level.general_profile_idc, 2,
        "Main10"
    );
    assert_eq!(
        (
            first.params.bit_depth_luma_minus8,
            first.params.bit_depth_chroma_minus8
        ),
        (2, 2),
        "10-bit luma and chroma"
    );
    match ffmpeg_luma10_hashes(
        crate::media::Codec::Hevc,
        &clip.samples,
        5,
        u32::from(clip.width),
        u32::from(clip.height),
    ) {
        Some(hashes) => assert_eq!(hashes.len(), 5),
        None => eprintln!(
            "hevc_main10_clip_is_main10_and_decodes_in_software: no 10-bit software \
             reference available here (the GPU gate reports the same)"
        ),
    }
}

fn first_picture() -> (Vec<u8>, HevcPictureInfo) {
    let samples = clip_samples();
    let au = samples[0].clone();
    let mut parser = HevcParser::new();
    let info = parser.parse_access_unit(&au).unwrap();
    (au, info)
}

/// Parses AUs 0..=index in order and returns AU `index`'s info (POC/RPS state is
/// sequential, as a live parser would see them).
fn picture_at(index: usize) -> (Vec<u8>, HevcPictureInfo) {
    let samples = clip_samples();
    let mut parser = HevcParser::new();
    let mut info = None;
    for au in &samples[..=index] {
        info = Some(parser.parse_access_unit(au).unwrap());
    }
    (samples[index].clone(), info.expect("index in range"))
}

#[test]
fn setup_reference_info_carries_the_current_picture() {
    let info = build_setup_reference_info(-6, true, false);
    assert_eq!(info.PicOrderCntVal, -6);
    assert_eq!(info.flags.used_for_long_term_reference(), 1);
    assert_eq!(info.flags.unused_for_reference(), 0);
    let short_term = build_setup_reference_info(8, false, false);
    assert_eq!(short_term.PicOrderCntVal, 8);
    assert_eq!(short_term.flags.used_for_long_term_reference(), 0);
    assert_eq!(short_term.flags.unused_for_reference(), 0);
    // A non-reference picture: the always-bound setup slot must read unused.
    let non_reference = build_setup_reference_info(8, false, true);
    assert_eq!(non_reference.flags.used_for_long_term_reference(), 0);
    assert_eq!(non_reference.flags.unused_for_reference(), 1);
}

#[test]
fn std_params_mirror_the_clip_sps_pps_vps() {
    let (_au, info) = first_picture();
    let params = &info.params;
    let owned = OwnedStdHevcParams::build(params).unwrap();
    eprintln!(
        "vk_decode_hevc clip params: profile={} level={} coded={}x{} display={}x{} \
         max_dec_pic_buffering_minus1={:?} scaling_enabled={} sps_scaling_data={} \
         pps_scaling_data={} num_sps_rps={} vps={} lt_present={}",
        params.profile_tier_level.general_profile_idc,
        params.profile_tier_level.general_level_idc,
        params.coded_width,
        params.coded_height,
        params.display_width,
        params.display_height,
        params.max_dec_pic_buffering_minus1,
        params.scaling_list_enabled_flag,
        params.scaling_list_data_present_flag,
        params.pps_scaling_list_data_present_flag,
        params.num_short_term_ref_pic_sets,
        params.vps.is_some(),
        params.long_term_ref_pics_present_flag,
    );
    assert_eq!(
        owned.ptl.general_profile_idc,
        vk::native::StdVideoH265ProfileIdc_STD_VIDEO_H265_PROFILE_IDC_MAIN,
        "Main profile"
    );
    assert_eq!(
        owned.ptl.general_level_idc,
        std_level_idc(params.profile_tier_level.general_level_idc).unwrap()
    );
    assert_eq!(
        owned.sps.chroma_format_idc,
        vk::native::StdVideoH265ChromaFormatIdc_STD_VIDEO_H265_CHROMA_FORMAT_IDC_420
    );
    assert_eq!(owned.sps.bit_depth_luma_minus8, 0, "8-bit luma");
    assert_eq!(owned.sps.bit_depth_chroma_minus8, 0, "8-bit chroma");
    assert_eq!(owned.sps.pic_width_in_luma_samples, params.coded_width);
    assert_eq!(owned.sps.pic_height_in_luma_samples, params.coded_height);
    assert_eq!(
        owned.sps.log2_max_pic_order_cnt_lsb_minus4,
        params.log2_max_pic_order_cnt_lsb_minus4
    );
    assert_eq!(
        owned.mgr_sps.max_dec_pic_buffering_minus1,
        params.max_dec_pic_buffering_minus1
    );
    assert_eq!(owned.sps.sps_seq_parameter_set_id, params.sps_id);
    assert_eq!(owned.pps.pps_pic_parameter_set_id, params.pps_id);
    assert_eq!(
        owned.sps.sps_video_parameter_set_id,
        params.video_parameter_set_id
    );
    // Scaling-list pointers follow the signalled data exactly (null = driver defaults).
    assert_eq!(
        owned.sps.pScalingLists.is_null(),
        !params.scaling_list_data_present_flag
    );
    assert_eq!(
        owned.pps.pScalingLists.is_null(),
        !params.pps_scaling_list_data_present_flag,
        "the PPS pointer follows only the PPS flag (the SPS lists apply otherwise)"
    );
    assert_eq!(
        owned.short_term_sets.len() as u32,
        u32::from(params.num_short_term_ref_pic_sets)
    );
    if let Some(vps_params) = params.vps.as_ref() {
        let vps = owned.vps.as_ref().expect("clip VPS mirrored");
        assert_eq!(
            vps.vps_video_parameter_set_id,
            vps_params.video_parameter_set_id
        );
        assert!(!vps.pDecPicBufMgr.is_null(), "VPS DecPicBufMgr fixed up");
        assert!(!vps.pProfileTierLevel.is_null(), "VPS PTL fixed up");
    }
}

#[test]
fn open_params_and_profile_accept_equal_8_and_10_bit_depths_only() {
    let (_au, info) = first_picture();
    let at_depth = |luma_minus8: u8, chroma_minus8: u8| {
        let mut params = info.params.clone();
        params.bit_depth_luma_minus8 = luma_minus8;
        params.bit_depth_chroma_minus8 = chroma_minus8;
        params
    };
    assert!(open_params(&at_depth(0, 0)).is_ok(), "8-bit opens");
    assert!(open_params(&at_depth(2, 2)).is_ok(), "10-bit Main10 opens");
    for (luma, chroma) in [(2, 0), (0, 2), (4, 4), (1, 1)] {
        assert!(
            matches!(
                open_params(&at_depth(luma, chroma)),
                Err(VkHevcDecodeError::BadParams(_))
            ),
            "minus8 {luma}/{chroma} refuses"
        );
    }
    // 4:4:4 opens at both depths (the two-plane 4:4:4 formats); 4:2:2 and
    // mono stay refused — there is no 4:2:2 presenter format in scope.
    for minus8 in [0, 2] {
        let mut chroma444 = at_depth(minus8, minus8);
        chroma444.chroma_format_idc = 3;
        assert!(
            open_params(&chroma444).is_ok(),
            "8-/10-bit 4:4:4 opens (minus8 {minus8})"
        );
    }
    for idc in [0, 2] {
        let mut other = at_depth(2, 2);
        other.chroma_format_idc = idc;
        assert!(
            matches!(open_params(&other), Err(VkHevcDecodeError::BadParams(_))),
            "chroma_format_idc {idc} refuses"
        );
    }
    // The probed profile carries the SPS depths, so the format pick follows them.
    let (profile8, _, _) = video_profile_hevc(&at_depth(0, 0)).unwrap();
    assert!(
        profile8.luma_bit_depth == vk::VideoComponentBitDepthFlagsKHR::TYPE_8
            && profile8.chroma_bit_depth == vk::VideoComponentBitDepthFlagsKHR::TYPE_8
    );
    let (profile10, _, _) = video_profile_hevc(&at_depth(2, 2)).unwrap();
    assert!(
        profile10.luma_bit_depth == vk::VideoComponentBitDepthFlagsKHR::TYPE_10
            && profile10.chroma_bit_depth == vk::VideoComponentBitDepthFlagsKHR::TYPE_10
    );
    assert!(
        video_profile_hevc(&at_depth(4, 4)).is_err(),
        "12-bit has no profile depth here"
    );
}

#[test]
fn open_params_refuse_separate_colour_and_unrepresentable_long_term_counts() {
    let (_au, info) = first_picture();
    let mut separate = info.params.clone();
    separate.separate_colour_plane_flag = true;
    assert!(
        matches!(open_params(&separate), Err(VkHevcDecodeError::BadParams(_))),
        "separate colour planes refuse (packed 4:2:0 assumed)"
    );
    // Inter-predicted SPS sets open: the parser reconstructs their
    // per-reference flags and the std conversion mirrors them (a
    // directly-built predicted set without mirror flags refuses in the
    // conversion instead — see
    // `short_term_ref_set_refuses_predicted_without_mirror_flags`).
    let mut inter = info.params.clone();
    inter.short_term_ref_pic_sets.push(HevcShortTermRefPicSet {
        inter_ref_pic_set_prediction_flag: true,
        ..Default::default()
    });
    assert!(
        open_params(&inter).is_ok(),
        "inter-predicted SPS RPS opens (flags mirrored by the parser)"
    );
    // SPS long-term streams open within the std 32-entry arrays (the
    // parser refuses only slices signalling more than cros's [16]
    // arrays); a count past 32 is genuinely unrepresentable.
    let mut long_term = info.params.clone();
    long_term.long_term_ref_pics_present_flag = true;
    long_term.num_long_term_ref_pics_sps = 2;
    long_term.lt_ref_pic_poc_lsb_sps = vec![0, 4];
    long_term.used_by_curr_pic_lt_sps_flag = vec![true, false];
    assert!(
        open_params(&long_term).is_ok(),
        "SPS long-term pictures open (std conversion carries them)"
    );
    long_term.num_long_term_ref_pics_sps = 33;
    assert!(
        matches!(
            open_params(&long_term),
            Err(VkHevcDecodeError::BadParams(_))
        ),
        "SPS long-term count past the std 32-entry array refuses"
    );
}

#[test]
fn session_extent_rounds_up_to_granularity_and_checks_the_probed_range() {
    let extent = |width: u32, height: u32| vk::Extent2D { width, height };
    let rounded = hevc_session_extent(
        extent(1918, 1079),
        extent(16, 16),
        extent(4096, 2160),
        extent(8, 8),
    )
    .expect("fits the probed range");
    assert_eq!(
        (rounded.width, rounded.height),
        (1920, 1080),
        "rounded UP per dimension"
    );
    assert!(
        hevc_session_extent(
            extent(1918, 1079),
            extent(16, 16),
            extent(1919, 2160),
            extent(8, 8),
        )
        .is_none(),
        "rounded-up width past max refuses the device"
    );
    assert!(
        hevc_session_extent(
            extent(8, 8),
            extent(16, 16),
            extent(4096, 2160),
            extent(8, 8),
        )
        .is_none(),
        "below min refuses the device"
    );
    assert!(
        matches!(
            hevc_session_extent(extent(100, 100), extent(1, 1), extent(4096, 4096), extent(0, 0)),
            Some(found) if found.width == 100 && found.height == 100
        ),
        "zero granularity behaves as no rounding"
    );
    // PTL level vs the probed codec segment cap (Std ordinals: 4.1 = 6).
    assert!(!sps_level_exceeds(
        123,
        vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_4_1
    ));
    assert!(sps_level_exceeds(
        123,
        vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_4_0
    ));
    assert!(
        sps_level_exceeds(31, u32::MAX),
        "unmapped raw level refuses"
    );
    // DPB need vs probed slots/active, under the 60-slot session cap.
    assert_eq!(dpb_need_refusal(6, 16, 6), None);
    assert_eq!(
        dpb_need_refusal(16, 17, 15),
        None,
        "the picture being decoded is one of them and no reference (RADV: 15)"
    );
    assert!(
        dpb_need_refusal(8, 16, 6).is_some(),
        "active limit exceeded"
    );
    assert!(dpb_need_refusal(7, 6, 16).is_some(), "slot limit exceeded");
    assert!(
        dpb_need_refusal(61, 128, 128).is_some(),
        "the 60-slot cap binds"
    );
}

#[test]
fn session_fingerprint_catches_same_id_redefinitions() {
    let (_au, info) = first_picture();
    let base = session_fingerprint(&info.params);
    assert_eq!(base, session_fingerprint(&info.params.clone()));
    let mut resized = info.params.clone();
    resized.coded_width += 16;
    assert_ne!(base, session_fingerprint(&resized), "coded size");
    let mut deeper = info.params.clone();
    deeper.bit_depth_luma_minus8 = 2;
    assert_ne!(base, session_fingerprint(&deeper), "depth");
    let mut chroma = info.params.clone();
    chroma.chroma_format_idc = 0;
    assert_ne!(base, session_fingerprint(&chroma), "chroma");
    let mut separate = info.params.clone();
    separate.separate_colour_plane_flag = true;
    assert_ne!(
        base,
        session_fingerprint(&separate),
        "separate colour plane"
    );
    let mut level = info.params.clone();
    level.profile_tier_level.general_level_idc = 120;
    assert_ne!(base, session_fingerprint(&level), "PTL level");
    let mut vps_level = info.params.clone();
    let current = vps_level
        .vps
        .as_ref()
        .expect("clip carries a VPS")
        .profile_tier_level
        .general_level_idc;
    vps_level
        .vps
        .as_mut()
        .expect("clip carries a VPS")
        .profile_tier_level
        .general_level_idc = if current == 120 { 123 } else { 120 };
    assert_ne!(base, session_fingerprint(&vps_level), "VPS PTL level");
    // PTL fields `to_std_ptl` froze beyond level/tier/profile (the
    // constraint/source flags, both PTLs) must refuse too, naming the
    // set whose PTL changed.
    let mut sps_flag = info.params.clone();
    sps_flag.profile_tier_level.general_progressive_source_flag =
        !sps_flag.profile_tier_level.general_progressive_source_flag;
    let mutated = session_fingerprint(&sps_flag);
    assert_ne!(base, mutated, "SPS PTL progressive flag only");
    assert!(base.refusal(&mutated).starts_with("SPS parameter-set"));

    let mut vps_flag = info.params.clone();
    {
        let vps = vps_flag.vps.as_mut().expect("clip carries a VPS");
        vps.profile_tier_level.general_frame_only_constraint_flag =
            !vps.profile_tier_level.general_frame_only_constraint_flag;
    }
    let mutated = session_fingerprint(&vps_flag);
    assert_ne!(base, mutated, "VPS PTL frame-only flag only");
    assert!(
        base.refusal(&mutated).starts_with("VPS parameter-set"),
        "refusal names the VPS: {}",
        base.refusal(&mutated)
    );
}

#[test]
fn output_disposition_follows_pic_output_flag() {
    let mut info = poc_info(2, false, &[-2], &[]);
    info.pic_output_flag = true;
    assert_eq!(output_disposition(&info), OutputDisposition::Present);
    info.pic_output_flag = false;
    assert_eq!(
        output_disposition(&info),
        OutputDisposition::DecodeOnly,
        "not-for-output pictures decode as references but yield no lease"
    );
}

/// The reviewer's three same-id mutations: only an RPS delta value, only
/// `log2_max_pic_order_cnt_lsb_minus4`, only a PPS flag. `decode_picture`
/// refuses on any fingerprint mismatch (its first check, before any std
/// conversion), and the refusal names the SPS/PPS that changed.
#[test]
fn fingerprint_refuses_rps_delta_log2_and_pps_only_redefinitions() {
    let (_au, info) = first_picture();
    // Seed one SPS short-term set so a delta-only mutation is possible
    // regardless of the clip's own SPS sets.
    let mut seeded = info.params.clone();
    seeded.short_term_ref_pic_sets.push(HevcShortTermRefPicSet {
        inter_ref_pic_set_prediction_flag: false,
        delta_idx_minus1: 0,
        delta_rps_sign: false,
        abs_delta_rps_minus1: 0,
        num_negative_pics: 1,
        num_positive_pics: 0,
        used_by_curr_pic_s0: vec![true],
        used_by_curr_pic_s1: Vec::new(),
        delta_poc_s0: vec![-1],
        delta_poc_s1: Vec::new(),
        num_delta_pocs: 1,
        used_by_curr_pic_flag: Vec::new(),
        use_delta_flag: Vec::new(),
    });
    seeded.num_short_term_ref_pic_sets = seeded.short_term_ref_pic_sets.len() as u8;
    let base = session_fingerprint(&seeded);

    let mut rps_delta = seeded.clone();
    rps_delta.short_term_ref_pic_sets[0].delta_poc_s0[0] = -2;
    let mutated = session_fingerprint(&rps_delta);
    assert_ne!(base, mutated, "RPS delta value only, same SPS id");
    assert!(
        base.refusal(&mutated).starts_with("SPS parameter-set"),
        "refusal names the SPS: {}",
        base.refusal(&mutated)
    );

    let mut log2_lsb = seeded.clone();
    log2_lsb.log2_max_pic_order_cnt_lsb_minus4 ^= 1;
    let mutated = session_fingerprint(&log2_lsb);
    assert_ne!(base, mutated, "log2 POC LSB only, same SPS id");
    assert!(base.refusal(&mutated).starts_with("SPS parameter-set"));

    let mut pps_flag = seeded.clone();
    pps_flag.weighted_pred_flag = !pps_flag.weighted_pred_flag;
    let mutated = session_fingerprint(&pps_flag);
    assert_ne!(base, mutated, "PPS weighted-pred flag only, same PPS id");
    assert!(
        base.refusal(&mutated).starts_with("PPS parameter-set"),
        "refusal names the PPS: {}",
        base.refusal(&mutated)
    );

    let mut pps_payload = seeded.clone();
    pps_payload.num_tile_columns_minus1 = pps_payload.num_tile_columns_minus1.wrapping_add(1);
    let mutated = session_fingerprint(&pps_payload);
    assert_ne!(base, mutated, "PPS tile payload only, same PPS id");
    assert!(base.refusal(&mutated).starts_with("PPS parameter-set"));
}

#[test]
fn std_level_idc_maps_the_raw_ptl_values() {
    assert_eq!(
        std_level_idc(30),
        Some(vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_1_0)
    );
    assert_eq!(
        std_level_idc(123),
        Some(vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_4_1)
    );
    assert_eq!(
        std_level_idc(186),
        Some(vk::native::StdVideoH265LevelIdc_STD_VIDEO_H265_LEVEL_IDC_6_2)
    );
    assert_eq!(std_level_idc(31), None);
    assert_eq!(std_level_idc(0), None);
    assert_eq!(
        std_profile_idc(1),
        Some(vk::native::StdVideoH265ProfileIdc_STD_VIDEO_H265_PROFILE_IDC_MAIN)
    );
    assert_eq!(std_profile_idc(3), None, "unsupported profile refuses");
    assert_eq!(
        std_profile_idc(4),
        Some(vk::native::StdVideoH265ProfileIdc_STD_VIDEO_H265_PROFILE_IDC_FORMAT_RANGE_EXTENSIONS),
        "the 4:4:4 (RExt) profile maps"
    );
    assert_eq!(
        std_profile_idc(2),
        Some(vk::native::StdVideoH265ProfileIdc_STD_VIDEO_H265_PROFILE_IDC_MAIN_10)
    );
    assert_eq!(std_profile_idc(9), None, "SCC extensions refuse visibly");
}

#[test]
fn hevc_444_profile_and_fingerprint_cover_chroma() {
    let (_au, info) = first_picture();
    // The probed profile carries TYPE_444 for a 4:4:4 SPS (4:2:0 keeps
    // TYPE_420) so the caps query answers only with 4:4:4 formats.
    let mut chroma444 = info.params.clone();
    chroma444.chroma_format_idc = 3;
    chroma444.profile_tier_level.general_profile_idc = 4;
    let (profile444, _, _) = video_profile_hevc(&chroma444).unwrap();
    assert!(profile444.chroma_subsampling == vk::VideoChromaSubsamplingFlagsKHR::TYPE_444);
    let (profile420, _, _) = video_profile_hevc(&info.params).unwrap();
    assert!(profile420.chroma_subsampling == vk::VideoChromaSubsamplingFlagsKHR::TYPE_420);
    // A 420 -> 444 switch under the same SPS id must name a parameter
    // change (the fingerprint carries chroma_format_idc), never decode
    // against the open-time 4:2:0 session.
    let base = session_fingerprint(&info.params);
    let mut chroma_only = info.params.clone();
    chroma_only.chroma_format_idc = 3;
    let mutated = session_fingerprint(&chroma_only);
    assert_ne!(base, mutated, "chroma_format_idc only, same SPS id");
    assert!(base.refusal(&mutated).starts_with("SPS parameter-set"));
}

#[test]
fn scaling_lists_convert_dc_and_truncate_32x32() {
    // cros writes the two 32x32 lists at matrixId 0 and 3 only; slot 1 is
    // never written (seeded here as a decoy that must not be read).
    let mut lists32 = [[0u8; 64]; 6];
    lists32[0][0] = 11;
    lists32[1][0] = 99;
    lists32[3][0] = 22;
    let mut lists4 = [[0u8; 16]; 6];
    lists4[0][1] = 44;
    let lists = HevcScalingLists {
        scaling_list_dc_coef_minus8_16x16: [-8, -1, 0, 1, 8, 247],
        scaling_list_dc_coef_minus8_32x32: [0, 99, 0, 8, 0, 0],
        scaling_list_32x32: lists32,
        scaling_list_4x4: lists4,
        ..Default::default()
    };
    let std_lists = to_std_scaling_lists(&lists);
    assert_eq!(std_lists.ScalingListDCCoef16x16, [0, 7, 8, 9, 16, 255]);
    assert_eq!(std_lists.ScalingListDCCoef32x32, [8, 16]);
    assert_eq!(std_lists.ScalingList32x32[0][0], 11);
    assert_eq!(
        std_lists.ScalingList32x32[1][0], 22,
        "second list is slot [3]"
    );
    assert_eq!(std_lists.ScalingList4x4[0][1], 44);
}

/// Palette fixtures: SPS entries are cros `u32`, PPS entries cros `u8`;
/// only the signalled count per component converts, the rest stay zero.
fn sps_palette_ext(count_minus1: u8) -> HevcSpsSccExtension {
    let mut entries = [[0u32; 128]; 3];
    entries[0][0] = 7;
    entries[0][1] = 8;
    entries[1][0] = 9;
    entries[1][1] = 10;
    entries[2][0] = 11;
    HevcSpsSccExtension {
        curr_pic_ref_enabled_flag: false,
        palette_mode_enabled_flag: true,
        palette_max_size: 4,
        delta_palette_max_predictor_size: 0,
        palette_predictor_initializers_present_flag: true,
        num_palette_predictor_initializer_minus1: count_minus1,
        palette_predictor_initializer: entries,
        motion_vector_resolution_control_idc: 0,
        intra_boundary_filtering_disabled_flag: false,
    }
}

fn pps_palette_ext(count: u8) -> HevcPpsSccExtension {
    let mut entries = [[0u8; 128]; 3];
    entries[0][0] = 1;
    entries[0][1] = 2;
    entries[1][0] = 3;
    entries[1][1] = 4;
    entries[2][0] = 5;
    HevcPpsSccExtension {
        curr_pic_ref_enabled_flag: false,
        residual_adaptive_colour_transform_enabled_flag: false,
        slice_act_qp_offsets_present_flag: false,
        act_y_qp_offset_plus5: 0,
        act_cb_qp_offset_plus5: 0,
        act_cr_qp_offset_plus3: 0,
        palette_predictor_initializers_present_flag: true,
        num_palette_predictor_initializers: count,
        monochrome_palette_flag: false,
        luma_bit_depth_entry_minus8: 0,
        chroma_bit_depth_entry_minus8: 0,
        palette_predictor_initializer: entries,
    }
}

#[test]
fn palette_initializers_convert_to_std_entries() {
    let sps = to_std_sps_palette(&sps_palette_ext(1)).unwrap();
    assert_eq!(sps.PredictorPaletteEntries[0][..3], [7, 8, 0]);
    assert_eq!(sps.PredictorPaletteEntries[1][..3], [9, 10, 0]);
    assert_eq!(sps.PredictorPaletteEntries[2][..3], [11, 0, 0]);
    let mut wide = sps_palette_ext(1);
    wide.palette_predictor_initializer[0][1] = 70_000;
    assert!(
        matches!(
            to_std_sps_palette(&wide),
            Err(VkHevcDecodeError::BadParams(_))
        ),
        "an SPS entry past the std u16 range refuses instead of truncating"
    );
    let pps = to_std_pps_palette(&pps_palette_ext(2)).unwrap();
    assert_eq!(pps.PredictorPaletteEntries[0][..3], [1, 2, 0]);
    assert_eq!(pps.PredictorPaletteEntries[1][..3], [3, 4, 0]);
    assert_eq!(pps.PredictorPaletteEntries[2][..3], [5, 0, 0]);
}

#[test]
fn palette_pointers_follow_the_present_flags_in_the_built_params() {
    let (_au, info) = first_picture();
    let mut params = info.params.clone();
    params.scc_extension = Some(sps_palette_ext(1));
    params.pps_scc_extension = Some(pps_palette_ext(2));
    let owned = OwnedStdHevcParams::build(&params).unwrap();
    assert!(
        !owned.sps.pPredictorPaletteEntries.is_null(),
        "SPS present flag set: entries handed over"
    );
    // SAFETY: fixed up by `build` to point at the boxed `sps_palette`.
    let sps_entries = unsafe { &*owned.sps.pPredictorPaletteEntries };
    assert_eq!(sps_entries.PredictorPaletteEntries[1][1], 10);
    assert!(
        !owned.pps.pPredictorPaletteEntries.is_null(),
        "PPS present flag set: entries handed over"
    );
    // SAFETY: fixed up by `build` to point at the boxed `pps_palette`.
    let pps_entries = unsafe { &*owned.pps.pPredictorPaletteEntries };
    assert_eq!(pps_entries.PredictorPaletteEntries[2][0], 5);

    let mut params = info.params.clone();
    let mut sps_ext = sps_palette_ext(1);
    sps_ext.palette_predictor_initializers_present_flag = false;
    params.scc_extension = Some(sps_ext);
    let mut pps_ext = pps_palette_ext(2);
    pps_ext.palette_predictor_initializers_present_flag = false;
    params.pps_scc_extension = Some(pps_ext);
    let owned = OwnedStdHevcParams::build(&params).unwrap();
    assert!(
        owned.sps.pPredictorPaletteEntries.is_null(),
        "SPS present flag clear: null pointer (driver zero derivation)"
    );
    assert!(
        owned.pps.pPredictorPaletteEntries.is_null(),
        "PPS present flag clear: null pointer (driver SPS derivation)"
    );
}

#[test]
fn short_term_ref_set_converts_cumulative_deltas_and_used_bits() {
    let set = HevcShortTermRefPicSet {
        inter_ref_pic_set_prediction_flag: false,
        delta_idx_minus1: 0,
        delta_rps_sign: false,
        abs_delta_rps_minus1: 0,
        num_negative_pics: 2,
        num_positive_pics: 2,
        used_by_curr_pic_s0: vec![true, false],
        used_by_curr_pic_s1: vec![false, true],
        delta_poc_s0: vec![-1, -3],
        delta_poc_s1: vec![2, 5],
        num_delta_pocs: 4,
        used_by_curr_pic_flag: Vec::new(),
        use_delta_flag: Vec::new(),
    };
    let std_set = to_std_short_term_ref_set(&set).unwrap();
    // Cumulative -1,-3 -> steps 1,2 -> minus1 0,1; cumulative 2,5 -> steps 2,3 -> 1,2.
    assert_eq!(std_set.delta_poc_s0_minus1[..2], [0, 1]);
    assert_eq!(std_set.delta_poc_s1_minus1[..2], [1, 2]);
    assert_eq!(std_set.used_by_curr_pic_s0_flag, 0b01);
    assert_eq!(std_set.used_by_curr_pic_s1_flag, 0b10);
    assert_eq!(std_set.used_by_curr_pic_flag, 0b1001);
    assert_eq!(std_set.use_delta_flag, 0, "explicit deltas for every entry");
}

#[test]
fn short_term_ref_set_refuses_non_monotonic_deltas() {
    let set = HevcShortTermRefPicSet {
        num_negative_pics: 2,
        delta_poc_s0: vec![-3, -1],
        used_by_curr_pic_s0: vec![true, true],
        ..Default::default()
    };
    assert!(matches!(
        to_std_short_term_ref_set(&set),
        Err(VkHevcDecodeError::BadParams(_))
    ));
}

/// The synthetic inter-predicted set shared with the parser test in
/// `hevc.rs`: referenced set S0 [-1,-4] / S1 [2] shifted by deltaRps +1
/// with the zero-crossing entry dropped, the self entry unused — derived
/// S0 [-3] (used) / S1 [3] (unused), per-reference flags
/// used [0,1,0,0], use_delta [0,1,1,0] over positions (S0, S0, S1, self).
fn synthetic_predicted_set() -> HevcShortTermRefPicSet {
    HevcShortTermRefPicSet {
        inter_ref_pic_set_prediction_flag: true,
        delta_idx_minus1: 0,
        delta_rps_sign: false,
        abs_delta_rps_minus1: 0,
        num_negative_pics: 1,
        num_positive_pics: 1,
        used_by_curr_pic_s0: vec![true],
        used_by_curr_pic_s1: vec![false],
        delta_poc_s0: vec![-3],
        delta_poc_s1: vec![3],
        num_delta_pocs: 2,
        used_by_curr_pic_flag: vec![false, true, false, false],
        use_delta_flag: vec![false, true, true, false],
    }
}

#[test]
fn predicted_short_term_ref_set_converts_reference_position_masks() {
    let std_set = to_std_short_term_ref_set(&synthetic_predicted_set()).unwrap();
    assert_eq!(
        std_set.flags.inter_ref_pic_set_prediction_flag(),
        1,
        "inter-prediction flag preserved"
    );
    assert_eq!(
        std_set.use_delta_flag, 0b0110,
        "use_delta over ref positions"
    );
    assert_eq!(
        std_set.used_by_curr_pic_flag, 0b0010,
        "used_by_curr_pic_flag over ref positions, not derived entries"
    );
    assert_eq!(
        std_set.used_by_curr_pic_s0_flag, 0b01,
        "derived S0 used mask"
    );
    assert_eq!(std_set.used_by_curr_pic_s1_flag, 0, "derived S1 used mask");
    assert_eq!(
        std_set.delta_poc_s0_minus1[0], 2,
        "step 3 encoded as minus1 2"
    );
    assert_eq!(std_set.delta_poc_s1_minus1[0], 2);
    assert_eq!(std_set.num_negative_pics, 1);
    assert_eq!(std_set.num_positive_pics, 1);
}

#[test]
fn short_term_ref_set_refuses_predicted_without_mirror_flags() {
    let mut no_flags = synthetic_predicted_set();
    no_flags.used_by_curr_pic_flag.clear();
    no_flags.use_delta_flag.clear();
    assert!(
        matches!(
            to_std_short_term_ref_set(&no_flags),
            Err(VkHevcDecodeError::BadParams(_))
        ),
        "predicted set with no mirror flags refuses instead of deriving differently"
    );
    let mut stray = synthetic_predicted_set();
    stray.inter_ref_pic_set_prediction_flag = false;
    assert!(
        matches!(
            to_std_short_term_ref_set(&stray),
            Err(VkHevcDecodeError::BadParams(_))
        ),
        "explicit set carrying stray per-reference flags refuses"
    );
    let mut wide = synthetic_predicted_set();
    wide.used_by_curr_pic_flag = vec![false; 17];
    wide.use_delta_flag = vec![false; 17];
    wide.use_delta_flag[16] = true;
    assert!(
        matches!(
            to_std_short_term_ref_set(&wide),
            Err(VkHevcDecodeError::BadParams(_))
        ),
        "a use_delta bit past the u16 std mask refuses instead of truncating"
    );
}

#[test]
fn predicted_slice_rps_uses_measured_bits_when_a_delta_shifts_to_zero() {
    let mut dpb = HevcPocDpb::new(4);
    let poc3 = poc_info(3, false, &[], &[]);
    let refs = dpb.resolve(&poc3).unwrap();
    let slot3 = dpb.apply(&poc3, &refs).unwrap();
    let mut info = poc_info(6, false, &[-3], &[3]);
    info.params.short_term_ref_pic_sets = vec![HevcShortTermRefPicSet {
        num_negative_pics: 2,
        num_positive_pics: 1,
        used_by_curr_pic_s0: vec![true, true],
        used_by_curr_pic_s1: vec![false],
        delta_poc_s0: vec![-1, -4],
        delta_poc_s1: vec![2],
        num_delta_pocs: 3,
        ..Default::default()
    }];
    info.params.num_short_term_ref_pic_sets = 1;
    info.curr_rps_idx = 1;
    info.short_term_ref_pic_set = synthetic_predicted_set();
    info.slice_rps_bit_length = Some(11);
    let std_pic = std_picture(&info, &dpb);
    // inter(1) + ue(delta_idx 0)(1) + sign(1) + ue(abs_delta 0)(1), then
    // per ref position: unused entries cost 2 bits, the used one costs 1:
    // 4 + 2 + 1 + 2 + 2 = 11.
    assert_eq!(std_pic.NumBitsForSTRefPicSetInSlice, 11);
    assert_eq!(
        std_pic.NumDeltaPocsOfRefRpsIdx, 3,
        "referenced SPS set carries 3 delta POCs"
    );
    assert_eq!(
        std_pic.RefPicSetStCurrBefore,
        [slot3 as u8, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        "the used negative (POC 3) keeps its slot; the unused positive lists nothing"
    );
    assert_eq!(std_pic.RefPicSetStCurrAfter, [0xFF; 8]);

    // The first delta (-1 + 1) vanishes with either encoding. A set used
    // flag omits use_delta_flag, moving the rest of the header one bit earlier.
    info.slice_rps_bit_length = Some(10);
    assert_eq!(std_picture(&info, &dpb).NumBitsForSTRefPicSetInSlice, 10);
    info.slice_rps_bit_length = None;
    assert!(matches!(
        build_std_picture_info(&info, &[]),
        Err(VkHevcDecodeError::BadParams(_))
    ));
}

/// The expected `RefPicSetStCurr*` array for used POCs: their DPB slots in
/// order, padded with `STD_VIDEO_H265_NO_REFERENCE_PICTURE` (0xFF).
fn expected_ref_set(dpb: &HevcPocDpb, used_pocs: &[i32]) -> [u8; 8] {
    let mut out = [0xFFu8; 8];
    for (index, &poc) in used_pocs.iter().enumerate() {
        out[index] = dpb.slot_of(poc).expect("used POC is in the DPB") as u8;
    }
    out
}

/// A synthetic picture info cloned from the clip's AU1 shape (real parameter sets,
/// mutated picture identity) for the POC-table tests.
fn poc_info(poc: i32, is_idr: bool, neg: &[i32], pos: &[i32]) -> HevcPictureInfo {
    let (_au, mut info) = picture_at(1);
    info.poc = poc;
    info.pic_order_cnt_lsb = poc as u32;
    info.is_idr = is_idr;
    info.is_irap = is_idr;
    info.is_reference = true;
    info.short_term_ref_pic_set_sps_flag = false;
    info.short_term_ref_pic_set
        .inter_ref_pic_set_prediction_flag = false;
    info.short_term_ref_pic_set.num_negative_pics = neg.len() as u8;
    info.short_term_ref_pic_set.num_positive_pics = pos.len() as u8;
    info.short_term_ref_pic_set.delta_poc_s0 = neg.to_vec();
    info.short_term_ref_pic_set.delta_poc_s1 = pos.to_vec();
    info.short_term_ref_pic_set.used_by_curr_pic_s0 = vec![true; neg.len()];
    info.short_term_ref_pic_set.used_by_curr_pic_s1 = vec![true; pos.len()];
    info.short_term_ref_pic_set.num_delta_pocs = (neg.len() + pos.len()) as u32;
    info.short_term_ref_poc_deltas = neg.iter().chain(pos.iter()).copied().collect();
    info.num_long_term_sps = 0;
    info.num_long_term_pics = 0;
    info.lt_idx_sps.clear();
    info.poc_lsb_lt.clear();
    info.used_by_curr_pic_lt.clear();
    info.delta_poc_msb_present_flag.clear();
    info.delta_poc_msb_cycle_lt.clear();
    info.read_every_reference();
    info
}

/// The std info `decode_picture` builds for `info` with `dpb` as it is.
fn std_picture(info: &HevcPictureInfo, dpb: &HevcPocDpb) -> StdVideoDecodeH265PictureInfo {
    build_std_picture_info(info, &dpb.resolve(info).unwrap()).unwrap()
}

#[test]
fn poc_table_resolves_rps_by_poc_and_clears_on_idr() {
    let mut dpb = HevcPocDpb::new(4);
    let idr = poc_info(0, true, &[], &[]);
    let refs = dpb.resolve(&idr).unwrap();
    let slot0 = dpb.apply(&idr, &refs).unwrap();
    assert_eq!(dpb.slot_of(0), Some(slot0));

    let pic2 = poc_info(2, false, &[-2], &[]);
    let refs = dpb.resolve(&pic2).unwrap();
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].poc, 0);
    assert_eq!(refs[0].slot, slot0);
    dpb.apply(&pic2, &refs).unwrap();

    // POC 4 references POC 2 (-2) and POC 0 (-4), plus a future POC 6 (+2) that is
    // unused-by-current here only if present: delta +2 with used=true must refuse
    // (no slot at 6), while the negatives resolve.
    let pic4_missing = poc_info(4, false, &[-2, -4], &[2]);
    assert_eq!(
        dpb.resolve(&pic4_missing),
        Err(VkHevcDecodeError::MissingReference(6))
    );
    assert_eq!(dpb.len(), 2, "failed resolve mutates nothing");

    let mut dpb = HevcPocDpb::new(4);
    let refs = dpb.resolve(&idr).unwrap();
    dpb.apply(&idr, &refs).unwrap();
    let pic2 = poc_info(2, false, &[-2], &[]);
    let refs = dpb.resolve(&pic2).unwrap();
    dpb.apply(&pic2, &refs).unwrap();
    let pic4 = poc_info(4, false, &[-2, -4], &[]);
    let refs = dpb.resolve(&pic4).unwrap();
    assert_eq!(
        refs.iter().map(|r| r.poc).collect::<Vec<_>>(),
        vec![2, 0],
        "signalled negative order preserved"
    );
    dpb.apply(&pic4, &refs).unwrap();
    assert!(dpb.slot_of(4).is_some());

    let idr2 = poc_info(0, true, &[], &[]);
    let refs = dpb.resolve(&idr2).unwrap();
    dpb.apply(&idr2, &refs).unwrap();
    assert_eq!(dpb.len(), 1, "IDR clears every prior picture");
    assert_eq!(dpb.slot_of(4), None);
    assert_eq!(dpb.slot_of(2), None);
}

#[test]
fn poc_table_long_term_pins_then_exhausts() {
    fn lt_info(poc: i32, lt_pocs: &[i32]) -> HevcPictureInfo {
        let mut info = poc_info(poc, false, &[], &[]);
        info.num_long_term_pics = lt_pocs.len() as u8;
        info.poc_lsb_lt = lt_pocs.iter().map(|&p| p as u32).collect();
        info.used_by_curr_pic_lt = vec![true; lt_pocs.len()];
        info.delta_poc_msb_present_flag = vec![false; lt_pocs.len()];
        info.delta_poc_msb_cycle_lt = vec![0; lt_pocs.len()];
        info
    }
    let mut dpb = HevcPocDpb::new(2);
    let idr = poc_info(0, true, &[], &[]);
    let refs = dpb.resolve(&idr).unwrap();
    dpb.apply(&idr, &refs).unwrap();
    let pic1 = poc_info(1, false, &[-1], &[]);
    let refs = dpb.resolve(&pic1).unwrap();
    dpb.apply(&pic1, &refs).unwrap();

    // POC 2 references POC 0 long-term: the pin lands, POC 1 (lowest short-term) evicts.
    let pic2 = lt_info(2, &[0]);
    let refs = dpb.resolve(&pic2).unwrap();
    assert_eq!(refs.len(), 1);
    assert!(refs[0].long_term);
    assert_eq!(refs[0].poc, 0);
    dpb.apply(&pic2, &refs).unwrap();
    assert!(
        dpb.is_long_term_pinned(0),
        "long-term pin survives pool pressure"
    );
    assert_eq!(dpb.slot_of(1), None, "lowest short-term evicted");

    // POC 3 long-term-references POC 0 too; POC 2 evicts.
    let pic3 = lt_info(3, &[0]);
    let refs = dpb.resolve(&pic3).unwrap();
    dpb.apply(&pic3, &refs).unwrap();
    assert_eq!(dpb.slot_of(2), None);

    // POC 4 long-term-references both occupants: both pin, nothing can be evicted.
    let pic4 = lt_info(4, &[0, 3]);
    let refs = dpb.resolve(&pic4).unwrap();
    assert_eq!(
        dpb.apply(&pic4, &refs),
        Err(VkHevcDecodeError::DpbExhausted)
    );
    assert_eq!(dpb.len(), 2, "exhaustion leaves the table untouched-sized");
}

/// SPS-indexed long-term entries resolve through the SPS arrays
/// (`lt_idx_sps` -> `lt_ref_pic_poc_lsb_sps` / `used_by_curr_pic_lt_sps_flag`),
/// exactly as HEVC §7.4.8 derives them: the picture's own signalled
/// `poc_lsb_lt`/`used_by_curr_pic_lt` placeholders are deliberately stale
/// here, so only the SPS derivation can produce POCs 4 and 0. The std SPS
/// build carries the same arrays, and unrepresentable counts refuse.
#[test]
fn sps_long_term_entries_resolve_and_build_the_std_set() {
    let mut dpb = HevcPocDpb::new(4);
    let idr = poc_info(0, true, &[], &[]);
    let refs = dpb.resolve(&idr).unwrap();
    let slot0 = dpb.apply(&idr, &refs).unwrap();
    let pic4 = poc_info(4, false, &[-4], &[]);
    let refs = dpb.resolve(&pic4).unwrap();
    let slot4 = dpb.apply(&pic4, &refs).unwrap();

    let mut info = poc_info(6, false, &[], &[]);
    info.params.long_term_ref_pics_present_flag = true;
    info.params.num_long_term_ref_pics_sps = 2;
    info.params.lt_ref_pic_poc_lsb_sps = vec![0, 4];
    info.params.used_by_curr_pic_lt_sps_flag = vec![true, true];
    info.num_long_term_sps = 2;
    info.num_long_term_pics = 0;
    info.lt_idx_sps = vec![1, 0];
    info.poc_lsb_lt = vec![0, 0];
    info.used_by_curr_pic_lt = vec![false, false];
    info.delta_poc_msb_present_flag = vec![false, false];
    info.delta_poc_msb_cycle_lt = vec![0, 0];

    let refs = dpb.resolve(&info).unwrap();
    assert_eq!(
        refs.iter()
            .map(|reference| reference.poc)
            .collect::<Vec<_>>(),
        vec![4, 0],
        "SPS-indexed entries derive POCs through lt_idx_sps order"
    );
    assert!(refs.iter().all(|reference| reference.long_term));
    let std_pic = std_picture(&info, &dpb);
    assert_eq!(
        std_pic.RefPicSetLtCurr,
        [slot4 as u8, slot0 as u8, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        "LtCurr carries the SPS-derived long-term slots"
    );
    dpb.apply(&info, &refs).unwrap();
    assert!(dpb.is_long_term_pinned(4), "SPS long-term entry pins POC 4");
    assert!(dpb.is_long_term_pinned(0), "SPS long-term entry pins POC 0");

    let owned = OwnedStdHevcParams::build(&info.params).unwrap();
    assert_eq!(owned.sps.num_long_term_ref_pics_sps, 2);
    assert!(!owned.sps.pLongTermRefPicsSps.is_null());
    // SAFETY: fixed up by `build` to point at the boxed `long_term`.
    let lt = unsafe { &*owned.sps.pLongTermRefPicsSps };
    assert_eq!(lt.used_by_curr_pic_lt_sps_flag, 0b11);
    assert_eq!(lt.lt_ref_pic_poc_lsb_sps[..2], [0, 4]);

    let mut too_many = info.params.clone();
    too_many.num_long_term_ref_pics_sps = 33;
    assert!(matches!(
        to_std_long_term_sps(&too_many),
        Err(VkHevcDecodeError::BadParams(_))
    ));
    let mut short = info.params.clone();
    short.lt_ref_pic_poc_lsb_sps = vec![0];
    assert!(
        matches!(
            to_std_long_term_sps(&short),
            Err(VkHevcDecodeError::BadParams(_))
        ),
        "mirror arrays shorter than the signalled count refuse"
    );
}

#[test]
fn poc_table_allocation_never_evicts_a_listed_reference() {
    // Capacity-clamped pool (3 slots) full of POC 0, 2, 4. A picture listing all three
    // must exhaust instead of evicting the listed POC 0 into its own slot; a
    // picture listing only POC 4 evicts the unlisted POC 0 and keeps POC 4.
    let mut dpb = HevcPocDpb::new(3);
    for info in [
        poc_info(0, true, &[], &[]),
        poc_info(2, false, &[-2], &[]),
        poc_info(4, false, &[-2, -4], &[]),
    ] {
        let refs = dpb.resolve(&info).unwrap();
        dpb.apply(&info, &refs).unwrap();
    }
    let all_listed = poc_info(6, false, &[-2, -4, -6], &[]);
    let refs = dpb.resolve(&all_listed).unwrap();
    assert_eq!(refs.len(), 3);
    assert_eq!(
        dpb.apply(&all_listed, &refs),
        Err(VkHevcDecodeError::DpbExhausted),
        "every occupant is a listed reference: allocation must refuse"
    );
    assert!(
        dpb.slot_of(0).is_some(),
        "the listed lowest-POC reference was not evicted"
    );

    let one_listed = poc_info(6, false, &[-2], &[]);
    let refs = dpb.resolve(&one_listed).unwrap();
    dpb.apply(&one_listed, &refs).unwrap();
    assert_eq!(dpb.slot_of(0), None, "the unlisted lowest POC made room");
    assert!(dpb.slot_of(4).is_some(), "the listed reference survives");
    assert!(dpb.slot_of(6).is_some(), "the current picture was inserted");
}

/// As for the leading pictures of a random access point, which itself predicts from nothing.
#[test]
fn a_picture_kept_for_later_ones_is_listed_after_the_used_references() {
    let mut dpb = HevcPocDpb::new(4);
    let mut decode = |info: &HevcPictureInfo, limit| {
        let refs = dpb.resolve(info).unwrap();
        let slot = dpb.apply(info, &refs).unwrap();
        let listed = listed_references(&dpb, slot, &refs, limit);
        let pocs: Vec<i32> = listed.iter().map(|reference| reference.poc).collect();
        assert!(listed.iter().all(|reference| reference.slot != slot));
        pocs
    };
    assert!(decode(&poc_info(0, true, &[], &[]), 16).is_empty());
    assert_eq!(decode(&poc_info(8, false, &[-8], &[]), 16), [0]);
    let mut random_access = poc_info(16, false, &[-8, -16], &[]);
    let used = &mut random_access.short_term_ref_pic_set.used_by_curr_pic_s0;
    *used = vec![false, false];
    assert_eq!(
        decode(&random_access, 16),
        [0, 8],
        "kept, not predicted from"
    );
    let mut leading = poc_info(12, false, &[-4, -12], &[4]);
    leading.short_term_ref_pic_set.used_by_curr_pic_s0 = vec![true, false];
    assert_eq!(decode(&leading, 16), [8, 16, 0], "the used ones first");
    let mut next = poc_info(20, false, &[-4, -8, -20], &[]);
    next.short_term_ref_pic_set.used_by_curr_pic_s0 = vec![true, true, false];
    assert_eq!(
        decode(&next, 2),
        [16, 12],
        "a small limit keeps the used ones"
    );
}

#[test]
fn poc_table_does_not_guess_a_cycle_for_a_long_term_picture() {
    let mut dpb = HevcPocDpb::new(3);
    let anchor = dpb.apply(&poc_info(0, true, &[], &[]), &[]).unwrap();
    let mut info = poc_info(200, false, &[], &[]);
    info.params.log2_max_pic_order_cnt_lsb_minus4 = 4;
    info.params.long_term_ref_pics_present_flag = true;
    info.num_long_term_pics = 1;
    info.poc_lsb_lt = vec![0];
    info.used_by_curr_pic_lt = vec![true];
    info.delta_poc_msb_present_flag = vec![false];
    // POC 0 is the only matching retained picture even after half a cycle.
    assert_eq!(dpb.resolve(&info).unwrap()[0].slot, anchor);
    let picture = std_picture(&info, &dpb);
    assert_eq!(picture.RefPicSetLtCurr[0], anchor as u8);

    // An explicit out-of-range cycle must not wrap or silently alias POC 0.
    info.delta_poc_msb_present_flag[0] = true;
    info.delta_poc_msb_cycle_lt = vec![1 << 24];
    assert!(matches!(
        dpb.resolve(&info),
        Err(VkHevcDecodeError::BadParams(_))
    ));
    info.used_by_curr_pic_lt[0] = false;
    assert!(matches!(
        dpb.apply(&info, &[]),
        Err(VkHevcDecodeError::BadParams(_))
    ));
    assert_eq!(dpb.slot_of(0), Some(anchor));
    assert_eq!(dpb.len(), 1);
    let bad_short_term = poc_info(i32::MIN, false, &[-1], &[]);
    assert!(matches!(
        dpb.resolve(&bad_short_term),
        Err(VkHevcDecodeError::BadParams(_))
    ));
}

#[test]
fn poc_table_releases_replaced_long_term_slots() {
    let mut dpb = HevcPocDpb::new(2);
    dpb.apply(&poc_info(0, true, &[], &[]), &[]).unwrap();
    let mut info = poc_info(1, false, &[], &[]);
    info.num_long_term_pics = 1;
    info.params.long_term_ref_pics_present_flag = true;
    info.delta_poc_msb_present_flag = vec![true];
    info.delta_poc_msb_cycle_lt = vec![0];
    info.used_by_curr_pic_lt = vec![true];
    for poc in 1..16 {
        info.poc = poc;
        info.pic_order_cnt_lsb = poc as u32;
        info.poc_lsb_lt = vec![(poc - 1) as u32];
        let refs = dpb.resolve(&info).unwrap();
        let target = dpb.apply(&info, &refs).unwrap();
        assert_ne!(target, refs[0].slot);
        assert!(dpb.is_long_term_pinned(poc - 1));
        assert!(dpb.slot_of(poc - 2).is_none());
    }
}

#[test]
fn poc_table_keeps_a_recovery_picture_across_multiple_poc_cycles() {
    let mut dpb = HevcPocDpb::new(3);
    let anchor = dpb.apply(&poc_info(0, true, &[], &[]), &[]).unwrap();
    let mut info = poc_info(1, false, &[-1], &[]);
    dpb.apply(&info, &dpb.resolve(&info).unwrap()).unwrap();
    info.params.log2_max_pic_order_cnt_lsb_minus4 = 4;
    info.params.long_term_ref_pics_present_flag = true;
    info.num_long_term_pics = 1;
    info.poc_lsb_lt = vec![0];
    info.delta_poc_msb_present_flag = vec![true];
    info.delta_poc_msb_cycle_lt = vec![0];
    info.used_by_curr_pic_lt = vec![false];
    for poc in 2..=769 {
        info.poc = poc;
        info.pic_order_cnt_lsb = poc as u32 & 255;
        info.delta_poc_msb_cycle_lt[0] = poc as u32 >> 8;
        // The recovery anchor stays in the RPS, unused until needed.
        info.used_by_curr_pic_lt[0] = poc == 769;
        let refs = dpb.resolve(&info).unwrap();
        assert_eq!(refs[0].poc, poc - 1);
        if poc == 769 {
            assert_eq!(refs[1].slot, anchor);
            assert_ne!(refs[0].slot, anchor);
            let picture = std_picture(&info, &dpb);
            assert_eq!(picture.RefPicSetLtCurr[0], anchor as u8);
        } else {
            assert_eq!(refs.len(), 1);
        }
        assert_ne!(dpb.apply(&info, &refs).unwrap(), anchor);
        assert_eq!(dpb.slot_of(0), Some(anchor));
    }
}

#[test]
fn poc_table_dead_unused_refs_need_no_slot() {
    let mut dpb = HevcPocDpb::new(2);
    let idr = poc_info(0, true, &[], &[]);
    let refs = dpb.resolve(&idr).unwrap();
    dpb.apply(&idr, &refs).unwrap();
    // delta -4 (POC -4, never inserted) but unused-by-current: resolves fine.
    let mut info = poc_info(2, false, &[-2, -4], &[]);
    info.short_term_ref_pic_set.used_by_curr_pic_s0 = vec![true, false];
    let refs = dpb.resolve(&info).unwrap();
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].poc, 0);
}

/// The driver counts through the reference picture set, so a lost picture keeps its place.
#[test]
fn a_lost_reference_no_slice_reads_does_not_stop_the_picture() {
    let mut dpb = HevcPocDpb::new(4);
    for info in [poc_info(0, true, &[], &[]), poc_info(1, false, &[-1], &[])] {
        dpb.apply(&info, &dpb.resolve(&info).unwrap()).unwrap();
    }
    // Pictures 2 to 4 never came. The host repairs from picture 1, second in the set.
    let mut repair = poc_info(5, false, &[-1, -4], &[]);
    assert_eq!(
        dpb.resolve(&repair),
        Err(VkHevcDecodeError::MissingReference(4)),
        "a slice that reads the whole set needs picture 4"
    );
    repair.edit_slice(|header| header.num_ref_idx_l0_active_minus1 = 0);
    assert_eq!(
        dpb.resolve(&repair),
        Err(VkHevcDecodeError::MissingReference(4)),
        "the first entry of the set is the default"
    );
    repair.edit_slice(|header| {
        let lists = &mut header.ref_pic_list_modification;
        lists.ref_pic_list_modification_flag_l0 = true;
        lists.list_entry_l0 = vec![1];
    });
    let refs = dpb.resolve(&repair).unwrap();
    let kept = dpb.slot_of(1).unwrap();
    assert_eq!(
        refs.iter().map(|r| r.slot).collect::<Vec<_>>(),
        [kept, kept]
    );
    let picture = build_std_picture_info(&repair, &refs).unwrap();
    assert_eq!(
        picture.RefPicSetStCurrBefore[..3],
        [kept as u8, kept as u8, 0xFF]
    );
    assert_eq!(dedup_references(&refs).len(), 1, "bound once");
    // An intra picture reads none of them, even when all are gone.
    let mut intra = poc_info(9, false, &[-1, -2], &[]);
    intra.edit_slice(|header| header.slice_type = SliceKind::I);
    assert!(dpb.resolve(&intra).unwrap().is_empty());
    assert_eq!(std_picture(&intra, &dpb).RefPicSetStCurrBefore, [0xFF; 8]);
}

#[test]
fn clip_sequence_resolves_through_the_poc_table() {
    let samples = clip_samples();
    let mut parser = HevcParser::new();
    let mut dpb = HevcPocDpb::new(8);
    for (index, au) in samples.iter().enumerate() {
        let info = parser.parse_access_unit(au).unwrap();
        let refs = dpb
            .resolve(&info)
            .unwrap_or_else(|e| panic!("AU {index} poc {} must resolve: {e}", info.poc));
        dpb.apply(&info, &refs).unwrap();
        assert!(dpb.slot_of(info.poc).is_some(), "AU {index} inserted");
        assert!(dpb.len() <= 8);
    }
}

/// Regression for the laptop HEVC gate (780M, slots=3): hashes 1–2 matched
/// FFmpeg and 3–5 diverged. The std RefPicSet arrays were built as 64-bit
/// used-bit masks instead of DPB slot indices, so AU2 (the third picture,
/// first with two used references) carried `RefPicSetStCurrBefore = [3, 0,
/// …]` — slot 3 does not exist in a 3-slot session — and AU1 carried
/// `[1, …]`, its own setup slot. Drives the gate shape (30 AUs, 3 slots)
/// through resolve + std-info build + apply and pins the first pictures'
/// arrays exactly, then asserts the slot invariants for every picture.
#[test]
fn clip_std_ref_sets_point_at_the_referenced_slots() {
    const NO_REF: u8 = 0xFF;
    let samples = clip_samples();
    let mut parser = HevcParser::new();
    let mut dpb = HevcPocDpb::new(3);
    for (index, au) in samples.iter().take(30).enumerate() {
        let info = parser.parse_access_unit(au).unwrap();
        let refs = dpb
            .resolve(&info)
            .unwrap_or_else(|e| panic!("AU {index} poc {} must resolve: {e}", info.poc));
        let std_pic = build_std_picture_info(&info, &refs)
            .unwrap_or_else(|e| panic!("AU {index} poc {} must build: {e}", info.poc));
        let set = &info.short_term_ref_pic_set;
        let used_pocs = |deltas: &[i32], used: &[bool]| -> Vec<i32> {
            deltas
                .iter()
                .zip(used.iter())
                .filter_map(|(&delta, &used)| used.then_some(info.poc + delta))
                .collect()
        };
        assert_eq!(
            std_pic.RefPicSetStCurrBefore,
            expected_ref_set(
                &dpb,
                &used_pocs(&set.delta_poc_s0, &set.used_by_curr_pic_s0),
            ),
            "AU {index} poc {}: StCurrBefore must carry the used negative \
             references' DPB slots",
            info.poc,
        );
        assert_eq!(
            std_pic.RefPicSetStCurrAfter,
            expected_ref_set(
                &dpb,
                &used_pocs(&set.delta_poc_s1, &set.used_by_curr_pic_s1),
            ),
            "AU {index} poc {}: StCurrAfter must carry the used positive \
             references' DPB slots",
            info.poc,
        );
        let lt_used: Vec<i32> = info
            .used_by_curr_pic_lt
            .iter()
            .enumerate()
            .filter(|&(_, &used)| used)
            .map(|(i, _)| long_term_poc(&info, i, &dpb).unwrap())
            .collect();
        assert_eq!(
            std_pic.RefPicSetLtCurr,
            expected_ref_set(&dpb, &lt_used),
            "AU {index} poc {}: LtCurr must carry the used long-term \
             references' DPB slots",
            info.poc,
        );
        assert_eq!(
            std_pic.NumDeltaPocsOfRefRpsIdx, 0,
            "AU {index} poc {}: slice-signalled non-predicted sets carry no \
             referenced-RPS delta count",
            info.poc,
        );
        // The gate's hashed pictures, pinned exactly (slots cycle
        // 0,1,2,0,1… as the 3-slot pool evicts the lowest POC).
        match index {
            0 => assert_eq!(std_pic.RefPicSetStCurrBefore, [NO_REF; 8], "AU0 IDR"),
            1 => assert_eq!(
                std_pic.RefPicSetStCurrBefore,
                [0, NO_REF, NO_REF, NO_REF, NO_REF, NO_REF, NO_REF, NO_REF],
                "AU1 poc 1 references POC 0 at slot 0 (the mask bug sent [1, 0, …])"
            ),
            2 => assert_eq!(
                std_pic.RefPicSetStCurrBefore,
                [1, 0, NO_REF, NO_REF, NO_REF, NO_REF, NO_REF, NO_REF],
                "AU2 poc 2 references POC 1 (slot 1) then POC 0 (slot 0); \
                 the mask bug sent [3, 0, …], a nonexistent slot"
            ),
            3 => assert_eq!(
                std_pic.RefPicSetStCurrBefore,
                [2, 1, NO_REF, NO_REF, NO_REF, NO_REF, NO_REF, NO_REF],
                "AU3 poc 3 references POC 2 (slot 2) then POC 1 (slot 1)"
            ),
            4 => assert_eq!(
                std_pic.RefPicSetStCurrBefore,
                [0, 2, NO_REF, NO_REF, NO_REF, NO_REF, NO_REF, NO_REF],
                "AU4 poc 4 references POC 3 (slot 0) then POC 2 (slot 2)"
            ),
            _ => {}
        }
        let current = dpb.apply(&info, &refs).unwrap();
        assert_eq!(
            dpb.slot_of(info.poc),
            Some(current),
            "AU {index} poc {}: setup slot is the applied slot",
            info.poc,
        );
        assert!(
            !refs.iter().any(|reference| reference.slot == current),
            "AU {index} poc {}: the current picture must never reuse a \
             referenced slot",
            info.poc,
        );
    }
}

/// The arrays are compacted slot lists (HEVC §8.3.2 step 2 collects only
/// used-by-current POCs), not positions in the full delta list: an unused
/// entry takes no slot position in Before, After does not shift by the
/// negative count, and an unused long-term entry takes no LtCurr position.
#[test]
fn std_ref_sets_compact_used_entries_in_signalled_order() {
    let mut dpb = HevcPocDpb::new(4);
    for info in [
        poc_info(0, true, &[], &[]),
        poc_info(2, false, &[-2], &[]),
        poc_info(4, false, &[-2, -4], &[]),
        poc_info(5, false, &[-1, -3, -5], &[]),
    ] {
        let refs = dpb.resolve(&info).unwrap();
        dpb.apply(&info, &refs).unwrap();
    }
    // Slots now hold POC 0, 2, 4, 5 at 0, 1, 2, 3.
    let mut b_pic = poc_info(3, false, &[-1, -3], &[1, 2]);
    b_pic.short_term_ref_pic_set.used_by_curr_pic_s0 = vec![true, false];
    b_pic.short_term_ref_pic_set.used_by_curr_pic_s1 = vec![false, true];
    let std_pic = std_picture(&b_pic, &dpb);
    assert_eq!(
        std_pic.RefPicSetStCurrBefore,
        [1, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        "only the used negative (POC 2, slot 1) is listed, 0xFF-padded"
    );
    assert_eq!(
        std_pic.RefPicSetStCurrAfter,
        [3, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        "the used positive (POC 5, slot 3) is compacted to position 0, \
         past the unused POC 4 entry"
    );

    let mut lt_pic = poc_info(6, false, &[], &[]);
    lt_pic.num_long_term_pics = 2;
    lt_pic.poc_lsb_lt = vec![0, 4];
    lt_pic.used_by_curr_pic_lt = vec![false, true];
    lt_pic.delta_poc_msb_present_flag = vec![false, false];
    lt_pic.delta_poc_msb_cycle_lt = vec![0, 0];
    let std_pic = std_picture(&lt_pic, &dpb);
    assert_eq!(
        std_pic.RefPicSetLtCurr,
        [2, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        "only the used long-term entry (POC 4, slot 2) is listed, compacted"
    );
}

#[test]
fn slice_packing_rebuilds_annex_b_at_phase1_ranges() {
    let (au, info) = first_picture();
    let mut packed = Vec::new();
    let mut offsets = Vec::new();
    let ranges = info.slices.iter().map(|s| &s.nal_range);
    pack_annex_b_slices(&au, ranges, &mut packed, &mut offsets).unwrap();
    assert_eq!(offsets.len(), info.slices.len());
    assert!(!offsets.is_empty());
    assert_eq!(offsets[0], 0);
    for (slice, offset) in info.slices.iter().zip(&offsets) {
        let at = *offset as usize;
        assert_eq!(&packed[at..at + 4], &[0, 0, 0, 1], "start code per slice");
        // HEVC NAL header byte: nal_unit_type in bits 1..7 (IDR_N_LP = 20 here).
        assert_eq!(
            (packed[at + 4] >> 1) & 0x3F,
            info.nal_unit_type,
            "packed bytes carry the slice NAL header"
        );
        assert_eq!(
            &packed[at + 4..at + 4 + (slice.nal_range.end - slice.nal_range.start)],
            &au[slice.nal_range.clone()],
            "packed bytes are the Phase-1 NAL range verbatim"
        );
    }
    let expected: usize = info
        .slices
        .iter()
        .map(|slice| 4 + (slice.nal_range.end - slice.nal_range.start))
        .sum();
    assert_eq!(packed.len(), expected);
}

#[test]
fn std_picture_info_carries_slot_indices_and_bit_count() {
    let (_au0, idr) = picture_at(0);
    let (_au, info) = picture_at(1);
    let set = &info.short_term_ref_pic_set;
    eprintln!(
        "vk_decode_hevc AU1: poc={} nal={} slice_poc_lsb={} sps_flag={} inter={} \
         neg={:?} pos={:?} used_s0={:?} used_s1={:?} lt={:?} slice_type={:?}",
        info.poc,
        info.nal_unit_type,
        info.pic_order_cnt_lsb,
        info.short_term_ref_pic_set_sps_flag,
        set.inter_ref_pic_set_prediction_flag,
        set.delta_poc_s0,
        set.delta_poc_s1,
        set.used_by_curr_pic_s0,
        set.used_by_curr_pic_s1,
        info.used_by_curr_pic_lt,
        info.slices[0].header.slice_type,
    );
    // AU1 references the AU0 IDR, so seed the DPB with it first (the
    // pre-apply state `decode_picture` builds the std info against).
    let mut dpb = HevcPocDpb::new(3);
    let idr_refs = dpb.resolve(&idr).unwrap();
    dpb.apply(&idr, &idr_refs).unwrap();
    let std_pic = std_picture(&info, &dpb);
    assert_eq!(std_pic.PicOrderCntVal, info.poc);
    // Not the current set's delta count: FFmpeg sends the referenced
    // SPS set's count only for a slice-signalled inter-predicted set,
    // and 0 for SPS and slice non-predicted sets alike.
    assert_eq!(
        std_pic.NumDeltaPocsOfRefRpsIdx, 0,
        "no referenced-RPS delta count for a non-predicted set"
    );
    if info.short_term_ref_pic_set_sps_flag {
        assert_eq!(
            std_pic.NumBitsForSTRefPicSetInSlice, 0,
            "SPS sets count no slice bits"
        );
    } else if set.inter_ref_pic_set_prediction_flag {
        // The parser-mirrored flags count the bits (see
        // `predicted_slice_rps_uses_measured_bits_when_a_delta_shifts_to_zero`);
        // reaching here with a predicted AU1 means the clip changed shape.
        panic!("AU1 slice RPS predicted: pin its bit count here");
    } else {
        // AU1's set (one negative delta -1, used): ue(1) + ue(0) + ue(0) + 1 = 3+1+1+1.
        assert_eq!(std_pic.NumBitsForSTRefPicSetInSlice, 6);
    }
    // Slot arrays: the DPB slot of each used POC in signalled order,
    // padded with 0xFF (NO_REFERENCE) — never bitmasks over the RPS.
    let used_pocs = |deltas: &[i32], used: &[bool]| -> Vec<i32> {
        deltas
            .iter()
            .zip(used.iter())
            .filter_map(|(&delta, &used)| used.then_some(info.poc + delta))
            .collect()
    };
    assert_eq!(
        std_pic.RefPicSetStCurrBefore,
        expected_ref_set(
            &dpb,
            &used_pocs(&set.delta_poc_s0, &set.used_by_curr_pic_s0)
        ),
        "StCurrBefore carries used negative POCs' slots"
    );
    assert_eq!(
        std_pic.RefPicSetStCurrAfter,
        expected_ref_set(
            &dpb,
            &used_pocs(&set.delta_poc_s1, &set.used_by_curr_pic_s1)
        ),
        "StCurrAfter carries used positive POCs' slots"
    );
    let lt_used: Vec<i32> = info
        .used_by_curr_pic_lt
        .iter()
        .enumerate()
        .filter(|&(_, &used)| used)
        .map(|(index, _)| long_term_poc(&info, index, &dpb).unwrap())
        .collect();
    assert_eq!(
        std_pic.RefPicSetLtCurr,
        expected_ref_set(&dpb, &lt_used),
        "LtCurr carries used long-term POCs' slots"
    );
    eprintln!(
        "vk_decode_hevc AU1 std pic: NumBits={} num_delta_pocs={} before={:?} after={:?} lt={:?}",
        std_pic.NumBitsForSTRefPicSetInSlice,
        std_pic.NumDeltaPocsOfRefRpsIdx,
        std_pic.RefPicSetStCurrBefore,
        std_pic.RefPicSetStCurrAfter,
        std_pic.RefPicSetLtCurr,
    );
}

#[test]
fn inter_predicted_slice_rps_without_mirror_flags_refuses_at_picture_info_stage() {
    // Flipping the inter flag on the clip's explicit AU1 set leaves no
    // reconstructed per-reference flags: the bit count cannot be derived
    // and the build refuses rather than guessing (parser-built predicted
    // sets carry the flags and count — see the synthetic test above).
    let (_au, mut info) = picture_at(1);
    info.short_term_ref_pic_set_sps_flag = false;
    info.short_term_ref_pic_set
        .inter_ref_pic_set_prediction_flag = true;
    assert!(matches!(
        build_std_picture_info(&info, &[]),
        Err(VkHevcDecodeError::BadParams(_))
    ));
}

#[test]
fn pps_scaling_pointer_follows_only_the_pps_flag() {
    let (_au, info) = first_picture();
    let mut params = info.params.clone();
    params.pps_scaling_list_data_present_flag = false;
    params.scaling_list_data_present_flag = true;
    let owned = OwnedStdHevcParams::build(&params).unwrap();
    assert!(
        owned.pps.pScalingLists.is_null(),
        "PPS flag clear: null pointer, the SPS lists apply"
    );
    assert!(
        !owned.sps.pScalingLists.is_null(),
        "SPS flag set: the SPS lists are handed over"
    );
    params.pps_scaling_list_data_present_flag = true;
    let owned = OwnedStdHevcParams::build(&params).unwrap();
    assert!(
        !owned.pps.pScalingLists.is_null(),
        "PPS flag set: the PPS lists are handed over"
    );
}

#[test]
fn short_term_rps_count_must_match_the_resolved_sets() {
    assert!(hevc_short_term_sets_valid(0, 0));
    assert!(hevc_short_term_sets_valid(2, 2));
    assert!(hevc_short_term_sets_valid(32, 32));
    assert!(
        !hevc_short_term_sets_valid(2, 1),
        "a named set the array does not carry refuses"
    );
    assert!(
        !hevc_short_term_sets_valid(0, 1),
        "sets beyond the signalled count refuse"
    );
    assert!(
        !hevc_short_term_sets_valid(33, 33),
        "over the spec's 32-set range refuses"
    );
    // The refusal reaches `OwnedStdHevcParams::build` as `BadParams`
    // before any std struct is handed to the driver.
    let (_au, info) = first_picture();
    let mut params = info.params.clone();
    params.num_short_term_ref_pic_sets = (params.short_term_ref_pic_sets.len() + 1) as u8;
    assert!(matches!(
        OwnedStdHevcParams::build(&params),
        Err(VkHevcDecodeError::BadParams(_))
    ));
}

#[test]
fn vps_ptl_mirrors_independently_of_the_sps_ptl() {
    let (_au, info) = first_picture();
    let mut params = info.params.clone();
    let sps_level = params.profile_tier_level.general_level_idc;
    let vps_level = if sps_level == 120 { 123 } else { 120 };
    let vps_tier = !params.profile_tier_level.general_tier_flag;
    {
        let vps = params.vps.as_mut().expect("clip carries a VPS");
        vps.profile_tier_level.general_level_idc = vps_level;
        vps.profile_tier_level.general_tier_flag = vps_tier;
    }
    let owned = OwnedStdHevcParams::build(&params).unwrap();
    assert_eq!(
        owned.ptl.general_level_idc,
        std_level_idc(sps_level).unwrap(),
        "the SPS std PTL still carries the SPS values"
    );
    let std_vps = owned.vps.as_ref().expect("clip VPS mirrored");
    assert!(!std_vps.pProfileTierLevel.is_null(), "VPS PTL fixed up");
    assert!(
        !ptr::eq(std_vps.pProfileTierLevel, ptr::from_ref(&owned.ptl)),
        "the VPS PTL is its own storage, not the SPS PTL aliased"
    );
    // SAFETY: fixed up by `build` to point at the boxed `vps_ptl` field.
    let vps_ptl = unsafe { &*std_vps.pProfileTierLevel };
    assert_eq!(
        vps_ptl.general_level_idc,
        std_level_idc(vps_level).unwrap(),
        "the Std VPS carries the signalled VPS level"
    );
    assert_eq!(vps_ptl.flags.general_tier_flag(), u32::from(vps_tier));
    assert_eq!(
        owned.vps_ptl.expect("owned VPS PTL").general_level_idc,
        std_level_idc(vps_level).unwrap()
    );
}

#[test]
fn idr_picture_counts_no_st_ref_pic_set_bits() {
    let (_au, mut info) = picture_at(1);
    info.is_idr = true;
    info.is_irap = true;
    info.short_term_ref_pic_set_sps_flag = false;
    info.short_term_ref_pic_set
        .inter_ref_pic_set_prediction_flag = false;
    let std_pic = build_std_picture_info(&info, &[]).unwrap();
    assert_eq!(
        std_pic.NumBitsForSTRefPicSetInSlice, 0,
        "IDR signals no st_ref_pic_set syntax"
    );
    assert_eq!(
        std_pic.RefPicSetStCurrBefore, [0xFFu8; 8],
        "IDR derives empty reference lists"
    );
    assert_eq!(std_pic.RefPicSetStCurrAfter, [0xFFu8; 8]);
    assert_eq!(std_pic.RefPicSetLtCurr, [0xFFu8; 8]);
}

#[test]
fn owned_std_hevc_params_populates_true_chroma_format_idc_for_444() {
    let samples = clip444_samples(false);
    let mut parser = HevcParser::new();
    let info = parser.parse_access_unit(&samples[0]).expect("4:4:4 AU0");
    assert_eq!(info.params.chroma_format_idc, 3);
    let owned = OwnedStdHevcParams::build(&info.params).unwrap();
    assert_eq!(
        owned.sps.chroma_format_idc,
        vk::native::StdVideoH265ChromaFormatIdc_STD_VIDEO_H265_CHROMA_FORMAT_IDC_444
    );
}

#[test]
fn explicit_slice_rps_includes_inter_prediction_bit_when_sps_has_rps() {
    let mut dpb = HevcPocDpb::new(4);
    let poc0 = poc_info(0, true, &[], &[]);
    let refs = dpb.resolve(&poc0).unwrap();
    dpb.apply(&poc0, &refs).unwrap();

    let mut info = poc_info(1, false, &[-1], &[]);
    info.params.num_short_term_ref_pic_sets = 0;
    let without_sps = std_picture(&info, &dpb);
    // No SPS RPS: no inter_ref_pic_set_prediction_flag bit -> ue(1)+ue(0)+ue(0)+1 = 6 bits.
    assert_eq!(without_sps.NumBitsForSTRefPicSetInSlice, 6);

    info.params.num_short_term_ref_pic_sets = 1;
    let with_sps = std_picture(&info, &dpb);
    // SPS has >= 1 RPS: st_ref_pic_set(stRpsIdx != 0) starts with 1-bit inter flag -> 7 bits.
    assert_eq!(with_sps.NumBitsForSTRefPicSetInSlice, 7);
}

#[test]
fn dedup_references_merges_long_term_on_duplicate_slots() {
    let refs = vec![
        PocRef {
            slot: 2,
            poc: 0,
            long_term: false,
        },
        PocRef {
            slot: 1,
            poc: 4,
            long_term: false,
        },
        PocRef {
            slot: 2,
            poc: 0,
            long_term: true,
        },
        PocRef {
            slot: 1,
            poc: 4,
            long_term: false,
        },
    ];
    assert_eq!(
        dedup_references(&refs).as_slice(),
        [
            PocRef {
                slot: 2,
                poc: 0,
                long_term: true
            },
            PocRef {
                slot: 1,
                poc: 4,
                long_term: false
            },
        ],
        "first-seen order, long-term merged onto the duplicate slot"
    );
}

/// The Phase 2 gate: decode the clip's first 30 access units natively and compare
/// the luma hash of the first complete pictures against the software FFmpeg path
/// (`media::VideoDecoder` with no hardware, `Codec::Hevc`). A device without video
/// decode reports its caps and returns — that is a probe result, not a pass.
/// NEVER RUN HERE: this host is banned from Vulkan decode execution.
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_h265; \
            run with --ignored --nocapture on a suitable host (never the banned one)"]
fn vk_decode_hevc_clip_luma_matches_ffmpeg() {
    use sha2::{Digest, Sha256};
    let samples = clip_samples();
    let mut parser = HevcParser::new();
    let first = parser
        .parse_access_unit(&samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    eprintln!(
        "vk_decode_hevc gate: profile={} level={} coded={}x{} display={}x{} \
         max_dec_pic_buffering={:?}",
        params.profile_tier_level.general_profile_idc,
        params.profile_tier_level.general_level_idc,
        params.coded_width,
        params.coded_height,
        params.display_width,
        params.display_height,
        params.max_dec_pic_buffering_minus1,
    );
    let mut session = match Session::open(&params, 8 << 20) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("vk_decode_hevc gate: UNSUPPORTED here: {error}");
            return;
        }
    };
    eprintln!(
        "vk_decode_hevc gate: mode={} dpb_format={} output_format={}",
        session.mode(),
        session.core.format.as_raw(),
        session.core.output_format.as_raw()
    );
    const HASHED: usize = 5;
    // Hash every decoded picture with its POC, then compare in display
    // (POC) order: native decode returns decode order, FFmpeg display
    // order, and a reordering clip's first decoded pictures are not its
    // first displayed ones (see `display_order_hashes`).
    let mut vk_poc_hashes: Vec<(i32, String)> = Vec::new();
    let mut parser = HevcParser::new();
    for (index, au) in samples.iter().take(30).enumerate() {
        let info = parser
            .parse_access_unit(au)
            .unwrap_or_else(|e| panic!("AU {index}: {e}"));
        let decoded = session
            .decode_picture(au, &info)
            .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"))
            .expect("clip pictures are for output");
        let plane = session
            .copy_plane0_to_host(decoded.output_image)
            .unwrap_or_else(|e| panic!("plane copy AU {index}: {e}"));
        assert_eq!(
            plane.len(),
            (params.display_width * params.display_height) as usize
                * plane0_bytes_per_sample(session.core.output_format),
            "tight display luma rows (2 bytes/sample at 10-bit)"
        );
        vk_poc_hashes.push((info.poc, format!("{:x}", Sha256::digest(&plane))));
    }
    eprintln!(
        "vk_decode_hevc gate: POCs in decode order (first 8): {:?}",
        vk_poc_hashes
            .iter()
            .take(8)
            .map(|(poc, _)| *poc)
            .collect::<Vec<_>>()
    );
    let vk_hashes = display_order_hashes(&vk_poc_hashes, HASHED);
    assert_eq!(
        vk_hashes.len(),
        HASHED,
        "first pictures hashed (decode order): {vk_poc_hashes:?}"
    );
    match ffmpeg_luma_hashes(
        crate::media::Codec::Hevc,
        &samples,
        HASHED,
        params.display_width,
        params.display_height,
    ) {
        Some(ffmpeg_hashes) => {
            eprintln!("vk_decode_hevc gate: native hashes  {vk_hashes:?}");
            eprintln!("vk_decode_hevc gate: ffmpeg hashes  {ffmpeg_hashes:?}");
            assert_eq!(vk_hashes, ffmpeg_hashes, "luma must match FFmpeg exactly");
        }
        None => {
            eprintln!(
                "vk_decode_hevc gate: no FFmpeg luma reference available here; \
                 native hashes (stability across runs not compared): {vk_hashes:?}"
            );
        }
    }
}

/// The 10-bit Main10 gate: the 8-bit gate above with the Main10 fixture. The session
/// must open the 10-bit two-plane output (asserted, never an 8-bit fall-through), and
/// both sides hash true 10-bit luma codes — the Vulkan copy's high-bits words reduced
/// by `vk10_luma_code_bytes`, the software plane by `ffmpeg_luma10_hashes` — so the
/// compare is exact, not a downconvert or a non-zero check. A device without video
/// decode reports its caps and returns. NEVER RUN HERE: this host is banned from
/// Vulkan decode execution.
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_h265 \
            (10-bit 4:2:0); run with --ignored --nocapture on a suitable host \
            (never the banned one)"]
fn vk_decode_hevc_main10_clip_luma10_matches_ffmpeg() {
    use sha2::{Digest, Sha256};
    let samples = clip10_samples();
    let mut parser = HevcParser::new();
    let first = parser
        .parse_access_unit(&samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    assert_eq!(
        params.profile_tier_level.general_profile_idc, 2,
        "Main10 fixture"
    );
    assert_eq!(
        (params.bit_depth_luma_minus8, params.bit_depth_chroma_minus8),
        (2, 2),
        "10-bit fixture"
    );
    eprintln!(
        "vk_decode_hevc Main10 gate: profile={} level={} coded={}x{} display={}x{} \
         max_dec_pic_buffering={:?}",
        params.profile_tier_level.general_profile_idc,
        params.profile_tier_level.general_level_idc,
        params.coded_width,
        params.coded_height,
        params.display_width,
        params.display_height,
        params.max_dec_pic_buffering_minus1,
    );
    let mut session = match Session::open(&params, 8 << 20) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("vk_decode_hevc Main10 gate: UNSUPPORTED here: {error}");
            return;
        }
    };
    assert_eq!(
        session.core.output_format.as_raw(),
        vk::Format::G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16.as_raw(),
        "a Main10 session opens the 10-bit two-plane output, never 8-bit"
    );
    eprintln!(
        "vk_decode_hevc Main10 gate: mode={} dpb_format={} output_format={}",
        session.mode(),
        session.core.format.as_raw(),
        session.core.output_format.as_raw()
    );
    const HASHED: usize = 5;
    // Hash every decoded picture with its POC, then compare in display
    // (POC) order: this x265 clip reorders B-frames, so native decode
    // order and the FFmpeg display order differ within the first five
    // pictures (see `display_order_hashes`).
    let mut vk_poc_hashes: Vec<(i32, String)> = Vec::new();
    let mut parser = HevcParser::new();
    for (index, au) in samples.iter().take(30).enumerate() {
        let info = parser
            .parse_access_unit(au)
            .unwrap_or_else(|e| panic!("AU {index}: {e}"));
        let decoded = session
            .decode_picture(au, &info)
            .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"))
            .expect("clip pictures are for output");
        let plane = session
            .copy_plane0_to_host(decoded.output_image)
            .unwrap_or_else(|e| panic!("plane copy AU {index}: {e}"));
        assert_eq!(
            plane.len(),
            (params.display_width * params.display_height) as usize * 2,
            "tight display luma rows, 2 bytes/sample at 10-bit"
        );
        vk_poc_hashes.push((
            info.poc,
            format!("{:x}", Sha256::digest(vk10_luma_code_bytes(&plane))),
        ));
    }
    eprintln!(
        "vk_decode_hevc Main10 gate: POCs in decode order (first 8): {:?}",
        vk_poc_hashes
            .iter()
            .take(8)
            .map(|(poc, _)| *poc)
            .collect::<Vec<_>>()
    );
    let vk_hashes = display_order_hashes(&vk_poc_hashes, HASHED);
    assert_eq!(
        vk_hashes.len(),
        HASHED,
        "first pictures hashed (decode order): {vk_poc_hashes:?}"
    );
    match ffmpeg_luma10_hashes(
        crate::media::Codec::Hevc,
        &samples,
        HASHED,
        params.display_width,
        params.display_height,
    ) {
        Some(ffmpeg_hashes) => {
            eprintln!("vk_decode_hevc Main10 gate: native hashes  {vk_hashes:?}");
            eprintln!("vk_decode_hevc Main10 gate: ffmpeg hashes  {ffmpeg_hashes:?}");
            assert_eq!(
                vk_hashes, ffmpeg_hashes,
                "10-bit luma must match FFmpeg exactly"
            );
        }
        None => {
            eprintln!(
                "vk_decode_hevc Main10 gate: no FFmpeg 10-bit luma reference available \
                 here; native hashes (stability across runs not compared): {vk_hashes:?}"
            );
        }
    }
}

/// Shared body of the 4:4:4 gates below: decode the fixture natively, assert
/// the session opened the two-plane 4:4:4 output of the fixture's depth
/// (never a 4:2:0 format), hash plane 0 of the first pictures in display
/// (POC) order, and compare against the software FFmpeg path's luma
/// (`ffmpeg_luma_hashes` at 8-bit, code-reduced `ffmpeg_luma10_hashes` at
/// 10-bit). A device without video decode reports its caps and returns.
/// NEVER RUN HERE: this host is banned from Vulkan decode execution.
fn run_hevc_444_gate(ten_bit: bool) {
    use sha2::{Digest, Sha256};
    let samples = clip444_samples(ten_bit);
    let mut parser = HevcParser::new();
    let first = parser
        .parse_access_unit(&samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    assert_eq!(params.chroma_format_idc, 3, "4:4:4 fixture");
    assert_eq!(
        params.bit_depth_luma_minus8 == 2,
        ten_bit,
        "fixture depth matches the gate"
    );
    let mut session = match Session::open(&params, 8 << 20) {
        Ok(session) => session,
        Err(error) => {
            eprintln!(
                "vk_decode_hevc {} 4:4:4 gate: UNSUPPORTED here: {error}",
                if ten_bit { "10-bit" } else { "8-bit" }
            );
            return;
        }
    };
    let expected = if ten_bit {
        vk::Format::G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16
    } else {
        vk::Format::G8_B8R8_2PLANE_444_UNORM
    };
    assert_eq!(
        session.core.output_format.as_raw(),
        expected.as_raw(),
        "a 4:4:4 session opens the two-plane 4:4:4 output of its depth, never 4:2:0"
    );
    eprintln!(
        "vk_decode_hevc 4:4:4 gate: mode={} dpb_format={} output_format={}",
        session.mode(),
        session.core.format.as_raw(),
        session.core.output_format.as_raw()
    );
    const HASHED: usize = 5;
    let mut vk_poc_hashes: Vec<(i32, String)> = Vec::new();
    let mut parser = HevcParser::new();
    for (index, au) in samples.iter().take(30).enumerate() {
        let info = parser
            .parse_access_unit(au)
            .unwrap_or_else(|e| panic!("AU {index}: {e}"));
        let decoded = session
            .decode_picture(au, &info)
            .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"))
            .expect("clip pictures are for output");
        let plane = session
            .copy_plane0_to_host(decoded.output_image)
            .unwrap_or_else(|e| panic!("plane copy AU {index}: {e}"));
        let sample_bytes = plane0_bytes_per_sample(session.core.output_format);
        assert_eq!(
            plane.len(),
            (params.display_width * params.display_height) as usize * sample_bytes,
            "tight display luma rows ({sample_bytes} bytes/sample)"
        );
        let digest = if ten_bit {
            Sha256::digest(vk10_luma_code_bytes(&plane))
        } else {
            Sha256::digest(&plane)
        };
        vk_poc_hashes.push((info.poc, format!("{digest:x}")));
    }
    let vk_hashes = display_order_hashes(&vk_poc_hashes, HASHED);
    assert_eq!(
        vk_hashes.len(),
        HASHED,
        "first pictures hashed (decode order): {vk_poc_hashes:?}"
    );
    let ffmpeg_hashes = if ten_bit {
        ffmpeg_luma10_hashes(
            crate::media::Codec::Hevc,
            &samples,
            HASHED,
            params.display_width,
            params.display_height,
        )
    } else {
        ffmpeg_luma_hashes(
            crate::media::Codec::Hevc,
            &samples,
            HASHED,
            params.display_width,
            params.display_height,
        )
    };
    match ffmpeg_hashes {
        Some(ffmpeg_hashes) => {
            eprintln!("vk_decode_hevc 4:4:4 gate: native hashes  {vk_hashes:?}");
            eprintln!("vk_decode_hevc 4:4:4 gate: ffmpeg hashes  {ffmpeg_hashes:?}");
            assert_eq!(vk_hashes, ffmpeg_hashes, "luma must match FFmpeg exactly");
        }
        None => {
            eprintln!(
                "vk_decode_hevc 4:4:4 gate: no FFmpeg luma reference available here; \
                 native hashes (stability across runs not compared): {vk_hashes:?}"
            );
        }
    }
}

/// The 8-bit 4:4:4 gate (see `run_hevc_444_gate`): the session must lease
/// `G8_B8R8_2PLANE_444_UNORM` and plane-0 hashes must match FFmpeg's
/// software `yuv444p` luma exactly. Presenter sampling of the 4:4:4 image
/// is not gate-verified here (decode-to-output readback only).
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_h265 \
            (8-bit 4:4:4); run with --ignored --nocapture on a suitable host \
            (never the banned one)"]
fn vk_decode_hevc_main444_clip_luma_matches_ffmpeg() {
    run_hevc_444_gate(false);
}

/// The 10-bit 4:4:4 gate (see `run_hevc_444_gate`): the session must lease
/// `G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16` and true 10-bit luma codes
/// must match FFmpeg's software `yuv444p10le` plane exactly.
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_h265 \
            (10-bit 4:4:4); run with --ignored --nocapture on a suitable host \
            (never the banned one)"]
fn vk_decode_hevc_main444_10bit_clip_luma10_matches_ffmpeg() {
    run_hevc_444_gate(true);
}

/// Decode-latency bench (timing only, no pixel/hash assertion): opens the
/// session exactly like the gate above, runs one untimed full-clip warmup
/// pass, then times five full-clip passes. Per timed AU it reports both
/// halves of the asynchronous submit (see the H.264 bench): `submit_us`
/// is the interval before `Session::decode_picture` to its return (no
/// in-call wait any more), and `ready_us` extends the same start to an
/// explicit bench-only `wait_timeline` — on the lease's value, or on the
/// session's last signalled value for a not-for-output `Ok(None)` AU
/// (its intervals still count). `throughput_au_s` is the timed AUs over
/// the wall clock of the five timed passes. It excludes the Phase-1
/// parse (before the interval opens), the gate's plane-0 host copy (not
/// done here) and the lease drop. A fresh parser per pass replays the
/// gate's parse sequence identically; the first AU's IDR clears the
/// session POC table. NEVER RUN HERE: this host is banned from Vulkan
/// decode execution (see the module header).
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_h265; \
            run with --ignored --nocapture on a suitable host (never the banned one)"]
fn gpu_bench_hevc_vk_decode_latency() {
    use std::time::Instant;
    let samples = clip_samples();
    let mut parser = HevcParser::new();
    let first = parser
        .parse_access_unit(&samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    let mut session = match Session::open(&params, 8 << 20) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("BENCH gpu_bench_hevc_vk_decode_latency unsupported: {error}");
            return;
        }
    };
    // Warmup: one full untimed pass (fresh parser, like each timed pass).
    {
        let mut parser = HevcParser::new();
        for (index, au) in samples.iter().enumerate() {
            let info = parser
                .parse_access_unit(au)
                .unwrap_or_else(|e| panic!("AU {index}: {e}"));
            let decoded = session
                .decode_picture(au, &info)
                .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"));
            drop(decoded);
        }
    }
    let mut submit_all = Vec::new();
    let mut submit_no_first = Vec::new();
    let mut ready_all = Vec::new();
    let timed_start = Instant::now();
    for _pass in 0..5 {
        let mut parser = HevcParser::new();
        for (index, au) in samples.iter().enumerate() {
            let info = parser
                .parse_access_unit(au)
                .unwrap_or_else(|e| panic!("AU {index}: {e}"));
            let start = Instant::now();
            let decoded = session
                .decode_picture(au, &info)
                .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"));
            // submit_us: `decode_picture` return (async acknowledgement).
            let submit_elapsed = start.elapsed();
            // ready_us: explicit bench-only wait for GPU completion.
            let ready_value = decoded
                .as_ref()
                .map_or(session.core.signalled, |picture| picture.semaphore_value);
            session
                .wait_timeline(ready_value)
                .unwrap_or_else(|e| panic!("bench ready wait AU {index}: {e}"));
            let ready_elapsed = start.elapsed();
            drop(decoded);
            submit_all.push(submit_elapsed);
            ready_all.push(ready_elapsed);
            if index > 0 {
                submit_no_first.push(submit_elapsed);
            }
        }
    }
    let timed_wall = timed_start.elapsed();
    let (median, p95, mean) = bench_stats(&submit_all);
    let (median_no_first, ..) = bench_stats(&submit_no_first);
    let (ready_median, ready_p95, ready_mean) = bench_stats(&ready_all);
    let throughput = submit_all.len() as f64 / timed_wall.as_secs_f64();
    eprintln!(
        "BENCH gpu_bench_hevc_vk_decode_latency codec=hevc api=vk au_per_pass={} \
         passes=5 au_timed={} median_ms={:.3} p95_ms={:.3} mean_ms={:.3} \
         median_no_first_ms={:.3} ready_median_ms={:.3} ready_p95_ms={:.3} \
         ready_mean_ms={:.3} throughput_au_s={throughput:.1}",
        samples.len(),
        submit_all.len(),
        median.as_secs_f64() * 1_000.0,
        p95.as_secs_f64() * 1_000.0,
        mean.as_secs_f64() * 1_000.0,
        median_no_first.as_secs_f64() * 1_000.0,
        ready_median.as_secs_f64() * 1_000.0,
        ready_p95.as_secs_f64() * 1_000.0,
        ready_mean.as_secs_f64() * 1_000.0,
    );
}

#[test]
fn session_fingerprint_verify_matches_and_catches_redefinitions_without_cloning() {
    let (_au, info) = first_picture();
    let base = session_fingerprint(&info.params);
    base.verify(&info.params)
        .expect("matching params pass verify");

    let mut vps_ptl = info.params.clone();
    let vps = vps_ptl.vps.as_mut().expect("clip carries a VPS");
    vps.profile_tier_level.general_frame_only_constraint_flag =
        !vps.profile_tier_level.general_frame_only_constraint_flag;
    let err = base.verify(&vps_ptl).unwrap_err();
    assert!(err.starts_with("VPS parameter-set"), "{err}");

    let mut pps_qp = info.params.clone();
    pps_qp.init_qp_minus26 = pps_qp.init_qp_minus26.wrapping_add(1);
    let err = base.verify(&pps_qp).unwrap_err();
    assert!(err.starts_with("PPS parameter-set"), "{err}");

    let mut pps_tiles = info.params.clone();
    pps_tiles.column_width_minus1.push(3);
    let err = base.verify(&pps_tiles).unwrap_err();
    assert!(err.starts_with("PPS parameter-set"), "{err}");

    let mut sps_size = info.params.clone();
    sps_size.coded_width += 16;
    let err = base.verify(&sps_size).unwrap_err();
    assert!(err.starts_with("SPS parameter-set"), "{err}");

    let mut sps_lt = info.params.clone();
    sps_lt.lt_ref_pic_poc_lsb_sps.push(1);
    let err = base.verify(&sps_lt).unwrap_err();
    assert!(err.starts_with("SPS parameter-set"), "{err}");
}

#[test]
fn mapped_slice_packs_hevc_annex_b_with_tail_padding() {
    let (au, info) = first_picture();
    let mut expected = Vec::new();
    let ranges = || info.slices.iter().map(|s| &s.nal_range);
    let mut expected_offsets = Vec::new();
    pack_annex_b_slices(&au, ranges(), &mut expected, &mut expected_offsets).unwrap();
    let packed_len = annex_b_slices_len(&au, ranges()).expect("annex_b_slices_len succeeds");
    assert_eq!(packed_len, expected.len());
    let padded = padded_bitstream_size(packed_len, 128, packed_len + 256)
        .unwrap()
        .unwrap();
    let mut staging = vec![0xBBu8; padded + 8];
    // SAFETY: `staging` owns writable bytes covering `padded + 8`.
    let mut mapped = unsafe { MappedSlice::new(staging.as_mut_ptr(), padded) };
    let mut offsets = Vec::new();
    pack_annex_b_slices(&au, ranges(), &mut mapped, &mut offsets).unwrap();
    mapped.zero_pad(padded);
    assert_eq!(offsets, expected_offsets);
    assert_eq!(&staging[..expected.len()], &expected[..]);
    assert!(staging[expected.len()..padded].iter().all(|&b| b == 0));
    assert!(staging[padded..].iter().all(|&b| b == 0xBB));
}
