//! Unit tests for Frame Warp 2 on the client: the envelope, the fill references, the gyro's
//! part of the shift and how the predictor folds them in.

use super::*;
use crate::frame_warp::{FADE, Predictor, Tag, Tags};
use rubylight_protocol::frame_warp::{FrameWarpRequest, Model};
use rubylight_protocol::frame_warp_v2::{
    DEFAULT_EDGE_FADE, RADIANS_PER_DEGREE, reading_tag, to_unit16,
};

const MS: u64 = 1000;

fn request(gyro: bool) -> RequestV2 {
    RequestV2 {
        gyro,
        axes: GyroAxes {
            yaw: YawSource::Auto,
            ..GyroAxes::default()
        },
        ..RequestV2::new(FrameWarpRequest {
            enabled: true,
            controller: Some(0),
            mask_max_width: 256,
            lens: true,
        })
    }
}

fn meta(frame: u32, confidence: f32) -> FrameWarpV2Meta {
    FrameWarpV2Meta {
        flags: 0,
        frame,
        camera_confidence: to_unit16(confidence),
        ..FrameWarpV2Meta::default()
    }
}

#[test]
fn the_envelope_falls_within_100_ms_and_rises_along_an_s_curve() {
    let mut e = Envelope::default();
    assert_eq!(e.update(1.0, 0), 1.0);
    e.update(0.0, 0);
    let at_40 = e.update(0.0, 40 * MS);
    assert!((at_40 - (-1.0f32).exp()).abs() < 1e-3, "{at_40}");
    let at_100 = e.update(0.0, 100 * MS);
    assert!(
        at_100 < 0.1,
        "a pause menu stops the warp within 100 ms: {at_100}"
    );
    let mut low = Envelope::default();
    low.update(0.0, 0);
    low.update(0.0, 10_000 * MS);
    assert_eq!(low.value(), 0.0);
    // The rise starts when the target goes up and follows smoothstep over 180 ms.
    let start = 10_000 * MS;
    assert_eq!(low.update(1.0, start), 0.0);
    let mid = low.update(1.0, start + 90 * MS);
    assert!((mid - 0.5).abs() < 1e-3, "{mid}");
    let mut last = mid;
    for t in (100..=180).step_by(10) {
        let v = low.update(1.0, start + t * MS);
        assert!(v >= last, "monotonic: {v} after {last}");
        last = v;
    }
    assert_eq!(last, 1.0);
    // A drop during the rise falls from where the rise had got to.
    let mut e = Envelope::default();
    e.update(0.0, 0);
    e.update(0.0, 1_000 * MS);
    e.update(1.0, 1_000 * MS);
    let part = e.update(1.0, 1_090 * MS);
    let fell = e.update(0.2, 1_130 * MS);
    assert!(fell < part && fell > 0.2, "{fell} {part}");
    // A target that is not a number counts as none.
    let mut e = Envelope::default();
    e.update(f32::NAN, 0);
    assert_eq!(e.update(f32::NAN, 10_000 * MS), 0.0);
}

#[test]
fn the_edge_fill_squeezes_instead_of_mirroring() {
    assert_eq!(edge_v2([0.3, 0.7], 0.35), ([0.3, 0.7], 1.0));
    let (at, fade) = edge_v2([-0.04, 0.5], 0.35);
    assert!((at[0] - 0.01).abs() < 1e-6, "{at:?}");
    // Halfway along the ramp the smoothstep is a half.
    assert!((fade - (1.0 - 0.35 * 0.5)).abs() < 1e-6, "{fade}");
    let (at, fade) = edge_v2([1.2, 1.5], 0.35);
    assert!(
        (at[0] - 0.95).abs() < 1e-6 && (at[1] - 0.875).abs() < 1e-6,
        "{at:?}"
    );
    assert!((fade - 0.65).abs() < 1e-6, "{fade}");
    // Far past the edge the sample stays inside.
    assert_eq!(edge_v2([-10.0, 11.0], 0.0), ([1.0, 0.0], 1.0));
}

