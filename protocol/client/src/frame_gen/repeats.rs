//! Which pictures of a stream are the game's, and which the PC sent again because the game had no
//! new one yet: 30 or 40 fps in a 60 fps stream.
//!
//! What a picture is shows only once the graphics chip compared it with the last different one, and
//! that is after its first draw. So its first draw goes by what is to be expected ([`Repeats::expects`]):
//! a repeat is encoded in clearly fewer bytes than a new picture, and a steady game repeats in a steady
//! pattern.

use std::collections::VecDeque;

/// Pictures remembered: two seconds of 60 fps, in which a game of 58 fps repeats four.
const KEPT: usize = 128;
/// Of those the last ones that say how the game repeats: half a second.
const STEADY: usize = 32;
/// Of each kind before the sizes say anything.
const EACH: usize = 4;
/// Repeats have to be this much smaller than new pictures for their sizes to tell them apart.
const SMALLER: u64 = 3;
const SMALLER_OF: u64 = 4;
/// The longest pattern looked for, in pictures (13 new and 2 repeats: 52 fps in 60).
const PATTERN: usize = 15;

/// The share of a picture's blocks that must differ from the last different picture's for it to be a
/// new one: less is coding noise, or a clock in a corner.
pub const NEW_SHARE: f32 = 0.002;

#[derive(Clone, Copy, Debug)]
struct Picture {
    number: u32,
    /// Encoded; 0 when not known.
    bytes: u32,
    /// The one before again: what it was taken for until the comparison said.
    again: bool,
    told: bool,
}

/// The last pictures of a stream, new or not.
#[derive(Clone, Debug, Default)]
pub struct Repeats(VecDeque<Picture>);

impl Repeats {
    /// Whether the next picture, of `bytes`, is likely the last one again, with a view that goes on
    /// moving. Not in doubt: a new picture moved on by an old motion looks worse than a repeat that
    /// stands still.
    pub fn expects(&self, bytes: u32) -> bool {
        self.run() < self.longest()
            && self
                .by_size(bytes)
                .or_else(|| self.by_pattern())
                .unwrap_or(false)
    }

    /// Picture `number` is drawn for the first time, taken for the last one `again` or not.
    pub fn came(&mut self, number: u32, bytes: u32, again: bool) {
        if self.0.len() == KEPT {
            self.0.pop_front();
        }
        self.0.push_back(Picture {
            number,
            bytes,
            again,
            told: false,
        });
    }

    /// What the comparison said.
    pub fn told(&mut self, number: u32, again: bool) {
        if let Some(picture) = self.0.iter_mut().rev().find(|p| p.number == number) {
            picture.again = again;
            picture.told = true;
        }
    }

    /// Repeats up to the newest picture.
    fn run(&self) -> usize {
        self.0.iter().rev().take_while(|p| p.again).count()
    }

    /// The most repeats between two new pictures in the last [`STEADY`]. Longer ago they only say that the
    /// game is slower than the stream: a long run may have been a view that stopped.
    fn longest(&self) -> usize {
        let old = self.0.len().saturating_sub(STEADY);
        let (mut run, mut longest) = (0, 0);
        for (at, picture) in self.0.iter().enumerate() {
            if picture.again {
                run += 1;
            } else {
                longest = longest.max(if at < old { run.min(1) } else { run });
                run = 0;
            }
        }
        longest
    }

    /// Whether the newest picture is a repeat as the game had them lately. One more than those, or the
    /// first of a stream without any, means that the view stopped.
    pub fn goes_on(&self) -> bool {
        self.run() <= self.longest()
    }

    /// Whether the game is slower than the stream.
    pub fn any(&self) -> bool {
        self.longest() > 0
    }

    fn by_size(&self, bytes: u32) -> Option<bool> {
        let mean = |again: bool| {
            let sizes = (self.0.iter())
                .filter(|p| p.told && p.bytes != 0 && p.again == again)
                .map(|p| u64::from(p.bytes));
            let (count, sum) = sizes.fold((0, 0), |(count, sum), size| (count + 1, sum + size));
            (count >= EACH).then(|| sum / count as u64)
        };
        let (repeat, new) = (mean(true)?, mean(false)?);
        if bytes == 0 || repeat * SMALLER_OF > new * SMALLER {
            return None;
        }
        let between = (repeat + new) / 2;
        let known = self.0.iter().filter(|p| p.told && p.bytes != 0);
        let (all, wrong) = known.fold((0, 0), |(all, wrong), p| {
            let small = u64::from(p.bytes) < between;
            (all + 1, wrong + usize::from(small != p.again))
        });
        (wrong * 8 <= all).then_some(u64::from(bytes) < between)
    }

    /// The shortest pattern with a repeat in it goes on, when the last [`STEADY`] pictures followed it and
    /// at least twice over. Fewer would do for 30 fps, but 52 fps in 60 repeats after 7 and 8 pictures in
    /// turn, and a stretch of it looks like every 7.
    fn by_pattern(&self) -> Option<bool> {
        let again = |back: usize| self.0[self.0.len() - back].again;
        let steady = self.0.len().min(STEADY);
        (2..=PATTERN)
            .find(|&long| {
                steady >= long * 2
                    && (1..=long).any(again)
                    && (1..=steady - long).all(|back| again(back) == again(back + long))
            })
            .map(again)
    }
}

