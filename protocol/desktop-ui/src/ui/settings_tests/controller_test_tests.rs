//! "Test controller" in the settings' Controller Studio, through whole frames of the launcher.

use super::*;
use crate::pads_view::{PadBrand, PadEntry};
use crate::platform_hooks::TvRoot;
use std::sync::Mutex;

type Raw = Arc<Mutex<(u32, [i16; 6])>>;

const A: u32 = 1;
const B: u32 = 2;

/// The Controller section with one controller connected, in a window of `size`.
fn studio(size: egui::Vec2, brand: PadBrand) -> (Frames, Raw) {
    let mut f = settings_with(Settings::default());
    f.size = size;
    f.l.settings_view.section = "Controller";
    let raw = Raw::default();
    let read = Arc::clone(&raw);
    f.pads.pads.push(PadEntry {
        id: 1,
        index: 0,
        key: "pad".into(),
        name: "Pad".into(),
        brand,
        read_raw: Some(Arc::new(move || *read.lock().unwrap())),
    });
    f.settle();
    (f, raw)
}

fn hold(f: &mut Frames, raw: &Raw, buttons: u32, seconds: f64) {
    raw.lock().unwrap().0 = buttons;
    f.frame(Vec::new());
    f.time += seconds;
    f.frame(Vec::new());
}

fn focused(f: &Frames) -> bool {
    f.ctx.memory(|m| m.focused()) == Some(egui::Id::unique("controller-test-button"))
}

#[test]
fn it_starts_and_ends_where_its_button_stands() {
    for size in [vec2(1280.0, 800.0), vec2(960.0, 540.0), vec2(412.0, 915.0)] {
        let (mut f, raw) = studio(size, PadBrand::PlayStation);
        f.ctx.enable_accesskit();
        open_page(&mut f, "Controller");
        f.settle();
        assert!(
            shows(&f, "Press a control on the picture to change it."),
            "{size}: {:?}",
            f.drawn
        );
        let nodes = &f.access.as_ref().expect("AccessKit is on").nodes;
        let said = nodes
            .iter()
            .find(|(_, node)| node.label() == Some("Test controller"))
            .and_then(|(_, node)| node.description());
        assert_eq!(
            said,
            Some("Try every button without moving the menus."),
            "{size}: what the button is for"
        );
        let place = |f: &Frames, text: &str| {
            let found = f.placed.iter().find(|(t, ..)| t == text);
            found.map(|(_, at, clip)| (*at, *clip))
        };
        let (before, clip) = place(&f, "Test controller").expect("the button");
        assert!(clip.contains_rect(before), "{size}: without scrolling");
        click_text(&mut f, "Test controller");
        assert!(f.l.controllers_captured(), "{size}");
        assert!(
            shows(&f, "Hold ○ for a second to finish"),
            "{size}: {:?}",
            f.drawn
        );
        let (during, _) = place(&f, "Done").expect("the same button");
        assert!(
            (during.center() - before.center()).length() < 1.0,
            "{size}: {before} moved to {during}"
        );
        // A short press is only shown; one hold ends it, and its release goes nowhere.
        hold(&mut f, &raw, B, 0.3);
        hold(&mut f, &raw, 0, 0.0);
        assert!(shows(&f, "Done"));
        hold(&mut f, &raw, B, 1.0);
        f.frame(Vec::new());
        assert!(shows(&f, "Test controller") && f.l.controllers_captured());
        assert!(focused(&f), "{size}: the next press starts at the button");
        hold(&mut f, &raw, 0, 0.0);
        assert!(!f.l.controllers_captured());
        assert_eq!(f.l.screen, Screen::Settings);
    }
}

#[test]
fn enter_starts_it_and_escape_or_done_only_ends_it() {
    let (mut f, raw) = studio(vec2(1280.0, 800.0), PadBrand::Xbox);
    let button = egui::Id::unique("controller-test-button");
    f.ctx.memory_mut(|m| m.request_focus(button));
    f.frame(Vec::new());
    // The A that arrives as Enter is still down.
    raw.lock().unwrap().0 = A;
    f.press(Key::Enter);
    assert!(shows(&f, "Done") && f.l.controllers_captured());
    assert!(!shows(&f, "Pressed A"), "{:?}", f.drawn);
    raw.lock().unwrap().0 = 0;
    f.settle();
    f.press(Key::Escape);
    assert!(shows(&f, "Test controller") && !f.l.controllers_captured());
    assert_eq!(f.l.screen, Screen::Settings);
    assert_eq!(f.l.settings_view.section, "Controller");
    assert!(focused(&f));
    click_text(&mut f, "Test controller");
    click_text(&mut f, "Done");
    assert!(shows(&f, "Test controller") && !f.l.controllers_captured());
    // With no test, Escape leaves as ever.
    f.press(Key::Escape);
    assert_ne!(f.l.screen, Screen::Settings);
}

