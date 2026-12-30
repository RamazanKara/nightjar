//! How much sound waits at an output, learned from how late packets really come. For clients that
//! feed a queue the device takes from (desktop, Apple devices, LG TVs); Android's AAudio ring has
//! its own rule, `AudioBufferPolicy`.
//!
//! Each arriving packet has a margin: the sound that would be left if the device took its next
//! period just before the packet came. On-time packets sit at a steady margin, late ones below it.
//! The reserve holds what the second latest second of the last [`MEMORY`] needed, plus
//! [`SAFE_US`]: lateness that came back is jitter worth holding sound for, a single stall is
//! concealed and costs no delay afterwards. Older TVs also hold a single peak for this short
//! window, and keep repeated delays for up to two minutes. An output that cannot conceal uses the
//! latest second of the last [`MEMORY_SILENT`]. Several pauses above that limit within
//! [`LONG_WINDOW_US`] mean the network keeps doing it, and the reserve may grow as far as they are,
//! up to [`LONG_COVER_US`]; it shrinks back once they stop. Everything is measured against where
//! on-time packets sit, and what is remembered moves with them. So audio that never existed (a host
//! that lost sound in a stall) is not skipped twice, what piled up while the device paused is left
//! out within seconds, and a device clock slower than the host's shows as margin nobody needs,
//! which goes a packet at a time.
//!
//! Pure logic: times come in as microseconds of one monotonic clock.

use std::collections::VecDeque;

use crate::audio_memory::{Settled, Watch};

/// Seconds of packets remembered. Jitter that stops costs no delay after this long.
const MEMORY: usize = 20;
/// Older TVs pull a period at a time with unknown device phase. Keep evidence
/// of recurring delays, including the 90 s bursts on the TV replays.
const TV_MEMORY: usize = 120;
/// At a TV underrun, fill one SDL period plus a little headroom before the
/// next packet (rounded to whole Opus frames, within the 40 ms concealment cap).
pub const TV_RECOVERY_US: u32 = 15_000;
/// The same for an output that plays silence when it runs dry: a stall every few minutes is worth
/// remembering there.
const MEMORY_SILENT: usize = 600;
/// Seconds seen before a packet is skipped for waiting longer than anything needed. What
/// concealment put in is given back without waiting for them.
const SETTLE: usize = 8;
/// Kept beyond what was needed, for threads that wake late.
const SAFE_US: i64 = 2_500;
/// The most lateness sound is held for unless long pauses keep coming back. What a longer stall
/// lacks is concealed.
const COVER_US: i64 = 35_000;
/// The same for an output that plays silence instead. The recorded networks have packets 43 to
/// 47 ms late every few minutes.
const COVER_SILENT_US: i64 = 55_000;
/// The most lateness sound is held for when long pauses keep coming back. A Mac's peer-to-peer
/// Wi-Fi (`awdl0`) leaves the channel for 20 to 60 ms at a time; 80 ms covers those, and past it
/// the extra delay would be more than the pause it hides.
pub(crate) const LONG_COVER_US: i64 = 80_000;
/// Long pauses above the usual limit that came back within this long count as repeating. One
/// stall, and pauses minutes apart, stay at the usual limit.
const LONG_WINDOW_US: u64 = 20_000_000;
/// How many long pauses in [`LONG_WINDOW_US`] make them repeat: one is concealed, several in a
/// row are the network.
const LONG_GAPS: usize = 3;
/// How long a stream holds the level the last ones settled on ([`Reserve::start_at`]). Until then
/// one long pause is enough: that they repeat here is known.
const KNOWN_US: u64 = 2 * LONG_WINDOW_US;
/// How long after a gap, at most, packets that come at once are measured against the level at once.
const BURST_US: u64 = 150_000;
/// Packets further apart than this no longer come at once.
const LUMP_US: u64 = 3_000;
/// Lateness that comes back this soon is held for at once, before the seconds show it.
const RETURN_US: u64 = 5_000_000;
/// Seconds between two packets skipped for clock drift or jitter that stopped.
const TRIM_SECONDS: usize = 2;
/// Fewer packets than this say nothing about a second (a pause, the end of an outage).
const MIN_PACKETS: usize = 20;
/// Margins kept of one second: a packet a millisecond.
const MAX_PACKETS: usize = 1_000;
/// On-time packets a second this much below the usual level mean the level itself moved.
const MOVED_US: i64 = 2_000;
/// Seconds in a row this much above it that mean the same.
const UP_SECONDS: usize = 3;
/// Arrivals this soon after a lost packet waited for its repair and say nothing about the network.
const REPAIR_US: u64 = 10_000;
/// A host sends the packets of 10 ms together, so on-time margins vary by this much.
const HOST_PERIOD_US: i64 = 10_000;

