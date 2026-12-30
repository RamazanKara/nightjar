//! The reserve on recorded networks, against the rules the desktop and the LG TVs had before.
//! `cargo test -p nightjar-policy audio_reserve -- --nocapture` prints the table.

use super::*;
use crate::audio_memory::Settled;

const PACKET: i64 = 5_000;
/// The longest gap the desktop conceals.
const CONCEAL: i64 = 40_000;

/// A small repeatable generator: the same run on every machine.
struct Random(u64);

impl Random {
    /// 0 to 1.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn up_to(&mut self, us: i64) -> i64 {
        (self.next() * us as f64) as i64
    }
}

/// The extra delay each frame of a recorded stream had, as (stream time, delay).
fn recorded(text: &str) -> Vec<(i64, i64)> {
    let (mut sent, mut received) = (0.0, 0.0);
    let all: Vec<(f64, f64)> = text
        .lines()
        .filter(|line| !line.starts_with(['#', 'f']))
        .filter_map(|line| line.split_once(' '))
        .map(|(ticks, us)| {
            sent += ticks.parse::<f64>().unwrap() * 1000.0 / 90.0;
            received += us.parse::<f64>().unwrap();
            (sent, received - sent)
        })
        // The recordings begin with the decoder's start.
        .skip(20)
        .collect();
    (0..all.len())
        .map(|i| {
            let near = &all[i.saturating_sub(240)..(i + 240).min(all.len())];
            let low = near.iter().map(|(_, d)| *d).fold(f64::MAX, f64::min);
            ((all[i].0 - all[0].0) as i64, (all[i].1 - low) as i64)
        })
        .collect()
}

fn wifi() -> Vec<(i64, i64)> {
    recorded(include_str!("../../tests/arrivals/wifi-bursts-hevc-60.txt"))
}

fn game_start() -> Vec<(i64, i64)> {
    recorded(include_str!("../../tests/arrivals/clean-hevc-120.txt"))
}

/// The host's thread is stuck for `held` ms every `every` ms, and Windows drops `lost` ms of it.
#[derive(Clone, Copy)]
struct Stall {
    every: i64,
    held: i64,
    lost: i64,
}

#[derive(Default)]
struct Link<'a> {
    network: &'a [(i64, i64)],
    loss: f64,
    stall: Option<Stall>,
    /// From here on (ms), four packets every 20 ms instead of two every 10 (nightjar#68).
    pairs_of_pairs_from: Option<i64>,
}

struct Packet {
    at: i64,
    lost: bool,
    /// Its place in the sound.
    sound: i64,
}

/// What the receiver hands on for `seconds` of sound: pairs of 5 ms packets every 10 ms, twice a
/// second two pairs a slot early (nightjar#74), through the 4+2 blocks and in order.
fn stream(seconds: i64, link: &Link) -> Vec<Packet> {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let (mut frame, mut passes, mut last) = (0, 0, 0);
    let mut sent: Vec<(i64, i64)> = Vec::new();
    for pair in 0..seconds * 100 {
        let slot = if matches!(pair % 50, 20 | 21) {
            pair - 1
        } else {
            pair
        };
        let mut at = slot * 10_000 + random.up_to(600);
        if let Some(stall) = link.stall {
            let phase = pair % (stall.every / 10);
            if phase < stall.lost / 10 {
                continue;
            }
            if phase < stall.held / 10 {
                at = (pair - phase) * 10_000 + stall.held * 1000 + random.up_to(600);
            }
        }
        if link
            .pairs_of_pairs_from
            .is_some_and(|from| pair * 10 >= from)
            && pair % 2 == 0
        {
            at += 10_000 + if pair % 26 == 0 { 3_000 } else { 0 };
        }
        if let Some((end, _)) = link.network.last() {
            while link.network[frame].0 + passes < at {
                frame += 1;
                if frame == link.network.len() {
                    frame = 0;
                    passes += end + 16_000;
                }
            }
            at += link.network[frame].1;
        }
        last = last.max(at + random.up_to(300));
        sent.extend([(last, pair * 10_000), (last, pair * 10_000 + PACKET)]);
    }
    let mut out = Vec::new();
    let mut released = 0;
    for (n, block) in sent.as_chunks::<4>().0.iter().enumerate() {
        let came: [bool; 6] = std::array::from_fn(|_| random.next() >= link.loss);
        // The block is whole with any four of its six; the parity leaves with the last packet.
        let repaired = (0..6)
            .filter(|&i| came[i])
            .nth(3)
            .map(|i| block[i.min(3)].0);
        let given_up = sent.get(n * 4 + 4).map_or(block[3].0, |next| next.0);
        let mut hole = false;
        for (i, &(at, sound)) in block.iter().enumerate() {
            hole |= !came[i];
            released = released.max(if hole {
                repaired.unwrap_or(given_up).max(at)
            } else {
                at
            });
            out.push(Packet {
                at: released,
                lost: !came[i] && repaired.is_none(),
                sound,
            });
        }
    }
    out
}

/// What a rule does with a packet, or with a device that lacks sound. All in microseconds.
trait Rule {
    /// The sound put in the queue for a packet with `queued` before it.
    fn packet(&mut self, lost: bool, queued: i64, now: i64, since_take: i64) -> i64;
    /// The concealment for `lacks`; 0 plays silence.
    fn starve(&mut self, lacks: i64, now: i64) -> i64;
    /// Packets left out so far: with a jump in the sound, and faded.
    fn left_out(&self) -> (u32, u32);
}

/// The desktop's rules up to 8.0.1: a fixed lead, a debt of late packets, a minute's bursts.
struct Before {
    base: i64,
    least: i64,
    most: i64,
    queue: i64,
    lead: i64,
    clean: i64,
    owed: i64,
    run: i64,
    above: i64,
    since_starved: i64,
    bursts: bool,
    primed: bool,
    dry: bool,
    left_out: (u32, u32),
}

impl Before {
    fn new(device: i64) -> Self {
        let base = device.max(10_000);
        let queue = (2 * base + PACKET).max(40_000) + PACKET;
        Self {
            base,
            least: PACKET.max(device).min(base),
            most: (queue - base - 2 * PACKET).max(base),
            queue,
            lead: base,
            clean: 0,
            owed: 0,
            run: 0,
            above: 0,
            since_starved: i64::MAX / 2,
            bursts: false,
            primed: false,
            dry: false,
            left_out: (0, 0),
        }
    }
}

