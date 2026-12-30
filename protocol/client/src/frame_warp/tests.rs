use super::*;

fn model(mouse: bool, stick: bool) -> Model {
    Model {
        generation: 1,
        mouse_locked: mouse,
        stick_locked: stick,
        picture_width: 1000,
        picture_height: 500,
        mouse_gain: [-0.5, -0.25],
        stick_gain: [-1000.0, 500.0],
        stick_deadzone: 0.0,
        stick_exponent: 1.0,
        max_offset: [200.0, 100.0],
        lag_us: 30_000,
        confidence: 0.9,
        focal: 0.0,
    }
}

fn tags(tags: &[Tag]) -> Tags {
    Tags {
        model_generation: 1,
        tags: tags.to_vec(),
    }
}

const SETTLED: u64 = 10_000_000;

#[test]
fn mouse_input_the_frame_lacks_shifts_it() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    // The model fades in over 150 ms; settle it first.
    p.warp(0, SETTLED - FADE.as_micros() as u64 - 1);
    p.note_mouse(100, 40, SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 5,
            mouse_x: 60,
            mouse_y: 40,
            ..Tag::default()
        }]),
        SETTLED,
    );
    let warp = p.warp(5, SETTLED + 1000);
    // 40 counts in x still in flight: -0.5 px per count.
    assert_eq!(warp.pixels, [-20.0, 0.0]);
    assert_eq!(warp.uv, [-0.02, 0.0]);
    assert!(warp.active);
}

#[test]
fn a_peek_shifts_alike_but_counts_nothing() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, SETTLED - FADE.as_micros() as u64 - 1);
    p.note_mouse(100, 40, SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 5,
            mouse_x: 60,
            mouse_y: 40,
            ..Tag::default()
        }]),
        SETTLED,
    );
    let before = p.status(SETTLED);
    assert_eq!(p.peek(5, SETTLED + 1000).pixels, [-20.0, 0.0]);
    assert_eq!(p.peek(50, SETTLED + 1000), Warp::default());
    let after = p.status(SETTLED + 1000);
    assert_eq!(
        (after.warped, after.untagged),
        (before.warped, before.untagged)
    );
    assert_eq!(p.warp(5, SETTLED + 1000).pixels, [-20.0, 0.0]);
    assert_eq!(p.status(SETTLED + 1000).warped, before.warped + 1);
}

#[test]
fn shift_fades_in_over_the_fade_time() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.note_mouse(100, 0, 0);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            ..Tag::default()
        }]),
        0,
    );
    // A rebase does not happen at once: input was just sent.
    let first = p.warp(1, 0);
    assert!(!first.active, "{first:?}");
    let half = p.warp(1, FADE.as_micros() as u64 / 2);
    assert!((half.pixels[0] + 25.0).abs() < 0.5, "{half:?}");
    let full = p.warp(1, FADE.as_micros() as u64 * 2);
    assert_eq!(full.pixels, [-50.0, 0.0]);
}

#[test]
fn idle_input_rebases_lost_counts() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, 0);
    // The host never counted these 30.
    p.note_mouse(30, 0, 0);
    let idle = REBASE_IDLE.as_micros() as u64;
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            ..Tag::default()
        }]),
        idle,
    );
    assert_eq!(p.warp(1, idle + 1).pixels, [0.0, 0.0]);
    // New input counts from the new base.
    p.note_mouse(10, 0, idle + 2);
    p.on_tags(
        &tags(&[Tag {
            frame: 2,
            ..Tag::default()
        }]),
        idle + 3,
    );
    assert_eq!(p.warp(2, idle + 4).pixels, [-5.0, 0.0]);
}

#[test]
fn a_missing_tag_is_extrapolated_from_the_two_before() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, SETTLED - 200_000);
    p.note_mouse(500, 0, SETTLED);
    p.on_tags(
        &tags(&[
            Tag {
                frame: 10,
                mouse_x: 100,
                ..Tag::default()
            },
            Tag {
                frame: 11,
                mouse_x: 200,
                ..Tag::default()
            },
        ]),
        SETTLED,
    );
    // Frame 13 would reflect 400 if the rate held, leaving 100 counts.
    let warp = p.warp(13, SETTLED + 1);
    assert_eq!(warp.pixels, [-50.0, 0.0]);
    assert_eq!(p.status(SETTLED + 1).extrapolated, 1);
    // Too far ahead: no tag at all.
    let none = p.warp(30, SETTLED + 2);
    assert!(!none.active);
    assert_eq!(p.status(SETTLED + 2).untagged, 1);
}

#[test]
fn a_flat_model_slides_the_picture() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, SETTLED - 200_000);
    p.note_mouse(100, 40, SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            ..Tag::default()
        }]),
        SETTLED,
    );
    let warp = p.warp(1, SETTLED + 1);
    assert_eq!((warp.pixels, warp.lens), ([-50.0, -10.0], FLAT));
    assert_eq!(
        source([0.9, 0.2], warp.uv, warp.lens),
        [0.9 + 0.05, 0.2 + 0.02]
    );
    assert_eq!(Warp::default().lens, FLAT);
}

/// Where a camera with a lens of `focal` pixels, turned so that the picture's centre moved by
/// the angles `turn` (radians, about the upright axis then the level one), shows the output
/// point `p` of a picture of `size` pixels: its ray turned back, as fractions of the picture.
fn turned_back(p: [f32; 2], turn: [f64; 2], focal: f64, size: [f64; 2]) -> [f64; 2] {
    let (x, y, z) = (
        (f64::from(p[0]) - 0.5) * size[0],
        (f64::from(p[1]) - 0.5) * size[1],
        focal,
    );
    let (x, z) = (
        x * turn[0].cos() - z * turn[0].sin(),
        x * turn[0].sin() + z * turn[0].cos(),
    );
    let (y, z) = (
        y * turn[1].cos() - z * turn[1].sin(),
        y * turn[1].sin() + z * turn[1].cos(),
    );
    [0.5 + focal * x / z / size[0], 0.5 + focal * y / z / size[1]]
}