/// What to do with a packet that arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Play,
    /// More sound waits than anything recent needed: decode the packet and leave it out.
    Skip,
}

/// "Sound buffer": how much sound waits at least, before the network asks for more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SoundBuffer {
    #[default]
    Automatic,
    Fixed20,
    Fixed40,
    Fixed60,
    Fixed80,
    Fixed120,
}

impl SoundBuffer {
    /// The row's order.
    pub const ALL: [Self; 6] = [
        Self::Automatic,
        Self::Fixed20,
        Self::Fixed40,
        Self::Fixed60,
        Self::Fixed80,
        Self::Fixed120,
    ];

    /// The least sound held, in milliseconds; 0 lets the network decide.
    pub fn floor_ms(self) -> u32 {
        match self {
            Self::Automatic => 0,
            Self::Fixed20 => 20,
            Self::Fixed40 => 40,
            Self::Fixed60 => 60,
            Self::Fixed80 => 80,
            Self::Fixed120 => 120,
        }
    }

    /// The least sound held, in microseconds.
    pub fn floor_us(self) -> u32 {
        self.floor_ms() * 1_000
    }
}

/// The margins of one second, against `Reserve::moved`.
#[derive(Clone, Copy, Debug)]
struct Second {
    /// The latest packet's within today's usual limit.
    low: i64,
    /// The latest packet's within [`LONG_COVER_US`].
    long: i64,
    /// Where on-time packets sat.
    top: i64,
    /// Larger than the ordinary spread of paired packets on an SDL pull.
    tv_burst: bool,
    /// Another independent burst preceded this one, or playback started
    /// with a multi-packet backlog before the TV had a chance to drain it.
    tv_pattern: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum History {
    Desktop,
    Tv,
    Silent,
}

impl History {
    fn seconds(self) -> usize {
        match self {
            Self::Desktop => MEMORY,
            Self::Tv => TV_MEMORY,
            Self::Silent => MEMORY_SILENT,
        }
    }
}

#[derive(Debug)]
pub struct Reserve {
    packet_us: i64,
    device_us: i64,
    history: History,
    /// The least and the most lateness sound is held for.
    least_us: i64,
    cover_us: i64,
    /// "Sound buffer": the least sound is held for, in microseconds; 0 leaves it to the network.
    floor_us: i64,
    /// The level the last streams settled on, held until then (None before the first packet); 0
    /// when there is none, or none any more.
    known_us: i64,
    known_until: Option<u64>,
    /// What this stream settles on, and the last of it the caller has not taken.
    watch: Watch,
    settled: Option<Settled>,
    /// Long pauses above `cover_us` that came back, oldest first: when and how late.
    long_gaps: VecDeque<(u64, i64)>,
    /// They came back often enough once, and none has been missing for long since.
    long_repeats: bool,
    /// Sound still waits for them, during and after that time.
    long_ebbs: bool,
    seconds: VecDeque<Second>,
    /// This second's margins, against `moved`.
    margins: Vec<i64>,
    second_at: Option<u64>,
    /// What skipping and concealing did to the margins so far. Margins are kept without it, so
    /// an edit moves all of them at once.
    moved: i64,
    trimmed: bool,
    /// How far late packets come below on-time ones.
    lateness_us: i64,
    since_trim: usize,
    /// Packets to leave out as soon as they are not late themselves.
    trim: u32,
    /// Seconds in a row whose on-time packets sat above the usual level.
    above: usize,
    /// How much was put in, less the lost packets whose time that was.
    filled_us: i64,
    /// Sound was put in since a packet last arrived: what comes next may be a burst.
    gap: bool,
    burst_until: u64,
    /// The packets coming at once now began later than sound could ever be held for.
    hopeless: bool,
    /// When the last packet arrived.
    last_at: u64,
    ignore_until: u64,
    /// When the device last ran dry, and how late the packet after it was.
    last_gap: Option<(u64, i64)>,
    /// The lateness of gaps that came back, held for until then.
    hold_us: i64,
    hold_until: u64,
}

impl Reserve {
    /// `packet_us` of sound in a packet, and how much the device takes at once.
    pub fn new(packet_us: u32, device_us: u32) -> Self {
        Self::with_memory(packet_us, device_us, History::Desktop)
    }

