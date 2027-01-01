//! Unit tests for stream notices, overlay state, input forwarding, pacing and beam race.

mod negotiate;
mod teardown;

use super::*;

#[test]
fn a_notice_joins_the_one_still_showing_once_and_replaces_one_that_went() {
    use std::time::Duration;
    let planes = "Video planes are unavailable";
    let start = "Upscaling is off for this stream";
    assert_eq!(
        joined_toast(Some((start, Duration::from_millis(300))), planes),
        format!("{start}\n{planes}")
    );
    assert_eq!(
        joined_toast(
            Some((
                start,
                crate::strings::notice_shown(start) + Duration::from_millis(1)
            )),
            planes
        ),
        planes,
        "a notice that went is not kept"
    );
    assert_eq!(joined_toast(None, planes), planes);
    let joined = format!("{start}\n{planes}");
    assert_eq!(
        joined_toast(Some((&joined, Duration::ZERO)), planes),
        joined,
        "the same notice again is not repeated"
    );
}

#[test]
fn the_latency_csv_has_the_statistics_header_and_rows() {
    let rows: VecDeque<String> =
        ["1000,60.000,60.000,60.000,0.000,2.000,1.500,0.200,3.000,9.000,20000\n".to_owned()].into();
    let csv = statistics_csv(&rows);
    let mut lines = csv.lines();
    assert_eq!(
        lines.next(),
        Some(
            "elapsed_ms,received_fps,decoded_fps,shown_fps,loss_percent,rtt_ms,decode_ms,render_ms,host_to_network_ms,latency_ms,bitrate_kbps"
        )
    );
    assert_eq!(
        lines.next(),
        Some("1000,60.000,60.000,60.000,0.000,2.000,1.500,0.200,3.000,9.000,20000")
    );
    assert_eq!(lines.next(), None);
    assert_eq!(LATENCY_CSV, "nightjar-latency.csv");
}

#[test]
fn a_stream_menu_change_is_kept_without_the_games_own_values() {
    use crate::config::{Settings, VideoScaling};
    use nightjar_policy::touch_modes::TouchMode;
    // This game shows on-screen controls and fills the screen; the main settings do neither.
    let main = Settings {
        frame_pacing: config::FramePacing::Latency,
        vsync: false,
        ..Settings::default()
    };
    let mut game = main.clone();
    game.show_onscreen_controls = !main.show_onscreen_controls;
    game.video_scaling = VideoScaling::Fill;
    let kept = MenuSettings::of(&game);
    game.osc_below = true;
    game.touch_mode = main.touch_mode.next();
    game.audio_haptics = !main.audio_haptics;
    game.external_display = !main.external_display;
    game.frame_generation = config::FrameGeneration::Own;
    game.pace_for_frame_generation();
    let mut stored = main.clone();
    MenuSettings::of(&game).store_changes(kept, &mut stored);
    assert_eq!(stored.frame_generation, config::FrameGeneration::Own);
    assert!(!stored.frame_generation_rests(false) && stored.vsync);
    assert_eq!(stored.touch_mode, game.touch_mode);
    assert_ne!(stored.touch_mode, TouchMode::default());
    assert_eq!(stored.audio_haptics, game.audio_haptics);
    assert_eq!(stored.external_display, game.external_display);
    assert_eq!(stored.show_onscreen_controls, main.show_onscreen_controls);
    assert!(stored.osc_below);
    assert_eq!(stored.video_scaling, main.video_scaling);
    // A reconnect starts from the launch's settings and takes over all of them.
    let mut plan = main.clone();
    MenuSettings::of(&game).apply(&mut plan);
    assert_eq!(MenuSettings::of(&plan), MenuSettings::of(&game));
}

#[test]
fn an_overlay_change_names_only_what_the_user_changed() {
    // A PC's own Debug overlay in the top right, toggled off: the global mode and corner stay.
    let kept = (true, OverlayMode::Debug, OverlayCorner::TopRight);
    assert_eq!(overlay_change(kept, kept), None);
    assert_eq!(
        overlay_change(kept, (false, OverlayMode::Debug, OverlayCorner::TopRight)),
        Some((Some(false), None, None))
    );
    assert_eq!(
        overlay_change(
            kept,
            (true, OverlayMode::Statistics, OverlayCorner::TopLeft)
        ),
        Some((
            None,
            Some(OverlayMode::Statistics),
            Some(OverlayCorner::TopLeft)
        ))
    );
}

/// HDR output gone mid-stream never ends it: the drawing goes to SDR once the loss has held for
/// a second, and back to HDR once HDR has held again; a flicker in between changes nothing.
#[test]
fn an_hdr_streams_output_change_is_followed_once_it_held_for_a_second() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut output = HdrOutput::new(true);
    assert_eq!(output.observe(true, at(0)), None);
    // A mode switch: HDR gone for half a second, then back.
    assert_eq!(output.observe(false, at(100)), None);
    assert_eq!(output.observe(false, at(600)), None);
    assert_eq!(
        output.observe(true, at(700)),
        None,
        "a flicker is not followed"
    );
    assert_eq!(
        output.observe(false, at(1_500)),
        None,
        "the held time starts over"
    );
    assert_eq!(output.observe(false, at(2_400)), None);
    assert_eq!(
        output.observe(false, at(2_500)),
        Some(false),
        "the window went to an SDR display"
    );
    assert_eq!(output.observe(false, at(4_000)), None, "said once");
    assert_eq!(output.observe(true, at(4_100)), None);
    assert_eq!(output.observe(true, at(5_100)), Some(true), "and came back");
    assert_eq!(output.observe(true, at(9_000)), None);
}

