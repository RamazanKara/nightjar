//! The Control Center's tiles and the plain rows between them. Tiles make one even grid, two to a row:
//! an icon, a short name and its state under it, the soft ruby while on. Everything else stands on the
//! panel itself without a surface of its own. Night over the video in every theme; high contrast draws
//! edges instead of steps in tone.

use std::sync::Arc;

use egui::{
    Color32, FontId, Galley, Id, Painter, Rect, Response, Sense, Shape, Ui, Vec2, WidgetInfo, pos2,
    vec2,
};

use super::{design_tokens as t, glass};
use crate::glyphs::{self, Icon};
use crate::menu_style;
use crate::theme::{high_contrast, obsidian_ruby as ob, radius, regular, semibold, space, text};

/// Between two tiles, across and down.
pub const GAP: f32 = space::S;
/// Tiles to a row.
pub const COLUMNS: usize = 2;
/// A tile's height.
pub const CARD_H: f32 = t::SIZE_CONTROL_CENTER_CARD;
/// The same where the Control Center stands close for a mouse or a controller.
/// A name on two lines and its state still fit.
pub(crate) const CLOSE_CARD_H: f32 = 64.0;
const RADIUS: u8 = t::RADIUS_TILE as u8;
pub(crate) const PAD_X: f32 = 14.0;
pub(crate) const ICON: f32 = 22.0;
pub(crate) const ICON_GAP: f32 = space::M;
/// A tile narrower than this (a TV's) stands its words closer to its icon and its edges.
const NARROW: f32 = 172.0;
/// The height of the controller button's name on a tile.
const CAP_H: f32 = 22.0;
/// The width of a list that stands beside its name.
const LIST_W: f32 = 168.0;

/// The label's ink and the quieter one of the line under it. High contrast takes white for both.
pub fn inks() -> (Color32, Color32) {
    if high_contrast() {
        (ob::HC_ON_SURFACE, ob::HC_ON_SURFACE)
    } else {
        (
            crate::theme::plugin::ink(ob::DRAWER_LABEL, crate::theme::ON_SURFACE),
            crate::theme::plugin::ink(ob::DRAWER_LABEL_SECONDARY, crate::theme::ON_SURFACE_VARIANT),
        )
    }
}

/// The ruby that reads as text, for what is on.
pub fn ruby_ink() -> Color32 {
    if high_contrast() {
        ob::HC_RUBY_TEXT
    } else {
        crate::theme::plugin::ink(ob::DRAWER_CARD_ACTIVE_INK, crate::theme::ACCENT_TEXT)
    }
}

/// An icon of the launcher's line set, for the glyphs outside this module.
pub(crate) fn line_icon(painter: &Painter, icon: super::Icon, rect: Rect, color: Color32) {
    super::icons::paint(painter, icon, rect, color);
}

/// One line of `text` no wider than `width`, cut with an ellipsis.
pub fn line(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    ui.painter().layout_job(job)
}

/// `text` in at most `rows` lines no wider than `width`, the last cut with an ellipsis.
pub fn lines(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    job.wrap.max_rows = rows;
    ui.painter().layout_job(job)
}

/// The surface under a tile: its fill, the pointer's lift and the focus ring.
pub(crate) fn surface(ui: &Ui, rect: Rect, on: bool, response: &Response) {
    let (ctx, r) = (ui.ctx(), crate::theme::plugin::corner(f32::from(RADIUS)));
    let mut shapes = Vec::new();
    if high_contrast() {
        glass::solid(&mut shapes, ctx, rect, r, ob::GLASS_SOLID_FILL);
        let (width, edge) = if on {
            (3.0, ob::HC_RUBY_TEXT)
        } else {
            (2.0, ob::GLASS_SOLID_RIM)
        };
        glass::rim(&mut shapes, ctx, rect, r, width, &|_| edge);
    } else {
        let fill = if on {
            crate::theme::plugin::ink(ob::DRAWER_CARD_ACTIVE_FILL, crate::theme::MOON_CONTAINER)
        } else {
            crate::theme::plugin::ink(ob::DRAWER_CARD_FILL, crate::theme::SURFACE_HIGH)
        };
        glass::solid(&mut shapes, ctx, rect, r, fill);
    }
    super::lift_shapes(
        &mut shapes,
        ctx,
        rect,
        r,
        ui.is_enabled() && response.hovered(),
        ui.is_enabled() && response.is_pointer_button_down_on(),
    );
    ui.painter().extend(shapes);
    super::focus_ring(
        ui,
        rect,
        response,
        crate::theme::plugin_metrics::surface_u8(RADIUS),
    );
}

