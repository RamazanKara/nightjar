//! How it looks over a game that nothing dims: its own contrast, solid surfaces, high contrast, no blur, and
//! how it comes up.

use super::*;

fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn luminance(rgb: [f32; 3]) -> f32 {
    0.2126 * linear(rgb[0]) + 0.7152 * linear(rgb[1]) + 0.0722 * linear(rgb[2])
}

fn of_ink(c: Color32) -> f32 {
    luminance([c.r(), c.g(), c.b()].map(|c| f32::from(c) / 255.0))
}

fn contrast(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn looking(look: Look) -> Context {
    theme::own_look(look);
    let ctx = Context::default();
    theme::apply(&ctx);
    theme::set_over_video(&ctx, true);
    ctx
}

/// `demo` over a white game, the worst there is.
fn over_white(ctx: &Context, demo: &mut Demo) {
    let white = ctx.load_texture(
        "white",
        egui::ColorImage::filled([4, 4], Color32::WHITE),
        egui::TextureOptions::LINEAR,
    );
    demo.video = Some((white.id(), Color32::WHITE));
    // The texture has to live as long as the demo draws it.
    ctx.data_mut(|d| d.insert_temp(Id::unique("white"), white));
}

const VIEWS: [View; 4] = [View::Row, View::Tune, View::More, View::Module];

/// Every word over a white game reads as well as it does anywhere: 5.38:1, and 9.14:1 in high contrast.
/// Measured on the rendered picture around each word, against the ink it is written in.
#[test]
fn every_word_keeps_its_contrast_over_a_white_game() {
    for (look, least) in [(Look::Night, 5.38), (Look::HighContrast, 9.14)] {
        for view in VIEWS {
            for poor in [false, true] {
                let ctx = looking(look);
                let mut demo = Demo::new();
                over_white(&ctx, &mut demo);
                demo.available.pc_keyboard = true;
                if poor {
                    demo.vitals = Vitals {
                        health: Health::Poor,
                        battery: Some(76),
                        pad_battery: Some(64),
                        can_ease: true,
                    };
                    demo.notice = Some("The controller’s battery is low.");
                }
                demo.state.go(&ctx, view);
                let shapes = demo.settle(&ctx);
                let canvas = paint(&ctx, &mut demo);
                let covered = surfaces(&ctx);
                let mut seen = 0;
                for ((text, ink), (_, at)) in texts(&shapes).into_iter().zip(texts_at(&shapes)) {
                    // Words of a page scrolled out of sight.
                    if text.is_empty() || !covered.iter().any(|s| s.contains_rect(at)) {
                        continue;
                    }
                    if demo.state.page_area.is_some_and(|page| {
                        view == View::Module
                            && at.top() > page.top()
                            && at.bottom() > page.bottom() - 30.0
                    }) {
                        continue;
                    }
                    let corner = at.expand2(vec2(1.5, 0.0)).left_center();
                    let [r, g, b, _] = canvas.pixel(corner.x as usize, corner.y as usize);
                    let ratio = contrast(of_ink(ink), luminance([r, g, b]));
                    // To the two digits the guarantee is written in.
                    let ratio = (ratio * 100.0).round() / 100.0;
                    // What can't be pressed now is dim on purpose.
                    if text == "Undo" {
                        continue;
                    }
                    assert!(
                        ratio >= least,
                        "{look:?} {view:?}: {text:?} at {at:?} has {ratio:.2}:1"
                    );
                    seen += 1;
                }
                assert!(seen > 4, "{look:?} {view:?}: only {seen} words");
            }
        }
    }
    theme::own_palette();
}

/// The one red thing on the row ends the game, and it is written in danger's ink. Over the PC's desktop,
/// which has no game to quit, it is Leave.
#[test]
fn one_way_out_alone_stands_in_dangers_tone() {
    for (leaving, way_out) in [
        (Leaving::Game, "Quit game"),
        (Leaving::QuitsGame, "Quit game"),
        (Leaving::Desktop, "Leave"),
    ] {
        let ctx = context();
        let mut demo = Demo::new();
        demo.leaving = leaving;
        let red: Vec<String> = texts(&demo.settle(&ctx))
            .into_iter()
            .filter(|(_, ink)| *ink == *theme::ERROR || *ink == *theme::ON_ERROR_CONTAINER)
            .map(|(text, _)| text)
            .collect();
        assert_eq!(red, [way_out], "{leaving:?}");
    }
}

/// The focus is an outline of at least 3:1 against what is there without it, on every surface.
#[test]
fn the_focus_ring_shows_over_every_game() {
    for look in [Look::Night, Look::HighContrast] {
        for view in VIEWS {
            let ctx = looking(look);
            let mut demo = Demo::new();
            over_white(&ctx, &mut demo);
            demo.state.go(&ctx, view);
            demo.settle(&ctx);
            let id = focused(&ctx).expect("something has the focus");
            let on = paint(&ctx, &mut demo);
            let other = targets(&ctx).into_iter().find(|(other, _)| *other != id);
            ctx.memory_mut(|m| m.request_focus(other.expect("another target").0));
            demo.settle(&ctx);
            let off = paint(&ctx, &mut demo);
            // The slider has its ring around the thumb, everything else around itself.
            let around = rect_of(&ctx, id).expand(glass::focus_reach(&ctx));
            let mut ring = 0;
            for y in around.top() as usize..around.bottom() as usize {
                for x in around.left() as usize..around.right() as usize {
                    let [on, off] = [&on, &off].map(|canvas| {
                        let [r, g, b, _] = canvas.pixel(x, y);
                        luminance([r, g, b])
                    });
                    ring += usize::from(contrast(on, off) >= 3.0);
                }
            }
            assert!(ring >= 60, "{look:?} {view:?}: {ring} points of a ring");
        }
    }
    theme::own_palette();
}

/// The slider's ring changes nothing of the value it moves under.
#[test]
fn the_sliders_ring_leaves_its_value_legible() {
    for look in [Look::Night, Look::HighContrast] {
        for mut demo in [Demo::new(), Demo::tv()] {
            let ctx = looking(look);
            demo.state.go(&ctx, View::Tune);
            demo.settle(&ctx);
            let id = focused(&ctx).expect("the slider has the focus");
            // The thumb goes under the value, which stands in the middle.
            let slider = rect_of(&ctx, id);
            demo.click(&ctx, slider.center());
            ctx.memory_mut(|m| m.request_focus(id));
            let shapes = demo.settle(&ctx);
            let (_, said) = texts_at(&shapes)
                .into_iter()
                .find(|(_, at)| slider.contains_rect(*at))
                .expect("the value is there");
            let on = paint(&ctx, &mut demo);
            let other = targets(&ctx).into_iter().find(|(other, _)| *other != id);
            ctx.memory_mut(|m| m.request_focus(other.expect("another target").0));
            demo.settle(&ctx);
            let off = paint(&ctx, &mut demo);
            let mut ring = Rect::NOTHING;
            for y in slider.top() as usize..slider.bottom() as usize {
                for x in slider.left() as usize..slider.right() as usize {
                    if on.pixel(x, y) != off.pixel(x, y) {
                        ring.extend_with(egui::pos2(x as f32, y as f32));
                    }
                }
            }
            assert!(
                ring.x_range().intersects(said.x_range()),
                "it is under the value: {ring:?} {said:?}"
            );
            assert!(ring.top() >= said.bottom(), "{look:?}: {ring:?} {said:?}");
        }
    }
    theme::own_palette();
}

/// The game stays as bright as it is around every surface: no scrim, no shade, no glow.
#[test]
fn nothing_dims_the_game() {
    for look in [Look::Night, Look::HighContrast] {
        for mut demo in [Demo::new(), Demo::tv()] {
            let ctx = looking(look);
            over_white(&ctx, &mut demo);
            for view in VIEWS {
                demo.state.go(&ctx, view);
                demo.settle(&ctx);
                let canvas = paint(&ctx, &mut demo);
                let covered = surfaces(&ctx);
                let mut looked = 0;
                for y in (2..demo.size.y as usize).step_by(7) {
                    for x in (2..demo.size.x as usize).step_by(7) {
                        let at = pos2(x as f32, y as f32);
                        // The ring around a tile at a surface's edge reaches past it.
                        if covered.iter().any(|s| s.expand(6.0).contains(at)) {
                            continue;
                        }
                        let [r, g, b, _] = canvas.pixel(x, y);
                        assert!(
                            r.min(g).min(b) > 0.996,
                            "{look:?} {view:?}: {:?} at {at:?}",
                            [r, g, b]
                        );
                        looked += 1;
                    }
                }
                assert!(looked > 2000, "{view:?} leaves room for the game: {looked}");
            }
        }
    }
    theme::own_palette();
}

/// A pixel of a surface with nothing on it.
fn bare(ctx: &Context) -> (usize, usize) {
    let bar = surfaces(ctx)[0];
    let at = bar.center_bottom() + vec2(0.0, -4.0);
    (
        at.x as usize + 200.min(bar.width() as usize / 3),
        at.y as usize,
    )
}

/// It is night whatever the theme; high contrast is solid black with a bright rim, over any game.
#[test]
fn it_is_night_in_every_theme_and_black_in_high_contrast() {
    let night = {
        let (ctx, mut demo) = (looking(Look::Night), Demo::new());
        let inks = texts(&demo.settle(&ctx));
        let canvas = paint(&ctx, &mut demo);
        let (x, y) = bare(&ctx);
        (inks, canvas.pixel(x, y))
    };
    for look in [Look::Day, Look::Oled] {
        let (ctx, mut demo) = (looking(look), Demo::new());
        assert_eq!(texts(&demo.settle(&ctx)), night.0, "{look:?}");
        let canvas = paint(&ctx, &mut demo);
        let (x, y) = bare(&ctx);
        let mut same = canvas.pixel(x, y).into_iter().zip(night.1);
        assert!(same.all(|(a, b)| (a - b).abs() < 0.004));
    }
    for view in VIEWS {
        for surface in [Surface::Solid, Surface::Baked, Surface::Blurred] {
            let ctx = looking(Look::HighContrast);
            crate::live_glass::set_tier(&ctx, crate::live_glass::Tier::Live);
            let mut demo = Demo::new();
            over_white(&ctx, &mut demo);
            demo.surface = surface;
            demo.state.go(&ctx, view);
            demo.settle(&ctx);
            let canvas = paint(&ctx, &mut demo);
            let (x, y) = bare(&ctx);
            let black = canvas.pixel(x, y);
            assert!(
                black[..3].iter().all(|c| *c < 0.004),
                "{view:?}: nothing of the game shows through: {black:?}"
            );
            let bar = surfaces(&ctx)[0];
            let rim = canvas.pixel(bar.left() as usize + 1, bar.center().y as usize);
            assert!(rim[..3].iter().all(|c| *c > 0.5), "{view:?}: {rim:?}");
        }
    }
    theme::own_palette();
}

/// Zero stream-time blur: it never installs a blur callback or samples `LIVE_BACKDROP`.
#[test]
fn control_center_never_requests_stream_time_blur() {
    let ctx = context();
    crate::live_glass::set_tier(&ctx, crate::live_glass::Tier::Live);
    let mut demo = Demo::new();
    demo.surface = Surface::Blurred;
    for view in VIEWS {
        demo.state.go(&ctx, view);
        for shape in demo.settle(&ctx) {
            assert!(!matches!(shape.shape, egui::Shape::Callback(_)), "{view:?}");
            let sampled = matches!(&shape.shape, egui::Shape::Mesh(m)
                if m.texture_id == crate::live_glass::LIVE_BACKDROP);
            assert!(!sampled, "{view:?} samples LIVE_BACKDROP");
        }
    }
}

/// The largest surface painted: where, and how strong.
pub(super) fn painted(shapes: &[egui::epaint::ClippedShape]) -> (Rect, u8) {
    fn walk(shape: &egui::Shape, out: &mut Vec<(Rect, u8)>) {
        match shape {
            egui::Shape::Mesh(mesh) => {
                let alpha = mesh.vertices.iter().map(|v| v.color.a()).max();
                out.extend(alpha.map(|alpha| (mesh.calc_bounds(), alpha)));
            }
            egui::Shape::Vec(all) => all.iter().for_each(|shape| walk(shape, out)),
            _ => {}
        }
    }
    let mut all = Vec::new();
    shapes.iter().for_each(|s| walk(&s.shape, &mut all));
    all.into_iter()
        .filter(|(at, _)| at.is_finite())
        .max_by(|(a, _), (b, _)| a.area().total_cmp(&b.area()))
        .expect("a surface")
}

#[test]
fn it_rises_into_its_place_and_is_all_there_in_a_fifth_of_a_second() {
    let ctx = context();
    let mut demo = Demo::new();
    // The first time of all, egui measures for a frame before it paints.
    demo.settle(&ctx);
    demo.state.closed();
    let (first, weak) = painted(&demo.frame(&ctx, Vec::new()));
    let at = surfaces(&ctx)[0];
    assert!((first.top() - at.top() - RISE).abs() < 1.0, "{first} {at}");
    // It can be pressed where it will be from the first frame on.
    assert!(covers(&ctx, at.center()));
    let mut shapes = Vec::new();
    for _ in 0..13 {
        shapes = demo.frame(&ctx, Vec::new());
    }
    let (there, strong) = painted(&shapes);
    assert!((there.top() - at.top()).abs() < 1.0, "{there} {at}");
    assert!(weak < strong, "{weak} {strong}");
}

#[test]
fn with_reduced_motion_and_in_high_contrast_it_is_there_at_once() {
    for reduced in [true, false] {
        let ctx = if reduced {
            context()
        } else {
            looking(Look::HighContrast)
        };
        if reduced {
            ctx.global_style_mut(|s| s.animation_time = 0.0);
        }
        let mut demo = Demo::new();
        demo.settle(&ctx);
        demo.state.closed();
        let (first, _) = painted(&demo.frame(&ctx, Vec::new()));
        let at = surfaces(&ctx)[0];
        assert!((first.top() - at.top()).abs() < 1.0, "{first} {at}");
    }
    theme::own_palette();
}

/// From one module to the next the panel's top goes to its new place in steps, while the page answers where
/// it will be.
#[test]
fn the_panels_top_glides_to_the_next_pages_height() {
    let ctx = context();
    let mut demo = Demo::new().full(crate::strings::Lang::De);
    demo.size = vec2(1920.0, 1080.0);
    let tall = |demo: &mut Demo, module: Module| {
        demo.on(&ctx, module);
        demo.settle(&ctx);
        demo.settle(&ctx);
        surfaces(&ctx)[0]
    };
    let picture = tall(&mut demo, Module::Picture).top();
    let clips = tall(&mut demo, Module::Clips).top();
    assert!(clips - picture > 60.0, "{clips} {picture}");
    demo.on(&ctx, Module::Picture);
    let (now, _) = painted(&demo.frame(&ctx, Vec::new()));
    assert!(
        (now.top() - clips).abs() < 1.0,
        "{} from {clips}",
        now.top()
    );
    let (then, _) = painted(&demo.frame(&ctx, Vec::new()));
    assert!((picture..clips).contains(&then.top()), "{}", then.top());
    assert!((surfaces(&ctx)[0].top() - picture).abs() < 1.0);
    for _ in 0..13 {
        demo.frame(&ctx, Vec::new());
    }
    let (last, _) = painted(&demo.frame(&ctx, Vec::new()));
    assert!((last.top() - picture).abs() < 1.0, "{}", last.top());
}
