use super::*;
use std::ffi::c_void;

unsafe extern "C" {
    fn opus_encoder_create(
        rate: i32,
        channels: i32,
        application: i32,
        error: *mut i32,
    ) -> *mut c_void;
    fn opus_encoder_destroy(encoder: *mut c_void);
    fn opus_encode_float(
        encoder: *mut c_void,
        pcm: *const f32,
        samples: i32,
        data: *mut u8,
        length: i32,
    ) -> i32;
}

/// 5 ms stereo packets of a 440 Hz tone, as the host sends them (CELT, restricted low delay).
fn packets(count: usize) -> Vec<Vec<u8>> {
    let mut error = 0;
    let encoder = unsafe { opus_encoder_create(48000, 2, 2051, &mut error) };
    assert!(!encoder.is_null(), "the Opus encoder ({error})");
    let packets = (0..count)
        .map(|n| {
            let pcm: Vec<f32> = (0..240)
                .flat_map(|i| {
                    let t = (n * 240 + i) as f32 / 48000.0;
                    let v = (t * 440.0 * std::f32::consts::TAU).sin() * 0.5;
                    [v, v]
                })
                .collect();
            let mut packet = vec![0u8; 1275];
            let length =
                unsafe { opus_encode_float(encoder, pcm.as_ptr(), 240, packet.as_mut_ptr(), 1275) };
            assert!(length > 0);
            packet.truncate(length as usize);
            packet
        })
        .collect();
    unsafe { opus_encoder_destroy(encoder) };
    packets
}

fn playout(device_frames: usize) -> Playout {
    Playout::new(
        AudioDecoder::Opus(
            crate::media::OpusDecoder::new(2, 1, 1, &[0, 1]).expect("the Opus decoder"),
        ),
        5,
        device_frames,
    )
}

#[derive(Default)]
struct Run {
    /// Samples the device had to play as silence after the first packet.
    silent: usize,
    underruns: usize,
    dropped: usize,
    concealed: u64,
    /// The most left when the device had taken a period, over the last 100 ms, in samples: the
    /// latency that stays.
    late_max: usize,
}

fn run(request: usize, arrive: impl Fn(usize) -> (u64, bool)) -> Run {
    run_for(400, request, arrive)
}

/// Plays `count` packets sent every 5 ms to a device asking for `request` samples whenever it
/// has played that many. `arrive(n)` is when packet n arrives (ms) and whether it is lost;
/// the receiver hands packets over in order, so one held back holds the rest too.
fn run_for(count: usize, request: usize, arrive: impl Fn(usize) -> (u64, bool)) -> Run {
    let source = packets(count);
    let end = 5 * count as u64;
    let mut playout = playout(request);
    let mut result = Run::default();
    let mut queued = 0usize;
    let mut started = false;
    let mut released = 0u64;
    let deliveries: Vec<(u64, Option<&[u8]>)> = source
        .iter()
        .enumerate()
        .map(|(n, packet)| {
            let (at, lost) = arrive(n);
            released = released.max(at);
            (released, (!lost).then_some(packet.as_slice()))
        })
        .collect();
    let mut next = deliveries.iter().peekable();
    // Samples the device has asked for since it started, kept in step with real time.
    let mut pulled = 0usize;
    let mut start = 0u64;
    for ms in 0..end + 100 {
        while let Some(&&(at, packet)) = next.peek() {
            if at > ms {
                break;
            }
            next.next();
            match playout.packet(packet, queued, ms * 1000) {
                Fed::Play { underrun, .. } => {
                    queued += playout.pcm().len() / 2;
                    if !started {
                        start = ms;
                    }
                    started = true;
                    result.underruns += usize::from(underrun);
                }
                Fed::Skipped | Fed::Passed => result.dropped += 1,
                Fed::Failed => panic!("a packet failed to decode"),
            }
        }
        if started && ms < end && pulled <= (ms - start) as usize * 48 {
            pulled += request;
            playout.taken(ms * 1000);
            if queued < request {
                queued += playout.starve(request - queued, ms * 1000).len() / 2;
            }
            let played = queued.min(request);
            result.silent += request - played;
            queued -= played;
            if ms >= end - 100 {
                result.late_max = result.late_max.max(queued);
            }
        }
    }
    result.concealed = playout.take_concealed();
    result
}

fn on_time(n: usize) -> (u64, bool) {
    (5 * n as u64 + 1, false)
}

