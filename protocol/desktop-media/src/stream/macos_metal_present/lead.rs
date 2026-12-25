//! How early this display needs a picture, learned from the times Metal says pictures were shown.
//!
//! No Apple document gives that time. It differs between devices, grows with the work the GPU does
//! for a picture, and some systems show each picture a whole refresh later than others (a composed
//! window, and iPhones by reports in Apple's developer forum, thread 780668). So the first pictures
//! of a stream go by a guess (`PRESENT_LEAD_US`), and what the display did corrects it.
//!
//! A picture shown later than expected has two possible reasons: the display needs it earlier, or it
//! waited behind another picture. If the refresh before its own stayed without a new picture, nothing
//! was in front of it, so only the first is left.
//!
//! One shown sooner than expected proves a shorter way only if it took clearly less than the known one.
//! Otherwise it was the queue that was shorter than supposed: a picture a few microseconds too late by
//! the known way can still make its refresh, and then all behind it come a refresh sooner than expected.

use std::collections::VecDeque;

/// How long before a refresh a picture has to be presented to be on it, until the display told.
pub const PRESENT_LEAD_US: i64 = 3_000;
const LEAST_LEAD_US: i64 = 500;
/// A picture needed this much of a refresh early more likely takes a whole refresh longer: phase lock
/// could hardly ask for it in time (`OneWaiting::deadline_us`). A display that does need 6 ms at 120 Hz
/// is below it. Taken for a refresh more, it was corrected in small steps for the rest of a stream,
/// with pictures giving way meanwhile.
const WHOLE_REFRESH_PERCENT: i64 = 80;
/// The longest way to the screen that is believed, in refreshes.
const MOST_REFRESHES: i64 = 3;
/// Added to what is learned: the display's own time moves a little.
const ROOM_US: i64 = 250;
/// Pictures that have to show a longer way before it is believed: one is a hiccup.
const LONGER_AFTER: usize = 2;
/// Pictures in a row the longer way is remembered for.
const LONGER_WITHIN: u32 = 120;
/// Pictures that have to show a shorter way.
const SHORTER_AFTER: usize = 6;
/// Pictures in a row that came later than they could: a queue nobody knew of, and no hiccup.
const QUEUED_AFTER: u32 = 3;
/// Pictures in a row the known way was right enough for, before anything else is put between them.
const SETTLED_AFTER: u32 = 60;
/// Presents after which a display that told nothing is taken to never tell.
const NEVER_TOLD_AFTER: u32 = 600;
/// Presents remembered until the display tells about them.
const REMEMBERED: usize = 16;

/// A present the display has not told about yet.
#[derive(Clone, Copy, Debug)]
struct Sent {
    serial: u64,
    issued_us: i64,
    /// When it should be on the screen.
    expected_us: i64,
    period_us: i64,
}

/// What the display told about a present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Told {
    /// As expected, or nothing to go by.
    Nothing,
    /// The way to the screen is this long now (us).
    Learned(i64),
    /// More pictures wait than was known: the last present is not on the screen before this time.
    Queued(i64),
}

/// The way from a present to the screen.
#[derive(Debug)]
pub struct Lead {
    /// Whole refreshes the display adds, and the time before a refresh a picture has to be there.
    refreshes: i64,
    lead_us: i64,
    /// Set for a measurement run: nothing is learned.
    fixed: bool,
    /// The most whole refreshes supposed so far (`WHOLE_REFRESH_PERCENT`): each only once, or a display
    /// that really needs so much time would go back and forth.
    supposed: i64,
    sent: VecDeque<Sent>,
    /// The last present the display told about, and when it was shown.
    shown: Option<(u64, i64)>,
    longer: Vec<i64>,
    since_longer: u32,
    shorter: Vec<i64>,
    queued: u32,
    /// Presents the display told a time for.
    told: u32,
    /// The same since the way changed, and presents before the first it told of.
    unchanged: u32,
    untold: u32,
}

impl Lead {
    pub fn new(set_us: Option<i64>) -> Self {
        Self {
            refreshes: 0,
            lead_us: set_us.unwrap_or(PRESENT_LEAD_US),
            fixed: set_us.is_some(),
            supposed: 0,
            sent: VecDeque::with_capacity(REMEMBERED),
            shown: None,
            longer: Vec::with_capacity(LONGER_AFTER),
            since_longer: 0,
            shorter: Vec::with_capacity(SHORTER_AFTER),
            queued: 0,
            told: 0,
            unchanged: 0,
            untold: 0,
        }
    }

    /// Time before a refresh a picture has to be presented for the display to take it there.
    pub fn lead_us(&self) -> i64 {
        self.lead_us
    }

    /// Whole refreshes between the display taking a picture and showing it.
    pub fn refreshes(&self) -> i64 {
        self.refreshes
    }

    /// How many presents the display told a time for: 0 says that the guess is all there is.
    pub fn told(&self) -> u32 {
        self.told
    }

    /// Whether the way is known well enough for generated pictures (`fill`): one that fills the refresh
    /// before a late picture hides what made it late.
    pub fn settled(&self) -> bool {
        self.fixed
            || self.unchanged >= SETTLED_AFTER
            || (self.told == 0 && self.untold >= NEVER_TOLD_AFTER)
    }

