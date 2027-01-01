//! Brand mark rasterisation and shared slider/value controls.

use super::*;

fn inside(polygon: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut inside = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let (xi, yi) = polygon[i];
        let (xj, yj) = polygon[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// A number field a controller or the arrow keys can leave. egui's `DragValue` edits as soon as it has
/// focus and steps on Up and Down, so those keys changed the value and the user was stuck on the row.
/// Here Up and Down stay with focus navigation like every other row, and Left and Right step the value
/// by `step`. Once the user types into the field, Left and Right move the caret again until focus leaves.
pub fn step_value<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: f64,
    style: impl FnOnce(egui::DragValue<'_>) -> egui::DragValue<'_>,
) -> egui::Response {
    let id = ui.next_auto_id();
    let typing = id.with("typing");
    let mut stepped = false;
    let (low, high) = (range.start().to_f64(), range.end().to_f64());
    // Apply any value committed by the controller numeric keypad popover for this field.
    if let Some(committed) = crate::ui::numpad::take_committed(ui.ctx(), id) {
        let clamped = committed.clamp(low, high);
        if (value.to_f64() - clamped).abs() > f64::EPSILON {
            *value = N::from_f64(clamped);
            stepped = true;
        }
    }
    if ui.is_enabled() && ui.memory(|m| m.has_focus(id)) && !crate::ui::numpad::is_open(ui.ctx()) {
        let pad_active = crate::ui::numpad::pad_active(ui.ctx());
        let open_keypad = ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::F2)
                || (pad_active && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
        });
        if open_keypad {
            let allow_decimal = !N::INTEGRAL;
            crate::ui::numpad::open(ui.ctx(), id, value.to_f64(), low, high, step, allow_decimal);
        }
        let typed = ui.data(|d| d.get_temp::<bool>(typing).unwrap_or(false))
            || ui.input(|i| {
                i.events.iter().any(|e| match e {
                    egui::Event::Text(_) | egui::Event::Paste(_) => true,
                    egui::Event::Key {
                        key, pressed: true, ..
                    } => matches!(key, egui::Key::Backspace | egui::Key::Delete),
                    _ => false,
                })
            });
        if typed {
            ui.data_mut(|d| d.insert_temp(typing, true));
        }
        let (steps, coarse_steps) = ui.input_mut(|i| {
            // Focus has already moved on these (egui reads them before the frame); the field must not step too.
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
            let coarse = i
                .count_and_consume_key(egui::Modifiers::NONE, crate::ui::numpad::KEY_TRIGGER_RIGHT)
                as i64
                + i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::PageUp) as i64
                - i.count_and_consume_key(
                    egui::Modifiers::NONE,
                    crate::ui::numpad::KEY_TRIGGER_LEFT,
                ) as i64
                - i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::PageDown) as i64;
            if typed {
                return (0, coarse);
            }
            let fine = i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight) as i64
                - i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft) as i64;
            (fine, coarse)
        });
        let delta = steps as f64 * step
            + coarse_steps as f64 * crate::ui::numpad::coarse_step_for(low, high, step);
        if delta != 0.0 {
            let before = value.to_f64();
            *value = N::from_f64((before + delta).clamp(low, high));
            stepped = value.to_f64() != before;
        }
    } else {
        ui.data_mut(|d| d.remove::<bool>(typing));
    }
    let mut response = ui.add(style(egui::DragValue::new(value).range(range)));
    // The value changed before the DragValue saw it, so the response would not say so; callers that
    // write the value back on `changed()` (the stream menu's fps) must hear about the step.
    if stepped {
        response.mark_changed();
    }
    if ui.is_enabled() && response.has_focus() {
        // Its text field has just locked every arrow key to the caret; give Up and Down back to focus.
        let filter = egui::EventFilter {
            horizontal_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
    }
    response
}

