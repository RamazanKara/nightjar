//! Customized-only filter, assistant approval, scope screenshots, and row notice tests.

use super::*;

/// Whole-page settings captures, including the keyboard focus and the narrower handheld height.
#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn settings_scope_screenshots() {
    use crate::config::{Language, Theme};
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    // What a picture shows, beyond the main settings as a visit finds them.
    #[derive(Clone, Copy, PartialEq)]
    enum Shot {
        Main,
        /// The menu of who the settings are for.
        Menu,
        Pc,
        Section(&'static str),
        Search(&'static str),
    }
    use Shot::{Main, Menu, Pc, Search, Section};
    const DESK: Vec2 = vec2(1280., 800.);
    const LOW: Vec2 = vec2(1280., 720.);
    const FULL: Vec2 = vec2(1920., 1080.);
    const SMALL: Vec2 = vec2(412., 860.);
    const MEDIUM: Vec2 = vec2(760., 700.);
    let (en, de, ja) = (Language::English, Language::German, Language::Japanese);
    for (name, theme, language, size, shot) in [
        ("night", Theme::Dark, en, DESK, Main),
        ("day", Theme::Light, en, LOW, Main),
        ("oled", Theme::Oled, en, DESK, Main),
        ("hc", Theme::Dark, en, LOW, Main),
        ("de", Theme::Dark, de, LOW, Main),
        ("ja", Theme::Light, ja, DESK, Main),
        ("pc", Theme::Dark, en, DESK, Pc),
        ("menu", Theme::Dark, en, DESK, Menu),
        ("menu-day", Theme::Light, de, DESK, Menu),
        ("manual", Theme::Light, de, DESK, Main),
        ("fullhd", Theme::Dark, en, FULL, Main),
        ("4k", Theme::Dark, en, FULL, Main),
        ("video", Theme::Dark, en, DESK, Section("Video")),
        ("video-de", Theme::Light, de, LOW, Section("Video")),
        (
            "recommended",
            Theme::Dark,
            en,
            DESK,
            Section("Quick settings"),
        ),
        ("controller", Theme::Dark, en, DESK, Section("Controller")),
        (
            "controller-hc",
            Theme::Dark,
            en,
            DESK,
            Section("Controller"),
        ),
        ("advanced", Theme::Dark, en, DESK, Section("Expert")),
        ("search", Theme::Dark, en, DESK, Search("hdr")),
        ("small-list", Theme::Dark, en, SMALL, Main),
        ("small-list-de", Theme::Light, de, SMALL, Main),
        (
            "small-page",
            Theme::Dark,
            en,
            SMALL,
            Section("Quick settings"),
        ),
        (
            "small-page-de",
            Theme::Dark,
            de,
            SMALL,
            Section("Quick settings"),
        ),
        ("small-page-hc", Theme::Dark, en, SMALL, Section("Audio")),
        ("small-video", Theme::Dark, en, SMALL, Section("Video")),
        ("small-search", Theme::Dark, en, SMALL, Search("hdr")),
        ("small-pc", Theme::Dark, en, SMALL, Pc),
        ("medium-list", Theme::Dark, en, MEDIUM, Main),
        (
            "medium-page-de",
            Theme::Dark,
            de,
            MEDIUM,
            Section("Quick settings"),
        ),
    ] {
        if std::env::var("NIGHTJAR_SHOTS_ONLY")
            .is_ok_and(|only| !only.split(',').any(|s| s == name))
        {
            continue;
        }
        let mut f = Frames::with(
            record("Living Room PC", true, false),
            Reach::Online,
            Some(answer(true, 7)),
            vec![game(7)],
        );
        f.size = size;
        if name == "4k" {
            f.native_ppp = 2.;
        }
        f.l.settings.ui_zoom = 100;
        f.l.settings.theme = theme;
        f.l.settings.language = language;
        f.l.settings.high_contrast = name.contains("hc");
        f.l.go(Screen::Settings);
        if shot == Pc {
            f.hosts.list[0].record.settings = Some(serde_json::from_str(r#"{"fps":120}"#).unwrap());
            f.l.open_host_settings(f.hosts.list[0].id, &f.hosts.list[0]);
        }
        if language == Language::Japanese {
            let Some(path) = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT") else {
                continue;
            };
            let font = egui::FontData::from_owned(std::fs::read(path).unwrap());
            f.ctx
                .data_mut(|d| d.insert_temp(crate::theme::fonts_key(), crate::strings::Lang::Ja));
            f.ctx
                .set_fonts(crate::theme::definitions(crate::theme::SystemFonts {
                    regular: Some(font.clone()),
                    semibold: Some(font),
                    ..Default::default()
                }));
        }
        f.settle();
        match shot {
            Main | Pc => {}
            Menu => {
                click_text(&mut f, tr("All PCs and games"));
            }
            Section(section) => {
                f.l.open_settings_section(section);
            }
            Search(query) => f.l.settings_view.query = query.into(),
        }
        if name == "manual" {
            f.l.settings.bitrate_kbps = 40_000;
        }
        if name == "hc" {
            f.press(Key::ArrowDown);
        }
        for _ in 0..6 {
            f.settle();
        }
        f.shoot(&dir, name);
    }
}

#[test]
fn mcp_computer_use_always_requires_a_separate_approval() {
    let mut f = settings_with(Settings::default());
    in_section(&mut f, "AI assistant");
    assert!(shows(&f, "Allow requests"), "{:?}", f.drawn);
    assert!(!shows(&f, "Try asking"));
    f.l.settings.mcp_allow_requests = true;
    f.l.mcp_bridge_status = McpBridgeStatus::Ready;
    f.settle();
    for retired in [
        "Enable MCP computer use",
        "Require session approval",
        "Human takeover cooldown",
        "Max agent actions per second",
        "Use spectator virtual display",
        "Copy MCP config",
    ] {
        assert!(!shows(&f, retired), "{retired}: {:?}", f.drawn);
    }
    assert!(shows(&f, "Connect an assistant"));
    assert!(shows(&f, "Try asking"));
    assert!(f.l.settings.mcp_guard_config().require_session_approval);
}

/// An assistant's access is the player's to give: the card appears with the switch, shows who asks
/// in the assistant's own words, and every click carries the ID it was drawn for.
#[test]
fn an_assistant_gets_access_and_changes_a_setting_only_by_a_click() {
    use rubylight_native_api::mcp_ipc::assist::proposals::{Change, Proposal, State};
    use rubylight_native_api::mcp_ipc::assist::{
        AssistActivity, AssistGrant, AssistPending, AssistRight, AssistRights, AssistSnapshot,
    };

    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "AI assistant");
    assert!(shows(&f, "Allow requests"));
    assert!(!shows(&f, "No assistant has access now."));

    f.l.settings.mcp_allow_requests = true;
    let mut access = AssistSnapshot {
        connected: false,
        enabled: true,
        pending: None,
        grant: None,
        activity: Vec::new(),
    };
    f.l.assist.access = Some(access.clone());
    f.settle();
    assert!(shows(&f, "No assistant has access now."), "{:?}", f.drawn);

    access.pending = Some(AssistPending {
        id: "ask-7".into(),
        client: "Helper".into(),
        reason: "It stutters".into(),
        remaining_seconds: 200,
    });
    let before = f.l.assist.clone();
    f.l.assist.access = Some(access);
    assert!(f.l.assist.new_since(&before).is_some());
    assert_eq!(f.l.assist.new_since(&f.l.assist.clone()), None);
    f.settle();
    assert!(
        f.drawn
            .iter()
            .any(|text| text.contains("It usually sends what it reads to its provider."))
    );
    let commands = click_text(&mut f, "Allow for one hour");
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Assist(AssistClick::Allow(id)) if id == "ask-7"))
    );

    let call = |call, ok, times| AssistActivity {
        seconds_ago: 3,
        call,
        ok,
        times,
    };
    f.l.assist.access = Some(AssistSnapshot {
        connected: true,
        enabled: true,
        pending: None,
        grant: Some(AssistGrant {
            id: "ask-7".into(),
            rights: AssistRights {
                log: true,
                suggest: false,
            },
            client: "Helper".into(),
            reason: "It stutters".into(),
            remaining_seconds: 3000,
        }),
        activity: vec![
            call("live", true, 20),
            call("settings", false, 1),
            call("logs", true, 1),
            call("doctor", true, 1),
            call("request", true, 1),
        ],
    });
    f.settle();
    assert!(shows(&f, "“Helper” has access for 50 more min."));
    assert!(
        shows(&f, "Read so far: stream measurements (21×), the log"),
        "{:?}",
        f.drawn
    );

    for (button, right, on) in [
        ("Stop it reading the log", AssistRight::Log, false),
        ("Let it suggest settings", AssistRight::Suggest, true),
    ] {
        let click = AssistClick::Right("ask-7".into(), right, on);
        assert!(
            click_text(&mut f, button)
                .iter()
                .any(|c| matches!(c, Command::Assist(sent) if *sent == click)),
            "{button}"
        );
    }

    f.l.assist.proposals = vec![Proposal {
        id: "change-3".into(),
        state: State::Waiting,
        device: None,
        changes: vec![Change {
            setting: "fps",
            label: "Frame rate".into(),
            from: Some("0".into()),
            to: Some("60".into()),
            from_words: "Automatic".into(),
            to_words: "60".into(),
        }],
        reason: "Less to decode".into(),
        asked_ms: 0,
    }];
    f.settle();
    assert!(shows(&f, "Suggested: Frame rate: Automatic → 60"));
    let commands = click_text(&mut f, "Decline");
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::Assist(AssistClick::Decline(id)) if id == "change-3"))
    );
    assert_eq!(f.l.settings.fps, 0, "drawing or declining changes nothing");
}

