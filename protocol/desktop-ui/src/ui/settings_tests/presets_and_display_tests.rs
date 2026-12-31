//! Settings tests for presets, frame pacing, microphone options, V-Sync, and display arrangement choices.

use super::*;

/// Presets sit above the main settings' rows: the defaults read Native, a card compares before it
/// replaces the stream settings and sets them on Apply, and a changed value reads Custom. A PC's
/// settings and a search have none.
#[test]
fn presets_compare_first_set_their_values_and_read_custom_once_changed() {
    let mut f = settings_with(Settings::default());
    assert!(
        shows(&f, "Presets") && shows(&f, "Native (recommended)") && shows(&f, "Battery saver"),
        "{:?}",
        f.drawn
    );
    assert!(
        shows(&f, "Native"),
        "the defaults are Native: {:?}",
        f.drawn
    );
    click_text(&mut f, "Battery saver");
    assert!(
        f.no_dialog() && shows(&f, "Apply") && shows(&f, "Cancel"),
        "the comparison stands on the page: {:?}",
        f.drawn
    );
    assert_eq!(f.l.settings, Settings::default(), "nothing changed yet");
    click_text(&mut f, "Cancel");
    f.settle();
    assert!(
        !shows(&f, "Apply") && f.l.settings == Settings::default(),
        "Cancel changes nothing"
    );
    f.l.settings.codec = CodecPreference::Hevc;
    f.l.settings.hdr = true;
    f.settle();
    click_text(&mut f, "Battery saver");
    let commands = click_text(&mut f, "Apply");
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveSettings)),
        "saved at once"
    );
    let s = &f.l.settings;
    assert_eq!(
        (s.width, s.height, s.fps, s.bitrate_kbps, s.frame_pacing),
        (0, 0, 30, 0, crate::config::FramePacing::CapFps)
    );
    assert!(
        s.codec == CodecPreference::Hevc && s.hdr,
        "codec and HDR stay"
    );
    f.settle();
    assert!(
        shows(&f, "Battery saver") && !shows(&f, "Custom"),
        "{:?}",
        f.drawn
    );
    f.l.settings.bitrate_kbps = 20_000;
    f.settle();
    assert!(shows(&f, "Custom"), "{:?}", f.drawn);
    f.l.settings_view.query = "bitrate".into();
    f.settle();
    assert!(!shows(&f, "Presets"), "a search shows rows only");
    f.l.settings_view.query.clear();
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.settle();
    assert!(!shows(&f, "Presets"), "a PC's settings have none");
}

/// Desktop text compares first, reads as itself and keeps the picture choices that are the player's;
/// Native takes the settings back to the games' choice.
#[test]
fn desktop_text_and_native_are_chosen_from_the_cards() {
    let start = Settings {
        codec: CodecPreference::Av1,
        hdr: true,
        prefer_yuv444: true,
        ..Settings::default()
    };
    let mut f = settings_with(start.clone());
    let chosen = |f: &Frames| {
        presets::chosen(&preset_current(
            &f.l.settings,
            f.l.vrr_capable(),
            f.l.display.reported_refresh_hz(),
        ))
    };
    assert_eq!(chosen(&f), Some(Preset::Native));
    click_text(&mut f, "Desktop text");
    click_text(&mut f, "Cancel");
    assert_eq!(f.l.settings, start, "Cancel changes nothing");
    click_text(&mut f, "Desktop text");
    click_text(&mut f, "Apply");
    assert_eq!(chosen(&f), Some(Preset::DesktopText));
    assert_eq!(
        f.l.settings,
        Settings {
            fps: 60,
            vrr: false,
            frame_pacing: crate::config::FramePacing::Balanced,
            ..start.clone()
        }
    );
    f.l.settings.fps = 90;
    f.settle();
    assert!(shows(&f, "Custom"), "{:?}", f.drawn);
    click_text(&mut f, "Native (recommended)");
    click_text(&mut f, "Apply");
    assert_eq!(chosen(&f), Some(Preset::Native));
    assert_eq!((f.l.settings.fps, f.l.settings.vrr), (0, true));
}

/// The rate the display reported caps Desktop text's 60 fps, and only its; a 60 Hz guess does not.
/// With V-Sync off, Balanced isn't used, so the settings are the player's own.
#[test]
fn desktop_text_follows_a_slower_display_and_needs_vsync() {
    for (hz, reported, text_fps) in [(49.95, true, 50), (50.0, false, 60), (144.0, true, 60)] {
        let mut f = settings_with(Settings::default());
        (f.l.display.refresh_hz, f.l.display.refresh_reported) = (hz, reported);
        for (chip, preset, fps) in [
            ("Desktop text", Preset::DesktopText, text_fps),
            ("Wi-Fi / Away", Preset::WifiAway, 60),
            ("Native (recommended)", Preset::Native, 0),
            ("Desktop text", Preset::DesktopText, text_fps),
        ] {
            click_text(&mut f, chip);
            click_text(&mut f, "Apply");
            f.settle();
            assert_eq!(f.l.settings.fps, fps, "{chip} at {hz}");
            let value = preset_value(preset);
            assert!(
                shows(&f, &value) && !shows(&f, "Custom"),
                "{chip} at {hz}: {:?}",
                f.drawn
            );
        }
        f.l.settings.vsync = false;
        f.settle();
        assert!(shows(&f, "Custom"), "V-Sync off at {hz}: {:?}", f.drawn);
    }
}