impl Rule for Before {
    fn packet(&mut self, lost: bool, queued: i64, _: i64, _: i64) -> i64 {
        if queued > self.queue {
            self.left_out.0 += 1;
            return 0;
        }
        self.since_starved += PACKET;
        if self.owed > 0 && lost {
            self.bursts = false;
            self.since_starved = i64::MAX / 2;
        }
        if self.owed > 0 {
            self.owed -= PACKET;
            self.clean = 0;
            if !self.bursts {
                self.left_out.0 += u32::from(!lost);
                return 0;
            }
        }
        if self.owed == 0 && self.since_starved >= 5_000_000 {
            self.bursts = false;
        }
        if lost || self.bursts {
            self.clean = 0;
            self.lead = self.lead.max(self.base);
        }
        let lead = if queued == 0 && (!self.primed || self.dry) {
            self.lead
        } else {
            0
        };
        if !lost && !self.dry && !self.bursts {
            if self.lead > self.base && queued < self.base {
                self.clean = 0;
            } else {
                self.clean += PACKET;
                if self.lead > self.base {
                    if self.clean >= 5_000_000 {
                        self.lead = (self.lead - PACKET).max(self.base);
                        self.clean = if self.lead > self.base { 3_000_000 } else { 0 };
                    }
                } else if self.clean >= 4_000_000 {
                    self.lead = self.least;
                }
            }
        }
        if !lost {
            self.above = if queued > self.lead + PACKET {
                self.above + PACKET
            } else {
                0
            };
            if self.above >= 2_000_000 {
                self.above = 0;
                self.run = 0;
                self.left_out.1 += 1;
                return 0;
            }
            self.run = 0;
            self.primed = true;
        }
        self.dry = false;
        lead + PACKET
    }

    fn starve(&mut self, lacks: i64, _: i64) -> i64 {
        if !self.primed {
            return 0;
        }
        self.clean = 0;
        self.lead = self.lead.max(self.base);
        let filled = (lacks as u64).div_ceil(PACKET as u64) as i64 * PACKET;
        let filled = filled.min((CONCEAL - self.run).max(0) / PACKET * PACKET);
        if filled == 0 {
            self.owed = 0;
            self.dry = true;
            return 0;
        }
        if self.run == 0 {
            self.bursts = self.since_starved < 5_000_000;
            self.since_starved = 0;
        }
        self.run += filled;
        if self.bursts {
            self.lead = (self.lead + filled).min(self.most);
            self.above = 0;
        }
        self.owed += filled;
        filled
    }

    fn left_out(&self) -> (u32, u32) {
        self.left_out
    }
}

/// The learned reserve on desktop and on the TV before and after SDL pull playback.
struct Learned {
    reserve: Reserve,
    device: i64,
    start: i64,
    knows_phase: bool,
    run: i64,
    primed: bool,
    dry_since: Option<i64>,
    skipping: bool,
    faded: u32,
}

impl Learned {
    fn new(device: i64) -> Self {
        Self::with(
            Reserve::new(PACKET as u32, device as u32),
            device,
            device.max(10_000),
            true,
        )
    }

    fn tv(device: i64) -> Self {
        Self::with(
            Reserve::without_concealment(PACKET as u32, device as u32, 22_000),
            device,
            35_000,
            false,
        )
    }

    fn tv_pull(device: i64) -> Self {
        Self::with(
            Reserve::for_tv(PACKET as u32, device as u32, 22_000),
            device,
            35_000,
            false,
        )
    }

    fn with(reserve: Reserve, device: i64, start: i64, knows_phase: bool) -> Self {
        Self {
            reserve,
            device,
            start,
            knows_phase,
            run: 0,
            primed: false,
            dry_since: None,
            skipping: false,
            faded: 0,
        }
    }
}

impl Rule for Learned {
    fn packet(&mut self, lost: bool, queued: i64, now: i64, since_take: i64) -> i64 {
        let at = now as u64;
        if !self.primed {
            self.primed = !lost;
            return self.start + PACKET;
        }
        if lost && self.dry_since.is_some() {
            self.reserve.passed();
            return 0;
        }
        let lead =
            if self.reserve.history == History::Tv && self.run > 0 && self.dry_since.is_none() {
                // The callback delivered exactly the deficit. The rest of the
                // whole Opus frames is in the FIFO in front of this packet.
                let blocks = (self.run + i64::from(TV_RECOVERY_US) + PACKET - 1) / PACKET;
                let made = (blocks * PACKET).min(CONCEAL);
                self.reserve.filled(made as u32);
                // Two consecutive loss notifications must not spend the
                // same callback's cover twice.
                made - std::mem::take(&mut self.run)
            } else {
                self.dry_since.take().map_or(0, |since| {
                    let level = i64::from(self.reserve.level_us(at)) - PACKET;
                    let lead = (level.max(self.device) - queued).max(0);
                    self.reserve.filled((now - since + lead) as u32);
                    lead
                })
            };
        let step = if lost {
            self.reserve.lost(at)
        } else {
            self.run = 0;
            // Both TV rules budget the entire device period.
            let since = (self.knows_phase && lead == 0).then_some(since_take as u64);
            self.reserve.arrived(at, (queued + lead) as u32, since)
        };
        if step == Step::Skip {
            self.faded += u32::from(!self.skipping && !lost);
            self.skipping |= !lost;
            // A TV callback has already queued the rest of the Opus frame
            // even if the arriving loss it covers is skipped.
            return if self.reserve.history == History::Tv {
                lead
            } else {
                0
            };
        }
        self.skipping = false;
        lead + PACKET
    }

    fn starve(&mut self, lacks: i64, now: i64) -> i64 {
        if !self.primed {
            return 0;
        }
        if self.reserve.history == History::Tv {
            let filled = lacks.min(CONCEAL - self.run);
            self.run += filled;
            if filled < lacks {
                self.dry_since.get_or_insert(now);
            }
            return filled;
        }
        let filled = (lacks as u64).div_ceil(PACKET as u64) as i64 * PACKET;
        let filled = filled.min((CONCEAL - self.run).max(0) / PACKET * PACKET);
        if filled == 0 || self.reserve.history == History::Silent {
            self.dry_since.get_or_insert(now);
            return 0;
        }
        self.run += filled;
        self.reserve.filled(filled as u32);
        filled
    }

    fn left_out(&self) -> (u32, u32) {
        (0, self.faded)
    }
}

/// A TV's queue up to 8.0.1: 40 ms before it starts, 80 ms at most, again after it ran dry.
#[derive(Default)]
struct TvBefore {
    waiting: i64,
    started: bool,
    dropping: bool,
    left_out: (u32, u32),
}

impl Rule for TvBefore {
    fn packet(&mut self, _: bool, queued: i64, _: i64, _: i64) -> i64 {
        if queued >= 80_000 {
            self.left_out.0 += u32::from(!self.dropping);
            self.dropping = true;
            return 0;
        }
        self.dropping = false;
        if self.started && queued == 0 {
            self.started = false;
        }
        if self.started {
            return PACKET;
        }
        self.waiting += PACKET;
        if self.waiting < 40_000 {
            return 0;
        }
        self.started = true;
        std::mem::take(&mut self.waiting)
    }

