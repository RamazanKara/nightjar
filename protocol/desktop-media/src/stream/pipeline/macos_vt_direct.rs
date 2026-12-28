//! Direct macOS VideoToolbox (`VTDecompressionSession`) pipeline driver: asynchronous hardware
//! decode with real-time hints, immediate callback handoff into [`Shared`], mid-stream parameter
//! set tracking, and stall/error fallback signaling.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use nightjar_core::sdp::{COLOR_RANGE_FULL, VIDEO_FORMAT_MASK_10BIT, VIDEO_FORMAT_MASK_YUV444};
use nightjar_core::session::{self, DecodeStatus, VideoSetup};
use nightjar_core::video::{Frame, FrameType};

use super::super::macos_vt::native::{RetainedPixelBuffer, VtSession};
use super::super::macos_vt::{
    VtAcceleration, VtCodec, VtDolbyVision, VtFrameMeta, VtPixelFormat, is_vt_session_invalidated,
    parameter_set_key, select_pixel_format, vt_actual_format_matches,
};
use super::ffmpeg::IN_FLIGHT_LIMIT;
use super::native_common::{
    arm_stall_since, check_stall, frame_pts, note_decoded_progress, record_decode_window,
};
use super::{Decoded, Shared};
use crate::media::Picture;

#[derive(Clone, Copy)]
struct VtInFlight {
    number: u32,
    rtp: u32,
    receive_us: u64,
    enqueue_us: u64,
    input_us: u64,
    host_latency: u16,
    capture_start_host_us: u64,
    hdr10_plus_peak: Option<f32>,
    dolby_vision: Option<VtDolbyVision>,
}

/// Live direct VideoToolbox decoder state owned by [`super::Decoder`] on macOS.
pub(super) struct VtDirect {
    codec: VtCodec,
    setup: VideoSetup,
    /// The CVPixelBuffer format every session is created with (420 or native 444, 8- or
    /// 10-bit, from the negotiated setup): carried into each frame's meta by the sink.
    pixel_format: VtPixelFormat,
    shared: Arc<Shared>,
    session: Option<VtSession>,
    param_key: Vec<u8>,
    in_flight: Arc<Mutex<VecDeque<(u64, VtInFlight)>>>,
    next_seq: u64,
    last_decoded_count: u64,
    stall_since_us: Option<u64>,
    /// Cleared immediately before dropping a `VtSession` so any concurrent or late
    /// VideoToolbox callback cannot push frames after teardown/reset clears queues.
    sink_active: Option<Arc<AtomicBool>>,
    /// Set by the sink when a decoded buffer's actual pixel format differs from the
    /// session-requested one: the next [`Self::submit_frame`] refuses visibly (the
    /// caller's FFmpeg fallback) instead of ever presenting that buffer.
    format_mismatch: Arc<AtomicBool>,
}

impl VtDirect {
    pub(super) fn new(codec: VtCodec, setup: VideoSetup, shared: Arc<Shared>) -> Self {
        let last_decoded_count = shared.counters.decoded.load(Ordering::Relaxed);
        let pixel_format = select_pixel_format(
            setup.format & VIDEO_FORMAT_MASK_10BIT != 0,
            setup.format & VIDEO_FORMAT_MASK_YUV444 != 0,
            setup.color_range == COLOR_RANGE_FULL,
        );
        Self {
            codec,
            setup,
            pixel_format,
            shared,
            session: None,
            param_key: Vec::new(),
            in_flight: Arc::new(Mutex::new(VecDeque::with_capacity(IN_FLIGHT_LIMIT))),
            next_seq: 0,
            last_decoded_count,
            stall_since_us: None,
            sink_active: None,
            format_mismatch: Arc::new(AtomicBool::new(false)),
        }
    }

