//! The launcher's building blocks: switches, the focus ring, dialogs, scroll areas, section headings
//! and rows. Buttons and segments are in [`buttons`].

use super::*;
use std::sync::Arc;

mod buttons;
mod rows;
pub(in crate::ui) mod settings_page;
mod words;
pub use buttons::Tone;
pub(crate) use buttons::{
    Face, Size, button, button_at_least, button_in, button_with, clicked_for, danger_button,
    face_in, pin_key, primary_button, quiet_button, round_button, segments, still_button,
};
pub(super) use buttons::{cover_page, link_button, quiet_icon, quiet_icon_inset, text_button};
pub(crate) use rows::{Sharing, WordLine, name_width, row, words_and_control};
pub(super) use words::{cut_after_a_word, fitting, longest_word};

/// A switch, ruby when on; returns whether it changed.
pub(crate) fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let size = vec2(design_tokens::SIZE_SWITCH_W, design_tokens::SIZE_SWITCH_H);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
        super::feedback_hook::report(
            ui.ctx(),
            nightjar_policy::ui_feedback_contract::Event::Toggle,
        );
    }
    // A switch with its state for screen readers; the row names it (name_for_readers).
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, ui.is_enabled(), *on, ""));
    let along = switch_along(ui.ctx(), response.id, *on);
    let mut shapes = Vec::new();
    switch_shapes(&mut shapes, ui.ctx(), rect, along);
    ui.painter().extend(shapes);
    focus_ring(ui, rect, &response, (rect.height() / 2.0) as u8);
    response
}

/// How far the switch `id` is on its way from off (0) to on (1), the same motion on every page.
pub(crate) fn switch_along(ctx: &egui::Context, id: Id, on: bool) -> f32 {
    let to = if on { 1.0 } else { 0.0 };
    spring::animate(ctx, id.with("switch"), to, spring::SWITCH)
}

/// A switch on `rect`, `along` its way from off (0) to on (1). Off is a quiet track with a grey
/// knob, on is ruby with a white one, so the two differ in more than hue. High contrast draws the
/// empty track's edge.
pub(crate) fn switch_shapes(
    out: &mut Vec<egui::Shape>,
    ctx: &egui::Context,
    rect: Rect,
    along: f32,
) {
    // The knob may swing a little past its end, within the track's margin; the colours do not.
    let knob = along.clamp(-0.1, 1.1);
    let along = along.clamp(0.0, 1.0);
    let round = rect.height() / 2.0;
    let high = high_contrast();
    let (off_track, off_knob): (Color32, Color32) = if high {
        (*SURFACE_LOWEST, *ON_SURFACE)
    } else {
        (shade::TINT_TRACK_FILL.get(), *OUTLINE)
    };
    // The off track lets its ground through, so the two mix as they are blended: premultiplied.
    let mix = |off: Color32, on: Color32| off.lerp_to_gamma(on, along);
    glass::solid(out, ctx, rect, round, mix(off_track, *MOON));
    if high && along < 1.0 {
        glass::rim(out, ctx, rect, round, 2.0, &|_| {
            design_tokens::HC_COLOR_RIM.gamma_multiply(1.0 - along)
        });
    }
    let knob_x = egui::lerp(rect.left() + round..=rect.right() - round, knob);
    out.push(egui::Shape::circle_filled(
        Pos2::new(knob_x, rect.center().y),
        round - SWITCH_MARGIN,
        mix(off_knob, *ON_MOON),
    ));
}

/// Between a switch's knob and its track's edge.
const SWITCH_MARGIN: f32 = 4.0;

/// The focus language of every page: a gap and a ring outside the element, at its own rounding. Only
/// focus draws it (hover lifts the fill instead), and it sits outside the element, so nothing
/// resizes or moves when focus arrives.
pub(crate) fn focus_ring(ui: &Ui, rect: Rect, response: &Response, radius: u8) {
    if let Some(bounds) = focus_bounds(ui.ctx(), rect, response) {
        paint_focus_ring(ui.painter(), bounds, radius);
    }
}

/// Keep the new outline at full contrast while the gap settles. The previous
/// ring disappears immediately, so adjacent actions never both look focused.
pub(super) fn focus_bounds(ctx: &egui::Context, rect: Rect, response: &Response) -> Option<Rect> {
    let focused = response.has_focus();
    let t = spring::glide(ctx, response.id.with("focus-gap"), f32::from(focused));
    focused.then(|| rect.expand(1.5 * (1.0 - t)))
}

/// [`focus_ring`] for a spot inside a widget, such as a slider's thumb.
pub(crate) fn focus_ring_around(ui: &Ui, rect: Rect, radius: u8) {
    paint_focus_ring(ui.painter(), rect, radius);
}

pub(crate) fn paint_focus_ring(painter: &egui::Painter, rect: Rect, radius: u8) {
    let mut shapes = Vec::new();
    let r = f32::from(radius);
    glass::focus(&mut shapes, painter.ctx(), rect, r, false);
    painter.extend(shapes);
}

/// The ring of a row in a list, whose neighbours and edge leave no room around it: on the row's own
/// edge, with the gap inside.
pub(crate) fn focus_ring_inside(painter: &egui::Painter, rect: Rect, radius: u8) {
    let inset = glass::focus_reach(painter.ctx());
    let mut shapes = Vec::new();
    glass::focus(
        &mut shapes,
        painter.ctx(),
        rect.shrink(inset),
        if crate::theme::plugin::active().is_some() {
            (f32::from(radius).min(rect.height() * 0.5) - inset).max(0.0)
        } else {
            (f32::from(radius) - inset).max(4.0)
        },
        false,
    );
    painter.extend(shapes);
}

/// What a tinted surface or control takes under the pointer or while held: one lift for all of them.
pub(crate) fn lift_shapes(
    out: &mut Vec<egui::Shape>,
    ctx: &egui::Context,
    rect: Rect,
    r: f32,
    hovered: bool,
    pressed: bool,
) {
    let lift = if pressed {
        shade::PRESS_FILL_LIFT.get()
    } else if super::safe_area::shows_hover(ctx, hovered) {
        shade::HOVER_FILL_LIFT.get()
    } else {
        return;
    };
    glass::solid(out, ctx, rect, r, lift);
}

/// Interpolate from rest through hover to the held tint without moving the hit box.
pub(super) fn paint_lift(
    out: &mut Vec<egui::Shape>,
    ctx: &egui::Context,
    rect: Rect,
    r: f32,
    lift: f32,
) {
    if lift <= 0.0 {
        return;
    }
    let hover = shade::HOVER_FILL_LIFT.get();
    let fill = if lift <= 1.0 {
        hover.gamma_multiply(lift)
    } else {
        hover.lerp_to_gamma(shade::PRESS_FILL_LIFT.get(), lift - 1.0)
    };
    glass::solid(out, ctx, rect, r, fill);
}

/// The margin around what a dialog holds. Over a stream its menu has its own ([`crate::menu_style`]).
pub(crate) const DIALOG_MARGIN: f32 = 24.0;

/// What the page under a dialog is dimmed by.
pub(crate) fn dialog_scrim() -> Color32 {
    shade::COLOR_PAGE_DIM.get()
}

/// A dialog: centred on a dimmed page, one surface with corner 24. Everything that interrupts the
/// page comes through here.
pub(crate) fn modal(ctx: &egui::Context, name: &str, add: impl FnOnce(&mut Ui)) {
    let id = egui::Id::unique(name);
    let mut dialog = egui::Modal::new(id);
    let mobile = super::safe_area::mobile_context(ctx);
    if mobile.touch_device || mobile.duo.is_some() {
        // Where it was drawn last, for its size; a dialog's first pass is not shown.
        let size = ctx
            .memory(|m| m.area_rect(id))
            .map_or(Vec2::ZERO, |r| r.size());
        let middle =
            super::safe_area::mobile_dialog_room(ctx, size).center() - ctx.content_rect().center();
        dialog =
            dialog.area(egui::Modal::default_area(id).anchor(egui::Align2::CENTER_CENTER, middle));
    }
    dialog
        .frame(egui::Frame::new().inner_margin(egui::Margin::same(DIALOG_MARGIN as i8)))
        .backdrop_color(dialog_scrim())
        .show(ctx, |ui| {
            glass_behind(
                ui,
                glass::Material::Panel,
                crate::theme::plugin_metrics::surface(design_tokens::RADIUS_SHEET),
                DIALOG_MARGIN,
                add,
            )
        });
}

