//! Apple TV at 120 Hz: when the TV's mode is switched for a stream, and how its own comes back.
//!
//! tvOS offers its 1080p and 1440p modes at 120 Hz only through an undocumented interface, so
//! `AVDisplayCriteria` (`tv_hdr`) can't ask for them. [`TvMode`] decides from what the TV shows and
//! what the stream wants; `ios_bridge/tv_mode.m` reads and writes the mode. A build without it
//! (`NIGHTJAR_APP_STORE=1`, `build.rs`) streams as if the TV had no such mode.
//!
//! Rules: the mode remembered as the TV's own is read before the app asks for anything. Whatever
//! ends the switch, that mode is written until the TV shows it. A mode somebody else chose
//! meanwhile stays. Where 120 Hz is not confirmed the stream goes on through `AVDisplayCriteria`.

/// An HDMI mode as tvOS names it. `NJTvMode` in `ios_bridge/tv_mode.m`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mode {
    pub width: i32,
    pub height: i32,
    pub millihz: u32,
    /// [`SDR`], [`HDR10`] or the mark of another range.
    pub range: u32,
}

pub const SDR: u32 = 0;
pub const HDR10: u32 = 1;

/// The output a stream asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    pub width: i32,
    pub height: i32,
    /// The stream's rate, 119.88 or 120: the nearer mode is taken where the TV has both.
    pub millihz: u32,
    pub hdr: bool,
}

/// Whether `millihz` is a rate the 120 Hz modes show.
const fn is_120(millihz: u32) -> bool {
    millihz.abs_diff(120_000) < 200
}

/// The 120 Hz output for a stream: the smallest that holds its picture. None at another rate and
/// above 1440p, where the TV has no such mode.
pub fn target(width: i32, height: i32, millihz: u32, hdr: bool) -> Option<Target> {
    let (width, height) = match (width, height) {
        _ if !is_120(millihz) => return None,
        (1..=1920, 1..=1080) => (1920, 1080),
        (1..=2560, 1..=1440) => (2560, 1440),
        _ => return None,
    };
    Some(Target {
        width,
        height,
        millihz,
        hdr,
    })
}

impl Target {
    fn is(self, mode: Mode) -> bool {
        (mode.width, mode.height) == (self.width, self.height)
            && is_120(mode.millihz)
            && mode.range == if self.hdr { HDR10 } else { SDR }
    }

    fn find(self, modes: &[Mode]) -> Option<Mode> {
        modes
            .iter()
            .copied()
            .filter(|&mode| self.is(mode))
            .min_by_key(|mode| mode.millihz.abs_diff(self.millihz))
    }
}

/// What the TV shows and offers.
#[derive(Clone, Copy, Debug, Default)]
pub struct Seen<'a> {
    /// None while no TV answers: unplugged, or its receiver is off.
    pub mode: Option<Mode>,
    pub modes: &'a [Mode],
    /// The TV may be on its way to or in a mode `AVDisplayCriteria` asked for.
    pub criteria: bool,
}

/// Who sets the TV's mode for the stream now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    /// This module. `AVDisplayCriteria` must ask for nothing.
    Ours,
    /// Nobody yet: the TV's own mode is on its way back.
    Wait,
    /// `AVDisplayCriteria`, as without this module.
    Criteria,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Nothing asked for, nothing to bring back.
    Idle,
    Asking {
        since: u64,
    },
    /// The TV showed the mode asked for `since`, and does unless `lost` says since when it does not.
    On {
        since: u64,
        lost: Option<u64>,
    },
    /// The TV's own mode is on its way back.
    Leaving {
        since: u64,
        /// Since when the TV shows a mode neither asked for nor its own.
        other: Option<u64>,
    },
}

/// A switch that is not confirmed this long (ms) goes back.
const GIVE_UP: u64 = 5_000;
/// How long the mode has to stay on before it counts as one this TV can show. A TV that can't may
/// fall back on its own after a moment.
const PROVEN: u64 = 3_000;
/// The least time between two writes of the same mode. A TV may be dark for a second or two.
const WRITE_GAP: u64 = 1_500;
const WRITES: u32 = 4;
/// How often the TV's own mode is still asked for after that, while the TV shows the app's.
const SLOW_GAP: u64 = 30_000;
/// How long another mode has to stay before it counts as chosen by the TV, tvOS or the player.
const OTHER_STAYS: u64 = 1_000;
/// How long the mode has to be gone before a stream asks for it again.
const LOST_STAYS: u64 = 2_000;
/// How often a stream asks again after a confirmed mode was lost.
const AGAIN: u32 = 2;
/// How long a stream waits for the TV's own mode before `AVDisplayCriteria` may ask.
const HOME_WAIT: u64 = 2_000;

#[derive(Clone, Debug)]
pub struct TvMode {
    phase: Phase,
    /// The TV's own mode, read before the app asked for any.
    home: Option<Mode>,
    asked: Mode,
    /// The TV can show `asked` ([`PROVEN`]), so any third mode is somebody else's.
    proven: bool,
    writes: u32,
    wrote_at: u64,
    again: u32,
    /// What this stream asked for in vain.
    refused: Option<Target>,
}

