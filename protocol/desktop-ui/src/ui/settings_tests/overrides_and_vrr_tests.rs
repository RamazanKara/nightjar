//! Settings tests for section keys, debug rows, VRR gating, overrides, controllers, and bitrate choices.

use super::*;

#[test]
fn vrr_only_falls_back_for_a_window_that_can_actually_be_windowed() {
    use crate::{config::WindowMode, platform_hooks::PlatformHooks};

    let desktop = PlatformHooks::default();
    assert!(desktop.windowed_stream(WindowMode::Windowed));
    assert!(!desktop.windowed_stream(WindowMode::Borderless));
    let fullscreen = PlatformHooks {
        fills_screen: || true,
        ..desktop
    };
    assert!(!fullscreen.windowed_stream(WindowMode::Windowed));
}

/// The profile notice's line sits beside its button's middle, not at the button's top.
#[test]
fn the_profile_notice_lines_up_with_its_button() {
    let mut f = settings_with(Settings::default());
    let travel =
        f.l.profiles
            .create(
                "Travel",
                serde_json::from_str(r#"{"bitrate_kbps":20000}"#).unwrap(),
            )
            .unwrap();
    f.l.profiles.active = Some(travel);
    in_section(&mut f, "Audio");
    let at = |text: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t.starts_with(text))
            .unwrap_or_else(|| panic!("{text}: {:?}", f.drawn))
            .1
            .center()
            .y
    };
    let (line, button) = (
        at("Streams on this network use the profile Travel."),
        at("Manage profiles"),
    );
    assert!(
        (line - button).abs() < 2.0,
        "the notice at {line}, its button at {button}"
    );
}

/// SECTION_KEYS lists every setting row in the order drawn with the folds open, so a PC's count
/// and Reset all miss none.
#[test]
fn the_section_key_table_is_what_the_page_draws() {
    // Every setting another one shows on.
    let changed = Settings {
        bitrate_kbps: 30_000,
        adaptive_quality: crate::config::QualityMode::Motion,
        upscaling: crate::config::Upscaling::Fsr1,
        virtual_display: true,
        controller_mouse: true,
        gamepad_radial_wheel: true,
        microphone: true,
        overlay: true,
        overlay_mode: crate::config::OverlayMode::Compact,
        client_command_start: "echo hi".into(),
        client_roaming: true,
        dual_screen: true,
        mcp_allow_requests: true,
        pyrowave_decoder: crate::config::PyroWaveDecoder::Gpu,
        decoder: DecoderPreference::Software,
        ..Settings::default()
    };
    let only_here = |key: &str, vrr: bool| match key {
        "check_updates" | "beta_releases" => (crate::platform_hooks::hooks().self_update_checks)(),
        // With PyroWave as the codec only, which hides the other decoder's row, or where the
        // fixture's value is not the default (a Mac with an Intel processor).
        "pyrowave_decoder" => {
            Settings::default().pyrowave_decoder != crate::config::PyroWaveDecoder::Gpu
        }
        // They need HDR, which hides Less color banding.
        "hdr_desktop_brightness" | "hdr_format" => false,
        // Only on a Windows screen that can show HDR (`Launcher::hdr_switchable`).
        "hdr_screen_switch" => false,
        // A PC's own settings, for a host that reports them (NvidiaEnhancements).
        "rtx_hdr" | "rtx_video" => false,
        // Only where a saved PC offers more than stock packets; the fixture PC has no serverinfo.
        "jumbo_frames" => false,
        "frame_pacing" => !vrr,
        "fractional_vsync" => fractional_vsync_applies(&video_driver()),
        "renderer" | "display_output" => cfg!(target_os = "linux"),
        "sound_quality" => cfg!(target_os = "linux"),
        "amd_low_latency_decode" => (crate::platform_hooks::hooks().amd_graphics)(),
        "local_steam_buttons" => cfg!(target_os = "linux"),
        "steam_game_layout" => (crate::platform_hooks::hooks().launched_in_steam)(),
        "sound_period" => (crate::platform_hooks::hooks().sound_period)(),
        "steam_controller_direct" => {
            cfg!(any(target_os = "linux", windows, target_os = "macos"))
        }
        "amd_stable_clocks" => (crate::platform_hooks::hooks().amd_stable_clocks)(),
        "native_decoding" => !cfg!(target_os = "macos"),
        "swap_macos_modifiers" => cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )),
        "macos_command_key" | "mic_input_channel" | "shift_wheel_vertical" | "raw_mouse" => {
            cfg!(target_os = "macos")
        }
        "mac_vrr_awake_core" => cfg!(all(target_os = "macos", target_arch = "aarch64")) && vrr,
        "siri_remote_use" => cfg!(target_os = "tvos"),
        "webos_root_tune" => false,
        "webos_game_mode" => false,
        "graphics_card" => graphics_card_here(),
        other if crate::ui::settings::ios::is_ios_only(other) => cfg!(target_os = "ios"),
        _ => true,
    };
    for vrr in [false, true] {
        let mut f = settings_with(Settings {
            vrr,
            ..changed.clone()
        });
        f.l.tearing_supported = true;
        open_folds(&mut f);
        for (at, section) in SETTINGS_SECTIONS.iter().enumerate() {
            f.l.settings_view.section = section;
            f.settle();
            let mut drawn = setting_keys(&f);
            drawn.dedup();
            if *section == "Quick settings" {
                assert_eq!(
                    drawn,
                    [
                        "simple_smoothness",
                        "bitrate_kbps",
                        "simple_picture",
                        "simple_hdr",
                        "audio",
                        "microphone",
                        "controllers"
                    ],
                    "the projection borrows only the everyday rows"
                );
                continue;
            }
            let listed: Vec<&str> = SECTION_KEYS[at]
                .iter()
                .map(|keys| keys[0])
                .filter(|k| only_here(k, vrr))
                .collect();
            let mut listed = listed;
            if *section == "Controller" {
                // The rows of the part chosen on the picture come first.
                let part = f.l.settings_view.studio.part.rows();
                listed.sort_by_key(|key| !part.contains(key));
            }
            assert_eq!(drawn, listed, "{section}, VRR {vrr}");
        }
    }
}

#[test]
fn webos_private_networks_only_offer_the_device_internet_switch() {
    for internet_play in [true, false] {
        let mut f = settings_with(Settings {
            internet_play,
            ..Settings::default()
        });
        f.l.tv = true;
        let id = f.hosts.list[0].id;
        f.l.edit_overrides =
            serde_json::from_value(serde_json::json!({"internet_play": !internet_play})).unwrap();
        for screen in [Screen::Settings, Screen::HostSettings(id)] {
            f.l.go(screen);
            f.l.settings_view.section = "Streaming";
            open_folds(&mut f);
            for query in ["", "internet"] {
                f.l.settings_view.query = query.into();
                f.settle();
                assert_eq!(
                    setting_keys(&f).contains(&"internet_play"),
                    screen == Screen::Settings,
                    "{screen:?}, query={query:?}, device={internet_play}"
                );
            }
            f.l.settings_view.query.clear();
        }
    }
}

/// A PC's, game's and profile's own page shows only settings read from there, while browsing and in
/// the search: the main settings alone keep the app's own, and Wake-on-LAN and Play over the
/// internet matter before a game of the PC is chosen.
#[test]
fn a_pcs_games_and_profiles_pages_show_only_what_can_differ_there() {
    use crate::config::{DESKTOP_OVERRIDE_KEYS, DESKTOP_SETTING_KEYS};
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    let id = f.hosts.list[0].id;
    let profile = f.l.profiles.create("Couch", Overrides::default()).unwrap();
    // Words the rows below are found by, with every other row they bring.
    let words = [
        "wake",
        "internet",
        "control center size",
        "mute in background",
        "sounds",
        "mcp",
        "language",
    ];
    for (page, wake, internet) in [
        (Screen::Settings, true, true),
        (Screen::HostSettings(id), true, true),
        (Screen::ProfileSettings(profile), true, false),
        (Screen::AppSettings(id), false, false),
    ] {
        f.l.go(page);
        let mut drawn = Vec::new();
        for section in SETTINGS_SECTIONS {
            if page != Screen::Settings && matches!(section, "App" | "Quick settings") {
                continue;
            }
            f.l.settings_view.section = section;
            f.settle();
            drawn.extend(setting_keys(&f));
        }
        for query in words {
            f.l.settings_view.query = query.into();
            f.settle();
            drawn.extend(setting_keys(&f));
        }
        f.l.settings_view.query.clear();
        if page != Screen::Settings {
            for key in &drawn {
                assert!(
                    DESKTOP_OVERRIDE_KEYS.contains(key) || !DESKTOP_SETTING_KEYS.contains(key),
                    "{page:?} shows {key}, which only the main settings hold"
                );
            }
        }
        for (key, there) in [
            ("wake_on_lan", wake),
            ("internet_play", internet),
            ("control_center_scale", page == Screen::Settings),
            ("mute_on_focus_loss", true),
        ] {
            assert_eq!(drawn.contains(&key), there, "{page:?}: {key}");
        }
    }
}

/// Each decoder's row stands there with the codecs it decodes; 10-bit SDR isn't PyroWave's.
#[test]
fn pyrowave_brings_its_own_decoder_and_takes_10_bit_sdr_along() {
    for (codec, pyrowave) in [
        (crate::config::CodecPreference::Auto, false),
        (crate::config::CodecPreference::PyroWave, true),
    ] {
        let mut f = settings_with(Settings {
            codec,
            ..Settings::default()
        });
        open_folds(&mut f);
        in_section(&mut f, "Debug");
        let debug = setting_keys(&f);
        assert_eq!(debug.contains(&"pyrowave_decoder"), pyrowave, "{debug:?}");
        assert_eq!(debug.contains(&"decoder"), !pyrowave, "{debug:?}");
        in_section(&mut f, "Expert");
        let video = setting_keys(&f);
        assert_eq!(video.contains(&"sdr_10bit"), !pyrowave, "{video:?}");
    }
}

