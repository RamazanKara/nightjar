//! Native V4L2 M2M pipeline driver (only when native decoders are enabled — the
//! `native_decoders` setting, with `NIGHTJAR_NATIVE_DECODER` overriding; Linux): the
//! synchronous counterpart of `vk_direct`/`d3d12_direct` — access units go through
//! Phase 1's parser into the Phase 4 `v4l2_decode` session, and each decoded picture is
//! queued as [`Picture::V4l2Video`] with its output lease. The session opens lazily on
//! the first parseable access unit (the SPS/PPS it needs live there, as the other
//! drivers' do), and every failure — parse, open, queue, dequeue, parameter or
//! capture-format change, stall — is an `Err` the caller turns into the sticky FFmpeg
//! fallback, never a silent decoder switch.
//!
//! Stateful semantics this driver relies on (the module header of `v4l2_decode` states
//! them in full): queueing is asynchronous. An access unit goes onto the OUTPUT queue
//! and pictures come back in display order whenever the driver has finished them —
//! the driver reorders internally, so each picture is attributed here to the oldest
//! queued displayable access unit (FIFO), and the presenter queue is never reordered beyond
//! `Shared`'s drop-oldest. A lease keeps its capture buffer out of the driver until
//! the picture goes. A same-format parameter change flushes the session
//! (`Session::flush`: STREAMOFF/STREAMON + accounting reset, dropping the FIFO);
//! a capture-format change (coded size moving in the driver's opened-key check, or
//! `SourceChanged` from the module's capture-format re-read at dequeue) on a
//! keyframe access unit drops the session and parser state, rebuilds fresh, and
//! retries that access unit exactly once — leased pictures from the old session
//! stay valid (the lease holds its own dup'd fds and the shared inner), so nothing
//! on screen is disturbed. On a non-keyframe, or when the retry fails, the change
//! is refused visibly to FFmpeg as before. EOS is stream end: the session is
//! dropped, never drained.
//!
//! The rung opens only when the presenter can import the session's pictures: on the
//! OpenGL/EGL renderer the DMA-BUF importer takes the lease's exported fds as an NV12
//! descriptor (`upload_v4l2`), which is what `Decoder::dmabuf` reports. 10-bit (P010:
//! `R16`/`GR32` layers) is refused at the rung — `dmabuf::check_nv12_layers` takes
//! only `R8`/`GR88` today, so admitting it needs that check (and the import texture)
//! widened, noted in the module report. No fence is waited on here: the module's
//! dequeue returns a buffer only after poll signalled the driver finished it, which
//! is the completion sync a VA-API picture needs `vaSyncSurface` for on that path.

use std::sync::Arc;
use std::sync::atomic::Ordering;

#[cfg(target_os = "linux")]
use nightjar_core::session;
use nightjar_core::session::{DecodeStatus, VideoSetup};
use nightjar_core::video::Frame;
#[cfg(target_os = "linux")]
use nightjar_core::video::FrameType;

#[cfg(target_os = "linux")]
use super::Decoded;
use super::Shared;
#[cfg(target_os = "linux")]
use super::native_common::{
    DmabufMetaInput, ParseErrorCtx, Parsed, arm_stall_since, build_dmabuf_meta,
    check_stall_unless_waiting, finish_rebuild, frame_pts, handle_parse_error,
    note_decoded_progress, parsed_coded_size, parsed_display_size, parsed_is_keyframe,
    record_decode_window, record_pipeline_full_drop, require_eight_bit_420_dmabuf,
    resolve_picture_geometry,
};
use super::native_common::{H264HevcParsers, native_codec_of};
use crate::native_decode::Codec;

/// Remaining `poll(2)` timeout (ms) while draining the capture queue after queueing an access
/// unit: matches FFmpeg's `async_wait_us` bounded wait (`half a frame`, capped at 8 ms) until
/// this submit's own picture arrives (`got_own`), then drops to `0` ms for non-blocking drain.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn drain_poll_timeout_ms(
    wait_for_own: bool,
    got_own: bool,
    fps_millihz: u32,
    elapsed_us: u64,
) -> i32 {
    if !wait_for_own || got_own {
        return 0;
    }
    let budget_us = super::ffmpeg::async_wait_us(fps_millihz);
    let remaining_us = budget_us.saturating_sub(elapsed_us);
    if remaining_us == 0 {
        0
    } else {
        remaining_us.div_ceil(1_000).min(i32::MAX as u64) as i32
    }
}

