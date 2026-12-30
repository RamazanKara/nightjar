//! Unit tests for the native H.264 Vulkan Video decoder (`native_decode/vk_decode.rs`).

use super::super::vk_common::test_helpers::{bench_stats, ffmpeg_luma_hashes};
use super::*;
use crate::latency_bench::H264_CLIP;
use crate::native_decode::{Codec, Parser};

fn first_picture() -> (Vec<u8>, PictureInfo) {
    let clip = crate::mp4::read(H264_CLIP).unwrap();
    let au = clip.samples[0].clone();
    let mut parser = Parser::new();
    let info = parser.parse_access_unit(Codec::H264, &au).unwrap();
    (au, info)
}

#[test]
fn std_level_idc_maps_the_sps_values() {
    assert_eq!(std_level_idc(10), Some(0));
    assert_eq!(std_level_idc(42), Some(12));
    assert_eq!(std_level_idc(60), Some(16));
    assert_eq!(std_level_idc(61), Some(17));
    assert_eq!(std_level_idc(62), Some(18));
    assert_eq!(std_level_idc(99), None);
    assert_eq!(std_level_idc(0), None);
}

#[test]
fn ring_tracker_confirms_only_the_signalled_prefix() {
    // Async ring accounting: submits acknowledge in order, confirmation
    // advances only over the signalled prefix (an un-signalled oldest
    // fence blocks later ones), and the slot rotation frees slot 0 for
    // the fourth submit once the first confirms — the wrap the submit
    // path bounded-waits on.
    let mut tracker = RingTracker::new();
    assert_eq!(tracker.next_slot(), 0);
    assert_eq!(tracker.confirmed(), 0);
    tracker.record_submit(1, tracker.next_slot());
    tracker.record_submit(2, tracker.next_slot());
    tracker.record_submit(3, tracker.next_slot());
    assert_eq!(tracker.outstanding_len(), DECODE_RING_DEPTH);
    assert_eq!(tracker.next_slot(), 0, "ring wrapped to slot 0");
    assert_eq!(tracker.front(), Some((1, 0)));

    // Nothing signalled yet: confirmation does not move on submits alone.
    assert_eq!(tracker.advance(&[false, true, true]), 0);
    assert_eq!(tracker.outstanding_len(), 3);
    // Oldest signalled, rest not: exactly one confirms.
    assert_eq!(tracker.advance(&[true, false, true]), 1);
    assert_eq!(tracker.front(), Some((2, 1)));
    // The wrap submit reuses the freed slot 0.
    tracker.record_submit(4, tracker.next_slot());
    assert_eq!(tracker.front(), Some((2, 1)));
    assert_eq!(tracker.next_slot(), 1);
    // All remaining signal, in order: confirmation catches up fully.
    assert_eq!(tracker.advance(&[true, true, true]), 4);
    assert_eq!(tracker.outstanding_len(), 0);
    assert!(tracker.outstanding_slots().is_empty());
    assert!(!RingTracker::drop_should_wait_timeline(0));
    assert!(RingTracker::drop_should_wait_timeline(1));
}

#[test]
fn ring_tracker_outstanding_slots_excludes_never_submitted_slots() {
    let mut tracker = RingTracker::new();
    assert!(tracker.outstanding_slots().is_empty());
    tracker.record_submit(1, tracker.next_slot());
    assert_eq!(tracker.outstanding_slots(), vec![0]);
    tracker.record_submit(2, tracker.next_slot());
    assert_eq!(tracker.outstanding_slots(), vec![0, 1]);
    tracker.advance(&[true]);
    assert_eq!(tracker.outstanding_slots(), vec![1]);
}

#[test]
fn setup_reference_info_carries_the_current_picture() {
    let info = build_setup_reference_info(0x1234, 12, -2, true);
    assert_eq!(info.FrameNum, 0x1234);
    assert_eq!(info.PicOrderCnt, [12, 10]);
    assert_eq!(
        (info.flags.top_field_flag(), info.flags.bottom_field_flag()),
        (0, 0),
        "a progressive frame picture is not a field pair"
    );
    assert_eq!(info.flags.used_for_long_term_reference(), 1);
    assert_eq!(info.flags.is_non_existing(), 0);
    let short_term = build_setup_reference_info(3, 4, 0, false);
    assert_eq!(short_term.PicOrderCnt, [4, 4]);
    assert_eq!(short_term.flags.used_for_long_term_reference(), 0);
}

#[test]
fn coded_extent_rounds_up_to_granularity_within_caps() {
    let extent = |width, height| vk::Extent2D { width, height };
    let pair = |e: &vk::Extent2D| (e.width, e.height);
    let aligned = align_coded_extent(
        &extent(1919, 1079),
        &extent(16, 16),
        &extent(64, 64),
        &extent(4096, 2160),
    )
    .unwrap();
    assert_eq!(pair(&aligned), (1920, 1088), "rounded up per dimension");
    // Granularity 0 reads as 1 (no rounding).
    assert_eq!(
        pair(
            &align_coded_extent(
                &extent(1919, 1079),
                &extent(0, 0),
                &extent(64, 64),
                &extent(4096, 2160),
            )
            .unwrap()
        ),
        (1919, 1079)
    );
    // Aligned past the driver's maximum refuses visibly.
    assert!(
        align_coded_extent(
            &extent(4088, 64),
            &extent(16, 16),
            &extent(64, 64),
            &extent(4096, 2160),
        )
        .is_ok()
    );
    assert!(
        align_coded_extent(
            &extent(4097, 64),
            &extent(16, 16),
            &extent(64, 64),
            &extent(4096, 2160),
        )
        .is_err(),
        "aligned past max_coded refuses"
    );
    assert!(
        align_coded_extent(
            &extent(32, 64),
            &extent(16, 16),
            &extent(64, 64),
            &extent(4096, 2160),
        )
        .is_err(),
        "aligned below min_coded refuses"
    );
}

#[test]
fn dpb_slot_cap_keeps_outputs_below_the_presenter_wrap_limit() {
    // The presenter wraps at most 64 images (WRAPPED_LIMIT); a session at the
    // cap creates slots + 2 outputs, which must stay strictly below it.
    assert_eq!(dpb_slot_cap(u32::MAX), MAX_DPB_SLOTS);
    assert_eq!(dpb_slot_cap(0), 1);
    assert_eq!(dpb_slot_cap(30), 30);
    let outputs = output_image_count(dpb_slot_cap(u32::MAX), u32::MAX);
    assert_eq!(outputs, 62);
    assert!(
        outputs < 64,
        "outputs {outputs} must stay below WRAPPED_LIMIT 64"
    );
}

#[test]
fn outputs_cover_the_pictures_outside_and_the_one_being_decoded() {
    assert_eq!(output_image_count(3, 0), 5);
    assert_eq!(output_image_count(3, 6), 7);
    assert_eq!(output_image_count(9, 6), 11);
}