/// The presets sit only on Quick settings and the sections whose rows they change, and their chips are one size
/// whichever is chosen.
#[test]
fn presets_show_only_on_the_sections_they_change_with_chips_of_one_size() {
    let changed: Vec<&str> = SETTINGS_SECTIONS
        .iter()
        .copied()
        .filter(|s| preset_section(s))
        .collect();
    assert_eq!(changed, ["Quick settings", "Video", "Display & image"]);
    let mut f = settings_with(Settings::default());
    let height = |f: &Frames, label: &str| {
        f.placed
            .iter()
            .find(|(t, ..)| t == label)
            .map(|p| p.1.height())
            .unwrap_or_else(|| panic!("{label}: {:?}", f.drawn))
    };
    assert_eq!(
        height(&f, "Native (recommended)"),
        height(&f, "Battery saver"),
        "the chosen chip's type is the other's"
    );
    for section in [
        "Controller",
        "Mouse & keyboard",
        "Audio",
        "Streaming",
        "App",
        "Expert",
    ] {
        f.l.settings_view.section = SETTINGS_SECTIONS
            .iter()
            .copied()
            .find(|s| *s == section)
            .unwrap();
        f.settle();
        assert!(
            !shows(&f, "Presets") && !shows(&f, "Battery saver"),
            "{section}: {:?}",
            f.drawn
        );
    }
    f.l.settings_view.section = SETTINGS_SECTIONS[1];
    f.settle();
    assert!(shows(&f, "Presets"), "{:?}", f.drawn);
}

/// The presets stand under their label: lines of three, or of two where a card would have no room for
/// its words, whose cards start under each other. No card leaves the window.
#[test]
fn the_presets_are_lines_of_three_and_of_two_on_a_phone() {
    const CHIPS: [&str; 6] = [
        "Native (recommended)",
        "Desktop text",
        "Enthusiast",
        "Smooth TV",
        "Wi-Fi / Away",
        "Battery saver",
    ];
    let chips_at = |width: f32| {
        let mut f = settings_with(Settings::default());
        f.size = vec2(width, 800.0);
        f.settle();
        f.settle();
        let at = |label: &str| {
            f.placed
                .iter()
                .find(|(t, ..)| t == label)
                .map(|p| p.1)
                .unwrap_or_else(|| panic!("{width}: {label}: {:?}", f.drawn))
        };
        let chips = CHIPS.map(at);
        assert!(
            chips
                .iter()
                .all(|chip| chip.left() >= 0.0 && chip.right() <= width),
            "{width}: a chip leaves the window: {chips:?}"
        );
        (chips, at("Presets"))
    };
    let one_line = |chips: &[Rect]| {
        chips.windows(2).all(|pair| {
            (pair[0].top() - pair[1].top()).abs() < 1.0 && pair[0].right() < pair[1].left()
        })
    };
    // The chips' words start under the label's last line when they are under it.
    let under = |chips: &[Rect; 6], label: Rect| chips[0].top() > label.bottom() + 12.0;
    for (width, per_line) in [(1280.0, 3), (960.0, 3), (520.0, 2), (412.0, 2)] {
        let (chips, label) = chips_at(width);
        let lines: Vec<&[Rect]> = chips.chunks(per_line).collect();
        assert!(
            under(&chips, label) && lines.iter().all(|line| one_line(line)),
            "{width}: {per_line} a line under the label: {chips:?} {label:?}"
        );
        for pair in lines.windows(2) {
            for (above, below) in pair[0].iter().zip(pair[1]) {
                assert!(
                    below.top() > above.bottom() && (above.left() - below.left()).abs() < 1.0,
                    "{width}: the chips of a column start under each other: {chips:?}"
                );
            }
        }
    }
}

/// Native puts back what the presets set, the desktop's defaults among them, and turns on every
/// latency switch the desktop has; Battery saver leaves those. VRR the screen can't use never
/// makes a preset Custom, as on Android.
#[test]
fn a_preset_sets_and_reads_the_desktops_settings() {
    let mut s = Settings {
        width: 1280,
        height: 720,
        fps: 144,
        bitrate_kbps: 50_000,
        vrr: false,
        upscaling: crate::config::Upscaling::Fsr1,
        frame_pacing: crate::config::FramePacing::Smoothness,
        codec: CodecPreference::Av1,
        prefer_yuv444: true,
        ..Settings::default()
    };
    assert_eq!(presets::chosen(&preset_current(&s, true, None)), None);
    apply_preset(&mut s, Preset::Native, None);
    assert_eq!(
        presets::chosen(&preset_current(&s, true, None)),
        Some(Preset::Native)
    );
    assert_eq!(
        s,
        Settings {
            codec: CodecPreference::Av1,
            prefer_yuv444: true,
            frame_pacing: crate::config::FramePacing::Latency,
            ..Settings::default()
        },
        "Native's Low latency, and the rest are the defaults"
    );
    assert_eq!(
        presets::chosen(&preset_current(&Settings::default(), true, None)),
        Some(Preset::Native),
        "the defaults are Native"
    );
    apply_preset(&mut s, Preset::BatterySaver, None);
    assert!(
        !s.vrr,
        "Battery saver turns VRR off so FPS-capped pacing takes effect"
    );
    assert_eq!(
        presets::chosen(&preset_current(&s, true, None)),
        Some(Preset::BatterySaver)
    );
    s.vrr = true;
    assert_eq!(
        presets::chosen(&preset_current(&s, true, None)),
        None,
        "VRR on for Battery saver where VRR is offered is Custom"
    );
    assert_eq!(
        presets::chosen(&preset_current(&s, false, None)),
        Some(Preset::BatterySaver),
        "VRR the screen lacks does not affect the preset"
    );
    assert_eq!(preset_value(Preset::Native), "Native");
    assert_eq!(preset_value(Preset::BatterySaver), "Battery saver");
}

