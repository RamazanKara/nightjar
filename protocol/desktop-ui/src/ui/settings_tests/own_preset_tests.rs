//! The player's own profiles beside the presets (nightjar#524): one press uses one, another turns it off.

use super::*;

/// Quick settings with the profiles Films (4K, 60 fps) and Couch (120 fps), none in use.
fn quick(size: Vec2) -> (Frames, [u64; 2]) {
    let mut f = settings_with(Settings::default());
    f.size = size;
    let mut own = |name: &str, settings: &str| {
        let settings = serde_json::from_str(settings).unwrap();
        f.l.profiles.create(name, settings).unwrap()
    };
    let ids = [
        own(
            "Films",
            r#"{"width":3840,"height":2160,"native_scale":100,"fps":60,"hdr":true}"#,
        ),
        own("Couch", r#"{"fps":120}"#),
    ];
    in_section(&mut f, "Quick settings");
    (f, ids)
}

fn card(id: u64) -> egui::Id {
    egui::Id::unique(format!("preset-own-{id}").as_str())
}

fn rect(f: &Frames, id: egui::Id) -> Rect {
    f.ctx.read_response(id).expect("the card is drawn").rect
}

fn saves(commands: &[Command]) -> bool {
    commands.iter().any(|c| matches!(c, Command::SaveProfiles))
}

#[test]
fn one_press_uses_a_profile_and_another_turns_it_off() {
    let (mut f, [films, couch]) = quick(vec2(1280.0, 2000.0));
    let main = f.l.settings.clone();
    for words in ["Your profiles", "Films", "3840 × 2160 · 60 fps", "Couch"] {
        assert!(shows(&f, words), "{words}: {:?}", f.drawn);
    }
    assert!(shows(&f, "1920 × 1080 · 120 fps"), "{:?}", f.drawn);
    assert!(shows(&f, "Built-in presets") && shows(&f, "Smooth TV"));
    assert!(saves(&click_text(&mut f, "Films")));
    assert_eq!(f.l.profiles.active, Some(films));
    assert!(shows(&f, "Choose the active profile again to turn it off."));
    assert!(shows(&f, "Custom · 3840 × 2160 at 60 fps"), "{:?}", f.drawn);
    assert!(
        !f.drawn.iter().any(|t| t.starts_with("Streams on this")),
        "the card says it: {:?}",
        f.drawn
    );
    assert!(saves(&click_text(&mut f, "Couch")));
    assert_eq!(f.l.profiles.active, Some(couch));
    // The value under the title reads Couch as well; the card is the later one.
    assert!(saves(&click_last(&mut f, "Couch")));
    assert_eq!(f.l.profiles.active, None);
    assert_eq!(f.l.settings, main, "the main settings never change");
}

/// The cards say one thing at a time: a preset applied takes the profile out of use, and Undo brings both back.
#[test]
fn a_preset_takes_the_profile_out_of_use_and_undo_brings_it_back() {
    let (mut f, [films, _]) = quick(vec2(1280.0, 2000.0));
    let main = f.l.settings.clone();
    f.l.profiles.active = Some(films);
    f.settle();
    // The main settings are Native's already, yet not what a stream takes.
    click_text(&mut f, "Native (recommended)");
    for words in ["Films", "Main settings", "3840 × 2160", "HDR"] {
        assert!(shows(&f, words), "{words}: {:?}", f.drawn);
    }
    assert_eq!(f.l.profiles.active, Some(films), "nothing changed yet");
    assert!(saves(&click_text(&mut f, "Apply")));
    assert_eq!(f.l.profiles.active, None);
    assert!(saves(&click_text(&mut f, "Undo")));
    assert_eq!(f.l.profiles.active, Some(films));
    assert_eq!(f.l.settings, main);
}

/// The question names the profile that goes with the settings, and Undo brings both back, for keys too.
#[test]
fn a_stream_reset_turns_the_profile_off_and_undo_brings_both_back() {
    for searching in [false, true] {
        let (mut f, [films, _]) = quick(vec2(1280.0, 2000.0));
        f.l.settings.bitrate_kbps = 45_000;
        f.l.settings.codec = crate::config::CodecPreference::Av1;
        f.l.profiles.active = Some(films);
        if searching {
            f.l.settings_view.query = "Reset stream settings".into();
        }
        f.settle();
        let main = f.l.settings.clone();
        click_value(&mut f, "Reset stream settings", "Reset");
        f.settle();
        let words = "This also turns off the profile Films. Undo brings both back.";
        assert!(shows(&f, words), "{:?}", f.drawn);
        assert_eq!(f.l.profiles.active, Some(films), "nothing changed yet");
        assert!(saves(&click_last(&mut f, "Reset")));
        f.settle();
        assert_eq!(f.l.profiles.active, None);
        assert_eq!(f.l.settings.bitrate_kbps, 0);
        assert_eq!(f.l.settings_view.section, "Quick settings");
        assert_eq!(f.l.focused_key.as_deref(), Some("preset-undo"));
        assert!(saves(&f.press(Key::Enter)));
        f.settle();
        assert_eq!(f.l.profiles.active, Some(films));
        assert_eq!(f.l.settings, main);
        assert_eq!(f.ctx.memory(|m| m.focused()), Some(card(films)));
    }
}

/// A rule's profile stays in use whatever is reset: the question says so rather than promise it.
#[test]
fn a_stream_reset_leaves_a_profile_that_a_rule_chose() {
    let (mut f, [films, _]) = quick(vec2(1280.0, 2000.0));
    f.l.profiles.automatic = true;
    f.l.profiles.home = Some(films);
    f.l.profiles.wifi = Some(films);
    f.l.profiles.mobile = Some(films);
    f.l.network.wifi = true;
    f.l.settings.bitrate_kbps = 45_000;
    f.settle();
    let main = f.l.settings.clone();
    click_value(&mut f, "Reset stream settings", "Reset");
    f.settle();
    assert!(!f.drawn.iter().any(|t| t.starts_with("This also turns off")));
    click_last(&mut f, "Reset");
    f.settle();
    assert_eq!(f.l.settings.bitrate_kbps, 0);
    assert_eq!(f.l.active_profile().map(|p| p.id), Some(films));
    click_text(&mut f, "Undo");
    f.settle();
    assert_eq!(f.l.settings, main);
}

/// While a screen or network rule decides, a press would change nothing a stream uses.
#[test]
fn a_rule_that_decides_leads_to_the_profiles_page() {
    let (mut f, [films, couch]) = quick(vec2(1280.0, 2000.0));
    f.l.profiles.automatic = true;
    f.l.profiles.home = Some(films);
    f.l.profiles.wifi = Some(films);
    f.l.profiles.mobile = Some(films);
    f.l.network.wifi = true;
    f.settle();
    assert!(f.drawn.iter().any(|t| t.starts_with("Streams on this")));
    f.click_at(rect(&f, card(couch)).center(), egui::PointerButton::Primary);
    assert_eq!(f.l.screen, Screen::Profiles);
    assert_eq!(f.l.profiles.active, None);
}

#[test]
fn save_as_a_profile_keeps_the_present_values() {
    let (mut f, [films, _]) = quick(vec2(1280.0, 2000.0));
    f.l.settings.bitrate_kbps = 45_000;
    f.l.profiles.active = Some(films);
    f.settle();
    click_text(&mut f, "Save as a profile…");
    assert!(shows(
        &f,
        "Keeps resolution, frame rate, bitrate, codec, HDR and smoothness as they are now."
    ));
    let Dialog::ProfileName { name, .. } = &mut f.l.dialog else {
        panic!("the dialog asks for a name");
    };
    *name = "Desk".into();
    f.settle();
    let commands = click_text(&mut f, "Save");
    assert!(saves(&commands));
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::ProfileSettings(_))),
        "it holds its values already"
    );
    let desk = f.l.profiles.entries.last().unwrap();
    let kept = desk.settings.apply(&Settings::default());
    assert_eq!(
        (kept.width, kept.fps, kept.bitrate_kbps, kept.hdr),
        (3840, 60, 45_000, true)
    );
    let id = desk.id;
    assert_eq!(f.l.profiles.active, Some(films), "the one in use stays");
    f.settle();
    assert_eq!(f.ctx.memory(|m| m.focused()), Some(card(id)));
    click_text(&mut f, "Manage profiles");
    assert_eq!(f.l.screen, Screen::Profiles);
}

