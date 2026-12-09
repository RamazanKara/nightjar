//! The Control Center's Obsidian Ruby cards and quiet rows: spacious 2-column horizontal pill
//! cards (left icon, stacked title + state subtitle, trailing chevron or hotkey cap) with Smoked
//! Obsidian surfaces (`#181B24` + 1 px `#232836` hairline), Ruby Soft active state (`#2F141E` +
//! 1 px `#5C2236` hairline + `#FF7596` accent), wide slider card, status rows, and ruby-accented
//! notices. Night-locked over video; high contrast uses solid black, white inks, and 2 px rims.

use std::sync::Arc;

use egui::{pos2, vec2, Color32, FontId, Galley, Id, Margin, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo};

use crate::glyphs::{self, Icon};
use crate::theme::{obsidian_ruby as ob, regular, semibold, text};

/// Between two cards, across and down.
pub const GAP: f32 = 10.0;
/// Cards to a row: spacious 2-column grid matching the 4-tab drawer proportions.
pub const COLUMNS: usize = 2;
/// Standard horizontal pill card height.
pub const CARD_H: f32 = 62.0;
/// A status row's height.
pub const ROW: f32 = 40.0;
const RADIUS: u8 = 16;
const PAD_X: f32 = 14.0;
const PAD_Y: f32 = 11.0;
const ICON: f32 = 20.0;
const ICON_GAP: f32 = 11.0;

/// The label's ink and the quieter one of the line under it. High contrast takes white for both.
pub fn inks() -> (Color32, Color32) {
    if crate::theme::high_contrast() {
        (Color32::WHITE, Color32::WHITE)
    } else {
        (ob::DRAWER_LABEL, ob::DRAWER_LABEL_SECONDARY)
    }
}

/// Accessible ruby accent ink for active icons, active states, and highlights on dark surfaces.
pub fn ruby_ink() -> Color32 {
    if crate::theme::high_contrast() {
        ob::HC_RUBY_TEXT
    } else {
        ob::RUBY_TEXT
    }
}

/// Solid Rubylight Ruby fill accent for selected tabs and notice bars.
pub fn ruby_fill() -> Color32 {
    if crate::theme::high_contrast() {
        ob::HC_RUBY_FILL
    } else {
        ob::RUBY_FILL
    }
}

/// A card's fill and rim: Ruby Soft while `on`, Smoked Obsidian at rest.
/// High contrast is solid black with a 2 px rim (ruby-tinted while `on`).
pub fn card_colors(on: bool) -> (Color32, Color32, f32) {
    match (crate::theme::high_contrast(), on) {
        (true, true) => (Color32::BLACK, ob::HC_RUBY_TEXT, 2.0),
        (true, false) => (Color32::BLACK, ob::GLASS_SOLID_RIM, 2.0),
        (false, true) => (ob::DRAWER_CARD_ACTIVE_FILL, ob::DRAWER_CARD_ACTIVE_RIM, 1.0),
        (false, false) => (ob::DRAWER_CARD_FILL, ob::DRAWER_CARD_RIM, 1.0),
    }
}

/// One line of `text` no wider than `width`, cut with an ellipsis.
pub fn line(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    ui.painter().layout_job(job)
}

/// `text` in at most `rows` lines no wider than `width`, the last cut with an ellipsis.
pub fn lines(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    job.wrap.max_rows = rows;
    ui.painter().layout_job(job)
}

/// The card surface under a control: fill, the lift of a pointer, 1 px hairline rim and focus ring.
/// Strictly zero stream-time blur.
pub fn surface(ui: &Ui, rect: Rect, on: bool, response: &Response) {
    let (fill, rim, width) = card_colors(on);
    ui.painter().rect_filled(rect, RADIUS, fill);
    let mut lift = Vec::new();
    super::lift_shapes(&mut lift, ui.ctx(), rect, f32::from(RADIUS), response.hovered(), response.is_pointer_button_down_on());
    ui.painter().extend(lift);
    if crate::theme::high_contrast() {
        ui.painter().rect_stroke(rect, RADIUS, Stroke::new(width, rim), StrokeKind::Inside);
    } else {
        let top_y = rect.top();
        let h = rect.height().max(1.0);
        let top_rim = if on {
            ob::RUBY_TEXT.gamma_multiply(0.45)
        } else {
            ob::DRAWER_PANEL_RIM_TOP
        };
        let mut rim_shapes = Vec::new();
        super::glass::rim(&mut rim_shapes, ui.ctx(), rect, f32::from(RADIUS), width, &|p| {
            let t = ((p.y - top_y) / h).clamp(0.0, 1.0);
            top_rim.lerp_to_gamma(rim, t)
        });
        ui.painter().extend(rim_shapes);
    }
    super::focus_ring(ui, rect, response, RADIUS);
}

