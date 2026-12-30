//! At most one picture in front of an Apple display, or two while pictures come very unevenly
//! (`Depth`).
//!
//! A `CAMetalLayer` queues up to three drawables and does not say in time which of them is on the
//! screen: Metal's presented handler calls some milliseconds after the refresh, which would cost a
//! picture each time at 120 Hz. So a picture counts as shown at the refresh it was in time for. The refreshes come from the display link, which phase lock already reads, and the handler's
//! times correct what "in time" means on this display, and a queue that was not known (`Lead`).

use std::time::Duration;

use super::depth::{Depth, Reserve};
use super::lead::{Lead, Told};

/// From the picture's arrival to its present, with some room.
const DRAW_US: u64 = 1_500;

/// Refreshes a present can be behind the next one at most: a layer has three drawables, and one of
/// them is on the screen.
const QUEUED_REFRESHES: i64 = 2;

/// What a present does about the picture before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// The display has taken what was before it: present now.
    Now,
    /// The display takes the picture before it at this time (session clock, us): present then.
    At(u64),
    /// That is longer than this picture may wait: it gives way to the next one.
    NextPicture,
}

/// Presents since the last log line of a measurement run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub presents: u32,
    /// Presents that waited for the picture before them, and the longest such wait.
    pub waited: u32,
    pub longest_wait_us: u64,
    /// Pictures that gave way to the next one.
    pub gave_way: u32,
    /// The longest draw and present call, without that wait. One of them blocks while all drawables
    /// are in use: near a whole refresh, more pictures wait than `OneWaiting` knows of.
    pub longest_draw_us: u64,
    /// From before drawing the stream and overlay until the flush returns.
    pub longest_full_draw_us: u64,
}

/// The last present, and when the display shows it.
#[derive(Debug)]
pub struct OneWaiting {
    pub lead: Lead,
    pub depth: Depth,
    /// The refresh the display takes the last present at, whole refreshes of `Lead` not counted.
    shown_at_us: Option<i64>,
    period_us: i64,
    /// How long drawing took through the last flush, without the wait for V-Sync.
    pub(in crate::stream) draw_us: u64,
    tally: Tally,
}

impl Default for OneWaiting {
    fn default() -> Self {
        Self::new(None)
    }
}

impl OneWaiting {
    /// `lead_us`: a measurement run's own lead, which is then not learned.
    pub fn new(lead_us: Option<i64>) -> Self {
        Self {
            lead: Lead::new(lead_us),
            depth: Depth::default(),
            shown_at_us: None,
            period_us: 0,
            draw_us: 0,
            tally: Tally::default(),
        }
    }

    /// With the lead `NIGHTJAR_PRESENT_LEAD_US` sets, if it does.
    pub fn from_env() -> Self {
        Self::new(
            std::env::var("NIGHTJAR_PRESENT_LEAD_US")
                .ok()
                .and_then(|us| us.parse().ok()),
        )
    }

    /// Keep close calls for the check after the flush: the hold can open during the draw.
    /// A generated picture has its own deadline, checked again after drawing and waiting.
    pub fn skip_draw(
        &self,
        now_us: u64,
        hold: Option<Duration>,
        fill: Option<super::Fill>,
    ) -> bool {
        fill.is_some_and(|fill| now_us > fill.latest_us)
            || (hold.is_some()
                // A long draw also holds off the next decode. Omitting it changed the cadence
                // of a 120 fps stream on 60 Hz. Keep the old path until draws are short again.
                && (1..=DRAW_US).contains(&self.draw_us)
                && self.turn(now_us.saturating_add(DRAW_US), hold) == Turn::NextPicture)
    }

    /// A retry on a still desktop used to be scheduled from the end of the draw. Keep that
    /// much room for a newer picture to take its place, without actually waiting here.
    pub fn refused_at_us(&self, now_us: u64) -> u64 {
        now_us.saturating_add(self.draw_us)
    }

    /// Whether to present at `now_us`. Before the display took the last picture, this one could at best
    /// queue up behind it for the refresh after, where the next one comes in time too. `hold`: how long
    /// before the last one is shown this picture waits for its turn instead of giving way to the next,
    /// None for one that waits however long that takes. The time is known beforehand, so a picture that
    /// would wait in vain gives way at once.
    pub fn turn(&self, now_us: u64, hold: Option<Duration>) -> Turn {
        let now_us = now_us as i64;
        let Some(shown_at) = self.shown_at_us else {
            return Turn::Now;
        };
        let shown_at = if self.depth.reserve() == Reserve::Picture {
            shown_at - self.period_us
        } else {
            shown_at
        };
        let free_at = shown_at - self.lead.lead_us();
        if free_at <= now_us {
            Turn::Now
        } else if hold.is_some_and(|hold| (shown_at - now_us) as u128 > hold.as_micros()) {
            Turn::NextPicture
        } else {
            Turn::At(free_at as u64)
        }
    }

