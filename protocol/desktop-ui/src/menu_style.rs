//! The rows, tiles, buttons and captions of the stream's own pages: the Control Center's modules, its
//! sub-pages, the shortcut sheet and the Session page. What is done at once is a tile with its icon
//! ([`action`], [`explained`]). What opens more is a row on the panel itself, its label at the left and
//! a chevron at the right ([`lead`], [`opens`], [`fold`]); a setting is a row too. Everything here is
//! drawn only while a menu is open; a closed menu costs the stream nothing: no blur, no layer, no
//! texture bound.
//!
//! The states follow the launcher's: hover and press lift a control, and keyboard or controller focus
//! is the one ring around it, so nothing moves.

use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, Response, RichText, Sense,
    Shape, Ui, Vec2, vec2,
};

use crate::config::GamepadQuitCombo;
use crate::glyphs::{self, Icon, Piece, Style};
use crate::shortcuts::{self, Action, Chord, Scope};
use crate::strings::tr;
use crate::theme::{
    ERROR, ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE, high_contrast, obsidian_ruby as ob, radius,
    regular, semibold, shade, space, text,
};
use crate::ui::{
    Face, Icon as Line, Size, Tone, button_in, control_center::is_close,
    control_center_cards as cards, design_tokens as t, focus_ring, glass, name_for_readers, toggle,
};

/// How far a row's label and control stand in from the page's edges.
pub const PAD: f32 = 4.0;
/// Above and below a row's words, where they take more than one line.
const ROW_AIR: f32 = 10.0;

/// Minimum height of a row or a way out: what a finger needs, or less where the Control Center stands
/// close for a mouse or a controller.
pub(crate) fn row_height(ui: &Ui) -> f32 {
    if is_close(ui.ctx()) {
        40.0
    } else {
        t::LAYOUT_TOUCH_MIN
    }
}

/// The size of a chevron.
const ICON: f32 = 20.0;
/// A row's hover fill reaches past the row, so the words keep some air inside it.
const HOVER_OUT: f32 = 4.0;
/// Between two buttons side by side.
pub const TILE_GAP: f32 = cards::GAP;

/// A group's caption: what the rows under it are about.
pub fn caption(ui: &mut Ui, label: &str) {
    ui.add_space(space::M);
    words(ui, label, semibold(text::LABEL), *ON_SURFACE_VARIANT);
    ui.add_space(space::XS);
}

/// The name of a thing that has more than a row to itself (a guest, a USB device), over its facts and
/// its buttons.
pub fn name(ui: &mut Ui, label: &str) {
    ui.add_space(space::S);
    words(ui, label, label_font(), *ON_SURFACE);
}

/// Buttons side by side in line with the rows' labels, on to the next line where they have to.
pub fn buttons<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new()
        .inner_margin(Margin {
            left: PAD as i8,
            right: PAD as i8,
            top: 4,
            bottom: 4,
        })
        .show(ui, |ui| {
            let w = ui.available_width().max(40.0);
            ui.set_width(w);
            ui.set_max_width(w);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(space::S, space::S);
                add(ui)
            })
            .inner
        })
        .inner
}

/// Wrapped words across the page, in line with the rows' labels.
fn words(ui: &mut Ui, words: &str, font: egui::FontId, color: Color32) {
    Frame::new()
        .inner_margin(Margin::symmetric(PAD as i8, 0))
        .show(ui, |ui| {
            let w = ui.available_width().max(40.0);
            ui.set_width(w);
            ui.set_max_width(w);
            ui.add(egui::Label::new(RichText::new(words).font(font).color(color)).wrap());
        });
}

/// Rows that belong together. They stand on the page itself; what sets them apart is the space around
/// them.
pub fn group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let w = ui.available_width().max(80.0);
    ui.vertical(|ui| {
        ui.set_width(w);
        ui.set_max_width(w);
        add(ui)
    })
    .inner
}