/// Keep the dialog frame and its outer margin inside the current mobile safe area.
pub(crate) fn dialog_width(ui: &mut Ui, width: f32) {
    let mobile = super::safe_area::mobile_context(ui.ctx());
    let width = if mobile.touch_device || mobile.duo.is_some() {
        let room = mobile.safe.inset_rect(ui.ctx().content_rect());
        width.min((room.width() - 2.0 * (DIALOG_MARGIN + space::M)).max(1.0))
    } else {
        width
    };
    ui.set_width(width);
}

/// Draws `add` on a surface of `material`, sized to what it drew, `margin` around that.
pub(crate) fn glass_behind<R>(
    ui: &mut Ui,
    material: glass::Material,
    radius: f32,
    margin: f32,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let place = ui.painter().add(egui::Shape::Noop);
    let inner = add(ui);
    let mut out = Vec::new();
    glass::surface(
        &mut out,
        ui.ctx(),
        ui.min_rect().expand(margin),
        radius,
        material,
    );
    ui.painter().set(place, egui::Shape::Vec(out));
    inner
}

/// The size of a PIN's slot and the gap between slots.
const PIN_SLOT: Vec2 = vec2(64.0, 76.0);
const PIN_SLOT_GAP: f32 = 12.0;

/// A PIN's slots: `digits` so far (a dot for each while `hidden`), the next one focused, narrower
/// when eight must fit. A screen reader hears the count, never a digit of a hidden PIN.
pub(crate) fn pin_slots(
    ui: &mut Ui,
    digits: &[char],
    count: usize,
    hidden: bool,
    tallest: f32,
    said: &str,
) {
    let room = ui.available_width();
    let gaps = PIN_SLOT_GAP * (count.max(1) - 1) as f32;
    let width = PIN_SLOT.x.min((room - gaps) / count.max(1) as f32);
    let scale = width / PIN_SLOT.x;
    let size = vec2(width, (PIN_SLOT.y * scale.max(0.75)).min(tallest));
    let (row, response) = ui.allocate_exact_size(vec2(room, size.y), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, said));
    let left = row.center().x - (width * count as f32 + gaps) / 2.0;
    let r = f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    let mut out = Vec::new();
    let ctx = ui.ctx();
    for n in 0..count {
        let slot = Rect::from_min_size(
            Pos2::new(left + n as f32 * (width + PIN_SLOT_GAP), row.top()),
            size,
        );
        if n == digits.len() {
            glass::focus(&mut out, ctx, slot, r, false);
        }
        glass::control(&mut out, ctx, slot, r);
        match digits.get(n) {
            Some(_) if hidden => out.push(egui::Shape::circle_filled(
                slot.center(),
                8.0 * scale,
                *ON_SURFACE,
            )),
            Some(digit) => {
                let galley =
                    ui.painter()
                        .layout_no_wrap(digit.to_string(), bold(36.0 * scale), *ON_SURFACE);
                out.push(egui::Shape::galley(
                    slot.center() - galley.size() / 2.0,
                    galley,
                    *ON_SURFACE,
                ));
            }
            None => {}
        }
    }
    ui.painter().extend(out);
}

/// A small keyboard on screen, for a controller where the system shows none: digits, letters with
/// a one-time Shift, `.`, `:`, `-` and Space, and Delete for the last character. Each key types
/// into `text`, up to `limit` characters. Returns the first key, to take the focus.
pub(super) fn text_pad(ui: &mut Ui, text: &mut String, limit: Option<usize>) -> Response {
    const ROWS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl:", "zxcvbnm.-"];
    let (key, gap) = (vec2(36.0, 40.0), 4.0);
    let shift_id = Id::unique("text-pad-shift");
    let mut shift = ui.data(|d| d.get_temp::<bool>(shift_id)).unwrap_or(false);
    let room = limit.is_none_or(|most| text.chars().count() < most);
    let mut first = None;
    let mut typed = None;
    let mut erase = false;
    let indent = ((ui.available_width() - key.x * 10.0 - gap * 9.0) / 2.0).max(0.0);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for (n, row) in ROWS.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.add_space(indent);
                if n == 3 {
                    let r = pin_key(
                        ui,
                        None,
                        "Aa",
                        tr("Shift"),
                        if shift { Tone::Selected } else { Tone::Quiet },
                        key,
                    );
                    if r.clicked() {
                        shift = !shift;
                    }
                }
                for c in row.chars() {
                    let c = if shift { c.to_ascii_uppercase() } else { c };
                    let word = c.to_string();
                    let r = pin_key(ui, None, &word, &word, Tone::Quiet, key);
                    if r.clicked() {
                        typed = Some(c);
                    }
                    first.get_or_insert(r);
                }
            });
        }
        ui.horizontal(|ui| {
            ui.add_space(indent);
            let space = pin_key(
                ui,
                None,
                tr("Space"),
                tr("Space"),
                Tone::Quiet,
                vec2(key.x * 5.0 + gap * 4.0, key.y),
            );
            if space.clicked() {
                typed = Some(' ');
            }
            if pin_key(ui, None, "+", "+", Tone::Quiet, key).clicked() {
                typed = Some('+');
            }
            let said = tr("Delete");
            if pin_key(
                ui,
                Some(Icon::Backspace),
                "",
                said,
                Tone::Quiet,
                vec2(key.x * 2.0 + gap, key.y),
            )
            .on_hover_text(said)
            .clicked()
            {
                erase = true;
            }
        });
    });
    if let Some(c) = typed.filter(|_| room) {
        text.push(c);
        // Shift holds for one letter, as on a phone.
        if c.is_ascii_alphabetic() {
            shift = false;
        }
    }
    if erase {
        text.pop();
    }
    ui.data_mut(|d| d.insert_temp(shift_id, shift));
    first.expect("the pad has keys")
}

/// A field a [`text_pad`] types into, just drawn: the arrows pass over it as over any button. egui
/// keeps them for a text field's caret, so a D-pad that came up from the pad never got out again.
pub(super) fn pad_field(ui: &Ui, field: &Response) {
    ui.memory_mut(|m| m.set_focus_lock_filter(field.id, egui::EventFilter::default()));
}

/// How to connect: the pairing guide Android's help opens, wherever PCs are still to find.
pub(super) fn how_to_connect(ui: &mut Ui, commands: &mut Vec<Command>) -> Response {
    let help = link_button(ui, "How to connect");
    if help.clicked() {
        commands.push(Command::OpenGuide("pairing.md"));
    }
    help
}

/// The angle a spinner has turned to, `time` seconds after the app started. Taken within one turn
/// before it is narrowed: an `f32` of the whole time moves in visible steps after some days.
pub(crate) fn spinner_turn(time: f64) -> f32 {
    (time * 4.0).rem_euclid(std::f64::consts::TAU) as f32
}

/// A spinning arc. With reduced motion (egui's animation time is 0) the arc stands still and
/// nothing asks for the next frame.
pub(super) fn spinner(ui: &mut Ui, radius: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(radius * 2.0), Sense::hover());
    let still = ui.style().animation_time <= 0.0;
    let start = if still {
        0.0
    } else {
        spinner_turn(ui.input(|i| i.time))
    };
    let center = rect.center();
    let points: Vec<Pos2> = (0..=24)
        .map(|i| {
            let a = start + i as f32 / 24.0 * std::f32::consts::PI * 1.4;
            center + radius * 0.8 * vec2(a.cos(), a.sin())
        })
        .collect();
    ui.painter()
        .add(egui::Shape::line(points, Stroke::new(2.5, *ON_SURFACE)));
    if !still {
        ui.ctx().request_repaint();
    }
}

/// What a page's scroll position does this frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToTop {
    No,
    Glide,
    Now,
}

