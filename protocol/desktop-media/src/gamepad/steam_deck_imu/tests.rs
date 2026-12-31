//! Unit tests for Steam Deck hidraw IMU report decoding, sysfs matching, rate gating, and lifecycle.

use super::*;
use crate::gamepad_types::{CTYPE_NINTENDO, CTYPE_PS, CTYPE_STEAM, CTYPE_UNKNOWN, CTYPE_XBOX};
use nightjar_core::control::HostCapabilities;
use nightjar_core::input::InputQueue;

fn deck_packet(accel: [i16; 3], gyro: [i16; 3]) -> [u8; 64] {
    let mut report = [0u8; 64];
    report[..4].copy_from_slice(&[0x01, 0x00, 0x09, 64]);
    for (at, value) in [
        (24, accel[0]),
        (26, accel[1]),
        (28, accel[2]),
        (30, gyro[0]),
        (32, gyro[1]),
        (34, gyro[2]),
    ] {
        report[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    report
}

#[test]
fn parses_64_and_65_byte_reports_with_exact_axis_transform_and_roundtrip() {
    let raw = deck_packet([1000, -2000, 3000], [-4000, 5000, -6000]);
    let sample = parse_deck_state_report(&raw).expect("valid 64-byte packet");
    assert_eq!(
        sample.accel_ms2,
        [
            1000.0 * ACCEL_SCALE,
            3000.0 * ACCEL_SCALE,
            2000.0 * ACCEL_SCALE
        ]
    );
    assert_eq!(
        sample.gyro_dps,
        [
            -4000.0 * GYRO_SCALE,
            -6000.0 * GYRO_SCALE,
            -5000.0 * GYRO_SCALE
        ]
    );

    let mut prefixed = [0u8; 65];
    prefixed[1..].copy_from_slice(&raw);
    assert_eq!(parse_deck_state_report(&prefixed), Some(sample));

    // Negating i16::MIN (-32768) must not overflow.
    let min_pkt = deck_packet([0, i16::MIN, 0], [0, i16::MIN, 0]);
    let min_sample = parse_deck_state_report(&min_pkt).expect("min i16 safe");
    assert_eq!(min_sample.accel_ms2[2], 32768.0 * ACCEL_SCALE);
    assert_eq!(min_sample.gyro_dps[2], 32768.0 * GYRO_SCALE);

    // Round-trip against `rust/core/input-policy/src/steam_deck.rs` axis packing.
    let (sdl_accel, sdl_gyro) = ([1.25_f32, -9.81, 4.5], [120.0_f32, -310.0, 45.0]);
    let enc = |v: f32, scale: f32| (v * scale).round().clamp(-32768.0, 32767.0) as i16;
    let accel_encode_scale = 32768.0 / (2.0 * 9.80665);
    let gyro_encode_scale = 32768.0 / 2000.0;
    let roundtrip = deck_packet(
        [
            enc(sdl_accel[0], accel_encode_scale),
            enc(-sdl_accel[2], accel_encode_scale),
            enc(sdl_accel[1], accel_encode_scale),
        ],
        [
            enc(sdl_gyro[0], gyro_encode_scale),
            enc(-sdl_gyro[2], gyro_encode_scale),
            enc(sdl_gyro[1], gyro_encode_scale),
        ],
    );
    let decoded = parse_deck_state_report(&roundtrip).unwrap();
    for i in 0..3 {
        assert!((decoded.accel_ms2[i] - sdl_accel[i]).abs() <= ACCEL_SCALE);
        assert!((decoded.gyro_dps[i] - sdl_gyro[i]).abs() <= GYRO_SCALE);
    }
}

#[test]
fn rejects_short_and_malformed_reports() {
    let valid = deck_packet([1, 2, 3], [4, 5, 6]);
    assert!(parse_deck_state_report(&valid[..63]).is_none());
    for (idx, val) in [(0, 2), (1, 1), (2, 0x01), (3, 63)] {
        let mut bad = valid;
        bad[idx] = val;
        assert!(parse_deck_state_report(&bad).is_none());
    }
    let mut bad_prefix = [0u8; 65];
    bad_prefix[0] = 0x01;
    bad_prefix[1..].copy_from_slice(&valid);
    assert!(parse_deck_state_report(&bad_prefix).is_none());
    assert!(parse_deck_state_report(&[0u8; 66]).is_none());
}

#[test]
fn uevent_interface_and_candidate_matching() {
    assert!(uevent_matches_steam_deck("HID_ID=0003:000028DE:00001205\n"));
    assert!(uevent_matches_steam_deck(
        "DRIVER=hid\nHID_ID=0003:000028de:00001205\n"
    ));
    assert!(!uevent_matches_steam_deck(
        "HID_ID=0003:000028DE:000011FF\n"
    ));
    assert!(!uevent_matches_steam_deck(
        "HID_ID=0003:000028DE:00001205:extra\n"
    ));
    assert!(!uevent_matches_steam_deck(
        "OTHER_HID_ID=0003:000028DE:00001205\n"
    ));

    assert!(is_controller_interface("02\n"));
    assert!(is_controller_interface(" 2 "));
    assert!(!is_controller_interface("00"));
    assert!(!is_controller_interface("01"));
    assert!(!is_controller_interface(""));
    assert!(!is_controller_interface("0x02"));

    assert!(is_deck_imu_candidate((0x28de, 0x11ff), "Other", false));
    assert!(is_deck_imu_candidate((0x28de, 0x1205), "Other", false));
    assert!(is_deck_imu_candidate(
        (0, 0),
        "steam virtual gamepad",
        false
    ));
    assert!(is_deck_imu_candidate(
        (0, 0),
        "Steam Deck Controller",
        false
    ));
    assert!(!is_deck_imu_candidate(
        (0x28de, 0x11ff),
        "Steam Virtual Gamepad",
        true
    ));
    assert!(!is_deck_imu_candidate((0x054c, 0x0ce6), "DualSense", false));
    assert!(!wants_steam_deck_motion(CTYPE_UNKNOWN));
    assert!(!wants_steam_deck_motion(CTYPE_XBOX));
    assert!(wants_steam_deck_motion(CTYPE_PS));
    assert!(wants_steam_deck_motion(CTYPE_NINTENDO));
    assert!(wants_steam_deck_motion(CTYPE_STEAM));
}

#[test]
fn rate_gate_decimates_and_stops_at_zero_hz() {
    let mut gate = RateGate::default();
    assert!(gate.should_emit(0, 100));
    assert!(!gate.should_emit(9_999, 100));
    assert!(gate.should_emit(10_000, 100));
    assert!(!gate.should_emit(10_000, 0));
    // Re-enabling after 0 Hz emits immediately without needing a full previous interval.
    assert!(gate.should_emit(10_500, 200));
    assert!(!gate.should_emit(14_999, 200));
    assert!(gate.should_emit(15_500, 200));
    // Rates > 1000 Hz clamp to 1000 Hz (1000 us interval).
    assert!(!gate.should_emit(16_499, 2000));
    assert!(gate.should_emit(16_500, 2000));
}

#[test]
fn rate_gate_preserves_phase_at_200hz_over_250hz_hardware_without_idle_bursts() {
    let mut gate = RateGate::default();
    let emitted = (0..250)
        .filter(|&i| gate.should_emit(i * 4_000, 200))
        .count();
    assert_eq!(
        emitted, 200,
        "4 ms Deck reports at 200 Hz emit 4/5 = 200 Hz"
    );

    // Slightly fast 250 Hz clock (~3,999 us) against 250 Hz request does not halve to 125 Hz.
    let mut fast = RateGate::default();
    let fast_emitted = (0..250)
        .filter(|&i| fast.should_emit(i * 3_999, 250))
        .count();
    assert!(fast_emitted >= 248, "expected ~250 Hz, got {fast_emitted}");

    // After a long idle gap, back-to-back buffered packets emit once and do not burst.
    let mut idle = RateGate::default();
    assert!(idle.should_emit(0, 200));
    assert!(idle.should_emit(100_000, 200));
    assert!(!idle.should_emit(100_100, 200));
    assert!(!idle.should_emit(104_999, 200));
    assert!(idle.should_emit(105_000, 200));
}

#[test]
fn shared_prepare_motion_applies_mapping_gates_and_xbox_suppression() {
    let shared = DeckImuShared::default();
    shared.sending.store(true, Ordering::Release);
    shared.sent_as.store(2, Ordering::Release);
    shared.accel_rate_hz.store(100, Ordering::Release);
    shared.gyro_rate_hz.store(250, Ordering::Release);
    {
        let mut mapping = shared.mapping.lock().unwrap();
        mapping.connect_as = CTYPE_PS;
        mapping.gyro_axes = [-2, 3, 1];
        mapping.gyro_pitch = 50;
        mapping.gyro_yaw = 200;
    }

    let pkt = deck_packet([100, 200, 300], [1000, 2000, 3000]);
    let (mut ag, mut gg) = (RateGate::default(), RateGate::default());
    let first = shared.prepare_motion(&pkt, 0, &mut ag, &mut gg).unwrap();
    let sample = parse_deck_state_report(&pkt).unwrap();
    assert_eq!(first.0, 2);
    assert_eq!(first.1, Some(sample.accel_ms2));
    assert_eq!(
        first.2,
        Some([
            -sample.gyro_dps[1] * 0.5,
            sample.gyro_dps[2] * 2.0,
            sample.gyro_dps[0],
        ])
    );

    let mut queue = InputQueue::new(&HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: 0x03,
        ..Default::default()
    });
    let before = queue.len();
    send_motion(&mut queue, first);
    assert_eq!(queue.len(), before + 2);

    // At 4 ms, accel (100 Hz = 10 ms) is gated while gyro (250 Hz = 4 ms) emits.
    let second = shared
        .prepare_motion(&pkt, 4_000, &mut ag, &mut gg)
        .unwrap();
    assert!(second.1.is_none() && second.2.is_some());

    // Automatic (`CTYPE_UNKNOWN`) and explicit Xbox suppress Deck IMU motion (#221);
    // explicit PlayStation/Nintendo allow it.
    shared.mapping.lock().unwrap().connect_as = CTYPE_UNKNOWN;
    assert!(
        shared
            .prepare_motion(&pkt, 20_000, &mut ag, &mut gg)
            .is_none()
    );
    shared.mapping.lock().unwrap().connect_as = CTYPE_XBOX;
    assert!(
        shared
            .prepare_motion(&pkt, 30_000, &mut ag, &mut gg)
            .is_none()
    );
    shared.mapping.lock().unwrap().connect_as = CTYPE_NINTENDO;
    assert!(
        shared
            .prepare_motion(&pkt, 40_000, &mut ag, &mut gg)
            .is_some()
    );
    shared.mapping.lock().unwrap().connect_as = CTYPE_STEAM;
    assert!(
        shared
            .prepare_motion(&pkt, 44_000, &mut ag, &mut gg)
            .is_some()
    );
    // Stream-level `forced_ctype` overrides per-controller `connect_as` in both directions.
    shared.forced_ctype.store(CTYPE_XBOX, Ordering::Release);
    assert!(
        shared
            .prepare_motion(&pkt, 48_000, &mut ag, &mut gg)
            .is_none()
    );
    shared.mapping.lock().unwrap().connect_as = CTYPE_UNKNOWN;
    shared.forced_ctype.store(CTYPE_STEAM, Ordering::Release);
    assert!(
        shared
            .prepare_motion(&pkt, 52_000, &mut ag, &mut gg)
            .is_some()
    );
    shared.forced_ctype.store(CTYPE_UNKNOWN, Ordering::Release);
    shared.mapping.lock().unwrap().connect_as = CTYPE_PS;

    // Paused / menu / unfocused (`sending = false`) and `refused = true` suppress all motion.
    shared.sending.store(false, Ordering::Release);
    assert!(
        shared
            .prepare_motion(&pkt, 60_000, &mut ag, &mut gg)
            .is_none()
    );
    shared.sending.store(true, Ordering::Release);
    shared.refused.store(true, Ordering::Release);
    assert!(
        shared
            .prepare_motion(&pkt, 60_000, &mut ag, &mut gg)
            .is_none()
    );
}

#[test]
fn deck_imu_stop_and_drop_join_worker_cleanly() {
    let spawn_dummy = |imu: &mut DeckImu| {
        let shared = imu.shared.clone();
        let exited = Arc::new(AtomicBool::new(false));
        let done = exited.clone();
        imu.worker = Some(std::thread::spawn(move || {
            while !shared.stop.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            done.store(true, Ordering::Release);
        }));
        exited
    };

    let mut imu = DeckImu::new(PathBuf::from("test-hidraw"));
    imu.shared.accel_rate_hz.store(100, Ordering::Release);
    let exited = spawn_dummy(&mut imu);
    imu.set_rate(motion_type::GYRO, 0, None);
    assert!(imu.worker.is_some(), "active accel keeps worker running");
    imu.set_rate(motion_type::ACCEL, 0, None);
    assert!(imu.worker.is_none());
    assert!(exited.load(Ordering::Acquire));

    let mut imu2 = DeckImu::new(PathBuf::from("test-hidraw"));
    let exited2 = spawn_dummy(&mut imu2);
    drop(imu2);
    assert!(exited2.load(Ordering::Acquire));

    #[cfg(target_os = "linux")]
    assert_eq!(std::mem::size_of::<HidrawDevinfo>(), 8);
}

#[test]
fn refresh_deck_imu_backs_off_failed_probes_until_cooldown_or_change() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls serialized under `TEST_LOCK` on the test thread.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let attach = |name: &'static std::ffi::CStr| {
            let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
            desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
            desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
            desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
            desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
            desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
            desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
            desc.name = name.as_ptr();
            let id = SDL_AttachVirtualJoystick(&desc);
            assert!(id.0 != 0, "{}", crate::sdl::error());
            id
        };

        let deck_id = attach(c"Steam Virtual Gamepad");
        let mut pads = Gamepads::default();
        pads.added(deck_id).unwrap();
        let key = pads.pads[0].key.clone();
        pads.pads[0].mapping.connect_as = CTYPE_PS;
        pads.deck_imu_probe.reset();

        let t0 = Instant::now();
        let mut probes = 0usize;
        pads.refresh_deck_imu_with(t0, || {
            probes += 1;
            None
        });
        assert_eq!(probes, 1, "first probe runs immediately");

        // Repeated refreshes within the cooldown window must not re-probe hidraw.
        for ms in [16u64, 1_000, 4_999] {
            pads.refresh_deck_imu_with(t0 + Duration::from_millis(ms), || {
                probes += 1;
                None
            });
        }
        assert_eq!(
            probes, 1,
            "failed probe must stay backed off for {DECK_IMU_PROBE_BACKOFF:?}"
        );

        // Once the cooldown expires, one retry runs and resets the backoff window.
        let t1 = t0 + DECK_IMU_PROBE_BACKOFF;
        pads.refresh_deck_imu_with(t1, || {
            probes += 1;
            None
        });
        assert_eq!(probes, 2, "probe retries once cooldown elapses");
        pads.refresh_deck_imu_with(t1 + Duration::from_secs(1), || {
            probes += 1;
            None
        });
        assert_eq!(probes, 2, "second failed probe re-arms cooldown");

        // Adding another pad invalidates the backoff immediately.
        let second_id = attach(c"Nightjar bystander pad");
        pads.added(second_id).unwrap();
        pads.refresh_deck_imu_with(t1 + Duration::from_secs(1), || {
            probes += 1;
            None
        });
        assert_eq!(probes, 3, "new pad invalidates failed probe backoff");

        // Changing a pad mapping via `apply_pad_mapping` also clears backoff immediately.
        pads.apply_pad_mapping(
            &key,
            &Mapping {
                connect_as: CTYPE_NINTENDO,
                ..Mapping::default()
            },
        );
        // `apply_pad_mapping` invokes `refresh_deck_imu()` with the real OS probe; clear the
        // recorded timestamp only indirectly by checking a fresh mapping transition:
        pads.deck_imu_probe.note_failed(
            t1 + Duration::from_secs(2),
            pads.pads.iter().map(|p| p.id).collect(),
            (deck_id, CTYPE_NINTENDO),
        );
        pads.pads[0].mapping.connect_as = CTYPE_PS;
        pads.refresh_deck_imu_with(t1 + Duration::from_secs(2), || {
            probes += 1;
            Some(PathBuf::from("test-deck-hidraw"))
        });
        assert_eq!(probes, 4, "connect_as change invalidates backoff");
        assert!(pads.pads[0].has_deck_imu());

        // The grips and the trackpad's click are buttons of the mapping like any other.
        pads.pads[0].mapping.buttons[16] = Some(button::A);
        pads.pads[0].mapping.buttons[17] = Some(0);
        pads.pads[0].mapping.buttons[20] = Some(button::MISC);
        let grips = button::PADDLE1 | button::PADDLE2 | button::PADDLE3 | button::TOUCHPAD;
        let sent = pads.pads[0].report_with_extra(grips).buttons;
        assert_eq!(sent, button::A | button::PADDLE3 | button::MISC);
        let (_, arrives, _) = super::super::protocol::describe(&pads.pads[0]);
        assert_eq!(
            arrives & (button::PADDLE1 | button::PADDLE2 | button::TOUCHPAD),
            0
        );
        assert_eq!(arrives & (sent | button::PADDLE4), sent | button::PADDLE4);

        // Under Automatic the Deck is read for a remapped grip alone: no other grip, no motion and
        // no trackpad, and not at all once nothing is remapped.
        let attached = |pads: &mut Gamepads| {
            pads.deck_imu_probe.reset();
            pads.refresh_deck_imu_with(t1, || Some(PathBuf::from("test-deck-hidraw")));
            pads.pads[0].has_deck_imu()
        };
        pads.pads[0].mapping = Mapping::default();
        assert!(!attached(&mut pads));
        for (to, read) in [(button::A, true), (0, false), (button::PADDLE1, false)] {
            pads.pads[0].mapping.buttons[16] = Some(to);
            assert_eq!(attached(&mut pads), read, "grip as {to:#x}");
        }
        for connect_as in [CTYPE_UNKNOWN, CTYPE_XBOX] {
            pads.pads[0].mapping.connect_as = connect_as;
            pads.pads[0].mapping.buttons[16] = Some(button::MISC);
            assert!(attached(&mut pads));
            pads.set_deck_imu_sending(true);
            let shared = pads.pads[0].deck_imu.as_ref().unwrap().shared.clone();
            let (_, _, caps) = super::super::protocol::describe(&pads.pads[0]);
            use nightjar_core::input::packets::capability;
            assert_eq!(
                caps & (capability::GYRO | capability::ACCEL | capability::TOUCHPAD),
                0
            );
            let grips = pads.pads[0].deck_imu.as_ref().unwrap();
            assert!(grips.wants_reader());
            assert_eq!(grips.grips(&pads.pads[0].mapping), button::PADDLE1);
            let packet = full_deck_packet(
                DECK_BTN_L_RIGHT_PAD_TOUCH | DECK_BTN_L_RIGHT_PAD_CLICK | DECK_BTN_L_L5,
                DECK_BTN_H_R4,
                (0, 0, 0),
                (16384, 8192, 20000),
                [100, 200, 300],
                [400, 500, 600],
            );
            let (mut ag, mut gg) = (RateGate::default(), RateGate::default());
            let mut touches = DeckTouchTracker::default();
            shared.gyro_rate_hz.store(250, Ordering::Release);
            let hid = shared.prepare_hid(&packet, 0, &mut ag, &mut gg, &mut touches);
            assert!(hid.is_none());
            assert_eq!(
                shared.extra_buttons.load(Ordering::Acquire),
                button::PADDLE1
            );
        }
        // The PC asked for motion in one stream; the next starts with the grip alone again.
        pads.pads[0].mapping.connect_as = CTYPE_UNKNOWN;
        pads.motion = true;
        pads.set_motion(0, motion_type::GYRO, 250, None);
        assert!(pads.pads[0].deck_imu.as_ref().unwrap().is_host_requested());
        pads.reset();
        assert!(!pads.pads[0].deck_imu.as_ref().unwrap().is_host_requested());

        pads.close_all();
        SDL_DetachVirtualJoystick(second_id);
        SDL_DetachVirtualJoystick(deck_id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

fn full_deck_packet(
    buttons_l: u32,
    buttons_h: u32,
    left_pad: (i16, i16, u16),
    right_pad: (i16, i16, u16),
    accel: [i16; 3],
    gyro: [i16; 3],
) -> [u8; 64] {
    let mut report = deck_packet(accel, gyro);
    report[8..12].copy_from_slice(&buttons_l.to_le_bytes());
    report[12..16].copy_from_slice(&buttons_h.to_le_bytes());
    report[16..18].copy_from_slice(&left_pad.0.to_le_bytes());
    report[18..20].copy_from_slice(&left_pad.1.to_le_bytes());
    report[20..22].copy_from_slice(&right_pad.0.to_le_bytes());
    report[22..24].copy_from_slice(&right_pad.1.to_le_bytes());
    report[56..58].copy_from_slice(&left_pad.2.to_le_bytes());
    report[58..60].copy_from_slice(&right_pad.2.to_le_bytes());
    report
}

#[test]
fn parses_trackpads_and_back_grips_with_exact_host_roundtrip() {
    let pkt = full_deck_packet(
        DECK_BTN_L_LEFT_PAD_TOUCH
            | DECK_BTN_L_RIGHT_PAD_TOUCH
            | DECK_BTN_L_L5
            | DECK_BTN_L_R5
            | DECK_BTN_L_RIGHT_PAD_CLICK,
        DECK_BTN_H_L4 | DECK_BTN_H_R4,
        (-16384, -16384, 16383),
        (32767, 32767, 32767),
        [0, 0, 0],
        [0, 0, 0],
    );
    let sample = parse_deck_hid_report(&pkt).expect("valid full packet");
    assert_eq!(
        sample.extra_buttons,
        button::PADDLE1 | button::PADDLE2 | button::PADDLE3 | button::PADDLE4 | button::TOUCHPAD
    );
    assert!(sample.pads[0].touching);
    assert!(sample.pads[1].touching);
    // Roundtrip against `rust/core/input-policy/src/steam_deck.rs::pad_axis`.
    let pad_axis = |v: f32| {
        ((v.clamp(0.0, 1.0) - 0.5) * 65536.0)
            .round()
            .clamp(-32768.0, 32767.0) as i16
    };
    assert_eq!(pad_axis(sample.pads[0].x), -16384);
    assert_eq!(pad_axis(1.0 - sample.pads[0].y), -16384);
    assert_eq!((sample.pads[0].pressure * 32767.0).round() as u16, 16383);
    assert_eq!(pad_axis(sample.pads[1].x), 32767);
    assert_eq!(pad_axis(1.0 - sample.pads[1].y), 32767);
    assert_eq!((sample.pads[1].pressure * 32767.0).round() as u16, 32767);
}

/// The screen's timer (`screen_rest`) hears of a finger and of a back button, one at a time, and
/// not of the motion sensor.
#[test]
fn a_finger_or_a_back_button_counts_as_a_person_and_the_motion_sensor_does_not() {
    use crate::screen_rest::done_so_far;
    let shared = DeckImuShared::default();
    shared.sending.store(true, Ordering::Release);
    shared.host_requested.store(true, Ordering::Release);
    shared.accel_rate_hz.store(250, Ordering::Release);
    shared.gyro_rate_hz.store(250, Ordering::Release);
    let (mut ag, mut gg) = (RateGate::default(), RateGate::default());
    let mut tracker = DeckTouchTracker::default();
    let mut now_us = 0;
    let mut counted = |grips: u32, right_pad: (i16, i16, u16), gyro: [i16; 3]| {
        let packet = full_deck_packet(
            DECK_BTN_L_RIGHT_PAD_TOUCH,
            grips,
            (0, 0, 0),
            right_pad,
            [100, 200, 300],
            gyro,
        );
        let done = done_so_far();
        shared.prepare_hid(&packet, now_us, &mut ag, &mut gg, &mut tracker);
        now_us += 4_000;
        done_so_far() != done
    };
    let (here, there) = ((16384, 8192, 20000), (20000, 8192, 20000));
    assert!(counted(0, here, [0; 3]), "a finger comes down");
    assert!(!counted(0, here, [400, 500, 600]), "only the sensor moves");
    assert!(counted(0, there, [0; 3]), "the finger moves");
    assert!(counted(DECK_BTN_H_R4, there, [0; 3]), "a back button");
    assert!(
        !counted(DECK_BTN_H_R4, there, [600, 500, 400]),
        "held still"
    );
}

#[test]
fn host_requested_automatic_mode_emits_motion_trackpads_and_back_grips() {
    let shared = DeckImuShared::default();
    shared.sending.store(true, Ordering::Release);
    shared.host_requested.store(true, Ordering::Release);
    shared.sent_as.store(0, Ordering::Release);
    shared.accel_rate_hz.store(250, Ordering::Release);
    shared.gyro_rate_hz.store(250, Ordering::Release);
    // `Automatic` (`CTYPE_UNKNOWN`) mapping.
    assert_eq!(shared.mapping.lock().unwrap().connect_as, CTYPE_UNKNOWN);

    let (mut ag, mut gg) = (RateGate::default(), RateGate::default());
    let mut tracker = DeckTouchTracker::default();
    let pkt = full_deck_packet(
        DECK_BTN_L_RIGHT_PAD_TOUCH | DECK_BTN_L_RIGHT_PAD_CLICK | DECK_BTN_L_L5,
        DECK_BTN_H_R4,
        (0, 0, 0),
        (16384, 8192, 20000),
        [100, 200, 300],
        [400, 500, 600],
    );

    let first = shared
        .prepare_hid(&pkt, 0, &mut ag, &mut gg, &mut tracker)
        .expect("Automatic + host_requested emits motion and trackpads");
    assert!(first.accel.is_some());
    assert!(first.gyro.is_some());
    assert!(first.touches[0].is_none());
    assert_eq!(first.touches[1].unwrap().event, touch_event::DOWN);
    assert_eq!(first.touches[1].unwrap().touchpad, 1);
    assert_eq!(
        shared.extra_buttons.load(Ordering::Acquire),
        button::PADDLE1 | button::PADDLE4 | button::TOUCHPAD
    );
    assert!(shared.buttons_dirty.swap(false, Ordering::AcqRel));

    // Moving right trackpad emits MOVE; unchanged frame emits no touch event.
    let moved = full_deck_packet(
        DECK_BTN_L_RIGHT_PAD_TOUCH | DECK_BTN_L_L5,
        DECK_BTN_H_R4,
        (0, 0, 0),
        (20000, 8192, 20000),
        [100, 200, 300],
        [400, 500, 600],
    );
    let second = shared
        .prepare_hid(&moved, 4_000, &mut ag, &mut gg, &mut tracker)
        .unwrap();
    assert_eq!(second.touches[1].unwrap().event, touch_event::MOVE);
    let third = shared
        .prepare_hid(&moved, 8_000, &mut ag, &mut gg, &mut tracker)
        .unwrap();
    assert!(
        third.touches[1].is_none(),
        "unchanged touch omits redundant MOVE"
    );

    // `touchpad_as_mouse` suppresses raw trackpad touches (cancelling active) and right-pad click,
    // while keeping motion and back grips active.
    shared.touchpad_as_mouse.store(true, Ordering::Release);
    let cancelled = shared
        .prepare_hid(&moved, 12_000, &mut ag, &mut gg, &mut tracker)
        .unwrap();
    assert_eq!(cancelled.touches[1].unwrap().event, touch_event::CANCEL);
    assert_eq!(
        shared.extra_buttons.load(Ordering::Acquire),
        button::PADDLE1 | button::PADDLE4
    );

    // Explicit Xbox pin suppresses motion, trackpads, and back grips even when host_requested.
    shared.touchpad_as_mouse.store(false, Ordering::Release);
    shared.mapping.lock().unwrap().connect_as = CTYPE_XBOX;
    assert!(
        shared
            .prepare_hid(&pkt, 16_000, &mut ag, &mut gg, &mut tracker)
            .is_none()
    );
    assert_eq!(shared.extra_buttons.load(Ordering::Acquire), 0);

    // Pausing (`sending = false`) cancels active touches and clears extra buttons.
    shared.mapping.lock().unwrap().connect_as = CTYPE_UNKNOWN;
    let down_again = shared
        .prepare_hid(&pkt, 20_000, &mut ag, &mut gg, &mut tracker)
        .unwrap();
    assert_eq!(down_again.touches[1].unwrap().event, touch_event::DOWN);
    shared.sending.store(false, Ordering::Release);
    let paused = shared
        .cancel_when_paused(&mut tracker)
        .expect("pause must cancel active touches");
    assert_eq!(paused.touches[1].unwrap().event, touch_event::CANCEL);
    assert_eq!(shared.extra_buttons.load(Ordering::Acquire), 0);
}

#[test]
fn on_demand_attach_keeps_xbox_arrival_and_clears_on_reset() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; descriptors outlive attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Steam Virtual Gamepad".as_ptr();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());

        let mut pads = Gamepads::default();
        pads.configure(&crate::config::Settings::default());
        pads.added(id).unwrap();

        // Under Automatic, proactive refresh does not attach hidraw (preserves #221 Xbox default).
        pads.refresh_deck_imu_with(Instant::now(), || Some(PathBuf::from("test-deck-hidraw")));
        assert!(!pads.pads[0].has_deck_imu());

        // Host motion request attaches on demand, survives refresh_deck_imu, accepts set_motion,
        // merges extra buttons into Pad::report, and drops on stream reset so the next stream
        // starts clean.
        let (send, wait) = std::sync::mpsc::channel();
        assert!(pads.request_deck_motion_with(0, 1, 200, move || {
            wait.recv_timeout(Duration::from_secs(2)).unwrap();
            Some(PathBuf::from("test-deck-hidraw"))
        }));
        pads.finish_deck_search();
        assert!(!pads.pads[0].has_deck_imu());
        assert!(pads.request_deck_motion_with(0, 0, 100, || panic!("duplicate probe")));
        send.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while pads.deck_search.is_some() {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
            pads.finish_deck_search();
        }
        assert_eq!(
            pads.pads[0].motion_rates.each_ref().map(Cell::get),
            [100, 200]
        );
        assert!(pads.pads[0].has_deck_imu());
        pads.refresh_deck_imu();
        assert!(
            pads.pads[0].has_deck_imu(),
            "host-requested DeckImu stays attached"
        );
        pads.set_motion(0, motion_type::GYRO, 250, None);
        assert_eq!(pads.pads[0].motion_rates[1].get(), 250);

        pads.pads[0]
            .deck_imu
            .as_ref()
            .unwrap()
            .shared
            .update_extra_buttons(button::PADDLE2);
        let imu = pads.pads[0].deck_imu.as_ref().unwrap();
        let now = now_us();
        assert!(imu.step_extra(now).is_empty(), "waits for Steam");
        assert_eq!(imu.step_extra(now + grips::HOLD_US), vec![button::PADDLE2]);
        assert_eq!(
            pads.pads[0].report().buttons & button::PADDLE2,
            button::PADDLE2
        );

        pads.reset();
        assert!(
            !pads.pads[0].has_deck_imu(),
            "host-requested Automatic DeckImu clears on stream reset to preserve Xbox arrival default"
        );

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// A remapped grip has the Deck read while the search for its motion still runs. What the PC asks
/// of that reader meanwhile stands when the search ends.
#[test]
fn a_finished_search_keeps_the_rates_asked_of_a_grips_reader_since() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Steam Virtual Gamepad".as_ptr();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());

        // What the PC asks for once the reader is there, and the rates that then hold.
        for (asked, expected) in [
            (vec![(motion_type::GYRO, 50)], [100, 50]),
            (vec![(motion_type::GYRO, 0)], [100, 0]),
            (
                vec![(motion_type::ACCEL, 0), (motion_type::GYRO, 0)],
                [0, 0],
            ),
            (vec![], [100, 200]),
        ] {
            let mut pads = Gamepads::default();
            pads.configure(&crate::config::Settings::default());
            pads.added(id).unwrap();
            let (send, wait) = std::sync::mpsc::channel::<()>();
            let probe = move || {
                let _ = wait.recv_timeout(Duration::from_secs(2));
                Some(PathBuf::from("test-deck-hidraw"))
            };
            assert!(pads.request_deck_motion_with(0, 1, 200, probe));
            assert!(pads.request_deck_motion_with(0, 0, 100, || panic!("duplicate probe")));
            pads.pads[0].deck_imu = Some(DeckImu::new(PathBuf::from("test-deck-hidraw")));
            for (kind, rate) in asked {
                pads.set_motion(0, kind, rate, None);
            }
            send.send(()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while pads.deck_search.is_some() {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
                pads.finish_deck_search();
            }
            let shared = &pads.pads[0].deck_imu.as_ref().unwrap().shared;
            let read = [&shared.accel_rate_hz, &shared.gyro_rate_hz];
            assert_eq!(read.map(|rate| rate.load(Ordering::Acquire)), expected);
            let known = pads.pads[0].motion_rates.each_ref().map(Cell::get);
            assert_eq!(known, expected);
            pads.close_all();
        }
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

#[test]
fn extra_buttons_preserve_brief_taps_wake_loop_and_cancel_gen_resets_touches() {
    let imu = DeckImu::new(PathBuf::from("test-deck-hidraw"));
    let wakes = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let wakes_cb = Arc::clone(&wakes);
    imu.set_waker(Arc::new(move || {
        wakes_cb.fetch_add(1, Ordering::AcqRel);
    }));

    // Rapid press + release within one video frame keeps both transitions and wakes the loop.
    imu.shared.update_extra_buttons(button::PADDLE1);
    imu.shared.update_extra_buttons(0);
    assert_eq!(wakes.load(Ordering::Acquire), 2);
    let now = now_us();
    assert!(imu.step_extra(now).is_empty(), "waits for Steam");
    let sent = now + grips::HOLD_US;
    assert_eq!(imu.step_extra(sent), vec![button::PADDLE1]);
    assert_eq!(imu.step_extra(sent + 200_000), vec![0]);
    // Known as the PC's from then on: both changes of a tap go out at once.
    imu.shared.update_extra_buttons(button::PADDLE1);
    imu.shared.update_extra_buttons(0);
    assert_eq!(imu.step_extra(now_us()), vec![button::PADDLE1, 0]);
    assert!(imu.step_extra(now_us()).is_empty());

    // Two first taps of another grip in one look of the loop are two for the PC as well.
    for held in [button::PADDLE2, 0, button::PADDLE2, 0] {
        imu.shared.update_extra_buttons(held);
    }
    let now = now_us();
    let sent: Vec<u32> = (0..300)
        .flat_map(|ms| imu.step_extra(now + ms * 1_000))
        .collect();
    assert_eq!(sent, [button::PADDLE2, 0, button::PADDLE2, 0]);

    // Touch cancel generation resets the reader's local DeckTouchTracker cleanly.
    let mut touches = DeckTouchTracker::default();
    let active = [
        DeckPadTouch {
            touching: true,
            x: 0.5,
            y: 0.5,
            pressure: 1.0,
        },
        DeckPadTouch::default(),
    ];
    let _ = touches.update(active, true);
    assert_ne!(touches.active_mask(), 0);
    let mut last_gen = imu.shared.touch_cancel_gen.load(Ordering::Acquire);
    imu.shared.touch_cancel_gen.fetch_add(1, Ordering::AcqRel);
    assert!(imu.shared.sync_touch_cancel(&mut last_gen, &mut touches));
    assert_eq!(touches.active_mask(), 0);
    assert!(!imu.shared.sync_touch_cancel(&mut last_gen, &mut touches));
}

#[test]
fn every_button_of_the_deck_explains_its_own_on_steams_gamepad() {
    let own = |low: u32, triggers: [u16; 2]| {
        let mut packet = full_deck_packet(low, 0, (0, 0, 0), (0, 0, 0), [0; 3], [0; 3]);
        packet[44..46].copy_from_slice(&triggers[0].to_le_bytes());
        packet[46..48].copy_from_slice(&triggers[1].to_le_bytes());
        parse_deck_hid_report(&packet).unwrap().own_buttons
    };
    // The low button word in the order of its bits (`rust/core/input-policy/src/steam_deck.rs`).
    for (deck, sdl) in [
        (0x4, SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER),
        (0x8, SDL_GAMEPAD_BUTTON_LEFT_SHOULDER),
        (0x10, SDL_GAMEPAD_BUTTON_NORTH),
        (0x20, SDL_GAMEPAD_BUTTON_EAST),
        (0x40, SDL_GAMEPAD_BUTTON_WEST),
        (0x80, SDL_GAMEPAD_BUTTON_SOUTH),
        (0x100, SDL_GAMEPAD_BUTTON_DPAD_UP),
        (0x200, SDL_GAMEPAD_BUTTON_DPAD_RIGHT),
        (0x400, SDL_GAMEPAD_BUTTON_DPAD_LEFT),
        (0x800, SDL_GAMEPAD_BUTTON_DPAD_DOWN),
        (0x1000, SDL_GAMEPAD_BUTTON_BACK),
        (0x2000, SDL_GAMEPAD_BUTTON_GUIDE),
        (0x4000, SDL_GAMEPAD_BUTTON_START),
        (0x40_0000, SDL_GAMEPAD_BUTTON_LEFT_STICK),
        (0x400_0000, SDL_GAMEPAD_BUTTON_RIGHT_STICK),
    ] {
        assert_eq!(own(deck, [0, 0]), 1 << sdl.0, "{deck:#x}");
    }
    assert_eq!(own(0, [32767, 0]), grips::LEFT_TRIGGER);
    assert_eq!(own(0, [0, 32767]), grips::RIGHT_TRIGGER);
    assert_eq!(
        own(0x8000 | 0x1_0000, [0, 0]),
        0,
        "the grips are not among them"
    );
}

#[test]
fn a_grip_steam_maps_to_a_button_reaches_the_pc_only_as_that_button() {
    let imu = DeckImu::new(PathBuf::from("test-deck-hidraw"));
    imu.shared.sending.store(true, Ordering::Release);
    imu.shared.host_requested.store(true, Ordering::Release);
    let wakes = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let wakes_cb = Arc::clone(&wakes);
    imu.set_waker(Arc::new(move || {
        wakes_cb.fetch_add(1, Ordering::AcqRel);
    }));
    let (mut ag, mut gg) = (RateGate::default(), RateGate::default());
    let mut touches = DeckTouchTracker::default();
    let mut report = |low: u32, high: u32, at: u64| {
        let packet = full_deck_packet(low, high, (0, 0, 0), (0, 0, 0), [0; 3], [0; 3]);
        imu.shared
            .prepare_hid(&packet, at, &mut ag, &mut gg, &mut touches);
    };
    let south = SDL_GAMEPAD_BUTTON_SOUTH.0 as u8;
    // SAFETY: a plain clock read.
    let ticks = || unsafe { SDL_GetTicksNS() };

    // L4 with A in Steam's layout: the PC gets Steam's A and never the grip.
    let now = now_us();
    report(0, DECK_BTN_H_L4, now);
    assert!(imu.step_extra(now).is_empty());
    assert_ne!(
        imu.shared.grips_due_us.load(Ordering::Acquire),
        0,
        "the grip waits for Steam"
    );
    imu.steam_button(south, true, ticks());
    assert!(imu.step_extra(now_us()).is_empty());
    assert!(imu.step_extra(now + 60_000).is_empty());
    assert_eq!(imu.extra_buttons(), 0);
    report(0, 0, now_us());
    imu.steam_button(south, false, ticks());
    assert!(imu.step_extra(now_us()).is_empty());

    // R4 without a button there, while A is pressed on the Deck itself: the PC gets the grip,
    // and the reader wakes the main loop when it is due.
    let now = now_us();
    report(0x80, DECK_BTN_H_R4, now);
    imu.steam_button(south, true, ticks());
    assert!(imu.step_extra(now_us()).is_empty());
    let before = wakes.load(Ordering::Acquire);
    let due = now_us() + grips::HOLD_US;
    report(0x80, DECK_BTN_H_R4, due);
    assert_eq!(wakes.load(Ordering::Acquire), before + 1);
    assert_eq!(imu.step_extra(due), vec![button::PADDLE1]);

    // Pausing lets go of it.
    imu.set_sending(false);
    assert_eq!(imu.extra_buttons(), 0);
}

/// The right trackpad's click or a grip that went down between the last look and the menu's close.
#[test]
fn what_is_held_on_the_deck_as_a_menu_closes_waits_until_it_is_let_go() {
    let imu = DeckImu::new(PathBuf::from("test-deck-hidraw"));
    imu.shared.host_requested.store(true, Ordering::Release);
    let (mut ag, mut gg) = (RateGate::default(), RateGate::default());
    let mut touches = DeckTouchTracker::default();
    let mut report = |low: u32, high: u32| {
        let packet = full_deck_packet(low, high, (0, 0, 0), (0, 0, 0), [0; 3], [0; 3]);
        imu.shared
            .prepare_hid(&packet, now_us(), &mut ag, &mut gg, &mut touches);
    };
    let later = || now_us() + 2 * grips::HOLD_US;
    imu.set_sending(false);
    std::thread::sleep(Duration::from_millis(1));
    report(DECK_BTN_L_RIGHT_PAD_CLICK, DECK_BTN_H_L4);
    std::thread::sleep(Duration::from_millis(1));
    imu.resume(0, [0; 6]);
    imu.set_sending(true);
    report(DECK_BTN_L_RIGHT_PAD_CLICK, DECK_BTN_H_L4);
    assert!(imu.step_extra(now_us()).is_empty());
    assert!(imu.step_extra(later()).is_empty());
    report(0, 0);
    assert!(imu.step_extra(later()).is_empty());

    std::thread::sleep(Duration::from_millis(1));
    report(DECK_BTN_L_RIGHT_PAD_CLICK, DECK_BTN_H_L4);
    assert_eq!(imu.step_extra(now_us()), [button::TOUCHPAD]);
    assert_eq!(
        imu.step_extra(later()),
        [button::TOUCHPAD | button::PADDLE2]
    );
}

#[test]
fn send_hid_if_current_drops_stale_touches_after_cancel_bump() {
    let shared = DeckImuShared::default();
    shared.sending.store(true, Ordering::Release);
    let gen_before = shared.touch_cancel_gen.load(Ordering::Acquire);
    shared.touch_cancel_gen.fetch_add(1, Ordering::AcqRel);
    let mut queue = InputQueue::new(&nightjar_core::control::HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: 0x03,
        ..Default::default()
    });
    let hid = ReadyHid {
        sent_as: 0,
        accel: Some([0.0, 9.8, 0.0]),
        gyro: None,
        touches: [
            Some(DeckTouchEvent {
                event: touch_event::DOWN,
                touchpad: 0,
                x: 0.5,
                y: 0.5,
                pressure: 1.0,
            }),
            None,
        ],
    };
    let before = queue.len();
    assert!(!shared.send_hid_if_current(&mut queue, gen_before, hid, 1));
    assert_eq!(shared.active_touches.load(Ordering::Acquire), 0);
    // Only the accel motion packet should be queued (no stale touch DOWN after CANCEL).
    assert_eq!(queue.len(), before + 1);
}

/// The menu opens between reading a report and sending it: the zero that ended the turn stays the
/// last word, while a finger's lift still goes.
#[test]
fn a_report_read_before_a_pause_does_not_turn_the_view_again() {
    let shared = DeckImuShared::default();
    let current = shared.touch_cancel_gen.load(Ordering::Acquire);
    let mut queue = InputQueue::new(&nightjar_core::control::HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: 0x03,
        ..Default::default()
    });
    let hid = |touches| ReadyHid {
        sent_as: 0,
        accel: Some([0.0, 9.8, 0.0]),
        gyro: Some([0.0, 90.0, 0.0]),
        touches,
    };
    let before = queue.len();
    shared.send_hid_if_current(&mut queue, current, hid([None, None]), 0);
    assert_eq!(queue.len(), before);
    let up = DeckTouchEvent {
        event: touch_event::UP,
        touchpad: 0,
        x: 0.5,
        y: 0.5,
        pressure: 0.0,
    };
    shared.send_hid_if_current(&mut queue, current, hid([Some(up), None]), 0);
    assert_eq!(queue.len(), before + 1);

    shared.sending.store(true, Ordering::Release);
    shared.send_hid_if_current(&mut queue, current, hid([None, None]), 0);
    assert_eq!(queue.len(), before + 3);
}

