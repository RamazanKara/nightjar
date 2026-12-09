//! Direct macOS VideoToolbox (`VTDecompressionSession`) pipeline driver: asynchronous hardware
//! decode with real-time hints, immediate callback handoff into [`Shared`], mid-stream parameter
//! set tracking, and stall/error fallback signaling.

use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use nightjar_core::sdp::{COLOR_RANGE_FULL, VIDEO_FORMAT_MASK_10BIT};
use nightjar_core::session::{self, DecodeStatus, VideoSetup};
use nightjar_core::video::{Frame, FrameType};

use super::super::macos_vt::native::{RetainedPixelBuffer, VtSession};
use super::super::macos_vt::{
    VtCodec, VtFrameMeta, is_vt_session_invalidated, parameter_set_key, select_pixel_format,
};
use super::ffmpeg::IN_FLIGHT_LIMIT;
use super::{Decoded, Shared, lock};
use crate::media::Picture;

/// Maximum time without any decoded output while frames are being submitted before declaring
/// direct VideoToolbox stalled and falling back to FFmpeg.
const SILENT_STALL_US: u64 = 1_500_000;

#[derive(Clone, Copy)]
struct VtInFlight {
    number: u32,
    rtp: u32,
    receive_us: u64,
    enqueue_us: u64,
    input_us: u64,
    host_latency: u16,
    capture_start_host_us: u64,
}

/// Live direct VideoToolbox decoder state owned by [`super::Decoder`] on macOS.
pub(super) struct VtDirect {
    codec: VtCodec,
    setup: VideoSetup,
    shared: Arc<Shared>,
    session: Option<VtSession>,
    param_key: Vec<u8>,
    in_flight: Arc<Mutex<VecDeque<(u64, VtInFlight)>>>,
    next_seq: u64,
    last_decoded_count: u64,
    last_dropped_count: u64,
    stall_since_us: Option<u64>,
}

impl VtDirect {
    pub(super) fn new(codec: VtCodec, setup: VideoSetup, shared: Arc<Shared>) -> Self {
        let last_decoded_count = shared.counters.decoded.load(Ordering::Relaxed);
        Self {
            codec,
            setup,
            shared,
            session: None,
            param_key: Vec::new(),
            in_flight: Arc::new(Mutex::new(VecDeque::with_capacity(IN_FLIGHT_LIMIT))),
            next_seq: 0,
            last_decoded_count,
            last_dropped_count: 0,
            stall_since_us: None,
        }
    }

    /// Drops the active `VTDecompressionSession` (draining async callbacks) so the next keyframe
    /// recreates it cleanly.
    pub(super) fn reset_session(&mut self) {
        self.session = None;
        super::bump_decoder_generation();
        self.param_key.clear();
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.last_dropped_count = 0;
        self.stall_since_us = None;
    }