/// A page that scrolls whole: the area is the window, so what it holds passes beneath the bar and runs out
/// at the window's edges, and the wheel works anywhere on it. Only the words and covers keep the margin.
/// Returns how far it has scrolled.
pub(super) fn page_scroll(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug + Copy,
    to_top: ToTop,
    add: impl FnOnce(&mut Ui),
) -> f32 {
    let area = frame::page_rect(ui.ctx());
    let top = frame::page_top(ui.ctx());
    let under = if frame::bar_slides(ui.ctx()) {
        frame::room_top(ui.ctx())
    } else {
        top
    };
    scroll_area(ui, id, to_top, area, top, under, add)
}

/// [`page_scroll`] for a page with a stage, which goes up behind the bar: it starts at the window's top.
pub(super) fn stage_scroll(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug + Copy,
    to_top: ToTop,
    add: impl FnOnce(&mut Ui),
) -> f32 {
    let area = frame::page_rect(ui.ctx());
    let under = frame::room_top(ui.ctx());
    scroll_area(ui, id, to_top, area, 0.0, under, add)
}

/// [`page_scroll`] for a page that covers the launcher, whose head starts `top` down.
pub(crate) fn page_scroll_from(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug + Copy,
    to_top: ToTop,
    top: f32,
    add: impl FnOnce(&mut Ui),
) -> f32 {
    let area = ui.ctx().content_rect();
    scroll_area(ui, id, to_top, area, top, top, add)
}

/// Scrolls the part `area` of the window whole. What it holds starts `top` down and keeps the page's
/// margins; what the focus comes to rests `under` down, clear of what lies over the area.
pub(super) fn scroll_area(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug + Copy,
    to_top: ToTop,
    area: Rect,
    top: f32,
    under: f32,
    add: impl FnOnce(&mut Ui),
) -> f32 {
    let (left, right) = frame::margins(ui.ctx());
    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
        let mut area = egui::ScrollArea::vertical().id_salt(id).auto_shrink(false);
        if to_top == ToTop::Now {
            area = area.vertical_scroll_offset(0.0);
        }
        // iPhone Duo: the bar only shows how far the page is, beside the rail rather than in the strip
        // outside it, where a thumb aiming at the rail dragged the page instead. The page itself
        // scrolls under the finger.
        let bar_margin = ui.spacing().scroll.bar_outer_margin;
        if super::safe_area::duo(ui.ctx()).is_some() {
            area = area.scroll_source(egui::scroll_area::ScrollSource {
                scroll_bar: false,
                ..Default::default()
            });
            ui.spacing_mut().scroll.bar_outer_margin =
                super::safe_area::page_bar_margin(ui.ctx(), right);
        }
        let list = area.show(ui, |ui| {
            ui.spacing_mut().scroll.bar_outer_margin = bar_margin;
            crate::gui::follow_focus_under(ui, id, under);
            let page = ui.available_rect_before_wrap();
            if to_top == ToTop::Glide {
                ui.scroll_to_rect(
                    Rect::from_min_size(page.min, Vec2::splat(1.0)),
                    Some(Align::TOP),
                );
            }
            let inside = Rect::from_min_max(
                Pos2::new(page.left() + left, page.top()),
                Pos2::new(page.right() - right, page.bottom()),
            );
            ui.scope_builder(egui::UiBuilder::new().max_rect(inside), |ui| {
                if frame::runs_under_hints(ui.ctx()) {
                    // What is drawn only: the focus still comes to rest over the hints.
                    let window = ui.ctx().content_rect();
                    ui.set_clip_rect(ui.clip_rect().with_max_y(window.bottom()));
                }
                ui.add_space(top);
                frame::ends_in_names(ui.ctx(), false);
                // Replace the outgoing page immediately, including revoked Work content.
                // Only the incoming page settles. Hit targets stay at their final positions.
                let arrival = Id::unique("route-arrival");
                if let Some(start) = ui.ctx().data(|d| d.get_temp::<f64>(arrival)) {
                    let t = ((ui.input(|i| i.time) - start) / f64::from(spring::GLIDE_SECONDS))
                        .clamp(0.0, 1.0) as f32;
                    if t < 1.0 && spring::motion(ui.ctx()) && !high_contrast() {
                        ui.multiply_opacity(1.0 - 0.18 * (1.0 - t).powi(3));
                        ui.ctx().request_repaint();
                    } else {
                        ui.ctx().data_mut(|d| d.remove::<f64>(arrival));
                    }
                }
                add(ui);
                flush_group_run(ui.ctx());
                // Room past the last row, clear of the window's own bottom (a home indicator, a TV's
                // overscan) where nothing fixed stands there.
                let safe = if frame::foot(ui.ctx()) > 0.0 {
                    0.0
                } else {
                    safe_area::safe_area(ui.ctx()).bottom
                };
                ui.add_space(if frame::take_names_end(ui.ctx()) {
                    frame::NAMES_AIR
                } else {
                    crate::theme::plugin_metrics::gap(space::XXL) + safe
                });
            });
            super::coast::stop_under_finger(ui);
        });
        super::coast::note(ui, &list);
        super::coast::take_from_row(ui, &list);
        ui.spacing_mut().scroll.bar_outer_margin = bar_margin;
        // A page runs off the window and beneath a phone's bar. Over the button hints it dissolves, on a TV
        // only so far that they stay readable.
        if frame::runs_under_hints(ui.ctx()) {
            hints_shade(ui, &list, frame::canvas(ui.ctx()));
        } else if frame::hints_at(ui.ctx()).is_some() {
            scroll_bottom_fade(ui, &list, frame::canvas(ui.ctx()), frame::FOOT_FADE);
        }
        list.state.clamped_offset().y
    })
    .inner
}

/// Room for the caret at a field's start: a hint begins after it, so the caret of an empty field
/// never covers its first letter ("|P address or name").
const CARET_ROOM: f32 = 4.0;

/// A field's hint in `font` (the field's own), clear of the caret, in the colour fields give hints.
pub(super) fn hint(text: &str, font: egui::FontId) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        CARET_ROOM,
        // Its own colour: egui draws a layout job's placeholder ink like typed text.
        egui::TextFormat::simple(font, *ON_SURFACE_VARIANT),
    );
    job
}

/// A column of rows `width` wide in a page that scrolls whole.
pub(crate) fn column(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.set_max_width(width.min(ui.available_width()));
        add(ui);
        flush_group_run(ui.ctx());
    });
}

/// Where the shades of `list` go: over all it shows, up to the scroll bar. A bar without room of its own
/// lies over the edge of what is shown.
fn under_fades<R>(ui: &Ui, list: &egui::scroll_area::ScrollAreaOutput<R>) -> Rect {
    let scroll = ui.spacing().scroll;
    let bar = if scroll.allocated_width() > 0.0 {
        0.0
    } else {
        scroll.bar_width + scroll.bar_outer_margin
    };
    let view = list.inner_rect;
    view.with_max_x(view.right() - bar)
}

/// Shades the edge of a scroll area that has more beyond it into `fill` (what it sits on), so a
/// row cut there reads as "more" and not as broken. Over the rows only, not the scroll bar.
pub(super) fn scroll_fades<R>(
    ui: &Ui,
    list: &egui::scroll_area::ScrollAreaOutput<R>,
    fill: Color32,
) {
    let view = under_fades(ui, list);
    let offset = list.state.clamped_offset().y;
    if offset > 0.5 {
        let rect = Rect::from_min_size(view.min, vec2(view.width(), space::XL));
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(rect.left_top(), fill);
        mesh.colored_vertex(rect.right_top(), fill);
        mesh.colored_vertex(rect.left_bottom(), Color32::TRANSPARENT);
        mesh.colored_vertex(rect.right_bottom(), Color32::TRANSPARENT);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 3, 2);
        ui.painter().add(mesh);
    }
    scroll_bottom_fade(ui, list, fill, space::XL);
}

/// How much of the canvas lies over the covers beneath a TV's button hints.
const HINTS_SHADE: f32 = 0.6;