#[test]
fn a_lens_turns_the_picture_as_a_camera_does() {
    // 1000 pixels wide through a 500 pixel lens: a 90 degree field of view.
    let mut p = Predictor::new(None);
    p.on_model(Model {
        focal: 500.0,
        ..model(true, false)
    });
    p.warp(0, SETTLED - 200_000);
    p.note_mouse(100, 0, SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            ..Tag::default()
        }]),
        SETTLED,
    );
    let warp = p.warp(1, SETTLED + 1);
    // The game turned by 50 / 500 radians; the centre shows it as the tangent.
    let angle = -50.0f64 / 500.0;
    assert!(
        (f64::from(warp.pixels[0]) - 500.0 * angle.tan()).abs() < 1e-3,
        "{warp:?}"
    );
    assert_eq!(warp.pixels[1], 0.0);
    for at in [
        [0.5, 0.5],
        [0.0, 0.5],
        [1.0, 0.5],
        [0.25, 0.1],
        [0.9, 0.95],
        [1.0, 0.0],
    ] {
        let exact = turned_back(at, [angle, 0.0], 500.0, [1000.0, 500.0]);
        let drawn = source(at, warp.uv, warp.lens);
        assert!(
            (f64::from(drawn[0]) - exact[0]).abs() < 1e-5
                && (f64::from(drawn[1]) - exact[1]).abs() < 1e-5,
            "{at:?}: {drawn:?}, {exact:?}"
        );
    }
    // The right edge moves almost twice as far as the centre, and a flat shift misses that.
    let edge = 1.0 - source([1.0, 0.5], warp.uv, warp.lens)[0];
    assert!(edge / -warp.uv[0] < -1.7, "{edge}");

    // Both axes at once, 30 by 12 pixels at the centre: the two turns' order, which the terms
    // leave out, moves the corners by less than a pixel.
    let (pixels, lens) = lens_terms([30.0, -12.0], 500.0, (1000, 500));
    let uv = [pixels[0] / 1000.0, pixels[1] / 500.0];
    for at in [
        [0.5, 0.5],
        [0.0, 0.0],
        [1.0, 0.0],
        [0.0, 1.0],
        [1.0, 1.0],
        [0.3, 0.8],
    ] {
        let exact = turned_back(at, [30.0 / 500.0, -12.0 / 500.0], 500.0, [1000.0, 500.0]);
        let drawn = source(at, uv, lens);
        let off = ((f64::from(drawn[0]) - exact[0]) * 1000.0)
            .hypot((f64::from(drawn[1]) - exact[1]) * 500.0);
        assert!(off < 1.0, "{at:?}: {off} px");
        let back = destination(drawn, uv, lens).unwrap();
        assert!(
            (back[0] - at[0]).abs() < 1e-4 && (back[1] - at[1]).abs() < 1e-4,
            "{at:?}: {back:?}"
        );
    }
    assert!(
        (field_of_view(&Model {
            focal: 500.0,
            ..model(true, false)
        })
        .unwrap()
            - 90.0)
            .abs()
            < 1e-3
    );
    assert_eq!(field_of_view(&model(true, false)), None);
    // No lens, or a broken one, is a flat picture.
    assert_eq!(
        lens_terms([30.0, -12.0], 0.0, (1000, 500)),
        ([30.0, -12.0], FLAT)
    );
    assert_eq!(
        lens_terms([30.0, -12.0], f32::NAN, (1000, 500)),
        ([30.0, -12.0], FLAT)
    );
    // A point level with the camera or behind it is held at the least depth.
    let wide = source([1.0, 0.5], [0.0, 0.0], [-3.0, 0.0, 1.0, 1.0]);
    assert_eq!(wide, [0.5 + 0.5 / MIN_DEPTH, 0.5]);
    assert_eq!(
        destination([40.0, 0.5], [0.0, 0.0], [-3.0, 0.0, 1.0, 1.0]),
        None
    );
}

#[test]
fn shifts_are_clamped_to_the_model_limit() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, SETTLED - 200_000);
    p.note_mouse(10_000, -10_000, SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            ..Tag::default()
        }]),
        SETTLED,
    );
    assert_eq!(p.warp(1, SETTLED + 1).pixels, [-200.0, 100.0]);
}

#[test]
fn stick_shift_integrates_what_was_held_after_the_tags_packet() {
    let mut p = Predictor::new(Some(0));
    p.on_model(model(false, true));
    p.warp(0, SETTLED - 200_000);
    // Packet 1 centred at t, packet 2 full right 10 ms later, held since.
    p.note_controller(0, (0, 0), SETTLED);
    p.note_controller(0, (32767, 0), SETTLED + 10_000);
    // A packet of another pad is not counted.
    p.note_controller(1, (32767, 32767), SETTLED + 10_500);
    // The frame reflects packet 2 held for 5 ms.
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            controller_seq: 2,
            controller_held_us: 5_000,
            ..Tag::default()
        }]),
        SETTLED + 20_000,
    );
    // At +40 ms: 25 ms of full right not reflected = 0.025 s * -1000 px/s.
    let warp = p.warp(1, SETTLED + 40_000);
    assert!((warp.pixels[0] + 25.0).abs() < 0.01, "{warp:?}");
    assert!(warp.pixels[1].abs() < 1e-6);
}

