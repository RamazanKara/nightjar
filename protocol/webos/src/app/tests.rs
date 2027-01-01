//! Unit tests for LG webOS app scheduling, input mode/text handling, decoder health, and host
//! record conversion.

use std::time::{Duration, Instant};

use egui::Pos2;
use nightjar_desktop_config::config::{MouseMode, Settings};
use nightjar_desktop_ui::input_source::InputSource;

use crate::keyboard::Keyboard;

use super::events::tv_decoder_behind_tick;
use super::input::{StreamInputMode, apply_text_input, background_after, focused_after};
use super::render::{WaitSchedule, duration_to_wait_ms, should_draw_frame};
use super::session::{leaving_quits, server_command_payload, stream_controls_hint};
use super::{Event, LaunchSpec, host_record_from_entry};
use crate::stream::LaunchIntent;

#[test]
fn loss_counts_all_frames_in_the_sample_even_when_the_tick_is_late() {
    use super::events::frame_loss;

    // Two seconds at 50 fps, with one frame missing each second.
    assert_eq!(frame_loss(98, 2), Some(2.0));
    assert_eq!(frame_loss(0, 5), Some(100.0));
    assert_eq!(frame_loss(0, 0), None);
}

#[test]
fn pairing_and_opening_the_library_share_the_first_read() {
    use super::{Apps, needs_apps};

    for paired_now in [true, false] {
        assert!(!needs_apps(&Apps::Loading, paired_now));
        assert!(needs_apps(&Apps::NotLoaded, paired_now));
        assert!(needs_apps(&Apps::Failed("offline".into()), paired_now));
    }
    let previous = Apps::Loaded(std::sync::Arc::new(Vec::new()));
    assert!(!needs_apps(&previous, false));
    assert!(needs_apps(&previous, true));
}

/// A reconnect applies an older TV's limit again: a bitrate set in the stream with the settings on
/// Automatic is the player's and stays, Automatic's own stays under LG's figure.
#[test]
fn a_reconnect_keeps_who_chose_the_bitrate() {
    use super::command::Recovery;
    use crate::decoder_limit::{Limit, Mode};
    use crate::settings::{StreamOptions, tv_display};

    let settings = Settings {
        width: 3840,
        height: 2160,
        fps: 60,
        ..Settings::default()
    };
    let limit = Limit::from_answer(Some(Mode {
        width: 3840,
        height: 2160,
        fps: 60,
    }));
    for (automatic, expected) in [(false, 70_000), (true, 50_000)] {
        let display = tv_display(Some((3840, 2160)), Some(60), Some(4));
        let mut options = StreamOptions::from_settings(&settings, display, false);
        options.limit_to_legacy_for(&settings, limit);
        let recovery = Recovery {
            backoff: Default::default(),
            bitrate_kbps: 70_000,
            bitrate_automatic: automatic,
        };
        recovery.keep_bitrate(&mut options);
        options.limit_to_legacy(limit);
        assert_eq!(options.bitrate_kbps, expected, "automatic: {automatic}");
    }
}

#[test]
fn a_video_retry_uses_the_restored_setting_instead_of_the_failed_trial_rate() {
    use super::command::Recovery;
    use crate::settings::{StreamOptions, tv_display};

    let display = tv_display(Some((1920, 1080)), Some(60), Some(4));
    let mut options = StreamOptions::from_settings(&Settings::default(), display, false);
    let rate = options.bitrate_kbps;
    let retry = Recovery {
        backoff: Default::default(),
        bitrate_kbps: 0,
        bitrate_automatic: false,
    };
    retry.keep_bitrate(&mut options);
    assert!(options.bitrate_automatic);
    assert_eq!(options.bitrate_kbps, rate);
}

#[test]
fn wake_command_applies_the_active_profile_and_the_selected_pcs_override() {
    use super::command::wake_allowed;
    use super::{Display, Launcher, UiHosts};
    use nightjar_desktop_config::config::{HostRecord, Profile};

    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    let mut launcher = Launcher::new(
        Settings::default(),
        Default::default(),
        Default::default(),
        display,
    );
    launcher.tv = true;
    let setting =
        |on: bool| serde_json::from_value(serde_json::json!({"wake_on_lan": on})).unwrap();
    let mut model = UiHosts::without_discovery(
        vec![HostRecord::default(), HostRecord::default()],
        std::sync::Arc::new(|| {}),
    );
    let (a, b) = (model.list[0].id, model.list[1].id);
    launcher.settings.wake_on_lan = true;
    model.list[0].record.settings = Some(setting(false));
    assert!(!wake_allowed(&launcher, &model, a));
    assert!(wake_allowed(&launcher, &model, b));
    launcher.profiles.entries = vec![Profile::new(1, "Quiet", setting(false))];
    launcher.profiles.active = Some(1);
    model.list[0].record.settings = Some(setting(true));
    assert!(wake_allowed(&launcher, &model, a));
    assert!(!wake_allowed(&launcher, &model, b));
    launcher.settings.wake_on_lan = false;
    assert!(wake_allowed(&launcher, &model, a));
}

#[test]
fn the_launcher_hears_of_every_controller_button() {
    use super::input::launcher_button;
    use crate::sdl::pad;
    let display = super::Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    for (button, step) in [
        (pad::A, None),
        (pad::Y, None),
        (pad::LEFTSHOULDER, Some(false)),
        (pad::RIGHTSHOULDER, Some(true)),
    ] {
        let mut launcher = super::Launcher::new(
            Settings::default(),
            Default::default(),
            Default::default(),
            display,
        );
        assert_eq!(launcher_button(&mut launcher, button), step);
        assert!(launcher.pad_pressed, "{button}");
    }
}

/// Pair, Cancel, Pair again: the PC ends the first request while the second PIN is on the screen.
#[test]
fn an_older_pairings_answer_leaves_the_new_pin_on_the_screen() {
    use super::events::pairing_ended;
    use super::{Display, Launcher};
    use nightjar_desktop_ui::ui::Dialog;

    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    let mut launcher = Launcher::new(
        Settings::default(),
        Default::default(),
        Default::default(),
        display,
    );
    let pairing = crate::pairing::Attempts::default();
    let shown = |launcher: &Launcher| match &launcher.dialog {
        Dialog::Pairing { host: 7, pin } => Some(pin.clone()),
        _ => None,
    };

    let first = pairing.begin();
    pairing.cancel();
    let second = pairing.begin();
    launcher.dialog = Dialog::Pairing {
        host: 7,
        pin: "2222".into(),
    };
    for late in [Err("The PC ended the pairing.".to_owned()), Ok(())] {
        assert!(!pairing_ended(&mut launcher, &pairing, 7, first, late));
        assert_eq!(shown(&launcher).as_deref(), Some("2222"));
    }
    assert!(pairing_ended(&mut launcher, &pairing, 7, second, Ok(())));
    assert_eq!(shown(&launcher), None);
}

/// "Startup screen" Home: the TV's app starts on the PC list, and goes on to Home when a PC's
/// library comes in before the player did anything.
#[test]
fn the_start_goes_on_to_home_once_a_library_is_there() {
    use super::events::opens_home;
    use super::{Display, Launcher, UiHosts};
    use nightjar_desktop_config::config::HostRecord;
    use nightjar_desktop_ui::ui::Screen;

    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    let mut launcher = Launcher::new(
        Settings::default(),
        Default::default(),
        Default::default(),
        display,
    );
    let paired = HostRecord {
        server_certificate: Some("pem".into()),
        ..Default::default()
    };
    let mut model = UiHosts::without_discovery(vec![paired], std::sync::Arc::new(|| {}));
    assert!(
        !opens_home(true, &launcher, &model),
        "no library to show yet"
    );
    model.list[0].native.library = Some(std::sync::Arc::new(
        serde_json::from_value(serde_json::json!({
            "revision": "r1",
            "games": [{
                "install_id": "a", "app_id": 7, "title": "Racing Game", "game_id": null,
                "store": null, "installed": true, "running": false,
                "artwork": {"cover": null, "hero": null, "version": ""},
                "last_played": null, "playtime_minutes": null, "collections": []
            }]
        }))
        .unwrap(),
    ));
    assert!(opens_home(true, &launcher, &model));
    assert!(
        !opens_home(false, &launcher, &model),
        "the player is already choosing"
    );
    launcher.go(Screen::Settings);
    assert!(!opens_home(true, &launcher, &model));
    launcher.go(Screen::Hosts);
    launcher.settings.console_home = false;
    assert!(
        !opens_home(true, &launcher, &model),
        "Show my PCs stays on the PCs"
    );
}

