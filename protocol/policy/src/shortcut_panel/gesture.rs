//! Direct fingers alone may open a popup. Reject the entire contact set on a palm or late finger.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gesture {
    #[default]
    Off,
    Two,
    Three,
    LongPress,
}

#[derive(Default, Debug)]
pub struct Tap {
    start: u64,
    fingers: Vec<(u64, [f32; 2])>,
    count: usize,
    origin: [f32; 2],
    invalid: bool,
}

impl Tap {
    pub fn down(&mut self, id: u64, pos: [f32; 2], ms: u64, radius: f32, pencil_near: bool) {
        if self.fingers.is_empty() {
            *self = Self {
                start: ms,
                ..Self::default()
            };
        }
        self.invalid |= self.count != self.fingers.len()
            || ms.saturating_sub(self.start) > 85
            || self.fingers.iter().any(|(i, _)| *i == id);
        self.count += 1;
        self.fingers.push((id, pos));
        self.origin[0] += pos[0];
        self.origin[1] += pos[1];
        self.motion(id, pos, radius, pencil_near);
    }

    pub fn motion(&mut self, id: u64, pos: [f32; 2], radius: f32, pencil_near: bool) {
        self.invalid |= pencil_near
            || !(0.0..=32.0).contains(&radius)
            || !self
                .fingers
                .iter()
                .any(|(i, p)| *i == id && (pos[0] - p[0]).hypot(pos[1] - p[1]) <= 10.);
    }

    pub fn up(&mut self, id: u64, ms: u64, gesture: Gesture) -> Option<[f32; 2]> {
        let index = self.fingers.iter().position(|(i, _)| *i == id)?;
        self.fingers.swap_remove(index);
        let wanted = match gesture {
            Gesture::Two => 2,
            Gesture::Three => 3,
            _ => return None,
        };
        (self.fingers.is_empty()
            && !self.invalid
            && self.count == wanted
            && ms.saturating_sub(self.start) <= 235)
            .then(|| self.origin.map(|v| v / wanted as f32))
    }

    pub fn long_press(&mut self, ms: u64, pencil_only: bool) -> Option<[f32; 2]> {
        if !self.invalid
            && !pencil_only
            && self.count == 1
            && self.fingers.len() == 1
            && ms.saturating_sub(self.start) >= 500
        {
            self.invalid = true;
            return Some(self.origin);
        }
        None
    }

    pub fn reject(&mut self) {
        self.invalid = true;
    }
}