/// Smooth TV and Wi-Fi / Away set their own values and read as themselves; each preset reads
/// as no other, and Native and Battery saver set exactly what they did before the others came.
#[test]
fn the_presets_set_their_own_values_and_read_as_themselves() {
    use crate::config::FramePacing;
    let start = Settings::default();
    for preset in Preset::ALL {
        let mut s = start.clone();
        apply_preset(&mut s, preset, None);
        assert_eq!(
            presets::chosen(&preset_current(&s, true, None)),
            Some(preset),
            "{preset:?}: {s:?}"
        );
        for other in Preset::ALL.into_iter().filter(|o| *o != preset) {
            assert!(
                !other.matches(&preset_current(&s, true, None)),
                "{other:?} reads {preset:?}'s values"
            );
        }
        assert!(
            s.bitrate_kbps == 0 && (s.width, s.height) == (0, 0),
            "{preset:?}"
        );
    }
    let set = |preset| {
        let mut s = start.clone();
        apply_preset(&mut s, preset, None);
        (
            s.native_scale,
            s.fps,
            s.frame_pacing,
            s.vrr,
            s.vsync,
            s.fractional_vsync,
        )
    };
    assert_eq!(
        set(Preset::Native),
        (100, 0, FramePacing::Latency, true, true, true)
    );
    assert_eq!(
        set(Preset::DesktopText),
        (100, 60, FramePacing::Balanced, false, true, true)
    );
    assert_eq!(
        set(Preset::Enthusiast),
        (100, 0, FramePacing::Latency, false, false, false)
    );
    assert_eq!(
        set(Preset::SmoothTv),
        (100, 0, FramePacing::Smoothness, false, true, true)
    );
    assert_eq!(
        set(Preset::WifiAway),
        (67, 60, FramePacing::Balanced, false, true, true)
    );
    assert_eq!(
        set(Preset::BatterySaver),
        (100, 30, FramePacing::CapFps, false, true, true)
    );
    // Wi-Fi / Away's 67 % is two thirds of the display (the Native picker's step).
    assert_eq!(
        nightjar_policy::resolution_scale::scaled(1920, 1080, 67),
        (1280, 720)
    );
    let mut s = start.clone();
    apply_preset(&mut s, Preset::WifiAway, None);
    s.native_scale = 75;
    assert_eq!(
        presets::chosen(&preset_current(&s, true, None)),
        None,
        "another step is Custom"
    );
    assert_eq!(preset_value(Preset::SmoothTv), "Smooth TV");
    assert_eq!(preset_value(Preset::WifiAway), "Wi-Fi / Away");
}

/// The row shows while VRR is off; V-Sync stays beside a pacing that waits for the refresh.
#[test]
fn frame_pacing_is_one_row_when_vrr_is_off() {
    for (vrr, pacing, frame_pacing_shown, vsync_shown) in [
        (false, crate::config::FramePacing::Latency, true, true),
        (false, crate::config::FramePacing::Balanced, true, true),
        (true, FramePacing::STANDARD, false, true),
        (true, FramePacing::Smoothness, true, true),
    ] {
        let mut f = settings_with(Settings {
            vrr,
            frame_pacing: pacing,
            ..Settings::default()
        });
        f.l.tearing_supported = true;
        f.l.settings_view.section = "Quick settings";
        f.settle();
        assert!(setting_keys(&f).contains(&"simple_smoothness"));
        assert!(!setting_keys(&f).contains(&"frame_pacing"));
        open_folds(&mut f);
        f.l.settings_view.section = "Display & image";
        f.settle();
        let what = format!("VRR {vrr} {pacing:?}: {:?}", f.drawn);
        assert_eq!(shows(&f, "Frame pacing"), frame_pacing_shown, "{what}");
        assert_eq!(shows(&f, "V-Sync"), vsync_shown, "{what}");
        assert_eq!(
            shows(&f, "Fractional V-Sync"),
            fractional_vsync_applies(&video_driver()),
            "{what}"
        );
        assert!(!shows(&f, "Keep only the newest frame"), "{what}");
        if frame_pacing_shown {
            assert!(setting_keys(&f).contains(&"frame_pacing"), "{what}");
        }
    }
    // In Windowed mode VRR falls back to V-Sync + frame pacing, so Frame pacing must stay visible.
    let mut windowed = settings_with(Settings {
        vrr: true,
        window_mode: WindowMode::Windowed,
        ..Settings::default()
    });
    windowed.l.tearing_supported = true;
    open_folds(&mut windowed);
    windowed.l.settings_view.section = "Display & image";
    windowed.settle();
    assert!(
        shows(&windowed, "Frame pacing"),
        "Windowed VRR fallback exposes Frame pacing: {:?}",
        windowed.drawn
    );
}

/// Noise suppression and Automatic gain follow the microphone, after Echo cancellation.
#[test]
fn the_microphones_noise_suppression_and_gain_follow_it() {
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    f.l.settings_view.section = "Audio";
    f.settle();
    assert!(
        !shows(&f, "Noise suppression") && !shows(&f, "Automatic gain"),
        "{:?}",
        f.drawn
    );
    f.l.settings.microphone = true;
    f.settle();
    let keys = setting_keys(&f);
    let at = keys.iter().position(|k| *k == "mic_echo_cancel").unwrap();
    assert_eq!(
        &keys[at + 1..at + 3],
        ["mic_noise_suppression", "mic_auto_gain"],
        "{keys:?}"
    );
    assert!(
        Settings::default().mic_noise_suppression && !Settings::default().mic_auto_gain,
        "Android's defaults"
    );
}

