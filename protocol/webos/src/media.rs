//! The stream's decoder and audio output on the TV. On NDL v2 (webOS 5 and later) video frames
//! go to NDL as they are, Opus is decoded to PCM and fed to the same NDL load, so both play on
//! one clock. On a legacy TV (NDL v1, webOS 4 and earlier) video goes to the v1 plane, H.264
//! only, and Opus is decoded in software and played stereo through SDL, as the webOS
//! 4.4 fork streams; the two clocks are independent there.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use nightjar_core::control::HdrMetadata;
use nightjar_core::sdp::{
    AudioConfiguration, VIDEO_FORMAT_MASK_AV1, VIDEO_FORMAT_MASK_H264, VIDEO_FORMAT_MASK_H265,
};
use nightjar_core::session::{
    AudioRenderer, AudioSetup, DecodeStatus, VideoDecoder, VideoSetup, now_us,
};
use nightjar_core::video::{Frame, FrameType};
use nightjar_desktop_config::strings::{en, tr, trf};
use nightjar_desktop_ui::ui::doctor_card::copy;
use nightjar_policy::audio_reserve::{Reserve, Splice, Step};

use crate::decoder_limit::{self, LARGE_PICTURE_KBPS, Limit, Mode, PictureWatch, Refused, Screen};
use crate::load_watch::{LoadWatch, Seen};
use crate::logf;
use crate::ndl::{self, HdrInfo};
use crate::opus;
use crate::phase::{PhaseAction, PhaseBridge, PhaseConfig, PhaseDriver};
use crate::telemetry;

/// What a stretch of frames took on their way to the TV, for the statistics: each stage Nightjar
/// can see, from the host's own report to NDL taking the frame.
#[derive(Default)]
pub struct Timing {
    pub frames: u32,
    /// The host's processing time of each frame that reports it, in 1/10 ms: the header's value,
    /// which Moonlight and the other clients show as Host processing.
    pub host: Vec<u16>,
    /// The frame's first packet to its last: its transfer over the network.
    pub arrive_us: u64,
    pub arrive_max_us: u64,
    /// The frame complete to its hand-off: Nightjar's queue.
    pub queue_us: u64,
    /// The hand-off itself (`NDL_DirectVideoPlay`), which blocks while NDL is full.
    pub submit_us: u64,
    /// The most one frame took for both, its queue and its hand-off.
    pub handoff_max_us: u64,
    pub bytes: u64,
    pub bytes_max: u64,
}

/// A stretch of [`Timing`] in milliseconds and kilobytes.
pub struct Summary {
    /// The host's processing time: average and 95th percentile, where the host reports it.
    pub host: Option<(f32, f32)>,
    /// A frame's transfer, first packet to last: average and most.
    pub arrive: (f32, f32),
    /// Nightjar's queue and the hand-off to NDL together: average and most.
    pub handoff: (f32, f32),
    /// Average time `NDL_DirectVideoPlay` blocked accepting a frame, in milliseconds.
    pub submit_avg_ms: f32,
    /// The frames' size: average and most.
    pub kb: (f32, f32),
}

impl Timing {
    pub fn summary(&mut self) -> Option<Summary> {
        if self.frames == 0 {
            return None;
        }
        let n = self.frames as f32;
        let ms = |us: u64| us as f32 / 1000.0;
        let host = (!self.host.is_empty()).then(|| {
            let sorted = &mut self.host;
            sorted.sort_unstable();
            let avg =
                sorted.iter().map(|&v| f32::from(v)).sum::<f32>() / sorted.len() as f32 / 10.0;
            let p95 = f32::from(sorted[(sorted.len() * 95 / 100).min(sorted.len() - 1)]) / 10.0;
            (avg, p95)
        });
        Some(Summary {
            host,
            arrive: (ms(self.arrive_us) / n, ms(self.arrive_max_us)),
            handoff: (
                ms(self.queue_us.saturating_add(self.submit_us)) / n,
                ms(self.handoff_max_us),
            ),
            submit_avg_ms: ms(self.submit_us) / n,
            kb: (
                self.bytes as f32 / 1024.0 / n,
                self.bytes_max as f32 / 1024.0,
            ),
        })
    }
}

/// How long the TV may refuse every frame before Nightjar says so and loads the decoder again,
/// and how long it then waits before it does that once more.
const LOAD_AGAIN_US: u64 = 5_000_000;

/// So many packets of sound refused in a row are no hiccup: a second of 5 ms packets.
const SOUND_REFUSED_PACKETS: u32 = 200;
/// How often the decoder is loaded again for a stream the TV has not taken one frame of. Then it
/// cannot play it, and waiting would show black for good.
const LOADS_WITHOUT_A_FRAME: u32 = 2;
const NEVER_TAKEN: &str = en(
    "The TV’s decoder took no picture of this stream. Close other apps that play video, or choose another Video codec in Settings.",
);

/// One deadline covers the key frame and, for large modes with callbacks, its display.
/// Ordinary modes recover as soon as the replacement takes the key frame.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LegacyRecovery {
    Idle,
    KeyFrame { reporting_owner: Option<u64> },
    Picture(u64),
    Failed,
}

#[derive(Clone, Copy, Default)]
struct PendingHdr {
    info: Option<HdrInfo>,
    revision: u64,
}

#[derive(Default)]
struct AppliedHdr {
    generation: u64,
    info: Option<HdrInfo>,
}

/// Only a local decoder failure can justify retrying with a different picture.
/// Audio failures and losing the video plane to another app must stay separate.
pub enum MediaFailure {
    Video(String),
    Other(String),
}

/// What the decoder, the audio output and the stream's listener share.
pub struct MediaShared {
    /// The legacy NDL v1 path: no HDR, no render buffer, no shared load to unload.
    legacy: bool,
    channels: u8,
    hdr_asked: bool,
    load_gen: AtomicU64,
    /// Keeps `NdlVideo::cleanup` from unloading NDL during a controlled teardown until
    /// `stop_media` has given Nightjar Root a moment to restore the active picture range.
    defer_unload: AtomicBool,
    error: Mutex<Option<MediaFailure>>,
    error_pending: AtomicBool,
    codec: Mutex<&'static str>,
    /// The `VIDEO_FORMAT_*` the PC chose.
    pub format: AtomicU32,
    /// Where the legacy path draws the picture on the 1080p plane; None when it fills the screen.
    video_area: Mutex<Option<(i32, i32, i32, i32)>>,
    /// Query durations in microseconds, bounded even if the UI stops polling.
    queries: Mutex<Vec<u64>>,
    /// Whether the TV's player was ready for the first pictures.
    load_watch: LoadWatch,
    hdr_active: AtomicBool,
    pending_hdr: Mutex<PendingHdr>,
    /// Serializes HDR metadata updates and load/reload re-application into NDL so a stale
    /// snapshot from an earlier revision can never overwrite a newer HDR disable or update.
    hdr_apply: Mutex<AppliedHdr>,
    need_idr: AtomicBool,
    pub frames: AtomicU64,
    /// The control messages the host announced for this stream (launch curtain, Quick Suspend,
    /// Instant Replay …).
    pub control_messages: Mutex<Vec<u16>>,
    pub video_errors: AtomicU64,
    /// When to load the decoder again, or after a v1 restart, when to give up waiting
    /// for the picture. In the session's microseconds, zero while playing normally.
    load_again_at_us: AtomicU64,
    /// Only armed after a successful v1 reopen. No NDL calls under this lock.
    legacy_recovery: Mutex<LegacyRecovery>,
    /// Times the decoder was due to load again before the TV took a first frame.
    due_without_a_frame: AtomicU32,
    /// The TV has taken no frame for [`LOAD_AGAIN_US`]; the stream goes on.
    stalled: AtomicBool,
    pub audio_errors: AtomicU64,
    /// Packets of sound the TV refused in a row.
    sound_refusals: AtomicU32,
    /// NDL's render buffer after the last frame, and the most since the statistics last read it;
    /// -1 while unknown.
    render_now: AtomicI32,
    render_max: AtomicI32,
    timing: Mutex<Timing>,
    pub telemetry: telemetry::Collector,
    /// Display phase lock (`0x5530`): armed when enabled by settings and offered by the host.
    phase_config: Mutex<Option<PhaseConfig>>,
    host_phase_lock: AtomicBool,
    phase_driver: Mutex<Option<PhaseDriver>>,
    phase_bridge: OnceLock<Arc<PhaseBridge>>,
    phase_closed: AtomicBool,
    release_due: AtomicBool,
}

impl MediaShared {
    pub fn new(audio: AudioConfiguration, hdr_asked: bool) -> Arc<Self> {
        Arc::new(Self {
            legacy: ndl::media_path() == ndl::MediaPath::Legacy,
            channels: audio.channel_count,
            hdr_asked,
            load_gen: AtomicU64::new(0),
            defer_unload: AtomicBool::new(false),
            error: Mutex::new(None),
            error_pending: AtomicBool::new(false),
            codec: Mutex::new("?"),
            format: AtomicU32::new(0),
            video_area: Mutex::new(None),
            queries: Mutex::new(Vec::with_capacity(120)),
            load_watch: LoadWatch::default(),
            hdr_active: AtomicBool::new(false),
            pending_hdr: Mutex::new(PendingHdr::default()),
            hdr_apply: Mutex::new(AppliedHdr::default()),
            need_idr: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            control_messages: Mutex::new(Vec::new()),
            video_errors: AtomicU64::new(0),
            load_again_at_us: AtomicU64::new(0),
            legacy_recovery: Mutex::new(LegacyRecovery::Idle),
            due_without_a_frame: AtomicU32::new(0),
            stalled: AtomicBool::new(false),
            audio_errors: AtomicU64::new(0),
            sound_refusals: AtomicU32::new(0),
            render_now: AtomicI32::new(-1),
            render_max: AtomicI32::new(-1),
            timing: Mutex::new(Timing::default()),
            telemetry: telemetry::Collector::default(),
            phase_config: Mutex::new(None),
            host_phase_lock: AtomicBool::new(false),
            phase_driver: Mutex::new(None),
            phase_bridge: OnceLock::new(),
            phase_closed: AtomicBool::new(false),
            release_due: AtomicBool::new(false),
        })
    }

