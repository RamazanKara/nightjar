//! Work video surface presentation adapter bridging `nightjar_core::work_video`
//! tracks and decoded frames into per-surface presentation buffers keyed by
//! [`SurfaceKey`].
//!
//! Includes [`DecodingWorkVideoSink`], which decodes incoming whole-frame
//! H.264 / HEVC / AV1 pictures via Nightjar Desktop's `media::VideoDecoder`
//! into tightly bounded, zero-on-clear [`DecodedWorkFrame`] buffers ready for
//! SDL3 multi-window texture presentation.
//!
//! Receiving a frame never grants input; only presenting a frame for an exact
//! surface key advances its presented revision, and `clear_surface` / `clear_all`
//! immediately wipes every buffered frame and decoder context so stale pixels
//! are never left visible on focus loss, detach, handoff, or revocation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use nightjar_core::video::{
    COLORSPACE_REC_601, COLORSPACE_REC_2020, Frame, FrameType, VIDEO_FORMAT_MASK_AV1,
    VIDEO_FORMAT_MASK_H264, VIDEO_FORMAT_MASK_H265,
};
use nightjar_core::work_video::{Error as VideoError, Picture, Track, Video};
use nightjar_policy::workstation::windows::{SurfaceKey, ViewSize, WindowController};

use super::volatile_zero_bytes;
use crate::media::ffi::{
    AV_PIX_FMT_NV12, AV_PIX_FMT_P010LE, AV_PIX_FMT_YUV420P, AV_PIX_FMT_YUV420P10LE,
    AV_PIX_FMT_YUV444P, AV_PIX_FMT_YUV444P10LE, AV_PIX_FMT_YUV444P16LE, AV_PIX_FMT_YUVJ420P,
    AV_PIX_FMT_YUVJ444P, AVFrame, AVPixelFormat, av_frame_alloc, av_frame_copy_props,
    av_frame_free, av_hwframe_transfer_data,
};
use crate::media::{
    AGAIN, Codec, FRAME_NV12, FRAME_P010, FRAME_YUV420P, FRAME_YUV420P10, FRAME_YUV444P,
    FRAME_YUV444P10, FRAME_YUV444P16, Frame as DecodedMediaFrame, Hardware, Pictures, Received,
    VideoDecoder,
};

/// Maximum decoded frame payload retained per surface (32 MiB ceiling).
pub const MAX_SURFACE_FRAME_BYTES: usize = 32 * 1024 * 1024;
/// Maximum queued encoded access units per surface on the async decode worker.
const MAX_QUEUED_DECODE_JOBS_PER_SURFACE: usize = 8;
/// Global ceiling across all surfaces on the async decode worker queue.
const MAX_TOTAL_QUEUED_DECODE_JOBS: usize = 64;

/// Maps a negotiated `rubylight-work/1` `VIDEO_FORMAT_*` mask into Nightjar's decoder codec.
pub fn codec_for_work_format(format: u32) -> Option<Codec> {
    if format & VIDEO_FORMAT_MASK_H264 != 0 {
        Some(Codec::H264)
    } else if format & VIDEO_FORMAT_MASK_H265 != 0 {
        Some(Codec::Hevc)
    } else if format & VIDEO_FORMAT_MASK_AV1 != 0 {
        Some(Codec::Av1)
    } else {
        None
    }
}

/// Decoded CPU pixel planes staged for SDL3 texture upload on one Work surface.
///
/// Every byte buffer is explicitly zeroed on `wipe()` and on `Drop` so no sensitive
/// workstation pixels linger in heap memory after clear, focus loss, or teardown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodedWorkPixels {
    /// Tightly packed 8-bit 4:2:0 planar Y, U, V (`SDL_PIXELFORMAT_IYUV`).
    Yuv420p {
        y: Vec<u8>,
        u: Vec<u8>,
        v: Vec<u8>,
        y_pitch: usize,
        uv_pitch: usize,
        full_range: bool,
        colorspace: u8,
    },
    /// Tightly packed 8-bit 4:2:0 semi-planar Y + interleaved UV (`SDL_PIXELFORMAT_NV12`).
    Nv12 {
        y: Vec<u8>,
        uv: Vec<u8>,
        y_pitch: usize,
        uv_pitch: usize,
        full_range: bool,
        colorspace: u8,
    },
    /// Packed 8-bit sRGB RGBA32 (`SDL_PIXELFORMAT_RGBA32`), used for 4:4:4 and 10-bit pictures.
    Rgba32 { bytes: Vec<u8>, pitch: usize },
}

impl DecodedWorkPixels {
    /// Total pixel bytes currently allocated.
    pub fn byte_len(&self) -> usize {
        match self {
            Self::Yuv420p { y, u, v, .. } => y.len() + u.len() + v.len(),
            Self::Nv12 { y, uv, .. } => y.len() + uv.len(),
            Self::Rgba32 { bytes, .. } => bytes.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.byte_len() == 0
    }

    /// Immediately overwrites every pixel byte with zero and clears the vectors.
    pub fn wipe(&mut self) {
        match self {
            Self::Yuv420p { y, u, v, .. } => {
                volatile_zero_bytes(y);
                y.clear();
                volatile_zero_bytes(u);
                u.clear();
                volatile_zero_bytes(v);
                v.clear();
            }
            Self::Nv12 { y, uv, .. } => {
                volatile_zero_bytes(y);
                y.clear();
                volatile_zero_bytes(uv);
                uv.clear();
            }
            Self::Rgba32 { bytes, .. } => {
                volatile_zero_bytes(bytes);
                bytes.clear();
            }
        }
    }
}

impl Drop for DecodedWorkPixels {
    fn drop(&mut self) {
        self.wipe();
    }
}

/// One decoded workstation video frame ready to upload to a surface's SDL3 window texture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedWorkFrame {
    pub surface: SurfaceKey,
    /// The window's own size on the PC. In another shape than the frame it has black bars there.
    pub window: ViewSize,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub hdr: bool,
    pub full_range: bool,
    pub colorspace: u8,
    pub frame_number: u32,
    pub is_idr: bool,
    pub pixels: DecodedWorkPixels,
}

impl DecodedWorkFrame {
    /// Immediately zeroes all pixel bytes and clears frame dimensions.
    pub fn wipe(&mut self) {
        self.pixels.wipe();
        self.width = 0;
        self.height = 0;
    }
}

struct SurfaceDecoderSlot {
    codec: Codec,
    decoder: VideoDecoder,
    using_hw: bool,
}

/// Names what stops decoding once in the log, not again for every picture that follows.
#[derive(Default)]
struct DecodeFaults {
    failing: bool,
}

impl DecodeFaults {
    /// Whether the picture was decoded.
    fn note(&mut self, decoded: Result<(), String>) -> bool {
        if let Some(why) = self.news(&decoded) {
            eprintln!("nightjar: Work: a picture can't be decoded: {why}");
        }
        decoded.is_ok()
    }

    fn news<'a>(&mut self, decoded: &'a Result<(), String>) -> Option<&'a str> {
        let was_failing = std::mem::replace(&mut self.failing, decoded.is_err());
        decoded
            .as_ref()
            .err()
            .filter(|_| !was_failing)
            .map(String::as_str)
    }
}

/// Outcome of one job processed by the background Work decode worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeOutcomeKind {
    Ready,
    Superseded,
    Failed,
}

/// Completion metadata emitted when an async Work decode job finishes, is superseded,
/// or fails (ordered by `job_id`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompletedDecode {
    pub job_id: u64,
    pub surface: SurfaceKey,
    pub frame_number: u32,
    pub is_idr: bool,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub hdr: bool,
    pub full_range: bool,
    pub kind: DecodeOutcomeKind,
}

impl CompletedDecode {
    fn status(
        job_id: u64,
        surface: SurfaceKey,
        frame_number: u32,
        is_idr: bool,
        kind: DecodeOutcomeKind,
    ) -> Self {
        Self {
            job_id,
            surface,
            frame_number,
            is_idr,
            width: 0,
            height: 0,
            format: 0,
            hdr: false,
            full_range: false,
            kind,
        }
    }
}

struct DecodeJob {
    job_id: u64,
    global_epoch: u64,
    surface_epoch: u64,
    surface: SurfaceKey,
    track: Track,
    frame_number: u32,
    is_idr: bool,
    bitstream: Vec<u8>,
}

impl Drop for DecodeJob {
    fn drop(&mut self) {
        volatile_zero_bytes(&mut self.bitstream);
        self.bitstream.clear();
    }
}

struct MailboxEntry {
    job_id: u64,
    global_epoch: u64,
    surface_epoch: u64,
    frame: DecodedWorkFrame,
}

impl Drop for MailboxEntry {
    fn drop(&mut self) {
        self.frame.wipe();
    }
}

#[derive(Default)]
struct SharedDecodeState {
    shutdown: bool,
    global_epoch: u64,
    surface_epochs: BTreeMap<SurfaceKey, u64>,
    pending_jobs: VecDeque<DecodeJob>,
    clear_all_decoders: bool,
    clear_surface_decoders: BTreeSet<SurfaceKey>,
    mailbox: BTreeMap<SurfaceKey, MailboxEntry>,
    failed_jobs: Vec<CompletedDecode>,
    spare_frames: BTreeMap<SurfaceKey, DecodedWorkFrame>,
    overflowed_surfaces: BTreeSet<SurfaceKey>,
}

struct DecodeWorkerShared {
    state: Mutex<SharedDecodeState>,
    wake: Condvar,
    active_decoders: AtomicUsize,
}

struct WorkDecodeWorker {
    shared: Arc<DecodeWorkerShared>,
    thread: Option<JoinHandle<()>>,
}