/// Whether a V4L2 session failure is the capture format moving under the open
/// session (`SourceChanged`: the `VIDIOC_G_FMT` re-read at dequeue no longer
/// matches the format latched at open — resolution or bit depth changed in the
/// driver). No other variant may rebuild: `BadParams` here names the parameters
/// a session refuses at open/queue (empty AU, unsupported shape), which a fresh
/// session refuses again. The driver's own coded-size check is the second
/// parameter-change signal and needs no classifier (it compares whole values).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn rebuild_kind(
    error: &crate::native_decode::v4l2_decode::V4l2DecodeError,
) -> super::RebuildKind {
    match error {
        crate::native_decode::v4l2_decode::V4l2DecodeError::SourceChanged => {
            super::RebuildKind::ParameterChange
        }
        _ => super::RebuildKind::Other,
    }
}

/// Whether the presenter can import native V4L2 pictures: `upload_v4l2` in the
/// presenter hands the lease's descriptor to the EGL DMA-BUF importer on Linux. That
/// branch exists only there, so — mirroring `vk_direct::presenter_wired` — the rung is
/// wired exactly where the presenting entry is (the call site additionally requires
/// this pipeline's `dmabuf` flag: the OpenGL renderer that imports).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn presenter_wired() -> bool {
    cfg!(target_os = "linux")
}

#[cfg(target_os = "linux")]
const LABEL: &str = "native V4L2 video";

/// The native rung's pure gate (see [`super::native_common::dmabuf_rung_eligible`]).
#[cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]
pub(super) use super::native_common::dmabuf_rung_eligible as rung_eligible;

/// The decoder name the rung announces.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn decoder_name(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "h264 v4l2 (direct)",
        Codec::Hevc => "hevc v4l2 (direct)",
        Codec::Av1 => "av1 v4l2 (direct)",
    }
}

/// Whether a V4L2 M2M decoder node offering `codec` -> NV12 exists (the rung's probe,
/// `v4l2_decode::probe_all` over `/dev/video*`): the rung preempts FFmpeg's order
/// only when this finds a device. Linux-only ioctls; false everywhere else.
#[cfg(target_os = "linux")]
pub(super) fn probe_found(codec: Codec) -> bool {
    use crate::native_decode::v4l2_decode::{PIX_FMT_NV12, probe_all};
    !probe_all(codec, PIX_FMT_NV12).is_empty()
}

/// Non-Linux: no V4L2 node can be probed (see [`probe_found`]).
#[cfg(not(target_os = "linux"))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn probe_found(_codec: Codec) -> bool {
    false
}

/// An access unit queued on the OUTPUT queue and not yet matched by a dequeued
/// picture: the FIFO a display-order picture is attributed to (the driver reorders).
#[cfg(target_os = "linux")]
struct Pending {
    parsed: Parsed,
    number: u32,
    rtp: u32,
    receive_us: u64,
    enqueue_us: u64,
    input_us: u64,
    host_latency: u16,
    capture_start_host_us: u64,
}

#[cfg(target_os = "linux")]
impl Pending {
    fn for_output(parsed: Parsed, frame: &Frame, started: u64) -> Option<Self> {
        // The driver decodes hidden references but returns no CAPTURE picture for them.
        if matches!(&parsed, Parsed::Hevc(info) if !info.pic_output_flag) {
            return None;
        }
        Some(Self {
            parsed,
            number: frame.number,
            rtp: frame.rtp_timestamp,
            receive_us: frame.receive_time_us,
            enqueue_us: frame.enqueue_time_us,
            input_us: started,
            host_latency: frame.host_processing_latency,
            capture_start_host_us: frame.capture_start_host_us,
        })
    }
}

/// The (coded size, profile/level controls) a session was opened or last flushed for;
/// compared whole per access unit against the session's opened key.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq, Eq)]
struct OpenedKey {
    size: (u32, u32),
    profile_control: Option<i32>,
    level_control: Option<i32>,
}