impl TvMode {
    pub const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            home: None,
            asked: Mode {
                width: 0,
                height: 0,
                millihz: 0,
                range: SDR,
            },
            proven: false,
            writes: 0,
            wrote_at: 0,
            again: 0,
            refused: None,
        }
    }

    /// The app ended while the TV was switched: takes the mode back if the TV still shows it.
    pub fn recovered(home: Mode, asked: Mode, now: u64) -> Self {
        Self {
            phase: Phase::Leaving {
                since: now,
                other: None,
            },
            home: Some(home),
            asked,
            proven: true,
            ..Self::new()
        }
    }

    /// The TV's own mode and the one asked for, while the first is owed to the TV.
    pub fn owed(&self) -> Option<(Mode, Mode)> {
        match self.phase {
            Phase::Idle => None,
            _ => self.home.map(|home| (home, self.asked)),
        }
    }

    /// The confirmed mode, which the picture is paced for.
    pub fn shown(&self) -> Option<Mode> {
        matches!(self.phase, Phase::On { lost: None, .. }).then_some(self.asked)
    }

    /// Whether an HDR10 mode is asked for or on, so the renderer needs no `AVDisplayCriteria`.
    pub fn holds_hdr(&self) -> bool {
        matches!(self.phase, Phase::Asking { .. } | Phase::On { .. }) && self.asked.range == HDR10
    }

    /// `AVDisplayCriteria` is about to ask for a mode. `settled`: it asked for none for a while, so
    /// `mode` is the TV's own.
    pub fn before_criteria(&mut self, mode: Option<Mode>, settled: bool) {
        if self.phase == Phase::Idle && mode.is_some() && (settled || self.home.is_none()) {
            self.home = mode;
        }
    }

    /// One look at the TV for a stream that wants `want`, or for none. Returns who sets the mode,
    /// and the mode to write now.
    pub fn follow(&mut self, want: Option<Target>, seen: Seen, now: u64) -> (Turn, Option<Mode>) {
        if self.refused.is_some() && self.refused != want {
            self.refused = None;
        }
        let want = want.filter(|_| self.refused.is_none());
        let running = matches!(self.phase, Phase::Asking { .. } | Phase::On { .. });
        let mode = want.and_then(|want| {
            // An unplugged TV offers nothing: the mode asked for stays the one wanted.
            (running && want.is(self.asked))
                .then_some(self.asked)
                .or_else(|| want.find(seen.modes))
        });
        let (Some(want), Some(mode)) = (want, mode) else {
            return self.leave(seen, now);
        };
        if !running || mode != self.asked {
            let Some(current) = seen.mode else {
                return self.leave(seen, now);
            };
            if self.phase == Phase::Idle {
                self.before_criteria(Some(current), !seen.criteria);
                self.again = 0;
            } else if !running && self.proven && !seen.criteria && !self.ours(current) {
                // Chosen by the player or the TV while its own mode was still on its way back.
                self.home = Some(current);
            }
            return self.ask(mode, current, now);
        }
        match (&mut self.phase, seen.mode) {
            (Phase::On { since, lost }, Some(current)) if current == mode => {
                if lost.take().is_some() {
                    *since = now;
                }
                self.proven |= now.saturating_sub(*since) >= PROVEN;
                (Turn::Ours, None)
            }
            (phase, Some(current)) if current == mode => {
                *phase = Phase::On {
                    since: now,
                    lost: None,
                };
                (Turn::Ours, None)
            }
            (Phase::Asking { since }, current) => {
                if now.saturating_sub(*since) >= GIVE_UP {
                    self.refused = Some(want);
                    return self.leave(seen, now);
                }
                let write = current.is_some() && self.may_write(now);
                (Turn::Ours, write.then(|| self.write(mode, now)))
            }
            // Unplugged: whatever comes back gets the whole time to settle.
            (Phase::On { lost, .. }, None) => {
                *lost = Some(now);
                (Turn::Ours, None)
            }
            (Phase::On { lost, .. }, Some(current)) => {
                if now.saturating_sub(*lost.get_or_insert(now)) < LOST_STAYS {
                    return (Turn::Ours, None);
                }
                if self.again < AGAIN && seen.modes.contains(&mode) {
                    self.again += 1;
                    let proven = self.proven;
                    let answer = self.ask(mode, current, now);
                    self.proven = proven;
                    return answer;
                }
                self.refused = Some(want);
                self.leave(seen, now)
            }
            (Phase::Idle | Phase::Leaving { .. }, _) => unreachable!("not running"),
        }
    }

    /// The app leaves the front, where tvOS and the player own the TV. The app may be stopped at any
    /// time from here on, so the mode goes back at once.
    pub fn background(&mut self, seen: Seen, now: u64) -> Option<Mode> {
        if matches!(self.phase, Phase::Leaving { .. }) {
            self.writes = 0;
        }
        self.leave(
            Seen {
                criteria: false,
                ..seen
            },
            now,
        )
        .1
    }

    /// The app is back in front. Whatever the TV shows but the mode asked for was chosen meanwhile.
    pub fn foreground(&mut self) {
        if matches!(self.phase, Phase::Leaving { .. }) {
            self.proven = true;
        }
    }

    fn ask(&mut self, mode: Mode, current: Mode, now: u64) -> (Turn, Option<Mode>) {
        self.asked = mode;
        self.writes = 0;
        // The TV shows it already: nothing to switch, and its own mode to go back to stays known.
        self.proven = current == mode;
        if self.proven {
            self.phase = Phase::On {
                since: now,
                lost: None,
            };
            return (Turn::Ours, None);
        }
        self.phase = Phase::Asking { since: now };
        (Turn::Ours, Some(self.write(mode, now)))
    }

    /// Whether the app put the TV in `mode`: the one asked for last, or an earlier one of the same
    /// stream. tvOS itself offers nobody 120 Hz.
    fn ours(&self, mode: Mode) -> bool {
        mode == self.asked || is_120(mode.millihz)
    }

    fn may_write(&self, now: u64) -> bool {
        self.writes == 0 || self.writes < WRITES && now.saturating_sub(self.wrote_at) >= WRITE_GAP
    }

    fn write(&mut self, mode: Mode, now: u64) -> Mode {
        self.writes += 1;
        self.wrote_at = now;
        mode
    }

    fn leave(&mut self, seen: Seen, now: u64) -> (Turn, Option<Mode>) {
        let (Some(home), false) = (self.home, self.phase == Phase::Idle) else {
            self.phase = Phase::Idle;
            return (Turn::Criteria, None);
        };
        if !matches!(self.phase, Phase::Leaving { .. }) {
            self.phase = Phase::Leaving {
                since: now,
                other: None,
            };
            self.writes = 0;
        }
        let Phase::Leaving { since, other } = &mut self.phase else {
            unreachable!("set above");
        };
        if seen.criteria {
            // The stream's own request has the TV now. Look again when it is released.
            return (Turn::Criteria, None);
        }
        let turn = if now.saturating_sub(*since) >= HOME_WAIT {
            Turn::Criteria
        } else {
            Turn::Wait
        };
        let Some(current) = seen.mode else {
            // Nobody there to write to. The TV that comes back gets every try.
            *other = None;
            self.writes = 0;
            return (turn, None);
        };
        if current == home {
            self.phase = Phase::Idle;
            return (Turn::Criteria, None);
        }
        let ours = self.ours(current);
        let Phase::Leaving { other, .. } = &mut self.phase else {
            unreachable!("set above");
        };
        if !ours {
            let stays = now.saturating_sub(*other.get_or_insert(now)) >= OTHER_STAYS;
            // Never proven: the TV may have fallen back on its own after the request, so its mode
            // still goes back. A TV that refuses even that keeps what it shows.
            if stays && (self.proven || self.writes >= WRITES) {
                self.phase = Phase::Idle;
                return (Turn::Criteria, None);
            }
            if self.proven {
                return (turn, None);
            }
        } else {
            *other = None;
        }
        let write = self.may_write(now) || ours && now.saturating_sub(self.wrote_at) >= SLOW_GAP;
        (turn, write.then(|| self.write(home, now)))
    }
}

