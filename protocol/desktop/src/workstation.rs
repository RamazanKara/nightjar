//! Nightjar Desktop Workstation Mode coordinator: drains `Launcher::take_work_intents()`,
//! tracks per-host idempotent `request_id`s and active `AttachmentTicket`s, projects live
//! `/api/native/v1/workstation/*` snapshots into `Host.native.work`, and manages the
//! active [`WorkSessionRuntime`] and multi-window SDL3 surfaces without affecting the
//! single-window GameStream path.

#![deny(clippy::undocumented_unsafe_blocks)]

mod browser;
mod clipboard_retry;
pub mod dispatch;
pub mod files;
mod picture_note;
pub mod present;
pub mod projection;
pub(crate) mod refusal_words;
pub mod runtime;
mod toolbar_gui;
pub mod webauthn;
pub mod windows;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::ffi::CStr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nightjar_core::http::native_api::workstation::{
    AttachmentTicket, ClientDisplay, Displays, FilesOperation, MAX_REAUTHORIZE_VIEWERS,
    MemberSummary, PresentationTarget, RefusalReason, SessionAction, SessionReply, SessionRequest,
    ViewersOperation, ViewersRequest, WorkOrientation, WorkRole as WireRole,
};
use nightjar_core::work_clipboard::FileEntry as ClipboardFileEntry;
use nightjar_core::work_connection::{Event as ChannelEvent, Service};
use nightjar_desktop_config::strings::en;
#[cfg(test)]
use nightjar_desktop_media::workstation::audio::NoopWorkMicSource;
use nightjar_desktop_media::workstation::audio::{
    SdlWorkAudioSink, SdlWorkMicSource, WorkAudioSink, WorkMicSource,
};
use nightjar_desktop_media::workstation::clipboard::{
    FileOfferState, PendingFileOffer, SdlWorkClipboard, WorkClipboardBackend,
};
use nightjar_desktop_media::workstation::input::{
    is_release_input_chord, is_sdl_pen_proximity_out, is_synthetic_pen_mouse,
    sdl_mouse_button_to_work, sdl_pen_window_id,
};
use nightjar_desktop_media::workstation::video::WorkVideoSink;
use nightjar_desktop_ui::ui::work::toolbar::{
    WorkAgentAction, WorkAgentActionTarget, WorkAgentHud, WorkAgentOrigin,
};
use nightjar_desktop_ui::ui::work::{
    HostWorkIntent, NO_WINDOW_OPEN, PeripheralClass, PresentationMode, WebAuthnBannerAction,
    WorkAttachmentTag, WorkFileOffer, WorkFileOfferState, WorkIntent, WorkRole, WorkSessionPhase,
    WorkToolbar, WorkToolbarState,
};
use nightjar_policy::workstation::{
    LossReason,
    webauthn::CeremonyState,
    windows::{PointerAction, SurfaceKey},
};
use sdl3_sys::everything::*;

use crate::hosts::{Hosts, WorkstationAgentReply, WorkstationEvent, device_name};
use crate::ui::Launcher;

use self::dispatch::{
    DispatchContext, DispatchedWorkAction, RequestIdGenerator, WorkApiRequest, WorkLocalAction,
    build_post_attach_fetches, build_validated_files_request, translate_intent,
};
use self::files::{
    ApprovedUploadTarget, AttachmentIdentity, ListDirectoryJob, PrepareClipboardUploadJob,
    PrepareUploadJob, PublishDownloadJob, StatForDownloadJob, WorkFilesWorker,
    WorkFilesWorkerEvent,
};
use self::present::SdlWorkVideoSink;
use self::projection::{
    DirectoryReplyOutcome, WorkExtras, apply_directory_reply, apply_error, apply_refusal,
    apply_shares_reply, project_if_offered,
};
use self::runtime::{DetachedWorkSession, WorkSessionRuntime};
use self::windows::{NativeWindowId, SdlWindowBackend};

/// Maximum non-blocking framed TLS records drained per launcher tick so 5 ms
/// audio blocks (200/s) and large `RWVD` keyframes drain cleanly in one tick.
const MAX_CHANNEL_POLLS_PER_TICK: usize = 256;

/// Soft wall-clock budget for draining TLS records per tick before yielding to UI.
const MAX_CHANNEL_POLL_BUDGET: Duration = Duration::from_millis(2);

/// Polling interval for `GET /api/native/v1/workstation/agent` while a remote AI agent is
/// actively running, awaiting approval, paused, or killed.
const REMOTE_AGENT_ACTIVE_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Polling interval for `GET /api/native/v1/workstation/agent` while idle or unavailable.
const REMOTE_AGENT_IDLE_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// How long transient non-error remote agent feedback stays visible on the Work toolbar.
const REMOTE_AGENT_FEEDBACK_TTL: Duration = Duration::from_secs(4);

/// How long non-interactive error feedback stays visible on the Work toolbar before expiring so
/// a failed remote agent action never leaves a permanent undismissible pill across the session.
const REMOTE_AGENT_ERROR_FEEDBACK_TTL: Duration = Duration::from_secs(8);

fn agent_state_priority(state: nightjar_core::http::native_api::mcp_ipc::AgentState) -> u8 {
    use nightjar_core::http::native_api::mcp_ipc::AgentState;
    match state {
        AgentState::Killed => 5,
        AgentState::AwaitingApproval => 4,
        AgentState::Active => 3,
        AgentState::HumanPaused => 2,
        AgentState::Idle => 1,
        AgentState::Disabled => 0,
    }
}

/// Combines Nightjar Desktop's local MCP bridge HUD snapshot and the remote host's
/// `/api/native/v1/workstation/agent` HUD snapshot, always surfacing the higher-urgency
/// supervision state (`Killed > AwaitingApproval > Active > HumanPaused > Idle > Disabled`)
/// tagged with its authoritative [`WorkAgentOrigin`].
pub(crate) fn merge_agent_hud(
    local: Option<&nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>,
    remote: Option<&nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>,
) -> Option<WorkAgentHud> {
    match (local, remote) {
        (None, None) => None,
        (Some(l), None) => Some(WorkAgentHud {
            origin: WorkAgentOrigin::Local,
            snapshot: l.clone(),
        }),
        (None, Some(r)) => Some(WorkAgentHud {
            origin: WorkAgentOrigin::Remote,
            snapshot: r.clone(),
        }),
        (Some(l), Some(r)) => {
            let lp = agent_state_priority(l.state);
            let rp = agent_state_priority(r.state);
            if rp > lp {
                Some(WorkAgentHud {
                    origin: WorkAgentOrigin::Remote,
                    snapshot: r.clone(),
                })
            } else if lp > rp {
                Some(WorkAgentHud {
                    origin: WorkAgentOrigin::Local,
                    snapshot: l.clone(),
                })
            } else {
                let l_ts = l.recent_actions.last().map_or(0, |a| a.timestamp_ms);
                let r_ts = r.recent_actions.last().map_or(0, |a| a.timestamp_ms);
                if r_ts >= l_ts {
                    Some(WorkAgentHud {
                        origin: WorkAgentOrigin::Remote,
                        snapshot: r.clone(),
                    })
                } else {
                    Some(WorkAgentHud {
                        origin: WorkAgentOrigin::Local,
                        snapshot: l.clone(),
                    })
                }
            }
        }
    }
}

fn banner_action_to_remote(
    action: nightjar_desktop_ui::ui::stream_hud::AgentBannerAction,
) -> Option<nightjar_core::http::native_api::workstation_agent::WorkstationAgentAction> {
    use nightjar_core::http::native_api::workstation_agent::WorkstationAgentAction;
    use nightjar_desktop_ui::ui::stream_hud::AgentBannerAction;
    match action {
        AgentBannerAction::Approve => Some(WorkstationAgentAction::Approve),
        AgentBannerAction::Deny => Some(WorkstationAgentAction::Deny),
        AgentBannerAction::PauseAgent => Some(WorkstationAgentAction::Pause),
        AgentBannerAction::TakeOver => Some(WorkstationAgentAction::Takeover),
        AgentBannerAction::Reset => Some(WorkstationAgentAction::Reset),
        AgentBannerAction::ToggleFeed => None,
    }
}

/// Result of one non-blocking media runtime poll step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkMediaPoll {
    /// Session lifecycle state changed (e.g. teardown, bind/stop/refusal, WebAuthn).
    pub state_changed: bool,
    /// Draining stopped at the record/time cap with more work likely queued; avoid
    /// sleeping `WORK_MEDIA_POLL_MS` so bursts finish promptly without idle spin.
    pub progressed: bool,
}

/// Tracks an in-flight `/workstation/session` request so delayed replies for a
/// replaced host or stale attachment can never touch the live runtime (B3).
#[derive(Clone, Debug)]
struct PendingSessionRequest {
    expected_identity: Option<AttachmentIdentity>,
    expected_epoch: u64,
    expected_generation: u64,
    expected_revision: u64,
    action: SessionAction,
    previous_phase: Option<WorkSessionPhase>,
}

/// Expected metadata for an in-flight `WorkFilesWorker` operation so stale or
/// mismatched replies are rejected deterministically (B2 + H7).
#[derive(Clone, Debug)]
enum ExpectedFileOp {
    ListShares {
        identity: AttachmentIdentity,
    },
    ListDirectory {
        identity: AttachmentIdentity,
        share_id: u64,
        parent_entry: Option<u64>,
        cursor: Option<String>,
        expected_policy_revision: Option<u64>,
    },
    StatForDownload {
        identity: AttachmentIdentity,
        share_id: u64,
        entry_id: u64,
    },
    PrepareUpload {
        identity: AttachmentIdentity,
        share_id: u64,
        parent_entry: Option<u64>,
    },
    FilePicker {
        identity: AttachmentIdentity,
        target: ApprovedUploadTarget,
    },
    ClipboardFilePicker {
        identity: AttachmentIdentity,
    },
    PrepareClipboardUpload {
        identity: AttachmentIdentity,
    },
    PublishDownload {
        identity: AttachmentIdentity,
        transfer_id: u64,
    },
}

/// One queued file transfer waiting for the single active `RWFT` wire transfer
/// slot on the current controller attachment (B2 + H4).
#[derive(Clone, Debug)]
enum QueuedFileTransferOp {
    DirectDownload {
        identity: AttachmentIdentity,
        share_id: u64,
        entry_id: u64,
        name: String,
    },
    DirectUpload {
        identity: AttachmentIdentity,
        share_id: u64,
        parent_entry: Option<u64>,
        local_path: PathBuf,
    },
    ClipboardUpload {
        identity: AttachmentIdentity,
        local_path: PathBuf,
    },
    ClipboardDownload {
        identity: AttachmentIdentity,
        offer_id: u64,
        /// Consented inbound clipboard offer metadata used to match a fresh host offer
        /// after `PendingFileTransportReset` without fabricating a stale offer locally (H4).
        offer: PendingFileOffer,
        /// True after `PendingFileTransportReset`: waits for a fresh matching host clipboard
        /// offer on the new TLS connection before negotiating `RWBN` kind 7 (H4).
        requires_fresh_host_offer: bool,
    },
}

/// Host-confirmed presentation switch (`AppWindows`, `Desktop`, or `SingleMonitor`)
/// bound to one exact controller attachment, request ID, and expected host scope (B5).
/// Local presentation NEVER mutates until the host answers `POST /workstation/session`
/// (`SessionAction::SwitchPresentation`) with `SessionReply::Ticket` carrying the
/// matching authoritative `ticket.scope` (`"desktop"` or `"apps"`).
#[derive(Clone, Debug)]
struct PendingPresentationSwitch {
    identity: AttachmentIdentity,
    request_id: u64,
    target: PresentationMode,
    expected_scope: &'static str,
    action: SessionAction,
}

/// Canonical display geometry signature used to detect display layout, dimension,
/// scale, orientation, or primary changes that require `work_video` renegotiation (B1).
#[derive(Clone, Debug, PartialEq, Eq)]
struct DisplayGeometryKey {
    id: u64,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale_pct: u16,
    orientation: WorkOrientation,
    primary: bool,
}

fn display_geometry_layout(displays: &Displays) -> Vec<DisplayGeometryKey> {
    displays
        .displays
        .iter()
        .map(|d| DisplayGeometryKey {
            id: d.id,
            x: d.x,
            y: d.y,
            width: d.width,
            height: d.height,
            scale_pct: d.scale_pct.clamp(50, 500),
            orientation: d.orientation,
            primary: d.primary,
        })
        .collect()
}

fn is_attach_action(action: &SessionAction) -> bool {
    matches!(
        action,
        SessionAction::Start {}
            | SessionAction::Resume {}
            | SessionAction::Watch {}
            | SessionAction::Handoff {}
    )
}

/// The requests the player sees as starting. A handoff moves a session that already runs.
fn starts_session(action: &SessionAction) -> bool {
    matches!(
        action,
        SessionAction::Start {} | SessionAction::Resume {} | SessionAction::Watch {}
    )
}

fn is_released_handoff_ticket(ticket: &AttachmentTicket) -> bool {
    ticket.scope == "released" || ticket.attachment_token == "released"
}

fn is_confirmation_intent(intent: &WorkIntent) -> bool {
    intent.is_confirmation()
}

fn queue_toolbar_intents_inner(
    pending: &mut Vec<(AttachmentIdentity, WorkIntent)>,
    current_identity: &AttachmentIdentity,
    dialog_identity: Option<&AttachmentIdentity>,
    emitted: Vec<WorkIntent>,
) {
    for intent in emitted {
        if is_confirmation_intent(&intent) {
            // B2: Confirmation intents MUST bind strictly to the immutable identity captured
            // when the confirmation dialog opened — never freshly to `self.active_identity`!
            if let Some(bound_id) = dialog_identity
                && bound_id == current_identity
            {
                pending.push((bound_id.clone(), intent));
            }
        } else {
            pending.push((current_identity.clone(), intent));
        }
    }
}

/// Latched ownership for an active native stylus/pen contact (`PEN_DOWN` -> `PEN_MOTION` ->
/// `PEN_UP`) so one pen contact targets EITHER local toolbar/modal UI OR remote pen input —
/// NEVER both and NEVER flipping mid-contact (H3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PenContactTarget {
    LocalUi {
        window: NativeWindowId,
    },
    RemoteSurface {
        window: NativeWindowId,
    },
    /// Remote contact interrupted by a modal opening mid-stroke: remote pen has been
    /// released and remaining events are suppressed until lift/proximity-out without
    /// transferring ownership into `LocalUi` (H3).
    Suppressed {
        window: NativeWindowId,
    },
}

fn sdl_pen_coords(event: &SDL_Event) -> Option<(f32, f32)> {
    // SAFETY: union member accessed matches the SDL pen event discriminant.
    unsafe {
        match SDL_EventType(event.r#type) {
            SDL_EVENT_PEN_MOTION => Some((event.pmotion.x, event.pmotion.y)),
            SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => Some((event.ptouch.x, event.ptouch.y)),
            SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => {
                Some((event.pbutton.x, event.pbutton.y))
            }
            SDL_EVENT_PEN_AXIS => Some((event.paxis.x, event.paxis.y)),
            _ => None,
        }
    }
}

/// Clean three-step transport reset (`Disconnect` -> `RefreshStatus` -> `Resume`)
/// triggered automatically when a bound wire file transfer was cancelled and more file
/// transfers remain queued (H4).
#[derive(Clone, Debug)]
enum FileTransportResetStage {
    Disconnecting { disconnect_request_id: u64 },
    RefreshingStatus,
    Resuming { resume_request_id: u64 },
}

#[derive(Clone, Debug)]
struct PendingFileTransportReset {
    host_id: u64,
    generation: u64,
    revision: u64,
    stage: FileTransportResetStage,
    queued_ops: VecDeque<QueuedFileTransferOp>,
}

impl QueuedFileTransferOp {
    fn rebind_identity(self, identity: AttachmentIdentity) -> Self {
        match self {
            Self::DirectDownload {
                share_id,
                entry_id,
                name,
                ..
            } => Self::DirectDownload {
                identity,
                share_id,
                entry_id,
                name,
            },
            Self::DirectUpload {
                share_id,
                parent_entry,
                local_path,
                ..
            } => Self::DirectUpload {
                identity,
                share_id,
                parent_entry,
                local_path,
            },
            Self::ClipboardUpload { local_path, .. } => Self::ClipboardUpload {
                identity,
                local_path,
            },
            Self::ClipboardDownload {
                offer_id, offer, ..
            } => Self::ClipboardDownload {
                identity,
                offer_id,
                offer,
                requires_fresh_host_offer: true,
            },
        }
    }

    fn identity(&self) -> &AttachmentIdentity {
        match self {
            Self::DirectDownload { identity, .. }
            | Self::DirectUpload { identity, .. }
            | Self::ClipboardUpload { identity, .. }
            | Self::ClipboardDownload { identity, .. } => identity,
        }
    }
}

/// Somebody asked to leave Work, and the PC has not answered yet. When the connection goes before
/// the answer, that is no dropout: the PC ends a visit before it says so.
struct Leaving {
    host_id: u64,
    request_id: u64,
    /// Control was given away, so there is nothing to resume.
    handed_over: bool,
    /// The PC refused, or the question failed. It can have ended the visit all the same, so only
    /// a status that still names the visit shows that it goes on.
    failed: bool,
}

#[derive(Default)]
struct HostWorkState {
    request_ids: RequestIdGenerator,
    ticket: Option<AttachmentTicket>,
    extras: WorkExtras,
    pending_session_requests: BTreeMap<u64, PendingSessionRequest>,
    // Only the most recently requested list on this exact attachment may
    // replace the controller's private paired-device choices.
    pending_viewers: Option<(u64, AttachmentIdentity)>,
    last_video_display_layout: Option<Vec<DisplayGeometryKey>>,
    /// B5: Authoritative `(generation, revision)` from the latest `GET /workstation/status`
    /// (`Some((0, rev))` is distinct from `None` = unknown baseline).
    latest_status: Option<(u64, u64)>,
    /// This device's own entry as the controller, as the PC named it while attached.
    own_visit: Option<MemberSummary>,
}

/// Top-level desktop coordinator for Workstation Mode, owned by `App`.
pub struct WorkCoordinator {
    hosts: BTreeMap<u64, HostWorkState>,
    detached_sessions: BTreeMap<u64, DetachedWorkSession>,
    /// H1: Declared STRICTLY BEFORE `runtime` (and explicitly released in `Drop`) so
    /// renderer-owned toolbar GUI textures are always freed BEFORE `runtime::Drop` destroys
    /// SDL renderers, even on fallback `Drop`!
    toolbar_gui: Option<crate::gui::Gui>,
    runtime: Option<WorkSessionRuntime<SdlWindowBackend>>,
    attachment_epoch: u64,
    active_identity: Option<AttachmentIdentity>,
    browser: browser::Invites,
    latest_attach_request: Option<(u64, u64)>,
    active_cancel: Arc<AtomicBool>,
    /// B4: Per-job cancellation flags scoped to `(AttachmentIdentity, operation_id)` storing
    /// `(transfer_id, cancel_flag)` so reused transfer IDs across hosts or attachments can
    /// never cancel or remove another host/attachment's active publication job!
    active_publish_cancels: HashMap<(AttachmentIdentity, u64), (u64, Arc<AtomicBool>)>,
    /// B2: Set on attachment invalidation (including transport loss in `poll_runtime`) so
    /// `launcher.work_ui.dialog` is closed on the very next sync/dispatch tick BEFORE any
    /// stale dialog action can fire!
    pending_close_launcher_dialog: bool,
    /// Latches lifecycle/UI `state_changed` emitted during `poll_runtime_media_step()` so the
    /// next full `poll_runtime()` / `launcher_frame()` never drops it on an early return.
    pending_ui_state_changed: bool,
    /// Deferred focused surface keys whose decoded textures were uploaded without presenting
    /// so `render_surfaces()` presents bare video for any surface that lost focus mid-poll.
    pending_deferred_surfaces: Vec<SurfaceKey>,
    next_file_op_id: u64,
    pending_file_ops: BTreeMap<u64, ExpectedFileOp>,
    active_browse_op_id: Option<u64>,
    active_browse_target: Option<(u64, Option<u64>, Option<String>)>,
    pending_file_queue: VecDeque<QueuedFileTransferOp>,
    pending_file_transport_reset: Option<PendingFileTransportReset>,
    in_flight_file_prep_op: Option<u64>,
    pending_presentation_switch: Option<PendingPresentationSwitch>,
    toolbar: WorkToolbar,
    toolbar_dialog_identity: Option<AttachmentIdentity>,
    toolbar_window: Option<NativeWindowId>,
    toolbar_hovered: bool,
    /// The mouse buttons that went down in a program and are still held. Over a single window they and
    /// the way of the mouse stay the program's, also across the toolbar.
    program_buttons: u32,
    /// The same for the buttons that went down on the toolbar.
    toolbar_buttons: u32,
    /// The buttons whose last press was the toolbar's. The next presses of a double-click are too, although
    /// the first may have closed the toolbar.
    toolbar_pressed: u32,
    toolbar_state: WorkToolbarState,
    /// What the page said last about a missing picture.
    told_picture_note: Option<&'static str>,
    /// Latest local Nightjar Desktop MCP bridge HUD snapshot projected into `WorkToolbarState`
    /// while a Work session is active.
    local_agent_hud: Option<nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>,
    /// Latest authoritative host `/api/native/v1/workstation/agent` status & projected HUD for
    /// the active Work host.
    remote_agent_status: Option<(
        u64,
        nightjar_core::http::native_api::workstation_agent::WorkstationAgentStatus,
    )>,
    remote_agent_hud: Option<nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>,
    remote_agent_feedback: Option<(String, bool, Instant)>,
    remote_agent_tx: std::sync::mpsc::Sender<WorkstationAgentReply>,
    remote_agent_rx: std::sync::mpsc::Receiver<WorkstationAgentReply>,
    remote_agent_seq: u64,
    remote_agent_min_seq: u64,
    remote_agent_poll_seq: Option<u64>,
    remote_agent_action_seq: Option<u64>,
    remote_agent_last_poll: Option<Instant>,
    /// Pending MCP agent banner action triggered directly by a Work keyboard shortcut (such as
    /// the panic kill-switch `Ctrl+Alt+Esc` / configured `takeover_hotkey`) so the app loop
    /// can execute it on both the local `McpBridge` and remote host immediately.
    pending_agent_action: Option<WorkAgentAction>,
    /// Deferred modifier key-downs that are a prefix of the active MCP panic shortcut while the
    /// local MCP bridge is enabled. Discarded when the panic chord completes (emitting zero
    /// remote packets), or flushed in order ahead of any other key, click, or wheel event so
    /// ordinary chords (`Ctrl+C`, `Ctrl+Click`, `Ctrl+Scroll`) continue working normally.
    pending_panic_modifiers: Vec<(SDL_Scancode, SDL_Keymod)>,
    surface_render_at: Option<Instant>,
    video_overlay_pending: bool,
    overlay_dirty: bool,
    /// H3: Contact-locked ownership for native SDL3 stylus/pen strokes.
    pen_contact: Option<PenContactTarget>,
    pending_toolbar_intents: Vec<(AttachmentIdentity, WorkIntent)>,
    /// The visit whose PC wants to know this device's screen and wasn't told yet.
    screen_wanted: Option<AttachmentIdentity>,
    pending_dropped_uploads: Vec<(AttachmentIdentity, PathBuf)>,
    files_worker: WorkFilesWorker,
    video_sink: SdlWorkVideoSink,
    audio_sink: Box<dyn WorkAudioSink>,
    mic_source: Box<dyn WorkMicSource>,
    clipboard_backend: Box<dyn WorkClipboardBackend>,
    /// Latest synced desktop `work_shortcut_mode` applied to `runtime.media_input_mut()`.
    shortcut_mode: nightjar_desktop_media::workstation::input::WorkShortcutMode,
    local_clipboard_dirty: bool,
    /// The PC lets this device have what is copied in Work.
    clipboard_read_allowed: bool,
    /// The PC whose lost connection Work offers to resume: its copies stay until that is over.
    clipboard_kept_for: Option<u64>,
    leaving: Option<Leaving>,
    clipboard_upload_route_held: bool,
    /// Suppresses Workstation's stereo SDL audio sink while a GameStream is connecting or active
    /// so SDL3 releases the 2-channel physical device before surround GameStream audio opens (#299).
    stream_audio_suppressed: bool,
    #[cfg(test)]
    drop_trace: Option<Arc<std::sync::Mutex<Vec<&'static str>>>>,
}

impl Drop for WorkCoordinator {
    fn drop(&mut self) {
        // H1: Even on fallback `Drop` (without explicit `shutdown()`), ALWAYS release
        // renderer-owned toolbar GUI textures STRICTLY BEFORE `self.runtime` destroys SDL
        // renderers and windows!
        self.latest_attach_request = None;
        self.pending_file_transport_reset = None;
        self.release_toolbar_gui_renderer();
        self.invalidate_active_attachment();
        if let Some(mut rt) = self.runtime.take() {
            rt.shutdown_with_sink(&mut self.video_sink);
        }
        self.video_sink.clear_all();
        self.flush_local_media_teardown();
        if let Some(mut gui) = self.toolbar_gui.take() {
            #[cfg(test)]
            if let Some(trace) = self.drop_trace.as_ref()
                && let Ok(mut guard) = trace.lock()
            {
                guard.push("gui_destroy");
            }
            gui.destroy();
        }
    }
}

impl Default for WorkCoordinator {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkCoordinator {
    pub fn new() -> Self {
        Self::with_io(
            Box::new(SdlWorkAudioSink::new()),
            Box::new(SdlWorkMicSource::new()),
            Box::new(SdlWorkClipboard::new()),
        )
    }

    #[cfg(test)]
    pub(crate) fn with_test_io(
        audio_sink: Box<dyn WorkAudioSink>,
        clipboard_backend: Box<dyn WorkClipboardBackend>,
    ) -> Self {
        Self::with_io(
            audio_sink,
            Box::new(NoopWorkMicSource::default()),
            clipboard_backend,
        )
    }

    fn with_io(
        audio_sink: Box<dyn WorkAudioSink>,
        mic_source: Box<dyn WorkMicSource>,
        clipboard_backend: Box<dyn WorkClipboardBackend>,
    ) -> Self {
        let (remote_agent_tx, remote_agent_rx) = std::sync::mpsc::channel();
        Self {
            hosts: BTreeMap::new(),
            detached_sessions: BTreeMap::new(),
            toolbar_gui: None,
            runtime: None,
            attachment_epoch: 0,
            active_identity: None,
            browser: browser::Invites::default(),
            latest_attach_request: None,
            active_cancel: Arc::new(AtomicBool::new(false)),
            active_publish_cancels: HashMap::new(),
            pending_close_launcher_dialog: false,
            pending_ui_state_changed: false,
            pending_deferred_surfaces: Vec::new(),
            next_file_op_id: 1,
            pending_file_ops: BTreeMap::new(),
            active_browse_op_id: None,
            active_browse_target: None,
            pending_file_queue: VecDeque::new(),
            pending_file_transport_reset: None,
            in_flight_file_prep_op: None,
            pending_presentation_switch: None,
            toolbar: WorkToolbar::default(),
            toolbar_dialog_identity: None,
            toolbar_window: None,
            toolbar_hovered: false,
            program_buttons: 0,
            toolbar_buttons: 0,
            toolbar_pressed: 0,
            toolbar_state: WorkToolbarState::default(),
            told_picture_note: None,
            local_agent_hud: None,
            remote_agent_status: None,
            remote_agent_hud: None,
            remote_agent_feedback: None,
            remote_agent_tx,
            remote_agent_rx,
            remote_agent_seq: 0,
            remote_agent_min_seq: 0,
            remote_agent_poll_seq: None,
            remote_agent_action_seq: None,
            remote_agent_last_poll: None,
            pending_agent_action: None,
            pending_panic_modifiers: Vec::new(),
            surface_render_at: None,
            video_overlay_pending: false,
            overlay_dirty: false,
            pen_contact: None,
            pending_toolbar_intents: Vec::new(),
            screen_wanted: None,
            pending_dropped_uploads: Vec::new(),
            files_worker: WorkFilesWorker::new(),
            video_sink: SdlWorkVideoSink::new(),
            audio_sink,
            mic_source,
            clipboard_backend,
            shortcut_mode: nightjar_desktop_media::workstation::input::WorkShortcutMode::Smart,
            local_clipboard_dirty: false,
            clipboard_read_allowed: false,
            clipboard_kept_for: None,
            leaving: None,
            clipboard_upload_route_held: false,
            stream_audio_suppressed: false,
            #[cfg(test)]
            drop_trace: None,
        }
    }

    /// Suspends or resumes Workstation's stereo SDL playback sink around GameStream sessions.
    /// When `suppressed` is true, destroys the Work audio stream synchronously so SDL3 closes the
    /// 2-channel physical playback device before GameStream opens 5.1/7.1 audio (#299).
    pub(crate) fn set_stream_audio_suppressed(&mut self, suppressed: bool) {
        self.stream_audio_suppressed = suppressed;
        if suppressed {
            self.audio_sink.flush_and_stop();
        }
    }

    /// True while Workstation playback audio owns an open SDL playback stream or is enabled to
    /// open one on the next media tick.
    pub(crate) fn playback_audio_active(&self) -> bool {
        self.audio_sink.is_open()
            || (!self.stream_audio_suppressed
                && self
                    .runtime
                    .as_ref()
                    .is_some_and(|rt| rt.playback_audio_enabled()))
    }

    /// Returns the merged AI agent HUD combining local Desktop MCP bridge state and the active
    /// host's `/api/native/v1/workstation/agent` status, tagged with its authoritative origin.
    pub fn effective_agent_hud(&self) -> Option<WorkAgentHud> {
        merge_agent_hud(
            self.local_agent_hud.as_ref(),
            self.remote_agent_hud.as_ref(),
        )
    }

    /// Latest remote host `/api/native/v1/workstation/agent` HUD projection, if available.
    pub fn remote_agent_hud(
        &self,
    ) -> Option<&nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot> {
        self.remote_agent_hud.as_ref()
    }

    /// Returns the host ID of the currently attached Work session, if any.
    pub fn active_host_id(&self) -> Option<u64> {
        self.active_identity
            .as_ref()
            .map(|id| id.host_id)
            .or_else(|| {
                self.runtime
                    .as_ref()
                    .filter(|rt| rt.is_active())
                    .map(WorkSessionRuntime::host_id)
            })
    }

    /// True when the active Work host currently reports an available remote MCP agent bridge.
    pub fn has_active_remote_agent(&self) -> bool {
        self.remote_agent_hud.as_ref().is_some_and(|hud| {
            hud.enabled || hud.state == nightjar_core::http::native_api::mcp_ipc::AgentState::Killed
        })
    }