#[test]
fn the_hud_probe_finds_the_background_behind_the_shift() {
    // A 10 by 10 mask with column 5 set.
    let hud = |p: [f32; 2]| (p[0] * 10.0).floor() as i32 == 5;
    // The source landed on the HUD; the shift moved content right, so the probe steps left.
    let source = [0.55, 0.5];
    let shift = [0.03, 0.0];
    let found = hud_probe(source, shift, [10.0, 10.0], 2, 0.35, hud).unwrap();
    assert!((found.0[0] - 0.45).abs() < 1e-6, "{found:?}");
    assert_eq!(found.1, 1.0);
    assert_eq!(
        hud_probe(source, shift, [10.0, 10.0], 0, 0.35, hud),
        None,
        "no guard"
    );
    assert_eq!(
        hud_probe(source, [0.0; 2], [10.0, 10.0], 2, 0.35, hud),
        None,
        "no shift"
    );
    // A shift whose square underflows has no direction: normalising it would give NaN, so the
    // point keeps its own pixel, whatever the lens terms did to `source`.
    for tiny in [
        [1e-30, 0.0],
        [0.0, -1e-30],
        [f32::MIN_POSITIVE, f32::MIN_POSITIVE],
    ] {
        assert_eq!(
            hud_probe(source, tiny, [10.0, 10.0], 2, 0.35, hud),
            None,
            "shift {tiny:?}"
        );
    }
    // A HUD wider than the guard keeps the point's own pixel.
    let wide = |p: [f32; 2]| p[0] > 0.2;
    assert_eq!(
        hud_probe([0.9, 0.5], shift, [10.0, 10.0], 2, 0.35, wide),
        None
    );
    // The guard never reaches past MAX_HUD_GUARD cells: the scene nine cells back stays out.
    assert_eq!(
        hud_probe([1.05, 0.5], shift, [10.0, 10.0], 100, 0.0, wide),
        None,
        "nothing within {MAX_HUD_GUARD} cells"
    );
    let near = hud_probe([0.95, 0.5], shift, [10.0, 10.0], 100, 0.0, wide);
    assert!(
        near.is_some_and(|(at, _)| at[0] < 0.2),
        "eight cells back: {near:?}"
    );
}

#[test]
fn only_gyro_readings_of_the_gyro_pad_count() {
    let mut v2 = V2::new(request(true));
    assert!(
        !v2.note_motion(0, 1, [1.0; 3], 0),
        "an accelerometer reading"
    );
    assert!(!v2.note_motion(1, GYRO, [1.0; 3], 0), "another pad");
    assert!(v2.note_motion(0, GYRO, [1.0; 3], 0));
    let mut off = V2::new(request(false));
    assert!(!off.note_motion(0, GYRO, [1.0; 3], 0), "no gyro asked for");
}

/// A gyro turning at `deg_s` about its y axis, one packet every 4 ms from 0 to `until`.
fn turning(v2: &mut V2, deg_s: f32, until: u64) {
    for at in (0..=until).step_by(4 * MS as usize) {
        v2.note_motion(0, GYRO, [0.0, deg_s, 0.0], at);
    }
}

#[test]
fn the_gyro_turn_the_frame_lacks_shifts_it() {
    let mut v2 = V2::new(request(true));
    turning(&mut v2, 90.0, 1_000 * MS);
    let gain = [800.0, 400.0];
    // The frame reflects gyro packet 200 (sent at 796 ms), held 4 ms: 200 ms of turn remain.
    let locked = FrameWarpV2Meta {
        flags: meta_flags::GYRO_LOCKED,
        frame: 7,
        gyro_seq: 200,
        gyro_held_us: 4_000,
        gyro_gain: gain,
        ..meta(7, 1.0)
    };
    v2.on_meta(FrameWarpV2Meta { flags: 0, ..locked }, 1_000 * MS);
    assert_eq!(v2.gyro_shift(7, 1_000 * MS), [0.0; 2], "not locked");
    v2.on_meta(FrameWarpV2Meta { frame: 8, ..locked }, 1_000 * MS);
    assert_eq!(
        v2.gyro_shift_fading(7, 1_000 * MS, 16_667, false).1,
        [0.0; 2],
        "a lock on the next picture does not unlock prediction on this one"
    );
    let shift = v2.gyro_shift(8, 1_000 * MS);
    let expected = gain[0] * 90.0 * RADIANS_PER_DEGREE * 0.2;
    let (_, rate) = v2.gyro_shift_fading(8, 1_000 * MS, 16_667, false);
    assert!((rate[0] * 0.2 - expected).abs() < expected * 0.01);
    assert_eq!(
        v2.gyro_shift_fading(8, 1_040 * MS, 16_667, false).1,
        [0.0; 2],
        "stale reading"
    );
    assert_eq!(
        v2.gyro_shift_fading(9, 1_000 * MS, 16_667, false).1,
        [0.0; 2],
        "substitute meta"
    );
    assert!(
        (shift[0] - expected).abs() < expected * 0.01,
        "{shift:?} vs {expected}"
    );
    assert!(shift[1].abs() < 1e-3);
    // The host found the yaw on z: a y turn moves nothing then.
    v2.on_meta(
        FrameWarpV2Meta {
            frame: 9,
            flags: locked.flags | meta_flags::GYRO_YAW_Z,
            ..locked
        },
        1_000 * MS,
    );
    assert!(v2.gyro_shift(9, 1_000 * MS)[0].abs() < 1e-3);
    // A host count ahead of what was sent shifts nothing until the next rebase.
    v2.on_meta(
        FrameWarpV2Meta {
            frame: 10,
            gyro_seq: 1_000,
            ..locked
        },
        1_000 * MS,
    );
    assert_eq!(v2.gyro_shift(10, 1_000 * MS), [0.0; 2]);
}

