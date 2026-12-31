//! The tuning line: one setting of the picture at a time in the row's place, so the player sees the game
//! change under it. Up and Down (LT and RT) go from setting to setting, Left and Right turn the one that is
//! shown, Undo takes back what was changed since the line came up, and Done goes back to the row.

use egui::{Context, Id, Key, Modifiers, Rect, Response, Sense, Shape, Stroke, Ui, UiBuilder};
use egui::{pos2, vec2};
use nightjar_policy::control_center::Placement;
use nightjar_policy::ui_feedback_contract::Event;

use super::super::control_center_cards::{inks, line_icon};
use super::super::{Icon as Line, design_tokens as tokens, feedback_hook, lift_shapes, space};
use super::geometry::{self, Room};
use super::pill::Vitals;
use super::row::{GAP, Row, above, notes};
use super::tile::{self, Under, button, button_width, centred};
use super::{Frame, Press, RADIUS, Shown, State, ctrl_tab, stage, steer, surface, triggers};
use crate::glyphs::{self, Piece};
use crate::input_source::InputSource;
use crate::strings::tr;
use crate::theme::{obsidian_ruby as ob, semibold, text};

/// The strip's width at most, and the height of what stands on it.
const STRIP_W: f32 = 1200.0;
const CONTROL_H: f32 = 56.0;
const CONTROL_H_TV: f32 = 76.0;
/// The least the control keeps, with the settings' names beside it and with only the current one.
const CONTROL_W: f32 = 320.0;
const CONTROL_LEAST: f32 = 240.0;
/// The sheet of an upright phone at most.
const SHEET_W: f32 = 480.0;
/// Between the names, the control and the buttons at the end.
const PART_GAP: f32 = space::M;

/// What the line can set and what it says around it.
#[derive(Clone, Copy, Debug)]
pub struct Tuning<'a> {
    /// Each setting's id and its name.
    pub settings: &'a [(&'static str, &'a str)],
    /// Something changed since the line came up.
    pub can_undo: bool,
    /// The button that takes it back.
    pub undo: Option<&'a str>,
    /// The key or button that goes back to the row.
    pub back: Option<&'a str>,
    pub notice: Option<&'a str>,
    pub vitals: Vitals,
}

/// The slider of the setting that is shown.
fn knob_id() -> Id {
    Id::unique("control-center-knob")
}

/// One of the values of the setting that is shown.
fn value_id(at: usize) -> Id {
    Id::unique(("control-center-knob-value", at))
}

fn is_value(id: &Id) -> bool {
    (0..VALUES_MOST).any(|at| value_id(at) == *id)
}

/// More values than any setting of the line has.
const VALUES_MOST: usize = 8;

fn undo_id() -> Id {
    Id::unique("control-center-undo")
}

fn done_id() -> Id {
    Id::unique("control-center-done")
}

/// Where the parts of the line stand.
struct Layout {
    bar: Rect,
    pill: Option<Rect>,
    /// The settings' names; one place alone shows the current one.
    names: Vec<Rect>,
    /// The hints beside the names for the triggers.
    hints: bool,
    /// Undo and Done name the buttons that do it too.
    caps: bool,
    control: Rect,
    undo: Rect,
    done: Rect,
}

fn name_needs(ui: &Ui, tuning: &Tuning<'_>) -> Vec<(f32, f32)> {
    let names = tuning.settings.iter();
    names.map(|(_, name)| needs(ui, name)).collect()
}

/// How narrow a button with this name can be, and how wide it is with room for all of it.
fn needs(ui: &Ui, name: &str) -> (f32, f32) {
    let least = tile::button_least(ui, name).max(geometry::room(ui.ctx()).target());
    (least, button_width(ui, name, None).max(least))
}