/// Live native V4L2 decoder state owned by [`super::Decoder`]. The first access unit
/// that parses opens the session; until then non-IDR pictures are dropped asking for
/// a key frame, as the other drivers' session-less states do.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) struct V4l2Direct {
    setup: VideoSetup,
    shared: Arc<Shared>,
    codec: Codec,
    parsers: H264HevcParsers,
    #[cfg(target_os = "linux")]
    session: Option<crate::native_decode::v4l2_decode::Session>,
    /// The (coded size, profile/level controls) the session was opened or last
    /// flushed for: a size change mid-stream refuses visibly, a same-size parameter
    /// change flushes.
    #[cfg(target_os = "linux")]
    opened_key: Option<OpenedKey>,
    #[cfg(target_os = "linux")]
    pending: std::collections::VecDeque<Pending>,
    last_decoded_count: u64,
    /// A frame was lost to the driver: nothing is queued until the next key frame.
    #[cfg(target_os = "linux")]
    awaiting_idr: bool,
    stall_since_us: Option<u64>,
    said_full: bool,
    /// In-rung session rebuilds this stream (capture-format change on a
    /// keyframe): counted for the log line, deliberately uncapped — see
    /// `pipeline::rebuild_decision`.
    rebuilds: u64,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl V4l2Direct {
    pub(super) fn new(setup: VideoSetup, shared: Arc<Shared>) -> Self {
        let last_decoded_count = shared.counters.decoded.load(Ordering::Relaxed);
        let codec = native_codec_of(&setup);
        Self {
            setup,
            shared,
            codec,
            parsers: H264HevcParsers::new(),
            #[cfg(target_os = "linux")]
            session: None,
            #[cfg(target_os = "linux")]
            opened_key: None,
            #[cfg(target_os = "linux")]
            pending: std::collections::VecDeque::new(),
            last_decoded_count,
            #[cfg(target_os = "linux")]
            awaiting_idr: false,
            stall_since_us: None,
            said_full: false,
            rebuilds: 0,
        }
    }

    /// Submits one access unit. `Err(reason)` means the native path cannot run for
    /// this stream and the caller falls back to FFmpeg stickily; output buffers fully
    /// leased (`PipelineFull` on queue) drop this access unit counted, and pictures
    /// the driver has not finished yet simply wait (the next submits drain them).
    pub(super) fn submit_frame(&mut self, frame: &Frame) -> Result<DecodeStatus, String> {
        #[cfg(not(target_os = "linux"))]
        {
            let _ = frame;
            Err("the native V4L2 decoder is Linux-only".to_owned())
        }
        #[cfg(target_os = "linux")]
        self.submit_frame_linux(frame)
    }
}

#[cfg(target_os = "linux")]
impl V4l2Direct {
    /// Drops the session, the attribution FIFO and the active codec's parser
    /// state for an in-rung rebuild: the retry of the same (keyframe) access
    /// unit re-seeds the parser and opens a fresh session at the new size.
    /// Pictures already leased to the presenter keep their old session's inner
    /// alive (the lease holds dup'd fds), so dropping the session here cannot
    /// disturb what is on screen. The decoded-count sync re-bases to the
    /// shared counter and the stall clock restarts with the new session; the
    /// shared counters keep running, and no refused state is touched — the
    /// stream was never refused.
    fn reset_for_rebuild(&mut self) {
        self.session = None;
        self.opened_key = None;
        self.pending.clear();
        self.parsers.reset(self.codec);
        self.last_decoded_count = self.shared.counters.decoded.load(Ordering::Relaxed);
        finish_rebuild(
            &mut self.stall_since_us,
            &mut self.said_full,
            &mut self.rebuilds,
        );
    }