/// Whether a picture shows something new, from what the `compare` pass wrote: the shares of its blocks
/// that differ from the last different picture's, and that moved.
pub fn is_new(differ: f32, moved: f32) -> bool {
    differ > NEW_SHARE || moved > NEW_SHARE
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether each of a game's pictures is one it already sent, for `game_fps` in `stream_fps`.
    fn sent(game_fps: u32, stream_fps: u32, count: u32) -> Vec<bool> {
        let shows = |n: u32| n * game_fps / stream_fps;
        (0..count)
            .map(|n| n > 0 && shows(n) == shows(n - 1))
            .collect()
    }

    /// Plays them; how many were expected wrong after the first `learn`, and of those how many were new.
    fn play(sent: &[bool], bytes: impl Fn(usize, bool) -> u32, learn: usize) -> (usize, usize) {
        let mut repeats = Repeats::default();
        let (mut wrong, mut wrong_new) = (0, 0);
        for (n, &again) in sent.iter().enumerate() {
            let expected = repeats.expects(bytes(n, again));
            if n >= learn && expected != again {
                wrong += 1;
                wrong_new += usize::from(!again);
            }
            repeats.came(n as u32, bytes(n, again), expected);
            repeats.told(n as u32, again);
        }
        (wrong, wrong_new)
    }

    #[test]
    fn a_steady_game_is_expected_without_the_sizes() {
        for game in [30, 40, 45, 48, 50, 52] {
            assert_eq!(play(&sent(game, 60, 600), |_, _| 0, 32), (0, 0), "{game}");
        }
        assert_eq!(play(&sent(60, 60, 600), |_, _| 0, 0), (0, 0));
    }

    /// Too few repeats for a pattern: the sizes tell, and four of them have to be remembered.
    #[test]
    fn a_game_almost_as_fast_as_the_stream_is_told_by_the_sizes() {
        let size = |_, again: bool| if again { 20_000 } else { 90_000 };
        for game in [53, 55, 57, 58] {
            let wrong = play(&sent(game, 60, 1_200), size, 150);
            assert_eq!(wrong, (0, 0), "{game}");
        }
    }

    /// A pause is no slow game a second later.
    #[test]
    fn a_view_that_stopped_is_soon_forgotten() {
        let mut repeats = Repeats::default();
        let still = |n: u32| (20..30).contains(&n);
        for n in 0..80 {
            repeats.came(n, 0, false);
            repeats.told(n, still(n));
        }
        for n in 80..82 {
            repeats.came(n, 0, true);
        }
        assert!(!repeats.goes_on());
    }

    #[test]
    fn an_uneven_game_is_told_by_the_sizes() {
        let mut seed = 11u32;
        let sent: Vec<bool> = (0..600)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                seed >> 16 & 3 == 0
            })
            .collect();
        let size = |n: usize, again: bool| {
            let part = (n as u32).wrapping_mul(2_654_435_761) >> 20;
            if again {
                30_000 + part
            } else {
                90_000 + part * 4
            }
        };
        let (wrong, wrong_new) = play(&sent, size, 40);
        // Left are repeats after repeats, longer than any lately: taken for a view that stopped.
        assert!(
            wrong * 30 <= sent.len() && wrong_new == 0,
            "{wrong} {wrong_new}"
        );
        let (_, wrong_new) = play(&sent, |_, _| 0, 40);
        assert!(wrong_new < 60, "without the sizes: {wrong_new}");
    }

    #[test]
    fn sizes_that_do_not_differ_say_nothing() {
        let sent = sent(40, 60, 200);
        assert_eq!(play(&sent, |n, _| 166_666 + n as u32 % 2, 20), (0, 0));
    }

    #[test]
    fn a_view_that_stopped_is_no_slow_game() {
        let mut repeats = Repeats::default();
        for n in 0..20 {
            repeats.came(n, 0, false);
            repeats.told(n, false);
        }
        assert!(!repeats.expects(0) && repeats.goes_on() && !repeats.any());
        repeats.came(20, 0, false);
        repeats.told(20, true);
        assert!(!repeats.goes_on());
        assert!(!repeats.expects(0));
        // Half as fast as the stream: one repeat goes on, a second does not.
        let mut repeats = Repeats::default();
        for n in 0..20 {
            repeats.came(n, 0, n % 2 == 1);
        }
        assert!(repeats.any() && repeats.goes_on());
        assert!(!repeats.expects(0));
        repeats.came(20, 0, true);
        assert!(!repeats.goes_on());
    }

    #[test]
    fn noise_is_nothing_new() {
        assert!(!is_new(0.0, 0.0));
        assert!(!is_new(0.001, 0.0005));
        assert!(is_new(0.01, 0.0) && is_new(0.0, 0.01));
    }
}