#[test]
fn game_profile_changes_only_its_own_stream() {
    use super::command::start_settings;
    use super::{Display, Launcher};
    use nightjar_desktop_config::config::{HostRecord, Profile};
    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.,
        refresh_reported: true,
    };
    let mut launcher = Launcher::new(
        Settings::default(),
        Default::default(),
        Default::default(),
        display,
    );
    let at = |fps: u32| serde_json::from_value(serde_json::json!({"fps":fps})).unwrap();
    launcher.profiles.entries = vec![
        Profile::new(1, "Desk", at(60)),
        Profile::new(2, "TV", at(120)),
    ];
    launcher.profiles.active = Some(1);
    let mut pc = HostRecord::default();
    pc.save_app_profile("game", 7, "Game", Some(&launcher.profiles.entries[1]));
    assert_eq!(start_settings(&launcher, &pc, "game", 7, "Game").fps, 120);
    assert_eq!(start_settings(&launcher, &pc, "other", 7, "Game").fps, 60);
    pc.settings = Some(at(90));
    assert_eq!(start_settings(&launcher, &pc, "game", 7, "Game").fps, 90);
    pc.save_app_settings("game", 7, at(30));
    assert_eq!(start_settings(&launcher, &pc, "game", 7, "Game").fps, 30);
}

/// The overlay and the hidden warnings chosen for one PC hold for its streams, not only the main
/// settings'.
#[test]
fn a_stream_shows_what_its_pc_chose() {
    use super::command::start_settings;
    use super::overlay::StreamShows;
    use super::{Display, Launcher};
    use nightjar_desktop_config::config::HostRecord;

    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    let launcher = Launcher::new(
        Settings::default(),
        Default::default(),
        Default::default(),
        display,
    );
    let plain = HostRecord::default();
    let own = HostRecord {
        settings: Some(
            serde_json::from_value(serde_json::json!({
                "overlay": true, "overlay_panel_opacity": 40, "overlay_size": 130, "hide_connection_warnings": false
            }))
            .unwrap(),
        ),
        ..Default::default()
    };
    let shows = |pc: &HostRecord| StreamShows::of(&start_settings(&launcher, pc, "", 1, "Game"));
    assert_eq!(
        shows(&plain),
        StreamShows {
            overlay: false,
            overlay_opacity: 80,
            overlay_size: 0,
            hide_warnings: true
        }
    );
    assert_eq!(
        shows(&own),
        StreamShows {
            overlay: true,
            overlay_opacity: 40,
            overlay_size: 130,
            hide_warnings: false
        }
    );
}

#[test]
fn waking_a_pc_goes_on_until_it_answers_and_offers_to_retry() {
    use super::command::{wake_check_due, wake_timed_out};
    use nightjar_core::wol::{WakeStep, WakeWait, Wakes};
    use nightjar_desktop_ui::ui::Dialog;

    let start = Instant::now();
    let mut wakes = Wakes::default();
    assert!(wakes.start(7, start));
    assert!(!wakes.start(7, start), "a second press starts nothing new");
    let wait = &mut wakes.current().unwrap().wait;
    assert_eq!(wait.next(false, start), WakeStep::Send);
    assert_eq!(wait.next(false, start + WakeWait::RESEND), WakeStep::Send);
    assert_eq!(
        wait.next(false, start + WakeWait::TIMEOUT),
        WakeStep::TimedOut
    );

    // Asked every two seconds whether it is there, not at every turn of the main loop.
    let mut checked = Some(start);
    assert!(!wake_check_due(
        &mut checked,
        start + Duration::from_millis(1_900)
    ));
    assert!(wake_check_due(&mut checked, start + Duration::from_secs(2)));
    assert!(!wake_check_due(
        &mut checked,
        start + Duration::from_secs(3)
    ));

    let Dialog::WakeFailed { host, body, .. } = wake_timed_out(7, "Den") else {
        panic!("the card offers Retry");
    };
    assert_eq!(host, 7);
    assert!(
        body.starts_with("Den did not answer within 90 seconds."),
        "{body}"
    );
}

/// The page then says "The stream could not start" and offers to try again, as on the other devices.
#[test]
fn an_end_without_a_picture_is_a_start_that_failed() {
    use super::session::end_failure;
    use nightjar_core::http::AppRole;
    use nightjar_desktop_ui::ui::Failure;
    assert!(end_failure(0, AppRole::Stream, false) == Failure::Start);
    assert!(end_failure(1, AppRole::Stream, false) == Failure::Stream);
    assert!(
        end_failure(0, AppRole::Stream, true) == Failure::Stream,
        "a reconnect that failed ends a game that ran"
    );
    assert!(
        end_failure(0, AppRole::InputOnly, false) == Failure::Stream,
        "Remote Input shows no picture at all"
    );
}

#[test]
fn stream_controls_hint_names_start_plus_back_not_quit_combo() {
    use nightjar_desktop_ui::glyphs::Style;
    let pad = InputSource::Pad(Style::Xbox);
    for capture in [false, true] {
        let with_pad = stream_controls_hint(pad, 1, capture);
        assert!(
            with_pad.contains("Start+Back"),
            "hint must name Start+Back: {with_pad}"
        );
        assert!(
            !with_pad.contains("LB") && !with_pad.contains("RB"),
            "hint must never tell users to press the Quit combo: {with_pad}"
        );
        // One way, the one in the hand: a controller on the table, or without the two buttons, is not it.
        for remote in [
            stream_controls_hint(InputSource::Remote, 1, capture),
            stream_controls_hint(pad, 0, capture),
        ] {
            assert!(remote.contains("BACK on the remote") && !remote.contains("Start"));
        }
    }
    assert!(stream_controls_hint(InputSource::Remote, 0, true).contains("Hold BACK"));
    assert!(!stream_controls_hint(InputSource::Remote, 0, false).contains("Hold BACK"));
}

#[test]
fn a_player_with_only_the_remote_hears_that_games_need_a_controller() {
    use super::command::controller_notice;
    use super::input::controller_lost;

    let notice = controller_notice(true, true).expect("no controller is connected");
    assert!(notice.contains("Bluetooth"), "{notice}");
    // One connected while the game starts takes the line away; nor is it on the way back.
    assert_eq!(controller_notice(true, false), None);
    assert_eq!(controller_notice(false, true), None);
    assert!(controller_lost(true).contains("battery"));
    assert_eq!(controller_lost(false), "Controller disconnected");
}

