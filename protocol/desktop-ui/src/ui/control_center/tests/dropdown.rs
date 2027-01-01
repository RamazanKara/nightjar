//! Opened from the round button over the stream, everything stands at that button: on every screen, wherever
//! the player dragged it, in every language.

use super::layout::{check, none, screens};
use super::look::painted;
use super::*;
use crate::strings::Lang;
use crate::ui::stream_hud::FloatingOrbState;

/// Where the button may rest: its usual place, half way down, the corners and the middle of an edge.
const PLACES: [(f32, f32); 8] = [
    (1.0, 0.18),
    (0.0, 0.18),
    (1.0, 0.5),
    (0.0, 0.5),
    (1.0, 1.0),
    (0.0, 1.0),
    (0.5, 0.0),
    (0.5, 1.0),
];

/// The button at `at` in the window of `demo`.
fn button(demo: &Demo, (norm_x, norm_y): (f32, f32)) -> Rect {
    let window = Rect::from_min_size(egui::Pos2::ZERO, demo.size);
    let orb = FloatingOrbState {
        norm_x,
        norm_y,
        ..Default::default()
    };
    orb.rect_in(demo.safe.inset_rect(window))
}

/// The screens whose menu stands at the round button: a TV has no button, and a phone keeps its own places.
fn windows() -> impl Iterator<Item = (&'static str, Demo)> {
    let all = screens().into_iter();
    all.filter(|(_, demo)| !matches!(demo.form, FormFactor::Tv | FormFactor::Phone))
}

#[test]
fn every_page_fits_at_the_button_in_every_language() {
    let mut flaws = Vec::new();
    for lang in Lang::all() {
        for at in PLACES {
            for (name, demo) in windows() {
                let ctx = context();
                let mut demo = demo.full(lang);
                demo.vitals.battery = Some(76);
                let button = button(&demo, at);
                demo.state.drop_from(button);
                for view in ["row", "tune", "question"] {
                    demo.asked = (view == "question").then_some(Page::ConfirmDisconnect);
                    let to = if view == "tune" { View::Tune } else { View::Row };
                    demo.state.go(&ctx, to);
                    let shapes = demo.settle(&ctx);
                    let name = format!("{name} {lang:?} {at:?} {view}");
                    check(&mut flaws, &name, &ctx, &demo, &shapes);
                }
            }
        }
    }
    none(flaws);
}

#[test]
fn what_a_stream_in_trouble_adds_stands_under_the_menu() {
    let mut flaws = Vec::new();
    for at in PLACES {
        for (name, demo) in windows() {
            let ctx = context();
            let mut demo = demo.full(Lang::De);
            demo.vitals = Vitals {
                health: Health::Poor,
                battery: Some(9),
                pad_battery: Some(100),
                can_ease: true,
            };
            demo.notice = Some("The controller’s battery is low.");
            let button = button(&demo, at);
            demo.state.drop_from(button);
            let shapes = demo.settle(&ctx);
            let name = format!("{name} {at:?} notice");
            check(&mut flaws, &name, &ctx, &demo, &shapes);
        }
    }
    none(flaws);
}

/// From page to page the menu keeps its corner at the button, and never covers the button.
#[test]
fn every_page_keeps_its_corner_at_the_button() {
    for at in PLACES {
        for (name, mut demo) in windows() {
            let ctx = context();
            let button = button(&demo, at);
            demo.state.drop_from(button);
            let mut corners = Vec::new();
            for view in [View::Row, View::Tune, View::More, View::Module] {
                demo.state.go(&ctx, view);
                demo.settle(&ctx);
                let menu = surfaces(&ctx)[0];
                let name = format!("{name} {at:?} {view:?}: {menu:?} at {button:?}");
                assert!(!menu.intersects(button), "{name}");
                let window = Rect::from_min_size(egui::Pos2::ZERO, demo.size);
                assert!(window.contains_rect(menu), "{name}");
                let leftward = button.center().x > window.center().x + demo.safe.left / 2.0 + 1.0;
                corners.push(if leftward { menu.right() } else { menu.left() });
            }
            assert!(
                corners.iter().all(|x| (x - corners[0]).abs() <= 1.0),
                "{name} {at:?}: {corners:?}"
            );
        }
    }
}

