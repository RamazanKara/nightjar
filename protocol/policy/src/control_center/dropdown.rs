//! Where the Control Center stands when the round button over the stream opened it: it drops down from the
//! button, or up from one low on the screen, along the button's side of the window. A button half way up a
//! low window has it beside itself instead.

use serde::{Deserialize, Serialize};

/// Between the button and the menu.
pub const GAP: f32 = 8.0;
/// With this much room under or over the button the menu stands there, whatever is beside it.
const ROOMY: f32 = 400.0;
/// With less than this it stands over the button instead.
const LEAST: f32 = 300.0;

/// A rectangle, in any one unit.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Area {
    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }
}

/// Where a menu that a button opened may stand.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Dropdown {
    /// The menu stays inside it.
    pub area: Area,
    /// The menu's corner nearest the button.
    pub x: f32,
    pub y: f32,
    /// That corner is a right one: the menu reaches to the left of it.
    pub leftward: bool,
    /// That corner is a lower one: the menu reaches up from it.
    pub upward: bool,
}

impl Dropdown {
    /// A menu of this size, moved as little as keeps it inside the area.
    pub fn place(&self, width: f32, height: f32) -> Area {
        let from = |at: f32, back: bool, size: f32, least: f32, most: f32| {
            let start = if back { at - size } else { at };
            start.min(most - size).max(least)
        };
        let area = &self.area;
        let left = from(self.x, self.leftward, width, area.left, area.right);
        let top = from(self.y, self.upward, height, area.top, area.bottom);
        Area {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }
}

/// Where the menu of `button` stands in `room`, the part of the window it may use, in density-independent
/// points; its pages are `wide`. It does not depend on what the menu shows, so its pages take each other's
/// place.
pub fn dropdown(room: Area, button: Area, wide: f32) -> Dropdown {
    let leftward = button.left + button.right > room.left + room.right;
    let upward = button.top + button.bottom > room.top + room.bottom;
    let mut area = room;
    let under = if upward {
        button.top - GAP - room.top
    } else {
        room.bottom - button.bottom - GAP
    };
    let beside = if leftward {
        button.left - GAP - room.left
    } else {
        room.right - button.right - GAP
    };
    let (x, y);
    if under < ROOMY && beside >= wide {
        if leftward {
            area.right = button.left - GAP;
        } else {
            area.left = button.right + GAP;
        }
        x = if leftward { area.right } else { area.left };
        y = if upward { button.bottom } else { button.top };
    } else {
        if under >= LEAST && upward {
            area.bottom = button.top - GAP;
        } else if under >= LEAST {
            area.top = button.bottom + GAP;
        }
        x = if leftward { button.right } else { button.left };
        y = match (under >= LEAST, upward) {
            (true, true) => area.bottom,
            (true, false) => area.top,
            (false, true) => button.bottom,
            (false, false) => button.top,
        };
    }
    Dropdown {
        area,
        x,
        y,
        leftward,
        upward,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: f32 = 408.0;

    fn area(left: f32, top: f32, width: f32, height: f32) -> Area {
        Area {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    fn inside(outer: &Area, inner: &Area) -> bool {
        inner.left >= outer.left
            && inner.top >= outer.top
            && inner.right <= outer.right
            && inner.bottom <= outer.bottom
    }

    #[test]
    fn it_drops_from_the_button_along_its_side_of_the_window() {
        let room = area(12.0, 12.0, 1256.0, 776.0);
        // The button's usual place, high at the right.
        let down = dropdown(room, area(1224.0, 140.0, 40.0, 40.0), WIDE);
        assert_eq!(down.place(408.0, 364.0), area(856.0, 188.0, 408.0, 364.0));
        // High at the left, and low at both sides: up from there.
        let left = dropdown(room, area(16.0, 140.0, 40.0, 40.0), WIDE);
        assert_eq!(left.place(408.0, 364.0), area(16.0, 188.0, 408.0, 364.0));
        let up = dropdown(room, area(1224.0, 740.0, 40.0, 40.0), WIDE);
        assert_eq!(up.place(408.0, 364.0), area(856.0, 368.0, 408.0, 364.0));
        let up = dropdown(room, area(16.0, 740.0, 40.0, 40.0), WIDE);
        assert_eq!(up.place(408.0, 364.0), area(16.0, 368.0, 408.0, 364.0));
    }

    #[test]
    fn half_way_up_a_low_window_it_stands_beside_the_button() {
        let room = area(12.0, 12.0, 828.0, 360.0);
        let right = dropdown(room, area(796.0, 172.0, 40.0, 40.0), WIDE);
        assert_eq!(right.place(408.0, 300.0), area(380.0, 72.0, 408.0, 300.0));
        let left = dropdown(room, area(16.0, 172.0, 40.0, 40.0), WIDE);
        assert_eq!(left.place(408.0, 300.0), area(64.0, 72.0, 408.0, 300.0));
    }

    #[test]
    fn it_is_clear_of_the_button_wherever_there_is_room_and_never_leaves_the_window() {
        for (width, height) in [
            (1920.0, 1080.0),
            (1280.0, 800.0),
            (720.0, 480.0),
            (852.0, 393.0),
            (393.0, 852.0),
            (360.0, 640.0),
        ] {
            let room = area(12.0, 12.0, width - 24.0, height - 24.0);
            for (across, down) in [
                (0.0, 0.0),
                (0.0, 0.5),
                (0.0, 1.0),
                (0.5, 0.0),
                (0.5, 1.0),
                (1.0, 0.0),
                (1.0, 0.18),
                (1.0, 0.5),
                (1.0, 1.0),
            ] {
                let button = area(
                    16.0 + across * (width - 72.0),
                    16.0 + down * (height - 72.0),
                    40.0,
                    40.0,
                );
                let menu = dropdown(room, button, WIDE);
                let wide = WIDE.min(menu.area.width());
                let mut corners = Vec::new();
                for high in [200.0, 300.0, 2000.0] {
                    let at = menu.place(wide, menu.area.height().min(high));
                    assert!(
                        inside(&room, &at),
                        "{width}×{height}, {across}, {down}: {at:?}"
                    );
                    let apart = at.right <= button.left
                        || at.left >= button.right
                        || at.bottom <= button.top
                        || at.top >= button.bottom;
                    // Only a small phone has room neither under the button nor beside it.
                    assert!(
                        apart || width < 393.0,
                        "{width}×{height}, {across}, {down}: {at:?} over {button:?}"
                    );
                    corners.push(if menu.leftward { at.right } else { at.left });
                }
                assert!(corners.windows(2).all(|two| two[0] == two[1]));
            }
        }
    }
}
