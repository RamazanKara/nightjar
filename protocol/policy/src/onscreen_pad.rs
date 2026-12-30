//! On-screen virtual touch gamepad model, multi-touch finger arbitration, and layout editor math.
//! Pure logic with no I/O or UI toolkit dependency: builds on [`crate::stick`] for bit-accurate
//! analog stick deflection and knob travel, and outputs standard Moonlight gamepad bitmasks.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::gamepad_constants::button as btn;
use crate::stick;

pub mod below;

/// How an on-screen analog stick anchors when touched (`list_osc_stick_mode` in `settings.toml`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OscStickMode {
    /// Stick center snaps to where the thumb lands inside the stick zone.
    #[default]
    Floating,
    /// Stick center stays pinned to its configured base center.
    Fixed,
}

impl OscStickMode {
    pub const ALL: [Self; 2] = [Self::Floating, Self::Fixed];
}

/// Logical identifier for each control on the virtual on-screen gamepad.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlId {
    LeftStick,
    RightStick,
    Dpad,
    FaceCluster,
    Lb,
    Rb,
    Lt,
    Rt,
    L3,
    R3,
    Select,
    Start,
    Guide,
}

impl ControlId {
    pub const ALL: [Self; 13] = [
        Self::LeftStick,
        Self::RightStick,
        Self::Dpad,
        Self::FaceCluster,
        Self::Lb,
        Self::Rb,
        Self::Lt,
        Self::Rt,
        Self::L3,
        Self::R3,
        Self::Select,
        Self::Start,
        Self::Guide,
    ];

    /// Symmetrical counterpart used when mirror-editing layouts.
    pub fn mirror(self) -> Option<Self> {
        Some(match self {
            Self::LeftStick => Self::RightStick,
            Self::RightStick => Self::LeftStick,
            Self::Dpad => Self::FaceCluster,
            Self::FaceCluster => Self::Dpad,
            Self::Lb => Self::Rb,
            Self::Rb => Self::Lb,
            Self::Lt => Self::Rt,
            Self::Rt => Self::Lt,
            Self::L3 => Self::R3,
            Self::R3 => Self::L3,
            Self::Select => Self::Start,
            Self::Start => Self::Select,
            Self::Guide => return None,
        })
    }

    /// Base size factor relative to the shorter screen dimension (before user scale).
    pub fn base_size_ratio(self) -> f32 {
        match self {
            Self::LeftStick | Self::RightStick => 0.30,
            Self::Dpad | Self::FaceCluster => 0.30,
            Self::Lb | Self::Rb | Self::Lt | Self::Rt => 0.14,
            Self::L3 | Self::R3 => 0.11,
            Self::Select | Self::Start | Self::Guide => 0.10,
        }
    }

    /// Whether this control is rendered as a wide pill rather than a square/circle.
    pub fn is_pill(self) -> bool {
        matches!(
            self,
            Self::Lb | Self::Rb | Self::Lt | Self::Rt | Self::Select | Self::Start
        )
    }

    /// True if this control remains shown in "Only show L3/R3" mode.
    pub fn is_l3_r3(self) -> bool {
        matches!(self, Self::L3 | Self::R3)
    }
}

/// The sizes "On-screen controls size" offers, in percent: what a stream draws and takes touches at.
pub const PAD_SIZES: std::ops::RangeInclusive<u32> = 60..=160;

/// The scale of all controls for the size saved, `percent`: an older file may hold one outside
/// [`PAD_SIZES`], which is drawn and touched at the nearest.
pub fn pad_scale(percent: u32) -> f32 {
    percent.clamp(*PAD_SIZES.start(), *PAD_SIZES.end()) as f32 / 100.0
}

/// Normalized placement of one virtual control inside the safe-area rectangle (`0.0..=1.0`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ControlPlacement {
    pub cx: f32,
    pub cy: f32,
    pub scale: f32,
    #[serde(default)]
    pub hidden: bool,
}

impl ControlPlacement {
    pub const fn new(cx: f32, cy: f32) -> Self {
        Self {
            cx,
            cy,
            scale: 1.0,
            hidden: false,
        }
    }

