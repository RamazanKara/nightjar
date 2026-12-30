//! Unit tests for the in-place VA-API sampling state machine (`Sampled`), copy-slot `Held`
//! tracking, single-layer 4:4:4 DMA-BUF import validation, and route eligibility policy.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;

/// A picture token that records its id when dropped.
#[derive(Debug)]
struct Tracked(u32, Rc<RefCell<Vec<u32>>>);
impl Drop for Tracked {
    fn drop(&mut self) {
        self.1.borrow_mut().push(self.0);
    }
}

/// Records the queue's calls; work is pending on a slot from its release until `complete`.
#[derive(Default)]
struct Mock {
    log: Vec<String>,
    pending: Vec<usize>,
    refuse_wait: bool,
    refuse_release: bool,
    combine_swap: bool,
}

impl Mock {
    fn complete(&mut self, slot: usize) {
        self.pending.retain(|&pending| pending != slot);
    }
}

impl SampleGpu for Mock {
    fn flush(&mut self) -> Result<(), String> {
        self.log.push("flush".into());
        Ok(())
    }
    fn wait(&mut self, slot: usize) -> Result<(), String> {
        self.log.push(format!("wait {slot}"));
        if self.refuse_wait {
            return Err("timeout".into());
        }
        self.complete(slot);
        Ok(())
    }
    fn finished(&self, slot: usize) -> bool {
        !self.pending.contains(&slot)
    }
    fn acquire(&mut self, slot: usize) -> Result<(), String> {
        self.log.push(format!("acquire {slot}"));
        Ok(())
    }
    fn release(&mut self, slot: usize) -> Result<(), String> {
        if self.refuse_release {
            return Err("the device is lost".into());
        }
        self.log.push(format!("release {slot}"));
        self.pending.push(slot);
        Ok(())
    }
    fn swap(&mut self, acquire_slot: usize, release_slot: usize) -> Result<(), String> {
        if !self.combine_swap {
            self.acquire(acquire_slot)?;
            return self.release(release_slot);
        }
        if self.refuse_release {
            return Err("the device is lost".into());
        }
        self.log.push(format!("swap {acquire_slot} {release_slot}"));
        self.pending.push(release_slot);
        Ok(())
    }
}

#[test]
fn a_picture_is_released_only_after_the_next_draw_is_flushed() {
    let mut gpu = Mock::default();
    let mut sampled = Sampled::new(3);
    sampled.show(&mut gpu, 0u32).unwrap();
    assert_eq!(
        gpu.log,
        ["flush", "acquire 0"],
        "nothing is released with one picture"
    );
    sampled.show(&mut gpu, 1).unwrap();
    assert_eq!(
        gpu.log[2..],
        ["flush", "acquire 1", "release 0"],
        "picture 0's release follows the flush that submits its draws"
    );
    assert_eq!(sampled.held(), 2);
}

#[test]
fn replacing_a_shown_picture_uses_combined_swap() {
    let mut gpu = Mock {
        combine_swap: true,
        ..Mock::default()
    };
    let mut sampled = Sampled::new(3);
    sampled.show(&mut gpu, 0u32).unwrap();
    assert_eq!(gpu.log, ["flush", "acquire 0"]);
    sampled.show(&mut gpu, 1).unwrap();
    assert_eq!(gpu.log[2..], ["flush", "swap 1 0"]);
    assert_eq!(sampled.held(), 2);

    // Slot 0's fence is collected while showing slot 2. Reuse needs no further wait.
    gpu.complete(0);
    sampled.show(&mut gpu, 2).unwrap();
    assert_eq!(sampled.held(), 2);
    gpu.log.clear();
    sampled.show(&mut gpu, 3).unwrap();
    assert_eq!(gpu.log, ["flush", "swap 0 2"]);
}

#[test]
fn a_released_picture_waits_for_its_fence_before_the_decoder_gets_it_back() {
    let dropped = Rc::new(RefCell::new(Vec::new()));
    let mut gpu = Mock::default();
    let mut sampled = Sampled::new(3);
    sampled.show(&mut gpu, Tracked(0, dropped.clone())).unwrap();
    sampled.show(&mut gpu, Tracked(1, dropped.clone())).unwrap();
    // The GPU has not finished picture 0's release: it is not handed back.
    sampled.show(&mut gpu, Tracked(2, dropped.clone())).unwrap();
    assert!(dropped.borrow().is_empty());
    assert_eq!(sampled.held(), 3, "shown picture plus two not yet returned");
    // A timeout leaves the same slot pending and the same picture shown.
    gpu.refuse_wait = true;
    gpu.log.clear();
    let (picture, error) = sampled
        .show(&mut gpu, Tracked(3, dropped.clone()))
        .unwrap_err();
    assert_eq!(error, "timeout");
    assert_eq!(gpu.log, ["flush", "wait 0"]);
    assert!(dropped.borrow().is_empty());
    assert_eq!(sampled.held(), 3);

    gpu.refuse_wait = false;
    gpu.log.clear();
    sampled.show(&mut gpu, picture).unwrap();
    assert_eq!(gpu.log, ["flush", "wait 0", "acquire 0", "release 2"]);
    assert_eq!(*dropped.borrow(), vec![0]);
    assert_eq!(sampled.held(), 3);
}