/// App: Theme first; Check for updates now where this copy checks; Use small box art is the
/// card size; About opens its page. Advanced: the decode time, the latency benchmark and the
/// latency CSV, on the main settings only.
#[test]
fn the_app_and_diagnostics_rows_from_android_do_what_they_say() {
    let mut f = settings_read_with(Settings::default());
    open_folds(&mut f);
    f.l.settings_view.section = "App";
    f.settle();
    assert_eq!(
        setting_keys(&f).first(),
        Some(&"theme"),
        "Theme comes first"
    );
    assert_eq!(row_words(&f, "Theme"), ["Dark"]);
    assert_eq!(
        shows(&f, "Check for updates now"),
        (crate::platform_hooks::hooks().self_update_checks)()
    );
    assert_eq!(
        shows(&f, "Beta releases"),
        shows(&f, "Check for updates automatically")
    );
    assert!(!f.l.settings.beta_releases, "off until chosen");
    if (crate::platform_hooks::hooks().self_update_checks)() {
        assert!(shows(&f, "Beta releases"));
        let commands = click_text(&mut f, "Check now");
        assert!(
            matches!(commands[..], [Command::CheckUpdatesNow]),
            "{} commands",
            commands.len()
        );
    }
    assert_eq!(f.l.settings.home_card_size, crate::config::CardSize::Medium);
    let small_box_art = |f: &Frames| {
        f.access
            .as_ref()
            .expect("AccessKit is on")
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some("Compact game grid") && n.toggled().is_some())
            .map(|(_, n)| (n.toggled(), n.bounds().expect("laid out")))
            .expect("the Use small box art switch")
    };
    let (toggled, bounds) = small_box_art(&f);
    assert_eq!(toggled, Some(egui::accesskit::Toggled::False));
    let at = Pos2::new(
        ((bounds.x0 + bounds.x1) / 2.0) as f32,
        ((bounds.y0 + bounds.y1) / 2.0) as f32,
    );
    f.click_at(at, egui::PointerButton::Primary);
    assert_eq!(
        f.l.settings.home_card_size,
        crate::config::CardSize::Small,
        "on is Home's Small cards"
    );
    f.click_at(at, egui::PointerButton::Primary);
    assert_eq!(
        f.l.settings.home_card_size,
        crate::config::CardSize::Medium,
        "off is Medium"
    );
    f.l.settings.home_card_size = crate::config::CardSize::Large;
    f.settle();
    assert_eq!(
        small_box_art(&f).0,
        Some(egui::accesskit::Toggled::False),
        "Large is not small"
    );
    f.l.settings.home_card_size = crate::config::CardSize::Medium;
    f.settle();
    let about = f
        .placed
        .iter()
        .find(|(t, ..)| t == "About")
        .expect("the About row")
        .1;
    let open = f
        .placed
        .iter()
        .find(|(t, r, _)| t == "Open" && (r.center().y - about.center().y).abs() < 24.0)
        .expect("its button")
        .1
        .center();
    f.click_at(open, egui::PointerButton::Primary);
    f.settle();
    assert_eq!(f.l.screen, Screen::About);
    assert!(
        shows(
            &f,
            &format!("Version {} · Based on Moonlight (GPL-3.0)", crate::VERSION)
        ) && shows(&f, "Source and licenses"),
        "{:?}",
        f.drawn
    );
    assert!(
        shows(&f, "Moonlight Android")
            && shows(
                &f,
                "Cameron Gutman, Diego Waxemberg, Aaron Neyer, Andrew Hennessy and contributors · GPL-3.0"
            ),
        "{:?}",
        f.drawn
    );
    let commands = click_text(&mut f, "Source and licenses");
    assert!(
        matches!(commands[..], [Command::OpenSource]),
        "{} commands",
        commands.len()
    );
    let commands = click_text(&mut f, "Support development");
    assert!(
        matches!(&commands[..], [Command::OpenWebUi(url)] if url == crate::ui::about::SUPPORT),
        "{} commands",
        commands.len()
    );
    f.l.back(&mut Vec::new(), false);
    f.settle();
    assert_eq!(f.l.screen, Screen::Settings);

    f.l.settings_view.section = "Debug";
    f.settle();
    let commands = click_text(&mut f, "Export");
    assert!(
        matches!(commands[..], [Command::ExportLatencyCsv]),
        "{} commands",
        commands.len()
    );
    let bench = f
        .placed
        .iter()
        .find(|(t, ..)| t == "Latency benchmark")
        .expect("the row")
        .1;
    let open = f
        .placed
        .iter()
        .find(|(t, r, _)| t == "Open" && (r.center().y - bench.center().y).abs() < 24.0)
        .expect("its button")
        .1
        .center();
    f.click_at(open, egui::PointerButton::Primary);
    f.settle();
    assert_eq!(f.l.screen, Screen::LatencyBenchmark);

    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    f.l.settings_view.section = "Debug";
    f.settle();
    assert!(
        !shows(&f, "Latency benchmark") && !shows(&f, "Export latency CSV"),
        "{:?}",
        f.drawn
    );
}

