//! Direct-submit decoder, RFI recovery fallback, key-frame request pacing and arrival
//! feedback tests.

use std::collections::VecDeque;

use super::*;

#[derive(Debug, PartialEq)]
enum Step {
    Datagram,
    /// A submission: whether the receiver was free, and the frame's data buffer.
    Submit {
        unlocked: bool,
        data: usize,
    },
    RequestIdr,
}

/// A direct decoder that logs its submissions and fails the first.
struct DirectFake {
    shared: Arc<VideoShared>,
    log: Arc<Mutex<Vec<Step>>>,
    status: DecodeStatus,
}

impl VideoDecoder for DirectFake {
    fn setup(&mut self, _: &crate::session::VideoSetup) -> Result<(), i32> {
        Ok(())
    }

    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        let unlocked = self.shared.receiver.try_lock().is_ok();
        lock(&self.log).push(Step::Submit {
            unlocked,
            data: frame.data().as_ptr() as usize,
        });
        std::mem::replace(&mut self.status, DecodeStatus::Ok)
    }
}

#[test]
fn a_direct_decoder_submits_outside_the_receivers_lock_and_its_feedback_comes_first() {
    let shared = Arc::new(VideoShared::new(records(false)));
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut direct = Direct::new(
        Box::new(DirectFake {
            shared: shared.clone(),
            log: log.clone(),
            status: DecodeStatus::NeedIdr,
        }),
        KeyFrameRequests::new(60),
    );
    let mut host = Blocks::new();
    let mut packets = flat(host.frame(&[8, 6], 1));
    packets.extend(flat(host.frame(&[8, 6], 2)));
    packets.extend(flat(host.frame(&[8, 6], 3)));
    let mut signals = Vec::new();
    receive_batch(
        &shared,
        Some(&mut direct),
        &mut signals,
        packets.len(),
        |i| {
            lock(&log).push(Step::Datagram);
            packets[i].as_slice()
        },
        &mut None,
        &mut StagedChunks::default(),
        |signals| {
            for signal in signals.drain(..) {
                if matches!(signal, VideoSignal::RequestIdr) {
                    lock(&log).push(Step::RequestIdr);
                }
            }
        },
    );
    let log = std::mem::take(&mut *lock(&log));
    let first = log
        .iter()
        .position(|s| matches!(s, Step::Submit { .. }))
        .expect("a submission");
    let Step::Submit { unlocked, data } = log[first] else {
        unreachable!()
    };
    assert!(unlocked, "{log:?}");
    // The failed submission's key frame request comes before the next datagram.
    assert_eq!(log.get(first + 1), Some(&Step::RequestIdr), "{log:?}");
    assert!(direct.ready.is_empty() && direct.done.is_empty());
    assert_eq!(
        shared.counters.submitted.load(Ordering::Relaxed),
        3,
        "{log:?}"
    );
    assert_eq!(shared.counters.need_idr.load(Ordering::Relaxed), 1);
    // The first frame's recycled buffer becomes the depacketizer's at the second frame's
    // reassembly, so the third frame carries it.
    let later: Vec<(bool, usize)> = log[first + 1..]
        .iter()
        .filter_map(|s| match s {
            Step::Submit { unlocked, data } => Some((*unlocked, *data)),
            _ => None,
        })
        .collect();
    assert_eq!(later.len(), 2, "{log:?}");
    assert_eq!(later[1], (true, data), "{log:?}");
}

#[test]
fn a_reordered_idr_rejected_by_the_direct_decoder_stops_dependent_submissions() {
    use crate::video::tests::{Host, config};

    let shared = Arc::new(VideoShared::new(VideoReceiver::new(config(0x1000))));
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut direct = Direct::new(
        Box::new(DirectFake {
            shared: shared.clone(),
            log: log.clone(),
            status: DecodeStatus::NeedIdr,
        }),
        KeyFrameRequests::new(60),
    );
    let mut host = Host::new();
    let key = host.frame(&[1; 1500], 2);
    let dependent = host.frame(&[2; 100], 1);
    let packets = [&key[0], &dependent[0], &key[1]];
    receive_batch_stamped(
        &shared,
        Some(&mut direct),
        &mut Vec::new(),
        packets.len(),
        |i| packets[i],
        |i| Some(1_000 + i as u64 * 40),
        &mut None,
        &mut StagedChunks::default(),
        |signals| {
            for signal in signals.drain(..) {
                if matches!(signal, VideoSignal::RequestIdr) {
                    lock(&log).push(Step::RequestIdr);
                }
            }
        },
    );
    let log = lock(&log);
    assert!(
        matches!(
            log.as_slice(),
            [Step::Submit { unlocked: true, .. }, Step::RequestIdr]
        ),
        "{log:?}"
    );
    assert!(direct.ready.is_empty() && direct.done.is_empty());
    assert_eq!(lock(&shared.receiver).reorder_deadline_us(), None);
}

/// The receive loop's timer, a call without datagrams, hands on a PyroWave frame whose last
/// packet is in and whose holes nothing fills.
#[test]
fn the_reorder_timer_hands_on_a_damaged_pyrowave_frame() {
    for (early, submits) in [(false, false), (true, false), (false, true)] {
        let shared = Arc::new(VideoShared::new(records(early)));
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut direct = submits.then(|| {
            Direct::new(
                Box::new(DirectFake {
                    shared: shared.clone(),
                    log: log.clone(),
                    status: DecodeStatus::Ok,
                }),
                KeyFrameRequests::new(60),
            )
        });
        let mut packets = flat(Blocks::new().frame_with_parity(&[8], 1, 0));
        packets.remove(3);
        let mut staged = StagedChunks::default();
        let mut signals = Vec::new();
        let mut unrecovered = 0;
        let mut receive = |count: usize, start_us: u64| {
            receive_batch_stamped(
                &shared,
                direct.as_mut(),
                &mut signals,
                count,
                |i| packets[i].as_slice(),
                |i| Some(start_us + i as u64),
                &mut None,
                &mut staged,
                |signals| {
                    unrecovered += signals
                        .drain(..)
                        .filter(|s| matches!(s, VideoSignal::FecBlock(block) if block.unrecovered))
                        .count();
                },
            )
        };
        let handed_on = || {
            let submitted = lock(&log)
                .iter()
                .filter(|s| matches!(s, Step::Submit { .. }))
                .count();
            lock(&shared.receiver).stats().frames_completed as usize + submitted
        };
        // The timer reads the session clock, so the packets carry it too.
        let start_us = now_us();
        let deadline = receive(packets.len(), start_us).expect("a deadline");
        assert_eq!(deadline, start_us + packets.len() as u64 - 1 + 1_000);
        assert_eq!(handed_on(), 0);
        while now_us() < deadline {
            std::thread::yield_now();
        }
        assert_eq!(receive(0, 0), None);
        assert_eq!(handed_on(), 1 + usize::from(submits));
        assert_eq!(unrecovered, 1);
    }
}