/// A slider a controller or the arrow keys can leave. egui's slider shows its value in a `DragValue`
/// of its own, which steps on Up and Down once it has focus: Up from the row below landed there and
/// only raised the value (the stream menu's bitrate). Here the value is a [`step_value`] beside the
/// rail, so Up and Down move focus on both, and Left and Right step on both. While the rail is
/// dragged, and for [`VALUE_AFTER_KEY`] seconds after a key step, `shown` of the value floats over the
/// thumb, where a finger on a touch screen does not cover it (nightjar#61).
pub fn slider<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: f64,
    shown: impl Fn(f64) -> String,
    rail: impl FnOnce(egui::Slider<'_>) -> egui::Slider<'_>,
    field: impl FnOnce(egui::DragValue<'_>) -> egui::DragValue<'_>,
) -> egui::Response {
    slider_along(ui, value, range, step, (false, false), shown, rail, field)
}

/// [`slider`] across a column of its own: the rail starts at the column's left edge and the number box
/// ends at its right one. The box keeps the width of its longest value, so the rail holds still while
/// the number changes.
pub fn column_slider<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: f64,
    shown: impl Fn(f64) -> String,
    rail: impl FnOnce(egui::Slider<'_>) -> egui::Slider<'_>,
    field: impl FnOnce(egui::DragValue<'_>) -> egui::DragValue<'_>,
) -> egui::Response {
    slider_along(ui, value, range, step, (false, true), shown, rail, field)
}

/// [`slider`] whose rail runs in equal ratios, for a value across orders of magnitude. The rail
/// has to be told so with `logarithmic(true)` in `rail`.
pub fn log_slider<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: f64,
    shown: impl Fn(f64) -> String,
    rail: impl FnOnce(egui::Slider<'_>) -> egui::Slider<'_>,
    field: impl FnOnce(egui::DragValue<'_>) -> egui::DragValue<'_>,
) -> egui::Response {
    slider_along(ui, value, range, step, (true, false), shown, rail, field)
}

/// [`slider`] without the typed field: the rail alone, `width` wide, for a row that shows the value in
/// its own words. `ringed`: the thumb shows the focus; a row that shows it whole passes false. A controller has one thing to land on, and nothing asks
/// for a number.
pub fn bare_slider<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    id: egui::Id,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: f64,
    width: f32,
    ringed: bool,
) -> egui::Response {
    use crate::ui::design_tokens as t;
    let (low, high) = (range.start().to_f64(), range.end().to_f64());
    let height = ui.available_height().min(t::LAYOUT_TOUCH_MIN);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let mut response = ui.interact(rect, id, egui::Sense::click_and_drag());
    let before = value.to_f64();
    let mut now = before;
    if response.has_focus() && !crate::ui::numpad::is_open(ui.ctx()) {
        // Left and right are the slider's while it has the focus.
        let filter = egui::EventFilter {
            horizontal_arrows: true,
            ..Default::default()
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        let steps = ui.input_mut(|i| {
            let mut count = |key| i.count_and_consume_key(egui::Modifiers::NONE, key) as f64;
            let fine = count(egui::Key::ArrowRight) - count(egui::Key::ArrowLeft);
            let coarse = count(crate::ui::numpad::KEY_TRIGGER_RIGHT) + count(egui::Key::PageUp)
                - count(crate::ui::numpad::KEY_TRIGGER_LEFT)
                - count(egui::Key::PageDown);
            fine * step + coarse * crate::ui::numpad::coarse_step_for(low, high, step)
        });
        now = (now + steps).clamp(low, high);
    }
    let reach = t::SIZE_SLIDER_THUMB / 2.0;
    let run = rect.left() + reach..=rect.right() - reach;
    if let Some(at) = response.interact_pointer_pos() {
        let along = egui::remap_clamp(at.x, run, 0.0..=1.0);
        let raw = low + f64::from(along) * (high - low);
        now = (low + ((raw - low) / step).round() * step).clamp(low, high);
    }
    if now != before {
        *value = N::from_f64(now);
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), value.to_f64(), ""));
    let along = rail_position(value.to_f64(), low, high, false);
    let thumb = paint_bar(ui, rect, reach, along);
    if ringed && response.has_focus() {
        let spot = egui::Rect::from_center_size(thumb, egui::Vec2::splat(t::SIZE_SLIDER_THUMB));
        crate::ui::focus_ring_around(ui, spot, (t::SIZE_SLIDER_THUMB / 2.0) as u8);
    }
    response
}

/// A whole percent as a slider's value shows it, `50%`.
pub fn percent(value: f64) -> String {
    format!("{value:.0}%")
}

/// A bitrate in Mbps as the settings' field shows it, `20.0 Mbps`.
pub fn mbps_text(mbps: f64) -> String {
    format!("{mbps:.1} Mbps")
}

/// How long a slider's value stays over its thumb after the last key step, in seconds; Android's
/// `StepSlider.KEY_VALUE_MS`.
pub const VALUE_AFTER_KEY: f64 = 1.5;

/// What a slider leaves beside its rail for the typed field and the gap before it (`150.0 Mbps`).
const FIELD_ROOM: f32 = 104.0;

/// A slider in less room than this fills it: a phone's row. What is left beside its full length would only
/// look like a mistake.
const NARROW: f32 = 400.0;

/// Whether a slider's value floats over its thumb: while it is dragged, and while it has the focus
/// within [`VALUE_AFTER_KEY`] of a key step `since_step` seconds ago.
pub(super) fn value_floats(dragged: bool, focused: bool, since_step: Option<f64>) -> bool {
    dragged || (focused && since_step.is_some_and(|since| (0.0..VALUE_AFTER_KEY).contains(&since)))
}

/// Where the value floats: centred over the thumb at `thumb`, clear of it, inside `screen`.
pub(super) fn value_rect(thumb: egui::Pos2, label: egui::Vec2, screen: egui::Rect) -> egui::Rect {
    let size = label
        + egui::vec2(
            2.0 * crate::theme::plugin_metrics::gap(space::M),
            2.0 * crate::theme::plugin_metrics::gap(space::XS),
        );
    let bottom = thumb.y - t::SIZE_SLIDER_THUMB / 2.0 - crate::theme::plugin_metrics::gap(space::S);
    let rect = egui::Rect::from_min_size(egui::pos2(thumb.x - size.x / 2.0, bottom - size.y), size);
    let shift = (screen.left() - rect.left()).max(0.0) + (screen.right() - rect.right()).min(0.0);
    rect.translate(egui::vec2(shift, (screen.top() - rect.top()).max(0.0)))
}

/// The value over the thumb: the inverse surface, on top of everything.
fn paint_value(ui: &egui::Ui, thumb: egui::Pos2, shown: String) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        ui.scope_id().with("slider-value"),
    ));
    let galley = painter.layout_no_wrap(shown, FontId::proportional(text::LABEL), *SURFACE);
    let rect = value_rect(thumb, galley.size(), ui.ctx().content_rect());
    painter.rect_filled(
        rect,
        egui::CornerRadius::same(crate::theme::plugin_metrics::inset_u8(radius::SMALL)),
        *ON_SURFACE,
    );
    painter.galley(rect.center() - galley.size() / 2.0, galley, *SURFACE);
}

