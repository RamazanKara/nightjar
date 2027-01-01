//! Picture remapping over the main mapping, returning to settings and finding a pressed paddle.

use super::*;
use crate::gamepad_types::{BUTTON_MAP, Mapping};
use crate::pads_view::{PadBrand, PadEntry};
use crate::ui::ControllerScope;
use crate::ui::controller_studio::Point;
use nightjar_policy::controller::map_layers::Target;
use std::sync::atomic::{AtomicU32, Ordering};

const KEY: &str = "usb:1532:0717";
const PAD: &str = "Kishi";
/// The paddles in [`BUTTON_MAP`].
const PADDLE1: usize = 16;
const PADDLE2: usize = 17;

/// A PC and a controller with paddles, whose main mapping sends B with the first one. Returns the
/// buttons it holds.
fn with_paddles() -> (Frames, Arc<AtomicU32>) {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = vec2(1280.0, 4000.0);
    let held = Arc::new(AtomicU32::new(0));
    let read = held.clone();
    f.pads.pads.push(PadEntry {
        id: 1,
        index: 0,
        key: KEY.into(),
        name: PAD.into(),
        brand: PadBrand::Xbox,
        // As SDL numbers the buttons.
        read_raw: Some(Arc::new(move || (read.load(Ordering::Relaxed), [0; 6]))),
    });
    let mut main = Mapping {
        name: PAD.into(),
        ..Default::default()
    };
    main.buttons[PADDLE1] = Some(BUTTON_MAP[1]);
    f.pads.mappings.insert(KEY.into(), main);
    (f, held)
}

fn game_one() -> nightjar_policy::http::App {
    nightjar_policy::http::App {
        uuid: "game-one".into(),
        ..game(7)
    }
}

/// What the page remaps for the controller.
fn remap(f: &Frames, button: usize) -> Option<Target> {
    f.l.edit_maps
        .get(KEY)
        .and_then(|layer| layer.button(button))
}

fn press_control(f: &mut Frames, point: Point) {
    let response = f
        .ctx
        .read_response(point.id())
        .unwrap_or_else(|| panic!("{point:?} was missing"));
    f.click_at(response.rect.center(), egui::PointerButton::Primary);
    f.settle();
}

/// The line under a row's name.
fn line_under<'f>(f: &'f Frames, label: &str) -> Vec<&'f str> {
    let names = f.placed.iter().filter(|(t, ..)| t == label);
    let at = names
        .map(|p| p.1)
        .min_by(|a, b| a.left().total_cmp(&b.left()))
        .unwrap_or_else(|| panic!("{label} is not drawn: {:?}", f.drawn));
    f.placed
        .iter()
        .filter(|(_, r, _)| {
            (r.left() - at.left()).abs() < 2.0
                && (at.bottom() - 2.0..at.bottom() + 40.0).contains(&r.top())
        })
        .map(|(t, ..)| t.as_str())
        .collect()
}

fn open_remapping(f: &mut Frames) -> Vec<Command> {
    in_section(f, "Controller");
    open_page(f, "Controller");
    f.settle();
    let button = f
        .placed
        .iter()
        .filter(|(t, ..)| t == "Button remapping")
        .map(|p| p.1.center())
        .max_by(|a, b| a.x.total_cmp(&b.x))
        .unwrap_or_else(|| panic!("the row's button: {:?}", f.drawn));
    let commands = f.click_at(button, egui::PointerButton::Primary);
    f.settle();
    commands
}

#[test]
fn customized_only_lists_remaps_on_the_page_that_owns_them() {
    let (mut f, _) = with_paddles();
    let pc = f.hosts.list[0].id;
    let mut maps = crate::controller_layers::ScopeMaps::new();
    maps.entry(KEY.into())
        .or_default()
        .set_button(PADDLE1, Some(Target::To(0)));
    f.hosts.list[0].record.save_pc_maps(maps.clone());
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    f.settle();
    click_customized(&mut f);
    assert!(shows(&f, "Button remapping"));
    assert_eq!(f.l.settings_view.found.iter().sum::<usize>(), 1);

    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    f.settle();
    click_customized(&mut f);
    assert!(!shows(&f, "Button remapping"), "inherited from the PC");
    f.hosts.list[0].record.save_game_maps("game-one", 7, maps);
    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    f.settle();
    click_customized(&mut f);
    assert!(shows(&f, "Button remapping"));
    assert_eq!(f.l.settings_view.found.iter().sum::<usize>(), 1);
}

