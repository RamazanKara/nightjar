//! The main settings while a profile is in use: its values stand at the settings it sets, and a change
//! there is the profile's (nightjar#525).

use super::*;
use crate::ui::settings::page_offers;

/// The main settings with `own` as the profile Quality in use, every fold open.
fn with_quality(main: Settings, own: &str) -> (Frames, u64) {
    let mut f = settings_with(main);
    let own = serde_json::from_str(own).unwrap();
    let quality = f.l.profiles.create("Quality", own).unwrap();
    f.l.profiles.active = Some(quality);
    open_folds(&mut f);
    (f, quality)
}

fn own(f: &Frames) -> serde_json::Value {
    serde_json::to_value(&f.l.profiles.entries[0].settings).unwrap()
}

#[test]
fn the_values_of_the_profile_in_use_stand_at_their_settings() {
    let main = Settings {
        bitrate_kbps: 0,
        ..Settings::default()
    };
    let (mut f, _) = with_quality(
        main.clone(),
        r#"{"width":1920,"height":1200,"native_scale":100,"fps":90,"codec":"Av1","hdr":true}"#,
    );
    let screen = f.l.display;
    let native = format!("Native ({} × {})", screen.width, screen.height);
    assert!(
        row_words(&f, "Resolution").contains(&"1920 × 1200"),
        "{:?}",
        f.drawn
    );
    assert!(row_words(&f, "Frame rate").contains(&"90 fps"));
    assert!(shows(
        &f,
        &format!("Otherwise {native} · Changes here are saved in the profile.")
    ));
    let from = |f: &Frames| {
        f.drawn
            .iter()
            .filter(|t| *t == "From profile Quality")
            .count()
    };
    assert_eq!(from(&f), 3, "resolution, frame rate and HDR: {:?}", f.drawn);
    in_section(&mut f, "Expert");
    assert!(
        row_words(&f, "Video codec").contains(&"AV1"),
        "{:?}",
        f.drawn
    );
    assert_eq!(from(&f), 1);
    in_section(&mut f, "Quick settings");
    assert!(shows(&f, "Custom · 1920 × 1200 at 90 fps"), "{:?}", f.drawn);
    assert_eq!(from(&f), 3, "picture, screen and HDR: {:?}", f.drawn);
    // Looking changes nothing, and off shows the old values.
    assert_eq!(f.l.settings, main);
    f.l.profiles.choose(None);
    in_section(&mut f, "Video");
    assert_eq!(from(&f), 0);
    assert!(row_words(&f, "Resolution").contains(&native.as_str()));
    assert_eq!(f.l.settings, main);
}

/// Every row a profile's own page draws says on the main settings that the profile sets it.
#[test]
fn every_row_a_profile_can_hold_names_it() {
    let everything = Settings {
        bitrate_kbps: 30_000,
        adaptive_quality: crate::config::QualityMode::Motion,
        upscaling: crate::config::Upscaling::Fsr1,
        virtual_display: true,
        controller_mouse: true,
        gamepad_radial_wheel: true,
        usb_forwarding: true,
        microphone: true,
        overlay: true,
        overlay_mode: crate::config::OverlayMode::Compact,
        client_roaming: true,
        dual_screen: true,
        ..Settings::default()
    };
    let (mut named, mut left_out) = (0, 0);
    for (at, section) in SETTINGS_SECTIONS.iter().enumerate() {
        for keys in SECTION_KEYS[at] {
            if !page_offers(Screen::ProfileSettings(1), keys[0]) {
                continue;
            }
            let (mut f, id) = with_quality(everything.clone(), "{}");
            let mut own = Overrides::default();
            own.capture(&everything, keys);
            // On its own page first: what this system or another setting leaves out is not missed here.
            (f.l.inherited_settings, f.l.edit_settings) = (everything.clone(), everything.clone());
            f.l.edit_overrides = own.clone();
            f.l.go(Screen::ProfileSettings(id));
            f.settle();
            in_section(&mut f, section);
            if !shows(&f, "In this profile") {
                continue;
            }
            f.l.go(Screen::Settings);
            f.settle();
            in_section(&mut f, section);
            // One that has no effect now and holds its default is left out, with the profile as without.
            if !setting_keys(&f).contains(&keys[0]) {
                left_out += 1;
                continue;
            }
            f.l.profiles.entries[0].settings = own;
            f.settle();
            named += 1;
            assert!(shows(&f, "From profile Quality"), "{keys:?}: {:?}", f.drawn);
        }
    }
    assert!(named > 10 * left_out, "{named} named, {left_out} left out");
}