#[test]
fn each_scanline_follows_the_held_stick_in_panel_order() {
    let mut p = Predictor::new(Some(0));
    p.on_model(model(false, true));
    p.warp(0, SETTLED - 200_000);
    p.note_controller(0, (32767, 0), SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            controller_seq: 1,
            controller_held_us: 0,
            ..Tag::default()
        }]),
        SETTLED,
    );
    let centre = SETTLED + 30_000;
    let mid = p.warp(1, centre);
    for (rotation, first, last) in [
        (0, [0.5, 0.0], [0.5, 1.0]),
        (1, [0.0, 0.5], [1.0, 0.5]),
        (2, [0.5, 1.0], [0.5, 0.0]),
        (3, [1.0, 0.5], [0.0, 0.5]),
    ] {
        let scan = Scanout {
            lead: Duration::from_millis(4),
            rotation: Some(rotation),
        };
        let warp = p.shift(1, centre, false, scan);
        assert_eq!(warp, p.shift(1, centre, true, scan));
        assert_eq!(warp.pixels, mid.pixels);
        for (point, ms) in [(first, 26.0), ([0.5, 0.5], 30.0), (last, 34.0)] {
            let source = source_homography(point, warp.uv, warp.lens, [warp.v2[2], warp.v2[3]]);
            assert!(
                ((source[0] - point[0]) * 1000.0 - ms).abs() < 0.001,
                "{rotation} {source:?}"
            );
            assert_eq!(source[1], point[1]);
        }
    }
}

#[test]
fn scanline_prediction_respects_time_and_motion_limits() {
    let mut p = Predictor::new(Some(0));
    p.on_model(model(false, true));
    p.warp(0, SETTLED - 200_000);
    p.note_controller(0, (0, 32767), SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            controller_seq: 1,
            controller_held_us: 0,
            ..Tag::default()
        }]),
        SETTLED,
    );
    let scan = Scanout {
        lead: Duration::from_millis(8),
        rotation: Some(0),
    };
    let at = SETTLED + 30_000;
    let warp = p.shift(1, at, false, scan);
    // At 8 ms the 12 ms cap leaves 4 ms to either side. 500 px/s on 500 rows.
    assert!(
        ((warp.lens[3] - 1.0).abs() - 0.008).abs() < 1e-5,
        "{warp:?}"
    );
    for invalid in [
        Scanout {
            rotation: None,
            ..scan
        },
        Scanout {
            lead: Duration::ZERO,
            ..scan
        },
        Scanout {
            lead: Duration::MAX,
            ..scan
        },
    ] {
        assert_eq!(p.shift(1, at, false, invalid), p.peek(1, at));
    }
    assert_eq!(p.shift(2, at, false, scan), p.peek(2, at), "missing tag");
    let max = SETTLED + 210_000;
    assert_eq!(
        p.shift(1, max, false, scan),
        p.peek(1, max),
        "offset saturated"
    );
    for next in [-32767, 0] {
        p.note_controller(0, (0, next), max);
        assert_eq!(
            p.shift(1, max + 15_000, false, scan),
            p.peek(1, max + 15_000),
            "reversed or released"
        );
    }
}

#[test]
fn stick_counts_ahead_of_the_client_shift_nothing() {
    let mut p = Predictor::new(Some(0));
    p.on_model(model(false, true));
    p.warp(0, SETTLED - 200_000);
    p.note_controller(0, (32767, 0), SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            controller_seq: 9,
            controller_held_us: 0,
            ..Tag::default()
        }]),
        SETTLED + 1,
    );
    assert_eq!(p.warp(1, SETTLED + 50_000).pixels, [0.0, 0.0]);
}

#[test]
fn unlocking_fades_out_with_the_last_locked_gains() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, SETTLED - 200_000);
    p.note_mouse(40, 0, SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            ..Tag::default()
        }]),
        SETTLED,
    );
    assert_eq!(p.warp(1, SETTLED + 1).pixels, [-20.0, 0.0]);
    p.on_model(Model {
        mouse_locked: false,
        generation: 2,
        ..model(false, false)
    });
    let half = p.warp(1, SETTLED + 1 + FADE.as_micros() as u64 / 2);
    assert!((half.pixels[0] + 10.0).abs() < 0.2, "{half:?}");
    assert!(!p.warp(1, SETTLED + 1 + FADE.as_micros() as u64).active);
}

#[test]
fn a_start_request_restarts_the_counts_and_a_repeat_keeps_them() {
    let warp = FrameWarp::new(None, 64);
    warp.note_mouse(50, 0);
    warp.on_model(model(true, false));
    let mut mask = Mask::new(2, 8, 8);
    mask.set(1, 1, true);
    warp.on_mask(mask);
    let request = warp.request(true);
    let base = request.base;
    assert!(base.enabled && base.controller.is_none() && base.mask_max_width == 64 && base.lens);
    assert_eq!(request.encode()[0], 2, "always the current request");
    assert_eq!(request.gyro_pad(), None, "no pad, no gyro");
    assert_eq!(
        FrameWarp::new(Some(2), 64).request(true).gyro_pad(),
        Some(2)
    );
    assert_eq!(warp.status().model, None);
    assert_eq!(warp.mask_since(None), None);
    warp.on_model(model(true, false));
    warp.request(true);
    assert!(warp.status().model.is_some());
    warp.request(false);
    warp.request(true);
    assert_eq!(warp.status().model, None);
}

#[test]
fn mask_generation_follows_the_mask() {
    let warp = FrameWarp::new(None, 64);
    assert_eq!(warp.mask_since(None), None);
    let mut mask = Mask::new(3, 4, 2);
    mask.set(1, 1, true);
    warp.on_mask(mask.clone());
    assert_eq!(warp.mask_since(None), Some(Some(Arc::new(mask))));
    assert_eq!(warp.mask_since(Some(3)), None);
    warp.on_mask(Mask {
        generation: 4,
        ..Mask::default()
    });
    assert_eq!(warp.mask_since(Some(3)), Some(None));
    assert_eq!(warp.status().mask_cells, 0);
}

