//! The loss readers against the real receiver, for a host that sends each frame of a game once and
//! a picture that stands still ever less often, down to twice a second. A frame lost from the still
//! picture must not read as a bad network, but loss that goes on must. A running game's loss counts
//! as it always has.

use nightjar_policy::client_hint::Bitrate;
use nightjar_policy::health::StreamHealth;
use nightjar_policy::overlay::{Health, health};
use nightjar_policy::stats::{LossWindow, Stats};

use super::*;

const SECOND: u64 = 1_000_000;

/// Frames sent once each at `fps` for `seconds`.
fn game(fps: u64, seconds: u64) -> Vec<u64> {
    (0..fps * seconds).map(|i| i * SECOND / fps).collect()
}

/// A 60 fps game of `game_s` seconds that stops, and `still_s` seconds of its last picture: 23
/// repeats in the first of them, then 5 and 4, then 2 a second.
fn stopped(game_s: u64, still_s: u64) -> Vec<u64> {
    let mut at = game(60, game_s);
    let stop = *at.last().unwrap();
    at.extend((1..=15).map(|i| stop + i * SECOND / 60));
    at.extend((1..=8).map(|i| stop + SECOND / 4 + i * 93_000));
    for second in 1..still_s {
        let repeats = [5, 4, 2][(second as usize - 1).min(2)];
        at.extend((1..=repeats).map(|i| stop + second * SECOND + i * SECOND / repeats));
    }
    at
}

/// Sends a frame at each of `times` but for those `lost` says never arrive, and returns the
/// receiver's counters after each. The host answers a key frame request 5 ms later.
fn run(times: &[u64], lost: impl Fn(usize) -> bool) -> Vec<(u64, VideoStats)> {
    let mut host = Host::new();
    let mut rx = VideoReceiver::new(config(0x1));
    let mut counters = Vec::new();
    let mut send = |at: u64, key: bool, arrives: bool| {
        let (payload, kind) = if key {
            (h264_idr(), 2)
        } else {
            (h264_p(100), 1)
        };
        let packets = host.frame(&payload, kind);
        let mut events = Vec::new();
        for packet in packets.iter().filter(|_| arrives) {
            rx.receive(packet, at, &mut events);
        }
        let mut wants_key = false;
        for event in events {
            match event {
                VideoEvent::Frame(frame) => rx.frame_decoded(frame.frame_type),
                VideoEvent::Signal(signal) => wants_key |= signal == VideoSignal::RequestIdr,
                VideoEvent::Chunk { .. } => {}
            }
        }
        counters.push((at, rx.stats()));
        wants_key
    };
    for (i, &at) in times.iter().enumerate() {
        if send(at, i == 0, !lost(i)) {
            send(at + 5_000, true, true);
        }
    }
    counters
}

/// One stats tick as the desktop reads it.
#[derive(Clone, Copy)]
struct Tick {
    /// The share of frames this tick lost, and what of it may be judged.
    percent: Option<f32>,
    judged: Option<f32>,
}

/// Reads the counters once a second, the first time after `phase` µs.
fn ticks(counters: &[(u64, VideoStats)], phase: u64) -> Vec<Tick> {
    let mut window = LossWindow::default();
    let mut last = VideoStats::default();
    let end = counters.last().unwrap().0;
    (0..)
        .map(|second| phase + second * SECOND)
        .take_while(|&at| at <= end)
        .map(|at| {
            let seen = counters.partition_point(|&(sent, _)| sent <= at);
            let stats = seen.checked_sub(1).map_or(last, |i| counters[i].1);
            let completed = stats.frames_completed - last.frames_completed;
            let drops = stats.frame_drops - last.frame_drops;
            last = stats;
            let percent = (completed + drops > 0)
                .then(|| (drops as f64 * 100.0 / (completed + drops) as f64) as f32);
            Tick {
                percent,
                judged: window.judge(stats.newest_frame, stats.frames_completed, percent),
            }
        })
        .collect()
}

/// What the overlay's mark, the bitrate hint and Stream Doctor make of a loss at every tick:
/// ticks marked, bitrate cuts and network stalls.
fn verdicts(losses: impl Iterator<Item = Option<f32>>) -> (usize, usize, usize) {
    let mut hint = Bitrate::new(20_000, 0, 0);
    let mut doctor = StreamHealth::default();
    let (mut marked, mut cuts, mut now_ms) = (0, 0, 0);
    for loss_percent in losses {
        now_ms += 1000;
        let mark = health(None, None, None, Some(8.0), loss_percent, None, 0);
        marked += usize::from(mark != Health::Good);
        let stats = Stats {
            now_ms,
            recent_video: true,
            fps: 60,
            loss_percent,
            jitter_ms: Some(1.0),
            ..Stats::default()
        };
        doctor.add(&stats);
        if let Some(kbps) = hint.sample(&stats) {
            cuts += usize::from(kbps < hint.current_kbps());
            hint.applied(kbps, now_ms);
        }
    }
    (marked, cuts, doctor.report(now_ms).stalls)
}

#[test]
fn a_gap_counts_every_frame_the_host_sent() {
    // Frames 21 to 60 of 100 never arrive.
    let counters = run(&game(60, 2)[..100], |i| (20..60).contains(&i));
    let (_, before) = counters[19];
    let (_, after) = *counters.last().unwrap();
    assert_eq!((before.newest_frame, before.frames_completed), (20, 20));
    // The key frame that repaired the gap is one more.
    assert_eq!(after.newest_frame, 101);
    assert_eq!(after.frames_completed, 60);
    assert_eq!(
        after.frame_drops, 2,
        "the gap, and the frame that needed it"
    );
}

