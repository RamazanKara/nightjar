//! Where everything stands on every screen and in every language: inside the window, large enough to hit,
//! nothing over anything else and no name cut.

use super::*;
use crate::strings::Lang;
use crate::ui::safe_area::{Duo, SafeAreaInsets};

/// The screens it is laid out for, in points.
fn screens() -> Vec<(&'static str, Demo)> {
    let of = |w: f32, h: f32, form| {
        let mut demo = Demo::new();
        (demo.size, demo.form) = (vec2(w, h), form);
        demo.available.home_screen = matches!(form, FormFactor::Phone | FormFactor::Handheld);
        demo
    };
    let mut phone = of(393.0, 852.0, FormFactor::Phone);
    phone.safe = SafeAreaInsets {
        top: 59.0,
        bottom: 34.0,
        ..SafeAreaInsets::ZERO
    };
    let mut on_side = of(852.0, 393.0, FormFactor::Phone);
    on_side.safe = SafeAreaInsets {
        left: 59.0,
        right: 59.0,
        bottom: 21.0,
        ..SafeAreaInsets::ZERO
    };
    vec![
        ("desktop", of(1920.0, 1080.0, FormFactor::Desktop)),
        ("handheld", of(1280.0, 800.0, FormFactor::Desktop)),
        ("ultrawide", of(3440.0, 900.0, FormFactor::Desktop)),
        ("compact", of(720.0, 480.0, FormFactor::Desktop)),
        ("tv", Demo::tv()),
        ("tablet", of(1180.0, 820.0, FormFactor::Handheld)),
        ("tablet-upright", of(820.0, 1180.0, FormFactor::Handheld)),
        ("phone", phone),
        ("phone-on-side", on_side),
        ("small-phone", of(360.0, 640.0, FormFactor::Phone)),
        ("duo", of(951.0, 669.0, FormFactor::Handheld)),
        ("duo-upright", of(669.0, 951.0, FormFactor::Handheld)),
        ("duo-closed", of(466.0, 678.0, FormFactor::Phone)),
    ]
}

