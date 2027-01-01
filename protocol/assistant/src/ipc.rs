//! Localhost IPC client for Nightjar Desktop and Rubylight Host MCP bridges.
//!
//! Uses bounded newline-delimited JSON frames ([`MAX_IPC_REQUEST_BYTES`] /
//! [`MAX_IPC_RESPONSE_BYTES`]) with explicit per-request timeouts (5 s for
//! screen capture, 2 s for control and diagnostics).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rubylight_native_api::mcp_ipc::{
    AgentControlAction, BridgeInfo, DEFAULT_CAPTURE_DEADLINE_MS, DEFAULT_CONTROL_DEADLINE_MS,
    IPC_PROTOCOL_VERSION, MAX_IPC_REQUEST_BYTES, MAX_IPC_RESPONSE_BYTES, McpErrorCode, McpIpcError,
    McpIpcRequest, McpIpcResponse, McpOp, McpProfile, McpResult, McpTarget, SessionStatusResult,
    windows_pipe_name,
};
use serde::Serialize;
use serde_json::Value;
use thiserror_compat::IpcError;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::process::RunManifest;

// A single long-lived connection also carries multi-megabyte screenshots.
// The independent MAX_IPC_RESPONSE_BYTES limit still bounds complete replies.
const IPC_READ_BUFFER_BYTES: usize = 64 * 1024;
pub(crate) const CAPTURE_CHANGED: &str = "This capture or wait is no longer valid: control or the target changed, or the connection was lost. Start a new one.";

/// A bridge gives up on a slow action itself and answers with the reason. Wait a little
/// longer than it does: giving up first drops the connection, which ends the agent's
/// approved session.
const BRIDGE_ANSWER_MARGIN_MS: u64 = 1_000;
/// Timeout for `screen_capture` IPC round-trips.
pub const CAPTURE_REQUEST_TIMEOUT: Duration =
    Duration::from_millis(DEFAULT_CAPTURE_DEADLINE_MS + BRIDGE_ANSWER_MARGIN_MS);
/// Timeout for control, input, clipboard, and diagnostic IPC round-trips.
pub const CONTROL_REQUEST_TIMEOUT: Duration =
    Duration::from_millis(DEFAULT_CONTROL_DEADLINE_MS + BRIDGE_ANSWER_MARGIN_MS);
/// The host answers these only when they are done: taking control can create the spectator
/// display and rearrange the others, and long text is typed in checked pieces.
const SLOW_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// AI troubleshooting reads the log's end and may list the graphics cards.
const ASSIST_REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// Target bridge selection mode for `--target`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum IpcTargetMode {
    /// Try Nightjar Desktop first, then Rubylight Host.
    #[default]
    Auto,
    /// Connect only to Nightjar Desktop.
    Nightjar,
    /// Connect only to Rubylight Host.
    Host,
}

/// Errors produced by [`McpIpcClient`].
mod thiserror_compat {
    use std::fmt;

    use rubylight_native_api::mcp_ipc::{McpErrorCode, McpIpcError};

    /// Structured failure returned by the localhost IPC client.
    #[derive(Debug)]
    pub enum IpcError {
        /// No bridge socket/pipe could be reached.
        Connect(String),
        /// Request or response exceeded framing bounds or failed serialization.
        Framing(String),
        /// Underlying socket/pipe I/O failure.
        Io(std::io::Error),
        /// Request exceeded its per-operation deadline.
        Timeout(std::time::Duration),
        /// Remote bridge returned a structured [`McpIpcError`].
        Remote(McpIpcError),
        /// Remote bridge returned an unexpected result variant or mismatched id.
        Protocol(String),
    }

    impl IpcError {
        /// Returns `true` when the bridge explicitly rejected the call with `RateLimited`.
        pub fn is_rate_limited(&self) -> bool {
            matches!(self, Self::Remote(err) if err.code == McpErrorCode::RateLimited)
        }
    }

    impl fmt::Display for IpcError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self {
                Self::Connect(msg) => write!(f, "IPC connect failed: {msg}"),
                Self::Framing(msg) => write!(f, "IPC framing error: {msg}"),
                Self::Io(err) => write!(f, "IPC I/O error: {err}"),
                Self::Timeout(dur) => write!(f, "IPC request timed out after {dur:?}"),
                Self::Remote(err) => write!(f, "{err}"),
                Self::Protocol(msg) => write!(f, "IPC protocol error: {msg}"),
            }
        }
    }

    impl std::error::Error for IpcError {}

    impl From<std::io::Error> for IpcError {
        fn from(err: std::io::Error) -> Self {
            Self::Io(err)
        }
    }
}

pub use thiserror_compat::IpcError as McpClientError;

