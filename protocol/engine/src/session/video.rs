//! Video pipeline for direct and queued submission, decoder feedback and loss recovery.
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
pub(crate) mod sink;

#[cfg(test)]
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
pub(crate) use refresh::KeyFrameRequests;
pub(crate) use sink::{Direct, Sink};

use super::{DecodeStatus, Shared, Timeline, VideoDecoder, now_us};
use crate::video::{Frame, FrameType, VideoSignal, VideoSink, VideoStats};

#[cfg(test)]
use super::{net, video_recv::*};
#[cfg(test)]
use crate::video::VideoReceiver;

/// Feedback from the decoder to its frame source. The transport selects a concrete source
/// once at startup. Clean inter frames do not need the lock or a call back into the source.
pub(crate) trait DecoderFeedback {
    fn stats(&self) -> VideoStats;
    fn frame_decoded(&mut self, kind: FrameType);
    fn request_decoder_refresh(&mut self, sink: &mut impl VideoSink);
    fn recover_with_idr_only(&mut self);
    fn recycle(&mut self, frame: Frame);
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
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
    pub(crate) fn count_chunks_dropped(&self, dropped: usize) {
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
pub(crate) struct VideoPipeline<R> {
    pub receiver: Mutex<R>,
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
    pub(crate) key_frame: AtomicBool,
    /// Frames the decoder thread is done with ([`FrameReturns`]).
    pub(crate) returns: FrameReturns,
    /// Post-loss re-anchor gate: holds concealed inter frames until an IDR or honoured LTR
    /// recovery anchor (`Frame::after_invalidation`), with a 500 ms IDR backstop.
    pub(super) reanchor: Mutex<ReanchorState>,
    /// Lock-free mirror of `reanchor.gate.is_holding()` so clean streams pay zero mutex overhead.
    pub(crate) reanchor_active: AtomicBool,
    /// The launch that ends with this stream's first frame, and where its line is logged.
    pub(crate) launch: Option<(Arc<Timeline>, Arc<Shared>)>,
}

impl<R: DecoderFeedback> VideoPipeline<R> {
    #[cfg(test)]
    pub fn new(receiver: R) -> Self {
        Self::with_queue_bound(receiver, DECODE_UNIT_QUEUE_BOUND)
    }

    /// Logs `launch` once the decoder took the first frame.
    pub(crate) fn with_launch(mut self, launch: Arc<Timeline>, session: Arc<Shared>) -> Self {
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
    pub fn with_queue_bound(receiver: R, bound: usize) -> Self {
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
    pub(crate) fn publish_stats(&self, stats: VideoStats, previous: &mut Option<VideoStats>) {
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

    pub(crate) fn stats(&self) -> VideoStats {
        self.snapshot(lock(&self.stats))
    }

    pub(crate) fn try_stats(&self) -> Option<VideoStats> {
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
    pub(crate) fn reanchor_poll(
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

pub(crate) type DecoderCleanupGuard = super::shared::CleanupGuard<Box<dyn VideoDecoder>>;

/// Spawn the queued decoder. A direct decoder stays on the receive thread.
pub(crate) fn start_decoder<R: DecoderFeedback + Send + 'static>(
    mut guard: DecoderCleanupGuard,
    shared: Arc<VideoPipeline<R>>,
    session: Arc<Shared>,
    refresh: KeyFrameRequests,
    route_signals: impl FnMut(&mut Vec<VideoSignal>) + Send + 'static,
) -> std::io::Result<JoinHandle<Option<Box<dyn VideoDecoder>>>> {
    std::thread::Builder::new().name("VideoDec".into()).spawn(move || {
        let decoder = guard.take()?;
        session.prioritize_decode_thread();
        shared.queue.started();
        Some(decode_loop(decoder, &shared, refresh, route_signals))
    })
}

/// The decoder thread's loop, with the routing of the receiver's signals left to the caller.
fn decode_loop<R: DecoderFeedback>(
    mut decoder: Box<dyn VideoDecoder>,
    shared: &VideoPipeline<R>,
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