/// The settings for developers and diagnosis sit in Debug, the last section, and in no other, on
/// the main settings and a PC's own; the search still finds them there. Advanced holds the
/// global renderer / display output / API key settings; Video position stays in Display & image.
#[test]
fn the_developer_rows_and_diagnostics_are_in_debug() {
    const DEBUG: [&str; 2] = ["error_correction", "decoder"];
    assert_eq!(SETTINGS_SECTIONS.last(), Some(&"Debug"));
    let wanted = DEBUG.to_vec();
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    let id = f.hosts.list[0].id;
    for screen in [Screen::Settings, Screen::HostSettings(id)] {
        f.l.go(screen);
        for section in SETTINGS_SECTIONS {
            if screen != Screen::Settings && matches!(section, "App" | "Quick settings") {
                continue;
            }
            f.l.settings_view.section = section;
            f.settle();
            let drawn = setting_keys(&f);
            match section {
                "Debug" => assert_eq!(drawn, wanted, "{screen:?}: Debug holds exactly these"),
                _ => assert!(
                    !drawn.iter().any(|k| DEBUG.contains(k)),
                    "{screen:?} {section}: {drawn:?}"
                ),
            }
            assert_eq!(
                drawn.contains(&"align_video_top"),
                section == "Display & image",
                "{screen:?} {section}: {drawn:?}"
            );
            // Full color range is a display-matching choice: Display & image, not Debug.
            assert_eq!(
                drawn.contains(&"full_range"),
                section == "Display & image",
                "{screen:?} {section}: {drawn:?}"
            );
            if section == "Expert" {
                assert!(drawn.contains(&"codec") && drawn.contains(&"sdr_10bit"));
                // The renderer and display output are Linux's choices for the whole app.
                assert_eq!(
                    drawn.contains(&"renderer"),
                    cfg!(target_os = "linux") && screen == Screen::Settings,
                    "{drawn:?}"
                );
                assert_eq!(
                    drawn.contains(&"display_output"),
                    cfg!(target_os = "linux") && screen == Screen::Settings,
                    "{drawn:?}"
                );
                assert!(!drawn.contains(&"amd_low_latency_decode"), "{drawn:?}");
                assert!(!drawn.contains(&"cursor_shapes"), "{screen:?}: {drawn:?}");
            }
        }
    }
    f.l.go(Screen::Settings);
    for (query, row) in [
        ("error correction", "Error correction (FEC)"),
        ("video decoding", "Video decoding"),
    ] {
        f.l.settings_view.query = query.into();
        f.settle();
        // A search lists "Debug" with the switch off; the section's count says the row was found there.
        assert!(
            shows(&f, row) && f.l.settings_view.found[SETTINGS_SECTIONS.len() - 1] > 0,
            "{query} finds {row} in Debug: {:?} {:?}",
            f.l.settings_view.found,
            f.drawn
        );
    }
}

/// Frame pacing is drawn with Variable refresh rate off; V-Sync is one row with its even cadence,
/// so it stays and says why it holds nothing under VRR; where the screen can't tear, VRR has no
/// row and works as off.
#[test]
fn the_vrr_rows_follow_their_own_gates() {
    let (vrr_row, pacing, vsync) = ("Variable refresh rate", "Frame pacing", "V-Sync");
    let display = |s: Settings, tearing: bool| {
        let mut f = settings_with(s);
        f.l.tearing_supported = tearing;
        f.l.settings_view.section = "Display & image";
        open_folds(&mut f);
        f
    };
    for vrr in [false, true] {
        let f = display(
            Settings {
                vrr,
                frame_pacing: FramePacing::STANDARD,
                ..Settings::default()
            },
            true,
        );
        assert!(shows(&f, vrr_row), "{:?}", f.drawn);
        // V-Sync is one row with its even cadence, which says why it holds nothing under VRR.
        assert_eq!(
            (shows(&f, pacing), shows(&f, vsync)),
            (!vrr, true),
            "VRR {vrr}: {:?}",
            f.drawn
        );
        assert_eq!(
            shows(&f, "Not used with Variable refresh rate"),
            vrr,
            "VRR {vrr}: {:?}",
            f.drawn
        );
        assert!(
            !shows(&f, "Real VRR") && !shows(&f, "Tear-free VRR"),
            "VRR {vrr}: one row: {:?}",
            f.drawn
        );
        assert!(
            shows(&f, "Upscaling"),
            "VRR {vrr}: the next group is its own"
        );
    }
    let f = display(
        Settings {
            vrr: false,
            frame_pacing: crate::config::FramePacing::Balanced,
            ..Settings::default()
        },
        true,
    );
    assert!(
        shows(&f, pacing) && shows(&f, vsync),
        "a pacing that waits keeps V-Sync on, its cadence still a choice: {:?}",
        f.drawn
    );
    let f = display(
        Settings {
            vrr: true,
            frame_pacing: crate::config::FramePacing::Latency,
            ..Settings::default()
        },
        false,
    );
    assert!(
        !shows(&f, vrr_row) && shows(&f, pacing) && shows(&f, vsync),
        "{:?}",
        f.drawn
    );
    // Windowed VRR falls back to V-Sync, so Variable refresh rate notes the fallback and V-Sync
    // does not falsely claim it is unused with Variable refresh rate.
    let windowed = display(
        Settings {
            vrr: true,
            window_mode: crate::config::WindowMode::Windowed,
            vsync: true,
            fps: 60,
            ..Settings::default()
        },
        true,
    );
    assert!(
        shows(
            &windowed,
            "In Windowed mode, Variable refresh rate falls back to your V-Sync setting."
        ),
        "{:?}",
        windowed.drawn
    );
    assert!(
        !shows(&windowed, "Not used with Variable refresh rate"),
        "{:?}",
        windowed.drawn
    );
    // Nothing is held for Ultra low latency there either, so Fractional V-Sync is left out.
    #[cfg(not(target_vendor = "apple"))]
    for (vrr, window_mode) in [
        (true, crate::config::WindowMode::Windowed),
        (false, crate::config::WindowMode::Borderless),
    ] {
        let ultra = display(
            Settings {
                vrr,
                window_mode,
                vsync: true,
                fps: 60,
                frame_pacing: crate::config::FramePacing::Ultra,
                ..Settings::default()
            },
            true,
        );
        assert!(
            shows(&ultra, vsync) && !shows(&ultra, "Fractional V-Sync"),
            "VRR {vrr}: {:?}",
            ultra.drawn
        );
    }
    if crate::ui::settings::vrr_tear_free_applies() {
        let mut f = display(Settings::default(), true);
        assert!(
            row_words(&f, vrr_row).contains(&"On"),
            "{:?}",
            row_words(&f, vrr_row)
        );
        click_value(&mut f, vrr_row, "On");
        click_last(&mut f, "Fastest");
        f.settle();
        assert_eq!(
            (f.l.settings.vrr, f.l.settings.vrr_tear_free),
            (true, false)
        );
        assert!(
            row_words(&f, vrr_row).contains(&"Fastest"),
            "{:?}",
            row_words(&f, vrr_row)
        );
        click_value(&mut f, vrr_row, "Fastest");
        click_last(&mut f, "Off");
        f.settle();
        assert!(!f.l.settings.vrr);
        click_value(&mut f, vrr_row, "Off");
        click_last(&mut f, "On");
        f.settle();
        assert_eq!((f.l.settings.vrr, f.l.settings.vrr_tear_free), (true, true));
    }
}

/// PyroWave owns its 4:4:4 choice. A saved preference for other codecs stays resettable.
#[test]
fn sharper_colored_text_is_one_choice_and_rests_under_pyrowave() {
    let mut f = settings_with(Settings {
        prefer_yuv444: true,
        ..Settings::default()
    });
    in_section(&mut f, "Expert");
    open_folds(&mut f);
    assert!(
        row_words(&f, "4:4:4 full color").contains(&"On") && shows(&f, "10-bit SDR color"),
        "{:?}",
        f.drawn
    );
    click_value(&mut f, "4:4:4 full color", "On");
    let commands = click_last(&mut f, "Off");
    assert!(!f.l.settings.prefer_yuv444, "Off turns it off");
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::AskFullChromaAgain)),
        "{} commands",
        commands.len()
    );
    click_value(&mut f, "4:4:4 full color", "Off");
    click_last(&mut f, "On");
    assert!(f.l.settings.prefer_yuv444, "On writes it");
    f.l.settings_view.section = "Debug";
    f.settle();
    assert!(shows(&f, "Video decoding"), "{:?}", f.drawn);

    let mut f = settings_with(Settings {
        codec: CodecPreference::PyroWave,
        prefer_yuv444: true,
        ..Settings::default()
    });
    open_folds(&mut f);
    in_section(&mut f, "Expert");
    assert!(shows(&f, "Not used with PyroWave"));
    assert!(row_words(&f, "4:4:4 full color").contains(&"Reset"));
    assert!(
        shows(&f, "4:4:4 full color") && !shows(&f, "10-bit SDR color"),
        "{:?}",
        f.drawn
    );
    f.l.settings_view.section = "Debug";
    f.settle();
    assert!(
        !shows(&f, "Video decoding") && shows(&f, "PyroWave decoder"),
        "{:?}",
        f.drawn
    );
}

