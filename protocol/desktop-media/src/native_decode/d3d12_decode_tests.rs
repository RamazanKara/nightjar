//! Cross-platform unit tests for the native D3D12VA decoder (`native_decode/d3d12_decode.rs`).

use super::super::hevc::{HEVC_DEFAULT_SCALING_LIST_INTER, HEVC_DEFAULT_SCALING_LIST_INTRA};
use super::super::types::HevcScalingLists;
use super::*;
use crate::latency_bench::H264_CLIP;
use crate::native_decode::Parser;

#[test]
fn fence_waits_are_bounded_at_five_seconds() {
    // Session::wait and OutputLease::wait share this bound (the presenter's fence wait
    // must never block the presenting thread indefinitely on a wedged decode device).
    assert_eq!(WAIT, std::time::Duration::from_secs(5));
}

#[test]
fn staging_reuse_waits_nothing_until_a_submit_is_outstanding() {
    // HIGH-2 (now per ring buffer): a buffer's first submit stages with no
    // wait at all; reusing it waits exactly its own last signalled fence.
    let mut last = SubmittedFence::default();
    assert_eq!(last.wait_target(), None, "no outstanding submit, no wait");
    last.record(1);
    assert_eq!(last.wait_target(), Some(1));
    last.record(2);
    assert_eq!(
        last.wait_target(),
        Some(2),
        "tracks this buffer's latest submit"
    );
}

#[test]
fn separate_fences_only_order_overlapping_dpb_slots() {
    use Queue::{Copy, Decode};
    let mut timeline = Timeline::default();
    let mut copies = [0; 4];
    // Output 0 -> copy 0. Output 1 can decode while that copy is stalled.
    // Output 2 reads 0 and 1, so wait on the later of their copies. Replaying
    // slot 0 updates its hazard even though no decode is submitted for it.
    for (queue, slot, refs, wait, signal) in [
        (Decode, 0, &[][..], None, 1),
        (Copy, 0, &[], Some(1), 1),
        (Decode, 1, &[], None, 2),
        (Copy, 1, &[], Some(2), 2),
        (Decode, 2, &[1, 0], Some(2), 3),
        (Decode, 3, &[0], None, 4),
        (Copy, 0, &[], Some(4), 3),
        (Copy, 0, &[], None, 4),
        (Decode, 0, &[], Some(4), 5),
    ] {
        let dependency = match queue {
            Decode => copy_dependency(&copies, slot, refs),
            Copy => timeline.decode.submitted,
        };
        let mut waited = None;
        let submitted = timeline
            .submit(
                queue,
                dependency,
                |target| {
                    waited = Some(target);
                    Ok(())
                },
                |value| {
                    assert_eq!(value, signal);
                    Ok(())
                },
            )
            .unwrap();
        if queue == Copy {
            copies[slot] = submitted;
        }
        assert_eq!(waited, wait);
        assert_eq!(submitted, signal);
    }
    let mut slots = Vec::new();
    pool_reference_barrier_slots(&[0, 1], 3, true, &mut slots);
    assert_eq!(
        copy_dependency(&copies, 3, &slots),
        0,
        "shadows do not alias the display surfaces"
    );
}

#[test]
fn completed_cross_queue_dependencies_skip_only_redundant_waits() {
    let mut timeline = Timeline::default();
    timeline.observe_completed(7, 4);
    // Decode can read a slot copied by 4, while a copy past decode 7 must wait.
    for (queue, target, expected) in [
        (Queue::Decode, 4, None),
        (Queue::Copy, 7, None),
        (Queue::Decode, 5, Some(5)),
        (Queue::Copy, 8, Some(8)),
        (Queue::Decode, 5, None),
        (Queue::Copy, 8, None),
    ] {
        timeline.observe_completed(7, 4);
        let mut waited = None;
        timeline
            .submit(
                queue,
                target,
                |value| {
                    waited = Some(value);
                    Ok(())
                },
                |_| Ok(()),
            )
            .unwrap();
        assert_eq!(waited, expected);
    }
}

#[test]
fn queue_failures_keep_the_correct_drain_target_and_block_unfenced_reuse() {
    let mut timeline = Timeline::default();
    timeline
        .submit(Queue::Decode, 0, |_| unreachable!(), |_| Ok(()))
        .unwrap();
    assert!(
        timeline
            .submit(
                Queue::Copy,
                1,
                |_| Err(D3d12DecodeError::Timeout),
                |_| unreachable!()
            )
            .is_err()
    );
    assert_eq!(
        (
            timeline.decode.submitted,
            timeline.copy.submitted,
            timeline.copy.waited
        ),
        (1, 0, 0)
    );
    assert!(
        timeline
            .submit(
                Queue::Copy,
                1,
                |_| Ok(()),
                |_| Err(D3d12DecodeError::Timeout)
            )
            .is_err()
    );
    assert_eq!(
        (timeline.failed, timeline.copy.submitted),
        (Some(Queue::Copy), 1)
    );
    assert!(
        timeline
            .submit(Queue::Decode, 0, |_| unreachable!(), |_| unreachable!())
            .is_err()
    );
}

#[test]
fn removed_device_does_not_confirm_pending_pictures() {
    assert_eq!(completed_value(2).unwrap(), 2);
    assert!(completed_value(u64::MAX).is_err());
}

#[test]
fn picture_tracker_confirms_in_order_by_final_fence_value() {
    // Async accounting: a leased picture completes at its copy signal, a
    // not-for-output one at its decode signal; confirmation advances only
    // over the prefix the completed fence value covers, in submit order.
    let mut tracker = PictureTracker::default();
    tracker.record(Queue::Copy, 1);
    tracker.record(Queue::Decode, 2);
    tracker.record(Queue::Copy, 2);
    assert_eq!(
        tracker.poll_completed(2, 0),
        0,
        "later decode cannot overtake the first copy"
    );
    assert_eq!(
        tracker.poll_completed(2, 1),
        2,
        "one shown and one hidden picture"
    );
    assert_eq!(tracker.poll_completed(3, 1), 2, "picture 3 needs its copy");
    assert_eq!(tracker.poll_completed(3, 2), 3);
    assert_eq!(tracker.poll_completed(3, 2), 3, "polls are idempotent");
}

#[test]
fn transient_ring_is_sized_slots_plus_two() {
    assert_eq!(transient_output_count(1), 3);
    assert_eq!(transient_output_count(4), 6);
    assert_eq!(transient_output_count(16), 18);
}

#[test]
fn transient_ring_has_an_output_for_every_picture_the_pacer_holds() {
    // An H.264 or HEVC session with one reference can hold four outputs. Pacing by the PC's
    // frame times holds 50 ms of pictures after a network hiccup, and the queue takes eight more
    // (`pipeline::pool_waiting` at 60, 120, 240 and 360 FPS).
    for waiting in [13, 16, 22, 28] {
        assert_eq!(
            transient_output_limit(2, waiting),
            waiting + crate::media::HELD_BEYOND_WAITING + 1,
            "and one to decode into while they are all held"
        );
    }
    assert_eq!(
        transient_output_limit(2, usize::MAX),
        MAX_TRANSIENT_OUTPUTS,
        "bounded by what the presenter caches"
    );
    assert_eq!(
        transient_output_limit(17, 3),
        transient_output_count(17),
        "never below the reference pool plus two"
    );
}

#[test]
fn required_output_failure_propagates_but_extra_pacer_growth_can_stop() {
    let mut limit = 17;
    let failed = || D3d12DecodeError::Windows("texture allocation".into());
    // Four DPB slots entitle this session to six outputs, even if it starts with three.
    for count in 3..6 {
        assert!(matches!(
            output_growth_failed(&mut limit, count, 4, failed()),
            Err(D3d12DecodeError::Windows(reason)) if reason == "texture allocation"
        ));
        assert_eq!(limit, 17);
    }
    output_growth_failed(&mut limit, 6, 4, failed()).unwrap();
    assert_eq!(limit, 6);
}

#[test]
fn transient_pick_skips_leased_takes_returned_and_reports_full() {
    use std::sync::atomic::Ordering as AtomicOrdering;
    // Two DPB-slot counters in front of a 3-entry transient ring (base 2).
    let counters: Vec<Arc<AtomicUsize>> = (0..5).map(|_| Arc::new(AtomicUsize::new(0))).collect();
    let pick = |next: usize| pick_transient_from(&counters, 2, 3, next);
    assert_eq!(pick(0), Some(2), "first free transient");
    assert_eq!(pick(1), Some(3), "round-robin hint honoured");
    counters[2].fetch_add(1, AtomicOrdering::AcqRel);
    assert_eq!(pick(0), Some(3), "leased transient is skipped");
    counters[3].fetch_add(1, AtomicOrdering::AcqRel);
    counters[4].fetch_add(1, AtomicOrdering::AcqRel);
    assert_eq!(pick(0), None, "every transient leased: PipelineFull");
    counters[3].fetch_sub(1, AtomicOrdering::AcqRel);
    assert_eq!(
        pick(0),
        Some(3),
        "a returned (dropped lease) transient is taken"
    );
    assert_eq!(
        pick_transient_from(&counters, 2, 0, 0),
        None,
        "empty ring is full"
    );
}

#[test]
fn dxva_struct_sizes_match_the_packed_sdk_layout() {
    assert_eq!(std::mem::size_of::<PicParamsH264>(), 1040);
    assert_eq!(std::mem::size_of::<QmatrixH264>(), 224);
    assert_eq!(std::mem::size_of::<SliceH264Short>(), 10);
    assert_eq!(std::mem::align_of::<PicParamsH264>(), 1);
    // HEVC mirrors (dxva.h lines 1177-1332): the local structs must be the SDK's
    // packed bytes, or the driver reads past/through every following field.
    assert_eq!(std::mem::size_of::<PicParamsHevc>(), 232);
    assert_eq!(std::mem::size_of::<PicParamsHevcRangeExt>(), 253);
    assert_eq!(std::mem::size_of::<QmatrixHevc>(), 1000);
    assert_eq!(std::mem::size_of::<SliceHevcShort>(), 10);
    assert_eq!(std::mem::align_of::<PicParamsHevc>(), 1);
    assert_eq!(std::mem::offset_of!(PicParamsHevc, curr_pic), 6);
    assert_eq!(
        std::mem::offset_of!(PicParamsHevc, dw_coding_param_tool_flags),
        24
    );
    assert_eq!(std::mem::offset_of!(PicParamsHevc, column_width_minus1), 36);
    assert_eq!(
        std::mem::offset_of!(PicParamsHevc, curr_pic_order_cnt_val),
        120
    );
    assert_eq!(std::mem::offset_of!(PicParamsHevc, ref_pic_list), 124);
    assert_eq!(
        std::mem::offset_of!(PicParamsHevc, pic_order_cnt_val_list),
        140
    );
    assert_eq!(
        std::mem::offset_of!(PicParamsHevc, ref_pic_set_st_curr_before),
        200
    );
    assert_eq!(
        std::mem::offset_of!(PicParamsHevc, ref_pic_set_st_curr_after),
        208
    );
    assert_eq!(
        std::mem::offset_of!(PicParamsHevc, ref_pic_set_lt_curr),
        216
    );
    assert_eq!(
        std::mem::offset_of!(PicParamsHevc, status_report_feedback_number),
        228
    );
    // AV1 mirrors (dxva.h, packed-1): picture entry 36B, tile 16B, params 912B.
    assert_eq!(std::mem::size_of::<PicEntryAv1>(), 36);
    assert_eq!(std::mem::align_of::<PicEntryAv1>(), 1);
    assert_eq!(std::mem::offset_of!(PicEntryAv1, width), 0);
    assert_eq!(std::mem::offset_of!(PicEntryAv1, wmmat), 8);
    assert_eq!(std::mem::offset_of!(PicEntryAv1, global_motion_flags), 32);
    assert_eq!(std::mem::offset_of!(PicEntryAv1, index), 33);
    assert_eq!(std::mem::size_of::<DxvaTileAv1>(), 16);
    assert_eq!(std::mem::offset_of!(DxvaTileAv1, row), 8);
    assert_eq!(std::mem::offset_of!(DxvaTileAv1, column), 10);
    assert_eq!(std::mem::offset_of!(DxvaTileAv1, anchor_frame), 14);
    assert_eq!(std::mem::size_of::<PicParamsAv1>(), 912);
    assert_eq!(std::mem::align_of::<PicParamsAv1>(), 1);
    assert_eq!(
        std::mem::offset_of!(PicParamsAv1, curr_pic_texture_index),
        16
    );
    assert_eq!(std::mem::offset_of!(PicParamsAv1, tiles_cols), 20);
    assert_eq!(std::mem::offset_of!(PicParamsAv1, coding), 280);
    assert_eq!(std::mem::offset_of!(PicParamsAv1, format), 284);
    assert_eq!(std::mem::offset_of!(PicParamsAv1, frame_refs), 288);
    assert_eq!(
        std::mem::offset_of!(PicParamsAv1, ref_frame_map_texture_index),
        540
    );
    assert_eq!(std::mem::offset_of!(PicParamsAv1, loop_filter), 548);
    assert_eq!(std::mem::offset_of!(PicParamsAv1, quantization), 576);
    assert_eq!(std::mem::offset_of!(PicParamsAv1, cdef), 588);
    assert_eq!(std::mem::offset_of!(PicParamsAv1, interp_filter), 605);
    assert_eq!(std::mem::offset_of!(PicParamsAv1, segmentation), 606);
    assert_eq!(std::mem::offset_of!(PicParamsAv1, film_grain), 746);
    assert_eq!(std::mem::offset_of!(PicParamsAv1, reserved32_bits), 904);
    assert_eq!(
        std::mem::offset_of!(PicParamsAv1, status_report_feedback_number),
        908
    );
}