    /// Drains ready capture pictures (polling up to `async_wait_us` when `wait_for_own` is
    /// true until `target_number` arrives). Returns `(decoded_any, rebuild_after_drain)`.
    fn drain_pictures(
        &mut self,
        target_number: u32,
        is_keyframe: bool,
        rebuilt: bool,
        wait_for_own: bool,
    ) -> Result<(bool, bool), String> {
        use crate::media::Picture;

        let fps_millihz = self.shared.fps_millihz.load(Ordering::Relaxed).max(1);
        let drain_started = std::time::Instant::now();
        let mut decoded_any = false;
        let mut got_own = false;
        let mut rebuild_after_drain = false;

        loop {
            let elapsed_us = drain_started
                .elapsed()
                .as_micros()
                .min(u128::from(u64::MAX)) as u64;
            let timeout_ms = drain_poll_timeout_ms(wait_for_own, got_own, fps_millihz, elapsed_us);
            let next = self
                .session
                .as_ref()
                .expect("opened above")
                .wait_next_picture(timeout_ms);
            let decoded = match next {
                Ok(Some(decoded)) => decoded,
                Ok(None) => break,
                Err(error) => {
                    if !rebuilt && super::rebuild_decision(rebuild_kind(&error), is_keyframe) {
                        eprintln!(
                            "nightjar: native V4L2 capture format changed mid-stream ({error}) on a keyframe; rebuilding the session and retrying this access unit once"
                        );
                        rebuild_after_drain = true;
                        break;
                    }
                    self.shared
                        .counters
                        .decode_errors
                        .fetch_add(1, Ordering::Relaxed);
                    return Err(format!("native V4L2 dequeue failed: {error}"));
                }
            };
            let Some(pending) = self.pending.pop_front() else {
                self.shared
                    .counters
                    .decode_errors
                    .fetch_add(1, Ordering::Relaxed);
                drop(decoded);
                return Err(
                    "native V4L2 produced a picture with no queued access unit to attribute it to"
                        .into(),
                );
            };
            if (target_number.wrapping_sub(pending.number) as i32) <= 0 {
                got_own = true;
            }
            let ready = session::now_us();
            let counters = &self.shared.counters;
            counters.decoded.fetch_add(1, Ordering::Relaxed);
            counters.record_decode_us(ready.saturating_sub(pending.input_us));
            record_decode_window(&self.shared, pending.enqueue_us, pending.input_us, ready);
            self.stall_since_us = None;
            decoded_any = true;

            let (p_display_w, p_display_h) = parsed_display_size(&pending.parsed);
            let (p_coded_w, p_coded_h) = parsed_coded_size(&pending.parsed);
            let setup = self.setup;
            let pts = frame_pts(pending.number, pending.rtp);
            let (lease_w, lease_h) = decoded.lease.coded_size();
            let raw_coded_w = if i32::try_from(lease_w).is_ok() {
                lease_w
            } else {
                p_coded_w
            };
            let raw_coded_h = if i32::try_from(lease_h).is_ok() {
                lease_h
            } else {
                p_coded_h
            };
            let (width, height, coded_width, coded_height, visible) =
                resolve_picture_geometry(setup, p_display_w, p_display_h, raw_coded_w, raw_coded_h);
            let meta = build_dmabuf_meta(DmabufMetaInput {
                setup: &setup,
                parsed: &pending.parsed,
                width,
                height,
                coded_width,
                coded_height,
                ten_bit: decoded.lease.capture_fourcc()
                    == crate::native_decode::v4l2_decode::PIX_FMT_P010,
                pts,
                session_generation: decoded.lease.generation(),
            });
            self.shared.queue(Decoded {
                picture: Picture::V4l2Video {
                    lease: decoded.lease,
                    meta,
                },
                setup,
                rtp: pending.rtp,
                number: pending.number,
                receive_us: pending.receive_us,
                enqueue_us: pending.enqueue_us,
                input_us: pending.input_us,
                ready_us: ready,
                host_latency: pending.host_latency,
                capture_start_host_us: pending.capture_start_host_us,
                early: 0,
                first_block_us: 0,
                visible,
            });
        }
        Ok((decoded_any, rebuild_after_drain))
    }