/// The renderer changes with the launcher open (`apply_renderer_choice`), the display output only at
/// the start: each row says which.
#[cfg(target_os = "linux")]
#[test]
fn the_renderer_and_display_rows_say_when_they_apply() {
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "Expert");
    for (row, from, when) in [
        (
            "Renderer",
            "OpenGL cannot play",
            "Applies once nothing is streaming.",
        ),
        (
            "Display output",
            "Choose desktop window",
            "Applies on next launch.",
        ),
    ] {
        point_at(&mut f, row);
        assert!(
            f.drawn
                .iter()
                .any(|text| text.starts_with(from) && text.ends_with(when)),
            "{row}: {:?}",
            f.drawn
        );
    }
}

#[test]
fn work_shortcut_routing_row_appears_under_mouse_and_keyboard() {
    let mut f = settings_with(Settings::default());
    open_folds(&mut f);
    in_section(&mut f, "Mouse & keyboard");
    assert!(shows(&f, "Second desktop shortcut routing"), "{:?}", f.drawn);
    assert!(
        setting_keys(&f).contains(&"work_shortcut_mode"),
        "{:?}",
        setting_keys(&f)
    );
}

/// "Customized only" on the page as it is: clicks its line under the search field.
#[test]
fn customized_only_keeps_one_control_center_button_after_reset() {
    use nightjar_policy::stream_menu::{Hotkey, NO_TILE};
    let mut f = fresh_settings(1280.0);
    f.l.settings = Settings::default();
    f.l.settings
        .stream_menu_buttons
        .insert(Hotkey::X, NO_TILE.into());
    f.settle();
    click_customized(&mut f);
    f.settle();
    assert_eq!(setting_keys(&f), ["stream_menu_buttons"]);
    assert!(shows(&f, "X in the Control Center"));
    click_text(&mut f, "Reset");
    assert!(f.l.settings.stream_menu_buttons.is_empty());
    assert_eq!(setting_keys(&f), ["stream_menu_buttons"]);
    assert!(shows(&f, "X in the Control Center"));
}