    /// For an output that plays silence when it runs dry: one late second is enough to learn
    /// from, and it is remembered for longer. Sound is held for `least_us` of lateness at least.
    pub fn without_concealment(packet_us: u32, device_us: u32, least_us: u32) -> Self {
        Self::with_peaks(packet_us, device_us, least_us, History::Silent)
    }

    /// Older LG TVs using the SDL pull callback.
    pub fn for_tv(packet_us: u32, device_us: u32, least_us: u32) -> Self {
        Self::with_peaks(packet_us, device_us, least_us, History::Tv)
    }

    fn with_peaks(packet_us: u32, device_us: u32, least_us: u32, history: History) -> Self {
        let mut reserve = Self::with_memory(packet_us, device_us, history);
        reserve.cover_us = COVER_SILENT_US;
        reserve.least_us = i64::from(least_us).min(COVER_SILENT_US);
        reserve.lateness_us = reserve.lateness_us.max(reserve.least_us);
        reserve
    }

    fn with_memory(packet_us: u32, device_us: u32, history: History) -> Self {
        Self {
            packet_us: i64::from(packet_us.max(1)),
            device_us: i64::from(device_us),
            history,
            least_us: 0,
            cover_us: COVER_US,
            floor_us: 0,
            known_us: 0,
            known_until: None,
            watch: Watch::new(COVER_US as u32),
            settled: None,
            long_gaps: VecDeque::with_capacity(LONG_GAPS),
            long_repeats: false,
            long_ebbs: false,
            seconds: VecDeque::with_capacity(history.seconds()),
            margins: Vec::with_capacity(MAX_PACKETS),
            second_at: None,
            moved: 0,
            trimmed: false,
            lateness_us: HOST_PERIOD_US / 2,
            since_trim: 0,
            trim: 0,
            above: 0,
            filled_us: 0,
            gap: false,
            burst_until: 0,
            hopeless: false,
            last_at: 0,
            ignore_until: 0,
            last_gap: None,
            hold_us: 0,
            hold_until: 0,
        }
    }

    /// The output now takes `device_us` at once (it was opened again, or moved).
    pub fn set_device(&mut self, device_us: u32) {
        self.device_us = i64::from(device_us);
    }

    /// The "Sound buffer" floor: sound waits at least this long, and still grows when the network
    /// needs it. Zero leaves it to the network alone.
    pub fn set_floor_us(&mut self, floor_us: u32) {
        self.floor_us = i64::from(floor_us);
    }

    /// The next packet begins a stream, or plays on another output, where sound settled on
    /// `level_us` before (`audio_memory`); 0 when nothing is known. It is held for the first
    /// [`KNOWN_US`]; by then this stream's own pauses keep the reserve up, or it goes a packet at
    /// a time. "Sound buffer" says how much to hold by itself, and an output that cannot conceal
    /// has its own rule.
    pub fn start_at(&mut self, level_us: u32) {
        let level = i64::from(level_us).min(LONG_COVER_US);
        let usable =
            self.history == History::Desktop && self.floor_us == 0 && level > self.cover_us;
        self.known_us = if usable { level } else { 0 };
        self.known_until = None;
        self.long_ebbs |= usable;
        self.watch.restart();
        self.settled = None;
    }

    /// Whether playback starts at [`Self::level_us`] instead of the output's own least.
    pub fn starts_at_level(&self) -> bool {
        self.held_us() > 0
    }

