//! What "Sound buffer: Automatic" settled on for a PC, so the next stream does not learn it again
//! (nightjar#513). Shared by every client that grows its reserve for repeated long pauses:
//! `audio_reserve::Reserve` (desktop, Apple devices) and Android's `AudioBufferPolicy`.
//!
//! Only a level above the usual limit is kept: anything below it is learned within seconds. A
//! level is kept once the reserve stayed above that limit for [`STEADY_SECONDS`], and then the
//! lowest it was. As long without a long pause forgets it. So a stream on a link that is fine
//! starts as it always did.
//!
//! Levels are kept per way the sound takes ([`way`]): the output and the kind of network.
//!
//! Pure logic: the caller brings the seconds and the clock, and stores [`Memory`] with the PC.

use serde::{Deserialize, Serialize};

use crate::audio_reserve::LONG_COVER_US;

/// Seconds in a row that make a level worth keeping, or forgetting.
const STEADY_SECONDS: u32 = 60;
/// A level this close to the kept one is the same.
const SAME_US: u32 = 5_000;
/// A kept level is dated again once a day, not after every steady minute.
const DATE_AGAIN_SECS: u64 = 24 * 60 * 60;
/// After this long without being seen again a level says nothing about today's network.
const OLD_SECS: u64 = 30 * DATE_AGAIN_SECS;
/// Ways kept per PC; the one unseen for longest goes first.
const WAYS: usize = 6;

/// The network a stream comes in over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Network {
    Cable,
    Wifi,
    Mobile,
}

/// The key a level is kept under. `output` names the output the way the platform knows it; a
/// device's own name is kept only as a number, since people name devices after themselves.
pub fn way(output: &str, network: Network) -> String {
    // FNV-1a: the same on every platform and in every version.
    let output = output
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    let network = match network {
        Network::Cable => "cable",
        Network::Wifi => "wifi",
        Network::Mobile => "mobile",
    };
    format!("{network}-{output:016x}")
}

/// What a minute of a stream showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Settled {
    /// No long pause came, and the usual limit was enough.
    Usual,
    /// Sound had to wait at least this long all the time, in microseconds.
    Long(u32),
}

/// Watches the level the network taught, second by second.
#[derive(Clone, Debug)]
pub struct Watch {
    /// The most the reserve holds without repeated long pauses.
    usual_us: u32,
    /// The seconds in a row so far, all above the usual limit or all within it.
    seconds: u32,
    above: bool,
    low_us: u32,
}

impl Watch {
    pub fn new(usual_us: u32) -> Self {
        Self {
            usual_us,
            seconds: 0,
            above: false,
            low_us: u32::MAX,
        }
    }

    /// A second ended with the reserve at `level_us`: what the network taught, without a chosen
    /// "Sound buffer" or the level this stream started with. `long_pause` says a pause above the
    /// usual limit came in it.
    pub fn second(&mut self, level_us: u32, long_pause: bool) -> Option<Settled> {
        let above = level_us > self.usual_us;
        if above != self.above || (long_pause && !above) {
            self.restart();
            self.above = above;
        }
        self.seconds += 1;
        self.low_us = self.low_us.min(level_us);
        if self.seconds < STEADY_SECONDS {
            return None;
        }
        let settled = if above {
            Settled::Long(self.low_us)
        } else {
            Settled::Usual
        };
        self.restart();
        Some(settled)
    }

    /// Playback starts from nothing: the seconds before say nothing about the ones to come.
    pub fn restart(&mut self) {
        *self = Self::new(self.usual_us);
    }
}

/// One way's level.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    way: String,
    level_us: u32,
    /// When it was last seen, in seconds since 1970.
    seen: u64,
}

impl Kept {
    fn is_old(&self, now_secs: u64) -> bool {
        // A clock that was set back must not keep a level for years.
        now_secs.abs_diff(self.seen) > OLD_SECS
    }
}

/// The levels one PC's streams settled on, the latest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Memory(Vec<Kept>);

impl Memory {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The level a stream starts at, in microseconds; 0 starts it as usual.
    pub fn start_us(&self, way: &str, now_secs: u64) -> u32 {
        self.0
            .iter()
            .find(|kept| kept.way == way && !kept.is_old(now_secs))
            .map_or(0, |kept| kept.level_us.min(LONG_COVER_US as u32))
    }

