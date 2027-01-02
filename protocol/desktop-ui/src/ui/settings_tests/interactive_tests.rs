//! The pages with something to try on them, through whole frames of the launcher: the controller whose
//! parts bring up their rows, the presets that compare before they apply, the pacing line and the mouse
//! pad. Each by a pointer, and by the keys a controller and a remote send.

use super::*;
use crate::pads_view::{PadBrand, PadEntry};
use crate::ui::controller_studio::Part;
use std::sync::Mutex;

pub(super) type Raw = Arc<Mutex<(u32, [i16; 6])>>;

pub(super) const DESK: Vec2 = vec2(1280.0, 1800.0);
pub(super) const PHONE: Vec2 = vec2(412.0, 2700.0);
pub(super) const TV: Vec2 = vec2(1920.0, 1080.0);

/// The main settings with one controller, open on `section`, read out for a screen reader.
pub(super) fn opened(
    s: Settings,
    brand: PadBrand,
    size: Vec2,
    section: &'static str,
) -> (Frames, Raw) {
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = size;
    f.l.settings = s;
    if size == TV {
        (f.l.tv, f.l.apple_tv) = (true, true);
        f.l.input_source = crate::input_source::InputSource::Remote;
    }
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
    f.ctx.enable_accesskit();
    f.l.go(Screen::Settings);
    f.settle();
    f.l.open_settings_section(section);
    f.settle();
    (f, raw)
}

fn controller(brand: PadBrand) -> (Frames, Raw) {
    opened(Settings::default(), brand, DESK, "Controller")
}

pub(super) fn rect(f: &Frames, id: egui::Id) -> Rect {
    f.ctx
        .read_response(id)
        .unwrap_or_else(|| panic!("{id:?} is not drawn"))
        .rect
}

pub(super) fn click(f: &mut Frames, id: egui::Id) -> Vec<Command> {
    let at = rect(f, id).center();
    f.click_at(at, egui::PointerButton::Primary)
}

pub(super) fn choose(f: &mut Frames, part: Part) {
    click(f, egui::Id::unique(part.key()));
    assert_eq!(f.l.settings_view.studio.part, part);
}

pub(super) fn node<'f>(f: &'f Frames, name: &str) -> Option<&'f egui::accesskit::Node> {
    let nodes = &f.access.as_ref().expect("AccessKit is on").nodes;
    nodes
        .iter()
        .map(|(_, node)| node)
        .find(|node| node.label() == Some(name))
}

/// A controller of a brand that has the part.
fn brand_with(part: Part) -> PadBrand {
    match part {
        Part::Triggers | Part::Paddles => PadBrand::Xbox,
        _ => PadBrand::PlayStation,
    }
}

#[test]
fn a_part_brings_its_rows_up_and_every_other_row_stays_below() {
    let mut every: Option<Vec<&str>> = None;
    for part in Part::ALL {
        let (mut f, _raw) = controller(brand_with(part));
        open_folds(&mut f);
        choose(&mut f, part);
        let drawn: Vec<&str> = f.l.settings_view.drawn.iter().map(|(id, _)| *id).collect();
        let own: Vec<&str> = drawn
            .iter()
            .copied()
            .take_while(|id| part.rows().contains(id))
            .collect();
        assert!(!own.is_empty(), "{part:?}: {drawn:?}");
        for id in part.rows() {
            assert_eq!(
                drawn.contains(id),
                own.contains(id),
                "{part:?}: {id} belongs to the rows on top: {drawn:?}"
            );
        }
        // A row can hold several controls, one after another.
        let mut same = drawn.clone();
        same.dedup();
        let once = same.len();
        same.sort_unstable();
        same.dedup();
        assert_eq!(
            same.len(),
            once,
            "{part:?}: a row is there twice: {drawn:?}"
        );
        let every = every.get_or_insert_with(|| same.clone());
        assert_eq!(&same, every, "{part:?} adds and hides nothing");
    }
}

#[test]
fn a_press_on_the_picture_chooses_what_was_pressed() {
    let (mut f, _raw) = controller(PadBrand::Xbox);
    let at = |f: &Frames, name: &str| {
        let found = f.placed.iter().find(|(t, ..)| t == name);
        found
            .unwrap_or_else(|| panic!("{name}: {:?}", f.drawn))
            .1
            .center()
    };
    // Y stands two steps of 11.5 units over A, 56 units right of the middle.
    let (y, a) = (at(&f, "Y"), at(&f, "A"));
    let unit = (a.y - y.y) / 23.0;
    let from_buttons =
        |x: f32, y: f32| a.lerp(pos2(a.x, a.y - 23.0 * unit), 0.5) + vec2(x, y) * unit;
    for (spot, part) in [
        (y, Part::Buttons),
        (from_buttons(-116.0, -38.0), Part::Triggers),
        (from_buttons(4.0, -26.0), Part::Buttons),
        (from_buttons(-26.0, 18.0), Part::Sticks),
        (from_buttons(-56.0, -2.0), Part::Shortcuts),
    ] {
        choose(&mut f, Part::Vibration);
        f.click_at(spot, egui::PointerButton::Primary);
        assert_eq!(f.l.settings_view.studio.part, part, "{spot:?}");
    }
    assert_eq!(f.l.settings_view.studio.stick, 1, "the right stick's dial");
}