#[test]
fn stale_tags_do_not_rebase() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, 0);
    p.on_tags(
        &tags(&[Tag {
            frame: 9,
            ..Tag::default()
        }]),
        REBASE_IDLE.as_micros() as u64,
    );
    p.note_mouse(50, 0, 2_000_000);
    // An older frame's tag arriving late after an idle spell must not reset the base.
    p.on_tags(
        &tags(&[Tag {
            frame: 8,
            ..Tag::default()
        }]),
        4_000_000,
    );
    p.on_tags(
        &tags(&[Tag {
            frame: 10,
            ..Tag::default()
        }]),
        2_000_001,
    );
    assert_eq!(p.warp(10, 4_000_001).pixels, [-25.0, 0.0]);
}

#[test]
fn input_seq_counts_the_input_that_can_move_the_shift() {
    let warp = FrameWarp::new(Some(1), 0);
    assert_eq!(warp.input_seq(), 0);
    warp.note_mouse(0, 0);
    assert_eq!(warp.input_seq(), 0, "no motion");
    warp.note_mouse(3, -2);
    assert_eq!(warp.input_seq(), 1);
    warp.note_controller(0, (32767, 0));
    assert_eq!(warp.input_seq(), 1, "another pad's packet");
    warp.note_controller(1, (0, 0));
    assert_eq!(warp.input_seq(), 2, "the tracked pad's, even at rest");
    warp.request(true);
    warp.note_mouse(1, 0);
    assert_eq!(warp.input_seq(), 3, "a start does not go back");
}

#[test]
fn locked_tagged_still_frame_stays_armed_for_inter_frame_reprojection() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, SETTLED - FADE.as_micros() as u64 - 1);
    p.note_mouse(10, 10, SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 5,
            mouse_x: 10,
            mouse_y: 10,
            ..Tag::default()
        }]),
        SETTLED,
    );
    let still = p.warp(5, SETTLED + 1000);
    assert!(!still.active, "zero shift draws as identity");
    assert!(
        still.armed,
        "locked tagged frame keeps inter-frame redraw armed"
    );
}

#[test]
fn active_stream_dynamically_rebinds_to_slot_1_when_slot_0_is_unused() {
    let warp = FrameWarp::new(Some(0), 64);
    warp.request(true);
    assert!(warp.take_rebind_request().is_none());
    warp.note_controller(1, (20_000, 0));
    let req = warp
        .take_rebind_request()
        .expect("should queue RequestV2 for active slot 1");
    assert_eq!(req.base.controller, Some(1));
    assert!(warp.stick_deflected());
}

#[test]
fn stick_deflected_follows_the_tracked_stick_and_the_models_dead_zone() {
    let warp = FrameWarp::new(Some(0), 0);
    assert!(!warp.stick_deflected(), "nothing sent");
    warp.note_controller(0, (300, 0));
    assert!(
        warp.stick_deflected(),
        "before a model any deflection counts"
    );
    warp.on_model(Model {
        stick_deadzone: 0.25,
        ..model(false, true)
    });
    assert!(!warp.stick_deflected(), "inside the model's dead zone");
    warp.note_controller(0, (0, -9000));
    assert!(warp.stick_deflected(), "past it");
    warp.note_controller(1, (0, 0));
    assert!(warp.stick_deflected(), "another pad changes nothing");
    warp.note_controller(0, (-8000, 0));
    assert!(!warp.stick_deflected(), "back inside");
    warp.note_controller(0, (i16::MIN, i16::MIN));
    assert!(warp.stick_deflected(), "fully down left");
    warp.note_controller(0, (-8000, 0));
    warp.request(true);
    assert!(
        warp.stick_deflected(),
        "a start forgets the model and its dead zone"
    );
    let untracked = FrameWarp::new(None, 0);
    untracked.note_controller(0, (32767, 0));
    assert!(!untracked.stick_deflected(), "no tracked pad");
}

/// The stick integral as it was: every kept sample walked from the oldest.
fn walked(
    samples: &[StickSample],
    seq_offset: u32,
    tag: &Tag,
    model: &Model,
    now_us: u64,
) -> [f32; 2] {
    let earliest = now_us.saturating_sub(MAX_STICK_WINDOW.as_micros() as u64);
    let host_seq = tag.controller_seq.wrapping_add(seq_offset);
    let Some(newest) = samples.last() else {
        return [0.0; 2];
    };
    if host_seq != newest.seq && after(host_seq, newest.seq) {
        return [0.0; 2];
    }
    let start = if tag.controller_held_us == HELD_NONE || tag.controller_seq == 0 {
        earliest
    } else {
        match samples.iter().find(|s| s.seq == host_seq) {
            Some(sample) => sample.at_us + u64::from(tag.controller_held_us),
            None => earliest,
        }
    }
    .clamp(earliest, now_us);
    let mut sum = [0.0f32; 2];
    for (i, sample) in samples.iter().enumerate() {
        let end = samples
            .get(i + 1)
            .map_or(now_us, |next| next.at_us)
            .min(now_us);
        let from = sample.at_us.max(start);
        if end <= from {
            continue;
        }
        let held = (end - from) as f32 / 1_000_000.0;
        let curve = stick_curve(
            sample.stick.0,
            sample.stick.1,
            model.stick_deadzone,
            model.stick_exponent,
        );
        sum[0] += curve[0] * held;
        sum[1] += curve[1] * held;
    }
    sum
}