#[test]
fn stream_input_mode_hides_cursor_and_tracks_mouse_and_meta_capture() {
    // Inactive (menu, Control Center, curtain, on-screen keyboard, or exit) restores all.
    assert_eq!(
        StreamInputMode::for_state(false, MouseMode::Capture, true, false),
        StreamInputMode::default()
    );
    assert_eq!(
        StreamInputMode::for_state(false, MouseMode::Capture, true, true),
        StreamInputMode::default()
    );
    // Active stream in Captured mode hides cursor, enables relative mode, and captures Meta.
    assert_eq!(
        StreamInputMode::for_state(true, MouseMode::Capture, true, false),
        StreamInputMode {
            cursor_hidden: true,
            pointer_hidden: true,
            relative_mouse: true,
            capture_meta: true,
        }
    );
    // Active stream in Desktop pointer (Absolute) mode still hides TV cursor without relative warp.
    assert_eq!(
        StreamInputMode::for_state(true, MouseMode::Absolute, false, false),
        StreamInputMode {
            cursor_hidden: true,
            pointer_hidden: true,
            relative_mouse: false,
            capture_meta: false,
        }
    );
    // Automatic mode (no host cursor-shape surface on webOS) falls back to Captured (relative).
    assert_eq!(
        StreamInputMode::for_state(true, MouseMode::Automatic, true, false),
        StreamInputMode {
            cursor_hidden: true,
            pointer_hidden: true,
            relative_mouse: true,
            capture_meta: true,
        }
    );
    // On webOS 9+ (webOS 24+), skip SDL_ShowCursor(false) while still sleeping the Magic Remote
    // pointer and keeping relative mouse deltas enabled so the TV's system pointer never freezes.
    assert_eq!(
        StreamInputMode::for_state(true, MouseMode::Capture, true, true),
        StreamInputMode {
            cursor_hidden: false,
            pointer_hidden: true,
            relative_mouse: true,
            capture_meta: true,
        }
    );
    assert_eq!(
        StreamInputMode::for_state(true, MouseMode::Absolute, false, true),
        StreamInputMode {
            cursor_hidden: false,
            pointer_hidden: true,
            relative_mouse: false,
            capture_meta: false,
        }
    );
}

#[test]
fn webos_24_rehides_the_pointer_after_sdl_redraws_the_normal_cursor() {
    let menu = StreamInputMode::default();
    let captured = StreamInputMode::for_state(true, MouseMode::Capture, true, true);
    let absolute = StreamInputMode::for_state(true, MouseMode::Absolute, true, true);
    let older = StreamInputMode::for_state(true, MouseMode::Capture, true, false);
    assert!(captured.needs_pointer_hide(menu));
    assert!(absolute.needs_pointer_hide(captured));
    assert!(captured.needs_pointer_hide(absolute));
    assert!(captured.rehide_on_enter());
    assert!(absolute.rehide_on_enter());
    assert!(!captured.needs_pointer_hide(captured));
    assert!(!menu.rehide_on_enter());
    assert!(!older.rehide_on_enter());
}

#[test]
fn lg_pointer_hides_on_mode_change_and_focus_but_never_puts_a_moving_remote_to_sleep() {
    use crate::sdl;
    let pointer = super::input::PointerHide::default();
    let menu = StreamInputMode::default();
    let active = StreamInputMode::for_state(true, MouseMode::Capture, true, true);
    use super::input::PointerAction::{Hide, Relative};
    let mut actions = Vec::new();
    active.apply_pointer(menu, |action| actions.push(action));
    assert_eq!(actions, [Relative(true), Hide]);
    actions.clear();
    menu.apply_pointer(active, |action| actions.push(action));
    active.apply_pointer(menu, |action| actions.push(action));
    assert_eq!(actions, [Relative(false), Relative(true), Hide]);
    // Motion is what woke the remote, also the first one after a pause.
    let mut motion = sdl::Event::default();
    motion.bytes[..4].copy_from_slice(&sdl::MOUSEMOTION.to_ne_bytes());
    assert!(!pointer.rehide(active, &motion));
    let mut focus = sdl::Event::default();
    focus.bytes[..4].copy_from_slice(&sdl::WINDOWEVENT.to_ne_bytes());
    for id in [
        sdl::WINDOWEVENT_ENTER,
        sdl::WINDOWEVENT_RESTORED,
        sdl::WINDOWEVENT_FOCUS_GAINED,
    ] {
        focus.bytes[12] = id;
        assert!(pointer.rehide(active, &focus));
        assert!(!pointer.rehide(menu, &focus));
    }
    focus.bytes[..4].copy_from_slice(&sdl::APP_DID_ENTER_FOREGROUND.to_ne_bytes());
    assert!(pointer.rehide(active, &focus));
}

#[test]
fn a_usb_mouse_is_taken_only_while_a_stream_captures_it_on_webos_24() {
    let mode = |active, mouse, newer| StreamInputMode::for_state(active, mouse, true, newer);
    assert!(mode(true, MouseMode::Capture, true).takes_usb_mouse());
    assert!(mode(true, MouseMode::Automatic, true).takes_usb_mouse());
    // The Control Center, the TV's keyboard and the end of a stream give it back.
    assert!(!mode(false, MouseMode::Capture, true).takes_usb_mouse());
    assert!(!mode(true, MouseMode::Absolute, true).takes_usb_mouse());
    // Older TVs hide the pointer with SDL's empty cursor.
    assert!(!mode(true, MouseMode::Capture, false).takes_usb_mouse());
}

#[test]
fn a_page_of_the_tv_over_the_stream_gets_the_mouse_until_nightjar_is_back() {
    use crate::sdl;
    let event = |kind: u32, window: u8| {
        let mut e = sdl::Event::default();
        e.bytes[..4].copy_from_slice(&kind.to_ne_bytes());
        e.bytes[12] = window;
        e
    };
    let lost = event(sdl::WINDOWEVENT, sdl::WINDOWEVENT_FOCUS_LOST);
    assert!(!focused_after(true, &lost));
    // Nothing but a loss takes the focus away, nor does movement bring it back.
    assert!(focused_after(true, &event(sdl::MOUSEMOTION, 0)));
    assert!(!focused_after(false, &event(sdl::MOUSEMOTION, 0)));
    assert!(!focused_after(false, &event(sdl::WINDOWEVENT, sdl::WINDOWEVENT_ENTER)));
    for back in [
        event(sdl::WINDOWEVENT, sdl::WINDOWEVENT_FOCUS_GAINED),
        event(sdl::WINDOWEVENT, sdl::WINDOWEVENT_SHOWN),
        event(sdl::WINDOWEVENT, sdl::WINDOWEVENT_RESTORED),
        event(sdl::KEYDOWN, 0),
        event(sdl::MOUSEBUTTONDOWN, 0),
    ] {
        assert!(focused_after(false, &back));
    }
    // A click of the mouse Nightjar held says nothing of who is in front.
    assert!(!focused_after(false, &sdl::Event::of_taken_button(1, 1, true)));
}