    fn submit_frame_linux(&mut self, frame: &Frame) -> Result<DecodeStatus, String> {
        use crate::native_decode::v4l2_decode::{Session, SessionParams, V4l2DecodeError};

        let started = session::now_us();
        // What the driver finished since the last frame counts before the clock is read.
        if self.session.is_some() {
            let key = frame.frame_type == FrameType::Idr;
            let (_, rebuild) = self.drain_pictures(frame.number, key, false, false)?;
            if rebuild {
                // The driver moved to another format, which this key frame opens a session for.
                self.reset_for_rebuild();
            }
        }
        let decoded_now = self.shared.counters.decoded.load(Ordering::Relaxed);
        note_decoded_progress(
            &mut self.last_decoded_count,
            &mut self.stall_since_us,
            decoded_now,
        );
        let waiting = self.awaiting_idr || self.session.is_none();
        check_stall_unless_waiting(waiting, self.stall_since_us, session::now_us(), LABEL)?;
        // Parse -> open/flush -> queue -> drain, retried exactly once after an
        // in-rung rebuild (`rebuilt`): a capture-format change on a keyframe
        // (the coded-size check below, or `SourceChanged` at dequeue) drops the
        // session and parser state and re-runs this body on the same access
        // unit, whose parameter sets re-seed the fresh parser and open the
        // fresh session. Every other outcome leaves this loop exactly as before.
        let mut rebuilt = false;
        // Pictures drained before a mid-drain rebuild still count for the
        // stall arm after the loop (they were produced).
        let mut decoded_any = false;
        'attempt: loop {
            if self.codec == Codec::Av1 {
                return Err(
                    "native V4L2 decoder requested but AV1 is not supported (H.264/HEVC only); falling back to FFmpeg"
                        .into(),
                );
            }
            let parsed = match self.parsers.parse_access_unit(self.codec, frame.data()) {
                Ok(parsed) => parsed,
                Err(error) => {
                    return handle_parse_error(
                        &self.shared,
                        ParseErrorCtx {
                            waiting_for_idr: waiting,
                            rebuilt,
                            frame_type: frame.frame_type,
                            backend_label: "native V4L2",
                            codec: self.codec,
                        },
                        error,
                    );
                }
            };
            if self.awaiting_idr && !parsed_is_keyframe(&parsed, frame.frame_type) {
                return Ok(DecodeStatus::NeedIdr);
            }
            // HLG (transfer 18) is accepted here: the parsed transfer rides each
            // picture's meta at drain time via `meta_color_trc`, where the
            // presenter's HLG route (`hdr && color_trc == TRC_HLG`) draws it.
            // 8-bit 4:2:0 only: the rung admits nothing else (the EGL importer takes NV12
            // layers), so a stream outside that shape parsed here refuses visibly and is
            // never copied through another path.
            require_eight_bit_420_dmabuf(
                &self.shared,
                &parsed,
                "native V4L2",
                "10-bit and 4:4:4 are refused here, not copied",
            )?;
            let params = match &parsed {
                Parsed::H264(info) => SessionParams::h264(&info.params),
                Parsed::Hevc(info) => SessionParams::hevc(&info.params),
                Parsed::Av1(_) => {
                    return Err(
                        "native V4L2 decoder requested but AV1 is not supported (H.264/HEVC only); falling back to FFmpeg"
                            .into(),
                    );
                }
            }
            .map_err(|error| format!("native V4L2 session parameters refused: {error}"))?;
            let key = OpenedKey {
                size: (params.coded_width, params.coded_height),
                profile_control: params.profile_control,
                level_control: params.level_control,
            };

            if self.session.is_none() {
                let session = Session::open_first(params)
                    .map_err(|error| format!("native V4L2 session refused: {error}"))?;
                eprintln!(
                    "nightjar: video decoder {} ({})",
                    decoder_name(self.codec),
                    session.path()
                );
                arm_stall_since(&mut self.stall_since_us, started);
                self.opened_key = Some(key);
                self.session = Some(session);
            } else if self.opened_key != Some(key) {
                let size = key.size;
                let opened = self.opened_key.expect("session open sets the key");
                if opened.size != size {
                    // In-rung rebuild, once: a coded-size change on a keyframe AU
                    // carries the new parameter sets, so a fresh session at the new
                    // size can decode this same AU (the AU has not been queued yet).
                    // A non-keyframe keeps the refusal below exactly as before: it
                    // references old-size pictures a new capture queue cannot serve.
                    if !rebuilt
                        && super::rebuild_decision(
                            super::RebuildKind::ParameterChange,
                            parsed_is_keyframe(&parsed, frame.frame_type),
                        )
                    {
                        eprintln!(
                            "nightjar: native V4L2 coded size changed mid-stream ({}x{} to {}x{}) on a keyframe; rebuilding the session and retrying this access unit once",
                            opened.size.0, opened.size.1, size.0, size.1
                        );
                        self.reset_for_rebuild();
                        rebuilt = true;
                        continue 'attempt;
                    }
                    self.shared
                        .counters
                        .decode_errors
                        .fetch_add(1, Ordering::Relaxed);
                    return Err(format!(
                        "native V4L2 coded size changed mid-stream ({}x{} to {}x{}); refusing instead of rebuilding the capture queue, falling back to FFmpeg",
                        opened.size.0, opened.size.1, size.0, size.1
                    ));
                }
                // Same capture format, new parameters (profile/level): flush the stateful
                // session and drop the attribution FIFO with its stale pictures.
                let is_keyframe = parsed_is_keyframe(&parsed, frame.frame_type);
                if let Some(session) = self.session.as_ref() {
                    session.flush().map_err(|error| {
                        format!("native V4l2 flush on parameter change failed: {error}")
                    })?;
                }
                self.pending.clear();
                self.opened_key = Some(key);
                if !is_keyframe {
                    eprintln!(
                        "nightjar: native V4L2 parameters changed at {size:?} on non-keyframe; flushed decoder queues and asking for a key frame"
                    );
                    self.awaiting_idr = true;
                    return Ok(DecodeStatus::NeedIdr);
                }
                eprintln!(
                    "nightjar: native V4L2 parameters changed at {size:?}; flushed decoder queues"
                );
            }

            let is_keyframe = parsed_is_keyframe(&parsed, frame.frame_type);
            let queue_result = self
                .session
                .as_ref()
                .expect("opened above")
                .queue_picture(frame.data(), frame.enqueue_time_us as i64);
            match queue_result {
                Ok(()) => {}
                Err(V4l2DecodeError::PipelineFull) => {
                    // Reclaim a queued picture from the presenter backlog and drain any
                    // finished capture pictures before retrying queue_picture once.
                    let _ = self.shared.evict_oldest();
                    let (drained, rebuild_now) =
                        self.drain_pictures(frame.number, is_keyframe, rebuilt, false)?;
                    decoded_any |= drained;
                    if rebuild_now {
                        self.reset_for_rebuild();
                        rebuilt = true;
                        continue 'attempt;
                    }
                    let retry = self
                        .session
                        .as_ref()
                        .expect("opened above")
                        .queue_picture(frame.data(), frame.enqueue_time_us as i64);
                    match retry {
                        Ok(()) => {}
                        Err(V4l2DecodeError::PipelineFull) => {
                            self.awaiting_idr = true;
                            return record_pipeline_full_drop(
                                &self.shared,
                                &mut self.stall_since_us,
                                &mut self.said_full,
                                started,
                                LABEL,
                            );
                        }
                        Err(error) => {
                            self.shared
                                .counters
                                .decode_errors
                                .fetch_add(1, Ordering::Relaxed);
                            return Err(format!("native V4L2 queue failed: {error}"));
                        }
                    }
                }
                Err(error) => {
                    self.shared
                        .counters
                        .decode_errors
                        .fetch_add(1, Ordering::Relaxed);
                    return Err(format!("native V4L2 queue failed: {error}"));
                }
            };

            if std::mem::take(&mut self.awaiting_idr) {
                // The driver gets its whole 1.5 s for the key frame that ended the wait.
                self.stall_since_us = Some(started);
            }
            let pending = Pending::for_output(parsed, frame, started);
            let wait_for_own = pending.is_some();
            self.pending.extend(pending);
            let (drained, rebuild_after_drain) =
                self.drain_pictures(frame.number, is_keyframe, rebuilt, wait_for_own)?;
            decoded_any |= drained;
            if rebuild_after_drain {
                self.reset_for_rebuild();
                rebuilt = true;
                continue 'attempt;
            }
            break;
        }
        // The driver finished nothing this submit (reorder delay): keep the 1.5 s stall
        // bound running from the first such submit instead of leaving it disarmed
        // after an earlier picture cleared it.
        if !decoded_any {
            arm_stall_since(&mut self.stall_since_us, started);
        }
        Ok(DecodeStatus::Ok)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn native_decoder_skips_hidden_hevc_references_when_matching_capture_pictures() {
        let clip = crate::mp4::read(crate::latency_bench::HEVC_CLIP).unwrap();
        let mut parser = H264HevcParsers::new();
        let mut pending = std::collections::VecDeque::new();
        for (index, sample) in clip.samples.iter().take(3).enumerate() {
            let mut parsed = parser.parse_access_unit(Codec::Hevc, sample).unwrap();
            let Parsed::Hevc(info) = &mut parsed else {
                unreachable!()
            };
            info.pic_output_flag = index != 1;
            let item = Pending::for_output(parsed, &Frame::default(), index as u64);
            assert_eq!(item.is_some(), index != 1);
            pending.extend(item);
        }
        assert_eq!(pending.pop_front().unwrap().input_us, 0);
        assert_eq!(pending.pop_front().unwrap().input_us, 2);
        assert!(pending.is_empty());
    }