/// `area` divided among things with such [`needs`]: each has what it needs and an equal part of the rest, or
/// as much less as brings all of them down alike.
fn beside(area: Rect, needs: &[(f32, f32)]) -> impl Iterator<Item = Rect> {
    let count = needs.len().max(1) as f32;
    let room = area.width() - GAP * (count - 1.0);
    let least: f32 = needs.iter().map(|(least, _)| least).sum();
    let wanted: f32 = needs.iter().map(|(_, wanted)| wanted).sum();
    let mut left = area.left();
    needs.iter().map(move |(own_least, own_wanted)| {
        let width = if room >= wanted {
            own_wanted + (room - wanted) / count
        } else if room >= least {
            own_least + (own_wanted - own_least) * (room - least) / (wanted - least)
        } else {
            own_least * room / least
        };
        let rect = Rect::from_min_size(pos2(left, area.top()), vec2(width, area.height()));
        left = rect.right() + GAP;
        rect
    })
}

/// The room the chevrons take beside the name of the one setting shown.
const REEL_MARK: f32 = 22.0;

fn strip(ui: &Ui, room: &Room, tuning: &Tuning<'_>, hints: Option<f32>) -> Option<Layout> {
    let (pad, high) = if room.tv() {
        (space::S, CONTROL_H_TV)
    } else if room.compact {
        (space::S, CONTROL_H)
    } else {
        (space::M, CONTROL_H)
    };
    let width = room.rect.width().min(STRIP_W).floor();
    let inner = width - 2.0 * pad;
    let least = room.target();
    let ends_of = |caps: bool| {
        let wide = |name, cap: Option<&str>| {
            let cap = cap.filter(|_| caps);
            button_width(ui, name, cap).max(least)
        };
        let (undo, done) = (wide(tr("Undo"), tuning.undo), wide(tr("Done"), tuning.back));
        (undo, done, undo + GAP + done + 2.0 * PART_GAP)
    };
    let (mut undo_w, mut done_w, mut ends) = ends_of(true);
    let widths: Vec<f32> = name_needs(ui, tuning).iter().map(|need| need.1).collect();
    let all: f32 = widths.iter().sum::<f32>() + hints.unwrap_or(0.0);
    let reel = widths.iter().copied().fold(least, f32::max) + REEL_MARK;
    // A couch reads one name at a time.
    let named = !room.tv() && inner - ends - all >= CONTROL_W;
    // What the setting is and does comes before the buttons that do it too.
    let caps = named || inner - ends - reel >= CONTROL_W;
    if !caps {
        (undo_w, done_w, ends) = ends_of(false);
        if inner - ends - reel < CONTROL_LEAST {
            return None;
        }
    }
    let bar = room.stand(vec2(width, high + 2.0 * pad));
    let inside = bar.shrink(pad);
    let mut x = inside.left();
    let mut place = |width: f32| {
        let rect = Rect::from_min_size(pos2(x, inside.top()), vec2(width, high));
        x += width;
        rect
    };
    let names: Vec<Rect> = if named {
        let hint = hints.unwrap_or(0.0) / 2.0;
        place(hint);
        let names = widths.iter().map(|width| place(*width)).collect();
        place(hint);
        names
    } else {
        vec![place(reel)]
    };
    let done = inside.with_min_x(inside.right() - done_w);
    let undo = Rect::from_min_size(
        pos2(done.left() - GAP - undo_w, inside.top()),
        vec2(undo_w, high),
    );
    Some(Layout {
        bar,
        pill: None,
        names,
        hints: named && hints.is_some(),
        caps,
        control: Rect::from_min_max(
            pos2(x + PART_GAP, inside.top()),
            pos2(undo.left() - PART_GAP, inside.bottom()),
        ),
        undo,
        done,
    })
}

/// The same in lines on the sheet of an upright phone, and in the menu under the round button.
fn sheet(ui: &Ui, room: &Room, tuning: &Tuning<'_>) -> Layout {
    let pad = space::M;
    let least = room.target();
    let width = room.rect.width().min(room.sheet_width(SHEET_W)).floor();
    let named = if tuning.settings.len() > 1 {
        CONTROL_H + GAP
    } else {
        0.0
    };
    let high = 2.0 * pad + least + GAP + named + CONTROL_H + GAP + least;
    let bar = room.stand(vec2(width, high));
    let inside = bar.shrink(pad);
    let line = |from: f32, high: f32| {
        Rect::from_min_size(pos2(inside.left(), from), vec2(inside.width(), high))
    };
    let pill = line(inside.top(), least);
    let row = line(pill.bottom() + GAP, CONTROL_H);
    let names = beside(row, &name_needs(ui, tuning)).collect();
    let control = line(pill.bottom() + GAP + named, CONTROL_H);
    let last = line(control.bottom() + GAP, least);
    let half = (last.width() - GAP) / 2.0;
    Layout {
        bar,
        pill: Some(pill),
        names: if named > 0.0 { names } else { Vec::new() },
        hints: false,
        caps: true,
        control,
        undo: last.with_max_x(last.left() + half),
        done: last.with_min_x(last.right() - half),
    }
}

