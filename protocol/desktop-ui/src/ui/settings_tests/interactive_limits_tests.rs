//! The interactive settings where something is missing: a preview that is off, a language whose words
//! stand in rows, a TV without the wheel, a controller that reaches games as another one. Up and Down
//! never lose the focus or pass a control by, and nothing changes before the player means it to.

use super::interactive_tests::{DESK, PHONE, TV, choose, click, opened, rect};
use super::*;
use crate::config::Language;
use crate::pads_view::PadBrand;
use crate::ui::controller_studio::Part;

fn focus(f: &Frames) -> Option<egui::Id> {
    f.ctx.memory(|m| m.focused())
}

fn focus_on(f: &mut Frames, id: egui::Id) {
    f.ctx.memory_mut(|m| m.request_focus(id));
    f.settle();
    assert_eq!(focus(f), Some(id), "it takes the focus");
}

// ---- The way through the controller's page ----

/// With the vibration or the gyro off there is nothing to try: its button takes no focus, so the way
/// goes from the part right to its row and back.
#[test]
fn up_and_down_pass_a_preview_that_is_off() {
    for size in [DESK, PHONE, TV] {
        for (part, label) in [
            (Part::Vibration, "Vibration"),
            (Part::Motion, "Motion controls"),
        ] {
            let s = Settings {
                rumble_feel: nightjar_policy::rumble::RumbleFeel::Off,
                controller_motion: false,
                ..Settings::default()
            };
            let (mut f, _raw) = opened(s, PadBrand::PlayStation, size, "Controller");
            choose(&mut f, part);
            let is_part = |id| Part::ALL.iter().any(|p| id == egui::Id::unique(p.key()));
            let on_row = |f: &Frames, id| {
                let at = rect(f, id);
                !is_part(id)
                    && f.placed.iter().any(|(t, name, _)| {
                        t == label && at.top() < name.bottom() + 120.0 && at.bottom() > name.top()
                    })
            };
            focus_on(&mut f, egui::Id::unique(part.key()));
            // Two parts can lie on the way; the preview is no step of its own.
            let mut steps = 0;
            let row = loop {
                f.press(Key::ArrowDown);
                let at = focus(&f)
                    .unwrap_or_else(|| panic!("{size} {part:?}: Down {steps} loses the focus"));
                if on_row(&f, at) {
                    break at;
                }
                steps += 1;
                assert!(
                    is_part(at) && steps < 3,
                    "{size} {part:?}: Down leads to {:?}, not to {label}",
                    rect(&f, at)
                );
            };
            f.press(Key::ArrowUp);
            let at = focus(&f).unwrap_or_else(|| panic!("{size} {part:?}: Up loses the focus"));
            assert!(
                at != row && rect(&f, at).top() < rect(&f, row).top(),
                "{size} {part:?}: Up stays on {:?}",
                rect(&f, at)
            );
        }
    }
}

// ---- The handles of the dead zones ----

fn held(f: &mut Frames, at: Pos2, pressed: bool) {
    f.frame(vec![egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }]);
}

fn moved(f: &mut Frames, at: Pos2) {
    f.frame(vec![egui::Event::PointerMoved(at)]);
    f.frame(Vec::new());
}

/// A handle is larger than its mark for the finger. A press beside the mark holds it there: the value
/// goes along with the pointer's way, not to the pointer's place.
#[test]
fn a_dead_zone_changes_only_with_a_drag_and_by_as_much() {
    let slant = std::f32::consts::FRAC_1_SQRT_2;
    let dial = egui::Id::unique("controller-dial");
    let trigger = egui::Id::unique(("controller-trigger", 0));
    type Value = fn(&Settings) -> u32;
    let handles: [(Part, egui::Id, Vec2, Value); 3] = [
        (Part::Sticks, dial.with("inner"), vec2(-slant, slant), |s| {
            s.deadzone
        }),
        (Part::Sticks, dial.with("outer"), vec2(-slant, slant), |s| {
            s.stick_outer_deadzone
        }),
        (Part::Triggers, trigger.with("mark"), vec2(1.0, 0.0), |s| {
            s.trigger_deadzone
        }),
    ];
    for (part, id, along, value) in handles {
        for start in [0, 6] {
            let s = Settings {
                deadzone: start,
                stick_outer_deadzone: start,
                trigger_deadzone: start,
                ..Settings::default()
            };
            let (mut f, _raw) = opened(s, PadBrand::Xbox, DESK, "Controller");
            choose(&mut f, part);
            // One percent, in points: of the dial's radius, or of the trigger's bar.
            let percent = if part == Part::Triggers {
                rect(&f, trigger).width() / 100.0
            } else {
                rect(&f, dial).width() / 200.0
            };
            let mark = rect(&f, id).center();
            for beside in [
                Vec2::ZERO,
                along * 14.0,
                along * -14.0,
                along.rot90() * 14.0,
            ] {
                let grip = mark + beside;
                moved(&mut f, grip);
                held(&mut f, grip, true);
                // Longer than any click, with a finger's tremble.
                for n in 0..24 {
                    moved(&mut f, grip + along * (n % 3) as f32);
                }
                assert_eq!(value(&f.l.settings), start, "{part:?} held at {beside:?}");
                held(&mut f, grip, false);
                f.settle();
                assert_eq!(value(&f.l.settings), start, "{part:?} let go at {beside:?}");

                held(&mut f, grip, true);
                moved(&mut f, grip + along * 10.0 * percent);
                assert_eq!(
                    value(&f.l.settings),
                    start + 10,
                    "{part:?} dragged from {beside:?}"
                );
                // Past the start of its scale it stays there.
                moved(&mut f, grip - along * 30.0 * percent);
                assert_eq!(value(&f.l.settings), 0, "{part:?}");
                moved(&mut f, grip);
                assert_eq!(value(&f.l.settings), start, "{part:?} and back");
                held(&mut f, grip, false);
                f.settle();
                assert_eq!(value(&f.l.settings), start, "{part:?} let go there");
            }
        }
    }
}