/// Where `value` stands along a rail, 0 to 1. Only a range above zero runs in ratios here.
pub(super) fn rail_position(value: f64, low: f64, high: f64, ratios: bool) -> f32 {
    let along = if ratios && low > 0.0 {
        (value.max(low) / low).ln() / (high / low).ln()
    } else {
        (value - low) / (high - low)
    };
    if along.is_finite() {
        along.clamp(0.0, 1.0) as f32
    } else {
        0.0
    }
}

#[allow(clippy::too_many_arguments)] // the slider's value, range, step and look, passed as egui takes them
fn slider_along<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: f64,
    (ratios, fills): (bool, bool),
    shown: impl Fn(f64) -> String,
    rail: impl FnOnce(egui::Slider<'_>) -> egui::Slider<'_>,
    field: impl FnOnce(egui::DragValue<'_>) -> egui::DragValue<'_>,
) -> egui::Response {
    let (low, high) = (range.start().to_f64(), range.end().to_f64());
    // A row draws the control beside its words from its end, which would put the box before the rail.
    let at_end = ui.layout().prefer_right_to_left();
    // Under a narrow row's words nothing stands beside it: there it goes to the row's end too.
    let fills = fills || (!at_end && ui.available_width() < NARROW);
    // Across a column and at a row's end the box takes its longest value's width.
    let boxed = (fills || at_end).then(|| {
        let font = ui.style().drag_value_text_style.resolve(ui.style());
        let widest = [low, value.to_f64(), high]
            .map(|value| {
                ui.painter()
                    .layout_no_wrap(shown(value), font.clone(), Color32::PLACEHOLDER)
                    .size()
                    .x
            })
            .into_iter()
            .fold(0.0, f32::max);
        (widest + 2.0 * ui.spacing().button_padding.x).ceil()
    });
    let gap = ui.spacing().item_spacing.x;
    let rail_width = match boxed {
        // Across a column the rail takes all the rest.
        Some(boxed) if fills => (ui.available_width() - boxed - gap).max(48.0),
        // Up to 240 points, less in a narrow row, so the field never leaves the row.
        _ => (ui.available_width() - FIELD_ROOM).clamp(48.0, 240.0),
    };
    let room = match boxed {
        Some(boxed) if at_end => rail_width + gap + boxed,
        _ => ui.available_width(),
    };
    let size = egui::vec2(room, ui.spacing().interact_size.y);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        // egui's slider keeps the input; the rail and thumb are ours, a ruby fill and a white
        // thumb, which egui's one colour for rail and thumb cannot draw.
        let slid = ui
            .scope(|ui| {
                ui.spacing_mut().slider_width = rail_width;
                let v = ui.visuals_mut();
                v.selection.bg_fill = Color32::TRANSPARENT;
                for look in [
                    &mut v.widgets.noninteractive,
                    &mut v.widgets.inactive,
                    &mut v.widgets.hovered,
                    &mut v.widgets.active,
                    &mut v.widgets.open,
                ] {
                    look.bg_fill = Color32::TRANSPARENT;
                    look.fg_stroke = Stroke::NONE;
                    look.bg_stroke = Stroke::NONE;
                }
                ui.add(rail(
                    egui::Slider::new(value, range.clone()).show_value(false),
                ))
            })
            .inner;
        let mut slid = slid;
        if ui.is_enabled() && slid.has_focus() && !crate::ui::numpad::is_open(ui.ctx()) {
            let coarse_steps = ui.input_mut(|i| {
                i.count_and_consume_key(egui::Modifiers::NONE, crate::ui::numpad::KEY_TRIGGER_RIGHT)
                    as i64
                    + i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::PageUp) as i64
                    - i.count_and_consume_key(
                        egui::Modifiers::NONE,
                        crate::ui::numpad::KEY_TRIGGER_LEFT,
                    ) as i64
                    - i.count_and_consume_key(egui::Modifiers::NONE, egui::Key::PageDown) as i64
            });
            if coarse_steps != 0 {
                let before = value.to_f64();
                let coarse = crate::ui::numpad::coarse_step_for(low, high, step);
                *value = N::from_f64((before + coarse_steps as f64 * coarse).clamp(low, high));
                if value.to_f64() != before {
                    slid.mark_changed();
                }
            }
            let pad_active = crate::ui::numpad::pad_active(ui.ctx());
            let open_keypad = ui.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::F2)
                    || (pad_active && i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            });
            if open_keypad {
                crate::ui::numpad::open(
                    ui.ctx(),
                    slid.id,
                    value.to_f64(),
                    low,
                    high,
                    step,
                    !N::INTEGRAL,
                );
            }
        }
        if let Some(committed) = crate::ui::numpad::take_committed(ui.ctx(), slid.id) {
            let clamped = committed.clamp(low, high);
            if (value.to_f64() - clamped).abs() > f64::EPSILON {
                *value = N::from_f64(clamped);
                slid.mark_changed();
            }
        }
        if let Some(boxed) = boxed {
            ui.spacing_mut().interact_size.x = boxed;
        }
        let typed = step_value(ui, value, range, step, field);
        crate::ui::slider_field(ui, slid.id, typed.id);
        let along = rail_position(value.to_f64(), low, high, ratios);
        let thumb = paint_rail(ui, &slid, along);
        let stepped_at = slid.id.with("stepped-at");
        let now = ui.input(|i| i.time);
        if (slid.changed() || typed.changed()) && slid.has_focus() && !slid.dragged() {
            ui.data_mut(|d| d.insert_temp(stepped_at, now));
        }
        let since_step = ui
            .data(|d| d.get_temp::<f64>(stepped_at))
            .map(|at| now - at);
        if value_floats(slid.dragged(), slid.has_focus(), since_step) {
            paint_value(ui, thumb, shown(value.to_f64()));
            if !slid.dragged() {
                ui.ctx().request_repaint_after_secs(
                    (VALUE_AFTER_KEY - since_step.unwrap_or(0.0)) as f32,
                );
            }
        }
        slid | typed
    })
    .inner
}

