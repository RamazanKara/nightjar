//! Whether a Mac's Adaptive-Sync display really follows a Real VRR stream, by the times Metal tells
//! (`presentedTime`), and when it is free for the next picture.
//!
//! A display that follows shows a picture the same time after each present, however the presents
//! lie. One that refreshes on its own rounds them up to its next refresh (`grid.rs`), so that time
//! wanders over a whole refresh. macOS needs a fullscreen window and the variable rate chosen in System Settings, and
//! no call says whether it applies, so the stream looks at what came of its presents, while somebody
//! can see them.

use std::collections::VecDeque;

use super::PRESENT_LEAD_US;
use super::grid::{Grid, Picture, on_grid};

/// Presents to an idle display between two looks, and the most a look goes back.
const LOOK: usize = 60;
const KEPT: usize = 600;

/// The way to the screen may differ this much between the quickest and the slowest tenth, or by 60 %
/// of the shortest refresh where that is more: a busy GPU makes it differ too. Rounded up to refreshes
/// it differs by 80 % of one: 3.3 ms at 240 Hz, 6.7 ms at 120 Hz.
const STEADY_US: i64 = 2_000;

/// A picture shown this much later than the display's shortest refresh did not wait for the last one.
const FREE_US: i64 = 300;

/// The pictures the way to the screen is learned from, and after how many new ones.
const WAY_KEPT: usize = 60;
const WAY_LOOK: usize = 10;

/// A display that refreshes on its own shows next to no picture between two whole refreshes. Where more
/// than one in this many lies there it follows, however much the way differs: macOS alone made it differ
/// by 3.5 ms on a 48-180 Hz display that showed three in four there.
const BETWEEN: usize = 5;

/// Looks in a row that must find the display refreshing on its own.
const LOOKS: u32 = 2;

/// Presents without a word from the display after which nothing shows that it follows.
const UNTOLD: u32 = 600;

/// Once the stream goes by V-Sync, a display that shows more than half of this many pictures between two
/// whole refreshes follows again: macOS drew a stream with the rest of the desktop for 50 s once Mission
/// Control had been open. Each return takes twice as many as the one before, `MOST_RETURNS` times.
const AGAIN: u32 = 120;
const MOST_RETURNS: u32 = 4;

/// Presents that wait for their time.
const PENDING: usize = 8;

/// Why a stream leaves Real VRR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fixed {
    /// The screen has one refresh rate, or fixed steps of it (ProMotion).
    Steps,
    /// The way to the screen differs by this much (us): the display refreshes on its own.
    Rounds(i64),
    /// The display does not tell when it shows a picture.
    Untold,
}

#[derive(Debug, Default)]
pub struct Follows {
    /// The display's shortest and longest time between two refreshes (us), None until it is asked.
    range_us: Option<(i64, i64)>,
    /// Real VRR was asked for by hand (`NIGHTJAR_MAC_VRR=1`): nothing is judged.
    forced: bool,
    fixed: Option<Fixed>,
    /// Nobody sees the stream, or not in fullscreen, where macOS never follows: nothing is judged.
    unseen: bool,
    grid: Grid,
    /// Number, time and whether it went later on purpose.
    pending: VecDeque<(u64, u64, bool)>,
    /// The last present the display told about, and when it was shown.
    last_shown: Option<(u64, i64)>,
    /// When the display shows the last present, as far as known, and which it was.
    shows_at_us: Option<(Option<u64>, i64)>,
    /// The ways to the screen, and whether the picture was shown between two whole refreshes.
    ways: VecDeque<(i64, bool)>,
    since_look: usize,
    rounded: u32,
    /// The last ways of pictures that did not wait for the one before, and what they say.
    free_ways: VecDeque<i64>,
    since_way: usize,
    way_us: Option<i64>,
    untold: u32,
    /// By V-Sync: the last picture told about, and how many came since, in all and between refreshes.
    fallback_shown: Option<(u64, i64)>,
    fallback_seen: (u32, u32),
    /// How often this display got Real VRR back for following again.
    returns: u32,
}

impl Follows {
    /// The display was asked, this one or another one now: `range_us` where it can refresh at any moment between the two.
    pub fn asked(&mut self, range_us: Option<(i64, i64)>, forced: bool) {
        *self = Self {
            range_us: Some(range_us.unwrap_or_default()),
            forced,
            fixed: (range_us.is_none() && !forced).then_some(Fixed::Steps),
            ..Self::default()
        };
    }