#[test]
fn held_pictures_stay_within_the_slots() {
    let mut gpu = Mock::default();
    let mut sampled = Sampled::new(3);
    for picture in 0..10u32 {
        sampled.show(&mut gpu, picture).unwrap();
        assert!(
            sampled.held() <= 3,
            "held {} after picture {picture}",
            sampled.held()
        );
    }
}

#[test]
fn a_picture_that_cannot_be_released_comes_back_with_the_error() {
    let mut gpu = Mock::default();
    let mut sampled = Sampled::new(2);
    sampled.show(&mut gpu, 0u32).unwrap();
    sampled.show(&mut gpu, 1).unwrap();
    gpu.refuse_release = true;
    let (picture, error) = sampled.show(&mut gpu, 2).unwrap_err();
    assert_eq!(picture, 2, "the new picture is handed back unshown");
    assert!(error.contains("lost"));
    assert!(sampled.has_quarantined());
    assert_eq!(sampled.held(), 1, "only picture 1 remains quarantined");
}

#[test]
fn a_flush_failure_hands_the_picture_back_unshown() {
    struct Refusing;
    impl SampleGpu for Refusing {
        fn flush(&mut self) -> Result<(), String> {
            Err("no flush".into())
        }
        fn wait(&mut self, _: usize) -> Result<(), String> {
            Ok(())
        }
        fn finished(&self, _: usize) -> bool {
            true
        }
        fn acquire(&mut self, _: usize) -> Result<(), String> {
            Ok(())
        }
        fn release(&mut self, _: usize) -> Result<(), String> {
            Ok(())
        }
    }
    let mut sampled = Sampled::new(3);
    let (picture, error) = sampled.show(&mut Refusing, 7u32).unwrap_err();
    assert_eq!((picture, error.as_str()), (7, "no flush"));
    assert_eq!(sampled.held(), 0);
}

#[test]
fn finishing_gives_every_picture_back_after_its_release() {
    let dropped = Rc::new(RefCell::new(Vec::new()));
    let mut gpu = Mock::default();
    let mut sampled = Sampled::new(3);
    sampled.show(&mut gpu, Tracked(0, dropped.clone())).unwrap();
    sampled.show(&mut gpu, Tracked(1, dropped.clone())).unwrap();
    sampled.finish(&mut gpu).unwrap();
    assert_eq!(*dropped.borrow(), vec![0, 1]);
    assert_eq!(gpu.log.last().map(String::as_str), Some("wait 1"));
    assert_eq!(sampled.held(), 0);
    assert!(
        gpu.log.contains(&"release 1".to_string()),
        "the shown picture is released, not dropped"
    );
}

#[test]
fn held_drop_finished_drops_only_done_slots_in_place() {
    let dropped = Rc::new(RefCell::new(Vec::new()));
    let mut held = Held::new();
    held.hold(0, Tracked(10, dropped.clone()));
    held.hold(1, Tracked(11, dropped.clone()));
    held.hold(2, Tracked(12, dropped.clone()));
    held.drop_finished(|slot| slot != 1);
    let mut got = dropped.borrow().clone();
    got.sort_unstable();
    assert_eq!(got, vec![10, 12]);
    assert!(held.take(0).is_none());
    assert!(held.take(1).is_some());
}

#[test]
fn interleaved_444_single_layer_imports_accept_ayuv_xyuv_y410_xv30() {
    let make = |drm_format: u32| {
        let mut desc = crate::dmabuf::Descriptor {
            num_objects: 1,
            num_layers: 1,
            ..Default::default()
        };
        desc.layers[0].drm_format = drm_format;
        desc.layers[0].num_planes = 1;
        desc.layers[0].object_index[0] = 0;
        desc
    };
    assert!(
        import_interleaved_layer(&make(fourcc(b"AYUV")), false).unwrap()
            == vk::Format::R8G8B8A8_UNORM
    );
    assert!(
        import_interleaved_layer(&make(fourcc(b"XYUV")), false).unwrap()
            == vk::Format::R8G8B8A8_UNORM
    );
    assert!(
        import_interleaved_layer(&make(fourcc(b"Y410")), true).unwrap()
            == vk::Format::A2R10G10B10_UNORM_PACK32
    );
    assert!(
        import_interleaved_layer(&make(fourcc(b"XV30")), true).unwrap()
            == vk::Format::A2R10G10B10_UNORM_PACK32
    );
    assert!(import_interleaved_layer(&make(fourcc(b"XYUV")), true).is_err());
    assert!(import_interleaved_layer(&make(fourcc(b"XV30")), false).is_err());
}

