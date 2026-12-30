//! Split screen on the Control Center: the switch between the two sides it can act on.

use egui::{Id, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use nightjar_policy::split_screen::Side;

use super::super::control_center_cards::{inks, line};
use super::super::{Tone, focus_ring, glass, lift_shapes, space};
use super::Frame;
use crate::glyphs::{self, Piece};
use crate::input_source::InputSource;
use crate::theme::{bold, high_contrast, obsidian_ruby as ob, radius, semibold, text};

const TRACK_PAD: f32 = space::XS;
const CELL_GAP: f32 = 2.0;

/// Split screen's switch in the one Control Center both sides share: the sides, and which one the
/// page acts on. A click, A on it, the left stick's click or F6 changes the side in place.
#[derive(Clone, Copy, Debug)]
pub struct SideSwitch<'a> {
    /// Each side's name for the layout and what plays there (`Left`, `Racing`).
    pub sides: [(&'a str, &'a str); 2],
    /// The side the page acts on.
    pub current: Side,
}

/// A side's own focus and interaction id in the [`SideSwitch`].
pub fn side_id(side: Side) -> Id {
    Id::unique(("control-center-side", side.index()))
}

/// Split screen's [`SideSwitch`] across `bar`, which is as high as a target: a track with a cell for each side, the shown one
/// outlined as its half of the screen is, and the button that changes sides at the end. Returns the
/// side chosen.
pub(super) fn side_switch(
    ui: &Ui,
    frame: &Frame<'_>,
    switch: &SideSwitch<'_>,
    bar: Rect,
    asked: bool,
) -> Option<Side> {
    let ctx = ui.ctx().clone();
    let (ink, quiet) = inks();
    let high = high_contrast();
    let enabled = !frame.sub_page;
    let mut chosen = (asked && enabled).then(|| switch.current.other());
    let hint = match frame.input {
        InputSource::Pad(style) => Some(vec![Piece::Pill(left_stick_click(style))]),
        InputSource::Keyboard => Some(vec![Piece::Key("F6".to_owned())]),
        InputSource::None | InputSource::Remote => None,
    }
    .filter(|_| enabled);
    let hint_w = hint.as_ref().map_or(0.0, |pieces| {
        let w = glyphs::width(ui, pieces);
        glyphs::paint(
            ui,
            pos2(bar.right() - space::XS - w, bar.center().y),
            pieces,
        );
        w + space::XS + 8.0
    });
    let track = bar.with_max_x(bar.right() - hint_w);
    let inner = track.shrink(TRACK_PAD);
    let w = (inner.width() - CELL_GAP) / 2.0;
    let r = f32::from(crate::theme::plugin_metrics::inset_u8(radius::SMALL));
    let mut shapes = Vec::new();
    if !high {
        glass::solid(
            &mut shapes,
            &ctx,
            track,
            f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
            crate::theme::plugin::ink(ob::DRAWER_RAIL_FILL, crate::theme::SURFACE_HIGHEST),
        );
    }
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let mut cells = Vec::with_capacity(2);
    for side in Side::BOTH {
        let left = inner.left() + side.index() as f32 * (w + CELL_GAP);
        let cell = Rect::from_min_size(pos2(left, inner.top()), vec2(w, inner.height()));
        // The track's own edge takes the click too: a cell is as high as anything else to press.
        let spare = (bar.height() - cell.height()) / 2.0;
        let hit = cell.expand2(vec2(CELL_GAP / 2.0, spare));
        let selected = side == switch.current;
        let mut response = ui
            .interact(hit, side_id(side), sense)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() && !selected {
            chosen = Some(side);
        }
        if selected {
            Tone::Selected.paint(&mut shapes, &ctx, cell, r);
        }
        lift_shapes(
            &mut shapes,
            &ctx,
            cell,
            r,
            enabled && response.hovered(),
            response.is_pointer_button_down_on(),
        );
        if selected && !high {
            // The outline its half of the screen has.
            shapes.push(egui::Shape::Rect(egui::epaint::RectShape::stroke(
                cell,
                crate::theme::plugin_metrics::inset_u8(radius::SMALL),
                Stroke::new(
                    2.0,
                    crate::theme::plugin::ink(ob::RUBY_FILL, crate::theme::MOON),
                ),
                StrokeKind::Inside,
            )));
        }
        let (name, plays) = switch.sides[side.index()];
        let label = format!("{name} · {plays}");
        let lit = selected || (enabled && response.hovered()) || response.has_focus();
        let font = if high && selected { bold } else { semibold };
        let words = line(
            ui,
            &label,
            font(text::CAPTION),
            if lit { ink } else { quiet },
            (cell.width() - 16.0).max(16.0),
        );
        if words.elided {
            response = response.on_hover_text(&label);
        }
        shapes.push(egui::Shape::galley(
            cell.center() - words.size() / 2.0,
            words,
            ink,
        ));
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, selected, &label)
        });
        cells.push((cell, response));
    }
    ui.painter().extend(shapes);
    for (cell, response) in &cells {
        focus_ring(
            ui,
            *cell,
            response,
            crate::theme::plugin_metrics::inset_u8(radius::SMALL),
        );
    }
    chosen
}

/// The left stick's click, as the controller in hand names it.
fn left_stick_click(style: glyphs::Style) -> &'static str {
    if style == glyphs::Style::PlayStation {
        "L3"
    } else {
        "LS"
    }
}
