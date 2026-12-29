//! Settings tests for screenshots, network tests, jumbo packets, keyboard/system keys, and row layout.

use super::*;

/// The settings page in every state worth a look, at 1280x800 (150 %) and 1920x1080: every
/// section with its main rows (`settings-section-N`) and with its fold open (`-more`, `-more-end`),
/// and Variable refresh rate where the display offers it (`settings-vrr`, `-list`, `-custom`).
/// `NIGHTJAR_SHOTS=<dir> cargo test -p nightjar-desktop settings_screenshots -- --ignored`.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn settings_screenshots() {
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).expect("the folder for the screenshots");
    let only = std::env::var("NIGHTJAR_SHOTS_ONLY").unwrap_or_default();
    for (width, height, ppp) in [(1280.0, 800.0, 1.5), (1920.0, 1080.0, 1.0)] {
        for high in [false, true] {
            let size = format!(
                "{}x{}{}",
                width as u32,
                height as u32,
                if high { "-high-contrast" } else { "" }
            );
            let fresh = || {
                let mut f = home_with_games(1);
                f.size = vec2(width, height);
                f.native_ppp = ppp;
                f.shots = true;
                // The logo went up in frames before shots were kept; load it again so they see it.
                f.l.logo = None;
                f.l.settings.high_contrast = high;
                f.l.settings.fps = 60;
                f.l.settings.bitrate_kbps = 40_000;
                f
            };
            let shoot = |f: &mut Frames, page: &str| {
                let full = format!("{page}-{size}");
                f.settle();
                f.settle();
                if only.is_empty() || only.split(',').any(|p| full.contains(p)) {
                    f.shoot(&dir, &full);
                }
            };
            let mut f = fresh();
            f.l.go(Screen::Settings);
            shoot(&mut f, "settings");
            // More settings chosen: Profiles and the sections of detail under the simple ones.
            f.l.settings_view.rail_more = true;
            shoot(&mut f, "settings-more");
            f.l.settings_view.section = "Video";
            f.l.settings_view.to_top = true;
            f.settle();
            // A row's hint, under the pointer.
            let rate = f
                .placed
                .iter()
                .find(|(t, ..)| t == "Frame rate")
                .expect("the row")
                .1
                .center();
            f.frame(vec![egui::Event::PointerMoved(rate)]);
            shoot(&mut f, "settings-hint");
            f.frame(vec![egui::Event::PointerGone]);
            f.l.settings_view.section = "Mouse & keyboard";
            f.l.settings_view.to_top = true;
            shoot(&mut f, "settings-controls");
            if high {
                continue;
            }
            // Every section: its main rows, then its fold open, top and end.
            for (at, section) in SETTINGS_SECTIONS.iter().enumerate() {
                f.l.settings_view.section = section;
                f.l.settings_view.more = [false; crate::ui::settings::SECTION_COUNT];
                f.l.settings_view.to_top = true;
                shoot(&mut f, &format!("settings-section-{at}"));
                f.l.settings_view.more[at] = true;
                f.l.settings_view.to_top = true;
                shoot(&mut f, &format!("settings-section-{at}-more"));
                f.scroll_to_end();
                shoot(&mut f, &format!("settings-section-{at}-more-end"));
            }
            f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
            // Dual screen mode on: Second screen resolution can be changed.
            f.l.settings.dual_screen = true;
            f.l.settings_view.section = "Streaming";
            f.l.settings_view.to_top = true;
            f.settle();
            f.scroll_to_end();
            shoot(&mut f, "settings-dual-screen");
            f.l.settings.dual_screen = false;
            f.l.settings_view.query = "bitrate".into();
            shoot(&mut f, "settings-search");
            f.l.settings_view.query = "teleport".into();
            shoot(&mut f, "settings-search-nothing");
            f.l.settings_view.query.clear();
            // Customized only: the changed settings of every section, and with none changed.
            f.l.settings_view.set_customized_only(true);
            shoot(&mut f, "settings-customized");
            let changed = std::mem::take(&mut f.l.settings);
            f.l.settings_view.set_customized_only(true);
            shoot(&mut f, "settings-customized-nothing");
            f.l.settings = changed;
            f.l.settings_view.set_customized_only(false);
            f.l.settings_view.section = "App";
            f.l.settings_view.confirm_reset = true;
            f.l.settings_view.to_top = true;
            f.settle();
            f.scroll_to_end();
            shoot(&mut f, "settings-reset-all");
            f.l.settings_view.confirm_reset = false;
            f.l.settings_view.section = "Video";
            // Variable refresh rate on a display that offers it.
            let mut f = fresh();
            f.l.tearing_supported = true;
            f.l.go(Screen::Settings);
            f.l.settings_view.section = "Display & image";
            f.l.settings_view.to_top = true;
            shoot(&mut f, "settings-vrr");
            // Presets at the defaults (Native marked), with Desktop text, and the question a chip asks.
            let mut f = fresh();
            (f.l.settings.fps, f.l.settings.bitrate_kbps) = (0, 0);
            f.l.go(Screen::Settings);
            f.l.settings_view.section = "Video";
            shoot(&mut f, "settings-presets-native");
            apply_preset(&mut f.l.settings, Preset::DesktopText, None);
            shoot(&mut f, "settings-presets-desktop-text");
            f.l.ask(Dialog::ConfirmPreset(Preset::BatterySaver));
            shoot(&mut f, "dialog-preset");
            f.l.dialog = Dialog::None;
            // The microphone's rows.
            f.l.settings.microphone = true;
            f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
            f.l.settings_view.section = "Audio";
            f.l.settings_view.to_top = true;
            shoot(&mut f, "settings-microphone");
            // Frame pacing's list on a screen without VRR.
            let mut f = fresh();
            f.l.go(Screen::Settings);
            f.l.settings_view.section = "Display & image";
            f.l.settings_view.to_top = true;
            f.settle();
            click_value(&mut f, "Frame pacing", "Low latency");
            shoot(&mut f, "settings-frame-pacing-list");
            // About: the version, the source link and the credits, top and end.
            let mut f = fresh();
            f.l.go(Screen::Settings);
            f.l.open(Screen::About);
            shoot(&mut f, "about");
            f.scroll_to_end();
            shoot(&mut f, "about-end");
            // The tests in the main settings: no PC that runs them, one, and two with the PC's list
            // and a saved pace.
            for count in 0..3 {
                let mut f = fresh();
                f.hosts = network_test_pcs(
                    &[("Desk", true, Reach::Online), ("Den", true, Reach::Offline)][..count],
                );
                if count == 2 {
                    f.hosts.list[0].record.pace = Some(crate::config::PaceCalibration {
                        pace_mbps: 180,
                        client_link_mbps: 1000,
                        host_link_mbps: 2500,
                        wifi: false,
                        ssid: None,
                        qualified: true,
                    });
                }
                f.l.go(Screen::Settings);
                f.l.settings_view.more = [true; crate::ui::settings::SECTION_COUNT];
                f.l.settings_view.section = "Streaming";
                f.l.settings_view.to_top = true;
                shoot(&mut f, &format!("settings-connection-test-{count}"));
                f.l.settings_view.section = "Expert";
                f.l.settings_view.to_top = true;
                shoot(&mut f, &format!("settings-frame-pace-{count}"));
            }
            // Bitrate on mobile data, with a cap set on the Profiles page.
            let mut f = fresh();
            f.l.profiles.mobile_limit_kbps = 10_000;
            f.l.go(Screen::Settings);
            shoot(&mut f, "settings-mobile-bitrate");
            // A PC's settings with two of its own values, over a profile.
            let mut f = fresh();
            let pc = f.hosts.list[0].id;
            let travel =
                f.l.profiles
                    .create(
                        "Travel",
                        serde_json::from_str(r#"{"bitrate_kbps":20000}"#).unwrap(),
                    )
                    .unwrap();
            f.l.profiles.active = Some(travel);
            f.hosts.list[0].record.settings =
                Some(serde_json::from_str(r#"{"fps":120,"hdr":true}"#).unwrap());
            f.l.open_host_settings(pc, &f.hosts.list[0]);
            shoot(&mut f, "pc-settings");
            f.l.settings_view.section = "Debug";
            f.l.settings_view.to_top = true;
            shoot(&mut f, "pc-settings-debug");
            f.l.settings_view.section = "Video";
            // A game's settings: one of its own, the rest from the PC, the profile and the main settings.
            let app = nightjar_policy::http::App {
                name: "Racing Game".into(),
                uuid: "install-0".into(),
                ..game(1000)
            };
            f.l.open_app_settings(pc, &f.hosts.list[0], app);
            f.l.edit_overrides.capture(
                &Settings {
                    codec: CodecPreference::Hevc,
                    ..Settings::default()
                },
                &["codec"],
            );
            f.l.edit_settings = f.l.edit_overrides.apply(&f.l.inherited_settings);
            shoot(&mut f, "game-settings");
            // The main settings while a profile is in use.
            f.l.go(Screen::Settings);
            shoot(&mut f, "settings-profile-in-use");
        }
    }
}

/// Jumbo video packets appear only when a saved PC offers more than stock 1400-byte packets;
/// the row's own switch is the `jumbo_frames` setting, off by default.
#[test]
fn jumbo_video_packets_are_offered_only_by_a_pc_that_offers_them() {
    use egui::accesskit::Role;
    let mut plain = settings_read_with(Settings::default());
    in_section(&mut plain, "Streaming");
    assert!(
        !shows(&plain, "Jumbo frames (9000-byte)"),
        "{:?}",
        plain.drawn
    );

    let mut f = settings_with_pcs(&[("Desk", true, Reach::Online)]);
    in_section(&mut f, "Streaming");
    assert!(shows(&f, "Jumbo frames (9000-byte)"), "{:?}", f.drawn);
    assert!(!f.l.settings.jumbo_frames, "off by default");
    let bounds = f
        .access
        .as_ref()
        .expect("AccessKit is on")
        .nodes
        .iter()
        .find(|(_, n)| n.role() == Role::Switch && n.label() == Some("Jumbo frames (9000-byte)"))
        .map(|(_, n)| n.bounds().expect("laid out"))
        .expect("the row's switch");
    let at = Pos2::new(
        ((bounds.x0 + bounds.x1) / 2.0) as f32,
        ((bounds.y0 + bounds.y1) / 2.0) as f32,
    );
    f.click_at(at, egui::PointerButton::Primary);
    assert!(f.l.settings.jumbo_frames, "the row turns the setting on");

    // A PC's own page edits no global network rows; the setting is in the main settings.
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    in_section(&mut f, "Streaming");
    assert!(!shows(&f, "Jumbo frames (9000-byte)"), "{:?}", f.drawn);
}

/// A customer looked for the PyroWave calibration in Settings: Connection test is one of
/// Streaming's main rows, the frame pace is under Debug › Diagnostics, as on a PC's own
/// settings, and the search finds both.
#[test]
fn the_connection_test_and_frame_pace_are_in_the_main_settings_and_a_pcs_own() {
    let mut f = settings_with_pcs(&[("Desk", true, Reach::Online)]);
    let id = f.hosts.list[0].id;
    for page in [Screen::Settings, Screen::HostSettings(id)] {
        if page != Screen::Settings {
            f.l.open_host_settings(id, &f.hosts.list[0]);
        }
        in_section(&mut f, "Streaming");
        assert!(
            f.l.settings_view
                .drawn
                .contains(&("connection_test", false)),
            "{page:?}: a main row: {:?}",
            f.l.settings_view.drawn
        );
        // One PC is the PC: nothing to choose. An action: no box of a PC's own, no Reset.
        assert_eq!(row_words(&f, "Connection test"), ["Test"], "{page:?}");
        let commands = click_text(&mut f, "Test");
        assert!(
            matches!(commands[..], [Command::NetworkTest { host, calibrate: false }] if host == id),
            "{page:?}: {} commands",
            commands.len()
        );
        in_section(&mut f, "Debug");
        assert!(shows(&f, "Diagnostics"), "{page:?}: {:?}", f.drawn);
        assert_eq!(
            row_words(&f, "PyroWave pace calibration"),
            ["Calibrate"],
            "{page:?}: nothing to clear before a calibration"
        );
        let commands = click_text(&mut f, "Calibrate");
        assert!(
            matches!(commands[..], [Command::NetworkTest { host, calibrate: true }] if host == id),
            "{page:?}: {} commands",
            commands.len()
        );
    }
    // A saved pace says so and can be cleared, from the main settings too.
    f.hosts.list[0].record.pace = Some(crate::config::PaceCalibration {
        pace_mbps: 180,
        client_link_mbps: 1000,
        host_link_mbps: 2500,
        wifi: false,
        ssid: None,
        qualified: true,
    });
    f.l.go(Screen::Settings);
    in_section(&mut f, "Debug");
    assert!(shows(&f, "180 Mbps · confirmed"), "{:?}", f.drawn);
    let commands = click_text(&mut f, "Clear");
    assert!(
        matches!(commands[..], [Command::ClearPace(host)] if host == id),
        "{} commands",
        commands.len()
    );

    let at = |name: &str| SETTINGS_SECTIONS.iter().position(|s| *s == name).unwrap();
    for (query, row, section) in [
        ("connection test", "Connection test", "Streaming"),
        ("download speed", "Connection test", "Streaming"),
        ("pyrowave pace", "PyroWave pace calibration", "Debug"),
        ("diagnostics", "PyroWave pace calibration", "Debug"),
    ] {
        f.l.settings_view.query = query.into();
        f.settle();
        assert!(
            shows(&f, row) && f.l.settings_view.found[at(section)] > 0,
            "{query}: {:?} {:?}",
            f.l.settings_view.found,
            f.drawn
        );
    }
    f.l.settings_view.query = "pyrowave pace".into();
    f.settle();
    assert!(!shows(&f, "Connection test"), "{:?}", f.drawn);
}

/// With several paired PCs a list beside each test chooses the one tested: the first that is
/// online until the user picks another, never one that is not paired. One off the network says so.
#[test]
fn the_main_settings_tests_choose_among_several_paired_pcs() {
    let mut f = settings_with_pcs(&[
        ("Loft", false, Reach::Online),
        ("Desk", true, Reach::Offline),
        ("Den", true, Reach::Online),
    ]);
    let (loft, desk, den) = (f.hosts.list[0].id, f.hosts.list[1].id, f.hosts.list[2].id);
    in_section(&mut f, "Streaming");
    let words = row_words(&f, "Connection test");
    assert!(
        words.contains(&"Test") && words.contains(&"Den"),
        "the paired PC that is online: {words:?}"
    );
    assert_eq!(
        f.l.settings_view.test_pc, None,
        "nothing is chosen until the user does"
    );
    let commands = click_text(&mut f, "Test");
    assert!(
        matches!(commands[..], [Command::NetworkTest { host, calibrate: false }] if host == den),
        "{} commands",
        commands.len()
    );

    // The list has the paired PCs only; choosing one moves both tests to it.
    click_text(&mut f, "Den");
    assert!(shows(&f, "Desk") && !shows(&f, "Loft"), "{:?}", f.drawn);
    click_last(&mut f, "Desk");
    assert_eq!(f.l.settings_view.test_pc, Some(desk));
    // It is off the network: both tests wait for it.
    let words = row_words(&f, "Connection test");
    assert!(
        words.contains(&"Desk") && words.contains(&"Offline") && !words.contains(&"Test"),
        "{words:?}"
    );
    in_section(&mut f, "Debug");
    let words = row_words(&f, "PyroWave pace calibration");
    assert!(
        words.contains(&"Desk") && words.contains(&"Offline") && !words.contains(&"Calibrate"),
        "{words:?}"
    );
    f.hosts.list[1].reach = Reach::Online;
    f.settle();
    let commands = click_text(&mut f, "Calibrate");
    assert!(
        matches!(commands[..], [Command::NetworkTest { host, calibrate: true }] if host == desk),
        "{} commands",
        commands.len()
    );

    // The choice is the launcher's, not a setting, and holds only while that PC is listed.
    assert_eq!(f.l.settings, Settings::default());
    let pc = |f: &Frames, chosen| {
        network_test_pc(
            &test_pcs(Screen::Settings, &f.hosts, Host::bandwidth_test),
            chosen,
        )
        .map(|h| h.id)
    };
    assert_eq!(pc(&f, Some(den)), Some(den));
    assert_eq!(
        pc(&f, Some(loft)),
        Some(desk),
        "not paired: the first paired PC that is online"
    );
    assert_eq!(pc(&f, Some(u64::MAX)), Some(desk), "forgotten");
    f.hosts.list[1].reach = Reach::Offline;
    f.hosts.list[2].reach = Reach::Unknown;
    assert_eq!(
        pc(&f, None),
        Some(desk),
        "none online: the first paired one"
    );

    // One paired PC beside one that is not: nothing to choose.
    let mut f = settings_with_pcs(&[
        ("Loft", false, Reach::Online),
        ("Desk", true, Reach::Online),
    ]);
    in_section(&mut f, "Streaming");
    assert_eq!(row_words(&f, "Connection test"), ["Test"], "{:?}", f.drawn);
}

/// The tests are drawn only with a paired PC that runs them: none without one; the rows around
/// them stay. Connection test measures ping, jitter and loss on any paired PC, so a PC whose host
/// has no speed test has its row (and the delay alone), as on Android.
#[test]
fn the_tests_have_no_row_without_a_pc_that_runs_them() {
    for pcs in [&[][..], &[("Loft", false, Reach::Online)][..]] {
        let mut f = settings_with_pcs(pcs);
        in_section(&mut f, "Streaming");
        assert!(
            !shows(&f, "Connection test")
                && shows(&f, "Auto-reconnect")
                && shows(&f, "Seamless network roaming"),
            "{:?}",
            f.drawn
        );
        in_section(&mut f, "Debug");
        assert!(
            !shows(&f, "PyroWave pace calibration") && shows(&f, "Error correction (FEC)"),
            "{:?}",
            f.drawn
        );
        assert!(test_pcs(Screen::Settings, &f.hosts, Host::bandwidth_test).is_empty());
    }
    // A paired PC that never said it has a speed test (stock hosts): the delay test is there.
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "Streaming");
    assert_eq!(row_words(&f, "Connection test"), ["Test"], "{:?}", f.drawn);
    let id = f.hosts.list[0].id;
    let commands = click_text(&mut f, "Test");
    assert!(
        matches!(commands[..], [Command::NetworkTest { host, calibrate: false }] if host == id),
        "{} commands",
        commands.len()
    );
    in_section(&mut f, "Debug");
    assert!(
        !shows(&f, "PyroWave pace calibration"),
        "no calibration without PyroWave: {:?}",
        f.drawn
    );
}

/// Nightjar #87: system keys can go to the PC only while the stream is full screen. One row with
/// Send system keys' choices, saved in its two switches as before.
#[test]
fn system_keys_only_in_full_screen_is_a_choice_of_send_system_keys() {
    let defaults = Settings::default();
    assert!(
        defaults.capture_system_keys && !defaults.system_keys_fullscreen_only,
        "as before: in a window too"
    );
    let old: Settings = serde_json::from_str(r#"{"capture_system_keys":false}"#).unwrap();
    assert!(
        !old.capture_system_keys && !old.system_keys_fullscreen_only,
        "a settings file from before"
    );
    let saved = serde_json::to_value(Settings {
        system_keys_fullscreen_only: true,
        ..Settings::default()
    })
    .unwrap();
    assert_eq!(
        (
            saved["capture_system_keys"].as_bool(),
            saved["system_keys_fullscreen_only"].as_bool()
        ),
        (Some(true), Some(true))
    );
    let mut f = settings_with(Settings::default());
    f.l.settings_view.section = "Mouse & keyboard";
    open_folds(&mut f);
    assert!(
        shows(&f, "Send system keys") && !shows(&f, "System keys only in full screen"),
        "{:?}",
        f.drawn
    );
    let rows = setting_keys(&f);
    let at = rows
        .iter()
        .position(|key| *key == "capture_system_keys")
        .unwrap();
    assert_eq!(rows[at + 1], "right_alt_as_meta", "one row");
}

/// "Auto-open keyboard for text fields", as on Android: on by default, also for a settings file from
/// before it, folded in Controls › Keyboard beside Clipboard sync, and a PC's own page has it too.
#[test]
fn keyboard_follows_text_fields_is_a_controls_setting_on_by_default() {
    assert!(Settings::default().keyboard_follows_text_fields);
    let old: Settings = serde_json::from_str("{}").unwrap();
    assert!(
        old.keyboard_follows_text_fields,
        "a settings file from before"
    );
    let off: Settings = serde_json::from_str(r#"{"keyboard_follows_text_fields":false}"#).unwrap();
    assert!(!off.keyboard_follows_text_fields);
    let mut f = settings_with(Settings::default());
    let id = f.hosts.list[0].id;
    for screen in [Screen::Settings, Screen::HostSettings(id)] {
        f.l.go(screen);
        f.l.settings_view.section = "Mouse & keyboard";
        open_folds(&mut f);
        let rows = setting_keys(&f);
        let at = rows
            .iter()
            .position(|key| *key == "keyboard_follows_text_fields")
            .unwrap_or_else(|| panic!("{screen:?}: {rows:?}"));
        assert_eq!(
            rows[at + 1],
            "clipboard_sync",
            "{screen:?}: adjacent under Keyboard, as on Android"
        );
        assert!(
            shows(&f, "Auto-open keyboard for text fields"),
            "{:?}",
            f.drawn
        );
    }
    assert!(ANDROID_KEYS.contains(&(
        "keyboard_follows_text_fields",
        "checkbox_keyboard_follows_text_fields"
    )));
}

/// Mouse speed does nothing with Desktop pointer and says so; it stays, since the stream's shortcut
/// changes the mode and a trackpad on iOS uses it in every mode.
#[test]
fn rows_follow_the_mouse_mode() {
    use crate::config::MouseMode;
    let mut f = settings_with(Settings {
        mouse_mode: MouseMode::Absolute,
        ..Settings::default()
    });
    open_folds(&mut f);
    in_section(&mut f, "Mouse & keyboard");
    assert!(
        shows(&f, "Mouse speed") && shows(&f, "Not used with Desktop pointer"),
        "Mouse speed: {:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "Not used: this computer has no on-screen keyboard"),
        "built-in PC keyboard works on Desktop without an OS keyboard: {:?}",
        f.drawn
    );
    f.l.screen_keyboard = true;
    f.l.settings.mouse_mode = MouseMode::Capture;
    f.settle();
    assert!(
        shows(&f, "Mouse speed") && !shows(&f, "Not used with Desktop pointer"),
        "{:?}",
        f.drawn
    );
    // Automatic sends relative movement while a game holds the pointer: Mouse speed counts.
    f.l.settings.mouse_mode = MouseMode::Automatic;
    f.settle();
    assert!(shows(&f, "Mouse speed"), "{:?}", f.drawn);
}

/// The rows that were two switches each are one choice, and a value saved by an earlier version
/// reads as the stream used it: "Back opens the stream menu" won over "Back button as Guide",
/// full screen only and mobile data counted only with their first switch on, and frame loss took
/// the place of the busy network wherever it ran.
#[test]
fn paired_switches_read_as_one_choice() {
    let display = crate::stream_types::Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    let value = |json: &str, key: &str| {
        let s: Settings = serde_json::from_str(json).unwrap();
        value_text(key, &s, &display, crate::glyphs::Style::Xbox)
    };
    assert_eq!(value("{}", "back_opens_menu"), "Back");
    assert_eq!(
        value(r#"{"back_as_guide":true}"#, "back_opens_menu"),
        "Guide"
    );
    assert_eq!(
        value(
            r#"{"back_opens_menu":true,"back_as_guide":true}"#,
            "back_as_guide"
        ),
        "Control Center"
    );
    assert_eq!(value("{}", "capture_system_keys"), "Always");
    assert_eq!(
        value(
            r#"{"system_keys_fullscreen_only":true}"#,
            "capture_system_keys"
        ),
        "In full screen"
    );
    assert_eq!(
        value(
            r#"{"capture_system_keys":false,"system_keys_fullscreen_only":true}"#,
            "capture_system_keys"
        ),
        "Off"
    );
    assert_eq!(value("{}", "client_roaming"), "Except mobile data");
    assert_eq!(
        value(r#"{"roaming_metered":true}"#, "roaming_metered"),
        "Any network"
    );
    assert_eq!(
        value(
            r#"{"client_roaming":false,"roaming_metered":true}"#,
            "client_roaming"
        ),
        "Off"
    );
    assert_eq!(value("{}", "lower_bitrate"), "PC default");
    assert_eq!(
        value(r#"{"lower_bitrate":"sooner"}"#, "lower_bitrate"),
        "Aggressive"
    );
    assert_eq!(
        value(r#"{"lower_bitrate":"keep"}"#, "lower_bitrate"),
        "Off (fixed bitrate)"
    );
    // A PC's own value carries the key.
    let mut own_rate = Overrides::default();
    own_rate.capture(
        &Settings {
            lower_bitrate: LowerBitrate::Keep,
            ..Settings::default()
        },
        &["lower_bitrate"],
    );
    assert_eq!(
        own_rate.apply(&Settings::default()).lower_bitrate,
        LowerBitrate::Keep,
        "Never for this PC over the main setting"
    );
    let json = serde_json::to_string(&own_rate).unwrap();
    assert_eq!(
        serde_json::from_str::<Overrides>(&json)
            .unwrap()
            .apply(&Settings::default())
            .lower_bitrate,
        LowerBitrate::Keep
    );

    // A PC's own value keeps both switches of its choice, so the layer reads whole.
    let mut own = Overrides::default();
    let chosen = Settings {
        back_opens_menu: false,
        back_as_guide: true,
        ..Settings::default()
    };
    own.capture(&chosen, &["back_opens_menu", "back_as_guide"]);
    let main = Settings {
        back_opens_menu: true,
        ..Settings::default()
    };
    let applied = own.apply(&main);
    assert!(
        !applied.back_opens_menu && applied.back_as_guide,
        "Guide for this PC over the main Stream menu"
    );
    // The old rows are gone from every section.
    for gone in [
        "back_as_guide",
        "system_keys_fullscreen_only",
        "roaming_metered",
        "adaptive_bitrate",
        "client_hint_bitrate",
        "keep_bitrate",
    ] {
        assert!(
            SECTION_KEYS
                .iter()
                .all(|rows| rows.iter().all(|keys| keys[0] != gone)),
            "{gone} names no row"
        );
    }
}

/// Runs `draw` in a bare frame `width` wide.
fn bare_frame<R>(width: f32, draw: impl FnOnce(&mut Ui) -> R) -> R {
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 800.0))),
        ..Default::default()
    };
    let (mut draw, mut out) = (Some(draw), None);
    let mut output = ctx.run_ui(input, |ui| {
        if let Some(draw) = draw.take() {
            out = Some(draw(ui));
        }
    });
    output.textures_delta.clear();
    out.expect("the frame ran")
}

/// Rows placed one after another are one group across the whole column; a gap starts another.
#[test]
fn rows_that_follow_each_other_are_one_group_across_the_column() {
    let (a, b, c, column_width) = bare_frame(1000.0, |ui| {
        let column_width = ui.available_width();
        let a = group_row(ui, |ui| {
            ui.label("a");
        });
        let b = group_row(ui, |ui| {
            ui.label("b");
        });
        ui.add_space(30.0);
        let c = group_row(ui, |ui| {
            ui.label("c");
        });
        (a, b, c, column_width)
    });
    assert!((a.bottom() - b.top()).abs() < 0.5, "{a:?} then {b:?}");
    assert!(
        (a.width() - column_width).abs() < 0.5,
        "{} of {column_width}",
        a.width()
    );
    assert!(c.top() - b.bottom() >= 30.0, "{b:?} then {c:?}");
}

/// A column as wide as a page may ever want still ends with the page: its controls stay on screen.
#[test]
fn a_column_ends_with_the_page_and_stops_at_its_widest_on_a_wide_window() {
    for (window, most) in [(800.0, 800.0), (3000.0, SETTINGS_W)] {
        let right = bare_frame(window, |ui| {
            let mut right = 0.0;
            column(ui, SETTINGS_W, |ui| {
                right = group_row(ui, |ui| {
                    ui.label("a");
                })
                .right()
            });
            right
        });
        assert!(
            right <= most + 8.0 && right > most - 60.0,
            "at {window}: {right}"
        );
    }
}

/// A group's heading is the section type as written, not a shouted label, and no group is a
/// catch-all "Fine-tuning".
#[test]
fn a_group_heading_is_written_as_it_reads() {
    // The Refresh rate group's rows show with Variable refresh rate off.
    let mut f = settings_with(Settings {
        vrr: false,
        ..Settings::default()
    });
    f.l.settings_view.section = "Display & image";
    open_folds(&mut f);
    assert!(
        shows(&f, "Refresh rate") && shows(&f, "PC display"),
        "{:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "REFRESH RATE") && !shows(&f, "Fine-tuning"),
        "{:?}",
        f.drawn
    );
}

/// The switch and the list choice take the sizes the design gives every control.
#[test]
fn a_switch_and_a_list_choice_have_the_designed_size() {
    let (switch, choice) = bare_frame(1000.0, |ui| {
        let switch = toggle(ui, &mut true).rect;
        let choice = Combo::from_id_salt("choice")
            .selected_text("Automatic")
            .show_ui(ui, |_| {})
            .response
            .rect;
        (switch, choice)
    });
    assert_eq!(
        switch.size(),
        vec2(design_tokens::SIZE_SWITCH_W, design_tokens::SIZE_SWITCH_H)
    );
    assert_eq!(choice.height(), COMBO_HEIGHT);
}

/// Opening a list with a controller (A, which egui gets as Enter) lands focus on its first option,
/// not on the button with an empty slot above the options, so no press down is needed first.
#[test]
fn a_controller_opening_a_list_focuses_its_first_option() {
    let ctx = egui::Context::default();
    let options = ["First", "Second", "Third"];
    let mut selected = 0usize;
    // Draws the list in a persistent context so its open state and focus carry between frames;
    // returns the list button's id and its first option's id (once the option is drawn).
    let mut frame = |events: Vec<egui::Event>| -> (egui::Id, Option<egui::Id>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 800.0))),
            events,
            focused: true,
            ..Default::default()
        };
        let (mut button, mut first) = (egui::Id::NULL, None);
        let mut output = ctx.run_ui(input, |ui| {
            let shown = Combo::from_id_salt("choice")
                .selected_text(options[selected])
                .show_ui(ui, |ui| {
                    for (i, option) in options.iter().enumerate() {
                        let response = ui.selectable_value(&mut selected, i, *option);
                        if i == 0 {
                            first = Some(response.id);
                        }
                    }
                });
            button = shown.response.id;
        });
        output.textures_delta.clear();
        (button, first)
    };
    let tap = |key: Key| {
        let event = |pressed| egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        vec![event(true), event(false)]
    };
    // The list's button is the only control, so Tab lands on it.
    frame(vec![]);
    let (button, _) = frame(tap(Key::Tab));
    frame(vec![]);
    assert_eq!(
        ctx.memory(|m| m.focused()),
        Some(button),
        "the list's button has focus"
    );
    // A (Enter) opens the list and its first option is drawn.
    let (_, first) = frame(tap(Key::Enter));
    assert!(egui::ComboBox::is_open(&ctx, button), "the list opened");
    assert!(first.is_some(), "the first option was drawn");
    // The next frame finds the focus on the first option, not left on the button.
    frame(vec![]);
    assert_eq!(
        ctx.memory(|m| m.focused()),
        first,
        "the first option has focus, not an empty slot above it"
    );
}

