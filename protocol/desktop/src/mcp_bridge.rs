//! Hardened localhost MCP IPC bridge for Nightjar Desktop.
//!
//! Disabled by default unless `settings.mcp_allow_requests` or
//! `--enable-mcp-bridge` is enabled, and `AgentGuard` defaults to `enabled: false`
//! unless enabled by settings or `--mcp-allow-control`.
//!
//! Transport uses newline-delimited JSON (`McpIpcRequest` / `McpEnvelope` /
//! `McpIpcResponse`) from `rubylight_native_api::mcp_ipc` (zero `rmcp` dependency):
//! - Linux: `$XDG_RUNTIME_DIR/nightjar-mcp/mcp.sock` (`0700` dir, `0600` socket)
//!   with `SO_PEERCRED` peer-UID verification.
//! - macOS: `<temp_dir>/nightjar-mcp-<euid>/mcp.sock` (`0700` dir, `0600` socket)
//!   with `getpeereid` peer-UID verification.
//! - Windows: canonical `rubylight_native_api::mcp_ipc::default_desktop_endpoint()`
//!   (`\\.\pipe\rubylight-mcp-desktop-<scope>`) with `PIPE_REJECT_REMOTE_CLIENTS`,
//!   `FILE_FLAG_FIRST_PIPE_INSTANCE`, restrictive owner-only SDDL, and owner SID check.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
// Linux and macOS (unix): Unix domain socket path type for the local MCP listener.
#[cfg(unix)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nightjar_core::http::native_api::mcp_ipc::{
    AgentControlAction, AgentGuard, AgentGuardConfig, AgentHudSnapshot, AgentState, AssistCall,
    BridgeInfo, CaptureCrop, CaptureFormat, DEFAULT_CAPTURE_DEADLINE_MS,
    DEFAULT_CONTROL_DEADLINE_MS, DevLogEntry, DisplayGeometry, FrameCaptureResult, HeldRelease,
    IPC_PROTOCOL_VERSION, MAX_IPC_REQUEST_BYTES, MAX_IPC_RESPONSE_BYTES, McpEnvelope, McpErrorCode,
    McpIpcError, McpIpcRequest, McpIpcResponse, McpOp, McpProfile, McpResult, McpTarget,
    MouseActionKind, MouseActionReq, MouseButton, SessionStatusResult, TelemetrySnapshot,
    WatchdogReport, crop_and_scale_rgba, encode_capture_base64, redact_clipboard_summary,
};

use crate::assist::{Assist, Need};
use crate::cli::McpBridgeCli;
use crate::config::Settings;
use crate::hosts::Waker;
use crate::ui::McpBridgeStatus;

/// Maximum bounded commands queued from IPC threads to the main event loop.
const CMD_QUEUE_CAPACITY: usize = 32;
/// Maximum concurrent local IPC client connections (supports live control client + concurrent `--doctor` probes).
const MAX_CONCURRENT_IPC_CONNS: usize = 8;
/// Maximum timeout waiting for the main thread to fulfill a synchronous control command.
const MAIN_REPLY_TIMEOUT: Duration = Duration::from_millis(DEFAULT_CONTROL_DEADLINE_MS);
/// Maximum timeout waiting for a single-frame renderer readback capture.
const CAPTURE_REPLY_TIMEOUT: Duration = Duration::from_millis(DEFAULT_CAPTURE_DEADLINE_MS);
/// Default upper bound width for captures when the caller omits `max_width`.
const DEFAULT_MAX_CAPTURE_WIDTH: u32 = 1920;
/// Default upper bound height for captures when the caller omits `max_height`.
const DEFAULT_MAX_CAPTURE_HEIGHT: u32 = 1080;
/// Characters the agent types at once. What went out can't be taken back, so the human's
/// input is looked at again after each piece.
const TYPE_PIECE_CHARS: usize = 64;
/// Safe pixel cap for raw RGBA captures so base64 JSON stays well under 16 MiB.
const MAX_RAW_CAPTURE_PIXELS: u64 = 1920 * 1080;
/// Maximum bytes read from the end of the persistent log file for `DevLogs`.
const MAX_DEV_LOG_TAIL_BYTES: u64 = 256 * 1024;
/// Maximum lines returned by `DevLogs` when no limit is provided.
const DEFAULT_LOG_LIMIT: usize = 100;
/// Hard cap on `DevLogs` lines returned in a single response.
const MAX_LOG_LIMIT: usize = 500;

/// Monotonic wall-clock epoch milliseconds for `AgentGuard` timestamps.
pub(crate) fn now_ms() -> u64 {
    nightjar_core::http::native_api::mcp_ipc::clock::unix_ms()
}

/// The end of Nightjar's log, from a line's start; empty before the first line is written.
pub(crate) fn log_end() -> std::io::Result<String> {
    let path = crate::logfile::logs_dir()?.join(crate::logfile::CURRENT);
    let mut file = match std::fs::File::open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e),
    };
    let file_len = file.metadata()?.len();
    let start = file_len - file_len.min(MAX_DEV_LOG_TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut raw = Vec::new();
    file.take(MAX_DEV_LOG_TAIL_BYTES).read_to_end(&mut raw)?;
    let text = String::from_utf8_lossy(&raw);
    Ok(if start > 0 {
        text.split_once('\n')
            .map_or(String::new(), |(_, rest)| rest.to_owned())
    } else {
        text.into_owned()
    })
}

/// Outgoing IPC response paired with optional per-capture timestamp metadata.
pub(crate) struct OutgoingResponse {
    pub(crate) resp: McpIpcResponse,
    pub(crate) capture_timestamp_ms: Option<u64>,
}

impl OutgoingResponse {
    pub(crate) fn plain(resp: McpIpcResponse) -> Self {
        Self {
            resp,
            capture_timestamp_ms: None,
        }
    }
}

/// RAII slot accounting one active `PendingCapture` against `BridgeShared::pending_capture_count`.
/// Guarantees every queued capture decrements the wake counter **exactly once** on completion,
/// expiry, cancellation, KMS rejection, or queue drop.
pub(crate) struct CaptureSlot(Arc<AtomicUsize>);

impl Drop for CaptureSlot {
    fn drop(&mut self) {
        let _ = self
            .0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                Some(n.saturating_sub(1))
            });
    }
}

/// Request queued onto the main loop to capture a single RGBA frame off the hot path.
pub(crate) struct PendingCapture {
    pub(crate) id: u64,
    pub(crate) crop: Option<CaptureCrop>,
    pub(crate) max_width: Option<u32>,
    pub(crate) max_height: Option<u32>,
    pub(crate) format: Option<CaptureFormat>,
    pub(crate) quality: Option<u8>,
    pub(crate) raw_rgba: bool,
    pub(crate) deadline: Instant,
    pub(crate) cancelled: Arc<AtomicBool>,
    pub(crate) slot: Option<CaptureSlot>,
    pub(crate) reply: SyncSender<OutgoingResponse>,
}

impl PendingCapture {
    pub(crate) fn is_expired_or_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire) || Instant::now() >= self.deadline
    }

    pub(crate) fn release_slot(&mut self) {
        self.slot = None;
    }
}

/// Deadline- and cancellation-aware wrapper around every queued [`BridgeCommand`].
pub(crate) struct QueuedCommand {
    pub(crate) cmd: BridgeCommand,
    pub(crate) deadline: Instant,
    pub(crate) cancelled: Arc<AtomicBool>,
}

impl QueuedCommand {
    /// Returns `true` when the IPC waiter timed out or the monotonic deadline has elapsed.
    /// Safety releases ([`BridgeCommand::ReleaseHeld`]) are never expired or cancelled.
    pub(crate) fn is_expired_or_cancelled(&self) -> bool {
        if matches!(self.cmd, BridgeCommand::ReleaseHeld(_)) {
            return false;
        }
        self.cancelled.load(Ordering::Acquire) || Instant::now() >= self.deadline
    }
}

/// Command dispatched from the IPC background thread to the UI/stream main thread.
pub(crate) enum BridgeCommand {
    ReleaseHeld(HeldRelease),
    SessionStatus {
        id: u64,
        reply: SyncSender<OutgoingResponse>,
    },
    CaptureFrame(PendingCapture),
    MouseAction {
        id: u64,
        expected_epoch: u64,
        req: MouseActionReq,
        reply: SyncSender<OutgoingResponse>,
    },
    KeyboardType {
        id: u64,
        expected_epoch: u64,
        text: String,
        reply: SyncSender<OutgoingResponse>,
    },
    KeyboardHotkey {
        id: u64,
        expected_epoch: u64,
        keys: Vec<String>,
        reply: SyncSender<OutgoingResponse>,
    },
    ClipboardGet {
        id: u64,
        expected_epoch: u64,
        reply: SyncSender<OutgoingResponse>,
    },
    ClipboardSet {
        id: u64,
        expected_epoch: u64,
        text: String,
        reply: SyncSender<OutgoingResponse>,
    },
    DevTelemetry {
        id: u64,
        reply: SyncSender<OutgoingResponse>,
    },
    DevWatchdogs {
        id: u64,
        reply: SyncSender<OutgoingResponse>,
    },
    /// A call of an assistant the player gave access to; its answer still passes
    /// [`Assist`]'s last look.
    Assist {
        call: AssistCall,
        reply: SyncSender<Result<Need, McpIpcError>>,
    },
}

struct BridgeShared {
    guard: Mutex<AgentGuard>,
    /// AI troubleshooting: its own consent, apart from `guard`'s.
    assist: Assist,
    lease_owner: Mutex<Option<u64>>,
    /// Updated under the guard lock on stream transitions. Work is not a stream.
    stream_active: AtomicBool,
    /// Dedicated unbounded accumulator for safety `ReleaseHeld` payloads so they can never be
    /// dropped when the 32-slot `cmd_tx` queue is saturated.
    pending_releases: Mutex<HeldRelease>,
    /// Explicit opt-in for Profile B (`dev_*`) diagnostic operations (`--mcp-allow-dev`).
    /// Fails closed (`false`) by default so enabling Computer Use never exposes dev logs/telemetry.
    allow_dev: bool,
    endpoint: String,
    shutdown: AtomicBool,
    capture_seq: AtomicU64,
    pending_capture_count: Arc<AtomicUsize>,
    last_human_epoch: AtomicU64,
    last_press_epoch: AtomicU64,
    /// Counts the requests for approval. Written under the guard's lock, like the next one.
    request_seq: AtomicU64,
    /// The request the human last saw on the screen.
    shown_request_seq: AtomicU64,
    last_idle_overhead_us: AtomicU64,
    cmd_tx: SyncSender<QueuedCommand>,
    wake: Waker,
}

/// Resolves the isolated E2E / MCP run manifest identifier from environment variables,
/// matching the host bridge (`RUBYLIGHT_RUN_ID`) with fallbacks to `RUBYLIGHT_MCP_RUN_ID`
/// and `NIGHTJAR_MCP_RUN_ID`, trimming whitespace and ignoring empty values.
fn resolve_run_id_with(get_var: impl Fn(&str) -> Option<String>) -> Option<String> {
    [
        "RUBYLIGHT_RUN_ID",
        "RUBYLIGHT_MCP_RUN_ID",
        "NIGHTJAR_MCP_RUN_ID",
    ]
    .into_iter()
    .find_map(|name| {
        get_var(name)
            .map(|v| v.trim().to_owned())
            .filter(|s| !s.is_empty())
    })
}

impl BridgeShared {
    fn lock_guard(&self) -> std::sync::MutexGuard<'_, AgentGuard> {
        self.guard.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_lease_owner(&self) -> std::sync::MutexGuard<'_, Option<u64>> {
        self.lease_owner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Enforces `lease_owner == conn_id` when both `conn_id` and an active owner are set.
    /// Caller MUST hold `self.guard` first (lock ordering: `guard` -> `lease_owner`).
    fn check_lease_owner(&self, conn_id: Option<u64>) -> Result<(), McpIpcError> {
        let owner = self.lock_lease_owner();
        if let (Some(cid), Some(current)) = (conn_id, *owner)
            && current != cid
        {
            return Err(McpIpcError::new(
                McpErrorCode::Busy,
                "another MCP client already holds the agent control lease",
            ));
        }
        Ok(())
    }

    fn bridge_info(&self) -> BridgeInfo {
        let cfg = self.lock_guard().config().clone();
        let mut capabilities = vec![
            "session_status".to_owned(),
            "screen_capture".to_owned(),
            "mouse_action".to_owned(),
            "keyboard_type".to_owned(),
            "keyboard_hotkey".to_owned(),
            "clipboard".to_owned(),
            "agent_control".to_owned(),
        ];
        if self.assist.enabled() {
            capabilities.push("troubleshoot".to_owned());
            capabilities.push("supervised_assistant".to_owned());
        }
        if self.allow_dev {
            capabilities.extend([
                "dev_telemetry".to_owned(),
                "dev_logs".to_owned(),
                "dev_watchdogs".to_owned(),
            ]);
        }
        BridgeInfo {
            target: McpTarget::Nightjar,
            version: crate::VERSION.to_owned(),
            build_sha: option_env!("NIGHTJAR_BUILD_SHA").map(str::to_owned),
            run_id: resolve_run_id_with(|name| std::env::var(name).ok()),
            session_id: std::env::var("NIGHTJAR_MCP_SESSION_ID")
                .ok()
                .filter(|s| !s.trim().is_empty()),
            capabilities,
            effective_guard_config: Some(cfg),
            endpoint: self.endpoint.clone(),
        }
    }

    fn send_cmd(&self, cmd: QueuedCommand) -> Result<(), McpErrorCode> {
        match self.cmd_tx.try_send(cmd) {
            Ok(()) => {
                (self.wake)();
                Ok(())
            }
            Err(_) => Err(McpErrorCode::Busy),
        }
    }

    fn enqueue_release(&self, held: HeldRelease) {
        if held.is_empty() {
            return;
        }
        {
            let mut pending = self
                .pending_releases
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for key in held.keys {
                if !pending.keys.contains(&key) {
                    pending.keys.push(key);
                }
            }
            for button in held.buttons {
                if !pending.buttons.contains(&button) {
                    pending.buttons.push(button);
                }
            }
        }
        (self.wake)();
    }