#[test]
fn a_screen_reader_hears_each_part_with_its_value() {
    let s = Settings {
        deadzone: 12,
        trigger_deadzone: 7,
        gamepad_radial_wheel: true,
        ..Settings::default()
    };
    let (mut f, _raw) = opened(s, PadBrand::PlayStation, DESK, "Controller");
    for (name, chosen) in [
        ("Triggers, 7%", false),
        ("Sticks, 12%", true),
        ("Shortcuts, Radial wheel · Options", false),
        ("Buttons, Automatic", false),
        ("Vibration, Standard", false),
    ] {
        let node = node(&f, name).unwrap_or_else(|| panic!("no {name}"));
        assert_eq!(node.role(), egui::Role::Tab, "{name}");
        assert_eq!(node.toggled(), Some(chosen.into()), "{name}");
    }
    choose(&mut f, Part::Motion);
    let sticks = node(&f, "Sticks, 12%").expect("the button");
    assert_eq!(sticks.toggled(), Some(false.into()));
}

/// Everything a page draws for the focus is large enough, and inside the window.
fn assert_targets(f: &Frames, keys: &[&str], least: f32) {
    for key in keys {
        let at = rect(f, egui::Id::unique(*key));
        assert!(
            at.height() >= least - 0.5 && at.width() >= least - 0.5,
            "{key}: {at:?} is smaller than {least}"
        );
        assert!(at.left() >= 0.0 && at.right() <= f.size.x, "{key}: {at:?}");
    }
}

#[test]
fn arrows_reach_every_part_its_preview_and_its_rows_on_every_device() {
    for size in [DESK, PHONE, TV] {
        let (mut f, _raw) = opened(
            Settings::default(),
            PadBrand::PlayStation,
            size,
            "Controller",
        );
        let parts: Vec<Part> = Part::ALL
            .into_iter()
            .filter(|p| *p != Part::Paddles)
            .collect();
        let keys: Vec<&str> = parts.iter().map(|p| p.key()).collect();
        assert_targets(&f, &keys, if size == TV { 72.0 } else { 48.0 });
        let first = egui::Id::unique(Part::Sticks.key());
        f.ctx.memory_mut(|m| m.request_focus(first));
        f.settle();
        // Breadth first, from the part the page starts on.
        let mut seen = vec![Part::Sticks];
        let mut at = 0;
        while at < seen.len() {
            for key in [
                Key::ArrowRight,
                Key::ArrowLeft,
                Key::ArrowDown,
                Key::ArrowUp,
            ] {
                let from = egui::Id::unique(seen[at].key());
                f.ctx.memory_mut(|m| m.request_focus(from));
                f.settle();
                f.press(key);
                let focused = f.ctx.memory(|m| m.focused());
                let next = parts
                    .iter()
                    .find(|p| focused == Some(egui::Id::unique(p.key())));
                if let Some(next) = next
                    && !seen.contains(next)
                {
                    seen.push(*next);
                }
            }
            at += 1;
        }
        assert_eq!(seen.len(), parts.len(), "{size}: {seen:?}");

        // Enter chooses, and the focus stays on the part.
        for part in &parts {
            let id = egui::Id::unique(part.key());
            f.ctx.memory_mut(|m| m.request_focus(id));
            f.settle();
            f.press(Key::Enter);
            assert_eq!(f.l.settings_view.studio.part, *part, "{size}");
            assert_eq!(f.ctx.memory(|m| m.focused()), Some(id), "{size} {part:?}");
        }
    }
}

#[test]
fn down_leads_from_a_part_through_its_preview_to_its_rows_and_back() {
    for size in [DESK, PHONE, TV] {
        for (part, stop) in [
            (Part::Sticks, "controller-dial-curve"),
            (Part::Vibration, "controller-vibration-test"),
            (Part::Motion, "controller-motion-test"),
            (Part::Touchpad, "controller-touchpad-try"),
        ] {
            let (mut f, _raw) = opened(
                Settings::default(),
                PadBrand::PlayStation,
                size,
                "Controller",
            );
            choose(&mut f, part);
            let from = egui::Id::unique(part.key());
            f.ctx.memory_mut(|m| m.request_focus(from));
            f.settle();
            let mut stops = Vec::new();
            for _ in 0..4 {
                f.press(Key::ArrowDown);
                stops.push(f.l.focused_key.clone().unwrap_or_default());
                if stops.last().is_some_and(|key| key == stop) {
                    break;
                }
            }
            assert!(
                stops.last().is_some_and(|key| key == stop),
                "{size} {part:?}: {stops:?}"
            );
            let preview = f.ctx.memory(|m| m.focused()).expect("the preview");
            let shown = rect(&f, preview);
            assert!(
                shown.top() >= 0.0 && shown.bottom() <= size.y,
                "{size} {part:?}: {shown:?} is in sight"
            );
            f.press(Key::ArrowDown);
            f.settle();
            let row = f.ctx.memory(|m| m.focused()).expect("a row");
            let label = match part {
                Part::Sticks => "Stick dead zone",
                Part::Vibration => "Vibration",
                Part::Motion => "Motion controls",
                _ => "Controller touchpad as mouse",
            };
            let at = rect(&f, row);
            assert!(
                f.placed.iter().any(|(t, name, _)| t == label
                    && at.top() < name.bottom() + 120.0
                    && at.bottom() > name.top()),
                "{size} {part:?}: {at:?} is the part's first row: {:?}",
                f.drawn
            );
            // And back up, through the preview.
            f.ctx.memory_mut(|m| m.request_focus(preview));
            f.settle();
            for _ in 0..4 {
                f.press(Key::ArrowUp);
                if f.ctx.memory(|m| m.focused()) == Some(from) {
                    break;
                }
            }
            let at = f.ctx.memory(|m| m.focused());
            assert_eq!(at, Some(from), "{size} {part:?}: Up leads back to the part");
        }
    }
}

