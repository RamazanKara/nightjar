//! The audio stream's threads: UDP receive with bounded poll timeouts and the 30-packet
//! queue to the renderer's thread (or direct submission on the receive thread). The socket
//! and its pings start during the RTSP handshake, as GFE 3.22 answers PLAY only after an
//! audio ping.
//!
//! Ported from moonlight-common-c's `AudioStream.c` (GPL-3.0, Cameron Gutman and
//! contributors).
//! Modified 2026-12-27 by RamazanKara and contributors for [Rubylight](https://github.com/RamazanKara/Rubylight)
//! to check for a drained socket after a block of live audio.
//! Modified 2026-12-30 by [Rubylight](https://github.com/RamazanKara/Rubylight) for timed audio recovery.

use std::collections::VecDeque;
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::net::{self, NextSocket};
use super::shared::{ends_by, join_bounded, TEARDOWN_JOIN_BUDGET};
use super::trace::{PacketTrace, Stream};
use super::{now_us, AudioRenderer, Shared};
use crate::audio::{AudioOutput, AudioReceiver, AudioStats};

/// `packetQueue`'s bound for 5 ms Opus packets (150 ms capacity). Shorter Hi-Res PCM packets
/// scale proportionally in [`PacketQueue::set_packet_duration_us`] up to [`MAX_AUDIO_QUEUE_BOUND`].
pub const AUDIO_QUEUE_BOUND: usize = 30;
/// Low-latency packet count retained (including the incoming packet) when trimming oldest
/// excess packets on overflow (`4 * 5 ms = 20 ms`).
const AUDIO_QUEUE_TRIM_TARGET: usize = 4;
const AUDIO_QUEUE_TARGET_US: usize = AUDIO_QUEUE_BOUND * 5_000;
const MAX_AUDIO_QUEUE_BOUND: usize = 512;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// A packet in the stream's codec, or `None` for one lost (packet loss concealment).
type Item = Option<Vec<u8>>;

struct QueueState {
    items: VecDeque<Item>,
    /// Played packets' buffers, which `offer_copy` fills again instead of allocating.
    spare: Vec<Vec<u8>>,
    bound: usize,
    shutdown: bool,
}

impl Default for QueueState {
    fn default() -> Self {
        Self {
            items: VecDeque::new(),
            spare: Vec::new(),
            bound: AUDIO_QUEUE_BOUND,
            shutdown: false,
        }
    }
}

impl QueueState {
    fn keep_spare(&mut self, buffer: Vec<u8>) {
        let spare_bound = self.bound + 1;
        if self.spare.len() < spare_bound {
            self.spare.push(buffer);
        }
    }
}

#[derive(Default)]
pub struct PacketQueue {
    state: Mutex<QueueState>,
    ready: Condvar,
    /// Mirror of `state.items.len()`, updated under `state` so [`Self::len`] is lock-free.
    len: AtomicUsize,
    pub overflows: AtomicU64,
}

impl PacketQueue {
    /// Scales the queue bound so sub-5 ms Hi-Res PCM streams retain ~150 ms of headroom before
    /// flushing, matching 30 x 5 ms Opus packets. Zero duration keeps the default bound.
    pub fn set_packet_duration_us(&self, packet_us: u32) {
        let scaled = if packet_us == 0 {
            AUDIO_QUEUE_BOUND
        } else {
            AUDIO_QUEUE_TARGET_US
                .div_ceil(packet_us as usize)
                .clamp(AUDIO_QUEUE_BOUND, MAX_AUDIO_QUEUE_BOUND)
        };
        lock(&self.state).bound = scaled;
    }

    /// Queues an item; when full, trims the oldest excess packets down to a low-latency target
    /// rather than flushing the whole queue.
    #[cfg(test)]
    pub fn offer(&self, item: Item) -> bool {
        let mut state = lock(&self.state);
        if state.shutdown {
            return false;
        }
        let empty = state.items.is_empty();
        if state.items.len() >= state.bound {
            let keep = AUDIO_QUEUE_TRIM_TARGET
                .saturating_sub(1)
                .min(state.bound.saturating_sub(1));
            while state.items.len() > keep {
                state.items.pop_front();
            }
            self.overflows.fetch_add(1, Ordering::Relaxed);
        }
        state.items.push_back(item);
        self.len.store(state.items.len(), Ordering::Relaxed);
        drop(state);
        if empty {
            self.ready.notify_one();
        }
        true
    }

