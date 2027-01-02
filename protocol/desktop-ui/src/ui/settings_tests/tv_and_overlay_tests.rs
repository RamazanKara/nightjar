//! TV hidden rows, TV search, overlay preview, and TV audio/mouse tests.

use super::*;

/// On a TV (`Launcher::tv`, the webOS app) Settings leaves out what only the desktop app does with
/// a stream: Debug has no entry, Display & image keeps only the PC's display, Mouse &
/// keyboard what a TV stream follows, and a section the TV keeps draws its rows without the
/// desktop's own (Streaming without Seamless network roaming).
#[test]
fn a_tv_leaves_out_the_settings_only_the_desktop_uses() {
    let mut f = settings_with(Settings::default());
    in_section(&mut f, "Streaming");
    open_folds(&mut f);
    assert!(
        setting_keys(&f).contains(&"auto_reconnect"),
        "{:?}",
        setting_keys(&f)
    );
    f.l.tv = true;
    f.settle();
    let entries = rail_entries(&f);
    assert!(
        !entries.contains(&"Debug") && entries.contains(&"Expert"),
        "{entries:?}"
    );
    assert!(
        entries.contains(&"Mouse & keyboard")
            && entries.contains(&"Controller")
            && entries.contains(&"Streaming"),
        "{entries:?}"
    );
    let keys = setting_keys(&f);
    assert!(
        !keys.contains(&"client_roaming")
            && keys.contains(&"network_grace_ms")
            && keys.contains(&"auto_reconnect")
            && keys.contains(&"overlay")
            && keys.contains(&"hide_connection_warnings"),
        "{keys:?}"
    );
    in_section(&mut f, "Expert");
    open_folds(&mut f);
    assert_eq!(setting_keys(&f), ["codec", "sdr_10bit"]);
    in_section(&mut f, "Controller");
    open_folds(&mut f);
    let pad_keys = setting_keys(&f);
    assert!(
        pad_keys.contains(&"emulated_controller") && !pad_keys.contains(&"usb_auto_forwarding"),
        "{pad_keys:?}"
    );
    f.l.settings.vsync = false;
    f.l.settings.phase_lock = false;
    in_section(&mut f, "Display & image");
    open_folds(&mut f);
    let display_keys = setting_keys(&f);
    assert!(
        display_keys.contains(&"host_display")
            && display_keys.contains(&"virtual_display_dpi")
            && display_keys.contains(&"phase_lock"),
        "{display_keys:?}"
    );
    for key in display_keys {
        assert!(
            matches!(
                key,
                "host_display" | "virtual_display_scale" | "virtual_display_dpi" | "phase_lock"
            ),
            "{key} does nothing on a TV"
        );
    }
    in_section(&mut f, "Mouse & keyboard");
    open_folds(&mut f);
    let mk_keys = setting_keys(&f);
    for kept in [
        "mouse_mode",
        "mouse_speed",
        "mouse_nav_buttons",
        "capture_system_keys",
    ] {
        assert!(mk_keys.contains(&kept), "{kept} is missing: {mk_keys:?}");
    }
    for desktop_only in [
        "scroll_speed",
        "clipboard_sync",
        "right_alt_as_meta",
        "macos_command_key",
        "swap_macos_modifiers",
        "shift_wheel_vertical",
        "raw_mouse",
        "pc_keyboard_function_keys",
        "pc_keyboard_number_row",
        "pc_keyboard_navigation_keys",
    ] {
        assert!(
            !mk_keys.contains(&desktop_only),
            "{desktop_only} should stay hidden on TV: {mk_keys:?}"
        );
    }
    // Turning on Debug settings on a TV reveals Debug with Error correction only.
    f.l.settings.show_debug_settings = true;
    f.settle();
    assert!(rail_entries(&f).contains(&"Debug"));
    in_section(&mut f, "Debug");
    open_folds(&mut f);
    assert_eq!(setting_keys(&f), ["error_correction"]);
}

/// The search looks through every section, but on a TV never finds a row the app there does nothing
/// with: neither one of a section it leaves out nor one inside a section it keeps.
#[test]
fn the_search_on_a_tv_finds_no_setting_the_tv_ignores() {
    let mut f = settings_with(Settings::default());
    let dead = [
        ("mcp", "mcp_allow_requests"),
        ("fractional", "fractional_vsync"),
        ("second desktop shortcut", "work_shortcut_mode"),
        ("radial wheel", "gamepad_radial_wheel"),
        ("control center size", "control_center_scale"),
        ("interface sounds", "ui_sounds"),
    ];
    for tv in [false, true] {
        f.l.tv = tv;
        for (words, key) in dead {
            f.l.settings_view.query = words.into();
            f.settle();
            assert_eq!(
                setting_keys(&f).contains(&key),
                !tv,
                "{words} on a TV: {tv}, {:?}",
                setting_keys(&f)
            );
        }
        // What the TV's app reads stays: phase lock, the Control Center's buttons and the pointer's speed.
        for (words, key) in [
            ("phase lock", "phase_lock"),
            ("show/hide", "gamepad_menu_combo"),
            (
                "controller mouse sensitivity",
                "mouse_emulation_sensitivity",
            ),
            ("overlay opacity", "overlay_panel_opacity"),
            ("error correction", "error_correction"),
        ] {
            f.l.settings_view.query = words.into();
            f.settle();
            assert!(setting_keys(&f).contains(&key), "{words} on a TV: {tv}");
        }
    }
}

