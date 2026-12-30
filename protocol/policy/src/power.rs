//! What a stream costs the device it runs on: the watts from the battery, the time left at this
//! pace, the heat that makes the device slow itself down, and when its screen may rest.
//!
//! The clients pass in what their system reports. Raw temperatures are not judged here or there:
//! sensors lie (one PC's ACPI zone reports a constant 105 °C), so heat counts only where the
//! system itself says that it slows down or is about to.

use std::collections::VecDeque;

/// How hard heat presses on the device, in the levels the bitrate and quality rules count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Heat {
    /// Nothing reported, or no way to tell.
    #[default]
    Normal,
    /// Close to throttling.
    Warm,
    /// The device slows itself down, or is about to.
    Hot,
}

impl Heat {
    /// [`crate::stats::Stats::thermal_level`].
    pub const fn level(self) -> u32 {
        self as u32
    }

    pub const fn from_level(level: u32) -> Self {
        match level {
            0 => Self::Normal,
            1 => Self::Warm,
            _ => Self::Hot,
        }
    }

    /// `NSProcessInfoThermalState`: nominal, fair, serious, critical. Apple slows the device down
    /// from serious on.
    pub const fn from_apple(state: i32) -> Self {
        match state {
            1 => Self::Warm,
            2 | 3 => Self::Hot,
            _ => Self::Normal,
        }
    }
}

/// One look at the device's battery and heat. `None` where the system does not say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub percent: Option<u8>,
    /// The device runs from its battery now.
    pub on_battery: bool,
    /// Taken from the battery, in milliwatts; the whole device, screen included.
    pub draw_mw: Option<u32>,
    /// Left in the battery, in milliwatt hours.
    pub left_mwh: Option<u32>,
    pub heat: Heat,
}

/// Draws outside these are a gauge that does not work, not a device.
const DRAW_MW: std::ops::RangeInclusive<u32> = 100..=300_000;
/// The draw is the mean of this long: single readings jump with every bright picture.
const MEAN_OVER_MS: u64 = 60_000;
/// How much of that has to be there before a time is told.
const TIME_AFTER_MS: u64 = 25_000;
/// A time left beyond this says that the gauge is wrong.
const LONGEST_MINUTES: u64 = 48 * 60;

/// One part of [`Meter::text`]: the watts drawn, the hours and minutes left, the charge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Draw(f64),
    Left(u32, u32),
    Percent(u8),
    PluggedIn,
}

/// Turns single readings into numbers that hold still.
#[derive(Clone, Debug, Default)]
pub struct Meter {
    /// Draws while on the battery, oldest first.
    draws: VecDeque<(u64, u32)>,
    latest: Reading,
    read_at: u64,
    hot_since: Option<u64>,
}

impl Meter {
    pub fn add(&mut self, now_ms: u64, reading: Reading) {
        if reading.heat != Heat::Hot || now_ms.saturating_sub(self.read_at) > HOT_FOR_MS {
            self.hot_since = None;
        }
        if reading.heat == Heat::Hot {
            self.hot_since.get_or_insert(now_ms);
        }
        self.read_at = now_ms;
        self.latest = reading;
        let draw = reading.draw_mw.filter(|mw| DRAW_MW.contains(mw));
        let Some(draw) = draw.filter(|_| reading.on_battery) else {
            // Plugged in: what it drew before says nothing about the time after it.
            self.draws.clear();
            return;
        };
        self.draws.push_back((now_ms, draw));
        while self
            .draws
            .front()
            .is_some_and(|(at, _)| now_ms.saturating_sub(*at) > MEAN_OVER_MS)
        {
            self.draws.pop_front();
        }
    }

    pub fn latest(&self) -> Reading {
        self.latest
    }

    /// The stream samples every second, the system only every five. A single hot reading
    /// holds upward steps like a warm one. Only fresh readings ten seconds apart can cut.
    pub fn adaptive_heat(&self, now_ms: u64) -> Heat {
        if now_ms.saturating_sub(self.read_at) > HOT_FOR_MS {
            return Heat::Normal;
        }
        match self.hot_since {
            Some(since) if self.read_at.saturating_sub(since) < HOT_FOR_MS => Heat::Warm,
            _ => self.latest.heat,
        }
    }