    /// Snaps `(cx, cy)` to an 8-point-equivalent normalized grid (`0.01` steps) and clamps safely.
    pub fn snapped(mut self, snap: bool) -> Self {
        if snap {
            self.cx = (self.cx * 100.0).round() / 100.0;
            self.cy = (self.cy * 100.0).round() / 100.0;
        }
        self.cx = self.cx.clamp(0.05, 0.95);
        self.cy = self.cy.clamp(0.05, 0.95);
        self.scale = self.scale.clamp(0.6, 1.8);
        self
    }
}

/// Saved placements for all virtual controls in one orientation (landscape or portrait).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PadLayout {
    pub controls: BTreeMap<ControlId, ControlPlacement>,
}

impl PadLayout {
    /// A negative centre follows the physical default on every resize until moved.
    pub fn default_below() -> Self {
        Self {
            controls: ControlId::ALL
                .into_iter()
                .map(|id| (id, ControlPlacement::new(-1., -1.)))
                .collect(),
        }
    }

    /// Ergonomic default layout for landscape streaming (iPhone and iPad).
    pub fn default_landscape() -> Self {
        use ControlId::*;
        let controls = BTreeMap::from([
            (Lt, ControlPlacement::new(0.08, 0.16)),
            (Lb, ControlPlacement::new(0.08, 0.30)),
            (Rt, ControlPlacement::new(0.92, 0.16)),
            (Rb, ControlPlacement::new(0.92, 0.30)),
            (LeftStick, ControlPlacement::new(0.14, 0.62)),
            (Dpad, ControlPlacement::new(0.28, 0.80)),
            (FaceCluster, ControlPlacement::new(0.86, 0.56)),
            (RightStick, ControlPlacement::new(0.72, 0.80)),
            (L3, ControlPlacement::new(0.24, 0.44)),
            (R3, ControlPlacement::new(0.76, 0.44)),
            (Select, ControlPlacement::new(0.41, 0.90)),
            (Guide, ControlPlacement::new(0.50, 0.90)),
            (Start, ControlPlacement::new(0.59, 0.90)),
        ]);
        Self { controls }
    }

    /// Ergonomic default layout for portrait streaming (controls sit below the top video picture).
    pub fn default_portrait() -> Self {
        use ControlId::*;
        let controls = BTreeMap::from([
            (Lt, ControlPlacement::new(0.12, 0.46)),
            (Lb, ControlPlacement::new(0.12, 0.54)),
            (Rt, ControlPlacement::new(0.88, 0.46)),
            (Rb, ControlPlacement::new(0.88, 0.54)),
            (LeftStick, ControlPlacement::new(0.20, 0.72)),
            (Dpad, ControlPlacement::new(0.32, 0.88)),
            (FaceCluster, ControlPlacement::new(0.80, 0.70)),
            (RightStick, ControlPlacement::new(0.68, 0.88)),
            (L3, ControlPlacement::new(0.28, 0.58)),
            (R3, ControlPlacement::new(0.72, 0.58)),
            (Select, ControlPlacement::new(0.36, 0.95)),
            (Guide, ControlPlacement::new(0.50, 0.95)),
            (Start, ControlPlacement::new(0.64, 0.95)),
        ]);
        Self { controls }
    }

    /// Moves a control in the layout editor, optionally snapping and mirroring its counterpart.
    pub fn move_control(&mut self, id: ControlId, cx: f32, cy: f32, snap: bool, mirror: bool) {
        if let Some(entry) = self.controls.get_mut(&id) {
            entry.cx = cx;
            entry.cy = cy;
            *entry = entry.snapped(snap);
            let placed = *entry;
            if mirror
                && let Some(other) = id.mirror()
                && let Some(other_entry) = self.controls.get_mut(&other)
            {
                other_entry.cx = 1.0 - placed.cx;
                other_entry.cy = placed.cy;
                *other_entry = other_entry.snapped(snap);
            }
        }
    }

    /// Scales a control in the layout editor, optionally mirroring its counterpart.
    pub fn scale_control(&mut self, id: ControlId, scale: f32, mirror: bool) {
        let clamped = scale.clamp(0.6, 1.8);
        if let Some(entry) = self.controls.get_mut(&id) {
            entry.scale = clamped;
        }
        if mirror
            && let Some(other) = id.mirror()
            && let Some(other_entry) = self.controls.get_mut(&other)
        {
            other_entry.scale = clamped;
        }
    }
}