    /// Only a judgement from presents can change on the same display. Forget its old
    /// answers too, or the same hitch can end the new trial on its first look.
    pub fn recheck(&mut self) {
        if !self.unseen && matches!(self.fixed, Some(Fixed::Rounds(_) | Fixed::Untold)) {
            let returns = self.returns;
            self.asked(self.range_us, self.forced);
            self.returns = returns;
        }
    }

    /// By V-Sync the display told when it showed present `serial` (session clock, us). True once it is
    /// seen to follow again, and then it is judged anew.
    pub fn shown_by_vsync(&mut self, serial: u64, shown_us: Option<i64>) -> bool {
        let (Some(Fixed::Rounds(_)), Some((shortest, longest)), Some(shown_us)) =
            (self.fixed, self.range_us, shown_us)
        else {
            return false;
        };
        let before = self.fallback_shown.replace((serial, shown_us));
        let Some((_, before_us)) = before.filter(|(last, _)| last.wrapping_add(1) == serial) else {
            return false;
        };
        let gap_us = shown_us - before_us;
        if self.unseen || gap_us > longest {
            return false;
        }
        let (seen, between) = &mut self.fallback_seen;
        *seen += 1;
        *between += u32::from(!on_grid(gap_us, shortest));
        if *seen < AGAIN << self.returns {
            return false;
        }
        let follows = *between * 2 > *seen;
        self.fallback_seen = (0, 0);
        if follows {
            self.returns = (self.returns + 1).min(MOST_RETURNS);
            self.recheck();
        }
        follows
    }

    /// Before each present: whether the stream is in fullscreen and can be seen. Covered, minimized or in
    /// another Space, its pictures are never shown, so they say nothing, and the judgement starts anew.
    pub fn seen(&mut self, seen: bool) {
        if self.unseen != seen {
            return;
        }
        self.unseen = !seen;
        self.grid = Grid::default();
        self.pending.clear();
        self.last_shown = None;
        self.ways.clear();
        (self.since_look, self.rounded, self.untold) = (0, 0, 0);
    }

    /// On fallback the stream no longer calls `seen` before each present. Track actual
    /// fullscreen transitions here. The probe also reports a loss of focus as windowed.
    pub fn follows_verdict(
        &mut self,
        windowed: bool,
        fullscreen: impl FnOnce() -> bool,
    ) -> Option<bool> {
        if matches!(self.fixed, Some(Fixed::Rounds(_) | Fixed::Untold)) {
            let returned = self.unseen;
            self.seen(fullscreen());
            if returned && !self.unseen {
                self.recheck();
            }
        }
        if windowed { None } else { self.follows() }
    }

    /// Whether the display follows, as far as is known; None before it was asked.
    pub fn follows(&self) -> Option<bool> {
        self.range_us.map(|_| self.fixed.is_none())
    }

    pub fn fixed(&self) -> Option<Fixed> {
        self.fixed
    }

    /// The shortest and the longest time between two refreshes of a display that follows (us), for the
    /// repeats of a held picture (`lfc::Keeper`). None where the range is not known.
    pub fn panel_us(&self) -> Option<(u64, u64)> {
        let (shortest, longest) = self.range_us.filter(|_| self.fixed.is_none())?;
        (shortest > 0 && longest > shortest).then_some((shortest as u64, longest as u64))
    }

    /// When the display takes the next picture: later than `now_us` while it still draws the last
    /// one, by one refresh at most, and by up to one more for the few pictures that show whether the
    /// display follows. A present before that would wait in Metal's queue, where a stream at
    /// the display's top rate piles up pictures.
    pub fn free_at(&self, now_us: u64) -> u64 {
        let (Some((shortest, _)), Some((_, shows_at))) = (self.range_us, self.shows_at_us) else {
            return now_us;
        };
        let now = now_us as i64;
        let free = (shows_at + shortest - self.way_us()).clamp(now, now + shortest);
        match self.last_shown.filter(|_| self.grid.tries()) {
            Some((_, shown_us)) => self
                .grid
                .try_at(shown_us, self.pending.len(), shortest)
                .clamp(free, free + shortest) as u64,
            None => free as u64,
        }
    }

    fn way_us(&self) -> i64 {
        self.way_us.unwrap_or(PRESENT_LEAD_US)
    }

