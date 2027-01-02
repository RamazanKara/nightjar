//! Headset controllers as Xbox gamepad and laser pointer, plus hand-tracking pinch.
//!
//! Ported from Moonlight XR (`Gilleece/moonlight-android-xr` commit `c5f4d08`,
//! `app/src/main/jni/xr-renderer/xr_gamepad.c`, `xr_gamepad.h`, `xr_pinch.c`, `xr_pinch.h`),
//! GPL-3.0-only, Copyright (c) Sean Gilleece and Moonlight Android contributors.
//! Changed by Rubylight, 2027-01-02: adapted to Rust with Nightjar's `ControllerPacket` button
//! flags, Steam Frame & Quest Touch interaction profile paths, and direct ray-to-pixel mouse
//! projection on `ScreenConfig` quad and cylinder layers.

use crate::bar::{BarAction, hit_test_bar};
use crate::screen::{ScreenConfig, Vec3};
use crate::session::PresentationPhase;

/// OpenXR interaction profile paths targeted by Nightjar.
pub const PROFILE_OCULUS_TOUCH: &str = "/interaction_profiles/oculus/touch_controller";
pub const PROFILE_VALVE_STEAM_FRAME: &str = "/interaction_profiles/valve/frame_controller";
pub const PROFILE_KHR_SIMPLE: &str = "/interaction_profiles/khr/simple_controller";

// Nightjar / Moonlight `ControllerPacket` button bitmasks (`ControllerPacket.java`).
pub const PAD_PLAY: u32 = 0x0010;
pub const PAD_LS_CLICK: u32 = 0x0040;
pub const PAD_RS_CLICK: u32 = 0x0080;
pub const PAD_LB: u32 = 0x0100;
pub const PAD_RB: u32 = 0x0200;
pub const PAD_A: u32 = 0x1000;
pub const PAD_B: u32 = 0x2000;
pub const PAD_X: u32 = 0x4000;
pub const PAD_Y: u32 = 0x8000;

// Analog hold-back bits (above the 16-bit standard button flags).
const PAD_HELD_LT: u32 = 0x1_0000;
const PAD_HELD_RT: u32 = 0x2_0000;
const PAD_HELD_LS: u32 = 0x4_0000;
const PAD_HELD_RS: u32 = 0x8_0000;

/// Full-scale thumbstick magnitude (`0x7FFE`, matching `ControllerHandler` and `xr_gamepad.h`).
pub const PAD_STICK_FULL: i16 = 32_766;
pub const PAD_TRIGGER_FULL: u8 = 255;
pub const PAD_TRIGGER_DEADZONE: f32 = 0.13;
pub const PAD_GRIP_ON: f32 = 0.65;
pub const PAD_GRIP_OFF: f32 = 0.35;
pub const PAD_STICK_DEADZONE_DEFAULT: f32 = 0.07;
/// Hold left menu + left grip for 500 ms to switch between Gamepad and Pointer modes.
pub const PAD_TOGGLE_HOLD_NS: i64 = 500_000_000;

// Hand pinch hysteresis thresholds (`xr_pinch.h`).
pub const PINCH_VALUE_ON: f32 = 0.65;
pub const PINCH_VALUE_OFF: f32 = 0.35;
pub const PINCH_EXT_VALUE_ON: f32 = 0.90;
pub const PINCH_EXT_VALUE_OFF: f32 = 0.70;
pub const PINCH_JOINT_ON_M: f32 = 0.020;
pub const PINCH_JOINT_OFF_M: f32 = 0.032;

/// Active headset controller routing mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputMode {
    /// Headset controllers aim a ray cursor and click/scroll the PC desktop.
    #[default]
    Pointer,
    /// Both headset controllers merge into one Xbox-layout gamepad for the PC stream.
    Gamepad,
}

/// Raw snapshot of one controller (left or right) for the current frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ControllerHand {
    pub trigger: f32,
    pub grip: f32,
    pub stick_x: f32,
    pub stick_y: f32,
    pub stick_click: bool,
    /// Lower face button: `X` on left controller, `A` on right controller.
    pub lower: bool,
    /// Upper face button: `Y` on left controller, `B` on right controller.
    pub upper: bool,
    /// Left controller menu button (right menu is reserved by Quest/SteamOS system UI).
    pub menu: bool,
    /// Aim ray origin in the screen's reference space.
    pub aim_origin: Vec3,
    /// Aim ray forward direction in the screen's reference space.
    pub aim_direction: Vec3,
    pub aim_valid: bool,
}

