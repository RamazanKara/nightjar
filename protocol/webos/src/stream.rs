//! Starting a stream: the shared launch flow (`nightjar_core::connect::launch`) on a worker
//! thread, then [`Session::start`] with the TV's decoder and audio output. Stages, the end of the
//! stream and what the host asks of controllers reach the UI thread as [`Event`]s.

use std::cell::Cell;
use std::sync::atomic::Ordering;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use nightjar_core::connect::LocalLaunchFailure;
use nightjar_core::connect::join_wait::{StartWait, saying_a_wait};
use nightjar_core::connect::launch::{
    ConfirmChoice, ConfirmReplace, HostClientLaunch, LaunchFlowError, LaunchFlowOptions,
    LaunchOutcome, LaunchTarget, execute_launch_or_resume, is_retryable_http_error,
    name_new_player, resume_moved_to,
};
use nightjar_core::connect::request::LaunchVerb;
use nightjar_core::control::{ClientMessage, ConnectionStatus, ControlEvent};
use nightjar_core::http::native_api::session::GameTarget;
use nightjar_core::http::{Error as HttpError, HostClient, LaunchRequest, StreamMove};
use nightjar_core::route::{
    RouteChecks, RouteWaitOutcome, WaitWords, WaitingFor, stream_started, wait_for_route,
};
use nightjar_core::sdp::*;
use nightjar_core::session::{Interrupt, Listener, Location, Session, SessionConfig, Stage};
use nightjar_desktop_config::failure_text;
use nightjar_desktop_config::strings::{en, tr, trf};
use nightjar_policy::connect_text::{LaunchFailureKind, StageKey};
use nightjar_policy::continue_here::APP_GONE;
use nightjar_policy::controller::resolve_emulated_controller;
use nightjar_policy::http::{App, AppRole, Feature, PlayingOn, ServerInfo};
use nightjar_policy::recovery::{self, Backoff, OpenStreamRefusal};

use crate::app::{Event, send_event};
use crate::hosts::{Refusal, SelectedClient, request_text};
use crate::logf;
use crate::media::{self, MediaShared};
use crate::settings::{Codec, StreamOptions};
use crate::ten_bit;

mod pause;
pub use pause::PauseStart;

/// Serialises detached [`stop`] media teardowns against a subsequent [`start`], so a reconnecting
/// stream never calls `NDL_DirectMediaLoad` while the previous stream is still stopping/unloading.
#[derive(Default)]
struct StopGate {
    pending: Mutex<usize>,
    idle: Condvar,
}

struct StopGuard {
    gate: &'static StopGate,
}

impl Drop for StopGuard {
    fn drop(&mut self) {
        let mut pending = self.gate.pending.lock().unwrap_or_else(|p| p.into_inner());
        *pending = pending.saturating_sub(1);
        if *pending == 0 {
            self.gate.idle.notify_all();
        }
    }
}

impl StopGate {
    fn begin_stop(&'static self) -> StopGuard {
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        *pending += 1;
        StopGuard { gate: self }
    }

    fn wait_until_idle(&self, interrupt: &Interrupt) -> bool {
        self.when_idle(interrupt, None).is_some()
    }

    /// Waits until nobody holds the gate, at most `longest`, and holds it; `None` when interrupted.
    fn take_turn(&'static self, interrupt: &Interrupt, longest: Duration) -> Option<StopGuard> {
        let mut pending = self.when_idle(interrupt, Some(Instant::now() + longest))?;
        if *pending > 0 {
            logf!("the cancelled start before this one still waits for the PC; starting anyway");
        }
        *pending += 1;
        Some(StopGuard { gate: self })
    }

    /// The gate, still locked, with nobody holding it or once `until` passed; `None` when
    /// interrupted.
    fn when_idle(
        &self,
        interrupt: &Interrupt,
        until: Option<Instant>,
    ) -> Option<MutexGuard<'_, usize>> {
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        while *pending > 0 && until.is_none_or(|until| Instant::now() < until) {
            if interrupt.is_interrupted() {
                return None;
            }
            let (guard, _) = self
                .idle
                .wait_timeout(pending, Duration::from_millis(25))
                .unwrap_or_else(|p| p.into_inner());
            pending = guard;
        }
        (!interrupt.is_interrupted()).then_some(pending)
    }

    fn wait_until_idle_until(&self, deadline: Instant) -> bool {
        let mut pending = self.pending.lock().unwrap_or_else(|p| p.into_inner());
        while *pending > 0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let (guard, _) = self
                .idle
                .wait_timeout(pending, remaining)
                .unwrap_or_else(|p| p.into_inner());
            pending = guard;
        }
        true
    }
}

fn stop_gate() -> &'static StopGate {
    static GATE: OnceLock<StopGate> = OnceLock::new();
    GATE.get_or_init(StopGate::default)
}

fn connect_gate() -> &'static StopGate {
    static GATE: OnceLock<StopGate> = OnceLock::new();
    GATE.get_or_init(StopGate::default)
}

/// How long a start waits for the cancelled one before it. Closing a game has no time limit of its
/// own, so a PC that vanished meanwhile must not hold up every later start.
const TURN_LIMIT: Duration = Duration::from_secs(30);

/// Held by the one start that talks to the PC. A cancelled start can still wait for the PC's answer
/// to its launch; the next one must see what came of it, not send a second launch beside it.
fn start_turn() -> &'static StopGate {
    static GATE: OnceLock<StopGate> = OnceLock::new();
    GATE.get_or_init(StopGate::default)
}

/// Waits up to `timeout` for detached [`stop`] teardowns and in-flight [`start`] connect attempts
/// to finish before NDL and SDL tear down on process exit.
pub fn wait_for_stops(timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let connects_idle = connect_gate().wait_until_idle_until(deadline);
    let stops_idle = stop_gate().wait_until_idle_until(deadline);
    connects_idle && stops_idle
}

/// Whether no stream starts or stops, so that the decoder is free for the calibration page.
pub fn decoder_free() -> bool {
    [connect_gate(), stop_gate()]
        .iter()
        .all(|gate| *gate.pending.lock().unwrap_or_else(|p| p.into_inner()) == 0)
}

/// How this launch should treat a session already running on the PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaunchIntent {
    /// Join the already-running session (`StreamHereToo` / `StreamTooAfterFailedMove`).
    pub join_running: bool,
    /// Only resume an existing session; never launch or replace another game.
    pub resume_only: bool,
    /// User explicitly confirmed replacing the running game (`QuitAndLaunch` or `ConfirmReplace`).
    pub confirm_replace: bool,
    /// Move another device's active stream to this TV via `continue_here()` before resuming.
    pub continue_here: bool,
    /// The player picked a game: ask first when another device plays it (`PlayedElsewhere`).
    pub ask_first: bool,
    /// One of the PC's control tiles (Remote Monitor, Remote Input, Resume). It runs beside a game,
    /// so the way back into it starts it again; there is nothing to resume.
    pub control_tile: bool,
}

impl LaunchIntent {
    fn fresh_game(self) -> bool {
        !self.join_running
            && !self.resume_only
            && !self.confirm_replace
            && !self.continue_here
            && !self.control_tile
    }
}

/// What a stream needs to start.
pub struct Request {
    pub session_id: u64,
    pub uuid: String,
    pub address: String,
    pub http_port: u16,
    pub app: App,
    pub options: StreamOptions,
    /// Calibrated HDR luminance volume for this TV, sent on `/launch`/`/resume` and `DisplayCaps`.
    pub hdr_calibration: Option<nightjar_policy::hdr_calibration::HdrCalibrationVolume>,
    /// A conventional stream using the automatic target and permitting adjustments.
    pub auto_rate: bool,
    /// Settings directory and stable PC id, only for a fresh start with saved measurements enabled.
    pub measured: Option<(std::path::PathBuf, String)>,
    pub gamepad_mask: u16,
    pub intent: LaunchIntent,
    /// Only for a single explicit launch. Never carried by a reconnect.
    pub pause: Option<Box<PauseStart>>,
    /// The PC can name another device that took the game over (Continue here).
    pub names_other_device: bool,
    /// This start brings back a stream that dropped, within what is left of the retry budget.
    pub recovery: Option<Backoff>,
    /// Shared DualSense audio/haptics router for direct control-thread PCM delivery.
    pub dualsense_hub: Arc<crate::dualsense::audio::DualSenseHub>,
}

/// A decoder failure after the PC accepted the launch. Carry the actual bitrate across a retry,
/// including a measured starting rate or a rate chosen by the player during the stream.
pub struct FailedPicture {
    pub pc_uuid: String,
    pub game_uuid: String,
    pub bitrate_kbps: u32,
    pub bitrate_automatic: bool,
}

/// Only a missing game requires a fresh list. A video failure can retry the same game.
pub enum StartFailure {
    Other,
    AppMissing,
    Video(FailedPicture),
}

/// A running stream, owned by the UI thread.
pub struct Running {
    pub session_id: u64,
    /// The PC's answer for this exact launch. A guest has no target on a supporting host.
    game_target: Option<GameTarget>,
    targeted_quit: bool,
    /// The stream shows the PC's desktop: there is no game to quit.
    pub desktop: bool,
    pub session: Session,
    pub uuid: String,
    pub app_name: String,
    pub app_uuid: String,
    /// The actual game behind a Resume tile, from the PC's answer during connection.
    pub controller_game: (i32, String),
    /// What this session shows and sends: a remote monitor and an input-only one leave parts out.
    pub role: AppRole,
    /// The host assigned this co-op player a single place.
    pub controllers_only: bool,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: &'static str,
    /// What the player asked for and this stream goes without.
    pub notice: Option<String>,
    pub media: Arc<MediaShared>,
    /// The PC's HTTP client for requests during the stream (bitrate).
    pub client: HostClient,
    /// The PC changes the bitrate during a stream (`Feature::RuntimeBitrate`).
    pub runtime_bitrate: bool,
    pub bitrate_kbps: u32,
    /// The bitrate is Automatic's: neither the settings nor the player in the stream chose it.
    pub bitrate_automatic: bool,
    pub auto_rate: bool,
    pub network: nightjar_desktop_ui::network_types::Network,
    /// The commands the PC offers to run (`Feature::ServerCommands`), and whether it takes their
    /// index as one byte (Rubylight) or four.
    pub server_commands: Vec<String>,
    pub one_byte_commands: bool,
    /// What an automatic reconnect that brought this stream back left of the retry budget.
    pub recovery: Option<Backoff>,
    /// The game runs in another Steam account than this TV's, in the PC's words.
    pub steam_account_kept: Option<String>,
    /// What Nightjar Root does with the TV while this stream runs.
    pub rooted: crate::rooted::Stream,
    /// Last `ControllerAudioStatus` flags sent per controller slot and when they were sent.
    pub controller_audio_status: ([u8; 16], Instant),
}

/// The session's clock, which the retry budget outlives streams on.
pub fn now_ms() -> u64 {
    nightjar_core::session::now_us() / 1000
}

/// The retry budget for a stream that ended with `code`, or `None` when it stays ended: only a lost
/// connection of a stream that showed a picture comes back on its own. `earlier` is the budget its
/// last reconnect left, renewed once the stream ran long enough.
pub fn recovery_after(
    earlier: Option<&Backoff>,
    auto_reconnect: bool,
    code: i32,
    frames: u64,
    connected_ms: u64,
    now_ms: u64,
) -> Option<Backoff> {
    let video_started = recovery::video_started(frames > 0, earlier.is_some());
    if !auto_reconnect || !recovery::recovers_termination(code, video_started) {
        return None;
    }
    let mut backoff = earlier.cloned().unwrap_or_default();
    backoff.reset_after(connected_ms);
    backoff.begin(now_ms);
    backoff.allows_attempt(now_ms).then_some(backoff)
}

struct ReplacePolicy {
    allow: bool,
}

impl ConfirmReplace for ReplacePolicy {
    fn confirm_replace(&self, _terminate_only: bool) -> ConfirmChoice {
        if self.allow {
            ConfirmChoice::Confirmed
        } else {
            ConfirmChoice::Rejected
        }
    }
}

fn launch_flow_options(intent: LaunchIntent, hdr: bool) -> LaunchFlowOptions {
    LaunchFlowOptions {
        join_running: intent.join_running,
        resume_only: intent.resume_only,
        allow_idle_session_end: false,
        never_replace: !intent.confirm_replace,
        hdr,
    }
}