/// Just over 9 % off its middle, as SDL reports a stick.
const DRIFT: [i16; 6] = [2960, 0, 0, 0, 0, 0];

#[test]
fn a_stick_that_rests_off_its_middle_gets_a_dead_zone_in_one_press() {
    let s = Settings {
        deadzone: 5,
        ..Settings::default()
    };
    let (mut f, raw) = opened(s, PadBrand::Xbox, DESK, "Controller");
    f.time += 2.0;
    f.settle();
    let suggested = |f: &Frames| f.drawn.iter().find(|t| t.starts_with("Suggested")).cloned();
    assert_eq!(suggested(&f), None, "a stick in its middle needs nothing");
    raw.lock().unwrap().1 = DRIFT;
    f.settle();
    assert_eq!(suggested(&f), None, "not while it might be moving");
    f.time += 1.5;
    f.settle();
    let button = suggested(&f).expect("the suggestion");
    assert_eq!(button, "Suggested · 12%");
    click_text(&mut f, &button);
    assert_eq!(f.l.settings.deadzone, 12);
    assert_eq!(
        f.l.settings.stick_outer_deadzone,
        Settings::default().stick_outer_deadzone
    );
    f.time += 1.5;
    f.settle();
    assert_eq!(suggested(&f), None, "covered now");
    // The row's own Reset goes back to the default.
    click_value(&mut f, "Stick dead zone", "Reset");
    assert_eq!(f.l.settings.deadzone, Settings::default().deadzone);
}

#[test]
fn the_suggestion_on_a_pcs_page_is_the_pcs_own() {
    let (mut f, raw) = controller(PadBrand::Xbox);
    let main = f.l.settings.deadzone;
    let id = f.hosts.list[0].id;
    f.l.open_host_settings(id, &f.hosts.list[0]);
    in_section(&mut f, "Controller");
    f.l.settings_view.page_open = true;
    raw.lock().unwrap().1 = DRIFT;
    f.settle();
    f.time += 1.5;
    f.settle();
    click_text(&mut f, "Suggested · 12%");
    assert_eq!(f.l.edit_settings.deadzone, 12);
    assert!(f.l.edit_overrides.has(&["deadzone"]));
    assert!(!f.l.edit_overrides.has(&["trigger_deadzone"]));
    assert_eq!(f.l.settings.deadzone, main, "the main settings keep theirs");
}

#[test]
fn a_search_finds_the_rows_of_every_part_whichever_is_chosen() {
    let found = |chosen: Part, query: &str| {
        let (mut f, _raw) = controller(brand_with(chosen));
        choose(&mut f, chosen);
        f.l.settings_view.query = query.into();
        f.settle();
        assert!(
            !shows(&f, "Test controller"),
            "a search has rows only: {:?}",
            f.drawn
        );
        setting_keys(&f)
    };
    for (query, key) in [
        ("stick dead zone", "deadzone"),
        ("trigger dead zone", "trigger_deadzone"),
        ("vibration", "rumble_feel"),
        ("gyro", "gyro_button"),
        ("radial wheel", "gamepad_radial_wheel"),
        ("nintendo", "swap_face_buttons"),
        ("touchpad", "gamepad_touchpad_as_mouse"),
    ] {
        let once = found(Part::Sticks, query);
        assert!(once.contains(&key), "{query}: {once:?}");
        for part in Part::ALL {
            assert_eq!(found(part, query), once, "{query} with {part:?} chosen");
        }
    }
}