    fn starve(&mut self, _: i64, _: i64) -> i64 {
        0
    }

    fn left_out(&self) -> (u32, u32) {
        self.left_out
    }
}

/// What the player hears.
#[derive(Clone, Copy, Debug, Default)]
struct Heard {
    /// Times an hour the device ran dry, 100 ms apart at least.
    gaps: f64,
    /// Packets an hour left out with a jump in the sound, and faded.
    jumps: f64,
    fades: f64,
    /// Concealment and silence, in ms an hour.
    missing_ms: f64,
    /// Extra time queued on recovery (silence or the rest of the replacement frames).
    recovery_ms: f64,
    /// Only the part the callback could not fill.
    silent_ms: f64,
    /// From the host's send to the device's own buffer.
    delay_ms: f64,
}

/// Playback settles before it is measured.
const SETTLE_US: i64 = 20_000_000;

/// Plays `packets` on a device that takes `device` at a time on its own clock, `ppm` slower than
/// the host's, and measures from `from` on. `pause` is when the device stops, and for how long.
fn play(
    rule: &mut dyn Rule,
    packets: &[Packet],
    device: i64,
    ppm: f64,
    from: i64,
    mut pause: Option<(i64, i64)>,
) -> Heard {
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let period = device as f64 * (1.0 + ppm / 1e6);
    let (mut queued, mut taken, mut ideal, mut next) = (0, 0, 0.0, i64::MAX);
    let (mut gaps, mut last_gap, mut missing, mut silent) = (0, i64::MIN / 2, 0, 0);
    let (mut delay, mut played, mut recovery) = (0, 0i64, 0);
    let mut before = None;
    for packet in packets {
        while next <= packet.at {
            if queued < device {
                let filled = rule.starve(device - queued, next);
                queued += filled;
                missing += filled + (device - queued).max(0);
                silent += (device - queued).max(0);
                gaps += i32::from(next - last_gap > 100_000);
                last_gap = next;
            }
            queued -= queued.min(device);
            taken = next;
            ideal += period;
            if let Some((_, long)) = pause.take_if(|(at, _)| taken >= *at) {
                ideal += long as f64;
            }
            next = ideal as i64 + random.up_to(600);
        }
        let put = rule.packet(packet.lost, queued, packet.at, packet.at - taken);
        queued += put;
        recovery += (put - PACKET).max(0);
        if put > 0 {
            if next == i64::MAX {
                ideal = packet.at as f64 + random.next() * period;
                next = ideal as i64;
                taken = packet.at;
            }
            delay += queued - PACKET + next - packet.at + packet.at - packet.sound;
            played += 1;
        }
        if before.is_none() && packet.sound >= from {
            before = Some(rule.left_out());
            (gaps, missing, silent, delay, played, recovery) = (0, 0, 0, 0, 0, 0);
        }
    }
    let hours = (packets.last().unwrap().sound - from) as f64 / 3.6e9;
    let (jumps, fades) = before.unwrap();
    let left_out = rule.left_out();
    Heard {
        gaps: f64::from(gaps) / hours,
        jumps: f64::from(left_out.0 - jumps) / hours,
        fades: f64::from(left_out.1 - fades) / hours,
        missing_ms: missing as f64 / 1000.0 / hours,
        recovery_ms: recovery as f64 / 1000.0 / hours,
        silent_ms: silent as f64 / 1000.0 / hours,
        delay_ms: delay as f64 / 1000.0 / played.max(1) as f64,
    }
}

/// Both clock directions, averaged.
fn heard(rule: impl Fn() -> Box<dyn Rule>, packets: &[Packet], device: i64) -> Heard {
    let runs = [35.0, -35.0].map(|ppm| play(&mut *rule(), packets, device, ppm, SETTLE_US, None));
    let mean = |of: fn(&Heard) -> f64| runs.iter().map(of).sum::<f64>() / 2.0;
    Heard {
        gaps: mean(|h| h.gaps),
        jumps: mean(|h| h.jumps),
        fades: mean(|h| h.fades),
        missing_ms: mean(|h| h.missing_ms),
        recovery_ms: mean(|h| h.recovery_ms),
        silent_ms: mean(|h| h.silent_ms),
        delay_ms: mean(|h| h.delay_ms),
    }
}

fn row(name: &str, device: i64, rule: &str, heard: Heard) -> Heard {
    println!(
        "{name:<26} {:>5.1} ms {rule:<7} {:>6.0} gaps/h {:>6.0} jumps/h {:>5.0} fades/h {:>7.0} ms missing/h {:>5.1} ms delay",
        device as f64 / 1000.0,
        heard.gaps,
        heard.jumps,
        heard.fades,
        heard.missing_ms,
        heard.delay_ms
    );
    heard
}

fn desktop(name: &str, link: &Link, before: i64, after: i64) -> (Heard, Heard) {
    let packets = stream(420, link);
    (
        row(
            name,
            before,
            "before",
            heard(|| Box::new(Before::new(before)), &packets, before),
        ),
        row(
            name,
            after,
            "after",
            heard(|| Box::new(Learned::new(after)), &packets, after),
        ),
    )
}

/// 5 ms packets in pairs every 10 ms, with one pause from `pauses_ms` each second: what the pause
/// holds back arrives at once when it ends.
fn paused_stream(seconds: i64, pauses_ms: &[i64]) -> Vec<Packet> {
    let mut random = Random(0x51ed_2b9f_4c8d_1e27);
    let mut out = Vec::new();
    let mut held_until = 0i64;
    for pair in 0..seconds * 100 {
        let at = pair * 10_000 + random.up_to(600);
        if pair % 100 == 50 {
            let pause = pauses_ms[((pair / 100) as usize) % pauses_ms.len()] * 1_000;
            held_until = at + pause;
        }
        let at = at.max(held_until);
        out.push(Packet {
            at,
            lost: false,
            sound: pair * 10_000,
        });
        out.push(Packet {
            at,
            lost: false,
            sound: pair * 10_000 + PACKET,
        });
    }
    out
}

#[test]
fn repeated_long_pauses_fit_the_reserve_instead_of_concealing() {
    let packets = paused_stream(40, &[20, 30, 40, 50, 60]);
    for device in [5_000, 10_000] {
        let mut learned = Learned::new(device);
        let heard = play(&mut learned, &packets, device, 0.0, SETTLE_US, None);
        println!(
            "pauses 20–60 ms, {:.0} ms device: {} ms missing an hour, {:.1} ms delay, lateness {} ms",
            device as f64 / 1000.0,
            heard.missing_ms,
            heard.delay_ms,
            f64::from(learned.reserve.lateness_us()) / 1000.0,
        );
        assert!(heard.missing_ms < 100.0, "{:?}", (device, heard));
    }
    let tv = play(
        &mut Learned::tv(10_000),
        &paused_stream(40, &[65, 70, 75]),
        10_000,
        0.0,
        SETTLE_US,
        None,
    );
    assert!(tv.missing_ms < 100.0, "{tv:?}");
}