    /// Submits one access unit to VideoToolbox. Returns `Err(reason)` when the direct hardware
    /// path cannot run for this stream and should fall back to FFmpeg.
    pub(super) fn submit_frame(&mut self, frame: &Frame) -> Result<DecodeStatus, String> {
        let now_us = session::now_us();
        let decoded_now = self.shared.counters.decoded.load(Ordering::Relaxed);
        if decoded_now != self.last_decoded_count {
            self.last_decoded_count = decoded_now;
            self.stall_since_us = None;
        }
        if let Some(session) = &self.session {
            let dropped_now = session.dropped_frames();
            if dropped_now != self.last_dropped_count {
                self.last_dropped_count = dropped_now;
                self.stall_since_us = None;
            }
        }

        // Skip full Annex-B / OBU parameter-set scanning on steady-state non-keyframe P-frames
        // once a format description/session is already active.
        let is_idr_frame = frame.frame_type == FrameType::Idr;
        let new_key = if is_idr_frame || self.session.is_none() {
            parameter_set_key(self.codec, frame.data())
        } else {
            None
        };
        let is_idr = is_idr_frame || new_key.is_some();

        if let Some(session) = &self.session
            && let Some(err) = session.take_last_error()
        {
            self.shared
                .counters
                .decode_errors
                .fetch_add(1, Ordering::Relaxed);
            // iOS invalidates active VTDecompressionSession instances on backgrounding
            // (`kVTInvalidSessionErr = -12903`, `kVTVideoDecoderMalfunctionErr = -12911`).
            // Drop the dead session immediately so the next key frame rebuilds it cleanly.
            if is_vt_session_invalidated(err) {
                eprintln!(
                    "nightjar: direct VideoToolbox session invalidated ({err}); resetting for key frame"
                );
                self.reset_session();
                if !is_idr {
                    return Ok(DecodeStatus::NeedIdr);
                }
            } else if is_idr {
                eprintln!(
                    "nightjar: direct VideoToolbox decode error ({err}); recovering on incoming key frame"
                );
                // Give the incoming recovery keyframe a fresh stall window instead of timing out
                // before it is submitted.
                self.stall_since_us = None;
            } else {
                eprintln!(
                    "nightjar: direct VideoToolbox decode error ({err}); asking for a key frame"
                );
                return Ok(DecodeStatus::NeedIdr);
            }
        }

        let needs_create = self.session.is_none()
            || new_key
                .as_ref()
                .is_some_and(|key| key.as_slice() != self.param_key.as_slice());

        if needs_create {
            let Some(key) = new_key else {
                // Waiting for an IDR carrying VPS/SPS/PPS or AV1 sequence header.
                return Ok(DecodeStatus::NeedIdr);
            };
            // Drain and invalidate any prior session before creating the replacement.
            self.session = None;
            super::bump_decoder_generation();
            self.in_flight
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();

            let ten_bit = self.setup.format & VIDEO_FORMAT_MASK_10BIT != 0;
            let full_range = self.setup.color_range == COLOR_RANGE_FULL;
            let pixel_format = select_pixel_format(ten_bit, false, full_range);
            let sink = self.make_sink();
            let session = VtSession::from_keyframe_with_sink(
                self.codec,
                self.setup.width,
                self.setup.height,
                frame.data(),
                pixel_format,
                true,
                Some(sink),
            )?;
            self.session = Some(session);
            self.param_key = key;
            self.stall_since_us = Some(now_us);
        }

        if let Some(since) = self.stall_since_us
            && now_us.saturating_sub(since) >= SILENT_STALL_US
        {
            return Err("direct VideoToolbox produced no decoded frames within 1.5 s".into());
        }

        let Some(session) = self.session.as_mut() else {
            return Ok(DecodeStatus::NeedIdr);
        };
        self.next_seq = self.next_seq.saturating_add(1).max(1);
        let seq = self.next_seq;
        let started = session::now_us();
        {
            let mut flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if flight.len() >= IN_FLIGHT_LIMIT {
                flight.pop_front();
            }
            flight.push_back((
                seq,
                VtInFlight {
                    number: frame.number,
                    rtp: frame.rtp_timestamp,
                    receive_us: frame.receive_time_us,
                    enqueue_us: frame.enqueue_time_us,
                    input_us: started,
                    host_latency: frame.host_processing_latency,
                    capture_start_host_us: frame.capture_start_host_us,
                },
            ));
        }
        match session.decode(frame.data(), seq) {
            Ok(true) => {
                if self.stall_since_us.is_none() {
                    self.stall_since_us = Some(started);
                }
                Ok(DecodeStatus::Ok)
            }
            Ok(false) => {
                // Parameter-set-only AU (or temporal delimiter only): remove the placeholder
                // in-flight entry and continue cleanly without requesting an IDR.
                let mut flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
                if flight.back().is_some_and(|&(s, _)| s == seq) {
                    flight.pop_back();
                }
                Ok(DecodeStatus::Ok)
            }
            Err(err) => {
                {
                    let mut flight = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
                    if flight.back().is_some_and(|&(s, _)| s == seq) {
                        flight.pop_back();
                    }
                }
                self.shared
                    .counters
                    .decode_errors
                    .fetch_add(1, Ordering::Relaxed);
                if err.is_session_invalidated() {
                    eprintln!(
                        "nightjar: direct VideoToolbox submit invalidated ({err}); resetting for key frame"
                    );
                    self.reset_session();
                } else {
                    eprintln!(
                        "nightjar: direct VideoToolbox submit failed ({err}); asking for a key frame"
                    );
                }
                Ok(DecodeStatus::NeedIdr)
            }
        }
    }

    fn make_sink(&self) -> Box<dyn Fn(u64, RetainedPixelBuffer) + Send + Sync> {
        let shared = Arc::clone(&self.shared);
        let in_flight = Arc::clone(&self.in_flight);
        let setup = self.setup;
        Box::new(move |seq, buffer| {
            let ready = session::now_us();
            let own = {
                let mut queue = in_flight.lock().unwrap_or_else(|e| e.into_inner());
                let mut found = None;
                while let Some(&(front_seq, entry)) = queue.front() {
                    if front_seq > seq {
                        break;
                    }
                    queue.pop_front();
                    if front_seq == seq {
                        found = Some(entry);
                        break;
                    }
                }
                found
            };
            let Some(own) = own else {
                return;
            };
            let counters = &shared.counters;
            counters.decoded.fetch_add(1, Ordering::Relaxed);
            counters
                .decode_us_total
                .fetch_add(ready.saturating_sub(own.input_us), Ordering::Relaxed);
            let fps_millihz = shared.fps_millihz.load(Ordering::Relaxed).max(1);
            let mut timing = lock(&shared.decode_window);
            if timing.samples == 0 {
                timing.first_us = ready;
            }
            timing.last_us = ready;
            timing.samples += 1;
            timing.queue_us += own.input_us.saturating_sub(own.enqueue_us);
            let budget_us = 2_000_000_000 / u64::from(fps_millihz);
            timing.late += u32::from(ready.saturating_sub(own.enqueue_us) >= budget_us);
            drop(timing);
            let (raw_w, raw_h) = buffer.size();
            let width = if raw_w > 0 { raw_w } else { setup.width };
            let height = if raw_h > 0 { raw_h } else { setup.height };
            let pts = (i64::from(own.number) << 32) | i64::from(own.rtp);
            let color = buffer.color_info();
            let meta = VtFrameMeta::from_buffer_or_setup(width, height, color, &setup, pts);
            let visible = buffer
                .clean_size()
                .filter(|&(cw, ch)| cw < width || ch < height);
            let decoded = Decoded {
                picture: Picture::VtPixelBuffer { buffer, meta },
                setup,
                rtp: own.rtp,
                number: own.number,
                receive_us: own.receive_us,
                enqueue_us: own.enqueue_us,
                input_us: own.input_us,
                ready_us: ready,
                host_latency: own.host_latency,
                capture_start_host_us: own.capture_start_host_us,
                early: 0,
                first_block_us: 0,
                visible,
            };
            shared.queue(decoded);
        })
    }
}