/// The ruby ring inside a slider's thumb.
const THUMB_RING: f32 = 3.0;

/// The ruby part of the rail, up to the thumb. None at the lowest value: the thumb stands a little
/// inside the rail's end, and the piece beside it would say there is some.
pub(super) fn filled_rail(bar: egui::Rect, thumb_x: f32, along: f32) -> Option<egui::Rect> {
    (along > 0.0).then(|| egui::Rect::from_min_max(bar.min, egui::pos2(thumb_x, bar.bottom())))
}

/// The rail and its thumb; answers where the thumb's centre is.
fn paint_rail(ui: &egui::Ui, slid: &egui::Response, along: f32) -> egui::Pos2 {
    use crate::ui::design_tokens as t;
    // Where egui's slider has its thumb, so a drag stays under the pointer.
    let reach = (slid.rect.height() / 2.5).round();
    let center = paint_bar(ui, slid.rect, reach, along);
    if slid.has_focus() {
        let spot = egui::Rect::from_center_size(center, egui::Vec2::splat(t::SIZE_SLIDER_THUMB));
        crate::ui::focus_ring_around(ui, spot, (t::SIZE_SLIDER_THUMB / 2.0) as u8);
    }
    center
}

/// A slider's bar and thumb in `rect`, the thumb `along` it from `reach` inside either end.
fn paint_bar(ui: &egui::Ui, rect: egui::Rect, reach: f32, along: f32) -> egui::Pos2 {
    use crate::ui::design_tokens as t;
    let thumb_x = egui::lerp(rect.left() + reach..=rect.right() - reach, along);
    let middle = rect.center().y;
    let bar = egui::Rect::from_min_max(
        egui::pos2(rect.left(), middle - t::SIZE_SLIDER_TRACK / 2.0),
        egui::pos2(rect.right(), middle + t::SIZE_SLIDER_TRACK / 2.0),
    );
    let round = egui::CornerRadius::same((t::SIZE_SLIDER_TRACK / 2.0) as u8);
    let painter = ui.painter();
    if high_contrast() {
        painter.rect_filled(bar, round, *SURFACE_LOWEST);
        let edge = Stroke::new(1.0, t::HC_COLOR_RIM);
        painter.rect_stroke(bar, round, edge, egui::StrokeKind::Outside);
    } else {
        painter.rect_filled(bar, round, shade::TINT_TRACK_FILL.get());
    }
    if let Some(filled) = filled_rail(bar, thumb_x, along) {
        painter.rect_filled(filled, round, *MOON);
    }
    let center = egui::pos2(thumb_x, middle);
    let thumb_r = t::SIZE_SLIDER_THUMB / 2.0;
    // White with the fill's ruby inside its edge, so it keeps its shape on a white surface too.
    painter.circle_filled(center, thumb_r, *MOON);
    painter.circle_filled(center, thumb_r - THUMB_RING, knob());
    center
}