/// A game's own settings offer the PC's image enhancements as the PC's own settings do, and
/// only when its host reports them (NvidiaEnhancements).
#[test]
fn a_games_settings_offer_the_rtx_enhancements_its_host_reports() {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    let id = f.hosts.list[0].id;
    let at = SECTION_KEYS
        .iter()
        .position(|keys| keys.iter().any(|k| k[0] == "rtx_hdr"))
        .unwrap();
    let rows = |f: &mut Frames, page: Screen| {
        f.l.go(Screen::Apps(id));
        if page == Screen::HostSettings(id) {
            f.l.open_host_settings(id, &f.hosts.list[0])
        } else {
            f.l.open_app_settings(id, &f.hosts.list[0], game(7))
        }
        f.l.settings_view.section = SETTINGS_SECTIONS[at];
        open_folds(f);
        f.settle();
        let keys = setting_keys(f);
        (keys.contains(&"rtx_hdr"), keys.contains(&"rtx_video"))
    };
    let mut info = answer(true, 0);
    info.capabilities =
        nightjar_policy::http::HostCapabilities::from_evidence(nightjar_policy::http::Evidence {
            nvidia_enhancements: 0,
            ..Default::default()
        });
    f.hosts.list[0].info = Some(info.clone());
    assert_eq!(
        rows(&mut f, Screen::AppSettings(id)),
        (false, false),
        "a host without them offers neither"
    );
    info.capabilities =
        nightjar_policy::http::HostCapabilities::from_evidence(nightjar_policy::http::Evidence {
            nvidia_enhancements: rubylight_protocol::nvidia_enhance::ALL,
            ..Default::default()
        });
    f.hosts.list[0].info = Some(info);
    for page in [
        Screen::Settings,
        Screen::HostSettings(id),
        Screen::AppSettings(id),
    ] {
        if page == Screen::Settings {
            f.l.go(Screen::Settings);
            open_folds(&mut f);
            in_section(&mut f, SETTINGS_SECTIONS[at]);
            let keys = setting_keys(&f);
            assert_eq!(
                (keys.contains(&"rtx_hdr"), keys.contains(&"rtx_video")),
                (true, true),
                "Settings offers RTX HDR and RTX Video when a paired host supports them"
            );
        } else {
            assert_eq!(
                rows(&mut f, page),
                (true, true),
                "{page:?} offers RTX HDR and RTX Video"
            );
        }
    }
}

/// V-Sync always stands there. Its two switches say why they do nothing with VRR, which can fall back
/// to V-Sync once the stream runs, and leave with V-Sync off.
#[test]
fn the_even_cadence_says_why_where_it_holds_nothing() {
    let mut f = settings_with(Settings {
        vsync: true,
        vrr: false,
        ..Settings::default()
    });
    f.l.tearing_supported = true;
    open_folds(&mut f);
    in_section(&mut f, "Display & image");
    // A desktop that never reports when pictures are shown (every Mac) isn't offered that row.
    let fractional = fractional_vsync_applies(&video_driver());
    assert!(
        shows(&f, "V-Sync")
            && shows(&f, "Fractional V-Sync") == fractional
            && shows(&f, "Display phase lock"),
        "{:?}",
        f.drawn
    );
    let keys = setting_keys(&f);
    let vsync_pos = keys.iter().position(|k| *k == "vsync").expect("vsync row");
    let own: &[&str] = if fractional {
        &["fractional_vsync", "phase_lock"]
    } else {
        &["phase_lock"]
    };
    assert!(
        keys[vsync_pos + 1..].starts_with(own),
        "its switches stand right under V-Sync: {keys:?}"
    );
    f.l.settings.vrr = true;
    f.settle();
    // Frame pacing above them is gone.
    let keys = setting_keys(&f);
    let vsync_pos = keys.iter().position(|k| *k == "vsync").expect("vsync row");
    assert!(
        shows(&f, "V-Sync")
            && keys[vsync_pos + 1..].starts_with(own)
            && shows(&f, "Not used with Variable refresh rate"),
        "{:?}",
        f.drawn
    );
    f.l.settings.vrr = false;
    f.l.settings.vsync = false;
    f.settle();
    assert!(
        shows(&f, "V-Sync") && !shows(&f, "Fractional V-Sync") && !shows(&f, "Display phase lock"),
        "V-Sync off takes Fractional V-Sync and Display phase lock along: {:?}",
        f.drawn
    );
}

/// Display phase lock has the pictures arrive a few milliseconds before the refresh, where they wait
/// for it. So its text promises no delay it can't keep, in the same words as Android's.
#[test]
fn display_phase_lock_is_described_as_on_android() {
    let strings = include_str!("../../../../../app/src/main/res/values/strings.xml");
    let android = strings
        .split("<string name=\"summary_phase_lock\">")
        .nth(1)
        .and_then(|text| text.split("</string>").next())
        .expect("Android's text");
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "Display & image");
    point_at(&mut f, "Display phase lock");
    assert!(shows(&f, android), "{:?}", f.drawn);
}

/// V-Sync, Fractional V-Sync, and Display phase lock are independent user-overridable switches next to each other.
/// Picking a refresh-paced Frame pacing turns V-Sync on as a default, and flipping V-Sync off
/// afterwards overrides it cleanly without reverting or disabling any toggle.
#[test]
fn vsync_and_fractional_vsync_are_independent_overridable_switches() {
    let mut f = settings_read_with(Settings {
        vrr: false,
        vsync: false,
        fractional_vsync: false,
        phase_lock: false,
        frame_pacing: crate::config::FramePacing::Latency,
        ..Settings::default()
    });
    f.l.tearing_supported = true;
    open_folds(&mut f);
    in_section(&mut f, "Display & image");
    assert_eq!(
        value_text(
            "vsync",
            &f.l.settings,
            &f.l.display,
            crate::glyphs::Style::Xbox
        ),
        "Off"
    );
    assert_eq!(
        value_text(
            "fractional_vsync",
            &f.l.settings,
            &f.l.display,
            crate::glyphs::Style::Xbox
        ),
        "Off"
    );
    assert_eq!(
        value_text(
            "phase_lock",
            &f.l.settings,
            &f.l.display,
            crate::glyphs::Style::Xbox
        ),
        "Off"
    );

    // Picking Balanced turns V-Sync on automatically while keeping the user's Fractional V-Sync and Display phase lock.
    assert_eq!(
        marked_stop(&mut f, "Frame pacing").as_deref(),
        Some("Low latency")
    );
    click_stop(&mut f, "Frame pacing", "Balanced");
    f.settle();
    assert_eq!(
        f.l.settings.frame_pacing,
        crate::config::FramePacing::Balanced
    );
    assert!(
        f.l.settings.vsync,
        "selecting Balanced turns V-Sync on as default"
    );
    assert!(
        !f.l.settings.fractional_vsync,
        "Fractional V-Sync stays as user set it"
    );
    assert!(
        !f.l.settings.phase_lock,
        "Display phase lock stays as user set it"
    );

    // User can still toggle V-Sync off to override Balanced (and toggle Fractional V-Sync / Display phase lock independently).
    let click_switch = |f: &mut Frames, label: &str| {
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
    };
    click_switch(&mut f, "V-Sync");
    assert!(
        !f.l.settings.vsync,
        "user can override V-Sync off even with Balanced selected"
    );
    assert!(
        shows(&f, "Not used without V-Sync"),
        "the two switches the user changed stay and say why: {:?}",
        f.drawn
    );
    click_switch(&mut f, "Fractional V-Sync");
    assert!(
        f.l.settings.fractional_vsync,
        "user can toggle Fractional V-Sync independently"
    );
    click_switch(&mut f, "Display phase lock");
    assert!(
        f.l.settings.phase_lock,
        "user can toggle Display phase lock independently"
    );
}

