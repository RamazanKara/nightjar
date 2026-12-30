//! Refused-present hold adaptation (`SkippedPicture`) for no-wait video presentation.

use super::FramePacing;

/// Refused presents in a row before one waits after all. The display takes a picture every refresh,
/// so this many means the GPU is behind, and only a waiting present holds its work back.
pub(in crate::stream::present) const REFUSED_IN_A_ROW: u32 = 4;

/// Refused presents among the last 64 that say the hold is too short here. A picture every refresh
/// is refused rarely, where one is late (0.5 to 1%). Too short a hold refuses far more: a stream
/// arriving later than the hold but before the desktop's deadline loses every other picture.
pub(in crate::stream::present) const REFUSED_OF_64_WIDENS: u32 = 8;
/// How much longer the hold gets each time.
pub(in crate::stream::present) const HOLD_STEP_US: u64 = 500;
/// Pictures to wait after widening before another burst can widen the hold again (~1.4 s at 90 fps,
/// ~1.1 s at 120 fps), so a single short network burst cannot ratchet the hold up multiple steps.
pub(in crate::stream::present) const WIDEN_COOLDOWN: u32 = 128;
/// Pictures between looks at a hold that grew (~11 s at 90 fps, ~8.5 s at 120 fps). A bad spell on
/// the network passes, and the hold steps back down promptly once refusals stop.
pub(in crate::stream::present) const PICTURES_SHORTEN: u32 = 1024;
/// The same for Balanced (~34 s at 120 fps), whose pictures come out evener that way while the display
/// tells no refreshes (`Pacer::host_grid`). Where it needs the longer hold, each step down loses
/// pictures until it grows back: in a composed window at 120 Hz recorded arrivals lost 86 a minute with
/// Low latency's and 57 with this, but took 2 ms longer, nearly all of both from the way back
/// after [`SkippedPicture::missed`]. On the refresh grid the hold did not grow at all.
const PICTURES_SHORTEN_BALANCED: u32 = 4096;
/// One refused present in so many of those lets it get a step shorter (1.56%): late pictures now
/// and then (0.5 to 1.6%) must not keep it long for good, where too short a hold refuses far more.
const REFUSED_SHORTEN_ONE_IN: u32 = 64;
/// Consecutive failed `ResumedNoWait` probes before staying in waiting mode for the rest of this
/// display mode (reset by [`SkippedPicture::restart`]). Prevents a display that refuses no-wait
/// presents from dropping a burst of frames every ~10 s forever (#195).
pub(in crate::stream::present) const MAX_RESUME_FAILURES: u32 = 2;

/// What a shown picture changed in [`SkippedPicture`]'s pacing state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShownOutcome {
    /// Hold and waiting state did not change.
    Unchanged,
    /// A clean window ended waiting mode so no-wait presents can try again.
    ResumedNoWait,
    /// A clean window shortened a hold that had grown back toward its base.
    Shortened(std::time::Duration),
}

/// Refreshes that showed a picture again, among `MISSED_OF` pictures, before each picture waits its
/// turn (`SkippedPicture::missed`): 1.5%, two windows in a row. Once settled, a window at 120 Hz
/// missed at most 5 of 1024, and at 60 Hz 8, where borderless at 120 Hz missed 15 to 37. A spell on
/// Wi-Fi reached 17 and passed. The first `MISSED_OF` pictures don't count: everywhere they missed 11
/// to 23, and most of a run's misses are there.
pub(in crate::stream::present) const MISSED_WAIT: u32 = 15;
pub(in crate::stream::present) const MISSED_OF: u32 = 1024;

/// A stream faster than the display is refused by design: to wait there is the queue again.
fn a_picture_a_refresh(frame_us: u64, refresh_us: u64) -> bool {
    frame_us * 10 >= refresh_us * 9
}