#[test]
fn the_window_target_line_counts_direct_frames_against_presents() {
    assert_eq!(
        window_target_line(98, 100),
        "window target: 98 of 100 presents drawn straight into the swapchain, 2 through the back buffer"
    );
    assert_eq!(
        window_target_line(0, 5),
        "window target: 0 of 5 presents drawn straight into the swapchain, 5 through the back buffer",
        "PQ output"
    );
    assert_eq!(
        window_target_line(-3, 5),
        "window target: 0 of 5 presents drawn straight into the swapchain, 5 through the back buffer",
        "another renderer"
    );
    assert_eq!(
        window_target_line(9, 5),
        "window target: 5 of 5 presents drawn straight into the swapchain, 0 through the back buffer",
        "launcher frames between the counts"
    );
}

#[test]
fn the_window_target_line_counts_only_on_the_gpu_renderer() {
    assert_eq!(
        window_target_report("gpu", 98, 100),
        window_target_line(98, 100)
    );
    assert_eq!(
        window_target_report("gpu", 0, 5),
        window_target_line(0, 5),
        "PQ output on the GPU renderer is a real back-buffer pass"
    );
    assert_eq!(
        window_target_report("opengl", 0, 5),
        "window target: not counted on the opengl renderer, which draws through its own back buffer (5 presents)",
        "OpenGL has no swapchain image to draw into: no 0 of 5"
    );
}

#[test]
fn the_window_target_count_survives_a_renderer_made_again_mid_stream() {
    let mut count = WindowTargetCount::default();
    // The launcher drew 40 frames on the first renderer before the stream.
    for frames in 40..43 {
        count.before_present(0x1000, frames);
        count.after_present(frames + 1);
    }
    assert_eq!((count.direct(), count.presents), (3, 3));
    // Made again for PQ: its count starts at zero, and PQ frames go through the back buffer.
    for _ in 0..2 {
        count.before_present(0x2000, 0);
        count.after_present(0);
    }
    assert_eq!((count.direct(), count.presents), (3, 5));
    // scRGB: straight into the swapchain again.
    for frames in 0..2 {
        count.before_present(0x3000, frames);
        count.after_present(frames + 1);
    }
    assert_eq!((count.direct(), count.presents), (5, 7));
    // Made again at the old address: a count below the last one is another renderer.
    count.before_present(0x3000, 0);
    count.after_present(1);
    assert_eq!((count.direct(), count.presents), (6, 8));
    assert_eq!(
        window_target_line(count.direct(), count.presents),
        "window target: 6 of 8 presents drawn straight into the swapchain, 2 through the back buffer"
    );
}

#[test]
fn the_swapchain_metadata_changes_only_when_it_differs_and_goes_unknown_after_hdr() {
    assert_eq!(
        swapchain_metadata_change::<u8>(None, None),
        None,
        "an SDR stream sends nothing"
    );
    assert_eq!(
        swapchain_metadata_change(Some(Some(1)), None),
        Some(Some(1))
    );
    assert_eq!(
        swapchain_metadata_change(Some(Some(1)), Some(Some(1))),
        None,
        "once"
    );
    assert_eq!(
        swapchain_metadata_change(Some(Some(2)), Some(Some(1))),
        Some(Some(2)),
        "a new peak"
    );
    assert_eq!(
        swapchain_metadata_change(None, Some(Some(2))),
        Some(None),
        "HDR stopped: unknown"
    );
    assert_eq!(
        swapchain_metadata_change::<u8>(None, Some(None)),
        None,
        "unknown once"
    );
    assert_eq!(
        swapchain_metadata_change(Some(None), Some(Some(2))),
        Some(None),
        "zeroed metadata from the host is unknown"
    );
}
use super::input::*;

#[test]
fn a_shortcut_that_cannot_be_sent_says_why() {
    let keys = |list: &[&str]| list.iter().map(|k| k.to_string()).collect::<Vec<_>>();
    assert_eq!(shortcut_refusal(true, false, &keys(&["ALT", "TAB"])), None);
    assert_eq!(
        shortcut_refusal(false, true, &keys(&["ALT", "TAB"])),
        Some("Shortcut was not sent: the stream isn’t taking input right now.")
    );
    assert!(
        shortcut_refusal(true, false, &keys(&["WIN", "D"]))
            .unwrap()
            .contains("Send system keys")
    );
    assert_eq!(shortcut_refusal(true, true, &keys(&["WIN", "D"])), None);
}

/// Desktop never asked for an HDR format, so no host sent it Dolby Vision RPUs and the draw
/// pass's RPU peak was unreachable. It asks as Android does, and stock hosts see nothing new.
#[test]
fn hdr_streams_ask_a_rubylight_host_for_dolby_vision_where_the_rpus_are_read() {
    use rubylight_protocol::hdr::{ALL, DV_81, DV_84, DV_101, HLG, PQ};
    let both = VIDEO_FORMAT_H265
        | VIDEO_FORMAT_H265_MAIN10
        | VIDEO_FORMAT_AV1_MAIN8
        | VIDEO_FORMAT_AV1_MAIN10;
    let hevc = VIDEO_FORMAT_H265 | VIDEO_FORMAT_H265_MAIN10;
    let host = i32::from(ALL);
    // AV1 first, as the handshake takes it, then HEVC; each only where the host offers it.
    assert_eq!(hdr_format(true, host, both, false, true), DV_101);
    assert_eq!(hdr_format(true, host, hevc, false, true), DV_81);
    assert_eq!(
        hdr_format(true, i32::from(PQ | HLG | DV_81), both, false, true),
        DV_81
    );
    // Never profile 8.4 (an HLG base layer) nor HLG: every desktop HDR output takes PQ.
    assert_eq!(
        hdr_format(true, i32::from(PQ | HLG | DV_84), both, false, true),
        0
    );
    // Stock HDR10 for a stock host (no HdrFormats: -1), an SDR stream, packed full chroma,
    // 8-bit formats only, and where nothing reads the RPUs (Linux, SDL drawing on Windows).
    assert_eq!(hdr_format(true, -1, both, false, true), 0);
    assert_eq!(hdr_format(true, 0, both, false, true), 0);
    assert_eq!(hdr_format(false, host, both, false, true), 0);
    assert_eq!(hdr_format(true, host, both, true, true), 0);
    assert_eq!(
        hdr_format(
            true,
            host,
            VIDEO_FORMAT_H265 | VIDEO_FORMAT_AV1_MAIN8,
            false,
            true
        ),
        0
    );
    assert_eq!(hdr_format(true, host, both, false, false), 0);
    #[cfg(not(windows))]
    assert!(
        !reads_dolby_vision(),
        "only the Windows draw pass reads them"
    );
}