#[test]
fn home_wifi_ssid_controls_reflect_platform_support_and_keep_remove() {
    let mut f = settings_with(Settings::default());
    f.l.open(Screen::Profiles);
    f.l.profiles.automatic = true;
    f.l.network = crate::network_types::Network {
        wifi: true,
        ssid: Some("StudioNet".into()),
        ..Default::default()
    };
    let notice = "macOS restricts Wi-Fi network names (SSIDs) without Location Services permission, so Wi-Fi connections match Other Wi-Fi instead of Home Wi-Fi.";
    f.l.ssid_supported = true;
    f.settle();
    assert!(shows(&f, "Add current Wi-Fi"), "{:?}", f.drawn);
    assert!(!shows(&f, notice), "{:?}", f.drawn);
    click_text(&mut f, "Add current Wi-Fi");
    assert_eq!(f.l.profiles.home_wifi, vec!["StudioNet".to_owned()]);

    // When SSIDs are restricted (macOS), explain Other Wi-Fi routing, hide Add current Wi-Fi,
    // disable adding new names, and keep Remove working for existing saved entries.
    f.l.ssid_supported = false;
    f.l.home_wifi_name = "OtherSaved".into();
    f.settle();
    assert!(shows(&f, notice), "{:?}", f.drawn);
    assert!(!shows(&f, "Add current Wi-Fi"), "{:?}", f.drawn);
    click_text(&mut f, "Add");
    assert_eq!(f.l.profiles.home_wifi, vec!["StudioNet".to_owned()]);
    click_text(&mut f, "Remove");
    assert!(
        f.l.profiles.home_wifi.is_empty(),
        "{:?}",
        f.l.profiles.home_wifi
    );
}

