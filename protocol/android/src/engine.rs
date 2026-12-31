//! The one stream the app runs at a time, and the per-stream extras around it: phase lock
//! reports, the microphone encoder and the present clock. The JNI entry points in `lib.rs`
//! are thin wrappers over these functions.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};

use nightjar_core::connect::jumbo_memory::JumboPath;
use nightjar_core::control::ClientMessage;
use nightjar_core::control::clipboard_sync::{
    ClipboardItem, ClipboardSync, PreparedLocal, Received,
};
use nightjar_core::rtsp::MicrophoneState;
use nightjar_core::sdp::{self, StreamConfig};
use nightjar_core::session::{
    AudioGauges, HostInfo, InputHandle, Interrupt, NetworkChange, NetworkHint, Session,
    SessionConfig, Timeline, VideoGauges,
};
use nightjar_policy::controller::gyro_button::GyroButton;
use rubylight_protocol::capture_latency::{
    CaptureClockReply, CaptureClockTracker, CaptureLatencyStats, CaptureLatencyTracker,
};
use rubylight_protocol::clipboard_sync::{CLIPBOARD_SYNC_MESSAGE_TYPE, Frame};
use rubylight_protocol::control::ClockSyncReply;
use rubylight_protocol::present_clock::{Grid, GridSchedule, PresentClock, Schedule, Settings};

use crate::bridge::Bridge;
use crate::extras::{self, PhaseLockReports};
use crate::listener::Events;
use crate::renderers::{Audio, Video};
use crate::{opus, platform};

/// `MIC_STATE_*` of MoonBridge.
pub const MIC_STATE_OFF: i32 = 0;
pub const MIC_STATE_NOT_OFFERED: i32 = 1;
pub const MIC_STATE_UNAVAILABLE: i32 = 2;
pub const MIC_STATE_READY: i32 = 3;

/// `MoonBridge.CLIPBOARD_SYNC_*`: what [`clipboard_sync_start`] did.
pub const CLIPBOARD_SYNC_ON: i32 = 0;
pub const CLIPBOARD_SYNC_NOT_OFFERED: i32 = 1;
pub const CLIPBOARD_SYNC_FAILED: i32 = 2;

/// `MoonBridge.CLIPBOARD_COPY_*`: what [`clipboard_sync_local`] did with a copy made here.
pub const CLIPBOARD_COPY_SENT: i32 = 0;
pub const CLIPBOARD_COPY_SKIPPED: i32 = 1;
pub const CLIPBOARD_COPY_TOO_LARGE: i32 = 2;
/// The sync is off or the send failed.
pub const CLIPBOARD_COPY_FAILED: i32 = 3;

struct Microphone {
    encoder: opus::Encoder,
    last_frame: Option<Instant>,
    sent: u32,
    errors: u32,
}

struct CaptureLatencyState {
    clock: CaptureClockTracker,
    tracker: CaptureLatencyTracker,
    /// Unwrapped 90 kHz RTP clock fallback when 0x5537 is active without 16-byte capture headers.
    rtp_anchor: Option<(u32, u64)>,
    /// Recent `(frame_number, host_capture_us)` pairs bounded to 64 frames.
    recent_captures: VecDeque<(u32, u64)>,
    last_clock_sync_probe_us: u64,
}

impl CaptureLatencyState {
    fn reset(&mut self) {
        self.clock.reset();
        self.tracker.clear();
        self.rtp_anchor = None;
        self.recent_captures.clear();
        self.last_clock_sync_probe_us = 0;
    }

    fn rtp_to_host_us(&mut self, rtp: u32) -> u64 {
        let ticks = match self.rtp_anchor {
            Some((prev_rtp, prev_ticks)) => {
                let delta = rtp.wrapping_sub(prev_rtp) as i32;
                let next = if delta >= 0 {
                    prev_ticks.saturating_add(delta as u64)
                } else {
                    prev_ticks.saturating_sub(delta.unsigned_abs() as u64)
                };
                self.rtp_anchor = Some((rtp, next));
                next
            }
            None => {
                let initial = u64::from(rtp);
                self.rtp_anchor = Some((rtp, initial));
                initial
            }
        };
        ticks.saturating_mul(100) / 9
    }
}

/// Serializes phase-lock report collection, dispatch, reset, and explicit VRR/ARR release so a
/// concurrent flush can never transmit an obsolete report after `Report::RELEASE`. Locked before
/// `ENGINE.session` when both are held (same lock order as `clipboard`).
#[derive(Default)]
struct PhaseLockState {
    reports: PhaseLockReports,
    reported: bool,
}

impl PhaseLockState {
    fn reset(&mut self) {
        self.reports.reset();
    }

    fn clear_all(&mut self) {
        self.reports.reset();
        self.reported = false;
    }

    fn flush_with(&mut self, now_ms: u64, mut send_fn: impl FnMut(ClientMessage) -> bool) -> bool {
        let Some(report) = self.reports.take(now_ms) else {
            return false;
        };
        if send_fn(ClientMessage::PhaseLockReport(report)) {
            self.reported = true;
            true
        } else {
            false
        }
    }

    fn release_with(
        &mut self,
        supported: bool,
        mut send_fn: impl FnMut(ClientMessage) -> bool,
    ) -> bool {
        self.reports.reset();
        if supported
            && self.reported
            && send_fn(ClientMessage::PhaseLockReport(
                rubylight_protocol::phase_lock::Report::RELEASE,
            ))
        {
            self.reported = false;
            return true;
        }
        false
    }
}