#[test]
fn the_hdr_format_choice_masks_what_desktop_asks_for() {
    use nightjar_policy::video_codec::hdr::HdrFormatChoice;
    use rubylight_protocol::hdr::{ALL, DV_101};
    let both = VIDEO_FORMAT_H265_MAIN10 | VIDEO_FORMAT_AV1_MAIN10;
    let asked = |choice: HdrFormatChoice| {
        let settings = Settings {
            hdr: true,
            hdr_format: choice,
            ..Default::default()
        };
        settings_hdr_format(&settings, i32::from(ALL), both, true, false)
    };
    assert_eq!(asked(HdrFormatChoice::Auto), DV_101);
    assert_eq!(asked(HdrFormatChoice::NoDolbyVision), 0);
    assert_eq!(asked(HdrFormatChoice::Hdr10), 0);
}

#[test]
fn the_doctor_offers_no_trial_while_the_client_hint_steers_the_bitrate() {
    let trial = nightjar_policy::health::BitrateTrial::default();
    let offer = |automatic| trial.offer(true, 20_000, true, automatic, false);
    let hint = rate_change::RateChange::new(20_000, 60_000, true, 0, 0);
    let manual = rate_change::RateChange::new(20_000, 60_000, false, 0, 0);
    assert_eq!(
        offer(bitrate_automatic(false, QualityMode::Off, Some(&hint))),
        TrialOffer::None
    );
    assert_eq!(
        offer(bitrate_automatic(false, QualityMode::Off, Some(&manual))),
        TrialOffer::Try
    );
    assert_eq!(
        offer(bitrate_automatic(false, QualityMode::Off, None)),
        TrialOffer::Try
    );
    assert_eq!(
        offer(bitrate_automatic(true, QualityMode::Off, None)),
        TrialOffer::None
    );
    assert_eq!(
        offer(bitrate_automatic(false, QualityMode::Motion, None)),
        TrialOffer::None
    );
}

#[test]
fn each_image_clipboard_refusal_says_its_own_reason() {
    use nightjar_core::http::{Error, ImageClipboardError as E};
    let texts = [
        image_error(E::TooLarge("20 MB".into()), true),
        image_error(E::NotPng("bad header".into()), true),
        image_error(E::NotPng("bad header".into()), false),
        image_error(E::Unsupported, true),
        image_error(E::Unsupported, false),
        image_error(E::Forbidden, false),
        image_error(E::Host(Error::Cancelled), false),
    ];
    assert!(texts[0].contains("too large") && texts[0].contains("20 MB"));
    assert!(texts[1].contains("this device") && texts[1].contains("bad header"));
    assert!(texts[2].contains("The PC sent"));
    assert!(texts[6].contains(&Error::Cancelled.to_string()));
    let distinct: HashSet<&String> = texts.iter().collect();
    assert_eq!(distinct.len(), texts.len(), "{texts:#?}");
}

#[test]
fn the_shortcut_chord_on_the_session_page_leaves_it_for_the_sheet() {
    assert_eq!(
        sheet_chord(false, None, None),
        SheetChord::Open(Sheet::FromChord)
    );
    assert_eq!(
        sheet_chord(true, None, None),
        SheetChord::Open(Sheet::FromMenu)
    );
    assert_eq!(
        sheet_chord(true, Some(Sheet::FromMenu), None),
        SheetChord::Close
    );
    assert_eq!(
        sheet_chord(true, Some(Sheet::FromChord), None),
        SheetChord::Close
    );
    // The sheet draws only without the Session page: the chord there shows it over the
    // controls, so Escape from it goes back to them.
    assert_eq!(
        sheet_chord(true, None, Some(false)),
        SheetChord::Open(Sheet::FromMenu)
    );
    assert_eq!(
        sheet_chord(true, None, Some(true)),
        SheetChord::Stay,
        "a running End or Close game keeps its page"
    );
}

#[test]
fn a_stream_behind_another_window_leaves_the_pointer_and_wheel_alone() {
    // capture_on_focus: captured before it comes to the front.
    assert!(
        !pointer_goes_out(true, false),
        "a pointer over the background window stays the local PC's"
    );
    assert!(pointer_goes_out(true, true));
    assert!(!pointer_goes_out(false, true), "released");
}

#[test]
fn ctrl_alt_backspace_goes_to_the_pc_and_only_ctrl_alt_shift_stays_local() {
    use crate::shortcuts_runtime::ChordSdlExt as _;
    // Ctrl+Alt+Shift is Nightjar's own chord; every other one goes to the PC like any key.
    let local_chord =
        |mods| crate::shortcuts::Chord::nightjar(crate::shortcuts::Key::Tab).held(mods);
    let ctrl_alt = SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LALT.0);
    assert!(
        !local_chord(ctrl_alt),
        "a host's menu chord is not Nightjar's"
    );
    for (system_keys, right_alt_as_meta) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let sent = key_input(
            SDL_SCANCODE_BACKSPACE,
            ctrl_alt,
            system_keys,
            right_alt_as_meta,
            false,
            false,
        )
        .unwrap();
        assert_eq!(
            (sent.code, sent.modifiers),
            (0x08, modifier::CTRL | modifier::ALT)
        );
        // The modifier keys themselves go to the PC too.
        assert!(
            key_input(
                SDL_SCANCODE_LCTRL,
                ctrl_alt,
                system_keys,
                right_alt_as_meta,
                false,
                false
            )
            .is_some()
        );
        assert!(
            key_input(
                SDL_SCANCODE_LALT,
                ctrl_alt,
                system_keys,
                right_alt_as_meta,
                false,
                false
            )
            .is_some()
        );
    }
    assert!(local_chord(SDL_Keymod(ctrl_alt.0 | SDL_KMOD_LSHIFT.0)));
}