    /// A present went out at `issued_us`, on the display of `refresh`: a refresh time (session
    /// clock, us) and the period (ns), as `DisplayLatch::to_phase_timing` gives them. `serial`: its
    /// number in what the display tells later (`shown`), None where it tells nothing.
    pub fn presented(&mut self, issued_us: u64, refresh: (i64, i64), serial: Option<u64>) {
        let (_, period_ns) = refresh;
        self.period_us = period_ns / 1000;
        let in_time = refresh_at_or_after(issued_us as i64 + self.lead.lead_us(), refresh);
        // One picture a refresh. Half a refresh past the last picture's, so that a refresh time that
        // moved a little neither repeats that refresh nor adds up over many presents.
        let behind_last = self
            .shown_at_us
            .map(|last| refresh_at_or_after(last + period_ns / 2000, refresh));
        let shown_at = behind_last
            .map_or(in_time, |behind| behind.max(in_time))
            .min(in_time + QUEUED_REFRESHES * period_ns / 1000);
        self.shown_at_us = Some(shown_at);
        if let Some(serial) = serial {
            self.lead
                .sent(serial, issued_us as i64, shown_at, self.period_us);
        }
        self.tally.presents += 1;
    }

    /// The refresh of the last present, whole refreshes of `Lead` not counted.
    pub fn shown_at_us(&self) -> Option<i64> {
        self.shown_at_us
    }

    /// The display showed present `serial` at `shown_us` (session clock), None for a picture it
    /// dropped. Returns the way to the screen when that taught a new one.
    pub fn shown(&mut self, serial: u64, shown_us: Option<i64>) -> Option<i64> {
        match self.lead.shown(serial, shown_us) {
            Told::Nothing => None,
            Told::Learned(way_us) => {
                self.depth.learned(shown_us.unwrap_or(0).max(0) as u64);
                Some(way_us)
            }
            Told::Queued(until_us) => {
                self.shown_at_us = self.shown_at_us.map(|at| at.max(until_us));
                None
            }
        }
    }

    /// How long before a refresh the phase lock asks for a picture: `usual_us`, or longer where this
    /// display needs it earlier than that, and a quarter of a refresh longer as a reserve
    /// (`Reserve::Earlier`). At most 9/10 of a refresh, 19/20 with the reserve: with 4/5 a display that
    /// needs 6 ms at 120 Hz had half a millisecond of room, and even a cable's pictures gave way.
    pub fn deadline_us(&self, usual_us: i64, refresh_hz: f32) -> i64 {
        let refresh_us = (1e6 / f64::from(refresh_hz.max(1.0))) as i64;
        let needed_us =
            usual_us.max((self.lead.lead_us() + DRAW_US as i64).min(refresh_us * 9 / 10));
        if self.depth.reserve() == Reserve::Earlier {
            (needed_us + refresh_us / 4).min(refresh_us * 19 / 20)
        } else {
            needed_us
        }
    }

    /// The stream moved to another display.
    pub fn new_display(&mut self) {
        self.restart();
        self.depth.new_display();
    }

    /// Another display, or one whose refreshes are not known: nothing is known about the last
    /// present either.
    pub fn restart(&mut self) {
        self.shown_at_us = None;
        self.draw_us = 0;
        self.lead.restart();
    }

    pub fn waited(&mut self, us: u64) {
        self.tally.waited += 1;
        self.tally.longest_wait_us = self.tally.longest_wait_us.max(us);
    }

    pub fn gave_way(&mut self) {
        self.tally.gave_way += 1;
    }

    pub fn drew(&mut self, us: u64, full_draw_us: u64) {
        self.tally.longest_full_draw_us = self.tally.longest_full_draw_us.max(full_draw_us);
        self.tally.longest_draw_us = self.tally.longest_draw_us.max(us);
    }

    /// The presents since the last call.
    pub fn take_tally(&mut self) -> Tally {
        std::mem::take(&mut self.tally)
    }
}

/// The first refresh at or after `at_us`, from any refresh time and the period.
pub(super) fn refresh_at_or_after(at_us: i64, (refresh_us, period_ns): (i64, i64)) -> i64 {
    let period_ns = i128::from(period_ns.max(1));
    let past_ns = i128::from(at_us - refresh_us) * 1000;
    let refreshes = -(-past_ns).div_euclid(period_ns);
    refresh_us + (refreshes * period_ns / 1000) as i64
}
