//! Unit tests for the native AV1 Vulkan Video decoder (`native_decode/vk_decode_av1.rs`).

use super::super::vk_common::pool_initial_layout;
use super::super::vk_common::test_helpers::{
    bench_stats, display_order_hashes, ffmpeg_luma_hashes, ffmpeg_luma10_hashes,
    vk10_luma_code_bytes,
};
use super::super::vk_decode::{
    DeviceGuard, DeviceOwnership, SemaphoreGuard, color_range, find_memory_type,
    plane_staging_format, plane0_bytes_per_sample, readback_post_copy_barrier,
    readback_pre_copy_barrier,
};
use super::*;
use crate::latency_bench::AV1_CLIP;
use crate::native_decode::Av1Parser;
use std::sync::atomic::Ordering;

fn clip_samples() -> Vec<Vec<u8>> {
    crate::mp4::read(AV1_CLIP).unwrap().samples
}

/// The 10-bit Profile 0 counterpart of the bundled bench clip: 1920x1080@60, 24
/// frames, generated with libsvtav1 (`-pix_fmt yuv420p10le`; ffprobe reports
/// `yuv420p10le` and SVT's main-profile 10-bit depth — the parser assertion below
/// pins sequence profile 0 / bit depth 10). Kept under desktop-media's own fixtures
/// so it never ships in the Android APK's bench assets the way `AV1_CLIP` does.
const AV1_PROFILE0_10BIT_CLIP: &[u8] =
    include_bytes!("../../tests/fixtures/av1-profile0-10bit.mp4");

fn clip10_samples() -> Vec<Vec<u8>> {
    crate::mp4::read(AV1_PROFILE0_10BIT_CLIP).unwrap().samples
}

/// The 8-bit Profile 1 (4:4:4) fixture, shared with the D3D12 packed-4:4:4
/// wave (ffprobe reports profile High / `yuv444p`).
const AV1_PROFILE1_CLIP: &[u8] = include_bytes!("../../tests/fixtures/av1-profile1.mp4");
/// The 10-bit Profile 1 (4:4:4) fixture (`yuv444p10le`).
const AV1_PROFILE1_10BIT_CLIP: &[u8] =
    include_bytes!("../../tests/fixtures/av1-profile1-10bit.mp4");

fn clip_profile1_samples(ten_bit: bool) -> Vec<Vec<u8>> {
    let clip = if ten_bit {
        AV1_PROFILE1_10BIT_CLIP
    } else {
        AV1_PROFILE1_CLIP
    };
    crate::mp4::read(clip).unwrap().samples
}

/// The Profile 1 fixtures parse as 4:4:4 at their depths and admit at the
/// session-open checks: the CPU half of the ignored Vulkan 4:4:4 gates
/// below, run everywhere so a stale fixture fails fast.
#[test]
fn av1_profile1_fixtures_parse_as_444_and_admit() {
    for ten_bit in [false, true] {
        let samples = clip_profile1_samples(ten_bit);
        let mut parser = Av1Parser::new();
        let info = parser
            .parse_access_unit(&samples[0])
            .expect("first AU parses");
        assert_eq!(info.params.seq_profile, 1, "Profile 1 fixture");
        assert_eq!(
            info.params.bit_depth == 10,
            ten_bit,
            "Profile 1 fixture depth"
        );
        assert!(
            !info.params.mono_chrome
                && !info.params.chroma_subsampling_x
                && !info.params.chroma_subsampling_y,
            "AV1 Profile 1 fixture is 4:4:4"
        );
        assert!(
            open_params(&info.params).is_ok(),
            "AV1 Profile 1 4:4:4 admits at session open"
        );
        let (profile, _, _) = video_profile_av1(&info.params).unwrap();
        assert!(
            profile.chroma_subsampling == vk::VideoChromaSubsamplingFlagsKHR::TYPE_444,
            "probed profile is 4:4:4"
        );
    }
}

/// Whether a parsed AV1 picture is presented: a coded frame with
/// `show_frame` set, or a `show_existing_frame` header re-presenting an
/// earlier hidden frame. Hidden coded frames are decoded (they refresh
/// reference slots the shown pictures use) but never presented, so the
/// gates decode them and hash only shown pictures.
fn picture_is_shown(info: &Av1PictureInfo) -> bool {
    info.frame.show_existing_frame || info.frame.show_frame
}

#[test]
fn display_order_hashes_sorts_shown_hints_and_skips_hidden_pictures() {
    let shown = |show_existing: bool, show_frame: bool, order_hint: u32| {
        let mut info = first_picture().1;
        info.frame.show_existing_frame = show_existing;
        info.frame.show_frame = show_frame;
        info.frame.order_hint = order_hint;
        info
    };
    // Hidden coded frame decodes but is not shown; the show-existing
    // header presenting it is shown at the same hint.
    assert!(!picture_is_shown(&shown(false, false, 2)));
    assert!(picture_is_shown(&shown(true, false, 2)));
    assert!(picture_is_shown(&shown(false, true, 0)));
    // Decode order 0, 4(hidden, skipped by the caller), 2(shown via
    // show-existing), 1, 3 sorts to display order by hint.
    let decode_order = vec![
        (0u32, "A".to_owned()),
        (2, "C".to_owned()),
        (1, "B".to_owned()),
        (3, "D".to_owned()),
    ];
    assert_eq!(
        display_order_hashes(&decode_order, 3),
        ["A", "B", "C"],
        "first shown pictures in order-hint (display) order"
    );
}

/// Regression (laptop 780M AV1-10 gate): the gate hashes of shown
/// pictures #3 and #5 mismatched FFmpeg while #1/#2/#4 matched. The dump
/// over this fixture (every picture of the first AUs: AU0 key hint 0;
/// AU1 hints 16/8/4/2 hidden then 1 shown; AU2 a lone show-existing
/// hint 2 via slot 6; AU3 hint 3 shown; AU4 a lone show-existing hint 4
/// via slot 5) maps gate positions #1..#5 in display (order-hint) order
/// to hints 0,1,2,3,4 — so #3 is AU2's show-existing presentation and
/// #5 is AU4's, the only two show-existing pictures among the first
/// five. This pure simulation drives the session mirror exactly as
/// `decode_picture`/`decode_show_existing` do, through the same
/// `plan_av1_setup` allocation authority the session submits (plan
/// against the pre-refresh references, apply the refresh with the
/// planned setup index after the submit for coded pictures — hidden
/// ones included — resolve without mutating for show-existing) and
/// tracks which hint's pixels each DPB image holds: every referenced
/// slot must still name the image its tracked hint says it holds
/// (allocation never overwrites a live reference, and the planned setup
/// image never aliases one), every refreshed slot must name the planned
/// setup image after the apply, and every show-existing resolution must
/// land on the image holding the shown hint — pinned for the two gate
/// failures (AU2 slot 6 -> DPB 4 holding hint 2, AU4 slot 5 -> DPB 3
/// holding hint 4 at capacity 9), with the first AUs' planned setup
/// indices pinned (hints 0,16,8,4,2,1,3 -> DPB 0,1,2,3,4,5,5) so any
/// allocation-authority change breaks here first.
#[test]
fn av1_10bit_clip_mirror_resolves_show_existing_to_the_shown_hint() {
    let samples = clip10_samples();
    let mut parser = Av1Parser::new();
    let mut mirror = Av1SlotMirror::new(9);
    // Which picture's pixels each DPB image currently holds (the GPU
    // writes the reconstructed picture into the allocated setup image
    // at every coded submit; show-existing writes nothing).
    let mut content: [Option<u32>; 9] = [None; 9];
    let mut shown_hints: Vec<u32> = Vec::new();
    let mut resolutions: Vec<(usize, u32, usize)> = Vec::new();
    // (au_idx, pic_idx, hint, planned setup DPB) for every coded picture:
    // the allocation trace the session planner must reproduce.
    let mut plans: Vec<(usize, usize, u32, usize)> = Vec::new();
    for (au_idx, au) in samples.iter().enumerate() {
        let pictures = parser
            .parse_access_unit_multi(au)
            .unwrap_or_else(|e| panic!("AU {au_idx}: {e}"));
        for (pic_idx, info) in pictures.iter().enumerate() {
            let frame = &info.frame;
            if frame.show_existing_frame {
                let dpb = mirror
                    .resolve_show_existing(frame)
                    .unwrap_or_else(|e| panic!("AU {au_idx} show-existing: {e}"));
                assert_eq!(
                    mirror.order_hint_of(frame.frame_to_show_map_idx as usize),
                    Some(frame.order_hint),
                    "AU {au_idx}: slot {} still tracks the shown hint",
                    frame.frame_to_show_map_idx
                );
                assert_eq!(
                    content[dpb],
                    Some(frame.order_hint),
                    "AU {au_idx}: show-existing slot {} resolves to DPB {dpb}, \
                     which must hold hint {}",
                    frame.frame_to_show_map_idx,
                    frame.order_hint
                );
                resolutions.push((au_idx, frame.order_hint, dpb));
            } else {
                // References resolve against the pre-refresh mirror, and
                // allocation must never have overwritten a live one.
                for slot in frame.ref_frame_indices {
                    if let Some(dpb) = mirror.dpb_of(slot as usize) {
                        assert_eq!(
                            content[dpb],
                            mirror.order_hint_of(slot as usize),
                            "AU {au_idx} hint {}: reference slot {slot} names DPB {dpb} \
                             holding a picture other than its tracked hint",
                            frame.order_hint
                        );
                    }
                }
                let plan = plan_av1_setup(&mirror, frame)
                    .unwrap_or_else(|e| panic!("AU {au_idx} hint {}: {e}", frame.order_hint));
                assert!(
                    !plan.ref_dpbs.contains(&plan.setup_dpb),
                    "AU {au_idx} pic {pic_idx} hint {}: planned setup DPB {} \
                     aliases a live reference {:?}",
                    frame.order_hint,
                    plan.setup_dpb,
                    plan.ref_dpbs
                );
                mirror.apply_refresh(frame, plan.setup_dpb);
                // Allocation authority: every slot this picture refreshes
                // now names the planned (submitted) setup image.
                for slot in 0..8 {
                    if (frame.refresh_frame_flags >> slot) & 1 == 1 {
                        assert_eq!(
                            mirror.dpb_of(slot),
                            Some(plan.setup_dpb),
                            "AU {au_idx} pic {pic_idx} hint {}: refreshed slot {slot} \
                             must name the planned setup DPB {}",
                            frame.order_hint,
                            plan.setup_dpb
                        );
                    }
                }
                content[plan.setup_dpb] = Some(frame.order_hint);
                plans.push((au_idx, pic_idx, frame.order_hint, plan.setup_dpb));
            }
            if picture_is_shown(info) {
                shown_hints.push(frame.order_hint);
            }
        }
    }
    // The two gate failures, pinned: AU2 (gate #3) and AU4 (gate #5).
    assert!(
        resolutions.contains(&(2, 2, 4)),
        "AU2 show-existing hint 2 resolves slot 6 to DPB 4: {resolutions:?}"
    );
    assert!(
        resolutions.contains(&(4, 4, 3)),
        "AU4 show-existing hint 4 resolves slot 5 to DPB 3: {resolutions:?}"
    );
    // Allocation-authority pin: the planned setup DPB for the first coded
    // pictures (AU0 key, AU1's hidden chain + shown hint 1, AU3 hint 3).
    // Hint 1 and hint 3 refresh nothing, so both take the one unheld
    // image (5) as transient reconstruction storage.
    let first_plans: Vec<(usize, usize, u32, usize)> = plans.iter().take(7).copied().collect();
    assert_eq!(
        first_plans,
        [
            (0, 0, 0, 0),
            (1, 0, 16, 1),
            (1, 1, 8, 2),
            (1, 2, 4, 3),
            (1, 3, 2, 4),
            (1, 4, 1, 5),
            (3, 0, 3, 5),
        ],
        "planned setup DPBs for the first coded pictures: {plans:?}"
    );
    // Gate ordering pin: shown hints in display order are 0..5 first.
    let mut display = shown_hints.clone();
    display.sort_unstable();
    assert_eq!(
        &display[..5],
        &[0, 1, 2, 3, 4],
        "first shown hints in display order"
    );
}

/// A driver can allow mutable display images while advertising zero flags
/// for reference pictures. Only a disjoint allocation conflicts with our bind.
#[test]
fn dpb_create_flags_preserve_only_supported_non_disjoint_bits() {
    for flags in [
        vk::ImageCreateFlags::empty(),
        vk::ImageCreateFlags::CUBE_COMPATIBLE,
        vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE,
    ] {
        assert!(dpb_create_flags_for(flags) == flags);
        assert!(dpb_create_flags_for(flags | vk::ImageCreateFlags::DISJOINT) == flags);
    }
}

/// The retained-DST release rule (`Session::retained_dst`): a retained
/// lease stays reachable exactly while a refreshed slot names its DPB
/// index, and becomes sweepable the moment the last naming slot is
/// refreshed onto another image. Mirrors the session's sweep inputs.
#[test]
fn retained_dst_release_follows_slot_naming() {
    let (_au0, key) = first_picture();
    let (_au1, mut inter) = picture_at(1);
    let mut mirror = Av1SlotMirror::new(9);
    let dpb0 = mirror
        .allocate(&key.frame, &[])
        .expect("keyframe allocates");
    mirror.apply_refresh(&key.frame, dpb0);
    assert!(mirror.names_dpb(dpb0));
    assert_eq!(slot_dpb_names(&mirror), vec![dpb0]);
    assert!(
        retained_dpbs_to_release(&slot_dpb_names(&mirror), &[dpb0]).is_empty(),
        "the keyframe's retained DST is still reachable by every slot"
    );

    // Inter refreshes slot 0 onto a fresh image; slots 1..8 still name
    // the keyframe image, so both retained leases stay reachable.
    inter.frame.refresh_frame_flags = 0b1;
    let dpb1 = mirror
        .allocate(&inter.frame, &mirror.reference_dpbs(&inter.frame))
        .expect("slot-0 refresh allocates");
    assert_ne!(dpb1, dpb0);
    mirror.apply_refresh(&inter.frame, dpb1);
    assert!(mirror.names_dpb(dpb0) && mirror.names_dpb(dpb1));
    assert!(
        retained_dpbs_to_release(&slot_dpb_names(&mirror), &[dpb0, dpb1]).is_empty(),
        "both images are still named by some slot"
    );

    // Refreshing every remaining slot onto dpb1 leaves dpb0 unnamed:
    // its retained lease is the sweep's only release.
    let mut rest = inter.frame.clone();
    rest.refresh_frame_flags = 0b1111_1110;
    mirror.apply_refresh(&rest, dpb1);
    assert!(!mirror.names_dpb(dpb0));
    assert_eq!(
        retained_dpbs_to_release(&slot_dpb_names(&mirror), &[dpb0, dpb1]),
        vec![dpb0]
    );
    let mut retained: Vec<Option<u32>> = vec![None; 9];
    retained[dpb0] = Some(10);
    retained[dpb1] = Some(20);
    release_unnamed_retained(&mirror, &mut retained);
    assert_eq!(retained[dpb0], None, "in-place sweep drops unnamed dpb0");
    assert_eq!(retained[dpb1], Some(20), "in-place sweep keeps named dpb1");
    assert!(
        !mirror.names_dpb(8),
        "a never-refreshed index names nothing"
    );
}

#[test]
fn take_output_releases_uniquely_retained_dst_before_pool_take() {
    use ash::vk::Handle;
    let device = unsafe { ash::Device::load_with(|_| ptr::null(), vk::Device::from_raw(0x1)) };
    let guard = Arc::new(DeviceGuard::new(
        None,
        None,
        device,
        DeviceOwnership::Shared,
        None,
    ));
    let slot = Arc::new(PictureSlot {
        image: vk::Image::null(),
        extent: vk::Extent2D::default(),
        memory: vk::DeviceMemory::null(),
        view: vk::ImageView::null(),
        semaphore_guard: Some(Arc::new(SemaphoreGuard::new(
            vk::Semaphore::null(),
            Arc::clone(&guard),
        ))),
        device_guard: Arc::clone(&guard),
        sharing_mode: vk::SharingMode::EXCLUSIVE,
        shared_families: Arc::from([]),
    });
    let pool = Arc::new(FreeList::new(vec![slot]));
    let taken = pool.take().expect("one slot in pool");
    let lease = Arc::new(OutputLease::new(
        taken,
        1,
        0,
        vk::Format::G8_B8R8_2PLANE_420_UNORM,
        1,
        Arc::clone(&pool),
    ));
    let mut retained = vec![Some(lease)];

    // With `strong_count == 1`, `take_output_with_retained_release` drops the retain
    // first so the slot returns to the 1-slot pool instead of returning `None`.
    let reused = take_output_with_retained_release(&pool, &mut retained, 0)
        .expect("uniquely retained slot must be released before output_pool.take()");
    assert!(retained[0].is_none());

    // With `strong_count > 1` (held by presenter), do not drop the retain if pool is empty.
    let presenter_lease = Arc::new(OutputLease::new(
        reused,
        2,
        0,
        vk::Format::G8_B8R8_2PLANE_420_UNORM,
        1,
        Arc::clone(&pool),
    ));
    let _presenter_hold = Arc::clone(&presenter_lease);
    let mut retained_busy = vec![Some(presenter_lease)];
    assert!(take_output_with_retained_release(&pool, &mut retained_busy, 0).is_none());
    assert!(retained_busy[0].is_some());
}

/// Deterministic distinct-per-row lease codes for the permutation
/// scorer fixtures (no two rows share a code multiset by accident:
/// the row term dominates the low bits the hashes see).
fn perm_fixture_codes(rows: usize, samples: usize) -> Vec<Vec<u16>> {
    (0..rows)
        .map(|y| {
            (0..samples)
                .map(|x| ((x * 7 + y * 131 + (x >> 4) * 3) % 1024) as u16)
                .collect()
        })
        .collect()
}

fn perm_lease_bytes(codes: &[Vec<u16>]) -> Vec<u8> {
    codes
        .iter()
        .flatten()
        .flat_map(|code| (code << 6).to_le_bytes())
        .collect()
}

/// LSB-first 12-bit-field packer for the scorer fixtures (sample in
/// the low 10 bits of each field), the inverse of the scorer's
/// packed12 candidate. Test-only.
fn pack12_row_probe(samples: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &sample in samples {
        acc |= u32::from(sample & 0x3FF) << bits;
        bits += 12;
        while bits >= 8 {
            out.push((acc & 0xFF) as u8);
            acc >>= 8;
            bits -= 8;
        }
    }
    if bits > 0 {
        out.push((acc & 0xFF) as u8);
    }
    out
}

