//! When a refresh between two pictures of the stream shows a predicted one, and how far the
//! newest is moved on for it. Every rule serves one: no picture of the stream is shown later
//! because of a predicted one. Pure, on microseconds of one clock.

use std::collections::VecDeque;
use std::time::Duration;

use nightjar_core::frame_gen::{self, repeats::Repeats};

/// Pictures further apart than this are not two of one motion: the stream paused.
const LONGEST_PERIOD_US: u64 = 100_000;
/// With no new picture for this many periods the predicted one gives way to the real one it was
/// made from: a view that stopped ends where it is.
const SETTLE_PERIODS: u64 = 3;
/// With no new picture for this many periods a redraw waits for none any more.
const REDRAW_PERIODS: u64 = 2;
/// A smaller step than this, in picture periods, is not worth a draw.
const SMALLEST_STEP: f32 = 0.02;
/// Real pictures whose distance and delay are remembered: a quarter of a second of 60 fps.
const GAPS: usize = 16;
/// So many of those tell the stream's rate.
const RATE: usize = 5;
/// What a present needs from its call to the display's side of it, where nothing waits.
const PRESENT_US: u64 = 2_000;
/// The next picture may come this much sooner than any of the last ones did.
const EARLY_US: u64 = 500;
/// A predicted picture for a known refresh is begun this long before it, or half a refresh: a real one
/// may come until then, and the draw has to make it.
const BEGIN_US: u64 = 2_500;
/// The time a predicted picture's work has: from the present before, a refresh ahead of it at the least,
/// until its own is begun.
pub const fn work_us(refresh_us: u64) -> u64 {
    refresh_us - begin_us(refresh_us)
}

/// [`BEGIN_US`] on a screen with this refresh.
const fn begin_us(refresh_us: u64) -> u64 {
    if BEGIN_US < refresh_us / 2 {
        BEGIN_US
    } else {
        refresh_us / 2
    }
}

/// Kept free before the next picture where the display follows the presents.
const VRR_MARGIN_US: u64 = 300;

/// The desktop's time for a picture and the screen's refreshes are known as well as this.
const SLACK_US: u64 = 500;
/// Pictures whose way to the screen is remembered.
const SEEN: usize = 16;
/// Without an answer about so many pictures the screen does not say any more when it showed them.
const UNSEEN: usize = 8;

/// How the display takes a present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shows {
    /// At its next refresh, one each (V-Sync).
    AtRefresh,
    /// At once, into a scan under way too (V-Sync off).
    AtOnce,
    /// At once, and then nothing for a whole refresh (VRR).
    Follows,
}

impl Shows {
    pub const fn name(self) -> &'static str {
        match self {
            Self::AtRefresh => "at its own refreshes",
            Self::AtOnce => "at once",
            Self::Follows => "as they come and then none for a refresh",
        }
    }
}

/// The display of the moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    /// Its fastest refresh.
    pub refresh_us: u64,
    pub shows: Shows,
    /// When one of its latest refreshes was. Without it a present may be shown up to a whole
    /// refresh later, so V-Sync at twice the stream's rate has no refresh that is surely free.
    pub refreshed_us: Option<u64>,
}

impl Screen {
    /// The refresh a present at `at_us` is shown at.
    fn shown_us(&self, at_us: u64) -> u64 {
        match (self.shows, self.refreshed_us) {
            (Shows::AtRefresh, Some(known)) => {
                let refresh = self.refresh_us.max(1);
                if at_us >= known {
                    known + (at_us - known).div_ceil(refresh) * refresh
                } else {
                    known - (known - at_us) / refresh * refresh
                }
            }
            (Shows::AtRefresh, None) => at_us + self.refresh_us,
            _ => at_us,
        }
    }

    /// From when the display is free for the next picture, after a present at `at_us`.
    fn free_us(&self, at_us: u64) -> u64 {
        match self.shows {
            Shows::AtRefresh => self.shown_us(at_us),
            Shows::AtOnce => at_us + PRESENT_US,
            Shows::Follows => at_us + self.refresh_us + VRR_MARGIN_US,
        }
    }