struct Engine {
    /// Held only for one short call (a query, a send, microphone). Stop takes the session out
    /// before tearing it down, so callbacks that query it while threads join cannot deadlock.
    /// Each session has its own id, from 1: USB forwarding tells this stream from the last.
    session: Mutex<Option<(u64, Session)>>,
    /// Dedicated reader-writer slot for the running session's [`InputHandle`], published with
    /// `session` so 120–1000 Hz JNI input takes a shared read lock and never serializes against
    /// microphone sends, telemetry queries, or clock-sync probes on `ENGINE.session`.
    input: RwLock<Option<(u64, InputHandle)>>,
    sessions: AtomicU64,
    active_session_id: AtomicU64,
    /// Bumped by every [`stop`]; a start captures it on entry and refuses to publish when
    /// it moved, so a stop that landed during the handshake cannot be overwritten by the
    /// publish that follows it.
    stop_generation: AtomicU64,
    /// Bumped by every [`start`]; a failed start only clears shared stream state (Frame Warp)
    /// when no newer start has begun since its own.
    start_sequence: AtomicU64,
    /// Held across a publish (and across `stop`'s clear), so generation check, input,
    /// session and active id move together with stop's clear — never interleaved.
    publish: Mutex<()>,
    interrupt: Mutex<Interrupt>,
    phase_lock: Mutex<PhaseLockState>,
    phase_lock_lead_us: AtomicI32,
    microphone: Mutex<Option<Microphone>>,
    microphone_state: AtomicI32,
    present_clock: Mutex<Option<PresentClock>>,
    /// Whether RTSP negotiated the 16-byte capture-timing video frame header extension.
    capture_timing: AtomicBool,
    /// Clock-synced end-to-end capture-to-display latency tracker (0x5537 and 0x5510/0x5511).
    capture_latency: Mutex<CaptureLatencyState>,
    /// The session's video gauges, for the decoder's own calls: MediaCodec's submit runs on the
    /// receive thread under the receiver's lock, so it must not take `session` (another thread
    /// may hold it while it waits for that lock). Never held across another lock.
    video_gauges: RwLock<Option<VideoGauges>>,
    /// Lock-free audio backlog gauge, mirrored with `video_gauges` so per-packet queries skip `session`.
    audio_gauges: RwLock<Option<AudioGauges>>,
    /// The control message types the host announced, set by the handshake before the video
    /// renderer starts. The session is stored only after every stage ran, and the renderer's
    /// `start` already asks what the host supports (to run the clock sync for the timing CSV).
    host_messages: Mutex<Vec<u16>>,
    /// Whether `host_messages` has the phase lock report (0x5530), kept with it so the per-frame
    /// report skips the locks when the host does not take it.
    phase_lock_supported: AtomicBool,
    /// The packed 4:4:4 modes the host's DESCRIBE offered, -1 until the handshake has them.
    /// Set with `host_messages`, so the video setup can read it before the session is stored.
    host_packed444_modes: AtomicI32,
    /// The Dolby codecs the host would send for this stream's channels, 0 until the handshake.
    host_dolby: AtomicI32,
    /// The HDR format this stream's ANNOUNCE asked for, 0 until the handshake has it.
    announced_hdr_format: AtomicI32,
    /// The path the packet size was picked for, from the preflight to the start that follows it.
    jumbo_path: Mutex<Option<JumboPath>>,
    /// The launch in progress, from the app's first request to its first frame.
    launch: Mutex<Arc<Timeline>>,
    /// Clipboard sync (0x5508) from `clipboardSyncStart` until the stream stops. Locked before
    /// `session` when both are.
    clipboard: Mutex<Option<ClipboardSync>>,
}

static ENGINE: LazyLock<Engine> = LazyLock::new(|| Engine {
    session: Mutex::new(None),
    input: RwLock::new(None),
    sessions: AtomicU64::new(0),
    active_session_id: AtomicU64::new(0),
    stop_generation: AtomicU64::new(0),
    start_sequence: AtomicU64::new(0),
    publish: Mutex::new(()),
    interrupt: Mutex::new(Interrupt::default()),
    phase_lock: Mutex::new(PhaseLockState {
        reports: PhaseLockReports::default(),
        reported: false,
    }),
    phase_lock_lead_us: AtomicI32::new(i32::MIN),
    microphone: Mutex::new(None),
    microphone_state: AtomicI32::new(MIC_STATE_OFF),
    present_clock: Mutex::new(None),
    capture_timing: AtomicBool::new(false),
    capture_latency: Mutex::new(CaptureLatencyState {
        clock: CaptureClockTracker::new(),
        tracker: CaptureLatencyTracker::new(),
        rtp_anchor: None,
        recent_captures: VecDeque::new(),
        last_clock_sync_probe_us: 0,
    }),
    video_gauges: RwLock::new(None),
    audio_gauges: RwLock::new(None),
    host_messages: Mutex::new(Vec::new()),
    phase_lock_supported: AtomicBool::new(false),
    host_packed444_modes: AtomicI32::new(-1),
    host_dolby: AtomicI32::new(0),
    announced_hdr_format: AtomicI32::new(0),
    jumbo_path: Mutex::new(None),
    launch: Mutex::default(),
    clipboard: Mutex::new(None),
});

/// The player's "Gyro button", for the next stream.
static GYRO_BUTTON: Mutex<GyroButton> = Mutex::new(GyroButton::Always);