/// nightjar#351: Steam Input switches the sensor off while its gyro behavior is None. The reports
/// keep coming with zeros, and nothing told the player why motion did not work.
#[test]
fn a_switched_off_motion_sensor_is_told_after_three_seconds_of_zeros_that_the_pc_wanted() {
    let shared = DeckImuShared::default();
    shared.sending.store(true, Ordering::Release);
    shared.host_requested.store(true, Ordering::Release);
    let (mut ag, mut gg) = (RateGate::default(), RateGate::default());
    let mut touches = DeckTouchTracker::default();
    let mut feed = |report: &[u8], from_ms: u64, to_ms: u64| {
        for ms in (from_ms..to_ms).step_by(4) {
            let _ = shared.prepare_hid(report, ms * 1000, &mut ag, &mut gg, &mut touches);
        }
        shared.motion_off.swap(false, Ordering::AcqRel)
    };
    let off = deck_packet([0; 3], [0; 3]);
    // A Deck lying still turns at zero, but its accelerometer still feels gravity.
    let still = deck_packet([0, 0, 16384], [0; 3]);

    assert!(!feed(&off, 0, 10_000), "no game asked for motion");
    shared.gyro_rate_hz.store(250, Ordering::Release);
    assert!(!feed(&still, 10_000, 20_000));
    assert!(!feed(&off, 20_000, 22_900), "Steam may be switching it on");
    assert!(!feed(&still, 22_900, 23_000));
    assert!(!feed(&off, 23_000, 25_900), "counted from the last value");
    assert!(feed(&off, 25_900, 26_100));

    // While the controller belongs to Nightjar's menu nothing is judged.
    shared.sending.store(false, Ordering::Release);
    assert!(!feed(&off, 26_100, 40_000));
}