/// What another setting makes useless keeps its value in its part, greyed out, and leads to the one to
/// turn on; without a value of its own it waits for the search, as in the other sections. While no
/// controller reaches the PC the rows that need one are gone, as before, and their values kept.
#[test]
fn rows_without_use_stay_in_their_part_with_the_way_to_turn_them_on() {
    let s = Settings {
        gamepad_radial_wheel: false,
        gamepad_radial_wheel_button: nightjar_policy::radial_wheel::HoldButton::Guide,
        radial_wheel_slots: "keyboard".into(),
        deadzone: 7,
        trigger_deadzone: 6,
        rumble_feel: nightjar_policy::rumble::RumbleFeel::Strong,
        ..Settings::default()
    };
    let (mut f, _raw) = opened(s.clone(), PadBrand::Xbox, DESK, "Controller");
    let layer = egui::Id::unique((
        "settings-layer",
        f.l.screen,
        f.l.editing_app.as_ref().map(|app| app.id),
    ));
    choose(&mut f, Part::Shortcuts);
    for key in ["gamepad_radial_wheel_button", "radial_wheel_slots"] {
        assert!(setting_keys(&f).contains(&key), "{key}: {:?}", f.drawn);
        let parent = f.ctx.read_response(layer.with(("parent", key)));
        assert!(parent.is_some(), "{key} links to the wheel's switch");
    }
    assert!(shows(&f, "Turn on the radial wheel."), "{:?}", f.drawn);
    assert!(
        !shows(&f, "Suggested for Windows"),
        "no wheel to fill while it is off: {:?}",
        f.drawn
    );
    f.l.settings.gamepad_radial_wheel = true;
    f.settle();
    assert!(shows(&f, "Suggested for Windows"), "{:?}", f.drawn);

    f.l.settings.controllers = false;
    f.settle();
    for key in ["gamepad_radial_wheel_button", "radial_wheel_slots"] {
        assert!(setting_keys(&f).contains(&key), "{key}: {:?}", f.drawn);
        let parent = f.ctx.read_response(layer.with(("parent", key)));
        assert!(parent.is_some(), "{key} links to Controllers");
    }
    for (part, key) in [
        (Part::Sticks, "deadzone"),
        (Part::Triggers, "trigger_deadzone"),
        (Part::Vibration, "rumble_feel"),
    ] {
        f.l.settings.controllers = false;
        choose(&mut f, part);
        f.settle();
        assert!(!setting_keys(&f).contains(&key), "{part:?}: {:?}", f.drawn);
        assert!(
            shows(&f, "Not used without Controllers") && !shows(&f, "Suggested for Windows"),
            "{part:?}: {:?}",
            f.drawn
        );
        f.l.settings.controllers = true;
        f.settle();
        assert_eq!(setting_keys(&f).first(), Some(&key), "{part:?} is back");
    }
    let kept = &f.l.settings;
    assert_eq!((kept.deadzone, kept.trigger_deadzone), (7, 6));
    assert_eq!(kept.radial_wheel_slots, "keyboard");
}

#[test]
fn a_place_of_the_wheel_is_filled_on_the_page_itself() {
    let s = Settings {
        gamepad_radial_wheel: true,
        ..Settings::default()
    };
    let (mut f, _raw) = opened(s, PadBrand::Xbox, DESK, "Controller");
    choose(&mut f, Part::Shortcuts);
    let before = nightjar_policy::wheel_slots::Wheel::parse(&f.l.settings.radial_wheel_slots);
    for (index, name) in [(2, "Right"), (4, "Bottom"), (0, "Top")] {
        click(&mut f, egui::Id::unique(("wheel-place", index)));
        assert_eq!(f.l.settings_view.studio.place, index);
        assert_eq!(
            f.l.focused_key.as_deref(),
            Some("wheel-place-runs"),
            "what it runs comes next"
        );
        assert!(shows(&f, name), "{name}: {:?}", f.drawn);
        let nodes = &f.access.as_ref().expect("AccessKit is on").nodes;
        assert!(
            nodes.iter().any(|(_, n)| n
                .label()
                .is_some_and(|l| l.starts_with(&format!("{name}, ")))),
            "{name} is read with what it runs"
        );
    }
    // On the way round with the arrow keys the list beside the wheel follows.
    let place = |index: usize| egui::Id::unique(("wheel-place", index));
    f.ctx.memory_mut(|m| m.request_focus(place(6)));
    f.settle();
    assert_eq!(f.l.settings_view.studio.place, 6);
    click(&mut f, place(1));
    assert_eq!(f.l.settings_view.studio.place, 1, "a press wins");

    click_text(&mut f, "Suggested for Windows");
    let windows = nightjar_policy::wheel_slots::Wheel::windows();
    assert_eq!(f.l.settings.radial_wheel_slots, windows.encode());
    assert_ne!(before.encode(), windows.encode());
    f.settle();
    click_last(&mut f, "Reset");
    let after = nightjar_policy::wheel_slots::Wheel::parse(&f.l.settings.radial_wheel_slots);
    assert_eq!(after, Default::default());
}

#[test]
fn the_vibration_test_asks_the_controller_in_the_hand() {
    let (mut f, _raw) = controller(PadBrand::Xbox);
    choose(&mut f, Part::Vibration);
    let button = egui::Id::unique("controller-vibration-preview").with("test");
    let asked = |commands: &[Command]| {
        commands.iter().any(
            |c| matches!(c, Command::TestControllerRumble { pad_key: Some(key) } if key == "pad"),
        )
    };
    assert!(asked(&click(&mut f, button)));
    f.l.settings.rumble_feel = nightjar_policy::rumble::RumbleFeel::Off;
    f.settle();
    assert!(!asked(&click(&mut f, button)), "Off sends none");
}

// ---- Presets ----

fn video(size: Vec2) -> Frames {
    opened(Settings::default(), PadBrand::Xbox, size, "Video").0
}

/// The words of the comparison under the cards, a line each.
fn compared(f: &Frames) -> Vec<String> {
    let nodes = &f.access.as_ref().expect("AccessKit is on").nodes;
    let mut lines: Vec<(f64, String)> = nodes
        .iter()
        .filter(|(_, n)| n.role() == egui::Role::Label)
        .filter_map(|(_, n)| {
            let words = n.label().or(n.value())?;
            Some((n.bounds()?.y0, words.to_owned()))
        })
        .filter(|(_, l)| {
            [
                "Resolution: ",
                "Frame rate: ",
                "Bitrate: ",
                "Frame pacing: ",
                "V-Sync: ",
                "Variable refresh rate: ",
                "Fractional V-Sync: ",
            ]
            .iter()
            .any(|name| l.starts_with(name))
        })
        .collect();
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    lines.into_iter().map(|(_, line)| line).collect()
}

