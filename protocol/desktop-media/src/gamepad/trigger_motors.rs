//! Trigger rumble for Xbox One and Series controllers on Windows, which SDL reads through XInput:
//! XInput knows only the two motors in the grips, so the host's trigger rumble ended there
//! (Rubylight#518). Windows.Gaming.Input has all four. Input and ordinary rumble stay with SDL;
//! a controller's own thread has the triggers, as Windows.Gaming.Input takes a moment to start and
//! a call may wait for the controller. It starts with the controller: Windows drops the rumble for
//! one it hasn't heard from since.
//!
//! Each of the two APIs silences what the other one started: XInput the triggers with every call,
//! Windows.Gaming.Input the grips, as it sets all four motors at once. So the thread has the grips'
//! level too while it has anything running, and tells it again after SDL.
//!
//! SDL's other drivers for these controllers would bring the triggers too, but read the controller
//! in another way for everyone. SDL leaves Raw Input off because Windows can stop reporting it
//! until the PC restarts (libsdl-org/SDL#13047).

mod matching;
#[cfg(windows)]
mod windows_gaming_input;

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sdl3_sys::everything::*;

/// How soon a controller that wasn't found is looked for again while its triggers should run, and
/// one Windows hasn't heard from is told again.
const AGAIN: Duration = Duration::from_millis(25);
/// How often both motors running at once are told again: SDL repeats the grips every two seconds
/// on its own, which silences the triggers.
const REFRESH: Duration = Duration::from_millis(50);

/// What the motors should do, 0-65535: grips (low, high) and triggers (left, right).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Levels {
    grips: (u16, u16),
    triggers: (u16, u16),
}

/// What became of the levels for a controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
enum Told {
    Reached,
    /// Windows hasn't heard from the controller yet, and may have dropped them.
    Unheard,
    /// It isn't found yet, or it is gone.
    NotFound,
}

/// The four motors of one controller whose triggers SDL can't reach.
pub(super) struct TriggerMotors(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// How long a level runs unless the host sends it again, as with SDL's rumble.
    limit: Duration,
}

#[derive(Default)]
struct State {
    grips: Timed,
    triggers: Timed,
    /// Something Windows.Gaming.Input was told may run, or stop the grips SDL starts. Only the
    /// thread clears it, after it has stopped everything.
    active: bool,
    /// The thread has new levels to tell.
    news: bool,
    /// The controller is gone: everything stops, and the thread ends.
    closed: bool,
    /// Windows has no Windows.Gaming.Input.
    unavailable: bool,
}

/// Two motors' levels, and when they end by themselves.
#[derive(Clone, Copy, Default)]
struct Timed {
    levels: (u16, u16),
    until: Option<Instant>,
}

impl Timed {
    fn new(levels: (u16, u16), now: Instant, limit: Duration) -> Self {
        Self {
            levels,
            until: (levels != (0, 0)).then(|| now + limit),
        }
    }

    fn at(&self, now: Instant) -> (u16, u16) {
        match self.until {
            Some(until) if now < until => self.levels,
            _ => (0, 0),
        }
    }
}

impl State {
    fn levels(&self, now: Instant) -> Levels {
        if self.closed {
            return Levels::default();
        }
        Levels {
            grips: self.grips.at(now),
            triggers: self.triggers.at(now),
        }
    }

    fn forget_ended(&mut self, now: Instant) {
        for motors in [&mut self.grips, &mut self.triggers] {
            if motors.at(now) == (0, 0) {
                *motors = Timed::default();
            }
        }
    }

    /// Whether the thread has a hand in the motors: otherwise the grips are SDL's alone.
    fn taken_over(&self, now: Instant) -> bool {
        self.active || self.triggers.at(now) != (0, 0)
    }
}

impl Shared {
    fn new(limit: Duration) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::default(),
            changed: Condvar::new(),
            limit,
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, mut state: MutexGuard<'_, State>) {
        state.news = true;
        self.changed.notify_one();
    }
}