/// What a tile shows.
#[derive(Clone, Copy, Debug)]
pub struct Card<'a> {
    pub icon: Option<Icon>,
    pub label: &'a str,
    /// The line under the label: On or Off, a value, a shortcut's keys.
    pub state: Option<&'a str>,
    /// Some for a switch, and how it stands.
    pub on: Option<bool>,
    /// The controller button the user gave it, at the trailing edge.
    pub cap: Option<&'a str>,
}

/// The name of a controller button on a tile or a row, its right end at `right`. Answers its width.
pub(crate) fn cap(ui: &Ui, right: egui::Pos2, name: &str) -> f32 {
    let (_, quiet) = inks();
    let words = line(ui, name, semibold(text::CAPTION), quiet, 48.0);
    let width = (words.size().x + 2.0 * space::S).max(CAP_H);
    let rect = Rect::from_center_size(pos2(right.x - width / 2.0, right.y), vec2(width, CAP_H));
    let (r, mut shapes) = (
        f32::from(crate::theme::plugin_metrics::inset_u8(radius::SMALL)),
        Vec::new(),
    );
    if high_contrast() {
        glass::rim(&mut shapes, ui.ctx(), rect, r, 1.0, &|_| {
            ob::GLASS_SOLID_RIM
        });
    } else {
        glass::solid(
            &mut shapes,
            ui.ctx(),
            rect,
            r,
            crate::theme::plugin::ink(ob::DRAWER_RAIL_FILL, crate::theme::SURFACE_HIGHEST),
        );
    }
    ui.painter().extend(shapes);
    ui.painter()
        .galley(glyphs::centred_on_ink(&words, rect.center()), words, quiet);
    width
}

/// The height of every tile.
pub(crate) fn height(ctx: &egui::Context) -> f32 {
    if super::control_center::is_close(ctx) {
        CLOSE_CARD_H
    } else {
        CARD_H
    }
}