    /// Synchronizes Nightjar Desktop's local MCP bridge HUD snapshot into the Work toolbar state
    /// so active/paused/awaiting-approval/killed agent banners stay visible across toolbar rebuilds.
    pub fn sync_local_agent_hud(
        &mut self,
        hud: Option<nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>,
    ) {
        if self.local_agent_hud != hud {
            self.local_agent_hud = hud;
            self.overlay_dirty = true;
        }
        let merged = self.effective_agent_hud();
        if self.toolbar_state.agent_hud != merged {
            self.toolbar_state.agent_hud = merged;
            self.overlay_dirty = true;
        }
    }

    /// Drains background `/api/native/v1/workstation/agent` replies and polls the active Work
    /// host periodically when it advertises `Feature::WorkstationAgent`.
    pub fn poll_remote_agent(&mut self, launcher: &mut Launcher, hosts: &Hosts) -> bool {
        let mut changed = false;
        if let Some((_, is_error, at)) = self.remote_agent_feedback.as_ref() {
            let ttl = if *is_error {
                REMOTE_AGENT_ERROR_FEEDBACK_TTL
            } else {
                REMOTE_AGENT_FEEDBACK_TTL
            };
            if at.elapsed() >= ttl {
                self.remote_agent_feedback = None;
                if self.toolbar_state.agent_feedback.take().is_some() {
                    self.overlay_dirty = true;
                    changed = true;
                }
            }
        }
        while let Ok(reply) = self.remote_agent_rx.try_recv() {
            if self.apply_remote_agent_reply(reply, launcher) {
                changed = true;
            }
        }
        let Some(host_id) = self.active_host_id() else {
            return changed;
        };
        if !hosts.offers_workstation_agent(host_id) {
            let had_status = self.remote_agent_status.take().is_some();
            let had_hud = self.remote_agent_hud.take().is_some();
            let had_feedback = self.remote_agent_feedback.take().is_some();
            if had_status || had_hud || had_feedback {
                self.refresh_toolbar_agent_projection();
                changed = true;
            }
            return changed;
        }
        if self.remote_agent_poll_seq.is_some() || self.remote_agent_action_seq.is_some() {
            return changed;
        }
        let interval = if self.remote_agent_hud.as_ref().is_some_and(|h| {
            h.active
                || h.paused
                || matches!(
                    h.state,
                    nightjar_core::http::native_api::mcp_ipc::AgentState::AwaitingApproval
                        | nightjar_core::http::native_api::mcp_ipc::AgentState::Killed
                )
        }) {
            REMOTE_AGENT_ACTIVE_POLL_INTERVAL
        } else {
            REMOTE_AGENT_IDLE_POLL_INTERVAL
        };
        if self
            .remote_agent_last_poll
            .is_some_and(|last| last.elapsed() < interval)
        {
            return changed;
        }
        let seq = self.remote_agent_seq.saturating_add(1);
        if hosts.fetch_workstation_agent_status(host_id, seq, self.remote_agent_tx.clone()) {
            self.remote_agent_seq = seq;
            self.remote_agent_poll_seq = Some(seq);
            self.remote_agent_last_poll = Some(Instant::now());
        }
        changed
    }

    fn remote_pending_request_id(&self, host_id: u64) -> Option<String> {
        self.remote_agent_status
            .as_ref()
            .filter(|(id, status)| *id == host_id && status.awaiting_approval)
            .and_then(|(_, status)| status.pending_request_id.as_deref())
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    }

    /// Dispatches a toolbar or panic-shortcut agent action to the active Work host over
    /// `POST /api/native/v1/workstation/agent` when the host advertises `Feature::WorkstationAgent`.
    pub fn dispatch_remote_agent_action(
        &mut self,
        action: nightjar_desktop_ui::ui::stream_hud::AgentBannerAction,
        hosts: &Hosts,
    ) -> bool {
        use nightjar_core::http::native_api::workstation_agent::WorkstationAgentAction;
        let Some(wire_action) = banner_action_to_remote(action) else {
            return false;
        };
        let Some(host_id) = self.active_host_id() else {
            return false;
        };
        if !hosts.offers_workstation_agent(host_id) {
            return false;
        }
        let request_id = if wire_action == WorkstationAgentAction::Approve {
            let Some(req_id) = self.remote_pending_request_id(host_id) else {
                self.remote_agent_feedback = Some((
                    "Approval request is no longer pending. Wait for status to refresh.".to_owned(),
                    true,
                    Instant::now(),
                ));
                self.refresh_toolbar_agent_projection();
                return false;
            };
            Some(req_id)
        } else {
            None
        };
        let seq = self.remote_agent_seq.saturating_add(1);
        if hosts.dispatch_workstation_agent_action(
            host_id,
            seq,
            wire_action,
            request_id,
            self.remote_agent_tx.clone(),
        ) {
            self.remote_agent_seq = seq;
            // Drop any older in-flight GET poll or earlier action replies so they cannot
            // overwrite this action's authoritative host status or prematurely clear `in_flight`.
            self.remote_agent_min_seq = seq;
            self.remote_agent_action_seq = Some(seq);
            self.remote_agent_poll_seq = None;
            self.remote_agent_last_poll = Some(Instant::now());
            true
        } else {
            false
        }
    }

    /// Applies one completed background `/api/native/v1/workstation/agent` reply.
    pub fn apply_remote_agent_reply(
        &mut self,
        reply: WorkstationAgentReply,
        launcher: &mut Launcher,
    ) -> bool {
        if reply.action.is_some() {
            if self.remote_agent_action_seq == Some(reply.seq) {
                self.remote_agent_action_seq = None;
            }
        } else if self.remote_agent_poll_seq == Some(reply.seq) {
            self.remote_agent_poll_seq = None;
        }
        if self.active_host_id() != Some(reply.host_id) || reply.seq < self.remote_agent_min_seq {
            return false;
        }
        match reply.result {
            Ok(status) => {
                let next_hud = status.available.then(|| status.to_hud_snapshot());
                let changed = self
                    .remote_agent_status
                    .as_ref()
                    .is_none_or(|(id, prev)| *id != reply.host_id || prev != &status)
                    || self.remote_agent_hud != next_hud
                    || (reply.action.is_some() && self.remote_agent_feedback.is_some());
                self.remote_agent_status = Some((reply.host_id, status));
                self.remote_agent_hud = next_hud;
                if reply.action.is_some() {
                    self.remote_agent_feedback = None;
                }
                self.refresh_toolbar_agent_projection();
                changed
            }
            Err(err) => {
                if reply.action.is_some() {
                    self.remote_agent_feedback = Some((err.clone(), true, Instant::now()));
                    self.refresh_toolbar_agent_projection();
                    launcher.toast(&err);
                    true
                } else {
                    false
                }
            }
        }
    }

    fn refresh_toolbar_agent_projection(&mut self) {
        let merged = self.effective_agent_hud();
        let feedback = self
            .remote_agent_feedback
            .as_ref()
            .map(|(msg, is_error, _)| (msg.clone(), *is_error));
        if self.toolbar_state.agent_hud != merged || self.toolbar_state.agent_feedback != feedback {
            self.toolbar_state.agent_hud = merged;
            self.toolbar_state.agent_feedback = feedback;
            self.overlay_dirty = true;
        }
    }

    fn clear_remote_agent_state(&mut self) {
        self.remote_agent_seq = self.remote_agent_seq.saturating_add(1);
        self.remote_agent_min_seq = self.remote_agent_seq;
        self.remote_agent_status = None;
        self.remote_agent_hud = None;
        self.remote_agent_feedback = None;
        self.remote_agent_poll_seq = None;
        self.remote_agent_action_seq = None;
        self.remote_agent_last_poll = None;
        self.refresh_toolbar_agent_projection();
    }

    /// Consumes the latest action triggered on the non-auto-hiding AI agent banner inside
    /// `WorkToolbar` or by the Work MCP panic kill-switch hotkey (`Ctrl+Alt+Esc`).
    pub fn take_agent_action(&mut self) -> Option<WorkAgentAction> {
        let action = self
            .pending_agent_action
            .take()
            .or_else(|| self.toolbar.take_agent_action());
        if action.is_some() {
            self.overlay_dirty = true;
        }
        action
    }

    /// Executes one [`WorkAgentAction`] returned by [`Self::take_agent_action`]:
    /// - `Approve`, `Deny`, `Reset`, and `ToggleFeed` route EXCLUSIVELY to the displayed agent's
    ///   [`WorkAgentOrigin`] (never silently authorizing, resetting, or mutating an unseen second
    ///   agent, and rejecting [`WorkAgentActionTarget::All`] before any side effects).
    /// - Emergency `TakeOver` and `PauseAgent` remain GLOBAL (`WorkAgentActionTarget::All`),
    ///   stopping/pausing both local and remote agents simultaneously.
    ///
    /// Returns `(applied_local, dispatched_remote)`.
    pub(crate) fn apply_agent_action(
        &mut self,
        agent_action: WorkAgentAction,
        mcp_bridge: Option<&crate::mcp_bridge::McpBridge>,
        hosts: &Hosts,
    ) -> (bool, bool) {
        use nightjar_desktop_ui::ui::stream_hud::AgentBannerAction;

        // Enforce origin scoping defensively BEFORE applying any side effects: only emergency
        // stop/pause (`TakeOver`, `PauseAgent`) may broadcast globally (`All`). Every
        // non-emergency action (`Approve`, `Deny`, `Reset`, `ToggleFeed`) fails closed if `All`.
        let effective_target = match agent_action.action {
            AgentBannerAction::TakeOver | AgentBannerAction::PauseAgent => {
                WorkAgentActionTarget::All
            }
            AgentBannerAction::Approve
            | AgentBannerAction::Deny
            | AgentBannerAction::Reset
            | AgentBannerAction::ToggleFeed => {
                if agent_action.target == WorkAgentActionTarget::All {
                    return (false, false);
                }
                agent_action.target
            }
        };

        // 1. Immediately release local Work input on pause/takeover/deny without waiting for network.
        if matches!(
            agent_action.action,
            AgentBannerAction::PauseAgent | AgentBannerAction::TakeOver | AgentBannerAction::Deny
        ) {
            self.release_local_input_for_agent_takeover();
        }

        // 2. Trigger local Desktop MCP bridge action ONLY when targeted.
        let mut applied_local = false;
        if effective_target.includes_local()
            && let Some(bridge) = mcp_bridge
        {
            match agent_action.action {
                AgentBannerAction::PauseAgent => {
                    let _ = bridge.pause_for_human();
                    applied_local = true;
                }
                AgentBannerAction::TakeOver => {
                    let _ = bridge.trigger_panic_kill_switch();
                    applied_local = true;
                }
                AgentBannerAction::ToggleFeed => {}
                AgentBannerAction::Approve => {
                    if let Err(e) = bridge.approve_shown_session() {
                        eprintln!("nightjar: MCP approval failed: {e}");
                    }
                    applied_local = true;
                }
                AgentBannerAction::Deny => {
                    let _ = bridge.deny_session();
                    applied_local = true;
                }
                AgentBannerAction::Reset => {
                    bridge.reset_killed();
                    applied_local = true;
                }
            }
            self.sync_local_agent_hud(Some(bridge.hud_snapshot()));
        }

        // 3. Dispatch authenticated remote POST /api/native/v1/workstation/agent ONLY when targeted
        //    and the active Work host advertises Feature::WorkstationAgent.
        let dispatched_remote = if effective_target.includes_remote() {
            self.dispatch_remote_agent_action(agent_action.action, hosts)
        } else {
            false
        };

        (applied_local, dispatched_remote)
    }

    /// Releases local Work held input immediately when the operator pauses, takes over, or denies
    /// an AI agent from the Work toolbar.
    pub fn release_local_input_for_agent_takeover(&mut self) {
        if let Some(rt) = self.runtime.as_mut() {
            let _ = rt.handle_release_input(&mut self.video_sink);
            let _ = self.video_sink.flush_to_windows(rt.windows_mut());
        }
        self.pause_local_media();
        self.overlay_dirty = true;
    }

    #[cfg(test)]
    pub(crate) fn register_pending_session_request_for_test(
        &mut self,
        host_id: u64,
        request_id: u64,
        action: SessionAction,
    ) {
        let expected_identity = if is_attach_action(&action) {
            self.active_identity.clone()
        } else {
            self.active_identity
                .clone()
                .filter(|id| id.host_id == host_id)
        };
        let expected_epoch = self.attachment_epoch;
        if is_attach_action(&action) {
            self.latest_attach_request = Some((host_id, request_id));
        }
        let (expected_generation, expected_revision) = self
            .hosts
            .get(&host_id)
            .and_then(|entry| entry.latest_status)
            .unwrap_or_default();
        self.hosts
            .entry(host_id)
            .or_default()
            .pending_session_requests
            .insert(
                request_id,
                PendingSessionRequest {
                    expected_identity,
                    expected_epoch,
                    expected_generation,
                    expected_revision,
                    action,
                    previous_phase: None,
                },
            );
    }

    #[cfg(test)]
    pub(crate) fn open_toolbar_dialog_for_active(
        &mut self,
        dialog: nightjar_desktop_ui::ui::work::WorkDialog,
    ) {
        self.toolbar.open_dialog(dialog);
        self.toolbar_dialog_identity = self.active_identity.clone();
        self.overlay_dirty = true;
        self.suppress_remote_pen_for_modal();
    }

    fn suppress_remote_pen_for_modal(&mut self) {
        if let Some(PenContactTarget::RemoteSurface { window }) = self.pen_contact {
            if let Some(rt) = self.runtime.as_mut() {
                rt.release_active_pen();
            }
            self.pen_contact = Some(PenContactTarget::Suppressed { window });
        }
    }

    #[cfg(test)]
    pub(crate) fn submit_toolbar_emitted_intents(
        &mut self,
        dialog_identity: Option<AttachmentIdentity>,
        emitted: Vec<WorkIntent>,
    ) {
        if let Some(current) = self.active_identity.clone() {
            queue_toolbar_intents_inner(
                &mut self.pending_toolbar_intents,
                &current,
                dialog_identity.as_ref(),
                emitted,
            );
        }
    }

    pub fn has_active_session(&self) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(WorkSessionRuntime::is_active)
    }

    #[cfg(test)]
    pub fn active_identity(&self) -> Option<&AttachmentIdentity> {
        self.active_identity.as_ref()
    }

    fn alloc_file_op_id(&mut self) -> u64 {
        let id = self.next_file_op_id.max(1);
        self.next_file_op_id = id.saturating_add(1);
        id
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn recover_renderers(&mut self) {
        self.rebuild_renderers(Instant::now(), false);
    }

    /// Tries again for the windows that got no graphics renderer while the driver restarted.
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn retry_renderers(&mut self, now: Instant) {
        if self
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.windows().backend().renderer_due(now))
        {
            self.rebuild_renderers(now, true);
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    fn rebuild_renderers(&mut self, now: Instant, retry: bool) {
        if self.runtime.is_none() {
            return;
        }
        // Release the toolbar on the old renderer before replacing any window's renderer.
        self.release_toolbar_gui_renderer();
        let Some(rt) = self.runtime.as_mut() else {
            return;
        };
        // The PC sends a picture only when something changes in its window: ask for one, or a
        // window nobody touches stays black.
        for handle in rt.windows_mut().backend_mut().rebuild_renderers(now, retry) {
            if let Some(surface) = rt.windows().surface_for_handle(handle) {
                rt.note_lost_picture(surface);
            }
        }
    }

    /// Whether a Work window could not show its picture since the last call.
    #[cfg(windows)]
    pub(crate) fn take_present_failed(&mut self) -> bool {
        self.runtime
            .as_mut()
            .is_some_and(|rt| rt.windows_mut().backend_mut().take_present_failed())
    }

    /// H1: Releases renderer-owned GUI textures while the SDL renderer is STILL alive.
    /// Must be called BEFORE destroying or replacing `self.runtime` or `self.toolbar_window`.
    fn release_toolbar_gui_renderer(&mut self) {
        if let Some(gui) = self.toolbar_gui.as_mut() {
            #[cfg(test)]
            if let Some(trace) = self.drop_trace.as_ref()
                && let Ok(mut guard) = trace.lock()
            {
                if self.runtime.is_some() {
                    guard.push("gui_release_renderer_before_runtime");
                } else {
                    guard.push("gui_release_renderer_after_runtime");
                }
            }
            gui.release_renderer();
        }
        self.toolbar_window = None;
        self.toolbar_hovered = false;
        self.pen_contact = None;
        self.pending_panic_modifiers.clear();
        self.overlay_dirty = true;
    }

    fn current_attachment_tag(&self) -> Option<WorkAttachmentTag> {
        self.active_identity.as_ref().map(|id| WorkAttachmentTag {
            host_id: id.host_id,
            attachment_epoch: id.attachment_epoch,
            generation: id.generation,
        })
    }

    /// Propagates the user's configured `work_shortcut_mode` (`Smart` / `Local` / `Remote`)
    /// into the active [`WorkSessionRuntime`]'s [`WorkInputTranslator`] shortcut policy.
    pub fn sync_work_shortcut_mode(
        &mut self,
        mode: nightjar_desktop_config::config::WorkShortcutMode,
    ) {
        let mapped = map_work_shortcut_mode(mode);
        self.shortcut_mode = mapped;
        if let Some(rt) = self.runtime.as_mut() {
            rt.media_input_mut().shortcut_policy_mut().set_mode(mapped);
        }
    }

    /// The key settings of the open Work windows, with the attached PC's own values over the main
    /// ones, as a game stream from that PC takes them.
    fn sync_work_input_settings(&mut self, launcher: &Launcher, hosts: &Hosts) {
        let Some(host_id) = self.active_host_id() else {
            return;
        };
        let settings = work_input_settings(launcher, hosts, host_id);
        self.sync_work_shortcut_mode(settings.work_shortcut_mode);
        if let Some(rt) = self.runtime.as_mut() {
            let input = rt.media_input_mut();
            input.set_swap_macos_modifiers(
                cfg!(target_vendor = "apple") && settings.swap_macos_modifiers,
            );
            input.set_right_alt_as_meta(settings.right_alt_as_meta);
        }
    }

    /// B2: Synchronizes `launcher.work_ui` with the coordinator's live attachment identity
    /// and immediately closes any open launcher confirmation modal & drops stale queued
    /// confirmation intents whenever an attachment invalidation (e.g. transport loss) occurred.
    pub fn sync_launcher_attachment(&mut self, launcher: &mut Launcher) {
        let tag = self.current_attachment_tag();
        if std::mem::take(&mut self.pending_close_launcher_dialog) {
            launcher.work_ui.close_dialog();
            launcher.discard_stale_work_confirmation_intents(tag);
        }
        launcher.work_ui.set_active_attachment(tag);
    }

    /// B2 + B3 + B4: Cancels every in-flight worker job (including per-transfer publish jobs),
    /// picker callback, dropped path, queued transfer, pending session/attach request, open
    /// toolbar & launcher confirmation dialogs, pending toolbar GUI input, browse cursor,
    /// toolbar intent, pen contact latch, and pending Desktop switch bound to the prior attachment.
    fn invalidate_active_attachment(&mut self) {
        self.active_cancel.store(true, Ordering::SeqCst);
        self.active_cancel = Arc::new(AtomicBool::new(false));
        for (_, (_, job_cancel)) in self.active_publish_cancels.drain() {
            job_cancel.store(true, Ordering::SeqCst);
        }
        self.active_identity = None;
        self.browser = browser::Invites::default();
        self.latest_attach_request = None;
        for entry in self.hosts.values_mut() {
            entry.pending_session_requests.clear();
            entry.pending_viewers = None;
        }
        self.pending_close_launcher_dialog = true;
        self.pending_deferred_surfaces.clear();
        self.toolbar.reset_for_attachment();
        self.toolbar_dialog_identity = None;
        self.toolbar_hovered = false;
        self.pen_contact = None;
        self.pending_panic_modifiers.clear();
        if let Some(gui) = self.toolbar_gui.as_mut() {
            gui.clear_pending_input();
        }
        self.pending_toolbar_intents.clear();
        self.screen_wanted = None;
        self.pending_dropped_uploads.clear();
        self.pending_file_ops.clear();
        self.active_browse_op_id = None;
        self.active_browse_target = None;
        self.pending_file_queue.clear();
        self.in_flight_file_prep_op = None;
        self.clipboard_upload_route_held = false;
        self.pending_presentation_switch = None;
        self.clear_remote_agent_state();
        self.attachment_epoch = self.attachment_epoch.saturating_add(1);
    }

    fn is_current_identity(&self, identity: &AttachmentIdentity) -> bool {
        self.active_identity.as_ref() == Some(identity)
            && self
                .runtime
                .as_ref()
                .is_some_and(|rt| rt.host_id() == identity.host_id && rt.is_active())
    }

    fn is_live_controller(&self, identity: &AttachmentIdentity) -> bool {
        identity.role == WorkRole::Control && self.is_current_identity(identity)
    }

    fn known_status_revision(&self, host_id: u64, hosts: &Hosts) -> Option<(u64, u64)> {
        self.hosts
            .get(&host_id)
            .and_then(|entry| entry.latest_status)
            .or_else(|| {
                hosts
                    .get(host_id)
                    .and_then(|h| h.native.work.as_ref())
                    .map(|work| (work.generation, work.revision))
            })
    }

    /// Adopts a non-session route reply's authoritative `(generation, revision)` without
    /// ever letting a stale or wrong-generation reply roll back the monotonic watermark.
    fn adopt_reply_revision(
        &mut self,
        host_id: u64,
        generation: u64,
        revision: u64,
        hosts: &mut Hosts,
    ) -> bool {
        if let Some((current_generation, current_revision)) =
            self.known_status_revision(host_id, hosts)
            && (generation != current_generation || revision < current_revision)
        {
            return false;
        }
        self.hosts.entry(host_id).or_default().latest_status = Some((generation, revision));
        if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
            && work.generation == generation
            && work.revision < revision
        {
            work.revision = revision;
        }
        true
    }

    fn clear_host_session_ui_snapshots(&self, host_id: u64, hosts: &mut Hosts) {
        if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
            work.file_offers.clear();
            work.viewer_choices = Default::default();
            work.file_browser = Default::default();
            work.readiness.webauthn_channel_bound = false;
            if let Some(detached) = self.detached_sessions.get(&host_id) {
                work.transfers = detached
                    .transfers
                    .values()
                    .map(files::ManagedFileTransfer::to_ui_model)
                    .collect();
            } else {
                work.transfers.clear();
            }
        }
    }

    /// Another app is in front, or input was released: sound, microphone and unsent copies stop. Text and
    /// pictures from Work stay on this device's clipboard, for pasting them elsewhere, until Work is left.
    fn pause_local_media(&mut self) {
        self.audio_sink.flush_and_stop();
        self.mic_source.flush_and_stop();
        self.local_clipboard_dirty = false;
        self.pen_contact = None;
        self.pending_panic_modifiers.clear();
    }

    /// The last Work window lost the focus to something else than Work.
    fn focus_left_work(&mut self) {
        if let Some(rt) = self.runtime.as_mut() {
            let _ = rt.handle_focus_loss(&mut self.video_sink);
            let _ = self.video_sink.flush_to_windows(rt.windows_mut());
        }
        self.pause_local_media();
    }

    /// The connection to `host_id` was lost. While Work offers to resume, nobody has left it, unless
    /// they had asked to.
    fn flush_local_media_lost(&mut self, host_id: u64) {
        let leaving = self.leaving.take().filter(|l| l.host_id == host_id);
        if leaving.as_ref().is_some_and(|l| l.handed_over) {
            self.detached_sessions.remove(&host_id);
        }
        if leaving.is_none() && self.detached_sessions.contains_key(&host_id) {
            self.pause_local_media();
            self.clipboard_kept_for = Some(host_id);
        } else {
            self.flush_local_media_teardown();
        }
    }

    /// Work was left: closed, disconnected, handed over, signed out or refused. What came from it goes too.
    fn flush_local_media_teardown(&mut self) {
        self.pause_local_media();
        self.clipboard_kept_for = None;
        self.leaving = None;
        if let Some(rt) = self.runtime.as_mut() {
            rt.teardown_os_clipboard(self.clipboard_backend.as_mut());
        } else {
            // H5: It only clears what Nightjar still owns, never another app's copy.
            self.clipboard_backend.clear_session_state();
        }
    }

    /// Drains all queued [`HostWorkIntent`]s, toolbar/window intents, dropped file
    /// uploads, background `POST /workstation/files` results, and WebAuthn banner
    /// actions, keeping `Host.native.work` and `launcher.work_ui` synchronized.
    /// Never falls back to GameStream.
    pub fn drain_intents(
        &mut self,
        launcher: &mut Launcher,
        hosts: &mut Hosts,
        client_display: ClientDisplay,
    ) -> bool {
        let mut changed = false;
        // B2: Close any invalidated launcher confirmation modal & discard stale queued
        // confirmation intents BEFORE any pending intent or dialog action can fire!
        self.sync_launcher_attachment(launcher);
        self.sync_work_input_settings(launcher, hosts);
        if self.dispatch_pending_download_publishes() {
            changed = true;
        }
        if self.drain_files_worker_events(launcher, hosts) {
            changed = true;
        }
        if !self.pending_dropped_uploads.is_empty() {
            let drops = std::mem::take(&mut self.pending_dropped_uploads);
            for (identity, path) in drops {
                if self.is_current_identity(&identity) {
                    self.enqueue_dropped_upload(identity, path, launcher, hosts);
                }
            }
            changed = true;
        }
        if let Some(identity) = self.screen_wanted.take()
            && self.is_current_identity(&identity)
        {
            self.match_screen(identity.host_id, hosts, client_display);
        }
        if !self.pending_toolbar_intents.is_empty() {
            let queued = std::mem::take(&mut self.pending_toolbar_intents);
            for (identity, intent) in queued {
                if self.is_current_identity(&identity) {
                    self.dispatch_intent(identity.host_id, intent, launcher, hosts, client_display);
                }
            }
            changed = true;
        }
        if let Some(action) = launcher.work_ui.take_webauthn_action()
            && self.handle_webauthn_banner_action(action, launcher)
        {
            changed = true;
        }
        let intents = launcher.take_work_intents();
        if !intents.is_empty() {
            changed = true;
            for HostWorkIntent {
                host: id,
                attachment,
                intent,
            } in intents
            {
                if is_confirmation_intent(&intent) {
                    // B2: Launcher confirmation intents MUST carry the exact immutable
                    // WorkAttachmentTag captured at dialog open and match the live attachment!
                    let current_tag = self.current_attachment_tag();
                    if attachment.is_none()
                        || attachment != current_tag
                        || attachment.is_some_and(|tag| tag.host_id != id)
                    {
                        continue;
                    }
                }
                self.dispatch_intent(id, intent, launcher, hosts, client_display);
            }
        }
        if self.pump_file_transfer_queue(launcher, hosts) {
            changed = true;
        }
        if let Some(identity) = self.active_identity.clone() {
            let needed = self.clipboard_file_upload_activity(identity.host_id);
            if needed != self.clipboard_upload_route_held {
                self.clipboard_upload_route_held = needed;
                self.sync_clipboard_access(identity.host_id, hosts);
                changed = true;
            }
        }
        if self.sync_runtime_ui_snapshots(launcher, hosts) {
            changed = true;
        }
        if self.sync_webauthn_banner(launcher) {
            changed = true;
        }
        self.sync_launcher_attachment(launcher);
        changed |= self.sync_browser_invite(launcher, hosts);
        changed
    }

    fn dispatch_pending_download_publishes(&mut self) -> bool {
        let Some(identity) = self.active_identity.clone() else {
            return false;
        };
        let jobs = self
            .runtime
            .as_mut()
            .map(WorkSessionRuntime::take_pending_download_publishes)
            .unwrap_or_default();
        if jobs.is_empty() {
            return false;
        }
        let attachment_cancel = Arc::clone(&self.active_cancel);
        for job in jobs {
            let op_id = self.alloc_file_op_id();
            let transfer_id = job.transfer_id;
            // B4: Give every PublishDownloadJob its own per-transfer AtomicBool cancel flag
            // (linked to `active_publish_cancels` AND `active_cancel`) so CancelTransfer
            // immediately aborts an actively copying publication worker!
            let job_cancel = Arc::new(AtomicBool::new(false));
            self.active_publish_cancels.insert(
                (identity.clone(), op_id),
                (transfer_id, Arc::clone(&job_cancel)),
            );
            self.pending_file_ops.insert(
                op_id,
                ExpectedFileOp::PublishDownload {
                    identity: identity.clone(),
                    transfer_id,
                },
            );
            let publish_job = PublishDownloadJob {
                attachment_identity: identity.clone(),
                operation_id: op_id,
                cancel: job_cancel,
                attachment_cancel: Arc::clone(&attachment_cancel),
                transfer_id,
                handle: job.handle,
                staging_path: Some(job.staging_path),
                staging_reservation: job.staging_reservation,
                expected_sha256: job.expected_sha256,
                expected_size: job.expected_size,
                display_name: job.display_name,
                dest_dir: job.dest_dir,
                #[cfg(test)]
                force_cross_fs: job.force_cross_fs,
                #[cfg(test)]
                on_chunk: job.on_chunk,
            };
            if let Err(failed_job) = self.files_worker.spawn_publish_download(publish_job) {
                // M3: Immediately truncate/close handle & unlink staging file BEFORE dropping its
                // staging budget reservation so zero orphaned staging files remain!
                failed_job.cleanup_staging();
                self.pending_file_ops.remove(&op_id);
                self.active_publish_cancels
                    .remove(&(identity.clone(), op_id));
                if let Some(rt) = self.runtime.as_mut() {
                    rt.complete_download_publish(
                        transfer_id,
                        Err(
                            en("File worker queue is full; download publication failed.")
                                .to_owned(),
                        ),
                    );
                }
            }
        }
        true
    }

    fn sync_runtime_ui_snapshots(&mut self, launcher: &mut Launcher, hosts: &mut Hosts) -> bool {
        let Some(rt) = self.runtime.as_mut() else {
            // M2: Ensure no host displays stale bound-channel readiness after runtime teardown.
            let mut changed = false;
            for host in &mut hosts.list {
                if let Some(work) = host.native.work.as_mut()
                    && work.readiness.webauthn_channel_bound
                {
                    work.readiness.webauthn_channel_bound = false;
                    changed = true;
                }
                if let Some(work) = host.native.work.as_mut()
                    && work
                        .status_notice
                        .as_deref()
                        .is_some_and(picture_note::is_note)
                {
                    work.status_notice = None;
                    changed = true;
                }
            }
            self.toolbar_state.picture_note = None;
            self.toolbar_state.typing_note = None;
            self.told_picture_note = None;
            return changed;
        };
        let host_id = rt.host_id();
        let webauthn_bound = rt.has_webauthn_route();
        let window_notice = rt.take_window_notice();
        let picture_note = rt
            .no_picture()
            .map(picture_note::words)
            .or(rt.no_window_open().then_some(NO_WINDOW_OPEN));
        let old_layout_goes_on = rt.old_layout_goes_on(Instant::now());
        let windows_go_on = rt.windows_go_on(Instant::now());
        let offered = hosts
            .get(host_id)
            .and_then(|host| host.info.as_ref())
            .is_some_and(|info| {
                info.capabilities
                    .has(nightjar_core::http::Feature::WorkstationDesktopInput)
            });
        let now = Instant::now();
        let lost_input = rt.lost_input(now);
        let (ask, desktop_note) = rt.desktop_permission_note(now, offered);
        if ask {
            let _ = hosts.refresh_workstation_status(host_id);
        }
        let transfers = rt.file_transfer_snapshots();
        let offers: Vec<WorkFileOffer> = rt
            .media_clipboard()
            .pending_file_offers()
            .into_iter()
            .map(|o| {
                let state = match &o.state {
                    FileOfferState::Pending => WorkFileOfferState::Pending,
                    FileOfferState::Negotiating => WorkFileOfferState::Negotiating,
                    FileOfferState::Accepted => WorkFileOfferState::Accepted,
                    FileOfferState::Failed { detail } => WorkFileOfferState::Failed(detail.clone()),
                };
                WorkFileOffer {
                    offer_id: o.offer_id,
                    name: o.name.clone(),
                    size_bytes: o.size,
                    source_label: String::new(),
                    accepted: matches!(state, WorkFileOfferState::Accepted),
                    state,
                }
            })
            .collect();
        let mut changed = false;
        if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
            // B3: ALWAYS propagate runtime snapshots (including empty lists) so stale
            // offers and transfers never survive revocation or replacement.
            if work.transfers != transfers {
                work.transfers = transfers;
                changed = true;
            }
            if work.file_offers != offers {
                work.file_offers = offers;
                changed = true;
            }
            // M2: Propagate actual negotiated WebAuthn channel state for Overview readiness badge.
            if work.readiness.webauthn_channel_bound != webauthn_bound {
                work.readiness.webauthn_channel_bound = webauthn_bound;
                changed = true;
            }
            if let Some(notice) = window_notice {
                work.status_notice = Some(notice.to_owned());
                launcher.toast(notice);
                changed = true;
            } else if windows_go_on
                && work.status_notice.as_deref() == Some(picture_note::WINDOW_KEEPS_FAILING)
            {
                work.status_notice = None;
                changed = true;
            }
            if picture_note != std::mem::replace(&mut self.told_picture_note, picture_note) {
                // The page says it too, for a Work session that has no window here yet.
                if let Some(note) = picture_note {
                    work.status_notice = Some(note.to_owned());
                    if note != NO_WINDOW_OPEN {
                        launcher.toast(note);
                    }
                } else if work
                    .status_notice
                    .as_deref()
                    .is_some_and(picture_note::is_note)
                {
                    work.status_notice = None;
                }
                changed = true;
            }
            let mut next_toolbar_state = WorkToolbarState::from(&*work);
            next_toolbar_state.picture_note = picture_note.filter(|_| !old_layout_goes_on);
            next_toolbar_state.typing_note =
                desktop_note.or_else(|| lost_input.map(picture_note::lost_input));
            next_toolbar_state.agent_hud = self.effective_agent_hud();
            next_toolbar_state.agent_feedback = self
                .remote_agent_feedback
                .as_ref()
                .map(|(msg, is_error, _)| (msg.clone(), *is_error));
            if next_toolbar_state != self.toolbar_state {
                self.toolbar_state = next_toolbar_state;
                self.overlay_dirty = true;
            }
        }
        changed
    }