/// The colour of the folded bird at a point of its 64-unit square; `None` beside it.
fn mark_at(x: f32, y: f32) -> Option<Color32> {
    let faces = t::NIGHTJAR.iter().rev();
    let mut hit = faces.filter(|(_, face)| inside(face, x, y));
    hit.next().map(|(colour, _)| *colour)
}

/// The folded bird as straight RGBA pixels, `size` square, 4x4 supersampled: the tray's icon.
pub fn logo_rgba(size: usize) -> Vec<u8> {
    let scale = 64.0 / size as f32;
    let mut out = vec![0u8; size * size * 4];
    for (i, pixel) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (px, py) = ((i % size) as f32, (i / size) as f32);
        let (mut sum, mut hits) = ([0u32; 3], 0u32);
        for sample in 0..16 {
            let (sx, sy) = ((sample % 4) as f32, (sample / 4) as f32);
            let at = |start: f32, step: f32| (start + (step + 0.5) / 4.0) * scale;
            if let Some(colour) = mark_at(at(px, sx), at(py, sy)) {
                let [r, g, b, _] = colour.to_array();
                sum = [
                    sum[0] + u32::from(r),
                    sum[1] + u32::from(g),
                    sum[2] + u32::from(b),
                ];
                hits += 1;
            }
        }
        if hits > 0 {
            let [r, g, b] = sum.map(|channel| (channel / hits) as u8);
            *pixel = [r, g, b, (hits * 255 / 16) as u8];
        }
    }
    out
}