/// Where an arrow or a trigger goes on the line.
fn steer_line(ctx: &Context, state: &mut State, count: usize) {
    let focused = ctx.memory(|m| m.focused());
    let at_end = focused == Some(done_id()) || focused == Some(undo_id());
    let on_pill = focused == Some(super::pill::pill_id());
    let turn = |state: &mut State, to: usize| {
        state.setting = to;
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        steer::go(ctx, None);
        feedback_hook::report(ctx, Event::FocusTick);
    };
    if let Some(forward) = ctrl_tab(ctx).or(state.step.take()) {
        let to = if forward {
            (state.setting + 1).min(count.saturating_sub(1))
        } else {
            state.setting.saturating_sub(1)
        };
        if to != state.setting {
            turn(state, to);
        }
        return;
    }
    let Some(key) = steer::arrow(ctx).filter(|_| !egui::Popup::is_any_open(ctx)) else {
        return;
    };
    match key {
        Key::ArrowDown if on_pill => turn(state, state.setting),
        Key::ArrowDown if at_end => steer::go(ctx, None),
        Key::ArrowDown if state.setting + 1 < count => turn(state, state.setting + 1),
        Key::ArrowDown => steer::go(ctx, Some(done_id())),
        Key::ArrowUp if on_pill => steer::go(ctx, None),
        Key::ArrowUp if at_end => turn(state, state.setting),
        Key::ArrowUp if state.setting > 0 => turn(state, state.setting - 1),
        Key::ArrowUp => steer::go(ctx, Some(super::pill::pill_id())),
        // The slider turns with them itself.
        _ if focused == Some(knob_id()) => {}
        _ => {
            let forward = key == Key::ArrowRight;
            let value = focused.filter(is_value);
            match value.and_then(|id| steer::across(ctx, id, forward, None)) {
                // As at the slider's end, one press too many stays: beside the last value stands Undo.
                Some(to) => steer::go(ctx, to.filter(is_value)),
                None => steer::walk(ctx, key),
            }
        }
    }
}

