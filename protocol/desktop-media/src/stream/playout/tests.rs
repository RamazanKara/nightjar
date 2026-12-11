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
            let length = unsafe {
                opus_encode_float(encoder, pcm.as_ptr(), 240, packet.as_mut_ptr(), 1275)
            };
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
        AudioDecoder::Opus(crate::media::OpusDecoder::new(2, 1, 1, &[0, 1]).expect("the Opus decoder")),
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
    /// The most queued over the last 100 ms, in samples.
    late_max: usize,
}

/// Plays 2 s of packets sent every 5 ms to a device asking for `request` samples whenever it
/// has played that many. `arrive(n)` is when packet n arrives (ms) and whether it is lost;
/// the receiver hands packets over in order, so one held back holds the rest too.
fn run(request: usize, arrive: impl Fn(usize) -> (u64, bool)) -> Run {
    let source = packets(400);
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
    for ms in 0..2100u64 {
        while let Some(&&(at, packet)) = next.peek() {
            if at > ms {
                break;
            }
            next.next();
            match playout.packet(packet, queued) {
                Fed::Play { underrun, .. } => {
                    queued += playout.pcm().len() / 2;
                    if !started {
                        start = ms;
                    }
                    started = true;
                    result.underruns += usize::from(underrun);
                }
                Fed::Dropped => result.dropped += 1,
                Fed::Trimmed => panic!("no clock drift here, nothing to trim"),
                Fed::Failed => panic!("a packet failed to decode"),
            }
        }
        if started && ms < 2000 && pulled <= (ms - start) as usize * 48 {
            pulled += request;
            if queued < request {
                queued += playout.starve(request - queued).len() / 2;
            }
            let played = queued.min(request);
            result.silent += request - played;
            queued -= played;
        }
        if (1900..2000).contains(&ms) {
            result.late_max = result.late_max.max(queued);
        }
    }
    result.concealed = playout.take_concealed();
    result
}

fn on_time(n: usize) -> (u64, bool) {
    (5 * n as u64 + 1, false)
}

#[test]
fn a_lost_packet_is_concealed_for_its_own_length_only() {
    let source = packets(3);
    let mut playout = playout(480);
    assert!(matches!(
        playout.packet(Some(&source[0]), 0),
        Fed::Play {
            lead: 480,
            underrun: false
        }
    ));
    assert_eq!(playout.pcm().len(), (480 + 240) * 2);
    assert_eq!(
        playout.packet(None, 720),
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
        playout.packet(Some(&packet), 0),
        Fed::Play { lead: 480, .. }
    ));
    assert_eq!(playout.pcm().len(), (480 + 240) * 2);
    assert!(playout.pcm()[480 * 2..].iter().all(|&v| v == 0.5));
    assert_eq!(playout.packet(None, 720), Fed::Play { lead: 0, underrun: false });
    assert_eq!(playout.pcm().len(), 240 * 2, "one packet of silence");
    assert!(playout.pcm().iter().all(|&v| v == 0.0));
    // The device asks for 500 samples: whole packets of silence cover it, as Opus
    // concealment does, and the packets they stand for are skipped when they arrive.
    let filled = playout.starve(500).len();
    assert_eq!(filled, 3 * 240 * 2);
    assert_eq!(playout.packet(Some(&packet), 0), Fed::Dropped);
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
    let late = run(480, |n| {
        if (100..108).contains(&n) {
            (540, false)
        } else {
            on_time(n)
        }
    });
    assert_eq!((late.silent, late.underruns), (0, 0));
    assert!(
        late.concealed >= 6 && late.dropped > 0,
        "{} concealed, {} skipped",
        late.concealed,
        late.dropped
    );
    assert!(late.late_max <= run(480, on_time).late_max + 240);
}