#[test]
fn a_frame_lost_from_a_still_picture_is_no_sign_of_a_bad_network() {
    let times = stopped(4, 12);
    let stop = game(60, 4).len();
    let still = times.partition_point(|&at| at < times[stop - 1] + SECOND * 3 / 2);
    // To the last one that every reader still hears of.
    for lost in stop..times.len() - 4 {
        let counters = run(&times, |i| i == lost);
        for phase in (0..SECOND).step_by(50_000) {
            let ticks = ticks(&counters, phase);
            let case = format!("repeat {} lost, read from {phase} µs", lost - stop);
            if lost < still {
                // The game's last frames count along: at worst one frame lost of 24.
                assert!(ticks.iter().all(|tick| tick.judged < Some(8.4)), "{case}");
                continue;
            }
            let judged = verdicts(ticks.iter().map(|tick| tick.judged));
            assert_eq!(judged, (0, 0, 0), "{case}");
            // Its bare share marks it red, cuts the bitrate and counts as a stall.
            let bare = verdicts(ticks.iter().map(|tick| tick.percent));
            assert_eq!(bare, (1, 1, 1), "{case}");
        }
    }
}

#[test]
fn a_running_games_loss_is_judged_as_before() {
    type Lost = fn(usize) -> bool;
    let losses: [(&str, Lost); 4] = [
        ("one frame", |i| i == 300),
        ("one in fifty", |i| i % 50 == 49),
        ("a stall of 48 frames", |i| (300..348).contains(&i)),
        ("one in five", |i| i % 5 == 4),
    ];
    for fps in [24, 30, 60, 120] {
        for (name, lost) in losses {
            let counters = run(&game(fps, 16), lost);
            for phase in (SECOND..2 * SECOND).step_by(100_000) {
                let ticks = ticks(&counters, phase);
                for (second, tick) in ticks.iter().enumerate() {
                    assert_eq!(
                        tick.judged, tick.percent,
                        "{name} at {fps} fps, second {second} from {phase} µs"
                    );
                }
                let (marked, ..) = verdicts(ticks.iter().map(|tick| tick.judged));
                assert!(marked > 0, "{name} at {fps} fps");
            }
        }
    }
}

#[test]
fn a_slow_games_loss_is_still_judged() {
    // One frame in two, five or ten, and the one after it, which needs it, at so many frames in two
    // seconds. With the key frames that answer, 17 of them make seconds of 7 to 12 frames, which
    // count as still and as running in turn.
    for (frames, one_in) in [
        (16, 2),
        (16, 10),
        (17, 5),
        (17, 10),
        (24, 2),
        (24, 10),
        (40, 10),
    ] {
        let times: Vec<_> = (0..frames * 10).map(|i| i * 2 * SECOND / frames).collect();
        let counters = run(&times, |i| i as u64 % one_in == one_in - 1);
        let ticks = ticks(&counters, SECOND);
        let case = format!("one in {one_in} of {frames} frames in two seconds");
        for (second, tick) in ticks.iter().enumerate().skip(3) {
            if tick.percent > Some(0.0) {
                assert!(tick.judged > Some(5.0), "{case}, second {second}");
            }
        }
        let (marked, cuts, stalls) = verdicts(ticks.iter().map(|tick| tick.judged));
        assert!(
            marked > 10 && cuts >= 3 && stalls > 0,
            "{case}: {marked} marked, {cuts} cuts, {stalls} stalls"
        );
    }
}

#[test]
fn a_still_picture_that_keeps_losing_frames_is_judged() {
    // Every third frame and the one after it, which needs it, for half a minute.
    let times = stopped(4, 60);
    let still = game(60, 4).len() + 40;
    let counters = run(&times, |i| (still..still + 60).contains(&i) && i % 3 == 0);
    for phase in (0..SECOND).step_by(100_000) {
        let ticks = ticks(&counters, phase);
        let lossy: Vec<_> = ticks
            .iter()
            .filter(|tick| tick.percent > Some(0.0))
            .collect();
        assert!(lossy.len() >= 19, "{} from {phase} µs", lossy.len());
        assert!(
            lossy[2..].iter().all(|tick| tick.judged > Some(40.0)),
            "read from {phase} µs"
        );
        // It is over with the first second that loses nothing.
        let (marked, cuts, stalls) = verdicts(ticks.iter().map(|tick| tick.judged));
        assert_eq!((marked, stalls), (lossy.len() - 2, 1), "from {phase} µs");
        assert!(cuts >= 3, "{cuts} cuts from {phase} µs");
    }
}

#[test]
fn a_still_picture_that_loses_its_connection_is_judged() {
    // Nothing arrives for three seconds, six frames in a row.
    let times = stopped(4, 14);
    let gap = times.len() - 12;
    let counters = run(&times, |i| (gap..gap + 6).contains(&i));
    for phase in (0..SECOND).step_by(50_000) {
        let ticks = ticks(&counters, phase);
        assert_eq!(
            verdicts(ticks.iter().map(|tick| tick.judged)),
            (1, 1, 1),
            "read from {phase} µs"
        );
    }
    // One more frame lost half a minute later is a single one again.
    let times = stopped(4, 60);
    let gap = game(60, 4).len() + 40;
    let counters = run(&times, |i| (gap..gap + 6).contains(&i) || i == gap + 76);
    let ticks = ticks(&counters, 0);
    assert_eq!(verdicts(ticks.iter().map(|tick| tick.judged)), (1, 1, 1));
}