/// One frame of the tuning line. `control` draws the control of the setting it is given, and gives it the
/// focus when it is told to.
pub fn line(
    ctx: &Context,
    state: &mut State,
    frame: &Frame<'_>,
    tuning: &Tuning<'_>,
    control: impl FnOnce(&mut Ui, &'static str, bool),
) -> Shown {
    let count = tuning.settings.len();
    state.setting = state.setting.min(count.saturating_sub(1));
    steer_line(ctx, state, count);
    let undo = std::mem::take(&mut state.undo)
        | ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z));
    let mut shown = stage(ctx, state, frame, Id::unique("line"), |ui, state, shown| {
        let room = geometry::room(ctx);
        let hints = match frame.input {
            InputSource::Pad(style) if count > 1 => {
                let (left, right) = triggers(style);
                Some([Piece::Pill(left), Piece::Pill(right)])
            }
            _ => None,
        };
        let width = hints.as_ref().map(|hints| {
            let each = hints.each_ref();
            let widest = each.map(|hint| glyphs::width(ui, std::slice::from_ref(hint)));
            2.0 * (widest[0].max(widest[1]) + 2.0 * space::XS)
        });
        let menu = room.keeping(notes(ui, frame, &room, tuning.notice));
        let plan = match room.placement {
            Placement::Dock if room.dropped.is_none() => strip(ui, &room, tuning, width),
            _ => None,
        }
        .unwrap_or_else(|| sheet(ui, &menu, tuning));
        surface(ui, plan.bar, RADIUS);
        let row = Row {
            notice: tuning.notice,
            vitals: tuning.vitals,
            ..Row::default()
        };
        above(ui, state, frame, &room, plan.bar, plan.pill, &row, shown);
        names(ui, state, tuning, &plan);
        if let (Some([left, right]), Some(first), Some(last), true) =
            (hints, plan.names.first(), plan.names.last(), plan.hints)
        {
            let w = glyphs::width(ui, std::slice::from_ref(&left));
            let y = plan.control.center().y;
            glyphs::paint(ui, pos2(first.left() - space::XS - w, y), &[left]);
            glyphs::paint(ui, pos2(last.right() + space::XS, y), &[right]);
        }
        if let Some((id, _)) = tuning.settings.get(state.setting) {
            let mut inside = ui.new_child(UiBuilder::new().max_rect(plan.control));
            inside.spacing_mut().item_spacing = vec2(GAP, 0.0);
            let focus_first = ctx.memory(|m| m.focused().is_none());
            control(&mut inside, id, focus_first);
        }
        let label = tr("Undo");
        let back = button(
            ui,
            plan.undo,
            undo_id(),
            label,
            tuning.undo.filter(|_| plan.caps),
            Under::Fill,
            tuning.can_undo,
        );
        if back.clicked() {
            shown.press = Some(Press::Undo);
        }
        let done = button(
            ui,
            plan.done,
            done_id(),
            tr("Done"),
            tuning.back.filter(|_| plan.caps),
            Under::Fill,
            true,
        );
        if done.clicked() {
            shown.press = Some(Press::Back);
        }
        // What had the focus is gone or cannot be used now.
        if ctx.memory(|m| m.focused().is_none()) {
            done.request_focus();
        }
    });
    if undo && tuning.can_undo {
        shown.press = Some(Press::Undo);
    }
    shown
}

/// The settings' names, or the current one alone between two chevrons where they have no room.
fn names(ui: &Ui, state: &mut State, tuning: &Tuning<'_>, plan: &Layout) {
    let id = |at: usize| Id::unique(("control-center-setting", at));
    if plan.names.len() == 1 && tuning.settings.len() > 1 {
        let (rect, count) = (plan.names[0], tuning.settings.len());
        let name = tuning.settings[state.setting].1;
        // Up and Down, the triggers or a press go on to the next: it needs no focus of its own.
        let response = ui
            .interact(rect, id(0), Sense::CLICK)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let (ink, quiet) = inks();
        let words = rect.with_max_x(rect.right() - REEL_MARK);
        let said = centred(
            ui,
            name,
            semibold(text::CONTROL),
            ink,
            words.width() - 8.0,
            2,
        );
        let at = pos2(words.center().x, rect.center().y - said.size().y / 2.0);
        ui.painter().galley(at, said, ink);
        for (icon, way, more) in [
            (Line::Up, -1.0, state.setting > 0),
            (Line::Down, 1.0, state.setting + 1 < count),
        ] {
            let at = pos2(words.right() + REEL_MARK / 2.0, rect.center().y + 9.0 * way);
            let at = Rect::from_center_size(at, egui::Vec2::splat(18.0));
            let color = if more { ink } else { quiet.gamma_multiply(0.4) };
            line_icon(ui.painter(), icon, at, color);
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        if response.clicked() {
            state.setting = (state.setting + 1) % count;
        }
        return;
    }
    for (at, (rect, (_, name))) in plan.names.iter().zip(tuning.settings).enumerate() {
        let chosen = at == state.setting;
        let response = button(ui, *rect, id(at), name, None, Under::Choice(chosen), true);
        if response.clicked() && !chosen {
            state.setting = at;
            feedback_hook::report(ui.ctx(), Event::Confirm);
        }
    }
}

/// A setting with a scale: its value over the slider, a step at each end.
#[derive(Clone, Copy, Debug)]
pub struct Scale<'a> {
    pub label: &'a str,
    pub shown: &'a str,
    /// The slider's last step; its first is 0.
    pub last: f64,
    /// Whether it is chosen by itself now, where it can be.
    pub auto: Option<bool>,
    /// The switch for that can be pressed now.
    pub auto_enabled: bool,
    pub enabled: bool,
    pub focus_first: bool,
}

