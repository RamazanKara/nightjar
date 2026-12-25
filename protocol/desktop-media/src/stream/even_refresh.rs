//! The held picture again before a VRR screen refreshes by itself, under a Wayland desktop.
//!
//! At the low end of its range the screen begins another refresh if the next picture is late.
//! That picture then waits for the refresh to end. So the stream presents the held picture again
//! a little sooner, leaving room for the next picture and for the desktop to draw it.
//!
//! An early picture may wait for the repeat instead. The desktop's answers tell how long pictures
//! took to reach the screen. So both ways are tried, and the one whose pictures waited less is kept
//! for a minute. Another rate or a pause starts that over.
//! Below the screen's range the driver spaces its own repeats between pictures.

/// Switches the repeats off with `=0`, for a comparison.
#[cfg(target_os = "linux")]
pub const EVEN_REFRESH_ENV: &str = "NIGHTJAR_EVEN_REFRESH";
/// The lowest rate of most VRR screens, taken where the screen states none (Hz).
#[cfg(target_os = "linux")]
pub const ASSUMED_FLOOR_HZ: f64 = 48.0;

/// The pictures the next one's time is told from.
const PICTURES: usize = 9;
/// So many of them may be out of step with the others.
const ODD: usize = 2;
/// The answers a present's way to the screen is told from.
const WAYS: usize = 9;
/// So long after a refresh the screen was free for the next one (µs).
const FREE_US: u64 = 200;
/// The screen may refresh by itself this much before its floor (µs).
const FLOOR_EARLY_US: u64 = 1_500;
/// How much later than expected a picture may come and still meet no refresh of the screen's (µs).
const LATE_US: u64 = 4_000;
/// How long before the next picture the refresh ends, where there is room (µs).
const ROOM_US: u64 = 1_500;
/// Repeats are asked for this much sooner than most take to the screen, which holds one that is early:
/// at 60 fps on a 120 Hz screen each one that is late makes all pictures after it late (µs).
const SURE_US: u64 = 500;
/// How long a picture may wait for it, where there is none (µs).
const WAIT_US: u64 = 1_000;
/// Pictures this much further apart than the floor are the driver's (µs).
const PAST_FLOOR_US: u64 = 1_500;
/// About two seconds each way, then about a minute with the better one.
const TRIAL: u32 = 120;
const KEEP: u32 = 3_600;
/// How much worse the waits must be without repeats to pay for them (ms²).
const WORSE: f32 = 0.1;
/// Waits of this much together end the first half early, but not before so many pictures (ms²).
const LONG: f32 = 120.0;
const FEW: u32 = 20;
/// So many pictures in a row whose distance changed by more than an eighth are another game's, and
/// none for this long is a pause (µs): the last trial says nothing about what comes then.
const OTHER: u64 = 8;
const LASTS: usize = 30;
const PAUSE_US: u64 = 500_000;
/// But a trial starts over only so often before it is seen through, and for a faster way to the screen
/// only so often until the next one is due: on some desktops that is now faster, now not.
const STARTS: u32 = 2;

/// When the held picture is presented again for an even rhythm. Times are µs on the session clock.
#[derive(Debug, Default)]
pub struct EvenRefresh {
    /// When the last pictures were due, the newest last.
    pictures_us: [u64; PICTURES],
    pictures: usize,
    /// How long the last presents took to the screen.
    ways_us: [u64; WAYS],
    ways: usize,
    /// When the screen last took a present, and whether it was a repeat.
    glass_us: Option<u64>,
    repeated: bool,
    /// When the repeat on its way went out.
    repeat_asked_us: Option<u64>,
    after_repeat: bool,
    /// How far behind a repeat the desktop can show a picture.
    behind_us: u64,
    learned_us: u64,
    waits: Waits,
    steady: bool,
    /// How far apart the pictures came as the trial began (µs), and how many in a row came at another
    /// distance since.
    apart_us: u64,
    others: usize,
    /// The screen's floor (µs), and the display it is of: [`ASSUMED_FLOOR_HZ`] until its EDID was
    /// read. None before that was begun.
    #[cfg(target_os = "linux")]
    floor_us: Option<(
        super::drm_vrr::Display,
        std::sync::Arc<std::sync::atomic::AtomicU64>,
    )>,
    /// Presents made for the rhythm.
    #[cfg(target_os = "linux")]
    pub count: u64,
}

/// How long pictures waited for the screen, squared (ms²), as one long wait shows more than several
/// short ones: first with repeats, all pictures of that time and not only those behind one, then
/// without.
#[derive(Debug, Default)]
struct Waits {
    with: f32,
    without: f32,
    /// The pictures of this half, from the first repeat on.
    pictures: u32,
    repeats: bool,
    /// The pictures left until the next trial.
    rest: u32,
    off: bool,
    starts: u32,
    nearer: u32,
}

impl Waits {
    fn add(&mut self, repeated: bool, wait_us: u64) {
        if self.rest > 0 {
            self.rest -= 1;
            if self.rest == 0 {
                *self = Self::default();
            }
            return;
        }
        self.repeats |= repeated;
        if !self.repeats || (self.off && repeated) {
            return;
        }
        let wait = (wait_us as f32 / 1e3).powi(2);
        self.pictures += 1;
        if !self.off {
            self.with += wait;
            if self.pictures == TRIAL || (self.pictures >= FEW && self.with > LONG) {
                self.with /= self.pictures as f32;
                self.pictures = 0;
                self.off = true;
            }
        } else {
            self.without += wait;
            // The rest of them can no longer change this answer.
            self.off = self.without <= (self.with + WORSE) * TRIAL as f32;
            if !self.off || self.pictures == TRIAL {
                (self.rest, self.starts) = (KEEP, 0);
            }
        }
    }

    /// The pictures changed: what was found no longer holds.
    fn start_over(&mut self) {
        if self.repeats && self.starts < STARTS {
            *self = Self {
                starts: self.starts + 1,
                nearer: self.nearer,
                ..Self::default()
            };
        }
    }