    /// A picture was presented; `serial` is its number, None when it is not known.
    pub fn presented(&mut self, issued_us: u64, serial: Option<u64>) {
        let shortest = self.range_us.map_or(0, |(shortest, _)| shortest);
        let soonest = issued_us as i64 + self.way_us();
        let shows_at = self
            .shows_at_us
            .map_or(soonest, |(_, last)| soonest.max(last + shortest));
        self.shows_at_us = Some((serial, shows_at));
        if let Some(serial) = serial {
            if self.pending.len() == PENDING {
                self.pending.pop_front();
            }
            self.pending
                .push_back((serial, issued_us, self.grid.tries()));
        }
        self.grid.went();
        if self.unseen {
            return;
        }
        self.untold = self.untold.saturating_add(1);
        if self.untold >= UNTOLD && !self.forced && self.fixed.is_none() {
            self.fixed = Some(Fixed::Untold);
        }
    }

    /// The display told when it showed present `serial` (session clock, us); None for a dropped one.
    pub fn shown(&mut self, serial: u64, shown_us: Option<i64>) {
        let Some(place) = self.pending.iter().position(|(own, ..)| *own == serial) else {
            return;
        };
        let (_, issued_us, tried) = self.pending[place];
        self.pending.drain(..=place);
        let Some(shown_us) = shown_us else {
            return;
        };
        self.untold = 0;
        if let Some((Some(last), at)) = &mut self.shows_at_us
            && *last == serial
        {
            *at = shown_us;
        }
        if self.unseen {
            return;
        }
        let before = self.last_shown.replace((serial, shown_us));
        let Some((shortest, longest)) = self.range_us else {
            return;
        };
        let Some((_, before_us)) = before.filter(|(last, _)| last.wrapping_add(1) == serial) else {
            return;
        };
        let picture = Picture {
            idle_us: issued_us as i64 - before_us,
            gap_us: shown_us - before_us,
            tried,
        };
        if !self.forced
            && let Some(waited_us) = self.grid.picture(picture, (shortest, longest))
            && self.fixed.is_none()
        {
            self.fixed = Some(Fixed::Rounds(waited_us));
        }
        if picture.gap_us > longest {
            return;
        }
        let way_us = shown_us - issued_us as i64;
        // Only a display that had drawn the picture before, and had not yet to repeat it by itself,
        // was free to show this one at once. Less than `STEADY_US` before that is free too: it cannot
        // make a steady way look uneven, and a fixed display is rarely free for longer.
        let idle = picture.idle_us + STEADY_US >= shortest;
        // At the display's top rate no picture comes that late, but one shown after the display was
        // free had its whole way to go.
        if idle || picture.gap_us > shortest + FREE_US {
            self.learn_way(way_us);
        }
        if !idle {
            return;
        }
        if self.ways.len() == KEPT {
            self.ways.pop_front();
        }
        self.ways
            .push_back((way_us, !on_grid(picture.gap_us, shortest)));
        self.since_look += 1;
        if self.since_look == LOOK {
            self.since_look = 0;
            self.look(shortest);
        }
    }

    fn learn_way(&mut self, way_us: i64) {
        if self.free_ways.len() == WAY_KEPT {
            self.free_ways.pop_front();
        }
        self.free_ways.push_back(way_us);
        self.since_way += 1;
        if self.since_way == WAY_LOOK {
            self.since_way = 0;
            let mut ways: Vec<i64> = self.free_ways.iter().copied().collect();
            ways.sort_unstable();
            self.way_us = Some(ways[ways.len() / 2].max(0));
        }
    }

    fn look(&mut self, shortest_us: i64) {
        let between = self.ways.iter().filter(|(_, between)| *between).count();
        let mut ways: Vec<i64> = self.ways.iter().map(|(way, _)| *way).collect();
        ways.sort_unstable();
        let tenth = ways.len() / 10;
        let spread_us = ways[ways.len() - 1 - tenth] - ways[tenth];
        if spread_us <= STEADY_US.max(shortest_us * 6 / 10) || between * BETWEEN > ways.len() {
            self.rounded = 0;
            return;
        }
        self.rounded += 1;
        if self.rounded >= LOOKS && !self.forced && self.fixed.is_none() {
            self.fixed = Some(Fixed::Rounds(spread_us));
        }
    }
}
