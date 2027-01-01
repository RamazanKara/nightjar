//! Direct-submit video decoder state, receiver sink adapter and FEC status conversion.

use std::sync::atomic::Ordering;

use super::super::{DecodeStatus, VideoDecoder, now_us};
use super::queue::StagedChunks;
use super::refresh::KeyFrameRequests;
use super::{DecoderFeedback, VideoPipeline, lock};
use crate::video::{Frame, FrameType, VideoSignal, VideoSink};

/// A slow direct submission stops the socket reader too. Only report transitions
/// to the control thread, so reading packets normally never takes its lock.
pub(crate) struct Progress {
    period_us: u64,
    overrun_us: u64,
    stamped: bool,
    behind: bool,
}

impl Progress {
    pub(crate) fn new(fps: i32) -> Self {
        let fps = if fps > 0 { fps as u64 } else { 60 };
        Self {
            period_us: 1_000_000 / fps,
            overrun_us: 0,
            stamped: false,
            behind: false,
        }
    }

    pub(crate) fn received(&mut self, queued_us: Option<u64>) -> Option<bool> {
        self.stamped = queued_us.is_some();
        if self.stamped {
            self.overrun_us = 0;
        }
        let age = queued_us.unwrap_or(self.overrun_us);
        let behind = age > 50_000;
        (std::mem::replace(&mut self.behind, behind) != behind).then_some(behind)
    }

    // Without kernel timestamps the receive loop stamped the completed frame
    // itself. Charge only time away from reading, never a wait for more packets.
    fn submitted(&mut self, completed_us: u64, now: impl FnOnce() -> u64) {
        if !self.stamped {
            let away = now().saturating_sub(completed_us);
            self.overrun_us = self
                .overrun_us
                .saturating_add(away)
                .saturating_sub(self.period_us);
        }
    }
}

/// The decoder when it runs on the receive thread (`CAPABILITY_DIRECT_SUBMIT`): the frames the
/// receiver completed, submitted once its lock is released, and the feedback that waits for
/// the next lock.
pub(crate) struct Direct {
    pub(crate) decoder: Box<dyn VideoDecoder>,
    pub(crate) progress: Option<Progress>,
    pub(crate) ready: Vec<Frame>,
    decoded_key_frame: bool,
    need_refresh: bool,
    pub(crate) rfi_cleared: bool,
    refresh: KeyFrameRequests,
    pub(crate) done: Vec<Frame>,
}

impl Direct {
    pub(crate) fn new(decoder: Box<dyn VideoDecoder>, refresh: KeyFrameRequests) -> Self {
        Self {
            decoder,
            progress: None,
            ready: Vec::new(),
            decoded_key_frame: false,
            need_refresh: false,
            rfi_cleared: false,
            refresh,
            done: Vec::new(),
        }
    }

    /// The receive thread owns both ends here. No batch can overtake
    /// an IDR assembled while the decoder was opening.
    pub(crate) fn submit_opening(
        &mut self,
        shared: &VideoPipeline<impl DecoderFeedback>,
        staged: &mut StagedChunks,
        signals: &mut Vec<VideoSignal>,
    ) {
        shared
            .queue
            .flush_staged_into(Some(staged), |frame| self.ready.push(frame));
        shared.queue.started();
        let bound = shared.queue.bound();
        let mut refresh = false;
        if self.ready.len() > bound
            && let Some(skip) = self
                .ready
                .iter()
                .rposition(|f| f.frame_type == FrameType::Idr)
        {
            self.done.extend(self.ready.drain(..skip));
            // An asynchronous decoder owns everything it accepts. Before
            // handing off a stale chain, keep its IDR for the first picture
            // and replace the dependent frames with a fresh reference.
            let mut skipped = skip;
            if self.ready.len() > bound
                && let [first, .., last] = self.ready.as_slice()
                && std::time::Duration::from_micros(
                    last.receive_time_us.saturating_sub(first.receive_time_us),
                ) >= super::queue::OPENING_CATCH_UP
            {
                skipped += self.ready.len() - 1;
                self.done.extend(self.ready.drain(1..));
                refresh = true;
            }
            shared
                .counters
                .frames_skipped
                .fetch_add(skipped as u64, Ordering::Relaxed);
        }
        self.submit(shared, signals);
        if refresh && !self.need_refresh {
            self.need_refresh = self.refresh.request(true, now_us);
        }
        self.settle(&mut *lock(&shared.receiver), shared, signals);
    }

