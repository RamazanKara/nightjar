//! Unit tests for FEC reporting, FEC summaries and transport feedback on [`ControlSession`].

use super::*;
use crate::control::FrameFecStatus;
use rubylight_protocol::fec_report::FecReport;

#[test]
fn fec_reports_ride_with_the_ping_and_are_bounded() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    s.start(t0);
    for frame in 0..FEC_STATUS_QUEUE_BOUND as u32 + 2 {
        s.frame_fec_status(FrameFecStatus {
            frame_index: frame,
            multi_fec_block_count: 1,
            ..Default::default()
        });
    }
    s.poll(t0);
    let sent = host_reads(&mut s);
    let fec: Vec<_> = sent.iter().filter(|m| m.2 == 0x5502).collect();
    assert_eq!(fec.len(), FEC_STATUS_QUEUE_BOUND);
    assert_eq!(s.fec_status_overflow(), (2, 0));
    assert!(fec.iter().all(|m| m.1 == Delivery::Unsequenced));
    assert_eq!(sent.last().unwrap().2, 0x0200);
}

/// The connection statuses of a stream that sends a frame every `interval`. Those `lost` names
/// never arrive, and the one after them, which needs them, never completes.
fn statuses(
    interval: Duration,
    frames: u32,
    lost: impl Fn(u32) -> bool,
) -> Vec<(u32, ConnectionStatus)> {
    let mut s = session(SessionOptions::default());
    let start = Instant::now();
    let mut statuses = Vec::new();
    for frame in (1..=frames).filter(|&frame| !lost(frame)) {
        s.frame_seen(frame, start + interval * frame);
        if !lost(frame - 1) {
            s.frame_complete(frame, false);
        }
        statuses.extend(s.take_events().into_iter().filter_map(|event| match event {
            ControlEvent::ConnectionStatus(status) => Some((frame, status)),
            _ => None,
        }));
    }
    statuses
}

/// A host may send a picture that stands still only twice a second, six frames in an interval.
#[test]
fn two_frames_missing_from_a_still_picture_are_no_slow_connection() {
    let half = Duration::from_millis(500);
    // Anywhere in an interval.
    for first in 10..20 {
        for gap in 1..=3 {
            let lost = |frame| (first..first + gap).contains(&frame);
            assert!(
                statuses(half, 60, lost).is_empty(),
                "{gap} lost from frame {first}"
            );
        }
        // Two seconds without a frame and the one that needs them: five.
        let lost = |frame| (first..first + 4).contains(&frame);
        let got: Vec<_> = statuses(half, 60, lost)
            .into_iter()
            .map(|(_, s)| s)
            .collect();
        assert_eq!(
            got,
            [ConnectionStatus::Poor, ConnectionStatus::Okay],
            "four lost from frame {first}"
        );
    }
    // A 30 fps stream that misses a third is judged at the end of its first interval, after the
    // three seconds it settles in.
    let (frame, status) = statuses(Duration::from_secs(1) / 30, 300, |frame| frame % 6 == 0)[0];
    assert_eq!(status, ConnectionStatus::Poor);
    assert!((181..=184).contains(&frame), "judged at frame {frame}");
}

/// Four of every six frames missing is no hiccup, however few they are.
#[test]
fn a_still_picture_that_keeps_losing_frames_is_a_slow_connection() {
    let half = Duration::from_millis(500);
    for shift in 0..3 {
        // Every third frame and the one that needs it, for half a minute.
        let got = statuses(half, 120, |frame| frame <= 60 && frame % 3 == shift);
        let [
            (poor, ConnectionStatus::Poor),
            (okay, ConnectionStatus::Okay),
        ] = got[..]
        else {
            panic!("{got:?}");
        };
        // After the three seconds it settles in and two intervals, until one clean interval.
        assert!((19..=20).contains(&poor), "poor at frame {poor}");
        assert!((67..=73).contains(&okay), "okay at frame {okay}");
    }
}