/// The app's one [`TvMode`], its looks at the TV and what they tell the rest of the app. Everything
/// here runs on the main thread; the lock is never held while tvOS is asked to switch.
#[cfg(target_os = "tvos")]
mod app {
    use super::*;
    use crate::stream::Display;
    use std::sync::{Mutex, MutexGuard, PoisonError};
    use std::time::Instant;

    /// How long after `AVDisplayCriteria` was released the TV may still be on its way back.
    const CRITERIA_SETTLE: u64 = 3_000;

    struct Tv {
        model: TvMode,
        opened: Option<Instant>,
        /// The last look at the TV: when, for what, and whose turn it was.
        looked: Option<(u64, Option<Target>, Turn)>,
        mode: Option<Mode>,
        modes: Vec<Mode>,
        criteria: bool,
        criteria_left: Option<u64>,
        /// The app is not in front.
        away: bool,
        /// The app's picture size while the TV is in its own mode.
        native: Option<(u32, u32)>,
        shown: Option<Mode>,
        changed: bool,
        owed: Option<(Mode, Mode)>,
    }

    static TV: Mutex<Tv> = Mutex::new(Tv {
        model: TvMode::new(),
        opened: None,
        looked: None,
        mode: None,
        modes: Vec::new(),
        criteria: false,
        criteria_left: None,
        away: false,
        native: None,
        shown: None,
        changed: false,
        owed: None,
    });