#[test]
fn a_pc_and_a_game_have_button_remapping_and_a_profile_has_not() {
    let (mut f, _) = with_paddles();
    let pc = f.hosts.list[0].id;
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    in_section(&mut f, "Controller");
    assert!(shows(&f, "Button remapping") && !shows(&f, "Controller test"));
    assert!(line_under(&f, "Button remapping").contains(&"From main settings"));

    let mut maps = crate::controller_layers::ScopeMaps::new();
    maps.entry(KEY.into())
        .or_default()
        .set_button(PADDLE1, Some(Target::To(0)));
    f.hosts.list[0].record.save_pc_maps(maps);
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    in_section(&mut f, "Controller");
    assert!(shows(&f, "1 setting is set here."), "{:?}", f.drawn);
    assert!(line_under(&f, "Button remapping").contains(&"For this PC"));
    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    in_section(&mut f, "Controller");
    assert!(line_under(&f, "Button remapping").contains(&"Set for this PC"));

    f.l.edit_maps.clear();
    f.l.go(Screen::ProfileSettings(1));
    in_section(&mut f, "Controller");
    assert!(!shows(&f, "Button remapping"), "{:?}", f.drawn);
}

#[test]
fn a_paddle_is_remapped_for_a_pc_and_back_to_its_own_button_for_a_game() {
    let (mut f, _) = with_paddles();
    let pc = f.hosts.list[0].id;
    f.l.open_host_settings(pc, &f.hosts.list[0]);
    f.settle();
    let commands = open_remapping(&mut f);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SaveHostSettings(id) if *id == pc))
    );
    assert!(
        !commands
            .iter()
            .any(|c| matches!(c, Command::ControllerSettings))
    );
    assert_eq!(f.l.screen, Screen::Controllers);
    assert_eq!(f.l.controller_scope, ControllerScope::Pc(pc));
    assert!(shows(&f, "Button remapping: PC"), "{:?}", f.drawn);
    // What a scope cannot change is not offered.
    assert!(!shows(&f, "Connect as") && !shows(&f, "Motion"));

    // The main mapping's B shows until the PC has its own.
    press_control(&mut f, Point::Button(PADDLE1));
    assert_eq!(row_words(&f, "Paddle 1"), ["B / East"]);
    click_value(&mut f, "Paddle 1", "B / East");
    assert!(
        shows(&f, "Use default · From main settings (B / East)") && shows(&f, "Default button")
    );
    click_last(&mut f, "X / West");
    f.settle();
    let x = Target::To(i64::from(BUTTON_MAP[2]));
    assert_eq!(remap(&f, PADDLE1), Some(x));
    assert_eq!(remap(&f, PADDLE2), None);
    assert!(line_under(&f, "Paddle 1").contains(&"For this PC"));
    assert_eq!(f.l.edit_maps[KEY].name(), Some(PAD));
    // The main mapping stays as it was.
    assert_eq!(f.l.controller_mapping, f.pads.mappings[KEY]);

    // A game over it: the paddle's own button again.
    f.hosts.list[0].record.save_pc_maps(f.l.edit_maps.clone());
    f.l.trail.clear();
    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    f.settle();
    open_remapping(&mut f);
    assert_eq!(f.l.controller_scope, ControllerScope::Game(pc));
    press_control(&mut f, Point::Button(PADDLE1));
    assert_eq!(row_words(&f, "Paddle 1"), ["X / West"]);
    assert!(line_under(&f, "Paddle 1").contains(&"Set for this PC"));
    click_value(&mut f, "Paddle 1", "X / West");
    assert!(shows(&f, "Use default · Set for this PC (X / West)"));
    click_last(&mut f, "Default button");
    f.settle();
    assert_eq!(remap(&f, PADDLE1), Some(Target::Own));
    assert_eq!(row_words(&f, "Paddle 1"), ["Default button"]);
    assert!(line_under(&f, "Paddle 1").contains(&"Custom for this game"));
    let played = f.l.edit_layers().resolve(KEY, f.pads.mappings.get(KEY));
    assert_eq!(played.buttons[PADDLE1], None, "its own button");

    // Following the PC again leaves nothing behind.
    click_value(&mut f, "Paddle 1", "Default button");
    click_last(&mut f, "Use default · Set for this PC (X / West)");
    f.settle();
    assert!(f.l.edit_maps.is_empty());
    let played = f.l.edit_layers().resolve(KEY, f.pads.mappings.get(KEY));
    assert_eq!(played.buttons[PADDLE1], Some(BUTTON_MAP[2]));
}

