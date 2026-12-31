//! Tests for Windows swapchain colorspace selection, stream sleep pacing, and adaptive controller polling.

use super::*;

#[test]
fn a_pc_added_by_address_is_paired_once_it_answers() {
    use hosts::Reach::{Offline, Online, Unknown};
    let step = |pc, busy, free, late| added_step(pc, false, busy, free, late);
    // Asked, then answered.
    assert_eq!(
        step(Some((Unknown, false)), true, true, false),
        AddedStep::Wait
    );
    assert_eq!(
        step(Some((Online, false)), false, true, false),
        AddedStep::Pair
    );
    // The PC forgot this device: it reads as paired until it answers.
    assert_eq!(
        step(Some((Online, true)), true, true, false),
        AddedStep::Wait
    );
    // One already in the list keeps its old state until this check is over.
    assert_eq!(
        step(Some((Offline, false)), true, true, false),
        AddedStep::Wait
    );
    assert_eq!(
        step(Some((Online, false)), true, true, false),
        AddedStep::Wait
    );
    assert_eq!(
        step(Some((Offline, false)), false, true, false),
        if cfg!(target_vendor = "apple") {
            AddedStep::Wait
        } else {
            AddedStep::NoAnswer
        }
    );
    assert_eq!(
        step(Some((Unknown, false)), true, true, true),
        AddedStep::NoAnswer
    );
    // Added again because it is away: the player learns that it did not answer.
    assert_eq!(
        step(Some((Offline, true)), true, true, false),
        AddedStep::Wait
    );
    assert_eq!(
        step(Some((Offline, true)), false, true, true),
        AddedStep::NoAnswer
    );
    // Paired already, removed again, or the player opened something else meanwhile.
    assert_eq!(
        step(Some((Online, true)), false, true, false),
        AddedStep::Done
    );
    assert_eq!(step(None, false, true, false), AddedStep::Done);
    assert_eq!(
        step(Some((Online, false)), false, false, false),
        AddedStep::Done
    );
    // A new certificate where the PC was: its card stays away until it is paired again.
    let renewed = |busy, free| added_step(Some((Offline, false)), true, busy, free, false);
    assert_eq!(renewed(true, true), AddedStep::Wait);
    assert_eq!(renewed(false, true), AddedStep::Pair);
    assert_eq!(renewed(false, false), AddedStep::Done);
}

/// Without Local Network access an iPhone or iPad reaches no address and says nothing of it.
#[test]
fn a_silent_address_names_the_iphones_permission_until_a_pc_answered() {
    use nightjar_desktop_config::failure_text::{added_pc_silent_text, no_pc_there_text};
    let text = added_pc_silent_text(true, false);
    assert!(text.starts_with(no_pc_there_text()), "{text}");
    assert!(text.contains("Local Network"), "{text}");
    assert_eq!(added_pc_silent_text(true, true), no_pc_there_text());
    assert_eq!(added_pc_silent_text(false, false), no_pc_there_text());
}

/// The toast and the card beside it name the same cause.
#[test]
fn an_added_address_where_another_pc_answers_is_not_called_silent() {
    use nightjar_desktop_config::failure_text::{added_pc_silent_text, no_pc_there_text};
    for ios in [false, true] {
        assert_eq!(
            no_answer_text(Some(hosts::ANOTHER_PC_ANSWERS), ios, false),
            tr(hosts::ANOTHER_PC_ANSWERS)
        );
        assert_eq!(
            no_answer_text(Some("The PC did not answer."), ios, false),
            added_pc_silent_text(ios, false)
        );
    }
    assert_eq!(no_answer_text(None, false, false), no_pc_there_text());
}

#[test]
fn a_manual_pc_recheck_uses_the_answer_even_when_the_worker_beats_the_next_frame() {
    let mut hosts = Hosts::without_discovery(
        vec![config::HostRecord {
            address: "192.0.2.7".into(),
            manual: true,
            ..Default::default()
        }],
        Arc::new(|| {}),
    );
    let id = hosts.list[0].id;
    hosts.list[0].reach = hosts::Reach::Offline;
    let mut launcher = Launcher::new(
        Default::default(),
        Default::default(),
        Default::default(),
        nightjar_desktop_ui::stream_types::Display {
            width: 1280,
            height: 720,
            refresh_hz: 60.,
            refresh_reported: true,
        },
    );
    launcher.go(Screen::Hosts);
    assert!(!command::refresh_pc(&mut hosts, &mut launcher, id + 1));
    hosts::tests::with_reserved_check(&mut hosts, id, |hosts| {
        assert!(command::refresh_pc(hosts, &mut launcher, id));
        assert!(
            !command::refresh_pc(hosts, &mut launcher, id),
            "no duplicate while checking"
        );
    });
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let hosts = hosts.ui_view();
    let pads = Gamepads::default().view();
    let mut announced = false;
    for frame in 0..4 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280., 720.),
            )),
            time: Some(frame as f64 * 0.1),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let _ = launcher.ui(
                ui,
                View {
                    hosts: &hosts,
                    pads: &pads,
                    connecting: None,
                    waking: None,
                },
            );
        });
        output.textures_delta.clear();
        announced |= output
            .platform_output
            .accesskit_update
            .as_ref()
            .is_some_and(|tree| {
                tree.nodes.iter().any(|(_, n)| {
                    n.live() == Some(egui::accesskit::Live::Polite)
                        && n.value() == Some("192.0.2.7 is still offline.")
                })
            });
    }
    assert!(announced);
}

#[test]
fn only_hdr_turned_on_by_hand_switches_the_screen() {
    let by_hand = config::Settings {
        hdr: true,
        ..Default::default()
    };
    assert!(win_renderer::may_switch_screen_hdr(&by_hand, false));
    assert!(
        !win_renderer::may_switch_screen_hdr(&by_hand, true),
        "Auto, and HDR turned on before 8.0.2, which the settings cannot tell apart"
    );
    let kept = config::Settings {
        hdr_screen_switch: false,
        ..by_hand
    };
    assert!(!win_renderer::may_switch_screen_hdr(&kept, false));
    assert!(
        !win_renderer::may_switch_screen_hdr(&Default::default(), false),
        "SDR"
    );
}

#[test]
fn a_refused_screen_starts_no_hdr_stream_while_it_goes_back() {
    assert!(win_renderer::start_takes_hdr(false, true));
    assert!(!win_renderer::start_takes_hdr(false, false));
    assert!(!win_renderer::start_takes_hdr(true, true));
}

#[test]
fn a_refused_hdr_start_says_its_reason_first() {
    let shown =
        |failure| launch::refusal_text("HDR output unavailable", "On battery. Plug in.", failure);
    assert_eq!(
        shown(ui::Failure::NoHdr),
        "On battery. Plug in.\n\nHDR output unavailable"
    );
    assert_eq!(
        shown(ui::Failure::Start),
        "HDR output unavailable\n\nOn battery. Plug in."
    );
}