    pub fn video_area(&self) -> Option<(i32, i32, i32, i32)> {
        *self.video_area.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The TV took a packet of sound, or refused it.
    fn sound_packet(&self, taken: bool) {
        if taken {
            self.sound_refusals.store(0, Ordering::Relaxed);
        } else {
            self.sound_refusals.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The TV has refused every packet of sound for a second or more: the stream is silent.
    pub fn sound_refused(&self) -> bool {
        self.sound_refusals.load(Ordering::Relaxed) >= SOUND_REFUSED_PACKETS
    }

    /// The TV cannot show the stream: what the player can do about it, with NDL's own words.
    fn fail_video(&self, detail: impl std::fmt::Display) {
        self.fail(MediaFailure::Video(Self::detail(
            tr("Video could not start on this device."),
            &detail,
        )));
    }

    /// A vanished backend or invalid negotiation cannot be repaired by resizing frames.
    fn unsupported_video(&self, detail: impl std::fmt::Display) {
        self.fail(MediaFailure::Other(Self::detail(
            tr("Video could not start on this device."),
            &detail,
        )));
    }

    /// [`Self::fail_video`] for the sound.
    fn fail_audio(&self, detail: impl std::fmt::Display) {
        self.fail(MediaFailure::Other(Self::detail(
            tr("Audio could not start on this device. Check its sound output, then try again."),
            &detail,
        )));
    }

    fn detail(advice: &str, detail: &dyn std::fmt::Display) -> String {
        let detail = trf("Technical details: {}", &[detail]);
        format!("{advice}\n\n{detail}")
    }

    /// Ends the stream with `message`, in the player's language.
    fn fail(&self, failure: MediaFailure) {
        let (MediaFailure::Video(message) | MediaFailure::Other(message)) = &failure;
        logf!("media: {message}");
        let mut error = self.error.lock().unwrap_or_else(|p| p.into_inner());
        *error = Some(failure);
        self.error_pending.store(true, Ordering::Release);
    }

    /// The pictures waiting in the TV's render buffer: (after the last frame, the most since the
    /// last call). None where NDL doesn't tell.
    pub fn take_render_buffer(&self) -> Option<(i32, i32)> {
        let now = self.render_now.load(Ordering::Relaxed);
        let most = self.render_max.swap(now, Ordering::Relaxed);
        (now >= 0).then_some((now, most.max(now)))
    }

    /// Exchange samples with the overlay so the decoder gets back the previous
    /// host buffer. Sorting the completed sample happens outside this lock.
    pub fn take_timing(&self, sample: &mut Timing) {
        sample.host.clear();
        *sample = Timing {
            host: std::mem::take(&mut sample.host),
            ..Timing::default()
        };
        let mut timing = self.timing.lock().unwrap_or_else(|p| p.into_inner());
        std::mem::swap(&mut *timing, sample);
    }

    fn queried(&self, took_us: u64) {
        let mut q = self.queries.lock().unwrap_or_else(|p| p.into_inner());
        if q.len() < 120 {
            q.push(took_us);
        }
    }

    /// A log line about the queries, once enough came together (half a minute at 4 a second).
    /// Written by the thread that asks for it, not the decoder's.
    pub fn take_query_report(&self) -> Option<String> {
        let mut q = self.queries.lock().unwrap_or_else(|p| p.into_inner());
        if q.len() < 120 {
            return None;
        }
        let mut samples = std::mem::replace(&mut *q, Vec::with_capacity(120));
        drop(q);
        samples.sort_unstable();
        Some(format!(
            "video: 120 render buffer queries (us): p50 {}, p95 {}, p99 {}, max {}",
            samples[59], samples[113], samples[118], samples[119]
        ))
    }

    /// Records one submitted frame's timings and returns the running frame count.
    fn record_frame(&self, frame: &Frame, start: u64, end: u64, bytes: u64) -> u64 {
        let frame_count = self.frames.fetch_add(1, Ordering::Relaxed) + 1;
        self.telemetry.record_frame(frame, start, end);
        let mut t = self.timing.lock().unwrap_or_else(|p| p.into_inner());
        t.frames += 1;
        if frame.host_processing_latency > 0 {
            t.host.push(frame.host_processing_latency);
        }
        let arrive = frame.enqueue_time_us.saturating_sub(frame.receive_time_us);
        let queue = start.saturating_sub(frame.enqueue_time_us);
        let submit = end.saturating_sub(start);
        t.arrive_us += arrive;
        t.arrive_max_us = t.arrive_max_us.max(arrive);
        t.queue_us += queue;
        t.submit_us += submit;
        t.handoff_max_us = t.handoff_max_us.max(queue + submit);
        t.bytes += bytes;
        t.bytes_max = t.bytes_max.max(bytes);
        frame_count
    }

    /// The TV refused a frame at `now_us`; returns whether to load the decoder again. One refusal
    /// recovers with a key frame. A TV that takes none for [`LOAD_AGAIN_US`] gave the decoder to
    /// another app or lost it: the stream stays, says so ([`Self::stalled`]) and goes on as soon
    /// as the TV takes frames again. One that never took any ends the stream with the reason.
    fn frame_refused(&self, now_us: u64) -> bool {
        let due = self.load_again_at_us.load(Ordering::Relaxed);
        if due != 0 && now_us < due {
            return false;
        }
        self.load_again_at_us
            .store(now_us.saturating_add(LOAD_AGAIN_US), Ordering::Relaxed);
        if due != 0
            && self.frames.load(Ordering::Relaxed) == 0
            && self.due_without_a_frame.fetch_add(1, Ordering::Relaxed) >= LOADS_WITHOUT_A_FRAME
        {
            self.fail(MediaFailure::Video(tr(NEVER_TAKEN).to_owned()));
            crate::sdl::wake();
            return false;
        }
        if due != 0 && !self.stalled.swap(true, Ordering::Relaxed) {
            logf!("video: the TV has taken no frame for five seconds");
            crate::sdl::wake();
        }
        due != 0
    }

    fn frame_taken(&self) {
        self.load_again_at_us.store(0, Ordering::Relaxed);
        if self.stalled.load(Ordering::Relaxed) {
            self.stalled.store(false, Ordering::Relaxed);
            logf!("video: the TV takes frames again");
            crate::sdl::wake();
        }
    }

    /// The TV takes no frames at the moment, so the picture stands still.
    pub fn stalled(&self) -> bool {
        self.stalled.load(Ordering::Relaxed)
    }

    /// Follows how the TV's player takes the load, after it took a frame at `now_us`. Pictures fed
    /// long before it was ready may be lost, and the PC sends key frames only when asked.
    fn load_answer(&self, ndl: &ndl::Ndl, is_idr: bool, now_us: u64) -> DecodeStatus {
        if let Some(error) = ndl.take_player_error() {
            logf!("ndl: the TV's player reported error {error}");
        }
        match self.load_watch.fed(ndl.load_confirmed(), now_us) {
            Seen::Nothing => {}
            Seen::InTime(us) => logf!("ndl: player ready {} ms after the first picture", us / 1000),
            Seen::Late(us) if is_idr => logf!(
                "ndl: player ready only {} ms after the first picture, at a key frame",
                us / 1000
            ),
            Seen::Late(us) => {
                logf!(
                    "ndl: player ready only {} ms after the first picture; asking for a key frame",
                    us / 1000
                );
                return DecodeStatus::NeedIdr;
            }
            Seen::Silent => logf!("ndl: the TV has not confirmed the load; playing on"),
        }
        DecodeStatus::Ok
    }

    fn load_again(&self, ndl: &ndl::Ndl) {
        let generation = self.load_gen.load(Ordering::Acquire);
        match ndl.load_again(generation, || {
            // As in `apply_hdr_snapshot`: no P-frame may reach the new decoder first.
            self.need_idr.store(true, Ordering::Release);
        }) {
            Ok(true) => {
                logf!("video: loaded the TV's decoder again");
                self.reapply_pending_hdr(ndl, generation);
            }
            Ok(false) => {}
            Err(e) => logf!("video: the TV's decoder could not be loaded again: {e}"),
        }
    }

    fn watch_reopened_plane(&self, reporting_owner: Option<u64>) {
        let mut recovery = self
            .legacy_recovery
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        self.load_again_at_us
            .store(now_us().saturating_add(LOAD_AGAIN_US), Ordering::Relaxed);
        *recovery = LegacyRecovery::KeyFrame { reporting_owner };
    }

    /// The app pump checks even when the stream stops delivering frames. A successful
    /// play permits subsequent delta frames while the TV is still preparing its picture.
    fn poll_legacy_recovery(&self, played: Option<&Result<(), String>>) -> LegacyRecovery {
        let mut recovery = self
            .legacy_recovery
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if matches!(*recovery, LegacyRecovery::Idle | LegacyRecovery::Failed) {
            return *recovery;
        }
        if let LegacyRecovery::KeyFrame { reporting_owner } = *recovery
            && matches!(played, Some(Ok(())))
        {
            *recovery = reporting_owner.map_or(LegacyRecovery::Idle, LegacyRecovery::Picture);
        }
        if *recovery == LegacyRecovery::Idle
            || matches!(*recovery, LegacyRecovery::Picture(owner) if ndl::picture_reported(owner))
        {
            *recovery = LegacyRecovery::Idle;
            self.frame_taken();
        } else if now_us() >= self.load_again_at_us.load(Ordering::Relaxed) {
            *recovery = LegacyRecovery::Failed;
            self.legacy_stopped(played.and_then(|result| result.as_ref().err()));
        }
        *recovery
    }

    /// The decoder already played this size. Retrying smaller after a mid-stream stall
    /// starts the same cycle again on webOS 4.4 (Nightjar #472).
    fn legacy_stopped(&self, error: Option<&String>) {
        let message = trf(
            "The video decoder stopped working: no picture for {} s.",
            &[&(LOAD_AGAIN_US / 1_000_000)],
        );
        self.fail(MediaFailure::Other(match error {
            Some(error) => Self::detail(&message, error),
            None => message,
        }));
        crate::sdl::wake();
    }

    pub fn take_failure(&self) -> Option<MediaFailure> {
        if self.stalled() && !self.error_pending.load(Ordering::Acquire) {
            self.poll_legacy_recovery(None);
        }
        if !self.error_pending.load(Ordering::Acquire) {
            return None;
        }
        let mut error = self.error.lock().unwrap_or_else(|p| p.into_inner());
        // Both stores are under the same mutex, so a concurrent failure cannot
        // lose its notification while the previous message is being consumed.
        self.error_pending.store(false, Ordering::Relaxed);
        error.take()
    }

    #[cfg(test)]
    fn take_error(&self) -> String {
        match self.take_failure() {
            Some(MediaFailure::Video(message) | MediaFailure::Other(message)) => message,
            None => String::new(),
        }
    }

    pub fn codec_name(&self) -> &'static str {
        *self.codec.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn offers(&self, message: u16) -> bool {
        self.control_messages
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&message)
    }

    pub fn hdr_active(&self) -> bool {
        self.hdr_active.load(Ordering::Relaxed)
    }

    /// The stream was started for HDR, whether the picture is in it right now or not.
    pub fn hdr_asked(&self) -> bool {
        self.hdr_asked
    }

    /// The host turned HDR on or off; its metadata (Sunshine sends it) goes to the decoder.
    /// Persists the requested HDR state even if `NdlVideo::setup()` has not loaded NDL yet so it
    /// is applied immediately once `ndl.load()` completes (and after any channel reload).
    pub fn set_hdr(&self, enabled: bool, metadata: Option<HdrMetadata>) {
        if self.legacy {
            // The legacy path is SDR H.264 only; HDR is never negotiated there.
            self.hdr_active.store(false, Ordering::Relaxed);
            return;
        }
        self.set_hdr_with(ndl::ndl().ok(), enabled, metadata);
    }

    fn set_hdr_with(&self, ndl: Option<&ndl::Ndl>, enabled: bool, metadata: Option<HdrMetadata>) {
        let active = enabled && self.hdr_asked;
        let next = active.then(|| hdr_info(metadata.as_ref()));
        let (snapshot, generation) = {
            let mut pending = self.pending_hdr.lock().unwrap_or_else(|p| p.into_inner());
            pending.revision = pending.revision.wrapping_add(1);
            pending.info = next;
            self.hdr_active.store(active, Ordering::Release);
            let generation = self.load_gen.load(Ordering::Acquire);
            (*pending, generation)
        };
        let Some(ndl) = ndl else {
            return;
        };
        self.apply_hdr_snapshot(ndl, generation, snapshot);
    }

    /// Arms webOS display phase lock for this stream (starts once the host advertises `0x5530`
    /// and NDL loads with `NDL_DirectVideoGetRenderBufferLength` support).
    pub fn configure_phase_lock(&self, config: PhaseConfig) {
        if self.legacy {
            return;
        }
        *self.phase_config.lock().unwrap_or_else(|p| p.into_inner()) = Some(config);
    }

    /// Notes that the host announced `0x5530` Phase Lock reports during RTSP DESCRIBE.
    pub fn enable_host_phase_lock(self: &Arc<Self>) {
        if self.legacy {
            return;
        }
        self.host_phase_lock.store(true, Ordering::Release);
        if self.load_gen.load(Ordering::Acquire) != 0
            && let Ok(ndl) = ndl::ndl()
        {
            self.maybe_start_phase_lock(ndl);
        }
    }

    fn maybe_start_phase_lock(self: &Arc<Self>, ndl: &ndl::Ndl) {
        if self.legacy || !self.host_phase_lock.load(Ordering::Acquire) || !ndl.has_render_buffer()
        {
            return;
        }
        let Some(config) = *self.phase_config.lock().unwrap_or_else(|p| p.into_inner()) else {
            return;
        };
        let mut slot = self.phase_driver.lock().unwrap_or_else(|p| p.into_inner());
        if slot.is_some() || self.phase_closed.load(Ordering::Acquire) {
            return;
        }
        let generation = self.load_gen.load(Ordering::Acquire);
        let weak = Arc::downgrade(self);
        if let Some(driver) = PhaseDriver::start(config, generation, move |depth, took_us| {
            if let Some(shared) = weak.upgrade() {
                shared.queried(took_us);
                shared.render_now.store(depth, Ordering::Relaxed);
                shared.render_max.fetch_max(depth, Ordering::Relaxed);
            }
        }) {
            let _ = self.phase_bridge.set(driver.bridge().clone());
            *slot = Some(driver);
        }
    }

    pub fn flush_phase_actions(&self, send: impl FnMut(PhaseAction) -> bool) {
        if let Some(bridge) = self.phase_bridge.get() {
            bridge.flush_actions(send);
        }
    }

    /// Decoder cleanup can precede the session owner. Keep its release for that owner.
    fn close_phase_lock(&self) {
        let mut slot = self.phase_driver.lock().unwrap_or_else(|p| p.into_inner());
        self.phase_closed.store(true, Ordering::Release);
        if slot.take().is_some_and(|driver| driver.stop()) {
            self.release_due.store(true, Ordering::Release);
        }
    }

    pub fn stop_phase_lock(&self) -> bool {
        self.close_phase_lock();
        self.release_due.swap(false, Ordering::AcqRel)
    }

    /// Publishes `generation` after `ndl.load()` succeeds and applies any HDR metadata that
    /// arrived earlier on the control stream.
    fn on_ndl_loaded(self: &Arc<Self>, ndl: &ndl::Ndl, generation: u64) {
        let snapshot = self.publish_ndl_generation(generation);
        if snapshot.info.is_some() {
            self.apply_hdr_snapshot(ndl, generation, snapshot);
        }
        self.maybe_start_phase_lock(ndl);
    }

    /// Re-applies persisted HDR metadata after an NDL reload (such as `ensure_channels`).
    fn reapply_pending_hdr(&self, ndl: &ndl::Ndl, generation: u64) {
        let snapshot = self.snapshot_pending_hdr();
        if snapshot.info.is_some() {
            self.apply_hdr_snapshot(ndl, generation, snapshot);
        }
    }

    fn publish_ndl_generation(&self, generation: u64) -> PendingHdr {
        let pending = self.pending_hdr.lock().unwrap_or_else(|p| p.into_inner());
        self.load_gen.store(generation, Ordering::Release);
        *pending
    }

    fn snapshot_pending_hdr(&self) -> PendingHdr {
        *self.pending_hdr.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Serializes HDR application into NDL under `hdr_apply` and skips `snapshot` if a newer
    /// revision has since updated or disabled HDR (or if `generation` is stale).
    fn apply_hdr_snapshot(&self, ndl: &ndl::Ndl, generation: u64, snapshot: PendingHdr) {
        if generation == 0 {
            return;
        }
        let mut applied = self.hdr_apply.lock().unwrap_or_else(|p| p.into_inner());
        let latest = *self.pending_hdr.lock().unwrap_or_else(|p| p.into_inner());
        if latest.revision != snapshot.revision
            || self.load_gen.load(Ordering::Acquire) != generation
        {
            return;
        }
        if applied.generation != generation {
            applied.generation = generation;
            applied.info = None;
        }
        if let Some(info) = latest.info {
            ndl.set_hdr_generation(generation, Some(info));
            applied.info = Some(info);
        } else if applied.info.is_some() {
            // Leaving HDR reloads the decoder: publish `need_idr` before releasing NDL's write
            // lock so `NdlVideo::submit` cannot feed a P-frame ahead of the recovery IDR.
            if let Err(e) = ndl.set_hdr_generation_then(generation, None, || {
                self.need_idr.store(true, Ordering::Release);
            }) {
                // The TV holds no decoder now: end the stream with the reason instead of a frozen
                // picture without sound.
                self.fail_video(e);
            }
            applied.info = None;
        }
    }

    /// Keeps [`NdlVideo::cleanup`] from unloading NDL until the returned guard is dropped, so
    /// Nightjar Root can restore the TV's low-latency or HDR picture mode while the decoder still
    /// holds that range.
    pub(crate) fn defer_unload(&self) -> UnloadDefer<'_> {
        self.defer_unload.store(true, Ordering::Release);
        UnloadDefer { shared: self }
    }

    /// Runs `unload` from [`NdlVideo::cleanup`], unless teardown has deferred unloading until after
    /// Nightjar Root restores the active picture range.
    pub(crate) fn cleanup_unload(&self, unload: impl FnOnce()) {
        if !self.defer_unload.load(Ordering::Acquire) {
            unload();
        }
    }

    pub fn unload(&self) {
        self.close_phase_lock();
        if self.legacy {
            // The legacy decoder closes its own plane in cleanup.
            return;
        }
        let generation = self.load_gen.load(Ordering::Acquire);
        if generation != 0
            && let Ok(ndl) = ndl::ndl()
        {
            ndl.unload_after_query(generation);
        }
    }
}

/// Clears [`MediaShared::defer_unload`] when dropped so normal cleanup unloading resumes.
pub(crate) struct UnloadDefer<'a> {
    shared: &'a MediaShared,
}

impl Drop for UnloadDefer<'_> {
    fn drop(&mut self) {
        self.shared.defer_unload.store(false, Ordering::Release);
    }
}

/// HDR10 for NDL from the host's mastering metadata (red, green, blue in 1/50000), or
/// moonlight-tv's defaults for a host that sends none.
fn hdr_info(meta: Option<&HdrMetadata>) -> HdrInfo {
    const LUMINANCE_SCALE: u32 = 10_000;
    let mut info = match meta.filter(|m| m.max_display_luminance > 0) {
        Some(m) => {
            let [r, g, b] = m.display_primaries;
            HdrInfo {
                display_primaries_x0: u32::from(g.0),
                display_primaries_y0: u32::from(g.1),
                display_primaries_x1: u32::from(b.0),
                display_primaries_y1: u32::from(b.1),
                display_primaries_x2: u32::from(r.0),
                display_primaries_y2: u32::from(r.1),
                white_point_x: u32::from(m.white_point.0),
                white_point_y: u32::from(m.white_point.1),
                max_display_mastering_luminance: u32::from(m.max_display_luminance)
                    * LUMINANCE_SCALE,
                min_display_mastering_luminance: u32::from(m.min_display_luminance),
                max_content_light_level: u32::from(m.max_content_light_level),
                max_pic_average_light_level: u32::from(m.max_frame_average_light_level),
                ..Default::default()
            }
        }
        None => HdrInfo {
            display_primaries_x0: 13250,
            display_primaries_y0: 34500,
            display_primaries_x1: 7500,
            display_primaries_y1: 3000,
            display_primaries_x2: 34000,
            display_primaries_y2: 16000,
            white_point_x: 15635,
            white_point_y: 16450,
            max_display_mastering_luminance: 1000 * LUMINANCE_SCALE,
            min_display_mastering_luminance: 50,
            max_content_light_level: 1000,
            max_pic_average_light_level: 400,
            ..Default::default()
        },
    };
    // SMPTE ST 2084, BT.2020, BT.2020 non-constant luminance.
    info.transfer_characteristics = 16;
    info.color_primaries = 9;
    info.matrix_coeffs = 9;
    info
}