#[test]
fn the_wireless_hint_goes_only_to_a_capable_host_on_a_wireless_route_when_the_setting_is_on() {
    assert!(tells_host_wireless(true, true, true));
    assert!(!tells_host_wireless(false, true, true));
    assert!(!tells_host_wireless(true, true, false));
    assert!(!tells_host_wireless(true, false, true));
}

#[test]
fn the_link_speed_hint_is_left_out_when_the_setting_is_off_but_pace_keeps_the_real_speed() {
    // On: the host is told the routed speed.
    let on = link_hints(true, 2500, None, 2100, None);
    assert_eq!(
        on,
        LinkHints {
            link_mbps: 2500,
            sent_link_mbps: 2500,
            pace_mbps: 2100
        }
    );
    // Off: nothing is sent, and the pace stays.
    let off = link_hints(false, 2500, None, 2100, None);
    assert_eq!(
        off,
        LinkHints {
            link_mbps: 2500,
            sent_link_mbps: 0,
            pace_mbps: 2100
        }
    );
    // An unknown speed is never sent, on or off.
    assert_eq!(link_hints(true, 0, None, 0, None).sent_link_mbps, 0);
    // A variable naming the speed wins over the setting, and the pace variable over the measurement.
    let forced = link_hints(false, 2500, Some(1000), 2100, Some(900));
    assert_eq!(
        forced,
        LinkHints {
            link_mbps: 1000,
            sent_link_mbps: 1000,
            pace_mbps: 900
        }
    );
}

#[test]
fn only_a_remote_monitor_session_is_view_only() {
    let settings = Settings::default();
    let config = |role| {
        session_config(
            &settings,
            role,
            StreamConfig::default(),
            Location::Auto,
            true,
        )
    };
    let monitor = config(AppRole::RemoteMonitor);
    assert!(monitor.remote_monitor && !monitor.input_only);
    let stream = config(AppRole::Stream);
    assert!(!stream.remote_monitor && !stream.input_only);
    let input = config(AppRole::InputOnly);
    assert!(!input.remote_monitor && input.input_only);
}

#[test]
fn a_lost_or_reset_render_device_ends_the_stream_saying_why() {
    for kind in [SDL_EVENT_RENDER_DEVICE_RESET, SDL_EVENT_RENDER_DEVICE_LOST] {
        let reason = render_device_ended(kind).expect("ends the stream");
        assert!(
            !Exit::Ended(Some(reason.into())).retryable(true),
            "{reason}"
        );
    }
    assert_eq!(render_device_ended(SDL_EVENT_RENDER_TARGETS_RESET), None);
}

#[test]
fn controllers_reach_the_host_only_when_on_and_not_from_a_remote_monitor() {
    let on = Settings {
        controllers: true,
        ..Settings::default()
    };
    let off = Settings {
        controllers: false,
        ..Settings::default()
    };
    assert!(sends_controllers(&on, AppRole::Stream));
    assert!(sends_controllers(&on, AppRole::InputOnly));
    assert!(!sends_controllers(&on, AppRole::RemoteMonitor));
    assert!(!sends_controllers(&off, AppRole::Stream));
}

/// A co-op stream leaves mouse and keyboard to this device, and says so when they are used; the
/// PC decides that, not the kind of app.
#[test]
fn only_a_stream_the_pc_takes_just_controllers_from_leaves_mouse_and_keyboard_here() {
    use super::controls::no_input_hint;
    assert_eq!(no_input_hint(AppRole::Stream, false), None);
    assert_eq!(no_input_hint(AppRole::InputOnly, false), None);
    let coop = no_input_hint(AppRole::Stream, true);
    assert!(coop.is_some());
    assert_ne!(coop, no_input_hint(AppRole::RemoteMonitor, false));
}

/// The on-screen controller and the taps of an iPhone or iPad take the same fingers as the picture:
/// a co-op stream captures nothing, and without them a phone without a controller plays nothing.
#[test]
fn a_phones_fingers_play_in_a_co_op_stream_while_its_game_is_in_front() {
    use super::controls::in_game;
    use super::input::fingers_go_out;
    let fingers = |own_touch: bool, wanted: bool, controllers_only: bool| {
        let captured = wanted && !controllers_only;
        let in_game = in_game(wanted, captured, controllers_only);
        fingers_go_out(own_touch, captured, in_game)
    };
    assert!(fingers(true, true, true));
    assert!(!fingers(true, false, true), "the Control Center is open");
    assert!(
        !fingers(false, true, true),
        "elsewhere a touch is the PC's mouse or finger"
    );
    for own_touch in [false, true] {
        assert!(fingers(own_touch, true, false));
        assert!(!fingers(own_touch, false, false));
    }
    // A view-only monitor or Microphone only wants them as well, and gets none.
    assert!(!in_game(true, false, false));
}

/// A reconnect keeps the bitrate the stream settled on: an automatic cut is where automatic
/// bitrate starts again on an automatic reconnect, below the same ceiling; a bitrate the player
/// set is the plan's own and no cut is carried with it.
#[test]
fn a_reconnect_keeps_the_bitrate_the_stream_settled_on() {
    assert_eq!(
        reconnect_bitrate_start(true, true, false, 12_000),
        Some(12_000)
    );
    assert_eq!(
        reconnect_bitrate_start(false, true, false, 12_000),
        None,
        "a Reconnect the player pressed"
    );
    assert_eq!(
        reconnect_bitrate_start(true, false, false, 12_000),
        None,
        "automatic bitrate did not own the rate"
    );
    assert_eq!(
        reconnect_bitrate_start(true, true, true, 12_000),
        None,
        "the player's bitrate is in the settings"
    );
    assert_eq!(reconnect_bitrate_start(true, true, false, 0), None);
    assert_eq!(automatic_bitrate_start(30_000, Some(12_000)), 12_000);
    assert_eq!(
        automatic_bitrate_start(20_000, Some(30_000)),
        20_000,
        "never above the encoder's rate"
    );
    assert_eq!(automatic_bitrate_start(30_000, None), 30_000);
    assert_eq!(automatic_bitrate_start(30_000, Some(0)), 30_000);
}