#[test]
fn packets_in_flight_while_the_pad_rests_keep_the_counts_together() {
    let mut v2 = V2::new(request(true));
    // A resting pad still sends a packet every 4 ms (its noise).
    for at in (0..=1_000 * MS).step_by(4 * MS as usize) {
        v2.note_motion(0, GYRO, [0.0; 3], at);
    }
    let sent = v2.status().gyro_packets;
    let gain = [800.0, 400.0];
    // The frames reflect packets 100 ms old: 25 are in flight, none lost.
    let locked = FrameWarpV2Meta {
        flags: meta_flags::GYRO_LOCKED,
        gyro_seq: sent - 25,
        gyro_held_us: 0,
        gyro_gain: gain,
        ..meta(1, 1.0)
    };
    v2.on_meta(locked, 1_000 * MS);
    // Then the player turns at 90 degrees a second.
    for at in (1_004 * MS..=1_100 * MS).step_by(4 * MS as usize) {
        v2.note_motion(0, GYRO, [0.0, 90.0, 0.0], at);
    }
    // The frame drawn now reflects the last resting packet: the whole turn is missing from it.
    v2.on_meta(
        FrameWarpV2Meta {
            frame: 2,
            gyro_seq: sent,
            ..locked
        },
        1_100 * MS,
    );
    let shift = v2.gyro_shift(2, 1_100 * MS);
    let expected = gain[0] * 90.0 * RADIANS_PER_DEGREE * 0.096;
    assert!(
        (shift[0] - expected).abs() < expected * 0.01,
        "{shift:?} vs {expected}"
    );
    // Once nothing has gone out for a while, the next meta sets the counts equal.
    v2.on_meta(
        FrameWarpV2Meta {
            frame: 3,
            gyro_seq: sent + 20,
            ..locked
        },
        1_800 * MS,
    );
    assert_eq!(v2.seq_offset, 5, "five packets lost on the way");
}

/// A resting pad's reading `i`: noise, never twice the same.
fn noise(i: u32) -> [f32; 3] {
    [1e-4 * i as f32, -2e-4 - 1e-5 * i as f32, 3e-5]
}