    /// The mean draw from the battery, in milliwatts; `None` while plugged in or unknown.
    pub fn draw_mw(&self) -> Option<u32> {
        let sum: u64 = self.draws.iter().map(|(_, mw)| u64::from(*mw)).sum();
        sum.checked_div(self.draws.len() as u64).map(|mw| mw as u32)
    }

    /// How long the battery lasts at the mean draw; `None` until that has settled.
    pub fn minutes_left(&self) -> Option<u32> {
        let (first, last) = (self.draws.front()?.0, self.draws.back()?.0);
        if last.saturating_sub(first) < TIME_AFTER_MS {
            return None;
        }
        let minutes = u64::from(self.latest.left_mwh?) * 60 / u64::from(self.draw_mw()?);
        (minutes <= LONGEST_MINUTES).then_some(minutes as u32)
    }

    /// "9.8 W from the battery · 2 h 40 min left · 71%", with what is known of it; `None` for a
    /// device without a battery. English, for what is copied into reports.
    pub fn text(&self) -> Option<String> {
        self.worded(|part| match part {
            Part::Draw(watts) => format!("{watts:.1} W from the battery"),
            Part::Left(0, minutes) => format!("{minutes} min left"),
            Part::Left(hours, minutes) => format!("{hours} h {minutes:02} min left"),
            Part::Percent(percent) => format!("{percent}%"),
            Part::PluggedIn => "plugged in".to_owned(),
        })
    }

    /// [`Meter::text`] in the caller's words, part by part.
    pub fn worded(&self, word: impl Fn(Part) -> String) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(mw) = self.draw_mw() {
            parts.push(word(Part::Draw(f64::from(mw) / 1000.0)));
        }
        if let Some(minutes) = self.minutes_left() {
            parts.push(word(Part::Left(minutes / 60, minutes % 60)));
        }
        if let Some(percent) = self.latest.percent {
            parts.push(word(Part::Percent(percent.min(100))));
            if !self.latest.on_battery {
                parts.push(word(Part::PluggedIn));
            }
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    }
}

/// Hot for this long before anything is said: a peak while a game loads passes by itself.
const HOT_FOR_MS: u64 = 10_000;
/// Not hot for this long before the device counts as cooled down: near its limit it goes back
/// and forth.
const COOL_FOR_MS: u64 = 60_000;
/// The next notice comes this long after the last at the earliest.
const SAY_AGAIN_MS: u64 = 10 * 60_000;

/// Says once that heat slows the device down, instead of leaving the player with the stutter.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeatWatch {
    hot_since: Option<u64>,
    cool_since: Option<u64>,
    /// Said for the heat that lasts.
    said: bool,
    said_at: Option<u64>,
}

impl HeatWatch {
    /// One look; true when the notice is due now.
    pub fn tick(&mut self, now_ms: u64, heat: Heat) -> bool {
        if heat != Heat::Hot {
            self.hot_since = None;
            let since = *self.cool_since.get_or_insert(now_ms);
            if now_ms.saturating_sub(since) >= COOL_FOR_MS {
                self.said = false;
            }
            return false;
        }
        self.cool_since = None;
        let since = *self.hot_since.get_or_insert(now_ms);
        let again = self
            .said_at
            .is_none_or(|at| now_ms.saturating_sub(at) >= SAY_AGAIN_MS);
        if self.said || !again || now_ms.saturating_sub(since) < HOT_FOR_MS {
            return false;
        }
        self.said = true;
        self.said_at = Some(now_ms);
        true
    }
}

/// Lets work that the stream can do without rest while the device is hot: generated pictures cost
/// heat, and a device that slows itself down for them shows the stream's own ones late.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeatRest {
    hot_since: Option<u64>,
    cool_since: Option<u64>,
    resting: bool,
}

impl HeatRest {
    /// One look; whether the work rests has changed when it answers.
    pub fn tick(&mut self, now_ms: u64, heat: Heat) -> Option<bool> {
        let hot = heat == Heat::Hot;
        let (since, other, long_enough) = if hot {
            (&mut self.hot_since, &mut self.cool_since, HOT_FOR_MS)
        } else {
            (&mut self.cool_since, &mut self.hot_since, COOL_FOR_MS)
        };
        *other = None;
        let lasted = now_ms.saturating_sub(*since.get_or_insert(now_ms));
        if hot == self.resting || lasted < long_enough {
            return None;
        }
        self.resting = hot;
        Some(hot)
    }