struct NdlVideo {
    shared: Arc<MediaShared>,
}

impl VideoDecoder for NdlVideo {
    fn setup(&mut self, setup: &VideoSetup) -> Result<(), i32> {
        if setup.width <= 0 || setup.height <= 0 {
            self.shared.unsupported_video(format!(
                "the PC chose invalid video dimensions ({} × {})",
                setup.width, setup.height
            ));
            return Err(-1);
        }
        let (codec, name) = if setup.format & VIDEO_FORMAT_MASK_H265 != 0 {
            (ndl::VIDEO_H265, "HEVC")
        } else if setup.format & VIDEO_FORMAT_MASK_AV1 != 0 {
            (ndl::VIDEO_AV1, "AV1")
        } else if setup.format & VIDEO_FORMAT_MASK_H264 != 0 {
            (ndl::VIDEO_H264, "H.264")
        } else {
            self.shared.unsupported_video(format!(
                "the PC chose a format the TV cannot decode (0x{:x})",
                setup.format
            ));
            return Err(-1);
        };
        *self.shared.codec.lock().unwrap_or_else(|p| p.into_inner()) = name;
        self.shared.format.store(setup.format, Ordering::Relaxed);
        let ndl = ndl::ndl().map_err(|e| {
            self.shared.unsupported_video(e);
            -1
        })?;
        let generation = ndl
            .load(setup.width, setup.height, codec, self.shared.channels)
            .map_err(|e| {
                self.shared.fail_video(e);
                -1
            })?;
        self.shared.on_ndl_loaded(ndl, generation);
        logf!(
            "video: {}x{} @ {} {name}, format 0x{:x}",
            setup.width,
            setup.height,
            setup.fps,
            setup.format
        );
        Ok(())
    }

    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        let Ok(ndl) = ndl::ndl() else {
            return DecodeStatus::NeedIdr;
        };
        self.submit_with(ndl, frame)
    }

    /// Allows RFI when negotiated (AV1, announced in `stream.rs`); HEVC and H.264 omit RFI
    /// in `video_capabilities` so they recover with key frames instead.
    fn recovers_with_rfi(&self) -> bool {
        true
    }

    fn cleanup(&mut self) {
        self.shared.cleanup_unload(|| self.shared.unload());
    }
}

impl NdlVideo {
    fn submit_with(&self, ndl: &ndl::Ndl, frame: &Frame) -> DecodeStatus {
        let is_idr = frame.frame_type == FrameType::Idr;
        if !is_idr && self.shared.need_idr.load(Ordering::Acquire) {
            return DecodeStatus::NeedIdr;
        }
        let data = frame.data();
        let start = nightjar_core::session::now_us();
        let mut cleared_idr = false;
        match ndl.play_video_checked(data, || {
            if self.shared.need_idr.load(Ordering::Acquire) {
                if !is_idr {
                    return false;
                }
                cleared_idr = self
                    .shared
                    .need_idr
                    .compare_exchange(true, false, Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok();
            }
            true
        }) {
            Ok(false) => DecodeStatus::NeedIdr,
            Ok(true) => {
                self.shared.frame_taken();
                let end = nightjar_core::session::now_us();
                let frame_count = self
                    .shared
                    .record_frame(frame, start, end, data.len() as u64);
                // Poll NDL render-buffer depth at ~4 Hz (every 30 frames) when Phase Lock's
                // background Wayland VSync sampler is not already polling it.
                let phase = self.shared.phase_bridge.get();
                if phase.is_some_and(|bridge| bridge.on_frame()) {
                    crate::sdl::wake();
                }
                if frame_count.is_multiple_of(30)
                    && !phase.is_some_and(|bridge| bridge.is_polling_queue())
                {
                    let asked = nightjar_core::session::now_us();
                    let depth = if phase.is_some() {
                        ndl.render_buffer_for(self.shared.load_gen.load(Ordering::Acquire))
                    } else {
                        ndl.render_buffer()
                    };
                    if let Some(length) = depth {
                        let took = nightjar_core::session::now_us().saturating_sub(asked);
                        self.shared.queried(took);
                        self.shared.render_now.store(length, Ordering::Relaxed);
                        self.shared.render_max.fetch_max(length, Ordering::Relaxed);
                    }
                }
                self.shared.load_answer(ndl, is_idr, end)
            }
            Err(e) => {
                if cleared_idr {
                    self.shared.need_idr.store(true, Ordering::Release);
                }
                if self.shared.video_errors.fetch_add(1, Ordering::Relaxed) < 10 {
                    logf!("video: NDL refused frame {}: {e}", frame.number);
                }
                if self.shared.frame_refused(start) {
                    self.shared.load_again(ndl);
                }
                DecodeStatus::NeedIdr
            }
        }
    }
}

enum AudioPath {
    /// Direct hardware Opus passthrough to NDL (standard 5.1 layout: 4 streams, 2 coupled).
    OpusPassthrough,
    /// Repacks a non-standard 5.1 Opus layout into NDL's standard 4/2 coupled layout.
    OpusRepack(opus::Repacker),
    /// Software libopus decode to interleaved s16le PCM (stereo, mono, or Opus fallback).
    Pcm {
        decoder: opus::Decoder,
        target_channels: u8,
    },
}

struct NdlAudio {
    shared: Arc<MediaShared>,
    path: Option<AudioPath>,
    pcm: Vec<i16>,
    stereo_mix: Vec<i16>,
}

/// Folds 6-channel `[FL, FR, C, LFE, RL, RR]` s16le PCM to 2-channel stereo when a firmware
/// refuses both 5.1 Opus and 6-channel PCM.
fn fold_51_to_stereo(src: &[i16], dst: &mut Vec<i16>) {
    dst.clear();
    let frames = src.len() / 6;
    dst.reserve(frames * 2);
    for frame in src.as_chunks::<6>().0 {
        let fl = i32::from(frame[0]);
        let fr = i32::from(frame[1]);
        let c = i32::from(frame[2]);
        // The subwoofer's channel, 9 dB down on each side.
        let lfe = i32::from(frame[3]) * 354 / 1000;
        let rl = i32::from(frame[4]);
        let rr = i32::from(frame[5]);
        let l = (fl + ((c * 707) / 1000) + ((rl * 707) / 1000) + lfe)
            .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let r = (fr + ((c * 707) / 1000) + ((rr * 707) / 1000) + lfe)
            .clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        dst.push(l);
        dst.push(r);
    }
}

impl AudioRenderer for NdlAudio {
    fn init(&mut self, setup: &AudioSetup) -> Result<(), i32> {
        let channels = setup.opus.channel_count;
        let mut active_mode = ndl::AudioMode::Pcm { channels };
        if let Ok(ndl) = ndl::ndl() {
            let generation = self.shared.load_gen.load(Ordering::Acquire);
            match ndl.ensure_channels_then(generation, channels, || {
                // Set `need_idr` before dropping NDL's write lock so `NdlVideo::submit` cannot
                // feed a P-frame into the freshly reloaded decoder before the recovery IDR.
                self.shared.need_idr.store(true, Ordering::Release);
            }) {
                Ok(true) => {
                    logf!(
                        "audio: reloaded for {channels} channels ({:?})",
                        ndl.audio_mode()
                    );
                    self.shared.reapply_pending_hdr(ndl, generation);
                }
                Ok(false) => {}
                Err(e) => {
                    self.shared.fail_video(e);
                    return Err(-1);
                }
            }
            active_mode = ndl.audio_mode();
        }
        let path = match active_mode {
            ndl::AudioMode::Opus { channels: 6 } => {
                if opus::is_ndl_51_passthrough(&setup.opus) {
                    logf!(
                        "audio: 5.1 NDL hardware Opus passthrough ({} streams, {} coupled, {} samples/packet)",
                        setup.opus.streams,
                        setup.opus.coupled_streams,
                        setup.samples_per_frame
                    );
                    AudioPath::OpusPassthrough
                } else {
                    match opus::Repacker::new(&setup.opus, setup.samples_per_frame as usize) {
                        Ok(repacker) => {
                            logf!(
                                "audio: 5.1 NDL hardware Opus via repacker (source {} streams/{} coupled -> 4/2)",
                                setup.opus.streams,
                                setup.opus.coupled_streams
                            );
                            AudioPath::OpusRepack(repacker)
                        }
                        Err(e) => {
                            logf!(
                                "audio: 5.1 Opus repacker unavailable ({e}); switching NDL to PCM"
                            );
                            let mut target_channels = 2;
                            if let Ok(ndl) = ndl::ndl() {
                                let generation = self.shared.load_gen.load(Ordering::Acquire);
                                let pcm_ch = if ndl.supports_pcm_6ch() { channels } else { 2 };
                                match ndl.ensure_audio_mode_then(
                                    generation,
                                    ndl::AudioMode::Pcm { channels: pcm_ch },
                                    || self.shared.need_idr.store(true, Ordering::Release),
                                ) {
                                    Ok(true) => self.shared.reapply_pending_hdr(ndl, generation),
                                    Ok(false) => {}
                                    Err(reload_err) => {
                                        self.shared.fail_video(reload_err);
                                        return Err(-1);
                                    }
                                }
                                match ndl.audio_mode() {
                                    ndl::AudioMode::Pcm {
                                        channels: active_ch,
                                    } => {
                                        target_channels = active_ch;
                                    }
                                    other => {
                                        self.shared.fail_audio(format!(
                                            "NDL stayed in {other:?} after requesting PCM fallback"
                                        ));
                                        return Err(-1);
                                    }
                                }
                            }
                            let decoder =
                                opus::Decoder::new(&setup.opus, setup.samples_per_frame as usize)
                                    .map_err(|err| {
                                    self.shared.fail_audio(err);
                                    -1
                                })?;
                            AudioPath::Pcm {
                                decoder,
                                target_channels,
                            }
                        }
                    }
                }
            }
            ndl::AudioMode::Pcm {
                channels: target_channels,
            }
            | ndl::AudioMode::Opus {
                channels: target_channels,
            } => {
                let decoder = opus::Decoder::new(&setup.opus, setup.samples_per_frame as usize)
                    .map_err(|e| {
                        self.shared.fail_audio(e);
                        -1
                    })?;
                logf!(
                    "audio: opus {} channels ({} streams, {} samples/packet) -> {}ch PCM",
                    channels,
                    setup.opus.streams,
                    setup.samples_per_frame,
                    target_channels
                );
                AudioPath::Pcm {
                    decoder,
                    target_channels,
                }
            }
        };
        self.path = Some(path);
        Ok(())
    }

    fn play(&mut self, packet: Option<&[u8]>) {
        let Some(path) = self.path.as_mut() else {
            return;
        };
        let Ok(ndl) = ndl::ndl() else {
            return;
        };
        let result = match path {
            AudioPath::OpusPassthrough => {
                let bytes = packet
                    .filter(|p| !p.is_empty())
                    .unwrap_or(&ndl::OPUS_EMPTY_642);
                ndl.play_audio_bytes(bytes)
            }
            AudioPath::OpusRepack(repacker) => {
                let bytes = repacker.repack(packet).unwrap_or(&ndl::OPUS_EMPTY_642);
                ndl.play_audio_bytes(bytes)
            }
            AudioPath::Pcm {
                decoder,
                target_channels,
            } => {
                decoder.decode(packet, &mut self.pcm);
                if decoder.channels == 6 && *target_channels == 2 {
                    fold_51_to_stereo(&self.pcm, &mut self.stereo_mix);
                    ndl.play_audio(&self.stereo_mix)
                } else {
                    ndl.play_audio(&self.pcm)
                }
            }
        };
        self.shared.sound_packet(result.is_ok());
        if let Err(e) = result
            && self.shared.audio_errors.fetch_add(1, Ordering::Relaxed) < 10
        {
            logf!("audio: NDL refused a packet: {e}");
        }
    }

    fn cleanup(&mut self) {
        self.path = None;
    }
}

/// The legacy video decoder: NDL v1's plane, H.264 within the TV's [`Limit`]. The negotiation is
/// already capped (`StreamOptions::limit_to_legacy`), so setup only refuses what somehow
/// arrives outside that, with a message that says what the TV takes.
struct LegacyVideo {
    shared: Arc<MediaShared>,
    owner: Option<u64>,
    /// A single picture from the replacement must not buy another restart.
    reopened: bool,
    /// Retain the mode after the first picture so a restart uses the same reporting rule.
    large_mode: Option<Mode>,
    startup_watch: Option<PictureWatch>,
    /// What the plane now open has done, for the log.
    plane: PlaneLog,
    /// The bitrate the stream was started with.
    kbps: u32,
    /// Remembers what the TV shows nothing of.
    refuse: fn(Refused),
}

/// What a legacy video plane took since it opened. A decoder that freezes says no more than
/// "refused", so the log needs how far it came.
#[derive(Default)]
struct PlaneLog {
    opened_us: u64,
    frames: u64,
    bytes: u64,
    /// The TV has reported a picture.
    shown: bool,
}

impl PlaneLog {
    /// The TV took a frame of `size` bytes.
    fn taken(&mut self, size: usize) {
        self.frames += 1;
        self.bytes += size as u64;
    }

    /// The line for a frame of `size` bytes the TV refused.
    fn refused(&self, number: u32, kind: FrameType, size: usize, error: &str) -> String {
        let kind = match kind {
            FrameType::Idr => "key frame",
            FrameType::P => "P-frame",
        };
        format!(
            "video: legacy NDL refused frame {number} ({kind}, {size} bytes) after taking {} frames, {} bytes since it opened: {error}",
            self.frames, self.bytes
        )
    }
}

/// Whether the legacy path takes this setup, and if not, why not in words for the user.
fn legacy_video_refusal(setup: &VideoSetup, limit: Limit) -> Option<String> {
    if setup.format & VIDEO_FORMAT_MASK_H264 == 0
        || setup.format & (VIDEO_FORMAT_MASK_H265 | VIDEO_FORMAT_MASK_AV1) != 0
    {
        return Some(format!(
            "this TV decodes H.264 only (the PC chose format 0x{:x})",
            setup.format
        ));
    }
    if !Mode::of(setup).is_some_and(|picture| limit.holds(picture)) {
        return Some(format!(
            "this TV's decoder doesn't take {} × {}",
            setup.width, setup.height
        ));
    }
    None
}

/// The picture's area on the TV's 1920x1080 plane, centred and keeping its shape.
fn fit_area(width: i32, height: i32) -> (i32, i32, i32, i32) {
    let w = (1080 * i64::from(width) / i64::from(height.max(1))).clamp(1, 1920) as i32;
    let h = (1920 * i64::from(height) / i64::from(width.max(1))).clamp(1, 1080) as i32;
    ((1920 - w) / 2, (1080 - h) / 2, w, h)
}

impl LegacyVideo {
    /// `owner`'s plane is open: its log starts anew, so that an earlier plane's refusals do not
    /// use up the lines for its own.
    fn plane_opened(&mut self, owner: u64) {
        self.owner = Some(owner);
        self.plane = PlaneLog {
            opened_us: now_us(),
            ..Default::default()
        };
        self.shared.video_errors.store(0, Ordering::Relaxed);
    }