/// Ask for standard coupled 5.1 Opus (`4` streams / `2` coupled) when NDL will decode surround in
/// hardware, so packets pass straight through without software decode+re-encode on the TV CPU.
fn webos_standard_surround_opus(audio: AudioConfiguration) -> bool {
    audio.channel_count == 6
        && matches!(
            crate::ndl::Ndl::preferred_audio_mode(audio.channel_count),
            crate::ndl::AudioMode::Opus { channels: 6 }
        )
}

/// Video decoder capabilities advertised during RTSP ANNOUNCE on webOS.
///
/// On webOS 5+ (NDL v2), `NDL_DirectVideoPlay` pushes straight into a non-blocking GStreamer
/// appsrc queue, so `CAPABILITY_DIRECT_SUBMIT` removes the extra queue/wakeup hop per frame and
/// lets `receive_decode_priority` raise `VideoRecv` to the decode nice level (-8). Legacy NDL v1
/// (`legacy == true`) blocks in `play_video` while full and keeps its dedicated `VideoDec` thread
/// so `VideoRecv` stays free to drain small socket buffers.
///
/// A single HEVC reference reduces the number of pictures NDL holds at high frame rates.
/// H.264 and HEVC need a key frame after loss. Only AV1 can invalidate references.
fn webos_video_capabilities(legacy: bool) -> u32 {
    let direct = if legacy { 0 } else { CAPABILITY_DIRECT_SUBMIT };
    direct | CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1
}

/// Audio renderer capabilities on webOS: NDL v2 (`!legacy`) submits directly from `AudioRecv`;
/// legacy webOS 4 SDL audio keeps its queued `AudioDec` thread.
fn webos_audio_capabilities(legacy: bool) -> u32 {
    if legacy { 0 } else { CAPABILITY_DIRECT_SUBMIT }
}

fn wired_speed_log(mbps: i32) -> String {
    if mbps > 0 {
        format!("link {mbps} Mbps")
    } else {
        "wired speed unknown".into()
    }
}

/// Host pacing hints (`pyrowaveLinkMbps` and `clientWireless`) derived from the TV's active
/// network interface and the host's capabilities.
fn webos_link_hints(
    network: &nightjar_desktop_ui::network_types::Network,
    supports_wireless_hint: bool,
) -> (i32, bool) {
    let client_wireless = nightjar_core::connect::preflight::tells_host_wireless(
        true,
        supports_wireless_hint,
        network.wireless(),
    );
    let link_mbps = network.wired_link_mbps() as i32;
    (link_mbps, client_wireless)
}

enum ConnectError {
    Failed(String, StartFailure),
    /// Why it failed, and whether an automatic reconnect tries again.
    Message {
        text: String,
        retry: bool,
    },
    /// The PC still has the stream before this one. A reconnect tries again and names `why` when it
    /// gives up; a start the player made shows the PC's `refusal`.
    StillOpen {
        refusal: String,
        why: OpenStreamRefusal,
    },
    /// The game that would close is named when another device plays it.
    ConfirmReplace(Option<PlayingOn>, Option<Box<PauseStart>>),
    /// This other device plays the game now.
    Moved(String),
    /// Another device plays on the PC, or its press for the game failed: the interface knows
    /// whether it is the game that was picked.
    Played(Box<StreamMove>),
}

impl From<String> for ConnectError {
    fn from(text: String) -> Self {
        Self::Message { text, retry: false }
    }
}

impl From<Refusal> for ConnectError {
    fn from(Refusal { text, retry }: Refusal) -> Self {
        Self::Message { text, retry }
    }
}

/// Pause and play is a one-shot launch. A missing game can be picked again from
/// the refreshed list. Other failures must not offer an unguarded retry.
fn guarded_refusal(error: HttpError) -> ConnectError {
    if let HttpError::Status { code, message } = error
        && let (LaunchFailureKind::AppMissing, text) = failure_text::launch_refusal(code, &message)
    {
        return ConnectError::Failed(text, StartFailure::AppMissing);
    }
    pause::unavailable().into()
}

impl From<LaunchFlowError> for ConnectError {
    fn from(e: LaunchFlowError) -> Self {
        if let LaunchFlowError::HostStatus { code, message } = &e {
            let (kind, text) = failure_text::launch_refusal(*code, message);
            if kind == LaunchFailureKind::AppMissing {
                return Self::Failed(text, StartFailure::AppMissing);
            }
            if let Some(why) = recovery::open_stream_refusal(*code, message) {
                return Self::StillOpen { refusal: text, why };
            }
            return Self::from(text);
        }
        let retry = matches!(&e, LaunchFlowError::Http(e) if is_retryable_http_error(e));
        Self::Message {
            text: flow_error_text(e),
            retry,
        }
    }
}

/// `why` in the language in use, in the desktop's words. The PC's own are English.
fn still_open_text(why: OpenStreamRefusal) -> &'static str {
    tr(match why {
        OpenStreamRefusal::StillClosing => recovery::HOST_STILL_CLOSING,
        OpenStreamRefusal::StreamLimit => en(
            "The PC allows no further stream right now. It may still count the one that dropped.",
        ),
    })
}

/// Whether a reconnect tries again after its stream's start failed at `stage`, as on the desktop.
/// Video and audio stay out: a decoder that fails reports codes a lost connection uses too.
fn transient_start(stage: Stage, code: i32) -> bool {
    recovery::RETRYABLE_STAGES
        .iter()
        .any(|name| stage.name().eq_ignore_ascii_case(name))
        && (recovery::transient_termination(code)
            || code == nightjar_core::session::error::UNUSABLE_ANSWER)
}

/// Whether a stream without a picture never started, for the player: not one that brings a lost
/// stream back, and Remote Input shows none.
pub fn waits_for_first_picture(role: AppRole, reconnects: bool) -> bool {
    role != AppRole::InputOnly && !reconnects
}

struct EventListener {
    session_id: u64,
    /// The PC's HTTP port, which its stream's ports are counted from.
    http_port: u16,
    /// Whether the PC keeps why a stream failed; none where no first picture is waited for.
    keeps_why: Option<bool>,
    /// Asks the PC why the stream ended.
    client: HostClient,
    /// What it answered [`Listener::host_failure`].
    said: Mutex<Option<String>>,
    events: Sender<Event>,
    media: Arc<MediaShared>,
    dualsense_hub: Arc<crate::dualsense::audio::DualSenseHub>,
}

/// How long the end of a stream waits for the PC's own reason, as the desktop's `REASON_WAIT`.
const REASON_WAIT: Duration = Duration::from_secs(5);

/// How long a start waits to hear who plays, as the desktop's `SELECT_READ_WAIT`; without an
/// answer it goes on.
const WHO_PLAYS_WAIT: Duration = Duration::from_millis(1500);

/// A large recovery frame can fill NDL's buffer again. Space retries from both packet loss
/// and decoder refusals so the TV has time to drain it.
const WEBOS_IDR_REQUEST_INTERVAL: Duration = Duration::from_millis(1500);

/// Reads what `ask` answers within `wait`; it ends on its own when it takes longer.
fn answer_within<T: Send + 'static>(
    wait: Duration,
    ask: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    let (sender, answer) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("pc-answer".into())
        .spawn(move || {
            let _ = sender.send(ask());
        })
        .ok()?;
    answer.recv_timeout(wait).ok().flatten()
}

impl Listener for EventListener {
    fn stage_starting(&self, stage: Stage) {
        send_event(
            &self.events,
            Event::Stage {
                session_id: self.session_id,
                stage: stage_words(stage).to_owned(),
            },
        );
    }

    fn host_control_messages(&self, messages: &[u16]) {
        *self
            .media
            .control_messages
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = messages.to_vec();
        if messages.contains(&rubylight_protocol::phase_lock::REPORT_MESSAGE_TYPE) {
            self.media.enable_host_phase_lock();
        }
    }

    fn capture_timing(&self, enabled: bool) {
        self.media.telemetry.capture_timing(enabled);
    }

    fn stage_failed(&self, stage: Stage, error: i32) {
        logf!("stage {} failed: {error}", stage.name());
    }

    fn host_failure(&self) -> Option<String> {
        let said = self.client.detached().failure_reason();
        self.said
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone_from(&said);
        said
    }

    fn connection_terminated(&self, error: i32) {
        logf!("the stream ended with code {error}");
        let shown = self.media.frames.load(Ordering::Relaxed) > 0;
        let no_picture_yet = self.keeps_why.filter(|_| !shown);
        let (events, session_id, http_port) =
            (self.events.clone(), self.session_id, self.http_port);
        let ended = move |said: Option<String>| {
            if let Some(said) = said.as_deref().filter(|said| !said.is_empty()) {
                logf!("the PC reported: {said}");
            }
            send_event(
                &events,
                Event::StreamEnded {
                    session_id,
                    code: error,
                    reason: end_text(error, http_port, no_picture_yet, said.as_deref()),
                },
            );
        };
        // The PC may say why it ended the stream or sent no picture, or that this was a guest's
        // stream and the player ended it.
        if nightjar_policy::launch::host_may_say_why(error, no_picture_yet == Some(true)) {
            // After a silence the session has asked already.
            let said = self.said.lock().unwrap_or_else(|p| p.into_inner()).take();
            if said.is_some() {
                return ended(said);
            }
            let (client, ended) = (self.client.detached(), ended.clone());
            let told = std::thread::Builder::new()
                .name("stream-ended".into())
                .spawn(move || {
                    ended(answer_within(REASON_WAIT, move || {
                        let info = client.server_info_https().ok()?;
                        Some(info.last_failure.unwrap_or_default())
                    }));
                });
            if told.is_ok() {
                return;
            }
        }
        ended(None);
    }

    fn control_event(&self, event: ControlEvent) {
        match event {
            ControlEvent::Rumble {
                controller,
                low_frequency,
                high_frequency,
            } => {
                send_event(
                    &self.events,
                    Event::Rumble {
                        session_id: self.session_id,
                        controller,
                        low: low_frequency,
                        high: high_frequency,
                    },
                );
            }
            ControlEvent::RumbleTriggers {
                controller,
                left,
                right,
            } => {
                send_event(
                    &self.events,
                    Event::TriggerRumble {
                        session_id: self.session_id,
                        controller,
                        left,
                        right,
                    },
                );
            }
            ControlEvent::SetControllerLed {
                controller,
                r,
                g,
                b,
            } => {
                send_event(
                    &self.events,
                    Event::Led {
                        session_id: self.session_id,
                        controller,
                        rgb: [r, g, b],
                    },
                );
            }
            ControlEvent::AdaptiveTriggers {
                controller,
                event_flags,
                type_left,
                type_right,
                left,
                right,
            } => {
                send_event(
                    &self.events,
                    Event::AdaptiveTriggers {
                        session_id: self.session_id,
                        controller,
                        event_flags,
                        type_left,
                        type_right,
                        left,
                        right,
                    },
                );
            }
            ControlEvent::ControllerHaptics(pcm) => {
                self.dualsense_hub.push_haptics(&pcm);
            }
            ControlEvent::ControllerSpeaker(pcm) => {
                self.dualsense_hub.push_speaker(&pcm);
            }
            ControlEvent::ControllerAudioControl(payload) => {
                self.dualsense_hub.apply_audio_control(&payload);
            }
            ControlEvent::SetMotionEventState {
                controller,
                motion_type,
                report_rate_hz,
            } => {
                send_event(
                    &self.events,
                    Event::Motion {
                        session_id: self.session_id,
                        controller,
                        kind: motion_type,
                        rate_hz: report_rate_hz,
                    },
                );
            }
            ControlEvent::HdrMode { enabled, metadata } => {
                logf!("host HDR mode: {enabled}");
                self.media.set_hdr(enabled, metadata);
            }
            ControlEvent::AccessNotice(notice) => {
                let event = match notice {
                    rubylight_protocol::access::Notice::Ending(_) => Event::Toast(
                        tr("Save your game. Access to this PC ends in 5 minutes or less.").into(),
                    ),
                    rubylight_protocol::access::Notice::Ended => Event::AccessEnded {
                        session_id: self.session_id,
                    },
                };
                send_event(&self.events, event);
            }
            ControlEvent::GuestsChanged => {
                send_event(
                    &self.events,
                    Event::GuestsChanged {
                        session_id: self.session_id,
                    },
                );
            }
            ControlEvent::LaunchCurtain(state) => {
                send_event(
                    &self.events,
                    Event::Curtain {
                        session_id: self.session_id,
                        state,
                    },
                );
            }
            ControlEvent::TextInput(notice) => {
                send_event(
                    &self.events,
                    Event::TextField {
                        session_id: self.session_id,
                        kind: notice.kind,
                    },
                );
            }
            ControlEvent::QuickSuspend(report) => {
                send_event(
                    &self.events,
                    Event::Suspend {
                        session_id: self.session_id,
                        report,
                    },
                );
            }
            ControlEvent::StreamDvrState(report) => {
                send_event(
                    &self.events,
                    Event::ReplayState {
                        session_id: self.session_id,
                        report,
                    },
                );
            }
            ControlEvent::StreamDvrClip(clip) => {
                send_event(
                    &self.events,
                    Event::ReplayClip {
                        session_id: self.session_id,
                        clip,
                    },
                );
            }
            ControlEvent::LinkNotice(notice) => {
                send_event(
                    &self.events,
                    Event::LinkNotice {
                        session_id: self.session_id,
                        notice,
                    },
                );
            }
            ControlEvent::RateChange(result) => {
                send_event(
                    &self.events,
                    Event::RateChange {
                        session_id: self.session_id,
                        result,
                    },
                );
            }
            ControlEvent::HostTiming(records) => {
                self.media.telemetry.record_host_timing(&records);
            }
            ControlEvent::PipelineRates(report) => {
                self.media.telemetry.set_pipeline_rates(report);
            }
            ControlEvent::ClockSync { reply, received } if self.media.telemetry.enabled() => {
                let receive_us = nightjar_core::session::now_us()
                    .saturating_sub(received.elapsed().as_micros() as u64);
                self.media.telemetry.accept_clock_sync(&reply, receive_us);
            }
            ControlEvent::CaptureClock { reply, received } if self.media.telemetry.enabled() => {
                let receive_us = nightjar_core::session::now_us()
                    .saturating_sub(received.elapsed().as_micros() as u64);
                self.media
                    .telemetry
                    .accept_capture_clock(&reply, receive_us);
            }
            ControlEvent::ConnectionStatus(status) => {
                send_event(
                    &self.events,
                    Event::ConnectionPoor {
                        session_id: self.session_id,
                        poor: status == ConnectionStatus::Poor,
                    },
                );
            }
            _ => {}
        }
    }