// ---- Presets ----

fn applied(size: Vec2) -> (Frames, Settings) {
    let mut f = opened(Settings::default(), PadBrand::Xbox, size, "Video").0;
    let start = f.l.settings.clone();
    click_text(&mut f, "Battery saver");
    click_text(&mut f, "Apply");
    assert!(shows(&f, "Undo") && f.l.settings != start);
    (f, start)
}

/// Looking at another preset takes nothing away: closed again, Undo still leads back.
#[test]
fn undo_outlasts_a_look_at_another_preset() {
    for size in [DESK, PHONE] {
        for escape in [false, true] {
            let (mut f, start) = applied(size);
            let saver = f.l.settings.clone();
            click_text(&mut f, "Smooth TV");
            assert!(shows(&f, "Apply") && !shows(&f, "Undo"), "{size}");
            if escape {
                f.press(Key::Escape);
            } else {
                click_text(&mut f, "Cancel");
            }
            assert_eq!(f.l.settings, saver, "{size}: nothing was applied");
            assert!(
                shows(&f, "Undo") && !shows(&f, "Apply"),
                "{size}: {:?}",
                f.drawn
            );
            click_text(&mut f, "Undo");
            assert_eq!(f.l.settings, start, "{size}");
        }
        // The one applied last is the one Undo takes back.
        let (mut f, _) = applied(size);
        let saver = f.l.settings.clone();
        click_text(&mut f, "Smooth TV");
        click_text(&mut f, "Apply");
        assert_ne!(f.l.settings, saver);
        click_text(&mut f, "Undo");
        assert_eq!(f.l.settings, saver, "{size}");
    }
}

/// A comparison left open is gone with its section: Back does there what it always does.
#[test]
fn back_closes_no_comparison_that_is_out_of_sight() {
    let back_from = |size: Vec2, compared: bool, elsewhere: fn(&mut Frames)| {
        let mut f = opened(Settings::default(), PadBrand::Xbox, size, "Video").0;
        if compared {
            click_text(&mut f, "Smooth TV");
            assert!(shows(&f, "Apply"));
        }
        elsewhere(&mut f);
        assert!(!shows(&f, "Apply"), "{:?}", f.drawn);
        assert_eq!(f.l.settings_view.presets.draft, None, "{size}");
        f.press(Key::Escape);
        let view = &f.l.settings_view;
        (
            f.l.screen,
            view.page_open,
            view.section,
            view.query.clone(),
            view.customized_only,
        )
    };
    let ways: [fn(&mut Frames); 3] = [
        |f| {
            f.l.open_settings_section("Audio");
            f.settle();
        },
        |f| {
            f.l.settings_view.query = "vibration".into();
            f.settle();
        },
        |f| {
            f.l.settings_view.set_customized_only(true);
            f.settle();
        },
    ];
    for size in [DESK, PHONE, TV] {
        for (n, elsewhere) in ways.into_iter().enumerate() {
            assert_eq!(
                back_from(size, true, elsewhere),
                back_from(size, false, elsewhere),
                "{size}: way {n}"
            );
        }
    }
}

// ---- A TV without the wheel ----

/// The webOS app has no wheel: nothing offers to fill one or says that a hold opens it, whatever another
/// device saved. An Apple TV has it.
#[test]
fn a_webos_tv_shows_no_wheel() {
    let s = Settings {
        gamepad_radial_wheel: true,
        ..Settings::default()
    };
    let (mut f, _raw) = opened(s, PadBrand::Xbox, TV, "Controller");
    choose(&mut f, Part::Shortcuts);
    let place = egui::Id::unique(("wheel-place", 0));
    assert!(f.ctx.read_response(place).is_some(), "an Apple TV's");

    f.l.apple_tv = false;
    f.settle();
    f.settle();
    assert!(!setting_keys(&f).contains(&"radial_wheel_slots"));
    assert!(f.ctx.read_response(place).is_none(), "{:?}", f.drawn);
    assert!(
        !f.drawn.iter().any(|t| t.contains("Radial wheel")),
        "{:?}",
        f.drawn
    );
    assert!(f.l.settings.gamepad_radial_wheel, "the choice is kept");
}