/// A profile holds nothing its device has no row for, and what it holds unchanged looks as before: folded
/// rows stay folded, and "Customized only" lists none of them.
#[test]
fn a_saved_profile_holds_what_the_device_offers_and_opens_no_folds() {
    let save = |f: &mut Frames| {
        in_section(f, "Quick settings");
        click_text(f, "Save as a profile…");
        let Dialog::ProfileName { settings, .. } = &f.l.dialog else {
            panic!("the dialog asks for a name");
        };
        settings.clone()
    };
    let mut f = settings_with(Settings::default());
    f.l.tearing_supported = true;
    let on_a_computer = save(&mut f);
    assert!(on_a_computer.has(&["frame_pacing"]) && on_a_computer.has(&["vrr_tear_free"]));
    let mut f = settings_with(Settings::default());
    f.l.tv = true;
    let on_a_tv = save(&mut f);
    for key in [
        "lower_bitrate",
        "vrr",
        "vrr_tear_free",
        "vsync",
        "frame_pacing",
        "frame_warp",
    ] {
        assert!(!on_a_tv.has(&[key]), "{key}");
    }
    assert!(on_a_tv.has(&["fps"]));

    let mut f = settings_with(Settings::default());
    f.l.tearing_supported = true;
    let drawn = |f: &mut Frames| {
        ["Video", "Display & image", "Expert"].map(|section| {
            in_section(f, section);
            f.drawn.clone()
        })
    };
    let rows = |drawn: &[Vec<String>; 3]| {
        let labels = [
            "V-Sync",
            "Frame pacing",
            "Upscaling",
            "Frame Warp",
            "4:4:4 full color",
        ];
        let on = |page: &Vec<String>| labels.map(|l| page.iter().any(|t| t == l));
        [on(&drawn[0]), on(&drawn[1]), on(&drawn[2])]
    };
    let before = drawn(&mut f);
    let same = f.l.profiles.create("Same", on_a_computer).unwrap();
    f.l.profiles.active = Some(same);
    let after = drawn(&mut f);
    assert_eq!(rows(&before), rows(&after), "{after:?}");
    click_customized(&mut f);
    f.settle();
    let from = |f: &Frames| f.drawn.iter().filter(|t| *t == "From profile Same").count();
    assert_eq!(from(&f), 0, "{:?}", f.drawn);
    // One that does change something is seen without opening the fold.
    let own = &mut f.l.profiles.entries[0].settings;
    own.set(
        "frame_warp",
        Some(serde_json::json!(!f.l.settings.frame_warp)),
    );
    f.settle();
    assert_eq!(from(&f), 1, "{:?}", f.drawn);
}

