//! Unit tests for presets, stream-menu bindings, and banner alignment.

use super::*;

#[test]
fn reset_all_keeps_the_language_and_the_settings_without_a_row() {
    let changed = Settings {
        fps: 120,
        hdr: true,
        overlay: true,
        overlay_mode: crate::config::OverlayMode::Debug,
        language: Language::German,
        packet_size: 1392,
        ui_zoom: 150,
        multi_controller: false,
        deadzone: 12,
        console_home: false,
        ..Settings::default()
    };
    let reset = reset_to_defaults(&changed, false);
    assert!(reset.phase_lock);
    assert!(!reset_to_defaults(&changed, true).phase_lock);
    assert_eq!(
        reset,
        Settings {
            language: Language::German,
            packet_size: 1392,
            ..Settings::default()
        }
    );
}

/// A built-in preset changes only the stream fields it is defined for, never the player's own
/// commands on this computer.
#[test]
fn presets_never_set_or_clear_client_commands() {
    let mut settings = Settings {
        client_command_start: "run-here".into(),
        client_command_end: "undo-here".into(),
        client_command_wait: true,
        ..Settings::default()
    };
    for preset in Preset::ALL {
        apply_preset(&mut settings, preset, None);
        assert_eq!(
            (
                settings.client_command_start.as_str(),
                settings.client_command_end.as_str(),
                settings.client_command_wait
            ),
            ("run-here", "undo-here", true)
        );
    }
}

/// Two windows' changes to one row never mix in the saved file.
#[test]
fn the_keys_of_one_row_are_saved_together() {
    for keys in SECTION_KEYS.iter().flat_map(|keys| keys.iter()) {
        assert!(
            keys.len() == 1 || crate::config::SETTINGS_TOGETHER.contains(keys),
            "{keys:?}"
        );
    }
}