/// Notes when packets are left out, and the reserve after each packet.
struct Noted {
    learned: Learned,
    skipped: Vec<i64>,
    lateness: Vec<(i64, u32)>,
}

impl Rule for Noted {
    fn packet(&mut self, lost: bool, queued: i64, now: i64, since_take: i64) -> i64 {
        let put = self.learned.packet(lost, queued, now, since_take);
        if put == 0 && !lost {
            self.skipped.push(now);
        }
        self.lateness
            .push((now, self.learned.reserve.lateness_us()));
        put
    }
    fn starve(&mut self, lacks: i64, now: i64) -> i64 {
        self.learned.starve(lacks, now)
    }
    fn left_out(&self) -> (u32, u32) {
        self.learned.left_out()
    }
}

/// `pauses` in ms, one a second from the start.
fn noted(pauses: &[i64], device: i64) -> (Noted, Heard) {
    let mut noted = Noted {
        learned: Learned::new(device),
        skipped: Vec::new(),
        lateness: Vec::new(),
    };
    let packets = paused_stream(pauses.len() as i64, pauses);
    let heard = play(&mut noted, &packets, device, 0.0, 30_000_000, None);
    (noted, heard)
}

#[test]
fn long_pauses_eight_seconds_apart_stay_covered() {
    let pauses: Vec<i64> = (0..120)
        .map(|second| if second % 8 == 3 { 60 } else { 0 })
        .collect();
    let (noted, heard) = noted(&pauses, 10_000);
    assert!(heard.missing_ms < 100.0, "{heard:?}");
    let least = noted
        .lateness
        .iter()
        .filter(|(at, _)| *at > 30_000_000)
        .map(|(_, us)| *us)
        .min();
    assert!(least.unwrap() >= 50_000, "{least:?}");
}

#[test]
fn what_long_pauses_needed_goes_a_packet_at_a_time_once_they_stop() {
    let pauses: Vec<i64> = (0..120)
        .map(|second| if second < 40 { 75 } else { 0 })
        .collect();
    let (noted, _) = noted(&pauses, 10_000);
    let after: Vec<i64> = noted
        .skipped
        .iter()
        .copied()
        .filter(|at| *at > 42_000_000)
        .collect();
    assert!(after.len() >= 5, "{after:?}");
    assert!(
        after.windows(2).all(|pair| pair[1] - pair[0] >= 1_000_000),
        "sound is cut in one go: {after:?}"
    );
    assert!(noted.lateness.last().unwrap().1 <= COVER_US as u32);
    assert!(!noted.learned.reserve.long_ebbs);
}

/// The output stops for 200 ms while the reserve of long pauses is still needed, or on its way back
/// (from about 55 s): what piled up goes at once, that reserve still a packet at a time.
#[test]
fn what_piles_up_meanwhile_goes_without_what_long_pauses_needed() {
    let pauses: Vec<i64> = (0..120)
        .map(|second| if second < 40 { 75 } else { 0 })
        .collect();
    let packets = paused_stream(120, &pauses);
    for stops_at in [43_000_000, 55_000_000, 56_000_000, 57_000_000] {
        let mut noted = Noted {
            learned: Learned::new(10_000),
            skipped: Vec::new(),
            lateness: Vec::new(),
        };
        play(
            &mut noted,
            &packets,
            10_000,
            0.0,
            30_000_000,
            Some((stops_at, 200_000)),
        );
        let after: Vec<i64> = noted
            .skipped
            .iter()
            .copied()
            .filter(|at| *at > stops_at + 200_000)
            .collect();
        // What no longer fits goes as it comes, the rest of the pile once it is seen to stay.
        let cuts: Vec<usize> = after
            .chunk_by(|a, b| b - a < 1_000_000)
            .map(|cut| cut.len())
            .collect();
        assert!(cuts.len() >= 8, "at {stops_at}: {cuts:?}");
        assert!(cuts[0] >= 15 && cuts[1] <= 3, "at {stops_at}: {cuts:?}");
        assert!(
            cuts[2..].iter().all(|&packets| packets == 1),
            "at {stops_at} sound is cut in one go: {cuts:?}"
        );
    }
}

#[test]
fn the_long_limit_ends_with_every_sound_buffer() {
    let pauses: Vec<i64> = (0..120)
        .map(|second| if second < 40 { 75 } else { 0 })
        .collect();
    let packets = paused_stream(pauses.len() as i64, &pauses);
    for buffer in SoundBuffer::ALL {
        let mut learned = Learned::new(10_000);
        learned.reserve.set_floor_us(buffer.floor_us());
        play(&mut learned, &packets, 10_000, 0.0, 30_000_000, None);
        assert!(!learned.reserve.long_ebbs, "{buffer:?}");
        assert_eq!(
            learned.reserve.max_lateness(120_000_000),
            COVER_US.max(i64::from(buffer.floor_us())),
            "{buffer:?}"
        );
    }
}

/// On-time pairs, with one stop of `stall_us` at `at_us` whose packets arrive all at once.
fn one_stall(seconds: i64, at_us: i64, stall_us: i64) -> Vec<Packet> {
    let mut random = Random(0x51ed_2b9f_4c8d_1e27);
    let mut out = Vec::new();
    let mut held_until = 0i64;
    for pair in 0..seconds * 100 {
        let sched = pair * 10_000 + random.up_to(600);
        if sched >= at_us && sched < at_us + stall_us {
            held_until = at_us + stall_us;
        }
        let at = sched.max(held_until);
        out.push(Packet {
            at,
            lost: false,
            sound: pair * 10_000,
        });
        out.push(Packet {
            at,
            lost: false,
            sound: pair * 10_000 + PACKET,
        });
    }
    out
}

#[test]
fn a_quiet_network_holds_no_more_than_before() {
    let packets = paused_stream(60, &[0]);
    for device in [5_000, 10_000] {
        let mut learned = Learned::new(device);
        let heard = play(&mut learned, &packets, device, 0.0, SETTLE_US, None);
        assert_eq!((heard.gaps, heard.jumps, heard.missing_ms), (0.0, 0.0, 0.0));
        assert!(learned.reserve.long_gaps.is_empty());
        assert!(learned.reserve.lateness_us() <= COVER_US as u32);
    }
}

