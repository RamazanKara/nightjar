//! Steady streaming allocates nothing per packet or per frame: a counting allocator over the
//! receive path and the decoder thread, with the decode queue filled to its bound, a block
//! recovered from parity and a key frame in every round.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use super::*;
use crate::session::VideoSetup;
use crate::video::tests::early_chunks::{records, Blocks};
use crate::video::tests::{config, h264_idr, h264_p, Host};

/// Counts the allocations of the threads that opted in, each into its test's counter, so the
/// tests running beside these are neither counted nor slowed by a shared counter.
struct Counting;

thread_local! {
    static COUNTER: Cell<Option<&'static AtomicU64>> = const { Cell::new(None) };
}

fn count() {
    if let Ok(Some(counter)) = COUNTER.try_with(Cell::get) {
        counter.fetch_add(1, Ordering::Relaxed);
    }
}

fn count_into(counter: Option<&'static AtomicU64>) {
    COUNTER.with(|c| c.set(counter));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: forwards to `System` with the caller's layout invariants.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: forwards to `System` with the caller's layout invariants.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        // SAFETY: `ptr` was allocated via `System` with `layout`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` was allocated via `System` with `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// How long a test waits for the decoder thread before calling it a hang.
const HANG_GUARD: Duration = Duration::from_secs(60);

/// Frames of a round: the one the decoder holds, then as many as the decode queue takes.
const ROUND: usize = DECODE_UNIT_QUEUE_BOUND + 1;
/// Rounds that fill the pools and grow every buffer to its working size.
const WARM_UP: usize = 4;
/// Rounds that must not allocate.
const MEASURED: usize = 4;
/// The last round only starts: its first frame marks the end of the measurement.
const ROUNDS: usize = WARM_UP + MEASURED + 1;

/// Each frame of each round as its datagrams.
type Rounds = Vec<Vec<Vec<Vec<u8>>>>;

#[derive(Default)]
struct GateState {
    /// Frames the decoder may finish.
    allowed: usize,
    /// Frames the decoder has taken.
    started: usize,
}

/// Holds the decoder in `submit` until the test lets frames through.
#[derive(Default)]
struct Gate {
    state: Mutex<GateState>,
    changed: Condvar,
}

impl Gate {
    fn allow(&self, frames: usize) {
        lock(&self.state).allowed += frames;
        self.changed.notify_all();
    }

    /// Waits until the decoder has taken `frames` frames: then it is held in `submit` with
    /// everything before that frame done.
    fn wait_started(&self, frames: usize) {
        let state = lock(&self.state);
        let (state, wait) = self
            .changed
            .wait_timeout_while(state, HANG_GUARD, |s| s.started < frames)
            .unwrap();
        drop(state);
        assert!(!wait.timed_out(), "the decoder never took frame {frames}");
    }
}

struct Gated(Arc<Gate>);

impl VideoDecoder for Gated {
    fn setup(&mut self, _: &VideoSetup) -> Result<(), i32> {
        Ok(())
    }

    fn wants_early_chunks(&self) -> bool {
        true
    }

    fn submit(&mut self, _: &Frame) -> DecodeStatus {
        let mut state = lock(&self.0.state);
        state.started += 1;
        self.0.changed.notify_all();
        while state.allowed == 0 {
            state = self.0.changed.wait(state).unwrap();
        }
        state.allowed -= 1;
        DecodeStatus::Ok
    }
}

/// Feeds one frame's datagrams the way the receive thread does, in receive calls of up to a
/// batch.
fn feed(
    shared: &VideoShared,
    frame: &[Vec<u8>],
    signals: &mut Vec<VideoSignal>,
    staged: &mut StagedChunks,
) {
    for call in frame.chunks(net::RECEIVE_BATCH) {
        receive_batch(
            shared,
            None,
            signals,
            call.len(),
            |i| call[i].as_slice(),
            &mut None,
            staged,
            |signals| signals.clear(),
        );
    }
}

/// Streams `rounds` through the receiver, the decode queue and the decoder thread, and returns
/// the allocations both threads made in the measured rounds. Each round fills the queue to
/// its bound behind a decoder held on its first frame, then lets the decoder drain it.
/// `recovered_per_round` is how many packets each measured round loses and rebuilds.
fn allocations_in_steady_streaming(
    counter: &'static AtomicU64,
    receiver: VideoReceiver,
    rounds: &Rounds,
    recovered_per_round: u64,
) -> u64 {
    allocations_with_interval(counter, receiver, rounds, recovered_per_round, Duration::ZERO)
}

fn allocations_with_interval(
    counter: &'static AtomicU64,
    receiver: VideoReceiver,
    rounds: &Rounds,
    recovered_per_round: u64,
    interval: Duration,
) -> u64 {
    let shared = Arc::new(VideoShared::new(receiver));
    let gate = Arc::new(Gate::default());
    let decoder = {
        let (shared, gate) = (shared.clone(), gate.clone());
        std::thread::spawn(move || {
            count_into(Some(counter));
            let decoder = decode_loop(
                Box::new(Gated(gate)),
                &shared,
                KeyFrameRequests::with_min_window(60, interval),
                |s| s.clear(),
            );
            count_into(None);
            drop(decoder);
        })
    };
    count_into(Some(counter));
    let mut signals = Vec::new();
    let mut staged = StagedChunks::default();
    let mut before = 0;
    for (index, round) in rounds.iter().enumerate() {
        let (first, rest) = round.split_first().expect("a frame");
        feed(&shared, first, &mut signals, &mut staged);
        // The decoder holds this frame, done with every earlier one: both threads are idle.
        gate.wait_started(index * ROUND + 1);
        if index == WARM_UP {
            before = counter.load(Ordering::Relaxed);
        }
        if index == WARM_UP + MEASURED {
            break;
        }
        for frame in rest {
            feed(&shared, frame, &mut signals, &mut staged);
        }
        assert_eq!(shared.queue.len(), DECODE_UNIT_QUEUE_BOUND, "round {index}");
        gate.allow(ROUND);
        // The queue is empty once the decoder has taken the round's last frame.
        gate.wait_started((index + 1) * ROUND);
    }
    let allocations = counter.load(Ordering::Relaxed) - before;
    count_into(None);
    shared.queue.shutdown();
    gate.allow(1);
    decoder.join().unwrap();

    let stats = lock(&shared.receiver).stats();
    assert_eq!(stats.frames_completed, ((ROUNDS - 1) * ROUND + 1) as u64);
    assert_eq!(stats.frame_drops, 0);
    assert_eq!(
        stats.packets_recovered,
        (ROUNDS - 1) as u64 * recovered_per_round,
        "one per round"
    );
    assert_eq!(shared.counters.queue_overflows.load(Ordering::Relaxed), 0);
    assert_eq!(shared.counters.chunks_dropped.load(Ordering::Relaxed), 0);
    allocations
}

#[test]
fn h264_streaming_allocates_nothing_per_packet_or_frame() {
    static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
    let mut host = Host::new();
    // A key frame with prefix SEI, which the depacketizer holds back behind the parameter sets.
    let mut key = vec![0, 0, 0, 1, 0x06, 0x05, 0x04, 0x01, 0x02, 0x80];
    key.extend(h264_idr());
    let p = h264_p(4000);
    let rounds: Rounds = (0..ROUNDS)
        .map(|_| {
            (0..ROUND)
                .map(|n| match n {
                    0 => host.frame(&key, 2),
                    1 => {
                        // A lost data packet, recovered from parity.
                        let mut datagrams = host.frame(&p, 1);
                        datagrams.remove(1);
                        datagrams
                    }
                    _ => host.frame(&p, 1),
                })
                .collect()
        })
        .collect();
    for interval in [Duration::ZERO, Duration::from_millis(1500)] {
        let receiver = VideoReceiver::new(config(0x1));
        let allocations = allocations_with_interval(&ALLOCATIONS, receiver, &rounds, 1, interval);
        assert_eq!(
            allocations, 0,
            "allocations in {MEASURED} rounds of {ROUND} frames with interval {interval:?}"
        );
    }
}

#[test]
fn batched_socket_receives_allocate_nothing_per_datagram() {
    static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
    // Smaller than a round, as where the system caps the buffer (Linux's default rmem_max
    // grants 416 KiB): sent all at once, a round would overflow it.
    let socket = net::bind_udp(
        (std::net::Ipv4Addr::LOCALHOST, 0).into(),
        1 << 17,
        crate::priority::Qos::Video,
        crate::stream_settings::StreamLocation::Local,
        false,
        |_| {},
    )
    .unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    let datagram = [7u8; 1408];
    let mut batch = net::BatchReceiver::new(&socket, 1408, true);
    // A batch at a time, which the buffer holds.
    let round = |batch: &mut net::BatchReceiver| {
        for _ in 0..8 {
            for _ in 0..net::RECEIVE_BATCH {
                sender.send_to(&datagram, socket.local_addr().unwrap()).unwrap();
            }
            let mut received = 0;
            while received < net::RECEIVE_BATCH {
                let count = batch.receive(&socket).unwrap();
                assert_ne!(count, 0, "timed out");
                for i in 0..count {
                    assert_eq!(batch.datagram(i), datagram);
                }
                received += count;
            }
        }
    };
    round(&mut batch);
    count_into(Some(&ALLOCATIONS));
    for _ in 0..MEASURED {
        round(&mut batch);
    }
    count_into(None);
    assert_eq!(ALLOCATIONS.load(Ordering::Relaxed), 0);
}

#[test]
fn pyrowave_early_chunks_allocate_nothing_per_packet_or_frame() {
    static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
    let mut host = Blocks::new();
    let rounds: Rounds = (0..ROUNDS)
        .map(|_| {
            (0..ROUND)
                .map(|n| {
                    let mut blocks = host.frame(&[12, 9], n as u8);
                    if n == 1 {
                        // A lost data packet, recovered from parity.
                        blocks[0].remove(4);
                    }
                    blocks.concat()
                })
                .collect()
        })
        .collect();
    let allocations = allocations_in_steady_streaming(&ALLOCATIONS, records(true), &rounds, 1);
    assert_eq!(
        allocations, 0,
        "allocations in {MEASURED} rounds of {ROUND} frames"
    );
}

/// One GF(2^16) frame's datagrams: a key frame or a P frame over 1000-byte shards (the largest
/// a 1024-byte packet size leaves room for), one block.
fn gf16_frame(number: u32, payload: &[u8]) -> Vec<Vec<u8>> {
    crate::fec_gf16::tests::frame_packets(number, payload, 1000, 8192, 20)
}

/// One GF(2^16) frame over `slice`-byte shards in blocks of at most `per_block` data shards,
/// optionally with its final block's packets arriving before every earlier block.
fn gf16_frame_ordered(
    number: u32,
    payload: &[u8],
    slice: usize,
    per_block: usize,
    final_block_first: bool,
) -> Vec<Vec<u8>> {
    let packets = crate::fec_gf16::tests::frame_packets(number, payload, slice, per_block, 20);
    if !final_block_first {
        return packets;
    }
    let mut final_block = Vec::new();
    let mut earlier = Vec::new();
    for packet in packets {
        let header = rubylight_protocol::fec_gf16::parse_packet(&packet)
            .expect("GF(2^16) packet")
            .0;
        if header.block_index + 1 == header.block_count {
            final_block.push(packet);
        } else {
            earlier.push(packet);
        }
    }
    final_block.extend(earlier);
    final_block
}

/// `ROUNDS` rounds of `ROUND` GF(2^16) frames: a key frame, then P frames. With `lose`, one data
/// packet of the second frame of every round is lost and rebuilt from the block's parity.
fn gf16_rounds(lose: bool) -> Rounds {
    (0..ROUNDS)
        .map(|round| {
            (0..ROUND)
                .map(|n| {
                    let payload = if n == 0 { h264_idr() } else { h264_p(4000) };
                    let mut packets = gf16_frame((round * ROUND + n) as u32 + 1, &payload);
                    if lose && n == 1 {
                        packets.remove(1);
                    }
                    packets
                })
                .collect()
        })
        .collect()
}

fn gf16_receiver() -> VideoReceiver {
    let mut receiver = VideoReceiver::new(config(0x1));
    receiver.enable_gf16();
    receiver
}

#[test]
fn gf16_streaming_allocates_nothing_per_packet_or_frame() {
    static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
    let rounds = gf16_rounds(false);
    let allocations = allocations_in_steady_streaming(&ALLOCATIONS, gf16_receiver(), &rounds, 0);
    assert_eq!(
        allocations, 0,
        "allocations in {MEASURED} rounds of {ROUND} frames"
    );
}

#[test]
fn gf16_streaming_with_loss_allocates_nothing_per_packet_or_frame() {
    static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
    let rounds = gf16_rounds(true);
    let allocations = allocations_in_steady_streaming(&ALLOCATIONS, gf16_receiver(), &rounds, 1);
    assert_eq!(
        allocations, 0,
        "allocations in {MEASURED} rounds of {ROUND} frames"
    );
}

/// An H.264-looking key payload of exactly `len` bytes, so the receiver's video depacketizer
/// emits a frame of that size.
fn gf16_idr_payload(len: usize) -> Vec<u8> {
    let mut payload = vec![
        0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1F, 0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80, 0, 0, 0, 1, 0x65,
    ];
    let prefix = payload.len();
    payload.extend((0..len - prefix).map(|i| (i % 251) as u8 | 1));
    assert_eq!(payload.len(), len);
    payload
}

#[test]
fn gf16_multiblock_final_block_first_allocates_nothing_in_steady_state() {
    static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
    // 9 data shards over 1000-byte shards in blocks of 8: block 0 has 8 data shards and the
    // final block 1 has 1, but block 1 arrives first every frame.
    let payload = gf16_idr_payload(9 * 1000 - 8);
    let rounds: Rounds = (0..ROUNDS)
        .map(|round| {
            (0..ROUND)
                .map(|n| {
                    let number = (round * ROUND + n) as u32 + 1;
                    gf16_frame_ordered(number, &payload, 1000, 8, true)
                })
                .collect()
        })
        .collect();
    let allocations = allocations_in_steady_streaming(&ALLOCATIONS, gf16_receiver(), &rounds, 0);
    assert_eq!(
        allocations, 0,
        "allocations in {MEASURED} rounds of {ROUND} frames"
    );
}

#[test]
fn gf16_alternating_frame_sizes_allocate_nothing_in_steady_state() {
    static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
    // Alternating 9-shard (blocks of 8 + 1) and 2-shard frames at the same 1000-byte shard size.
    let large = gf16_idr_payload(9 * 1000 - 8);
    let small = gf16_idr_payload(2 * 1000 - 8);
    let rounds: Rounds = (0..ROUNDS)
        .map(|round| {
            (0..ROUND)
                .map(|n| {
                    let frame = round * ROUND + n;
                    // Fill every queue slot with a large frame once. The last frame can
                    // return before or after the next round starts, changing which buffer
                    // the depacketizer reuses for a large frame even after warm-up.
                    let payload = if round == 0 || frame.is_multiple_of(2) {
                        &large
                    } else {
                        &small
                    };
                    gf16_frame_ordered(frame as u32 + 1, payload, 1000, 8, false)
                })
                .collect()
        })
        .collect();
    let allocations = allocations_in_steady_streaming(&ALLOCATIONS, gf16_receiver(), &rounds, 0);
    assert_eq!(
        allocations, 0,
        "allocations in {MEASURED} rounds of {ROUND} frames"
    );
}

/// Measure the receiver and direct decoder together, excluding packet generation and socket
/// waits (covered by receive_bench). The last data packet completes a frame before its parity.
/// Run in release with --ignored --nocapture --test-threads=1.
#[cfg(any(target_os = "linux", target_os = "android", windows))]
#[test]
#[ignore = "receive CPU per packet and last data packet to direct decoder"]
fn video_pipeline_bench() {
    use net::receive_bench::cpu::thread_time;

    const FRAMES: usize = 4096;
    static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
    thread_local! {
        static LAST: Cell<Option<Instant>> = const { Cell::new(None) };
        static LATENCY: Cell<u64> = const { Cell::new(0) };
    }
    struct Timed;
    impl VideoDecoder for Timed {
        fn setup(&mut self, _: &VideoSetup) -> Result<(), i32> {
            Ok(())
        }
        fn submit(&mut self, _: &Frame) -> DecodeStatus {
            let elapsed = LAST.take().unwrap().elapsed();
            LATENCY.set(elapsed.as_nanos() as u64);
            DecodeStatus::Ok
        }
    }

    let mut host = Host::new();
    let key = host.frame(&h264_idr(), 2);
    let p = h264_p(4000);
    let frames: Vec<_> = (0..FRAMES).map(|_| host.frame(&p, 1)).collect();
    assert_eq!(frames[0].len(), 5);
    for _ in 0..7 {
        let shared = VideoShared::new(VideoReceiver::new(config(0x1)));
        let mut decoder = Direct::new(Box::new(Timed), KeyFrameRequests::new(60));
        let mut signals = Vec::new();
        let mut staged = StagedChunks::default();
        let mut submit = |frame: &[Vec<u8>]| {
            receive_batch(
                &shared,
                Some(&mut decoder),
                &mut signals,
                frame.len(),
                |i| {
                    if i + 2 == frame.len() {
                        LAST.set(Some(Instant::now()));
                    }
                    &frame[i]
                },
                &mut None,
                &mut staged,
                |s| s.clear(),
            );
            let ns = LATENCY.take();
            assert_ne!(ns, 0);
            ns
        };
        submit(&key);
        let (warmup, measured) = frames.split_at(128);
        for frame in warmup {
            submit(frame);
        }
        let mut latency = Vec::with_capacity(measured.len());
        ALLOCATIONS.store(0, Ordering::Relaxed);
        count_into(Some(&ALLOCATIONS));
        let cpu = thread_time();
        for frame in measured {
            latency.push(submit(frame));
        }
        let elapsed = thread_time() - cpu;
        count_into(None);
        latency.sort_unstable();
        let allocations = ALLOCATIONS.load(Ordering::Relaxed);
        eprintln!(
            "VideoPipeline CPU {:.1} ns/packet, last packet to submit p50 {} p99 {} ns, {allocations} allocations",
            elapsed.as_nanos() as f64 / (measured.len() * 5) as f64,
            latency[latency.len() / 2],
            latency[latency.len() * 99 / 100],
        );
        assert_eq!(allocations, 0);
    }
}