    /// [`PacketQueue::offer`] of a copy of `packet` (`None`: a lost one), in a buffer an earlier
    /// packet was played from, so steady streaming allocates nothing per packet. When full, the
    /// oldest excess packets are trimmed to a low-latency target and become spares too.
    pub fn offer_copy(&self, packet: Option<&[u8]>) -> bool {
        let mut state = lock(&self.state);
        if state.shutdown {
            return false;
        }
        let empty = state.items.is_empty();
        if state.items.len() >= state.bound {
            let keep = AUDIO_QUEUE_TRIM_TARGET
                .saturating_sub(1)
                .min(state.bound.saturating_sub(1));
            while state.items.len() > keep {
                if let Some(Some(buffer)) = state.items.pop_front() {
                    state.keep_spare(buffer);
                }
            }
            self.overflows.fetch_add(1, Ordering::Relaxed);
        }
        let item = packet.map(|bytes| {
            let mut buffer = state.spare.pop().unwrap_or_default();
            buffer.clear();
            buffer.extend_from_slice(bytes);
            buffer
        });
        state.items.push_back(item);
        self.len.store(state.items.len(), Ordering::Relaxed);
        drop(state);
        if empty {
            self.ready.notify_one();
        }
        true
    }

    #[cfg(test)]
    fn wait(&self) -> Option<Item> {
        self.wait_returning(None)
    }

    /// The next item, after taking back `played`, the buffer of the last one played.
    fn wait_returning(&self, played: Option<Vec<u8>>) -> Option<Item> {
        let mut state = lock(&self.state);
        if let Some(buffer) = played {
            state.keep_spare(buffer);
        }
        loop {
            if state.shutdown {
                return None;
            }
            if let Some(item) = state.items.pop_front() {
                self.len.store(state.items.len(), Ordering::Relaxed);
                return Some(item);
            }
            state = self.ready.wait(state).unwrap_or_else(|p| p.into_inner());
        }
    }

    pub fn len(&self) -> usize {
        self.len.load(Ordering::Relaxed)
    }

    fn shutdown(&self) {
        lock(&self.state).shutdown = true;
        self.ready.notify_all();
    }
}

/// State shared with the session for statistics.
#[derive(Default)]
pub struct AudioShared {
    pub queue: PacketQueue,
    pub stats: Mutex<AudioStats>,
    pub packets: AtomicU64,
    /// Rounded milliseconds of audio in each queued item (`passthrough::packet_ms` or rounded
    /// Hi-Res PCM duration). Kept for tests and legacy callers.
    pub packet_ms: AtomicU32,
    /// Microseconds of audio in each queued item (`passthrough::packet_us`), or 0 if unset.
    pub packet_us: AtomicU32,
    /// Negotiated Hi-Res PCM sample rate and frames per packet (`0` when not Hi-Res PCM), used
    /// by [`ArrivalJitter`] for exact rational cadence tracking without cumulative drift.
    pub hires_rate_hz: AtomicU32,
    pub hires_frames: AtomicU32,
}

impl AudioShared {
    /// Configures packet timing for `pending_ms()`, `ArrivalJitter`, and `PacketQueue` headroom.
    pub fn set_timing(&self, packet_ms: u32, packet_us: u32, hires: Option<(u32, u32)>) {
        self.packet_ms.store(packet_ms, Ordering::Relaxed);
        self.packet_us.store(packet_us, Ordering::Relaxed);
        let (rate_hz, frames) = hires.unwrap_or((0, 0));
        self.hires_rate_hz.store(rate_hz, Ordering::Relaxed);
        self.hires_frames.store(frames, Ordering::Relaxed);
        let effective_us = if packet_us > 0 {
            packet_us
        } else {
            packet_ms.saturating_mul(1000)
        };
        self.queue.set_packet_duration_us(effective_us);
    }

    /// `LiGetPendingAudioDuration`: the milliseconds of audio waiting for the renderer.
    pub fn pending_ms(&self) -> u32 {
        let len = self.queue.len() as u64;
        let packet_us = self.packet_us.load(Ordering::Relaxed);
        if packet_us > 0 {
            ((len * u64::from(packet_us) + 500) / 1000) as u32
        } else {
            len as u32 * self.packet_ms.load(Ordering::Relaxed)
        }
    }
}

