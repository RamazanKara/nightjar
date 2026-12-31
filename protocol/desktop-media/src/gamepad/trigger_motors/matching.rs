//! Which of Windows.Gaming.Input's gamepads is an XInput player. Neither names the other's, so it
//! is the one held the same way. A wrong one would shake in another player's hands, for as long as
//! it is connected: with any doubt there is none, and the next look may tell.
#![cfg_attr(not(windows), allow(dead_code))]

use std::time::{Duration, Instant};

/// A controller's sticks (-1 to 1), triggers (0 to 1) and buttons (XInput's bits).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Held {
    pub(super) buttons: u16,
    /// The triggers, left and right, then each stick's x and y.
    pub(super) axes: [f64; 6],
}

impl Held {
    fn same(&self, other: &Self) -> bool {
        self.buttons == other.buttons
            && (self.axes.iter().zip(&other.axes)).all(|(a, b)| (a - b).abs() < 0.01)
    }

    /// Lying there, or in still hands: a stick's rest position says too little.
    fn idle(&self) -> bool {
        self.buttons == 0 && self.axes.iter().all(|axis| axis.abs() < 0.25)
    }
}

/// One look at both APIs.
#[derive(Debug, Default)]
pub(super) struct Look {
    pub(super) player: Held,
    /// The other XInput players.
    pub(super) others: Vec<Held>,
    /// Windows.Gaming.Input's gamepads. None: Windows hasn't heard from it yet, so how it is held
    /// isn't known, or it is another player's for certain.
    pub(super) gamepads: Vec<Option<Held>>,
}

impl Look {
    /// The only gamepad that can be the player's.
    pub(super) fn only(&self) -> Option<usize> {
        if self.others.is_empty() && self.gamepads.len() == 1 {
            return Some(0);
        }
        // Not all listed yet: the player's may be the missing one.
        if self.gamepads.len() <= self.others.len()
            || self.player.idle()
            || self.others.iter().any(|other| other.same(&self.player))
        {
            return None;
        }
        let same = |pad: &Option<Held>| pad.is_some_and(|pad| pad.same(&self.player));
        let mut fits = (0..self.gamepads.len()).filter(|&i| same(&self.gamepads[i]));
        fits.next().filter(|_| fits.next().is_none())
    }
}

/// Believes a gamepad once two looks in a row, some time apart, found the same one: the two APIs
/// are a few milliseconds apart, so one look may see a button that has moved on to another player.
pub(super) struct Search<T>(Option<(T, Instant)>);

impl<T> Default for Search<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: PartialEq> Search<T> {
    pub(super) const APART: Duration = Duration::from_millis(20);

    pub(super) fn look(&mut self, found: Option<T>, now: Instant) -> Option<T> {
        match (self.0.take(), found) {
            (Some((before, since)), Some(found)) if before == found => {
                if now.saturating_duration_since(since) >= Self::APART {
                    return Some(found);
                }
                self.0 = Some((found, since));
            }
            (_, found) => self.0 = found.map(|found| (found, now)),
        }
        None
    }
}