/// A decoder replaced mid-stream by one that never asked for reference frame invalidation
/// has the rest of the stream recover with key frames; one that did keeps RFI.
#[test]
fn a_decoder_without_rfi_turns_the_receivers_rfi_recovery_off() {
    for rfi in [true, false] {
        let mut config = crate::video::tests::config(0x01_0000);
        (config.pyrowave_records, config.early_chunks, config.rfi) = (true, true, true);
        let shared = Arc::new(VideoShared::new(VideoReceiver::new(config)));
        assert!(lock(&shared.receiver).rfi_recovery());
        let (tx, rx) = mpsc::channel();
        let mut recorder = Recorder::new(tx);
        recorder.rfi = rfi;
        let running = Running::start(&shared, recorder, rx);
        feed(&shared, &flat(Blocks::new().frame(&[8, 6], 1)));
        let seen = running.finish();
        assert_eq!(frames_seen(&seen).len(), 1, "{seen:?}");
        assert_eq!(
            lock(&shared.receiver).rfi_recovery(),
            rfi,
            "decoder with rfi {rfi}"
        );
    }
}

#[test]
fn a_failing_decoder_asks_for_one_key_frame_per_window_and_a_decoded_one_clears_it() {
    // 120 fps: a 100 ms round trip plus four frame intervals.
    let mut requests = KeyFrameRequests::new(120);
    assert_eq!(requests.window_us, 133_333);
    // The first failure asks at once.
    assert!(requests.request(true, || 1_000));
    // A burst of failures within the window asks no more, and frames the decoder took
    // meanwhile do not either.
    for now in (2_000..134_000).step_by(1_000) {
        assert!(!requests.request(true, || now), "at {now} us");
        assert!(!requests.request(false, || now), "at {now} us");
    }
    // The deferred request goes out with the first frame after the window, even one taken.
    assert!(requests.request(false, || 134_400));
    assert!(
        !requests.request(false, || 300_000),
        "nothing waits any more"
    );
    // A decoded key frame answers it: a deferred request is dropped, and the next failure
    // asks at once although it is within the window.
    assert!(!requests.request(true, || 140_000));
    let mut signals = Vec::new();
    requests.key_frame_decoded(1, &mut signals);
    assert!(signals.is_empty());
    assert!(!requests.request(false, || 140_001));
    assert!(requests.request(true, || 140_002));
    // An unknown frame rate counts as 60 fps.
    assert_eq!(KeyFrameRequests::new(0).window_us, 166_666);
    // A minimum window raises the floor without shrinking longer base windows.
    let mut paced = KeyFrameRequests::with_min_window(120, Duration::from_millis(1500));
    assert_eq!(paced.window_us, 1_500_000);
    assert!(paced.request(true, || 0));
    assert!(!paced.request(true, || 1_499_999));
    paced.key_frame_decoded(2, &mut signals);
    assert_eq!(signals, [VideoSignal::IdrDecoded { frame: 2 }]);
    assert!(!paced.request(false, || 1_500_000));
    assert_eq!(
        KeyFrameRequests::with_min_window(120, Duration::ZERO).window_us,
        133_333
    );
    assert_eq!(
        KeyFrameRequests::with_min_window(1, Duration::from_millis(1500)).window_us,
        4_100_000
    );
}

/// A decoder that fails every frame but `ok`, logging its submissions.
struct FailingDecoder {
    log: Arc<Mutex<Vec<Option<u32>>>>,
    ok: u32,
}

impl VideoDecoder for FailingDecoder {
    fn setup(&mut self, _: &crate::session::VideoSetup) -> Result<(), i32> {
        Ok(())
    }

    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        lock(&self.log).push(Some(frame.number));
        if frame.number == self.ok {
            DecodeStatus::Ok
        } else {
            DecodeStatus::NeedIdr
        }
    }
}

#[test]
fn a_decoder_failing_every_key_frame_does_not_flood_the_host_with_requests() {
    // Issue 77: the decoder failed every frame, the asked-for key frames too, and each failure
    // asked for another, one key frame every frame or two. A window of seconds (1 fps) keeps
    // the burst within it however slowly the test runs.
    let shared = Arc::new(VideoShared::new(records(false)));
    let log: Arc<Mutex<Vec<Option<u32>>>> = Arc::default();
    let (done, routed) = mpsc::channel();
    let decoder = FailingDecoder {
        log: log.clone(),
        ok: 21,
    };
    let (for_thread, for_route) = (shared.clone(), log.clone());
    let thread = std::thread::spawn(move || {
        decode_loop(
            Box::new(decoder),
            &for_thread,
            KeyFrameRequests::new(1),
            move |signals| {
                for signal in signals.drain(..) {
                    if matches!(signal, VideoSignal::RequestIdr) {
                        lock(&for_route).push(None);
                    }
                }
                done.send(()).unwrap();
            },
        )
    });
    // One frame at a time, once the decoder thread is done with the one before, as the host's
    // answers arrive: each request flushes the queue. Frames 1 to 20 are key frames the decoder fails, 21 is one it decodes, 22 and 23 fail.
    for number in 1..=23 {
        let frame_type = if number <= 21 {
            FrameType::Idr
        } else {
            FrameType::P
        };
        assert!(shared.queue.offer(numbered(number, frame_type)).is_ok());
        routed
            .recv_timeout(HANG_GUARD)
            .expect("the decoder never took the frame");
    }
    shared.queue.shutdown();
    thread.join().unwrap();
    // A request (None) after the first failure and after the first failure that follows the
    // decoded key frame, none for the burst between.
    let mut expected: Vec<Option<u32>> = vec![Some(1), None];
    expected.extend((2..=22).map(Some));
    expected.extend([None, Some(23)]);
    assert_eq!(*lock(&log), expected);
    assert_eq!(shared.counters.need_idr.load(Ordering::Relaxed), 22);
}

/// The window of the tests whose held request must go out without another frame.
const SHORT_WINDOW: Duration = Duration::from_millis(400);

#[test]
fn a_held_request_goes_out_after_its_window_without_another_frame() {
    // A failed key frame and then nothing: a still picture the host does not resend. The
    // request it held must still go out, or the app's switch to the next decoder never comes.
    let shared = Arc::new(VideoShared::new(records(false)));
    let log: Arc<Mutex<Vec<Option<u32>>>> = Arc::default();
    let requests: Arc<Mutex<Vec<Instant>>> = Arc::default();
    let (done, routed) = mpsc::channel();
    let decoder = FailingDecoder {
        log: log.clone(),
        ok: 0,
    };
    let (for_thread, for_route, sent) = (shared.clone(), log.clone(), requests.clone());
    let thread = std::thread::spawn(move || {
        decode_loop(
            Box::new(decoder),
            &for_thread,
            KeyFrameRequests::with_window_us(SHORT_WINDOW.as_micros() as u64),
            move |signals| {
                for signal in signals.drain(..) {
                    if matches!(signal, VideoSignal::RequestIdr) {
                        lock(&for_route).push(None);
                        lock(&sent).push(Instant::now());
                    }
                }
                done.send(()).unwrap();
            },
        )
    });
    for number in 1..=2 {
        assert!(shared.queue.offer(numbered(number, FrameType::Idr)).is_ok());
        routed
            .recv_timeout(HANG_GUARD)
            .expect("the decoder never took the frame");
    }
    assert_eq!(*lock(&log), [Some(1), None, Some(2)], "the second waits");
    // The thread routes the held request when its wait times out.
    routed
        .recv_timeout(HANG_GUARD)
        .expect("the held request never went out");
    shared.queue.shutdown();
    thread.join().unwrap();
    assert_eq!(*lock(&log), [Some(1), None, Some(2), None]);
    let sent = lock(&requests);
    assert!(sent[1] - sent[0] >= SHORT_WINDOW, "{:?}", sent[1] - sent[0]);
}