impl WorkDecodeWorker {
    fn spawn() -> Result<Self, String> {
        let shared = Arc::new(DecodeWorkerShared {
            state: Mutex::new(SharedDecodeState::default()),
            wake: Condvar::new(),
            active_decoders: AtomicUsize::new(0),
        });
        let worker_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("nightjar-work-decode".into())
            .spawn(move || run_decode_worker(worker_shared))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    fn active_decoder_count(&self) -> usize {
        self.shared.active_decoders.load(Ordering::Acquire)
    }

    fn enqueue(
        &self,
        job_id: u64,
        surface: SurfaceKey,
        track: Track,
        frame_number: u32,
        is_idr: bool,
        bitstream: &[u8],
    ) -> bool {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutdown {
            return false;
        }
        if is_idr {
            let mut kept = VecDeque::with_capacity(state.pending_jobs.len());
            let mut superseded = Vec::new();
            for old_job in state.pending_jobs.drain(..) {
                if old_job.surface == surface {
                    superseded.push(CompletedDecode::status(
                        old_job.job_id,
                        surface,
                        old_job.frame_number,
                        old_job.is_idr,
                        DecodeOutcomeKind::Superseded,
                    ));
                    // `old_job` drops here, volatile-zeroing its bitstream immediately.
                } else {
                    kept.push_back(old_job);
                }
            }
            state.failed_jobs.extend(superseded);
            state.pending_jobs = kept;
            state.overflowed_surfaces.remove(&surface);
        } else {
            if state.overflowed_surfaces.contains(&surface) {
                return false;
            }
            let queued_for_surface = state
                .pending_jobs
                .iter()
                .filter(|job| job.surface == surface)
                .count();
            if queued_for_surface >= MAX_QUEUED_DECODE_JOBS_PER_SURFACE
                || state.pending_jobs.len() >= MAX_TOTAL_QUEUED_DECODE_JOBS
            {
                state.overflowed_surfaces.insert(surface);
                return false;
            }
        }
        let global_epoch = state.global_epoch;
        let surface_epoch = *state.surface_epochs.entry(surface).or_insert(0);
        state.pending_jobs.push_back(DecodeJob {
            job_id,
            global_epoch,
            surface_epoch,
            surface,
            track,
            frame_number,
            is_idr,
            bitstream: bitstream.to_vec(),
        });
        drop(state);
        self.shared.wake.notify_one();
        true
    }

    fn clear_surface(&self, surface: SurfaceKey) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        let next = state
            .surface_epochs
            .get(&surface)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1);
        state.surface_epochs.insert(surface, next);
        state.clear_surface_decoders.insert(surface);
        state.pending_jobs.retain(|job| job.surface != surface);
        if let Some(mut entry) = state.mailbox.remove(&surface) {
            entry.frame.wipe();
        }
        if let Some(mut spare) = state.spare_frames.remove(&surface) {
            spare.wipe();
        }
        state.failed_jobs.retain(|done| done.surface != surface);
        state.overflowed_surfaces.remove(&surface);
        drop(state);
        self.shared.wake.notify_one();
    }

    fn clear_all(&self) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        state.global_epoch = state.global_epoch.wrapping_add(1);
        state.surface_epochs.clear();
        state.clear_all_decoders = true;
        state.clear_surface_decoders.clear();
        state.pending_jobs.clear();
        for (_, mut entry) in std::mem::take(&mut state.mailbox) {
            entry.frame.wipe();
        }
        for (_, mut spare) in std::mem::take(&mut state.spare_frames) {
            spare.wipe();
        }
        state.failed_jobs.clear();
        state.overflowed_surfaces.clear();
        drop(state);
        self.shared.wake.notify_one();
    }

    fn return_spare_frame(&self, surface: SurfaceKey, mut frame: DecodedWorkFrame) {
        let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.shutdown {
            frame.wipe();
            return;
        }
        if let Some(mut old) = state.spare_frames.insert(surface, frame) {
            old.wipe();
        }
    }
}

impl Drop for WorkDecodeWorker {
    fn drop(&mut self) {
        {
            let mut state = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
            state.shutdown = true;
            state.global_epoch = state.global_epoch.wrapping_add(1);
            state.surface_epochs.clear();
            state.clear_all_decoders = true;
            state.clear_surface_decoders.clear();
            state.pending_jobs.clear();
            for (_, mut entry) in std::mem::take(&mut state.mailbox) {
                entry.frame.wipe();
            }
            for (_, mut spare) in std::mem::take(&mut state.spare_frames) {
                spare.wipe();
            }
            state.failed_jobs.clear();
            state.overflowed_surfaces.clear();
        }
        self.shared.wake.notify_all();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn empty_work_frame(surface: SurfaceKey) -> DecodedWorkFrame {
    DecodedWorkFrame {
        surface,
        window: ViewSize {
            width: 0,
            height: 0,
        },
        width: 0,
        height: 0,
        format: 0,
        hdr: false,
        full_range: false,
        colorspace: 0,
        frame_number: 0,
        is_idr: false,
        pixels: DecodedWorkPixels::Rgba32 {
            bytes: Vec::new(),
            pitch: 0,
        },
    }
}

fn is_job_stale(state: &SharedDecodeState, job: &DecodeJob) -> bool {
    state.shutdown
        || job.global_epoch != state.global_epoch
        || state.surface_epochs.get(&job.surface).copied().unwrap_or(0) != job.surface_epoch
}

fn run_decode_worker(shared: Arc<DecodeWorkerShared>) {
    let mut decoders: BTreeMap<SurfaceKey, SurfaceDecoderSlot> = BTreeMap::new();
    let mut hw_fallback_surfaces: BTreeSet<SurfaceKey> = BTreeSet::new();
    let mut faults = DecodeFaults::default();
    loop {
        let (shutdown, clear_all, clear_surfaces, next_job, mut reuse_frame) = {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            while !state.shutdown
                && !state.clear_all_decoders
                && state.clear_surface_decoders.is_empty()
                && state.pending_jobs.is_empty()
            {
                state = shared.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
            let shutdown = state.shutdown;
            let clear_all = std::mem::replace(&mut state.clear_all_decoders, false);
            let clear_surfaces = std::mem::take(&mut state.clear_surface_decoders);
            let next_job = if shutdown {
                None
            } else {
                state.pending_jobs.pop_front()
            };
            let reuse_frame = next_job
                .as_ref()
                .and_then(|job| state.spare_frames.remove(&job.surface));
            (shutdown, clear_all, clear_surfaces, next_job, reuse_frame)
        };

        if clear_all || shutdown {
            decoders.clear();
            hw_fallback_surfaces.clear();
            shared.active_decoders.store(0, Ordering::Release);
            if shutdown {
                if let Some(mut frame) = reuse_frame.take() {
                    frame.wipe();
                }
                break;
            }
        } else if !clear_surfaces.is_empty() {
            for surface in clear_surfaces {
                decoders.remove(&surface);
                hw_fallback_surfaces.remove(&surface);
            }
            shared
                .active_decoders
                .store(decoders.len(), Ordering::Release);
        }

        let Some(job) = next_job else {
            continue;
        };

        let stale_before = {
            let state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            is_job_stale(&state, &job)
        };
        if stale_before {
            if let Some(mut frame) = reuse_frame.take() {
                frame.wipe();
            }
            decoders.remove(&job.surface);
            shared
                .active_decoders
                .store(decoders.len(), Ordering::Release);
            continue;
        }

        let ok = faults.note(decode_bitstream_into(
            &mut decoders,
            &mut hw_fallback_surfaces,
            &mut reuse_frame,
            job.surface,
            job.track,
            job.frame_number,
            job.is_idr,
            &job.bitstream,
        ));
        shared
            .active_decoders
            .store(decoders.len(), Ordering::Release);

        let mut drop_stale_decoder = false;
        {
            let mut state = shared.state.lock().unwrap_or_else(|e| e.into_inner());
            if is_job_stale(&state, &job) {
                if let Some(mut frame) = reuse_frame.take() {
                    frame.wipe();
                }
                drop_stale_decoder = true;
            } else if ok && let Some(frame) = reuse_frame.take() {
                let entry = MailboxEntry {
                    job_id: job.job_id,
                    global_epoch: job.global_epoch,
                    surface_epoch: job.surface_epoch,
                    frame,
                };
                if let Some(mut prev) = state.mailbox.insert(job.surface, entry) {
                    state.failed_jobs.push(CompletedDecode::status(
                        prev.job_id,
                        job.surface,
                        prev.frame.frame_number,
                        prev.frame.is_idr,
                        DecodeOutcomeKind::Superseded,
                    ));
                    // Recycle the replaced frame's buffers instead of reallocating next frame.
                    let recycled =
                        std::mem::replace(&mut prev.frame, empty_work_frame(job.surface));
                    if let Some(mut old_spare) = state.spare_frames.insert(job.surface, recycled) {
                        old_spare.wipe();
                    }
                }
            } else {
                if let Some(mut frame) = reuse_frame.take() {
                    frame.wipe();
                }
                state.failed_jobs.push(CompletedDecode::status(
                    job.job_id,
                    job.surface,
                    job.frame_number,
                    job.is_idr,
                    DecodeOutcomeKind::Failed,
                ));
            }
        }
        if drop_stale_decoder {
            decoders.remove(&job.surface);
            hw_fallback_surfaces.remove(&job.surface);
            shared
                .active_decoders
                .store(decoders.len(), Ordering::Release);
        }
        // `job` drops here, volatile-zeroing `job.bitstream`.
    }
}

fn open_work_decoder(codec: Codec, allow_hw: bool) -> Result<(VideoDecoder, bool), String> {
    if allow_hw {
        // Note: on Windows, `media::d3d11::open_device_context` requires a non-null renderer
        // `ID3D11Device` and `Hardware::Auto(null, None).order()` omits D3D11VA accordingly, so
        // standalone Work decoding falls back safely to software (`Hardware::None`) until a
        // dedicated/shared D3D11 device handle is wired into this worker.
        let order: Vec<Hardware> = Hardware::Auto(std::ptr::null_mut(), None)
            .order()
            .into_iter()
            .filter(|hw| {
                !matches!(hw, Hardware::Vulkan(gpu) if gpu.is_null())
                    && !matches!(hw, Hardware::V4l2m2m)
                    && !matches!(hw, Hardware::D3d11(dev) if dev.is_null())
            })
            .collect();
        if !order.is_empty()
            && let Ok(decoder) =
                VideoDecoder::open_any(codec, Pictures::default(), order, false, |_hw, _why| {})
        {
            return Ok((decoder, true));
        }
    }
    let decoder = VideoDecoder::open(codec, Hardware::None, 2, false)?;
    Ok((decoder, false))
}

fn ensure_surface_decoder<'a>(
    decoders: &'a mut BTreeMap<SurfaceKey, SurfaceDecoderSlot>,
    hw_fallback_surfaces: &mut BTreeSet<SurfaceKey>,
    surface: SurfaceKey,
    codec: Codec,
) -> Result<&'a mut SurfaceDecoderSlot, String> {
    let needs_open = decoders
        .get(&surface)
        .is_none_or(|slot| slot.codec != codec);
    if needs_open {
        // Drop any previous codec's decoder before opening the new one so old
        // reference pictures never survive a codec switch.
        if let Some(prev) = decoders.remove(&surface)
            && prev.codec != codec
        {
            hw_fallback_surfaces.remove(&surface);
        }
        let allow_hw = !hw_fallback_surfaces.contains(&surface);
        let (decoder, using_hw) = open_work_decoder(codec, allow_hw)?;
        decoders.insert(
            surface,
            SurfaceDecoderSlot {
                codec,
                decoder,
                using_hw,
            },
        );
    }
    Ok(decoders.get_mut(&surface).expect("inserted slot"))
}

fn decode_once(
    slot: &mut SurfaceDecoderSlot,
    target: &mut Option<DecodedWorkFrame>,
    surface: SurfaceKey,
    track: Track,
    frame_number: u32,
    is_idr: bool,
    bitstream: &[u8],
) -> Result<bool, String> {
    let pts = i64::from(frame_number);
    let mut status = slot.decoder.send(bitstream, pts);
    if status == AGAIN {
        // Drain any held picture and retry the packet once.
        while matches!(slot.decoder.receive(), Received::Frame(_)) {}
        status = slot.decoder.send(bitstream, pts);
    }
    if status < 0 {
        return Err(format!("the decoder refused it (error {status})"));
    }
    let mut latest: Option<DecodedMediaFrame> = None;
    loop {
        match slot.decoder.receive() {
            Received::Frame(pic) => latest = Some(pic),
            Received::None => break,
            Received::Error => return Err("the decoder failed".to_owned()),
        }
    }
    let Some(decoded_pic) = latest else {
        return Err("the decoder gave no picture back".to_owned());
    };
    if !extract_decoded_frame_into(surface, track, frame_number, is_idr, &decoded_pic, target) {
        return Err("the decoded picture has another size or format".to_owned());
    }
    Ok(slot.decoder.refused())
}

#[allow(clippy::too_many_arguments)]
fn decode_bitstream_into(
    decoders: &mut BTreeMap<SurfaceKey, SurfaceDecoderSlot>,
    hw_fallback_surfaces: &mut BTreeSet<SurfaceKey>,
    target: &mut Option<DecodedWorkFrame>,
    surface: SurfaceKey,
    track: Track,
    frame_number: u32,
    is_idr: bool,
    bitstream: &[u8],
) -> Result<(), String> {
    let codec = codec_for_work_format(track.format)
        .ok_or_else(|| format!("unknown video format {:#x}", track.format))?;
    if bitstream.is_empty() || track.video_width == 0 || track.video_height == 0 {
        return Err("it is empty".to_owned());
    }
    let slot = ensure_surface_decoder(decoders, hw_fallback_surfaces, surface, codec)?;
    let was_hw = slot.using_hw;
    match decode_once(
        slot,
        target,
        surface,
        track,
        frame_number,
        is_idr,
        bitstream,
    ) {
        Ok(refused) => {
            if was_hw && refused {
                hw_fallback_surfaces.insert(surface);
                if is_idr {
                    // Reopen a multi-threaded software decoder cleanly on an IDR frame.
                    decoders.remove(&surface);
                    if let Ok((decoder, using_hw)) = open_work_decoder(codec, false) {
                        decoders.insert(
                            surface,
                            SurfaceDecoderSlot {
                                codec,
                                decoder,
                                using_hw,
                            },
                        );
                        let sw_slot = decoders.get_mut(&surface).expect("inserted sw slot");
                        if let Err(why) = decode_once(
                            sw_slot,
                            target,
                            surface,
                            track,
                            frame_number,
                            is_idr,
                            bitstream,
                        ) {
                            decoders.remove(&surface);
                            if let Some(mut frame) = target.take() {
                                frame.wipe();
                            }
                            return Err(why);
                        }
                    }
                }
            }
            Ok(())
        }
        Err(why) => {
            decoders.remove(&surface);
            if was_hw {
                hw_fallback_surfaces.insert(surface);
                if is_idr {
                    // Fall back immediately to software on an independent keyframe.
                    if let Ok((decoder, using_hw)) = open_work_decoder(codec, false) {
                        decoders.insert(
                            surface,
                            SurfaceDecoderSlot {
                                codec,
                                decoder,
                                using_hw,
                            },
                        );
                        let sw_slot = decoders.get_mut(&surface).expect("inserted sw slot");
                        if decode_once(
                            sw_slot,
                            target,
                            surface,
                            track,
                            frame_number,
                            is_idr,
                            bitstream,
                        )
                        .is_ok()
                        {
                            return Ok(());
                        }
                        decoders.remove(&surface);
                    }
                }
            }
            if let Some(mut frame) = target.take() {
                frame.wipe();
            }
            Err(why)
        }
    }
}

/// Real per-surface H.264 / HEVC / AV1 decoding [`WorkVideoSink`].
///
/// Prefers platform hardware decode (`Hardware::Auto`) with graceful automatic fallback
/// to multi-threaded software (`Hardware::None`, FFmpeg / rav1d / libde265 / openh264),
/// stages bounded zero-on-clear [`DecodedWorkFrame`]s per [`SurfaceKey`] with buffer
/// reuse, and supports off-UI-thread decoding via a bounded epoch-guarded worker.
#[derive(Default)]
pub struct DecodingWorkVideoSink {
    decoders: BTreeMap<SurfaceKey, SurfaceDecoderSlot>,
    hw_fallback_surfaces: BTreeSet<SurfaceKey>,
    frames: BTreeMap<SurfaceKey, DecodedWorkFrame>,
    dirty_surfaces: BTreeSet<SurfaceKey>,
    pending_clears: BTreeSet<SurfaceKey>,
    clear_all_pending: bool,
    worker: Option<WorkDecodeWorker>,
    worker_spawn_failed: bool,
    sync_completions: Vec<CompletedDecode>,
    presented_count: u64,
    decode_failure_count: u64,
    clear_count: u64,
    faults: DecodeFaults,
}

impl DecodingWorkVideoSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn decoded_frame(&self, surface: SurfaceKey) -> Option<&DecodedWorkFrame> {
        self.frames.get(&surface)
    }

