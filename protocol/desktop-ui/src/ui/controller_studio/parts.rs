//! The parts of a controller that the settings card lets the player press: which settings belong to
//! each, which controllers have it, and where its button stands around the picture. The settings
//! themselves stay rows of the Controller section; choosing a part only brings its rows up to the
//! picture (`settings::controller_card`).

use super::StudioLayout;
use super::input::{ControlTarget, Geometry};
use crate::strings::{en, tr};
use egui::{Pos2, pos2, vec2};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(in crate::ui) enum Part {
    Triggers,
    #[default]
    Sticks,
    Paddles,
    Touchpad,
    Shortcuts,
    Buttons,
    Motion,
    Vibration,
}

/// What the player chose on the card, for as long as Nightjar runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::ui) struct Chosen {
    pub part: Part,
    /// The stick the dial shows: 0 left, 1 right.
    pub stick: usize,
    /// The stick response curve is open under the dial.
    pub curve: bool,
    /// The place of the wheel whose choice stands beside it.
    pub place: usize,
}

impl Part {
    pub const ALL: [Self; 8] = [
        Self::Triggers,
        Self::Sticks,
        Self::Paddles,
        Self::Touchpad,
        Self::Shortcuts,
        Self::Buttons,
        Self::Motion,
        Self::Vibration,
    ];

    pub fn label(self) -> &'static str {
        tr(match self {
            Self::Triggers => en("Triggers"),
            Self::Sticks => en("Sticks"),
            Self::Paddles => en("Paddles"),
            Self::Touchpad => en("Touchpad"),
            Self::Shortcuts => en("Shortcuts"),
            Self::Buttons => en("Buttons"),
            Self::Motion => en("Motion"),
            Self::Vibration => en("Vibration"),
        })
    }

    /// The name its button keeps the focus under.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Triggers => "controller-part-triggers",
            Self::Sticks => "controller-part-sticks",
            Self::Paddles => "controller-part-paddles",
            Self::Touchpad => "controller-part-touchpad",
            Self::Shortcuts => "controller-part-shortcuts",
            Self::Buttons => "controller-part-buttons",
            Self::Motion => "controller-part-motion",
            Self::Vibration => "controller-part-vibration",
        }
    }

    /// The rows of the Controller section that belong to it, by the id each is known by.
    pub const fn rows(self) -> &'static [&'static str] {
        match self {
            Self::Triggers => &["trigger_deadzone"],
            Self::Sticks => &["deadzone", "stick_outer_deadzone"],
            Self::Paddles => &["controller_buttons"],
            Self::Touchpad => &["gamepad_touchpad_as_mouse"],
            Self::Shortcuts => &[
                "gamepad_menu_combo",
                "guide_hold_ms",
                "back_opens_menu",
                "gamepad_quit_combo",
                "controller_mouse",
                "gamepad_radial_wheel",
                "gamepad_radial_wheel_button",
                "radial_wheel_slots",
                "controller_button_combos",
            ],
            Self::Buttons => &[
                "controller_buttons",
                "emulated_controller",
                "swap_face_buttons",
            ],
            Self::Motion => &[
                "controller_motion",
                "gyro_button",
                "gamepad_motion_fallback",
            ],
            Self::Vibration => &["rumble_feel", "device_haptics_fallback"],
        }
    }

    /// Whether a controller of this shape has the part. `name` is the connected one's: Sony's Edge
    /// has back buttons. `device_motion` says this device can lend its own sensor.
    pub fn on(self, layout: StudioLayout, name: Option<&str>, device_motion: bool) -> bool {
        use StudioLayout::{Nintendo, PlayStation, SteamDeck, Xbox};
        match self {
            Self::Sticks | Self::Shortcuts | Self::Buttons | Self::Vibration => true,
            // A Switch controller's triggers are buttons, without travel to ignore.
            Self::Triggers => layout != Nintendo,
            Self::Paddles => match layout {
                Xbox | SteamDeck => true,
                PlayStation => name.is_some_and(|name| name.to_ascii_lowercase().contains("edge")),
                Nintendo => false,
            },
            Self::Touchpad => matches!(layout, PlayStation | SteamDeck),
            Self::Motion => layout != Xbox || device_motion,
        }
    }

    /// The part a press on the picture means.
    pub(super) fn of(control: ControlTarget) -> Self {
        match control {
            ControlTarget::Stick(_) => Self::Sticks,
            ControlTarget::Trigger(_) => Self::Triggers,
            ControlTarget::Shoulder(_) | ControlTarget::Dpad(_) | ControlTarget::Face(_) => {
                Self::Buttons
            }
            ControlTarget::Menu(_) => Self::Shortcuts,
            ControlTarget::Touchpad(_) => Self::Touchpad,
        }
    }

    /// The row and column of its button around the picture, which the arrow keys follow.
    pub(super) const fn cell(self) -> (usize, usize) {
        match self {
            Self::Triggers => (0, 0),
            Self::Sticks => (1, 0),
            Self::Paddles => (2, 0),
            Self::Touchpad => (0, 1),
            Self::Shortcuts => (2, 1),
            Self::Buttons => (0, 2),
            Self::Motion => (1, 2),
            Self::Vibration => (2, 2),
        }
    }

    /// Where on the picture its line ends.
    pub(super) fn anchor(self, layout: StudioLayout, geom: &Geometry) -> Pos2 {
        let u = geom.unit;
        let p = |x: f32, y: f32| geom.center + vec2(x, y) * u;
        let deck = layout == StudioLayout::SteamDeck;
        match self {
            Self::Triggers => geom.triggers[0].left_center(),
            Self::Sticks => geom.sticks[0] - vec2(12.5 * u, 0.0),
            Self::Paddles if deck => p(-96.0, 32.0),
            Self::Paddles => p(-84.0, 32.0),
            Self::Touchpad if deck => {
                let pad = geom.touchpads[0]
                    .unwrap_or(egui::Rect::from_center_size(geom.center, egui::Vec2::ZERO));
                pos2(pad.right(), pad.top() + 4.0 * u)
            }
            Self::Touchpad => geom.touchpads[0].map_or(geom.center, |pad| pad.center_top()),
            Self::Shortcuts => geom.menu[1] + vec2(0.0, if deck { 4.2 } else { 5.4 } * u),
            Self::Buttons => geom.face[1] + vec2(if deck { 4.7 } else { 6.4 } * u, 0.0),
            Self::Motion if deck => p(98.0, 12.0),
            Self::Motion => p(87.0, 2.0),
            Self::Vibration if deck => p(94.0, 34.0),
            Self::Vibration => p(84.0, 34.0),
        }
    }
}