/// Diagnostic probe outcome returned by [`McpIpcClient::probe_candidates`].
#[derive(Clone, Debug, Serialize)]
pub struct ProbeOutcome {
    pub endpoint: String,
    pub reachable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_verified: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_status: Option<SessionStatusResult>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bridge_info: Option<BridgeInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Aggregated `--doctor` evaluation result enforcing manifest-only reachability
/// and `bridge_info` identity matching when `--manifest` is supplied.
#[derive(Clone, Debug, Serialize)]
pub struct DoctorEvaluation {
    pub ok: bool,
    pub reachable_count: usize,
    pub verified_count: usize,
    pub expected_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub endpoints: Vec<ProbeOutcome>,
}

fn endpoints_match(expected: &str, actual: &str) -> bool {
    // Reject empty or leading/trailing whitespace so endpoint comparison uses
    // the exact string that the OS socket/pipe connector will open.
    if expected.is_empty()
        || actual.is_empty()
        || expected.trim() != expected
        || actual.trim() != actual
    {
        return false;
    }
    let is_pipe = cfg!(windows)
        || expected.starts_with(r"\\.\pipe\")
        || actual.starts_with(r"\\.\pipe\")
        || expected.starts_with("//./pipe/")
        || actual.starts_with("//./pipe/");
    if is_pipe {
        return expected
            .replace('/', "\\")
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(actual.replace('/', "\\").trim_end_matches('\\'));
    }
    let exp_path = std::fs::canonicalize(expected).unwrap_or_else(|_| PathBuf::from(expected));
    let act_path = std::fs::canonicalize(actual).unwrap_or_else(|_| PathBuf::from(actual));
    exp_path == act_path
}

fn manifest_endpoints_for_target(target: IpcTargetMode, manifest: &RunManifest) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut push_unique = |p: &PathBuf| {
        if !out.contains(p) {
            out.push(p.clone());
        }
    };
    match target {
        IpcTargetMode::Auto => {
            if let Some(p) = &manifest.client_pipe {
                push_unique(p);
            }
            if let Some(p) = &manifest.host_pipe {
                push_unique(p);
            }
        }
        IpcTargetMode::Nightjar => {
            if let Some(p) = &manifest.client_pipe {
                push_unique(p);
            }
        }
        IpcTargetMode::Host => {
            if let Some(p) = &manifest.host_pipe {
                push_unique(p);
            }
        }
    }
    out
}

/// Validates that an explicit `--socket` override does not escape `--manifest`
/// isolation. Returns `Err` when both `--manifest` and `--socket` are supplied
/// and `--socket` does not match any manifest-declared endpoint for `target`.
pub fn validate_socket_override(
    target: IpcTargetMode,
    socket_override: Option<&Path>,
    manifest: Option<&RunManifest>,
) -> Result<(), String> {
    let (Some(override_path), Some(m)) = (socket_override, manifest) else {
        return Ok(());
    };
    let allowed = manifest_endpoints_for_target(target, m);
    let override_str = override_path.to_string_lossy();
    if allowed
        .iter()
        .any(|ep| endpoints_match(&ep.to_string_lossy(), &override_str))
    {
        return Ok(());
    }
    Err(format!(
        "refusing --socket override '{}': endpoint is outside --manifest declared endpoints for target {target:?}",
        override_path.display()
    ))
}

/// Verifies a bridge's reported [`BridgeInfo`] against the expected manifest
/// endpoint and `run_id` (fail closed).
///
/// Whenever `manifest.run_id` is non-empty, `info.run_id` MUST be `Some(actual)`
/// matching `manifest.run_id`; omitting `run_id` is rejected.
pub fn verify_bridge_info_against_manifest(
    endpoint: &str,
    info: Option<&BridgeInfo>,
    manifest: &RunManifest,
) -> Result<(), String> {
    let Some(info) = info else {
        return Err(
            "bridge response omitted bridge_info; cannot verify manifest identity".to_owned(),
        );
    };

    let manifest_endpoints = manifest_endpoints_for_target(IpcTargetMode::Auto, manifest);
    if !manifest_endpoints.is_empty()
        && !manifest_endpoints
            .iter()
            .any(|ep| endpoints_match(&ep.to_string_lossy(), endpoint))
    {
        return Err(format!(
            "endpoint '{endpoint}' is not declared in --manifest"
        ));
    }

    if info.endpoint.trim().is_empty() {
        return Err("bridge_info omitted endpoint; cannot verify manifest identity".to_owned());
    }
    if !endpoints_match(endpoint, &info.endpoint) {
        return Err(format!(
            "bridge_info.endpoint '{}' does not match manifest endpoint '{}'",
            info.endpoint, endpoint
        ));
    }

    let expected_run_id = manifest
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let actual_run_id = info
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(exp_id) = expected_run_id {
        let Some(act_id) = actual_run_id else {
            return Err(format!(
                "bridge_info omitted run_id; manifest requires run_id '{exp_id}'"
            ));
        };
        if act_id != exp_id {
            return Err(format!(
                "bridge_info.run_id '{act_id}' does not match manifest run_id '{exp_id}'"
            ));
        }
    }

    Ok(())
}

fn verify_probe_against_manifest(
    probe: &ProbeOutcome,
    manifest: &RunManifest,
) -> Result<(), String> {
    verify_bridge_info_against_manifest(&probe.endpoint, probe.bridge_info.as_ref(), manifest)
}

/// Evaluates `--doctor` probe outcomes.
///
/// Without a manifest, succeeds when at least one candidate is reachable.
/// With a manifest, fails closed: requires at least one manifest-declared
/// endpoint for the target, every manifest-declared endpoint to be reachable,
/// and every reachable bridge's `bridge_info` endpoint/run identity to match
/// the manifest.
pub fn evaluate_doctor_probes(
    mut probes: Vec<ProbeOutcome>,
    manifest: Option<&RunManifest>,
) -> DoctorEvaluation {
    let Some(m) = manifest else {
        let reachable_count = probes.iter().filter(|p| p.reachable).count();
        let expected_count = probes.len();
        return DoctorEvaluation {
            ok: reachable_count > 0,
            reachable_count,
            verified_count: reachable_count,
            expected_count,
            error: None,
            endpoints: probes,
        };
    };

    let expected_count = probes.len();
    if expected_count == 0 {
        return DoctorEvaluation {
            ok: false,
            reachable_count: 0,
            verified_count: 0,
            expected_count: 0,
            error: Some(
                "manifest declared no IPC endpoints for the selected target; refusing fallback to default bridges"
                    .to_owned(),
            ),
            endpoints: probes,
        };
    }

    for probe in &mut probes {
        if !probe.reachable {
            probe.manifest_verified = Some(false);
            continue;
        }
        match verify_probe_against_manifest(probe, m) {
            Ok(()) => {
                probe.manifest_verified = Some(true);
            }
            Err(reason) => {
                probe.manifest_verified = Some(false);
                probe.error = Some(reason);
            }
        }
    }

    let reachable_count = probes.iter().filter(|p| p.reachable).count();
    let verified_count = probes
        .iter()
        .filter(|p| p.reachable && p.manifest_verified == Some(true))
        .count();
    let ok = verified_count == expected_count;
    let error = if ok {
        None
    } else {
        Some(format!(
            "manifest verification failed: {verified_count}/{expected_count} manifest endpoints reachable and identity-verified"
        ))
    };

    DoctorEvaluation {
        ok,
        reachable_count,
        verified_count,
        expected_count,
        error,
        endpoints: probes,
    }
}

/// Builds the ordered Windows named-pipe candidate list for `target` and
/// optional per-user `scope`.
///
/// Order: canonical scoped `rubylight-mcp-<kind>-<scope>` -> canonical unscoped
/// `rubylight-mcp-<kind>` -> legacy compatibility names.
pub fn windows_socket_candidates(target: IpcTargetMode, scope: Option<&str>) -> Vec<PathBuf> {
    windows_socket_candidates_with_computer(target, scope, None)
}

/// Builds the ordered Windows named-pipe candidate list for `target`, an
/// optional per-user `scope`, and an optional machine `computer_scope` (which
/// matches `ApolloService` running as `LocalSystem`, where `USERNAME` is
/// `<COMPUTERNAME>$`).
pub fn windows_socket_candidates_with_computer(
    target: IpcTargetMode,
    scope: Option<&str>,
    computer_scope: Option<&str>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let push_unique = |list: &mut Vec<PathBuf>, p: String| {
        let pb = PathBuf::from(p);
        if !list.iter().any(|existing| {
            existing
                .to_string_lossy()
                .eq_ignore_ascii_case(&pb.to_string_lossy())
        }) {
            list.push(pb);
        }
    };

    let push_desktop = |list: &mut Vec<PathBuf>| {
        if let Some(s) = scope {
            push_unique(list, windows_pipe_name("desktop", Some(s)));
        }
        push_unique(list, windows_pipe_name("desktop", None));
        if let Some(s) = scope
            && !s.trim().is_empty()
        {
            push_unique(list, format!(r"\\.\pipe\nightjar-mcp-{}", s.trim()));
        }
        push_unique(list, r"\\.\pipe\nightjar-mcp".to_owned());
    };

    let push_host = |list: &mut Vec<PathBuf>| {
        if let Some(s) = scope {
            push_unique(list, windows_pipe_name("host", Some(s)));
        }
        if let Some(cs) = computer_scope {
            push_unique(list, windows_pipe_name("host", Some(cs)));
        }
        push_unique(list, windows_pipe_name("host", None));
        push_unique(list, r"\\.\pipe\Rubylight.Mcp.default".to_owned());
    };

    match target {
        IpcTargetMode::Auto => {
            push_desktop(&mut out);
            push_host(&mut out);
        }
        IpcTargetMode::Nightjar => push_desktop(&mut out),
        IpcTargetMode::Host => push_host(&mut out),
    }

    out
}

/// Returns platform default socket or named-pipe paths for the given target mode.
pub fn default_socket_candidates(target: IpcTargetMode) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let scope = rubylight_native_api::mcp_ipc::current_windows_pipe_scope();
        let computer_scope = rubylight_native_api::mcp_ipc::current_windows_computer_pipe_scope();
        windows_socket_candidates_with_computer(target, scope.as_deref(), computer_scope.as_deref())
    }
    #[cfg(not(windows))]
    {
        let mut paths = Vec::new();
        match target {
            IpcTargetMode::Auto => {
                if let Some(p) = default_nightjar_socket() {
                    paths.push(p);
                }
                if let Some(p) = default_host_socket() {
                    paths.push(p);
                }
            }
            IpcTargetMode::Nightjar => {
                if let Some(p) = default_nightjar_socket() {
                    paths.push(p);
                }
            }
            IpcTargetMode::Host => {
                if let Some(p) = default_host_socket() {
                    paths.push(p);
                }
            }
        }
        paths
    }
}

