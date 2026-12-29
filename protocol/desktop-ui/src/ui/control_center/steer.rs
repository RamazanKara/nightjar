//! The arrows on the Control Center, by the last frame's layout. egui's own pick takes the nearest thing in a
//! cone, wherever it belongs: from the row's end it can land on the pill over it, and from a page's last row in
//! sight on the header instead of the next row. Here the surfaces are walked row by row, a page to its end,
//! and there is a way back from every place.

use egui::{Context, FocusDirection, Id, Key, Rangef, Rect, vec2};

/// Something that can take the focus.
#[derive(Clone, Copy, Debug)]
struct Spot {
    id: Id,
    /// Where it is laid out, in sight or not.
    rect: Rect,
    /// What shows of it: nothing where the page has scrolled it out of sight.
    shown: Rect,
}

impl Spot {
    fn of(widget: &egui::WidgetRect) -> Self {
        Self {
            id: widget.id,
            rect: widget.rect,
            shown: widget.interact_rect,
        }
    }

    fn in_sight(&self) -> bool {
        self.shown.is_positive()
    }

    /// A row the page's scroll hides is clipped to nothing; only the page clips.
    fn on(&self, page: Rect) -> bool {
        !self.in_sight() || page.contains(self.shown.center())
    }
}

/// `focused` and everything else that can take the focus; `None` when it is not the Control Center's (a list
/// that is open, another page).
fn spots(ctx: &Context, focused: Id) -> Option<(Spot, Vec<Spot>)> {
    ctx.viewport(|v| {
        let widgets = &v.prev_pass.widgets;
        let from = *widgets.get(focused)?;
        if from.layer_id.id != super::area_id() {
            return None;
        }
        let others = widgets
            .get_layer(from.layer_id)
            .filter(|w| w.id != focused && w.visible && w.enabled && w.sense.is_focusable())
            .map(Spot::of)
            .collect();
        Some((Spot::of(&from), others))
    })
}

/// An arrow key pressed this frame without a pointer in play.
pub(super) fn arrow(ctx: &Context) -> Option<Key> {
    ctx.input(|i| {
        if i.pointer.any_pressed() || i.pointer.any_released() {
            return None;
        }
        i.events.iter().rev().find_map(|e| match e {
            egui::Event::Key {
                key: key @ (Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight),
                pressed: true,
                modifiers,
                ..
            } if !modifiers.any() => Some(*key),
            _ => None,
        })
    })
}

/// Gives the focus to `to`, or leaves it where it is: egui's own pick at the end of the pass would undo either.
pub(super) fn go(ctx: &Context, to: Option<Id>) {
    ctx.memory_mut(|m| {
        if let Some(id) = to {
            m.request_focus(id);
        }
        m.move_focus(FocusDirection::None);
    });
    ctx.request_repaint();
}

/// An arrow on surfaces without a page: along the line the focus is in, or to the next line over or under it.
pub(super) fn walk(ctx: &Context, key: Key) {
    if ctx.text_edit_focused() || egui::Popup::is_any_open(ctx) {
        return;
    }
    let to = ctx.memory(|m| m.focused()).and_then(|id| match key {
        Key::ArrowUp | Key::ArrowDown => vertical(ctx, id, key == Key::ArrowDown, None),
        _ => across(ctx, id, key == Key::ArrowRight, None),
    });
    if let Some(to) = to {
        go(ctx, to);
    }
}

/// Where Up or Down goes from `focused`: `Some(None)` to stay, `None` when the arrow is not the Control
/// Center's. `page` is where a scrolling page shows: it is walked to its end, in sight or not, and then left.
pub(super) fn vertical(
    ctx: &Context,
    focused: Id,
    down: bool,
    page: Option<Rect>,
) -> Option<Option<Id>> {
    let (from, others) = spots(ctx, focused)?;
    let shown = |s: &&Spot| s.in_sight();
    Some(match page.filter(|page| from.on(*page)) {
        Some(page) => {
            let within = || others.iter().filter(|s| s.on(page)).map(|s| (s.id, s.rect));
            let around = others.iter().filter(|s| !s.on(page)).filter(shown);
            nearest(from.rect, down, within())
                .or_else(|| next_row(from.rect, down, within()))
                .or_else(|| {
                    let edge = Rect::from_x_y_ranges(from.rect.x_range(), page.y_range());
                    next_row(edge, down, around.map(|s| (s.id, s.shown)))
                })
        }
        None => {
            let all = others.iter().filter(shown);
            next_row(from.shown, down, all.map(|s| (s.id, s.shown)))
        }
    })
}