/// The quiet fill of something that stands on the panel by itself: one flat step over it, or black
/// with an edge in high contrast.
pub(crate) fn card(shapes: &mut Vec<Shape>, ctx: &egui::Context, rect: Rect, r: f32) {
    if high_contrast() {
        glass::solid(shapes, ctx, rect, r, ob::GLASS_SOLID_FILL);
        glass::rim(shapes, ctx, rect, r, 2.0, &|_| ob::GLASS_SOLID_RIM);
    } else {
        glass::solid(
            shapes,
            ctx,
            rect,
            crate::theme::plugin::corner(r),
            crate::theme::plugin::ink(ob::DRAWER_CARD_FILL, crate::theme::SURFACE_HIGH),
        );
    }
}

/// A row's fill for its state: none at rest, a tint on hover, a stronger one while pressed.
fn fill(ui: &Ui, response: &Response) -> Color32 {
    if !ui.is_enabled() {
        Color32::TRANSPARENT
    } else if response.is_pointer_button_down_on() {
        shade::TINT_SEG_ON_FILL.get()
    } else if crate::ui::safe_area::shows_hover(ui.ctx(), response.hovered()) {
        shade::TINT_CONTROL_FILL.get()
    } else {
        Color32::TRANSPARENT
    }
}

/// The focus ring: the launcher's one ring around `rect`.
pub fn ring(ui: &Ui, rect: Rect, response: &Response, corner: u8) {
    focus_ring(ui, rect, response, corner);
}

fn label_font() -> egui::FontId {
    semibold(text::BODY)
}

/// How wide a row's label is on one line.
pub(crate) fn name_width(ui: &Ui, label: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(label.to_owned(), label_font(), Color32::PLACEHOLDER)
        .size()
        .x
}

