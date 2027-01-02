//! Headset controllers as Xbox gamepad (including D-pad and Back/Select) and laser pointer
//! (both left and right controller rays), with automatic external-gamepad priority and clean
//! focus-loss reset (C6, H2, M3).
//!
//! Core gamepad deadzone, trigger/grip hysteresis, and mode-toggle hold-back ported from
//! Moonlight XR (`Gilleece/moonlight-android-xr` commit `c5f4d08`,
//! `app/src/main/jni/xr-renderer/xr_gamepad.c`, `xr_gamepad.h`), GPL-3.0-only,
//! Copyright (c) Sean Gilleece and Moonlight Android contributors.
//! Changed by Rubylight, 2027-01-02: adapted to Rust with Nightjar's `ControllerPacket` flags
//! (including D-pad and Back), dual-hand ray selection, slim bar hit-testing, automatic external
//! controller priority, and focus-loss reset. Hand tracking is intentionally omitted until a real
//! runtime hand-tracking implementation is wired and tested.

use crate::bar::{BarAction, hit_test_bar};
use crate::screen::{ScreenConfig, Vec3};
use crate::session::PresentationPhase;

/// OpenXR interaction profile paths bound by [`crate::actions::HeadsetActions`].
pub const PROFILE_OCULUS_TOUCH: &str = "/interaction_profiles/oculus/touch_controller";
pub const PROFILE_VALVE_STEAM_FRAME: &str = "/interaction_profiles/valve/frame_controller";
pub const PROFILE_KHR_SIMPLE: &str = "/interaction_profiles/khr/simple_controller";

// Nightjar / Moonlight `ControllerPacket` button bitmasks (`ControllerPacket.java`).
pub const PAD_UP: u32 = 0x0001;
pub const PAD_DOWN: u32 = 0x0002;
pub const PAD_LEFT: u32 = 0x0004;
pub const PAD_RIGHT: u32 = 0x0008;
pub const PAD_PLAY: u32 = 0x0010;
pub const PAD_BACK: u32 = 0x0020;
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
/// Hold left menu + left grip for 500 ms to toggle between Gamepad and Pointer modes.
pub const PAD_TOGGLE_HOLD_NS: i64 = 500_000_000;
const DPAD_STICK_THRESHOLD: f32 = 0.55;

/// Active headset controller routing mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputMode {
    /// Headset controllers aim a ray cursor and click/scroll.
    #[default]
    Pointer,
    /// Both headset controllers merge into one Xbox-layout gamepad for the PC stream.
    Gamepad,
}

/// Raw snapshot of one controller (left or right) sampled from OpenXR actions for this frame.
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

/// Pointer packet ready for `OpenXrVirtualDisplayHost` or `NvConnection` mouse calls.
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

/// Which physical input device currently owns the action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSource {
    None,
    ControllerRay,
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
    /// Headset controller pointer routed as PC mouse on the live stream (manual toggle).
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

/// Context describing the active headset state for automatic input arbitration.
#[derive(Clone, Copy, Debug)]
pub struct AutoInputContext {
    pub focused: bool,
    pub phase: PresentationPhase,
    pub external_gamepad_connected: bool,
    pub screen: ScreenConfig,
    pub cylinder_supported: bool,
}