#[test]
fn the_tagged_packet_sets_the_counts_through_losses_and_packets_in_flight() {
    let mut v2 = V2::new(request(true));
    // A packet every 4 ms. The host never counted the first three (sent before its request
    // arrived), lost five more at 1.5 s, and its frames reflect packets 60 ms old.
    let mut sent = Vec::new();
    let gain = [800.0, 400.0];
    let mut frame = 0;
    for at in (0..=2_000 * MS).step_by(4 * MS as usize) {
        let i = sent.len() as u32;
        v2.note_motion(0, GYRO, noise(i), at);
        sent.push(noise(i));
        if at % (16 * MS) == 0 && at >= 96 * MS {
            // The packet the frame reflects: client number `reflected`, the host's count of it.
            let reflected = ((at - 60 * MS) / (4 * MS)) as u32 + 1;
            let lost = if at >= 1_560 * MS { 5 } else { 0 };
            frame += 1;
            v2.on_meta(
                FrameWarpV2Meta {
                    flags: meta_flags::GYRO_LOCKED | meta_flags::GYRO_TAGGED,
                    gyro_seq: reflected - 3 - lost,
                    gyro_held_us: 0,
                    gyro_tag: reading_tag(sent[reflected as usize - 1]),
                    gyro_gain: gain,
                    ..meta(frame, 1.0)
                },
                at,
            );
            assert_eq!(v2.seq_offset, 3 + lost, "at {at}");
        }
    }
    // Then a turn: the frame drawn reflects the last resting packet, the whole turn is missing.
    let last = sent.len() as u32;
    for at in (2_004 * MS..=2_100 * MS).step_by(4 * MS as usize) {
        v2.note_motion(0, GYRO, [0.0, 90.0, 0.0], at);
    }
    frame += 1;
    v2.on_meta(
        FrameWarpV2Meta {
            flags: meta_flags::GYRO_LOCKED | meta_flags::GYRO_TAGGED,
            gyro_seq: last - 8,
            gyro_held_us: 0,
            gyro_tag: reading_tag(sent[last as usize - 1]),
            gyro_gain: gain,
            ..meta(frame, 1.0)
        },
        2_100 * MS,
    );
    let shift = v2.gyro_shift(frame, 2_100 * MS);
    let expected = gain[0] * 90.0 * RADIANS_PER_DEGREE * 0.096;
    assert!(
        (shift[0] - expected).abs() < expected * 0.01,
        "{shift:?} vs {expected}"
    );
}

#[test]
fn a_repeated_reading_leaves_the_counts_as_they_are() {
    let mut v2 = V2::new(request(true));
    for at in (0..=200 * MS).step_by(4 * MS as usize) {
        v2.note_motion(0, GYRO, [0.0; 3], at);
    }
    v2.on_meta(
        FrameWarpV2Meta {
            flags: meta_flags::GYRO_TAGGED,
            gyro_seq: 40,
            gyro_tag: reading_tag([0.0; 3]),
            ..meta(1, 1.0)
        },
        200 * MS,
    );
    assert_eq!(
        v2.seq_offset, 0,
        "the reading where the counts put it matches: they stay"
    );
    // A tag that matches nothing changes nothing either.
    v2.on_meta(
        FrameWarpV2Meta {
            flags: meta_flags::GYRO_TAGGED,
            gyro_seq: 30,
            gyro_tag: reading_tag([1.0; 3]),
            ..meta(2, 1.0)
        },
        200 * MS,
    );
    assert_eq!(v2.seq_offset, 0);
}

#[test]
fn the_row_carries_the_fill_hints() {
    let mut v2 = V2::new(request(false));
    assert_eq!(v2.row(3), DEFAULT_ROW, "the defaults before a meta");
    assert!((DEFAULT_ROW[0] - f32::from(DEFAULT_EDGE_FADE) / 255.0).abs() < 1e-6);
    assert_eq!(DEFAULT_ROW[1], 2.0);
    v2.on_meta(
        FrameWarpV2Meta {
            flags: meta_flags::HUD_SOFT_EDGE,
            edge_fade_strength: 51,
            hud_guard: 4,
            ..meta(3, 1.0)
        },
        0,
    );
    let row = v2.row(3);
    assert!((row[0] - 0.2).abs() < 1e-6, "{row:?}");
    // HUD_SOFT_EDGE bumps a non-zero HUD probe reach by +1 cell (capped at MAX_HUD_GUARD).
    assert_eq!(row[1], 5.0);
    assert_eq!(row[2], 0.0);
    assert_eq!(row[3], 0.0);
    let cross_row = v2.row_with_cross(3, [0.05, -0.04]);
    assert_eq!(&cross_row[2..4], &[0.05, -0.04]);
    // A host that fills nothing and probes nothing (HUD_SOFT_EDGE does not turn on a 0 guard).
    v2.on_meta(
        FrameWarpV2Meta {
            edge_fade_strength: 0,
            hud_guard: 0,
            ..meta(4, 1.0)
        },
        0,
    );
    assert_eq!(&v2.row(4)[..2], &[0.0, 0.0]);
}

fn mouse_model() -> Model {
    Model {
        generation: 1,
        mouse_locked: true,
        picture_width: 1000,
        picture_height: 500,
        mouse_gain: [-0.5, -0.25],
        max_offset: [200.0, 100.0],
        lag_us: 30_000,
        confidence: 0.9,
        ..Model::default()
    }
}

const SETTLED: u64 = 10_000_000;

