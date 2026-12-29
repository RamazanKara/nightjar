//! Hit targets, hover/focus tracking, curve scrubbing, and live readings for Controller Studio.
//! Pointer and keyboard preview samples stay local to the studio and follow the same
//! per-controller remaps, swaps, and dead zones as live SDL gamepad samples.

use super::StudioLayout;
use crate::gamepad_types::{
    AXIS_NAMES, BUTTON_MAP, BUTTON_NAMES, DeadZones, Mapping, PadSettings, Report,
};
use crate::pads_view::PadEntry;
use crate::strings::tr;
use egui::{CursorIcon, Id, Pos2, Rect, Sense, Ui, Vec2, vec2};

pub(super) type Raw = (u32, [i16; 6]);

/// Duration of a keyboard/double-click momentary pulse in seconds.
const PULSE_SECS: f64 = 0.24;

/// A specific interactive control on the rendered Controller Studio silhouette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ControlTarget {
    Stick(usize),
    Trigger(usize),
    Shoulder(usize),
    Menu(usize),
    Dpad(usize),
    Face(usize),
    Touchpad(usize),
}

impl ControlTarget {
    /// Localized human-readable label for callouts, tooltips, and screen readers.
    pub(super) fn label(self, layout: StudioLayout, swapped: bool) -> String {
        match self {
            Self::Stick(0) => tr("Left stick").to_owned(),
            Self::Stick(_) => format!("{} · {}", tr("Right"), tr(AXIS_NAMES[2])),
            Self::Trigger(i) => tr(AXIS_NAMES[4 + i.min(1)]).to_owned(),
            Self::Shoulder(i) => tr(BUTTON_NAMES[9 + i.min(1)]).to_owned(),
            Self::Menu(i) => tr(BUTTON_NAMES[4 + i.min(2)]).to_owned(),
            Self::Dpad(i) => tr(BUTTON_NAMES[11 + i.min(3)]).to_owned(),
            Self::Face(i) => {
                let idx = i.min(3);
                let glyph = layout.face_labels(swapped)[idx];
                format!("{glyph} · {}", tr(BUTTON_NAMES[idx]))
            }
            Self::Touchpad(0) if layout == StudioLayout::PlayStation => tr("Touchpad").to_owned(),
            Self::Touchpad(0) => format!("{} · {}", tr("Left"), tr("Touchpad")),
            Self::Touchpad(_) => format!("{} · {}", tr("Right"), tr("Touchpad")),
        }
    }

    /// Short compact badge shown on the telemetry strip when hovering/pressing.
    pub(super) fn short_badge(self, layout: StudioLayout, swapped: bool) -> &'static str {
        match self {
            Self::Stick(0) => "L",
            Self::Stick(_) => "R",
            Self::Trigger(0) => "LT",
            Self::Trigger(_) => "RT",
            Self::Shoulder(0) => "LB",
            Self::Shoulder(_) => "RB",
            Self::Menu(0) => "VIEW",
            Self::Menu(1) => "HOME",
            Self::Menu(_) => "MENU",
            Self::Dpad(0) => "↑",
            Self::Dpad(1) => "↓",
            Self::Dpad(2) => "←",
            Self::Dpad(_) => "→",
            Self::Face(i) => layout.face_labels(swapped)[i.min(3)],
            Self::Touchpad(0) => "PAD",
            Self::Touchpad(_) => "R-PAD",
        }
    }
}

/// Live local pointer/keyboard interaction snapshot for one frame.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct PointerInteraction {
    pub raw: Option<Raw>,
    pub hovered: Option<ControlTarget>,
    pub active: Option<ControlTarget>,
    /// Active touchpad/trackpad index and normalized `(0..=1, 0..=1)` finger position.
    pub touchpad_point: Option<(usize, (f32, f32))>,
}