#[test]
fn customized_only_includes_configured_artwork_sources() {
    let mut f = fresh_settings(1280.0);
    f.l.settings = Settings::default();
    f.l.game_info_keys.steamgriddb = "sample-artwork-key".into();
    f.l.game_info_keys.igdb_client_id = "id".into();
    f.settle();
    click_customized(&mut f);
    assert!(shows(&f, "SteamGridDB API key"));
    assert!(!shows(&f, "sample-artwork-key"));
    assert!(shows(&f, "IGDB client ID"));
    assert!(!shows(&f, "IGDB client secret"));
}

/// The switch lists what was changed from its default, from every section and out of every fold,
/// and nothing else. A row set back to its default stays until the switch is turned on again.
#[test]
fn customized_only_lists_the_changed_settings_of_every_section() {
    for width in [1280.0, 800.0] {
        let mut f = fresh_settings(width);
        // Frame Warp sits behind its section's fold.
        f.l.settings = Settings {
            fps: 120,
            frame_warp: true,
            microphone: true,
            ..Settings::default()
        };
        f.settle();
        click_customized(&mut f);
        assert_eq!(
            setting_keys(&f),
            ["fps", "frame_warp", "microphone"],
            "at {width}"
        );
        assert!(
            shows(&f, "Customized settings") && shows(&f, "Video") && shows(&f, "Audio"),
            "at {width}: {:?}",
            f.drawn
        );
        assert_eq!(fold_words(&f), None, "at {width}: the list has no fold");
        let found = f.l.settings_view.found;
        assert_eq!(found.iter().sum::<usize>(), 3, "at {width}: {found:?}");

        // Reset leaves the row where it is: only turning the switch on again takes it out.
        click_text(&mut f, "Reset");
        assert_eq!(f.l.settings.fps, 0, "at {width}");
        assert_eq!(setting_keys(&f), ["fps", "frame_warp", "microphone"]);
        click_customized(&mut f);
        assert!(!f.l.settings_view.customized_only && !shows(&f, "Customized settings"));
        click_customized(&mut f);
        assert_eq!(setting_keys(&f), ["frame_warp", "microphone"], "at {width}");

        // Escape turns it off and stays in Settings.
        f.press(Key::Escape);
        assert!(!f.l.settings_view.customized_only, "at {width}");
        assert_eq!(f.l.screen, Screen::Settings, "at {width}");
    }
}