    #[test]
    fn presenter_wiring_gates_the_rung_on_its_lease_contract() {
        // Pin the presenter entry itself (via the `VideoTexture` type path: the
        // `upload` module is private to `present`, the method is `pub(crate)`), so
        // deleting `upload_v4l2` fails to compile here; also pin the lease contract
        // the presenter consumes (capture fourcc + coded size), plus the wiring flag
        // actually gating the rung.
        #[cfg(target_os = "linux")]
        {
            let _upload_entry = crate::stream::present::VideoTexture::upload_v4l2;
            let _capture_fourcc = crate::native_decode::V4l2OutputLease::capture_fourcc;
            let _coded_size = crate::native_decode::V4l2OutputLease::coded_size;
            assert!(
                presenter_wired(),
                "the Linux presenter imports native V4L2 pictures (upload_v4l2)"
            );
        }
        #[cfg(not(target_os = "linux"))]
        assert!(
            !presenter_wired(),
            "no DMA-BUF import entry off Linux: the rung stays refused"
        );
        assert_eq!(
            rung_eligible(
                true,
                Codec::H264,
                false,
                false,
                0,
                false,
                presenter_wired(),
                true,
                true
            ),
            presenter_wired(),
            "with every other condition met the rung opens exactly where the presenter can import"
        );
    }