/// Combined live reading rendered by both the controller diagram and the response curve.
pub(super) struct Reading {
    pub report: Report,
    pub zones: DeadZones,
    /// `(raw_magnitude, post_deadzone_output)` of the stick with the most deflection.
    pub stick: (f32, f32),
    /// Index (`0` = left, `1` = right) of the stick currently driving [`Self::stick`].
    pub active_stick: usize,
    /// Raw pre-deadzone stick vectors `[-1.0..=1.0]` with Y positive upward (matching `Report`).
    pub raw_sticks: [(f32, f32); 2],
    /// Raw pre-deadzone trigger travel in `0.0..=1.0` for `[LT, RT]`.
    pub raw_triggers: [f32; 2],
    pub raw_buttons: u32,
    pub hovered: Option<ControlTarget>,
    pub active_control: Option<ControlTarget>,
    pub touchpad_point: Option<(usize, (f32, f32))>,
    /// Hovering over the curve plot without dragging shows a live preview crosshair at `0.0..=1.0`.
    pub curve_hover: Option<f32>,
    /// True when the user is actively dragging across the response curve plot.
    pub curve_dragging: bool,
}

impl Reading {
    pub fn down(&self, index: usize) -> bool {
        self.report.buttons & BUTTON_MAP[index] != 0
    }

    pub fn sample(raw: Raw, map: &Mapping, settings: PadSettings) -> Self {
        let report = map.apply(raw.0, raw.1, settings);
        // Plot the stick with the most travel. Measure after routing axes but before the
        // response curve, so a swapped, inverted or disabled axis cannot move the wrong dot.
        let axis = |source: i8| match source.unsigned_abs() {
            0 => 0.0,
            n => {
                let v = f32::from(raw.1[usize::from(n) - 1]) / 32767.0;
                if source < 0 { -v } else { v }
            }
        };
        let stick_vec = |i: usize| {
            let x = axis(map.axes[i]).clamp(-1.0, 1.0);
            // Report Y is positive-up while SDL raw stick Y is positive-down.
            let y = (-axis(map.axes[i + 1])).clamp(-1.0, 1.0);
            (x, y)
        };
        let magnitude = |i: usize, out: (i16, i16)| {
            let input = axis(map.axes[i]).hypot(axis(map.axes[i + 1]));
            let output = f32::from(out.0).hypot(f32::from(out.1)) / 32767.0;
            (input.min(1.0), output.min(1.0))
        };
        let l = magnitude(0, report.ls);
        let r = magnitude(2, report.rs);
        let active_stick = usize::from(r.0 > l.0);
        let raw_trig = |i: usize| match map.axes[4 + i].unsigned_abs() {
            0 => 0.0,
            n => (f32::from(raw.1[usize::from(n) - 1]) / 32767.0).clamp(0.0, 1.0),
        };
        Self {
            report,
            zones: map.dead_zones(settings.dead_zones),
            stick: if active_stick == 1 { r } else { l },
            active_stick,
            raw_sticks: [stick_vec(0), stick_vec(2)],
            raw_triggers: [raw_trig(0), raw_trig(1)],
            raw_buttons: raw.0,
            hovered: None,
            active_control: None,
            touchpad_point: None,
            curve_hover: None,
            curve_dragging: false,
        }
    }
}

/// Momentary pulse fired by keyboard actuation or double-clicking a stick for L3/R3.
#[derive(Clone, Copy, Debug)]
struct MomentaryPulse {
    raw: Raw,
    target: ControlTarget,
    until: f64,
}

pub(super) struct Geometry {
    pub center: Pos2,
    pub unit: f32,
    /// The keyboard and a screen reader reach the controls themselves. Not on the settings card, where
    /// the buttons around the picture lead to the same settings.
    pub focusable: bool,
    pub sticks: [Pos2; 2],
    pub triggers: [Rect; 2],
    pub shoulders: [Rect; 2],
    pub menu: [Pos2; 3],
    pub dpad: Pos2,
    pub face: [Pos2; 4],
    pub touchpads: [Option<Rect>; 2],
}

impl Geometry {
    pub fn new(panel: Rect, layout: StudioLayout) -> Self {
        let mut stage = panel;
        stage.min.y += 22.0;
        // The line over it, and the vibration test under it.
        stage.max.y -= super::BUTTON_H + 4.0;
        let c = stage.center() + vec2(0.0, 5.0);
        let u = (stage.width() / 234.0)
            .min(stage.height() / 128.0)
            .clamp(0.55, 1.5);
        Self::at(c, u, layout)
    }

    /// The picture for the settings card, whose controls only a pointer presses.
    pub fn card(center: Pos2, unit: f32, layout: StudioLayout) -> Self {
        Self {
            focusable: false,
            ..Self::at(center, unit, layout)
        }
    }