/// The PC's saved choice can be reset before or after going back to its inherited codec.
#[test]
fn a_pcs_own_value_keeps_its_reset_under_pyrowave() {
    use egui::accesskit::Role;
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    f.ctx.enable_accesskit();
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    f.hosts.list[0].record.settings =
        Some(serde_json::from_str(r#"{"codec":"PyroWave","prefer_yuv444":true}"#).unwrap());
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.l.settings_view.section = "Expert";
    f.settle();
    let row_reset = |f: &Frames, row: &str| {
        let prefix = format!("Reset {row} to its default,");
        f.access
            .as_ref()
            .expect("AccessKit is on")
            .nodes
            .iter()
            .find(|(_, n)| {
                n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with(&prefix))
            })
            .map(|(_, n)| n.bounds().expect("laid out"))
    };
    assert!(
        row_reset(&f, "4:4:4 full color").is_some() && shows(&f, "2 settings are set here."),
        "{:?}",
        f.drawn
    );
    let click = |f: &mut Frames, bounds: egui::accesskit::Rect| {
        f.click_at(
            Pos2::new(
                ((bounds.x0 + bounds.x1) / 2.0) as f32,
                ((bounds.y0 + bounds.y1) / 2.0) as f32,
            ),
            egui::PointerButton::Primary,
        );
    };
    let codec = row_reset(&f, "Video codec").expect("the codec's Reset button");
    click(&mut f, codec);
    let bounds = row_reset(&f, "4:4:4 full color").expect("the row is back with its PC override");
    click(&mut f, bounds);
    assert!(f.l.edit_overrides.is_empty(), "{:?}", f.l.edit_overrides);
}

/// Left from any row stays in that row (its Reset, a slider) or goes to the open section's
/// entry, never to a Reset or control of another row, with changed rows above and below.
#[test]
fn left_never_lands_on_another_rows_reset() {
    let focused = |f: &Frames| {
        f.ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .map(|r| r.rect)
    };
    let changed = [
        Settings {
            fps: 120,
            ..Settings::default()
        },
        Settings {
            fps: 60,
            bitrate_kbps: 40_000,
            ..Settings::default()
        },
    ];
    for width in [1280.0, 960.0] {
        for (case, settings) in changed.iter().enumerate() {
            for step in 0..8 {
                let mut f = settings_with(settings.clone());
                f.size = vec2(width, 4000.0);
                f.l.go(Screen::Settings);
                f.l.settings_view.section = "Video";
                f.settle();
                for _ in 0..step {
                    f.press(Key::ArrowDown);
                }
                let from = focused(&f).expect("a row's control has focus");
                let entry = f
                    .placed
                    .iter()
                    .filter(|(t, ..)| t == "Video")
                    .map(|p| p.1)
                    .min_by(|a, b| a.height().total_cmp(&b.height()))
                    .expect("the entry");
                if from.contains(entry.center()) {
                    continue;
                }
                f.press(Key::ArrowLeft);
                let to = focused(&f).expect("Left keeps a focus");
                let same_row = to.top() < from.bottom() && from.top() < to.bottom();
                assert!(
                    to.contains(entry.center()) || same_row,
                    "{width} case {case} step {step}: Left from {from:?} lands on {to:?}, not the entry {entry:?} or its row"
                );
            }
        }
    }
    // A changed row's own Reset is still left of its control.
    let mut f = settings_with(Settings {
        width: 1280,
        height: 720,
        ..Settings::default()
    });
    let from = focused(&f).expect("Resolution has focus");
    f.press(Key::ArrowLeft);
    let reset = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Reset")
        .expect("Resolution's Reset")
        .1;
    assert!(
        focused(&f).is_some_and(|r| r.contains(reset.center())),
        "Left from {from:?} reaches the row's Reset {reset:?}, not {:?}",
        focused(&f)
    );
}

/// Escape (B) in the search field leaves it for the first row found, so the D-pad carries on.
#[test]
fn escape_in_the_search_moves_focus_to_the_rows() {
    let mut f = settings_with(Settings::default());
    f.press_with(Key::F, egui::Modifiers::COMMAND);
    f.frame(vec![egui::Event::Text("hdr".into())]);
    f.settle();
    f.press(Key::Escape);
    let focused = |f: &Frames| {
        f.ctx
            .memory(|m| m.focused())
            .and_then(|id| f.ctx.read_response(id))
            .map(|r| r.rect)
    };
    let results = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Results for “hdr”")
        .expect("the results")
        .1;
    assert_eq!(
        f.l.settings_view.query, "hdr",
        "the first Escape keeps the search"
    );
    assert!(
        focused(&f).is_some_and(|r| r.left() > results.left() && r.top() > results.bottom()),
        "a row found has focus: {:?}",
        focused(&f)
    );
    // With nothing found, the open section's entry takes it.
    f.press_with(Key::F, egui::Modifiers::COMMAND);
    f.frame(vec![egui::Event::Text("zzzz".into())]);
    f.settle();
    f.press(Key::Escape);
    let entry = f
        .placed
        .iter()
        .filter(|(t, ..)| t == "Video")
        .map(|p| p.1)
        .min_by(|a, b| a.height().total_cmp(&b.height()))
        .expect("the entry");
    assert!(
        focused(&f).is_some_and(|r| r.contains(entry.center())),
        "the entry has focus: {:?}",
        focused(&f)
    );
}

/// Ctrl+F is the page's: with a dialog open it leaves the focus where it is.
#[test]
fn ctrl_f_leaves_an_open_dialog_alone() {
    let mut f = settings_with(Settings::default());
    f.l.ask(Dialog::Message {
        title: "Network test failed".into(),
        body: "The PC did not answer.".into(),
    });
    f.settle();
    let before = f.ctx.memory(|m| m.focused());
    assert!(before.is_some(), "the dialog's button has focus");
    f.press_with(Key::F, egui::Modifiers::COMMAND);
    assert_eq!(
        f.ctx.memory(|m| m.focused()),
        before,
        "the dialog keeps the focus"
    );
}

/// A PC's own value without a row on the page (e.g. from a newer build) still counts, and Clear all clears it.
#[test]
fn a_pcs_value_without_a_row_counts_and_clears() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    f.hosts.list[0].record.settings =
        Some(serde_json::from_str(r#"{"future_setting":true}"#).unwrap());
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    assert!(
        shows(&f, "1 setting is set here.")
            && shows(
                &f,
                "1 of them has no row on this page; Clear all clears it too."
            ),
        "{:?}",
        f.drawn
    );
    click_text(&mut f, "Use defaults");
    click_text(&mut f, "Clear all");
    assert!(
        f.l.edit_overrides.is_empty() && shows(&f, "Using main settings"),
        "{:?}",
        f.drawn
    );
}

/// Bitrate on mobile data is the profiles' cap, Android's list: on the main settings once this
/// device was on mobile data or a cap is set, and not a setting of a PC.
#[test]
fn bitrate_on_mobile_data_is_the_profiles_cap() {
    let arrays = include_str!("../../../../../app/src/main/res/values/arrays.xml");
    let values = arrays
        .split("<string-array name=\"mobile_bitrate_values\"")
        .nth(1)
        .and_then(|a| a.split("</string-array>").next())
        .expect("Android's list");
    let android: Vec<u32> = values
        .split("<item>")
        .skip(1)
        .filter_map(|i| i.split("</item>").next()?.trim().parse().ok())
        .collect();
    assert_eq!(android, MOBILE_BITRATES_KBPS, "the same choices as Android");
    let mut f = settings_with(Settings::default());
    assert!(
        !shows(&f, "Mobile data bitrate cap"),
        "not on mobile data, no cap: {:?}",
        f.drawn
    );
    f.l.profiles.mobile_limit_kbps = 5_000;
    f.settle();
    assert!(
        shows(&f, "Mobile data bitrate cap"),
        "a configured mobile bitrate cap surfaces outside the closed fold: {:?}",
        f.drawn
    );
    assert_eq!(
        row_words(&f, "Mobile data bitrate cap"),
        ["5 Mbps"],
        "surfaced customized row shows its value"
    );
    assert!(f.l.settings_view.drawn.contains(&("mobile_bitrate", false)));
    click_value(&mut f, "Mobile data bitrate cap", "5 Mbps");
    let commands = click_last(&mut f, "10 Mbps");
    assert_eq!(f.l.profiles.mobile_limit_kbps, 10_000);
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveProfiles)),
        "{} commands",
        commands.len()
    );
    assert_eq!(f.l.settings, Settings::default(), "a cap, not a setting");
    // Resetting the cap back to Off while on metered data folds it behind More Video settings.
    f.l.profiles.mobile_limit_kbps = 0;
    f.l.network.metered = true;
    f.settle();
    assert!(
        !shows(&f, "Mobile data bitrate cap"),
        "default Off stays folded behind More Video settings: {:?}",
        f.drawn
    );
    open_folds(&mut f);
    assert!(f.l.settings_view.drawn.contains(&("mobile_bitrate", true)));
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    assert!(!shows(&f, "Mobile data bitrate cap"), "{:?}", f.drawn);
}

/// Controller is its own top-level section with Controller Studio, Controller buttons and test,
/// dead zones and vibration; Mouse & keyboard has no duplicate Controller Studio or jump link.
#[test]
fn the_controller_rows_open_their_page_and_controllers_is_one_choice() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.section = "Mouse & keyboard";
    f.settle();
    assert!(
        !shows(&f, "Controller Studio") && !shows(&f, "Open") && shows(&f, "Mouse mode"),
        "{:?}",
        f.drawn
    );
    f.l.settings_view.section = "Controller";
    f.settle();
    assert!(
        shows(&f, "Controller Studio")
            && shows(&f, "Stick dead zone")
            && !shows(&f, "Trigger dead zone")
            && shows(&f, "Vibration"),
        "the chosen part's rows and its main rows: {:?}",
        f.drawn
    );
    for (button, test) in [("Button remapping", false), ("Test", true)] {
        if !test {
            f.l.controller_test.start();
        }
        // The button, right of the row's label.
        let at = f
            .placed
            .iter()
            .filter(|(t, ..)| t == button)
            .map(|p| p.1)
            .max_by(|a, b| a.left().total_cmp(&b.left()))
            .expect("the button");
        let commands = f.click_at(at.center(), egui::PointerButton::Primary);
        assert!(
            commands
                .iter()
                .any(|c| matches!(c, Command::ControllerSettings)),
            "{button}: {} commands",
            commands.len()
        );
        assert_eq!(f.l.controller_test.running(), test, "{button}");
        f.l.go(Screen::Settings);
        f.settle();
    }
    open_folds(&mut f);
    assert!(
        shows(&f, "Nintendo button layout")
            && shows(&f, "Stick dead zone")
            && shows(&f, "Trigger dead zone"),
        "{:?}",
        f.drawn
    );
    click_value(&mut f, "Controllers", "Separate players");
    click_last(&mut f, "Single player");
    assert_eq!(
        (f.l.settings.controllers, f.l.settings.multi_controller),
        (true, false)
    );
    click_value(&mut f, "Controllers", "Single player");
    click_last(&mut f, "Off");
    assert!(!f.l.settings.controllers, "Off sends none");
    assert!(
        !shows(&f, "Nintendo button layout")
            && !shows(&f, "Stick dead zone")
            && !shows(&f, "Trigger dead zone")
            && shows(&f, "Controllers"),
        "{:?}",
        f.drawn
    );
}

/// Every controller shortcut sits in one group, drawn in the order Android's group has its rows,
/// and no key that says what buttons do is left outside it (nightjar#452).
#[test]
fn every_controller_shortcut_is_in_one_group_as_on_android() {
    let xml = include_str!("../../../../../app/src/main/res/xml/preferences.xml");
    let group = xml
        .split("android:key=\"category_controller_shortcuts\"")
        .nth(1)
        .and_then(|rest| rest.split("</PreferenceCategory>").next())
        .expect("Android's group");
    let mut expected: Vec<&str> = group
        .split("android:key=\"")
        .skip(1)
        .filter_map(|rest| rest.split('"').next())
        .map(|android| {
            // One setting holds the four buttons, a row for each.
            if android.starts_with("list_stream_menu_button_") {
                return "stream_menu_buttons";
            }
            ANDROID_KEYS
                .iter()
                .find(|(_, key)| *key == android)
                .map_or_else(|| panic!("no desktop row for {android}"), |(row, _)| row)
        })
        .collect();
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 12000.0);
    f.l.settings.gamepad_radial_wheel = true;
    f.l.go(Screen::Settings);
    f.l.settings_view.section = "Controller";
    open_folds(&mut f);
    let drawn: Vec<&str> = f.l.settings_view.drawn.iter().map(|(id, _)| *id).collect();
    let start = drawn
        .iter()
        .position(|id| *id == expected[0])
        .expect("the group is drawn");
    assert_eq!(
        drawn[start..(start + expected.len()).min(drawn.len())],
        expected[..],
        "{drawn:?}"
    );
    // How to open the Control Center stands there without pointing at anything, once.
    let how = f.drawn.iter().filter(|t| t.starts_with("By default: "));
    assert_eq!(how.count(), 1, "{:?}", f.drawn);
    expected.push("back_as_guide");
    for key in crate::config::DESKTOP_SETTING_KEYS.iter().filter(|key| {
        [
            "combo",
            "guide_hold",
            "back_",
            "radial_wheel",
            "stream_menu",
            "controller_mouse",
        ]
        .iter()
        .any(|word| key.contains(word))
    }) {
        assert!(expected.contains(key), "{key} is outside the group");
    }
}