/// What a row shows at its right edge.
#[derive(Clone, Copy)]
enum Trail<'a> {
    None,
    /// A shortcut, as quiet text the way desktop menus show them.
    Keys(&'a str),
    /// A fold's chevron, down when open.
    Fold(bool),
    /// One level down, and the controller button that also goes there.
    Page(Option<&'a str>),
}

/// An action row: its label and what it trails, across the page. The label wraps if the row is too
/// narrow for it (German), and the row grows.
fn action_row(
    ui: &mut Ui,
    id: Option<egui::Id>,
    glyph: Option<Line>,
    label: &str,
    trail: Trail<'_>,
    ink: Color32,
) -> Response {
    let width = ui.available_width();
    let left = PAD
        + if glyph.is_some() {
            ICON + space::S
        } else {
            0.0
        };
    let room = (width - left - PAD).max(40.0);
    let quiet = *ON_SURFACE_VARIANT;
    let keys = match trail {
        Trail::Keys(keys) => {
            Some(
                ui.painter()
                    .layout(keys.to_owned(), regular(text::LABEL), quiet, room),
            )
        }
        _ => None,
    };
    let trail_w = match (&keys, trail) {
        (Some(g), _) => g.size().x + space::M,
        (None, Trail::Fold(_) | Trail::Page(None)) => ICON + space::S,
        (None, Trail::Page(Some(_))) => ICON + 5.0 * space::M,
        _ => 0.0,
    };
    let lay = |room: f32| {
        ui.painter()
            .layout(label.to_owned(), label_font(), ink, room.max(40.0))
    };
    let galley = lay(room - trail_w);
    // Keep a translated shortcut with its action. A long chord beside a wrapped
    // label otherwise leaves as little as a single word on each line.
    let stacked = keys.is_some() && (galley.rows.len() > 1 || galley.size().x + trail_w > room);
    let (galley, keys_h) = if stacked {
        (lay(room), keys.as_ref().map_or(0.0, |g| g.size().y + 2.0))
    } else {
        (galley, 0.0)
    };
    let height = (galley.size().y + keys_h + 2.0 * ROW_AIR).max(row_height(ui));
    let (rect, response) = match id {
        Some(id) => {
            let (_, rect) = ui.allocate_space(vec2(width, height));
            (rect, ui.interact(rect, id, Sense::click()))
        }
        None => ui.allocate_exact_size(vec2(width, height), Sense::click()),
    };
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let painter = ui.painter();
    painter.rect_filled(
        rect.expand2(vec2(HOVER_OUT, 0.0)),
        CornerRadius::same(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
        fill(ui, &response),
    );
    let middle = rect.center().y;
    let icon_at = |x: f32| Rect::from_center_size(Pos2::new(x, middle), Vec2::splat(ICON));
    if let Some(glyph) = glyph {
        cards::line_icon(
            painter,
            glyph,
            icon_at(rect.left() + PAD + ICON / 2.0),
            quiet,
        );
    }
    painter.galley(
        Pos2::new(
            rect.left() + left,
            middle - (galley.size().y + keys_h) / 2.0,
        ),
        galley,
        ink,
    );
    let end = rect.right() - PAD;
    let chevron = icon_at(end - ICON / 2.0);
    match trail {
        Trail::Keys(_) => {
            if let Some(g) = keys {
                let at = if stacked {
                    Pos2::new(rect.left() + left, rect.bottom() - ROW_AIR - g.size().y)
                } else {
                    Pos2::new(end - g.size().x, middle - g.size().y / 2.0)
                };
                painter.galley(at, g, quiet);
            }
        }
        Trail::Fold(open) => {
            let glyph = if open { Line::Down } else { Line::Right };
            cards::line_icon(painter, glyph, chevron, quiet);
        }
        Trail::Page(cap) => {
            cards::line_icon(painter, Line::Right, chevron, quiet);
            if let Some(name) = cap {
                cards::cap(ui, Pos2::new(chevron.left() - space::S, middle), name);
            }
        }
        Trail::None => {}
    }
    ring(
        ui,
        rect,
        &response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
    response
}

fn keys_named_id() -> egui::Id {
    egui::Id::unique("menu-keys-named")
}

/// Whether the menu's rows name the keys that do them: where a keyboard is in hand
/// (`InputSource::names_keys`), set by the menu's owner each frame; named until it says.
pub fn set_keys_named(ctx: &egui::Context, named: bool) {
    ctx.data_mut(|d| d.insert_temp(keys_named_id(), named));
}

fn stream_keys(ui: &Ui, shortcut: Option<Action>) -> Option<String> {
    let named = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(keys_named_id()))
        .unwrap_or(true);
    shortcut
        .filter(|_| named)
        .and_then(|a| shortcuts::chord_for(Scope::Stream, a))
        .map(Chord::text)
}

/// A name with the keys that do the same, as a screen reader says it.
fn with_keys(label: &str, keys: Option<&str>) -> String {
    keys.map_or_else(|| label.to_owned(), |keys| format!("{label}, {keys}"))
}

/// A tile's least height across the page, over a row's.
const ACTION_OVER_ROW: f32 = 8.0;

/// Something that is done at once: a tile across the page with its icon and its name, and `detail`, what
/// comes of it, under the name. All of it takes the press, and it grows with its words.
fn tile_row(ui: &mut Ui, glyph: Icon, label: &str, detail: Option<&str>, ink: Color32) -> Response {
    tile_row_as(ui, None, glyph, label, detail, ink)
}

/// What sets a line of a list of tiles apart from a [`tile_row`]. It is as high as the tiles of the grid.
struct Listed {
    id: egui::Id,
    /// Without a press it only says something, and the focus passes it by.
    press: bool,
}

fn tile_row_as(
    ui: &mut Ui,
    line: Option<Listed>,
    glyph: Icon,
    label: &str,
    detail: Option<&str>,
    ink: Color32,
) -> Response {
    ui.add_space((TILE_GAP - ui.spacing().item_spacing.y).max(0.0));
    let width = ui.available_width();
    let left = cards::PAD_X + cards::ICON + cards::ICON_GAP;
    let room = (width - left - cards::PAD_X).max(40.0);
    let quiet = *ON_SURFACE_VARIANT;
    let name = ui
        .painter()
        .layout(label.to_owned(), label_font(), ink, room);
    let detail = detail.map(|detail| {
        ui.painter()
            .layout(detail.to_owned(), regular(text::LABEL), quiet, room)
    });
    let detail_h = detail.as_ref().map_or(0.0, |g| g.size().y + 2.0);
    let least = match line {
        Some(_) => cards::height(ui.ctx()),
        None => row_height(ui) + ACTION_OVER_ROW,
    };
    let height = (name.size().y + detail_h + 2.0 * ROW_AIR).max(least);
    let press = line.as_ref().is_none_or(|line| line.press);
    let (rect, mut response) = match line {
        Some(Listed { id, press }) => {
            let (_, rect) = ui.allocate_space(vec2(width, height));
            let sense = if press {
                Sense::click()
            } else {
                Sense::hover()
            };
            (rect, ui.interact(rect, id, sense))
        }
        None => ui.allocate_exact_size(vec2(width, height), Sense::click()),
    };
    if press {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        cards::surface(ui, rect, false, &response);
    }
    let icon = Rect::from_center_size(
        Pos2::new(
            rect.left() + cards::PAD_X + cards::ICON / 2.0,
            rect.center().y,
        ),
        Vec2::splat(cards::ICON),
    );
    glyphs::icon(ui.painter(), icon, glyph, *ON_SURFACE);
    let top = rect.center().y - (name.size().y + detail_h) / 2.0;
    let under = top + name.size().y + 2.0;
    ui.painter()
        .galley(Pos2::new(rect.left() + left, top), name, ink);
    if let Some(detail) = detail {
        // Why something can't be done now stays as readable as the rest.
        let mut painter = ui.painter().clone();
        painter.set_opacity(1.0);
        painter.galley(Pos2::new(rect.left() + left, under), detail, quiet);
    }
    response
}

/// Room under a main button for the ring it wears with the focus, and a little more.
pub fn clear_ring(ui: &mut Ui) {
    let gap = glass::focus_reach(ui.ctx()) + 4.0;
    ui.add_space((gap - ui.spacing().item_spacing.y).max(0.0));
}

fn say_button(ui: &Ui, response: &Response, said: &str) {
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, said));
}