    fn at(c: Pos2, u: f32, layout: StudioLayout) -> Self {
        let p = |x, y| c + vec2(x, y) * u;
        let (ls, dpad, rs) = match layout {
            StudioLayout::PlayStation => (p(-28.0, 10.0), p(-56.0, -10.0), p(28.0, 10.0)),
            StudioLayout::SteamDeck => (p(-62.0, -14.0), p(-87.0, -4.0), p(62.0, -14.0)),
            StudioLayout::Xbox | StudioLayout::Nintendo => {
                (p(-54.0, -10.0), p(-30.0, 8.0), p(30.0, 8.0))
            }
        };
        let deck = layout == StudioLayout::SteamDeck;
        // Nudge Steam Deck face-button cluster right so West (`X`) clears the right-stick outer
        // dashed ring while East (`B`) keeps clean margin inside the chassis rim.
        let cluster = if deck { p(87.8, -4.0) } else { p(56.0, -10.0) };
        let step = if deck { 7.5 } else { 11.5 };
        let y = if deck { -45.0 } else { -36.0 };
        let touchpads = match layout {
            StudioLayout::PlayStation => [
                Some(Rect::from_center_size(
                    p(0.0, -15.0),
                    vec2(54.0 * u, 24.0 * u),
                )),
                None,
            ],
            StudioLayout::SteamDeck => [
                Some(Rect::from_center_size(
                    p(-64.0, 18.0),
                    vec2(20.0 * u, 20.0 * u),
                )),
                Some(Rect::from_center_size(
                    p(64.0, 18.0),
                    vec2(20.0 * u, 20.0 * u),
                )),
            ],
            StudioLayout::Xbox | StudioLayout::Nintendo => [None, None],
        };
        let menu = match layout {
            // DualSense: Create & Options flank the touchpad; PS Home sits cleanly between the sticks.
            StudioLayout::PlayStation => [p(-34.0, -21.0), p(0.0, 10.0), p(34.0, -21.0)],
            // Steam Deck: View & Menu sit above the sticks; Steam Home sits cleanly below the screen.
            StudioLayout::SteamDeck => [p(-52.0, -31.0), p(0.0, 36.0), p(52.0, -31.0)],
            StudioLayout::Xbox | StudioLayout::Nintendo => {
                [-1.0, 0.0, 1.0].map(|side| p(16.0 * side, -12.0))
            }
        };
        Self {
            center: c,
            unit: u,
            focusable: true,
            sticks: [ls, rs],
            menu,
            dpad,
            face: [Vec2::Y, Vec2::X, -Vec2::X, -Vec2::Y].map(|dir| cluster + dir * (step * u)),
            triggers: [-1.0, 1.0]
                .map(|side| Rect::from_center_size(p(side * 60.0, y - 12.0), vec2(34.0, 11.0) * u)),
            shoulders: [-1.0, 1.0]
                .map(|side| Rect::from_center_size(p(side * 58.0, y), vec2(38.0, 8.0) * u)),
            touchpads,
        }
    }

    pub(super) fn stick(&self, index: usize, pos: Pos2) -> Raw {
        let delta = (pos - self.sticks[index]) / (12.5 * self.unit);
        let travel = delta / delta.length().max(1.0) * 32767.0;
        let mut axes = [0; 6];
        axes[index * 2] = travel.x.round() as i16;
        axes[index * 2 + 1] = travel.y.round() as i16;
        (0, axes)
    }

    pub(super) fn trigger(&self, index: usize, pos: Pos2) -> Raw {
        let track = self.triggers[index];
        let fraction = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
        let mut axes = [0; 6];
        axes[4 + index] =
            ((if index == 0 { 1.0 - fraction } else { fraction }) * 32767.0).round() as i16;
        (0, axes)
    }

    fn dpad_index(&self, pos: Pos2) -> usize {
        let offset = pos - self.dpad;
        if offset.x.abs() > offset.y.abs() {
            if offset.x < 0.0 { 2 } else { 3 }
        } else if offset.y < 0.0 {
            0
        } else {
            1
        }
    }

    fn face_index(&self, pos: Pos2) -> usize {
        let center = self.face[0].lerp(self.face[3], 0.5);
        let offset = pos - center;
        if offset.x.abs() > offset.y.abs() {
            if offset.x < 0.0 { 2 } else { 1 }
        } else if offset.y < 0.0 {
            3
        } else {
            0
        }
    }

