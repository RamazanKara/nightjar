//! Stream tips on a client: one summary a stream, and the calls of the app around it. What the
//! streams say together is decided in [`rubylight_native_api::advice`], for host and Nightjar alike.
//!
//! [`Meter`] reads the [`Stats`] tick the Stream Doctor gets anyway, so nothing more is measured per
//! picture. [`call`] is the Android app's way in: JSON in, JSON out, as its other models.

use rubylight_native_api::advice::{Heat, MIN_SECONDS, Record, Setup, ShownAt};

use crate::stats::{Stats, known};

mod automatic;
pub use automatic::{Auto, trial_row};
mod json;
pub use json::call;
mod start;
pub use start::{TestSpeed, measured_start};

/// The stream's first seconds: key frames, a switch to HDR or fullscreen.
const WARMUP_MS: u64 = 10_000;
/// Fewer pictures than this in a second show a picture that stands still.
const MOVING_FPS: f32 = 20.0;
/// A second is uneven when more than this share of the pictures that came was not shown.
const MISSING_SHARE: f32 = 0.08;
/// The thermal level the Stream Doctor calls hot, and how long it has to last.
const HOT_LEVEL: u32 = 2;
const HOT_SECONDS: u32 = 30;
/// Seconds that must have measured something before its middle says anything.
const MIN_MEASURED: u32 = 120;
/// Seconds with large pictures before their speed says anything about the network.
const MIN_ROOM_SECONDS: usize = 60;
/// Kept speeds: two hours of seconds.
const MAX_ROOM_SECONDS: usize = 7_200;

/// What a tick knows beyond [`Stats`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Extra {
    /// From the complete picture's arrival to the screen (or the hand-off), this second's usual one.
    pub shown_ms: Option<f32>,
    pub shown_at: ShownAt,
    /// How fast this second's large pictures arrived, from their first packet to the last.
    pub large_kbps: Option<u32>,
    /// The device reports its temperature: [`Stats::thermal_level`] 0 means cool.
    pub thermal: bool,
    /// The router is known to leave its Wi-Fi channel this often (`channel_scan`).
    pub router_scan_ms: Option<u32>,
}

/// Bits a second of large pictures, from running totals: pictures of so many packets that their
/// own length says how fast the way is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LargePictures {
    bytes: u64,
    us: u64,
}

impl LargePictures {
    /// The speed since the last call, from the totals of bytes and microseconds so far.
    pub fn tick(&mut self, bytes: u64, us: u64) -> Option<u32> {
        let (new_bytes, new_us) = (bytes.saturating_sub(self.bytes), us.saturating_sub(self.us));
        (self.bytes, self.us) = (bytes, us);
        let kbps = new_bytes.saturating_mul(8_000).checked_div(new_us)?;
        u32::try_from(kbps).ok().filter(|&kbps| kbps > 0)
    }
}

/// The middle of many values in little memory: a count for each tenth of a millisecond up to 200 ms.
#[derive(Clone, Debug)]
struct Middle {
    counts: Vec<u32>,
    total: u32,
}

impl Default for Middle {
    fn default() -> Self {
        Self {
            counts: vec![0; 2_001],
            total: 0,
        }
    }
}

impl Middle {
    fn push(&mut self, ms: f32) {
        // Longer ones land in the last place: they are many, not exact.
        let at = ((ms * 10.0).round() as usize).min(self.counts.len() - 1);
        self.counts[at] += 1;
        self.total += 1;
    }

    fn get(&self) -> Option<f32> {
        if self.total < MIN_MEASURED {
            return None;
        }
        let mut seen = 0;
        let at = self.counts.iter().position(|count| {
            seen += count;
            seen * 2 >= self.total
        })?;
        Some(at as f32 / 10.0)
    }
}

/// A part of the stream that ran with one [`Setup`].
#[derive(Clone, Debug, Default)]
struct Part {
    setup: Setup,
    played_ms: u64,
    shown: Middle,
    shown_at: ShownAt,
    decode: Middle,
    /// Seconds with a moving picture that could tell, and those with missing pictures.
    moving: u32,
    uneven: u32,
    /// Seconds in which loss was judged, and those with any.
    judged: u32,
    lossy: u32,
    room: Vec<u32>,
    thermal: bool,
}