/// With a remote or controller, on a TV, a phone and in German at 150 %.
/// Quick settings starts on the profile in use, whole on a TV's screen: a remote needs no way to it.
#[test]
fn quick_settings_starts_on_the_profile_in_use() {
    let (mut f, [_, couch]) = quick(vec2(1280.0, 720.0));
    f.l.tv = true;
    f.l.input_source = crate::input_source::InputSource::Remote;
    f.l.profiles.choose(Some(couch));
    f.l.go(Screen::Home);
    f.settle();
    f.l.open_settings_section("Quick settings");
    f.settle();
    assert_eq!(f.ctx.memory(|m| m.focused()), Some(card(couch)));
    let at = rect(&f, card(couch));
    assert!(at.top() > 80.0 && at.bottom() < 720.0, "{at:?}");
}

#[test]
fn the_cards_fit_and_take_one_press_everywhere() {
    for (size, zoom, language) in [
        (vec2(1920.0, 1080.0), 100, crate::config::Language::English),
        (vec2(960.0, 540.0), 100, crate::config::Language::German),
        (vec2(1280.0, 800.0), 150, crate::config::Language::German),
        (vec2(360.0, 740.0), 100, crate::config::Language::German),
    ] {
        let (mut f, [films, couch]) = quick(size);
        f.l.settings.ui_zoom = zoom;
        f.l.settings.language = language;
        f.l.input_source = crate::input_source::InputSource::Remote;
        f.settle();
        f.ctx.memory_mut(|m| m.request_focus(card(films)));
        f.settle();
        f.press(Key::Enter);
        assert_eq!(f.l.profiles.active, Some(films), "{size}");
        assert_eq!(f.ctx.memory(|m| m.focused()), Some(card(films)), "{size}");
        f.press(Key::ArrowRight);
        assert_eq!(f.ctx.memory(|m| m.focused()), Some(card(couch)), "{size}");
        f.press(Key::Enter);
        f.press(Key::Enter);
        assert_eq!(f.l.profiles.active, None, "{size}");
        for id in [films, couch] {
            let at = rect(&f, card(id));
            assert!(at.height() >= 48.0 && at.left() >= 0.0, "{size}: {at:?}");
            assert!(at.right() <= f.ctx.content_rect().right(), "{size}: {at:?}");
        }
    }
}