    fn take_pending_release(&self) -> HeldRelease {
        let mut pending = self
            .pending_releases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *pending)
    }

    fn handle_request(&self, conn_id: Option<u64>, req: McpIpcRequest) -> OutgoingResponse {
        if req.version != IPC_PROTOCOL_VERSION {
            return OutgoingResponse::plain(McpIpcResponse::err(
                req.id,
                McpErrorCode::Invalid,
                format!(
                    "unsupported protocol version {} (expected {IPC_PROTOCOL_VERSION})",
                    req.version
                ),
            ));
        }
        if req.op.required_profile() == McpProfile::Dev {
            if req.profile != McpProfile::Dev {
                return OutgoingResponse::plain(McpIpcResponse::err(
                    req.id,
                    McpErrorCode::Invalid,
                    format!("operation {} requires dev profile", req.op.tool_name()),
                ));
            }
            if !self.allow_dev {
                return OutgoingResponse::plain(McpIpcResponse::err(
                    req.id,
                    McpErrorCode::Disabled,
                    "dev profile is disabled on this desktop bridge; launch with --mcp-allow-dev to enable",
                ));
            }
        }
        let now = now_ms();
        match req.op {
            McpOp::AgentControl {
                action,
                reason,
                limit,
            } => OutgoingResponse::plain(self.handle_agent_control(
                conn_id,
                req.id,
                now,
                action,
                reason.as_deref(),
                limit,
            )),
            McpOp::SessionStatus => {
                let guard = self.lock_guard();
                let state = guard.state(now);
                if state != AgentState::Active || *self.lock_lease_owner() != conn_id {
                    return OutgoingResponse::plain(McpIpcResponse::ok(
                        req.id,
                        McpResult::SessionStatus(SessionStatusResult::before_control(
                            McpTarget::Nightjar,
                            state,
                        )),
                    ));
                }
                let epoch = guard.preempt_epoch();
                drop(guard);
                let out = self.dispatch_and_wait(req.id, MAIN_REPLY_TIMEOUT, |reply, _, _| {
                    BridgeCommand::SessionStatus { id: req.id, reply }
                });
                self.unless_control_ended(epoch, out)
            }
            McpOp::ScreenCapture {
                crop,
                max_width,
                max_height,
                format,
                quality,
                raw_rgba,
            } => {
                let expected_epoch = {
                    let mut guard = self.lock_guard();
                    if let Err(err) = self.check_lease_owner(conn_id) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    if let Err(err) =
                        guard.authorize_action(now, "screen_capture", "single-frame capture")
                    {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    guard.preempt_epoch()
                };
                self.pending_capture_count.fetch_add(1, Ordering::AcqRel);
                let slot = CaptureSlot(Arc::clone(&self.pending_capture_count));
                let out = self.dispatch_and_wait(
                    req.id,
                    CAPTURE_REPLY_TIMEOUT,
                    |reply, deadline, cancelled| {
                        BridgeCommand::CaptureFrame(PendingCapture {
                            id: req.id,
                            crop,
                            max_width,
                            max_height,
                            format,
                            quality,
                            raw_rgba,
                            deadline,
                            cancelled,
                            slot: Some(slot),
                            reply,
                        })
                    },
                );
                self.unless_control_ended(expected_epoch, out)
            }
            McpOp::MouseAction(action) => {
                let summary = format!("{:?}", action.kind);
                let action_kind = action.kind;
                let btn = action.button.unwrap_or(MouseButton::Left);
                let expected_epoch = {
                    let mut guard = self.lock_guard();
                    if let Err(err) = self.check_lease_owner(conn_id) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    if let Err(err) = guard.authorize_action(now, "mouse_action", &summary) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    guard.preempt_epoch()
                };
                // Record held button state ONLY after main-thread dispatch succeeds.
                let out = self.dispatch_and_wait(req.id, MAIN_REPLY_TIMEOUT, |reply, _, _| {
                    BridgeCommand::MouseAction {
                        id: req.id,
                        expected_epoch,
                        req: action,
                        reply,
                    }
                });
                if out.resp.ok {
                    let mut release_late = None;
                    {
                        let mut guard = self.lock_guard();
                        let now_done = now_ms();
                        match action_kind {
                            MouseActionKind::Down => {
                                if guard.preempt_epoch() == expected_epoch
                                    && guard.state(now_done) == AgentState::Active
                                {
                                    guard.note_button_down(btn, now_done);
                                } else {
                                    release_late = Some(HeldRelease {
                                        keys: Vec::new(),
                                        buttons: vec![btn],
                                    });
                                }
                            }
                            MouseActionKind::Up => guard.note_button_up(btn, now_done),
                            _ => {}
                        }
                    }
                    if let Some(held) = release_late {
                        self.enqueue_release(held);
                    }
                }
                out
            }
            McpOp::KeyboardType { text } => {
                let summary = format!("{} chars", text.chars().count());
                let expected_epoch = {
                    let mut guard = self.lock_guard();
                    if let Err(err) = self.check_lease_owner(conn_id) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    if let Err(err) = guard.authorize_action(now, "keyboard_type", &summary) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    guard.preempt_epoch()
                };
                self.type_in_pieces(req.id, expected_epoch, &text)
            }
            McpOp::KeyboardHotkey { keys } => {
                let summary = keys.join("+");
                let expected_epoch = {
                    let mut guard = self.lock_guard();
                    if let Err(err) = self.check_lease_owner(conn_id) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    if guard.is_panic_hotkey(&keys) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            McpErrorCode::Invalid,
                            "agent cannot invoke the panic kill-switch hotkey",
                        ));
                    }
                    if let Err(err) = guard.authorize_action(now, "keyboard_hotkey", &summary) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    guard.preempt_epoch()
                };
                self.dispatch_and_wait(req.id, MAIN_REPLY_TIMEOUT, |reply, _, _| {
                    BridgeCommand::KeyboardHotkey {
                        id: req.id,
                        expected_epoch,
                        keys,
                        reply,
                    }
                })
            }
            McpOp::ClipboardGet => {
                let expected_epoch = {
                    let mut guard = self.lock_guard();
                    if let Err(err) = self.check_lease_owner(conn_id) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    if let Err(err) =
                        guard.authorize_action(now, "clipboard_get", &redact_clipboard_summary(0))
                    {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    guard.preempt_epoch()
                };
                let out = self.dispatch_and_wait(req.id, MAIN_REPLY_TIMEOUT, |reply, _, _| {
                    BridgeCommand::ClipboardGet {
                        id: req.id,
                        expected_epoch,
                        reply,
                    }
                });
                self.unless_control_ended(expected_epoch, out)
            }
            McpOp::ClipboardSet { text } => {
                let redacted = redact_clipboard_summary(text.len());
                let expected_epoch = {
                    let mut guard = self.lock_guard();
                    if let Err(err) = self.check_lease_owner(conn_id) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    if let Err(err) = guard.authorize_action(now, "clipboard_set", &redacted) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            err.code,
                            err.message,
                        ));
                    }
                    guard.preempt_epoch()
                };
                self.dispatch_and_wait(req.id, MAIN_REPLY_TIMEOUT, |reply, _, _| {
                    BridgeCommand::ClipboardSet {
                        id: req.id,
                        expected_epoch,
                        text,
                        reply,
                    }
                })
            }
            McpOp::DevTelemetry => {
                self.dispatch_and_wait(req.id, MAIN_REPLY_TIMEOUT, |reply, _, _| {
                    BridgeCommand::DevTelemetry { id: req.id, reply }
                })
            }
            // Read persistent logs directly on the IPC worker thread so the UI/render loop is never stalled.
            McpOp::DevLogs {
                level,
                target,
                limit,
            } => {
                let limit = limit.unwrap_or(DEFAULT_LOG_LIMIT).clamp(1, MAX_LOG_LIMIT);
                let resp =
                    match McpBridge::read_dev_logs(level.as_deref(), target.as_deref(), limit) {
                        Ok(entries) => McpIpcResponse::ok(req.id, McpResult::DevLogs { entries }),
                        Err(e) => McpIpcResponse::err(req.id, McpErrorCode::Internal, e),
                    };
                OutgoingResponse::plain(resp)
            }
            McpOp::DevWatchdogs => {
                self.dispatch_and_wait(req.id, MAIN_REPLY_TIMEOUT, |reply, _, _| {
                    BridgeCommand::DevWatchdogs { id: req.id, reply }
                })
            }
            McpOp::Assist { token, call } => {
                let gate = if matches!(call, AssistCall::Request { .. }) {
                    let guard = self.lock_guard();
                    if matches!(
                        guard.state(now),
                        AgentState::Active | AgentState::AwaitingApproval
                    ) {
                        return OutgoingResponse::plain(McpIpcResponse::err(
                            req.id,
                            McpErrorCode::Busy,
                            "end screen control first",
                        ));
                    }
                    Some(guard)
                } else {
                    None
                };
                let answer = self
                    .assist
                    .handle(&token.on_connection(conn_id), call, &|call| {
                        self.ask_main(call)
                    });
                drop(gate);
                // The player's card and notice follow at once.
                (self.wake)();
                OutgoingResponse::plain(match answer {
                    Ok(json) => McpIpcResponse::ok(req.id, McpResult::Assist { json }),
                    Err(error) => McpIpcResponse::err(req.id, error.code, error.message),
                })
            }
            McpOp::DevConfig { .. } | McpOp::DevFaultInject { .. } => {
                OutgoingResponse::plain(McpIpcResponse::err(
                    req.id,
                    McpErrorCode::Unsupported,
                    format!(
                        "{} is not supported on Nightjar Desktop",
                        req.op.tool_name()
                    ),
                ))
            }
        }
    }

    fn handle_agent_control(
        &self,
        conn_id: Option<u64>,
        id: u64,
        now: u64,
        action: AgentControlAction,
        reason: Option<&str>,
        limit: Option<usize>,
    ) -> McpIpcResponse {
        let mut guard = self.lock_guard();
        let (result, released) = match action {
            AgentControlAction::RequestControl => {
                if !self.stream_active.load(Ordering::Acquire) {
                    return McpIpcResponse::err(
                        id,
                        McpErrorCode::NoSession,
                        "start a Nightjar stream before requesting control",
                    );
                }
                if self.assist.in_use() {
                    return McpIpcResponse::err(
                        id,
                        McpErrorCode::Busy,
                        "end troubleshooting first",
                    );
                }
                let mut owner = self.lock_lease_owner();
                if !matches!(
                    guard.state(now),
                    AgentState::Active | AgentState::AwaitingApproval
                ) {
                    *owner = None;
                }
                if let (Some(cid), Some(current)) = (conn_id, *owner)
                    && current != cid
                {
                    (
                        Err(McpIpcError::new(
                            McpErrorCode::Busy,
                            "another MCP client already holds the agent control lease",
                        )),
                        HeldRelease::default(),
                    )
                } else {
                    let waiting = guard.state(now) == AgentState::AwaitingApproval;
                    let res = guard.request_control(now, reason);
                    if !waiting && matches!(res, Ok(AgentState::AwaitingApproval)) {
                        self.request_seq.fetch_add(1, Ordering::AcqRel);
                    }
                    if let Ok(AgentState::Active | AgentState::AwaitingApproval) = res
                        && conn_id.is_some()
                    {
                        *owner = conn_id;
                    }
                    (res, HeldRelease::default())
                }
            }
            AgentControlAction::ReleaseControl => match self.check_lease_owner(conn_id) {
                Err(err) => (Err(err), HeldRelease::default()),
                Ok(()) => {
                    *self.lock_lease_owner() = None;
                    let held = guard.release_control(now);
                    (Ok(guard.state(now)), held)
                }
            },
            AgentControlAction::SelectSpectatorDisplay => (
                Err(nightjar_core::http::native_api::mcp_ipc::McpIpcError::new(
                    McpErrorCode::Unsupported,
                    "spectator virtual displays are managed by the Rubylight host",
                )),
                HeldRelease::default(),
            ),
            AgentControlAction::PauseForHuman => match self.check_lease_owner(conn_id) {
                Err(err) => (Err(err), HeldRelease::default()),
                Ok(()) => {
                    let held = guard.note_human_input(now).unwrap_or_default();
                    (Ok(guard.state(now)), held)
                }
            },
            AgentControlAction::ApproveSession => (
                Err(McpIpcError::new(
                    McpErrorCode::Invalid,
                    "permission denied: approve_session is human-only and cannot be invoked over IPC; approve from the Nightjar UI",
                )),
                HeldRelease::default(),
            ),
            AgentControlAction::DenySession => (
                Err(McpIpcError::new(
                    McpErrorCode::Invalid,
                    "permission denied: deny_session is human-only and cannot be invoked over IPC; deny from the Nightjar UI",
                )),
                HeldRelease::default(),
            ),
            AgentControlAction::ResetKillSwitch => (
                Err(McpIpcError::new(
                    McpErrorCode::Invalid,
                    "permission denied: reset_kill_switch is human-only and cannot be invoked over IPC; reset from the Nightjar UI",
                )),
                HeldRelease::default(),
            ),
            AgentControlAction::Status | AgentControlAction::AuditTail => {
                (Ok(guard.state(now)), HeldRelease::default())
            }
        };
        let approved =
            guard.state(now) == AgentState::Active && *self.lock_lease_owner() == conn_id;
        let hud = approved.then(|| guard.hud_snapshot(now));
        let audit = if action == AgentControlAction::AuditTail {
            if !approved {
                return McpIpcResponse::err(
                    id,
                    McpErrorCode::AwaitingApproval,
                    "the action history requires approved control",
                );
            }
            Some(guard.audit_tail(limit.unwrap_or(20).clamp(1, 64)))
        } else {
            None
        };
        drop(guard);
        if !released.is_empty() {
            self.enqueue_release(released);
        }
        (self.wake)();
        match result {
            Ok(state) => McpIpcResponse::ok(
                id,
                McpResult::AgentControl {
                    state,
                    hud,
                    audit,
                    spectator_display_id: None,
                    detail: None,
                },
            ),
            Err(err) => McpIpcResponse::err(id, err.code, err.message),
        }
    }

    /// A screenshot or clipboard read waits for a frame or for the PC. When the human
    /// denied, paused or took over meanwhile, what it got is not handed to the agent.
    fn unless_control_ended(&self, expected_epoch: u64, out: OutgoingResponse) -> OutgoingResponse {
        if !out.resp.ok {
            return out;
        }
        let guard = self.lock_guard();
        if guard.preempt_epoch() == expected_epoch && guard.state(now_ms()) == AgentState::Active {
            return out;
        }
        OutgoingResponse::plain(McpIpcResponse::err(
            out.resp.id,
            McpErrorCode::Preempted,
            "agent control ended before the result was ready",
        ))
    }

    fn check_action_epoch(&self, expected_epoch: u64) -> Result<(), (McpErrorCode, String)> {
        let now = now_ms();
        let guard = self.lock_guard();
        if guard.preempt_epoch() != expected_epoch {
            return Err((
                McpErrorCode::Preempted,
                "action dropped because agent control was preempted or reset".to_owned(),
            ));
        }
        let state = guard.state(now);
        match state {
            AgentState::Active => Ok(()),
            AgentState::Disabled => Err((
                McpErrorCode::Disabled,
                "agent control is disabled".to_owned(),
            )),
            AgentState::Killed => Err((
                McpErrorCode::KillSwitch,
                "panic kill switch is active".to_owned(),
            )),
            AgentState::HumanPaused => Err((
                McpErrorCode::Preempted,
                "human takeover cooldown is active".to_owned(),
            )),
            AgentState::AwaitingApproval | AgentState::Idle => Err((
                McpErrorCode::AwaitingApproval,
                "agent control lease is no longer active".to_owned(),
            )),
        }
    }

    /// Types `text` piece by piece, each through the main loop, which looks for the human's
    /// input and checks the agent's lease before it sends one.
    fn type_in_pieces(&self, id: u64, expected_epoch: u64, text: &str) -> OutgoingResponse {
        let mut rest = text;
        loop {
            let end = rest
                .char_indices()
                .nth(TYPE_PIECE_CHARS)
                .map_or(rest.len(), |(at, _)| at);
            let (piece, later) = rest.split_at(end);
            let mut out = self.dispatch_and_wait(id, MAIN_REPLY_TIMEOUT, |reply, _, _| {
                BridgeCommand::KeyboardType {
                    id,
                    expected_epoch,
                    text: piece.to_owned(),
                    reply,
                }
            });
            let typed = text.len() - rest.len();
            if let Some(err) = out.resp.error.as_mut().filter(|_| typed > 0) {
                let chars = text[..typed].chars().count();
                err.message = format!("{} (the first {chars} characters were typed)", err.message);
            }
            if !out.resp.ok || later.is_empty() {
                return out;
            }
            rest = later;
        }
    }

    fn dispatch_and_wait(
        &self,
        id: u64,
        timeout: Duration,
        build: impl FnOnce(SyncSender<OutgoingResponse>, Instant, Arc<AtomicBool>) -> BridgeCommand,
    ) -> OutgoingResponse {
        self.wait_for_main(timeout, build).unwrap_or_else(|error| {
            OutgoingResponse::plain(McpIpcResponse::err(id, error.code, error.message))
        })
    }

    /// One call of an assistant, answered on the main thread.
    fn ask_main(&self, call: AssistCall) -> Result<Need, McpIpcError> {
        self.wait_for_main(MAIN_REPLY_TIMEOUT, |reply, _, _| BridgeCommand::Assist {
            call,
            reply,
        })?
    }

    /// Queues a command for the main thread and waits for what it sends back.
    fn wait_for_main<T>(
        &self,
        timeout: Duration,
        build: impl FnOnce(SyncSender<T>, Instant, Arc<AtomicBool>) -> BridgeCommand,
    ) -> Result<T, McpIpcError> {
        let (tx, rx) = mpsc::sync_channel(1);
        let deadline = Instant::now() + timeout;
        let cancelled = Arc::new(AtomicBool::new(false));
        let queued = QueuedCommand {
            cmd: build(tx, deadline, cancelled.clone()),
            deadline,
            cancelled: cancelled.clone(),
        };
        let timed_out = if matches!(queued.cmd, BridgeCommand::CaptureFrame(_)) {
            "Nightjar drew no picture in time. If its window is minimized or hidden, show it and capture again."
        } else {
            "timed out waiting for Nightjar main thread"
        };
        let give_up = |code, message: &str| {
            cancelled.store(true, Ordering::Release);
            Err(McpIpcError::new(code, message))
        };
        if let Err(code) = self.send_cmd(queued) {
            return give_up(code, "MCP main-loop command queue is full");
        }
        loop {
            if self.shutdown.load(Ordering::Acquire) {
                return give_up(McpErrorCode::NoSession, "MCP bridge shutting down");
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return give_up(McpErrorCode::Internal, timed_out);
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(50))) {
                Ok(answer) => return Ok(answer),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return give_up(
                        McpErrorCode::NoSession,
                        "Nightjar main thread dropped the pending request",
                    );
                }
            }
        }
    }

    fn on_disconnect(&self, conn_id: u64) {
        self.assist.disconnect(conn_id);
        let held = {
            let mut guard = self.lock_guard();
            let mut owner = self.lock_lease_owner();
            if *owner != Some(conn_id) {
                return;
            }
            *owner = None;
            guard.on_client_disconnect(now_ms())
        };
        self.enqueue_release(held);
        (self.wake)();
    }

    fn approve_shown_local(&self) -> Result<AgentState, McpIpcError> {
        let res = {
            let mut guard = self.lock_guard();
            if !self.stream_active.load(Ordering::Acquire) {
                return Err(McpIpcError::new(
                    McpErrorCode::NoSession,
                    "no active Nightjar stream",
                ));
            }
            if guard.decisions_blocked(now_ms()) {
                return Err(McpIpcError::new(
                    McpErrorCode::Preempted,
                    "wait ten seconds after control ends",
                ));
            }
            if self.shown_request_seq.load(Ordering::Acquire)
                == self.request_seq.load(Ordering::Acquire)
            {
                guard.approve_session(now_ms())
            } else {
                Err(McpIpcError::new(
                    McpErrorCode::Invalid,
                    "another agent asked for control meanwhile; check its request first",
                ))
            }
        };
        (self.wake)();
        res
    }

    fn deny_local(&self) -> HeldRelease {
        let held = {
            let mut guard = self.lock_guard();
            *self.lock_lease_owner() = None;
            guard.deny_session(now_ms())
        };
        (self.wake)();
        held
    }

    fn reset_kill_local(&self) {
        self.lock_guard().reset_kill_switch(now_ms());
        (self.wake)();
    }
}