/// The part an arrow key leads to from `from`, or None where the key leaves the picture. Sideways
/// the nearest row wins, up and down the nearest column, so no part is out of the arrows' reach.
pub(super) fn step(from: Part, there: &[Part], sideways: i32, down: i32) -> Option<Part> {
    let at = |part: Part| {
        let (row, column) = part.cell();
        (row as i32, column as i32)
    };
    let (row, column) = at(from);
    there
        .iter()
        .copied()
        .filter_map(|part| {
            let (r, c) = at(part);
            let along = if sideways != 0 {
                (c - column) * sideways
            } else {
                (r - row) * down
            };
            let across = if sideways != 0 {
                (r - row).abs()
            } else {
                (c - column).abs()
            };
            (along > 0).then_some(((across, along), part))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, part)| part)
}

/// How many buttons each line of the grid under a narrow picture holds: lines as even as can be, so a
/// last one never stands alone in a corner.
pub(super) fn lines(count: usize, most: usize) -> Vec<usize> {
    let most = most.max(1);
    let lines = count.div_ceil(most).max(1);
    (0..lines)
        .map(|line| count / lines + usize::from(line < count % lines))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn there(layout: StudioLayout) -> Vec<Part> {
        Part::ALL
            .into_iter()
            .filter(|part| part.on(layout, None, false))
            .collect()
    }

    #[test]
    fn each_controller_offers_the_parts_it_has() {
        use Part::*;
        assert_eq!(
            there(StudioLayout::Xbox),
            [Triggers, Sticks, Paddles, Shortcuts, Buttons, Vibration]
        );
        assert_eq!(
            there(StudioLayout::PlayStation),
            [
                Triggers, Sticks, Touchpad, Shortcuts, Buttons, Motion, Vibration
            ]
        );
        assert_eq!(
            there(StudioLayout::Nintendo),
            [Sticks, Shortcuts, Buttons, Motion, Vibration]
        );
        assert_eq!(there(StudioLayout::SteamDeck), Part::ALL);
        assert!(Paddles.on(
            StudioLayout::PlayStation,
            Some("DualSense Edge Wireless Controller"),
            false
        ));
        assert!(
            Motion.on(StudioLayout::Xbox, None, true),
            "a phone lends its sensor"
        );
    }

    #[test]
    fn arrows_reach_every_part_and_leave_at_the_edges() {
        for layout in StudioLayout::ALL {
            let there = there(layout);
            let mut seen = vec![Part::Sticks];
            let mut at = 0;
            while at < seen.len() {
                for (sideways, down) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    if let Some(next) = step(seen[at], &there, sideways, down)
                        && !seen.contains(&next)
                    {
                        seen.push(next);
                    }
                }
                at += 1;
            }
            assert_eq!(seen.len(), there.len(), "{layout:?}: {seen:?}");
            assert_eq!(step(Part::Sticks, &there, -1, 0), None, "to the sections");
            assert_eq!(step(Part::Shortcuts, &there, 0, 1), None, "to the rows");
        }
    }

    #[test]
    fn a_narrow_grid_has_even_lines() {
        assert_eq!(lines(7, 4), [4, 3]);
        assert_eq!(lines(6, 4), [3, 3]);
        assert_eq!(lines(8, 4), [4, 4]);
        assert_eq!(lines(7, 3), [3, 2, 2]);
        assert_eq!(lines(5, 2), [2, 2, 1]);
        assert_eq!(lines(1, 4), [1]);
    }
}