    /// Takes in what a stream showed. True when there is something to save.
    pub fn settled(&mut self, way: &str, settled: Settled, now_secs: u64) -> bool {
        let at = self.0.iter().position(|kept| kept.way == way);
        let Settled::Long(level_us) = settled else {
            return at.map(|at| self.0.remove(at)).is_some();
        };
        let level_us = level_us.min(LONG_COVER_US as u32);
        if let Some(at) = at {
            let kept = &self.0[at];
            if kept.level_us.abs_diff(level_us) < SAME_US
                && now_secs.abs_diff(kept.seen) < DATE_AGAIN_SECS
            {
                return false;
            }
            self.0.remove(at);
        }
        self.0.retain(|kept| !kept.is_old(now_secs));
        self.0.insert(
            0,
            Kept {
                way: way.to_owned(),
                level_us,
                seen: now_secs,
            },
        );
        self.0.truncate(WAYS);
        true
    }
}

/// The way one stream's sound takes, and what is known about it: what each client asks when it
/// opens an output, and tells when the stream settled.
#[derive(Clone, Debug, Default)]
pub struct Sound {
    kept: Memory,
    network: Option<Network>,
    /// None while the output is not known.
    way: Option<String>,
}

impl Sound {
    /// `kept` with the PC, and the network toward it.
    pub fn new(kept: Memory, network: Network) -> Self {
        Self {
            kept,
            network: Some(network),
            way: None,
        }
    }

    /// The sound comes out of `output` now (empty when that is not known): the level to start at
    /// there, in microseconds, 0 for none.
    pub fn level_at(&mut self, output: &str, now_secs: u64) -> u32 {
        self.way = self
            .network
            .filter(|_| !output.is_empty())
            .map(|network| way(output, network));
        self.way
            .as_deref()
            .map_or(0, |way| self.kept.start_us(way, now_secs))
    }

    /// Whether the sound came out of `output` the last time [`Self::level_at`] was asked.
    pub fn is_at(&self, output: &str) -> bool {
        self.network
            .is_some_and(|network| self.way.as_deref() == Some(&*way(output, network)))
    }