/// Row-permutation identification fixture: packed12 rows stored in
/// 8-row blocks reversed (the row order a tile-swizzled surface
/// produces at row granularity) must score 100% permuted-exact under
/// the packed12 candidate and 0% under the expanded candidate, with
/// the identity comparison failing — the discrimination the laptop
/// probe prints per candidate.
#[test]
fn probe_permutation_identifies_packed12_row_blocks() {
    let (rows, samples) = (16usize, 256usize);
    let codes = perm_fixture_codes(rows, samples);
    let lease = perm_lease_bytes(&codes);
    let pitch = samples * 12 / 8 + 16;
    let mut dpb: Vec<u8> = Vec::new();
    for block in 0..rows / 8 {
        for row in (0..8).rev() {
            let mut packed = pack12_row_probe(&codes[block * 8 + row]);
            packed.resize(pitch, 0xEE);
            dpb.extend_from_slice(&packed);
        }
    }
    let scores = probe_permutation_scores(&dpb, pitch, &lease, samples * 2, samples)
        .expect("fixture shapes score");
    let by_name = |name: &str| {
        scores
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("candidate {name} scored"))
    };
    let packed = by_name("packed12_mask_row");
    assert_eq!(packed.permuted_exact_rows, rows, "every row found permuted");
    assert_eq!(packed.identity_exact_rows, 0, "no row stays at its index");
    assert_eq!(packed.seg128_hit_pct, 100);
    let expanded = by_name("spec3pack16_expanded_le");
    assert_eq!(expanded.permuted_exact_rows, 0);
    assert!(expanded.seg128_hit_pct < 100);
}

/// Tile-segment fixture: expanded rows with their two 128-sample
/// segments swapped must fail every full-row comparison yet score
/// 100% segment hits under the expanded candidate — the signature
/// the laptop probe uses to separate a tile swizzle from a packed
/// bitstream.
#[test]
fn probe_permutation_identifies_expanded_tile_segments() {
    let (rows, samples) = (16usize, 256usize);
    let codes = perm_fixture_codes(rows, samples);
    let lease = perm_lease_bytes(&codes);
    let mut dpb: Vec<u8> = Vec::new();
    for row in &codes {
        let swapped: Vec<u16> = row[128..].iter().chain(&row[..128]).copied().collect();
        dpb.extend(swapped.iter().flat_map(|code| (code << 6).to_le_bytes()));
    }
    let scores = probe_permutation_scores(&dpb, samples * 2, &lease, samples * 2, samples)
        .expect("fixture shapes score");
    let expanded = scores
        .iter()
        .find(|s| s.name == "spec3pack16_expanded_le")
        .expect("expanded candidate scored");
    assert_eq!(expanded.permuted_exact_rows, 0, "no full row survives");
    assert_eq!(expanded.identity_exact_rows, 0);
    assert_eq!(expanded.seg128_hit_pct, 100, "every segment found");
    assert_eq!(expanded.seg64_hit_pct, 100);
    let packed = scores
        .iter()
        .find(|s| s.name == "packed12_mask_row")
        .expect("packed12 candidate scored");
    assert!(
        packed.seg128_hit_pct < 100,
        "packed12 must not also claim the expanded fixture"
    );
}

/// The Profile 0 fixture is what the 10-bit gates claim it is (sequence profile 0,
/// bit depth 10, 1080p60 shape) and the software reference path decodes it to
/// 10-bit pictures — the frames
/// `vk_decode_av1_profile0_10bit_clip_luma10_matches_ffmpeg` hashes against. A host
/// without the software decoder reports that instead of passing.
#[test]
fn av1_profile0_10bit_clip_is_profile0_and_decodes_in_software() {
    let clip = crate::mp4::read(AV1_PROFILE0_10BIT_CLIP).expect("Profile 0 clip parses as mp4");
    assert_eq!(clip.codec, crate::mp4::Codec::Av1);
    assert_eq!((clip.width, clip.height, clip.fps), (1920, 1080, 60));
    assert_eq!(clip.samples.len(), 24);
    let mut parser = Av1Parser::new();
    let first = parser
        .parse_access_unit(&clip.samples[0])
        .expect("first AU parses");
    assert_eq!(first.params.seq_profile, 0, "Profile 0");
    assert_eq!(first.params.bit_depth, 10, "10-bit");
    match ffmpeg_luma10_hashes(
        crate::media::Codec::Av1,
        &clip.samples,
        5,
        u32::from(clip.width),
        u32::from(clip.height),
    ) {
        Some(hashes) => assert_eq!(hashes.len(), 5),
        None => eprintln!(
            "av1_profile0_10bit_clip_is_profile0_and_decodes_in_software: no 10-bit \
             software reference available here (the GPU gate reports the same)"
        ),
    }
}

fn first_picture() -> (Vec<u8>, Av1PictureInfo) {
    let samples = clip_samples();
    let au = samples[0].clone();
    let mut parser = Av1Parser::new();
    let info = parser.parse_access_unit(&au).unwrap();
    (au, info)
}

/// Parses AUs 0..=index in order and returns AU `index`'s info (slot
/// snapshots are sequential, as a live parser would see them).
fn picture_at(index: usize) -> (Vec<u8>, Av1PictureInfo) {
    let samples = clip_samples();
    let mut parser = Av1Parser::new();
    let mut info = None;
    for au in &samples[..=index] {
        info = Some(parser.parse_access_unit(au).unwrap());
    }
    (samples[index].clone(), info.expect("index in range"))
}

#[test]
fn setup_reference_info_mirrors_the_refresh_entry() {
    let (_au, info) = first_picture();
    let frame = &info.frame;
    let reference = build_setup_reference_info(frame);
    assert_eq!(
        reference.RefFrameSignBias,
        sign_bias_mask(frame),
        "the setup slot carries the current frame's whole mask"
    );
    assert_eq!(reference.OrderHint, frame.order_hint as u8);
    assert_eq!(reference.SavedOrderHints, order_hints_u8(frame));
    assert_eq!(
        reference.flags.disable_frame_end_update_cdf(),
        u32::from(frame.disable_frame_end_update_cdf)
    );
    assert_eq!(
        reference.flags.segmentation_enabled(),
        u32::from(frame.segmentation.segmentation_enabled)
    );
    // The same values `apply_refresh` stores for this picture once the driver
    // holds it in the setup slot (the clip's key frame refreshes every slot).
    let mut mirror = Av1SlotMirror::new(4);
    mirror.apply_refresh(frame, 2);
    let entry = mirror.entry(0).expect("key frame refreshes slot 0");
    assert_eq!(reference.frame_type, entry.frame_type);
    assert_eq!(reference.OrderHint, entry.order_hint as u8);
    assert_eq!(reference.SavedOrderHints, entry.saved_order_hints);
    assert_eq!(
        reference.flags.disable_frame_end_update_cdf(),
        u32::from(entry.disable_frame_end_update_cdf)
    );
    assert_eq!(
        reference.flags.segmentation_enabled(),
        u32::from(entry.segmentation_enabled)
    );
}

#[test]
fn sign_bias_masks_pass_whole_to_active_and_setup_infos() {
    let (_au, info) = first_picture();
    let mut frame = info.frame.clone();
    // GOLDEN | ALTREF | BWDREF (reference names 1, 2, 3): a multi-bit mask.
    frame.ref_frame_sign_bias = [false, true, true, true, false, false, false, false];
    let mask = sign_bias_mask(&frame);
    assert_eq!(mask, 0b0000_1110);
    let mut mirror = Av1SlotMirror::new(4);
    mirror.apply_refresh(&frame, 2);
    let entry = mirror.entry(2).expect("the picture refreshed slot 2");
    assert_eq!(entry.ref_frame_sign_bias_mask, mask);
    // The driver-facing active-reference field is the whole stored mask,
    // not a single extracted bit - even though a later frame's own
    // biases differ entirely.
    assert_eq!(build_reference_info(entry).RefFrameSignBias, mask);
    let mut later = info.frame.clone();
    // LAST_FRAME (reference name 1) set; bit 0 (INTRA_FRAME) is always cleared.
    later.ref_frame_sign_bias = [true, true, false, false, false, false, false, false];
    // The setup slot carries the current (later) frame's whole mask (bits 1..=7 only).
    assert_eq!(
        build_setup_reference_info(&later).RefFrameSignBias,
        0b0000_0010
    );
    assert_eq!(build_setup_reference_info(&frame).RefFrameSignBias, mask);

    // OrderHints[8] must carry named reference hints (`frame.order_hints`), not raw slots.
    let mut named = info.frame.clone();
    named.slot_order_hints = [
        Some(10),
        Some(11),
        Some(12),
        Some(13),
        Some(14),
        Some(15),
        Some(16),
        Some(17),
    ];
    named.order_hints = [0, 16, 15, 14, 13, 12, 11, 10];
    assert_eq!(order_hints_u8(&named), [0, 16, 15, 14, 13, 12, 11, 10]);

    // Intra / key frames must not bind inter references even when slot 0 is populated.
    let mut intra = info.frame.clone();
    intra.frame_type = Av1FrameType::KeyFrame;
    intra.ref_frame_indices = [0; 7];
    assert_eq!(mirror.resolve_ref_names(&intra), [-1; 7]);
    assert!(mirror.reference_dpbs(&intra).is_empty());

    // Showing an existing keyframe refreshes all 8 logical slots to that DPB entry.
    let mut kf = info.frame.clone();
    kf.frame_type = Av1FrameType::KeyFrame;
    kf.refresh_frame_flags = 0b0000_0001; // slot 0 only
    let mut show_mirror = Av1SlotMirror::new(4);
    show_mirror.apply_refresh(&kf, 3);
    assert!(show_mirror.apply_show_existing_keyframe(0));
    for slot in 0..8 {
        assert_eq!(show_mirror.dpb_of(slot), Some(3));
    }
}

#[test]
fn active_limit_refuses_below_av1s_distinct_reference_need() {
    // Needed DPB is the fixed 8 slots; AV1 names at most 7 distinct
    // references, so the effective active limit must reach 7.
    assert_eq!(MAX_DISTINCT_REFERENCES, 7);
    assert!(
        av1_active_limit(6, 64, NUM_REF_SLOTS).is_err(),
        "maxActiveReferencePictures below 7 refuses at open"
    );
    assert!(
        av1_active_limit(16, 4, NUM_REF_SLOTS).is_err(),
        "a slot cap below the need also refuses (effective active < 7)"
    );
    assert_eq!(av1_active_limit(7, 64, NUM_REF_SLOTS).unwrap(), 7);
    assert_eq!(av1_active_limit(16, 64, NUM_REF_SLOTS).unwrap(), 8);
    // Per-picture enforcement against the stored limit.
    assert!(distinct_refs_over_limit(8, 7));
    assert!(!distinct_refs_over_limit(7, 7));
    assert!(!distinct_refs_over_limit(0, 7));
}

#[test]
fn session_extent_rounds_up_to_granularity_and_checks_the_probed_range() {
    let extent = |width: u32, height: u32| vk::Extent2D { width, height };
    // The clip's sequence maximum is 1920x1080: at a 16x16 access
    // granularity the session extent rounds UP to 1920x1088 (the HEVC
    // clip's coded height), never staying at the unaligned maximum.
    let rounded = av1_session_extent(
        extent(1920, 1080),
        extent(16, 16),
        extent(4096, 2160),
        extent(16, 16),
    )
    .expect("fits the probed range");
    assert_eq!(
        (rounded.width, rounded.height),
        (1920, 1088),
        "rounded UP per dimension to the access granularity"
    );
    assert!(
        av1_session_extent(
            extent(1920, 1080),
            extent(16, 16),
            extent(4096, 1087),
            extent(16, 16),
        )
        .is_none(),
        "rounded-up height past max refuses the device"
    );
    assert!(
        av1_session_extent(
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
            av1_session_extent(extent(100, 100), extent(1, 1), extent(4096, 4096), extent(0, 0)),
            Some(found) if found.width == 100 && found.height == 100
        ),
        "zero granularity behaves as no rounding"
    );
}

#[test]
fn loop_filter_update_deltas_stay_zero() {
    let (_au, mut info) = first_picture();
    info.frame.loop_filter.loop_filter_delta_enabled = true;
    info.frame.loop_filter.loop_filter_delta_update = true;
    let owned = OwnedStdAv1Picture::build(&info).unwrap();
    assert_eq!(owned.loop_filter.flags.loop_filter_delta_enabled(), 1);
    assert_eq!(owned.loop_filter.flags.loop_filter_delta_update(), 1);
    assert_eq!(
        owned.loop_filter.update_ref_delta, 0,
        "update_ref_delta is distinct AV1 syntax the parser does not carry"
    );
    assert_eq!(owned.loop_filter.update_mode_delta, 0);
}

#[test]
fn std_params_mirror_the_clip_sequence_header() {
    let (_au, info) = first_picture();
    let params = &info.params;
    let owned = OwnedStdAv1Params::build(params).unwrap();
    eprintln!(
        "vk_decode_av1 clip params: profile={} level={} max={}x{} bit_depth={} \
         order_hint_bits={} timing={} film_grain={}",
        params.seq_profile,
        params.operating_points[0].seq_level_idx,
        params.max_frame_width,
        params.max_frame_height,
        params.bit_depth,
        params.order_hint_bits,
        params.timing_info_present_flag,
        params.film_grain_params_present,
    );
    assert_eq!(
        owned.seq.seq_profile,
        vk::native::StdVideoAV1Profile_STD_VIDEO_AV1_PROFILE_MAIN
    );
    assert_eq!(owned.seq.max_frame_width_minus_1, 1919);
    assert_eq!(owned.seq.max_frame_height_minus_1, 1079);
    assert_eq!(
        owned.seq.frame_width_bits_minus_1,
        params.frame_width_bits_minus_1
    );
    assert_eq!(
        owned.seq.order_hint_bits_minus_1, 6,
        "7 order-hint bits in the clip"
    );
    assert_eq!(owned.color_config.BitDepth, 8);
    assert_eq!(owned.color_config.subsampling_x, 1, "4:2:0");
    assert_eq!(owned.color_config.subsampling_y, 1, "4:2:0");
    assert_eq!(
        owned.color_config.color_primaries,
        u32::from(params.color_primaries)
    );
    assert_eq!(
        owned.seq.pTimingInfo.is_null(),
        params.timing_info.is_none(),
        "timing pointer follows the mirrored data"
    );
    assert!(!owned.seq.pColorConfig.is_null(), "color config fixed up");
}

#[test]
fn std_picture_mirrors_the_clip_frame_header() {
    let (_au, info) = first_picture();
    let mut owned = std::pin::pin!(OwnedStdAv1Picture::build(&info).unwrap());
    owned.as_mut().fixup();
    let frame = &info.frame;
    eprintln!(
        "vk_decode_av1 AU0 std pic: type={} order_hint={} refresh={:#x} primary={} \
         tiles={}x{} base_q={} apply_grain={} update_grain={} seg_enabled={} \
         film_ptr_null={}",
        owned.picture.frame_type,
        owned.picture.OrderHint,
        owned.picture.refresh_frame_flags,
        owned.picture.primary_ref_frame,
        owned.tile_info.TileCols,
        owned.tile_info.TileRows,
        owned.quantization.base_q_idx,
        frame.film_grain.apply_grain,
        frame.film_grain.update_grain,
        frame.segmentation.segmentation_enabled,
        owned.picture.pFilmGrain.is_null(),
    );
    assert_eq!(
        owned.picture.frame_type,
        vk::native::StdVideoAV1FrameType_STD_VIDEO_AV1_FRAME_TYPE_KEY
    );
    assert_eq!(owned.picture.OrderHint, frame.order_hint as u8);
    assert_eq!(
        owned.picture.refresh_frame_flags, 0xFF,
        "key frame refreshes all"
    );
    assert_eq!(owned.picture.primary_ref_frame, 7, "PRIMARY_REF_NONE");
    assert_eq!(owned.picture.OrderHints, order_hints_u8(frame));
    assert_eq!(
        owned.picture.expectedFrameId, [0; 8],
        "no frame ids in the clip"
    );
    assert_eq!(owned.tile_info.TileCols, 1);
    assert_eq!(owned.tile_info.TileRows, 1);
    assert_eq!(owned.tile_info.pMiColStarts, owned.mi_col_starts.as_ptr());
    assert_eq!(owned.tile_info.pMiRowStarts, owned.mi_row_starts.as_ptr());
    assert_eq!(
        u32::from(owned.mi_col_starts[1]),
        frame.tile_info.mi_col_starts[1]
    );
    assert_eq!(
        u32::from(owned.mi_row_starts[1]),
        frame.tile_info.mi_row_starts[1]
    );
    assert_eq!(
        owned.quantization.base_q_idx,
        u8::try_from(frame.base_q_idx).unwrap()
    );
    assert_eq!(
        owned.loop_filter.loop_filter_level,
        frame.loop_filter.loop_filter_level
    );
    assert_eq!(
        owned.segmentation.FeatureData,
        frame.segmentation.feature_data
    );
    assert_eq!(
        owned.picture.pFilmGrain.is_null(),
        !(frame.film_grain.apply_grain || frame.film_grain.update_grain),
        "film grain pointer follows apply/update"
    );
    assert!(!owned.picture.pTileInfo.is_null());
    assert!(!owned.picture.pQuantization.is_null());
    assert!(!owned.picture.pSegmentation.is_null());
    assert!(!owned.picture.pLoopFilter.is_null());
    assert!(!owned.picture.pGlobalMotion.is_null());
}

#[test]
fn tile_packing_addresses_tile_data_in_the_packed_buffer() {
    let (au, info) = first_picture();
    let mut packed = Vec::new();
    let mut result = PackedAv1::default();
    let len = result.plan(&au, &info).unwrap();
    result.write(&au, &info, &mut packed).unwrap();
    assert_eq!(len, packed.len());
    assert_eq!(
        packed.len(),
        info.frame.header_obu_range.end - info.frame.header_obu_range.start,
        "frame-OBU form packs the whole OBU once"
    );
    assert_eq!(result.tile_offsets.len(), 1, "clip AU0 is one tile");
    let tile = &info.tile_groups[0].tiles[0];
    let expect_offset = (tile.range.start - info.frame.header_obu_range.start) as u32;
    assert_eq!(result.tile_offsets[0], expect_offset);
    assert_eq!(
        result.tile_sizes[0] as usize,
        tile.range.end - tile.range.start
    );
    let at = result.tile_offsets[0] as usize;
    let size = result.tile_sizes[0] as usize;
    assert_eq!(
        &packed[at..at + size],
        &au[tile.range.clone()],
        "packed bytes are the Phase-1 tile range verbatim"
    );
    // AU1 (inter) packs the same way.
    let (au1, info1) = picture_at(1);
    let mut packed1 = Vec::new();
    let offsets = result.tile_offsets.as_ptr();
    let sizes = result.tile_sizes.as_ptr();
    result.plan(&au1, &info1).unwrap();
    result.write(&au1, &info1, &mut packed1).unwrap();
    assert_eq!(offsets, result.tile_offsets.as_ptr());
    assert_eq!(sizes, result.tile_sizes.as_ptr());
    assert_eq!(result.tile_offsets.len(), 1);
    let tile1 = &info1.tile_groups[0].tiles[0];
    let at1 = result.tile_offsets[0] as usize;
    assert_eq!(
        &packed1[at1..at1 + result.tile_sizes[0] as usize],
        &au1[tile1.range.clone()]
    );
}