/// Shades only the bottom edge of a scroll area, `height` high, when more content lies below
/// `list.inner_rect`.
fn scroll_bottom_fade<R>(
    ui: &Ui,
    list: &egui::scroll_area::ScrollAreaOutput<R>,
    fill: Color32,
    height: f32,
) {
    let view = under_fades(ui, list);
    let offset = list.state.clamped_offset().y;
    let hidden = list.content_size.y - list.inner_rect.height();
    if offset < hidden - 0.5 {
        let rect = view.with_min_y(view.bottom() - height);
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(rect.left_top(), Color32::TRANSPARENT);
        mesh.colored_vertex(rect.right_top(), Color32::TRANSPARENT);
        mesh.colored_vertex(rect.left_bottom(), fill);
        mesh.colored_vertex(rect.right_bottom(), fill);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 3, 2);
        ui.painter().add(mesh);
    }
}

/// Shades what goes on beneath a TV's button hints, from over their line to the window's bottom. The shade
/// goes as the page comes to its end, where it would only dim the last row's names.
fn hints_shade<R>(ui: &Ui, list: &egui::scroll_area::ScrollAreaOutput<R>, canvas: Color32) {
    let window = ui.ctx().content_rect();
    let hidden = list.content_size.y - list.inner_rect.height();
    let left = ((hidden - list.state.clamped_offset().y) / frame::HINTS_FADE).clamp(0.0, 1.0);
    frame::set_under_hints(ui.ctx(), left);
    let shade = canvas.gamma_multiply(HINTS_SHADE * left);
    let line = list.inner_rect.bottom();
    // The widened clip also extends hit targets. Keep the footer out of the focus
    // order and catch pointer presses before they reach a cover underneath.
    ui.interact(
        window.with_min_y(line),
        ui.scope_id().with("hint-footer"),
        Sense::CLICK | Sense::DRAG,
    );
    let mut mesh = egui::Mesh::default();
    for (y, colour) in [
        (line - frame::HINTS_FADE, Color32::TRANSPARENT),
        (line, shade),
        (window.bottom(), shade),
    ] {
        mesh.colored_vertex(Pos2::new(window.left(), y), colour);
        mesh.colored_vertex(Pos2::new(window.right(), y), colour);
    }
    for at in [0, 2] {
        mesh.add_triangle(at, at + 1, at + 2);
        mesh.add_triangle(at + 1, at + 3, at + 2);
    }
    ui.painter().add(mesh);
}

/// Dissolves the right end of a line that scrolls sideways into the page, while the line has more beyond it.
pub(super) fn scroll_right_fade<R>(ui: &Ui, line: &egui::scroll_area::ScrollAreaOutput<R>) {
    // The area is as tall as the page; the line itself only as its content.
    let view = Rect::from_min_size(
        line.inner_rect.min,
        vec2(line.inner_rect.width(), line.content_size.y),
    );
    let hidden = line.content_size.x - view.width();
    if line.state.clamped_offset().x >= hidden - 0.5 {
        return;
    }
    let rect = view.with_min_x(view.right() - 2.0 * space::XL);
    let canvas = frame::canvas(ui.ctx());
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), Color32::TRANSPARENT);
    mesh.colored_vertex(rect.right_top(), canvas);
    mesh.colored_vertex(rect.left_bottom(), Color32::TRANSPARENT);
    mesh.colored_vertex(rect.right_bottom(), canvas);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    ui.painter().add(mesh);
}

pub(crate) fn section(ui: &mut Ui, title: &str) {
    section_at(ui, title, &mut None);
}

/// A section heading, a group's distance from what stands above it; scrolls itself to the top when
/// `jump` names it (a section chip was used).
pub(super) fn section_at(ui: &mut Ui, title: &str, jump: &mut Option<&'static str>) {
    let below = frame::bar_end(ui.ctx()) + crate::theme::plugin_metrics::gap(space::S);
    section_below(ui, title, jump, below);
}

/// [`section_at`] for a page that keeps `below` of the window's top over its rows (the chrome, and
/// what the page pins under it): a jump lands the heading there.
pub(super) fn section_below(ui: &mut Ui, title: &str, jump: &mut Option<&'static str>, below: f32) {
    ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
    if jump.is_some_and(|j| j == title) {
        // It lands below the chrome, not beneath it.
        let at = ui.cursor().top() - below;
        ui.scroll_to_rect(
            Rect::from_min_size(Pos2::new(ui.cursor().left(), at), Vec2::splat(1.0)),
            Some(Align::TOP),
        );
        *jump = None;
    }
    ui.label(
        RichText::new(tr(title))
            .font(bold(text::SECTION))
            .color(ON_SURFACE),
    );
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
}

/// The fill of a surface: a group of rows, a card.
pub(super) fn group_fill() -> Color32 {
    if high_contrast() {
        *SURFACE_LOWEST
    } else {
        shade::TINT_GROUP_FILL.get()
    }
}

/// The run of rows being drawn: rows that follow each other share one rounded group, with a
/// separator between them, whichever page or scope draws them. Its background mesh and tint note
/// are deferred until the run ends ([`flush_group_run`]) so a K-row group builds its geometry once
/// instead of K times.
#[derive(Clone, Copy)]
struct RowRun {
    pass: u64,
    layer: egui::LayerId,
    clip_rect: Rect,
    background: egui::layers::ShapeIdx,
    /// The line over the last row, and whether that row has the focus (`focused_surface_row`).
    line: Option<egui::layers::ShapeIdx>,
    focused: bool,
    top: f32,
    bottom: f32,
    left: f32,
    right: f32,
}

fn row_run_id() -> egui::Id {
    egui::Id::unique("settings-row-run")
}

fn paint_row_run(ctx: &egui::Context, run: RowRun) {
    let group = Rect::from_min_max(
        Pos2::new(run.left, run.top),
        Pos2::new(run.right, run.bottom),
    );
    let mut shapes = Vec::new();
    glass::group(
        &mut shapes,
        ctx,
        group,
        f32::from(crate::theme::plugin_metrics::surface_u8(radius::PANEL)),
        group_fill(),
    );
    ctx.layer_painter(run.layer)
        .with_clip_rect(run.clip_rect)
        .set(run.background, egui::Shape::Vec(shapes));
}

/// Paints any pending [`group_row`] card background for the current pass and clears the active run.
pub(crate) fn flush_group_run(ctx: &egui::Context) {
    let id = row_run_id();
    let pass = ctx.cumulative_pass_nr();
    let pending = ctx.data_mut(|d| {
        let current = d.get_temp::<RowRun>(id)?;
        d.remove::<RowRun>(id);
        (current.pass == pass).then_some(current)
    });
    if let Some(run) = pending {
        paint_row_run(ctx, run);
    }
}

/// The least height of a row in a group.
pub(crate) const GROUP_ROW_H: f32 = design_tokens::SIZE_ROW_HEIGHT;

/// A settings row's inner margin, across and down. On an Apple TV every control is reached by
/// focus, and its ring stands 6 out from the control (gap and ring): the row leaves it clear of the
/// row's edges and the lines between rows, as a pointer's hover needs no room.
const ROW_MARGIN: (i8, i8) = if cfg!(target_os = "tvos") {
    (28, 12)
} else {
    (18, 10)
};

/// One row of a settings group, as wide as the column up to [`SETTINGS_W`]. A row placed right
/// after another joins its group. `add` draws what the row holds, inside its margins.
pub(crate) fn group_row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) -> Rect {
    let width = ui.available_width().min(SETTINGS_W);
    let run = join_run(ui, width, f32::from(ROW_MARGIN.0));
    let rect = Frame::new()
        // iPhone Duo: room between the controls of two rows for a fingertip.
        .inner_margin(Margin::symmetric(
            ROW_MARGIN.0,
            if super::safe_area::duo(ui.ctx()).is_some() {
                12
            } else {
                ROW_MARGIN.1
            },
        ))
        .show(ui, |ui| {
            // The frame's margin comes on top of the width set inside it.
            ui.set_width(width - 2.0 * f32::from(ROW_MARGIN.0));
            ui.set_min_height(GROUP_ROW_H - 2.0 * f32::from(ROW_MARGIN.1));
            add(ui);
        })
        .response
        .rect;
    keep_run(ui, run, rect.bottom());
    rect
}