#[test]
fn a_preset_compares_first_applies_on_apply_and_undo_brings_all_of_it_back() {
    let mut f = video(DESK);
    f.l.settings = Settings {
        width: 1920,
        height: 1080,
        fps: 90,
        bitrate_kbps: 33_000,
        frame_pacing: FramePacing::Smoothness,
        fractional_vsync: false,
        codec: CodecPreference::Hevc,
        ..Settings::default()
    };
    f.settle();
    let start = f.l.settings.clone();
    click_text(&mut f, "Battery saver");
    let lines = compared(&f);
    assert!(
        lines.iter().any(|l| l == "Frame rate: 90 fps → 30 fps")
            && lines
                .iter()
                .any(|l| l.starts_with("Resolution: 1920 × 1080 → "))
            && lines.iter().any(|l| l.starts_with("Bitrate: "))
            && lines
                .iter()
                .any(|l| l.ends_with("→ Balanced with a frame rate limit")),
        "{lines:?}"
    );
    assert_eq!(f.l.settings, start, "nothing changed yet");
    assert!(!shows(&f, "Applied"));
    // Another card compares that one instead; the marked one closes it.
    click_text(&mut f, "Smooth TV");
    assert!(
        compared(&f)
            .iter()
            .any(|l| l.starts_with("Frame rate: 90 fps → "))
    );
    let commands = click_text(&mut f, "Apply");
    assert!(commands.iter().any(|c| matches!(c, Command::SaveSettings)));
    assert_eq!((f.l.settings.width, f.l.settings.fps), (0, 0));
    assert_eq!(f.l.settings.codec, CodecPreference::Hevc);
    assert!(shows(&f, "Applied") && shows(&f, "Undo") && compared(&f).is_empty());
    let commands = click_text(&mut f, "Undo");
    assert!(commands.iter().any(|c| matches!(c, Command::SaveSettings)));
    assert_eq!(
        f.l.settings, start,
        "every value is back, Fractional V-Sync too"
    );
    assert!(!shows(&f, "Applied") && !shows(&f, "Undo"));
}

#[test]
fn undo_goes_with_a_later_change_or_with_the_page() {
    let applied = |f: &mut Frames| {
        click_text(f, "Battery saver");
        click_text(f, "Apply");
        assert!(shows(f, "Undo"));
    };
    let mut f = video(DESK);
    applied(&mut f);
    f.l.settings.codec = CodecPreference::Hevc;
    f.settle();
    assert!(shows(&f, "Undo"), "the codec is not the preset's");
    f.l.settings.fps = 60;
    f.settle();
    assert!(!shows(&f, "Undo"), "it would take the new choice away");

    let mut f = video(DESK);
    applied(&mut f);
    in_section(&mut f, "Audio");
    in_section(&mut f, "Video");
    assert!(
        !shows(&f, "Undo") && f.l.settings.fps == 30,
        "it stays applied"
    );
    click_text(&mut f, "Smooth TV");
    in_section(&mut f, "Audio");
    in_section(&mut f, "Video");
    assert!(!shows(&f, "Apply"), "nor does a comparison wait");
}

#[test]
fn a_preset_is_two_presses_on_a_remote_and_back_only_closes_the_comparison() {
    for size in [DESK, PHONE, TV] {
        let mut f = video(size);
        let id = egui::Id::unique("preset-smooth-tv");
        let keys = ["preset-native", "preset-smooth-tv", "preset-wifi-away"];
        assert_targets(&f, &keys, if size == TV { 72.0 } else { 48.0 });
        f.l.input_source = crate::input_source::InputSource::Remote;
        f.ctx.memory_mut(|m| m.request_focus(id));
        f.settle();
        f.press(Key::Enter);
        let apply = egui::Id::unique("settings-preset-apply");
        assert_eq!(f.ctx.memory(|m| m.focused()), Some(apply), "{size}");
        let at = rect(&f, apply);
        assert!(at.top() >= 0.0 && at.bottom() <= size.y, "{size}: {at:?}");
        if size == TV {
            assert!(at.height() >= 72.0);
        }
        let said = node(&f, "Apply: Smooth TV").expect("what it applies");
        assert!(said.description().is_some_and(|d| d.contains(" → ")));
        f.press(Key::Escape);
        assert_eq!(f.l.screen, Screen::Settings, "{size}: still on the page");
        assert!(!shows(&f, "Apply"), "{size}");
        assert_eq!(f.ctx.memory(|m| m.focused()), Some(id), "{size}");
        assert_eq!(f.l.settings, Settings::default());
        f.press(Key::Enter);
        f.press(Key::Enter);
        assert_eq!(f.l.settings.frame_pacing, FramePacing::Smoothness, "{size}");
        assert_eq!(f.l.focused_key.as_deref(), Some("preset-undo"), "{size}");
        f.press(Key::Enter);
        assert_eq!(f.l.settings, Settings::default(), "{size}");
        assert_eq!(f.ctx.memory(|m| m.focused()), Some(id), "{size}");
    }
}

// ---- The pacing line ----