#[test]
fn slot_mirror_refresh_and_resolution_follow_the_parser_snapshots() {
    let (_au0, key) = first_picture();
    let (_au1, mut inter) = picture_at(1);
    let mut mirror = Av1SlotMirror::new(8);

    // Keyframe: nothing resolves yet; refresh-all allocates one image and
    // every slot names it with hint 0.
    assert_eq!(mirror.resolve_ref_names(&key.frame), [-1; 7]);
    let dpb0 = mirror
        .allocate(&key.frame, &[])
        .expect("keyframe refreshes");
    mirror.apply_refresh(&key.frame, dpb0);
    for slot in 0..8 {
        assert_eq!(mirror.dpb_of(slot), Some(dpb0), "slot {slot}");
        assert_eq!(mirror.order_hint_of(slot), Some(0), "slot {slot}");
    }
    assert_eq!(
        mirror.resolve_ref_names(&key.frame),
        [-1; 7],
        "keyframe never binds inter references"
    );
    assert_eq!(mirror.resolve_ref_names(&inter.frame), [dpb0 as i32; 7]);

    // Inter (clip AU1): every name resolves to the keyframe image; the
    // clip refreshes a subset â€” tweak to refresh slot 0 only and check
    // only that slot moves, with the pre-refresh snapshot saved.
    inter.frame.refresh_frame_flags = 0b1;
    inter.frame.order_hint = 1;
    assert_eq!(&*mirror.reference_dpbs(&inter.frame), &[dpb0]);
    let dpb1 = mirror
        .allocate(&inter.frame, &mirror.reference_dpbs(&inter.frame))
        .expect("slot-0 refresh allocates");
    assert_ne!(
        dpb1, dpb0,
        "a free image is preferred over a referenced one"
    );
    let saved_before = order_hints_u8(&inter.frame);
    mirror.apply_refresh(&inter.frame, dpb1);
    assert_eq!(mirror.dpb_of(0), Some(dpb1));
    assert_eq!(mirror.order_hint_of(0), Some(1));
    for slot in 1..8 {
        assert_eq!(mirror.dpb_of(slot), Some(dpb0), "slot {slot} untouched");
    }
    let entry = mirror.entry(0).expect("slot 0 tracked");
    assert_eq!(entry.frame_type, frame_type_raw(Av1FrameType::InterFrame));
    assert_eq!(entry.saved_order_hints, saved_before);
    assert_eq!(
        entry.segmentation_enabled,
        inter.frame.segmentation.segmentation_enabled
    );
}

#[test]
fn shared_slots_respect_every_refresh_mask_and_input_exclusion() {
    let (_, mut picture) = first_picture();
    let mut mirror = Av1SlotMirror::new(4);
    let groups = [0b0000_0011, 0b0100_0100, 0b0001_1000, 0b1010_0000];
    for (dpb, mask) in groups.into_iter().enumerate() {
        picture.frame.refresh_frame_flags = mask;
        mirror.apply_refresh(&picture.frame, dpb);
    }
    for mask in 0..=255 {
        picture.frame.refresh_frame_flags = mask;
        for refs in [&[][..], &[0][..], &[0, 1, 3][..], &[0, 1, 2, 3][..]] {
            let expected = (0..4).find(|i| !refs.contains(i) && (mask & groups[*i]) == groups[*i]);
            assert_eq!(mirror.allocate(&picture.frame, refs).ok(), expected);
        }
    }
}

#[test]
fn slot_mirror_allocation_reuses_refreshed_only_then_exhausts() {
    let (_au0, key) = first_picture();
    let (_au1, mut inter) = picture_at(1);
    // One-image pool: after the keyframe every slot holds the only image.
    // An inter picture referencing it (as all names do) and refreshing
    // slot 0 cannot allocate: the setup slot may not alias a reference.
    let mut mirror = Av1SlotMirror::new(1);
    let dpb0 = mirror.allocate(&key.frame, &[]).unwrap();
    mirror.apply_refresh(&key.frame, dpb0);
    inter.frame.refresh_frame_flags = 0b1;
    let refs = mirror.reference_dpbs(&inter.frame);
    assert_eq!(&*refs, &[dpb0]);
    assert_eq!(
        mirror.allocate(&inter.frame, &refs),
        Err(VkAv1DecodeError::DpbExhausted)
    );
    // Refreshing nothing still needs a reconstructed-picture image, so a pool
    // whose only image every slot names has none to give...
    inter.frame.refresh_frame_flags = 0;
    assert_eq!(
        mirror.allocate(&inter.frame, &refs),
        Err(VkAv1DecodeError::DpbExhausted)
    );
    // ...while a pool with one more image than slots always has one (the
    // session sizes it that way): the unnamed image is taken.
    let mut mirror = Av1SlotMirror::new(2);
    let dpb0 = mirror.allocate(&key.frame, &[]).unwrap();
    mirror.apply_refresh(&key.frame, dpb0);
    inter.frame.refresh_frame_flags = 0;
    assert_eq!(
        mirror.allocate(&inter.frame, &refs),
        Ok(1),
        "a non-refreshing picture takes the unnamed transient image"
    );
    mirror.apply_refresh(&inter.frame, 1);
    assert_eq!(mirror.dpb_of(0), Some(dpb0), "no slot refreshed");
    // A refreshing picture reuses the refreshed-only image when no image is
    // free: slot 0 -> dpb1 refreshed, everything else -> dpb0, then a
    // picture refreshing only slot 0's holders can take dpb1 only if it
    // is not a current reference â€” with names pointing at slot 1 (dpb0)
    // dpb1 is refreshed-only and is reused.
    inter.frame.refresh_frame_flags = 0b1;
    let dpb1 = mirror
        .allocate(&inter.frame, &mirror.reference_dpbs(&inter.frame))
        .unwrap();
    mirror.apply_refresh(&inter.frame, dpb1);
    // Names now resolve via slot 1 (dpb0) for LAST if we point it there.
    inter.frame.ref_frame_indices = [1; 7];
    let refs = mirror.reference_dpbs(&inter.frame);
    assert_eq!(&*refs, &[dpb0]);
    let reused = mirror.allocate(&inter.frame, &refs).unwrap();
    assert_eq!(reused, dpb1, "refreshed-only image is reused");
}

#[test]
fn av1_setup_requires_every_inter_reference_before_submitting_to_either_api() {
    let (_, mut key) = first_picture();
    let (_, mut inter) = picture_at(1);
    let mut mirror = Av1SlotMirror::new(9);
    key.frame.refresh_frame_flags = 1;
    let key_plan = plan_av1_setup(&mirror, &key.frame).unwrap();
    mirror.apply_refresh(&key.frame, key_plan.setup_dpb);
    inter.frame.ref_frame_indices = [0; 7];
    inter.frame.ref_frame_indices[6] = 1;
    for kind in [Av1FrameType::InterFrame, Av1FrameType::SwitchFrame] {
        inter.frame.frame_type = kind;
        assert!(matches!(
            plan_av1_setup(&mirror, &inter.frame),
            Err(VkAv1DecodeError::MissingReference)
        ));
    }
    inter.frame.ref_frame_indices[6] = 0;
    let plan = plan_av1_setup(&mirror, &inter.frame).unwrap();
    assert_eq!(plan.ref_dpbs.as_slice(), &[key_plan.setup_dpb]);
    assert_ne!(plan.setup_dpb, key_plan.setup_dpb);
}

#[test]
fn show_existing_resolution_names_the_shown_slot_and_never_mutates() {
    let (_au0, key) = first_picture();
    let (_au1, mut inter) = picture_at(1);
    let mut mirror = Av1SlotMirror::new(9);
    // Nothing refreshed yet: any show-existing slot is a visible miss.
    let mut show_existing = inter.clone();
    show_existing.frame.show_existing_frame = true;
    show_existing.frame.frame_to_show_map_idx = 0;
    assert!(matches!(
        mirror.resolve_show_existing(&show_existing.frame),
        Err(VkAv1DecodeError::MissingReference)
    ));
    // Keyframe refreshes every slot into one image; an inter refreshing
    // slot 0 only moves that slot (the clip-shape from the mirror test).
    let dpb0 = mirror.allocate(&key.frame, &[]).unwrap();
    mirror.apply_refresh(&key.frame, dpb0);
    inter.frame.refresh_frame_flags = 0b1;
    inter.frame.order_hint = 1;
    let dpb1 = mirror
        .allocate(&inter.frame, &mirror.reference_dpbs(&inter.frame))
        .unwrap();
    mirror.apply_refresh(&inter.frame, dpb1);
    let snapshot: Vec<(Option<usize>, Option<u32>)> = (0..8)
        .map(|slot| (mirror.dpb_of(slot), mirror.order_hint_of(slot)))
        .collect();
    // Slot 0 shows the inter image, every other slot still the keyframe.
    assert_eq!(
        mirror.resolve_show_existing(&show_existing.frame),
        Ok(dpb1),
        "frame_to_show_map_idx names the refreshed slot's image"
    );
    show_existing.frame.frame_to_show_map_idx = 3;
    assert_eq!(
        mirror.resolve_show_existing(&show_existing.frame),
        Ok(dpb0),
        "an unrefreshed-by-inter slot still names the keyframe image"
    );
    // Out-of-range slot indices miss visibly too.
    show_existing.frame.frame_to_show_map_idx = 8;
    assert!(matches!(
        mirror.resolve_show_existing(&show_existing.frame),
        Err(VkAv1DecodeError::MissingReference)
    ));
    // Resolution is read-only: mirror state is exactly as before.
    let after: Vec<(Option<usize>, Option<u32>)> = (0..8)
        .map(|slot| (mirror.dpb_of(slot), mirror.order_hint_of(slot)))
        .collect();
    assert_eq!(after, snapshot, "show-existing resolution never mutates");
}

/// LSB-first packed-10 writer for the probe-identification fixtures:
/// the exact inverse of `unpack_lsb_packed10`.
fn pack_lsb_packed10(samples: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &sample in samples {
        acc |= u32::from(sample & 0x3FF) << bits;
        bits += 10;
        while bits >= 8 {
            out.push((acc & 0xFF) as u8);
            acc >>= 8;
            bits -= 8;
        }
    }
    if bits > 0 {
        out.push((acc & 0xFF) as u8);
    }
    out
}

#[test]
fn packed10_unpack_recovers_lsb_first_samples() {
    // The laptop row-0 pattern: 41 10 04 41 04 unpacks to
    // [65, 260, 16, 17] (65 is the lease's first expanded sample).
    assert_eq!(
        unpack_lsb_packed10(&[0x41, 0x10, 0x04, 0x41, 0x04], 4),
        [65, 260, 16, 17]
    );
    let samples: Vec<u16> = (0..37u16).map(|i| (i * 53 + 7) & 0x3FF).collect();
    assert_eq!(
        unpack_lsb_packed10(&pack_lsb_packed10(&samples), samples.len()),
        samples
    );
}

#[test]
fn packed10_match_report_identifies_the_layout() {
    // Per-row packed: each extracted row carries width packed samples
    // in its first bytes, zero padding to the expanded row size.
    let (width, height) = (8usize, 2usize);
    let row_bytes = width * 2;
    let lease_samples: Vec<u16> = (1..=(width * height) as u16)
        .map(|i| (i * 37) & 0x3FF)
        .collect();
    let lease: Vec<u8> = lease_samples
        .iter()
        .flat_map(|s| (s << 6).to_le_bytes())
        .collect();
    let mut dpb = Vec::new();
    for row in lease_samples.chunks_exact(width) {
        let mut packed = pack_lsb_packed10(row);
        packed.resize(row_bytes, 0);
        dpb.extend_from_slice(&packed);
    }
    let m = probe_packed10_matches(&dpb, row_bytes, &lease, row_bytes).expect("shapes match");
    assert_eq!(m.per_row, m.total, "per-row packed unpacks onto the lease");
    assert!(
        m.continuous < m.total,
        "row padding breaks the continuous stream"
    );

    // Interleaved packed: one continuous stream — luma row, luma row,
    // then a chroma row of width B/R-pair samples — padded to the
    // extracted plane size.
    let (width, height) = (4usize, 2usize);
    let row_bytes = width * 2;
    let lease_samples: Vec<u16> = (1..=(width * height) as u16)
        .map(|i| (i * 91) & 0x3FF)
        .collect();
    let lease: Vec<u8> = lease_samples
        .iter()
        .flat_map(|s| (s << 6).to_le_bytes())
        .collect();
    let mut stream: Vec<u16> = lease_samples.clone();
    stream.extend((0..width as u16).map(|i| 500 + i));
    let mut dpb = pack_lsb_packed10(&stream);
    dpb.resize(height * row_bytes, 0);
    let m = probe_packed10_matches(&dpb, row_bytes, &lease, row_bytes).expect("shapes match");
    assert_eq!(
        m.interleaved, m.total,
        "interleaved packed unpacks onto the lease"
    );
    assert!(m.best() == m.total);
}

#[test]
fn av1_444_admits_profile1_only_and_profiles_444() {
    let (_au, info) = first_picture();
    // (seq_profile, subsampling_x, subsampling_y, bit_depth, mono) -> opens
    let case = |profile: u8, sub_x: bool, sub_y: bool, depth: u32, mono: bool| {
        let mut params = info.params.clone();
        params.seq_profile = profile;
        params.chroma_subsampling_x = sub_x;
        params.chroma_subsampling_y = sub_y;
        params.bit_depth = depth;
        params.mono_chrome = mono;
        params
    };
    for params in [
        case(0, true, true, 8, false),
        case(0, true, true, 10, false),
        case(1, false, false, 8, false),
        case(1, false, false, 10, false),
    ] {
        assert!(
            open_params(&params).is_ok(),
            "profile {} subsampling {}/{} depth {} opens",
            params.seq_profile,
            params.chroma_subsampling_x,
            params.chroma_subsampling_y,
            params.bit_depth
        );
    }
    for params in [
        case(0, false, false, 8, false),  // 4:4:4 outside profile 1
        case(2, false, false, 10, false), // profile 2
        case(1, false, true, 8, false),   // 4:2:2
        case(1, false, false, 12, false), // 12-bit 4:4:4
        case(0, true, true, 12, false),   // 12-bit 4:2:0
        case(0, true, true, 8, true),     // mono
    ] {
        assert!(
            matches!(open_params(&params), Err(VkAv1DecodeError::BadParams(_))),
            "profile {} subsampling {}/{} depth {} mono {} refuses",
            params.seq_profile,
            params.chroma_subsampling_x,
            params.chroma_subsampling_y,
            params.bit_depth,
            params.mono_chrome
        );
    }
    // The probed profile carries TYPE_444 for profile-1 4:4:4 so the caps
    // query answers only with 4:4:4 formats; 4:2:2 has no profile here.
    let (profile444, _, _) = video_profile_av1(&case(1, false, false, 8, false)).unwrap();
    assert!(profile444.chroma_subsampling == vk::VideoChromaSubsamplingFlagsKHR::TYPE_444);
    let (profile420, _, _) = video_profile_av1(&case(0, true, true, 8, false)).unwrap();
    assert!(profile420.chroma_subsampling == vk::VideoChromaSubsamplingFlagsKHR::TYPE_420);
    assert!(
        video_profile_av1(&case(1, false, true, 8, false)).is_err(),
        "4:2:2 has no probed profile here"
    );
    // The session identity check is full `Av1SeqParams` equality
    // (`info.params != self.seq_params` in `decode_picture`), which
    // carries profile/subsampling/depth: a 420 -> 444 switch under the
    // same sequence names a parameter change, never decodes against the
    // open-time 4:2:0 prober.
    assert_ne!(
        case(1, true, true, 8, false),
        case(1, false, false, 8, false),
        "420 -> 444 at profile 1 changes the session identity"
    );
}

#[test]
fn refusals_name_the_unmirrored_or_unrepresentable_field() {
    let (_au, info) = first_picture();

    // 10-bit sequences open (the probed profile carries the depth, so the
    // format pick requires the 10-bit two-plane format); 12-bit and
    // frame-id sequences refuse at open, naming the reason.
    let mut ten_bit = info.params.clone();
    ten_bit.bit_depth = 10;
    assert!(open_params(&ten_bit).is_ok(), "10-bit 4:2:0 opens");
    let (profile10, _, _) = video_profile_av1(&ten_bit).unwrap();
    assert!(
        profile10.luma_bit_depth == vk::VideoComponentBitDepthFlagsKHR::TYPE_10
            && profile10.chroma_bit_depth == vk::VideoComponentBitDepthFlagsKHR::TYPE_10
    );
    let mut twelve_bit = info.params.clone();
    twelve_bit.bit_depth = 12;
    assert!(matches!(
        open_params(&twelve_bit),
        Err(VkAv1DecodeError::BadParams(why)) if why.contains("12-bit")
    ));
    assert!(
        video_profile_av1(&twelve_bit).is_err(),
        "12-bit has no profile depth here"
    );
    let mut frame_ids = info.params.clone();
    frame_ids.frame_id_numbers_present_flag = true;
    assert!(
        open_params(&frame_ids).is_ok(),
        "frame_id_numbers_present_flag streams are accepted using tracked expectedFrameId"
    );
    let mut with_ids = info.clone();
    with_ids.params.frame_id_numbers_present_flag = true;
    with_ids.frame.expected_frame_id = [42, 41, 40, 39, 38, 37, 36, 0];
    let built_ids = OwnedStdAv1Picture::build(&with_ids).expect("frame-id picture builds");
    assert_eq!(
        built_ids.picture.expectedFrameId,
        [42, 41, 40, 39, 38, 37, 36, 0]
    );

    // Timing flag/data mismatch refuses at params build.
    let mut timing = info.params.clone();
    timing.timing_info_present_flag = true;
    timing.timing_info = None;
    assert!(matches!(
        OwnedStdAv1Params::build(&timing),
        Err(VkAv1DecodeError::BadParams(why)) if why.contains("timing_info")
    ));

    // Show-existing pictures refuse at the decode-submit gate (they never
    // reach it: `decode_picture` routes them to the copy bypass first).
    let mut show_existing = info.clone();
    show_existing.frame.show_existing_frame = true;
    assert!(matches!(
        check_picture_submittable(&show_existing, 1 << 20),
        Err(VkAv1DecodeError::BadParams(why)) if why.contains("show_existing_frame")
    ));

    // Film-grain point counts beyond the std arrays refuse (only when
    // the grain is actually linked, i.e. applied/updated).
    let mut grain = info.clone();
    grain.frame.film_grain.apply_grain = true;
    grain.frame.film_grain.num_y_points = 15;
    assert!(matches!(
        OwnedStdAv1Picture::build(&grain),
        Err(VkAv1DecodeError::BadParams(why)) if why.contains("film grain")
    ));
}

/// The Phase 2 gate: decode the clip's first 30 access units natively
/// and compare the luma hash of the first complete pictures against the
/// software FFmpeg path (`media::VideoDecoder` with no hardware,
/// `Codec::Av1`). A device without video decode reports its caps and
/// returns â€” that is a probe result, not a pass. NEVER RUN HERE: this
/// host is banned from Vulkan decode execution.
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_av1; \
            run with --ignored --nocapture on a suitable host (never the banned one)"]