#[test]
fn a_change_there_is_saved_in_the_profile_and_all_else_in_the_main_settings() {
    let main = Settings {
        native_scale: 75,
        ..Settings::default()
    };
    let (mut f, _) = with_quality(main.clone(), r#"{"width":1920,"height":1200}"#);
    click_value(&mut f, "Resolution", "1920 × 1200");
    f.settle();
    let commands = click_last(&mut f, "1280 × 720");
    assert!(
        commands.iter().any(|c| matches!(c, Command::SaveProfiles)),
        "{}",
        own(&f)
    );
    assert_eq!(
        own(&f),
        serde_json::json!({"width":1280,"height":720,"native_scale":100})
    );
    assert_eq!(f.l.settings, main);
    // The frame rate is not the profile's.
    let rate = row_words(&f, "Frame rate")[0].to_owned();
    click_value(&mut f, "Frame rate", &rate);
    f.settle();
    click_last(&mut f, "30 fps");
    f.settle();
    assert_eq!(
        f.l.settings,
        Settings {
            fps: 30,
            ..main.clone()
        }
    );
    assert!(!f.l.profiles.entries[0].settings.has(&["fps"]));
    // Back to the main settings' own value: the profile lets the row go.
    click_text(&mut f, "Use default");
    f.settle();
    assert!(f.l.profiles.entries[0].settings.is_empty(), "{}", own(&f));
    assert!(!shows(&f, "From profile Quality"), "{:?}", f.drawn);
    assert_eq!(f.l.settings, Settings { fps: 30, ..main });
}

/// A choice of Quick settings writes several settings. Where the row says that it is saved in the profile,
/// all of them are, and the main settings stay as they are.
#[test]
fn a_quick_choice_of_the_profile_leaves_the_main_settings_alone() {
    let main = Settings {
        lower_bitrate: LowerBitrate::WhenFramesLost,
        ..Settings::default()
    };
    let (mut f, _) = with_quality(main, r#"{"bitrate_kbps":80000,"adaptive_quality":"Off"}"#);
    let main = f.l.settings.clone();
    in_section(&mut f, "Quick settings");
    click_value(&mut f, "Picture quality", "Custom");
    f.settle();
    click_last(&mut f, "Auto (recommended)");
    f.settle();
    assert_eq!(
        own(&f),
        serde_json::json!({"bitrate_kbps":0,"adaptive_quality":"Off","lower_bitrate":"pc"})
    );
    assert_eq!(f.l.settings, main);
    assert!(!row_words(&f, "Picture quality").contains(&"Custom"));
}

/// The same for each of these rows, chosen or reset; a row the profile sets nothing of stays the main
/// settings'.
#[test]
fn each_quick_row_saves_what_it_changes_in_one_place() {
    let main = Settings {
        frame_pacing: crate::config::FramePacing::Smoothness,
        simple_smoothness: simple::Smoothness::Smoothest,
        ..Settings::default()
    };
    let quick = |own: &str| {
        let (mut f, _) = with_quality(main.clone(), own);
        f.l.hdr_display = true;
        f.l.settings_view.hdr_probed = true;
        in_section(&mut f, "Quick settings");
        f
    };
    let mut f = quick(r#"{"vsync":false}"#);
    click_stop(&mut f, "Stream smoothness", "Balanced");
    f.settle();
    assert_eq!(f.l.settings, main);
    let kept = f.l.profiles.entries[0].settings.apply(&main);
    assert_eq!(kept.frame_pacing, crate::config::FramePacing::Balanced);
    assert_eq!(
        marked_stop(&mut f, "Stream smoothness").as_deref(),
        Some("Balanced")
    );
    assert!(reset_line(&mut f, "Stream smoothness"));
    f.settle();
    assert_eq!(f.l.settings, main);
    assert_eq!(
        marked_stop(&mut f, "Stream smoothness").as_deref(),
        Some("Auto (recommended)")
    );
    let mut f = quick(r#"{"hdr":true}"#);
    click_value(&mut f, "HDR", "Auto (recommended)");
    f.settle();
    click_last(&mut f, "Off");
    f.settle();
    assert_eq!(f.l.settings, main);
    assert_eq!(own(&f)["hdr"], serde_json::json!(false));
    let mut f = quick(r#"{"fps":90}"#);
    click_stop(&mut f, "Stream smoothness", "Balanced");
    f.settle();
    assert_eq!(own(&f), serde_json::json!({"fps":90}));
    assert_ne!(f.l.settings, main);
}

/// The four buttons of the Control Center are one setting with a row and a Reset each: Reset goes back to
/// the main settings' button, and the last one takes the setting out of the profile.
#[test]
fn a_buttons_reset_goes_back_to_the_main_settings_one() {
    use nightjar_policy::stream_menu::{Hotkey, NO_TILE};
    let mut main = Settings::default();
    let tile = crate::stream_menu::ASSIGNABLE[0];
    main.stream_menu_buttons
        .insert(Hotkey::X, tile.0.to_owned());
    let mut set = Overrides::default();
    let mut buttons = main.clone();
    buttons
        .stream_menu_buttons
        .insert(Hotkey::X, NO_TILE.into());
    buttons
        .stream_menu_buttons
        .insert(Hotkey::Y, NO_TILE.into());
    set.capture(&buttons, &["stream_menu_buttons"]);
    let set = serde_json::to_string(&set).unwrap();
    let (mut f, _) = with_quality(main.clone(), &set);
    in_section(&mut f, "Controller");
    let otherwise = format!(
        "Otherwise {} · Changes here are saved in the profile.",
        tr(tile.1)
    );
    assert!(shows(&f, &otherwise), "{otherwise}: {:?}", f.drawn);
    click_value(&mut f, "X in the Control Center", "Reset");
    f.settle();
    let kept = f.l.profiles.entries[0].settings.apply(&main);
    assert_eq!(
        kept.stream_menu_buttons.get(&Hotkey::X).map(String::as_str),
        Some(tile.0)
    );
    assert_eq!(
        kept.stream_menu_buttons.get(&Hotkey::Y).map(String::as_str),
        Some(NO_TILE)
    );
    assert_eq!(f.l.settings, main);
    click_value(&mut f, "Y in the Control Center", "Reset");
    f.settle();
    assert!(f.l.profiles.entries[0].settings.is_empty(), "{}", own(&f));
    assert_eq!(f.l.settings, main);
}

#[test]
fn reset_all_keeps_the_profile_in_use() {
    let (mut f, _) = with_quality(
        Settings {
            fps: 30,
            ..Settings::default()
        },
        r#"{"fps":90,"hdr":true}"#,
    );
    in_section(&mut f, "App");
    click_text(&mut f, "Reset all…");
    f.settle();
    click_text(&mut f, "Reset all");
    f.settle();
    assert_eq!(f.l.settings.fps, Settings::default().fps);
    assert_eq!(own(&f), serde_json::json!({"fps":90,"hdr":true}));
}

/// Beside a wide control the note takes a line of its own under the row, not a tall narrow column.
#[test]
fn a_wide_control_leaves_the_note_its_line() {
    let (mut f, _) = with_quality(Settings::default(), r#"{"bitrate_kbps":120000}"#);
    f.l.tv = true;
    f.l.input_source = crate::input_source::InputSource::Remote;
    f.size = vec2(1280.0, 2000.0);
    for section in ["Quick settings", "Video"] {
        in_section(&mut f, section);
        let note = f
            .placed
            .iter()
            .find(|(t, ..)| t.starts_with("Otherwise Auto"))
            .unwrap_or_else(|| panic!("{section}: {:?}", f.drawn));
        assert!(note.1.height() < 30.0, "{section}: {:?}", note.1);
    }
}