#[test]
fn it_ends_with_its_card_its_controller_and_the_app() {
    let run = |end: fn(&mut Frames)| {
        let (mut f, _raw) = studio(vec2(1280.0, 800.0), PadBrand::Xbox);
        click_text(&mut f, "Test controller");
        assert!(f.l.controllers_captured());
        end(&mut f);
        f.settle();
        assert!(!f.l.controllers_captured());
    };
    run(|f| f.l.settings_view.section = "Video");
    run(|f| f.l.go(Screen::Hosts));
    run(|f| f.pads.pads.clear());
    run(|f| f.l.end_controller_test());
    run(|f| {
        f.l.dialog = Dialog::AddHost {
            text: String::new(),
            error: None,
        }
    });
    // A stream has the controllers at once, held buttons included.
    let (mut f, raw) = studio(vec2(1280.0, 800.0), PadBrand::Xbox);
    click_text(&mut f, "Test controller");
    raw.lock().unwrap().0 = A;
    f.l.stream_takes_controllers();
    assert!(!f.l.controllers_captured());
}

#[test]
fn without_a_controller_the_button_waits_for_one() {
    let (mut f, _raw) = studio(vec2(1280.0, 800.0), PadBrand::Xbox);
    f.pads.pads.clear();
    f.settle();
    assert!(
        f.drawn
            .iter()
            .any(|t| t.ends_with("Connect a controller and press any button.")),
        "{:?}",
        f.drawn
    );
    click_text(&mut f, "Test controller");
    assert!(!f.l.controllers_captured());
}

/// "Remote use" is an Apple TV's own row, over the controller's picture: there whatever controller
/// is or isn't connected and with controllers off, on no other device (a webOS TV included). A
/// PC's and a game's page have it too.
#[test]
fn only_an_apple_tv_has_the_remote_use_row() {
    use nightjar_policy::siri_remote::Use;
    let row = "siri_remote_use";
    for controllers in [true, false] {
        let mut f = settings_read_with(Settings {
            controllers,
            ..Settings::default()
        });
        f.l.apple_tv = false;
        for tv in [false, true] {
            f.l.tv = tv;
            in_section(&mut f, "Controller");
            open_folds(&mut f);
            assert!(!setting_keys(&f).contains(&row), "tv: {tv}");
        }
        f.l.apple_tv = true;
        f.l.settings_view.more = [false; crate::ui::settings::SECTION_COUNT];
        in_section(&mut f, "Controller");
        assert_eq!(
            setting_keys(&f).iter().filter(|key| **key == row).count(),
            1,
            "controllers: {controllers}: {:?}",
            setting_keys(&f)
        );
        assert_eq!(setting_keys(&f)[0], row, "over everything else");
        click_combo(&mut f, "Remote use");
        click_text(&mut f, "TV remote mode");
        assert_eq!(f.l.settings.siri_remote_use, Use::TvRemote);

        let id = f.hosts.list[0].id;
        f.l.open_app_settings(id, &f.hosts.list[0], game(7));
        in_section(&mut f, "Controller");
        assert!(setting_keys(&f).contains(&row), "a game's own page");
        click_combo(&mut f, "Remote use");
        click_text(&mut f, "Mouse");
        assert_eq!(f.l.edit_settings.siri_remote_use, Use::Mouse);
        assert!(f.l.edit_overrides.has(&[row]));
        assert_eq!(f.l.settings.siri_remote_use, Use::TvRemote, "only there");
    }
}

/// Opens the choice of the row `label`.
fn click_combo(f: &mut Frames, label: &str) {
    let bounds = f
        .access
        .as_ref()
        .expect("AccessKit is on")
        .nodes
        .iter()
        .find(|(_, n)| n.role() == egui::Role::ComboBox && n.label() == Some(label))
        .map(|(_, n)| n.bounds().expect("laid out"))
        .expect("the row's choice");
    let at = egui::pos2(
        ((bounds.x0 + bounds.x1) / 2.0) as f32,
        ((bounds.y0 + bounds.y1) / 2.0) as f32,
    );
    f.click_at(at, egui::PointerButton::Primary);
    f.settle();
}