    fn tv() -> MutexGuard<'static, Tv> {
        let mut tv = TV.lock().unwrap_or_else(PoisonError::into_inner);
        if tv.opened.is_none() {
            tv.opened = Some(Instant::now());
            if let Some((home, asked)) = output::kept() {
                tv.model = TvMode::recovered(home, asked, 0);
                tv.owed = Some((home, asked));
            }
        }
        tv
    }

    impl Tv {
        fn now(&self) -> u64 {
            self.opened.map_or(0, |at| at.elapsed().as_millis() as u64)
        }

        fn look(&mut self) {
            self.mode = output::read(&mut self.modes);
        }

        fn criteria_hold(&self, now: u64) -> bool {
            self.criteria
                || self
                    .criteria_left
                    .is_some_and(|at| now.saturating_sub(at) < CRITERIA_SETTLE)
        }

        /// Lets the model take one step, and keeps what an app that ends now has to put right.
        fn step(
            &mut self,
            act: impl FnOnce(&mut TvMode, Seen, u64) -> (Turn, Option<Mode>),
        ) -> (Turn, Option<Mode>) {
            let now = self.now();
            self.look();
            let seen = Seen {
                mode: self.mode,
                modes: &self.modes,
                criteria: self.criteria_hold(now),
            };
            let (turn, write) = act(&mut self.model, seen, now);
            let owed = self.model.owed();
            if owed != self.owed {
                self.owed = owed;
                output::keep(owed);
            }
            let shown = self.model.shown();
            if shown != self.shown {
                match shown {
                    Some(mode) => eprintln!("nightjar: the TV shows {mode:?}"),
                    None => eprintln!("nightjar: the TV left 120 Hz, it shows {:?}", self.mode),
                }
                self.shown = shown;
                self.changed = true;
                output::link_rate(shown);
            }
            if let Some(mode) = write {
                eprintln!(
                    "nightjar: asking the TV for {mode:?}, it shows {:?}",
                    self.mode
                );
            }
            (turn, write)
        }
    }

    /// Says who sets the TV's mode for a stream that wants `want`, or for none, and switches it.
    /// `release` takes the `AVDisplayCriteria` back first. Cheap to call at every turn of the loop.
    pub(in crate::sdl) fn follow(want: Option<Target>, release: impl FnOnce()) -> Turn {
        let (turn, write) = {
            let mut tv = tv();
            let want = want.filter(|_| !tv.away);
            if want.is_none() && tv.owed.is_none() {
                tv.looked = None;
                return Turn::Criteria;
            }
            let now = tv.now();
            let gap = match (tv.owed, tv.shown) {
                (None, _) => 1_000,
                (_, Some(_)) => 500,
                _ => 100,
            };
            if let Some((at, wanted, turn)) = tv.looked
                && wanted == want
                && now.saturating_sub(at) < gap
            {
                return turn;
            }
            let (turn, write) = tv.step(|model, seen, now| model.follow(want, seen, now));
            tv.looked = Some((now, want, turn));
            (turn, write)
        };
        if turn == Turn::Ours {
            release();
        }
        if let Some(mode) = write {
            output::write(mode);
            // Our own request replaces what the criteria left behind.
            tv().criteria_left = None;
        }
        turn
    }

    /// `AVDisplayCriteria` is about to ask for a mode, having asked for none.
    pub(in crate::sdl) fn before_criteria() {
        let mut tv = tv();
        tv.look();
        let (mode, settled) = (tv.mode, !tv.criteria_hold(tv.now()));
        tv.model.before_criteria(mode, settled);
    }

    /// `AVDisplayCriteria` asks for a mode now, or for none.
    pub(in crate::sdl) fn criteria(on: bool) {
        let mut tv = tv();
        tv.criteria_left = (!on).then(|| tv.now());
        tv.criteria = on;
    }

    pub(in crate::sdl) fn holds_hdr() -> bool {
        tv().model.holds_hdr()
    }

    /// The app left the front or ends: the TV's own mode comes back now.
    pub fn leave_tv_mode() {
        let write = {
            let mut tv = tv();
            tv.away = true;
            tv.looked = None;
            if tv.owed.is_none() {
                return;
            }
            tv.step(|model, seen, now| (Turn::Wait, model.background(seen, now)))
                .1
        };
        if let Some(mode) = write {
            output::write(mode);
        }
        output::finish_in_background(background_step);
    }

    /// Looks after the mode's return for the moments tvOS leaves an app in the background. False
    /// once there is nothing left to do.
    extern "C" fn background_step() -> bool {
        let write = {
            let mut tv = tv();
            if !tv.away || tv.owed.is_none() {
                return false;
            }
            tv.step(|model, seen, now| {
                let seen = Seen {
                    criteria: false,
                    ..seen
                };
                model.follow(None, seen, now)
            })
            .1
        };
        if let Some(mode) = write {
            output::write(mode);
        }
        true
    }

    /// The app is back in front.
    pub fn return_to_tv_mode() {
        let mut tv = tv();
        if std::mem::take(&mut tv.away) {
            tv.model.foreground();
        }
    }

    /// `display`, read from the window, as streams and settings use it: at the size the app has in
    /// the TV's own mode, so a share of the screen's resolution stays the same share while the TV
    /// is switched, and at the rate the TV really shows.
    pub fn tv_display(display: Display) -> Display {
        let mut tv = tv();
        if tv.owed.is_none() {
            tv.native = Some((display.width, display.height));
            return display;
        }
        let (width, height) = tv.native.unwrap_or((display.width, display.height));
        let mut display = Display {
            width,
            height,
            ..display
        };
        if let Some(mode) = tv.shown {
            display.refresh_hz = mode.millihz as f32 / 1000.0;
            display.refresh_reported = true;
        }
        display
    }

    /// The mode seen last, while the app has a hand in it: width, height and Hz.
    pub fn tv_output() -> Option<(i32, i32, f32)> {
        let tv = tv();
        tv.mode
            .filter(|_| tv.owed.is_some())
            .map(|mode| (mode.width, mode.height, mode.millihz as f32 / 1000.0))
    }

    /// Whether 120 Hz came on or went since the last call.
    pub fn take_tv_output_change() -> bool {
        std::mem::take(&mut tv().changed)
    }

    /// Whether the connected TV has the 120 Hz mode for each of
    /// `nightjar_policy::presets::TvPreset::ALL`.
    pub fn tv_120_presets() -> [bool; 2] {
        let mut tv = tv();
        tv.look();
        nightjar_policy::presets::TvPreset::ALL.map(|preset| {
            let (width, height) = preset.size();
            target(width as i32, height as i32, preset.fps() * 1000, false)
                .and_then(|target| target.find(&tv.modes))
                .is_some()
        })
    }

    /// The TV itself. Without the undocumented interface it offers no modes, so nothing is switched.
    mod output {
        use super::Mode;

        unsafe extern "C" {
            fn nj_display_link_tv_rate(hz: f32);
        }

        /// The rate the display link runs at; none gives it back to the system.
        pub(super) fn link_rate(shown: Option<Mode>) {
            let hz = shown.map_or(0.0, |mode| mode.millihz as f32 / 1000.0);
            // SAFETY: stores a number.
            unsafe { nj_display_link_tv_rate(hz) };
        }

        #[cfg(tv_120hz)]
        pub(super) use with_modes::*;
        #[cfg(not(tv_120hz))]
        pub(super) use without_modes::*;

        #[cfg(tv_120hz)]
        mod with_modes {
            use super::Mode;

            unsafe extern "C" {
                fn nj_tv_modes(current: *mut Mode, modes: *mut Mode, most: usize) -> isize;
                fn nj_tv_set_mode(mode: *const Mode) -> bool;
                fn nj_tv_keep(home: *const Mode, asked: *const Mode);
                fn nj_tv_kept(home: *mut Mode, asked: *mut Mode) -> bool;
                fn nj_tv_finish_in_background(step: extern "C" fn() -> bool);
            }

            /// The mode the TV shows; `modes` gets those it offers.
            pub(in super::super) fn read(modes: &mut Vec<Mode>) -> Option<Mode> {
                const MOST: usize = 256;
                let mut current = Mode::default();
                modes.resize(MOST, Mode::default());
                // SAFETY: room for one mode and for MOST modes, on the main thread.
                let count = unsafe { nj_tv_modes(&mut current, modes.as_mut_ptr(), MOST) };
                modes.truncate(usize::try_from(count).unwrap_or(0));
                (count >= 0).then_some(current)
            }

            pub(in super::super) fn write(mode: Mode) {
                // SAFETY: a live mode, on the main thread.
                if !unsafe { nj_tv_set_mode(&mode) } {
                    eprintln!("nightjar: tvOS did not take {mode:?}");
                }
            }

            /// Survives the app: the next start puts the TV right if this one can't.
            pub(in super::super) fn keep(owed: Option<(Mode, Mode)>) {
                let (home, asked) = owed
                    .as_ref()
                    .map_or((std::ptr::null(), std::ptr::null()), |(home, asked)| {
                        (std::ptr::from_ref(home), std::ptr::from_ref(asked))
                    });
                // SAFETY: two live modes or two nulls, on the main thread.
                unsafe { nj_tv_keep(home, asked) };
            }

            pub(in super::super) fn kept() -> Option<(Mode, Mode)> {
                let (mut home, mut asked) = (Mode::default(), Mode::default());
                // SAFETY: room for both modes.
                unsafe { nj_tv_kept(&mut home, &mut asked) }.then_some((home, asked))
            }

            pub(in super::super) fn finish_in_background(step: extern "C" fn() -> bool) {
                // SAFETY: `step` is called on the main thread only.
                unsafe { nj_tv_finish_in_background(step) };
            }
        }

        #[cfg(not(tv_120hz))]
        mod without_modes {
            use super::Mode;

            pub(in super::super) fn read(modes: &mut Vec<Mode>) -> Option<Mode> {
                modes.clear();
                None
            }

            pub(in super::super) fn write(_: Mode) {}

            pub(in super::super) fn keep(_: Option<(Mode, Mode)>) {}

            pub(in super::super) fn kept() -> Option<(Mode, Mode)> {
                None
            }

            pub(in super::super) fn finish_in_background(_: extern "C" fn() -> bool) {}
        }
    }
}