/// An action: a tile across the page. The keys that do it in a stream show on hover and are read out.
pub fn action(ui: &mut Ui, glyph: Icon, label: &str, shortcut: Option<Action>) -> Response {
    let keys = stream_keys(ui, shortcut);
    let response = tile_row(ui, glyph, label, None, *ON_SURFACE);
    say_button(ui, &response, &with_keys(label, keys.as_deref()));
    match keys {
        Some(keys) => response.on_hover_text(keys),
        None => response,
    }
}

/// [`action`] that says under its name what comes of it, or why it can't be done now. `ends` puts the
/// name in the error colour: it ends something on the PC.
pub fn explained(ui: &mut Ui, glyph: Icon, label: &str, detail: &str, ends: bool) -> Response {
    let ink = if ends { *ERROR } else { *ON_SURFACE };
    let response = tile_row(ui, glyph, label, Some(detail), ink);
    say_button(ui, &response, label);
    name_for_readers(ui, &response, label, detail);
    response
}

/// A line of a list, known by `id`, as high as the grid's tiles. `action` is what a press does; without
/// one the line only says `label`.
pub fn list_line(
    ui: &mut Ui,
    id: egui::Id,
    glyph: Icon,
    label: &str,
    action: Option<&str>,
) -> Response {
    let press = action.is_some();
    let line = Some(Listed { id, press });
    let response = tile_row_as(ui, line, glyph, label, action, *ON_SURFACE);
    match action {
        Some(action) => {
            say_button(ui, &response, label);
            name_for_readers(ui, &response, label, action);
        }
        None => response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label)),
    }
    response
}