#[test]
fn windows_only_uses_scrgb_swapchain_for_hdr_10bit_sdr_and_ai_on_hdr_display() {
    let default = config::Settings::default();
    // PyroWave, 4:4:4 and shader upscaling in 8-bit SDR stay on 8-bit BGRA.
    let sdr_shaders = config::Settings {
        codec: config::CodecPreference::PyroWave,
        prefer_yuv444: true,
        ..default.clone()
    };
    let ai = config::Settings {
        upscaling: config::Upscaling::Ai,
        ..default.clone()
    };
    let sdr10 = config::Settings {
        sdr_10bit: true,
        ..default.clone()
    };
    for display_hdr in [false, true] {
        assert!(
            !windows_needs_linear(&default, display_hdr),
            "default SDR stream uses 8-bit BGRA swapchain"
        );
        for upscaling in [
            config::Upscaling::Bilinear,
            config::Upscaling::Fsr1,
            config::Upscaling::Sgsr1,
        ] {
            assert!(!windows_needs_linear(
                &config::Settings {
                    upscaling,
                    ..sdr_shaders.clone()
                },
                display_hdr
            ));
        }
    }
    // An HDR stream follows the window's HDR, whatever it asks for beside it. The display's state is
    // the one from Nightjar's start: HDR switched on since must give scRGB, or every HDR stream
    // would be refused until Nightjar restarts, and HDR switched off since must not.
    for (sdr_10bit, upscaling) in [
        (false, config::Upscaling::Bilinear),
        (true, config::Upscaling::Bilinear),
        (false, config::Upscaling::Ai),
    ] {
        let hdr = config::Settings {
            hdr: true,
            sdr_10bit,
            upscaling,
            ..default.clone()
        };
        for window_hdr in [false, true] {
            for display_hdr in [false, true] {
                assert_eq!(
                    win_renderer::windows_needs_linear_with(&hdr, window_hdr, display_hdr, false),
                    window_hdr,
                    "10-bit SDR {sdr_10bit}, {upscaling:?}, display {display_hdr}"
                );
            }
        }
    }
    // AI enhancement, 10-bit SDR and the calibration page go by the display as it is now.
    for (case, window_hdr, monitor_hdr, scrgb) in [
        (
            "HDR off, or switched off since the start",
            false,
            false,
            false,
        ),
        ("HDR on, or switched on since the start", true, true, true),
        (
            "moved from an HDR display to an SDR one",
            true,
            false,
            false,
        ),
        (
            "moved from an SDR display to an HDR one",
            false,
            true,
            false,
        ),
    ] {
        let display_hdr = win_renderer::windows_display_hdr(window_hdr, || monitor_hdr);
        assert_eq!(display_hdr, scrgb, "calibration: {case}");
        for hybrid in [false, true] {
            let sdr10_scrgb =
                win_renderer::windows_sdr10_uses_scrgb(display_hdr, hybrid && !display_hdr, None);
            for asked in [&ai, &sdr10] {
                assert_eq!(
                    win_renderer::windows_needs_linear_with(
                        asked,
                        window_hdr,
                        display_hdr,
                        sdr10_scrgb
                    ),
                    scrgb,
                    "{:?}, 10-bit SDR {}: {case}",
                    asked.upscaling,
                    asked.sdr_10bit
                );
            }
        }
    }
    // 10-bit SDR stays on 8-bit BGRA (dithered) when Windows HDR is off, and uses scRGB only on
    // HDR-active displays without hybrid Optimus mismatch.
    assert!(!windows_needs_linear(&sdr10, false));
    assert!(windows_needs_linear(&sdr10, true));
    assert!(!win_renderer::windows_sdr10_uses_scrgb(false, false, None));
    assert!(!win_renderer::windows_sdr10_uses_scrgb(true, true, None));
    assert!(win_renderer::windows_sdr10_uses_scrgb(true, false, None));
    assert!(win_renderer::windows_sdr10_uses_scrgb(
        false,
        true,
        Some("1")
    ));
    assert!(!win_renderer::windows_sdr10_uses_scrgb(
        true,
        false,
        Some("0")
    ));
    assert!(!win_renderer::windows_needs_linear_with(
        &sdr10, true, true, false
    ));
    assert_eq!(
        win_renderer::WINDOWS_SDR10_SCRGB_ENV,
        "NIGHTJAR_WINDOWS_SDR10_SCRGB"
    );
    // RTX Video HDR needs the linear swapchain, only where the display shows HDR.
    assert!(windows_needs_linear(&ai, true));
    assert!(!windows_needs_linear(&ai, false));
}

#[test]
fn passive_controller_events_use_the_time_left_before_the_next_picture() {
    let start = Instant::now();
    let after_poll = start + Duration::from_micros(800);
    let remaining = |wait, repeat, repaint| {
        stream_deadline(start, after_poll, wait, repeat, repaint)
            .saturating_duration_since(after_poll)
    };
    let frame = Duration::from_micros(1200);
    assert_eq!(remaining(frame, None, None), Duration::from_micros(400));
    assert_eq!(
        remaining(Duration::from_micros(700), None, None),
        Duration::ZERO
    );
    // The repeat uses the same clock as the picture, with a 1 ms allowance.
    assert_eq!(
        remaining(frame, Some(Duration::ZERO), None),
        Duration::from_micros(200)
    );
    // The menu asks for the repaint after polling, with no time to subtract again.
    let repaint = Duration::from_micros(300);
    assert_eq!(remaining(frame, None, Some(repaint)), repaint);
}

/// A plain sleep before the picture held a key, a click or a move for up to 1.5 ms. What the wait
/// leaves to the main loop is read right after it, before the picture is drawn.
#[test]
fn the_last_wait_before_a_picture_lends_the_input() {
    let source = include_str!("../app.rs");
    let body = &source[source.find("fn wait_stream_events(").unwrap()..];
    let arm = &body[body.find("StreamSleep::DelayNs(ns) =>").unwrap()..];
    let lends = arm
        .find("streaming.delay_lending(self.window, ns)")
        .unwrap();
    let plain = arm.find("None => SDL_DelayNS(ns)").unwrap();
    let ends = arm.find("if Instant::now() >= deadline").unwrap();
    assert!(lends < plain && plain < ends);
    assert_eq!(body.matches("SDL_DelayNS(").count(), 1, "without a stream");
    assert!(arm[ends..].contains("while self.next_stream_event(&mut event, 0)"));
}

#[test]
fn stream_sleep_avoids_busy_spin() {
    // Sub-1.5 ms pacing tail uses kernel timer SDL_DelayNS, clamped to an earlier pad_wait deadline.
    assert_eq!(
        stream_sleep(Duration::from_micros(800), None),
        StreamSleep::DelayNs(800_000)
    );
    assert_eq!(
        stream_sleep(
            Duration::from_micros(1_200),
            Some(Duration::from_micros(400))
        ),
        StreamSleep::DelayNs(400_000)
    );
    assert_eq!(
        stream_sleep(
            Duration::from_micros(1_200),
            Some(Duration::from_micros(2_000))
        ),
        StreamSleep::DelayNs(1_200_000)
    );
    assert_eq!(
        stream_sleep(Duration::from_nanos(200), None),
        StreamSleep::DelayNs(1_000),
        "positive sub-us clamped to 1 us"
    );
    // Longer waits use SDL_WaitEventTimeout, waking 1 ms early for frames or at exact pad cadence.
    assert_eq!(
        stream_sleep(Duration::from_millis(8), None),
        StreamSleep::EventTimeoutMs(7)
    );
    assert_eq!(
        stream_sleep(Duration::from_millis(8), Some(Duration::from_millis(2))),
        StreamSleep::EventTimeoutMs(2)
    );
    assert_eq!(
        stream_sleep(Duration::from_millis(8), Some(Duration::from_millis(16))),
        StreamSleep::EventTimeoutMs(7)
    );
}

#[test]
fn background_controller_polling_follows_the_stream_override() {
    for enabled in [true, false] {
        let main = config::Settings {
            background_controllers: !enabled,
            ..Default::default()
        };
        let mut own = config::Overrides::default();
        own.set("background_controllers", Some(enabled.into()));
        let stream = own.apply(&main);
        assert!(controller_focus_allows(&stream, true));
        assert_eq!(controller_focus_allows(&stream, false), enabled);
        assert_eq!(controller_focus_allows(&main, false), !enabled);
    }
}

#[test]
fn pad_poll_follows_a_controller_on_the_other_side_alone() {
    let now = Instant::now();
    let mut poll = PadPoll::default();
    let (active, last) = PadPoll::for_sides((false, 0), Some((true, 123)));
    poll.sync_direct(last, now);
    assert_eq!(
        poll.interval(now, true, true, active, true),
        PadPoll::STREAM_ACTIVE_INTERVAL
    );
    assert_eq!(
        PadPoll::for_sides((true, 456), Some((true, 123))),
        (true, 456)
    );
    assert_eq!(
        PadPoll::for_sides((false, 0), Some((false, 123))),
        (false, 0)
    );
}