#[test]
fn an_outage_longer_than_concealment_falls_back_to_silence_and_starts_again() {
    let source = packets(2);
    let mut playout = playout(480);
    playout.packet(Some(&source[0]), 0);
    let mut concealed = 0;
    for _ in 0..30 {
        concealed += playout.starve(480).len() / 2;
    }
    assert_eq!(
        concealed,
        48 * CONCEAL_MS,
        "{CONCEAL_MS} ms concealed, then silence"
    );
    assert_eq!(
        playout.packet(Some(&source[1]), 0),
        Fed::Play {
            lead: 480,
            underrun: true
        }
    );
    assert_eq!(
        playout.pcm().len(),
        (480 + 240) * 2,
        "a new start is played, not skipped"
    );
}

#[test]
fn nothing_is_concealed_before_the_first_packet_or_after_a_stop() {
    let source = packets(1);
    let mut playout = playout(480);
    assert!(playout.starve(480).is_empty());
    playout.packet(Some(&source[0]), 0);
    playout.stop();
    assert!(playout.starve(480).is_empty());
    assert_eq!(playout.take_concealed(), 0);
}

#[test]
fn without_device_requests_an_empty_queue_is_an_underrun_led_with_silence() {
    let source = packets(2);
    let mut playout = playout(480);
    playout.without_requests();
    playout.packet(Some(&source[0]), 0);
    assert_eq!(
        playout.packet(Some(&source[1]), 0),
        Fed::Play {
            lead: 480,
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
    trims: usize,
    /// Dropped at the queue's limit, unfaded: what the trim keeps from happening.
    full: usize,
    /// The least queued over the last quarter of the run, in samples: the latency that stays.
    late_min: usize,
    /// When the device ran short and concealment stood in, in ms.
    starved: Vec<u64>,
}

/// `seconds` of packets in pairs every 10 ms, as hosts send them, to a device taking `request`
/// samples at a time on its own clock, slower by `ppm` (negative: faster). `held(pair)` holds
/// a pair back in ms; the receiver hands packets over in order. `trim` off plays as before.
fn drift(seconds: u64, ppm: f64, request: usize, held: impl Fn(usize) -> u64, trim: bool) -> Drift {
    let source: Vec<Vec<u8>> = (0..200).map(pcm_tone).collect();
    let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, request);
    let mut result = Drift { late_min: usize::MAX, ..Drift::default() };
    let (end, period) = (seconds * 1_000_000, request as f64 * 1000.0 / 48.0 * (1.0 + ppm / 1e6));
    let mut network = std::collections::VecDeque::new();
    let (mut queued, mut started, mut pair, mut next_pair, mut released, mut sent) = (0, false, 0, 0, 0, 0);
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
            if !trim {
                playout.above = 0;
            }
            match playout.packet(Some(&source[sent % source.len()]), queued) {
                Fed::Play { .. } => {
                    queued += playout.pcm().len() / 2;
                    started = true;
                }
                Fed::Trimmed => result.trims += 1,
                Fed::Dropped => result.full += usize::from(queued > playout.max_queued),
                Fed::Failed => panic!("a packet failed to decode"),
            }
            sent += 1;
        }
        if started && at as f64 >= pulls * period {
            pulls += 1.0;
            if queued < request {
                let filled = playout.starve(request - queued).len() / 2;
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
fn a_slow_device_clock_is_trimmed_a_packet_at_a_time_before_the_queue_limit() {
    for request in [480, 1024] {
        // 35 ppm measured: 42 ms of surplus in 20 minutes, which ran into the queue's limit.
        let untrimmed = drift(1200, 35.0, request, |_| 0, false);
        assert!(untrimmed.full > 0, "{request}: untrimmed, the limit drops");
        // The lead led with on an empty queue; trims start a packet above it.
        let lead = request.max(480);
        for (seconds, ppm) in [(1200, 35.0), (300, 300.0)] {
            let run = drift(seconds, ppm, request, |_| 0, true);
            assert_eq!(run.full, 0, "{request}, {ppm} ppm");
            // A trim a packet of surplus, less what the queue held below the trim line first
            // (up to the lead and a packet, depending on the device's phase).
            let surplus = (seconds as f64 * ppm / 1e6 * 1000.0 / 5.0) as usize;
            assert!(
                (surplus.saturating_sub(lead / 240 + 2)..=surplus + 1).contains(&run.trims),
                "{request}, {ppm} ppm: {} trims for {surplus} packets of drift",
                run.trims
            );
            // What stays is at most two packets over the lead (`full` above: the peaks never
            // reach the limit).
            assert!(run.late_min <= lead + 2 * 240, "{request}, {ppm} ppm: at least {} queued", run.late_min);
        }
    }
}

#[test]
fn steady_state_fast_devices_and_jitter_bursts_are_never_trimmed() {
    // A 30 ms hold every 3 s, and a 12 ms one every 0.5 s.
    let jitter = |pair: usize| match pair {
        p if p % 300 == 7 => 30,
        p if p % 50 == 3 => 12,
        _ => 0,
    };
    for request in [480, 1024] {
        for ppm in [0.0, -35.0, -300.0] {
            for bursts in [false, true] {
                let run = drift(300, ppm, request, |p| if bursts { jitter(p) } else { 0 }, true);
                assert_eq!(run.trims, 0, "{request}, {ppm} ppm, bursts {bursts}");
                if ppm == 0.0 {
                    assert_eq!(run.full, 0, "{request}, bursts {bursts}");
                }
            }
        }
        // Jitter on top of drift still trims only the drift. A queue that dips below the trim
        // line every 0.5 s is never trimmed, so the drift case has only the 3 s holds: with a
        // 1024-sample device period on top, the 12 ms ones leave the limit to drop as before.
        let run = drift(1200, 35.0, request, |p| if p % 300 == 7 { 30 } else { 0 }, true);
        assert_eq!(run.full, 0, "{request}");
        // The 5 s cushion hold decays a burst-grown cushion sooner than the old 15 s one did,
        // letting one more drift packet reach the trim line over 1200 s (11 trims at 480).
        assert!((4..=12).contains(&run.trims), "{request}: {} trims", run.trims);
    }
}

#[test]
fn a_minute_of_late_bursts_grows_the_cushion_once_and_trims_it_back_after() {
    // #68: for a minute the packets arrived late p50 10 p99 16 max 18 ms, as four at a time
    // every 20 ms do (here from 10 s to 70 s); each burst used to starve the device, its packets were skipped, and
    // the next burst starved it again for the whole minute.
    let held = |pair: usize| match pair {
        p if (1000..7000).contains(&p) && p % 2 == 0 => 10 + if p % 26 == 0 { 3 } else { 0 },
        _ => 0,
    };
    for request in [480, 1024] {
        let run = drift(100, 0.0, request, held, true);
        let during = run.starved.iter().filter(|&&ms| (11_000..70_000).contains(&ms)).count();
        assert!(during <= 2, "{request}: starved {during} times once the bursts settled");
        assert!(run.starved.iter().filter(|&&ms| ms >= 70_000).count() == 0, "{request}: clean after");
        assert_eq!(run.full, 0, "{request}");
        // The cushion the bursts needed is trimmed away once they stop.
        let lead = request.max(480);
        assert!(run.late_min <= lead + 2 * 240, "{request}: {} queued at the end", run.late_min);
    }
}

#[test]
fn a_trimmed_packet_fades_into_the_next_without_a_click() {
    let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 480);
    let mut out: Vec<f32> = Vec::new();
    let mut trimmed = None;
    // The queue sits 15 ms above the lead: the 400th packet, 2 s on, is trimmed.
    for n in 0..402 {
        match playout.packet(Some(&pcm_tone(n)), 480 + 720) {
            Fed::Play { lead, .. } => out.extend(playout.pcm()[lead * 2..].iter().step_by(2)),
            Fed::Trimmed => trimmed = Some(n),
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(trimmed, Some(399));
    // The tone moves at most this much a sample; the splice without the fade jumps ~0.3.
    let natural = 0.5 * std::f32::consts::TAU * 440.0 / 48000.0;
    let worst = out.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max);
    assert!(worst <= natural * 1.5, "a step of {worst}, the tone's own {natural}");
}

#[test]
fn a_full_queue_drops_packets() {
    let source = packets(1);
    let mut playout = playout(480);
    assert_eq!(
        playout.packet(Some(&source[0]), 48 * QUEUE_MS + 241),
        Fed::Dropped
    );
}

#[test]
fn sustained_clean_delivery_reduces_lead_to_one_packet_and_trims_surplus() {
    for device_frames in [0, 128] {
        let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, device_frames);
        assert_eq!(
            playout.lead, 480,
            "starts at 10 ms lead (device_frames={device_frames})"
        );
        assert_eq!(playout.min_lead, 240);

        // Queue sits at 600 samples (12.5 ms): below base_lead + frame (720), so nothing trims
        // while lead is 10 ms. After CLEAN_REDUCE_MS (800 x 5 ms packets), lead steps down to
        // 1 packet (240) and TRIM_AFTER_MS (400 x 5 ms packets) trims the surplus smoothly.
        let mut queued = 0usize;
        let mut trims = 0usize;
        for n in 0..1250 {
            let fed = playout.packet(Some(&pcm_tone(n)), queued);
            match fed {
                Fed::Play { lead, underrun } => {
                    assert!(!underrun);
                    if n == 0 {
                        assert_eq!(lead, 480);
                        queued = 600;
                    } else {
                        assert_eq!(lead, 0);
                    }
                }
                Fed::Trimmed => {
                    assert!(n >= 800, "no trim before CLEAN_REDUCE_MS (trimmed at {n})");
                    trims += 1;
                    queued = queued.saturating_sub(240);
                }
                other => panic!("unexpected {other:?} at {n}"),
            }
            if n == 798 {
                assert_eq!(playout.lead, 480, "still 10 ms before 4000 ms");
                assert_eq!(trims, 0);
            }
            if n == 799 {
                assert_eq!(playout.lead, 240, "steps down to 1 packet at 4000 ms");
            }
        }
        assert_eq!(
            trims, 1,
            "trims surplus down into [min_lead, min_lead + frame]"
        );
        assert_eq!(queued, 360);
    }
}

#[test]
fn single_starve_or_concealment_immediately_restores_base_lead() {
    let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 128);
    assert_eq!(
        playout.packet(Some(&pcm_tone(0)), 0),
        Fed::Play {
            lead: 480,
            underrun: false
        }
    );
    for n in 1..800 {
        assert_eq!(
            playout.packet(Some(&pcm_tone(n)), 300),
            Fed::Play {
                lead: 0,
                underrun: false
            }
        );
    }
    assert_eq!(playout.lead, 240);

    // A single starve immediately restores the 10 ms base_lead and resets the clean counter.
    assert!(!playout.starve(128).is_empty());
    assert_eq!(playout.lead, 480);
    assert_eq!(playout.clean_samples, 0);
    assert_eq!(playout.packet(Some(&pcm_tone(800)), 300), Fed::Dropped);

    // Full 4000 ms of clean packets is required again to reduce lead back to 240.
    for n in 801..1600 {
        assert_eq!(
            playout.packet(Some(&pcm_tone(n)), 300),
            Fed::Play {
                lead: 0,
                underrun: false
            }
        );
    }
    assert_eq!(playout.lead, 480);
    assert_eq!(
        playout.packet(Some(&pcm_tone(1600)), 300),
        Fed::Play {
            lead: 0,
            underrun: false
        }
    );
    assert_eq!(playout.lead, 240);

    // A single lost packet concealment also restores base_lead immediately.
    assert_eq!(
        playout.packet(None, 300),
        Fed::Play {
            lead: 0,
            underrun: false
        }
    );
    assert_eq!(playout.lead, 480);
    assert_eq!(playout.clean_samples, 0);

    // Post-outage recovery still leads with 10 ms (480 samples).
    for _ in 0..30 {
        let _ = playout.starve(240);
    }
    assert_eq!(
        playout.packet(Some(&pcm_tone(1601)), 0),
        Fed::Play {
            lead: 480,
            underrun: true
        }
    );
    assert_eq!(playout.lead, 480);
}

#[test]
fn dropped_packets_still_advance_opus_decoder_state() {
    let source = packets(20);
    let mut reference = playout(480);
    let mut dropped_overflow = playout(480);
    let mut played_after_starve = playout(480);
    let mut dropped_owed = playout(480);
    let mut skipped_without_decode = playout(480);

    // Prime all decoders identically through packet 9.
    for (idx, pkt) in source.iter().enumerate().take(10) {
        let q = if idx == 0 { 0 } else { 480 };
        assert!(matches!(reference.packet(Some(pkt), q), Fed::Play { .. }));
        assert!(matches!(dropped_overflow.packet(Some(pkt), q), Fed::Play { .. }));
        assert!(matches!(played_after_starve.packet(Some(pkt), q), Fed::Play { .. }));
        assert!(matches!(dropped_owed.packet(Some(pkt), q), Fed::Play { .. }));
        assert!(matches!(
            skipped_without_decode.packet(Some(pkt), q),
            Fed::Play { .. }
        ));
    }

    // Overflow drop packets 10..14 on `dropped_overflow`, while `reference` plays them normally.
    // On `dropped_owed`, starve for 4 packets then drop packets 10..14 as owed (still decoded),
    // comparing against `played_after_starve` (identical starve + played 10..14) and
    // `skipped_without_decode` (identical starve, skipping decode of 10..14).
    assert_eq!(played_after_starve.starve(4 * 240).len(), 4 * 240 * 2);
    played_after_starve.owed = 0;
    assert_eq!(dropped_owed.starve(4 * 240).len(), 4 * 240 * 2);
    assert_eq!(skipped_without_decode.starve(4 * 240).len(), 4 * 240 * 2);
    skipped_without_decode.owed = 0;
    for pkt in &source[10..14] {
        assert!(matches!(reference.packet(Some(pkt), 480), Fed::Play { .. }));
        assert!(matches!(played_after_starve.packet(Some(pkt), 480), Fed::Play { .. }));
        assert_eq!(
            dropped_overflow.packet(Some(pkt), dropped_overflow.max_queued + 1),
            Fed::Dropped
        );
        assert!(dropped_overflow.pcm().is_empty());
        assert_eq!(dropped_owed.packet(Some(pkt), 480), Fed::Dropped);
        assert!(dropped_owed.pcm().is_empty());
    }

    // Packet 14 plays on all decoders.
    assert!(matches!(reference.packet(Some(&source[14]), 480), Fed::Play { .. }));
    assert!(matches!(dropped_overflow.packet(Some(&source[14]), 480), Fed::Play { .. }));
    assert!(matches!(played_after_starve.packet(Some(&source[14]), 480), Fed::Play { .. }));
    assert!(matches!(dropped_owed.packet(Some(&source[14]), 480), Fed::Play { .. }));
    assert!(matches!(
        skipped_without_decode.packet(Some(&source[14]), 480),
        Fed::Play { .. }
    ));

    let max_diff = |a: &[f32], b: &[f32]| -> f32 {
        a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max)
    };

    let diff_overflow = max_diff(reference.pcm(), dropped_overflow.pcm());
    assert!(
        diff_overflow < 1e-6,
        "overflow drop diverged Opus state (max diff {diff_overflow})"
    );
    let diff_owed = max_diff(played_after_starve.pcm(), dropped_owed.pcm());
    assert!(
        diff_owed < 1e-6,
        "owed drop diverged Opus state (max diff {diff_owed})"
    );
    let diff_skipped = max_diff(played_after_starve.pcm(), skipped_without_decode.pcm());
    assert!(
        diff_skipped > 0.01,
        "sanity check: skipping decode must measurably diverge Opus state (max diff {diff_skipped})"
    );
}