/// Font size in actual display pixels of the preview the player sees.
fn micro_preview_pixels(f: &Frames) -> f32 {
    fn sample(shape: &egui::Shape) -> Option<f32> {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().find_map(sample),
            egui::Shape::Text(t) if t.galley.text() == "120 · 8ms · 0%" => {
                Some(t.galley.job.sections[0].format.font_id.size)
            }
            _ => None,
        }
    }
    f.shapes
        .iter()
        .find_map(|s| sample(&s.shape))
        .expect("Micro preview")
        * f.ctx.pixels_per_point()
}

fn preview_frame() -> Frames {
    let mut f = settings_with(Settings {
        overlay: true,
        overlay_mode: crate::config::OverlayMode::Micro,
        ..Settings::default()
    });
    f.monitor = Some(vec2(3840.0, 2160.0));
    f.window = f.monitor;
    f.settle();
    f
}

fn open_preview_profile(f: &mut Frames, saved: Overrides) {
    let profile = f.l.profiles.create("Desk", saved).unwrap();
    f.l.inherited_settings = f.l.settings.clone();
    f.l.edit_overrides =
        f.l.profiles
            .entries
            .iter()
            .find(|p| p.id == profile)
            .unwrap()
            .settings
            .clone();
    f.l.edit_settings = f.l.edit_overrides.apply(&f.l.inherited_settings);
    f.l.go(Screen::ProfileSettings(profile));
}

#[test]
fn overlay_preview_follows_global_zoom_keys_in_every_scope() {
    for scope in ["main", "PC", "game", "profile"] {
        let mut f = preview_frame();
        let pc = f.hosts.list[0].id;
        match scope {
            "main" => {}
            "PC" => f.l.open_host_settings(pc, &f.hosts.list[0]),
            "game" => f.l.open_app_settings(pc, &f.hosts.list[0], game(7)),
            _ => open_preview_profile(&mut f, Overrides::default()),
        }
        f.settle();
        in_section(&mut f, "Streaming");
        assert!((micro_preview_pixels(&f) - 18.0).abs() < 0.01, "{scope}");
        for (key, zoom, pixels) in [
            (Key::Equals, 250, 22.5),
            (Key::Minus, 200, 18.0),
            (Key::Equals, 250, 22.5),
            (Key::Num0, 0, 18.0),
        ] {
            f.press_with(key, egui::Modifiers::COMMAND);
            assert_eq!(f.l.settings.ui_zoom, zoom);
            let actual = micro_preview_pixels(&f);
            assert!(
                (actual - pixels).abs() < 0.01,
                "{scope} {key:?}: {actual} vs {pixels}"
            );
        }
    }
}

#[test]
fn overlay_preview_uses_global_zoom_even_with_a_saved_profile_override() {
    let mut f = preview_frame();
    let saved: Overrides = serde_json::from_value(serde_json::json!({"ui_zoom": 250})).unwrap();
    open_preview_profile(&mut f, saved);
    f.settle();
    in_section(&mut f, "Streaming");
    assert_eq!(f.l.edit_settings.ui_zoom, 250);
    assert_eq!(f.l.settings.ui_zoom, 0);
    let actual = micro_preview_pixels(&f);
    assert!(
        (actual - 18.0).abs() < 0.01,
        "saved profile: {actual} vs 18"
    );
}

#[test]
fn overlay_preview_follows_the_mode_and_stays_out_of_hidden_rows() {
    use crate::config::OverlayMode;
    let mut f = fresh_settings(1280.0);
    f.l.settings_view.section = "Streaming";
    f.l.settings.overlay = false;
    f.settle();
    assert!(!shows(&f, "Overlay preview"));
    f.l.settings.overlay = true;
    for (mode, sample) in [
        (OverlayMode::Compact, "119.9 fps · 8 ms RTT · 0.0% loss"),
        (OverlayMode::Micro, "120 · 8ms · 0%"),
        (OverlayMode::Statistics, "119.9 shown · 120.0 received"),
        (OverlayMode::Debug, "9.5 ms present to send, 2.4 ms encode"),
    ] {
        f.l.settings.overlay_mode = mode;
        f.settle();
        assert!(
            shows(&f, "Overlay preview") && shows(&f, sample),
            "{mode:?}"
        );
    }
    f.l.settings_view.query = "mouse".into();
    f.settle();
    assert!(!shows(&f, "Overlay preview"));
}

