//! The video stream's threads: UDP receive with pings and the startup timeouts, the bounded
//! decode-unit queue (15 frames unless the session sets fewer) and its decoder thread (or
//! direct submission on the receive thread), and the routing of [`VideoSignal`]s to the control stream.
//!
//! Ported from moonlight-common-c's `VideoStream.c` and the queue handling of
//! `VideoDepacketizer.c` (GPL-3.0, Cameron Gutman and contributors).
//! Modified 2026-12-21 by RamazanKara and contributors for [Rubylight](https://github.com/RamazanKara/Rubylight)
//! to document the padded Wi-Fi return packet, and 2026-12-22 to repeat a lost recovery request
//! while only Wi-Fi keep-awake packets arrive. On 2026-12-24, publish packet-only changes
//! without taking the statistics lock. On 2026-12-29, report decoded key frames to cancel
//! pending retries on sessions that pace recovery requests. On 2026-12-30, report HEVC startup waits.

mod queue;
mod refresh;
mod sink;

use std::net::UdpSocket;
#[cfg(test)]
use std::sync::Condvar;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(test)]
use queue::RETURN_BATCH;
#[cfg(test)]
pub use queue::decode_queue_bound;
use queue::{Backlog, FrameReturns, POP_BATCH, RETURNED_CAPACITY};
pub use queue::{
    ChunkBatch, DECODE_UNIT_QUEUE_BOUND, FrameQueue, StagedChunks, VideoChunk, Waited,
};
use refresh::KeyFrameRequests;
use sink::{Direct, Sink};

use super::net::{self, NextSocket, PingHandle, Pinger, REBIND_WAIT};
use super::shared::{JoinOutcome, TEARDOWN_JOIN_BUDGET, join_bounded, join_bounded_outcome};
use super::trace::{PacketTrace, Stream};
use super::{DecodeStatus, Shared, Timeline, VideoDecoder, error, now_us};
use crate::control::driver::ControlHandle;
#[cfg(test)]
use crate::video::Frame;
use crate::video::{FrameType, ReceiveDatagram, VideoReceiver, VideoSignal, VideoStats};

/// No video packet, or no complete key frame after the first packet, for this long ends the
/// stream (`FIRST_FRAME_TIMEOUT_SEC`). [`super::SessionConfig::first_video_wait`] may give the
/// first packet longer.
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Counters the session reports.
#[derive(Default)]
pub struct VideoCounters {
    pub submitted: AtomicU64,
    pub need_idr: AtomicU64,
    pub queue_overflows: AtomicU64,
    /// Early chunks dropped because the decoder fell behind (the decoder then decodes the
    /// frame whole).
    pub chunks_dropped: AtomicU64,
    /// Frames an intra-only decoder that had fallen behind passed over for a newer queued one
    /// (see [`Backlog`]), and the early chunks dropped with them (not `chunks_dropped`: their
    /// frames are never decoded).
    pub frames_skipped: AtomicU64,
    pub chunks_skipped: AtomicU64,
    /// The receiver's `VideoStats::decoder_drops`, published after each datagram so it can be
    /// read without the receiver's lock: a direct-submit decoder asks for it from inside its
    /// submit (nightjar#80), on the thread that takes that lock for each batch.
    pub decoder_drops: AtomicU64,
    /// Concealed inter frames held back by [`nightjar_policy::reanchor_gate::ReanchorGate`]
    /// while waiting for an IDR or honoured LTR recovery anchor.
    pub reanchor_held: AtomicU64,
}

impl VideoCounters {
    fn count_chunks_dropped(&self, dropped: usize) {
        if dropped > 0 {
            self.chunks_dropped
                .fetch_add(dropped as u64, Ordering::Relaxed);
        }
    }
}

/// Post-loss re-anchor gate together with the ordered loss-boundary queue separating queued
/// pre-loss frames (and intervening healed segments) from post-loss frames across the receive and
/// decoder threads.
pub(super) struct ReanchorState {
    pub(super) gate: nightjar_policy::reanchor_gate::ReanchorGate,
    last_drops: u64,
    /// Ordered frame-number boundaries of unhealed losses while `gate.is_holding()` is true.
    /// Each entry is the first lost/unconfirmed frame of a loss event:
    /// - Frames strictly before `losses.front()` completed before the earliest unhealed loss (or
    ///   after an earlier anchor healed it) and are admitted without lifting the gate.
    /// - A recovery anchor (`Idr` or `after_invalidation`) pops every boundary `<= frame.number`.
    ///   If later boundaries remain, the anchor is admitted to keep the DPB current without
    ///   lifting the hold; once `losses` becomes empty, the anchor lifts the gate.
    losses: std::collections::VecDeque<u32>,
}

/// State the receive thread, the decoder thread and the control thread share.
pub struct VideoShared {
    pub receiver: Mutex<VideoReceiver>,
    /// The receiver publishes changes after each batch without making readers lock the receiver.
    /// Only the packet count can advance independently, read it through `stats` or `try_stats`.
    stats: Mutex<VideoStats>,
    packets_received: AtomicU64,
    /// A single atomic snapshot for presentation. Even (0, 0) is a valid pair after wrap.
    #[cfg(any(windows, target_os = "linux"))]
    incoming_video: AtomicU64,
    #[cfg(any(windows, target_os = "linux"))]
    has_incoming_video: AtomicBool,
    pub queue: FrameQueue,
    pub counters: VideoCounters,
    /// `receivedFullFrame`: a key frame was reassembled.
    key_frame: AtomicBool,
    /// Frames the decoder thread is done with ([`FrameReturns`]).
    returns: FrameReturns,
    /// Post-loss re-anchor gate: holds concealed inter frames until an IDR or honoured LTR
    /// recovery anchor (`Frame::after_invalidation`), with a 500 ms IDR backstop.
    pub(super) reanchor: Mutex<ReanchorState>,
    /// Lock-free mirror of `reanchor.gate.is_holding()` so clean streams pay zero mutex overhead.
    pub(super) reanchor_active: AtomicBool,
    /// The launch that ends with this stream's first frame, and where its line is logged.
    launch: Option<(Arc<Timeline>, Arc<Shared>)>,
}