fn vk_decode_av1_clip_luma_matches_ffmpeg() {
    use sha2::{Digest, Sha256};
    let samples = clip_samples();
    let mut parser = Av1Parser::new();
    let first = parser
        .parse_access_unit(&samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    eprintln!(
        "vk_decode_av1 gate: profile={} level={} max={}x{} bit_depth={}",
        params.seq_profile,
        params.operating_points[0].seq_level_idx,
        params.max_frame_width,
        params.max_frame_height,
        params.bit_depth,
    );
    let mut session = match Session::open(&params, 8 << 20) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("vk_decode_av1 gate: UNSUPPORTED here: {error}");
            return;
        }
    };
    eprintln!(
        "vk_decode_av1 gate: mode={} dpb_format={} output_format={}",
        session.mode(),
        session.core.format.as_raw(),
        session.core.output_format.as_raw()
    );
    const HASHED: usize = 5;
    // Access units may carry several pictures (hidden frames plus a
    // show-existing header): decode each in order, hash only shown
    // pictures, then compare in display (order-hint) order.
    let mut vk_hint_hashes: Vec<(u32, String)> = Vec::new();
    let mut parser = Av1Parser::new();
    for (index, au) in samples.iter().take(30).enumerate() {
        let pictures = parser
            .parse_access_unit_multi(au)
            .unwrap_or_else(|e| panic!("AU {index}: {e}"));
        for info in &pictures {
            let decoded = session
                .decode_picture(au, info)
                .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"));
            if picture_is_shown(info) {
                let plane = session
                    .copy_plane0_to_host(decoded.output_image)
                    .unwrap_or_else(|e| panic!("plane copy AU {index}: {e}"));
                assert_eq!(
                    plane.len(),
                    (params.max_frame_width * params.max_frame_height) as usize
                        * plane0_bytes_per_sample(session.core.output_format),
                    "tight display luma rows (2 bytes/sample at 10-bit)"
                );
                vk_hint_hashes.push((
                    info.frame.order_hint,
                    format!("{:x}", Sha256::digest(&plane)),
                ));
            }
        }
    }
    eprintln!(
        "vk_decode_av1 gate: shown order hints in decode order (first 8): {:?}",
        vk_hint_hashes
            .iter()
            .take(8)
            .map(|(hint, _)| *hint)
            .collect::<Vec<_>>()
    );
    let vk_hashes = display_order_hashes(&vk_hint_hashes, HASHED);
    assert_eq!(
        vk_hashes.len(),
        HASHED,
        "first pictures hashed (decode order): {vk_hint_hashes:?}"
    );
    match ffmpeg_luma_hashes(
        crate::media::Codec::Av1,
        &samples,
        HASHED,
        params.max_frame_width,
        params.max_frame_height,
    ) {
        Some(ffmpeg_hashes) => {
            eprintln!("vk_decode_av1 gate: native hashes  {vk_hashes:?}");
            eprintln!("vk_decode_av1 gate: ffmpeg hashes  {ffmpeg_hashes:?}");
            assert_eq!(vk_hashes, ffmpeg_hashes, "luma must match FFmpeg exactly");
        }
        None => {
            eprintln!(
                "vk_decode_av1 gate: no FFmpeg luma reference available here; \
                 native hashes (stability across runs not compared): {vk_hashes:?}"
            );
        }
    }
}

/// The 10-bit Profile 0 gate: the 8-bit gate above with the Profile 0 fixture. The
/// session must open the 10-bit two-plane output (asserted, never an 8-bit
/// fall-through), and both sides hash true 10-bit luma codes — the Vulkan copy's
/// high-bits words reduced by `vk10_luma_code_bytes`, the software plane by
/// `ffmpeg_luma10_hashes` — so the compare is exact, not a downconvert or a
/// non-zero check. A device without video decode reports its caps and returns.
/// NEVER RUN HERE: this host is banned from Vulkan decode execution.
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_av1 \
            (10-bit 4:2:0); run with --ignored --nocapture on a suitable host \
            (never the banned one)"]
fn vk_decode_av1_profile0_10bit_clip_luma10_matches_ffmpeg() {
    use sha2::{Digest, Sha256};
    let samples = clip10_samples();
    let mut parser = Av1Parser::new();
    let first = parser
        .parse_access_unit(&samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    assert_eq!(params.seq_profile, 0, "Profile 0 fixture");
    assert_eq!(params.bit_depth, 10, "10-bit fixture");
    eprintln!(
        "vk_decode_av1 Profile0-10 gate: profile={} level={} max={}x{} bit_depth={}",
        params.seq_profile,
        params.operating_points[0].seq_level_idx,
        params.max_frame_width,
        params.max_frame_height,
        params.bit_depth,
    );
    let mut session = match Session::open(&params, 8 << 20) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("vk_decode_av1 Profile0-10 gate: UNSUPPORTED here: {error}");
            return;
        }
    };
    assert_eq!(
        session.core.output_format.as_raw(),
        vk::Format::G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16.as_raw(),
        "a Profile 0 10-bit session opens the 10-bit two-plane output, never 8-bit"
    );
    eprintln!(
        "vk_decode_av1 Profile0-10 gate: mode={} dpb_format={} output_format={}",
        session.mode(),
        session.core.format.as_raw(),
        session.core.output_format.as_raw()
    );
    const HASHED: usize = 5;
    // SVT-AV1 packs several coded pictures (hidden frames) and
    // show-existing headers into single access units: decode every
    // picture in order, hash only shown pictures (coded `show_frame`
    // frames and show-existing presentations), then compare against
    // FFmpeg's display-order output by ascending order hint.
    let mut vk_hint_hashes: Vec<(u32, String)> = Vec::new();
    let mut parser = Av1Parser::new();
    for (index, au) in samples.iter().take(30).enumerate() {
        let pictures = parser
            .parse_access_unit_multi(au)
            .unwrap_or_else(|e| panic!("AU {index}: {e}"));
        eprintln!(
            "vk_decode_av1 Profile0-10 gate: AU {index} carries {} picture(s)",
            pictures.len()
        );
        for info in &pictures {
            let decoded = session
                .decode_picture(au, info)
                .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"));
            if picture_is_shown(info) {
                let plane = session
                    .copy_plane0_to_host(decoded.output_image)
                    .unwrap_or_else(|e| panic!("plane copy AU {index}: {e}"));
                assert_eq!(
                    plane.len(),
                    (params.max_frame_width * params.max_frame_height) as usize * 2,
                    "tight display luma rows, 2 bytes/sample at 10-bit"
                );
                vk_hint_hashes.push((
                    info.frame.order_hint,
                    format!("{:x}", Sha256::digest(vk10_luma_code_bytes(&plane))),
                ));
            }
            // A hidden picture's lease drops here: its output slot
            // returns to the pool unused (it stays in the DPB).
        }
    }
    eprintln!(
        "vk_decode_av1 Profile0-10 gate: shown order hints in decode order \
         (first 8): {:?} ({} shown hashed)",
        vk_hint_hashes
            .iter()
            .take(8)
            .map(|(hint, _)| *hint)
            .collect::<Vec<_>>(),
        vk_hint_hashes.len()
    );
    let vk_hashes = display_order_hashes(&vk_hint_hashes, HASHED);
    assert_eq!(
        vk_hashes.len(),
        HASHED,
        "first pictures hashed (decode order): {vk_hint_hashes:?}"
    );
    match ffmpeg_luma10_hashes(
        crate::media::Codec::Av1,
        &samples,
        HASHED,
        params.max_frame_width,
        params.max_frame_height,
    ) {
        Some(ffmpeg_hashes) => {
            eprintln!("vk_decode_av1 Profile0-10 gate: native hashes  {vk_hashes:?}");
            eprintln!("vk_decode_av1 Profile0-10 gate: ffmpeg hashes  {ffmpeg_hashes:?}");
            assert_eq!(
                vk_hashes, ffmpeg_hashes,
                "10-bit luma must match FFmpeg exactly"
            );
        }
        None => {
            eprintln!(
                "vk_decode_av1 Profile0-10 gate: no FFmpeg 10-bit luma reference \
                 available here; native hashes (stability across runs not compared): \
                 {vk_hashes:?}"
            );
        }
    }
}

/// Shared body of the Profile 1 (4:4:4) gates below: decode the fixture
/// natively, assert the session opened the two-plane 4:4:4 output of the
/// fixture's depth (never a 4:2:0 format), hash plane 0 of shown pictures
/// in display (order-hint) order, and compare against the software FFmpeg
/// path's luma (`ffmpeg_luma_hashes` at 8-bit, code-reduced
/// `ffmpeg_luma10_hashes` at 10-bit). A device without video decode
/// reports its caps and returns. NEVER RUN HERE: this host is banned from
/// Vulkan decode execution.
fn run_av1_profile1_gate(ten_bit: bool) {
    use sha2::{Digest, Sha256};
    let samples = clip_profile1_samples(ten_bit);
    let mut parser = Av1Parser::new();
    let first = parser
        .parse_access_unit(&samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    assert_eq!(params.seq_profile, 1, "Profile 1 fixture");
    assert_eq!(params.bit_depth == 10, ten_bit, "fixture depth");
    assert!(
        !params.chroma_subsampling_x && !params.chroma_subsampling_y,
        "Profile 1 fixture is 4:4:4"
    );
    let mut session = match Session::open(&params, 8 << 20) {
        Ok(session) => session,
        Err(error) => {
            eprintln!(
                "vk_decode_av1 Profile1{} gate: UNSUPPORTED here: {error}",
                if ten_bit { "-10" } else { "" }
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
        "a Profile 1 session opens the two-plane 4:4:4 output of its depth, never 4:2:0"
    );
    eprintln!(
        "vk_decode_av1 Profile1 gate: mode={} dpb_format={} output_format={}",
        session.mode(),
        session.core.format.as_raw(),
        session.core.output_format.as_raw()
    );
    const HASHED: usize = 5;
    let mut vk_hint_hashes: Vec<(u32, String)> = Vec::new();
    let mut parser = Av1Parser::new();
    for (index, au) in samples.iter().take(30).enumerate() {
        let pictures = parser
            .parse_access_unit_multi(au)
            .unwrap_or_else(|e| panic!("AU {index}: {e}"));
        for info in &pictures {
            let decoded = session
                .decode_picture(au, info)
                .unwrap_or_else(|e| panic!("native decode AU {index}: {e}"));
            if picture_is_shown(info) {
                let plane = session
                    .copy_plane0_to_host(decoded.output_image)
                    .unwrap_or_else(|e| panic!("plane copy AU {index}: {e}"));
                let sample_bytes = plane0_bytes_per_sample(session.core.output_format);
                assert_eq!(
                    plane.len(),
                    (params.max_frame_width * params.max_frame_height) as usize * sample_bytes,
                    "tight display luma rows ({sample_bytes} bytes/sample)"
                );
                let digest = if ten_bit {
                    Sha256::digest(vk10_luma_code_bytes(&plane))
                } else {
                    Sha256::digest(&plane)
                };
                vk_hint_hashes.push((info.frame.order_hint, format!("{digest:x}")));
            }
        }
    }
    let vk_hashes = display_order_hashes(&vk_hint_hashes, HASHED);
    assert_eq!(
        vk_hashes.len(),
        HASHED,
        "first pictures hashed (decode order): {vk_hint_hashes:?}"
    );
    let ffmpeg_hashes = if ten_bit {
        ffmpeg_luma10_hashes(
            crate::media::Codec::Av1,
            &samples,
            HASHED,
            params.max_frame_width,
            params.max_frame_height,
        )
    } else {
        ffmpeg_luma_hashes(
            crate::media::Codec::Av1,
            &samples,
            HASHED,
            params.max_frame_width,
            params.max_frame_height,
        )
    };
    match ffmpeg_hashes {
        Some(ffmpeg_hashes) => {
            eprintln!("vk_decode_av1 Profile1 gate: native hashes  {vk_hashes:?}");
            eprintln!("vk_decode_av1 Profile1 gate: ffmpeg hashes  {ffmpeg_hashes:?}");
            assert_eq!(vk_hashes, ffmpeg_hashes, "luma must match FFmpeg exactly");
        }
        None => {
            eprintln!(
                "vk_decode_av1 Profile1 gate: no FFmpeg luma reference available here; \
                 native hashes (stability across runs not compared): {vk_hashes:?}"
            );
        }
    }
}

/// The 8-bit Profile 1 gate (see `run_av1_profile1_gate`): the session
/// must lease `G8_B8R8_2PLANE_444_UNORM` and plane-0 hashes must match
/// FFmpeg's software `yuv444p` luma exactly. Presenter sampling of the
/// 4:4:4 image is not gate-verified here (decode-to-output readback only).
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_av1 \
            (8-bit 4:4:4); run with --ignored --nocapture on a suitable host \
            (never the banned one)"]
fn vk_decode_av1_profile1_clip_luma_matches_ffmpeg() {
    run_av1_profile1_gate(false);
}

/// The 10-bit Profile 1 gate (see `run_av1_profile1_gate`): the session
/// must lease `G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16` and true 10-bit
/// luma codes must match FFmpeg's software `yuv444p10le` plane exactly.
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_av1 \
            (10-bit 4:4:4); run with --ignored --nocapture on a suitable host \
            (never the banned one)"]
fn vk_decode_av1_profile1_10bit_clip_luma10_matches_ffmpeg() {
    run_av1_profile1_gate(true);
}

/// DIAGNOSTIC (temporary probe, kept ignored with its test below): shared
/// core of the probe's host copies. Copies `src_aspect` of `src_image`
/// (one layer at `src_layer`, resting in `src_layout` with `src_access`)
/// into LINEAR staging of `staging_format` and extracts tight display
/// rows exactly like the gate (`vk10_luma_code_bytes` hashes downstream).
/// Adaptation of `copy_plane0_to_host`: the caller names the source's
/// resting role (DPB `VIDEO_DECODE_DPB_KHR`/READ|WRITE vs output pool's
/// `VIDEO_DECODE_DST_KHR`/WRITE) so the range/access and restore barriers
/// match it. Submits reuse the session's fenced `run_copy_submit` on the
/// copy queue with the same release/acquire family hand-off the old
/// show-existing copy ran when the copy family differs. With
/// `whole_image` the source aspect is COLOR into same-format staging and
/// the extraction is plane 0 of that staging read at its LINEAR pitch
/// (packed bytes, full pitch rows, bounded by the allocation) instead of
/// display-cropped R16 rows. Returns the plane plus the staging
/// `(offset, pitch, row_bytes)` actually used for extraction.
/// `staging_extent`/`copy_extent` name the staging image and copy sizes
/// (coded plane 0 by default at the call sites; the coded/display half
/// extents for plane-1 reads), `dst_aspect` the copy's destination
/// aspect, and `extract_aspect`/`extract_rows`/`extract_row_bytes` the
/// extraction shape (`extract_row_bytes` only in display-cropped mode).
#[allow(clippy::too_many_arguments)]
fn probe_plane0_to_host_from(
    session: &mut Session,
    src_image: vk::Image,
    src_layer: u32,
    src_layout: vk::ImageLayout,
    src_access: vk::AccessFlags2,
    src_aspect: vk::ImageAspectFlags,
    staging_format: vk::Format,
    whole_image: bool,
    staging_extent: vk::Extent2D,
    copy_extent: vk::Extent2D,
    dst_aspect: vk::ImageAspectFlags,
    extract_aspect: vk::ImageAspectFlags,
    extract_rows: usize,
    extract_row_bytes: usize,
) -> Result<(Vec<u8>, u64, u64, usize)> {
    session.core.drain_ring()?;
    // SAFETY: plain Vulkan calls on this session's device; every submit
    // is fenced via `run_copy_submit`, staging is destroyed here or parked
    // in `session.pending_staging` on timeout.
    unsafe {
        if session.core.fence_in_flight.load(Ordering::Acquire) {
            session.core.submit_ctx().wait_fence()?;
        }
        // SAFETY: `fence_in_flight` is now false (either waited above or cleared
        // by an earlier successful `wait_fence`), so any parked staging is idle.
        vk_common::destroy_pending_staging(&session.core.device, &mut session.core.pending_staging);
        struct ProbeStagingGuard<'a> {
            device: &'a ash::Device,
            staging: vk::Image,
            memory: Option<vk::DeviceMemory>,
            mapped: bool,
            leaked: bool,
        }
        impl Drop for ProbeStagingGuard<'_> {
            fn drop(&mut self) {
                if self.leaked {
                    return;
                }
                // SAFETY: `staging` and `memory` were created here on `self.device`
                // and are not referenced by any in-flight GPU work unless `leaked`.
                unsafe {
                    if self.mapped
                        && let Some(memory) = self.memory
                    {
                        self.device.unmap_memory(memory);
                    }
                    self.device.destroy_image(self.staging, None);
                    if let Some(memory) = self.memory {
                        self.device.free_memory(memory, None);
                    }
                }
            }
        }
        let staging = session.core.device.create_image(
            &vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(staging_format)
                .extent(vk::Extent3D {
                    width: staging_extent.width,
                    height: staging_extent.height,
                    depth: 1,
                })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::LINEAR)
                .usage(vk::ImageUsageFlags::TRANSFER_DST)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .initial_layout(vk::ImageLayout::UNDEFINED),
            None,
        )?;
        let mut guard = ProbeStagingGuard {
            device: &session.core.device,
            staging,
            memory: None,
            mapped: false,
            leaked: false,
        };
        let requirements = session.core.device.get_image_memory_requirements(staging);
        let mem_props = session
            .core
            .instance
            .get_physical_device_memory_properties(session.core.physical_device);
        let (memory_type, is_coherent) = if let Some(idx) = find_memory_type(
            &mem_props,
            requirements.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        ) {
            (idx, true)
        } else if let Some(idx) = find_memory_type(
            &mem_props,
            requirements.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE,
        ) {
            (idx, false)
        } else {
            return unsupported("probe: no host-visible memory type for staging");
        };
        let memory = session.core.device.allocate_memory(
            &vk::MemoryAllocateInfo::default()
                .allocation_size(requirements.size)
                .memory_type_index(memory_type),
            None,
        )?;
        guard.memory = Some(memory);
        session.core.device.bind_image_memory(staging, memory, 0)?;
        let barrier_range = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: src_layer,
            layer_count: 1,
        };
        let barrier = |img: vk::Image,
                       range: vk::ImageSubresourceRange,
                       src_stage: vk::PipelineStageFlags2,
                       src_access: vk::AccessFlags2,
                       dst_stage: vk::PipelineStageFlags2,
                       dst_access: vk::AccessFlags2,
                       old_layout: vk::ImageLayout,
                       new_layout: vk::ImageLayout,
                       src_family: u32,
                       dst_family: u32| {
            vk::ImageMemoryBarrier2::default()
                .src_stage_mask(src_stage)
                .src_access_mask(src_access)
                .dst_stage_mask(dst_stage)
                .dst_access_mask(dst_access)
                .old_layout(old_layout)
                .new_layout(new_layout)
                .src_queue_family_index(src_family)
                .dst_queue_family_index(dst_family)
                .image(img)
                .subresource_range(range)
        };
        const DECODE: vk::PipelineStageFlags2 = vk::PipelineStageFlags2::VIDEO_DECODE_KHR;
        // The resting decode access of the source (READ|WRITE for a DPB
        // slot, WRITE for an output-pool image); every barrier below
        // names it through this one variable.
        let read_write = src_access;
        const COPY_STAGE: vk::PipelineStageFlags2 = vk::PipelineStageFlags2::COPY;
        const TREAD: vk::AccessFlags2 = vk::AccessFlags2::TRANSFER_READ;
        const TWRITE: vk::AccessFlags2 = vk::AccessFlags2::TRANSFER_WRITE;
        // The source's resting layout, restored by the post barriers.
        let dpb_layout = src_layout;
        let ignored = vk::QUEUE_FAMILY_IGNORED;
        let copy = vk::ImageCopy {
            src_subresource: vk::ImageSubresourceLayers {
                aspect_mask: src_aspect,
                mip_level: 0,
                base_array_layer: src_layer,
                layer_count: 1,
            },
            dst_subresource: vk::ImageSubresourceLayers {
                aspect_mask: dst_aspect,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            src_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
            dst_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
            extent: vk::Extent3D {
                width: copy_extent.width,
                height: copy_extent.height,
                depth: 1,
            },
        };
        let staging_pre = barrier(
            staging,
            color_range(),
            vk::PipelineStageFlags2::ALL_COMMANDS,
            vk::AccessFlags2::empty(),
            COPY_STAGE,
            TWRITE,
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            ignored,
            ignored,
        );
        let result = if session.core.copy_family == session.core.queue_family {
            let pre = [
                barrier(
                    src_image,
                    barrier_range,
                    DECODE,
                    read_write,
                    COPY_STAGE,
                    TREAD,
                    dpb_layout,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    ignored,
                    ignored,
                ),
                staging_pre,
            ];
            let post = [barrier(
                src_image,
                barrier_range,
                COPY_STAGE,
                TREAD,
                DECODE,
                read_write,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                dpb_layout,
                ignored,
                ignored,
            )];
            session.run_copy_submit(
                session.core.copy_commands,
                session.core.copy_queue,
                src_image,
                staging,
                &pre,
                &[copy],
                &post,
                None,
            )
        } else if dpb_layout == vk::ImageLayout::VIDEO_DECODE_DST_KHR {
            // Output-pool images are CONCURRENT across decode + copy families:
            // stay on `copy_queue` with `QUEUE_FAMILY_IGNORED` and queue-valid
            // stages (never `VIDEO_DECODE_KHR` on the copy queue).
            let pre = [
                readback_pre_copy_barrier(src_image, barrier_range, false),
                staging_pre,
            ];
            let post = [readback_post_copy_barrier(src_image, barrier_range, false)];
            session.run_copy_submit(
                session.core.copy_commands,
                session.core.copy_queue,
                src_image,
                staging,
                &pre,
                &[copy],
                &post,
                None,
            )
        } else {
            // DPB images are EXCLUSIVE to `queue_family`: symmetric two-sided QFOT
            // with `NONE/NONE` on release dst and acquire src and matching layouts.
            let release = [barrier(
                src_image,
                barrier_range,
                DECODE,
                read_write,
                vk::PipelineStageFlags2::NONE,
                vk::AccessFlags2::NONE,
                dpb_layout,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                session.core.queue_family,
                session.core.copy_family,
            )];
            let mut done = session.run_copy_submit(
                session.core.commands,
                session.core.queue,
                src_image,
                staging,
                &release,
                &[],
                &[],
                None,
            );
            if done.is_ok() {
                let acquire = [
                    barrier(
                        src_image,
                        barrier_range,
                        vk::PipelineStageFlags2::NONE,
                        vk::AccessFlags2::NONE,
                        COPY_STAGE,
                        TREAD,
                        dpb_layout,
                        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        session.core.queue_family,
                        session.core.copy_family,
                    ),
                    staging_pre,
                ];
                let release_back = [barrier(
                    src_image,
                    barrier_range,
                    COPY_STAGE,
                    TREAD,
                    vk::PipelineStageFlags2::NONE,
                    vk::AccessFlags2::NONE,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    dpb_layout,
                    session.core.copy_family,
                    session.core.queue_family,
                )];
                done = session.run_copy_submit(
                    session.core.copy_commands,
                    session.core.copy_queue,
                    src_image,
                    staging,
                    &acquire,
                    &[copy],
                    &release_back,
                    None,
                );
            }
            if done.is_ok() {
                let acquire_back = [barrier(
                    src_image,
                    barrier_range,
                    vk::PipelineStageFlags2::NONE,
                    vk::AccessFlags2::NONE,
                    DECODE,
                    read_write,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    dpb_layout,
                    session.core.copy_family,
                    session.core.queue_family,
                )];
                done = session.run_copy_submit(
                    session.core.commands,
                    session.core.queue,
                    src_image,
                    staging,
                    &acquire_back,
                    &[],
                    &[],
                    None,
                );
            }
            done
        };
        if let Err(e) = result {
            if session.core.fence_in_flight.load(Ordering::Acquire)
                && !matches!(e, VkAv1DecodeError::Vulkan(vk::Result::ERROR_DEVICE_LOST))
            {
                guard.leaked = true;
                drop(guard);
                session
                    .core
                    .pending_staging
                    .push(vk_common::PendingStaging {
                        image: staging,
                        memory,
                    });
            }
            return Err(e);
        }
        // Extraction shape: the per-plane read keeps the gate's
        // display-cropped rows off the COLOR layout of the R16 staging;
        // the whole-image read takes plane 0 of the same-format LINEAR
        // staging at its own (LINEAR-valid) PLANE_0 layout, full pitch
        // rows bounded by the allocation so a surprising pitch cannot
        // read out of bounds.
        let (layout, rows, row_bytes) = if whole_image {
            let layout = session.core.device.get_image_subresource_layout(
                staging,
                vk::ImageSubresource {
                    aspect_mask: extract_aspect,
                    mip_level: 0,
                    array_layer: 0,
                },
            );
            let pitch = layout.row_pitch as usize;
            let available = (requirements.size as usize).saturating_sub(layout.offset as usize);
            let rows = available
                .checked_div(pitch)
                .map_or(0, |by_pitch| extract_rows.min(by_pitch));
            (layout, rows, pitch)
        } else {
            let layout = session.core.device.get_image_subresource_layout(
                staging,
                vk::ImageSubresource {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    array_layer: 0,
                },
            );
            (layout, extract_rows, extract_row_bytes)
        };
        let (staging_offset, staging_pitch) = (layout.offset, layout.row_pitch);
        let alloc_size =
            usize::try_from(requirements.size).map_err(|_| VkAv1DecodeError::Overflow)?;
        let offset_usize =
            usize::try_from(staging_offset).map_err(|_| VkAv1DecodeError::Overflow)?;
        let pitch_usize = usize::try_from(staging_pitch).map_err(|_| VkAv1DecodeError::Overflow)?;
        let total_bytes = row_bytes
            .checked_mul(rows)
            .ok_or(VkAv1DecodeError::Overflow)?;
        if rows > 0 {
            let last_row_end = (rows - 1)
                .checked_mul(pitch_usize)
                .and_then(|span| offset_usize.checked_add(span))
                .and_then(|start| start.checked_add(row_bytes))
                .ok_or(VkAv1DecodeError::Overflow)?;
            if last_row_end > alloc_size {
                return unsupported(format!(
                    "probe staging layout end ({last_row_end}) exceeds allocation ({alloc_size})"
                ));
            }
        }
        let mapped = session.core.device.map_memory(
            memory,
            0,
            vk::WHOLE_SIZE,
            vk::MemoryMapFlags::empty(),
        )?;
        guard.mapped = true;
        if !is_coherent {
            session.core.device.invalidate_mapped_memory_ranges(&[
                vk::MappedMemoryRange::default()
                    .memory(memory)
                    .offset(0)
                    .size(vk::WHOLE_SIZE),
            ])?;
        }
        let base = mapped.cast::<u8>();
        let mut plane = Vec::with_capacity(total_bytes);
        for y in 0..rows {
            let start = offset_usize + y * pitch_usize;
            // SAFETY: copy fence completed with COPY->HOST barrier, non-coherent
            // memory was invalidated above, and `last_row_end <= alloc_size`
            // verified bounds before slicing.
            let row = std::slice::from_raw_parts(base.add(start), row_bytes);
            plane.extend_from_slice(row);
        }
        drop(guard);
        Ok((plane, staging_offset, staging_pitch, row_bytes))
    }
}