#[test]
fn a_falling_confidence_stops_the_shift_within_100_ms() {
    let mut p = Predictor::new(None);
    p.set_request(request(false));
    p.on_model(mouse_model());
    p.warp(0, SETTLED - FADE.as_micros() as u64 - 1);
    p.note_mouse(100, 0, SETTLED);
    let tag = Tag {
        frame: 5,
        mouse_x: 60,
        ..Tag::default()
    };
    p.on_tags(
        &Tags {
            model_generation: 1,
            tags: vec![tag],
        },
        SETTLED,
    );
    p.on_meta(meta(5, 1.0), SETTLED);
    let full = p.warp(5, SETTLED + MS);
    assert_eq!(full.pixels, [-20.0, 0.0]);
    assert!(full.v2[0] > 0.0, "the fill: {:?}", full.v2);
    // A pause menu: the host's confidence drops to 0.
    p.on_meta(meta(6, 0.0), SETTLED + 2 * MS);
    p.warp(5, SETTLED + 2 * MS);
    let after = p.warp(5, SETTLED + 102 * MS);
    let length = after.pixels[0].hypot(after.pixels[1]);
    assert!(
        length < 2.0,
        "under 10% of the shift after 100 ms: {length}"
    );
    // And it comes back smoothly once the camera does.
    p.on_meta(meta(7, 1.0), SETTLED + 500 * MS);
    p.warp(5, SETTLED + 500 * MS);
    let back = p.warp(5, SETTLED + 700 * MS);
    assert_eq!(back.pixels, [-20.0, 0.0]);
    assert_eq!(p.status(SETTLED + 700 * MS).v2.confidence, 1.0);
}

#[test]
fn the_gyro_alone_locks_a_stream() {
    let mut p = Predictor::new(Some(0));
    p.set_request(request(true));
    p.on_model(Model {
        mouse_locked: false,
        ..mouse_model()
    });
    for at in (0..=SETTLED).step_by(4 * MS as usize) {
        p.note_motion(0, GYRO, [0.0, 45.0, 0.0], at);
    }
    let packets = (SETTLED / (4 * MS)) as u32 + 1;
    p.on_tags(
        &Tags {
            model_generation: 1,
            tags: vec![Tag {
                frame: 2,
                ..Tag::default()
            }],
        },
        SETTLED,
    );
    let locked = FrameWarpV2Meta {
        flags: meta_flags::GYRO_LOCKED,
        gyro_seq: packets - 10,
        gyro_held_us: 0,
        gyro_gain: [-300.0, 0.0],
        ..meta(2, 1.0)
    };
    p.on_meta(locked, SETTLED);
    p.warp(2, SETTLED);
    let warp = p.warp(2, SETTLED + FADE.as_micros() as u64);
    assert!(warp.active, "{warp:?}");
    assert!(warp.pixels[0] < -5.0, "{warp:?}");
}

#[test]
fn before_any_meta_the_shift_is_whole_with_the_default_row() {
    let mut p = Predictor::new(None);
    p.on_model(mouse_model());
    p.warp(0, SETTLED - FADE.as_micros() as u64 - 1);
    p.note_mouse(100, 0, SETTLED);
    p.on_tags(
        &Tags {
            model_generation: 1,
            tags: vec![Tag {
                frame: 5,
                mouse_x: 60,
                ..Tag::default()
            }],
        },
        SETTLED,
    );
    let warp = p.warp(5, SETTLED + MS);
    assert_eq!(
        warp.pixels,
        [-20.0, 0.0],
        "full confidence until the host says otherwise"
    );
    assert_eq!(warp.v2, DEFAULT_ROW);
    assert_eq!(p.status(SETTLED).v2.meta, None);
}

#[test]
fn pitch_clamped_fades_vertical_shift_while_keeping_horizontal_yaw() {
    let mut p = Predictor::new(None);
    p.set_request(request(false));
    p.on_model(mouse_model());
    p.warp(0, SETTLED - FADE.as_micros() as u64 - 1);
    p.note_mouse(100, 100, SETTLED);
    p.on_tags(
        &Tags {
            model_generation: 1,
            tags: vec![Tag {
                frame: 5,
                mouse_x: 60,
                mouse_y: 60,
                ..Tag::default()
            }],
        },
        SETTLED,
    );
    p.on_meta(meta(5, 1.0), SETTLED);
    let full = p.warp(5, SETTLED + MS);
    assert_eq!(full.pixels, [-20.0, -10.0]);

    // Host signals PITCH_CLAMPED while keeping camera_confidence = 1.0.
    p.on_meta(
        FrameWarpV2Meta {
            flags: meta_flags::PITCH_CLAMPED,
            ..meta(6, 1.0)
        },
        SETTLED + 2 * MS,
    );
    p.warp(5, SETTLED + 2 * MS);
    let clamped = p.warp(5, SETTLED + 102 * MS);
    assert!(
        (clamped.pixels[0] - (-20.0)).abs() < 0.01,
        "yaw must remain full strength: {clamped:?}"
    );
    assert!(
        clamped.pixels[1].abs() < 1.0,
        "pitch must decay smoothly toward zero: {clamped:?}"
    );
}