/// A pause of 20 to 60 ms once a second: the packets held back arrive at once when it ends.
/// After the first few seconds the reserve covers them, so nothing is concealed in the tail.
#[test]
fn repeated_long_pauses_stop_being_concealed() {
    let pauses = [20u64, 30, 40, 50, 60];
    let count = 4000;
    let end = 5 * count as u64;
    let source = packets(count);
    let mut playout = playout(480);
    let mut queued = 0usize;
    let mut started = false;
    let mut start = 0u64;
    let mut released = 0u64;
    let deliveries: Vec<(u64, Option<&[u8]>)> = source
        .iter()
        .enumerate()
        .map(|(n, packet)| {
            let sched = 5 * n as u64;
            let phase = sched % 1000;
            let pause = pauses[(sched / 1000) as usize % pauses.len()];
            let at = if (500..500 + pause).contains(&phase) {
                sched - phase + 500 + pause
            } else {
                sched
            } + 1;
            released = released.max(at);
            (released, Some(packet.as_slice()))
        })
        .collect();
    let mut next = deliveries.iter().peekable();
    let mut pulled = 0usize;
    let (mut concealed, mut silent) = (0u64, 0usize);
    for ms in 0..end + 100 {
        while let Some(&&(at, packet)) = next.peek() {
            if at > ms {
                break;
            }
            next.next();
            if let Fed::Play { .. } = playout.packet(packet, queued, ms * 1000) {
                queued += playout.pcm().len() / 2;
                if !started {
                    start = ms;
                }
                started = true;
            }
        }
        if started && ms < end && pulled <= (ms - start) as usize * 48 {
            pulled += 480;
            playout.taken(ms * 1000);
            if queued < 480 {
                queued += playout.starve(480 - queued, ms * 1000).len() / 2;
            }
            let played = queued.min(480);
            if ms >= 15000 {
                silent += 480 - played;
            }
            queued -= played;
        }
        let now_concealed = playout.take_concealed();
        if ms >= 15000 {
            concealed += now_concealed;
        }
    }
    let reserve_ms = f64::from(playout.reserve.lateness_us()) / 1000.0;
    assert_eq!(
        (concealed, silent),
        (0, 0),
        "concealed packets, silent samples after 15 s, lateness {reserve_ms} ms"
    );
}

#[test]
fn sound_buffer_setting_is_a_floor_on_the_playout() {
    use nightjar_policy::audio_reserve::SoundBuffer;
    for choice in SoundBuffer::ALL {
        let mut playout = playout(480);
        playout.set_floor_us(choice.floor_us());
        assert!(playout.reserve.lateness_us() >= choice.floor_us());
        assert_eq!(playout.take_reserve_change(), None);
    }
}

/// A chosen buffer waits from the first packet on: the first pause it is long enough for is
/// already covered.
#[test]
fn a_chosen_sound_buffer_covers_the_first_pause() {
    let covered = |floor_ms: u32, pause: u64| {
        let source = packets(400);
        let mut playout = playout(480);
        playout.set_floor_us(floor_ms * 1_000);
        let (mut queued, mut silent, mut next) = (0usize, 0usize, 0usize);
        let arrival = |n: usize| match 5 * n as u64 {
            at if (1000..1000 + pause).contains(&at) => 1000 + pause,
            at => at,
        };
        for ms in 0..1900u64 {
            while next < source.len() && arrival(next) <= ms {
                if let Fed::Play { .. } = playout.packet(Some(&source[next]), queued, ms * 1000) {
                    queued += playout.pcm().len() / 2;
                }
                next += 1;
            }
            if ms % 10 == 2 {
                playout.taken(ms * 1000);
                if queued < 480 {
                    queued += playout.starve(480 - queued, ms * 1000).len() / 2;
                }
                silent += 480 - queued.min(480);
                queued -= queued.min(480);
            }
        }
        playout.take_concealed() == 0 && silent == 0
    };
    assert!(!covered(0, 60), "without one the first long pause is heard");
    for (floor_ms, pause) in [(20, 15), (40, 35), (60, 55), (80, 75), (120, 115)] {
        assert!(covered(floor_ms, pause), "{floor_ms} ms for {pause} ms");
    }
}