#[test]
fn act_as_a_lan_wake_relay_shows_live_status_and_actions_in_streaming() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.section = "Streaming";
    open_folds(&mut f);
    f.settle();
    assert!(shows(&f, "Remote wake relay"), "{:?}", f.drawn);
    assert!(
        !shows(&f, "Re-enroll") && !shows(&f, "Leave"),
        "{:?}",
        f.drawn
    );

    f.l.settings.wake_relay = true;
    f.l.wake_relay = WakeRelayView {
        running: true,
        targets: 2,
        devices: 3,
        last_wake: Some("Gaming PC: magic packets sent".into()),
        symmetric_nat: true,
        has_saved: true,
        ..WakeRelayView::default()
    };
    f.settle();
    let note_shown = |needle: &str| f.drawn.iter().any(|t| t.contains(needle));
    assert!(
        note_shown("Relaying for 2 PCs (3 devices)."),
        "{:?}",
        f.drawn
    );
    assert!(
        note_shown("Last wake: Gaming PC: magic packets sent."),
        "{:?}",
        f.drawn
    );
    assert!(
        note_shown("Symmetric NAT: only devices behind a cone NAT can reach this relay."),
        "{:?}",
        f.drawn
    );
    assert!(
        click_text(&mut f, "Re-enroll")
            .iter()
            .any(|c| matches!(c, Command::WakeRelayReenroll))
    );
    assert!(
        click_text(&mut f, "Leave")
            .iter()
            .any(|c| matches!(c, Command::WakeRelayLeave))
    );
}