/// How late audio packets arrive, for the log: each packet against its place in the stream
/// (packet n is due n packets after the first), relative to the low end of the arrivals of the
/// last few seconds, which follows the drift between the host's clock and this one. A host that
/// sends its 5 ms packets in pairs every 10 ms shows as 5 ms; a Wi-Fi stall as its length.
/// A window is logged only when a packet in it came 8 ms or more late.
///
/// The low end, not the earliest: Windows' audio engine hands a host two of its 10 ms periods a
/// slot early about twice a second, then none for 20 ms. Against those few, every other packet
/// read 9-14 ms late for the whole stream (nightjar#74; a 40 s trace had 2% of the packets early)
/// although the cushion follows the arrivals of the rest.
pub struct ArrivalJitter {
    packet_num_us: u64,
    packet_den: u64,
    start_us: u64,
    last_us: u64,
    packets: u64,
    /// The low end of the lateness in each of the last seconds, newest last: (second, lateness).
    lows: VecDeque<(u64, i64)>,
    /// The lateness of this second's packets so far, and which second.
    second: Vec<i64>,
    second_at: u64,
    /// Packets per millisecond of lateness in this window; the last bucket holds the rest.
    histogram: [u32; ArrivalJitter::BUCKETS],
    window_us: u64,
}

impl ArrivalJitter {
    const BUCKETS: usize = 64;
    const WINDOW_US: u64 = 10_000_000;
    const DRIFT_SECONDS: u64 = 4;
    /// A gap this long (a pause, a roam) starts the stream's schedule, and the window, again.
    const RESTART_US: u64 = 1_000_000;
    /// The lateness a window must reach to be logged: what two 4 ms bursts would not hold.
    const LOG_FROM_MS: usize = 8;
    /// A second's low end is the lateness this share (1 in N) of its packets beat: within the
    /// earlier packet of each pair, above a few early wakes in a second.
    const LOW_END: usize = 10;

    pub fn new(packet_ms: u32) -> Self {
        Self::from_micros(packet_ms.max(1).saturating_mul(1000))
    }

    pub fn from_micros(packet_us: u32) -> Self {
        Self {
            packet_num_us: u64::from(packet_us.max(1)),
            packet_den: 1,
            start_us: 0,
            last_us: 0,
            packets: 0,
            lows: VecDeque::new(),
            second: Vec::new(),
            second_at: 0,
            histogram: [0; Self::BUCKETS],
            window_us: 0,
        }
    }

    /// Exact rational packet cadence (`frames * 1_000_000 / rate_hz`) for Hi-Res PCM streams
    /// whose packet duration is non-integer microseconds (e.g. 44.1 / 88.2 / 176.4 kHz).
    pub fn from_ratio(frames: u32, rate_hz: u32) -> Self {
        Self {
            packet_num_us: u64::from(frames.max(1)) * 1_000_000,
            packet_den: u64::from(rate_hz.max(1)),
            start_us: 0,
            last_us: 0,
            packets: 0,
            lows: VecDeque::new(),
            second: Vec::new(),
            second_at: 0,
            histogram: [0; Self::BUCKETS],
            window_us: 0,
        }
    }

    fn count(&mut self, late_us: i64) {
        let bucket = (late_us.max(0) / 1000) as usize;
        self.histogram[bucket.min(Self::BUCKETS - 1)] += 1;
    }

    /// The second before `now` (a second of the stream) has ended: its low end joins the last
    /// few. The stream's first second had none to go by until now, so it is counted here.
    fn end_second(&mut self, now: u64) {
        if self.second.is_empty() {
            return;
        }
        let share = self.second.len() / Self::LOW_END;
        let low = *self.second.select_nth_unstable(share).1;
        if self.lows.is_empty() {
            for at in 0..self.second.len() {
                self.count(self.second[at] - low);
            }
        }
        self.second.clear();
        self.lows.push_back((self.second_at, low));
        while self
            .lows
            .front()
            .is_some_and(|(at, _)| at + Self::DRIFT_SECONDS < now)
        {
            self.lows.pop_front();
        }
    }