#[test]
fn begin_reference_slots_append_the_setup_slot_inactive_unless_active() {
    use ash::vk::Handle as _;
    let resource = |view| vk::VideoPictureResourceInfoKHR::default().image_view_binding(view);
    let (view_a, view_b, view_setup) = (
        vk::ImageView::from_raw(0xA),
        vk::ImageView::from_raw(0xB),
        vk::ImageView::from_raw(0xC),
    );
    fn slot<'a>(
        index: i32,
        resource: &'a vk::VideoPictureResourceInfoKHR<'a>,
    ) -> vk::VideoReferenceSlotInfoKHR<'a> {
        vk::VideoReferenceSlotInfoKHR::default()
            .slot_index(index)
            .picture_resource(resource)
    }
    let resources = [resource(view_a), resource(view_b), resource(view_setup)];
    let active = [slot(1, &resources[0]), slot(2, &resources[1])];
    let marker = 0u8;
    let mut setup = slot(3, &resources[2]);
    setup.p_next = ptr::from_ref(&marker).cast_mut().cast();
    // Not active yet: appended last, inactive (-1), same resource.
    let appended = begin_reference_slots(&active, setup);
    assert_eq!(
        appended.iter().map(|s| s.slot_index).collect::<Vec<_>>(),
        [1, 2, -1],
        "the setup slot joins the coding scope inactive"
    );
    assert!(
        ptr::eq(appended[2].p_picture_resource, &resources[2]),
        "the appended slot keeps the setup picture's resource"
    );
    assert_eq!(resources[2].image_view_binding, view_setup);
    assert_eq!(
        appended[2].p_next, setup.p_next,
        "the inactive copy keeps the setup DPB-slot-info chain (FFmpeg \
         vulkan_h264.c:146-152,492 — never nulled)"
    );
    assert!(!appended[2].p_next.is_null(), "inactive p_next stays valid");
    // Already active: no duplicate, active list unchanged.
    let already = [slot(1, &resources[0]), setup];
    let unchanged = begin_reference_slots(&already, setup);
    assert_eq!(
        unchanged.iter().map(|s| s.slot_index).collect::<Vec<_>>(),
        [1, 3],
        "an active setup slot is not duplicated"
    );
    // Empty active list: the setup slot alone, inactive.
    let alone = begin_reference_slots(&[], setup);
    assert_eq!(alone.len(), 1);
    assert_eq!(alone[0].slot_index, -1);
}

#[test]
fn layered_dpb_follows_ffmpeg_distinct_without_separate_references() {
    let distinct = vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_DISTINCT;
    let coincide = vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_COINCIDE;
    let separate = vk::VideoCapabilityFlagsKHR::SEPARATE_REFERENCE_IMAGES;
    let none = vk::VideoCapabilityFlagsKHR::empty();
    // FFmpeg vulkan_decode.c:1047-1048: layered iff dedicated (DISTINCT)
    // and SEPARATE_REFERENCE_IMAGES is absent.
    assert!(
        layered_dpb_required(none, distinct),
        "distinct, no separate -> layered"
    );
    assert!(
        !layered_dpb_required(separate, distinct),
        "distinct with separate reference images -> per-slot images"
    );
    assert!(
        !layered_dpb_required(none, coincide),
        "coincide-only never layers (FFmpeg forces layered_dpb = 0)"
    );
    assert!(
        layered_dpb_required(none, distinct | coincide),
        "distinct advertised alongside coincide still layers without separate"
    );
    assert!(
        !layered_dpb_required(separate, distinct | coincide),
        "separate advertised -> never layered"
    );
    assert!(
        !layered_dpb_required(none, vk::VideoDecodeCapabilityFlagsKHR::empty()),
        "no mode advertised -> not layered"
    );
}

#[test]
fn level_above_the_caps_maximum_refuses() {
    // Level 4.2 (idc 42, std 12) vs caps max 4.1 (std 11): refuses.
    assert!(h264_level_exceeds_caps(42, 11));
    assert!(!h264_level_exceeds_caps(42, 12), "equal level opens");
    assert!(!h264_level_exceeds_caps(40, 12));
    assert!(h264_level_exceeds_caps(62, 18 - 1));
    assert!(!h264_level_exceeds_caps(62, 18));
    // Unmapped levels are BadParams in build(), not a caps refusal here.
    assert!(!h264_level_exceeds_caps(99, 0));
}

#[test]
fn poc_cycle_requires_matching_offsets() {
    assert!(poc_offsets_valid(0, 0));
    assert!(poc_offsets_valid(0, 3), "cycle 0 carries no requirement");
    assert!(poc_offsets_valid(2, 2));
    assert!(!poc_offsets_valid(2, 1), "short offsets refuse");
    assert!(!poc_offsets_valid(2, 0), "null-from-empty refuses");
    assert!(!poc_offsets_valid(1, 2), "long offsets refuse");
}

#[test]
fn poc_mismatch_refuses_std_params_build() {
    let (_au, info) = first_picture();
    let mut params = info.params.clone();
    let h264 = params.h264.as_mut().unwrap();
    h264.num_ref_frames_in_pic_order_cnt_cycle = 2;
    h264.offset_for_ref_frame.clear();
    assert!(
        matches!(
            OwnedStdParams::build(&params),
            Err(VkDecodeError::BadParams(_))
        ),
        "nonzero cycle with no offsets refuses instead of a null pointer"
    );
    // Matching offsets build again.
    let h264 = params.h264.as_mut().unwrap();
    h264.offset_for_ref_frame = vec![0, 0];
    assert!(OwnedStdParams::build(&params).is_ok());
}

#[test]
fn decode_family_pick_skips_zero_queue_count() {
    let decode = vk::QueueFlags::VIDEO_DECODE_KHR;
    let op = vk::VideoCodecOperationFlagsKHR::DECODE_H264;
    let families = vec![
        (decode, op, 0),
        (decode, op, 2),
        (vk::QueueFlags::GRAPHICS, op, 1),
    ];
    assert_eq!(
        pick_decode_family(&families, op),
        Some(1),
        "the queueCount-0 decode family is refused, the next usable one wins"
    );
    let only_zero = vec![(decode, op, 0)];
    assert_eq!(pick_decode_family(&only_zero, op), None);
    assert_eq!(
        pick_decode_family(&families, vk::VideoCodecOperationFlagsKHR::DECODE_H265),
        None,
        "a family without the operation never wins"
    );
}

#[test]
fn format_feature_gates_and_storage_follow_the_features() {
    let dpb = vk::FormatFeatureFlags::VIDEO_DECODE_DPB_KHR;
    let dst = vk::FormatFeatureFlags::VIDEO_DECODE_OUTPUT_KHR;
    assert!(
        dpb_format_features_ok(dpb),
        "DPB-only features suffice for distinct DPB images"
    );
    assert!(!dpb_format_features_ok(dst), "OUTPUT-only features refuse");
    assert!(dpb_format_features_ok(dpb | dst));
    assert!(output_format_features_ok(dst));
    assert!(!output_format_features_ok(dpb));
    let base = vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR | vk::ImageUsageFlags::SAMPLED;
    assert!(
        output_usage_with_storage(base, vk::FormatFeatureFlags::STORAGE_IMAGE)
            == base | vk::ImageUsageFlags::STORAGE,
        "STORAGE joins the output usage when the features allow it"
    );
    assert!(
        output_usage_with_storage(base, dst) == base,
        "no STORAGE feature, no STORAGE usage"
    );
}

#[test]
fn format_probe_queries_split_dpb_dst_and_coincide_usages() {
    let dpb = vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR;
    let dst = vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR;
    assert!(
        dpb_format_query_usage() == dpb,
        "the DPB role is probed with VIDEO_DECODE_DPB alone (FFmpeg's \
         dedicated-DPB query), never with a combined DPB|DST mask that \
         AMD refuses with ERROR_IMAGE_USAGE_NOT_SUPPORTED_KHR"
    );
    assert!(
        !dpb_format_query_usage().contains(dst),
        "no DST bit rides on the DPB usage query"
    );
    assert!(
        output_format_query_usage()
            == dst | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::SAMPLED,
        "the output role is queried separately for VIDEO_DECODE_DST"
    );
    assert!(
        !output_format_query_usage().contains(dpb),
        "no DPB bit rides on the output usage query"
    );
    assert!(
        !output_format_query_usage().contains(vk::ImageUsageFlags::STORAGE),
        "STORAGE is gated on the format-features query, never probed here"
    );
    assert!(
        coincide_format_query_usage() == dpb_format_query_usage() | output_format_query_usage(),
        "only the coincident role combines DPB and DST usages (FFmpeg's \
         non-dedicated query)"
    );
    assert!(
        format_query_usage_not_supported(&VkDecodeError::Vulkan(
            vk::Result::ERROR_IMAGE_USAGE_NOT_SUPPORTED_KHR
        )),
        "a usage-refused query degrades to no format for that role"
    );
    assert!(
        !format_query_usage_not_supported(&VkDecodeError::Vulkan(
            vk::Result::ERROR_OUT_OF_HOST_MEMORY
        )),
        "every other Vulkan error still surfaces verbatim"
    );
    assert!(
        !format_query_usage_not_supported(&VkDecodeError::Unsupported("nope".into())),
        "typed unsupported outcomes are not query refusals"
    );
}