#[test]
fn pad_poll_relaxes_idle_controllers_and_keeps_active_gameplay_fast() {
    let start = Instant::now();
    let mut poll = PadPoll::default();
    // First frame polls immediately so already-plugged pads open right away.
    assert_eq!(
        poll.next_in(start, false, false, false, true),
        Duration::ZERO
    );
    poll.polled(start);
    // No pads open -> 2 s hotplug interval.
    assert_eq!(
        poll.next_in(start, false, false, false, true),
        PadPoll::ENUM_INTERVAL
    );
    // Launcher with a controller open -> 16 ms visible, 250 ms hidden (not SDL's 1 ms).
    assert_eq!(
        poll.next_in(start, true, false, false, true),
        PadPoll::LAUNCHER_INTERVAL
    );
    assert_eq!(
        poll.next_in(start, true, false, false, false),
        PadPoll::LAUNCHER_HIDDEN_INTERVAL
    );
    // Stream with controllers disabled -> 2 s hotplug interval.
    assert_eq!(
        poll.next_in(start, true, true, false, true),
        PadPoll::ENUM_INTERVAL
    );
    // Stream with idle controller -> at most 4 ms.
    assert_eq!(
        PadPoll::STREAM_ACTIVE_INTERVAL,
        Duration::from_millis(1),
        "1000 Hz in use"
    );
    const { assert!(PadPoll::STREAM_IDLE_INTERVAL.as_millis() <= 4) };
    assert_eq!(
        poll.next_in(start, true, true, true, true),
        PadPoll::STREAM_IDLE_INTERVAL
    );
    // Controller input switches immediately to 1 ms active cadence for 1 s.
    poll.note_activity(start);
    assert_eq!(
        poll.next_in(start, true, true, true, true),
        PadPoll::STREAM_ACTIVE_INTERVAL
    );
    // DirectMotion filter activity also refreshes active cadence once per new timestamp.
    let later = start + Duration::from_secs(2);
    assert_eq!(
        poll.interval(later, true, true, true, true),
        PadPoll::STREAM_IDLE_INTERVAL
    );
    poll.sync_direct(42_000, later);
    assert_eq!(
        poll.interval(later, true, true, true, true),
        PadPoll::STREAM_ACTIVE_INTERVAL
    );
}

#[test]
fn ceil_ms_and_stream_sleep_never_truncate_sub_ms_pad_wait_to_zero() {
    assert_eq!(ceil_ms(Duration::ZERO), 0);
    assert_eq!(ceil_ms(Duration::from_nanos(1)), 1);
    assert_eq!(ceil_ms(Duration::from_micros(300)), 1);
    assert_eq!(ceil_ms(Duration::from_millis(1)), 1);
    assert_eq!(ceil_ms(Duration::from_micros(1_500)), 2);
    assert_eq!(ceil_ms(Duration::from_millis(16)), 16);
    assert_eq!(
        launcher_wait_slice_ms(Duration::from_millis(250), Duration::from_micros(200)),
        1,
        "positive sub-ms pad_wait rounds up to 1 ms instead of spinning at 0 ms"
    );
    assert_eq!(
        launcher_wait_slice_ms(Duration::from_millis(5), Duration::from_millis(16)),
        5
    );
    assert_eq!(
        stream_sleep(Duration::from_millis(8), Some(Duration::from_micros(200))),
        StreamSleep::EventTimeoutMs(1)
    );
    assert_eq!(
        stream_sleep(Duration::from_millis(8), Some(Duration::from_micros(1_500))),
        StreamSleep::EventTimeoutMs(2)
    );
}

#[test]
fn gamepad_activity_ignores_stick_jitter_and_passive_sensors() {
    assert!(
        !stream::direct_motion::is_gyro_peak_active(None),
        "accel ignored"
    );
    assert!(
        !stream::direct_motion::is_gyro_peak_active(Some(0.012)),
        "resting gyro ignored"
    );
    assert!(
        stream::direct_motion::is_gyro_peak_active(Some(0.035)),
        "2 deg/s aiming counts"
    );
    let tilted = Some(2.0_f32.to_radians() / 3.0_f32.sqrt());
    assert!(
        stream::direct_motion::is_gyro_peak_active(tilted),
        "2 deg/s over three axes"
    );
    assert!(!stream::direct_motion::is_gyro_peak_active(Some(f32::NAN)));
    assert!(
        stream::direct_motion::is_gyro_peak_active(Some(0.5)),
        "active gyro wakes"
    );

    // SAFETY: zero-initialized SDL_Event is valid plain data.
    let make_event = |kind: SDL_EventType| -> SDL_Event {
        let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
        ev.r#type = kind.0;
        ev
    };
    let mut activity = stream::direct_motion::PadActivity::default();
    assert!(activity.is_active(&make_event(SDL_EVENT_GAMEPAD_BUTTON_DOWN)));
    assert!(activity.is_active(&make_event(SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION)));
    assert!(
        !activity.is_active(&make_event(SDL_EVENT_GAMEPAD_ADDED)),
        "hotplug alone stays at idle cadence"
    );
    let mut threshold_axis = make_event(SDL_EVENT_GAMEPAD_AXIS_MOTION);
    threshold_axis.gaxis.which = SDL_JoystickID(3);
    threshold_axis.gaxis.axis = 1;
    threshold_axis.gaxis.value = 1023;
    assert!(!activity.is_active(&threshold_axis));
    threshold_axis.gaxis.value = 1024;
    assert!(activity.is_active(&threshold_axis));
    for idle_kind in [
        SDL_EVENT_GAMEPAD_SENSOR_UPDATE,
        SDL_EVENT_SENSOR_UPDATE,
        SDL_EVENT_GAMEPAD_UPDATE_COMPLETE,
        SDL_EVENT_GAMEPAD_REMAPPED,
        SDL_EVENT_GAMEPAD_STEAM_HANDLE_UPDATED,
        SDL_EVENT_JOYSTICK_AXIS_MOTION,
        SDL_EVENT_JOYSTICK_BALL_MOTION,
        SDL_EVENT_JOYSTICK_HAT_MOTION,
        SDL_EVENT_JOYSTICK_BUTTON_DOWN,
        SDL_EVENT_JOYSTICK_BUTTON_UP,
        SDL_EVENT_JOYSTICK_ADDED,
        SDL_EVENT_JOYSTICK_REMOVED,
        SDL_EVENT_JOYSTICK_BATTERY_UPDATED,
        SDL_EVENT_JOYSTICK_UPDATE_COMPLETE,
    ] {
        let ev = make_event(idle_kind);
        assert!(
            !launcher_event_wakes_frame(&ev, false, false),
            "idle launcher ignores {}",
            idle_kind.0
        );
        assert!(
            launcher_event_wakes_frame(&ev, true, false),
            "controller test wakes on {}",
            idle_kind.0
        );
    }
    for wake_kind in [
        SDL_EVENT_GAMEPAD_ADDED,
        SDL_EVENT_GAMEPAD_REMOVED,
        SDL_EVENT_GAMEPAD_BUTTON_DOWN,
        SDL_EVENT_GAMEPAD_BUTTON_UP,
        SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN,
    ] {
        assert!(
            launcher_event_wakes_frame(&make_event(wake_kind), false, false),
            "launcher wakes on {}",
            wake_kind.0
        );
    }

    let mut jitter = make_event(SDL_EVENT_GAMEPAD_AXIS_MOTION);
    jitter.gaxis.axis = SDL_GAMEPAD_AXIS_LEFTX.0 as u8;
    jitter.gaxis.value = 300;
    assert!(!launcher_event_wakes_frame(&jitter, false, false));
    jitter.gaxis.value = 16000;
    assert!(!launcher_event_wakes_frame(&jitter, false, false));
    assert!(launcher_event_wakes_frame(&jitter, false, true));
    jitter.gaxis.value = 16001;
    assert!(launcher_event_wakes_frame(&jitter, false, false));
    jitter.gaxis.axis = SDL_GAMEPAD_AXIS_RIGHTX.0 as u8;
    assert!(
        !launcher_event_wakes_frame(&jitter, false, false),
        "right stick does not navigate launcher"
    );

    // Stream wait never breaks out on forwarded high-frequency input (1–8 kHz mouse move, clicks,
    // keys, touch, active gamepad sticks/buttons, gyro); visual overlays/exit wake via needs_redraw.
    for kind in [
        SDL_EVENT_JOYSTICK_UPDATE_COMPLETE,
        SDL_EVENT_GAMEPAD_UPDATE_COMPLETE,
        SDL_EVENT_GAMEPAD_SENSOR_UPDATE,
        SDL_EVENT_GAMEPAD_AXIS_MOTION,
        SDL_EVENT_GAMEPAD_BUTTON_DOWN,
        SDL_EVENT_GAMEPAD_BUTTON_UP,
        SDL_EVENT_MOUSE_MOTION,
        SDL_EVENT_MOUSE_BUTTON_DOWN,
        SDL_EVENT_MOUSE_BUTTON_UP,
        SDL_EVENT_MOUSE_WHEEL,
        SDL_EVENT_KEY_DOWN,
        SDL_EVENT_KEY_UP,
        SDL_EVENT_FINGER_MOTION,
    ] {
        assert!(
            !stream_event_wakes_wait(kind),
            "input event {} must not break stream wait",
            kind.0
        );
    }
    for kind in [
        SDL_EVENT_WINDOW_EXPOSED,
        SDL_EVENT_QUIT,
        SDL_EVENT_CLIPBOARD_UPDATE,
        SDL_EVENT_AUDIO_DEVICE_ADDED,
        SDL_EVENT_RENDER_DEVICE_LOST,
    ] {
        assert!(
            stream_event_wakes_wait(kind),
            "lifecycle/system event {} must wake stream wait",
            kind.0
        );
    }
    assert!(
        !App::stream_wake_after_dispatch(SDL_EVENT_GAMEPAD_BUTTON_DOWN, false, true, false, false),
        "regular gamepad button press must stay asleep on static stream"
    );
    assert!(
        App::stream_wake_after_dispatch(SDL_EVENT_GAMEPAD_BUTTON_DOWN, true, true, false, false),
        "Guide press/hold must wake wait loop so guide_tick_mode shortens wait instead of sleeping 500 ms"
    );

    // PadActivity uses per-axis delta so a resting tilted stick with 1-LSB ADC jitter goes idle.
    let mut activity = stream::direct_motion::PadActivity::default();
    let mut axis = make_event(SDL_EVENT_GAMEPAD_AXIS_MOTION);
    axis.gaxis.which = SDL_JoystickID(7);
    axis.gaxis.axis = 0;
    axis.gaxis.value = 2500;
    assert!(
        activity.is_active(&axis),
        "initial deflection past threshold counts"
    );
    axis.gaxis.value = 2505;
    assert!(
        !activity.is_active(&axis),
        "resting stick ADC jitter does not pin 1000 Hz polling"
    );
}