    pub const fn resting(&self) -> bool {
        self.resting
    }
}

/// A home screen on which nothing moved for this long lets the display rest.
pub const REST_AFTER_MS: u64 = 1_000;

/// What the home screen did lately, for a display whose refresh rate follows the app's callbacks
/// (an iPhone with ProMotion stays at 80 to 120 Hz for them, whether a pixel changes or not).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HomeScreen {
    /// A stream runs or starts: every refresh counts.
    pub streaming: bool,
    /// A controller is connected; it is read in the callbacks.
    pub controllers: bool,
    /// Since the last picture was drawn; `None` before the first.
    pub drawn_ms_ago: Option<u64>,
    /// Since the last touch, key or pointer event; `None` before the first.
    pub touched_ms_ago: Option<u64>,
}

impl HomeScreen {
    /// Whether the display may rest until something happens.
    pub fn rests(&self) -> bool {
        !self.streaming
            && !self.controllers
            && self.drawn_ms_ago.is_some_and(|ms| ms >= REST_AFTER_MS)
            && self.touched_ms_ago.is_none_or(|ms| ms >= REST_AFTER_MS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_hot_reading_cannot_cut_quality_even_when_stream_ticks_keep_coming() {
        let mut power = Meter::default();
        let hot = Reading {
            heat: Heat::Hot,
            ..Reading::default()
        };
        power.add(0, hot);
        assert_eq!(power.latest().heat, Heat::Hot);
        assert_eq!(power.adaptive_heat(10_000), Heat::Warm);
        power.add(11_000, hot);
        power.add(16_000, hot);
        assert_eq!(power.adaptive_heat(20_000), Heat::Warm);
        power.add(21_000, hot);
        assert_eq!(power.adaptive_heat(21_000), Heat::Hot);
        assert_eq!(power.adaptive_heat(32_000), Heat::Normal);
        power.add(33_000, Reading::default());
        assert_eq!(power.adaptive_heat(33_000), Heat::Normal);
    }

    fn drawing(mw: u32) -> Reading {
        Reading {
            percent: Some(50),
            on_battery: true,
            draw_mw: Some(mw),
            left_mwh: Some(20_000),
            heat: Heat::Normal,
        }
    }

    #[test]
    fn work_rests_while_the_device_is_hot_and_goes_on_once_it_stayed_cool() {
        let mut rest = HeatRest::default();
        let mut changes = Vec::new();
        for second in 0..200u64 {
            let heat = match second {
                // A peak of nine seconds, then lasting heat, with a short dip in the way down.
                5..=13 | 30..=59 | 80..=82 => Heat::Hot,
                60..=79 => Heat::Warm,
                _ => Heat::Normal,
            };
            if let Some(rests) = rest.tick(second * 1000, heat) {
                assert_eq!(rests, rest.resting());
                changes.push((second, rests));
            }
        }
        assert_eq!(changes, [(40, true), (143, false)]);
    }

    #[test]
    fn the_draw_is_a_mean_and_the_time_waits_for_it() {
        let mut meter = Meter::default();
        assert_eq!((meter.draw_mw(), meter.text()), (None, None));
        meter.add(0, drawing(8_000));
        assert_eq!(meter.text().unwrap(), "8.0 W from the battery · 50%");
        for second in (5..=25).step_by(5) {
            meter.add(second * 1000, drawing(12_000));
        }
        // (8 + 5 * 12) / 6 W; 20 Wh last 105 minutes at that.
        assert_eq!(meter.draw_mw(), Some(11_333));
        assert_eq!(meter.minutes_left(), Some(105));
        assert_eq!(
            meter.text().unwrap(),
            "11.3 W from the battery · 1 h 45 min left · 50%"
        );
        // Older than a minute counts no more.
        for second in (30..=120).step_by(5) {
            meter.add(second * 1000, drawing(10_000));
        }
        assert_eq!(meter.draw_mw(), Some(10_000));
    }

    #[test]
    fn a_charger_a_broken_gauge_and_no_battery_say_nothing_wrong() {
        let mut meter = Meter::default();
        for second in 0..60 {
            meter.add(second * 1000, drawing(9_000));
        }
        meter.add(
            60_000,
            Reading {
                on_battery: false,
                ..drawing(9_000)
            },
        );
        assert_eq!((meter.draw_mw(), meter.minutes_left()), (None, None));
        assert_eq!(meter.text().unwrap(), "50% · plugged in");
        for mw in [0, 99, 300_001, u32::MAX] {
            let mut meter = Meter::default();
            meter.add(0, drawing(mw));
            assert_eq!(meter.draw_mw(), None, "{mw} mW");
        }
        let mut meter = Meter::default();
        for second in 0..60 {
            meter.add(
                second * 1000,
                Reading {
                    left_mwh: Some(u32::MAX),
                    ..drawing(100)
                },
            );
        }
        assert_eq!(meter.minutes_left(), None, "years are no time left");
        meter.add(60_000, Reading::default());
        assert_eq!(meter.text(), None);
    }

    #[test]
    fn heat_is_said_once_and_seldom() {
        let mut watch = HeatWatch::default();
        let mut said = Vec::new();
        // An hour at the limit: 20 s hot, 10 s not, over and over.
        for second in 0..3600u64 {
            let heat = if second % 30 < 20 {
                Heat::Hot
            } else {
                Heat::Warm
            };
            if watch.tick(second * 1000, heat) {
                said.push(second);
            }
        }
        assert_eq!(said, [10], "it never cooled down for a minute");
        // Cool for a minute, then hot again: said again.
        for second in 3600..3661 {
            assert!(!watch.tick(second * 1000, Heat::Normal));
        }
        assert!((3661..3680).any(|second| watch.tick(second * 1000, Heat::Hot)));
    }

    #[test]
    fn any_pattern_of_heat_keeps_ten_minutes_between_notices() {
        // A small generator instead of a crate: runs of 1 to 128 s, hot or not.
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        for _ in 0..200 {
            let (mut watch, mut last, mut now) = (HeatWatch::default(), None::<u64>, 0u64);
            let mut hot_run = 0u64;
            while now < 7_200 {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let (run, hot) = (1 + (state >> 40) % 128, state >> 63 == 1);
                for _ in 0..run {
                    hot_run = if hot { hot_run + 1 } else { 0 };
                    if watch.tick(now * 1000, if hot { Heat::Hot } else { Heat::Normal }) {
                        assert!(hot_run > 10, "said after {hot_run} s of heat");
                        assert!(last.is_none_or(|at| now - at >= 600), "{last:?} then {now}");
                        last = Some(now);
                    }
                    now += 1;
                }
            }
        }
    }

    #[test]
    fn heat_levels_match_the_rules_and_apples_states() {
        for (heat, level) in [(Heat::Normal, 0), (Heat::Warm, 1), (Heat::Hot, 2)] {
            assert_eq!(heat.level(), level);
            assert_eq!(Heat::from_level(level), heat);
        }
        assert_eq!(Heat::from_level(9), Heat::Hot);
        assert_eq!(
            [-1, 0, 1, 2, 3, 4].map(Heat::from_apple),
            [
                Heat::Normal,
                Heat::Normal,
                Heat::Warm,
                Heat::Hot,
                Heat::Hot,
                Heat::Normal
            ]
        );
    }

    #[test]
    fn a_home_screen_rests_only_when_nothing_moves() {
        let still = HomeScreen {
            drawn_ms_ago: Some(REST_AFTER_MS),
            ..HomeScreen::default()
        };
        assert!(still.rests());
        assert!(
            HomeScreen {
                touched_ms_ago: Some(5_000),
                ..still
            }
            .rests()
        );
        for busy in [
            HomeScreen {
                streaming: true,
                ..still
            },
            HomeScreen {
                controllers: true,
                ..still
            },
            HomeScreen {
                drawn_ms_ago: Some(REST_AFTER_MS - 1),
                ..still
            },
            HomeScreen {
                drawn_ms_ago: None,
                ..still
            },
            HomeScreen {
                touched_ms_ago: Some(0),
                ..still
            },
        ] {
            assert!(!busy.rests(), "{busy:?}");
        }
    }
}