/// The place of a row `height` high on the surface of a group, for a row that draws itself. It joins the
/// row it follows directly, with a line between them that starts `line_from` in, where the words do.
pub(super) fn surface_row(ui: &mut Ui, height: f32, line_from: f32) -> Rect {
    let width = ui.available_width();
    let run = join_run(ui, width, line_from);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    keep_run(ui, run, rect.bottom());
    rect
}

/// Where the row at the cursor goes on a surface: the run it joins, with the line over it, or a new one.
fn join_run(ui: &mut Ui, width: f32, line_from: f32) -> RowRun {
    let run_id = row_run_id();
    let ctx = ui.ctx().clone();
    let pass = ctx.cumulative_pass_nr();
    let hook_id = egui::Id::unique("settings-row-run-end-pass");
    if !ctx.data(|d| d.get_temp::<bool>(hook_id)).unwrap_or(false) {
        ctx.data_mut(|d| d.insert_temp(hook_id, true));
        ctx.on_end_pass(
            "nightjar-group-row-flush",
            Arc::new(|ui: &mut Ui| flush_group_run(ui.ctx())),
        );
    }
    let gap = ui.spacing().item_spacing.y;
    let (left, top) = (ui.cursor().left(), ui.cursor().top());
    let prev = ui
        .data(|d| d.get_temp::<RowRun>(run_id))
        .filter(|run| run.pass == pass);
    let earlier = prev.filter(|run| {
        run.layer == ui.layer_id()
            && (run.bottom + gap - top).abs() < 0.5
            && (run.left - left).abs() < 0.5
            && (run.right - (left + width)).abs() < 0.5
    });
    if earlier.is_none()
        && let Some(finished) = prev
    {
        paint_row_run(&ctx, finished);
    }
    // Not this `ui`'s painter: a switched-off row would fade the whole group with it.
    let clip_rect = ui.clip_rect();
    let painter = ctx.layer_painter(ui.layer_id()).with_clip_rect(clip_rect);
    match earlier {
        Some(run) => {
            ui.add_space(-gap);
            let line = Rect::from_min_max(
                Pos2::new(run.left + line_from, run.bottom - 0.5),
                Pos2::new(run.right, run.bottom + 0.5),
            );
            let line = (!run.focused)
                .then(|| painter.rect_filled(line, CornerRadius::ZERO, *OUTLINE_VARIANT));
            RowRun {
                line,
                focused: false,
                ..run
            }
        }
        None => RowRun {
            pass,
            layer: ui.layer_id(),
            clip_rect,
            background: painter.add(egui::Shape::Noop),
            line: None,
            focused: false,
            top,
            bottom: top,
            left,
            right: left + width,
        },
    }
}

/// The [`surface_row`] just drawn, whose whole width is the control `response`: while it has the focus its
/// ring stands alone, without the lines to its neighbours running through it.
pub(super) fn focused_surface_row(ui: &Ui, response: &Response) {
    if !response.has_focus() {
        return;
    }
    let id = row_run_id();
    let Some(run) = ui.data(|d| d.get_temp::<RowRun>(id)) else {
        return;
    };
    if let Some(line) = run.line {
        ui.ctx()
            .layer_painter(run.layer)
            .set(line, egui::Shape::Noop);
    }
    ui.data_mut(|d| {
        d.insert_temp(
            id,
            RowRun {
                line: None,
                focused: true,
                ..run
            },
        );
    });
}

/// The run goes on to `bottom` for the row after this one.
fn keep_run(ui: &Ui, run: RowRun, bottom: f32) {
    ui.data_mut(|d| d.insert_temp(row_run_id(), RowRun { bottom, ..run }));
}

/// A list choice in a row: egui's combo box as a filled control with a chevron, in the focus
/// language of every other control. What it opens is egui's own list, in the launcher's style.
pub struct Combo<'a>(egui::ComboBox<'a>);

impl<'a> Combo<'a> {
    pub fn from_id_salt(id: impl egui::AsIdSalt) -> Self {
        Self(
            egui::ComboBox::from_id_salt(id)
                .height(COMBO_LIST_HEIGHT)
                .icon(|ui, rect, _, _| {
                    let at = Rect::from_center_size(rect.center(), Vec2::splat(17.0));
                    icons::paint(ui.painter(), Icon::Down, at, *ON_SURFACE_VARIANT);
                }),
        )
    }

    pub fn selected_text(self, text: impl egui::IntoAtoms<'a>) -> Self {
        Self(self.0.selected_text(text))
    }

    pub fn height(self, height: f32) -> Self {
        Self(self.0.height(height))
    }

    pub fn width(self, width: f32) -> Self {
        Self(self.0.width(width))
    }

    /// The button never grows past the width it has: a longer choice ends in "…" there.
    pub fn truncate(self) -> Self {
        Self(self.0.truncate())
    }

    pub fn show_ui<R>(
        self,
        ui: &mut Ui,
        add: impl FnOnce(&mut Ui) -> R,
    ) -> egui::InnerResponse<Option<R>> {
        self.show(ui, None, false, add)
    }

    /// [`Self::show_ui`] for a list to choose several options from ([`many_option`]): a pick, by pointer,
    /// key, controller or remote, leaves it open and the focus where it is, until Escape or B.
    pub fn show_many_ui<R>(
        self,
        ui: &mut Ui,
        add: impl FnOnce(&mut Ui) -> R,
    ) -> egui::InnerResponse<Option<R>> {
        let outside = egui::PopupCloseBehavior::CloseOnClickOutside;
        Self(self.0.close_behavior(outside)).show(ui, None, true, add)
    }

    /// [`Self::show_ui`] with a search over its options: `add` lists those that `words` finds, and closes
    /// the list ([`Ui::close`]) when one is clicked, as a click in the field leaves it open.
    pub fn show_search_ui<R>(
        self,
        ui: &mut Ui,
        words: &mut String,
        add: impl FnOnce(&mut Ui, &str) -> R,
    ) -> egui::InnerResponse<Option<R>> {
        let typed = std::cell::RefCell::new(words);
        let outside = egui::PopupCloseBehavior::CloseOnClickOutside;
        Self(self.0.close_behavior(outside)).show(ui, Some(&typed), false, |ui| {
            add(ui, typed.borrow().as_str())
        })
    }