/// Resolves ordered IPC candidates:
/// - When `--manifest` is supplied, discovery is strictly bounded to the
///   manifest's target-filtered isolated endpoints (fail closed: NEVER appends
///   platform default desktop/host paths). An explicit `--socket` override is
///   permitted ONLY if it matches one of those manifest endpoints; otherwise an
///   empty list is returned.
/// - Without `--manifest`, an explicit `--socket` override returns ONLY that path.
/// - Otherwise returns platform default candidates for `target`.
pub fn resolve_candidates(
    target: IpcTargetMode,
    socket_override: Option<PathBuf>,
    manifest: Option<&RunManifest>,
) -> Vec<PathBuf> {
    if let Some(m) = manifest {
        let allowed = manifest_endpoints_for_target(target, m);
        if let Some(path) = socket_override {
            let path_str = path.to_string_lossy();
            if let Some(matched) = allowed
                .iter()
                .find(|ep| endpoints_match(&ep.to_string_lossy(), &path_str))
            {
                return vec![matched.clone()];
            }
            // Fail closed: explicit --socket outside --manifest is refused.
            return Vec::new();
        }
        // Fail closed: manifest-scoped discovery never falls back to default bridges.
        return allowed;
    }

    if let Some(path) = socket_override {
        return vec![path];
    }

    let mut out = Vec::new();
    for default_path in default_socket_candidates(target) {
        if !out.contains(&default_path) {
            out.push(default_path);
        }
    }

    out
}

// POSIX Unix domain socket path resolution for Linux and macOS.
#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail on POSIX systems.
    unsafe { libc::geteuid() }
}

// Linux default Nightjar Desktop Unix socket path (matches desktop/src/mcp_bridge.rs).
#[cfg(target_os = "linux")]
fn default_nightjar_socket() -> Option<PathBuf> {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime.is_empty()
    {
        return Some(PathBuf::from(runtime).join("nightjar-mcp").join("mcp.sock"));
    }
    Some(
        std::env::temp_dir()
            .join(format!("nightjar-mcp-{}", current_uid()))
            .join("mcp.sock"),
    )
}

// Linux default Rubylight Host Unix socket path (matches session/src/mcp_bridge.rs).
#[cfg(target_os = "linux")]
fn default_host_socket() -> Option<PathBuf> {
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime.is_empty()
    {
        return Some(PathBuf::from(runtime).join("rubylight").join("mcp.sock"));
    }
    Some(
        std::env::temp_dir()
            .join(format!("rubylight-mcp-{}", current_uid()))
            .join("mcp.sock"),
    )
}

// macOS default Nightjar Desktop Unix socket path (matches desktop/src/mcp_bridge.rs).
#[cfg(target_os = "macos")]
fn default_nightjar_socket() -> Option<PathBuf> {
    Some(
        std::env::temp_dir()
            .join(format!("nightjar-mcp-{}", current_uid()))
            .join("mcp.sock"),
    )
}

// macOS default Rubylight Host Unix socket path (matches session/src/mcp_bridge.rs).
#[cfg(target_os = "macos")]
fn default_host_socket() -> Option<PathBuf> {
    Some(
        std::env::temp_dir()
            .join(format!("rubylight-mcp-{}", current_uid()))
            .join("mcp.sock"),
    )
}

// Fallback for non-Linux/macOS Unix platforms (e.g. BSDs).
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn default_nightjar_socket() -> Option<PathBuf> {
    Some(
        std::env::temp_dir()
            .join(format!("nightjar-mcp-{}", current_uid()))
            .join("mcp.sock"),
    )
}

// Fallback for non-Linux/macOS Unix platforms (e.g. BSDs).
#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn default_host_socket() -> Option<PathBuf> {
    Some(
        std::env::temp_dir()
            .join(format!("rubylight-mcp-{}", current_uid()))
            .join("mcp.sock"),
    )
}

trait AsyncIpcStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncIpcStream for T {}

struct FramedConn {
    reader: BufReader<Box<dyn AsyncIpcStream>>,
    path: PathBuf,
}

fn request_timeout(op: &McpOp) -> Duration {
    match op {
        McpOp::ScreenCapture { .. } => CAPTURE_REQUEST_TIMEOUT,
        McpOp::Assist { .. } => ASSIST_REQUEST_TIMEOUT,
        McpOp::KeyboardType { .. }
        | McpOp::AgentControl {
            action: AgentControlAction::RequestControl | AgentControlAction::SelectSpectatorDisplay,
            ..
        } => SLOW_REQUEST_TIMEOUT,
        _ => CONTROL_REQUEST_TIMEOUT,
    }
}

/// On cancellation, timeout or a broken frame, the next caller must
/// reconnect. A partial write or unread reply cannot be reused, and a
/// reconnect can select a different bridge even at the same endpoint.
struct PendingExchange<'a> {
    conn: &'a mut Option<FramedConn>,
    retired: &'a AtomicU64,
    id: u64,
    complete: bool,
}

impl Drop for PendingExchange<'_> {
    fn drop(&mut self) {
        if !self.complete {
            self.retired.store(self.id, Ordering::Release);
            *self.conn = None;
        }
    }
}

// Unix domain socket transport for Linux/macOS localhost IPC.
#[cfg(unix)]
async fn connect_path(path: &Path) -> std::io::Result<Box<dyn AsyncIpcStream>> {
    let stream = tokio::net::UnixStream::connect(path).await?;
    Ok(Box::new(stream))
}

// Windows named-pipe transport for localhost IPC.
#[cfg(windows)]
async fn connect_path(path: &Path) -> std::io::Result<Box<dyn AsyncIpcStream>> {
    use tokio::net::windows::named_pipe::ClientOptions;
    let client = ClientOptions::new().open(path)?;
    Ok(Box::new(client))
}

/// Persistent localhost IPC client with bounded framing, manifest identity
/// verification on every connect/reconnect, and auto-reconnect.
pub struct McpIpcClient {
    assistant_target: Option<McpTarget>,
    candidates: Vec<PathBuf>,
    manifest: Option<RunManifest>,
    override_rejection: Option<String>,
    next_id: AtomicU64,
    // Set under the connection lock, read by outstanding image workers. A
    // request ID is local to this IPC client and never comes from the bridge.
    retired_captures: AtomicU64,
    conn: Mutex<Option<FramedConn>>,
}

impl McpIpcClient {
    /// Creates a client using either an explicit socket/pipe path override or
    /// platform defaults derived from `target`.
    pub fn new(target: IpcTargetMode, socket_override: Option<PathBuf>) -> Self {
        Self::new_with_manifest(target, socket_override, None)
    }

    /// Creates a client scoped to `manifest` when provided (failing closed if
    /// `socket_override` points outside `manifest`), otherwise using
    /// `socket_override` or platform defaults.
    pub fn new_with_manifest(
        target: IpcTargetMode,
        socket_override: Option<PathBuf>,
        manifest: Option<&RunManifest>,
    ) -> Self {
        let override_rejection =
            validate_socket_override(target, socket_override.as_deref(), manifest).err();
        Self {
            assistant_target: None,
            candidates: resolve_candidates(target, socket_override, manifest),
            manifest: manifest.cloned(),
            override_rejection,
            next_id: AtomicU64::new(1),
            retired_captures: AtomicU64::new(0),
            conn: Mutex::new(None),
        }
    }

    pub(crate) fn for_assistant(mut self, target: IpcTargetMode) -> Result<Self, String> {
        self.assistant_target = Some(match target {
            IpcTargetMode::Nightjar => McpTarget::Nightjar,
            IpcTargetMode::Host => McpTarget::Host,
            IpcTargetMode::Auto => {
                return Err("--assistant requires --target host or --target nightjar".into());
            }
        });
        Ok(self)
    }

    /// Creates an independent [`McpIpcClient`] sharing this client's immutable
    /// endpoint candidates, manifest, and override policy, with a fresh
    /// disconnected IPC socket/pipe slot and request-id counter.
    ///
    /// Used by Streamable HTTP so every authenticated MCP session owns its own
    /// localhost IPC connection, bridge `conn_id`, and disconnect lease cleanup.
    pub fn spawn_session_client(&self) -> Self {
        Self {
            assistant_target: self.assistant_target,
            candidates: self.candidates.clone(),
            manifest: self.manifest.clone(),
            override_rejection: self.override_rejection.clone(),
            next_id: AtomicU64::new(1),
            retired_captures: AtomicU64::new(0),
            conn: Mutex::new(None),
        }
    }

