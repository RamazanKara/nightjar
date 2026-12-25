//! Tests of the arrivals: only the paint moves and fades, it ends in time, and reduced motion has none.

use super::*;
use crate::theme;
use egui::{Color32, Event, PointerButton, Pos2, Rect, Sense, Shape, pos2, vec2};

const PAINT: Color32 = Color32::from_rgb(10, 200, 30);

fn context() -> Context {
    let ctx = Context::default();
    theme::apply(&ctx);
    ctx
}

fn frame(
    ctx: &Context,
    time: f64,
    events: Vec<Event>,
    add: impl FnMut(&mut Ui),
) -> Vec<ClippedShape> {
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(time),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
            events,
            ..Default::default()
        },
        add,
    );
    output.textures_delta.clear();
    output.shapes
}

/// Where the test's own rectangle was painted, how strong, and what cuts it.
fn painted(shapes: &[ClippedShape]) -> Option<(Rect, f32, Rect)> {
    shapes.iter().find_map(|clipped| match &clipped.shape {
        Shape::Rect(r) if r.fill.g() > r.fill.r() && r.fill.g() > r.fill.b() => {
            Some((r.rect, f32::from(r.fill.a()) / 255.0, clipped.clip_rect))
        }
        _ => None,
    })
}

const PLACE: Rect = Rect {
    min: pos2(100.0, 100.0),
    max: pos2(200.0, 140.0),
};

#[test]
fn a_page_fades_in_from_beside_its_place_and_takes_a_click_at_once() {
    let ctx = context();
    let mut clicked = 0;
    let mut page = |time: f64, key: u8, events: Vec<Event>| {
        let shapes = frame(&ctx, time, events, |ui| {
            let t = turned(ui.ctx(), Id::unique("page"), Id::unique(key));
            let arrival = Arrival::start(ui, t, vec2(0.0, PAGE));
            clicked += usize::from(
                ui.interact(PLACE, Id::unique("button"), Sense::CLICK)
                    .clicked(),
            );
            ui.painter().rect_filled(PLACE, 0, PAINT);
            arrival.end(ui);
            assert_eq!(ui.opacity(), 1.0);
        });
        painted(&shapes).expect("the page is painted")
    };
    let (at, strength, _) = page(0.0, 1, Vec::new());
    assert_eq!((at, strength), (PLACE, 1.0), "the first page is just there");
    let (at, strength, _) = page(1.0, 2, Vec::new());
    assert_eq!(at, PLACE.translate(vec2(0.0, PAGE)));
    assert!((strength - FROM).abs() < 0.02, "never blank: {strength}");
    // A click on the button's top edge, where nothing is painted yet.
    let top = pos2(150.0, 101.0);
    let press = |pressed| Event::PointerButton {
        pos: top,
        button: PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    page(1.01, 2, vec![Event::PointerMoved(top), press(true)]);
    let (at, half, _) = page(1.05, 2, vec![press(false)]);
    assert!(at.top() > PLACE.top() && at.top() < PLACE.top() + PAGE);
    assert!(half > strength && half < 1.0);
    let done = page(1.0 + f64::from(spring::GLIDE_SECONDS), 2, Vec::new());
    assert_eq!((done.0, done.1), (PLACE, 1.0));
    assert_eq!(clicked, 1);
}

#[test]
fn reduced_motion_has_the_page_there_at_once() {
    let ctx = context();
    ctx.all_styles_mut(|style| style.animation_time = 0.0);
    for (time, key) in [(0.0, 1), (1.0, 2)] {
        frame(&ctx, time, Vec::new(), |ui| {
            assert_eq!(turned(ui.ctx(), Id::unique("page"), Id::unique(key)), 1.0);
            begin(ui.ctx(), Id::unique("opening"));
            assert_eq!(begun(ui.ctx(), Id::unique("opening")), 1.0);
            keep(ui.ctx(), ui.layer_id());
        });
    }
    assert!(!leaving(&ctx, true), "and nothing fades out");
}

#[test]
fn what_was_painted_can_be_cut_and_moved_and_nothing_else_is() {
    let ctx = context();
    let shapes = frame(&ctx, 0.0, Vec::new(), |ui| {
        ui.painter().rect_filled(PLACE, 0, Color32::WHITE);
        let from = Mark::here(ui);
        ui.painter().rect_filled(PLACE, 0, PAINT);
        let mine = from.to_here(ui);
        ui.painter().rect_filled(PLACE, 0, Color32::WHITE);
        mine.shift(ui.ctx(), vec2(0.0, -5.0));
        mine.cut_below(ui.ctx(), 120.0);
    });
    let (at, _, clip) = painted(&shapes).expect("painted");
    assert_eq!(at, PLACE.translate(vec2(0.0, -5.0)));
    assert_eq!(clip.bottom(), 120.0);
    let others: Vec<_> = shapes
        .iter()
        .filter(|s| matches!(&s.shape, Shape::Rect(r) if r.fill == Color32::WHITE))
        .collect();
    assert_eq!(others.len(), 2);
    for other in others {
        assert_eq!(other.shape.visual_bounding_rect(), PLACE);
        assert!(other.clip_rect.bottom() > 120.0);
    }
}

#[test]
fn what_closed_fades_out_and_is_gone_in_time() {
    let ctx = context();
    frame(&ctx, 0.0, Vec::new(), |ui| {
        ui.painter().rect_filled(PLACE, 0, PAINT);
        keep(ui.ctx(), ui.layer_id());
    });
    assert!(leaving(&ctx, true));
    let mut last = 1.0;
    for time in [0.016, 0.05, 0.09] {
        let shapes = frame(&ctx, time, Vec::new(), |ui| leave(ui.ctx()));
        let (at, strength, _) = painted(&shapes).expect("still going");
        assert_eq!(at, PLACE, "it goes where it stood");
        assert!(strength < last, "weaker with each frame: {strength}");
        last = strength;
        assert!(leaving(&ctx, true));
    }
    let after = 0.016 + LEAVE_SECONDS;
    assert!(painted(&frame(&ctx, after, Vec::new(), |ui| leave(ui.ctx()))).is_none());
    assert!(!leaving(&ctx, true));
}

/// On display planes, or when nothing was drawn for a while, the closed Control Center does not fade; it must
/// not come back with a toast either.
#[test]
fn what_may_not_fade_out_never_shows_up_later() {
    let ctx = context();
    frame(&ctx, 0.0, Vec::new(), |ui| {
        ui.painter().rect_filled(PLACE, 0, PAINT);
        keep(ui.ctx(), ui.layer_id());
    });
    assert!(!leaving(&ctx, false));
    assert!(!leaving(&ctx, true), "forgotten for good");
    let later = frame(&ctx, 60.0, Vec::new(), |ui| leave(ui.ctx()));
    assert!(painted(&later).is_none());
}