/// What a card shows.
#[derive(Clone, Copy, Debug)]
pub struct Card<'a> {
    pub icon: Icon,
    pub label: &'a str,
    /// The line under the label: On or Off, a value, a shortcut's keys.
    pub state: Option<&'a str>,
    /// Some for a switch, and how it stands.
    pub on: Option<bool>,
    /// The controller button the user gave it, at the trailing edge.
    pub cap: Option<&'a str>,
}

/// A spacious horizontal pill card `width` wide: left icon, middle title + optional state,
/// trailing hotkey cap or subtle chevron.
pub fn card(ui: &mut Ui, id: Id, width: f32, card: &Card<'_>) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(width, CARD_H), Sense::hover());
    let mut response = ui.interact(rect, id, Sense::click());
    let on = card.on == Some(true);
    surface(ui, rect, on, &response);
    let (ink, quiet) = inks();
    let accent = ruby_ink();
    let icon_color = if on { accent } else { quiet };
    let icon_rect = Rect::from_center_size(pos2(rect.left() + PAD_X + ICON / 2.0, rect.center().y), vec2(ICON, ICON));
    glyphs::icon(ui.painter(), icon_rect, card.icon, icon_color);

    // Trailing hotkey cap or quiet action chevron (matches ref-menu.png proportions).
    let trail_w = if let Some(cap) = card.cap {
        let cap_g = line(ui, cap, semibold(text::CAPTION), quiet, 42.0);
        let pill_w = cap_g.size().x + 10.0;
        let pill = Rect::from_center_size(pos2(rect.right() - PAD_X - pill_w / 2.0, rect.center().y), vec2(pill_w, 20.0));
        ui.painter().rect_stroke(pill, 6, Stroke::new(1.0, ob::NIGHT_OUTLINE_VARIANT), StrokeKind::Inside);
        ui.painter().galley(pill.center() - cap_g.size() / 2.0, cap_g, quiet);
        pill_w + 8.0
    } else if card.on.is_none() {
        let c = pos2(rect.right() - PAD_X - 3.0, rect.center().y);
        ui.painter().add(Shape::line(
            vec![c + vec2(-2.5, -4.5), c + vec2(2.0, 0.0), c + vec2(-2.5, 4.5)],
            Stroke::new(1.5, quiet.gamma_multiply(0.75)),
        ));
        12.0
    } else {
        0.0
    };

    let text_left = icon_rect.right() + ICON_GAP;
    let text_w = (rect.right() - PAD_X - trail_w - text_left).max(40.0);
    let label = line(ui, card.label, semibold(text::LABEL), ink, text_w);
    let mut elided = false;
    match card.state {
        Some(state) => {
            let state_ink = if on { accent } else { quiet };
            let state_g = line(ui, state, regular(text::CAPTION), state_ink, text_w);
            let label = if label.elided {
                let wrapped = lines(ui, card.label, semibold(text::LABEL), ink, text_w, 2);
                if wrapped.size().y + 1.0 + state_g.size().y <= CARD_H - 8.0 { wrapped } else { label }
            } else {
                label
            };
            elided = label.elided || state_g.elided;
            let gap = if label.rows.len() > 1 { 1.0 } else { 2.0 };
            let total_h = label.size().y + gap + state_g.size().y;
            let top = rect.center().y - total_h / 2.0;
            ui.painter().galley(pos2(text_left, top), label, ink);
            ui.painter().galley(pos2(text_left, top + total_h - state_g.size().y), state_g, state_ink);
        }
        None => {
            if label.elided {
                let wrapped = lines(ui, card.label, semibold(text::LABEL), ink, text_w, 2);
                elided = wrapped.elided;
                ui.painter().galley(pos2(text_left, rect.center().y - wrapped.size().y / 2.0), wrapped, ink);
            } else {
                ui.painter().galley(pos2(text_left, rect.center().y - label.size().y / 2.0), label, ink);
            }
        }
    }
    if elided {
        let tip = match card.state {
            Some(state) => format!("{} — {state}", card.label),
            None => card.label.to_owned(),
        };
        response = response.on_hover_text(tip);
    }
    let (enabled, name, switch) = (ui.is_enabled(), card.label.to_owned(), card.on);
    response.widget_info(|| match switch {
        Some(on) => WidgetInfo::selected(egui::Role::CheckBox, enabled, on, &name),
        None => WidgetInfo::labeled(egui::Role::Button, enabled, &name),
    });
    response
}