    /// Returns the ordered socket/pipe candidate list this client will try.
    pub fn candidates(&self) -> &[PathBuf] {
        &self.candidates
    }

    /// Returns the currently connected endpoint path, if connected.
    pub async fn connected_endpoint(&self) -> Option<PathBuf> {
        self.conn.lock().await.as_ref().map(|c| c.path.clone())
    }

    /// Sends an [`McpOp`] over localhost IPC with the specified `profile` and
    /// enforces the appropriate per-operation timeout.
    pub async fn call(&self, profile: McpProfile, op: McpOp) -> Result<McpResult, IpcError> {
        self.call_with_raw(profile, op).await.map(|(res, _)| res)
    }

    /// Sends an [`McpOp`] and returns both the typed [`McpResult`] and the raw
    /// JSON value of the `result` object so callers can inspect optional
    /// additive fields (`bridge_info`, `timestamp_ms`, `encoded_format`, etc.).
    pub async fn call_with_raw(
        &self,
        profile: McpProfile,
        op: McpOp,
    ) -> Result<(McpResult, Value), IpcError> {
        self.call_ordered(profile, op, None)
            .await
            .map(|(result, raw, _)| (result, raw))
    }

    /// A frame from this request or earlier belongs to a previous selection.
    pub(crate) fn retired_captures(&self) -> u64 {
        self.retired_captures.load(Ordering::Acquire)
    }

    /// Include the existing IPC request order for work completed off-thread.
    pub(crate) async fn call_ordered(
        &self,
        profile: McpProfile,
        op: McpOp,
        capture_selection: Option<u64>,
    ) -> Result<(McpResult, Value, u64), IpcError> {
        let timeout = request_timeout(&op);

        let mut guard = self.conn.lock().await;
        // Selection changes and outgoing requests are serialized here. A
        // waiting capture cannot spend an action on a newly selected display.
        if capture_selection.is_some_and(|id| id != self.retired_captures()) {
            return Err(IpcError::Protocol(CAPTURE_CHANGED.to_owned()));
        }
        if guard.is_none() {
            let conn = self.connect_any().await?;
            *guard = Some(conn);
        }

        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let changes_target = matches!(&op, McpOp::AgentControl { action, .. }
            if !matches!(action, AgentControlAction::Status | AgentControlAction::AuditTail));
        let encoded = encode_request(id, profile, op)?;
        // Retire before sending. A cancelled call can still change the bridge.
        if changes_target {
            self.retired_captures.store(id, Ordering::Release);
        }

        let mut pending = PendingExchange {
            conn: &mut guard,
            retired: &self.retired_captures,
            id,
            complete: false,
        };
        let Some(conn) = pending.conn.as_mut() else {
            return Err(IpcError::Connect("no active IPC connection".to_owned()));
        };

        let exchange = tokio::time::timeout(timeout, exchange_frame(&mut conn.reader, &encoded));
        let result = match exchange.await {
            Ok(Ok(line)) => decode_response_with_raw(&line, id),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(IpcError::Timeout(timeout)),
        };
        pending.complete = matches!(result, Ok(_) | Err(IpcError::Remote(_)));
        match result {
            Ok((result, raw)) => Ok((result, raw, id)),
            Err(IpcError::Remote(err)) => {
                if matches!(
                    err.code,
                    McpErrorCode::Disabled
                        | McpErrorCode::AwaitingApproval
                        | McpErrorCode::Preempted
                        | McpErrorCode::KillSwitch
                        | McpErrorCode::NoSession
                ) {
                    self.retired_captures.store(id, Ordering::Release);
                }
                Err(IpcError::Remote(err))
            }
            Err(err) => Err(err),
        }
    }

    /// Independently probes every configured candidate endpoint with
    /// `session_status`, extracting optional `bridge_info` metadata for `--doctor`.
    pub async fn probe_candidates(&self) -> Vec<ProbeOutcome> {
        let mut outcomes = Vec::with_capacity(self.candidates.len());
        for path in &self.candidates {
            let endpoint = path.to_string_lossy().into_owned();
            let stream = match connect_path(path).await {
                Ok(s) => s,
                Err(err) => {
                    outcomes.push(ProbeOutcome {
                        endpoint,
                        reachable: false,
                        manifest_verified: None,
                        session_status: None,
                        bridge_info: None,
                        error: Some(err.to_string()),
                    });
                    continue;
                }
            };

            let mut reader = BufReader::new(stream);
            let encoded = match encode_request(1, McpProfile::ComputerUse, McpOp::SessionStatus) {
                Ok(b) => b,
                Err(err) => {
                    outcomes.push(ProbeOutcome {
                        endpoint,
                        reachable: false,
                        manifest_verified: None,
                        session_status: None,
                        bridge_info: None,
                        error: Some(err.to_string()),
                    });
                    continue;
                }
            };

            let line = match tokio::time::timeout(
                CONTROL_REQUEST_TIMEOUT,
                exchange_frame(&mut reader, &encoded),
            )
            .await
            {
                Ok(Ok(line)) => line,
                Ok(Err(err)) => {
                    outcomes.push(ProbeOutcome {
                        endpoint,
                        reachable: false,
                        manifest_verified: None,
                        session_status: None,
                        bridge_info: None,
                        error: Some(err.to_string()),
                    });
                    continue;
                }
                Err(_) => {
                    outcomes.push(ProbeOutcome {
                        endpoint,
                        reachable: false,
                        manifest_verified: None,
                        session_status: None,
                        bridge_info: None,
                        error: Some(format!("probe timed out after {CONTROL_REQUEST_TIMEOUT:?}")),
                    });
                    continue;
                }
            };

            match decode_response_with_raw(&line, 1) {
                Ok((McpResult::SessionStatus(status), raw)) => {
                    let bridge_info = raw
                        .get("bridge_info")
                        .and_then(|v| serde_json::from_value::<BridgeInfo>(v.clone()).ok());
                    outcomes.push(ProbeOutcome {
                        endpoint,
                        reachable: true,
                        manifest_verified: None,
                        session_status: Some(status),
                        bridge_info,
                        error: None,
                    });
                }
                Ok(_) => outcomes.push(ProbeOutcome {
                    endpoint,
                    reachable: true,
                    manifest_verified: None,
                    session_status: None,
                    bridge_info: None,
                    error: Some("unexpected response variant for session_status".to_owned()),
                }),
                Err(err) => outcomes.push(ProbeOutcome {
                    endpoint,
                    reachable: false,
                    manifest_verified: None,
                    session_status: None,
                    bridge_info: None,
                    error: Some(err.to_string()),
                }),
            }
        }
        outcomes
    }

    async fn verify_connection(
        &self,
        reader: &mut BufReader<Box<dyn AsyncIpcStream>>,
        path: &Path,
    ) -> Result<(), String> {
        let handshake_id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let encoded = encode_request(handshake_id, McpProfile::ComputerUse, McpOp::SessionStatus)
            .map_err(|err| format!("manifest identity handshake encode failed: {err}"))?;
        let line = tokio::time::timeout(CONTROL_REQUEST_TIMEOUT, exchange_frame(reader, &encoded))
            .await
            .map_err(|_| {
                format!("manifest identity handshake timed out after {CONTROL_REQUEST_TIMEOUT:?}")
            })?
            .map_err(|err| format!("manifest identity handshake failed: {err}"))?;

        let (result, raw) = decode_response_with_raw(&line, handshake_id)
            .map_err(|err| format!("manifest identity handshake response error: {err}"))?;
        if !matches!(result, McpResult::SessionStatus(_)) {
            return Err(
                "unexpected response variant during manifest identity handshake".to_owned(),
            );
        }
        let bridge_info = raw
            .get("bridge_info")
            .and_then(|v| serde_json::from_value::<BridgeInfo>(v.clone()).ok());
        if let Some(target) = self.assistant_target
            && !bridge_info.as_ref().is_some_and(|info| {
                info.target == target
                    && info
                        .capabilities
                        .iter()
                        .any(|name| name == "supervised_assistant")
                    && info
                        .capabilities
                        .iter()
                        .any(|name| name == "approval_required")
                    && info
                        .effective_guard_config
                        .as_ref()
                        .is_none_or(|cfg| cfg.require_session_approval)
            })
        {
            return Err("Update the selected app and turn on Allow requests.".into());
        }
        if let Some(manifest) = &self.manifest {
            verify_bridge_info_against_manifest(
                &path.to_string_lossy(),
                bridge_info.as_ref(),
                manifest,
            )?;
        }
        Ok(())
    }