pub fn set_gyro_button(key: &str) {
    *lock(&GYRO_BUTTON) = GyroButton::from_key(key);
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn now_ms() -> u64 {
    platform::monotonic_us() / 1000
}

/// A launch begins: its steps go to one line when its first frame is decoded.
pub fn begin_launch() {
    *lock(&ENGINE.launch) = Arc::default();
}

/// The launch in progress.
pub fn launch() -> Arc<Timeline> {
    lock(&ENGINE.launch).clone()
}

/// Keeps the path the next stream's packet size was picked for.
pub fn set_jumbo_path(path: Option<JumboPath>) {
    *lock(&ENGINE.jumbo_path) = path;
}

/// Hands that path to the stream which starts now.
pub fn take_jumbo_path() -> Option<JumboPath> {
    lock(&ENGINE.jumbo_path).take()
}

/// Runs `f` on the running session, or returns `default` without one.
pub fn with_session<R>(default: R, f: impl FnOnce(&Session) -> R) -> R {
    let guard = lock(&ENGINE.session);
    match guard.as_ref() {
        Some((_, session)) => f(session),
        None => default,
    }
}

/// Runs `f` on the running session's input queue under a shared read lock without taking
/// `ENGINE.session`, or returns `default` without an active stream.
pub fn with_input<R>(default: R, f: impl FnOnce(&mut nightjar_core::input::InputQueue) -> R) -> R {
    let guard = ENGINE.input.read().unwrap_or_else(|p| p.into_inner());
    match guard.as_ref() {
        Some((_, handle)) => handle.input(f),
        None => default,
    }
}

/// The running session's id, unique in this process, or None without one.
pub fn session_id() -> Option<u64> {
    let id = ENGINE.active_session_id.load(Ordering::Acquire);
    (id != 0).then_some(id)
}

/// Sends a control message; false when it was not sent (no stream, not announced, invalid).
pub fn send(message: ClientMessage) -> bool {
    with_session(false, |s| s.send(message).is_ok())
}

/// The default network changed (`RustBridge.networkChanged`): what it means for the stream.
/// Carries on without a stream: nothing to reconnect.
pub fn network_changed(metered: bool) -> NetworkChange {
    with_session(NetworkChange::CarriesOn, |s| {
        s.network_changed(NetworkHint { metered })
    })
}

/// What `MoonBridge.startConnection` passes, minus what only the former C engine used.
pub struct StartParams {
    pub host: HostInfo,
    pub config: SessionConfig,
    /// PyroWave records go to the decoder while the frame arrives (`Video::wants_early_chunks`).
    pub early_records: bool,
    /// "Video data straight to the decoder": MediaCodec frames go to Java in place
    /// ([`crate::renderers::Video`]), unless `debug.nightjar.codec_direct` says otherwise.
    pub codec_direct: bool,
    /// The host takes controller identities and the C button (`ControllerIdentityVersion`).
    pub controller_identity: bool,
    /// The host takes pen barrel roll (`PenBarrelRollVersion`, serverinfo).
    /// The queue sends a roll only when the DESCRIBE offer agrees too
    /// (`outcome.host_pen_barrel_roll`), as on desktop.
    pub pen_barrel_roll: bool,
}

/// Builds the stream as `callbacks.c` fills STREAM_CONFIGURATION.
#[allow(clippy::too_many_arguments)]
pub fn stream_config(
    width: i32,
    height: i32,
    fps: i32,
    bitrate_kbps: i32,
    packet_size: i32,
    audio_configuration: i32,
    supported_video_formats: i32,
    client_refresh_rate_x100: i32,
    key: [u8; 16],
    iv: [u8; 16],
    video_capabilities: i32,
    color_space: i32,
    color_range: i32,
) -> StreamConfig {
    StreamConfig {
        width,
        height,
        fps,
        bitrate_kbps,
        packet_size,
        audio: extras::audio_configuration_from_int(audio_configuration)
            .unwrap_or(sdp::AudioConfiguration::STEREO),
        supported_video_formats: supported_video_formats as u32,
        client_refresh_rate_x100,
        color_space,
        color_range,
        encryption_flags: if extras::has_fast_aes() {
            sdp::ENCFLG_ALL
        } else {
            sdp::ENCFLG_AUDIO
        },
        remote_input_aes_key: key,
        remote_input_aes_iv: iv,
        video_capabilities: video_capabilities as u32,
        audio_capabilities: sdp::CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION,
        ..Default::default()
    }
}

/// `LiStartConnection`: blocks until the stream runs (0) or a stage failed (its code).
pub fn start(bridge: Arc<Bridge>, params: StartParams) -> i32 {
    // Mark this start before stopping, so a previous failed start cannot clear Frame Warp
    // after this one begins.
    let start_sequence = ENGINE.start_sequence.fetch_add(1, Ordering::SeqCst) + 1;
    // A stream still stored here was never stopped; stop it first like a new C start would
    // find a stopped core.
    stop();
    // Captured after that stop: any stop from here on bumps the generation, and the
    // publish below refuses (and stops the just-started session) when it moved.
    let start_generation = ENGINE.stop_generation.load(Ordering::SeqCst);
    lock(&ENGINE.phase_lock).clear_all();
    ENGINE.phase_lock_lead_us.store(i32::MIN, Ordering::SeqCst);
    *lock(&ENGINE.microphone) = None;
    ENGINE
        .microphone_state
        .store(MIC_STATE_OFF, Ordering::SeqCst);
    let interrupt = Interrupt::default();
    *lock(&ENGINE.interrupt) = interrupt.clone();
    set_host_messages(&[]);
    ENGINE.host_packed444_modes.store(-1, Ordering::SeqCst);
    ENGINE.host_dolby.store(0, Ordering::SeqCst);
    ENGINE.announced_hdr_format.store(0, Ordering::SeqCst);
    ENGINE.capture_timing.store(false, Ordering::SeqCst);
    lock(&ENGINE.capture_latency).reset();
    *lock(&ENGINE.clipboard) = None;
    // Before the session starts: the renderers ask for it as the video starts.
    crate::frame_warp::begin(params.config.frame_warp.clone());
    let rate_x100 = params.config.stream.client_refresh_rate_x100;
    let lead_us = if rate_x100 > 0 {
        (50_000_000u64 / rate_x100 as u64).min(8_000)
    } else if params.config.stream.fps > 0 {
        (500_000u64 / params.config.stream.fps as u64).min(8_000)
    } else {
        0
    };
    crate::frame_warp::set_scanout_lead_us(lead_us);

    let microphone_requested = params.config.stream.microphone;
    let controller_identity = params.controller_identity;
    let pen_barrel_roll = params.pen_barrel_roll;
    let audio_passthrough = params.config.stream.audio_passthrough;
    // Bound right after the session starts, so per-packet audio reads take the session's
    // lock-free gauge instead of `ENGINE.audio_gauges`.
    let audio_gauges_slot = Arc::new(OnceLock::new());
    let id = ENGINE.sessions.fetch_add(1, Ordering::SeqCst) + 1;
    let events = Arc::new(Events::new(Arc::clone(&bridge), id));
    platform::info(&format!(
        "Starting a stream with the Rust engine: {}x{}@{} formats=0x{:x} input_only={}",
        params.config.stream.width,
        params.config.stream.height,
        params.config.stream.fps,
        params.config.stream.supported_video_formats,
        params.config.input_only
    ));
    let session = match Session::start(
        &params.host,
        params.config,
        Box::new(Video::new(
            Arc::clone(&bridge),
            params.early_records,
            params.codec_direct,
        )),
        Box::new(Audio::new(
            Arc::clone(&bridge),
            audio_passthrough,
            Arc::clone(&audio_gauges_slot),
        )),
        events.clone(),
        &interrupt,
    ) {
        Ok(session) => session,
        Err(error) => {
            platform::error(&format!("Stream start failed: {error}"));
            {
                let _publish = lock(&ENGINE.publish);
                if ENGINE.start_sequence.load(Ordering::SeqCst) == start_sequence {
                    set_host_messages(&[]);
                    crate::frame_warp::end();
                }
            }
            bridge.with_env(|env| {
                let message = env.new_string(format!("Stream start failed: {error}"))?;
                bridge.void(
                    env,
                    bridge.m.display_message,
                    &[crate::bridge::object(message.as_ref())],
                );
                Ok(())
            });
            return if error.code != 0 { error.code } else { -1 };
        }
    };

    let gauges = session.audio_gauges();
    let _ = audio_gauges_slot.set(gauges.clone());
    let outcome = session.outcome();
    let query_quick_suspend = should_query_quick_suspend(&outcome.host_control_messages);
    platform::info(&format!(
        "Stream negotiated: format=0x{:x} {}x{} packet={} encryption=0x{:x} wifi_keepawake_ms={} control messages {:x?}",
        outcome.negotiated_video_format,
        outcome.config.width,
        outcome.config.height,
        outcome.config.packet_size,
        outcome.encryption_enabled,
        outcome.wifi_keepawake_ms,
        outcome.host_control_messages
    ));
    let (microphone, microphone_state) = match outcome.microphone {
        _ if !microphone_requested => (None, MIC_STATE_OFF),
        MicrophoneState::Off => (None, MIC_STATE_OFF),
        MicrophoneState::NotOffered => (None, MIC_STATE_NOT_OFFERED),
        MicrophoneState::Unavailable => (None, MIC_STATE_UNAVAILABLE),
        MicrophoneState::On if session.microphone_available() => {
            match opus::Encoder::new_microphone() {
                Ok(encoder) => (
                    Some(Microphone {
                        encoder,
                        last_frame: None,
                        sent: 0,
                        errors: 0,
                    }),
                    MIC_STATE_READY,
                ),
                Err(code) => {
                    platform::error(&format!("Microphone: Opus encoder creation failed: {code}"));
                    (None, MIC_STATE_UNAVAILABLE)
                }
            }
        }
        MicrophoneState::On => (None, MIC_STATE_UNAVAILABLE),
    };
    // Before the session is published: no controller arrives before the queue knows.
    session.input(|q| {
        q.set_controller_identity(controller_identity);
        q.set_gyro_button(*lock(&GYRO_BUTTON));
    });
    // Both gates, as on desktop: serverinfo's `PenBarrelRollVersion` (passed
    // in `StartParams`) and the DESCRIBE host capability from the handshake.
    // Android pens carry no roll axis today (`jni_input` sends
    // `ROLL_UNKNOWN`), so this wires the capability without sending rolls.
    session.input(|q| q.set_pen_barrel_roll(pen_barrel_roll && outcome.host_pen_barrel_roll));
    let input_handle = session.input_handle();
    let video_gauges = session.video_gauges();
    // One publish, under the lock `stop` clears under: `stop` either lands wholly before
    // this (the generation moved, and the just-started session is stopped here instead
    // of being orphaned live) or wholly after it (and takes this session out itself).
    let replaced = {
        let publish = lock(&ENGINE.publish);
        if ENGINE.stop_generation.load(Ordering::SeqCst) != start_generation {
            if ENGINE.start_sequence.load(Ordering::SeqCst) == start_sequence {
                crate::frame_warp::end();
            }
            drop(publish);
            platform::warn(
                "Stream start finished after stop landed; stopping the just-started \
                 session instead of publishing it",
            );
            session.stop_checked();
            return -1;
        }
        let microphone_ready = microphone.is_some();
        *lock(&ENGINE.microphone) = microphone;
        ENGINE
            .microphone_state
            .store(microphone_state, Ordering::SeqCst);
        if microphone_ready {
            platform::info("Microphone: ready (encrypted)");
        }
        *ENGINE
            .video_gauges
            .write()
            .unwrap_or_else(|p| p.into_inner()) = video_gauges;
        *ENGINE
            .audio_gauges
            .write()
            .unwrap_or_else(|p| p.into_inner()) = Some(gauges);
        *ENGINE.input.write().unwrap_or_else(|p| p.into_inner()) = Some((id, input_handle));
        let replaced = lock(&ENGINE.session).replace((id, session));
        ENGINE.active_session_id.store(id, Ordering::SeqCst);
        replaced
    };
    if let Some((old_id, old_session)) = replaced {
        crate::usb::end(old_id);
        old_session.stop_checked();
    }
    crate::usb::join(id);
    crate::frame_warp::after_start();
    if events.started.load(Ordering::SeqCst) {
        bridge.post(bridge.m.connection_started, &[]);
    }
    if query_quick_suspend && !send(extras::quick_suspend_query()) {
        platform::warn("Quick Suspend: initial state query could not be sent");
    }
    events.publish_and_flush_termination();
    0
}

/// Whether the host announced Quick Suspend (`0x554B`), so Android should send an initial
/// `Op::QueryState` to learn the state and subscribe to pushed changes.
fn should_query_quick_suspend(messages: &[u16]) -> bool {
    messages.contains(&rubylight_protocol::quick_suspend::QUICK_SUSPEND_MESSAGE_TYPE)
}

/// Whether `session_id` is still the active stream stored in `ENGINE.session`.
pub(crate) fn is_current_session(session_id: u64) -> bool {
    session_id != 0 && ENGINE.active_session_id.load(Ordering::SeqCst) == session_id
}

/// `LiStopConnection`.
pub fn stop() {
    // Bumped before the publish lock: a start holding it publishes first and this stop
    // then takes that session out; a start that reaches it afterwards sees the moved
    // generation and stops its own session instead of publishing.
    ENGINE.stop_generation.fetch_add(1, Ordering::SeqCst);
    let session = {
        let _publish = lock(&ENGINE.publish);
        ENGINE.active_session_id.store(0, Ordering::SeqCst);
        *ENGINE.input.write().unwrap_or_else(|p| p.into_inner()) = None;
        lock(&ENGINE.session).take()
    };
    *ENGINE
        .video_gauges
        .write()
        .unwrap_or_else(|p| p.into_inner()) = None;
    *ENGINE
        .audio_gauges
        .write()
        .unwrap_or_else(|p| p.into_inner()) = None;
    *lock(&ENGINE.clipboard) = None;
    set_host_messages(&[]);
    crate::frame_warp::end();
    reset_phase_lock();
    ENGINE.host_packed444_modes.store(-1, Ordering::SeqCst);
    ENGINE.host_dolby.store(0, Ordering::SeqCst);
    ENGINE.announced_hdr_format.store(0, Ordering::SeqCst);
    ENGINE.capture_timing.store(false, Ordering::SeqCst);
    lock(&ENGINE.capture_latency).reset();
    if let Some(microphone) = lock(&ENGINE.microphone).take() {
        platform::info(&format!(
            "Microphone: stopped after {} packets sent ({} errors)",
            microphone.sent, microphone.errors
        ));
    }
    ENGINE
        .microphone_state
        .store(MIC_STATE_OFF, Ordering::SeqCst);
    // Detaches what is attached here; the host detaches its side as the stream ends.
    if let Some((id, session)) = session {
        crate::usb::end(id);
        session.stop_checked();
        platform::info("Stream stopped");
    }
}

/// `LiInterruptConnection`.
pub fn interrupt() {
    lock(&ENGINE.interrupt).interrupt();
}

/// Records the control messages the host announced (`Listener::host_control_messages`).
pub fn set_host_messages(messages: &[u16]) {
    let mut kept = lock(&ENGINE.host_messages);
    *kept = messages.to_vec();
    ENGINE.phase_lock_supported.store(
        kept.contains(&rubylight_protocol::phase_lock::REPORT_MESSAGE_TYPE),
        Ordering::SeqCst,
    );
}

/// The listener's side of [`host_packed444_modes`]: like [`announce_host_messages`], nothing is
/// kept once the start was interrupted.
pub fn announce_host_packed444_modes(modes: u8) {
    if lock(&ENGINE.interrupt).is_interrupted() {
        return;
    }
    ENGINE
        .host_packed444_modes
        .store(i32::from(modes), Ordering::SeqCst);
}

/// `MoonBridge.getHostPacked444Modes`: what this stream's DESCRIBE offered, -1 before it.
pub fn host_packed444_modes() -> i32 {
    ENGINE.host_packed444_modes.load(Ordering::SeqCst)
}

/// The listener's side of [`host_dolby`], kept like [`announce_host_packed444_modes`].
pub fn announce_host_dolby(codecs: u8) {
    if lock(&ENGINE.interrupt).is_interrupted() {
        return;
    }
    ENGINE.host_dolby.store(i32::from(codecs), Ordering::SeqCst);
}

/// `MoonBridge.getHostDolby`: the `audio_ext::CODEC_AC3` and `CODEC_EAC3` bits on offer.
pub fn host_dolby() -> i32 {
    ENGINE.host_dolby.load(Ordering::SeqCst)
}

/// The listener's side of [`announced_hdr_format`], kept like [`announce_host_packed444_modes`].
pub fn announce_hdr_format(format: u8) {
    if lock(&ENGINE.interrupt).is_interrupted() {
        return;
    }
    ENGINE
        .announced_hdr_format
        .store(i32::from(format), Ordering::SeqCst);
}

/// `MoonBridge.getAnnouncedHdrFormat`: the HDR format this stream's ANNOUNCE asked for, 0 for
/// stock HDR and before the ANNOUNCE.
pub fn announced_hdr_format() -> i32 {
    ENGINE.announced_hdr_format.load(Ordering::SeqCst)
}

/// The listener's side of [`set_host_messages`]: ignores the announcement once the start was
/// interrupted, so a `stop()` during the RTSP handshake cannot leave messages behind for the
/// next stream's renderers.
pub fn announce_host_messages(messages: &[u16]) {
    if lock(&ENGINE.interrupt).is_interrupted() {
        return;
    }
    set_host_messages(messages);
}

/// Whether the host announced `message_type`, from the end of the RTSP handshake until the
/// stream stops, so also while the renderers start.
pub fn host_supports(message_type: u16) -> bool {
    lock(&ENGINE.host_messages).contains(&message_type)
}

pub fn report_frame_slack(slack_ns: i64, period_ns: i64) -> bool {
    if !ENGINE.phase_lock_supported.load(Ordering::SeqCst) {
        return false;
    }
    let mut state = lock(&ENGINE.phase_lock);
    let ready = state.reports.push(slack_ns, period_ns, now_ms());
    let lead = state.reports.lead_us();
    if ready || lead == i32::MIN {
        ENGINE.phase_lock_lead_us.store(lead, Ordering::SeqCst);
    }
    ready
}

pub fn reset_phase_lock() {
    lock(&ENGINE.phase_lock).reset();
    ENGINE.phase_lock_lead_us.store(i32::MIN, Ordering::SeqCst);
}

pub fn release_phase_lock() {
    let mut state = lock(&ENGINE.phase_lock);
    ENGINE.phase_lock_lead_us.store(i32::MIN, Ordering::SeqCst);
    let supported = ENGINE.phase_lock_supported.load(Ordering::SeqCst);
    state.release_with(supported, send);
}

pub fn flush_phase_lock_report() {
    let mut state = lock(&ENGINE.phase_lock);
    state.flush_with(now_ms(), send);
}

pub fn phase_lock_lead_us() -> i32 {
    ENGINE.phase_lock_lead_us.load(Ordering::SeqCst)
}

pub fn microphone_state() -> i32 {
    ENGINE.microphone_state.load(Ordering::SeqCst)
}

/// Encodes one frame of 48 kHz mono PCM and sends it; the Opus length, or negative.
pub fn send_microphone(pcm: &[i16]) -> i32 {
    if !extras::valid_microphone_frame(pcm.len()) {
        return -1;
    }
    let mut guard = lock(&ENGINE.microphone);
    let Some(mic) = guard.as_mut() else {
        return -1;
    };
    let now = Instant::now();
    if mic
        .last_frame
        .is_some_and(|last| now - last > Duration::from_millis(extras::MIC_RESET_GAP_MS))
    {
        mic.encoder.reset();
    }
    mic.last_frame = Some(now);
    let mut opus = [0u8; nightjar_core::input::microphone::MAX_PACKET_BYTES];
    let length = mic.encoder.encode(pcm, &mut opus);
    if length <= 0 {
        mic.errors += 1;
        return if length < 0 { length } else { -1 };
    }
    match with_session(None, |s| Some(s.send_microphone(&opus[..length as usize]))) {
        Some(Ok(())) => {
            if mic.sent == 0 {
                platform::info(&format!(
                    "Microphone: first packet sent ({length} bytes of Opus)"
                ));
            }
            mic.sent += 1;
            length
        }
        Some(Err(e)) => {
            // The first failure and then every 500th, so a dead route cannot flood the log.
            if mic.errors % 500 == 0 {
                platform::warn(&format!("Microphone: send failed: {e}"));
            }
            mic.errors += 1;
            -e.raw_os_error().unwrap_or(1).abs()
        }
        None => -1,
    }
}

/// `adaptive`: the display refreshes when a frame comes (adaptive refresh rate), so a frame much
/// later than the typical one is shown when ready instead of every frame waiting for it
/// ([`Settings::adaptive`]); on a fixed vsync grid the percentile rule stays as it is.
pub fn present_clock_start(min_interval_us: i32, adaptive: bool) {
    let min_interval_us = i64::from(min_interval_us.max(0));
    let settings = if adaptive {
        Settings::adaptive(min_interval_us)
    } else {
        Settings {
            min_interval_us,
            ..Settings::default()
        }
    };
    *lock(&ENGINE.present_clock) = Some(PresentClock::new(settings));
}

pub fn present_clock_stop() {
    *lock(&ENGINE.present_clock) = None;
}

pub fn present_clock_reset() {
    if let Some(clock) = lock(&ENGINE.present_clock).as_mut() {
        clock.reset();
    }
}

/// Frames still waiting in the decode queue. One that stays non-empty means the frame being
/// scheduled is late by the decoder's backlog, so it is shown at once and its lateness is not
/// learnt (`PresentClock::schedule_queued`, nightjar#80).
pub fn decode_queue_len() -> usize {
    video_gauges(0, |g| g.decode_queue_len())
}

/// Milliseconds of audio queued for the renderer, read without taking `ENGINE.session`.
pub fn pending_audio_ms() -> u32 {
    ENGINE
        .audio_gauges
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .map_or(0, |g| g.pending_audio_ms())
}

/// Frames dropped over a full decode queue since the stream started (`VideoStats::decoder_drops`);
/// 0 without a session. Safe from inside the decoder's submit: it never takes the session.
pub fn decoder_drops() -> u64 {
    video_gauges(0, |g| g.decoder_drops())
}

fn video_gauges<R>(default: R, f: impl FnOnce(&VideoGauges) -> R) -> R {
    ENGINE
        .video_gauges
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .map_or(default, f)
}

pub fn present_clock_schedule(rtp: u32, ready_us: u64) -> Option<Schedule> {
    let queued = decode_queue_len();
    lock(&ENGINE.present_clock)
        .as_mut()
        .map(|clock| clock.schedule_queued(rtp, ready_us, queued))
}

/// As [`present_clock_schedule`], onto a vsync grid.
pub fn present_clock_schedule_on_grid(rtp: u32, ready_us: u64, grid: Grid) -> Option<GridSchedule> {
    let queued = decode_queue_len();
    lock(&ENGINE.present_clock)
        .as_mut()
        .map(|clock| clock.schedule_on_grid_queued(rtp, ready_us, grid, queued))
}

/// Notes a frame for the content rate.
pub fn present_clock_observe(rtp: u32) {
    if let Some(clock) = lock(&ENGINE.present_clock).as_mut() {
        clock.observe(rtp);
    }
}

/// The content rate in millihertz, 0 until it held steady for two seconds or without a clock.
pub fn present_clock_content_rate() -> u32 {
    lock(&ENGINE.present_clock)
        .as_ref()
        .and_then(|c| c.content_rate_mhz())
        .unwrap_or(0)
}

/// Frames scheduled, frames late, clock sync round trip (-1 without).
pub fn present_clock_stats() -> Option<(u64, u64, i64)> {
    lock(&ENGINE.present_clock).as_ref().map(|clock| {
        (
            clock.frames,
            clock.late_frames,
            clock.offset.rtt_us().unwrap_or(-1),
        )
    })
}

/// The offset from the host's clock to CLOCK_MONOTONIC (`client = host + offset`, us) at
/// `now_us` and the round trip (us) of its exchange; `None` before the first exchange.
pub fn present_clock_offset(now_us: u64) -> Option<(i64, i64)> {
    let guard = lock(&ENGINE.present_clock);
    let clock = guard.as_ref()?;
    Some((
        clock.offset.offset_at(now_us as i64)?,
        clock.offset.rtt_us()?,
    ))
}

/// `RustBridge.clipboardSyncStart`: starts clipboard sync with a host that offered it. The
/// clipboard here as it is (`current`, None when it could not be read) stays here; the hello
/// starts the host's copies.
pub fn clipboard_sync_start(current: Option<String>) -> i32 {
    clipboard_sync_start_with_images(current, false)
}

/// Starts clipboard sync with optional live bidirectional PNG image support.
pub fn clipboard_sync_start_with_images(current: Option<String>, images: bool) -> i32 {
    if !host_supports(CLIPBOARD_SYNC_MESSAGE_TYPE) {
        *lock(&ENGINE.clipboard) = None;
        return CLIPBOARD_SYNC_NOT_OFFERED;
    }
    let mut sync = ClipboardSync::new(images);
    sync.baseline(
        current
            .filter(|text| !text.is_empty())
            .map(ClipboardItem::Text),
    );
    let hello = sync.hello();
    let mut clipboard = lock(&ENGINE.clipboard);
    // Stored before the hello goes, so the host's first copy finds it.
    *clipboard = Some(sync);
    if send(hello) {
        platform::info("Clipboard sync: on");
        CLIPBOARD_SYNC_ON
    } else {
        *clipboard = None;
        platform::error("Clipboard sync: the hello could not be sent");
        CLIPBOARD_SYNC_FAILED
    }
}

/// `RustBridge.clipboardSyncLocal`: text copied here, sent unless the sync knows it.
pub fn clipboard_sync_local(text: String) -> i32 {
    clipboard_sync_local_item(ClipboardItem::Text(text))
}

/// Sends a small inline PNG image copied locally on Android (`KIND_PNG`).
pub fn clipboard_sync_local_png(png: Vec<u8>) -> i32 {
    clipboard_sync_local_item(ClipboardItem::Png(png))
}

/// Sends an out-of-band uploaded clipboard blob reference (`KIND_REF`).
pub fn clipboard_sync_local_blob_ref(id: String, mime: String, size: u64) -> i32 {
    let reference = rubylight_protocol::clipboard_sync::BlobRef { id, mime, size };
    clipboard_sync_local_item(ClipboardItem::BlobRef {
        reference,
        compound_text: None,
    })
}

fn clipboard_sync_local_item(item: ClipboardItem) -> i32 {
    let mut clipboard = lock(&ENGINE.clipboard);
    let Some(sync) = clipboard.as_mut() else {
        return CLIPBOARD_COPY_FAILED;
    };
    match sync.prepare_local(item, Instant::now()) {
        PreparedLocal::Send(pending) => {
            if send(pending.message().clone()) {
                sync.confirm_local(&pending);
                CLIPBOARD_COPY_SENT
            } else {
                platform::warn("Clipboard sync: a copy could not be sent");
                CLIPBOARD_COPY_FAILED
            }
        }
        PreparedLocal::Skip => CLIPBOARD_COPY_SKIPPED,
        PreparedLocal::TooLarge(bytes) => {
            platform::warn(&format!(
                "Clipboard sync: a copy of {bytes} bytes is too large to send"
            ));
            CLIPBOARD_COPY_TOO_LARGE
        }
    }
}

/// Records an inbound image/content hash so Android's `OnPrimaryClipChangedListener` does not
/// echo a host-originated copy back.
pub fn clipboard_sync_record_hash(hash: u64) {
    if let Some(sync) = lock(&ENGINE.clipboard).as_mut() {
        sync.record_content_hash(hash, Instant::now());
    }
}

/// Whether `hash` was recently received from the host within the echo-suppression window.
pub fn clipboard_sync_is_recent_hash(hash: u64) -> bool {
    lock(&ENGINE.clipboard)
        .as_mut()
        .is_some_and(|sync| sync.is_recent_hash(hash, Instant::now()))
}

/// A clipboard frame from the host, through the sync's rules; None while the sync is off.
pub fn clipboard_sync_received(frame: Frame) -> Option<Received> {
    lock(&ENGINE.clipboard)
        .as_mut()
        .map(|sync| sync.received(frame, Instant::now()))
}

/// A clock sync reply from the control thread (`BridgeClClockSync`).
pub fn clock_sync(reply: &ClockSyncReply, received_us: u64) {
    if let Some(clock) = lock(&ENGINE.present_clock).as_mut() {
        clock.offset.add(reply, received_us);
    }
    lock(&ENGINE.capture_latency)
        .clock
        .accept_clock_sync_reply(reply, received_us);
}

/// Records whether RTSP negotiated the capture-timing video header extension and resets per-stream
/// capture latency state.
pub fn set_capture_timing(enabled: bool) {
    ENGINE.capture_timing.store(enabled, Ordering::SeqCst);
    lock(&ENGINE.capture_latency).reset();
}

/// A Vibepollo / Rubylight capture-clock reply (`0x5511`) from the control thread.
pub fn capture_clock_reply(reply: &CaptureClockReply, received_us: u64) {
    lock(&ENGINE.capture_latency)
        .clock
        .accept_capture_reply(reply, received_us);
}

/// Records the host capture-start timestamp (or 90 kHz RTP fallback) for `frame_number` when a
/// video frame is handed to the decoder. Never takes `ENGINE.session`.
pub fn record_frame_capture_host_us(
    frame_number: u32,
    rtp_timestamp: u32,
    capture_start_host_us: u64,
) {
    let mut state = lock(&ENGINE.capture_latency);
    let host_us = if capture_start_host_us != 0 {
        capture_start_host_us
    } else {
        state.rtp_to_host_us(rtp_timestamp)
    };
    if host_us == 0 {
        return;
    }
    if state.recent_captures.len() >= 64 {
        state.recent_captures.pop_front();
    }
    state.recent_captures.push_back((frame_number, host_us));
}

/// Sends a clock-sync (`0x5537`) or capture-clock (`0x5510`) probe if one is due.
pub fn tick_capture_clock_probe() -> bool {
    let now_us = platform::monotonic_us();
    let supports_clock_sync = host_supports(rubylight_protocol::control::CLOCK_SYNC_MESSAGE_TYPE);
    if supports_clock_sync {
        let should_send = {
            let mut state = lock(&ENGINE.capture_latency);
            if now_us.saturating_sub(state.last_clock_sync_probe_us) >= 250_000 {
                state.last_clock_sync_probe_us = now_us;
                true
            } else {
                false
            }
        };
        if should_send {
            return with_session(false, |s| s.send_clock_sync_probe(now_us).is_ok());
        }
        return false;
    }
    if !ENGINE.capture_timing.load(Ordering::Acquire) {
        return false;
    }
    let should_send = lock(&ENGINE.capture_latency).clock.begin_probe(now_us);
    if should_send {
        return with_session(false, |s| s.send_capture_clock_probe(now_us).is_ok());
    }
    false
}

/// Records a frame submitted for presentation at `submit_us` (`CLOCK_MONOTONIC` microseconds).
pub fn capture_latency_record_submit(frame_number: u32, submit_us: u64) {
    let now_us = platform::monotonic_us();
    let mut state = lock(&ENGINE.capture_latency);
    let Some(host_capture_us) = state
        .recent_captures
        .iter()
        .rev()
        .find(|&&(num, _)| num == frame_number)
        .map(|&(_, ts)| ts)
    else {
        return;
    };
    let Some(estimate) = state.clock.estimate(now_us, host_capture_us) else {
        return;
    };
    state.tracker.record_submit(
        Some(u64::from(frame_number)),
        submit_us,
        host_capture_us,
        estimate,
    );
}

/// Records display confirmation for `frame_number` at `display_us` (`CLOCK_MONOTONIC` microseconds).
pub fn capture_latency_record_display(frame_number: u32, display_us: u64) {
    lock(&ENGINE.capture_latency)
        .tracker
        .record_display(u64::from(frame_number), display_us, 0);
}

/// Returns current rolling 5-second capture-to-display latency stats if a fresh clock exists.
pub fn capture_latency_stats() -> Option<CaptureLatencyStats> {
    let now_us = platform::monotonic_us();
    let state = lock(&ENGINE.capture_latency);
    state
        .tracker
        .stats(now_us, state.clock.active_generation(now_us))
}

/// The tests that share the engine's global state (here and in `frame_warp`) run one at a time.
#[cfg(test)]
static ENGINE_TESTS: Mutex<()> = Mutex::new(());

#[cfg(test)]
pub(crate) fn tests_serial() -> MutexGuard<'static, ()> {
    lock(&ENGINE_TESTS)
}

#[cfg(test)]
mod tests;