#[test]
fn sampling_is_on_unless_the_environment_says_0() {
    assert!(sample_switched_on(None));
    assert!(sample_switched_on(Some("1".as_ref())));
    assert!(!sample_switched_on(Some("0".as_ref())));
    assert_eq!(SAMPLED_HELD, MAPPED_HELD + 1);
}

#[test]
fn the_first_reason_against_sampling_is_the_one_given() {
    let all = Eligibility {
        switched_on: true,
        sampleable: true,
        spare_surface: true,
        stable_copy: false,
    };
    assert_eq!(route(all), Route::Sample);
    assert_eq!(
        route(Eligibility {
            switched_on: false,
            ..all
        }),
        Route::Copy("NIGHTJAR_VIDEO_SAMPLE_PICTURES=0")
    );
    assert!(
        matches!(route(Eligibility { stable_copy: true, sampleable: false, ..all }), Route::Copy(why) if why.contains("copy that outlives"))
    );
    assert!(
        matches!(route(Eligibility { sampleable: false, spare_surface: false, ..all }), Route::Copy(why) if why.contains("DMA-BUF"))
    );
    assert!(
        matches!(route(Eligibility { spare_surface: false, ..all }), Route::Copy(why) if why.contains("no surface"))
    );
}

#[test]
fn a_pool_that_maps_keeps_a_surface_more_when_pictures_are_sampled() {
    let held = mapped_held();
    assert_eq!(
        held,
        if sample_switched_on(std::env::var_os(SAMPLE_ENVIRONMENT).as_deref()) {
            SAMPLED_HELD
        } else {
            MAPPED_HELD
        }
    );
}

#[test]
fn the_log_says_which_path_is_taken() {
    assert!(describe_route(Route::Sample).contains("sampled in place"));
    assert!(describe_route(Route::Copy("why")).ends_with("why"));
}

#[test]
fn swapping_the_same_frame_releases_before_acquiring() {
    let mut gpu = Mock::default();
    swap_same_frame(&mut gpu, 1, 0).unwrap();
    assert_eq!(
        gpu.log,
        ["release 0", "acquire 1"],
        "release must run before acquire so the incoming frame ends in SHADER_READ_ONLY_OPTIMAL"
    );
    gpu.refuse_release = true;
    gpu.log.clear();
    assert!(swap_same_frame(&mut gpu, 2, 1).is_err());
    assert!(
        gpu.log.is_empty(),
        "acquire does not run when release fails"
    );
}

#[test]
fn cached_import_reuse_requires_zero_active_lent_frames() {
    assert!(can_reuse_cached_import(0));
    assert!(!can_reuse_cached_import(1));
    assert!(!can_reuse_cached_import(3));
}

#[test]
fn wrapped_textures_evict_when_vaapi_pool_generation_changes() {
    assert!(!should_evict_pool(None, 1));
    assert!(!should_evict_pool(Some(1), 1));
    assert!(should_evict_pool(Some(1), 2));
}

#[test]
fn vulkan_video_probe_views_use_plane_aspects_of_the_one_image() {
    // The common FFmpeg decode image is one multi-planar image: its planes are viewed with the
    // plane aspects, and it is one source (one semaphore) for the sampled acquire and release.
    assert!(
        plane_view_aspects(false) == [vk::ImageAspectFlags::PLANE_0, vk::ImageAspectFlags::PLANE_1]
    );
    assert_eq!(vk_video_sources(false), 1);
    // One image per plane (`DISABLE_MULTIPLANE`): each is a plain color image of its own.
    assert!(plane_view_aspects(true) == [vk::ImageAspectFlags::COLOR; 2]);
    assert_eq!(vk_video_sources(true), 2);
}

#[test]
fn vulkan_video_plane_views_use_the_copy_paths_plane_formats() {
    // The probe views (and the wrapped textures) use the formats `Planes` copies into: 8-bit
    // R8/R8G8, 10-bit R16/R16G16 — never the multi-planar decode format itself.
    assert!(plane_format(0, false, false).0 == vk::Format::R8_UNORM);
    assert!(plane_format(1, false, false).0 == vk::Format::R8G8_UNORM);
    assert!(plane_format(0, true, false).0 == vk::Format::R16_UNORM);
    assert!(plane_format(1, true, false).0 == vk::Format::R16G16_UNORM);
}