/// An LG TV's app draws one overlay, Statistics: the row offers that one, and names it whatever
/// another device saved. Its texts speak only of what the TV has.
#[test]
fn a_tv_names_the_one_overlay_it_draws() {
    let mut f = settings_with(Settings {
        overlay: true,
        overlay_mode: crate::config::OverlayMode::Micro,
        ..Settings::default()
    });
    for (section, row, words, on_tv) in [
        (
            "Mouse & keyboard",
            "Mouse mode",
            "Automatic captures the mouse",
            "Captured passes on how far",
        ),
        (
            "Streaming",
            "Performance overlay",
            "Compact shows fps, ping and packet loss",
            "Shows live stream stats",
        ),
    ] {
        for tv in [false, true] {
            f.l.tv = tv;
            in_section(&mut f, section);
            open_folds(&mut f);
            point_at(&mut f, row);
            let says = |part: &str| f.drawn.iter().any(|text| text.contains(part));
            assert_eq!(
                (says(words), says(on_tv)),
                (!tv, tv),
                "{row} on a TV: {tv}: {:?}",
                f.drawn
            );
        }
    }
    let at = SECTION_KEYS
        .iter()
        .position(|keys| keys.iter().any(|k| k[0] == "overlay"))
        .unwrap();
    in_section(&mut f, SETTINGS_SECTIONS[at]);
    click_value(&mut f, "Performance overlay", "Statistics");
    assert!(shows(&f, "Off") && !shows(&f, "Compact"), "{:?}", f.drawn);
}

/// An LG TV plays any surround as 5.1: a 7.1 saved on another device reads so, and it is not offered.
#[test]
fn a_tv_offers_the_surround_it_plays() {
    let mut f = settings_with(Settings {
        audio: AudioChannels::Surround71,
        ..Settings::default()
    });
    f.l.tv = true;
    in_section(&mut f, "Audio");
    click_value(&mut f, "Audio channels", "5.1 surround");
    assert!(
        shows(&f, "Stereo") && !shows(&f, "7.1 surround"),
        "{:?}",
        f.drawn
    );
    assert_eq!(f.l.settings.audio, AudioChannels::Surround71, "only read");
}

#[test]
fn a_tv_can_continue_the_last_game_at_startup() {
    let mut f = settings_with(Settings::default());
    f.l.tv = true;
    in_section(&mut f, "App");
    click_value(&mut f, "Startup screen", "Home");
    assert!(
        shows(&f, "Show my PCs") && shows(&f, "Continue my last game"),
        "{:?}",
        f.drawn
    );
}

/// On a TV (webOS), Mouse mode hides Automatic, maps stored Automatic to Captured for display,
/// and offers only Captured and Desktop pointer (matching runtime fallback).
#[test]
fn tv_mouse_mode_hides_automatic_and_displays_captured() {
    use crate::config::MouseMode;
    let mut f = settings_with(Settings {
        mouse_mode: MouseMode::Automatic,
        ..Settings::default()
    });
    in_section(&mut f, "Mouse & keyboard");
    assert!(
        shows(&f, "Automatic"),
        "desktop shows Automatic: {:?}",
        f.drawn
    );

    f.l.tv = true;
    f.settle();
    assert!(
        shows(&f, "Captured"),
        "TV maps stored Automatic to Captured: {:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "Automatic"),
        "TV must not show Automatic as selected: {:?}",
        f.drawn
    );
    assert_eq!(
        f.l.settings.mouse_mode,
        MouseMode::Automatic,
        "display mapping alone does not overwrite stored setting"
    );

    // Opening the Mouse mode combo on TV lists only Captured and Desktop pointer.
    click_text(&mut f, "Captured");
    assert!(
        shows(&f, "Desktop pointer"),
        "TV combo offers Desktop pointer: {:?}",
        f.drawn
    );
    assert!(
        !shows(&f, "Automatic"),
        "TV combo must not offer Automatic: {:?}",
        f.drawn
    );

    // Selecting Desktop pointer persists MouseMode::Absolute.
    click_text(&mut f, "Desktop pointer");
    assert_eq!(f.l.settings.mouse_mode, MouseMode::Absolute);
    assert!(
        shows(&f, "Reset"),
        "non-default Absolute shows Reset on TV: {:?}",
        f.drawn
    );

    // Selecting Captured on TV matches the effective TV default (no bogus Reset button).
    click_text(&mut f, "Desktop pointer");
    click_text(&mut f, "Captured");
    assert_eq!(f.l.settings.mouse_mode, MouseMode::Capture);
    assert!(
        !shows(&f, "Reset"),
        "Captured matches TV effective default without Reset: {:?}",
        f.drawn
    );
}