#[test]
fn one_long_stall_costs_what_it_did_today() {
    let packets = one_stall(60, 30_000_000, 200_000);
    let quiet = play(
        &mut Learned::new(10_000),
        &paused_stream(60, &[0]),
        10_000,
        0.0,
        SETTLE_US,
        None,
    );
    let mut learned = Learned::new(10_000);
    let heard = play(&mut learned, &packets, 10_000, 0.0, SETTLE_US, None);
    assert!(learned.reserve.long_gaps.is_empty());
    assert!(learned.reserve.lateness_us() <= COVER_US as u32);
    assert!(
        heard.delay_ms <= quiet.delay_ms + 1.0,
        "{heard:?} {quiet:?}"
    );
}

#[test]
fn pauses_minutes_apart_cost_no_more_than_today() {
    // 45 ms every three minutes: above the desktop's 35 ms limit, within the TV's 55 ms.
    let mut pauses = vec![0; 600];
    for second in [60usize, 240, 420, 590] {
        pauses[second] = 45;
    }
    let packets = paused_stream(600, &pauses);
    for device in [5_000, 10_000] {
        let mut learned = Learned::new(device);
        let heard = play(&mut learned, &packets, device, 0.0, SETTLE_US, None);
        assert!(learned.reserve.lateness_us() <= COVER_US as u32);
        let quiet = play(
            &mut Learned::new(device),
            &paused_stream(600, &[0]),
            device,
            0.0,
            SETTLE_US,
            None,
        );
        assert!(
            heard.delay_ms <= quiet.delay_ms + 1.0,
            "{heard:?} {quiet:?}"
        );
    }
    let mut tv = Learned::tv(10_000);
    let heard = play(&mut tv, &packets, 10_000, 0.0, SETTLE_US, None);
    assert!(tv.reserve.lateness_us() <= COVER_SILENT_US as u32);
    assert!(heard.delay_ms < 70.0, "{heard:?}");
}

#[test]
fn a_quiet_network_plays_without_a_gap_and_no_later_than_before() {
    for (before, after) in [(10_000, 10_000), (10_000, 5_000)] {
        let packets = stream(420, &Link::default());
        let was = play(
            &mut Before::new(before),
            &packets,
            before,
            0.0,
            SETTLE_US,
            None,
        );
        let is = play(
            &mut Learned::new(after),
            &packets,
            after,
            0.0,
            SETTLE_US,
            None,
        );
        assert_eq!((is.gaps, is.jumps, is.missing_ms), (0.0, 0.0, 0.0));
        assert!(is.delay_ms <= was.delay_ms, "{was:?} {is:?}");
    }
    let (was, is) = desktop("wired", &Link::default(), 10_000, 5_000);
    assert!(is.delay_ms <= was.delay_ms - 3.0, "{was:?} {is:?}");
}

/// A device clock faster than the host's runs out of sound now and then, whatever waits: 35 ppm
/// are 126 ms an hour, or 25 packets of concealment. No rule can do better without stretching.
#[test]
fn an_hour_of_clock_drift_costs_no_more_than_the_drift() {
    let packets = stream(3_620, &Link::default());
    for ppm in [35.0, -35.0] {
        let was = play(
            &mut Before::new(10_000),
            &packets,
            10_000,
            ppm,
            SETTLE_US,
            None,
        );
        for device in [5_000, 10_000] {
            let is = play(
                &mut Learned::new(device),
                &packets,
                device,
                ppm,
                SETTLE_US,
                None,
            );
            let most = if ppm < 0.0 { 126.0 / 5.0 + 1.0 } else { 0.0 };
            assert!(is.gaps <= most && is.jumps == 0.0, "{ppm} {was:?} {is:?}");
            assert!(is.gaps <= was.gaps + was.jumps, "{ppm} {was:?} {is:?}");
            assert!(is.delay_ms <= was.delay_ms + 0.5, "{ppm} {was:?} {is:?}");
        }
    }
}

/// The device takes nothing for 200 ms (SDL moves the stream to other headphones, a driver
/// hiccup) and sound piles up. Six seconds later no more waits than without the pause.
#[test]
fn what_piles_up_while_the_device_pauses_does_not_stay() {
    let packets = stream(75, &Link::default());
    for device in [5_000, 10_000] {
        let [paused, steady] = [Some((60_000_000, 200_000)), None].map(|pause| {
            play(
                &mut Learned::new(device),
                &packets,
                device,
                0.0,
                66_000_000,
                pause,
            )
        });
        assert_eq!((paused.gaps, paused.jumps), (0.0, 0.0), "{paused:?}");
        assert!(
            paused.delay_ms <= steady.delay_ms + 1.0,
            "{paused:?} {steady:?}"
        );
    }
}

#[test]
fn recorded_wifi_bursts_stop_crackling_for_a_few_milliseconds() {
    let network = wifi();
    let link = Link {
        network: &network,
        ..Link::default()
    };
    for (before, after) in [(10_000, 10_000), (10_000, 5_000)] {
        let (was, is) = desktop("Wi-Fi, bursts every second", &link, before, after);
        assert_eq!(is.jumps, 0.0);
        assert!(is.gaps * 2.0 <= was.gaps, "{was:?} {is:?}");
        assert!(is.gaps + is.jumps <= (was.gaps + was.jumps) / 5.0);
        assert!(is.delay_ms <= was.delay_ms + 10.0, "{was:?} {is:?}");
    }
}

#[test]
fn a_game_starting_costs_fewer_gaps_and_no_jumps() {
    let network = game_start();
    let link = Link {
        network: &network,
        ..Link::default()
    };
    for (before, after) in [(10_000, 10_000), (10_000, 5_000)] {
        let (was, is) = desktop("a game starts, repeated", &link, before, after);
        assert!(is.gaps <= was.gaps && is.jumps == 0.0, "{was:?} {is:?}");
        assert!(is.delay_ms <= was.delay_ms + 5.0, "{was:?} {is:?}");
    }
}

#[test]
fn repairs_of_lost_packets_are_not_a_reason_to_crackle() {
    for (name, loss) in [("1% loss", 0.01), ("3% loss", 0.03)] {
        let link = Link {
            loss,
            ..Link::default()
        };
        let (was, is) = desktop(name, &link, 10_000, 10_000);
        assert!(is.gaps <= was.gaps && is.jumps == 0.0, "{was:?} {is:?}");
        assert!(is.delay_ms <= was.delay_ms + 5.0, "{was:?} {is:?}");
    }
}

/// The host's thread stops for 40 ms and Windows drops 20 ms of it. Before, the client left out
/// as many packets as it had concealed, the lost ones a second time, and starved again. Nothing in
/// the packets says what the host lost; the level does.
#[test]
fn sound_the_host_lost_is_missing_once() {
    for every in [7_000, 90_000] {
        let stall = Stall {
            every,
            held: 40,
            lost: 20,
        };
        let link = Link {
            stall: Some(stall),
            ..Link::default()
        };
        let (was, is) = desktop("host stalls, 20 ms lost", &link, 10_000, 10_000);
        let lost_ms = 3_600_000.0 / every as f64 * stall.lost as f64;
        assert!(is.missing_ms < was.missing_ms, "{was:?} {is:?}");
        assert!(is.jumps == 0.0 && was.jumps > 0.0, "{was:?} {is:?}");
        if every == 7_000 {
            assert!(is.missing_ms <= lost_ms * 1.15, "{lost_ms} {is:?}");
        }
    }
}