/// The controller editor shows today's controller settings under their own keys with their own
/// defaults: gathering them in one section changes nothing the PC receives.
#[test]
fn the_controller_editor_keeps_every_key_and_default() {
    let at = SETTINGS_SECTIONS
        .iter()
        .position(|s| *s == "Controller")
        .expect("the section");
    let keys: Vec<&str> = SECTION_KEYS[at]
        .iter()
        .flat_map(|row| row.iter().copied())
        .filter(|k| !crate::ui::settings::ios::is_ios_only(k))
        .collect();
    assert_eq!(
        keys,
        [
            "controllers",
            "multi_controller",
            "siri_remote_use",
            "rumble_feel",
            "gamepad_menu_combo",
            "guide_hold_ms",
            "back_opens_menu",
            "back_as_guide",
            "gamepad_quit_combo",
            "controller_mouse",
            "analog_scrolling",
            "mouse_fixed_step",
            "mouse_emulation_sensitivity",
            "gamepad_radial_wheel",
            "gamepad_radial_wheel_button",
            "radial_wheel_slots",
            "controller_button_combos",
            "stream_menu_buttons",
            "emulated_controller",
            "deadzone",
            "stick_outer_deadzone",
            "trigger_deadzone",
            "controller_motion",
            "gyro_button",
            "swap_face_buttons",
            "gamepad_touchpad_as_mouse",
            "background_controllers",
            "local_steam_buttons",
            "steam_game_layout",
            "steam_controller_direct",
            "disable_ui_gamepad",
            "control_center_favorites",
            "control_center_scale",
            "controller_audio",
            "usb_ask",
            "usb_auto_forwarding"
        ]
    );
    let d = Settings::default();
    assert!(d.controllers && d.multi_controller && d.controller_motion && d.controller_mouse);
    assert_eq!(d.emulated_controller, "auto");
    assert_eq!(
        (
            d.deadzone,
            d.stick_outer_deadzone,
            d.trigger_deadzone,
            d.mouse_emulation_sensitivity,
            d.control_center_scale,
            d.guide_hold_ms
        ),
        (0, 0, 0, 100, 0, 1000)
    );
    assert!(
        !d.rumble_feel.is_off()
            && !d.swap_face_buttons
            && !d.mouse_fixed_step
            && !d.gamepad_radial_wheel
            && d.radial_wheel_slots.is_empty()
            && d.controller_button_combos.is_empty()
            && !d.gamepad_touchpad_as_mouse
    );
    assert!(
        !d.background_controllers
            && !d.disable_ui_gamepad
            && !d.back_opens_menu
            && !d.back_as_guide
            && !d.controller_audio
            && d.usb_ask
            && d.usb_auto_forwarding
    );
    assert_eq!(d.rumble_feel, nightjar_policy::rumble::RumbleFeel::Standard);
    assert_eq!(
        d.gyro_button,
        nightjar_policy::controller::gyro_button::GyroButton::Always
    );
    assert_eq!(d.gamepad_quit_combo, crate::config::GamepadQuitCombo::Off);
    assert_eq!(
        d.gamepad_menu_combo,
        crate::config::GamepadMenuCombo::StartSelect,
        "Start+Select by default, as before the setting"
    );
    assert_eq!(d.analog_scrolling, crate::config::AnalogScrolling::Right);
    assert!(d.stream_menu_buttons.is_empty());
    // Controller is its own top-level section with its main rows above the fold; Mouse & keyboard has no controller_editor jump row.
    assert!(
        main_row("mouse_mode")
            && main_row("rumble_feel")
            && !main_row("deadzone")
            && !main_row("trigger_deadzone")
            && main_row("controllers")
            && !main_row("swap_face_buttons")
    );
}

#[test]
fn ios_settings_hides_desktop_rows_and_shows_mobile_rows() {
    let mut f = settings_with(Settings::default());
    f.l.ios = true;
    f.l.settings_view.section = "Mouse & keyboard";
    f.settle();
    open_folds(&mut f);
    assert!(shows(&f, "Touch mode"), "{:?}", f.drawn);
    assert!(shows(&f, "Pinch to zoom"), "{:?}", f.drawn);

    f.l.settings_view.section = "Video";
    for hdr in [false, true] {
        f.l.settings.hdr = hdr;
        f.settle();
        open_folds(&mut f);
        assert_eq!(shows(&f, "HDR white level"), hdr, "{:?}", f.drawn);
    }

    f.l.settings.hdr_white_nits = 110;
    f.l.settings.hdr = false;
    f.settle();
    assert!(shows(&f, "Not used without HDR"));
    assert!(row_words(&f, "HDR white level").contains(&"Reset"));
    click_value(&mut f, "HDR white level", "110 nits");
    assert_eq!(f.l.settings.hdr_white_nits, 110);
    click_value(&mut f, "HDR white level", "Reset");
    assert_eq!(f.l.settings.hdr_white_nits, 203);
    f.settle();
    assert!(!shows(&f, "HDR white level"));

    f.l.settings_view.section = "Controller";
    f.settle();
    open_folds(&mut f);
    assert!(shows(&f, "On-screen controls"), "{:?}", f.drawn);
    assert!(shows(&f, "Device haptics fallback"), "{:?}", f.drawn);
    assert!(!shows(&f, "USB forwarding"), "{:?}", f.drawn);

    f.l.settings_view.section = "App";
    f.settle();
    open_folds(&mut f);
    assert!(!shows(&f, "Minimize to system tray"), "{:?}", f.drawn);

    f.l.settings_view.section = "Expert";
    f.settle();
    open_folds(&mut f);
    assert!(!shows(&f, "Native decoders"), "{:?}", f.drawn);

    // No other app on the device can reach Nightjar to control it.
    f.l.settings_view.section = "Expert";
    f.settle();
    open_folds(&mut f);
    assert!(!shows(&f, "Allow requests"), "{:?}", f.drawn);
    assert!(!shows(&f, "AI assistant"), "{:?}", f.drawn);
    assert!(!shows(&f, "SteamGridDB API key"), "{:?}", f.drawn);
    f.l.game_info_keys.steamgriddb = "configured".into();
    f.settle();
    assert!(shows(&f, "SteamGridDB API key"), "{:?}", f.drawn);
}

/// A touch screen's rows come first in Mouse & keyboard, before its main one. The rest is still behind a
/// fold that says how many rows it opens, and a finger opens it and reaches Mouse speed.
#[test]
fn a_touch_screens_mouse_section_has_its_fold() {
    for ios in [true, false] {
        let mut f = settings_with(Settings::default());
        (f.l.ios, f.l.touch_screen) = (ios, !ios);
        f.l.settings_view.section = "Mouse & keyboard";
        f.settle();
        assert!(shows(&f, "Three-finger tap") && !shows(&f, "Mouse speed"));
        let more = fold_words(&f).unwrap_or_else(|| panic!("ios {ios}: no fold in {:?}", f.drawn));
        let closed = f.l.settings_view.drawn.len();
        let at = f.placed.iter().find(|(t, ..)| *t == more).unwrap().1;
        f.frame(finger(at.center(), egui::TouchPhase::Start));
        f.frame(finger(at.center(), egui::TouchPhase::End));
        f.settle();
        assert!(shows(&f, "Mouse speed"), "ios {ios}: {:?}", f.drawn);
        let opened = f.l.settings_view.drawn.len() - closed;
        assert_eq!(more, format!("More Mouse & keyboard settings ({opened})"));
    }
}

/// A finger that scrolls the page is not using the rows it passes: the fold and its count stay as they were,
/// closed and open.
#[test]
fn scrolling_with_a_finger_leaves_the_fold_alone() {
    let mut f = settings_with(Settings::default());
    f.l.ios = true;
    f.size = vec2(790.0, 547.0);
    f.l.settings_view.section = "Mouse & keyboard";
    f.l.settings_view.page_open = true;
    // egui scrolls with a finger once it has seen one: a tap on the page's margin.
    for phase in [egui::TouchPhase::Start, egui::TouchPhase::End] {
        f.frame(finger(Pos2::new(4.0, 300.0), phase));
    }
    f.settle();
    for _ in 0..2 {
        let (fold, rows) = (fold_words(&f), f.l.settings_view.drawn.clone());
        assert!(fold.is_some(), "{:?}", f.drawn);
        // Below the touchpad preview, which takes a finger's drag for itself.
        let y = |step: i32| Pos2::new(395.0, 530.0 - 50.0 * step as f32);
        f.frame(finger(y(0), egui::TouchPhase::Start));
        for step in 1..=6 {
            f.frame(finger(y(step), egui::TouchPhase::Move));
        }
        f.settle();
        assert!(f.ctx.dragged_id().is_some() && f.l.page_scrolled > 0.0);
        assert_eq!((fold_words(&f), &f.l.settings_view.drawn), (fold, &rows));
        f.frame(finger(y(6), egui::TouchPhase::End));
        f.settle();
        open_folds(&mut f);
    }
}

/// What one finger at `pos` sends egui (`desktop::gui`): the touch and the mouse SDL makes of it.
fn finger(pos: Pos2, phase: egui::TouchPhase) -> Vec<egui::Event> {
    let mut events = vec![
        egui::Event::Touch {
            device_id: egui::TouchDeviceId(1),
            id: egui::TouchId(1),
            phase,
            pos,
            force: None,
        },
        egui::Event::PointerMoved(pos),
    ];
    if phase != egui::TouchPhase::Move {
        events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: phase == egui::TouchPhase::Start,
            modifiers: egui::Modifiers::NONE,
        });
    }
    if phase == egui::TouchPhase::End {
        events.push(egui::Event::PointerGone);
    }
    events
}

/// When Nightjar opens is one choice for Home and the start screen; A chosen game is listed once a
/// game was chosen in its menu.
#[test]
fn when_nightjar_opens_is_one_choice() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.section = "App";
    f.settle();
    assert_eq!(row_words(&f, "Startup screen"), ["Home"]);
    click_value(&mut f, "Startup screen", "Home");
    assert!(
        shows(&f, "Show my PCs")
            && shows(&f, "Continue my last game")
            && !shows(&f, "A chosen game"),
        "{:?}",
        f.drawn
    );
    click_last(&mut f, "Show my PCs");
    assert_eq!(
        (f.l.settings.open_on_start, f.l.settings.console_home),
        (crate::config::OpenOnStart::Pcs, false)
    );
    f.l.open_game = Some(crate::config::OpenGame {
        host: "uid".into(),
        install_id: "a".into(),
        app_id: 7,
        title: "Racing Game".into(),
    });
    f.settle();
    click_value(&mut f, "Startup screen", "Show my PCs");
    click_last(&mut f, "Racing Game");
    assert_eq!(
        f.l.settings.open_on_start,
        crate::config::OpenOnStart::Chosen
    );
    assert!(
        row_words(&f, "Startup screen").contains(&"Racing Game"),
        "{:?}",
        f.drawn
    );
}