#[test]
fn the_stick_integral_from_the_newest_end_matches_walking_every_packet() {
    let model = Model {
        stick_deadzone: 0.1,
        stick_exponent: 2.0,
        ..model(false, true)
    };
    let mut p = Predictor::new(Some(0));
    // Every packet ever sent, which the predictor trims to its window and margin.
    let mut sent: Vec<StickSample> = Vec::new();
    let mut seed = 0x9E37_79B9u32;
    let mut next = move |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % n
    };
    let mut now = 1_000_000u64;
    let mut checked = 0;
    for packet in 1..=4000u32 {
        // Up to 8 ms apart, at times none.
        now += u64::from(next(8000));
        let stick = (
            (next(65536) as i32 - 32768) as i16,
            (next(65536) as i32 - 32768) as i16,
        );
        let stick = if next(4) == 0 { (0, 0) } else { stick };
        p.note_controller(0, stick, now);
        sent.push(StickSample {
            at_us: now,
            seq: packet,
            stick,
        });
        assert!(p.stick.len() <= sent.len() && p.stick.back().is_some_and(|s| s.seq == packet));
        if packet % 7 != 0 {
            continue;
        }
        // Tags naming packets up to 120 back (under a second, all kept), none, or one ahead.
        for back in [0u32, 1, 5, 40, 120] {
            for held in [0u32, 3_000, 20_000, 250_000, HELD_NONE] {
                let controller_seq = if back == 120 && held == 0 {
                    packet + 2
                } else {
                    packet.saturating_sub(back)
                };
                let tag = Tag {
                    frame: 1,
                    controller_seq,
                    controller_held_us: held,
                    ..Tag::default()
                };
                // Presents a little after the newest packet, or computed for just before it.
                let at = (now + u64::from(next(50_000)))
                    .saturating_sub(u64::from(next(4) == 0) * 20_000);
                let newest_end = p.stick_unreflected(&tag, &model, at).0;
                assert_eq!(
                    newest_end,
                    walked(&sent, p.seq_offset, &tag, &model, at),
                    "packet {packet}, {back} back, held {held}, at {at}"
                );
                checked += usize::from(newest_end != [0.0; 2]);
            }
        }
    }
    assert!(
        checked > 1000,
        "the integrals were mostly not zero: {checked}"
    );
    let kept = p.stick.back().unwrap().at_us - p.stick[1].at_us;
    assert!(
        kept <= STICK_HISTORY.as_micros() as u64 && p.stick.len() < 400,
        "the history is trimmed: {kept} us, {} packets",
        p.stick.len()
    );
}

#[test]
fn single_tag_omega_extrapolation_uses_configured_fps() {
    use rubylight_protocol::frame_warp_v2::{FrameWarpV2Meta, to_unit16};

    let run_with_fps = |fps: Option<f32>| {
        let mut p = Predictor::new(None);
        if let Some(fps) = fps {
            p.set_fps(fps);
        }
        p.on_model(Model {
            focal: 500.0,
            ..model(true, false)
        });
        p.warp(0, SETTLED - FADE.as_micros() as u64 - 1);
        // 500 counts sent, frame 10 reflected 100 counts.
        p.note_mouse(500, 0, SETTLED);
        p.on_tags(
            &tags(&[Tag {
                frame: 10,
                mouse_x: 100,
                ..Tag::default()
            }]),
            SETTLED,
        );
        // Host reports omega_mrad_s = [2400, 0] -> rate_px_s = -2.4 * 500 = -1200 px/s.
        // With mouse_gain[0] = -0.5 px/count, that is 2400 counts/s.
        // Over 1 frame: at 60 fps -> +40 counts (extrapolated mouse_x = 140, unreflected = 360 -> -180 px);
        // at 120 fps -> +20 counts (extrapolated mouse_x = 120, unreflected = 380 -> -190 px).
        p.on_meta(
            FrameWarpV2Meta {
                frame: 11,
                camera_confidence: to_unit16(1.0),
                omega_mrad_s: [2400, 0],
                ..FrameWarpV2Meta::default()
            },
            SETTLED,
        );
        p.warp(11, SETTLED + 1)
    };

    let at_default = run_with_fps(None);
    let at_120 = run_with_fps(Some(120.0));
    // Lens tangent of -180/500 vs -190/500: verify 120 fps extrapolates half the delta of 60 fps.
    let expected_60 = 500.0 * (-180.0_f32 / 500.0).tan();
    let expected_120 = 500.0 * (-190.0_f32 / 500.0).tan();
    assert!(
        (at_default.pixels[0] - expected_60).abs() < 0.1,
        "unknown fps falls back to 60 Hz: {:?} vs {expected_60}",
        at_default.pixels
    );
    assert!(
        (at_120.pixels[0] - expected_120).abs() < 0.1,
        "120 fps uses 1/120 s period: {:?} vs {expected_120}",
        at_120.pixels
    );
}

#[test]
fn update_weight_stays_monotonic_when_queried_with_earlier_timestamp() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.note_mouse(100, 0, 0);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            ..Tag::default()
        }]),
        0,
    );
    // Start fade at t = 10_000 us, then advance halfway (to 85_000 us).
    p.warp(1, 10_000);
    let at_half = p.warp(1, 10_000 + FADE.as_micros() as u64 / 2);
    assert!((at_half.pixels[0] + 25.0).abs() < 0.5, "{at_half:?}");
    // An out-of-order earlier timestamp must not rewind `weight_at_us` and inflate the next step.
    let earlier = p.peek(1, 20_000);
    assert_eq!(earlier.pixels, at_half.pixels);
    let slightly_later = p.warp(1, 10_000 + FADE.as_micros() as u64 / 2 + 1_000);
    assert!(
        (slightly_later.pixels[0] - at_half.pixels[0]).abs() < 1.0,
        "must advance by ~1 ms, not rewind to 20 ms: {slightly_later:?} vs {at_half:?}"
    );
}