/// While the connection counts as slow, a frame lost from the still picture does not add up with
/// the next interval, which would hold back the way out by another two.
#[test]
fn the_first_clean_interval_ends_a_slow_connection() {
    // Two seconds without a frame, and one more lost in the interval after they were judged.
    let lost = |frame: u32| (10..14).contains(&frame) || frame == 22;
    assert_eq!(
        statuses(Duration::from_millis(500), 60, lost),
        [(20, ConnectionStatus::Poor), (32, ConnectionStatus::Okay)]
    );
}

/// From 30 frames an interval on (10 fps) no verdict changes: a poor share of them is always at
/// least `CONN_POOR_MIN_LOST_FRAMES`.
#[test]
fn the_least_number_of_lost_frames_never_changes_a_running_games_verdict() {
    let mut s = session(SessionOptions::default());
    for total in 1..=1000 {
        for good in 0..=total + 1 {
            (s.interval_total_frames, s.interval_good_frames) = (total, good);
            let share = 100 - good.min(total) * 100 / total;
            let judged = s.interval_loss();
            if total >= 30 || share < 15 || total.saturating_sub(good) >= 5 {
                assert_eq!(judged, Some(share), "{good} of {total}");
            } else {
                assert_eq!(judged, None, "{good} of {total}");
            }
        }
    }
    (s.interval_total_frames, s.interval_good_frames) = (0, 0);
    assert_eq!(s.interval_loss(), None);
}

fn loss_status(frame: u32, failed: bool) -> FrameFecStatus {
    FrameFecStatus {
        total_parity_packets: 2,
        received_parity_packets: 1,
        missing_before_highest_received: if failed { 3 } else { 1 },
        fec_percentage: 20,
        multi_fec_block_count: 1,
        ..final_status(frame, 0, 10, if failed { 7 } else { 9 })
    }
}

#[test]
fn high_refresh_repairs_and_failures_reach_the_host_between_pings() {
    for hz in [120, 144, 240] {
        let mut s = session(SessionOptions::default());
        let start = Instant::now();
        s.start(start);
        s.poll(start);
        host_reads(&mut s);
        let mut frames = Vec::new();
        for frame in 1..=hz {
            let failed = frame % 11 == 0;
            s.frame_fec_status(loss_status(frame, failed));
            s.poll(start + Duration::from_secs_f64(f64::from(frame) / f64::from(hz)));
            let sent = host_reads(&mut s);
            let mut statuses = sent
                .iter()
                .filter(|m| m.2 == 0x5502)
                .map(|m| rubylight_wire::fec_status::Status::parse(&m.3).unwrap());
            if failed {
                let first = statuses.next().unwrap();
                assert_eq!(first.frame, frame);
                assert!(first.received_data + first.received_parity < first.data);
                frames.push(first.frame);
            }
            frames.extend(statuses.map(|status| status.frame));
            if frame == 8 {
                assert_eq!(frames.len(), 8);
            }
        }
        s.poll(start + Duration::from_millis(1100));
        frames.extend(
            host_reads(&mut s)
                .iter()
                .filter(|m| m.2 == 0x5502)
                .map(|m| {
                    rubylight_wire::fec_status::Status::parse(&m.3)
                        .unwrap()
                        .frame
                }),
        );
        frames.sort_unstable();
        assert_eq!(frames, (1..=hz).collect::<Vec<_>>());
        assert_eq!(s.fec_status_overflow(), (0, 0));
    }
}

#[test]
fn a_stalled_poll_keeps_failures_and_all_repairs_in_the_aggregate() {
    let mut s = fec_reporting();
    let t = Instant::now();
    s.start(t);
    s.poll(t);
    host_reads(&mut s);
    let count = FEC_STATUS_QUEUE_BOUND as u32 + 10;
    for frame in 1..=count {
        s.frame_fec_status(loss_status(frame, false));
        s.fec_block(
            FecBlock {
                frame,
                ..block(1, false)
            },
            t,
        );
    }
    s.frame_fec_status(loss_status(count + 1, true));
    s.poll(t + Duration::from_secs(1));
    let sent = host_reads(&mut s);
    assert_eq!(sent[0].2, 0x5502);
    assert_eq!(sent[0].3, loss_status(count + 1, true).encode());
    assert_eq!(s.fec_status_overflow(), (11, 0));
    let aggregate = sent.iter().find(|m| m.2 == 0x5539).unwrap();
    assert_eq!(
        FecReport::decode(&aggregate.3).unwrap().missing_shards,
        count
    );
    for frame in 1..=count {
        s.frame_fec_status(loss_status(frame, true));
    }
    s.frame_fec_status(loss_status(count + 1, false));
    assert_eq!(s.fec_status_overflow(), (12, 10));
}

