//! How a page, or the Control Center, comes in: from a third of its strength and a few points off its
//! place, which it takes within [`spring::GLIDE_SECONDS`]. Only what is painted moves. Widgets, the focus
//! and hit boxes are where they belong from the first frame, so input never waits for it.

use egui::layers::ShapeIdx;
use egui::{Context, Id, LayerId, Ui, Vec2, emath::TSTransform, epaint::ClippedShape};

use super::spring;

/// What a page starts from: never blank, not even for a frame.
const FROM: f32 = 0.3;
/// How far below its place a page starts.
pub(super) const PAGE: f32 = 6.0;
/// How long the Control Center takes to go. The game has its input back before.
const LEAVE_SECONDS: f64 = 0.12;

#[derive(Clone, Copy)]
struct Turn {
    key: Id,
    since: f64,
}

/// From 0 to 1 since `key` took the place of another under `id`. The first one of all is there at once.
pub(super) fn turned(ctx: &Context, id: Id, key: Id) -> f32 {
    let now = ctx.input(|i| i.time);
    let since = ctx.data_mut(|d| {
        let turn = d.get_temp_mut_or_insert_with(id, || Turn {
            key,
            since: f64::NEG_INFINITY,
        });
        if turn.key != key {
            *turn = Turn { key, since: now };
        }
        turn.since
    });
    along(ctx, now - since)
}

/// What stands under `id` is new: [`turned`] has nothing to compare with.
pub(super) fn forget(ctx: &Context, id: Id) {
    ctx.data_mut(|d| d.remove::<Turn>(id));
}

fn along(ctx: &Context, age: f64) -> f32 {
    let t = (age / f64::from(spring::GLIDE_SECONDS)).clamp(0.0, 1.0) as f32;
    if t >= 1.0 || !spring::motion(ctx) {
        return 1.0;
    }
    ctx.request_repaint();
    1.0 - (1.0 - t).powi(3)
}

/// What stands under `id` begins now.
pub(super) fn begin(ctx: &Context, id: Id) {
    let since = ctx.input(|i| i.time);
    ctx.data_mut(|d| {
        d.insert_temp(
            id,
            Turn {
                key: Id::NULL,
                since,
            },
        );
    });
}

/// From 0 to 1 since [`begin`]; 1 without one.
pub(super) fn begun(ctx: &Context, id: Id) -> f32 {
    let now = ctx.input(|i| i.time);
    let since = ctx.data(|d| d.get_temp::<Turn>(id)).map(|t| t.since);
    since.map_or(1.0, |since| along(ctx, now - since))
}

/// What is painted between [`Arrival::start`] and [`Arrival::end`] comes in together.
pub(super) struct Arrival {
    opacity: f32,
    from: Mark,
    by: Vec2,
}

impl Arrival {
    /// As far along as `t` says: fading in, and `from` its place.
    pub(super) fn start(ui: &mut Ui, t: f32, from: Vec2) -> Self {
        let opacity = ui.opacity();
        if t < 1.0 {
            ui.multiply_opacity(egui::lerp(FROM..=1.0, t));
        }
        Self {
            opacity,
            from: Mark::here(ui),
            by: from * (1.0 - t),
        }
    }

    pub(super) fn end(self, ui: &mut Ui) {
        ui.set_opacity(self.opacity);
        self.from.to_here(ui).shift(ui.ctx(), self.by);
    }
}

/// A stage's picture stands while its words come in: a page about the game the last one showed keeps it.
pub(super) fn standing<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let faded = ui.opacity();
    if ui.ctx().data(|d| d.get_temp::<bool>(standing_id())) == Some(true) {
        ui.set_opacity(1.0);
    }
    let shown = add(ui);
    ui.set_opacity(faded);
    shown
}

/// Whether a page is arriving now, for [`standing`].
pub(super) fn set_arriving(ctx: &Context, arriving: bool) {
    ctx.data_mut(|d| d.insert_temp(standing_id(), arriving));
}

fn standing_id() -> Id {
    Id::unique("page-arriving")
}