#[test]
fn native_vulkan_sampling_needs_the_two_plane_image_of_the_planes_depth_and_chroma() {
    use super::sample_state::native_vk_sampleable;
    // The exact two-plane 4:2:0 formats of each depth (`device::picture_format`), viewed as
    // R8/R8G8 or R16/R16G16 by the probe and the wrap (`plane_format`).
    let eight = vk::Format::G8_B8R8_2PLANE_420_UNORM;
    let ten = vk::Format::G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16;
    // (format, width, height, planes_w, planes_h, ten_bit, chroma444) -> sampleable
    assert_eq!(
        native_vk_sampleable(eight, 1920, 1080, 1920, 1080, false, false),
        Ok(())
    );
    assert_eq!(
        native_vk_sampleable(ten, 1920, 1080, 1920, 1080, true, false),
        Ok(())
    );
    // The depth must match: neither depth takes the other's two-plane format.
    for (format, ten_bit, depth) in [(eight, true, "10-bit"), (ten, false, "8-bit")] {
        let refused = native_vk_sampleable(format, 1920, 1080, 1920, 1080, ten_bit, false);
        assert!(
            refused.is_err_and(|why| why.contains("two-plane") && why.contains(depth)),
            "{depth} planes: {refused:?}"
        );
    }
    // A 4:4:4 presenter takes the 4:4:4 two-plane format of its depth, and
    // refuses a 4:2:0 picture (and the depth-swapped 4:4:4 format); the 4:2:0
    // planes likewise refuse every 4:4:4 two-plane format.
    let eight444 = vk::Format::G8_B8R8_2PLANE_444_UNORM;
    let ten444 = vk::Format::G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16;
    assert_eq!(
        native_vk_sampleable(eight444, 1920, 1080, 1920, 1080, false, true),
        Ok(())
    );
    assert_eq!(
        native_vk_sampleable(ten444, 1920, 1080, 1920, 1080, true, true),
        Ok(())
    );
    for (format, ten_bit) in [
        (eight, true),
        (ten, false),
        (eight444, true),
        (ten444, false),
    ] {
        // The refusal names the planes' shape the format failed to match.
        let depth = if ten_bit { "10-bit" } else { "8-bit" };
        let refused = native_vk_sampleable(format, 1920, 1080, 1920, 1080, ten_bit, true);
        assert!(
            refused.is_err_and(|why| {
                why.contains(depth) && why.contains("4:4:4") && why.contains("two-plane")
            }),
            "444 planes, format {}: {refused:?}",
            format.as_raw()
        );
    }
    // Packed/interleaved 4:4:4 formats are not two-plane pictures: refused at
    // the 4:4:4 planes (and at the 4:2:0 planes) at either depth.
    for (format, ten_bit) in [
        (vk::Format::G8_B8R8_2PLANE_444_UNORM, false),
        (vk::Format::G10X6_B10X6R10X6_2PLANE_444_UNORM_3PACK16, true),
        (vk::Format::R8G8B8A8_UNORM, false),
        (vk::Format::A2B10G10R10_UNORM_PACK32, true),
    ] {
        for chroma444 in [false, true] {
            // The exact-format 4:4:4 entry at the 4:4:4 planes is the Ok case
            // asserted above; every other pairing must refuse as two-plane.
            let exact =
                chroma444 && ((format == eight444 && !ten_bit) || (format == ten444 && ten_bit));
            if exact {
                continue;
            }
            let refused = native_vk_sampleable(format, 1920, 1080, 1920, 1080, ten_bit, chroma444);
            assert!(
                refused.is_err_and(|why| why.contains("two-plane")),
                "format {} chroma444={chroma444}: {refused:?}",
                format.as_raw()
            );
        }
    }
    // The coded size must be the planes' size, in both dimensions, at either depth.
    for (format, ten_bit) in [(eight, false), (ten, true)] {
        for (width, height) in [(1280, 1080), (1920, 720), (0, 0)] {
            let refused = native_vk_sampleable(format, width, height, 1920, 1080, ten_bit, false);
            assert!(
                refused.is_err_and(|why| why.contains("size")),
                "{width}x{height}: {refused:?}"
            );
        }
    }
}