    pub fn decoded_surface_count(&self) -> usize {
        self.frames.len()
    }

    pub fn active_decoder_count(&self) -> usize {
        self.decoders.len()
            + self
                .worker
                .as_ref()
                .map_or(0, WorkDecodeWorker::active_decoder_count)
    }

    pub fn presented_count(&self) -> u64 {
        self.presented_count
    }

    pub fn decode_failure_count(&self) -> u64 {
        self.decode_failure_count
    }

    pub fn clear_count(&self) -> u64 {
        self.clear_count
    }

    /// Returns and clears the list of surfaces with newly decoded frames waiting
    /// to be uploaded and presented onto their SDL3 windows.
    pub fn take_dirty_surfaces(&mut self) -> Vec<SurfaceKey> {
        std::mem::take(&mut self.dirty_surfaces)
            .into_iter()
            .collect()
    }

    /// Clears a single surface's dirty marker after direct upload/presentation.
    pub fn clear_dirty_surface(&mut self, surface: SurfaceKey) {
        self.dirty_surfaces.remove(&surface);
    }

    /// Returns and clears pending window clear directives: `(clear_all, surfaces)`.
    pub fn take_pending_clears(&mut self) -> (bool, Vec<SurfaceKey>) {
        let all = std::mem::replace(&mut self.clear_all_pending, false);
        let surfaces = std::mem::take(&mut self.pending_clears)
            .into_iter()
            .collect();
        (all, surfaces)
    }

    /// Enqueues an encoded access unit onto the background decode worker without blocking
    /// the UI thread. Falls back to synchronous decoding if thread spawning fails.
    pub fn enqueue_bitstream(
        &mut self,
        job_id: u64,
        surface: SurfaceKey,
        track: Track,
        frame_number: u32,
        is_idr: bool,
        bitstream: &[u8],
    ) -> bool {
        if codec_for_work_format(track.format).is_none()
            || bitstream.is_empty()
            || track.video_width == 0
            || track.video_height == 0
            || bitstream.len() > MAX_SURFACE_FRAME_BYTES
        {
            self.decode_failure_count += 1;
            return self.faults.note(Err(format!(
                "format {:#x}, {}x{}, {} bytes",
                track.format,
                track.video_width,
                track.video_height,
                bitstream.len()
            )));
        }
        if self.worker.is_none() && !self.worker_spawn_failed {
            match WorkDecodeWorker::spawn() {
                Ok(worker) => self.worker = Some(worker),
                Err(_) => self.worker_spawn_failed = true,
            }
        }
        if let Some(worker) = self.worker.as_ref() {
            let queued = worker.enqueue(job_id, surface, track, frame_number, is_idr, bitstream);
            if !queued {
                self.decode_failure_count += 1;
            }
            return queued;
        }
        if self.decode_bitstream(surface, track, frame_number, is_idr, bitstream) {
            if let Some(frame) = self.frames.get(&surface) {
                self.sync_completions.push(CompletedDecode {
                    job_id,
                    surface,
                    frame_number: frame.frame_number,
                    is_idr: frame.is_idr,
                    width: frame.width,
                    height: frame.height,
                    format: frame.format,
                    hdr: frame.hdr,
                    full_range: frame.full_range,
                    kind: DecodeOutcomeKind::Ready,
                });
            }
            true
        } else {
            self.sync_completions.push(CompletedDecode::status(
                job_id,
                surface,
                frame_number,
                is_idr,
                DecodeOutcomeKind::Failed,
            ));
            false
        }
    }

    /// Drains all newly completed, superseded, or failed jobs from the background decode
    /// worker (ordered by `job_id`), moving decoded frames into `self.frames` and recycling
    /// replaced buffers back to the worker.
    pub fn drain_async_completions(&mut self) -> Vec<CompletedDecode> {
        let mut out = std::mem::take(&mut self.sync_completions);
        let Some(worker) = self.worker.as_ref() else {
            out.sort_unstable_by_key(|done| done.job_id);
            return out;
        };
        let (failed, ready): (Vec<CompletedDecode>, Vec<(SurfaceKey, MailboxEntry)>) = {
            let mut state = worker
                .shared
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let failed = std::mem::take(&mut state.failed_jobs);
            let mut ready = Vec::new();
            for (surface, mut entry) in std::mem::take(&mut state.mailbox) {
                let stale = state.shutdown
                    || entry.global_epoch != state.global_epoch
                    || state.surface_epochs.get(&surface).copied().unwrap_or(0)
                        != entry.surface_epoch;
                if stale {
                    entry.frame.wipe();
                    out.push(CompletedDecode::status(
                        entry.job_id,
                        surface,
                        entry.frame.frame_number,
                        entry.frame.is_idr,
                        DecodeOutcomeKind::Superseded,
                    ));
                } else {
                    ready.push((surface, entry));
                }
            }
            (failed, ready)
        };
        for done in failed {
            if done.kind == DecodeOutcomeKind::Failed {
                self.decode_failure_count += 1;
            }
            out.push(done);
        }
        for (surface, mut entry) in ready {
            let meta = CompletedDecode {
                job_id: entry.job_id,
                surface,
                frame_number: entry.frame.frame_number,
                is_idr: entry.frame.is_idr,
                width: entry.frame.width,
                height: entry.frame.height,
                format: entry.frame.format,
                hdr: entry.frame.hdr,
                full_range: entry.frame.full_range,
                kind: DecodeOutcomeKind::Ready,
            };
            let frame = std::mem::replace(&mut entry.frame, empty_work_frame(surface));
            if let Some(prev) = self.frames.insert(surface, frame) {
                worker.return_spare_frame(surface, prev);
            }
            self.pending_clears.remove(&surface);
            self.dirty_surfaces.insert(surface);
            self.presented_count += 1;
            out.push(meta);
        }
        out.sort_unstable_by_key(|done| done.job_id);
        out
    }

    /// Decodes one whole-frame H.264 / HEVC / AV1 bitstream picture synchronously for
    /// `surface` and stages the decoded pixel buffer for SDL3 presentation (reusing
    /// existing per-surface pixel buffers). Returns `false` on any decode or format error
    /// so the caller requests an IDR.
    pub fn decode_bitstream(
        &mut self,
        surface: SurfaceKey,
        track: Track,
        frame_number: u32,
        is_idr: bool,
        bitstream: &[u8],
    ) -> bool {
        let mut target = self.frames.remove(&surface);
        let ok = self.faults.note(decode_bitstream_into(
            &mut self.decoders,
            &mut self.hw_fallback_surfaces,
            &mut target,
            surface,
            track,
            frame_number,
            is_idr,
            bitstream,
        ));
        if ok && let Some(frame) = target {
            self.frames.insert(surface, frame);
            self.pending_clears.remove(&surface);
            self.dirty_surfaces.insert(surface);
            self.presented_count += 1;
            true
        } else {
            if let Some(mut stale) = target {
                stale.wipe();
            }
            self.decode_failure_count += 1;
            false
        }
    }
}