#[test]
fn two_presses_on_the_picture_are_a_single_edit_at_every_scope() {
    for level in 0..3 {
        let (mut f, _) = with_paddles();
        let pc = f.hosts.list[0].id;
        match level {
            0 => f.l.open_controllers(ControllerScope::Main, &f.pads),
            1 => {
                f.l.open_host_settings(pc, &f.hosts.list[0]);
                open_remapping(&mut f);
            }
            _ => {
                f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
                open_remapping(&mut f);
            }
        }
        f.settle();
        assert!(!shows(&f, "Left stick X") && !shows(&f, "Right stick Y"));
        let original = f.l.controller_mapping.clone();
        press_control(&mut f, Point::Button(0));
        assert_eq!(f.l.controller_mapping, original);
        assert!(f.l.edit_maps.is_empty());
        assert!(shows(&f, "Choose what A / South sends."));
        press_control(&mut f, Point::Button(3));
        let flag = BUTTON_MAP[3];
        if level == 0 {
            let mut expected = original;
            expected.buttons[0] = Some(flag);
            assert_eq!(f.l.controller_mapping, expected);
            assert!(f.l.edit_maps.is_empty());
        } else {
            assert_eq!(f.l.controller_mapping, original);
            assert_eq!(remap(&f, 0), Some(Target::To(flag.into())));
            assert_eq!(remap(&f, 3), None);
        }
        assert!(shows(&f, "Y / North"));
        press_control(&mut f, Point::Trigger(0));
        press_control(&mut f, Point::Trigger(1));
        let merged =
            f.l.edit_layers()
                .resolve(KEY, Some(&f.l.controller_mapping));
        assert_eq!(merged.axes, [1, 2, 3, 4, 6, 6]);
        assert_eq!(merged.buttons[0], Some(flag));
        assert!(shows(&f, "Right trigger → Left trigger"));
    }
}

#[test]
fn a_short_screen_names_the_assignment_in_the_pads_own_labels() {
    for (brand, from, to) in [
        (PadBrand::Xbox, "A / South", "Y / North"),
        (PadBrand::Nintendo, "B", "X"),
        (PadBrand::PlayStation, "×", "△"),
    ] {
        let (mut f, _) = with_paddles();
        f.size = vec2(1280.0, 720.0);
        f.pads.pads[0].brand = brand;
        f.l.open_controllers(ControllerScope::Main, &f.pads);
        f.settle();
        press_control(&mut f, Point::Button(0));
        assert!(shows(&f, &format!("Choose what {from} sends.")));
        press_control(&mut f, Point::Button(3));
        assert!(shows(&f, &format!("{from} → {to}")));
        assert_eq!(f.l.controller_mapping.buttons[0], Some(BUTTON_MAP[3]));
    }
}

#[test]
fn a_stick_shows_just_its_own_axes_and_back_cancels_the_first_press() {
    let (mut f, _) = with_paddles();
    f.l.open_controllers(ControllerScope::Main, &f.pads);
    f.settle();
    let original = f.l.controller_mapping.clone();
    press_control(&mut f, Point::Button(7));
    assert!(shows(&f, "Left stick X") && shows(&f, "Left stick Y"));
    assert!(!shows(&f, "Right stick Y"));
    f.press(egui::Key::Escape);
    assert_eq!(f.l.screen, Screen::Controllers);
    assert_eq!(f.l.controller_mapping, original);
    assert!(!shows(&f, "Left stick X"));
    press_control(&mut f, Point::Button(7));
    click_value(&mut f, "Left stick Y", "Left stick Y");
    click_last(&mut f, "Right stick X (inverted)");
    f.settle();
    assert_eq!(f.l.controller_mapping.axes, [1, -3, 3, 4, 5, 6]);
    assert_eq!(f.l.controller_mapping.buttons, original.buttons);
}