#[test]
fn the_pacing_line_runs_from_least_delay_to_smoothest_and_takes_keys() {
    let s = Settings {
        vrr: false,
        ..Settings::default()
    };
    for size in [DESK, PHONE, TV] {
        let (mut f, _raw) = opened(s.clone(), PadBrand::Xbox, size, "Quick settings");
        let stop = |n: usize| egui::Id::unique(("simple-smoothness", n));
        let least = if size == TV { 72.0 } else { 48.0 };
        let mut before = Rect::NOTHING;
        for n in 0..4 {
            let at = rect(&f, stop(n));
            assert!(at.height() >= least && at.width() >= 48.0, "{size}: {at:?}");
            if n > 0 {
                assert!(
                    at.left() >= before.right() - 1.0 || at.top() >= before.bottom() - 1.0,
                    "{size}: in order"
                );
            }
            before = at;
        }
        f.ctx.memory_mut(|m| m.request_focus(stop(0)));
        f.settle();
        for (n, smoothness, pacing) in [
            (1, simple::Smoothness::LowestDelay, FramePacing::Latency),
            (2, simple::Smoothness::Balanced, FramePacing::Balanced),
            (3, simple::Smoothness::Smoothest, FramePacing::Smoothness),
        ] {
            f.press(Key::ArrowRight);
            if f.ctx.memory(|m| m.focused()) != Some(stop(n)) {
                // Upright on a narrow page.
                f.press(Key::ArrowDown);
            }
            assert_eq!(f.ctx.memory(|m| m.focused()), Some(stop(n)), "{size}");
            f.press(Key::Enter);
            assert_eq!(f.l.settings.simple_smoothness, smoothness, "{size}");
            assert_eq!(f.l.settings.frame_pacing, pacing, "{size}");
        }
        assert_eq!(
            marked_stop(&mut f, "Stream smoothness").as_deref(),
            Some("Smoothest"),
            "{size}: a screen reader hears it as chosen"
        );
    }
}

/// Up and Down lead from any stop to the rows around the line and back, though their controls stand at
/// the row's other end.
#[test]
fn up_and_down_pass_no_row_beside_the_pacing_line() {
    let focus = |f: &Frames| f.ctx.memory(|m| m.focused()).expect("a focus");
    let on_row = |f: &Frames, label: &str| {
        let words = f.placed.iter().find(|(t, ..)| t == label);
        let row = words.unwrap_or_else(|| panic!("{label}: {:?}", f.drawn)).1;
        rect(f, focus(f)).y_range().contains(row.center().y)
    };
    for size in [DESK, TV] {
        let (mut f, _raw) = opened(Settings::default(), PadBrand::Xbox, size, "Quick settings");
        let stop = |n: usize| egui::Id::unique(("simple-smoothness", n));
        for n in 0..4 {
            f.ctx.memory_mut(|m| m.request_focus(stop(n)));
            f.settle();
            let mut steps = 0;
            while !on_row(&f, "Bitrate") {
                f.press(Key::ArrowDown);
                f.settle();
                steps += 1;
                assert!(
                    steps < 3,
                    "{size}: stop {n} misses Bitrate: {:?}",
                    rect(&f, focus(&f))
                );
            }
            f.press(Key::ArrowUp);
            f.settle();
            assert_eq!(focus(&f), stop(0), "{size}: back on the chosen stop");
        }

        // Ultra low latency has no picture, so nothing stands between its line and the next row. Apple's
        // displays have Low latency instead (`FramePacing::ALL`), whose "Show details" comes first.
        let least = FramePacing::ALL[0];
        let details = least != FramePacing::Ultra;
        let s = Settings {
            frame_pacing: least,
            ..Settings::default()
        };
        let (mut f, _raw) = opened(s, PadBrand::Xbox, size, "Display & image");
        open_folds(&mut f);
        let chosen = egui::Id::unique(("frame-pacing", 0));
        f.ctx.memory_mut(|m| m.request_focus(chosen));
        f.settle();
        f.press(Key::ArrowDown);
        f.settle();
        if details {
            let at = focus(&f);
            let said = node(&f, "Frame pacing: Show details").and_then(|n| n.bounds());
            let said = said.expect("its details");
            assert!((rect(&f, at).top() - said.y0 as f32).abs() < 1.0, "{size}");
            f.press(Key::ArrowUp);
            assert_eq!(focus(&f), chosen, "{size}: back from the details");
            f.press(Key::ArrowDown);
            f.press(Key::ArrowDown);
        }
        let below = focus(&f);
        assert!(rect(&f, below).top() > rect(&f, chosen).bottom());
        assert!(
            !shows(&f, "V-Sync") || on_row(&f, "V-Sync"),
            "{size}: went to {:?}",
            rect(&f, below)
        );
        f.press(Key::ArrowUp);
        f.settle();
        assert_eq!(focus(&f), chosen, "{size}: and back");
        // From the row above straight onto the line, past its own "Show details".
        f.press(Key::ArrowUp);
        f.settle();
        let above = focus(&f);
        assert!(rect(&f, above).bottom() < rect(&f, chosen).top());
        f.press(Key::ArrowDown);
        f.settle();
        assert_eq!(focus(&f), chosen, "{size}: from {:?}", rect(&f, above));
    }
}

// ---- The mouse pad ----