    /// Submits the ready frames; runs without the receiver's lock, since the decoder may wait
    /// for an input buffer. Emits `FrameReceived { frame, ltr: true }` only after
    /// [`VideoPipeline::reanchor_admit`] admits the frame and `decoder.submit` returns `Ok`.
    pub(crate) fn submit(&mut self, shared: &VideoPipeline<impl DecoderFeedback>, signals: &mut Vec<VideoSignal>) {
        let mut ready = self.ready.drain(..);
        while let Some(frame) = ready.next() {
            // A second failed IDR can be inside the request pacing window. Its
            // dependents are still unusable while the next request is held.
            if frame.frame_type != FrameType::Idr && self.refresh.held_until_us().is_some() {
                self.done.push(frame);
                continue;
            }
            if !self.decoder.intra_only() && !shared.reanchor_admit(&frame) {
                shared
                    .counters
                    .reanchor_held
                    .fetch_add(1, Ordering::Relaxed);
                self.done.push(frame);
                continue;
            }
            let need_idr = match shared.submitted(|| self.decoder.submit(&frame)) {
                DecodeStatus::Ok => {
                    if frame.frame_type == FrameType::Idr {
                        self.decoded_key_frame = true;
                        self.refresh.key_frame_decoded(frame.number, signals);
                    }
                    if frame.ltr {
                        signals.push(VideoSignal::FrameReceived {
                            frame: frame.number,
                            ltr: true,
                        });
                    }
                    false
                }
                DecodeStatus::NeedIdr => {
                    shared.counters.need_idr.fetch_add(1, Ordering::Relaxed);
                    true
                }
            };
            if let Some(progress) = &mut self.progress {
                progress.submitted(frame.enqueue_time_us, now_us);
            }
            self.need_refresh |= self.refresh.request(need_idr, now_us);
            self.done.push(frame);
            if need_idr {
                // A single packet can close more than one records envelope. Flush
                // any remaining submissions before settling the decoder's request.
                self.done.extend(ready);
                break;
            }
        }
    }

    /// Sends a held key frame request once its window has passed, for the receive thread
    /// between datagrams: without further frames nothing else would. Returns whether it did.
    pub(crate) fn send_held(
        &mut self,
        shared: &VideoPipeline<impl DecoderFeedback>,
        signals: &mut Vec<VideoSignal>,
    ) -> bool {
        if !self.refresh.request(false, now_us) {
            return false;
        }
        let mut sink = Sink {
            shared,
            direct: None,
            staged: None,
            signals,
            recovery_anchor: None,
            frame_completed: false,
        };
        lock(&shared.receiver).request_decoder_refresh(&mut sink);
        true
    }

    /// Whether the last submission produced feedback that must be applied to the receiver before
    /// the batch finishes (a decoded key frame, a refresh request, or a newly IDR-only decoder).
    pub(crate) fn needs_settle(&self) -> bool {
        self.decoded_key_frame
            || self.need_refresh
            || (!self.rfi_cleared && !self.decoder.recovers_with_rfi())
    }

    /// Hands the submissions' feedback and frames back to the receiver.
    pub(crate) fn settle<R: DecoderFeedback>(
        &mut self,
        receiver: &mut R,
        shared: &VideoPipeline<R>,
        signals: &mut Vec<VideoSignal>,
    ) {
        if self.done.is_empty() {
            return;
        }
        if std::mem::take(&mut self.decoded_key_frame) {
            receiver.frame_decoded(FrameType::Idr);
        }
        if !self.rfi_cleared && !self.decoder.recovers_with_rfi() {
            receiver.recover_with_idr_only();
            self.rfi_cleared = true;
        }
        if std::mem::take(&mut self.need_refresh) {
            let mut sink = Sink {
                shared,
                direct: None,
                staged: None,
                signals,
                recovery_anchor: None,
                frame_completed: false,
            };
            receiver.request_decoder_refresh(&mut sink);
        }
        for frame in self.done.drain(..) {
            receiver.recycle(frame);
        }
    }
}

pub(crate) struct Sink<'a, R> {
    pub(crate) shared: &'a VideoPipeline<R>,
    pub(crate) direct: Option<&'a mut Direct>,
    /// Where the receive thread's early chunks wait for their frame or the end of the receive
    /// call. Without, each chunk is queued at once.
    pub(crate) staged: Option<&'a mut StagedChunks>,
    pub(crate) signals: &'a mut Vec<VideoSignal>,
    /// Set to `Some((frame_number, is_idr, after_invalidation))` if this `receive` call already
    /// delivered a recovery anchor to the decoder queue.
    pub(crate) recovery_anchor: Option<(u32, bool, bool)>,
    /// Whether an LTR frame completed at packet reassembly during this receive call so batch
    /// section boundaries remain intact without pushing a duplicate `FrameReceived` signal.
    pub(crate) frame_completed: bool,
}