/// A row that opens more about one of a list (a shortcut to edit, a command to run). `keys` are read out
/// with its name and show on hover.
pub fn opens(ui: &mut Ui, label: &str, keys: Option<&str>) -> Response {
    let response = action_row(ui, None, None, label, Trail::Page(None), *ON_SURFACE);
    say_button(ui, &response, &with_keys(label, keys));
    match keys {
        Some(keys) => response.on_hover_text(keys),
        None => response,
    }
}

/// The way back at the top of a page one level down, with the key that also goes back.
pub fn back(ui: &mut Ui, label: &str, keys: Option<&str>) -> Response {
    let trail = keys.map_or(Trail::None, Trail::Keys);
    let response = action_row(ui, None, Some(Line::Back), label, trail, *ON_SURFACE);
    say_button(ui, &response, &with_keys(label, keys));
    response
}

/// A row that opens a page one level down, known by `id` wherever it stands. `cap` is the controller
/// button that also opens it; the keys of `shortcut` show on hover and are read out.
pub fn lead(
    ui: &mut Ui,
    id: egui::Id,
    label: &str,
    cap: Option<&str>,
    shortcut: Option<Action>,
) -> Response {
    let keys = stream_keys(ui, shortcut);
    let response = action_row(ui, Some(id), None, label, Trail::Page(cap), *ON_SURFACE);
    say_button(ui, &response, &with_keys(label, keys.as_deref()));
    match keys {
        Some(keys) => response.on_hover_text(keys),
        None => response,
    }
}

/// The type of a button whose words are too long for the usual one.
const NARROW: Size = Size {
    height: Size::CONTROL.height,
    pad: 14.0,
    font: text::LABEL,
};

/// The look of a button `width` wide: words that do not fit first give up their icon, then a size.
/// The flag says they are cut even so.
fn fitting<'a>(
    ui: &Ui,
    width: f32,
    icon: Option<Line>,
    label: &'a str,
    tone: Tone,
) -> (Face<'a>, bool) {
    /// The air a button keeps at each side of words that fill it.
    const AIR: f32 = 10.0;
    for (icon, size) in [(icon, Size::CONTROL), (None, Size::CONTROL), (None, NARROW)] {
        let face = Face::new(icon, label, tone, size);
        if face.width(ui) - 2.0 * (size.pad - AIR) <= width {
            return (face, false);
        }
    }
    (Face::new(None, label, tone, NARROW), true)
}

/// One of the buttons side by side under a page, `width` wide: Disconnect quiet, ending something on
/// the PC in danger's tone. The keys that do it show on hover and are read out with the label.
pub fn exit_button(
    ui: &mut Ui,
    width: f32,
    glyph: Option<Icon>,
    label: &str,
    keys: Option<&str>,
    tone: Tone,
) -> Response {
    let (id, rect) = ui.allocate_space(vec2(width, row_height(ui)));
    let (face, cut) = fitting(ui, width, glyph.and_then(glyphs::shared_line), label, tone);
    let said = with_keys(label, keys);
    let enabled = ui.is_enabled();
    let response = button_in(ui, rect, id, face.said(&said), enabled);
    match keys {
        Some(keys) => response.on_hover_text(keys),
        None if cut => response.on_hover_text(label),
        None => response,
    }
}

/// A fold: a row that opens what is under it (a slider, a report, a list), its body lined up with
/// the label. Returns what the body returned, while open.
pub fn fold<R>(ui: &mut Ui, id: &str, label: &str, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let id = ui.make_persistent_id(id);
    let mut state =
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false);
    let open = state.is_open();
    let response = action_row(ui, None, None, label, Trail::Fold(open), *ON_SURFACE);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::DisclosureTriangle, ui.is_enabled(), open, label)
    });
    if response.clicked() {
        state.toggle(ui);
    }
    state
        .show_body_unindented(ui, |ui| {
            Frame::new()
                .inner_margin(Margin {
                    left: PAD as i8,
                    right: PAD as i8,
                    top: 4,
                    bottom: 12,
                })
                .show(ui, |ui| {
                    let w = ui.available_width().max(40.0);
                    ui.set_width(w);
                    ui.set_max_width(w);
                    add(ui)
                })
                .inner
        })
        .map(|r| r.inner)
}