    fn drain_files_worker_events(&mut self, launcher: &mut Launcher, hosts: &mut Hosts) -> bool {
        let events = self.files_worker.drain();
        if events.is_empty() {
            return false;
        }
        let mut applied_any = false;
        for event in events {
            match event {
                WorkFilesWorkerEvent::SharesListed {
                    identity,
                    operation_id,
                    result,
                } => {
                    let expected = self.pending_file_ops.remove(&operation_id);
                    if !self.is_live_controller(&identity) {
                        continue;
                    }
                    if !matches!(expected, Some(ExpectedFileOp::ListShares { identity: exp }) if exp == identity)
                    {
                        continue;
                    }
                    applied_any = true;
                    if let Some(work) = hosts
                        .get_mut(identity.host_id)
                        .and_then(|h| h.native.work.as_mut())
                    {
                        match result {
                            Ok(reply) => apply_shares_reply(work, &reply),
                            Err(err) => {
                                work.file_browser.loading = false;
                                work.file_browser.error = Some(err);
                            }
                        }
                    }
                }
                WorkFilesWorkerEvent::DirectoryListed {
                    identity,
                    operation_id,
                    share_id,
                    parent_entry,
                    cursor,
                    expected_policy_revision,
                    result,
                } => {
                    let expected = self.pending_file_ops.remove(&operation_id);
                    if !self.is_live_controller(&identity) {
                        continue;
                    }
                    // H7: Strictly bind directory listing responses to the CURRENT active
                    // browse operation ID, share, parent directory, and pagination cursor so
                    // delayed pages from Share A can NEVER append onto Share B even when
                    // `policy_revision` coincides!
                    if self.active_browse_op_id != Some(operation_id)
                        || self.active_browse_target
                            != Some((share_id, parent_entry, cursor.clone()))
                    {
                        continue;
                    }
                    let matches_op = matches!(
                        expected,
                        Some(ExpectedFileOp::ListDirectory {
                            identity: exp_id,
                            share_id: exp_share,
                            parent_entry: exp_parent,
                            cursor: exp_cursor,
                            expected_policy_revision: exp_rev,
                        }) if exp_id == identity
                            && exp_share == share_id
                            && exp_parent == parent_entry
                            && exp_cursor == cursor
                            && exp_rev == expected_policy_revision
                    );
                    if !matches_op {
                        continue;
                    }
                    self.active_browse_op_id = None;
                    self.active_browse_target = None;
                    applied_any = true;
                    let append = cursor.is_some();
                    let mut relist_after_policy_change = false;
                    if let Some(work) = hosts
                        .get_mut(identity.host_id)
                        .and_then(|h| h.native.work.as_mut())
                    {
                        if append
                            && (work.file_browser.active_share_id != Some(share_id)
                                || work.file_browser.current_parent_entry() != parent_entry
                                || work.file_browser.next_cursor != cursor)
                        {
                            continue;
                        }
                        match result {
                            Ok(reply) => {
                                let outcome = apply_directory_reply(
                                    work,
                                    share_id,
                                    parent_entry,
                                    append,
                                    &reply,
                                );
                                if outcome == DirectoryReplyOutcome::PolicyRevisionChanged {
                                    relist_after_policy_change = true;
                                }
                            }
                            Err(err) => {
                                work.file_browser.loading = false;
                                work.file_browser.error = Some(err);
                            }
                        }
                    }
                    // H7: Invalidate & re-list cleanly whenever host `policy_revision` advances.
                    if relist_after_policy_change {
                        self.trigger_clean_files_relist(identity.host_id, share_id, hosts);
                    }
                }
                WorkFilesWorkerEvent::StatForDownload {
                    identity,
                    operation_id,
                    share_id,
                    entry_id,
                    display_name,
                    result,
                } => {
                    if self.in_flight_file_prep_op == Some(operation_id) {
                        self.in_flight_file_prep_op = None;
                    }
                    let expected = self.pending_file_ops.remove(&operation_id);
                    if !self.is_live_controller(&identity) {
                        continue;
                    }
                    let matches_op = matches!(
                        expected,
                        Some(ExpectedFileOp::StatForDownload {
                            identity: exp_id,
                            share_id: exp_share,
                            entry_id: exp_entry,
                        }) if exp_id == identity && exp_share == share_id && exp_entry == entry_id
                    );
                    if !matches_op {
                        continue;
                    }
                    applied_any = true;
                    let still_allowed = hosts
                        .get(identity.host_id)
                        .and_then(|h| h.native.work.as_ref())
                        .is_some_and(|w| {
                            w.grants.can_files_read() && w.capabilities.files_download
                        });
                    if !still_allowed {
                        launcher.toast(en(
                            "Download cancelled because “Read files” or the feature is no longer on.",
                        ));
                        continue;
                    }
                    match result {
                        Ok(reply) => {
                            if let Some(stat) = reply.entry.as_ref() {
                                // H7: Reject mismatched entry_id in host Stat reply!
                                if stat.entry_id != entry_id {
                                    launcher.toast(en(
                                        "The host Stat reply did not match the requested file entry.",
                                    ));
                                    continue;
                                }
                                if let Some(rt) = self
                                    .runtime
                                    .as_mut()
                                    .filter(|r| r.host_id() == identity.host_id)
                                {
                                    let mut stat = stat.clone();
                                    if stat.name.is_empty() {
                                        stat.name = display_name;
                                    }
                                    if let Err(err) = rt.start_direct_download(
                                        share_id,
                                        &stat,
                                        reply.policy_revision,
                                        None,
                                    ) {
                                        launcher.toast(err);
                                    }
                                }
                            } else {
                                launcher.toast(en(
                                    "The host Stat reply did not include file metadata.",
                                ));
                            }
                        }
                        Err(err) => launcher.toast(err),
                    }
                }
                WorkFilesWorkerEvent::FilesPicked {
                    identity,
                    operation_id,
                    target,
                    paths,
                } => {
                    let expected = self.pending_file_ops.remove(&operation_id);
                    if !self.is_live_controller(&identity) {
                        continue;
                    }
                    let matches_op = matches!(
                        expected,
                        Some(ExpectedFileOp::FilePicker {
                            identity: exp_id,
                            target: exp_target,
                        }) if exp_id == identity && exp_target == target
                    );
                    if !matches_op {
                        continue;
                    }
                    applied_any = true;
                    let still_writable = hosts
                        .get(identity.host_id)
                        .and_then(|h| h.native.work.as_ref())
                        .is_some_and(|w| {
                            w.grants.can_files_write()
                                && w.shared_folders
                                    .iter()
                                    .find(|s| s.share_id == target.share_id)
                                    .is_some_and(|s| !s.read_only)
                        });
                    if !still_writable {
                        launcher.toast(en(
                            "Upload cancelled because the target share is no longer writable.",
                        ));
                        continue;
                    }
                    // H4: Queue picked files strictly behind any active transfer.
                    for path in paths {
                        self.pending_file_queue
                            .push_back(QueuedFileTransferOp::DirectUpload {
                                identity: identity.clone(),
                                share_id: target.share_id,
                                parent_entry: target.parent_entry,
                                local_path: path,
                            });
                    }
                }
                WorkFilesWorkerEvent::UploadPrepared {
                    identity,
                    operation_id,
                    share_id,
                    parent_entry,
                    display_name,
                    local_file,
                    size,
                    sha256,
                    result,
                } => {
                    if self.in_flight_file_prep_op == Some(operation_id) {
                        self.in_flight_file_prep_op = None;
                    }
                    let expected = self.pending_file_ops.remove(&operation_id);
                    if !self.is_live_controller(&identity) {
                        drop(local_file);
                        continue;
                    }
                    let matches_op = matches!(
                        expected,
                        Some(ExpectedFileOp::PrepareUpload {
                            identity: exp_id,
                            share_id: exp_share,
                            parent_entry: exp_parent,
                        }) if exp_id == identity
                            && exp_share == share_id
                            && exp_parent == parent_entry
                    );
                    if !matches_op {
                        drop(local_file);
                        continue;
                    }
                    applied_any = true;
                    let still_allowed = hosts
                        .get(identity.host_id)
                        .and_then(|h| h.native.work.as_ref())
                        .is_some_and(|w| w.grants.can_files_write());
                    if !still_allowed {
                        drop(local_file);
                        launcher.toast(en(
                            "Upload cancelled because “Write files” is no longer on.",
                        ));
                        continue;
                    }
                    match result {
                        Ok(reply) => {
                            let Some(prep) = reply.upload else {
                                drop(local_file);
                                launcher.toast(en(
                                    "The host PrepareUpload reply did not include a reservation.",
                                ));
                                continue;
                            };
                            // H7: Reject mismatched share_id in host PrepareUpload reservation!
                            if prep.share_id != share_id {
                                drop(local_file);
                                launcher.toast(en(
                                    "The host PrepareUpload reservation did not match the approved share.",
                                ));
                                continue;
                            }
                            let Some(handle) = local_file else {
                                launcher.toast(en("Local upload handle was unavailable."));
                                continue;
                            };
                            if let Some(rt) = self
                                .runtime
                                .as_mut()
                                .filter(|r| r.host_id() == identity.host_id)
                                && let Err(err) = rt.start_direct_upload(
                                    &prep,
                                    display_name,
                                    handle,
                                    size,
                                    sha256,
                                )
                            {
                                launcher.toast(err);
                            }
                        }
                        Err(err) => {
                            drop(local_file);
                            launcher.toast(err);
                        }
                    }
                }
                WorkFilesWorkerEvent::ClipboardFilesPicked {
                    identity,
                    operation_id,
                    paths,
                } => {
                    let expected = self.pending_file_ops.remove(&operation_id);
                    if !self.is_live_controller(&identity) {
                        continue;
                    }
                    let matches_op = matches!(
                        expected,
                        Some(ExpectedFileOp::ClipboardFilePicker { identity: exp_id })
                            if exp_id == identity
                    );
                    if !matches_op {
                        continue;
                    }
                    if paths.is_empty() {
                        continue;
                    }
                    let still_allowed = hosts
                        .get(identity.host_id)
                        .and_then(|h| h.native.work.as_ref())
                        .is_some_and(|w| {
                            w.grants.can_clipboard_write() && w.grants.can_files_write()
                        });
                    if !still_allowed {
                        let msg = if hosts
                            .get(identity.host_id)
                            .and_then(|h| h.native.work.as_ref())
                            .is_some_and(|w| !w.grants.can_clipboard_write())
                        {
                            en("Requires “Write clipboard” on the PC.")
                        } else {
                            en("Uploading files requires “Write files” on this PC.")
                        };
                        if let Some(work) = hosts
                            .get_mut(identity.host_id)
                            .and_then(|h| h.native.work.as_mut())
                        {
                            work.status_notice = Some(msg.to_owned());
                        }
                        launcher.toast(msg);
                        continue;
                    }
                    // Queue this exact attachment's explicit selection now; `pump_file_transfer_queue`
                    // waits for the clipboard route to finish negotiating before opening/hashing the
                    // file, and rejects it if the route is refused or any grant is revoked.
                    applied_any = true;
                    for path in paths {
                        self.pending_file_queue
                            .push_back(QueuedFileTransferOp::ClipboardUpload {
                                identity: identity.clone(),
                                local_path: path,
                            });
                    }
                }
                WorkFilesWorkerEvent::ClipboardUploadPrepared {
                    identity,
                    operation_id,
                    display_name,
                    local_file,
                    size,
                    sha256,
                    result,
                } => {
                    if self.in_flight_file_prep_op == Some(operation_id) {
                        self.in_flight_file_prep_op = None;
                    }
                    let expected = self.pending_file_ops.remove(&operation_id);
                    if !self.is_live_controller(&identity) {
                        drop(local_file);
                        continue;
                    }
                    let matches_op = matches!(
                        expected,
                        Some(ExpectedFileOp::PrepareClipboardUpload { identity: exp_id })
                            if exp_id == identity
                    );
                    if !matches_op {
                        drop(local_file);
                        continue;
                    }
                    applied_any = true;
                    if let Err(err) = result {
                        drop(local_file);
                        if let Some(work) = hosts
                            .get_mut(identity.host_id)
                            .and_then(|h| h.native.work.as_mut())
                        {
                            work.status_notice = Some(err.clone());
                        }
                        launcher.toast(err);
                        continue;
                    }
                    let still_allowed = hosts
                        .get(identity.host_id)
                        .and_then(|h| h.native.work.as_ref())
                        .is_some_and(|w| {
                            w.grants.can_clipboard_write() && w.grants.can_files_write()
                        });
                    if !still_allowed {
                        drop(local_file);
                        let msg =
                            en("Upload cancelled. Permission to send clipboard files was revoked.");
                        if let Some(work) = hosts
                            .get_mut(identity.host_id)
                            .and_then(|h| h.native.work.as_mut())
                        {
                            work.status_notice = Some(msg.to_owned());
                        }
                        launcher.toast(msg);
                        continue;
                    }
                    if !self.runtime.as_ref().is_some_and(|rt| {
                        rt.host_id() == identity.host_id && rt.clipboard_file_upload_ready()
                    }) {
                        drop(local_file);
                        let msg = en(
                            "The upload stopped when the second desktop clipboard disconnected.",
                        );
                        if let Some(work) = hosts
                            .get_mut(identity.host_id)
                            .and_then(|h| h.native.work.as_mut())
                        {
                            work.status_notice = Some(msg.to_owned());
                        }
                        launcher.toast(msg);
                        continue;
                    }
                    let Some(handle) = local_file else {
                        launcher.toast(en("Local upload handle was unavailable."));
                        continue;
                    };
                    let entry = ClipboardFileEntry {
                        share: 1,
                        source: operation_id.max(1),
                        version: 1,
                        size,
                        sha256,
                        name: display_name,
                    };
                    let started = self
                        .runtime
                        .as_mut()
                        .filter(|r| r.host_id() == identity.host_id)
                        .map(|rt| rt.start_clipboard_upload(&entry, handle));
                    match started {
                        Some(Ok(_)) => {
                            if let Some(work) = hosts
                                .get_mut(identity.host_id)
                                .and_then(|h| h.native.work.as_mut())
                            {
                                work.status_notice = None;
                            }
                        }
                        Some(Err(err)) => {
                            if let Some(work) = hosts
                                .get_mut(identity.host_id)
                                .and_then(|h| h.native.work.as_mut())
                            {
                                work.status_notice = Some(err.clone());
                            }
                            launcher.toast(err);
                        }
                        None => {
                            launcher.toast(en("Your connection to the second desktop expired."));
                        }
                    }
                }
                WorkFilesWorkerEvent::DownloadPublished {
                    identity,
                    operation_id,
                    transfer_id,
                    result,
                } => {
                    let cancel_key = (identity.clone(), operation_id);
                    let expected = self.pending_file_ops.remove(&operation_id);
                    if !self.is_live_controller(&identity) {
                        self.active_publish_cancels.remove(&cancel_key);
                        if let Ok(published_path) = result {
                            files::remove_staging_file(&published_path);
                        }
                        continue;
                    }
                    if !matches!(
                        expected,
                        Some(ExpectedFileOp::PublishDownload {
                            identity: exp_id,
                            transfer_id: exp_tid,
                        }) if exp_id == identity && exp_tid == transfer_id
                    ) {
                        self.active_publish_cancels.remove(&cancel_key);
                        if let Ok(published_path) = result {
                            files::remove_staging_file(&published_path);
                        }
                        continue;
                    }
                    self.active_publish_cancels.remove(&cancel_key);
                    applied_any = true;
                    if let Some(rt) = self
                        .runtime
                        .as_mut()
                        .filter(|r| r.host_id() == identity.host_id)
                    {
                        if let Err(ref err) = result {
                            launcher.toast(err.clone());
                        }
                        rt.complete_download_publish(transfer_id, result);
                    }
                }
            }
        }
        applied_any
    }

    fn trigger_clean_files_relist(&mut self, host_id: u64, share_id: u64, hosts: &mut Hosts) {
        let Some(entry) = self.hosts.get_mut(&host_id) else {
            return;
        };
        let Some(ticket) = entry.ticket.clone() else {
            return;
        };
        if let Ok(req) = build_validated_files_request(
            &mut entry.request_ids,
            &ticket.attachment_token,
            ticket.generation,
            FilesOperation::ListShares {},
        ) {
            let _ = self.send_api_request(host_id, WorkApiRequest::Files(req), hosts);
        }
        if let Some(entry) = self.hosts.get_mut(&host_id)
            && let Ok(req) = build_validated_files_request(
                &mut entry.request_ids,
                &ticket.attachment_token,
                ticket.generation,
                FilesOperation::ListDirectory {
                    share: share_id,
                    parent_entry: None,
                    cursor: None,
                },
            )
        {
            let _ = self.send_api_request(host_id, WorkApiRequest::Files(req), hosts);
        }
    }