#[test]
fn bitstream_capacity_aligns_up_to_the_size_alignment() {
    assert_eq!(align_up_usize(100, 64), Some(128));
    assert_eq!(align_up_usize(128, 64), Some(128));
    assert_eq!(align_up_usize(0, 4096), Some(0));
    assert_eq!(align_up_usize(100, 0), Some(100), "alignment 0 reads as 1");
    assert_eq!(align_up_usize(usize::MAX, 64), None, "overflow refuses");
}

#[test]
fn a_profiles_depths_pick_the_two_plane_format_of_that_depth() {
    let profile = |luma, chroma, subsampling| {
        vk::VideoProfileInfoKHR::default()
            .chroma_subsampling(subsampling)
            .luma_bit_depth(luma)
            .chroma_bit_depth(chroma)
    };
    let (d8, d10) = (
        vk::VideoComponentBitDepthFlagsKHR::TYPE_8,
        vk::VideoComponentBitDepthFlagsKHR::TYPE_10,
    );
    let c420 = vk::VideoChromaSubsamplingFlagsKHR::TYPE_420;
    let c444 = vk::VideoChromaSubsamplingFlagsKHR::TYPE_444;
    assert!(
        preferred_format_for_profile(&profile(d8, d8, c420)) == Some(PREFERRED_FORMAT),
        "8-bit 4:2:0 profile -> 8-bit two-plane 4:2:0"
    );
    assert!(
        preferred_format_for_profile(&profile(d10, d10, c420)) == Some(PREFERRED_FORMAT_10BIT),
        "10-bit 4:2:0 profile -> 10-bit two-plane 4:2:0"
    );
    // 4:4:4 profiles pick the 4:4:4 two-plane pair, never a 4:2:0 substitute.
    assert!(
        preferred_format_for_profile(&profile(d8, d8, c444)) == Some(PREFERRED_FORMAT_444),
        "8-bit 4:4:4 profile -> 8-bit two-plane 4:4:4"
    );
    assert!(
        preferred_format_for_profile(&profile(d10, d10, c444)) == Some(PREFERRED_FORMAT_444_10BIT),
        "10-bit 4:4:4 profile -> 10-bit two-plane 4:4:4"
    );
    // 4:2:2 (and absent chroma) has no presenter-visible format here.
    let c422 = vk::VideoChromaSubsamplingFlagsKHR::TYPE_422;
    let empty_chroma = vk::VideoChromaSubsamplingFlagsKHR::empty();
    for subsampling in [c422, empty_chroma] {
        for depth in [d8, d10] {
            assert!(
                preferred_format_for_profile(&profile(depth, depth, subsampling)).is_none(),
                "chroma 0x{:x} picks no format",
                subsampling.as_raw()
            );
        }
    }
    assert!(ten_bit_two_plane_format(PREFERRED_FORMAT_10BIT));
    assert!(ten_bit_two_plane_format(PREFERRED_FORMAT_444_10BIT));
    assert!(!ten_bit_two_plane_format(PREFERRED_FORMAT));
    assert!(!ten_bit_two_plane_format(PREFERRED_FORMAT_444));
    assert_eq!(plane0_bytes_per_sample(PREFERRED_FORMAT), 1);
    assert_eq!(plane0_bytes_per_sample(PREFERRED_FORMAT_10BIT), 2);
    assert_eq!(plane0_bytes_per_sample(PREFERRED_FORMAT_444), 1);
    assert_eq!(plane0_bytes_per_sample(PREFERRED_FORMAT_444_10BIT), 2);
    assert!(plane_staging_format(PREFERRED_FORMAT, 0) == vk::Format::R8_UNORM);
    assert!(plane_staging_format(PREFERRED_FORMAT_10BIT, 0) == vk::Format::R16_UNORM);
    assert!(plane_staging_format(PREFERRED_FORMAT_444, 0) == vk::Format::R8_UNORM);
    assert!(plane_staging_format(PREFERRED_FORMAT_444_10BIT, 0) == vk::Format::R16_UNORM);
    assert!(plane_staging_format(PREFERRED_FORMAT, 1) == vk::Format::R8G8_UNORM);
    assert!(plane_staging_format(PREFERRED_FORMAT_10BIT, 1) == vk::Format::R16G16_UNORM);
    // Mixed or absent depths have no presenter-visible format.
    let empty = vk::VideoComponentBitDepthFlagsKHR::empty();
    for (luma, chroma) in [(d8, d10), (d10, d8), (empty, empty), (d10, empty)] {
        assert!(
            preferred_format_for_profile(&profile(luma, chroma, c420)).is_none(),
            "mixed or absent depths pick no format"
        );
    }
}

#[test]
fn the_output_pick_requires_the_preferred_format_with_the_usage() {
    let props = |format, usage| vk::VideoFormatPropertiesKHR {
        format,
        image_usage_flags: usage,
        // The probe pick also requires the 2D optimal-tiling picture shape.
        image_type: vk::ImageType::TYPE_2D,
        image_tiling: vk::ImageTiling::OPTIMAL,
        ..Default::default()
    };
    let sampled = vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR
        | vk::ImageUsageFlags::TRANSFER_SRC
        | vk::ImageUsageFlags::SAMPLED;
    let dst_only = sampled & !vk::ImageUsageFlags::SAMPLED;
    let formats = vec![
        props(PREFERRED_FORMAT, sampled),
        props(PREFERRED_FORMAT_10BIT, dst_only),
        props(PREFERRED_FORMAT_10BIT, sampled),
    ];
    assert!(
        pick_preferred_format(&formats, sampled, PREFERRED_FORMAT_10BIT).map(|p| p.format)
            == Some(PREFERRED_FORMAT_10BIT),
        "the 10-bit format carrying the sampled usage, not the dst-only one"
    );
    assert!(
        pick_preferred_format(&formats, sampled, PREFERRED_FORMAT).map(|p| p.format)
            == Some(PREFERRED_FORMAT)
    );
    // A caps list without the preferred format (usage-carrying or not) refuses.
    let lacking = vec![props(PREFERRED_FORMAT, sampled)];
    assert!(
        pick_preferred_format(&lacking, sampled, PREFERRED_FORMAT_10BIT).is_none(),
        "no 10-bit two-plane format offered -> unsupported, never a substitute"
    );
    assert!(
        pick_preferred_format(&formats[..2], sampled, PREFERRED_FORMAT_10BIT).is_none(),
        "preferred format without the required usage does not count"
    );
}