#[test]
fn opus_plc_is_capped_and_fades_smoothly_to_silence() {
    let source = packets(6);
    let mut playout = playout(240);
    for (idx, pkt) in source.iter().enumerate() {
        let q = if idx == 0 { 0 } else { 480 };
        assert!(matches!(playout.packet(Some(pkt), q), Fed::Play { .. }));
    }

    // Pull concealment one 5 ms packet at a time until capped.
    let mut blocks: Vec<Vec<f32>> = Vec::new();
    for _ in 0..20 {
        let pcm = playout.starve(240);
        if pcm.is_empty() {
            break;
        }
        blocks.push(pcm.to_vec());
    }
    let expected_blocks = CONCEAL_MS / 5;
    assert_eq!(blocks.len(), expected_blocks, "PLC capped at {CONCEAL_MS} ms");

    let rms = |s: &[f32]| -> f32 {
        (s.iter().map(|v| v * v).sum::<f32>() / s.len().max(1) as f32).sqrt()
    };
    let first_rms = rms(&blocks[0]);
    let last_rms = rms(blocks.last().unwrap());
    assert!(first_rms > 0.1, "first 5 ms PLC block retains tone ({first_rms})");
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
        assert!(matches!(lost_playout.packet(Some(pkt), q), Fed::Play { .. }));
    }
    let mut last_lost_rms = 1.0f32;
    for _ in 0..(CONCEAL_MS / 5 + 2) {
        assert!(matches!(lost_playout.packet(None, 480), Fed::Play { .. }));
        last_lost_rms = rms(lost_playout.pcm());
    }
    assert_eq!(
        last_lost_rms, 0.0,
        "consecutive lost packets silence completely past CONCEAL_MS"
    );
}