#[test]
fn a_lost_packet_is_concealed_for_its_own_length_only() {
    let source = packets(3);
    let mut playout = playout(480);
    assert!(matches!(
        playout.packet(Some(&source[0]), 0, 0),
        Fed::Play {
            lead: 480,
            underrun: false
        }
    ));
    assert_eq!(playout.pcm().len(), (480 + 240) * 2);
    assert_eq!(
        playout.packet(None, 720, 0),
        Fed::Play {
            lead: 0,
            underrun: false
        }
    );
    assert_eq!(
        playout.pcm().len(),
        240 * 2,
        "one packet of concealment, not 120 ms"
    );
    assert!(
        playout.pcm().iter().any(|&v| v != 0.0),
        "concealment continues the tone"
    );
    assert_eq!(playout.take_concealed(), 1);
}

#[test]
fn pcm_plays_its_packets_and_fills_what_is_missing_with_silence() {
    let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 0);
    // 240 stereo frames at half scale.
    let packet: Vec<u8> = (0..480).flat_map(|_| 16384i16.to_le_bytes()).collect();
    assert!(matches!(
        playout.packet(Some(&packet), 0, 0),
        Fed::Play { lead: 480, .. }
    ));
    assert_eq!(playout.pcm().len(), (480 + 240) * 2);
    assert!(playout.pcm()[480 * 2..].iter().all(|&v| v == 0.5));
    assert_eq!(
        playout.packet(None, 720, 0),
        Fed::Play {
            lead: 0,
            underrun: false
        }
    );
    assert_eq!(playout.pcm().len(), 240 * 2, "one packet of silence");
    assert!(playout.pcm().iter().all(|&v| v == 0.0));
    // The device asks for 500 samples: whole packets of silence cover it, as Opus
    // concealment does. Lost packets had their time then; the next one plays.
    let filled = playout.starve(500, 0).len();
    assert_eq!(filled, 3 * 240 * 2);
    for _ in 0..3 {
        assert_eq!(playout.packet(None, 0, 0), Fed::Passed);
    }
    assert!(matches!(
        playout.packet(Some(&packet), 0, 0),
        Fed::Play { lead: 0, .. }
    ));
}