impl WorkVideoSink for DecodingWorkVideoSink {
    fn present_frame(&mut self, surface: SurfaceKey, track: Track, frame: &Frame) -> bool {
        self.decode_bitstream(
            surface,
            track,
            frame.number,
            frame.frame_type == FrameType::Idr,
            frame.data(),
        )
    }

    fn clear_surface(&mut self, surface: SurfaceKey) {
        if let Some(mut old) = self.frames.remove(&surface) {
            old.wipe();
        }
        self.decoders.remove(&surface);
        self.hw_fallback_surfaces.remove(&surface);
        self.sync_completions.retain(|done| done.surface != surface);
        if let Some(worker) = self.worker.as_ref() {
            worker.clear_surface(surface);
        }
        self.dirty_surfaces.remove(&surface);
        self.pending_clears.insert(surface);
        self.clear_count += 1;
    }

    fn clear_all(&mut self) {
        for (_, mut old) in std::mem::take(&mut self.frames) {
            old.wipe();
        }
        self.decoders.clear();
        self.hw_fallback_surfaces.clear();
        self.sync_completions.clear();
        if let Some(worker) = self.worker.as_ref() {
            worker.clear_all();
        }
        self.dirty_surfaces.clear();
        self.pending_clears.clear();
        self.clear_all_pending = true;
        self.clear_count += 1;
    }
}

impl Drop for DecodingWorkVideoSink {
    fn drop(&mut self) {
        self.clear_all();
    }
}

fn prepare_reuse_buf(buf: &mut Vec<u8>, total: usize) {
    if buf.len() > total {
        volatile_zero_bytes(&mut buf[total..]);
        buf.truncate(total);
    } else if buf.capacity() < total {
        // Zero existing pixels before dropping/reallocating the old backing buffer.
        volatile_zero_bytes(buf);
        buf.clear();
        buf.reserve_exact(total);
    }
}

fn copy_plane_rows_into(
    src: *const u8,
    stride: i32,
    row_bytes: usize,
    height: usize,
    dst: &mut Vec<u8>,
) -> bool {
    if src.is_null() || stride <= 0 || row_bytes == 0 || height == 0 {
        return false;
    }
    let stride = stride as usize;
    if stride < row_bytes {
        return false;
    }
    let Some(total) = row_bytes.checked_mul(height) else {
        return false;
    };
    if total > MAX_SURFACE_FRAME_BYTES {
        return false;
    }
    prepare_reuse_buf(dst, total);
    if stride == row_bytes {
        // SAFETY: FFmpeg guarantees `src` holds at least `height * stride` readable bytes,
        // and `stride == row_bytes` so `height * stride == total`.
        let src_all = unsafe { std::slice::from_raw_parts(src, total) };
        if dst.len() == total {
            dst.copy_from_slice(src_all);
        } else {
            dst.clear();
            dst.extend_from_slice(src_all);
        }
        return true;
    }
    if dst.len() == total {
        for row in 0..height {
            // SAFETY: FFmpeg guarantees `src` holds at least `height * stride` readable bytes.
            let src_row = unsafe { std::slice::from_raw_parts(src.add(row * stride), row_bytes) };
            let off = row * row_bytes;
            dst[off..off + row_bytes].copy_from_slice(src_row);
        }
    } else {
        dst.clear();
        for row in 0..height {
            // SAFETY: FFmpeg guarantees `src` holds at least `height * stride` readable bytes.
            let src_row = unsafe { std::slice::from_raw_parts(src.add(row * stride), row_bytes) };
            dst.extend_from_slice(src_row);
        }
    }
    true
}

const YUV_FP_SHIFT: i32 = 14;
const YUV_FP_SCALE: f64 = (1 << YUV_FP_SHIFT) as f64;
const YUV_FP_HALF: i32 = 1 << (YUV_FP_SHIFT - 1);

#[derive(Clone, Copy)]
struct YuvToRgbaCoeffs {
    y_bias: i32,
    c_bias: i32,
    cy: i32,
    cr_r: i32,
    cb_g: i32,
    cr_g: i32,
    cb_b: i32,
}

impl YuvToRgbaCoeffs {
    fn new(colorspace: u8, full_range: bool, ten_bit: bool) -> Self {
        let (kr, kb): (f64, f64) = match colorspace {
            COLORSPACE_REC_601 => (0.299, 0.114),
            COLORSPACE_REC_2020 => (0.2627, 0.0593),
            _ => (0.2126, 0.0722), // Rec. 709 default
        };
        let kg = 1.0 - kr - kb;
        let (y_bias, c_bias, y_range, c_range) = match (ten_bit, full_range) {
            (false, true) => (0, 128, 255.0, 255.0),
            (false, false) => (16, 128, 219.0, 224.0),
            (true, true) => (0, 512, 1023.0, 1023.0),
            (true, false) => (64, 512, 876.0, 896.0),
        };
        let fp = |v: f64| (v * YUV_FP_SCALE).round() as i32;
        Self {
            y_bias,
            c_bias,
            cy: fp(255.0 / y_range),
            cr_r: fp(255.0 * 2.0 * (1.0 - kr) / c_range),
            cb_g: fp(-255.0 * (2.0 * kb * (1.0 - kb) / kg) / c_range),
            cr_g: fp(-255.0 * (2.0 * kr * (1.0 - kr) / kg) / c_range),
            cb_b: fp(255.0 * 2.0 * (1.0 - kb) / c_range),
        }
    }

    #[inline(always)]
    fn chroma_terms(self, u: u16, v: u16) -> (i32, i32, i32) {
        let cb = i32::from(u) - self.c_bias;
        let cr = i32::from(v) - self.c_bias;
        (
            self.cr_r * cr,
            self.cb_g * cb + self.cr_g * cr,
            self.cb_b * cb,
        )
    }

    #[inline(always)]
    fn convert_with_chroma(self, y: u16, r_c: i32, g_c: i32, b_c: i32) -> [u8; 4] {
        let yv = (i32::from(y) - self.y_bias) * self.cy + YUV_FP_HALF;
        let r = (yv + r_c) >> YUV_FP_SHIFT;
        let g = (yv + g_c) >> YUV_FP_SHIFT;
        let b = (yv + b_c) >> YUV_FP_SHIFT;
        [
            r.clamp(0, 255) as u8,
            g.clamp(0, 255) as u8,
            b.clamp(0, 255) as u8,
            255,
        ]
    }

    #[inline(always)]
    fn convert(self, y: u16, u: u16, v: u16) -> [u8; 4] {
        let (r_c, g_c, b_c) = self.chroma_terms(u, v);
        self.convert_with_chroma(y, r_c, g_c, b_c)
    }
}

struct PlanarSpec {
    width: usize,
    height: usize,
    chroma444: bool,
    ten_bit: bool,
    high_bits_16: bool,
    full_range: bool,
    colorspace: u8,
}

// Keep one fixed-point implementation for all CPUs. Compiling these loops
// for AVX2 lets LLVM vectorize the 32-bit multiplies, clamps and RGBA stores.
fn convert_planar_to_rgba32_into(
    spec: PlanarSpec,
    data: [*mut u8; 3],
    linesize: [i32; 3],
    rgba: &mut Vec<u8>,
) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        #[target_feature(enable = "avx2")]
        unsafe fn avx2(
            spec: PlanarSpec,
            data: [*mut u8; 3],
            linesize: [i32; 3],
            rgba: &mut Vec<u8>,
        ) -> Option<usize> {
            convert_planar(spec, data, linesize, rgba)
        }
        // SAFETY: this CPU and OS have AVX2 enabled, as checked above.
        return unsafe { avx2(spec, data, linesize, rgba) };
    }
    convert_planar(spec, data, linesize, rgba)
}