/// The display's refresh has to be 2 to 4 times the frame rate, and Windows' Fullscreen without VRR
/// switches the display to the stream's rate where it has a mode at it.
#[test]
fn fractional_vsync_names_the_refresh_where_it_holds_nothing() {
    let at = |hz: f32| crate::stream_types::Display {
        width: 1920,
        height: 1080,
        refresh_hz: hz,
        refresh_reported: true,
    };
    let s = |fps: u32, window_mode: WindowMode| Settings {
        fps,
        window_mode,
        ..Settings::default()
    };
    let borderless = WindowMode::Borderless;
    assert_eq!(
        fractional_vsync_display_reason(&s(60, borderless), &at(120.0), &[], true, false),
        None,
        "twice"
    );
    assert_eq!(
        fractional_vsync_display_reason(&s(30, borderless), &at(119.88), &[], true, false),
        None,
        "four times, within the tolerance"
    );
    assert_eq!(
        fractional_vsync_display_reason(&s(60, borderless), &at(144.0), &[], true, false)
            .as_deref(),
        Some("Not used at this display’s 144 Hz: that isn’t 2 to 4 times the frame rate")
    );
    assert!(
        fractional_vsync_display_reason(&s(60, borderless), &at(60.0), &[], true, false).is_some(),
        "the stream's own rate"
    );
    assert!(
        fractional_vsync_display_reason(&s(0, borderless), &at(120.0), &[], true, false).is_some(),
        "Display: the display's rate"
    );
    assert!(
        fractional_vsync_display_reason(&s(24, borderless), &at(120.0), &[], true, false).is_some(),
        "five times is past the hold's 4"
    );
    let unreported = crate::stream_types::Display {
        refresh_reported: false,
        ..at(144.0)
    };
    assert_eq!(
        fractional_vsync_display_reason(&s(60, borderless), &unreported, &[], true, false),
        None,
        "no refresh known"
    );

    // Windows' Fullscreen takes the mode closest to the stream's size and rate (SDL's order).
    let full = WindowMode::Fullscreen;
    let modes = |w: i32, h: i32, rates: &[f32]| {
        rates
            .iter()
            .map(|&refresh_hz| FullscreenMode {
                w,
                h,
                refresh_hz,
                bytes_per_pixel: 4,
            })
            .collect::<Vec<_>>()
    };
    let fhd = |rates: &[f32]| modes(1920, 1080, rates);
    let reason = |fps, desktop: f32, list: &[FullscreenMode], windows, kms| {
        fractional_vsync_display_reason(&s(fps, full), &at(desktop), list, windows, kms)
    };
    assert_eq!(
        reason(60, 120.0, &fhd(&[120.0, 60.0]), true, false).as_deref(),
        Some(
            "Not used at the 60 Hz Fullscreen switches to: that isn’t 2 to 4 times the frame rate"
        )
    );
    assert_eq!(
        reason(30, 120.0, &fhd(&[120.0, 60.0]), true, false),
        None,
        "no 30 Hz mode: the closest, 60 Hz, holds 2"
    );
    assert_eq!(
        reason(30, 144.0, &fhd(&[144.0, 120.0, 60.0]), true, false),
        None,
        "60 Hz, the closest to 30, holds 2"
    );
    assert_eq!(
        reason(40, 120.0, &fhd(&[120.0, 60.0, 50.0]), true, false).as_deref(),
        Some(
            "Not used at the 50 Hz Fullscreen switches to: that isn’t 2 to 4 times the frame rate"
        ),
        "50 Hz, the closest to 40"
    );
    assert_eq!(
        reason(50, 144.0, &fhd(&[60.0, 40.0]), true, false).as_deref(),
        Some(
            "Not used at the 40 Hz Fullscreen switches to: that isn’t 2 to 4 times the frame rate"
        ),
        "a tie goes to the later, slower mode"
    );
    assert_eq!(
        reason(60, 120.0, &fhd(&[120.0]), true, false),
        None,
        "the closest is the desktop's own 120 Hz, which holds 2"
    );
    // The size comes first: the smallest that holds the stream, its rates alone.
    let sizes = [modes(2560, 1440, &[144.0, 60.0, 30.0]), fhd(&[60.0])].concat();
    assert_eq!(
        reason(30, 144.0, &sizes, true, false),
        None,
        "1080p's 60 Hz, not 1440p's 30 Hz"
    );
    // No mode holds the stream: SDL keeps the desktop's mode.
    let small = modes(1280, 720, &[60.0]);
    assert_eq!(
        reason(60, 144.0, &small, true, false).as_deref(),
        Some("Not used at this display’s 144 Hz: that isn’t 2 to 4 times the frame rate")
    );
    assert_eq!(reason(60, 120.0, &small, true, false), None);
    assert_eq!(
        reason(60, 120.0, &fhd(&[120.0, 60.0]), false, false),
        None,
        "Wayland's Fullscreen keeps the display's refresh"
    );
    // KMS's planes switch to a mode of the connector's, which the settings can't list.
    let borderless_kms = fractional_vsync_display_reason(
        &s(60, borderless),
        &at(144.0),
        &fhd(&[144.0, 120.0]),
        false,
        true,
    );
    assert_eq!(
        borderless_kms, None,
        "KMS: 144 Hz now, but the planes may switch to 120 Hz and hold"
    );
}