#[test]
fn every_listed_row_names_a_setting_and_says_its_value() {
    let defaults = serde_json::to_value(Settings::default()).unwrap();
    let display = Display {
        width: 1920,
        height: 1080,
        refresh_hz: 60.0,
        refresh_reported: true,
    };
    for keys in SECTION_KEYS.iter().flat_map(|keys| keys.iter()) {
        for key in *keys {
            assert!(defaults.get(*key).is_some(), "{key} is a setting");
        }
        assert!(
            !value_text(
                keys[0],
                &Settings::default(),
                &display,
                crate::glyphs::Style::Xbox
            )
            .is_empty(),
            "{} says its value",
            keys[0]
        );
    }
    assert_eq!(
        value_text(
            "fps",
            &Settings::default(),
            &display,
            crate::glyphs::Style::Xbox
        ),
        "Display (60 Hz)"
    );
    assert_eq!(
        value_text(
            "overlay",
            &Settings {
                overlay_mode: crate::config::OverlayMode::Debug,
                ..Settings::default()
            },
            &display,
            crate::glyphs::Style::Xbox
        ),
        "Off"
    );
    // The merged choices say the one value both keys make.
    let value = |s: Settings, key: &str| value_text(key, &s, &display, crate::glyphs::Style::Xbox);
    assert_eq!(
        value(Settings::default(), "controllers"),
        "Separate players"
    );
    assert_eq!(
        value(
            Settings {
                multi_controller: false,
                ..Settings::default()
            },
            "controllers"
        ),
        "Single player"
    );
    assert_eq!(
        value(
            Settings {
                controllers: false,
                ..Settings::default()
            },
            "controllers"
        ),
        "Off"
    );
    assert_eq!(
        value(Settings::default(), "emulated_controller"),
        "Automatic"
    );
    assert_eq!(
        value(
            Settings {
                emulated_controller: "steam".into(),
                ..Settings::default()
            },
            "emulated_controller"
        ),
        "Steam Controller"
    );
    assert_eq!(
        value(
            Settings {
                emulated_controller: "vhf_steam".into(),
                ..Settings::default()
            },
            "emulated_controller"
        ),
        "Steam Controller"
    );
    assert_eq!(
        value(
            Settings {
                emulated_controller: "usbip_ds5".into(),
                ..Settings::default()
            },
            "emulated_controller"
        ),
        "DualSense (USB/IP)"
    );
    assert_eq!(value(Settings::default(), "open_on_start"), "Home");
    assert_eq!(
        value(
            Settings {
                console_home: false,
                ..Settings::default()
            },
            "open_on_start"
        ),
        "Show my PCs"
    );
    assert_eq!(value(Settings::default(), "prefer_yuv444"), "Off");
    assert_eq!(
        value(
            Settings {
                prefer_yuv444: true,
                ..Settings::default()
            },
            "prefer_yuv444"
        ),
        "On"
    );
    assert_eq!(value(Settings::default(), "native_decoding"), "Automatic");
    assert_eq!(
        value(
            Settings {
                native_decoding: crate::config::NativeDecoding::Off,
                ..Settings::default()
            },
            "native_decoding"
        ),
        "Off"
    );
    assert_eq!(
        value(Settings::default(), "network_grace_ms"),
        "Off",
        "the desktop's 3 s default is within the connection's own timeout"
    );
    assert_eq!(
        value(
            Settings {
                network_grace_ms: 30_000,
                ..Settings::default()
            },
            "network_grace_ms"
        ),
        "30 s"
    );
    assert_eq!(value(Settings::default(), "align_video_top"), "Center");
    for key in ["vrr", "vrr_tear_free"] {
        assert_eq!(value(Settings::default(), key), "On");
        assert_eq!(
            value(
                Settings {
                    vrr_tear_free: false,
                    ..Settings::default()
                },
                key
            ),
            if vrr_tear_free_applies() {
                "Fastest"
            } else {
                "On"
            }
        );
        assert_eq!(
            value(
                Settings {
                    vrr: false,
                    ..Settings::default()
                },
                key
            ),
            "Off"
        );
    }
    assert_eq!(value(Settings::default(), "mouse_mode"), "Automatic");
    assert_eq!(value(Settings::default(), "right_drag_camera"), "Off");
    assert!(ios::hides("right_drag_camera") && tv::hides("right_drag_camera"));
    assert_eq!(
        value_text_for(
            "mouse_mode",
            &Settings::default(),
            &display,
            crate::glyphs::Style::Xbox,
            true
        ),
        "Captured",
        "TV display mapping turns Automatic into Captured in value summaries"
    );
    assert_eq!(
        tv::effective_tv_mouse_mode(true, MouseMode::Automatic),
        MouseMode::Capture
    );
    assert_eq!(
        tv::effective_tv_mouse_mode(true, MouseMode::Absolute),
        MouseMode::Absolute
    );
    assert_eq!(
        tv::effective_tv_mouse_mode(false, MouseMode::Automatic),
        MouseMode::Automatic
    );
}

