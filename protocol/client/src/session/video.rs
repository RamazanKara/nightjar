//! The video stream's threads: UDP receive with pings and the startup timeouts, the bounded
//! decode-unit queue (15 frames unless the session sets fewer) and its decoder thread (or
//! direct submission on the receive thread), and the routing of [`VideoSignal`]s to the control stream.
//!
//! Ported from moonlight-common-c's `VideoStream.c` and the queue handling of
//! `VideoDepacketizer.c` (GPL-3.0, Cameron Gutman and contributors).

mod queue;
mod refresh;
mod sink;

use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(test)]
use std::sync::Condvar;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub use queue::{FrameQueue, Item, StagedChunks, Waited, DECODE_UNIT_QUEUE_BOUND};
#[cfg(test)]
pub use queue::{decode_queue_bound, Chunk};
use queue::{Backlog, FrameReturns, RETURN_BATCH};
use refresh::KeyFrameRequests;
use sink::{Direct, Sink};

use super::net::{self, NextSocket, PingHandle, Pinger, REBIND_WAIT};
use super::shared::{join_bounded, TEARDOWN_JOIN_BUDGET};
use super::trace::{PacketTrace, Stream};
use super::{error, now_us, DecodeStatus, Shared, VideoDecoder};
use crate::control::driver::ControlHandle;
#[cfg(test)]
use crate::video::Frame;
use crate::video::{FrameType, VideoReceiver, VideoSignal};

/// No video packet, or no complete key frame after the first packet, for this long ends the
/// stream (`FIRST_FRAME_TIMEOUT_SEC`).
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

/// State the receive thread, the decoder thread and the control thread share.
pub struct VideoShared {
    pub receiver: Mutex<VideoReceiver>,
    /// The receiver's counters, published after each datagram and decode so that reading the
    /// stream's statistics needs no receiver lock.
    pub stats: Mutex<crate::video::VideoStats>,
    pub queue: FrameQueue,
    pub counters: VideoCounters,
    /// `receivedFullFrame`: a key frame was reassembled.
    key_frame: AtomicBool,
    /// Frames the decoder thread is done with ([`FrameReturns`]).
    returns: FrameReturns,
    /// Post-loss re-anchor gate: holds concealed inter frames until an IDR or honoured LTR
    /// recovery anchor (`Frame::after_invalidation`), with a 500 ms IDR backstop.
    pub(super) reanchor: Mutex<nightjar_policy::reanchor_gate::ReanchorGate>,
    /// Lock-free mirror of `reanchor.is_holding()` so clean streams pay zero mutex overhead.
    pub(super) reanchor_active: AtomicBool,
}

impl VideoShared {
    #[cfg(test)]
    pub fn new(receiver: VideoReceiver) -> Self {
        Self::with_queue_bound(receiver, DECODE_UNIT_QUEUE_BOUND)
    }

    /// With a decode-unit queue of at most [`decode_queue_bound`]`(bound)` frames.
    pub fn with_queue_bound(receiver: VideoReceiver, bound: usize) -> Self {
        let initial_drops = receiver.stats().frame_drops;
        Self {
            stats: Mutex::new(receiver.stats()),
            receiver: Mutex::new(receiver),
            queue: FrameQueue::with_bound(bound),
            counters: VideoCounters::default(),
            key_frame: AtomicBool::new(false),
            returns: FrameReturns::new(),
            reanchor: Mutex::new(nightjar_policy::reanchor_gate::ReanchorGate::new(
                initial_drops,
            )),
            reanchor_active: AtomicBool::new(false),
        }
    }