/// Standard gamepad packet ready for `NvConnection.sendControllerInput`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GamepadState {
    pub buttons: u32,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub left_x: i16,
    pub left_y: i16,
    pub right_x: i16,
    pub right_y: i16,
}

/// Pointer packet ready for `NvConnection.sendMousePosition` / button / scroll calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerState {
    pub on_screen: bool,
    pub pixel_x: i16,
    pub pixel_y: i16,
    pub left_down: bool,
    pub right_down: bool,
    pub middle_down: bool,
    /// High-resolution vertical scroll delta (`120` = one wheel notch).
    pub scroll_v: i16,
}

/// Where a hand's pinch state is read from, best first (`xr_pinch.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinchSource {
    None,
    Value,
    AimFlag,
    JointDistance,
}

pub const fn pinch_source(
    value_bound: bool,
    aim_offered: bool,
    joints_offered: bool,
) -> PinchSource {
    if value_bound {
        PinchSource::Value
    } else if aim_offered {
        PinchSource::AimFlag
    } else if joints_offered {
        PinchSource::JointDistance
    } else {
        PinchSource::None
    }
}

pub fn press_hysteresis(value: f32, was_down: bool, on: f32, off: f32) -> bool {
    value.is_finite() && value > if was_down { off } else { on }
}

/// Evaluates one frame of hand pinch with hysteresis (`xr_pinch.c:21-36`).
pub fn pinch_step(
    source: PinchSource,
    ext_hand_profile: bool,
    was_down: bool,
    value: f32,
    aim_pinching: bool,
    tips_valid: bool,
    tip_gap_meters: f32,
) -> bool {
    match source {
        PinchSource::Value => {
            let (on, off) = if ext_hand_profile {
                (PINCH_EXT_VALUE_ON, PINCH_EXT_VALUE_OFF)
            } else {
                (PINCH_VALUE_ON, PINCH_VALUE_OFF)
            };
            press_hysteresis(value, was_down, on, off)
        }
        PinchSource::AimFlag => aim_pinching,
        PinchSource::JointDistance => {
            tips_valid
                && tip_gap_meters.is_finite()
                && tip_gap_meters
                    < if was_down {
                        PINCH_JOINT_OFF_M
                    } else {
                        PINCH_JOINT_ON_M
                    }
        }
        PinchSource::None => false,
    }
}

pub fn grip_down(value: f32, was_down: bool) -> bool {
    press_hysteresis(value, was_down, PAD_GRIP_ON, PAD_GRIP_OFF)
}

pub fn pad_stick(x: f32, y: f32, deadzone: f32) -> (i16, i16) {
    let x = if x.is_finite() {
        x.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let y = if y.is_finite() {
        y.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    if (x * x + y * y).sqrt() <= deadzone {
        return (0, 0);
    }
    (
        (x * PAD_STICK_FULL as f32) as i16,
        (y * PAD_STICK_FULL as f32) as i16,
    )
}

pub fn pad_trigger(value: f32) -> u8 {
    if !value.is_finite() || value <= PAD_TRIGGER_DEADZONE {
        return 0;
    }
    (value.min(1.0) * PAD_TRIGGER_FULL as f32) as u8
}

fn held_mask(s: &GamepadState) -> u32 {
    let mut held = s.buttons;
    if s.left_trigger != 0 {
        held |= PAD_HELD_LT;
    }
    if s.right_trigger != 0 {
        held |= PAD_HELD_RT;
    }
    if s.left_x != 0 || s.left_y != 0 {
        held |= PAD_HELD_LS;
    }
    if s.right_x != 0 || s.right_y != 0 {
        held |= PAD_HELD_RS;
    }
    held
}

/// Hand-tracking pointer ray and pinch state (when runtime offers `XR_EXT_hand_tracking` or
/// `XR_FB_hand_tracking_aim`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HandPointer {
    pub offered: bool,
    pub aim_origin: Vec3,
    pub aim_direction: Vec3,
    pub aim_valid: bool,
    pub pinch_down: bool,
}

/// Which physical input device currently owns the action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSource {
    None,
    ControllerRay,
    HandPinch,
    ControllerGamepad,
    ExternalGamepad,
}

