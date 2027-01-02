//! Unit tests for the video decode-unit queue, early-chunk staging, backlog skipping,
//! direct submission and key-frame request pacing.

mod backlog;
mod direct_and_refresh;
mod staging;

use super::queue::{CHUNK_QUEUE_BOUND, MAX_SPARE_BATCHES, SKIP_BACKLOG, SKIP_HOLD_US};
use super::*;
use crate::video::tests::early_chunks::{records, Blocks};
use std::sync::mpsc;

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn incoming_video_timestamp_uses_the_first_accepted_packet_across_blocks() {
    let shared = VideoShared::new(records(false));
    let mut host = Blocks::new();
    let mut blocks = host.frame(&[2, 2], 1);
    let mut invalid = blocks[0][0].clone();
    invalid[28..32].fill(0); // No data or parity shards, so this index is out of range.
    feed(&shared, &[invalid]);
    assert_eq!(shared.incoming_video_timestamp(), None);

    // The second packet arrived first. Neither the start of frame nor the next block
    // may replace its timestamp, even if they disagree.
    blocks[0][1][4..8].fill(0);
    feed(&shared, &blocks[0][1..2]);
    assert_eq!(shared.queue.len(), 0);
    assert_eq!(shared.incoming_video_timestamp(), Some((1, 0)));
    feed(&shared, &blocks[0][..1]);
    feed(&shared, &blocks[1]);
    assert_eq!(shared.incoming_video_timestamp(), Some((1, 0)));

    let late = host.frame(&[2], 2);
    let next = host.frame(&[2], 3);
    feed(&shared, &next[0][..1]);
    feed(&shared, &late[0]);
    assert_eq!(shared.incoming_video_timestamp(), Some((3, 4500)));
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
#[test]
fn incoming_video_timestamp_precedes_gf16_assembly_and_wraps_to_zero() {
    use crate::fec_gf16::tests::frame_packets;
    use crate::video::tests::{config, h264_idr};

    let mut receiver = VideoReceiver::new(config(0x1));
    receiver.enable_gf16();
    let shared = VideoShared::new(receiver);
    let mut first = frame_packets(u32::MAX, &h264_idr(), 1000, 8192, 20);
    first[0][4..8].fill(0xff);
    feed(&shared, &first[..1]);
    assert_eq!(shared.queue.len(), 0);
    assert_eq!(
        shared.incoming_video_timestamp(),
        Some((u32::MAX, u32::MAX))
    );
    feed(&shared, &first[1..]);
    let next = frame_packets(0, &h264_idr(), 1000, 8192, 20);
    feed(&shared, &next[..1]);
    feed(&shared, &first[..1]);
    assert_eq!(shared.incoming_video_timestamp(), Some((0, 0)));
}

#[test]
fn packet_only_updates_pass_a_busy_stats_reader_and_stay_with_their_frame() {
    let shared = VideoShared::new(records(false));
    let mut previous = None;
    let first = VideoStats {
        packets_received: 2,
        newest_frame: 1,
        ..Default::default()
    };
    shared.publish_stats(first, &mut previous);
    let more = VideoStats {
        packets_received: 7,
        ..first
    };
    std::thread::scope(|scope| {
        let reader = lock(&shared.stats);
        assert!(shared.try_stats().is_none(), "teardown does not wait");
        let (done, completed) = mpsc::channel();
        let writer = &shared;
        let last = &mut previous;
        scope.spawn(move || {
            writer.publish_stats(more, last);
            done.send(()).unwrap();
        });
        completed
            .recv_timeout(HANG_GUARD)
            .expect("packet count waited for a stats reader");
        assert_eq!(shared.snapshot(reader), more);
    });
    assert_eq!(shared.stats(), more);
    assert_eq!(shared.try_stats(), Some(more));

    let loss = VideoStats {
        packets_received: 8,
        newest_frame: 3,
        frame_drops: 1,
        decoder_drops: 1,
        ..more
    };
    shared.publish_stats(loss, &mut previous);
    assert_eq!(shared.counters.decoder_drops.load(Ordering::Relaxed), 1);
    assert_eq!(shared.stats(), loss);
    assert_eq!(shared.try_stats(), Some(loss));
}

#[test]
fn an_unrecoverable_status_wakes_control_even_without_a_keyframe_request() {
    let signal = |parity| {
        VideoSignal::FecStatus(crate::video::FecStatus {
            total_data_packets: 10,
            total_parity_packets: 2,
            received_data_packets: 8,
            received_parity_packets: parity,
            ..Default::default()
        })
    };
    assert!(wakes_control(&signal(1)));
    assert!(!wakes_control(&signal(2)));
}

/// The host's Wi-Fi keep-awakes come every 2 to 10 ms, so with them the socket is never silent.
#[test]
fn a_lost_repair_is_asked_for_again_within_600_ms_of_keep_awakes_alone() {
    use nightjar_policy::reanchor_gate::ReanchorGate;
    for every_ms in 2..=10 {
        for last_video_ms in 0..200 {
            let mut gate = ReanchorGate::new(0);
            assert!(gate.poll(1, 0), "the loss itself asks at once");
            let mut idle = IdleTimer::default();
            idle.video();
            let mut runs = 0;
            let asked_ms = (1..)
                .map(|n| last_video_ms + n * every_ms)
                .find(|&now_ms| {
                    let due = idle.due(false, || now_ms * 1000);
                    runs += u32::from(due);
                    due && gate.poll(1, now_ms)
                })
                .expect("a request");
            let waited_ms = asked_ms - last_video_ms;
            assert!(
                waited_ms <= 600,
                "{waited_ms} ms at {every_ms}, {last_video_ms}"
            );
            assert!(
                runs <= 6,
                "the work ran {runs} times, not once per keep-awake"
            );
        }
    }
}

#[test]
fn idle_work_waits_100_ms_between_keep_awakes_and_never_runs_between_frames() {
    let mut idle = IdleTimer::default();
    // Frames every 16 ms with keep-awakes between them, then keep-awakes alone.
    let due: Vec<u64> = (0..1_000)
        .step_by(2)
        .filter(|&ms| {
            if ms < 500 && ms % 16 == 0 {
                idle.video();
                return false;
            }
            idle.due(false, || ms * 1000)
        })
        .collect();
    assert_eq!(due, [598, 698, 798, 898, 998]);
    // A silent receive has waited by itself and reads no clock.
    for _ in 0..3 {
        assert!(idle.due(true, || unreachable!()));
    }
    assert!(
        !idle.due(false, || 5_000_000),
        "keep-awakes start their own wait"
    );
}

/// How long a test waits for something it caused before calling it a hang. Only a hang
/// runs into it: no test passes or fails on how fast a thread gets scheduled.
const HANG_GUARD: Duration = Duration::from_secs(60);

/// Waits for `done`, polling: for state another thread changes without signalling the test.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + HANG_GUARD;
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The next item on its own, exactly as the queue hands one over without batching, and the run
/// of one chunk batch it filled.
fn next_item(queue: &FrameQueue, run: &mut Vec<ChunkBatch>) -> Waited {
    queue.wait_one(&mut Vec::new(), run)
}

/// Takes the next item on its own, handing `returned` back under the queue's lock as the
/// decoder thread does.
fn next_item_wait(queue: &FrameQueue, returned: &mut Vec<ChunkBatch>) -> Waited {
    queue.wait_one(returned, &mut Vec::new())
}

#[test]
fn the_opening_queue_fits_a_full_idr_then_returns_to_the_playback_limit() {
    const MIB: usize = 1024 * 1024;
    assert_eq!(queue::opening_size(0, 0, 32 * MIB), Some(32 * MIB));
    assert!(queue::opening_size(1, 32 * MIB, 4092 * 8192).is_some());
    assert_eq!(queue::opening_size(2, 64 * MIB, 1), None);
    assert_eq!(queue::opening_size(256, 0, 1), None);

    let queue = FrameQueue::with_bound(1);
    queue.opening();
    for _ in 0..20 {
        queue.offer(Frame::default()).unwrap();
    }
    queue.started();
    for _ in 0..20 {
        assert!(matches!(
            next_item_wait(&queue, &mut Vec::new()),
            Waited::Frame(..)
        ));
    }
    queue.offer(Frame::default()).unwrap();
    assert!(queue.offer(Frame::default()).is_err());
}

#[test]
fn the_queue_is_bounded_and_shuts_down() {
    let queue = FrameQueue::default();
    for _ in 0..DECODE_UNIT_QUEUE_BOUND {
        assert!(queue.offer(Frame::default()).is_ok());
    }
    assert!(queue.offer(Frame::default()).is_err());
    assert_eq!(queue.flush().len(), DECODE_UNIT_QUEUE_BOUND);
    queue.offer(Frame::default()).unwrap();
    assert!(matches!(
        queue.wait_one(&mut Vec::new(), &mut Vec::new()),
        Waited::Frame(..)
    ));
    queue.shutdown();
    assert!(matches!(
        queue.wait_one(&mut Vec::new(), &mut Vec::new()),
        Waited::Shutdown
    ));
    assert!(queue.offer(Frame::default()).is_err());
}

#[test]
fn a_set_queue_bound_refuses_the_frame_over_it_and_unset_or_larger_keeps_fifteen() {
    assert_eq!(decode_queue_bound(0), DECODE_UNIT_QUEUE_BOUND);
    assert_eq!(decode_queue_bound(40), DECODE_UNIT_QUEUE_BOUND);
    assert_eq!(decode_queue_bound(3), 3);
    assert_eq!(FrameQueue::default().bound(), DECODE_UNIT_QUEUE_BOUND);
    let queue = FrameQueue::with_bound(3);
    for _ in 0..3 {
        assert!(queue.offer(Frame::default()).is_ok());
    }
    assert!(queue.offer(Frame::default()).is_err());
    let mut staged = StagedChunks::default();
    assert!(queue.offer_behind(&mut staged, Frame::default()).1.is_err());
    assert_eq!(queue.flush().len(), 3);
    assert!(queue.offer(Frame::default()).is_ok());
    let shared = VideoShared::with_queue_bound(records(true), 5);
    assert_eq!(shared.queue.bound(), 5);
}

#[test]
fn chunks_have_their_own_bound_and_a_drop_is_reported() {
    let queue = FrameQueue::default();
    for i in 0..CHUNK_QUEUE_BOUND {
        assert!(queue.offer_chunk(i == 0, 2, &[1, 2, 3]));
    }
    assert!(!queue.offer_chunk(false, 2, &[9]), "over the bound is a drop");
    assert!(queue.offer(Frame::default()).is_ok(), "frames are bounded apart from chunks");
    assert_eq!(queue.len(), 1, "len counts frames");
    let mut run = Vec::new();
    assert!(matches!(next_item(&queue, &mut run), Waited::Chunks { .. }));
    let chunk = run[0].get(0).expect("the chunk");
    assert!(chunk.first && chunk.data == [1, 2, 3]);
    assert!(queue.offer_chunk(false, 0, &[4]), "room again once one is taken");
    assert!(!queue.offer_chunk(false, 0, &[5]));
    queue.shutdown();
    assert!(queue.offer_chunk(false, 0, &[6]), "after shutdown nothing counts as dropped");
}

#[test]
fn returned_buffers_come_back_in_batches_and_are_reused() {
    let queue = FrameQueue::default();
    for _ in 0..4 {
        assert!(queue.offer_chunk(false, 0, &[1]));
    }
    let spares = || lock(&queue.state).spare.len();
    let mut back: Vec<ChunkBatch> = (0..RETURN_BATCH - 1)
        .map(|_| ChunkBatch::with_buffer(2048))
        .collect();
    next_item_wait(&queue, &mut back);
    assert_eq!((back.len(), spares()), (RETURN_BATCH - 1, 0), "fewer than a batch stay");
    back.push(ChunkBatch::with_buffer(2048));
    next_item_wait(&queue, &mut back);
    assert_eq!((back.len(), spares()), (0, RETURN_BATCH), "a batch goes back in one lock");
    // Two of the four are left; the next chunk takes a returned buffer.
    queue.offer_chunk(false, 0, &[7]);
    assert_eq!(spares(), RETURN_BATCH - 1);
    let mut last = None;
    for _ in 0..3 {
        let mut run = Vec::new();
        if let Waited::Chunks { .. } = next_item(&queue, &mut run) {
            last = run.pop();
        }
    }
    let batch = last.expect("a chunk");
    assert_eq!(batch.get(0).expect("a chunk").data, [7]);
    assert!(
        batch.buffer_capacity() >= 2048,
        "an offered chunk reuses a returned buffer"
    );
    // The spares are bounded.
    let mut many: Vec<ChunkBatch> = (0..MAX_SPARE_BATCHES + 10)
        .map(|_| ChunkBatch::default())
        .collect();
    queue.offer_chunk(false, 0, &[8]);
    queue.wait_one(&mut many, &mut Vec::new());
    assert!(many.is_empty());
    assert_eq!(spares(), MAX_SPARE_BATCHES);
}

#[test]
fn consecutive_partial_and_full_drains_never_grow_the_returned_capacity() {
    let queue = FrameQueue::default();
    for i in 0..RETURN_BATCH - 1 {
        assert!(queue.offer_chunk(i == 0, 0, &[i as u8]));
    }
    let mut returned = Vec::with_capacity(RETURNED_CAPACITY);
    let mut drained = Vec::with_capacity(POP_BATCH);
    assert!(matches!(
        queue.wait_batch(&mut returned, &mut drained, POP_BATCH, None),
        Waited::Chunks { .. }
    ));
    assert_eq!(drained.len(), RETURN_BATCH - 1);
    returned.append(&mut drained);
    assert_eq!(returned.len(), RETURN_BATCH - 1);
    assert_eq!(
        returned.capacity(),
        RETURNED_CAPACITY,
        "a partial run fits without growing the returned capacity"
    );

    // A full POP_BATCH run arrives while RETURN_BATCH - 1 batches are still held.
    for i in 0..POP_BATCH {
        assert!(queue.offer_chunk(i == 0, 0, &[0x80 | i as u8]));
    }
    assert!(matches!(
        queue.wait_batch(&mut returned, &mut drained, POP_BATCH, None),
        Waited::Chunks { .. }
    ));
    assert_eq!(returned.len(), RETURN_BATCH - 1, "the partial run is still held");
    assert_eq!(drained.len(), POP_BATCH);
    returned.append(&mut drained);
    assert_eq!(returned.len(), RETURN_BATCH + POP_BATCH - 1);
    assert_eq!(
        returned.capacity(),
        RETURNED_CAPACITY,
        "returning a full drained run never reallocates"
    );
}

#[test]
fn a_frame_takes_its_chunk_buffers_back_before_the_decoder_holds_it() {
    // The decoder may sit in submit for a while; the buffers of the chunks it already
    // decoded must be there for the next frame's chunks, or the receiver allocates new
    // ones whenever the decoder happens to hold more than before.
    let queue = FrameQueue::default();
    for i in 0..3 {
        assert!(queue.offer_chunk(i == 0, 0, &[i]));
    }
    queue.offer(Frame::default()).unwrap();
    let mut back = Vec::new();
    for _ in 0..3 {
        let mut run = Vec::new();
        assert!(matches!(next_item(&queue, &mut run), Waited::Chunks { .. }));
        back.push(run.pop().expect("a chunk"));
    }
    let spares = || lock(&queue.state).spare.len();
    assert_eq!((back.len(), spares()), (3, 0), "chunks alone wait for a batch");
    assert!(matches!(
        queue.wait_one(&mut back, &mut Vec::new()),
        Waited::Frame(..)
    ));
    assert_eq!((back.len(), spares()), (0, 3), "the frame hands them back");
}

/// The queue's items flattened to what a decoder sees, with the frames queued behind each.
#[derive(Debug, PartialEq)]
enum Taken {
    Chunk {
        first: bool,
        data: Vec<u8>,
        behind: usize,
    },
    Frame {
        number: u32,
        behind: usize,
    },
}

/// Takes everything queued, at most `max` chunk batches per wait, and how many waits it took.
fn take_all(queue: &FrameQueue, max: usize) -> (Vec<Taken>, usize) {
    let mut out = Vec::new();
    let mut returned = Vec::new();
    let mut run = Vec::new();
    let mut waits = 0;
    while !lock(&queue.state).items.is_empty() {
        waits += 1;
        match queue.wait_batch(&mut returned, &mut run, max, None) {
            Waited::Chunks { behind, .. } => {
                for batch in run.drain(..) {
                    out.extend(batch.chunks().map(|chunk| Taken::Chunk {
                        first: chunk.first,
                        data: chunk.data.to_vec(),
                        behind,
                    }));
                }
            }
            Waited::Frame(frame, behind) => out.push(Taken::Frame {
                number: frame.number,
                behind,
            }),
            Waited::TimedOut | Waited::Shutdown => break,
        }
    }
    (out, waits)
}

#[test]
fn a_batched_pop_takes_the_same_items_and_behind_counts_as_one_at_a_time() {
    // A stream's shape: each frame behind its three chunks, then the chunks of the frame in
    // progress when the last receive call ended.
    let fill = || {
        let queue = FrameQueue::default();
        for number in 1..=4u32 {
            for i in 0..3 {
                assert!(queue.offer_chunk(i == 0, 0, &[number as u8, i]));
            }
            queue.offer(numbered(number, FrameType::P)).unwrap();
        }
        for i in 0..7 {
            assert!(queue.offer_chunk(i == 0, 0, &[9]));
        }
        queue
    };
    let (one, one_waits) = take_all(&fill(), 1);
    let (many, many_waits) = take_all(&fill(), POP_BATCH);
    assert_eq!(one, many, "same chunks, frames and behind counts");
    assert_eq!(
        one.iter()
            .filter(|t| matches!(t, Taken::Frame { .. }))
            .count(),
        4
    );
    assert_eq!(one_waits, 4 * 4 + 7, "one wait an item, frames included");
    assert_eq!(many_waits, 4 + 4 + 1, "one wait a run, one a frame");
}

#[test]
fn a_sleeping_waiter_hands_back_what_it_holds_and_wakes_for_a_chunk() {
    let queue = Arc::new(FrameQueue::default());
    let (tx, rx) = mpsc::channel();
    let waiter = {
        let queue = queue.clone();
        std::thread::spawn(move || {
            let mut back: Vec<ChunkBatch> = (0..3).map(|_| ChunkBatch::default()).collect();
            let item = queue.wait_one(&mut back, &mut Vec::new());
            tx.send((matches!(item, Waited::Chunks { .. }), back.len()))
                .unwrap();
        })
    };
    // It sleeps on the empty queue after giving its three buffers back.
    wait_until("the waiter never handed its buffers back", || {
        lock(&queue.state).spare.len() == 3
    });
    assert!(queue.offer_chunk(true, 0, &[1]));
    assert_eq!(rx.recv_timeout(HANG_GUARD).unwrap(), (true, 0));
    waiter.join().unwrap();
}

#[test]
fn a_flush_drops_queued_chunks_with_the_frames_and_keeps_the_capacity() {
    let queue = FrameQueue::default();
    for round in 0..3 {
        queue.offer_chunk(round == 0, 0, &[1, 2]);
    }
    queue.offer(Frame::default()).unwrap();
    queue.offer_chunk(true, 0, &[3]);
    queue.offer_chunk(false, 0, &[4]);
    let capacity = lock(&queue.state).items.capacity();
    let frames = queue.flush();
    assert_eq!(frames.len(), 1, "only the frame comes back");
    {
        let state = lock(&queue.state);
        assert_eq!((state.frames, state.chunks, state.items.len()), (0, 0, 0));
        assert_eq!(state.items.capacity(), capacity, "the off path keeps its allocation");
        assert_eq!(state.spare.len(), 5, "the chunk buffers are kept");
    }
    assert_eq!(queue.len(), 0);
    // The chunk count was reset with it.
    for i in 0..CHUNK_QUEUE_BOUND {
        assert!(queue.offer_chunk(i == 0, 0, &[1]), "chunk {i}");
    }
    assert!(!queue.offer_chunk(false, 0, &[1]));
    assert!(queue.flush().is_empty());
    assert!(queue.offer_chunk(true, 0, &[1]));
}

#[test]
fn a_flush_on_the_off_path_allocates_no_frame_list() {
    let queue = FrameQueue::default();
    assert_eq!(queue.flush().capacity(), 0);
    queue.offer(Frame::default()).unwrap();
    assert_eq!(queue.flush().len(), 1);
}

/// What the mock decoder saw, in order.
#[derive(Debug, PartialEq)]
enum Seen {
    Chunk { first: bool },
    /// A frame, and whether the chunks since the last first add up to its envelope.
    Frame { number: u32, whole: bool },
    /// A frame passed over for a newer one.
    Skipped { number: u32 },
}

/// Accumulates the chunks the way the desktop decoder checks them against the frame.
struct Recorder {
    seen: mpsc::Sender<Seen>,
    envelope: Vec<u8>,
    status: DecodeStatus,
    rfi: bool,
    intra_only: bool,
}

impl Recorder {
    fn new(seen: mpsc::Sender<Seen>) -> Self {
        Self {
            seen,
            envelope: Vec::new(),
            status: DecodeStatus::Ok,
            rfi: true,
            intra_only: false,
        }
    }

    fn intra_only(mut self) -> Self {
        self.intra_only = true;
        self
    }
}

impl VideoDecoder for Recorder {
    fn setup(&mut self, _: &crate::session::VideoSetup) -> Result<(), i32> {
        Ok(())
    }

    fn wants_early_chunks(&self) -> bool {
        true
    }

    fn chunk(&mut self, first: bool, flags: u32, payload: &[u8]) {
        if first {
            self.envelope = vec![0; 4];
        }
        self.envelope
            .extend_from_slice(&(payload.len() as u32).to_le_bytes());
        self.envelope.extend_from_slice(&flags.to_le_bytes());
        self.envelope.extend_from_slice(payload);
        self.seen.send(Seen::Chunk { first }).unwrap();
    }

    fn intra_only(&self) -> bool {
        self.intra_only
    }

    fn skip(&mut self, frame: &Frame) {
        self.envelope.clear();
        self.seen
            .send(Seen::Skipped {
                number: frame.number,
            })
            .unwrap();
    }

    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        let whole = self.envelope == frame.data();
        self.envelope.clear();
        self.seen
            .send(Seen::Frame {
                number: frame.number,
                whole,
            })
            .unwrap();
        std::mem::replace(&mut self.status, DecodeStatus::Ok)
    }

    fn recovers_with_rfi(&self) -> bool {
        self.rfi
    }
}