    /// From when a present after the one at `last_us` has a refresh of its own.
    fn after_us(&self, last_us: u64) -> u64 {
        let after = last_us + self.refresh_us;
        if self.shows != Shows::AtRefresh || self.refreshed_us.is_none() {
            return after;
        }
        let next = self.shown_us(last_us) + self.refresh_us;
        after.min(next - begin_us(self.refresh_us))
    }

    /// How long after a present at `from_us` one at `at_us` is seen.
    fn between_us(&self, from_us: u64, at_us: u64) -> u64 {
        if self.shows != Shows::AtRefresh {
            return at_us.saturating_sub(from_us);
        }
        let refresh = self.refresh_us.max(1);
        let apart = if self.refreshed_us.is_some() {
            self.shown_us(at_us).saturating_sub(self.shown_us(from_us))
        } else {
            at_us.saturating_sub(from_us)
        };
        (apart + refresh / 2) / refresh * refresh
    }

    /// Whether there are refreshes to fill between pictures `period_us` apart.
    pub fn has_room(&self, period_us: u64) -> bool {
        if period_us == 0 || self.refresh_us == 0 {
            return false;
        }
        match (self.shows, self.refreshed_us) {
            // One refresh for the picture, one for the predicted, and the next on time.
            (Shows::Follows, _) | (Shows::AtRefresh, None) => {
                self.refresh_us * 2 + VRR_MARGIN_US <= period_us * 19 / 20
            }
            _ => frame_gen::worth_it(1e6 / period_us as f32, 1e6 / self.refresh_us as f32),
        }
    }
}

/// Refreshes whose distance is remembered, and how many are needed to say anything.
const REFRESHES: usize = 16;
const REFRESHES_KNOWN: usize = 8;
/// So many of them that do not fit the display's own rate are no accident.
const REFRESHES_OFF: usize = 4;

/// Whether the display keeps its own rate, from the refreshes it reports. V-Sync does not say so: a
/// desktop turns VRR on for any full-screen window (KDE's "Automatic"), and then each present makes the
/// refresh that shows it.
#[derive(Clone, Debug, Default)]
pub struct Rhythm {
    last_us: Option<u64>,
    off: VecDeque<bool>,
}

impl Rhythm {
    /// A refresh was at `at_us`.
    pub fn refreshed(&mut self, at_us: u64, refresh_us: u64) {
        let Some(last) = self.last_us.replace(at_us) else {
            return;
        };
        let apart = at_us.saturating_sub(last);
        // The same one again, or a pause: the period is not known well enough to count on so far.
        if refresh_us == 0 || apart < refresh_us / 2 || apart > LONGEST_PERIOD_US {
            return;
        }
        let over = apart % refresh_us;
        if self.off.len() == REFRESHES {
            self.off.pop_front();
        }
        (self.off).push_back(over.min(refresh_us - over) > refresh_us / 20);
    }

    /// The display refreshes when it is given a picture.
    pub fn follows(&self) -> bool {
        self.off.len() >= REFRESHES_KNOWN
            && self.off.iter().filter(|&&off| off).count() >= REFRESHES_OFF
    }
}

/// New pictures whose distance by the PC's clock is remembered, for a game slower than the stream.
const SPACINGS: usize = 4;

/// The newest picture that shows something new, on the screen: itself or as one the PC sent again.
#[derive(Clone, Copy, Debug)]
struct Held {
    number: u32,
    host_us: u64,
    /// When its first present was made.
    issued_us: u64,
    /// When the screen showed it, once it said so ([`Schedule::seen`]).
    seen_us: Option<u64>,
    /// The refresh of the last generated picture before it ([`Schedule::shown_us`]).
    behind_us: u64,
    /// The host's time between it and the new one before; 0 when they are not two of one motion.
    period_us: u64,
    /// Its motion was asked for: draws from here on find it.
    ready: bool,
}

/// The last picture that went out, new or a repeat.
#[derive(Clone, Copy, Debug)]
struct Last {
    number: u32,
    host_us: u64,
    issued_us: u64,
    seen_us: Option<u64>,
    behind_us: u64,
}