#[inline(always)]
fn convert_planar(
    spec: PlanarSpec,
    data: [*mut u8; 3],
    linesize: [i32; 3],
    rgba: &mut Vec<u8>,
) -> Option<usize> {
    let PlanarSpec {
        width,
        height,
        chroma444,
        ten_bit,
        high_bits_16,
        full_range,
        colorspace,
    } = spec;
    if data[0].is_null()
        || data[1].is_null()
        || data[2].is_null()
        || linesize[0] <= 0
        || linesize[1] <= 0
        || linesize[2] <= 0
    {
        return None;
    }
    let pitch = width.checked_mul(4)?;
    let total = pitch.checked_mul(height)?;
    if total > MAX_SURFACE_FRAME_BYTES {
        return None;
    }
    let y_stride = linesize[0] as usize;
    let u_stride = linesize[1] as usize;
    let v_stride = linesize[2] as usize;
    let sample_bytes = if ten_bit { 2 } else { 1 };
    let chroma_w = if chroma444 { width } else { width.div_ceil(2) };
    if y_stride < width * sample_bytes
        || u_stride < chroma_w * sample_bytes
        || v_stride < chroma_w * sample_bytes
    {
        return None;
    }

    prepare_reuse_buf(rgba, total);
    let coeffs = YuvToRgbaCoeffs::new(colorspace, full_range, ten_bit);
    // SAFETY: `prepare_reuse_buf` ensured `rgba.capacity() >= total` (`width * height * 4`).
    // `MaybeUninit<[u8; 4]>` has alignment 1 (matching `u8`) and imposes no initialization
    // invariant on uninitialized spare capacity; every element is written via
    // `MaybeUninit::write` below before `rgba.set_len(total)`.
    let dst_pixels = unsafe {
        std::slice::from_raw_parts_mut(
            rgba.as_mut_ptr().cast::<std::mem::MaybeUninit<[u8; 4]>>(),
            width * height,
        )
    };
    if ten_bit {
        #[inline(always)]
        fn convert_10bit<const SHIFT6: bool>(
            spec: &PlanarSpec,
            chroma_w: usize,
            data: [*mut u8; 3],
            strides: [usize; 3],
            coeffs: YuvToRgbaCoeffs,
            dst_pixels: &mut [std::mem::MaybeUninit<[u8; 4]>],
        ) {
            let (width, height, chroma444) = (spec.width, spec.height, spec.chroma444);
            let [y_stride, u_stride, v_stride] = strides;
            #[inline(always)]
            fn sample10<const SHIFT6: bool>(b: [u8; 2]) -> u16 {
                let raw = u16::from_le_bytes(b);
                if SHIFT6 { raw >> 6 } else { raw & 0x3FF }
            }
            if chroma444 {
                for y in 0..height {
                    // SAFETY: Caller verified plane 0 holds `height * y_stride` readable bytes (`y_stride >= width * 2`).
                    let y_row =
                        unsafe { std::slice::from_raw_parts(data[0].add(y * y_stride), width * 2) };
                    // SAFETY: Caller verified plane 1 holds `height * u_stride` readable bytes (`u_stride >= width * 2`).
                    let u_row =
                        unsafe { std::slice::from_raw_parts(data[1].add(y * u_stride), width * 2) };
                    // SAFETY: Caller verified plane 2 holds `height * v_stride` readable bytes (`v_stride >= width * 2`).
                    let v_row =
                        unsafe { std::slice::from_raw_parts(data[2].add(y * v_stride), width * 2) };
                    let dst_row = &mut dst_pixels[y * width..(y + 1) * width];
                    for (((dst, &yb), &ub), &vb) in dst_row
                        .iter_mut()
                        .zip(y_row.as_chunks::<2>().0)
                        .zip(u_row.as_chunks::<2>().0)
                        .zip(v_row.as_chunks::<2>().0)
                    {
                        dst.write(coeffs.convert(
                            sample10::<SHIFT6>(yb),
                            sample10::<SHIFT6>(ub),
                            sample10::<SHIFT6>(vb),
                        ));
                    }
                }
            } else {
                let pairs = width / 2;
                let odd = width & 1 != 0;
                for y in 0..height {
                    let cy = y >> 1;
                    // SAFETY: Caller verified plane 0 holds `height * y_stride` readable bytes (`y_stride >= width * 2`).
                    let y_row =
                        unsafe { std::slice::from_raw_parts(data[0].add(y * y_stride), width * 2) };
                    // SAFETY: Caller verified plane 1 holds `chroma_h * u_stride` readable bytes (`u_stride >= chroma_w * 2`).
                    let u_row = unsafe {
                        std::slice::from_raw_parts(data[1].add(cy * u_stride), chroma_w * 2)
                    };
                    // SAFETY: Caller verified plane 2 holds `chroma_h * v_stride` readable bytes (`v_stride >= chroma_w * 2`).
                    let v_row = unsafe {
                        std::slice::from_raw_parts(data[2].add(cy * v_stride), chroma_w * 2)
                    };
                    let y_pairs = y_row.as_chunks::<4>().0;
                    let u_samples = u_row.as_chunks::<2>().0;
                    let v_samples = v_row.as_chunks::<2>().0;
                    let dst_row = &mut dst_pixels[y * width..(y + 1) * width];
                    for (((dst_pair, &yb), &ub), &vb) in dst_row
                        .as_chunks_mut::<2>()
                        .0
                        .iter_mut()
                        .zip(&y_pairs[..pairs])
                        .zip(&u_samples[..pairs])
                        .zip(&v_samples[..pairs])
                    {
                        let (r_c, g_c, b_c) =
                            coeffs.chroma_terms(sample10::<SHIFT6>(ub), sample10::<SHIFT6>(vb));
                        dst_pair[0].write(coeffs.convert_with_chroma(
                            sample10::<SHIFT6>([yb[0], yb[1]]),
                            r_c,
                            g_c,
                            b_c,
                        ));
                        dst_pair[1].write(coeffs.convert_with_chroma(
                            sample10::<SHIFT6>([yb[2], yb[3]]),
                            r_c,
                            g_c,
                            b_c,
                        ));
                    }
                    if odd {
                        let yv = sample10::<SHIFT6>([y_row[pairs * 4], y_row[pairs * 4 + 1]]);
                        dst_row[width - 1].write(coeffs.convert(
                            yv,
                            sample10::<SHIFT6>(u_samples[pairs]),
                            sample10::<SHIFT6>(v_samples[pairs]),
                        ));
                    }
                }
            }
        }
        let strides = [y_stride, u_stride, v_stride];
        if high_bits_16 {
            convert_10bit::<true>(&spec, chroma_w, data, strides, coeffs, dst_pixels);
        } else {
            convert_10bit::<false>(&spec, chroma_w, data, strides, coeffs, dst_pixels);
        }
    } else if chroma444 {
        for y in 0..height {
            // SAFETY: FFmpeg guarantees plane 0 holds `height * y_stride` readable bytes (`y_stride >= width`).
            let y_row = unsafe { std::slice::from_raw_parts(data[0].add(y * y_stride), width) };
            // SAFETY: FFmpeg guarantees plane 1 holds `height * u_stride` readable bytes (`u_stride >= width`).
            let u_row = unsafe { std::slice::from_raw_parts(data[1].add(y * u_stride), width) };
            // SAFETY: FFmpeg guarantees plane 2 holds `height * v_stride` readable bytes (`v_stride >= width`).
            let v_row = unsafe { std::slice::from_raw_parts(data[2].add(y * v_stride), width) };
            let dst_row = &mut dst_pixels[y * width..(y + 1) * width];
            for (((dst, &yv), &uv), &vv) in dst_row.iter_mut().zip(y_row).zip(u_row).zip(v_row) {
                dst.write(coeffs.convert(u16::from(yv), u16::from(uv), u16::from(vv)));
            }
        }
    } else {
        let pairs = width / 2;
        let odd = width & 1 != 0;
        for y in 0..height {
            let cy = y >> 1;
            // SAFETY: FFmpeg guarantees plane 0 holds `height * y_stride` readable bytes (`y_stride >= width`).
            let y_row = unsafe { std::slice::from_raw_parts(data[0].add(y * y_stride), width) };
            // SAFETY: FFmpeg guarantees plane 1 holds `chroma_h * u_stride` readable bytes (`u_stride >= chroma_w`).
            let u_row = unsafe { std::slice::from_raw_parts(data[1].add(cy * u_stride), chroma_w) };
            // SAFETY: FFmpeg guarantees plane 2 holds `chroma_h * v_stride` readable bytes (`v_stride >= chroma_w`).
            let v_row = unsafe { std::slice::from_raw_parts(data[2].add(cy * v_stride), chroma_w) };
            let dst_row = &mut dst_pixels[y * width..(y + 1) * width];
            for (((dst_pair, &yp), &uv), &vv) in dst_row
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(y_row.as_chunks::<2>().0)
                .zip(&u_row[..pairs])
                .zip(&v_row[..pairs])
            {
                let (r_c, g_c, b_c) = coeffs.chroma_terms(u16::from(uv), u16::from(vv));
                dst_pair[0].write(coeffs.convert_with_chroma(u16::from(yp[0]), r_c, g_c, b_c));
                dst_pair[1].write(coeffs.convert_with_chroma(u16::from(yp[1]), r_c, g_c, b_c));
            }
            if odd {
                dst_row[width - 1].write(coeffs.convert(
                    u16::from(y_row[width - 1]),
                    u16::from(u_row[pairs]),
                    u16::from(v_row[pairs]),
                ));
            }
        }
    }
    // SAFETY: every `MaybeUninit<[u8; 4]>` element in `0..width * height` (all `total` bytes)
    // was unconditionally initialized above.
    unsafe { rgba.set_len(total) };
    Some(pitch)
}

fn convert_p010_to_rgba32_into(
    width: usize,
    height: usize,
    data: [*mut u8; 3],
    linesize: [i32; 3],
    full_range: bool,
    colorspace: u8,
    rgba: &mut Vec<u8>,
) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") {
        #[target_feature(enable = "avx2")]
        unsafe fn avx2(
            width: usize,
            height: usize,
            data: [*mut u8; 3],
            linesize: [i32; 3],
            full_range: bool,
            colorspace: u8,
            rgba: &mut Vec<u8>,
        ) -> Option<usize> {
            convert_p010(width, height, data, linesize, full_range, colorspace, rgba)
        }
        // SAFETY: this CPU and OS have AVX2 enabled, as checked above.
        return unsafe { avx2(width, height, data, linesize, full_range, colorspace, rgba) };
    }
    convert_p010(width, height, data, linesize, full_range, colorspace, rgba)
}

#[inline(always)]
fn convert_p010(
    width: usize,
    height: usize,
    data: [*mut u8; 3],
    linesize: [i32; 3],
    full_range: bool,
    colorspace: u8,
    rgba: &mut Vec<u8>,
) -> Option<usize> {
    if data[0].is_null() || data[1].is_null() || linesize[0] <= 0 || linesize[1] <= 0 {
        return None;
    }
    let pitch = width.checked_mul(4)?;
    let total = pitch.checked_mul(height)?;
    if total > MAX_SURFACE_FRAME_BYTES {
        return None;
    }
    let y_stride = linesize[0] as usize;
    let uv_stride = linesize[1] as usize;
    let chroma_w = width.div_ceil(2);
    if y_stride < width * 2 || uv_stride < chroma_w * 4 {
        return None;
    }
    prepare_reuse_buf(rgba, total);
    let coeffs = YuvToRgbaCoeffs::new(colorspace, full_range, true);
    // SAFETY: `prepare_reuse_buf` ensured `rgba.capacity() >= total` (`width * height * 4`).
    // `MaybeUninit<[u8; 4]>` has alignment 1 (matching `u8`) and imposes no initialization
    // invariant on uninitialized spare capacity; every element is written via
    // `MaybeUninit::write` below before `rgba.set_len(total)`.
    let dst_pixels = unsafe {
        std::slice::from_raw_parts_mut(
            rgba.as_mut_ptr().cast::<std::mem::MaybeUninit<[u8; 4]>>(),
            width * height,
        )
    };
    let pairs = width / 2;
    let odd = width & 1 != 0;
    for y in 0..height {
        let cy = y >> 1;
        // SAFETY: FFmpeg guarantees P010 luma plane (`data[0]`) holds at least `height * y_stride` readable bytes,
        // and `y_stride >= width * 2` was checked above.
        let y_row = unsafe { std::slice::from_raw_parts(data[0].add(y * y_stride), width * 2) };
        // SAFETY: FFmpeg guarantees P010 interleaved chroma plane (`data[1]`) holds at least `(height / 2) * uv_stride`
        // readable bytes, and `uv_stride >= chroma_w * 4` was checked above.
        let uv_row =
            unsafe { std::slice::from_raw_parts(data[1].add(cy * uv_stride), chroma_w * 4) };
        let dst_row = &mut dst_pixels[y * width..(y + 1) * width];
        let uv_pairs = uv_row.as_chunks::<4>().0;
        for ((dst_pair, &yb), &uvb) in dst_row
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(y_row.as_chunks::<4>().0)
            .zip(&uv_pairs[..pairs])
        {
            let uv = u16::from_le_bytes([uvb[0], uvb[1]]) >> 6;
            let vv = u16::from_le_bytes([uvb[2], uvb[3]]) >> 6;
            let (r_c, g_c, b_c) = coeffs.chroma_terms(uv, vv);
            let y0 = u16::from_le_bytes([yb[0], yb[1]]) >> 6;
            let y1 = u16::from_le_bytes([yb[2], yb[3]]) >> 6;
            dst_pair[0].write(coeffs.convert_with_chroma(y0, r_c, g_c, b_c));
            dst_pair[1].write(coeffs.convert_with_chroma(y1, r_c, g_c, b_c));
        }
        if odd {
            let yv = u16::from_le_bytes([y_row[pairs * 4], y_row[pairs * 4 + 1]]) >> 6;
            let uvb = uv_pairs[pairs];
            let uv = u16::from_le_bytes([uvb[0], uvb[1]]) >> 6;
            let vv = u16::from_le_bytes([uvb[2], uvb[3]]) >> 6;
            dst_row[width - 1].write(coeffs.convert(yv, uv, vv));
        }
    }
    // SAFETY: every `MaybeUninit<[u8; 4]>` element in `0..width * height` (all `total` bytes)
    // was unconditionally initialized above.
    unsafe { rgba.set_len(total) };
    Some(pitch)
}