#[test]
fn effective_launcher_window_mode_honors_windowed_launcher() {
    assert_eq!(
        effective_launcher_window_mode(WindowMode::Borderless, false),
        WindowMode::Borderless
    );
    assert_eq!(
        effective_launcher_window_mode(WindowMode::Fullscreen, false),
        WindowMode::Fullscreen
    );
    assert_eq!(
        effective_launcher_window_mode(WindowMode::Space, false),
        WindowMode::Space
    );
    assert_eq!(
        effective_launcher_window_mode(WindowMode::Borderless, true),
        WindowMode::Windowed
    );
    assert_eq!(
        effective_launcher_window_mode(WindowMode::Fullscreen, true),
        WindowMode::Windowed
    );
    assert_eq!(
        effective_launcher_window_mode(WindowMode::Space, true),
        WindowMode::Windowed
    );
    assert_eq!(
        effective_launcher_window_mode(WindowMode::Windowed, true),
        WindowMode::Windowed
    );
}

#[test]
fn v4l2_incomplete_base_probe_is_one_shot_not_sticky() {
    use nightjar_core::sdp::{VIDEO_FORMAT_AV1_MAIN8, VIDEO_FORMAT_H265};
    let wanted = VIDEO_FORMAT_H265;
    let key = (Hardware::V4l2m2m, wanted, false);
    let failed = stream::color_probe::Base {
        decodable: 0,
        reason: "HEVC: V4L2 M2M: the decoder made no picture of the fixture".into(),
        backends: Vec::new(),
    };
    assert!(!base_probe_sticky(key, &failed));
    let mut cache = Some(CachedBaseProbe {
        key,
        result: failed.clone(),
        sticky: false,
    });
    let mut retried = None;
    // Peeking survives intermediate early returns (e.g. ProbeWork::Packed) on the same launch.
    assert_eq!(peek_base_probe(&cache, key), Some(failed.clone()));
    assert_eq!(
        peek_base_probe(&cache, key),
        Some(failed.clone()),
        "peek preserves non-sticky probe until launch commits"
    );
    consume_non_sticky_base_probe(&mut cache, &mut retried, key);
    assert_eq!(
        peek_base_probe(&cache, key),
        None,
        "next launch re-probes V4L2 after commit"
    );
    assert_eq!(
        retried,
        Some(key),
        "second launch remembers it already retried once"
    );
    assert!(
        base_probe_sticky(key, &failed) || retried == Some(key),
        "a repeated V4L2 failure stays cached"
    );

    let permanent_v4l2 = stream::color_probe::Base {
        decodable: 0,
        reason: "HEVC: V4L2 M2M: no decoder".into(),
        backends: Vec::new(),
    };
    assert!(
        base_probe_sticky(key, &permanent_v4l2),
        "permanent V4L2 failure does not re-probe every launch"
    );

    let auto_with_other_fail = stream::color_probe::Base {
        decodable: VIDEO_FORMAT_H265,
        reason: "AV1: VA-API: no decoder".into(),
        backends: vec![(VIDEO_FORMAT_H265, Hardware::V4l2m2m)],
    };
    assert!(
        base_probe_sticky(
            (
                Hardware::Auto(std::ptr::null_mut(), None),
                wanted | VIDEO_FORMAT_AV1_MAIN8,
                false
            ),
            &auto_with_other_fail
        ),
        "V4L2 decoding another codec does not make an unrelated backend failure non-sticky"
    );

    let passed = stream::color_probe::Base {
        decodable: wanted,
        reason: String::new(),
        backends: vec![(wanted, Hardware::V4l2m2m)],
    };
    assert!(base_probe_sticky(key, &passed));
    let mut sticky_cache = Some(CachedBaseProbe {
        key,
        result: passed.clone(),
        sticky: true,
    });
    let mut sticky_retried = None;
    assert_eq!(peek_base_probe(&sticky_cache, key), Some(passed.clone()));
    consume_non_sticky_base_probe(&mut sticky_cache, &mut sticky_retried, key);
    assert_eq!(
        peek_base_probe(&sticky_cache, key),
        Some(passed),
        "full pass stays cached"
    );
    assert_eq!(sticky_retried, None);

    let non_v4l2_key = (Hardware::Vaapi, VIDEO_FORMAT_AV1_MAIN8, false);
    let non_v4l2_fail = stream::color_probe::Base {
        decodable: 0,
        reason: "AV1: VA-API: no decoder".into(),
        backends: Vec::new(),
    };
    assert!(base_probe_sticky(non_v4l2_key, &non_v4l2_fail));
}

#[test]
fn pyrowave_probe_error_logs_once_per_distinct_reason() {
    let mut last = None;
    assert!(startup::should_log_pyrowave_probe_error(
        &mut last,
        false,
        "no Vulkan queue"
    ));
    assert!(!startup::should_log_pyrowave_probe_error(
        &mut last,
        false,
        "no Vulkan queue"
    ));
    assert!(startup::should_log_pyrowave_probe_error(
        &mut last,
        true,
        "no Vulkan queue"
    ));
    assert!(startup::should_log_pyrowave_probe_error(
        &mut last,
        true,
        "shader compile failed"
    ));
}