/// The Variable refresh rate choice maps every `(vrr, vrr_tear_free)` combination on platforms
/// where `vrr_tear_free` applies (Windows, Linux) and where it does not (macOS, iOS).
#[test]
fn variable_refresh_rate_choice_maps_vrr_and_tear_free() {
    use VrrChoice::{Fastest, Off, On};
    let table = [
        ((false, false), Off, Off),
        ((false, true), Off, Off),
        ((true, false), Fastest, On),
        ((true, true), On, On),
    ];
    for ((vrr, vrr_tear_free), applies, ignored) in table {
        let s = Settings {
            vrr,
            vrr_tear_free,
            ..Settings::default()
        };
        assert_eq!(
            vrr_choice_where(&s, true),
            applies,
            "({vrr}, {vrr_tear_free}) applies"
        );
        assert_eq!(
            vrr_choice_where(&s, false),
            ignored,
            "({vrr}, {vrr_tear_free}) ignored"
        );
    }
    let mut s = Settings::default();
    set_vrr_choice(&mut s, Fastest);
    assert_eq!((s.vrr, s.vrr_tear_free), (true, false));
    set_vrr_choice(&mut s, Off);
    assert_eq!((s.vrr, s.vrr_tear_free), (false, false));
    set_vrr_choice(&mut s, On);
    assert_eq!((s.vrr, s.vrr_tear_free), (true, true));
    // Fastest makes Preset::Native and Recommended Stream smoothness read Custom where tear-free
    // VRR applies, and reapplying Native or Simple restores tear-free On.
    set_vrr_choice(&mut s, Fastest);
    let display = Display {
        width: 2560,
        height: 1440,
        refresh_hz: 120.0,
        refresh_reported: true,
    };
    let caps = simple_caps(&display, false, true);
    if vrr_tear_free_applies() {
        assert_eq!(
            presets::chosen(&preset_current(&s, true, None)),
            None,
            "Fastest is Custom for presets"
        );
        assert!(
            simple_state(&s, &display, &caps, true).1,
            "Fastest is Custom for Recommended"
        );
    }
    apply_preset(&mut s, Preset::Native, None);
    assert!(
        s.vrr && s.vrr_tear_free,
        "Preset::Native restores tear-free VRR On"
    );
    assert_eq!(
        presets::chosen(&preset_current(&s, true, None)),
        Some(Preset::Native)
    );
}

/// "Startup screen" saves both of its keys, and each choice reads back as itself.
#[test]
fn when_nightjar_opens_writes_both_of_its_keys() {
    for screen in StartScreen::ALL {
        for console_home in [true, false] {
            let mut s = Settings {
                console_home,
                ..Settings::default()
            };
            set_start_screen(&mut s, screen);
            assert_eq!(
                start_screen(&s),
                screen,
                "{screen:?} from console_home {console_home}"
            );
        }
    }
    let mut s = Settings::default();
    set_start_screen(&mut s, StartScreen::Pcs);
    assert_eq!(
        (s.open_on_start, s.console_home),
        (crate::config::OpenOnStart::Pcs, false)
    );
    set_start_screen(&mut s, StartScreen::Last);
    assert_eq!(
        (s.open_on_start, s.console_home),
        (crate::config::OpenOnStart::Last, false),
        "Continue keeps the screen behind it"
    );
    assert_eq!(
        start_screen_name(StartScreen::Chosen, Some("Racing Game")),
        "Racing Game"
    );
}

/// The tier tables name every row once, and an action row is never a setting.
#[test]
fn the_tier_tables_name_each_row_once() {
    let settings = serde_json::to_value(Settings::default()).unwrap();
    let mut seen = std::collections::HashSet::new();
    for &(desktop, _) in ANDROID_KEYS {
        assert!(seen.insert(desktop), "{desktop} is listed once");
        assert!(
            settings.get(desktop).is_some() != ACTION_ROWS.contains(&desktop),
            "{desktop} is a setting or an action, not both"
        );
    }
    for action in ACTION_ROWS {
        assert!(settings.get(action).is_none(), "{action} stores nothing");
    }
    assert!(
        main_row("window_mode")
            && main_row("restart_nightjar")
            && main_row("vrr")
            && main_row("mouse_mode")
            && main_row("overlay")
            && main_row("connection_test")
    );
    assert!(
        !main_row("swap_face_buttons")
            && !main_row("prefer_yuv444")
            && !main_row("pyrowave_pace")
            && !main_row("usb_auto_forwarding")
    );
}