    /// The stream settled: what to keep with the PC, if that is news and the output is known.
    pub fn settled(&mut self, settled: Settled, now_secs: u64) -> Option<(String, Settled)> {
        let way = self.way.clone()?;
        // Also here, for an output the sound comes back to in this stream.
        self.kept
            .settled(&way, settled, now_secs)
            .then_some((way, settled))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const USUAL: u32 = 35_000;
    const NOW: u64 = 1_800_000_000;

    fn watched(seconds: impl IntoIterator<Item = (u32, bool)>) -> Vec<Settled> {
        let mut watch = Watch::new(USUAL);
        seconds
            .into_iter()
            .filter_map(|(level, pause)| watch.second(level, pause))
            .collect()
    }

    #[test]
    fn a_level_settles_after_a_minute_at_its_lowest() {
        let minute = |level: fn(u32) -> u32| (0..60).map(move |second| (level(second), true));
        assert_eq!(
            watched(minute(|second| if second == 30 { 62_000 } else { 75_000 })),
            [Settled::Long(62_000)]
        );
        assert!(watched(minute(|_| 75_000).take(59)).is_empty());
        // Back at the usual limit once: not a level that held.
        assert!(watched(minute(|second| if second == 30 { USUAL } else { 75_000 })).is_empty());
    }

    #[test]
    fn a_long_pause_now_and_then_neither_settles_nor_forgets() {
        assert_eq!(watched((0..60).map(|_| (20_000, false))), [Settled::Usual]);
        assert!(watched((0..600).map(|second| (20_000, second % 45 == 44))).is_empty());
    }

    #[test]
    fn a_kept_level_starts_the_next_stream_on_the_same_way_only() {
        let speakers = way("iPad speakers", Network::Wifi);
        let mut memory = Memory::default();
        assert_eq!(memory.start_us(&speakers, NOW), 0);
        assert!(memory.settled(&speakers, Settled::Long(75_000), NOW));
        assert_eq!(memory.start_us(&speakers, NOW), 75_000);
        assert_eq!(memory.start_us(&way("AirPods", Network::Wifi), NOW), 0);
        assert_eq!(
            memory.start_us(&way("iPad speakers", Network::Cable), NOW),
            0
        );
        // A minute without a long pause forgets it.
        assert!(memory.settled(&speakers, Settled::Usual, NOW + 100));
        assert!(memory.is_empty());
        assert!(!memory.settled(&speakers, Settled::Usual, NOW + 200));
    }

    #[test]
    fn the_same_level_is_saved_once_a_day_and_an_old_one_is_not_used() {
        let mut memory = Memory::default();
        assert!(memory.settled("a", Settled::Long(75_000), NOW));
        assert!(!memory.settled("a", Settled::Long(72_000), NOW + 60));
        assert!(memory.settled("a", Settled::Long(60_000), NOW + 120));
        assert!(memory.settled("a", Settled::Long(60_000), NOW + 120 + DATE_AGAIN_SECS));
        let seen = NOW + 120 + DATE_AGAIN_SECS;
        assert_eq!(memory.start_us("a", seen + OLD_SECS), 60_000);
        assert_eq!(memory.start_us("a", seen + OLD_SECS + 1), 0);
        assert_eq!(
            memory.start_us("a", seen - OLD_SECS - 1),
            0,
            "the clock was set back"
        );
        // Taking in another way clears it away.
        assert!(memory.settled("b", Settled::Long(50_000), seen + OLD_SECS + 1));
        assert_eq!(memory.0.len(), 1);
    }

    #[test]
    fn levels_and_ways_are_bounded_also_when_the_file_says_otherwise() {
        let mut memory = Memory::default();
        for n in 0..20 {
            memory.settled(&format!("way {n}"), Settled::Long(500_000), NOW + n);
        }
        assert_eq!(memory.0.len(), WAYS);
        assert_eq!(memory.start_us("way 19", NOW), LONG_COVER_US as u32);
        assert_eq!(memory.start_us("way 0", NOW), 0);
        let read: Memory = serde_json::from_str(&format!(
            r#"[{{"way":"a","level_us":4000000000,"seen":{NOW}}},{{}}]"#
        ))
        .unwrap();
        assert_eq!(read.start_us("a", NOW), LONG_COVER_US as u32);
    }

    #[test]
    fn a_devices_name_is_not_written_down_and_its_key_never_changes() {
        let key = way("Ann's AirPods", Network::Wifi);
        assert_eq!(key, way("Ann's AirPods", Network::Wifi));
        assert!(!key.contains("Ann"));
        assert_eq!(way("", Network::Mobile), "mobile-cbf29ce484222325");
        let mut memory = Memory::default();
        memory.settled(&key, Settled::Long(75_000), NOW);
        let text = serde_json::to_string(&memory).unwrap();
        assert_eq!(serde_json::from_str::<Memory>(&text).unwrap(), memory);
    }

    #[test]
    fn a_stream_asks_and_tells_for_the_output_its_sound_goes_to() {
        let mut sound = Sound::new(Memory::default(), Network::Wifi);
        assert_eq!(sound.settled(Settled::Long(75_000), NOW), None, "not known");
        assert_eq!(sound.level_at("", NOW), 0);
        assert_eq!(sound.settled(Settled::Long(75_000), NOW), None);

        assert_eq!(sound.level_at("speakers", NOW), 0);
        let (way, settled) = sound.settled(Settled::Long(75_000), NOW).unwrap();
        assert_eq!(sound.settled(Settled::Long(75_000), NOW), None, "said once");
        assert_eq!(sound.level_at("headphones", NOW), 0);
        assert!(sound.is_at("headphones") && !sound.is_at("speakers"));
        assert_eq!(sound.level_at("speakers", NOW), 75_000);

        // The next stream, from what was kept with the PC.
        let mut kept = Memory::default();
        assert!(kept.settled(&way, settled, NOW));
        for (network, level) in [(Network::Wifi, 75_000), (Network::Mobile, 0)] {
            let mut next = Sound::new(kept.clone(), network);
            assert_eq!(next.level_at("speakers", NOW), level);
        }
        assert_eq!(Sound::default().level_at("speakers", NOW), 0, "no PC");
    }
}