    /// H4: Dispatches the next queued file transfer ONLY when no `Stat`/`PrepareUpload`
    /// is in flight and the runtime has no active `RWFT` transfer on the wire.
    /// If a prior bound wire transfer was cancelled (`needs_transport_reset == true`) and
    /// more transfers are queued, initiates a clean `Disconnect` -> `Resume` transport reset
    /// so queued transfers advance cleanly without colliding with the host's wire slot!
    fn pump_file_transfer_queue(&mut self, launcher: &mut Launcher, hosts: &mut Hosts) -> bool {
        if self.in_flight_file_prep_op.is_some() || self.pending_file_transport_reset.is_some() {
            return false;
        }
        let (busy, needs_reset, has_presented) = {
            let Some(rt) = self.runtime.as_mut() else {
                return false;
            };
            (
                rt.has_active_file_transfer() || rt.has_in_flight_rwbn(),
                rt.needs_transport_reset(),
                rt.has_presented_frame(),
            )
        };
        if busy {
            return false;
        }
        if needs_reset {
            if self.pending_file_queue.is_empty() {
                return false;
            }
            return self.begin_file_transport_reset(launcher, hosts);
        }
        // H4: Scan queued transfers by index so a post-reset `ClipboardDownload` waiting for a
        // fresh matching host clipboard offer (or initial owner frame presentation receipt)
        // never fabricates a local offer and never blocks unrelated direct file transfers.
        let mut idx = 0usize;
        while idx < self.pending_file_queue.len() {
            let is_current = self.is_live_controller(self.pending_file_queue[idx].identity());
            if !is_current {
                self.pending_file_queue.remove(idx);
                continue;
            }
            match &self.pending_file_queue[idx] {
                QueuedFileTransferOp::DirectDownload { .. } => {
                    let Some(QueuedFileTransferOp::DirectDownload {
                        identity,
                        share_id,
                        entry_id,
                        name,
                    }) = self.pending_file_queue.remove(idx)
                    else {
                        break;
                    };
                    if self.start_stat_for_download(identity, share_id, entry_id, name, hosts) {
                        return true;
                    }
                }
                QueuedFileTransferOp::DirectUpload { .. } => {
                    let Some(QueuedFileTransferOp::DirectUpload {
                        identity,
                        share_id,
                        parent_entry,
                        local_path,
                    }) = self.pending_file_queue.remove(idx)
                    else {
                        break;
                    };
                    if self.spawn_upload_for_path(
                        identity,
                        share_id,
                        parent_entry,
                        local_path,
                        launcher,
                        hosts,
                    ) {
                        return true;
                    }
                }
                QueuedFileTransferOp::ClipboardUpload { .. } => {
                    let Some(QueuedFileTransferOp::ClipboardUpload {
                        identity,
                        local_path,
                    }) = self.pending_file_queue.get(idx).cloned()
                    else {
                        break;
                    };
                    let still_allowed = hosts
                        .get(identity.host_id)
                        .and_then(|h| h.native.work.as_ref())
                        .is_some_and(|w| {
                            w.grants.can_clipboard_write() && w.grants.can_files_write()
                        });
                    if !still_allowed {
                        self.pending_file_queue.remove(idx);
                        let msg =
                            en("Upload cancelled. Permission to send clipboard files was revoked.");
                        if let Some(work) = hosts
                            .get_mut(identity.host_id)
                            .and_then(|h| h.native.work.as_mut())
                        {
                            work.status_notice = Some(msg.to_owned());
                        }
                        launcher.toast(msg);
                        continue;
                    }
                    let route = self
                        .runtime
                        .as_ref()
                        .filter(|rt| rt.host_id() == identity.host_id)
                        .map(|rt| {
                            (
                                rt.clipboard_file_upload_ready(),
                                rt.clipboard_file_upload_negotiating(),
                            )
                        });
                    match route {
                        Some((true, _)) => {}
                        Some((false, true)) => {
                            // Wait for the explicit upload clipboard route to finish negotiating
                            // before reading and hashing the selected local file.
                            idx += 1;
                            continue;
                        }
                        _ => {
                            // The live route was refused, closed, or retired while grants still
                            // looked allowed; drop this attachment's pending selections loudly
                            // and never read/export the files.
                            self.pending_file_queue.remove(idx);
                            self.pending_file_queue.retain(|op| {
                                !matches!(
                                    op,
                                    QueuedFileTransferOp::ClipboardUpload {
                                        identity: queued,
                                        ..
                                    } if queued == &identity
                                )
                            });
                            let msg = en("The second desktop clipboard is unavailable.");
                            if let Some(work) = hosts
                                .get_mut(identity.host_id)
                                .and_then(|h| h.native.work.as_mut())
                            {
                                work.status_notice = Some(msg.to_owned());
                            }
                            launcher.toast(msg);
                            continue;
                        }
                    }
                    self.pending_file_queue.remove(idx);
                    if self.spawn_clipboard_upload_for_path(identity, local_path, launcher, hosts) {
                        return true;
                    }
                }
                QueuedFileTransferOp::ClipboardDownload {
                    identity,
                    offer_id,
                    offer: saved_offer,
                    requires_fresh_host_offer,
                } => {
                    if !has_presented {
                        idx += 1;
                        continue;
                    }
                    let host_id = identity.host_id;
                    let files_read_allowed = hosts
                        .get(host_id)
                        .and_then(|h| h.native.work.as_ref())
                        .is_some_and(|w| w.grants.can_files_read());
                    if !files_read_allowed {
                        self.pending_file_queue.remove(idx);
                        continue;
                    }
                    let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id) else {
                        self.pending_file_queue.remove(idx);
                        continue;
                    };
                    // H4: Require an active real offer on the current clipboard route (never
                    // fabricating/restoring a pre-disconnect snapshot locally!).
                    let matched_offer = if *requires_fresh_host_offer {
                        rt.media_clipboard().find_matching_file_offer(
                            saved_offer.share,
                            saved_offer.source,
                            saved_offer.version,
                            saved_offer.size,
                            &saved_offer.sha256,
                        )
                    } else {
                        rt.media_clipboard().peek_file_offer(*offer_id).or_else(|| {
                            rt.media_clipboard().find_matching_file_offer(
                                saved_offer.share,
                                saved_offer.source,
                                saved_offer.version,
                                saved_offer.size,
                                &saved_offer.sha256,
                            )
                        })
                    };
                    let Some(fresh_offer) = matched_offer else {
                        if *requires_fresh_host_offer {
                            // Keep waiting until the host re-announces the matching clipboard
                            // offer on the reattached clipboard route.
                            idx += 1;
                        } else {
                            // Offer was declined or retired on the current connection.
                            self.pending_file_queue.remove(idx);
                        }
                        continue;
                    };
                    let _ = self.pending_file_queue.remove(idx);
                    match rt.start_clipboard_download(&fresh_offer, None) {
                        Ok(_) => {
                            // H8: `start_clipboard_download` placed the offer into `Negotiating`;
                            // `handle_file_negotiation_reply` promotes it to `Accepted` ONLY
                            // once the host confirms `RWBN` kind 7 (or `Failed` on rejection)!
                            return true;
                        }
                        Err(err) => {
                            launcher.toast(err);
                        }
                    }
                }
            }
        }
        false
    }

    /// H4: Initiates a clean `Disconnect` -> `Resume` file transport reset after a bound
    /// transfer cancellation so queued transfers advance automatically instead of stalling.
    fn begin_file_transport_reset(&mut self, launcher: &mut Launcher, hosts: &mut Hosts) -> bool {
        let Some(identity) = self.active_identity.clone() else {
            self.pending_file_queue.clear();
            return false;
        };
        let host_id = identity.host_id;
        let queued_ops: VecDeque<QueuedFileTransferOp> = self
            .pending_file_queue
            .drain(..)
            .filter(|op| op.identity() == &identity)
            .collect();
        if queued_ops.is_empty() {
            return false;
        }
        let Some(ticket) = self.hosts.get(&host_id).and_then(|e| e.ticket.clone()) else {
            self.revert_queued_clipboard_offers(&queued_ops);
            launcher.toast(en(
                "Transfer cancelled. Reattach before starting another file transfer.",
            ));
            return false;
        };
        let (expected_generation, expected_revision) = hosts
            .get(host_id)
            .and_then(|h| h.native.work.as_ref())
            .map(|w| (w.generation.max(ticket.generation), w.revision))
            .unwrap_or((ticket.generation.max(1), 0));
        let req_id = match self
            .hosts
            .get_mut(&host_id)
            .and_then(|e| e.request_ids.next_id().ok())
        {
            Some(id) => id,
            None => {
                self.revert_queued_clipboard_offers(&queued_ops);
                return false;
            }
        };
        let req = SessionRequest {
            attachment: ticket.attachment_token,
            generation: ticket.generation.max(1),
            request_id: req_id,
            expected_generation,
            expected_revision,
            action: SessionAction::Disconnect {},
        };
        if req.validate().is_ok()
            && self.send_api_request(host_id, WorkApiRequest::Session(req), hosts)
        {
            self.pending_file_transport_reset = Some(PendingFileTransportReset {
                host_id,
                generation: identity.generation,
                revision: expected_revision,
                stage: FileTransportResetStage::Disconnecting {
                    disconnect_request_id: req_id,
                },
                queued_ops,
            });
            return true;
        }
        self.revert_queued_clipboard_offers(&queued_ops);
        launcher.toast(en(
            "Transfer cancelled. Reattach before starting another file transfer.",
        ));
        false
    }

    fn revert_queued_clipboard_offers(&mut self, ops: &VecDeque<QueuedFileTransferOp>) {
        if let Some(rt) = self.runtime.as_mut() {
            for op in ops {
                if let QueuedFileTransferOp::ClipboardDownload { offer_id, .. } = op {
                    rt.media_clipboard_mut()
                        .set_file_offer_state(*offer_id, FileOfferState::Pending);
                }
            }
        }
    }

    fn abort_file_transport_reset(&mut self, launcher: &mut Launcher, notify: bool) {
        if let Some(reset) = self.pending_file_transport_reset.take() {
            self.revert_queued_clipboard_offers(&reset.queued_ops);
            if notify {
                launcher.toast(en(
                    "Could not reset the file transfer connection; please reattach and try again.",
                ));
            }
        }
    }

    fn start_stat_for_download(
        &mut self,
        identity: AttachmentIdentity,
        share_id: u64,
        entry_id: u64,
        display_name: String,
        hosts: &Hosts,
    ) -> bool {
        let host_id = identity.host_id;
        let (Some(client_id), Some(host)) = (hosts.identity().cloned(), hosts.get(host_id)) else {
            return false;
        };
        let record = host.connect_record();
        let Some(entry) = self.hosts.get_mut(&host_id) else {
            return false;
        };
        let Some(ticket) = entry.ticket.clone() else {
            return false;
        };
        let Ok(req) = build_validated_files_request(
            &mut entry.request_ids,
            &ticket.attachment_token,
            ticket.generation,
            FilesOperation::Stat {
                share: share_id,
                entry: entry_id,
            },
        ) else {
            return false;
        };
        let op_id = self.alloc_file_op_id();
        self.pending_file_ops.insert(
            op_id,
            ExpectedFileOp::StatForDownload {
                identity: identity.clone(),
                share_id,
                entry_id,
            },
        );
        self.in_flight_file_prep_op = Some(op_id);
        let sent = self
            .files_worker
            .spawn_stat_for_download(StatForDownloadJob {
                target: files::FilesHostTarget {
                    host_id,
                    identity: client_id,
                    record,
                },
                attachment_identity: identity,
                operation_id: op_id,
                cancel: Arc::clone(&self.active_cancel),
                share_id,
                entry_id,
                display_name,
                request: req,
            });
        if !sent {
            self.pending_file_ops.remove(&op_id);
            self.in_flight_file_prep_op = None;
        }
        sent
    }

    fn enqueue_dropped_upload(
        &mut self,
        identity: AttachmentIdentity,
        path: PathBuf,
        launcher: &mut Launcher,
        hosts: &Hosts,
    ) {
        let host_id = identity.host_id;
        let Some(work) = hosts.get(host_id).and_then(|h| h.native.work.as_ref()) else {
            return;
        };
        if !work.grants.can_files_write() {
            launcher.toast(en("Uploading files requires “Write files” on this PC."));
            return;
        }
        // H7: Never silently redirect a dropped file to a different share if the active
        // share is read-only or unavailable!
        let target = if let Some(active_id) = work.file_browser.active_share_id {
            let active_share = work.shared_folders.iter().find(|s| s.share_id == active_id);
            let is_writable = !work.file_browser.active_share_read_only
                && active_share.is_some_and(|s| !s.read_only);
            if !is_writable {
                launcher.toast(en(
                    "The active shared folder is read-only. Select a writable share before dropping files.",
                ));
                return;
            }
            Some((active_id, work.file_browser.current_parent_entry()))
        } else {
            let writable: Vec<_> = work
                .shared_folders
                .iter()
                .filter(|s| !s.read_only && s.share_id != 0)
                .collect();
            if writable.len() == 1 {
                Some((writable[0].share_id, None))
            } else {
                None
            }
        };
        let Some((share_id, parent_entry)) = target else {
            launcher.toast(en(
                "Open or select a writable shared folder before dropping files.",
            ));
            return;
        };
        if !self.is_live_controller(&identity) {
            launcher.toast(en("Take control of the second desktop to transfer files."));
            return;
        }
        self.pending_file_queue
            .push_back(QueuedFileTransferOp::DirectUpload {
                identity,
                share_id,
                parent_entry,
                local_path: path,
            });
    }

    fn spawn_upload_for_path(
        &mut self,
        attachment_identity: AttachmentIdentity,
        share_id: u64,
        parent_entry: Option<u64>,
        local_path: PathBuf,
        launcher: &mut Launcher,
        hosts: &Hosts,
    ) -> bool {
        let host_id = attachment_identity.host_id;
        let (Some(identity), Some(host)) = (hosts.identity().cloned(), hosts.get(host_id)) else {
            launcher.toast(en("Client identity or paired PC is unavailable."));
            return false;
        };
        let entry = self.hosts.entry(host_id).or_default();
        let Some(ticket) = entry.ticket.as_ref() else {
            launcher.toast(en("Connect to the second desktop before uploading files."));
            return false;
        };
        let Ok(request_id) = entry.request_ids.next_id() else {
            return false;
        };
        let attachment = ticket.attachment_token.clone();
        let generation = ticket.generation;
        let op_id = self.alloc_file_op_id();
        self.pending_file_ops.insert(
            op_id,
            ExpectedFileOp::PrepareUpload {
                identity: attachment_identity.clone(),
                share_id,
                parent_entry,
            },
        );
        self.in_flight_file_prep_op = Some(op_id);
        let sent = self.files_worker.spawn_prepare_upload(PrepareUploadJob {
            target: files::FilesHostTarget {
                host_id,
                identity,
                record: host.connect_record(),
            },
            attachment_identity,
            operation_id: op_id,
            cancel: Arc::clone(&self.active_cancel),
            attachment,
            generation,
            request_id,
            share_id,
            parent_entry,
            local_path,
        });
        if !sent {
            self.pending_file_ops.remove(&op_id);
            self.in_flight_file_prep_op = None;
            launcher.toast(en("File upload worker queue is busy; try again shortly."));
        }
        sent
    }

    fn spawn_clipboard_upload_for_path(
        &mut self,
        attachment_identity: AttachmentIdentity,
        local_path: PathBuf,
        launcher: &mut Launcher,
        hosts: &mut Hosts,
    ) -> bool {
        let host_id = attachment_identity.host_id;
        if !self.is_live_controller(&attachment_identity) {
            return false;
        }
        let allowed = hosts
            .get(host_id)
            .and_then(|h| h.native.work.as_ref())
            .is_some_and(|w| w.grants.can_clipboard_write() && w.grants.can_files_write());
        if !allowed {
            let msg = en("Upload cancelled. Permission to send clipboard files was revoked.");
            if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                work.status_notice = Some(msg.to_owned());
            }
            launcher.toast(msg);
            return false;
        }
        let op_id = self.alloc_file_op_id();
        self.pending_file_ops.insert(
            op_id,
            ExpectedFileOp::PrepareClipboardUpload {
                identity: attachment_identity.clone(),
            },
        );
        self.in_flight_file_prep_op = Some(op_id);
        let sent = self
            .files_worker
            .spawn_prepare_clipboard_upload(PrepareClipboardUploadJob {
                attachment_identity,
                operation_id: op_id,
                cancel: Arc::clone(&self.active_cancel),
                local_path,
            });
        if !sent {
            self.pending_file_ops.remove(&op_id);
            self.in_flight_file_prep_op = None;
            launcher.toast(en("File upload worker queue is busy; try again shortly."));
        }
        sent
    }

    /// Routes one [`WebAuthnBannerAction`] (`Approve` / `Cancel`) from the
    /// `desktop-ui` RP ID confirmation banner directly into the active runtime.
    pub fn handle_webauthn_banner_action(
        &mut self,
        action: WebAuthnBannerAction,
        launcher: &mut Launcher,
    ) -> bool {
        let changed = match (self.runtime.as_mut(), action) {
            (Some(rt), WebAuthnBannerAction::Approve { ceremony_id }) => {
                rt.handle_webauthn_approve(ceremony_id)
            }
            (Some(rt), WebAuthnBannerAction::Cancel { ceremony_id }) => {
                rt.handle_webauthn_cancel(ceremony_id)
            }
            (None, _) => false,
        };
        let synced = self.sync_webauthn_banner(launcher);
        changed || synced
    }

    fn sync_webauthn_banner(&self, launcher: &mut Launcher) -> bool {
        let desired = self
            .runtime
            .as_ref()
            .map_or(CeremonyState::Idle, |rt| rt.webauthn_state().clone());
        if launcher.work_ui.webauthn_state() != &desired {
            launcher.work_ui.set_webauthn_state(desired);
            true
        } else {
            false
        }
    }

    fn sync_webauthn_access(&mut self, host_id: u64, hosts: &Hosts) {
        let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id) else {
            return;
        };
        let capability = self
            .hosts
            .get(&host_id)
            .is_some_and(|entry| entry.extras.capabilities.security_key);
        let granted = hosts
            .get(host_id)
            .and_then(|h| h.native.work.as_ref())
            .is_some_and(|work| work.grants.has_peripheral(PeripheralClass::SecurityKey));
        rt.sync_webauthn_policy(granted, capability);
    }

    /// Tells the PC this screen's size, as it asked with `match_screen`.
    fn match_screen(&mut self, host_id: u64, hosts: &mut Hosts, client_display: ClientDisplay) {
        let Some(work) = hosts.get(host_id).and_then(|h| h.native.work.clone()) else {
            return;
        };
        let entry = self.hosts.entry(host_id).or_default();
        let ticket = entry.ticket.as_ref();
        let ctx = DispatchContext {
            work: &work,
            attachment_token: ticket.map(|t| t.attachment_token.as_str()),
            attachment_generation: ticket.map(|t| t.generation),
            presentation_id: 1,
            client_display,
        };
        let asked = translate_intent(
            &mut entry.request_ids,
            &ctx,
            WorkIntent::MatchClientMonitors,
        );
        if let DispatchedWorkAction::Api(WorkApiRequest::Displays(request)) = asked {
            let request = WorkApiRequest::MatchScreen(request);
            let _ = self.send_api_request(host_id, request, hosts);
        }
    }

    /// Remembers the phase the PC reported while a start, resume or watch is on its way, for the
    /// answer and for Cancel. False when none is.
    fn note_phase_before_start(&mut self, host_id: u64, phase: WorkSessionPhase) -> bool {
        let Some(entry) = self.hosts.get_mut(&host_id) else {
            return false;
        };
        let mut starting = false;
        for pending in entry.pending_session_requests.values_mut() {
            if starts_session(&pending.action) {
                pending.previous_phase = Some(phase);
                starting = true;
            }
        }
        starting
    }

    /// Immediately cancels any in-flight start/resume/watch for `host_id`, restores the previous
    /// phase, and aborts the HTTP socket so the host stops without waiting for a timeout.
    pub fn cancel_pending_start(&mut self, host_id: u64, hosts: &mut Hosts) {
        let mut restored_phase = None;
        let mut cancelled_ids = Vec::new();
        if let Some(entry) = self.hosts.get_mut(&host_id) {
            let keys: Vec<u64> = entry
                .pending_session_requests
                .iter()
                .filter(|(_, pending)| starts_session(&pending.action))
                .map(|(&id, _)| id)
                .collect();
            for req_id in keys {
                if let Some(pending) = entry.pending_session_requests.remove(&req_id) {
                    if restored_phase.is_none() {
                        restored_phase = pending.previous_phase;
                    }
                    cancelled_ids.push(req_id);
                }
            }
        }
        if self
            .latest_attach_request
            .is_some_and(|(id, req)| id == host_id && cancelled_ids.contains(&req))
        {
            self.latest_attach_request = None;
        }
        for req_id in cancelled_ids {
            hosts.cancel_workstation_session(host_id, req_id);
        }
        if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
            && work.phase == WorkSessionPhase::Starting
        {
            work.phase = restored_phase.unwrap_or(WorkSessionPhase::Idle);
        }
    }

    pub fn dispatch_intent(
        &mut self,
        host_id: u64,
        intent: nightjar_desktop_ui::ui::work::WorkIntent,
        launcher: &mut Launcher,
        hosts: &mut Hosts,
        client_display: ClientDisplay,
    ) {
        if matches!(intent, WorkIntent::CancelStart) {
            self.cancel_pending_start(host_id, hosts);
            return;
        }
        if !hosts.offers_workstation_control(host_id) {
            if let Some(host) = hosts.get_mut(host_id) {
                host.native.work = None;
            }
            launcher.toast(en(
                "This PC does not currently offer second desktop control.",
            ));
            return;
        }
        let Some(work_snapshot) = hosts.get(host_id).and_then(|h| h.native.work.clone()) else {
            if matches!(
                intent,
                nightjar_desktop_ui::ui::work::WorkIntent::RefreshStatus
            ) {
                let _ = hosts.refresh_workstation_status(host_id);
            }
            return;
        };

        let entry = self.hosts.entry(host_id).or_default();
        let active_ticket = entry.ticket.as_ref();
        let presentation_id = self
            .runtime
            .as_ref()
            .filter(|rt| rt.host_id() == host_id)
            .map_or(1, |rt| rt.stamp().presentation.raw());
        let ctx = DispatchContext {
            work: &work_snapshot,
            attachment_token: active_ticket.map(|t| t.attachment_token.as_str()),
            attachment_generation: active_ticket.map(|t| t.generation),
            presentation_id,
            client_display,
        };

        let needs_file_control = matches!(
            intent,
            WorkIntent::RefreshSharedFolders
                | WorkIntent::BrowseSharedFolder { .. }
                | WorkIntent::BrowseDirectory { .. }
                | WorkIntent::DownloadSharedFile { .. }
                | WorkIntent::UploadFilesToShare { .. }
                | WorkIntent::UploadClipboardFile
                | WorkIntent::AcceptFileOffer { .. }
                | WorkIntent::ResumeTransfer { .. }
        );
        let needs_viewer_control = matches!(
            intent,
            WorkIntent::RefreshViewers
                | WorkIntent::InviteViewer { .. }
                | WorkIntent::RemoveViewer { .. }
        );
        let mut dispatch = translate_intent(&mut entry.request_ids, &ctx, intent);
        // The grants in a status response also describe potential permissions
        // for viewers. Only this live ticket may start a picker or file request.
        if (needs_file_control || needs_viewer_control)
            && !matches!(dispatch, DispatchedWorkAction::RefusedLocally(_))
        {
            let identity = active_ticket
                .map(|t| AttachmentIdentity::from_ticket(host_id, self.attachment_epoch, t));
            if !identity.as_ref().is_some_and(|id| {
                id.generation == work_snapshot.generation && self.is_live_controller(id)
            }) {
                let reason = if needs_viewer_control {
                    en("Connect to the second desktop first.")
                } else {
                    en("Take control of the second desktop to transfer files.")
                };
                dispatch = DispatchedWorkAction::RefusedLocally(reason.to_owned());
            }
        }
        match dispatch {
            DispatchedWorkAction::Api(api) => {
                let leaving = self.note_leaving(host_id, &api);
                let dispatched = self.send_api_request(host_id, api, hosts);
                if !dispatched && let Some(request_id) = leaving {
                    self.leaving_failed(host_id, request_id);
                }
                if !dispatched
                    && let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                {
                    apply_error(work, en("This PC isn’t responding to the second desktop."));
                }
            }
            DispatchedWorkAction::Local(local) => {
                self.apply_local_action(host_id, local, launcher, hosts);
            }
            DispatchedWorkAction::RefusedLocally(message) => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    work.status_notice = Some(message.clone());
                }
                launcher.toast(message);
            }
        }
    }

    /// Remembers that `request` leaves the attached Work, and returns its number.
    fn note_leaving(&mut self, host_id: u64, request: &WorkApiRequest) -> Option<u64> {
        let WorkApiRequest::Session(req) = request else {
            return None;
        };
        let identity = self
            .active_identity
            .as_ref()
            .filter(|identity| identity.host_id == host_id)?;
        let handed_over = matches!(req.action, SessionAction::Handoff {});
        // Without control of its own, this device asks for it with a handoff.
        let leaves = matches!(
            req.action,
            SessionAction::Disconnect {} | SessionAction::End { .. }
        ) || (handed_over && self.is_live_controller(identity));
        if !leaves {
            return None;
        }
        self.leaving = Some(Leaving {
            host_id,
            request_id: req.request_id,
            handed_over,
            failed: false,
        });
        Some(req.request_id)
    }

    fn leaving_failed(&mut self, host_id: u64, request_id: u64) {
        if let Some(leaving) = self.leaving.as_mut()
            && (leaving.host_id, leaving.request_id) == (host_id, request_id)
        {
            leaving.failed = true;
        }
    }

    fn send_api_request(
        &mut self,
        host_id: u64,
        request: WorkApiRequest,
        hosts: &mut Hosts,
    ) -> bool {
        match request {
            WorkApiRequest::RefreshStatus => hosts.refresh_workstation_status(host_id),
            WorkApiRequest::Session(req) => {
                let req_id = req.request_id;
                let expected_generation = req.expected_generation;
                let expected_revision = req.expected_revision;
                let action = req.action.clone();
                let sent = hosts.workstation_session_async(host_id, req);
                if sent {
                    let previous_phase = if starts_session(&action) {
                        // A second request while one is on its way keeps the phase before both.
                        let earlier = self.hosts.get(&host_id).and_then(|entry| {
                            entry
                                .pending_session_requests
                                .values()
                                .find_map(|pending| pending.previous_phase)
                        });
                        hosts.get_mut(host_id).and_then(|h| {
                            let work = h.native.work.as_mut()?;
                            let prev =
                                std::mem::replace(&mut work.phase, WorkSessionPhase::Starting);
                            work.status_notice = None;
                            if prev == WorkSessionPhase::Starting {
                                earlier
                            } else {
                                Some(prev)
                            }
                        })
                    } else {
                        None
                    };
                    if is_attach_action(&action) {
                        self.latest_attach_request = Some((host_id, req_id));
                    }
                    let expected_identity = if is_attach_action(&action) {
                        self.active_identity.clone()
                    } else {
                        self.active_identity
                            .clone()
                            .filter(|id| id.host_id == host_id)
                    };
                    let expected_epoch = self.attachment_epoch;
                    self.hosts
                        .entry(host_id)
                        .or_default()
                        .pending_session_requests
                        .insert(
                            req_id,
                            PendingSessionRequest {
                                expected_identity,
                                expected_epoch,
                                expected_generation,
                                expected_revision,
                                action,
                                previous_phase,
                            },
                        );
                }
                sent
            }
            WorkApiRequest::Viewers(req) => {
                let pending = self
                    .active_identity
                    .as_ref()
                    .filter(|id| {
                        id.host_id == host_id
                            && id.generation == req.generation
                            && self.is_live_controller(id)
                    })
                    .map(|id| (req.request_id, id.clone()));
                let sent = hosts.workstation_viewers_async(host_id, req);
                if sent {
                    self.hosts.entry(host_id).or_default().pending_viewers = pending;
                }
                sent
            }
            WorkApiRequest::Displays(req) => hosts.workstation_displays_async(host_id, req),
            WorkApiRequest::MatchScreen(req) => hosts.workstation_screen_async(host_id, req),
            WorkApiRequest::Apps(req) => hosts.workstation_apps_async(host_id, req),
            WorkApiRequest::Manage(req) => hosts.workstation_manage_async(host_id, req),
            WorkApiRequest::Files(req) => {
                let Some(attachment_identity) = self
                    .active_identity
                    .clone()
                    .filter(|id| id.host_id == host_id)
                else {
                    return false;
                };
                let (Some(identity), Some(host)) = (hosts.identity().cloned(), hosts.get(host_id))
                else {
                    return false;
                };
                let record = host.connect_record();
                let cancel = Arc::clone(&self.active_cancel);
                match &req.operation {
                    FilesOperation::ListShares {} => {
                        let op_id = self.alloc_file_op_id();
                        self.pending_file_ops.insert(
                            op_id,
                            ExpectedFileOp::ListShares {
                                identity: attachment_identity.clone(),
                            },
                        );
                        if let Some(work) =
                            hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                        {
                            work.file_browser.loading = true;
                            work.file_browser.error = None;
                        }
                        let sent = self.files_worker.spawn_list_shares(
                            files::FilesHostTarget {
                                host_id,
                                identity,
                                record,
                            },
                            attachment_identity,
                            op_id,
                            cancel,
                            req,
                        );
                        if !sent {
                            self.pending_file_ops.remove(&op_id);
                        }
                        sent
                    }
                    FilesOperation::ListDirectory {
                        share,
                        parent_entry,
                        cursor,
                    } => {
                        let share_id = *share;
                        let parent = *parent_entry;
                        let cursor_clone = cursor.clone();
                        let expected_policy_revision = hosts
                            .get(host_id)
                            .and_then(|h| h.native.work.as_ref())
                            .map(|w| w.file_browser.policy_revision)
                            .filter(|&rev| rev != 0);
                        let op_id = self.alloc_file_op_id();
                        // H7: Prune any superseded ListDirectory operations and bind the single
                        // active browse operation + (share, parent, cursor) target strictly!
                        self.pending_file_ops
                            .retain(|_, op| !matches!(op, ExpectedFileOp::ListDirectory { .. }));
                        self.pending_file_ops.insert(
                            op_id,
                            ExpectedFileOp::ListDirectory {
                                identity: attachment_identity.clone(),
                                share_id,
                                parent_entry: parent,
                                cursor: cursor_clone.clone(),
                                expected_policy_revision,
                            },
                        );
                        if let Some(work) =
                            hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                        {
                            work.file_browser.loading = true;
                            work.file_browser.error = None;
                        }
                        let sent = self.files_worker.spawn_list_directory(ListDirectoryJob {
                            target: files::FilesHostTarget {
                                host_id,
                                identity,
                                record,
                            },
                            attachment_identity,
                            operation_id: op_id,
                            cancel,
                            share_id,
                            parent_entry: parent,
                            cursor: cursor_clone.clone(),
                            expected_policy_revision,
                            request: req,
                        });
                        if sent {
                            self.active_browse_op_id = Some(op_id);
                            self.active_browse_target = Some((share_id, parent, cursor_clone));
                        } else {
                            self.pending_file_ops.remove(&op_id);
                        }
                        sent
                    }
                    FilesOperation::Stat { .. } | FilesOperation::PrepareUpload { .. } => false,
                }
            }
            WorkApiRequest::Browser(req) => hosts.workstation_browser_async(host_id, req),
        }
    }

    fn apply_local_action(
        &mut self,
        host_id: u64,
        action: WorkLocalAction,
        launcher: &mut Launcher,
        hosts: &mut Hosts,
    ) {
        match action {
            WorkLocalAction::Browser(action) => self.browser_action(host_id, action, hosts),
            WorkLocalAction::SwitchPresentation(mode) => {
                self.begin_presentation_switch(host_id, mode, None, launcher, hosts);
            }
            WorkLocalAction::ConfirmDesktopSwitch {
                target,
                expected_generation,
                expected_revision,
                viewer_visit_ids,
                reauthorize_viewers,
            } => {
                self.begin_presentation_switch(
                    host_id,
                    target,
                    Some((
                        expected_generation,
                        expected_revision,
                        viewer_visit_ids,
                        reauthorize_viewers,
                    )),
                    launcher,
                    hosts,
                );
            }
            WorkLocalAction::SelectActiveDisplay { display_id } => {
                // B5: Apply the EXACT same confirmation + atomic host-confirmed path to single-monitor entry points!
                let target = PresentationMode::SingleMonitor { display_id };
                self.begin_presentation_switch(host_id, target, None, launcher, hosts);
            }
            WorkLocalAction::ReleaseInput => {
                if let Some(rt) = self.runtime.as_mut() {
                    let _ = rt.handle_release_input(&mut self.video_sink);
                    let _ = self.video_sink.flush_to_windows(rt.windows_mut());
                }
                self.pause_local_media();
                launcher.toast(en(
                    "This device stopped sending input to the second desktop.",
                ));
            }
            WorkLocalAction::TogglePinApp { app_id, pinned } => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                    && let Some(app) = work.apps.iter_mut().find(|a| a.app_id == app_id)
                {
                    app.pinned = pinned;
                }
            }
            WorkLocalAction::SetPeripheralRemembered {
                peripheral_id,
                remembered,
            } => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                    && let Some(dev) = work.peripherals.iter_mut().find(|p| p.id == peripheral_id)
                {
                    dev.remembered = remembered;
                }
            }
            WorkLocalAction::SetClipboardRead(enabled) => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    work.device_settings.clipboard_read_enabled =
                        enabled && work.grants.can_clipboard_read();
                }
                self.sync_clipboard_access(host_id, hosts);
            }
            WorkLocalAction::SetClipboardWrite(enabled) => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    work.device_settings.clipboard_write_enabled =
                        enabled && work.grants.can_clipboard_write();
                }
                self.sync_clipboard_access(host_id, hosts);
            }
            WorkLocalAction::SetNotifications(enabled) => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    work.device_settings.notifications_enabled =
                        enabled && work.grants.control && work.grants.notifications;
                }
            }
            WorkLocalAction::SetRememberIdentitiesOptIn(enabled) => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    work.device_settings.remember_identities_opt_in = enabled;
                }
            }
            WorkLocalAction::ToggleMicrophoneMute => {
                // H6: Bind mute to active attachment, synchronously stop/wipe SDL + adapter
                // buffers on mute, and revalidate all preconditions before unmuting!
                let Some(identity) = self
                    .active_identity
                    .as_ref()
                    .filter(|id| id.host_id == host_id)
                else {
                    self.mic_source.set_muted(true);
                    launcher.toast(en(
                        "Connect to the second desktop to change the microphone.",
                    ));
                    return;
                };
                let _ = identity;
                let (want_muted, mic_attached) = hosts
                    .get(host_id)
                    .and_then(|h| h.native.work.as_ref())
                    .map(|work| (!work.device_settings.mic_muted, work.microphone_attached()))
                    .unwrap_or((true, false));
                let confirmed_muted =
                    if let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id) {
                        match rt.set_microphone_muted(
                            self.mic_source.as_mut(),
                            want_muted,
                            mic_attached,
                        ) {
                            Ok(muted) => muted,
                            Err(err) => {
                                launcher.toast(err);
                                true
                            }
                        }
                    } else {
                        self.mic_source.set_muted(true);
                        true
                    };
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    work.device_settings.mic_muted = confirmed_muted;
                    work.recording_active = work.any_recording_active();
                }
            }
            WorkLocalAction::BrowseSharedFolder { folder_id } => {
                let share_id = hosts
                    .get(host_id)
                    .and_then(|h| h.native.work.as_ref())
                    .and_then(|w| {
                        w.shared_folders
                            .iter()
                            .find(|f| f.id == folder_id)
                            .map(|f| f.share_id)
                    })
                    .filter(|&id| id != 0)
                    .or_else(|| folder_id.parse::<u64>().ok().filter(|&id| id != 0));
                if let Some(share_id) = share_id
                    && let Some(entry) = self.hosts.get_mut(&host_id)
                    && let Some(ticket) = entry.ticket.clone()
                    && let Ok(req) = build_validated_files_request(
                        &mut entry.request_ids,
                        &ticket.attachment_token,
                        ticket.generation,
                        FilesOperation::ListDirectory {
                            share: share_id,
                            parent_entry: None,
                            cursor: None,
                        },
                    )
                {
                    let _ = self.send_api_request(host_id, WorkApiRequest::Files(req), hosts);
                }
            }
            WorkLocalAction::DownloadSharedFile {
                share_id,
                entry_id,
                name,
            } => {
                let Some(identity) = self
                    .active_identity
                    .clone()
                    .filter(|id| id.host_id == host_id)
                else {
                    launcher.toast(en(
                        "Connect to the second desktop before downloading files.",
                    ));
                    return;
                };
                // H4: Queue behind any active transfer rather than issuing overlapping Stat/RWFT.
                self.pending_file_queue
                    .push_back(QueuedFileTransferOp::DirectDownload {
                        identity,
                        share_id,
                        entry_id,
                        name,
                    });
                let _ = self.pump_file_transfer_queue(launcher, hosts);
            }
            WorkLocalAction::UploadClipboardFile => {
                let Some(identity) = self
                    .active_identity
                    .clone()
                    .filter(|id| id.host_id == host_id)
                else {
                    let msg = en("Connect to the second desktop before uploading files.");
                    if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                    {
                        work.status_notice = Some(msg.to_owned());
                    }
                    launcher.toast(msg);
                    return;
                };
                let grants = hosts
                    .get(host_id)
                    .and_then(|h| h.native.work.as_ref())
                    .map(|w| (w.grants.can_clipboard_write(), w.grants.can_files_write()));
                let msg = match grants {
                    Some((false, _)) => Some(en("Requires “Write clipboard” on the PC.")),
                    Some((_, false)) => {
                        Some(en("Uploading files requires “Write files” on this PC."))
                    }
                    None => Some(en(
                        "This PC does not currently offer second desktop control.",
                    )),
                    Some((true, true)) => None,
                };
                if let Some(msg) = msg {
                    if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                    {
                        work.status_notice = Some(msg.to_owned());
                    }
                    launcher.toast(msg);
                    return;
                }
                if !self
                    .runtime
                    .as_ref()
                    .is_some_and(|rt| rt.host_id() == host_id && rt.is_active())
                {
                    let msg = en("Connect to the second desktop before uploading files.");
                    if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                    {
                        work.status_notice = Some(msg.to_owned());
                    }
                    launcher.toast(msg);
                    return;
                }
                let op_id = self.alloc_file_op_id();
                self.pending_file_ops.insert(
                    op_id,
                    ExpectedFileOp::ClipboardFilePicker {
                        identity: identity.clone(),
                    },
                );
                self.sync_clipboard_access(host_id, hosts);
                let parent_win = self
                    .runtime
                    .as_ref()
                    .and_then(|rt| {
                        rt.windows()
                            .focused_visible_surface()
                            .and_then(|k| rt.windows().handle_for(k))
                            .and_then(|h| rt.windows().backend().raw_window(h))
                    })
                    .unwrap_or(std::ptr::null_mut());
                self.files_worker.open_clipboard_file_picker(
                    identity,
                    op_id,
                    Arc::clone(&self.active_cancel),
                    parent_win,
                );
            }
            WorkLocalAction::UploadFilesToShare {
                share_id,
                parent_entry,
            } => {
                let Some(identity) = self
                    .active_identity
                    .clone()
                    .filter(|id| id.host_id == host_id)
                else {
                    launcher.toast(en("Connect to the second desktop before uploading files."));
                    return;
                };
                let target = ApprovedUploadTarget {
                    share_id,
                    parent_entry,
                };
                let op_id = self.alloc_file_op_id();
                self.pending_file_ops.insert(
                    op_id,
                    ExpectedFileOp::FilePicker {
                        identity: identity.clone(),
                        target,
                    },
                );
                let parent_win = self
                    .runtime
                    .as_ref()
                    .and_then(|rt| {
                        rt.windows()
                            .focused_visible_surface()
                            .and_then(|k| rt.windows().handle_for(k))
                            .and_then(|h| rt.windows().backend().raw_window(h))
                    })
                    .unwrap_or(std::ptr::null_mut());
                self.files_worker.open_file_picker(
                    identity,
                    op_id,
                    target,
                    Arc::clone(&self.active_cancel),
                    parent_win,
                );
            }
            WorkLocalAction::AcceptFileOffer { offer_id } => {
                // H8: Keep offer actionable (`Pending` / `Failed`) until host confirms `RWBN` kind 7!
                let Some(identity) = self
                    .active_identity
                    .clone()
                    .filter(|id| id.host_id == host_id)
                else {
                    launcher.toast(en("Connect to the second desktop before accepting files."));
                    return;
                };
                let offer = self
                    .runtime
                    .as_ref()
                    .filter(|r| r.host_id() == host_id)
                    .and_then(|rt| rt.media_clipboard().peek_file_offer(offer_id));
                let Some(offer) = offer else {
                    launcher.toast(en("That file offer is no longer available."));
                    return;
                };
                if matches!(
                    offer.state,
                    FileOfferState::Negotiating | FileOfferState::Accepted
                ) {
                    return;
                }
                let already_queued = self.pending_file_queue.iter().any(|op| {
                    matches!(
                        op,
                        QueuedFileTransferOp::ClipboardDownload {
                            offer_id: id,
                            offer: queued_offer,
                            requires_fresh_host_offer,
                            ..
                        } if if *requires_fresh_host_offer {
                            queued_offer.share == offer.share
                                && queued_offer.source == offer.source
                                && queued_offer.version == offer.version
                                && queued_offer.size == offer.size
                                && queued_offer.sha256 == offer.sha256
                        } else {
                            *id == offer_id
                        }
                    )
                });
                if already_queued {
                    return;
                }
                if matches!(offer.state, FileOfferState::Failed { .. })
                    && let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id)
                {
                    rt.media_clipboard_mut()
                        .set_file_offer_state(offer_id, FileOfferState::Pending);
                }
                self.pending_file_queue
                    .push_back(QueuedFileTransferOp::ClipboardDownload {
                        identity,
                        offer_id,
                        offer,
                        requires_fresh_host_offer: false,
                    });
                let _ = self.pump_file_transfer_queue(launcher, hosts);
            }
            WorkLocalAction::DeclineFileOffer { offer_id } => {
                // H4: Capture offer wire tuple before declining so we purge ANY matching queued
                // ClipboardDownload from BOTH `pending_file_queue` AND `pending_file_transport_reset`!
                let declined_sig = self
                    .runtime
                    .as_ref()
                    .filter(|r| r.host_id() == host_id)
                    .and_then(|rt| rt.media_clipboard().peek_file_offer(offer_id))
                    .map(|o| (o.share, o.source, o.version, o.size, o.sha256));
                let matches_declined = |op: &QueuedFileTransferOp| match op {
                    QueuedFileTransferOp::ClipboardDownload {
                        identity,
                        offer_id: qid,
                        offer,
                        requires_fresh_host_offer,
                    } if identity.host_id == host_id => {
                        let matches_wire = declined_sig.is_some_and(|(sh, src, ver, sz, sha)| {
                            offer.share == sh
                                && offer.source == src
                                && offer.version == ver
                                && offer.size == sz
                                && offer.sha256 == sha
                        });
                        if *requires_fresh_host_offer {
                            matches_wire
                        } else {
                            *qid == offer_id || matches_wire
                        }
                    }
                    _ => false,
                };
                self.pending_file_queue.retain(|op| !matches_declined(op));
                if let Some(reset) = self
                    .pending_file_transport_reset
                    .as_mut()
                    .filter(|r| r.host_id == host_id)
                {
                    reset.queued_ops.retain(|op| !matches_declined(op));
                }
                if let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id) {
                    let _ = rt.media_clipboard_mut().decline_file_offer(offer_id);
                }
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    work.file_offers.retain(|o| o.offer_id != offer_id);
                }
            }
            WorkLocalAction::PauseTransfer { transfer_id } => {
                if let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id) {
                    let _ = rt.pause_file_transfer(transfer_id);
                }
            }
            WorkLocalAction::ResumeTransfer { transfer_id } => {
                // Explicit user click supplies fresh_consent = true (B3).
                if let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id)
                    && let Err(err) = rt.resume_file_transfer(transfer_id, true)
                {
                    launcher.toast(err);
                }
            }
            WorkLocalAction::CancelTransfer { transfer_id } => {
                // B4: Scope cancellation strictly to the current active attachment for `host_id`
                // so a reused `transfer_id` can NEVER cancel another host or attachment's worker!
                if let Some(active) = self
                    .active_identity
                    .clone()
                    .filter(|id| id.host_id == host_id)
                {
                    let keys: Vec<(AttachmentIdentity, u64)> = self
                        .active_publish_cancels
                        .iter()
                        .filter(|((id, _), (tid, _))| *id == active && *tid == transfer_id)
                        .map(|(k, _)| k.clone())
                        .collect();
                    for key in keys {
                        if let Some((_, job_cancel)) = self.active_publish_cancels.remove(&key) {
                            job_cancel.store(true, Ordering::SeqCst);
                        }
                    }
                }
                if let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id) {
                    let _ = rt.cancel_file_transfer(transfer_id);
                } else if let Some(detached) = self.detached_sessions.get_mut(&host_id) {
                    let cancelled = detached.cancel_file_transfer(transfer_id);
                    if cancelled {
                        let snapshots: Vec<_> = detached
                            .transfers
                            .values()
                            .map(files::ManagedFileTransfer::to_ui_model)
                            .collect();
                        if let Some(work) =
                            hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                            && work.transfers != snapshots
                        {
                            work.transfers = snapshots;
                        }
                    }
                }
                // H4: Advance queued transfers cleanly (initiating automatic Disconnect -> Resume
                // transport reset if a bound wire transfer was cancelled while more remain queued).
                let advanced = self.pump_file_transfer_queue(launcher, hosts);
                if !advanced
                    && self
                        .runtime
                        .as_ref()
                        .is_some_and(|rt| rt.host_id() == host_id && rt.needs_transport_reset())
                {
                    launcher.toast(en(
                        "Transfer cancelled. Reattach before starting another file transfer.",
                    ));
                }
            }
            WorkLocalAction::OpenWorkTab(tab) => {
                launcher.work_ui.select_tab(tab);
            }
            WorkLocalAction::RunConnectionDiagnostics => {
                let _ = hosts.refresh_workstation_status(host_id);
            }
            WorkLocalAction::RestoreWorkspace { .. } => {
                // H8: Honest refusal when no live workspace session exists; never fake success via refresh.
                let has_workspace = hosts
                    .get(host_id)
                    .is_some_and(|h| h.native.workspace.is_some());
                let msg = if has_workspace {
                    en("Use the Workspaces panel below to restore a saved workspace.")
                } else {
                    en("Take control of the second desktop to restore a saved workspace.")
                };
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    work.status_notice = Some(msg.to_owned());
                }
                launcher.toast(msg);
            }
            WorkLocalAction::CancelStart => {
                self.cancel_pending_start(host_id, hosts);
            }
            WorkLocalAction::SetQualityMode(_)
            | WorkLocalAction::SetBatterySaver(_)
            | WorkLocalAction::SetResourceProfile(_)
            | WorkLocalAction::ApplyCustomResourceCaps(_)
            | WorkLocalAction::CreateAppShortcut { .. }
            | WorkLocalAction::ApplySavedLayout { .. }
            | WorkLocalAction::ToggleDriveMount { .. } => {
                // H8: Refuse host-unsupported controls honestly instead of faking local mutation.
                let msg = en("This PC doesn’t support that control on the second desktop.");
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    work.status_notice = Some(msg.to_owned());
                }
                launcher.toast(msg);
            }
        }
    }

    /// B5: Atomic host-confirmed presentation switch (`SessionAction::SwitchPresentation`).
    /// Never mutates local presentation optimistically before the host returns
    /// `SessionReply::Ticket` with matching authoritative `ticket.scope` (`"desktop"` or
    /// `"apps"`), never ignores enqueue failures, and enforces viewer confirmation /
    /// audience continuity across ALL Desktop and Single-Monitor entry points.
    fn begin_presentation_switch(
        &mut self,
        host_id: u64,
        target: PresentationMode,
        confirmation: Option<(u64, u64, Vec<u64>, bool)>,
        launcher: &mut Launcher,
        hosts: &mut Hosts,
    ) {
        let Some(identity) = self
            .active_identity
            .clone()
            .filter(|id| id.host_id == host_id && id.role == WorkRole::Control)
        else {
            launcher.toast(en(
                "Take control of the second desktop to switch how it’s displayed.",
            ));
            return;
        };
        // B5: Serialize overlapping switches — never overwrite an in-flight SwitchPresentation!
        if self
            .pending_presentation_switch
            .as_ref()
            .is_some_and(|p| p.identity == identity)
        {
            let msg =
                en("A presentation switch is already in progress. Wait for the host to confirm.");
            if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                work.status_notice = Some(msg.to_owned());
            }
            launcher.toast(msg);
            return;
        }
        let Some(work) = hosts.get(host_id).and_then(|h| h.native.work.as_ref()) else {
            return;
        };
        let (wire_target, expected_scope) = match target {
            PresentationMode::AppWindows => {
                if !work.capabilities.multi_app {
                    launcher.toast(en(
                        "Multi-app window presentation is not advertised by this host.",
                    ));
                    return;
                }
                (PresentationTarget::Apps, "apps")
            }
            PresentationMode::Desktop | PresentationMode::SingleMonitor { .. } => {
                if !work.capabilities.desktop_presentation {
                    launcher.toast(en(
                        "Full Desktop presentation is not advertised by this host.",
                    ));
                    return;
                }
                (PresentationTarget::Desktop, "desktop")
            }
        };

        let current_gen = work.generation;
        let current_rev = work.revision;
        let non_self_viewers: Vec<(u64, String)> = work
            .viewers
            .iter()
            .filter(|v| !v.is_self)
            .map(|v| (v.visit_id, v.device.clone()))
            .collect();

        let (disconnect_viewers, reauthorize_viewers) = match wire_target {
            PresentationTarget::Apps => (false, Vec::new()),
            PresentationTarget::Desktop => match confirmation {
                None => {
                    if !non_self_viewers.is_empty() {
                        let msg = en(
                            "Confirm disconnecting active viewers before switching to Full Desktop.",
                        );
                        if let Some(work) =
                            hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                        {
                            work.status_notice = Some(msg.to_owned());
                        }
                        launcher.toast(msg);
                        return;
                    }
                    (false, Vec::new())
                }
                Some((exp_gen, exp_rev, confirmed_ids, reauthorize)) => {
                    let drift_msg = en("The list of viewers changed before you confirmed.");
                    if exp_gen != current_gen || exp_rev != current_rev {
                        if let Some(work) =
                            hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                        {
                            work.status_notice = Some(drift_msg.to_owned());
                        }
                        launcher.toast(drift_msg);
                        let _ = hosts.refresh_workstation_status(host_id);
                        self.request_viewers_refresh(host_id, hosts);
                        return;
                    }
                    let has_unresolved_visit_id = non_self_viewers.iter().any(|(vid, _)| *vid == 0);
                    let live_ids: BTreeSet<u64> =
                        non_self_viewers.iter().map(|(vid, _)| *vid).collect();
                    let confirmed_set: BTreeSet<u64> = confirmed_ids.iter().copied().collect();
                    if reauthorize {
                        if confirmed_ids.is_empty()
                            || confirmed_ids.len() > MAX_REAUTHORIZE_VIEWERS
                            || confirmed_ids.contains(&0)
                            || confirmed_set.len() != confirmed_ids.len()
                            || has_unresolved_visit_id
                            || live_ids != confirmed_set
                        {
                            if let Some(work) =
                                hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                            {
                                work.status_notice = Some(drift_msg.to_owned());
                            }
                            launcher.toast(drift_msg);
                            let _ = hosts.refresh_workstation_status(host_id);
                            self.request_viewers_refresh(host_id, hosts);
                            return;
                        }
                        let sorted: Vec<u64> = confirmed_set.into_iter().collect();
                        (false, sorted)
                    } else {
                        // B5: Never skip audience drift comparison on empty or unresolved live
                        // audiences! If viewers changed or any visit ID is unresolved, refuse
                        // cleanly and refresh status + viewers!
                        if has_unresolved_visit_id
                            || confirmed_ids.contains(&0)
                            || confirmed_set.len() != confirmed_ids.len()
                            || live_ids != confirmed_set
                        {
                            if let Some(work) =
                                hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                            {
                                work.status_notice = Some(drift_msg.to_owned());
                            }
                            launcher.toast(drift_msg);
                            let _ = hosts.refresh_workstation_status(host_id);
                            self.request_viewers_refresh(host_id, hosts);
                            return;
                        }
                        // Atomic host-enforced disconnect of all native + connected browser viewers.
                        (true, Vec::new())
                    }
                }
            },
        };

        let Some(ticket) = self.hosts.get(&host_id).and_then(|e| e.ticket.clone()) else {
            launcher.toast(en(
                "Connect to the second desktop to switch how it’s displayed.",
            ));
            return;
        };
        let Some(entry) = self.hosts.get_mut(&host_id) else {
            return;
        };
        let Ok(req_id) = entry.request_ids.next_id() else {
            return;
        };
        let action = SessionAction::SwitchPresentation {
            target: wire_target,
            disconnect_viewers,
            reauthorize_viewers,
        };
        let req = SessionRequest {
            attachment: ticket.attachment_token,
            generation: ticket.generation.max(1),
            request_id: req_id,
            expected_generation: current_gen,
            expected_revision: current_rev,
            action: action.clone(),
        };
        if req.validate().is_err() || !hosts.workstation_session_async(host_id, req) {
            let msg = en("Failed to request presentation switch from host; keeping current view.");
            if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                work.status_notice = Some(msg.to_owned());
            }
            launcher.toast(msg);
            return;
        }
        let expected_epoch = self.attachment_epoch;
        if let Some(entry) = self.hosts.get_mut(&host_id) {
            entry.pending_session_requests.insert(
                req_id,
                PendingSessionRequest {
                    expected_identity: Some(identity.clone()),
                    expected_epoch,
                    expected_generation: current_gen,
                    expected_revision: current_rev,
                    action: action.clone(),
                    previous_phase: None,
                },
            );
        }
        self.pending_presentation_switch = Some(PendingPresentationSwitch {
            identity,
            request_id: req_id,
            target,
            expected_scope,
            action,
        });
    }

    fn request_viewers_refresh(&mut self, host_id: u64, hosts: &mut Hosts) {
        let Some(entry) = self.hosts.get_mut(&host_id) else {
            return;
        };
        let Some(ticket) = entry.ticket.clone() else {
            return;
        };
        let Ok(request_id) = entry.request_ids.next_id() else {
            return;
        };
        let req = ViewersRequest {
            attachment: ticket.attachment_token,
            generation: ticket.generation.max(1),
            request_id,
            operation: ViewersOperation::List {},
        };
        if req.validate().is_ok() {
            let _ = self.send_api_request(host_id, WorkApiRequest::Viewers(req), hosts);
        }
    }

    fn commit_presentation_switch(
        &mut self,
        host_id: u64,
        target: PresentationMode,
        disconnect_viewers: bool,
        ticket: AttachmentTicket,
        hosts: &mut Hosts,
    ) {
        if let Some(entry) = self.hosts.get_mut(&host_id) {
            entry.ticket = Some(ticket.clone());
            entry.extras.ticket_scope = Some(ticket.scope.clone());
            if disconnect_viewers {
                // B5: Clear cached detailed viewers immediately so stale viewers never survive
                // across `Status` re-projection while the fresh `ViewersOperation::List` is in flight.
                entry.extras.viewers = None;
            }
        }
        if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
            work.presentation = target;
            if let PresentationMode::SingleMonitor { display_id } = target {
                work.active_display_id = Some(display_id);
            }
            if disconnect_viewers {
                work.viewers.retain(|v| v.is_self);
                work.sharing_active = !work.viewers.is_empty();
            }
            work.status_notice = None;
        }
        if let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id) {
            // B5: Synchronize BOTH runtime cached ticket/endpoint scope AND window presentation!
            rt.apply_confirmed_presentation_switch(target, ticket);
            if rt.has_host_video_tracks() {
                rt.request_video_renegotiation();
            }
        }
        if disconnect_viewers {
            self.request_viewers_refresh(host_id, hosts);
        }
    }

    fn sync_runtime_capabilities_and_peripherals(&mut self, host_id: u64, hosts: &Hosts) {
        let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id) else {
            return;
        };
        if let Some(entry) = self.hosts.get(&host_id) {
            rt.set_capabilities(entry.extras.capabilities);
        }
        if let Some(work) = hosts.get(host_id).and_then(|h| h.native.work.as_ref()) {
            let playback = work.grants.has_peripheral(PeripheralClass::Playback);
            let mic = work.grants.has_peripheral(PeripheralClass::Microphone)
                && work.microphone_attached();
            let tablet = work.grants.has_peripheral(PeripheralClass::Tablet);
            let current = work.generation == rt.stamp().generation && work.grants.can_control();
            rt.sync_file_grants(
                current && work.grants.can_files_read(),
                current && work.grants.can_files_write(),
            );
            rt.sync_peripheral_grants(playback, mic, tablet);
            let _ = rt.set_microphone_muted(
                self.mic_source.as_mut(),
                work.device_settings.mic_muted,
                work.microphone_attached(),
            );
        }
    }

    /// True while an explicit clipboard-file upload is picking, hashing, queued, or live on
    /// the current attachment.
    fn clipboard_file_upload_activity(&self, host_id: u64) -> bool {
        if !self
            .active_identity
            .as_ref()
            .is_some_and(|identity| identity.host_id == host_id)
        {
            return false;
        }
        self.pending_file_ops.values().any(|op| match op {
            ExpectedFileOp::ClipboardFilePicker { identity }
            | ExpectedFileOp::PrepareClipboardUpload { identity } => identity.host_id == host_id,
            _ => false,
        }) || self.pending_file_queue.iter().any(|op| {
            matches!(
                op,
                QueuedFileTransferOp::ClipboardUpload { identity, .. }
                    if identity.host_id == host_id
            )
        }) || self
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.host_id() == host_id && rt.has_clipboard_file_upload_activity())
    }

    fn sync_clipboard_access(&mut self, host_id: u64, hosts: &Hosts) {
        if !self
            .runtime
            .as_ref()
            .is_some_and(|r| r.host_id() == host_id)
        {
            return;
        }
        let Some(work) = hosts.get(host_id).and_then(|h| h.native.work.as_ref()) else {
            if let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id) {
                rt.teardown_os_clipboard(self.clipboard_backend.as_mut());
            }
            self.local_clipboard_dirty = false;
            return;
        };
        let auto_read =
            work.device_settings.clipboard_read_enabled && work.grants.can_clipboard_read();
        let auto_write =
            work.device_settings.clipboard_write_enabled && work.grants.can_clipboard_write();
        let file_read_grants = work.grants.can_clipboard_read() && work.grants.can_files_read();
        let file_write_grants = work.grants.can_clipboard_write() && work.grants.can_files_write();
        let upload_needed = file_write_grants && self.clipboard_file_upload_activity(host_id);
        // Clipboard-file offers/downloads need the read+files_read clipboard route without
        // ever publishing host clipboard text/images to the local OS clipboard when automatic
        // clipboard sync is off. Explicit uploads similarly negotiate write+files_write while
        // `set_os_clipboard_sync` keeps automatic OS clipboard export suppressed.
        let read = auto_read || file_read_grants;
        let write = auto_write || upload_needed;
        let access = nightjar_core::work_clipboard::Access {
            read,
            write,
            files_read: read && file_read_grants,
            files_write: write && file_write_grants,
        };
        let Some(rt) = self.runtime.as_mut().filter(|r| r.host_id() == host_id) else {
            return;
        };
        // When automatic clipboard sync is off but file grants still negotiate the route, keep
        // OS clipboard read/publish suppressed. Without file grants (or with the toggle on),
        // preserve the runtime's normal OS clipboard behavior for direct use/tests.
        let os_read_allowed = auto_read || !file_read_grants;
        let os_write_allowed = auto_write || !file_write_grants;
        rt.set_os_clipboard_sync(os_read_allowed, os_write_allowed);
        rt.sync_clipboard_grant(access);
        if !access.read && !access.write {
            rt.media_clipboard_mut().teardown();
            self.local_clipboard_dirty = false;
        }
        let allowed = work.grants.can_clipboard_read();
        if std::mem::replace(&mut self.clipboard_read_allowed, allowed) && !allowed {
            // The PC took the permission back. Turning the sync off here only ends the exchange.
            self.clipboard_backend.clear_session_state();
        }
    }

    /// Processes a [`WorkstationEvent`] answered by a background host worker.
    pub fn handle_event(
        &mut self,
        host_id: u64,
        reply: WorkstationEvent,
        launcher: &mut Launcher,
        hosts: &mut Hosts,
    ) {
        let offered = hosts.offers_workstation_control(host_id);
        let local_name = device_name();

        match reply {
            WorkstationEvent::Status(Ok(status)) => {
                let known_before = self.known_status_revision(host_id, hosts);
                if let Some((prev_gen, prev_rev)) = known_before
                    && status.generation == prev_gen
                    && status.revision < prev_rev
                {
                    // A delayed older status for the same generation must never roll back the
                    // monotonic revision or overwrite a newer route-confirmed snapshot.
                    return;
                }
                let entry = self.hosts.entry(host_id).or_default();
                entry.extras.capabilities = status.capabilities;
                // B5: Track authoritative status `(generation, revision)` watermark — using
                // `Option<(u64, u64)>` so an authoritative zero-generation ended/idle status is
                // NEVER confused with an unknown baseline — and clear cached detailed viewers
                // whenever status reports an empty audience or advances past cached Viewers!
                let previous_status = entry.latest_status.or(known_before);
                let status_is_newer = match previous_status {
                    None => true,
                    Some((prev_gen, prev_rev)) => {
                        status.generation != prev_gen || status.revision >= prev_rev
                    }
                };
                if status_is_newer {
                    entry.latest_status = Some((status.generation, status.revision));
                }
                if entry.own_visit.is_some() && status.controller == entry.own_visit {
                    self.leaving.take_if(|l| l.host_id == host_id && l.failed);
                }
                // The first entry only: a later one can belong to somebody who took over.
                if status_is_newer
                    && entry.own_visit.is_none()
                    && entry.extras.local_role == Some(WorkRole::Control)
                    && self
                        .runtime
                        .as_ref()
                        .is_some_and(|rt| rt.host_id() == host_id)
                {
                    entry.own_visit = status.controller.clone();
                }
                // Right after a lost connection the PC may not have noticed it yet and names this
                // device as before. The next check of the PC asks again.
                let nobody_else =
                    status.controller.is_none() || status.controller == entry.own_visit;
                let status_running = matches!(
                    status.phase,
                    nightjar_core::http::native_api::workstation::WorkPhase::Active
                        | nightjar_core::http::native_api::workstation::WorkPhase::Detached
                );
                if !status_running
                    || status.viewers.is_empty()
                    || entry.extras.viewers.as_ref().is_some_and(|v| {
                        v.generation != status.generation || v.revision < status.revision
                    })
                {
                    entry.extras.viewers = None;
                }
                if !status_running
                    || entry
                        .extras
                        .displays
                        .as_ref()
                        .is_some_and(|d| d.generation != status.generation)
                {
                    entry.extras.displays = None;
                }
                if !status_running
                    || entry
                        .extras
                        .apps
                        .as_ref()
                        .is_some_and(|a| a.generation != status.generation)
                {
                    entry.extras.apps = None;
                }
                if !status_running
                    || entry
                        .extras
                        .manage
                        .as_ref()
                        .is_some_and(|m| m.generation != status.generation)
                {
                    entry.extras.manage = None;
                }
                let mut next = {
                    let prev = hosts.get(host_id).and_then(|h| h.native.work.as_ref());
                    project_if_offered(offered, Some(&status), prev, &entry.extras, &local_name)
                };
                // What the PC says decides below; Starting is only what the player sees.
                let host_phase = next.as_ref().map(|work| work.phase);
                if let Some(work) = next.as_mut()
                    && matches!(
                        work.phase,
                        WorkSessionPhase::Idle
                            | WorkSessionPhase::Ended
                            | WorkSessionPhase::Detached
                    )
                    && self.note_phase_before_start(host_id, work.phase)
                {
                    work.phase = WorkSessionPhase::Starting;
                }
                if let Some(host) = hosts.get_mut(host_id) {
                    host.native.work = next;
                }
                // A detached controller has no live runtime to revoke. Do not retain
                // its handles through a host end, lost isolation or a different owner.
                if let Some(saved) = self.detached_sessions.get_mut(&host_id) {
                    // The host increments its revision when it prunes the visit.
                    // A generation step with a reset revision can be a new host run.
                    let continuous = previous_status.is_none_or(|(generation, revision)| {
                        if status.generation == generation {
                            status.revision >= revision
                        } else {
                            status.generation > generation && status.revision > revision
                        }
                    });
                    if offered
                        && continuous
                        && status.caller.control
                        && nobody_else
                        && matches!(
                            status.phase,
                            nightjar_core::http::native_api::workstation::WorkPhase::Detached
                                | nightjar_core::http::native_api::workstation::WorkPhase::Active
                        )
                        && saved.permits_generation(status.generation)
                        && hosts.get(host_id).zip(hosts.identity()).is_some_and(
                            |(host, identity)| {
                                saved.same_pairing(host_id, &host.connect_record(), identity)
                            },
                        )
                    {
                        saved.retain_granted_files(&status.caller);
                    } else {
                        self.detached_sessions.remove(&host_id);
                    }
                    self.clear_host_session_ui_snapshots(host_id, hosts);
                }
                if self.clipboard_kept_for == Some(host_id) && !status.caller.clipboard_read {
                    self.flush_local_media_teardown();
                }
                // If the host ended or blocked the workstation while we had a live runtime, tear down immediately.
                if self
                    .runtime
                    .as_ref()
                    .is_some_and(|rt| rt.host_id() == host_id)
                {
                    match host_phase {
                        Some(WorkSessionPhase::Ended | WorkSessionPhase::Idle) => {
                            // H1 + B2: Release toolbar GUI textures BEFORE destroying SDL renderers
                            // and close any open confirmation modal immediately!
                            launcher.work_ui.close_dialog();
                            self.abort_file_transport_reset(launcher, false);
                            self.release_toolbar_gui_renderer();
                            self.invalidate_active_attachment();
                            if let Some(mut rt) = self.runtime.take() {
                                let _ = rt.handle_host_ended(&mut self.video_sink);
                            }
                            self.detached_sessions.remove(&host_id);
                            self.flush_local_media_teardown();
                            self.clear_host_session_ui_snapshots(host_id, hosts);
                            if let Some(entry) = self.hosts.get_mut(&host_id) {
                                entry.ticket = None;
                                entry.extras.local_role = None;
                                entry.extras.ticket_scope = None;
                                entry.extras.displays = None;
                                entry.extras.apps = None;
                                entry.extras.viewers = None;
                                entry.extras.manage = None;
                                entry.last_video_display_layout = None;
                            }
                            self.sync_launcher_attachment(launcher);
                        }
                        Some(WorkSessionPhase::Blocked) => {
                            // H1 + B2: Release toolbar GUI textures BEFORE destroying SDL renderers
                            // and close any open confirmation modal immediately!
                            launcher.work_ui.close_dialog();
                            self.abort_file_transport_reset(launcher, false);
                            self.release_toolbar_gui_renderer();
                            self.invalidate_active_attachment();
                            if let Some(mut rt) = self.runtime.take() {
                                let _ = rt.handle_revocation(
                                    LossReason::IsolationLost,
                                    &mut self.video_sink,
                                );
                            }
                            self.detached_sessions.remove(&host_id);
                            self.flush_local_media_teardown();
                            self.clear_host_session_ui_snapshots(host_id, hosts);
                            if let Some(entry) = self.hosts.get_mut(&host_id) {
                                entry.ticket = None;
                                entry.extras.local_role = None;
                                entry.extras.ticket_scope = None;
                                entry.extras.displays = None;
                                entry.extras.apps = None;
                                entry.extras.viewers = None;
                                entry.extras.manage = None;
                                entry.last_video_display_layout = None;
                            }
                            self.sync_launcher_attachment(launcher);
                        }
                        _ => {
                            self.sync_runtime_capabilities_and_peripherals(host_id, hosts);
                            self.sync_clipboard_access(host_id, hosts);
                            self.sync_webauthn_access(host_id, hosts);
                        }
                    }
                }
                self.sync_webauthn_banner(launcher);
                // H4: Step 2 of automatic file-transfer transport reset: authoritative post-disconnect
                // status arrived with the host's incremented `revision` — now send `Resume` with
                // that fresh `expected_revision` (never reusing the stale pre-disconnect revision)!
                if let Some(mut reset) = self.pending_file_transport_reset.take_if(|r| {
                    r.host_id == host_id
                        && matches!(r.stage, FileTransportResetStage::RefreshingStatus)
                }) {
                    // Resume only from the post-disconnect status. The host refuses
                    // Resume while another controller or viewer keeps it active.
                    // Nobody comes back by itself after somebody locked the PC.
                    let can_resume = status_is_newer
                        && status.disconnected.is_none()
                        && status.revision > reset.revision
                        && status.phase
                            == nightjar_core::http::native_api::workstation::WorkPhase::Detached
                        && self.detached_sessions.get(&host_id).is_some_and(|session| {
                            session.generation == reset.generation
                                && session.permits_generation(status.generation)
                        });
                    reset.queued_ops.retain(|op| match op {
                        QueuedFileTransferOp::DirectDownload { .. } => {
                            status.caller.files_read && status.capabilities.files_download
                        }
                        QueuedFileTransferOp::DirectUpload { .. } => status.caller.files_write,
                        QueuedFileTransferOp::ClipboardUpload { .. } => {
                            status.caller.files_write && status.caller.clipboard_write
                        }
                        QueuedFileTransferOp::ClipboardDownload { .. } => {
                            status.caller.files_read && status.caller.clipboard_read
                        }
                    });
                    if !can_resume || reset.queued_ops.is_empty() {
                        self.pending_file_transport_reset = Some(reset);
                        self.abort_file_transport_reset(launcher, !can_resume);
                    } else {
                        let expected_generation = status.generation;
                        let expected_revision = status.revision;
                        let resume_req_id = self
                            .hosts
                            .get_mut(&host_id)
                            .and_then(|e| e.request_ids.next_id().ok());
                        let sent_resume = resume_req_id.is_some_and(|req_id| {
                            let req = SessionRequest {
                                attachment: String::new(),
                                generation: expected_generation,
                                request_id: req_id,
                                expected_generation,
                                expected_revision,
                                action: SessionAction::Resume {},
                            };
                            if req.validate().is_ok()
                                && self.send_api_request(
                                    host_id,
                                    WorkApiRequest::Session(req),
                                    hosts,
                                )
                            {
                                reset.stage = FileTransportResetStage::Resuming {
                                    resume_request_id: req_id,
                                };
                                reset.generation = expected_generation;
                                self.pending_file_transport_reset = Some(reset);
                                true
                            } else {
                                false
                            }
                        });
                        if !sent_resume {
                            launcher.toast(en(
                                "Could not reset the file transfer connection; please reattach and try again.",
                            ));
                        }
                    }
                }
            }
            WorkstationEvent::Status(Err(err)) => {
                if self.pending_file_transport_reset.as_ref().is_some_and(|r| {
                    r.host_id == host_id
                        && matches!(r.stage, FileTransportResetStage::RefreshingStatus)
                }) {
                    self.abort_file_transport_reset(launcher, true);
                }
                // STRICT GATE: If status fails, clear `host.native.work` when not yet populated,
                // or surface the truthful error without falling back.
                if !offered {
                    if let Some(host) = hosts.get_mut(host_id) {
                        host.native.work = None;
                    }
                } else if let Some(host) = hosts.get_mut(host_id)
                    && let Some(work) = host.native.work.as_mut()
                {
                    apply_error(work, &err);
                }
            }
            WorkstationEvent::Session {
                request_id: origin_req_id,
                action,
                result,
            } => match result {
                Ok(SessionReply::Ticket {
                    request_id, ticket, ..
                }) => {
                    if origin_req_id != 0 && request_id != origin_req_id {
                        return;
                    }
                    let pending = self
                        .hosts
                        .get_mut(&host_id)
                        .and_then(|e| e.pending_session_requests.remove(&request_id));
                    self.handle_session_ticket(
                        host_id, request_id, action, ticket, pending, launcher, hosts,
                    );
                }
                Ok(SessionReply::Refused {
                    request_id,
                    reason,
                    message,
                    code,
                }) => {
                    if origin_req_id != 0 && request_id != origin_req_id {
                        return;
                    }
                    self.leaving_failed(host_id, request_id);
                    let pending = self
                        .hosts
                        .get_mut(&host_id)
                        .and_then(|e| e.pending_session_requests.remove(&request_id));
                    let was_latest_attach =
                        self.latest_attach_request == Some((host_id, request_id));
                    if was_latest_attach {
                        self.latest_attach_request = None;
                    }
                    if self.pending_presentation_switch.as_ref().is_some_and(|p| {
                        p.identity.host_id == host_id && p.request_id == request_id
                    }) {
                        self.pending_presentation_switch = None;
                    }
                    let matched_reset =
                        self.pending_file_transport_reset.as_ref().is_some_and(|r| {
                            r.host_id == host_id
                                && matches!(
                                    r.stage,
                                    FileTransportResetStage::Disconnecting {
                                        disconnect_request_id: id
                                    } | FileTransportResetStage::Resuming {
                                        resume_request_id: id
                                    } if id == request_id
                                )
                        });
                    if matched_reset {
                        self.abort_file_transport_reset(launcher, true);
                    }
                    // B3: Require an exact matching, un-superseded pending request before
                    // mutating live state so a superseded/stale refusal can NEVER transition
                    // the current live session to `Blocked`!
                    let Some(pending) = pending.filter(|p| p.action == action) else {
                        return;
                    };
                    if !self.pending_request_is_current(host_id, &pending, was_latest_attach) {
                        return;
                    }
                    let mut toast = None;
                    if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                    {
                        if work.phase == WorkSessionPhase::Starting {
                            work.phase = pending.previous_phase.unwrap_or(WorkSessionPhase::Idle);
                        }
                        apply_refusal(work, reason, code.as_deref(), &message);
                        toast = work.status_notice.clone();
                    }
                    // B3: Correlate StaleAttachment refusal strictly to the active attachment!
                    let matches_active = self
                        .runtime
                        .as_ref()
                        .is_some_and(|rt| rt.host_id() == host_id)
                        && pending.expected_identity.is_some()
                        && pending.expected_identity == self.active_identity;
                    if reason == RefusalReason::StaleAttachment && matches_active {
                        launcher.work_ui.close_dialog();
                        self.abort_file_transport_reset(launcher, false);
                        self.teardown_host_session(host_id, Some(LossReason::Revoked));
                        self.clear_host_session_ui_snapshots(host_id, hosts);
                        self.sync_webauthn_banner(launcher);
                        self.sync_launcher_attachment(launcher);
                    } else if matches!(action, SessionAction::SwitchPresentation { .. })
                        && matches!(
                            reason,
                            RefusalReason::ConfirmRequired | RefusalReason::RevisionConflict
                        )
                    {
                        let _ = hosts.refresh_workstation_status(host_id);
                        self.request_viewers_refresh(host_id, hosts);
                    }
                    let toast = toast.unwrap_or_else(|| {
                        if message.trim().is_empty() {
                            projection::default_refusal_message(reason).to_owned()
                        } else {
                            message
                        }
                    });
                    launcher.toast(toast);
                }
                Ok(SessionReply::Unknown) => {
                    // B3: Match strictly by originating `origin_req_id` (NEVER by action alone)
                    // so a delayed `Unknown` for an invalidated request can NEVER consume a fresh
                    // same-action request!
                    let req_id = origin_req_id;
                    self.leaving_failed(host_id, req_id);
                    let Some(pending) = self
                        .hosts
                        .get_mut(&host_id)
                        .and_then(|e| e.pending_session_requests.remove(&req_id))
                        .filter(|p| p.action == action)
                    else {
                        return;
                    };
                    let was_latest_attach = self.latest_attach_request == Some((host_id, req_id));
                    if was_latest_attach {
                        self.latest_attach_request = None;
                    }
                    if matches!(action, SessionAction::SwitchPresentation { .. })
                        && self.pending_presentation_switch.as_ref().is_some_and(|p| {
                            p.identity.host_id == host_id && p.request_id == req_id
                        })
                    {
                        self.pending_presentation_switch = None;
                    }
                    if self.pending_file_transport_reset.as_ref().is_some_and(|r| {
                        r.host_id == host_id
                            && matches!(
                                r.stage,
                                FileTransportResetStage::Disconnecting {
                                    disconnect_request_id: id
                                } | FileTransportResetStage::Resuming {
                                    resume_request_id: id
                                } if id == req_id
                            )
                    }) {
                        self.abort_file_transport_reset(launcher, true);
                    }
                    if !self.pending_request_is_current(host_id, &pending, was_latest_attach) {
                        return;
                    }
                    let msg = en("The PC sent a reply that Nightjar couldn’t read.");
                    if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                    {
                        if work.phase == WorkSessionPhase::Starting {
                            work.phase = pending.previous_phase.unwrap_or(WorkSessionPhase::Idle);
                        }
                        apply_error(work, msg);
                    }
                    launcher.toast(msg);
                }
                Err(err) => {
                    // B3: Match strictly by originating `origin_req_id` (NEVER by action alone)
                    // so a delayed `Err` for an invalidated request can NEVER consume a fresh
                    // same-action request!
                    let req_id = origin_req_id;
                    self.leaving_failed(host_id, req_id);
                    let Some(pending) = self
                        .hosts
                        .get_mut(&host_id)
                        .and_then(|e| e.pending_session_requests.remove(&req_id))
                        .filter(|p| p.action == action)
                    else {
                        return;
                    };
                    let was_latest_attach = self.latest_attach_request == Some((host_id, req_id));
                    if was_latest_attach {
                        self.latest_attach_request = None;
                    }
                    if matches!(action, SessionAction::SwitchPresentation { .. })
                        && self.pending_presentation_switch.as_ref().is_some_and(|p| {
                            p.identity.host_id == host_id && p.request_id == req_id
                        })
                    {
                        self.pending_presentation_switch = None;
                    }
                    if self.pending_file_transport_reset.as_ref().is_some_and(|r| {
                        r.host_id == host_id
                            && matches!(
                                r.stage,
                                FileTransportResetStage::Disconnecting {
                                    disconnect_request_id: id
                                } | FileTransportResetStage::Resuming {
                                    resume_request_id: id
                                } if id == req_id
                            )
                    }) {
                        self.abort_file_transport_reset(launcher, true);
                    }
                    if !self.pending_request_is_current(host_id, &pending, was_latest_attach) {
                        return;
                    }
                    if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                    {
                        if work.phase == WorkSessionPhase::Starting {
                            work.phase = pending.previous_phase.unwrap_or(WorkSessionPhase::Idle);
                        }
                        if !err.trim().is_empty() {
                            apply_error(work, &err);
                        }
                    }
                    if !err.trim().is_empty() {
                        launcher.toast(err);
                    }
                }
            },
            WorkstationEvent::ScreenMatched(Err(())) => {}
            WorkstationEvent::Displays(Ok(displays))
            | WorkstationEvent::ScreenMatched(Ok(displays)) => {
                if !self.adopt_reply_revision(
                    host_id,
                    displays.generation,
                    displays.revision,
                    hosts,
                ) {
                    return;
                }
                let next_layout = display_geometry_layout(&displays);
                let prev_layout = self
                    .hosts
                    .get(&host_id)
                    .and_then(|e| e.last_video_display_layout.clone());
                let entry = self.hosts.entry(host_id).or_default();
                entry.extras.displays = Some(displays);
                self.reproject_from_extras(host_id, hosts);
                // B1: When authenticated video tracks are already live, compare strictly against
                // the previously recorded Displays baseline (never comparing monitor lists against
                // app-only tracks, never renegotiating twice, and never resetting retry attempts
                // on a redundant unchanged Displays refresh!).
                let live_tracks = self.runtime.as_ref().is_some_and(|r| {
                    r.host_id() == host_id && r.is_active() && r.has_host_video_tracks()
                });
                if live_tracks {
                    let geometry_changed = match prev_layout.as_ref() {
                        Some(prev) => prev != &next_layout,
                        None => self.initial_desktop_surfaces_differ_from(host_id, &next_layout),
                    };
                    if let Some(entry) = self.hosts.get_mut(&host_id) {
                        entry.last_video_display_layout = Some(next_layout);
                    }
                    if geometry_changed
                        && let Some(rt) = self.runtime.as_mut().filter(|r| {
                            r.host_id() == host_id && r.is_active() && r.has_host_video_tracks()
                        })
                    {
                        rt.request_video_renegotiation();
                    }
                } else if let Some(entry) = self.hosts.get_mut(&host_id) {
                    entry.last_video_display_layout = Some(next_layout);
                }
                self.name_work_windows(host_id, hosts);
            }
            WorkstationEvent::Displays(Err(err)) => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    apply_error(work, &err);
                }
            }
            WorkstationEvent::Apps(Ok(apps)) => {
                if !self.adopt_reply_revision(host_id, apps.generation, apps.revision, hosts) {
                    return;
                }
                let prev_running: BTreeSet<u64> = self
                    .hosts
                    .get(&host_id)
                    .and_then(|e| e.extras.apps.as_ref())
                    .map(|a| {
                        a.apps
                            .iter()
                            .filter(|app| {
                                app.state
                                    == nightjar_core::http::native_api::workstation::AppState::Running
                            })
                            .map(|app| app.app_id)
                            .collect()
                    })
                    .unwrap_or_default();
                let next_running: BTreeSet<u64> = apps
                    .apps
                    .iter()
                    .filter(|app| {
                        app.state == nightjar_core::http::native_api::workstation::AppState::Running
                    })
                    .map(|app| app.app_id)
                    .collect();
                let entry = self.hosts.entry(host_id).or_default();
                entry.extras.apps = Some(apps);
                self.reproject_from_extras(host_id, hosts);
                if prev_running != next_running
                    && let Some(rt) = self.runtime.as_mut().filter(|r| {
                        r.host_id() == host_id && r.is_active() && r.has_host_video_tracks()
                    })
                {
                    // B1: Renegotiate authenticated host video tracks when running apps change!
                    rt.request_video_renegotiation();
                }
                self.name_work_windows(host_id, hosts);
            }
            WorkstationEvent::Apps(Err(err)) => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    apply_error(work, &err);
                }
            }
            WorkstationEvent::Viewers(Ok(mut viewers)) => {
                let matching_controller = self
                    .hosts
                    .get_mut(&host_id)
                    .and_then(|entry| {
                        entry
                            .pending_viewers
                            .take_if(|(id, _)| *id == viewers.request_id)
                    })
                    .is_some_and(|(_, id)| {
                        id.generation == viewers.generation && self.is_live_controller(&id)
                    });
                let viewers_generation = viewers.generation;
                let viewers_revision = viewers.revision;
                let invitees = viewers.invitees.take();
                let (work_gen, work_rev) = hosts
                    .get(host_id)
                    .and_then(|h| h.native.work.as_ref())
                    .map_or((0, 0), |w| (w.generation, w.revision));
                let known_status = self.hosts.get(&host_id).and_then(|e| e.latest_status);
                let rev_fresh_vs_prev = self
                    .hosts
                    .get(&host_id)
                    .and_then(|e| e.extras.viewers.as_ref())
                    .is_none_or(|prev| {
                        prev.generation != viewers_generation || viewers_revision >= prev.revision
                    });
                // B5: Guard detailed Viewers replies strictly against authoritative Status
                // (`Some((status_gen, status_rev))`, INCLUDING zero-generation ended/idle status!)
                // AND last cached Viewers so an older delayed reply can NEVER repopulate an empty
                // ended session or overwrite a newer audience!
                let fresh_vs_status = match known_status {
                    Some((status_gen, status_rev)) => {
                        let effective_rev = if work_gen == status_gen {
                            work_rev.max(status_rev)
                        } else {
                            status_rev
                        };
                        viewers_generation == status_gen && viewers_revision >= effective_rev
                    }
                    None => {
                        work_gen == 0
                            || (viewers_generation == work_gen && viewers_revision >= work_rev)
                    }
                };
                if fresh_vs_status
                    && rev_fresh_vs_prev
                    && self.adopt_reply_revision(
                        host_id,
                        viewers_generation,
                        viewers_revision,
                        hosts,
                    )
                {
                    if matching_controller
                        && let Some(work) =
                            hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                    {
                        use nightjar_desktop_ui::ui::work::ViewerChoices;
                        work.viewer_choices = match invitees {
                            Some(devices) => ViewerChoices::Devices(devices),
                            None => ViewerChoices::Manual,
                        };
                    }
                    if let Some(entry) = self.hosts.get_mut(&host_id) {
                        entry.extras.viewers = Some(viewers);
                    }
                    self.reproject_from_extras(host_id, hosts);
                }
            }
            WorkstationEvent::Viewers(Err(err)) => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    apply_error(work, &err);
                }
            }
            WorkstationEvent::Manage(Ok(manage)) => {
                if !self.adopt_reply_revision(host_id, manage.generation, manage.revision, hosts) {
                    return;
                }
                let entry = self.hosts.entry(host_id).or_default();
                entry.extras.manage = Some(manage);
                self.reproject_from_extras(host_id, hosts);
                self.sync_runtime_capabilities_and_peripherals(host_id, hosts);
            }
            WorkstationEvent::Manage(Err(err)) => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    apply_error(work, &err);
                }
            }
            WorkstationEvent::Browser { request_id, result } => {
                self.browser_reply(host_id, request_id, result, hosts);
            }
        }
    }

    fn pending_request_is_current(
        &self,
        host_id: u64,
        pending: &PendingSessionRequest,
        was_latest_attach: bool,
    ) -> bool {
        if is_attach_action(&pending.action) {
            was_latest_attach
                && pending.expected_epoch == self.attachment_epoch
                && pending.expected_identity == self.active_identity
        } else {
            let current_host_identity = self
                .active_identity
                .clone()
                .filter(|id| id.host_id == host_id);
            pending.expected_epoch == self.attachment_epoch
                && pending.expected_identity == current_host_identity
        }
    }

    /// B1: Used ONLY when no prior `WorkstationEvent::Displays` baseline has been recorded
    /// yet for this attachment (`last_video_display_layout.is_none()`). Never compares
    /// monitor lists against application-only tracks (`AppWindows` or authenticated app
    /// tracks), and never treats missing `SurfaceKind::Monitor` tracks as a diff!
    fn initial_desktop_surfaces_differ_from(
        &self,
        host_id: u64,
        layout: &[DisplayGeometryKey],
    ) -> bool {
        let Some(rt) = self
            .runtime
            .as_ref()
            .filter(|r| r.host_id() == host_id && r.is_active())
        else {
            return false;
        };
        if matches!(rt.windows().presentation(), PresentationMode::AppWindows)
            || rt.has_authenticated_app_tracks()
        {
            return false;
        }
        let Some(snapshot) = rt.controller().snapshot() else {
            return false;
        };
        let explicit_monitors: Vec<_> = snapshot
            .surfaces
            .iter()
            .filter(|s| s.kind == nightjar_policy::workstation::windows::SurfaceKind::Monitor)
            .collect();
        if !explicit_monitors.is_empty() {
            if explicit_monitors.len() != layout.len() {
                return true;
            }
            return layout.iter().any(|d| {
                !explicit_monitors.iter().any(|s| {
                    s.key.window.raw() == d.id
                        && s.bounds.x == d.x
                        && s.bounds.y == d.y
                        && s.bounds.width == d.width
                        && s.bounds.height == d.height
                        && s.scale_pct == d.scale_pct
                })
            });
        }
        // Host-authenticated desktop `work_video` tracks carry `SurfaceKind::Application`;
        // only compare tracks whose window ID matches a reported display ID so unrelated
        // app-only tracks never trigger spurious display diffs.
        for d in layout {
            if let Some(surface) = snapshot
                .surfaces
                .iter()
                .find(|s| s.key.window.raw() == d.id)
                && (surface.bounds.x != d.x
                    || surface.bounds.y != d.y
                    || surface.bounds.width != d.width
                    || surface.bounds.height != d.height
                    || surface.scale_pct != d.scale_pct)
            {
                return true;
            }
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_session_ticket(
        &mut self,
        host_id: u64,
        request_id: u64,
        action: SessionAction,
        ticket: AttachmentTicket,
        pending: Option<PendingSessionRequest>,
        launcher: &mut Launcher,
        hosts: &mut Hosts,
    ) {
        // Disconnect / caller-release Handoff / Restart / End tear down ONLY if
        // correlated to an exact pending request & live attachment identity (B3).
        // A handoff that returns a fresh controller ticket is an attach below.
        if matches!(
            action,
            SessionAction::Disconnect {}
                | SessionAction::Restart { .. }
                | SessionAction::End { .. }
        ) || (matches!(action, SessionAction::Handoff {}) && is_released_handoff_ticket(&ticket))
        {
            let Some(pending) = pending.filter(|p| p.action == action) else {
                return;
            };
            let targets_active_runtime = self
                .runtime
                .as_ref()
                .is_some_and(|rt| rt.host_id() == host_id)
                && pending.expected_identity.is_some()
                && pending.expected_identity == self.active_identity;

            let is_reset_disconnect = matches!(action, SessionAction::Disconnect {})
                && self.pending_file_transport_reset.as_ref().is_some_and(|r| {
                    r.host_id == host_id
                        && matches!(
                            r.stage,
                            FileTransportResetStage::Disconnecting {
                                disconnect_request_id
                            } if disconnect_request_id == request_id
                        )
                });

            if targets_active_runtime {
                // H1 + B2: Release renderer-owned GUI textures BEFORE destroying SDL renderers
                // and close any open confirmation dialog immediately!
                launcher.work_ui.close_dialog();
                if !is_reset_disconnect {
                    self.abort_file_transport_reset(launcher, false);
                }
                self.release_toolbar_gui_renderer();
                self.invalidate_active_attachment();
                if let Some(mut rt) = self.runtime.take() {
                    match action {
                        SessionAction::Disconnect {} => {
                            let _ = rt.handle_disconnect(&mut self.video_sink);
                            if let Some(detached) = rt.into_detached_session() {
                                self.detached_sessions.insert(host_id, detached);
                            }
                        }
                        SessionAction::Handoff {} => {
                            let _ = rt.handle_handoff(&mut self.video_sink);
                            self.detached_sessions.remove(&host_id);
                        }
                        SessionAction::Restart { .. } | SessionAction::End { .. } => {
                            let _ = rt.handle_host_ended(&mut self.video_sink);
                            self.detached_sessions.remove(&host_id);
                        }
                        _ => {}
                    }
                }
                if is_reset_disconnect {
                    self.flush_local_media_lost(host_id);
                } else {
                    self.flush_local_media_teardown();
                }
                self.sync_webauthn_banner(launcher);
                self.clear_host_session_ui_snapshots(host_id, hosts);
                if let Some(entry) = self.hosts.get_mut(&host_id) {
                    entry.ticket = None;
                    entry.extras.local_role = None;
                    entry.extras.ticket_scope = None;
                    if matches!(
                        action,
                        SessionAction::Restart { .. } | SessionAction::End { .. }
                    ) {
                        entry.extras.displays = None;
                        entry.extras.apps = None;
                        entry.extras.viewers = None;
                        entry.extras.manage = None;
                    }
                    entry.last_video_display_layout = None;
                }
                self.sync_launcher_attachment(launcher);
            } else if pending.expected_identity.is_none() {
                // Request was sent while detached (e.g. End/Restart from detached Overview).
                if !matches!(action, SessionAction::Disconnect {}) {
                    self.detached_sessions.remove(&host_id);
                }
                if self.clipboard_kept_for == Some(host_id) {
                    self.flush_local_media_teardown();
                }
                self.clear_host_session_ui_snapshots(host_id, hosts);
                if let Some(entry) = self.hosts.get_mut(&host_id) {
                    entry.ticket = None;
                    entry.extras.local_role = None;
                    entry.extras.ticket_scope = None;
                    if matches!(
                        action,
                        SessionAction::Restart { .. } | SessionAction::End { .. }
                    ) {
                        entry.extras.displays = None;
                        entry.extras.apps = None;
                        entry.extras.viewers = None;
                        entry.extras.manage = None;
                    }
                    entry.last_video_display_layout = None;
                }
            } else {
                // Delayed reply for an already-replaced attachment: discard without disturbing
                // the newer live session!
                return;
            }

            // H4: Step 2 of automatic file-transfer transport reset: Disconnect succeeded, and
            // the host increments its revision when pruning the disconnected visit. Refresh
            // authoritative `GET /workstation/status` FIRST so `SessionAction::Resume` sends the
            // host's fresh post-disconnect revision instead of the stale pre-disconnect revision!
            if is_reset_disconnect && let Some(mut reset) = self.pending_file_transport_reset.take()
            {
                reset.stage = FileTransportResetStage::RefreshingStatus;
                self.pending_file_transport_reset = Some(reset);
                if !hosts.refresh_workstation_status(host_id) {
                    self.abort_file_transport_reset(launcher, true);
                }
                return;
            }

            let _ = hosts.refresh_workstation_status(host_id);
            return;
        }

        if matches!(action, SessionAction::SwitchPresentation { .. }) {
            // B5: Atomic presentation switch preserves the live runtime & attachment!
            // Commit local presentation ONLY if the reply correlates strictly to our exact
            // pending request, live attachment identity, and authoritative `ticket.scope`.
            let Some(pending) = pending.filter(|p| p.action == action) else {
                return;
            };
            let matched = self
                .pending_presentation_switch
                .take_if(|p| p.identity.host_id == host_id && p.request_id == request_id);
            if let Some(ps) = matched {
                let pending_matches = pending.expected_identity.as_ref() == Some(&ps.identity);
                let ticket_identity =
                    AttachmentIdentity::from_ticket(host_id, ps.identity.attachment_epoch, &ticket);
                if self.is_current_identity(&ps.identity)
                    && ps.action == action
                    && pending_matches
                    && ticket.role == WireRole::Control
                    && ticket_identity == ps.identity
                    && ticket.scope == ps.expected_scope
                    && self
                        .runtime
                        .as_ref()
                        .is_some_and(|rt| rt.accepts_presentation_switch(ps.target, &ticket))
                {
                    let disconnect_viewers = matches!(
                        ps.action,
                        SessionAction::SwitchPresentation {
                            disconnect_viewers: true,
                            ..
                        }
                    );
                    self.commit_presentation_switch(
                        host_id,
                        ps.target,
                        disconnect_viewers,
                        ticket,
                        hosts,
                    );
                } else {
                    let msg =
                        en("Host returned an unexpected presentation scope; keeping current view.");
                    if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut())
                    {
                        work.status_notice = Some(msg.to_owned());
                    }
                    launcher.toast(msg);
                }
            }
            let _ = hosts.refresh_workstation_status(host_id);
            return;
        }

        // B3: Start / Resume / Watch / Continue here handoff MUST match an exact live
        // pending request, current epoch, exact expected_identity, AND be the latest
        // un-superseded attach request! Discard any stale/uncorrelated/superseded ticket
        // cleanly WITHOUT displacing the newer live session!
        let Some(pending) = pending.filter(|p| p.action == action) else {
            return;
        };
        if self.latest_attach_request != Some((host_id, request_id))
            || pending.expected_epoch != self.attachment_epoch
            || pending.expected_identity != self.active_identity
        {
            return;
        }
        self.latest_attach_request = None;

        let resume = matches!(action, SessionAction::Resume {});
        if (resume
            && (ticket.generation != pending.expected_generation
                || ticket.role != WireRole::Control))
            || self
                .detached_sessions
                .get(&host_id)
                .is_some_and(|saved| saved.retired_token(&ticket))
        {
            self.abort_file_transport_reset(launcher, true);
            return;
        }
        // A Start after the last device left can also resume an existing
        // workstation. A fresh Start (generation zero) never inherits state.
        let retained = self.detached_sessions.get(&host_id).is_some_and(|saved| {
            ticket.role == WireRole::Control
                && matches!(action, SessionAction::Start {} | SessionAction::Resume {})
                && ticket.generation == pending.expected_generation
                && saved.matches_owner(&ticket)
                && self
                    .hosts
                    .get(&host_id)
                    .and_then(|entry| entry.latest_status)
                    == Some((pending.expected_generation, pending.expected_revision))
                && hosts
                    .get(host_id)
                    .and_then(|h| h.native.work.as_ref())
                    .is_some_and(|work| {
                        // This request itself shows Starting; what was there before counts.
                        let phase = if work.phase == WorkSessionPhase::Starting {
                            pending.previous_phase
                        } else {
                            Some(work.phase)
                        };
                        work.grants.can_control()
                            && work.generation == ticket.generation
                            && (phase == Some(WorkSessionPhase::Detached)
                                || (!resume
                                    && phase == Some(WorkSessionPhase::Active)
                                    && saved.generation == ticket.generation))
                    })
        });

        // H4: Check whether this Resume ticket completes an automatic file transport reset.
        let completed_reset = self.pending_file_transport_reset.take_if(|r| {
            r.host_id == host_id
                && matches!(
                    r.stage,
                    FileTransportResetStage::Resuming { resume_request_id }
                        if resume_request_id == request_id
                )
        });
        if completed_reset.is_none() {
            self.abort_file_transport_reset(launcher, false);
        }

        // Start, Resume, or Watch: tear down any prior runtime cleanly FIRST (closing open
        // modals B2, releasing GUI textures BEFORE SDL renderers go away H1, and cancelling
        // all prior workers B2).
        launcher.work_ui.close_dialog();
        self.release_toolbar_gui_renderer();
        self.invalidate_active_attachment();
        self.sync_launcher_attachment(launcher);
        if let Some(mut old) = self.runtime.take() {
            let old_host = old.host_id();
            let _ = old.handle_disconnect(&mut self.video_sink);
            if let Some(detached) = old.into_detached_session() {
                self.detached_sessions.insert(old_host, detached);
            }
            self.clear_host_session_ui_snapshots(old_host, hosts);
        }
        if retained && self.clipboard_kept_for == Some(host_id) {
            // The same Work goes on, unless connecting fails.
            self.pause_local_media();
        } else {
            self.flush_local_media_teardown();
        }

        let (Some(identity), Some(host)) = (hosts.identity().cloned(), hosts.get(host_id)) else {
            launcher.toast(en("Client identity or paired PC is unavailable."));
            return;
        };
        let record = host.connect_record();
        let pc_name = host.display_name().to_owned();
        let window_end = self
            .hosts
            .get(&host_id)
            .is_some_and(|entry| entry.extras.capabilities.window_end);
        let connect_result =
            if let Some(detached) = self.detached_sessions.remove(&host_id).filter(|_| retained) {
                WorkSessionRuntime::reattach_from_ticket(
                    host_id,
                    detached,
                    ticket.clone(),
                    &record,
                    &identity,
                    SdlWindowBackend::new(),
                    window_end,
                )
            } else {
                WorkSessionRuntime::connect(
                    host_id,
                    ticket.clone(),
                    &record,
                    &identity,
                    SdlWindowBackend::new(),
                    window_end,
                )
                .map(|runtime| (runtime, false))
            };
        match connect_result {
            Ok((mut rt, resumed)) => {
                if let Some(entry) = self.hosts.get(&host_id) {
                    rt.set_capabilities(entry.extras.capabilities);
                }
                rt.windows_mut().name_pc(&pc_name);
                let role = projection::map_role(ticket.role);
                let can_control = role == WorkRole::Control;
                let initial_presentation = projection::presentation_mode_from_scope(&ticket.scope);
                let can_files = hosts
                    .get(host_id)
                    .and_then(|h| h.native.work.as_ref())
                    .is_some_and(|w| w.grants.can_files_read() || w.grants.can_files_write());
                let entry = self.hosts.entry(host_id).or_default();
                entry.ticket = Some(ticket.clone());
                entry.own_visit = None;
                entry.pending_viewers = None;
                entry.extras.local_role = Some(role);
                entry.extras.ticket_scope = Some(ticket.scope.clone());
                entry.extras.status_notice = None;
                entry.last_video_display_layout = None;
                let mut fetches = build_post_attach_fetches(
                    &mut entry.request_ids,
                    &ticket.attachment_token,
                    ticket.generation,
                    can_control,
                );
                if can_control
                    && can_files
                    && let Ok(req) = build_validated_files_request(
                        &mut entry.request_ids,
                        &ticket.attachment_token,
                        ticket.generation,
                        FilesOperation::ListShares {},
                    )
                {
                    fetches.push(WorkApiRequest::Files(req));
                }
                let epoch = self.attachment_epoch.saturating_add(1);
                self.attachment_epoch = epoch;
                self.active_cancel = Arc::new(AtomicBool::new(false));
                let new_identity = AttachmentIdentity::from_ticket(host_id, epoch, &ticket);
                self.active_identity = Some(new_identity.clone());
                self.runtime = Some(rt);
                self.clipboard_kept_for = None;
                self.leaving = None;
                self.sync_work_input_settings(launcher, hosts);
                self.sync_runtime_capabilities_and_peripherals(host_id, hosts);
                self.sync_clipboard_access(host_id, hosts);
                self.sync_webauthn_access(host_id, hosts);
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    // B5: Initialize presentation directly from the authoritative ticket scope
                    // ("apps" -> AppWindows, "desktop" -> Desktop), never hardcoding Desktop!
                    work.presentation = initial_presentation;
                    work.local_role = role;
                    work.viewer_choices = Default::default();
                    work.status_notice = None;
                }
                // H4: Rebind queued transfers onto the fresh attachment. Direct shared-folder
                // transfers dispatch immediately; queued clipboard downloads stay pending until the
                // host sends a fresh matching clipboard offer on the new clipboard route (never
                // fabricating a local offer snapshot!).
                if let Some(reset) = completed_reset
                    && resumed
                    && new_identity.host_id == reset.host_id
                    && new_identity.generation == reset.generation
                    && new_identity.role == WorkRole::Control
                {
                    for op in reset.queued_ops.into_iter().rev() {
                        self.pending_file_queue
                            .push_front(op.rebind_identity(new_identity.clone()));
                    }
                    let _ = self.pump_file_transfer_queue(launcher, hosts);
                }
                let _ = self.sync_runtime_ui_snapshots(launcher, hosts);
                self.sync_webauthn_banner(launcher);
                self.sync_launcher_attachment(launcher);
                let _ = hosts.refresh_workstation_status(host_id);
                for fetch in fetches {
                    let _ = self.send_api_request(host_id, fetch, hosts);
                }
                let match_screen = self
                    .hosts
                    .get(&host_id)
                    .is_some_and(|entry| entry.extras.capabilities.match_screen);
                if can_control && match_screen {
                    self.screen_wanted.clone_from(&self.active_identity);
                }
            }
            Err(err) => {
                if let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) {
                    apply_error(work, &err);
                }
                launcher.toast(err);
            }
        }
    }

    fn reproject_from_extras(&mut self, host_id: u64, hosts: &mut Hosts) {
        let Some(entry) = self.hosts.get(&host_id) else {
            return;
        };
        let Some(work) = hosts.get_mut(host_id).and_then(|h| h.native.work.as_mut()) else {
            return;
        };
        let running = matches!(
            work.phase,
            WorkSessionPhase::Active | WorkSessionPhase::Detached
        );
        work.local_role = if running {
            entry.extras.local_role.unwrap_or(WorkRole::None)
        } else {
            WorkRole::None
        };
        if let Some(displays) = entry
            .extras
            .displays
            .as_ref()
            .filter(|d| running && d.generation == work.generation)
        {
            let single_panel = !work.capabilities.multi_display && displays.displays.len() == 1;
            work.displays = displays
                .displays
                .iter()
                .enumerate()
                .map(|(i, d)| {
                    let mut entry = projection::work_display_to_entry(d, i);
                    if single_panel {
                        entry.normalize_single_panel();
                    } else {
                        entry.ensure_valid_dimensions();
                    }
                    entry
                })
                .collect();
        }
        if let Some(apps) = entry
            .extras
            .apps
            .as_ref()
            .filter(|a| running && a.generation == work.generation)
        {
            let existing: BTreeMap<u64, _> = work
                .apps
                .iter()
                .map(|a| (a.app_id, (a.name.clone(), a.category.clone(), a.pinned)))
                .collect();
            let can_shortcuts = work.capabilities.app_shortcuts;
            work.apps = apps
                .apps
                .iter()
                .map(|a| {
                    let (name, category, pinned) = existing
                        .get(&a.app_id)
                        .cloned()
                        .unwrap_or_else(|| (String::new(), String::new(), false));
                    nightjar_desktop_ui::ui::work::WorkAppEntry {
                        app_id: a.app_id,
                        name,
                        category,
                        pinned,
                        state: match a.state {
                            nightjar_core::http::native_api::workstation::AppState::Closed => {
                                nightjar_desktop_ui::ui::work::AppLaunchState::Closed
                            }
                            nightjar_core::http::native_api::workstation::AppState::Preparing => {
                                nightjar_desktop_ui::ui::work::AppLaunchState::Preparing
                            }
                            nightjar_core::http::native_api::workstation::AppState::Running => {
                                nightjar_desktop_ui::ui::work::AppLaunchState::Running
                            }
                            _ => nightjar_desktop_ui::ui::work::AppLaunchState::Uncertain,
                        },
                        presentation: a.presentation,
                        handoff:
                            nightjar_desktop_ui::ui::work::AppHandoffPolicy::SeparateInstanceOnly,
                        can_create_shortcut: can_shortcuts,
                    }
                })
                .collect();
        }
        if let Some(viewers) = &entry.extras.viewers
            && match entry.latest_status {
                Some((status_gen, status_rev)) => {
                    viewers.generation == status_gen && viewers.revision >= status_rev
                }
                None => {
                    work.generation == 0
                        || (viewers.generation == work.generation
                            && viewers.revision >= work.revision)
                }
            }
        {
            work.viewers = viewers
                .viewers
                .iter()
                .map(|v| nightjar_desktop_ui::ui::work::WorkMember {
                    visit_id: v.visit,
                    device: v.device.clone(),
                    role: projection::map_role(v.role),
                    // Display labels are neither unique nor stable; the ticket role is the
                    // only authoritative local participant identity.
                    is_self: false,
                    since_label: if v.since_unix_ms == 0 {
                        String::new()
                    } else {
                        en("Connected").to_owned()
                    },
                })
                .collect();
            work.sharing_active = !work.viewers.is_empty();
        }
        if let Some(manage) = entry
            .extras
            .manage
            .as_ref()
            .filter(|m| running && m.generation == work.generation)
        {
            work.processes = manage
                .processes
                .iter()
                .map(|p| {
                    let kind = match p.kind {
                        nightjar_core::http::native_api::workstation::ProcessKind::Worker => {
                            nightjar_desktop_ui::ui::work::WorkProcessKind::Worker
                        }
                        _ => nightjar_desktop_ui::ui::work::WorkProcessKind::App,
                    };
                    nightjar_desktop_ui::ui::work::WorkProcessEntry {
                        pid: p.pid,
                        created_unix_ms: p.created_unix_ms,
                        label: String::new(),
                        kind,
                        cpu_pct: None,
                        memory_mib: None,
                        can_terminate: work.grants.can_control()
                            && kind == nightjar_desktop_ui::ui::work::WorkProcessKind::App,
                    }
                })
                .collect();
            work.peripherals = manage
                .peripherals
                .iter()
                .filter_map(|p| {
                    let class = projection::map_peripheral_class(p.class)?;
                    Some(nightjar_desktop_ui::ui::work::WorkPeripheralDevice {
                        id: p.id,
                        class,
                        name: String::new(),
                        attached: p.attached,
                        active_recording: p.attached && class.is_recording_class(),
                        remembered: false,
                    })
                })
                .collect();
            work.recording_active = work.any_recording_active();
            work.terminal = match manage.terminal {
                Some(t) => nightjar_desktop_ui::ui::work::WorkTerminalState {
                    running: true,
                    app_id: Some(t.app_id),
                    note: None,
                },
                None => Default::default(),
            };
        }
    }

    /// Tears down any active runtime for `host_id` (e.g. host offline, unpaired, or revoked).
    pub fn teardown_host_session(&mut self, host_id: u64, loss: Option<LossReason>) {
        if self
            .runtime
            .as_ref()
            .is_some_and(|rt| rt.host_id() == host_id)
        {
            // H1: Release toolbar GUI textures BEFORE destroying SDL runtime/renderers!
            self.release_toolbar_gui_renderer();
            self.invalidate_active_attachment();
            if let Some(mut rt) = self.runtime.take() {
                if let Some(reason) = loss {
                    let _ = rt.handle_revocation(reason, &mut self.video_sink);
                    self.detached_sessions.remove(&host_id);
                } else {
                    let _ = rt.handle_disconnect(&mut self.video_sink);
                    if let Some(detached) = rt.into_detached_session() {
                        self.detached_sessions.insert(host_id, detached);
                    }
                }
            }
            self.flush_local_media_lost(host_id);
        } else if loss.is_some() {
            self.detached_sessions.remove(&host_id);
        }
        if let Some(entry) = self.hosts.get_mut(&host_id) {
            entry.ticket = None;
            entry.extras.local_role = None;
            entry.extras.ticket_scope = None;
            entry.last_video_display_layout = None;
            entry.pending_session_requests.clear();
            entry.pending_viewers = None;
        }
        if self
            .latest_attach_request
            .is_some_and(|(h, _)| h == host_id)
        {
            self.latest_attach_request = None;
        }
        if self
            .pending_file_transport_reset
            .as_ref()
            .is_some_and(|r| r.host_id == host_id)
        {
            self.pending_file_transport_reset = None;
        }
    }

    /// Like [`Self::poll_runtime`], additionally synchronizing `launcher.work_ui` immediately
    /// so transport loss closes any open launcher confirmation dialog on the exact same tick
    /// before the next launcher UI frame can render or emit a confirmation intent (B2).
    #[cfg(test)]
    pub fn poll_runtime_with_launcher(&mut self, launcher: &mut Launcher) -> bool {
        self.poll_runtime_with_launcher_suspending(launcher, &mut || {})
    }

    /// Like [`Self::poll_runtime_with_launcher`], calling `before_playback` strictly before
    /// Workstation opens or feeds its SDL playback sink whenever Work playback is enabled.
    pub(crate) fn poll_runtime_with_launcher_suspending(
        &mut self,
        launcher: &mut Launcher,
        before_playback: &mut dyn FnMut(),
    ) -> bool {
        let changed = self.poll_runtime_mode(false, before_playback).state_changed;
        self.sync_launcher_attachment(launcher);
        changed
    }

    /// Synchronizes Work UI readiness snapshots and the WebAuthn banner even after
    /// runtime teardown so unfocused launcher windows never show stale session state.
    pub fn sync_post_teardown_ui(&mut self, launcher: &mut Launcher, hosts: &mut Hosts) -> bool {
        let mut changed = self.sync_runtime_ui_snapshots(launcher, hosts);
        if self.sync_webauthn_banner(launcher) {
            changed = true;
        }
        changed
    }

    /// Pumps the live TLS `Channels` non-blockingly each launcher frame when attached:
    /// drains up to `MAX_CHANNEL_POLLS_PER_TICK` records (including `RWVD` video datagrams),
    /// delivers fresh 5 ms playback PCM to the dedicated SDL3 audio stream, synchronizes
    /// live OS clipboard within active grants, and presents dirty/cleared SDL3 windows.
    ///
    /// H1: Passes a `before_destroy` hook into `poll_channels_or_teardown_with_hook` so
    /// renderer-owned toolbar GUI textures are released STRICTLY BEFORE any SDL renderer is
    /// destroyed on transport loss OR video topology removal!
    ///
    /// Returns `true` when session lifecycle state changed (e.g. connection lost teardown).
    #[cfg(test)]
    pub fn poll_runtime(&mut self) -> bool {
        self.poll_runtime_mode(false, &mut || {}).state_changed
    }

    /// Media-only runtime pump for the launcher event loop between UI frames:
    /// drains Work TLS records, playback/microphone audio and decoded video
    /// without re-running slower UI/clipboard/file housekeeping on every tick,
    /// additionally reporting whether record draining stopped at the tick cap
    /// (`progressed`) so the event loop only sleeps when the socket drained empty.
    #[cfg(test)]
    pub fn poll_runtime_media_step(&mut self) -> WorkMediaPoll {
        self.poll_runtime_media_step_suspending(&mut || {})
    }

    /// Like [`Self::poll_runtime_media_step`], calling `before_playback` strictly before
    /// Workstation opens or feeds its SDL playback sink whenever Work playback is enabled.
    pub(crate) fn poll_runtime_media_step_suspending(
        &mut self,
        before_playback: &mut dyn FnMut(),
    ) -> WorkMediaPoll {
        self.poll_runtime_mode(true, before_playback)
    }

    fn poll_runtime_mode(
        &mut self,
        media_fast: bool,
        before_playback: &mut dyn FnMut(),
    ) -> WorkMediaPoll {
        if !media_fast {
            self.clipboard_backend.retry_clear(Instant::now());
            // Resuming is no longer offered: Work was ended, taken over or unpaired.
            if self
                .clipboard_kept_for
                .is_some_and(|host_id| !self.detached_sessions.contains_key(&host_id))
            {
                self.flush_local_media_teardown();
            }
        }
        let Some(rt) = self.runtime.as_mut() else {
            return WorkMediaPoll {
                state_changed: if media_fast {
                    self.pending_ui_state_changed
                } else {
                    std::mem::take(&mut self.pending_ui_state_changed)
                },
                progressed: false,
            };
        };
        let has_overlay = self.active_identity.is_some();
        let video_sink = &mut self.video_sink;
        video_sink.set_defer_focused_present(has_overlay);
        let toolbar_gui = &mut self.toolbar_gui;
        let toolbar_window = &mut self.toolbar_window;
        let toolbar_hovered = &mut self.toolbar_hovered;
        let mut release_if_destroyed = |destroying: &[NativeWindowId]| {
            if let Some(tb) = *toolbar_window
                && destroying.contains(&tb)
            {
                if let Some(gui) = toolbar_gui.as_mut() {
                    gui.release_renderer();
                }
                *toolbar_window = None;
                *toolbar_hovered = false;
            }
        };
        let mut state_changed = false;
        let mut torn_down = false;
        let mut polled_records = 0usize;
        let mut hit_drain_cap = false;
        let drain_started = Instant::now();
        for idx in 0..MAX_CHANNEL_POLLS_PER_TICK {
            if polled_records > 0 && drain_started.elapsed() >= MAX_CHANNEL_POLL_BUDGET {
                hit_drain_cap = true;
                break;
            }
            match rt.poll_channels_or_teardown_with_hook(video_sink, &mut release_if_destroyed) {
                Ok(Some(ev)) => {
                    polled_records += 1;
                    if matches!(
                        ev,
                        ChannelEvent::Bound(_)
                            | ChannelEvent::Stopped(_)
                            | ChannelEvent::Refused(_)
                    ) || matches!(
                        ev,
                        ChannelEvent::Received(ref route) if route.service() == Service::WebAuthn
                    ) {
                        state_changed = true;
                    }
                    if let ChannelEvent::Other(record) = ev {
                        rt.recycle_video(record);
                    }
                    if idx + 1 == MAX_CHANNEL_POLLS_PER_TICK {
                        hit_drain_cap = true;
                    }
                }
                Ok(None) => break,
                Err(_) => {
                    torn_down = true;
                    break;
                }
            }
        }
        if torn_down {
            self.video_sink.set_defer_focused_present(false);
            let _ = self.video_sink.take_deferred_surfaces();
            let _ = self.video_sink.take_presented_bare_video();
            let _ = self.video_sink.take_cleared_any();
            self.pending_deferred_surfaces.clear();
            // H1: Toolbar GUI textures were already released BEFORE SDL renderer destruction
            // inside `poll_channels_or_teardown_with_hook`; ensure handle is cleared idempotently.
            self.release_toolbar_gui_renderer();
            self.invalidate_active_attachment();
            if let Some(rt) = self.runtime.take() {
                let host_id = rt.host_id();
                if let Some(detached) = rt.into_detached_session() {
                    self.detached_sessions.insert(host_id, detached);
                }
                if let Some(entry) = self.hosts.get_mut(&host_id) {
                    entry.ticket = None;
                    entry.extras.local_role = None;
                    entry.extras.ticket_scope = None;
                    entry.last_video_display_layout = None;
                }
                self.flush_local_media_lost(host_id);
            }
            self.pending_ui_state_changed = media_fast;
            return WorkMediaPoll {
                state_changed: true,
                progressed: false,
            };
        }

        // H1: If a video renegotiation closed the toolbar window, clear stale toolbar handle!
        if let Some(tb_handle) = self.toolbar_window
            && self
                .runtime
                .as_ref()
                .is_none_or(|rt| rt.windows().backend().raw_window(tb_handle).is_none())
        {
            self.toolbar_window = None;
            self.toolbar_hovered = false;
            self.overlay_dirty = true;
        }

        if let Some(rt) = self.runtime.as_mut() {
            if !media_fast && rt.poll_webauthn() {
                state_changed = true;
            }
            if self.stream_audio_suppressed {
                let mut discarded =
                    nightjar_desktop_media::workstation::audio::NoopWorkAudioSink::default();
                let _ = rt.drain_audio_to_sink(Instant::now(), &mut discarded);
            } else {
                if rt.playback_audio_enabled() {
                    before_playback();
                }
                let _ = rt.drain_audio_to_sink(Instant::now(), self.audio_sink.as_mut());
            }
            let _ = rt.pump_microphone_from_source(self.mic_source.as_mut());
            if !media_fast {
                rt.pump_file_transfers();
                let local_clip = std::mem::take(&mut self.local_clipboard_dirty);
                rt.sync_clipboard_with_os(self.clipboard_backend.as_mut(), local_clip);
            }
            let _ = rt.drain_decoded_video(&mut self.video_sink);
            let _ = self.video_sink.flush_to_windows(rt.windows_mut());
        }
        self.video_sink.set_defer_focused_present(false);
        let deferred = self.video_sink.take_deferred_surfaces();
        let has_deferred = !deferred.is_empty();
        for surface in deferred {
            if !self.pending_deferred_surfaces.contains(&surface) {
                self.pending_deferred_surfaces.push(surface);
            }
        }
        let bare_video = self.video_sink.take_presented_bare_video();
        if self.video_sink.take_cleared_any() {
            self.overlay_dirty = true;
        }
        if has_deferred || bare_video {
            self.video_overlay_pending = true;
            if media_fast {
                // Composite the newly uploaded video frame and Work toolbar overlay
                // in a single `SDL_RenderPresent` pass.
                self.render_surfaces();
            }
        }
        if !media_fast && self.dispatch_pending_download_publishes() {
            state_changed = true;
        }
        let combined_state_changed = if media_fast {
            if state_changed {
                self.pending_ui_state_changed = true;
            }
            state_changed
        } else {
            state_changed | std::mem::take(&mut self.pending_ui_state_changed)
        };
        WorkMediaPoll {
            state_changed: combined_state_changed,
            progressed: hit_drain_cap,
        }
    }

    /// Whether `render_surfaces` painted recently; launcher frames use this to
    /// avoid double-compositing the toolbar right after a fast media present.
    pub fn rendered_surfaces_within(&self, age: Duration) -> bool {
        self.surface_render_at.is_some_and(|at| at.elapsed() < age)
    }

    /// Whether the Work surface/toolbar overlay genuinely needs a composite pass
    /// (avoiding unconditional 62–125 Hz idle redraws on static Work sessions).
    pub fn needs_surface_render(&self) -> bool {
        if self.video_overlay_pending || self.overlay_dirty || self.surface_render_at.is_none() {
            return true;
        }
        if let Some(rt) = self.runtime.as_ref() {
            let target = rt
                .windows()
                .focused_visible_surface()
                .and_then(|key| rt.windows().handle_for(key));
            if target.is_some() && target != self.toolbar_window {
                return true;
            }
        }
        if let Some(gui) = self.toolbar_gui.as_ref() {
            if gui.input_pending()
                || gui
                    .repaint_in(Duration::from_millis(16))
                    .is_some_and(|delay| delay.is_zero())
            {
                return true;
            }
            // Keep a slow 2 Hz fallback only while the unpinned toolbar is expanded so
            // its auto-hide timer still closes cleanly on a completely static desktop.
            if self.toolbar_window.is_some()
                && !self.toolbar.has_open_dialog()
                && self.toolbar.is_expanded(gui.ctx.input(|i| i.time))
                && !self.rendered_surfaces_within(Duration::from_millis(500))
            {
                return true;
            }
        }
        false
    }

    /// Flushes any dirty decoded Work frames or pending opaque-black clears onto
    /// the active multi-window SDL3 surfaces, and composites the compact,
    /// auto-hiding opaque [`WorkToolbar`] (zero stream-time blur) on the focused
    /// visible Work window. Returns the count of presented surfaces.
    pub fn render_surfaces(&mut self) -> usize {
        let Some(rt) = self.runtime.as_mut() else {
            return 0;
        };
        let focused_key = rt.windows().focused_visible_surface();
        let handle = focused_key.and_then(|key| rt.windows().handle_for(key));
        let has_overlay = handle.is_some() && self.active_identity.is_some();
        self.video_sink.set_defer_focused_present(has_overlay);
        let mut presented = self.video_sink.flush_to_windows(rt.windows_mut());
        self.video_sink.set_defer_focused_present(false);
        let mut deferred = std::mem::take(&mut self.pending_deferred_surfaces);
        for surface in self.video_sink.take_deferred_surfaces() {
            if !deferred.contains(&surface) {
                deferred.push(surface);
            }
        }
        let _ = self.video_sink.take_presented_bare_video();
        let _ = self.video_sink.take_cleared_any();
        // Present any previously deferred surface whose focus changed before this pass
        // (or all deferred surfaces when no window is focused / no overlay is active)
        // as bare video so no uploaded frame is ever left unpresented.
        let mut presented_handles: Vec<NativeWindowId> = Vec::new();
        for surface in deferred {
            if (Some(surface) != focused_key || !has_overlay)
                && let Some(deferred_handle) = rt.windows().handle_for(surface)
                && rt
                    .windows_mut()
                    .backend_mut()
                    .render_overlay_pass(deferred_handle, |_, _| {})
            {
                presented += 1;
                presented_handles.push(deferred_handle);
            }
        }
        if rt.windows().backend().open_count() == 0 {
            self.video_overlay_pending = false;
            self.overlay_dirty = false;
            self.surface_render_at = Some(Instant::now());
            return presented;
        }
        let Some(handle) = handle else {
            if let Some(prev) = self.toolbar_window.take() {
                let prev_alive = rt.windows().backend().raw_window(prev).is_some();
                if prev_alive
                    && !presented_handles.contains(&prev)
                    && rt
                        .windows_mut()
                        .backend_mut()
                        .render_overlay_pass(prev, |_, _| {})
                {
                    presented += 1;
                }
                if let Some(gui) = self.toolbar_gui.as_mut() {
                    if prev_alive {
                        gui.release_renderer();
                    }
                    gui.renderer_changed();
                }
                self.toolbar_hovered = false;
            }
            self.video_overlay_pending = false;
            self.overlay_dirty = false;
            self.surface_render_at = Some(Instant::now());
            return presented;
        };
        let Some(identity) = self.active_identity.clone() else {
            self.video_overlay_pending = false;
            self.overlay_dirty = false;
            self.surface_render_at = Some(Instant::now());
            return presented;
        };
        if self.toolbar_window != Some(handle) {
            let prev_window = self.toolbar_window.take();
            let prev_alive =
                prev_window.is_some_and(|prev| rt.windows().backend().raw_window(prev).is_some());
            // Re-blit bare video onto the previous window so no toolbar or dialog stays
            // frozen on it after focus switches to `handle`.
            if let Some(prev) = prev_window
                && prev_alive
                && !presented_handles.contains(&prev)
                && rt
                    .windows_mut()
                    .backend_mut()
                    .render_overlay_pass(prev, |_, _| {})
            {
                presented += 1;
            }
            if let Some(gui) = self.toolbar_gui.as_mut() {
                // H1: Release old renderer textures (if previous window is still alive) AND
                // call `renderer_changed()` so egui rebuilds the font atlas on the new renderer!
                if prev_alive {
                    gui.release_renderer();
                }
                gui.renderer_changed();
            }
            self.toolbar_hovered = false;
            self.toolbar_window = Some(handle);
            self.program_buttons = 0;
            self.toolbar_buttons = 0;
            if let Some(gui) = self.toolbar_gui.as_ref() {
                let _ = self.toolbar.make_room(&gui.ctx);
            }
        }
        let gui = self.toolbar_gui.get_or_insert_with(toolbar_gui::new);
        // B2: If an open confirmation dialog does not belong to the live attachment identity,
        // close it and discard any buffered GUI input BEFORE drawing!
        if self.toolbar.has_open_dialog()
            && self.toolbar_dialog_identity.as_ref() != Some(&identity)
        {
            self.toolbar.close_dialog();
            self.toolbar_dialog_identity = None;
            gui.clear_pending_input();
        }
        let toolbar = &mut self.toolbar;
        let toolbar_dialog_identity = &mut self.toolbar_dialog_identity;
        let state = &self.toolbar_state;
        let pending = &mut self.pending_toolbar_intents;
        let mut modal_opened = false;
        let drew =
            rt.windows_mut()
                .backend_mut()
                .render_overlay_pass(handle, |window, renderer| {
                    let (size, _) = gui.surface(window, renderer);
                    if size.0 <= 0 || size.1 <= 0 {
                        return;
                    }
                    let was_open = toolbar.has_open_dialog();
                    let open_identity = toolbar_dialog_identity.clone();
                    let mut emitted = Vec::new();
                    toolbar_gui::follow_launcher(&gui.ctx, state);
                    let output = gui.run(window, renderer, |ui| {
                        emitted = toolbar.show(ui.ctx(), state);
                    });
                    let is_open = toolbar.has_open_dialog();
                    if !was_open && is_open {
                        *toolbar_dialog_identity = Some(identity.clone());
                        modal_opened = true;
                    } else if was_open && !is_open {
                        *toolbar_dialog_identity = None;
                    }
                    gui.platform(window, &output.platform_output);
                    gui.overlay_paint(renderer, output, 0);
                    queue_toolbar_intents_inner(
                        pending,
                        &identity,
                        open_identity.as_ref(),
                        emitted,
                    );
                });
        if modal_opened {
            self.suppress_remote_pen_for_modal();
        }
        if drew {
            presented = presented.max(1);
        }
        self.surface_render_at = Some(Instant::now());
        self.video_overlay_pending = false;
        self.overlay_dirty = false;
        presented
    }

    /// Intercepts SDL3 events targeting auxiliary Work surface windows only (plus
    /// non-consuming observation of `SDL_EVENT_CLIPBOARD_UPDATE` and windowless
    /// `SDL_EVENT_PEN_PROXIMITY_OUT` when a Work session is active).
    ///
    /// H3: Emergency `Ctrl+Alt+Shift+R` (`ReleaseInput`) is intercepted BEFORE
    /// toolbar/GUI modal dispatch so no open dialog or text box can ever swallow it.
    pub fn handle_sdl_event(&mut self, event: &SDL_Event) -> bool {
        let consumed = self.route_sdl_event(event);
        self.raise_held_key(event);
        consumed
    }

    /// A key comes up although nobody took its event for that window: SDL names the one it went down
    /// in, which may just have closed, and a dialog here keeps the event to itself. A Ctrl that
    /// stayed held would go down on the PC again with the next letter.
    fn raise_held_key(&mut self, event: &SDL_Event) {
        let Some(rt) = self.runtime.as_mut() else {
            return;
        };
        // SAFETY: every event has its type, and one with this type is a key event.
        let key = unsafe {
            if SDL_EventType(event.r#type) != SDL_EVENT_KEY_UP {
                return;
            }
            event.key
        };
        self.pending_panic_modifiers
            .retain(|&(scancode, _)| scancode != key.scancode);
        if rt.media_input().holds(key.scancode, key.r#mod) {
            let sink = &mut self.video_sink;
            let _ = rt.handle_sdl_key(key.scancode, key.r#mod, false, false, sink);
        }
    }

    fn route_sdl_event(&mut self, event: &SDL_Event) -> bool {
        // SAFETY: `SDL_Event` union's common `r#type` header is valid for every SDL event.
        let kind = SDL_EventType(unsafe { event.r#type });
        let Some(rt) = self.runtime.as_mut() else {
            // Work was left, but clearing its copy may still wait: another program's stays.
            if kind == SDL_EVENT_CLIPBOARD_UPDATE {
                self.clipboard_backend.note_external_clipboard_update();
            }
            return false;
        };
        if kind == SDL_EVENT_CLIPBOARD_UPDATE {
            // H5: Record external OS clipboard change even in receive-only mode so a stale
            // inbound clipboard update arriving after a newer local copy can NEVER overwrite
            // the user's newer local clipboard, and so teardown never wipes another app's copy.
            let prev_seq = self.clipboard_backend.local_change_seq();
            self.clipboard_backend.note_external_clipboard_update();
            let external_change = self.clipboard_backend.local_change_seq() != prev_seq
                || !self.clipboard_backend.owns_current_os_clipboard();
            if external_change && rt.is_active() {
                rt.note_external_local_clipboard_change(self.clipboard_backend.as_ref());
                if rt.media_clipboard().access().write {
                    self.local_clipboard_dirty = true;
                }
            }
            return false;
        }

        // H3: Handle windowless `SDL_EVENT_PEN_PROXIMITY_OUT` even when `windowID == 0`
        // or no SDL window is focused! Clear any latched local UI or suppressed contact
        // without leaking into remote pen state.
        if is_sdl_pen_proximity_out(event) {
            match self.pen_contact.take() {
                Some(PenContactTarget::LocalUi { .. }) => {
                    if let Some(gui) = self.toolbar_gui.as_mut() {
                        gui.clear_pending_input();
                    }
                    return true;
                }
                Some(PenContactTarget::Suppressed { .. }) => {
                    return true;
                }
                Some(PenContactTarget::RemoteSurface { .. }) | None => {
                    let lifted = rt.handle_sdl_pen_proximity_out(event);
                    return lifted;
                }
            }
        }

        if !rt.windows().backend().has_managed_sdl_windows() {
            return false;
        }

        // H3: Intercept Desktop's MCP panic kill-switch (`Ctrl+Alt+Esc` / configured
        // `takeover_hotkey`) AND `Ctrl+Alt+Shift+R` emergency release BEFORE toolbar/GUI modal
        // dispatch so no confirmation dialog, text input, or remote workstation can swallow them!
        if kind == SDL_EVENT_KEY_DOWN {
            // SAFETY: `event.key` is the active union member when `kind == SDL_EVENT_KEY_DOWN`.
            let (sdl_id, scancode, mods, repeat) = unsafe {
                (
                    event.key.windowID.0,
                    event.key.scancode,
                    event.key.r#mod,
                    event.key.repeat,
                )
            };
            if !repeat
                && rt
                    .windows()
                    .backend()
                    .handle_for_sdl_window_id(sdl_id)
                    .is_some()
            {
                if is_work_agent_panic_chord_any(
                    scancode,
                    mods,
                    &[
                        self.local_agent_hud.as_ref(),
                        self.remote_agent_hud.as_ref(),
                    ],
                ) {
                    self.toolbar.close_dialog();
                    self.toolbar_dialog_identity = None;
                    self.pen_contact = None;
                    self.pending_panic_modifiers.clear();
                    self.pending_agent_action = Some(WorkAgentAction {
                        action: nightjar_desktop_ui::ui::stream_hud::AgentBannerAction::TakeOver,
                        target: WorkAgentActionTarget::All,
                    });
                    self.overlay_dirty = true;
                    let _ = rt.handle_release_input(&mut self.video_sink);
                    let _ = self.video_sink.flush_to_windows(rt.windows_mut());
                    self.pause_local_media();
                    return true;
                }
                if is_release_input_chord(scancode, mods) {
                    self.toolbar.close_dialog();
                    self.toolbar.offer_keys();
                    self.toolbar_dialog_identity = None;
                    self.pen_contact = None;
                    self.pending_panic_modifiers.clear();
                    self.overlay_dirty = true;
                    let _ = rt.handle_release_input(&mut self.video_sink);
                    let _ = self.video_sink.flush_to_windows(rt.windows_mut());
                    self.pause_local_media();
                    return true;
                }
            }
        }

        // H3: Filter pen-synthesized mouse events (`SDL_PEN_MOUSEID`) on managed Work windows
        // STRICTLY BEFORE toolbar/GUI dispatch so synthetic pen-mouse events NEVER hit local
        // modal/toolbar GUI AND never duplicate native pen events!
        // SAFETY: each branch reads only the union member matching `kind`.
        let synthetic_pen_mouse_on_work = unsafe {
            match kind {
                SDL_EVENT_MOUSE_MOTION => {
                    is_synthetic_pen_mouse(event.motion.which)
                        && rt
                            .windows()
                            .backend()
                            .handle_for_sdl_window_id(event.motion.windowID.0)
                            .is_some()
                }
                SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                    is_synthetic_pen_mouse(event.button.which)
                        && rt
                            .windows()
                            .backend()
                            .handle_for_sdl_window_id(event.button.windowID.0)
                            .is_some()
                }
                SDL_EVENT_MOUSE_WHEEL => {
                    is_synthetic_pen_mouse(event.wheel.which)
                        && rt
                            .windows()
                            .backend()
                            .handle_for_sdl_window_id(event.wheel.windowID.0)
                            .is_some()
                }
                _ => false,
            }
        };
        if synthetic_pen_mouse_on_work {
            return true;
        }

        // Check whether an incoming pointer/keyboard event should be delivered to the
        // active compact WorkToolbar / confirmation dialog on its focused Work window.
        if let Some(tb_handle) = self.toolbar_window
            && let Some(tb_win) = rt.windows().backend().raw_window(tb_handle)
            && let Some(gui) = self.toolbar_gui.as_mut()
        {
            // SAFETY: `tb_win` is a live main-thread `SDL_Window` owned by `SdlWindowBackend`.
            let tb_sdl_id = unsafe { SDL_GetWindowID(tb_win) }.0;
            // SAFETY: each branch reads only the union field matching `kind`.
            let targets_tb_window = unsafe {
                match kind {
                    SDL_EVENT_MOUSE_MOTION => event.motion.windowID.0 == tb_sdl_id,
                    SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                        event.button.windowID.0 == tb_sdl_id
                    }
                    SDL_EVENT_MOUSE_WHEEL => event.wheel.windowID.0 == tb_sdl_id,
                    SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP => event.key.windowID.0 == tb_sdl_id,
                    SDL_EVENT_TEXT_INPUT => event.text.windowID.0 == tb_sdl_id,
                    SDL_EVENT_TEXT_EDITING => event.edit.windowID.0 == tb_sdl_id,
                    SDL_EVENT_WINDOW_MOUSE_LEAVE => event.window.windowID.0 == tb_sdl_id,
                    _ => false,
                }
            };
            if targets_tb_window {
                let scale = crate::gui::Scale::of(tb_win);
                if kind == SDL_EVENT_WINDOW_MOUSE_LEAVE {
                    if self.toolbar_hovered || self.toolbar.has_open_dialog() {
                        let _ = gui.handle(event, scale);
                        self.toolbar_hovered = false;
                        self.overlay_dirty = true;
                    }
                } else {
                    let (button, again) = match kind {
                        SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                            // SAFETY: `event.button` is the active union member for mouse button events.
                            let button = unsafe { event.button };
                            let bit = 1u32.checked_shl(u32::from(button.button)).unwrap_or(0);
                            (bit, button.down && button.clicks > 1)
                        }
                        _ => (0, false),
                    };
                    let one_window = self.toolbar.over_one_window();
                    let programs = one_window && self.program_buttons != 0;
                    let toolbars = one_window
                        && (self.toolbar_buttons != 0
                            || (again && self.toolbar_pressed & button != 0));
                    if kind == SDL_EVENT_MOUSE_BUTTON_UP {
                        self.program_buttons &= !button;
                        self.toolbar_buttons &= !button;
                    }
                    let wants_input = self.toolbar.has_open_dialog()
                        || match kind {
                            SDL_EVENT_MOUSE_MOTION
                            | SDL_EVENT_MOUSE_BUTTON_DOWN
                            | SDL_EVENT_MOUSE_BUTTON_UP
                            | SDL_EVENT_MOUSE_WHEEL
                                if programs || toolbars =>
                            {
                                !programs
                            }
                            SDL_EVENT_MOUSE_MOTION => {
                                // SAFETY: `event.motion` is the active union member for `SDL_EVENT_MOUSE_MOTION`.
                                let (x, y) = unsafe { (event.motion.x, event.motion.y) };
                                let pos = gui.sdl_point_to_egui(x, y, scale);
                                self.toolbar.takes_pointer(&gui.ctx, pos)
                            }
                            SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                                // SAFETY: `event.button` is the active union member for mouse button events.
                                let (x, y) = unsafe { (event.button.x, event.button.y) };
                                let pos = gui.sdl_point_to_egui(x, y, scale);
                                self.toolbar.takes_pointer(&gui.ctx, pos)
                            }
                            SDL_EVENT_MOUSE_WHEEL => {
                                // SAFETY: `event.wheel` is the active union member for `SDL_EVENT_MOUSE_WHEEL`.
                                let (x, y) = unsafe { (event.wheel.mouse_x, event.wheel.mouse_y) };
                                let pos = gui.sdl_point_to_egui(x, y, scale);
                                self.toolbar.takes_pointer(&gui.ctx, pos)
                            }
                            SDL_EVENT_KEY_DOWN
                            | SDL_EVENT_KEY_UP
                            | SDL_EVENT_TEXT_INPUT
                            | SDL_EVENT_TEXT_EDITING => gui.ctx.egui_wants_keyboard_input(),
                            _ => false,
                        };
                    if wants_input {
                        if kind == SDL_EVENT_MOUSE_MOTION {
                            self.toolbar_hovered = true;
                        }
                        if kind == SDL_EVENT_MOUSE_BUTTON_DOWN {
                            self.toolbar_buttons |= button;
                            self.toolbar_pressed |= button;
                        }
                        let _ = gui.handle(event, scale);
                        self.overlay_dirty = true;
                        if self.toolbar.has_open_dialog()
                            || matches!(
                                kind,
                                SDL_EVENT_MOUSE_BUTTON_DOWN
                                    | SDL_EVENT_MOUSE_BUTTON_UP
                                    | SDL_EVENT_MOUSE_WHEEL
                                    | SDL_EVENT_KEY_DOWN
                                    | SDL_EVENT_KEY_UP
                                    | SDL_EVENT_TEXT_INPUT
                                    | SDL_EVENT_TEXT_EDITING
                            )
                        {
                            return true;
                        }
                    } else if kind == SDL_EVENT_MOUSE_BUTTON_DOWN {
                        self.program_buttons |= button;
                        self.toolbar_pressed &= !button;
                        self.overlay_dirty |= self.toolbar.make_room(&gui.ctx);
                    } else if kind == SDL_EVENT_MOUSE_MOTION && self.toolbar_hovered {
                        // Pointer left the top-edge/toolbar into remote content: forward the
                        // motion so egui clears hover state and auto-hide fires cleanly.
                        self.toolbar_hovered = false;
                        let _ = gui.handle(event, scale);
                        self.overlay_dirty = true;
                    }
                }
            }
        }

        // H3: Route native SDL3 pen/stylus events with deterministic scaled hit-testing
        // against the rendered toolbar/modal rect AND contact-locked ownership latched at
        // `PEN_DOWN` (`LocalUi` vs `RemoteSurface`) so a pen contact NEVER leaks across the
        // boundary or flips mid-contact!
        if let Some(pen_win_id) = sdl_pen_window_id(event) {
            let Some(handle) = rt.windows().backend().handle_for_sdl_window_id(pen_win_id) else {
                return false;
            };
            let scale = rt
                .windows()
                .backend()
                .raw_window(handle)
                .map(crate::gui::Scale::of);
            return self.route_sdl_pen_event_with_scale(handle, scale, event);
        }

        // Route drag-and-drop file uploads onto any managed Work window (`SDL_EVENT_DROP_FILE`).
        if kind == SDL_EVENT_DROP_FILE {
            // SAFETY: `event.drop` is the active union member for `SDL_EVENT_DROP_FILE`.
            let (sdl_id, data_ptr) = unsafe { (event.drop.windowID.0, event.drop.data) };
            if rt
                .windows()
                .backend()
                .handle_for_sdl_window_id(sdl_id)
                .is_none()
            {
                return false;
            }
            if !data_ptr.is_null()
                && let Some(identity) = self.active_identity.clone()
            {
                // SAFETY: SDL provides a valid NUL-terminated UTF-8 path string for the duration of the event.
                if let Ok(path_str) = unsafe { CStr::from_ptr(data_ptr) }.to_str()
                    && !path_str.is_empty()
                {
                    self.pending_dropped_uploads
                        .push((identity, PathBuf::from(path_str)));
                }
            }
            return true;
        }

        let (mut input_released, mut focus_left_work) = (false, false);
        let mut close_app_id: Option<u64> = None;
        // SAFETY: SDL_Event union fields are accessed strictly under their matching `kind` discriminant.
        let consumed = unsafe {
            match kind {
                SDL_EVENT_WINDOW_MOVED
                | SDL_EVENT_WINDOW_RESIZED
                | SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED
                | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED
                | SDL_EVENT_WINDOW_DISPLAY_CHANGED
                | SDL_EVENT_WINDOW_MINIMIZED
                | SDL_EVENT_WINDOW_RESTORED
                | SDL_EVENT_WINDOW_EXPOSED
                | SDL_EVENT_WINDOW_CLOSE_REQUESTED
                | SDL_EVENT_WINDOW_FOCUS_GAINED
                | SDL_EVENT_WINDOW_FOCUS_LOST => {
                    let sdl_id = event.window.windowID.0;
                    let Some(handle) = rt.windows().backend().handle_for_sdl_window_id(sdl_id)
                    else {
                        return false;
                    };
                    let Some(surface) = rt.windows().surface_for_handle(handle) else {
                        return true;
                    };
                    self.overlay_dirty = true;
                    match kind {
                        SDL_EVENT_WINDOW_MOVED => {
                            rt.handle_window_move(surface, event.window.data1, event.window.data2);
                        }
                        SDL_EVENT_WINDOW_RESIZED => {
                            let w = event.window.data1.max(1) as u32;
                            let h = event.window.data2.max(1) as u32;
                            rt.handle_window_resize(surface, w, h);
                        }
                        SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED
                        | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED
                        | SDL_EVENT_WINDOW_DISPLAY_CHANGED => {
                            if let Some(raw_win) = rt.windows().backend().raw_window(handle) {
                                let (mut w, mut h) = (0, 0);
                                let _ = SDL_GetWindowSize(raw_win, &mut w, &mut h);
                                if w > 0 && h > 0 {
                                    rt.handle_window_resize(surface, w as u32, h as u32);
                                }
                            }
                        }
                        SDL_EVENT_WINDOW_MINIMIZED => {
                            rt.handle_window_minimize(surface);
                        }
                        SDL_EVENT_WINDOW_RESTORED => {
                            rt.handle_window_restore(surface);
                        }
                        SDL_EVENT_WINDOW_CLOSE_REQUESTED => {
                            // H8: Use ONLY host-authenticated app IDs (never synthetic window IDs!).
                            close_app_id = rt.handle_window_close(surface);
                        }
                        SDL_EVENT_WINDOW_FOCUS_GAINED => {
                            rt.handle_window_focus(surface);
                            if let Some(gui) = self.toolbar_gui.as_ref() {
                                let _ = self.toolbar.make_room(&gui.ctx);
                            }
                        }
                        SDL_EVENT_WINDOW_FOCUS_LOST => {
                            let focus_now = SDL_GetKeyboardFocus();
                            let current_focus = (!focus_now.is_null())
                                .then(|| {
                                    let focus_sdl_id = SDL_GetWindowID(focus_now).0;
                                    rt.windows()
                                        .backend()
                                        .handle_for_sdl_window_id(focus_sdl_id)
                                })
                                .flatten();
                            self.toolbar_hovered = false;
                            self.program_buttons = 0;
                            self.toolbar_buttons = 0;
                            self.pen_contact = None;
                            self.pending_panic_modifiers.clear();
                            if focus_loss_leaves_work(handle, current_focus) {
                                focus_left_work = true;
                            }
                        }
                        _ => {}
                    }
                    true
                }
                SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP => {
                    let sdl_id = event.key.windowID.0;
                    if rt
                        .windows()
                        .backend()
                        .handle_for_sdl_window_id(sdl_id)
                        .is_none()
                    {
                        return false;
                    }
                    let is_down = kind == SDL_EVENT_KEY_DOWN;
                    if rt.media_input().is_released_locally() {
                        self.pending_panic_modifiers.clear();
                    } else if is_down
                        && is_work_agent_panic_modifier_any(
                            event.key.scancode,
                            &[
                                self.local_agent_hud.as_ref(),
                                self.remote_agent_hud.as_ref(),
                            ],
                        )
                    {
                        if !event.key.repeat
                            && !self
                                .pending_panic_modifiers
                                .iter()
                                .any(|&(sc, _)| sc == event.key.scancode)
                        {
                            self.pending_panic_modifiers
                                .push((event.key.scancode, event.key.r#mod));
                        }
                        return true;
                    } else if !self.pending_panic_modifiers.is_empty() {
                        for (sc, mods) in self.pending_panic_modifiers.drain(..) {
                            if rt
                                .handle_sdl_key(sc, mods, true, false, &mut self.video_sink)
                                .is_some()
                            {
                                let _ = self.video_sink.flush_to_windows(rt.windows_mut());
                                input_released = true;
                            }
                        }
                    }
                    if rt
                        .handle_sdl_key(
                            event.key.scancode,
                            event.key.r#mod,
                            is_down,
                            event.key.repeat,
                            &mut self.video_sink,
                        )
                        .is_some()
                    {
                        let _ = self.video_sink.flush_to_windows(rt.windows_mut());
                        input_released = true;
                    }
                    true
                }
                SDL_EVENT_MOUSE_MOTION => {
                    let sdl_id = event.motion.windowID.0;
                    let Some(handle) = rt.windows().backend().handle_for_sdl_window_id(sdl_id)
                    else {
                        return false;
                    };
                    // H3: Suppress pen-synthesized mouse events UNCONDITIONALLY on Work windows.
                    if is_synthetic_pen_mouse(event.motion.which) {
                        return true;
                    }
                    if let Some(surface) = rt.windows().surface_for_handle(handle) {
                        rt.handle_sdl_pointer(
                            surface,
                            event.motion.x,
                            event.motion.y,
                            PointerAction::Move,
                        );
                    }
                    true
                }
                SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                    let sdl_id = event.button.windowID.0;
                    let Some(handle) = rt.windows().backend().handle_for_sdl_window_id(sdl_id)
                    else {
                        return false;
                    };
                    // H3: Suppress pen-synthesized mouse button events UNCONDITIONALLY on Work windows.
                    if is_synthetic_pen_mouse(event.button.which) {
                        return true;
                    }
                    if kind == SDL_EVENT_MOUSE_BUTTON_DOWN
                        && !self.pending_panic_modifiers.is_empty()
                    {
                        if rt.media_input().is_released_locally() {
                            self.pending_panic_modifiers.clear();
                        } else {
                            for (sc, mods) in self.pending_panic_modifiers.drain(..) {
                                if rt
                                    .handle_sdl_key(sc, mods, true, false, &mut self.video_sink)
                                    .is_some()
                                {
                                    let _ = self.video_sink.flush_to_windows(rt.windows_mut());
                                    input_released = true;
                                }
                            }
                        }
                    }
                    if let (Some(surface), Some(button)) = (
                        rt.windows().surface_for_handle(handle),
                        sdl_mouse_button_to_work(event.button.button),
                    ) {
                        let action = if kind == SDL_EVENT_MOUSE_BUTTON_DOWN {
                            PointerAction::Down(button)
                        } else {
                            PointerAction::Up(button)
                        };
                        rt.handle_sdl_pointer(surface, event.button.x, event.button.y, action);
                    }
                    true
                }
                SDL_EVENT_MOUSE_WHEEL => {
                    let sdl_id = event.wheel.windowID.0;
                    let Some(handle) = rt.windows().backend().handle_for_sdl_window_id(sdl_id)
                    else {
                        return false;
                    };
                    // H3: Suppress pen-synthesized wheel events UNCONDITIONALLY on Work windows.
                    if is_synthetic_pen_mouse(event.wheel.which) {
                        return true;
                    }
                    if !self.pending_panic_modifiers.is_empty() {
                        if rt.media_input().is_released_locally() {
                            self.pending_panic_modifiers.clear();
                        } else {
                            for (sc, mods) in self.pending_panic_modifiers.drain(..) {
                                if rt
                                    .handle_sdl_key(sc, mods, true, false, &mut self.video_sink)
                                    .is_some()
                                {
                                    let _ = self.video_sink.flush_to_windows(rt.windows_mut());
                                    input_released = true;
                                }
                            }
                        }
                    }
                    if let Some(surface) = rt.windows().surface_for_handle(handle) {
                        let flipped = event.wheel.direction == SDL_MOUSEWHEEL_FLIPPED;
                        let _ = rt.handle_sdl_wheel(
                            surface,
                            event.wheel.mouse_x,
                            event.wheel.mouse_y,
                            event.wheel.x,
                            event.wheel.y,
                            flipped,
                        );
                    }
                    true
                }
                _ => false,
            }
        };
        if let (Some(app_id), Some(identity)) = (close_app_id, self.active_identity.clone()) {
            self.pending_toolbar_intents
                .push((identity, WorkIntent::CloseAppWindow { app_id }));
        }
        if focus_left_work {
            self.focus_left_work();
        } else if input_released {
            self.pause_local_media();
        }
        consumed
    }

    fn pen_hits_local_ui(
        &self,
        handle: NativeWindowId,
        coords: Option<(f32, f32)>,
        scale: Option<crate::gui::Scale>,
    ) -> bool {
        if self.toolbar.has_open_dialog() {
            return true;
        }
        if self.toolbar_window != Some(handle) {
            return false;
        }
        let (Some((x, y)), Some(scale), Some(gui)) = (coords, scale, self.toolbar_gui.as_ref())
        else {
            return false;
        };
        let pos = gui.sdl_point_to_egui(x, y, scale);
        self.toolbar.hit_test_point(pos)
    }

    /// H3: Deterministically routes one native SDL3 pen event for `handle` using scaled
    /// toolbar/modal rect hit-testing and contact-locked `PenContactTarget` ownership
    /// (`PEN_DOWN` -> `PEN_MOTION` -> `PEN_UP`).
    fn route_sdl_pen_event_with_scale(
        &mut self,
        handle: NativeWindowId,
        scale: Option<crate::gui::Scale>,
        event: &SDL_Event,
    ) -> bool {
        // SAFETY: `SDL_Event` union's common `r#type` header is valid for every SDL event.
        let kind = SDL_EventType(unsafe { event.r#type });
        let coords = sdl_pen_coords(event);
        let hits_local = self.pen_hits_local_ui(handle, coords, scale);

        let route_to_local = match kind {
            SDL_EVENT_PEN_DOWN => {
                if hits_local {
                    self.pen_contact = Some(PenContactTarget::LocalUi { window: handle });
                    true
                } else {
                    self.pen_contact = Some(PenContactTarget::RemoteSurface { window: handle });
                    if self.toolbar_window == Some(handle)
                        && let Some(gui) = self.toolbar_gui.as_ref()
                    {
                        self.overlay_dirty |= self.toolbar.make_room(&gui.ctx);
                    }
                    false
                }
            }
            SDL_EVENT_PEN_UP => match self.pen_contact.take() {
                Some(PenContactTarget::LocalUi { .. }) => true,
                Some(PenContactTarget::Suppressed { .. }) => return true,
                Some(PenContactTarget::RemoteSurface { .. }) => {
                    if self.toolbar.has_open_dialog() {
                        if let Some(rt) = self.runtime.as_mut() {
                            rt.release_active_pen();
                        }
                        return true;
                    }
                    false
                }
                None => hits_local,
            },
            SDL_EVENT_PEN_PROXIMITY_OUT => match self.pen_contact.take() {
                Some(PenContactTarget::LocalUi { .. }) => {
                    if let Some(gui) = self.toolbar_gui.as_mut() {
                        gui.clear_pending_input();
                    }
                    return true;
                }
                Some(PenContactTarget::Suppressed { .. }) => {
                    return true;
                }
                Some(PenContactTarget::RemoteSurface { .. }) | None => {
                    if let Some(rt) = self.runtime.as_mut() {
                        return rt.handle_sdl_pen_proximity_out(event);
                    }
                    return false;
                }
            },
            _ => match self.pen_contact {
                Some(PenContactTarget::LocalUi { .. }) => true,
                Some(PenContactTarget::Suppressed { .. }) => return true,
                Some(PenContactTarget::RemoteSurface { .. }) => {
                    if self.toolbar.has_open_dialog() {
                        // H3: Modal opened mid-remote-stroke: release the remote pen and
                        // suppress the remainder of this stroke until lift without transferring
                        // ownership into LocalUi!
                        if let Some(rt) = self.runtime.as_mut() {
                            rt.release_active_pen();
                        }
                        self.pen_contact = Some(PenContactTarget::Suppressed { window: handle });
                        return true;
                    }
                    false
                }
                None => hits_local,
            },
        };

        if route_to_local {
            if let Some(rt) = self.runtime.as_mut() {
                rt.release_active_pen();
            }
            if self.toolbar_window == Some(handle)
                && let (Some(scale), Some(gui)) = (scale, self.toolbar_gui.as_mut())
            {
                let _ = gui.handle_pen_as_pointer(event, scale);
                self.overlay_dirty = true;
            }
            return true;
        }

        if let Some(rt) = self.runtime.as_mut()
            && let Some(surface) = rt.windows().surface_for_handle(handle)
        {
            let _ = rt.handle_sdl_pen(surface, event);
        }
        true
    }

    /// The PC's lists only name windows. Which ones exist is up to its answer to the video request:
    /// a layout made up here would cancel a request that still waits for that answer.
    fn name_work_windows(&mut self, host_id: u64, hosts: &Hosts) {
        let Some(rt) = self
            .runtime
            .as_mut()
            .filter(|r| r.host_id() == host_id && r.is_active())
        else {
            return;
        };
        let Some(work) = hosts.get(host_id).and_then(|h| h.native.work.as_ref()) else {
            return;
        };
        for key in rt.windows().surface_keys() {
            if let Some(app_id) = rt.authenticated_app_for_surface(key)
                && let Some(app) = work.apps.iter().find(|a| a.app_id == app_id)
                && !app.name.is_empty()
            {
                rt.windows_mut()
                    .set_surface_title(key, format!("Nightjar Work · {}", app.name));
            }
        }
    }

    /// Cleanly shuts down any active Work session runtime, live sinks, and auxiliary
    /// windows before SDL_Quit. Releases renderer-owned GUI textures BEFORE destroying
    /// SDL renderers/windows (H1).
    pub fn shutdown(&mut self) {
        self.latest_attach_request = None;
        self.pending_file_transport_reset = None;
        self.release_toolbar_gui_renderer();
        self.invalidate_active_attachment();
        if let Some(mut rt) = self.runtime.take() {
            rt.shutdown_with_sink(&mut self.video_sink);
        }
        self.detached_sessions.clear();
        self.video_sink.clear_all();
        self.flush_local_media_teardown();
        if let Some(mut gui) = self.toolbar_gui.take() {
            gui.destroy();
        }
        self.hosts.clear();
    }
}

/// Matches an SDL3 `KEY_DOWN` against a configured MCP panic hotkey specification such as
/// `"Ctrl+Alt+Esc"` or `"Ctrl+Shift+F12"`.
pub(crate) fn matches_takeover_hotkey(
    spec: &str,
    scancode: SDL_Scancode,
    mods: SDL_Keymod,
) -> bool {
    let mut want_ctrl = false;
    let mut want_alt = false;
    let mut want_shift = false;
    let mut want_gui = false;
    let mut want_key: Option<SDL_Scancode> = None;
    for raw in spec.split('+') {
        let tok = raw.trim().to_ascii_lowercase();
        if tok.is_empty() {
            return false;
        }
        match tok.as_str() {
            "ctrl" | "control" => want_ctrl = true,
            "alt" | "option" => want_alt = true,
            "shift" => want_shift = true,
            "meta" | "super" | "win" | "cmd" | "gui" => want_gui = true,
            other => {
                if want_key.is_some() {
                    return false;
                }
                want_key = Some(match other {
                    "esc" | "escape" => SDL_SCANCODE_ESCAPE,
                    "pause" | "break" => SDL_SCANCODE_PAUSE,
                    "space" => SDL_SCANCODE_SPACE,
                    "tab" => SDL_SCANCODE_TAB,
                    "enter" | "return" => SDL_SCANCODE_RETURN,
                    "backspace" => SDL_SCANCODE_BACKSPACE,
                    "delete" | "del" => SDL_SCANCODE_DELETE,
                    "f1" => SDL_SCANCODE_F1,
                    "f2" => SDL_SCANCODE_F2,
                    "f3" => SDL_SCANCODE_F3,
                    "f4" => SDL_SCANCODE_F4,
                    "f5" => SDL_SCANCODE_F5,
                    "f6" => SDL_SCANCODE_F6,
                    "f7" => SDL_SCANCODE_F7,
                    "f8" => SDL_SCANCODE_F8,
                    "f9" => SDL_SCANCODE_F9,
                    "f10" => SDL_SCANCODE_F10,
                    "f11" => SDL_SCANCODE_F11,
                    "f12" => SDL_SCANCODE_F12,
                    s if s.len() == 1 => match s.as_bytes()[0] {
                        b @ b'a'..=b'z' => SDL_Scancode(SDL_SCANCODE_A.0 + i32::from(b - b'a')),
                        b @ b'1'..=b'9' => SDL_Scancode(SDL_SCANCODE_1.0 + i32::from(b - b'1')),
                        b'0' => SDL_SCANCODE_0,
                        _ => return false,
                    },
                    _ => return false,
                });
            }
        }
    }
    let Some(expected_scancode) = want_key else {
        return false;
    };
    if scancode != expected_scancode || !(want_ctrl || want_alt || want_shift || want_gui) {
        return false;
    }
    let has_ctrl = (mods.0 & SDL_KMOD_CTRL.0) != 0;
    let has_alt = (mods.0 & SDL_KMOD_ALT.0) != 0;
    let has_shift = (mods.0 & SDL_KMOD_SHIFT.0) != 0;
    let has_gui = (mods.0 & SDL_KMOD_GUI.0) != 0;
    has_ctrl == want_ctrl && has_alt == want_alt && has_shift == want_shift && has_gui == want_gui
}

/// Returns `true` when `scancode` is one of the modifier keys that forms a prefix of the
/// active MCP panic chord (`Ctrl+Alt+Esc` or configured `takeover_hotkey`) while the local
/// MCP bridge is enabled.
fn is_work_agent_panic_modifier(
    scancode: SDL_Scancode,
    hud: Option<&nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>,
) -> bool {
    let Some(hud) = hud.filter(|h| h.enabled) else {
        return false;
    };
    let mut want_ctrl = true;
    let mut want_alt = true;
    let mut want_shift = false;
    let mut want_gui = false;
    for raw in hud.takeover_hotkey.split('+') {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => want_ctrl = true,
            "alt" | "option" => want_alt = true,
            "shift" => want_shift = true,
            "meta" | "super" | "win" | "cmd" | "gui" => want_gui = true,
            _ => {}
        }
    }
    match scancode {
        SDL_SCANCODE_LCTRL | SDL_SCANCODE_RCTRL => want_ctrl,
        SDL_SCANCODE_LALT | SDL_SCANCODE_RALT => want_alt,
        SDL_SCANCODE_LSHIFT | SDL_SCANCODE_RSHIFT => want_shift,
        SDL_SCANCODE_LGUI | SDL_SCANCODE_RGUI => want_gui,
        _ => false,
    }
}