/// A direct decoder that answers with `statuses` in turn.
struct ScriptedDirect {
    statuses: VecDeque<DecodeStatus>,
}

impl VideoDecoder for ScriptedDirect {
    fn setup(&mut self, _: &crate::session::VideoSetup) -> Result<(), i32> {
        Ok(())
    }

    fn submit(&mut self, _: &Frame) -> DecodeStatus {
        self.statuses.pop_front().expect("a status for each frame")
    }
}

/// Feeds the PyroWave frames (each a key frame) `numbers` to the direct decoder one at a
/// time, and returns the key frame requests each caused.
fn feed_direct(
    shared: &VideoShared,
    direct: &mut Direct,
    host: &mut Blocks,
    numbers: &[u8],
) -> Vec<usize> {
    let mut signals = Vec::new();
    numbers
        .iter()
        .map(|&number| {
            let packets = flat(host.frame(&[8, 6], number));
            let mut requests = 0;
            receive_batch(
                shared,
                Some(&mut *direct),
                &mut signals,
                packets.len(),
                |i| packets[i].as_slice(),
                &mut None,
                &mut StagedChunks::default(),
                |signals| {
                    requests += signals
                        .drain(..)
                        .filter(|s| matches!(s, VideoSignal::RequestIdr))
                        .count();
                },
            );
            requests
        })
        .collect()
}

fn scripted_direct(statuses: &[DecodeStatus], refresh: KeyFrameRequests) -> Direct {
    Direct::new(
        Box::new(ScriptedDirect {
            statuses: statuses.iter().copied().collect(),
        }),
        refresh,
    )
}

#[test]
fn a_direct_decoder_failing_in_a_burst_asks_once_and_a_decoded_key_frame_clears_it() {
    use DecodeStatus::{NeedIdr, Ok as Decoded};
    let shared = Arc::new(VideoShared::new(records(false)));
    // A window of seconds (1 fps): the burst stays within it however slowly the test runs.
    let statuses = [NeedIdr, NeedIdr, NeedIdr, Decoded, NeedIdr, NeedIdr];
    let mut direct = scripted_direct(&statuses, KeyFrameRequests::new(1));
    let requests = feed_direct(
        &shared,
        &mut direct,
        &mut Blocks::new(),
        &[1, 2, 3, 4, 5, 6],
    );
    assert_eq!(requests, [1, 0, 0, 0, 1, 0]);
    assert_eq!(shared.counters.need_idr.load(Ordering::Relaxed), 5);
}

#[test]
fn a_failed_replacement_idr_keeps_buffered_dependents_out_during_request_pacing() {
    use crate::video::tests::{Host, config};
    use DecodeStatus::{NeedIdr, Ok as Decoded};

    let shared = VideoShared::new(VideoReceiver::new(config(0x1000)));
    let mut direct = scripted_direct(&[NeedIdr, NeedIdr, Decoded], KeyFrameRequests::new(1));
    let mut host = Host::new();
    let first = host.frame(&[1; 100], 2);
    let second = host.frame(&[2; 1500], 2);
    let dependent = host.frame(&[3; 100], 1);
    let repair = host.frame(&[4; 100], 2);
    let packets = [&first[0], &second[0], &dependent[0], &repair[0], &second[1]];
    let mut routed = Vec::new();
    receive_batch_stamped(
        &shared,
        Some(&mut direct),
        &mut Vec::new(),
        packets.len(),
        |i| packets[i],
        |i| Some(1_000 + i as u64 * 40),
        &mut None,
        &mut StagedChunks::default(),
        |signals| routed.append(signals),
    );
    assert_eq!(
        routed
            .iter()
            .filter(|s| **s == VideoSignal::RequestIdr)
            .count(),
        1
    );
    assert_eq!(shared.counters.submitted.load(Ordering::Relaxed), 3);
    assert!(lock(&shared.receiver).idr_decoded());
}

#[test]
fn a_direct_decoders_held_request_goes_out_from_the_receive_poll() {
    use DecodeStatus::NeedIdr;
    let shared = Arc::new(VideoShared::new(records(false)));
    let window = KeyFrameRequests::with_window_us(SHORT_WINDOW.as_micros() as u64);
    let mut direct = scripted_direct(&[NeedIdr, NeedIdr], window);
    let first = Instant::now();
    let requests = feed_direct(&shared, &mut direct, &mut Blocks::new(), &[1, 2]);
    assert_eq!(requests, [1, 0], "the second waits");
    // No more datagrams: the receive thread's poll timeout asks, and sends once it is due.
    let mut signals = Vec::new();
    wait_until("the held request never went out", || {
        direct.send_held(&shared, &mut signals)
    });
    assert!(first.elapsed() >= SHORT_WINDOW);
    assert!(
        matches!(signals[..], [VideoSignal::RequestIdr]),
        "{signals:?}"
    );
    assert!(!direct.send_held(&shared, &mut signals), "sent once");
}

#[test]
fn each_datagram_of_a_batch_reports_its_own_arrival_to_the_feedback() {
    let shared = VideoShared::new(records(false));
    lock(&shared.receiver).enable_transport_feedback();
    // Two RTP-sized datagrams of consecutive sequence numbers, and one 60 ms on that closes the
    // report.
    let datagram = |seq: u16| {
        let mut d = vec![0u8; 16];
        d[2..4].copy_from_slice(&seq.to_be_bytes());
        d
    };
    let packets = [datagram(0x10), datagram(0x11), datagram(0x12)];
    let arrivals = [Some(1_000), Some(1_400), Some(61_000)];
    let mut staged = StagedChunks::default();
    let mut signals = Vec::new();
    let mut reports = Vec::new();
    receive_batch_stamped(
        &shared,
        None,
        &mut signals,
        packets.len(),
        |i| packets[i].as_slice(),
        |i| arrivals[i],
        &mut None,
        &mut staged,
        |signals| {
            for signal in signals.drain(..) {
                if let VideoSignal::TransportFeedback(report) = signal {
                    reports.push(report);
                }
            }
        },
    );
    assert_eq!(reports.len(), 1, "{reports:?}");
    let report = &reports[0];
    assert_eq!(report.base_arrival_us, 1_000);
    // 4 µs ticks: the second datagram arrived 400 µs after the first.
    assert_eq!(report.entries[..2], [0, 100], "{report:?}");
}