#[test]
fn apple_tv_only_offers_keyboard_options_the_stream_can_use() {
    let mut f = settings_read_with(Settings::default());
    f.l.tv = true;
    f.l.apple_tv = true;
    in_section(&mut f, "Mouse & keyboard");
    open_folds(&mut f);
    let keys = setting_keys(&f);
    assert_eq!(keys, ["keyboard_follows_text_fields", "right_alt_as_meta"]);
    in_section(&mut f, "Debug");
    open_folds(&mut f);
    // Cursor shapes now follow the host capability automatically on every platform.
    assert!(!setting_keys(&f).contains(&"cursor_shapes"));
    f.l.apple_tv = false;
    f.settle();
    assert!(!setting_keys(&f).contains(&"cursor_shapes"));
}

#[test]
fn only_apple_tv_offers_top_shelf_sharing_on_a_tv() {
    let mut f = settings_read_with(Settings::default());
    f.l.tv = true;
    for apple_tv in [true, false] {
        f.l.apple_tv = apple_tv;
        in_section(&mut f, "App");
        open_folds(&mut f);
        assert_eq!(setting_keys(&f).contains(&"games_outside"), apple_tv);
    }
}

const ROOTED: [(&str, &str); 2] = [
    (
        "webos_root_tune",
        "Larger receive buffer and memory protection",
    ),
    ("webos_game_mode", "TV game mode"),
];

/// The settings of a TV app whose access to root is `root`, with every row of `section` listed.
fn tv_section(root: TvRoot, section: &'static str) -> Frames {
    crate::platform_hooks::set_tv_root_for_test(root);
    let mut f = settings_read_with(Settings::default());
    f.l.tv = true;
    in_section(&mut f, section);
    f
}

/// The two switches for rooted TVs belong to Nightjar Root. The ordinary TV app, computers and an
/// Apple TV have no row for them, not even when one was changed in a file or is searched for.
#[test]
fn only_nightjar_root_has_the_rows_for_a_rooted_tv() {
    let shown = |f: &Frames| ROOTED.map(|(row, _)| setting_keys(f).contains(&row));
    for (tv, apple_tv) in [(false, false), (true, false), (true, true)] {
        let mut f = settings_read_with(Settings {
            webos_root_tune: false,
            webos_game_mode: true,
            ..Settings::default()
        });
        (f.l.tv, f.l.apple_tv) = (tv, apple_tv);
        in_section(&mut f, "Streaming");
        open_folds(&mut f);
        assert_eq!(shown(&f), [false; 2], "tv={tv} apple_tv={apple_tv}");
        f.l.settings_view.query = "TV game mode".into();
        f.settle();
        assert_eq!(
            shown(&f),
            [false; 2],
            "searched, tv={tv} apple_tv={apple_tv}"
        );
    }
    // They wait behind no "More" there, and turn the two settings on and off.
    let mut f = tv_section(TvRoot::Granted, "Streaming");
    assert_eq!(shown(&f), [true; 2], "{:?}", setting_keys(&f));
    for (_, label) in ROOTED {
        let bounds = f
            .access
            .as_ref()
            .expect("AccessKit is on")
            .nodes
            .iter()
            .find(|(_, n)| n.role() == egui::Role::Switch && n.label() == Some(label))
            .map(|(_, n)| n.bounds().expect("laid out"))
            .expect("the row's switch");
        let at = egui::pos2(
            ((bounds.x0 + bounds.x1) / 2.0) as f32,
            ((bounds.y0 + bounds.y1) / 2.0) as f32,
        );
        f.click_at(at, egui::PointerButton::Primary);
    }
    assert!(!f.l.settings.webos_root_tune, "on by default, now off");
    assert!(!f.l.settings.webos_game_mode, "on by default, now off");
    // One TV, one answer: a PC's own page has none of it.
    f.l.go(Screen::HostSettings(0));
    f.settle();
    assert_eq!(shown(&f), [false; 2]);
}

/// Without root the two switches stay where they are, and what is missing is said once.
#[test]
fn a_tv_without_root_says_so_once_beside_the_switches() {
    let said = |f: &Frames| {
        f.placed
            .iter()
            .filter(|(text, ..)| text.contains("Homebrew Channel"))
            .count()
    };
    for (root, times) in [
        (TvRoot::Asking, 0),
        (TvRoot::Granted, 0),
        (TvRoot::Refused, 1),
    ] {
        let f = tv_section(root, "Streaming");
        assert_eq!(said(&f), times, "{root:?}");
        assert!(setting_keys(&f).contains(&"webos_game_mode"), "{root:?}");
    }
    let f = tv_section(TvRoot::Refused, "Audio");
    assert_eq!(said(&f), 0, "only where the switches are");
}