    fn show<R>(
        self,
        ui: &mut Ui,
        search: Option<&std::cell::RefCell<&mut String>>,
        many: bool,
        add: impl FnOnce(&mut Ui) -> R,
    ) -> egui::InnerResponse<Option<R>> {
        let under = ui.painter().add(egui::Shape::Noop);
        // The id egui will give the list's first option, read before it is drawn so a controller
        // or the keyboard can land on it the moment the list opens (`combo_focus`).
        let mut first_option = None;
        let mut typing = false;
        let shown = ui.scope(|ui| {
            ui.spacing_mut().interact_size.y = COMBO_HEIGHT;
            ui.spacing_mut().button_padding = vec2(14.0, 8.0);
            ui.style_mut()
                .text_styles
                .insert(egui::TextStyle::Button, semibold(text::CONTROL));
            let widgets = &mut ui.visuals_mut().widgets;
            for look in [
                &mut widgets.inactive,
                &mut widgets.hovered,
                &mut widgets.active,
                &mut widgets.open,
            ] {
                look.weak_bg_fill = Color32::TRANSPARENT;
                look.bg_stroke = Stroke::NONE;
            }
            // A list taller than the screen (Resolution on a TV at 200 %) scrolls to the entry the
            // arrow keys or a controller moved to, as the pages and menus do.
            self.0.show_ui(ui, |ui| {
                combo_list_style(ui);
                let field = Id::unique("combo-search");
                let mut to_options = false;
                if let Some(words) = search {
                    let size = vec2(ui.available_width(), COMBO_HEIGHT);
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    let (words, hint) = (&mut words.borrow_mut(), tr("Search"));
                    let (response, asked) =
                        super::search::field(ui, field, rect, words, &mut false, hint, true);
                    to_options = asked.is_some();
                    typing = response.has_focus() || to_options;
                }
                first_option = Some(ui.next_auto_id());
                // egui treats Left in a menu as "return to the parent menu". A combo has
                // no parent menu. Keep the option focused while the list is still open.
                if ui.input(|i| i.key_pressed(Key::ArrowLeft)) {
                    ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                }
                crate::gui::follow_focus_under(ui, "combo-list", 0.0);
                let contents = add(ui);
                if let Some(first) = first_option.filter(|_| to_options)
                    && let Some(option) = ui.ctx().read_response(first)
                    && option.sense.senses_click()
                {
                    ui.memory_mut(|m| {
                        m.request_focus(first);
                        m.move_focus(egui::FocusDirection::None);
                    });
                }
                // Enter and Space are the field's own while it has the focus.
                let focused = ui
                    .memory(|m| m.focused())
                    .filter(|id| *id != field && !typing);
                let focused = focused.and_then(|id| {
                    ui.ctx()
                        .read_response(id)
                        .filter(|r| r.layer_id == ui.layer_id())
                });
                if let Some(option) = focused {
                    focus_ring_inside(
                        ui.painter(),
                        option.rect,
                        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
                    );
                    // egui closes the list only on the pointer's click. Enter (a controller's A) and
                    // Space pick an option too. Close only when it was pressed inside the list, so
                    // the same key on the button can still open it.
                    if !many
                        && ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space))
                        && option.clicked()
                    {
                        ui.close();
                    }
                }
                contents
            })
        });
        let response = &shown.inner.response;
        combo_focus(ui, response, first_option, typing, many);
        if super::safe_area::duo(ui.ctx()).is_some()
            && ui.layer_id().order == egui::Order::Background
            && egui::ComboBox::is_open(ui.ctx(), response.id)
        {
            // iPhone Duo: a tap beside the open list only closes it. Over the page and under the list,
            // this takes the tap that would also have worked the control it landed on.
            let screen = ui.ctx().content_rect();
            egui::Area::new(response.id.with("list-shield"))
                .order(egui::Order::Middle)
                .fixed_pos(screen.min)
                .show(ui.ctx(), |ui| {
                    ui.allocate_exact_size(screen.size(), Sense::click());
                });
        }
        let round = f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
        let mut shapes = Vec::new();
        glass::control(&mut shapes, ui.ctx(), response.rect, round);
        let feel = glass::feel(ui.ctx(), response, 1.0, 1.0);
        let lift = if egui::ComboBox::is_open(ui.ctx(), response.id) {
            feel.lift.max(1.0)
        } else {
            feel.lift
        };
        paint_lift(&mut shapes, ui.ctx(), response.rect, round, lift);
        ui.painter().set(under, egui::Shape::Vec(shapes));
        focus_ring(
            ui,
            response.rect,
            response,
            crate::theme::plugin_metrics::control_u8(radius::CONTROL),
        );
        shown.inner
    }
}

/// An option of a list to choose several from ([`Combo::show_many_ui`]), with a check mark while it is on.
pub(super) fn many_option(ui: &mut Ui, on: bool, name: &str) -> Response {
    const MARK: f32 = 18.0;
    let mark = egui::IdSalt::new("chosen");
    let atoms = (egui::Atom::custom(mark, Vec2::splat(MARK)), name);
    let drawn = egui::Button::selectable(on, atoms).atom_ui(ui);
    if let Some(rect) = drawn.rect(mark).filter(|_| on) {
        let ink = ui.style().visuals.selection.stroke.color;
        icons::paint(ui.painter(), Icon::Check, rect, ink);
    }
    drawn.response
}

/// egui's options in a drop-down's list as rows of the menu: tall enough for a finger, the current
/// one on the neutral selected fill.
fn combo_list_style(ui: &mut Ui) {
    let menu = super::popover::PopoverPalette::current();
    let style = ui.style_mut();
    style.spacing.button_padding = vec2(12.0, 8.0);
    style.spacing.interact_size.y = MENU_ROW_H;
    style.spacing.item_spacing.y = 2.0;
    let v = &mut style.visuals;
    // The current option has an ink of its own in high contrast.
    v.override_text_color = None;
    v.selection.bg_fill = menu.selected_fill;
    v.selection.stroke = Stroke::new(1.0, menu.selected_ink);
    for look in [&mut v.widgets.hovered, &mut v.widgets.active] {
        look.weak_bg_fill = menu.hover_fill;
        look.bg_stroke = Stroke::NONE;
    }
}

/// Whether the list open now is one of [`Combo::show_many_ui`], which no choice closes.
pub(super) fn list_of_many_open(ctx: &egui::Context) -> bool {
    let drawn = ctx.data(|d| d.get_temp::<u64>(Id::unique("list-of-many")));
    drawn == Some(ctx.cumulative_frame_nr())
}

/// egui leaves focus on the combo button when its list opens, so a controller or the keyboard has
/// to press Down once before the first option is highlighted, as if an empty option sat above it.
/// When the list opens from a key press (not a pointer click), move focus onto its first option at
/// once. On Escape or acceptance, return to the button before the focused option disappears.
/// `typing`: the keys were for the search over the options. `many`: accepting an option keeps the list
/// and the focus in it.
fn combo_focus(
    ui: &Ui,
    button: &Response,
    first_option: Option<egui::Id>,
    typing: bool,
    many: bool,
) {
    let open = egui::ComboBox::is_open(ui.ctx(), button.id);
    let was_open = ui.data_mut(|d| {
        let key = button.id.with("combo-was-open");
        let was = d.get_temp::<bool>(key).unwrap_or(false);
        d.insert_temp(key, open);
        was
    });
    if many && open {
        let frame = ui.ctx().cumulative_frame_nr();
        ui.data_mut(|d| d.insert_temp(Id::unique("list-of-many"), frame));
    }
    let Some(first) = first_option.filter(|_| !(open && typing)) else {
        return;
    };
    let by_key = ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Space));
    if open && !was_open && by_key {
        ui.ctx().memory_mut(|m| m.request_focus(first));
        ui.ctx().request_repaint();
    } else if was_open && (by_key && !many || ui.input(|i| {
        i.key_pressed(Key::Escape)
            || !many && i.events.iter().any(|e| matches!(e, egui::Event::AccessKitActionRequest(r) if r.action == egui::accesskit::Action::Click))
    })) {
        // Escape clears egui focus. Enter and a screen reader's click close the popup after
        // the page draws. Return to this control so the next D-pad press carries on here.
        button.request_focus();
        ui.ctx().request_repaint();
    }
}

pub(super) const COMBO_HEIGHT: f32 = 40.0;
/// How much of a drop-down's list shows before it scrolls, and the height of a row in any menu.
const COMBO_LIST_HEIGHT: f32 = 380.0;
pub(super) const MENU_ROW_H: f32 = 44.0;