#[test]
fn the_pad_says_who_has_the_mouse_in_each_kind_of_program() {
    let s = Settings {
        mouse_mode: crate::config::MouseMode::Automatic,
        right_drag_camera: true,
        raw_mouse: false,
        ..Settings::default()
    };
    let (mut f, _raw) = opened(s, PadBrand::Xbox, DESK, "Mouse & keyboard");
    let pad = egui::Id::unique("settings-pointer-pad");
    assert!(
        shows(&f, "Mouse mode: automatic, captured"),
        "a game: {:?}",
        f.drawn
    );
    click_text(&mut f, "Desktop");
    assert!(
        shows(&f, "Mouse mode: automatic, desktop pointer"),
        "{:?}",
        f.drawn
    );
    click_text(&mut f, "Game with a pointer");
    assert!(shows(&f, "Mouse mode: automatic, desktop pointer"));
    let at = rect(&f, pad).center();
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    f.frame(vec![egui::Event::PointerMoved(at)]);
    f.frame(vec![button(true)]);
    f.frame(Vec::new());
    assert!(
        cfg!(target_os = "macos") || shows(&f, "Mouse mode: automatic, captured"),
        "while the right button is held: {:?}",
        f.drawn
    );
    f.frame(vec![button(false)]);
    f.frame(Vec::new());
    assert!(shows(&f, "Mouse mode: automatic, desktop pointer"));
    f.l.settings.mouse_mode = crate::config::MouseMode::Capture;
    f.settle();
    assert!(shows(&f, "Mouse: captured for games"));
    f.l.settings.mouse_mode = crate::config::MouseMode::Absolute;
    f.settle();
    assert!(shows(&f, "Mouse: desktop pointer"));
    // A search has the rows alone.
    f.l.settings_view.query = "mouse mode".into();
    f.settle();
    assert!(f.ctx.read_response(pad).is_none() && shows(&f, "Mouse mode"));
}

#[test]
fn a_phones_pad_names_its_touch_mode_and_an_apple_tv_has_none() {
    let pad = egui::Id::unique("settings-pointer-pad");
    let mut f = Frames::new(record("PC", true, false), Reach::Online);
    f.size = PHONE;
    f.l.ios = true;
    f.l.settings.touch_mode = nightjar_policy::touch_modes::TouchMode::Direct;
    f.l.go(Screen::Settings);
    f.settle();
    f.l.open_settings_section("Mouse & keyboard");
    f.settle();
    let at = rect(&f, pad);
    let badge = f
        .placed
        .iter()
        .any(|(t, r, _)| t == "Touch mode: Direct touch" && at.contains_rect(*r));
    assert!(badge, "{:?}", f.drawn);

    let (f, _raw) = opened(Settings::default(), PadBrand::Xbox, TV, "Mouse & keyboard");
    assert!(f.ctx.read_response(pad).is_none());
}

/// The wheel turns the page until the pad was pressed, and then the document on it.
#[test]
fn the_wheel_scrolls_on_the_pad_only_after_a_press() {
    let (mut f, _raw) = opened(
        Settings::default(),
        PadBrand::Xbox,
        vec2(1280.0, 720.0),
        "Mouse & keyboard",
    );
    open_folds(&mut f);
    let pad = egui::Id::unique("settings-pointer-pad");
    let turn = |f: &mut Frames| {
        let at = rect(f, pad).center();
        f.frame(vec![egui::Event::PointerMoved(at)]);
        f.frame(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(1.0, -60.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        }]);
        f.settle();
    };
    let top = rect(&f, pad).top();
    turn(&mut f);
    assert!(rect(&f, pad).top() < top - 20.0, "the page went along");
    f.l.settings_view.to_top = true;
    f.settle();
    let top = rect(&f, pad).top();
    click(&mut f, pad);
    turn(&mut f);
    assert!((rect(&f, pad).top() - top).abs() < 1.0, "the page stands");
}

// ---- Every language ----

/// The texts of the rows' column that end in "…" because their place is too small.
fn cut(f: &Frames) -> Vec<String> {
    fn texts(shape: &egui::Shape, from: f32, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) if text.galley.elided && text.pos.x > from => {
                out.push(text.galley.text().into());
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, from, out)),
            _ => {}
        }
    }
    // Right of the list of sections, where the window is wide enough for one.
    let from = if f.size == PHONE { 0.0 } else { 320.0 };
    let mut out = Vec::new();
    for clipped in &f.shapes {
        texts(&clipped.shape, from, &mut out);
    }
    out
}

/// The lines of the names on the wheel that leave their place: past its rim, over the middle or into a
/// neighbour. Outside the wheel they would be night's ink on the page.
fn past_its_place(f: &Frames) -> impl Iterator<Item = String> {
    use nightjar_policy::radial_wheel::place_from_vector;
    fn texts(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
        match shape {
            egui::Shape::Text(text) => {
                for row in &text.galley.rows {
                    let at = row.rect().translate(text.pos.to_vec2());
                    out.push((row.text(), at));
                }
            }
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),
            _ => {}
        }
    }
    let place = |n: usize| rect(f, egui::Id::unique(("wheel-place", n)));
    let center = place(0).center().lerp(place(4).center(), 0.5);
    // `radial_wheel::editor`: a place's target is this much of the wheel's radius.
    let radius = place(0).width() / 0.46;
    let mut rows = Vec::new();
    for clipped in &f.shapes {
        texts(&clipped.shape, &mut rows);
    }
    rows.into_iter().filter_map(move |(words, at)| {
        let from_center = (at.center() - center).length();
        if from_center > radius * 1.1 || from_center < radius * 0.3 {
            // Not the wheel's, or the name in its middle.
            return None;
        }
        let corners = [
            at.left_top(),
            at.right_top(),
            at.left_bottom(),
            at.right_bottom(),
        ]
        .map(|corner| corner - center);
        let own = place_from_vector(corners[0].x, corners[0].y);
        let inside = corners.iter().all(|to| {
            (radius * 0.44..=radius).contains(&to.length()) && place_from_vector(to.x, to.y) == own
        });
        (!inside).then(|| format!("{words:?} at {at:?}, the wheel {center:?} {radius}"))
    })
}