/// Ten data and two parity shards of one frame, `missing` of them lost.
fn block(missing: u32, unrecovered: bool) -> FecBlock {
    FecBlock {
        frame: 1,
        block_count: 1,
        data_shards: 10,
        parity_shards: 2,
        arrived_shards: 12 - missing,
        missing_shards: if unrecovered { 0 } else { missing },
        unrecovered,
        ..FecBlock::default()
    }
}

#[test]
fn transport_feedback_goes_only_to_a_host_that_listed_it() {
    use rubylight_protocol::transport_feedback::TransportFeedback;
    let report = TransportFeedback {
        stride: 1,
        entries: vec![0, 10, rubylight_protocol::transport_feedback::NOT_RECEIVED],
        ..Default::default()
    };
    let t0 = Instant::now();
    let mut stock = session(SessionOptions::default());
    stock.start(t0);
    host_reads(&mut stock);
    stock.transport_feedback(report.clone());
    assert!(host_reads(&mut stock).is_empty());

    let mut s = ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5547],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    );
    s.start(t0);
    host_reads(&mut s);
    s.transport_feedback(report.clone());
    let sent = host_reads(&mut s);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1, Delivery::Unsequenced);
    assert_eq!(sent[0].2, 0x5547);
    assert_eq!(TransportFeedback::decode(&sent[0].3), Some(report.clone()));
    // A backlog drops reports instead of growing.
    for _ in 0..TRANSPORT_FEEDBACK_BACKLOG + 10 {
        s.transport_feedback(report.clone());
    }
    assert_eq!(host_reads(&mut s).len(), TRANSPORT_FEEDBACK_BACKLOG);
}

fn fec_reporting() -> ControlSession {
    ControlSession::new(
        HostCapabilities {
            control_messages: vec![0x5539],
            ..rubylight()
        },
        &KEY,
        SessionOptions::default(),
    )
}

fn reports(s: &mut ControlSession) -> Vec<(Delivery, FecReport)> {
    host_reads(s)
        .into_iter()
        .filter(|m| m.2 == 0x5539)
        .map(|m| (m.1, FecReport::decode(&m.3).unwrap()))
        .collect()
}

#[test]
fn a_block_that_could_not_be_recovered_is_reported_after_a_quarter_second() {
    let mut s = fec_reporting();
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let ms = |ms: u64| t0 + Duration::from_millis(ms);
    // A clean link reports once a second, on the ping's tick.
    s.fec_block(block(1, false), t0);
    for at in [100, 250, 500, 900] {
        s.poll(ms(at));
    }
    assert!(reports(&mut s).is_empty());
    s.poll(ms(1000));
    let clean = reports(&mut s);
    assert_eq!(clean.len(), 1);
    assert_eq!(clean[0].1.interval_ms, 1000);

    // A block lost 50 ms later goes at the first poll a quarter second after the last
    // report, between the ping's ticks too.
    s.fec_block(block(4, true), ms(1050));
    s.poll(ms(1100));
    s.poll(ms(1249));
    assert!(reports(&mut s).is_empty(), "never two within 250 ms");
    s.poll(ms(1255));
    let early = reports(&mut s);
    assert_eq!(early.len(), 1);
    assert_eq!(
        (early[0].1.seq, early[0].1.unrecovered_blocks, early[0].1.interval_ms),
        (1, 1, 255)
    );

    // Another loss right after waits out the quarter second again; then the cadence goes on
    // a second after the last report.
    s.fec_block(block(4, true), ms(1260));
    s.poll(ms(1300));
    s.poll(ms(1504));
    assert!(reports(&mut s).is_empty());
    s.poll(ms(1505));
    assert_eq!(reports(&mut s)[0].1.interval_ms, 250);
    s.fec_block(block(0, false), ms(1600));
    for at in [1700, 1800, 2000, 2400] {
        s.poll(ms(at));
    }
    assert!(reports(&mut s).is_empty());
    s.poll(ms(2600));
    assert_eq!(reports(&mut s)[0].1.interval_ms, 1095);
}