/// Owned handle to the localhost MCP IPC bridge listener and `AgentGuard`.
pub struct McpBridge {
    shared: Arc<BridgeShared>,
    cmd_rx: Receiver<QueuedCommand>,
    pending_captures: Vec<PendingCapture>,
    work_active: bool,
    listener_thread: Option<JoinHandle<()>>,
    // Linux and macOS (unix): path and inode to verify before unlinking on Drop.
    #[cfg(unix)]
    socket_path: PathBuf,
    // Linux and macOS (unix): device/inode pair of the bound Unix socket.
    #[cfg(unix)]
    socket_identity: Option<(u64, u64)>,
    // Windows: named pipe endpoint string (kernel destroys pipe on handle close).
    #[cfg(windows)]
    _pipe_name: String,
}

impl McpBridge {
    /// Starts the localhost IPC listener using CLI options and `AgentGuardConfig`.
    ///
    /// Fails closed: `AgentGuardConfig::default().enabled` is `false`, so control leases
    /// are rejected with `McpErrorCode::Disabled` unless `cli.allow_control` is `true`.
    // Linux and macOS (unix): used by unix loopback socket integration tests.
    #[cfg(all(test, unix))]
    pub fn start(cli: &McpBridgeCli, wake: Waker) -> Result<Self, String> {
        let guard_cfg = AgentGuardConfig {
            enabled: cli.allow_control,
            ..AgentGuardConfig::default()
        };
        Self::start_with_options(guard_cfg, cli.allow_dev, cli.socket.as_deref(), wake)
    }

    /// Creates an in-process [`McpBridge`] without binding a socket or named pipe, for
    /// cross-platform unit tests covering IPC dispatch and local UI control transitions.
    #[cfg(test)]
    pub(crate) fn new_for_test(guard_cfg: AgentGuardConfig, wake: Waker) -> Self {
        Self::new_for_test_with_dev(guard_cfg, false, wake)
    }

    /// Creates an in-process [`McpBridge`] with explicit `allow_dev` opt-in for unit tests.
    #[cfg(test)]
    pub(crate) fn new_for_test_with_dev(
        guard_cfg: AgentGuardConfig,
        allow_dev: bool,
        wake: Waker,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::sync_channel(CMD_QUEUE_CAPACITY);
        let shared = Arc::new(BridgeShared {
            guard: Mutex::new(AgentGuard::new(guard_cfg)),
            assist: Assist::new(false),
            lease_owner: Mutex::new(None),
            // This constructor simulates an active stream for bridge tests.
            stream_active: AtomicBool::new(true),
            pending_releases: Mutex::new(HeldRelease::default()),
            allow_dev,
            endpoint: "test://in-process".to_owned(),
            shutdown: AtomicBool::new(false),
            capture_seq: AtomicU64::new(0),
            pending_capture_count: Arc::new(AtomicUsize::new(0)),
            last_human_epoch: AtomicU64::new(0),
            last_press_epoch: AtomicU64::new(0),
            request_seq: AtomicU64::new(0),
            shown_request_seq: AtomicU64::new(0),
            last_idle_overhead_us: AtomicU64::new(0),
            cmd_tx,
            wake,
        });
        Self {
            shared,
            cmd_rx,
            pending_captures: Vec::new(),
            work_active: false,
            listener_thread: None,
            // Linux and macOS (unix): empty path skips unlink on Drop.
            #[cfg(unix)]
            socket_path: PathBuf::new(),
            // Linux and macOS (unix): no bound socket inode for in-process test bridge.
            #[cfg(unix)]
            socket_identity: None,
            #[cfg(windows)]
            _pipe_name: String::new(),
        }
    }

    /// Dispatches a single [`McpIpcRequest`] directly through the IPC boundary in unit tests.
    #[cfg(test)]
    pub(crate) fn dispatch_ipc_for_test(&self, req: McpIpcRequest) -> McpIpcResponse {
        self.shared.handle_request(None, req).resp
    }

    /// Starts the localhost IPC listener with an explicit [`AgentGuardConfig`] and optional path
    /// (Profile B `dev_*` operations stay disabled unless enabled via [`Self::start_with_options`]).
    // Linux and macOS (unix): used only by the Unix domain socket bridge tests.
    #[cfg(all(test, unix))]
    pub fn start_with_config(
        guard_cfg: AgentGuardConfig,
        socket_override: Option<&Path>,
        wake: Waker,
    ) -> Result<Self, String> {
        Self::start_with_options(guard_cfg, false, socket_override, wake)
    }

    /// Starts the localhost IPC listener with explicit [`AgentGuardConfig`], Profile B `allow_dev`
    /// opt-in (`--mcp-allow-dev`), and optional socket/pipe override path.
    pub fn start_with_options(
        guard_cfg: AgentGuardConfig,
        allow_dev: bool,
        socket_override: Option<&Path>,
        wake: Waker,
    ) -> Result<Self, String> {
        let (cmd_tx, cmd_rx) = mpsc::sync_channel(CMD_QUEUE_CAPACITY);

        // Linux and macOS (unix): bind local Unix domain socket with peer-UID check.
        #[cfg(unix)]
        let (socket_path, endpoint) = {
            let path = os_unix::resolve_socket_path(socket_override)?;
            let ep = path.to_string_lossy().into_owned();
            (path, ep)
        };

        #[cfg(windows)]
        let (pipe_name, endpoint) = {
            let pipe = os_win::resolve_pipe_name(socket_override)?;
            (pipe.clone(), pipe)
        };

        let shared = Arc::new(BridgeShared {
            guard: Mutex::new(AgentGuard::new(guard_cfg.supervised())),
            assist: Assist::new(false),
            lease_owner: Mutex::new(None),
            stream_active: AtomicBool::new(false),
            pending_releases: Mutex::new(HeldRelease::default()),
            allow_dev,
            endpoint,
            shutdown: AtomicBool::new(false),
            capture_seq: AtomicU64::new(0),
            pending_capture_count: Arc::new(AtomicUsize::new(0)),
            last_human_epoch: AtomicU64::new(0),
            last_press_epoch: AtomicU64::new(0),
            request_seq: AtomicU64::new(0),
            shown_request_seq: AtomicU64::new(0),
            last_idle_overhead_us: AtomicU64::new(0),
            cmd_tx,
            wake,
        });

        // Linux and macOS (unix): spawn the Unix domain socket listener thread.
        #[cfg(unix)]
        let (listener_thread, socket_identity) =
            os_unix::spawn_listener(&socket_path, shared.clone())?;
        #[cfg(windows)]
        let listener_thread = os_win::spawn_listener(&pipe_name, shared.clone())?;

        Ok(Self {
            shared,
            cmd_rx,
            pending_captures: Vec::new(),
            work_active: false,
            listener_thread: Some(listener_thread),
            // Linux and macOS (unix): store socket path & inode for safe unlink on Drop.
            #[cfg(unix)]
            socket_path,
            // Linux and macOS (unix): store bound socket inode for safe unlink on Drop.
            #[cfg(unix)]
            socket_identity: Some(socket_identity),
            #[cfg(windows)]
            _pipe_name: pipe_name,
        })
    }

    /// Updates the live [`AgentGuardConfig`] and returns any held inputs to release if disabled.
    pub fn update_config(&self, config: AgentGuardConfig) -> HeldRelease {
        let disabled = !config.enabled;
        let held = {
            let mut guard = self.shared.lock_guard();
            if disabled {
                *self.shared.lock_lease_owner() = None;
            }
            guard.update_config(config.supervised())
        };
        (self.shared.wake)();
        held
    }

    pub fn decisions_blocked(&self) -> bool {
        self.shared.lock_guard().decisions_blocked(now_ms())
    }

    /// Returns the currently configured panic kill-switch hotkey spec.
    pub fn panic_hotkey(&self) -> String {
        self.shared.lock_guard().config().panic_hotkey.clone()
    }

    /// Approves the pending agent control request from the human UI, provided that it is the
    /// one the last [`Self::hud_snapshot`] showed. The agent that made that one may have left
    /// between the click and this call, and another one may be asking.
    pub fn approve_shown_session(&self) -> Result<AgentState, McpIpcError> {
        self.shared.approve_shown_local()
    }

    /// Approves whatever request is pending, for tests that show nothing.
    #[cfg(test)]
    pub fn approve_session(&self) -> Result<AgentState, McpIpcError> {
        let _ = self.hud_snapshot();
        self.approve_shown_session()
    }

    pub(crate) fn end_unattended_control(&self) -> Option<HeldRelease> {
        let mut guard = self.shared.lock_guard();
        if !matches!(
            guard.state(now_ms()),
            AgentState::Active | AgentState::AwaitingApproval
        ) {
            return None;
        }
        *self.shared.lock_lease_owner() = None;
        Some(guard.revoke_session(now_ms()))
    }

    /// Denies a pending or active agent control session from the human UI.
    pub fn deny_session(&self) -> HeldRelease {
        self.shared.deny_local()
    }

    /// Clears the panic kill switch so new agent control requests are allowed again.
    pub fn reset_killed(&self) {
        self.shared.reset_kill_local();
    }

    /// Returns identity and capability metadata for this bridge.
    // Linux and macOS (unix): exercised by unix loopback socket integration tests.
    #[cfg(all(test, unix))]
    pub fn bridge_info(&self) -> BridgeInfo {
        self.shared.bridge_info()
    }

    pub(crate) fn watch_pin(&self, pin: &mut crate::pin_ui::PinLock) {
        let bridge = Arc::downgrade(&self.shared);
        pin.on_raise(move || {
            if let Some(shared) = bridge.upgrade() {
                shared.assist.set_enabled(false);
            }
        });
    }

    /// AI troubleshooting's consent and proposals.
    pub(crate) fn assist(&self) -> &Assist {
        &self.shared.assist
    }

    /// Whether computer use is on: only then may a status name the game.
    pub(crate) fn control_enabled(&self) -> bool {
        self.shared.lock_guard().config().enabled
    }

    /// Returns the current [`AgentHudSnapshot`] for overlay rendering.
    pub fn hud_snapshot(&self) -> AgentHudSnapshot {
        let guard = self.shared.lock_guard();
        let seq = self.shared.request_seq.load(Ordering::Acquire);
        self.shared.shown_request_seq.store(seq, Ordering::Release);
        guard.hud_snapshot(now_ms())
    }

    /// One lock binds the question and button identity to the request on screen.
    pub(crate) fn stream_hud(&self) -> (AgentHudSnapshot, crate::ui::stream_hud::StreamConsent) {
        let guard = self.shared.lock_guard();
        let request = self.shared.request_seq.load(Ordering::Acquire);
        self.shared
            .shown_request_seq
            .store(request, Ordering::Release);
        let now = now_ms();
        (
            guard.hud_snapshot(now),
            crate::ui::stream_hud::StreamConsent {
                request,
                reason: guard.control_reason().to_owned(),
                minutes_left: guard.remaining_ms(now).div_ceil(60_000),
            },
        )
    }

    /// Records the last idle poll overhead in microseconds for `DevTelemetry`.
    pub fn set_idle_overhead_us(&self, us: u64) {
        self.shared
            .last_idle_overhead_us
            .store(us, Ordering::Relaxed);
    }

    /// Call before [`Self::sync_human_input_epoch`]. Skips what the human did since the last
    /// poll if it was only mouse movement and still belongs to their click on Approve.
    pub fn skip_settling_motion(&self, epoch: u64, press_epoch: u64) {
        if epoch == self.shared.last_human_epoch.load(Ordering::Acquire) {
            return;
        }
        let pressed = self
            .shared
            .last_press_epoch
            .swap(press_epoch, Ordering::AcqRel)
            != press_epoch;
        if !pressed && self.shared.lock_guard().is_settling(now_ms()) {
            self.shared.last_human_epoch.store(epoch, Ordering::Release);
        }
    }

    /// Checks whether the physical human-input epoch advanced since the last poll.
    /// If so, notifies `AgentGuard` and returns any held agent inputs to release immediately.
    pub fn sync_human_input_epoch(&self, epoch: u64) -> Option<HeldRelease> {
        let prev = self.shared.last_human_epoch.load(Ordering::Acquire);
        if epoch == prev {
            return None;
        }
        self.shared.last_human_epoch.store(epoch, Ordering::Release);
        self.shared.lock_guard().note_human_input(now_ms())
    }

    /// Triggers the global panic kill switch and returns any held agent inputs to release.
    pub fn trigger_panic_kill_switch(&self) -> HeldRelease {
        let mut guard = self.shared.lock_guard();
        *self.shared.lock_lease_owner() = None;
        guard.trigger_panic_kill_switch(now_ms())
    }

    /// Pauses active agent control for human override cooldown without modifying the physical
    /// input epoch, returning any held agent inputs that must be released immediately.
    pub fn pause_for_human(&self) -> Option<HeldRelease> {
        self.shared.lock_guard().note_human_input(now_ms())
    }

    /// Sweeps the stuck-key/button watchdog and returns any expired held inputs to release.
    pub fn sweep_watchdog(&self) -> HeldRelease {
        self.shared.lock_guard().sweep_watchdog(now_ms())
    }

    pub(crate) fn set_work_active(&mut self, work_active: bool) {
        if self.work_active != work_active {
            self.work_active = work_active;
            let _ = self.on_stream_end();
            self.shared.assist.target_changed();
        }
    }

    /// No pending request, queued action or approved target crosses a stream boundary.
    pub fn set_stream_active(&mut self, active: bool) -> HeldRelease {
        if self.shared.stream_active.load(Ordering::Acquire) == active {
            return HeldRelease::default();
        }
        self.shared.assist.target_changed();
        self.fail_pending_captures(McpErrorCode::NoSession, "streaming session changed");
        let mut guard = self.shared.lock_guard();
        self.shared.stream_active.store(active, Ordering::Release);
        self.shared.request_seq.fetch_add(1, Ordering::AcqRel);
        *self.shared.lock_lease_owner() = None;
        guard.release_control(now_ms())
    }

    pub fn on_stream_end(&mut self) -> HeldRelease {
        self.set_stream_active(false)
    }

    /// Returns `true` when at least one non-expired, non-cancelled single-frame `ScreenCapture`
    /// is awaiting readback.
    pub fn has_pending_capture(&self) -> bool {
        self.pending_captures
            .iter()
            .any(|cap| !cap.is_expired_or_cancelled())
            || self.shared.pending_capture_count.load(Ordering::Acquire) > 0
    }

    /// Drops any expired or cancelled queued captures (each `CaptureSlot` decrements the wake
    /// counter exactly once on drop).
    pub fn prune_expired_captures(&mut self) {
        self.pending_captures
            .retain(|cap| !cap.is_expired_or_cancelled());
    }

    /// Queues a `PendingCapture` so the render callback fulfills it on the next frame.
    /// Caller assumes ownership of the counter slot reserved before `send_cmd`.
    pub(crate) fn queue_capture(&mut self, cap: PendingCapture) {
        self.pending_captures.push(cap);
    }

    /// Verifies that `expected_epoch` still matches `AgentGuard::preempt_epoch()` and that
    /// the guard is still [`AgentState::Active`].
    pub fn check_action_epoch(&self, expected_epoch: u64) -> Result<(), (McpErrorCode, String)> {
        self.shared.check_action_epoch(expected_epoch)
    }