#[test]
fn a_sudden_run_of_late_bursts_is_held_for_at_once() {
    let link = Link {
        pairs_of_pairs_from: Some(30_000),
        ..Link::default()
    };
    let packets = stream(420, &link);
    for device in [5_000, 10_000, 21_333] {
        let is = play(
            &mut Learned::new(device),
            &packets,
            device,
            0.0,
            SETTLE_US,
            None,
        );
        // 400 s of them, 9 of which make an hour: at most two gaps before the reserve holds.
        assert!(is.gaps <= 2.0 * 9.01, "{is:?}");
    }
}

/// A quiet link sends two packets together. The varying phase of SDL's
/// 512-frame pull must not turn one 50 ms delay into sustained jitter.
#[test]
fn one_tv_stall_with_paired_packets_is_over_after_forty_seconds() {
    const DEVICE: i64 = 10_667;
    let mut packets = stream(120, &Link::default());
    for p in &mut packets {
        if p.sound >= 60_000_000 {
            p.at = p.at.max(60_050_000);
        }
    }
    for ppm in [-35.0, 35.0] {
        let baseline = play(
            &mut Learned::tv_pull(DEVICE),
            &packets[..12000],
            DEVICE,
            ppm,
            SETTLE_US,
            None,
        );
        let after = play(
            &mut Learned::tv_pull(DEVICE),
            &packets,
            DEVICE,
            ppm,
            100_000_000,
            None,
        );
        println!(
            "TV, paired stall {ppm} ppm: {:.2} ms before, {:.2} ms after",
            baseline.delay_ms, after.delay_ms
        );
        assert!(
            after.delay_ms <= baseline.delay_ms + 5.0,
            "{ppm} ppm: {baseline:?} -> {after:?}"
        );
    }
}

/// Compare the fixed queue, the longer memory without concealment, and the SDL callback with
/// concealment. None may cost extra gaps or a visible lead on a TV outside Game Mode.
#[test]
fn a_tv_runs_dry_no_more_often_and_waits_less_on_a_wired_network() {
    const DEVICE: i64 = 10_667;
    let (wifi, start) = (wifi(), game_start());
    let stall = Stall {
        every: 90_000,
        held: 35,
        lost: 0,
    };
    let mut lan = None;
    for (name, network, stall, loss, later_ms) in [
        ("TV, wired", &[][..], None, 0.0, -4.0),
        ("TV, Wi-Fi bursts", &wifi[..], None, 0.0, 6.0),
        ("TV, a game starts", &start[..], None, 0.0, 6.0),
        ("TV, 35 ms stalls", &[][..], Some(stall), 0.0, 10.0),
        ("TV, 1% loss + burst", &[][..], None, 0.01, 6.0),
    ] {
        let mut packets = stream(
            420,
            &Link {
                network,
                stall,
                loss,
                ..Link::default()
            },
        );
        if loss > 0.0 {
            // Independent losses above go through 4+2 repair. Also lose one
            // entire block, declared missing when the next block arrives.
            let start = 180_000_000 / PACKET as usize;
            let at = packets[start + 4].at;
            for p in &mut packets[start..start + 4] {
                p.lost = true;
                p.at = at;
            }
        }
        let was = row(
            name,
            DEVICE,
            "before",
            heard(|| Box::new(TvBefore::default()), &packets, DEVICE),
        );
        let is = row(
            name,
            DEVICE,
            "after",
            heard(|| Box::new(Learned::tv(DEVICE)), &packets, DEVICE),
        );
        assert!(is.gaps <= was.gaps && is.jumps == 0.0, "{was:?} {is:?}");
        assert!(is.missing_ms <= was.missing_ms / 2.0, "{was:?} {is:?}");
        assert!(is.delay_ms <= was.delay_ms + later_ms, "{was:?} {is:?}");
        let pull = row(
            name,
            DEVICE,
            "TV pull",
            heard(|| Box::new(Learned::tv_pull(DEVICE)), &packets, DEVICE),
        );
        println!(
            "{name}: {:.1} ms/h silent plus {:.1} ms/h recovery before, {:.1} silent plus {:.1} recovery after",
            is.silent_ms, is.recovery_ms, pull.silent_ms, pull.recovery_ms
        );
        assert!(pull.silent_ms <= is.silent_ms, "{is:?} {pull:?}");
        assert!(pull.gaps <= is.gaps && pull.jumps == 0.0, "{is:?} {pull:?}");
        assert!(pull.missing_ms <= is.missing_ms, "{is:?} {pull:?}");
        assert!(
            pull.missing_ms + pull.recovery_ms <= is.missing_ms + is.recovery_ms,
            "{is:?} {pull:?}"
        );
        assert!(pull.delay_ms <= was.delay_ms + later_ms, "{was:?} {pull:?}");
        assert!(98.0 - (12.5 + pull.delay_ms + 10.7) <= 45.0, "{pull:?}");
        lan.get_or_insert(is);
    }
    // The sound may lead the picture by 45 ms before anyone notices; a TV out of Game Mode takes
    // about 98 ms for it. 12.5 ms on the host and the TV's own period come on top of the queue.
    let is = lan.unwrap();
    assert!(98.0 - (12.5 + is.delay_ms + 10.7) <= 45.0, "{is:?}");
}

/// A stall longer than sound is held for, every 1.2 s (a TCL C6K's Wi-Fi), is concealed and not
/// paid for with delay.
#[test]
fn hopeless_stalls_add_no_delay() {
    let stall = Stall {
        every: 1_200,
        held: 130,
        lost: 0,
    };
    let link = Link {
        stall: Some(stall),
        ..Link::default()
    };
    let packets = stream(120, &link);
    let was = play(
        &mut Before::new(10_000),
        &packets,
        10_000,
        0.0,
        SETTLE_US,
        None,
    );
    let is = play(
        &mut Learned::new(10_000),
        &packets,
        10_000,
        0.0,
        SETTLE_US,
        None,
    );
    assert!(is.delay_ms <= was.delay_ms - 5.0, "{was:?} {is:?}");

    let mut reserve = Reserve::new(5_000, 10_000);
    let mut now = 0;
    for pair in 0..6_000u64 {
        // The queue is empty and the packet 130 ms late, then the level is back.
        if pair % 120 == 0 {
            reserve.filled(130_000);
            now = pair * 10_000;
            reserve.arrived(now, 0, Some(10_000));
        }
        now = now.max(pair * 10_000);
        reserve.arrived(now, 13_000, Some(0));
        reserve.arrived(now, 18_000, Some(0));
    }
    assert!(reserve.lateness_us() <= 10_000, "{}", reserve.lateness_us());
}