impl VideoShared {
    #[cfg(test)]
    pub fn new(receiver: VideoReceiver) -> Self {
        Self::with_queue_bound(receiver, DECODE_UNIT_QUEUE_BOUND)
    }

    /// Logs `launch` once the decoder took the first frame.
    pub(super) fn with_launch(mut self, launch: Arc<Timeline>, session: Arc<Shared>) -> Self {
        self.launch = Some((launch, session));
        self
    }

    /// Hands a frame to the decoder with `submit`, and counts it.
    pub(super) fn submitted<T>(&self, submit: impl FnOnce() -> T) -> T {
        let earlier = self.counters.submitted.fetch_add(1, Ordering::Relaxed);
        let Some((timeline, session)) = self.launch.as_ref().filter(|_| earlier == 0) else {
            return submit();
        };
        let status = timeline.step("first decode", submit);
        if let Some((total, steps)) = timeline.finish() {
            session.log(&format!(
                "Launch timing: the decoder took the first frame after {total} ms (step=start+duration in ms): {steps}"
            ));
        }
        status
    }

    /// With a decode-unit queue of at most [`decode_queue_bound`]`(bound)` frames.
    pub fn with_queue_bound(receiver: VideoReceiver, bound: usize) -> Self {
        let stats = receiver.stats();
        let initial_drops = stats.frame_drops;
        Self {
            stats: Mutex::new(stats),
            packets_received: AtomicU64::new(stats.packets_received),
            #[cfg(any(windows, target_os = "linux"))]
            incoming_video: AtomicU64::new(0),
            #[cfg(any(windows, target_os = "linux"))]
            has_incoming_video: AtomicBool::new(false),
            receiver: Mutex::new(receiver),
            queue: FrameQueue::with_bound(bound),
            counters: VideoCounters::default(),
            key_frame: AtomicBool::new(false),
            returns: FrameReturns::new(),
            reanchor: Mutex::new(ReanchorState {
                gate: nightjar_policy::reanchor_gate::ReanchorGate::new(initial_drops),
                last_drops: initial_drops,
                losses: std::collections::VecDeque::new(),
            }),
            reanchor_active: AtomicBool::new(false),
            launch: None,
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn incoming_video_timestamp(&self) -> Option<(u32, u32)> {
        if !self.has_incoming_video.load(Ordering::Acquire) {
            return None;
        }
        let pair = self.incoming_video.load(Ordering::Relaxed);
        Some(((pair >> 32) as u32, pair as u32))
    }

    /// The receive thread is the sole publisher. An ordinary batch within a frame changes
    /// only the packet count. Publish that count under the lock whenever anything else changes,
    /// so a reader holding the lock cannot pair it with the wrong frame or loss counters.
    fn publish_stats(&self, stats: VideoStats, previous: &mut Option<VideoStats>) {
        if let Some(last) = previous {
            let packets = std::mem::replace(&mut last.packets_received, stats.packets_received);
            if *last == stats {
                if packets != stats.packets_received {
                    self.packets_received
                        .store(stats.packets_received, Ordering::Relaxed);
                }
                return;
            }
        }
        self.counters
            .decoder_drops
            .store(stats.decoder_drops, Ordering::Relaxed);
        let mut published = lock(&self.stats);
        *published = stats;
        self.packets_received
            .store(stats.packets_received, Ordering::Relaxed);
        *previous = Some(stats);
    }

    fn snapshot(&self, published: MutexGuard<'_, VideoStats>) -> VideoStats {
        VideoStats {
            packets_received: self.packets_received.load(Ordering::Relaxed),
            ..*published
        }
    }

    pub(super) fn stats(&self) -> VideoStats {
        self.snapshot(lock(&self.stats))
    }

    pub(super) fn try_stats(&self) -> Option<VideoStats> {
        self.stats.try_lock().ok().map(|stats| self.snapshot(stats))
    }

    /// Checks whether `frame` may be submitted to the decoder under [`Self::reanchor`].
    /// Clean streams take the lock-free fast path (`!reanchor_active`).
    pub(super) fn reanchor_admit(&self, frame: &crate::video::Frame) -> bool {
        if !self.reanchor_active.load(Ordering::Acquire) {
            return true;
        }
        let mut state = lock(&self.reanchor);
        if !state.gate.is_holding() {
            state.losses.clear();
            self.reanchor_active.store(false, Ordering::Release);
            return true;
        }
        // Frames strictly before the earliest unhealed loss boundary completed *before* that loss
        // (either before the first loss, or in a clean segment after an earlier anchor already
        // healed an earlier loss): they are valid references and must be decoded without lifting.
        if state
            .losses
            .front()
            .is_some_and(|&boundary| crate::video::is_before32(frame.number, boundary))
        {
            return true;
        }
        let is_anchor = frame.frame_type == FrameType::Idr || frame.after_invalidation;
        if is_anchor {
            while state
                .losses
                .front()
                .is_some_and(|&boundary| !crate::video::is_before32(frame.number, boundary))
            {
                state.losses.pop_front();
            }
            // A recovery anchor that healed an earlier loss while a newer loss boundary is still
            // pending keeps the DPB synchronized (and lets clean P-frames between this anchor and
            // the newer loss decode too), without lifting the hold for the newer loss.
            if !state.losses.is_empty() {
                return true;
            }
        }
        use nightjar_policy::reanchor_gate::{FrameMarks, GateVerdict};
        let mut marks = 0u32;
        if frame.frame_type == FrameType::Idr {
            marks |= FrameMarks::IDR;
        }
        if frame.after_invalidation {
            marks |= FrameMarks::RECOVERY_ANCHOR;
        }
        let verdict =
            state
                .gate
                .on_decoded(marks, frame.frame_type == FrameType::Idr, now_us() / 1000);
        let holding = state.gate.is_holding();
        if !holding {
            state.losses.clear();
        }
        self.reanchor_active.store(holding, Ordering::Release);
        verdict == GateVerdict::Present
    }

    /// Polls [`Self::reanchor`] against network `frame_drops` and the 500 ms backstop. Returns
    /// `true` when the overdue backstop requires escalating to an IDR request.
    ///
    /// `loss_boundary` is the first lost/unconfirmed frame number when `frame_drops` climbed so
    /// pre-loss frames (and clean segments between earlier repairs and later losses) still sitting
    /// in the decode queue are admitted without lifting the gate.
    ///
    /// When `same_call_recovery` is `Some((frame_number, is_idr, after_invalidation))`, the very
    /// same `VideoReceiver::receive` call that observed the drop also enqueued a recovery anchor;
    /// folding that anchor under the gate lock (only once it clears all pending loss boundaries)
    /// prevents arming *after* the decoder already consumed the anchor while ignoring stale IDRs.
    pub(super) fn reanchor_poll(
        &self,
        frame_drops: u64,
        disabled: bool,
        same_call_recovery: Option<(u32, bool, bool)>,
        loss_boundary: Option<u32>,
    ) -> bool {
        if disabled {
            return false;
        }
        let now_ms = now_us() / 1000;
        let mut state = lock(&self.reanchor);
        let was_holding = state.gate.is_holding();
        let prev_arms = state.gate.arms();
        let new_loss = frame_drops > state.last_drops;
        if new_loss {
            state.last_drops = frame_drops;
        }
        let want_idr = state.gate.poll(frame_drops, now_ms);
        if new_loss
            && state.gate.is_holding()
            && let Some(boundary) = loss_boundary
        {
            // The receiver returned from a wrong number: the losses noted there never happened.
            if (state.losses.back()).is_some_and(|&last| crate::video::is_before32(boundary, last))
            {
                state.losses.clear();
            }
            let should_push = match state.losses.back() {
                None => true,
                Some(&last) => last != boundary && !crate::video::is_before32(boundary, last),
            };
            if should_push {
                // Keep the queue bounded while always preserving the earliest and latest loss.
                if state.losses.len() >= 64 {
                    state.losses.pop_back();
                }
                state.losses.push_back(boundary);
            }
        }
        // Only fold a same-call recovery anchor on the receive thread when this call *newly* armed
        // the gate (`!was_holding`): if an earlier hold was already active, concealed frames from
        // that earlier loss may still sit ahead of `anchor_frame` in the decode queue and must be
        // filtered by the decoder thread in frame order.
        if !was_holding && let Some((anchor_frame, is_idr, after_invalidation)) = same_call_recovery
        {
            while state
                .losses
                .front()
                .is_some_and(|&boundary| !crate::video::is_before32(anchor_frame, boundary))
            {
                state.losses.pop_front();
            }
            if state.losses.is_empty() {
                use nightjar_policy::reanchor_gate::FrameMarks;
                let mut marks = 0u32;
                if is_idr {
                    marks |= FrameMarks::IDR;
                }
                if after_invalidation {
                    marks |= FrameMarks::RECOVERY_ANCHOR;
                }
                let _ = state.gate.on_decoded(marks, is_idr, now_ms);
            }
        }
        let holding = state.gate.is_holding();
        if !holding {
            state.losses.clear();
        }
        let overdue_backstop = want_idr && state.gate.arms() == prev_arms && holding;
        // Publish under the lock so a concurrent decoder lift cannot be overwritten.
        self.reanchor_active.store(holding, Ordering::Release);
        overdue_backstop
    }
}

/// Hands the receiver's signals to the control stream: key frame requests, invalidations
/// (RFI, or a key frame request without it), FEC reports (queued for Sunshine hosts only)
/// and the per-frame quality and LTR feedback. Enqueues onto a dedicated lightweight queue so
/// `VideoRecv` never contends on `ControlSession` during AES-GCM crypto; only signals that
/// send something wake the control thread.
pub fn route(control: &ControlHandle, signals: &mut Vec<VideoSignal>) {
    if signals.is_empty() {
        return;
    }
    let urgent = signals.iter().any(wakes_control);
    control.push_video_signals(Instant::now(), signals, urgent);
}

fn wakes_control(signal: &VideoSignal) -> bool {
    match signal {
        VideoSignal::RequestIdr
        | VideoSignal::RetryIdr
        | VideoSignal::InvalidateFrames { .. }
        | VideoSignal::FrameReceived { ltr: true, .. }
        | VideoSignal::TransportFeedback(_) => true,
        VideoSignal::FecStatus(status) => {
            status
                .received_data_packets
                .saturating_add(status.received_parity_packets)
                < status.total_data_packets
        }
        _ => false,
    }
}

/// What the video stream needs from the session to run.
pub struct VideoStart {
    pub socket: UdpSocket,
    pub target: std::net::SocketAddr,
    pub ping_payload: Option<[u8; 16]>,
    pub direct_submit: bool,
    /// The stack may coalesce received video datagrams ([`SessionConfig::receive_coalescing`]).
    ///
    /// [`SessionConfig::receive_coalescing`]: super::SessionConfig::receive_coalescing
    pub receive_coalescing: bool,
    /// Where a roam's rebind leaves the receive thread's next socket.
    pub next_socket: Arc<NextSocket>,
    /// The stream's frame rate, which paces a failing decoder's key frame requests.
    pub fps: i32,
    /// Minimum interval between decoder-driven key frame requests ([`super::SessionConfig::idr_request_interval`]).
    pub idr_request_interval: Duration,
    /// Optional interval for padded `RLKA` returns on the video UDP socket.
    pub uplink_keepawake: Option<Duration>,
    /// How long to wait for the first packet ([`super::SessionConfig::first_video_wait`]).
    pub first_video_wait: Duration,
}

/// The running video stream.
pub struct VideoStream {
    shared: Arc<VideoShared>,
    session: Arc<Shared>,
    stop: Arc<AtomicBool>,
    pinger: Option<Pinger>,
    receive: Option<JoinHandle<Option<Box<dyn VideoDecoder>>>>,
    decode: Option<JoinHandle<Option<Box<dyn VideoDecoder>>>>,
}

pub(super) type DecoderCleanupGuard = super::shared::CleanupGuard<Box<dyn VideoDecoder>>;

/// The receiver is live before the decoder opens. Direct submission transfers the
/// running decoder to that thread; queued submission starts its usual consumer.
pub(super) struct PendingDecoder {
    direct: Option<std::sync::mpsc::Sender<DecoderCleanupGuard>>,
    refresh: KeyFrameRequests,
    control: ControlHandle,
}

impl VideoStream {
    pub(super) fn listen(
        start: VideoStart,
        shared: Arc<VideoShared>,
        session: Arc<Shared>,
        control: ControlHandle,
    ) -> std::io::Result<(Self, PendingDecoder)> {
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = std::sync::mpsc::channel();
        shared.queue.opening();
        let mut stream = Self {
            shared: shared.clone(),
            session: session.clone(),
            stop: stop.clone(),
            pinger: None,
            receive: None,
            decode: None,
        };
        let socket = start.socket.try_clone()?;
        let next_socket = start.next_socket.clone();
        next_socket.prepare(&socket)?;
        let receive_control = control.clone();
        let receive_shared = shared.clone();
        let receive_stop = stop.clone();
        let receive_session = session.clone();
        let direct_submit = start.direct_submit;
        let coalescing = start.receive_coalescing;
        let fps = start.fps;
        let idr_request_interval = start.idr_request_interval;
        let first_video_wait = if start.first_video_wait.is_zero() {
            FIRST_FRAME_TIMEOUT
        } else {
            start.first_video_wait
        };
        if !session.decode_priority {
            session.log("Decode priority is off for this stream (setting or switch)");
        }
        stream.receive = Some(std::thread::Builder::new().name("VideoRecv".into()).spawn(
            move || {
                receive_session.prioritize_receive_thread(direct_submit);
                receive_thread(
                    socket,
                    next_socket,
                    receive_shared,
                    receive_session,
                    receive_control,
                    receive_stop,
                    direct_submit.then_some((
                        receiver,
                        KeyFrameRequests::with_min_window(fps, idr_request_interval),
                    )),
                    fps,
                    coalescing,
                    first_video_wait,
                )
            },
        )?);
        stream.pinger = Some(Pinger::start_with_keepawake(
            "VideoPing",
            &start.socket,
            start.target,
            start.ping_payload,
            start.uplink_keepawake,
        )?);
        let pending = PendingDecoder {
            direct: direct_submit.then_some(sender),
            refresh: KeyFrameRequests::with_min_window(fps, idr_request_interval),
            control,
        };
        Ok((stream, pending))
    }

    pub(super) fn attach(
        &mut self,
        pending: PendingDecoder,
        decoder: Box<dyn VideoDecoder>,
    ) -> std::io::Result<()> {
        let mut guard = DecoderCleanupGuard::new(decoder);
        if let Some(sender) = pending.direct {
            return sender.send(guard).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "video receiver stopped during decoder setup",
                )
            });
        }
        let shared = self.shared.clone();
        let session = self.session.clone();
        self.decode = Some(std::thread::Builder::new().name("VideoDec".into()).spawn(
            move || {
                let decoder = guard.take()?;
                session.prioritize_decode_thread();
                shared.queue.started();
                Some(decoder_thread(
                    decoder,
                    shared,
                    pending.control,
                    pending.refresh,
                ))
            },
        )?);
        Ok(())
    }

    /// Moves the pings to another socket, for a roam.
    pub fn ping_handle(&self) -> Option<PingHandle> {
        self.pinger.as_ref().map(Pinger::handle)
    }

    fn shutdown_inner(&mut self, deadline: Instant) -> VideoShutdown {
        self.stop.store(true, Ordering::Release);
        self.shared.queue.shutdown();
        let session = self.session.clone();
        let log = |line: &str| session.warn(line);
        if let Some(thread) = self.pinger.take().and_then(Pinger::signal_stop) {
            let _ = join_bounded(thread, "VideoPing", deadline, &log);
        }
        let mut decoder = None;
        let mut abandoned = false;
        if let Some(thread) = self.receive.take() {
            match join_bounded_outcome(thread, "VideoRecv", deadline, &log) {
                JoinOutcome::Finished(joined) => decoder = joined,
                JoinOutcome::Panicked => {}
                JoinOutcome::Abandoned => abandoned = true,
            }
        }
        if let Some(thread) = self.decode.take() {
            match join_bounded_outcome(thread, "VideoDec", deadline, &log) {
                JoinOutcome::Finished(Some(joined)) => decoder = Some(joined),
                JoinOutcome::Finished(None) | JoinOutcome::Panicked => {}
                JoinOutcome::Abandoned => abandoned = true,
            }
        }
        // A thread abandoned at the deadline hands back nothing here, so the decoder it
        // still holds is never stopped or cleaned up from this side. Publish abandonment onto
        // the shared session state immediately so even a partial-startup `Drop` (before
        // `parts.video` is assigned) propagates to `Parts::teardown` and `StartError`.
        if abandoned {
            self.session.video_abandoned.store(true, Ordering::Release);
        }
        VideoShutdown { decoder, abandoned }
    }

    /// Stops and joins the threads under the caller's teardown deadline, returning the
    /// decoder for `stop` and `cleanup` and whether any video thread had to be abandoned.
    pub(super) fn stop_until(mut self, deadline: Instant) -> VideoShutdown {
        self.shutdown_inner(deadline)
    }
}