    /// [`Self::check_action_epoch`] for a worker thread, which asks again right before it acts.
    pub fn action_check(
        &self,
        expected_epoch: u64,
    ) -> impl Fn() -> Result<(), (McpErrorCode, String)> + Send + 'static + use<> {
        let shared = Arc::clone(&self.shared);
        move || shared.check_action_epoch(expected_epoch)
    }

    /// Builds a [`SessionStatusResult`] snapshot from live stream/app metadata and `AgentGuard`.
    pub fn build_session_status(
        &self,
        streaming: bool,
        mode: &str,
        active_app: Option<String>,
        geometry: DisplayGeometry,
        stream_held: (usize, usize),
    ) -> SessionStatusResult {
        let now = now_ms();
        let guard = self.shared.lock_guard();
        let agent_state = guard.state(now);
        SessionStatusResult {
            target: McpTarget::Nightjar,
            streaming,
            mode: mode.to_owned(),
            active_app,
            geometry,
            agent_state,
            human_override_active: agent_state == AgentState::HumanPaused,
            cooldown_remaining_ms: guard.cooldown_remaining_ms(now),
            takeover_hotkey: guard.config().panic_hotkey.clone(),
            held_keys: stream_held.0.max(guard.held_keys_count()),
            held_buttons: stream_held.1.max(guard.held_buttons_count()),
            audit_count: guard.audit_len(),
        }
    }

    /// Builds a [`WatchdogReport`] for `DevWatchdogs`.
    pub fn build_watchdog_report(&self, stream_held: (usize, usize)) -> WatchdogReport {
        let guard = self.shared.lock_guard();
        let held_keys_count = stream_held.0.max(guard.held_keys_count());
        let held_buttons_count = stream_held.1.max(guard.held_buttons_count());
        WatchdogReport {
            virtual_display_active: false,
            virtual_display_orphaned: false,
            audio_route_active: false,
            audio_restored_cleanly: true,
            held_keys_count,
            held_buttons_count,
            agent_watchdog_ok: held_keys_count == 0 && held_buttons_count == 0,
        }
    }

    /// Drains all pending commands currently queued from IPC threads (non-blocking),
    /// immediately dropping any non-release command whose monotonic deadline elapsed or
    /// whose IPC waiter was cancelled.
    pub(crate) fn drain_commands(&mut self) -> Vec<QueuedCommand> {
        let mut out = Vec::new();
        let held = self.shared.take_pending_release();
        if !held.is_empty() {
            out.push(QueuedCommand {
                cmd: BridgeCommand::ReleaseHeld(held),
                deadline: Instant::now() + Duration::from_secs(3600),
                cancelled: Arc::new(AtomicBool::new(false)),
            });
        }
        while let Ok(queued) = self.cmd_rx.try_recv() {
            if queued.is_expired_or_cancelled() {
                continue;
            }
            out.push(queued);
        }
        out
    }

    /// Fulfills all pending single-frame capture requests using the raw RGBA buffer read
    /// from the renderer. Heavy cropping/resizing/PNG/JPEG/base64 encoding runs off the
    /// render thread on a dedicated worker.
    pub fn fulfill_captures(
        &mut self,
        captured: Result<(u32, u32, Vec<u8>), String>,
        geometry: DisplayGeometry,
    ) {
        let pending: Vec<PendingCapture> = self
            .pending_captures
            .drain(..)
            .filter_map(|mut cap| {
                cap.release_slot();
                (!cap.is_expired_or_cancelled()).then_some(cap)
            })
            .collect();
        if pending.is_empty() {
            return;
        }
        let (width, height, rgba) = match captured {
            Ok(data) => data,
            Err(err) => {
                for cap in pending {
                    let _ = cap.reply.send(OutgoingResponse::plain(McpIpcResponse::err(
                        cap.id,
                        McpErrorCode::Internal,
                        format!("frame readback failed: {err}"),
                    )));
                }
                return;
            }
        };
        let seq = self.shared.capture_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let timestamp_ms = now_ms();
        let rgba = Arc::new(rgba);
        let _ = std::thread::Builder::new()
            .name("nightjar-mcp-encode".into())
            .spawn(move || {
                for cap in pending {
                    if cap.is_expired_or_cancelled() {
                        continue;
                    }
                    let resp = encode_capture_response(
                        &cap,
                        width,
                        height,
                        &rgba,
                        &geometry,
                        seq,
                        timestamp_ms,
                    );
                    let _ = cap.reply.send(resp);
                }
            });
    }

    /// Fails all queued captures immediately (e.g. when no session is active).
    pub fn fail_pending_captures(&mut self, code: McpErrorCode, message: &str) {
        for cap in self.pending_captures.drain(..) {
            let _ = cap.reply.send(OutgoingResponse::plain(McpIpcResponse::err(
                cap.id,
                code,
                message.to_owned(),
            )));
        }
    }

    /// Last measured idle overhead in microseconds.
    pub fn idle_overhead_us(&self) -> u64 {
        self.shared.last_idle_overhead_us.load(Ordering::Relaxed)
    }

    /// Returns a default [`DisplayGeometry`] when not actively streaming.
    pub fn idle_geometry() -> DisplayGeometry {
        DisplayGeometry {
            stream_width: 0,
            stream_height: 0,
            logical_width: 0,
            logical_height: 0,
            dpi_scale: 1.0,
            display_id: None,
            spectator_isolated: false,
        }
    }

    /// Reads a bounded tail of the persistent Nightjar log file for `DevLogs`.
    /// Runs on the IPC worker thread so it never stalls the UI/render loop.
    pub fn read_dev_logs(
        level: Option<&str>,
        target: Option<&str>,
        limit: usize,
    ) -> Result<Vec<DevLogEntry>, String> {
        let lines = log_end().map_err(|e| e.to_string())?;
        let level_filter = level.map(str::to_ascii_lowercase);
        let target_filter = target.map(str::to_ascii_lowercase);
        let mut entries = Vec::new();
        for line in lines.lines().rev() {
            if let Some(ref lvl) = level_filter
                && !line.to_ascii_lowercase().contains(lvl)
            {
                continue;
            }
            if let Some(ref tgt) = target_filter
                && !line.to_ascii_lowercase().contains(tgt)
            {
                continue;
            }
            entries.push(DevLogEntry {
                timestamp_ms: now_ms(),
                level: "INFO".to_owned(),
                target: "nightjar".to_owned(),
                message: line.to_owned(),
            });
            if entries.len() >= limit {
                break;
            }
        }
        entries.reverse();
        Ok(entries)
    }

    /// Fills a default `DevTelemetry` response when no session is active.
    pub fn no_session_telemetry(id: u64) -> McpIpcResponse {
        McpIpcResponse::err(id, McpErrorCode::NoSession, "no active streaming session")
    }

    /// Helper wrapping a live [`TelemetrySnapshot`] into an OK IPC response.
    pub fn ok_telemetry(id: u64, snap: TelemetrySnapshot) -> McpIpcResponse {
        McpIpcResponse::ok(id, McpResult::DevTelemetry(snap))
    }
}

/// Brings `bridge` in line with the settings and the command line: opens it, changes it, and
/// closes it as soon as nothing asks for it any more. Gives back the keys and buttons an
/// assistant still held, for the stream to let go.
pub(crate) fn follow(
    bridge: &mut Option<McpBridge>,
    settings: &Settings,
    cli: &McpBridgeCli,
    waker: &Waker,
) -> (HeldRelease, McpBridgeStatus) {
    // The local listener may be recreated while the last click is still held.
    static DECISIONS_HELD_UNTIL: AtomicU64 = AtomicU64::new(0);
    let mut config = settings.mcp_guard_config();
    config.enabled |= cli.allow_control;
    let troubleshooting = settings.mcp_allow_requests;
    if !(config.enabled || troubleshooting || cli.asks_for_bridge()) {
        let held = bridge
            .take()
            .map(|old| {
                let until = old.shared.lock_guard().hold_on_shutdown(now_ms());
                DECISIONS_HELD_UNTIL.fetch_max(until, Ordering::AcqRel);
                old.close()
            })
            .unwrap_or_default();
        return (held, McpBridgeStatus::Stopped);
    }
    if let Some(bridge) = bridge.as_ref() {
        bridge.assist().set_enabled(troubleshooting);
        return (bridge.update_config(config), McpBridgeStatus::Ready);
    }
    let status = match McpBridge::start_with_options(
        config,
        cli.allow_dev,
        cli.socket.as_deref(),
        waker.clone(),
    ) {
        Ok(started) => {
            started
                .shared
                .lock_guard()
                .hold_decisions_until(DECISIONS_HELD_UNTIL.load(Ordering::Acquire));
            started.assist().set_enabled(troubleshooting);
            *bridge = Some(started);
            McpBridgeStatus::Ready
        }
        Err(error) => {
            eprintln!("nightjar: MCP bridge failed to start: {error}");
            McpBridgeStatus::Failed(error)
        }
    };
    (HeldRelease::default(), status)
}

impl McpBridge {
    /// Ends every access and closes the socket or pipe before it returns.
    fn close(self) -> HeldRelease {
        self.shared.assist.set_enabled(false);
        let held = self.update_config(AgentGuardConfig {
            enabled: false,
            ..AgentGuardConfig::default()
        });
        self.shared.enqueue_release(held);
        self.shared.take_pending_release()
    }
}

impl Drop for McpBridge {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        self.fail_pending_captures(McpErrorCode::NoSession, "MCP bridge shutting down");
        if let Some(handle) = self.listener_thread.take() {
            let _ = handle.join();
        }
        // Linux and macOS (unix): unlink only if `(dev, ino)` still matches the bound socket.
        #[cfg(unix)]
        if !self.socket_path.as_os_str().is_empty()
            && let Some((dev, ino)) = self.socket_identity
        {
            use std::os::unix::fs::MetadataExt;
            let same_inode = std::fs::symlink_metadata(&self.socket_path)
                .is_ok_and(|meta| meta.dev() == dev && meta.ino() == ino);
            if same_inode {
                let _ = std::fs::remove_file(&self.socket_path);
            }
        }
    }
}

/// Reads bounded NDJSON lines from `reader`, dispatches each request scoped to `conn_id`,
/// writes responses to `writer`, and runs `shared.on_disconnect(conn_id)` when the connection closes.
fn serve_connection<R: Read, W: Write>(
    mut reader: R,
    mut writer: W,
    conn_id: u64,
    shared: &Arc<BridgeShared>,
) {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut overflow = false;
    loop {
        if shared.shutdown.load(Ordering::Acquire) {
            break;
        }
        let n = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(_) => break,
        };
        let mut slice = &chunk[..n];
        while let Some(pos) = slice.iter().position(|&b| b == b'\n') {
            let part = &slice[..pos];
            slice = &slice[pos + 1..];
            let out = if overflow || buf.len() + part.len() > MAX_IPC_REQUEST_BYTES {
                overflow = false;
                buf.clear();
                OutgoingResponse::plain(McpIpcResponse::err(
                    0,
                    McpErrorCode::Invalid,
                    "request frame exceeded 64 KiB limit",
                ))
            } else {
                buf.extend_from_slice(part);
                let line = std::mem::take(&mut buf);
                if line.iter().all(|b| b.is_ascii_whitespace()) {
                    continue;
                }
                match parse_request_line(&line) {
                    Ok(req) => shared.handle_request(Some(conn_id), req),
                    Err(resp) => OutgoingResponse::plain(*resp),
                }
            };
            if !write_response(&mut writer, out, shared, conn_id) {
                shared.on_disconnect(conn_id);
                return;
            }
        }
        if !slice.is_empty() {
            if buf.len() + slice.len() > MAX_IPC_REQUEST_BYTES {
                overflow = true;
                buf.clear();
            } else if !overflow {
                buf.extend_from_slice(slice);
            }
        }
    }
    shared.on_disconnect(conn_id);
}

fn parse_request_line(line: &[u8]) -> Result<McpIpcRequest, Box<McpIpcResponse>> {
    if let Ok(req) = serde_json::from_slice::<McpIpcRequest>(line) {
        return Ok(req);
    }
    if let Ok(env) = serde_json::from_slice::<McpEnvelope>(line) {
        if env.is_expired(now_ms()) {
            return Err(Box::new(McpIpcResponse::err(
                env.request.id,
                McpErrorCode::Busy,
                "request envelope deadline expired before execution",
            )));
        }
        return Ok(env.request);
    }
    let err = serde_json::from_slice::<McpIpcRequest>(line)
        .expect_err("raw McpIpcRequest deserialization failed above");
    Err(Box::new(McpIpcResponse::err(
        0,
        McpErrorCode::Invalid,
        format!("invalid JSON: {err}"),
    )))
}

fn write_response<W: Write>(
    writer: &mut W,
    out: OutgoingResponse,
    shared: &BridgeShared,
    conn_id: u64,
) -> bool {
    let id = out.resp.id;
    let encoded_res = (|| -> Result<Vec<u8>, serde_json::Error> {
        let mut value = serde_json::to_value(&out.resp)?;
        if let Some(result_obj) = value
            .get_mut("result")
            .and_then(serde_json::Value::as_object_mut)
        {
            match out.resp.result.as_ref() {
                Some(McpResult::SessionStatus(_)) => {
                    result_obj.insert(
                        "bridge_info".to_owned(),
                        serde_json::to_value(shared.bridge_info().for_control_owner({
                            let guard = shared.lock_guard();
                            guard.state(now_ms()) == AgentState::Active
                                && *shared.lock_lease_owner() == Some(conn_id)
                        }))?,
                    );
                }
                Some(McpResult::ScreenCapture(cap)) => {
                    result_obj.insert("frame_seq".to_owned(), serde_json::Value::from(cap.seq));
                    if let Some(ts) = out.capture_timestamp_ms {
                        result_obj.insert("timestamp_ms".to_owned(), serde_json::Value::from(ts));
                    }
                    if let Some(fmt) = cap.format {
                        let name = match fmt {
                            CaptureFormat::Webp => "webp",
                            CaptureFormat::Jpeg => "jpeg",
                            CaptureFormat::Png => "png",
                        };
                        result_obj
                            .insert("encoded_format".to_owned(), serde_json::Value::from(name));
                    }
                }
                _ => {}
            }
        }
        serde_json::to_vec(&value)
    })();
    let mut encoded = match encoded_res {
        Ok(bytes) => bytes,
        Err(e) => {
            let fallback = McpIpcResponse::err(
                id,
                McpErrorCode::Internal,
                format!("failed to serialize response: {e}"),
            );
            match serde_json::to_vec(&fallback) {
                Ok(b) => b,
                Err(_) => return false,
            }
        }
    };
    if encoded.len() + 1 > MAX_IPC_RESPONSE_BYTES {
        let fallback = McpIpcResponse::err(
            id,
            McpErrorCode::Internal,
            "response frame exceeded 16 MiB limit",
        );
        encoded = match serde_json::to_vec(&fallback) {
            Ok(b) => b,
            Err(_) => return false,
        };
    }
    encoded.push(b'\n');
    writer.write_all(&encoded).is_ok() && writer.flush().is_ok()
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3_u64);
    }
    hash
}

fn bounded_capture_limits(
    src_w: u32,
    src_h: u32,
    crop: Option<CaptureCrop>,
    max_width: Option<u32>,
    max_height: Option<u32>,
    raw_rgba: bool,
) -> (Option<u32>, Option<u32>) {
    let mut mw = Some(
        max_width
            .filter(|&w| w > 0)
            .unwrap_or(DEFAULT_MAX_CAPTURE_WIDTH),
    );
    let mut mh = Some(
        max_height
            .filter(|&h| h > 0)
            .unwrap_or(DEFAULT_MAX_CAPTURE_HEIGHT),
    );
    if raw_rgba {
        let (cw, ch) = crop.map_or((src_w, src_h), |c| (c.width.max(1), c.height.max(1)));
        let mut scale = 1.0_f64;
        if let Some(w) = mw
            && cw > w
        {
            scale = scale.min(f64::from(w) / f64::from(cw));
        }
        if let Some(h) = mh
            && ch > h
        {
            scale = scale.min(f64::from(h) / f64::from(ch));
        }
        let est_w = (f64::from(cw) * scale).round().max(1.0) as u64;
        let est_h = (f64::from(ch) * scale).round().max(1.0) as u64;
        if est_w.saturating_mul(est_h) > MAX_RAW_CAPTURE_PIXELS {
            let cap_scale = (MAX_RAW_CAPTURE_PIXELS as f64 / (cw as f64 * ch as f64)).sqrt();
            mw = Some((f64::from(cw) * cap_scale).floor().max(1.0) as u32);
            mh = Some((f64::from(ch) * cap_scale).floor().max(1.0) as u32);
        }
    }
    (mw, mh)
}

