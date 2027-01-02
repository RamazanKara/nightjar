//! Whether a Mac's display shows pictures only at whole refreshes: then it refreshes on its own and
//! does not follow the stream, however regularly the pictures come.
//!
//! Two pictures lie any time apart on a display that follows, from its shortest refresh on. On one that
//! does not they lie one, two or three refreshes apart, and a picture that came a little too late waits
//! for the next one. A stream at the display's own rate need not show either for minutes, so a few
//! pictures go a little later on purpose, until the first answer. Without one, all stays as it is.

use std::collections::VecDeque;

/// Two pictures this close to whole refreshes apart lie on them. A display that refreshes on its own keeps
/// to them within 50 us, and its refresh may differ by 0.2 % from the one macOS tells. One that follows a
/// 60 fps stream at 180 Hz comes within 500 us of them with four pictures in five.
const ON_GRID_US: i64 = 150;

/// Whether two pictures shown `gap_us` apart lie a whole number of refreshes of `shortest_us` apart.
pub fn on_grid(gap_us: i64, shortest_us: i64) -> bool {
    // A display without a known range has no refreshes to lie between.
    let shortest_us = shortest_us.max(1);
    let refreshes = ((gap_us + shortest_us / 2) / shortest_us).max(1);
    (gap_us - refreshes * shortest_us).abs() <= ON_GRID_US
}

/// How many of the last pictures tell the display's quickest way.
const RECENT: usize = 60;

/// Pictures that waited for a whole refresh after which the display is judged. At most one in
/// `SPACING` counts, so one short trouble is no evidence.
const WAITED: u32 = 6;
const SPACING: u32 = 30;

/// Regular pictures before the first one that goes later, and between two of them.
const FIRST_TRY: u32 = 240;
const NEXT_TRY: u32 = SPACING;

/// The most pictures that go later: whatever they show, a stream is disturbed for a few seconds only.
const TRIES: u32 = 6;

/// One of them that waited for a whole refresh says as much as this many others.
const TRIED_WAITED: u32 = 3;

/// How much later than the display can take it the first one goes (us). Doubled while it shows nothing.
const LATER_US: i64 = 1_000;

/// This long before its longest refresh a display that follows may repeat a picture by itself.
const REPEATS_US: i64 = 2_000;

/// One picture the display told about, right after another.
#[derive(Clone, Copy, Debug)]
pub struct Picture {
    /// From the last picture's showing to this one's present, and to its own showing (us).
    pub idle_us: i64,
    pub gap_us: i64,
    /// It went later on purpose.
    pub tried: bool,
}

#[derive(Debug)]
pub struct Grid {
    ways: VecDeque<i64>,
    /// Pictures that waited for a whole refresh, and those that lay between two, since the last verdict.
    waited: u32,
    between: u32,
    since_waited: u32,
    /// A picture lay between two refreshes: nothing is tried any more.
    follows: bool,
    until_try: u32,
    tries_left: u32,
    /// The next picture goes later.
    tries: bool,
    later_us: i64,
    /// Refreshes between two regular pictures.
    regular: i64,
}

impl Default for Grid {
    fn default() -> Self {
        Self {
            ways: VecDeque::new(),
            waited: 0,
            between: 0,
            since_waited: SPACING,
            follows: false,
            until_try: FIRST_TRY,
            tries_left: TRIES,
            tries: false,
            later_us: LATER_US,
            regular: 1,
        }
    }
}

impl Grid {
    /// Whether the next picture goes later on purpose.
    pub fn tries(&self) -> bool {
        self.tries
    }

    /// When that one goes: `shown_us` is when the last picture the display told about was shown, and
    /// `since` how many went after it.
    pub fn try_at(&self, shown_us: i64, since: usize, shortest_us: i64) -> i64 {
        let quickest = self.ways.iter().copied().min().unwrap_or(0);
        shown_us + (since as i64 + 1) * self.regular * shortest_us - quickest + self.later_us
    }

    /// The next picture went.
    pub fn went(&mut self) {
        if std::mem::take(&mut self.tries) {
            self.tries_left = self.tries_left.saturating_sub(1);
        }
    }

    /// `range_us`: the display's shortest and longest time between two refreshes. Some once the display
    /// is found to refresh on its own: how much later than it could it showed the last picture (us).
    pub fn picture(&mut self, picture: Picture, range_us: (i64, i64)) -> Option<i64> {
        let (shortest, longest) = range_us;
        let Picture {
            idle_us,
            gap_us,
            tried,
        } = picture;
        if shortest <= 0 {
            return None;
        }
        if self.ways.len() == RECENT {
            self.ways.pop_front();
        }
        self.ways.push_back(gap_us - idle_us);
        self.since_waited = self.since_waited.saturating_add(1);
        let quickest = self.ways.iter().copied().min().unwrap_or(0);
        // When a display that follows would have shown it.
        let possible_us = (idle_us + quickest).max(shortest);
        let refreshes = ((gap_us + shortest / 2) / shortest).max(1);
        if !on_grid(gap_us, shortest) {
            // Beyond the longest refresh too, after one repeat by the display itself: a picture that lies
            // on a refresh there counts as one that waited.
            if gap_us <= 2 * longest {
                self.between += 1;
                self.follows |= gap_us <= longest;
            }
            return None;
        }
        if gap_us > longest {
            // The display repeated the last picture by itself, so this one's time says nothing, and none
            // goes later on purpose.
            self.tries = false;
        }
        // A picture that went later on purpose is late by a known amount, so less of a wait shows. Near
        // the longest refresh a display that follows repeats a picture by itself, which looks the same.
        let spare = shortest / if tried { 4 } else { 2 };
        if refreshes > 1 && possible_us <= (refreshes * shortest - spare).min(longest - REPEATS_US)
        {
            if self.since_waited < SPACING {
                return None;
            }
            self.since_waited = 0;
            self.until_try = self.until_try.min(NEXT_TRY);
            self.waited += if tried { TRIED_WAITED } else { 1 };
            if self.waited < WAITED {
                return None;
            }
            let on_its_own = self.between * 2 <= self.waited;
            (self.waited, self.between) = (0, 0);
            return on_its_own.then_some(gap_us - possible_us);
        }
        if gap_us > longest {
            return None;
        }
        if tried {
            // Shown as if it had come in time: the quickest way was not the real one yet.
            self.later_us = (self.later_us * 2)
                .min(shortest / 2)
                .min(longest - REPEATS_US - refreshes * shortest)
                .max(LATER_US);
        } else {
            self.regular = refreshes;
        }
        if !self.follows && self.tries_left > 0 {
            self.until_try = self.until_try.saturating_sub(1);
            if self.until_try == 0 {
                self.until_try = NEXT_TRY;
                self.tries = true;
            }
        }
        None
    }
}