/// Destination selected automatically by [`HeadsetInputRouter::step_auto`] (zero player setup).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputTarget {
    /// System menu on top / sleeping / unfocused: all input suppressed cleanly.
    Suppressed,
    /// Ray aimed at the six-action slim bar beneath the screen.
    SlimBar(BarAction),
    /// Pointer ray routed to real Nightjar UI (`VirtualDisplay` + `Presentation`).
    UiPointer,
    /// Paired Bluetooth/USB external controller wins during a live stream; XR gamepad muted.
    ExternalGamepadWins,
    /// Headset controllers merged as Xbox gamepad for the live stream.
    StreamGamepad,
    /// Headset controller/hand pointer routed as PC mouse on the live stream (manual toggle).
    StreamPointer,
}

/// Automatic per-frame arbitration outcome with zero manual player setup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoInputResult {
    pub target: InputTarget,
    pub source: InputSource,
    /// Rising-edge click on a slim bar button when `target == InputTarget::SlimBar(action)`.
    pub bar_clicked: Option<BarAction>,
    pub mode_toggled: bool,
    pub gamepad: GamepadState,
    pub pointer: PointerState,
}

/// Inputs describing the current headset context for automatic input arbitration.
#[derive(Clone, Copy, Debug)]
pub struct AutoInputContext {
    pub focused: bool,
    pub phase: PresentationPhase,
    pub external_gamepad_connected: bool,
    pub screen: ScreenConfig,
    pub cylinder_supported: bool,
}

/// Stateful controller-to-gamepad/pointer router with mode toggle and held-input suppression.
#[derive(Clone, Debug)]
pub struct HeadsetInputRouter {
    mode: InputMode,
    manual_stream_pointer: bool,
    bar_click_was_down: bool,
    stick_deadzone: f32,
    grip_down_state: [bool; 2],
    trigger_click_down: bool,
    hand_pinch_down: bool,
    held_back: u32,
    toggle_holding: bool,
    toggle_since_ns: i64,
    toggle_fired: bool,
    menu_taken: bool,
}

impl Default for HeadsetInputRouter {
    fn default() -> Self {
        Self {
            mode: InputMode::Pointer,
            manual_stream_pointer: false,
            bar_click_was_down: false,
            stick_deadzone: PAD_STICK_DEADZONE_DEFAULT,
            grip_down_state: [false, false],
            trigger_click_down: false,
            hand_pinch_down: false,
            held_back: 0,
            toggle_holding: false,
            toggle_since_ns: 0,
            toggle_fired: false,
            menu_taken: false,
        }
    }
}

/// Result of stepping one frame of headset controller/hand input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputFrameResult {
    pub mode: InputMode,
    pub mode_toggled: bool,
    pub gamepad: GamepadState,
    pub pointer: PointerState,
}