#[test]
fn each_sound_buffer_choice_is_a_floor_and_returns_to_automatic() {
    for (choice, ms) in [
        (SoundBuffer::Automatic, 0),
        (SoundBuffer::Fixed20, 20),
        (SoundBuffer::Fixed40, 40),
        (SoundBuffer::Fixed60, 60),
        (SoundBuffer::Fixed80, 80),
        (SoundBuffer::Fixed120, 120),
    ] {
        assert_eq!(choice.floor_ms(), ms);
        let mut learned = Learned::new(10_000);
        learned.reserve.set_floor_us(choice.floor_us());
        let heard = play(
            &mut learned,
            &paused_stream(40, &[0]),
            10_000,
            0.0,
            SETTLE_US,
            None,
        );
        assert_eq!((heard.gaps, heard.missing_ms), (0.0, 0.0));
        assert!(learned.reserve.lateness_us() >= choice.floor_us());
        assert!(learned.reserve.lateness_us() <= choice.floor_us().max(COVER_US as u32));
        if choice != SoundBuffer::Automatic {
            let mut paused = Learned::new(10_000);
            paused.reserve.set_floor_us(choice.floor_us());
            let heard = play(
                &mut paused,
                &paused_stream(40, &[20, 30, 40, 50, 60]),
                10_000,
                0.0,
                SETTLE_US,
                None,
            );
            assert!(heard.missing_ms < 100.0, "{choice:?} {heard:?}");
            assert!(paused.reserve.lateness_us() >= choice.floor_us());
            if choice.floor_us() < 60_000 {
                assert!(
                    paused.reserve.lateness_us() > choice.floor_us(),
                    "{choice:?} still grows"
                );
            }
        }
    }
    let mut reserve = Reserve::new(5_000, 10_000);
    reserve.set_floor_us(SoundBuffer::Fixed120.floor_us());
    assert_eq!(reserve.lateness_us(), 120_000);
    assert_eq!(reserve.level_us(0), 120_000 + SAFE_US as u32 + 10_000);
    reserve.set_floor_us(SoundBuffer::Automatic.floor_us());
    assert!(reserve.lateness_us() < 120_000);
    for choice in SoundBuffer::ALL {
        let json = serde_json::to_value(choice).unwrap();
        assert_eq!(serde_json::from_value::<SoundBuffer>(json).unwrap(), choice);
    }
}

#[test]
fn a_lost_packet_whose_time_was_concealed_is_not_concealed_again() {
    let mut reserve = Reserve::new(5_000, 10_000);
    assert_eq!(reserve.arrived(0, 20_000, Some(0)), Step::Play);
    reserve.filled(10_000);
    assert_eq!(reserve.lost(1_000), Step::Skip);
    assert_eq!(reserve.lost(1_000), Step::Skip);
    assert_eq!(reserve.lost(1_000), Step::Play);
}

#[test]
fn far_too_much_sound_never_waits() {
    let mut reserve = Reserve::new(5_000, 10_000);
    assert_eq!(reserve.arrived(0, 52_000, Some(0)), Step::Play);
    assert_eq!(reserve.arrived(0, 53_000, Some(0)), Step::Skip);
}

#[test]
fn a_splice_goes_from_the_first_packet_left_out_into_the_next_sound() {
    let mut splice = Splice::default();
    splice.skipped(&[1.0f32, -1.0, 1.0, -1.0]);
    splice.skipped(&[9.0, 9.0, 9.0, 9.0]);
    let mut pcm = [0.0f32; 6];
    splice.join(&mut pcm, 2);
    assert_eq!(pcm, [1.0, -1.0, 0.5, -0.5, 0.0, 0.0]);
    // Once only, and never past the sound there is.
    let mut next = [0.25f32; 4];
    splice.join(&mut next, 2);
    assert_eq!(next, [0.25; 4]);
    splice.skipped(&[1.0; 8]);
    let mut short = [0.0f32; 2];
    splice.join(&mut short, 2);
    assert_eq!(short, [1.0, 1.0]);

    let mut whole = Splice::<i16>::default();
    whole.skipped(&[100, 200]);
    let mut pcm = [0i16; 4];
    whole.join(&mut pcm, 1);
    assert_eq!(pcm, [100, 100, 0, 0]);
    whole.skipped(&[5]);
    whole.clear();
    let mut pcm = [7i16];
    whole.join(&mut pcm, 1);
    assert_eq!(pcm, [7]);
}

#[test]
fn repeating_pauses_stay_covered_when_the_previous_second_ages_out() {
    // Three establish the pattern, then a slower cadence still inside LONG_WINDOW_US.
    for pause in [60, 80] {
        let mut pauses = vec![0; 140];
        for second in [2, 6, 10, 25, 40, 55, 70, 85, 100, 115, 130] {
            pauses[second] = pause;
        }
        for device in [5_000, 10_000] {
            let (trace, heard) = noted(&pauses, device);
            let least = trace
                .lateness
                .iter()
                .filter(|(at, _)| *at >= 30_000_000)
                .map(|&(_, us)| us)
                .min()
                .unwrap();
            assert!(
                least >= (pause as u32 * 1000) - 10_000,
                "{pause} {device} {least} {heard:?}"
            );
            assert_eq!(heard.missing_ms, 0.0, "{pause} {device} {heard:?}");
        }
    }
}

#[test]
fn two_seconds_of_jitter_release_the_queue_after_the_short_hold() {
    let mut pauses = vec![0; 50];
    pauses[10..12].fill(30);
    for device in [5_000, 10_000] {
        let (trace, heard) = noted(&pauses, device);
        let skips: Vec<_> = trace
            .skipped
            .iter()
            .copied()
            .filter(|&at| at >= 12_000_000)
            .collect();
        assert!(
            !skips.is_empty() && skips[0] < 19_000_000,
            "{device} {skips:?}"
        );
        assert!(skips.windows(2).all(|pair| pair[1] - pair[0] >= 1_000_000));
        assert!(
            heard.delay_ms < 20.0 && heard.missing_ms == 0.0,
            "{device} {heard:?}"
        );
    }
}

#[test]
fn a_new_pause_after_an_outage_cannot_revive_an_expired_pattern() {
    let mut reserve = Reserve::new(5_000, 10_000);
    for second in [1, 4, 7, 40] {
        reserve.margins = vec![70_000; MIN_PACKETS];
        reserve.margins[0] = 10_000;
        reserve.end_second(second * 1_000_000);
        assert_eq!(reserve.long_repeats, second == 7);
    }
    reserve.restart();
    assert!(reserve.long_gaps.is_empty());
    assert_eq!(reserve.cover(0), COVER_US);
}