/// What the screen said about the stream's pictures.
#[derive(Clone, Debug, Default)]
struct Seen {
    /// The latest pictures that are not answered for: number and present.
    waiting: VecDeque<(u32, u64)>,
    /// From the present to the refresh that showed it.
    ways_us: VecDeque<u64>,
    /// That refresh.
    at_us: u64,
}

impl Seen {
    fn went_out(&mut self, number: u32, issued_us: u64) {
        if self.waiting.len() == UNSEEN {
            self.waiting.pop_front();
            self.ways_us.clear();
        }
        self.waiting.push_back((number, issued_us));
    }

    fn told(&mut self, number: u32, at_us: u64) {
        let Some(at) = self.waiting.iter().position(|(n, _)| *n == number) else {
            return;
        };
        // Those before it were never shown.
        let Some((_, issued_us)) = self.waiting.drain(..=at).next_back() else {
            return;
        };
        if self.ways_us.len() == SEEN {
            self.ways_us.pop_front();
        }
        self.ways_us.push_back(at_us.saturating_sub(issued_us));
        self.at_us = at_us;
    }

    /// The shortest way of the last ones: a present needs no more than that before a refresh to be shown
    /// at it. None while the screen does not say.
    fn way_us(&self) -> Option<u64> {
        self.ways_us.iter().min().copied()
    }

    /// The refresh a present at `issued_us` is shown at, if no other picture has it.
    fn refresh_of(&self, issued_us: u64, refresh_us: u64) -> Option<u64> {
        let refresh = refresh_us.max(1);
        let there = (issued_us + self.way_us()?).saturating_sub(SLACK_US);
        Some(if there >= self.at_us {
            self.at_us + (there - self.at_us).div_ceil(refresh) * refresh
        } else {
            self.at_us - (self.at_us - there) / refresh * refresh
        })
    }
}

/// A picture of the stream and the one before it.
#[derive(Clone, Copy, Debug, Default)]
struct Gap {
    /// Between their presents here, and between them by the PC's clock.
    issued_us: u64,
    host_us: u64,
    /// From the PC's time to the present, on two clocks: only its changes mean anything.
    delay_us: i64,
}

/// The refreshes between two pictures of the stream.
#[derive(Clone, Debug, Default)]
pub struct Schedule {
    held: Option<Held>,
    /// The one held before, while the held one may still turn out to show the same.
    before: Option<Held>,
    last: Option<Last>,
    repeats: Repeats,
    /// Three consecutive pictures give two comparisons. After three such groups
    /// leave one extra picture: 139 is prime and longer than the repeat history.
    probe: bool,
    /// The PC's time between new pictures, the last at the end.
    spacings: Vec<u64>,
    /// The PC's time between the last two pictures, new or not.
    picture_us: u64,
    gaps: [Gap; GAPS],
    count: usize,
    presented_us: Option<u64>,
    seen: Seen,
    /// The screen refreshes by itself: only then are there refreshes to count from the one it reported.
    grid: bool,
    /// The refresh the last generated picture was for, and the one the draw to come is for, where the
    /// screen says when it shows pictures.
    filled_us: u64,
    filling_us: Option<u64>,
    /// How far on the last present showed the picture, and the draw to come does.
    shown: f32,
    drawn: f32,
}

impl Schedule {
    /// Whether the picture about to be drawn for the first time, of `bytes` encoded ones (0: not known),
    /// is taken for the held one again: its first draw is moved on like any other of the held one.
    pub fn expects_again(&self, bytes: u32) -> bool {
        self.held.is_some_and(|held| held.ready) && self.repeats.expects(bytes)
    }