#[cfg(target_os = "tvos")]
pub(super) use app::{before_criteria, criteria, follow, holds_hdr};
#[cfg(target_os = "tvos")]
pub use app::{
    leave_tv_mode, return_to_tv_mode, take_tv_output_change, tv_120_presets, tv_display, tv_output,
};

#[cfg(test)]
mod tests {
    use super::*;

    const fn mode(width: i32, height: i32, millihz: u32, range: u32) -> Mode {
        Mode {
            width,
            height,
            millihz,
            range,
        }
    }
    const HOME: Mode = mode(3840, 2160, 60_000, SDR);
    const HOME_HDR: Mode = mode(3840, 2160, 60_000, HDR10);
    const FHD: Mode = mode(1920, 1080, 120_000, SDR);
    const FHD_NTSC: Mode = mode(1920, 1080, 119_880, SDR);
    const FHD_HDR: Mode = mode(1920, 1080, 120_000, HDR10);
    const QHD: Mode = mode(2560, 1440, 120_000, SDR);
    const SLOW: Mode = mode(1920, 1080, 60_000, SDR);
    const PAL: Mode = mode(3840, 2160, 50_000, SDR);
    const ALL: [Mode; 8] = [HOME, HOME_HDR, FHD, FHD_NTSC, FHD_HDR, QHD, SLOW, PAL];