/// DPB-direct plane-0 read of slot `dpb` (the probe's original check):
/// the source rests in `VIDEO_DECODE_DPB_KHR` with READ|WRITE decode
/// access, at the layer the production copy derives
/// (`dpb_view_and_layer`). Returns plane + `(src_image, src_layer,
/// images-vec-index, staging_offset, staging_pitch, row_bytes)`.
type ProbeDpbPlaneRead = (Vec<u8>, vk::Image, u32, usize, u64, u64, usize);

fn probe_plane0_from_dpb_to_host(session: &mut Session, dpb: usize) -> Result<ProbeDpbPlaneRead> {
    let (src_image, _) = session.dpb_image_and_layers(dpb);
    let (_, src_layer) = session.dpb_view_and_layer(dpb);
    let vec_idx = if session.is_layered() { 0 } else { dpb };
    let read_write =
        vk::AccessFlags2::VIDEO_DECODE_READ_KHR | vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR;
    let coded = session.core.coded;
    let (plane, offset, pitch, row_bytes) = probe_plane0_to_host_from(
        session,
        src_image,
        src_layer,
        pool_initial_layout(true),
        read_write,
        vk::ImageAspectFlags::PLANE_0,
        plane_staging_format(session.core.output_format, 0),
        false,
        coded,
        coded,
        vk::ImageAspectFlags::COLOR,
        vk::ImageAspectFlags::PLANE_0,
        session.core.display.1 as usize,
        session.core.display.0 as usize * plane0_bytes_per_sample(session.core.output_format),
    )?;
    Ok((
        plane, src_image, src_layer, vec_idx, offset, pitch, row_bytes,
    ))
}

/// Output-image plane-0 read with the same extraction-core shape as the
/// DPB-direct read, so the byte diagnostics compare like with like: the
/// source rests in `VIDEO_DECODE_DST_KHR` with WRITE decode access, at
/// layer 0. Returns `(plane, staging_offset, staging_pitch, row_bytes)`.
fn probe_plane0_from_output_to_host(
    session: &mut Session,
    image: vk::Image,
) -> Result<(Vec<u8>, u64, u64, usize)> {
    let coded = session.core.coded;
    probe_plane0_to_host_from(
        session,
        image,
        0,
        pool_initial_layout(false),
        vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR,
        vk::ImageAspectFlags::PLANE_0,
        plane_staging_format(session.core.output_format, 0),
        false,
        coded,
        coded,
        vk::ImageAspectFlags::COLOR,
        vk::ImageAspectFlags::PLANE_0,
        session.core.display.1 as usize,
        session.core.display.0 as usize * plane0_bytes_per_sample(session.core.output_format),
    )
}

/// DPB-direct plane-1 read of slot `dpb` (the packed-stream
/// counterpart of `probe_plane0_from_dpb_to_host`): same-format LINEAR
/// staging, PLANE_1 aspect copy at the coded half extent into the
/// staging's PLANE_1, read back at that plane's LINEAR pitch rows.
/// Returns `(plane, staging_offset, staging_pitch, row_bytes)` with
/// `row_bytes` the full pitch. Diagnostic only.
fn probe_plane1_from_dpb_to_host(
    session: &mut Session,
    dpb: usize,
) -> Result<(Vec<u8>, u64, u64, usize)> {
    let (src_image, _) = session.dpb_image_and_layers(dpb);
    let (_, src_layer) = session.dpb_view_and_layer(dpb);
    let read_write =
        vk::AccessFlags2::VIDEO_DECODE_READ_KHR | vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR;
    let half = vk::Extent2D {
        width: session.core.coded.width.div_ceil(2),
        height: session.core.coded.height.div_ceil(2),
    };
    probe_plane0_to_host_from(
        session,
        src_image,
        src_layer,
        pool_initial_layout(true),
        read_write,
        vk::ImageAspectFlags::PLANE_1,
        session.core.format,
        true,
        session.core.coded,
        half,
        vk::ImageAspectFlags::PLANE_1,
        vk::ImageAspectFlags::PLANE_1,
        half.height as usize,
        0,
    )
}

/// Output-image plane-1 read (the lease counterpart): PLANE_1 of the
/// output copy into `R16G16` LINEAR staging at the display chroma
/// extent, display-cropped tight rows (B/R words interleaved).
/// Diagnostic only.
fn probe_plane1_from_output_to_host(
    session: &mut Session,
    image: vk::Image,
) -> Result<(Vec<u8>, u64, u64, usize)> {
    let chroma = vk::Extent2D {
        width: session.core.display.0.div_ceil(2),
        height: session.core.display.1.div_ceil(2),
    };
    probe_plane0_to_host_from(
        session,
        image,
        0,
        pool_initial_layout(false),
        vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR,
        vk::ImageAspectFlags::PLANE_1,
        vk::Format::R16G16_UNORM,
        false,
        chroma,
        chroma,
        vk::ImageAspectFlags::COLOR,
        vk::ImageAspectFlags::PLANE_1,
        chroma.height as usize,
        chroma.width as usize * 4,
    )
}

/// ONE alternative read of DPB slot `dpb`: a whole-image single
/// COLOR-aspect copy (no per-plane split) into same-format LINEAR
/// staging, plane 0 then read back at the staging's packed LINEAR
/// layout. If this agrees with the lease/FFmpeg while the per-plane
/// read does not, the per-plane copy regions are the bug; if it
/// disagrees the same way, the DPB image's own memory layout is the
/// suspect. Returns `(packed_plane0, staging_offset, staging_pitch,
/// row_bytes)` where `row_bytes` is the full staging pitch.
fn probe_whole_color_from_dpb_to_host(
    session: &mut Session,
    dpb: usize,
) -> Result<(Vec<u8>, u64, u64, usize)> {
    let (src_image, _) = session.dpb_image_and_layers(dpb);
    let (_, src_layer) = session.dpb_view_and_layer(dpb);
    let read_write =
        vk::AccessFlags2::VIDEO_DECODE_READ_KHR | vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR;
    probe_plane0_to_host_from(
        session,
        src_image,
        src_layer,
        pool_initial_layout(true),
        read_write,
        vk::ImageAspectFlags::COLOR,
        session.core.format,
        true,
        session.core.coded,
        session.core.coded,
        vk::ImageAspectFlags::COLOR,
        vk::ImageAspectFlags::PLANE_0,
        session.core.coded.height as usize,
        0,
    )
}