#[test]
fn another_source_delivers_chunks_and_gets_its_decoded_frame_back() {
    #[derive(Default)]
    struct Source {
        decoded: Option<FrameType>,
        buffer: Option<Frame>,
    }
    impl DecoderFeedback for Source {
        fn stats(&self) -> VideoStats {
            VideoStats::default()
        }
        fn frame_decoded(&mut self, kind: FrameType) {
            self.decoded = Some(kind);
        }
        fn request_decoder_refresh(&mut self, _: &mut impl VideoSink) {
            panic!("clean frame needed a refresh");
        }
        fn recover_with_idr_only(&mut self) {}
        fn recycle(&mut self, frame: Frame) {
            self.buffer = Some(frame);
        }
    }

    let pipeline = Arc::new(VideoPipeline::new(Source::default()));
    let mut staged = StagedChunks::default();
    let mut sink = Sink {
        shared: &pipeline,
        direct: None,
        staged: Some(&mut staged),
        signals: &mut Vec::new(),
        recovery_anchor: None,
        frame_completed: false,
    };
    sink.chunk(true, 7, b"A");
    let mut frame = numbered(42, FrameType::Idr);
    frame.data = vec![0, 0, 0, 0, 1, 0, 0, 0, 7, 0, 0, 0, b'A'].into();
    sink.frame(frame).unwrap();

    let (tx, rx) = mpsc::channel();
    let decode = pipeline.clone();
    let thread = std::thread::spawn(move || {
        decode_loop(
            Box::new(Recorder::new(tx)),
            &decode,
            KeyFrameRequests::new(60),
            |s| s.clear(),
        )
    });
    let next = || rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(next(), Seen::Chunk { first: true });
    assert_eq!(
        next(),
        Seen::Frame {
            number: 42,
            whole: true
        }
    );
    pipeline.queue.shutdown();
    thread.join().unwrap();
    let mut source = lock(&pipeline.receiver);
    pipeline.returns.take_into(&mut *source);
    assert_eq!(source.decoded, Some(FrameType::Idr));
    assert_eq!(source.buffer.as_ref().unwrap().number, 42);
}