#[test]
fn open_params_accept_equal_8_and_10_bit_depths_only() {
    let (_au, info) = first_picture();
    let at_depth = |luma: u8, chroma: u8| {
        let mut params = info.params.clone();
        params.bit_depth_luma = luma;
        params.bit_depth_chroma = chroma;
        open_params(&params)
    };
    assert!(at_depth(8, 8).is_ok(), "8-bit opens");
    assert!(at_depth(10, 10).is_ok(), "10-bit opens at the same depths");
    for (luma, chroma) in [(10, 8), (8, 10), (12, 12), (0, 0)] {
        assert!(
            matches!(at_depth(luma, chroma), Err(VkDecodeError::BadParams(_))),
            "{luma}/{chroma}-bit refuses"
        );
    }
    let mut not420 = info.params.clone();
    not420.chroma_format_idc = 3;
    not420.bit_depth_luma = 10;
    not420.bit_depth_chroma = 10;
    assert!(
        matches!(open_params(&not420), Err(VkDecodeError::BadParams(_))),
        "10-bit non-4:2:0 refuses"
    );
}

#[test]
fn full_baseline_is_left_to_ffmpeg_and_its_constrained_subset_is_not() {
    let (_au, info) = first_picture();
    let baseline = |constrained: bool| {
        let mut params = info.params.clone();
        params.profile_idc = 66;
        params.h264.as_mut().unwrap().constraint_set1_flag = constrained;
        open_params(&params).is_ok()
    };
    assert!(baseline(true) && !baseline(false));
}

#[test]
fn session_open_guard_disarm_transfers_without_teardown() {
    use ash::vk::Handle as _;
    // Inert handles: every entry point is the loader's panic stub, so any
    // Vulkan call from the guard's drop fails this test loudly.
    let device = unsafe { ash::Device::load_with(|_| ptr::null(), vk::Device::from_raw(0x1)) };
    let instance =
        unsafe { ash::Instance::load_with(|_| ptr::null(), vk::Instance::from_raw(0x1)) };
    let video_queue = ash::khr::video_queue::DeviceFn::load(|_| ptr::null());
    let mut guard = SessionOpenGuard::new(
        &device,
        &video_queue,
        &instance,
        None,
        false,
        vk::VideoSessionKHR::null(),
        vk::VideoSessionParametersKHR::null(),
        Vec::new(),
    );
    guard.record_semaphore(vk::Semaphore::from_raw(0x1234));
    let parts = guard.disarm();
    assert_eq!(
        parts.semaphore,
        vk::Semaphore::from_raw(0x1234),
        "disarm hands the recorded handle to the caller"
    );
    // Disarmed: dropping the guard must not call into the (stub) device —
    // the Session under construction owns teardown from here.
    drop(guard);
}

#[test]
fn only_an_owned_session_destroys_its_instance_and_device() {
    assert!(DeviceOwnership::Owned.destroys_instance_device());
    assert!(
        !DeviceOwnership::Shared.destroys_instance_device(),
        "a shared session must leave the lender's instance and device alive"
    );
}

/// An inert device guard for host tests: null entry points and shared ownership,
/// so dropping it (and the null-handle slots/semaphores built on it) never calls
/// into a driver. The handle still stamps leases like a real device's would.
fn inert_device_guard(raw: u64) -> Arc<DeviceGuard> {
    use ash::vk::Handle;
    Arc::new(DeviceGuard {
        entry: None,
        instance: None,
        // SAFETY: the loader returns null for every entry point; nothing on this
        // guard is ever called (destroys is false and its handles are null).
        device: unsafe { ash::Device::load_with(|_| ptr::null(), vk::Device::from_raw(raw)) },
        ownership: DeviceOwnership::Shared,
        validation: None,
    })
}

/// A null-handle output slot on `guard`'s (inert) device, for pool/lease tests.
fn dummy_output_slot(guard: &Arc<DeviceGuard>) -> Arc<PictureSlot> {
    Arc::new(PictureSlot {
        image: vk::Image::null(),
        extent: vk::Extent2D::default(),
        memory: vk::DeviceMemory::null(),
        view: vk::ImageView::null(),
        semaphore_guard: Some(Arc::new(SemaphoreGuard {
            semaphore: vk::Semaphore::null(),
            device_guard: Arc::clone(guard),
        })),
        device_guard: Arc::clone(guard),
        sharing_mode: vk::SharingMode::EXCLUSIVE,
        shared_families: Arc::from([]),
    })
}

#[test]
fn a_lease_stamps_its_device_and_returns_its_slot_on_drop() {
    use ash::vk::Handle;
    let guard = inert_device_guard(0x1234);
    let slot = dummy_output_slot(&guard);
    let pool = Arc::new(FreeList::new(vec![Arc::clone(&slot)]));
    let taken = pool.take().expect("one free slot");
    assert!(pool.is_empty(), "the taken slot left the pool");
    let lease = OutputLease::new(taken, 7, 2, PREFERRED_FORMAT, 3, Arc::clone(&pool));
    assert_eq!(lease.device(), vk::Device::from_raw(0x1234));
    assert_eq!(lease.semaphore(), vk::Semaphore::null());
    assert_eq!(lease.image(), vk::Image::null());
    assert_eq!(lease.semaphore_value(), 7);
    assert_eq!(lease.generation(), 3);
    drop(lease);
    assert_eq!(
        pool.len(),
        1,
        "dropping the lease returns its slot to the pool"
    );
    let back = pool.take().expect("the returned slot");
    assert!(Arc::ptr_eq(&back, &slot), "the same slot came back");
}

#[test]
fn output_sharing_families_uses_concurrent_only_for_distinct_families() {
    // Single-family device: EXCLUSIVE with no family list (VUID 00942).
    let (mode, fams) = output_sharing_families(0, 0, [0]);
    assert_eq!(mode.as_raw(), vk::SharingMode::EXCLUSIVE.as_raw());
    assert!(fams.is_empty());

    // Typical discrete GPU (decode = 3, copy/graphics = 0): CONCURRENT over [3, 0].
    let (mode, fams) = output_sharing_families(3, 0, [0]);
    assert_eq!(mode.as_raw(), vk::SharingMode::CONCURRENT.as_raw());
    assert_eq!(fams, vec![3, 0]);

    // Transfer-first GPU (decode = 2, copy = 0, graphics = [1, 1, 2]): unique list [2, 0, 1].
    let (mode, fams) = output_sharing_families(2, 0, [1, 1, 2, 0]);
    assert_eq!(mode.as_raw(), vk::SharingMode::CONCURRENT.as_raw());
    assert_eq!(fams, vec![2, 0, 1]);
}

#[test]
fn lease_reports_sharing_mode_and_shared_queue_families() {
    let guard = inert_device_guard(0x5678);
    let concurrent_slot = Arc::new(PictureSlot {
        image: vk::Image::null(),
        extent: vk::Extent2D::default(),
        memory: vk::DeviceMemory::null(),
        view: vk::ImageView::null(),
        semaphore_guard: Some(Arc::new(SemaphoreGuard {
            semaphore: vk::Semaphore::null(),
            device_guard: Arc::clone(&guard),
        })),
        device_guard: Arc::clone(&guard),
        sharing_mode: vk::SharingMode::CONCURRENT,
        shared_families: Arc::from([3u32, 0u32]),
    });
    let pool = Arc::new(FreeList::new(Vec::new()));
    let lease = OutputLease::new(
        concurrent_slot,
        1,
        3,
        PREFERRED_FORMAT,
        1,
        Arc::clone(&pool),
    );
    assert_eq!(
        lease.sharing_mode().as_raw(),
        vk::SharingMode::CONCURRENT.as_raw()
    );
    assert!(lease.shared_with(3));
    assert!(lease.shared_with(0));
    assert!(!lease.shared_with(1));

    let exclusive_slot = dummy_output_slot(&guard);
    let exclusive_lease = OutputLease::new(exclusive_slot, 1, 3, PREFERRED_FORMAT, 1, pool);
    assert_eq!(
        exclusive_lease.sharing_mode().as_raw(),
        vk::SharingMode::EXCLUSIVE.as_raw()
    );
    assert!(exclusive_lease.shared_with(3));
    assert!(!exclusive_lease.shared_with(0));
}