// ---- The pacing line in rows ----

/// German has no room for the stops side by side on a phone. Upright, Up and Down go through every stop
/// in its order, whichever is chosen, and on to "Show details" and the rows around.
#[test]
fn up_and_down_go_through_every_stop_of_an_upright_line() {
    // Apple's displays have a stop less, which leaves the others room on the wider phone.
    let narrow = vec2(340.0, PHONE.y);
    for (size, section, id, count) in [
        (PHONE, "Quick settings", "simple-smoothness", 4),
        (
            narrow,
            "Display & image",
            "frame-pacing",
            FramePacing::ALL.len(),
        ),
    ] {
        for chosen in 0..count {
            let s = Settings {
                language: Language::German,
                ..Settings::default()
            };
            let (mut f, _raw) = opened(s, PadBrand::Xbox, size, section);
            open_folds(&mut f);
            let stop = |n: usize| egui::Id::unique((id, n));
            click(&mut f, stop(chosen));
            let stops: Vec<egui::Id> = (0..count).map(stop).collect();
            let tops: Vec<f32> = stops.iter().map(|id| rect(&f, *id).top()).collect();
            assert!(tops.is_sorted_by(|a, b| a < b), "{section} stands upright");
            let what = format!("{section}, stop {chosen} chosen");

            // Down, from the row over the line to the one under it.
            focus_on(&mut f, stop(0));
            f.press(Key::ArrowUp);
            let above = focus(&f).expect("something over the line");
            assert!(!stops.contains(&above), "{what}: Up leaves the line");
            let way = |f: &mut Frames, key| {
                let mut way = Vec::new();
                for _ in 0..count + 2 {
                    f.press(key);
                    let at = focus(f).unwrap_or_else(|| panic!("{what}: {key:?} loses the focus"));
                    if way.last() == Some(&at) || (!way.is_empty() && !stops.contains(&at)) {
                        way.push(at);
                        break;
                    }
                    if stops.contains(&at) {
                        way.push(at);
                    }
                }
                let after = way.pop().expect("a way");
                assert!(!stops.contains(&after), "{what}: {key:?} leaves the line");
                (way, after)
            };
            let (down, under) = way(&mut f, Key::ArrowDown);
            assert_eq!(down, stops, "{what}: Down");
            assert!(rect(&f, under).top() > tops[count - 1]);
            let (up, over) = way(&mut f, Key::ArrowUp);
            let back: Vec<egui::Id> = stops.iter().rev().copied().collect();
            assert_eq!(up, back, "{what}: Up from {:?}", rect(&f, under));
            assert!(rect(&f, over).top() < tops[0]);

            // And from the row after it, past "Show details" or not.
            focus_on(&mut f, under);
            f.press(Key::ArrowDown);
            let (up, _) = way(&mut f, Key::ArrowUp);
            assert_eq!(up, back, "{what}: Up from the next row");
        }
    }
}

// ---- What the game sees ----

/// Left on Automatic, a controller set to connect as a Nintendo one reaches the game as that, and the
/// buttons are named as there.
#[test]
fn automatic_follows_the_kind_the_controller_connects_as() {
    use crate::gamepad_types::{CTYPE_NINTENDO, CTYPE_PS, CTYPE_UNKNOWN, CTYPE_XBOX, Mapping};
    // A text that is no control has its words as its value.
    let says = |f: &Frames, words: &str| {
        let nodes = &f.access.as_ref().expect("AccessKit is on").nodes;
        nodes.iter().any(|(_, node)| node.value() == Some(words))
    };
    for (brand, connect_as, south) in [
        (PadBrand::Xbox, CTYPE_UNKNOWN, "A, Game: A"),
        (PadBrand::Xbox, CTYPE_PS, "A, Game: ×"),
        (PadBrand::Xbox, CTYPE_NINTENDO, "A, Game: B"),
        (PadBrand::PlayStation, CTYPE_NINTENDO, "×, Game: B"),
        (PadBrand::PlayStation, CTYPE_XBOX, "×, Game: A"),
        (PadBrand::Nintendo, CTYPE_UNKNOWN, "B, Game: B"),
        (PadBrand::Nintendo, CTYPE_XBOX, "B, Game: A"),
    ] {
        let (mut f, _raw) = opened(Settings::default(), brand, DESK, "Controller");
        let mapping = Mapping {
            connect_as,
            ..Mapping::default()
        };
        f.pads.mappings.insert("pad".into(), mapping);
        choose(&mut f, Part::Buttons);
        assert!(
            says(&f, south),
            "{brand:?} as {connect_as}: {south} is not said"
        );
        // A model chosen for every controller comes first.
        f.l.settings.emulated_controller = "playstation".into();
        f.settle();
        let first = south.split(',').next().expect("a name");
        assert!(says(&f, &format!("{first}, Game: ×")));
    }
}