    /// What this stream settled on since the last call, for `audio_memory::Memory`.
    pub fn take_settled(&mut self) -> Option<Settled> {
        self.settled.take()
    }

    /// The least sound is held for, whatever the network needs.
    fn held_us(&self) -> i64 {
        self.floor_us.max(self.known_us)
    }

    /// The lateness sound is held for now.
    pub fn lateness_us(&self) -> u32 {
        self.lateness_us.max(self.held_us()) as u32
    }

    /// How much sound should wait, this packet included, when an output that ran dry starts
    /// again.
    pub fn level_us(&self, now_us: u64) -> u32 {
        (self.needed_us(now_us) + self.device_us) as u32
    }

    /// Whether long pauses keep coming back: [`LONG_GAPS`] of them within [`LONG_WINDOW_US`], and
    /// from then on for as long as another comes within it.
    fn long_repeated(&self, now_us: u64) -> bool {
        self.long_repeats
            && self
                .long_gaps
                .back()
                .is_some_and(|&(at, _)| now_us.saturating_sub(at) <= LONG_WINDOW_US)
    }

    /// The most lateness sound may wait for, before [`SAFE_US`]: what waits beyond it is left out
    /// at once. What long pauses needed goes a packet at a time after them ([`Self::long_ebbs`]).
    fn max_lateness(&self, now_us: u64) -> i64 {
        let cover = if self.long_ebbs {
            LONG_COVER_US
        } else {
            self.cover(now_us)
        };
        cover.max(self.held_us())
    }

    /// The most lateness the network may teach, before the floor is applied.
    fn cover(&self, now_us: u64) -> i64 {
        if self.long_repeated(now_us) {
            LONG_COVER_US
        } else {
            self.cover_us
        }
    }

    /// The margin on-time packets should have.
    fn needed_us(&self, now_us: u64) -> i64 {
        let held = if now_us < self.hold_until {
            self.hold_us
        } else {
            0
        };
        self.lateness_us.max(self.held_us()).max(held) + SAFE_US
    }

    /// A packet arrived with `waiting_us` of sound queued before it. `since_take_us` is how long
    /// ago the device last took a period, None when the output does not tell (then as long as it
    /// can be).
    pub fn arrived(&mut self, now_us: u64, waiting_us: u32, since_take_us: Option<u64>) -> Step {
        let limit = self.max_lateness(now_us);
        let taken = since_take_us.map_or(self.device_us, |us| {
            i64::try_from(us).unwrap_or(limit).min(limit)
        });
        let margin = i64::from(waiting_us) - taken;
        let second_at = *self.second_at.get_or_insert(now_us);
        if now_us.saturating_sub(second_at) >= 1_000_000 {
            self.end_second(now_us);
            self.second_at = Some(now_us);
        }
        if std::mem::take(&mut self.gap) {
            self.burst_until = now_us + BURST_US;
            self.filled_us = 0;
            if now_us >= self.ignore_until {
                self.gap_ended(now_us, margin);
            }
        } else if now_us.saturating_sub(self.last_at) > LUMP_US {
            self.burst_until = 0;
            self.hopeless = false;
        }
        self.last_at = now_us;
        if now_us >= self.ignore_until && !self.hopeless && self.margins.len() < MAX_PACKETS {
            self.margins.push(margin - self.moved);
        }
        let needed = self.needed_us(now_us);
        let skip =
            if margin >= self.max_lateness(now_us) + SAFE_US + HOST_PERIOD_US + self.packet_us {
                true
            } else if now_us < self.burst_until {
                margin >= needed + self.packet_us
            } else if self.trim > 0 && margin >= needed {
                self.trim -= 1;
                true
            } else {
                false
            };
        if !skip {
            return Step::Play;
        }
        self.moved -= self.packet_us;
        self.trimmed = true;
        Step::Skip
    }