#[test]
fn extrapolated_tags_advance_stick_held_time_and_do_not_overshoot_stopped_mouse() {
    // 1) Stick extrapolation advances controller_held_us by ahead * frame_period_us so a dropped
    //    or late tag does not overshoot by a full frame of stick turn.
    let mut p = Predictor::new(Some(0));
    p.set_fps(60.0);
    p.on_model(model(false, true));
    p.warp(0, SETTLED - 200_000);
    p.note_controller(0, (32767, 0), SETTLED);
    // Tag for frame 10 reflects packet 1 held 10 ms; frame 11 tag is missing.
    p.on_tags(
        &tags(&[Tag {
            frame: 10,
            controller_seq: 1,
            controller_held_us: 10_000,
            ..Tag::default()
        }]),
        SETTLED + 20_000,
    );
    // Drawn at SETTLED + 50 ms: frame 10 had 40 ms unreflected, frame 11 (1 frame later = 16.667 ms)
    // has ~23.333 ms unreflected (-23.33 px), NOT 40 ms (-40 px).
    let warp = p.warp(11, SETTLED + 50_000);
    assert!(
        (warp.pixels[0] - (-23.333)).abs() < 0.2,
        "extrapolated stick must advance held_us by 1 frame: {warp:?}"
    );

    // 2) Mouse flick-and-stop: extrapolated tag must not overshoot client's sent mouse sum and
    //    produce a backwards warp snap.
    let mut pm = Predictor::new(None);
    pm.on_model(model(true, false));
    pm.warp(0, SETTLED - 200_000);
    pm.note_mouse(220, 0, SETTLED);
    pm.on_tags(
        &tags(&[
            Tag {
                frame: 10,
                mouse_x: 100,
                ..Tag::default()
            },
            Tag {
                frame: 11,
                mouse_x: 200,
                ..Tag::default()
            },
        ]),
        SETTLED,
    );
    // Unclamped extrapolation would predict mouse_x = 300 -> unreflected = -80 -> +40 px backwards!
    let flick_stop = pm.warp(12, SETTLED + 1);
    assert_eq!(
        flick_stop.pixels,
        [0.0, 0.0],
        "stopped flick must not snap backwards: {flick_stop:?}"
    );
    assert!(!flick_stop.active);
}

#[test]
fn late_out_of_order_tags_do_not_clobber_active_ring_slots() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, SETTLED - 200_000);
    p.note_mouse(500, 0, SETTLED);
    // Current frame 100 lands in slot 100 % 64 = 36.
    p.on_tags(
        &tags(&[Tag {
            frame: 100,
            mouse_x: 400,
            ..Tag::default()
        }]),
        SETTLED,
    );
    // Very late UDP packet for frame 36 (same slot 36 % 64 = 36) arrives out of order.
    p.on_tags(
        &tags(&[Tag {
            frame: 36,
            mouse_x: 10,
            ..Tag::default()
        }]),
        SETTLED + 1,
    );
    // Frame 100's tag must still be intact (unreflected = 100 -> -50 px).
    let warp = p.warp(100, SETTLED + 2);
    assert_eq!(warp.pixels, [-50.0, 0.0]);
    assert_eq!(p.status(SETTLED + 2).extrapolated, 0);
}

#[test]
fn sub_threshold_inactive_shift_zeroes_pixels_and_uv() {
    let mut p = Predictor::new(None);
    p.on_model(Model {
        mouse_gain: [-0.005, 0.0],
        ..model(true, false)
    });
    p.warp(0, SETTLED - 200_000);
    p.note_mouse(1, 0, SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            mouse_x: 0,
            ..Tag::default()
        }]),
        SETTLED,
    );
    // 1 * -0.005 = -0.005 px (< 0.01 active floor): must report zero pixels and uv so presenters
    // do not wake every refresh thinking a non-zero shift is on screen.
    let warp = p.warp(1, SETTLED + 1);
    assert!(!warp.active && warp.armed);
    assert_eq!(warp.pixels, [0.0, 0.0]);
    assert_eq!(warp.uv, [0.0, 0.0]);
}

/// A missing picture's place: the held one is drawn where the host's moves lead, joined with the
/// input the missing one does not show yet, through the homography every shader draws.
#[test]
fn a_picture_that_stands_in_for_a_later_one_joins_the_moves_with_the_input() {
    use rubylight_protocol::motion_cover::Step;
    let step = Move([1.004, 0.001, 0.012, -0.001, 1.003, -0.002, 0.02, 0.01]);
    let period = Duration::from_micros(16_667);
    let delay = Duration::from_millis(12);
    for warps in [false, true] {
        let warp = FrameWarp::asking(None, 0, warps, true);
        assert_eq!((warp.warps(), warp.covers()), (warps, true));
        warp.set_fps(60.0);
        warp.set_picture(1000, 500);
        let epoch = Instant::now();
        let at = |frame: u32| epoch + period * frame;
        if warps {
            warp.request(true);
            warp.on_model(model(true, false));
        }
        for frame in 1..=34u32 {
            let moves = Moves {
                frame,
                skip: 0,
                steps: vec![Step::Moved(step); 6],
            };
            warp.on_moves_at(&moves, at(frame));
            if warps {
                warp.on_tags(&tags(&[Tag {
                    frame,
                    mouse_x: 0,
                    ..Tag::default()
                }]));
            }
            if frame <= 30 {
                let drawn = warp.warp_at(frame, at(frame) + delay);
                assert!(!drawn.active, "frame {frame}");
                assert!(drawn.armed, "a renderer keeps looking");
            }
        }
        // 40 counts the pictures do not show yet, half a pixel each against the hand.
        warp.note_mouse(40, 0);
        let late = at(33) + delay + period * 9 / 10;
        assert!(warp.peek_at(30, late).active);
        assert_eq!(
            warp.status().cover.unwrap().pictures,
            0,
            "a peek counts nothing"
        );
        let drawn = warp.warp_at(30, late);
        assert!(drawn.active);
        assert_eq!(warp.status().cover.unwrap().pictures, 3);
        let input = if warps { -0.02 } else { 0.0 };
        for p in [[0.5f32, 0.5], [0.1, 0.9], [0.95, 0.2]] {
            // Undo the input's shift, then follow the three moves back.
            let mut from = [p[0] - 0.5 - input, p[1] - 0.5];
            for _ in 0..3 {
                from = step.apply(from);
            }
            let found = source_homography(p, drawn.uv, drawn.lens, [drawn.v2[2], drawn.v2[3]]);
            for (found, wanted) in found.iter().zip(from) {
                assert!(
                    (found - 0.5 - wanted).abs() < 1e-3,
                    "{p:?}: {found} for {wanted}, with Frame Warp: {warps}"
                );
            }
        }
        // What it is drawn again by is where it moves most: a corner, farther than its centre.
        assert!(drawn.pixels[0].hypot(drawn.pixels[1]) > (drawn.uv[0] * 1000.0).abs());
    }
}