#[test]
fn fixed_engine_defaults_reach_the_session_config() {
    let on = session_config(
        &Settings::default(),
        AppRole::Stream,
        StreamConfig::default(),
        Location::Local,
        true,
    );
    assert!(
        on.unbatched_input
            && on.network_priority
            && on.receive_decode_priority
            && on.receive_coalescing
    );
    assert_eq!(
        on.decode_queue_bound,
        nightjar_policy::settings_catalog_gen::DECODE_QUEUE_FRAMES_DEFAULT as usize
    );
    assert_eq!(
        (on.location, on.network_grace),
        (Location::Local, Duration::from_millis(3000))
    );
    let zero_grace = Settings {
        network_grace_ms: 0,
        ..Default::default()
    };
    assert_eq!(
        session_config(
            &zero_grace,
            AppRole::Stream,
            StreamConfig::default(),
            Location::Auto,
            true
        )
        .network_grace,
        Duration::ZERO
    );
    let enthusiast = Settings {
        frame_pacing: crate::config::FramePacing::Latency,
        vsync: false,
        ..Default::default()
    };
    assert_eq!(
        session_config(
            &enthusiast,
            AppRole::Stream,
            StreamConfig::default(),
            Location::Local,
            true
        )
        .decode_queue_bound,
        2
    );
}

#[test]
fn roaming_follows_the_settings_and_needs_mobile_data_without_the_watcher() {
    let on = session_config(
        &Settings::default(),
        AppRole::Stream,
        StreamConfig::default(),
        Location::Auto,
        true,
    )
    .roaming;
    assert_eq!(
        on,
        RoamingConfig {
            enabled: true,
            metered: false,
            platform_hints: true
        }
    );
    let metered = Settings {
        roaming_metered: true,
        ..Default::default()
    };
    assert_eq!(
        roaming_config(&metered, true),
        RoamingConfig {
            enabled: true,
            metered: true,
            platform_hints: true
        }
    );
    // Without the watcher a metered network looks like any other.
    assert!(!roaming_config(&Settings::default(), false).enabled);
    assert_eq!(
        roaming_config(&metered, false),
        RoamingConfig {
            enabled: true,
            metered: true,
            platform_hints: false
        }
    );
    let off = Settings {
        client_roaming: false,
        roaming_metered: true,
        ..Default::default()
    };
    assert!(!roaming_config(&off, true).enabled && !roaming_config(&off, false).enabled);
}

#[test]
fn every_tearing_vrr_stream_checks_its_display_not_only_the_beam_race() {
    let checks = |settings: &Settings, tearing: bool, forced: Option<bool>| {
        let (pacing, vrr) = present::pacing(settings, tearing);
        checks_display_for_vrr(vrr, pacing, present::without_vrr(settings), forced)
    };
    // The default settings: VRR on, the swap chain tears, Real VRR.
    assert!(
        checks(&Settings::default(), true, None),
        "a fixed refresh display would tear on every present unchecked"
    );
    assert!(
        checks(
            &Settings {
                vsync: false,
                ..Default::default()
            },
            true,
            None
        ),
        "host times turn immediate"
    );
    // Nothing to check: V-Sync already waits, VRR is off, or the chain cannot tear.
    assert!(!checks(&Settings::default(), false, None));
    let off = Settings {
        vrr: false,
        vsync: false,
        ..Default::default()
    };
    assert_eq!(present::pacing(&off, true).0, PacingMode::Immediate);
    assert!(
        !checks(&off, true, None),
        "tearing asked for without VRR is the user's choice"
    );
    assert!(
        !checks(&Settings::default(), true, Some(false)),
        "NIGHTJAR_VRR_CHECK=0"
    );
    assert!(checks(&Settings::default(), true, Some(true)));
}

/// The bug: with V-Sync off a VRR stream on Wayland stayed on MAILBOX on a fixed refresh
/// display, unchecked. The check now runs for its present mode.
#[test]
fn a_vrr_stream_without_v_sync_checks_its_display_for_the_present_mode() {
    let (pacing, vrr) = (PacingMode::Immediate, true);
    let pacing_check = checks_display_for_vrr(vrr, pacing, PacingMode::Immediate, None);
    assert!(!pacing_check);
    assert!(
        checks_display_for_present_mode(vrr, pacing, pacing_check, true, None),
        "Wayland keeps MAILBOX for VRR"
    );
    assert!(
        !checks_display_for_present_mode(vrr, pacing, pacing_check, false, None),
        "IMMEDIATE already (X11, gamescope)"
    );
    assert!(
        !checks_display_for_present_mode(vrr, pacing, pacing_check, true, Some(false)),
        "NIGHTJAR_VRR_CHECK=0"
    );
    assert!(
        !checks_display_for_present_mode(vrr, pacing, true, true, None),
        "the pacing check reads it already"
    );
    assert!(
        !checks_display_for_present_mode(false, pacing, false, true, None),
        "no VRR, no MAILBOX"
    );
    assert!(
        !checks_display_for_present_mode(vrr, PacingMode::Vsync, false, true, None),
        "V-Sync is FIFO"
    );
    let vrr_pacing = present::VrrPacing::new(
        false,
        PacingMode::Immediate,
        present::VrrSync::Off,
        PacingMode::Immediate,
    )
    .with_present_check(true);
    assert_eq!(display_probe(&vrr_pacing), Some("display check"));
}