#[test]
fn a_lost_block_asks_the_control_thread_to_wake_for_its_early_report() {
    let mut s = fec_reporting();
    let t0 = Instant::now();
    s.start(t0);
    host_reads(&mut s);
    let ms = |ms: u64| t0 + Duration::from_millis(ms);
    s.poll(t0);
    s.fec_block(block(1, false), t0);
    s.fec_block(block(4, true), ms(50));
    s.poll(ms(100));
    // The ping at 200 ms is sooner than the quarter second the lost block waits for, so
    // the ping's tick and then the report's deadline are the wake-ups.
    assert_eq!(s.poll(ms(200)), Some(ms(250)));
    assert!(reports(&mut s).is_empty());
    assert_eq!(s.poll(ms(250)), Some(ms(300)));
    let lost = reports(&mut s);
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0].1.unrecovered_blocks, 1);
}

#[test]
fn the_fec_report_goes_once_a_second_to_a_host_that_announced_it() {
    let mut s = fec_reporting();
    let t0 = Instant::now();
    s.fec_block(block(1, false), t0);
    s.start(t0);
    host_reads(&mut s);
    s.fec_block(block(1, false), t0);
    s.fec_block(block(4, false), t0 + Duration::from_millis(10));
    s.poll(t0 + Duration::from_millis(900));
    assert!(reports(&mut s).is_empty(), "not before a second");
    let first = t0 + Duration::from_millis(1000);
    s.poll(first);
    let expected = FecReport {
        seq: 0,
        data_shards: 20,
        parity_shards: 4,
        missing_shards: 5,
        unrecovered_blocks: 0,
        interval_ms: 1000,
    };
    assert_eq!(
        reports(&mut s),
        [(Delivery::Unreliable, expected)],
        "blocks before start are not counted"
    );

    // A second without video sends a report without shards, so the host's reports stay
    // fresh; the next one follows with seq 2.
    s.poll(first + Duration::from_millis(1000));
    let idle = reports(&mut s);
    assert_eq!(idle.len(), 1);
    assert_eq!(
        (
            idle[0].1.seq,
            idle[0].1.data_shards,
            idle[0].1.parity_shards
        ),
        (1, 0, 0)
    );
    let second = first + Duration::from_millis(2100);
    s.fec_block(block(0, false), second - Duration::from_millis(500));
    s.poll(second);
    let sent = reports(&mut s);
    assert_eq!(sent.len(), 1);
    assert_eq!((sent[0].1.seq, sent[0].1.interval_ms), (2, 1100));

    // A stall past 5 s can't be timed: dropped, and counting starts again.
    s.fec_block(block(0, false), second);
    s.poll(second + Duration::from_millis(6000));
    assert!(reports(&mut s).is_empty());
}

#[test]
fn no_fec_report_goes_to_a_host_that_did_not_announce_it() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    s.start(t0);
    s.fec_block(block(3, true), t0);
    s.poll(t0 + Duration::from_secs(1));
    assert!(host_reads(&mut s).iter().all(|m| m.2 != 0x5539));
}

/// A final FEC status of block `block` of `frame`: `data` data shards, `received` arrived.
fn final_status(frame: u32, block: u8, data: u16, received: u16) -> FrameFecStatus {
    FrameFecStatus {
        frame_index: frame,
        total_data_packets: data,
        received_data_packets: received,
        multi_fec_block_index: block,
        multi_fec_block_count: 2,
        ..Default::default()
    }
}