/// A tile `width` wide: the icon at the start, the name and its state beside it.
pub fn card(ui: &mut Ui, id: Id, width: f32, card: &Card<'_>) -> Response {
    let height = height(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let mut response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let on = card.on == Some(true);
    surface(ui, rect, on, &response);
    let (ink, quiet) = inks();
    let state_ink = if on { ruby_ink() } else { quiet };
    let (pad, icon_gap) = if width < NARROW {
        (11.0, 9.0)
    } else {
        (PAD_X, ICON_GAP)
    };
    let mut left = rect.left() + pad;
    if let Some(icon) = card.icon {
        let at =
            Rect::from_center_size(pos2(left + ICON / 2.0, rect.center().y), Vec2::splat(ICON));
        glyphs::icon(ui.painter(), at, icon, if on { state_ink } else { ink });
        left = at.right() + icon_gap;
    }
    let mut right = rect.right() - pad;
    if let Some(name) = card.cap {
        right -= cap(ui, pos2(right, rect.center().y), name) + space::S;
    }
    let room = (right - left).max(40.0);
    let state = card.state.map(|state| {
        let whole = line(ui, state, regular(text::LABEL), state_ink, room);
        // Keys too long for the tile (Ctrl + Shift + Esc) close up before they are cut.
        if whole.elided && state.contains(" + ") {
            let close = state.replace(" + ", "+");
            line(ui, &close, regular(text::LABEL), state_ink, room)
        } else {
            whole
        }
    });
    let state_h = state.as_ref().map_or(0.0, |g| g.size().y);
    // A name too long for its line takes a second one while the tile has the height for it.
    let mut label = line(ui, card.label, semibold(text::CONTROL), ink, room);
    if label.elided {
        let two = lines(ui, card.label, semibold(text::CONTROL), ink, room, 2);
        if two.size().y + state_h <= height - space::S {
            label = two;
        }
    }
    if label.elided || state.as_ref().is_some_and(|g| g.elided) {
        response = response.on_hover_text(match card.state {
            Some(state) => format!("{} — {state}", card.label),
            None => card.label.to_owned(),
        });
    }
    let top = rect.center().y - (label.size().y + state_h) / 2.0;
    let under = top + label.size().y;
    ui.painter().galley(pos2(left, top), label, ink);
    if let Some(state) = state {
        ui.painter().galley(pos2(left, under), state, state_ink);
    }
    let (enabled, name, switch) = (ui.is_enabled(), card.label.to_owned(), card.on);
    response.widget_info(|| match switch {
        Some(on) => WidgetInfo::selected(egui::Role::CheckBox, enabled, on, &name),
        None => WidgetInfo::labeled(egui::Role::Button, enabled, &name),
    });
    response
}

/// How wide a tile is in `ui`, [`COLUMNS`] to a row.
pub fn card_width(ui: &Ui) -> f32 {
    let columns = COLUMNS as f32;
    ((ui.available_width() - GAP * (columns - 1.0)) / columns).floor()
}

/// Lays `count` tiles out in the grid. One left alone in its row spans it.
pub fn grid(ui: &mut Ui, count: usize, mut draw: impl FnMut(&mut Ui, usize, f32)) {
    let full = ui.available_width();
    let width = card_width(ui);
    for row in 0..count.div_ceil(COLUMNS) {
        if row > 0 {
            ui.add_space(GAP - ui.spacing().item_spacing.y);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            let first = row * COLUMNS;
            let row_width = if count - first == 1 { full } else { width };
            for index in first..count.min(first + COLUMNS) {
                draw(ui, index, row_width);
            }
        });
    }
}

/// A control across the page (a slider, a list of choices): its name and what it stands at on one line,
/// and `add` under it. `_icon` is what webOS still passes; a row is words alone.
pub fn wide<R>(
    ui: &mut Ui,
    _icon: Icon,
    label: &str,
    value: Option<&str>,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    named(ui, label, value, |ui, _| add(ui))
}

fn named<R>(
    ui: &mut Ui,
    label: &str,
    value: Option<&str>,
    add: impl FnOnce(&mut Ui, f32) -> R,
) -> R {
    status_row(ui, label, value.unwrap_or_default());
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(menu_style::PAD as i8, 0))
        .show(ui, |ui| {
            let width = ui.available_width().max(96.0);
            ui.set_width(width);
            add(ui, width)
        })
        .inner
}

/// A control under its name, lined up with it. `add` is told the width it has.
pub fn stacked<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui, f32) -> R) -> R {
    named(ui, label, None, add)
}

/// A list beside its name where both fit in the row, else under it. `add` is told its width.
pub fn choice<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui, f32) -> R) -> R {
    let name = menu_style::name_width(ui, label);
    if name + LIST_W + 2.0 * menu_style::PAD + space::M <= ui.available_width() {
        menu_style::row(ui, label, |ui| add(ui, LIST_W))
    } else {
        stacked(ui, label, add)
    }
}