    fn log(&self, message: &str) {
        logf!("{message}");
    }
}

/// The desktop's words for a step of the start; the connecting screen translates them.
fn stage_words(stage: Stage) -> &'static str {
    match nightjar_core::connect::stage_key(stage) {
        StageKey::FindingPc => en("Finding the PC"),
        StageKey::SettingUpStream => en("Setting up the stream"),
        StageKey::StartingStream => en("Starting the stream"),
        StageKey::StartingVideo => en("Starting video"),
        StageKey::StartingAudio => en("Starting audio"),
        StageKey::ConnectingInput => en("Connecting input"),
        StageKey::StartingApp => en("Starting the app on the PC"),
    }
}

/// Why a stream ended that nobody ended here ([`failure_text::end_text`]); `None` when the PC
/// ended it as asked.
fn end_text(
    code: i32,
    http_port: u16,
    no_picture_yet: Option<bool>,
    said: Option<&str>,
) -> Option<String> {
    if code == nightjar_core::session::error::HOST_GONE {
        return Some(tr("The PC shut down, or its streaming app stopped.").into());
    }
    failure_text::end_text(code, http_port, no_picture_yet, said)
}

fn flow_error_text(e: LaunchFlowError) -> String {
    match e {
        LaunchFlowError::HostStatus { code, message } => failure_text::refused_text(code, &message),
        LaunchFlowError::Http(e) => request_text(&e),
        LaunchFlowError::Declined { .. } => failure_text::declined_text(),
        LaunchFlowError::QuitFailed => {
            tr("Could not quit the previous session. End it on the PC and try again.").into()
        }
        LaunchFlowError::SessionOwnerDenied => tr(
            "Another device owns this session. End it on that device or on the PC, then try again.",
        )
        .into(),
        LaunchFlowError::AppMinimized => tr(
            "The app is minimized. Restore it on the PC, or quit the session and start it again.",
        )
        .into(),
        // A way back into a game that is gone: the card then offers the PC's apps.
        LaunchFlowError::SessionEnded
        | LaunchFlowError::Local(
            LocalLaunchFailure::RecoveryOnly | LocalLaunchFailure::SessionChanged,
        ) => tr(APP_GONE).into(),
        LaunchFlowError::Local(LocalLaunchFailure::BrowserStream) => {
            tr(LocalLaunchFailure::BrowserStream.message()).into()
        }
        other => {
            logf!("the start failed: {other:?}");
            failure_text::declined_text()
        }
    }
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    use std::io::Read;
    let mut out = [0u8; N];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut out))
        .map_err(|e| {
            logf!("no random bytes for the stream's encryption: {e}");
            trf("Technical details: {}", &[&e])
        })?;
    Ok(out)
}

/// The `VIDEO_FORMAT_*` this TV decodes for `codec` and the negotiated `hdr` mode, before the
/// host's offer narrows them.
fn offered_formats(codec: Codec, hdr: bool) -> u32 {
    match codec {
        Codec::H264 => VIDEO_FORMAT_H264,
        Codec::Hevc => VIDEO_FORMAT_H265 | if hdr { VIDEO_FORMAT_H265_MAIN10 } else { 0 },
        Codec::Av1 => VIDEO_FORMAT_AV1_MAIN8 | if hdr { VIDEO_FORMAT_AV1_MAIN10 } else { 0 },
        Codec::Auto => {
            VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265 | if hdr { VIDEO_FORMAT_H265_MAIN10 } else { 0 }
        }
    }
}

/// Asks the PC for something that changes it, unless the start was cancelled meanwhile: a slow PC
/// can answer the request before it long after the player pressed Cancel or left the app.
fn unless_cancelled<T, E: Into<ConnectError>>(
    interrupt: &Interrupt,
    ask: impl FnOnce() -> Result<T, E>,
) -> Result<T, ConnectError> {
    if interrupt.is_interrupted() {
        return Err("Cancelled.".to_owned().into());
    }
    ask().map_err(Into::into)
}

/// Continue here: moves the stream to this TV and reads the PC again. A PC shows a running game to
/// its owner only, so what it said before the move was that nothing runs.
fn move_here<T>(
    interrupt: &Interrupt,
    take: impl FnOnce() -> Result<T, HttpError>,
    read_again: impl FnOnce() -> Result<ServerInfo, HttpError>,
) -> Result<ServerInfo, ConnectError> {
    unless_cancelled(interrupt, || take().map_err(|e| Refusal::of(&e)))?;
    unless_cancelled(interrupt, || read_again().map_err(|e| Refusal::of(&e)))
}

/// Before a resume: a game that another device took over looks ended from here, so the PC is asked
/// who plays it (`offered`: it can say so).
fn still_here(
    info: &ServerInfo,
    target: &LaunchTarget,
    offered: bool,
    read: impl FnOnce() -> Result<StreamMove, HttpError>,
) -> Result<(), ConnectError> {
    let running = target.matches_running_app(info.current_game, info.current_game_uuid.as_deref());
    let mut unread = None;
    let moved = resume_moved_to(info.paired, running, offered, || {
        read()
            .map(|read| name_new_player(read, |id, uuid| target.matches_running_app(id, uuid)))
            .inspect_err(|e| unread = Some(request_text(e)))
    });
    match moved {
        Ok(None) => Ok(()),
        Ok(Some(device)) => Err(ConnectError::Moved(device)),
        Err(e) => Err(ConnectError::Message {
            text: unread.unwrap_or(e.message),
            retry: e.retryable,
        }),
    }
}

/// Starts `request` on a worker thread; the result arrives as `Event::StreamStarted`,
/// `Event::ConfirmReplace`, `Event::StreamMoved`, `Event::PlayedElsewhere`, or
/// `Event::StreamFailed`.
pub fn start(
    client: Result<SelectedClient, String>,
    request: Request,
    events: Sender<Event>,
    interrupt: Interrupt,
) {
    let session_id = request.session_id;
    let connect_guard = connect_gate().begin_stop();
    let spawn_events = events.clone();
    if let Err(e) = std::thread::Builder::new()
        .name("connect".into())
        .spawn(move || {
            let _connect_guard = connect_guard;
            // Kept until a stream that was cancelled meanwhile is stopped again, below.
            let turn = start_turn().take_turn(&interrupt, TURN_LIMIT);
            let result = if turn.is_some() {
                connect_or_recover(&client, &request, &events, &interrupt)
            } else {
                Err("Cancelled.".to_owned().into())
            };
            match result {
                Ok(running) => {
                    if interrupt.is_interrupted() {
                        running.stop_media();
                    } else {
                        match events.send(Event::StreamStarted {
                            session_id,
                            running: Box::new(running),
                        }) {
                            Ok(()) => crate::sdl::wake(),
                            Err(std::sync::mpsc::SendError(Event::StreamStarted {
                                running,
                                ..
                            })) => {
                                running.stop_media();
                            }
                            Err(_) => {}
                        }
                    }
                }
                Err(ConnectError::ConfirmReplace(played, pause)) => {
                    send_event(
                        &events,
                        Event::ConfirmReplace {
                            session_id,
                            played,
                            pause,
                        },
                    );
                }
                Err(ConnectError::Moved(device)) => {
                    send_event(&events, Event::StreamMoved { session_id, device });
                }
                Err(ConnectError::Played(read)) => {
                    send_event(&events, Event::PlayedElsewhere { session_id, read });
                }
                Err(ConnectError::Failed(message, failure)) => {
                    send_event(
                        &events,
                        Event::StreamFailed {
                            session_id,
                            message,
                            failure,
                        },
                    );
                }
                Err(
                    ConnectError::Message { text, .. }
                    | ConnectError::StillOpen { refusal: text, .. },
                ) => {
                    send_event(
                        &events,
                        Event::StreamFailed {
                            session_id,
                            message: text,
                            failure: StartFailure::Other,
                        },
                    );
                }
            }
        })
    {
        send_event(
            &spawn_events,
            Event::StreamFailed {
                session_id,
                message: trf("Technical details: {}", &[&e]),
                failure: StartFailure::Other,
            },
        );
    }
}

/// Waits `ms`; false once the player cancelled.
fn pause(ms: u64, interrupt: &Interrupt) -> bool {
    let until = Instant::now() + Duration::from_millis(ms);
    while !interrupt.is_interrupted() {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        std::thread::sleep(left.min(Duration::from_millis(20)));
    }
    false
}

/// Tries to bring a dropped stream back until the budget is spent, the player cancels or the PC
/// says something only the player can settle. `wait` announces an attempt by its number and waits
/// its delay; `attempt` gets the milliseconds left. Returns what is left of the budget too.
fn recover<T>(
    mut backoff: Backoff,
    now_ms: &dyn Fn() -> u64,
    wait: &dyn Fn(u32, u64) -> bool,
    attempt: &mut dyn FnMut(u64) -> Result<T, ConnectError>,
) -> Result<(T, Backoff), ConnectError> {
    let mut last_failure: Option<String> = None;
    loop {
        let Some(delay) = backoff.next_delay(now_ms()) else {
            return Err(recovery::recovery_gave_up(
                last_failure.as_deref(),
                tr(recovery::RECOVERY_UNREACHABLE),
                tr(recovery::RECOVERY_STOPPED),
            )
            .into());
        };
        if !wait(backoff.attempts(), delay) {
            return Err("Cancelled.".to_owned().into());
        }
        match attempt(backoff.remaining(now_ms())) {
            Ok(done) => return Ok((done, backoff)),
            Err(ConnectError::Message { text, retry: true }) => {
                logf!("reconnect attempt {} failed: {text}", backoff.attempts());
                last_failure = Some(text);
            }
            Err(ConnectError::StillOpen { refusal, why }) => {
                logf!("reconnect attempt {} failed: {refusal}", backoff.attempts());
                last_failure = Some(still_open_text(why).to_owned());
            }
            Err(e) => return Err(e),
        }
    }
}