/// The decoder thread's loop on a thread of its own.
struct Running {
    shared: Arc<VideoShared>,
    seen: mpsc::Receiver<Seen>,
    thread: JoinHandle<Box<dyn VideoDecoder>>,
}

impl Running {
    fn start(shared: &Arc<VideoShared>, recorder: Recorder, seen: mpsc::Receiver<Seen>) -> Self {
        let for_thread = shared.clone();
        Self {
            shared: shared.clone(),
            seen,
            thread: std::thread::spawn(move || {
                decode_loop(Box::new(recorder), &for_thread, KeyFrameRequests::new(60), |_| {})
            }),
        }
    }

    /// Stops the decoder once it has taken everything queued, and returns all it saw. The
    /// tests queue everything before this, and the one item the decoder may still be
    /// handling when the queue runs empty is finished before it sees the shutdown.
    fn finish(self) -> Vec<Seen> {
        wait_until("the decoder never took everything queued", || {
            lock(&self.shared.queue.state).items.is_empty()
        });
        self.shared.queue.shutdown();
        self.thread.join().unwrap();
        self.seen.try_iter().collect()
    }
}

/// The datagrams one at a time, each chunk queued as the receiver gives it.
fn feed(shared: &VideoShared, packets: &[Vec<u8>]) {
    let mut signals = Vec::new();
    for packet in packets {
        let mut receiver = lock(&shared.receiver);
        let mut sink = Sink {
            shared,
            direct: None,
            staged: None,
            signals: &mut signals,
            recovery_anchor: None,
            frame_completed: false,
        };
        receiver.receive(packet, 7, &mut sink);
    }
}