#[test]
fn amd_decode_note_formats_enabled_and_disabled_for_logfile() {
    use config::AmdLowLatencyDecode::{Automatic, Off, On};
    let enabled = startup::amd_decode_note(Automatic, None, false, Some("mem"), None, Some("dcc"));
    assert!(enabled.contains("AMD_DEBUG=") && enabled.contains("RADV_PERFTEST="));
    assert!(enabled.contains("lowlatencydec") && enabled.contains("no system battery"));
    let battery_skipped =
        startup::amd_decode_note(Automatic, None, true, Some("mem"), None, Some("dcc"));
    assert!(battery_skipped.contains("system battery present"));
    let forced_on = startup::amd_decode_note(On, None, true, Some("mem"), None, Some("dcc"));
    assert!(forced_on.contains("enabled in settings") && forced_on.contains("lowlatencydec"));
    let forced_off = startup::amd_decode_note(Off, None, false, Some("mem"), None, Some("dcc"));
    assert!(forced_off.contains("disabled in settings"));
    let disabled =
        startup::amd_decode_note(On, Some("0"), false, Some("mem"), None, Some("dcc"));
    assert!(disabled.contains("NIGHTJAR_AMD_LOW_LATENCY_DECODE=0"));
}

#[test]
fn saved_amd_low_latency_decode_in_handles_missing_valid_and_malformed_files() {
    use config::AmdLowLatencyDecode::{Automatic, Off, On};
    let root = std::env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("nightjar-saved-amd-decode-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);

    // Missing directory returns Automatic and does not create the directory.
    let missing = root.join("nonexistent");
    assert_eq!(startup::saved_amd_low_latency_decode_in(&missing), Automatic);
    assert!(!missing.exists());

    std::fs::create_dir_all(&root).unwrap();
    let settings = root.join("settings.json");

    std::fs::write(&settings, r#"{"amd_low_latency_decode":"On"}"#).unwrap();
    assert_eq!(startup::saved_amd_low_latency_decode_in(&root), On);

    std::fs::write(&settings, r#"{"amd_low_latency_decode":"Off"}"#).unwrap();
    assert_eq!(startup::saved_amd_low_latency_decode_in(&root), Off);

    std::fs::write(&settings, r#"{"amd_low_latency_decode":"Automatic"}"#).unwrap();
    assert_eq!(startup::saved_amd_low_latency_decode_in(&root), Automatic);

    // Valid setting survives an unknown/invalid sibling field in settings.json.
    std::fs::write(
        &settings,
        r#"{"amd_low_latency_decode":"On","future_setting":"UnknownVariant"}"#,
    )
    .unwrap();
    assert_eq!(startup::saved_amd_low_latency_decode_in(&root), On);

    // Missing field, invalid variant, and malformed JSON all fall back to Automatic.
    std::fs::write(&settings, r#"{}"#).unwrap();
    assert_eq!(startup::saved_amd_low_latency_decode_in(&root), Automatic);

    std::fs::write(&settings, r#"{"amd_low_latency_decode":"Bogus"}"#).unwrap();
    assert_eq!(startup::saved_amd_low_latency_decode_in(&root), Automatic);

    std::fs::write(&settings, r#"{not json"#).unwrap();
    assert_eq!(startup::saved_amd_low_latency_decode_in(&root), Automatic);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reconnect_skips_launcher_window_restore_and_quit_on_exit_waits_for_pending_end() {
    assert!(!session::restores_launcher_window_mode_on_exit(true));
    assert!(session::restores_launcher_window_mode_on_exit(false));

    assert!(
        !launch::cli_stream_settled(false, false, false, true),
        "pending_end keeps --quit-on-exit waiting for host reason"
    );
    assert!(launch::cli_stream_settled(false, false, false, false));
}

#[test]
fn stale_quit_app_target_is_detected_by_recheck_running() {
    use nightjar_policy::console::{Running, recheck_running};
    assert_eq!(recheck_running(Some(10), Some(10)), Running::Same);
    assert_eq!(recheck_running(Some(10), Some(20)), Running::Changed);
    assert_eq!(recheck_running(Some(10), None), Running::Gone);
}

#[test]
fn pending_bitrate_slider_flushes_immediately_when_taken_on_menu_close() {
    use nightjar_desktop_ui::stream_overlay_widgets::{
        bitrate_slider, take_pending_bitrate_slider,
    };
    let ctx = egui::Context::default();
    let mut value = 20_000;
    let mut raw = egui::RawInput::default();
    raw.events.push(egui::Event::Key {
        key: egui::Key::ArrowRight,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let mut out = ctx.run_ui(raw, |ui| {
        let mut s = value;
        ui.horizontal(|ui| {
            // Focus slider or simulate scrubbing by storing pending state; stepping slider directly:
            let _ = bitrate_slider(ui, &mut s, true);
        });
        value = s;
    });
    out.textures_delta.clear();
    // Simulate active scrub committed only after menu closes (before 450 ms).
    ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::unique("bitrate-slider-scrub"),
            nightjar_desktop_ui::stream_overlay_widgets::Scrub {
                changed_at: Some(Instant::now()),
            },
        );
    });
    assert!(take_pending_bitrate_slider(&ctx));
    assert!(!take_pending_bitrate_slider(&ctx), "taking settles it once");
}

#[test]
fn cancelled_preflight_replies_cannot_launch_a_previous_or_reselected_game() {
    let mut read = SelectRead::default();
    assert_eq!(read.target(), None);
    let first = read.begin(41, 7);
    assert_eq!(read.target(), Some((41, 7)));
    read.cancel();
    assert!(!read.answered(first, 41, 7));
    let second = read.begin(41, 7);
    assert!(!read.answered(first, 41, 7));
    assert!(!read.answered(second, 99, 7));
    assert!(!read.answered(second, 41, 8));
    assert_eq!(read.target(), Some((41, 7)));
    assert!(read.answered(second, 41, 7));
    assert!(!read.answered(second, 41, 7), "a reply is used once");
    assert_eq!(read.target(), None);
}

#[test]
fn retry_reads_a_failed_list_only_when_the_same_launch_needs_it() {
    let mut hosts = Hosts::without_discovery(vec![config::HostRecord::default()], Arc::new(|| {}));
    let pc = &mut hosts.list[0];
    let mut info = crate::hosts::tests::stock_info();
    info.current_game = 7;
    pc.info = Some(info);
    pc.apps = Apps::Failed("No reply".into());
    assert!(retry_needs_apps(pc, 7, false, LaunchKind::Stream));
    assert!(retry_needs_apps(pc, 7, false, LaunchKind::SmallInputOnly));
    assert!(
        !retry_needs_apps(pc, 7, true, LaunchKind::Stream),
        "the PC already reports this running session"
    );
    assert!(!retry_needs_apps(pc, 7, true, LaunchKind::JoinRunning));
    assert!(!retry_needs_apps(
        pc,
        0,
        false,
        LaunchKind::AudioOnly(stream::AudioOnly::Microphone)
    ));
    pc.apps = Apps::Loading;
    assert!(!retry_needs_apps(pc, 7, false, LaunchKind::Stream));
    pc.apps = Apps::Loaded(Arc::new(Vec::new()));
    assert!(!retry_needs_apps(pc, 7, false, LaunchKind::Stream));
}

#[test]
fn list_failure_preserves_pairing_blockers_and_translates_the_reason() {
    use nightjar_core::http::Error;
    strings::with_lang(strings::Lang::De, || {
        for error in [Error::NotPaired, Error::CertificateMismatch] {
            let reason = hosts::describe(&error);
            assert_eq!(launch::list_failure(&reason), tr(&reason));
        }
        let reason = "The PC did not answer.";
        let message = launch::list_failure(reason);
        assert!(message.contains(tr(reason)) && !message.contains(reason));
        assert_ne!(message, tr(reason));
    });
}

#[test]
fn unreadable_list_names_removed_pc_or_unready_key() {
    use crate::hosts::Hosts;
    use std::sync::Arc;
    let hosts = Hosts::without_discovery(
        vec![nightjar_desktop_config::config::HostRecord::default()],
        Arc::new(|| {}),
    );
    let id = hosts.list[0].id;
    assert_eq!(
        launch::unreadable_list(&hosts, id),
        crate::strings::tr("This device’s pairing key is not ready yet. Try again in a moment.")
    );
    assert_eq!(
        launch::unreadable_list(&hosts, id + 99),
        crate::strings::tr("This PC is no longer in your list.")
    );
}

#[test]
fn stick_nav_handles_rapid_opposite_flips_multiple_pads_and_unplug() {
    let mut nav = launcher::StickNav::default();
    assert!(!nav.any_held());

    // Deflect left on pad 1 -> engages -1, stays held above release hysteresis.
    assert_eq!(nav.update(1, 0, -30_000), (0, -1));
    assert!(nav.any_held());
    assert_eq!(
        nav.update(1, 0, -15_000),
        (-1, -1),
        "hysteresis holds deflection above 12000"
    );

    // Rapid opposite flip (-30000 -> +30000 without intermediate center) transitions directly to +1.
    assert_eq!(
        nav.update(1, 0, 30_000),
        (-1, 1),
        "opposite flip transitions immediately"
    );
    assert_eq!(nav.update(1, 0, 15_000), (1, 1));
    // Crossing slightly negative below engage threshold releases to 0 instead of keeping +1.
    assert_eq!(nav.update(1, 0, -15_000), (1, 0));
    assert!(!nav.any_held());

    // Independent pads never wedge or block each other.
    assert_eq!(nav.update(1, 1, 28_000), (0, 1));
    assert_eq!(
        nav.update(2, 1, 28_000),
        (0, 1),
        "pad 2 still emits while pad 1 is held"
    );

    // Unplugging a tilted pad removes its held entry cleanly.
    nav.remove_pad(1);
    assert!(nav.any_held(), "pad 2 still held");
    nav.remove_pad(2);
    assert!(!nav.any_held(), "all removed pads cleared");
}

#[test]
fn kms_overlay_leave_and_switch_reset_host_covers_and_launcher_textures() {
    use nightjar_desktop_config::config::Profiles;
    use nightjar_desktop_config::stream_types::Display;
    use std::sync::Arc;

    let mut gui = Gui::new();
    let mut hosts = Hosts::without_discovery(
        vec![config::HostRecord {
            name: "Deck".into(),
            unique_id: "uid".into(),
            ..Default::default()
        }],
        Arc::new(|| {}),
    );
    let mut launcher = Launcher::new(
        config::Settings::default(),
        Profiles::default(),
        shortcuts::Shortcuts::default(),
        Display {
            width: 1280,
            height: 720,
            refresh_hz: 60.0,
            refresh_reported: true,
        },
    );
    let pads = Gamepads::default();
    let mut overlay = StreamOverlay::default();

    let draw_launcher = |gui: &Gui, hosts: &Hosts, launcher: &mut Launcher| {
        let hosts_view = hosts.ui_view();
        let pads_view = pads.view();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let mut out = gui.ctx.run_ui(input, |ui| {
            let _ = launcher.ui(
                ui,
                View {
                    hosts: &hosts_view,
                    pads: &pads_view,
                    connecting: None,
                    waking: None,
                },
            );
        });
        let uploaded: Vec<_> = out.textures_delta.set.keys().copied().collect();
        out.textures_delta.clear();
        uploaded
    };

    // Draw launcher once to populate logo + stage textures, and load a game cover.
    let initial = draw_launcher(&gui, &hosts, &mut launcher);
    assert!(
        !initial.is_empty(),
        "launcher uploads initial stage and logo textures"
    );
    hosts.insert_test_cover(7, &gui.ctx);
    assert!(matches!(
        hosts.list[0].art.get(&7),
        Some(hosts::Art::Ready(_))
    ));
    overlay.curtain_art = hosts.list[0].art.get(&7).cloned();

    // Entering the KMS overlay plane renderer releases textures and switches back cleanly on exit.
    let main_renderer = 0x1000usize as *mut SDL_Renderer;
    let kms_renderer = 0x2000usize as *mut SDL_Renderer;
    let mut gui_overlay = std::ptr::null_mut();
    assert!(switch_overlay_target(
        &mut gui_overlay,
        main_renderer,
        kms_renderer,
        &mut gui,
        &mut overlay
    ));
    assert_eq!(gui_overlay, kms_renderer);
    assert!(overlay.curtain_art.is_none());
    reset_launcher_textures(&mut hosts, &mut launcher, &gui.ctx);
    assert!(!hosts.list[0].art.contains_key(&7));

    // Simulate cover/launcher textures drawn while on the overlay, then leaving via `overlay_back_to_main`.
    hosts.insert_test_cover(7, &gui.ctx);
    let _ = draw_launcher(&gui, &hosts, &mut launcher);
    assert!(overlay_back_to_main(
        &mut gui_overlay,
        &mut gui,
        &mut hosts,
        &mut launcher
    ));
    assert!(gui_overlay.is_null());
    assert!(!hosts.list[0].art.contains_key(&7));
    assert!(
        hosts.has_cover_version(7),
        "cover version stays so launcher reloads from cache"
    );
    let after_leave = draw_launcher(&gui, &hosts, &mut launcher);
    assert!(
        after_leave.iter().any(|id| !initial.contains(id)),
        "launcher allocates fresh logo/stage textures after leaving overlay"
    );

    // Switching back from KMS overlay to main renderer mid-stream also clears covers and launcher textures.
    assert!(switch_overlay_target(
        &mut gui_overlay,
        main_renderer,
        kms_renderer,
        &mut gui,
        &mut overlay
    ));
    hosts.insert_test_cover(7, &gui.ctx);
    assert!(switch_overlay_target(
        &mut gui_overlay,
        main_renderer,
        main_renderer,
        &mut gui,
        &mut overlay
    ));
    assert!(gui_overlay.is_null());
    reset_launcher_textures(&mut hosts, &mut launcher, &gui.ctx);
    assert!(!hosts.list[0].art.contains_key(&7));
    let after_midstream_switch = draw_launcher(&gui, &hosts, &mut launcher);
    assert!(
        after_midstream_switch
            .iter()
            .any(|id| !after_leave.contains(id))
    );
}

#[test]
fn away_wake_outcome_awake_waits_for_online_reach_without_disarming_open_play() {
    use crate::hosts::{Apps, Host, Hosts, Reach};
    use nightjar_desktop_config::config::{HostRecord, OpenGame};
    use nightjar_desktop_ui::open_play::{
        AppsSeen, HostSeen, Run, Seen, SessionSeen, Step, Target,
    };

    let record = HostRecord {
        unique_id: "uid-awake".into(),
        name: "Living Room".into(),
        address: "198.51.100.10".into(),
        mac: Some("aa:bb:cc:dd:ee:ff".into()),
        ..HostRecord::default()
    };
    let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
    let id = hosts.list[0].id;
    hosts.list[0].reach = Reach::Offline;

    let mut run_state = Run::new(Target {
        host: id,
        pc: "Living Room".into(),
        game: OpenGame {
            host: "uid-awake".into(),
            app_id: 7,
            install_id: String::new(),
            title: "Hades".into(),
        },
    });
    let t0 = Instant::now();
    let seen_of = |reach: Reach, waking: bool, countdown: bool, has_dialog: bool| Seen {
        pin_screen: false,
        no_dialog: !has_dialog && !countdown,
        countdown,
        message: has_dialog,
        identity: true,
        host: Some(HostSeen {
            reach,
            wake: ui::WakeAvailability::Ready,
            paired: true,
            apps: AppsSeen::NotLoaded,
            session: SessionSeen::Free,
            reads: None,
        }),
        waking,
        network: true,
        poll: Default::default(),
        busy: false,
        streaming: false,
        left_by_player: false,
    };

    assert_eq!(
        run_state.next(&seen_of(Reach::Offline, false, false, false), t0),
        Step::Count(3)
    );
    let t1 = t0 + Duration::from_secs(4);
    assert_eq!(
        run_state.next(&seen_of(Reach::Offline, false, true, false), t1),
        Step::Begin
    );
    assert_eq!(
        run_state.next(&seen_of(Reach::Offline, false, true, false), t1),
        Step::Wake
    );

    let mut waking = wol::Wakes::default();
    assert!(waking.start(id, t1));
    let run_num = waking.current().unwrap().run;
    let mut away = launch::AwayWakeUi::default();
    away.begin("Contacting your wake relay…".into());
    let mut launcher = ui::Launcher::new(
        Default::default(),
        Default::default(),
        Default::default(),
        nightjar_desktop_ui::stream_types::Display {
            width: 1920,
            height: 1080,
            refresh_hz: 60.0,
            refresh_reported: true,
        },
    );

    // Relay reports Outcome::Awake while poll_one hasn't landed Reach::Online yet.
    let mut ctx = launch::WakeContext {
        hosts: &mut hosts,
        waking: &mut waking,
        away: &mut away,
        launcher: &mut launcher,
    };
    launch::on_wake_relay_done_at(
        &mut ctx,
        id,
        run_num,
        "Living Room",
        hosts::wake_relay::Outcome::Awake,
        &["Relay NUC".into()],
        t1,
    );
    assert!(
        waking.host().is_some(),
        "waking must stay active until host poll confirms Online"
    );
    assert_eq!(
        run_state.next(
            &seen_of(Reach::Offline, waking.host().is_some(), false, false),
            t1
        ),
        Step::Wait,
        "open_play must wait rather than disarming on Outcome::Awake before Reach::Online"
    );

    // Once poll_one sets Reach::Online, wake_step clears waking and OpenPlay advances cleanly.
    hosts.list[0].reach = Reach::Online;
    hosts.list[0].apps = Apps::NotLoaded;
    let mut ctx = launch::WakeContext {
        hosts: &mut hosts,
        waking: &mut waking,
        away: &mut away,
        launcher: &mut launcher,
    };
    launch::wake_step_at(&mut ctx, t1 + Duration::from_millis(250));
    assert!(waking.host().is_none());
    assert!(!away.active);
    let next_step = run_state.next(
        &seen_of(Reach::Online, false, false, false),
        t1 + Duration::from_millis(250),
    );
    assert!(
        !matches!(next_step, Step::Over { .. }),
        "must advance rather than disarm: {next_step:?}"
    );

    // If poll stays offline past WAKE_RELAY_POLL_TIMEOUT, wake_step surfaces Dialog::WakeFailed.
    let mut waking2 = wol::Wakes::default();
    assert!(waking2.start(id, t1));
    let run2 = waking2.current().unwrap().run;
    hosts.list[0].reach = Reach::Offline;
    let mut away2 = launch::AwayWakeUi::default();
    let mut ctx2 = launch::WakeContext {
        hosts: &mut hosts,
        waking: &mut waking2,
        away: &mut away2,
        launcher: &mut launcher,
    };
    launch::on_wake_relay_done_at(
        &mut ctx2,
        id,
        run2,
        "Living Room",
        hosts::wake_relay::Outcome::Awake,
        &["Relay NUC".into()],
        t1,
    );
    launch::wake_step_at(&mut ctx2, t1 + launch::WAKE_RELAY_POLL_TIMEOUT);
    assert!(waking2.host().is_none());
    assert!(matches!(launcher.dialog, ui::Dialog::WakeFailed { host, .. } if host == id));
    let _ = Host::ui_view;
}

#[test]
fn ui_gamepad_navigation_gate_and_trigger_nav_hysteresis() {
    assert!(ui_gamepad_navigation_allowed(false, false));
    assert!(
        !ui_gamepad_navigation_allowed(true, false),
        "CLI --disable-ui-gamepad disables UI nav"
    );
    assert!(
        !ui_gamepad_navigation_allowed(false, true),
        "setting disables UI nav"
    );
    assert!(!ui_gamepad_navigation_allowed(true, true));

    let mut triggers = TriggerNav::default();
    // Below engage threshold does not fire.
    assert!(!triggers.update(1, 0, 15_000));
    // Crossing engage threshold fires exactly once on the rising edge.
    assert!(triggers.update(1, 0, 20_000));
    assert!(!triggers.update(1, 0, 28_000));
    // Staying above release threshold stays held (hysteresis).
    assert!(!triggers.update(1, 0, 10_000));
    assert!(!triggers.update(1, 0, 20_000));
    // Dropping below release threshold resets; next pull fires again.
    assert!(!triggers.update(1, 0, 5_000));
    assert!(triggers.update(1, 0, 18_000));
    // RT (slot 1) on same pad and LT on pad 2 are independent.
    assert!(triggers.update(1, 1, 20_000));
    assert!(triggers.update(2, 0, 20_000));
    triggers.remove_pad(1);
    assert!(triggers.update(1, 0, 20_000));
}

#[test]
fn wake_relay_sync_skips_steady_state_ticks_until_inputs_or_worker_wake() {
    let key = (false, true, Some(0x1234));
    assert!(App::should_sync_wake_relay(true, None, key, false));
    assert!(!App::should_sync_wake_relay(false, Some(key), key, false));
    assert!(
        App::should_sync_wake_relay(true, Some(key), key, false),
        "wake_event marks dirty"
    );
    assert!(App::should_sync_wake_relay(
        false,
        Some((false, false, Some(0x1234))),
        key,
        false
    ));
    assert!(
        App::should_sync_wake_relay(false, Some(key), key, true),
        "busy leave still polls"
    );
}

#[test]
fn join_running_target_resolves_without_loaded_apps_or_reported_running_game() {
    use crate::hosts::{Apps, Hosts};
    use nightjar_desktop_config::config::{HostRecord, Overrides};
    use std::sync::Arc;

    let mut record = HostRecord {
        unique_id: "uid-join".into(),
        name: "PC".into(),
        ..Default::default()
    };
    record.save_app_settings(
        "GAME-UUID",
        77,
        serde_json::from_str::<Overrides>(r#"{"fps":120}"#).expect("valid override json"),
    );
    let mut hosts = Hosts::without_discovery(vec![record], Arc::new(|| {}));
    hosts.list[0].apps = Apps::NotLoaded;
    hosts.list[0].info = None;

    let resolved = launch::join_running_target(&hosts.list[0], 77, Some("GAME-UUID"));
    assert_eq!(resolved.id, 77);
    assert_eq!(resolved.uuid, "GAME-UUID");

    // Non-matching CLI app name is ignored if it does not hold overrides.
    let no_override = launch::join_running_target(&hosts.list[0], 77, Some("Display Name"));
    assert_eq!(no_override.id, 77);
    assert_eq!(no_override.uuid, "");

    // Loaded list wins when the app is listed, preserving HDR capability and metadata.
    let listed = nightjar_core::http::App {
        name: "Listed Game".into(),
        id: 77,
        hdr_supported: true,
        uuid: "GAME-UUID".into(),
        host_index: None,
        art_version: String::new(),
        control: nightjar_core::http::AppControl::None,
        monitor_resume: false,
    };
    hosts.list[0].apps = Apps::Loaded(Arc::new(vec![listed.clone()]));
    assert_eq!(
        launch::join_running_target(&hosts.list[0], 77, Some("GAME-UUID")),
        listed
    );
}

#[test]
fn a_lost_4_4_4_shows_with_connection_warnings_hidden_once_per_stream() {
    let lost = "4:4:4 full color is not available from this PC. Starting without it.";
    let mut plan = launch_plan(config::Settings::default());
    let told = plan.full_color_lost_notice(Some(lost.into()));
    let toast = session::stream_start_toast(
        true,
        Some("Network"),
        Some(lost),
        None,
        true,
        [None, told.as_deref(), None],
    );
    assert_eq!(toast.as_deref(), Some(lost));
    // A reconnect clones the plan.
    assert_eq!(plan.clone().full_color_lost_notice(Some(lost.into())), None);
    // It may also be the first to lose it.
    let mut plan = launch_plan(config::Settings::default());
    assert_eq!(plan.full_color_lost_notice(None), None);
    assert!(plan.full_color_lost_notice(Some(lost.into())).is_some());
}

/// A plan as a launch makes it, for a PC that streams nothing.
pub(super) fn launch_plan(settings: config::Settings) -> LaunchPlan {
    let xml = r#"<?xml version="1.0" encoding="utf-8"?><root status_code="200"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>"#;
    let (pacing, vrr) = stream::present::pacing_for(&settings, true, false);
    LaunchPlan {
        host_id: 1,
        profile_id: None,
        record: Default::default(),
        host_name: "PC".into(),
        info: nightjar_core::http::ServerInfo::parse(xml, 47989).expect("valid xml"),
        native: None,
        listed: true,
        app: nightjar_core::http::App {
            name: "Game".into(),
            id: 1,
            hdr_supported: false,
            uuid: String::new(),
            host_index: None,
            art_version: String::new(),
            control: nightjar_core::http::AppControl::None,
            monitor_resume: false,
        },
        resume: false,
        launch_monitor: None,
        reconnecting: false,
        pyrowave_fallback_shown: false,
        full_color_lost_shown: false,
        negotiated_packet_size: 0,
        join: false,
        joined: false,
        small_stream_input_only: false,
        above_pad: false,
        audio_only: None,
        settings,
        identity: Arc::new(ClientIdentity::generate().expect("identity")),
        display: Display {
            width: 1920,
            height: 1080,
            refresh_hz: 120.0,
            refresh_reported: true,
        },
        hardware: Hardware::None,
        device: Default::default(),
        dmabuf: false,
        kms_planes: false,
        metal_renderer: false,
        gpu_renderer: false,
        gpu_decoder: None,
        packed_modes: 0,
        without_444: None,
        color_decodable: (0, String::new()),
        base_decodable: stream::color_probe::Base::software(),
        pacing,
        vrr,
        gamepad_mask: 0,
        launch_controllers: Default::default(),
        controllers_from: Default::default(),
        microphone_muted: false,
        bitrate_limit_kbps: 0,
        network: Default::default(),
        pace: None,
        host_link_mbps: 0,
        recovery: None,
        video_shown: false,
        confirm_replace: false,
        pause_and_play: None,
        display_luminance: None,
        hdr_calibration: None,
        color_lut_store: Default::default(),
        lut_assets_dir: std::path::PathBuf::new(),
        display_id: String::new(),
        display_name: String::new(),
        bitrate_before_manual: None,
        start_or_resume: false,
        resume_bitrate_kbps: None,
        resume_quality: None,
        client_commands: Default::default(),
    }
}

#[test]
fn dock_vrr_recovery_does_not_force_vrr_pacing_and_refresh_recomputes_plan_vrr() {
    use crate::stream::present::PacingMode;

    let settings = config::Settings {
        vrr: true,
        vsync: true,
        steamos_dock_vrr_recovery: true,
        ..config::Settings::default()
    };

    // Finding #4: opt-in dock VRR recovery may initiate preflight when connector reports no VRR,
    // but post-preflight overlay warnings and final pacing gate strictly on `tearing_supported`.
    let (for_recovery, for_launch) = App::vrr_launch_flags(false, false, &settings, false, true);
    assert_eq!(for_recovery, cfg!(target_os = "linux"));
    assert!(
        !for_launch,
        "negative connector capability must not activate VRR overlay warning"
    );
    assert_eq!(
        App::vrr_launch_flags(false, false, &settings, true, true),
        (true, true)
    );
    assert_eq!(
        App::vrr_launch_flags(true, false, &settings, true, true),
        (false, false)
    );
    assert_eq!(
        App::vrr_launch_flags(false, true, &settings, true, true),
        (false, false)
    );

    let mut plan = launch_plan(settings);
    // Reached through a router's port 50000, the PC's stream still uses the ports beside its own.
    plan.record.http_port = 50_000;
    assert_eq!(plan.http_port(), 47_989);
    plan.info.external_port = 0;
    assert_eq!(plan.http_port(), 50_000);

    // A bitrate set in the stream can be kept, unless the next start would not take it.
    assert_eq!(plan.start_bitrate(0, false), None, "none was set");
    let settings = plan.settings.clone();
    plan.settings.bitrate_kbps = 60_000;
    plan.bitrate_before_manual = Some(settings.bitrate_kbps);
    let offered = Some(stream::StartBitrate::Offered);
    assert_eq!(plan.start_bitrate(60_000, false), offered);
    assert_eq!(
        plan.start_bitrate(48_000, false),
        None,
        "the Doctor's trial"
    );
    assert_eq!(
        plan.start_bitrate(60_000, true),
        None,
        "PyroWave has its own"
    );
    plan.network.metered = true;
    assert_eq!(plan.start_bitrate(60_000, false), offered);
    plan.bitrate_limit_kbps = 20_000;
    assert_eq!(
        plan.start_bitrate(60_000, false),
        None,
        "the limit lowers it"
    );
    plan.network.metered = false;
    plan.bitrate_before_manual = Some(60_000);
    assert_eq!(
        plan.start_bitrate(60_000, false),
        Some(stream::StartBitrate::Kept(60_000))
    );
    plan.settings = settings;
    plan.bitrate_before_manual = None;

    // Reconnect takes the menu's values along; a start that never streamed has none.
    assert!(StreamKept::of(&plan).menu.is_none());
    plan.reconnecting = true;
    plan.microphone_muted = true;
    plan.settings.video_scaling = config::VideoScaling::Fill;
    let kept = StreamKept::of(&plan);
    let mut again = config::Settings::default();
    kept.menu.expect("a stream ran").apply(&mut again);
    assert!(kept.muted && again.video_scaling == config::VideoScaling::Fill);
    // A Reconnect that fails before a picture keeps them for the next one.
    plan.reconnecting = false;
    let mut again = config::Settings::default();
    let menu = kept.after(&plan).menu;
    menu.expect("kept through a failed start").apply(&mut again);
    assert_eq!(again.video_scaling, config::VideoScaling::Fill);
    assert!(StreamKept::default().after(&plan).menu.is_none());
    plan.reconnecting = true;

    assert!(plan.vrr);
    assert_eq!(plan.pacing, PacingMode::HostTimes);

    // Finding #5: moving to a fixed-refresh monitor before ConfirmReplace or reconnect clears
    // stale VRR and falls back to the user's non-VRR pacing even with dock recovery enabled.
    App::apply_plan_vrr_pacing(&mut plan, false);
    assert!(!plan.vrr);
    assert_eq!(plan.pacing, PacingMode::Vsync);

    // Respects V-Sync off when falling back from VRR.
    plan.settings.vsync = false;
    App::apply_plan_vrr_pacing(&mut plan, false);
    assert!(!plan.vrr);
    assert_eq!(plan.pacing, PacingMode::Immediate);

    // Moving back to a VRR-capable monitor restores VRR and HostTimes pacing.
    App::apply_plan_vrr_pacing(&mut plan, true);
    assert!(plan.vrr);
    assert_eq!(plan.pacing, PacingMode::HostTimes);

    // Cached SteamOS overlay warning clears when a refreshed plan drops VRR (e.g. moved from
    // VRR monitor to fixed-refresh monitor before ConfirmReplace or reconnect) and re-checks
    // once VRR becomes active again.
    let mut overlay_note = None;
    assert!(App::sync_vrr_overlay_note(&mut overlay_note, true, |_| {
        Some("overlay off".into())
    }));
    assert_eq!(overlay_note.as_deref(), Some("overlay off"));
    assert!(!App::sync_vrr_overlay_note(
        &mut overlay_note,
        false,
        |_| Some("should not fire".into())
    ));
    assert_eq!(overlay_note, None);
    assert!(App::sync_vrr_overlay_note(&mut overlay_note, true, |_| {
        Some("overlay off again".into())
    }));
    assert_eq!(overlay_note.as_deref(), Some("overlay off again"));
}