#[test]
fn keyboard_can_choose_a_named_control_and_changing_models_discards_an_unfinished_edit() {
    let (mut f, _) = with_paddles();
    f.l.open_controllers(ControllerScope::Main, &f.pads);
    f.settle();
    f.ctx.memory_mut(|m| m.request_focus(Point::Button(2).id()));
    f.frame(Vec::new());
    assert!(f.ctx.memory(|m| m.has_focus(Point::Button(2).id())));
    f.press(egui::Key::Enter);
    assert!(shows(&f, "Choose what X / West sends."));
    f.l.edit_controller("other".into(), "Other".into(), None);
    f.settle();
    press_control(&mut f, Point::Button(0));
    assert!(f.l.controller_mapping.buttons.iter().all(Option::is_none));
    assert!(shows(&f, "Choose what A / South sends."));
}

#[test]
fn an_axis_is_remapped_for_a_game() {
    let (mut f, _) = with_paddles();
    let pc = f.hosts.list[0].id;
    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    f.settle();
    open_remapping(&mut f);
    press_control(&mut f, Point::Trigger(0));
    click_value(&mut f, "Left trigger", "Left trigger");
    click_last(&mut f, "Right trigger");
    f.settle();
    let layer = &f.l.edit_maps[KEY];
    assert_eq!((layer.axis(4), layer.axis(5)), (Some(6), None));
}

#[test]
fn back_from_the_remaps_leads_to_the_games_settings_and_on_to_where_they_came_from() {
    let (mut f, _) = with_paddles();
    let pc = f.hosts.list[0].id;
    f.l.go(Screen::Apps(pc));
    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    f.settle();
    open_remapping(&mut f);
    let commands = f.press(egui::Key::Escape);
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::SaveControllerMapping))
    );
    assert_eq!(
        f.l.controller_scope
            .save_command()
            .map(|c| matches!(c, Command::SaveAppSettings(id) if id == pc)),
        Some(true),
        "saved with the game, not as the main mapping"
    );
    assert_eq!(f.l.screen, Screen::AppSettings(pc));
    f.settle();
    f.press(egui::Key::Escape);
    assert_eq!(f.l.screen, Screen::Apps(pc));

    // Settings opened over the remaps is the main ones, and the main mapping is what they edit.
    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    f.settle();
    open_remapping(&mut f);
    f.l.open_settings();
    assert_eq!(f.l.screen, Screen::Settings);
    let pads = f.pads.clone();
    f.l.open_controllers(ControllerScope::Main, &pads);
    assert_eq!(f.l.controller_mapping, f.pads.mappings[KEY]);
    f.settle();
    assert!(shows(&f, "Connect as"));
}

/// The item with the focus, by the text beside or in it.
fn focus_in(f: &Frames, label: &str) -> bool {
    let focused = f.ctx.memory(|m| m.focused());
    let Some(focused) = focused.and_then(|id| f.ctx.read_response(id)) else {
        return false;
    };
    let labels = f.placed.iter().filter(|(t, ..)| t == label);
    labels
        .map(|p| p.1)
        .any(|at| focused.rect.contains(at.center()))
}

/// Opened with a click, and with the focus still elsewhere on the page.
#[test]
fn back_from_the_remaps_focuses_the_row_that_opened_them() {
    for size in [
        vec2(1280.0, 4000.0),
        vec2(740.0, 4000.0),
        vec2(420.0, 4000.0),
    ] {
        let (mut f, _) = with_paddles();
        f.size = size;
        let pc = f.hosts.list[0].id;
        f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
        f.settle();
        open_remapping(&mut f);
        assert_eq!(f.l.screen, Screen::Controllers);
        f.press(egui::Key::Escape);
        f.settle();
        assert_eq!(f.l.screen, Screen::AppSettings(pc));
        assert!(focus_in(&f, "Button remapping"), "{size}: {:?}", f.drawn);
    }
}