#[test]
fn rotational_homography_handles_diagonal_turns_and_in_plane_roll() {
    use crate::frame_warp::{lens_homography, source_homography};
    let size = (1920, 1080);
    let focal = 960.0; // 90 deg horizontal FOV
    // Pure single-axis turn with 0 roll has zero off-diagonal cross terms.
    let (_, _, cross_x) = lens_homography([40.0, 0.0], 0.0, focal, size);
    assert!(
        cross_x[0].abs() < 1e-6 && cross_x[1].abs() < 1e-6,
        "{cross_x:?}"
    );
    // Diagonal turn produces exact non-zero yaw-pitch cross coupling h10.
    let (shift_d, lens_d, cross_d) = lens_homography([80.0, 60.0], 0.0, focal, size);
    assert!(
        cross_d[1].abs() > 1e-3,
        "diagonal cross coupling: {cross_d:?}"
    );
    let uv = [shift_d[0] / 1920.0, shift_d[1] / 1080.0];
    let center = source_homography([0.5, 0.5], uv, lens_d, cross_d);
    assert!((center[0] - (0.5 - uv[0])).abs() < 1e-5);
    assert!((center[1] - (0.5 - uv[1])).abs() < 1e-5);
    // Pure in-plane roll rotates corners around the center symmetrically.
    let (shift_r, lens_r, cross_r) = lens_homography([0.0, 0.0], 0.05, focal, size);
    assert!(shift_r[0].abs() < 1e-5 && shift_r[1].abs() < 1e-5);
    assert!(
        cross_r[0] < -0.02 && cross_r[1] > 0.05,
        "roll terms: {cross_r:?}"
    );
    let top = source_homography([0.5, 0.25], [0.0, 0.0], lens_r, cross_r);
    assert!(
        top[0] > 0.5,
        "positive roll rotates top edge right: {top:?}"
    );
}

#[test]
fn tilted_gyro_yaw_produces_zero_in_plane_roll_in_predictor() {
    // Tilted handheld yaw turns project onto both Y and Z gyro axes. Without host calibration for
    // 6-DOF camera roll, Frame Warp must keep a pure 2-DOF yaw+pitch homography (`h01 == 0`) so
    // the image never twists on the unused 3rd gyro axis.
    let run = |xyz: [f32; 3]| {
        let mut p = Predictor::new(Some(0));
        p.set_request(request(true));
        p.on_model(Model {
            mouse_locked: false,
            focal: 500.0,
            ..mouse_model()
        });
        for at in (0..=SETTLED).step_by(4 * MS as usize) {
            p.note_motion(0, GYRO, xyz, at);
        }
        let packets = (SETTLED / (4 * MS)) as u32 + 1;
        p.on_tags(
            &Tags {
                model_generation: 1,
                tags: vec![Tag {
                    frame: 2,
                    ..Tag::default()
                }],
            },
            SETTLED,
        );
        p.on_meta(
            FrameWarpV2Meta {
                flags: meta_flags::GYRO_LOCKED,
                gyro_seq: packets - 20,
                gyro_held_us: 0,
                gyro_gain: [-400.0, -300.0],
                ..meta(2, 1.0)
            },
            SETTLED,
        );
        p.warp(2, SETTLED);
        p.warp(2, SETTLED + FADE.as_micros() as u64)
    };

    // Pure yaw + heavy unused Z-axis roll: zero off-diagonal cross terms (`v2[2..4] == [0, 0]`).
    let tilted_yaw = run([0.0, 90.0, 120.0]);
    assert!(tilted_yaw.active, "{tilted_yaw:?}");
    assert!(tilted_yaw.pixels[0].abs() > 10.0, "{tilted_yaw:?}");
    assert_eq!(
        tilted_yaw.v2[2], 0.0,
        "no h01 roll on pure yaw: {:?}",
        tilted_yaw.v2
    );
    assert_eq!(
        tilted_yaw.v2[3], 0.0,
        "no h10 on pure yaw: {:?}",
        tilted_yaw.v2
    );

    // Combined yaw+pitch with vs without Z-axis roll must be bit-identical 2-DOF homography
    // (`h01 == 0`, exact 2-DOF yaw-pitch coupling in `h10`).
    let diag_flat = run([30.0, 90.0, 0.0]);
    let diag_tilted = run([30.0, 90.0, 150.0]);
    assert_eq!(diag_tilted.pixels, diag_flat.pixels);
    assert_eq!(diag_tilted.lens, diag_flat.lens);
    assert_eq!(diag_tilted.v2, diag_flat.v2);
    assert_eq!(
        diag_tilted.v2[2], 0.0,
        "2-DOF homography keeps h01 == 0: {:?}",
        diag_tilted.v2
    );
    assert!(
        diag_tilted.v2[3].abs() > 1e-4,
        "2-DOF diagonal keeps h10 coupling: {:?}",
        diag_tilted.v2
    );
}