    /// One packet in stream order at `now_us`; `lost` ones keep their place but have no
    /// arrival. Returns the window's summary line when a window ends.
    pub fn packet(&mut self, now_us: u64, lost: bool) -> Option<String> {
        if self.packets == 0 || now_us.saturating_sub(self.last_us) >= Self::RESTART_US {
            self.start_us = now_us;
            self.packets = 0;
            self.lows.clear();
            self.second.clear();
            self.second_at = 0;
            self.window_us = now_us;
            self.histogram = [0; Self::BUCKETS];
        }
        let due = self.start_us
            + (u128::from(self.packets) * u128::from(self.packet_num_us)
                / u128::from(self.packet_den)) as u64;
        self.packets += 1;
        if lost {
            return None;
        }
        self.last_us = now_us;
        let late = now_us as i64 - due as i64;
        let second = now_us.saturating_sub(self.start_us) / 1_000_000;
        if second != self.second_at {
            self.end_second(second);
            self.second_at = second;
        }
        self.second.push(late);
        if let Some(low) = self.lows.iter().map(|(_, low)| *low).min() {
            self.count(late - low);
        }
        if now_us.saturating_sub(self.window_us) < Self::WINDOW_US {
            return None;
        }
        self.window_us = now_us;
        let late = self.histogram[Self::LOG_FROM_MS..]
            .iter()
            .any(|&count| count > 0);
        let line = late.then(|| self.summary());
        self.histogram = [0; Self::BUCKETS];
        line
    }

    /// Percentiles of the window's lateness, and how many packets came later than each
    /// reserve a renderer might hold.
    fn summary(&self) -> String {
        let total: u32 = self.histogram.iter().sum();
        let at = |share: f64| {
            let wanted = (f64::from(total) * share).ceil().max(1.0) as u32;
            let mut seen = 0;
            for (ms, count) in self.histogram.iter().enumerate() {
                seen += count;
                if seen >= wanted {
                    return ms;
                }
            }
            Self::BUCKETS - 1
        };
        let max = self
            .histogram
            .iter()
            .rposition(|&count| count > 0)
            .unwrap_or(0);
        let over: Vec<String> = [8, 12, 16, 20, 24, 32, 40]
            .iter()
            .map(|&ms| format!(">={ms}:{}", self.histogram[ms..].iter().sum::<u32>()))
            .collect();
        format!(
            "Audio arrival over 10 s: {total} packets, late p50 {} p95 {} p99 {} max {max} ms, {}",
            at(0.5),
            at(0.95),
            at(0.99),
            over.join(" ")
        )
    }
}

pub(super) type RendererCleanupGuard = super::shared::CleanupGuard<Box<dyn AudioRenderer>>;

pub struct AudioStream {
    shared: Arc<AudioShared>,
    session: Arc<Shared>,
    stop: Arc<AtomicBool>,
    receive: Option<JoinHandle<Option<Box<dyn AudioRenderer>>>>,
    decode: Option<JoinHandle<Option<Box<dyn AudioRenderer>>>>,
    /// [`AudioRenderer::can_be_left_behind`] of the renderer the threads hold.
    can_be_left_behind: bool,
}