#[test]
fn h264_session_keeps_the_previous_surface_through_frame_number_wrap() {
    let clip = crate::mp4::read(H264_CLIP).unwrap();
    let mut parser = Parser::new();
    let mut pictures = clip
        .samples
        .iter()
        .map(|sample| parser.parse_access_unit(Codec::H264, sample).unwrap());
    let idr = pictures.next().unwrap();
    assert!(idr.is_idr);
    assert_eq!(idr.params.max_num_ref_frames, 1);
    let (_, _, mut dpb) = h264_open_params(&idr.params).unwrap();
    let surfaces: Vec<_> = reference_texture_slots(dpb.capacity()).collect();
    let mut previous = None;
    let mut wrapped = false;
    for info in std::iter::once(idr).chain(pictures) {
        let (slot, refs) = reserve_h264_picture(&mut dpb, &info).unwrap();
        let params = build_h264_pic_params(&info, &refs, slot, dpb.capacity(), &[], 1).unwrap();
        assert_eq!(params.num_ref_frames, 1);
        assert_eq!(
            params.curr_pic,
            h264_pic_entry(surfaces[slot] as u32, false)
        );
        if let Some((last_slot, last_frame, last_poc)) = previous {
            assert_ne!(slot, last_slot);
            assert_eq!(refs.len(), 1);
            assert_eq!(refs[0].slot, last_slot);
            assert_eq!(refs[0].frame_num, last_frame);
            assert_eq!(refs[0].poc, last_poc);
            assert_eq!(
                params.ref_frame_list[0],
                h264_pic_entry(surfaces[last_slot] as u32, false)
            );
            assert_eq!(params.ref_frame_list[1], 0xff);
            wrapped |= info.frame_num < last_frame;
        } else {
            assert!(refs.is_empty());
        }
        previous = Some((slot, info.frame_num, info.poc));
    }
    assert!(wrapped);
    let next_idr = parser
        .parse_access_unit(Codec::H264, &clip.samples[0])
        .unwrap();
    let (_, refs) = reserve_h264_picture(&mut dpb, &next_idr).unwrap();
    assert!(refs.is_empty(), "the next IDR starts a fresh reference set");
}

#[test]
fn pic_params_mirror_the_clip_sps_pps_and_dpb_lists() {
    let clip = crate::mp4::read(H264_CLIP).unwrap();
    let mut parser = Parser::new();
    let mut dpb = Dpb::new(4, 16);
    // AU 0 (IDR): no references yet.
    let au0 = &clip.samples[0];
    let info0 = parser.parse_access_unit(Codec::H264, au0).unwrap();
    let lists0 = dpb.default_ref_lists_for(&info0);
    let slot0 = dpb.apply_picture(&info0).unwrap();
    let pp0 = build_h264_pic_params(&info0, &lists0.l0, slot0, dpb.capacity(), &[], 1).unwrap();
    // Packed-struct fields are copied to locals before asserting (no references).
    let (frame_num0, width_mbs0, height_mbs0, used0, ref_list0) = (
        pp0.frame_num,
        pp0.w_frame_width_in_mbs_minus1,
        pp0.w_frame_height_in_mbs_minus1,
        pp0.used_for_reference_flags,
        pp0.ref_frame_list,
    );
    assert_eq!(frame_num0, info0.frame_num as u16);
    assert_eq!(
        pp0.num_ref_frames,
        (info0.params.max_num_ref_frames as usize)
            .min(dpb.capacity())
            .min(16) as u8,
        "num_ref_frames is the SPS bound clamped to the DPB capacity, even for an IDR"
    );
    assert_eq!(pp0.continuation_flag, 1, "post-flag fields are read");
    let reserved0 = pp0.reserved16_bits;
    assert_eq!(reserved0, 3, "scaling lists present (zigzag order)");
    assert_eq!(pp0.curr_pic, h264_pic_entry(slot0 as u32, false));
    assert_eq!(ref_list0[0], 0xFF, "unused entries are the 0xFF sentinel");
    assert_eq!(width_mbs0, 119, "1920/16-1");
    assert_eq!(height_mbs0, 67, "1088/16-1 (frame_mbs_only)");
    assert_eq!(used0, 0);
    // Bitfield word: frame_mbs_only (bit12) + consecutive (bit11) + ref pic (bit6) set.
    let bits0 = pp0.w_bit_fields;
    assert_eq!(bits0 & (1 << 12), 1 << 12);
    assert_eq!(bits0 & (1 << 11), 1 << 11);
    assert_eq!(bits0 & (1 << 6), 1 << 6);
    assert_eq!(
        pp0.log2_max_frame_num_minus4, 0,
        "clip wraps frame_num at 16"
    );

    // AU 1: references AU 0's slot.
    let au1 = &clip.samples[1];
    let info1 = parser.parse_access_unit(Codec::H264, au1).unwrap();
    let lists1 = dpb.default_ref_lists_for(&info1);
    assert_eq!(lists1.l0.first().map(|r| r.slot), Some(slot0));
    let slot1 = dpb.apply_picture(&info1).unwrap();
    let pp1 = build_h264_pic_params(&info1, &lists1.l0, slot1, dpb.capacity(), &[], 2).unwrap();
    assert_eq!(
        pp1.num_ref_frames,
        (info1.params.max_num_ref_frames as usize)
            .min(dpb.capacity())
            .min(16) as u8
    );
    assert_eq!(pp1.ref_frame_list[0], h264_pic_entry(slot0 as u32, false));
    let (frame_nums1, field_order1, used1, curr_order1, feedback1) = (
        pp1.frame_num_list,
        pp1.field_order_cnt_list,
        pp1.used_for_reference_flags,
        pp1.curr_field_order_cnt,
        pp1.status_report_feedback_number,
    );
    assert_eq!(frame_nums1[0], info0.frame_num as u16);
    assert_eq!(field_order1[0], [info0.poc, info0.poc]);
    assert_eq!(used1, 3, "entry 0 is a frame reference: 3 << (2*0)");
    assert_eq!(
        pp1.ref_frame_list[1], 0xFF,
        "entries past the refs are sentinels"
    );
    assert_eq!(pp1.curr_pic, h264_pic_entry(slot1 as u32, false));
    assert_eq!(curr_order1[0], info1.poc);
    assert_eq!(feedback1, 2);
}

#[test]
fn pic_params_core_dxva_fields_match_the_sdk_conventions() {
    // DXVA review regression: continuation flag, two-bit used-for-reference
    // flags, SPS num_ref_frames, 0xFF sentinels, long-term FrameNumList,
    // level-derived MinLumaBipredSize8x8Flag, Reserved16Bits=3, and the
    // per-slot bottom POC.
    let clip = crate::mp4::read(H264_CLIP).unwrap();
    let mut parser = Parser::new();
    // AU 0 carries the SPS/PPS the parser caches for AU 1.
    let _au0 = parser
        .parse_access_unit(Codec::H264, &clip.samples[0])
        .unwrap();
    let mut info = parser
        .parse_access_unit(Codec::H264, &clip.samples[1])
        .unwrap();
    info.params.max_num_ref_frames = 12;
    info.params.level_idc = 42;
    info.params.h264.as_mut().unwrap().weighted_bipred_idc = 0;
    let refs = [
        RefFrame {
            slot: 2,
            frame_num: 7,
            poc: 14,
            long_term_frame_idx: None,
        },
        RefFrame {
            slot: 5,
            frame_num: 9,
            poc: 18,
            long_term_frame_idx: Some(3),
        },
    ];
    let mut bottoms = [None; 8];
    bottoms[2] = Some(16);
    let pp = build_h264_pic_params(&info, &refs, 0, 8, &bottoms, 7).unwrap();
    let (continuation, reserved, num_ref, ref_list, frame_nums, used, order, bits) = (
        pp.continuation_flag,
        pp.reserved16_bits,
        pp.num_ref_frames,
        pp.ref_frame_list,
        pp.frame_num_list,
        pp.used_for_reference_flags,
        pp.field_order_cnt_list,
        pp.w_bit_fields,
    );
    assert_eq!(continuation, 1, "driver must read the post-flag fields");
    assert_eq!(reserved, 3, "scaling lists present, spec zigzag order");
    assert_eq!(num_ref, 8, "SPS 12 clamped to the DPB capacity 8");
    assert_eq!(ref_list[0], h264_pic_entry(2, false));
    assert_eq!(
        ref_list[1],
        h264_pic_entry(5, true),
        "long-term associated flag"
    );
    assert!(
        ref_list[2..].iter().all(|&entry| entry == 0xFF),
        "unused entries are 0xFF sentinels: {ref_list:?}"
    );
    assert_eq!(frame_nums[0], 7, "short-term entry carries its frame_num");
    assert_eq!(
        frame_nums[1], 3,
        "long-term entry carries long_term_frame_idx"
    );
    assert_eq!(
        used,
        3 | (3 << 2),
        "two bits per entry, frame reference = 3"
    );
    assert_eq!(order[0], [14, 16], "slot-indexed bottom POC");
    assert_eq!(order[1], [18, 18], "no bottom recorded: bottom = top");
    assert_eq!(
        bits & (1 << 14),
        1 << 14,
        "MinLumaBipredSize8x8Flag is level-derived (42 >= 31), bipred_idc 0 notwithstanding"
    );
    // The same SPS against a capacity that admits it, and the level below 3.1.
    let pp_full = build_h264_pic_params(&info, &refs, 0, 16, &bottoms, 7).unwrap();
    assert_eq!(pp_full.num_ref_frames, 12);
    info.params.level_idc = 30;
    let pp_low = build_h264_pic_params(&info, &refs, 0, 8, &bottoms, 7).unwrap();
    assert_eq!(
        pp_low.w_bit_fields & (1 << 14),
        0,
        "level 3.0 clears MinLuma"
    );
    info.params.level_idc = 31;
    let pp_31 = build_h264_pic_params(&info, &refs, 0, 8, &bottoms, 7).unwrap();
    assert_eq!(pp_31.w_bit_fields & (1 << 14), 1 << 14);
}

/// Slices of one picture may have different types and reference counts, so the picture
/// parameters describe none of them in particular.
#[test]
fn h264_pic_params_describe_every_slice_of_the_picture() {
    let clip = crate::mp4::read(H264_CLIP).unwrap();
    let mut parser = Parser::new();
    let mut parse = |au: &[u8]| parser.parse_access_unit(Codec::H264, au).unwrap();
    let intra_flag = |info: &PictureInfo| {
        let pp = build_h264_pic_params(info, &[], 0, 4, &[], 1).unwrap();
        pp.w_bit_fields & (1 << 15) != 0
    };
    let intra = parse(&clip.samples[0]);
    assert!(
        intra
            .slices
            .iter()
            .all(|slice| slice.slice_type == SliceKind::I)
    );
    assert!(intra_flag(&intra));
    let mut mixed = parse(&clip.samples[1]);
    assert!(
        mixed
            .slices
            .iter()
            .all(|slice| slice.slice_type == SliceKind::P)
    );
    assert!(!intra_flag(&mixed));

    // An intra slice first, then the picture's own P slices.
    mixed.slice_type = SliceKind::I;
    mixed.slices.insert(0, intra.slices[0].clone());
    assert!(!intra_flag(&mixed), "the P slices predict from a reference");

    // The first slice's own counts are not the picture's.
    mixed.num_ref_idx_l0_active = 1;
    mixed.num_ref_idx_l1_active = 1;
    let params = mixed.params.h264.as_mut().unwrap();
    params.num_ref_idx_l0_default_active_minus1 = 3;
    params.num_ref_idx_l1_default_active_minus1 = 2;
    let pp = build_h264_pic_params(&mixed, &[], 0, 4, &[], 1).unwrap();
    let counts = (
        pp.num_ref_idx_l0_active_minus1,
        pp.num_ref_idx_l1_active_minus1,
    );
    assert_eq!(counts, (3, 2));
}

/// A synthetic reference picture cloned from the clip's shape for the DPB
/// eviction tests (identity and marking overridden; params are the clip's).
fn synthetic_picture(frame_num: u32, poc: i32) -> PictureInfo {
    let clip = crate::mp4::read(H264_CLIP).unwrap();
    let mut parser = Parser::new();
    let mut info = parser
        .parse_access_unit(Codec::H264, &clip.samples[0])
        .unwrap();
    info.frame_num = frame_num;
    info.poc = poc;
    info.poc_lsb = poc as u32;
    info.poc_msb = 0;
    info.delta_poc_bottom = 0;
    info.is_idr = false;
    info.is_reference = true;
    info.nal_ref_idc = 1;
    info.ref_marking = crate::native_decode::RefMarking {
        adaptive: false,
        no_output_of_prior_pics_flag: false,
        long_term_reference_flag: false,
        ops: Vec::new(),
    };
    info
}