#[test]
fn the_envelope_advances_smoothly_across_ramping_targets() {
    let mut e = Envelope::default();
    e.update(0.0, 0);
    e.update(0.0, 1_000 * MS);
    assert_eq!(e.value(), 0.0);

    // Host camera_confidence ramps upward frame-by-frame over 180 ms (as WarmPrior / ColdAcquiring does):
    // the envelope must advance smoothly rather than resetting t=0 on every target step.
    let start = 1_000 * MS;
    let mut prev = 0.0;
    for step in 0..=18 {
        let now = start + step * 16 * MS;
        let target = (step as f32 / 11.0).min(1.0);
        let next = e.update(target, now);
        assert!(
            next >= prev,
            "envelope regressed at step {step}: {next} < {prev}"
        );
        assert!(
            next <= target + 1e-5,
            "envelope overshot target {target} at step {step}: {next}"
        );
        prev = next;
    }
    assert!(
        prev > 0.6,
        "envelope stayed pinned near floor during ramp: {prev}"
    );
    let settled = e.update(1.0, start + 500 * MS);
    assert_eq!(settled, 1.0);

    // Mid-rise target jump (0.2 -> 1.0) must not snap instantaneously when almost at 0.2.
    let mut jump = Envelope::default();
    jump.update(0.0, 0);
    jump.update(0.0, 1_000 * MS);
    jump.update(0.2, 1_000 * MS);
    let before = jump.update(0.2, 1_170 * MS);
    assert!(before > 0.19 && before <= 0.2, "{before}");
    let at_jump = jump.update(1.0, 1_175 * MS);
    assert!(
        at_jump >= before && at_jump < 0.35,
        "target jump must continue smoothly instead of snapping to 1.0: before={before} after={at_jump}"
    );
    assert_eq!(jump.update(1.0, 1_500 * MS), 1.0);

    // Target dropping slightly while still above current value must continue rising monotonically.
    let mut trim = Envelope::default();
    trim.update(0.0, 0);
    trim.update(0.0, 1_000 * MS);
    trim.update(0.8, 1_000 * MS);
    let mid = trim.update(0.8, 1_090 * MS);
    let trimmed = trim.update(0.5, 1_106 * MS);
    assert!(
        trimmed >= mid && trimmed <= 0.5,
        "trimmed rise dipped or overshot: mid={mid} trimmed={trimmed}"
    );
    assert_eq!(trim.update(0.5, 1_500 * MS), 0.5);
}