/// A preset, the colour dialog and a connection test are asked for on a row: closing them goes back
/// to it, not to the top of the page without its search.
#[test]
fn a_settings_dialog_gives_the_focus_back_to_its_row() {
    let mut f = settings_with_pcs(&[("Studio", true, Reach::Online)]);
    let host = f.hosts.list[0].id;
    in_section(&mut f, "Video");
    f.l.ask(Dialog::ConfirmPreset(Preset::BatterySaver));
    f.settle();
    f.press(Key::Escape);
    assert!(f.no_dialog());
    assert_eq!(f.l.focused_key.as_deref(), Some("preset-battery-saver"));

    f.l.settings_view.query = "connection test".into();
    f.settle();
    for running in [true, false] {
        f.l.ask(if running {
            Dialog::NetworkTest {
                stage: "Measuring".into(),
                calibrate: false,
            }
        } else {
            Dialog::ConnectionTest {
                host,
                result: crate::network_test::Connection {
                    latency_ms: Some(2.5),
                    jitter_ms: Some(1.0),
                    loss_percent: Some(0.0),
                    speed: None,
                },
            }
        });
        f.settle();
        f.press(Key::Escape);
        assert!(f.no_dialog());
        assert_eq!(f.l.settings_view.query, "connection test", "{running}");
        assert_eq!(
            f.l.focused_key.as_deref(),
            Some(settings::CONNECTION_TEST_LINK)
        );
    }
}