#[test]
fn a_reordered_video_batch_is_drained_before_the_post_loss_freeze() {
    use crate::video::tests::{Host, config};

    // AV1, five data packets and one parity packet. Even parity can arrive before
    // the two stragglers. The socket already returned all of them in one read.
    for (order, lost) in [
        (&[0, 3, 5, 4, 1, 2][..], false),
        (&[0, 3, 4, 5][..], true),
        // A duplicate at the end of the read must not suppress a real loss.
        (&[0, 3, 4, 5, 5][..], true),
        // A wider gap gets the same grace, even before parity.
        (&[0, 4][..], true),
    ] {
        let mut host = Host::new();
        let mut receiver = VideoReceiver::new(crate::video::VideoConfig {
            rfi: true,
            ..config(0x1000)
        });
        for packet in host.frame(&[0x5a; 100], 2) {
            receiver.receive(&packet, 1_000, &mut Vec::new());
        }
        receiver.frame_decoded(FrameType::Idr);
        let shared = VideoShared::new(receiver);
        let packets = host.frame(&[0x3c; 5000], 1);
        let mut signals = Vec::new();
        let mut invalidations = 0;
        receive_batch_stamped(
            &shared,
            None,
            &mut signals,
            order.len(),
            |i| &packets[order[i]],
            |i| Some(17_000 + i as u64 * 40),
            &mut None,
            &mut StagedChunks::default(),
            |signals| {
                invalidations += signals
                    .drain(..)
                    .filter(|s| matches!(s, VideoSignal::InvalidateFrames { first: 2, last: 2 }))
                    .count();
            },
        );
        assert_eq!(invalidations, 0, "{order:?}");
        assert!(!shared.reanchor_active.load(Ordering::Acquire));
        assert_eq!(shared.queue.len(), usize::from(!lost));
        if lost {
            // A new block starts the bounded lookahead. Another read after
            // the deadline confirms loss and arms recovery exactly once.
            let next = host.frame(&[0x5a; 5000], 1);
            for now in [18_500, 19_500] {
                receive_batch_stamped(
                    &shared,
                    None,
                    &mut signals,
                    1,
                    |_| &next[0],
                    |_| Some(now),
                    &mut None,
                    &mut StagedChunks::default(),
                    |signals| {
                        invalidations += signals
                            .drain(..)
                            .filter(|s| {
                                matches!(s, VideoSignal::InvalidateFrames { first: 2, last: 2 })
                            })
                            .count();
                    },
                );
                assert_eq!(invalidations, 1);
                assert_eq!(
                    shared.reanchor_active.load(Ordering::Acquire),
                    now == 19_500
                );
            }
        }
        assert_eq!(lock(&shared.stats).frame_drops, u64::from(lost));
    }
}

#[test]
fn a_recovery_anchor_arriving_at_the_backstop_does_not_request_another_idr() {
    use crate::video::tests::{Host, config};

    for kind in [2, 5] {
        let mut host = Host::new();
        let mut receiver = VideoReceiver::new(crate::video::VideoConfig {
            rfi: true,
            ..config(0x1000)
        });
        for packet in host.frame(&[0x5a; 100], 2) {
            receiver.receive(&packet, 1_000, &mut Vec::new());
        }
        receiver.frame_decoded(FrameType::Idr);
        let shared = VideoShared::new(receiver);
        let _ = host.frame(&[0x3c; 100], 1); // Frame 2 was lost.
        let mut staged = StagedChunks::default();
        feed_calls(&shared, &mut staged, &host.frame(&[0x3c; 100], 1), 2);
        assert!(shared.reanchor_active.load(Ordering::Acquire));
        lock(&shared.reanchor).gate.hasten(0);

        let mut packets = host.frame(&[0x5a; 100], kind);
        // The socket read also holds the start of a larger, still incomplete frame.
        packets.push(host.frame(&[0x3c; 2000], 1).remove(0));
        let mut routed = Vec::new();
        receive_batch(
            &shared,
            None,
            &mut Vec::new(),
            packets.len(),
            |i| &packets[i],
            &mut None,
            &mut staged,
            |signals| {
                if signals.contains(&VideoSignal::FrameSeen { frame: 5 }) {
                    // The repair must have ended its section before this later datagram.
                    assert!(routed.contains(&VideoSignal::FrameReceived {
                        frame: 4,
                        ltr: false
                    }));
                }
                routed.append(signals);
            },
        );
        assert!(routed.contains(&VideoSignal::FrameSeen { frame: 5 }));
        assert!(
            !routed.contains(&VideoSignal::RequestIdr) && !routed.contains(&VideoSignal::RetryIdr),
            "{kind}: {routed:?}"
        );
        assert!(shared.reanchor_active.load(Ordering::Acquire));
        let frame = shared.queue.flush().pop().unwrap();
        assert_eq!(frame.number, 4);
        assert!(shared.reanchor_admit(&frame));
        assert!(!shared.reanchor_active.load(Ordering::Acquire));
    }
}

#[test]
fn another_confirmed_loss_requests_an_idr_without_a_second_backstop_request() {
    use crate::video::tests::{Host, config};
    use nightjar_policy::reanchor_gate::REANCHOR_FREEZE_MAX_MS;

    let shared = VideoShared::new(VideoReceiver::new(config(0x1000)));
    let mut host = Host::new();
    let mut staged = StagedChunks::default();
    feed_calls(&shared, &mut staged, &host.frame(&[0x5a; 100], 2), 2);
    // The first loss, another 17 ms before retry, then one right at the deadline.
    for remaining_ms in [None, Some(17), Some(0)] {
        let _ = host.frame(&[0x3c; 100], 1); // A new confirmed gap.
        let before = now_us() / 1000;
        if let Some(remaining) = remaining_ms {
            lock(&shared.reanchor).gate.hasten(before + remaining);
        }
        let packets = host.frame(&[0x3c; 100], 1);
        let mut requests = 0;
        receive_batch(
            &shared,
            None,
            &mut Vec::new(),
            packets.len(),
            |i| &packets[i],
            &mut None,
            &mut staged,
            |signals| {
                requests += signals
                    .drain(..)
                    .filter(|s| matches!(s, VideoSignal::RequestIdr | VideoSignal::RetryIdr))
                    .count();
            },
        );
        let after = now_us() / 1000;
        assert_eq!(requests, 1, "remaining: {remaining_ms:?}");
        assert!(shared.reanchor_active.load(Ordering::Acquire));
        // Check a snapshot so the next real packet still uses the session clock.
        let drops = lock(&shared.stats).frame_drops;
        let mut gate = lock(&shared.reanchor).gate.clone();
        assert_eq!(gate.arms(), 1, "one uninterrupted recovery");
        assert!(!gate.poll(drops, before + REANCHOR_FREEZE_MAX_MS - 1));
        assert!(gate.poll(drops, after + REANCHOR_FREEZE_MAX_MS));
    }
}