pub fn press_hysteresis(value: f32, was_down: bool, on: f32, off: f32) -> bool {
    value.is_finite() && value > if was_down { off } else { on }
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

/// Authoritative Rust controller-to-gamepad/pointer router with dual-hand rays, D-pad & Back
/// mapping, mode-toggle hold-back, and complete focus-loss reset (H2, M3).
#[derive(Clone, Debug)]
pub struct HeadsetInputRouter {
    mode: InputMode,
    manual_stream_pointer: bool,
    prefer_left_ray: bool,
    bar_click_was_down: bool,
    stick_deadzone: f32,
    grip_down_state: [bool; 2],
    trigger_click_down: bool,
    held_back: u32,
    toggle_holding: bool,
    toggle_since_ns: i64,
    toggle_fired: bool,
    menu_taken: bool,
}

impl Default for HeadsetInputRouter {
    fn default() -> Self {
        Self {
            mode: InputMode::Gamepad,
            manual_stream_pointer: false,
            prefer_left_ray: false,
            bar_click_was_down: false,
            stick_deadzone: PAD_STICK_DEADZONE_DEFAULT,
            grip_down_state: [false, false],
            trigger_click_down: false,
            held_back: 0,
            toggle_holding: false,
            toggle_since_ns: 0,
            toggle_fired: false,
            menu_taken: false,
        }
    }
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

    /// Resets all stateful button/toggle latches (called on focus loss so nothing sticks — H2).
    pub fn reset_held_state(&mut self) {
        self.grip_down_state = [false, false];
        self.trigger_click_down = false;
        self.bar_click_was_down = false;
        self.held_back = 0;
        self.toggle_holding = false;
        self.toggle_since_ns = 0;
        self.toggle_fired = false;
        self.menu_taken = false;
    }

    /// Automatic, zero-setup input arbitration for Nightjar in a headset:
    /// 1. Unfocused (`Visible` system menu / `Stopping` / `Idle`) -> resets all latches and
    ///    suppresses all input cleanly (H2).
    /// 2. Either controller's ray hitting the slim 6-action bar -> routes to `SlimBar`.
    /// 3. Real Nightjar UI pages or Control Center overlay -> pointer ray (left or right hand).
    /// 4. Live stream -> paired Bluetooth/USB external gamepad wins automatically; otherwise
    ///    headset controllers act as Xbox gamepad (including D-pad via `L-Menu + L-Stick` and
    ///    Back via `L-Menu + L-X`, plus `L-Menu + L-Grip` 500 ms desktop-pointer toggle).
    pub fn step_auto(
        &mut self,
        left: ControllerHand,
        right: ControllerHand,
        ctx: AutoInputContext,
        now_ns: i64,
    ) -> AutoInputResult {
        if !ctx.focused {
            self.reset_held_state();
            return AutoInputResult {
                target: InputTarget::Suppressed,
                source: InputSource::None,
                bar_clicked: None,
                mode_toggled: false,
                gamepad: GamepadState::default(),
                pointer: PointerState::default(),
            };
        }

        // Let left- or right-handed players aim naturally: whichever hand pulls trigger takes ray
        // lead, and if only one controller has a valid aim pose, use that hand automatically (M3).
        if left.aim_valid && left.trigger > PAD_GRIP_ON && right.trigger <= PAD_GRIP_OFF {
            self.prefer_left_ray = true;
        } else if right.aim_valid && right.trigger > PAD_GRIP_ON && left.trigger <= PAD_GRIP_OFF {
            self.prefer_left_ray = false;
        }
        let active_ray_hand = match (self.prefer_left_ray, left.aim_valid, right.aim_valid) {
            (true, true, _) => Some(left),
            (false, _, true) => Some(right),
            (_, true, false) => Some(left),
            (_, false, true) => Some(right),
            _ => None,
        };

        let (ray_origin, ray_dir, ray_valid, ray_source, ray_click_down) =
            if let Some(hand) = active_ray_hand {
                self.trigger_click_down = press_hysteresis(
                    hand.trigger,
                    self.trigger_click_down,
                    PAD_GRIP_ON,
                    PAD_GRIP_OFF,
                );
                (
                    hand.aim_origin,
                    hand.aim_direction,
                    true,
                    InputSource::ControllerRay,
                    self.trigger_click_down,
                )
            } else {
                self.trigger_click_down = false;
                (
                    Vec3::new(0.0, 0.0, 0.0),
                    Vec3::new(0.0, 0.0, -1.0),
                    false,
                    InputSource::None,
                    false,
                )
            };

        // Slim bar below the virtual screen is reachable with either controller's ray.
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
                active_ray_hand,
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

        // Live stream: paired Bluetooth/USB external controller wins automatically.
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
                active_ray_hand,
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

    fn step_mode_toggle(&mut self, menu: bool, left_grip: bool, now_ns: i64) -> (bool, bool) {
        let both = menu && left_grip;
        let mut toggled = false;
        if both {
            if !self.toggle_holding {
                self.toggle_holding = true;
                self.toggle_since_ns = now_ns;
                self.toggle_fired = false;
            } else if !self.toggle_fired
                && now_ns.saturating_sub(self.toggle_since_ns) >= PAD_TOGGLE_HOLD_NS
            {
                self.toggle_fired = true;
                self.menu_taken = true;
                toggled = true;
            }
        } else {
            self.toggle_holding = false;
            self.toggle_fired = false;
            if !menu {
                self.menu_taken = false;
            }
        }
        let start_ok = !both && !self.menu_taken;
        (toggled, start_ok)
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

        // Left Menu chorded with Left Stick gives D-pad, chorded with Left X gives Back/Select;
        // otherwise Left Menu alone acts as Start/Play (M3).
        let mut left_stick_used_as_dpad = false;
        let mut left_x_used_as_back = false;
        if left.menu && start_ok {
            let sx = if left.stick_x.is_finite() {
                left.stick_x
            } else {
                0.0
            };
            let sy = if left.stick_y.is_finite() {
                left.stick_y
            } else {
                0.0
            };
            if sy >= DPAD_STICK_THRESHOLD {
                buttons |= PAD_UP;
                left_stick_used_as_dpad = true;
            } else if sy <= -DPAD_STICK_THRESHOLD {
                buttons |= PAD_DOWN;
                left_stick_used_as_dpad = true;
            }
            if sx <= -DPAD_STICK_THRESHOLD {
                buttons |= PAD_LEFT;
                left_stick_used_as_dpad = true;
            } else if sx >= DPAD_STICK_THRESHOLD {
                buttons |= PAD_RIGHT;
                left_stick_used_as_dpad = true;
            }
            if left.lower {
                buttons |= PAD_BACK;
                left_x_used_as_back = true;
            }
            if !left_stick_used_as_dpad && !left_x_used_as_back {
                buttons |= PAD_PLAY;
            }
        }
        if left.lower && !left_x_used_as_back {
            buttons |= PAD_X;
        }

        let (left_x, left_y) = if left_stick_used_as_dpad {
            (0, 0)
        } else {
            pad_stick(left.stick_x, left.stick_y, self.stick_deadzone)
        };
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

    fn apply_hold_back(&mut self, s: &mut GamepadState) {
        self.held_back &= held_mask(s);
        s.buttons &= !self.held_back;
        if (self.held_back & PAD_HELD_LT) != 0 {
            s.left_trigger = 0;
        }
        if (self.held_back & PAD_HELD_RT) != 0 {
            s.right_trigger = 0;
        }
        if (self.held_back & PAD_HELD_LS) != 0 {
            s.left_x = 0;
            s.left_y = 0;
        }
        if (self.held_back & PAD_HELD_RS) != 0 {
            s.right_x = 0;
            s.right_y = 0;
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

    fn ctx_for(phase: PresentationPhase, external_gamepad_connected: bool) -> AutoInputContext {
        AutoInputContext {
            focused: true,
            phase,
            external_gamepad_connected,
            screen: ScreenConfig {
                width_meters: 2.0,
                distance_meters: 2.0,
                curve: 0.0,
                video_width: 1920,
                video_height: 1080,
                ..ScreenConfig::default()
            },
            cylinder_supported: true,
        }
    }

    #[test]
    fn left_and_right_rays_work_on_ui_pages_and_slim_bar() {
        let mut router = HeadsetInputRouter::default();
        let left_ray = ControllerHand {
            aim_origin: Vec3::new(0.0, 0.0, 0.0),
            aim_direction: Vec3::new(0.0, 0.0, -1.0),
            aim_valid: true,
            trigger: 0.85,
            ..ControllerHand::default()
        };
        // Only left ray active -> hits center of UI page cleanly (M3).
        let r_left = router.step_auto(
            left_ray,
            ControllerHand::default(),
            ctx_for(PresentationPhase::UiPage, false),
            1_000,
        );
        assert_eq!(r_left.target, InputTarget::UiPointer);
        assert_eq!(r_left.source, InputSource::ControllerRay);
        assert!(r_left.pointer.on_screen);
        assert!((r_left.pointer.pixel_x - 960).abs() <= 1);
        assert!(r_left.pointer.left_down);

        // Aiming left controller down at the slim bar hits Exit cleanly.
        let bar_ray = ControllerHand {
            aim_origin: Vec3::new(0.0, 0.0, 0.0),
            aim_direction: Vec3::new(0.45, -0.7225, -1.99),
            aim_valid: true,
            trigger: 0.9,
            ..ControllerHand::default()
        };
        let r_bar = router.step_auto(
            bar_ray,
            ControllerHand::default(),
            ctx_for(PresentationPhase::LiveStream, true),
            2_000,
        );
        assert_eq!(r_bar.target, InputTarget::SlimBar(BarAction::Exit));
        assert_eq!(r_bar.bar_clicked, Some(BarAction::Exit));
    }

    #[test]
    fn gamepad_maps_dpad_back_holdback_external_priority_and_resets_on_unfocus() {
        let mut router = HeadsetInputRouter::default();
        let stream_ctx = ctx_for(PresentationPhase::LiveStream, false);

        // L-Menu + L-Stick Up maps to D-pad Up without leaking stick motion.
        let dpad_left = ControllerHand {
            menu: true,
            stick_y: 0.9,
            ..ControllerHand::default()
        };
        let r_dpad = router.step_auto(dpad_left, ControllerHand::default(), stream_ctx, 1_000);
        assert_eq!(r_dpad.target, InputTarget::StreamGamepad);
        assert_eq!(r_dpad.gamepad.buttons, PAD_UP);
        assert_eq!(r_dpad.gamepad.left_y, 0);

        // L-Menu + L-X maps to Back/Select without leaking X.
        let back_left = ControllerHand {
            menu: true,
            lower: true,
            ..ControllerHand::default()
        };
        let r_back = router.step_auto(back_left, ControllerHand::default(), stream_ctx, 2_000);
        assert_eq!(r_back.gamepad.buttons, PAD_BACK);

        // Hold L-Menu + L-Grip for 500 ms -> toggles to StreamPointer, then back to StreamGamepad
        // with held LB suppressed until released.
        let chord = ControllerHand {
            menu: true,
            grip: 0.9,
            ..ControllerHand::default()
        };
        let _ = router.step_auto(chord, ControllerHand::default(), stream_ctx, 10_000);
        let r_ptr = router.step_auto(
            chord,
            ControllerHand::default(),
            stream_ctx,
            10_000 + PAD_TOGGLE_HOLD_NS,
        );
        assert_eq!(r_ptr.target, InputTarget::StreamPointer);
        assert!(r_ptr.mode_toggled);

        // Release chord, then toggle back to Gamepad while holding grip -> LB held back!
        let _ = router.step_auto(
            ControllerHand::default(),
            ControllerHand::default(),
            stream_ctx,
            20_000 + PAD_TOGGLE_HOLD_NS,
        );
        let _ = router.step_auto(
            chord,
            ControllerHand::default(),
            stream_ctx,
            30_000 + PAD_TOGGLE_HOLD_NS,
        );
        let r_pad_back = router.step_auto(
            chord,
            ControllerHand::default(),
            stream_ctx,
            30_000 + 2 * PAD_TOGGLE_HOLD_NS,
        );
        assert_eq!(r_pad_back.target, InputTarget::StreamGamepad);
        assert_eq!(r_pad_back.gamepad.buttons & PAD_LB, 0);

        // Paired external controller wins automatically!
        let r_ext = router.step_auto(
            ControllerHand {
                lower: true,
                ..ControllerHand::default()
            },
            ControllerHand {
                lower: true,
                trigger: 1.0,
                ..ControllerHand::default()
            },
            ctx_for(PresentationPhase::LiveStream, true),
            40_000 + 2 * PAD_TOGGLE_HOLD_NS,
        );
        assert_eq!(r_ext.target, InputTarget::ExternalGamepadWins);
        assert_eq!(r_ext.gamepad, GamepadState::default());

        // Focus loss resets ALL toggle & grip latches cleanly (H2).
        let unfocused = AutoInputContext {
            focused: false,
            ..stream_ctx
        };
        let r_unfocused = router.step_auto(chord, ControllerHand::default(), unfocused, 999_000);
        assert_eq!(r_unfocused.target, InputTarget::Suppressed);
        assert!(!router.grip_down_state[0]);
        assert!(!router.toggle_holding);
        assert_eq!(router.held_back, 0);
    }
}