/// Returns `true` when `scancode` is one of the modifier keys that forms a prefix of the
/// active MCP panic chord (`Ctrl+Alt+Esc` or any configured `takeover_hotkey`) across any
/// enabled local or remote agent HUD snapshot.
fn is_work_agent_panic_modifier_any(
    scancode: SDL_Scancode,
    huds: &[Option<&nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>],
) -> bool {
    huds.iter()
        .flatten()
        .any(|hud| is_work_agent_panic_modifier(scancode, Some(hud)))
}

/// Returns `true` when `scancode` + `mods` triggers Desktop's local or remote MCP panic kill
/// switch in Work mode: always matches the hardwired `Ctrl+Alt+Esc` panic chord and also
/// matches any custom `takeover_hotkey` advertised by any synced local or remote snapshot.
pub(crate) fn is_work_agent_panic_chord_any(
    scancode: SDL_Scancode,
    mods: SDL_Keymod,
    huds: &[Option<&nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>],
) -> bool {
    if crate::stream::direct_motion::is_panic_kill_chord(scancode, mods, true) {
        return true;
    }
    huds.iter()
        .flatten()
        .any(|h| matches_takeover_hotkey(&h.takeover_hotkey, scancode, mods))
}

/// Returns `true` when `scancode` + `mods` triggers Desktop's local MCP panic kill switch in
/// Work mode: always matches the hardwired `Ctrl+Alt+Esc` panic chord and also matches any
/// custom `takeover_hotkey` advertised by the synced local `AgentHudSnapshot`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn is_work_agent_panic_chord(
    scancode: SDL_Scancode,
    mods: SDL_Keymod,
    hud: Option<&nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>,
) -> bool {
    is_work_agent_panic_chord_any(scancode, mods, &[hud])
}