#[test]
fn readback_barriers_keep_ignored_families_and_valid_queue_stages() {
    use ash::vk::Handle as _;
    let image = vk::Image::from_raw(0x99);
    let range = color_range();

    // Cross-family (CONCURRENT output image): never put VIDEO_DECODE_KHR on copy_queue.
    let pre_cross = readback_pre_copy_barrier(image, range, false);
    assert_eq!(
        pre_cross.subresource_range.aspect_mask.as_raw(),
        vk::ImageAspectFlags::COLOR.as_raw()
    );
    assert_eq!(pre_cross.src_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(pre_cross.dst_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(
        pre_cross.src_stage_mask.as_raw(),
        vk::PipelineStageFlags2::ALL_COMMANDS.as_raw()
    );
    assert_eq!(
        pre_cross.src_access_mask.as_raw(),
        vk::AccessFlags2::NONE.as_raw()
    );
    assert!(
        !pre_cross
            .src_stage_mask
            .contains(vk::PipelineStageFlags2::VIDEO_DECODE_KHR)
    );
    assert!(
        !pre_cross
            .src_access_mask
            .contains(vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR)
    );
    assert_eq!(
        pre_cross.dst_stage_mask.as_raw(),
        vk::PipelineStageFlags2::COPY.as_raw()
    );
    assert_eq!(
        pre_cross.dst_access_mask.as_raw(),
        vk::AccessFlags2::TRANSFER_READ.as_raw()
    );
    assert_eq!(
        pre_cross.old_layout.as_raw(),
        vk::ImageLayout::VIDEO_DECODE_DST_KHR.as_raw()
    );
    assert_eq!(
        pre_cross.new_layout.as_raw(),
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL.as_raw()
    );

    let post_cross = readback_post_copy_barrier(image, range, false);
    assert_eq!(
        post_cross.subresource_range.aspect_mask.as_raw(),
        vk::ImageAspectFlags::COLOR.as_raw()
    );
    assert_eq!(post_cross.src_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(post_cross.dst_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(
        post_cross.src_stage_mask.as_raw(),
        vk::PipelineStageFlags2::COPY.as_raw()
    );
    assert_eq!(
        post_cross.src_access_mask.as_raw(),
        vk::AccessFlags2::TRANSFER_READ.as_raw()
    );
    assert_eq!(
        post_cross.dst_stage_mask.as_raw(),
        vk::PipelineStageFlags2::NONE.as_raw()
    );
    assert_eq!(
        post_cross.dst_access_mask.as_raw(),
        vk::AccessFlags2::NONE.as_raw()
    );
    assert_eq!(
        post_cross.old_layout.as_raw(),
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL.as_raw()
    );
    assert_eq!(
        post_cross.new_layout.as_raw(),
        vk::ImageLayout::VIDEO_DECODE_DST_KHR.as_raw()
    );

    // Same-family (EXCLUSIVE output image): decode stage valid on the shared queue.
    let pre_same = readback_pre_copy_barrier(image, range, true);
    assert_eq!(pre_same.src_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(pre_same.dst_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(
        pre_same.src_stage_mask.as_raw(),
        vk::PipelineStageFlags2::VIDEO_DECODE_KHR.as_raw()
    );
    assert_eq!(
        pre_same.src_access_mask.as_raw(),
        vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR.as_raw()
    );
    let post_same = readback_post_copy_barrier(image, range, true);
    assert_eq!(post_same.src_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(post_same.dst_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(
        post_same.dst_stage_mask.as_raw(),
        vk::PipelineStageFlags2::VIDEO_DECODE_KHR.as_raw()
    );
    assert_eq!(
        post_same.dst_access_mask.as_raw(),
        vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR.as_raw()
    );
}

#[test]
fn std_params_mirror_the_clip_sps_pps() {
    let (_au, info) = first_picture();
    let params = &info.params;
    let owned = OwnedStdParams::build(params).unwrap();
    eprintln!(
        "vk_decode clip params: profile={} level={} coded={}x{} max_ref={} \
         seq_scaling={} pic_scaling={} vui={:?}",
        params.profile_idc,
        params.level_idc,
        params.coded_width,
        params.coded_height,
        params.max_num_ref_frames,
        params
            .h264
            .as_ref()
            .unwrap()
            .seq_scaling_matrix_present_flag,
        params
            .h264
            .as_ref()
            .unwrap()
            .pic_scaling_matrix_present_flag,
        params.h264.as_ref().unwrap().vui.is_some(),
    );
    assert_eq!(owned.sps.profile_idc, 100, "High profile");
    assert_eq!(
        owned.sps.level_idc,
        std_level_idc(params.level_idc).unwrap()
    );
    assert_eq!(owned.sps.pic_width_in_mbs_minus1, 119);
    assert_eq!(
        owned.sps.max_num_ref_frames as u32,
        params.max_num_ref_frames
    );
    assert_eq!(
        owned.pps.pic_parameter_set_id,
        params.h264.as_ref().unwrap().pps_id
    );
    // The clip's scaling story decides the pointer contract: lists handed over only
    // when the bitstream carries them, null pointers (driver defaults) otherwise.
    let h264 = params.h264.as_ref().unwrap();
    assert_eq!(
        owned.sps.pScalingLists.is_null(),
        !h264.seq_scaling_matrix_present_flag
    );
    assert_eq!(
        owned.pps.pScalingLists.is_null(),
        !h264.pic_scaling_matrix_present_flag,
        "the PPS lists gate on the pic flag only"
    );
    if let Some(lists) = owned.pps_lists.as_ref() {
        assert_eq!(lists.scaling_list_present_mask, 0x0FFF);
    }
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
        // The first slice's NAL header follows its start code (IDR: 0x65).
        let header = packed[at + 4];
        assert_eq!(header & 0x1F, 5, "IDR slice NAL type 5");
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

/// The Phase 2 gate: decode the clip's first 30 access units natively and compare the
/// luma hash of the first complete pictures against the software FFmpeg path
/// (`media::VideoDecoder` with no hardware, whose `FrameInfo` exposes plane 0 rows).
/// A device without video decode reports its caps and returns — that is a probe result,
/// not a pass: run it where the caps promise decode and require the hashes to match.
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_h264; run with --ignored --nocapture"]
fn vk_decode_h264_clip_luma_matches_ffmpeg() {
    use sha2::{Digest, Sha256};
    let clip = crate::mp4::read(H264_CLIP).expect("bundled H.264 clip");
    let mut parser = Parser::new();
    let first = parser
        .parse_access_unit(Codec::H264, &clip.samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    eprintln!(
        "vk_decode gate: profile={} level={} coded={}x{} display={}x{} max_ref={}",
        params.profile_idc,
        params.level_idc,
        params.coded_width,
        params.coded_height,
        params.display_width,
        params.display_height,
        params.max_num_ref_frames
    );
    let mut session = match Session::open(&params, 8 << 20) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("vk_decode gate: UNSUPPORTED here: {error}");
            return;
        }
    };
    eprintln!(
        "vk_decode gate: mode={} dpb_format={} output_format={}",
        session.mode(),
        session.core.format.as_raw(),
        session.core.output_format.as_raw()
    );
    const HASHED: usize = 5;
    let mut vk_hashes: Vec<String> = Vec::new();
    let mut parser = Parser::new();
    for (index, au) in clip.samples.iter().take(30).enumerate() {
        let info = parser
            .parse_access_unit(Codec::H264, au)
            .unwrap_or_else(|e| panic!("AU {index}: {e}"));
        // Flushed progress trail: if the host dies inside the submit below,
        // a redirected log still names the AU that was in flight.
        eprintln!("vk_decode gate AU {index}: submitting");
        {
            use std::io::Write as _;
            let _ = std::io::stderr().flush();
        }
        let decoded = session
            .decode_picture(au, &info)
            .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"));
        if vk_hashes.len() < HASHED {
            let plane = session
                .copy_plane0_to_host(decoded.output_image)
                .unwrap_or_else(|e| panic!("plane copy AU {index}: {e}"));
            assert_eq!(
                plane.len(),
                (params.display_width * params.display_height) as usize
                    * plane0_bytes_per_sample(session.core.output_format),
                "tight display luma rows (2 bytes/sample at 10-bit)"
            );
            vk_hashes.push(format!("{:x}", Sha256::digest(&plane)));
        }
    }
    assert_eq!(
        vk_hashes.len(),
        HASHED,
        "first pictures hashed: {vk_hashes:?}"
    );
    match ffmpeg_luma_hashes(
        crate::media::Codec::H264,
        &clip.samples,
        HASHED,
        params.display_width,
        params.display_height,
    ) {
        Some(ffmpeg_hashes) => {
            eprintln!("vk_decode gate: native hashes  {vk_hashes:?}");
            eprintln!("vk_decode gate: ffmpeg hashes  {ffmpeg_hashes:?}");
            assert_eq!(vk_hashes, ffmpeg_hashes, "luma must match FFmpeg exactly");
        }
        None => {
            eprintln!(
                "vk_decode gate: no FFmpeg luma reference available here; \
                 native hashes (stability across runs not compared): {vk_hashes:?}"
            );
        }
    }
}

/// Decode-latency bench (timing only, no pixel/hash assertion): opens the
/// session exactly like the gate above, runs one untimed full-clip warmup
/// pass, then times five full-clip passes. Per timed AU it reports both
/// halves of the now-asynchronous submit: `submit_us` is the interval
/// `Instant` immediately before `Session::decode_picture` to immediately
/// after it returns (parameter check, slice packing/staging copy, command
/// recording, the video-decode submit — no fence wait, unlike before the
/// async ring), and `ready_us` extends that same start to an explicit
/// bench-only `wait_timeline` on the lease's value, i.e. submit start to
/// GPU completion under pipeline load (the one place a bench may wait).
/// `throughput_au_s` is the timed AUs over the wall clock of the five
/// timed passes (parses included). Both intervals exclude the lease drop
/// (taken before it, which only then recycles the output slot as in the
/// gate). A fresh parser per pass replays the gate's parse sequence
/// identically; the first AU's IDR clears the session DPB. NEVER RUN HERE:
/// this host is banned from Vulkan decode execution (see the module header).
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_h264; \
            run with --ignored --nocapture on a suitable host (never the banned one)"]
fn gpu_bench_h264_vk_decode_latency() {
    use std::time::Instant;
    let clip = crate::mp4::read(H264_CLIP).expect("bundled H.264 clip");
    let mut parser = Parser::new();
    let first = parser
        .parse_access_unit(Codec::H264, &clip.samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    let mut session = match Session::open(&params, 8 << 20) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("BENCH gpu_bench_h264_vk_decode_latency unsupported: {error}");
            return;
        }
    };
    // Warmup: one full untimed pass (fresh parser, like each timed pass).
    {
        let mut parser = Parser::new();
        for (index, au) in clip.samples.iter().enumerate() {
            let info = parser
                .parse_access_unit(Codec::H264, au)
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
        let mut parser = Parser::new();
        for (index, au) in clip.samples.iter().enumerate() {
            let info = parser
                .parse_access_unit(Codec::H264, au)
                .unwrap_or_else(|e| panic!("AU {index}: {e}"));
            let start = Instant::now();
            let decoded = session
                .decode_picture(au, &info)
                .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"));
            // submit_us: `decode_picture` return (async acknowledgement).
            let submit_elapsed = start.elapsed();
            // ready_us: explicit bench-only wait for GPU completion.
            session
                .wait_timeline(decoded.semaphore_value)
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
        "BENCH gpu_bench_h264_vk_decode_latency codec=h264 api=vk au_per_pass={} \
         passes=5 au_timed={} median_ms={:.3} p95_ms={:.3} mean_ms={:.3} \
         median_no_first_ms={:.3} ready_median_ms={:.3} ready_p95_ms={:.3} \
         ready_mean_ms={:.3} throughput_au_s={throughput:.1}",
        clip.samples.len(),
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
fn free_list_takes_returns_and_exhausts() {
    let list = FreeList::new(vec![1, 2, 3]);
    assert_eq!(list.len(), 3);
    assert_eq!(list.take(), Some(3), "LIFO pop");
    assert_eq!(list.take(), Some(2));
    list.give_back(9);
    assert_eq!(list.take(), Some(9), "a returned slot is taken again first");
    assert_eq!(list.take(), Some(1));
    assert_eq!(list.take(), None, "exhausted: the PipelineFull outcome");
    assert!(list.is_empty());
    list.give_back(4);
    assert_eq!(list.len(), 1);
    list.clear();
    assert!(list.is_empty(), "clear drops every free slot");
}

/// A synthetic reference picture cloned from the clip's shape for the DPB
/// eviction tests (identity and marking overridden; params are the clip's).
fn dpb_picture(frame_num: u32, poc: i32) -> PictureInfo {
    use crate::native_decode::types::RefMarking;
    let (_au, mut info) = first_picture();
    info.frame_num = frame_num;
    info.poc = poc;
    info.poc_lsb = poc as u32;
    info.poc_msb = 0;
    info.delta_poc_bottom = 0;
    info.is_idr = false;
    info.is_reference = true;
    info.nal_ref_idc = 1;
    info.ref_marking = RefMarking {
        adaptive: false,
        no_output_of_prior_pics_flag: false,
        long_term_reference_flag: false,
        ops: Vec::new(),
    };
    info
}

#[test]
fn guarded_apply_picture_uses_spec_lists_and_protects_listed_refs() {
    // Full pool (3 slots); the current P picture's spec list names only
    // frame 2 (active count 1). The DPB's protected allocation evicts the
    // lowest-POC unlisted picture (frame 0) and keeps the listed frame 2.
    let mut dpb = Dpb::new(3, 16);
    for frame_num in 0..3 {
        dpb.apply_picture(&dpb_picture(frame_num, frame_num as i32 * 2))
            .unwrap();
    }
    let mut current = dpb_picture(3, 6);
    current.slice_type = SliceKind::P;
    current.num_ref_idx_l0_active = 1;
    let lists = dpb.default_ref_lists_for(&current);
    assert_eq!(lists.l0.len(), 1);
    assert_eq!(lists.l0[0].frame_num, 2, "spec list names only frame 2");
    let slot = apply_picture_guarded(&mut dpb, &current).unwrap();
    assert_eq!(dpb.slot_of(3), Some(slot));
    assert_eq!(dpb.slot_of(0), None, "lowest-POC unlisted made room");
    assert!(dpb.slot_of(2).is_some(), "the listed reference survived");
}

#[test]
fn guarded_apply_picture_prefers_the_transient_victim() {
    // Full pool: a high-POC transient plus two short-term references. The
    // DPB's allocation evicts the transient first regardless of POC.
    let mut dpb = Dpb::new(3, 16);
    let mut transient = dpb_picture(0, 100);
    transient.is_reference = false;
    transient.nal_ref_idc = 0;
    dpb.apply_picture(&transient).unwrap();
    dpb.apply_picture(&dpb_picture(1, 0)).unwrap();
    dpb.apply_picture(&dpb_picture(2, 2)).unwrap();
    let mut current = dpb_picture(3, 6);
    current.slice_type = SliceKind::P;
    current.num_ref_idx_l0_active = 1;
    let slot = apply_picture_guarded(&mut dpb, &current).unwrap();
    assert_eq!(dpb.slot_of(3), Some(slot));
    assert_eq!(dpb.slot_of(0), None, "the transient made room");
    assert!(dpb.slot_of(1).is_some() && dpb.slot_of(2).is_some());
}

#[test]
fn guarded_apply_picture_protects_mmco_targets() {
    // Full pool, no transient. The current P picture lists only frame 2;
    // adaptive MMCO ops name frame 0 (op 1, unmark) and frame 1 (op 3,
    // promote to long-term) - neither listed nor ref-list-modification
    // targets. Every slot is protected, so the guarded insert refuses
    // with ReferenceEvicted and leaves the DPB exactly as it was: no
    // MMCO target is evicted or silently promoted/unmarked away.
    use crate::native_decode::types::MmcoOp;
    let mut dpb = Dpb::new(3, 16);
    for frame_num in 0..3 {
        dpb.apply_picture(&dpb_picture(frame_num, frame_num as i32 * 2))
            .unwrap();
    }
    let mut current = dpb_picture(3, 6);
    current.slice_type = SliceKind::P;
    current.num_ref_idx_l0_active = 1;
    current.num_ref_idx_l1_active = 0;
    current.ref_marking.adaptive = true;
    current.ref_marking.ops = vec![
        MmcoOp {
            operation: 1,
            difference_of_pic_nums_minus1: 2,
            long_term_pic_num: 0,
            long_term_frame_idx: 0,
            max_long_term_frame_idx_plus1: 0,
        },
        MmcoOp {
            operation: 3,
            difference_of_pic_nums_minus1: 1,
            long_term_pic_num: 0,
            long_term_frame_idx: 0,
            max_long_term_frame_idx_plus1: 0,
        },
    ];
    assert_eq!(dpb.default_ref_lists_for(&current).l0.len(), 1);
    assert!(
        matches!(
            apply_picture_guarded(&mut dpb, &current),
            Err(VkDecodeError::ReferenceEvicted)
        ),
        "no safe victim must refuse fatally"
    );
    assert_eq!(dpb.len(), 3, "the refusal mutates nothing");
    assert!(dpb.slot_of(0).is_some() && dpb.slot_of(1).is_some() && dpb.slot_of(2).is_some());
    assert!(
        !dpb.is_long_term_pinned(1),
        "the op-3 target was not promoted by a refused insert"
    );
}

#[test]
fn guarded_apply_picture_surfaces_exhausted_as_reference_evicted() {
    // Capacity 2, full, and the current P picture lists both occupants:
    // every slot is protected, so the DPB returns Exhausted without
    // mutation and the guard surfaces it as the fatal ReferenceEvicted.
    let mut dpb = Dpb::new(2, 16);
    dpb.apply_picture(&dpb_picture(0, 0)).unwrap();
    dpb.apply_picture(&dpb_picture(1, 2)).unwrap();
    let mut current = dpb_picture(2, 4);
    current.slice_type = SliceKind::P;
    current.num_ref_idx_l0_active = 2;
    assert_eq!(dpb.default_ref_lists_for(&current).l0.len(), 2);
    assert!(
        matches!(
            apply_picture_guarded(&mut dpb, &current),
            Err(VkDecodeError::ReferenceEvicted)
        ),
        "Exhausted must surface as ReferenceEvicted"
    );
    assert_eq!(dpb.len(), 2, "Exhausted mutates nothing");
    assert!(dpb.slot_of(0).is_some() && dpb.slot_of(1).is_some());
}

#[test]
fn spec_b_lists_are_still_submitted_after_guarded_insert() {
    // Six references (short-term past 0/1/2, future 4/5, long-term 3) and a
    // free slot for the current B picture (POC 8): the spec B lists the
    // session submits keep their order, and the guarded insert succeeds.
    let mut dpb = Dpb::new(7, 16);
    for (frame_num, poc) in [(0, 0), (1, 2), (2, 4), (3, 6), (4, 10), (5, 12)] {
        dpb.apply_picture(&dpb_picture(frame_num, poc)).unwrap();
    }
    assert!(dpb.mark_long_term(3, 0));
    let mut current = dpb_picture(6, 8);
    current.slice_type = SliceKind::B;
    current.num_ref_idx_l0_active = 6;
    current.num_ref_idx_l1_active = 6;
    let lists = dpb.default_ref_lists_for(&current);
    assert_eq!(
        lists.l0.iter().map(|r| r.frame_num).collect::<Vec<_>>(),
        vec![2, 1, 0, 4, 5, 3],
        "spec B list 0"
    );
    assert_eq!(
        lists.l1.iter().map(|r| r.frame_num).collect::<Vec<_>>(),
        vec![4, 5, 2, 1, 0, 3],
        "spec B list 1"
    );
    let slot = apply_picture_guarded(&mut dpb, &current).unwrap();
    assert_eq!(dpb.slot_of(6), Some(slot));
}

#[test]
fn idr_pictures_get_empty_reference_lists() {
    let mut dpb = Dpb::new(4, 16);
    dpb.apply_picture(&dpb_picture(0, 0)).unwrap();
    let mut current = dpb_picture(1, 2);
    current.slice_type = SliceKind::P;
    current.num_ref_idx_l0_active = 1;
    current.num_ref_idx_l1_active = 0;
    let non_idr = active_h264_references(&dpb, &current);
    assert_eq!(non_idr.len(), 1, "a normal picture lists the occupant");
    current.is_idr = true;
    let idr = active_h264_references(&dpb, &current);
    assert!(
        idr.is_empty(),
        "an IDR decodes against the cleared DPB, never stale references"
    );
}

#[test]
fn active_references_keep_all_dpb_slots_even_when_active_count_is_1() {
    // Low-latency RFI/LTR stream: SPS allows 4 refs, DPB holds 3 frames
    // (including an LTR at frame 0), current P-slice sets num_ref_idx_l0_active = 1.
    // Vulkan `pReferenceSlots` must bind all 3 DPB slots, never truncate to 1.
    let mut dpb = Dpb::with_decode_slot(4, 16);
    for frame_num in 0..3 {
        dpb.apply_picture(&dpb_picture(frame_num, frame_num as i32 * 2))
            .unwrap();
    }
    assert!(dpb.mark_long_term(0, 2));
    let mut current = dpb_picture(3, 6);
    current.slice_type = SliceKind::P;
    current.num_ref_idx_l0_active = 1;
    let refs = active_h264_references(&dpb, &current);
    assert_eq!(refs.len(), 3, "every live DPB ref must be bound");
    let ref_infos: Vec<_> = refs
        .iter()
        .map(|r| build_h264_reference_info(r, 0))
        .collect();
    let ltr = ref_infos
        .iter()
        .find(|info| info.flags.used_for_long_term_reference() == 1)
        .expect("LTR slot included");
    assert_eq!(
        ltr.FrameNum, 2,
        "LTR ReferenceInfo::FrameNum must be long_term_frame_idx (2), not frame_num (0)"
    );
    let st = ref_infos
        .iter()
        .find(|info| info.PicOrderCnt[0] == 4)
        .expect("short-term slot included");
    assert_eq!(st.flags.used_for_long_term_reference(), 0);
    assert_eq!(st.FrameNum, 2);
}

#[test]
fn setup_reference_uses_allocated_slot_and_long_term_frame_idx() {
    use crate::native_decode::types::MmcoOp;
    let mut dpb = Dpb::with_decode_slot(16, 16);
    assert_eq!(
        dpb.capacity(),
        17,
        "with_decode_slot(16) reserves 16 ref slots + 1 decode target"
    );
    // IDR with long_term_reference_flag: FrameNum must be long_term_frame_idx (0).
    let mut idr_lt = dpb_picture(7, 0);
    idr_lt.is_idr = true;
    idr_lt.ref_marking.long_term_reference_flag = true;
    let idr_slot = dpb.apply_picture(&idr_lt).unwrap();
    let idr_setup = build_h264_setup_reference_info(&dpb, idr_slot, &idr_lt);
    assert_eq!(idr_setup.flags.used_for_long_term_reference(), 1);
    assert_eq!(idr_setup.FrameNum, 0);

    // Non-reference picture sharing frame_num=7 with the LTR slot must NOT inherit LTR.
    let mut non_ref = dpb_picture(7, 2);
    non_ref.is_reference = false;
    non_ref.nal_ref_idc = 0;
    let non_ref_slot = dpb.apply_picture(&non_ref).unwrap();
    let non_ref_setup = build_h264_setup_reference_info(&dpb, non_ref_slot, &non_ref);
    assert_eq!(non_ref_setup.flags.used_for_long_term_reference(), 0);
    assert_eq!(non_ref_setup.FrameNum, 7);

    // MMCO op 5 + op 4 + op 6 (long_term_frame_idx = 3) resets slot.frame_num = 0
    // while info.frame_num = 9: slot-based lookup still detects LT3 and sets FrameNum = 3.
    let mut op5_op6 = dpb_picture(9, 10);
    op5_op6.ref_marking.adaptive = true;
    op5_op6.ref_marking.ops = vec![
        MmcoOp {
            operation: 5,
            difference_of_pic_nums_minus1: 0,
            long_term_pic_num: 0,
            long_term_frame_idx: 0,
            max_long_term_frame_idx_plus1: 0,
        },
        MmcoOp {
            operation: 4,
            difference_of_pic_nums_minus1: 0,
            long_term_pic_num: 0,
            long_term_frame_idx: 0,
            max_long_term_frame_idx_plus1: 4,
        },
        MmcoOp {
            operation: 6,
            difference_of_pic_nums_minus1: 0,
            long_term_pic_num: 0,
            long_term_frame_idx: 3,
            max_long_term_frame_idx_plus1: 0,
        },
    ];
    let op6_slot = dpb.apply_picture(&op5_op6).unwrap();
    let op6_setup = build_h264_setup_reference_info(&dpb, op6_slot, &op5_op6);
    assert_eq!(op6_setup.flags.used_for_long_term_reference(), 1);
    assert_eq!(op6_setup.FrameNum, 3);
}

#[test]
fn pps_scaling_lists_gate_on_the_pic_flag_only() {
    let (_au, info) = first_picture();
    let mut params = info.params.clone();
    let h264 = params.h264.as_mut().unwrap();
    h264.seq_scaling_matrix_present_flag = true;
    h264.pic_scaling_matrix_present_flag = false;
    let owned = OwnedStdParams::build(&params).unwrap();
    assert!(owned.sps_lists.is_some(), "SPS lists follow the SPS flag");
    assert!(
        owned.pps_lists.is_none(),
        "PPS lists stay null while the pic flag is clear, even with SPS lists"
    );
    params
        .h264
        .as_mut()
        .unwrap()
        .pic_scaling_matrix_present_flag = true;
    let owned = OwnedStdParams::build(&params).unwrap();
    assert!(
        owned.pps_lists.is_some(),
        "pic flag set hands the PPS lists over"
    );
}

#[test]
fn opened_params_comparison_catches_same_id_content_changes() {
    let (_au, info) = first_picture();
    assert!(same_opened_params(&info.params, &info.params));
    let mut coded = info.params.clone();
    coded.coded_width += 16;
    assert!(
        !same_opened_params(&info.params, &coded),
        "dimensions differ"
    );
    let mut cropped = info.params.clone();
    cropped.h264.as_mut().unwrap().frame_crop_right_offset += 1;
    assert!(
        !same_opened_params(&info.params, &cropped),
        "cropping differs"
    );
    let mut scaled = info.params.clone();
    scaled.h264.as_mut().unwrap().scaling_lists_4x4[0][0] ^= 1;
    assert!(
        !same_opened_params(&info.params, &scaled),
        "scaling lists differ"
    );
    let mut refs = info.params.clone();
    refs.max_num_ref_frames += 1;
    assert!(!same_opened_params(&info.params, &refs), "max refs differ");
    let mut depth = info.params.clone();
    depth.bit_depth_luma += 2;
    depth.bit_depth_chroma += 2;
    assert!(!same_opened_params(&info.params, &depth), "depths differ");
}

#[test]
fn session_generations_increase_monotonically() {
    let first = next_session_generation();
    let second = next_session_generation();
    assert!(first >= 1 && second == first + 1, "{first} then {second}");
}

#[test]
fn mapped_slice_packs_annex_b_with_tail_padding_and_overflow_guard() {
    let (au, info) = first_picture();
    let mut expected = Vec::new();
    let ranges = || info.slices.iter().map(|s| &s.nal_range);
    let mut expected_offsets = Vec::new();
    pack_annex_b_slices(&au, ranges(), &mut expected, &mut expected_offsets).unwrap();
    let packed_len = annex_b_slices_len(&au, ranges()).expect("annex_b_slices_len succeeds");
    assert_eq!(packed_len, expected.len());

    let Ok(padded) = padded_bitstream_size(packed_len, 256, packed_len + 512).unwrap() else {
        panic!("expected padded size within capacity");
    };
    assert_eq!(padded % 256, 0);
    assert!(padded >= packed_len);

    let mut staging = vec![0xAAu8; padded + 16];
    let mut offsets = Vec::new();
    {
        // SAFETY: `staging` owns writable memory of length `padded + 16`.
        let mut mapped = unsafe { MappedSlice::new(staging.as_mut_ptr(), padded) };
        pack_annex_b_slices(&au, ranges(), &mut mapped, &mut offsets).unwrap();
        assert_eq!(mapped.byte_len(), expected.len());
        mapped.zero_pad(padded);
    }
    assert_eq!(offsets, expected_offsets);
    assert_eq!(&staging[..expected.len()], &expected[..]);
    assert!(staging[expected.len()..padded].iter().all(|&b| b == 0));
    assert!(staging[padded..].iter().all(|&b| b == 0xAA));

    // Too-small capacity reports overflow without mutating tail or panicking.
    let mut tiny = [0x55u8; 4];
    // SAFETY: `tiny` owns 4 writable bytes.
    let mut tiny_mapped = unsafe { MappedSlice::new(tiny.as_mut_ptr(), tiny.len()) };
    assert!(matches!(
        pack_annex_b_slices(&au, ranges(), &mut tiny_mapped, &mut offsets),
        Err(VkDecodeError::Overflow)
    ));
    assert!(matches!(
        padded_bitstream_size(packed_len, 256, packed_len - 1),
        Some(Err(_))
    ));
}

#[test]
fn annex_b_offsets_reuse_storage_after_a_partial_pack_and_a_smaller_picture() {
    let au = [0x65, 1, 2, 0x41, 3];
    let mut offsets = Vec::new();
    let mut packed = Vec::new();
    let ranges = [0..3, 3..5];
    pack_annex_b_slices(&au, ranges.iter(), &mut packed, &mut offsets).unwrap();
    assert_eq!(offsets, [0, 7]);
    let storage = offsets.as_ptr();

    packed.clear();
    assert!(matches!(
        pack_annex_b_slices(&au, [0..3, 3..6].iter(), &mut packed, &mut offsets),
        Err(VkDecodeError::Overflow)
    ));
    packed.clear();
    pack_annex_b_slices(&au, ranges[1..].iter(), &mut packed, &mut offsets).unwrap();
    assert_eq!(offsets.as_ptr(), storage);
    assert_eq!(offsets, [0]);
    assert_eq!(packed, [0, 0, 0, 1, 0x41, 3]);
}