#[test]
fn the_scan_line_is_read_for_the_display_check_and_vrr_sync_scan() {
    use present::{VrrPacing, VrrSync};
    let vrr = |check, sync| VrrPacing::new(check, PacingMode::Vsync, sync, PacingMode::Immediate);
    assert_eq!(
        display_probe(&vrr(true, VrrSync::Off)),
        Some("display check"),
        "every VRR stream that tears"
    );
    // NIGHTJAR_VRR_SYNC=scan waits on the beam, so it reads the scan line with the check off.
    assert_eq!(
        display_probe(&vrr(false, VrrSync::Scan)),
        Some("display check")
    );
    assert_eq!(
        display_probe(&vrr(false, VrrSync::Blank)),
        Some("display check"),
        "blank reads the scan line too"
    );
    assert_eq!(
        display_probe(&vrr(false, VrrSync::Present1)),
        None,
        "present1 reads no beam"
    );
    assert_eq!(
        display_probe(&vrr(false, VrrSync::Off)),
        None,
        "a default stream without VRR does none of it"
    );
}

#[test]
fn the_pacing_line_says_why_a_vrr_stream_waits_for_the_refresh() {
    assert_eq!(
        pacing_label(PacingMode::Vsync, true),
        "V-Sync: this display does not refresh on present"
    );
    assert_eq!(
        pacing_label(PacingMode::Vsync, false),
        "V-Sync",
        "V-Sync the settings asked for"
    );
    assert_eq!(
        pacing_label(PacingMode::Immediate, true),
        "Immediate: this display does not refresh on present",
        "V-Sync off in the settings"
    );
    assert_eq!(pacing_label(PacingMode::Immediate, false), "Immediate");
}