/// Walk by link id: adjacent children can have identical parent names, and a narrow
/// row can put its controls on the next line, out of alignment with its label.
#[test]
fn down_reaches_each_inactive_parent_link_in_order() {
    use crate::input_source::InputSource;
    let saved = Settings {
        controller_mouse: false,
        analog_scrolling: crate::config::AnalogScrolling::Off,
        mouse_fixed_step: true,
        mouse_emulation_sensitivity: 135,
        gamepad_radial_wheel_button: nightjar_policy::radial_wheel::HoldButton::Guide,
        radial_wheel_slots: "keyboard".into(),
        usb_auto_forwarding: false,
        vrr: true,
        frame_pacing: FramePacing::Smoothness,
        video_scaling: crate::config::VideoScaling::Fill,
        align_video_top: true,
        virtual_display_scale: 125,
        hdr_format: nightjar_policy::video_codec::hdr::HdrFormatChoice::Hdr10,
        mcp_require_session_approval: false,
        mcp_human_takeover_cooldown_ms: 8500,
        mcp_max_actions_per_sec: 7,
        ..Settings::default()
    };
    for (tv, host) in [(false, false), (false, true), (true, false), (true, true)] {
        for section in ["Controller", "Display & image", "Expert"] {
            let mut f = Frames::new(record("PC", true, false), Reach::Online);
            f.size = if tv {
                vec2(960., 540.)
            } else {
                vec2(1280., 900.)
            };
            f.l.settings = saved.clone();
            f.l.tearing_supported = true;
            (f.l.tv, f.l.apple_tv) = (tv, tv);
            f.l.input_source = match (tv, host) {
                (true, _) => InputSource::Remote,
                (false, true) => InputSource::Pad(crate::glyphs::Style::Xbox),
                (false, false) => InputSource::Keyboard,
            };
            if host {
                let pc = &f.hosts.list[0];
                f.l.open_host_settings(pc.id, pc);
            } else {
                f.l.go(Screen::Settings);
            }
            f.settle();
            open_folds(&mut f);
            f.l.show_settings_section(section);
            f.settle();
            let layer = Id::unique((
                "settings-layer",
                f.l.screen,
                f.l.editing_app.as_ref().map(|app| app.id),
            ));
            let expected: &[&str] = match section {
                "Controller" => &[
                    "analog_scrolling",
                    "mouse_fixed_step",
                    "mouse_emulation_sensitivity",
                    "gamepad_radial_wheel_button",
                    "radial_wheel_slots",
                    "usb_auto_forwarding",
                ],
                "Display & image" => &["frame_pacing", "align_video_top", "virtual_display_scale"],
                _ => &[
                    "hdr_format",
                    "mcp_require_session_approval",
                    "mcp_human_takeover_cooldown_ms",
                    "mcp_max_actions_per_sec",
                ],
            };
            let expected: Vec<_> = expected
                .iter()
                .copied()
                .filter(|key| match *key {
                    "radial_wheel_slots" => !host,
                    "usb_auto_forwarding" => !tv,
                    _ if key.starts_with("mcp_") => !host && !tv,
                    _ => true,
                })
                .collect();
            let mut reached = Vec::new();
            for _ in 0..f.l.settings_view.drawn.len() + 5 {
                let focused = f.ctx.memory(|m| m.focused()).expect("live focus");
                if let Some(&key) = expected
                    .iter()
                    .find(|&&key| layer.with(("parent", key)) == focused)
                {
                    reached.push(key);
                    if reached.len() == expected.len() {
                        break;
                    }
                }
                f.press(Key::ArrowDown);
                f.settle();
            }
            assert_eq!(reached, expected, "{section}, TV={tv}, PC={host}");
        }
    }
}