struct TransferredAvFrame(*mut AVFrame);

impl Drop for TransferredAvFrame {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by `av_frame_alloc` and is exclusively owned here.
            unsafe { av_frame_free(&mut self.0) };
        }
    }
}

fn frame_kind_from_av_pix_fmt(format: AVPixelFormat) -> Option<i32> {
    match format {
        AV_PIX_FMT_YUV420P | AV_PIX_FMT_YUVJ420P => Some(FRAME_YUV420P),
        AV_PIX_FMT_NV12 => Some(FRAME_NV12),
        AV_PIX_FMT_P010LE => Some(FRAME_P010),
        AV_PIX_FMT_YUV444P | AV_PIX_FMT_YUVJ444P => Some(FRAME_YUV444P),
        AV_PIX_FMT_YUV420P10LE => Some(FRAME_YUV420P10),
        AV_PIX_FMT_YUV444P10LE => Some(FRAME_YUV444P10),
        AV_PIX_FMT_YUV444P16LE => Some(FRAME_YUV444P16),
        _ => None,
    }
}

type CpuTransferredFrame = (
    TransferredAvFrame,
    i32,
    usize,
    usize,
    [*mut u8; 3],
    [i32; 3],
    i32,
    bool,
);

fn is_yuvj_full_range(format: AVPixelFormat) -> bool {
    matches!(format, AV_PIX_FMT_YUVJ420P | AV_PIX_FMT_YUVJ444P)
}

fn transfer_hw_frame_to_cpu(decoded: &DecodedMediaFrame) -> Option<CpuTransferredFrame> {
    let raw = decoded.raw_ptr()?;
    // SAFETY: `raw` is a live `AVFrame` owned by `decoded`.
    let has_hw_ctx = unsafe { !(*raw).hw_frames_ctx.is_null() };
    if !has_hw_ctx {
        return None;
    }
    // SAFETY: allocates an empty `AVFrame` immediately wrapped in `TransferredAvFrame` for RAII free.
    let dst = TransferredAvFrame(unsafe { av_frame_alloc() });
    if dst.0.is_null() {
        return None;
    }
    // SAFETY: `dst.0` is an empty `AVFrame` and `raw` is a live hardware `AVFrame`.
    let status = unsafe { av_hwframe_transfer_data(dst.0, raw, 0) };
    if status < 0 {
        return None;
    }
    // SAFETY: both `dst.0` and `raw` are live `AVFrame`s; copy color range/space and metadata props.
    if unsafe { av_frame_copy_props(dst.0, raw) } < 0 {
        return None;
    }
    // SAFETY: `av_hwframe_transfer_data` succeeded and populated `dst.0` with CPU plane pointers.
    let (width, height, format, data, linesize, color_range) = unsafe {
        let f = &*dst.0;
        (
            f.width,
            f.height,
            f.format as AVPixelFormat,
            [f.data[0], f.data[1], f.data[2]],
            [f.linesize[0], f.linesize[1], f.linesize[2]],
            f.color_range as i32,
        )
    };
    if width <= 0 || height <= 0 {
        return None;
    }
    let kind = frame_kind_from_av_pix_fmt(format)?;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    decoded.readback(crate::media::Readback::Work, format, "Work surface requires CPU planes");
    let yuvj_full_range = is_yuvj_full_range(format);
    Some((
        dst,
        kind,
        width as usize,
        height as usize,
        data,
        linesize,
        color_range,
        yuvj_full_range,
    ))
}

fn take_reusable_rgba(target: &mut Option<DecodedWorkFrame>) -> Vec<u8> {
    match target.take() {
        Some(mut old) => match &mut old.pixels {
            DecodedWorkPixels::Rgba32 { bytes, .. } => std::mem::take(bytes),
            other => {
                other.wipe();
                Vec::new()
            }
        },
        None => Vec::new(),
    }
}

fn extract_decoded_frame_into(
    surface: SurfaceKey,
    track: Track,
    frame_number: u32,
    is_idr: bool,
    decoded: &DecodedMediaFrame,
    target: &mut Option<DecodedWorkFrame>,
) -> bool {
    let info = decoded.info();
    let (_transferred, kind, width, height, data, linesize, color_range, yuvj_full_range) =
        match info.kind {
            FRAME_YUV420P | FRAME_NV12 | FRAME_P010 | FRAME_YUV444P | FRAME_YUV420P10
            | FRAME_YUV444P10 | FRAME_YUV444P16 => {
                if info.width <= 0 || info.height <= 0 {
                    return false;
                }
                let raw_yuvj = decoded.raw_ptr().is_some_and(|raw| {
                    // SAFETY: `raw` is a live `AVFrame` owned by `decoded`.
                    let format = unsafe { (*raw).format as AVPixelFormat };
                    is_yuvj_full_range(format)
                });
                (
                    None,
                    info.kind,
                    info.width as usize,
                    info.height as usize,
                    info.data,
                    info.linesize,
                    info.color_range,
                    raw_yuvj,
                )
            }
            _ => {
                let Some((dst, kind, w, h, data, linesize, cr, yuvj)) =
                    transfer_hw_frame_to_cpu(decoded)
                else {
                    return false;
                };
                (
                    Some(dst),
                    kind,
                    w,
                    h,
                    data,
                    linesize,
                    if cr != 0 { cr } else { info.color_range },
                    yuvj,
                )
            }
        };
    let full_range = track.full_range || color_range == 2 || yuvj_full_range;
    let colorspace = track.colorspace;

    let pixels = match kind {
        FRAME_YUV420P => {
            let cw = width.div_ceil(2);
            let ch = height.div_ceil(2);
            let Some(total) = width
                .checked_mul(height)
                .and_then(|y| cw.checked_mul(ch)?.checked_mul(2)?.checked_add(y))
            else {
                return false;
            };
            if total > MAX_SURFACE_FRAME_BYTES {
                return false;
            }
            let (mut y, mut u, mut v) = match target.take() {
                Some(mut old) => match &mut old.pixels {
                    DecodedWorkPixels::Yuv420p { y, u, v, .. } => {
                        (std::mem::take(y), std::mem::take(u), std::mem::take(v))
                    }
                    other => {
                        other.wipe();
                        (Vec::new(), Vec::new(), Vec::new())
                    }
                },
                None => (Vec::new(), Vec::new(), Vec::new()),
            };
            if !copy_plane_rows_into(data[0], linesize[0], width, height, &mut y)
                || !copy_plane_rows_into(data[1], linesize[1], cw, ch, &mut u)
                || !copy_plane_rows_into(data[2], linesize[2], cw, ch, &mut v)
            {
                volatile_zero_bytes(&mut y);
                volatile_zero_bytes(&mut u);
                volatile_zero_bytes(&mut v);
                return false;
            }
            DecodedWorkPixels::Yuv420p {
                y,
                u,
                v,
                y_pitch: width,
                uv_pitch: cw,
                full_range,
                colorspace,
            }
        }
        FRAME_NV12 => {
            let ch = height.div_ceil(2);
            let Some(uv_row_bytes) = width.div_ceil(2).checked_mul(2) else {
                return false;
            };
            let Some(total) = width
                .checked_mul(height)
                .and_then(|y| uv_row_bytes.checked_mul(ch)?.checked_add(y))
            else {
                return false;
            };
            if total > MAX_SURFACE_FRAME_BYTES {
                return false;
            }
            let (mut y, mut uv) = match target.take() {
                Some(mut old) => match &mut old.pixels {
                    DecodedWorkPixels::Nv12 { y, uv, .. } => {
                        (std::mem::take(y), std::mem::take(uv))
                    }
                    other => {
                        other.wipe();
                        (Vec::new(), Vec::new())
                    }
                },
                None => (Vec::new(), Vec::new()),
            };
            if !copy_plane_rows_into(data[0], linesize[0], width, height, &mut y)
                || !copy_plane_rows_into(data[1], linesize[1], uv_row_bytes, ch, &mut uv)
            {
                volatile_zero_bytes(&mut y);
                volatile_zero_bytes(&mut uv);
                return false;
            }
            DecodedWorkPixels::Nv12 {
                y,
                uv,
                y_pitch: width,
                uv_pitch: uv_row_bytes,
                full_range,
                colorspace,
            }
        }
        FRAME_P010 => {
            let mut rgba = take_reusable_rgba(target);
            let Some(pitch) = convert_p010_to_rgba32_into(
                width, height, data, linesize, full_range, colorspace, &mut rgba,
            ) else {
                volatile_zero_bytes(&mut rgba);
                return false;
            };
            DecodedWorkPixels::Rgba32 { bytes: rgba, pitch }
        }
        FRAME_YUV444P | FRAME_YUV420P10 | FRAME_YUV444P10 | FRAME_YUV444P16 => {
            let (chroma444, ten_bit, high_bits_16) = match kind {
                FRAME_YUV444P => (true, false, false),
                FRAME_YUV420P10 => (false, true, false),
                FRAME_YUV444P10 => (true, true, false),
                _ => (true, true, true),
            };
            let mut rgba = take_reusable_rgba(target);
            let Some(pitch) = convert_planar_to_rgba32_into(
                PlanarSpec {
                    width,
                    height,
                    chroma444,
                    ten_bit,
                    high_bits_16,
                    full_range,
                    colorspace,
                },
                data,
                linesize,
                &mut rgba,
            ) else {
                volatile_zero_bytes(&mut rgba);
                return false;
            };
            DecodedWorkPixels::Rgba32 { bytes: rgba, pitch }
        }
        _ => return false,
    };

    *target = Some(DecodedWorkFrame {
        surface,
        window: ViewSize {
            width: track.width,
            height: track.height,
        },
        width: width as u32,
        height: height as u32,
        format: track.format,
        hdr: track.hdr,
        full_range,
        colorspace,
        frame_number,
        is_idr,
        pixels,
    });
    true
}

/// Metadata and pixel/bitstream state for one presented workstation surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentedSurfaceFrame {
    pub surface: SurfaceKey,
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub hdr: bool,
    pub full_range: bool,
    pub frame_number: u32,
    pub is_idr: bool,
    /// Last decoded/staged frame payload bytes; wiped immediately on clear/detach/drop.
    pub payload: Vec<u8>,
}

impl Drop for PresentedSurfaceFrame {
    fn drop(&mut self) {
        volatile_zero_bytes(&mut self.payload);
        self.payload.clear();
    }
}

/// Sink notified when a workstation video frame is presented or cleared on a surface.
pub trait WorkVideoSink {
    /// Decodes/uploads a frame for `surface` with negotiated `track` parameters.
    /// Returning `false` reports decode/present failure so the caller requests an IDR.
    fn present_frame(&mut self, surface: SurfaceKey, track: Track, frame: &Frame) -> bool;