    /// The way to the screen is shorter than it was: the waits so far were longer than they looked.
    fn is_nearer(&mut self) {
        if self.repeats && self.nearer < STARTS {
            *self = Self {
                starts: self.starts,
                nearer: self.nearer + 1,
                ..Self::default()
            };
        }
    }
}

/// What else may go out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Others {
    /// A picture waits.
    pub picture: bool,
    /// The PC stands still: nothing in its picture moves.
    pub still: bool,
    /// When no other present is on its way any more, at the earliest.
    pub alone_from_us: u64,
    /// When the pointer wants the held picture shown again.
    pub pointer_us: Option<u64>,
}

fn median<const N: usize>(mut values: [u64; N]) -> u64 {
    values.sort_unstable();
    values[N / 2]
}

impl EvenRefresh {
    /// Use the time the picture was due, before it waited for the screen.
    pub fn picture(&mut self, due_us: u64, floor_us: Option<u64>) {
        self.pictures_us.rotate_left(1);
        self.pictures_us[PICTURES - 1] = due_us;
        self.pictures = (self.pictures + 1).min(PICTURES);
        let rhythm = floor_us.and_then(|floor| self.rhythm(floor));
        self.steady = rhythm.is_some();
        if let Some((_, apart_us)) = rhythm {
            if self.apart_us == 0 {
                self.apart_us = apart_us;
            }
            let other = apart_us.abs_diff(self.apart_us) > apart_us / OTHER;
            self.others = if other { self.others + 1 } else { 0 };
            if self.others == LASTS {
                (self.apart_us, self.others) = (apart_us, 0);
                self.waits.start_over();
            }
        }
    }

    /// Only this held present counts as a repeat. The pointer also presents held pictures.
    pub fn repeat(&mut self, asked_us: u64) {
        self.repeat_asked_us = Some(asked_us);
    }

    /// The present made at `asked_us` came on the screen at `glass_us`, with a new picture or
    /// without. One that waited for another present's refresh does not tell the way. One that took
    /// clearly less than most tells it at once, as none is faster: at 60 fps on a 120 Hz screen
    /// repeats and pictures follow each other without a gap, and only a late one tells.
    pub fn shown(&mut self, asked_us: u64, glass_us: u64, refresh_us: u64, new: bool) {
        let took = glass_us.saturating_sub(asked_us);
        let last = self.glass_us.replace(glass_us);
        if glass_us > self.learned_us + 30_000_000 {
            self.behind_us = 0;
        }
        if last.is_some_and(|last| glass_us > last + PAUSE_US) {
            self.waits.start_over();
        }
        if new {
            if self.steady {
                self.waits
                    .add(self.repeated, took.saturating_sub(median(self.ways_us)));
            }
            // Only a picture already waiting when the repeat appeared tells how soon it can follow.
            if self.repeated
                && let Some(last) = last.filter(|&at| asked_us < at)
            {
                let gap = glass_us.saturating_sub(last);
                self.behind_us = if self.behind_us == 0 {
                    gap
                } else {
                    (7 * self.behind_us + gap) / 8
                };
                self.learned_us = glass_us;
            }
        }
        self.repeated = !new && self.repeat_asked_us == Some(asked_us);
        let refresh_us = refresh_us.max(self.behind_us);
        if last.is_none_or(|last| glass_us > last + refresh_us + FREE_US) {
            self.ways_us.rotate_left(1);
            self.ways_us[WAYS - 1] = took;
            self.ways = (self.ways + 1).min(WAYS);
            if took + SURE_US < median(self.ways_us) {
                if took + ROOM_US < median(self.ways_us) {
                    self.waits.is_nearer();
                }
                self.ways_us = [took; WAYS];
            }
        }
    }

    /// A present goes out, a repeat or not. Whether it is one of the two that are timed to meet: the
    /// repeat or the one after it.
    pub fn goes_out(&mut self, repeat: bool) -> bool {
        std::mem::replace(&mut self.after_repeat, repeat) || repeat
    }

    /// When the next picture is expected to be presented, and how far apart they are; None while
    /// they do not come evenly.
    fn next_us(&self) -> Option<(u64, u64)> {
        if self.pictures < PICTURES {
            return None;
        }
        // A picture that came late or early changes neither of the two medians.
        let us = &self.pictures_us;
        let interval = median::<5>(std::array::from_fn(|n| (us[n + 4] - us[n]) / 4));
        let expected: [u64; PICTURES] =
            std::array::from_fn(|n| us[n] + (PICTURES - n) as u64 * interval);
        let next = median(expected);
        let odd = (expected.iter()).filter(|at| at.abs_diff(next) > interval / 4);
        if odd.count() > ODD {
            return None;
        }
        Some((next, interval))
    }

    /// As [`Self::next_us`], while the pictures come about as far apart as this floor.
    fn rhythm(&self, floor_us: u64) -> Option<(u64, u64)> {
        self.next_us().filter(|&(_, interval)| {
            self.ways == WAYS
                && interval <= floor_us + PAST_FLOOR_US
                && floor_us < interval + LATE_US + FLOOR_EARLY_US
        })
    }

    /// When a repeat should be on the screen, after a present that was there at `glass_us`; None:
    /// before the next picture there is no need for one, or no time.
    fn repeat_us(&self, glass_us: u64, refresh_us: u64, floor_us: u64) -> Option<u64> {
        let refresh_us = refresh_us.max(self.behind_us);
        let next = self.rhythm(floor_us)?.0 + median(self.ways_us);
        let own = (glass_us + floor_us).saturating_sub(FLOOR_EARLY_US);
        let at = own.min(next.saturating_sub(refresh_us + ROOM_US));
        let at = at.max(glass_us + refresh_us);
        (own < next + LATE_US && at + refresh_us <= next + WAIT_US).then_some(at)
    }

    /// When the held picture is presented again on a screen with this shortest refresh and this
    /// floor, once the screen took the last present; None: not before the next picture, or no longer.
    pub fn due_us(&self, refresh_us: u64, floor_us: u64, now_us: u64) -> Option<u64> {
        let glass = self.glass_us.filter(|_| !self.waits.off)?;
        let at = self.repeat_us(glass, refresh_us, floor_us)?;
        let due = at.saturating_sub(median(self.ways_us) + SURE_US);
        let (next, _) = self.rhythm(floor_us)?;
        (due.max(now_us) + refresh_us.max(self.behind_us) <= next + WAIT_US).then_some(due)
    }

