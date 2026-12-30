//! The dead zones to see and to drag: a stick's as rings on a dial, a trigger's as a mark on its
//! travel, each beside what the game gets. A stick that rests off its middle gets a dead zone suggested
//! that just covers it. The sliders in the rows below set the same values and are the way for the
//! keyboard, a controller and a screen reader.

use super::card::Shown;
use super::input::{Geometry, Reading};
use super::parts::Chosen;
use super::*;
use crate::strings::en;
use crate::ui::icons::Icon;
use egui::{Color32, CursorIcon, Response};

/// A value the player changed on the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum Change {
    Stick(u32),
    StickOuter(u32),
    Trigger(u32),
}

/// A stick must lie still this long to be at rest, and this still.
const REST_SECS: f64 = 1.0;
const STILL: f32 = 0.015;
/// Every stick is a little off its middle.
const NO_DRIFT: f32 = 0.02;
/// One this far out is held there.
const HELD: f32 = 0.3;
/// What the suggestion keeps free over the drift, in percent.
const SPARE: u32 = 2;

/// Where a stick lies and since when.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Rest {
    at: (f32, f32),
    since: Option<f64>,
}

impl Rest {
    /// Follows the stick; how far off its middle it rests, once it does.
    fn step(&mut self, now: f64, at: (f32, f32)) -> Option<f32> {
        let moved = (at.0 - self.at.0).hypot(at.1 - self.at.1) > STILL;
        let since = match self.since {
            Some(since) if !moved && now >= since => since,
            _ => {
                (self.at, self.since) = (at, Some(now));
                now
            }
        };
        let off = at.0.hypot(at.1);
        (now - since >= REST_SECS && off < HELD).then_some(off)
    }

    /// Seconds until a stick that lies off its middle counts as resting there.
    fn wait(&self, now: f64) -> Option<f64> {
        let off = self.at.0.hypot(self.at.1);
        let left = REST_SECS - (now - self.since?);
        (left > 0.0 && off > NO_DRIFT && off < HELD).then_some(left)
    }
}

/// The dead zone that covers a stick resting `off` its middle, where the one in use does not.
fn suggestion(off: f32, zone: u8) -> Option<u32> {
    let wanted = ((off * 100.0).ceil() as u32 + SPARE).min(*crate::config::DEADZONE.end());
    (off > NO_DRIFT && u32::from(zone) < wanted).then_some(wanted)
}

/// Watches the connected controller's sticks, not the pointer that moves the picture's.
fn drift(ui: &Ui, shown: &Shown) -> [Option<f32>; 2] {
    let read = shown.pad.as_ref().and_then(|pad| pad.read_raw.as_ref());
    let id = shown.anim_id.with("rest");
    if read.is_none() || shown.reading.active_control.is_some() {
        ui.data_mut(|d| d.remove::<[Rest; 2]>(id));
        return [None; 2];
    }
    let now = ui.input(|i| i.time);
    let mut rests = ui.data(|d| d.get_temp::<[Rest; 2]>(id)).unwrap_or_default();
    let off = [0, 1].map(|n| rests[n].step(now, shown.reading.raw_sticks[n]));
    let wait = rests.iter().filter_map(|rest| rest.wait(now));
    if let Some(wait) = wait.reduce(f64::min) {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs_f64(wait + 0.02));
    }
    ui.data_mut(|d| d.insert_temp(id, rests));
    off
}

/// Choices side by side, larger where a remote points at them.
pub(in crate::ui) fn pick(
    ui: &mut Ui,
    at: Rect,
    id: Id,
    words: &[&str],
    current: usize,
) -> (Option<usize>, Vec<Response>) {
    if at.height() <= BUTTON_H {
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(at));
        return segments(ui, id, words, Some(current), Some(at.width()));
    }
    let gap = crate::theme::plugin_metrics::gap(space::S);
    let w = (at.width() - gap * (words.len() - 1) as f32) / words.len() as f32;
    let mut picked = None;
    let mut responses = Vec::with_capacity(words.len());
    for (n, word) in words.iter().enumerate() {
        let slot = Rect::from_min_size(
            at.min + vec2(n as f32 * (w + gap), 0.0),
            vec2(w, at.height()),
        );
        let tone = if n == current {
            Tone::Selected
        } else {
            Tone::Quiet
        };
        let face = Face::new(None, word, tone, Size::CONTROL);
        let response = button_in(ui, slot, id.with(n), face, true);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, n == current, *word)
        });
        if response.clicked() {
            picked = Some(n);
        }
        responses.push(response);
    }
    (picked, responses)
}