    /// A picture of the stream goes out for the first time: `host_us` is when it was made, by the PC's
    /// clock, `issued_us` when its present is made here. `again` as [`Self::expects_again`] said.
    pub fn picture(&mut self, number: u32, host_us: u64, issued_us: u64, bytes: u32, again: bool) {
        let last = self.last.replace(Last {
            number,
            host_us,
            issued_us,
            seen_us: None,
            behind_us: self.filled_us,
        });
        self.seen.went_out(number, issued_us);
        let apart = last.map_or(0, |last| host_us.saturating_sub(last.host_us));
        match last {
            Some(last) if (1..=LONGEST_PERIOD_US).contains(&apart) => {
                self.gaps[self.count % GAPS] = Gap {
                    issued_us: issued_us.saturating_sub(last.issued_us),
                    host_us: apart,
                    delay_us: issued_us as i64 - host_us as i64,
                };
                self.count += 1;
                self.picture_us = apart;
            }
            _ => self.count = 0,
        }
        let again = again && self.held.is_some();
        // A missing size means the picture has already fallen out of the decoder's
        // recent sixteen. Do no extra work while the presenter is that far behind.
        self.probe = bytes != 0 && self.count % 139 % 46 >= 43;
        self.repeats.came(number, bytes, again);
        if !again {
            self.hold(false);
            self.drawn = 0.0;
        }
    }

    /// The last picture is a new one.
    fn hold(&mut self, ready: bool) {
        let Some(last) = self.last else {
            return;
        };
        let spacing = (self.held).map_or(0, |held| last.host_us.saturating_sub(held.host_us));
        let mut period_us = 0;
        if (1..=LONGEST_PERIOD_US).contains(&spacing) {
            self.spacings.push(spacing);
            if self.spacings.len() > SPACINGS + 1 {
                self.spacings.remove(0);
            }
            period_us = self.period_us(spacing);
        } else {
            self.spacings.clear();
        }
        self.before = self.held.replace(Held {
            number: last.number,
            host_us: last.host_us,
            issued_us: last.issued_us,
            seen_us: last.seen_us,
            behind_us: last.behind_us,
            period_us,
            ready,
        });
    }

    /// The game's time between the last two new pictures, `spacing` apart in the stream. With a game
    /// slower than the stream that is a whole number of the stream's pictures: 40 fps in 60 are 17 and
    /// 33 ms in turns, never 25. Where the last few differ by no more than that one picture, their mean
    /// is nearer the truth. A game that is uneven itself is taken at its word.
    fn period_us(&self, spacing: u64) -> u64 {
        let lately = &self.spacings[self.spacings.len().saturating_sub(SPACINGS)..];
        let (Some(least), Some(most)) = (lately.iter().min(), lately.iter().max()) else {
            return spacing;
        };
        if !self.repeats.any() || most - least > self.picture_us * 5 / 4 {
            return spacing;
        }
        lately.iter().sum::<u64>() / lately.len() as u64
    }

    /// The screen showed picture `number` at `at_us`. From then on it is known how long the desktop needs for
    /// a picture, and which refresh a present is shown at: many a desktop takes it more than one before.
    pub fn seen(&mut self, number: u32, at_us: u64) {
        self.seen.told(number, at_us);
        if let Some(last) = self.last.as_mut().filter(|last| last.number == number) {
            last.seen_us = Some(at_us);
        }
        for held in [&mut self.held, &mut self.before] {
            if let Some(held) = held.as_mut().filter(|held| held.number == number) {
                held.seen_us = Some(at_us);
            }
        }
    }

    /// Whether the refreshes are counted from the ones the screen reported. A VRR screen has none of its own.
    pub fn by_the_screen(&self) -> bool {
        self.grid && self.is_told()
    }

    /// Whether the screen says when it shows the stream's pictures.
    pub fn is_told(&self) -> bool {
        self.seen.way_us().is_some()
    }

    /// The screen refreshes by itself.
    pub fn keeps_grid(&mut self, grid: bool) {
        self.grid = grid;
    }

    /// The refresh that shows a picture presented at `issued_us`: the one the screen said, or else the first
    /// it can make behind `behind_us`, the last generated one's.
    fn shown_us(
        &self,
        issued_us: u64,
        seen_us: Option<u64>,
        behind_us: u64,
        refresh_us: u64,
    ) -> Option<u64> {
        self.by_the_screen().then_some(())?;
        let first = if behind_us == 0 {
            0
        } else {
            behind_us + refresh_us
        };
        seen_us.or_else(|| Some(self.seen.refresh_of(issued_us, refresh_us)?.max(first)))
    }