    /// A TV with its receiver, and the app's loop looking at it every 100 ms.
    struct Rig {
        model: TvMode,
        now: u64,
        tv: Option<Mode>,
        modes: Vec<Mode>,
        /// Modes the TV falls back from after a moment.
        fails: Option<Mode>,
        falls_back_to: Mode,
        failing_since: Option<u64>,
        /// Requests that get lost.
        lose: u32,
        criteria: bool,
        writes: Vec<Mode>,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                model: TvMode::new(),
                now: 0,
                tv: Some(HOME),
                modes: ALL.to_vec(),
                fails: None,
                falls_back_to: HOME,
                failing_since: None,
                lose: 0,
                criteria: false,
                writes: Vec::new(),
            }
        }

        fn write(&mut self, write: Option<Mode>) {
            let Some(mode) = write else { return };
            assert!(
                !self.criteria,
                "wrote {mode:?} against the stream's own request"
            );
            self.writes.push(mode);
            if self.lose > 0 {
                self.lose -= 1;
            } else if self.tv.is_some() && self.modes.contains(&mode) {
                self.tv = Some(mode);
                self.failing_since = (self.fails == Some(mode)).then_some(self.now);
            }
        }

        fn turn(&mut self, want: Option<Target>) -> Turn {
            if self.failing_since.is_some_and(|at| self.now - at >= 800) {
                self.failing_since = None;
                self.tv = Some(self.falls_back_to);
            }
            let modes = if self.tv.is_some() {
                self.modes.clone()
            } else {
                Vec::new()
            };
            let seen = Seen {
                mode: self.tv,
                modes: &modes,
                criteria: self.criteria,
            };
            let (turn, write) = self.model.follow(want, seen, self.now);
            if turn == Turn::Ours {
                self.criteria = false;
            }
            self.write(write);
            self.now += 100;
            turn
        }

        fn run(&mut self, want: Option<Target>, ms: u64) -> Turn {
            (0..ms / 100).fold(Turn::Wait, |_, _| self.turn(want))
        }

        fn background(&mut self) {
            self.criteria = false;
            let modes = self.modes.clone();
            let seen = Seen {
                mode: self.tv,
                modes: &modes,
                criteria: false,
            };
            let write = self.model.background(seen, self.now);
            self.write(write);
        }
    }

    fn want(width: i32, height: i32) -> Option<Target> {
        target(width, height, 120_000, false)
    }

    #[test]
    fn only_a_120_fps_stream_up_to_1440p_asks() {
        for (width, height, rate, output) in [
            (960, 540, 120_000, Some((1920, 1080))),
            (1280, 720, 119_880, Some((1920, 1080))),
            (1920, 1080, 120_000, Some((1920, 1080))),
            (2560, 1080, 120_000, Some((2560, 1440))),
            (2560, 1440, 119_880, Some((2560, 1440))),
            (3840, 2160, 120_000, None),
            (1920, 1080, 60_000, None),
            (2560, 1440, 90_000, None),
            (0, 0, 120_000, None),
        ] {
            let asks = target(width, height, rate, false).map(|t| (t.width, t.height));
            assert_eq!(asks, output, "{width}x{height} at {rate}");
        }
        assert_eq!(
            target(1920, 1080, 120_000, false).unwrap().find(&ALL),
            Some(FHD)
        );
        assert_eq!(
            target(1920, 1080, 119_880, false).unwrap().find(&ALL),
            Some(FHD_NTSC)
        );
        assert_eq!(
            target(1920, 1080, 120_000, true).unwrap().find(&ALL),
            Some(FHD_HDR)
        );
        assert_eq!(target(2560, 1440, 120_000, true).unwrap().find(&ALL), None);
    }

    #[test]
    fn a_stream_gets_120_hz_and_the_tvs_own_mode_comes_back() {
        let mut rig = Rig::new();
        assert_eq!(rig.turn(want(1920, 1080)), Turn::Ours);
        assert_eq!(rig.model.owed(), Some((HOME, FHD)));
        assert_eq!(rig.run(want(1920, 1080), 10_000), Turn::Ours);
        assert_eq!(rig.model.shown(), Some(FHD));
        rig.run(None, 1_000);
        assert_eq!(
            (rig.tv, rig.model.owed(), rig.model.shown()),
            (Some(HOME), None, None)
        );
        assert_eq!(rig.writes, [FHD, HOME], "one switch there and one back");
    }

    #[test]
    fn a_tv_without_the_mode_is_left_to_the_criteria() {
        let mut rig = Rig::new();
        rig.modes = vec![HOME, HOME_HDR, SLOW, PAL, FHD];
        assert_eq!(rig.run(want(2560, 1440), 10_000), Turn::Criteria);
        assert_eq!(
            rig.run(target(1920, 1080, 120_000, true), 10_000),
            Turn::Criteria
        );
        // As in a build without the interface.
        rig.modes.clear();
        assert_eq!(rig.run(want(1920, 1080), 10_000), Turn::Criteria);
        assert!(rig.writes.is_empty() && rig.model.owed().is_none());
    }

    #[test]
    fn a_switch_that_is_not_confirmed_hands_over_to_the_criteria() {
        // The request does nothing.
        let mut rig = Rig::new();
        rig.lose = 100;
        rig.run(want(1920, 1080), 4_900);
        assert_eq!(rig.run(want(1920, 1080), 1_000), Turn::Criteria);
        assert!(rig.model.shown().is_none() && rig.model.owed().is_none());
        assert!(rig.writes.len() <= WRITES as usize);
        let tries = rig.writes.len();
        rig.run(want(1920, 1080), 60_000);
        assert_eq!(rig.writes.len(), tries, "one stream asks once");
        // The next stream may try again.
        rig.lose = 0;
        rig.turn(None);
        rig.run(want(1920, 1080), 1_000);
        assert_eq!(rig.model.shown(), Some(FHD));

        // The TV can't show it and falls back, to its own mode or to a safe one of its own.
        for falls_back_to in [HOME, SLOW] {
            let mut rig = Rig::new();
            rig.fails = Some(FHD);
            rig.falls_back_to = falls_back_to;
            assert_eq!(rig.run(want(1920, 1080), 30_000), Turn::Criteria);
            assert_eq!(rig.tv, Some(HOME), "after {falls_back_to:?}");
            assert!(rig.model.shown().is_none() && rig.model.owed().is_none());
        }
    }

    #[test]
    fn the_criteria_are_not_fought_after_a_120_hz_stream() {
        // A 4K HDR stream right after: the criteria wait for the TV's own mode, then have the TV.
        let mut rig = Rig::new();
        rig.run(want(1920, 1080), 5_000);
        rig.lose = 1;
        assert_eq!(rig.turn(None), Turn::Wait);
        assert_eq!(rig.run(None, 3_000), Turn::Criteria);
        rig.criteria = true;
        rig.tv = Some(HOME_HDR);
        let writes = rig.writes.len();
        assert_eq!(rig.run(None, 20_000), Turn::Criteria);
        assert_eq!((rig.writes.len(), rig.tv), (writes, Some(HOME_HDR)));

        // The criteria came before the TV was back: they hold it, and it is looked after later.
        let mut rig = Rig::new();
        rig.run(want(1920, 1080), 5_000);
        rig.lose = 2;
        rig.turn(None);
        rig.criteria = true;
        assert_eq!(rig.run(None, 20_000), Turn::Criteria);
        assert_eq!(rig.model.owed(), Some((HOME, FHD)));
        rig.criteria = false;
        rig.run(None, 5_000);
        assert_eq!((rig.tv, rig.model.owed()), (Some(HOME), None));
    }

    #[test]
    fn the_mode_to_go_back_to_is_read_before_the_criteria_ask() {
        let mut rig = Rig::new();
        rig.model.before_criteria(rig.tv, true);
        // Match Content took the TV to HDR for the renderer, then the stream asks for 120 Hz.
        rig.criteria = true;
        rig.tv = Some(HOME_HDR);
        rig.run(target(1920, 1080, 120_000, true), 5_000);
        assert_eq!(rig.model.owed(), Some((HOME, FHD_HDR)));
        assert!(rig.model.holds_hdr());
        rig.run(None, 1_000);
        assert_eq!(rig.tv, Some(HOME));
        // Read again for a later stream, but not while the TV may still be on its way.
        rig.model.before_criteria(Some(HOME_HDR), false);
        rig.criteria = true;
        rig.turn(want(1920, 1080));
        assert_eq!(rig.model.owed(), Some((HOME, FHD)));
        rig.run(None, 1_000);
        rig.model.before_criteria(Some(PAL), true);
        rig.tv = Some(PAL);
        rig.turn(want(1920, 1080));
        assert_eq!(rig.model.owed(), Some((PAL, FHD)));
    }

    #[test]
    fn a_second_stream_keeps_the_tvs_own_mode_in_mind() {
        let mut rig = Rig::new();
        rig.run(want(1920, 1080), 5_000);
        rig.lose = 1;
        rig.turn(None);
        assert_eq!(rig.tv, Some(FHD), "the way back got lost");
        assert_eq!(rig.run(want(2560, 1440), 5_000), Turn::Ours);
        assert_eq!(
            (rig.model.shown(), rig.model.owed()),
            (Some(QHD), Some((HOME, QHD)))
        );
        rig.run(want(1920, 1080), 5_000);
        assert_eq!(
            rig.model.owed(),
            Some((HOME, FHD)),
            "another size in the same stream"
        );
        rig.run(None, 1_000);
        assert_eq!(rig.tv, Some(HOME));
    }

    #[test]
    fn a_lost_change_of_size_still_ends_in_the_tvs_own_mode() {
        let mut rig = Rig::new();
        rig.run(want(1920, 1080), 5_000);
        rig.lose = 1;
        rig.turn(want(2560, 1440));
        rig.background();
        rig.model.foreground();
        rig.run(None, 5_000);
        assert_eq!((rig.tv, rig.model.owed()), (Some(HOME), None));

        // Requests that get lost all the way: it keeps asking, now and then.
        rig.run(want(1920, 1080), 5_000);
        rig.lose = 5;
        rig.run(None, 30_000);
        assert_eq!(rig.tv, Some(FHD));
        rig.run(None, 120_000);
        assert_eq!((rig.tv, rig.model.owed()), (Some(HOME), None));
    }

    #[test]
    fn an_unplugged_tv_gets_the_mode_again_and_its_own_afterwards() {
        let mut rig = Rig::new();
        rig.run(want(1920, 1080), 5_000);
        rig.tv = None;
        rig.turn(want(1920, 1080));
        assert_eq!(
            rig.model.shown(),
            None,
            "paced for what the TV really shows"
        );
        assert_eq!(rig.run(want(1920, 1080), 60_000), Turn::Ours);
        rig.tv = Some(SLOW);
        rig.run(want(1920, 1080), 5_000);
        assert_eq!(rig.model.shown(), Some(FHD));
        // Off when the stream ends, back much later in the stream's mode.
        rig.tv = None;
        rig.run(None, 600_000);
        assert_eq!(rig.model.owed(), Some((HOME, FHD)));
        rig.tv = Some(FHD);
        rig.run(None, 2_000);
        assert_eq!((rig.tv, rig.model.owed()), (Some(HOME), None));
    }

    #[test]
    fn a_mode_somebody_else_chose_stays() {
        // The TV loses the mode again and again: the stream stops asking.
        let mut rig = Rig::new();
        for _ in 0..10 {
            rig.run(want(1920, 1080), 4_000);
            rig.tv = Some(SLOW);
        }
        assert_eq!(rig.run(want(1920, 1080), 5_000), Turn::Criteria);
        assert_eq!((rig.tv, rig.model.owed()), (Some(SLOW), None));
        assert_eq!(rig.writes.len(), 1 + AGAIN as usize);

        // The player picks one in tvOS's settings while the app is in the background, before the
        // way back was seen to work.
        for shown_for in [200, 5_000] {
            let mut rig = Rig::new();
            rig.run(want(1920, 1080), shown_for);
            rig.lose = 1;
            rig.background();
            rig.tv = Some(PAL);
            rig.now += 60_000;
            rig.model.foreground();
            let writes = rig.writes.len();
            rig.run(None, 5_000);
            assert_eq!(
                (rig.tv, rig.writes.len()),
                (Some(PAL), writes),
                "{shown_for}"
            );
        }
    }

    #[test]
    fn leaving_the_app_or_its_end_takes_the_mode_back() {
        let mut rig = Rig::new();
        rig.run(want(1920, 1080), 5_000);
        rig.background();
        assert_eq!(rig.tv, Some(HOME), "at once: the app may be stopped now");
        rig.run(None, 500);
        assert_eq!(rig.model.owed(), None);

        // It ended while the TV was switched. The next start finds that out.
        for (tv, writes) in [(FHD, vec![HOME]), (HOME, vec![]), (PAL, vec![])] {
            let mut rig = Rig::new();
            rig.model = TvMode::recovered(HOME, FHD, 0);
            rig.tv = Some(tv);
            rig.run(None, 5_000);
            assert_eq!(
                (rig.model.owed(), rig.writes),
                (None, writes),
                "from {tv:?}"
            );
        }
    }

    /// Every order of events a random walk finds: streams of all kinds starting, changing and ending,
    /// lost requests, a TV that fails, the cable, the background and tvOS's settings. Whatever came
    /// before, a TV left alone with the launcher ends in its own mode or in one chosen since.
    #[test]
    fn no_order_of_events_leaves_the_tv_switched() {
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut roll = |sides: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % sides
        };
        for walk in 0..3_000 {
            let mut rig = Rig::new();
            // What the TV is to end in: the player's mode, or whatever a TV plugged in anew shows.
            let mut own = HOME;
            let mut others_chose = false;
            let mut log = Vec::new();
            for _ in 0..roll(14) + 1 {
                let event = roll(9);
                let time = roll(80) * 100;
                log.push((event, time));
                match event {
                    0..=2 => {
                        let stream = [
                            want(1920, 1080),
                            want(2560, 1440),
                            target(960, 540, 120_000, true),
                        ][event as usize];
                        if rig.tv.is_some() && !rig.criteria {
                            rig.model
                                .before_criteria(rig.tv, rig.model.owed().is_none());
                        }
                        rig.run(stream, time);
                    }
                    3 => {
                        rig.run(None, time);
                    }
                    4 => rig.lose = roll(3) as u32,
                    5 => rig.fails = [None, Some(FHD), Some(QHD)][roll(3) as usize],
                    6 => {
                        // Off for a while. It comes back as it was or in a mode of tvOS's choice.
                        let before = rig.tv;
                        rig.failing_since = None;
                        rig.tv = None;
                        rig.run([None, want(1920, 1080)][roll(2) as usize], time);
                        rig.tv = before;
                        if roll(2) == 0 {
                            rig.tv = Some(SLOW);
                            others_chose = true;
                        }
                    }
                    7 => {
                        rig.failing_since = None;
                        rig.background();
                        rig.run(None, time.min(4_000));
                        if roll(2) == 0 {
                            rig.tv = Some(PAL);
                            own = PAL;
                            rig.falls_back_to = PAL;
                        }
                        rig.model.foreground();
                    }
                    _ => {
                        // A stream the criteria match.
                        if rig.run(None, 2_500) == Turn::Criteria && rig.tv.is_some() {
                            let before = rig.tv;
                            rig.model.before_criteria(rig.tv, true);
                            rig.failing_since = None;
                            rig.criteria = true;
                            rig.tv = Some(HOME_HDR);
                            rig.run(None, time);
                            rig.criteria = false;
                            rig.tv = before;
                        }
                    }
                }
            }
            rig.lose = 0;
            rig.fails = None;
            let writes = rig.writes.len();
            rig.run(None, 40_000);
            let ends_in = rig.tv.expect("plugged in");
            assert!(
                ends_in == own || others_chose && [SLOW, HOME, PAL].contains(&ends_in),
                "walk {walk} ends in {ends_in:?}, not {own:?}: {log:?}"
            );
            assert!(ends_in.millihz < 100_000, "walk {walk}: {log:?}");
            assert_eq!(rig.model.owed(), None, "walk {walk}: {log:?}");
            assert!(
                rig.writes.len() - writes <= WRITES as usize,
                "walk {walk}: {log:?}"
            );
        }
    }

    #[test]
    fn a_build_for_the_app_store_names_no_undocumented_interface() {
        let build = include_str!("../../build.rs");
        assert!(build.contains("if tv_120hz {") && build.contains("src/ios_bridge/tv_mode.m"));
        let own = include_str!("../ios_bridge/tv_mode.m");
        assert!(own.contains("@\"CADisplay\"") && own.contains("@\"TVOut\""));
        for shared in [
            include_str!("../ios_bridge.m"),
            include_str!("../stream/macos_metal_present.m"),
        ] {
            assert!(!shared.contains("@\"CADisplay\"") && !shared.contains("@\"TVOut\""));
        }
    }
}
