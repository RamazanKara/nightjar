//! Motion cover on the client (`rubylight_protocol::motion_cover`): when pictures are missing,
//! where the one on the screen has to lie to show what they would.
//!
//! [`Cover`] knows two things. The host's messages say how each picture follows from the one
//! before it, and when they arrive says which picture should be on the screen by now: each one
//! leaves the PC just ahead of its picture, so a picture that is later than its usual time after
//! its message is missing. Without a message there is no reason to move anything, so a game that
//! merely stops drawing stands still as ever.
//!
//! [`crate::frame_warp::FrameWarp`] owns it, turns its answer into the homography the Frame Warp
//! shaders draw and joins it with the input's own shift.

use std::collections::VecDeque;

use rubylight_protocol::motion_cover::{Move, Moves, Step};

/// The longest a picture is moved on past its own time.
const MAX_COVER_US: u64 = 250_000;
/// For how long the last move known is carried on while the next ones have not come.
const CARRY_US: u64 = 50_000;
/// The farthest the picture's centre may move, in fractions of the picture: past it, more is edge
/// fill than picture.
const MAX_SHIFT: f32 = 0.35;
/// How much later than usual a picture is still on time.
const SLACK_US: u64 = 2_000;
/// Pictures whose delay after their message is remembered, and how many it takes to know it.
const DELAYS: usize = 32;
const ENOUGH_DELAYS: usize = 8;
/// Steps kept, by frame number.
const STEP_SLOTS: usize = 64;
/// Messages whose arrival is remembered.
const ARRIVALS: usize = 32;

/// `a` comes after `b` in wrapping frame order.
fn after(a: u32, b: u32) -> bool {
    a != b && a.wrapping_sub(b) < u32::MAX / 2
}

/// Where a picture goes that stands in for a later one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// The frame it shows now.
    pub target: u32,
    /// Where the points of the target lie in the picture.
    pub by: Move,
}

/// What the statistics overlay shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// How many times pictures were missing and the one before them moved on.
    pub gaps: u64,
    /// How many missing pictures it stood in for.
    pub pictures: u64,
    /// The host's messages so far.
    pub heard: u64,
}

/// The state behind it, on microseconds of one clock.
#[derive(Debug)]
pub struct Cover {
    period_us: u64,
    steps: [Option<(u32, Step)>; STEP_SLOTS],
    /// The frames whose message came and when, in order.
    arrivals: VecDeque<(u32, u64)>,
    /// How long after its message each of the last pictures was drawn.
    delays: VecDeque<u64>,
    /// [`Self::usual_us`] of `delays`.
    usual_us: Option<u64>,
    /// The picture on the screen and when it was first drawn.
    shown: Option<(u32, u64)>,
    /// The frame the last draw showed, while it was another than the picture's own.
    covering: Option<u32>,
    status: Status,
}

impl Default for Cover {
    fn default() -> Self {
        Self {
            period_us: 1_000_000 / 60,
            steps: [None; STEP_SLOTS],
            arrivals: VecDeque::with_capacity(ARRIVALS),
            delays: VecDeque::with_capacity(DELAYS),
            usual_us: None,
            shown: None,
            covering: None,
            status: Status::default(),
        }
    }
}

impl Cover {
    /// The stream's frame rate.
    pub fn set_fps(&mut self, fps: f32) {
        if fps.is_finite() && fps > 0.0 {
            self.period_us = (1e6 / f64::from(fps.clamp(1.0, 1000.0))) as u64;
        }
    }