/// The Controller buttons page: one switch for the test, in the rows' style, and no sentence
/// repeated under every axis and button.
#[test]
fn the_controller_buttons_page_has_one_test_switch_and_no_repeated_hints() {
    use egui::accesskit::Role;
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    f.ctx.enable_accesskit();
    f.l.go(Screen::Controllers);
    f.l.controller_key = "pad".into();
    f.l.controller_mapping = crate::gamepad_types::Mapping {
        name: "Pad".into(),
        ..Default::default()
    };
    f.settle();
    assert!(
        shows(&f, "Button remapping") && shows(&f, "Controller test"),
        "{:?}",
        f.drawn
    );
    assert!(
        !f.drawn
            .iter()
            .any(|t| t.starts_with("Choose the physical axis")
                || t.starts_with("Default follows the Nintendo")
                || t.starts_with("Test input")),
        "{:?}",
        f.drawn
    );
    let switch = f
        .access
        .as_ref()
        .expect("AccessKit is on")
        .nodes
        .iter()
        .find(|(_, n)| n.role() != Role::Label && n.label() == Some("Controller test"))
        .and_then(|(_, n)| n.bounds())
        .expect("the test's switch");
    f.click_at(
        Pos2::new(
            ((switch.x0 + switch.x1) / 2.0) as f32,
            ((switch.y0 + switch.y1) / 2.0) as f32,
        ),
        egui::PointerButton::Primary,
    );
    assert!(f.l.controller_test.running());
}