/// A picture skipped for one that was still waiting. The next picture takes its place, but a still
/// desktop may send none: then this one is drawn after all, a little later than the next would
/// have come, or the screen would stay a picture behind.
#[derive(Debug)]
pub struct SkippedPicture {
    pub(in crate::stream::present) due_us: Option<u64>,
    in_a_row: u32,
    /// How long a refused present tries again.
    pub(in crate::stream::present) hold_us: u64,
    /// What the hold starts at, and comes back to.
    base_us: u64,
    /// Pictures between looks at a hold that grew (`with_frame_pacing`).
    pictures_shorten: u32,
    /// One bit for each of the last pictures, set where it was refused.
    pub(in crate::stream::present) recent: u64,
    /// Pictures since the last look at the hold, and how many of them were refused.
    pub(in crate::stream::present) pictures: u32,
    pub(in crate::stream::present) refused: u32,
    /// Pictures toward `MISSED_OF`, and the misses among them.
    missed_of: u32,
    pub(in crate::stream::present) missed: u32,
    /// Whether the last window reached `MISSED_WAIT`.
    missed_often: bool,
    /// Ultra low latency: neither misses nor refusals make each picture wait its turn.
    never_holds: bool,
    /// Pictures until misses count, on a new stream or display.
    pub(in crate::stream::present) settling: u32,
    /// Refusals kept coming even once the hold passed a whole refresh: wait for each picture's
    /// turn (`SDL_RenderPresent`) until a clean window lets no-wait presents try again.
    waiting: bool,
    /// True after `ResumedNoWait` until either a clean window proves no-wait stayed healthy or
    /// refusals send us back into `waiting`.
    resumed_pending: bool,
    /// Consecutive `ResumedNoWait` probes that immediately fell back to `waiting`.
    resume_failures: u32,
    /// Pictures left before another refusal burst may widen the hold again.
    widen_cooldown: u32,
}

impl SkippedPicture {
    pub fn new(hold: std::time::Duration) -> Self {
        let hold_us = hold.as_micros() as u64;
        Self {
            due_us: None,
            in_a_row: 0,
            hold_us,
            base_us: hold_us,
            pictures_shorten: PICTURES_SHORTEN,
            recent: 0,
            pictures: 0,
            refused: 0,
            missed_of: 0,
            missed: 0,
            missed_often: false,
            never_holds: false,
            settling: MISSED_OF,
            waiting: false,
            resumed_pending: false,
            resume_failures: 0,
            widen_cooldown: 0,
        }
    }

    /// Low latency takes a longer hold back quickly, Balanced slowly. Misses never lengthen Ultra low
    /// latency's: that keeps every picture a refresh behind for over a minute.
    pub fn with_frame_pacing(mut self, frame_pacing: FramePacing) -> Self {
        if frame_pacing == FramePacing::Balanced {
            self.pictures_shorten = PICTURES_SHORTEN_BALANCED;
        }
        self.never_holds = frame_pacing.never_holds();
        self
    }

    /// The kept picture went back into the pacer. Its old retry must neither
    /// force a blocking present nor wake the stream a second time.
    #[cfg(any(target_os = "windows", test))]
    pub(in crate::stream) fn resume_after_move(&mut self) {
        self.due_us = None;
        self.in_a_row = 0;
        self.restart();
    }

    /// Another display or stream rate: what the hold grew to says nothing about its deadline.
    pub fn restart(&mut self) {
        self.hold_us = self.base_us;
        self.recent = 0;
        self.pictures = 0;
        self.refused = 0;
        self.missed_of = 0;
        self.missed = 0;
        self.missed_often = false;
        self.settling = MISSED_OF;
        self.waiting = false;
        self.resumed_pending = false;
        self.resume_failures = 0;
        self.widen_cooldown = 0;
    }

    /// A refresh showed the last picture again although this one was on its way: it came too late
    /// for the desktop's deadline. Now and then that is the price of no queue in front of the
    /// display. Often, on a display whose deadline the stream keeps crossing, each picture waits its
    /// turn instead, a hold of a whole refresh: a picture behind, which never repeats one and still
    /// leaves the decoder alone. It comes back a step at a time, like any hold that grew. Returns
    /// the new hold when it grew.
    pub fn missed(&mut self, frame_us: u64, refresh_us: u64) -> Option<std::time::Duration> {
        if self.never_holds || self.settling > 0 || !a_picture_a_refresh(frame_us, refresh_us) {
            return None;
        }
        self.missed += 1;
        if self.missed < MISSED_WAIT || !self.missed_often || self.hold_us > refresh_us {
            return None;
        }
        self.missed = 0;
        self.hold_us = refresh_us + HOLD_STEP_US;
        self.pictures = 0;
        self.refused = 0;
        self.widen_cooldown = WIDEN_COOLDOWN;
        Some(self.hold())
    }