#[test]
fn loss_patterns_are_concealed_without_silence_or_added_latency() {
    for request in [480, 1024] {
        let clean = run(request, on_time);
        assert_eq!(
            (clean.silent, clean.underruns, clean.concealed),
            (0, 0, 0),
            "{request}"
        );
    }
    // The receiver reports a loss after waiting four packets and 10 ms for its block, and
    // holds everything after it until then.
    type Pattern = (&'static str, fn(usize) -> bool);
    let patterns: [Pattern; 3] = [
        ("single", |n| n == 100),
        ("burst", |n| (100..104).contains(&n)),
        ("periodic", |n| n >= 40 && n % 20 == 0),
    ];
    for (name, lost) in patterns {
        for request in [480, 1024] {
            let lossy = run(request, |n| {
                if lost(n) {
                    (5 * n as u64 + 30, true)
                } else {
                    on_time(n)
                }
            });
            assert_eq!(
                lossy.silent, 0,
                "{name}, {request}: the device never plays silence"
            );
            assert_eq!(lossy.underruns, 0, "{name}, {request}");
            assert!(
                lossy.concealed > 0,
                "{name}, {request}: concealment stood in"
            );
            let baseline = run(request, on_time);
            assert!(
                lossy.late_max <= baseline.late_max + 240,
                "{name}, {request}: {} queued after the losses, {} without",
                lossy.late_max,
                baseline.late_max
            );
        }
    }
}

#[test]
fn late_packets_are_concealed_and_the_queue_shrinks_back() {
    // Every packet from 100 on arrives 40 ms late at once, none lost.
    let stall = |n| {
        if (100..108).contains(&n) {
            (540, false)
        } else {
            on_time(n)
        }
    };
    let clean = |count| run_for(count, 480, on_time).late_max;
    // In a stream's first seconds one stall can be the first of many: 10 ms stay for now, or
    // regular jitter would run it dry again. Two seconds without another show that it was a
    // single one, and within four all of its delay is gone.
    let early = run_for(400, 480, stall);
    assert_eq!((early.silent, early.underruns), (0, 0));
    assert!(early.late_max <= clean(400) + 480, "{}", early.late_max);
    let late = run_for(800, 480, stall);
    assert_eq!((late.silent, late.underruns), (0, 0));
    assert!(
        late.concealed >= 6 && late.dropped > 0,
        "{} concealed, {} skipped",
        late.concealed,
        late.dropped
    );
    assert!(late.late_max <= clean(800) + 240);
}

#[test]
fn a_stall_later_in_a_stream_costs_no_delay_a_moment_after_it() {
    // The same stall five seconds in, once the network is known: 160 ms later nothing is left.
    let stalled = run_for(1060, 480, |n| {
        if (1000..1008).contains(&n) {
            (5040, false)
        } else {
            on_time(n)
        }
    });
    assert_eq!((stalled.silent, stalled.underruns), (0, 0));
    assert!(stalled.concealed >= 6, "{} concealed", stalled.concealed);
    let clean = run_for(1060, 480, on_time).late_max;
    assert!(stalled.late_max <= clean, "{} > {clean}", stalled.late_max);
}

#[test]
fn an_outage_longer_than_concealment_falls_back_to_silence_and_starts_again() {
    let source = packets(2);
    let mut playout = playout(480);
    playout.packet(Some(&source[0]), 0, 0);
    let mut concealed = 0;
    for _ in 0..30 {
        concealed += playout.starve(480, 0).len() / 2;
    }
    assert_eq!(
        concealed,
        48 * CONCEAL_MS,
        "{CONCEAL_MS} ms concealed, then silence"
    );
    // The packets of the outage are gone, and silence is their time.
    assert_eq!(playout.packet(None, 0, 0), Fed::Passed);
    // 5 ms of lateness, 2.5 ms to be safe and the device's 10 ms, less the packet itself.
    assert_eq!(
        playout.packet(Some(&source[1]), 0, 0),
        Fed::Play {
            lead: 600,
            underrun: true
        }
    );
    assert_eq!(
        playout.pcm().len(),
        (600 + 240) * 2,
        "a new start is played, not skipped"
    );
}

#[test]
fn nothing_is_concealed_before_the_first_packet_or_after_a_stop() {
    let source = packets(1);
    let mut playout = playout(480);
    assert!(playout.starve(480, 0).is_empty());
    playout.packet(Some(&source[0]), 0, 0);
    playout.stop();
    assert!(playout.starve(480, 0).is_empty());
    assert_eq!(playout.take_concealed(), 0);
}

#[test]
fn without_device_requests_an_empty_queue_is_an_underrun_led_with_silence() {
    let source = packets(2);
    let mut playout = playout(480);
    playout.without_requests();
    playout.packet(Some(&source[0]), 0, 0);
    // 15 ms were put out, and 30 have passed.
    assert_eq!(
        playout.packet(Some(&source[1]), 0, 30_000),
        Fed::Play {
            lead: 600,
            underrun: true
        }
    );
}

/// 5 ms stereo PCM packets of a 440 Hz tone: no Opus state, so long runs stay quick.
fn pcm_tone(n: usize) -> Vec<u8> {
    (0..240)
        .flat_map(|i| {
            let t = (n * 240 + i) as f32 / 48000.0;
            let v = ((t * 440.0 * std::f32::consts::TAU).sin() * 16384.0) as i16;
            [v.to_le_bytes(), v.to_le_bytes()].concat()
        })
        .collect()
}

#[derive(Default)]
struct Drift {
    /// Packets left out.
    skipped: usize,
    /// The least queued over the last quarter of the run, in samples: the latency that stays.
    late_min: usize,
    /// When the device ran short and concealment stood in, in ms.
    starved: Vec<u64>,
}

/// `seconds` of packets in pairs every 10 ms, as hosts send them, to a device taking `request`
/// samples at a time on its own clock, slower by `ppm` (negative: faster). `held(pair)` holds
/// a pair back in ms; the receiver hands packets over in order.
fn drift(seconds: u64, ppm: f64, request: usize, held: impl Fn(usize) -> u64) -> Drift {
    let source: Vec<Vec<u8>> = (0..200).map(pcm_tone).collect();
    let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, request);
    let mut result = Drift {
        late_min: usize::MAX,
        ..Drift::default()
    };
    let (end, period) = (
        seconds * 1_000_000,
        request as f64 * 1000.0 / 48.0 * (1.0 + ppm / 1e6),
    );
    let mut network = std::collections::VecDeque::new();
    let (mut queued, mut started, mut pair, mut next_pair, mut released, mut sent) =
        (0, false, 0, 0, 0, 0);
    let mut pulls = 0f64;
    let mut at = 0;
    while at < end {
        while next_pair <= at {
            released = released.max(next_pair + held(pair) * 1000);
            network.extend([released, released]);
            pair += 1;
            next_pair += 10_000;
        }
        while network.front().is_some_and(|&t| t <= at) {
            network.pop_front();
            match playout.packet(Some(&source[sent % source.len()]), queued, at) {
                Fed::Play { .. } => {
                    queued += playout.pcm().len() / 2;
                    started = true;
                }
                Fed::Skipped => result.skipped += 1,
                Fed::Passed | Fed::Failed => panic!("nothing is lost here"),
            }
            sent += 1;
        }
        if started && at as f64 >= pulls * period {
            pulls += 1.0;
            playout.taken(at);
            if queued < request {
                let filled = playout.starve(request - queued, at).len() / 2;
                if filled > 0 {
                    result.starved.push(at / 1000);
                }
                queued += filled;
            }
            queued -= queued.min(request);
        }
        if at >= end / 4 * 3 {
            result.late_min = result.late_min.min(queued);
        }
        at += 100;
    }
    result
}