#[test]
fn guarded_apply_picture_uses_spec_lists_and_protects_listed_refs() {
    // The current P picture names only frame 2 (active count 1).
    // DXVA gets all three prior references even though frame 0 retires
    // when this picture enters the sliding window.
    let mut dpb = Dpb::with_decode_slot(3, 16);
    for frame_num in 0..3 {
        dpb.apply_picture(&synthetic_picture(frame_num, frame_num as i32 * 2))
            .unwrap();
    }
    let mut current = synthetic_picture(3, 6);
    current.slice_type = SliceKind::P;
    current.num_ref_idx_l0_active = 1;
    current.num_ref_idx_l1_active = 0;
    let lists = dpb.default_ref_lists_for(&current);
    assert_eq!(lists.l0.len(), 1);
    assert_eq!(lists.l0[0].frame_num, 2, "spec list names only frame 2");
    let (slot, refs) = reserve_h264_picture(&mut dpb, &current).unwrap();
    assert_eq!(dpb.slot_of(3), Some(slot));
    assert_eq!(dpb.slot_of(0), None, "oldest reference retired");
    assert!(dpb.slot_of(2).is_some(), "the listed reference survived");
    assert_eq!(
        refs.iter().map(|r| r.frame_num).collect::<Vec<_>>(),
        vec![2, 1, 0],
        "full pre-marking set, beyond the active count"
    );
}

#[test]
fn guarded_apply_picture_surfaces_exhausted_as_reference_evicted() {
    // Capacity 2, full, and the current P picture lists both occupants:
    // every slot is protected, so the DPB returns Exhausted without
    // mutation and the guard surfaces it as the fatal ReferenceEvicted.
    let mut dpb = Dpb::new(2, 16);
    dpb.apply_picture(&synthetic_picture(0, 0)).unwrap();
    dpb.apply_picture(&synthetic_picture(1, 2)).unwrap();
    let mut current = synthetic_picture(2, 4);
    current.slice_type = SliceKind::P;
    current.num_ref_idx_l0_active = 2;
    current.num_ref_idx_l1_active = 0;
    assert_eq!(dpb.default_ref_lists_for(&current).l0.len(), 2);
    assert!(
        matches!(
            apply_picture_guarded(&mut dpb, &current),
            Err(D3d12DecodeError::ReferenceEvicted)
        ),
        "Exhausted must surface as ReferenceEvicted"
    );
    assert_eq!(dpb.len(), 2, "Exhausted mutates nothing");
    assert!(dpb.slot_of(0).is_some() && dpb.slot_of(1).is_some());
    current.num_ref_idx_l0_active = 1;
    assert!(matches!(
        reserve_h264_picture(&mut dpb, &current),
        Err(D3d12DecodeError::ReferenceEvicted)
    ));
    assert!(dpb.slot_of(0).is_some() && dpb.slot_of(1).is_some());
}

#[test]
fn submitted_ref_frame_list_reflects_the_spec_b_list_order() {
    // Six references (short-term past 0/1/2, future 4/5, long-term 3) and a
    // free slot for the current B picture (POC 8). The submitted
    // RefFrameList keeps the spec B list-0 order (past descending POC,
    // future ascending, long-term ascending), and its slot indices
    // dereference the slot-indexed ppTexture2Ds array by identity.
    let mut dpb = Dpb::new(7, 16);
    for (frame_num, poc) in [(0, 0), (1, 2), (2, 4), (3, 6), (4, 10), (5, 12)] {
        dpb.apply_picture(&synthetic_picture(frame_num, poc))
            .unwrap();
    }
    assert!(dpb.mark_long_term(3, 0));
    let mut current = synthetic_picture(6, 8);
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
    let (slot, refs) = reserve_h264_picture(&mut dpb, &current).unwrap();
    assert_eq!(
        refs.iter().map(|r| r.frame_num).collect::<Vec<_>>(),
        vec![2, 1, 0, 4, 5, 3],
        "full submitted set keeps spec B list-0 order"
    );
    let texture_slots: Vec<_> = reference_texture_slots(dpb.capacity()).collect();
    assert_eq!(texture_slots, (0..7).collect::<Vec<_>>());
    let pp = build_h264_pic_params(&current, &refs, slot, dpb.capacity(), &[], 1).unwrap();
    let ref_frame_list = pp.ref_frame_list;
    for (entry, reference) in ref_frame_list.iter().zip(refs.iter()) {
        assert_eq!(
            *entry,
            h264_pic_entry(
                reference.slot as u32,
                reference.long_term_frame_idx.is_some()
            )
        );
        assert_eq!(
            texture_slots[reference.slot], reference.slot,
            "ppTexture2Ds[slot] is that slot's resource"
        );
    }
    assert_eq!(
        ref_frame_list[6], 0xFF,
        "entries past the refs are sentinels"
    );
}

#[test]
fn reference_texture_array_is_indexed_by_dpb_slot() {
    // Drivers dereference ppTexture2Ds by the DXVA PicEntry slot index, so
    // entry i must be slot i's resource for every slot (current included),
    // with NumTexture2Ds = capacity — never a compacted reference list.
    let slots = reference_texture_slots(6);
    assert_eq!(slots.len(), 6);
    for (slot, indexed) in slots.enumerate() {
        assert_eq!(indexed, slot, "texture index {slot} is DPB slot {slot}");
    }
    assert!(reference_texture_slots(0).is_empty());
}

#[test]
fn driver_height_alignment_applies_only_to_the_requested_surfaces() {
    let aligned = HEIGHT_ALIGNMENT_MULTIPLE_32_REQUIRED;
    let size = |h, flags| surface_size(1920, h, DECODE_FORMAT_NV12, flags).unwrap();
    assert_eq!(size(1080, aligned), (1920, 1088));
    assert_eq!(size(1088, aligned), (1920, 1088));
    assert_eq!(
        size(2160, aligned | REFERENCE_ONLY_ALLOCATIONS_REQUIRED),
        (1920, 2176)
    );
    assert_eq!(
        size(1080, REFERENCE_ONLY_ALLOCATIONS_REQUIRED),
        (1920, 1080)
    );
    assert!(surface_size(1920, u32::MAX, DECODE_FORMAT_NV12, aligned).is_err());
}

#[test]
fn odd_av1_sequence_sizes_get_whole_chroma_pairs_only_for_subsampled_textures() {
    for format in [DECODE_FORMAT_NV12, DECODE_FORMAT_P010] {
        assert_eq!(surface_size(1919, 1079, format, 0).unwrap(), (1920, 1080));
    }
    for format in [DECODE_FORMAT_AYUV, DECODE_FORMAT_Y410] {
        assert_eq!(surface_size(1919, 1079, format, 0).unwrap(), (1919, 1079));
    }
}

#[test]
fn tier_refusal_and_reference_only_mode_selection() {
    assert!(decode_tier_refusal(0).is_some(), "tier NOT_SUPPORTED");
    assert!(decode_tier_refusal(1).is_some(), "tier 1 is below the gate");
    assert_eq!(decode_tier_refusal(2), None);
    assert_eq!(decode_tier_refusal(3), None);
    // The reference-only flag is no longer a refusal: it selects the
    // reference-only mode (open proceeds, `reference_only = true`).
    assert!(
        reference_only_required(REFERENCE_ONLY_ALLOCATIONS_REQUIRED),
        "flag 0x4 selects reference-only mode"
    );
    assert!(reference_only_required(
        REFERENCE_ONLY_ALLOCATIONS_REQUIRED | 1 | 2 | 8
    ));
    assert!(!reference_only_required(0));
    assert!(
        !reference_only_required(1 | 2 | 8),
        "alignment/post-processing/resolution-change flags do not select \
         reference-only mode"
    );
}

#[test]
fn same_id_sps_with_different_sizing_is_refused() {
    let clip = crate::mp4::read(H264_CLIP).unwrap();
    let mut parser = Parser::new();
    let info = parser
        .parse_access_unit(Codec::H264, &clip.samples[0])
        .unwrap();
    let sizing = SessionSizing::from_params(&info.params).unwrap();
    assert!(sizing.check(&info.params).is_ok(), "open-time params pass");

    let mut wider = info.clone();
    wider.params.coded_width += 16;
    assert!(
        matches!(
            sizing.check(&wider.params),
            Err(D3d12DecodeError::ParameterChange(_))
        ),
        "same ids, wider coded size: refused as a parameter change"
    );
    assert!(
        sizing
            .check(&wider.params)
            .unwrap_err()
            .to_string()
            .contains("parameter-set sizing change"),
        "the typed refusal keeps the session's message text"
    );
    let mut more_refs = info.clone();
    more_refs.params.max_num_ref_frames += 1;
    assert!(sizing.check(&more_refs.params).is_err(), "max refs changed");
    let mut wider_frame_num = info.clone();
    wider_frame_num
        .params
        .h264
        .as_mut()
        .unwrap()
        .log2_max_frame_num_minus4 += 1;
    assert!(
        sizing.check(&wider_frame_num.params).is_err(),
        "log2_max_frame_num changed"
    );
    let mut other_sps = info.clone();
    other_sps.params.h264.as_mut().unwrap().sps_id = 9;
    assert!(sizing.check(&other_sps.params).is_err(), "sps id changed");
    // The fingerprint carries the heap-format identity too: a same-id depth,
    // chroma or codec change would decode into the wrong-format heap.
    let mut ten_bit = info.clone();
    ten_bit.params.bit_depth_luma = 10;
    ten_bit.params.bit_depth_chroma = 10;
    assert!(sizing.check(&ten_bit.params).is_err(), "bit depth changed");
    let mut other_chroma = info.clone();
    other_chroma.params.chroma_format_idc = 0;
    assert!(
        sizing.check(&other_chroma.params).is_err(),
        "chroma changed"
    );
    let mut chroma444 = info.clone();
    chroma444.params.chroma_format_idc = 3;
    assert!(
        sizing.check(&chroma444.params).is_err(),
        "4:2:0 -> 4:4:4 at the same ids refuses (the heap format differs)"
    );
    let mut other_codec = info;
    other_codec.params.codec = Codec::Hevc;
    assert!(sizing.check(&other_codec.params).is_err(), "codec changed");
}

#[test]
fn poisoned_session_refuses_non_idr_until_an_idr_clears_it() {
    assert!(
        poisoned_blocks(true, false),
        "non-IDR after a PipelineFull drop"
    );
    assert!(
        !poisoned_blocks(true, true),
        "an IDR clears the DPB and the poison"
    );
    assert!(!poisoned_blocks(false, false));
    assert!(!poisoned_blocks(false, true));
}

#[test]
fn poison_clears_only_when_a_recovery_picture_submits() {
    // A recovery picture that submitted clears the poison...
    assert!(!poison_after_decode(true, true, true));
    // ...but a recovery picture refused on the way (pack, parameter
    // build or submit error) leaves the session poisoned, so the next
    // non-recovery picture is still refused instead of decoding against
    // the holed DPB.
    assert!(poison_after_decode(true, true, false));
    // A successful non-recovery picture never clears poison (the entry
    // gate refuses it while poisoned; the flag is conservative anyway).
    assert!(poison_after_decode(true, false, true));
    assert!(poison_after_decode(true, false, false));
    // An unpoisoned session stays unpoisoned whatever happens.
    assert!(!poison_after_decode(false, true, true));
    assert!(!poison_after_decode(false, true, false));
    assert!(!poison_after_decode(false, false, true));
    assert!(!poison_after_decode(false, false, false));
}

#[test]
fn presenter_retries_and_later_leases_never_reuse_a_fence_value() {
    let signal = PresenterSignal::default();
    let first = signal.reserve_read().unwrap();
    let retry = signal.reserve_read().unwrap();
    assert!(retry > first);
    assert_eq!(signal.wait_target().unwrap(), Some(retry));
    signal.record(0);
    assert_eq!(signal.wait_target().unwrap(), None);
    assert!(signal.reserve_read().unwrap() > retry);
    signal.record(u64::MAX);
    assert!(signal.reserve_read().is_err());
    assert!(signal.wait_target().is_err());
}

#[test]
fn presenter_never_issues_the_device_removed_sentinel() {
    let signal = PresenterSignal::default();
    signal.sequence.store(u64::MAX - 2, Ordering::Relaxed);
    assert_eq!(signal.reserve_read().unwrap(), u64::MAX - 1);
    assert!(matches!(
        signal.reserve_read(),
        Err(D3d12DecodeError::Overflow)
    ));
    assert!(signal.reserve_read().is_err());
    assert!(signal.wait_target().is_err());
}

#[test]
fn presenter_reuse_waits_only_a_signalled_copy() {
    let signal = PresenterSignal::default();
    assert_eq!(signal.wait_target().unwrap(), None);
    signal.record(1);
    assert_eq!(signal.wait_target().unwrap(), Some(1));
    signal.record(0); // queue dropped the next lease without any read
    assert_eq!(signal.wait_target().unwrap(), None);
    signal.record(7); // a later read of this transient
    assert_eq!(signal.wait_target().unwrap(), Some(7));
    // Signal failed after a read. No reuse attempt may submit a GPU wait
    // for a promise the presenter never made.
    signal.record(u64::MAX);
    for _ in 0..2 {
        assert!(matches!(
            signal.wait_target(),
            Err(D3d12DecodeError::Windows(_))
        ));
    }
}