#[test]
fn a_game_under_a_pc_with_remaps_does_not_say_it_uses_the_main_settings() {
    let (mut f, _) = with_paddles();
    let pc = f.hosts.list[0].id;
    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    f.settle();
    assert!(shows(&f, "Using main settings"), "{:?}", f.drawn);
    let mut maps = crate::controller_layers::ScopeMaps::new();
    maps.entry(KEY.into())
        .or_default()
        .set_button(PADDLE1, Some(Target::To(0)));
    f.hosts.list[0].record.save_pc_maps(maps);
    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    f.settle();
    assert!(shows(&f, "Using defaults"), "{:?}", f.drawn);
    // A profile sits under the PC: the remaps of the game opened before are none of its.
    f.l.go(Screen::ProfileSettings(1));
    f.settle();
    assert!(!shows(&f, "Using defaults"), "{:?}", f.drawn);
}

#[test]
fn a_paddle_pressed_on_another_controller_shows_that_one() {
    const OTHER: &str = "usb:045e:0b12";
    let (mut f, kishi) = with_paddles();
    let held = Arc::new(AtomicU32::new(0));
    let read = held.clone();
    f.pads.pads.push(PadEntry {
        id: 1,
        index: 1,
        key: OTHER.into(),
        name: "Elite".into(),
        brand: PadBrand::Xbox,
        read_raw: Some(Arc::new(move || (read.load(Ordering::Relaxed), [0; 6]))),
    });
    let pc = f.hosts.list[0].id;
    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    f.settle();
    open_remapping(&mut f);
    assert_eq!(f.l.controller_key, KEY);
    held.store(1 << PADDLE2, Ordering::Relaxed);
    let commands = f.frame(Vec::new());
    let chosen = commands.into_iter().find_map(|c| match c {
        Command::EditController { key, name } => Some((key, name)),
        _ => None,
    });
    assert_eq!(chosen, Some((OTHER.to_owned(), "Elite".to_owned())));
    f.l.edit_controller(OTHER.into(), "Elite".into(), None);
    f.settle();
    assert!(focus_in_row(&f, "Paddle 2"));
    // One press switches once, and the first controller switches back.
    assert!(
        !f.frame(Vec::new())
            .iter()
            .any(|c| matches!(c, Command::EditController { .. }))
    );
    kishi.store(1 << PADDLE1, Ordering::Relaxed);
    let commands = f.frame(Vec::new());
    assert!(
        commands
            .iter()
            .any(|c| matches!(c, Command::EditController { key, .. } if key == KEY))
    );
}

#[test]
fn reset_mapping_clears_only_this_scope() {
    let (mut f, _) = with_paddles();
    let pc = f.hosts.list[0].id;
    let mut maps = crate::controller_layers::ScopeMaps::new();
    maps.entry(KEY.into())
        .or_default()
        .set_button(PADDLE1, Some(Target::To(0)));
    f.hosts.list[0].record.save_pc_maps(maps.clone());
    f.hosts.list[0]
        .record
        .save_game_maps("game-one", 7, maps.clone());
    f.l.open_app_settings(pc, &f.hosts.list[0], game_one());
    f.settle();
    open_remapping(&mut f);
    let more = at_id(&f, "controller-more").center();
    f.click_at(more, egui::PointerButton::Primary);
    f.settle();
    click_last(&mut f, "Reset mapping");
    f.settle();
    assert!(f.l.edit_maps.is_empty());
    assert_eq!(f.l.inherited_maps, maps);
    assert_eq!(f.l.controller_mapping, f.pads.mappings[KEY]);
}

/// Whether the focus is in the row of `label`.
fn focus_in_row(f: &Frames, label: &str) -> bool {
    let at = f.placed.iter().rfind(|(t, ..)| t == label).unwrap().1;
    f.ctx
        .memory(|m| m.focused())
        .and_then(|id| f.ctx.read_response(id))
        .is_some_and(|r| in_row(f, at, r.rect))
}