    /// The TV shows nothing in `mode`: ends the stream with the reason, and the next one asks for
    /// less of what was `refused`.
    fn give_up(&mut self, legacy: &ndl::LegacyNdl, mode: Mode, refused: Refused) {
        logf!(
            "video: the TV shows no picture in {mode} at {} kbps; the next stream asks for less ({refused:?})",
            self.kbps
        );
        (self.refuse)(refused);
        self.startup_watch = None;
        if let Some(owner) = self.owner.take() {
            legacy.close_video_if_owner(owner);
        }
        self.shared.fail(MediaFailure::Video(match refused {
            Refused::Picture(_) => trf(
                "This TV showed no picture at {}×{} and {} fps. Start the stream again: it will use a smaller picture.",
                &[&mode.width, &mode.height, &mode.fps],
            ),
            Refused::Bitrate => trf(
                "This TV showed no picture at {} Mbps. Start the stream again: it will use at most {} Mbps.",
                &[&copy::mbps(self.kbps), &copy::mbps(LARGE_PICTURE_KBPS)],
            ),
        }));
        crate::sdl::wake();
    }

    fn setup_with(
        &mut self,
        legacy: &ndl::LegacyNdl,
        limit: Limit,
        setup: &VideoSetup,
    ) -> Result<(), i32> {
        if let Some(message) = legacy_video_refusal(setup, limit) {
            self.shared.fail_video(message);
            return Err(-1);
        }
        *self.shared.codec.lock().unwrap_or_else(|p| p.into_inner()) = "H.264";
        let large = Mode::of(setup).filter(|mode| mode.above_safe());
        let area = fit_area(setup.width, setup.height);
        let opened = legacy.open_video(
            crate::APP_ID,
            setup.width,
            setup.height,
            area,
            // Use the callback feed from the first frame, as on Moonlight TV, to learn what
            // the TV shows. The freeze after some 290 frames on webOS 4 (Nightjar #472) comes
            // with either feed; `vdec_guard` deals with its known cause.
            true,
        );
        match (opened, large) {
            (Ok(owner), _) => {
                self.plane_opened(owner);
                *self
                    .shared
                    .video_area
                    .lock()
                    .unwrap_or_else(|p| p.into_inner()) = Some(area);
                // Ordinary playback can be healthy even when a registered callback stays
                // silent. Only sustained play errors trigger recovery in those modes.
                self.large_mode = large;
                self.startup_watch = large.map(|_| PictureWatch::default());
            }
            (Err(e), Some(mode)) if legacy.opens_1080p(crate::APP_ID) => {
                logf!("video: {e}");
                // It didn't come to a bitrate.
                self.give_up(legacy, mode, Refused::Picture(mode));
                return Err(-1);
            }
            // Another app may hold the decoder: nothing to remember this TV by.
            (Err(e), _) => {
                self.shared.fail_video(e);
                return Err(-1);
            }
        }
        logf!(
            "video: {}x{} @ {} H.264, legacy NDL v1, format 0x{:x}",
            setup.width,
            setup.height,
            setup.fps,
            setup.format
        );
        Ok(())
    }

    /// Checks whether the TV shows the stream after accepting or refusing a picture at
    /// `now_us`. True once it shows nothing and the stream has ended.
    fn stays_black(&mut self, legacy: &ndl::LegacyNdl, taken: bool, now_us: u64) -> bool {
        let (Some(owner), Some(mode), Some(watch)) =
            (self.owner, self.large_mode, &mut self.startup_watch)
        else {
            return false;
        };
        match watch.given(taken, legacy.shows_pictures(owner), now_us) {
            Screen::Unchanged => false,
            Screen::Lit(us) => {
                self.startup_watch = None;
                logf!(
                    "video: the TV reported a picture {} ms after it was given the first one",
                    us / 1000
                );
                false
            }
            Screen::Black => {
                let refused = if decoder_limit::beyond_documented(mode, self.kbps) {
                    Refused::Bitrate
                } else {
                    Refused::Picture(mode)
                };
                self.give_up(legacy, mode, refused);
                true
            }
        }
    }

    fn submit_with(&mut self, legacy: &ndl::LegacyNdl, frame: &Frame) -> DecodeStatus {
        let Some(owner) = self.owner else {
            return DecodeStatus::Ok;
        };
        if legacy.resource_lost(owner) {
            // The TV reclaimed the video plane (another app or system overlay). Close our
            // owned plane and surface a visible error so the session ends cleanly instead of
            // sitting frozen with continuing audio.
            self.owner = None;
            legacy.close_video_if_owner(owner);
            self.shared.fail(MediaFailure::Other(
                tr("Another app or a menu of the TV took the video decoder. Reconnect to go on playing.")
                    .to_owned(),
            ));
            crate::sdl::wake();
            return DecodeStatus::Ok;
        }
        if self.shared.stalled() && frame.frame_type != FrameType::Idr {
            match self.shared.poll_legacy_recovery(None) {
                LegacyRecovery::KeyFrame { .. } => return DecodeStatus::NeedIdr,
                LegacyRecovery::Failed => return DecodeStatus::Ok,
                _ => {}
            }
        }
        let data = frame.data();
        let start = nightjar_core::session::now_us();
        let played = legacy.play_video(owner, data);
        let end = nightjar_core::session::now_us();
        match &played {
            Ok(()) => self.plane.taken(data.len()),
            Err(e) if self.shared.video_errors.fetch_add(1, Ordering::Relaxed) < 10 => {
                let line = self
                    .plane
                    .refused(frame.number, frame.frame_type, data.len(), e);
                logf!("{line}");
            }
            Err(_) => {}
        }
        if !self.plane.shown && ndl::picture_reported(owner) {
            self.plane.shown = true;
            logf!(
                "video: legacy NDL reported its first picture within {} ms of opening, after taking {} frames, {} bytes",
                end.saturating_sub(self.plane.opened_us) / 1000,
                self.plane.frames,
                self.plane.bytes
            );
        }
        if self.stays_black(legacy, played.is_ok(), end) {
            return DecodeStatus::Ok;
        }
        let recovery = if self.shared.stalled() {
            self.shared.poll_legacy_recovery(Some(&played))
        } else {
            LegacyRecovery::Idle
        };
        if recovery == LegacyRecovery::Failed {
            self.owner = None;
            legacy.close_video_if_owner(owner);
            return DecodeStatus::Ok;
        }
        if played.is_err() {
            // Leave streams that never started to the existing first-picture checks.
            if recovery == LegacyRecovery::Idle
                && self.shared.frame_refused(start)
                && self.shared.frames.load(Ordering::Relaxed) != 0
            {
                if self.reopened {
                    self.owner = None;
                    legacy.close_video_if_owner(owner);
                    self.shared.legacy_stopped(played.as_ref().err());
                    return DecodeStatus::Ok;
                }
                match legacy.reopen_video(owner, crate::APP_ID) {
                    Ok(Some(next)) => {
                        self.reopened = true;
                        self.plane_opened(next);
                        self.startup_watch = None;
                        let require_report =
                            self.large_mode.is_some() && legacy.shows_pictures(next).is_some();
                        self.shared.watch_reopened_plane(require_report.then_some(next));
                        logf!("video: reopened legacy NDL, waiting for a key frame");
                    }
                    Ok(None) => {}
                    Err(e) => {
                        self.owner = None;
                        self.shared.legacy_stopped(Some(&e));
                    }
                }
            }
            return DecodeStatus::NeedIdr;
        }
        if recovery == LegacyRecovery::Idle {
            self.shared.frame_taken();
        }
        self.shared
            .record_frame(frame, start, end, data.len() as u64);
        DecodeStatus::Ok
    }
}

impl VideoDecoder for LegacyVideo {
    fn setup(&mut self, setup: &VideoSetup) -> Result<(), i32> {
        let Some(legacy) = ndl::legacy() else {
            self.shared
                .unsupported_video("the legacy NDL v1 is not available");
            return Err(-1);
        };
        let limit = decoder_limit::older_path(legacy.reports_pictures());
        self.setup_with(legacy, limit, setup)
    }

    fn submit(&mut self, frame: &Frame) -> DecodeStatus {
        ndl::legacy().map_or(DecodeStatus::Ok, |legacy| self.submit_with(legacy, frame))
    }

    /// H.264 recovers with key frames; the v1 decoder has no reference frame invalidation.
    fn recovers_with_rfi(&self) -> bool {
        false
    }

    fn cleanup(&mut self) {
        if let (Some(legacy), Some(owner)) = (ndl::legacy(), self.owner.take()) {
            legacy.close_video_if_owner(owner);
        }
    }
}

mod pull;

/// SDL joins the callback before its boxed userdata is dropped.
struct AudioOut {
    device: u32,
    /// Repeat at shutdown beside the queue totals in case the TV rotated the log.
    report: String,
    pause: unsafe extern "C" fn(u32, std::ffi::c_int),
    pull: Box<pull::Pull>,
    close: unsafe extern "C" fn(u32),
    quit_subsystem: unsafe extern "C" fn(u32),
    _lib: libloading::Library,
}

#[repr(C)]
#[derive(Default)]
struct AudioSpec {
    freq: std::ffi::c_int,
    format: u16,
    channels: u8,
    silence: u8,
    samples: u16,
    padding: u16,
    size: u32,
    callback: Option<unsafe extern "C" fn(*mut std::ffi::c_void, *mut u8, std::ffi::c_int)>,
    userdata: *mut std::ffi::c_void,
}

const SDL_INIT_AUDIO: u32 = 0x10;
/// `AUDIO_S16SYS` on the TV's little-endian ARM.
const SDL_AUDIO_S16: u16 = 0x8010;

impl AudioSpec {
    fn open_queue(
        rate: u32,
        opus_channels: usize,
        open: impl FnOnce(&mut Self, &mut Self) -> u32,
    ) -> Option<(u32, String)> {
        let mut desired = Self {
            freq: rate as std::ffi::c_int,
            format: SDL_AUDIO_S16,
            channels: 2,
            samples: SDL_PERIOD,
            ..Self::default()
        };
        let mut obtained = Self::default();
        let device = open(&mut desired, &mut obtained);
        (device != 0).then(|| (device, obtained.report(opus_channels)))
    }

    /// SDL2 reports the application side of the queue. With allowed changes
    /// set to zero it can still convert to a different device format internally.
    fn report(&self, opus_channels: usize) -> String {
        format!(
            "legacy SDL returned {} Hz, format {:#06x}, {} channels, {} samples, \
             Opus {opus_channels} channels, Nightjar stereo conversion {}, \
             SDL device conversion unknown",
            self.freq,
            self.format,
            self.channels,
            self.samples,
            if opus_channels == 2 { "no" } else { "yes" },
        )
    }
}

impl AudioOut {
    fn open(rate: u32, decoder: opus::Decoder) -> Result<Self, String> {
        let opus_channels = decoder.channels;
        let pull = Box::new(pull::Pull::new(decoder, rate));
        let Some(_sdl_guard) = crate::sdl::audio_guard() else {
            return Err("SDL is shutting down".into());
        };
        let lib = crate::sdl::load_library()?;
        // SAFETY: SDL2's audio exports with SDL 2.0's signatures; the library stays in `_lib`.
        let (init, quit_subsystem, open, get_error, pause, close) = unsafe {
            macro_rules! need {
                ($sym:literal) => {
                    *lib.get($sym)
                        .map_err(|e| format!("SDL2 lacks {}: {e}", stringify!($sym)))?
                };
            }
            (
                need!(b"SDL_InitSubSystem\0"),
                need!(b"SDL_QuitSubSystem\0"),
                need!(b"SDL_OpenAudioDevice\0"),
                need!(b"SDL_GetError\0"),
                need!(b"SDL_PauseAudioDevice\0"),
                need!(b"SDL_CloseAudioDevice\0"),
            )
        };
        let init: unsafe extern "C" fn(u32) -> std::ffi::c_int = init;
        let quit_subsystem: unsafe extern "C" fn(u32) = quit_subsystem;
        let open: unsafe extern "C" fn(
            *const std::ffi::c_char,
            std::ffi::c_int,
            *const AudioSpec,
            *mut AudioSpec,
            std::ffi::c_int,
        ) -> u32 = open;
        let get_error: unsafe extern "C" fn() -> *const std::ffi::c_char = get_error;
        let error = || {
            // SAFETY: SDL_GetError returns a valid C string owned by SDL.
            let text = unsafe { get_error() };
            if text.is_null() {
                String::new()
            } else {
                // SAFETY: as above.
                unsafe { std::ffi::CStr::from_ptr(text) }
                    .to_string_lossy()
                    .into_owned()
            }
        };
        // SAFETY: SDL_InitSubSystem from the audio thread after SDL_Init on the main thread.
        if unsafe { init(SDL_INIT_AUDIO) } != 0 {
            return Err(format!("SDL audio could not start: {}", error()));
        }
        let Some((device, report)) =
            AudioSpec::open_queue(rate, opus_channels, |desired, obtained| {
                desired.callback = Some(pull::callback);
                desired.userdata = std::ptr::from_ref(&*pull).cast_mut().cast();
                // SAFETY: both specs live through the call. Keep allowed changes at zero:
                // the queue still takes stereo S16 at the decoder's rate.
                unsafe { open(std::ptr::null(), 0, desired, obtained, 0) }
            })
        else {
            let message = format!("SDL audio device could not open: {}", error());
            // SAFETY: balances the init above.
            unsafe { quit_subsystem(SDL_INIT_AUDIO) };
            return Err(message);
        };
        Ok(Self {
            device,
            report,
            pause,
            pull,
            close,
            quit_subsystem,
            _lib: lib,
        })
    }
}

impl Drop for AudioOut {
    fn drop(&mut self) {
        // Hold the shared SDL lifetime guard so a detached audio worker after shutdown timeout
        // never overlaps or follows global `SDL_Quit()`.
        let Some(_sdl_guard) = crate::sdl::audio_guard() else {
            return;
        };
        // SAFETY: the device came from SDL_OpenAudioDevice and is closed once while SDL is still
        // alive, then the subsystem this output initialised is quit.
        unsafe {
            (self.close)(self.device);
            (self.quit_subsystem)(SDL_INIT_AUDIO);
        }
    }
}

/// Samples per channel the TV's SDL takes from its queue at once.
const SDL_PERIOD: u16 = 512;
/// Silence in front of the first packet: with it 40 ms wait, as before the reserve has learned
/// what the network needs.
const START_LEAD_US: u32 = 35_000;
/// Sound is held for this much lateness at least, for the picture's sake: with a TV out of Game
/// Mode the picture can take about 100 ms, and sound more than 45 ms ahead of it is noticed.
/// This keeps the sound's way at about 55 ms (calculated). A wired network needs 15: 5 between a
/// pair of packets and the TV's period, whose phase it does not tell.
const LEAST_LATE_US: u32 = 22_000;
/// The TV running dry this often within [`GAPS_US`] means that the reserve does not fit it or its
/// network: the queue then goes by the rule Nightjar had until 8.0.2.
const MANY_GAPS: u32 = 6;
const GAPS_US: u64 = 60_000_000;
/// The most that rule lets wait; whatever a stall leaves below stays.
const KEEP_US: u32 = 80_000;

/// Three clean minutes earn the adaptive queue another try. If the TV needs
/// the larger queue again, double the quiet interval up to twelve minutes.
const CLEAN_US: u64 = 3 * GAPS_US;

/// How much sound waits in the TV's SDL queue.
struct QueueLevel {
    reserve: Reserve,
    packet_us: u32,
    period_us: u32,
    primed: bool,
    retry_at: u64,
    clean_us: u64,
    /// The rule until 8.0.2 since the TV ran dry too often ([`MANY_GAPS`]).
    keeps: bool,
    /// Times the TV ran dry since `gaps_since_us`, and in the whole stream.
    gaps: u32,
    gaps_since_us: u64,
    all_gaps: u32,
    left_out: u32,
}

impl QueueLevel {
    fn new(samples_per_frame: u32, sample_rate: u32) -> Self {
        let us =
            |frames: u32| (u64::from(frames) * 1_000_000 / u64::from(sample_rate.max(1))) as u32;
        let (packet_us, period_us) = (us(samples_per_frame), us(u32::from(SDL_PERIOD)));
        Self {
            reserve: Self::reserve(packet_us, period_us),
            packet_us,
            period_us,
            primed: false,
            retry_at: 0,
            clean_us: CLEAN_US,
            keeps: false,
            gaps: 0,
            gaps_since_us: 0,
            all_gaps: 0,
            left_out: 0,
        }
    }