/// Safe-area-bounded rectangle in logical points where the on-screen gamepad is rendered.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PadBounds {
    /// Logical points per millimetre in the lower pane, zero in the usual overlay.
    pub below_mm: f32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl PadBounds {
    pub fn short_side(self) -> f32 {
        self.w.min(self.h).max(1.0)
    }

    /// Returns `(center_x, center_y, width, height)` in logical points for `id`.
    pub fn control_rect(
        self,
        id: ControlId,
        placement: ControlPlacement,
        global_scale: f32,
    ) -> (f32, f32, f32, f32) {
        if self.below_mm > 0. {
            let b = below::button(id, self.w, self.h, self.below_mm);
            let scale = placement.scale * global_scale;
            let w = (b.w * scale).min(self.w);
            let h = (b.h * scale).min(self.h);
            let (x, y) = if placement.cx < 0. {
                (b.x, b.y)
            } else {
                (placement.cx * self.w, placement.cy * self.h)
            };
            return (
                self.x + x.clamp(w * 0.5, self.w - w * 0.5),
                self.y + y.clamp(h * 0.5, self.h - h * 0.5),
                w,
                h,
            );
        }
        let cx = self.x + placement.cx * self.w;
        let cy = self.y + placement.cy * self.h;
        let base = self.short_side() * id.base_size_ratio() * placement.scale * global_scale;
        // Below 98 points the 44 point minimum no longer fits, and `clamp` panics when its lower
        // bound is above the upper one: the pane's size wins.
        let clamped = base.max(44.0).min(self.short_side() * 0.45);
        if id.is_pill() {
            (cx, cy, clamped * 1.45, (clamped * 0.72).max(40.0))
        } else {
            (cx, cy, clamped, clamped)
        }
    }
}

/// Visibility rule matching Android's `PadVisibility`.
pub fn should_show_onscreen_pad(
    enabled: bool,
    auto_hide: bool,
    only_l3_r3: bool,
    physical_gamepad_connected: bool,
) -> bool {
    if !enabled {
        return false;
    }
    if auto_hide && physical_gamepad_connected && !only_l3_r3 {
        return false;
    }
    true
}

/// Complete virtual controller snapshot ready to feed into the Moonlight gamepad packet sender.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VirtualGamepadState {
    /// Moonlight button bitmask (`nightjar_policy::gamepad_constants`).
    pub buttons: u32,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left_stick_x: i16,
    pub left_stick_y: i16,
    pub right_stick_x: i16,
    pub right_stick_y: i16,
}

/// Runtime stick visuals for rendering the movable thumb knob.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StickVisual {
    pub active: bool,
    /// Origin in logical points (base center in Fixed mode, landing thumb point in Floating mode).
    pub origin_x: f32,
    pub origin_y: f32,
    /// Normalized deflection `(-1.0..=1.0)`, up positive.
    pub deflect_x: f32,
    pub deflect_y: f32,
}

#[derive(Clone, Copy, Debug)]
struct ActiveContact {
    control: ControlId,
    origin_x: f32,
    origin_y: f32,
    cur_x: f32,
    cur_y: f32,
}

/// Multi-touch runtime state for the virtual on-screen gamepad.
#[derive(Clone, Debug, Default)]
pub struct OnScreenPadRuntime {
    contacts: BTreeMap<u64, ActiveContact>,
    pub left_stick: StickVisual,
    pub right_stick: StickVisual,
    pub state: VirtualGamepadState,
}