#[test]
fn a_picture_that_only_grows_is_not_taken_for_one_that_stands_still() {
    let grown = Move([0.99, 0.0, 0.0, 0.0, 0.99, 0.0, 0.0, 0.0]);
    let placed = Placed {
        target: 8,
        by: grown,
    };
    let warp = Warp::default().on(&placed, DEFAULT_ROW, (1000, 500));
    assert!(warp.active && warp.uv != [0.0, 0.0], "{warp:?}");
    let [x, y] = warp.pixels.map(f32::abs);
    assert!(
        (x - 5.0).abs() < 1e-3 && (y - 2.5).abs() < 1e-3,
        "a corner's"
    );
    let still = Placed {
        by: Move::STILL,
        ..placed
    };
    let warp = Warp::default().on(&still, DEFAULT_ROW, (1000, 500));
    assert!(!warp.active);
}

#[test]
fn a_host_keeps_only_what_it_offers() {
    let both = FrameWarp::asking(None, 0, true, true);
    assert!(both.keep_offered(&[0x5559]));
    assert_eq!((both.warps(), both.covers()), (false, true));
    assert_eq!(both.status().cover, Some(Default::default()));
    let both = FrameWarp::asking(None, 0, true, true);
    assert!(both.keep_offered(&[0x5543, 0x5549]));
    assert_eq!((both.warps(), both.covers()), (true, false));
    assert!(both.status().warps && both.status().cover.is_none());
    assert!(!FrameWarp::asking(None, 0, false, true).keep_offered(&[0x5543]));
    let plain = FrameWarp::new(None, 0);
    assert!(plain.warps() && !plain.covers() && !plain.cover_watches());
}

fn gyro_locked_meta(frame: u32) -> FrameWarpV2Meta {
    FrameWarpV2Meta {
        flags: crate::frame_warp_v2::meta_flags::GYRO_LOCKED,
        frame,
        camera_confidence: u16::MAX,
        ..FrameWarpV2Meta::default()
    }
}

#[test]
fn cover_on_with_warp_off_never_leads() {
    let warp = FrameWarp::asking(None, 0, false, true);
    warp.on_model(model(true, false));
    let at = Instant::now() + Duration::from_secs(10);
    let drawn = warp.warp_at(1, at);
    assert!(warp.covers() && !warp.warps());
    assert!(drawn.armed, "motion cover keeps present redraws armed");
    assert!(
        !warp.leads_at(at),
        "smooth over lost frames alone never leads"
    );
}

#[test]
fn warp_learning_does_not_lead() {
    let warp = FrameWarp::asking(None, 0, true, false);
    let at = Instant::now();
    assert!(!warp.leads_at(at), "no model yet");
    warp.on_model(model(false, false));
    assert!(
        !warp.leads_at(at),
        "a model that has not locked does not lead"
    );
}

#[test]
fn stick_or_mouse_lock_leads() {
    for locked in [model(true, false), model(false, true)] {
        let warp = FrameWarp::asking(None, 0, true, false);
        warp.on_model(locked);
        assert!(warp.leads_at(Instant::now()));
    }
}

#[test]
fn gyro_only_lock_leads_once_a_model_is_there() {
    let warp = FrameWarp::asking(Some(0), 0, true, false);
    warp.request(true);
    let meta = gyro_locked_meta(1);
    warp.on_meta(meta);
    let at = Instant::now();
    assert!(
        !warp.leads_at(at),
        "gyro lock without a model shifts nothing"
    );
    warp.on_model(model(false, false));
    assert!(
        warp.leads_at(at),
        "the predictor shifts with the gyro alone"
    );
}

#[test]
fn lock_lost_in_mid_stream_fades_without_a_jump_or_early_rule_change() {
    check_lock_loss(false);
    check_lock_loss(true);
}

fn check_lock_loss(cover: bool) {
    let warp = FrameWarp::asking(None, 0, true, cover);
    let learning = Instant::now();
    assert_eq!(warp.warp_at(4, learning).armed, cover);
    assert!(!warp.leads_at(learning));
    warp.on_model(model(true, false));
    warp.note_mouse(100, 40);
    warp.on_tags(&tags(&[Tag {
        frame: 5,
        mouse_x: 60,
        mouse_y: 40,
        ..Tag::default()
    }]));
    let t0 = Instant::now() + Duration::from_secs(10);
    // Fade in fully before the stream loses the lock.
    warp.warp_at(5, t0);
    let full_at = t0 + FADE + Duration::from_millis(1);
    let full = warp.warp_at(5, full_at);
    assert!(full.active);
    assert_eq!(full.pixels, [-20.0, 0.0]);
    assert!(warp.leads_at(full_at));

    warp.on_model(Model {
        generation: 2,
        ..model(false, false)
    });
    // A picture drawn a quarter fades by a quarter: no jump in either the shift or the rule.
    let quarter_at = full_at + FADE / 4;
    let quarter = warp.warp_at(5, quarter_at);
    assert_eq!(quarter.pixels, [-15.0, 0.0]);
    assert!(quarter.active);
    assert!(
        warp.leads_at(quarter_at),
        "the fading shift still moves the camera"
    );
    let half_at = full_at + FADE / 2;
    let half = warp.warp_at(5, half_at);
    assert_eq!(half.pixels, [-10.0, 0.0]);
    assert!(half.active);
    assert!(warp.leads_at(half_at));
    assert!(
        warp.leads_at(half_at + FADE / 4),
        "still fading, not yet zero"
    );

    let end_at = half_at + FADE / 2 + Duration::from_millis(1);
    let end = warp.warp_at(5, end_at);
    assert_eq!(end.armed, cover);
    assert!(!end.active);
    assert_eq!(end.pixels, [0.0, 0.0]);
    assert!(
        !warp.leads_at(end_at),
        "the rule changes only with the shift at zero"
    );
}