    fn reserve(packet_us: u32, period_us: u32) -> Reserve {
        Reserve::for_tv(packet_us, period_us, LEAST_LATE_US)
    }

    /// The TV ran dry. Many times a minute, and what a stall leaves is kept for a while.
    fn ran_dry(&mut self, now_us: u64) {
        self.all_gaps += 1;
        self.retry_at = now_us.saturating_add(self.clean_us);
        if now_us.saturating_sub(self.gaps_since_us) > GAPS_US {
            self.gaps_since_us = now_us;
            self.gaps = 0;
        }
        self.gaps += 1;
        if self.gaps >= MANY_GAPS && !self.keeps {
            self.keeps = true;
        }
    }

    /// The caller has dropped both audio locks before any logging.
    fn report_switch(&self) {
        if self.keeps {
            logf!(
                "audio: the TV ran out of sound {MANY_GAPS} times within a minute; up to {} ms \
                 stay queued until the network settles",
                KEEP_US / 1000
            );
        } else {
            logf!("audio: the TV's queue follows the network again");
        }
    }

    /// One line on how the stream's sound was kept, for a report.
    fn summary(&self) -> String {
        format!(
            "audio: queue {}, {} ms held for late packets, the TV ran dry {} times, {} packets \
             left out",
            if self.keeps {
                "kept what stalls left"
            } else {
                "followed the network"
            },
            self.reserve.lateness_us() / 1000,
            self.all_gaps,
            self.left_out
        )
    }

    /// The silence to queue before this packet, or None to leave it out.
    /// The callback reports actual concealment and silence, even on a TV
    /// that pulls larger periods than requested.
    fn feed(
        &mut self,
        lost: bool,
        waiting_us: u32,
        now_us: u64,
        concealed_us: u32,
        silent_us: u32,
    ) -> Option<u32> {
        if !self.primed {
            if lost {
                return None;
            }
            self.primed = true;
            return Some(START_LEAD_US);
        }
        let mut lead = 0;
        if concealed_us != 0 || silent_us != 0 {
            self.ran_dry(now_us);
            // After a busy decoder the next callback may already have
            // queued a recovery tail. Never split it from real sound.
            if silent_us > 0 && waiting_us == 0 {
                lead = if self.keeps {
                    START_LEAD_US
                } else {
                    self.reserve
                        .level_us(now_us)
                        .saturating_sub(self.packet_us)
                        .max(self.period_us)
                };
            }
            self.reserve
                .filled(concealed_us.saturating_add(silent_us).saturating_add(lead));
        } else if self.keeps && now_us >= self.retry_at {
            self.keeps = false;
            self.clean_us = (self.clean_us * 2).min(4 * CLEAN_US);
            self.gaps = 0;
            self.reserve = Self::reserve(self.packet_us, self.period_us);
        }
        let step = if lost {
            self.reserve.lost(now_us)
        } else {
            self.reserve.arrived(now_us, waiting_us + lead, None)
        };
        // Keep loss accounting while the old queue is in use, but leave real
        // packets out only once at least 80 ms is already waiting.
        let step = if self.keeps && (!lost || waiting_us >= KEEP_US) {
            if waiting_us >= KEEP_US {
                Step::Skip
            } else {
                Step::Play
            }
        } else {
            step
        };
        if step == Step::Skip {
            self.left_out += 1;
            return None;
        }
        Some(lead)
    }
}

/// Folds decoded PCM of any negotiated layout to interleaved stereo for SDL.
fn to_stereo(src: &[i16], channels: usize, dst: &mut Vec<i16>) {
    match channels {
        2 => {
            dst.clear();
            dst.extend_from_slice(src);
        }
        6 => fold_51_to_stereo(src, dst),
        1 => {
            dst.clear();
            dst.reserve(src.len() * 2);
            for &sample in src {
                dst.push(sample);
                dst.push(sample);
            }
        }
        // Any other layout keeps its first two channels, which are front left and right.
        n if n > 2 => {
            dst.clear();
            for frame in src.chunks_exact(n) {
                dst.push(frame[0]);
                dst.push(frame[1]);
            }
        }
        _ => dst.clear(),
    }
}

/// The legacy audio renderer: Opus decoded in software, stereo through SDL. Surround is never
/// negotiated on this path, but a 5.1 packet still folds to stereo instead of failing.
struct SdlAudio {
    shared: Arc<MediaShared>,
    out: Option<AudioOut>,
    pcm: Vec<i16>,
    stereo: Vec<i16>,
    rate: u32,
    level: QueueLevel,
    /// The packets left out last, which the next one fades in from.
    splice: Splice<i16>,
    started: bool,
}

impl AudioRenderer for SdlAudio {
    fn init(&mut self, setup: &AudioSetup) -> Result<(), i32> {
        let decoder =
            opus::Decoder::new(&setup.opus, setup.samples_per_frame as usize).map_err(|e| {
                self.shared.fail_audio(e);
                -1
            })?;
        let out = AudioOut::open(setup.opus.sample_rate, decoder).map_err(|e| {
            self.shared.fail_audio(e);
            -1
        })?;
        logf!(
            "audio: requested {} Hz stereo S16, {SDL_PERIOD} samples, {}",
            setup.opus.sample_rate,
            out.report
        );
        self.rate = setup.opus.sample_rate.max(1);
        self.level = QueueLevel::new(setup.samples_per_frame, self.rate);
        self.splice.clear();
        self.out = Some(out);
        self.started = false;
        Ok(())
    }

    fn play(&mut self, packet: Option<&[u8]>) {
        let kept = self.level.keeps;
        self.enqueue(packet);
        if self.level.keeps != kept {
            self.level.report_switch();
        }
    }

    fn cleanup(&mut self) {
        if self.started
            && let Some(out) = &self.out
        {
            logf!("{}, {}", self.level.summary(), out.report);
        }
        self.out = None;
        self.started = false;
    }
}

impl SdlAudio {
    fn enqueue(&mut self, packet: Option<&[u8]>) {
        let Some(out) = &self.out else { return };
        let Some(_sdl_guard) = crate::sdl::audio_guard() else {
            return;
        };
        let mut decoder = out.pull.decoder.lock().unwrap_or_else(|e| e.into_inner());
        // Every real packet advances Opus, even one the reserve leaves out.
        // A declared loss, though, may already have played in the callback.
        if packet.is_some() {
            decoder.decode(packet, &mut self.pcm);
            to_stereo(&self.pcm, decoder.channels, &mut self.stereo);
        }
        let mut queue = out.pull.queue.lock().unwrap_or_else(|e| e.into_inner());
        let micros = |frames: usize| {
            (frames as u64 * 1_000_000 / u64::from(self.rate)).min(u64::from(u32::MAX)) as u32
        };
        if queue.period_frames > 0 {
            self.level.period_us = micros(queue.period_frames);
            self.level.reserve.set_device(self.level.period_us);
        }
        if packet.is_none() && queue.silent > 0 {
            self.level.reserve.passed();
            return;
        }
        let waiting_us = micros(queue.samples.len() / 2);
        let (concealed, silent) = queue.take_gap();
        let Some(lead_us) = self.level.feed(
            packet.is_none(),
            waiting_us,
            now_us(),
            micros(concealed),
            micros(silent),
        ) else {
            if packet.is_some() {
                self.splice.skipped(&self.stereo);
            }
            return;
        };
        if packet.is_none() {
            // A covered loss was already rejected above. Keep the decoder
            // reserved but let SDL drain any waiting sound during this PLC.
            drop(queue);
            #[cfg(test)]
            if let Some(callback) = out.pull.during_loss {
                callback(&out.pull);
            }
            decoder.decode(None, &mut self.pcm);
            to_stereo(&self.pcm, decoder.channels, &mut self.stereo);
            queue = out.pull.queue.lock().unwrap_or_else(|e| e.into_inner());
            if queue.silent > 0 {
                // A pull used the lost packet's time while Opus was busy.
                self.level.reserve.passed();
                return;
            }
        }
        drop(decoder);
        if lead_us == 0 {
            self.splice.join(&mut self.stereo, 2);
        } else {
            self.splice.clear();
            let lead_frames = u64::from(lead_us) * u64::from(self.rate) / 1_000_000;
            let len = queue.samples.len() + lead_frames as usize * 2;
            queue.samples.resize(len, 0);
        }
        queue.append(
            &mut self.stereo,
            packet.is_none(),
            silent != 0 && waiting_us == 0,
        );
        drop(queue);
        self.shared.sound_packet(true);
        if !self.started {
            // SAFETY: as above.
            unsafe { (out.pause)(out.device, 0) };
            self.started = true;
        }
    }
}

/// The TV's decoder for a stream started with `kbps`.
pub fn video_decoder(shared: Arc<MediaShared>, kbps: u32) -> Box<dyn VideoDecoder> {
    if shared.legacy {
        Box::new(LegacyVideo {
            shared,
            owner: None,
            reopened: false,
            large_mode: None,
            startup_watch: None,
            plane: PlaneLog::default(),
            kbps,
            refuse: decoder_limit::refuse,
        })
    } else {
        Box::new(NdlVideo { shared })
    }
}

pub fn audio_renderer(shared: Arc<MediaShared>) -> Box<dyn AudioRenderer> {
    if shared.legacy {
        Box::new(SdlAudio {
            shared,
            out: None,
            pcm: Vec::new(),
            stereo: Vec::new(),
            rate: 48_000,
            level: QueueLevel::new(240, 48_000),
            splice: Splice::default(),
            started: false,
        })
    } else {
        Box::new(NdlAudio {
            shared,
            path: None,
            pcm: Vec::new(),
            stereo_mix: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ndl::test_support::*;

    #[test]
    fn disabled_or_unadvertised_phase_lock_starts_no_workers() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        shared.enable_host_phase_lock();
        shared.on_ndl_loaded(&ndl, 1);
        assert!(shared.phase_bridge.get().is_none());
        assert!(!shared.stop_phase_lock());
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        shared.configure_phase_lock(PhaseConfig {
            stream_fps: 60,
            screen_rate_x100: 6_000,
        });
        shared.on_ndl_loaded(&ndl, 1);
        assert!(shared.phase_bridge.get().is_none());
        assert!(!shared.stop_phase_lock());
        shared.host_phase_lock.store(true, Ordering::Release);
        shared.maybe_start_phase_lock(&ndl);
        assert!(shared.phase_bridge.get().is_none());
    }

    #[test]
    fn only_a_video_failure_requests_a_simpler_picture() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        shared.unsupported_video("the backend is not available");
        assert!(matches!(
            shared.take_failure(),
            Some(MediaFailure::Other(_))
        ));
        shared.fail_audio("decoder refused");
        assert!(matches!(
            shared.take_failure(),
            Some(MediaFailure::Other(_))
        ));
        assert!(shared.take_failure().is_none());
        shared.fail_video("decoder refused");
        assert!(matches!(
            shared.take_failure(),
            Some(MediaFailure::Video(_))
        ));
        assert!(shared.take_failure().is_none());
    }

    #[test]
    fn early_hdr_mode_before_ndl_load_is_persisted_and_applied_on_load_and_channel_reload() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        let shared = MediaShared::new(AudioConfiguration::STEREO, true);

        // HdrMode arrives on the control stream before NdlVideo::setup() has loaded NDL.
        shared.set_hdr_with(Some(&ndl), true, None);
        assert!(shared.hdr_active());
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 0, "NDL is not loaded yet");

        // NdlVideo::setup() loads NDL -> persisted HDR must be applied immediately.
        let generation = ndl.load(3840, 2160, ndl::VIDEO_H265, 2).expect("load");
        shared.on_ndl_loaded(&ndl, generation);
        assert_eq!(
            HDR_CALLS.load(Ordering::SeqCst),
            1,
            "early HDR must be applied right after load"
        );

        // Reloading NDL for 6-channel audio preserves HDR and reapplies cleanly without losing it.
        assert_eq!(ndl.ensure_channels(generation, 6), Ok(true));
        shared.reapply_pending_hdr(&ndl, generation);
        assert_eq!(
            HDR_CALLS.load(Ordering::SeqCst),
            2,
            "HDR must be re-applied across channel reload"
        );
    }

    #[test]
    fn stale_hdr_snapshot_from_load_or_reload_cannot_overwrite_concurrent_disable() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        let shared = MediaShared::new(AudioConfiguration::STEREO, true);

        // 1. Setup/load path: early HDR enabled before load -> load snapshots rev 1 ->
        //    concurrent control-thread disable advances to rev 2 before load applies its snapshot.
        shared.set_hdr_with(Some(&ndl), true, None);
        let gen1 = ndl.load(3840, 2160, ndl::VIDEO_H265, 2).expect("load");
        let stale_on_load = shared.publish_ndl_generation(gen1);
        assert!(stale_on_load.info.is_some());