#[test]
fn losing_the_focus_ends_the_capture_and_gives_the_mouse_back_until_it_returns() {
    use super::input::{PointerAction, StreamInput, StreamInputTarget};
    use crate::sdl;
    use PointerAction::{Hide, Relative};
    use std::rc::Rc;

    /// Counts the mice held, and keeps what the TV was asked for.
    #[derive(Default)]
    struct Tv {
        mice: Rc<()>,
        asked: Vec<PointerAction>,
        meta: bool,
    }
    impl StreamInputTarget for Tv {
        type Mouse = Rc<()>;
        fn pointer(&mut self, _: StreamInputMode, action: PointerAction) {
            self.asked.push(action);
        }
        fn capture_meta(&mut self, on: bool) {
            self.meta = on;
        }
        fn take_mouse(&mut self) -> Option<Rc<()>> {
            Some(self.mice.clone())
        }
    }
    let event = |kind: u32, window: u8| {
        let mut e = sdl::Event::default();
        e.bytes[..4].copy_from_slice(&kind.to_ne_bytes());
        e.bytes[12] = window;
        e
    };
    let lost = event(sdl::WINDOWEVENT, sdl::WINDOWEVENT_FOCUS_LOST);
    let captured = StreamInputMode::for_state(true, MouseMode::Capture, true, true);

    let mut tv = Tv::default();
    let mut input = StreamInput::default();
    // No TV has to say that Nightjar has the focus at the start.
    assert!(input.want(captured, &mut tv));
    assert_eq!((input.mode, Rc::strong_count(&tv.mice)), (captured, 2));
    for back in [
        event(sdl::WINDOWEVENT, sdl::WINDOWEVENT_FOCUS_GAINED),
        event(sdl::WINDOWEVENT, sdl::WINDOWEVENT_SHOWN),
        event(sdl::KEYDOWN, 0),
        event(sdl::MOUSEBUTTONDOWN, 0),
    ] {
        tv.asked.clear();
        assert!(input.event(&lost, &mut tv));
        assert!(input.covered());
        assert_eq!(input.mode, StreamInputMode::default());
        assert_eq!(Rc::strong_count(&tv.mice), 1, "the TV has the mouse");
        assert_eq!(tv.asked, [Relative(false)]);
        assert!(!tv.meta);
        // The stream asks again on every turn of the main loop.
        assert!(!input.want(captured, &mut tv));
        assert!(!input.event(&event(sdl::MOUSEMOTION, 0), &mut tv));
        assert_eq!(Rc::strong_count(&tv.mice), 1);

        tv.asked.clear();
        assert!(input.event(&back, &mut tv));
        assert!(!input.covered());
        assert_eq!((input.mode, Rc::strong_count(&tv.mice)), (captured, 2));
        assert_eq!(tv.asked, [Relative(true), Hide]);
        assert!(tv.meta);
    }
    // A stream that ended meanwhile is not captured again.
    input.event(&lost, &mut tv);
    input.want(StreamInputMode::default(), &mut tv);
    input.event(&event(sdl::KEYDOWN, 0), &mut tv);
    assert_eq!(input.mode, StreamInputMode::default());
    assert_eq!(Rc::strong_count(&tv.mice), 1);
    // The Desktop pointer and older TVs go on as before.
    for other in [
        StreamInputMode::for_state(true, MouseMode::Absolute, true, true),
        StreamInputMode::for_state(true, MouseMode::Capture, true, false),
    ] {
        input.want(other, &mut tv);
        assert!(!input.event(&lost, &mut tv));
        assert!(!input.covered());
        assert_eq!(input.mode, other);
    }
}

#[test]
fn a_mouse_given_back_lets_go_only_what_nobody_else_holds() {
    use crate::input::{ButtonSource, release_mouse};
    let mut held = Default::default();
    ButtonSource::Mouse.changed(&mut held, 1, true);
    ButtonSource::Mouse.changed(&mut held, 3, true);
    ButtonSource::Remote.changed(&mut held, 3, true);
    assert_eq!(release_mouse(&mut held), [1]);
    assert_eq!(held.into_keys().collect::<Vec<_>>(), [3]);
}

#[test]
fn pointer_hides_are_logged_ten_times_then_once_a_minute() {
    let mut pointer = super::input::PointerHide::default();
    let start = Instant::now();
    let logged = (0..180)
        .filter(|s| pointer.logs(start + Duration::from_secs(*s)))
        .collect::<Vec<_>>();
    assert_eq!(logged, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 69, 129]);
}

#[test]
fn duration_to_wait_ms_avoids_sub_ms_busy_spin() {
    assert_eq!(duration_to_wait_ms(Duration::ZERO), 0);
    assert_eq!(duration_to_wait_ms(Duration::from_micros(250)), 1);
    assert_eq!(duration_to_wait_ms(Duration::from_millis(200)), 200);
}