#[test]
fn periodic_bursts_hold_grown_cushion_and_decay_slowly_without_sawtooth() {
    // Periodic 18 ms jitter bursts every 3 s for 45 s (between the old 1 s BURSTS_MS and
    // 2 s TRIM_AFTER_MS that used to sawtooth), followed by 35 s of clean arrivals.
    let held = |pair: usize| match pair {
        p if (200..4700).contains(&p) && p % 300 == 0 => 18,
        _ => 0,
    };
    let run = drift(80, 0.0, 480, held, true);
    let after_settle = run
        .starved
        .iter()
        .filter(|&&ms| (8_000..47_000).contains(&ms))
        .count();
    assert_eq!(
        after_settle, 0,
        "grown cushion absorbs 3 s periodic bursts without sawtooth starves: {:?}",
        run.starved
    );
    assert_eq!(run.full, 0);
    assert!(
        run.late_min <= 480 + 2 * 240,
        "cushion steps back down after bursts stop (late_min={})",
        run.late_min
    );

    // Directly verify hysteresis timing: after growing lead above base_lead, hold across
    // CUSHION_HOLD_MS of clean arrivals before stepping down one packet per CUSHION_STEP_MS.
    let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 480);
    assert!(matches!(playout.packet(Some(&pcm_tone(0)), 0), Fed::Play { .. }));
    // First starve + owed drop + resumed packet starts the burst window.
    assert!(!playout.starve(240).is_empty());
    assert_eq!(playout.packet(Some(&pcm_tone(1)), 240), Fed::Dropped);
    assert!(matches!(playout.packet(Some(&pcm_tone(2)), 240), Fed::Play { .. }));
    // Second starve within BURSTS_MS activates bursts and grows lead by 2 packets (+480 -> 960).
    assert!(!playout.starve(480).is_empty());
    assert!(playout.bursts);
    assert_eq!(playout.lead, 960);
    assert!(matches!(playout.packet(Some(&pcm_tone(3)), 480), Fed::Play { .. }));
    assert!(matches!(playout.packet(Some(&pcm_tone(4)), 720), Fed::Play { .. }));

    // Clear burst mode after BURSTS_MS of clean packets; cushion must stay at 960.
    let mut n = 5usize;
    while playout.bursts {
        assert_eq!(
            playout.packet(Some(&pcm_tone(n)), 960),
            Fed::Play {
                lead: 0,
                underrun: false,
            }
        );
        n += 1;
    }
    assert!(!playout.bursts);
    assert_eq!(playout.lead, 960);
    // The packet that cleared burst mode counted as the first 5 ms of clean delivery.
    let remaining_hold = (48 * CUSHION_HOLD_MS - playout.clean_samples) / 240;
    assert!(remaining_hold >= CUSHION_HOLD_MS / 5 - 1);

    // Across the rest of CUSHION_HOLD_MS - 5 ms of clean packets, cushion stays held at 960.
    for _ in 0..(remaining_hold - 1) {
        assert_eq!(
            playout.packet(Some(&pcm_tone(n)), 960),
            Fed::Play {
                lead: 0,
                underrun: false,
            }
        );
        n += 1;
    }
    assert_eq!(playout.lead, 960, "cushion held for full CUSHION_HOLD_MS");

    // One more clean packet hits CUSHION_HOLD_MS -> steps down by exactly 1 packet (960 -> 720).
    assert!(matches!(playout.packet(Some(&pcm_tone(n)), 960), Fed::Play { .. }));
    n += 1;
    assert_eq!(playout.lead, 720);

    // Next step-down waits CUSHION_STEP_MS (720 -> 480).
    for _ in 0..(CUSHION_STEP_MS / 5 - 1) {
        assert!(matches!(playout.packet(Some(&pcm_tone(n)), 720), Fed::Play { .. }));
        n += 1;
    }
    assert_eq!(playout.lead, 720);
    assert!(matches!(playout.packet(Some(&pcm_tone(n)), 720), Fed::Play { .. }));
    assert_eq!(playout.lead, 480);
}