/// Where Left or Right goes from `focused`: along the same line, and nowhere past its end. On a `page` the
/// pick is egui's, since a control there may use the arrow itself ([`kept_on_page`]).
pub(super) fn across(
    ctx: &Context,
    focused: Id,
    forward: bool,
    page: Option<Rect>,
) -> Option<Option<Id>> {
    let (from, others) = spots(ctx, focused)?;
    if page.is_some_and(|page| from.on(page)) {
        return None;
    }
    let way = if forward { 1.0 } else { -1.0 };
    let along = |spot: &&Spot| (spot.shown.center().x - from.shown.center().x) * way;
    let next = others
        .iter()
        .filter(|s| s.in_sight() && page.is_none_or(|page| !s.on(page)))
        .filter(|s| level(s.shown, from.shown) && along(s) > 0.0)
        .min_by(|a, b| along(a).total_cmp(&along(b)));
    Some(next.map(|spot| spot.id))
}

/// After egui moved the focus sideways off `from`, a thing on the page: whether it stayed on the page and in
/// the same row. Past a row's end the focus stays where it was.
pub(super) fn kept_on_page(ctx: &Context, from: Id, focused: Id, page: Rect) -> bool {
    let Some((to, others)) = spots(ctx, focused) else {
        // A list it opened, or nothing of the Control Center's.
        return true;
    };
    let Some(from) = others.iter().find(|spot| spot.id == from) else {
        return true;
    };
    to.on(page) && level(to.rect, from.rect)
}

fn overlap(a: Rangef, b: Rangef) -> bool {
    a.intersection(b).span() >= 0.5 * b.span().min(a.span())
}

/// Whether two things stand in one row.
fn level(a: Rect, b: Rect) -> bool {
    overlap(a.y_range(), b.y_range())
}

/// The nearest thing in the next row below `from` (above it unless `down`), however far to the side.
fn next_row(from: Rect, down: bool, spots: impl Iterator<Item = (Id, Rect)>) -> Option<Id> {
    /// Things this much out of line still stand in one row.
    const LOOSE: f32 = 12.0;
    let gap = |rect: Rect| {
        if down {
            rect.top() - from.bottom()
        } else {
            from.top() - rect.bottom()
        }
    };
    let beyond: Vec<(Id, Rect)> = spots.filter(|(_, rect)| gap(*rect) >= -LOOSE).collect();
    let first = beyond
        .iter()
        .map(|(_, rect)| gap(*rect))
        .min_by(f32::total_cmp)?;
    let aside = |rect: Rect| {
        (rect.left() - from.right())
            .max(from.left() - rect.right())
            .max(0.0)
    };
    beyond
        .iter()
        .filter(|(_, rect)| gap(*rect) <= first + LOOSE)
        .min_by(|(_, a), (_, b)| {
            let middle = |rect: &Rect| (rect.center().x - from.center().x).abs();
            aside(*a)
                .total_cmp(&aside(*b))
                .then(middle(a).total_cmp(&middle(b)))
                .then(a.left().total_cmp(&b.left()))
        })
        .map(|(id, _)| *id)
}

/// The nearest of `spots` below `from` (above it unless `down`), scored as egui scores its own moves; of two
/// equally near, the one more in line, then the left one.
fn nearest(from: Rect, down: bool, spots: impl Iterator<Item = (Id, Rect)>) -> Option<Id> {
    // As egui: ranges that overlap by half the shorter are level.
    fn range_diff(a: Rangef, b: Rangef) -> f32 {
        if overlap(a, b) {
            0.0
        } else {
            a.center() - b.center()
        }
    }
    let way = if down { 1.0 } else { -1.0 };
    spots
        .filter_map(|(id, rect)| {
            let to = vec2(
                range_diff(rect.x_range(), from.x_range()),
                range_diff(rect.y_range(), from.y_range()),
            );
            let cos = to.normalized().y * way;
            // Within 45° of straight up or down (a NaN, for a thing level both ways, is not).
            (cos >= std::f32::consts::FRAC_1_SQRT_2).then(|| {
                (
                    to.length() / (cos * cos),
                    (rect.center().x - from.center().x).abs(),
                    rect.left(),
                    id,
                )
            })
        })
        .min_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.total_cmp(&b.2))
        })
        .map(|(.., id)| id)
}