impl<R: DecoderFeedback> VideoSink for Sink<'_, R> {
    #[cfg(any(windows, target_os = "linux"))]
    fn incoming_frame(&mut self, frame: u32, timestamp_90khz: u32) {
        // The receive thread alone writes this. Keep the first block's timestamp even if
        // another block of this frame or a late packet from the other FEC path follows.
        let current = self.shared.incoming_video_timestamp();
        // Farther back, the receiver returned from a wrong number.
        if current.is_some_and(|(previous, _)| {
            previous.wrapping_sub(frame) <= crate::video::LATE_PICTURES
        }) {
            return;
        }
        let pair = (u64::from(frame) << 32) | u64::from(timestamp_90khz);
        self.shared.incoming_video.store(pair, Ordering::Relaxed);
        if current.is_none() {
            self.shared
                .has_incoming_video
                .store(true, Ordering::Release);
        }
    }

    fn frame(&mut self, frame: Frame) -> Result<(), Frame> {
        let frame_number = frame.number;
        let key_frame = frame.frame_type == FrameType::Idr;
        let after_invalidation = frame.after_invalidation;
        if key_frame && self.direct.is_none() && self.shared.queue.catching_up() {
            let skipped = self.flush_frames();
            self.shared
                .counters
                .frames_skipped
                .fetch_add(skipped as u64, Ordering::Relaxed);
        }
        let result = if let Some(direct) = self.direct.as_deref_mut() {
            direct.ready.push(frame);
            Ok(())
        } else if let Some(staged) = self.staged.as_deref_mut() {
            let (dropped, result) = self.shared.queue.offer_behind(staged, frame);
            self.shared.counters.count_chunks_dropped(dropped);
            result
        } else {
            self.shared.queue.offer(frame)
        };
        if result.is_err() {
            self.shared
                .counters
                .queue_overflows
                .fetch_add(1, Ordering::Relaxed);
        } else if key_frame || after_invalidation {
            // A refused frame never reaches the decoder and cannot end recovery.
            if key_frame {
                self.shared.key_frame.store(true, Ordering::Relaxed);
            }
            self.recovery_anchor = Some((frame_number, key_frame, after_invalidation));
        }
        result
    }

    fn flush_frames(&mut self) -> usize {
        self.shared
            .queue
            .flush_staged_into(self.staged.as_deref_mut(), |frame| {
                self.shared.returns.give(frame);
            })
    }

    fn signal(&mut self, signal: VideoSignal) {
        // A confirmed loss or the depacketizer's 120-frame fallback can request
        // an IDR just before the 500 ms backstop. Send that request immediately
        // and give it a full response window before asking again.
        if matches!(signal, VideoSignal::RequestIdr)
            && self.shared.reanchor_active.load(Ordering::Acquire)
        {
            lock(&self.shared.reanchor)
                .gate
                .keyframe_requested(now_us() / 1000);
        }
        // Hold back 0x0350 LTR acknowledgment (`ltr: true`) at packet reassembly without
        // emitting a duplicate `FrameReceived` that would double-count `interval_good_frames`:
        // `Direct::submit` and `decode_loop` emit `FrameReceived { frame, ltr: true }` once
        // after ReanchorGate admits the frame and the decoder returns `DecodeStatus::Ok`.
        if matches!(signal, VideoSignal::FrameReceived { ltr: true, .. }) {
            self.frame_completed = true;
            return;
        }
        self.signals.push(signal);
    }

    fn chunk(&mut self, first: bool, flags: u32, payload: &[u8]) {
        // PyroWave never submits directly, so a direct decoder has asked for no chunks.
        if self.direct.is_some() {
            return;
        }
        match self.staged.as_deref_mut() {
            Some(staged) => staged.stage(&self.shared.queue, first, flags, payload),
            None => {
                if !self.shared.queue.offer_chunk(first, flags, payload) {
                    self.shared.counters.count_chunks_dropped(1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Progress;

    #[test]
    fn progress_ping_ignores_a_slow_decoder_until_the_reader_catches_up() {
        // At 60 fps a submit taking 1.6 picture intervals for about 600 ms
        // puts another 10 ms into the socket queue with every picture.
        for stamped in [true, false] {
            let period = 16_666;
            let mut reader = Progress::new(60);
            let mut clock: u64 = 0;
            let mut changes = vec![];
            for frame in 0..45 {
                let arrival = frame * period;
                clock = clock.max(arrival);
                let changed = reader.received(stamped.then_some(clock - arrival));
                if let Some(behind) = changed {
                    changes.push((frame, behind));
                }
                let completed = clock;
                clock += if frame < 23 { period + 10_000 } else { 0 };
                reader.submitted(completed, || {
                    assert!(!stamped);
                    clock
                });
            }
            assert_eq!(changes, [(6, true), (34, false)]);
        }
    }

    #[test]
    fn progress_ping_reports_packets_read_promptly_even_on_a_slow_link() {
        let mut reader = Progress::new(60);
        for at in (0..600_000).step_by(30_000) {
            assert_eq!(reader.received(Some(300)), None);
            reader.submitted(at, || at + 600);
            assert_eq!(reader.received(None), None);
        }
    }
}