    /// A packet with this margin ended a gap. The lateness two gaps in a row had in common is
    /// held for at once; without concealment, that of the first. After a stall that no reserve
    /// covers, the last packets of the backlog look like ones it would: they teach nothing.
    fn gap_ended(&mut self, now_us: u64, margin: i64) {
        self.hopeless = false;
        let Some(top) = self
            .usual_top()
            .or_else(|| self.margins.iter().copied().max())
        else {
            return;
        };
        let late = top + self.moved - margin;
        let cover = self.cover(now_us);
        // An 80 ms pause can look a host period later at the head of a batch.
        // Keep its arrivals measurable even before the long reserve is enabled.
        self.hopeless = late > (2 * cover).max(LONG_COVER_US + HOST_PERIOD_US);
        if !(1..=cover + self.packet_us).contains(&late) {
            return;
        }
        if self.long_repeated(now_us) {
            let target = self
                .long_gaps
                .iter()
                .map(|&(_, late)| late)
                .max()
                .unwrap_or(late)
                .min(cover);
            let mut hold = target;
            if now_us < self.hold_until {
                hold = hold.max(self.hold_us);
            }
            self.hold_us = hold;
            self.hold_until = now_us + RETURN_US;
        } else {
            let before = self
                .last_gap
                .filter(|(at, _)| now_us.saturating_sub(*at) <= RETURN_US)
                .map(|(_, late)| late)
                .or((self.history != History::Desktop).then_some(late));
            if let Some(before) = before {
                let mut hold = late.min(before).min(cover);
                if now_us < self.hold_until {
                    hold = hold.max(self.hold_us);
                }
                self.hold_us = hold;
                self.hold_until = now_us + RETURN_US;
            }
        }
        self.last_gap = Some((now_us, late));
    }

    /// A packet was lost for good. Play its concealment, or skip it when what played while the
    /// device waited for it already filled its time. The packets that waited with it teach
    /// nothing.
    pub fn lost(&mut self, now_us: u64) -> Step {
        self.ignore_until = now_us + REPAIR_US;
        if self.filled_us < self.packet_us {
            return Step::Play;
        }
        self.filled_us -= self.packet_us;
        self.moved -= self.packet_us;
        Step::Skip
    }

    /// A packet was lost for good while silence played: its time passed without it.
    pub fn passed(&mut self) {
        self.moved -= self.packet_us;
    }

    /// The device ran dry and `us` of concealment or silence played instead.
    pub fn filled(&mut self, us: u32) {
        self.moved += i64::from(us);
        self.filled_us += i64::from(us);
        self.gap = true;
    }

    /// Playback starts from nothing (another output, a stop). The levels are gone; the lateness
    /// last learned stands until a new second is in.
    pub fn restart(&mut self) {
        self.seconds.clear();
        self.margins.clear();
        self.second_at = None;
        self.moved = 0;
        self.trimmed = false;
        self.since_trim = 0;
        self.trim = 0;
        self.above = 0;
        self.filled_us = 0;
        self.gap = false;
        self.burst_until = 0;
        self.hopeless = false;
        self.ignore_until = 0;
        self.last_gap = None;
        self.hold_until = 0;
        self.long_gaps.clear();
        self.long_repeats = false;
        self.long_ebbs = self.known_us > 0;
        self.watch.restart();
    }

