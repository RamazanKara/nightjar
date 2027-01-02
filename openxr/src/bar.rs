//! Minimal six-action in-headset screen bar (`Size`, `Distance`, `Curve`, `Room/Dark`,
//! `Recenter`, `Exit`).
//!
//! Matches `OpenXrBarRenderer` (`768x96` swapchain, 6 equal horizontal cells) so drawn quad
//! dimensions and ray hit-testing align 1:1.

use crate::screen::{ScreenConfig, Vec3};

pub const BAR_SWAPCHAIN_WIDTH: u32 = 768;
pub const BAR_SWAPCHAIN_HEIGHT: u32 = 96;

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

const SIZE_STEPS_M: [f32; 5] = [1.8, 2.2, 2.6, 3.0, 3.6];
const DISTANCE_STEPS_M: [f32; 4] = [1.8, 2.2, 2.5, 3.2];
const CURVE_STEPS: [f32; 4] = [0.0, 0.25, 0.45, 0.70];

fn cycle_next(current: f32, steps: &[f32]) -> f32 {
    steps
        .iter()
        .copied()
        .find(|&s| s > current + 0.02)
        .unwrap_or(steps[0])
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
/// Uses the exact `768x96` (`8:1`) swapchain dimensions so `height_meters == width * (96/768)`
/// identically for both layer submission and ray hit-testing (no height mismatch).
pub fn bar_layer_config(screen: ScreenConfig) -> ScreenConfig {
    let s = screen.sanitized();
    let bar_width = (s.width_meters * 0.55).clamp(0.8, 1.8);
    ScreenConfig {
        width_meters: bar_width,
        distance_meters: (s.distance_meters - 0.01).max(0.55),
        curve: 0.0,
        vertical_offset_meters: s.vertical_offset_meters - s.height_meters() * 0.5 - 0.16,
        yaw_radians: s.yaw_radians,
        pitch_radians: s.pitch_radians,
        video_width: BAR_SWAPCHAIN_WIDTH,
        video_height: BAR_SWAPCHAIN_HEIGHT,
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
    use crate::screen::ScreenLayer;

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
    fn bar_layer_height_matches_768x96_swapchain_aspect_1_to_1() {
        let screen = ScreenConfig {
            width_meters: 3.0,
            distance_meters: 2.5,
            ..ScreenConfig::default()
        };
        let cfg = bar_layer_config(screen);
        let expected_h =
            cfg.width_meters * (BAR_SWAPCHAIN_HEIGHT as f32 / BAR_SWAPCHAIN_WIDTH as f32);
        assert!((cfg.height_meters() - expected_h).abs() < 1e-5);
        let ScreenLayer::Quad(q) = cfg.build_layer_with_alpha(1, 2, false, true) else {
            panic!("expected flat quad for bar");
        };
        assert!((q.size.height - cfg.height_meters()).abs() < 1e-5);
        assert_eq!(
            q.sub_image.image_rect.extent.width,
            BAR_SWAPCHAIN_WIDTH as i32
        );
        assert_eq!(
            q.sub_image.image_rect.extent.height,
            BAR_SWAPCHAIN_HEIGHT as i32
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
        let hit = hit_test_bar(
            screen,
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.45, -0.7225, -2.0),
        );
        assert_eq!(hit, Some(BarAction::Exit));
        assert_eq!(
            hit_test_bar(screen, Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, -1.0)),
            None
        );
    }
}