fn connect_or_recover(
    client: &Result<SelectedClient, String>,
    request: &Request,
    events: &Sender<Event>,
    interrupt: &Interrupt,
) -> Result<Running, ConnectError> {
    let Some(backoff) = &request.recovery else {
        let running = connect(client, request, events, interrupt)?;
        learn_route(request, &running, true);
        return Ok(running);
    };
    let session_id = request.session_id;
    let show = |stage: String| send_event(events, Event::Stage { session_id, stage });
    let now_at = Cell::new(0);
    let show_attempt = || {
        show(trf(
            "Reconnecting · attempt {} of {}",
            &[&now_at.get(), &recovery::MAX_ATTEMPTS],
        ));
    };
    let (mut running, backoff) = recover(
        backoff.clone(),
        &now_ms,
        &|attempt, delay| {
            now_at.set(attempt);
            show_attempt();
            pause(delay, interrupt)
        },
        &mut |remaining_ms| {
            // The TV's network is often back before it has an address toward the PC.
            let checks = RouteChecks::new(&request.address, request.http_port);
            let words = WaitWords::default();
            let route = wait_for_route(
                now_ms() + remaining_ms,
                &now_ms,
                &|| {
                    let problem = checks.problem();
                    if let Some(what) = words.after(problem.as_deref()) {
                        show(waiting_text(what).to_owned());
                    }
                    problem
                },
                &|| interrupt.is_interrupted(),
                &|ms| pause(ms, interrupt),
                &|line| logf!("{line}"),
                &|line| logf!("{line}"),
            );
            if route == RouteWaitOutcome::Cancelled {
                return Err("Cancelled.".to_owned().into());
            }
            if words.shown() {
                show_attempt();
            }
            connect(client, request, events, interrupt)
        },
    )?;
    learn_route(request, &running, false);
    running.recovery = Some(backoff);
    Ok(running)
}

fn waiting_text(what: WaitingFor) -> &'static str {
    match what {
        WaitingFor::Pc => tr("Waiting for the PC…"),
        WaitingFor::Network => tr("Waiting for the network…"),
    }
}

fn learn_route(request: &Request, running: &Running, by_player: bool) {
    let https_port = running.client.https_port_cached();
    stream_started(&request.address, request.http_port, https_port, by_player);
}

fn start_kbps(
    kbps: u32,
    auto_rate: bool,
    network: &nightjar_desktop_ui::network_types::Network,
) -> u32 {
    if auto_rate {
        nightjar_policy::bitrate::wired_start_kbps(kbps, network.wired_link_mbps())
    } else {
        kbps
    }
}

fn connect(
    client: &Result<SelectedClient, String>,
    request: &Request,
    events: &Sender<Event>,
    interrupt: &Interrupt,
) -> Result<Running, ConnectError> {
    let session_id = request.session_id;
    let client = client.as_ref().map_err(Clone::clone)?;
    // A reconnect keeps saying which attempt it is until the stream itself starts.
    let stage = |words: &str| {
        if request.recovery.is_none() {
            send_event(
                events,
                Event::Stage {
                    session_id,
                    stage: words.to_owned(),
                },
            );
        }
    };
    // A legacy TV (NDL v1, webOS 4 and earlier) decodes H.264 in stereo up to its own limit;
    // cap the negotiation itself so explicit settings above that still stream.
    let mut options = request.options.clone();
    let legacy_ndl = if let Some(legacy) = crate::ndl::legacy() {
        let limit = crate::decoder_limit::older_path(legacy.reports_pictures());
        options.limit_to_legacy(limit);
        logf!(
            "legacy NDL v1 path: negotiating {}x{}@{} H.264 stereo at {} kbps",
            options.width,
            options.height,
            options.fps,
            options.bitrate_kbps
        );
        true
    } else {
        false
    };
    let network = crate::network::current();
    if let Some((dir, server)) = &request.measured {
        options.bitrate_kbps = nightjar_desktop_config::config::Store::tips_in(dir).start_on(
            server,
            &request.address,
            &network,
            options.bitrate_kbps,
            nightjar_desktop_config::tips::now(),
        );
    }
    // Both the TV's decoder and stream tips may already have set a lower ceiling.
    options.bitrate_kbps = start_kbps(options.bitrate_kbps, request.auto_rate, &network);
    let settings = &options;
    // Wait for any previous detached `stop()` to finish tearing down its session and unloading NDL
    // before launching/loading the new stream.
    if !stop_gate().wait_until_idle(interrupt) {
        return Err("Cancelled.".to_owned().into());
    }
    stage(en("Finding the PC"));
    let timeline = Arc::new(nightjar_core::session::Timeline::default());
    let (client, mut info) = timeline.step("serverinfo", || client.verify())?;
    let automatic = request.recovery.is_some();
    if request.pause.is_some() && (automatic || request.intent != LaunchIntent::default()) {
        return Err(pause::unavailable().into());
    }
    if let Some(text) = failure_text::guest_stays_out(automatic, info.last_failure.as_deref()) {
        return Err(text.to_owned().into());
    }
    if request.intent.ask_first && request.names_other_device {
        stage(en("Checking your paired PC…"));
        let pc = client.detached();
        let read = answer_within(WHO_PLAYS_WAIT, move || {
            pc.stream_move()
                .inspect_err(|e| logf!("could not read who plays; starting anyway: {e}"))
                .ok()
        });
        if let Some(read) = read.filter(|read| read.playing_on.is_some() || read.press_failed) {
            return Err(ConnectError::Played(Box::new(read)));
        }
    }
    if request.intent.continue_here {
        stage(en("Moving the stream here…"));
        info = move_here(
            interrupt,
            || client.continue_here(),
            || client.server_info_https(),
        )?;
        if interrupt.is_interrupted() {
            return Err("Cancelled.".to_owned().into());
        }
    }
    let scm = info
        .capabilities
        .trusted_codec_mode_support(info.server_codec_mode_support);
    let hdr = settings.hdr
        && match settings.codec {
            Codec::H264 => false,
            Codec::Av1 => scm & SCM_AV1_MAIN10 != 0,
            Codec::Auto | Codec::Hevc => scm & SCM_HEVC_MAIN10 != 0,
        };
    if settings.hdr && !hdr {
        logf!("HDR is off for this stream: the PC does not offer a 10-bit format of this codec");
    }
    let offer = ten_bit::offer(
        offered_formats(settings.codec, hdr),
        settings.sdr_10bit,
        hdr,
        scm,
    );
    let (width, height, fps) = (settings.width, settings.height, settings.fps);
    let audio = if settings.surround {
        AudioConfiguration::SURROUND_51
    } else {
        AudioConfiguration::STEREO
    };
    let ri_key: [u8; 16] = random_bytes()?;
    let ri_key_id = i32::from_be_bytes(random_bytes()?) & 0x7FFF_FFFF;
    let (emulated_controller, _) = resolve_emulated_controller(
        &settings.emulated_controller,
        info.capabilities.has(Feature::GamepadOverride),
    );
    let role = request.app.role(false);
    let pause_and_play = if let Some(expected) = &request.pause {
        let current = pause::read(request, &client, &mut info, None);
        Some(expected.recheck(current.as_deref())?)
    } else {
        None
    };
    let video_capabilities = webos_video_capabilities(legacy_ndl);
    // webOS exposes the medium and speed, but no reliable data cost or connection
    // identity. Never probe a page there. A fresh launch can still use the paired offer.
    let auto_rate = (request.auto_rate
        && info.capabilities.has(Feature::AutoRateCheck)
        && request.intent.fresh_game()
        && !automatic
        && request.pause.is_none()
        && info.current_game == 0
        && info.current_game_uuid.as_deref().is_none_or(str::is_empty)
        && request.app.control == nightjar_core::http::AppControl::None)
        .then(|| nightjar_policy::rate_check::AutoRate {
            wanted_kbps: settings.bitrate_kbps,
            remote: request.address.parse().ok().is_none_or(|ip| {
                nightjar_core::internet::is_tunnel(ip) || !nightjar_core::session::is_private(ip)
            }),
            link_mbps: network.wired_link_mbps(),
            ..Default::default()
        });
    let launch = LaunchRequest {
        auto_rate,
        // Without RFI the control stream never acknowledges long-term references.
        acked_ltr: decoder_supports_rfi(offer.formats, video_capabilities),
        app_id: request.app.id,
        app_uuid: request.app.uuid.clone(),
        pause_and_play,
        role,
        width,
        height,
        fps,
        client_refresh_rate_x100: fps * 100,
        hdr,
        ten_bit_sdr: offer.sdr10.is_ok(),
        audio,
        ri_key,
        ri_key_id,
        sops: settings.sops,
        play_local_audio: settings.play_audio_on_host,
        gamepad_mask: u32::from(request.gamepad_mask),
        persist_gamepads: false,
        virtual_display: settings.virtual_display,
        virtual_display_scale: settings.virtual_display_scale,
        virtual_display_dpi: settings.virtual_display_dpi,
        host_display: settings.host_display.into(),
        gamepad: emulated_controller.map(str::to_owned),
        // A host that follows a game's start keeps its desktop behind the curtain until then.
        launch_curtain: role == AppRole::Stream,
        // So the PC takes a changed bitrate as it takes the start's, and a reconnect keeps it.
        rate_change: true,
        fec: Some(settings.error_correction.into()),
        display_luminance: request
            .hdr_calibration
            .map(nightjar_policy::hdr_calibration::to_display_luminance),
        hdr_calibration: request.hdr_calibration,
        ..Default::default()
    };
    let target = LaunchTarget {
        app_id: request.app.id,
        app_uuid: request.app.uuid.clone(),
        app_name: request.app.name.clone(),
        control: request.app.control,
        role,
        monitor_resume: request.app.monitor_resume,
        small_stream_input_only: false,
        mic_only: false,
        speakers_only: false,
    };
    if request.intent.resume_only && !request.intent.join_running {
        unless_cancelled(interrupt, || {
            still_here(&info, &target, request.names_other_device, || {
                client.stream_move()
            })
        })?;
    }
    let opts = launch_flow_options(request.intent, hdr);
    let confirm = ReplacePolicy {
        allow: request.intent.confirm_replace,
    };
    stage(en("Starting the app on the PC"));
    let transport = HostClientLaunch {
        client: &client,
        request: launch,
        info: &info,
        interrupt,
    };
    let told = events.clone();
    let waiting = move |wait| {
        let words = match wait {
            StartWait::Join => tr("Waiting for the person playing to let you in…"),
            StartWait::SteamAccount => tr("Changing the Steam account on the PC…"),
        };
        send_event(
            &told,
            Event::Stage {
                session_id,
                stage: words.to_owned(),
            },
        );
    };
    let launched = match unless_cancelled(interrupt, || {
        timeline.step("launch request", || {
            saying_a_wait(&client, &info.capabilities, waiting, || {
                if request.pause.is_some() {
                    // This route sends exactly one guarded launch, never a resume or a quit.
                    return client
                        .launch(&transport.request, &info)
                        .map_err(guarded_refusal)?
                        .map(|launched| LaunchOutcome::Started {
                            launched,
                            used_verb: LaunchVerb::Launch,
                        })
                        .ok_or_else(|| ConnectError::from(pause::unavailable()));
                }
                execute_launch_or_resume(&transport, &info, &target, opts, &confirm)
                    .map_err(ConnectError::from)
            })
        })
    })? {
        LaunchOutcome::Started { launched, .. } => launched,
        LaunchOutcome::ActionCompleted(message) => {
            return Err(if message.is_empty() {
                failure_text::declined_text()
            } else {
                message
            }
            .into());
        }
        LaunchOutcome::StoppedAutomaticStart => {
            // The question goes without the name when the PC cannot say who plays.
            let played = info
                .capabilities
                .has(Feature::NativeApi)
                .then(|| client.stream_move().ok()?.playing_on)
                .flatten();
            let pause = pause::read(request, &client, &mut info, played.as_ref());
            return Err(ConnectError::ConfirmReplace(played, pause));
        }
    };
    if !stop_gate().wait_until_idle(interrupt) {
        return Err("Cancelled.".to_owned().into());
    }

    let formats = offer.formats;
    let (pyrowave_link_mbps, client_wireless) =
        webos_link_hints(&network, info.capabilities.supports_client_wireless_hint());
    let mut iv = [0u8; 16];
    iv[..4].copy_from_slice(&ri_key_id.to_be_bytes());
    let stream = StreamConfig {
        width: width as i32,
        height: height as i32,
        fps: fps as i32,
        bitrate_kbps: settings.bitrate_kbps as i32,
        packet_size: 1392,
        audio,
        supported_video_formats: formats,
        client_refresh_rate_x100: (fps * 100) as i32,
        screen_rate_x100: settings.screen_rate_x100,
        color_space: if hdr {
            COLORSPACE_REC_2020
        } else {
            COLORSPACE_REC_709
        },
        color_range: COLOR_RANGE_LIMITED,
        // Remote input is always encrypted; video stays in the clear as Moonlight's default, which
        // spares the TV's CPU from decrypting tens of megabits a second.
        encryption_flags: ENCFLG_AUDIO,
        remote_input_aes_key: ri_key,
        remote_input_aes_iv: iv,
        pyrowave_link_mbps,
        client_wireless,
        // NDL v2 video and audio play calls push straight into non-blocking GStreamer appsrc
        // queues, so submitting directly from the receive threads avoids the extra queue and
        // wakeup hop per frame/packet and lets `receive_decode_priority` raise VideoRecv to the
        // decode nice level (-8). Legacy NDL v1 keeps the queued threads because its play call
        // blocks while full.
        video_capabilities,
        audio_capabilities: webos_audio_capabilities(legacy_ndl),
        // webOS NDL hardware Opus accepts the standard 4-stream / 2-coupled 5.1 layout directly;
        // asking for standard surround avoids the software Opus repacker (~40% of a TV core)
        // while keeping 5 ms packets (unlike CAPABILITY_SLOW_OPUS_DECODER, which forces 10 ms).
        standard_surround_opus: webos_standard_surround_opus(audio),
        video_fec: settings.error_correction.into(),
        // The ordinary code: on a 32-bit chip the one in GF(2^16) has no fast path, and a picture
        // of 100 KiB with four lost packets took 8 ms to repair instead of up to 2.5.
        fec_gf16: false,
        haptics_pcm: role != AppRole::RemoteMonitor,
        ps_speaker_pcm: role != AppRole::RemoteMonitor,
        ..Default::default()
    };
    let keeps_why = info.capabilities.keeps_failure_reason();
    let config = SessionConfig {
        stream,
        location: Location::Auto,
        network_grace: Duration::from_millis(u64::from(settings.network_grace_ms)),
        receive_coalescing: true,
        network_priority: true,
        receive_decode_priority: true,
        unbatched_input: true,
        decode_queue_bound: 2,
        idr_request_interval: WEBOS_IDR_REQUEST_INTERVAL,
        packet_path: Some(nightjar_core::session::PacketPath::new(
            &crate::paths::data_dir(),
            &request.uuid,
            nightjar_desktop_config::tips::network_mark(&network, &request.address),
            network.link_mbps,
        )),
        timeline,
        input_only: role == AppRole::InputOnly,
        remote_monitor: role == AppRole::RemoteMonitor,
        first_video_wait: Duration::from_millis(u64::from(
            nightjar_policy::launch::first_video_wait_ms(keeps_why, request.recovery.is_some()),
        )),
        ..Default::default()
    };
    let address = launched
        .stream_address
        .unwrap_or_else(|| request.address.clone());
    let host = launched.ticket.host_info(address, &info, scm);
    let shared = MediaShared::new(audio, hdr);
    if !legacy_ndl && settings.phase_lock && role == AppRole::Stream {
        shared.configure_phase_lock(crate::phase::PhaseConfig {
            stream_fps: fps,
            screen_rate_x100: settings.screen_rate_x100,
        });
    }
    let listener = Arc::new(EventListener {
        session_id,
        http_port: info.external_port,
        keeps_why: waits_for_first_picture(role, request.recovery.is_some()).then_some(keeps_why),
        client: client.detached(),
        said: Mutex::new(None),
        events: events.clone(),
        media: shared.clone(),
        dualsense_hub: request.dualsense_hub.clone(),
    });
    logf!(
        "starting {}x{}@{} at {} kbps, formats 0x{formats:x}, hdr {hdr}, scm 0x{scm:x}, {}, wireless {client_wireless}, fec {:?}",
        width,
        height,
        fps,
        settings.bitrate_kbps,
        wired_speed_log(pyrowave_link_mbps),
        settings.error_correction
    );
    let session = Session::start(
        &host,
        config,
        media::video_decoder(shared.clone(), settings.bitrate_kbps),
        media::audio_renderer(shared.clone()),
        listener,
        interrupt,
    )
    .map_err(|e| {
        logf!("the stream could not start: {e}");
        let text = match shared.take_failure() {
            Some(media::MediaFailure::Video(message))
                if role == AppRole::Stream
                    && request.pause.is_none()
                    && request.recovery.is_none() =>
            {
                return ConnectError::Failed(
                    message,
                    StartFailure::Video(FailedPicture {
                        pc_uuid: request.uuid.clone(),
                        game_uuid: request.app.uuid.clone(),
                        bitrate_kbps: settings.bitrate_kbps,
                        bitrate_automatic: settings.bitrate_automatic,
                    }),
                );
            }
            Some(media::MediaFailure::Other(text) | media::MediaFailure::Video(text)) => {
                return ConnectError::Message { text, retry: false };
            }
            // A handshake the PC refused looks like a blocked port: ask the PC first.
            None => {
                failure_text::stage_failed_text(e.stage.name(), e.code, info.external_port, || {
                    nightjar_policy::launch::refused_in_handshake(Some(e.stage.name()))
                        .then(|| {
                            client
                                .server_info(false)
                                .ok()
                                .filter(|now| now.unique_id == info.unique_id)?
                                .last_failure
                        })
                        .flatten()
                })
            }
        };
        ConnectError::Message {
            text,
            retry: transient_start(e.stage, e.code),
        }
    })?;
    let replaces = info.capabilities.has(Feature::ControllerPreparation);
    session.input(|q| q.set_replaces_controllers(replaces));
    let codec = shared.codec_name();
    let format = shared.format.load(Ordering::Relaxed);
    if info.capabilities.receives_display_caps_in_stream()
        && hdr
        && role != AppRole::InputOnly
        && let Some(calibrated) = request.hdr_calibration
    {
        let _ = session.send(ClientMessage::DisplayCaps(calibrated.to_display_caps()));
        logf!(
            "sent calibrated DisplayCaps ({})",
            nightjar_policy::hdr_calibration::format_volume_summary(calibrated)
        );
    }
    if settings.sdr_10bit {
        logf!(
            "10-bit SDR: offered {:?}, the stream's format is 0x{format:x}",
            offer.sdr10
        );
    }
    let server_commands = if info.capabilities.has(Feature::ServerCommands) {
        info.server_commands.clone()
    } else {
        Vec::new()
    };
    let runtime_bitrate =
        role != AppRole::InputOnly && info.capabilities.has(Feature::RuntimeBitrate);
    let one_byte_commands = info.capabilities.one_byte_server_commands();
    let (game_id, game_uuid) = request
        .app
        .played(info.current_game, info.current_game_uuid.as_deref());
    Ok(Running {
        session_id,
        controllers_only: launched.controllers_only,
        game_target: launched.game_target,
        targeted_quit: launched.targeted_quit,
        desktop: launched.desktop,
        steam_account_kept: launched
            .warning
            .filter(|warning| {
                warning.code == nightjar_core::http::launch_warning::STEAM_ACCOUNT_KEPT
            })
            .and_then(|warning| warning.message),
        session,
        uuid: request.uuid.clone(),
        app_name: request.app.name.clone(),
        app_uuid: request.app.uuid.clone(),
        controller_game: (game_id, game_uuid.to_owned()),
        role,
        width,
        height,
        fps,
        codec,
        notice: ten_bit::notice(&offer, format),
        media: shared,
        client,
        runtime_bitrate,
        bitrate_kbps: settings.bitrate_kbps,
        bitrate_automatic: settings.bitrate_automatic,
        auto_rate: request.auto_rate,
        network,
        server_commands,
        one_byte_commands,
        recovery: None,
        rooted: Default::default(),
        controller_audio_status: ([0; 16], Instant::now() - Duration::from_secs(1)),
    })
}