#[test]
fn find_handles_full_window_reach_boundaries_and_u32_wraparound() {
    use rubylight_protocol::frame_warp_v2::reading_tag;

    let mut v2 = V2::new(request(true));
    // Fill a large sample ring (1000 entries within GYRO_HISTORY_US) across a u32 wraparound.
    v2.gyro_seq = u32::MAX - 499;
    let mut target_seq = 0u32;
    let mut target_tag = 0u16;
    for i in 0..1000u32 {
        let xyz = noise(i + 10);
        assert!(v2.note_motion(0, GYRO, xyz, u64::from(i) * 500));
        if i == 700 {
            target_seq = v2.gyro_seq;
            target_tag = reading_tag(xyz);
        }
    }
    assert!(target_seq < 500, "wrapped past u32::MAX: {target_seq}");

    // Within MATCH_REACH (256) of expected finds the wrapped sample.
    let m = FrameWarpV2Meta {
        frame: 1,
        gyro_seq: target_seq.wrapping_sub(200),
        gyro_tag: target_tag,
        flags: meta_flags::GYRO_TAGGED,
        ..meta(1, 1.0)
    };
    assert_eq!(v2.find(&m), Some(target_seq));

    // Outside MATCH_REACH (257 away) must not match.
    let too_far = FrameWarpV2Meta {
        gyro_seq: target_seq.wrapping_sub(MATCH_REACH + 1),
        ..m
    };
    assert_eq!(v2.find(&too_far), None);

    // Far future expected sequence returns None without scanning or underflowing.
    let far_future = FrameWarpV2Meta {
        gyro_seq: target_seq.wrapping_add(10_000),
        ..m
    };
    assert_eq!(v2.find(&far_future), None);
}

#[test]
fn dropped_meta_advances_gyro_held_time_and_stale_meta_does_not_spike() {
    let mut v2 = V2::new(request(true));
    turning(&mut v2, 90.0, 1_000 * MS);
    let gain = [800.0, 400.0];
    // Meta for frame 10 reflects gyro packet 200 (at 796 ms) held 4 ms -> reflection at 800 ms.
    let m10 = FrameWarpV2Meta {
        flags: meta_flags::GYRO_LOCKED,
        frame: 10,
        gyro_seq: 200,
        gyro_held_us: 4_000,
        gyro_gain: gain,
        ..meta(10, 1.0)
    };
    v2.on_meta(m10, 1_000 * MS);
    // Frame 12's meta was dropped (2 frames ahead at 60 fps = 33.334 ms): reflection advances
    // from 800 ms to ~833.334 ms, leaving ~166.666 ms of turn instead of 200 ms.
    let extrapolated = v2.gyro_shift_fading(12, 1_000 * MS, 16_667, false).0;
    let expected = gain[0] * 90.0 * RADIANS_PER_DEGREE * (1.0 - 0.833_334);
    assert!(
        (extrapolated[0] - expected).abs() < expected * 0.02,
        "dropped meta must advance gyro_held_us: {extrapolated:?} vs {expected}"
    );
    // Frame 30 is way past MAX_META_AGE (4): stale meta 10 must NOT produce a 400 ms gyro slam.
    assert_eq!(
        v2.gyro_shift_fading(30, 1_000 * MS, 16_667, false),
        ([0.0; 2], [0.0; 2])
    );
}

#[test]
fn late_meta_does_not_clobber_active_slot_and_confidence_updates_while_learning() {
    let mut p = Predictor::new(None);
    p.set_request(request(false));
    // While unlocked (learning), host sends 0% confidence metas (e.g. pause menu / cursor).
    for i in 1..=20u32 {
        p.on_meta(meta(i, 0.0), u64::from(i) * 16 * MS);
    }
    assert!(
        p.status(320 * MS).v2.confidence < 0.05,
        "confidence envelope must track host metas while learning: {:?}",
        p.status(320 * MS).v2
    );
    // Model locks while still gated: first warp frame must NOT flash 100% confidence!
    p.on_model(mouse_model());
    p.note_mouse(100, 0, 320 * MS);
    p.on_tags(
        &Tags {
            model_generation: 1,
            tags: vec![Tag {
                frame: 20,
                mouse_x: 0,
                ..Tag::default()
            }],
        },
        320 * MS,
    );
    p.warp(20, 320 * MS);
    let first = p.warp(20, 500 * MS);
    assert!(
        first.pixels[0].abs() < 1.0,
        "locking while gated must not flash full warp: {first:?}"
    );

    // Late UDP meta from 64 frames earlier (same ring slot) must not clobber current meta.
    let mut v2 = V2::new(request(false));
    v2.on_meta(
        FrameWarpV2Meta {
            frame: 100,
            edge_fade_strength: 120,
            hud_guard: 5,
            ..meta(100, 1.0)
        },
        100 * MS,
    );
    v2.on_meta(
        FrameWarpV2Meta {
            frame: 36,
            edge_fade_strength: 10,
            hud_guard: 1,
            ..meta(36, 0.0)
        },
        101 * MS,
    );
    assert_eq!(v2.row(100)[1], 5.0);
}