/// A place in what a layer has painted this frame.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    layer: LayerId,
    at: ShapeIdx,
}

/// What was painted from one [`Mark`] to the next: it can still be moved or cut, and nothing but the paint
/// is.
#[derive(Clone, Copy)]
pub(super) struct Painted {
    layer: LayerId,
    from: ShapeIdx,
    to: ShapeIdx,
}

impl Mark {
    pub(super) fn here(ui: &Ui) -> Self {
        let layer = ui.layer_id();
        Self {
            layer,
            at: ui.ctx().graphics_mut(|g| g.entry(layer).next_idx()),
        }
    }

    pub(super) fn to_here(self, ui: &Ui) -> Painted {
        Painted {
            layer: self.layer,
            from: self.at,
            to: self.now(ui.ctx()),
        }
    }

    fn now(self, ctx: &Context) -> ShapeIdx {
        ctx.graphics_mut(|g| g.entry(self.layer).next_idx())
    }
}

impl Painted {
    pub(super) fn shift(self, ctx: &Context, by: Vec2) {
        if by == Vec2::ZERO {
            return;
        }
        let by = TSTransform::from_translation(by);
        ctx.graphics_mut(|g| g.entry(self.layer).transform_range(self.from, self.to, by));
    }

    /// Nothing of it shows below `y`.
    pub(super) fn cut_below(self, ctx: &Context, y: f32) {
        ctx.graphics_mut(|g| {
            let list = g.entry(self.layer);
            for at in self.from.0..self.to.0 {
                list.mutate_shape(ShapeIdx(at), |shape| {
                    shape.clip_rect.max.y = shape.clip_rect.max.y.min(y);
                });
            }
        });
    }
}

fn last_id() -> Id {
    Id::unique("control-center-last-frame")
}

/// What the Control Center drew last, for [`leave`].
#[derive(Clone)]
struct Last {
    shapes: std::sync::Arc<Vec<ClippedShape>>,
    left: Option<f64>,
}

/// Keeps what `layer` shows this frame, for when it goes.
pub(super) fn keep(ctx: &Context, layer: LayerId) {
    if !spring::motion(ctx) {
        ctx.data_mut(|d| d.remove::<Last>(last_id()));
        return;
    }
    let shapes = ctx.graphics(|g| g.get(layer).map(|l| l.all_entries().cloned().collect()));
    ctx.data_mut(|d| {
        d.insert_temp(
            last_id(),
            Last {
                shapes: std::sync::Arc::new(shapes.unwrap_or_default()),
                left: None,
            },
        );
    });
}

/// Whether the Control Center is still fading out.
pub fn leaving(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<Last>(last_id())).is_some()
}

/// Whether it has begun to: a frame of [`leave`] was drawn.
pub fn fading(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<Last>(last_id()))
        .is_some_and(|last| last.left.is_some())
}

/// Forgets what was kept: nothing fades out.
pub fn gone(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<Last>(last_id()));
}

/// One frame of the closed Control Center going: its last picture, fading, which nothing can press.
pub fn leave(ctx: &Context) {
    let Some(mut last) = ctx.data(|d| d.get_temp::<Last>(last_id())) else {
        return;
    };
    let now = ctx.input(|i| i.time);
    let age = now - *last.left.get_or_insert(now);
    // The first frame already shows that it goes.
    let t = ((age + f64::from(ctx.input(|i| i.stable_dt).min(0.02))) / LEAVE_SECONDS) as f32;
    ctx.request_repaint();
    if t >= 1.0 || !spring::motion(ctx) {
        gone(ctx);
        return;
    }
    let layer = LayerId::new(egui::Order::Middle, Id::unique("control-center-leaving"));
    let mut painter = ctx.layer_painter(layer);
    painter.set_opacity((1.0 - t).powi(2));
    for shape in last.shapes.iter() {
        painter.set_clip_rect(shape.clip_rect);
        painter.add(shape.shape.clone());
    }
    ctx.data_mut(|d| d.insert_temp(last_id(), last));
}

#[cfg(test)]
mod tests;