/// Carries out a tile that changes the PC's session and starts no stream (Disconnect Monitor,
/// Disconnect Input, Terminate), which the player confirmed. Blocks until the PC answered.
pub fn control_action(client: &SelectedClient, app: &App) -> Result<(), String> {
    let (client, info) = client.verify()?;
    // The tile may stand for something else by now.
    let listed = client
        .app_list(&info.capabilities)
        .map_err(|e| request_text(&e))?;
    let same = |a: &App| a.id == app.id && a.uuid == app.uuid && a.control == app.control;
    if !app.is_control_action() || !listed.iter().any(same) {
        return Err(tr("The PC action changed. Refresh the library and try again.").to_owned());
    }
    let role = app.role(false);
    let transport = HostClientLaunch {
        client: &client,
        request: LaunchRequest {
            app_id: app.id,
            app_uuid: app.uuid.clone(),
            role,
            ..Default::default()
        },
        info: &info,
        interrupt: &Interrupt::default(),
    };
    let target = LaunchTarget {
        app_id: app.id,
        app_uuid: app.uuid.clone(),
        app_name: app.name.clone(),
        control: app.control,
        role,
        monitor_resume: false,
        small_stream_input_only: false,
        mic_only: false,
        speakers_only: false,
    };
    let confirmed = LaunchIntent {
        confirm_replace: true,
        ..Default::default()
    };
    execute_launch_or_resume(
        &transport,
        &info,
        &target,
        launch_flow_options(confirmed, false),
        &ReplacePolicy { allow: true },
    )
    .map(drop)
    .map_err(flow_error_text)
}

/// Runs `task` on a detached worker thread registered with [`stop_gate`] before returning, so an
/// immediate [`start`] or [`wait_for_stops`] on shutdown waits for host teardown to complete.
pub(crate) fn spawn_host_teardown(task: impl FnOnce() + Send + 'static) {
    spawn_stop_on_gate(stop_gate(), task);
}

fn spawn_stop_on_gate(gate: &'static StopGate, task: impl FnOnce() + Send + 'static) {
    let guard = gate.begin_stop();
    std::thread::spawn(move || {
        let _guard = guard;
        task();
    });
}

fn stop_on_gate(
    gate: &'static StopGate,
    stop_media: impl FnOnce() + Send + 'static,
    cancel_host: impl FnOnce() + Send + 'static,
) {
    spawn_stop_on_gate(gate, move || {
        stop_media();
        cancel_host();
    });
}

struct UnloadGuard<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for UnloadGuard<F> {
    fn drop(&mut self) {
        if let Some(unload) = self.0.take() {
            unload();
        }
    }
}

fn stop_media_steps(
    rooted: &mut crate::rooted::Stream,
    media: &crate::media::MediaShared,
    stop_session: impl FnOnce(),
    unload: impl FnOnce(),
) {
    rooted.ending();
    let unload = UnloadGuard(Some(unload));
    // The ordinary app has nothing to put back and ends as it always did.
    let defer = cfg!(feature = "root").then(|| media.defer_unload());
    stop_session();
    rooted.before_unload();
    drop(defer);
    drop(unload);
    rooted.unloaded();
}

impl Running {
    /// All exit paths release any accepted correction before stopping control.
    fn stop_media(self) {
        let session = self.session;
        let media = self.media;
        let mut rooted = self.rooted;
        stop_media_steps(
            &mut rooted,
            &media,
            || {
                if media.stop_phase_lock() {
                    let _ = session.send(nightjar_core::control::ClientMessage::PhaseLockReport(
                        rubylight_protocol::phase_lock::Report::RELEASE,
                    ));
                }
                session.stop();
            },
            || media.unload(),
        );
    }

    pub fn can_quit_game(&self, latest: Option<&ServerInfo>) -> bool {
        self.game_target.is_some()
            || !(self.targeted_quit || latest.is_some_and(|info| info.capabilities.targeted_quit()))
    }

    pub fn quit_target(&self) -> Result<Option<GameTarget>, HttpError> {
        if !self.can_quit_game(None) {
            return Err(HttpError::Status {
                code: 409,
                message: tr("The running app changed").into(),
            });
        }
        Ok(self.game_target.clone())
    }
}

