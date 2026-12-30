//! Local launch evidence. Choose one measured, negotiable combination or leave Auto alone.
pub use crate::simple_profile::{Codec, Pacing};
use serde::{Deserialize, Serialize};

mod bridge;
pub mod facts;
mod faster;
mod history;
mod paths;
mod store;
#[cfg(test)]
mod tests;
pub use store::*;

pub const VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Output {
    Direct,
    Vulkan,
    OpenGl,
    Native,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Path {
    pub mode: Mode,
    pub output: Output,
    pub pacing: Pacing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stream {
    pub path: Path,
    pub kbps: u32,
    pub packet_bytes: u16,
    pub fec_percent: u8,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sample {
    pub path: Path,
    pub frames: u32,
    pub decode_us: u32,
    /// Difference between median and p95.
    pub spread_us: u32,
    pub output_p95_us: u32,
    pub missed_per_mille: u16,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Device {
    pub refresh_millihz: u32,
    pub hot: bool,
    pub low_battery: bool,
    pub sound_path: Option<String>,
    pub sound_delay_us: Option<u32>,
    pub samples: Vec<Sample>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Link {
    pub usable_kbps: u32,
    pub burst_bytes: u32,
    pub jitter_p95_us: u32,
    pub loss_per_mille: u16,
    pub packet_bytes: u16,
    pub metered: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Encoder {
    pub mode: Mode,
    pub encode_p95_us: u32,
    pub max_kbps: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    pub device: String,
    pub screen: String,
    pub system: String,
    pub app: String,
    pub pc: String,
    pub network: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub version: u32,
    pub key: Key,
    pub device_at: u64,
    pub link_at: u64,
    pub pc_at: u64,
    pub device: Device,
    pub link: Option<Link>,
    pub pc: Option<Vec<Encoder>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Row {
    Codec,
    Size,
    Fps,
    Kbps,
    Pacing,
    Output,
    Packet,
    Fec,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub now: u64,
    pub key: Key,
    pub record: Record,
    /// Today's resolved launch, including manual choices. Never written back.
    pub baseline: Stream,
    pub fixed: Vec<Row>,
    /// Already legal for this display, host, picture format and transport.
    pub candidates: Vec<Stream>,
    pub enabled: bool,
    pub blocked_until: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    FrameBudget,
    LinkBudget,
    FewerMisses,
    Faster,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    Unknown,
    High,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Decision {
    pub confidence: Confidence,
    pub stream: Option<Stream>,
    /// Only these Auto rows change together. They share the limiting measurement.
    pub rows: Vec<Row>,
    pub reason: Option<Reason>,
    pub before: u64,
    pub after: u64,
    pub limit: u64,
}

fn changes(a: Stream, b: Stream) -> Vec<Row> {
    let (x, y) = (a.path.mode, b.path.mode);
    [
        (Row::Codec, x.codec != y.codec),
        (Row::Size, (x.width, x.height) != (y.width, y.height)),
        (Row::Fps, x.fps != y.fps),
        (Row::Kbps, a.kbps != b.kbps),
        (Row::Pacing, a.path.pacing != b.path.pacing),
        (Row::Output, a.path.output != b.path.output),
        (Row::Packet, a.packet_bytes != b.packet_bytes),
        (Row::Fec, a.fec_percent != b.fec_percent),
    ]
    .into_iter()
    .filter_map(|(row, changed)| changed.then_some(row))
    .collect()
}

struct Cost {
    spread: u32,
    time: u64,
    wire: u64,
    misses: u64,
    budget: u64,
}

fn cost(r: &Record, s: Stream) -> Option<Cost> {
    let link = r.link.as_ref()?;
    let m = s.path.mode;
    let sample = r.device.samples.iter().find(|d| d.path == s.path)?;
    let pc = r.pc.as_ref()?.iter().find(|e| e.mode == m)?;
    if m.codec == Codec::Auto
        || !(1..=16384).contains(&m.width)
        || !(1..=16384).contains(&m.height)
        || !(1..=1000).contains(&m.fps)
        || m.fps * 999 > r.device.refresh_millihz
        || sample.frames < 60
        || sample.decode_us == 0
        || sample.output_p95_us == 0
        || pc.encode_p95_us == 0
        || sample.missed_per_mille > 1000
        || s.fec_percent > 100
        || s.kbps == 0
        || s.kbps > pc.max_kbps
        || s.kbps > crate::bitrate::MAX_BITRATE_KBPS
        || s.packet_bytes < 512
        || s.packet_bytes > link.packet_bytes
    {
        return None;
    }
    let time = [
        sample.decode_us,
        sample.spread_us,
        sample.output_p95_us,
        pc.encode_p95_us,
        link.jitter_p95_us,
    ]
    .into_iter()
    .map(u64::from)
    .sum();
    Some(Cost {
        spread: sample.spread_us,
        time,
        wire: (u64::from(s.kbps) * (100 + u64::from(s.fec_percent))).div_ceil(100),
        misses: sample.missed_per_mille.into(),
        budget: 1_000_000 / u64::from(m.fps),
    })
}

fn fresh(now: u64, at: u64, age: u64) -> bool {
    now.checked_sub(at).is_some_and(|a| a <= age)
}

fn choose(q: &Request, paired: Option<(&[Sample], &[Sample])>) -> Option<Decision> {
    let r = &q.record;
    let k = &q.key;
    if !q.enabled
        || q.now < q.blocked_until
        || r.version != VERSION
        || &r.key != k
        || [&k.device, &k.screen, &k.system, &k.app, &k.pc, &k.network]
            .iter()
            .any(|s| s.trim().is_empty())
        || !fresh(q.now, r.device_at, 30 * 86400)
        || r.device.hot
        || r.device.low_battery
    {
        return None;
    }
    rescue(q).or_else(|| faster::choose(q, paired))
}

fn rescue(q: &Request) -> Option<Decision> {
    let r = &q.record;
    let link = r.link.as_ref()?;
    if !fresh(q.now, r.link_at, 600)
        || !fresh(q.now, r.pc_at, 86400)
        || link.metered
        || link.loss_per_mille > 5
    {
        return None;
    }
    let base = q.baseline;
    let old = cost(r, base)?;
    let cap = u64::from(link.usable_kbps) * 8 / 10;
    let (reason, before, limit) = if old.wire > cap {
        (Reason::LinkBudget, old.wire, cap)
    } else if old.time > old.budget {
        (Reason::FrameBudget, old.time, old.budget)
    } else if old.misses >= 30 {
        (Reason::FewerMisses, old.misses, 10)
    } else {
        return None;
    };
    q.candidates
        .iter()
        .filter_map(|&s| {
            let rows = changes(base, s);
            let c = cost(r, s)?;
            let m = s.path.mode;
            let b = base.path.mode;
            if rows.iter().any(|row| q.fixed.contains(row))
                || rows.is_empty()
                || (rows.contains(&Row::Codec) && m.codec == Codec::H264)
                || c.misses > old.misses
                || (rows.contains(&Row::Pacing) && c.spread > old.spread)
                || c.time * 10 > c.budget * 8
                || c.wire > cap
                || c.misses > 10
                || c.wire * 1000 > u64::from(link.burst_bytes) * 8 * u64::from(m.fps)
                || s.kbps > base.kbps
                || s.fec_percent < base.fec_percent
                || m.width > b.width
                || m.height > b.height
                || m.fps > b.fps
                || s.kbps < crate::bitrate::default_kbps(m.width, m.height, m.fps) / 2
            {
                return None;
            }
            let after = match reason {
                Reason::FrameBudget => c.time,
                Reason::LinkBudget => c.wire,
                Reason::FewerMisses => c.misses,
                Reason::Faster => c.time,
            };
            let score = (
                m.fps,
                m.width * m.height,
                s.kbps,
                std::cmp::Reverse(rows.len()),
                std::cmp::Reverse(c.time),
            );
            Some((
                score,
                Decision {
                    confidence: Confidence::High,
                    stream: Some(s),
                    rows,
                    reason: Some(reason),
                    before,
                    after,
                    limit,
                },
            ))
        })
        .max_by_key(|(score, _)| *score)
        .map(|(_, d)| d)
}

pub fn decide(q: &Request) -> Decision {
    choose(q, None).unwrap_or(Decision {
        confidence: Confidence::Unknown,
        stream: None,
        rows: vec![],
        reason: None,
        before: 0,
        after: 0,
        limit: 0,
    })
}

pub fn call(json: &str) -> String {
    if let Some(response) = bridge::call(json) {
        return response;
    }
    serde_json::from_str::<Request>(json)
        .map(|q| decide(&q))
        .map_or_else(
            |_| "null".into(),
            |d| serde_json::to_string(&d).unwrap_or_else(|_| "null".into()),
        )
}

/// One trial per key and pair of complete streams. Feed independent, matched sessions only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    pub evidence: i8,
    pub blocked_until: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Win,
    Tie,
    Loss,
    Regression,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Observe,
    Keep,
    Undo,
    Blocked,
}

impl Trial {
    /// Sequential sign test: each win doubles the odds (2/3 versus 1/3).
    /// A serious regression bypasses the test even after acceptance.
    pub fn observe(&mut self, now: u64, outcome: Outcome) -> Action {
        if now < self.blocked_until {
            return Action::Blocked;
        }
        self.evidence = self
            .evidence
            .saturating_add(match outcome {
                Outcome::Win => 1,
                Outcome::Loss => -1,
                _ => 0,
            })
            .clamp(-3, 3);
        if outcome == Outcome::Regression || self.evidence <= -3 {
            self.evidence = 0;
            self.blocked_until = now.saturating_add(7 * 86400);
            Action::Undo
        } else if self.evidence == 3 {
            Action::Keep
        } else {
            Action::Observe
        }
    }
}