/// How wide a card is in `ui`, [`COLUMNS`] to a row.
pub fn card_width(ui: &Ui) -> f32 {
    let columns = COLUMNS as f32;
    ((ui.available_width() - GAP * (columns - 1.0)) / columns).floor()
}

/// Lays `count` cards out [`COLUMNS`] to a row; `draw` draws the one at an index, as wide as it is told.
pub fn grid(ui: &mut Ui, count: usize, mut draw: impl FnMut(&mut Ui, usize, f32)) {
    let width = card_width(ui);
    for row in 0..count.div_ceil(COLUMNS) {
        if row > 0 {
            ui.add_space(GAP - ui.spacing().item_spacing.y);
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = GAP;
            for index in row * COLUMNS..count.min((row + 1) * COLUMNS) {
                draw(ui, index, width);
            }
        });
    }
}

/// Paints a card's surface behind what `add` laid out, once its size is known.
fn framed<R>(ui: &mut Ui, margin: Margin, radius: u8, add: impl FnOnce(&mut Ui) -> R) -> (R, Rect) {
    let place = ui.painter().add(Shape::Noop);
    let inner = egui::Frame::new().inner_margin(margin).show(ui, |ui| {
        let w = ui.available_width().max(80.0);
        ui.set_width(w);
        ui.set_max_width(w);
        add(ui)
    });
    let rect = inner.response.rect;
    let (fill, rim, width) = card_colors(false);
    let shapes = vec![
        Shape::rect_filled(rect, radius, fill),
        Shape::rect_stroke(rect, radius, Stroke::new(width, rim), StrokeKind::Inside),
    ];
    ui.painter().set(place, Shape::Vec(shapes));
    (inner.inner, rect)
}

/// A wide card across the page: its icon, label and live value readout on one line, and under it
/// what `add` draws (the live bitrate slider track).
pub fn wide<R>(ui: &mut Ui, icon: Icon, label: &str, value: Option<&str>, add: impl FnOnce(&mut Ui) -> R) -> R {
    let (inner, _) = framed(ui, Margin::symmetric(PAD_X as i8, PAD_Y as i8), RADIUS, |ui| {
        ui.set_min_height(CARD_H - 2.0 * PAD_Y);
        let (ink, quiet) = inks();
        let width = ui.available_width();
        let room = (width - ICON - ICON_GAP).max(40.0);
        let value_g = value.map(|value| line(ui, value, semibold(text::CAPTION), ruby_ink(), (room * 0.45).max(32.0)));
        let value_w = value_g.as_ref().map_or(0.0, |g| g.size().x + GAP);
        let label_g = line(ui, label, semibold(text::LABEL), ink, (room - value_w).max(40.0));
        let row_h = ICON.max(label_g.size().y).max(value_g.as_ref().map_or(0.0, |g| g.size().y));
        let (rect, _) = ui.allocate_exact_size(vec2(width, row_h), Sense::hover());
        let middle = rect.center().y;
        glyphs::icon(ui.painter(), Rect::from_center_size(pos2(rect.left() + ICON / 2.0, middle), vec2(ICON, ICON)), icon, quiet);
        ui.painter().galley(pos2(rect.left() + ICON + ICON_GAP, middle - label_g.size().y / 2.0), label_g, ink);
        if let Some(g) = value_g {
            ui.painter().galley(pos2(rect.right() - g.size().x, middle - g.size().y / 2.0), g, ruby_ink());
        }
        ui.add_space(4.0);
        // A slider's track takes what its label and value leave of the card (theme::slider).
        add(ui)
    });
    inner
}