/// Ends a stream; with `quit`, also closes the game on the PC. Registers with [`stop_gate`]
/// before returning so an immediate reconnect waits for NDL teardown and any host `/cancel`
/// request before loading again. Both quit paths report the result as [`Event::Quit`].
pub fn stop(running: Running, quit: Option<(HostClient, Sender<Event>, String)>) {
    let target = running.quit_target();
    stop_on_gate(
        stop_gate(),
        move || running.stop_media(),
        move || {
            if let Some((client, events, uuid)) = quit {
                let result = target
                    .map_err(|e| request_text(&e))
                    .and_then(|game| crate::quit::quit_app(client, game));
                send_event(&events, Event::Quit { uuid, result });
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::http::AppControl;

    #[test]
    fn only_a_fresh_game_can_ask_for_an_auto_rate_check() {
        let game = LaunchIntent {
            ask_first: true,
            ..Default::default()
        };
        assert!(game.fresh_game());
        assert!(LaunchIntent::default().fresh_game());
        for excluded in [
            LaunchIntent {
                join_running: true,
                ..game
            },
            LaunchIntent {
                resume_only: true,
                ..game
            },
            LaunchIntent {
                continue_here: true,
                ..game
            },
            LaunchIntent {
                confirm_replace: true,
                ..game
            },
            LaunchIntent {
                control_tile: true,
                ..game
            },
        ] {
            assert!(!excluded.fresh_game());
        }
    }

    /// What the player reads of a stream without a picture that ends with `code` on a PC that keeps
    /// why, and does not answer any more. `said`: what it told the session before.
    fn told_at_the_end(code: i32, said: Option<&str>) -> String {
        let (events, received) = std::sync::mpsc::channel();
        let listener = EventListener {
            session_id: 7,
            http_port: 47989,
            keeps_why: Some(true),
            // Nothing listens here.
            client: HostClient::new_unauthenticated("127.0.0.1", 1, "tv").unwrap(),
            said: Mutex::new(said.map(str::to_owned)),
            events,
            media: MediaShared::new(AudioConfiguration::STEREO, false),
            dualsense_hub: Arc::new(crate::dualsense::audio::DualSenseHub::new()),
        };
        listener.connection_terminated(code);
        match received.recv_timeout(Duration::from_secs(20)) {
            Ok(Event::StreamEnded { reason, .. }) => reason.expect("a reason"),
            _ => panic!("the end was not told"),
        }
    }

    #[test]
    fn the_end_of_a_stream_shows_what_the_pc_answered_without_asking_again() {
        let removed = Some("The player removed you from the game");
        let shown = told_at_the_end(0x8000_4005_u32 as i32, removed);
        assert!(
            shown.starts_with("The person playing removed you"),
            "{shown}"
        );
    }

    #[test]
    fn a_pc_that_does_not_answer_is_not_said_to_report_no_error() {
        let shown = told_at_the_end(nightjar_core::session::error::NO_VIDEO_TRAFFIC, None);
        assert!(shown.starts_with("The PC did not answer"), "{shown}");
    }
    use nightjar_policy::http::MovedTo;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn only_a_missing_game_changes_the_action_on_a_launch_404() {
        let refused = |message: &str| {
            ConnectError::from(LaunchFlowError::HostStatus {
                code: 404,
                message: message.into(),
            })
        };
        assert!(
            matches!(refused("application not found"), ConnectError::Failed(text, StartFailure::AppMissing)
            if text.contains("application not found") && text.contains("404"))
        );
        assert!(
            matches!(refused("Endpoint not found"), ConnectError::Message { text, .. }
            if text.contains("Endpoint not found") && text.contains("404"))
        );
        let guarded = |message: &str| {
            guarded_refusal(HttpError::Status {
                code: 404,
                message: message.into(),
            })
        };
        assert!(matches!(
            guarded("application not found"),
            ConnectError::Failed(_, StartFailure::AppMissing)
        ));
        assert!(
            matches!(guarded("Endpoint not found"), ConnectError::Message { text, retry: false } if text == pause::unavailable())
        );
    }

    #[test]
    fn a_failure_never_shows_the_engines_own_words() {
        let refused = |code, message: &str| {
            flow_error_text(LaunchFlowError::HostStatus {
                code,
                message: message.into(),
            })
        };
        assert_eq!(
            refused(503, "Encoder busy"),
            "The PC could not start this stream.\nThe PC reported: Encoder busy (error 503)"
        );
        assert!(refused(500, "").contains("(error 500)"));
        let unreachable = flow_error_text(LaunchFlowError::Http(HttpError::Io(
            std::io::Error::from_raw_os_error(110),
        )));
        assert_eq!(unreachable, failure_text::unreachable_text());
        // A way back into a game that is gone leads to the PC's apps, by these exact words.
        for gone in [
            LaunchFlowError::SessionEnded,
            LaunchFlowError::Local(LocalLaunchFailure::RecoveryOnly),
            LaunchFlowError::Local(LocalLaunchFailure::SessionChanged),
        ] {
            assert_eq!(flow_error_text(gone), APP_GONE);
        }
        assert!(!flow_error_text(LaunchFlowError::InputOnlyOtherGame).contains("InputOnly"));
        assert_eq!(end_text(0, 47989, Some(true), None), None);
        for code in [-1, 104, 110, -100, -101, -102, -108, 0x8000_4005_u32 as i32] {
            let text = end_text(code, 47989, None, None).unwrap();
            assert!(!text.contains("(1") && !text.contains("(-"), "{text}");
        }
    }

    #[test]
    fn offered_formats_respects_negotiated_hdr_false() {
        assert_eq!(offered_formats(Codec::Hevc, false), VIDEO_FORMAT_H265);
        assert_eq!(
            offered_formats(Codec::Hevc, true),
            VIDEO_FORMAT_H265 | VIDEO_FORMAT_H265_MAIN10
        );
        assert_eq!(offered_formats(Codec::Av1, false), VIDEO_FORMAT_AV1_MAIN8);
        assert_eq!(
            offered_formats(Codec::Av1, true),
            VIDEO_FORMAT_AV1_MAIN8 | VIDEO_FORMAT_AV1_MAIN10
        );
        assert_eq!(
            offered_formats(Codec::Auto, false),
            VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265
        );
        assert_eq!(
            offered_formats(Codec::Auto, true),
            VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265 | VIDEO_FORMAT_H265_MAIN10
        );
        assert_eq!(offered_formats(Codec::H264, true), VIDEO_FORMAT_H264);
    }

    #[test]
    fn a_pc_that_does_not_say_why_holds_the_end_only_so_long() {
        let said = answer_within(Duration::from_secs(60), || Some("why".to_owned()));
        assert_eq!(said.as_deref(), Some("why"));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let silent = answer_within(Duration::from_millis(1), move || {
            let _ = held.recv();
            Some("too late".to_owned())
        });
        assert_eq!(silent, None);
        drop(release);
    }

    #[test]
    fn a_cancelled_start_asks_the_pc_for_nothing_more() {
        let interrupt = Interrupt::default();
        let ask = || Ok::<_, String>(7);
        assert!(matches!(unless_cancelled(&interrupt, ask), Ok(7)));
        interrupt.interrupt();
        let mut asked = false;
        let result = unless_cancelled(&interrupt, || {
            asked = true;
            Ok::<_, String>(())
        });
        assert!(
            matches!(result, Err(ConnectError::Message { text, retry: false }) if text == "Cancelled.")
        );
        assert!(!asked, "the game must not start after Cancel");
    }

    #[test]
    fn continue_here_resumes_the_game_the_pc_shows_after_the_move() {
        let interrupt = Interrupt::default();
        let moved = std::cell::Cell::new(false);
        let read = || {
            // Another device's game is not shown to this one.
            let game = if moved.get() { 7 } else { 0 };
            Ok(ServerInfo::parse(
                &format!(
                    r#"<root status_code="200"><uniqueid>pc</uniqueid><PairStatus>1</PairStatus><currentgame>{game}</currentgame><state>SUNSHINE_SERVER_BUSY</state></root>"#
                ),
                47989,
            )
            .expect("an answer"))
        };
        let info = move_here(
            &interrupt,
            || {
                moved.set(true);
                Ok(())
            },
            read,
        );
        assert!(matches!(info, Ok(info) if info.current_game == 7));

        // The PC refused the move: nothing is resumed.
        let refused = || -> Result<(), HttpError> {
            Err(HttpError::Status {
                code: 409,
                message: "not_playing".into(),
            })
        };
        assert!(move_here(&interrupt, refused, || panic!("not moved")).is_err());
    }

    #[test]
    fn a_game_another_device_took_over_names_it() {
        let info = |game: i32| {
            ServerInfo::parse(
                &format!(
                    r#"<root status_code="200"><uniqueid>pc</uniqueid><PairStatus>1</PairStatus><currentgame>{game}</currentgame><state>SUNSHINE_SERVER_BUSY</state></root>"#
                ),
                47989,
            )
            .expect("an answer")
        };
        let target = LaunchTarget {
            app_id: 7,
            app_uuid: String::new(),
            app_name: "Racing Game".into(),
            control: AppControl::None,
            role: AppRole::Stream,
            monitor_resume: false,
            small_stream_input_only: false,
            mic_only: false,
            speakers_only: false,
        };
        let phone = || {
            Ok(StreamMove {
                moved_to: Some(MovedTo {
                    device: "Phone".into(),
                    since_unix_ms: 1,
                }),
                ..Default::default()
            })
        };
        // The reconnect stops at once and says who plays, not that the game is gone.
        let mut tries = 0;
        let taken = recover::<()>(Backoff::default(), &|| 0, &|_, _| true, &mut |_| {
            tries += 1;
            still_here(&info(0), &target, true, phone)
        });
        assert!(matches!(taken, Err(ConnectError::Moved(device)) if device == "Phone"));
        assert_eq!(tries, 1);

        // The phone took it once this TV's stream and display were gone: the PC wrote no note.
        let playing = |app_id: u32, owns_game: bool| {
            serde_json::from_value::<StreamMove>(serde_json::json!({
                "playing_on": {
                    "device": "Phone",
                    "app": { "install_id": "", "app_id": app_id, "title": "Game" },
                },
                "owns_game": owns_game,
            }))
            .map_err(|e| panic!("{e}"))
        };
        let taken = still_here(&info(0), &target, true, || playing(7, false));
        assert!(matches!(taken, Err(ConnectError::Moved(device)) if device == "Phone"));
        // It plays another game, or the game is this TV's again.
        assert!(still_here(&info(0), &target, true, || playing(8, false)).is_ok());
        assert!(still_here(&info(0), &target, true, || playing(7, true)).is_ok());

        // The game is this TV's, or the PC cannot say: it is not asked.
        let unasked = || panic!("not asked");
        assert!(still_here(&info(7), &target, true, unasked).is_ok());
        assert!(still_here(&info(0), &target, false, unasked).is_ok());
        // Nobody took it: it ended. No answer: the next attempt asks again.
        assert!(still_here(&info(0), &target, true, || Ok(StreamMove::default())).is_ok());
        let lost = still_here(&info(0), &target, true, || {
            Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into())
        });
        assert!(
            matches!(lost, Err(ConnectError::Message { text, retry: true })
            if text == failure_text::unreachable_text())
        );
    }

    #[test]
    fn a_lost_connection_comes_back_and_an_ended_stream_does_not() {
        let after = |code, frames| recovery_after(None, true, code, frames, 5_000, 1_000);
        for lost in [110, 104, -100, -101, -1] {
            assert!(after(lost, 60).is_some(), "{lost}");
            // Never a picture: a firewall, which reconnecting would only hide.
            assert_eq!(after(lost, 0), None, "{lost}");
        }
        // Ended on the PC, and the PC shut down.
        for ended in [0, nightjar_core::session::error::HOST_GONE] {
            assert_eq!(after(ended, 60), None, "{ended}");
        }
        assert_eq!(recovery_after(None, false, 110, 60, 5_000, 1_000), None);

        // Short streams between drops share one budget; a stable one renews it.
        let mut backoff = after(110, 60).expect("first drop");
        while backoff.next_delay(1_000).is_some() {}
        let again =
            |connected| recovery_after(Some(&backoff), true, 110, 0, connected, 40_000).is_some();
        assert!(!again(5_000));
        assert!(again(recovery::STABLE_MS));
    }

    #[test]
    fn a_reconnect_tries_the_shared_delays_then_says_why_it_stopped() {
        use std::cell::{Cell, RefCell};
        let lost = |text: &str| ConnectError::Message {
            text: text.into(),
            retry: true,
        };
        let now = Cell::new(1_000);
        let waited = RefCell::new(Vec::new());
        let wait = |attempt: u32, delay: u64| {
            waited.borrow_mut().push((attempt, delay));
            now.set(now.get() + delay);
            true
        };
        let gave_up = recover::<()>(Backoff::default(), &|| now.get(), &wait, &mut |_| {
            Err(lost("No answer."))
        });
        let expected = [(1, 0), (2, 2_000), (3, 4_000), (4, 8_000), (5, 13_000)];
        assert_eq!(*waited.borrow(), expected);
        assert!(
            matches!(gave_up, Err(ConnectError::Message { text, retry: false })
            if text.starts_with("No answer.") && text.contains(recovery::RECOVERY_STOPPED))
        );

        // The third attempt works, and the budget remembers the two before it.
        now.set(1_000);
        let mut tries = 0;
        let back = recover(Backoff::default(), &|| now.get(), &wait, &mut |_| {
            tries += 1;
            if tries < 3 {
                Err(lost("busy"))
            } else {
                Ok(tries)
            }
        });
        assert!(matches!(back, Ok((3, backoff)) if backoff.attempts() == 3));

        // What only the player can settle ends it at once, as does Stop reconnecting.
        let mut tries = 0;
        let gone = recover::<()>(Backoff::default(), &|| now.get(), &wait, &mut |_| {
            tries += 1;
            Err(LaunchFlowError::Local(LocalLaunchFailure::SessionChanged).into())
        });
        assert!(matches!(gone, Err(ConnectError::Message { text, .. }) if text == APP_GONE));
        assert_eq!(tries, 1);
        let stopped = recover(
            Backoff::default(),
            &|| now.get(),
            &|_, _| false,
            &mut |_| Ok(()),
        );
        assert!(matches!(stopped, Err(ConnectError::Message { text, .. }) if text == "Cancelled."));
    }

    #[test]
    fn a_reconnect_tries_again_only_after_a_lost_connection() {
        let retried = |e: LaunchFlowError| {
            matches!(
                ConnectError::from(e),
                ConnectError::Message { retry: true, .. } | ConnectError::StillOpen { .. }
            )
        };
        let status = |code, message: &str| LaunchFlowError::HostStatus {
            code,
            message: message.into(),
        };
        assert!(retried(status(503, recovery::HOST_STILL_CLOSING)));
        assert!(!retried(status(503, "Encoder busy")));
        assert!(!retried(status(403, "")));
        let timed_out = std::io::Error::from(std::io::ErrorKind::TimedOut);
        assert!(retried(LaunchFlowError::Http(timed_out.into())));
        assert!(!retried(LaunchFlowError::SessionEnded));

        assert!(transient_start(Stage::RtspHandshake, 110));
        assert!(transient_start(Stage::ControlStreamStart, 104));
        assert!(!transient_start(Stage::RtspHandshake, 403));
        assert!(!transient_start(Stage::VideoStreamInit, -1));
    }

    #[test]
    fn a_reconnect_the_pc_kept_refusing_ends_in_the_players_language() {
        use nightjar_desktop_config::strings::{Lang, translate};
        for (pc_says, why) in [
            (
                recovery::HOST_STILL_CLOSING,
                OpenStreamRefusal::StillClosing,
            ),
            (recovery::HOST_STREAM_LIMIT, OpenStreamRefusal::StreamLimit),
        ] {
            let refused = || {
                ConnectError::from(LaunchFlowError::HostStatus {
                    code: 503,
                    message: pc_says.into(),
                })
            };
            let gave_up = recover::<()>(Backoff::default(), &|| 0, &|_, _| true, &mut |_| {
                Err(refused())
            });
            let words = still_open_text(why);
            assert!(
                matches!(gave_up, Err(ConnectError::Message { text, retry: false })
                if text == format!("{words}\n\n{}", recovery::RECOVERY_STOPPED))
            );
            assert_ne!(translate(Lang::De, words), words, "no translation");
            // A start the player made shows what the PC said.
            assert!(matches!(refused(), ConnectError::StillOpen { refusal, .. }
                if refusal == failure_text::refused_text(503, pc_says)));
        }
    }

    #[test]
    fn random_bytes_produces_non_zero_keys() {
        let key: [u8; 16] = random_bytes().expect("urandom readable");
        assert_ne!(key, [0u8; 16], "CSPRNG key must not be all-zero");
        let key2: [u8; 16] = random_bytes().expect("urandom readable twice");
        assert_ne!(key, key2);
    }

    #[test]
    fn stop_gate_serializes_reconnect_until_stop_completes() {
        let gate: &'static StopGate = Box::leak(Box::new(StopGate::default()));
        let guard = gate.begin_stop();
        let released = Arc::new(AtomicBool::new(false));
        let released_waiter = Arc::clone(&released);
        let interrupt = Interrupt::default();
        let waiter = std::thread::spawn(move || {
            let ok = gate.wait_until_idle(&interrupt);
            assert!(ok);
            assert!(released_waiter.load(Ordering::SeqCst));
        });

        std::thread::sleep(Duration::from_millis(20));
        released.store(true, Ordering::SeqCst);
        drop(guard);
        waiter.join().expect("waiter join");
    }

    #[test]
    fn a_start_waits_for_the_cancelled_one_before_it() {
        let gate: &'static StopGate = Box::leak(Box::new(StopGate::default()));
        // Cancelled, but still waiting for the PC's answer to its launch.
        let first = gate
            .take_turn(&Interrupt::default(), TURN_LIMIT)
            .expect("free");
        let answered = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&answered);
        let next = std::thread::spawn(move || {
            let turn = gate.take_turn(&Interrupt::default(), TURN_LIMIT);
            assert!(seen.load(Ordering::SeqCst), "both talked to the PC at once");
            turn.is_some()
        });
        std::thread::sleep(Duration::from_millis(40));
        answered.store(true, Ordering::SeqCst);
        drop(first);
        assert!(next.join().expect("the next start"));

        // Cancel ends the wait as well.
        let _busy = gate
            .take_turn(&Interrupt::default(), TURN_LIMIT)
            .expect("free again");
        let cancelled = Interrupt::default();
        cancelled.interrupt();
        assert!(gate.take_turn(&cancelled, TURN_LIMIT).is_none());
        // A PC that never answers holds up the next start for a while, not for good.
        let short = Duration::from_millis(30);
        assert!(gate.take_turn(&Interrupt::default(), short).is_some());
    }

    #[test]
    fn stop_gate_returns_false_when_interrupted() {
        let gate: &'static StopGate = Box::leak(Box::new(StopGate::default()));
        let _guard = gate.begin_stop();
        let interrupt = Interrupt::default();
        let intr_clone = interrupt.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            intr_clone.interrupt();
        });
        assert!(!gate.wait_until_idle(&interrupt));
    }

    #[test]
    fn stop_gate_bounded_wait_times_out_then_succeeds_after_drop() {
        let gate: &'static StopGate = Box::leak(Box::new(StopGate::default()));
        let guard = gate.begin_stop();
        assert!(!gate.wait_until_idle_until(Instant::now() + Duration::from_millis(20)));
        drop(guard);
        assert!(gate.wait_until_idle_until(Instant::now() + Duration::from_millis(50)));
    }

    #[test]
    fn stop_keeps_gate_locked_until_host_cancel_completes() {
        let gate: &'static StopGate = Box::leak(Box::new(StopGate::default()));
        let (media_tx, media_rx) = std::sync::mpsc::channel();
        let (cancel_tx, cancel_rx) = std::sync::mpsc::channel();
        stop_on_gate(
            gate,
            move || {
                let _ = media_tx.send(());
            },
            move || {
                let _ = cancel_rx.recv();
            },
        );
        media_rx.recv().expect("media unload finished");
        // Rapid relaunch/shutdown must stay blocked while `/cancel` is still in flight.
        assert!(!gate.wait_until_idle_until(Instant::now() + Duration::from_millis(25)));
        let _ = cancel_tx.send(());
        assert!(gate.wait_until_idle_until(Instant::now() + Duration::from_secs(1)));
    }

    #[test]
    fn spawn_host_teardown_and_stop_keep_gate_locked_across_both() {
        let gate: &'static StopGate = Box::leak(Box::new(StopGate::default()));
        let (action_tx, action_rx) = std::sync::mpsc::channel();
        let (stop_done_tx, stop_done_rx) = std::sync::mpsc::channel();
        spawn_host_teardown_on_test_gate(gate, move || {
            let _ = action_rx.recv();
        });
        stop_on_gate(
            gate,
            || {},
            move || {
                let _ = stop_done_tx.send(());
            },
        );
        stop_done_rx.recv().expect("stream stop finished");
        assert!(!gate.wait_until_idle_until(Instant::now() + Duration::from_millis(25)));
        let _ = action_tx.send(());
        assert!(gate.wait_until_idle(&Interrupt::default()));
    }

    fn spawn_host_teardown_on_test_gate(
        gate: &'static StopGate,
        task: impl FnOnce() + Send + 'static,
    ) {
        spawn_stop_on_gate(gate, task);
    }

    #[test]
    fn launch_intent_maps_options_and_replace_policy_safely() {
        // Default Launch never replaces silently.
        let default_intent = LaunchIntent::default();
        let default_opts = launch_flow_options(default_intent, false);
        assert!(!default_opts.join_running);
        assert!(!default_opts.resume_only);
        assert!(default_opts.never_replace);
        assert_eq!(
            ReplacePolicy {
                allow: default_intent.confirm_replace
            }
            .confirm_replace(false),
            ConfirmChoice::Rejected
        );

        // StreamHereToo sets join_running and never_replace.
        let join_intent = LaunchIntent {
            join_running: true,
            resume_only: true,
            ..Default::default()
        };
        let join_opts = launch_flow_options(join_intent, true);
        assert!(join_opts.join_running);
        assert!(join_opts.resume_only);
        assert!(join_opts.never_replace);
        assert!(join_opts.hdr);

        // Only QuitAndLaunch / ConfirmReplace sets confirm_replace and allows replacement.
        let replace_intent = LaunchIntent {
            confirm_replace: true,
            ..Default::default()
        };
        let replace_opts = launch_flow_options(replace_intent, false);
        assert!(!replace_opts.never_replace);
        assert_eq!(
            ReplacePolicy {
                allow: replace_intent.confirm_replace
            }
            .confirm_replace(false),
            ConfirmChoice::Confirmed
        );
    }

    #[test]
    fn webos_requests_standard_surround_opus_only_for_51_ndl_opus() {
        assert!(webos_standard_surround_opus(
            AudioConfiguration::SURROUND_51
        ));
        assert!(!webos_standard_surround_opus(AudioConfiguration::STEREO));
    }

    #[test]
    fn webos_capabilities_enable_direct_submit_only_on_ndl_v2() {
        let v2_video = webos_video_capabilities(false);
        assert_ne!(v2_video & CAPABILITY_DIRECT_SUBMIT, 0);
        assert_ne!(
            webos_audio_capabilities(false) & CAPABILITY_DIRECT_SUBMIT,
            0
        );

        let legacy_video = webos_video_capabilities(true);
        assert_eq!(legacy_video & CAPABILITY_DIRECT_SUBMIT, 0);
        assert_eq!(webos_audio_capabilities(true) & CAPABILITY_DIRECT_SUBMIT, 0);
    }

    #[test]
    fn only_av1_offers_reference_invalidation_and_ltr_acknowledgements() {
        for legacy in [false, true] {
            let caps = webos_video_capabilities(legacy);
            assert_eq!(caps >> 24, 0); // One slice per frame.
            for hdr in [false, true] {
                for codec in [Codec::Auto, Codec::Hevc, Codec::H264] {
                    assert!(!decoder_supports_rfi(offered_formats(codec, hdr), caps));
                }
                assert!(decoder_supports_rfi(offered_formats(Codec::Av1, hdr), caps));
            }
        }
    }

    #[test]
    fn webos_throttles_idr_requests_to_1500_ms() {
        assert_eq!(WEBOS_IDR_REQUEST_INTERVAL, Duration::from_millis(1500));
        assert_eq!(
            SessionConfig::default().idr_request_interval,
            Duration::ZERO
        );
    }

    #[test]
    fn only_automatic_starts_fit_the_wired_port_after_decoder_and_learned_limits() {
        use nightjar_desktop_ui::network_types::Network;
        use nightjar_policy::bitrate::default_kbps;

        let wired = |link_mbps| Network {
            link_mbps,
            ..Network::default()
        };
        let wifi = Network {
            wifi: true,
            ..Network::default()
        };
        for fps in [120, 90] {
            let usual = default_kbps(3840, 2160, fps);
            assert_eq!(start_kbps(usual, true, &wired(100)), 80_000);
            assert_eq!(start_kbps(usual, false, &wired(100)), usual);
            assert_eq!(start_kbps(usual, true, &wired(240)), usual);
            assert_eq!(start_kbps(usual, true, &wifi), usual);
            assert_eq!(start_kbps(usual, true, &Network::default()), usual);
        }
        assert_eq!(start_kbps(20_000, true, &wired(100)), 20_000);
        assert_eq!(start_kbps(56_000, true, &wired(100)), 56_000);
    }

    #[test]
    fn webos_link_hints_and_gf16_match_network_and_ndl_generation() {
        assert_eq!(wired_speed_log(0), "wired speed unknown");
        assert_eq!(wired_speed_log(100), "link 100 Mbps");
        use nightjar_desktop_ui::network_types::Network;

        let wired = Network {
            link_mbps: 220,
            ..Network::default()
        };
        assert_eq!(webos_link_hints(&wired, true), (220, false));
        assert_eq!(webos_link_hints(&wired, false), (220, false));

        let wifi = Network {
            wifi: true,
            link_mbps: 0,
            ..Network::default()
        };
        assert_eq!(webos_link_hints(&wifi, true), (0, true));
        assert_eq!(webos_link_hints(&wifi, false), (0, false));

        assert_eq!(webos_link_hints(&Network::default(), true), (0, false));
    }

    #[cfg(feature = "root")]
    mod rooted_teardown_tests {
        use std::sync::atomic::AtomicBool;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        use nightjar_core::sdp::AudioConfiguration;
        use nightjar_desktop_config::config::Settings;
        use serde_json::json;

        use super::super::stop_media_steps;
        use crate::game_mode::fake::{FakeTv, Folder};
        use crate::media::MediaShared;
        use crate::rooted::{News, Rooted};

        fn start_rooted(
            tv: &FakeTv,
            folder: &Folder,
            game_mode: bool,
        ) -> (Rooted, Settings, mpsc::Receiver<News>) {
            let settings = Settings {
                webos_root_tune: false,
                webos_game_mode: game_mode,
                ..Settings::default()
            };
            let (tell, news) = mpsc::channel();
            let rooted = Rooted::with(
                Box::new(tv.clone()),
                &folder.0,
                &settings,
                Box::new(move |said| {
                    let _ = tell.send(said);
                }),
            );
            (rooted, settings, news)
        }

        fn soon(what: &str, is: impl Fn() -> bool) {
            let until = Instant::now() + Duration::from_secs(5);
            while !is() {
                assert!(Instant::now() < until, "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// Mirrors real NDL teardown: the first unload drops the TV out of ALLM/HDR back to `sdr`,
        /// and any subsequent unload for the same load generation is a no-op.
        fn end_like_ndl(
            stream: &mut crate::rooted::Stream,
            tv: &FakeTv,
            before_decoder_cleanup: impl FnOnce(),
        ) {
            let media = MediaShared::new(AudioConfiguration::STEREO, false);
            let unloaded = AtomicBool::new(false);
            let do_unload = || {
                if !unloaded.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    tv.show("sdr");
                }
            };
            stop_media_steps(
                stream,
                &media,
                || {
                    before_decoder_cleanup();
                    media.cleanup_unload(do_unload);
                },
                do_unload,
            );
        }

        #[test]
        fn leave_restores_sdr_and_hdr_low_latency_picture_modes() {
            for (hdr, range, original, game) in [
                (false, "sdrALLM", "filmMaker", "game"),
                (true, "hdrALLM", "hdrFilmMaker", "hdrGame"),
            ] {
                let (folder, tv) = (Folder::new(&format!("leave-{range}")), FakeTv::new());
                tv.now().modes.insert(range.into(), original.into());
                let before = tv.all();
                let (rooted, settings, news) = start_rooted(&tv, &folder, true);
                assert_eq!(
                    news.recv_timeout(Duration::from_secs(5)).unwrap(),
                    News::Access(true)
                );
                if hdr {
                    tv.show(range);
                }
                let mut stream = rooted.stream(&settings, hdr);
                if !hdr {
                    soon("SDR game mode", || tv.now().modes["sdr"] == "game");
                    tv.show(range);
                }
                soon("low-latency game mode", || tv.now().modes[range] == game);
                rooted.idle();

                // Realistic Homebrew Channel exec latency: `NdlVideo::cleanup` inside
                // `session.stop()` finishes in milliseconds, long before the TV answers a read.
                tv.now().takes = Duration::from_millis(30);
                end_like_ndl(&mut stream, &tv, || {});
                rooted.idle();

                assert_eq!(
                    tv.now().modes[range],
                    original,
                    "Leave must restore {range} before NDL unloads"
                );
                assert_eq!(tv.all(), before, "Leave {range}");
                assert!(!folder.file().exists(), "Leave {range}: no leftover file");
            }
        }

        #[test]
        fn pc_ending_stream_restores_sdr_and_hdr_low_latency_picture_modes() {
            for (hdr, range, original, game) in [
                (false, "sdrALLM", "filmMaker", "game"),
                (true, "hdrALLM", "hdrFilmMaker", "hdrGame"),
            ] {
                let (folder, tv) = (Folder::new(&format!("pc-end-{range}")), FakeTv::new());
                tv.now().modes.insert(range.into(), original.into());
                let before = tv.all();
                let (rooted, settings, news) = start_rooted(&tv, &folder, true);
                assert_eq!(
                    news.recv_timeout(Duration::from_secs(5)).unwrap(),
                    News::Access(true)
                );
                if hdr {
                    tv.show(range);
                }
                let mut stream = rooted.stream(&settings, hdr);
                if !hdr {
                    soon("SDR game mode", || tv.now().modes["sdr"] == "game");
                    tv.show(range);
                }
                soon("low-latency game mode", || tv.now().modes[range] == game);
                rooted.idle();

                // Reproduce the PC-ended race: `Job::Ending`'s read completes while the TV still
                // shows `sdrALLM`/`hdrALLM`, then `session.stop()` reaches `NdlVideo::cleanup`
                // right before the write runs (which caused `Mode { range: "sdrALLM", .. }: Skipped`).
                let commands_before = tv.now().commands;
                tv.now().takes = Duration::from_millis(30);
                end_like_ndl(&mut stream, &tv, || {
                    soon("restore read completed", || {
                        tv.now().commands > commands_before
                    });
                });
                rooted.idle();

                assert_eq!(
                    tv.now().modes[range],
                    original,
                    "PC end must restore {range} without Skipped"
                );
                assert_eq!(tv.all(), before, "PC end {range}");
                assert!(!folder.file().exists(), "PC end {range}: no leftover file");
            }
        }

        #[test]
        fn next_hdr_stream_repairs_an_old_hdr_allm_leftover() {
            let (folder, tv) = (Folder::new("repair-hdr-leftover"), FakeTv::new());
            let before = tv.all();
            // State left on a TV after an earlier HDR stream failed to restore `hdrALLM`.
            tv.now().modes.insert("hdrALLM".into(), "hdrGame".into());
            std::fs::write(
                folder.file(),
                json!({
                    "modes": { "hdrALLM": "hdrFilmMaker" },
                    "processing": {},
                    "sound": null,
                    "agreed": false,
                })
                .to_string(),
            )
            .unwrap();

            let (rooted, settings, news) = start_rooted(&tv, &folder, true);
            assert_eq!(
                news.recv_timeout(Duration::from_secs(5)).unwrap(),
                News::Access(true)
            );
            rooted.idle();
            assert!(
                folder.file().exists(),
                "hdrALLM cannot be repaired while the TV shows sdr"
            );

            tv.show("hdrALLM");
            let mut stream = rooted.stream(&settings, true);
            soon("HDR stream saw hdrALLM", || tv.now().sound == "game");
            rooted.idle();

            tv.now().takes = Duration::from_millis(30);
            end_like_ndl(&mut stream, &tv, || {});
            rooted.idle();

            assert_eq!(tv.now().modes["hdrALLM"], "hdrFilmMaker");
            assert_eq!(tv.all(), before);
            assert!(!folder.file().exists());

            // Player's own choice before/during the repairing stream must win over the leftover.
            let (folder, tv) = (Folder::new("repair-hdr-own-choice"), FakeTv::new());
            tv.now().modes.insert("hdrALLM".into(), "hdrCinema".into());
            std::fs::write(
                folder.file(),
                json!({
                    "modes": { "hdrALLM": "hdrFilmMaker" },
                    "processing": {},
                    "sound": null,
                    "agreed": false,
                })
                .to_string(),
            )
            .unwrap();
            let (rooted, settings, news) = start_rooted(&tv, &folder, true);
            assert_eq!(
                news.recv_timeout(Duration::from_secs(5)).unwrap(),
                News::Access(true)
            );
            tv.show("hdrALLM");
            let mut stream = rooted.stream(&settings, true);
            soon("HDR game mode", || tv.now().modes["hdrALLM"] == "hdrGame");
            rooted.idle();

            tv.now().takes = Duration::from_millis(30);
            end_like_ndl(&mut stream, &tv, || {});
            rooted.idle();

            assert_eq!(
                tv.now().modes["hdrALLM"],
                "hdrCinema",
                "the player's newer choice counts more than an older leftover"
            );
            assert!(!folder.file().exists());
        }

        #[test]
        fn app_killed_mid_stream_is_repaired_by_the_next_stream_showing_that_range() {
            for (hdr, range, original, game) in [
                (false, "sdrALLM", "filmMaker", "game"),
                (true, "hdrALLM", "hdrFilmMaker", "hdrGame"),
            ] {
                let (folder, tv) = (Folder::new(&format!("killed-{range}")), FakeTv::new());
                tv.now().modes.insert(range.into(), original.into());
                let before = tv.all();

                {
                    let (rooted, settings, news) = start_rooted(&tv, &folder, true);
                    assert_eq!(
                        news.recv_timeout(Duration::from_secs(5)).unwrap(),
                        News::Access(true)
                    );
                    if hdr {
                        tv.show(range);
                    }
                    let _stream = rooted.stream(&settings, hdr);
                    if !hdr {
                        soon("SDR game mode", || tv.now().modes["sdr"] == "game");
                        tv.show(range);
                    }
                    soon("low-latency game mode", || tv.now().modes[range] == game);
                    rooted.idle();
                    // Process killed mid-stream: no teardown runs, TV returns to SDR.
                }
                tv.restart();
                assert!(folder.file().exists());

                // Next app start puts back SDR and sound; the low-latency range waits in the file.
                let (rooted, settings, news) = start_rooted(&tv, &folder, true);
                assert_eq!(
                    news.recv_timeout(Duration::from_secs(5)).unwrap(),
                    News::Access(true)
                );
                rooted.idle();
                assert_eq!(tv.now().modes["sdr"], "cinema");
                assert_eq!(tv.now().sound, "standard");
                assert_eq!(tv.now().modes[range], game);
                assert!(folder.file().exists());

                // The next stream that shows the range puts it back at the end.
                if hdr {
                    tv.show(range);
                }
                let mut stream = rooted.stream(&settings, hdr);
                if !hdr {
                    soon("SDR game mode again", || {
                        tv.now().modes["sdr"] == "game" && tv.now().sound == "game"
                    });
                    let asked_before_allm = tv.now().asked;
                    tv.show(range);
                    // Wait for `LOW_LATENCY_CHECKS` to read `sdrALLM` and run `apply()`.
                    soon("next stream saw sdrALLM", || {
                        tv.now().asked >= asked_before_allm + 2
                    });
                } else {
                    soon("next stream saw hdrALLM", || tv.now().sound == "game");
                }
                rooted.idle();

                tv.now().takes = Duration::from_millis(30);
                end_like_ndl(&mut stream, &tv, || {});
                rooted.idle();

                assert_eq!(tv.now().modes[range], original, "killed {range}");
                assert_eq!(tv.all(), before, "killed {range}");
                assert!(!folder.file().exists(), "killed {range}");
            }
        }
    }
}