/// A line of a meter: what it measures, how far along it is, and the number at its end.
fn meter(ui: &Ui, rect: Rect, label_w: f32, label: &str, value: f32, ink: Color32) -> Rect {
    let painter = ui.painter();
    let words = painter.layout_no_wrap(label.to_owned(), regular(text::LABEL), *ON_SURFACE_VARIANT);
    let number = painter.layout_no_wrap(
        format!("{:.0}%", value * 100.0),
        semibold(text::LABEL),
        *ON_SURFACE,
    );
    let y = rect.center().y;
    painter.galley(
        pos2(rect.left(), y - words.size().y / 2.0),
        words,
        *ON_SURFACE_VARIANT,
    );
    painter.galley(
        pos2(rect.right() - number.size().x, y - number.size().y / 2.0),
        number,
        *ON_SURFACE,
    );
    let track = Rect::from_min_max(
        pos2(
            rect.left() + label_w + crate::theme::plugin_metrics::gap(space::M),
            y - 4.0,
        ),
        pos2(rect.right() - 46.0, y + 4.0),
    );
    let (empty, _) = crate::ui::work::rows::progress_colors();
    let round = track.height() / 2.0;
    let mut shapes = Vec::new();
    glass::solid(&mut shapes, ui.ctx(), track, round, empty);
    if high_contrast() {
        glass::rim(&mut shapes, ui.ctx(), track, round, 1.0, &|_| {
            *OUTLINE_VARIANT
        });
    }
    if value > 0.0 {
        let done = (track.width() * value.min(1.0)).max(track.height());
        let bar = Rect::from_min_size(track.min, vec2(done, track.height()));
        glass::solid(&mut shapes, ui.ctx(), bar, round, ink);
    }
    painter.extend(shapes);
    track
}

fn widest(ui: &Ui, labels: &[&str]) -> f32 {
    labels
        .iter()
        .map(|label| {
            ui.painter()
                .layout_no_wrap((*label).to_owned(), regular(text::LABEL), *ON_SURFACE)
                .size()
                .x
        })
        .fold(0.0, f32::max)
}

/// A round handle to drag, with the value beside it. The pointer's only: the slider in the row below
/// is the same value for everyone else.
fn handle(ui: &Ui, at: Pos2, id: Id) -> Response {
    ui.interact(
        Rect::from_center_size(at, egui::Vec2::splat(44.0)),
        id,
        Sense::CLICK | Sense::DRAG,
    )
    .on_hover_cursor(CursorIcon::Grab)
}

/// A handle in the hand: where it was taken, at which value, and whether it has been moved since.
#[derive(Clone, Copy)]
struct Grip {
    from: Pos2,
    value: u8,
    moves: bool,
}

/// The value `handle` is dragged to, up to `most`: the one it had when it was taken and one more for every
/// `percent` points the pointer went `along` since. A press alone changes nothing, wherever on the handle it
/// is, nor does the tremble of a finger that holds it.
fn dragged(
    ui: &Ui,
    handle: &Response,
    value: u8,
    along: egui::Vec2,
    percent: f32,
    most: u32,
) -> Option<u32> {
    const TREMBLE: f32 = 6.0;
    let id = handle.id.with("grip");
    let held = handle.is_pointer_button_down_on();
    let Some(at) = held.then(|| handle.interact_pointer_pos()).flatten() else {
        ui.data_mut(|d| d.remove::<Grip>(id));
        return None;
    };
    let mut grip = ui.data(|d| d.get_temp(id)).unwrap_or(Grip {
        from: at,
        value,
        moves: false,
    });
    grip.moves |= at.distance(grip.from) > TREMBLE;
    ui.data_mut(|d| d.insert_temp(id, grip));
    let to = f32::from(grip.value) + (at - grip.from).dot(along) / percent;
    grip.moves
        .then(|| to.round().clamp(0.0, most as f32) as u32)
}