#[test]
fn a_recovery_anchor_rejected_by_the_queue_cannot_cancel_the_backstop() {
    use crate::video::tests::{Host, config};

    let shared = VideoShared::with_queue_bound(VideoReceiver::new(config(0x1000)), 1);
    let mut host = Host::new();
    let mut staged = StagedChunks::default();
    feed_calls(&shared, &mut staged, &host.frame(&[0x5a; 100], 2), 2);
    assert_eq!(shared.queue.len(), 1);
    let _ = host.frame(&[0x3c; 100], 1); // Frame 2 was lost.
    // The same datagram reveals the gap and completes the IDR that the full queue refuses.
    feed_calls(&shared, &mut staged, &host.frame(&[0x5a; 100], 2), 2);
    assert_eq!(shared.counters.queue_overflows.load(Ordering::Relaxed), 1);
    assert_eq!(shared.queue.len(), 0);
    assert!(shared.reanchor_active.load(Ordering::Acquire));
    lock(&shared.reanchor).gate.hasten(0);
    let mut routed = Vec::new();
    receive_batch(
        &shared,
        None,
        &mut Vec::new(),
        0,
        |_| unreachable!(),
        &mut None,
        &mut staged,
        |signals| routed.append(signals),
    );
    assert_eq!(routed, [VideoSignal::RetryIdr]);
}

#[test]
fn reanchor_gate_holds_concealed_p_frames_until_idr_or_ltr_recovery_anchor() {
    let shared = VideoShared::new(records(false));
    // Clean stream takes the lock-free path and presents P frames.
    assert!(shared.reanchor_admit(&numbered(1, FrameType::P)));
    // A network frame drop arms the gate without duplicating the depacketizer's own request.
    assert!(!shared.reanchor_poll(1, false, None, Some(2)));
    assert!(shared.reanchor_active.load(Ordering::Acquire));
    // Concealed P frames at or after the loss boundary are held back.
    assert!(!shared.reanchor_admit(&numbered(2, FrameType::P)));
    assert!(shared.reanchor_active.load(Ordering::Acquire));
    // A type-5 LTR repair anchor (`after_invalidation = true`) lifts the gate cleanly.
    let mut anchor = numbered(3, FrameType::P);
    anchor.after_invalidation = true;
    assert!(shared.reanchor_admit(&anchor));
    assert!(!shared.reanchor_active.load(Ordering::Acquire));
    // A second loss lifts on a real IDR too.
    assert!(!shared.reanchor_poll(2, false, None, Some(4)));
    assert!(!shared.reanchor_admit(&numbered(4, FrameType::P)));
    assert!(shared.reanchor_admit(&numbered(5, FrameType::Idr)));
    assert!(!shared.reanchor_active.load(Ordering::Acquire));
    // When a single receive() call observes a drop and also delivers the recovery anchor at or
    // after the loss boundary, folding that anchor leaves the gate disarmed.
    assert!(!shared.reanchor_poll(3, false, Some((6, false, true)), Some(6)));
    assert!(!shared.reanchor_active.load(Ordering::Acquire));
    assert!(shared.reanchor_admit(&numbered(7, FrameType::P)));
    // Disabled (PyroWave intra-only or non-Sunshine host) never arms.
    assert!(!shared.reanchor_poll(4, true, None, Some(8)));
    assert!(!shared.reanchor_active.load(Ordering::Acquire));
}