/// Lowercase hex of the first `max` bytes, space-separated (probe dumps).
fn probe_hex_prefix(bytes: &[u8], max: usize) -> String {
    bytes
        .iter()
        .take(max)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Hex of the first `max` bytes of plane row `row` (tight rows of
/// `row_bytes`), or `<oob>` past the end. Diagnostic only.
fn probe_row_prefix(plane: &[u8], row_bytes: usize, row: usize, max: usize) -> String {
    if row_bytes == 0 {
        return "<no-rows>".to_owned();
    }
    plane
        .chunks_exact(row_bytes)
        .nth(row)
        .map_or_else(|| "<oob>".to_owned(), |r| probe_hex_prefix(r, max))
}

/// Per-row SHA-256 match summary between two tight planes: how many rows
/// hash identically, and the first mismatching row index. Diagnostic only.
fn probe_row_match_summary(a: &[u8], b: &[u8], row_bytes: usize) -> String {
    use sha2::{Digest, Sha256};
    if row_bytes == 0 {
        return "rows=0 (row_bytes=0)".to_owned();
    }
    let mut matches = 0usize;
    let mut first_mismatch: Option<usize> = None;
    let mut rows = 0usize;
    for (y, (ra, rb)) in a
        .chunks_exact(row_bytes)
        .zip(b.chunks_exact(row_bytes))
        .enumerate()
    {
        rows += 1;
        if Sha256::digest(ra) == Sha256::digest(rb) {
            matches += 1;
        } else if first_mismatch.is_none() {
            first_mismatch = Some(y);
        }
    }
    format!(
        "rows={rows} match={matches} mismatch={} first_mismatch={first_mismatch:?} \
         a_len={} b_len={}",
        rows - matches,
        a.len(),
        b.len()
    )
}

/// Per-row SHA-256 digests of the reduced 10-bit code bytes of a tight
/// Vulkan plane row set (the representation FFmpeg row hashes use).
fn probe_reduced_row_hashes(plane: &[u8], row_bytes: usize) -> Vec<String> {
    use sha2::{Digest, Sha256};
    if row_bytes == 0 {
        return Vec::new();
    }
    plane
        .chunks_exact(row_bytes)
        .map(|r| format!("{:x}", Sha256::digest(vk10_luma_code_bytes(r))))
        .collect()
}

/// Match count + first mismatch between two per-row digest lists.
fn probe_row_hash_compare(label: &str, mine: &[String], ffmpeg: &[String]) -> String {
    let rows = mine.len().min(ffmpeg.len());
    let matches = mine[..rows]
        .iter()
        .zip(&ffmpeg[..rows])
        .filter(|(x, y)| x == y)
        .count();
    let first_mismatch = (0..rows).find(|&y| mine[y] != ffmpeg[y]);
    format!(
        "{label}: rows={rows} match={matches} mismatch={} first_mismatch={first_mismatch:?}",
        rows - matches
    )
}

/// Per-row SHA-256 digests (reduced 10-bit codes) of the first `count`
/// software-decoded pictures, in emission order — the row-level oracle
/// `ffmpeg_luma10_hashes` computes whole-plane hashes from, kept per row
/// for the probe's byte diagnostics. `None` when no usable reference.
fn probe_ffmpeg_luma10_row_hashes(
    samples: &[Vec<u8>],
    count: usize,
    display_width: u32,
    display_height: u32,
) -> Option<Vec<Vec<String>>> {
    use sha2::{Digest, Sha256};
    let mut decoder = crate::media::VideoDecoder::open(
        crate::media::Codec::Av1,
        crate::media::Hardware::None,
        2,
        false,
    )
    .ok()?;
    let mut frames = Vec::new();
    for (index, sample) in samples.iter().enumerate() {
        if frames.len() >= count {
            break;
        }
        let pts = index as i64;
        let mut status = decoder.send(sample, pts);
        if status == crate::media::AGAIN {
            while matches!(decoder.receive(), crate::media::Received::Frame(_)) {}
            status = decoder.send(sample, pts);
        }
        if status < 0 {
            return None;
        }
        loop {
            match decoder.receive() {
                crate::media::Received::Frame(frame) => {
                    if frames.len() < count {
                        let info = frame.info();
                        if info.data[0].is_null() || info.linesize[0] <= 0 || info.ten_bit == 0 {
                            return None;
                        }
                        let high_bits = match info.kind {
                            crate::media::FRAME_YUV420P10 | crate::media::FRAME_YUV444P10 => false,
                            crate::media::FRAME_P010 => true,
                            _ => return None,
                        };
                        let rows = (info.height.max(0) as usize).min(display_height as usize);
                        let width = (display_width as usize * 2).min(info.linesize[0] as usize);
                        let mut frame_rows = Vec::with_capacity(rows);
                        // SAFETY: the software frame's plane 0 is host memory of
                        // linesize[0] x height, live while `frame` is (same
                        // contract as `ffmpeg_luma10_hashes`).
                        unsafe {
                            for y in 0..rows {
                                let start = info.data[0].add(y * info.linesize[0] as usize);
                                let row = std::slice::from_raw_parts(start, width);
                                let mut digest = Sha256::new();
                                for word in row.as_chunks::<2>().0 {
                                    let stored = u16::from_le_bytes(*word);
                                    let code = if high_bits {
                                        stored >> 6
                                    } else {
                                        stored & 0x3FF
                                    };
                                    digest.update(code.to_le_bytes());
                                }
                                frame_rows.push(format!("{:x}", digest.finalize()));
                            }
                        }
                        frames.push(frame_rows);
                    }
                }
                crate::media::Received::None => break,
                crate::media::Received::Error => return None,
            }
        }
    }
    (frames.len() == count).then_some(frames)
}

/// Unpacks `count` LSB-first bit-packed 10-bit samples from a continuous
/// byte stream (sample 0 in the low bits of byte 0, no per-sample or
/// per-row padding). A short stream zero-pads the tail so match counts
/// stay comparable; the packed DPB layout the laptop probe reads is the
/// hardware's bit-packed surface, not the format's 16-bit words.
/// Diagnostic only.
fn unpack_lsb_packed10(bytes: &[u8], count: usize) -> Vec<u16> {
    let mut out = Vec::with_capacity(count);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in bytes {
        if out.len() >= count {
            break;
        }
        acc |= u32::from(byte) << bits;
        bits += 8;
        while bits >= 10 && out.len() < count {
            out.push((acc & 0x3FF) as u16);
            acc >>= 10;
            bits -= 10;
        }
    }
    out.resize(count, 0);
    out
}

/// Decodes `count` continuous LSB-first fields of `field_bits` bits
/// from `bytes` (short streams zero-pad the tail). Diagnostic only.
fn probe_decode_lsb_fields(bytes: &[u8], field_bits: u32, count: usize) -> Vec<u16> {
    let mut out = Vec::with_capacity(count);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in bytes {
        if out.len() >= count {
            break;
        }
        acc |= u32::from(byte) << bits;
        bits += 8;
        while bits >= field_bits && out.len() < count {
            out.push((acc & ((1u32 << field_bits) - 1)) as u16);
            acc >>= field_bits;
            bits -= field_bits;
        }
    }
    out.resize(count, 0);
    out
}

/// Decodes `count` continuous MSB-first 10-bit samples (bits taken
/// most-significant first from each byte, value built MSB-first).
/// Diagnostic only.
fn probe_decode_msb10(bytes: &[u8], count: usize) -> Vec<u16> {
    let mut out = Vec::with_capacity(count);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &byte in bytes {
        if out.len() >= count {
            break;
        }
        acc = (acc << 8) | u32::from(byte);
        bits += 8;
        while bits >= 10 && out.len() < count {
            let shift = bits - 10;
            out.push(((acc >> shift) & 0x3FF) as u16);
            acc &= (1u32 << shift) - 1;
            bits -= 10;
        }
    }
    out.resize(count, 0);
    out
}

/// Sample-for-sample match counts over the first three rows for the
/// candidate DPB transfer-read interpretations scored against the
/// lease's expanded samples (`>> 6` codes): (a) LSB-first continuous
/// 10-bit, (b) MSB-first continuous 10-bit, (c)/(d) the format's
/// specified expanded-u16-LE layout, (e) expanded-u16-BE, (f)
/// bit-reversed bytes then LSB-first 10-bit, (g) LSB-first continuous
/// 12-bit fields masked to 10 bits — each bitstream candidate also in
/// its per-row-reset form, since a copy engine writing packed rows
/// into a staging pitch resets field alignment per row. Diagnostic
/// only.
struct ProbeCandidateScores {
    total: usize,
    lsb10_cont: usize,
    lsb10_row: usize,
    msb10_cont: usize,
    msb10_row: usize,
    spec_le: usize,
    spec_be: usize,
    bitrev_cont: usize,
    bitrev_row: usize,
    lsb12mask_cont: usize,
    lsb12mask_row: usize,
}

impl ProbeCandidateScores {
    fn best(&self) -> usize {
        self.lsb10_cont
            .max(self.lsb10_row)
            .max(self.msb10_cont)
            .max(self.msb10_row)
            .max(self.spec_le)
            .max(self.spec_be)
            .max(self.bitrev_cont)
            .max(self.bitrev_row)
            .max(self.lsb12mask_cont)
            .max(self.lsb12mask_row)
    }
}

fn probe_candidate_scores(
    dpb: &[u8],
    dpb_pitch: usize,
    lease: &[u8],
    lease_row_bytes: usize,
    texels_per_row: usize,
    components: usize,
) -> Option<ProbeCandidateScores> {
    if dpb_pitch == 0 || lease_row_bytes == 0 || !lease_row_bytes.is_multiple_of(2) {
        return None;
    }
    let samples_per_row = texels_per_row.checked_mul(components)?;
    let lease_words_per_row = lease_row_bytes / 2;
    if samples_per_row == 0 || lease_words_per_row < samples_per_row {
        return None;
    }
    let scored_rows = (lease.len() / lease_row_bytes).min(3);
    if scored_rows == 0 || dpb.len() < scored_rows.checked_mul(dpb_pitch)? {
        return None;
    }
    let total = scored_rows * samples_per_row;
    let lease_codes: Vec<u16> = (0..scored_rows)
        .flat_map(|y| {
            let row = &lease[y * lease_row_bytes..(y + 1) * lease_row_bytes];
            row.as_chunks::<2>()
                .0
                .iter()
                .take(samples_per_row)
                .map(|word| u16::from_le_bytes(*word) >> 6)
                .collect::<Vec<_>>()
        })
        .collect();
    let stream = &dpb[..scored_rows * dpb_pitch];
    let matches = |decoded: &[u16]| {
        decoded
            .iter()
            .zip(&lease_codes)
            .filter(|(a, b)| a == b)
            .count()
    };
    let row_matches = |decode_row: &dyn Fn(&[u8], usize) -> Vec<u16>| -> usize {
        (0..scored_rows)
            .map(|y| {
                let row = &dpb[y * dpb_pitch..(y + 1) * dpb_pitch];
                let decoded = decode_row(row, samples_per_row);
                decoded
                    .iter()
                    .zip(&lease_codes[y * samples_per_row..(y + 1) * samples_per_row])
                    .filter(|(a, b)| a == b)
                    .count()
            })
            .sum()
    };
    let bitrev_stream: Vec<u8> = stream.iter().map(|b| b.reverse_bits()).collect();
    let spec = |big_endian: bool| -> usize {
        (0..scored_rows)
            .map(|y| {
                let row = &dpb[y * dpb_pitch..(y + 1) * dpb_pitch];
                (0..samples_per_row)
                    .filter(|&j| {
                        row.get(2 * j..2 * j + 2).is_some_and(|w| {
                            let word = if big_endian {
                                u16::from_be_bytes([w[0], w[1]])
                            } else {
                                u16::from_le_bytes([w[0], w[1]])
                            };
                            (word >> 6) == lease_codes[y * samples_per_row + j]
                        })
                    })
                    .count()
            })
            .sum()
    };
    Some(ProbeCandidateScores {
        total,
        lsb10_cont: matches(&probe_decode_lsb_fields(stream, 10, total)),
        lsb10_row: row_matches(&|row, n| probe_decode_lsb_fields(row, 10, n)),
        msb10_cont: matches(&probe_decode_msb10(stream, total)),
        msb10_row: row_matches(&|row, n| probe_decode_msb10(row, n)),
        spec_le: spec(false),
        spec_be: spec(true),
        bitrev_cont: matches(&probe_decode_lsb_fields(&bitrev_stream, 10, total)),
        bitrev_row: row_matches(&|row, n| {
            let reversed: Vec<u8> = row.iter().map(|b| b.reverse_bits()).collect();
            probe_decode_lsb_fields(&reversed, 10, n)
        }),
        lsb12mask_cont: matches(
            &probe_decode_lsb_fields(stream, 12, total)
                .iter()
                .map(|v| v & 0x3FF)
                .collect::<Vec<_>>(),
        ),
        lsb12mask_row: row_matches(&|row, n| {
            probe_decode_lsb_fields(row, 12, n)
                .iter()
                .map(|v| v & 0x3FF)
                .collect()
        }),
    })
}

fn probe_print_candidate_scores(tag: &str, s: &ProbeCandidateScores) {
    let pct = |m: usize| m * 100 / s.total.max(1);
    eprintln!(
        "probe-cand {tag}: total={} lsb10_cont={}({}%) lsb10_row={}({}%) \
         msb10_cont={}({}%) msb10_row={}({}%) spec_le={}({}%) spec_be={}({}%) \
         bitrev_cont={}({}%) bitrev_row={}({}%) lsb12mask_cont={}({}%) \
         lsb12mask_row={}({}%)",
        s.total,
        s.lsb10_cont,
        pct(s.lsb10_cont),
        s.lsb10_row,
        pct(s.lsb10_row),
        s.msb10_cont,
        pct(s.msb10_cont),
        s.msb10_row,
        pct(s.msb10_row),
        s.spec_le,
        pct(s.spec_le),
        s.spec_be,
        pct(s.spec_be),
        s.bitrev_cont,
        pct(s.bitrev_cont),
        s.bitrev_row,
        pct(s.bitrev_row),
        s.lsb12mask_cont,
        pct(s.lsb12mask_cont),
        s.lsb12mask_row,
        pct(s.lsb12mask_row),
    );
}

/// Row/segment permutation identification scores for one candidate
/// interpretation of the DPB staging bytes, over the first 128 rows:
/// exact-row matches at the same index (`identity_exact_rows`), exact
/// rows found at any lease row (`permuted_exact_rows` — a pure row
/// permutation scores here), the best-over-lease-rows sample match
/// (subsampled every 16th sample so the 128x128 comparison stays
/// cheap; 100 means every DPB row matches some lease row), and
/// 64/128-sample segment hash hit rates (a tile-block swizzle that
/// permutes row segments scores here even when no full row matches).
/// Diagnostic only; independent of any production transform (there is
/// no production DPB transform left to agree with).
struct ProbePermutationScore {
    name: &'static str,
    rows: usize,
    identity_exact_rows: usize,
    permuted_exact_rows: usize,
    best_row_match_pct: usize,
    seg64_hit_pct: usize,
    seg128_hit_pct: usize,
}

/// Decodes one DPB staging row under one candidate interpretation to
/// 10-bit codes. `kind` indexes the candidate table in
/// `probe_permutation_scores`; the continuous packed12 candidate is
/// decoded by the caller over the concatenated stripped rows and
/// never reaches here. Diagnostic only.
fn probe_decode_row_candidate(kind: u8, row: &[u8], samples: usize) -> Vec<u16> {
    let fields12 = |bytes: &[u8]| -> Vec<u16> {
        probe_decode_lsb_fields(bytes, 12, samples)
            .iter()
            .map(|field| field & 0x3FF)
            .collect()
    };
    match kind {
        // The format's specified layout (spec 3PACK16: each 10-bit
        // sample in the top 10 bits of a 16-bit word), LE and BE.
        0 => row
            .as_chunks::<2>()
            .0
            .iter()
            .take(samples)
            .map(|word| u16::from_le_bytes(*word) >> 6)
            .collect(),
        1 => row
            .as_chunks::<2>()
            .0
            .iter()
            .take(samples)
            .map(|word| u16::from_be_bytes(*word) >> 6)
            .collect(),
        // Adjacent u16 words swapped, then the specified layout.
        2 => (0..samples)
            .map(|j| {
                let src = j ^ 1;
                row.as_chunks::<2>()
                    .0
                    .get(src)
                    .map_or(0, |word| u16::from_le_bytes(*word) >> 6)
            })
            .collect(),
        3 => fields12(row),
        4 => probe_decode_lsb_fields(row, 12, samples)
            .iter()
            .map(|field| field >> 2)
            .collect(),
        5 => probe_decode_lsb_fields(row, 10, samples),
        6 => probe_decode_msb10(row, samples),
        7 => {
            let reversed: Vec<u8> = row.iter().map(|b| b.reverse_bits()).collect();
            fields12(&reversed)
        }
        _ => {
            // Byte order reversed within the row's packed span.
            let needed = samples.saturating_mul(12).div_ceil(8);
            let mut reversed: Vec<u8> = row.iter().take(needed).copied().collect();
            reversed.reverse();
            fields12(&reversed)
        }
    }
}

fn probe_code_hash(codes: &[u16]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    for code in codes {
        digest.update(code.to_le_bytes());
    }
    digest.finalize().into()
}

/// Scores every candidate interpretation of `dpb` (staging bytes at
/// `dpb_pitch`, plane 0) against the lease plane's `>> 6` codes over
/// the first 128 rows. Any candidate hitting 100% segment or
/// permuted-row scores names a definite layout (packed form or
/// swizzle); all-low scores across the board are the evidence that
/// the DPB transfer-read layout is driver-private. Diagnostic only.
fn probe_permutation_scores(
    dpb: &[u8],
    dpb_pitch: usize,
    lease: &[u8],
    lease_row_bytes: usize,
    samples_per_row: usize,
) -> Option<Vec<ProbePermutationScore>> {
    use std::collections::HashSet;
    if dpb_pitch == 0 || lease_row_bytes == 0 || samples_per_row == 0 {
        return None;
    }
    let lease_rows_total = lease.len() / lease_row_bytes;
    let dpb_rows_total = dpb.len() / dpb_pitch;
    let rows = lease_rows_total.min(dpb_rows_total).min(128);
    if rows == 0 {
        return None;
    }
    let lease_codes: Vec<Vec<u16>> = (0..rows)
        .map(|y| {
            lease[y * lease_row_bytes..(y + 1) * lease_row_bytes]
                .as_chunks::<2>()
                .0
                .iter()
                .take(samples_per_row)
                .map(|word| u16::from_le_bytes(*word) >> 6)
                .collect()
        })
        .collect();
    if lease_codes.iter().any(|row| row.len() < samples_per_row) {
        return None;
    }
    let lease_row_hashes: HashSet<[u8; 32]> =
        lease_codes.iter().map(|row| probe_code_hash(row)).collect();
    let segment_hashes = |seg: usize| -> HashSet<[u8; 32]> {
        let mut set = HashSet::new();
        if samples_per_row.is_multiple_of(seg) {
            for row in &lease_codes {
                for chunk in row.chunks_exact(seg) {
                    set.insert(probe_code_hash(chunk));
                }
            }
        }
        set
    };
    let lease_seg64 = segment_hashes(64);
    let lease_seg128 = segment_hashes(128);
    let packed_row_needed = samples_per_row.saturating_mul(12).div_ceil(8);
    let candidates: [(&str, u8); 9] = [
        ("spec3pack16_expanded_le", 0),
        ("expanded_be", 1),
        ("wordswap_expanded_le", 2),
        ("packed12_mask_row", 3),
        ("packed12_top10_row", 4),
        ("packed10_row", 5),
        ("msb10_row", 6),
        ("packed12_mask_bitrev_row", 7),
        ("packed12_mask_bytereverse_row", 8),
    ];
    let decode_rows = |kind: u8| -> Vec<Vec<u16>> {
        (0..rows)
            .map(|y| {
                let row = &dpb[y * dpb_pitch..(y + 1) * dpb_pitch];
                probe_decode_row_candidate(kind, row, samples_per_row)
            })
            .collect()
    };
    let score = |name: &'static str, decoded: &[Vec<u16>]| -> ProbePermutationScore {
        let mut identity_exact = 0usize;
        let mut permuted_exact = 0usize;
        for (y, row) in decoded.iter().enumerate() {
            let hash = probe_code_hash(row);
            if hash == probe_code_hash(&lease_codes[y]) {
                identity_exact += 1;
            }
            if lease_row_hashes.contains(&hash) {
                permuted_exact += 1;
            }
        }
        // Best lease row per DPB row over every 16th sample.
        let sub: Vec<usize> = (0..samples_per_row).step_by(16).collect();
        let mut best_matches = 0usize;
        for row in decoded {
            let mut best = 0usize;
            for lease_row in &lease_codes {
                let matches = sub
                    .iter()
                    .filter(|&&x| row.get(x) == lease_row.get(x))
                    .count();
                best = best.max(matches);
            }
            best_matches += best;
        }
        let seg_pct = |seg: usize, lease_set: &HashSet<[u8; 32]>| -> usize {
            if !samples_per_row.is_multiple_of(seg) || lease_set.is_empty() {
                return 0;
            }
            let mut hits = 0usize;
            let mut total = 0usize;
            for row in decoded {
                for chunk in row.chunks_exact(seg) {
                    total += 1;
                    if lease_set.contains(&probe_code_hash(chunk)) {
                        hits += 1;
                    }
                }
            }
            hits.checked_mul(100)
                .and_then(|scaled| scaled.checked_div(total))
                .unwrap_or(0)
        };
        ProbePermutationScore {
            name,
            rows,
            identity_exact_rows: identity_exact,
            permuted_exact_rows: permuted_exact,
            best_row_match_pct: best_matches * 100 / (rows * sub.len().max(1)),
            seg64_hit_pct: seg_pct(64, &lease_seg64),
            seg128_hit_pct: seg_pct(128, &lease_seg128),
        }
    };
    let mut scores: Vec<ProbePermutationScore> = candidates
        .iter()
        .map(|&(name, kind)| {
            let decoded = decode_rows(kind);
            score(name, &decoded)
        })
        .collect();
    // Continuous packed12: one bitstream over the pitch-stripped
    // packed rows concatenated (differs from the per-row form only
    // when a row's packed span is not byte-aligned to a field
    // boundary; scored anyway so the print is complete).
    let mut stream: Vec<u8> = Vec::with_capacity(rows * packed_row_needed);
    for y in 0..rows {
        let row = &dpb[y * dpb_pitch..(y + 1) * dpb_pitch];
        stream.extend_from_slice(&row[..packed_row_needed.min(row.len())]);
    }
    let flat = probe_decode_lsb_fields(&stream, 12, rows * samples_per_row);
    let continuous: Vec<Vec<u16>> = flat
        .chunks_exact(samples_per_row)
        .map(|chunk| chunk.iter().map(|field| field & 0x3FF).collect())
        .collect();
    if continuous.len() == rows {
        scores.push(score("packed12_mask_continuous", &continuous));
    }
    Some(scores)
}

fn probe_print_permutation_scores(tag: &str, scores: &[ProbePermutationScore]) {
    for s in scores {
        eprintln!(
            "probe-perm {tag} {}: rows={} identity_exact={} permuted_exact={} \
             best_row_pct={} seg64_pct={} seg128_pct={}",
            s.name,
            s.rows,
            s.identity_exact_rows,
            s.permuted_exact_rows,
            s.best_row_match_pct,
            s.seg64_hit_pct,
            s.seg128_hit_pct,
        );
    }
}

/// Sample-for-sample match counts between a DPB-direct plane read under
/// three packed-10 interpretations and the lease's expanded samples
/// (`>> 6`): per-row packed (each tight row an independent bitstream of
/// `width` samples), continuous packed (one bitstream over the whole
/// extracted plane), and plane-interleaved packed (per two luma rows a
/// chroma row of `width` samples — `width/2` B/R pairs — follows in the
/// same bitstream; only luma samples compare). `total` is the luma
/// sample count; a count equal to it under one interpretation identifies
/// that layout definitively. Pure CPU logic on staging bytes.
/// Diagnostic only.
struct Packed10Matches {
    per_row: usize,
    continuous: usize,
    interleaved: usize,
    total: usize,
}

impl Packed10Matches {
    fn best(&self) -> usize {
        self.per_row.max(self.continuous).max(self.interleaved)
    }
}

fn probe_packed10_matches(
    dpb_plane: &[u8],
    dpb_row_bytes: usize,
    lease_plane: &[u8],
    lease_row_bytes: usize,
) -> Option<Packed10Matches> {
    if dpb_row_bytes == 0 || dpb_row_bytes != lease_row_bytes || !lease_row_bytes.is_multiple_of(2)
    {
        return None;
    }
    let width = lease_row_bytes / 2;
    let height = lease_plane.len() / lease_row_bytes;
    if width == 0 || height == 0 || dpb_plane.len() < height * dpb_row_bytes {
        return None;
    }
    let lease_samples: Vec<u16> = lease_plane
        .as_chunks::<2>()
        .0
        .iter()
        .map(|word| u16::from_le_bytes(*word) >> 6)
        .collect();
    let total = width * height;
    let per_row = dpb_plane
        .chunks_exact(dpb_row_bytes)
        .take(height)
        .enumerate()
        .map(|(y, row)| {
            unpack_lsb_packed10(row, width)
                .iter()
                .zip(&lease_samples[y * width..(y + 1) * width])
                .filter(|(a, b)| a == b)
                .count()
        })
        .sum();
    let continuous_samples = unpack_lsb_packed10(dpb_plane, total);
    let continuous = continuous_samples
        .iter()
        .zip(&lease_samples)
        .filter(|(a, b)| a == b)
        .count();
    // Interleaved: one continuous stream of luma rows with a chroma row
    // (`width` B/R-pair samples) after every two luma rows.
    let band_samples: usize = (0..height)
        .step_by(2)
        .map(|y| width + if y + 1 < height { width } else { 0 } + width)
        .sum();
    let stream = unpack_lsb_packed10(dpb_plane, band_samples);
    let mut interleaved = 0usize;
    let mut at = 0usize;
    for y in (0..height).step_by(2) {
        for row in [y, y + 1] {
            if row < height {
                interleaved += stream[at..at + width]
                    .iter()
                    .zip(&lease_samples[row * width..(row + 1) * width])
                    .filter(|(a, b)| a == b)
                    .count();
                at += width;
            }
        }
        at += width; // the band's chroma row
    }
    Some(Packed10Matches {
        per_row,
        continuous,
        interleaved,
        total,
    })
}

/// Byte-level print for one pictured hint: hex prefixes (first 128
/// bytes) of plane-0 rows 0/1/540 from the DPB-direct copy and the
/// output-lease copy side by side with their staging shapes, the
/// per-row DPB==lease match summary, and — when the software reference
/// is available — reduced-code per-row compares of both copies against
/// FFmpeg. Diagnostic only: prints, never asserts.
#[allow(clippy::too_many_arguments)]
fn probe_print_byte_diagnostics(
    tag: &str,
    dpb_plane: &[u8],
    dpb_offset: u64,
    dpb_pitch: u64,
    dpb_row_bytes: usize,
    lease_plane: &[u8],
    lease_offset: u64,
    lease_pitch: u64,
    lease_row_bytes: usize,
    ffmpeg_rows: Option<&[String]>,
) {
    eprintln!(
        "probe-bytes {tag}: dpb_direct staging_offset={dpb_offset} staging_pitch={dpb_pitch} \
         buffer_row_bytes={dpb_row_bytes} len={} | lease staging_offset={lease_offset} \
         staging_pitch={lease_pitch} buffer_row_bytes={lease_row_bytes} len={}",
        dpb_plane.len(),
        lease_plane.len()
    );
    for row in [0usize, 1, 540] {
        eprintln!(
            "probe-bytes {tag} row{row} dpb={} lease={}",
            probe_row_prefix(dpb_plane, dpb_row_bytes, row, 128),
            probe_row_prefix(lease_plane, lease_row_bytes, row, 128)
        );
    }
    if dpb_row_bytes == lease_row_bytes && dpb_row_bytes != 0 {
        eprintln!(
            "probe-rows {tag} dpb-vs-lease (raw row sha256): {}",
            probe_row_match_summary(dpb_plane, lease_plane, dpb_row_bytes)
        );
    } else {
        eprintln!(
            "probe-rows {tag} dpb-vs-lease: SKIPPED (row_bytes differ: dpb={dpb_row_bytes} \
             lease={lease_row_bytes})"
        );
    }
    match ffmpeg_rows {
        Some(ffmpeg) => {
            eprintln!(
                "probe-rows {tag} {}",
                probe_row_hash_compare(
                    "dpb-vs-ffmpeg (reduced codes)",
                    &probe_reduced_row_hashes(dpb_plane, dpb_row_bytes),
                    ffmpeg
                )
            );
            eprintln!(
                "probe-rows {tag} {}",
                probe_row_hash_compare(
                    "lease-vs-ffmpeg (reduced codes)",
                    &probe_reduced_row_hashes(lease_plane, lease_row_bytes),
                    ffmpeg
                )
            );
        }
        None => eprintln!(
            "probe-rows {tag} ffmpeg-row-compare: UNAVAILABLE (no software reference rows)"
        ),
    }
    // Packed-layout identification: sample-for-sample match counts of
    // the DPB-direct bytes (unpacked three ways) against the lease's
    // expanded samples. A count equal to total under exactly one
    // interpretation names the DPB layout definitively.
    match probe_packed10_matches(dpb_plane, dpb_row_bytes, lease_plane, lease_row_bytes) {
        Some(m) => eprintln!(
            "probe-packed {tag}: total_samples={} per_row_match={} \
             continuous_match={} interleaved_match={}",
            m.total, m.per_row, m.continuous, m.interleaved
        ),
        None => eprintln!(
            "probe-packed {tag}: SKIPPED (plane shapes differ: dpb_row_bytes={dpb_row_bytes} \
             lease_row_bytes={lease_row_bytes})"
        ),
    }
    // Candidate-interpretation scoring over rows 0..2 (plane 0,
    // one component per texel): every interpretation's match rate
    // against the lease's expanded samples (see
    // `probe_candidate_scores`). A ~100% score names the DPB layout.
    match probe_candidate_scores(
        dpb_plane,
        dpb_row_bytes,
        lease_plane,
        lease_row_bytes,
        lease_row_bytes / 2,
        1,
    ) {
        Some(scores) => probe_print_candidate_scores(tag, &scores),
        None => eprintln!(
            "probe-cand {tag}: SKIPPED (plane shapes differ: dpb_row_bytes={dpb_row_bytes} \
             lease_row_bytes={lease_row_bytes})"
        ),
    }
    // Row/segment permutation identification over the first 128 rows
    // (independent decoders above): a 100% permuted/segment score
    // under one candidate names a packed layout or a tile swizzle;
    // all-low scores are the driver-private-layout evidence. This is
    // the R16-staging extraction; the hint-0 whole-image same-format
    // read scores separately in the probe body.
    match probe_permutation_scores(
        dpb_plane,
        dpb_row_bytes,
        lease_plane,
        lease_row_bytes,
        lease_row_bytes / 2,
    ) {
        Some(scores) => probe_print_permutation_scores(tag, &scores),
        None => eprintln!("probe-perm {tag}: SKIPPED (plane shapes differ)"),
    }
}

/// Creation/memory facts for one picture image: `get_image_memory_
/// requirements2` size/alignment/memoryTypeBits, the DEVICE_LOCAL memory
/// type `make_picture_image` picks from those bits (recomputed — the
/// slot stores only the memory handle), the bind offset used (0), the
/// create flags, OPTIMAL tiling, coded extent and array layers, plus raw
/// `get_image_subresource_layout` values for the PLANE_0 / PLANE_1 /
/// COLOR aspects. OPTIMAL layouts are unspecified per spec, so insane
/// looking values are flagged but still printed. Diagnostic only.
fn probe_print_image_facts(
    session: &Session,
    label: &str,
    image: vk::Image,
    format: vk::Format,
    create_flags: vk::ImageCreateFlags,
    array_layers: u32,
) {
    use ash::vk::Handle;
    // SAFETY: plain Vulkan queries on this session's device and images.
    unsafe {
        let mem_props = session
            .core
            .instance
            .get_physical_device_memory_properties(session.core.physical_device);
        let mut requirements2 = vk::MemoryRequirements2::default();
        session.core.device.get_image_memory_requirements2(
            &vk::ImageMemoryRequirementsInfo2::default().image(image),
            &mut requirements2,
        );
        let mr = requirements2.memory_requirements;
        let chosen = find_memory_type(
            &mem_props,
            mr.memory_type_bits,
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
        );
        eprintln!(
            "probe-mem {label}: image={:#x} format={:#x} create_flags={:#x} tiling=OPTIMAL \
             extent={}x{}x1 array_layers={array_layers} req_size={} req_alignment={} \
             req_memoryTypeBits={:#x} chosen_memory_type={chosen:?} bind_offset=0",
            image.as_raw(),
            format.as_raw(),
            create_flags.as_raw(),
            session.core.coded.width,
            session.core.coded.height,
            mr.size,
            mr.alignment,
            mr.memory_type_bits
        );
        for (name, aspect) in [
            ("PLANE_0", vk::ImageAspectFlags::PLANE_0),
            ("PLANE_1", vk::ImageAspectFlags::PLANE_1),
            ("COLOR", vk::ImageAspectFlags::COLOR),
        ] {
            let layout = session.core.device.get_image_subresource_layout(
                image,
                vk::ImageSubresource {
                    aspect_mask: aspect,
                    mip_level: 0,
                    array_layer: 0,
                },
            );
            let insane =
                layout.row_pitch == 0 || layout.offset > mr.size || layout.row_pitch > mr.size;
            eprintln!(
                "probe-mem {label} layout {name}: offset={} row_pitch={} size={} \
                 array_pitch={} depth_pitch={} insane_looking={insane} \
                 (OPTIMAL tiling: unspecified per spec, printed raw)",
                layout.offset,
                layout.row_pitch,
                layout.size,
                layout.array_pitch,
                layout.depth_pitch
            );
        }
    }
}

/// Whole-image COLOR-aspect alternative read of DPB slot `dpb`, printed
/// against the lease and FFmpeg hashes. The packed 3PACK16 plane-0 bytes
/// and the R16-expanded lease bytes differ by construction, so the
/// `>> 6`-reduced hash is the comparison shape; a match indicts the
/// per-plane copy regions, a mismatch with identical structure does not
/// by itself clear the DPB layout (see the row-0 hex). Diagnostic only.
fn probe_print_whole_color(
    session: &mut Session,
    dpb: usize,
    tag: &str,
    lease_hash: &str,
    expected_ffmpeg: &str,
) {
    use sha2::{Digest, Sha256};
    match probe_whole_color_from_dpb_to_host(session, dpb) {
        Ok((packed, offset, pitch, row_bytes)) => {
            let raw_hash = format!("{:x}", Sha256::digest(&packed));
            let reduced_hash = format!("{:x}", Sha256::digest(vk10_luma_code_bytes(&packed)));
            eprintln!(
                "probe-whole {tag} dpb={dpb}: staging_offset={offset} staging_pitch={pitch} \
                 row_bytes={row_bytes} packed_len={} raw_hash={raw_hash} \
                 reduced_hash={reduced_hash} reduced_matches_lease={} \
                 reduced_matches_ffmpeg={} raw_matches_lease={} raw_matches_ffmpeg={} row0={}",
                packed.len(),
                reduced_hash == lease_hash,
                reduced_hash == expected_ffmpeg,
                raw_hash == lease_hash,
                raw_hash == expected_ffmpeg,
                probe_row_prefix(&packed, row_bytes, 0, 128)
            );
        }
        Err(e) => {
            eprintln!("probe-whole {tag} dpb={dpb}: FAILED (diagnostic only): {e:?}");
        }
    }
}

/// TEMPORARY-DIAGNOSTIC probe (kept ignored, useful on the laptop):
/// why do the 10-bit gate's show-existing pictures (#3/#5, hints 2/4)
/// hash wrong while coded pictures — including hints 1/3, which decode
/// referencing the same DPB slots — match FFmpeg? For EVERY picture of
/// the first 8 AUs (hidden included; the immediate-setup check drains
/// the ring per picture, so this probe's timing is deliberately not the
/// gate's) it prints an allocation-trace line: planned setup DPB from
/// `plan_av1_setup` on the pre-decode mirror, the session's recorded
/// actually-submitted setup index/image and taken output image
/// (`last_setup_dpb`/`last_setup_image`/`last_output_image`), the DPB the
/// apply_refresh landed on, and — for coded pictures — the plane-0 hash
/// copied DIRECTLY from the setup DPB image immediately after its decode
/// (`probe_plane0_from_dpb_to_host`), identified against the FFmpeg hash
/// by hint. For show-existing pictures it additionally hashes EVERY DPB
/// image and identifies which hint each holds. It asserts (aggregated,
/// after the full trace prints): the recorded submitted setup index
/// equals the plan for every coded picture, and for every show-existing
/// picture (hints 2/4) the lease hash equals FFmpeg and the lease is
/// the retained DST output of the referenced picture (never the DPB
/// image itself). The DPB byte-layout identification stays diagnostic
/// print: per-candidate match rates (`probe-cand` lines, rows 0..2),
/// the row/segment permutation scores (`probe-perm` lines, first 128
/// rows, on both the R16-staging extraction and the whole-image
/// same-format staging read at hint 0), and the picked formatFeatures
/// breakdown printed at session open. Any candidate hitting 100%
/// names the layout; all-low scores alongside a correct coded
/// reference read confirm a driver-private DPB surface layout, which
/// is why production re-presents the retained DST instead of copying
/// out of the DPB at all.
///
/// Code-reading verdicts this probe tests (vk_decode_av1.rs):
/// - REFUTED layer suspect: the old copy derived its layer via
///   `dpb_view_and_layer` (slot only when layered, else 0) and its
///   image via `dpb_image_and_layers`; production no longer copies
///   out of the DPB in either mode.
/// - REFUTED allocation-authority suspect at the CPU level:
///   `decode_picture`/planner, the submitted `pSetupReferenceSlot`, and
///   `apply_refresh` already shared one index, and the output pool is a
///   separate image pool from `dpb_images`; the trace now records the
///   submitted index from the slot struct itself and asserts the
///   planner agreement on the laptop, so any runtime divergence (or a
///   future regression) is visible per picture.
/// - REFUTED for the gate sync suspect: the old copy signalled the
///   timeline at the COPY stage but every copy submit was
///   fence-waited in place, and `copy_plane0_to_host` never waits the
///   timeline (it drains the ring), so a stage/value gap cannot
///   change gate hashes. Production show-existing now submits
///   nothing and reuses the coded picture's already-signalled value.
/// - Remaining, discriminated by this trace: (1) the setup write never
///   lands in the planned DPB image (immediate setup hash already wrong
///   while the coded dst/lease hash matches — hidden pictures' dst is
///   never gate-hashed, so this was invisible until show-existing);
///   (2) an intervening submit overwrites the image (immediate hash
///   right, show-existing direct hash wrong, and the hash-all-DPB dump
///   shows another hint in the resolved slot); (3) transfer-read of the
///   DPB image (or its identity at runtime) is wrong while
///   decode-hardware reference reads are right.
///
/// Byte-level additions for hint 0 (keyframe, single-picture AU 0 — the
/// cleanest case) and hint 2 (AU 1 show-existing): hex prefixes (first
/// 128 bytes) of plane-0 rows 0/1/540 from the DPB-direct copy and the
/// output-lease copy side by side with the staging pitch/row sizes each
/// extraction used, per-row DPB==lease match counts with the first
/// mismatching row, reduced-code per-row compares against FFmpeg when
/// the software reference is available, DPB0 vs output-pool
/// creation/memory facts (requirements2, chosen memory type, bind
/// offset, create flags, raw subresource layouts), and one whole-image
/// COLOR-aspect DPB read as a packed plane-0 alternative. All of it is
/// diagnostic-only print: the only asserts stay the authority ones.
///
/// NEVER RUN HERE: this host is banned from Vulkan decode execution.
#[test]
#[ignore = "DIAGNOSTIC probe: needs a GPU with VK_KHR_video_decode_queue + \
            VK_KHR_video_decode_av1 (10-bit 4:2:0); run with --ignored \
            --nocapture on the laptop (never the banned host)"]
fn vk_decode_av1_profile0_10bit_show_existing_probe() {
    use ash::vk::Handle;
    use sha2::{Digest, Sha256};
    let samples = clip10_samples();
    let mut parser = Av1Parser::new();
    let first = parser
        .parse_access_unit(&samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    assert_eq!(params.seq_profile, 0, "Profile 0 fixture");
    assert_eq!(params.bit_depth, 10, "10-bit fixture");
    let mut session = match Session::open_inner(&params, 8 << 20, OpenSource::Owned, true) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("vk_decode_av1 show-existing probe: UNSUPPORTED here: {error}");
            return;
        }
    };
    assert_eq!(
        session.core.output_format.as_raw(),
        vk::Format::G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16.as_raw(),
        "a Profile 0 10-bit session opens the 10-bit two-plane output, never 8-bit"
    );
    // 32 hashes so every DPB content can be identified by hint (this
    // fixture's shown hints are 0,1,2,... in display order, so hash[i]
    // is hint i's FFmpeg hash).
    let ffmpeg_hashes = ffmpeg_luma10_hashes(
        crate::media::Codec::Av1,
        &samples,
        32,
        params.max_frame_width,
        params.max_frame_height,
    );
    eprintln!(
        "vk_decode_av1 show-existing probe: mode={} layered={} layered_array_layers={} \
         dpb_images_len={} dpb_format={:#x} output_format={:#x} coded={}x{} \
         copy_family={} queue_family={} same_family={}",
        session.mode(),
        session.is_layered(),
        session.core.layered_array_layers,
        session.core.dpb_images.len(),
        session.core.format.as_raw(),
        session.core.output_format.as_raw(),
        session.core.coded.width,
        session.core.coded.height,
        session.core.copy_family,
        session.core.queue_family,
        session.core.copy_family == session.core.queue_family,
    );
    let identify = |hash: &str| -> String {
        ffmpeg_hashes
            .as_ref()
            .and_then(|hashes| hashes.iter().position(|h| h == hash))
            .map_or_else(
                || format!("?{}", &hash[..hash.len().min(8)]),
                |hint_id| format!("hint{hint_id}"),
            )
    };
    // Row-level FFmpeg oracle for the byte diagnostics (first 8 shown
    // pictures in emission order; this fixture's shown hints are
    // 0,1,2,... so row set [hint] is hint's reference, like the hashes).
    let ffmpeg_row_hashes = probe_ffmpeg_luma10_row_hashes(
        &samples,
        8,
        params.max_frame_width,
        params.max_frame_height,
    );
    match &ffmpeg_row_hashes {
        Some(frames) => eprintln!(
            "vk_decode_av1 show-existing probe: ffmpeg row hashes available for \
             {} frame(s) (byte diagnostics compare per row)",
            frames.len()
        ),
        None => eprintln!(
            "vk_decode_av1 show-existing probe: ffmpeg row hashes unavailable; \
             byte diagnostics skip the FFmpeg row compare (DPB-vs-lease only)"
        ),
    }
    // Creation/memory facts for DPB slot 0 vs the first pooled output
    // image (taken and returned, so the decode loop below is unaffected;
    // the returned slot is the next take, i.e. hint 0's lease image).
    if let Some(dpb0) = session.core.dpb_images.first() {
        let layers = if session.is_layered() {
            session.core.layered_array_layers
        } else {
            1
        };
        probe_print_image_facts(
            &session,
            "dpb0",
            dpb0.image,
            session.core.format,
            session.core.dpb_create_flags,
            layers,
        );
    } else {
        eprintln!("probe-mem dpb0: no DPB images in this session");
    }
    match session.core.output_pool.take() {
        Some(slot) => {
            probe_print_image_facts(
                &session,
                "output0-pool",
                slot.image,
                session.core.output_format,
                session.core.output_create_flags,
                1,
            );
            session.core.output_pool.give_back(slot);
        }
        None => eprintln!(
            "probe-mem output0-pool: output pool empty (mode={:?})",
            session.mode()
        ),
    }
    let mut parser = Av1Parser::new();
    let mut authority_ok = true;
    let mut show_existing_ok = true;
    let mut any_show_existing = false;
    for (index, au) in samples.iter().take(8).enumerate() {
        let pictures = parser
            .parse_access_unit_multi(au)
            .unwrap_or_else(|e| panic!("probe AU {index}: {e}"));
        for (pic_idx, info) in pictures.iter().enumerate() {
            let hint = info.frame.order_hint;
            let frame = &info.frame;
            // Pre-decode mirror view (read-only): the same planner the
            // session submits for coded pictures, and the resolved DPB
            // for show-existing (which never mutates the mirror, so this
            // is also the copy's source).
            let planned = if frame.show_existing_frame {
                None
            } else {
                Some(
                    plan_av1_setup(&session.slot_mirror, frame)
                        .unwrap_or_else(|e| panic!("probe AU {index} pic {pic_idx} plan: {e}")),
                )
            };
            let resolved = frame.show_existing_frame.then(|| {
                session
                    .slot_mirror
                    .resolve_show_existing(frame)
                    .unwrap_or_else(|e| panic!("probe AU {index} resolve: {e}"))
            });
            let decoded = session
                .decode_picture(au, info)
                .unwrap_or_else(|e| panic!("probe native decode AU {index}: {e}"));
            let expected = ffmpeg_hashes
                .as_ref()
                .and_then(|hashes| hashes.get(hint as usize))
                .map_or("UNAVAILABLE", String::as_str);
            // The production lease plane is retained (not just its hash)
            // so the hint 0/2 byte diagnostics can cross-check the
            // probe-core lease read against it.
            let (lease_hash, lease_plane) = if picture_is_shown(info) {
                let plane = session
                    .copy_plane0_to_host(decoded.output_image)
                    .unwrap_or_else(|e| panic!("probe lease copy AU {index}: {e}"));
                let hash = format!("{:x}", Sha256::digest(vk10_luma_code_bytes(&plane)));
                (hash, Some(plane))
            } else {
                ("n/a".to_owned(), None)
            };
            match planned {
                Some(plan) => {
                    let actual_ok = session.last_setup_dpb == Some(plan.setup_dpb)
                        && decoded.slot == plan.setup_dpb;
                    authority_ok &= actual_ok;
                    // The DPB the apply_refresh landed on (first refreshed
                    // slot's image after the decode).
                    let apply_dpb = (0..8)
                        .find(|&slot| (frame.refresh_frame_flags >> slot) & 1 == 1)
                        .and_then(|slot| session.slot_mirror.dpb_of(slot));
                    // Immediate setup-write check: copy plane 0 straight
                    // from the planned setup DPB image right after this
                    // decode (drains the ring — probe-only timing).
                    let (
                        setup_plane,
                        setup_image,
                        setup_layer,
                        setup_vec_idx,
                        setup_offset,
                        setup_pitch,
                        setup_row_bytes,
                    ) = probe_plane0_from_dpb_to_host(&mut session, plan.setup_dpb).unwrap_or_else(
                        |e| panic!("probe setup copy AU {index} pic {pic_idx}: {e}"),
                    );
                    let setup_hash =
                        format!("{:x}", Sha256::digest(vk10_luma_code_bytes(&setup_plane)));
                    eprintln!(
                        "probe AU {index} pic {pic_idx} kind=coded hint={hint} \
                         shown={} refresh={:#010b} refs_dpb={:?} \
                         planned_setup={} actual_setup={:?} decoded_slot={} \
                         apply_dpb={apply_dpb:?} authority_ok={actual_ok} \
                         setup_vec_idx={setup_vec_idx} setup_layer={setup_layer} \
                         setup_handle={:#x} recorded_setup_handle={:#x} \
                         output_handle={:#x} lease_hash={lease_hash} lease_match={} \
                         setup_hash={setup_hash} setup_identified={} \
                         expected_ffmpeg={expected} setup_match={}",
                        picture_is_shown(info),
                        frame.refresh_frame_flags,
                        plan.ref_dpbs,
                        plan.setup_dpb,
                        session.last_setup_dpb,
                        decoded.slot,
                        setup_image.as_raw(),
                        session.last_setup_image.as_raw(),
                        session.last_output_image.as_raw(),
                        lease_hash == expected,
                        identify(&setup_hash),
                        setup_hash == expected,
                    );
                    // Byte-level diagnostics for the cleanest case: the
                    // hint 0 keyframe (single-picture AU 0), DPB-direct
                    // setup copy vs output-lease copy of the same picture.
                    if hint == 0 {
                        if let Some(prod_lease) = &lease_plane {
                            eprintln!(
                                "probe-bytes hint0 production-lease len={} hash={lease_hash}",
                                prod_lease.len()
                            );
                        }
                        match probe_plane0_from_output_to_host(&mut session, decoded.output_image) {
                            Ok((lease_probe_plane, lease_offset, lease_pitch, lease_rb)) => {
                                let probe_hash = format!(
                                    "{:x}",
                                    Sha256::digest(vk10_luma_code_bytes(&lease_probe_plane))
                                );
                                eprintln!(
                                    "probe-bytes hint0 lease-probe hash={probe_hash} \
                                     matches_production_lease={}",
                                    probe_hash == lease_hash
                                );
                                probe_print_byte_diagnostics(
                                    "hint0",
                                    &setup_plane,
                                    setup_offset,
                                    setup_pitch,
                                    setup_row_bytes,
                                    &lease_probe_plane,
                                    lease_offset,
                                    lease_pitch,
                                    lease_rb,
                                    ffmpeg_row_hashes
                                        .as_ref()
                                        .and_then(|f| f.get(hint as usize))
                                        .map(Vec::as_slice),
                                );
                                // Same permutation identification on
                                // the whole-image same-format staging
                                // read (the extraction a same-format
                                // copy-out would consume), scored
                                // against the lease-probe plane.
                                // Diagnostic only.
                                match probe_whole_color_from_dpb_to_host(
                                    &mut session,
                                    plan.setup_dpb,
                                ) {
                                    Ok((whole, _off, whole_pitch, _rb)) => {
                                        match probe_permutation_scores(
                                            &whole,
                                            whole_pitch as usize,
                                            &lease_probe_plane,
                                            lease_rb,
                                            lease_rb / 2,
                                        ) {
                                            Some(scores) => probe_print_permutation_scores(
                                                "hint0-whole",
                                                &scores,
                                            ),
                                            None => eprintln!(
                                                "probe-perm hint0-whole: SKIPPED \
                                                 (plane shapes differ)"
                                            ),
                                        }
                                    }
                                    Err(e) => eprintln!(
                                        "probe-perm hint0-whole read FAILED \
                                         (diagnostic only): {e:?}"
                                    ),
                                }
                                // Plane-1 scoring, only when a plane-0
                                // interpretation already hits 100% over
                                // rows 0..2 (the packed layout then
                                // presumably repeats per plane, with
                                // two components per chroma texel).
                                // Diagnostic only.
                                let identified = probe_candidate_scores(
                                    &setup_plane,
                                    setup_row_bytes,
                                    &lease_probe_plane,
                                    lease_rb,
                                    lease_rb / 2,
                                    1,
                                )
                                .is_some_and(|s| s.best() == s.total);
                                if identified {
                                    match probe_plane1_from_dpb_to_host(
                                        &mut session,
                                        plan.setup_dpb,
                                    ) {
                                        Ok((dpb_plane1, _o, _p, pitch1)) => {
                                            match probe_plane1_from_output_to_host(
                                                &mut session,
                                                decoded.output_image,
                                            ) {
                                                Ok((lease_plane1, _o, _p, rb1)) => {
                                                    match probe_candidate_scores(
                                                        &dpb_plane1,
                                                        pitch1,
                                                        &lease_plane1,
                                                        rb1,
                                                        rb1 / 4,
                                                        2,
                                                    ) {
                                                        Some(s1) => probe_print_candidate_scores(
                                                            "hint0-plane1",
                                                            &s1,
                                                        ),
                                                        None => eprintln!(
                                                            "probe-cand hint0-plane1: SKIPPED \
                                                             (plane shapes differ)"
                                                        ),
                                                    }
                                                }
                                                Err(e) => eprintln!(
                                                    "probe-cand hint0-plane1 lease read \
                                                     FAILED (diagnostic only): {e:?}"
                                                ),
                                            }
                                        }
                                        Err(e) => eprintln!(
                                            "probe-cand hint0-plane1 dpb read FAILED \
                                             (diagnostic only): {e:?}"
                                        ),
                                    }
                                }
                            }
                            Err(e) => eprintln!(
                                "probe-bytes hint0 lease-probe FAILED (diagnostic only): {e:?}"
                            ),
                        }
                        probe_print_whole_color(
                            &mut session,
                            plan.setup_dpb,
                            "hint0",
                            &lease_hash,
                            expected,
                        );
                    }
                }
                None => {
                    let dpb = resolved.expect("show-existing resolves before decode");
                    any_show_existing = true;
                    let (
                        direct_plane,
                        src_image,
                        src_layer,
                        vec_idx,
                        direct_offset,
                        direct_pitch,
                        direct_row_bytes,
                    ) = probe_plane0_from_dpb_to_host(&mut session, dpb)
                        .unwrap_or_else(|e| panic!("probe direct DPB copy AU {index}: {e}"));
                    let direct_hash =
                        format!("{:x}", Sha256::digest(vk10_luma_code_bytes(&direct_plane)));
                    // The DPB-direct read's expanded hash cannot match
                    // FFmpeg by construction (its bytes are not the
                    // format's texels on this driver), so identification
                    // stays diagnostic. The production checks are the
                    // lease hash == FFmpeg and that the show-existing
                    // lease is the retained DST output of the referenced
                    // picture (never the DPB image itself): the gate's
                    // copy_plane0_to_host readback on that DST image is
                    // the honest pixel verification, independent of any
                    // DPB-stage interpretation.
                    let dst_retained_ok = session
                        .retained_dst
                        .get(dpb)
                        .and_then(Option::as_ref)
                        .is_some_and(|retained| retained.image() == decoded.output_image)
                        && decoded.output_image != src_image;
                    show_existing_ok &= lease_hash == expected && dst_retained_ok;
                    // What every DPB image actually holds right now,
                    // identified by hint against the FFmpeg hashes.
                    let mut contents: Vec<String> = Vec::new();
                    for cand in 0..session.slot_mirror.capacity() {
                        let (plane, ..) = probe_plane0_from_dpb_to_host(&mut session, cand)
                            .unwrap_or_else(|e| {
                                panic!("probe hash-all AU {index} dpb {cand}: {e}")
                            });
                        let h = format!("{:x}", Sha256::digest(vk10_luma_code_bytes(&plane)));
                        contents.push(format!("{cand}:{}", identify(&h)));
                    }
                    eprintln!(
                        "probe AU {index} pic {pic_idx} kind=show_existing hint={hint} \
                         slot_to_show={} mirror_dpb={dpb} decoded_slot={} \
                         images_vec_idx={vec_idx} src_layer={src_layer} \
                         src_handle={:#x} vec_handle={:#x} dpb_format={:#x} \
                         coded={}x{} display={}x{} layered={} \
                         direct_hash={direct_hash} direct_identified={} \
                         lease_hash={lease_hash} \
                         expected_ffmpeg={expected} direct_match={} lease_match={} \
                         dpb_contents=[{}]",
                        frame.frame_to_show_map_idx,
                        decoded.slot,
                        src_image.as_raw(),
                        session.core.dpb_images[vec_idx].image.as_raw(),
                        session.core.format.as_raw(),
                        session.core.coded.width,
                        session.core.coded.height,
                        session.core.display.0,
                        session.core.display.1,
                        session.is_layered(),
                        identify(&direct_hash),
                        direct_hash == expected,
                        lease_hash == expected,
                        contents.join(","),
                    );
                    // Byte-level diagnostics for hint 2 (AU 1
                    // show-existing): DPB-direct vs the show-existing
                    // lease (the retained DST output) of the same
                    // picture — the identification contrast, now that
                    // production never copies between them.
                    if hint == 2 {
                        if let Some(prod_lease) = &lease_plane {
                            eprintln!(
                                "probe-bytes hint2 production-lease len={} hash={lease_hash}",
                                prod_lease.len()
                            );
                        }
                        match probe_plane0_from_output_to_host(&mut session, decoded.output_image) {
                            Ok((lease_probe_plane, lease_offset, lease_pitch, lease_rb)) => {
                                let probe_hash = format!(
                                    "{:x}",
                                    Sha256::digest(vk10_luma_code_bytes(&lease_probe_plane))
                                );
                                eprintln!(
                                    "probe-bytes hint2 lease-probe hash={probe_hash} \
                                     matches_production_lease={}",
                                    probe_hash == lease_hash
                                );
                                probe_print_byte_diagnostics(
                                    "hint2",
                                    &direct_plane,
                                    direct_offset,
                                    direct_pitch,
                                    direct_row_bytes,
                                    &lease_probe_plane,
                                    lease_offset,
                                    lease_pitch,
                                    lease_rb,
                                    ffmpeg_row_hashes
                                        .as_ref()
                                        .and_then(|f| f.get(hint as usize))
                                        .map(Vec::as_slice),
                                );
                            }
                            Err(e) => eprintln!(
                                "probe-bytes hint2 lease-probe FAILED (diagnostic only): {e:?}"
                            ),
                        }
                        probe_print_whole_color(&mut session, dpb, "hint2", &lease_hash, expected);
                    }
                }
            }
        }
    }
    eprintln!(
        "vk_decode_av1 show-existing probe: done authority_ok={authority_ok} \
         show_existing_ok={show_existing_ok}"
    );
    assert!(
        authority_ok,
        "the session's submitted setup index diverged from plan_av1_setup \
         (see the allocation trace above)"
    );
    if ffmpeg_hashes.is_some() && any_show_existing {
        assert!(
            show_existing_ok,
            "a show-existing lease hash != FFmpeg, or the show-existing lease \
             is not the referenced picture's retained DST output (see the \
             trace and probe-perm lines above)"
        );
    }
}