#[test]
fn the_network_watcher_runs_for_the_stream_and_stops_with_it() {
    use std::sync::mpsc::RecvTimeoutError;
    let shared = Shared::new(Arc::new(|| {}), 8);
    // Kept whether the host roams or not: a lost network's return reconnects every stream.
    let (watch, ended) = crate::network::RoamWatch::idle();
    keep_roam_watch(&shared, Some(watch));
    assert!(lock(&shared.roam_watch).is_some());
    assert_eq!(ended.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty));
    lock(&shared.roam_watch).take();
    assert_eq!(
        ended.recv_timeout(Duration::from_secs(5)),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn early_decode_without_records_is_reported_not_silent() {
    assert_eq!(early_state(false, true, true), EarlyState::Off);
    assert_eq!(early_state(true, false, false), EarlyState::Off);
    assert_eq!(early_state(true, true, true), EarlyState::On);
    // The 0-frames-decoded-ahead runs: asked for, PyroWave, but the host never offered records.
    assert_eq!(early_state(true, true, false), EarlyState::NoRecords);
}

#[test]
fn the_environment_switches_take_a_few_spellings_and_refuse_the_rest() {
    for on in ["1", "true", "TRUE", "yes", "On", " 1 "] {
        assert_eq!(flag_value(on), Some(true), "{on:?}");
    }
    for off in ["0", "false", "No", "OFF"] {
        assert_eq!(flag_value(off), Some(false), "{off:?}");
    }
    // Not a switch: said on stderr by `env_flag` and ignored, so the setting decides.
    for junk in ["", "2", "ture", "enable", "1 0"] {
        assert_eq!(flag_value(junk), None, "{junk:?}");
    }
}

#[test]
fn draws_overlay_meshes_covers_curtain_suspend_banner_mute_badge_and_prompt_modes() {
    assert!(!draws_overlay_meshes(
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        AppRole::Stream
    ));
    assert!(!draws_overlay_meshes(
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        AppRole::RemoteMonitor
    ));
    assert!(draws_overlay_meshes(
        true,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        AppRole::Stream
    ));
    assert!(draws_overlay_meshes(
        false,
        true,
        false,
        false,
        false,
        false,
        false,
        false,
        AppRole::Stream
    ));
    assert!(
        draws_overlay_meshes(
            false,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            AppRole::Stream
        ),
        "Quick Suspend banner"
    );
    assert!(draws_overlay_meshes(
        false,
        false,
        false,
        true,
        false,
        false,
        false,
        false,
        AppRole::Stream
    ));
    assert!(
        draws_overlay_meshes(
            false,
            false,
            false,
            false,
            true,
            false,
            false,
            false,
            AppRole::Stream
        ),
        "Launch Curtain"
    );
    assert!(
        draws_overlay_meshes(
            false,
            false,
            false,
            false,
            false,
            true,
            false,
            false,
            AppRole::Stream
        ),
        "Mic-only prompt"
    );
    assert!(
        draws_overlay_meshes(
            false,
            false,
            false,
            false,
            false,
            false,
            false,
            true,
            AppRole::Stream
        ),
        "The mute or software badge must enable the overlay plane on Linux KMS"
    );
    assert!(draws_overlay_meshes(
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        false,
        AppRole::InputOnly
    ));
}

#[test]
fn draws_overlay_meshes_shows_virtual_keyboard_and_agent_banner_alone() {
    // Stats, toast, suspend banner, Control Center, curtain, mic-only, and mute badge are all off.
    assert!(
        !draws_overlay_meshes(
            false,
            false,
            false,
            false,
            false,
            false,
            interactive_hud_visible(false, false),
            false,
            AppRole::Stream,
        ),
        "no overlay plane when both virtual keyboard and agent banner are hidden"
    );
    assert!(
        draws_overlay_meshes(
            false,
            false,
            false,
            false,
            false,
            false,
            interactive_hud_visible(true, false),
            false,
            AppRole::Stream,
        ),
        "virtual keyboard alone must keep Linux KMS overlay meshes enabled"
    );
    assert!(
        draws_overlay_meshes(
            false,
            false,
            false,
            false,
            false,
            false,
            interactive_hud_visible(false, true),
            false,
            AppRole::Stream,
        ),
        "MCP agent banner alone must keep Linux KMS overlay meshes enabled"
    );
    assert!(
        draws_overlay_meshes(
            false,
            false,
            false,
            false,
            false,
            false,
            interactive_hud_visible(true, true),
            false,
            AppRole::Stream,
        ),
        "both interactive HUD elements visible must keep overlay meshes enabled"
    );
}

#[test]
fn sc26_live_forwarding_suppressed_while_virtual_keyboard_open_and_restored_on_close() {
    assert!(
        sc26_live_forwarding_allowed(false, false, false, true, false),
        "focused stream with virtual keyboard closed allows live SC26 HID forwarding"
    );
    assert!(
        !sc26_live_forwarding_allowed(false, false, true, true, false),
        "open virtual keyboard must suppress live SC26 HID forwarding while focused"
    );
    assert!(
        !sc26_live_forwarding_allowed(false, false, true, true, true),
        "open virtual keyboard must suppress live SC26 HID forwarding even with background_controllers"
    );
    assert!(
        !sc26_live_forwarding_allowed(true, false, false, true, true),
        "Control Center open suppresses live SC26 HID forwarding"
    );
    assert!(
        !sc26_live_forwarding_allowed(false, true, false, true, true),
        "launch curtain down suppresses live SC26 HID forwarding"
    );
    assert!(
        sc26_live_forwarding_allowed(false, false, false, false, true),
        "closing virtual keyboard restores live SC26 HID forwarding for background controllers"
    );
}

#[test]
fn a_trigger_pulled_in_a_menu_or_another_window_is_not_the_pcs() {
    // Nightjar's menu has the controllers, in the background too.
    assert!(sc26_away(true, true, false) && sc26_away(true, false, true));
    assert!(sc26_away(false, false, false));
    assert!(!sc26_away(false, true, false) && !sc26_away(false, false, true));
}

#[test]
fn unfocused_local_stream_actions_are_blocked_even_with_background_controllers() {
    use crate::gamepad::Action;

    // Live gameplay forwarding stays allowed when background_controllers is explicitly enabled...
    assert!(sc26_live_forwarding_allowed(
        false, false, false, false, true
    ));
    // ...but Launch Curtain, SC26 Menu/Quit chords, controller-mouse toggle, and held Guide
    // menu triggers stay strictly gated on actual window focus (`nightjar#429`).
    assert!(!local_controller_action_allowed(false));
    assert!(local_controller_action_allowed(true));

    assert_eq!(local_controller_action(Some(Action::Menu), false), None);
    assert_eq!(local_controller_action(Some(Action::Quit), false), None);
    assert_eq!(
        local_controller_action(Some(Action::Mouse(true)), false),
        None
    );
    assert_eq!(
        local_controller_action(Some(Action::Menu), true),
        Some(Action::Menu)
    );
    assert_eq!(
        local_controller_action(Some(Action::Quit), true),
        Some(Action::Quit)
    );

    assert!(!local_guide_menu_allowed(true, false));
    assert!(local_guide_menu_allowed(true, true));
    assert!(!local_guide_menu_allowed(false, true));
}

/// In Game Mode, Steam's sidebar and on-screen keyboard take the controllers while the stream's
/// window keeps the input focus.
#[test]
fn a_steam_overlay_takes_the_controllers_from_a_focused_stream_until_it_closes() {
    use crate::gamepad::Action;
    use crate::handheld::overlay;

    for open in [false, true, false] {
        overlay::set_for_test(open);
        assert_eq!(overlay::take_opened(), open, "told once");
        assert!(!overlay::take_opened());
        let gate = controller_gate(true, true, false);
        assert_eq!((gate.stream, gate.focused), (!open, !open));
        // "Background controller input" still plays on under it...
        let gate = controller_gate(true, true, true);
        assert!(gate.stream);
        assert!(sc26_live_forwarding_allowed(
            false,
            false,
            false,
            gate.focused,
            true
        ));
        // ...but nothing pressed in the overlay reaches Nightjar's own menus.
        assert_eq!(
            local_controller_action(Some(Action::Menu), gate.focused).is_some(),
            !open
        );
        assert_eq!(local_guide_menu_allowed(true, gate.focused), !open);
        // An unfocused window never has them, overlay or not, and a stream without controllers
        // sends none.
        assert!(!controller_gate(false, true, false).stream);
        assert!(!controller_gate(false, true, true).focused);
        assert!(!controller_gate(true, false, true).stream);
    }
}

#[test]
fn capture_after_menu_close_stays_off_when_virtual_keyboard_is_visible() {
    assert!(capture_after_menu_close(false, false, Some(true)));
    assert!(capture_after_menu_close(false, false, None));
    assert!(!capture_after_menu_close(false, false, Some(false)));
    assert!(!capture_after_menu_close(true, false, Some(true)));
    assert!(
        !capture_after_menu_close(false, true, Some(true)),
        "closing Control Center while virtual keyboard remains visible must stay uncaptured"
    );
}

#[test]
fn explicit_pointer_capture_waits_for_the_last_overlay_and_respects_the_curtain() {
    for curtain in [false, true] {
        let mut state = OverlayCaptureState::default();
        assert_eq!(state.set_menu(true, false, curtain), Some(false));
        state.note_explicit_capture(true);
        assert_eq!(
            state.set_virtual_keyboard(true, false, curtain),
            Some(false)
        );
        assert_eq!(state.set_menu(false, false, curtain), Some(false));
        assert_eq!(
            state.set_virtual_keyboard(false, false, curtain),
            Some(!curtain)
        );
    }
}

#[test]
fn overlay_capture_state_preserves_released_input_across_nested_vk_and_menu() {
    let mut state = OverlayCaptureState::default();

    // 1. User released input manually (`captured = false`).
    let mut captured = false;

    // 2. Host focuses text field -> VK auto-opens, saving pre-overlay `false`.
    assert_eq!(
        state.set_virtual_keyboard(true, captured, false),
        Some(false)
    );
    captured = false;
    assert_eq!(state.pre_overlay_capture(), Some(false));

    // 3. User opens Control Center while VK is open -> pre-overlay stays `false`.
    assert_eq!(state.set_menu(true, captured, false), Some(false));
    captured = false;
    assert_eq!(state.pre_overlay_capture(), Some(false));

    // 4. Host lowers text field while Control Center is still open -> VK closes WITHOUT
    //    dropping `pre_overlay_capture = Some(false)`.
    assert_eq!(
        state.set_virtual_keyboard(false, captured, false),
        Some(false)
    );
    captured = false;
    assert_eq!(state.pre_overlay_capture(), Some(false));

    // 5. User closes Control Center -> restores `false` (input remains released!).
    assert_eq!(state.set_menu(false, captured, false), Some(false));
    assert!(!state.any_open());
    assert_eq!(state.pre_overlay_capture(), None);
}

#[test]
fn overlay_capture_state_restores_capture_when_captured_before_nested_vk_and_menu() {
    let mut state = OverlayCaptureState::default();

    // Captured before VK auto-opens -> Control Center opens -> host lowers field -> Control Center closes => recaptures!
    assert_eq!(state.set_virtual_keyboard(true, true, false), Some(false));
    assert_eq!(state.set_menu(true, false, false), Some(false));
    assert_eq!(state.set_virtual_keyboard(false, false, false), Some(false));
    assert_eq!(state.set_menu(false, false, false), Some(true));
    assert!(!state.any_open());

    // Launch curtain lifts while Control Center is open -> closing Control Center captures.
    assert_eq!(state.set_menu(true, false, true), Some(false));
    state.on_curtain_lifted();
    assert_eq!(state.set_menu(false, false, false), Some(true));
}

#[test]
fn only_a_menu_that_gives_the_mouse_back_has_it() {
    let mut state = OverlayCaptureState::default();
    assert!(!state.menu_has_mouse());
    let _ = state.set_menu(true, true, false);
    assert!(state.menu_has_mouse());
    // An agent moves the PC's mouse: its cursor has to be seen.
    let _ = state.set_agent_banner(true, false, false);
    assert!(!state.menu_has_mouse());
    let _ = state.set_agent_banner(false, false, false);
    assert!(state.menu_has_mouse());
    // The player freed the mouse from the menu.
    state.note_explicit_capture(false);
    assert!(!state.menu_has_mouse());
    let _ = state.set_menu(false, false, false);

    // Already free before the menu opened.
    let _ = state.set_menu(true, false, false);
    assert!(!state.menu_has_mouse());
    let _ = state.set_menu(false, false, false);
    assert!(!state.menu_has_mouse());
}

#[test]
fn overlay_capture_state_releases_and_restores_across_radial_wheel_and_nested_menu() {
    let mut state = OverlayCaptureState::default();

    // Captured stream opens Radial Wheel -> releases capture, closing restores capture.
    assert_eq!(state.set_radial_wheel(true, true, false), Some(false));
    assert_eq!(state.set_radial_wheel(true, false, false), None);
    assert_eq!(state.pre_overlay_capture(), Some(true));
    assert_eq!(state.set_radial_wheel(false, false, false), Some(true));
    assert!(!state.any_open());

    // Radial Wheel opens Control Center before closing -> capture stays off until Control Center closes.
    assert_eq!(state.set_radial_wheel(true, true, false), Some(false));
    assert_eq!(state.set_menu(true, false, false), Some(false));
    assert_eq!(state.set_radial_wheel(false, false, false), Some(false));
    assert!(state.any_open());
    assert_eq!(state.set_menu(false, false, false), Some(true));
    assert!(!state.any_open());

    // Uncaptured stream opening/closing Radial Wheel preserves uncaptured state.
    assert_eq!(state.set_radial_wheel(true, false, false), Some(false));
    assert_eq!(state.set_radial_wheel(false, false, false), Some(false));
    assert!(!state.any_open());
}

#[test]
fn the_question_about_a_usb_device_gives_the_mouse_back_with_its_answer() {
    let mut state = OverlayCaptureState::default();
    assert_eq!(state.set_question(true, true, false), Some(false));
    assert_eq!(state.set_question(true, false, false), None);
    assert_eq!(state.set_question(false, false, false), Some(true));

    // The Control Center opened from it keeps the mouse until it closes too.
    assert_eq!(state.set_question(true, true, false), Some(false));
    assert_eq!(state.set_menu(true, false, false), Some(false));
    assert_eq!(state.set_question(false, false, false), Some(false));
    assert_eq!(state.set_menu(false, false, false), Some(true));
}

#[test]
fn passive_overlay_updates_ride_incoming_pictures_with_idle_fallback() {
    let start = Instant::now();
    let mut pending = None;

    // Video stream: passive 1 Hz update does not demand an immediate mid-refresh redraw.
    assert!(!schedule_overlay_redraw(true, false, start, &mut pending));
    assert_eq!(pending, Some(start + OVERLAY_IDLE_REDRAW));
    assert!(!take_due_overlay_redraw(
        true,
        start + Duration::from_millis(16),
        &mut pending
    ));

    // When a video frame presents at +16 ms, `present()` clears `pending`; no extra redraw fires at +100 ms.
    pending = None;
    assert!(!take_due_overlay_redraw(
        true,
        start + OVERLAY_IDLE_REDRAW,
        &mut pending
    ));

    // Static / stalled stream: if no frame arrives within 100 ms, the fallback redraw fires once.
    assert!(!schedule_overlay_redraw(true, false, start, &mut pending));
    assert!(take_due_overlay_redraw(
        true,
        start + OVERLAY_IDLE_REDRAW,
        &mut pending
    ));
    assert_eq!(pending, None);

    // Input-only / mic-only sessions have no video pictures, so updates redraw immediately.
    assert!(schedule_overlay_redraw(true, true, start, &mut pending));
    assert_eq!(pending, None);
}