    fn last_shown_us(&self, refresh_us: u64) -> Option<u64> {
        let last = self.last?;
        self.shown_us(last.issued_us, last.seen_us, last.behind_us, refresh_us)
    }

    /// From when a generated picture may be presented: as long after the stream's last one as the refreshes
    /// lie apart. So it meets the desktop as that one did, which has been taken by then, and is no nearer to
    /// the next refresh, whenever in one the stream's pictures come.
    fn begins_us(&self, refresh_us: u64) -> Option<u64> {
        let shown = self.last_shown_us(refresh_us)?;
        let filled = self.filled_us.saturating_sub(shown);
        Some(self.last?.issued_us + filled + refresh_us)
    }

    /// The refresh a generated picture presented at `at_us` is shown at: after the last picture's and the
    /// last generated one's.
    fn goal_us(&self, at_us: u64, refresh_us: u64) -> Option<u64> {
        let last = self.last_shown_us(refresh_us)?.max(self.filled_us);
        let first = self.seen.refresh_of(at_us, refresh_us)?;
        Some(first.max(last + refresh_us))
    }

    /// Whether the refresh `goal_us` is not the next picture's, as early as that may come; `waiting` when one
    /// is already here for a present then. A desktop may draw a picture onto the screen as soon as it is
    /// there, so a newer one does not take the place of a generated one.
    fn is_free(&self, held: &Held, goal_us: u64, refresh_us: u64, waiting: Option<u64>) -> bool {
        let next = waiting.unwrap_or_else(|| self.next_us(held));
        (self.seen.refresh_of(next, refresh_us)).is_some_and(|next| goal_us + refresh_us / 2 < next)
    }

    /// Whether the motion of picture `number`, there at `now_us`, came too late: it had `time_us` from the
    /// picture's present.
    pub fn too_late(&self, number: u32, now_us: u64, time_us: u64) -> bool {
        (self.last).is_some_and(|last| last.number != number || now_us > last.issued_us + time_us)
    }

    /// What the comparison with the held picture said about picture `number`: it shows something new, or
    /// the PC sent the same `again`.
    pub fn told(&mut self, number: u32, again: bool) {
        self.repeats.told(number, again);
        if self.last.is_none_or(|last| last.number != number) {
            return;
        }
        let taken_for_new = self.held.is_some_and(|held| held.number == number);
        match (again, taken_for_new) {
            (true, true) if self.before.is_some() => {
                self.held = self.before.take();
                self.spacings.pop();
            }
            (false, true) => self.ready(number),
            (false, false) => self.hold(true),
            _ => {}
        }
    }

    /// The last picture went out and is the first one there is to compare with: the one before it was
    /// never looked at.
    pub fn unsearched(&mut self) {
        if let Some(held) = self.held.as_mut() {
            held.period_us = 0;
        }
        self.before = None;
        self.spacings.clear();
    }

    /// The picture whose motion the draws move on: the held one.
    pub fn moving(&self) -> Option<u32> {
        self.held.map(|held| held.number)
    }

    /// Whether the game is slower than the stream, so that repeats are there to be moved on.
    pub fn repeats(&self) -> bool {
        self.repeats.any()
    }

    /// Look again for repeats after a stretch without any.
    pub fn probing(&self) -> bool {
        self.probe
    }

    /// The motion that led to picture `number` can be drawn from now on.
    pub fn ready(&mut self, number: u32) {
        if let Some(held) = self.held.as_mut().filter(|held| held.number == number) {
            held.ready = true;
        }
    }

    /// The pictures so far have nothing to do with the next one.
    pub fn forget(&mut self) {
        *self = Self {
            presented_us: self.presented_us,
            seen: std::mem::take(&mut self.seen),
            filled_us: self.filled_us,
            grid: self.grid,
            ..Self::default()
        };
    }