/// Turns a stream's ticks into its [`Record`]. A change during the stream starts a new part; the
/// longest one is the stream's.
#[derive(Clone, Debug, Default)]
pub struct Meter {
    first_ms: Option<u64>,
    /// What the stream began with, which is what the settings say.
    began: Option<Setup>,
    last_ms: u64,
    part: Part,
    longest: Option<Part>,
    /// Hot ticks in a row, and the stream's seconds when a long enough row began.
    hot_ticks: u32,
    hot_after: Option<u32>,
    router_scan_ms: Option<u32>,
}

fn share(part: u32, of: u32) -> Option<u16> {
    (of >= MIN_MEASURED).then(|| (u64::from(part) * 1000 / u64::from(of)) as u16)
}

impl Meter {
    /// One tick, about a second after the last, of a stream that runs with `setup`.
    pub fn tick(&mut self, stats: &Stats, extra: &Extra, setup: Setup) {
        let first = *self.first_ms.get_or_insert(stats.now_ms);
        self.began.get_or_insert(setup);
        let last = std::mem::replace(&mut self.last_ms, stats.now_ms);
        if setup != self.part.setup {
            let done = std::mem::replace(
                &mut self.part,
                Part {
                    setup,
                    ..Part::default()
                },
            );
            self.keep(done);
        }
        let hot = extra.thermal && stats.thermal_level >= HOT_LEVEL;
        self.hot_ticks = if hot { self.hot_ticks + 1 } else { 0 };
        if self.hot_ticks == HOT_SECONDS && self.hot_after.is_none() {
            let seconds = stats.now_ms.saturating_sub(first) / 1000;
            self.hot_after = Some((seconds as u32).saturating_sub(HOT_SECONDS));
        }
        self.router_scan_ms = extra.router_scan_ms.or(self.router_scan_ms);
        let part = &mut self.part;
        part.thermal |= extra.thermal;
        if stats.now_ms.saturating_sub(first) < WARMUP_MS || !stats.recent_video {
            return;
        }
        // Ticks pause in the background: a long gap is no played time.
        part.played_ms += stats.now_ms.saturating_sub(last).min(2_000);
        let lost = known(stats.loss_percent);
        if let Some(lost) = lost {
            part.judged += 1;
            part.lossy += u32::from(lost > 0.0);
        }
        if let Some(kbps) = extra.large_kbps
            && lost == Some(0.0)
            && part.room.len() < MAX_ROOM_SECONDS
        {
            part.room.push(kbps);
        }
        let Some(received) = known(stats.received_fps).filter(|fps| *fps >= MOVING_FPS) else {
            return;
        };
        if let Some(shown) = known(stats.shown_fps) {
            part.moving += 1;
            // More pictures than the stream's rate cannot all be shown, and need not.
            let wanted = received.min(stats.fps as f32);
            part.uneven += u32::from(shown < wanted * (1.0 - MISSING_SHARE));
        }
        if let Some(decode) = known(stats.decode_ms) {
            part.decode.push(decode);
        }
        if let Some(shown) = known(extra.shown_ms) {
            if part.shown_at != extra.shown_at {
                part.shown = Middle::default();
                part.shown_at = extra.shown_at;
            }
            part.shown.push(shown);
        }
    }

    fn keep(&mut self, part: Part) {
        if self
            .longest
            .as_ref()
            .is_none_or(|longest| part.played_ms > longest.played_ms)
        {
            self.longest = Some(part);
        }
    }

    /// The stream's numbers, or `None` when it was too short to say anything. The caller adds what
    /// only it knows: [`Record::ended`], [`Record::place`], [`Record::settings`], and
    /// [`Record::own_settings`] when the game has its own. Here it is set when the longest part ran
    /// with something changed during the stream, which nobody saved.
    pub fn finish(mut self) -> Option<Record> {
        let part = std::mem::take(&mut self.part);
        self.keep(part);
        let mut part = self.longest?;
        let seconds = u32::try_from(part.played_ms / 1_000).unwrap_or(u32::MAX);
        if seconds < MIN_SECONDS {
            return None;
        }
        part.room.sort_unstable();
        let room = (part.room.len() >= MIN_ROOM_SECONDS).then(|| part.room[part.room.len() / 4]);
        Some(Record {
            seconds,
            setup: part.setup,
            own_settings: self.began != Some(part.setup),
            shown_ms: part.shown.get(),
            shown_at: part.shown_at,
            decode_ms: part.decode.get(),
            uneven: share(part.uneven, part.moving),
            lossy: share(part.lossy, part.judged),
            room_kbps: room,
            heat: part.thermal.then_some(Heat {
                hot_after: self.hot_after,
            }),
            router_scan_ms: self.router_scan_ms,
            ..Record::default()
        })
    }
}

#[cfg(test)]
mod tests;