pub(super) struct VideoShutdown {
    pub(super) decoder: Option<Box<dyn VideoDecoder>>,
    pub(super) abandoned: bool,
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        let shutdown = self.shutdown_inner(Instant::now() + TEARDOWN_JOIN_BUDGET);
        if let Some(mut decoder) = shutdown.decoder {
            decoder.stop();
            decoder.cleanup();
        }
    }
}

/// Times the work that no arriving video triggers: asking again for a lost repair, sending a
/// held key frame request and ending a stream that never showed a picture. It is due after each
/// [`net::UDP_RECV_POLL_TIMEOUT`] without video, whatever else arrived: the host's Wi-Fi
/// keep-awakes end every wait after about 2 ms.
#[derive(Default)]
struct IdleTimer {
    /// The first keep-awake since the last video, or when the work last ran between keep-awakes.
    since_us: Option<u64>,
}

impl IdleTimer {
    /// Video arrived. Every batch of it comes through here, so this reads no clock.
    fn video(&mut self) {
        self.since_us = None;
    }

    /// Whether the work is due after a receive that brought no video. A `silent` one has waited
    /// out the timeout by itself.
    fn due(&mut self, silent: bool, now_us: impl FnOnce() -> u64) -> bool {
        if silent {
            self.since_us = None;
            return true;
        }
        let now = now_us();
        let since = self.since_us.get_or_insert(now);
        let due = now.saturating_sub(*since) >= net::UDP_RECV_POLL_TIMEOUT.as_micros() as u64;
        if due {
            *since = now;
        }
        due
    }
}