/// Never survives every Recommended choice but Save data, which turns Nightjar's own lowering on;
/// the page does not show the row.
#[test]
fn never_survives_every_recommended_choice_but_save_data() {
    let display = Display {
        width: 2560,
        height: 1440,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    let caps = simple_caps(&display, false, true);
    let recommended = simple::recommended(&caps);
    let mut s = Settings {
        lower_bitrate: LowerBitrate::Keep,
        ..Settings::default()
    };
    for choices in [
        simple::Choices {
            smoothness: simple::Smoothness::Smoothest,
            ..recommended
        },
        simple::Choices {
            hdr: simple::Hdr::Off,
            ..recommended
        },
        simple::Choices {
            picture: simple::Picture::Auto,
            ..recommended
        },
        simple::Choices {
            picture: simple::Picture::Best,
            ..recommended
        },
    ]
    .into_iter()
    .enumerate()
    {
        simple_apply(&mut s, &display, &caps, choices.1);
        assert_eq!(s.lower_bitrate, LowerBitrate::Keep, "choice {}", choices.0);
    }
    simple_apply(
        &mut s,
        &display,
        &caps,
        simple::Choices {
            picture: simple::Picture::SaveData,
            ..recommended
        },
    );
    assert_eq!(s.lower_bitrate, LowerBitrate::WhenFramesLost);
    // Leaving Save data takes back the lowering it turned on.
    simple_apply(
        &mut s,
        &display,
        &caps,
        simple::Choices {
            picture: simple::Picture::Auto,
            ..recommended
        },
    );
    assert_eq!(s.lower_bitrate, LowerBitrate::Off);
}

/// A PC's, game's or profile's Lower bitrate saved as the old switches (an imported profile too)
/// reads as its own choice over a main Never.
#[test]
fn an_old_switch_override_over_never_reads_as_its_own_choice() {
    let never = Settings {
        lower_bitrate: LowerBitrate::Keep,
        ..Settings::default()
    };
    for (json, choice) in [
        (r#"{"adaptive_bitrate":true}"#, LowerBitrate::WhenFramesLost),
        (
            r#"{"adaptive_bitrate":false,"client_hint_bitrate":false}"#,
            LowerBitrate::Off,
        ),
        (
            r#"{"client_hint_bitrate":true}"#,
            LowerBitrate::WhenFramesLost,
        ),
    ] {
        let layer: Overrides = serde_json::from_str(json).unwrap();
        assert_eq!(layer.apply(&never).lower_bitrate, choice, "{json}");
    }
    // A layer without the row leaves the main Never; one saved with Never keeps it.
    let other: Overrides = serde_json::from_str(r#"{"fps":60}"#).unwrap();
    assert_eq!(other.apply(&never).lower_bitrate, LowerBitrate::Keep);
    let kept: Overrides = serde_json::from_str(
        r#"{"adaptive_bitrate":false,"client_hint_bitrate":false,"keep_bitrate":true}"#,
    )
    .unwrap();
    assert_eq!(
        kept.apply(&Settings::default()).lower_bitrate,
        LowerBitrate::Keep
    );
}

/// Lower bitrate's list open on the Video section, at 1920x1080:
/// `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop lower_bitrate_open_screenshot -- --ignored`.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn lower_bitrate_open_screenshot() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let mut f = home_with_games(1);
    f.size = vec2(1920.0, 1080.0);
    f.shots = true;
    f.l.logo = None;
    f.l.go(Screen::Settings);
    f.l.settings_view.rail_more = true;
    f.l.settings_view.section = "Video";
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    f.l.settings_view.to_top = true;
    f.settle();
    let at = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Auto")
        .expect("the row's value")
        .1
        .center();
    f.click_at(at, egui::PointerButton::Primary);
    f.settle();
    assert!(
        f.placed.iter().any(|(t, ..)| t == "Manual"),
        "the list is open"
    );
    assert!(
        !f.placed
            .iter()
            .any(|(t, ..)| t == "When the network is busy"),
        "no longer a choice"
    );
    f.shoot(&dir, "settings-lower-bitrate-open-1920x1080");
}

/// The exit shortcut set (or loaded) onto the Control Center's combo: one combination never does
/// both, so the Control Center goes back to its default, Start+Select, which no exit shortcut is.
#[test]
fn the_control_center_combo_gives_way_to_the_exit_shortcut() {
    use crate::config::{GamepadMenuCombo, GamepadQuitCombo};
    let mut f = settings_read_with(Settings {
        gamepad_quit_combo: GamepadQuitCombo::LbRbAB,
        gamepad_menu_combo: GamepadMenuCombo::StartSelectLbRb,
        ..Settings::default()
    });
    open_folds(&mut f);
    in_section(&mut f, "Controller");
    assert_eq!(
        f.l.settings.gamepad_menu_combo,
        GamepadMenuCombo::StartSelectLbRb,
        "no clash, kept"
    );
    f.l.settings.gamepad_quit_combo = GamepadQuitCombo::StartSelectLbRb;
    f.settle();
    assert_eq!(
        f.l.settings.gamepad_menu_combo,
        GamepadMenuCombo::StartSelect
    );
    assert_eq!(
        f.l.settings.gamepad_quit_combo,
        GamepadQuitCombo::StartSelectLbRb,
        "the exit shortcut keeps its choice"
    );
}

#[test]
fn desktop_menu_and_quit_combo_pickers_exclude_each_other() {
    use crate::config::{GamepadMenuCombo, GamepadQuitCombo};
    let mut f = settings_read_with(Settings {
        gamepad_quit_combo: GamepadQuitCombo::StartSelectLbRb,
        gamepad_menu_combo: GamepadMenuCombo::SelectLbRbY,
        ..Settings::default()
    });
    f.size = vec2(1920.0, 3200.0);
    open_folds(&mut f);
    in_section(&mut f, "Controller");
    let style = crate::glyphs::Style::Xbox;
    let start_select = style.chord(&[style.start(), style.select()]);
    let quit_label = style.quit_combo(GamepadQuitCombo::StartSelectLbRb);
    let menu_label = style.quit_combo(GamepadQuitCombo::SelectLbRbY);
    let other_label = style.quit_combo(GamepadQuitCombo::StartLbRbA);

    // Open the Control Center combo picker: the active quit combo (Start+Select+LB+RB) is omitted.
    let menu_at = f
        .placed
        .iter()
        .find(|(t, ..)| t == &menu_label)
        .expect("menu combo picker")
        .1
        .center();
    f.click_at(menu_at, egui::PointerButton::Primary);
    f.settle();
    assert!(
        f.placed.iter().any(|(t, ..)| t == "Unset"),
        "menu picker is open"
    );
    assert!(
        f.placed.iter().any(|(t, ..)| t == &start_select),
        "default Start+Select offered"
    );
    assert!(
        f.placed.iter().any(|(t, ..)| t == &other_label),
        "non-conflicting combo offered"
    );
    // The quit combo's label appears once on its own row, not as a second choice in the open menu dropdown.
    assert_eq!(
        f.placed.iter().filter(|(t, ..)| t == &quit_label).count(),
        1,
        "active quit combo omitted from menu picker"
    );

    // Close menu dropdown by pressing Escape, then open the quit combo picker: LB+RB+A+B is omitted.
    f.press(egui::Key::Escape);
    f.settle();
    let quit_at = f
        .placed
        .iter()
        .find(|(t, ..)| t == &quit_label)
        .expect("quit combo picker")
        .1
        .center();
    f.click_at(quit_at, egui::PointerButton::Primary);
    f.settle();
    assert!(
        f.placed.iter().any(|(t, ..)| t == &other_label),
        "non-conflicting quit combo offered"
    );
    // The menu combo's label appears once on its own row, not as a second choice in the open quit dropdown.
    assert_eq!(
        f.placed.iter().filter(|(t, ..)| t == &menu_label).count(),
        1,
        "active menu combo omitted from quit picker"
    );
}

#[test]
fn a_game_may_keep_its_marked_usb_devices_here_and_nightjar_has_no_usb_switch() {
    let mut f = settings_with(Settings::default());
    let host = &f.hosts.list[0];
    f.l.open_app_settings(host.id, host, game(1000));
    open_folds(&mut f);
    in_section(&mut f, "Controller");
    assert!(shows(&f, "Automatic USB forwarding"));
    assert!(!shows(&f, "USB forwarding"));
}

#[test]
fn emulated_controller_extended_models_gate_on_gamepad_override_and_round_trip() {
    let base_xml = "<root status_code=\"200\"><uniqueid>uid</uniqueid><state>SUNSHINE_SERVER_FREE</state><PairStatus>1</PairStatus><RustHostVersion>3.0.0</RustHostVersion></root>";
    let cap_xml = base_xml.replace(
        "</root>",
        "<GamepadOverrideVersion>1</GamepadOverrideVersion></root>",
    );
    let without_cap = nightjar_policy::http::ServerInfo::parse(base_xml, 47989).unwrap();
    let with_cap = nightjar_policy::http::ServerInfo::parse(&cap_xml, 47989).unwrap();
    assert!(
        !without_cap
            .capabilities
            .has(nightjar_policy::http::Feature::GamepadOverride)
    );
    assert!(
        with_cap
            .capabilities
            .has(nightjar_policy::http::Feature::GamepadOverride)
    );

    // Main settings (host caps absent): extended Rubylight models are offered.
    let mut f = settings_read_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "Controller");
    assert!(shows(&f, "Emulated controller"));
    click_value(&mut f, "Emulated controller", "Automatic");
    assert!(
        shows(&f, "Steam Controller") && shows(&f, "Xbox One") && shows(&f, "DualSense (USB/IP)"),
        "{:?}",
        f.drawn
    );
    click_last(&mut f, "Steam Controller");
    assert_eq!(f.l.settings.emulated_controller, "steam");

    // Host without GamepadOverride: base choices stay available, extended models stay hidden.
    let pc = f.hosts.list[0].id;
    f.l.settings.emulated_controller = "auto".into();
    f.hosts.list[0].info = Some(without_cap);
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    open_folds(&mut f);
    in_section(&mut f, "Controller");
    click_value(&mut f, "Emulated controller", "Automatic");
    assert!(
        shows(&f, "Steam Controller") && !shows(&f, "Xbox One") && !shows(&f, "DualSense (USB/IP)"),
        "{:?}",
        f.drawn
    );
    f.press(egui::Key::Escape);
    f.settle();

    // Host advertising GamepadOverrideVersion=1: extended models show on per-game settings and override cleanly.
    f.hosts.list[0].info = Some(with_cap);
    let app = nightjar_policy::http::App {
        name: "Game 00".into(),
        uuid: "install-0".into(),
        ..game(1000)
    };
    f.hosts.list[0].apps = Apps::Loaded(Arc::new(vec![app.clone()]));
    f.l.open_app_settings(pc, &f.hosts.list[0], app);
    open_folds(&mut f);
    in_section(&mut f, "Controller");
    click_value(&mut f, "Emulated controller", "Automatic");
    assert!(
        shows(&f, "Steam Controller") && shows(&f, "Xbox One") && shows(&f, "DualSense (USB/IP)"),
        "{:?}",
        f.drawn
    );
    // It is past the end of the list, which scrolls.
    let over = f
        .placed
        .iter()
        .rev()
        .find(|(t, ..)| t == "Steam Controller")
        .expect("in the list")
        .1
        .center();
    wheel(&mut f, over, -2000.0);
    click_last(&mut f, "DualSense (USB/IP)");
    assert_eq!(f.l.edit_settings.emulated_controller, "usbip_ds5");
    assert!(f.l.edit_overrides.has(&["emulated_controller"]));
}

#[test]
fn layered_quit_and_menu_combo_conflict_captures_override_and_survives_untick() {
    use crate::config::{GamepadMenuCombo, GamepadQuitCombo};
    let mut f = settings_read_with(Settings {
        gamepad_quit_combo: GamepadQuitCombo::LbRbAB,
        gamepad_menu_combo: GamepadMenuCombo::StartSelectLbRb,
        ..Settings::default()
    });
    let pc = f.hosts.list[0].id;
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    open_folds(&mut f);
    in_section(&mut f, "Controller");

    // Changing the PC's exit shortcut onto the inherited Control Center combo resets the
    // Control Center combo and records that reset in layered overrides so it persists.
    f.l.edit_settings.gamepad_quit_combo = GamepadQuitCombo::StartSelectLbRb;
    f.l.edit_overrides
        .capture(&f.l.edit_settings, &["gamepad_quit_combo"]);
    f.settle();
    assert_eq!(
        f.l.edit_settings.gamepad_menu_combo,
        GamepadMenuCombo::StartSelect
    );
    assert!(
        f.l.edit_overrides.has(&["gamepad_menu_combo"]),
        "reset menu combo must be captured in layered overrides"
    );
    assert_eq!(
        f.l.edit_overrides.apply(&f.l.settings).gamepad_menu_combo,
        GamepadMenuCombo::StartSelect
    );

    // Clearing the Control Center override back onto a conflicting inherited value resolves the
    // conflict after the Control Center row and keeps the non-conflicting default captured.
    f.l.edit_overrides.clear(&["gamepad_menu_combo"]);
    f.l.edit_settings.gamepad_menu_combo = f.l.settings.gamepad_menu_combo;
    f.settle();
    assert_eq!(
        f.l.edit_settings.gamepad_menu_combo,
        GamepadMenuCombo::StartSelect
    );
    assert!(f.l.edit_overrides.has(&["gamepad_menu_combo"]));
}

/// A search can reach the parent even across sections and behind a closed fold. Escape from
/// the field, select and directional moves are shared by keys, the D-pad and the Siri Remote.
#[test]
fn inactive_search_results_hand_focus_to_the_parent_without_changing_it() {
    use crate::input_source::InputSource;
    for source in [
        InputSource::Keyboard,
        InputSource::Pad(crate::glyphs::Style::Xbox),
        InputSource::Remote,
    ] {
        let mut f = settings_with(Settings::default());
        f.l.input_source = source;
        f.l.apple_tv = source == InputSource::Remote;
        f.l.tv = f.l.apple_tv;
        for (query, reason, parent, section) in [
            ("HDR format", "Not used without HDR", "HDR", "Video"),
            (
                "Radial wheel button",
                "Turn on the radial wheel.",
                "Hold Start radial wheel",
                "Controller",
            ),
        ] {
            f.press_with(Key::F, egui::Modifiers::COMMAND);
            f.frame(vec![egui::Event::Text(query.into())]);
            f.settle();
            f.press(Key::Escape);
            assert!(shows(&f, reason), "{source:?} {query}: {:?}", f.drawn);
            assert!(
                focus_shows(&f, parent),
                "{source:?} {parent}: {:?}",
                f.drawn
            );
            f.press(Key::Enter);
            assert!(f.l.settings_view.query.is_empty());
            assert_eq!(f.l.settings_view.section, section);
            assert!(!f.l.settings.hdr && !f.l.settings.gamepad_radial_wheel);
            assert!(shows(&f, parent), "{source:?} {parent}: {:?}", f.drawn);
            f.press(Key::Enter);
            assert!(
                if section == "Video" {
                    f.l.settings.hdr
                } else {
                    f.l.settings.gamepad_radial_wheel
                },
                "{source:?} {parent}: {:?}",
                f.drawn
            );
            f.press(Key::Enter);
            assert!(!f.l.settings.hdr && !f.l.settings.gamepad_radial_wheel);
            let before = f.ctx.memory(|m| m.focused()).unwrap();
            f.press(Key::ArrowUp);
            assert!(f.ctx.memory(|m| m.focused()).is_some_and(|id| id != before));
        }
    }
}

#[test]
fn disabled_controller_children_are_read_only_until_enabled_and_reset_individually() {
    let saved = Settings {
        controller_mouse: false,
        mouse_emulation_sensitivity: 135,
        mouse_fixed_step: true,
        gamepad_radial_wheel_button: nightjar_policy::radial_wheel::HoldButton::Guide,
        radial_wheel_slots: "keyboard".into(),
        ..Settings::default()
    };
    let mut f = settings_with(saved.clone());
    in_section(&mut f, "Controller");
    assert!(!shows(&f, "Mouse-mode scroll stick"));
    for (row, value, reason) in [
        (
            "Controller mouse sensitivity",
            "135%",
            "Turn on Controller mouse.",
        ),
        (
            "Step-based controller mouse",
            "On",
            "Turn on Controller mouse.",
        ),
        ("Radial wheel button", "Guide", "Turn on the radial wheel."),
        ("Places on the wheel", "Custom", "Turn on the radial wheel."),
    ] {
        assert!(shows(&f, reason), "{row}: {:?}", f.drawn);
        assert!(row_words(&f, row).contains(&"Reset"));
        click_value(&mut f, row, value);
        assert!(!egui::Popup::is_any_open(&f.ctx));
        assert_eq!(f.l.screen, Screen::Settings);
        assert_eq!(f.l.settings, saved);
    }
    open_folds(&mut f);
    for on in [true, false, true] {
        f.l.settings.controller_mouse = on;
        f.l.settings.gamepad_radial_wheel = on;
        f.settle();
        assert_eq!(shows(&f, "Mouse-mode scroll stick"), on);
        assert_eq!(shows(&f, "Turn on Controller mouse."), !on);
        assert_eq!(shows(&f, "Turn on the radial wheel."), !on);
        assert_eq!(f.l.settings.mouse_emulation_sensitivity, 135);
        assert_eq!(f.l.settings.radial_wheel_slots, saved.radial_wheel_slots);
    }
    f.l.settings.controllers = false;
    f.settle();
    assert!(shows(&f, "Not used without Controllers"));
    click_value(&mut f, "Controller mouse sensitivity", "Reset");
    assert_eq!(
        f.l.settings.mouse_emulation_sensitivity,
        Settings::default().mouse_emulation_sensitivity
    );
    assert!(f.l.settings.mouse_fixed_step);
}

#[test]
fn inactive_scope_override_at_default_can_be_inherited_but_not_created() {
    let mut f = settings_with(Settings::default());
    f.hosts.list[0].record.settings =
        Some(serde_json::from_str(r#"{"gamepad_radial_wheel_button":"start"}"#).unwrap());
    let host = &f.hosts.list[0];
    f.l.open_host_settings(host.id, host);
    in_section(&mut f, "Controller");
    let row = "Radial wheel button";
    assert!(row_words(&f, row).contains(&"Use default"));
    click_value(&mut f, row, "Start");
    assert!(f.l.edit_overrides.has(&["gamepad_radial_wheel_button"]));
    click_value(&mut f, row, "Use default");
    assert!(f.l.edit_overrides.is_empty());
    f.l.settings_view.query = row.into();
    f.settle();
    assert!(shows(&f, "Turn on the radial wheel."));
    assert!(!row_words(&f, row).contains(&"Keep this value"));
}

#[test]
fn inactive_reset_returns_focus_to_the_link_then_navigation_leaves_the_row() {
    let mut f = settings_with(Settings {
        controller_mouse: false,
        mouse_fixed_step: true,
        ..Settings::default()
    });
    f.l.input_source = crate::input_source::InputSource::Keyboard;
    f.press_with(Key::F, egui::Modifiers::COMMAND);
    f.frame(vec![egui::Event::Text(
        "Step-based controller mouse".into(),
    )]);
    f.settle();
    f.press(Key::Escape);
    assert!(focus_shows(&f, "Controller mouse mode"));
    f.press(Key::ArrowLeft);
    assert!(focus_shows(&f, "Reset"));
    f.press(Key::Enter);
    assert!(!f.l.settings.mouse_fixed_step && !f.l.settings.controller_mouse);
    assert!(focus_shows(&f, "Controller mouse mode"));
    f.press(Key::ArrowUp);
    assert!(!focus_shows(&f, "Controller mouse mode"));
    assert!(f.ctx.memory(|m| m.focused()).is_some());
}

/// The Steam controller rows and "AMD stable clocks": where each is offered, off or automatic by
/// default, and saved under its own name.
#[test]
fn steam_button_and_amd_rows_show_only_where_they_work() {
    use crate::config::SteamControllerDirect;
    use crate::platform_hooks::{AmdForTest, set_amd_for_test};
    let linux = cfg!(target_os = "linux");
    let desktop = cfg!(any(target_os = "linux", windows, target_os = "macos"));
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    let id = f.hosts.list[0].id;
    for (screen, tv, amd) in [
        (Screen::Settings, false, AmdForTest::None),
        (Screen::Settings, false, AmdForTest::Battery),
        (Screen::Settings, false, AmdForTest::Desktop),
        (Screen::HostSettings(id), false, AmdForTest::Desktop),
        (Screen::Settings, true, AmdForTest::Desktop),
    ] {
        set_amd_for_test(amd);
        f.l.tv = tv;
        f.l.go(screen);
        let main = screen == Screen::Settings;
        for (section, key, expected) in [
            ("Controller", "local_steam_buttons", linux && !tv),
            (
                "Controller",
                "steam_controller_direct",
                desktop && main && !tv,
            ),
            (
                "Expert",
                "amd_low_latency_decode",
                linux && amd != AmdForTest::None && main && !tv,
            ),
            (
                "Expert",
                "amd_stable_clocks",
                linux && amd == AmdForTest::Desktop && main && !tv,
            ),
        ] {
            f.l.settings_view.section = section;
            f.settle();
            assert_eq!(
                setting_keys(&f).contains(&key),
                expected,
                "{key} on {screen:?}, TV {tv}, AMD {amd:?}"
            );
        }
    }
    set_amd_for_test(AmdForTest::None);

    let d = Settings::default();
    assert!(!d.local_steam_buttons && !d.amd_stable_clocks);
    assert_eq!(d.steam_controller_direct, SteamControllerDirect::Automatic);
    let saved = serde_json::json!({
        "local_steam_buttons": true,
        "steam_controller_direct": "Off",
        "amd_stable_clocks": true,
    });
    let s: Settings = serde_json::from_value(saved.clone()).unwrap();
    let back = serde_json::to_value(&s).unwrap();
    for (key, value) in saved.as_object().unwrap() {
        assert_eq!(&back[key], value, "{key}");
    }
}

/// "Use the game's Steam controller layout" needs a Nightjar that Steam started, is off until the
/// player turns it on, and may differ for a PC or a game.
#[test]
fn the_games_steam_layout_is_offered_only_under_steam() {
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    let id = f.hosts.list[0].id;
    for (screen, tv, in_steam) in [
        (Screen::Settings, false, true),
        (Screen::Settings, false, false),
        (Screen::HostSettings(id), false, true),
        (Screen::Settings, true, true),
    ] {
        crate::platform_hooks::start_in_steam_for_test(in_steam);
        f.l.tv = tv;
        f.l.go(screen);
        f.l.settings_view.section = "Controller";
        f.settle();
        assert_eq!(
            setting_keys(&f).contains(&"steam_game_layout"),
            in_steam && !tv,
            "{screen:?}, TV {tv}, under Steam {in_steam}"
        );
    }
    assert!(!Settings::default().steam_game_layout);
    let saved: Settings =
        serde_json::from_value(serde_json::json!({"steam_game_layout": true})).unwrap();
    assert!(saved.steam_game_layout);
}

/// "Sound output delay" is offered where the sound system takes it, on a computer only, and is saved
/// under its own name.
#[test]
fn sound_output_delay_shows_only_where_it_does_something() {
    use crate::config::SoundPeriod;
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    let id = f.hosts.list[0].id;
    for (screen, tv, offered, muted) in [
        (Screen::Settings, false, true, false),
        (Screen::Settings, false, false, false),
        (Screen::Settings, false, true, true),
        (Screen::Settings, true, true, false),
        (Screen::HostSettings(id), false, true, false),
    ] {
        crate::platform_hooks::offer_sound_period_for_test(offered);
        f.l.settings.mute_audio = muted;
        f.l.tv = tv;
        f.l.go(screen);
        f.l.settings_view.section = "Audio";
        f.settle();
        assert_eq!(
            setting_keys(&f).contains(&"sound_period"),
            offered && !tv && !muted && screen == Screen::Settings,
            "{screen:?}, TV {tv}, offered {offered}, muted {muted}"
        );
    }
    assert_eq!(Settings::default().sound_period, SoundPeriod::Automatic);
    let saved: Settings =
        serde_json::from_value(serde_json::json!({"sound_period": "Short"})).unwrap();
    assert_eq!(saved.sound_period, SoundPeriod::Short);
    assert_eq!(
        serde_json::to_value(&saved).unwrap()["sound_period"],
        "Short"
    );
}

/// "Where the sound plays" replaces the two audio switches with one choice, preserves saved
/// silence as "Muted" until changed, and lets profiles override the main setting.
#[test]
fn sound_destination_replaces_audio_switches_and_preserves_layers() {
    let mut f = settings_with(Settings {
        play_audio_on_host: true,
        mute_audio: false,
        ..Settings::default()
    });
    f.l.go(Screen::Settings);
    f.l.settings_view.section = "Audio";
    f.settle();
    assert!(shows(&f, "Where the sound plays"));
    assert!(shows(&f, "This device"));
    assert!(shows(&f, "Both"));
    assert!(shows(&f, "The PC"));
    assert!(!shows(&f, "Keep PC audio playing"));
    assert!(!shows(&f, "Mute audio"));

    // All four saved pairs round-trip and saved silence shows "Muted" without overwriting it.
    for (pc, muted, expects_muted_note) in [
        (false, false, false),
        (true, false, false),
        (true, true, false),
        (false, true, true),
    ] {
        f.l.settings.play_audio_on_host = pc;
        f.l.settings.mute_audio = muted;
        f.settle();
        assert_eq!(
            (f.l.settings.play_audio_on_host, f.l.settings.mute_audio),
            (pc, muted),
            "viewing must not rewrite saved switches"
        );
        assert_eq!(
            shows(&f, "Muted"),
            expects_muted_note,
            "pc={pc} muted={muted}"
        );
    }

    // Picking a segment writes the backing switch pair.
    click_text(&mut f, "The PC");
    assert_eq!(
        (f.l.settings.play_audio_on_host, f.l.settings.mute_audio),
        (true, true)
    );
    assert!(!shows(&f, "Muted"));
    click_text(&mut f, "This device");
    assert_eq!(
        (f.l.settings.play_audio_on_host, f.l.settings.mute_audio),
        (false, false)
    );

    // Profile layer overrides main setting.
    let main = Settings {
        play_audio_on_host: false,
        mute_audio: false,
        ..Settings::default()
    };
    let mut overrides = Overrides::default();
    let profile_src = Settings {
        play_audio_on_host: true,
        mute_audio: false,
        ..Settings::default()
    };
    overrides.capture(&profile_src, &["play_audio_on_host"]);
    let effective = overrides.apply(&main);
    assert_eq!(
        (effective.play_audio_on_host, effective.mute_audio),
        (true, false)
    );

    // TV offers This device and Both only.
    f.l.tv = true;
    f.settle();
    assert!(shows(&f, "This device"));
    assert!(shows(&f, "Both"));
    assert!(!shows(&f, "The PC"));
}

/// Optional screenshot generator for the approved-picture comparison sheet (runs only when
/// `SOUND_CHOICE_SHOT_DIR` is set).
#[test]
#[ignore = "writes PNGs; set SOUND_CHOICE_SHOT_DIR"]
fn sound_destination_shots() {
    let Some(dir) = std::env::var_os("SOUND_CHOICE_SHOT_DIR").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let settings = Settings {
        play_audio_on_host: true,
        mute_audio: false,
        ..Settings::default()
    };
    for (name, width, height, ios) in [
        ("phone-audio", 412.0, 820.0, true),
        ("desktop-audio", 1040.0, 720.0, false),
    ] {
        let mut f = settings_with(settings.clone());
        f.size = vec2(width, height);
        f.shots = true;
        f.l.logo = None;
        f.l.ios = ios;
        f.l.go(Screen::Settings);
        f.l.settings_view.section = "Audio";
        f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
        f.l.settings_view.to_top = true;
        f.ctx.set_pixels_per_point(2.0);
        f.settle();
        f.shoot(&dir, name);
    }
    // Exceptional state: saved silence (false, true) shows "Muted" until changed.
    let mut f = settings_with(Settings {
        play_audio_on_host: false,
        mute_audio: true,
        ..Settings::default()
    });
    f.size = vec2(412.0, 820.0);
    f.shots = true;
    f.l.logo = None;
    f.l.ios = true;
    f.l.go(Screen::Settings);
    f.l.settings_view.section = "Audio";
    f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
    f.l.settings_view.to_top = true;
    f.ctx.set_pixels_per_point(2.0);
    f.settle();
    f.shoot(&dir, "phone-audio-muted");
}

/// Scroll speed steps down to 1 %, and a third of the way along its rail is still a slow speed: an iPad's
/// trackpad needs the low ones.
#[test]
fn scroll_speed_reaches_one_percent_with_room_for_slow_speeds() {
    let mut f = settings_with(Settings {
        scroll_speed: 2,
        ..Settings::default()
    });
    f.l.ios = true;
    f.l.settings_view.query = "scroll speed".into();
    f.settle();
    let row = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Scroll speed")
        .unwrap()
        .1;
    let rail = f
        .ctx
        .viewport(|v| {
            let layers = v.prev_pass.widgets.layers();
            let mut rails = layers.flat_map(|(_, all)| all.iter()).filter(|w| {
                w.sense.senses_drag()
                    && !w.sense.senses_click()
                    && w.sense.is_focusable()
                    && (w.rect.center().y - row.center().y).abs() < 60.0
            });
            rails.next().map(|w| w.id)
        })
        .expect("the slider's rail");
    f.ctx.memory_mut(|m| m.request_focus(rail));
    f.settle();
    f.press(Key::ArrowLeft);
    assert_eq!(f.l.settings.scroll_speed, 1);
    let rect = f.ctx.read_response(rail).unwrap().rect;
    let third = Pos2::new(rect.left() + rect.width() / 3.0, rect.center().y);
    f.click_at(third, egui::PointerButton::Primary);
    assert!(
        (4..=10).contains(&f.l.settings.scroll_speed),
        "{}",
        f.l.settings.scroll_speed
    );
}

#[test]
fn mac_vrr_awake_core_row_shows_only_on_apple_silicon_vrr_main_settings() {
    let apple_silicon = cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let label = "Steadier frames on a variable refresh display";

    let mut f = settings_read_with(Settings {
        vrr: true,
        ..Settings::default()
    });
    f.l.tearing_supported = true;
    in_section(&mut f, "Display & image");

    let keys = setting_keys(&f);
    assert_eq!(shows(&f, label), apple_silicon, "{:?}", f.drawn);
    assert_eq!(
        keys.contains(&"mac_vrr_awake_core"),
        apple_silicon,
        "{keys:?}"
    );
    if apple_silicon {
        let vrr_pos = keys.iter().position(|k| *k == "vrr").expect("vrr row");
        assert_eq!(
            keys.get(vrr_pos + 1),
            Some(&"mac_vrr_awake_core"),
            "directly below Variable refresh rate: {keys:?}"
        );
        assert!(!f.l.settings.mac_vrr_awake_core);
        let bounds = f
            .access
            .as_ref()
            .expect("AccessKit is on")
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label) && n.toggled().is_some())
            .map(|(_, n)| n.bounds().expect("laid out"))
            .unwrap_or_else(|| panic!("switch {label} not found"));
        let at = Pos2::new(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        f.click_at(at, egui::PointerButton::Primary);
        f.settle();
        assert!(f.l.settings.mac_vrr_awake_core);
    }

    // Hidden when VRR is off.
    f.l.settings.vrr = false;
    f.settle();
    assert!(!shows(&f, label), "{:?}", f.drawn);

    // Hidden when display cannot follow VRR.
    f.l.settings.vrr = true;
    f.l.tearing_supported = false;
    f.settle();
    assert!(!shows(&f, label), "{:?}", f.drawn);

    // Hidden on layered (PC/profile) settings.
    f.l.tearing_supported = true;
    f.l.go(Screen::HostSettings(1));
    f.settle();
    in_section(&mut f, "Display & image");
    assert!(!shows(&f, label), "{:?}", f.drawn);
}

#[test]
fn mac_vrr_own_space_hint_matches_window_mode() {
    use crate::config::WindowMode;
    use crate::ui::settings::mac_vrr_needs_own_space;

    // Non-macOS never shows the macOS Own Space hint.
    for mode in [
        WindowMode::Fullscreen,
        WindowMode::Borderless,
        WindowMode::Space,
        WindowMode::Windowed,
    ] {
        assert!(!mac_vrr_needs_own_space(false, false, mode, false));
        assert!(!mac_vrr_needs_own_space(false, true, mode, true));
    }

    // macOS main settings: every mode except Own Space needs Own Space.
    assert!(!mac_vrr_needs_own_space(
        true,
        false,
        WindowMode::Space,
        false
    ));
    assert!(!mac_vrr_needs_own_space(
        true,
        false,
        WindowMode::Space,
        true
    ));
    assert!(mac_vrr_needs_own_space(
        true,
        false,
        WindowMode::Borderless,
        false
    ));
    assert!(mac_vrr_needs_own_space(
        true,
        false,
        WindowMode::Fullscreen,
        false
    ));
    assert!(mac_vrr_needs_own_space(
        true,
        false,
        WindowMode::Windowed,
        false
    ));

    // macOS layered settings: Borderless inherits Own Space only when Nightjar started in Spaces.
    assert!(!mac_vrr_needs_own_space(
        true,
        true,
        WindowMode::Borderless,
        true
    ));
    assert!(mac_vrr_needs_own_space(
        true,
        true,
        WindowMode::Borderless,
        false
    ));
    assert!(mac_vrr_needs_own_space(
        true,
        true,
        WindowMode::Fullscreen,
        true
    ));

    let hint = "Choose Own Space as the window mode to use it.";
    let mut f = settings_with(Settings {
        vrr: true,
        window_mode: WindowMode::Borderless,
        ..Settings::default()
    });
    f.l.tearing_supported = true;
    in_section(&mut f, "Display & image");
    assert_eq!(shows(&f, hint), cfg!(target_os = "macos"), "{:?}", f.drawn);

    f.l.settings.window_mode = WindowMode::Space;
    f.settle();
    assert!(!shows(&f, hint), "{:?}", f.drawn);

    // Windowed keeps its existing V-Sync fallback note when VRR is on.
    f.l.settings.window_mode = WindowMode::Windowed;
    f.settle();
    assert!(
        shows(
            &f,
            "In Windowed mode, Variable refresh rate falls back to your V-Sync setting."
        ),
        "{:?}",
        f.drawn
    );
}

#[cfg(target_os = "linux")]
#[test]
fn sound_quality_row_gates_on_pc_offer_and_reports_only_pc_status() {
    use crate::config::SoundQuality;
    let help = "Higher rates send the PC's sound unchanged, for stereo and a good DAC. Needs up to 15 Mbps.";
    let render = |f: &mut Frames, shot: Option<&std::path::Path>| -> String {
        let size = vec2(1180.0, 900.0);
        let look = crate::theme::Look::of(crate::config::Theme::Dark, false, false);
        crate::theme::own_look(look);
        crate::strings::set(crate::strings::Lang::En);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        crate::theme::fonts_for(&ctx, crate::strings::Lang::En);
        f.l.screen = Screen::Settings;
        f.l.settings_view.section = "Audio";
        f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
        let mut canvas = shot.map(|_| crate::shot::Canvas::new(size.x as usize, size.y as usize));
        let mut all_text = String::new();
        for pass in 0..6 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(f64::from(pass) * 0.05),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let view = View {
                    hosts: &f.hosts,
                    pads: &f.pads,
                    connecting: None,
                    waking: None,
                };
                let _ = f.l.ui(ui, view);
            });
            if let Some(c) = canvas.as_mut() {
                c.update_textures(&out.textures_delta);
            }
            if pass == 5 {
                let mut stack = std::mem::take(&mut out.shapes);
                if let Some(c) = canvas.as_mut() {
                    let primitives = ctx.tessellate(stack.clone(), out.pixels_per_point);
                    c.paint(&primitives, out.pixels_per_point);
                }
                while let Some(clipped) = stack.pop() {
                    if let egui::Shape::Text(t) = clipped.shape {
                        all_text.push_str(t.galley.text());
                        all_text.push('\n');
                    } else if let egui::Shape::Vec(v) = clipped.shape {
                        for s in v {
                            stack.push(egui::epaint::ClippedShape {
                                clip_rect: clipped.clip_rect,
                                shape: s,
                                transform_after_tessellation: clipped.transform_after_tessellation,
                            });
                        }
                    }
                }
            }
            out.textures_delta.clear();
        }
        if let (Some(c), Some(p)) = (canvas, shot) {
            c.save(p);
        }
        all_text
    };

    // 1. PC without Hi-Res PCM offer: greyed with short reason.
    let xml_old = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state><Permission>1</Permission></root>";
    let info_old = nightjar_policy::http::ServerInfo::parse(xml_old, 47989).unwrap();
    let mut f = Frames::with(record("PC", true, false), Reach::Online, Some(info_old), Vec::new());
    let text_old = render(&mut f, None);
    assert!(text_old.contains("Sound quality"), "{text_old}");
    assert!(text_old.contains("Not offered by this PC"), "{text_old}");
    assert!(!text_old.contains("Exact") && !text_old.contains("Converted"));
    let _ = help;

    // 2. Baseline AudioHiResPcmVersion=1 (even with AudioHiResPcmMaxRate) must stay greyed:
    // rates above 48 kHz require wire version 2 (1152 B, Traverse IPv6 safe).
    let xml_v1 = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state><Permission>1</Permission><AudioHiResPcmVersion>1</AudioHiResPcmVersion><AudioHiResPcmMaxRate>192000</AudioHiResPcmMaxRate></root>";
    let info_v1 = nightjar_policy::http::ServerInfo::parse(xml_v1, 47989).unwrap();
    let mut f = Frames::with(record("PC", true, false), Reach::Online, Some(info_v1), Vec::new());
    let text_v1 = render(&mut f, None);
    assert!(
        text_v1.contains("Not offered by this PC"),
        "baseline AudioHiResPcmVersion=1 must not unlock Hi-Res rates: {text_v1}"
    );

    // 3. PC advertising AudioHiResPcmVersion=2 and AudioHiResPcmMaxRate > 48000 enables the row
    // with no dead badge on the launcher Settings page.
    let xml_new = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state><Permission>1</Permission><AudioHiResPcmVersion>2</AudioHiResPcmVersion><AudioHiResPcmMaxRate>192000</AudioHiResPcmMaxRate></root>";
    let info_new = nightjar_policy::http::ServerInfo::parse(xml_new, 47989).unwrap();
    let mut f = Frames::with(record("PC", true, false), Reach::Online, Some(info_new), Vec::new());
    f.l.settings.sound_quality = SoundQuality::Hz96000;
    let shot_path = std::env::var_os("NIGHTJAR_SHOTS").map(|d| {
        let d = std::path::PathBuf::from(d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("real.png")
    });
    let text_new = render(&mut f, shot_path.as_deref());
    assert!(text_new.contains("Sound quality"));
    assert!(text_new.contains("96 kHz"));
    assert!(!text_new.contains("Not offered by this PC"));
    assert!(
        !text_new.contains("Exact") && !text_new.contains("Converted"),
        "launcher Settings page must not show a dead Exact/Converted badge: {text_new}"
    );

    // 4. Spatial sound greys the row with a clear reason.
    f.l.settings.spatial_sound = true;
    let text_spatial = render(&mut f, None);
    assert!(
        text_spatial.contains("Not used with Spatial sound"),
        "{text_spatial}"
    );
}