/// In all languages, with the values that take the most room: a suggestion beside the curve's button,
/// the wheel under its rows, a comparison under the presets.
fn no_word_is_cut(size: Vec2) {
    use crate::config::Language;
    use nightjar_policy::wheel_slots::Wheel;
    let (mut lost, mut off) = (Vec::new(), Vec::new());
    let mut look = |f: &Frames, what: String| {
        assert_fits(f, &what, false);
        let words = cut(f);
        if !words.is_empty() {
            lost.push(format!("{what}: {words:?}"));
        }
    };
    for language in Language::ALL {
        let s = Settings {
            language,
            deadzone: 5,
            ..Settings::default()
        };
        for brand in [PadBrand::Xbox, PadBrand::PlayStation] {
            let (mut f, raw) = opened(s.clone(), brand, size, "Controller");
            raw.lock().unwrap().1 = [2900, -1000, 0, 0, 0, 0];
            f.settle();
            for part in Part::ALL {
                f.l.settings_view.studio.part = part;
                f.settle();
                look(&f, format!("{language:?} {size} {brand:?} {part:?}"));
            }
            f.l.settings.gamepad_radial_wheel = true;
            f.l.settings_view.studio.part = Part::Shortcuts;
            for wheel in [Wheel::default(), Wheel::windows()] {
                f.l.settings.radial_wheel_slots = wheel.encode();
                f.settle();
                // The chosen place's name is bold, and so wider.
                for place in 0..8 {
                    f.l.settings_view.studio.place = place;
                    f.frame(Vec::new());
                    let what = format!("{language:?} {size} the wheel, place {place}");
                    look(&f, what.clone());
                    off.extend(past_its_place(&f).map(|words| format!("{what}: {words}")));
                }
            }
        }
        for section in ["Quick settings", "Mouse & keyboard", "Display & image"] {
            let (mut f, _raw) = opened(s.clone(), PadBrand::Xbox, size, section);
            f.l.settings_view.presets.draft = Some(PresetCard::Shared(Preset::BatterySaver));
            f.settle();
            look(&f, format!("{language:?} {size} {section}"));
        }
    }
    assert!(lost.is_empty() && off.is_empty(), "{lost:#?} {off:#?}");
}

#[test]
fn no_language_loses_a_word_on_a_desktop() {
    no_word_is_cut(DESK);
}

#[test]
fn no_language_loses_a_word_on_a_phone() {
    no_word_is_cut(PHONE);
}

#[test]
fn no_language_loses_a_word_on_a_tv() {
    no_word_is_cut(TV);
}

#[test]
fn player_buttons_name_the_controller_and_focus_never_moves_the_list() {
    let (mut f, _) = controller(PadBrand::Xbox);
    for id in 2..=3 {
        let mut next = f.pads.pads[0].clone();
        (next.id, next.index, next.name) = (id, id as u8 - 1, format!("Controller {id}"));
        f.pads.pads.push(next);
    }
    let line = crate::ui::players::line_id;
    f.settle();
    let before = rect(&f, line(2));
    for at in [1, 2] {
        f.ctx.memory_mut(|m| m.request_focus(line(at)));
        for _ in 0..4 {
            f.settle();
        }
        let nodes = &f.access.as_ref().unwrap().nodes;
        let button = &nodes
            .iter()
            .find(|(id, _)| *id == line(at).accesskit_id())
            .unwrap()
            .1;
        assert_eq!(
            button.label(),
            Some(format!("Player {}: Controller {}", at + 1, at + 1).as_str())
        );
        assert_eq!(button.description(), Some("Make Player 1"));
        assert_eq!(rect(&f, line(2)), before);
        assert!(nodes.iter().any(|(_, n)| {
            n.value()
                .or(n.label())
                .is_some_and(|s| s.contains("rumbles briefly"))
        }));
    }
}

#[test]
fn guest_players_are_hidden_and_a_live_order_overrides_global_settings() {
    let (mut f, _) = controller(PadBrand::Xbox);
    let mut pad = f.pads.pads[0].clone();
    (pad.id, pad.index) = (2, 1);
    f.pads.pads.push(pad);
    let second = crate::ui::players::line_id(1);
    f.settle();
    assert!(f.ctx.read_response(second).is_some());
    f.pads.stream_players = Some(Vec::new());
    f.settle();
    assert!(f.ctx.read_response(second).is_none());
    f.l.settings.multi_controller = false;
    f.pads.stream_players = Some(f.pads.player_rows());
    f.settle();
    assert!(f.ctx.read_response(second).is_some());
}