/// A row: its label left, its control (a list, a slider) right. Long labels wrap cleanly inside the
/// space left of `control`, and the row grows to fit.
pub fn row<R>(ui: &mut Ui, label: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    ui.allocate_ui_with_layout(
        vec2(width, row_height(ui)),
        Layout::right_to_left(Align::Center),
        |ui| {
            ui.set_min_width(width);
            ui.set_max_width(width);
            ui.spacing_mut().item_spacing.x = space::S;
            ui.add_space(PAD);
            let before = ui.cursor().right();
            let out = control(ui);
            if (before - ui.cursor().right()).abs() > 0.5 {
                ui.add_space(space::M - space::S);
            }
            let left_w = ui.available_width().max(PAD + 40.0);
            let galley = ui.painter().layout(
                label.to_owned(),
                label_font(),
                *ON_SURFACE,
                (left_w - PAD).max(40.0),
            );
            let height = (galley.size().y + 2.0 * ROW_AIR).max(row_height(ui));
            let (rect, _) = ui.allocate_exact_size(vec2(left_w, height), Sense::hover());
            ui.painter().galley(
                Pos2::new(rect.left() + PAD, rect.center().y - galley.size().y / 2.0),
                galley,
                *ON_SURFACE,
            );
            out
        },
    )
    .inner
}

/// A switch row, as the launcher's settings have them; the response says when it changed. The label
/// keeps clear of the switch and wraps, and the row grows with it. `_glyph` is what webOS still
/// passes; a row is words alone.
pub fn switch(ui: &mut Ui, _glyph: Icon, label: &str, on: &mut bool) -> Response {
    let width = ui.available_width();
    let control_w = t::SIZE_SWITCH_W;
    let galley = ui.painter().layout(
        label.to_owned(),
        label_font(),
        *ON_SURFACE,
        (width - 2.0 * PAD - control_w - space::M).max(40.0),
    );
    let height = (galley.size().y + 2.0 * ROW_AIR).max(row_height(ui));
    // The whole row takes the press; only the switch takes the focus.
    let (rect, pressed) = ui.allocate_exact_size(vec2(width, height), Sense::CLICK);
    ui.painter().galley(
        Pos2::new(rect.left() + PAD, rect.center().y - galley.size().y / 2.0),
        galley,
        *ON_SURFACE,
    );
    let switch_rect = Rect::from_center_size(
        Pos2::new(rect.right() - PAD - control_w / 2.0, rect.center().y),
        vec2(control_w, t::SIZE_SWITCH_H),
    );
    ui.scope_builder(egui::UiBuilder::new().max_rect(switch_rect), |ui| {
        let mut response = toggle(ui, on);
        if pressed.clicked() {
            *on = !*on;
            response.mark_changed();
            crate::ui::feedback_hook::report(
                ui.ctx(),
                nightjar_policy::ui_feedback_contract::Event::Toggle,
            );
        }
        name_for_readers(ui, &response, label, "");
        response
    })
    .inner
}