/// The settings Work windows of a PC follow: the main ones, the profile of this network, then the
/// PC's own values, in the order a game stream applies them.
fn work_input_settings(
    launcher: &Launcher,
    hosts: &Hosts,
    host_id: u64,
) -> nightjar_desktop_config::config::Settings {
    let kind = launcher.network.kind(&launcher.profiles.home_wifi);
    let settings = launcher.profiles.settings(&launcher.settings, kind);
    match hosts.get(host_id) {
        Some(host) => host.record.settings(&settings),
        None => settings,
    }
}

fn map_work_shortcut_mode(
    mode: nightjar_desktop_config::config::WorkShortcutMode,
) -> nightjar_desktop_media::workstation::input::WorkShortcutMode {
    match mode {
        nightjar_desktop_config::config::WorkShortcutMode::Local => {
            nightjar_desktop_media::workstation::input::WorkShortcutMode::Local
        }
        nightjar_desktop_config::config::WorkShortcutMode::Remote => {
            nightjar_desktop_media::workstation::input::WorkShortcutMode::Remote
        }
        nightjar_desktop_config::config::WorkShortcutMode::Smart => {
            nightjar_desktop_media::workstation::input::WorkShortcutMode::Smart
        }
    }
}

/// Returns `true` only when keyboard focus did not transfer to another managed Work window.
fn focus_loss_leaves_work(lost: NativeWindowId, current_focus: Option<NativeWindowId>) -> bool {
    !matches!(current_focus, Some(other) if other != lost)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod focus_loss_guard_tests {
    use super::{NativeWindowId, focus_loss_leaves_work};

    #[test]
    fn focus_transfer_between_managed_work_windows_skips_soft_teardown() {
        let win_a = NativeWindowId(1);
        let win_b = NativeWindowId(2);
        assert!(
            !focus_loss_leaves_work(win_a, Some(win_b)),
            "focus moving from managed window A to managed window B must not trigger FocusLoss teardown"
        );
        assert!(
            focus_loss_leaves_work(win_a, None),
            "losing focus outside Work must trigger FocusLoss teardown"
        );
        assert!(
            focus_loss_leaves_work(win_a, Some(win_a)),
            "focus loss where OS still reports the losing window must still trigger FocusLoss teardown"
        );
    }

    #[test]
    fn work_shortcut_mode_maps_all_variants_and_propagates_to_coordinator() {
        use nightjar_desktop_config::config::WorkShortcutMode as ConfigMode;
        use nightjar_desktop_media::workstation::input::WorkShortcutMode as MediaMode;

        assert_eq!(
            super::map_work_shortcut_mode(ConfigMode::Local),
            MediaMode::Local
        );
        assert_eq!(
            super::map_work_shortcut_mode(ConfigMode::Remote),
            MediaMode::Remote
        );
        assert_eq!(
            super::map_work_shortcut_mode(ConfigMode::Smart),
            MediaMode::Smart
        );

        let mut coord = super::WorkCoordinator::new();
        assert_eq!(coord.shortcut_mode, MediaMode::Smart);
        coord.sync_work_shortcut_mode(ConfigMode::Local);
        assert_eq!(coord.shortcut_mode, MediaMode::Local);
        coord.sync_work_shortcut_mode(ConfigMode::Remote);
        assert_eq!(coord.shortcut_mode, MediaMode::Remote);
    }
}