#[test]
fn key_text_pending_survives_unrelated_events_and_avoids_doubled_chars() {
    let mut kb = Keyboard::default();
    let mut input = Vec::new();

    // Simulate KEYDOWN('a') pushing fallback text and recording its slot.
    kb.take_pending();
    kb.key_text(input.len());
    input.push(egui::Event::Text("a".into()));

    // Simulate unrelated MOUSEMOTION arriving between KEYDOWN and TEXTINPUT.
    // Crucially, MOUSEMOTION must NOT call kb.take_pending().
    input.push(egui::Event::PointerMoved(Pos2::new(100.0, 200.0)));

    // Simulate TEXTINPUT("A") arriving with layout/Shift applied: replaces slot 0 in place.
    let slot = kb.take_pending();
    assert_eq!(slot, Some(0));
    assert!(apply_text_input(&mut input, "A".into(), slot));

    let texts: Vec<&str> = input
        .iter()
        .filter_map(|e| match e {
            egui::Event::Text(s) => Some(s.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        vec!["A"],
        "character must be replaced once, not doubled"
    );
}

#[test]
fn the_way_back_into_a_stream_only_resumes_it() {
    let ended = |join_running| LaunchSpec {
        host: 3,
        app: 9,
        intent: LaunchIntent {
            join_running,
            confirm_replace: true,
            continue_here: true,
            ..Default::default()
        },
    };
    for join_running in [false, true] {
        let again = ended(join_running).again();
        assert_eq!((again.host, again.app), (3, 9));
        assert_eq!(
            again.intent,
            LaunchIntent {
                resume_only: true,
                join_running,
                ..Default::default()
            }
        );
    }
}

/// Remote Monitor runs beside a game: a resume would ask the PC for a game it is not.
#[test]
fn the_way_back_into_a_control_tile_starts_it_again() {
    let monitor = LaunchSpec {
        host: 3,
        app: 9,
        intent: LaunchIntent {
            control_tile: true,
            confirm_replace: true,
            ..Default::default()
        },
    };
    let again = monitor.again();
    assert_eq!((again.host, again.app), (3, 9));
    assert_eq!(
        again.intent,
        LaunchIntent {
            control_tile: true,
            ..Default::default()
        }
    );
    assert_eq!(again.again(), again);
}

#[test]
fn early_stream_events_carry_session_id_for_buffering() {
    assert_eq!(
        Event::ConnectionPoor {
            session_id: 7,
            poor: true,
        }
        .stream_session_id(),
        Some(7)
    );
    assert_eq!(
        Event::StreamEnded {
            session_id: 7,
            code: 110,
            reason: Some("ended".into()),
        }
        .stream_session_id(),
        Some(7)
    );
    assert_eq!(
        Event::Motion {
            session_id: 7,
            controller: 0,
            kind: 1,
            rate_hz: 250,
        }
        .stream_session_id(),
        Some(7)
    );
    // Connect-lifecycle events must NOT be buffered as stream events.
    assert_eq!(
        Event::Stage {
            session_id: 7,
            stage: "Connecting".into(),
        }
        .stream_session_id(),
        None
    );
    assert_eq!(
        Event::ConfirmReplace {
            session_id: 7,
            played: None,
            pause: None,
        }
        .stream_session_id(),
        None
    );
    assert_eq!(
        Event::StreamMoved {
            session_id: 7,
            device: "Phone".into(),
        }
        .stream_session_id(),
        None
    );
    assert_eq!(
        Event::StreamFailed {
            session_id: 7,
            message: "nope".into(),
            failure: crate::stream::StartFailure::Other,
        }
        .stream_session_id(),
        None
    );
}

#[test]
fn tv_decoder_behind_tick_detects_throughput_buffer_and_submit_stalls() {
    let frame_60 = 1000.0 / 60.0;
    let frame_120 = 1000.0 / 120.0;
    // Healthy 60 fps and 120 fps streams do not trigger.
    assert!(!tv_decoder_behind_tick(
        60.0,
        60.0,
        frame_60,
        16.0,
        0.0,
        Some(1.0)
    ));
    assert!(!tv_decoder_behind_tick(
        120.0,
        118.0,
        frame_120,
        16.0,
        0.0,
        Some(1.5)
    ));
    // Low static desktop FPS (< 15 fps) does not trigger.
    assert!(!tv_decoder_behind_tick(
        10.0,
        6.0,
        frame_60,
        100.0,
        0.0,
        Some(20.0)
    ));
    // Decoded FPS falling behind received FPS triggers.
    assert!(tv_decoder_behind_tick(
        120.0,
        90.0,
        frame_120,
        16.0,
        0.0,
        Some(1.0)
    ));
    // Saturated TV buffer without network loss triggers; with network loss it does not.
    assert!(tv_decoder_behind_tick(
        60.0,
        60.0,
        frame_60,
        80.0,
        0.0,
        Some(1.0)
    ));
    assert!(!tv_decoder_behind_tick(
        60.0,
        60.0,
        frame_60,
        80.0,
        5.0,
        Some(1.0)
    ));
    // High NDL submit latency (>= 80% of frame interval) triggers.
    assert!(tv_decoder_behind_tick(
        120.0,
        120.0,
        frame_120,
        8.0,
        0.0,
        Some(7.0)
    ));
}

#[test]
fn background_parks_pc_polls_even_after_the_stream_stops() {
    use super::events::pause_host_polling;
    assert!(pause_host_polling(true, false, false));
    assert!(pause_host_polling(false, true, false));
    assert!(pause_host_polling(false, false, true));
    assert!(!pause_host_polling(false, false, false));
}

#[test]
fn background_defers_dirty_frames_and_input_without_spinning() {
    let now = Instant::now();
    let mut dirty = true;
    let mut repaint = Some(now);
    let hidden = WaitSchedule {
        background: true,
        has_waker: true,
        dirty,
        has_input: true,
        repaint_at: repaint,
        ..Default::default()
    };
    assert!(!should_draw_frame(true, &mut dirty, true, &mut repaint, false, now));
    assert_eq!(hidden.wait_ms(now), 200);
    assert!(should_draw_frame(false, &mut dirty, false, &mut repaint, false, now));
    assert!(!dirty);
}

#[test]
fn wait_schedule_and_needs_frame_wake_while_in_controller_test() {
    let now = Instant::now();
    let idle = WaitSchedule {
        has_waker: true,
        ..WaitSchedule::default()
    };
    assert_eq!(idle.wait_ms(now), 200);
    let mut dirty = false;
    let mut repaint_at = None;
    assert!(!should_draw_frame(
        false,
        &mut dirty,
        false,
        &mut repaint_at,
        false,
        now
    ));

    // Controller Test caps SDL wait to <= 16 ms and always ticks frames even when no new
    // SDL events arrive (so holding East animates and exits reliably at 1.2 s).
    let testing = WaitSchedule {
        in_controller_test: true,
        ..idle
    };
    assert_eq!(testing.wait_ms(now), 16);
    let hidden = WaitSchedule {
        background: true,
        repaint_at: Some(now),
        ..testing
    };
    assert_eq!(hidden.wait_ms(now), 200);

    // A held direction wakes the loop for its next step.
    let held = WaitSchedule {
        nav_repeat_in: Some(Duration::from_millis(75)),
        ..idle
    };
    assert_eq!(held.wait_ms(now), 75);
    assert!(should_draw_frame(
        false,
        &mut dirty,
        false,
        &mut repaint_at,
        true,
        now
    ));

    // An OK held on the remote opens the options on time, without another event.
    let held = WaitSchedule {
        hold_ok_until: Some(now + Duration::from_millis(40)),
        ..idle
    };
    assert_eq!(held.wait_ms(now), 40);

    // Explicit egui `repaint_at` also wakes `wait_ms` and triggers `should_draw_frame` on time.
    let scheduled = WaitSchedule {
        repaint_at: Some(now + Duration::from_millis(12)),
        ..idle
    };
    assert_eq!(scheduled.wait_ms(now), 12);
    repaint_at = Some(now + Duration::from_millis(12));
    assert!(!should_draw_frame(
        false,
        &mut dirty,
        false,
        &mut repaint_at,
        false,
        now
    ));
    assert!(should_draw_frame(
        false,
        &mut dirty,
        false,
        &mut repaint_at,
        false,
        now + Duration::from_millis(12)
    ));
    assert!(repaint_at.is_none());

    // Controller mouse wakes on its exact 250 Hz deadline while streaming input is active,
    // and stays asleep when inactive or when the Control Center owns input.
    let streaming_mouse = WaitSchedule {
        streaming: true,
        streaming_input: true,
        mouse_tick_in: Some(Duration::from_millis(3)),
        ..idle
    };
    assert_eq!(streaming_mouse.wait_ms(now), 3);
    let almost_four = WaitSchedule {
        mouse_tick_in: Some(Duration::from_micros(3990)),
        ..streaming_mouse
    };
    assert_eq!(almost_four.wait_ms(now), 4);
    assert_eq!(
        WaitSchedule {
            mouse_tick_in: Some(Duration::ZERO),
            ..streaming_mouse
        }
        .wait_ms(now),
        0
    );
    assert_eq!(
        WaitSchedule {
            streaming_input: false,
            ..streaming_mouse
        }
        .wait_ms(now),
        200
    );
    assert_eq!(
        WaitSchedule {
            mouse_tick_in: None,
            ..streaming_mouse
        }
        .wait_ms(now),
        200
    );
}

#[test]
fn server_command_payload_guards_u8_range() {
    assert_eq!(server_command_payload(0, true), Some(vec![0]));
    assert_eq!(server_command_payload(255, false), Some(vec![255, 0, 0, 0]));
    assert_eq!(server_command_payload(256, true), None);
    assert_eq!(server_command_payload(256, false), None);
}

#[test]
fn host_record_from_entry_preserves_shared_and_extra_fields() {
    let mut entry = nightjar_core::hosts::HostEntry::default();
    entry.shared.unique_id = "pc-1".to_owned();
    entry.shared.name = "LivingRoom".to_owned();
    entry.shared.quit_on_leave.insert("id:42".to_owned());
    entry.extra.insert(
        "app_settings".to_owned(),
        serde_json::json!({ "id:42": { "hdr": true } }),
    );
    entry
        .extra
        .insert("custom_flag".to_owned(), serde_json::json!(true));
    let record = host_record_from_entry(&entry);
    assert_eq!(record.unique_id, "pc-1");
    assert_eq!(record.name, "LivingRoom");
    assert!(record.quits_on_leave("", 42));
    assert!(
        record
            .app_settings("", 42)
            .is_some_and(|o| o.apply(&Settings::default()).hdr)
    );
    assert_eq!(
        record.extra.get("custom_flag"),
        Some(&serde_json::json!(true))
    );
}

/// The PC list turns these words into "Pair again" and what happened to the PC.
#[test]
fn another_certificate_at_a_pcs_address_is_not_just_offline() {
    use nightjar_core::hosts::{EndpointSlot, HostEntry, manager::HostManager};
    let dir = std::env::temp_dir().join(format!("nightjar-webos-reason-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create dir");
    let manager = HostManager::open(&dir, None).expect("open");
    let mut entry = HostEntry::default();
    entry.shared.unique_id = "pc".into();
    entry.local_endpoint = EndpointSlot::new("192.0.2.5", 47989);
    entry.sync_shared_from_slots();
    manager.upsert_tuple(entry);
    let mut pc = manager.get_snapshot("pc").expect("known");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(super::offline_reason(&pc), None);
    pc.unreachable = Some("No path over the internet.".into());
    assert_eq!(super::offline_reason(&pc), pc.unreachable);
    pc.another_certificate = true;
    assert_eq!(
        super::offline_reason(&pc).as_deref(),
        Some(nightjar_desktop_config::failure_text::ANOTHER_PC_ANSWERS)
    );
}

#[test]
fn private_networks_follow_the_current_path_even_when_the_pc_stays_online() {
    use super::{HostReachState, InternetPath, UiHost, sync_reach};
    let mut host = UiHost::new(1, Default::default());
    for path in [InternetPath::Tailscale, InternetPath::ZeroTier] {
        sync_reach(&mut host, HostReachState::Online, Some(path.key()));
        assert_eq!(host.path(), Some(path));
        sync_reach(&mut host, HostReachState::Online, None);
        assert_eq!(host.path(), Some(InternetPath::Lan));
    }
}

#[test]
fn private_networks_remain_removable_after_an_sdk_free_upgrade() {
    use super::{PRIVATE_NETWORKS, Store, open_networks};
    use std::{env, fs, process::Command};

    // Hooks and registry are process-wide. Use a fresh process for each startup.
    const STEP: &str = "NIGHTJAR_TEST_WEBOS_RESTORE";
    const ID: &str = "6aed174f7016ce40b380a56074c741a4"; // default Tailscale selector
    if let Ok(step) = env::var(STEP) {
        let store = Store::at(env::current_dir().unwrap()).unwrap();
        open_networks(&store);
        let hooks = PRIVATE_NETWORKS.get().unwrap();
        if step == "remove" {
            assert!((hooks.status)().contains(ID));
            (hooks.remove)(ID).unwrap();
        }
        assert_eq!((hooks.status)(), "[]");
        return;
    }
    let root = env::temp_dir()
        .canonicalize()
        .unwrap()
        .join(format!("webos-networks-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let dir = root.join("networks").join(ID);
    fs::create_dir_all(dir.join("node")).unwrap();
    fs::write(
        dir.join("profile.json"),
        r#"{"provider":"tailscale","network":""}"#,
    )
    .unwrap();
    fs::write(dir.join("node/identity"), "fixture").unwrap();
    for step in ["remove", "restart"] {
        let status = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "app::tests::private_networks_remain_removable_after_an_sdk_free_upgrade",
            ])
            .env(STEP, step)
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(!dir.exists());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn saving_in_the_background_cannot_restart_a_membership() {
    use super::{memberships_enabled, network_background};
    network_background(true);
    assert!(!memberships_enabled(true));
    network_background(false);
    assert!(!memberships_enabled(false));
    assert!(memberships_enabled(true));
}

#[test]
fn controllers_play_the_app_in_front_until_nightjar_is_back() {
    use super::command::may_start;
    use crate::sdl;
    let event = |kind: u32, window: u8| {
        let mut e = sdl::Event::default();
        e.bytes[0..4].copy_from_slice(&kind.to_ne_bytes());
        e.bytes[12] = window;
        e
    };
    let window = |id| event(sdl::WINDOWEVENT, id);
    for leaves in [
        window(sdl::WINDOWEVENT_MINIMIZED),
        window(sdl::WINDOWEVENT_HIDDEN),
        event(sdl::APP_WILL_ENTER_BACKGROUND, 0),
        event(sdl::APP_DID_ENTER_BACKGROUND, 0),
    ] {
        assert!(background_after(false, &leaves));
    }
    // Nor does a game start there that waited for its PC to wake.
    assert!(!may_start(background_after(
        false,
        &window(sdl::WINDOWEVENT_HIDDEN)
    )));
    assert!(may_start(background_after(
        true,
        &window(sdl::WINDOWEVENT_SHOWN)
    )));
    // A press meant for the other app changes nothing.
    assert!(background_after(true, &event(sdl::CONTROLLERBUTTONDOWN, 0)));
    assert!(!background_after(
        false,
        &event(sdl::CONTROLLERBUTTONDOWN, 0)
    ));
    for returns in [
        window(sdl::WINDOWEVENT_SHOWN),
        window(sdl::WINDOWEVENT_RESTORED),
        window(sdl::WINDOWEVENT_FOCUS_GAINED),
        event(sdl::APP_DID_ENTER_FOREGROUND, 0),
        event(sdl::KEYDOWN, 0),
        event(sdl::MOUSEBUTTONDOWN, 0),
    ] {
        assert!(!background_after(true, &returns));
    }
}

#[test]
fn resume_goes_back_into_a_running_game_the_pc_does_not_list() {
    use super::command::app_to_launch;
    use super::{Apps, ServerInfo, UiHost};
    use nightjar_desktop_config::config::HostRecord;

    let mut host = UiHost::new(1, HostRecord::default());
    host.info = ServerInfo::parse(
        r#"<root status_code="200"><uniqueid>pc</uniqueid><PairStatus>1</PairStatus><currentgame>42</currentgame><state>SUNSHINE_SERVER_BUSY</state></root>"#,
        47989,
    )
    .ok();
    assert_eq!(host.running_app(), Some(42));
    for apps in [
        Apps::Loaded(std::sync::Arc::new(Vec::new())),
        Apps::Failed("no answer".into()),
        // Reconnect ends the stream, which reads the list again, and starts at once.
        Apps::Loading,
    ] {
        host.apps = apps;
        assert_eq!(app_to_launch(&host, 42, true).map(|app| app.id), Some(42));
        // Only a resume, and only of the game that runs.
        assert!(app_to_launch(&host, 42, false).is_none());
        assert!(app_to_launch(&host, 7, true).is_none());
    }
}

/// A PC that can move a stream, with one listed game (id 7) and a tile for whatever runs (id 9).
fn pc_that_moves_streams(features: &str) -> super::UiHost {
    use super::{Apps, ServerInfo, UiHost};
    use nightjar_desktop_config::config::HostRecord;
    use nightjar_policy::http::{App, AppControl, NativeCapabilities};

    let native: NativeCapabilities = serde_json::from_str(&format!(
        r#"{{"api_version":1,"host":{{"name":"PC","version":"8","unique_id":"pc"}},"features":[{features}],"permissions":{{"list":true,"view":true,"launch":true,"host_control":true}}}}"#
    ))
    .unwrap();
    let mut info = ServerInfo::parse(
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml"),
        47989,
    )
    .unwrap();
    info.capabilities = info.capabilities.with_native(&native);
    let app = |id, control| App {
        name: format!("App {id}"),
        id,
        hdr_supported: false,
        uuid: String::new(),
        host_index: None,
        art_version: String::new(),
        desktop: false,
        control,
        monitor_resume: false,
    };
    let mut host = UiHost::new(1, HostRecord::default());
    host.info = Some(info);
    host.native.capabilities = Some(native);
    host.apps = Apps::Loaded(std::sync::Arc::new(vec![
        app(7, AppControl::None),
        app(8, AppControl::None),
        app(9, AppControl::Resume),
    ]));
    host
}

#[test]
fn video_failure_can_only_rejoin_the_same_solo_game() {
    use super::command::app_to_launch;
    let host = pc_that_moves_streams("");
    let mut game = app_to_launch(&host, 7, false).unwrap();
    game.uuid = "game".into();
    let mut launch = LaunchSpec {
        host: 1,
        app: 7,
        intent: LaunchIntent {
            confirm_replace: true,
            continue_here: true,
            ..Default::default()
        },
    };
    let failed = crate::stream::FailedPicture {
        pc_uuid: "pc".into(),
        game_uuid: game.uuid.clone(),
        bitrate_kbps: 8_000,
        bitrate_automatic: true,
    };
    let retry = |launch: LaunchSpec, game, pc| launch.video_rejoin(Some(pc), game, &failed);
    assert_eq!(
        retry(launch, &game, "pc").unwrap().intent,
        LaunchIntent {
            resume_only: true,
            ..Default::default()
        }
    );
    assert!(retry(launch, &game, "other pc").is_none());
    launch.intent.join_running = true;
    assert!(retry(launch, &game, "pc").is_none());
    launch.intent.join_running = false;
    launch.intent.control_tile = true;
    assert!(retry(launch, &game, "pc").is_none());
    launch.intent.control_tile = false;
    let mut changed = game.clone();
    changed.uuid = "another game".into();
    assert!(retry(launch, &changed, "pc").is_none());
    let mut tile = game.clone();
    tile.control = nightjar_policy::http::AppControl::Resume;
    assert!(retry(launch, &tile, "pc").is_none());
}

#[test]
fn a_game_played_on_another_device_is_asked_about_before_it_starts() {
    use super::command::{WhoPlays, after_who_plays};
    use nightjar_desktop_ui::ui::Dialog;
    use nightjar_policy::http::StreamMove;

    let picked = |app, resume_only| LaunchSpec {
        host: 1,
        app,
        intent: LaunchIntent {
            resume_only,
            ask_first: true,
            ..Default::default()
        },
    };
    let read = |json: &str| serde_json::from_str::<StreamMove>(json).unwrap();
    let played = read(
        r#"{"playing_on":{"device":"Phone","app":{"install_id":"","app_id":7,"title":"Portal"}}}"#,
    );
    let with_guests = pc_that_moves_streams(r#""session.continue_here","session.guests""#);
    let without_guests = pc_that_moves_streams(r#""session.continue_here""#);

    for (host, joins) in [(&with_guests, true), (&without_guests, false)] {
        // The tile that only leads to whatever runs asks about the game itself, to resume it.
        for (tile, resumes) in [(7, false), (9, true)] {
            let WhoPlays::Ask(Dialog::ContinueHere {
                host,
                app,
                resume,
                name,
                device,
                join,
            }) = after_who_plays(host, picked(tile, false), &played)
            else {
                panic!("app {tile} started without a question");
            };
            assert_eq!((host, app, resume, join), (1, 7, resumes, joins));
            assert_eq!((name.as_str(), device.as_str()), ("Portal", "Phone"));
        }
    }

    // Another game goes on to the PC's own question whether to close the running one, and an old
    // host cannot move a stream; neither asks who plays a second time.
    let old_host = pc_that_moves_streams("");
    for (host, app) in [(&with_guests, 8), (&old_host, 7)] {
        let WhoPlays::Start(spec) = after_who_plays(host, picked(app, false), &played) else {
            panic!("app {app} was asked about");
        };
        assert_eq!((spec.host, spec.app), (1, app));
        assert_eq!(spec.intent, LaunchIntent::default());
    }

    // The press for this TV failed: a resume joins the stream instead of taking it.
    let failed = read(r#"{"press_failed":true}"#);
    let WhoPlays::Start(spec) = after_who_plays(&with_guests, picked(7, true), &failed) else {
        panic!("a join was asked about");
    };
    assert_eq!(
        spec.intent,
        LaunchIntent {
            join_running: true,
            resume_only: true,
            ..Default::default()
        }
    );
}

#[test]
fn leaving_quits_only_the_game_whose_page_says_so() {
    let mut record = nightjar_desktop_config::config::HostRecord::default();
    record.set_quit_on_leave("game-uuid", 42, true);
    let stream = |app, join_running| LaunchSpec {
        host: 1,
        app,
        intent: LaunchIntent {
            join_running,
            ..Default::default()
        },
    };
    assert!(leaving_quits(&record, "game-uuid", stream(42, false)));
    assert!(!leaving_quits(&record, "other-uuid", stream(7, false)));
    // Another device plays the same game: it is not this TV's to close.
    assert!(!leaving_quits(&record, "game-uuid", stream(42, true)));
    record.set_quit_on_leave("game-uuid", 42, false);
    assert!(!leaving_quits(&record, "game-uuid", stream(42, false)));
}

#[test]
fn disconnect_asks_before_it_quits_the_game() {
    use super::overlay::MenuPage;
    use super::session::{DisconnectStep, disconnect_step};

    // Both Disconnect buttons are in the open Control Center; the quit combo finds it closed.
    for menu_open in [true, false] {
        let question = DisconnectStep::Show {
            page: MenuPage::ConfirmDisconnect,
            open_menu: !menu_open,
        };
        assert_eq!(disconnect_step(true, menu_open, None), question);
        // The game keeps running: there is nothing to ask.
        let step = disconnect_step(false, menu_open, None);
        assert_eq!(step, DisconnectStep::Leave);
    }
    let yes = disconnect_step(true, true, Some(true));
    assert_eq!(yes, DisconnectStep::Leave);
    let back = DisconnectStep::Show {
        page: MenuPage::Grid,
        open_menu: false,
    };
    assert_eq!(disconnect_step(true, true, Some(false)), back);
}

#[test]
fn a_save_that_fails_is_said_once_with_the_folder() {
    let mut told = false;
    let dir = std::path::Path::new("/media/developer/temp/nightjar");
    let (title, text) = super::command::save_failed_words(&mut told, dir).expect("told");
    assert_eq!(title, "Changes could not be saved");
    assert!(text.contains("/media/developer/temp/nightjar"), "{text}");
    // A full storage fails every save; the log keeps those.
    assert!(super::command::save_failed_words(&mut told, dir).is_none());
}

#[test]
fn a_mouse_wheel_scrolls_sideways_too() {
    use nightjar_core::control::HostCapabilities;
    use nightjar_core::input::InputQueue;

    let packets = |scroll: &dyn Fn(&mut InputQueue)| {
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        scroll(&mut queue);
        let mut out = Vec::new();
        queue.drain(Instant::now(), false, &mut out);
        out.into_iter().map(|p| p.data).collect::<Vec<_>>()
    };
    let right = packets(&|q| super::input::send_wheel(q, 1, 0));
    assert!(!right.is_empty());
    assert_eq!(right, packets(&|q| q.send_hscroll(1).unwrap()));
    let down = packets(&|q| super::input::send_wheel(q, 0, -1));
    assert_eq!(down, packets(&|q| q.send_scroll(-1).unwrap()));
}

#[test]
fn clamp_abs_mouse_prevents_i16_wraparound() {
    assert_eq!(
        super::input::clamp_abs_mouse(40_000, -40_000, 50_000, 0),
        (i16::MAX, i16::MIN, i16::MAX, 1)
    );
    assert_eq!(
        super::input::clamp_abs_mouse(120, 340, 1920, 1080),
        (120, 340, 1920, 1080)
    );
}

#[test]
fn webos_stream_warnings_and_hints_are_suppressed_by_default_and_available_on_opt_in() {
    use super::command::pre_stream_warning_toast;
    use super::events::{stream_start_controls_toast, tv_decoder_behind_toast};
    use super::overlay::should_show_poor_connection_toast;

    let defaults = Settings::default();
    assert!(defaults.hide_connection_warnings);
    assert!(!should_show_poor_connection_toast(
        true,
        defaults.hide_connection_warnings
    ));
    assert!(should_show_poor_connection_toast(true, false));
    assert!(!should_show_poor_connection_toast(false, false));

    let every = || "every start".to_owned();
    assert_eq!(
        stream_start_controls_toast(defaults.hide_connection_warnings, None, every),
        None
    );
    assert!(stream_start_controls_toast(false, None, every).is_some());
    // The first game says it whatever the switch: nobody knows the way yet.
    let first = Some("Hold BACK on the remote for the menu or to leave".to_owned());
    assert_eq!(
        stream_start_controls_toast(true, first.clone(), every),
        first
    );

    assert_eq!(
        tv_decoder_behind_toast(defaults.hide_connection_warnings, None),
        None
    );
    assert!(tv_decoder_behind_toast(false, None).is_some());
    // It changes the next stream, so nothing hides it.
    assert_eq!(
        tv_decoder_behind_toast(true, Some(80_500)).as_deref(),
        Some("This TV can’t keep up with 80.5 Mbps. The next stream will use at most 50 Mbps.")
    );

    let notices = [
        "On older webOS TVs, Native uses up to 1080p and Automatic up to 60 fps.",
        nightjar_desktop_ui::ui::tv_stream::fall_behind_warning(),
    ];
    assert_eq!(
        pre_stream_warning_toast(defaults.hide_connection_warnings, &notices),
        None
    );
    assert!(pre_stream_warning_toast(false, &notices).is_some_and(|s| s.contains("1080p")));
    assert_eq!(pre_stream_warning_toast(false, &[]), None);
}

#[test]
fn stream_editor_back_dismisses_the_numpad_before_leaving_the_draft() {
    use super::overlay::{MenuPage, Overlay};
    use nightjar_desktop_ui::ui::numpad;

    let ctx = egui::Context::default();
    let owner = egui::Id::unique("wait");
    let mut overlay = Overlay {
        open: true,
        page: MenuPage::Editor,
        focus_first: false,
        ..Default::default()
    };
    overlay.draft.name = "Copy".into();
    overlay.draft.toggle("C");
    let draft = overlay.draft.clone();
    numpad::open(&ctx, owner, 100., 0., 10000., 1., false);
    assert!(overlay.back(&ctx));
    assert_eq!(overlay.page, MenuPage::Editor);
    assert_eq!(overlay.draft, draft);
    assert!(overlay.open && !overlay.focus_first);
    assert!(!numpad::is_open(&ctx));
    assert_eq!(numpad::take_committed(&ctx, owner), None);
    assert_eq!(ctx.memory(|m| m.focused()), Some(owner));
    assert!(overlay.back(&ctx));
    assert_eq!(overlay.page, MenuPage::Shortcuts);
    assert!(overlay.focus_first);

    overlay.page = MenuPage::Editor;
    numpad::open(&ctx, owner, 100., 0., 10000., 1., false);
    overlay.close(&ctx);
    assert!(!overlay.open && !numpad::is_open(&ctx));
    assert_eq!(overlay.page, MenuPage::Grid);
}

#[test]
fn back_leads_to_the_page_a_control_center_page_was_opened_from() {
    use super::overlay::MenuPage;
    assert_eq!(MenuPage::ConfirmCommand(3).back(), Some(MenuPage::Commands));
    assert_eq!(MenuPage::Editor.back(), Some(MenuPage::Shortcuts));
    assert_eq!(MenuPage::Commands.back(), Some(MenuPage::Grid));
    assert_eq!(MenuPage::Grid.back(), None);
}

#[test]
fn an_absolute_pointer_is_measured_against_the_legacy_picture() {
    use super::input::on_picture;
    // A 4:3 picture stands 1440 wide in the middle of the plane, a 1920x800 one 800 high.
    let tv = (1920, 1080);
    let narrow = Some((240, 0, 1440, 1080));
    assert_eq!(on_picture((240, 0), tv, narrow), (0, 0, 1440, 1080));
    assert_eq!(
        on_picture((1679, 1079), tv, narrow),
        (1439, 1079, 1440, 1080)
    );
    let wide = Some((0, 140, 1920, 800));
    assert_eq!(on_picture((0, 140), tv, wide), (0, 0, 1920, 800));
    assert_eq!(on_picture((1919, 939), tv, wide), (1919, 799, 1920, 800));
    // The pointer's pixels need not be the plane's, and 16:9 fills the screen as before.
    assert_eq!(on_picture((160, 0), (1280, 720), narrow), (0, 0, 960, 720));
    assert_eq!(on_picture((120, 340), tv, None), (120, 340, 1920, 1080));
}

#[test]
fn saved_macro_schedules_each_tv_key_edge_and_skips_physical_keys() {
    use nightjar_core::input::{InputQueue, shortcuts::Playback};
    use nightjar_policy::shortcuts::Shortcuts;

    let saved = Shortcuts::parse(r#"{"data":[{"id":"a","name":"A","steps":[{"keys":["CTRL","C"],"delay_ms":65},{"keys":["V"],"hold_ms":25}]}]}"#).unwrap();
    let mut q = InputQueue::new(&Default::default());
    let mut playback = Playback::new(&saved.data[0], Instant::now()).unwrap();
    let physical = std::collections::BTreeSet::from([0xA2]);
    for wait in [40, 65, 25] {
        let now = playback.deadline();
        let before = q.len();
        playback.advance(now, false, &physical, &mut q).unwrap();
        assert_eq!(q.len(), before + 1);
        let schedule = WaitSchedule {
            has_waker: true,
            shortcut_at: Some(playback.deadline()),
            ..WaitSchedule::default()
        };
        assert_eq!(schedule.wait_ms(now), wait);
    }
    playback.advance(playback.deadline(), true, &physical, &mut q).unwrap();
    assert!(playback.finished());
}

#[test]
fn queued_library_results_expire_on_refresh_and_close_even_after_reopening() {
    use nightjar_core::hosts::library::Library;
    let mut library = Library::default();
    let first = library.begin();
    let refresh = library.begin();
    drop(library);
    let mut reopened = Library::default();
    let current = reopened.begin();
    for result in [Ok("apps"), Err("offline")] {
        assert_eq!(super::events::current_library(&first.cancel, result), None);
        assert_eq!(
            super::events::current_library(&refresh.cancel, result),
            None
        );
        assert_eq!(
            super::events::current_library(&current.cancel, result),
            Some(result)
        );
    }
}

#[test]
fn hdr_calibration_wait_schedule_and_keyboard_shortcuts() {
    use egui::Key;

    let now = Instant::now();
    let schedule = WaitSchedule {
        has_waker: true,
        hdr_cal_flush_at: Some(now + Duration::from_millis(12)),
        ..WaitSchedule::default()
    };
    assert_eq!(schedule.wait_ms(now), 12);

    let key = |scancode, modifiers| crate::sdl::Key {
        scancode,
        keycode: 0,
        modifiers,
        repeat: false,
    };
    assert_eq!(
        super::input::hdr_calibration_keyboard_key(&key(75, 0)),
        Some((Key::PageUp, false))
    );
    assert_eq!(
        super::input::hdr_calibration_keyboard_key(&key(78, 0)),
        Some((Key::PageDown, false))
    );
    assert_eq!(
        super::input::hdr_calibration_keyboard_key(&key(21, 0)),
        Some((Key::R, false))
    );
    assert_eq!(
        super::input::hdr_calibration_keyboard_key(&key(80, crate::sdl::KMOD_SHIFT)),
        Some((Key::ArrowLeft, true))
    );
    assert_eq!(
        super::input::hdr_calibration_keyboard_key(&key(80, 0)),
        None
    );
}

#[test]
fn the_calibration_page_says_why_a_tv_shows_only_the_preview() {
    use nightjar_desktop_ui::ui::HdrCalibrationNotice as Notice;
    let notice = super::events::tv_calibration_notice;
    // Waiting for the decoder is no failure.
    assert_eq!(notice(true, false), Notice::None);
    assert_eq!(notice(true, true), Notice::TvHdrFailed);
    assert_eq!(notice(false, false), Notice::TvWithoutHdr);
}

#[test]
fn wide_card_retries_as_soon_as_its_pc_returns() {
    use super::{HostReachState, UiHost, sync_reach};
    let mut host = UiHost::new(1, Default::default());
    sync_reach(&mut host, HostReachState::Offline, None);
    let later = std::time::Instant::now() + std::time::Duration::from_secs(60);
    host.card_art.begin(8, "one", false);
    host.card_art.fail(8, "one", later);
    assert!(host.card_art.begin(8, "one", false).is_none());
    sync_reach(&mut host, HostReachState::Online, None);
    assert!(host.card_art.begin(8, "one", false).is_some());
}