/// The menu's one main action, across its width in ruby (Return to stream), with its key at the right.
/// Disabled (Resume while End or Close game runs), it loses its ruby for a neutral fill and takes no
/// hover.
pub fn primary(ui: &mut Ui, label: &str, keys: Option<&str>) -> Response {
    let width = ui.available_width();
    let (id, rect) = ui.allocate_space(vec2(width, row_height(ui)));
    let enabled = ui.is_enabled();
    let said = with_keys(label, keys);
    let (face, cut) = fitting(ui, width, None, label, Tone::Primary);
    let cap = keys.map(|keys| {
        let ink = if enabled { glass::on_play() } else { *OUTLINE };
        let font = semibold(text::CAPTION);
        let words = ui.painter().layout_no_wrap(keys.to_owned(), font, ink);
        let size = vec2(words.size().x + 2.0 * space::S, 26.0);
        let at = Pos2::new(rect.right() - space::M - size.x / 2.0, rect.center().y);
        (words, Rect::from_center_size(at, size), ink)
    });
    // The words stand in the middle where the key leaves them room, else beside it. A key that would
    // cut them stays unsaid here: a screen reader still hears it.
    let mut placed = None;
    if let Some((_, cap, ink)) = &cap {
        let free = Rect::from_min_max(rect.min, Pos2::new(cap.left() - space::S, rect.bottom()));
        for size in [text::CONTROL, text::LABEL] {
            let font = semibold(size);
            let words = ui.painter().layout_no_wrap(label.to_owned(), font, *ink);
            let half = words.size().x / 2.0;
            let x = if rect.center().x + half <= free.right() {
                rect.center().x
            } else {
                free.center().x
            };
            if x - half >= rect.left() + space::S {
                placed = Some((words, Pos2::new(x, rect.center().y)));
                break;
            }
        }
    }
    let face = if placed.is_some() {
        Face::new(None, "", Tone::Primary, Size::CONTROL)
    } else {
        face
    };
    let response = button_in(ui, rect, id, face.said(&said), enabled);
    if let (Some((words, at)), Some((keys, cap, ink))) = (placed, cap) {
        let painter = ui.painter();
        painter.galley(at - words.size() / 2.0, words, ink);
        let mut shapes = Vec::new();
        let r = f32::from(crate::theme::plugin_metrics::inset_u8(radius::SMALL));
        if !enabled {
            glass::solid(&mut shapes, ui.ctx(), cap, r, shade::TINT_TRACK_FILL.get());
        } else if high_contrast() {
            glass::rim(&mut shapes, ui.ctx(), cap, r, 1.5, &|_| ink);
        } else {
            glass::solid(
                &mut shapes,
                ui.ctx(),
                cap,
                r,
                crate::theme::plugin::ink(ob::RUBY_FILL_STRONG, crate::theme::MOON),
            );
        }
        painter.extend(shapes);
        painter.galley(glyphs::centred_on_ink(&keys, cap.center()), keys, ink);
        response
    } else if cut {
        response.on_hover_text(label)
    } else {
        response
    }
}

/// A smaller action inside a fold or beside others (Copy report, Apply). A label wider than the room
/// (a PC command's name) ends in an ellipsis and shows whole on hover.
pub fn button(ui: &mut Ui, label: &str) -> Response {
    small_button(ui, label, Tone::Quiet)
}

/// [`button`] in a tone: danger's for what can't be taken back.
pub fn small_button(ui: &mut Ui, label: &str, tone: Tone) -> Response {
    let face = Face::new(None, label, tone, NARROW);
    let room = ui.available_width().max(space::XXL);
    let asked = face.width(ui);
    let (id, rect) = ui.allocate_space(vec2(asked.min(room), NARROW.height));
    let enabled = ui.is_enabled();
    let response = button_in(ui, rect, id, face, enabled);
    if asked > room {
        response.on_hover_text(label)
    } else {
        response
    }
}

/// A quiet line under a row: a hint or why something is off, lined up with the labels.
pub fn note(ui: &mut Ui, text_: &str) {
    words(ui, text_, regular(text::LABEL), *ON_SURFACE_VARIANT);
    ui.add_space(space::XS);
}

/// Why something is off, in the error colour, lined up with the labels.
pub fn problem(ui: &mut Ui, text_: &str) {
    words(ui, text_, regular(text::LABEL), *ERROR);
    ui.add_space(space::XS);
}

/// What is asked before something is done, in line with the rows' labels.
pub fn question(ui: &mut Ui, text_: &str) {
    ui.add_space(space::XS);
    words(ui, text_, regular(text::BODY), *ON_SURFACE);
    ui.add_space(space::M);
}

