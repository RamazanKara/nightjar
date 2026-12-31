//! "Screen during a stream" (nightjar#526): how long a stream holds the screen on without input.
//! After that the app lets go of it, and the system's own screen timeout or screensaver takes over
//! while the stream runs on; the next input holds it again.

use std::time::{Duration, Instant};

pub use crate::settings_catalog_gen::SCREEN_TIMEOUT_CHOICES_MIN;

/// A stick or trigger pushed at least this far (of 32767) is in use. Less is the drift of one at
/// rest, which would keep the screen on for good.
const PUSHED: i16 = 8_000;

/// The choice a stored number of minutes reads as: 0 is "Always on", and so is a number that is
/// not on offer.
pub fn choice_min(stored: u32) -> u32 {
    if SCREEN_TIMEOUT_CHOICES_MIN.contains(&stored) {
        stored
    } else {
        0
    }
}

/// Whether a stick or trigger at `value` is in the player's hand.
pub fn axis_in_use(value: i16) -> bool {
    value.unsigned_abs() >= PUSHED.unsigned_abs()
}

/// Whether the screen rests during the stream that runs.
#[derive(Debug, Default)]
pub struct ScreenRest {
    last_input: Option<Instant>,
    resting: bool,
}

impl ScreenRest {
    /// The player used something: a key, a touch, a mouse, a remote or a controller.
    pub fn input(&mut self, now: Instant) {
        self.last_input = Some(now);
    }

    /// No stream runs: the next one starts its own time.
    pub fn ended(&mut self) {
        *self = Self::default();
    }

    pub fn resting(&self) -> bool {
        self.resting
    }

    /// The new state when it changed: `Some(true)` once nothing was used for `minutes`,
    /// `Some(false)` with the next input. `held` says whether a button or stick is held as it is,
    /// which sends nothing; it is only asked once the time is up.
    pub fn step(
        &mut self,
        minutes: u32,
        now: Instant,
        held: impl FnOnce() -> bool,
    ) -> Option<bool> {
        let last = *self.last_input.get_or_insert(now);
        let minutes = choice_min(minutes);
        let mut due = minutes > 0
            && now.saturating_duration_since(last) >= Duration::from_secs(u64::from(minutes) * 60);
        // Something laid on a controller must not wake a screen that rests already.
        if due && !self.resting && held() {
            self.last_input = Some(now);
            due = false;
        }
        (due != std::mem::replace(&mut self.resting, due)).then_some(due)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn a_stream_lets_go_of_the_screen_after_the_chosen_time_and_takes_it_back_with_input() {
        let start = Instant::now();
        for minutes in SCREEN_TIMEOUT_CHOICES_MIN.into_iter().filter(|m| *m > 0) {
            let time = MINUTE * minutes;
            let mut rest = ScreenRest::default();
            assert_eq!(rest.step(minutes, start, || false), None);
            let before = start + time - Duration::from_secs(1);
            assert_eq!(rest.step(minutes, before, || false), None, "{minutes}");
            assert_eq!(
                rest.step(minutes, start + time, || false),
                Some(true),
                "{minutes}"
            );
            assert!(rest.resting());
            assert_eq!(rest.step(minutes, start + time * 2, || false), None);
            rest.input(start + time * 2);
            assert_eq!(
                rest.step(minutes, start + time * 2, || false),
                Some(false),
                "any input holds the screen again"
            );
        }
    }

    #[test]
    fn always_on_and_unknown_values_never_let_go() {
        let start = Instant::now();
        for minutes in [0, 1, 7, u32::MAX] {
            let mut rest = ScreenRest::default();
            assert_eq!(rest.step(minutes, start, || false), None);
            assert_eq!(rest.step(minutes, start + MINUTE * 600, || false), None);
        }
    }

    #[test]
    fn a_button_held_down_counts_as_input_until_the_screen_rests() {
        let start = Instant::now();
        let mut rest = ScreenRest::default();
        rest.step(5, start, || false);
        assert_eq!(rest.step(5, start + MINUTE * 5, || true), None);
        assert_eq!(rest.step(5, start + MINUTE * 9, || false), None);
        assert_eq!(rest.step(5, start + MINUTE * 10, || false), Some(true));
        assert_eq!(rest.step(5, start + MINUTE * 11, || true), None);
    }

    #[test]
    fn each_stream_starts_its_own_time() {
        let start = Instant::now();
        let mut rest = ScreenRest::default();
        rest.step(5, start, || false);
        assert_eq!(rest.step(5, start + MINUTE * 5, || false), Some(true));
        rest.ended();
        assert!(!rest.resting());
        assert_eq!(rest.step(5, start + MINUTE * 60, || false), None);
    }

    #[test]
    fn a_stick_at_rest_is_not_in_use() {
        for (value, used) in [
            (0, false),
            (3_000, false),
            (-3_000, false),
            (i16::MAX, true),
            (i16::MIN, true),
        ] {
            assert_eq!(axis_in_use(value), used, "{value}");
        }
    }
}