#[test]
fn mac_vrr_rows_draw_on_preview_canvas() {
    use crate::config::{Language, Theme, WindowMode};
    use crate::ui::settings::draw_mac_vrr_rows_preview;

    let dir = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from);
    if let Some(ref d) = dir {
        std::fs::create_dir_all(d).unwrap();
    }
    let path = dir.as_ref().map(|d| d.join("row.png"));
    let look = crate::theme::Look::of(Theme::Dark, false, false);
    crate::theme::own_look(look);
    crate::strings::set(crate::strings::Lang::En);
    let ctx = egui::Context::default();
    crate::theme::apply(&ctx);
    crate::theme::fonts_for(&ctx, crate::strings::Lang::En);
    let size = vec2(920.0, 500.0);
    let defaults: &'static Settings = Box::leak(Box::new(Settings::default()));
    let mut settings = Settings {
        language: Language::English,
        theme: Theme::Dark,
        window_mode: WindowMode::Borderless,
        vrr: true,
        mac_vrr_awake_core: false,
        ..Settings::default()
    };
    let mut canvas = path
        .as_ref()
        .map(|_| crate::shot::Canvas::new(size.x as usize, size.y as usize));
    let mut open_previews = Vec::new();
    for pass in 0..6 {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(f64::from(pass) * 0.05),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::new()
                        .fill(*crate::theme::SURFACE_LOWEST)
                        .inner_margin(egui::Margin::same(32)),
                )
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new("Display & image")
                            .size(crate::ui::design_tokens::TYPE_TITLE_SIZE)
                            .strong()
                            .color(*crate::theme::ON_SURFACE),
                    );
                    ui.add_space(16.0);
                    egui::Frame::new()
                        .fill(*crate::theme::SURFACE)
                        .corner_radius(egui::CornerRadius::same(crate::theme::radius::PANEL))
                        .inner_margin(egui::Margin::symmetric(20, 14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            draw_mac_vrr_rows_preview(
                                ui,
                                &mut settings,
                                defaults,
                                &mut open_previews,
                            );
                        });
                });
        });
        if let Some(c) = canvas.as_mut() {
            c.update_textures(&out.textures_delta);
            if pass == 5 {
                let primitives = ctx.tessellate(out.shapes, out.pixels_per_point);
                c.paint(&primitives, out.pixels_per_point);
            }
        }
        out.textures_delta.clear();
    }
    if let (Some(c), Some(p)) = (canvas, path) {
        c.save(&p);
    }
}