/// The least a slider keeps with a step at each of its ends.
const SLIDER_LEAST: f32 = 120.0;

/// Draws `scale` across `ui`. Answers the slider, and whether its Auto was pressed: A on the slider does that
/// too.
pub fn scale(ui: &mut Ui, value: &mut f64, scale: &Scale<'_>) -> (Response, bool) {
    let area = ui.max_rect();
    let step_w = geometry::room(ui.ctx()).target();
    let part = |from: f32, to: f32| area.with_min_x(from).with_max_x(to);
    let mut from = area.left();
    let auto = scale.auto.map(|on| {
        let rect = part(from, from + button_width(ui, tr("Auto"), None).max(step_w));
        from = rect.right() + GAP;
        let id = Id::unique("control-center-knob-auto");
        let enabled = scale.auto_enabled;
        button(ui, rect, id, tr("Auto"), None, Under::Switch(on), enabled)
    });
    // Without room for the steps the slider has all of it: it can be dragged, and the keys step it.
    let stepped = area.right() - from - 2.0 * (step_w + GAP) >= SLIDER_LEAST;
    let less = stepped && step(ui, part(from, from + step_w), scale, "−");
    let more = stepped && step(ui, part(area.right() - step_w, area.right()), scale, "+");
    let ends = if stepped { step_w + GAP } else { 0.0 };
    let middle = part(from + ends, area.right() - ends);
    let (ink, quiet) = inks();
    let color = if scale.enabled { ink } else { quiet };
    let font = semibold(text::CONTROL);
    let words = centred(ui, scale.shown, font, color, middle.width(), 1);
    let words_h = words.size().y;
    // The value stands on the slider, together in the middle, clear of the ring around the thumb.
    let thumb = tokens::SIZE_SLIDER_THUMB + 2.0 * crate::ui::glass::focus_reach(ui.ctx());
    let top = middle.center().y - (words_h + thumb) / 2.0;
    ui.painter()
        .galley(pos2(middle.center().x, top), words, color);
    let along = top + words_h + thumb / 2.0;
    // No higher than the slider takes: it would stand at the top of the rest.
    let rail_h = (2.0 * (middle.bottom() - along)).min(tokens::LAYOUT_TOUCH_MIN);
    let rail = Rect::from_center_size(pos2(middle.center().x, along), vec2(middle.width(), rail_h));
    let mut slider = ui
        .scope_builder(UiBuilder::new().max_rect(rail), |ui| {
            if !scale.enabled {
                ui.disable();
            }
            let range = 0.0..=scale.last;
            crate::theme::bare_slider(ui, knob_id(), value, range, 1.0, rail.width(), true)
        })
        .inner;
    // It is taken hold of anywhere between the two steps, by its value too. With less than the slider's own
    // sense it would lose the focus.
    if scale.enabled {
        ui.interact(middle, knob_id(), Sense::click_and_drag());
    }
    ui.ctx().accesskit_node_builder(slider.id, |node| {
        node.set_label(scale.label);
        node.set_value(scale.shown);
    });
    if scale.enabled && less != more {
        // A value between two steps goes to the next one that way.
        let next = if more {
            (*value + 1e-6).floor() + 1.0
        } else {
            (*value - 1e-6).ceil() - 1.0
        };
        let next = next.clamp(0.0, scale.last);
        if next != *value {
            *value = next;
            slider.mark_changed();
        }
    }
    let pressed_by_key = slider.clicked() && !slider.clicked_by(egui::PointerButton::Primary);
    let toggled = auto.as_ref().is_some_and(|auto| auto.clicked())
        || scale.auto.is_some() && scale.auto_enabled && pressed_by_key;
    if toggled {
        // The slider rests while the setting is chosen by itself: the focus goes to the one that can be used.
        let next = match &auto {
            Some(auto) if scale.auto == Some(false) => auto.id,
            _ => knob_id(),
        };
        ui.memory_mut(|m| m.request_focus(next));
    } else if scale.focus_first {
        match &auto {
            Some(auto) if !scale.enabled => auto.request_focus(),
            _ if scale.enabled => slider.request_focus(),
            _ => {}
        }
    }
    (slider, toggled)
}