/// Body text inside a fold.
pub fn text_block(ui: &mut Ui, text_: &str) {
    ui.add(
        egui::Label::new(
            RichText::new(text_)
                .font(regular(text::CONTROL))
                .color(ON_SURFACE),
        )
        .wrap(),
    );
}

/// One shortcut on the sheet: what it does left, its keys or buttons right, one focus stop a
/// screen reader reads whole.
fn shortcut(ui: &mut Ui, label: &str, pieces: &[Piece], spoken: &str) {
    let width = ui.available_width();
    let glyphs_w = glyphs::width(ui, pieces);
    let galley = ui.painter().layout(
        label.to_owned(),
        regular(text::BODY),
        *ON_SURFACE,
        (width - 2.0 * PAD - glyphs_w - space::M).max(80.0),
    );
    let height = (galley.size().y + 2.0 * ROW_AIR).max(row_height(ui));
    let (rect, response) =
        ui.allocate_exact_size(vec2(width, height), Sense::focusable_noninteractive());
    ui.painter().galley(
        Pos2::new(rect.left() + PAD, rect.center().y - galley.size().y / 2.0),
        galley,
        *ON_SURFACE,
    );
    glyphs::paint(
        ui,
        Pos2::new(rect.right() - PAD - glyphs_w, rect.center().y),
        pieces,
    );
    ring(
        ui,
        rect,
        &response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{label}: {spoken}"))
    });
}

/// The stream's shortcuts, keyboard and controller, from the same list the key handling reads.
/// `controller_mouse` lists holding Start for the mouse when the stream offers it, `back_opens`
/// Select for the controls as the Help page does. Returns true when the back row was chosen.
pub fn sheet(
    ui: &mut Ui,
    style: Style,
    quit: GamepadQuitCombo,
    menu: crate::config::GamepadMenuCombo,
    back_opens: bool,
    controller_mouse: bool,
    from_menu: bool,
) -> bool {
    let back_label = if from_menu {
        tr("Back to Control Center")
    } else {
        tr("Return to stream")
    };
    let back = back(ui, back_label, Some(shortcuts::Key::Escape.cap().as_ref()));
    say_button(ui, &back, back_label);
    if ui.ctx().memory(|m| m.focused().is_none()) {
        back.request_focus();
    }
    caption(ui, tr("Keyboard"));
    let (chords, alone): (Vec<shortcuts::KeyBinding>, Vec<_>) = shortcuts::keys_in(Scope::Stream)
        .into_iter()
        .partition(|b| b.chords.iter().all(|c| c.is_nightjar()));
    // Said once above the chords that share Ctrl+Alt+Shift, while some do.
    if !chords.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.add_space(PAD);
            ui.label(
                RichText::new(tr("Hold"))
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT),
            );
            let mut held = glyphs::chord(Chord::nightjar(shortcuts::Key::Tab), false);
            held.truncate(held.len() - 2);
            glyphs::show(ui, &held);
            ui.label(
                RichText::new(tr("and press:"))
                    .font(regular(text::LABEL))
                    .color(ON_SURFACE_VARIANT),
            );
        });
        ui.add_space(space::XS);
    }
    for binding in chords {
        let spoken = glyphs::spoken(&glyphs::chords(&binding.chords, false));
        shortcut(
            ui,
            tr(binding.action.label()),
            &glyphs::chords(&binding.chords, true),
            &spoken,
        );
    }
    for binding in alone {
        let pieces = glyphs::chords(&binding.chords, false);
        shortcut(
            ui,
            tr(binding.action.label()),
            &pieces,
            &glyphs::spoken(&pieces),
        );
    }
    caption(ui, tr("Controllers"));
    for binding in shortcuts::pad_in(Scope::Stream) {
        if binding.action == Action::ControllerMouse && !controller_mouse {
            continue;
        }
        let pieces = style.stream_press_with(binding, quit, back_opens, menu);
        shortcut(
            ui,
            tr(binding.action.label()),
            &pieces,
            &glyphs::spoken(&pieces),
        );
    }
    back.clicked()
}

#[cfg(test)]
mod tests;