#[test]
fn a_slow_device_clock_is_followed_a_packet_at_a_time() {
    for request in [240, 480, 1024] {
        // 35 ppm measured: 42 ms of surplus in 20 minutes.
        for (seconds, ppm) in [(1200, 35.0), (300, 300.0)] {
            let run = drift(seconds, ppm, request, |_| 0);
            assert_eq!(run.starved, [0u64; 0], "{request}, {ppm} ppm");
            let surplus = (seconds as f64 * ppm / 1e6 * 1000.0 / 5.0) as usize;
            // The memory of the last half minute follows 300 ppm 9 ms behind, and the lead at the
            // start was more than a clean stream needs.
            assert!(
                (surplus.saturating_sub(4)..=surplus + 5).contains(&run.skipped),
                "{request}, {ppm} ppm: {} left out for {surplus} packets of drift",
                run.skipped
            );
            assert!(
                run.late_min <= 4 * 240,
                "{request}, {ppm} ppm: at least {} queued",
                run.late_min
            );
        }
    }
}

#[test]
fn a_fast_device_clock_costs_only_the_sound_it_is_ahead() {
    for request in [240, 480, 1024] {
        for ppm in [-35.0, -300.0] {
            let run = drift(300, ppm, request, |_| 0);
            // Each gap fills at least a packet, and takes at most the request's worth back.
            let ahead_ms = 300.0 * -ppm / 1000.0;
            assert!(
                run.starved.len() as f64 <= ahead_ms / 5.0 + 1.0,
                "{request}, {ppm} ppm: starved {:?}",
                run.starved
            );
        }
    }
}

#[test]
fn jitter_that_keeps_coming_is_held_for() {
    // A 30 ms hold every 3 s, and a 12 ms one every 0.5 s.
    let jitter = |pair: usize| match pair {
        p if p % 300 == 7 => 30,
        p if p % 50 == 3 => 12,
        _ => 0,
    };
    for request in [240, 480, 1024] {
        for ppm in [0.0, 35.0] {
            let run = drift(300, ppm, request, jitter);
            assert!(
                run.starved.iter().all(|&ms| ms < 15_000),
                "{request}, {ppm} ppm: starved {:?}",
                run.starved
            );
        }
    }
}

#[test]
fn a_minute_of_late_bursts_grows_the_reserve_once_and_gives_it_back_after() {
    // #68: for a minute the packets arrived late p50 10 p99 16 max 18 ms, as four at a time
    // every 20 ms do (here from 10 s to 70 s); each burst used to starve the device, its packets were skipped, and
    // the next burst starved it again for the whole minute.
    let held = |pair: usize| match pair {
        p if (1000..7000).contains(&p) && p % 2 == 0 => 10 + if p % 26 == 0 { 3 } else { 0 },
        _ => 0,
    };
    for request in [240, 480, 1024] {
        let quiet = drift(130, 0.0, request, |_| 0);
        let run = drift(130, 0.0, request, held);
        let during = run
            .starved
            .iter()
            .filter(|&&ms| (11_000..70_000).contains(&ms))
            .count();
        assert!(
            during <= 2,
            "{request}: starved {during} times once the bursts settled"
        );
        assert!(
            run.starved.iter().all(|&ms| ms < 70_000),
            "{request}: clean after"
        );
        assert!(
            run.late_min <= quiet.late_min + 240,
            "{request}: {} queued at the end, {} without the bursts",
            run.late_min,
            quiet.late_min
        );
    }
}