    /// Whether [`WorkVideoAdapter`] should retain a copy of the encoded bitstream in
    /// [`PresentedSurfaceFrame::payload`]. Decoding sinks hold pixels and do not read it.
    fn retains_encoded_payload(&self) -> bool {
        false
    }

    /// Immediately clears any presented pixels on `surface` (e.g. black/blank frame).
    fn clear_surface(&mut self, surface: SurfaceKey);

    /// Immediately clears every managed surface.
    fn clear_all(&mut self);
}

/// Default in-memory sink used when no GPU/SDL3 texture backend is attached (and in unit tests).
#[derive(Default)]
pub struct NoopVideoSink {
    pub presented_count: u64,
    pub cleared_surfaces: Vec<SurfaceKey>,
    pub clear_all_count: u64,
}

impl WorkVideoSink for NoopVideoSink {
    fn present_frame(&mut self, _surface: SurfaceKey, _track: Track, _frame: &Frame) -> bool {
        self.presented_count += 1;
        true
    }

    fn clear_surface(&mut self, surface: SurfaceKey) {
        self.cleared_surfaces.push(surface);
    }

    fn clear_all(&mut self) {
        self.clear_all_count += 1;
    }
}

/// Per-surface Work video adapter tracking active surface frames and enforcing immediate wipe
/// on detach, focus loss, handoff, or revocation.
#[derive(Default)]
pub struct WorkVideoAdapter {
    surfaces: BTreeMap<SurfaceKey, PresentedSurfaceFrame>,
    idr_requested: BTreeMap<SurfaceKey, bool>,
}