    /// One more picture toward the next look at the hold.
    pub(in crate::stream::present) fn count(&mut self, refused: bool) -> ShownOutcome {
        let cooling = self.widen_cooldown > 0;
        self.widen_cooldown = self.widen_cooldown.saturating_sub(1);
        self.settling = self.settling.saturating_sub(1);
        self.missed_of += 1;
        if self.missed_of >= MISSED_OF {
            self.missed_of = 0;
            self.missed_often = self.missed >= MISSED_WAIT;
            self.missed = 0;
        }
        self.pictures = self.pictures.saturating_add(1);
        // Refusals in the tail of the burst that just widened the hold do not poison recovery.
        if refused && !cooling {
            self.refused = self.refused.saturating_add(1);
        }
        let mut outcome = ShownOutcome::Unchanged;
        let window = if self.waiting {
            self.pictures_shorten
                .saturating_mul(1u32 << self.resume_failures.min(4))
        } else {
            self.pictures_shorten
        };
        if !refused && self.pictures >= window {
            if self.refused <= self.pictures_shorten / REFUSED_SHORTEN_ONE_IN {
                if self.waiting {
                    if self.resume_failures < MAX_RESUME_FAILURES {
                        self.waiting = false;
                        self.resumed_pending = true;
                        outcome = ShownOutcome::ResumedNoWait;
                    }
                } else {
                    self.resumed_pending = false;
                    self.resume_failures = 0;
                    let next = self.hold_us.saturating_sub(HOLD_STEP_US).max(self.base_us);
                    if next < self.hold_us {
                        self.hold_us = next;
                        outcome = ShownOutcome::Shortened(self.hold());
                    }
                }
            }
            self.pictures = 0;
            self.refused = 0;
        }
        outcome
    }

    pub fn hold(&self) -> std::time::Duration {
        std::time::Duration::from_micros(self.hold_us)
    }

    /// A picture was refused. Refused often on a stream with a picture a refresh, the hold grows
    /// until they stop; if refusals still keep coming past a whole refresh (alternating refused
    /// and shown frames never hit `REFUSED_IN_A_ROW`), wait for each picture's turn until a clean
    /// window lets no-wait presents try again, except in Ultra low latency. A stream faster than the
    /// display is refused by design. Returns the new hold when it grew.
    pub fn skipped(
        &mut self,
        now_us: u64,
        frame_us: u64,
        refresh_us: u64,
    ) -> Option<std::time::Duration> {
        self.due_us = Some(now_us + frame_us + frame_us / 2);
        self.in_a_row += 1;
        let cooling = self.widen_cooldown > 0;
        self.count(true);
        if cooling {
            self.recent = 0;
            return None;
        }
        self.recent = self.recent << 1 | 1;
        if self.recent.count_ones() < REFUSED_OF_64_WIDENS
            || !a_picture_a_refresh(frame_us, refresh_us)
        {
            return None;
        }
        self.recent = 0;
        self.pictures = 0;
        self.refused = 0;
        self.widen_cooldown = WIDEN_COOLDOWN;
        if self.hold_us > refresh_us {
            // Ultra low latency goes on refusing: on a display faster than the stream, waiting for
            // each picture's turn puts them all about a refresh behind and saves hardly any. A hold
            // that grew delays nothing by itself, a refused present only tries again for longer and
            // is out as soon as the display takes it.
            if self.never_holds {
                return None;
            }
            self.waiting = true;
            if std::mem::take(&mut self.resumed_pending) {
                self.resume_failures = self.resume_failures.saturating_add(1);
            }
            return None;
        }
        self.hold_us += HOLD_STEP_US;
        Some(self.hold())
    }

    /// A picture was presented: nothing is left to draw. Reports whether a clean window ended
    /// waiting mode or shortened a hold that had grown.
    pub fn shown(&mut self) -> ShownOutcome {
        self.due_us = None;
        self.in_a_row = 0;
        self.recent <<= 1;
        self.count(false)
    }

    /// Whether presents have fallen back to waiting for each picture's turn because no-wait
    /// presents kept being refused even past a whole refresh.
    pub fn waits(&self) -> bool {
        self.waiting
    }

    /// Whether the next present waits for its turn.
    pub fn must_wait(&self) -> bool {
        self.waiting || self.in_a_row >= REFUSED_IN_A_ROW
    }

    pub fn due_us(&self) -> Option<u64> {
        self.due_us
    }

    /// The picture kept while nobody saw the window is due at `now_us`.
    pub fn draw_at(&mut self, now_us: u64) {
        self.due_us = Some(now_us);
    }

    /// Nobody sees the window: a kept picture waits until it is back.
    pub fn rest(&mut self) {
        self.due_us = None;
    }

    /// Whether the skipped picture is to be drawn now, once. That present waits for its turn: no
    /// later picture would take its place.
    pub fn take_due(&mut self, now_us: u64) -> bool {
        let due = self.due_us.is_some_and(|due| now_us >= due);
        if due {
            self.due_us = None;
            self.in_a_row = REFUSED_IN_A_ROW;
        }
        due
    }
}
