//! Unit tests for KMS display-plane scanout.

use super::*;
use crate::config::{Settings, Upscaling};

#[test]
fn pictures_stay_with_the_renderer_where_it_has_work_on_them() {
    assert_eq!(renderer_work(&Settings::default()), None);
    assert_eq!(
        renderer_work(&Settings {
            upscaling: Upscaling::Fsr1,
            ..Settings::default()
        }),
        Some("Upscaling")
    );
    // MetalFX is macOS's: a stored choice asks nothing of the renderer here.
    assert_eq!(
        renderer_work(&Settings {
            upscaling: Upscaling::MetalFx,
            ..Settings::default()
        }),
        None
    );
    assert_eq!(
        renderer_work(&Settings {
            frame_warp: true,
            ..Settings::default()
        }),
        Some("Frame Warp")
    );
    assert_eq!(
        renderer_work(&Settings {
            motion_cover: true,
            ..Settings::default()
        }),
        Some("Smooth over lost frames")
    );
    assert_eq!(
        renderer_work(&Settings {
            frame_generation: crate::config::FrameGeneration::Own,
            ..Settings::default()
        }),
        Some("Frame generation on this device")
    );
    assert_eq!(
        renderer_work(&Settings {
            prefer_yuv444: true,
            ..Settings::default()
        }),
        Some("4:4:4 full color")
    );
}

#[test]
fn planes_need_kms_the_setting_and_opengl() {
    // The tests never draw through KMS.
    assert!(
        possible(true, "opengl")
            .unwrap_err()
            .contains("not drawing straight to the display")
    );
    assert!(planned(&Settings::default(), "opengl").is_err());
}

#[test]
fn hdr_blob_retires_superseded_ids_on_update_and_disable() {
    let mut active = None;
    assert_eq!(atomic::retire_hdr_blob(&mut active, Some(10)), None);
    assert_eq!(active, Some(10));
    assert_eq!(atomic::retire_hdr_blob(&mut active, Some(11)), Some(10));
    assert_eq!(active, Some(11));
    assert_eq!(atomic::retire_hdr_blob(&mut active, Some(11)), None);
    assert_eq!(active, Some(11));
    assert_eq!(atomic::retire_hdr_blob(&mut active, None), Some(11));
    assert_eq!(active, None);
    assert_eq!(atomic::retire_hdr_blob(&mut active, None), None);
}

#[test]
fn tearing_commit_pairs_nonblock_with_async_flip_and_keeps_ebusy_nonfatal() {
    assert_eq!(
        commit_flags(true, false),
        drm::ATOMIC_NONBLOCK | drm::ATOMIC_PAGE_FLIP_ASYNC
    );
    assert_eq!(
        commit_flags(true, true),
        drm::ATOMIC_NONBLOCK | drm::ATOMIC_PAGE_FLIP_ASYNC
    );
    assert_eq!(commit_flags(false, true), drm::ATOMIC_ALLOW_MODESET);
    assert_eq!(commit_flags(false, false), 0);

    assert_eq!(
        classify_async_error(&std::io::Error::from_raw_os_error(libc::EBUSY)),
        AsyncFallback::TransientBusy
    );
    assert_eq!(
        classify_async_error(&std::io::Error::from_raw_os_error(libc::EINVAL)),
        AsyncFallback::Unsupported
    );
}

#[test]
fn nonblock_commit_retains_previous_picture_and_retired_fbs_until_next_commit() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Held(Arc<AtomicUsize>);
    impl Drop for Held {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    let dropped_a = Arc::new(AtomicUsize::new(0));
    let dropped_b = Arc::new(AtomicUsize::new(0));
    let mut on_screen = Some(Held(dropped_a.clone()));
    let mut retention = AsyncRetention::default();
    let mut retired = vec![Framebuffer::test_dummy(101)];

    // First non-blocking async commit flips from fb 10 -> fb 20; fb 10 and retired fb 101 stay alive.
    assert!(retention.finish_commit(true, 10, &mut retired).is_empty());
    assert!(retired.is_empty());
    assert_eq!(retention.prev_fb, 10);
    retention.keep(&mut on_screen, Held(dropped_b.clone()));
    assert_eq!(dropped_a.load(Ordering::Relaxed), 0);

    // Second non-blocking commit retires fb 101 from the completed first flip and defers fb 102.
    let mut retired_2 = vec![Framebuffer::test_dummy(102)];
    let ready: Vec<u32> = retention
        .finish_commit(true, 20, &mut retired_2)
        .into_iter()
        .map(|fb| fb.id)
        .collect();
    assert_eq!(ready, vec![101]);
    assert_eq!(retention.prev_fb, 20);
    retention.keep(&mut on_screen, Held(Arc::new(AtomicUsize::new(0))));
    assert_eq!(dropped_a.load(Ordering::Relaxed), 1);
    assert_eq!(dropped_b.load(Ordering::Relaxed), 0);

    // A blocking commit clears the previous picture and drains all pending retired framebuffers.
    let mut retired_3 = vec![Framebuffer::test_dummy(103)];
    let ready: Vec<u32> = retention
        .finish_commit(false, 30, &mut retired_3)
        .into_iter()
        .map(|fb| fb.id)
        .collect();
    assert_eq!(ready, vec![102, 103]);
    assert_eq!(retention.prev_fb, 0);
    assert_eq!(dropped_b.load(Ordering::Relaxed), 1);
}

#[test]
fn late_commit_only_runs_for_fixed_refresh_blocking_flips() {
    assert!(should_late_commit(false, false));
    assert!(!should_late_commit(true, false));
    assert!(!should_late_commit(false, true));
    assert!(!should_late_commit(true, true));
}

#[test]
fn gpu_dmabuf_overlay_plane_alternates_double_buffered_fbs_and_describes_backing() {
    let overlay = OverlayPlane {
        plane: 64,
        backing: OverlayBacking::GpuDmabuf {
            fbs: [Framebuffer::test_dummy(201), Framebuffer::test_dummy(202)],
            format: plan::fourcc(b"AB24"),
            modifier: 0x0100_0000_0000_0002,
        },
        front: 0,
        shown: false,
        change: None,
    };
    assert_eq!(overlay.fb_id(0), 201);
    assert_eq!(overlay.fb_id(1), 202);
    assert_eq!(overlay.fb_id(2), 201);
    assert_eq!(
        overlay.description(true),
        "GPU DMA-BUF AB24 modifier 0x100000000000002"
    );

    let dumb = OverlayPlane {
        plane: 64,
        backing: OverlayBacking::Dumb {
            buffers: Vec::new(),
            buffer_dirty: [None, None],
        },
        front: 0,
        shown: false,
        change: None,
    };
    assert_eq!(dumb.description(true), "GPU readback");
    assert_eq!(dumb.description(false), "software");
}