#[test]
fn queue_never_submits_the_device_removed_sentinel() {
    let mut timeline = Timeline::default();
    timeline.copy.submitted = u64::MAX - 1;
    let result = timeline.submit(Queue::Copy, 1, |_| panic!("wait"), |_| panic!("submit"));
    assert!(matches!(result, Err(D3d12DecodeError::Overflow)));
    assert_eq!(timeline.copy.submitted, u64::MAX - 1);
}

#[test]
fn slice_packing_and_control_match_phase1_ranges() {
    let clip = crate::mp4::read(H264_CLIP).unwrap();
    let mut parser = Parser::new();
    let au = &clip.samples[0];
    let info = parser.parse_access_unit(Codec::H264, au).unwrap();
    let (packed, ranges) = pack_h264_slices(au, &info).unwrap();
    let control = build_h264_slice_control(&ranges);
    assert_eq!(control.len(), info.slices.len());
    let mut expect_offset = 0u32;
    for (slice, entry) in info.slices.iter().zip(&control) {
        let (location, bytes, bad) = (
            entry.bs_nal_unit_data_location,
            entry.slice_bytes_in_buffer,
            entry.w_bad_slice_chopping,
        );
        assert_eq!(location, expect_offset);
        assert_eq!(
            bytes,
            (3 + (slice.nal_range.end - slice.nal_range.start)) as u32
        );
        assert_eq!(bad, 0);
        let at = location as usize;
        assert_eq!(&packed[at..at + 3], &[0, 0, 1], "FFmpeg's start code");
        assert_eq!(
            packed[at + 3],
            0x65,
            "first slice is an IDR slice (nal_ref_idc=3, type 5)"
        );
        assert_eq!(
            &packed[at + 3..at + bytes as usize],
            &au[slice.nal_range.clone()],
            "packed bytes are the Phase-1 NAL range verbatim"
        );
        expect_offset += bytes;
    }
    assert_eq!(packed.len() as u32, expect_offset);
}

#[test]
fn qmatrix_mirrors_the_resolved_pps_lists() {
    let clip = crate::mp4::read(H264_CLIP).unwrap();
    let mut parser = Parser::new();
    let info = parser
        .parse_access_unit(Codec::H264, &clip.samples[0])
        .unwrap();
    let h264 = info.params.h264.as_ref().unwrap();
    let qm = build_h264_qmatrix(&info).unwrap();
    assert_eq!(qm.scaling_lists_4x4, h264.pps_scaling_lists_4x4);
    assert_eq!(qm.scaling_lists_8x8[0], h264.pps_scaling_lists_8x8[0]);
    assert_eq!(qm.scaling_lists_8x8[1], h264.pps_scaling_lists_8x8[1]);
}

/// Parses the bundled HEVC clip's access units with Phase 1's HEVC parser.
fn hevc_clip_pictures() -> Vec<(Vec<u8>, crate::native_decode::HevcPictureInfo)> {
    let clip = crate::mp4::read(crate::latency_bench::HEVC_CLIP).unwrap();
    let mut parser = crate::native_decode::HevcParser::new();
    clip.samples
        .iter()
        .map(|au| {
            let info = parser
                .parse_access_unit(au)
                .unwrap_or_else(|e| panic!("HEVC AU parses: {e}"));
            (au.clone(), info)
        })
        .collect()
}

#[test]
fn hevc_pic_params_mirror_the_clip_sps_pps_and_dpb_lists() {
    let pictures = hevc_clip_pictures();
    let (au0, info0) = &pictures[0];
    // Probe documented for the HEVC wave: the bundled clip must be a shape this
    // builder can express (no slice-header RPS, a Main-profile 4:2:0 SPS).
    assert!(info0.is_idr, "first HEVC AU is an IDR");
    assert_eq!(info0.params.chroma_format_idc, 1);
    assert!(!info0.params.separate_colour_plane_flag);
    assert_eq!(info0.params.bit_depth_luma_minus8, 0);
    assert_eq!(info0.params.bit_depth_chroma_minus8, 0);
    assert!(
        !info0.short_term_ref_pic_set_sps_flag || info0.is_idr,
        "IDR carries no RPS"
    );
    let mut dpb = crate::native_decode::HevcPocDpb::new(4);
    let refs = dpb.resolve(info0).unwrap();
    assert!(refs.is_empty(), "an IDR references nothing");
    let slot = dpb.apply(info0, &refs).unwrap();
    let pp = build_hevc_pic_params(info0, &refs, slot, dpb.capacity(), 1).unwrap();
    // Packed-struct fields are copied to locals before asserting (no references).
    let (
        curr_pic,
        curr_poc,
        ref_pic_list,
        st_before,
        st_after,
        lt_curr,
        width_min_cbs,
        max_dpb_minus1,
        feedback,
        format_flags,
        picture_flags,
    ) = (
        pp.curr_pic,
        pp.curr_pic_order_cnt_val,
        pp.ref_pic_list,
        pp.ref_pic_set_st_curr_before,
        pp.ref_pic_set_st_curr_after,
        pp.ref_pic_set_lt_curr,
        pp.pic_width_in_min_cbs_y,
        pp.sps_max_dec_pic_buffering_minus1,
        pp.status_report_feedback_number,
        pp.w_format_and_sequence_info_flags,
        pp.dw_coding_setting_picture_property_flags,
    );
    assert_eq!(curr_pic, hevc_pic_entry(slot as u32, false).unwrap());
    assert_eq!(curr_poc, info0.poc);
    assert_eq!(ref_pic_list, [0xFF; 15], "no references on an IDR");
    assert_eq!(st_before, [0xFF; 8]);
    assert_eq!(st_after, [0xFF; 8]);
    assert_eq!(lt_curr, [0xFF; 8]);
    assert_eq!(
        u32::from(width_min_cbs),
        info0.params.coded_width.div_ceil(8),
        "min CB 8 -> 240 min-CBs across 1920"
    );
    assert_eq!(
        max_dpb_minus1,
        info0.params.max_dec_pic_buffering_minus1
            [usize::from(info0.params.max_sub_layers_minus1.min(6))],
        "the SPS DPB bound of the highest sub-layer"
    );
    assert_eq!(feedback, 1);
    assert_eq!(format_flags & 0b11, 1);
    assert_eq!(picture_flags & (1 << 16), 1 << 16, "IrapPicFlag");
    assert_eq!(picture_flags & (1 << 17), 1 << 17, "IdrPicFlag");

    // Second picture (P) references the IDR's slot; the RPS arrays index
    // RefPicList, whose entry carries the surface slot. The bundled clip
    // signals its RPS in the slice header (explicit set): the builder
    // fills the DXVA slice-RPS fields from the parser's mirrored values
    // (AU1 bit length 6, referenced count 0 — pinned in the parser test),
    // while a copy with the SPS flag set keeps both fields zero.
    let (au1, info1) = &pictures[1];
    assert!(
        !info1.is_idr && !info1.short_term_ref_pic_set_sps_flag,
        "AU1 signals its RPS in the slice header"
    );
    let refs1 = dpb.resolve(info1).unwrap();
    assert!(!refs1.is_empty(), "a P picture references the IDR");
    let slot1 = dpb.apply(info1, &refs1).unwrap();
    let pp1 = build_hevc_pic_params(info1, &refs1, slot1, dpb.capacity(), 2).unwrap();
    let (ref_pic_list1, pocs1, st_before1, bits1, ref_delta1) = (
        pp1.ref_pic_list,
        pp1.pic_order_cnt_val_list,
        pp1.ref_pic_set_st_curr_before,
        pp1.w_num_bits_for_short_term_rps_in_slice,
        pp1.uc_num_delta_pocs_of_ref_rps_idx,
    );
    assert_eq!(
        bits1,
        u16::try_from(info1.slice_rps_bit_length.expect("AU1 slice RPS bits")).unwrap(),
        "wNumBitsForShortTermRPSInSlice mirrors the parser (AU1: 6)"
    );
    assert_eq!(bits1, 6, "AU1 slice RPS bit length, pinned");
    assert_eq!(
        ref_delta1,
        u8::try_from(info1.slice_rps_ref_delta_count.expect("AU1 ref count")).unwrap(),
        "ucNumDeltaPocsOfRefRpsIdx mirrors the parser (AU1 explicit: 0)"
    );
    assert_eq!(ref_delta1, 0, "AU1 explicit set: no referenced count");
    let mut mapped = info1.clone();
    mapped.short_term_ref_pic_set_sps_flag = true;
    let pp_sps = build_hevc_pic_params(&mapped, &refs1, slot1, dpb.capacity(), 3).unwrap();
    let (bits_sps, ref_delta_sps) = (
        pp_sps.w_num_bits_for_short_term_rps_in_slice,
        pp_sps.uc_num_delta_pocs_of_ref_rps_idx,
    );
    assert_eq!(
        (bits_sps, ref_delta_sps),
        (0, 0),
        "SPS-flag sets keep both DXVA slice-RPS fields zero (FFmpeg)"
    );
    let used_s0 = info1
        .short_term_ref_pic_set
        .used_by_curr_pic_s0
        .iter()
        .filter(|&&used| used)
        .count();
    assert_eq!(
        ref_pic_list1[0],
        hevc_pic_entry(refs1[0].slot as u32, false).unwrap()
    );
    assert_eq!(pocs1[0], refs1[0].poc);
    assert_eq!(st_before1[0], 0);
    if used_s0 == 0 {
        assert_eq!(st_before1, [0xFF; 8]);
    }
    for entry in &ref_pic_list1[refs1.len()..] {
        assert_eq!(*entry, 0xFF, "entries past the references are sentinels");
    }
    let _ = (au0, au1);
}

/// The set keeps the place of a lost picture no slice reads (`HevcPocDpb::resolve`), and the
/// picture standing in for it is in `RefPicList` once.
#[test]
fn hevc_pic_params_list_a_stand_in_once() {
    let (_, mut info) = hevc_clip_pictures().swap_remove(1);
    let set = &mut info.short_term_ref_pic_set;
    set.delta_poc_s0 = vec![-1, -3, -4];
    set.used_by_curr_pic_s0 = vec![true; 3];
    let kept = |slot, poc| PocRef {
        slot,
        poc,
        long_term: false,
    };
    let refs = [kept(2, 5), kept(2, 5), kept(1, 4)];
    let mut pp = build_hevc_pic_params(&info, &refs, 0, 4, 1).unwrap();
    let (list, pocs, before) = (
        pp.ref_pic_list,
        pp.pic_order_cnt_val_list,
        pp.ref_pic_set_st_curr_before,
    );
    assert_eq!(list[..3], [2, 1, 0xFF]);
    assert_eq!(pocs[..2], [5, 4]);
    assert_eq!(before[..4], [0, 0, 1, 0xFF]);
    // A picture kept for later ones follows without a gap.
    list_kept_hevc_references(&mut pp, &[kept(3, 1)]).unwrap();
    let list = pp.ref_pic_list;
    assert_eq!(list[..4], [2, 1, 3, 0xFF]);
    // Every picture of the set lost, and none of them read.
    let pp = build_hevc_pic_params(&info, &[], 0, 4, 1).unwrap();
    let (list, before) = (pp.ref_pic_list, pp.ref_pic_set_st_curr_before);
    assert_eq!((list, before), ([0xFF; 15], [0xFF; 8]));
}