    fn end_second(&mut self, now_us: u64) {
        if self.known_us > 0 && now_us > *self.known_until.get_or_insert(now_us + KNOWN_US) {
            self.known_us = 0;
        }
        let trimmed = std::mem::take(&mut self.trimmed);
        if self.margins.len() < MIN_PACKETS {
            self.margins.clear();
            return;
        }
        // The high end, not the highest: Windows hands a host two periods a slot early about
        // twice a second (nightjar#74).
        let first = self.margins[0];
        let at = self.margins.len() * 9 / 10;
        let top = *self.margins.select_nth_unstable(at).1;
        let mut jumped = false;
        let mut piled = 0;
        if let Some(usual) = self.usual_top() {
            let up = usual + MOVED_US;
            self.above = if top > up { self.above + 1 } else { 0 };
            if top < usual - MOVED_US {
                // The level moved down for good: the host lost sound, or the path got longer.
                // What late packets needed is still what they need, below the new level.
                self.move_level(top - usual, i64::MAX);
            } else if self.above >= UP_SECONDS {
                // It stayed up: the device paused and sound piled up, or the path got shorter.
                self.above = 0;
                let recent = self.seconds.iter().rev().take(UP_SECONDS - 1);
                let level = recent.map(|second| second.top).fold(top, i64::min);
                let by = (level - usual).max(0);
                jumped = by >= self.packet_us;
                piled = by;
                self.move_level(by, up);
            }
        }
        let (low_limit, long_limit) = (
            self.cover_us + self.packet_us,
            LONG_COVER_US + self.packet_us,
        );
        let mut low = None;
        let mut long = None;
        for &margin in &self.margins {
            let gap = top - margin;
            if gap <= low_limit {
                low = Some(low.map_or(margin, |at: i64| at.min(margin)));
            }
            if gap <= long_limit {
                long = Some(long.map_or(margin, |at: i64| at.min(margin)));
            }
        }
        let low = low.unwrap_or(top);
        let long = long.unwrap_or(top);
        // Pauses above today's limit count only when they come back within the memory; a stall
        // longer than sound could ever hold still teaches nothing. A covered pause still shows
        // here as the queue it drained, so the reserve does not forget it while it works.
        // Expire before adding this second: an outage can skip every intervening tick.
        self.long_repeats = self.long_repeated(now_us);
        let late = top - long;
        let long_pause =
            late > self.cover_us + self.packet_us && late <= LONG_COVER_US + self.packet_us;
        if long_pause {
            if self.long_gaps.len() == LONG_GAPS {
                self.long_gaps.pop_front();
            }
            self.long_gaps.push_back((now_us, late));
            self.long_repeats |= self.known_us > 0
                || (self.long_gaps.len() == LONG_GAPS
                    && self
                        .long_gaps
                        .front()
                        .is_some_and(|&(at, _)| now_us.saturating_sub(at) <= LONG_WINDOW_US));
        }
        self.margins.clear();
        if self.seconds.len() == self.history.seconds() {
            self.seconds.pop_front();
        }
        // The second packet of a pair adds a whole packet to the spread
        // caused by the unknown phase of one device pull. Neither is jitter.
        // Ignore the queue's own trims, but keep a backlog present from the
        // very first pull. It can span several host periods (even on a LAN).
        let spread = self.device_us + self.packet_us;
        let startup = self.seconds.is_empty() && top - first > spread;
        let tv_burst = self.history == History::Tv && (startup || (!trimmed && top - low > spread));
        let tv_pattern =
            tv_burst && (startup || self.seconds.iter().rev().skip(1).any(|s| s.tv_burst));
        self.seconds.push_back(Second {
            low,
            long,
            top,
            tv_burst,
            tv_pattern,
        });
        self.since_trim += 1;

        let long_repeated = self.long_repeats;
        if long_repeated || self.known_us > 0 {
            self.long_ebbs = true;
        } else {
            // Back at the usual limit or at "Sound buffer", or it never got above them.
            let rest = self.cover_us.max(self.floor_us);
            self.long_ebbs &= top + self.moved > rest + SAFE_US + HOST_PERIOD_US;
        }
        let (Some(usual), Some(needed)) = (self.usual_top(), self.needed_low(long_repeated)) else {
            return;
        };
        let cover = self.cover(now_us);
        self.lateness_us = (usual - needed).clamp(self.least_us, cover);
        // At a slower cadence only one pause may still be in the seconds above. While the
        // pattern lasts, keep what the last two pauses had in common, never a lone peak.
        if long_repeated && self.history == History::Desktop {
            let shared = self
                .long_gaps
                .iter()
                .rev()
                .take(2)
                .map(|&(_, late)| late)
                .min()
                .unwrap_or(0);
            self.lateness_us = self.lateness_us.max(shared.min(cover));
        }
        if self.history == History::Desktop && self.floor_us == 0 {
            let settled = self.watch.second(self.lateness_us as u32, long_pause);
            self.settled = settled.or(self.settled);
        }
        let spare = usual + self.moved - self.needed_us(now_us);
        if spare < self.packet_us {
            self.trim = 0;
        } else if self.history == History::Desktop
            && !jumped
            && self.seconds.len() < SETTLE
            && self.moved >= self.packet_us
        {
            // Concealment put it there, not the network: no reason to wait until the rest is known.
            self.trim = 1;
            self.since_trim = 0;
        } else if jumped || (self.seconds.len() >= SETTLE && self.since_trim >= TRIM_SECONDS) {
            // What piled up in a pause goes at once, everything else a packet at a time, also what
            // long pauses still held then.
            self.trim = if jumped {
                let at_once = if self.long_ebbs {
                    spare.min(piled)
                } else {
                    spare
                };
                (at_once / self.packet_us) as u32
            } else {
                1
            };
            self.since_trim = 0;
        }
    }