impl OnScreenPadRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    /// True if `control` currently has an active finger touching it.
    pub fn is_pressed(&self, control: ControlId) -> bool {
        self.contacts.values().any(|c| c.control == control)
    }

    /// Releases every active virtual control (e.g. on backgrounding or opening Control Center).
    pub fn clear(&mut self) {
        self.contacts.clear();
        self.left_stick = StickVisual::default();
        self.right_stick = StickVisual::default();
        self.state = VirtualGamepadState::default();
    }

    /// Handles a touch down in logical points `(px, py)`.
    /// Returns `(consumed, haptic_pulse)`: if `consumed` is `false`, pass the touch to the stream.
    #[allow(clippy::too_many_arguments)]
    pub fn touch_down(
        &mut self,
        finger_id: u64,
        px: f32,
        py: f32,
        bounds: PadBounds,
        layout: &PadLayout,
        global_scale: f32,
        only_l3_r3: bool,
        stick_mode: OscStickMode,
        deadzone_percent: u32,
        swap_face: bool,
    ) -> (bool, bool) {
        let Some((control, cx, cy)) = hit_test(px, py, bounds, layout, global_scale, only_l3_r3)
        else {
            return (false, false);
        };
        let (ox, oy) = match (control, stick_mode) {
            (ControlId::LeftStick | ControlId::RightStick, OscStickMode::Floating) => (px, py),
            _ => (cx, cy),
        };
        self.contacts.insert(
            finger_id,
            ActiveContact {
                control,
                origin_x: ox,
                origin_y: oy,
                cur_x: px,
                cur_y: py,
            },
        );
        self.recompute(bounds, layout, global_scale, deadzone_percent, swap_face);
        (true, true)
    }

    /// Handles a touch motion in logical points `(px, py)`. Returns `true` if owned by the pad.
    #[allow(clippy::too_many_arguments)]
    pub fn touch_move(
        &mut self,
        finger_id: u64,
        px: f32,
        py: f32,
        bounds: PadBounds,
        layout: &PadLayout,
        global_scale: f32,
        deadzone_percent: u32,
        swap_face: bool,
    ) -> bool {
        let Some(contact) = self.contacts.get_mut(&finger_id) else {
            return false;
        };
        contact.cur_x = px;
        contact.cur_y = py;
        self.recompute(bounds, layout, global_scale, deadzone_percent, swap_face);
        true
    }

    /// Handles a touch up/cancel. Returns `true` if the finger was owned by the pad.
    #[allow(clippy::too_many_arguments)]
    pub fn touch_up(
        &mut self,
        finger_id: u64,
        bounds: PadBounds,
        layout: &PadLayout,
        global_scale: f32,
        deadzone_percent: u32,
        swap_face: bool,
    ) -> bool {
        if self.contacts.remove(&finger_id).is_none() {
            return false;
        }
        self.recompute(bounds, layout, global_scale, deadzone_percent, swap_face);
        true
    }

    fn recompute(
        &mut self,
        bounds: PadBounds,
        layout: &PadLayout,
        global_scale: f32,
        deadzone_percent: u32,
        swap_face: bool,
    ) {
        let mut out = VirtualGamepadState::default();
        self.left_stick = StickVisual::default();
        self.right_stick = StickVisual::default();
        let dz = (deadzone_percent.min(50) as f32) / 100.0;

        for contact in self.contacts.values() {
            let Some(&placement) = layout.controls.get(&contact.control) else {
                continue;
            };
            let (cx, cy, w, h) = bounds.control_rect(contact.control, placement, global_scale);
            let size = w.min(h);
            match contact.control {
                ControlId::LeftStick => {
                    let radius = stick::travel(size);
                    let (dx, dy) = stick::deflection(
                        contact.cur_x - contact.origin_x,
                        contact.origin_y - contact.cur_y,
                        radius,
                        dz,
                    );
                    out.left_stick_x = axis_i16(dx);
                    out.left_stick_y = axis_i16(dy);
                    self.left_stick = StickVisual {
                        active: true,
                        origin_x: contact.origin_x,
                        origin_y: contact.origin_y,
                        deflect_x: dx,
                        deflect_y: dy,
                    };
                }
                ControlId::RightStick => {
                    let radius = stick::travel(size);
                    let (dx, dy) = stick::deflection(
                        contact.cur_x - contact.origin_x,
                        contact.origin_y - contact.cur_y,
                        radius,
                        dz,
                    );
                    out.right_stick_x = axis_i16(dx);
                    out.right_stick_y = axis_i16(dy);
                    self.right_stick = StickVisual {
                        active: true,
                        origin_x: contact.origin_x,
                        origin_y: contact.origin_y,
                        deflect_x: dx,
                        deflect_y: dy,
                    };
                }
                ControlId::Dpad => {
                    out.buttons |= dpad_mask(contact.cur_x - cx, contact.cur_y - cy, size * 0.14);
                }
                ControlId::FaceCluster => {
                    out.buttons |= face_mask(
                        contact.cur_x - cx,
                        contact.cur_y - cy,
                        size * 0.12,
                        swap_face,
                    );
                }
                ControlId::Lb => out.buttons |= btn::LB,
                ControlId::Rb => out.buttons |= btn::RB,
                ControlId::Lt => out.left_trigger = 255,
                ControlId::Rt => out.right_trigger = 255,
                ControlId::L3 => out.buttons |= btn::LS_CLK,
                ControlId::R3 => out.buttons |= btn::RS_CLK,
                ControlId::Select => out.buttons |= btn::BACK,
                ControlId::Start => out.buttons |= btn::PLAY,
                ControlId::Guide => out.buttons |= btn::SPECIAL,
            }
        }
        self.state = out;
    }
}