    /// As [`Self::due_us`], beside what else may go out. A picture that waits goes first. So does a
    /// present for the pointer until a refresh after: that one ends the wait as well. It is timed from
    /// the last present's answer, so it goes out alone even where two may be on their way. A PC that
    /// stands still repeats its picture at a rate the screen follows by itself, and nobody sees when.
    pub fn turn_us(
        &self,
        refresh_us: u64,
        floor_us: u64,
        now_us: u64,
        others: Others,
    ) -> Option<u64> {
        if others.picture || others.still {
            return None;
        }
        let due = self.due_us(refresh_us, floor_us, now_us)?;
        let due = due.max(others.alone_from_us);
        let first = |pointer| pointer <= due + refresh_us;
        (!others.pointer_us.is_some_and(first)).then_some(due)
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::super::drm_vrr::{self, Display};
    use super::super::present::PacingMode;
    use super::super::render::refresh_period_us;
    use super::super::wl_presentation::{GENERATED, HELD, Shown};
    use super::super::{Streaming, wl_scanout};
    use super::{ASSUMED_FLOOR_HZ, EVEN_REFRESH_ENV, EvenRefresh, Others};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    impl EvenRefresh {
        /// The window is on another display: nothing learned of the last one holds.
        pub fn new_display(&mut self) {
            *self = Self {
                count: self.count,
                ..Self::default()
            };
        }

        /// Has this display's floor read, once and aside: the kernel may ask the screen for it.
        pub fn learn_floor(
            &mut self,
            display: Display,
            read: impl FnOnce(&Display) -> Option<f64> + Send + 'static,
        ) {
            // After a move to another display, its mode may be known only a few presents later.
            if (self.floor_us.as_ref()).is_some_and(|(of, _)| *of == display) {
                return;
            }
            let floor_us = Arc::new(AtomicU64::new((1e6 / ASSUMED_FLOOR_HZ) as u64));
            self.floor_us = Some((display.clone(), floor_us.clone()));
            let aside = std::thread::Builder::new().name("vrr-floor".into());
            let _ = aside.spawn(move || {
                if let Some(hz) = read(&display).filter(|hz| *hz > 0.0) {
                    floor_us.store((1e6 / hz) as u64, Ordering::Relaxed);
                }
            });
        }

        /// The desktop's answer for a present: a picture's, or the held one's again. A generated
        /// picture's says nothing here.
        pub fn answered(&mut self, shown: &Shown, refresh_us: u64) {
            if shown.frame != GENERATED
                && let Some(glass_us) = shown.glass_us()
            {
                let new = shown.frame != HELD;
                self.shown(shown.requested_us, glass_us, refresh_us, new);
            }
        }
    }

    impl Streaming {
        /// Whether the desktop's screen may refresh by itself between two pictures and its answers
        /// tell when: VRR in charge, and the presents take turns (`sync_turns`).
        fn evens_refreshes(&self) -> bool {
            self.first_frame
                && self.turns
                && self.plan.vrr
                && self.vrr.display_vrr()
                && self.pacer.mode != PacingMode::Vsync
                && wl_scanout::env_on(EVEN_REFRESH_ENV)
        }

        /// Has the screen's floor read ([`EvenRefresh::learn_floor`]).
        pub(in crate::stream) fn learn_floor(&mut self) {
            if self.evens_refreshes()
                && let Some(display) = self.vrr_display()
            {
                self.even_refresh
                    .learn_floor(display, drm_vrr::vrr_floor_hz);
            }
        }

        /// The screen's floor, while the held picture may go out again for it.
        pub(in crate::stream) fn floor_us(&self) -> Option<u64> {
            let (_, floor_us) = self.even_refresh.floor_us.as_ref()?;
            (self.evens_refreshes()).then(|| floor_us.load(Ordering::Relaxed))
        }

        /// When the held picture goes out again for the rhythm.
        pub(in crate::stream) fn even_due_us(&self, now_us: u64) -> Option<u64> {
            let floor_us = self.floor_us()?;
            let others = Others {
                picture: self.next_picture_us().is_some(),
                still: self.pointer_refresh.stands_still(),
                alone_from_us: self.glass.turn.alone_from_us(now_us),
                pointer_us: self.pointer_due_us(),
            };
            let refresh_us = refresh_period_us(self.active_refresh_hz());
            (self.even_refresh).turn_us(refresh_us, floor_us, now_us, others)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::glass_turn::GlassTurn;
    use super::*;

    const REFRESH: u64 = 8_333;
    const FLOOR: u64 = 20_833;
    const TV: Screen = Screen {
        refresh_us: REFRESH,
        floor_us: FLOOR,
        own_us: 19_700,
        nearer_us: 0,
        sways_us: 0,
    };

    #[derive(Clone, Copy, Debug)]
    struct Screen {
        refresh_us: u64,
        /// What it says about its floor, and when it really refreshes by itself.
        floor_us: u64,
        own_us: u64,
        /// From half of the pictures on the way is this much shorter.
        nearer_us: u64,
        /// The desktop takes this much longer for every second present on average.
        sways_us: u64,
    }

    impl Screen {
        fn hz(hz: f64) -> Self {
            Self {
                refresh_us: (1e6 / hz) as u64,
                ..TV
            }
        }
    }

    struct Played {
        /// When each picture came on the screen after it was ready, and after the one before (µs).
        delays: Vec<u64>,
        steps: Vec<u64>,
        repeats: usize,
        /// Whether one present at a time was always enough.
        alone: bool,
    }

    impl Played {
        fn mean_delay(&self) -> u64 {
            self.delays.iter().sum::<u64>() / self.delays.len() as u64
        }

        /// The share of steps this far from the pictures' own, in 1/1000.
        fn uneven(&self, interval: u64, by_us: u64) -> usize {
            let off = self
                .steps
                .iter()
                .filter(|s| s.abs_diff(interval) > by_us)
                .count();
            off * 1_000 / self.steps.len()
        }

        /// The share of pictures that took this long, in 1/1000.
        fn slower(&self, than_us: u64) -> usize {
            let slow = self.delays.iter().filter(|d| **d > than_us).count();
            slow * 1_000 / self.delays.len()
        }
    }

    fn random(seed: &mut u64) -> f64 {
        *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (*seed >> 33) as f64 / (1u64 << 31) as f64
    }

    /// The TV, which takes a present `way` µs after it was made, at the earliest a refresh after the
    /// last.
    fn play(ready: &[u64], way: u64, evens: bool) -> Played {
        play_on(TV, ready, way, evens)
    }

    /// As [`play`], on this screen: it takes the newest present that is there, and shows the last one
    /// again by itself. The way there varies by up to 0.6 ms, and the loop comes up to 0.25 ms late.
    fn play_on(screen: Screen, ready: &[u64], way: u64, evens: bool) -> Played {
        let (refresh_us, floor_us) = (screen.refresh_us, screen.floor_us);
        let (mut turn, mut even) = (GlassTurn::default(), EvenRefresh::default());
        let (mut next, mut busy_until, mut last_start) = (0, 0, 0);
        // The presents on their way: when each was made and can be there, and the picture in it.
        let mut asked: Vec<(u64, u64, Option<usize>)> = Vec::new();
        // When each was made, came on the screen, unless a newer one took its place, and is answered.
        let mut answers: Vec<(u64, Option<u64>, u64, bool)> = Vec::new();
        let mut glass = Vec::new();
        let (mut repeats, mut alone, mut sleeps) = (0, true, 0);
        let (mut seed, mut desktop) = (5, 9);
        let mut work = None;
        for now in (0..ready.last().unwrap() + 40_000).step_by(50) {
            let desk = way - 1_500 - u64::from(next > ready.len() / 2) * screen.nearer_us;
            // The desktop takes one present at a time after the GPU finishes.
            if work.is_none()
                && let Some(newest) = asked.iter().rposition(|&(_, there, _)| now + desk >= there)
            {
                for (n, (at, _, picture)) in asked.drain(..=newest).enumerate() {
                    if n < newest {
                        answers.push((at, None, now + 100, picture.is_some()));
                    } else {
                        let sways = screen.sways_us * (2.0 * random(&mut desktop)) as u64;
                        work = Some((at, now + desk + sways, picture));
                    }
                }
            }
            if now >= busy_until {
                if let Some((at, _, picture)) = work.take_if(|work| now >= work.1) {
                    answers.push((at, Some(now), now + 200, picture.is_some()));
                    glass.extend(picture.map(|picture| (picture, now)));
                    (last_start, busy_until) = (now, now + refresh_us);
                } else if now >= last_start + screen.own_us {
                    (last_start, busy_until) = (now, now + refresh_us);
                }
            }
            while let Some(&(at, shown, _, new)) = answers.first().filter(|told| now >= told.2) {
                answers.remove(0);
                turn.answered(at, shown, refresh_us);
                if let Some(shown) = shown {
                    even.shown(at, shown, refresh_us, new);
                }
                alone &= turn.at_a_time() == Some(1);
            }
            if now < sleeps || turn.waits_until_us(refresh_us, now).is_some() {
                continue;
            }
            sleeps = now + (250.0 * random(&mut seed)) as u64;
            let nearer = u64::from(next > ready.len() / 2) * screen.nearer_us;
            let there = now + way - nearer + (600.0 * random(&mut seed)) as u64;
            let due = ready[next..].iter().take_while(|&&at| at <= now).count();
            if due > 0 {
                next += due;
                turn.since((!even.goes_out(false)).then_some(ready[next - 1]));
                turn.presented(now);
                even.picture(ready[next - 1], Some(floor_us));
                asked.push((now, there, Some(next - 1)));
            } else if evens {
                let others = Others {
                    alone_from_us: turn.alone_from_us(now),
                    ..Others::default()
                };
                let due = even.turn_us(refresh_us, floor_us, now, others);
                if due.is_some_and(|due| now >= due) {
                    even.goes_out(true);
                    turn.since(None);
                    turn.repeats();
                    even.repeat(now);
                    turn.presented(now);
                    asked.push((now, there, None));
                    repeats += 1;
                }
            }
        }
        Played {
            delays: glass
                .iter()
                .map(|&(picture, at)| at - ready[picture])
                .collect(),
            steps: glass.windows(2).map(|w| w[1].1 - w[0].1).collect(),
            repeats,
            alone,
        }
    }

    /// `count` pictures `interval` µs apart, a little uneven and one in `rare` up to 8 ms late.
    fn pictures(count: usize, interval: f64, rare: f64) -> Vec<u64> {
        pictures_of(1, count, interval, rare)
    }

    fn pictures_of(mut seed: u64, count: usize, interval: f64, rare: f64) -> Vec<u64> {
        let mut last = 0;
        (0..count)
            .map(|n| {
                let some = if random(&mut seed) * rare < 1.0 {
                    8_000.0
                } else {
                    300.0
                };
                let late = some * random(&mut seed);
                last = (last + 1).max((50_000.0 + n as f64 * interval + late) as u64);
                last
            })
            .collect()
    }

    /// Pictures of a game whose time for a frame drifts about by this share.
    fn game(mut seed: u64, count: usize, interval: f64, spread: f64) -> Vec<u64> {
        let (mut at, mut drift) = (50_000.0, 0.0);
        (0..count)
            .map(|_| {
                let some = (0..12).map(|_| random(&mut seed)).sum::<f64>() - 6.0;
                drift = 0.8 * drift + 0.6 * some * spread;
                at += (interval * (1.0 + drift)).max(8_500.0);
                at as u64
            })
            .collect()
    }

    /// The sum over some runs without repeats and with them.
    fn both(of: impl Fn(&Played) -> u64, runs: &[[Played; 2]]) -> [u64; 2] {
        [0, 1].map(|evens| runs.iter().map(|run| of(&run[evens])).sum())
    }

    fn runs(screen: Screen, way: u64, ready: impl Fn(u64) -> Vec<u64>) -> Vec<[Played; 2]> {
        (1..=4)
            .map(|seed| {
                let ready = ready(seed * 31);
                [false, true].map(|evens| play_on(screen, &ready, way, evens))
            })
            .collect()
    }

    #[test]
    fn pictures_miss_the_screens_own_refresh() {
        // How many of 1000 took 3.8 ms longer than the way, before and after, and what most pay (µs).
        for (fps, before, after, longer) in [
            (48.0, 400, 3, 0),
            (50.0, 400, 3, 0),
            (55.0, 12, 3, 0),
            (60.0, 15, 10, 350),
        ] {
            let interval = (1e6 / fps) as u64;
            for (way, refresh_us) in [(2_000, REFRESH), (7_000, 8_319), (7_000, 8_341)] {
                let screen = Screen { refresh_us, ..TV };
                let runs = runs(screen, way, |seed| {
                    pictures_of(seed, 2_000, 1e6 / fps, 30.0)
                });
                let which = format!("{fps} fps, way {way}, refresh {refresh_us}");
                let slow = both(|run| run.slower(way + 3_800) as u64, &runs);
                assert!(slow[0] >= 4 * before, "{which}: {slow:?} late");
                assert!(slow[1] <= 4 * after, "{which}: {slow:?} late");
                let off = both(|run| run.uneven(interval, 4_000) as u64, &runs);
                assert!(off[1] < off[0], "{which}: {off:?} off");
                let delay = both(Played::mean_delay, &runs);
                assert!(delay[1] <= delay[0] + 4 * longer, "{which}: {delay:?} µs");
            }
        }
    }

    #[test]
    fn a_repeat_does_not_delay_the_picture_after_it() {
        // However long the way to the screen is: the picture does not wait for the repeat's answer.
        for hz in [120.0, 144.0, 165.0, 240.0] {
            for way in [4_500, 8_000, 9_000, 10_000] {
                let runs = runs(Screen::hz(hz), way, |seed| {
                    pictures_of(seed, 1_000, 1e6 / 60.0, 15.0)
                });
                let which = format!("{hz} Hz, way {way}");
                let delay = both(Played::mean_delay, &runs);
                assert!(delay[1] <= delay[0] + 4 * 400, "{which}: {delay:?} µs");
                let off = both(|run| run.uneven(16_667, 2_000) as u64, &runs);
                assert!(off[1] <= off[0] + 4 * 5, "{which}: {off:?} off");
                let alone = both(|run| u64::from(run.alone), &runs);
                assert!(alone[1] >= alone[0], "{which}: {alone:?} one at a time");
            }
            let runs = runs(Screen::hz(hz), 6_100, |seed| {
                pictures_of(seed, 1_000, 1e6 / 60.0, 15.0)
            });
            let repeats = both(|run| run.repeats as u64, &runs);
            assert!(
                repeats[0] == 0 && repeats[1] > 1_200,
                "{hz} Hz: {repeats:?}"
            );
        }
    }

    #[test]
    fn a_screen_that_says_the_wrong_floor_shows_that_it_needs_no_repeats() {
        let screen = Screen {
            own_us: 32_500,
            ..TV
        };
        for fps in [48.0, 60.0] {
            let ready = pictures(3_000, 1e6 / fps, 30.0);
            assert!(
                (1..=TRIAL as usize).contains(&play_on(screen, &ready, 7_300, true).repeats),
                "{fps} fps"
            );
        }
    }

    #[test]
    fn only_pictures_near_the_floor_get_a_trial() {
        // The screen does not come to refresh by itself between them, or its driver sees to that.
        for fps in [24.0, 25.0, 30.0, 40.0, 75.0, 90.0, 120.0] {
            let ready = pictures(1_200, 1e6 / fps, 30.0);
            assert_eq!(play(&ready, 7_300, true).repeats, 0, "{fps} fps");
        }
        // At 60 fps with no late pictures the trial ends the repeats.
        let ready = pictures(1_200, 1e6 / 60.0, 1e9);
        assert!((1..=TRIAL as usize).contains(&play(&ready, 7_300, true).repeats));
    }

    #[test]
    fn an_unsteady_game_does_not_wait_for_its_repeats() {
        for (fps, spread) in [
            (50.0, 0.06),
            (55.0, 0.06),
            (60.0, 0.03),
            (60.0, 0.12),
            (65.0, 0.06),
            (70.0, 0.12),
        ] {
            let runs = runs(TV, 7_300, |seed| game(seed, 2_000, 1e6 / fps, spread));
            let which = format!("{fps} fps, spread {spread}");
            let delay = both(Played::mean_delay, &runs);
            assert!(delay[1] <= delay[0] + 4 * 50, "{which}: {delay:?} µs");
            let slow = both(|run| run.slower(11_100) as u64, &runs);
            assert!(slow[1] <= slow[0] + 4 * 3, "{which}: {slow:?} late");
        }
    }

    /// 50 fps with a way of 3 ms, where the tenth picture met the screen's own refresh, and when the
    /// last one was due.
    fn fifty() -> (EvenRefresh, u64) {
        let mut even = EvenRefresh::default();
        for n in 0..13 {
            // Nine to know the rhythm. The tenth comes too late for a repeat after it.
            let last = n * 20_000;
            let due = even.due_us(REFRESH, FLOOR, last - 16_000 * u64::from(n > 0));
            assert_eq!(due.is_some(), n == 9 || n > 10, "{n}");
            if due.is_some() {
                even.goes_out(true);
            }
            even.goes_out(false);
            even.picture(last, Some(FLOOR));
            let waits = if n == 9 { 7_000 } else { 0 };
            even.shown(last, last + 3_000 + waits, REFRESH, true);
        }
        (even, 12 * 20_000)
    }

    #[test]
    fn a_repeat_is_due_until_it_is_too_late() {
        let (even, last) = fifty();
        // Its refresh ends 1.5 ms before the next picture, and it is asked for 0.5 ms early.
        let due = last + 20_000 - 1_500 - REFRESH - 500;
        assert_eq!(even.due_us(REFRESH, FLOOR, last + 3_200), Some(due));
        // The loop comes a little late.
        assert_eq!(even.due_us(REFRESH, FLOOR, due + 700), Some(due));
        assert_eq!(even.due_us(REFRESH, FLOOR, due + 4_100), None);
        // The next one does not come.
        assert_eq!(even.due_us(REFRESH, FLOOR, last + 900_000), None);
    }

    #[test]
    fn what_else_goes_out_goes_first() {
        let (even, last) = fifty();
        let now = last + 3_200;
        let turn = |others| even.turn_us(REFRESH, FLOOR, now, others);
        let none = Others::default();
        let due = turn(none).unwrap();
        assert_eq!(due, last + 20_000 - 1_500 - REFRESH - 500);
        assert_eq!(
            turn(Others {
                picture: true,
                ..none
            }),
            None
        );
        assert_eq!(
            turn(Others {
                still: true,
                ..none
            }),
            None
        );
        // Another present is still on its way.
        let alone_from_us = due + 300;
        let after = Others {
            alone_from_us,
            ..none
        };
        assert_eq!(turn(after), Some(alone_from_us));
        // The pointer's present ends the screen's wait, if it comes in time.
        let pointer = |at| Others {
            pointer_us: Some(at),
            ..none
        };
        assert_eq!(turn(pointer(now)), None);
        assert_eq!(turn(pointer(due + REFRESH)), None);
        assert_eq!(turn(pointer(due + REFRESH + 1)), Some(due));
    }

    #[test]
    fn a_repeat_is_only_for_a_picture_it_makes_room_for() {
        let (mut even, last) = fifty();
        let glass = last + 3_000;
        let slot = |even: &EvenRefresh, glass, refresh| even.repeat_us(glass, refresh, FLOOR);
        // The next picture is on the screen 20 ms after the last.
        let next = glass + 20_000;
        assert_eq!(slot(&even, glass, REFRESH), Some(next - 1_500 - REFRESH));
        // The last one came late: a repeat after it would end too late for the next, on a 100 Hz
        // screen.
        let (slow, tight) = (10_000, next + 1_000 - 20_000);
        assert_eq!(slot(&even, tight, slow), Some(tight + slow));
        assert_eq!(slot(&even, tight + 1, slow), None);
        // On a fast screen it would not, but the next one comes long before the screen's own refresh.
        let fast = 4_167;
        let own = next + 4_000 - (FLOOR - 1_500);
        assert!(slot(&even, own - 1, fast).is_some());
        assert_eq!(slot(&even, own, fast), None);
        // Two pictures out of step change nothing, a game whose every second one is does.
        for (late, steady) in [(&[3, 5][..], true), (&[1, 3, 5, 7], false)] {
            even.pictures_us = std::array::from_fn(|n| {
                last - (8 - n as u64) * 20_000 + 8_000 * u64::from(late.contains(&n))
            });
            assert_eq!(slot(&even, glass, REFRESH).is_some(), steady, "{late:?}");
        }
    }

    #[test]
    fn the_way_to_the_screen_is_known_first() {
        let mut even = EvenRefresh::default();
        for n in 1..=PICTURES as u64 {
            even.picture(n * 20_000, Some(FLOOR));
        }
        assert!(even.next_us().is_some());
        for n in 1..=WAYS as u64 {
            assert_eq!(even.rhythm(FLOOR), None, "{n}");
            // The second one waits for the first one's refresh, and tells nothing.
            even.shown(n * 20_000, n * 20_000 + 3_000, REFRESH, true);
            even.shown(
                n * 20_000 + 5_000,
                n * 20_000 + 3_000 + REFRESH,
                REFRESH,
                true,
            );
        }
        assert!(even.rhythm(FLOOR).is_some());
        assert_eq!(even.ways_us, [3_000; WAYS]);
    }

    #[test]
    fn a_way_that_gets_shorter_is_soon_known() {
        // At 60 fps on a 120 Hz screen, where no present is on the screen as soon as it could be.
        let nearer = Screen {
            nearer_us: 3_000,
            ..TV
        };
        let ready = pictures(3_000, 1e6 / 60.0, 30.0);
        let runs = [false, true].map(|evens| play_on(nearer, &ready, 7_500, evens));
        assert!(runs[1].repeats > 1_000);
        let after = |run: &Played| run.delays[1_620..].iter().sum::<u64>() / 1_380;
        let delays = [after(&runs[0]), after(&runs[1])];
        assert!(delays[1] <= delays[0] + 400, "{delays:?} µs");
        // One that took clearly less than the others is believed at once, one that took more not.
        let (mut even, last) = fifty();
        even.shown(last + 20_000, last + 24_000, REFRESH, true);
        assert_eq!(median(even.ways_us), 3_000);
        even.shown(last + 40_000, last + 41_000, REFRESH, true);
        assert_eq!(median(even.ways_us), 1_000);
    }

    #[test]
    fn a_repeat_and_the_picture_behind_it_go_together() {
        let mut even = EvenRefresh::default();
        assert!(even.goes_out(true));
        assert!(even.goes_out(false));
        assert!(!even.goes_out(false));
    }

    #[test]
    fn only_a_repeat_that_was_shown_counts_and_the_whole_wait_counts() {
        let (mut even, last) = fifty();
        even.repeat(last + 4_000);
        even.shown(last + 4_000, last + 12_000, REFRESH, false);
        // Two pictures go out before the first answer.
        even.picture(last + 20_000, Some(FLOOR));
        even.picture(last + 40_000, Some(FLOOR));
        even.shown(last + 20_000, last + 33_000, REFRESH, true);
        assert_eq!((even.waits.with, even.waits.pictures), (100.0, 1));
        even.shown(last + 40_000, last + 43_000, REFRESH, true);
        assert_eq!((even.waits.with, even.waits.pictures), (100.0, 2));
        even.waits.off = true;
        even.repeat(last + 44_000);
        // The repeat was discarded and a pointer present was shown instead.
        even.shown(last + 48_000, last + 52_000, REFRESH, false);
        even.shown(last + 60_000, last + 75_000, REFRESH, true);
        assert_eq!((even.waits.with, even.waits.without), (100.0, 144.0));
        // While they do not come evenly there are no repeats, and nothing is measured.
        even.steady = false;
        even.shown(last + 80_000, last + 95_000, REFRESH, true);
        assert_eq!((even.waits.without, even.waits.pictures), (144.0, 3));
    }

    #[test]
    fn try_both_ways_then_keep_the_winner_until_the_next_trial() {
        for (alone, off) in [(0, true), (1_040, true), (1_060, false), (2_000, false)] {
            let mut waits = Waits::default();
            // Before the first repeat nothing is tried yet.
            (0..200).for_each(|_| waits.add(false, 9_000));
            for n in 0..TRIAL {
                assert!(!waits.off);
                waits.add(n % 2 == 0, 1_000);
            }
            assert!(waits.off);
            // One more was on its way.
            waits.add(true, 9_000);
            for _ in 0..TRIAL {
                if waits.rest > 0 {
                    break;
                }
                waits.add(false, alone);
            }
            assert_eq!(waits.off, off);
            assert_eq!(waits.rest, KEEP);
            for _ in 0..KEEP {
                assert_eq!(waits.off, off);
                waits.add(!off, 8_000);
            }
            assert!(!waits.off && !waits.repeats && waits.pictures == 0);
        }
        // Only long waits end the first half early, and not a few pictures.
        for (count, wait, off) in [
            (19, 9_000, false),
            (20, 2_500, true),
            (20, 2_400, false),
            (TRIAL - 1, 1_000, false),
        ] {
            let mut waits = Waits::default();
            (0..count).for_each(|_| waits.add(true, wait));
            assert_eq!(waits.off, off, "{count} of {wait}");
        }
    }

    #[test]
    fn a_trial_starts_over_a_few_times_at_most() {
        let mut waits = Waits::default();
        for _ in 0..STARTS {
            (0..50).for_each(|_| waits.add(true, 0));
            waits.start_over();
            assert_eq!(waits.pictures, 0);
        }
        (0..50).for_each(|_| waits.add(true, 0));
        waits.start_over();
        assert_eq!(waits.pictures, 50);
        // Until it was seen through: after that any change does.
        (0..TRIAL - 50).for_each(|_| waits.add(true, 0));
        (0..TRIAL - 1).for_each(|_| waits.add(false, 0));
        assert_eq!((waits.starts, waits.rest, waits.off), (STARTS, 0, true));
        waits.add(false, 0);
        assert_eq!((waits.starts, waits.rest, waits.off), (0, KEEP, true));
        waits.start_over();
        assert_eq!((waits.starts, waits.rest, waits.off), (1, 0, false));
    }

    #[test]
    fn another_rate_or_a_pause_starts_the_trial_over() {
        for (way, hz) in [
            (3_000, 120.0),
            (6_000, 120.0),
            (6_000, 144.0),
            (6_000, 240.0),
        ] {
            // 60 fps with no late picture need no repeats. 48 fps after a pause do, even where two more
            // had broken off the first trial.
            let first = pictures(290, 1e6 / 60.0, 1e9);
            let then = pictures_of(7, 3_100, 1e6 / 48.0, 30.0);
            let mut both = Vec::new();
            for part in [&first[..90], &first[..90], &first, &then] {
                let from = both.last().map_or(0, |last| last + 1_000_000);
                both.extend(part.iter().map(|at| from + at));
            }
            let [alone, after] =
                [&then, &both].map(|ready| play_on(Screen::hz(hz), ready, way, true));
            let late = |run: &Played| {
                let last = &run.steps[run.steps.len() - 2_900..];
                last.iter().filter(|s| s.abs_diff(20_833) > 2_000).count()
            };
            let (alone, after) = (late(&alone), late(&after));
            assert!(
                after <= alone + 30,
                "{hz} Hz, {way}: {after}, {alone} alone"
            );
        }
        let (mut even, last) = fifty();
        let trial = |even: &mut EvenRefresh| {
            even.waits.repeats = true;
            (even.waits.starts, even.waits.pictures) = (0, 9);
        };
        // The same rate goes on: 50 fps, then 54.
        trial(&mut even);
        (1..20).for_each(|n| even.picture(last + n * 20_000, Some(FLOOR)));
        let last = last + 19 * 20_000;
        (1..45).for_each(|n| even.picture(last + n * 18_500, Some(FLOOR)));
        assert_eq!(even.waits.pictures, 9);
        // Another one: 60.
        let last = last + 44 * 18_500;
        (1..45).for_each(|n| even.picture(last + n * 16_000, Some(FLOOR)));
        assert_eq!((even.waits.pictures, even.waits.starts), (0, 1));
        // The screen showed nothing for a while.
        let glass = even.glass_us.unwrap();
        for (later, pictures) in [(PAUSE_US, 9), (2 * PAUSE_US + 1, 0)] {
            trial(&mut even);
            even.steady = false;
            even.shown(glass + later - 3_000, glass + later, REFRESH, true);
            assert_eq!(even.waits.pictures, pictures);
        }
    }

    #[test]
    fn a_way_now_shorter_now_not_starts_only_so_many_trials_over() {
        let (mut even, last) = fifty();
        even.waits.repeats = true;
        for n in 0..5 {
            (even.waits.pictures, even.ways_us) = (9, [3_000; WAYS]);
            let at = last + (n + 1) * 40_000;
            even.shown(at, at + 1_400, REFRESH, false);
            assert_eq!(
                even.waits.pictures,
                if n < u64::from(STARTS) { 0 } else { 9 }
            );
            even.waits.repeats = true;
            // Nor does a verdict in between change that.
            even.waits.starts = 0;
        }
        // Until the next trial is due.
        even.waits.rest = 1;
        even.waits.add(true, 0);
        assert_eq!((even.waits.nearer, even.waits.repeats), (0, false));
        // Nor does another rate in between: each has its own count.
        let mut waits = Waits::default();
        let mut over = 0;
        for n in 0..12 {
            (waits.repeats, waits.pictures) = (true, 9);
            if n % 2 == 0 {
                waits.start_over();
            } else {
                waits.is_nearer();
            }
            over += u32::from(waits.pictures == 0);
        }
        assert_eq!(
            (over, waits.starts, waits.nearer),
            (2 * STARTS, STARTS, STARTS)
        );
    }

    #[test]
    fn a_desktop_that_needs_now_more_now_less_time_ends_the_trial_too() {
        for hz in [120.0, 144.0, 240.0] {
            for sways_us in [2_000, 3_500] {
                let screen = Screen {
                    sways_us,
                    ..Screen::hz(hz)
                };
                let runs = runs(screen, 3_500, |seed| {
                    pictures_of(seed, 3_390, 1e6 / 60.0, 30.0)
                });
                // More delay, but less than a millisecond, only buys far evener steps.
                let which = format!("{hz} Hz, {sways_us}");
                let repeats = both(|run| run.repeats as u64, &runs)[1];
                assert!((1..4 * 3_300).contains(&repeats), "{which}: {repeats}");
                let delay = both(Played::mean_delay, &runs);
                let costs = delay[1].saturating_sub(delay[0]) / 4;
                assert!(costs < 1_000, "{which}: {delay:?} µs");
                let [off, far] =
                    [2_000, 4_000].map(|by_us| both(|run| run.uneven(16_667, by_us) as u64, &runs));
                let most = if costs > 100 {
                    off[0] * 2 / 3
                } else {
                    off[0] + 4 * 5
                };
                assert!(off[1] <= most, "{which}: {off:?} off, {costs} µs");
                assert!(far[1] <= far[0], "{which}: {far:?} far off");
            }
        }
    }

    #[test]
    fn the_desktop_may_take_longer_than_a_refresh() {
        let (mut even, last) = fifty();
        let refresh = 6_000;
        for (at, gap, mean) in [(last, 9_000, 9_000), (last + 20_000, 8_200, 8_900)] {
            even.repeat(at + 6_000);
            even.shown(at + 6_000, at + 10_000, refresh, false);
            let ways = even.ways_us;
            even.shown(at + 9_000, at + 10_000 + gap, refresh, true);
            assert_eq!(even.behind_us, mean);
            assert_eq!(even.ways_us, ways);
        }
        even.shown(last + 60_000, last + 63_000, refresh, true);
        assert_eq!(even.behind_us, 8_900);
        even.shown(last + 31_000_000, last + 31_003_000, refresh, true);
        assert_eq!(even.behind_us, 0);
        let (mut even, last) = fifty();
        even.behind_us = 9_000;
        assert_eq!(
            even.due_us(refresh, FLOOR, last + 12_000),
            Some(last + 9_000)
        );
        assert_eq!(even.due_us(refresh, FLOOR, last + 12_001), None);
    }

    #[test]
    fn the_floor_limits_both_the_rhythm_and_the_repeat() {
        let (mut even, last) = fifty();
        assert!(even.rhythm(25_499).is_some());
        assert!(even.rhythm(25_500).is_none());
        let early = last - 8_000;
        assert_eq!(
            even.repeat_us(early, 4_000, FLOOR),
            Some(early + FLOOR - 1_500)
        );
        even.pictures_us = std::array::from_fn(|n| n as u64 * 22_334);
        assert_eq!(even.rhythm(FLOOR), None);
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use super::super::super::drm_vrr::Display;
        use super::super::super::wl_presentation::{GENERATED, HELD, Outcome, Shown};
        use super::*;
        use std::sync::atomic::Ordering;

        fn display(refresh_hz: f64) -> Display {
            Display {
                name: None,
                width: 3840,
                height: 2160,
                refresh_hz,
            }
        }

        #[test]
        fn each_displays_floor_is_read_once() {
            let mut even = EvenRefresh::default();
            let floor = |even: &EvenRefresh| even.floor_us.as_ref().unwrap().1.clone();
            let (go, wait) = std::sync::mpsc::channel::<()>();
            even.learn_floor(display(120.0), move |of| {
                wait.recv().unwrap();
                (of.refresh_hz == 120.0).then_some(40.0)
            });
            // Until it is read, most screens' is taken.
            let first = floor(&even);
            assert_eq!(first.load(Ordering::Relaxed), 20_833);
            go.send(()).unwrap();
            let begun = std::time::Instant::now();
            while first.load(Ordering::Relaxed) == 20_833 && begun.elapsed().as_secs() < 20 {
                std::thread::yield_now();
            }
            assert_eq!(first.load(Ordering::Relaxed), 25_000);
            even.learn_floor(display(120.0), |_| panic!("read already"));
            assert!(std::sync::Arc::ptr_eq(&first, &floor(&even)));
            // Another display says nothing about it, and is not mistaken for the first.
            even.learn_floor(display(144.0), |_| None);
            assert!(!std::sync::Arc::ptr_eq(&first, &floor(&even)));
            assert_eq!(floor(&even).load(Ordering::Relaxed), 20_833);
        }

        #[test]
        fn a_new_display_starts_afresh() {
            let (mut even, last) = fifty();
            even.count = 7;
            even.learn_floor(display(120.0), |_| None);
            assert!(even.due_us(REFRESH, FLOOR, last + 3_200).is_some());
            even.new_display();
            assert!(even.due_us(REFRESH, FLOOR, last + 3_200).is_none());
            assert!(even.floor_us.is_none() && even.ways == 0 && !even.waits.off);
            assert_eq!(even.count, 7);
        }

        #[test]
        fn generated_pictures_say_nothing_and_held_ones_are_not_new() {
            let shown = |frame, at| Shown {
                frame,
                rtp: 0,
                ready_us: 0,
                requested_us: at,
                refresh_ns: 0,
                outcome: Outcome::Presented {
                    to_glass_ns: Some(3_000_000),
                    flags: 0,
                },
            };
            let mut even = EvenRefresh::default();
            even.answered(&shown(GENERATED, 10_000), REFRESH);
            assert_eq!((even.glass_us, even.repeated), (None, false));
            even.answered(&shown(HELD, 20_000), REFRESH);
            assert_eq!((even.glass_us, even.repeated), (Some(23_000), false));
            even.answered(&shown(5, 40_000), REFRESH);
            assert_eq!(even.glass_us, Some(43_000));
            let replaced = Shown {
                outcome: Outcome::Discarded,
                ..shown(6, 60_000)
            };
            even.answered(&replaced, REFRESH);
            assert_eq!(even.glass_us, Some(43_000));
        }
    }
}