/// SDL's own choice (`SDL_GetClosestFullscreenDisplayMode`), mode for mode.
#[test]
fn the_closest_fullscreen_mode_is_sdls() {
    let m = |w, h, refresh_hz, bytes_per_pixel| FullscreenMode {
        w,
        h,
        refresh_hz,
        bytes_per_pixel,
    };
    let list = [
        m(3840, 2160, 60.0, 4),
        m(2560, 1440, 144.0, 4),
        m(2560, 1440, 60.0, 4),
        m(1920, 1080, 120.0, 4),
        m(1920, 1080, 60.0, 4),
        m(1920, 1080, 60.0, 2),
    ];
    assert_eq!(
        closest_fullscreen_mode(&list, 1920, 1080, 60.0, 144.0),
        Some(list[4]),
        "the deeper format of two at 60 Hz"
    );
    assert_eq!(
        closest_fullscreen_mode(&list, 1920, 1080, 90.0, 144.0),
        Some(list[4]),
        "equally close: the later"
    );
    assert_eq!(
        closest_fullscreen_mode(&list, 1920, 1080, 0.0, 144.0),
        Some(list[3]),
        "0 asks for the desktop's rate"
    );
    assert_eq!(
        closest_fullscreen_mode(&list, 2000, 1100, 60.0, 144.0),
        Some(list[2]),
        "the smallest size that holds it"
    );
    assert_eq!(
        closest_fullscreen_mode(&list, 1920, 1200, 60.0, 144.0),
        Some(list[2]),
        "taller than 1080: 1440p"
    );
    assert_eq!(
        closest_fullscreen_mode(&list, 5120, 2880, 60.0, 144.0),
        None,
        "none holds it"
    );
    // A wider ratio's mode that holds the stream gives way to one closer to the stream's.
    let ratios = [m(3440, 1440, 100.0, 4), m(2560, 1440, 144.0, 4)];
    assert_eq!(
        closest_fullscreen_mode(&ratios, 2560, 1440, 60.0, 144.0),
        Some(ratios[1])
    );
}

#[test]
fn fractional_vsync_is_offered_only_where_it_holds_pictures() {
    for driver in ["windows", "wayland", "kmsdrm", "x11", "cocoa"] {
        let expected = cfg!(windows) || (cfg!(target_os = "linux") && driver != "x11");
        assert_eq!(fractional_vsync_applies(driver), expected, "{driver}");
    }
    if cfg!(target_os = "linux") {
        assert!(
            !fractional_vsync_applies("x11"),
            "X11 tells no time a picture was shown"
        );
        assert!(fractional_vsync_applies("wayland"));
    }
}

#[test]
fn display_arrangement_shows_every_saved_pair_as_the_choice_that_streams_the_same() {
    use crate::config::HostDisplay;
    let sent = |(mode, virtual_display): (HostDisplay, bool)| {
        nightjar_policy::http::HostDisplay::from(mode).requests_virtual_display(virtual_display)
    };
    for mode in [
        HostDisplay::HostDefault,
        HostDisplay::Exclusive,
        HostDisplay::ExtendedPrimary,
        HostDisplay::Extended,
        HostDisplay::ExtendedIsolated,
        HostDisplay::ExtendedPrimaryIsolated,
        HostDisplay::Physical,
    ] {
        for virtual_display in [false, true] {
            let s = Settings {
                host_display: mode,
                virtual_display,
                ..Settings::default()
            };
            // With display modes the arrangement is sent, and the switch only counts with the PC's own setting.
            let shown = display_choice(&s, true);
            assert!(
                DISPLAY_CHOICES.contains(&shown),
                "{mode:?}/{virtual_display}"
            );
            assert_eq!(shown.0, mode, "{mode:?}/{virtual_display}");
            assert_eq!(
                sent(shown),
                sent((mode, virtual_display)),
                "{mode:?}/{virtual_display}"
            );
            // Without display modes only the switch is sent.
            assert_eq!(
                display_choice(&s, false),
                (HostDisplay::HostDefault, virtual_display)
            );
        }
    }
    // Each choice reads back as itself; only the PC's own setting and Virtual display set the switch.
    for before in [false, true] {
        for choice in DISPLAY_CHOICES {
            let mut s = Settings {
                virtual_display: before,
                ..Settings::default()
            };
            pick_display_choice(&mut s, choice);
            assert_eq!(display_choice(&s, true), choice);
            assert_eq!(
                s.virtual_display,
                if choice.0 == HostDisplay::HostDefault {
                    choice.1
                } else {
                    before
                }
            );
        }
    }
    assert_eq!(
        display_choice_name((HostDisplay::HostDefault, true)),
        "Virtual display"
    );
    assert_eq!(
        display_choice_name((HostDisplay::HostDefault, false)),
        "Use PC setting"
    );
}