/// Decode-latency bench (timing only, no pixel/hash assertion): opens the
/// session exactly like the gate above, runs one untimed full-clip warmup
/// pass, then times five full-clip passes. Per timed AU it reports both
/// halves of the asynchronous submit (see the H.264 bench): `submit_us`
/// is the interval before `Session::decode_picture` to its return (no
/// in-call wait any more), and `ready_us` extends the same start to an
/// explicit bench-only `wait_timeline` on the lease's value.
/// `throughput_au_s` is the timed AUs over the wall clock of the five
/// timed passes. It excludes the Phase-1 parse (before the interval
/// opens), the gate's plane-0 host copy (not done here) and the lease
/// drop. A fresh parser per pass replays the gate's parse sequence
/// identically; the first AU's key frame refreshes the session slot
/// mirror. NEVER RUN HERE: this host is banned from Vulkan decode
/// execution (see the module header).
#[test]
#[ignore = "needs a GPU with VK_KHR_video_decode_queue + VK_KHR_video_decode_av1; \
            run with --ignored --nocapture on a suitable host (never the banned one)"]
fn gpu_bench_av1_vk_decode_latency() {
    use std::time::Instant;
    let samples = clip_samples();
    let mut parser = Av1Parser::new();
    let first = parser
        .parse_access_unit(&samples[0])
        .expect("first AU parses");
    let params = first.params.clone();
    let mut session = match Session::open(&params, 8 << 20) {
        Ok(session) => session,
        Err(error) => {
            eprintln!("BENCH gpu_bench_av1_vk_decode_latency unsupported: {error}");
            return;
        }
    };
    // Warmup: one full untimed pass (fresh parser, like each timed pass).
    {
        let mut parser = Av1Parser::new();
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
        let mut parser = Av1Parser::new();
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
        "BENCH gpu_bench_av1_vk_decode_latency codec=av1 api=vk au_per_pass={} \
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
fn mapped_slice_packs_av1_bitstream_with_tail_padding() {
    let (au, info) = first_picture();
    let mut expected = Vec::new();
    let mut pic = PackedAv1::default();
    let packed_len = pic.plan(&au, &info).unwrap();
    pic.write(&au, &info, &mut expected).unwrap();
    assert_eq!(packed_len, expected.len());
    let padded = padded_bitstream_size(packed_len, 256, packed_len + 512)
        .unwrap()
        .unwrap();
    let mut staging = vec![0xCCu8; padded + 12];
    // SAFETY: `staging` owns writable bytes covering `padded + 12`.
    let mut mapped = unsafe { MappedSlice::new(staging.as_mut_ptr(), padded) };
    pic.write(&au, &info, &mut mapped).unwrap();
    mapped.zero_pad(padded);
    assert_eq!(&staging[..expected.len()], &expected[..]);
    assert!(staging[expected.len()..padded].iter().all(|&b| b == 0));
    assert!(staging[padded..].iter().all(|&b| b == 0xCC));
}

#[test]
fn validate_av1_bitstream_pack_rejects_out_of_order_tiles_and_overflow() {
    let (au, mut info) = first_picture();
    let mut pic = PackedAv1::default();
    let packed_len = pic
        .plan(&au, &info)
        .expect("valid picture passes pre-check");
    assert_eq!(
        padded_bitstream_size(packed_len, 1, packed_len - 1),
        Some(Err(packed_len))
    );
    let end = info.tile_groups[0].tiles[0].range.end;
    info.tile_groups[0].tiles[0].range.end = end + 1;
    assert!(matches!(
        pic.plan(&au, &info),
        Err(VkAv1DecodeError::BadParams(_))
    ));
    info.tile_groups[0].tiles[0].range.end = end;

    // Malformed tile raster order must fail with BadParams before releasing retained output.
    info.tile_groups[0].tiles[0].tile_index = 1;
    assert!(matches!(
        pic.plan(&au, &info),
        Err(VkAv1DecodeError::BadParams(_))
    ));
}

#[test]
fn restoration_units_become_exponents() {
    let sizes = |uses_lr, units| {
        restoration_sizes(&Av1LoopRestorationInfo {
            uses_lr,
            loop_restoration_size: units,
            ..Default::default()
        })
    };
    assert_eq!(sizes(true, [64, 32, 32]).unwrap(), [1, 0, 0]);
    assert_eq!(sizes(true, [256, 128, 128]).unwrap(), [3, 2, 2]);
    assert_eq!(sizes(false, [0; 3]).unwrap(), [1; 3], "as FFmpeg has them");
    assert!(sizes(true, [96, 48, 48]).is_err());
}

#[test]
fn a_frame_and_a_reference_have_their_own_size() {
    let (_, mut info) = first_picture();
    let session = vk::Extent2D {
        width: 1920,
        height: 1088,
    };
    let min = vk::Extent2D {
        width: 64,
        height: 64,
    };
    let extent = frame_extent(&info.frame, min, session).unwrap();
    assert_eq!((extent.width, extent.height), (1920, 1080));
    let mut mirror = Av1SlotMirror::new(9);
    (info.frame.upscaled_width, info.frame.frame_height) = (1280, 720);
    info.frame.refresh_frame_flags = 1;
    mirror.apply_refresh(&info.frame, 2);
    assert_eq!(mirror.entry(0).unwrap().size, (1280, 720));
    for width in [1922, 63] {
        info.frame.upscaled_width = width;
        assert!(frame_extent(&info.frame, min, session).is_err());
    }
}