impl AudioStream {
    pub fn start(
        socket: &UdpSocket,
        next_socket: Arc<NextSocket>,
        receiver: AudioReceiver,
        renderer: Box<dyn AudioRenderer>,
        direct_submit: bool,
        shared: Arc<AudioShared>,
        session: Arc<Shared>,
    ) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let can_be_left_behind = renderer.can_be_left_behind();
        let (mut direct_guard, mut queued_guard) = if direct_submit {
            (
                RendererCleanupGuard::new(renderer),
                RendererCleanupGuard::empty(),
            )
        } else {
            (
                RendererCleanupGuard::empty(),
                RendererCleanupGuard::new(renderer),
            )
        };
        let socket = socket.try_clone()?;
        next_socket.prepare(&socket)?;
        let mut stream = Self {
            shared: shared.clone(),
            session: session.clone(),
            stop: stop.clone(),
            receive: None,
            decode: None,
            can_be_left_behind,
        };
        let receive_shared = shared.clone();
        let decode_session = session.clone();
        stream.receive = Some(
            std::thread::Builder::new()
                .name("AudioRecv".into())
                .spawn(move || {
                    let direct = direct_guard.take();
                    session.prioritize_thread();
                    receive_thread(
                        socket,
                        next_socket,
                        receiver,
                        direct,
                        receive_shared,
                        session,
                        stop,
                    )
                })?,
        );
        if queued_guard.is_armed() {
            stream.decode = Some(
                std::thread::Builder::new()
                    .name("AudioDec".into())
                    .spawn(move || {
                        // Armed above before the spawn; an empty guard hands back no
                        // renderer instead of panicking the thread (a panic aborts the
                        // release build).
                        let mut renderer = match queued_guard.take() {
                            Some(renderer) => renderer,
                            None => {
                                decode_session.warn(
                                    "SEVERE: the audio decode thread started without a \
                                     renderer; abandoning this stream's audio",
                                );
                                return None;
                            }
                        };
                        decode_session.prioritize_thread();
                        let mut played = None;
                        while let Some(item) = shared.queue.wait_returning(played.take()) {
                            renderer.play(item.as_deref());
                            played = item;
                        }
                        Some(renderer)
                    })?,
            );
        }
        Ok(stream)
    }

    fn shutdown_inner(&mut self, deadline: Instant) -> Option<Box<dyn AudioRenderer>> {
        self.stop.store(true, Ordering::Release);
        self.shared.queue.shutdown();
        let session = self.session.clone();
        let log = |line: &str| session.warn(line);
        let (receive, decode) = (self.receive.take(), self.decode.take());
        let join = |thread: JoinHandle<Option<Box<dyn AudioRenderer>>>, name: &str| {
            if !self.can_be_left_behind && !ends_by(&thread, deadline) {
                session.warn(&format!(
                    "SEVERE: the {name} thread did not end by the teardown deadline; \
                     the next stream waits for it"
                ));
                lock(&session.stuck_audio).push(thread);
                return None;
            }
            join_bounded(thread, name, deadline, &log).flatten()
        };
        let received = receive.and_then(|thread| join(thread, "AudioRecv"));
        let decoded = decode.and_then(|thread| join(thread, "AudioDec"));
        // A thread still running at the deadline hands back nothing here, so the renderer it
        // still holds is never stopped or cleaned up while it runs.
        decoded.or(received)
    }

    /// Stops and joins the threads under the caller's teardown deadline, returning the
    /// renderer for `stop` and `cleanup`.
    pub(super) fn stop_until(mut self, deadline: Instant) -> Option<Box<dyn AudioRenderer>> {
        self.shutdown_inner(deadline)
    }
}

impl Drop for AudioStream {
    fn drop(&mut self) {
        if let Some(mut renderer) = self.shutdown_inner(Instant::now() + TEARDOWN_JOIN_BUDGET) {
            renderer.stop();
            renderer.cleanup();
        }
    }
}