fn paint_handle(ui: &Ui, at: Pos2, response: &Response) {
    let held = response.is_pointer_button_down_on();
    let r = if held || response.hovered() { 9.5 } else { 8.0 };
    ui.painter()
        .circle(at, r, *ON_SURFACE, Stroke::new(2.0, *NIGHT));
}

/// The stick's dial, its meters and the suggestion.
pub(in crate::ui) fn sticks(
    ui: &mut Ui,
    shown: &Shown,
    chosen: &mut Chosen,
    s: &Settings,
    labels: &Labels<'_>,
    tv: bool,
    links: &mut Vec<(&'static str, Response)>,
) -> Option<Change> {
    /// The dial, and the room its two values need beside it.
    const RADIUS: f32 = 100.0;
    const BESIDE: f32 = 62.0;
    let mut change = None;
    let n = chosen.stick.min(1);
    let zones = shown.zones(s);
    let width = ui.available_width();
    let wide = width >= 560.0;
    let control = if tv { 72.0 } else { BUTTON_H };
    let radius = RADIUS.min((width - 2.0 * BESIDE) / 2.0);
    let dial_h = 2.0 * radius + 16.0;
    let meters_h = 2.0 * 26.0;
    let side_h = control
        + crate::theme::plugin_metrics::gap(space::M)
        + meters_h
        + crate::theme::plugin_metrics::gap(space::M)
        + control;
    let dial_w = if wide { 2.0 * (radius + BESIDE) } else { width };
    let all_h = if wide {
        dial_h.max(side_h)
    } else {
        dial_h + crate::theme::plugin_metrics::gap(space::M) + side_h
    };
    let (rect, _) = ui.allocate_exact_size(vec2(width, all_h), Sense::hover());
    let side = if wide {
        Rect::from_center_size(
            pos2((rect.left() + dial_w + rect.right()) / 2.0, rect.center().y),
            vec2(rect.width() - dial_w, side_h),
        )
    } else {
        Rect::from_min_max(pos2(rect.left(), rect.bottom() - side_h), rect.max)
    };
    let center = pos2(
        rect.left() + dial_w / 2.0,
        if wide {
            rect.center().y
        } else {
            rect.top() + dial_h / 2.0
        },
    );

    let off = drift(ui, shown)[n];
    let own = shown.map.deadzone != 0;
    let wanted = off
        .filter(|_| !own)
        .and_then(|off| suggestion(off, zones.stick));

    // A press beside the handles moves the stick itself, to try the rings without a controller.
    let id = Id::unique("controller-dial");
    let dial = Rect::from_center_size(center, egui::Vec2::splat(2.0 * radius));
    let tried = ui
        .interact(dial, id, Sense::CLICK | Sense::DRAG)
        .on_hover_cursor(CursorIcon::Crosshair);
    let slant = std::f32::consts::FRAC_1_SQRT_2;
    let (to_inner, to_outer) = (vec2(-slant, slant), vec2(slant, -slant));
    const INNER_STEM: f32 = 26.0;
    const OUTER_STEM: f32 = 18.0;
    let zone = f32::from(zones.stick) / 100.0;
    let outer = 1.0 - f32::from(zones.stick_outer) / 100.0;
    let inner_at = center + to_inner * (zone * radius + INNER_STEM);
    let outer_at = center + to_outer * (outer * radius + OUTER_STEM);
    let inner_grip = (!own).then(|| handle(ui, inner_at, id.with("inner")));
    let outer_grip =
        (shown.map.stick_outer_deadzone == 0).then(|| handle(ui, outer_at, id.with("outer")));
    // Both grow along the same slant: the inner one away from the middle, the outer one towards it.
    let percent = radius / 100.0;
    let most = *crate::config::DEADZONE.end();
    let to = |grip: &Response| dragged(ui, grip, zones.stick, to_inner, percent, most);
    if let Some(to) = inner_grip.as_ref().and_then(to) {
        change = Some(Change::Stick(to));
    }
    let most = u32::from(crate::gamepad_types::MAX_STICK_OUTER_DEADZONE);
    let to = |grip: &Response| dragged(ui, grip, zones.stick_outer, to_inner, percent, most);
    if let Some(to) = outer_grip.as_ref().and_then(to) {
        change = Some(Change::StickOuter(to));
    }

    let pressed = tried
        .is_pointer_button_down_on()
        .then(|| tried.interact_pointer_pos())
        .flatten();
    let (raw, out) = match pressed {
        Some(pos) => {
            let to = (pos - center) / radius;
            let to = to / to.length().max(1.0);
            let reading = shown.tried([to.x, to.y], s);
            (reading.raw_sticks[0], reading.report.ls)
        }
        None => (
            shown.reading.raw_sticks[n],
            [shown.reading.report.ls, shown.reading.report.rs][n],
        ),
    };
    let raw = vec2(raw.0, -raw.1);
    let out = vec2(f32::from(out.0), -f32::from(out.1)) / 32767.0;

    if ui.is_rect_visible(dial) {
        let painter = ui.painter();
        let high = high_contrast();
        painter.circle(center, radius, *NIGHT, Stroke::new(1.2, *OUTLINE));
        for dir in [egui::Vec2::X, egui::Vec2::Y] {
            painter.line_segment(
                [center - dir * radius, center + dir * radius],
                Stroke::new(1.0, Ink::now().quiet),
            );
        }
        let zone_r = spring::animate(ui.ctx(), id.with("zone"), zone, spring::FOCUS) * radius;
        let outer_r = spring::animate(ui.ctx(), id.with("outer-r"), outer, spring::FOCUS) * radius;
        if zone_r > 0.5 {
            if !high {
                painter.circle_filled(center, zone_r, shade::TINT_SELECTED_FILL.get());
            }
            painter.circle_stroke(center, zone_r, Stroke::new(1.5, *ON_SURFACE_VARIANT));
        }
        if outer_r < radius - 0.5 {
            painter.circle_stroke(center, outer_r, Stroke::new(1.5, *ON_SURFACE_VARIANT));
        }
        if let Some(wanted) = wanted {
            // The ring that would cover the drift.
            let ring: Vec<Pos2> = OUTER_RING_UNIT
                .iter()
                .map(|dir| center + *dir * (wanted as f32 / 100.0 * radius))
                .collect();
            let dash = Stroke::new(1.8, *crate::theme::WARN);
            painter.extend(Shape::dashed_line(&ring, dash, 3.0, 2.6));
        }
        painter.line_segment(
            [center + to_inner * zone_r, inner_at],
            Stroke::new(1.2, *ON_SURFACE_VARIANT),
        );
        painter.line_segment(
            [center + to_outer * outer_r, outer_at],
            Stroke::new(1.2, *ON_SURFACE_VARIANT),
        );
        // Where the stick is, and where the game sees it.
        painter.line_segment(
            [center + raw * radius, center + out * radius],
            Stroke::new(1.2, *ON_SURFACE_VARIANT),
        );
        painter.circle(
            center + out * radius,
            6.0,
            *ACCENT_TEXT,
            Stroke::new(1.0, *NIGHT),
        );
        painter.circle_stroke(center + raw * radius, 8.5, Stroke::new(1.6, *ON_SURFACE));
        for (grip, at, right, value) in [
            (&inner_grip, inner_at, false, zones.stick),
            (&outer_grip, outer_at, true, zones.stick_outer),
        ] {
            if let Some(grip) = grip {
                paint_handle(ui, at, grip);
            }
            let (align, x) = if right {
                (Align2::LEFT_CENTER, 14.0)
            } else {
                (Align2::RIGHT_CENTER, -14.0)
            };
            value_chip(ui, at + vec2(x, 0.0), align, &format!("{value}%"));
        }
    }
    let percent = |v: egui::Vec2| (v.length().min(1.0) * 100.0).round();
    let name = [tr("Left stick"), tr("Right stick")][n];
    ui.interact(dial, id.with("said"), Sense::hover())
        .widget_info(|| {
            let words = format!(
                "{name}: {}%, {}: {}%",
                percent(raw),
                tr("Game"),
                percent(out)
            );
            egui::WidgetInfo::labeled(egui::Role::Image, true, words)
        });

    // The sides of the dial: which stick, the two meters, and what to do about a drift.
    let choice = Rect::from_min_size(side.min, vec2(side.width(), control));
    let names = [tr("Left stick"), tr("Right stick")];
    let (picked, sides) = pick(ui, choice, id.with("side"), &names, n);
    if let Some(picked) = picked {
        chosen.stick = picked;
    }
    let keys = ["controller-dial-left", "controller-dial-right"];
    links.extend(keys.into_iter().zip(sides));
    let label_w = widest(ui, &[name, tr("Game")]);
    let line = |k: f32| {
        Rect::from_min_size(
            pos2(
                side.left(),
                choice.bottom() + crate::theme::plugin_metrics::gap(space::M) + k * 26.0,
            ),
            vec2(side.width(), 26.0),
        )
    };
    meter(
        ui,
        line(0.0),
        label_w,
        name,
        raw.length().min(1.0),
        *ON_SURFACE_VARIANT,
    );
    meter(
        ui,
        line(1.0),
        label_w,
        tr("Game"),
        out.length().min(1.0),
        *ACCENT_TEXT,
    );

    let buttons = Rect::from_min_max(pos2(side.left(), side.bottom() - control), side.max);
    let icon = if chosen.curve { Icon::Up } else { Icon::Down };
    let suggest = |wanted: u32| format!("{} · {wanted}%", tr("Suggested"));
    let mut size = Size {
        height: control,
        pad: 14.0,
        ..Size::CONTROL
    };
    // Room for both buttons, with a suggestion there or not, so that none moves when one comes.
    let both = Face::new(Some(icon), labels.stick_response, Tone::Plain, size).width(ui)
        + crate::theme::plugin_metrics::gap(space::S)
        + Face::new(None, &suggest(20), Tone::Quiet, size).width(ui);
    if both > buttons.width() {
        size.pad = 6.0;
    }
    let face = Face::new(Some(icon), labels.stick_response, Tone::Plain, size);
    let suggested = wanted.map(suggest);
    // The curve's button keeps its place when a suggestion comes beside it.
    let wanted_w = suggested.as_ref().map_or(0.0, |words| {
        Face::new(None, words, Tone::Quiet, size).width(ui)
            + crate::theme::plugin_metrics::gap(space::S)
    });
    let curve_w = face.width(ui).min(buttons.width() - wanted_w);
    let at = buttons.with_max_x(buttons.left() + curve_w);
    let curve = button_in(ui, at, id.with("curve"), face, true);
    if curve.clicked() {
        chosen.curve = !chosen.curve;
    }
    links.push(("controller-dial-curve", curve));
    if let (Some(words), Some(wanted)) = (&suggested, wanted) {
        let at = Rect::from_min_size(
            pos2(
                at.right() + crate::theme::plugin_metrics::gap(space::S),
                at.top(),
            ),
            vec2(
                wanted_w - crate::theme::plugin_metrics::gap(space::S),
                control,
            ),
        );
        let take = Face::new(None, words, Tone::Quiet, size);
        let said = format!("{}, {words}", labels.stick_deadzone);
        let response = button_in(ui, at, id.with("suggested"), take.said(&said), true);
        if response.clicked() {
            change = Some(Change::Stick(wanted));
        }
        links.push(("controller-dial-suggested", response));
    }

    if chosen.curve {
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        response_curve(ui, shown, s, labels, n, pressed.map(|_| (raw, out)));
    }
    change
}

/// A value that stays readable over the dial's lines.
fn value_chip(ui: &Ui, at: Pos2, align: Align2, words: &str) {
    let galley = ui
        .painter()
        .layout_no_wrap(words.to_owned(), semibold(text::LABEL), *ON_SURFACE);
    let rect = align.anchor_size(at, galley.size());
    ui.painter().galley(rect.min, galley, *ON_SURFACE);
}

/// The curve from the stick to the game, as the Controllers page draws it.
fn response_curve(
    ui: &mut Ui,
    shown: &Shown,
    s: &Settings,
    labels: &Labels<'_>,
    n: usize,
    tried: Option<(egui::Vec2, egui::Vec2)>,
) {
    let size = vec2(ui.available_width(), 220.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let zones = shown.zones(s);
    let layout = curve_plot_rect(ui, rect, zones, labels);
    let id = Id::unique("controller-dial-plot");
    let (scrub, hover) = Geometry::interact_curve_plot(ui, layout.plot, id);
    let mut reading = shown.tried([scrub.unwrap_or(0.0), 0.0], s);
    if scrub.is_none() {
        let (raw, out) = tried.unwrap_or_else(|| {
            let (x, y) = shown.reading.raw_sticks[n];
            let out = [shown.reading.report.ls, shown.reading.report.rs][n];
            let out = vec2(f32::from(out.0), f32::from(out.1)) / 32767.0;
            (vec2(x, y), out)
        });
        reading.stick = (raw.length().min(1.0), out.length().min(1.0));
    }
    reading.curve_hover = hover;
    reading.curve_dragging = scrub.is_some();
    if ui.is_rect_visible(rect) {
        paint_curve_panel(ui, rect, layout, &reading, labels);
    }
}

/// Both triggers: how far each is pulled, where it starts to count, and what the game gets.
pub(in crate::ui) fn triggers(
    ui: &mut Ui,
    shown: &Shown,
    s: &Settings,
    labels: &Labels<'_>,
) -> Option<Change> {
    const LINE_H: f32 = 28.0;
    let zone = shown.zones(s).trigger;
    let own = shown.map.trigger_deadzone != 0;
    let mut change = None;
    let width = ui.available_width();
    let wide = width >= 560.0;
    let gap = if wide {
        crate::theme::plugin_metrics::gap(space::XXL)
    } else {
        crate::theme::plugin_metrics::gap(space::M)
    };
    // The mark's value stands over its bar.
    let over = 22.0;
    let block_h = over + 2.0 * LINE_H;
    let all_h = if wide { block_h } else { 2.0 * block_h + gap };
    let (rect, _) = ui.allocate_exact_size(
        vec2(width, all_h + crate::theme::plugin_metrics::gap(space::S)),
        Sense::hover(),
    );
    let names = [tr(en("Left trigger")), tr(en("Right trigger"))];
    let label_w = widest(ui, &[names[0], names[1], tr("Game")]);
    let block_w = if wide { (width - gap) / 2.0 } else { width };
    for (n, name) in names.into_iter().enumerate() {
        let min = if wide {
            rect.min + vec2(n as f32 * (block_w + gap), 0.0)
        } else {
            rect.min + vec2(0.0, n as f32 * (block_h + gap))
        };
        let line =
            |k: f32| Rect::from_min_size(min + vec2(0.0, over + k * LINE_H), vec2(block_w, LINE_H));
        let id = Id::unique(("controller-trigger", n));
        let track_x = min.x + label_w + crate::theme::plugin_metrics::gap(space::M);
        let track_w = block_w - label_w - crate::theme::plugin_metrics::gap(space::M) - 46.0;
        let pull = Rect::from_min_size(pos2(track_x, line(0.0).top()), vec2(track_w, LINE_H));
        let tried = ui
            .interact(pull, id, Sense::CLICK | Sense::DRAG)
            .on_hover_cursor(CursorIcon::ResizeHorizontal);
        let to = |x: f32| ((x - track_x) / track_w).clamp(0.0, 1.0);
        let mark = pos2(track_x + track_w * f32::from(zone) / 100.0, pull.center().y);
        let grip = (!own).then(|| handle(ui, mark, id.with("mark")));
        let most = u32::from(crate::gamepad_types::MAX_TRIGGER_DEADZONE);
        let right = egui::Vec2::X;
        let pulled = |grip: &Response| dragged(ui, grip, zone, right, track_w / 100.0, most);
        if let Some(to) = grip.as_ref().and_then(pulled) {
            change = Some(Change::Trigger(to));
        }
        let (raw, sent) = match tried
            .is_pointer_button_down_on()
            .then(|| tried.interact_pointer_pos())
            .flatten()
        {
            Some(pos) => {
                let raw = to(pos.x);
                let value = (raw * 32767.0).round() as i16;
                (raw, crate::gamepad_types::trigger(value, zone))
            }
            None => (
                shown.reading.raw_triggers[n],
                [shown.reading.report.lt, shown.reading.report.rt][n],
            ),
        };
        let sent = f32::from(sent) / 255.0;
        if ui.is_rect_visible(rect) {
            let track = meter(ui, line(0.0), label_w, name, raw, *ON_SURFACE_VARIANT);
            meter(ui, line(1.0), label_w, tr("Game"), sent, *ACCENT_TEXT);
            // Up to here a pull does nothing.
            ui.painter().line_segment(
                [
                    pos2(mark.x, track.top() - 8.0),
                    pos2(mark.x, track.bottom() + 4.0),
                ],
                Stroke::new(1.6, *ON_SURFACE),
            );
            let words = format!("{zone}%");
            let half = ui
                .painter()
                .layout_no_wrap(words.clone(), semibold(text::LABEL), *ON_SURFACE)
                .size()
                .x
                / 2.0;
            let at = pos2(mark.x.max(track_x + half), min.y + 2.0);
            value_chip(ui, at, Align2::CENTER_TOP, &words);
            if let Some(grip) = &grip {
                paint_handle(ui, mark, grip);
            }
        }
        ui.interact(
            Rect::from_min_size(min, vec2(block_w, block_h)),
            id.with("said"),
            Sense::hover(),
        )
        .widget_info(|| {
            let words = format!(
                "{name}: {:.0}%, {}: {:.0}%, {}: {zone}%",
                raw * 100.0,
                tr("Game"),
                sent * 100.0,
                labels.trigger_deadzone,
            );
            egui::WidgetInfo::labeled(egui::Role::Image, true, words)
        });
    }
    change
}

impl Shown {
    /// The dead zones this controller streams with: its own, or the settings'.
    fn zones(&self, s: &Settings) -> DeadZones {
        self.map.dead_zones(PadSettings::from(s).dead_zones)
    }

    /// What the game would get from a stick at `at`, with this controller's dead zones.
    fn tried(&self, at: [f32; 2], s: &Settings) -> Reading {
        let [x, y] = at.map(|v| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16);
        let zones = Mapping {
            deadzone: self.map.deadzone,
            stick_outer_deadzone: self.map.stick_outer_deadzone,
            ..Mapping::default()
        };
        Reading::sample((0, [x, y, 0, 0, 0, 0]), &zones, PadSettings::from(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stick_drifts_once_it_rests_off_its_middle_for_a_second() {
        let mut rest = Rest::default();
        let off = (0.08, -0.03);
        assert_eq!(rest.step(10.0, off), None);
        assert_eq!(rest.wait(10.0), Some(1.0), "looks again when it would rest");
        assert_eq!(rest.step(10.5, (0.085, -0.03)), None, "a small tremble");
        let drift = rest.step(11.0, off).expect("at rest");
        assert!((drift - 0.0854).abs() < 0.001, "{drift}");
        assert_eq!(rest.wait(11.0), None, "nothing left to wait for");
        // Moving it starts over, and one held far out is no drift.
        assert_eq!(rest.step(11.1, (0.5, 0.0)), None);
        assert_eq!(rest.step(13.0, (0.5, 0.0)), None);
        assert_eq!(rest.wait(11.2), None, "a held stick asks for no frames");
        // A stick in its middle asks for none either.
        assert_eq!(rest.step(14.0, (0.01, 0.0)), None);
        assert_eq!(rest.wait(14.0), None);
    }

    #[test]
    fn the_suggestion_covers_the_drift_and_goes_once_it_does() {
        assert_eq!(suggestion(0.0854, 0), Some(11));
        assert_eq!(suggestion(0.0854, 10), Some(11));
        assert_eq!(suggestion(0.0854, 11), None);
        assert_eq!(suggestion(0.0854, 20), None);
        assert_eq!(suggestion(0.015, 0), None, "no stick is perfect");
        assert!(suggestion(0.29, 0).unwrap() <= *crate::config::DEADZONE.end());
        // What it suggests really silences the stick.
        for off in [0.021_f32, 0.05, 0.0999, 0.1, 0.2, 0.29] {
            let zone = suggestion(off, 0).unwrap();
            assert_eq!(stick_response(off, zone, 0), 0.0, "{off} under {zone}%");
        }
    }
}