    pub fn period_us(&self) -> u64 {
        self.period_us
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn on_moves(&mut self, moves: &Moves, now_us: u64) {
        self.status.heard += 1;
        let newest = self.arrivals.back().map(|&(frame, _)| frame);
        if newest.is_some_and(|newest| {
            !after(moves.frame, newest) && newest.wrapping_sub(moves.frame) >= STEP_SLOTS as u32
        }) {
            // The numbers started over.
            *self = Self {
                period_us: self.period_us,
                status: self.status,
                ..Self::default()
            };
        }
        // One that overtook another says nothing about when its picture is due.
        if self
            .arrivals
            .back()
            .is_none_or(|&(newest, _)| after(moves.frame, newest))
        {
            if self.arrivals.len() == ARRIVALS {
                self.arrivals.pop_front();
            }
            self.arrivals.push_back((moves.frame, now_us));
        }
        let first = moves.frame.wrapping_sub(u32::from(moves.skip));
        for (back, step) in moves.steps.iter().enumerate() {
            let frame = first.wrapping_sub(back as u32);
            let slot = &mut self.steps[frame as usize % STEP_SLOTS];
            if *step != Step::Unknown && slot.is_none_or(|(old, _)| !after(old, frame)) {
                *slot = Some((frame, *step));
            }
        }
    }

    /// How `frame` follows from the one before it.
    fn step(&self, frame: u32) -> Step {
        match self.steps[frame as usize % STEP_SLOTS] {
            Some((number, step)) if number == frame => step,
            _ => Step::Unknown,
        }
    }

    /// Picture `frame` was drawn at `now_us`: the first time says how long after its message
    /// pictures appear.
    fn note_drawn(&mut self, frame: u32, now_us: u64) {
        if self.shown.is_some_and(|(shown, _)| shown == frame) {
            return;
        }
        self.shown = Some((frame, now_us));
        let Some(&(_, came_us)) = self.arrivals.iter().find(|&&(number, _)| number == frame) else {
            return;
        };
        if self.delays.len() == DELAYS {
            self.delays.pop_front();
        }
        self.delays.push_back(now_us.saturating_sub(came_us));
        if self.delays.len() >= ENOUGH_DELAYS {
            let mut sorted: Vec<u64> = self.delays.iter().copied().collect();
            sorted.sort_unstable();
            self.usual_us = Some(sorted[sorted.len() * 9 / 10] + SLACK_US);
        }
    }

    /// The frame that should be on the screen at `now_us`, by the messages that came.
    fn due(&self, now_us: u64) -> Option<u32> {
        let sent_us = now_us.checked_sub(self.usual_us?)?;
        let at = self.arrivals.iter().rposition(|&(_, at)| at <= sent_us)?;
        let (frame, at_us) = self.arrivals[at];
        // The messages between this one and the next were lost: their frames came evenly.
        let lost = self
            .arrivals
            .get(at + 1)
            .map_or(0, |&(next, _)| next.wrapping_sub(frame).saturating_sub(1));
        let since = (sent_us - at_us) / self.period_us.max(1);
        Some(frame.wrapping_add(u32::try_from(since).unwrap_or(u32::MAX).min(lost)))
    }

    /// Whether the last draw moved its picture on.
    pub fn covering(&self) -> bool {
        self.covering.is_some()
    }

    /// Where picture `frame` goes when it is drawn at `now_us`; `None` where it belongs. `drawn`
    /// for a draw that goes to the screen, not one that only looks.
    pub fn place(&mut self, frame: u32, now_us: u64, drawn: bool) -> Option<Placed> {
        if drawn {
            self.note_drawn(frame, now_us);
        }
        // It takes half a frame more to begin with, so that a picture a little late is not moved
        // for a moment.
        let start_us = match self.covering {
            Some(_) => now_us,
            None => now_us.saturating_sub(self.period_us / 2),
        };
        let placed = self
            .due(start_us)
            .filter(|&due| after(due, frame))
            .and_then(|due| self.reach(frame, due));
        if drawn {
            if let Some(placed) = placed {
                let since = match self.covering {
                    Some(shown) if after(shown, frame) => shown,
                    Some(_) => frame,
                    None => {
                        self.status.gaps += 1;
                        frame
                    }
                };
                if after(placed.target, since) {
                    self.status.pictures += u64::from(placed.target.wrapping_sub(since));
                }
            }
            self.covering = placed.map(|placed| placed.target);
        }
        placed
    }

    /// `frame` moved on as far toward `due` as the moves known lead.
    fn reach(&self, frame: u32, due: u32) -> Option<Placed> {
        let period_us = self.period_us.max(1);
        let most = (MAX_COVER_US / period_us).max(1) as u32;
        let carry = (CARRY_US / period_us).max(1) as u32;
        let wanted = due.wrapping_sub(frame).min(most);
        // The last move known: before the first one that is not, that is the one into `frame`.
        let mut last = self.nearest((0..carry).map(|back| frame.wrapping_sub(back)));
        let mut unknown = 0;
        let mut placed = Placed {
            target: frame,
            by: Move::STILL,
        };
        for ahead in 1..=wanted {
            let target = frame.wrapping_add(ahead);
            let step = match self.step(target) {
                Step::Moved(by) => Some(by),
                Step::Still => Some(Move::STILL),
                Step::Cut => break,
                Step::Unknown => None,
            };
            let by = match step {
                Some(by) => {
                    unknown = 0;
                    last = Some(by);
                    by
                }
                None => {
                    unknown += 1;
                    if unknown > carry {
                        break;
                    }
                    let next = self.nearest((1..=carry).map(|on| target.wrapping_add(on)));
                    match (last, next) {
                        (Some(last), Some(next)) => last.mean(&next),
                        (Some(one), None) | (None, Some(one)) => one,
                        (None, None) => break,
                    }
                }
            };
            match by.then(&placed.by) {
                Some(by) if by.0[2].abs().max(by.0[5].abs()) <= MAX_SHIFT => {
                    placed = Placed { target, by };
                }
                _ => break,
            }
        }
        (placed.target != frame).then_some(placed)
    }

    /// The first move known among `frames`, none past a cut.
    fn nearest(&self, mut frames: impl Iterator<Item = u32>) -> Option<Move> {
        frames
            .find_map(|frame| match self.step(frame) {
                Step::Unknown => None,
                Step::Still => Some(Some(Move::STILL)),
                Step::Moved(by) => Some(Some(by)),
                Step::Cut => Some(None),
            })
            .flatten()
    }

    /// Whether the picture on the screen may still have to move on without the next one, whose
    /// message may be late too: worth a look at every refresh until then.
    pub fn watches(&self, now_us: u64) -> bool {
        self.shown
            .is_some_and(|(_, at_us)| now_us.saturating_sub(at_us) <= self.longest_us())
    }

    /// How long after a picture nothing can move it on any more: the longest cover and a frame for
    /// its last message.
    pub fn longest_us(&self) -> u64 {
        MAX_COVER_US + self.period_us
    }
}

#[cfg(test)]
mod tests;