/// With everything at its default the page says so, on the Controller section too, whose studio
/// belongs to its own page.
#[test]
fn customized_only_says_when_nothing_is_changed() {
    let mut f = settings_with(Settings::default());
    f.l.settings_view.section = "Controller";
    f.settle();
    click_customized(&mut f);
    assert!(setting_keys(&f).is_empty(), "{:?}", setting_keys(&f));
    assert!(
        shows(&f, "All settings are at their defaults")
            && shows(&f, "Settings you change from their defaults appear here."),
        "{:?}",
        f.drawn
    );
    // A section's entry ends the list, as it ends a search.
    click_text(&mut f, "Audio");
    assert!(!f.l.settings_view.customized_only && f.l.settings_view.section == "Audio");
    assert!(shows(&f, "Audio channels"), "{:?}", f.drawn);
}

/// A search looks only among the changed settings while the switch is on.
#[test]
fn customized_only_narrows_a_search() {
    let mut f = settings_with(Settings {
        microphone: true,
        fps: 120,
        ..Settings::default()
    });
    click_customized(&mut f);
    f.l.settings_view.query = "microphone".into();
    f.settle();
    assert_eq!(setting_keys(&f), ["microphone"]);
    f.l.settings_view.query = "resolution".into();
    f.settle();
    assert!(shows(&f, "No settings match “resolution”"), "{:?}", f.drawn);
    // Escape clears the search first, then the switch.
    f.press(Key::Escape);
    assert!(f.l.settings_view.query.is_empty() && f.l.settings_view.customized_only);
    assert_eq!(setting_keys(&f), ["fps", "microphone"]);
    f.press(Key::Escape);
    assert!(!f.l.settings_view.customized_only);
}

/// The Recommended choices write other sections' settings, so what they changed is listed there
/// once; the choice itself is not listed beside it.
#[test]
fn customized_only_lists_what_recommended_changed_once() {
    let mut f = settings_with(Settings {
        hdr: true,
        ..Settings::default()
    });
    f.l.settings_view.section = "Quick settings";
    f.settle();
    click_customized(&mut f);
    assert_eq!(setting_keys(&f), ["hdr"], "{:?}", f.drawn);
}

/// A PC's page lists what the PC sets, not what the main settings changed.
#[test]
fn customized_only_on_a_pc_lists_what_it_sets() {
    let mut f = settings_with(Settings {
        microphone: true,
        ..Settings::default()
    });
    let pc = f.hosts.list[0].id;
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    f.settle();
    click_customized(&mut f);
    assert!(setting_keys(&f).is_empty(), "{:?}", setting_keys(&f));
    assert!(
        shows(&f, "Settings you change here appear in this list."),
        "{:?}",
        f.drawn
    );
    // Another page starts without the switch.
    f.hosts.list[0].record.settings = Some(serde_json::from_str(r#"{"fps":120}"#).unwrap());
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    f.settle();
    assert!(!f.l.settings_view.customized_only);
    click_customized(&mut f);
    assert_eq!(setting_keys(&f), ["fps"]);
}