/// From a low page to a high one the menu grows down from the button, in steps: its top stays.
#[test]
fn the_menu_grows_down_from_the_button() {
    let ctx = context();
    let mut demo = Demo::new().full(Lang::De);
    demo.size = vec2(1920.0, 1080.0);
    let button = button(&demo, (1.0, 0.18));
    demo.state.drop_from(button);
    let settled = |demo: &mut Demo, module: Module| {
        demo.on(&ctx, module);
        demo.settle(&ctx);
        demo.settle(&ctx);
        surfaces(&ctx)[0]
    };
    let picture = settled(&mut demo, Module::Picture);
    let clips = settled(&mut demo, Module::Clips);
    assert!(picture.bottom() - clips.bottom() > 60.0, "{clips} {picture}");
    demo.on(&ctx, Module::Picture);
    let mut last = clips.bottom();
    for step in 0..15 {
        let (now, _) = painted(&demo.frame(&ctx, Vec::new()));
        assert!((now.top() - clips.top()).abs() < 1.0, "step {step}: {now}");
        assert!(now.bottom() >= last - 1.0, "step {step}: {now} after {last}");
        assert!(step > 1 || now.bottom() < picture.bottom() - 1.0, "step {step}: {now}");
        last = now.bottom();
    }
    assert!((last - picture.bottom()).abs() < 1.0, "{last} {picture}");
}

/// A shortcut or a controller opens the row low in the window as before, also after the button did.
#[test]
fn opened_in_another_way_it_stands_in_its_usual_place() {
    let ctx = context();
    let mut demo = Demo::new();
    demo.settle(&ctx);
    let usual = surfaces(&ctx);
    demo.state.closed();
    let button = button(&demo, (1.0, 0.18));
    demo.state.drop_from(button);
    demo.settle(&ctx);
    assert!(demo.state.dropped());
    let menu = surfaces(&ctx)[0];
    // On whole points, eight under the button.
    let corner = pos2(button.right(), button.bottom() + 8.0);
    assert!((menu.right_top() - corner).length() <= 1.0, "{menu:?}");
    demo.state.closed();
    assert!(!demo.state.dropped());
    demo.settle(&ctx);
    assert_eq!(surfaces(&ctx), usual);
}

/// A phone, held either way, has every page where it always is, whoever opened it.
#[test]
fn a_phone_keeps_its_usual_places() {
    let mut phones = 0;
    for (name, mut demo) in screens() {
        if demo.form != FormFactor::Phone {
            continue;
        }
        phones += 1;
        for view in [View::Row, View::Tune, View::More, View::Module] {
            let opened = |demo: &mut Demo, by: Option<Rect>| {
                let ctx = context();
                demo.state.closed();
                if let Some(button) = by {
                    demo.state.drop_from(button);
                }
                demo.state.go(&ctx, view);
                demo.settle(&ctx);
                assert!(!demo.state.dropped(), "{name} {view:?}");
                surfaces(&ctx)
            };
            let usual = opened(&mut demo, None);
            let button = button(&demo, (1.0, 0.18));
            assert_eq!(opened(&mut demo, Some(button)), usual, "{name} {view:?}");
        }
    }
    assert!(phones >= 3);
}

/// The button stays where it is under the open menu, and a press on it goes back to the stream.
#[test]
fn a_press_on_the_button_closes_the_menu() {
    let ctx = context();
    let mut demo = Demo::new();
    let button = button(&demo, (1.0, 0.18));
    demo.state.drop_from(button);
    demo.settle(&ctx);
    let mut left = false;
    for events in click(button.center()) {
        demo.frame(&ctx, events);
        left |= demo.shown.scrim_clicked;
    }
    assert!(left);
}