/// A line of status: what it is on the left, how it stands on the right. Not a control, so focus
/// passes over it. Answers where it was drawn.
pub fn status_row(ui: &mut Ui, label: &str, value: &str) -> Rect {
    let (ink, quiet) = inks();
    let width = ui.available_width();
    let room = width - 2.0 * menu_style::PAD;
    let value = line(ui, value, regular(text::CONTROL), quiet, room * 0.55);
    let gap = if value.size().x > 0.0 { space::M } else { 0.0 };
    let label = lines(
        ui,
        label,
        semibold(text::CONTROL),
        ink,
        room - value.size().x - gap,
        2,
    );
    let height = (label.size().y + space::M).max(32.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let middle = rect.center().y;
    ui.painter().galley(
        pos2(rect.left() + menu_style::PAD, middle - label.size().y / 2.0),
        label,
        ink,
    );
    ui.painter().galley(
        pos2(
            rect.right() - menu_style::PAD - value.size().x,
            middle - value.size().y / 2.0,
        ),
        value,
        quiet,
    );
    rect
}

/// Something the stream said that still holds, at the top of a page: an icon and the words on a tile's
/// surface. Answers where it was drawn.
pub fn notice_row(ui: &mut Ui, text_: &str) -> Rect {
    let (ink, quiet) = inks();
    let width = ui.available_width();
    let left = PAD_X + ICON + ICON_GAP;
    let words = lines(
        ui,
        text_,
        regular(text::LABEL),
        ink,
        width - left - PAD_X,
        usize::MAX,
    );
    let height = words.size().y + 2.0 * space::M;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let mut shapes = Vec::new();
    menu_style::card(
        &mut shapes,
        ui.ctx(),
        rect,
        crate::theme::plugin::corner(f32::from(RADIUS)),
    );
    ui.painter().extend(shapes);
    let at = Rect::from_center_size(
        pos2(rect.left() + PAD_X + ICON / 2.0, rect.center().y),
        Vec2::splat(ICON),
    );
    line_icon(ui.painter(), super::Icon::Info, at, quiet);
    ui.painter().add(Shape::galley(
        pos2(rect.left() + left, rect.top() + space::M),
        words,
        ink,
    ));
    rect
}

/// The host's update, one press away: a tile across the page.
pub fn update_banner(ui: &mut Ui, id: Id, label: &str, detail: &str) -> Response {
    let width = ui.available_width().max(120.0);
    let response = card(
        ui,
        id,
        width,
        &Card {
            icon: Some(Icon::Download),
            label,
            state: Some(detail),
            on: None,
            cap: None,
        },
    );
    let (enabled, said) = (ui.is_enabled(), format!("{label}, {detail}"));
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, &said));
    response
}

/// One of several choices of which one is current, as a row on the page: the current one on the neutral
/// selected fill. `state` is the word at its end.
pub fn option(ui: &mut Ui, id: Id, label: &str, state: Option<&str>, current: bool) -> Response {
    let (ink, quiet) = inks();
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), menu_style::row_height(ui)),
        Sense::hover(),
    );
    let mut response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let (r, mut shapes) = (
        f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
        Vec::new(),
    );
    if current {
        super::Tone::Selected.paint(&mut shapes, ui.ctx(), rect, r);
    } else {
        menu_style::card(&mut shapes, ui.ctx(), rect, r);
    }
    super::lift_shapes(
        &mut shapes,
        ui.ctx(),
        rect,
        r,
        ui.is_enabled() && response.hovered(),
        ui.is_enabled() && response.is_pointer_button_down_on(),
    );
    ui.painter().extend(shapes);
    let state = state.map(|state| line(ui, state, regular(text::LABEL), quiet, 104.0));
    let state_w = state.as_ref().map_or(0.0, |g| g.size().x + space::M);
    let words = line(
        ui,
        label,
        semibold(text::CONTROL),
        ink,
        rect.width() - 2.0 * PAD_X - state_w,
    );
    if words.elided {
        response = response.on_hover_text(label);
    }
    ui.painter().galley(
        pos2(rect.left() + PAD_X, rect.center().y - words.size().y / 2.0),
        words,
        ink,
    );
    if let Some(state) = state {
        ui.painter().galley(
            pos2(
                rect.right() - PAD_X - state.size().x,
                rect.center().y - state.size().y / 2.0,
            ),
            state,
            quiet,
        );
    }
    super::focus_ring(
        ui,
        rect,
        &response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::selected(egui::Role::RadioButton, enabled, current, label));
    response
}