#[test]
fn hevc_ref_pic_list_names_pictures_kept_for_later_frames() {
    // Three temporal layers: picture 3 predicts from 2 and only keeps 0, which 4 then
    // predicts from. A driver that saw 0 leave the list may have dropped its motion vectors.
    let clip = crate::mp4::read(crate::latency_bench::HEVC_CLIP).expect("bundled HEVC clip");
    let mut parser = crate::native_decode::HevcParser::new();
    let idr = parser.parse_access_unit(&clip.samples[0]).unwrap();
    let predicted = parser.parse_access_unit(&clip.samples[1]).unwrap();
    let picture = |poc: i32, references: &[(i32, bool)]| {
        let mut info = predicted.clone();
        info.poc = poc;
        let set = &mut info.short_term_ref_pic_set;
        set.delta_poc_s0 = references.iter().map(|&(held, _)| held - poc).collect();
        set.used_by_curr_pic_s0 = references.iter().map(|&(_, used)| used).collect();
        set.delta_poc_s1.clear();
        set.used_by_curr_pic_s1.clear();
        info
    };
    let mut dpb = HevcPocDpb::new(4);
    let anchor = dpb.apply(&idr, &[]).unwrap();
    let mut decode = |info: &HevcPictureInfo| {
        let refs = dpb.resolve(info).unwrap();
        let slot = dpb.apply(info, &refs).unwrap();
        let mut pp = build_hevc_pic_params(info, &refs, slot, dpb.capacity(), 1).unwrap();
        let kept = dpb.kept_unused(slot, &refs);
        list_kept_hevc_references(&mut pp, &kept).unwrap();
        (slot, pp)
    };
    let base = idr.poc;
    let (middle, _) = decode(&picture(base + 2, &[(base, true)]));
    let (top, pp) = decode(&picture(base + 3, &[(base + 2, true), (base, false)]));
    let (list, pocs, before) = (
        pp.ref_pic_list,
        pp.pic_order_cnt_val_list,
        pp.ref_pic_set_st_curr_before,
    );
    assert_eq!(list[0], middle as u8, "the used reference stays first");
    assert_eq!(list[1], anchor as u8, "the kept picture is listed");
    assert_eq!(list[2..], [0xFF; 13], "the current picture is not");
    assert_eq!(pocs[..2], [base + 2, base]);
    assert_eq!(before, [0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    assert!(![middle, anchor].contains(&top));
    let (_, pp) = decode(&picture(base + 4, &[(base, true)]));
    let list = pp.ref_pic_list;
    assert_eq!(list[0], anchor as u8);
    assert_eq!(list[1..], [0xFF; 14], "dropped pictures leave the list");
}

#[test]
fn hevc_range_extensions_reach_the_driver_in_the_sdk_layout() {
    use crate::native_decode::types::{HevcPpsRangeExtension, HevcSpsRangeExtension};
    let (_, info) = hevc_clip_pictures().swap_remove(0);
    let mut params = info.params.clone();
    params.chroma_format_idc = 3;
    params.range_extension = Some(HevcSpsRangeExtension {
        transform_skip_rotation_enabled_flag: true,
        transform_skip_context_enabled_flag: false,
        implicit_rdpcm_enabled_flag: true,
        explicit_rdpcm_enabled_flag: false,
        extended_precision_processing_flag: false,
        intra_smoothing_disabled_flag: true,
        high_precision_offsets_enabled_flag: false,
        persistent_rice_adaptation_enabled_flag: true,
        cabac_bypass_alignment_enabled_flag: true,
    });
    params.pps_range_extension = Some(HevcPpsRangeExtension {
        log2_max_transform_skip_block_size_minus2: 3,
        cross_component_prediction_enabled_flag: true,
        chroma_qp_offset_list_enabled_flag: true,
        diff_cu_chroma_qp_offset_depth: 1,
        chroma_qp_offset_list_len_minus1: 1,
        cb_qp_offset_list: [-12, 12, 7, 7, 7, 7],
        cr_qp_offset_list: [5, -5, 7, 7, 7, 7],
        log2_sao_offset_scale_luma: 2,
        log2_sao_offset_scale_chroma: 4,
    });
    let main = build_hevc_pic_params(&info, &[], 0, 4, 9).unwrap();
    let ext = build_hevc_range_ext(main, &params).unwrap();
    // SAFETY: a packed structure of plain integers has no padding.
    let bytes = unsafe { std::mem::transmute::<PicParamsHevcRangeExt, [u8; 253]>(ext) };
    // SAFETY: as above.
    let main = unsafe { std::mem::transmute::<PicParamsHevc, [u8; 232]>(main) };
    assert_eq!(bytes[..232], main);
    let flags: u16 = 1 | 1 << 2 | 1 << 5 | 1 << 6 | 1 << 8 | 1 << 9 | 1 << 10;
    assert_eq!(bytes[232..234], flags.to_le_bytes());
    assert_eq!(bytes[234..238], [1, 2, 4, 3]);
    assert_eq!(bytes[238..244], [-12i8 as u8, 12, 0, 0, 0, 0]);
    assert_eq!(bytes[244..250], [5, -5i8 as u8, 0, 0, 0, 0]);
    assert_eq!(bytes[250..], [1, 0, 0]);

    refuse_untold_hevc_tools(&params).unwrap();
    params.chroma_format_idc = 1;
    assert!(
        refuse_untold_hevc_tools(&params).is_err(),
        "4:2:0 profiles have no such fields"
    );
    refuse_untold_hevc_tools(&info.params).unwrap();
}

#[test]
fn hevc_slice_packing_and_control_match_phase1_ranges() {
    let pictures = hevc_clip_pictures();
    let (au, info) = &pictures[0];
    let (packed, ranges) = pack_hevc_slices(au, info).unwrap();
    let control = build_hevc_slice_control(&ranges);
    assert_eq!(control.len(), info.slices.len());
    let mut expect_offset = 0u32;
    for (slice, entry) in info.slices.iter().zip(&control) {
        let (location, bytes, bad) = (
            entry.bs_nal_unit_data_location,
            entry.slice_bytes_in_buffer,
            entry.w_bad_slice_chopping,
        );
        assert_eq!(location, expect_offset);
        assert_eq!(
            bytes,
            (3 + (slice.nal_range.end - slice.nal_range.start)) as u32
        );
        assert_eq!(bad, 0);
        let at = location as usize;
        assert_eq!(
            &packed[at..at + 3],
            &[0, 0, 1],
            "3-byte start code per slice (dxva2_hevc.c)"
        );
        assert_eq!(
            &packed[at + 3..at + bytes as usize],
            &au[slice.nal_range.clone()],
            "packed bytes are the Phase-1 NAL range verbatim"
        );
        expect_offset += bytes;
    }
    assert_eq!(packed.len() as u32, expect_offset);
}

#[test]
fn hevc_qmatrix_mirrors_the_active_scaling_lists() {
    let pictures = hevc_clip_pictures();
    let params = &pictures[0].1.params;
    let qm = build_hevc_qmatrix(params).unwrap();
    let default_lists;
    let lists = if params.pps_scaling_list_data_present_flag {
        &params.pps_scaling_lists
    } else if params.scaling_list_data_present_flag {
        &params.scaling_lists
    } else {
        default_lists = hevc_default_scaling_lists();
        &default_lists
    };
    assert_eq!(qm.uc_scaling_lists0, lists.scaling_list_4x4);
    assert_eq!(qm.uc_scaling_lists1, lists.scaling_list_8x8);
    assert_eq!(qm.uc_scaling_lists2, lists.scaling_list_16x16);
    assert_eq!(qm.uc_scaling_lists3[0], lists.scaling_list_32x32[0]);
    assert_eq!(qm.uc_scaling_lists3[1], lists.scaling_list_32x32[3]);
    assert_eq!(
        qm.uc_scaling_list_dc_coef_size_id2[0],
        (i32::from(lists.scaling_list_dc_coef_minus8_16x16[0]) + 8) as u8
    );
    // DXVA 32x32 slot 1 is matrix 3 (FFmpeg's `sl_dc[1][i * 3]`), not matrix 1.
    assert_eq!(
        qm.uc_scaling_list_dc_coef_size_id3[0],
        (i32::from(lists.scaling_list_dc_coef_minus8_32x32[0]) + 8) as u8
    );
    assert_eq!(
        qm.uc_scaling_list_dc_coef_size_id3[1],
        (i32::from(lists.scaling_list_dc_coef_minus8_32x32[3]) + 8) as u8
    );
    assert_eq!(hevc_uses_qmatrix(params), params.scaling_list_enabled_flag);
}

#[test]
fn hevc_qmatrix_fills_the_spec_defaults_when_no_scaling_data_is_present() {
    // scaling_list_enabled with neither SPS nor PPS data: the active lists are
    // HEVC Table 7-5/7-6 defaults, never the parser's all-zero placeholder.
    let pictures = hevc_clip_pictures();
    let mut params = pictures[0].1.params.clone();
    params.scaling_list_enabled_flag = true;
    params.scaling_list_data_present_flag = false;
    params.scaling_lists = HevcScalingLists::default();
    params.pps_scaling_list_data_present_flag = false;
    params.pps_scaling_lists = HevcScalingLists::default();
    let qm = build_hevc_qmatrix(&params).unwrap();
    assert_eq!(qm.uc_scaling_lists0[0], [16; 16]);
    assert_eq!(qm.uc_scaling_lists1[0], HEVC_DEFAULT_SCALING_LIST_INTRA);
    assert_eq!(qm.uc_scaling_lists1[3], HEVC_DEFAULT_SCALING_LIST_INTER);
    assert_eq!(qm.uc_scaling_lists2[0], HEVC_DEFAULT_SCALING_LIST_INTRA);
    assert_eq!(qm.uc_scaling_lists2[5], HEVC_DEFAULT_SCALING_LIST_INTER);
    assert_eq!(qm.uc_scaling_lists3[0], HEVC_DEFAULT_SCALING_LIST_INTRA);
    assert_eq!(qm.uc_scaling_lists3[1], HEVC_DEFAULT_SCALING_LIST_INTER);
    assert_eq!(
        qm.uc_scaling_list_dc_coef_size_id2, [16; 6],
        "default DC coefficient is 16 (minus8 = 8)"
    );
    assert_eq!(qm.uc_scaling_list_dc_coef_size_id3, [16; 2]);
    assert!(
        qm.uc_scaling_lists1.iter().all(|list| list != &[0; 64]),
        "no zero scaling list is ever submitted"
    );
}

#[test]
fn hevc_pic_params_refuse_slots_outside_the_dpb_and_sentinels() {
    let dpb = crate::native_decode::HevcPocDpb::new(4);
    let pictures = hevc_clip_pictures();
    let info = &pictures[0].1;
    assert!(
        matches!(
            build_hevc_pic_params(info, &[], 4, dpb.capacity(), 1),
            Err(D3d12DecodeError::BadParams(reason)) if reason.contains("current slot")
        ),
        "CurrPic >= dpb_capacity would index past the texture array"
    );
    assert!(matches!(
        hevc_pic_entry(0x7F, false),
        Err(D3d12DecodeError::BadParams(_))
    ));
    assert!(matches!(
        hevc_pic_entry(0xFF, true),
        Err(D3d12DecodeError::BadParams(_))
    ));
    assert_eq!(hevc_pic_entry(0x7E, true).unwrap(), 0xFE);
    assert_eq!(hevc_pic_entry(0, false).unwrap(), 0x00);
}

#[test]
fn hevc_slice_header_rps_without_its_dxva_fields_is_refused() {
    let pictures = hevc_clip_pictures();
    let (_, info) = &pictures[1];
    let mut info = info.clone();
    info.is_idr = false;
    info.short_term_ref_pic_set_sps_flag = false;
    let dpb = crate::native_decode::HevcPocDpb::new(4);
    // AU1 as parsed builds (its fields are pinned in the mirror test
    // above); removing either field — or overflowing its DXVA width —
    // refuses visibly instead of submitting unparsable bits.
    let mut missing_bits = info.clone();
    missing_bits.slice_rps_bit_length = None;
    assert!(
        matches!(
            build_hevc_pic_params(&missing_bits, &[], 0, dpb.capacity(), 1),
            Err(D3d12DecodeError::BadParams(reason)) if reason.contains("RPS bit length")
        ),
        "a slice-header RPS with no bit length refuses"
    );
    let mut zero_bits = info.clone();
    zero_bits.slice_rps_bit_length = Some(0);
    assert!(
        matches!(
            build_hevc_pic_params(&zero_bits, &[], 0, dpb.capacity(), 1),
            Err(D3d12DecodeError::BadParams(reason)) if reason.contains("RPS bit length")
        ),
        "zero signalled bits is the missing case, never a submission"
    );
    let mut wide_bits = info.clone();
    wide_bits.slice_rps_bit_length = Some(u32::from(u16::MAX) + 1);
    assert!(
        matches!(
            build_hevc_pic_params(&wide_bits, &[], 0, dpb.capacity(), 1),
            Err(D3d12DecodeError::BadParams(reason))
                if reason.contains("wNumBitsForShortTermRPSInSlice")
        ),
        "a bit length past the u16 DXVA field refuses"
    );
    // An inter-predicted slice RPS additionally needs the referenced
    // set's delta count; without it the build refuses (the one case
    // the parser leaves `None`), with it the count reaches DXVA.
    let refs = [PocRef {
        slot: 0,
        poc: 0,
        long_term: false,
    }];
    let mut predicted = info.clone();
    predicted
        .short_term_ref_pic_set
        .inter_ref_pic_set_prediction_flag = true;
    predicted.slice_rps_ref_delta_count = None;
    assert!(
        matches!(
            build_hevc_pic_params(&predicted, &refs, 1, dpb.capacity(), 1),
            Err(D3d12DecodeError::BadParams(reason))
                if reason.contains("ucNumDeltaPocsOfRefRpsIdx")
        ),
        "a predicted slice RPS with no referenced count refuses"
    );
    let mut predicted_wide = predicted.clone();
    predicted_wide.slice_rps_ref_delta_count = Some(256);
    assert!(
        matches!(
            build_hevc_pic_params(&predicted_wide, &refs, 1, dpb.capacity(), 1),
            Err(D3d12DecodeError::BadParams(reason))
                if reason.contains("ucNumDeltaPocsOfRefRpsIdx")
        ),
        "a referenced count past the u8 DXVA field refuses"
    );
    let mut predicted_ok = predicted;
    predicted_ok.slice_rps_ref_delta_count = Some(3);
    let pp = build_hevc_pic_params(&predicted_ok, &refs, 1, dpb.capacity(), 1).unwrap();
    let (ref_delta, bits) = (
        pp.uc_num_delta_pocs_of_ref_rps_idx,
        pp.w_num_bits_for_short_term_rps_in_slice,
    );
    assert_eq!(ref_delta, 3, "the referenced count reaches DXVA verbatim");
    assert_eq!(
        bits,
        u16::try_from(info.slice_rps_bit_length.expect("AU1 bits")).unwrap(),
        "the bit length reaches DXVA verbatim"
    );
}

#[test]
fn hevc_failed_build_leaves_the_poc_table_unchanged() {
    let pictures = hevc_clip_pictures();
    let (_, info) = &pictures[1];
    let mut info = info.clone();
    info.is_idr = false;
    info.short_term_ref_pic_set_sps_flag = false;
    // AU1 as parsed now builds; clearing its slice-RPS bit length is
    // the refusal this test exercises.
    info.slice_rps_bit_length = None;
    let mut dpb = HevcPocDpb::new(4);
    let capacity = dpb.capacity();
    let attempted = hevc_apply_committed(&mut dpb, &info, &[], |slot| {
        build_hevc_pic_params(&info, &[], slot, capacity, 1)
    });
    assert!(
        matches!(
            attempted,
            Err(D3d12DecodeError::BadParams(reason)) if reason.contains("RPS bit length")
        ),
        "the slice-header RPS build refuses"
    );
    assert!(
        dpb.is_empty() && dpb.slot_of(info.poc).is_none(),
        "the refused build commits nothing: no phantom entry for info.poc"
    );
    let (_, idr) = &pictures[0];
    let (slot, _) = hevc_apply_committed(&mut dpb, idr, &[], |slot| {
        build_hevc_pic_params(idr, &[], slot, capacity, 1)
    })
    .unwrap();
    assert_eq!(
        dpb.slot_of(idr.poc),
        Some(slot),
        "a buildable picture does commit its entry"
    );
}

/// Parses the bundled AV1 clip's access units with Phase 1's AV1 parser.
fn av1_clip_pictures() -> Vec<(Vec<u8>, Av1PictureInfo)> {
    let clip = crate::mp4::read(crate::latency_bench::AV1_CLIP).unwrap();
    let mut parser = crate::native_decode::Av1Parser::new();
    clip.samples
        .iter()
        .map(|au| {
            let info = parser
                .parse_access_unit(au)
                .unwrap_or_else(|e| panic!("AV1 AU parses: {e}"));
            (au.clone(), info)
        })
        .collect()
}

#[test]
fn av1_pic_params_mirror_the_clip_sequence_and_frame() {
    let pictures = av1_clip_pictures();
    let (_, info0) = &pictures[0];
    assert_eq!(info0.params.seq_profile, 0);
    assert_eq!(info0.params.bit_depth, 8);
    let mut mirror = Av1SlotMirror::new(9);
    let refs = mirror.reference_dpbs(&info0.frame);
    let slot = mirror.allocate(&info0.frame, &refs).unwrap();
    let sizes = vec![(0u32, 0u32); 9];
    let pp = build_av1_pic_params(info0, &mirror, &sizes, slot).unwrap();
    // Packed-struct fields are copied to locals before asserting (no references).
    let (
        width,
        height,
        max_width,
        max_height,
        tiles_cols,
        tiles_rows,
        coding,
        format,
        curr,
        map,
        status,
        qm_y,
    ) = (
        pp.width,
        pp.height,
        pp.max_width,
        pp.max_height,
        pp.tiles_cols,
        pp.tiles_rows,
        pp.coding,
        pp.format,
        pp.curr_pic_texture_index,
        pp.ref_frame_map_texture_index,
        pp.status_report_feedback_number,
        pp.quantization.qm_y,
    );
    assert_eq!(width, info0.frame.frame_width);
    assert_eq!(height, info0.frame.frame_height);
    assert_eq!(max_width, info0.params.max_frame_width);
    assert_eq!(max_height, info0.params.max_frame_height);
    assert_eq!(tiles_cols, info0.frame.tile_info.tile_cols as u8);
    assert_eq!(tiles_rows, info0.frame.tile_info.tile_rows as u8);
    assert_eq!(coding & (1 << 26), 1 << 26, "reference_frame_update");
    assert_eq!(
        coding & (1 << 9),
        (1 << 9) * u32::from(info0.params.enable_cdef)
    );
    assert_eq!(
        coding & (1 << 10),
        (1 << 10) * u32::from(info0.params.enable_restoration)
    );
    assert_eq!(format & 0b11, 0, "AU0 is a key frame");
    assert_eq!(
        format & (1 << 4),
        (1 << 4) * u8::from(info0.params.chroma_subsampling_x)
    );
    assert_eq!(
        format & (1 << 5),
        (1 << 5) * u8::from(info0.params.chroma_subsampling_y)
    );
    assert_eq!(curr, slot as u8);
    assert_eq!(map, [0xFF; 8], "no AV1 slot has been refreshed yet");
    assert_eq!(status, 0, "status reporting stays off (FFmpeg leaves it 0)");
    assert_eq!(
        qm_y,
        if info0.frame.using_qmatrix {
            info0.frame.qm_y as u8
        } else {
            0xFF
        }
    );
    for entry in &pp.frame_refs {
        let entry = *entry;
        assert_eq!(entry.index, 0xFF, "a key frame names no reference picture");
        assert_eq!((entry.width, entry.height), (0, 0));
    }

    // Refresh the key frame's slots, then map an inter picture's references.
    mirror.apply_refresh(&info0.frame, slot);
    let (_, info1) = &pictures[1];
    let refs1 = mirror.reference_dpbs(&info1.frame);
    let slot1 = mirror.allocate(&info1.frame, &refs1).unwrap();
    let mut sizes = vec![(0u32, 0u32); 9];
    sizes[slot] = (info0.frame.frame_width, info0.frame.frame_height);
    let pp1 = build_av1_pic_params(info1, &mirror, &sizes, slot1).unwrap();
    let map1 = pp1.ref_frame_map_texture_index;
    assert_eq!(map1, mirror_refreshed_slots(&mirror));
    for name in 0..7 {
        let av1_slot = info1.frame.ref_frame_indices[name] as usize;
        let entry = pp1.frame_refs[name];
        match mirror.dpb_of(av1_slot) {
            Some(dpb) => {
                // Packed fields are copied to locals first (no unaligned refs).
                let (entry_index, entry_width, entry_height) =
                    (entry.index, entry.width, entry.height);
                assert_eq!(entry_index, av1_slot as u8);
                assert_eq!(entry_width, sizes[dpb].0);
                assert_eq!(entry_height, sizes[dpb].1);
            }
            None => {
                assert_eq!(entry.index, 0xFF, "an unrefreshed slot reads 0xFF");
                assert_eq!((entry.width, entry.height), (0, 0));
            }
        }
        let gm_type = info1.frame.global_motion.gm_type[1 + name] as u8;
        assert_eq!(
            entry.global_motion_flags & 0b110,
            (gm_type & 0b11) << 1,
            "the current frame's gm type is carried verbatim"
        );
    }
    let _ = info1;
}

#[test]
fn av1_pictures_may_be_smaller_than_the_sequence_allows_but_not_larger() {
    let (_, mut info) = av1_clip_pictures().swap_remove(0);
    let (width, height) = (info.params.max_frame_width, info.params.max_frame_height);
    let mirror = Av1SlotMirror::new(9);
    let mut sizes = |upscaled, frame_width, frame_height| {
        info.frame.upscaled_width = upscaled;
        info.frame.frame_width = frame_width;
        info.frame.frame_height = frame_height;
        build_av1_pic_params(&info, &mirror, &[(0, 0); 9], 0)
            .map(|pp| ((pp.width, pp.height), (pp.max_width, pp.max_height)))
    };
    let largest = (width, height);
    let half = (width / 2, height / 2);
    assert_eq!(sizes(half.0, half.0, half.1).unwrap(), (half, largest));
    // Superres codes half the width and the driver gets the whole.
    assert_eq!(sizes(width, half.0, height).unwrap(), (largest, largest));
    for (wide, high) in [(width + 1, height), (width, height + 1)] {
        assert!(matches!(
            sizes(wide, wide, high),
            Err(D3d12DecodeError::BadParams(reason)) if reason.contains("larger")
        ));
    }
}

/// The expected values are FFmpeg's `get_shear_params_valid` for the same matrices.
#[test]
fn av1_global_motion_the_warp_filter_cannot_follow_is_marked_invalid() {
    const ONE: i32 = 1 << 16;
    for (matrix, valid) in [
        ([0, 0, ONE, 0, 0, ONE], true),
        ([0, 0, 66_000, 500, -500, 66_000], true),
        ([0, 0, ONE, 9_280, 0, ONE], true),
        ([0, 0, ONE, 9_408, 0, ONE], false),
        ([0, 0, ONE, 0, 16_000, ONE], true),
        ([0, 0, ONE, 0, 16_384, ONE], false),
        ([0, 0, ONE, 8_000, -8_191, ONE], true),
        ([0, 0, 81_920, 0, 0, ONE], false),
        ([0, 0, 0, 0, 0, ONE], false),
        ([0, 0, i32::MAX, i32::MIN, i32::MIN, i32::MAX], false),
    ] {
        assert_eq!(
            Av1GlobalMotionInfo::warp_valid(&matrix),
            valid,
            "{matrix:?}"
        );
    }

    let (_, mut info) = av1_clip_pictures().swap_remove(1);
    let last = 1;
    let mut flags = |gm_type, matrix| {
        info.frame.global_motion.gm_type[last] = gm_type;
        info.frame.global_motion.gm_params[last] = matrix;
        let mirror = Av1SlotMirror::new(9);
        let pp = build_av1_pic_params(&info, &mirror, &[(0, 0); 9], 0).unwrap();
        pp.frame_refs[0].global_motion_flags
    };
    let turn = |sine| [0, 0, ONE, sine, -sine, ONE];
    assert_eq!(flags(2, turn(500)), 0b100);
    assert_eq!(flags(2, turn(9_408)), 0b101, "too strong a turn");
    assert_eq!(flags(0, turn(0)), 1, "no motion");
}

/// The `RefFrameMapTextureIndex` table for the mirror's current state.
fn mirror_refreshed_slots(mirror: &Av1SlotMirror) -> [u8; 8] {
    std::array::from_fn(|slot| mirror.dpb_of(slot).map_or(0xFF, |dpb| dpb as u8))
}

#[test]
fn av1_tile_packing_addresses_every_tile() {
    let pictures = av1_clip_pictures();
    let mut tiles = Vec::new();
    for (au, info) in &pictures {
        if info.frame.show_existing_frame {
            continue;
        }
        let packed = pack_av1_tiles(au, info).unwrap();
        tiles.push(DxvaTileAv1::default());
        let previous = tiles.as_ptr();
        let capacity = tiles.capacity();
        assert_eq!(
            plan_av1_tiles(au, info, &mut tiles).unwrap(),
            packed.packed.len()
        );
        assert_eq!(tiles.len(), packed.tiles.len());
        if tiles.len() <= capacity {
            assert_eq!(previous, tiles.as_ptr(), "reuse the existing tile array");
        }
        let expected: Vec<u8> = info
            .tile_groups
            .iter()
            .flat_map(|group| au[group.obu_range.clone()].iter().copied())
            .collect();
        assert_eq!(
            packed.packed, expected,
            "tile-group data concatenated in AU order"
        );
        assert_eq!(
            packed.tiles.len() as u32,
            info.frame.tile_info.tile_cols * info.frame.tile_info.tile_rows
        );
        for (tile, entry) in info
            .tile_groups
            .iter()
            .flat_map(|group| group.tiles.iter())
            .zip(&tiles)
        {
            let entry = *entry;
            let at = entry.data_offset as usize;
            let end = at + entry.data_size as usize;
            assert_eq!(
                &packed.packed[at..end],
                &au[tile.range.clone()],
                "each tile entry addresses its tile data"
            );
            assert_eq!(u32::from(entry.row), tile.tile_row);
            assert_eq!(u32::from(entry.column), tile.tile_col);
            assert_eq!(entry.anchor_frame, 0xFF);
        }
    }
}

#[test]
fn av1_tile_planning_rejects_reversed_ranges_and_reuses_scratch_after_error() {
    let (au, mut info) = av1_clip_pictures().remove(0);
    let mut tiles = Vec::new();
    let range = &mut info.tile_groups[0].tiles[0].range;
    let valid = range.clone();
    std::mem::swap(&mut range.start, &mut range.end);
    assert!(matches!(
        plan_av1_tiles(&au, &info, &mut tiles),
        Err(D3d12DecodeError::BadParams(_))
    ));
    info.tile_groups[0].tiles[0].range = valid;
    plan_av1_tiles(&au, &info, &mut tiles).unwrap();
    assert_eq!(
        tiles.len(),
        info.tile_groups
            .iter()
            .map(|g| g.tiles.len())
            .sum::<usize>()
    );
}

#[test]
fn av1_open_refuses_unrepresentable_sequences() {
    let pictures = av1_clip_pictures();
    let params = &pictures[0].1.params;
    assert!(av1_capacity(params).is_ok(), "the bundled clip opens");
    // Profile 1 at 4:2:0 (the bundled params' subsampling) is not a pairing
    // this session presents: it refuses. Profile 1 at 4:4:4 opens packed.
    let mut profile1_420 = params.clone();
    profile1_420.seq_profile = 1;
    assert!(matches!(
        av1_capacity(&profile1_420),
        Err(D3d12DecodeError::BadParams(reason)) if reason.contains("seq_profile")
    ));
    for depth in [8u32, 10] {
        let mut profile1_444 = params.clone();
        profile1_444.seq_profile = 1;
        profile1_444.chroma_subsampling_x = false;
        profile1_444.chroma_subsampling_y = false;
        profile1_444.bit_depth = depth;
        assert!(
            av1_capacity(&profile1_444).is_ok(),
            "AV1 Profile 1 packed 4:4:4 at {depth} bits opens (AYUV/Y410)"
        );
    }
    let mut profile0_444 = params.clone();
    profile0_444.chroma_subsampling_x = false;
    profile0_444.chroma_subsampling_y = false;
    assert!(
        av1_capacity(&profile0_444).is_err(),
        "AV1 Profile 0 at 4:4:4 refuses (no such profile pairing)"
    );
    let mut subsampled_422 = params.clone();
    subsampled_422.seq_profile = 1;
    subsampled_422.chroma_subsampling_x = true;
    subsampled_422.chroma_subsampling_y = false;
    assert!(
        av1_capacity(&subsampled_422).is_err(),
        "AV1 4:2:2 refuses (packed 4:4:4 only)"
    );
    let mut ten_bit = params.clone();
    ten_bit.bit_depth = 10;
    assert!(
        av1_capacity(&ten_bit).is_ok(),
        "10-bit Profile 0 (P010) opens"
    );
    let mut twelve_bit = params.clone();
    twelve_bit.bit_depth = 12;
    assert!(
        matches!(
            av1_capacity(&twelve_bit),
            Err(D3d12DecodeError::BadParams(_))
        ),
        "12-bit AV1 refuses visibly"
    );
    let mut frame_ids = params.clone();
    frame_ids.frame_id_numbers_present_flag = true;
    assert!(matches!(
        av1_capacity(&frame_ids),
        Err(D3d12DecodeError::BadParams(reason)) if reason.contains("frame_id")
    ));
    let mut mono = params.clone();
    mono.mono_chrome = true;
    assert!(av1_capacity(&mono).is_err());
}

#[test]
fn av1_picture_shapes_refuse_visibly() {
    let pictures = av1_clip_pictures();
    let (_, info) = &pictures[0];
    let mirror = Av1SlotMirror::new(9);
    let sizes = vec![(0u32, 0u32); 9];
    let slot = mirror.allocate(&info.frame, &[]).unwrap();
    let mut show_existing = info.clone();
    show_existing.frame.show_existing_frame = true;
    assert!(matches!(
        build_av1_pic_params(&show_existing, &mirror, &sizes, slot),
        Err(D3d12DecodeError::BadParams(reason)) if reason.contains("show_existing_frame")
    ));
    // Film-grain pictures build (their block is filled and pinned in
    // `av1_film_grain_block_mirrors_the_frame_fields` below).
    let mut grain = info.clone();
    grain.frame.film_grain.apply_grain = true;
    assert!(
        build_av1_pic_params(&grain, &mirror, &sizes, slot).is_ok(),
        "an apply_grain picture builds its DXVA film-grain block"
    );
    assert!(matches!(
        build_av1_pic_params(info, &mirror, &sizes, 9),
        Err(D3d12DecodeError::BadParams(reason)) if reason.contains("current DPB slot")
    ));
}

#[test]
fn av1_film_grain_block_mirrors_the_frame_fields() {
    let pictures = av1_clip_pictures();
    let (_, info) = &pictures[0];
    let mirror = Av1SlotMirror::new(9);
    let sizes = vec![(0u32, 0u32); 9];
    let slot = mirror.allocate(&info.frame, &[]).unwrap();

    // No grain: the block stays zeroed (the clip's AU0 shape).
    let pp = build_av1_pic_params(info, &mirror, &sizes, slot).unwrap();
    let plain = pp.film_grain;
    let (plain_flags, plain_seed, plain_num_y) =
        (plain.control_flags, plain.grain_seed, plain.num_y_points);
    assert_eq!(plain_flags, 0, "no grain, no flags");
    assert_eq!(plain_seed, 0);
    assert_eq!(plain_num_y, 0);

    // Full grain: every DXVA field mirrors the frame fields (FFmpeg's
    // dxva2_av1.c mapping), packed `dxva.h` bit order in ControlFlags.
    let mut grain = info.clone();
    grain.params.matrix_coefficients = 0; // identity (RGB)
    let g = &mut grain.frame.film_grain;
    g.apply_grain = true;
    g.update_grain = true;
    g.chroma_scaling_from_luma = true;
    g.overlap_flag = true;
    g.clip_to_restricted_range = false;
    g.grain_scaling_minus_8 = 2;
    g.ar_coeff_lag = 3;
    g.ar_coeff_shift_minus_6 = 1;
    g.grain_scale_shift = 2;
    g.grain_seed = 0x1234;
    g.num_y_points = 2;
    g.point_y_value[0] = 10;
    g.point_y_scaling[0] = 20;
    g.point_y_value[1] = 30;
    g.point_y_scaling[1] = 40;
    g.num_cb_points = 1;
    g.point_cb_value[0] = 50;
    g.point_cb_scaling[0] = 60;
    g.num_cr_points = 0;
    for (index, value) in g.ar_coeffs_y_plus_128.iter_mut().enumerate() {
        *value = index as u8;
    }
    for (index, value) in g.ar_coeffs_cb_plus_128.iter_mut().enumerate() {
        *value = 100 + index as u8;
    }
    for (index, value) in g.ar_coeffs_cr_plus_128.iter_mut().enumerate() {
        *value = 200 - index as u8;
    }
    g.cb_mult = 7;
    g.cb_luma_mult = 8;
    g.cr_mult = 9;
    g.cr_luma_mult = 10;
    g.cb_offset = 200;
    g.cr_offset = 255;
    let pp = build_av1_pic_params(&grain, &mirror, &sizes, slot).unwrap();
    let fg = pp.film_grain;
    // Packed-struct fields are copied to locals before asserting.
    let (
        flags,
        seed,
        num_y,
        num_cb,
        num_cr,
        points_y,
        points_cb,
        ar_y,
        ar_cb,
        ar_cr,
        mults,
        offsets,
        reserved,
    ) = (
        fg.control_flags,
        fg.grain_seed,
        fg.num_y_points,
        fg.num_cb_points,
        fg.num_cr_points,
        fg.scaling_points_y,
        fg.scaling_points_cb,
        fg.ar_coeffs_y,
        fg.ar_coeffs_cb,
        fg.ar_coeffs_cr,
        (fg.cb_mult, fg.cb_luma_mult, fg.cr_mult, fg.cr_luma_mult),
        (fg.cb_offset, fg.cr_offset),
        fg.reserved8_bits,
    );
    assert_eq!(flags & 1, 1, "apply_grain bit 0");
    assert_eq!((flags >> 1) & 0b11, 2, "scaling_shift_minus8 bits 1..2");
    assert_eq!((flags >> 3) & 1, 1, "chroma_scaling_from_luma bit 3");
    assert_eq!((flags >> 4) & 0b11, 3, "ar_coeff_lag bits 4..5");
    assert_eq!((flags >> 6) & 0b11, 1, "ar_coeff_shift_minus6 bits 6..7");
    assert_eq!((flags >> 8) & 0b11, 2, "grain_scale_shift bits 8..9");
    assert_eq!((flags >> 10) & 1, 1, "overlap_flag bit 10");
    assert_eq!((flags >> 11) & 1, 0, "clip_to_restricted_range bit 11");
    assert_eq!(
        (flags >> 12) & 1,
        1,
        "matrix_coeff_is_identity bit 12 (matrix_coefficients == 0)"
    );
    assert_eq!(flags >> 13, 0, "reserved bits stay zero");
    assert_eq!(seed, 0x1234);
    assert_eq!((num_y, num_cb, num_cr), (2, 1, 0));
    assert_eq!(points_y[0], [10, 20], "value/scaling pairs in raster order");
    assert_eq!(points_y[1], [30, 40]);
    assert_eq!(points_y[2], [0, 0], "unused points stay zeroed");
    assert_eq!(points_cb[0], [50, 60]);
    assert_eq!(
        ar_y,
        (0..24u8).collect::<Vec<_>>().as_slice(),
        "y coeffs are the +128 bytes verbatim"
    );
    assert_eq!(ar_cb[0], 100);
    assert_eq!(ar_cb[24], 124);
    assert_eq!(ar_cr[0], 200);
    assert_eq!(ar_cr[24], 176);
    assert_eq!(mults, (7, 8, 9, 10));
    assert_eq!(offsets, (200, 255));
    assert_eq!(reserved, 0);

    // Non-identity matrix coefficients clear the identity bit.
    let mut non_rgb = grain.clone();
    non_rgb.params.matrix_coefficients = 9; // Bt2020Ncl
    let pp = build_av1_pic_params(&non_rgb, &mirror, &sizes, slot).unwrap();
    assert_eq!(
        (pp.film_grain.control_flags >> 12) & 1,
        0,
        "matrix_coefficients != 0 clears matrix_coeff_is_identity"
    );

    // Values past their DXVA fields refuse naming the field.
    let mut too_many = grain.clone();
    too_many.frame.film_grain.num_y_points = 15;
    assert!(matches!(
        build_av1_pic_params(&too_many, &mirror, &sizes, slot),
        Err(D3d12DecodeError::BadParams(reason)) if reason.contains("num_y_points>14")
    ));
    let mut wide_shift = grain.clone();
    wide_shift.frame.film_grain.grain_scaling_minus_8 = 4;
    assert!(matches!(
        build_av1_pic_params(&wide_shift, &mirror, &sizes, slot),
        Err(D3d12DecodeError::BadParams(reason))
            if reason.contains("grain_scaling_minus_8")
    ));
}

#[test]
fn av1_show_existing_resolution_names_the_shown_slot_and_never_mutates() {
    let pictures = av1_clip_pictures();
    let (_, key) = &pictures[0];
    let mut mirror = Av1SlotMirror::new(9);
    let mut show_existing = pictures[1].1.clone();
    show_existing.frame.show_existing_frame = true;
    show_existing.frame.frame_to_show_map_idx = 0;
    assert!(matches!(
        mirror.resolve_show_existing(&show_existing.frame),
        Err(crate::native_decode::vk_decode_av1::VkAv1DecodeError::MissingReference)
    ));
    let dpb0 = mirror.allocate(&key.frame, &[]).unwrap();
    mirror.apply_refresh(&key.frame, dpb0);
    let before: Vec<Option<usize>> = (0..8).map(|slot| mirror.dpb_of(slot)).collect();
    assert_eq!(
        mirror.resolve_show_existing(&show_existing.frame),
        Ok(dpb0),
        "the shown slot resolves to its refreshed DPB image"
    );
    show_existing.frame.frame_to_show_map_idx = 8;
    assert!(matches!(
        mirror.resolve_show_existing(&show_existing.frame),
        Err(crate::native_decode::vk_decode_av1::VkAv1DecodeError::MissingReference)
    ));
    let after: Vec<Option<usize>> = (0..8).map(|slot| mirror.dpb_of(slot)).collect();
    assert_eq!(after, before, "resolution never mutates the mirror");
}

#[test]
fn av1_restoration_unit_sizes_are_log2_for_dxva() {
    let pictures = av1_clip_pictures();
    let (_, info) = &pictures[0];
    let mirror = Av1SlotMirror::new(9);
    let sizes = vec![(0u32, 0u32); 9];
    let slot = mirror.allocate(&info.frame, &[]).unwrap();
    let mut with_lr = info.clone();
    with_lr.frame.loop_restoration.uses_lr = true;
    with_lr.frame.loop_restoration.loop_restoration_size = [64, 128, 256];
    let pp = build_av1_pic_params(&with_lr, &mirror, &sizes, slot).unwrap();
    let log2_sizes: [u16; 3] = pp.loop_filter.log2_restoration_unit_size;
    assert_eq!(
        log2_sizes,
        [6, 7, 8],
        "sample sizes 64/128/256 carried as log2 for DXVA"
    );
    let mut bad = with_lr.clone();
    bad.frame.loop_restoration.loop_restoration_size = [64, 96, 256];
    assert!(
        matches!(
            build_av1_pic_params(&bad, &mirror, &sizes, slot),
            Err(D3d12DecodeError::BadParams(reason)) if reason.contains("power of two")
        ),
        "a non-power-of-two restoration size refuses visibly (no log2 exists)"
    );
    let mut no_lr = info.clone();
    no_lr.frame.loop_restoration.uses_lr = false;
    no_lr.frame.loop_restoration.loop_restoration_size = [64, 128, 256];
    let pp = build_av1_pic_params(&no_lr, &mirror, &sizes, slot).unwrap();
    let log2_sizes: [u16; 3] = pp.loop_filter.log2_restoration_unit_size;
    assert_eq!(
        log2_sizes, [8; 3],
        "no loop restoration keeps the DXVA default"
    );
}

#[test]
fn av1_poison_recovery_is_key_frames_only() {
    let pictures = av1_clip_pictures();
    let mut frame = pictures[0].1.frame.clone();
    frame.frame_type = Av1FrameType::KeyFrame;
    frame.refresh_frame_flags = 0xFF;
    assert!(
        frame.is_recovery_point(),
        "a key frame is the poison recovery point"
    );
    frame.show_frame = false;
    frame.refresh_frame_flags = 1 << 2;
    assert!(!frame.is_recovery_point(), "hidden key leaves stale slots");
    frame.refresh_frame_flags = 0xff;
    assert!(frame.is_recovery_point());
    frame.show_existing_frame = true;
    assert!(!frame.is_recovery_point(), "replay depends on the old slot");
    frame.show_existing_frame = false;
    frame.frame_type = Av1FrameType::InterFrame;
    assert!(
        !frame.is_recovery_point(),
        "an inter frame refreshing every slot still predicts from the holed DPB \
         and must not clear poison"
    );
}

#[test]
fn decode_output_format_selects_nv12_or_p010_and_refuses_the_rest() {
    assert_eq!(
        decode_output_format(Codec::H264, 8, false).ok(),
        Some(103),
        "H.264 8-bit"
    );
    assert_eq!(
        decode_output_format(Codec::Hevc, 8, false).ok(),
        Some(103),
        "HEVC 8-bit"
    );
    assert_eq!(
        decode_output_format(Codec::Av1, 8, false).ok(),
        Some(103),
        "AV1 8-bit"
    );
    assert_eq!(
        decode_output_format(Codec::Hevc, 10, false).ok(),
        Some(104),
        "HEVC 10-bit"
    );
    assert_eq!(
        decode_output_format(Codec::Av1, 10, false).ok(),
        Some(104),
        "AV1 10-bit"
    );
    // Packed 4:4:4: AYUV at 8 bits, Y410 at 10 bits, HEVC and AV1 Profile 1 only.
    assert_eq!(
        decode_output_format(Codec::Hevc, 8, true).ok(),
        Some(100),
        "HEVC packed 4:4:4 8-bit is AYUV"
    );
    assert_eq!(
        decode_output_format(Codec::Av1, 8, true).ok(),
        Some(100),
        "AV1 Profile 1 8-bit is AYUV"
    );
    assert_eq!(
        decode_output_format(Codec::Hevc, 10, true).ok(),
        Some(101),
        "HEVC packed 4:4:4 10-bit is Y410"
    );
    assert_eq!(
        decode_output_format(Codec::Av1, 10, true).ok(),
        Some(101),
        "AV1 Profile 1 10-bit is Y410"
    );
    for (codec, depth, chroma444) in [
        (Codec::H264, 10, false),
        (Codec::Hevc, 12, false),
        (Codec::Av1, 12, false),
        (Codec::H264, 12, false),
        (Codec::Hevc, 9, false),
        (Codec::Av1, 0, false),
        (Codec::H264, 8, true),
        (Codec::H264, 10, true),
        (Codec::Hevc, 12, true),
        (Codec::Av1, 12, true),
        (Codec::Hevc, 16, true),
    ] {
        assert!(
            decode_output_format(codec, depth, chroma444).is_err(),
            "{codec:?} {depth}-bit 444={chroma444} refuses visibly (no downconvert)"
        );
    }
    assert_eq!(DECODE_FORMAT_NV12, 103);
    assert_eq!(DECODE_FORMAT_P010, 104);
    assert_eq!(DECODE_FORMAT_AYUV, 100);
    assert_eq!(DECODE_FORMAT_Y410, 101);
}

#[cfg(windows)]
#[test]
fn decode_profile_guid_mappings() {
    use windows::Win32::Media::MediaFoundation as mf;
    assert_eq!(
        decode_profile_guid(Codec::H264, 8, false),
        Some(mf::D3D12_VIDEO_DECODE_PROFILE_H264)
    );
    assert_eq!(
        decode_profile_guid(Codec::Hevc, 8, false),
        Some(mf::D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN)
    );
    assert_eq!(
        decode_profile_guid(Codec::Hevc, 10, false),
        Some(mf::D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN10)
    );
    assert_eq!(
        decode_profile_guid(Codec::H264, 10, false),
        None,
        "Phase 3 is 8-bit H.264 only"
    );
    assert_eq!(
        decode_profile_guid(Codec::Av1, 8, false),
        Some(mf::D3D12_VIDEO_DECODE_PROFILE_AV1_PROFILE0)
    );
    assert_eq!(
        decode_profile_guid(Codec::Av1, 10, false),
        Some(mf::D3D12_VIDEO_DECODE_PROFILE_AV1_PROFILE0),
        "10-bit Profile 0 keeps the PROFILE0 GUID (the heap carries P010)"
    );
    // Packed 4:4:4 GUIDs (windows crate const names verified against
    // d3d12video.h: HEVC_MAIN_444 / HEVC_MAIN10_444 / AV1_PROFILE1).
    assert_eq!(
        decode_profile_guid(Codec::Hevc, 8, true),
        Some(mf::D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN_444)
    );
    assert_eq!(
        decode_profile_guid(Codec::Hevc, 10, true),
        Some(mf::D3D12_VIDEO_DECODE_PROFILE_HEVC_MAIN10_444)
    );
    assert_eq!(
        decode_profile_guid(Codec::Av1, 8, true),
        Some(mf::D3D12_VIDEO_DECODE_PROFILE_AV1_PROFILE1)
    );
    assert_eq!(
        decode_profile_guid(Codec::Av1, 10, true),
        Some(mf::D3D12_VIDEO_DECODE_PROFILE_AV1_PROFILE1)
    );
    assert_eq!(
        decode_profile_guid(Codec::H264, 8, true),
        None,
        "no packed 4:4:4 H.264 D3D12VA profile is in scope"
    );
    assert_eq!(
        decode_profile_guid(Codec::Av1, 12, false),
        None,
        "12-bit AV1 refuses"
    );
    assert_eq!(
        decode_profile_guid(Codec::Hevc, 12, false),
        None,
        "12-bit HEVC refuses"
    );
    assert_eq!(
        decode_profile_guid(Codec::Hevc, 12, true),
        None,
        "12-bit 4:4:4 HEVC refuses (Y416 is out of scope)"
    );
    // The pure format values are the pinned DXGI enums' numbers.
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_AYUV, DXGI_FORMAT_NV12, DXGI_FORMAT_P010, DXGI_FORMAT_Y410,
    };
    assert_eq!(DECODE_FORMAT_NV12, DXGI_FORMAT_NV12.0 as u32);
    assert_eq!(DECODE_FORMAT_P010, DXGI_FORMAT_P010.0 as u32);
    assert_eq!(DECODE_FORMAT_AYUV, DXGI_FORMAT_AYUV.0 as u32);
    assert_eq!(DECODE_FORMAT_Y410, DXGI_FORMAT_Y410.0 as u32);
    assert_eq!(
        mf::D3D12_VIDEO_DECODE_CONFIGURATION_FLAG_HEIGHT_ALIGNMENT_MULTIPLE_32_REQUIRED.0,
        HEIGHT_ALIGNMENT_MULTIPLE_32_REQUIRED,
    );
    assert_eq!(
        mf::D3D12_VIDEO_DECODE_CONFIGURATION_FLAG_REFERENCE_ONLY_ALLOCATIONS_REQUIRED.0,
        REFERENCE_ONLY_ALLOCATIONS_REQUIRED,
        "the pure gate's flag value is the pinned windows crate's"
    );
}

#[cfg(windows)]
#[test]
fn av1_error_maps_slot_mirror_failures() {
    assert!(matches!(
        av1_error(VkAv1DecodeError::DpbExhausted),
        D3d12DecodeError::ReferenceEvicted
    ));
    assert!(matches!(
        av1_error(VkAv1DecodeError::MissingReference),
        D3d12DecodeError::MissingReference
    ));
    assert!(matches!(
        av1_error(VkAv1DecodeError::BadParams("why")),
        D3d12DecodeError::BadParams("why")
    ));
    assert!(matches!(
        av1_error(VkAv1DecodeError::ParameterChange("changed")),
        D3d12DecodeError::ParameterChange("changed")
    ));
    assert!(matches!(
        av1_error(VkAv1DecodeError::Unsupported("nope".into())),
        D3d12DecodeError::Unsupported(why) if why == "unsupported: nope"
    ));
}

#[test]
fn av1_reference_frame_update_bit_follows_refresh_frame_flags() {
    let pictures = av1_clip_pictures();
    let (_, info_key) = &pictures[0];
    let mut mirror = Av1SlotMirror::new(9);
    let slot_idx = mirror.allocate(&info_key.frame, &[]).unwrap();
    let sizes = vec![(0u32, 0u32); 9];
    let pp_refresh = build_av1_pic_params(info_key, &mirror, &sizes, slot_idx).unwrap();
    let coding_refresh = pp_refresh.coding;
    assert_ne!(
        coding_refresh & (1 << 26),
        0,
        "refresh_frame_flags != 0 sets bit 26 (reference_frame_update)"
    );

    let mut no_refresh = info_key.clone();
    no_refresh.frame.refresh_frame_flags = 0;
    let pp_no_refresh = build_av1_pic_params(&no_refresh, &mirror, &sizes, slot_idx).unwrap();
    let coding_no_refresh = pp_no_refresh.coding;
    assert_eq!(
        coding_no_refresh & (1 << 26),
        0,
        "refresh_frame_flags == 0 clears bit 26 (reference_frame_update)"
    );
    mirror.apply_refresh(&info_key.frame, slot_idx);
}

#[test]
fn h264_references_without_info_clone_matches_full_clone_lists() {
    let h264 = crate::mp4::read(crate::latency_bench::H264_CLIP)
        .expect("bundled H.264 clip")
        .samples;
    let mut parser = crate::native_decode::Parser::new();
    let idr = parser
        .parse_access_unit(Codec::H264, &h264[0])
        .expect("first H.264 AU parses");
    let p_pic = parser
        .parse_access_unit(Codec::H264, &h264[1])
        .expect("second H.264 AU parses");
    let mut dpb = Dpb::with_decode_slot(4, 16);
    let _ = dpb.apply_picture(&idr).unwrap();
    let _ = dpb.apply_picture(&p_pic).unwrap();

    let mut probe_b = p_pic.clone();
    probe_b.slice_type = SliceKind::B;
    probe_b.poc = 1;
    probe_b.frame_num = 2;
    assert!(h264_references(&dpb, &idr).is_empty());
    let expected_slots: Vec<usize> = {
        let mut full = probe_b.clone();
        let active = u8::try_from(dpb.capacity()).unwrap_or(u8::MAX);
        full.num_ref_idx_l0_active = active;
        full.num_ref_idx_l1_active = active;
        dpb.default_ref_lists_for(&full)
            .l0
            .into_iter()
            .map(|r| r.slot)
            .collect()
    };
    let got_slots: Vec<usize> = h264_references(&dpb, &probe_b)
        .into_iter()
        .map(|r| r.slot)
        .collect();
    assert_eq!(got_slots, expected_slots);
}

#[test]
fn zero_copy_slice_planners_match_pack_outputs() {
    let h264 = crate::mp4::read(crate::latency_bench::H264_CLIP)
        .expect("bundled H.264 clip")
        .samples;
    let mut h264_parser = crate::native_decode::Parser::new();
    let h264_info = h264_parser
        .parse_access_unit(Codec::H264, &h264[0])
        .expect("H.264 AU");
    let (expected_h264, expected_h264_ranges) = pack_h264_slices(&h264[0], &h264_info).unwrap();
    let mut h264_entries = vec![SliceH264Short::default(); h264_info.slices.len() + 1];
    let previous = h264_entries.as_ptr();
    let len_h264 = plan_h264_slices(&h264[0], &h264_info, &mut h264_entries).unwrap();
    assert_eq!(len_h264, expected_h264.len());
    assert_eq!(previous, h264_entries.as_ptr());
    let ranges_h264: Vec<_> = h264_entries
        .iter()
        .map(|s| (s.bs_nal_unit_data_location, s.slice_bytes_in_buffer))
        .collect();
    assert_eq!(ranges_h264, expected_h264_ranges);
    let mut buf_h264 = vec![0xAAu8; len_h264];
    assert_eq!(
        write_h264_slices_into(&h264[0], &h264_info, &mut buf_h264),
        len_h264
    );
    assert_eq!(buf_h264, expected_h264);

    let hevc = crate::mp4::read(crate::latency_bench::HEVC_CLIP)
        .expect("bundled HEVC clip")
        .samples;
    let mut hevc_parser = crate::native_decode::HevcParser::new();
    let hevc_info = hevc_parser.parse_access_unit(&hevc[0]).expect("HEVC AU");
    let (expected_hevc, expected_hevc_ranges) = pack_hevc_slices(&hevc[0], &hevc_info).unwrap();
    let mut hevc_entries = vec![SliceHevcShort::default(); hevc_info.slices.len() + 1];
    let previous = hevc_entries.as_ptr();
    let len_hevc = plan_hevc_slices(&hevc[0], &hevc_info, &mut hevc_entries).unwrap();
    assert_eq!(len_hevc, expected_hevc.len());
    assert_eq!(previous, hevc_entries.as_ptr());
    let ranges_hevc: Vec<_> = hevc_entries
        .iter()
        .map(|s| (s.bs_nal_unit_data_location, s.slice_bytes_in_buffer))
        .collect();
    assert_eq!(ranges_hevc, expected_hevc_ranges);
    let mut buf_hevc = vec![0xAAu8; len_hevc];
    assert_eq!(
        write_hevc_slices_into(&hevc[0], &hevc_info, &mut buf_hevc),
        len_hevc
    );
    assert_eq!(buf_hevc, expected_hevc);
}