impl HeadsetInputRouter {
    pub fn mode(&self) -> InputMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: InputMode) {
        if self.mode != mode {
            self.mode = mode;
            self.trigger_click_down = false;
        }
    }

    /// Processes left and right controllers (and optional hand pinch) for one frame.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        left: ControllerHand,
        right: ControllerHand,
        hand_pinch: bool,
        screen: ScreenConfig,
        cylinder_supported: bool,
        now_ns: i64,
    ) -> InputFrameResult {
        self.grip_down_state[0] = grip_down(left.grip, self.grip_down_state[0]);
        self.grip_down_state[1] = grip_down(right.grip, self.grip_down_state[1]);

        let (toggled, start_ok) = self.step_mode_toggle(left.menu, self.grip_down_state[0], now_ns);
        if toggled {
            self.mode = match self.mode {
                InputMode::Pointer => InputMode::Gamepad,
                InputMode::Gamepad => InputMode::Pointer,
            };
        }

        let mut raw_pad = self.map_gamepad(&left, &right, start_ok);
        if toggled && self.mode == InputMode::Gamepad {
            // Suppress any buttons/axes held during the toggle chord until released.
            self.held_back = held_mask(&raw_pad);
        }
        if self.mode == InputMode::Gamepad {
            self.apply_hold_back(&mut raw_pad);
            return InputFrameResult {
                mode: self.mode,
                mode_toggled: toggled,
                gamepad: raw_pad,
                pointer: PointerState::default(),
            };
        }

        // Pointer mode: prefer right controller ray, fall back to left controller ray.
        let active = if right.aim_valid { right } else { left };
        let pointer = self.map_pointer(active, hand_pinch, screen, cylinder_supported);
        InputFrameResult {
            mode: self.mode,
            mode_toggled: toggled,
            gamepad: GamepadState::default(),
            pointer,
        }
    }

    fn step_mode_toggle(&mut self, menu: bool, left_grip: bool, now_ns: i64) -> (bool, bool) {
        let mut fired = false;
        if menu && left_grip {
            self.menu_taken = true;
            if !self.toggle_holding {
                self.toggle_holding = true;
                self.toggle_since_ns = now_ns;
            }
            if !self.toggle_fired
                && now_ns.saturating_sub(self.toggle_since_ns) >= PAD_TOGGLE_HOLD_NS
            {
                self.toggle_fired = true;
                fired = true;
            }
        } else {
            self.toggle_holding = false;
            self.toggle_fired = false;
        }
        if !menu {
            self.menu_taken = false;
        }
        (fired, !self.menu_taken)
    }

    fn map_gamepad(
        &self,
        left: &ControllerHand,
        right: &ControllerHand,
        start_ok: bool,
    ) -> GamepadState {
        let mut buttons = 0u32;
        if right.lower {
            buttons |= PAD_A;
        }
        if right.upper {
            buttons |= PAD_B;
        }
        if left.lower {
            buttons |= PAD_X;
        }
        if left.upper {
            buttons |= PAD_Y;
        }
        if self.grip_down_state[0] {
            buttons |= PAD_LB;
        }
        if self.grip_down_state[1] {
            buttons |= PAD_RB;
        }
        if left.stick_click {
            buttons |= PAD_LS_CLICK;
        }
        if right.stick_click {
            buttons |= PAD_RS_CLICK;
        }
        if left.menu && start_ok {
            buttons |= PAD_PLAY;
        }
        let (left_x, left_y) = pad_stick(left.stick_x, left.stick_y, self.stick_deadzone);
        let (right_x, right_y) = pad_stick(right.stick_x, right.stick_y, self.stick_deadzone);
        GamepadState {
            buttons,
            left_trigger: pad_trigger(left.trigger),
            right_trigger: pad_trigger(right.trigger),
            left_x,
            left_y,
            right_x,
            right_y,
        }
    }

    fn apply_hold_back(&mut self, pad: &mut GamepadState) {
        self.held_back &= held_mask(pad);
        pad.buttons &= !self.held_back;
        if self.held_back & PAD_HELD_LT != 0 {
            pad.left_trigger = 0;
        }
        if self.held_back & PAD_HELD_RT != 0 {
            pad.right_trigger = 0;
        }
        if self.held_back & PAD_HELD_LS != 0 {
            pad.left_x = 0;
            pad.left_y = 0;
        }
        if self.held_back & PAD_HELD_RS != 0 {
            pad.right_x = 0;
            pad.right_y = 0;
        }
    }

    fn map_pointer(
        &mut self,
        hand: ControllerHand,
        hand_pinch: bool,
        screen: ScreenConfig,
        cylinder_supported: bool,
    ) -> PointerState {
        let s = screen.sanitized();
        self.trigger_click_down = press_hysteresis(
            hand.trigger,
            self.trigger_click_down,
            PAD_GRIP_ON,
            PAD_GRIP_OFF,
        );
        self.hand_pinch_down = hand_pinch;
        let scroll_v = if hand.stick_y.is_finite() && hand.stick_y.abs() > 0.2 {
            (hand.stick_y.clamp(-1.0, 1.0) * 120.0) as i16
        } else {
            0
        };
        let Some(hit) = hand
            .aim_valid
            .then(|| s.intersect_ray(hand.aim_origin, hand.aim_direction, cylinder_supported))
            .flatten()
        else {
            return PointerState {
                on_screen: false,
                pixel_x: 0,
                pixel_y: 0,
                left_down: false,
                right_down: false,
                middle_down: false,
                scroll_v: 0,
            };
        };
        let max_x = s.video_width.saturating_sub(1).min(i16::MAX as u32) as f32;
        let max_y = s.video_height.saturating_sub(1).min(i16::MAX as u32) as f32;
        PointerState {
            on_screen: true,
            pixel_x: (hit.u * max_x).round() as i16,
            pixel_y: (hit.v * max_y).round() as i16,
            left_down: self.trigger_click_down || self.hand_pinch_down,
            right_down: hand.lower,
            middle_down: hand.upper,
            scroll_v,
        }
    }

    /// Automatic, zero-setup input arbitration for Nightjar in a headset:
    /// 1. Unfocused (`Visible` system menu / `Stopping` / `Idle`) -> suppresses all input cleanly.
    /// 2. Ray hitting the slim 6-action bar -> routes to [`InputTarget::SlimBar`].
    /// 3. Real Nightjar UI pages or Control Center overlay -> pointer (controllers first, hands
    ///    seamlessly if the runtime offers hand tracking and controllers are idle).
    /// 4. Live stream -> paired Bluetooth/USB external gamepad wins automatically; otherwise
    ///    headset controllers act as an Xbox gamepad (with optional `L-Menu + L-Grip` pointer
    ///    override for desktop mouse).
    pub fn step_auto(
        &mut self,
        left: ControllerHand,
        right: ControllerHand,
        hand: HandPointer,
        ctx: AutoInputContext,
        now_ns: i64,
    ) -> AutoInputResult {
        if !ctx.focused {
            self.trigger_click_down = false;
            self.hand_pinch_down = false;
            self.bar_click_was_down = false;
            return AutoInputResult {
                target: InputTarget::Suppressed,
                source: InputSource::None,
                bar_clicked: None,
                mode_toggled: false,
                gamepad: GamepadState::default(),
                pointer: PointerState::default(),
            };
        }

        // Choose active pointer ray: right controller -> left controller -> tracked hand.
        let (ray_origin, ray_dir, ray_valid, ray_source, ray_click_down, active_ctrl) =
            if right.aim_valid {
                self.trigger_click_down = press_hysteresis(
                    right.trigger,
                    self.trigger_click_down,
                    PAD_GRIP_ON,
                    PAD_GRIP_OFF,
                );
                (
                    right.aim_origin,
                    right.aim_direction,
                    true,
                    InputSource::ControllerRay,
                    self.trigger_click_down,
                    Some(right),
                )
            } else if left.aim_valid {
                self.trigger_click_down = press_hysteresis(
                    left.trigger,
                    self.trigger_click_down,
                    PAD_GRIP_ON,
                    PAD_GRIP_OFF,
                );
                (
                    left.aim_origin,
                    left.aim_direction,
                    true,
                    InputSource::ControllerRay,
                    self.trigger_click_down,
                    Some(left),
                )
            } else if hand.offered && hand.aim_valid {
                self.hand_pinch_down = hand.pinch_down;
                (
                    hand.aim_origin,
                    hand.aim_direction,
                    true,
                    InputSource::HandPinch,
                    hand.pinch_down,
                    None,
                )
            } else {
                self.trigger_click_down = false;
                self.hand_pinch_down = false;
                (
                    Vec3::new(0.0, 0.0, 0.0),
                    Vec3::new(0.0, 0.0, -1.0),
                    false,
                    InputSource::None,
                    false,
                    None,
                )
            };

        // Slim bar below the virtual screen is always reachable with a pointer ray or hand pinch.
        if ray_valid && let Some(action) = hit_test_bar(ctx.screen, ray_origin, ray_dir) {
            let clicked = (ray_click_down && !self.bar_click_was_down).then_some(action);
            self.bar_click_was_down = ray_click_down;
            return AutoInputResult {
                target: InputTarget::SlimBar(action),
                source: ray_source,
                bar_clicked: clicked,
                mode_toggled: false,
                gamepad: GamepadState::default(),
                pointer: PointerState::default(),
            };
        }
        self.bar_click_was_down = false;

        let is_ui_interactive = matches!(
            ctx.phase,
            PresentationPhase::UiPage
                | PresentationPhase::SwitchingToStream
                | PresentationPhase::StreamWithUiOverlay
                | PresentationPhase::SwitchingToUi
        );
        if is_ui_interactive {
            self.mode = InputMode::Pointer;
            let pointer = self.project_pointer_ray(
                ray_origin,
                ray_dir,
                ray_valid,
                ray_click_down,
                active_ctrl,
                ctx.screen,
                ctx.cylinder_supported,
            );
            return AutoInputResult {
                target: InputTarget::UiPointer,
                source: ray_source,
                bar_clicked: None,
                mode_toggled: false,
                gamepad: GamepadState::default(),
                pointer,
            };
        }

        // Live stream: a paired Bluetooth/USB external controller wins automatically!
        if ctx.external_gamepad_connected {
            return AutoInputResult {
                target: InputTarget::ExternalGamepadWins,
                source: InputSource::ExternalGamepad,
                bar_clicked: None,
                mode_toggled: false,
                gamepad: GamepadState::default(),
                pointer: PointerState::default(),
            };
        }

        // Live stream with headset controllers: default to Xbox gamepad, allow L-Menu+L-Grip toggle.
        self.grip_down_state[0] = grip_down(left.grip, self.grip_down_state[0]);
        self.grip_down_state[1] = grip_down(right.grip, self.grip_down_state[1]);
        let (toggled, start_ok) = self.step_mode_toggle(left.menu, self.grip_down_state[0], now_ns);
        if toggled {
            self.manual_stream_pointer = !self.manual_stream_pointer;
        }
        if self.manual_stream_pointer {
            self.mode = InputMode::Pointer;
            let pointer = self.project_pointer_ray(
                ray_origin,
                ray_dir,
                ray_valid,
                ray_click_down,
                active_ctrl,
                ctx.screen,
                ctx.cylinder_supported,
            );
            return AutoInputResult {
                target: InputTarget::StreamPointer,
                source: ray_source,
                bar_clicked: None,
                mode_toggled: toggled,
                gamepad: GamepadState::default(),
                pointer,
            };
        }

        self.mode = InputMode::Gamepad;
        let mut raw_pad = self.map_gamepad(&left, &right, start_ok);
        if toggled {
            self.held_back = held_mask(&raw_pad);
        }
        self.apply_hold_back(&mut raw_pad);
        AutoInputResult {
            target: InputTarget::StreamGamepad,
            source: InputSource::ControllerGamepad,
            bar_clicked: None,
            mode_toggled: toggled,
            gamepad: raw_pad,
            pointer: PointerState::default(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn project_pointer_ray(
        &self,
        origin: Vec3,
        direction: Vec3,
        valid: bool,
        click_down: bool,
        ctrl: Option<ControllerHand>,
        screen: ScreenConfig,
        cylinder_supported: bool,
    ) -> PointerState {
        let s = screen.sanitized();
        let scroll_v = ctrl
            .filter(|c| c.stick_y.is_finite() && c.stick_y.abs() > 0.2)
            .map_or(0, |c| (c.stick_y.clamp(-1.0, 1.0) * 120.0) as i16);
        let Some(hit) = valid
            .then(|| s.intersect_ray(origin, direction, cylinder_supported))
            .flatten()
        else {
            return PointerState::default();
        };
        let max_x = s.video_width.saturating_sub(1).min(i16::MAX as u32) as f32;
        let max_y = s.video_height.saturating_sub(1).min(i16::MAX as u32) as f32;
        PointerState {
            on_screen: true,
            pixel_x: (hit.u * max_x).round() as i16,
            pixel_y: (hit.v * max_y).round() as i16,
            left_down: click_down,
            right_down: ctrl.is_some_and(|c| c.lower),
            middle_down: ctrl.is_some_and(|c| c.upper),
            scroll_v,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_mode_maps_center_ray_and_pinch_to_click() {
        let mut router = HeadsetInputRouter::default();
        let screen = ScreenConfig {
            width_meters: 2.0,
            distance_meters: 2.0,
            curve: 0.5,
            video_width: 1920,
            video_height: 1080,
            ..ScreenConfig::default()
        };
        let right = ControllerHand {
            aim_origin: Vec3::new(0.0, 0.0, 0.0),
            aim_direction: Vec3::new(0.0, 0.0, -1.0),
            aim_valid: true,
            trigger: 0.8,
            ..ControllerHand::default()
        };
        let res = router.step(ControllerHand::default(), right, false, screen, true, 0);
        assert_eq!(res.mode, InputMode::Pointer);
        assert!(res.pointer.on_screen);
        assert!((res.pointer.pixel_x - 960).abs() <= 1);
        assert!((res.pointer.pixel_y - 540).abs() <= 1);
        assert!(res.pointer.left_down);
    }

    #[test]
    fn left_menu_plus_grip_hold_toggles_to_gamepad_and_suppresses_held_grip() {
        let mut router = HeadsetInputRouter::default();
        let screen = ScreenConfig::default();
        let chord_left = ControllerHand {
            menu: true,
            grip: 0.9,
            ..ControllerHand::default()
        };
        // Start holding at t=0.
        let r0 = router.step(
            chord_left,
            ControllerHand::default(),
            false,
            screen,
            true,
            0,
        );
        assert_eq!(r0.mode, InputMode::Pointer);
        assert!(!r0.mode_toggled);

        // Held past 500ms -> switches to Gamepad, but LB + START are held back while still pressed!
        let r1 = router.step(
            chord_left,
            ControllerHand::default(),
            false,
            screen,
            true,
            PAD_TOGGLE_HOLD_NS,
        );
        assert_eq!(r1.mode, InputMode::Gamepad);
        assert!(r1.mode_toggled);
        assert_eq!(r1.gamepad.buttons & PAD_LB, 0);
        assert_eq!(r1.gamepad.buttons & PAD_PLAY, 0);

        // Release chord, then press A + right trigger + left stick.
        let _ = router.step(
            ControllerHand::default(),
            ControllerHand::default(),
            false,
            screen,
            true,
            PAD_TOGGLE_HOLD_NS + 10_000_000,
        );
        let play_left = ControllerHand {
            lower: true, // X
            stick_x: 0.5,
            stick_y: -1.0,
            grip: 0.8, // LB
            ..ControllerHand::default()
        };
        let play_right = ControllerHand {
            lower: true, // A
            trigger: 1.0,
            ..ControllerHand::default()
        };
        let r2 = router.step(
            play_left,
            play_right,
            false,
            screen,
            true,
            PAD_TOGGLE_HOLD_NS + 20_000_000,
        );
        assert_eq!(r2.gamepad.buttons, PAD_A | PAD_X | PAD_LB);
        assert_eq!(r2.gamepad.right_trigger, 255);
        assert_eq!(r2.gamepad.left_x, PAD_STICK_FULL / 2);
        assert_eq!(r2.gamepad.left_y, -PAD_STICK_FULL);
    }

    #[test]
    fn pinch_hysteresis_covers_ext_aim_and_joint_sources() {
        assert_eq!(pinch_source(true, true, true), PinchSource::Value);
        assert_eq!(pinch_source(false, true, true), PinchSource::AimFlag);
        assert_eq!(pinch_source(false, false, true), PinchSource::JointDistance);

        assert!(pinch_step(
            PinchSource::Value,
            false,
            false,
            0.7,
            false,
            false,
            0.1
        ));
        assert!(pinch_step(
            PinchSource::Value,
            false,
            true,
            0.4,
            false,
            false,
            0.1
        ));
        assert!(!pinch_step(
            PinchSource::Value,
            false,
            true,
            0.3,
            false,
            false,
            0.1
        ));
        // EXT profile uses higher release threshold (0.70).
        assert!(!pinch_step(
            PinchSource::Value,
            true,
            true,
            0.65,
            false,
            false,
            0.1
        ));
        assert!(pinch_step(
            PinchSource::JointDistance,
            false,
            false,
            0.0,
            false,
            true,
            0.015
        ));
        assert!(!pinch_step(
            PinchSource::JointDistance,
            false,
            true,
            0.0,
            false,
            true,
            0.040
        ));
    }

    #[test]
    fn auto_arbitration_routes_pages_hands_gamepad_bluetooth_priority_and_system_menu() {
        let mut router = HeadsetInputRouter::default();
        let screen = ScreenConfig {
            width_meters: 2.0,
            distance_meters: 2.0,
            curve: 0.0,
            video_width: 1920,
            video_height: 1080,
            ..ScreenConfig::default()
        };
        let hand = HandPointer {
            offered: true,
            aim_origin: Vec3::new(0.0, 0.0, 0.0),
            aim_direction: Vec3::new(0.0, 0.0, -1.0),
            aim_valid: true,
            pinch_down: true,
        };
        let right_pad = ControllerHand {
            lower: true, // A
            trigger: 0.9,
            ..ControllerHand::default()
        };

        // 1. UI page with controllers put down -> hands seamlessly act as pointer!
        let ui_ctx = AutoInputContext {
            focused: true,
            phase: PresentationPhase::UiPage,
            external_gamepad_connected: false,
            screen,
            cylinder_supported: true,
        };
        let r_hand = router.step_auto(
            ControllerHand::default(),
            ControllerHand::default(),
            hand,
            ui_ctx,
            1_000,
        );
        assert_eq!(r_hand.target, InputTarget::UiPointer);
        assert_eq!(r_hand.source, InputSource::HandPinch);
        assert!(r_hand.pointer.on_screen);
        assert!(r_hand.pointer.left_down);

        // 2. Live stream without external controller -> headset controllers act as Xbox gamepad!
        let stream_ctx = AutoInputContext {
            focused: true,
            phase: PresentationPhase::LiveStream,
            external_gamepad_connected: false,
            screen,
            cylinder_supported: true,
        };
        let r_xr_pad = router.step_auto(
            ControllerHand::default(),
            right_pad,
            HandPointer::default(),
            stream_ctx,
            2_000,
        );
        assert_eq!(r_xr_pad.target, InputTarget::StreamGamepad);
        assert_eq!(r_xr_pad.source, InputSource::ControllerGamepad);
        assert_eq!(r_xr_pad.gamepad.buttons & PAD_A, PAD_A);
        assert!(r_xr_pad.gamepad.right_trigger > 200);

        // 3. Paired Bluetooth controller connected -> wins automatically (XR gamepad muted)!
        let bt_ctx = AutoInputContext {
            external_gamepad_connected: true,
            ..stream_ctx
        };
        let r_bt = router.step_auto(
            ControllerHand::default(),
            right_pad,
            HandPointer::default(),
            bt_ctx,
            3_000,
        );
        assert_eq!(r_bt.target, InputTarget::ExternalGamepadWins);
        assert_eq!(r_bt.source, InputSource::ExternalGamepad);
        assert_eq!(r_bt.gamepad, GamepadState::default());

        // 4. Even while BT controller owns the game, aiming down at the slim bar still works!
        let bar_hand = HandPointer {
            offered: true,
            aim_origin: Vec3::new(0.0, 0.0, 0.0),
            aim_direction: Vec3::new(0.45, -0.7225, -2.0),
            aim_valid: true,
            pinch_down: true,
        };
        let r_bar = router.step_auto(
            ControllerHand::default(),
            ControllerHand::default(),
            bar_hand,
            bt_ctx,
            4_000,
        );
        assert_eq!(r_bar.target, InputTarget::SlimBar(BarAction::Exit));
        assert_eq!(r_bar.bar_clicked, Some(BarAction::Exit));

        // 5. System menu on top (focused=false) -> suppresses all input cleanly!
        let menu_ctx = AutoInputContext {
            focused: false,
            ..stream_ctx
        };
        let r_menu = router.step_auto(ControllerHand::default(), right_pad, hand, menu_ctx, 5_000);
        assert_eq!(r_menu.target, InputTarget::Suppressed);
        assert_eq!(r_menu.gamepad, GamepadState::default());
        assert!(!r_menu.pointer.left_down);
    }
}