fn receive_thread(
    mut socket: UdpSocket,
    next_socket: Arc<NextSocket>,
    mut receiver: AudioReceiver,
    mut direct: Option<Box<dyn AudioRenderer>>,
    shared: Arc<AudioShared>,
    session: Arc<Shared>,
    stop: Arc<AtomicBool>,
) -> Option<Box<dyn AudioRenderer>> {
    // MAX_PACKET_SIZE, or more while AC3 or E-AC3 frames come unchunked.
    let mut batch = net::BatchReceiver::new(&socket, receiver.max_packet_size(), false);
    let mut received = false;
    let mut jitter: Option<ArrivalJitter> = None;
    let mut trace = PacketTrace::from_env(Stream::Audio);
    let mut probing = false;
    let mut play = |arrival, output: AudioOutput<'_>| {
        shared.packets.fetch_add(1, Ordering::Relaxed);
        let lost = matches!(output, AudioOutput::Lost);
        let jitter = jitter.get_or_insert_with(|| {
            let (rate, frames) = (
                shared.hires_rate_hz.load(Ordering::Relaxed),
                shared.hires_frames.load(Ordering::Relaxed),
            );
            if rate > 0 && frames > 0 {
                ArrivalJitter::from_ratio(frames, rate)
            } else {
                let us = shared.packet_us.load(Ordering::Relaxed);
                if us > 0 {
                    ArrivalJitter::from_micros(us)
                } else {
                    ArrivalJitter::new(shared.packet_ms.load(Ordering::Relaxed))
                }
            }
        });
        if let Some(line) = jitter.packet(arrival, lost) {
            session.log(&line);
        }
        let item = match output {
            AudioOutput::Packet(packet) => Some(packet),
            AudioOutput::Lost => None,
        };
        match direct.as_mut() {
            Some(renderer) => renderer.play(item),
            None => {
                shared.queue.offer_copy(item);
            }
        }
    };
    while !stop.load(Ordering::Acquire) {
        if let Some(trace) = trace.as_mut() {
            trace.waiting();
        }
        let timeout = if probing {
            Duration::ZERO
        } else if let Some(due) = receiver.deadline_us() {
            Duration::from_micros(due.saturating_sub(now_us())).min(net::UDP_RECV_POLL_TIMEOUT)
        } else {
            net::UDP_RECV_POLL_TIMEOUT
        };
        let count = match next_socket.receive(&mut batch, &socket, timeout) {
            Ok(0) => {
                probing = false;
                if let Some(next) = next_socket.take() {
                    session.log("Audio moved to the roam's new socket");
                    socket = next;
                    continue;
                }
                receiver.receive_timeout();
                if receiver.deadline_us().is_some() {
                    let now = now_us();
                    receiver.expire(now, &mut |output| play(now, output));
                    *lock(&shared.stats) = receiver.stats();
                }
                continue;
            }
            Ok(count) => count,
            Err(e) => {
                // The old socket's address went away with the network, maybe ahead of the
                // rebind: wait a while for the roam's new socket, then fail.
                if let Some(next) = next_socket.wait(net::REBIND_WAIT, &stop) {
                    session.log(&format!(
                        "Audio receive failed on the old socket, moved to the roam's new one: {e}"
                    ));
                    socket = next;
                    continue;
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
                session.log(&format!("Audio receive failed: {e}"));
                session.terminate(super::shared::lost_code(&e));
                break;
            }
        };
        let pending = receiver.startup_packets();
        let read_us = (pending != 0).then(now_us);
        session.received((0..count).map(|i| batch.length(i)).sum());
        let mut fallback_now = read_us;
        for i in 0..count {
            let datagram = batch.datagram(i);
            let arrival = batch
                .arrival_us(i)
                .unwrap_or_else(|| *fallback_now.get_or_insert_with(now_us));
            if !received && datagram.len() >= 12 {
                received = true;
                session.log("Received first audio packet");
            }
            if let Some(trace) = trace.as_mut() {
                trace.push(arrival, datagram);
            }
            receiver.receive(datagram, arrival, &mut |output| play(arrival, output));
        }
        // The socket may stay readable with duplicates. Once the wait is
        // over, give queued packets one read before releasing the gap.
        if !probing && timeout.is_zero() {
            let now = now_us();
            receiver.expire(now, &mut |output| play(now, output));
        }
        if let Some(read_us) = read_us {
            probing = receiver.finish_startup_read(pending, read_us, probing);
        }
        *lock(&shared.stats) = receiver.stats();
    }
    if let Some(trace) = trace {
        let session = session.clone();
        trace.finish(move |line| session.log(line));
    }
    direct
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_queue_trims_oldest_to_low_latency_target() {
        let queue = PacketQueue::default();
        for i in 0..AUDIO_QUEUE_BOUND {
            assert!(queue.offer(Some(vec![i as u8])));
        }
        assert_eq!(queue.len(), AUDIO_QUEUE_BOUND);
        queue.offer(None);
        assert_eq!(queue.len(), AUDIO_QUEUE_TRIM_TARGET);
        assert_eq!(queue.overflows.load(Ordering::Relaxed), 1);
        for expected in (AUDIO_QUEUE_BOUND - (AUDIO_QUEUE_TRIM_TARGET - 1))..AUDIO_QUEUE_BOUND {
            assert_eq!(queue.wait(), Some(Some(vec![expected as u8])));
        }
        assert_eq!(queue.wait(), Some(None));
        queue.shutdown();
        assert_eq!(queue.wait(), None);
    }

    /// Copied packets reuse the buffers of played ones, trimmed oldest ones included, and a lost
    /// packet stays a lost one.
    #[test]
    fn copied_packets_reuse_the_buffers_of_played_ones() {
        let queue = PacketQueue::default();
        assert!(queue.offer_copy(Some(&[1u8, 2, 3][..])));
        let first = queue.wait_returning(None).expect("an item").expect("a packet");
        assert_eq!(first, [1, 2, 3]);
        let address = first.as_ptr();
        let capacity = first.capacity();
        // Played (given back with the next wait): the next copy fills the same buffer.
        assert!(queue.offer_copy(None));
        assert_eq!(queue.wait_returning(Some(first)), Some(None), "the lost packet");
        assert!(queue.offer_copy(Some(&[4u8, 5][..])));
        let second = queue.wait_returning(None).expect("an item").expect("a packet");
        assert_eq!(second, [4, 5]);
        assert_eq!(
            (second.as_ptr(), second.capacity()),
            (address, capacity),
            "reused, not allocated"
        );
        // A full queue's trimmed oldest buffers are spares too, while the freshest stay queued.
        for i in 0..AUDIO_QUEUE_BOUND {
            assert!(queue.offer_copy(Some(&[i as u8; 8][..])));
        }
        assert!(queue.offer_copy(Some(&[9u8; 8][..])));
        assert_eq!(queue.overflows.load(Ordering::Relaxed), 1);
        assert_eq!(queue.len(), AUDIO_QUEUE_TRIM_TARGET);
        {
            let state = lock(&queue.state);
            assert!(state.spare.len() <= state.bound + 1);
            assert!(!state.spare.is_empty(), "trimmed buffers kept");
        }
        for expected in (AUDIO_QUEUE_BOUND - (AUDIO_QUEUE_TRIM_TARGET - 1))..AUDIO_QUEUE_BOUND {
            assert_eq!(
                queue.wait_returning(None),
                Some(Some(vec![expected as u8; 8]))
            );
        }
        assert_eq!(queue.wait_returning(None), Some(Some(vec![9; 8])));
        queue.shutdown();
        assert!(!queue.offer_copy(Some(&[1u8][..])));
        assert_eq!(queue.wait_returning(None), None);
    }

    /// Pairs of 5 ms packets every 10 ms read as 5 ms late, a 30 ms stall as up to 30 ms, and
    /// the window's line counts the packets beyond each reserve.
    #[test]
    fn arrival_jitter_reads_paired_packets_and_a_stall() {
        let mut jitter = ArrivalJitter::new(5);
        let mut lines = Vec::new();
        for pair in 0..1002u64 {
            // A 30 ms stall: pairs 500 to 502 come with pair 503.
            let sent = if (500..503).contains(&pair) {
                503
            } else {
                pair
            };
            for _ in 0..2 {
                lines.extend(jitter.packet(1_000_000 + sent * 10_000, false));
            }
        }
        // A lost packet keeps its place and is not an arrival.
        assert_eq!(jitter.packet(1_000_000 + 1002 * 10_000, true), None);
        // A clean window, pairs only, is not logged (after the lost packet's pair, lost too).
        assert_eq!(jitter.packet(1_000_000 + 1002 * 10_000, true), None);
        let mut lines2 = Vec::new();
        for pair in 1003..2004u64 {
            for _ in 0..2 {
                lines2.extend(jitter.packet(1_000_000 + pair * 10_000, false));
            }
        }
        assert!(lines2.is_empty());
        // A 2 s pause starts the window again: its line covers only the packets after it.
        let base = 1_000_000 + 2003 * 10_000 + 2_000_000;
        let mut lines3 = Vec::new();
        for pair in 0..1002u64 {
            let sent = if (10..13).contains(&pair) { 13 } else { pair };
            for _ in 0..2 {
                lines3.extend(jitter.packet(base + sent * 10_000, false));
            }
        }
        assert_eq!(lines3.len(), 1);
        assert!(lines3[0].starts_with("Audio arrival over 10 s: 2001 packets"));
        assert_eq!(
            lines,
            [
                "Audio arrival over 10 s: 2001 packets, late p50 5 p95 5 p99 5 max 35 ms, \
              >=8:6 >=12:5 >=16:4 >=20:4 >=24:3 >=32:1 >=40:0"
            ]
        );
    }

    /// nightjar#74, as a 40 s trace showed it with Windows' audio engine under the host: pairs
    /// every 10 ms, and about twice a second two pairs a slot early (one with the pair before it,
    /// a wake of four), then 20 ms of nothing. No window was clean against the earliest packets:
    /// late p50 9 p95 14 p99 14 max 15 ms, >=8:1960 >=12:980. Early packets say nothing about the
    /// others; a real stall on top still shows.
    #[test]
    fn arrival_jitter_is_not_thrown_by_packets_that_come_early() {
        let arrivals = |stall: bool| {
            let mut jitter = ArrivalJitter::new(5);
            let mut lines = Vec::new();
            for pair in 0..3000u64 {
                let slot = match pair {
                    p if p % 50 == 20 || p % 50 == 21 => p - 1,
                    // A 30 ms stall: pairs 1500 to 1502 come with pair 1503.
                    1500..=1502 if stall => 1503,
                    p => p,
                };
                for _ in 0..2 {
                    lines.extend(jitter.packet(1_000_000 + slot * 10_000, false));
                }
            }
            lines
        };
        assert_eq!(arrivals(false), Vec::<String>::new());
        let lines = arrivals(true);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].contains("p95 5 p99 5 max 35 ms, >=8:6 >=12:5 "),
            "{lines:?}"
        );
    }

    /// The pending duration counts each item as the packet the renderer gets, not the SDP's
    /// Opus duration: 32 ms AC3 frames and 1 ms 7.1 PCM packets, 5 ms Opus as before.
    #[test]
    fn pending_audio_counts_the_codec_packet_duration() {
        use crate::audio::passthrough::packet_ms;
        use rubylight_protocol::audio_ext::{CODEC_AC3, CODEC_EAC3, CODEC_OPUS, CODEC_PCM};
        for (codec, channels, expected) in [
            (CODEC_AC3, 6, 4 * 32),
            (CODEC_EAC3, 2, 4 * 32),
            (CODEC_PCM, 8, 4),
            (CODEC_PCM, 6, 4 * 2),
            (CODEC_OPUS, 2, 4 * 5),
            (CODEC_OPUS, 8, 4 * 5),
        ] {
            let shared = AudioShared::default();
            assert_eq!(shared.pending_ms(), 0);
            shared
                .packet_ms
                .store(packet_ms(codec, channels, 5), Ordering::Relaxed);
            for _ in 0..4 {
                shared.queue.offer(Some(vec![0]));
            }
            assert_eq!(
                shared.pending_ms(),
                expected,
                "codec {codec}, {channels} channels"
            );
        }
    }

    #[test]
    fn hires_pcm_timing_keeps_pending_ms_queue_bound_and_jitter_accurate() {
        // 176.4 kHz 24-bit stereo: 200 samples/packet (~1134 us).
        let shared = AudioShared::default();
        shared.set_timing(1, 1134, Some((176_400, 200)));
        assert_eq!(shared.pending_ms(), 0);
        // 100 packets is ~113 ms and must NOT overflow `AUDIO_QUEUE_BOUND = 30`!
        for i in 0..100u8 {
            assert!(shared.queue.offer(Some(vec![i])));
        }
        assert_eq!(shared.queue.overflows.load(Ordering::Relaxed), 0);
        assert_eq!(shared.queue.len(), 100);
        assert_eq!(shared.pending_ms(), 113);

        // 96 kHz 24-bit 7.1.4: 33 samples/packet (~344 us) scales queue headroom cleanly.
        let surround = AudioShared::default();
        surround.set_timing(1, 344, Some((96_000, 33)));
        for i in 0..200u8 {
            assert!(surround.queue.offer(Some(vec![i])));
        }
        assert_eq!(surround.queue.overflows.load(Ordering::Relaxed), 0);
        assert_eq!(surround.pending_ms(), 69);

        // Exact rational cadence in ArrivalJitter produces ZERO drift over 30 s at 176.4 kHz and 44.1 kHz.
        for (rate, frames, total_packets) in [(176_400u32, 200u32, 26_460u64), (44_100, 300, 4_410)]
        {
            let mut jitter = ArrivalJitter::from_ratio(frames, rate);
            let mut lines = Vec::new();
            for pkt in 0..total_packets {
                let ts = (u128::from(pkt) * u128::from(frames) * 1_000_000 / u128::from(rate))
                    as u64;
                lines.extend(jitter.packet(1_000_000 + ts, false));
            }
            assert!(
                lines.is_empty(),
                "steady {rate} Hz Hi-Res PCM must emit zero false jitter warnings: {lines:?}"
            );
        }

        // Zero-microsecond fallback paths keep AUDIO_QUEUE_BOUND (or scale from packet_ms) instead
        // of inflating the packet queue bound to MAX_AUDIO_QUEUE_BOUND via packet_us.max(1).
        let zero_us = AudioShared::default();
        zero_us.queue.set_packet_duration_us(0);
        for i in 0..=AUDIO_QUEUE_BOUND {
            zero_us.queue.offer(Some(vec![i as u8]));
        }
        assert_eq!(zero_us.queue.overflows.load(Ordering::Relaxed), 1);

        let ms_fallback = AudioShared::default();
        ms_fallback.set_timing(2, 0, None);
        for i in 0..75u8 {
            assert!(ms_fallback.queue.offer(Some(vec![i])));
        }
        assert_eq!(ms_fallback.queue.overflows.load(Ordering::Relaxed), 0);
        assert_eq!(ms_fallback.pending_ms(), 150);
        assert!(ms_fallback.queue.offer(Some(vec![75])));
        assert_eq!(ms_fallback.queue.overflows.load(Ordering::Relaxed), 1);
    }
}