fn encode_capture_response(
    cap: &PendingCapture,
    src_w: u32,
    src_h: u32,
    src_rgba: &[u8],
    geometry: &DisplayGeometry,
    seq: u64,
    timestamp_ms: u64,
) -> OutgoingResponse {
    let (eff_w, eff_h) = bounded_capture_limits(
        src_w,
        src_h,
        cap.crop,
        cap.max_width,
        cap.max_height,
        cap.raw_rgba,
    );
    let (mut rgba, w, h) = match crop_and_scale_rgba(src_rgba, src_w, src_h, cap.crop, eff_w, eff_h)
    {
        Ok(res) => res,
        Err(e) => {
            return OutgoingResponse::plain(McpIpcResponse::err(cap.id, McpErrorCode::Invalid, e));
        }
    };
    for px in rgba.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    let frame_hash = fnv1a_64(&rgba);
    if cap.raw_rgba {
        return OutgoingResponse {
            resp: McpIpcResponse::ok(
                cap.id,
                McpResult::ScreenCapture(FrameCaptureResult {
                    width: w,
                    height: h,
                    rgba_base64: Some(encode_capture_base64(&rgba)),
                    encoded_base64: None,
                    format: None,
                    geometry: geometry.clone(),
                    seq,
                    frame_hash,
                }),
            ),
            capture_timestamp_ms: Some(timestamp_ms),
        };
    }
    let fmt = cap.format.unwrap_or(CaptureFormat::Png);
    let mut encoded = std::io::Cursor::new(Vec::new());
    let encode_res = match fmt {
        CaptureFormat::Png => image::write_buffer_with_format(
            &mut encoded,
            &rgba,
            w,
            h,
            image::ColorType::Rgba8,
            image::ImageFormat::Png,
        )
        .map_err(|e| e.to_string()),
        CaptureFormat::Jpeg => {
            let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
            for px in rgba.as_chunks::<4>().0 {
                rgb.extend_from_slice(&px[..3]);
            }
            let quality = cap.quality.unwrap_or(85).clamp(1, 100);
            let mut encoder =
                image::codecs::jpeg::JpegEncoder::new_with_quality(&mut encoded, quality);
            encoder
                .encode(&rgb, w, h, image::ColorType::Rgb8.into())
                .map_err(|e| e.to_string())
        }
        CaptureFormat::Webp => {
            return OutgoingResponse::plain(McpIpcResponse::err(
                cap.id,
                McpErrorCode::Unsupported,
                "WebP encoding is not built into Nightjar Desktop; request png, jpeg, or raw_rgba",
            ));
        }
    };
    if let Err(e) = encode_res {
        return OutgoingResponse::plain(McpIpcResponse::err(
            cap.id,
            McpErrorCode::Internal,
            format!("image encoding failed: {e}"),
        ));
    }
    OutgoingResponse {
        resp: McpIpcResponse::ok(
            cap.id,
            McpResult::ScreenCapture(FrameCaptureResult {
                width: w,
                height: h,
                rgba_base64: None,
                encoded_base64: Some(encode_capture_base64(encoded.get_ref())),
                format: Some(fmt),
                geometry: geometry.clone(),
                seq,
                frame_hash,
            }),
        ),
        capture_timestamp_ms: Some(timestamp_ms),
    }
}