    /// Moves the remembered seconds whose on-time packets sat no higher than `highest`.
    fn move_level(&mut self, by: i64, highest: i64) {
        for second in &mut self.seconds {
            if second.top <= highest {
                second.low += by;
                second.long += by;
                second.top += by;
            }
        }
    }

    /// Where on-time packets sat in the middle one of the remembered seconds.
    fn usual_top(&self) -> Option<i64> {
        if self.seconds.is_empty() {
            return None;
        }
        let mut tops = [0; MEMORY_SILENT];
        for (top, second) in tops.iter_mut().zip(&self.seconds) {
            *top = second.top;
        }
        let tops = &mut tops[..self.seconds.len()];
        let middle = tops.len() / 2;
        Some(*tops.select_nth_unstable(middle).1)
    }

    /// How low the margin falls when a delay comes back. One stall can straddle
    /// two seconds, so neighbours of the latest do not count.
    fn needed_low(&self, long: bool) -> Option<i64> {
        let low = |second: &Second| if long { second.long } else { second.low };
        let latest = (0..self.seconds.len()).min_by_key(|&i| low(&self.seconds[i]))?;
        // A recurring TV burst can be 90 s apart. Remember that it
        // recurred even when its predecessor leaves the two-minute window.
        if self.history == History::Silent
            || (self.history == History::Tv
                && (self.seconds.len() - latest <= MEMORY
                    || self.seconds.iter().any(|s| s.tv_pattern)))
        {
            return Some(low(&self.seconds[latest]));
        }
        self.seconds
            .iter()
            .enumerate()
            .filter(|(i, _)| i.abs_diff(latest) > 1)
            .map(|(_, second)| low(second))
            .min()
            .or(Some(low(&self.seconds[latest])))
    }
}

/// One audio sample a [`Splice`] can mix.
pub trait Sample: Copy {
    /// `from` at 0, `to` at 1.
    fn mix(from: Self, to: Self, at: f32) -> Self;
}

impl Sample for f32 {
    fn mix(from: Self, to: Self, at: f32) -> Self {
        to * at + from * (1.0 - at)
    }
}

impl Sample for i16 {
    fn mix(from: Self, to: Self, at: f32) -> Self {
        f32::mix(f32::from(from), f32::from(to), at).round() as i16
    }
}

/// Hides where packets were left out: the first one's start, which goes on from what already
/// played, fades into whatever plays next.
#[derive(Debug, Default)]
pub struct Splice<T> {
    head: Vec<T>,
}

impl<T: Sample> Splice<T> {
    /// A packet was left out; `start` is the beginning of its sound (interleaved), as long as the
    /// fade should be. Of several in a row only the first goes on from what played.
    pub fn skipped(&mut self, start: &[T]) {
        if self.head.is_empty() {
            self.head.extend_from_slice(start);
        }
    }

    /// Fades into `pcm`, the next sound to play.
    pub fn join(&mut self, pcm: &mut [T], channels: usize) {
        let channels = channels.max(1);
        let frames = self.head.len().min(pcm.len()) / channels;
        if frames > 0 {
            let step = 1.0 / frames as f32;
            for (frame, (to, from)) in pcm
                .chunks_exact_mut(channels)
                .zip(self.head.chunks_exact(channels))
                .take(frames)
                .enumerate()
            {
                let at = frame as f32 * step;
                for (sample, &from) in to.iter_mut().zip(from) {
                    *sample = T::mix(from, *sample, at);
                }
            }
        }
        self.head.clear();
    }

    /// Silence or another output comes next: nothing to fade from.
    pub fn clear(&mut self) {
        self.head.clear();
    }
}

#[cfg(test)]
mod tests;