/// The datagrams as the receive thread takes them, in receive calls of `call` datagrams.
fn feed_calls(
    shared: &VideoShared,
    staged: &mut StagedChunks,
    packets: &[Vec<u8>],
    call: usize,
) {
    let mut signals = Vec::new();
    for batch in packets.chunks(call) {
        receive_batch(
            shared,
            None,
            &mut signals,
            batch.len(),
            |i| batch[i].as_slice(),
            &mut None,
            staged,
            |signals| signals.clear(),
        );
    }
}

fn refresh(shared: &VideoShared) {
    let mut signals = Vec::new();
    let mut sink = Sink {
        shared,
        direct: None,
        staged: None,
        signals: &mut signals,
        recovery_anchor: None,
        frame_completed: false,
    };
    lock(&shared.receiver).request_decoder_refresh(&mut sink);
}

fn flat(blocks: Vec<Vec<Vec<u8>>>) -> Vec<Vec<u8>> {
    blocks.into_iter().flatten().collect()
}

fn frames_seen(seen: &[Seen]) -> Vec<(u32, bool)> {
    seen.iter()
        .filter_map(|s| match s {
            Seen::Frame { number, whole } => Some((*number, *whole)),
            Seen::Chunk { .. } | Seen::Skipped { .. } => None,
        })
        .collect()
}