/// Buttons side by side, which go on in a second line where iPhone Duo's closed screen has no room.
pub(super) fn button_line<R>(
    ui: &mut Ui,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::InnerResponse<R> {
    if super::safe_area::duo_narrow(ui.ctx()) {
        ui.horizontal_wrapped(add)
    } else {
        ui.horizontal(add)
    }
}

/// A row's switch, list or slider has no text of its own: a screen reader says the row's label for
/// it, and its description, as Android's preferences read their title and summary.
pub(crate) fn name_for_readers(ui: &Ui, response: &Response, label: &str, description: &str) {
    name_field(ui, response.id, label);
    ui.ctx().accesskit_node_builder(response.id, |node| {
        if node.role() != egui::Role::Label
            && node.label().is_none_or(|l| l.trim().is_empty())
            && node.labelled_by().is_empty()
        {
            node.set_label(tr(label));
        }
        if node.description().is_none() {
            node.set_description(tr(description));
        }
    });
}

/// Only Apple TV's keyboard says what a field is called.
const NAMES_FIELDS: bool = cfg!(any(target_os = "tvos", test));

/// The focused field and what its row is called.
#[derive(Clone)]
struct FieldName(egui::Id, String);

/// Says which number belongs to a slider: the slider's response stands for both.
pub(crate) fn slider_field(ui: &Ui, slider: egui::Id, field: egui::Id) {
    if NAMES_FIELDS {
        ui.data_mut(|d| d.insert_temp(slider.with("field"), field));
    }
}

/// Keeps the name of the row for [`field_name`]. A number's own label is its unit.
pub(crate) fn name_field(ui: &Ui, id: egui::Id, label: &str) {
    if !NAMES_FIELDS {
        return;
    }
    let Some(focused) = ui.memory(|m| m.focused()) else {
        return;
    };
    let within = |d: &egui::util::IdTypeMap| d.get_temp(id.with("field")) == Some(focused);
    if !label.trim().is_empty() && (focused == id || ui.data(within)) {
        ui.data_mut(|d| d.insert_temp(egui::Id::NULL, FieldName(focused, tr(label).to_owned())));
    }
}

/// What the row of the focused field is called, where it has a name of its own.
pub fn field_name(ctx: &egui::Context) -> Option<String> {
    let focused = ctx.memory(|m| m.focused())?;
    let FieldName(id, name) = ctx.data(|d| d.get_temp(egui::Id::NULL))?;
    (id == focused).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_called_what_its_row_is_and_not_its_unit() {
        let ctx = egui::Context::default();
        let mut value = 40.0;
        let mut frame = |focus: Option<egui::Id>| {
            if let Some(id) = focus {
                ctx.memory_mut(|m| m.request_focus(id));
            }
            let mut ids = (egui::Id::NULL, egui::Id::NULL);
            let mut output = ctx.run_ui(Default::default(), |ui| {
                let number = crate::theme::step_value(ui, &mut value, 0.0..=90.0, 1.0, |d| {
                    d.suffix(" Mbps")
                });
                name_for_readers(ui, &number, "Bandwidth", "");
                let slider = crate::theme::slider(
                    ui,
                    &mut value,
                    0.0..=90.0,
                    1.0,
                    |v| v.to_string(),
                    |rail| rail,
                    |d| d.suffix(" Mbps"),
                );
                name_for_readers(ui, &slider, "Bitrate", "");
                let field = ui.data(|d| d.get_temp(slider.id.with("field")));
                ids = (number.id, field.expect("a slider has a number"));
            });
            output.textures_delta.clear();
            (ids, field_name(&ctx))
        };
        let ((number, field), none) = frame(None);
        assert_eq!(none, None);
        assert_eq!(frame(Some(number)).1.as_deref(), Some("Bandwidth"));
        assert_eq!(frame(Some(field)).1.as_deref(), Some("Bitrate"));
    }

    #[test]
    fn mobile_dialog_and_cover_grid_follow_each_window_change() {
        use crate::ui::{covers::CoverGrid, frame, safe_area::*};
        use nightjar_policy::viewport_scale::FormFactor;
        let ctx = egui::Context::default();
        for (w, h, foldable, columns, form) in [
            (390., 844., false, 2, FormFactor::Phone),
            (320., 850., false, 2, FormFactor::Phone),
            // The same narrow window beside another app needs room for the Duo's rail.
            (320., 850., true, 1, FormFactor::Phone),
            (469., 669., true, 2, FormFactor::Phone),
            (780., 840., true, 4, FormFactor::Desktop),
            (840., 780., true, 5, FormFactor::Desktop),
            (850., 320., true, 5, FormFactor::Phone),
            (320., 850., true, 1, FormFactor::Phone),
            (320., 850., false, 2, FormFactor::Phone),
        ] {
            let size = vec2(w, h);
            let mobile = MobileContext {
                safe: SafeAreaInsets {
                    top: 24.,
                    bottom: 20.,
                    left: if h < 400. { 60. } else { 0. },
                    right: 0.,
                },
                keyboard_bottom: 130.,
                touch_device: true,
                form: classify_form_factor(true, false, w, h),
                duo: foldable.then(Duo::default),
                ..Default::default()
            }
            .with_rail_room(size, false);
            set_mobile_context(&ctx, mobile);
            let screen = Rect::from_min_size(Pos2::ZERO, size);
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                assert_eq!(form_factor(&ctx), form);
                let center =
                    crate::ui::control_center::geometry_for(screen, form, mobile.safe, None);
                assert!(mobile.safe.inset_rect(screen).contains_rect(center.panel));
                assert_eq!(
                    center.placement == nightjar_policy::control_center::Placement::Sheet,
                    w < 560.
                );
                let (left, right) = frame::margins(&ctx);
                if let Some(duo) = mobile.duo {
                    let rail = nav_rail_rect(screen, mobile.safe, duo, 4);
                    assert!(left >= rail.right(), "{size:?}: rail covers the grid");
                }
                let width = w - left - right;
                let grid = CoverGrid::of(frame::Form::of(&ctx), width, 128.);
                assert_eq!(grid.columns, columns, "{size:?}");
                assert!(grid.width >= 128., "{size:?}");
                assert!(
                    grid.width * columns as f32 + grid.gap * (columns - 1) as f32 <= width + 0.01
                );
                let room = mobile_dialog_room(&ctx, Vec2::ZERO);
                assert_eq!(room.left(), mobile.safe.left);
                assert_eq!(room.bottom(), h - 130.);
                dialog_width(ui, 800.);
                assert!(
                    (ui.available_width() + 2. * (DIALOG_MARGIN + space::M) - room.width()).abs()
                        < 0.01
                );
            })
            .textures_delta
            .clear();
        }
    }

    #[test]
    fn a_spinner_turns_as_evenly_after_a_month_as_at_the_start() {
        let frame = 1.0 / 144.0;
        for started in [0.0, 30.0 * 86_400.0] {
            for i in 0..1_000 {
                let time = started + f64::from(i) * frame;
                let step = spinner_turn(time + frame) - spinner_turn(time);
                let step = step.rem_euclid(std::f32::consts::TAU);
                assert!((step - 4.0 / 144.0).abs() < 1e-4, "{step} at {time}");
            }
        }
    }

    /// The ring of a focused row that is a control itself stands alone: the lines over and under it go.
    #[test]
    fn no_line_runs_through_a_focused_rows_ring() {
        let ctx = egui::Context::default();
        let lines = |focus: Option<usize>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                focused: true,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for n in 0..4 {
                    let rect = surface_row(ui, 52.0, 18.0);
                    let row = ui.interact(rect, Id::unique(("line-row", n)), Sense::click());
                    if focus == Some(n) {
                        row.request_focus();
                    }
                    focused_surface_row(ui, &row);
                }
            });
            output.textures_delta.clear();
            let is_line = |shape: &egui::Shape| {
                matches!(shape, egui::Shape::Rect(r)
                    if r.fill == *OUTLINE_VARIANT && r.rect.height() < 1.5)
            };
            output.shapes.iter().filter(|s| is_line(&s.shape)).count()
        };
        assert_eq!(lines(None), 3, "a line between each two rows");
        lines(Some(1));
        assert_eq!(lines(Some(1)), 1, "none at the focused row");
    }

    #[test]
    fn group_row_builds_background_and_tint_once_per_contiguous_run() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            ..Default::default()
        };
        let mut group1 = Rect::NOTHING;
        let mut group2 = Rect::NOTHING;
        let mut tinted_in_pass = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            column(ui, SETTINGS_W, |ui| {
                let a = group_row(ui, |ui| {
                    ui.label("a");
                });
                let _b = group_row(ui, |ui| {
                    ui.label("b");
                });
                let c = group_row(ui, |ui| {
                    ui.label("c");
                });
                group1 = Rect::from_min_max(
                    Pos2::new(a.left(), a.top()),
                    Pos2::new(a.right(), c.bottom()),
                );
                ui.add_space(24.0);
                let d = group_row(ui, |ui| {
                    ui.label("d");
                });
                let e = group_row(ui, |ui| {
                    ui.label("e");
                });
                group2 = Rect::from_min_max(
                    Pos2::new(d.left(), d.top()),
                    Pos2::new(d.right(), e.bottom()),
                );
            });
            // column() flushed the final run before the pass ended, so tinted sees both cards.
            tinted_in_pass = glass::tinted(ui.ctx());
        });
        output.textures_delta.clear();
        assert_eq!(
            tinted_in_pass.len(),
            2,
            "expected 1 tint per contiguous group (2 total), got {tinted_in_pass:?}"
        );
        assert!(
            (tinted_in_pass[0].top() - group1.top()).abs() < 0.5
                && (tinted_in_pass[0].bottom() - group1.bottom()).abs() < 0.5
        );
        assert!(
            (tinted_in_pass[1].top() - group2.top()).abs() < 0.5
                && (tinted_in_pass[1].bottom() - group2.bottom()).abs() < 0.5
        );

        // Standalone group_row outside column/page_scroll still flushes via on_end_pass.
        let bare_ctx = egui::Context::default();
        let bare_input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
            ..Default::default()
        };
        let mut bare_out = bare_ctx.run_ui(bare_input, |ui| {
            group_row(ui, |ui| {
                ui.label("solo");
            });
        });
        bare_out.textures_delta.clear();
        let has_mesh = bare_out.shapes.iter().any(|s| match &s.shape {
            egui::Shape::Mesh(_) => true,
            egui::Shape::Vec(v) => v.iter().any(|inner| matches!(inner, egui::Shape::Mesh(_))),
            _ => false,
        });
        assert!(
            has_mesh,
            "standalone group_row background must be flushed at end of pass"
        );
    }

    /// A controller's A arrives as Enter: it opens the list, picks from it and closes it.
    #[test]
    fn enter_and_space_open_a_list_and_close_it_with_their_pick() {
        for key in [Key::Enter, Key::Space] {
            let ctx = egui::Context::default();
            let mut picked = 0;
            let mut frame = |pressed: Option<Key>| {
                let events = pressed.map(|key| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                });
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 600.0))),
                    events: events.into_iter().collect(),
                    ..Default::default()
                };
                let mut list = None;
                ctx.run_ui(input, |ui| {
                    let shown =
                        Combo::from_id_salt("side")
                            .selected_text("Pick")
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut picked, 1, "Left");
                                ui.selectable_value(&mut picked, 2, "Right");
                            });
                    list = Some(shown.response.id);
                })
                .textures_delta
                .clear();
                let list = list.expect("the list's button");
                (list, egui::ComboBox::is_open(&ctx, list), picked)
            };
            let (button, ..) = frame(None);
            ctx.memory_mut(|m| m.request_focus(button));
            frame(None);
            frame(Some(key));
            frame(None);
            assert!(frame(None).1, "{key:?} opens the list");
            frame(Some(Key::ArrowDown));
            frame(None);
            frame(Some(key));
            frame(None);
            let (_, open, picked) = frame(None);
            assert_eq!(picked, 2, "{key:?} picks the second entry");
            assert!(!open, "{key:?} closes the list");
        }
    }

    #[test]
    fn a_tap_beside_an_open_list_only_closes_it_on_a_duo() {
        use super::super::safe_area::{Duo, MobileContext, set_mobile_context};
        for duo in [true, false] {
            let ctx = egui::Context::default();
            set_mobile_context(
                &ctx,
                MobileContext {
                    touch_device: true,
                    duo: duo.then(Duo::default),
                    ..MobileContext::default()
                },
            );
            let (mut on, mut right, mut time) = (false, false, 0.0);
            let mut frame = |events: Vec<egui::Event>| {
                time += 0.05;
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(700.0, 600.0))),
                    time: Some(time),
                    events,
                    ..Default::default()
                };
                let (mut switch, mut list) = (Rect::NOTHING, None);
                let mut output = ctx.run_ui(input, |ui| {
                    group_row(ui, |ui| switch = toggle(ui, &mut on).rect);
                    group_row(ui, |ui| {
                        let shown =
                            Combo::from_id_salt("side")
                                .selected_text("Left")
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut right, true, "Right");
                                });
                        list = Some(shown.response);
                    });
                });
                output.textures_delta.clear();
                let list = list.expect("the list's button");
                (
                    switch,
                    list.rect,
                    egui::ComboBox::is_open(&ctx, list.id),
                    on,
                )
            };
            let tap = |pos| {
                let button = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                [
                    vec![egui::Event::PointerMoved(pos), button(true)],
                    vec![button(false), egui::Event::PointerGone],
                    vec![],
                    vec![],
                ]
            };
            frame(vec![]);
            let (switch, list, ..) = frame(vec![]);
            assert_eq!(
                list.top() - switch.bottom() > 20.0,
                duo,
                "{switch:?} {list:?}"
            );
            for events in tap(list.center()) {
                frame(events);
            }
            assert!(frame(vec![]).2, "the list opened");
            for events in tap(switch.center()) {
                frame(events);
            }
            let (_, _, open, on) = frame(vec![]);
            assert!(!open, "the tap closed the list");
            assert_eq!(on, !duo, "the switch under it, on a Duo: {duo}");
            for events in tap(switch.center()) {
                frame(events);
            }
            assert_eq!(frame(vec![]).3, duo, "the next tap reaches the switch");
        }
    }

    #[test]
    fn a_fingertip_that_rolls_a_little_still_taps_on_a_duo() {
        use super::super::safe_area::{Duo, MobileContext, set_mobile_context};
        for (duo, moved, taps) in [(true, 8.5, true), (true, 14.0, false), (false, 8.5, false)] {
            let ctx = egui::Context::default();
            set_mobile_context(
                &ctx,
                MobileContext {
                    touch_device: true,
                    duo: duo.then(Duo::default),
                    ..MobileContext::default()
                },
            );
            let (mut clicked, mut time) = (false, 0.0);
            let mut frame = |events: Vec<egui::Event>| {
                time += 0.05;
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                    time: Some(time),
                    events,
                    ..Default::default()
                };
                let mut rect = Rect::NOTHING;
                let mut output = ctx.run_ui(input, |ui| {
                    let response = button_at_least(
                        ui,
                        None,
                        None,
                        "Right",
                        None,
                        Tone::Quiet,
                        Size::CONTROL,
                        120.0,
                    );
                    clicked |= response.clicked();
                    rect = response.rect;
                });
                output.textures_delta.clear();
                rect
            };
            frame(vec![]);
            let from = frame(vec![]).center();
            let to = from + vec2(0.0, moved);
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
            frame(vec![egui::Event::PointerMoved(to)]);
            frame(vec![button(to, false), egui::Event::PointerGone]);
            assert_eq!(clicked, taps, "on a Duo: {duo}, moved {moved}");
        }
    }

    /// Where a row has no room for both, as on iPhone Duo's closed screen or a phone, its button goes under
    /// its words, which it used to cover. Beside them it stands level with them.
    #[test]
    fn a_rows_button_goes_under_its_words_where_there_is_no_room() {
        use super::super::safe_area::{Duo, MobileContext, set_mobile_context};
        for (duo, width, under) in [
            (true, 466.0, true),
            (true, 951.0, false),
            (false, 466.0, true),
        ] {
            let ctx = egui::Context::default();
            set_mobile_context(
                &ctx,
                MobileContext {
                    touch_device: true,
                    duo: duo.then(Duo::default),
                    ..MobileContext::default()
                },
            );
            let (mut page, mut button, mut last) = (Rect::NOTHING, Rect::NOTHING, Rect::NOTHING);
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 678.0))),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    ui.set_max_width(width - 120.0);
                    page = ui.max_rect();
                    button = row(ui, "The PC's web UI", "Manage the PC's apps, paired devices and streaming settings in its web UI.", |ui| quiet_button(ui, "Open in browser")).rect;
                    last = row(ui, "Frame limiter", "", |ui| quiet_button(ui, "Edit")).rect;
                });
                output.textures_delta.clear();
            }
            assert_eq!(
                button.left() - page.left() < 40.0,
                under,
                "on a Duo: {duo}, {width} wide: {button:?}"
            );
            assert!(page.contains_rect(button), "{button:?} in {page:?}");
            assert!(
                last.left() > page.center().x,
                "a short label keeps its control beside it"
            );
        }
    }
}