/// The oldest video packet (or `count` if none) and the video byte count.
/// A fresh tail can share a read with several pictures waiting for the decoder.
fn video_datagrams(batch: &net::BatchReceiver, count: usize) -> (usize, usize) {
    let mut first = count;
    let mut bytes = 0;
    for i in 0..count {
        let datagram = batch.datagram(i);
        if !rubylight_protocol::wifi_keepawake::is_datagram(datagram) {
            first = first.min(i);
            bytes += datagram.len();
        }
    }
    (first, bytes)
}

#[allow(clippy::too_many_arguments)]
fn receive_thread(
    mut socket: UdpSocket,
    next_socket: Arc<NextSocket>,
    shared: Arc<VideoShared>,
    session: Arc<Shared>,
    control: ControlHandle,
    stop: Arc<AtomicBool>,
    mut opening: Option<(
        std::sync::mpsc::Receiver<DecoderCleanupGuard>,
        KeyFrameRequests,
    )>,
    fps: i32,
    coalescing: bool,
    first_video_wait: Duration,
) -> Option<Box<dyn VideoDecoder>> {
    let mut signals = Vec::new();
    let mut direct = None;
    let waiting_since = Instant::now();
    let mut first_data: Option<Instant> = None;
    let mut reported_wait = false;
    let (encrypted, max_datagram, hevc) = {
        let receiver = lock(&shared.receiver);
        let encrypted = receiver.config().encryption_key.is_some();
        (
            encrypted,
            receiver.max_datagram_size(),
            receiver.config().format & crate::video::VIDEO_FORMAT_MASK_H265 != 0,
        )
    };
    let mut batch = net::BatchReceiver::new(&socket, max_datagram, coalescing);
    if !coalescing {
        session.log("Video receive coalescing is off (setting)");
    }
    match batch.take_fallback() {
        Some(e) => session.log(&format!("Video receive takes one datagram per call: {e}")),
        None if batch.batched() && cfg!(windows) => session.log(&format!(
            "Video receive coalescing is on: up to {} datagrams per call",
            net::RECEIVE_BATCH
        )),
        None if batch.batched() => session.log(&format!(
            "Video receive takes up to {} queued datagrams per call",
            net::RECEIVE_BATCH
        )),
        None => {}
    }
    if let Some(e) = batch.take_gro_refusal() {
        session.log(&format!("Video receive UDP_GRO is off: {e}"));
    } else if batch.gro() {
        session.log("Video receive UDP_GRO is on: coalesced reads are split per datagram");
    }
    let mut staged = StagedChunks::default();
    let mut trace = PacketTrace::from_env(Stream::Video { encrypted });
    let mut reorder_deadline: Option<u64> = None;
    let mut idle = IdleTimer::default();
    let mut last_published_stats: Option<VideoStats> = None;
    while !stop.load(Ordering::Acquire) {
        if let Some((receiver, _)) = &opening {
            match receiver.try_recv() {
                Ok(mut guard) => {
                    let mut decoder = Direct::new(guard.take()?, opening.take()?.1);
                    decoder.submit_opening(&shared, &mut staged, &mut signals);
                    route(&control, &mut signals);
                    // The pictures from before waited for the decoder to open, not for this reader.
                    if control.with_session_quiet(|s| s.capabilities().progress_ping) {
                        decoder.progress = Some(sink::Progress::new(fps));
                    }
                    direct = Some(decoder);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(trace) = trace.as_mut() {
            trace.waiting();
        }
        let timeout = reorder_deadline.map_or(net::UDP_RECV_POLL_TIMEOUT, |due| {
            Duration::from_micros(due.saturating_sub(now_us())).min(net::UDP_RECV_POLL_TIMEOUT)
        });
        // An idle desktop may have sent just one picture. Don't leave
        // that picture waiting for another packet to take the decoder.
        let timeout = if opening.is_some() && shared.queue.len() != 0 {
            timeout.min(Duration::from_millis(1))
        } else {
            timeout
        };
        let received = next_socket.receive(&mut batch, &socket, timeout);
        // Whatever that receive returned: a refusal followed by a timeout or a failure.
        if let Some(e) = batch.take_fallback() {
            session.log(&format!(
                "Video receive takes one datagram per call from now on: {e}"
            ));
        }
        let count = match received {
            Ok(count) => count,
            Err(e) => {
                // The old socket's address went away with the network, maybe ahead of the
                // rebind: wait a while for the roam's new socket, then fail.
                if let Some(next) = next_socket.wait(REBIND_WAIT, &stop) {
                    session.log(&format!(
                        "Video receive failed on the old socket, moved to the roam's new one: {e}"
                    ));
                    socket = next;
                    continue;
                }
                if stop.load(Ordering::Acquire) {
                    break;
                }
                session.log(&format!("Video receive failed: {e}"));
                session.terminate(super::shared::lost_code(&e));
                break;
            }
        };
        if count == 0
            && let Some(next) = next_socket.take()
        {
            session.log("Video moved to the roam's new socket");
            socket = next;
            continue;
        }
        let (first, real_bytes) = video_datagrams(&batch, count);
        let has_real = first < count;
        if !has_real {
            if reorder_deadline.is_some_and(|due| now_us() >= due) {
                reorder_deadline = receive_batch_stamped_inner(
                    ReceiveBatchCtx {
                        shared: &shared,
                        direct: direct.as_mut(),
                        signals: &mut signals,
                        trace: &mut trace,
                        staged: &mut staged,
                        last_published_stats: &mut last_published_stats,
                    },
                    0,
                    &mut batch,
                    |signals| route(&control, signals),
                );
                continue;
            }
            if !idle.due(count == 0, now_us) {
                continue;
            }
            // A lost recovery frame can be the last video a still desktop sends, so the
            // network backstop runs here as well as with each batch of video.
            let decoder_requested = direct
                .as_mut()
                .is_some_and(|d| d.send_held(&shared, &mut signals));
            if shared.reanchor_active.load(Ordering::Acquire) {
                let drops = shared.stats().frame_drops;
                if shared.reanchor_poll(drops, false, None, None) && !decoder_requested {
                    signals.push(VideoSignal::RetryIdr);
                }
            }
            if !signals.is_empty() {
                route(&control, &mut signals);
            }
            if first_data.is_none() && waiting_since.elapsed() >= first_video_wait {
                session.log(&format!(
                    "Terminating connection due to lack of video traffic (local={:?}, peer={:?})",
                    socket.local_addr().ok(),
                    socket.peer_addr().ok(),
                ));
                session.terminate(error::NO_VIDEO_TRAFFIC);
                break;
            }
        } else {
            idle.video();
            if let Some(progress) = direct.as_mut().and_then(|d| d.progress.as_mut())
                && let Some(behind) = progress.received(batch.queued_us(first))
            {
                control.with_session_quiet(|s| s.video_backlogged = behind);
            }
            session.received(real_bytes);
            first_data.get_or_insert_with(|| {
                session.log(&format!(
                    "Received first video packet after {} ms",
                    waiting_since.elapsed().as_millis()
                ));
                if let Some((timeline, _)) = &shared.launch {
                    timeline.mark("first packet");
                }
                Instant::now()
            });
        }
        // Use the very same pre-decode condition as NO_VIDEO_FRAME. A decoder
        // asking for a second IDR or withholding an LTR ack is not this failure.
        if let Some(first) = first_data {
            if !shared.key_frame.load(Ordering::Relaxed) {
                let elapsed = first.elapsed();
                if elapsed >= FIRST_FRAME_TIMEOUT {
                    session.log("Terminating connection due to lack of a successful video frame");
                    session.terminate(error::NO_VIDEO_FRAME);
                    break;
                }
                if hevc && !reported_wait && elapsed >= Duration::from_secs(2) {
                    let skipped = lock(&shared.receiver)
                        .first_skipped()
                        .and_then(|frame| u16::try_from(frame).ok())
                        .unwrap_or(0);
                    control.with_session_quiet(|s| s.hevc_wait(Some(skipped)));
                    reported_wait = true;
                }
            } else if reported_wait {
                control.with_session_quiet(|s| s.hevc_wait(None));
                reported_wait = false;
            }
        }
        if !has_real {
            continue;
        }
        reorder_deadline = receive_batch_stamped_inner(
            ReceiveBatchCtx {
                shared: &shared,
                direct: direct.as_mut(),
                signals: &mut signals,
                trace: &mut trace,
                staged: &mut staged,
                last_published_stats: &mut last_published_stats,
            },
            count,
            &mut batch,
            |signals| route(&control, signals),
        );
        // Datagrams that completed no frame (a held request needs a frame or this to go out).
        if let Some(direct) = direct.as_mut()
            && direct.send_held(&shared, &mut signals)
        {
            route(&control, &mut signals);
        }
    }
    if let Some(trace) = trace {
        let session = session.clone();
        trace.finish(move |line| session.log(line));
    }
    direct.map(|d| d.decoder)
}

/// The batch under one lock of the receiver, each datagram at once. Work a datagram raised
/// that must not run under the lock ends the lock section and runs right after it, ahead of
/// the rest of the batch: a direct decoder's submissions (they may wait for the decoder),
/// then the signals (the control thread takes the receiver's lock too). The submissions'
/// feedback reaches the receiver at the start of the next lock section, before the next
/// datagram, and its signals are routed with the datagram's.
///
/// The batch's early chunks wait in `staged`: each frame takes the ones before it into the
/// queue when it completes, and the rest go at the end of the batch, so the decoder thread
/// wakes once for a batch of chunks rather than for each, and never later than the end of the
/// batch. The datagrams of a lock section share one receive time, read at its first: all of
/// them were queued when the batch was received, and a completed frame (whose signal ends
/// the section) or a submission starts a new section with a new reading. A datagram the
/// receive stamped itself (`arrival_at`: the kernel's receive time) takes its own.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn receive_batch<'b>(
    shared: &VideoShared,
    direct: Option<&mut Direct>,
    signals: &mut Vec<VideoSignal>,
    count: usize,
    datagram_at: impl Fn(usize) -> &'b [u8],
    trace: &mut Option<PacketTrace>,
    staged: &mut StagedChunks,
    route_signals: impl FnMut(&mut Vec<VideoSignal>),
) {
    receive_batch_stamped(
        shared,
        direct,
        signals,
        count,
        datagram_at,
        |_| None,
        trace,
        staged,
        route_signals,
    );
}

/// Whether `signal` ends the current receiver lock section so it routes ahead of later
/// datagrams. Routine per-block and start signals (`FrameSeen`, `FecBlock`, `FecStatus`) stay
/// batched until a frame completes, an urgent recovery signal fires, or the call ends.
fn ends_section(signal: &VideoSignal) -> bool {
    !matches!(
        signal,
        VideoSignal::FrameSeen { .. } | VideoSignal::FecBlock(_) | VideoSignal::FecStatus(_)
    )
}

struct ReceiveBatchCtx<'a> {
    shared: &'a VideoShared,
    direct: Option<&'a mut Direct>,
    signals: &'a mut Vec<VideoSignal>,
    trace: &'a mut Option<PacketTrace>,
    staged: &'a mut StagedChunks,
    last_published_stats: &'a mut Option<VideoStats>,
}

/// [`receive_batch`] with each datagram's own arrival where the receive has one.
/// A zero count services a reorder deadline through the same sink and decoder path.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn receive_batch_stamped<'b>(
    shared: &VideoShared,
    direct: Option<&mut Direct>,
    signals: &mut Vec<VideoSignal>,
    count: usize,
    datagram_at: impl Fn(usize) -> &'b [u8],
    arrival_at: impl Fn(usize) -> Option<u64>,
    trace: &mut Option<PacketTrace>,
    staged: &mut StagedChunks,
    route_signals: impl FnMut(&mut Vec<VideoSignal>),
) -> Option<u64> {
    let mut last_published_stats = None;
    receive_batch_stamped_inner(
        ReceiveBatchCtx {
            shared,
            direct,
            signals,
            trace,
            staged,
            last_published_stats: &mut last_published_stats,
        },
        count,
        TestBatch(datagram_at, arrival_at, std::marker::PhantomData),
        route_signals,
    )
}