#[test]
fn a_lock_lost_between_two_pictures_of_a_pair_keeps_the_rule_and_does_not_jump() {
    let warp = FrameWarp::asking(None, 0, true, false);
    warp.on_model(model(true, false));
    warp.note_mouse(100, 40);
    warp.on_tags(&tags(&[Tag {
        frame: 5,
        mouse_x: 60,
        mouse_y: 40,
        ..Tag::default()
    }]));
    let t0 = Instant::now() + Duration::from_secs(10);
    warp.warp_at(5, t0);
    let first_at = t0 + FADE + Duration::from_millis(1);
    let first = warp.warp_at(5, first_at);
    assert!(first.active);
    assert_eq!(first.pixels, [-20.0, 0.0]);
    assert!(warp.leads_at(first_at));

    // The lock goes between the two pictures of a frame-generation pair.
    warp.on_model(Model {
        generation: 2,
        ..model(false, false)
    });
    let second_at = first_at + Duration::from_micros(16_667);
    let second = warp.warp_at(6, second_at);
    assert!(
        warp.leads_at(second_at),
        "the same rule stays for the pair while the turn fades"
    );
    assert!(second.active);
    let faded = -20.0 * (1.0 - 16_667.0 / FADE.as_micros() as f32);
    assert!(
        (second.pixels[0] - faded).abs() < 1e-3,
        "the shift continues to fade without a jump: {}",
        second.pixels[0]
    );
    // Once the fade ends both the shift and the rule are at rest together.
    let end_at = second_at + FADE;
    assert!(!warp.leads_at(end_at));
    let end = warp.warp_at(6, end_at);
    assert!(!end.active);
    assert_eq!(end.pixels, [0.0, 0.0]);
}

#[test]
fn a_tag_outage_during_a_turn_fades_both_ways_on_refreshes() {
    // 60 fps game, 120 Hz display, four pictures of delay. Track the same feature
    // both with and without the shift, including redraws of the held picture.
    let mut p = Predictor::new(None);
    p.set_fps(60.0);
    p.on_model(model(true, false));
    p.warp(0, SETTLED - 200_000);
    p.note_mouse(64, 0, SETTLED);
    let mut shifts = Vec::new();
    let mut off = Vec::new();
    for tick in 0..44 {
        let now = SETTLED + u64::from(tick) * 1_000_000 / 120;
        let frame = tick / 2;
        if tick > 0 {
            p.note_mouse(8, 0, now);
        }
        let reflected = frame as i32 * 16;
        if tick % 2 == 0 && !(3..=13).contains(&frame) {
            p.on_tags(
                &tags(&[Tag {
                    frame,
                    mouse_x: reflected,
                    ..Tag::default()
                }]),
                now,
            );
        }
        let preview = p.peek(frame, now);
        let draw = p.warp(frame, now);
        assert_eq!(preview, draw);
        off.push(-0.5 * reflected as f32);
        shifts.push(draw.pixels[0]);
    }
    let on: Vec<_> = off.iter().zip(&shifts).map(|(x, s)| x + s).collect();
    let worst = |xs: &[f32]| {
        xs.windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0., f32::max)
    };
    eprintln!(
        "off {} on {} shift {} {shifts:?}",
        worst(&off),
        worst(&on),
        worst(&shifts)
    );
    assert_eq!(worst(&off), 8.);
    assert_eq!(worst(&on[..14]), 4.);
    assert!(worst(&on) <= 12.01);
    assert!(worst(&shifts) <= 9.);
    assert!(shifts[13..28].windows(2).all(|s| s[1] >= s[0]));
    assert_eq!(shifts[27], 0.);
    assert_eq!(shifts[42], -32.);
}

#[test]
fn a_stopped_turn_does_not_reappear_during_tag_loss() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, SETTLED - 200_000);
    p.note_mouse(80, 0, SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            ..Tag::default()
        }]),
        SETTLED,
    );
    assert_eq!(p.warp(5, SETTLED).pixels[0], -40.);
    // The host catches up during a brief outage. A speculative peek for a
    // different picture cannot consume the held turn or start recovery.
    let at = SETTLED + 8_333;
    assert!(!p.peek(100, at).active);
    let loss = p.warp(6, at).pixels[0];
    assert!((-36.0..-34.0).contains(&loss));
    p.on_tags(
        &tags(&[Tag {
            frame: 6,
            mouse_x: 80,
            ..Tag::default()
        }]),
        at,
    );
    let mut last = loss;
    for tick in 1..=10 {
        let next = p.warp(6, at + tick * 8_333).pixels[0];
        assert!((last..=0.).contains(&next) && next - last < 6.);
        last = next;
    }
    assert_eq!(last, 0.);
}

#[test]
fn a_new_gain_blends_without_delaying_a_reversal() {
    let mut p = Predictor::new(None);
    p.on_model(model(true, false));
    p.warp(0, SETTLED - 200_000);
    p.note_mouse(80, 0, SETTLED);
    p.on_tags(
        &tags(&[Tag {
            frame: 1,
            ..Tag::default()
        }]),
        SETTLED,
    );
    assert_eq!(p.warp(1, SETTLED).pixels[0], -40.);
    p.on_model(Model {
        generation: 2,
        mouse_gain: [-1., -0.5],
        ..model(true, false)
    });
    let next = p.warp(1, SETTLED + 8_333).pixels[0];
    assert!((-46.0..-44.0).contains(&next), "{next}");
    p.note_mouse(-160, 0, SETTLED + 16_667);
    let reversed = p.warp(1, SETTLED + 16_667).pixels[0];
    assert!((49.0..51.0).contains(&reversed), "{reversed}");
    assert_eq!(p.warp(1, SETTLED + 70_000).pixels[0], 80.);
}