    #[test]
    fn source_changed_is_the_only_rebuildable_v4l2_failure() {
        // `SourceChanged` (the driver's capture-format re-read moved after
        // open) is the parameter-change class; every other variant — the
        // BadParams shapes a session refuses at open/queue, full, timeout,
        // io — stays Other, so none of them can trigger a rebuild. The
        // driver's own coded-size check is the second signal and is compared
        // whole in `submit_frame_linux`, no classifier needed.
        use super::super::RebuildKind;
        use crate::native_decode::v4l2_decode::V4l2DecodeError;
        assert_eq!(
            rebuild_kind(&V4l2DecodeError::SourceChanged),
            RebuildKind::ParameterChange
        );
        for error in [
            V4l2DecodeError::BadParams("empty access unit"),
            V4l2DecodeError::BadParams("only 4:2:0 H.264 opens a V4L2 session"),
            V4l2DecodeError::BadParams("coded size is zero"),
            V4l2DecodeError::PipelineFull,
            V4l2DecodeError::Timeout,
            V4l2DecodeError::Overflow,
            V4l2DecodeError::AuTooLarge {
                needed: 33,
                capacity: 32,
            },
            V4l2DecodeError::Io(5, "poll capture queue"),
            V4l2DecodeError::Unsupported("no node".to_owned()),
        ] {
            assert_eq!(
                rebuild_kind(&error),
                RebuildKind::Other,
                "non-identity failure: {error:?}"
            );
        }
        // And the shared decision composes: identity change + keyframe only.
        assert!(super::super::rebuild_decision(
            rebuild_kind(&V4l2DecodeError::SourceChanged),
            true
        ));
        assert!(!super::super::rebuild_decision(
            rebuild_kind(&V4l2DecodeError::SourceChanged),
            false
        ));
    }

    #[test]
    fn drain_poll_timeout_bounds_wait_by_frame_budget_and_drops_once_own_arrives() {
        assert_eq!(drain_poll_timeout_ms(true, false, 60_000, 0), 8);
        assert_eq!(drain_poll_timeout_ms(true, false, 120_000, 0), 5);
        assert_eq!(drain_poll_timeout_ms(true, false, 120_000, 4_166), 0);
        assert_eq!(drain_poll_timeout_ms(true, true, 60_000, 0), 0);
        assert_eq!(drain_poll_timeout_ms(false, false, 60_000, 0), 0);
    }
}
