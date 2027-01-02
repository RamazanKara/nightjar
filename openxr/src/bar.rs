//! Minimal six-action in-headset screen bar (`Size`, `Distance`, `Curve`, `Room/Dark`,
//! `Recenter`, `Exit`) and automatic route/input-mode selection.
//!
//! Refresh rate and Pointer/Gamepad mode choose themselves automatically and live in Nightjar's
//! normal settings rather than cluttering the in-game bar.

use crate::input::InputMode;
use crate::screen::{ScreenConfig, Vec3};

/// The six controls shown on the slim bar beneath the virtual screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarAction {
    Size,
    Distance,
    Curve,
    RoomDark,
    Recenter,
    Exit,
}

impl BarAction {
    pub const ALL: [Self; 6] = [
        Self::Size,
        Self::Distance,
        Self::Curve,
        Self::RoomDark,
        Self::Recenter,
        Self::Exit,
    ];
}

/// Which presentation route is currently active on the headset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HeadsetRoute {
    /// Ordinary Nightjar UI running in the headset's native 2D system panel (Version 1 browse).
    #[default]
    SystemPanel2d,
    /// Real Nightjar Android view rendered via `VirtualDisplay` + `Presentation` on the OpenXR quad.
    VirtualDisplayOnQuad,
    /// Live PC stream decoded directly onto the OpenXR quad/cylinder surface ("Big screen").
    BigScreenStream,
}

impl HeadsetRoute {
    /// Automatic default input mode: Pointer while navigating Nightjar UI, Gamepad while playing.
    pub const fn automatic_input_mode(self) -> InputMode {
        match self {
            Self::SystemPanel2d | Self::VirtualDisplayOnQuad => InputMode::Pointer,
            Self::BigScreenStream => InputMode::Gamepad,
        }
    }
}

const SIZE_STEPS_M: [f32; 5] = [1.8, 2.2, 2.6, 3.0, 3.6];
const DISTANCE_STEPS_M: [f32; 4] = [1.8, 2.2, 2.5, 3.2];
const CURVE_STEPS: [f32; 4] = [0.0, 0.25, 0.45, 0.70];

fn cycle_next(current: f32, steps: &[f32]) -> f32 {
    for &s in steps {
        if s > current + 0.02 {
            return s;
        }
    }
    steps[0]
}

/// Outcome of triggering a bar action.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BarOutcome {
    UpdatedScreen(ScreenConfig),
    TogglePassthrough(bool),
    RecenterRequested,
    ExitRequested,
}

/// Applies one click on the six-action bar to `screen` and `passthrough_on`.
pub fn apply_bar_action(
    action: BarAction,
    screen: ScreenConfig,
    passthrough_on: bool,
) -> BarOutcome {
    let mut next = screen.sanitized();
    match action {
        BarAction::Size => {
            next.width_meters = cycle_next(next.width_meters, &SIZE_STEPS_M);
            BarOutcome::UpdatedScreen(next)
        }
        BarAction::Distance => {
            next.distance_meters = cycle_next(next.distance_meters, &DISTANCE_STEPS_M);
            BarOutcome::UpdatedScreen(next)
        }
        BarAction::Curve => {
            next.curve = cycle_next(next.curve, &CURVE_STEPS);
            BarOutcome::UpdatedScreen(next)
        }
        BarAction::RoomDark => BarOutcome::TogglePassthrough(!passthrough_on),
        BarAction::Recenter => BarOutcome::RecenterRequested,
        BarAction::Exit => BarOutcome::ExitRequested,
    }
}

/// Virtual quad placement for the slim 6-button bar positioned directly below `screen`.
/// Shared by both layer submission and ray hit-testing so drawn buttons align 1:1 with pointer hits.
pub fn bar_layer_config(screen: ScreenConfig) -> ScreenConfig {
    let s = screen.sanitized();
    let bar_width = (s.width_meters * 0.55).clamp(0.8, 1.8);
    let bar_height = 0.14;
    ScreenConfig {
        width_meters: bar_width,
        distance_meters: (s.distance_meters - 0.01).max(0.55),
        curve: 0.0,
        vertical_offset_meters: s.vertical_offset_meters - s.height_meters() * 0.5 - 0.16,
        yaw_radians: s.yaw_radians,
        pitch_radians: s.pitch_radians,
        video_width: (bar_width * 1000.0) as u32,
        video_height: (bar_height * 1000.0) as u32,
        ..s
    }
}

/// Hit-tests a 3D pointer ray against the slim bar quad placed directly below `screen`.
pub fn hit_test_bar(screen: ScreenConfig, origin: Vec3, direction: Vec3) -> Option<BarAction> {
    let bar_cfg = bar_layer_config(screen);
    let hit = bar_cfg.intersect_ray(origin, direction, false)?;
    let idx =
        ((hit.u * BarAction::ALL.len() as f32).floor() as usize).min(BarAction::ALL.len() - 1);
    Some(BarAction::ALL[idx])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_cycles_size_distance_curve_room_and_signals_recenter_exit() {
        let base = ScreenConfig::default();
        let BarOutcome::UpdatedScreen(s1) = apply_bar_action(BarAction::Size, base, false) else {
            panic!("expected screen update");
        };
        assert!((s1.width_meters - 3.0).abs() < 1e-4);

        let BarOutcome::UpdatedScreen(s2) = apply_bar_action(BarAction::Distance, base, false)
        else {
            panic!("expected distance update");
        };
        assert!((s2.distance_meters - 3.2).abs() < 1e-4);

        let BarOutcome::UpdatedScreen(s3) = apply_bar_action(BarAction::Curve, base, false) else {
            panic!("expected curve update");
        };
        assert!((s3.curve - 0.45).abs() < 1e-4);

        assert_eq!(
            apply_bar_action(BarAction::RoomDark, base, false),
            BarOutcome::TogglePassthrough(true)
        );
        assert_eq!(
            apply_bar_action(BarAction::Recenter, base, true),
            BarOutcome::RecenterRequested
        );
        assert_eq!(
            apply_bar_action(BarAction::Exit, base, true),
            BarOutcome::ExitRequested
        );
    }

    #[test]
    fn route_picks_pointer_for_ui_and_gamepad_for_stream() {
        assert_eq!(
            HeadsetRoute::SystemPanel2d.automatic_input_mode(),
            InputMode::Pointer
        );
        assert_eq!(
            HeadsetRoute::VirtualDisplayOnQuad.automatic_input_mode(),
            InputMode::Pointer
        );
        assert_eq!(
            HeadsetRoute::BigScreenStream.automatic_input_mode(),
            InputMode::Gamepad
        );
    }

    #[test]
    fn ray_below_screen_hits_expected_bar_slot() {
        let screen = ScreenConfig {
            width_meters: 2.0,
            distance_meters: 2.0,
            curve: 0.0,
            video_width: 1920,
            video_height: 1080,
            ..ScreenConfig::default()
        };
        // Center of bar sits at y = -(1.125/2) - 0.16 = -0.7225, z = -2.0.
        let hit = hit_test_bar(
            screen,
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.45, -0.7225, -2.0),
        );
        assert_eq!(hit, Some(BarAction::Exit));
        // Ray at screen center misses the bar.
        assert_eq!(
            hit_test_bar(screen, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0)),
            None
        );
    }
}