fn decoded_numbers(seen: &[Seen]) -> Vec<u32> {
    frames_seen(seen).iter().map(|frame| frame.0).collect()
}

fn skipped_numbers(seen: &[Seen]) -> Vec<u32> {
    seen.iter()
        .filter_map(|s| match s {
            Seen::Skipped { number } => Some(*number),
            _ => None,
        })
        .collect()
}

fn chunks_seen(seen: &[Seen]) -> usize {
    seen.iter()
        .filter(|s| matches!(s, Seen::Chunk { .. }))
        .count()
}

// The data and buffers are private to the video module, so no struct update.
#[allow(clippy::field_reassign_with_default)]
fn numbered(number: u32, frame_type: FrameType) -> Frame {
    let mut frame = Frame::default();
    frame.number = number;
    frame.frame_type = frame_type;
    frame
}

/// `frames` frames queued as the receiver would, each behind its three chunks, with
/// nothing taking them yet: the decoder finds them as a backlog when it starts.
fn backlog(shared: &VideoShared, frames: u32, first_type: FrameType) {
    for number in 1..=frames {
        for i in 0..3 {
            assert!(shared.queue.offer_chunk(i == 0, 0, &[number as u8, i]));
        }
        let frame_type = if number == 1 {
            first_type
        } else {
            FrameType::P
        };
        assert!(shared.queue.offer(numbered(number, frame_type)).is_ok());
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn progress_ping_uses_the_oldest_video_in_a_batch_and_skips_keepalives() {
    let _ = now_us();
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let mut batch = net::BatchReceiver::new(&socket, 1500, false);
    assert_eq!(batch.receive(&socket).unwrap(), 0); // Enable kernel timestamps.
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    let to = socket.local_addr().unwrap();
    let mut reader = sink::Progress::new(60);
    for held in [true, false] {
        sender
            .send_to(&rubylight_protocol::wifi_keepawake::DATAGRAM, to)
            .unwrap();
        if held {
            for picture in 1..=5 {
                sender.send_to(&[picture; 100], to).unwrap();
            }
        }
        // Either the decoder holds up the reader or no video has arrived yet.
        std::thread::sleep(Duration::from_millis(120));
        sender.send_to(&[6; 100], to).unwrap();
        let count = batch.receive(&socket).unwrap();
        let (first, bytes, packets) = video_datagrams(&batch, count);
        assert_eq!((first, bytes), (1, if held { 600 } else { 100 }));
        assert_eq!(packets, if held { 6 } else { 1 });
        assert_eq!(reader.received(batch.queued_us(first)), Some(held));
    }
}
