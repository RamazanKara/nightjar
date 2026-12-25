//! When the stream's menu last opened and closed. A closed one may fade out over the game for a moment:
//! at the open menu's pace, never on display planes, not in a picture of the screen, and never later
//! than right after it closed.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// The longest a closed menu may still show: its fade, and the frame that begins it.
const LEAVES: Duration = Duration::from_millis(200);

/// Openings of all streams: one overlay serves the next stream and split screen's other side too.
static OPENINGS: AtomicU32 = AtomicU32::new(0);

#[derive(Default)]
pub struct MenuTurn {
    /// Which opening this is: what holds for one of them is measured anew at the next.
    opening: u32,
    /// When it closed, until a frame without it was drawn.
    closed: Option<Instant>,
}

impl MenuTurn {
    /// The menu opened, or closed. `planes`: the overlay is a canvas on display planes that the processor
    /// paints, and a closed menu just goes.
    pub fn turned(&mut self, open: bool, planes: bool, now: Instant) {
        if open {
            self.opening = OPENINGS.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        }
        self.closed = (!open && !planes).then_some(now);
    }

    /// Split screen's one menu goes on at this side, as the same opening.
    pub(super) fn goes_on(&mut self, from: &mut Self) {
        self.opening = from.opening;
        self.closed = None;
        from.closed = None;
    }

    pub fn opening(&self) -> u32 {
        self.opening
    }

    /// Nothing of the menu shows from the next frame on: that one was drawn without it, or a picture of the
    /// screen is taken.
    pub fn is_gone(&mut self) {
        self.closed = None;
    }

    /// Whether a frame without the menu is still to come: until then the stream draws at the menu's pace.
    pub fn going(&self) -> bool {
        self.closed.is_some()
    }

    /// Whether the closed menu may show in a frame drawn at `now`.
    pub(super) fn leaves(&self, now: Instant) -> bool {
        self.closed
            .is_some_and(|closed| now.saturating_duration_since(closed) < LEAVES)
    }

    /// Ends a fade that no frame finished, as in a minimized window: true once, for the frame without it.
    pub fn overdue(&mut self, now: Instant) -> bool {
        let overdue = self.going() && !self.leaves(now);
        if overdue {
            self.closed = None;
        }
        overdue
    }
}

#[cfg(test)]
mod tests;