fn hit_test(
    px: f32,
    py: f32,
    bounds: PadBounds,
    layout: &PadLayout,
    global_scale: f32,
    only_l3_r3: bool,
) -> Option<(ControlId, f32, f32)> {
    let mut best: Option<(ControlId, f32, f32, f32)> = None;
    for (&id, &placement) in &layout.controls {
        if placement.hidden || (only_l3_r3 && !id.is_l3_r3()) {
            continue;
        }
        let (cx, cy, w, h) = bounds.control_rect(id, placement, global_scale);
        let dx = px - cx;
        let dy = py - cy;
        let inside = if id.is_pill() {
            dx.abs() <= w * 0.56 && dy.abs() <= h * 0.62
        } else {
            let r = w * 0.55;
            dx * dx + dy * dy <= r * r
        };
        if inside {
            let dist_sq = dx * dx + dy * dy;
            if best.is_none_or(|b| dist_sq < b.3) {
                best = Some((id, cx, cy, dist_sq));
            }
        }
    }
    best.map(|(id, cx, cy, _)| (id, cx, cy))
}

fn axis_i16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

fn dpad_mask(dx: f32, dy: f32, deadzone: f32) -> u32 {
    let mut mask = 0u32;
    if dx < -deadzone {
        mask |= btn::LEFT;
    } else if dx > deadzone {
        mask |= btn::RIGHT;
    }
    if dy < -deadzone {
        mask |= btn::UP;
    } else if dy > deadzone {
        mask |= btn::DOWN;
    }
    mask
}