/// In the main settings, a PC's and a game's.
#[test]
fn a_pressed_paddle_finds_its_row() {
    for scope in 0..3 {
        let (mut f, held) = with_paddles();
        let pc = f.hosts.list[0].id;
        match scope {
            0 => {
                let pads = f.pads.clone();
                f.l.go(Screen::Settings);
                f.l.open_controllers(ControllerScope::Main, &pads);
            }
            1 => f.l.open_host_settings(pc, &f.hosts.list[0]),
            _ => f.l.open_app_settings(pc, &f.hosts.list[0], game_one()),
        }
        f.settle();
        // Held while the page opens is no press on it.
        held.store(1 << PADDLE1, Ordering::Relaxed);
        if scope > 0 {
            open_remapping(&mut f);
        } else {
            f.l.controller_held.clear();
            f.settle();
        }
        assert!(shows(&f, "Press a control on the picture to change it."));
        let focused = focus_in_row;
        assert!(!focused(&f, "Paddle 1"), "scope {scope}");
        held.store(0, Ordering::Relaxed);
        f.settle();
        held.store(1 << PADDLE2, Ordering::Relaxed);
        f.settle();
        assert!(focused(&f, "Paddle 2"), "scope {scope}");
        // A is no button to find: it opens what has the focus.
        held.store(1, Ordering::Relaxed);
        f.settle();
        assert!(focused(&f, "Paddle 2"), "scope {scope}");
    }
}

#[test]
#[ignore = "writes PNGs; set NIGHTJAR_SHOTS"]
fn controller_picture_screenshots() {
    use crate::config::{Language, Theme};
    use crate::theme;
    let Some(dir) = std::env::var_os("NIGHTJAR_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    for (name, width, height, brand, theme, lang) in [
        (
            "night-xbox",
            1280,
            800,
            PadBrand::Xbox,
            Theme::Dark,
            Language::English,
        ),
        (
            "day-playstation-de",
            1280,
            720,
            PadBrand::PlayStation,
            Theme::Light,
            Language::German,
        ),
        (
            "oled-nintendo-ja",
            3840,
            2160,
            PadBrand::Nintendo,
            Theme::Oled,
            Language::Japanese,
        ),
        (
            "narrow-steam",
            420,
            860,
            PadBrand::Xbox,
            Theme::Dark,
            Language::English,
        ),
    ] {
        let (mut f, _) = with_paddles();
        f.size = vec2(width as f32, height as f32);
        f.l.settings.theme = theme;
        f.l.settings.high_contrast = width == 420;
        f.l.settings.language = lang;
        if lang == Language::Japanese
            && let Some(path) = std::env::var_os("NIGHTJAR_SHOTS_JA_FONT")
        {
            let font = egui::FontData::from_owned(std::fs::read(path).unwrap());
            f.ctx
                .data_mut(|d| d.insert_temp(theme::fonts_key(), crate::strings::Lang::Ja));
            f.ctx.set_fonts(theme::definitions(theme::SystemFonts {
                regular: Some(font.clone()),
                semibold: Some(font),
                ..Default::default()
            }));
        }
        f.pads.pads[0].brand = brand;
        if width == 420 {
            f.pads.pads[0].name = "Steam Deck".into();
        }
        f.l.open_controllers(ControllerScope::Main, &f.pads);
        f.settle();
        press_control(&mut f, Point::Button(0));
        f.shoot(&dir, name);
    }
}

#[test]
fn a_paddle_cannot_move_focus_until_the_controller_test_releases_the_pad() {
    let (mut f, held) = with_paddles();
    let pads = f.pads.clone();
    f.l.go(Screen::Settings);
    f.l.open_controllers(ControllerScope::Main, &pads);
    f.settle();
    f.l.controller_test.start();
    f.l.controller_test.finish();
    held.store(1 << PADDLE1, Ordering::Relaxed);
    f.frame(Vec::new());
    assert!(f.l.controllers_captured());
    assert!(!focus_in_row(&f, "Paddle 1"));
    held.store(0, Ordering::Relaxed);
    f.settle();
    assert!(!f.l.controllers_captured());
    held.store(1 << PADDLE1, Ordering::Relaxed);
    f.settle();
    assert!(focus_in_row(&f, "Paddle 1"));
}