#[test]
fn a_reader_that_lost_its_device_waits_before_discovering_it_again() {
    let mut imu = DeckImu::new(PathBuf::from("old-hidraw"));
    imu.worker = Some(std::thread::spawn(|| {}));
    let now = Instant::now();
    for frame in 0..600 {
        assert!(!imu.reader_due(now + Duration::from_micros(frame * 8333)));
    }
    assert!(imu.device_path.is_none());
    assert!(imu.reader_due(now + DECK_IMU_PROBE_BACKOFF));
    imu.retry_at = Some(now + DECK_IMU_PROBE_BACKOFF);
    imu.stop();
    assert!(imu.reader_due(now), "a new stream starts immediately");
}

/// A game remaps one back grip of the Deck and nothing else does: its stream alone starts the
/// Deck's own reader, whose reports reach the PC as the remapped button. On Linux the reports come
/// through the calls that read the real hidraw node, here a named pipe in its place.
#[test]
fn a_games_grip_remap_reads_the_deck_only_for_its_stream() {
    use crate::controller_layers::{ControlLayer, MappingLayers};
    use nightjar_policy::controller::map_layers::Target;
    const PADDLE4: usize = 19;
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Steam Virtual Gamepad".as_ptr();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        let read = |pads: &mut Gamepads| {
            pads.deck_imu_probe.reset();
            pads.refresh_deck_imu_with(Instant::now(), || Some(PathBuf::from("test-deck-hidraw")));
            pads.pads[0].has_deck_imu()
        };
        assert!(!read(&mut pads), "nothing is remapped");

        let mut layer = ControlLayer::default();
        layer.set_button(PADDLE4, Some(Target::To(i64::from(button::X))));
        let game = std::collections::BTreeMap::from([(pads.pads[0].key.clone(), layer)]);
        pads.set_layers(MappingLayers {
            game,
            ..Default::default()
        });
        assert!(read(&mut pads), "the game's remap needs the grips");
        pads.set_deck_imu_sending(true);
        {
            let imu = pads.pads[0].deck_imu.as_ref().unwrap();
            assert!(imu.wants_reader());
            let (mut ag, mut gg) = (RateGate::default(), RateGate::default());
            let mut touches = DeckTouchTracker::default();
            // After the pause every reader starts with, which a grip held before does not outlast.
            let now = now_us() + 1_000;
            let low = DECK_BTN_L_L5 | DECK_BTN_L_R5 | DECK_BTN_L_RIGHT_PAD_CLICK;
            let high = DECK_BTN_H_L4 | DECK_BTN_H_R4;
            let packet = full_deck_packet(low, high, (0, 0, 0), (0, 0, 0), [0; 3], [0; 3]);
            for report in deck_reports(&packet) {
                imu.shared
                    .prepare_hid(&report, now, &mut ag, &mut gg, &mut touches);
            }
            let states = imu.step_extra(now_us() + 1_000 + grips::HOLD_US);
            assert_eq!(states, [button::PADDLE4], "no other grip, no trackpad");
            let sent = pads.pads[0].report_with_extra(states[0]).buttons;
            assert_eq!(sent, button::X);
        }

        pads.set_layers(MappingLayers::default());
        assert!(!pads.pads[0].has_deck_imu(), "the stream's end stops it");
        assert!(!read(&mut pads));

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

#[cfg(not(target_os = "linux"))]
fn deck_reports(packet: &[u8]) -> Vec<Vec<u8>> {
    vec![packet.to_vec()]
}

/// `packet` as the reader's own open, poll and read hand it over.
#[cfg(target_os = "linux")]
fn deck_reports(packet: &[u8]) -> Vec<Vec<u8>> {
    use std::io::Write as _;
    use std::os::unix::ffi::OsStrExt as _;
    let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
        "nightjar-deck-{}-{}",
        std::process::id(),
        now_us()
    ));
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `name` is NUL-terminated.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let fd = open_readonly(&path).expect("opens without a writer, as it never blocks");
    let mut deck = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    let (mut buf, mut reports) = ([0u8; 128], Vec::new());
    let mut take = |reports: &mut Vec<Vec<u8>>| {
        poll_and_drain(&fd, 0, &mut buf, |report| {
            reports.push(report.to_vec());
            false
        })
    };
    assert_eq!(take(&mut reports), Some(false), "nothing to read yet");
    deck.write_all(packet).unwrap();
    assert_eq!(take(&mut reports), Some(false));
    drop(deck);
    assert_eq!(take(&mut reports), None, "the Deck went away");
    std::fs::remove_file(&path).unwrap();
    reports
}