#[test]
fn the_fec_summary_goes_once_a_second_in_v_plus_form() {
    // A Foundation Sunshine host: no a=x-rl-control, FEC control from DESCRIBE.
    let foundation = HostCapabilities {
        control_messages: vec![],
        ..rubylight()
    };
    let mut s = ControlSession::new(
        foundation,
        &KEY,
        SessionOptions {
            fec_summaries: true,
            ..Default::default()
        },
    );
    let summaries = |s: &mut ControlSession| -> Vec<(u8, Delivery, Vec<u8>)> {
        host_reads(s)
            .into_iter()
            .filter(|m| m.2 == 0x5510)
            .map(|m| (m.0, m.1, m.3))
            .collect()
    };
    let t0 = Instant::now();
    s.start(t0);
    // The first tick closes an empty second: sequence 1 is used but nothing goes out.
    s.poll(t0);
    assert!(summaries(&mut s).is_empty());
    // Recovered: the final status counts, the completion after it is the same block.
    s.frame_fec_status(final_status(7, 0, 10, 8));
    let mut done = block(2, false);
    done.frame = 7;
    s.fec_block(done, t0);
    // Clean: no status, the completion counts whole.
    done.block_index = 1;
    s.fec_block(done, t0);
    // Given up: counted at its status, never again at the completion.
    s.frame_fec_status(final_status(8, 0, 10, 3));
    let mut lost = block(7, true);
    lost.frame = 8;
    s.fec_block(lost, t0);
    s.poll(t0 + Duration::from_millis(900));
    assert!(summaries(&mut s).is_empty(), "not before a second");
    s.poll(t0 + Duration::from_millis(1000));
    // seq 2, 30 data shards, 9 missing: BE32s on the generic channel, unreliable.
    assert_eq!(
        summaries(&mut s),
        [(
            channel::GENERIC,
            Delivery::Unreliable,
            vec![0, 0, 0, 2, 0, 0, 0, 30, 0, 0, 0, 9]
        )]
    );
    // A quiet second sends nothing; the next one says 4.
    s.poll(t0 + Duration::from_millis(2000));
    assert!(summaries(&mut s).is_empty());
    s.frame_fec_status(final_status(9, 0, 5, 5));
    s.poll(t0 + Duration::from_millis(3000));
    assert_eq!(summaries(&mut s)[0].2, [0, 0, 0, 4, 0, 0, 0, 5, 0, 0, 0, 0]);
}

#[test]
fn no_fec_summary_goes_unless_the_handshake_turned_it_on() {
    let mut s = session(SessionOptions::default());
    let t0 = Instant::now();
    s.start(t0);
    s.frame_fec_status(final_status(1, 0, 10, 2));
    s.fec_block(block(0, false), t0);
    for second in 0..3 {
        s.poll(t0 + Duration::from_secs(second));
    }
    assert!(host_reads(&mut s).iter().all(|m| m.2 != 0x5510));
}

#[test]
fn hevc_wait_only_marks_an_offered_fec_report_until_recovery() {
    for mut session in [fec_reporting(), session(SessionOptions::default())] {
        let offered = session
            .capabilities()
            .supports_control_message(ptype::FEC_REPORT);
        let start = Instant::now();
        session.start(start);
        host_reads(&mut session);
        session.fec_block(block(0, false), start);
        for (i, skipped) in [None, Some(0), Some(513), None].into_iter().enumerate() {
            session.hevc_wait(skipped);
            session.poll(start + Duration::from_secs(i as u64 + 1));
            let packets: Vec<_> = host_reads(&mut session)
                .into_iter()
                .filter(|m| m.2 == ptype::FEC_REPORT)
                .collect();
            assert_eq!(packets.len(), usize::from(offered));
            if let Some((_, delivery, _, payload)) = packets.first() {
                assert_eq!(*delivery, Delivery::Unreliable);
                assert_eq!(FecReport::hevc_wait(payload), skipped);
                let report = FecReport::decode(payload).unwrap();
                assert_eq!(report.seq, i as u32);
                assert_eq!(&payload[4..], &report.encode()[4..]);
                if skipped.is_none() {
                    assert_eq!(payload[..], report.encode());
                }
            }
        }
    }
}