/// A row whose control is too wide to sit beside its label in the dock (a list): the label with
/// its icon, and under it the control, lined up with the label. `add` is told the width it has.
pub fn stacked<R>(ui: &mut Ui, icon: Icon, label: &str, add: impl FnOnce(&mut Ui, f32) -> R) -> R {
    crate::menu_style::row(ui, icon, label, |_| {});
    ui.horizontal(|ui| {
        ui.add_space(2.0 * crate::menu_style::PAD + ICON - ui.spacing().item_spacing.x);
        let width = (ui.available_width() - crate::menu_style::PAD).max(96.0);
        add(ui, width)
    })
    .inner
}

/// A read-only line of status: what it is on the left, how it stands on the right. Not a control,
/// so focus passes over it. Answers where it was drawn.
pub fn status_row(ui: &mut Ui, icon: Icon, label: &str, value: &str) -> Rect {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    let (ink, quiet) = inks();
    let middle = rect.center().y;
    glyphs::icon(ui.painter(), Rect::from_center_size(pos2(rect.left() + PAD_X + ICON / 2.0, middle), vec2(ICON, ICON)), icon, quiet);
    let room = rect.width() - 3.0 * PAD_X - ICON - GAP;
    let value = line(ui, value, semibold(text::LABEL), ink, room * 0.45);
    let label = line(ui, label, regular(text::LABEL), quiet, room - value.size().x);
    ui.painter().galley(pos2(rect.left() + 2.0 * PAD_X + ICON, middle - label.size().y / 2.0), label, quiet);
    ui.painter().galley(pos2(rect.right() - PAD_X - value.size().x, middle - value.size().y / 2.0), value, ink);
    rect
}

/// A quiet notice at the top of a page: something the stream said that still holds. A Rubylight Ruby
/// bar marks it; the text wraps. Answers where it was drawn.
pub fn notice_row(ui: &mut Ui, text_: &str) -> Rect {
    let margin = Margin { left: 20, right: 12, top: 10, bottom: 10 };
    let (_, rect) = framed(ui, margin, 12, |ui| {
        ui.add(egui::Label::new(RichText::new(text_).font(regular(text::CAPTION)).color(inks().1)).wrap());
    });
    let bar = Rect::from_min_max(pos2(rect.left() + 9.0, rect.top() + 10.0), pos2(rect.left() + 12.0, rect.bottom() - 10.0));
    ui.painter().rect_filled(bar, 2, if crate::theme::high_contrast() { ruby_ink() } else { ruby_fill() });
    rect
}

/// Actionable Obsidian Ruby banner for one-tap in-stream host updates: soft ruby surface, download
/// icon, stacked title + detail subtitle, trailing chevron, full focus ring, and >= 54 px height.
pub fn update_banner(ui: &mut Ui, id: Id, label: &str, detail: &str) -> Response {
    let width = ui.available_width().max(120.0);
    let height = 56.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let mut response = ui.interact(rect, id, Sense::click());
    surface(ui, rect, true, &response);
    let (ink, quiet) = inks();
    let accent = ruby_ink();
    let icon_rect = Rect::from_center_size(pos2(rect.left() + PAD_X + ICON / 2.0, rect.center().y), vec2(ICON, ICON));
    glyphs::icon(ui.painter(), icon_rect, Icon::Download, accent);

    let c = pos2(rect.right() - PAD_X - 3.0, rect.center().y);
    ui.painter().add(Shape::line(
        vec![c + vec2(-2.5, -4.5), c + vec2(2.0, 0.0), c + vec2(-2.5, 4.5)],
        Stroke::new(1.5, accent.gamma_multiply(0.9)),
    ));

    let text_left = icon_rect.right() + ICON_GAP;
    let text_w = (rect.right() - PAD_X - 14.0 - text_left).max(40.0);
    let title_g = line(ui, label, semibold(text::LABEL), ink, text_w);
    let detail_g = line(ui, detail, regular(text::CAPTION), quiet, text_w);
    let elided = title_g.elided || detail_g.elided;
    let total_h = title_g.size().y + 2.0 + detail_g.size().y;
    let top = rect.center().y - total_h / 2.0;
    ui.painter().galley(pos2(text_left, top), title_g, ink);
    ui.painter().galley(pos2(text_left, top + total_h - detail_g.size().y), detail_g, quiet);
    if elided {
        response = response.on_hover_text(format!("{label} — {detail}"));
    }
    let (enabled, said) = (ui.is_enabled(), format!("{label}, {detail}"));
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, &said));
    response
}