/// The most the sound moves between two samples. The 440 Hz tone itself moves `TONE_STEP`.
fn worst_step(sound: &[f32]) -> f32 {
    sound
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max)
}

const TONE_STEP: f32 = 0.5 * std::f32::consts::TAU * 440.0 / 48000.0;

#[test]
fn a_packet_left_out_fades_into_the_next_without_a_click() {
    let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 480);
    let mut out: Vec<f32> = Vec::new();
    let mut skipped = Vec::new();
    // 25 ms wait where a clean stream needs 18: once the reserve has settled, one packet goes.
    for n in 0..2_000 {
        let queued = if skipped.is_empty() { 1200 } else { 960 };
        match playout.packet(Some(&pcm_tone(n)), queued, n as u64 * 5_000) {
            Fed::Play { lead, .. } => out.extend(playout.pcm()[lead * 2..].iter().step_by(2)),
            Fed::Skipped => skipped.push(n),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert!(skipped[0] >= 1_600, "only after 8 s: {skipped:?}");
    // The splice without the fade jumps ~0.3.
    let worst = worst_step(&out);
    assert!(
        worst <= TONE_STEP * 1.5,
        "a step of {worst}, the tone's own {TONE_STEP}"
    );
}

/// 8.0.1 skipped the packets a stall delayed without a fade, and the sound jumped.
#[test]
fn a_late_burst_ends_without_a_click() {
    let source = packets(400);
    let mut playout = playout(480);
    let mut queue = std::collections::VecDeque::new();
    let mut heard = Vec::new();
    let mut skipped = 0;
    let mut next = 0;
    for ms in 0..1_900u64 {
        // The packets of 1000 to 1040 ms come together at 1040.
        while next < source.len() && 5 * next as u64 <= ms && !(1_000..1_040).contains(&ms) {
            match playout.packet(Some(&source[next]), queue.len(), ms * 1000) {
                Fed::Play { .. } => queue.extend(playout.pcm().iter().step_by(2).copied()),
                Fed::Skipped => skipped += 1,
                other => panic!("{other:?}"),
            }
            next += 1;
        }
        if ms % 10 == 3 {
            playout.taken(ms * 1000);
            if queue.len() < 480 {
                let filled = playout.starve(480 - queue.len(), ms * 1000);
                queue.extend(filled.iter().step_by(2).copied());
            }
            let take = queue.len().min(480);
            heard.extend(queue.drain(..take));
        }
    }
    assert!(skipped >= 3, "{skipped} left out for the stall");
    assert!(playout.take_concealed() >= 4);
    // From the settled tone on: the encoder's own start is not the point.
    let worst = worst_step(&heard[4_800..]);
    assert!(
        worst <= TONE_STEP * 3.0,
        "a step of {worst}, the tone's own {TONE_STEP}"
    );
}

#[test]
fn a_full_queue_drops_packets() {
    let source = packets(2);
    let mut playout = playout(480);
    playout.packet(Some(&source[0]), 0, 0);
    assert_eq!(
        playout.packet(Some(&source[1]), 48 * 70, 5_000),
        Fed::Skipped
    );
}

#[test]
fn packets_left_out_still_advance_the_opus_decoder() {
    let source = packets(20);
    let mut reference = playout(480);
    let mut left_out = playout(480);
    for (n, packet) in source.iter().enumerate().take(17) {
        let queued = if n == 0 { 0 } else { 480 };
        assert!(matches!(
            reference.packet(Some(packet), queued, 0),
            Fed::Play { .. }
        ));
        // Packets 10 to 13 find a full queue.
        if (10..14).contains(&n) {
            assert_eq!(left_out.packet(Some(packet), 48 * 70, 0), Fed::Skipped);
            assert!(left_out.pcm().is_empty());
            continue;
        }
        assert!(matches!(
            left_out.packet(Some(packet), queued, 0),
            Fed::Play { .. }
        ));
        // Packet 14 fades in; the ones after it are the reference's to the last bit.
        if n > 14 {
            let worst = reference
                .pcm()
                .iter()
                .zip(left_out.pcm())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(worst < 1e-6, "packet {n} differs by {worst}");
        }
    }
}

#[test]
fn opus_plc_is_capped_and_fades_smoothly_to_silence() {
    let source = packets(6);
    let mut playout = playout(240);
    for (idx, pkt) in source.iter().enumerate() {
        let q = if idx == 0 { 0 } else { 480 };
        assert!(matches!(playout.packet(Some(pkt), q, 0), Fed::Play { .. }));
    }

    // Pull concealment one 5 ms packet at a time until capped.
    let mut blocks: Vec<Vec<f32>> = Vec::new();
    for _ in 0..20 {
        let pcm = playout.starve(240, 0);
        if pcm.is_empty() {
            break;
        }
        blocks.push(pcm.to_vec());
    }
    let expected_blocks = CONCEAL_MS / 5;
    assert_eq!(
        blocks.len(),
        expected_blocks,
        "PLC capped at {CONCEAL_MS} ms"
    );

    let rms = |s: &[f32]| -> f32 {
        (s.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt()
    };
    let first_rms = rms(&blocks[0]);
    let last_rms = rms(blocks.last().unwrap());
    assert!(
        first_rms > 0.1,
        "first 5 ms PLC block retains tone ({first_rms})"
    );
    assert!(
        last_rms < first_rms * 0.25,
        "final PLC block fades smoothly out (first={first_rms}, last={last_rms})"
    );
    let final_sample = blocks.last().unwrap().last().copied().unwrap().abs();
    assert!(
        final_sample < 0.02,
        "final concealed sample reaches near-silence ({final_sample})"
    );

    // Consecutive lost packets delivered via packet(None, ...) also fade to silence past CONCEAL_MS.
    let mut lost_playout = playout;
    lost_playout.stop();
    for (idx, pkt) in source.iter().enumerate() {
        let q = if idx == 0 { 0 } else { 480 };
        assert!(matches!(
            lost_playout.packet(Some(pkt), q, 0),
            Fed::Play { .. }
        ));
    }
    let mut last_lost_rms = 1.0f32;
    for _ in 0..(CONCEAL_MS / 5 + 2) {
        assert!(matches!(
            lost_playout.packet(None, 480, 0),
            Fed::Play { .. }
        ));
        last_lost_rms = rms(lost_playout.pcm());
    }
    assert_eq!(
        last_lost_rms, 0.0,
        "consecutive lost packets silence completely past CONCEAL_MS"
    );
}

#[test]
fn a_new_output_leads_with_its_own_period() {
    let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 256);
    assert!(matches!(
        playout.packet(Some(&pcm_tone(0)), 0, 0),
        Fed::Play { lead: 480, .. }
    ));
    // A Bluetooth output with a 1024-frame period.
    playout.set_device_frames(1024);
    playout.stop();
    assert!(matches!(
        playout.packet(Some(&pcm_tone(1)), 0, 0),
        Fed::Play { lead: 1024, .. }
    ));
}

#[test]
fn muted_playout_is_silent_and_the_sound_comes_back_in_step() {
    let packets = packets(12);
    let mut p = playout(0);
    let loud = |pcm: &[f32]| pcm.iter().any(|s| s.abs() > 1e-3);
    assert!(matches!(
        p.packet(Some(&packets[0]), 0, 0),
        Fed::Play { .. }
    ));
    assert!(matches!(
        p.packet(Some(&packets[1]), 480, 0),
        Fed::Play { .. }
    ));
    assert!(loud(p.pcm()), "the tone plays unmuted");

    p.set_muted(true);
    for packet in &packets[2..6] {
        assert!(
            matches!(p.packet(Some(packet), 480, 0), Fed::Play { .. }),
            "packets still play, as silence"
        );
        assert!(!p.pcm().is_empty() && !loud(p.pcm()), "muted: silence");
    }
    // Concealment for a starved device is silent too, and still counted.
    assert!(!p.starve(240, 0).is_empty());
    assert!(!loud(p.pcm()), "muted concealment: silence");
    assert_eq!(p.take_concealed(), 1);
    // Concealment stood in for that packet's time: lost, it has had its turn.
    assert_eq!(p.packet(None, 480, 0), Fed::Passed);

    p.set_muted(false);
    let mut sound = false;
    for packet in &packets[7..] {
        if matches!(p.packet(Some(packet), 480, 0), Fed::Play { .. }) {
            sound |= loud(p.pcm());
        }
    }
    assert!(sound, "the tone comes back once unmuted");
}