        shared.set_hdr_with(Some(&ndl), false, None);
        assert!(!shared.hdr_active());
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 0);

        // Delayed application of the earlier load snapshot must be skipped.
        shared.apply_hdr_snapshot(&ndl, gen1, stale_on_load);
        assert_eq!(
            HDR_CALLS.load(Ordering::SeqCst),
            0,
            "stale load snapshot must not apply HDR after a concurrent disable"
        );

        // 2. Reload path: HDR is active and applied, channel reload captures snapshot ->
        //    concurrent control-thread HDR disable completes -> delayed reload snapshot must
        //    not overwrite the disable and re-enable HDR.
        shared.set_hdr_with(Some(&ndl), true, None);
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 1);
        assert_eq!(ndl.ensure_channels(gen1, 6), Ok(true));
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), 2);
        let stale_on_reload = shared.snapshot_pending_hdr();
        assert!(stale_on_reload.info.is_some());

        let unloads_before_disable = UNLOAD_CALLS.load(Ordering::SeqCst);
        shared.set_hdr_with(Some(&ndl), false, None);
        assert!(!shared.hdr_active());
        assert!(shared.need_idr.load(Ordering::Acquire));
        assert_eq!(
            UNLOAD_CALLS.load(Ordering::SeqCst),
            unloads_before_disable + 1,
            "leaving HDR must reload NDL back to SDR"
        );

        shared.apply_hdr_snapshot(&ndl, gen1, stale_on_reload);
        assert_eq!(
            HDR_CALLS.load(Ordering::SeqCst),
            2,
            "stale reload snapshot must not re-enable HDR after disable"
        );
        // Proves NDL's internal HDR state stayed None (a second None disable does not reload).
        let unloads_after_stale = UNLOAD_CALLS.load(Ordering::SeqCst);
        ndl.set_hdr_generation(gen1, None);
        assert_eq!(
            UNLOAD_CALLS.load(Ordering::SeqCst),
            unloads_after_stale,
            "NDL must remain in SDR after stale reload snapshot is skipped"
        );
    }

    #[test]
    fn a_decoder_the_tv_refuses_after_hdr_ends_the_stream_with_the_reason() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        let shared = MediaShared::new(AudioConfiguration::STEREO, true);
        let generation = ndl.load(3840, 2160, ndl::VIDEO_H265, 2).expect("load");
        shared.on_ndl_loaded(&ndl, generation);
        shared.set_hdr_with(Some(&ndl), true, None);
        assert!(shared.take_error().is_empty());

        REJECT_LOAD.store(true, Ordering::SeqCst);
        shared.set_hdr_with(Some(&ndl), false, None);
        REJECT_LOAD.store(false, Ordering::SeqCst);
        assert!(ndl.play_video(&[0u8; 8]).is_err());
        assert!(shared.take_error().contains("refused the stream"));
    }

    #[test]
    fn a_player_ready_too_late_gets_a_fresh_key_frame() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        let generation = ndl.load(1920, 1080, ndl::VIDEO_H265, 2).expect("load");
        shared.on_ndl_loaded(&ndl, generation);
        // Nobody has answered yet: pictures go to the TV as before.
        assert_eq!(shared.load_answer(&ndl, true, 1_000), DecodeStatus::Ok);
        assert_eq!(shared.load_answer(&ndl, false, 600_000), DecodeStatus::Ok);
        crate::ndl::test_support::player_says(0x16, 0);
        assert_eq!(
            shared.load_answer(&ndl, false, 616_000),
            DecodeStatus::NeedIdr
        );
        assert_eq!(shared.load_answer(&ndl, true, 632_000), DecodeStatus::Ok);
        // The pictures that come before that key frame are not held back.
        assert!(!shared.need_idr.load(Ordering::Acquire));
        // A stream loaded again is watched again, and one answered soon asks for nothing.
        ndl.load(1920, 1080, ndl::VIDEO_H265, 2).expect("load");
        assert_eq!(shared.load_answer(&ndl, true, 700_000), DecodeStatus::Ok);
        crate::ndl::test_support::player_says(0x16, 0);
        assert_eq!(shared.load_answer(&ndl, false, 726_000), DecodeStatus::Ok);
    }

    #[test]
    fn need_idr_drops_p_frames_and_decodes_first_idr() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        let shared = MediaShared::new(AudioConfiguration::STEREO, true);
        let generation = ndl.load(1920, 1080, ndl::VIDEO_H265, 2).expect("load");
        shared.on_ndl_loaded(&ndl, generation);
        shared.need_idr.store(true, Ordering::Release);

        let video = NdlVideo {
            shared: Arc::clone(&shared),
        };
        let p_frame = Frame { number: 1, frame_type: FrameType::P, ..Frame::default() };
        let idr_frame = Frame { number: 2, frame_type: FrameType::Idr, ..Frame::default() };

        // Two consecutive P-frames must be dropped while keeping need_idr armed.
        assert_eq!(video.submit_with(&ndl, &p_frame), DecodeStatus::NeedIdr);
        assert_eq!(video.submit_with(&ndl, &p_frame), DecodeStatus::NeedIdr);
        assert!(shared.need_idr.load(Ordering::Acquire));
        assert_eq!(VIDEO_PLAY_CALLS.load(Ordering::SeqCst), 0);

        // If NDL refuses the IDR, need_idr stays armed.
        VIDEO_FAIL.store(true, Ordering::SeqCst);
        assert_eq!(video.submit_with(&ndl, &idr_frame), DecodeStatus::NeedIdr);
        assert!(shared.need_idr.load(Ordering::Acquire));
        assert_eq!(VIDEO_PLAY_CALLS.load(Ordering::SeqCst), 1);

        // Next valid IDR is decoded and clears need_idr.
        VIDEO_FAIL.store(false, Ordering::SeqCst);
        assert_eq!(video.submit_with(&ndl, &idr_frame), DecodeStatus::Ok);
        assert!(!shared.need_idr.load(Ordering::Acquire));
        assert_eq!(VIDEO_PLAY_CALLS.load(Ordering::SeqCst), 2);

        // Subsequent P-frame decodes normally.
        assert_eq!(video.submit_with(&ndl, &p_frame), DecodeStatus::Ok);
        assert_eq!(VIDEO_PLAY_CALLS.load(Ordering::SeqCst), 3);

        // Channel reload sets `need_idr` atomically before releasing NDL's write lock.
        assert_eq!(
            ndl.ensure_channels_then(generation, 6, || {
                shared.need_idr.store(true, Ordering::Release);
            }),
            Ok(true)
        );
        assert_eq!(video.submit_with(&ndl, &p_frame), DecodeStatus::NeedIdr);
        assert_eq!(VIDEO_PLAY_CALLS.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_tv_that_refuses_frames_keeps_its_stream_and_gets_the_decoder_again() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        let shared = MediaShared::new(AudioConfiguration::STEREO, true);
        let generation = ndl.load(1920, 1080, ndl::VIDEO_H265, 2).expect("load");
        shared.on_ndl_loaded(&ndl, generation);
        shared.set_hdr_with(Some(&ndl), true, None);
        let video = NdlVideo {
            shared: Arc::clone(&shared),
        };
        let idr = Frame { frame_type: FrameType::Idr, ..Frame::default() };
        let p_frame = Frame { frame_type: FrameType::P, ..Frame::default() };
        let loads = || LOAD_CALLS.load(Ordering::SeqCst);
        // Lets the next refused frame count as five seconds after the one before it.
        let five_seconds_pass = || shared.load_again_at_us.store(1, Ordering::Relaxed);

        // The stream had a picture. A short refusal: nothing is said and nothing loads.
        assert_eq!(video.submit_with(&ndl, &idr), DecodeStatus::Ok);
        VIDEO_FAIL.store(true, Ordering::SeqCst);
        assert_eq!(video.submit_with(&ndl, &idr), DecodeStatus::NeedIdr);
        assert_eq!(video.submit_with(&ndl, &idr), DecodeStatus::NeedIdr);
        assert!(!shared.stalled());
        assert_eq!(loads(), 1);

        // Another app has the decoder, and the TV refuses to load it too.
        REJECT_LOAD.store(true, Ordering::SeqCst);
        for _ in 0..3 {
            five_seconds_pass();
            let before = loads();
            assert_eq!(video.submit_with(&ndl, &idr), DecodeStatus::NeedIdr);
            assert!(loads() > before);
            assert!(shared.stalled());
            assert!(shared.take_error().is_empty(), "the stream must stay");
        }

        // The other app is gone: the next load holds, and a key frame starts the picture.
        REJECT_LOAD.store(false, Ordering::SeqCst);
        VIDEO_FAIL.store(false, Ordering::SeqCst);
        let hdr = HDR_CALLS.load(Ordering::SeqCst);
        five_seconds_pass();
        assert_eq!(video.submit_with(&ndl, &idr), DecodeStatus::NeedIdr);
        assert_eq!(HDR_CALLS.load(Ordering::SeqCst), hdr + 1);
        assert_eq!(video.submit_with(&ndl, &p_frame), DecodeStatus::NeedIdr);
        assert_eq!(video.submit_with(&ndl, &idr), DecodeStatus::Ok);
        assert!(!shared.stalled());
        assert_eq!(video.submit_with(&ndl, &p_frame), DecodeStatus::Ok);

        // A stream that ended never loads the decoder again.
        ndl.unload_generation(generation);
        let before = loads();
        five_seconds_pass();
        assert_eq!(video.submit_with(&ndl, &idr), DecodeStatus::NeedIdr);
        assert_eq!(loads(), before);
    }

    #[test]
    fn a_tv_that_never_takes_a_frame_ends_the_stream_with_the_reason() {
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        let refused_after = |waits: u64| shared.frame_refused(10 + waits * LOAD_AGAIN_US);
        assert!(!refused_after(0));
        for wait in [1, 2] {
            assert!(refused_after(wait), "loads the decoder again");
            assert!(shared.take_error().is_empty());
        }
        assert!(!refused_after(3));
        assert_eq!(shared.take_error(), NEVER_TAKEN);
    }

    #[test]
    fn sound_the_tv_keeps_refusing_is_told_and_a_hiccup_is_not() {
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        for _ in 1..SOUND_REFUSED_PACKETS {
            shared.sound_packet(false);
        }
        assert!(!shared.sound_refused());
        shared.sound_packet(true);
        shared.sound_packet(false);
        assert!(!shared.sound_refused(), "only packets in a row count");
        for _ in 1..SOUND_REFUSED_PACKETS {
            shared.sound_packet(false);
        }
        assert!(shared.sound_refused());
        shared.sound_packet(true);
        assert!(!shared.sound_refused());
    }

    #[test]
    fn a_tv_that_takes_frames_again_by_itself_goes_on() {
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        assert!(!shared.frame_refused(10));
        assert!(!shared.frame_refused(10 + LOAD_AGAIN_US - 1));
        // A frame the TV takes starts the count again.
        shared.frame_taken();
        assert!(!shared.frame_refused(10 + LOAD_AGAIN_US));
        assert!(!shared.stalled());
        assert!(shared.frame_refused(10 + 2 * LOAD_AGAIN_US));
        assert!(shared.stalled());
        assert!(!shared.frame_refused(11 + 2 * LOAD_AGAIN_US));
        shared.frame_taken();
        assert!(!shared.stalled());
        assert!(shared.take_error().is_empty());
    }

    #[test]
    fn timing_exchange_reuses_host_storage_and_resets_window_totals() {
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        let mut sample = Timing::default();
        let mut frame = Frame::default();
        for latency in [90, 10, 50] {
            frame.host_processing_latency = latency;
            shared.record_frame(&frame, 1, 2, 20);
        }
        shared.take_timing(&mut sample);
        assert_eq!(sample.summary().unwrap().host, Some((5.0, 9.0)));
        let storage = sample.host.as_ptr();
        shared.take_timing(&mut sample);
        assert!(sample.summary().is_none());
        frame.host_processing_latency = 10;
        shared.record_frame(&frame, 2, 4, 7);
        shared.take_timing(&mut sample);
        assert_eq!(sample.host.as_ptr(), storage);
        assert_eq!((sample.frames, sample.bytes, sample.submit_us), (1, 7, 2));
        // The longest hand-off is one frame's queue and call together, not the longer of the two.
        frame.enqueue_time_us = 1_000;
        shared.record_frame(&frame, 4_000, 9_000, 7);
        shared.take_timing(&mut sample);
        assert_eq!(sample.summary().unwrap().handoff, (8.0, 8.0));
        assert_eq!(sample.summary().unwrap().host, Some((1.0, 1.0)));
    }

    #[test]
    fn timing_summary_exposes_submit_avg_ms() {
        let mut timing = Timing {
            frames: 4,
            queue_us: 2_000,
            submit_us: 60_000,
            handoff_max_us: 20_000,
            ..Timing::default()
        };
        let summary = timing.summary().expect("non-empty timing");
        assert!((summary.submit_avg_ms - 15.0).abs() < 0.01);
        assert!((summary.handoff.0 - 15.5).abs() < 0.01);
    }

    #[test]
    fn legacy_video_takes_h264_within_the_tvs_limit_only() {
        let safe = Limit::from_answer(None);
        let ok = VideoSetup {
            width: 1920,
            height: 1080,
            fps: 60,
            format: VIDEO_FORMAT_MASK_H264,
            chroma_packing: 0,
            logical_width: 1920,
            logical_height: 1080,
            color_space: 0,
            color_range: 0,
        };
        assert_eq!(legacy_video_refusal(&ok, safe), None);
        let small = VideoSetup {
            width: 1280,
            height: 720,
            fps: 30,
            ..ok
        };
        assert_eq!(legacy_video_refusal(&small, safe), None);
        let large = VideoSetup {
            width: 3840,
            height: 2160,
            ..ok
        };
        let uhd = Limit::from_answer(Mode::of(&large));
        assert_eq!(legacy_video_refusal(&large, uhd), None);
        for refused in [
            VideoSetup {
                format: VIDEO_FORMAT_MASK_H265,
                ..ok
            },
            VideoSetup {
                format: VIDEO_FORMAT_MASK_AV1,
                ..ok
            },
            large,
            VideoSetup {
                width: 2560,
                height: 1080,
                ..ok
            },
            VideoSetup { width: 0, ..ok },
        ] {
            let message = legacy_video_refusal(&refused, safe).expect("refused");
            assert!(message.contains("this TV"), "{message}");
        }
    }

    /// A 4K stream with `kbps` for an older TV; [`refused`] has what the TV showed nothing of.
    fn large_legacy_stream(kbps: u32) -> (LegacyVideo, VideoSetup, Limit) {
        REFUSED.lock().unwrap_or_else(|p| p.into_inner()).clear();
        let video = LegacyVideo {
            shared: MediaShared::new(AudioConfiguration::STEREO, false),
            owner: None,
            reopened: false,
            large_mode: None,
            startup_watch: None,
            plane: PlaneLog::default(),
            kbps,
            refuse: |what| REFUSED.lock().unwrap_or_else(|p| p.into_inner()).push(what),
        };
        let setup = VideoSetup {
            width: 3840,
            height: 2160,
            fps: 60,
            format: VIDEO_FORMAT_MASK_H264,
            chroma_packing: 0,
            logical_width: 3840,
            logical_height: 2160,
            color_space: 0,
            color_range: 0,
        };
        (video, setup, Limit::from_answer(Mode::of(&setup)))
    }
    static REFUSED: Mutex<Vec<Refused>> = Mutex::new(Vec::new());
    fn refused() -> Vec<String> {
        let refused = REFUSED.lock().unwrap_or_else(|p| p.into_inner());
        refused
            .iter()
            .map(|what| match what {
                Refused::Picture(mode) => mode.to_string(),
                Refused::Bitrate => "bitrate".to_owned(),
            })
            .collect()
    }

    /// The picture may be fine with less, so its size is not ruled out.
    #[test]
    fn a_large_picture_that_stays_black_above_lgs_bitrate_is_asked_for_again_with_less() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let legacy = fake_legacy(3840);
        for (kbps, refusal, said) in [
            (80_000, "bitrate", "80 Mbps"),
            (80_000, "bitrate", "at most 50 Mbps"),
            (LARGE_PICTURE_KBPS, "3840x2160@60", "smaller picture"),
        ] {
            let (mut video, setup, limit) = large_legacy_stream(kbps);
            assert_eq!(video.setup_with(&legacy, limit, &setup), Ok(()));
            assert!(!video.stays_black(&legacy, false, 1_000_000));
            assert!(video.stays_black(&legacy, false, 6_000_000));
            assert_eq!(refused(), [refusal], "{kbps}");
            let message = video.shared.take_error();
            assert!(message.contains(said), "{message}");
        }

        // A decoder that does not even open has not seen a bitrate.
        let (mut video, setup, limit) = large_legacy_stream(80_000);
        assert_eq!(video.setup_with(&fake_legacy(1920), limit, &setup), Err(-1));
        assert_eq!(refused(), ["3840x2160@60"]);
        assert!(video.shared.take_error().contains("smaller picture"));
    }

    #[test]
    fn a_large_picture_an_older_tv_does_not_open_is_not_asked_for_again() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let (mut video, setup, limit) = large_legacy_stream(LARGE_PICTURE_KBPS);
        assert_eq!(video.setup_with(&fake_legacy(1920), limit, &setup), Err(-1));
        assert!(video.shared.take_error().contains("smaller picture"));
        assert_eq!(refused(), ["3840x2160@60"]);

        // A TV that opens nothing at the moment has another reason, which may pass.
        let (mut video, setup, limit) = large_legacy_stream(LARGE_PICTURE_KBPS);
        assert_eq!(video.setup_with(&fake_legacy(0), limit, &setup), Err(-1));
        assert!(video.shared.take_error().contains("refused the stream"));
        assert!(refused().is_empty());
        let small = VideoSetup {
            width: 1920,
            height: 1080,
            ..setup
        };
        assert_eq!(video.setup_with(&fake_legacy(0), limit, &small), Err(-1));
        assert!(video.shared.take_error().contains("refused the stream"));
        assert!(refused().is_empty());
    }

    #[test]
    fn a_large_picture_an_older_tv_takes_none_of_is_not_asked_for_again() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let legacy = fake_legacy(3840);
        let (mut video, setup, limit) = large_legacy_stream(LARGE_PICTURE_KBPS);
        assert_eq!(video.setup_with(&legacy, limit, &setup), Ok(()));
        let owner = video.owner.expect("open");
        LEGACY_PLAY_FAIL.store(true, Ordering::SeqCst);
        assert!(legacy.play_video(owner, &[0; 8]).is_err());
        assert!(!video.stays_black(&legacy, false, 1_000_000));
        assert!(!video.stays_black(&legacy, false, 5_900_000));
        assert!(refused().is_empty() && video.shared.take_error().is_empty());
        assert!(video.stays_black(&legacy, false, 6_000_000));
        assert_eq!(refused(), ["3840x2160@60"]);
        assert!(video.shared.take_error().contains("smaller picture"));
        assert_eq!(legacy.play_video(owner, &[0; 8]), Err("not open".into()));
        assert!(!video.stays_black(&legacy, false, 60_000_000), "only once");

        // Up to 1080p60, refusals stay with the ordinary startup timeout.
        let (mut video, setup, limit) = large_legacy_stream(LARGE_PICTURE_KBPS);
        let small = VideoSetup {
            width: 1920,
            height: 1080,
            ..setup
        };
        assert_eq!(video.setup_with(&legacy, limit, &small), Ok(()));
        assert!(!video.stays_black(&legacy, false, 1_000_000));
        assert!(!video.stays_black(&legacy, false, 60_000_000));
        assert!(refused().is_empty());
    }

    fn legacy_1080p_stream(legacy: &ndl::LegacyNdl) -> LegacyVideo {
        let (mut video, mut setup, limit) = large_legacy_stream(20_000);
        setup.width = 1920;
        setup.height = 1080;
        video.setup_with(legacy, limit, &setup).unwrap();
        video
    }

    #[test]
    fn large_legacy_streams_still_require_a_picture_report_when_available() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let legacy = fake_legacy(3840);
        let (mut video, setup, limit) = large_legacy_stream(20_000);
        video.setup_with(&legacy, limit, &setup).unwrap();
        let owner = video.owner.unwrap();
        for n in 0..60 {
            legacy.play_video(owner, &[1]).unwrap();
            assert!(!video.stays_black(&legacy, true, n * 16_667));
        }
        assert!(video.stays_black(&legacy, true, 5_000_000));
        assert_eq!(refused(), ["3840x2160@60"]);
        assert!(matches!(video.shared.take_failure(), Some(MediaFailure::Video(_))));
    }

    #[test]
    fn ordinary_legacy_streams_survive_silent_and_late_picture_reports() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        for (width, height) in [(1280, 720), (1920, 1080)] {
            for late_report in [false, true] {
                let legacy = fake_legacy(1920);
                let (mut video, mut setup, limit) = large_legacy_stream(20_000);
                setup.width = width;
                setup.height = height;
                video.setup_with(&legacy, limit, &setup).unwrap();
                let owner = video.owner.unwrap();
                assert_eq!(legacy.shows_pictures(owner), Some(false));
                // Keep feeding past both the picture count and the five-second deadline.
                for n in 0..420 {
                    legacy.play_video(owner, &[1]).unwrap();
                    if late_report && n == 360 {
                        report_picture(owner);
                    }
                    assert!(!video.stays_black(&legacy, true, n * 16_667));
                }
                assert_eq!(legacy.shows_pictures(owner), Some(late_report));
                assert_eq!(video.owner, Some(owner));
                assert!(!video.reopened && !video.shared.stalled());
                assert!(video.shared.take_failure().is_none());
                assert!(refused().is_empty());

                // Actual sustained refusals still get one restart after a silent startup.
                if !late_report {
                    let frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
                    assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
                    let replacement = reopen_stalled(&mut video, &legacy);
                    assert!(video.reopened);
                    assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
                    report_picture(replacement);
                    assert!(video.shared.take_failure().is_none());
                    assert!(!video.shared.stalled());
                    assert!(refused().is_empty());
                }
                legacy.close_video();
            }
        }
    }

    #[test]
    fn legacy_1080p_keeps_playing_after_a_report_or_without_callback_support() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        for legacy in [fake_legacy(1920), legacy_without_reports()] {
            let mut video = legacy_1080p_stream(&legacy);
            let owner = video.owner.unwrap();
            for n in 0..60 {
                legacy.play_video(owner, &[1]).unwrap();
                if n == 5 && legacy.reports_pictures() {
                    report_picture(owner);
                }
                assert!(!video.stays_black(&legacy, true, n * 100_000));
            }
            assert!(video.shared.take_failure().is_none());
            legacy.close_video();
        }
    }

    #[test]
    fn legacy_play_failure_reopens_once_per_stream_and_waits_for_a_key_frame() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let legacy = fake_legacy(1920);
        let mut video = legacy_1080p_stream(&legacy);
        let first = video.owner.unwrap();
        let shared = Arc::clone(&video.shared);
        let five_seconds_pass = || shared.load_again_at_us.store(1, Ordering::Relaxed);
        let mut frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
        for number in 1..288 {
            frame.number = number;
            assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
            frame.frame_type = FrameType::P;
        }

        assert_eq!(legacy.shows_pictures(first), Some(false));
        // Nightjar #472: the decoder starts refusing every frame, including requested IDRs.
        LEGACY_PLAY_FAIL.store(true, Ordering::SeqCst);
        frame.number = 288;
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
        assert_eq!(video.owner, Some(first));
        assert!(!shared.stalled());
        five_seconds_pass();
        frame.frame_type = FrameType::Idr;
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
        let second = video.owner.unwrap();
        assert_ne!(second, first);
        assert!(shared.stalled());
        assert_eq!(legacy.shows_pictures(second), Some(false));
        assert!(legacy.play_video(first, &[1]).is_err());

        // An already queued P-frame cannot start the fresh decoder.
        LEGACY_PLAY_FAIL.store(false, Ordering::SeqCst);
        frame.frame_type = FrameType::P;
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
        assert_eq!(shared.frames.load(Ordering::Relaxed), 287);
        frame.frame_type = FrameType::Idr;
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
        assert!(!shared.stalled(), "ordinary playback recovered on the IDR");
        assert_eq!(legacy.shows_pictures(second), Some(false));
        assert!(
            shared.take_error().is_empty(),
            "the app polls even on a still desktop"
        );
        assert!(!shared.stalled());
        assert_eq!(shared.frames.load(Ordering::Relaxed), 288);

        // A brief recovery followed by another stall must not reopen or relaunch at 720p.
        LEGACY_PLAY_FAIL.store(true, Ordering::SeqCst);
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
        five_seconds_pass();
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
        assert!(video.owner.is_none());
        assert!(legacy.play_video(second, &[1]).is_err());
        assert!(matches!(
            shared.take_failure(),
            Some(MediaFailure::Other(message)) if message.contains("fake error")
        ));
        assert!(shared.take_failure().is_none());
        assert!(refused().is_empty());
    }

    #[test]
    fn a_refused_frame_is_logged_with_what_the_plane_took_before() {
        let mut plane = PlaneLog::default();
        plane.taken(700);
        plane.taken(60);
        assert_eq!(
            plane.refused(288, FrameType::Idr, 512, "why"),
            "video: legacy NDL refused frame 288 (key frame, 512 bytes) after taking 2 frames, 760 bytes since it opened: why"
        );
        let delta = plane.refused(289, FrameType::P, 30, "why");
        assert!(delta.contains("frame 289 (P-frame, 30 bytes)"), "{delta}");
    }

    #[test]
    fn a_reopened_legacy_plane_starts_its_log_anew() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let legacy = fake_legacy(1920);
        let mut video = legacy_1080p_stream(&legacy);
        let frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
        for _ in 0..3 {
            assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
        }
        assert!(!video.plane.shown);
        report_picture(video.owner.unwrap());
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
        assert!(video.plane.shown);
        LEGACY_PLAY_FAIL.store(true, Ordering::SeqCst);
        for _ in 0..12 {
            assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
        }
        assert_eq!(video.plane.frames, 4, "refused frames do not count");
        assert_eq!(video.shared.video_errors.load(Ordering::Relaxed), 12);

        let next = reopen_stalled(&mut video, &legacy);
        assert_eq!(video.shared.video_errors.load(Ordering::Relaxed), 0);
        assert_eq!(video.plane.frames, 0);
        assert!(!video.plane.shown);
        report_picture(next);
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
        assert_eq!(video.plane.frames, 1);
        assert!(video.plane.shown);
        legacy.close_video();
    }

    #[test]
    fn legacy_replacement_refusing_every_key_frame_closes_once() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let legacy = fake_legacy(1920);
        let mut video = legacy_1080p_stream(&legacy);
        let frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
        let owner = reopen_stalled(&mut video, &legacy);
        LEGACY_PLAY_FAIL.store(true, Ordering::SeqCst);
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
        assert_eq!(video.owner, Some(owner));
        video.shared.load_again_at_us.store(1, Ordering::Relaxed);
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
        assert!(video.owner.is_none());
        assert!(legacy.play_video(owner, &[1]).is_err());
        assert!(matches!(
            video.shared.take_failure(),
            Some(MediaFailure::Other(message)) if message.contains("fake error")
        ));
        assert!(video.shared.take_failure().is_none());
    }

    #[test]
    fn legacy_recovery_times_out_in_the_app_without_any_more_submissions() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        for deltas in [0, 3] {
            let legacy = fake_legacy(1920);
            let mut video = legacy_1080p_stream(&legacy);
            let mut frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
            assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
            let owner = reopen_stalled(&mut video, &legacy);
            frame.frame_type = FrameType::P;
            for _ in 0..deltas {
                assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
            }
            assert_eq!(video.shared.frames.load(Ordering::Relaxed), 1);
            assert_eq!(video.owner, Some(owner));
            assert!(video.shared.take_error().is_empty());
            video.shared.load_again_at_us.store(1, Ordering::Relaxed);
            assert!(matches!(
                video.shared.take_failure(),
                Some(MediaFailure::Other(_))
            ));
            assert!(video.shared.take_error().is_empty());
            assert!(refused().is_empty());
            legacy.close_video();
        }
    }

    fn reopen_stalled(video: &mut LegacyVideo, legacy: &ndl::LegacyNdl) -> u64 {
        let old = video.owner.unwrap();
        let frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
        LEGACY_PLAY_FAIL.store(true, Ordering::SeqCst);
        assert_eq!(video.submit_with(legacy, &frame), DecodeStatus::NeedIdr);
        video.shared.load_again_at_us.store(1, Ordering::Relaxed);
        assert_eq!(video.submit_with(legacy, &frame), DecodeStatus::NeedIdr);
        LEGACY_PLAY_FAIL.store(false, Ordering::SeqCst);
        assert!(video.shared.stalled());
        let next = video.owner.unwrap();
        assert_ne!(old, next);
        next
    }

    #[test]
    fn ordinary_replacements_keep_playing_through_silent_or_late_callbacks() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        for (width, height) in [(1280, 720), (1920, 1080)] {
            for late_report in [false, true] {
                let legacy = fake_legacy(1920);
                let (mut video, mut setup, limit) = large_legacy_stream(20_000);
                setup.width = width;
                setup.height = height;
                video.setup_with(&legacy, limit, &setup).unwrap();
                let mut frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
                assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
                let owner = reopen_stalled(&mut video, &legacy);
                assert_eq!(legacy.shows_pictures(owner), Some(false));
                frame.frame_type = FrameType::P;
                assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
                frame.frame_type = FrameType::Idr;
                assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
                frame.frame_type = FrameType::P;
                for n in 0..420 {
                    if n == 300 {
                        // Expire the original five-second deadline only if still armed.
                        let deadline = &video.shared.load_again_at_us;
                        if deadline.load(Ordering::Relaxed) != 0 {
                            deadline.store(1, Ordering::Relaxed);
                        }
                        assert!(video.shared.take_failure().is_none());
                    }
                    if late_report && n == 360 {
                        report_picture(owner);
                    }
                    assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
                }
                assert_eq!(video.shared.frames.load(Ordering::Relaxed), 422);
                assert_eq!(legacy.shows_pictures(owner), Some(late_report));
                assert!(!video.shared.stalled());
                assert_eq!(video.shared.load_again_at_us.load(Ordering::Relaxed), 0);
                assert_eq!(video.owner, Some(owner));

                // A new refusal must get its own full timeout, but no second restart.
                LEGACY_PLAY_FAIL.store(true, Ordering::SeqCst);
                assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
                assert!(video.shared.take_failure().is_none());
                video.shared.load_again_at_us.store(1, Ordering::Relaxed);
                frame.frame_type = FrameType::Idr;
                assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
                assert!(video.owner.is_none());
                assert!(matches!(
                    video.shared.take_failure(),
                    Some(MediaFailure::Other(_))
                ));
                assert!(refused().is_empty());
            }
        }
    }

    #[test]
    fn legacy_recovery_without_reports_finishes_on_the_first_accepted_key_frame() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let legacy = legacy_without_reports();
        let mut video = legacy_1080p_stream(&legacy);
        let frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
        let owner = reopen_stalled(&mut video, &legacy);
        assert_eq!(legacy.shows_pictures(owner), None);
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
        assert!(!video.shared.stalled());
        assert_eq!(video.shared.load_again_at_us.load(Ordering::Relaxed), 0);
        legacy.close_video();
    }

    #[test]
    fn legacy_recovery_requires_a_new_picture_even_after_a_successful_large_stream() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        for reports in [false, true] {
            let legacy = fake_legacy(3840);
            let (mut video, setup, limit) = large_legacy_stream(20_000);
            video.setup_with(&legacy, limit, &setup).unwrap();
            report_picture(video.owner.unwrap());
            let mut frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
            assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
            let first = video.owner.unwrap();
            let second = reopen_stalled(&mut video, &legacy);
            let deadline = video.shared.load_again_at_us.load(Ordering::Relaxed);
            assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
            frame.frame_type = FrameType::P;
            assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
            report_picture(first);
            assert!(video.shared.take_error().is_empty());
            assert!(video.shared.stalled());
            LEGACY_PLAY_FAIL.store(true, Ordering::SeqCst);
            assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
            LEGACY_PLAY_FAIL.store(false, Ordering::SeqCst);
            frame.frame_type = FrameType::Idr;
            assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
            assert_eq!(
                video.shared.load_again_at_us.load(Ordering::Relaxed),
                deadline
            );
            assert_eq!(video.owner, Some(second));
            if reports {
                report_picture(second);
                assert!(video.shared.take_failure().is_none());
                assert!(!video.shared.stalled());
            } else {
                video.shared.load_again_at_us.store(1, Ordering::Relaxed);
                assert!(matches!(
                    video.shared.take_failure(),
                    Some(MediaFailure::Other(_))
                ));
            }
            assert!(refused().is_empty());
            legacy.close_video();
        }
    }

    #[test]
    fn legacy_stream_without_a_first_frame_keeps_its_startup_timeout() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let legacy = fake_legacy(1920);
        let mut video = legacy_1080p_stream(&legacy);
        let first = video.owner;
        let frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
        LEGACY_PLAY_FAIL.store(true, Ordering::SeqCst);
        video.submit_with(&legacy, &frame);
        for _ in 0..=LOADS_WITHOUT_A_FRAME {
            assert!(video.shared.take_error().is_empty());
            video.shared.load_again_at_us.store(1, Ordering::Relaxed);
            video.submit_with(&legacy, &frame);
            assert_eq!(video.owner, first);
        }
        assert_eq!(video.shared.take_error(), tr(NEVER_TAKEN));
        legacy.close_video();
    }

    #[test]
    fn legacy_failed_reopen_quits_the_decoder_and_ends_the_stream() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let legacy = fake_legacy(1920);
        let mut video = legacy_1080p_stream(&legacy);
        let first = video.owner.unwrap();
        let frame = Frame { frame_type: FrameType::Idr, ..Frame::default() };
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::Ok);
        LEGACY_PLAY_FAIL.store(true, Ordering::SeqCst);
        LEGACY_OPENS.store(0, Ordering::SeqCst);
        assert_eq!(video.submit_with(&legacy, &frame), DecodeStatus::NeedIdr);
        let quits = QUIT_CALLS.load(Ordering::SeqCst);
        video.shared.load_again_at_us.store(1, Ordering::Relaxed);
        video.submit_with(&legacy, &frame);
        assert!(video.owner.is_none());
        assert!(legacy.play_video(first, &[1]).is_err());
        assert!(video.shared.take_error().contains("fake error"));
        assert_eq!(QUIT_CALLS.load(Ordering::SeqCst), quits + 2);
        video.submit_with(&legacy, &frame);
        legacy.close_video();
        assert_eq!(QUIT_CALLS.load(Ordering::SeqCst), quits + 2);
        assert!(refused().is_empty());
    }

    #[test]
    fn the_render_buffer_queries_are_reported_now_and_then() {
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        for _ in 0..119 {
            shared.queried(1_000);
        }
        assert_eq!(shared.take_query_report(), None);
        shared.queried(13_000);
        let report = shared.take_query_report().unwrap();
        assert!(
            report.contains("120 ") && report.contains("p50 1000, p95 1000, p99 1000"),
            "{report}"
        );
        assert!(report.contains("max 13000"), "{report}");
        assert_eq!(shared.take_query_report(), None);
    }

    #[test]
    fn legacy_video_is_centered_and_keeps_aspect_ratio() {
        assert_eq!(fit_area(1920, 1080), (0, 0, 1920, 1080));
        assert_eq!(fit_area(640, 480), (240, 0, 1440, 1080));
        assert_eq!(fit_area(1920, 800), (0, 140, 1920, 800));
    }

    #[test]
    fn legacy_audio_reports_the_returned_spec_and_only_known_conversions() {
        let (_, stereo) = AudioSpec::open_queue(48_000, 2, |request, obtained| {
            assert_eq!(request.samples, 512);
            obtained.freq = request.freq;
            obtained.format = request.format;
            obtained.channels = request.channels;
            obtained.samples = request.samples;
            1
        })
        .unwrap();
        assert!(stereo.contains("48000 Hz, format 0x8010, 2 channels, 512 samples"));
        assert!(stereo.contains("Nightjar stereo conversion no"));
        assert!(stereo.contains("SDL device conversion unknown"));

        let (_, report) = AudioSpec::open_queue(48_000, 6, |_, obtained| {
            obtained.freq = 44_100;
            obtained.format = 0x8120;
            obtained.channels = 4;
            obtained.samples = 1024;
            2
        })
        .unwrap();
        assert!(report.contains("44100 Hz, format 0x8120, 4 channels, 1024 samples"));
        assert!(report.contains("Opus 6 channels, Nightjar stereo conversion yes"));
        assert!(AudioSpec::open_queue(48_000, 2, |_, _| 0).is_none());
    }

    #[test]
    fn legacy_audio_folds_to_stereo() {
        let mut out = Vec::new();
        to_stereo(&[10, -10, 20, -20], 2, &mut out);
        assert_eq!(out, [10, -10, 20, -20]);
        to_stereo(&[7, -7], 1, &mut out);
        assert_eq!(out, [7, 7, -7, -7]);
        to_stereo(&[1, 2, 3, 4, 5, 6, 7, 8], 4, &mut out);
        assert_eq!(out, [1, 2, 5, 6]);
    }

    fn tv_queue(seconds: u64, stall: Option<u64>) -> (Vec<u32>, u32) {
        tv_queue_of(seconds, stall, 150, 512, false)
    }

    /// Pairs of 5 ms packets every 10 ms into a queue the TV takes `samples` from; `stall` is
    /// when (ms) `delay` ms of packets are held back and come at once, `keeps` the rule until 8.0.2.
    /// Returns what waited at the end of each second in us, and how often the TV found too little.
    fn tv_queue_of(
        seconds: u64,
        stall: Option<u64>,
        delay: u64,
        samples: u32,
        keeps: bool,
    ) -> (Vec<u32>, u32) {
        let period_us = samples * 1000 / 48;
        let mut level = QueueLevel::new(240, 48_000);
        level.keeps = keeps;
        level.retry_at = u64::MAX;
        level.period_us = period_us;
        level.reserve.set_device(period_us);
        let (mut queued, mut dry) = (0u32, 0);
        let mut next_take = None;
        let mut waited = Vec::new();
        for pair in 0..seconds * 100 {
            let sent = pair * 10;
            let at = match stall {
                Some(from) if (from..from + delay).contains(&sent) => from + delay,
                _ => sent,
            } * 1000;
            let mut silent = 0;
            while let Some(take) = next_take.filter(|&take| take <= at) {
                dry += u32::from(queued < period_us);
                silent += period_us.saturating_sub(queued);
                queued = queued.saturating_sub(period_us);
                next_take = Some(take + u64::from(period_us));
            }
            for _ in 0..2 {
                if let Some(lead) = level.feed(false, queued, at, 0, std::mem::take(&mut silent)) {
                    queued += lead + 5_000;
                    next_take.get_or_insert(at + 3_000);
                }
            }
            if pair % 100 == 99 {
                waited.push(queued);
            }
        }
        (waited, dry)
    }

    #[test]
    fn the_tv_queue_comes_down_to_what_the_network_needs() {
        let (waited, dry) = tv_queue(60, None);
        assert_eq!(dry, 0, "no gap on a steady network");
        let mean = |seconds: &[u32]| seconds.iter().sum::<u32>() / seconds.len() as u32;
        assert!(
            mean(&waited[40..]) + 4_000 <= mean(&waited[..8]),
            "less than at the start once it knows the network: {waited:?}"
        );
    }

    #[test]
    fn paired_tv_queue_releases_one_50_ms_stall_within_forty_seconds() {
        let (waited, _) = tv_queue_of(120, Some(60_000), 50, 512, false);
        let mean = |s: &[u32]| s.iter().sum::<u32>() / s.len() as u32;
        let before = mean(&waited[40..60]);
        let after = mean(&waited[100..]);
        assert!(after <= before + 5_000, "{before} us -> {after} us");
    }

    #[test]
    fn the_tv_queue_gives_a_stall_back() {
        let (waited, dry) = tv_queue(120, Some(30_000));
        assert!((1..=14).contains(&dry), "only the stall itself: {dry}");
        // The old queue kept up to 80 ms for the rest of the stream.
        assert!(
            waited[100..].iter().max() <= waited[..8].iter().max(),
            "back where it was: {waited:?}"
        );
    }

    /// SDL may take more at once than it was asked to; no TV has told us what it takes.
    #[test]
    fn a_tv_that_takes_more_at_once_has_no_more_gaps_than_before() {
        for samples in [512, 1024, 2048] {
            for stall in [None, Some(30_000)] {
                let (_, before) = tv_queue_of(120, stall, 150, samples, true);
                let (_, dry) = tv_queue_of(120, stall, 150, samples, false);
                assert!(dry <= before, "{samples} {stall:?}: {dry}, was {before}");
            }
        }
    }

    #[test]
    fn a_tv_that_keeps_running_dry_gets_the_old_queue_back() {
        let run_dry = |every_us: u64, times: u64| {
            let mut level = QueueLevel::new(240, 48_000);
            for n in 0..=times {
                level.feed(false, 0, n * every_us, 0, 1000);
            }
            level
        };
        // Once in 15 s is a poor network the reserve is made for.
        let seldom = run_dry(15_000_000, 40);
        assert!(!seldom.keeps);
        assert_eq!(seldom.all_gaps, 40);
        let mut often = run_dry(2_000_000, u64::from(MANY_GAPS));
        assert!(often.keeps);
        assert!(often.summary().contains("kept what stalls left"));
        // From here on nothing is left out below 80 ms, and an empty queue starts with 40.
        let now = 60_000_000;
        assert_eq!(often.feed(false, 0, now, 0, 1000), Some(START_LEAD_US));
        assert_eq!(often.feed(false, KEEP_US - 1, now, 0, 0), Some(0));
        assert_eq!(often.feed(false, KEEP_US, now, 0, 0), None);
    }

    #[test]
    fn one_tv_spike_is_forgotten_and_a_quiet_network_earns_another_try() {
        let mut level = QueueLevel::new(240, 48_000);
        // A single late burst eats the queue once, then every packet is on time.
        for n in 0..12_000u64 {
            let at = n * 5000;
            let waiting = if n == 4_000 { 1_000 } else { 51_000 };
            level.feed(false, waiting, at, 0, 0);
        }
        assert_eq!(level.reserve.lateness_us(), LEAST_LATE_US);
        for n in 0..MANY_GAPS {
            level.ran_dry(61_000_000 + u64::from(n) * 1_000_000);
        }
        assert!(level.keeps);
        // A new gap restarts the clean period, even during fallback.
        level.feed(false, 0, 200_000_000, 0, 10_000);
        level.feed(false, 40_000, 250_000_000, 0, 0);
        assert!(level.keeps);
        level.feed(false, 40_000, 380_000_000, 0, 0);
        assert!(!level.keeps);
        for n in 0..MANY_GAPS {
            level.ran_dry(381_000_000 + u64::from(n) * 1_000_000);
        }
        level.feed(false, 40_000, 566_000_000, 0, 0);
        assert!(level.keeps);
        level.feed(false, 40_000, 746_000_000, 0, 0);
        assert!(!level.keeps);
    }

    #[test]
    fn a_tv_queue_that_ran_dry_starts_again_with_the_reserve() {
        let mut level = QueueLevel::new(240, 48_000);
        assert_eq!(
            level.feed(true, 0, 0, 0, 0),
            None,
            "nothing to conceal from yet"
        );
        assert_eq!(level.feed(false, 0, 0, 0, 0), Some(START_LEAD_US));
        assert_eq!(level.feed(false, 40_000, 0, 0, 0), Some(0));
        // 45 ms were queued and 100 have passed: the lost packet already had its time concealed.
        assert_eq!(level.feed(true, 0, 100_000, 5_000, 0), None);
        let lead = level
            .feed(false, 0, 100_000, 35_000, 15_000)
            .expect("sound again");
        assert!((10_000..START_LEAD_US + 15_000).contains(&lead), "{lead}");
    }

    #[test]
    fn fold_51_to_stereo_mixes_center_and_surrounds_with_clamping() {
        let mut out = Vec::new();
        // Frame 0: pure FL/FR; Frame 1: loud C + surrounds that must clamp cleanly.
        let src: [i16; 12] = [
            1000, -1000, 0, 0, 0, 0, 25_000, -25_000, 20_000, 0, 10_000, -10_000,
        ];
        fold_51_to_stereo(&src, &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], 1000);
        assert_eq!(out[1], -1000);
        assert_eq!(out[2], i16::MAX);
        assert!(out[3] < 0);
    }

    #[test]
    fn fold_51_to_stereo_keeps_the_subwoofers_channel() {
        let mut out = Vec::new();
        for (channel, expected) in [
            [1000, 0],
            [0, 1000],
            [707, 707],
            [354, 354],
            [707, 0],
            [0, 707],
        ]
        .into_iter()
        .enumerate()
        {
            let mut src = [0; 6];
            src[channel] = 1000;
            fold_51_to_stereo(&src, &mut out);
            assert_eq!(out, expected, "channel {channel}");
        }
    }

    #[test]
    fn video_setup_rejects_zero_or_negative_dimensions() {
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        let mut decoder = NdlVideo {
            shared: Arc::clone(&shared),
        };
        for (width, height) in [(0, 1080), (1920, 0), (-1, 1080)] {
            let setup = VideoSetup {
                format: nightjar_core::sdp::VIDEO_FORMAT_H264,
                width,
                height,
                fps: 60,
                chroma_packing: 0,
                logical_width: width,
                logical_height: height,
                color_space: 0,
                color_range: 0,
            };
            assert_eq!(decoder.setup(&setup), Err(-1));
            assert!(!shared.take_error().is_empty());
            assert!(shared.take_error().is_empty());
        }
    }

    #[test]
    fn defer_unload_holds_ndl_unload_out_of_video_cleanup_until_dropped() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let ndl = fake_ndl();
        let shared = MediaShared::new(AudioConfiguration::STEREO, false);
        let gen1 = ndl.load(1920, 1080, ndl::VIDEO_H265, 2).expect("load 1");
        shared.on_ndl_loaded(&ndl, gen1);

        // Without defer (e.g. failed startup), `cleanup_unload` unloads immediately.
        let unloads = UNLOAD_CALLS.load(Ordering::SeqCst);
        shared.cleanup_unload(|| {
            ndl.unload_after_query(gen1);
        });
        assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), unloads + 1);

        // With defer held across `session.stop()`, `cleanup_unload` leaves NDL loaded so webOS
        // stays in its low-latency / HDR range until teardown drops the guard and unloads.
        let gen2 = ndl.load(1920, 1080, ndl::VIDEO_H265, 2).expect("load 2");
        shared.on_ndl_loaded(&ndl, gen2);
        let unloads = UNLOAD_CALLS.load(Ordering::SeqCst);
        let defer = shared.defer_unload();
        shared.cleanup_unload(|| {
            ndl.unload_after_query(gen2);
        });
        assert_eq!(
            UNLOAD_CALLS.load(Ordering::SeqCst),
            unloads,
            "deferred cleanup must keep NDL loaded"
        );
        drop(defer);
        ndl.unload_after_query(gen2);
        assert_eq!(UNLOAD_CALLS.load(Ordering::SeqCst), unloads + 1);
    }
}