    /// Another display: what was learned is only a better guess, and nothing on its way counts.
    pub fn restart(&mut self) {
        self.sent.clear();
        self.shown = None;
        self.longer.clear();
        self.shorter.clear();
        self.queued = 0;
        self.unchanged = 0;
        self.supposed = self.refreshes;
    }

    /// A present went out. `taken_us`: the refresh the display takes it at.
    pub fn sent(&mut self, serial: u64, issued_us: i64, taken_us: i64, period_us: i64) {
        self.untold = self.untold.saturating_add(1);
        if self.sent.len() == REMEMBERED {
            self.sent.pop_front();
        }
        self.sent.push_back(Sent {
            serial,
            issued_us,
            expected_us: taken_us + self.refreshes * period_us,
            period_us,
        });
    }

    /// The display showed present `serial` at `shown_us`, None for a picture it dropped.
    pub fn shown(&mut self, serial: u64, shown_us: Option<i64>) -> Told {
        let before = self.shown.take();
        let Some(at) = self.sent.iter().position(|sent| sent.serial == serial) else {
            self.shown = shown_us.map(|us| (serial, us));
            return Told::Nothing;
        };
        let sent = self.sent[at];
        self.sent.drain(..=at);
        let Some(shown_us) = shown_us else {
            return Told::Nothing;
        };
        self.shown = Some((serial, shown_us));
        self.told = self.told.saturating_add(1);
        self.unchanged = self.unchanged.saturating_add(1);
        let way_us = shown_us - sent.issued_us;
        if self.fixed || !(0..=(MOST_REFRESHES + 2) * sent.period_us).contains(&way_us) {
            return Told::Nothing;
        }
        self.since_longer = self.since_longer.saturating_add(1);
        if self.since_longer > LONGER_WITHIN {
            self.longer.clear();
        }
        let late = shown_us - sent.expected_us;
        if late < -sent.period_us / 2 {
            self.queued = 0;
            self.longer.clear();
            let known_us = self.refreshes * sent.period_us + self.lead_us;
            if way_us + ROOM_US >= known_us {
                return Told::Nothing;
            }
            self.shorter.push(way_us);
            if self.shorter.len() < SHORTER_AFTER {
                return Told::Nothing;
            }
            // Each of them made it in its time, so the longest of those times is enough.
            let mut enough = self.shorter.drain(..).max().unwrap_or(way_us);
            if enough >= sent.period_us {
                // They may have waited for each other, up to nearly the known way. What is certain is
                // the refresh less.
                enough = enough.min(known_us - sent.period_us);
            }
            return self.learn(enough, sent.period_us);
        }
        if late <= sent.period_us / 2 {
            self.queued = 0;
            return Told::Nothing;
        }
        self.shorter.clear();
        let nothing_before_it = before
            .is_some_and(|(last, us)| last + 1 == serial && shown_us - us > sent.period_us * 3 / 2);
        if nothing_before_it {
            // It missed the refresh before its own by itself: the way is longer than that.
            self.queued = 0;
            self.since_longer = 0;
            self.longer.push(way_us - sent.period_us);
            if self.longer.len() < LONGER_AFTER {
                return Told::Nothing;
            }
            let at_least = self.longer.drain(..).min().unwrap_or(0);
            let way_us = self.or_a_refresh_more(at_least + ROOM_US, sent.period_us);
            return self.learn(way_us, sent.period_us);
        }
        self.queued += 1;
        if self.queued < QUEUED_AFTER {
            return Told::Nothing;
        }
        self.queued = 0;
        // One refresh each for the presents behind it.
        let last_shown_us = shown_us + self.sent.len() as i64 * sent.period_us;
        Told::Queued(last_shown_us - self.refreshes * sent.period_us)
    }

    /// Pictures that miss refresh after refresh ever earlier say little about whether the display adds a
    /// whole refresh: near one it is supposed, with the usual time before it. Pictures that then come
    /// sooner than expected correct it.
    fn or_a_refresh_more(&mut self, way_us: i64, period_us: i64) -> i64 {
        let (refreshes, lead_us) = (way_us / period_us.max(1), way_us % period_us.max(1));
        if lead_us * 100 <= period_us * WHOLE_REFRESH_PERCENT
            || refreshes < self.supposed
            || refreshes + 1 >= MOST_REFRESHES
        {
            return way_us;
        }
        self.supposed = refreshes + 1;
        self.supposed * period_us + PRESENT_LEAD_US.min(period_us / 2)
    }

    fn learn(&mut self, way_us: i64, period_us: i64) -> Told {
        let period_us = period_us.max(1);
        let way_us = way_us.clamp(LEAST_LEAD_US, MOST_REFRESHES * period_us - 1);
        (self.refreshes, self.lead_us) = (way_us / period_us, way_us % period_us);
        self.unchanged = 0;
        // What is on its way was expected by the old time.
        self.sent.clear();
        self.shown = None;
        Told::Learned(way_us)
    }
}