/// The socket lends one slot at a time. Tracing reads it before any in-place work.
trait BatchPackets {
    fn packet(&mut self, index: usize, writable: bool) -> (ReceiveDatagram<'_>, Option<u64>);
}

impl BatchPackets for &mut net::BatchReceiver {
    fn packet(&mut self, index: usize, writable: bool) -> (ReceiveDatagram<'_>, Option<u64>) {
        let arrival = self.arrival_us(index);
        let packet = if writable {
            ReceiveDatagram::Slot(self.datagram_mut(index))
        } else {
            ReceiveDatagram::Shared(self.datagram(index))
        };
        (packet, arrival)
    }
}

#[cfg(test)]
struct TestBatch<'a, F, G>(F, G, std::marker::PhantomData<&'a [u8]>);

#[cfg(test)]
impl<'a, F: Fn(usize) -> &'a [u8], G: Fn(usize) -> Option<u64>> BatchPackets
    for TestBatch<'a, F, G>
{
    fn packet(&mut self, index: usize, _: bool) -> (ReceiveDatagram<'_>, Option<u64>) {
        (ReceiveDatagram::Shared(self.0(index)), self.1(index))
    }
}

fn receive_batch_stamped_inner(
    ctx: ReceiveBatchCtx<'_>,
    count: usize,
    mut packets: impl BatchPackets,
    mut route_signals: impl FnMut(&mut Vec<VideoSignal>),
) -> Option<u64> {
    let ReceiveBatchCtx {
        shared,
        mut direct,
        signals,
        trace,
        staged,
        last_published_stats,
    } = ctx;
    let mut next = 0;
    // An idle timeout and a resumed drain both process only buffered packets.
    // Keep their original clock even across a blocking direct submission.
    let mut resume_at = (count == 0).then(now_us);
    loop {
        let deadline;
        {
            let mut receiver = lock(&shared.receiver);
            if direct.is_none() {
                shared.returns.take_into(&mut receiver);
            }
            if let Some(d) = direct.as_deref_mut() {
                d.settle(&mut receiver, shared, signals);
            }
            let reanchor_disabled =
                receiver.config().format & crate::video::VIDEO_FORMAT_MASK_PYROWAVE != 0
                    || !receiver.config().sunshine();
            let mut section_us = None;
            let mut section_ended = signals.iter().any(ends_section);
            let mut recovery_anchor = None;
            while !section_ended && (next < count || resume_at.is_some()) {
                let before = signals.len();
                let drops_before = receiver.stats().frame_drops;
                let mut sink = Sink {
                    shared,
                    direct: direct.as_deref_mut(),
                    staged: Some(&mut *staged),
                    signals: &mut *signals,
                    recovery_anchor: None,
                    frame_completed: false,
                };
                let (packet, now) = if let Some(now) = resume_at.take() {
                    (None, now)
                } else {
                    let (datagram, arrival) = packets.packet(next, receiver.can_decrypt_in_slot());
                    next += 1;
                    let now = arrival.unwrap_or_else(|| *section_us.get_or_insert_with(now_us));
                    if let Some(trace) = trace.as_mut() {
                        trace.push(now, datagram.as_ref());
                    }
                    (Some(datagram), now)
                };
                if receiver.receive_step(packet, now, next == count, count == 0, &mut sink) {
                    resume_at = Some(now);
                }
                recovery_anchor = sink.recovery_anchor;
                let frame_completed = sink.frame_completed;
                let drops_after = receiver.stats().frame_drops;
                if drops_after != drops_before
                    && shared.reanchor_poll(
                        drops_after,
                        reanchor_disabled,
                        recovery_anchor,
                        receiver.last_drop_boundary(),
                    )
                {
                    signals.push(VideoSignal::RetryIdr);
                }
                section_ended = frame_completed || signals[before..].iter().any(ends_section);
                if let Some(d) = direct.as_deref_mut() {
                    if !d.rfi_cleared && !d.decoder.recovers_with_rfi() {
                        receiver.recover_with_idr_only();
                        d.rfi_cleared = true;
                    }
                    if !d.ready.is_empty() {
                        break;
                    }
                }
            }
            let stats = receiver.stats();
            deadline = receiver.reorder_deadline_us();
            // Advance an expired deadline, but don't ask for another IDR when this
            // section handed off a repair. Decoder admission still controls the lift.
            if shared.reanchor_active.load(Ordering::Acquire)
                && shared.reanchor_poll(stats.frame_drops, reanchor_disabled, None, None)
                && recovery_anchor.is_none()
            {
                signals.push(VideoSignal::RetryIdr);
            }
            shared.publish_stats(stats, last_published_stats);
        }
        // Outside the lock.
        let finished = next >= count && resume_at.is_none();
        if let Some(d) = direct.as_deref_mut().filter(|d| !d.ready.is_empty()) {
            // Flush urgent signals (TransportFeedback, RequestIdr, InvalidateFrames) before
            // decoder submission can block waiting for an input buffer, then flush any decoder-
            // confirmed LTR acks emitted by `d.submit`.
            if !signals.is_empty() {
                route_signals(signals);
            }
            d.submit(shared, signals);
            if !signals.is_empty() {
                route_signals(signals);
            }
            if finished && !d.needs_settle() {
                return deadline;
            }
            continue;
        }
        if finished {
            // The chunks behind the batch's last frame, ahead of the signals so the decoder
            // starts on them first.
            let dropped = shared.queue.offer_staged(staged);
            shared.counters.count_chunks_dropped(dropped);
        }
        route_signals(signals);
        if finished {
            return deadline;
        }
    }
}