#[test]
fn a_key_frame_below_a_wrong_number_ends_the_wait() {
    let shared = VideoShared::new(records(false));
    // The receiver followed a wrong number to 900, lost pictures there and came back to 30.
    assert!(!shared.reanchor_poll(1, false, None, Some(900)));
    assert!(!shared.reanchor_poll(2, false, None, Some(30)));
    assert!(!shared.reanchor_admit(&numbered(31, FrameType::P)));
    assert!(shared.reanchor_admit(&numbered(32, FrameType::Idr)));
    assert!(!shared.reanchor_active.load(Ordering::Acquire));
    assert!(shared.reanchor_admit(&numbered(33, FrameType::P)));
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn the_newest_picture_follows_the_receiver_back_from_a_wrong_number() {
    use crate::video::VideoSink;

    let shared = VideoShared::new(records(false));
    let mut signals = Vec::new();
    let mut sink = Sink {
        shared: &shared,
        direct: None,
        staged: None,
        signals: &mut signals,
        recovery_anchor: None,
        frame_completed: false,
    };
    let mut seen = |frame| {
        sink.incoming_frame(frame, frame * 10);
        shared.incoming_video_timestamp()
    };
    assert_eq!(seen(20), Some((20, 200)));
    // A late packet of an earlier picture.
    assert_eq!(seen(19), Some((20, 200)));
    assert_eq!(seen(900), Some((900, 9_000)));
    assert_eq!(seen(30), Some((30, 300)));
}

#[test]
fn reanchor_gate_preserves_queued_pre_loss_references_and_ignores_stale_idrs() {
    use crate::video::tests::{Host, config};

    // Real end-to-end receive_batch reproduction:
    // 1. Frame 1 (IDR) and Frame 2 (P) arrive intact and wait in the decode queue.
    // 2. Frame 3 is lost; Frame 4 arrives before the decoder drains Frame 2.
    // 3. The receive thread arms ReanchorGate at boundary 3.
    // 4. The decoder must STILL decode intact pre-loss Frame 1 (without lifting!) and Frame 2
    //    (which the host's RFI repair Frame 5 can reference), while withholding post-loss frames
    //    until Frame 5 (type-5 repair anchor) arrives.
    let receiver = VideoReceiver::new(crate::video::VideoConfig {
        rfi: true,
        ..config(0x1000)
    });
    let mut host = Host::new();
    let shared = VideoShared::new(receiver);
    let mut staged = StagedChunks::default();

    feed_calls(&shared, &mut staged, &host.frame(&[0x5a; 100], 2), 2); // frame 1 (IDR)
    lock(&shared.receiver).frame_decoded(FrameType::Idr);
    feed_calls(&shared, &mut staged, &host.frame(&[0x3c; 100], 1), 2); // frame 2 (intact P)
    assert_eq!(shared.queue.len(), 2);

    let _ = host.frame(&[0x3c; 100], 1); // frame 3 lost on the wire
    feed_calls(&shared, &mut staged, &host.frame(&[0x3c; 100], 1), 2); // frame 4 reveals gap
    assert!(shared.reanchor_active.load(Ordering::Acquire));

    // Drain the two pre-loss frames that were already queued before frame 3 was lost.
    let mut queued = shared.queue.flush();
    assert_eq!(queued.len(), 2);
    let frame1_idr = queued.remove(0);
    let frame2_p = queued.remove(0);
    assert_eq!(
        (frame1_idr.number, frame1_idr.frame_type),
        (1, FrameType::Idr)
    );
    assert_eq!((frame2_p.number, frame2_p.frame_type), (2, FrameType::P));

    // Older pre-loss IDR is admitted for decoding, but MUST NOT lift the gate for frame 3's loss.
    assert!(shared.reanchor_admit(&frame1_idr));
    assert!(
        shared.reanchor_active.load(Ordering::Acquire),
        "pre-loss IDR must not clear a later loss"
    );
    // Intact pre-loss P-frame 2 is admitted so the decoder keeps it as an RFI reference.
    assert!(shared.reanchor_admit(&frame2_p));
    assert!(shared.reanchor_active.load(Ordering::Acquire));

    // Post-loss concealed P-frame 4 is withheld.
    assert!(!shared.reanchor_admit(&numbered(4, FrameType::P)));
    assert!(shared.reanchor_active.load(Ordering::Acquire));

    // Post-loss type-5 RFI repair anchor (frame 5) is admitted and lifts the gate.
    feed_calls(&shared, &mut staged, &host.frame(&[0x5a; 100], 5), 2);
    let repair = shared.queue.flush().pop().expect("repair anchor queued");
    assert_eq!(repair.number, 5);
    assert!(repair.after_invalidation);
    assert!(shared.reanchor_admit(&repair));
    assert!(!shared.reanchor_active.load(Ordering::Acquire));

    // Also verify two back-to-back losses with an intervening repair + intact P-frame:
    // loss 101 -> concealed P 102 (held) -> repair anchor 103 (admitted, heals 101) ->
    // intact P 104 (admitted! references 103) -> loss 105 -> concealed P 106 (held) ->
    // repair anchor 107 (admitted, lifts gate).
    let unit = VideoShared::new(records(false));
    // A pre-loss IDR (100) delivered in the same receive call as a later loss (101) cannot lift.
    assert!(!unit.reanchor_poll(1, false, Some((100, true, false)), Some(101)));
    assert!(unit.reanchor_active.load(Ordering::Acquire));
    // Second loss at 105 arrives before the decoder drains [100, 102, 103, 104].
    assert!(!unit.reanchor_poll(2, false, None, Some(105)));
    assert!(unit.reanchor_admit(&numbered(100, FrameType::P)));
    assert!(!unit.reanchor_admit(&numbered(102, FrameType::P)));
    let mut mid_anchor = numbered(103, FrameType::P);
    mid_anchor.after_invalidation = true;
    // Earlier repair (103) is decoded without lifting 105's hold, and unlocks intact P 104!
    assert!(unit.reanchor_admit(&mid_anchor));
    assert!(unit.reanchor_active.load(Ordering::Acquire));
    assert!(
        unit.reanchor_admit(&numbered(104, FrameType::P)),
        "intact P-frame between earlier repair (103) and later loss (105) must be preserved"
    );
    assert!(unit.reanchor_active.load(Ordering::Acquire));
    assert!(!unit.reanchor_admit(&numbered(106, FrameType::P)));
    // Anchor at or after 105 lifts cleanly.
    let mut final_anchor = numbered(107, FrameType::P);
    final_anchor.after_invalidation = true;
    assert!(unit.reanchor_admit(&final_anchor));
    assert!(!unit.reanchor_active.load(Ordering::Acquire));

    // Verify the exact same intervening-repair sequence across u32::MAX -> 0 wraparound.
    let wrap = VideoShared::new(records(false));
    assert!(!wrap.reanchor_poll(1, false, None, Some(u32::MAX)));
    assert!(!wrap.reanchor_poll(2, false, None, Some(2)));
    assert!(wrap.reanchor_admit(&numbered(u32::MAX - 1, FrameType::P)));
    assert!(!wrap.reanchor_admit(&numbered(u32::MAX, FrameType::P)));
    let mut wrap_repair = numbered(0, FrameType::P);
    wrap_repair.after_invalidation = true;
    assert!(wrap.reanchor_admit(&wrap_repair));
    assert!(wrap.reanchor_active.load(Ordering::Acquire));
    assert!(
        wrap.reanchor_admit(&numbered(1, FrameType::P)),
        "intact P-frame 1 between wrapped repair 0 and loss 2 must be preserved"
    );
    assert!(!wrap.reanchor_admit(&numbered(2, FrameType::P)));
    assert!(wrap.reanchor_admit(&numbered(3, FrameType::Idr)));
    assert!(!wrap.reanchor_active.load(Ordering::Acquire));

    // When an earlier hold (loss 101, concealed P 102 still queued) is already active, a later
    // same-call recovery (loss 105 + anchor 106) must NOT disarm the gate on the receive thread
    // before the decoder filters concealed P 102.
    let prior = VideoShared::new(records(false));
    assert!(!prior.reanchor_poll(1, false, None, Some(101)));
    assert!(!prior.reanchor_poll(2, false, Some((106, false, true)), Some(105)));
    assert!(
        prior.reanchor_active.load(Ordering::Acquire),
        "same-call recovery must not release an already-active hold before decoder admission"
    );
    assert!(!prior.reanchor_admit(&numbered(102, FrameType::P)));
    let mut later_anchor = numbered(106, FrameType::P);
    later_anchor.after_invalidation = true;
    assert!(prior.reanchor_admit(&later_anchor));
    assert!(!prior.reanchor_active.load(Ordering::Acquire));
}

#[test]
fn direct_submit_routes_signals_before_submit_and_skips_redundant_relock() {
    #[derive(Debug, PartialEq)]
    enum Order {
        Signal,
        Submit { unlocked: bool },
    }
    struct OrderDecoder {
        shared: Arc<VideoShared>,
        log: Arc<Mutex<Vec<Order>>>,
    }
    impl VideoDecoder for OrderDecoder {
        fn setup(&mut self, _: &crate::session::VideoSetup) -> Result<(), i32> {
            Ok(())
        }
        fn submit(&mut self, _frame: &Frame) -> DecodeStatus {
            let unlocked = self.shared.receiver.try_lock().is_ok();
            lock(&self.log).push(Order::Submit { unlocked });
            DecodeStatus::Ok
        }
    }

    let shared = Arc::new(VideoShared::new(VideoReceiver::new(
        crate::video::tests::config(0x1),
    )));
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut direct = Direct::new(
        Box::new(OrderDecoder {
            shared: shared.clone(),
            log: log.clone(),
        }),
        KeyFrameRequests::new(60),
    );
    let mut host = crate::video::tests::Host::new();
    let mut signals = Vec::new();
    // Synchronize the H.264 stream with an IDR first; IDR settles `decoded_key_frame`.
    let idr = host.frame(&crate::video::tests::h264_idr(), 2);
    receive_batch(
        &shared,
        Some(&mut direct),
        &mut signals,
        idr.len(),
        |i| idr[i].as_slice(),
        &mut None,
        &mut StagedChunks::default(),
        |signals| signals.clear(),
    );
    assert!(lock(&shared.receiver).idr_decoded());
    lock(&log).clear();

    // Single-frame batch of an H.264 P frame (2 data shards, completing on the last datagram)
    // returning `DecodeStatus::Ok`: signals produced during assembly (FrameSeen / FecBlock)
    // must route BEFORE `submit()`, and the loop must break immediately keeping `done` locally
    // on `Direct` without touching `shared.returns` or re-locking `shared.receiver`.
    let p_frame = host.frame(&crate::video::tests::h264_p(2000), 1);
    assert_eq!(p_frame.len(), 3);
    receive_batch(
        &shared,
        Some(&mut direct),
        &mut signals,
        2,
        |i| p_frame[i].as_slice(),
        &mut None,
        &mut StagedChunks::default(),
        |signals| {
            if !signals.is_empty() {
                signals.clear();
                lock(&log).push(Order::Signal);
            }
        },
    );
    let log = std::mem::take(&mut *lock(&log));
    let first_signal = log
        .iter()
        .position(|e| matches!(e, Order::Signal))
        .expect("signals routed");
    let first_submit = log
        .iter()
        .position(|e| matches!(e, Order::Submit { .. }))
        .expect("frame submitted");
    assert!(
        first_signal < first_submit,
        "urgent signals must route before direct submit: {log:?}"
    );
    assert_eq!(log[first_submit], Order::Submit { unlocked: true });
    assert!(direct.ready.is_empty());
    assert_eq!(direct.done.len(), 1);
    assert!(
        !shared.returns.pending.load(Ordering::Acquire),
        "P frame must stay on Direct::done without pushing through shared.returns"
    );
    // Next batch settles the locally held frame directly back into receiver.
    let p_frame2 = host.frame(&crate::video::tests::h264_p(2000), 1);
    receive_batch(
        &shared,
        Some(&mut direct),
        &mut signals,
        2,
        |i| p_frame2[i].as_slice(),
        &mut None,
        &mut StagedChunks::default(),
        |signals| signals.clear(),
    );
    assert_eq!(shared.counters.submitted.load(Ordering::Relaxed), 3);
    assert_eq!(direct.done.len(), 1);
    assert!(!shared.returns.pending.load(Ordering::Acquire));
}

#[test]
fn ltr_ack_is_emitted_only_after_reanchor_and_decode_ok_on_direct_and_queue_paths() {
    use crate::video::tests::{Host, config};

    struct StatusPerFrameDecoder {
        next_statuses: Mutex<VecDeque<DecodeStatus>>,
    }

    impl VideoDecoder for StatusPerFrameDecoder {
        fn setup(&mut self, _: &crate::session::VideoSetup) -> Result<(), i32> {
            Ok(())
        }

        fn submit(&mut self, _: &Frame) -> DecodeStatus {
            lock(&self.next_statuses)
                .pop_front()
                .unwrap_or(DecodeStatus::Ok)
        }
    }

    // 1) Direct path: type-5 LTR frame reassembly strips `ltr: true` in Sink::signal, suppresses
    // FrameReceived { ltr: true } on DecodeStatus::NeedIdr and when held by ReanchorGate, and emits it
    // only once ReanchorGate admits AND decoder.submit returns DecodeStatus::Ok.
    let cfg = crate::video::VideoConfig {
        rfi: true,
        ..config(0x1)
    };
    let shared = Arc::new(VideoShared::new(VideoReceiver::new(cfg.clone())));
    let mut direct = Direct::new(
        Box::new(StatusPerFrameDecoder {
            next_statuses: Mutex::new(VecDeque::from([
                DecodeStatus::Ok,      // frame 1 (IDR)
                DecodeStatus::NeedIdr, // frame 2 (LTR rejected by decoder -> must not ack)
                DecodeStatus::Ok,      // frame 3 (IDR refresh)
                DecodeStatus::Ok,      // frame 4 (LTR accepted -> must ack)
            ])),
        }),
        KeyFrameRequests::new(60),
    );
    let mut host = Host::new();
    let mut pkt_frames = host.frame(&crate::video::tests::h264_idr(), 2);
    let mut ltr2 = host.frame(&crate::video::tests::h264_p(200), 1);
    ltr2[0][25] = 0x1; // NV_VIDEO_PACKET_EXTRA_FLAG_LTR_FRAME
    let idr3 = host.frame(&crate::video::tests::h264_idr(), 2);
    let mut ltr4 = host.frame(&crate::video::tests::h264_p(200), 5);
    ltr4[0][25] = 0x1; // NV_VIDEO_PACKET_EXTRA_FLAG_LTR_FRAME
    pkt_frames.extend(ltr2);
    pkt_frames.extend(idr3);
    pkt_frames.extend(ltr4);
    let mut collected = Vec::new();
    let mut signals = Vec::new();
    receive_batch(
        &shared,
        Some(&mut direct),
        &mut signals,
        pkt_frames.len(),
        |i| pkt_frames[i].as_slice(),
        &mut None,
        &mut StagedChunks::default(),
        |signals| collected.append(signals),
    );
    let ltr_acks: Vec<u32> = collected
        .iter()
        .filter_map(|s| match s {
            VideoSignal::FrameReceived { frame, ltr: true } => Some(*frame),
            _ => None,
        })
        .collect();
    assert_eq!(
        ltr_acks,
        vec![4],
        "Direct path must emit LTR ack only after DecodeStatus::Ok (frame 2 failed): {collected:?}"
    );
    assert_eq!(
        collected
            .iter()
            .filter(|s| matches!(s, VideoSignal::FrameReceived { frame: 2, .. }))
            .count(),
        0,
        "NeedIdr-rejected LTR frame must emit zero FrameReceived signals: {collected:?}"
    );
    assert_eq!(
        collected
            .iter()
            .filter(|s| matches!(s, VideoSignal::FrameReceived { frame: 4, .. }))
            .count(),
        1,
        "Direct path must emit FrameReceived exactly once for accepted LTR frame 4: {collected:?}"
    );

    // Also verify ReanchorGate blocks LTR ack when concealed P frames precede a dropped non-anchor P frame.
    let shared_gate = Arc::new(VideoShared::new(VideoReceiver::new(cfg.clone())));
    assert!(!shared_gate.reanchor_poll(1, false, None, Some(2)));
    assert!(shared_gate.reanchor_active.load(Ordering::Acquire));
    let mut concealed_ltr = numbered(2, FrameType::P);
    concealed_ltr.ltr = true;
    assert!(!shared_gate.reanchor_admit(&concealed_ltr));

    // 2) decode_loop (FrameQueue) path: queued LTR frames hold back FrameReceived { ltr: true }
    // while buffered or rejected (NeedIdr), and emit only on ReanchorGate admit + DecodeStatus::Ok.
    let queue_shared = Arc::new(VideoShared::new(VideoReceiver::new(cfg)));
    let routed_signals: Arc<Mutex<Vec<VideoSignal>>> = Arc::default();
    let (done_tx, done_rx) = mpsc::channel();
    let decoder = StatusPerFrameDecoder {
        next_statuses: Mutex::new(VecDeque::from([
            DecodeStatus::NeedIdr, // frame 1 (LTR) rejected
            DecodeStatus::Ok,      // frame 2 (LTR) accepted
        ])),
    };
    let (for_thread, for_route) = (queue_shared.clone(), routed_signals.clone());
    let thread = std::thread::spawn(move || {
        decode_loop(
            Box::new(decoder),
            &for_thread,
            KeyFrameRequests::new(1),
            move |signals| {
                let had_received_or_idr = signals.iter().any(|s| {
                    matches!(
                        s,
                        VideoSignal::FrameReceived { ltr: true, .. } | VideoSignal::RequestIdr
                    )
                });
                lock(&for_route).append(signals);
                if had_received_or_idr {
                    let _ = done_tx.send(());
                }
            },
        )
    });

    let mut f1 = numbered(1, FrameType::P);
    f1.ltr = true;
    f1.after_invalidation = true;
    // Before offer succeeds, no LTR ack exists; while rejected by NeedIdr, still no LTR ack.
    assert!(queue_shared.queue.offer(f1).is_ok());
    done_rx.recv_timeout(HANG_GUARD).expect("frame 1 NeedIdr");
    assert!(
        !lock(&routed_signals)
            .iter()
            .any(|s| matches!(s, VideoSignal::FrameReceived { ltr: true, .. })),
        "NeedIdr must never emit LTR ack"
    );

    let mut f2 = numbered(2, FrameType::P);
    f2.ltr = true;
    f2.after_invalidation = true;
    assert!(queue_shared.queue.offer(f2).is_ok());
    done_rx
        .recv_timeout(HANG_GUARD)
        .expect("frame 2 DecodeStatus::Ok");

    queue_shared.queue.shutdown();
    thread.join().unwrap();

    let queue_acks: Vec<u32> = lock(&routed_signals)
        .iter()
        .filter_map(|s| match s {
            VideoSignal::FrameReceived { frame, ltr: true } => Some(*frame),
            _ => None,
        })
        .collect();
    assert_eq!(queue_acks, vec![2]);

    // 3) Full receive_batch -> Sink::signal -> FrameQueue -> decode_loop path:
    // verify Sink::signal suppresses duplicate FrameReceived on reassembly so an LTR frame emits
    // exactly 1 FrameReceived signal total across receive and decode threads.
    let e2e_shared = Arc::new(VideoShared::new(VideoReceiver::new(
        crate::video::VideoConfig {
            rfi: true,
            ..config(0x1)
        },
    )));
    let e2e_signals: Arc<Mutex<Vec<VideoSignal>>> = Arc::default();
    let (e2e_tx, e2e_rx) = mpsc::channel();
    let e2e_decoder = StatusPerFrameDecoder {
        next_statuses: Mutex::new(VecDeque::from([DecodeStatus::Ok, DecodeStatus::Ok])),
    };
    let (for_e2e_thread, for_e2e_route) = (e2e_shared.clone(), e2e_signals.clone());
    let e2e_thread = std::thread::spawn(move || {
        decode_loop(
            Box::new(e2e_decoder),
            &for_e2e_thread,
            KeyFrameRequests::new(1),
            move |signals| {
                let ack = signals.iter().any(|s| {
                    matches!(
                        s,
                        VideoSignal::FrameReceived {
                            frame: 2,
                            ltr: true
                        }
                    )
                });
                lock(&for_e2e_route).append(signals);
                if ack {
                    let _ = e2e_tx.send(());
                }
            },
        )
    });
    let mut e2e_host = Host::new();
    let mut e2e_packets = e2e_host.frame(&crate::video::tests::h264_idr(), 2);
    let mut e2e_ltr = e2e_host.frame(&crate::video::tests::h264_p(200), 5);
    e2e_ltr[0][25] = 0x1; // NV_VIDEO_PACKET_EXTRA_FLAG_LTR_FRAME
    e2e_packets.extend(e2e_ltr);
    let mut rx_signals = Vec::new();
    let for_rx_route = e2e_signals.clone();
    receive_batch(
        &e2e_shared,
        None,
        &mut rx_signals,
        e2e_packets.len(),
        |i| e2e_packets[i].as_slice(),
        &mut None,
        &mut StagedChunks::default(),
        |signals| lock(&for_rx_route).append(signals),
    );
    e2e_rx
        .recv_timeout(HANG_GUARD)
        .expect("e2e LTR frame 2 acked");
    e2e_shared.queue.shutdown();
    e2e_thread.join().unwrap();

    let e2e_all = lock(&e2e_signals);
    let f1_received: Vec<bool> = e2e_all
        .iter()
        .filter_map(|s| match s {
            VideoSignal::FrameReceived { frame: 1, ltr } => Some(*ltr),
            _ => None,
        })
        .collect();
    let f2_received: Vec<bool> = e2e_all
        .iter()
        .filter_map(|s| match s {
            VideoSignal::FrameReceived { frame: 2, ltr } => Some(*ltr),
            _ => None,
        })
        .collect();
    assert_eq!(f1_received, vec![false], "{e2e_all:?}");
    assert_eq!(
        f2_received,
        vec![true],
        "receive_batch + decode_loop must emit FrameReceived exactly once per LTR frame: {e2e_all:?}"
    );
}

#[test]
fn direct_opening_keeps_the_first_picture_without_feeding_a_stale_reference_chain() {
    // First two keyframes in each Android TV host trace with a second
    // keyframe (frame 1 to frame N, elapsed µs). Interpolate the P frames:
    // there are no client timestamps. Attach just before and just after N.
    let recorded = [
        (51, 1_182_988),
        (67, 1_759_732),
        (57, 1_784_944),
        (30, 955_902),
        (59, 1_852_932),
        (59, 2_072_581),
    ]
    .into_iter()
    .flat_map(|(next, span)| {
        let period = span / u64::from(next - 1);
        [
            (15, next - 1, next, period, 1, true),
            (15, next, next, period, 1, false),
        ]
    });
    // Model a 120 Hz feed with webOS's bound of two, plus the 60 Hz
    // tablet and short chains which must never induce a refresh.
    for (bound, count, next_key, period_us, submitted, refresh) in recorded.chain([
        (2, 4, 0, 150_000, 1, true),
        (2, 2, 0, 500_000, 2, false),
        (2, 56, 0, 8_333, 1, true),
        (2, 55, 0, 8_333, 55, false),
        (2, 19, 0, 8_333, 19, false),
        (2, 19, 18, 8_333, 2, false),
        (2, 3, 0, 8_333, 3, false),
        (2, 1, 0, 8_333, 1, false),
        (15, 9, 0, 16_666, 9, false),
    ]) {
        let shared = Arc::new(VideoShared::with_queue_bound(records(false), bound));
        let log = Arc::new(Mutex::new(Vec::new()));
        let mut decoder = Direct::new(
            Box::new(DirectFake {
                shared: shared.clone(),
                log: log.clone(),
                status: DecodeStatus::Ok,
            }),
            KeyFrameRequests::new(120),
        );
        shared.queue.opening();
        for n in 1..=count {
            let is_key = n == 1 || n == next_key;
            let mut f = numbered(n, if is_key { FrameType::Idr } else { FrameType::P });
            f.ltr = true;
            f.receive_time_us = u64::from(n - 1) * period_us;
            shared.queue.offer(f).unwrap();
        }
        let mut signals = Vec::new();
        decoder.submit_opening(&shared, &mut StagedChunks::default(), &mut signals);
        assert_eq!(lock(&log).len(), submitted, "count={count}");
        let acks: Vec<_> = signals
            .iter()
            .filter_map(|s| match s {
                VideoSignal::FrameReceived { frame, ltr: true } => Some(*frame),
                _ => None,
            })
            .collect();
        let start = if next_key > 0 && next_key <= count {
            next_key
        } else {
            1
        };
        assert_eq!(acks, (start..start + submitted as u32).collect::<Vec<_>>());
        assert_eq!(
            signals
                .iter()
                .filter(|s| matches!(s, VideoSignal::RequestIdr))
                .count(),
            usize::from(refresh)
        );
        assert_eq!(
            shared.counters.frames_skipped.load(Ordering::Relaxed),
            u64::from(count) - submitted as u64
        );
        assert_eq!(shared.counters.need_idr.load(Ordering::Relaxed), 0);
        assert_eq!(shared.queue.len(), 0);
    }
}