#[test]
fn native_vulkan_barriers_respect_sharing_mode_and_queue_families() {
    use super::sample_state::{
        acquire, fresh_import_layout, native_sampled_acquire_barrier,
        native_sampled_release_barrier, native_vk_barrier_families, native_vk_family_sampleable,
        release,
    };
    use ash::vk::Handle as _;

    // Same family (EXCLUSIVE): no ownership transfer (`IGNORED`).
    assert_eq!(
        native_vk_barrier_families(vk::SharingMode::EXCLUSIVE, 3, 3),
        [vk::QUEUE_FAMILY_IGNORED; 4]
    );
    // Cross-family CONCURRENT (the production native output mode): Vulkan forbids
    // internal QFOT on CONCURRENT images (`VUID-VkImageMemoryBarrier2-image-04071`),
    // so both acquire and release stay `IGNORED`.
    assert_eq!(
        native_vk_barrier_families(vk::SharingMode::CONCURRENT, 7, 3),
        [vk::QUEUE_FAMILY_IGNORED; 4]
    );
    assert_eq!(
        native_vk_barrier_families(vk::SharingMode::CONCURRENT, 3, 7),
        [vk::QUEUE_FAMILY_IGNORED; 4]
    );
    // Cross-family EXCLUSIVE: explicit QFOT indices only when EXCLUSIVE.
    assert_eq!(
        native_vk_barrier_families(vk::SharingMode::EXCLUSIVE, 7, 3),
        [7, 3, 3, 7]
    );
    assert_eq!(
        native_vk_barrier_families(vk::SharingMode::EXCLUSIVE, 3, 7),
        [3, 7, 7, 3]
    );

    // Presenter eligibility refuses foreign-family EXCLUSIVE images (no one-sided QFOT).
    assert!(native_vk_family_sampleable(
        3,
        3,
        vk::SharingMode::EXCLUSIVE,
        false
    ));
    assert!(native_vk_family_sampleable(
        7,
        3,
        vk::SharingMode::CONCURRENT,
        true
    ));
    assert!(!native_vk_family_sampleable(
        7,
        3,
        vk::SharingMode::CONCURRENT,
        false
    ));
    assert!(!native_vk_family_sampleable(
        7,
        3,
        vk::SharingMode::EXCLUSIVE,
        false
    ));

    let image = vk::Image::from_raw(0x42);

    // Same-family and cross-family CONCURRENT barriers: graphics-queue-valid stages
    // only (never VIDEO_DECODE_KHR / VIDEO_DECODE_WRITE_KHR on the graphics queue) and
    // `QUEUE_FAMILY_IGNORED` indices.
    for (mode, decode_qf, presenter_qf) in [
        (vk::SharingMode::EXCLUSIVE, 3, 3),
        (vk::SharingMode::CONCURRENT, 7, 3),
    ] {
        let fams = native_vk_barrier_families(mode, decode_qf, presenter_qf);
        let acq = native_sampled_acquire_barrier(image, [fams[0], fams[1]]);
        assert_eq!(acq.image, image);
        assert_eq!(acq.src_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
        assert_eq!(acq.dst_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
        assert_eq!(
            acq.src_stage_mask.as_raw(),
            vk::PipelineStageFlags2::FRAGMENT_SHADER.as_raw(),
            "chains with FRAGMENT_SHADER timeline-semaphore wait; never VIDEO_DECODE_KHR"
        );
        assert_eq!(
            acq.src_access_mask.as_raw(),
            vk::AccessFlags2::NONE.as_raw(),
            "semaphore signal/wait handles decode write visibility; never VIDEO_DECODE_WRITE_KHR"
        );
        assert!(
            !acq.src_stage_mask
                .contains(vk::PipelineStageFlags2::VIDEO_DECODE_KHR)
        );
        assert!(
            !acq.src_access_mask
                .contains(vk::AccessFlags2::VIDEO_DECODE_WRITE_KHR)
        );
        assert_eq!(
            acq.dst_stage_mask.as_raw(),
            vk::PipelineStageFlags2::FRAGMENT_SHADER.as_raw()
        );
        assert_eq!(
            acq.dst_access_mask.as_raw(),
            vk::AccessFlags2::SHADER_SAMPLED_READ.as_raw()
        );
        assert_eq!(
            acq.old_layout.as_raw(),
            vk::ImageLayout::VIDEO_DECODE_DST_KHR.as_raw()
        );
        assert_eq!(
            acq.new_layout.as_raw(),
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw()
        );

        let rel = native_sampled_release_barrier(image, [fams[2], fams[3]]);
        assert_eq!(rel.image, image);
        assert_eq!(rel.src_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
        assert_eq!(rel.dst_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
        assert_eq!(
            rel.src_stage_mask.as_raw(),
            vk::PipelineStageFlags2::FRAGMENT_SHADER.as_raw()
        );
        assert_eq!(
            rel.src_access_mask.as_raw(),
            vk::AccessFlags2::SHADER_SAMPLED_READ.as_raw()
        );
        assert_eq!(
            rel.dst_stage_mask.as_raw(),
            vk::PipelineStageFlags2::NONE.as_raw()
        );
        assert_eq!(
            rel.dst_access_mask.as_raw(),
            vk::AccessFlags2::NONE.as_raw()
        );
        assert_eq!(
            rel.old_layout.as_raw(),
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw()
        );
        assert_eq!(
            rel.new_layout.as_raw(),
            vk::ImageLayout::VIDEO_DECODE_DST_KHR.as_raw()
        );
    }

    // Cross-family EXCLUSIVE QFOT shape: acquire uses `NONE/NONE` source masks
    // (`VUID-VkImageMemoryBarrier2-srcQueueFamilyIndex-03937`), release uses `NONE/NONE`
    // destination masks, and neither ever places `VIDEO_DECODE_KHR` on the graphics queue.
    let qfot_fams = native_vk_barrier_families(vk::SharingMode::EXCLUSIVE, 7, 3);
    let qfot_acq = native_sampled_acquire_barrier(image, [qfot_fams[0], qfot_fams[1]]);
    assert_eq!(qfot_acq.src_queue_family_index, 7);
    assert_eq!(qfot_acq.dst_queue_family_index, 3);
    assert_eq!(
        qfot_acq.src_stage_mask.as_raw(),
        vk::PipelineStageFlags2::NONE.as_raw()
    );
    assert_eq!(
        qfot_acq.src_access_mask.as_raw(),
        vk::AccessFlags2::NONE.as_raw()
    );
    assert_eq!(
        qfot_acq.dst_stage_mask.as_raw(),
        vk::PipelineStageFlags2::FRAGMENT_SHADER.as_raw()
    );
    assert_eq!(
        qfot_acq.dst_access_mask.as_raw(),
        vk::AccessFlags2::SHADER_SAMPLED_READ.as_raw()
    );
    let qfot_rel = native_sampled_release_barrier(image, [qfot_fams[2], qfot_fams[3]]);
    assert_eq!(qfot_rel.src_queue_family_index, 3);
    assert_eq!(qfot_rel.dst_queue_family_index, 7);
    assert_eq!(
        qfot_rel.dst_stage_mask.as_raw(),
        vk::PipelineStageFlags2::NONE.as_raw()
    );
    assert_eq!(
        qfot_rel.dst_access_mask.as_raw(),
        vk::AccessFlags2::NONE.as_raw()
    );

    // External DMA-BUF import acquire/release: pairs `EXTERNAL`/`FOREIGN_EXT` with
    // `presenter_family` directly from `GENERAL` (never `UNDEFINED` or `IGNORED`).
    for external_qf in [vk::QUEUE_FAMILY_EXTERNAL, vk::QUEUE_FAMILY_FOREIGN_EXT] {
        for presenter_qf in [0u32, 3, 7] {
            let (old_layout, from, to) = acquire(external_qf, fresh_import_layout(), presenter_qf);
            assert_eq!(old_layout.as_raw(), vk::ImageLayout::GENERAL.as_raw());
            assert_eq!(from, external_qf);
            assert_eq!(to, presenter_qf);
            assert_ne!(to, vk::QUEUE_FAMILY_IGNORED);
            let rel = release(image, presenter_qf, external_qf);
            assert_eq!(rel.src_queue_family_index, presenter_qf);
            assert_eq!(rel.dst_queue_family_index, external_qf);
            assert_eq!(rel.new_layout.as_raw(), vk::ImageLayout::GENERAL.as_raw());
        }
    }
}

#[test]
fn native_wrapped_cache_evicts_a_dead_sessions_entries_and_stays_bounded() {
    use super::sample_state::{
        WRAPPED_LIMIT, native_cache_has_room, native_entry_stale, native_eviction_keys,
        native_output_count, should_evict_native_generation,
    };
    use std::collections::HashMap;
    // Generation decision: same session keeps its entries, a new session evicts them.
    assert!(!should_evict_native_generation(None, 1));
    assert!(!should_evict_native_generation(Some(1), 1));
    assert!(should_evict_native_generation(Some(1), 2));
    assert!(!native_entry_stale(1, 1));
    assert!(native_entry_stale(1, 2));
    assert_eq!(
        native_eviction_keys([(10, 1), (11, 1), (12, 2)].into_iter(), 2),
        vec![10, 11],
        "only the dead session's entries are selected"
    );
    // WRAPPED_LIMIT arithmetic: a session capped at 60 DPB slots leases slots + 2 = 62
    // output images, which fits the 64-entry cache with two entries of headroom.
    assert_eq!(WRAPPED_LIMIT, 64);
    assert_eq!(native_output_count(60), 62);
    assert!(native_output_count(60) < WRAPPED_LIMIT);
    assert_eq!(WRAPPED_LIMIT - native_output_count(60), 2);
    assert!(native_cache_has_room(WRAPPED_LIMIT - 1, WRAPPED_LIMIT));
    assert!(!native_cache_has_room(WRAPPED_LIMIT, WRAPPED_LIMIT));
    // Simulate the cache bookkeeping across two sessions at the same size, without SDL:
    // session 1 fills its ring, session 2's images would exhaust the cache past the limit,
    // and evicting the stale generation (the decision above) frees the whole budget again.
    let mut cache: HashMap<usize, u64> = HashMap::new();
    for key in 0..native_output_count(60) {
        assert!(native_cache_has_room(cache.len(), WRAPPED_LIMIT));
        cache.insert(1_000 + key, 1);
    }
    assert_eq!(cache.len(), native_output_count(60));
    // Without eviction, the second session's ring runs past WRAPPED_LIMIT.
    let mut key = 2_000;
    while native_cache_has_room(cache.len(), WRAPPED_LIMIT) {
        cache.insert(key, 2);
        key += 1;
    }
    assert_eq!(cache.len(), WRAPPED_LIMIT);
    assert!(!native_cache_has_room(cache.len(), WRAPPED_LIMIT));
    // Generation-keyed eviction drops every session-1 entry, leaving room for session 2.
    let evict = native_eviction_keys(cache.iter().map(|(&k, &g)| (k, g)), 2);
    assert_eq!(evict.len(), native_output_count(60));
    for key in evict {
        cache.remove(&key);
    }
    assert!(cache.values().all(|&g| g == 2), "no stale entry remains");
    // Session 2 now completes its own 62-image ring inside the same 64-entry budget.
    while cache.len() < native_output_count(60) {
        let next = 3_000 + cache.len();
        assert!(native_cache_has_room(cache.len(), WRAPPED_LIMIT));
        cache.insert(next, 2);
    }
    assert_eq!(cache.len(), native_output_count(60));
}

#[test]
fn an_eviction_clears_sampled_pass_states_and_invalidates_a_failed_draw() {
    // (evicted, had_sampled, sampled_hit) -> (clear before draw, invalidate on failure):
    // eviction alone clears (states keyed by recycled texture pointers) and invalidates;
    // a sampled frame shown or replaced invalidates only; nothing sampled is a no-op.
    assert_eq!(sampled_pass_actions(false, false, false), (false, false));
    assert_eq!(sampled_pass_actions(true, false, false), (true, true));
    assert_eq!(sampled_pass_actions(false, true, false), (false, true));
    assert_eq!(sampled_pass_actions(false, false, true), (false, true));
    assert_eq!(sampled_pass_actions(true, true, true), (true, true));
}

#[test]
fn vulkan_video_sampling_needs_a_shared_or_renderer_owned_image() {
    // Sampled in place only where no ownership transfer is queued: shared with every family, or
    // already the renderer's. An image owned by a decode family or imported from outside Vulkan
    // is copied as before (the copy refuses the former visibly, releases the latter to VA-API).
    assert!(vk_video_family_sampleable(vk::QUEUE_FAMILY_IGNORED, 3));
    assert!(vk_video_family_sampleable(3, 3));
    assert!(!vk_video_family_sampleable(7, 3));
    assert!(!vk_video_family_sampleable(vk::QUEUE_FAMILY_EXTERNAL, 3));
}

#[test]
fn native_swap_barriers_combine_acquire_and_release() {
    use super::sample_state::{native_swap_barriers, native_vk_barrier_families};
    use ash::vk::Handle as _;

    let acq = native_vk_barrier_families(vk::SharingMode::EXCLUSIVE, 2, 5);
    let rel = native_vk_barrier_families(vk::SharingMode::CONCURRENT, 2, 5);
    let barriers = native_swap_barriers(
        vk::Image::from_raw(0x10),
        acq,
        vk::Image::from_raw(0x20),
        rel,
    );
    assert_eq!(barriers[0].image, vk::Image::from_raw(0x10));
    assert_eq!(
        barriers[0].old_layout.as_raw(),
        vk::ImageLayout::VIDEO_DECODE_DST_KHR.as_raw()
    );
    assert_eq!(
        barriers[0].new_layout.as_raw(),
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw()
    );
    assert_eq!(barriers[0].src_queue_family_index, 2);
    assert_eq!(barriers[0].dst_queue_family_index, 5);

    assert_eq!(barriers[1].image, vk::Image::from_raw(0x20));
    assert_eq!(
        barriers[1].old_layout.as_raw(),
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL.as_raw()
    );
    assert_eq!(
        barriers[1].new_layout.as_raw(),
        vk::ImageLayout::VIDEO_DECODE_DST_KHR.as_raw()
    );
    assert_eq!(barriers[1].src_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
    assert_eq!(barriers[1].dst_queue_family_index, vk::QUEUE_FAMILY_IGNORED);
}

#[test]
fn multiplane_wrapped_textures_select_per_plane_vulkan_aspects() {
    use super::sample_state::{import_plane_view_aspects, plane_view_aspects};

    assert!(
        import_plane_view_aspects(2) == [vk::ImageAspectFlags::PLANE_0, vk::ImageAspectFlags::PLANE_1],
        "two-plane combined VA-API imports must wrap PLANE_0 and PLANE_1, never COLOR"
    );
    assert!(
        import_plane_view_aspects(1) == [vk::ImageAspectFlags::COLOR, vk::ImageAspectFlags::COLOR],
        "single-plane imports wrap COLOR"
    );
    assert!(
        plane_view_aspects(false) == [vk::ImageAspectFlags::PLANE_0, vk::ImageAspectFlags::PLANE_1],
        "multi-planar Vulkan video images must wrap PLANE_0 and PLANE_1"
    );
    assert!(
        plane_view_aspects(true) == [vk::ImageAspectFlags::COLOR, vk::ImageAspectFlags::COLOR],
        "separate single-plane images wrap COLOR"
    );
}

#[test]
fn sdl_vulkan_interop_patch_honors_wrapped_image_plane_aspect() {
    let patch = include_str!("../../../vendor/sdl3-src/patches/vulkan-interop.patch");
    assert!(
        patch.contains("VK_STRUCTURE_TYPE_IMAGE_VIEW_USAGE_CREATE_INFO")
            && patch.contains("sampledUsage.usage = VK_IMAGE_USAGE_SAMPLED_BIT"),
        "sampling views must not inherit video decode usage from the image"
    );
    let prop = crate::stream::pyrowave_sdk::zero_copy::TEXTURE_IMAGE_ASPECT_PROPERTY
        .to_str()
        .unwrap();
    assert!(
        patch.contains("SDL_PROP_GPU_TEXTURE_CREATE_VULKAN_IMAGE_ASPECT_NUMBER"),
        "vulkan-interop.patch must define the wrapped Vulkan image aspect property"
    );
    assert!(
        patch.contains(prop),
        "vulkan-interop.patch must match TEXTURE_IMAGE_ASPECT_PROPERTY ({prop})"
    );
    assert!(
        patch.contains("VK_IMAGE_ASPECT_PLANE_0_BIT")
            && patch.contains("VK_IMAGE_ASPECT_PLANE_1_BIT")
            && patch.contains("VK_IMAGE_ASPECT_PLANE_2_BIT")
            && patch.contains("texture->aspectFlags = (VkImageAspectFlags)aspectProp;"),
        "vulkan-interop.patch must accept PLANE_0..2 and apply them to texture->aspectFlags"
    );
}

#[test]
fn failed_release_quarantines_picture_and_poisons_future_show_and_finish() {
    let dropped = Rc::new(RefCell::new(Vec::new()));
    let mut gpu = Mock::default();
    let mut sampled = Sampled::new(3);
    sampled.show(&mut gpu, Tracked(10, dropped.clone())).unwrap();
    gpu.refuse_release = true;
    let (pic, _err) = sampled.show(&mut gpu, Tracked(11, dropped.clone())).unwrap_err();
    drop(pic);
    assert_eq!(*dropped.borrow(), vec![11], "unshown picture dropped; unreleased 10 quarantined");
    assert!(sampled.has_quarantined());
    assert_eq!(sampled.held(), 1);
    // Subsequent show() and finish() must keep failing persistently while picture 10 is quarantined.
    gpu.refuse_release = false;
    let (pic2, _err) = sampled.show(&mut gpu, Tracked(12, dropped.clone())).unwrap_err();
    drop(pic2);
    assert!(
        sampled.finish(&mut gpu).is_err(),
        "finish() must report an error while quarantined pictures remain unreleased"
    );
    assert_eq!(*dropped.borrow(), vec![11, 12], "quarantined picture must not be collected early");
    assert_eq!(sampled.held(), 1);
}

#[cfg(target_os = "linux")]
#[test]
fn mutable_drm_modifier_view_format_lists_are_nonempty_for_multiplane_formats() {
    use super::imports::compatible_view_formats;

    let nv12 = compatible_view_formats(vk::Format::G8_B8R8_2PLANE_420_UNORM).expect("NV12 list");
    assert!(
        nv12 == [
            vk::Format::G8_B8R8_2PLANE_420_UNORM,
            vk::Format::R8_UNORM,
            vk::Format::R8G8_UNORM,
        ]
    );
    let p010 = compatible_view_formats(vk::Format::G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16)
        .expect("P010 list");
    assert!(
        p010 == [
            vk::Format::G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16,
            vk::Format::R16_UNORM,
            vk::Format::R16G16_UNORM,
        ]
    );
    assert!(compatible_view_formats(vk::Format::R8G8B8A8_UNORM).is_none());
}