    fn gaps(&self) -> impl Iterator<Item = Gap> + '_ {
        self.gaps[..self.count.min(GAPS)].iter().copied()
    }

    /// Whether the game moves on: not while the PC only sends its last picture again.
    pub fn goes_on(&self) -> bool {
        self.repeats.goes_on()
    }

    /// Whether enough pictures came to say how far they are apart: the first ones of a stream often come at
    /// another pace.
    pub fn knows_rate(&self) -> bool {
        self.count >= RATE
    }

    /// The usual time between two pictures on this screen.
    pub fn usual_us(&self) -> Option<u64> {
        let mut gaps: Vec<u64> = self.gaps().map(|gap| gap.issued_us).collect();
        gaps.sort_unstable();
        gaps.get(gaps.len() / 2).copied()
    }

    /// The earliest the next picture is to be expected: the PC makes it as soon after the last as it
    /// made any lately, and it gets here as fast as any did. The last one may have been late itself, so
    /// the time since its own present says less.
    fn next_us(&self, held: &Held) -> u64 {
        let usual = self.usual_us().unwrap_or(held.period_us);
        let known = self
            .last
            .zip(self.gaps().map(|gap| gap.host_us).min())
            .zip(self.gaps().map(|gap| gap.delay_us).min());
        let next = known.map_or(held.issued_us + usual, |((last, soonest), delay_us)| {
            // One pair the PC made close together is no rhythm.
            (last.host_us + soonest.max(usual / 2)).saturating_add_signed(delay_us)
        });
        next.saturating_sub(EARLY_US)
    }

    /// How far the picture is moved on in a draw presented at `now_us`.
    /// Over a picture the PC sent again it goes on, up to a whole period of the game's: the next new one
    /// is no nearer than that, so nothing steps back for it.
    pub fn phase_at(&self, now_us: u64, screen: &Screen) -> f32 {
        let Some(held) = self.held.filter(|held| held.ready && held.period_us != 0) else {
            return 0.0;
        };
        if !self.repeats.goes_on() {
            return 0.0;
        }
        let refresh = screen.refresh_us;
        let shown = self.shown_us(held.issued_us, held.seen_us, held.behind_us, refresh);
        let goal = self.goal_us(now_us, refresh).zip(shown);
        let since = goal.map_or_else(
            || screen.between_us(held.issued_us, now_us),
            |(goal, seen)| goal.saturating_sub(seen),
        );
        if since > SETTLE_PERIODS * held.period_us {
            return 0.0;
        }
        frame_gen::phase(
            Duration::from_micros(since),
            Duration::from_micros(held.period_us),
        )
    }

    /// Whether a draw at `now_us` or after may still show the held picture moved on, or has to take it back.
    /// Not over a view that stopped, once the picture itself is on the screen: until a new one comes
    /// the refreshes are nobody's.
    pub fn moves_on(&self, now_us: u64) -> bool {
        let still_moves = |held: Held| {
            held.period_us != 0 && now_us <= held.issued_us + SETTLE_PERIODS * held.period_us
        };
        self.shown != 0.0 || self.repeats.goes_on() && self.held.is_some_and(still_moves)
    }

    /// When to look at [`Self::fills`] again; None while only a new picture changes anything.
    pub fn due_us(&self, now_us: u64, screen: &Screen, waiting: Option<u64>) -> Option<u64> {
        let held = self.held.filter(|held| held.ready && held.period_us != 0)?;
        if self.by_the_screen() {
            let settled = held.issued_us + SETTLE_PERIODS * held.period_us + screen.refresh_us * 2;
            let at = self.begins_us(screen.refresh_us)?.max(now_us);
            let due = Some(at).filter(|&at| self.fills(at, screen, waiting));
            let back = (self.shown != 0.0).then_some(settled.max(now_us + 1));
            return due.or(back);
        }
        let after = screen.after_us(self.presented_us?);
        if now_us < after {
            if self.fills(after, screen, waiting) {
                return Some(after);
            }
        } else if self.fills(now_us, screen, waiting) {
            return Some(now_us);
        }
        // `between_us` counts whole refreshes: one more is past the settling.
        let settled = held.issued_us + SETTLE_PERIODS * held.period_us + screen.refresh_us * 2;
        (self.shown != 0.0 && settled > now_us).then_some(settled.max(after))
    }

    /// Whether the picture goes out again at `now_us`, moved on ([`Self::phase_at`]). `waiting`
    /// is when a picture that is already here is to be shown.
    pub fn fills(&self, now_us: u64, screen: &Screen, waiting: Option<u64>) -> bool {
        let Some(held) = self.held.filter(|held| held.ready && held.period_us != 0) else {
            return false;
        };
        let phase = self.phase_at(now_us, screen);
        if phase != 0.0 && self.by_the_screen() {
            return (self.begins_us(screen.refresh_us)).is_some_and(|begins| now_us >= begins)
                && self.moves(now_us, screen)
                && self.usual_us().is_some_and(|us| screen.has_room(us))
                && (self.goal_us(now_us, screen.refresh_us))
                    .is_some_and(|goal| self.is_free(&held, goal, screen.refresh_us, waiting));
        }
        if self
            .presented_us
            .is_none_or(|last| now_us < screen.after_us(last))
            || !self.moves(now_us, screen)
        {
            return false;
        }
        let free = screen.free_us(now_us);
        if phase == 0.0 {
            // Back to the picture itself: nothing is expected, but one may be here.
            return waiting.is_none_or(|due| free <= due);
        }
        self.usual_us().is_some_and(|us| screen.has_room(us))
            && free <= waiting.unwrap_or_else(|| self.next_us(&held))
    }

    /// Until when a draw of the held picture that shows nothing new of the stream has to wait at
    /// `now_us`, done by `done_us`: it has no refresh of its own yet, or would take the one the next
    /// picture is for, and that one shows the same. None when it is in nobody's way, or the stream
    /// paused.
    pub fn in_the_way_us(
        &self,
        now_us: u64,
        done_us: u64,
        screen: &Screen,
        waiting: Option<u64>,
    ) -> Option<u64> {
        let held = self.held.filter(|held| held.period_us != 0)?;
        // From the last picture, one the PC sent again too: the stream goes on.
        let paused_us = self.last?.issued_us + self.usual_us()? * REDRAW_PERIODS;
        if now_us >= paused_us {
            return None;
        }
        let own_us = match self.presented_us {
            Some(last) if screen.shows != Shows::AtOnce => screen.after_us(last),
            _ => now_us,
        };
        if now_us < own_us {
            return Some(own_us.min(paused_us));
        }
        let next_us = waiting.unwrap_or_else(|| self.next_us(&held));
        (screen.free_us(done_us) > next_us).then_some(paused_us)
    }

    /// Whether a draw presented at `now_us` shows something else than the last.
    pub fn moves(&self, now_us: u64, screen: &Screen) -> bool {
        (self.phase_at(now_us, screen) - self.shown).abs() >= SMALLEST_STEP
    }

    /// The draw to be presented shows the picture `phase` moved on.
    pub fn drawing(&mut self, phase: f32, goal_us: Option<u64>) {
        self.drawn = phase;
        self.filling_us = goal_us.filter(|_| phase != 0.0);
    }

    /// The refresh a draw made at `now_us` is for, where the screen says when it shows pictures.
    pub fn is_for_us(&self, now_us: u64, screen: &Screen) -> Option<u64> {
        self.goal_us(now_us, screen.refresh_us)
    }

    /// Whether the draw is still in time for its refresh at `now_us`; None where that is not known.
    pub fn makes_it(&self, now_us: u64, screen: &Screen) -> Option<bool> {
        let goal = self.filling_us?;
        Some(self.is_for_us(now_us, screen)? <= goal)
    }

    /// The last draw was presented at `at_us`. True when it was a predicted picture.
    pub fn presented(&mut self, at_us: u64) -> bool {
        self.presented_us = Some(at_us);
        self.shown = self.drawn;
        if let Some(filled) = self.filling_us.take() {
            self.filled_us = filled;
        }
        self.shown != 0.0
    }
}