    fn touchpad_norm(rect: Rect, pos: Pos2) -> (f32, f32) {
        (
            ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0),
            ((pos.y - rect.top()) / rect.height().max(1.0)).clamp(0.0, 1.0),
        )
    }

    /// Reads pointer, hover, double-click/secondary-click L3/R3, touchpad drag, and keyboard
    /// activation for every interactive element on the controller graphic.
    pub(super) fn pointer_interaction(&self, ui: &mut Ui) -> PointerInteraction {
        let id = ui.scope_id().with("controller-preview");
        let pulse_id = id.with("momentary-pulse");
        let now = ui.input(|i| i.time);
        let mut out = PointerInteraction::default();

        let record_pulse = |ui: &Ui, raw: Raw, target: ControlTarget| {
            ui.data_mut(|d| {
                d.insert_temp(
                    pulse_id,
                    MomentaryPulse {
                        raw,
                        target,
                        until: now + PULSE_SECS,
                    },
                );
            });
            ui.ctx().request_repaint();
        };

        let interact = |ui: &mut Ui, key: usize, target: Rect, cursor: CursorIcon| {
            if !self.focusable {
                return ui
                    .interact(target, id.with(key), Sense::CLICK | Sense::DRAG)
                    .on_hover_cursor(cursor);
            }
            let response = ui
                .interact(target, id.with(key), Sense::click_and_drag())
                .on_hover_cursor(cursor);
            // These controls are painted by hand, so egui cannot infer their names.
            response.widget_info(|| {
                let name = match key {
                    0 | 1 => format!(
                        "{}, {}",
                        tr(AXIS_NAMES[key * 2]),
                        tr(AXIS_NAMES[key * 2 + 1])
                    ),
                    2 | 3 => tr(AXIS_NAMES[key + 2]).to_owned(),
                    4 | 5 => tr(BUTTON_NAMES[key + 5]).to_owned(),
                    6 => tr("D-pad").to_owned(),
                    7 => tr("Buttons").to_owned(),
                    8..=10 => tr(BUTTON_NAMES[key - 4]).to_owned(),
                    _ => tr("Touchpad").to_owned(),
                };
                egui::WidgetInfo::labeled(egui::Role::Button, response.enabled(), name)
            });
            if response.has_focus() {
                crate::ui::focus_ring(ui, target.expand(2.0), &response, 10);
            }
            response
        };

        let keyboard_activate = |ui: &Ui, response: &egui::Response| -> bool {
            response.has_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space))
        };

        for i in 0..2 {
            let stick_rect = Rect::from_center_size(self.sticks[i], Vec2::splat(27.0 * self.unit));
            let stick_resp = interact(ui, i, stick_rect, CursorIcon::Grab);
            if stick_resp.hovered() || stick_resp.has_focus() {
                out.hovered = Some(ControlTarget::Stick(i));
            }
            if stick_resp.is_pointer_button_down_on()
                && let Some(pos) = stick_resp.interact_pointer_pos()
            {
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                out.raw = Some(self.stick(i, pos));
                out.active = Some(ControlTarget::Stick(i));
            } else if stick_resp.secondary_clicked()
                || stick_resp.double_clicked()
                || keyboard_activate(ui, &stick_resp)
            {
                record_pulse(ui, (1 << (7 + i), [0; 6]), ControlTarget::Stick(i));
            }

            let trig_resp = interact(
                ui,
                2 + i,
                self.triggers[i].expand2(vec2(2.0, 3.0)),
                CursorIcon::ResizeHorizontal,
            );
            if trig_resp.hovered() || trig_resp.has_focus() {
                out.hovered = Some(ControlTarget::Trigger(i));
            }
            if trig_resp.is_pointer_button_down_on()
                && let Some(pos) = trig_resp.interact_pointer_pos()
            {
                out.raw = Some(self.trigger(i, pos));
                out.active = Some(ControlTarget::Trigger(i));
            } else if keyboard_activate(ui, &trig_resp) {
                let mut axes = [0; 6];
                axes[4 + i] = 32767;
                record_pulse(ui, (0, axes), ControlTarget::Trigger(i));
            }

            let sh_resp = interact(
                ui,
                4 + i,
                self.shoulders[i].expand2(vec2(2.0, 2.0)),
                CursorIcon::PointingHand,
            );
            if sh_resp.hovered() || sh_resp.has_focus() {
                out.hovered = Some(ControlTarget::Shoulder(i));
            }
            if sh_resp.is_pointer_button_down_on() {
                out.raw = Some((1 << (9 + i), [0; 6]));
                out.active = Some(ControlTarget::Shoulder(i));
            } else if keyboard_activate(ui, &sh_resp) {
                record_pulse(ui, (1 << (9 + i), [0; 6]), ControlTarget::Shoulder(i));
            }
        }

        for (i, pos) in self.menu.iter().enumerate() {
            let menu_resp = interact(
                ui,
                8 + i,
                Rect::from_center_size(*pos, Vec2::splat(13.0 * self.unit)),
                CursorIcon::PointingHand,
            );
            if menu_resp.hovered() || menu_resp.has_focus() {
                out.hovered = Some(ControlTarget::Menu(i));
            }
            if menu_resp.is_pointer_button_down_on() {
                out.raw = Some((1 << (4 + i), [0; 6]));
                out.active = Some(ControlTarget::Menu(i));
            } else if keyboard_activate(ui, &menu_resp) {
                record_pulse(ui, (1 << (4 + i), [0; 6]), ControlTarget::Menu(i));
            }
        }

        let cross = Rect::from_center_size(self.dpad, Vec2::splat(22.0 * self.unit));
        let dpad_resp = interact(ui, 6, cross, CursorIcon::PointingHand);
        if let Some(pos) = dpad_resp.hover_pos() {
            out.hovered = Some(ControlTarget::Dpad(self.dpad_index(pos)));
        } else if dpad_resp.has_focus() {
            out.hovered = Some(ControlTarget::Dpad(0));
        }
        if dpad_resp.is_pointer_button_down_on()
            && let Some(pos) = dpad_resp.interact_pointer_pos()
        {
            let dir = self.dpad_index(pos);
            out.raw = Some((1 << (11 + dir), [0; 6]));
            out.active = Some(ControlTarget::Dpad(dir));
        } else if keyboard_activate(ui, &dpad_resp) {
            record_pulse(ui, (1 << 11, [0; 6]), ControlTarget::Dpad(0));
        }

        let face_center = self.face[0].lerp(self.face[3], 0.5);
        let cluster = Rect::from_center_size(
            face_center,
            Vec2::splat((self.face[0].y - face_center.y) * 3.1),
        );
        let face_resp = interact(ui, 7, cluster, CursorIcon::PointingHand);
        if let Some(pos) = face_resp.hover_pos() {
            out.hovered = Some(ControlTarget::Face(self.face_index(pos)));
        } else if face_resp.has_focus() {
            out.hovered = Some(ControlTarget::Face(0));
        }
        if face_resp.is_pointer_button_down_on()
            && let Some(pos) = face_resp.interact_pointer_pos()
        {
            let idx = self.face_index(pos);
            out.raw = Some((1 << idx, [0; 6]));
            out.active = Some(ControlTarget::Face(idx));
        } else if keyboard_activate(ui, &face_resp) {
            record_pulse(ui, (1, [0; 6]), ControlTarget::Face(0));
        }

        for (i, maybe_pad) in self.touchpads.into_iter().enumerate() {
            let Some(pad_rect) = maybe_pad else { continue };
            let tp_resp = interact(ui, 11 + i, pad_rect, CursorIcon::Crosshair);
            if tp_resp.hovered() || tp_resp.has_focus() {
                out.hovered = Some(ControlTarget::Touchpad(i));
            }
            if tp_resp.is_pointer_button_down_on()
                && let Some(pos) = tp_resp.interact_pointer_pos()
            {
                let norm = Self::touchpad_norm(pad_rect, pos);
                out.touchpad_point = Some((i, norm));
                out.raw = Some((1 << 20, [0; 6]));
                out.active = Some(ControlTarget::Touchpad(i));
            } else if let Some(pos) = tp_resp.hover_pos() {
                out.touchpad_point = Some((i, Self::touchpad_norm(pad_rect, pos)));
            } else if keyboard_activate(ui, &tp_resp) {
                record_pulse(ui, (1 << 20, [0; 6]), ControlTarget::Touchpad(i));
            }
        }

        // Apply active momentary pulse when no live pointer hold is active.
        if out.raw.is_none()
            && let Some(pulse) = ui.data(|d| d.get_temp::<MomentaryPulse>(pulse_id))
        {
            if now < pulse.until {
                out.raw = Some(pulse.raw);
                out.active = Some(pulse.target);
                if let ControlTarget::Touchpad(i) = pulse.target {
                    out.touchpad_point = Some((i, (0.5, 0.5)));
                }
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(16));
            } else {
                ui.data_mut(|d| d.remove::<MomentaryPulse>(pulse_id));
            }
        }

        out
    }

    #[cfg(test)]
    fn pointer(&self, ui: &mut Ui) -> Option<Raw> {
        self.pointer_interaction(ui).raw
    }

    pub fn read(
        &self,
        ui: &mut Ui,
        pad: Option<&PadEntry>,
        map: &Mapping,
        settings: PadSettings,
        curve_scrub: Option<f32>,
        curve_hover: Option<f32>,
    ) -> Reading {
        let interaction = self.pointer_interaction(ui);
        let curve_raw = curve_scrub.map(|mag| {
            let mut axes = [0; 6];
            axes[0] = (mag.clamp(0.0, 1.0) * 32767.0).round() as i16;
            (0, axes)
        });
        let raw = interaction
            .raw
            .or(curve_raw)
            .or_else(|| pad?.read_raw.as_ref().map(|read| read()))
            .unwrap_or_default();
        let mut reading = Reading::sample(raw, map, settings);
        reading.hovered = interaction.hovered;
        reading.active_control = interaction
            .active
            .or(curve_scrub.map(|_| ControlTarget::Stick(0)));
        reading.touchpad_point = interaction.touchpad_point;
        reading.curve_hover = curve_hover;
        reading.curve_dragging = curve_scrub.is_some();
        reading
    }

    /// Helper to locate the interactive plot rect inside `curve_rect` before painting so curve
    /// drags feed into the controller diagram on the exact same frame with zero 1-frame lag.
    pub(super) fn interact_curve_plot(
        ui: &mut Ui,
        plot: Rect,
        id: Id,
    ) -> (Option<f32>, Option<f32>) {
        if plot.width() < 24.0 || plot.height() < 24.0 {
            return (None, None);
        }
        let resp = ui
            .interact(plot, id, Sense::click_and_drag())
            .on_hover_cursor(CursorIcon::Crosshair);
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Slider,
                resp.enabled(),
                tr("Stick dead zone").to_owned(),
            )
        });
        if resp.has_focus() {
            crate::ui::focus_ring(ui, plot.expand(2.0), &resp, 6);
        }
        let fraction = |pos: Pos2| ((pos.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
        if resp.is_pointer_button_down_on()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let x = fraction(pos);
            return (Some(x), Some(x));
        }
        if let Some(pos) = resp.hover_pos() {
            return (None, Some(fraction(pos)));
        }
        (None, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_tracks_a_drag_past_the_rim_then_releases() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(320.0, 236.0));
        let geom = Geometry::new(rect, StudioLayout::Xbox);
        let frame = |events| {
            let mut raw = None;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    raw = geom.pointer(ui);
                },
            );
            out.textures_delta.clear();
            raw
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        let origin = geom.sticks[0];
        let end = origin + vec2(90.0, 0.0);
        assert_eq!(frame(vec![]), None);
        frame(vec![egui::Event::PointerMoved(origin)]);
        assert_eq!(frame(vec![button(origin, true)]), Some(Raw::default()));
        assert_eq!(
            frame(vec![egui::Event::PointerMoved(end)]).unwrap().1[0],
            32767
        );
        assert_eq!(frame(vec![button(end, false)]), None);
        for (i, pos) in geom.face.into_iter().enumerate() {
            frame(vec![egui::Event::PointerMoved(pos)]);
            assert_eq!(frame(vec![button(pos, true)]).unwrap().0, 1 << i);
            assert_eq!(frame(vec![button(pos, false)]), None);
        }
    }

    #[test]
    fn touchpad_hover_and_drag_emit_normalized_coordinates_and_click() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(360.0, 240.0));
        let geom = Geometry::new(rect, StudioLayout::PlayStation);
        let tp = geom.touchpads[0].expect("PlayStation has an interactive touchpad");
        let target = tp.lerp_inside(vec2(0.75, 0.25));
        let run = |events| {
            let mut interaction = PointerInteraction::default();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(rect),
                    events,
                    ..Default::default()
                },
                |ui| {
                    interaction = geom.pointer_interaction(ui);
                },
            );
            out.textures_delta.clear();
            interaction
        };
        // Warm up one layout frame so egui registers widget hit rects before pointer hover/press.
        run(vec![]);
        let hovered = run(vec![egui::Event::PointerMoved(target)]);
        assert_eq!(hovered.hovered, Some(ControlTarget::Touchpad(0)));
        assert_eq!(hovered.raw, None);
        let (idx, (nx, ny)) = hovered.touchpad_point.expect("hover tracks touchpad point");
        assert_eq!(idx, 0);
        assert!((nx - 0.75).abs() < 0.05 && (ny - 0.25).abs() < 0.05);

        let pressed = run(vec![egui::Event::PointerButton {
            pos: target,
            pressed: true,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(pressed.raw.unwrap().0, 1 << 20);
        assert_eq!(pressed.active, Some(ControlTarget::Touchpad(0)));
    }

    #[test]
    fn curve_plot_drag_feeds_live_stick_reading_on_same_frame() {
        let ctx = egui::Context::default();
        let plot = Rect::from_min_size(Pos2::new(20.0, 20.0), vec2(200.0, 120.0));
        let geom = Geometry::new(
            Rect::from_min_size(Pos2::ZERO, vec2(320.0, 236.0)),
            StudioLayout::Xbox,
        );
        let mid = plot.lerp_inside(vec2(0.60, 0.50));
        let step = |events| {
            let mut reading_out = None;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (scrub, hover) =
                        Geometry::interact_curve_plot(ui, plot, Id::unique("curve-test"));
                    let map = Mapping {
                        deadzone: 20,
                        ..Default::default()
                    };
                    reading_out =
                        Some(geom.read(ui, None, &map, PadSettings::default(), scrub, hover));
                },
            );
            out.textures_delta.clear();
            reading_out.unwrap()
        };
        step(vec![]);
        step(vec![egui::Event::PointerMoved(mid)]);
        let reading = step(vec![egui::Event::PointerButton {
            pos: mid,
            pressed: true,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert!(reading.curve_dragging);
        assert!((reading.stick.0 - 0.60).abs() < 0.02);
        assert!((reading.stick.1 - 0.50).abs() < 0.03);
        assert!(reading.report.ls.0 > 15000);
    }

    #[test]
    fn drag_exercises_the_stream_mapping_in_each_layout() {
        for layout in StudioLayout::ALL {
            let geom = Geometry::new(Rect::from_min_size(Pos2::ZERO, vec2(320.0, 236.0)), layout);
            let mut map = Mapping {
                deadzone: 25,
                trigger_deadzone: 20,
                ..Default::default()
            };
            map.axes = [3, 4, -1, 2, 6, 5];
            let read = |raw| Reading::sample(raw, &map, PadSettings::default());
            let start = geom.sticks[0];
            let small = read(geom.stick(0, start + vec2(2.0, 0.0)));
            assert!(small.stick.0 > 0.0);
            assert_eq!(small.stick.1, 0.0);
            let big = read(geom.stick(0, start + vec2(200.0, 0.0)));
            assert_eq!(big.report.ls, (0, 0));
            assert!(big.report.rs.0 < -32760);
            assert_eq!(
                read(geom.trigger(0, geom.triggers[0].left_center()))
                    .report
                    .rt,
                255
            );
            assert_eq!(
                read(geom.trigger(1, geom.triggers[1].left_center()))
                    .report
                    .lt,
                0
            );
        }
    }

    #[test]
    fn remapped_buttons_override_global_swap_and_neutral_releases_everything() {
        let mut map = Mapping::default();
        map.buttons[2] = Some(BUTTON_MAP[9]);
        let settings = PadSettings {
            swap: true,
            ..Default::default()
        };
        let reading = Reading::sample((5, [0; 6]), &map, settings);
        assert!(reading.down(1) && reading.down(9));
        assert!(!reading.down(0) && !reading.down(2));
        assert_eq!(
            Reading::sample(Raw::default(), &map, settings).report,
            Report::default()
        );
    }
}