#[test]
fn desktop_ux_controls_settings_rows_and_tv_hiding() {
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);

    f.l.settings_view.section = "App";
    f.settle();
    assert!(shows(&f, "Minimize to system tray"));
    assert!(setting_keys(&f).contains(&"minimize_to_tray"));

    f.l.settings_view.section = "Mouse & keyboard";
    f.settle();
    assert!(shows(&f, "Lock pointer to stream window"));
    assert!(setting_keys(&f).contains(&"pointer_region_lock"));

    f.l.settings_view.section = "Controller";
    f.settle();
    assert!(shows(&f, "Disable controller UI navigation"));
    assert!(setting_keys(&f).contains(&"disable_ui_gamepad"));

    f.l.settings_view.section = "Streaming";
    f.settle();
    assert!(shows(&f, "Floating Control Center button"));
    assert!(setting_keys(&f).contains(&"floating_stream_button"));

    // All four desktop-only controls stay hidden on webOS TV.
    f.l.tv = true;
    for (section, key) in [
        ("App", "minimize_to_tray"),
        ("Mouse & keyboard", "pointer_region_lock"),
        ("Controller", "disable_ui_gamepad"),
        ("Streaming", "floating_stream_button"),
    ] {
        f.l.settings_view.section = section;
        f.settle();
        assert!(
            !setting_keys(&f).contains(&key),
            "TV hides {key} in {section}"
        );
    }
}

#[test]
fn update_check_status_shows_live_feedback_in_settings_and_about() {
    use crate::ui::UpdateCheckStatus;
    if !(crate::platform_hooks::hooks().self_update_checks)() {
        return;
    }
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    f.l.settings_view.section = "App";

    f.l.update_status = UpdateCheckStatus::Checking;
    f.settle();
    assert!(shows(&f, "Checking for updates…"));
    assert!(shows(&f, "Checking…"));

    f.l.update_status = UpdateCheckStatus::UpToDate;
    f.settle();
    assert!(shows(&f, "You have the latest version"));
    assert!(shows(&f, "Check now"));

    f.l.update_status = UpdateCheckStatus::Available("7.5.0".into());
    f.settle();
    assert!(shows(&f, "Nightjar 7.5.0 is available."));

    f.l.update_status = UpdateCheckStatus::Failed;
    f.settle();
    assert!(shows(
        &f,
        "Couldn’t check for updates. Check your internet connection, or try again later."
    ));

    // About page also surfaces manual update check button + live status feedback.
    f.l.go(Screen::About);
    f.l.update_status = UpdateCheckStatus::Idle;
    f.settle();
    assert!(shows(&f, "Check for updates now"));
    let commands = click_text(&mut f, "Check for updates now");
    assert!(matches!(commands[..], [Command::CheckUpdatesNow]));

    f.l.update_status = UpdateCheckStatus::UpToDate;
    f.settle();
    assert!(shows(&f, "You have the latest version"));
}

#[test]
fn about_names_the_package_managers_command() {
    use crate::ui::about::installed_by_line;
    assert_eq!(
        installed_by_line("winget", "winget upgrade", true),
        "Installed with winget. You can also update it with: winget upgrade"
    );
    assert_eq!(
        installed_by_line("Flatpak", "flatpak update", false),
        "Installed with Flatpak. Update it with: flatpak update"
    );
}

/// Only an Apple TV whose TV has the modes offers them, on the pages the presets are on, and Undo takes
/// everything back that they set.
#[test]
fn the_120_fps_presets_show_where_the_tv_can_show_them() {
    const FULL_HD: &str = "1080p at 120 fps";
    const QUAD_HD: &str = "1440p at 120 fps";
    let start = Settings {
        native_scale: 50,
        hdr: true,
        bitrate_kbps: 5000,
        controllers: false,
        vsync: false,
        adaptive_quality: crate::config::QualityMode::Detail,
        ..Settings::default()
    };
    let mut f = settings_read_with(start.clone());
    for (tv, shows_them) in [
        (false, [false, false]),
        (true, [false, false]),
        (true, [true, false]),
        (true, [true, true]),
    ] {
        (f.l.tv, f.l.apple_tv, f.l.tv_presets) = (tv, tv, shows_them);
        for section in ["Video", "Display & image"] {
            in_section(&mut f, section);
            open_folds(&mut f);
            assert!(shows(&f, "Native (recommended)") && shows(&f, "Presets"));
            assert_eq!(
                [shows(&f, FULL_HD), shows(&f, QUAD_HD)],
                shows_them,
                "{section}"
            );
        }
        in_section(&mut f, "Audio");
        assert!(!shows(&f, FULL_HD) && !shows(&f, QUAD_HD));
    }

    in_section(&mut f, "Display & image");
    open_folds(&mut f);
    click_text(&mut f, QUAD_HD);
    f.settle();
    assert_eq!(f.l.settings, start, "it compares before it applies");
    click_text(&mut f, "Apply");
    f.settle();
    let s = &f.l.settings;
    assert_eq!(
        (s.width, s.height, s.native_scale, s.fps),
        (2560, 1440, 100, 120)
    );
    assert_eq!((s.codec, s.bitrate_kbps), (CodecPreference::Hevc, 0));
    assert!(!s.hdr && !s.sdr_10bit && !s.prefer_yuv444);
    // One picture waits and the PC keeps step with the TV only with V-Sync.
    assert!(s.vsync);
    assert_eq!(s.vrr, start.vrr, "no row for it on an Apple TV");
    assert_eq!(s.frame_pacing, FramePacing::Latency);
    // What a weak network needs, and everything else, stays the player's.
    assert_eq!(s.adaptive_quality, start.adaptive_quality);
    assert!(!s.controllers);
    assert!(
        shows(&f, "Applied") && !shows(&f, "Custom"),
        "{:?}",
        f.drawn
    );
    click_text(&mut f, "Undo");
    f.settle();
    assert_eq!(f.l.settings, start);

    // A game's own settings have no presets, as everywhere.
    let id = f.hosts.list[0].id;
    f.l.open_app_settings(id, &f.hosts.list[0], game(7));
    in_section(&mut f, "Video");
    open_folds(&mut f);
    assert!(!shows(&f, "Presets") && !shows(&f, FULL_HD));
}