    /// Checks whether `frame` may be submitted to the decoder under [`Self::reanchor`].
    /// Clean streams take the lock-free fast path (`!reanchor_active`).
    pub(super) fn reanchor_admit(&self, frame: &crate::video::Frame) -> bool {
        if !self.reanchor_active.load(Ordering::Acquire) {
            return true;
        }
        use nightjar_policy::reanchor_gate::{FrameMarks, GateVerdict};
        let mut marks = 0u32;
        if frame.frame_type == FrameType::Idr {
            marks |= FrameMarks::IDR;
        }
        if frame.after_invalidation {
            marks |= FrameMarks::RECOVERY_ANCHOR;
        }
        let mut gate = lock(&self.reanchor);
        let verdict = gate.on_decoded(marks, frame.frame_type == FrameType::Idr, now_us() / 1000);
        self.reanchor_active
            .store(gate.is_holding(), Ordering::Release);
        verdict == GateVerdict::Present
    }

    /// Polls [`Self::reanchor`] against network `frame_drops` and the 500 ms backstop. Returns
    /// `true` when the overdue backstop requires escalating to an IDR request.
    ///
    /// When `same_call_recovery` is `Some((is_idr, after_invalidation))`, the very same
    /// `VideoReceiver::receive` call that observed the drop also enqueued a recovery anchor;
    /// folding that anchor under the gate lock prevents arming *after* the decoder already
    /// consumed the anchor.
    pub(super) fn reanchor_poll(
        &self,
        frame_drops: u64,
        disabled: bool,
        same_call_recovery: Option<(bool, bool)>,
    ) -> bool {
        if disabled {
            return false;
        }
        let now_ms = now_us() / 1000;
        let mut gate = lock(&self.reanchor);
        let prev_arms = gate.arms();
        let want_idr = gate.poll(frame_drops, now_ms);
        if let Some((is_idr, after_invalidation)) = same_call_recovery {
            use nightjar_policy::reanchor_gate::FrameMarks;
            let mut marks = 0u32;
            if is_idr {
                marks |= FrameMarks::IDR;
            }
            if after_invalidation {
                marks |= FrameMarks::RECOVERY_ANCHOR;
            }
            let _ = gate.on_decoded(marks, is_idr, now_ms);
        }
        let holding = gate.is_holding();
        let overdue_backstop = want_idr && gate.arms() == prev_arms && holding;
        drop(gate);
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
    let urgent = signals.iter().any(|s| {
        matches!(
            s,
            VideoSignal::RequestIdr
                | VideoSignal::InvalidateFrames { .. }
                | VideoSignal::FrameReceived { ltr: true, .. }
                | VideoSignal::TransportFeedback(_)
        )
    });
    control.push_video_signals(Instant::now(), signals, urgent);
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

impl VideoStream {
    /// Starts the receive thread (and the decoder thread without direct submission), then
    /// the pings. The decoder is set up and started.
    pub fn start(
        start: VideoStart,
        decoder: Box<dyn VideoDecoder>,
        shared: Arc<VideoShared>,
        session: Arc<Shared>,
        control: ControlHandle,
    ) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (mut direct_guard, mut queued_guard) = if start.direct_submit {
            (
                DecoderCleanupGuard::new(decoder),
                DecoderCleanupGuard::empty(),
            )
        } else {
            (
                DecoderCleanupGuard::empty(),
                DecoderCleanupGuard::new(decoder),
            )
        };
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
        let receive_control = control.clone();
        let receive_shared = shared.clone();
        let receive_stop = stop.clone();
        let receive_session = session.clone();
        let direct_submit = start.direct_submit;
        let coalescing = start.receive_coalescing;
        let fps = start.fps;
        if !session.decode_priority {
            session.log("Decode priority is off for this stream (setting or switch)");
        }
        stream.receive = Some(
            std::thread::Builder::new()
                .name("VideoRecv".into())
                .spawn(move || {
                    let direct = direct_guard
                        .take()
                        .map(|d| Direct::new(d, KeyFrameRequests::new(fps)));
                    receive_session.prioritize_receive_thread(direct_submit);
                    receive_thread(
                        socket,
                        next_socket,
                        receive_shared,
                        receive_session,
                        receive_control,
                        receive_stop,
                        direct,
                        coalescing,
                    )
                })?,
        );
        if queued_guard.is_armed() {
            let refresh = KeyFrameRequests::new(fps);
            let decode_session = session.clone();
            stream.decode = Some(
                std::thread::Builder::new()
                    .name("VideoDec".into())
                    .spawn(move || {
                        // Armed above before the spawn; an empty guard hands back no decoder
                        // instead of panicking the thread (a panic aborts the release build).
                        let decoder = match queued_guard.take() {
                            Some(decoder) => decoder,
                            None => {
                                decode_session.warn(
                                    "SEVERE: the decode thread started without a decoder; \
                                     abandoning this stream's video",
                                );
                                return None;
                            }
                        };
                        decode_session.prioritize_decode_thread();
                        Some(decoder_thread(decoder, shared, control, refresh))
                    })?,
            );
        }
        stream.pinger = Some(Pinger::start(
            "VideoPing",
            &start.socket,
            start.target,
            start.ping_payload,
        )?);
        Ok(stream)
    }

    /// Moves the pings to another socket, for a roam.
    pub fn ping_handle(&self) -> Option<PingHandle> {
        self.pinger.as_ref().map(Pinger::handle)
    }

    fn shutdown_inner(&mut self, deadline: Instant) -> Option<Box<dyn VideoDecoder>> {
        self.stop.store(true, Ordering::Release);
        self.shared.queue.shutdown();
        if let Some(mut pinger) = self.pinger.take() {
            pinger.stop();
        }
        let session = self.session.clone();
        let log = |line: &str| session.warn(line);
        let mut decoder = None;
        if let Some(thread) = self.receive.take()
            && let Some(joined) = join_bounded(thread, "VideoRecv", deadline, &log)
        {
            decoder = joined;
        }
        if let Some(thread) = self.decode.take()
            && let Some(Some(joined)) = join_bounded(thread, "VideoDec", deadline, &log)
        {
            decoder = Some(joined);
        }
        // A thread abandoned at the deadline hands back nothing here, so the decoder it
        // still holds is never stopped or cleaned up from this side.
        decoder
    }

    /// Stops and joins the threads and returns the decoder for `stop` and `cleanup`.
    pub fn stop(mut self) -> Option<Box<dyn VideoDecoder>> {
        self.shutdown_inner(Instant::now() + TEARDOWN_JOIN_BUDGET)
    }

    /// As [`Self::stop`], under the caller's teardown deadline.
    pub(super) fn stop_until(mut self, deadline: Instant) -> Option<Box<dyn VideoDecoder>> {
        self.shutdown_inner(deadline)
    }
}

impl Drop for VideoStream {
    fn drop(&mut self) {
        if let Some(mut decoder) = self.shutdown_inner(Instant::now() + TEARDOWN_JOIN_BUDGET) {
            decoder.stop();
            decoder.cleanup();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn receive_thread(
    mut socket: UdpSocket,
    next_socket: Arc<NextSocket>,
    shared: Arc<VideoShared>,
    session: Arc<Shared>,
    control: ControlHandle,
    stop: Arc<AtomicBool>,
    mut direct: Option<Direct>,
    coalescing: bool,
) -> Option<Box<dyn VideoDecoder>> {
    let mut signals = Vec::new();
    let waiting_since = Instant::now();
    let mut first_data: Option<Instant> = None;
    let (encrypted, max_datagram) = {
        let receiver = lock(&shared.receiver);
        let encrypted = receiver.config().encryption_key.is_some();
        (encrypted, receiver.max_datagram_size())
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
    while !stop.load(Ordering::Acquire) {
        if let Some(trace) = trace.as_mut() {
            trace.waiting();
        }
        let received = batch.receive(&socket);
        // Whatever that receive returned: a refusal followed by a timeout or a failure.
        if let Some(e) = batch.take_fallback() {
            session.log(&format!("Video receive takes one datagram per call from now on: {e}"));
        }
        let count = match received {
            Ok(0) => {
                if let Some(next) = next_socket.take() {
                    session.log("Video moved to the roam's new socket");
                    socket = next;
                }
                // A direct decoder's held key frame request, due with no frame to carry it.
                if let Some(direct) = direct.as_mut()
                    && direct.send_held(&shared, &mut signals)
                {
                    route(&control, &mut signals);
                }
                if first_data.is_none() && waiting_since.elapsed() >= FIRST_FRAME_TIMEOUT {
                    session.log(&format!(
                        "Terminating connection due to lack of video traffic (local={:?}, peer={:?})",
                        socket.local_addr().ok(),
                        socket.peer_addr().ok(),
                    ));
                    session.terminate(error::NO_VIDEO_TRAFFIC);
                    break;
                }
                if let Some(first) = first_data
                    && !shared.key_frame.load(Ordering::Relaxed)
                    && first.elapsed() >= FIRST_FRAME_TIMEOUT
                {
                    session.log("Terminating connection due to lack of a successful video frame");
                    session.terminate(error::NO_VIDEO_FRAME);
                    break;
                }
                continue;
            }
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
                session.terminate(e.raw_os_error().unwrap_or(-1));
                break;
            }
        };
        session.received((0..count).map(|i| batch.length(i)).sum());
        let first = *first_data.get_or_insert_with(|| {
            session.log(&format!(
                "Received first video packet after {} ms",
                waiting_since.elapsed().as_millis()
            ));
            Instant::now()
        });
        if !shared.key_frame.load(Ordering::Relaxed) && first.elapsed() >= FIRST_FRAME_TIMEOUT {
            session.log("Terminating connection due to lack of a successful video frame");
            session.terminate(error::NO_VIDEO_FRAME);
            break;
        }
        receive_batch_stamped(
            &shared,
            direct.as_mut(),
            &mut signals,
            count,
            |i| batch.datagram(i),
            |i| batch.arrival_us(i),
            &mut trace,
            &mut staged,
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

/// [`receive_batch`] with each datagram's own arrival where the receive has one.
#[allow(clippy::too_many_arguments)]
fn receive_batch_stamped<'b>(
    shared: &VideoShared,
    mut direct: Option<&mut Direct>,
    signals: &mut Vec<VideoSignal>,
    count: usize,
    datagram_at: impl Fn(usize) -> &'b [u8],
    arrival_at: impl Fn(usize) -> Option<u64>,
    trace: &mut Option<PacketTrace>,
    staged: &mut StagedChunks,
    mut route_signals: impl FnMut(&mut Vec<VideoSignal>),
) {
    let mut next = 0;
    loop {
        {
            let mut receiver = lock(&shared.receiver);
            shared.returns.take_into(&mut receiver);
            if let Some(d) = direct.as_deref_mut() {
                d.settle(&mut receiver, shared, signals);
            }
            let reanchor_disabled = receiver.config().format
                & crate::video::VIDEO_FORMAT_MASK_PYROWAVE
                != 0
                || !receiver.config().sunshine();
            let mut section_us = None;
            let mut section_ended = signals.iter().any(ends_section);
            while !section_ended && next < count {
                let datagram = datagram_at(next);
                let arrival = arrival_at(next);
                next += 1;
                let now = arrival.unwrap_or_else(|| *section_us.get_or_insert_with(now_us));
                if let Some(trace) = trace.as_mut() {
                    trace.push(now, datagram);
                }
                let before = signals.len();
                let drops_before = receiver.stats().frame_drops;
                let mut sink = Sink {
                    shared,
                    direct: direct.as_deref_mut(),
                    staged: Some(&mut *staged),
                    signals: &mut *signals,
                    recovery_anchor: None,
                };
                receiver.receive(datagram, now, &mut sink);
                let recovery_anchor = sink.recovery_anchor;
                let drops_after = receiver.stats().frame_drops;
                if drops_after != drops_before
                    && shared.reanchor_poll(drops_after, reanchor_disabled, recovery_anchor)
                {
                    signals.push(VideoSignal::RequestIdr);
                }
                section_ended = signals[before..].iter().any(ends_section);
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
            if shared.reanchor_active.load(Ordering::Acquire)
                && shared.reanchor_poll(stats.frame_drops, reanchor_disabled, None)
            {
                signals.push(VideoSignal::RequestIdr);
            }
            shared
                .counters
                .decoder_drops
                .store(stats.decoder_drops, Ordering::Relaxed);
            *lock(&shared.stats) = stats;
        }
        // Outside the lock.
        if let Some(d) = direct.as_deref_mut().filter(|d| !d.ready.is_empty()) {
            // Flush urgent signals (LTR acks, TransportFeedback, RequestIdr) before decoder
            // submission can block waiting for an input buffer.
            if !signals.is_empty() {
                route_signals(signals);
            }
            d.submit(shared);
            if next >= count && !d.needs_settle() {
                d.hand_back_done(shared);
                break;
            }
            continue;
        }
        if next >= count {
            // The chunks behind the batch's last frame, ahead of the signals so the decoder
            // starts on them first.
            let dropped = shared.queue.offer_staged(staged);
            shared.counters.count_chunks_dropped(dropped);
        }
        route_signals(signals);
        if next >= count {
            break;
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
    // Chunk buffers go back to the queue with the next wait, in one lock.
    let mut returned: Vec<Vec<u8>> = Vec::with_capacity(RETURN_BATCH);
    let mut backlog = Backlog::default();
    // A key frame was skipped: the next decoded frame stands in for it.
    let mut skipped_idr = false;
    // The receiver recovers with key frames only (`recover_with_idr_only`, which stays so).
    let mut idr_only = false;
    loop {
        // A held key frame request wakes the thread when it falls due, frames or not.
        let deadline = refresh.held_until_us().map(|due| {
            Instant::now() + Duration::from_micros(due.saturating_sub(now_us()))
        });
        let (item, behind) = match shared.queue.wait_behind(&mut returned, deadline) {
            Waited::Item(item, behind) => (item, behind),
            Waited::Shutdown => break,
            Waited::TimedOut => {
                if refresh.request(false, now_us) {
                    let mut sink = Sink {
                        shared,
                        direct: None,
                        staged: None,
                        signals: &mut signals,
                        recovery_anchor: None,
                    };
                    lock(&shared.receiver).request_decoder_refresh(&mut sink);
                    route_signals(&mut signals);
                }
                continue;
            }
        };
        let frame = match item {
            Item::Chunk(chunk) => {
                // Fewer than two frames behind a chunk never make its frame one to skip.
                if behind >= 2 && decoder.intra_only() && backlog.skips_chunk(behind, now_us()) {
                    shared.counters.chunks_skipped.fetch_add(1, Ordering::Relaxed);
                } else {
                    decoder.chunk(chunk.first, chunk.flags, &chunk.data);
                }
                returned.push(chunk.data);
                continue;
            }
            Item::Frame(frame) => frame,
        };
        // With nothing queued behind the frame this costs one comparison.
        if behind >= 1 && decoder.intra_only() && backlog.skips(behind, now_us()) {
            decoder.skip(&frame);
            shared.counters.frames_skipped.fetch_add(1, Ordering::Relaxed);
            skipped_idr |= frame.frame_type == FrameType::Idr;
            shared.returns.give(frame);
            continue;
        }
        if !decoder.intra_only() && !shared.reanchor_admit(&frame) {
            shared.counters.reanchor_held.fetch_add(1, Ordering::Relaxed);
            shared.returns.give(frame);
            route_signals(&mut signals);
            continue;
        }
        shared.counters.submitted.fetch_add(1, Ordering::Relaxed);
        let status = decoder.submit(&frame);
        let need_idr = status == DecodeStatus::NeedIdr;
        let decoded_idr = status == DecodeStatus::Ok
            && (std::mem::take(&mut skipped_idr) || frame.frame_type == FrameType::Idr);
        if need_idr {
            skipped_idr = false;
            shared.counters.need_idr.fetch_add(1, Ordering::Relaxed);
        }
        if decoded_idr {
            refresh.key_frame_decoded();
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