    async fn connect_any(&self) -> Result<FramedConn, IpcError> {
        if let Some(reason) = &self.override_rejection {
            return Err(IpcError::Connect(reason.clone()));
        }
        if self.candidates.is_empty() {
            if self.manifest.is_some() {
                return Err(IpcError::Connect(
                    "manifest declared no IPC endpoints for the selected target; refusing fallback to default bridges"
                        .to_owned(),
                ));
            }
            return Err(IpcError::Connect(
                "no IPC socket candidates configured for this platform".to_owned(),
            ));
        }
        let mut errors = Vec::new();
        for path in &self.candidates {
            match connect_path(path).await {
                Ok(stream) => {
                    let mut reader = BufReader::with_capacity(IPC_READ_BUFFER_BYTES, stream);
                    if (self.manifest.is_some() || self.assistant_target.is_some())
                        && let Err(reason) = self.verify_connection(&mut reader, path).await
                    {
                        errors.push(format!("{}: {reason}", path.display()));
                        continue;
                    }
                    return Ok(FramedConn {
                        reader,
                        path: path.clone(),
                    });
                }
                Err(err) => {
                    errors.push(format!("{}: {err}", path.display()));
                }
            }
        }
        Err(IpcError::Connect(errors.join("; ")))
    }
}

fn encode_request(id: u64, profile: McpProfile, op: McpOp) -> Result<Vec<u8>, IpcError> {
    let req = McpIpcRequest {
        id,
        version: IPC_PROTOCOL_VERSION,
        profile,
        op,
    };
    let mut encoded = serde_json::to_vec(&req).map_err(|err| IpcError::Framing(err.to_string()))?;
    if encoded.len() > MAX_IPC_REQUEST_BYTES {
        return Err(IpcError::Framing(format!(
            "request exceeds {MAX_IPC_REQUEST_BYTES} bytes ({} bytes)",
            encoded.len()
        )));
    }
    if encoded.contains(&b'\n') {
        return Err(IpcError::Framing(
            "serialized request unexpectedly contains newline".to_owned(),
        ));
    }
    encoded.push(b'\n');
    Ok(encoded)
}

fn decode_response_with_raw(line: &[u8], expected_id: u64) -> Result<(McpResult, Value), IpcError> {
    let raw_val: Value = serde_json::from_slice(line)
        .map_err(|err| IpcError::Framing(format!("invalid response JSON: {err}")))?;
    // Copy only small metadata fields out before moving the full DOM (which may
    // hold a multi-megabyte base64 frame) into typed deserialization.
    let raw_result = match raw_val.get("result").and_then(Value::as_object) {
        Some(obj) => {
            let mut meta = serde_json::Map::with_capacity(obj.len().min(8));
            for (k, v) in obj {
                if matches!(k.as_str(), "rgba_base64" | "encoded_base64") {
                    continue;
                }
                meta.insert(k.clone(), v.clone());
            }
            Value::Object(meta)
        }
        None => Value::Null,
    };
    let resp: McpIpcResponse = serde_json::from_value(raw_val)
        .map_err(|err| IpcError::Framing(format!("invalid response JSON: {err}")))?;
    if resp.id != expected_id {
        return Err(IpcError::Protocol(format!(
            "response id mismatch (expected {expected_id}, got {})",
            resp.id
        )));
    }
    if !resp.ok {
        let err = resp.error.unwrap_or_else(|| {
            McpIpcError::new(
                McpErrorCode::Internal,
                "bridge returned ok=false without an error payload",
            )
        });
        return Err(IpcError::Remote(err));
    }
    let result = resp.result.ok_or_else(|| {
        IpcError::Protocol("bridge returned ok=true without a result payload".to_owned())
    })?;
    Ok((result, raw_result))
}

async fn exchange_frame(
    reader: &mut BufReader<Box<dyn AsyncIpcStream>>,
    request_line: &[u8],
) -> Result<Vec<u8>, IpcError> {
    reader.get_mut().write_all(request_line).await?;
    reader.get_mut().flush().await?;
    read_bounded_line(reader, MAX_IPC_RESPONSE_BYTES).await
}