#[test]
fn own_space_is_offered_on_macos_main_settings_and_asks_for_restart_on_change() {
    use super::video_sections::{needs_own_space_restart, window_modes};
    assert_eq!(
        window_modes(true, false),
        &[
            WindowMode::Fullscreen,
            WindowMode::Borderless,
            WindowMode::Space,
            WindowMode::Windowed
        ],
    );
    assert_eq!(
        window_modes(true, true),
        &[
            WindowMode::Fullscreen,
            WindowMode::Borderless,
            WindowMode::Windowed
        ],
        "per-PC, per-game and profile settings do not offer Own Space",
    );
    assert_eq!(
        window_modes(false, false),
        &[
            WindowMode::Fullscreen,
            WindowMode::Borderless,
            WindowMode::Windowed
        ]
    );
    assert_eq!(
        window_modes(false, true),
        &[
            WindowMode::Fullscreen,
            WindowMode::Borderless,
            WindowMode::Windowed
        ]
    );

    assert_eq!(window_name(WindowMode::Space), "Own Space");
    assert!(ACTION_ROWS.contains(&"restart_nightjar"));
    assert!(main_row("restart_nightjar"));

    assert!(!needs_own_space_restart(
        true,
        false,
        WindowMode::Borderless,
        false
    ));
    assert!(needs_own_space_restart(
        true,
        false,
        WindowMode::Space,
        false
    ));
    assert!(!needs_own_space_restart(
        true,
        false,
        WindowMode::Space,
        true
    ));
    assert!(needs_own_space_restart(
        true,
        false,
        WindowMode::Borderless,
        true
    ));
    assert!(needs_own_space_restart(
        true,
        false,
        WindowMode::Fullscreen,
        true
    ));
    assert!(needs_own_space_restart(
        true,
        false,
        WindowMode::Windowed,
        true
    ));
    assert!(!needs_own_space_restart(
        true,
        true,
        WindowMode::Space,
        false
    ));
    assert!(!needs_own_space_restart(
        false,
        false,
        WindowMode::Space,
        false
    ));
}

/// A button given Close game before it became Quit game reads as the one Quit game choice.
#[test]
fn a_saved_close_game_button_reads_quit_game() {
    assert_eq!(stream_menu_button_name(Some("close_game")), "Quit game");
    assert_eq!(stream_menu_button_name(Some("quit_game")), "Quit game");
    assert_eq!(
        crate::stream_menu::ASSIGNABLE
            .iter()
            .filter(|(_, name)| *name == "Quit game")
            .count(),
        1,
        "one Quit game in the list"
    );
    // The list highlights it too.
    let mut s = Settings::default();
    s.stream_menu_buttons
        .insert(Hotkey::Lb, "close_game".to_owned());
    s.stream_menu_buttons
        .insert(Hotkey::Y, "overlay".to_owned());
    assert_eq!(
        stream_menu_button_choice(&s, Hotkey::Lb).as_deref(),
        Some("quit_game")
    );
    assert_eq!(
        stream_menu_button_choice(&s, Hotkey::Y).as_deref(),
        Some("overlay")
    );
    assert_eq!(stream_menu_button_choice(&s, Hotkey::X), None);
}

#[test]
fn stream_menu_button_leaves_legacy_map_untouched_when_closed() {
    let ctx = egui::Context::default();
    crate::theme::own_palette();
    crate::theme::apply(&ctx);
    let mut s = Settings::default();
    s.stream_menu_buttons
        .insert(Hotkey::Lb, "close_game".to_owned());
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 400.0))),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        stream_menu_button(ui, &mut s, Hotkey::Lb);
        stream_menu_button(ui, &mut s, Hotkey::X);
    });
    output.textures_delta.clear();
    assert_eq!(
        s.stream_menu_buttons.get(&Hotkey::Lb).map(String::as_str),
        Some("close_game")
    );
    assert!(!s.stream_menu_buttons.contains_key(&Hotkey::X));
}

#[cfg(test)]
mod banner_tests {
    use super::*;

    #[test]
    fn a_banners_words_and_action_share_a_middle() {
        let ctx = egui::Context::default();
        crate::theme::own_palette();
        crate::theme::apply(&ctx);
        let (mut words, mut action) = (Rect::NOTHING, Rect::NOTHING);
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 400.0))),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                action = banner(
                    ui,
                    |ui| words = ui.label("A line").rect,
                    |ui| ui.add(egui::Button::new("Go").min_size(vec2(80.0, CONTROL_HEIGHT))),
                )
                .rect;
            });
            output.textures_delta.clear();
        }
        assert!(
            (words.center().y - action.center().y).abs() <= 1.0,
            "words {words:?}, action {action:?}"
        );
    }
}