// Linux and macOS (unix): local Unix domain socket IPC with peer-UID verification.
#[cfg(unix)]
mod os_unix {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};

    const IO_POLL_TIMEOUT: Duration = Duration::from_millis(100);

    pub(super) fn resolve_socket_path(override_path: Option<&Path>) -> Result<PathBuf, String> {
        let path = if let Some(custom) = override_path {
            custom.to_path_buf()
        } else {
            default_socket_path()?
        };
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            // SAFETY: `geteuid` takes no arguments and cannot fail.
            let me = unsafe { libc::geteuid() };
            match std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)
            {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => {
                    return Err(format!("create MCP socket dir {}: {e}", parent.display()));
                }
            }
            let meta = std::fs::symlink_metadata(parent)
                .map_err(|e| format!("inspect MCP socket dir {}: {e}", parent.display()))?;
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(format!(
                    "MCP socket dir {} is not a real directory",
                    parent.display()
                ));
            }
            if meta.uid() != me {
                return Err(format!(
                    "MCP socket dir {} is not owned by this user",
                    parent.display()
                ));
            }
            if (meta.mode() & 0o077) != 0 {
                return Err(format!(
                    "MCP socket dir {} permissions must be 0700 (got {:o})",
                    parent.display(),
                    meta.mode() & 0o777
                ));
            }
        }
        Ok(path)
    }

    #[cfg(target_os = "linux")]
    fn default_socket_path() -> Result<PathBuf, String> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .ok_or_else(|| "XDG_RUNTIME_DIR is not set for nightjar-mcp socket".to_owned())?;
        Ok(PathBuf::from(runtime).join("nightjar-mcp").join("mcp.sock"))
    }

    #[cfg(target_os = "macos")]
    fn default_socket_path() -> Result<PathBuf, String> {
        // SAFETY: geteuid takes no arguments and cannot fail.
        let uid = unsafe { libc::geteuid() };
        Ok(std::env::temp_dir()
            .join(format!("nightjar-mcp-{uid}"))
            .join("mcp.sock"))
    }

    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    fn default_socket_path() -> Result<PathBuf, String> {
        Err("MCP bridge Unix socket is not supported on iOS/tvOS".to_owned())
    }

    #[cfg(target_os = "linux")]
    fn peer_user(conn: &UnixStream) -> Option<u32> {
        // SAFETY: zeroed ucred is valid; getsockopt writes at most size_of::<libc::ucred>().
        unsafe {
            let mut peer: libc::ucred = std::mem::zeroed();
            let mut size = size_of::<libc::ucred>() as libc::socklen_t;
            let rc = libc::getsockopt(
                conn.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&raw mut peer).cast(),
                &mut size,
            );
            (rc == 0 && size as usize == size_of::<libc::ucred>()).then_some(peer.uid)
        }
    }

    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    fn peer_user(conn: &UnixStream) -> Option<u32> {
        let (mut uid, mut gid) = (0, 0);
        // SAFETY: getpeereid writes effective peer UID/GID for the connected Unix socket.
        (unsafe { libc::getpeereid(conn.as_raw_fd(), &mut uid, &mut gid) } == 0).then_some(uid)
    }

    pub(super) fn same_user(peer: Option<u32>, me: u32) -> bool {
        peer == Some(me)
    }

    pub(super) fn with_this_user(conn: &UnixStream) -> bool {
        // SAFETY: geteuid takes no arguments and cannot fail.
        same_user(peer_user(conn), unsafe { libc::geteuid() })
    }

    pub(super) fn spawn_listener(
        path: &Path,
        shared: Arc<BridgeShared>,
    ) -> Result<(JoinHandle<()>, (u64, u64)), String> {
        let listener = match UnixListener::bind(path) {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                let existing = std::fs::symlink_metadata(path)
                    .map_err(|me| format!("inspect stale MCP socket {}: {me}", path.display()))?;
                if !existing.file_type().is_socket() {
                    return Err(format!(
                        "refusing to remove non-socket path {}",
                        path.display()
                    ));
                }
                if UnixStream::connect(path).is_ok() {
                    return Err(format!("MCP socket already in use: {}", path.display()));
                }
                std::fs::remove_file(path)
                    .map_err(|rm| format!("remove stale MCP socket {}: {rm}", path.display()))?;
                UnixListener::bind(path)
                    .map_err(|b| format!("bind MCP socket {}: {b}", path.display()))?
            }
            Err(e) => return Err(format!("bind MCP socket {}: {e}", path.display())),
        };
        let bound_meta = std::fs::symlink_metadata(path)
            .map_err(|e| format!("inspect bound MCP socket {}: {e}", path.display()))?;
        if !bound_meta.file_type().is_socket() {
            return Err(format!("bound path {} is not a socket", path.display()));
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("set MCP socket permissions {}: {e}", path.display()))?;
        let identity = (bound_meta.dev(), bound_meta.ino());
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set MCP socket nonblocking: {e}"))?;
        let handle = std::thread::Builder::new()
            .name("nightjar-mcp-ipc".into())
            .spawn(move || {
                let mut next_conn_id = 1u64;
                let mut workers: Vec<JoinHandle<()>> = Vec::new();
                while !shared.shutdown.load(Ordering::Acquire) {
                    workers.retain(|h| !h.is_finished());
                    if workers.len() >= MAX_CONCURRENT_IPC_CONNS {
                        std::thread::sleep(Duration::from_millis(20));
                        continue;
                    }
                    match listener.accept() {
                        Ok((conn, _)) => {
                            if !with_this_user(&conn) {
                                eprintln!(
                                    "nightjar: mcp_bridge: rejected peer with mismatched UID"
                                );
                                continue;
                            }
                            let _ = conn.set_nonblocking(false);
                            let _ = conn.set_read_timeout(Some(IO_POLL_TIMEOUT));
                            let _ = conn.set_write_timeout(Some(Duration::from_secs(2)));
                            let Ok(writer) = conn.try_clone() else {
                                continue;
                            };
                            let conn_id = next_conn_id;
                            next_conn_id = next_conn_id.wrapping_add(1).max(1);
                            let conn_shared = Arc::clone(&shared);
                            if let Ok(handle) = std::thread::Builder::new()
                                .name("nightjar-mcp-conn".into())
                                .spawn(move || {
                                    serve_connection(conn, writer, conn_id, &conn_shared)
                                })
                            {
                                workers.push(handle);
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        Err(e) => {
                            eprintln!("nightjar: mcp_bridge: accept error: {e}");
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
                for handle in workers {
                    let _ = handle.join();
                }
            })
            .map_err(|e| format!("spawn MCP listener thread: {e}"))?;
        Ok((handle, identity))
    }
}

#[cfg(windows)]
mod os_win {
    use super::*;
    use std::io;
    use windows::Win32::Foundation::{
        CloseHandle, ERROR_IO_PENDING, ERROR_NO_DATA, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL,
        LocalFree, WAIT_OBJECT_0,
    };
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
    };
    use windows::Win32::Security::{
        EqualSid, GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile,
        WriteFile,
    };
    use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, GetCurrentProcess, OpenProcessToken, WaitForSingleObject,
    };
    use windows::core::{PCWSTR, PWSTR};

    const IO_TIMEOUT_MS: u32 = 250;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    struct User(Vec<u64>);

    impl User {
        fn current() -> Option<Self> {
            // SAFETY: token handle closed locally; buffer sized by first call.
            unsafe {
                let mut token = HANDLE::default();
                OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
                let mut size = 0;
                let _ = GetTokenInformation(token, TokenUser, None, 0, &mut size);
                let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
                let read = GetTokenInformation(
                    token,
                    TokenUser,
                    Some(buffer.as_mut_ptr().cast()),
                    size,
                    &mut size,
                );
                let _ = CloseHandle(token);
                read.ok()?;
                Some(Self(buffer))
            }
        }

        fn sid(&self) -> PSID {
            // SAFETY: buffer holds a valid TOKEN_USER returned by GetTokenInformation.
            unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }

        fn text(&self) -> Option<String> {
            let mut text = PWSTR::null();
            // SAFETY: valid SID; copied string freed with LocalFree.
            unsafe {
                ConvertSidToStringSidW(self.sid(), &mut text).ok()?;
                let copy = text.to_string().ok();
                let _ = LocalFree(Some(HLOCAL(text.0.cast())));
                copy
            }
        }

        fn owns(&self, pipe: HANDLE) -> bool {
            let mut owner = PSID::default();
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            // SAFETY: valid pipe handle; descriptor freed after EqualSid.
            unsafe {
                if GetSecurityInfo(
                    pipe,
                    SE_KERNEL_OBJECT,
                    OWNER_SECURITY_INFORMATION,
                    Some(&mut owner),
                    None,
                    None,
                    None,
                    Some(&mut descriptor),
                )
                .is_err()
                {
                    return false;
                }
                let same = EqualSid(owner, self.sid()).is_ok();
                let _ = LocalFree(Some(HLOCAL(descriptor.0)));
                same
            }
        }
    }

    pub(super) fn resolve_pipe_name(override_path: Option<&Path>) -> Result<String, String> {
        if let Some(custom) = override_path {
            let name = custom.to_string_lossy().into_owned();
            if !name.starts_with(r"\\.\pipe\") {
                return Err(format!(
                    "MCP pipe path must start with \\\\.\\pipe\\: {name}"
                ));
            }
            return Ok(name);
        }
        Ok(nightjar_core::http::native_api::mcp_ipc::default_desktop_endpoint())
    }

    struct Owned(HANDLE);
    // SAFETY: kernel handle used by one thread at a time.
    unsafe impl Send for Owned {}

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: owned kernel handle closed once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    struct Conn {
        pipe: Owned,
        done: Owned,
    }

    impl Conn {
        fn new(pipe: Owned) -> io::Result<Self> {
            // SAFETY: unnamed manual-reset event for overlapped I/O.
            let done = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }?;
            Ok(Self {
                pipe,
                done: Owned(done),
            })
        }

        fn overlapped(&self) -> OVERLAPPED {
            OVERLAPPED {
                hEvent: self.done.0,
                ..Default::default()
            }
        }

        fn finish(
            &self,
            started: windows::core::Result<()>,
            overlapped: &OVERLAPPED,
            timeout_ms: u32,
        ) -> io::Result<u32> {
            let mut moved = 0;
            if let Err(e) = started {
                if e.code() != ERROR_IO_PENDING.to_hresult() {
                    return Err(e.into());
                }
                // SAFETY: handles valid; overlapped kept alive until operation ends.
                unsafe {
                    if WaitForSingleObject(self.done.0, timeout_ms) != WAIT_OBJECT_0 {
                        let _ = CancelIoEx(self.pipe.0, Some(overlapped));
                        if GetOverlappedResult(self.pipe.0, overlapped, &mut moved, true).is_ok() {
                            return Ok(moved);
                        }
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
            }
            // SAFETY: operation finished.
            unsafe { GetOverlappedResult(self.pipe.0, overlapped, &mut moved, false) }?;
            Ok(moved)
        }

        fn accept_poll(&self) -> io::Result<bool> {
            let mut ov = self.overlapped();
            // SAFETY: valid pipe handle and overlapped struct.
            let started = unsafe { ConnectNamedPipe(self.pipe.0, Some(&raw mut ov)) };
            if matches!(&started, Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult()) {
                return Ok(true);
            }
            match self.finish(started, &ov, IO_TIMEOUT_MS) {
                Ok(_) => Ok(true),
                Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(false),
                Err(e) => Err(e),
            }
        }
    }

    impl Read for &Conn {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let mut ov = self.overlapped();
            // SAFETY: valid pipe handle, buffer, and overlapped struct.
            let started =
                unsafe { ReadFile(self.pipe.0, Some(&mut *buffer), None, Some(&raw mut ov)) };
            self.finish(started, &ov, IO_TIMEOUT_MS).map(|n| n as usize)
        }
    }

    impl Write for &Conn {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            let mut ov = self.overlapped();
            // SAFETY: valid pipe handle, buffer, and overlapped struct.
            let started = unsafe { WriteFile(self.pipe.0, Some(buffer), None, Some(&raw mut ov)) };
            self.finish(started, &ov, 2_000).map(|n| n as usize)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn create_pipe(name: &str, first_instance: bool) -> Result<Owned, String> {
        let user = User::current().ok_or_else(|| "cannot read current user SID".to_owned())?;
        let sid = user
            .text()
            .ok_or_else(|| "current user has no SID".to_owned())?;
        let rules = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
        let pipe_name = wide(name);
        let open_mode = if first_instance {
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED
        } else {
            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED
        };
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: owner-only DACL, first instance check on initial bind, reject remote clients.
        let pipe = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(rules.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
            .map_err(|e| e.to_string())?;
            let attrs = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor.0,
                bInheritHandle: false.into(),
            };
            let handle = CreateNamedPipeW(
                PCWSTR(pipe_name.as_ptr()),
                open_mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                MAX_CONCURRENT_IPC_CONNS as u32,
                64 * 1024,
                64 * 1024,
                0,
                Some(&attrs),
            );
            let res = if handle.is_invalid() {
                Err(io::Error::last_os_error().to_string())
            } else {
                Ok(Owned(handle))
            };
            let _ = LocalFree(Some(HLOCAL(descriptor.0)));
            res
        }?;
        if !user.owns(pipe.0) {
            return Err("created MCP pipe owner SID verification failed".to_owned());
        }
        Ok(pipe)
    }

    pub(super) fn spawn_listener(
        name: &str,
        shared: Arc<BridgeShared>,
    ) -> Result<JoinHandle<()>, String> {
        let pipe = create_pipe(name, true)?;
        let first_conn = Conn::new(pipe).map_err(|e| e.to_string())?;
        let pipe_name = name.to_owned();
        std::thread::Builder::new()
            .name("nightjar-mcp-ipc".into())
            .spawn(move || {
                let mut next_conn_id = 1u64;
                let mut listening: Option<Conn> = Some(first_conn);
                let mut workers: Vec<JoinHandle<()>> = Vec::new();
                while !shared.shutdown.load(Ordering::Acquire) {
                    workers.retain(|h| !h.is_finished());
                    let Some(conn) = listening.as_ref() else {
                        if workers.len() >= MAX_CONCURRENT_IPC_CONNS {
                            std::thread::sleep(Duration::from_millis(20));
                            continue;
                        }
                        match create_pipe(&pipe_name, false)
                            .and_then(|p| Conn::new(p).map_err(|e| e.to_string()))
                        {
                            Ok(next) => listening = Some(next),
                            Err(e) => {
                                eprintln!("nightjar: mcp_bridge: pipe instance create error: {e}");
                                std::thread::sleep(Duration::from_millis(100));
                            }
                        }
                        continue;
                    };
                    match conn.accept_poll() {
                        Ok(true) => {
                            let client_conn = listening.take().expect("listening conn present");
                            let conn_id = next_conn_id;
                            next_conn_id = next_conn_id.wrapping_add(1).max(1);
                            let conn_shared = Arc::clone(&shared);
                            match std::thread::Builder::new()
                                .name("nightjar-mcp-conn".into())
                                .spawn(move || {
                                    serve_connection(
                                        &client_conn,
                                        &client_conn,
                                        conn_id,
                                        &conn_shared,
                                    );
                                    // SAFETY: owned pipe handle.
                                    let _ = unsafe { DisconnectNamedPipe(client_conn.pipe.0) };
                                }) {
                                Ok(handle) => workers.push(handle),
                                Err(_) => {
                                    // `client_conn` was moved into the closure and closed on drop.
                                }
                            }
                        }
                        Ok(false) => continue,
                        Err(e) if e.raw_os_error() == Some(ERROR_NO_DATA.0 as i32) => {
                            // SAFETY: owned pipe handle.
                            let _ = unsafe { DisconnectNamedPipe(conn.pipe.0) };
                        }
                        Err(e) => {
                            eprintln!("nightjar: mcp_bridge: pipe accept error: {e}");
                            std::thread::sleep(Duration::from_millis(100));
                        }
                    }
                }
                drop(listening);
                for handle in workers {
                    let _ = handle.join();
                }
            })
            .map_err(|e| format!("spawn MCP pipe thread: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn test_waker() -> (Arc<AtomicUsize>, Waker) {
        let n = Arc::new(AtomicUsize::new(0));
        let inner = n.clone();
        let w: Waker = Arc::new(move || {
            inner.fetch_add(1, Ordering::SeqCst);
        });
        (n, w)
    }

    #[test]
    fn base64_and_crop_scale_round_trip() {
        assert_eq!(encode_capture_base64(b""), "");
        assert_eq!(encode_capture_base64(b"f"), "Zg==");
        assert_eq!(encode_capture_base64(b"fo"), "Zm8=");
        assert_eq!(encode_capture_base64(b"foo"), "Zm9v");
        let rgba = vec![255u8; 4 * 4 * 4];
        let (out, w, h) = crop_and_scale_rgba(
            &rgba,
            4,
            4,
            Some(CaptureCrop {
                x: 1,
                y: 1,
                width: 2,
                height: 2,
            }),
            Some(2),
            Some(2),
        )
        .unwrap();
        assert_eq!((w, h, out.len()), (2, 2, 16));
    }

    #[test]
    fn bounded_1440p_and_4k_capture_fits_under_ipc_limit() {
        for (src_w, src_h) in [(2560u32, 1440u32), (3840u32, 2160u32)] {
            let rgba = vec![0x42u8; (src_w as usize) * (src_h as usize) * 4];
            let (tx, _rx) = mpsc::sync_channel(1);
            let cap = PendingCapture {
                id: 7,
                crop: None,
                max_width: None,
                max_height: None,
                format: None,
                quality: None,
                raw_rgba: true,
                deadline: Instant::now() + Duration::from_secs(5),
                cancelled: Arc::new(AtomicBool::new(false)),
                slot: None,
                reply: tx,
            };
            let out = encode_capture_response(
                &cap,
                src_w,
                src_h,
                &rgba,
                &McpBridge::idle_geometry(),
                42,
                123_456,
            );
            assert!(out.resp.ok);
            assert_eq!(out.capture_timestamp_ms, Some(123_456));
            let json = serde_json::to_vec(&out.resp).unwrap();
            assert!(
                json.len() < MAX_IPC_RESPONSE_BYTES,
                "{src_w}x{src_h} raw capture must stay below 16 MiB (got {})",
                json.len()
            );
        }
    }

    #[test]
    fn queued_command_expiration_and_cancellation() {
        let (tx, _rx) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let expired = QueuedCommand {
            cmd: BridgeCommand::SessionStatus { id: 1, reply: tx },
            deadline: Instant::now() - Duration::from_millis(1),
            cancelled: cancelled.clone(),
        };
        assert!(expired.is_expired_or_cancelled());

        let (tx2, _rx2) = mpsc::sync_channel(1);
        let live = QueuedCommand {
            cmd: BridgeCommand::SessionStatus { id: 2, reply: tx2 },
            deadline: Instant::now() + Duration::from_secs(2),
            cancelled: cancelled.clone(),
        };
        assert!(!live.is_expired_or_cancelled());
        cancelled.store(true, Ordering::Release);
        assert!(live.is_expired_or_cancelled());

        // Safety releases are never expired or cancelled.
        let release = QueuedCommand {
            cmd: BridgeCommand::ReleaseHeld(HeldRelease {
                keys: vec!["Shift".to_owned()],
                buttons: Vec::new(),
            }),
            deadline: Instant::now() - Duration::from_secs(10),
            cancelled,
        };
        assert!(!release.is_expired_or_cancelled());
    }

    #[test]
    fn ipc_rejects_human_only_approve_deny_and_reset_while_local_ui_succeeds() {
        let (_woken, wake) = test_waker();
        let cfg = AgentGuardConfig {
            enabled: true,
            require_session_approval: true,
            human_takeover_cooldown_ms: 5_000,
            ..AgentGuardConfig::default()
        };
        let bridge = McpBridge::new_for_test(cfg, wake);

        let ipc_control = |id: u64, action: AgentControlAction| {
            bridge.dispatch_ipc_for_test(McpIpcRequest {
                id,
                version: IPC_PROTOCOL_VERSION,
                profile: McpProfile::ComputerUse,
                op: McpOp::AgentControl {
                    action,
                    reason: None,
                    limit: None,
                },
            })
        };

        // 1. Agent requests control over IPC -> AwaitingApproval.
        let req = ipc_control(1, AgentControlAction::RequestControl);
        assert!(req.ok);
        assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);

        // 2. IPC MUST reject ApproveSession and leave state at AwaitingApproval.
        let ipc_approve = ipc_control(2, AgentControlAction::ApproveSession);
        assert!(!ipc_approve.ok, "IPC must reject human-only ApproveSession");
        let err = ipc_approve.error.expect("error payload");
        assert_eq!(err.code, McpErrorCode::Invalid);
        assert!(
            err.message
                .to_ascii_lowercase()
                .contains("permission denied"),
            "expected permission denied message, got: {}",
            err.message
        );
        assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);

        // 3. IPC MUST reject DenySession and leave state at AwaitingApproval.
        let ipc_deny = ipc_control(3, AgentControlAction::DenySession);
        assert!(!ipc_deny.ok, "IPC must reject human-only DenySession");
        assert_eq!(ipc_deny.error.unwrap().code, McpErrorCode::Invalid);
        assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);

        // 4. Local UI approve_session() succeeds -> Active.
        assert_eq!(bridge.approve_session().unwrap(), AgentState::Active);
        assert_eq!(bridge.hud_snapshot().state, AgentState::Active);

        // 5. Even while Active, IPC DenySession is rejected and cannot drop the lease.
        let ipc_deny_active = ipc_control(4, AgentControlAction::DenySession);
        assert!(!ipc_deny_active.ok);
        assert_eq!(ipc_deny_active.error.unwrap().code, McpErrorCode::Invalid);
        assert_eq!(bridge.hud_snapshot().state, AgentState::Active);

        // 6. Local UI deny_session() succeeds -> Idle.
        let _ = bridge.deny_session();
        assert_eq!(bridge.hud_snapshot().state, AgentState::Idle);

        // 7. Panic kill switch engages -> IPC ResetKillSwitch MUST be rejected while local reset succeeds.
        let _ = bridge.trigger_panic_kill_switch();
        assert_eq!(bridge.hud_snapshot().state, AgentState::Killed);

        let ipc_reset = ipc_control(5, AgentControlAction::ResetKillSwitch);
        assert!(!ipc_reset.ok, "IPC must reject human-only ResetKillSwitch");
        let reset_err = ipc_reset.error.expect("error payload");
        assert_eq!(reset_err.code, McpErrorCode::Invalid);
        assert!(
            reset_err
                .message
                .to_ascii_lowercase()
                .contains("permission denied"),
            "expected permission denied message, got: {}",
            reset_err.message
        );
        assert_eq!(bridge.hud_snapshot().state, AgentState::Killed);

        // 8. Local UI reset_killed() succeeds -> Idle.
        bridge.reset_killed();
        assert_eq!(bridge.hud_snapshot().state, AgentState::Idle);
    }

    #[test]
    fn typing_stops_where_the_human_took_over() {
        let text = "ä".repeat(TYPE_PIECE_CHARS * 3);
        for take_over in [false, true] {
            let (_woken, wake) = test_waker();
            let mut bridge = McpBridge::new_for_test(
                AgentGuardConfig {
                    enabled: true,
                    require_session_approval: false,
                    ..AgentGuardConfig::default()
                },
                wake,
            );
            let _ = bridge.shared.lock_guard().request_control(now_ms(), None);
            let shared = Arc::clone(&bridge.shared);
            let req = McpIpcRequest {
                id: 1,
                version: IPC_PROTOCOL_VERSION,
                profile: McpProfile::ComputerUse,
                op: McpOp::KeyboardType { text: text.clone() },
            };
            let agent = std::thread::spawn(move || shared.handle_request(None, req).resp);
            let mut typed = String::new();
            while !agent.is_finished() {
                for queued in bridge.drain_commands() {
                    let BridgeCommand::KeyboardType {
                        id,
                        expected_epoch,
                        text,
                        reply,
                    } = queued.cmd
                    else {
                        panic!("unexpected command");
                    };
                    let resp = match bridge.check_action_epoch(expected_epoch) {
                        Ok(()) => {
                            typed.push_str(&text);
                            McpIpcResponse::ok(id, McpResult::Ack { detail: None })
                        }
                        Err((code, msg)) => McpIpcResponse::err(id, code, msg),
                    };
                    if take_over {
                        let _ = bridge.sync_human_input_epoch(1);
                    }
                    reply.send(OutgoingResponse::plain(resp)).unwrap();
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let resp = agent.join().unwrap();
            assert_eq!(resp.ok, !take_over);
            if take_over {
                assert_eq!(typed.chars().count(), TYPE_PIECE_CHARS);
                let err = resp.error.unwrap();
                assert_eq!(err.code, McpErrorCode::Preempted);
                assert!(err.message.contains("the first 64 characters"));
            } else {
                assert_eq!(typed, text);
            }
        }
    }

    #[test]
    fn a_worker_sees_that_the_human_took_over() {
        let (_woken, wake) = test_waker();
        let bridge = McpBridge::new_for_test(
            AgentGuardConfig {
                enabled: true,
                require_session_approval: false,
                ..AgentGuardConfig::default()
            },
            wake,
        );
        let _ = bridge.shared.lock_guard().request_control(now_ms(), None);
        let epoch = bridge.shared.lock_guard().preempt_epoch();
        let allowed = bridge.action_check(epoch);
        assert_eq!(allowed(), Ok(()));
        let _ = bridge.sync_human_input_epoch(1);
        assert_eq!(allowed().unwrap_err().0, McpErrorCode::Preempted);
    }

    #[test]
    fn control_needs_a_stream_and_consent_never_carries_over_to_the_next_one() {
        let (_, wake) = test_waker();
        let mut bridge = McpBridge::new_for_test(
            AgentGuardConfig {
                enabled: true,
                require_session_approval: true,
                ..Default::default()
            },
            wake,
        );
        let connection = bridge.shared.clone();
        let ask =
            |action| connection.handle_agent_control(Some(1), 1, now_ms(), action, None, None);
        bridge.on_stream_end();
        assert_eq!(
            ask(AgentControlAction::RequestControl).error.unwrap().code,
            McpErrorCode::NoSession
        );
        assert_eq!(
            bridge.approve_shown_session().unwrap_err().code,
            McpErrorCode::NoSession
        );
        assert_eq!(
            ask(AgentControlAction::AuditTail).error.unwrap().code,
            McpErrorCode::AwaitingApproval
        );
        bridge.set_stream_active(true);
        assert!(matches!(
            ask(AgentControlAction::RequestControl).result,
            Some(McpResult::AgentControl { hud: None, .. })
        ));
        bridge.approve_session().unwrap();
        assert!(ask(AgentControlAction::AuditTail).ok);
        let epoch = connection.lock_guard().preempt_epoch();
        let in_flight = bridge.action_check(epoch);
        bridge.on_stream_end();
        assert_eq!(in_flight().unwrap_err().0, McpErrorCode::Preempted);
        assert!(!ask(AgentControlAction::AuditTail).ok);
        assert_eq!(
            ask(AgentControlAction::RequestControl).error.unwrap().code,
            McpErrorCode::NoSession
        );
        bridge.set_stream_active(true);
        assert!(bridge.check_action_epoch(epoch).is_err());
        assert!(bridge.approve_shown_session().is_err());
        assert!(!ask(AgentControlAction::AuditTail).ok);
    }

    #[test]
    fn approve_only_counts_for_the_request_on_the_screen() {
        let (_woken, wake) = test_waker();
        let bridge = McpBridge::new_for_test(
            AgentGuardConfig {
                enabled: true,
                require_session_approval: true,
                ..AgentGuardConfig::default()
            },
            wake,
        );
        let ask = |conn| {
            let op = McpOp::AgentControl {
                action: AgentControlAction::RequestControl,
                reason: None,
                limit: None,
            };
            let req = McpIpcRequest {
                id: conn,
                version: IPC_PROTOCOL_VERSION,
                profile: McpProfile::ComputerUse,
                op,
            };
            assert!(bridge.shared.handle_request(Some(conn), req).resp.ok);
        };
        ask(1);
        assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);
        // The agent on the screen leaves and another one asks before the click arrives.
        bridge.shared.on_disconnect(1);
        ask(2);
        assert_eq!(
            bridge.approve_shown_session().unwrap_err().code,
            McpErrorCode::Invalid
        );
        assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);
        // Asking twice is still the same request.
        ask(2);
        assert_eq!(bridge.approve_shown_session(), Ok(AgentState::Active));
    }

    #[test]
    fn only_movement_right_after_the_approval_leaves_the_session_alone() {
        for (press_epoch, state) in [(3, AgentState::Active), (4, AgentState::HumanPaused)] {
            let (_woken, wake) = test_waker();
            let bridge = McpBridge::new_for_test(
                AgentGuardConfig {
                    enabled: true,
                    require_session_approval: true,
                    ..AgentGuardConfig::default()
                },
                wake,
            );
            let poll = |epoch, press_epoch| {
                bridge.skip_settling_motion(epoch, press_epoch);
                let _ = bridge.sync_human_input_epoch(epoch);
            };
            poll(7, 3);
            let _ = bridge.shared.lock_guard().request_control(now_ms(), None);
            bridge.approve_session().unwrap();
            poll(9, press_epoch);
            assert_eq!(bridge.hud_snapshot().state, state);
        }
    }

    #[test]
    fn a_screenshot_or_clipboard_read_that_ends_after_deny_is_not_handed_out() {
        for (op, deny) in [
            (McpOp::ClipboardGet, false),
            (McpOp::ClipboardGet, true),
            (capture_op(), false),
            (capture_op(), true),
        ] {
            let (_woken, wake) = test_waker();
            let mut bridge = McpBridge::new_for_test(
                AgentGuardConfig {
                    enabled: true,
                    require_session_approval: false,
                    ..AgentGuardConfig::default()
                },
                wake,
            );
            let request = |id, op| McpIpcRequest {
                id,
                version: IPC_PROTOCOL_VERSION,
                profile: McpProfile::ComputerUse,
                op,
            };
            let control = McpOp::AgentControl {
                action: AgentControlAction::RequestControl,
                reason: None,
                limit: None,
            };
            assert!(bridge.dispatch_ipc_for_test(request(1, control)).ok);

            let shared = Arc::clone(&bridge.shared);
            let req = request(2, op);
            let agent = std::thread::spawn(move || shared.handle_request(None, req).resp);
            let queued = loop {
                if let Some(queued) = bridge.drain_commands().pop() {
                    break queued;
                }
                std::thread::sleep(Duration::from_millis(1));
            };
            if deny {
                let _ = bridge.deny_session();
            }
            match queued.cmd {
                BridgeCommand::ClipboardGet { id, reply, .. } => {
                    let text = "private".to_owned();
                    let read = McpIpcResponse::ok(id, McpResult::Clipboard { text });
                    reply.send(OutgoingResponse::plain(read)).unwrap();
                }
                BridgeCommand::CaptureFrame(cap) => {
                    let geometry = McpBridge::idle_geometry();
                    let frame = encode_capture_response(&cap, 1, 1, &[0; 4], &geometry, 1, 1);
                    assert!(frame.resp.ok);
                    cap.reply.send(frame).unwrap();
                }
                _ => panic!("unexpected command"),
            }
            let resp = agent.join().unwrap();
            assert_eq!(resp.ok, !deny);
            if deny {
                assert!(resp.result.is_none());
                assert_eq!(resp.error.unwrap().code, McpErrorCode::Preempted);
            }
        }
    }

    #[test]
    fn a_capture_without_a_picture_says_to_show_the_window() {
        let (_woken, wake) = test_waker();
        let bridge = McpBridge::new_for_test(AgentGuardConfig::default(), wake);
        let wait = Duration::from_millis(5);
        let out = bridge
            .shared
            .dispatch_and_wait(1, wait, |reply, deadline, cancelled| {
                BridgeCommand::CaptureFrame(PendingCapture {
                    id: 1,
                    crop: None,
                    max_width: None,
                    max_height: None,
                    format: None,
                    quality: None,
                    raw_rgba: false,
                    deadline,
                    cancelled,
                    slot: None,
                    reply,
                })
            });
        assert!(out.resp.error.unwrap().message.contains("minimized"));
    }

    fn capture_op() -> McpOp {
        McpOp::ScreenCapture {
            crop: None,
            max_width: None,
            max_height: None,
            format: None,
            quality: None,
            raw_rgba: true,
        }
    }

    #[test]
    fn resolve_run_id_prefers_rubylight_run_id_with_clean_fallbacks() {
        assert_eq!(
            resolve_run_id_with(|k| match k {
                "RUBYLIGHT_RUN_ID" => Some("  run-primary-42  ".to_owned()),
                "RUBYLIGHT_MCP_RUN_ID" => Some("run-mcp-fallback".to_owned()),
                "NIGHTJAR_MCP_RUN_ID" => Some("run-legacy".to_owned()),
                _ => None,
            }),
            Some("run-primary-42".to_owned())
        );
        assert_eq!(
            resolve_run_id_with(|k| match k {
                "RUBYLIGHT_RUN_ID" => Some("   ".to_owned()),
                "RUBYLIGHT_MCP_RUN_ID" => Some("run-mcp-fallback".to_owned()),
                "NIGHTJAR_MCP_RUN_ID" => Some("run-legacy".to_owned()),
                _ => None,
            }),
            Some("run-mcp-fallback".to_owned())
        );
        assert_eq!(
            resolve_run_id_with(|k| match k {
                "NIGHTJAR_MCP_RUN_ID" => Some("run-legacy".to_owned()),
                _ => None,
            }),
            Some("run-legacy".to_owned())
        );
        assert_eq!(resolve_run_id_with(|_| Some("  \t ".to_owned())), None);
        assert_eq!(resolve_run_id_with(|_| None), None);
    }

    // Linux and macOS (unix): real loopback Unix domain socket integration tests.
    #[cfg(unix)]
    mod unix_tests {
        use super::*;
        use std::io::{BufRead, BufReader};
        use std::os::unix::net::UnixStream;

        fn send_req_raw(
            stream: &mut UnixStream,
            id: u64,
            profile: McpProfile,
            op: McpOp,
        ) -> serde_json::Value {
            let req = McpIpcRequest {
                id,
                version: IPC_PROTOCOL_VERSION,
                profile,
                op,
            };
            let mut line = serde_json::to_vec(&req).unwrap();
            line.push(b'\n');
            stream.write_all(&line).unwrap();
            stream.flush().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut resp_line = String::new();
            reader.read_line(&mut resp_line).unwrap();
            serde_json::from_str(&resp_line).unwrap()
        }

        fn send_req(
            stream: &mut UnixStream,
            id: u64,
            profile: McpProfile,
            op: McpOp,
        ) -> McpIpcResponse {
            serde_json::from_value(send_req_raw(stream, id, profile, op)).unwrap()
        }

        fn temp_socket() -> (crate::tests::Folder, PathBuf) {
            let dir = crate::link_channel::socket_folder();
            // Let the bridge create its own private parent, as on first use.
            let sock = dir.join("bridge/mcp.sock");
            (dir, sock)
        }

        #[test]
        fn peer_cred_verification_rejects_other_users_and_root() {
            let (a, _b) = UnixStream::pair().unwrap();
            assert!(os_unix::with_this_user(&a));
            assert!(os_unix::same_user(Some(1000), 1000));
            assert!(!os_unix::same_user(Some(1001), 1000));
            assert!(!os_unix::same_user(Some(0), 1000));
            assert!(!os_unix::same_user(None, 1000));
        }

        #[test]
        fn switching_troubleshooting_off_closes_the_socket_at_once() {
            let (_dir, sock) = temp_socket();
            let (_woken, wake) = test_waker();
            let mut cli = McpBridgeCli {
                socket: Some(sock.clone()),
                ..McpBridgeCli::default()
            };
            let on = Settings {
                mcp_allow_requests: true,
                ..Settings::default()
            };
            let off = Settings::default();
            let mut bridge = None;
            let mut follow = |settings: &Settings, cli: &McpBridgeCli| {
                follow(&mut bridge, settings, cli, &wake).1
            };
            assert_eq!(follow(&off, &cli), McpBridgeStatus::Stopped);
            assert!(!sock.exists(), "off from the start opens nothing");
            assert_eq!(follow(&on, &cli), McpBridgeStatus::Ready);
            let mut client = UnixStream::connect(&sock).unwrap();
            // Now: a Mac refuses it once the other end is closed.
            client
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            assert_eq!(follow(&off, &cli), McpBridgeStatus::Stopped);
            assert!(!sock.exists());
            assert!(UnixStream::connect(&sock).is_err());
            // Whoever was connected is not any more.
            match client.read(&mut [0; 1]) {
                Ok(read) => assert_eq!(read, 0),
                Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset),
            }
            assert_eq!(follow(&on, &cli), McpBridgeStatus::Ready, "and on again");
            // Started with the bridge asked for: only the troubleshooting ends.
            cli.enabled = true;
            assert_eq!(follow(&off, &cli), McpBridgeStatus::Ready);
            assert!(sock.exists());
            drop(bridge);
        }

        #[test]
        fn disabled_by_default_rejects_control_and_unlinks_socket_on_drop() {
            let (_dir, sock) = temp_socket();
            let (_woken, wake) = test_waker();
            let cli = McpBridgeCli {
                enabled: true,
                allow_control: false,
                allow_dev: false,
                socket: Some(sock.clone()),
            };
            let mut bridge = McpBridge::start(&cli, wake).unwrap();
            bridge.set_stream_active(true); // Reach the disabled guard in a live stream.
            assert!(sock.exists());

            let mut client = UnixStream::connect(&sock).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let resp = send_req(
                &mut client,
                1,
                McpProfile::ComputerUse,
                McpOp::AgentControl {
                    action: AgentControlAction::RequestControl,
                    reason: Some("test".to_owned()),
                    limit: None,
                },
            );
            assert!(!resp.ok);
            assert_eq!(resp.error.unwrap().code, McpErrorCode::Disabled);

            // Profile isolation: ComputerUse must not invoke Dev ops.
            let dev_denied = send_req(&mut client, 2, McpProfile::ComputerUse, McpOp::DevTelemetry);
            assert!(!dev_denied.ok);
            assert_eq!(dev_denied.error.unwrap().code, McpErrorCode::Invalid);

            drop(client);
            drop(bridge);
            assert!(!sock.exists(), "socket file must be unlinked on Drop");
        }

        #[test]
        fn approval_preemption_kill_switch_disconnect_and_hud_snapshot() {
            let (_dir, sock) = temp_socket();
            let (_woken, wake) = test_waker();
            let cfg = AgentGuardConfig {
                enabled: true,
                require_session_approval: true,
                human_takeover_cooldown_ms: 5_000,
                ..AgentGuardConfig::default()
            };
            let mut bridge = McpBridge::start_with_config(cfg, Some(&sock), wake).unwrap();
            bridge.set_stream_active(true);

            // Helper responder drains main-thread MouseAction commands concurrently.
            let shared_ref = bridge.shared.clone();
            let mut client = UnixStream::connect(&sock).unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();

            // 1. RequestControl -> AwaitingApproval
            let r1 = send_req(
                &mut client,
                1,
                McpProfile::ComputerUse,
                McpOp::AgentControl {
                    action: AgentControlAction::RequestControl,
                    reason: Some("automate".to_owned()),
                    limit: None,
                },
            );
            assert!(r1.ok);
            match r1.result.unwrap() {
                McpResult::AgentControl { state, hud, .. } => {
                    assert_eq!(state, AgentState::AwaitingApproval);
                    assert!(hud.is_none(), "no HUD before the player approves");
                }
                other => panic!("unexpected result: {other:?}"),
            }

            // 2. Action denied while awaiting approval
            let r2 = send_req(
                &mut client,
                2,
                McpProfile::ComputerUse,
                McpOp::MouseAction(MouseActionReq {
                    kind: MouseActionKind::Down,
                    x: Some(10.0),
                    y: Some(20.0),
                    to_x: None,
                    to_y: None,
                    button: Some(MouseButton::Left),
                    scroll_x: 0,
                    scroll_y: 0,
                }),
            );
            assert!(!r2.ok);
            assert_eq!(r2.error.unwrap().code, McpErrorCode::AwaitingApproval);

            // 3. IPC ApproveSession and DenySession MUST be rejected; local UI approval activates lease.
            let r3_ipc = send_req(
                &mut client,
                3,
                McpProfile::ComputerUse,
                McpOp::AgentControl {
                    action: AgentControlAction::ApproveSession,
                    reason: None,
                    limit: None,
                },
            );
            assert!(!r3_ipc.ok);
            assert_eq!(r3_ipc.error.unwrap().code, McpErrorCode::Invalid);
            assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);

            let r3_deny = send_req(
                &mut client,
                30,
                McpProfile::ComputerUse,
                McpOp::AgentControl {
                    action: AgentControlAction::DenySession,
                    reason: None,
                    limit: None,
                },
            );
            assert!(!r3_deny.ok);
            assert_eq!(r3_deny.error.unwrap().code, McpErrorCode::Invalid);
            assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);

            assert_eq!(bridge.approve_session().unwrap(), AgentState::Active);
            let hud = bridge.hud_snapshot();
            assert!(hud.active);
            assert!(!hud.paused);
            assert_eq!(hud.state, AgentState::Active);

            // 4. Hold left mouse button down via background thread while we ack from bridge
            let mut bg_client = client.try_clone().unwrap();
            let t = std::thread::spawn(move || {
                send_req(
                    &mut bg_client,
                    4,
                    McpProfile::ComputerUse,
                    McpOp::MouseAction(MouseActionReq {
                        kind: MouseActionKind::Down,
                        x: Some(10.0),
                        y: Some(20.0),
                        to_x: None,
                        to_y: None,
                        button: Some(MouseButton::Left),
                        scroll_x: 0,
                        scroll_y: 0,
                    }),
                )
            });
            let mut acked = false;
            for _ in 0..100 {
                for queued in bridge.drain_commands() {
                    if let BridgeCommand::MouseAction { id, reply, .. } = queued.cmd {
                        let _ = reply.send(OutgoingResponse::plain(McpIpcResponse::ok(
                            id,
                            McpResult::Ack { detail: None },
                        )));
                        acked = true;
                    }
                }
                if acked {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(acked, "expected MouseAction command");
            assert!(t.join().unwrap().ok);

            // 4b. Failed MouseAction::Down MUST NOT record a held button in AgentGuard.
            let mut bg_fail = client.try_clone().unwrap();
            let tf = std::thread::spawn(move || {
                send_req(
                    &mut bg_fail,
                    41,
                    McpProfile::ComputerUse,
                    McpOp::MouseAction(MouseActionReq {
                        kind: MouseActionKind::Down,
                        x: Some(10.0),
                        y: Some(20.0),
                        to_x: None,
                        to_y: None,
                        button: Some(MouseButton::Right),
                        scroll_x: 0,
                        scroll_y: 0,
                    }),
                )
            });
            let mut failed_down = false;
            for _ in 0..100 {
                for queued in bridge.drain_commands() {
                    if let BridgeCommand::MouseAction { id, reply, .. } = queued.cmd {
                        let _ = reply.send(OutgoingResponse::plain(McpIpcResponse::err(
                            id,
                            McpErrorCode::Busy,
                            "simulated queue full",
                        )));
                        failed_down = true;
                    }
                }
                if failed_down {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(failed_down);
            assert!(!tf.join().unwrap().ok);
            assert_eq!(
                shared_ref.lock_guard().held_buttons_count(),
                1,
                "failed Right Down must not increment held_buttons_count"
            );

            // 4c. SessionStatus carries additive bridge_info matching rust/mcp expectations.
            let mut bg_status = client.try_clone().unwrap();
            let ts = std::thread::spawn(move || {
                send_req_raw(
                    &mut bg_status,
                    42,
                    McpProfile::ComputerUse,
                    McpOp::SessionStatus,
                )
            });
            let mut answered_status = false;
            for _ in 0..100 {
                for queued in bridge.drain_commands() {
                    if let BridgeCommand::SessionStatus { id, reply } = queued.cmd {
                        let status = bridge.build_session_status(
                            false,
                            "idle",
                            None,
                            McpBridge::idle_geometry(),
                            (0, 0),
                        );
                        let _ = reply.send(OutgoingResponse::plain(McpIpcResponse::ok(
                            id,
                            McpResult::SessionStatus(status),
                        )));
                        answered_status = true;
                    }
                }
                if answered_status {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(answered_status);
            let raw_status = ts.join().unwrap();
            let info = bridge.bridge_info();
            assert_eq!(info.target, McpTarget::Nightjar);
            assert!(info.capabilities.contains(&"screen_capture".to_owned()));
            assert_eq!(
                info.effective_guard_config
                    .as_ref()
                    .map(|c| c.require_session_approval),
                Some(true)
            );
            assert_eq!(
                raw_status
                    .pointer("/result/bridge_info/target")
                    .and_then(|v| v.as_str()),
                Some("nightjar")
            );
            assert!(
                raw_status
                    .pointer("/result/bridge_info/effective_guard_config/max_actions_per_sec")
                    .and_then(|v| v.as_u64())
                    .is_some()
            );

            // 5. Disconnect releases stuck held mouse button and returns to Idle
            drop(client);
            let mut saw_release = false;
            for _ in 0..100 {
                for queued in bridge.drain_commands() {
                    if let BridgeCommand::ReleaseHeld(held) = queued.cmd
                        && held.buttons.contains(&MouseButton::Left)
                    {
                        saw_release = true;
                    }
                }
                if saw_release {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(
                saw_release,
                "disconnect must emit HeldRelease for held button"
            );
            assert_eq!(bridge.hud_snapshot().state, AgentState::Idle);

            // 6. Reconnect, activate, test physical human-input preemption + cooldown
            let mut c2 = UnixStream::connect(&sock).unwrap();
            c2.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            let requested = send_req(
                &mut c2,
                5,
                McpProfile::ComputerUse,
                McpOp::AgentControl {
                    action: AgentControlAction::RequestControl,
                    reason: None,
                    limit: None,
                },
            );
            assert!(requested.ok);
            // The real socket uses the boot clock. A reconnect cannot shorten
            // the ten-second block on a new human decision.
            assert_eq!(
                bridge.approve_session().unwrap_err().code,
                McpErrorCode::Preempted
            );
            std::thread::sleep(Duration::from_secs(10));
            assert_eq!(bridge.approve_session().unwrap(), AgentState::Active);
            shared_ref
                .lock_guard()
                .note_key_down("Shift".to_owned(), now_ms());
            let held_preempt = bridge.sync_human_input_epoch(1).expect("must preempt");
            assert_eq!(held_preempt.keys, vec!["Shift".to_owned()]);
            let hud_paused = bridge.hud_snapshot();
            assert!(!hud_paused.active);
            assert!(hud_paused.paused);
            assert!(hud_paused.cooldown_remaining_ms > 0);
            let blocked = send_req(&mut c2, 7, McpProfile::ComputerUse, McpOp::ClipboardGet);
            assert!(!blocked.ok);
            assert_eq!(blocked.error.unwrap().code, McpErrorCode::Preempted);

            // 7. Panic kill switch blocks control until explicit reset
            let _ = bridge.trigger_panic_kill_switch();
            assert_eq!(bridge.hud_snapshot().state, AgentState::Killed);
            let killed = send_req(
                &mut c2,
                8,
                McpProfile::ComputerUse,
                McpOp::AgentControl {
                    action: AgentControlAction::RequestControl,
                    reason: None,
                    limit: None,
                },
            );
            assert!(!killed.ok);
            assert_eq!(killed.error.unwrap().code, McpErrorCode::KillSwitch);

            let reset_ipc = send_req(
                &mut c2,
                9,
                McpProfile::ComputerUse,
                McpOp::AgentControl {
                    action: AgentControlAction::ResetKillSwitch,
                    reason: None,
                    limit: None,
                },
            );
            assert!(!reset_ipc.ok);
            assert_eq!(reset_ipc.error.unwrap().code, McpErrorCode::Invalid);
            assert_eq!(bridge.hud_snapshot().state, AgentState::Killed);

            bridge.reset_killed();
            assert_eq!(bridge.hud_snapshot().state, AgentState::Idle);

            drop(c2);
            drop(bridge);
        }

        #[test]
        fn concurrent_probe_disconnect_preserves_owner_lease_and_blocks_configured_panic_hotkey() {
            let (_dir, sock) = temp_socket();
            let (_woken, wake) = test_waker();
            let cfg = AgentGuardConfig {
                enabled: true,
                require_session_approval: false,
                panic_hotkey: "Ctrl+Shift+F12".to_owned(),
                ..AgentGuardConfig::default()
            };
            let mut bridge = McpBridge::start_with_config(cfg, Some(&sock), wake).unwrap();
            bridge.set_stream_active(true);

            let mut owner = UnixStream::connect(&sock).unwrap();
            owner
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let r1 = send_req(
                &mut owner,
                1,
                McpProfile::ComputerUse,
                McpOp::AgentControl {
                    action: AgentControlAction::RequestControl,
                    reason: Some("owner".to_owned()),
                    limit: None,
                },
            );
            assert!(r1.ok);
            assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);
            bridge.approve_shown_session().unwrap();
            assert_eq!(bridge.hud_snapshot().state, AgentState::Active);

            // Both Ctrl+Alt+Esc and configured Ctrl+Shift+F12 are rejected at the IPC guard.
            for blocked in [
                vec!["Ctrl".to_owned(), "Alt".to_owned(), "Esc".to_owned()],
                vec!["Shift".to_owned(), "Ctrl".to_owned(), "F12".to_owned()],
            ] {
                let hk = send_req(
                    &mut owner,
                    2,
                    McpProfile::ComputerUse,
                    McpOp::KeyboardHotkey { keys: blocked },
                );
                assert!(!hk.ok);
                assert_eq!(hk.error.unwrap().code, McpErrorCode::Invalid);
            }

            // Concurrent probe connects while owner stays connected, queries status, and disconnects.
            let mut probe = UnixStream::connect(&sock).unwrap();
            probe
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let probe_resp = send_req(
                &mut probe,
                3,
                McpProfile::ComputerUse,
                McpOp::AgentControl {
                    action: AgentControlAction::Status,
                    reason: None,
                    limit: None,
                },
            );
            assert!(probe_resp.ok);
            drop(probe);
            std::thread::sleep(Duration::from_millis(80));
            assert_eq!(
                bridge.hud_snapshot().state,
                AgentState::Active,
                "disconnecting a probe connection must not revoke owner's active lease"
            );

            // Owner disconnecting revokes lease cleanly.
            drop(owner);
            let deadline = Instant::now() + Duration::from_secs(2);
            while bridge.hud_snapshot().state != AgentState::Idle && Instant::now() < deadline {
                let _ = bridge.drain_commands();
                std::thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(bridge.hud_snapshot().state, AgentState::Idle);

            drop(bridge);
        }

        #[test]
        fn non_owner_connection_receives_busy_on_all_active_lease_operations() {
            let (_woken, wake) = test_waker();
            let cfg = AgentGuardConfig {
                enabled: true,
                require_session_approval: false,
                ..AgentGuardConfig::default()
            };
            let bridge = McpBridge::new_for_test(cfg, wake);

            // Connection 1 acquires the active control lease.
            let req1 = McpIpcRequest {
                version: IPC_PROTOCOL_VERSION,
                id: 1,
                profile: McpProfile::ComputerUse,
                op: McpOp::AgentControl {
                    action: AgentControlAction::RequestControl,
                    reason: Some("owner".into()),
                    limit: None,
                },
            };
            let res1 = bridge.shared.handle_request(Some(1), req1).resp;
            assert!(res1.ok);
            assert_eq!(bridge.hud_snapshot().state, AgentState::Active);

            // Connection 2 MUST get Busy on every active-lease operation without mutating state.
            let non_owner_ops = [
                McpOp::ScreenCapture {
                    crop: None,
                    max_width: None,
                    max_height: None,
                    format: None,
                    quality: None,
                    raw_rgba: false,
                },
                McpOp::MouseAction(MouseActionReq {
                    kind: MouseActionKind::Click,
                    x: Some(100.0),
                    y: Some(100.0),
                    to_x: None,
                    to_y: None,
                    button: Some(MouseButton::Left),
                    scroll_x: 0,
                    scroll_y: 0,
                }),
                McpOp::KeyboardType {
                    text: "hello".into(),
                },
                McpOp::KeyboardHotkey {
                    keys: vec!["Ctrl".into(), "C".into()],
                },
                McpOp::ClipboardGet,
                McpOp::ClipboardSet {
                    text: "clip".into(),
                },
                McpOp::AgentControl {
                    action: AgentControlAction::ReleaseControl,
                    reason: None,
                    limit: None,
                },
                McpOp::AgentControl {
                    action: AgentControlAction::PauseForHuman,
                    reason: None,
                    limit: None,
                },
            ];
            for (idx, op) in non_owner_ops.into_iter().enumerate() {
                let req = McpIpcRequest {
                    version: IPC_PROTOCOL_VERSION,
                    id: 100 + idx as u64,
                    profile: McpProfile::ComputerUse,
                    op,
                };
                let resp = bridge.shared.handle_request(Some(2), req).resp;
                assert!(!resp.ok, "op #{idx} must fail for non-owner conn_id");
                assert_eq!(
                    resp.error.unwrap().code,
                    McpErrorCode::Busy,
                    "op #{idx} must return Busy for non-owner conn_id"
                );
            }
            assert_eq!(
                bridge.hud_snapshot().state,
                AgentState::Active,
                "non-owner calls must leave owner's active lease intact"
            );

            // Owner (conn_id = 1) can release cleanly (Active -> Idle).
            let release = bridge
                .shared
                .handle_request(
                    Some(1),
                    McpIpcRequest {
                        version: IPC_PROTOCOL_VERSION,
                        id: 200,
                        profile: McpProfile::ComputerUse,
                        op: McpOp::AgentControl {
                            action: AgentControlAction::ReleaseControl,
                            reason: None,
                            limit: None,
                        },
                    },
                )
                .resp;
            assert!(release.ok);
            assert_eq!(bridge.hud_snapshot().state, AgentState::Idle);

            // Re-acquire on conn_id = 1 and verify owner can pause (Active -> HumanPaused).
            let req2 = bridge
                .shared
                .handle_request(
                    Some(1),
                    McpIpcRequest {
                        version: IPC_PROTOCOL_VERSION,
                        id: 201,
                        profile: McpProfile::ComputerUse,
                        op: McpOp::AgentControl {
                            action: AgentControlAction::RequestControl,
                            reason: Some("owner-2".into()),
                            limit: None,
                        },
                    },
                )
                .resp;
            assert!(req2.ok);
            assert_eq!(bridge.hud_snapshot().state, AgentState::Active);
            let pause = bridge
                .shared
                .handle_request(
                    Some(1),
                    McpIpcRequest {
                        version: IPC_PROTOCOL_VERSION,
                        id: 202,
                        profile: McpProfile::ComputerUse,
                        op: McpOp::AgentControl {
                            action: AgentControlAction::PauseForHuman,
                            reason: None,
                            limit: None,
                        },
                    },
                )
                .resp;
            assert!(pause.ok);
            assert_eq!(bridge.hud_snapshot().state, AgentState::HumanPaused);
        }
    }

    #[test]
    fn enqueue_release_survives_full_command_queue() {
        let (_woken, wake) = test_waker();
        let mut bridge = McpBridge::new_for_test(AgentGuardConfig::default(), wake);
        for i in 0..CMD_QUEUE_CAPACITY {
            let (tx, _rx) = mpsc::sync_channel(1);
            bridge
                .shared
                .send_cmd(QueuedCommand {
                    cmd: BridgeCommand::SessionStatus {
                        id: i as u64,
                        reply: tx,
                    },
                    deadline: Instant::now() + Duration::from_secs(5),
                    cancelled: Arc::new(AtomicBool::new(false)),
                })
                .expect("queue accepts up to capacity");
        }
        bridge.shared.enqueue_release(HeldRelease {
            keys: vec!["KeyA".to_owned()],
            buttons: vec![MouseButton::Left],
        });
        let drained = bridge.drain_commands();
        assert_eq!(drained.len(), CMD_QUEUE_CAPACITY + 1);
        match &drained[0].cmd {
            BridgeCommand::ReleaseHeld(held) => {
                assert_eq!(held.keys, vec!["KeyA".to_owned()]);
                assert_eq!(held.buttons, vec![MouseButton::Left]);
            }
            _ => panic!("safety ReleaseHeld must drain before normal commands"),
        }
    }

    #[test]
    fn expired_capture_prunes_and_overlapping_captures_keep_wake_count() {
        let (_woken, wake) = test_waker();
        let mut bridge = McpBridge::new_for_test(AgentGuardConfig::default(), wake);

        let shared = Arc::clone(&bridge.shared);
        let make_cap = |id: u64, deadline: Instant| {
            shared.pending_capture_count.fetch_add(1, Ordering::AcqRel);
            let slot = CaptureSlot(Arc::clone(&shared.pending_capture_count));
            let (tx, _rx) = mpsc::sync_channel(1);
            PendingCapture {
                id,
                crop: None,
                max_width: None,
                max_height: None,
                format: None,
                quality: None,
                raw_rgba: true,
                deadline,
                cancelled: Arc::new(AtomicBool::new(false)),
                slot: Some(slot),
                reply: tx,
            }
        };

        // Expired capture alone prunes cleanly and clears wake flag.
        let expired = make_cap(1, Instant::now() - Duration::from_secs(1));
        bridge.queue_capture(expired);
        bridge.prune_expired_captures();
        assert!(!bridge.has_pending_capture());
        assert_eq!(
            bridge.shared.pending_capture_count.load(Ordering::Acquire),
            0
        );

        // Overlapping captures: dropping one expired capture leaves the live one waking.
        let cap_a = make_cap(2, Instant::now() - Duration::from_secs(1));
        let cap_b = make_cap(3, Instant::now() + Duration::from_secs(5));
        bridge.queue_capture(cap_a);
        bridge.queue_capture(cap_b);
        bridge.prune_expired_captures();
        assert!(bridge.has_pending_capture());
        assert_eq!(
            bridge.shared.pending_capture_count.load(Ordering::Acquire),
            1
        );
        bridge.fail_pending_captures(McpErrorCode::NoSession, "done");
        assert!(!bridge.has_pending_capture());
        assert_eq!(
            bridge.shared.pending_capture_count.load(Ordering::Acquire),
            0
        );
    }

    // Linux and macOS (unix): tests Unix socket directory ownership/permission/symlink validation.
    #[cfg(unix)]
    #[test]
    fn resolve_socket_path_rejects_broad_permissions_and_symlink_dir() {
        use std::os::unix::fs::PermissionsExt;
        let base = crate::link_channel::socket_folder();
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            os_unix::resolve_socket_path(Some(&base.join("mcp.sock"))).is_err(),
            "must reject 0o755 directory"
        );
        let real = base.join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        assert!(
            os_unix::resolve_socket_path(Some(&link.join("mcp.sock"))).is_err(),
            "must reject symlinked directory"
        );
        assert!(os_unix::resolve_socket_path(Some(&real.join("mcp.sock"))).is_ok());
    }

    #[test]
    fn dev_profile_is_disabled_by_default_and_gated_by_allow_dev() {
        let (_woken, wake) = test_waker();
        let cfg = AgentGuardConfig {
            enabled: true,
            ..AgentGuardConfig::default()
        };

        // 1. Default bridge (allow_dev = false): ComputerUse cannot call Dev ops (Invalid),
        //    and Dev profile itself is rejected fail-closed with Disabled; capabilities omit dev_*.
        let default_bridge = McpBridge::new_for_test(cfg.clone(), wake.clone());
        let default_info = default_bridge.shared.bridge_info();
        assert!(!default_info.capabilities.iter().any(|c| c == "dev_logs"));
        assert!(
            !default_info
                .capabilities
                .iter()
                .any(|c| c == "dev_telemetry")
        );
        assert!(
            !default_info
                .capabilities
                .iter()
                .any(|c| c == "dev_watchdogs")
        );

        let wrong_profile = default_bridge.dispatch_ipc_for_test(McpIpcRequest {
            id: 1,
            version: IPC_PROTOCOL_VERSION,
            profile: McpProfile::ComputerUse,
            op: McpOp::DevTelemetry,
        });
        assert!(!wrong_profile.ok);
        assert_eq!(wrong_profile.error.unwrap().code, McpErrorCode::Invalid);

        for (id, op) in [
            (2, McpOp::DevTelemetry),
            (
                3,
                McpOp::DevLogs {
                    level: None,
                    target: None,
                    limit: Some(10),
                },
            ),
            (4, McpOp::DevWatchdogs),
        ] {
            let denied = default_bridge.dispatch_ipc_for_test(McpIpcRequest {
                id,
                version: IPC_PROTOCOL_VERSION,
                profile: McpProfile::Dev,
                op,
            });
            assert!(!denied.ok);
            assert_eq!(denied.error.unwrap().code, McpErrorCode::Disabled);
        }

        // 2. Opt-in bridge (allow_dev = true): advertises dev capabilities and permits DevLogs.
        let dev_bridge = McpBridge::new_for_test_with_dev(cfg, true, wake);
        let dev_info = dev_bridge.shared.bridge_info();
        assert!(dev_info.capabilities.iter().any(|c| c == "dev_logs"));
        assert!(dev_info.capabilities.iter().any(|c| c == "dev_telemetry"));
        assert!(dev_info.capabilities.iter().any(|c| c == "dev_watchdogs"));

        let wrong_profile_still_invalid = dev_bridge.dispatch_ipc_for_test(McpIpcRequest {
            id: 5,
            version: IPC_PROTOCOL_VERSION,
            profile: McpProfile::ComputerUse,
            op: McpOp::DevLogs {
                level: None,
                target: None,
                limit: Some(5),
            },
        });
        assert!(!wrong_profile_still_invalid.ok);
        assert_eq!(
            wrong_profile_still_invalid.error.unwrap().code,
            McpErrorCode::Invalid
        );

        let dev_logs = dev_bridge.dispatch_ipc_for_test(McpIpcRequest {
            id: 6,
            version: IPC_PROTOCOL_VERSION,
            profile: McpProfile::Dev,
            op: McpOp::DevLogs {
                level: None,
                target: None,
                limit: Some(5),
            },
        });
        assert!(
            dev_logs.ok,
            "DevLogs must succeed when allow_dev=true: {:?}",
            dev_logs.error
        );
    }
}