/// Every text, whether it was cut or broken inside a word, and where it stands.
fn words(shapes: &[egui::epaint::ClippedShape]) -> Vec<(String, bool, Rect)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, bool, Rect)>) {
        match shape {
            egui::Shape::Vec(list) => list.iter().for_each(|shape| walk(shape, out)),
            egui::Shape::Text(t) if !t.galley.text().is_empty() => {
                let at = t.visual_bounding_rect();
                let whole = !t.galley.elided && !broken(&t.galley);
                out.push((t.galley.text().to_owned(), !whole, at));
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    shapes.iter().for_each(|c| walk(&c.shape, &mut out));
    out
}

/// Whether a line of `galley` ends inside a word. Han, kana and hangul break between any two signs.
fn broken(galley: &egui::Galley) -> bool {
    let inside = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() && c < '\u{2e80}');
    galley.rows.windows(2).any(|two| {
        let (last, first) = (two[0].glyphs.last(), two[1].glyphs.first());
        !two[0].ends_with_newline && inside(last.map(|g| g.chr)) && inside(first.map(|g| g.chr))
    })
}

/// The least a target measures there.
fn target(demo: &Demo) -> f32 {
    if demo.form == FormFactor::Tv {
        72.0
    } else {
        48.0
    }
}

/// What is wrong with the frame that `demo` drew as `shapes`, for `flaws`.
fn check(
    flaws: &mut Vec<String>,
    name: &str,
    ctx: &Context,
    demo: &Demo,
    shapes: &[egui::epaint::ClippedShape],
) {
    let mut must = |holds: bool, flaw: &dyn Fn() -> String| {
        if !holds {
            flaws.push(format!("{name}: {}", flaw()));
        }
    };
    let window = Rect::from_min_size(egui::Pos2::ZERO, demo.size);
    let safe = demo.safe;
    let clear = Rect::from_min_max(
        window.min + vec2(safe.left, safe.top),
        window.max - vec2(safe.right, safe.bottom),
    );
    let clear = if demo.form == FormFactor::Tv {
        // A TV may cut five in a hundred of its picture's edge.
        window.shrink2(vec2(48.0, 27.0))
    } else {
        clear.shrink(12.0 - 0.5)
    };
    let surfaces = surfaces(ctx);
    assert!(!surfaces.is_empty());
    for (n, one) in surfaces.iter().enumerate() {
        must(
            clear.expand(0.5).contains_rect(*one)
                || window.contains_rect(*one) && safe != SafeAreaInsets::ZERO && {
                    clear.expand(12.0).contains_rect(*one)
                },
            &|| format!("the surface {one:?} leaves {clear:?}"),
        );
        for other in &surfaces[n + 1..] {
            must(!one.shrink(0.5).intersects(*other), &|| {
                format!("{one:?} {other:?}")
            });
        }
    }
    let targets = targets(ctx);
    let least = target(demo) - 0.5;
    for (n, (id, rect)) in targets.iter().enumerate() {
        must(rect.width() >= least && rect.height() >= least, &|| {
            format!("{id:?} is only {:?}", rect.size())
        });
        must(
            surfaces.iter().any(|s| s.expand(0.5).contains_rect(*rect)),
            &|| format!("{id:?} at {rect:?} is on no surface"),
        );
        for (other, at) in &targets[n + 1..] {
            must(!rect.shrink(0.5).intersects(at.shrink(0.5)), &|| {
                format!("{id:?} {rect:?} lies over {other:?} {at:?}")
            });
        }
    }
    for (text, cut, at) in words(shapes) {
        must(!cut, &|| format!("{text:?} is cut"));
        must(
            surfaces.iter().any(|s| s.expand(1.0).contains_rect(at)),
            &|| format!("{text:?} at {at:?} is on no surface"),
        );
    }
}

/// Fails with all the `flaws` there are, not only the first.
fn none(flaws: Vec<String>) {
    assert!(
        flaws.is_empty(),
        "{} flaws:\n{}",
        flaws.len(),
        flaws.join("\n")
    );
}

/// The row with every tile it can have, in every language.
#[test]
fn the_row_fits_every_screen_in_every_language() {
    let mut flaws = Vec::new();
    for lang in Lang::all() {
        let ctx = context();
        for (name, demo) in screens() {
            let mut demo = demo.full(lang);
            demo.vitals.battery = Some(76);
            let shapes = demo.settle(&ctx);
            let name = format!("{name} {lang:?}");
            check(&mut flaws, &name, &ctx, &demo, &shapes);
            // What always stays, wherever the row is short of room.
            for id in [
                stream_menu::MUTE_AUDIO,
                "close",
                stream_menu::PICTURE,
                stream_menu::MORE,
                "disconnect",
                "quit_game",
            ] {
                assert!(ctx.read_response(item_id(id)).is_some(), "{name}: no {id}");
            }
            // Where a strip has no room for it (an upright iPad, longer words) it is under More.
            if name.ends_with(" En") && !name.starts_with("tablet-upright") {
                assert_eq!(
                    ctx.read_response(item_id("home_screen")).is_some(),
                    demo.available.home_screen,
                    "{name}"
                );
            }
        }
    }
    none(flaws);
}

/// What a stream in trouble and split screen add over it.
#[test]
fn what_stands_over_the_row_fits_too() {
    let mut flaws = Vec::new();
    for lang in Lang::all() {
        let ctx = context();
        for (name, demo) in screens() {
            let mut demo = demo.full(lang);
            demo.vitals = Vitals {
                health: Health::Poor,
                battery: Some(9),
                can_ease: true,
            };
            let shapes = demo.settle(&ctx);
            check(
                &mut flaws,
                &format!("{name} {lang:?} poor"),
                &ctx,
                &demo,
                &shapes,
            );
            demo.notice = Some("The controller’s battery is low.");
            if demo.form != FormFactor::Phone {
                demo.available.split_screen = true;
                show_side(&mut demo, Side::First);
            }
            let shapes = demo.settle(&ctx);
            check(
                &mut flaws,
                &format!("{name} {lang:?} notice"),
                &ctx,
                &demo,
                &shapes,
            );
        }
    }
    none(flaws);
}

#[test]
fn the_tuning_line_fits_every_screen_in_every_language() {
    let mut flaws = Vec::new();
    for lang in Lang::all() {
        let ctx = context();
        for (name, demo) in screens() {
            let mut demo = demo.full(lang);
            demo.state.go(&ctx, View::Tune);
            for setting in 0..3 {
                demo.state.setting = setting;
                ctx.memory_mut(|m| m.request_focus(Id::unique("control-center-done")));
                let shapes = demo.settle(&ctx);
                check(
                    &mut flaws,
                    &format!("{name} {lang:?} {setting}"),
                    &ctx,
                    &demo,
                    &shapes,
                );
            }
        }
    }
    none(flaws);
}

                Page::ConfirmSettings,
#[test]
fn the_questions_fit_every_screen_in_every_language() {
    let mut flaws = Vec::new();
    for lang in Lang::all() {
        let ctx = context();
        for (name, demo) in screens() {
            let mut demo = demo.full(lang);
            for page in [
                Page::ConfirmDisconnect,
                Page::Confirm(HostExit::QuitApp),
                Page::ConfirmUpdateHost {
                    version: "8.2.0".into(),
                },
            ] {
                demo.asked = Some(page);
                let shapes = demo.settle(&ctx);
                check(
                    &mut flaws,
                    &format!("{name} {lang:?}"),
                    &ctx,
                    &demo,
                    &shapes,
                );
            }
        }
    }
    none(flaws);
}

/// More holds every module, three to a row, on every screen.
#[test]
fn more_fits_every_screen_in_every_language() {
    let mut flaws = Vec::new();
    for lang in Lang::all() {
        let ctx = context();
        for (name, demo) in screens() {
            let mut demo = demo.full(lang);
            demo.available.split_screen = true;
            demo.state.go(&ctx, View::More);
            let shapes = demo.settle(&ctx);
            let name = format!("{name} {lang:?} more");
            let cut = words(&shapes).into_iter().filter(|(_, cut, _)| *cut);
            flaws.extend(cut.map(|(text, ..)| format!("{name}: {text:?} is cut")));
            let least = target(&demo) - 0.5;
            for tab in demo_modules(&demo) {
                let tile = rect_of(&ctx, tab_id(tab));
                assert!(tile.width() >= least && tile.height() >= least, "{name}");
            }
            for id in [back_id(), item_id("close")] {
                let way = rect_of(&ctx, id);
                assert!(way.width() >= least && way.height() >= least, "{name}");
            }
        }
    }
    none(flaws);
}

/// Return to stream is in the middle of the window wherever the row is one strip, whatever else is on it.
#[test]
fn return_to_stream_is_in_the_middle() {
    for (name, mut demo) in screens() {
        if name.starts_with("phone") || name.starts_with("small") {
            continue;
        }
        for tiles in [true, false] {
            let ctx = context();
            demo.available.pc_keyboard = tiles;
            demo.available.microphone = tiles.then_some(true);
            demo.settle(&ctx);
            let back = rect_of(&ctx, item_id("close"));
            assert!((back.center().x - demo.size.x / 2.0).abs() <= 1.0, "{name}");
        }
    }
}

/// The ring around a focused tile touches none of the tiles beside it.
#[test]
fn the_ring_around_a_tile_touches_no_other() {
    for (name, mut demo) in screens() {
        let ctx = context();
        demo.settle(&ctx);
        let reach = glass::focus_reach(&ctx);
        let bar = targets(&ctx);
        for (n, (_, a)) in bar.iter().enumerate() {
            for (_, b) in &bar[n + 1..] {
                let apart = (b.left() - a.right())
                    .max(a.left() - b.right())
                    .max(b.top() - a.bottom())
                    .max(a.top() - b.bottom());
                assert!(
                    apart >= reach,
                    "{name}: {a:?} and {b:?} with a ring of {reach}"
                );
            }
        }
    }
}

#[test]
fn a_pages_panel_stands_at_the_lower_right_and_leaves_most_of_the_game() {
    let window = |w: f32, h: f32| geometry(Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h)));
    let wide = window(1920.0, 1080.0);
    assert_eq!(wide.placement, Placement::Dock);
    assert_eq!(
        (wide.panel.width(), wide.panel.max),
        (
            tokens::SIZE_CONTROL_CENTER_WIDTH,
            pos2(1920.0 - 12.0, 1080.0 - 12.0)
        )
    );
    assert!(
        wide.panel.height() <= 0.72 * 1080.0 + 0.5,
        "{:?}",
        wide.panel
    );
    let small = window(720.0, 480.0);
    assert_eq!(small.placement, Placement::Dock);
    assert_eq!(small.panel.height(), 440.0);
    let tall = window(480.0, 900.0);
    assert_eq!(tall.placement, Placement::Sheet);
    assert_eq!((tall.panel.width(), tall.panel.bottom()), (456.0, 868.0));
    assert!(tall.panel.top() > 200.0);
    assert_eq!(window(540.0, 400.0).placement, Placement::Dock);
    assert_eq!(window(300.0, 200.0).panel.width(), 276.0);
    assert!(!wide.compact && small.compact && !tall.compact);
    // As high as its page where that is less.
    let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(1920.0, 1080.0));
    let low = geometry_for(
        screen,
        FormFactor::Desktop,
        SafeAreaInsets::ZERO,
        Some(300.0),
    );
    assert_eq!((low.panel.height(), low.panel.max), (300.0, wide.panel.max));
}

/// iPhone Duo half open: nothing of it lies across the fold. Flat, it keeps its usual place.
#[test]
fn on_a_half_open_duo_nothing_lies_across_the_fold() {
    let across = Rect::from_min_size(pos2(0.0, 455.5), vec2(669.0, 40.0));
    let upright = Rect::from_min_size(pos2(455.5, 0.0), vec2(40.0, 669.0));
    for (size, fold) in [(vec2(669.0, 951.0), across), (vec2(951.0, 669.0), upright)] {
        for view in [View::Row, View::Tune, View::More, View::Module] {
            let ctx = context();
            let mut demo = Demo::new().full(Lang::De);
            (demo.size, demo.form) = (size, FormFactor::Handheld);
            demo.fold = Some(Duo {
                fold: Some(fold),
                ..Duo::default()
            });
            demo.state.go(&ctx, view);
            demo.settle(&ctx);
            for rect in surfaces(&ctx) {
                assert!(!rect.intersects(fold), "{view:?}: {rect:?} over {fold:?}");
                let pane = rect.top() > fold.bottom() || rect.left() > fold.right();
                assert!(pane, "{view:?}: {rect:?} is not in the lower or right pane");
            }
        }
    }
}