async fn read_bounded_line<R: AsyncBufReadExt + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Vec<u8>, IpcError> {
    let mut out = Vec::new();
    loop {
        let buf = reader.fill_buf().await?;
        if buf.is_empty() {
            if out.is_empty() {
                return Err(IpcError::Io(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "IPC bridge closed connection",
                )));
            }
            return Err(IpcError::Framing(
                "IPC bridge closed connection mid-frame".to_owned(),
            ));
        }

        // Slice::contains uses a bulk byte scan for full image chunks.
        if (buf.len() < 1024 || buf.contains(&b'\n'))
            && let Some(pos) = buf.iter().position(|&b| b == b'\n')
        {
            if out.len() + pos > max_bytes {
                reader.consume(pos + 1);
                return Err(IpcError::Framing(format!(
                    "response exceeds {max_bytes} bytes"
                )));
            }
            out.extend_from_slice(&buf[..pos]);
            reader.consume(pos + 1);
            if out.last() == Some(&b'\r') {
                out.pop();
            }
            return Ok(out);
        }

        let chunk_len = buf.len();
        if out.len() + chunk_len > max_bytes {
            return Err(IpcError::Framing(format!(
                "response exceeds {max_bytes} bytes"
            )));
        }
        out.extend_from_slice(buf);
        reader.consume(chunk_len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelling_a_sent_request_drops_the_unread_reply_and_retires_captures() {
        let client = McpIpcClient::new(IpcTargetMode::Host, None);
        let (endpoint, bridge) = tokio::io::duplex(4096);
        *client.conn.lock().await = Some(FramedConn {
            reader: BufReader::new(Box::new(endpoint)),
            path: "test-bridge".into(),
        });
        let mut bridge = BufReader::new(bridge);
        let id = {
            let mut line = Vec::new();
            let request = client.call(McpProfile::ComputerUse, McpOp::SessionStatus);
            tokio::select! {
                _ = request => panic!("bridge has not replied"),
                sent = bridge.read_until(b'\n', &mut line) => assert!(sent.unwrap() > 0),
            }
            serde_json::from_slice::<McpIpcRequest>(&line).unwrap().id
        };
        assert!(client.connected_endpoint().await.is_none());
        assert_eq!(client.retired_captures(), id);
    }

    #[tokio::test]
    async fn a_bridge_that_reports_its_own_timeout_keeps_the_session_connected() {
        let client = McpIpcClient::new(IpcTargetMode::Host, None);
        let (endpoint, bridge) = tokio::io::duplex(4096);
        *client.conn.lock().await = Some(FramedConn {
            reader: BufReader::new(Box::new(endpoint)),
            path: "test-bridge".into(),
        });
        let mut bridge = BufReader::new(bridge);
        let answer = async {
            let mut line = Vec::new();
            bridge.read_until(b'\n', &mut line).await.unwrap();
            let id = serde_json::from_slice::<McpIpcRequest>(&line).unwrap().id;
            // The bridge's own deadline starts when it reads the request.
            tokio::time::sleep(Duration::from_millis(DEFAULT_CONTROL_DEADLINE_MS + 50)).await;
            let reply = McpIpcResponse::err(id, McpErrorCode::Internal, "timed out");
            let mut bytes = serde_json::to_vec(&reply).unwrap();
            bytes.push(b'\n');
            bridge.get_mut().write_all(&bytes).await.unwrap();
        };
        let (result, ()) = tokio::join!(
            client.call(McpProfile::ComputerUse, McpOp::ClipboardGet),
            answer
        );
        assert!(matches!(result, Err(IpcError::Remote(_))));
        assert!(client.connected_endpoint().await.is_some());
    }

    #[test]
    fn requests_wait_longer_than_the_bridge_does() {
        let control = |action| McpOp::AgentControl {
            action,
            reason: None,
            limit: None,
        };
        let capture = McpOp::ScreenCapture {
            crop: None,
            max_width: None,
            max_height: None,
            format: None,
            quality: None,
            raw_rgba: false,
        };
        assert!(request_timeout(&capture) > Duration::from_millis(DEFAULT_CAPTURE_DEADLINE_MS));
        let status = request_timeout(&McpOp::SessionStatus);
        assert!(status > Duration::from_millis(DEFAULT_CONTROL_DEADLINE_MS));
        for op in [
            control(AgentControlAction::RequestControl),
            control(AgentControlAction::SelectSpectatorDisplay),
            McpOp::KeyboardType { text: "x".into() },
        ] {
            assert_eq!(request_timeout(&op), SLOW_REQUEST_TIMEOUT);
        }
        assert_eq!(
            request_timeout(&control(AgentControlAction::Status)),
            CONTROL_REQUEST_TIMEOUT
        );
    }

    #[tokio::test]
    async fn bounded_capture_reader_preserves_line_limits_and_buffered_replies() {
        let n = IPC_READ_BUFFER_BYTES * 2 + 17;
        let mut bytes = vec![b'x'; n];
        bytes.extend_from_slice(b"\r\nnext\n");
        let mut reader = BufReader::with_capacity(IPC_READ_BUFFER_BYTES, bytes.as_slice());
        assert_eq!(
            read_bounded_line(&mut reader, n + 1).await.unwrap(),
            &bytes[..n]
        );
        assert_eq!(read_bounded_line(&mut reader, 4).await.unwrap(), b"next");
        for max_bytes in [n, IPC_READ_BUFFER_BYTES - 1] {
            let mut reader = BufReader::with_capacity(IPC_READ_BUFFER_BYTES, bytes.as_slice());
            assert!(matches!(
                read_bounded_line(&mut reader, max_bytes).await,
                Err(IpcError::Framing(_))
            ));
        }
    }

    #[test]
    fn windows_candidates_prefer_canonical_scoped_then_unscoped_then_legacy() {
        let desktop = windows_socket_candidates(IpcTargetMode::Nightjar, Some("S-1-5-21-1"));
        assert_eq!(
            desktop[0],
            PathBuf::from(r"\\.\pipe\rubylight-mcp-desktop-S-1-5-21-1")
        );
        assert_eq!(desktop[1], PathBuf::from(r"\\.\pipe\rubylight-mcp-desktop"));
        assert!(desktop.contains(&PathBuf::from(r"\\.\pipe\nightjar-mcp-S-1-5-21-1")));

        let host = windows_socket_candidates(IpcTargetMode::Host, Some("S-1-5-21-1"));
        assert_eq!(
            host[0],
            PathBuf::from(r"\\.\pipe\rubylight-mcp-host-S-1-5-21-1")
        );
        assert_eq!(host[1], PathBuf::from(r"\\.\pipe\rubylight-mcp-host"));
        assert!(host.contains(&PathBuf::from(r"\\.\pipe\Rubylight.Mcp.default")));

        let host_with_computer = windows_socket_candidates_with_computer(
            IpcTargetMode::Host,
            Some("ramazan"),
            Some("HOMEPC"),
        );
        assert_eq!(
            host_with_computer[0],
            PathBuf::from(r"\\.\pipe\rubylight-mcp-host-ramazan")
        );
        assert_eq!(
            host_with_computer[1],
            PathBuf::from(r"\\.\pipe\rubylight-mcp-host-HOMEPC")
        );
        assert_eq!(
            host_with_computer[2],
            PathBuf::from(r"\\.\pipe\rubylight-mcp-host")
        );
        // Case-insensitive dedup when user scope matches computer scope.
        let host_dedup = windows_socket_candidates_with_computer(
            IpcTargetMode::Host,
            Some("homepc"),
            Some("HOMEPC"),
        );
        assert_eq!(host_dedup.len(), 3);
    }

    #[test]
    fn resolve_candidates_manifest_never_falls_back_to_default_endpoints() {
        let manifest = RunManifest {
            run_id: Some("iso-run-1".to_owned()),
            isolated: Some(true),
            profile_dir: Some(PathBuf::from("/tmp/iso-profile")),
            client_pipe: Some(PathBuf::from("/tmp/manifest-client.sock")),
            host_pipe: Some(PathBuf::from("/tmp/manifest-host.sock")),
            ..RunManifest::default()
        };

        // Explicit --socket outside --manifest MUST fail closed (empty candidate list + validation error).
        let outside = PathBuf::from("/tmp/explicit.sock");
        assert!(
            resolve_candidates(IpcTargetMode::Auto, Some(outside.clone()), Some(&manifest))
                .is_empty()
        );
        let override_err =
            validate_socket_override(IpcTargetMode::Auto, Some(&outside), Some(&manifest))
                .expect_err("outside --socket must be rejected");
        assert!(override_err.contains("outside --manifest"));

        // Explicit --socket matching a wrong target in --manifest MUST fail closed.
        assert!(
            resolve_candidates(
                IpcTargetMode::Nightjar,
                Some(PathBuf::from("/tmp/manifest-host.sock")),
                Some(&manifest),
            )
            .is_empty()
        );

        // Explicit --socket matching a manifest endpoint for the selected target IS allowed.
        let matching_override = resolve_candidates(
            IpcTargetMode::Auto,
            Some(PathBuf::from("/tmp/manifest-host.sock")),
            Some(&manifest),
        );
        assert_eq!(
            matching_override,
            vec![PathBuf::from("/tmp/manifest-host.sock")]
        );
        assert!(
            validate_socket_override(
                IpcTargetMode::Auto,
                Some(Path::new("/tmp/manifest-host.sock")),
                Some(&manifest),
            )
            .is_ok()
        );

        // Without --manifest, explicit --socket override works normally.
        let explicit_no_manifest =
            resolve_candidates(IpcTargetMode::Auto, Some(outside.clone()), None);
        assert_eq!(explicit_no_manifest, vec![outside]);

        // Auto returns ONLY the two manifest endpoints (never default endpoints).
        let from_manifest = resolve_candidates(IpcTargetMode::Auto, None, Some(&manifest));
        assert_eq!(
            from_manifest,
            vec![
                PathBuf::from("/tmp/manifest-client.sock"),
                PathBuf::from("/tmp/manifest-host.sock"),
            ]
        );
        for def in default_socket_candidates(IpcTargetMode::Auto) {
            assert!(
                !from_manifest.contains(&def),
                "manifest discovery must never include default endpoint {}",
                def.display()
            );
        }

        // Target-filtered manifest returns ONLY that target's manifest endpoint.
        let host_only = resolve_candidates(IpcTargetMode::Host, None, Some(&manifest));
        assert_eq!(host_only, vec![PathBuf::from("/tmp/manifest-host.sock")]);

        // Manifest with NO pipe for target fails closed with an empty list (never defaults!).
        let empty_manifest = RunManifest::default();
        assert!(resolve_candidates(IpcTargetMode::Auto, None, Some(&empty_manifest)).is_empty());
        assert!(
            resolve_candidates(IpcTargetMode::Nightjar, None, Some(&empty_manifest)).is_empty()
        );
        assert!(resolve_candidates(IpcTargetMode::Host, None, Some(&empty_manifest)).is_empty());
    }

    #[test]
    fn evaluate_doctor_probes_enforces_manifest_reachability_and_identity() {
        use rubylight_native_api::mcp_ipc::McpTarget;

        let manifest = RunManifest {
            run_id: Some("iso-run-42".to_owned()),
            isolated: Some(true),
            profile_dir: Some(PathBuf::from("/tmp/iso-profile")),
            client_pipe: Some(PathBuf::from("/tmp/iso-client.sock")),
            host_pipe: Some(PathBuf::from("/tmp/iso-host.sock")),
            ..RunManifest::default()
        };

        // 1. Empty probes with manifest fails closed.
        let empty_eval = evaluate_doctor_probes(Vec::new(), Some(&manifest));
        assert!(!empty_eval.ok);
        assert!(empty_eval.error.is_some());

        // 2. Reachable bridge missing bridge_info fails closed.
        let missing_info = ProbeOutcome {
            endpoint: "/tmp/iso-client.sock".to_owned(),
            reachable: true,
            manifest_verified: None,
            session_status: None,
            bridge_info: None,
            error: None,
        };
        let eval_missing = evaluate_doctor_probes(vec![missing_info], Some(&manifest));
        assert!(!eval_missing.ok);
        assert_eq!(eval_missing.verified_count, 0);

        // 3. Bridge reporting an unrelated default endpoint fails closed.
        let wrong_endpoint = ProbeOutcome {
            endpoint: "/tmp/iso-client.sock".to_owned(),
            reachable: true,
            manifest_verified: None,
            session_status: None,
            bridge_info: Some(BridgeInfo {
                target: McpTarget::Nightjar,
                version: "8.0.0".to_owned(),
                build_sha: None,
                run_id: Some("iso-run-42".to_owned()),
                session_id: None,
                capabilities: Vec::new(),
                effective_guard_config: None,
                endpoint: "/run/user/1000/nightjar-mcp/mcp.sock".to_owned(),
            }),
            error: None,
        };
        let eval_wrong_ep = evaluate_doctor_probes(vec![wrong_endpoint], Some(&manifest));
        assert!(!eval_wrong_ep.ok);
        assert!(
            eval_wrong_ep.endpoints[0]
                .error
                .as_deref()
                .unwrap_or("")
                .contains("does not match manifest endpoint")
        );

        // 4. Bridge reporting wrong run_id fails closed.
        let wrong_run = ProbeOutcome {
            endpoint: "/tmp/iso-client.sock".to_owned(),
            reachable: true,
            manifest_verified: None,
            session_status: None,
            bridge_info: Some(BridgeInfo {
                target: McpTarget::Nightjar,
                version: "8.0.0".to_owned(),
                build_sha: None,
                run_id: Some("other-run".to_owned()),
                session_id: None,
                capabilities: Vec::new(),
                effective_guard_config: None,
                endpoint: "/tmp/iso-client.sock".to_owned(),
            }),
            error: None,
        };
        let eval_wrong_run = evaluate_doctor_probes(vec![wrong_run], Some(&manifest));
        assert!(!eval_wrong_run.ok);

        // 5. Bridge OMITTING run_id when manifest specifies run_id MUST fail closed!
        let missing_run_host = ProbeOutcome {
            endpoint: "/tmp/iso-host.sock".to_owned(),
            reachable: true,
            manifest_verified: None,
            session_status: None,
            bridge_info: Some(BridgeInfo {
                target: McpTarget::Host,
                version: "8.0.0".to_owned(),
                build_sha: None,
                run_id: None,
                session_id: None,
                capabilities: Vec::new(),
                effective_guard_config: None,
                endpoint: "/tmp/iso-host.sock".to_owned(),
            }),
            error: None,
        };
        let eval_missing_run = evaluate_doctor_probes(vec![missing_run_host], Some(&manifest));
        assert!(!eval_missing_run.ok);
        assert_eq!(eval_missing_run.verified_count, 0);
        assert!(
            eval_missing_run.endpoints[0]
                .error
                .as_deref()
                .unwrap_or("")
                .contains("omitted run_id")
        );

        // 6. Partial reachability (1 of 2 manifest endpoints unreachable) fails closed.
        let ok_client = ProbeOutcome {
            endpoint: "/tmp/iso-client.sock".to_owned(),
            reachable: true,
            manifest_verified: None,
            session_status: None,
            bridge_info: Some(BridgeInfo {
                target: McpTarget::Nightjar,
                version: "8.0.0".to_owned(),
                build_sha: None,
                run_id: Some("iso-run-42".to_owned()),
                session_id: None,
                capabilities: Vec::new(),
                effective_guard_config: None,
                endpoint: "/tmp/iso-client.sock".to_owned(),
            }),
            error: None,
        };
        let down_host = ProbeOutcome {
            endpoint: "/tmp/iso-host.sock".to_owned(),
            reachable: false,
            manifest_verified: None,
            session_status: None,
            bridge_info: None,
            error: Some("connection refused".to_owned()),
        };
        let eval_partial =
            evaluate_doctor_probes(vec![ok_client.clone(), down_host], Some(&manifest));
        assert!(!eval_partial.ok);
        assert_eq!(eval_partial.reachable_count, 1);
        assert_eq!(eval_partial.verified_count, 1);
        assert_eq!(eval_partial.expected_count, 2);

        // 7. All manifest endpoints reachable and identity-verified (matching endpoint AND run_id) succeeds.
        let ok_host = ProbeOutcome {
            endpoint: "/tmp/iso-host.sock".to_owned(),
            reachable: true,
            manifest_verified: None,
            session_status: None,
            bridge_info: Some(BridgeInfo {
                target: McpTarget::Host,
                version: "8.0.0".to_owned(),
                build_sha: None,
                run_id: Some("iso-run-42".to_owned()),
                session_id: None,
                capabilities: Vec::new(),
                effective_guard_config: None,
                endpoint: "/tmp/iso-host.sock".to_owned(),
            }),
            error: None,
        };
        let eval_ok = evaluate_doctor_probes(vec![ok_client, ok_host], Some(&manifest));
        assert!(eval_ok.ok);
        assert_eq!(eval_ok.verified_count, 2);
        assert_eq!(eval_ok.expected_count, 2);
    }

    // Unix domain socket test verifying ordinary IPC connect and reconnect enforce manifest bridge_info + run_id.
    #[cfg(unix)]
    #[tokio::test]
    async fn ordinary_ipc_connect_and_reconnect_verify_manifest_bridge_info() {
        use rubylight_native_api::mcp_ipc::{
            AgentState, DEFAULT_PANIC_HOTKEY, DisplayGeometry, McpTarget,
        };
        use std::collections::BTreeMap;
        use std::sync::Arc;
        use tokio::net::UnixListener;

        #[derive(Clone)]
        struct ServerBehavior {
            run_id: Option<String>,
            endpoint: String,
            drop_after_second_reply: bool,
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let sock_path = dir.path().join("iso-client.sock");
        let outside_sock = dir.path().join("outside.sock");
        let listener = UnixListener::bind(&sock_path).expect("bind unix socket");

        let behavior = Arc::new(tokio::sync::Mutex::new(ServerBehavior {
            run_id: None,
            endpoint: sock_path.to_string_lossy().into_owned(),
            drop_after_second_reply: false,
        }));
        let non_status_ops = Arc::new(AtomicU64::new(0));

        let srv_behavior = Arc::clone(&behavior);
        let srv_non_status = Arc::clone(&non_status_ops);
        let server_task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let beh = Arc::clone(&srv_behavior);
                let non_status = Arc::clone(&srv_non_status);
                tokio::spawn(async move {
                    let (read_half, mut write_half) = stream.into_split();
                    let mut reader = BufReader::new(read_half);
                    let mut line = String::new();
                    let mut replies = 0u32;
                    loop {
                        line.clear();
                        match reader.read_line(&mut line).await {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                        let req: McpIpcRequest = serde_json::from_str(line.trim()).expect("req");
                        let snap = beh.lock().await.clone();
                        let val = match req.op {
                            McpOp::SessionStatus => {
                                let status = SessionStatusResult {
                                    target: McpTarget::Nightjar,
                                    streaming: false,
                                    mode: "work".to_owned(),
                                    active_app: None,
                                    geometry: DisplayGeometry {
                                        stream_width: 64,
                                        stream_height: 36,
                                        logical_width: 64,
                                        logical_height: 36,
                                        dpi_scale: 1.0,
                                        display_id: None,
                                        spectator_isolated: false,
                                    },
                                    agent_state: AgentState::Idle,
                                    human_override_active: false,
                                    cooldown_remaining_ms: 0,
                                    takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
                                    held_keys: 0,
                                    held_buttons: 0,
                                    audit_count: 0,
                                };
                                let mut v = serde_json::to_value(McpIpcResponse::ok(
                                    req.id,
                                    McpResult::SessionStatus(status),
                                ))
                                .unwrap();
                                v["result"]["bridge_info"] = serde_json::json!({
                                    "target": "nightjar",
                                    "version": "8.0.0",
                                    "run_id": snap.run_id,
                                    "capabilities": ["session_status"],
                                    "endpoint": snap.endpoint,
                                });
                                v
                            }
                            _ => {
                                non_status.fetch_add(1, Ordering::SeqCst);
                                serde_json::to_value(McpIpcResponse::ok(
                                    req.id,
                                    McpResult::Clipboard {
                                        text: "ok".to_owned(),
                                    },
                                ))
                                .unwrap()
                            }
                        };
                        let mut bytes = serde_json::to_vec(&val).unwrap();
                        bytes.push(b'\n');
                        if write_half.write_all(&bytes).await.is_err() {
                            break;
                        }
                        let _ = write_half.flush().await;
                        replies += 1;
                        if snap.drop_after_second_reply && replies >= 2 {
                            break;
                        }
                    }
                });
            }
        });

        let mut ports = BTreeMap::new();
        ports.insert("http".to_owned(), 48523);
        let manifest = RunManifest {
            run_id: Some("expected-run-99".to_owned()),
            isolated: Some(true),
            profile_dir: Some(dir.path().join("profile")),
            client_pipe: Some(sock_path.clone()),
            ports,
            ..RunManifest::default()
        };

        // 1. Explicit --socket outside --manifest fails closed immediately.
        let outside_client = McpIpcClient::new_with_manifest(
            IpcTargetMode::Nightjar,
            Some(outside_sock),
            Some(&manifest),
        );
        let err_out = outside_client
            .call(McpProfile::ComputerUse, McpOp::SessionStatus)
            .await
            .expect_err("outside --socket must be rejected");
        assert!(err_out.to_string().contains("outside --manifest"));

        // 2. Bridge omitting run_id is rejected on ordinary connect before tool op runs.
        let client =
            McpIpcClient::new_with_manifest(IpcTargetMode::Nightjar, None, Some(&manifest));
        let err_missing_run = client
            .call(McpProfile::ComputerUse, McpOp::ClipboardGet)
            .await
            .expect_err("missing run_id must fail closed on ordinary IPC connect");
        assert!(
            err_missing_run.to_string().contains("omitted run_id"),
            "unexpected error: {err_missing_run}"
        );
        assert!(client.connected_endpoint().await.is_none());
        assert_eq!(
            non_status_ops.load(Ordering::SeqCst),
            0,
            "tool operation must never reach unverified bridge"
        );

        // 3. Bridge reporting matching run_id succeeds and drops after replying so next call reconnects.
        {
            let mut b = behavior.lock().await;
            b.run_id = Some("expected-run-99".to_owned());
            b.drop_after_second_reply = true;
        }
        let ok_res = client
            .call(McpProfile::ComputerUse, McpOp::ClipboardGet)
            .await
            .expect("matching bridge_info must allow ordinary tool call");
        assert!(matches!(ok_res, McpResult::Clipboard { .. }));
        assert_eq!(non_status_ops.load(Ordering::SeqCst), 1);

        // Wait briefly for server to drop the socket, then switch bridge to a mismatched run_id.
        tokio::time::sleep(Duration::from_millis(50)).await;
        {
            let mut b = behavior.lock().await;
            b.run_id = Some("hijacked-run".to_owned());
            b.drop_after_second_reply = false;
        }

        // First call observes broken pipe / EOF and clears the cached connection.
        let _ = client
            .call(McpProfile::ComputerUse, McpOp::ClipboardGet)
            .await
            .expect_err("dropped connection must error and clear cached conn");
        assert!(client.retired_captures() > 0);
        assert!(client.connected_endpoint().await.is_none());

        // Reconnect MUST re-verify bridge_info and fail closed on the mismatched run_id!
        let err_reconnect = client
            .call(McpProfile::ComputerUse, McpOp::ClipboardGet)
            .await
            .expect_err("reconnect must fail closed on mismatched run_id");
        assert!(
            err_reconnect
                .to_string()
                .contains("does not match manifest run_id"),
            "unexpected reconnect error: {err_reconnect}"
        );
        assert!(client.connected_endpoint().await.is_none());
        assert_eq!(
            non_status_ops.load(Ordering::SeqCst),
            1,
            "tool operation must never reach bridge after failed reconnect verification"
        );

        server_task.abort();
    }

    #[test]
    fn endpoint_comparison_does_not_trim_whitespace_on_override_or_bridge_info() {
        let manifest = RunManifest {
            run_id: Some("iso-run-ws".to_owned()),
            isolated: Some(true),
            client_pipe: Some(PathBuf::from("/tmp/iso-client.sock")),
            host_pipe: Some(PathBuf::from("/tmp/iso-host.sock")),
            ..RunManifest::default()
        };

        // Whitespace-padded override must NOT match the manifest endpoint.
        let padded = PathBuf::from(" /tmp/iso-client.sock ");
        assert!(
            validate_socket_override(IpcTargetMode::Nightjar, Some(&padded), Some(&manifest))
                .is_err()
        );
        assert!(
            resolve_candidates(IpcTargetMode::Nightjar, Some(padded), Some(&manifest)).is_empty()
        );

        let trailing_space = PathBuf::from("/tmp/iso-client.sock ");
        assert!(
            validate_socket_override(
                IpcTargetMode::Nightjar,
                Some(&trailing_space),
                Some(&manifest)
            )
            .is_err()
        );
        assert!(
            resolve_candidates(
                IpcTargetMode::Nightjar,
                Some(trailing_space),
                Some(&manifest)
            )
            .is_empty()
        );

        // Exact manifest endpoint matches cleanly and returns the manifest's exact path.
        let exact = PathBuf::from("/tmp/iso-client.sock");
        assert!(
            validate_socket_override(IpcTargetMode::Nightjar, Some(&exact), Some(&manifest))
                .is_ok()
        );
        assert_eq!(
            resolve_candidates(
                IpcTargetMode::Nightjar,
                Some(exact.clone()),
                Some(&manifest)
            ),
            vec![exact]
        );

        // Whitespace-padded bridge_info.endpoint must fail closed too.
        let bad_info = BridgeInfo {
            target: rubylight_native_api::mcp_ipc::McpTarget::Nightjar,
            version: "8.0.0".to_owned(),
            build_sha: None,
            run_id: Some("iso-run-ws".to_owned()),
            session_id: None,
            capabilities: Vec::new(),
            effective_guard_config: None,
            endpoint: "/tmp/iso-client.sock ".to_owned(),
        };
        assert!(
            verify_bridge_info_against_manifest("/tmp/iso-client.sock", Some(&bad_info), &manifest)
                .is_err()
        );
    }
}