    fn invalidate_and_drop_session(&mut self) {
        if let Some(active) = self.sink_active.take() {
            active.store(false, Ordering::Release);
        }
        self.session = None;
        super::bump_decoder_generation();
        self.in_flight
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Drops the active `VTDecompressionSession` (draining async callbacks) so the next keyframe
    /// recreates it cleanly.
    pub(super) fn reset_session(&mut self) {
        self.publish_acceleration(VtAcceleration::Unknown);
        self.invalidate_and_drop_session();
        self.param_key.clear();
        self.stall_since_us = None;
        self.format_mismatch.store(false, Ordering::Relaxed);
    }

    fn publish_acceleration(&self, acceleration: VtAcceleration) {
        super::lock(&self.shared.decoder).vt_acceleration = Some(acceleration);
    }

    fn create_session(&mut self, bitstream: &[u8]) -> Result<(), String> {
        // Drain and invalidate any prior session before creating the replacement.
        self.publish_acceleration(VtAcceleration::Unknown);
        self.invalidate_and_drop_session();

        // The negotiated format, 4:4:4 included: if VideoToolbox refuses it, creation
        // errors out through `?` and the caller's fallback ladder engages visibly
        // (fallback_from_vt_direct logs the reason) — never a silent 4:2:0 downconvert.
        let pixel_format = self.pixel_format;
        let sink = self.make_sink();
        let session = VtSession::from_keyframe_with_sink(
            self.codec,
            self.setup.width,
            self.setup.height,
            bitstream,
            pixel_format,
            true,
            Some(sink),
        )?;
        let acceleration = session.acceleration();
        self.session = Some(session);
        self.publish_acceleration(acceleration);
        Ok(())
    }

    /// Submits one access unit to VideoToolbox. Returns `Err(reason)` when the direct hardware
    /// path cannot run for this stream and should fall back to FFmpeg.
    pub(super) fn submit_frame(&mut self, frame: &Frame) -> Result<DecodeStatus, String> {
        let now_us = session::now_us();
        let decoded_now = self.shared.counters.decoded.load(Ordering::Relaxed);
        note_decoded_progress(
            &mut self.last_decoded_count,
            &mut self.stall_since_us,
            decoded_now,
        );
        if self.format_mismatch.load(Ordering::Relaxed) {
            return Err(
                "direct VideoToolbox produced a CVPixelBuffer whose actual pixel format \
                 does not match the session-requested format; refusing to present it, \
                 falling back to FFmpeg"
                    .into(),
            );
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
            self.create_session(frame.data())?;
            self.param_key = key;
            self.stall_since_us = Some(now_us);
        }

        check_stall(self.stall_since_us, now_us, "direct VideoToolbox")?;

        let Some(session) = self.session.as_mut() else {
            return Ok(DecodeStatus::NeedIdr);
        };
        self.next_seq = self.next_seq.saturating_add(1).max(1);
        let seq = self.next_seq;
        let started = session::now_us();
        // Register only samples that reach the bridge, and release the lock
        // before any synchronous or asynchronous output callback can run.
        let result = session.decode_with_metadata(frame.data(), seq, |dynamic| {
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
                    hdr10_plus_peak: dynamic.hdr10_plus_peak,
                    dolby_vision: dynamic.dolby_vision,
                },
            ));
        });
        match result {
            Ok(_) => {
                // Parameter-set-only and delimiter-only units still arm the
                // stall clock so a pictureless stream cannot freeze forever.
                arm_stall_since(&mut self.stall_since_us, started);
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

    fn make_sink(&mut self) -> Box<dyn Fn(u64, RetainedPixelBuffer) + Send + Sync> {
        let active = Arc::new(AtomicBool::new(true));
        if let Some(prev) = self.sink_active.replace(Arc::clone(&active)) {
            prev.store(false, Ordering::Release);
        }
        let shared = Arc::clone(&self.shared);
        let in_flight = Arc::clone(&self.in_flight);
        let setup = self.setup;
        let pixel_format = self.pixel_format;
        let format_mismatch = Arc::clone(&self.format_mismatch);
        let last = Mutex::new(0);
        Box::new(move |seq, buffer| {
            if !active.load(Ordering::Acquire) {
                return;
            }
            let ready = session::now_us();
            let own = {
                const IN_FLIGHT_EXPIRE_US: u64 = 2_000_000;
                let mut queue = in_flight.lock().unwrap_or_else(|e| e.into_inner());
                let pos = queue.iter().position(|&(s, _)| s == seq);
                let found = pos
                    .and_then(|idx| queue.remove(idx))
                    .map(|(_, entry)| entry);
                // Keep earlier uncompleted entries alive for out-of-order callbacks; expire only
                // past the reorder distance, age, or in-flight limit.
                while let Some(&(front_seq, entry)) = queue.front() {
                    let too_old = ready.saturating_sub(entry.input_us) > IN_FLIGHT_EXPIRE_US;
                    let too_far = seq.saturating_sub(front_seq) > IN_FLIGHT_LIMIT as u64;
                    if too_old || too_far || queue.len() > IN_FLIGHT_LIMIT {
                        queue.pop_front();
                    } else {
                        break;
                    }
                }
                found
            };
            let Some(own) = own else {
                return;
            };
            // The buffer's actual format must be the one the session was created with:
            // a mismatch is dropped here and refused visibly on the next submit, never
            // presented under the requested format's interpretation.
            let color = buffer.color_info();
            if !vt_actual_format_matches(pixel_format, color.pixel_format) {
                shared
                    .counters
                    .decode_errors
                    .fetch_add(1, Ordering::Relaxed);
                eprintln!(
                    "nightjar: direct VideoToolbox CVPixelBuffer actual format {:#010x} differs from session-requested {:#010x}; dropping the picture and falling back to FFmpeg",
                    color.pixel_format,
                    pixel_format.fourcc()
                );
                format_mismatch.store(true, Ordering::Relaxed);
                return;
            }
            super::native_common::publish_newer(&last, seq, || {
                if !active.load(Ordering::Acquire) {
                    return;
                }
                let counters = &shared.counters;
                counters.decoded.fetch_add(1, Ordering::Relaxed);
                counters.record_decode_us(ready.saturating_sub(own.input_us));
                record_decode_window(&shared, own.enqueue_us, own.input_us, ready);
                let (raw_w, raw_h) = buffer.size();
                let width = if raw_w > 0 { raw_w } else { setup.width };
                let height = if raw_h > 0 { raw_h } else { setup.height };
                let pts = frame_pts(own.number, own.rtp);
                let mut meta = VtFrameMeta::from_buffer_or_setup(width, height, color, &setup, pts);
                // Stamp the buffer's actual format (verified equal to the requested one above).
                meta.pixel_format = color.pixel_format;
                meta.hdr10_plus_peak = own.hdr10_plus_peak;
                meta.dolby_vision = own.dolby_vision;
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
                if !active.load(Ordering::Acquire) {
                    return;
                }
                shared.queue(decoded);
            });
        })
    }
}

impl Drop for VtDirect {
    fn drop(&mut self) {
        self.invalidate_and_drop_session();
    }
}

#[cfg(test)]
mod tests {
    use super::super::native_common::SILENT_STALL_US;
    use super::*;

    #[test]
    fn acceleration_is_retired_before_reset_or_failed_create_and_drop_leaves_replacement_alone() {
        let shared = Shared::new(Arc::new(|| {}), 8);
        let name = "h264 videotoolbox (direct)";
        let setup = VideoSetup {
            format: nightjar_core::sdp::VIDEO_FORMAT_H264,
            width: 192,
            height: 96,
            fps: 60,
            chroma_packing: 0,
            logical_width: 192,
            logical_height: 96,
            color_space: 1,
            color_range: 0,
        };
        let mut direct = VtDirect::new(VtCodec::H264, setup, Arc::clone(&shared));

        shared.set_decoder(name.into(), Some(VtAcceleration::Hardware));
        direct.reset_session();
        assert_eq!(
            super::super::lock(&shared.decoder).vt_acceleration,
            Some(VtAcceleration::Unknown)
        );
        assert_eq!(
            direct.submit_frame(&Frame::default()).unwrap(),
            DecodeStatus::NeedIdr
        );

        shared.set_decoder(name.into(), Some(VtAcceleration::Hardware));
        assert!(direct.create_session(&[]).is_err());
        assert_eq!(
            super::super::lock(&shared.decoder).vt_acceleration,
            Some(VtAcceleration::Unknown)
        );
        assert!(direct.session.is_none());

        shared.set_decoder("FFmpeg".into(), None);
        drop(direct);
        let decoder = super::super::lock(&shared.decoder);
        assert_eq!(decoder.name, "FFmpeg");
        assert_eq!(decoder.vt_acceleration, None);
    }

    #[test]
    fn stall_clock_is_cleared_only_on_decoded_frame_progress() {
        let mut last_decoded = 10;
        let mut stall_since_us = Some(1_000_000);
        // Dropped frames keep decoded count unchanged, so the stall clock must stay armed.
        note_decoded_progress(&mut last_decoded, &mut stall_since_us, 10);
        assert_eq!((last_decoded, stall_since_us), (10, Some(1_000_000)));
        // Once a frame finishes decoding, the stall clock clears and watermark advances.
        note_decoded_progress(&mut last_decoded, &mut stall_since_us, 11);
        assert_eq!((last_decoded, stall_since_us), (11, None));
    }

    #[test]
    fn stall_arming_starts_once_and_never_restarts() {
        let mut stall_since_us = None;
        arm_stall_since(&mut stall_since_us, 100);
        assert_eq!(stall_since_us, Some(100), "first pictureless submit arms");
        arm_stall_since(&mut stall_since_us, 5_000);
        assert_eq!(
            stall_since_us,
            Some(100),
            "a later pictureless submit must not restart the 1.5 s bound"
        );
        arm_stall_since(&mut stall_since_us, 9_000);
        assert_eq!(stall_since_us, Some(100));
    }

    #[test]
    fn stall_bound_is_the_shared_one_and_a_half_seconds() {
        assert_eq!(SILENT_STALL_US, 1_500_000);
    }
}