impl TriggerMotors {
    /// Whether a trigger rumble can arrive, which the host is told.
    pub(super) fn available(&self) -> bool {
        !self.0.state().unavailable
    }

    /// The grips' new level. `sdl` sets it through SDL, which the thread knows of before, so it
    /// can't stop them as it lets go, and again after, as that silences the triggers.
    pub(super) fn grips(&self, low: u16, high: u16, sdl: impl FnOnce()) {
        let now = Instant::now();
        let mut state = self.0.state();
        let changed = state.grips.at(now) != (low, high);
        state.grips = Timed::new((low, high), now, self.0.limit);
        drop(state);
        sdl();
        let state = self.0.state();
        if changed && state.taken_over(now) {
            self.0.tell(state);
        }
    }

    pub(super) fn triggers(&self, left: u16, right: u16) {
        let now = Instant::now();
        let mut state = self.0.state();
        let changed = state.triggers.at(now) != (left, right);
        state.triggers = Timed::new((left, right), now, self.0.limit);
        if changed {
            self.0.tell(state);
        }
    }

    /// Everything off, for a menu over the game and the end of a stream. `sdl` stops SDL's part.
    pub(super) fn still(&self, sdl: impl FnOnce()) {
        let mut state = self.0.state();
        state.grips = Timed::default();
        state.triggers = Timed::default();
        self.0.tell(state);
        sdl();
    }
}

impl Drop for TriggerMotors {
    fn drop(&mut self) {
        let mut state = self.0.state();
        state.closed = true;
        self.0.tell(state);
    }
}

/// The thread's work until the controller is gone. `tell` hands all four motors their levels.
fn work(shared: &Shared, mut tell: impl FnMut(Levels) -> Told) {
    let mut told = Told::Reached;
    let mut state = shared.state();
    loop {
        let now = Instant::now();
        state.forget_ended(now);
        let levels = state.levels(now);
        if state.taken_over(now) {
            state.news = false;
            state.active = true;
            drop(state);
            told = tell(levels);
            state = shared.state();
            // A level that came meanwhile may have been stopped by this one: it is told next.
            let still = levels == Levels::default() || told == Told::NotFound;
            state.active = !still || state.levels(Instant::now()).grips != levels.grips;
        }
        if state.closed && !state.active {
            return;
        }
        state = wait(shared, state, told);
    }
}

/// Waits until the motors need to hear something.
fn wait<'a>(
    shared: &'a Shared,
    mut state: MutexGuard<'a, State>,
    told: Told,
) -> MutexGuard<'a, State> {
    let began = Instant::now();
    loop {
        let now = Instant::now();
        let levels = state.levels(now);
        if state.news || state.closed {
            state.news = false;
            return state;
        }
        let again = match told {
            Told::Unheard | Told::NotFound if levels.triggers != (0, 0) => Some(began + AGAIN),
            Told::Reached if levels.triggers != (0, 0) && levels.grips != (0, 0) => {
                Some(began + REFRESH)
            }
            _ => None,
        };
        let ends = [state.grips.until, state.triggers.until];
        let next = (ends.into_iter().flatten().chain(again)).filter(|_| state.taken_over(began));
        let Some(next) = next.min() else {
            state = shared
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        if next <= now {
            return state;
        }
        state = (shared.changed.wait_timeout(state, next - now))
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

/// Whether SDL reads a controller of this kind without its trigger motors. `driver` is the mark
/// SDL's drivers leave in the GUID. Steam Input's virtual gamepad has none to reach.
#[cfg_attr(not(windows), allow(dead_code))]
fn sdl_leaves_out(driver: u8, kind: SDL_GamepadType, steam_virtual: bool) -> bool {
    driver == b'x' && kind == SDL_GAMEPAD_TYPE_XBOXONE && !steam_virtual
}

/// The XInput player in the path SDL gives such a controller.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn player_in(path: &str) -> Option<u32> {
    path.strip_prefix("XInput#")?.parse().ok()
}

#[cfg(test)]
mod tests;