fn face_mask(dx: f32, dy: f32, deadzone: f32, swap_face: bool) -> u32 {
    if dx * dx + dy * dy < deadzone * deadzone {
        return 0;
    }
    let raw = if dx.abs() >= dy.abs() {
        if dx > 0.0 { btn::B } else { btn::X }
    } else if dy > 0.0 {
        btn::A
    } else {
        btn::Y
    };
    if !swap_face {
        return raw;
    }
    match raw {
        btn::A => btn::B,
        btn::B => btn::A,
        btn::X => btn::Y,
        btn::Y => btn::X,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: PadBounds = PadBounds {
        below_mm: 0.,
        x: 0.0,
        y: 0.0,
        w: 844.0,
        h: 390.0,
    };

    /// The lower pane of a half-open phone at a large interface size, and a window not laid out yet.
    #[test]
    fn controls_have_a_size_in_a_pane_too_small_for_the_minimum() {
        let layout = PadLayout::default_landscape();
        for (w, h) in [(300.0, 93.0), (97.0, 400.0), (1.0, 1.0), (0.0, 0.0)] {
            let bounds = PadBounds { w, h, ..BOUNDS };
            for (id, placement) in &layout.controls {
                let (_, _, width, _) = bounds.control_rect(*id, *placement, 1.0);
                assert!(width > 0.0 && width <= bounds.short_side() * 0.45 * 1.45 + 0.01);
            }
        }
    }

    /// Every size the setting offers changes the controls; none past the ends is offered.
    #[test]
    fn every_size_offered_is_the_size_drawn() {
        for percent in PAD_SIZES {
            assert_eq!(pad_scale(percent), percent as f32 / 100.0);
        }
        assert_eq!((pad_scale(50), pad_scale(180)), (0.6, 1.6));
    }

    #[test]
    fn simultaneous_multitouch_stick_face_and_trigger() {
        let layout = PadLayout::default_landscape();
        let mut rt = OnScreenPadRuntime::new();

        let (ls_x, ls_y, ls_w, _) = BOUNDS.control_rect(
            ControlId::LeftStick,
            layout.controls[&ControlId::LeftStick],
            1.0,
        );
        let (fc_x, fc_y, fc_w, _) = BOUNDS.control_rect(
            ControlId::FaceCluster,
            layout.controls[&ControlId::FaceCluster],
            1.0,
        );
        let (rt_x, rt_y, _, _) =
            BOUNDS.control_rect(ControlId::Rt, layout.controls[&ControlId::Rt], 1.0);

        // Finger 1 lands on LeftStick and pushes full right.
        assert_eq!(
            rt.touch_down(
                1,
                ls_x,
                ls_y,
                BOUNDS,
                &layout,
                1.0,
                false,
                OscStickMode::Fixed,
                8,
                false
            ),
            (true, true)
        );
        assert!(rt.touch_move(
            1,
            ls_x + stick::travel(ls_w),
            ls_y,
            BOUNDS,
            &layout,
            1.0,
            8,
            false
        ));
        // Finger 2 hits bottom of FaceCluster (A button).
        assert_eq!(
            rt.touch_down(
                2,
                fc_x,
                fc_y + fc_w * 0.28,
                BOUNDS,
                &layout,
                1.0,
                false,
                OscStickMode::Fixed,
                8,
                false
            ),
            (true, true)
        );
        // Finger 3 pulls RT trigger.
        assert_eq!(
            rt.touch_down(
                3,
                rt_x,
                rt_y,
                BOUNDS,
                &layout,
                1.0,
                false,
                OscStickMode::Fixed,
                8,
                false
            ),
            (true, true)
        );

        assert_eq!(rt.state.left_stick_x, 32767);
        assert_eq!(rt.state.left_stick_y, 0);
        assert_eq!(rt.state.buttons & btn::A, btn::A);
        assert_eq!(rt.state.right_trigger, 255);

        // Touch in empty center passes through unconsumed.
        assert_eq!(
            rt.touch_down(
                4,
                BOUNDS.w * 0.5,
                BOUNDS.h * 0.35,
                BOUNDS,
                &layout,
                1.0,
                false,
                OscStickMode::Fixed,
                8,
                false
            ),
            (false, false)
        );

        assert!(rt.touch_up(3, BOUNDS, &layout, 1.0, 8, false));
        assert_eq!(rt.state.right_trigger, 0);
        assert_eq!(rt.state.buttons & btn::A, btn::A);
    }

    #[test]
    fn only_l3_r3_hides_other_controls_and_auto_hide_respects_physical_pad() {
        assert!(should_show_onscreen_pad(true, true, false, false));
        assert!(!should_show_onscreen_pad(true, true, false, true));
        assert!(should_show_onscreen_pad(true, true, true, true));
        assert!(!should_show_onscreen_pad(false, false, true, false));

        let layout = PadLayout::default_landscape();
        let mut rt = OnScreenPadRuntime::new();
        let (ls_x, ls_y, _, _) = BOUNDS.control_rect(
            ControlId::LeftStick,
            layout.controls[&ControlId::LeftStick],
            1.0,
        );
        let (l3_x, l3_y, _, _) =
            BOUNDS.control_rect(ControlId::L3, layout.controls[&ControlId::L3], 1.0);
        assert_eq!(
            rt.touch_down(
                1,
                ls_x,
                ls_y,
                BOUNDS,
                &layout,
                1.0,
                true,
                OscStickMode::Fixed,
                8,
                false
            ),
            (false, false)
        );
        assert_eq!(
            rt.touch_down(
                2,
                l3_x,
                l3_y,
                BOUNDS,
                &layout,
                1.0,
                true,
                OscStickMode::Fixed,
                8,
                false
            ),
            (true, true)
        );
        assert_eq!(rt.state.buttons & btn::LS_CLK, btn::LS_CLK);
    }

    #[test]
    fn layout_editor_mirror_and_snap_move_counterparts_symmetrically() {
        let mut layout = PadLayout::default_landscape();
        layout.move_control(ControlId::LeftStick, 0.174, 0.636, true, true);
        let ls = layout.controls[&ControlId::LeftStick];
        let rs = layout.controls[&ControlId::RightStick];
        assert!((ls.cx - 0.17).abs() < 1e-4 && (ls.cy - 0.64).abs() < 1e-4);
        assert!((rs.cx - 0.83).abs() < 1e-4 && (rs.cy - 0.64).abs() < 1e-4);
    }
}