/// Long pauses about ten seconds apart, never regular: what an iPad's peer-to-peer Wi-Fi does.
fn now_and_then(seconds: usize) -> Vec<i64> {
    let mut random = Random(0x7a3d_11c4_90be_5f27);
    let mut pauses = vec![0; seconds];
    let mut at = 6;
    while at < seconds {
        pauses[at] = 60 + random.up_to(15);
        at += 5 + random.up_to(11) as usize;
    }
    pauses
}

/// The stream of a PC whose streams settled on `known_us` before, from its first packet on: what
/// was heard of it, and what it leaves to keep.
fn stream_knowing(known_us: u32, packets: &[Packet], device: i64) -> (Noted, Heard, Vec<Settled>) {
    struct Kept(Noted, Vec<Settled>);
    impl Rule for Kept {
        fn packet(&mut self, lost: bool, queued: i64, now: i64, since_take: i64) -> i64 {
            let put = self.0.packet(lost, queued, now, since_take);
            self.1.extend(self.0.learned.reserve.take_settled());
            put
        }
        fn starve(&mut self, lacks: i64, now: i64) -> i64 {
            self.0.starve(lacks, now)
        }
        fn left_out(&self) -> (u32, u32) {
            self.0.left_out()
        }
    }
    let mut learned = Learned::new(device);
    learned.reserve.start_at(known_us);
    if learned.reserve.starts_at_level() {
        learned.start = i64::from(learned.reserve.level_us(0)) - PACKET;
    }
    let noted = Noted {
        learned,
        skipped: Vec::new(),
        lateness: Vec::new(),
    };
    let mut kept = Kept(noted, Vec::new());
    let heard = play(&mut kept, packets, device, 0.0, 0, None);
    (kept.0, heard, kept.1)
}

/// nightjar#513: the next stream's first minute is as good as the rest of the last one.
#[test]
fn a_stream_that_knows_the_pauses_has_no_minute_of_learning_them() {
    let pauses = now_and_then(300);
    let whole = paused_stream(300, &pauses);
    let first_minute = paused_stream(60, &pauses);
    for device in [5_000, 10_000] {
        let (_, _, settled) = stream_knowing(0, &whole, device);
        let Some(Settled::Long(level)) = settled.last().copied() else {
            panic!("{device}: nothing settled: {settled:?}");
        };
        let missing = |known| stream_knowing(known, &first_minute, device).1.missing_ms / 60.0;
        let (cold, warm) = (missing(0), missing(level));
        let learned = play(
            &mut Learned::new(device),
            &whole,
            device,
            0.0,
            120_000_000,
            None,
        )
        .missing_ms
            / 60.0;
        println!(
            "{:.0} ms device, settled on {:.0} ms: {cold:.0} ms missing in the first minute, {warm:.0} when known, {learned:.0} a minute once learned",
            device as f64 / 1000.0,
            f64::from(level) / 1000.0,
        );
        assert!((50_000..=80_000).contains(&level), "{device}: {level}");
        assert!(warm <= learned + 10.0, "{device}: {warm} {learned}");
        assert!(cold > 3.0 * warm.max(20.0), "{device}: {cold} {warm}");
        let (_, _, again) = stream_knowing(level, &whole, device);
        assert!(
            matches!(again.last(), Some(Settled::Long(us)) if us.abs_diff(level) < 10_000),
            "{device}: {again:?}"
        );
    }
}

/// The network is fine today: the stream gives the extra back a packet at a time, is where any
/// other stream is after a minute and a half, and the level is forgotten.
#[test]
fn a_level_nobody_needs_any_more_goes_and_is_forgotten() {
    let packets = paused_stream(180, &[0]);
    for device in [5_000, 10_000] {
        let (noted, _, settled) = stream_knowing(80_000, &packets, device);
        let (cold, _, _) = stream_knowing(0, &packets, device);
        assert!(!settled.is_empty() && settled.iter().all(|s| *s == Settled::Usual));
        assert!(
            noted
                .skipped
                .windows(2)
                .all(|pair| pair[1] - pair[0] >= 1_000_000),
            "sound is cut in one go: {:?}",
            noted.skipped
        );
        assert!(
            noted.skipped.last().unwrap() < &90_000_000,
            "{:?}",
            noted.skipped
        );
        assert_eq!(
            noted.lateness.last().unwrap().1,
            cold.lateness.last().unwrap().1
        );
        let late = |from: i64| {
            let mut learned = Learned::new(device);
            learned.reserve.start_at(if from > 0 { 80_000 } else { 0 });
            learned.start = if from > 0 { 80_000 } else { learned.start };
            play(&mut learned, &packets, device, 0.0, 100_000_000, None).delay_ms
        };
        assert!(late(1) < late(0) + 6.0, "{} {}", late(1), late(0));
    }
}

#[test]
fn a_link_that_is_fine_leaves_nothing_to_keep() {
    let wifi = wifi();
    let one = one_stall(180, 60_000_000, 70_000);
    let lone: Vec<i64> = (0..180)
        .map(|second| if second % 45 == 20 { 70 } else { 0 })
        .collect();
    for (name, packets) in [
        ("clean", stream(180, &Link::default())),
        (
            "wifi",
            stream(
                180,
                &Link {
                    network: &wifi,
                    ..Link::default()
                },
            ),
        ),
        ("one stall", one),
        ("a pause every 45 s", paused_stream(180, &lone)),
    ] {
        let (_, _, settled) = stream_knowing(0, &packets, 10_000);
        assert!(
            settled.iter().all(|s| *s == Settled::Usual),
            "{name}: {settled:?}"
        );
    }
}

/// What a stream started with is not what the network taught it: shorter pauses settle lower.
#[test]
fn a_kept_level_never_keeps_itself() {
    let packets = paused_stream(180, &[50]);
    let (_, _, settled) = stream_knowing(80_000, &packets, 10_000);
    let Some(Settled::Long(level)) = settled.last().copied() else {
        panic!("{settled:?}");
    };
    assert!(level < 60_000, "{level}");
}

#[test]
fn a_chosen_sound_buffer_neither_uses_nor_keeps_a_level() {
    let mut learned = Learned::new(10_000);
    learned
        .reserve
        .set_floor_us(SoundBuffer::Fixed20.floor_us());
    learned.reserve.start_at(75_000);
    assert_eq!(learned.reserve.lateness_us(), 20_000);
    play(
        &mut learned,
        &paused_stream(120, &[70]),
        10_000,
        0.0,
        0,
        None,
    );
    assert_eq!(learned.reserve.take_settled(), None);
}