#[test]
fn set_device_frames_updates_cushion_for_hotplugged_device() {
    let mut playout = Playout::new(AudioDecoder::Pcm { channels: 2 }, 5, 256);
    assert_eq!(playout.base_lead, 480);
    assert_eq!(playout.lead, 480);

    // Switching to a Bluetooth / CoreAudio output with a 1024-frame period raises base_lead,
    // min_lead, max_queued, and active lead immediately.
    playout.set_device_frames(1024);
    assert_eq!(playout.base_lead, 1024);
    assert_eq!(playout.min_lead, 1024);
    assert_eq!(playout.lead, 1024);
    assert!(playout.max_queued >= 2 * 1024 + 240);
}

#[test]
fn muted_playout_is_silent_and_the_sound_comes_back_in_step() {
    let packets = packets(12);
    let mut p = playout(0);
    let loud = |pcm: &[f32]| pcm.iter().any(|s| s.abs() > 1e-3);
    assert!(matches!(p.packet(Some(&packets[0]), 0), Fed::Play { .. }));
    assert!(matches!(p.packet(Some(&packets[1]), 480), Fed::Play { .. }));
    assert!(loud(p.pcm()), "the tone plays unmuted");

    p.set_muted(true);
    for packet in &packets[2..6] {
        assert!(matches!(p.packet(Some(packet), 480), Fed::Play { .. }), "packets still play, as silence");
        assert!(!p.pcm().is_empty() && !loud(p.pcm()), "muted: silence");
    }
    // Concealment for a starved device is silent too, and still counted.
    assert!(!p.starve(240).is_empty());
    assert!(!loud(p.pcm()), "muted concealment: silence");
    assert_eq!(p.take_concealed(), 1);
    // Concealment stood in for that packet's time: it is skipped as ever.
    assert_eq!(p.packet(Some(&packets[6]), 480), Fed::Dropped);

    p.set_muted(false);
    let mut sound = false;
    for packet in &packets[7..] {
        if matches!(p.packet(Some(packet), 480), Fed::Play { .. }) {
            sound |= loud(p.pcm());
        }
    }
    assert!(sound, "the tone comes back once unmuted");
}