#[test]
fn first_phone_tap_on_parent_link_reveals_the_control_above_the_tab_bar() {
    for size in [vec2(375., 667.), vec2(390., 844.), vec2(430., 932.)] {
        for (child, parent) in [
            ("HDR format", "HDR"),
            ("Mouse-mode scroll stick", "Controller mouse mode"),
            ("Radial wheel button", "Hold Start radial wheel"),
            ("PC render resolution", "PC display mode"),
        ] {
            let mut f = Frames::new(record("PC", true, false), Reach::Online);
            f.size = size;
            f.l.ios = true;
            f.l.settings.controller_mouse = false;
            f.l.go(Screen::Settings);
            f.settle();
            f.l.settings_view.query = child.into();
            f.settle();
            click_text(&mut f, parent);
            // Give the scroll animation time to finish after measuring the new section.
            for _ in 0..4 {
                f.settle();
            }
            assert!(f.l.settings_view.query.is_empty(), "{size:?}: {child}");
            let focused = f.ctx.memory(|m| m.focused()).expect("parent takes focus");
            let control = f.ctx.read_response(focused).expect("parent laid out");
            assert!(
                f.placed.iter().any(|(t, label, clip)| {
                    t == parent && clip.contains(label.center()) && clip.contains_rect(control.rect)
                }),
                "{size:?}: {child} → {parent}, control {:?}",
                control.rect
            );
        }
    }
}

#[test]
fn enabling_a_switch_after_its_wider_parent_link_restores_its_normal_position() {
    let switch_left = |start_enabled| {
        let mut f = settings_with(Settings {
            controller_mouse: start_enabled,
            mouse_fixed_step: true,
            ..Settings::default()
        });
        f.ctx.enable_accesskit();
        f.size = vec2(430., 6000.);
        f.l.settings_view.page_open = true;
        in_section(&mut f, "Controller");
        f.l.settings.controller_mouse = true;
        f.settle();
        let (_, switch) = f
            .access
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == egui::Role::Switch
                    && node.label() == Some("Step-based controller mouse")
            })
            .expect("active switch");
        switch.bounds().unwrap().x0
    };
    assert_eq!(switch_left(false), switch_left(true));
}