fn decoder_thread(
    decoder: Box<dyn VideoDecoder>,
    shared: Arc<VideoShared>,
    control: ControlHandle,
    refresh: KeyFrameRequests,
) -> Box<dyn VideoDecoder> {
    decode_loop(decoder, &shared, refresh, |signals| {
        route(&control, signals)
    })
}

/// The decoder thread's loop, with the routing of the receiver's signals left to the caller.
fn decode_loop(
    mut decoder: Box<dyn VideoDecoder>,
    shared: &VideoShared,
    mut refresh: KeyFrameRequests,
    mut route_signals: impl FnMut(&mut Vec<VideoSignal>),
) -> Box<dyn VideoDecoder> {
    let mut signals = Vec::new();
    // Chunk batches go back to the queue with the next wait or frame, in one lock. A wait can
    // leave it one shy of RETURN_BATCH and add a full POP_BATCH run before the next wait.
    let mut returned: Vec<ChunkBatch> = Vec::with_capacity(RETURNED_CAPACITY);
    // The consecutive early chunks one wait took under one lock, handed to the decoder as runs.
    let mut drained: Vec<ChunkBatch> = Vec::with_capacity(POP_BATCH);
    let mut backlog = Backlog::default();
    // A key frame was skipped: the next decoded frame stands in for it.
    let mut skipped_idr = false;
    // The receiver recovers with key frames only (`recover_with_idr_only`, which stays so).
    let mut idr_only = false;
    loop {
        // A held key frame request wakes the thread when it falls due, frames or not.
        let deadline = refresh
            .held_until_us()
            .map(|due| Instant::now() + Duration::from_micros(due.saturating_sub(now_us())));
        let (frame, behind) =
            match shared
                .queue
                .wait_batch(&mut returned, &mut drained, POP_BATCH, deadline)
            {
                Waited::Chunks {
                    behind,
                    cancel_generation,
                } => {
                    // No frame is among a run, so every chunk of it shares one count. Fewer than
                    // two frames behind a chunk never make its frame one to skip.
                    let skip = behind >= 2
                        && decoder.intra_only()
                        && backlog.skips_chunk(behind, now_us());
                    for batch in drained.drain(..) {
                        // A flush or shutdown overtook the drained run while the decoder handled an
                        // earlier batch: stop dispatching it and hand its buffers back untouched.
                        if shared.queue.cancel_generation() != cancel_generation {
                            returned.push(batch);
                            continue;
                        }
                        if skip {
                            shared
                                .counters
                                .chunks_skipped
                                .fetch_add(batch.len() as u64, Ordering::Relaxed);
                        } else {
                            let taken = decoder.chunk_batch(&batch);
                            let taken = taken.clamp(0, batch.len() as i32) as usize;
                            if taken < batch.len() {
                                shared.counters.count_chunks_dropped(batch.len() - taken);
                            }
                        }
                        returned.push(batch);
                    }
                    continue;
                }
                Waited::Frame(frame, behind) => (frame, behind),
                Waited::Shutdown => break,
                Waited::TimedOut => {
                    if refresh.request(false, now_us) {
                        let mut sink = Sink {
                            shared,
                            direct: None,
                            staged: None,
                            signals: &mut signals,
                            recovery_anchor: None,
                            frame_completed: false,
                        };
                        lock(&shared.receiver).request_decoder_refresh(&mut sink);
                        route_signals(&mut signals);
                    }
                    continue;
                }
            };
        // With nothing queued behind the frame this costs one comparison.
        if behind >= 1 && decoder.intra_only() && backlog.skips(behind, now_us()) {
            decoder.skip(&frame);
            shared
                .counters
                .frames_skipped
                .fetch_add(1, Ordering::Relaxed);
            skipped_idr |= frame.frame_type == FrameType::Idr;
            shared.returns.give(frame);
            continue;
        }
        if !decoder.intra_only() && !shared.reanchor_admit(&frame) {
            shared
                .counters
                .reanchor_held
                .fetch_add(1, Ordering::Relaxed);
            shared.returns.give(frame);
            route_signals(&mut signals);
            continue;
        }
        let status = shared.submitted(|| decoder.submit(&frame));
        let need_idr = status == DecodeStatus::NeedIdr;
        let decoded_idr = status == DecodeStatus::Ok
            && (std::mem::take(&mut skipped_idr) || frame.frame_type == FrameType::Idr);
        if status == DecodeStatus::Ok && frame.ltr {
            signals.push(VideoSignal::FrameReceived {
                frame: frame.number,
                ltr: true,
            });
        }
        if need_idr {
            skipped_idr = false;
            shared.counters.need_idr.fetch_add(1, Ordering::Relaxed);
        }
        if decoded_idr {
            refresh.key_frame_decoded(frame.number, &mut signals);
        }
        let request_idr = refresh.request(need_idr, now_us);
        // Asked after each frame: a decoder replaced mid-stream may not recover with RFI.
        let lost_rfi = !idr_only && !decoder.recovers_with_rfi();
        // Most frames tell the receiver nothing and leave its lock to the receive thread.
        if request_idr || decoded_idr || lost_rfi {
            let mut receiver = lock(&shared.receiver);
            if request_idr {
                let mut sink = Sink {
                    shared,
                    direct: None,
                    staged: None,
                    signals: &mut signals,
                    recovery_anchor: None,
                    frame_completed: false,
                };
                receiver.request_decoder_refresh(&mut sink);
            }
            if decoded_idr {
                receiver.frame_decoded(FrameType::Idr);
            }
            if lost_rfi {
                receiver.recover_with_idr_only();
                idr_only = true;
            }
        }
        // The receiver's statistics change only as datagrams arrive, which publishes them
        // itself, and the frame goes back without the receiver's lock.
        shared.returns.give(frame);
        route_signals(&mut signals);
    }
    decoder
}

#[cfg(test)]
mod alloc_tests;

#[cfg(test)]
mod tests;