/// One step for a pointer. Not in the focus order: the slider beside it takes the arrows.
fn step(ui: &Ui, rect: Rect, scale: &Scale<'_>, sign: &str) -> bool {
    let id = Id::unique(("control-center-knob-step", sign));
    let sense = if scale.enabled {
        Sense::CLICK
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    let (ink, quiet) = inks();
    let color = if scale.enabled {
        ink
    } else {
        quiet.gamma_multiply(0.6)
    };
    let (r, mut shapes) = (
        crate::theme::plugin_metrics::surface(f32::from(tile::RADIUS)),
        Vec::new(),
    );
    if crate::theme::high_contrast() {
        super::super::glass::rim(&mut shapes, ui.ctx(), rect, r, 1.0, &|_| {
            ob::GLASS_SOLID_RIM
        });
    } else {
        super::super::glass::solid(
            &mut shapes,
            ui.ctx(),
            rect,
            r,
            crate::theme::plugin::ink(ob::DRAWER_CARD_FILL, crate::theme::SURFACE_HIGH),
        );
    }
    let held = scale.enabled && response.is_pointer_button_down_on();
    let hovered = scale.enabled && response.hovered();
    lift_shapes(&mut shapes, ui.ctx(), rect, r, hovered, held);
    // Drawn, not written: the two signs differ in weight and height from font to font.
    let (c, arm) = (rect.center(), 7.0);
    let stroke = Stroke::new(2.0, color);
    shapes.push(Shape::hline(c.x - arm..=c.x + arm, c.y, stroke));
    if sign == "+" {
        shapes.push(Shape::vline(c.x, c.y - arm..=c.y + arm, stroke));
    }
    ui.painter().extend(shapes);
    let (said, enabled) = (format!("{} {sign}", scale.label), scale.enabled);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &said));
    response.clicked()
}

/// One of a setting's few values.
#[derive(Clone, Copy, Debug)]
pub struct Value<'a> {
    pub name: &'a str,
    pub enabled: bool,
}

/// A setting with a few values beside each other. With `at_once` moving along them by key or controller takes
/// each, so that the picture shows it; else one is taken when it is pressed. The value that was set back under
/// the focus takes it along. Answers the one taken.
pub fn values(
    ui: &mut Ui,
    values: &[Value<'_>],
    chosen: usize,
    at_once: bool,
    focus_first: bool,
) -> Option<usize> {
    debug_assert!(values.len() <= VALUES_MOST);
    let area = ui.max_rect();
    let needs: Vec<(f32, f32)> = values.iter().map(|value| needs(ui, value.name)).collect();
    let ctx = ui.ctx().clone();
    let along = Id::unique("control-center-knob-values");
    // The value that had the focus in the last frame, and the one that was chosen then.
    let last: Option<(usize, usize)> = ctx.data(|d| d.get_temp(along)).unwrap_or_default();
    if let Some((on, was)) = last
        && at_once
        && on == was
        && was != chosen
        && ctx.memory(|m| m.has_focus(value_id(on)))
    {
        ctx.memory_mut(|m| m.request_focus(value_id(chosen)));
    }
    let (mut picked, mut on) = (None, None);
    for (at, (value, rect)) in values.iter().zip(beside(area, &needs)).enumerate() {
        let selected = at == chosen;
        let under = Under::Choice(selected);
        let response = button(
            ui,
            rect,
            value_id(at),
            value.name,
            None,
            under,
            value.enabled,
        );
        if focus_first && selected {
            response.request_focus();
        }
        let reached = response.has_focus() && at_once && last.is_some_and(|(on, _)| on != at);
        if response.has_focus() {
            on = Some((at, chosen));
        }
        if !selected && (response.clicked() || reached) {
            picked = Some(at);
        }
    }
    ctx.data_mut(|d| d.insert_temp(along, on));
    picked
}