/// The launcher header caches this texture at four times its display size.
pub fn logo_image(size: usize) -> egui::ColorImage {
    let mut image = egui::ColorImage::filled([size, size], Color32::TRANSPARENT);
    let scale = 64.0 / size as f32;
    for y in 0..size {
        for x in 0..size {
            if let Some(colour) = mark_at((x as f32 + 0.5) * scale, (y as f32 + 0.5) * scale) {
                image[(x, y)] = colour;
            }
        }
    }
    image
}

/// The folded bird as shapes that fit `rect`, sharp at every size and with no texture to keep: in
/// its own colours, or all in `ink`.
pub fn paint_logo(painter: &egui::Painter, rect: egui::Rect, ink: Option<Color32>) {
    // The first face is the outline under the others, which cover it whole.
    painter.extend(t::NIGHTJAR[1..].iter().map(|(colour, face)| {
        let at = |&(x, y): &(f32, f32)| rect.min + rect.size() * egui::vec2(x, y) / 64.0;
        let colour = ink.unwrap_or(*colour);
        egui::Shape::convex_polygon(face.iter().map(at).collect(), colour, Stroke::NONE)
    }));
}

#[test]
fn folded_mark_keeps_the_wing_beak_and_tail_on_a_clear_canvas() {
    let mark = logo_image(128);
    for (x, y) in [(7, 9), (57, 23), (12, 55), (34, 30)] {
        assert_eq!(mark[(2 * x, 2 * y)].a(), 255);
    }
    for (x, y) in [(1, 1), (12, 36), (61, 43), (63, 63)] {
        assert_eq!(mark[(2 * x, 2 * y)], Color32::TRANSPARENT);
    }
    assert_ne!(mark[(68, 60)], mark[(92, 54)]);
}

/// [`paint_logo`] leaves out the outline below the faces.
#[test]
fn the_faces_of_the_folded_mark_cover_its_outline() {
    let (_, outline) = t::NIGHTJAR[0];
    for step in 0..128 * 128 {
        let (x, y) = ((step % 128) as f32 / 2.0 + 0.2, (step / 128) as f32 / 2.0 + 0.3);
        let covered = t::NIGHTJAR[1..].iter().any(|(_, face)| inside(face, x, y));
        assert!(covered || !inside(outline, x, y), "{x} {y}");
    }
}