impl WorkVideoAdapter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Presents one authenticated [`Picture`] from [`Video`] through `sink` and updates the
    /// [`WindowController`]'s presented frame state. On sink failure, marks the surface as needing
    /// an independent keyframe and never retains partial pixels.
    pub fn present_picture<S: WorkVideoSink>(
        &mut self,
        video: &mut Video,
        controller: &mut WindowController,
        picture: Picture,
        sink: &mut S,
    ) -> Result<(), VideoError> {
        let surface = picture.surface();
        let revision = picture.revision();
        let mut staged: Option<PresentedSurfaceFrame> = None;

        let needs_idr = self.needs_idr(surface);
        let retain_payload = sink.retains_encoded_payload();
        let result = video.present(controller, picture, |track, frame| {
            // H2: When a keyframe was requested (e.g. after focus-loss clearing), reject
            // non-IDR delta frames until an independent IDR frame arrives cleanly.
            if needs_idr && frame.frame_type != FrameType::Idr {
                return false;
            }
            if !sink.present_frame(surface, track, frame) {
                return false;
            }
            let data = frame.data();
            let payload = if retain_payload && data.len() <= MAX_SURFACE_FRAME_BYTES {
                data.to_vec()
            } else {
                Vec::new()
            };
            staged = Some(PresentedSurfaceFrame {
                surface,
                revision,
                width: track.video_width,
                height: track.video_height,
                format: track.format,
                hdr: track.hdr,
                full_range: track.full_range,
                frame_number: frame.number,
                is_idr: frame.frame_type == FrameType::Idr,
                payload,
            });
            true
        });

        match result {
            Ok(()) => {
                if let Some(frame) = staged {
                    self.surfaces.insert(surface, frame);
                    self.idr_requested.remove(&surface);
                }
                Ok(())
            }
            Err(err) => {
                self.idr_requested.insert(surface, true);
                Err(err)
            }
        }
    }

    /// Records a directly decoded frame (used by local presentation tests and
    /// monitor/window surface bridges). Returns `false` if dimensions are zero or
    /// `payload` exceeds the bounded ceiling.
    pub fn record_presented_frame(&mut self, frame: PresentedSurfaceFrame) -> bool {
        if frame.width == 0 || frame.height == 0 || frame.payload.len() > MAX_SURFACE_FRAME_BYTES {
            return false;
        }
        let surface = frame.surface;
        self.surfaces.insert(surface, frame);
        self.idr_requested.remove(&surface);
        true
    }

    /// Returns the last presented frame for `surface`, if not cleared.
    pub fn frame(&self, surface: SurfaceKey) -> Option<&PresentedSurfaceFrame> {
        self.surfaces.get(&surface)
    }

    /// Number of surfaces currently holding a presented frame.
    pub fn presented_surface_count(&self) -> usize {
        self.surfaces.len()
    }

    /// Whether `surface` currently needs a keyframe refresh.
    pub fn needs_idr(&self, surface: SurfaceKey) -> bool {
        self.idr_requested.get(&surface).copied().unwrap_or(false)
    }

    /// Marks `surface` as needing a keyframe.
    pub fn mark_idr_needed(&mut self, surface: SurfaceKey) {
        self.idr_requested.insert(surface, true);
    }

    /// Clears the keyframe-needed flag for `surface` after a frame presents cleanly.
    pub fn clear_idr_needed(&mut self, surface: SurfaceKey) {
        self.idr_requested.remove(&surface);
    }

    /// Immediately wipes and drops the buffered frame for `surface` and notifies `sink`.
    pub fn clear_surface<S: WorkVideoSink>(&mut self, surface: SurfaceKey, sink: &mut S) {
        if let Some(mut frame) = self.surfaces.remove(&surface) {
            volatile_zero_bytes(&mut frame.payload);
            frame.payload.clear();
        }
        self.idr_requested.remove(&surface);
        sink.clear_surface(surface);
    }

    /// Immediately wipes and drops all buffered frames across every surface and notifies `sink`.
    /// Must run on focus loss, ReleaseInput, detach, disconnect, handoff, or revocation.
    pub fn clear_all<S: WorkVideoSink>(&mut self, sink: &mut S) {
        for (_, mut frame) in std::mem::take(&mut self.surfaces) {
            volatile_zero_bytes(&mut frame.payload);
            frame.payload.clear();
        }
        self.idr_requested.clear();
        sink.clear_all();
    }

    /// Retains only surfaces present in `live`, wiping and clearing any removed/re-incarnated ones.
    pub fn retain_surfaces<S: WorkVideoSink>(
        &mut self,
        live: &[SurfaceKey],
        sink: &mut S,
    ) -> usize {
        let stale: Vec<SurfaceKey> = self
            .surfaces
            .keys()
            .copied()
            .filter(|key| !live.contains(key))
            .collect();
        let removed = stale.len();
        for key in stale {
            self.clear_surface(key, sink);
        }
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::workstation::windows::{Incarnation, WindowId};

    fn key(window: u64, incarnation: u64) -> SurfaceKey {
        SurfaceKey::new(WindowId::new(window), Incarnation::new(incarnation))
    }

    fn sample_frame(
        surface: SurfaceKey,
        revision: u64,
        width: u32,
        height: u32,
        payload: Vec<u8>,
    ) -> PresentedSurfaceFrame {
        PresentedSurfaceFrame {
            surface,
            revision,
            width,
            height,
            format: 0x0100,
            hdr: false,
            full_range: false,
            frame_number: revision as u32,
            is_idr: revision == 1,
            payload,
        }
    }

    #[test]
    fn clear_all_wipes_frames_immediately_on_detach_or_revocation() {
        let mut adapter = WorkVideoAdapter::new();
        let mut sink = NoopVideoSink::default();
        let k1 = key(1, 1);
        let k2 = key(2, 1);

        assert!(adapter.record_presented_frame(sample_frame(k1, 1, 1280, 720, vec![0xAA; 64])));
        assert!(adapter.record_presented_frame(sample_frame(k2, 2, 800, 600, vec![0xBB; 32])));
        assert_eq!(adapter.presented_surface_count(), 2);
        assert_eq!(adapter.frame(k1).unwrap().revision, 1);

        adapter.clear_surface(k1, &mut sink);
        assert!(adapter.frame(k1).is_none());
        assert_eq!(adapter.presented_surface_count(), 1);
        assert_eq!(sink.cleared_surfaces, vec![k1]);

        adapter.clear_all(&mut sink);
        assert_eq!(adapter.presented_surface_count(), 0);
        assert!(adapter.frame(k2).is_none());
        assert_eq!(sink.clear_all_count, 1);
    }

    #[test]
    fn retain_surfaces_drops_reincarnated_and_removed_windows() {
        let mut adapter = WorkVideoAdapter::new();
        let mut sink = NoopVideoSink::default();
        let k1 = key(1, 1);
        let k2_old = key(2, 1);
        let k2_new = key(2, 2);

        adapter.record_presented_frame(sample_frame(k1, 1, 1280, 720, vec![1; 16]));
        adapter.record_presented_frame(sample_frame(k2_old, 1, 640, 480, vec![2; 16]));

        let removed = adapter.retain_surfaces(&[k1, k2_new], &mut sink);
        assert_eq!(removed, 1);
        assert!(adapter.frame(k1).is_some());
        assert!(adapter.frame(k2_old).is_none());
        assert_eq!(sink.cleared_surfaces, vec![k2_old]);
    }

    #[test]
    fn oversize_frame_payload_is_rejected() {
        let mut adapter = WorkVideoAdapter::new();
        let k1 = key(1, 1);
        assert!(!adapter.record_presented_frame(sample_frame(k1, 1, 0, 720, vec![])));
        assert!(!adapter.record_presented_frame(sample_frame(
            k1,
            1,
            1920,
            1080,
            vec![0; MAX_SURFACE_FRAME_BYTES + 1],
        )));
        assert_eq!(adapter.presented_surface_count(), 0);
    }

    fn test_track(surface: SurfaceKey, format: u32, width: u32, height: u32) -> Track {
        Track {
            window: surface.window.raw(),
            incarnation: surface.incarnation.raw(),
            base: 1,
            x: 0,
            y: 0,
            width,
            height,
            scale_pct: 100,
            video_width: width,
            video_height: height,
            format,
            colorspace: 1, // Rec. 709
            hdr: false,
            packing: 0,
            full_range: false,
        }
    }

    #[test]
    fn decoding_sink_decodes_real_h264_hevc_and_av1_pictures_and_wipes_on_clear() {
        let mut sink = DecodingWorkVideoSink::new();
        let h264_key = key(10, 1);
        let hevc_key = key(20, 1);
        let av1_key = key(30, 1);

        // H.264 4:4:4 8-bit -> decoded to RGBA32.
        let h264_bytes = include_bytes!("../../tests/fixtures/h264-444-8.bin");
        assert!(sink.decode_bitstream(
            h264_key,
            test_track(h264_key, 0x0001, 256, 256),
            1,
            true,
            h264_bytes,
        ));
        let h264_frame = sink.decoded_frame(h264_key).expect("decoded H.264 frame");
        assert!(h264_frame.width > 0 && h264_frame.height > 0);
        assert!(!h264_frame.pixels.is_empty());

        // HEVC 4:2:0 8-bit -> decoded to YUV420p/NV12/RGBA32.
        let hevc_bytes = include_bytes!("../../tests/fixtures/hevc-420-8.bin");
        assert!(sink.decode_bitstream(
            hevc_key,
            test_track(hevc_key, 0x0100, 256, 256),
            1,
            true,
            hevc_bytes,
        ));
        let hevc_frame = sink.decoded_frame(hevc_key).expect("decoded HEVC frame");
        assert!(hevc_frame.width > 0 && hevc_frame.height > 0);
        assert!(!hevc_frame.pixels.is_empty());

        // AV1 4:2:0 8-bit -> decoded via FFmpeg/rav1d software floor.
        let av1_bytes = include_bytes!("../../tests/fixtures/av1-420-8.bin");
        assert!(sink.decode_bitstream(
            av1_key,
            test_track(av1_key, 0x1000, 256, 256),
            1,
            true,
            av1_bytes,
        ));
        let av1_frame = sink.decoded_frame(av1_key).expect("decoded AV1 frame");
        assert!(av1_frame.width > 0 && av1_frame.height > 0);
        assert!(!av1_frame.pixels.is_empty());

        assert_eq!(sink.decoded_surface_count(), 3);
        assert_eq!(sink.active_decoder_count(), 3);
        assert_eq!(sink.presented_count(), 3);
        assert_eq!(sink.take_dirty_surfaces().len(), 3);

        // Single-surface clear immediately wipes buffer + drops decoder for that surface only.
        sink.clear_surface(hevc_key);
        assert!(sink.decoded_frame(hevc_key).is_none());
        assert_eq!(sink.decoded_surface_count(), 2);
        assert_eq!(sink.active_decoder_count(), 2);
        let (all, cleared) = sink.take_pending_clears();
        assert!(!all);
        assert_eq!(cleared, vec![hevc_key]);

        // clear_all immediately wipes every remaining surface and decoder context.
        sink.clear_all();
        assert_eq!(sink.decoded_surface_count(), 0);
        assert_eq!(sink.active_decoder_count(), 0);
        let (all, cleared) = sink.take_pending_clears();
        assert!(all);
        assert!(cleared.is_empty());
    }

    #[test]
    fn decoding_sink_returns_false_on_corrupt_or_unsupported_bitstream_so_idr_is_requested() {
        let mut sink = DecodingWorkVideoSink::new();
        let surf = key(99, 1);

        // Unsupported codec format mask.
        assert!(!sink.decode_bitstream(
            surf,
            test_track(surf, 0x0000, 640, 360),
            1,
            true,
            &[0x00, 0x00, 0x01, 0x65],
        ));
        assert_eq!(sink.decode_failure_count(), 1);
        assert_eq!(sink.decoded_surface_count(), 0);

        // Empty bitstream.
        assert!(!sink.decode_bitstream(surf, test_track(surf, 0x0001, 640, 360), 2, false, &[],));
        assert_eq!(sink.decode_failure_count(), 2);

        // Corrupt garbage H.264 bytes -> cleanly returns false and leaves no stale pixels.
        assert!(!sink.decode_bitstream(
            surf,
            test_track(surf, 0x0001, 640, 360),
            3,
            false,
            &[0xDE, 0xAD, 0xBE, 0xEF, 0x01, 0x02],
        ));
        assert_eq!(sink.decode_failure_count(), 3);
        assert!(sink.decoded_frame(surf).is_none());
        assert!(sink.take_dirty_surfaces().is_empty());
    }

    #[test]
    fn a_picture_that_cannot_be_decoded_gets_its_reason_into_the_log_once() {
        let surface = key(7, 1);
        let mut decoders = BTreeMap::new();
        let mut hw_fallback = BTreeSet::new();
        let mut decode = |format, bytes: &[u8]| {
            let track = test_track(surface, format, 256, 256);
            let (decoders, hw_fallback) = (&mut decoders, &mut hw_fallback);
            decode_bitstream_into(
                decoders,
                hw_fallback,
                &mut None,
                surface,
                track,
                1,
                true,
                bytes,
            )
        };
        let mut faults = DecodeFaults::default();
        let unknown = decode(0, &[0, 0, 1, 0x65]);
        assert_eq!(faults.news(&unknown), Some("unknown video format 0x0"));
        let garbage = decode(0x0001, &[0xDE, 0xAD, 0xBE, 0xEF, 1, 2]);
        assert!(garbage.as_ref().is_err_and(|why| why.contains("decoder")));
        assert_eq!(faults.news(&garbage), None, "one line until one works");
        let good = decode(
            0x0001,
            include_bytes!("../../tests/fixtures/h264-444-8.bin"),
        );
        assert_eq!((faults.news(&good), &good), (None, &Ok(())));
        assert!(faults.news(&garbage).is_some());
    }

    #[test]
    fn dispatched_rgba_matches_portable_loops_with_padded_planes_and_odd_tails() {
        let mut seed = 7u32;
        let mut planes: [Vec<u8>; 3] = std::array::from_fn(|_| {
            (0..3 * 137)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    (seed >> 24) as u8
                })
                .collect()
        });
        let data = planes.each_mut().map(Vec::as_mut_ptr);
        let strides = [133, 135, 137];
        let (mut reference, mut actual) = (Vec::new(), Vec::new());
        for width in [1, 15, 16, 33, 64, 65] {
            for colorspace in [COLORSPACE_REC_601, 1, COLORSPACE_REC_2020] {
                for full_range in [false, true] {
                    for chroma444 in [false, true] {
                        for (ten_bit, high_bits_16) in [(false, false), (true, false), (true, true)]
                        {
                            let spec = || PlanarSpec {
                                width,
                                height: 3,
                                chroma444,
                                ten_bit,
                                high_bits_16,
                                full_range,
                                colorspace,
                            };
                            let pitch =
                                convert_planar(spec(), data, strides, &mut reference).unwrap();
                            assert_eq!(
                                convert_planar_to_rgba32_into(spec(), data, strides, &mut actual),
                                Some(pitch)
                            );
                            assert_eq!(actual, reference);
                        }
                    }
                    let pitch = convert_p010(
                        width,
                        3,
                        data,
                        strides,
                        full_range,
                        colorspace,
                        &mut reference,
                    )
                    .unwrap();
                    assert_eq!(
                        convert_p010_to_rgba32_into(
                            width,
                            3,
                            data,
                            strides,
                            full_range,
                            colorspace,
                            &mut actual
                        ),
                        Some(pitch)
                    );
                    assert_eq!(actual, reference);
                }
            }
        }
    }

    #[test]
    fn planar_and_p010_converters_initialize_fresh_uninitialized_capacity_cleanly() {
        // Test both even and odd dimensions across every planar variant (8-bit 4:2:0 / 4:4:4,
        // 10-bit low-bits / high-bits 4:2:0 / 4:4:4) and P010 writing into freshly reserved
        // empty `Vec`s (zero initialized prefix).
        for (width, height) in [(4usize, 4usize), (5, 3)] {
            let expected_bytes = width * height * 4;
            let chroma_w = width.div_ceil(2);
            let chroma_h = height.div_ceil(2);

            // 8-bit 4:2:0 and 4:4:4
            for chroma444 in [false, true] {
                let cw = if chroma444 { width } else { chroma_w };
                let ch = if chroma444 { height } else { chroma_h };
                let mut y_plane = vec![235u8; width * height];
                let mut u_plane = vec![128u8; cw * ch];
                let mut v_plane = vec![128u8; cw * ch];
                let mut out = Vec::with_capacity(expected_bytes);
                assert_eq!(out.len(), 0);
                let pitch = convert_planar_to_rgba32_into(
                    PlanarSpec {
                        width,
                        height,
                        chroma444,
                        ten_bit: false,
                        high_bits_16: false,
                        full_range: false,
                        colorspace: 1, // Rec. 709
                    },
                    [
                        y_plane.as_mut_ptr(),
                        u_plane.as_mut_ptr(),
                        v_plane.as_mut_ptr(),
                    ],
                    [width as i32, cw as i32, cw as i32],
                    &mut out,
                );
                assert_eq!(pitch, Some(width * 4));
                assert_eq!(out.len(), expected_bytes);
                for &px in out.as_chunks::<4>().0 {
                    assert_eq!(px, [255, 255, 255, 255]);
                }
            }

            // 10-bit 4:2:0 and 4:4:4 (both low-10 and high-10 packing)
            for chroma444 in [false, true] {
                for high_bits_16 in [false, true] {
                    let cw = if chroma444 { width } else { chroma_w };
                    let ch = if chroma444 { height } else { chroma_h };
                    let shift = if high_bits_16 { 6 } else { 0 };
                    let y_val = (940u16 << shift).to_le_bytes();
                    let c_val = (512u16 << shift).to_le_bytes();
                    let mut y_plane: Vec<u8> = std::iter::repeat_n(y_val, width * height)
                        .flatten()
                        .collect();
                    let mut u_plane: Vec<u8> =
                        std::iter::repeat_n(c_val, cw * ch).flatten().collect();
                    let mut v_plane: Vec<u8> =
                        std::iter::repeat_n(c_val, cw * ch).flatten().collect();
                    let mut out = Vec::with_capacity(expected_bytes);
                    assert_eq!(out.len(), 0);
                    let pitch = convert_planar_to_rgba32_into(
                        PlanarSpec {
                            width,
                            height,
                            chroma444,
                            ten_bit: true,
                            high_bits_16,
                            full_range: false,
                            colorspace: 1, // Rec. 709
                        },
                        [
                            y_plane.as_mut_ptr(),
                            u_plane.as_mut_ptr(),
                            v_plane.as_mut_ptr(),
                        ],
                        [(width * 2) as i32, (cw * 2) as i32, (cw * 2) as i32],
                        &mut out,
                    );
                    assert_eq!(pitch, Some(width * 4));
                    assert_eq!(out.len(), expected_bytes);
                    for &px in out.as_chunks::<4>().0 {
                        assert_eq!(px, [255, 255, 255, 255]);
                    }
                }
            }

            // P010 (10-bit high-aligned semi-planar 4:2:0)
            let y_val = (940u16 << 6).to_le_bytes();
            let c_val = (512u16 << 6).to_le_bytes();
            let mut y_plane: Vec<u8> = std::iter::repeat_n(y_val, width * height)
                .flatten()
                .collect();
            let mut uv_plane: Vec<u8> = std::iter::repeat_n(
                [c_val[0], c_val[1], c_val[0], c_val[1]],
                chroma_w * chroma_h,
            )
            .flatten()
            .collect();
            let mut out = Vec::with_capacity(expected_bytes);
            assert_eq!(out.len(), 0);
            let pitch = convert_p010_to_rgba32_into(
                width,
                height,
                [
                    y_plane.as_mut_ptr(),
                    uv_plane.as_mut_ptr(),
                    std::ptr::null_mut(),
                ],
                [(width * 2) as i32, (chroma_w * 4) as i32, 0],
                false,
                1, // Rec. 709
                &mut out,
            );
            assert_eq!(pitch, Some(width * 4));
            assert_eq!(out.len(), expected_bytes);
            for &px in out.as_chunks::<4>().0 {
                assert_eq!(px, [255, 255, 255, 255]);
            }
        }
    }
}
