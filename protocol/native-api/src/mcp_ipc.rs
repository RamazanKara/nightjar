//! Shared localhost MCP IPC wire protocol types.
//!
//! Defines the versioned, serde-serializable request/response envelope, display
//! geometry mapping, safety HUD snapshots, and Profile A (`computer-use`) /
//! Profile B (`dev`) operation enums shared across `rubylight-mcp`, Nightjar
//! Desktop, Nightjar Desktop UI, and Rubylight Host.
//!
//! This module depends only on `serde` (matching the rest of
//! `rubylight-native-api`); it never pulls in `rmcp` or transport crates.

pub mod assist;
pub mod clock;
pub mod guard;
#[cfg(feature = "assistant-setup")]
pub mod setup;

use std::fmt;

use serde::{Deserialize, Serialize};

pub use assist::{AssistCall, AssistToken};
pub use guard::{
    APPROVAL_REQUEST_TIMEOUT_MS, AgentGuard, AgentGuardConfig, HUD_AUDIT_TAIL_LEN, HeldRelease,
    MAX_AUDIT_ENTRIES, MAX_MAX_ACTIONS_PER_SEC, MIN_MAX_ACTIONS_PER_SEC,
};

/// Current localhost MCP IPC wire protocol version.
pub const IPC_PROTOCOL_VERSION: u32 = 1;
/// Hard upper bound on a serialized IPC request frame (64 KiB).
pub const MAX_IPC_REQUEST_BYTES: usize = 64 * 1024;
/// Hard upper bound on a serialized IPC response frame (16 MiB).
pub const MAX_IPC_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// Default deadline in milliseconds for control, input, clipboard, and diagnostic commands.
pub const DEFAULT_CONTROL_DEADLINE_MS: u64 = 2_000;
/// Default deadline in milliseconds for screen capture commands.
pub const DEFAULT_CAPTURE_DEADLINE_MS: u64 = 5_000;
/// Default global panic kill-switch hotkey chord.
pub const DEFAULT_PANIC_HOTKEY: &str = "Ctrl+Alt+Esc";

/// Sanitizes a Windows pipe scope token (e.g., SID or username) so it is safe
/// as a named-pipe suffix. Returns `None` if no valid ASCII characters remain.
pub fn sanitize_windows_pipe_scope(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(trimmed.len().min(96));
    let mut prev_dash = false;
    for ch in trimmed.chars() {
        if out.len() >= 96 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '.' {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { None } else { Some(out) }
}

/// Builds the canonical Windows named-pipe path for an MCP bridge endpoint.
///
/// Format: `\\.\pipe\rubylight-mcp-<kind>` (unscoped) or
/// `\\.\pipe\rubylight-mcp-<kind>-<scope>` (scoped to the current user).
pub fn windows_pipe_name(kind: &str, scope: Option<&str>) -> String {
    let clean_kind = sanitize_windows_pipe_scope(kind)
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "host".to_owned());
    match scope.and_then(sanitize_windows_pipe_scope) {
        Some(clean_scope) => format!(r"\\.\pipe\rubylight-mcp-{clean_kind}-{clean_scope}"),
        None => format!(r"\\.\pipe\rubylight-mcp-{clean_kind}"),
    }
}

/// Returns a sanitized per-user Windows named-pipe scope derived from the
/// current account environment, matching across `rubylight-mcp`, Desktop, and Host.
// Windows account scoping via environment variables (no extra crate deps).
#[cfg(windows)]
pub fn current_windows_pipe_scope() -> Option<String> {
    for key in ["RUBYLIGHT_MCP_PIPE_SCOPE", "USERNAME", "USER"] {
        if let Ok(val) = std::env::var(key)
            && let Some(scope) = sanitize_windows_pipe_scope(&val)
        {
            return Some(scope);
        }
    }
    None
}

/// Non-Windows platforms use Unix domain sockets rather than named pipes.
// Non-Windows fallback returning None for Windows pipe scoping.
#[cfg(not(windows))]
pub fn current_windows_pipe_scope() -> Option<String> {
    None
}

/// Returns the sanitized Windows `COMPUTERNAME` scope used by the Rubylight
/// Host Windows service (`ApolloService` running as `LocalSystem`, where
/// `USERNAME` is `<COMPUTERNAME>$`).
// Windows machine scoping via environment variable (no extra crate deps).
#[cfg(windows)]
pub fn current_windows_computer_pipe_scope() -> Option<String> {
    std::env::var("COMPUTERNAME")
        .ok()
        .and_then(|val| sanitize_windows_pipe_scope(&val))
}

/// Non-Windows fallback returning `None` for Windows computer pipe scoping.
#[cfg(not(windows))]
pub fn current_windows_computer_pipe_scope() -> Option<String> {
    None
}

/// Returns the canonical default IPC endpoint for Nightjar Desktop.
pub fn default_desktop_endpoint() -> String {
    #[cfg(windows)]
    {
        windows_pipe_name("desktop", current_windows_pipe_scope().as_deref())
    }
    #[cfg(not(windows))]
    {
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
            && !runtime.is_empty()
        {
            return std::path::PathBuf::from(runtime)
                .join("nightjar-mcp")
                .join("mcp.sock")
                .to_string_lossy()
                .into_owned();
        }
        std::env::temp_dir()
            .join("nightjar-mcp")
            .join("mcp.sock")
            .to_string_lossy()
            .into_owned()
    }
}

/// Returns the canonical default IPC endpoint for Rubylight Host.
pub fn default_host_endpoint() -> String {
    #[cfg(windows)]
    {
        windows_pipe_name("host", current_windows_pipe_scope().as_deref())
    }
    #[cfg(not(windows))]
    {
        if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
            && !runtime.is_empty()
        {
            return std::path::PathBuf::from(runtime)
                .join("rubylight")
                .join("mcp.sock")
                .to_string_lossy()
                .into_owned();
        }
        std::env::temp_dir()
            .join("rubylight-mcp")
            .join("mcp.sock")
            .to_string_lossy()
            .into_owned()
    }
}

/// Formats a redacted audit summary for clipboard operations so secret values
/// are never persisted in the audit ring buffer or HUD snapshots.
pub fn redact_clipboard_summary(byte_len: usize) -> String {
    format!("<redacted {byte_len} bytes>")
}

/// Which MCP server profile issued the IPC request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpProfile {
    /// Profile A: human-supervised computer use (screen capture, input, clipboard).
    ComputerUse,
    /// Profile B: developer diagnostics, telemetry, logs, config, and fault injection.
    Dev,
    /// AI troubleshooting ([`assist`]): stream measurements and proposed settings.
    Troubleshoot,
}

/// Which endpoint owns the active streaming session or diagnostic surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpTarget {
    Nightjar,
    Host,
}

/// Structured error codes returned across the MCP IPC boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpErrorCode {
    Disabled,
    AwaitingApproval,
    Preempted,
    KillSwitch,
    RateLimited,
    NoSession,
    Busy,
    Invalid,
    Unsupported,
    Internal,
}

/// Error payload inside [`McpIpcResponse`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpIpcError {
    pub code: McpErrorCode,
    pub message: String,
}

impl McpIpcError {
    pub fn new(code: McpErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl fmt::Display for McpIpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}

impl std::error::Error for McpIpcError {}

/// Request envelope sent over localhost MCP IPC.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpIpcRequest {
    pub id: u64,
    pub version: u32,
    pub profile: McpProfile,
    pub op: McpOp,
}

/// Additive deadline-aware envelope wrapping [`McpIpcRequest`] so bridges can
/// reject stale or expired commands before execution.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpEnvelope {
    pub request: McpIpcRequest,
    /// Optional deadline budget in milliseconds relative to `sent_at_ms`.
    /// Defaults to [`DEFAULT_CONTROL_DEADLINE_MS`] for control actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_ms: Option<u64>,
    /// Optional sender monotonic/epoch timestamp in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_at_ms: Option<u64>,
}

impl McpEnvelope {
    /// Returns the default deadline budget in milliseconds for `op`.
    pub fn default_deadline_ms(op: &McpOp) -> u64 {
        match op {
            McpOp::ScreenCapture { .. } => DEFAULT_CAPTURE_DEADLINE_MS,
            _ => DEFAULT_CONTROL_DEADLINE_MS,
        }
    }

    /// Constructs a new deadline-aware envelope with sensible defaults.
    pub fn new(request: McpIpcRequest, sent_at_ms: u64, deadline_ms: Option<u64>) -> Self {
        let budget = deadline_ms.unwrap_or_else(|| Self::default_deadline_ms(&request.op));
        Self {
            request,
            deadline_ms: Some(budget),
            sent_at_ms: Some(sent_at_ms),
        }
    }

    /// Returns remaining milliseconds before expiry at `now_ms`, if a deadline is set.
    pub fn remaining_ms(&self, now_ms: u64) -> Option<u64> {
        let sent = self.sent_at_ms?;
        let budget = self.deadline_ms?;
        let expires_at = sent.saturating_add(budget);
        Some(expires_at.saturating_sub(now_ms))
    }

    /// Returns `true` when the envelope has exceeded its deadline at `now_ms`.
    pub fn is_expired(&self, now_ms: u64) -> bool {
        matches!(self.remaining_ms(now_ms), Some(0))
    }
}

/// Bridge identity and capability metadata surfaced by `--doctor` and bridges.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BridgeInfo {
    pub target: McpTarget,
    #[serde(default)]
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_guard_config: Option<AgentGuardConfig>,
    #[serde(default)]
    pub endpoint: String,
}

impl BridgeInfo {
    /// The helper needs evidence of mandatory supervision, not the owner's
    /// settings. Only an isolated run needs an endpoint for its manifest check.
    pub fn for_control_owner(mut self, owns_control: bool) -> Self {
        if self
            .effective_guard_config
            .as_ref()
            .is_some_and(|cfg| cfg.require_session_approval)
        {
            self.capabilities.push("approval_required".to_owned());
        }
        if !owns_control {
            self.session_id = None;
            self.effective_guard_config = None;
            self.build_sha = None;
            if self.run_id.is_none() {
                self.endpoint.clear();
            }
        }
        self
    }
}

/// Bounded screen-capture request descriptor shared by server and bridges.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<CaptureCrop>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<CaptureFormat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<u8>,
    #[serde(default)]
    pub raw_rgba: bool,
    #[serde(default)]
    pub prefer_compressed: bool,
}

/// Extended bounded screen-capture response descriptor carrying optional
/// compressed format metadata, frame sequence number, and capture timestamp.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptureResponse {
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rgba_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoded_format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoded_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<CaptureFormat>,
    pub geometry: DisplayGeometry,
    #[serde(default)]
    pub frame_seq: u64,
    #[serde(default)]
    pub timestamp_ms: u64,
    #[serde(default)]
    pub frame_hash: u64,
}

impl From<FrameCaptureResult> for CaptureResponse {
    fn from(value: FrameCaptureResult) -> Self {
        let encoded_format = value.format.map(|f| match f {
            CaptureFormat::Webp => "webp".to_owned(),
            CaptureFormat::Jpeg => "jpeg".to_owned(),
            CaptureFormat::Png => "png".to_owned(),
        });
        Self {
            width: value.width,
            height: value.height,
            rgba_base64: value.rgba_base64,
            encoded_format,
            encoded_base64: value.encoded_base64,
            format: value.format,
            geometry: value.geometry,
            frame_seq: value.seq,
            timestamp_ms: 0,
            frame_hash: value.frame_hash,
        }
    }
}

impl From<CaptureResponse> for FrameCaptureResult {
    fn from(value: CaptureResponse) -> Self {
        Self {
            width: value.width,
            height: value.height,
            rgba_base64: value.rgba_base64,
            encoded_base64: value.encoded_base64,
            format: value.format,
            geometry: value.geometry,
            seq: value.frame_seq,
            frame_hash: value.frame_hash,
        }
    }
}

/// Standard, padded Base64 for the host and desktop capture payloads. Write
/// complete groups as four ASCII bytes, handling padding only in the tail.
pub fn encode_capture_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(input.len().div_ceil(3) * 4);
    let (groups, tail) = input.as_chunks::<3>();
    for &[a, b, c] in groups {
        out.extend_from_slice(&[
            TABLE[(a >> 2) as usize],
            TABLE[(((a & 3) << 4) | (b >> 4)) as usize],
            TABLE[(((b & 15) << 2) | (c >> 6)) as usize],
            TABLE[(c & 63) as usize],
        ]);
    }
    if let Some(&a) = tail.first() {
        let b = tail.get(1).copied().unwrap_or(0);
        out.extend_from_slice(&[
            TABLE[(a >> 2) as usize],
            TABLE[(((a & 3) << 4) | (b >> 4)) as usize],
            if tail.len() == 2 {
                TABLE[((b & 15) << 2) as usize]
            } else {
                b'='
            },
            b'=',
        ]);
    }
    String::from_utf8(out).expect("the Base64 alphabet is ASCII")
}

/// Crops and aspect-preservingly downscales an RGBA8 pixel buffer BEFORE
/// base64 encoding so 1440p/4K captures stay safely within
/// [`MAX_IPC_RESPONSE_BYTES`].
pub fn crop_and_scale_rgba(
    rgba: &[u8],
    src_w: u32,
    src_h: u32,
    crop: Option<CaptureCrop>,
    max_width: Option<u32>,
    max_height: Option<u32>,
) -> Result<(Vec<u8>, u32, u32), &'static str> {
    if src_w == 0 || src_h == 0 {
        return Err("source dimensions must be nonzero");
    }
    let expected_len = (src_w as usize)
        .checked_mul(src_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or("source dimensions overflow RGBA buffer size")?;
    if rgba.len() != expected_len {
        return Err("RGBA buffer length does not match source dimensions");
    }

    let (cx, cy, cw, ch) = match crop {
        Some(rect) => {
            if rect.width == 0 || rect.height == 0 {
                return Err("crop width and height must be nonzero");
            }
            let end_x = rect
                .x
                .checked_add(rect.width)
                .ok_or("crop x + width overflow")?;
            let end_y = rect
                .y
                .checked_add(rect.height)
                .ok_or("crop y + height overflow")?;
            if end_x > src_w || end_y > src_h {
                return Err("crop rectangle exceeds source frame bounds");
            }
            (rect.x, rect.y, rect.width, rect.height)
        }
        None => (0, 0, src_w, src_h),
    };

    let mut scale = 1.0_f64;
    if let Some(mw) = max_width {
        if mw == 0 {
            return Err("max_width must be nonzero");
        }
        if cw > mw {
            scale = scale.min(f64::from(mw) / f64::from(cw));
        }
    }
    if let Some(mh) = max_height {
        if mh == 0 {
            return Err("max_height must be nonzero");
        }
        if ch > mh {
            scale = scale.min(f64::from(mh) / f64::from(ch));
        }
    }

    let mut dst_w = if scale < 1.0 {
        (f64::from(cw) * scale).round().max(1.0) as u32
    } else {
        cw
    };
    let mut dst_h = if scale < 1.0 {
        (f64::from(ch) * scale).round().max(1.0) as u32
    } else {
        ch
    };
    if let Some(mw) = max_width {
        dst_w = dst_w.min(mw);
    }
    if let Some(mh) = max_height {
        dst_h = dst_h.min(mh);
    }

    let dst_len = (dst_w as usize)
        .checked_mul(dst_h as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or("destination dimensions overflow RGBA buffer size")?;

    if dst_w == cw && dst_h == ch {
        if cx == 0 && cy == 0 && cw == src_w && ch == src_h {
            return Ok((rgba.to_vec(), dst_w, dst_h));
        }
        let src_stride = (src_w as usize) * 4;
        let mut out = Vec::with_capacity(dst_len);
        let row_bytes = (cw as usize) * 4;
        let x_off = (cx as usize) * 4;
        for row in 0..ch {
            let start = ((cy + row) as usize) * src_stride + x_off;
            out.extend_from_slice(&rgba[start..start + row_bytes]);
        }
        return Ok((out, dst_w, dst_h));
    }

    // Nearest-center sampling over the cropped region (precomputed X indices, direct writes).
    let src_stride = (src_w as usize) * 4;
    let dst_row_bytes = (dst_w as usize) * 4;
    let cw_u64 = u64::from(cw);
    let ch_u64 = u64::from(ch);
    let dst_w_u64 = u64::from(dst_w);
    let dst_h_u64 = u64::from(dst_h);
    let src_x: Vec<u32> = (0..dst_w)
        .map(|dx| cx + ((u64::from(dx) * cw_u64) / dst_w_u64).min(cw_u64 - 1) as u32)
        .collect();
    let mut out = vec![0u8; dst_len];
    for (dy, dst_row) in out.chunks_exact_mut(dst_row_bytes).enumerate() {
        let sy = cy + ((dy as u64 * ch_u64) / dst_h_u64).min(ch_u64 - 1) as u32;
        let src_start = (sy as usize) * src_stride;
        let src_row = rgba[src_start..src_start + src_stride].as_chunks::<4>().0;
        for (dst_px, &sx) in dst_row.as_chunks_mut::<4>().0.iter_mut().zip(&src_x) {
            *dst_px = src_row[sx as usize];
        }
    }

    Ok((out, dst_w, dst_h))
}

/// Response envelope returned over localhost MCP IPC.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct McpIpcResponse {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<McpResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<McpIpcError>,
}

impl McpIpcResponse {
    /// Constructs a successful response carrying `result`.
    pub fn ok(id: u64, result: McpResult) -> Self {
        Self {
            id,
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    /// Constructs a failed response carrying a structured error code and message.
    pub fn err(id: u64, code: McpErrorCode, message: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(McpIpcError::new(code, message)),
        }
    }
}

/// Logical-to-physical display geometry used to map agent pointer coordinates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayGeometry {
    pub stream_width: u32,
    pub stream_height: u32,
    pub logical_width: u32,
    pub logical_height: u32,
    pub dpi_scale: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_id: Option<String>,
    pub spectator_isolated: bool,
}

impl DisplayGeometry {
    /// Maps logical coordinates `(0..logical_width, 0..logical_height)` into
    /// physical stream pixels `(0..stream_width, 0..stream_height)`.
    ///
    /// Rejects zero dimensions, NaN/infinity, negative coordinates, and
    /// coordinates outside the logical display bounds.
    pub fn logical_to_stream(&self, x: f64, y: f64) -> Result<(u32, u32), &'static str> {
        if self.stream_width == 0 || self.stream_height == 0 {
            return Err("stream dimensions must be nonzero");
        }
        if self.logical_width == 0 || self.logical_height == 0 {
            return Err("logical dimensions must be nonzero");
        }
        if !x.is_finite() || !y.is_finite() {
            return Err("coordinates must be finite");
        }
        if x < 0.0 || y < 0.0 {
            return Err("coordinates must be non-negative");
        }
        if x >= f64::from(self.logical_width) || y >= f64::from(self.logical_height) {
            return Err("coordinates out of logical display bounds");
        }

        let scale_x = f64::from(self.stream_width) / f64::from(self.logical_width);
        let scale_y = f64::from(self.stream_height) / f64::from(self.logical_height);
        let max_px_x = f64::from(self.stream_width - 1);
        let max_px_y = f64::from(self.stream_height - 1);

        let px_x = (x * scale_x).round();
        let px_y = (y * scale_y).round();
        if !px_x.is_finite() || !px_y.is_finite() {
            return Err("scaled coordinates overflowed");
        }

        let clamped_x = px_x.clamp(0.0, max_px_x) as u32;
        let clamped_y = px_y.clamp(0.0, max_px_y) as u32;
        Ok((clamped_x, clamped_y))
    }
}

/// Image encoding format for captured frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureFormat {
    Webp,
    Jpeg,
    Png,
}

/// Optional sub-rectangle crop in stream pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CaptureCrop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Pointer button identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

/// Mouse operation kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseActionKind {
    Move,
    Click,
    DoubleClick,
    RightClick,
    Down,
    Up,
    Drag,
    Scroll,
}

/// Mouse action request payload.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MouseActionReq {
    pub kind: MouseActionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub button: Option<MouseButton>,
    #[serde(default)]
    pub scroll_x: i32,
    #[serde(default)]
    pub scroll_y: i32,
}

/// Control-lease and safety lifecycle commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentControlAction {
    RequestControl,
    ReleaseControl,
    SelectSpectatorDisplay,
    PauseForHuman,
    ApproveSession,
    DenySession,
    ResetKillSwitch,
    Status,
    AuditTail,
}

/// Current state of the agent safety state machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentState {
    Disabled,
    Idle,
    AwaitingApproval,
    Active,
    HumanPaused,
    Killed,
}

/// Recorded outcome of an agent action in the audit ring buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentActionOutcome {
    Allowed,
    Denied,
    Preempted,
    RateLimited,
    Error,
}

/// One redacted audit entry in the bounded ring buffer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentActionEntry {
    pub timestamp_ms: u64,
    pub tool: String,
    pub summary: String,
    pub outcome: AgentActionOutcome,
}

/// Lightweight status snapshot consumed by Nightjar `stream_hud`, `WorkToolbar`,
/// and the Web Console.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentHudSnapshot {
    pub enabled: bool,
    pub active: bool,
    pub paused: bool,
    pub state: AgentState,
    pub takeover_hotkey: String,
    pub cooldown_remaining_ms: u64,
    pub recent_actions: Vec<AgentActionEntry>,
}

/// Result payload for [`McpOp::SessionStatus`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionStatusResult {
    pub target: McpTarget,
    pub streaming: bool,
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_app: Option<String>,
    pub geometry: DisplayGeometry,
    pub agent_state: AgentState,
    pub human_override_active: bool,
    pub cooldown_remaining_ms: u64,
    pub takeover_hotkey: String,
    pub held_keys: usize,
    pub held_buttons: usize,
    pub audit_count: usize,
}

impl SessionStatusResult {
    /// A connected assistant gets only request state until it owns control.
    /// Keep the shape readable by earlier helpers without disclosing any screen.
    pub fn before_control(target: McpTarget, agent_state: AgentState) -> Self {
        Self {
            target,
            streaming: false,
            mode: String::new(),
            active_app: None,
            geometry: DisplayGeometry {
                stream_width: 0,
                stream_height: 0,
                logical_width: 0,
                logical_height: 0,
                dpi_scale: 1.0,
                display_id: None,
                spectator_isolated: false,
            },
            agent_state,
            human_override_active: agent_state == AgentState::HumanPaused,
            cooldown_remaining_ms: 0,
            takeover_hotkey: String::new(),
            held_keys: 0,
            held_buttons: 0,
            audit_count: 0,
        }
    }
}

/// Result payload for [`McpOp::ScreenCapture`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FrameCaptureResult {
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rgba_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoded_base64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<CaptureFormat>,
    pub geometry: DisplayGeometry,
    pub seq: u64,
    pub frame_hash: u64,
}

/// Result payload for [`McpOp::DevTelemetry`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub frames: u64,
    pub packets: u64,
    pub bytes: u64,
    pub idr_requests: u64,
    pub frames_lost_on_send: u64,
    pub frames_replaced: u64,
    pub fps: f64,
    pub capture_ms: f64,
    pub encode_ms: f64,
    pub network_ms: f64,
    pub decode_ms: f64,
    pub present_ms: f64,
    pub pacing_variance_ms: f64,
    pub jitter_buffer_ms: f64,
    pub packet_loss_pct: f64,
    pub bitrate_kbps: u32,
    pub codec: String,
    pub chroma_444: bool,
    pub hdr: bool,
    pub mcp_idle_overhead_us: u64,
}

/// One log record returned by [`McpOp::DevLogs`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DevLogEntry {
    pub timestamp_ms: u64,
    pub level: String,
    pub target: String,
    pub message: String,
}

/// Developer configuration operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevConfigAction {
    Get,
    Diff,
    Patch,
    SwitchProfile,
    VerifyMigration,
}

/// Synthetic fault kind for [`McpOp::DevFaultInject`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevFaultKind {
    IdrRequest,
    PacketLossPct,
    JitterMs,
    BandwidthCapKbps,
    DisconnectReconnect,
    ClearAll,
}

/// Health report returned by [`McpOp::DevWatchdogs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WatchdogReport {
    pub virtual_display_active: bool,
    pub virtual_display_orphaned: bool,
    pub audio_route_active: bool,
    pub audio_restored_cleanly: bool,
    pub held_keys_count: usize,
    pub held_buttons_count: usize,
    pub agent_watchdog_ok: bool,
}

/// Operation payload inside [`McpIpcRequest`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum McpOp {
    // Profile A: Computer use
    SessionStatus,
    ScreenCapture {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crop: Option<CaptureCrop>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_width: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_height: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<CaptureFormat>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quality: Option<u8>,
        #[serde(default)]
        raw_rgba: bool,
    },
    MouseAction(MouseActionReq),
    KeyboardType {
        text: String,
    },
    KeyboardHotkey {
        keys: Vec<String>,
    },
    ClipboardGet,
    ClipboardSet {
        text: String,
    },
    AgentControl {
        action: AgentControlAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },

    // Profile B: Dev diagnostics
    DevTelemetry,
    DevLogs {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        level: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<usize>,
    },
    DevConfig {
        action: DevConfigAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value_json: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<String>,
    },
    DevFaultInject {
        kind: DevFaultKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    DevWatchdogs,

    // AI troubleshooting: consent of its own, no screen, input or clipboard
    Assist {
        token: AssistToken,
        call: AssistCall,
    },
}

impl McpOp {
    /// Minimum profile authorized to invoke this operation.
    pub fn required_profile(&self) -> McpProfile {
        match self {
            Self::SessionStatus
            | Self::ScreenCapture { .. }
            | Self::MouseAction(_)
            | Self::KeyboardType { .. }
            | Self::KeyboardHotkey { .. }
            | Self::ClipboardGet
            | Self::ClipboardSet { .. }
            | Self::AgentControl { .. } => McpProfile::ComputerUse,
            Self::DevTelemetry
            | Self::DevLogs { .. }
            | Self::DevConfig { .. }
            | Self::DevFaultInject { .. }
            | Self::DevWatchdogs => McpProfile::Dev,
            Self::Assist { .. } => McpProfile::Troubleshoot,
        }
    }

    /// Stable snake_case tool identifier for audit logging.
    pub fn tool_name(&self) -> &'static str {
        match self {
            Self::SessionStatus => "session_status",
            Self::ScreenCapture { .. } => "screen_capture",
            Self::MouseAction(_) => "mouse_action",
            Self::KeyboardType { .. } => "keyboard_type",
            Self::KeyboardHotkey { .. } => "keyboard_hotkey",
            Self::ClipboardGet => "clipboard_get",
            Self::ClipboardSet { .. } => "clipboard_set",
            Self::AgentControl { .. } => "agent_control",
            Self::DevTelemetry => "dev_telemetry",
            Self::DevLogs { .. } => "dev_logs",
            Self::DevConfig { .. } => "dev_config",
            Self::DevFaultInject { .. } => "dev_fault_inject",
            Self::DevWatchdogs => "dev_watchdogs",
            Self::Assist { call, .. } => call.name(),
        }
    }
}

/// Operation result payload inside [`McpIpcResponse`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum McpResult {
    SessionStatus(SessionStatusResult),
    ScreenCapture(FrameCaptureResult),
    Ack {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Clipboard {
        text: String,
    },
    AgentControl {
        state: AgentState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hud: Option<AgentHudSnapshot>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audit: Option<Vec<AgentActionEntry>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spectator_display_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    DevTelemetry(TelemetrySnapshot),
    DevLogs {
        entries: Vec<DevLogEntry>,
    },
    DevConfig {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        json: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        applied: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    DevFaultInject {
        applied: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    DevWatchdogs(WatchdogReport),
    /// The answer to an [`McpOp::Assist`], a JSON object as text.
    Assist {
        json: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_geometry(
        stream_w: u32,
        stream_h: u32,
        logical_w: u32,
        logical_h: u32,
        dpi: f32,
    ) -> DisplayGeometry {
        DisplayGeometry {
            stream_width: stream_w,
            stream_height: stream_h,
            logical_width: logical_w,
            logical_height: logical_h,
            dpi_scale: dpi,
            display_id: Some("spectator-1".to_owned()),
            spectator_isolated: true,
        }
    }

    #[test]
    fn logical_to_stream_identity_and_hidpi() {
        let g1x = sample_geometry(1920, 1080, 1920, 1080, 1.0);
        assert_eq!(g1x.logical_to_stream(0.0, 0.0), Ok((0, 0)));
        assert_eq!(g1x.logical_to_stream(960.0, 540.0), Ok((960, 540)));
        assert_eq!(g1x.logical_to_stream(1919.0, 1079.0), Ok((1919, 1079)));

        // HiDPI 1.5x: 1280x720 logical -> 1920x1080 physical stream
        let g15x = sample_geometry(1920, 1080, 1280, 720, 1.5);
        assert_eq!(g15x.logical_to_stream(0.0, 0.0), Ok((0, 0)));
        assert_eq!(g15x.logical_to_stream(100.0, 200.0), Ok((150, 300)));
        assert_eq!(g15x.logical_to_stream(640.0, 360.0), Ok((960, 540)));
        assert_eq!(g15x.logical_to_stream(1279.0, 719.0), Ok((1919, 1079)));

        // HiDPI 2.0x: 1920x1080 logical -> 3840x2160 physical stream
        let g2x = sample_geometry(3840, 2160, 1920, 1080, 2.0);
        assert_eq!(g2x.logical_to_stream(960.0, 540.0), Ok((1920, 1080)));
        assert_eq!(g2x.logical_to_stream(1919.0, 1079.0), Ok((3838, 2158)));
        assert_eq!(g2x.logical_to_stream(1919.9, 1079.9), Ok((3839, 2159)));
    }

    #[test]
    fn logical_to_stream_rejects_invalid_and_oob_inputs() {
        let g = sample_geometry(1920, 1080, 1280, 720, 1.5);
        assert!(g.logical_to_stream(f64::NAN, 10.0).is_err());
        assert!(g.logical_to_stream(10.0, f64::NAN).is_err());
        assert!(g.logical_to_stream(f64::INFINITY, 10.0).is_err());
        assert!(g.logical_to_stream(10.0, f64::NEG_INFINITY).is_err());
        assert!(g.logical_to_stream(-0.1, 0.0).is_err());
        assert!(g.logical_to_stream(0.0, -1.0).is_err());
        assert!(g.logical_to_stream(1280.0, 0.0).is_err());
        assert!(g.logical_to_stream(0.0, 720.0).is_err());
        assert!(g.logical_to_stream(9999.0, 9999.0).is_err());

        let zero_stream = sample_geometry(0, 1080, 1280, 720, 1.5);
        assert!(zero_stream.logical_to_stream(0.0, 0.0).is_err());
        let zero_logical = sample_geometry(1920, 1080, 0, 720, 1.5);
        assert!(zero_logical.logical_to_stream(0.0, 0.0).is_err());
    }

    #[test]
    fn request_and_response_json_round_trip_all_ops() {
        let ops = vec![
            McpOp::SessionStatus,
            McpOp::ScreenCapture {
                crop: Some(CaptureCrop {
                    x: 10,
                    y: 20,
                    width: 640,
                    height: 360,
                }),
                max_width: Some(1280),
                max_height: Some(720),
                format: Some(CaptureFormat::Webp),
                quality: Some(85),
                raw_rgba: false,
            },
            McpOp::MouseAction(MouseActionReq {
                kind: MouseActionKind::Drag,
                x: Some(10.5),
                y: Some(20.5),
                to_x: Some(200.0),
                to_y: Some(300.0),
                button: Some(MouseButton::Left),
                scroll_x: 0,
                scroll_y: -3,
            }),
            McpOp::KeyboardType {
                text: "hello".to_owned(),
            },
            McpOp::KeyboardHotkey {
                keys: vec!["Ctrl".to_owned(), "Shift".to_owned(), "P".to_owned()],
            },
            McpOp::ClipboardGet,
            McpOp::ClipboardSet {
                text: "secret".to_owned(),
            },
            McpOp::AgentControl {
                action: AgentControlAction::RequestControl,
                reason: Some("inspect UI".to_owned()),
                limit: Some(5),
            },
            McpOp::DevTelemetry,
            McpOp::DevLogs {
                level: Some("warn".to_owned()),
                target: Some("butterpollo_session".to_owned()),
                limit: Some(50),
            },
            McpOp::DevConfig {
                action: DevConfigAction::Patch,
                key: Some("fps".to_owned()),
                value_json: Some("120".to_owned()),
                profile: None,
            },
            McpOp::DevFaultInject {
                kind: DevFaultKind::PacketLossPct,
                value: Some(2.5),
                duration_ms: Some(3_000),
            },
            McpOp::DevWatchdogs,
        ];

        for (idx, op) in ops.into_iter().enumerate() {
            let req = McpIpcRequest {
                id: idx as u64 + 1,
                version: IPC_PROTOCOL_VERSION,
                profile: op.required_profile(),
                op,
            };
            let json = serde_json::to_string(&req).expect("serialize request");
            let decoded: McpIpcRequest = serde_json::from_str(&json).expect("deserialize request");
            assert_eq!(decoded, req);
        }

        let geom = sample_geometry(1920, 1080, 1280, 720, 1.5);
        let ok_responses = vec![
            McpIpcResponse::ok(
                1,
                McpResult::SessionStatus(SessionStatusResult {
                    target: McpTarget::Nightjar,
                    streaming: true,
                    mode: "work".to_owned(),
                    active_app: Some("Desktop".to_owned()),
                    geometry: geom.clone(),
                    agent_state: AgentState::Idle,
                    human_override_active: false,
                    cooldown_remaining_ms: 0,
                    takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
                    held_keys: 0,
                    held_buttons: 0,
                    audit_count: 2,
                }),
            ),
            McpIpcResponse::ok(
                2,
                McpResult::ScreenCapture(FrameCaptureResult {
                    width: 1280,
                    height: 720,
                    rgba_base64: None,
                    encoded_base64: Some("AAAA".to_owned()),
                    format: Some(CaptureFormat::Png),
                    geometry: geom,
                    seq: 42,
                    frame_hash: 0xdead_beef,
                }),
            ),
            McpIpcResponse::ok(3, McpResult::Ack { detail: None }),
            McpIpcResponse::ok(
                4,
                McpResult::Clipboard {
                    text: "copied".to_owned(),
                },
            ),
            McpIpcResponse::ok(
                5,
                McpResult::AgentControl {
                    state: AgentState::Active,
                    hud: Some(AgentHudSnapshot {
                        enabled: true,
                        active: true,
                        paused: false,
                        state: AgentState::Active,
                        takeover_hotkey: DEFAULT_PANIC_HOTKEY.to_owned(),
                        cooldown_remaining_ms: 0,
                        recent_actions: vec![AgentActionEntry {
                            timestamp_ms: 1000,
                            tool: "clipboard_set".to_owned(),
                            summary: redact_clipboard_summary(6),
                            outcome: AgentActionOutcome::Allowed,
                        }],
                    }),
                    audit: None,
                    spectator_display_id: Some("spectator-1".to_owned()),
                    detail: None,
                },
            ),
            McpIpcResponse::ok(
                6,
                McpResult::DevTelemetry(TelemetrySnapshot {
                    frames: 1000,
                    packets: 5000,
                    bytes: 4_000_000,
                    idr_requests: 3,
                    frames_lost_on_send: 0,
                    frames_replaced: 1,
                    fps: 120.0,
                    capture_ms: 1.2,
                    encode_ms: 2.1,
                    network_ms: 0.8,
                    decode_ms: 1.5,
                    present_ms: 0.6,
                    pacing_variance_ms: 0.2,
                    jitter_buffer_ms: 2.0,
                    packet_loss_pct: 0.0,
                    bitrate_kbps: 45_000,
                    codec: "hevc".to_owned(),
                    chroma_444: true,
                    hdr: false,
                    mcp_idle_overhead_us: 12,
                }),
            ),
            McpIpcResponse::ok(
                7,
                McpResult::DevLogs {
                    entries: vec![DevLogEntry {
                        timestamp_ms: 500,
                        level: "INFO".to_owned(),
                        target: "nightjar".to_owned(),
                        message: "connected".to_owned(),
                    }],
                },
            ),
            McpIpcResponse::ok(
                8,
                McpResult::DevConfig {
                    json: Some("{\"fps\":120}".to_owned()),
                    applied: Some(true),
                    detail: None,
                },
            ),
            McpIpcResponse::ok(
                9,
                McpResult::DevFaultInject {
                    applied: true,
                    detail: Some("injected".to_owned()),
                },
            ),
            McpIpcResponse::ok(
                10,
                McpResult::DevWatchdogs(WatchdogReport {
                    virtual_display_active: true,
                    virtual_display_orphaned: false,
                    audio_route_active: true,
                    audio_restored_cleanly: true,
                    held_keys_count: 0,
                    held_buttons_count: 0,
                    agent_watchdog_ok: true,
                }),
            ),
            McpIpcResponse::err(11, McpErrorCode::Preempted, "human took over"),
        ];

        for resp in ok_responses {
            let json = serde_json::to_string(&resp).expect("serialize response");
            let decoded: McpIpcResponse =
                serde_json::from_str(&json).expect("deserialize response");
            assert_eq!(decoded, resp);
        }
    }

    #[test]
    fn request_rejects_unknown_top_level_fields() {
        let bad = r#"{"id":1,"version":1,"profile":"computer_use","op":{"op":"session_status"},"extra":true}"#;
        assert!(serde_json::from_str::<McpIpcRequest>(bad).is_err());
    }

    #[test]
    fn canonical_windows_pipe_name_and_scope_sanitization() {
        assert_eq!(
            windows_pipe_name("desktop", None),
            r"\\.\pipe\rubylight-mcp-desktop"
        );
        assert_eq!(
            windows_pipe_name("host", Some("S-1-5-21-1000")),
            r"\\.\pipe\rubylight-mcp-host-S-1-5-21-1000"
        );
        assert_eq!(
            windows_pipe_name("desktop", Some("Alice Smith\\Work")),
            r"\\.\pipe\rubylight-mcp-desktop-Alice-Smith-Work"
        );
        assert_eq!(sanitize_windows_pipe_scope("   "), None);
        assert_eq!(sanitize_windows_pipe_scope("///"), None);
        assert!(!default_desktop_endpoint().is_empty());
        assert!(!default_host_endpoint().is_empty());
    }

    #[test]
    fn envelope_deadline_and_bridge_info_round_trip() {
        let req = McpIpcRequest {
            id: 7,
            version: IPC_PROTOCOL_VERSION,
            profile: McpProfile::ComputerUse,
            op: McpOp::SessionStatus,
        };
        let env = McpEnvelope::new(req, 1_000, None);
        assert_eq!(env.deadline_ms, Some(DEFAULT_CONTROL_DEADLINE_MS));
        assert!(!env.is_expired(2_999));
        assert_eq!(env.remaining_ms(2_500), Some(500));
        assert!(env.is_expired(3_000));
        assert!(env.is_expired(5_000));

        let json = serde_json::to_string(&env).expect("serialize envelope");
        let back: McpEnvelope = serde_json::from_str(&json).expect("deserialize envelope");
        assert_eq!(back, env);

        let info = BridgeInfo {
            target: McpTarget::Host,
            version: "8.0.0".to_owned(),
            build_sha: Some("abc1234".to_owned()),
            run_id: Some("run-42".to_owned()),
            session_id: Some("sess-1".to_owned()),
            capabilities: vec!["screen_capture".to_owned(), "compressed".to_owned()],
            effective_guard_config: Some(AgentGuardConfig::default()),
            endpoint: r"\\.\pipe\rubylight-mcp-host-dev".to_owned(),
        };
        let info_json = serde_json::to_string(&info).expect("serialize BridgeInfo");
        let info_back: BridgeInfo =
            serde_json::from_str(&info_json).expect("deserialize BridgeInfo");
        assert_eq!(info_back, info);
    }

    #[test]
    fn crop_and_scale_rgba_bounds_1440p_and_4k_under_ipc_limit() {
        // 2560x1440 RGBA (~14.7 MiB raw, ~19.7 MiB base64 -> exceeds 16 MiB IPC limit if unscaled).
        let w = 2560u32;
        let h = 1440u32;
        let mut src = vec![0u8; (w * h * 4) as usize];
        src[0] = 255;
        src[3] = 255;

        let (scaled, sw, sh) = crop_and_scale_rgba(
            &src,
            w,
            h,
            Some(CaptureCrop {
                x: 0,
                y: 0,
                width: 1280,
                height: 720,
            }),
            Some(640),
            None,
        )
        .expect("crop and scale 1440p");
        assert_eq!((sw, sh), (640, 360));
        // Base64 expansion is ~4/3x; assert well below MAX_IPC_RESPONSE_BYTES.
        assert!((scaled.len() * 4 / 3) < MAX_IPC_RESPONSE_BYTES / 8);

        // Invalid crop rejected.
        assert!(
            crop_and_scale_rgba(
                &src,
                w,
                h,
                Some(CaptureCrop {
                    x: 2500,
                    y: 0,
                    width: 100,
                    height: 100,
                }),
                None,
                None,
            )
            .is_err()
        );

        let cap_req = CaptureRequest {
            max_width: Some(1280),
            max_height: None,
            crop: None,
            format: Some(CaptureFormat::Webp),
            quality: Some(80),
            raw_rgba: false,
            prefer_compressed: true,
        };
        let cap_json = serde_json::to_string(&cap_req).expect("serialize CaptureRequest");
        let cap_back: CaptureRequest =
            serde_json::from_str(&cap_json).expect("deserialize CaptureRequest");
        assert_eq!(cap_back, cap_req);

        let cap_resp = CaptureResponse {
            width: sw,
            height: sh,
            rgba_base64: None,
            encoded_format: Some("webp".to_owned()),
            encoded_base64: Some("AAAA".to_owned()),
            format: Some(CaptureFormat::Webp),
            geometry: sample_geometry(w, h, 1280, 720, 2.0),
            frame_seq: 9,
            timestamp_ms: 123_456,
            frame_hash: 99,
        };
        let resp_json = serde_json::to_string(&cap_resp).expect("serialize CaptureResponse");
        let resp_back: CaptureResponse =
            serde_json::from_str(&resp_json).expect("deserialize CaptureResponse");
        assert_eq!(resp_back, cap_resp);
    }

    #[test]
    fn crop_and_scale_rgba_clamps_bounds_preserves_pixels_and_guards_invalid_inputs() {
        let w = 4u32;
        let h = 4u32;
        let mut src = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                src.extend_from_slice(&[x as u8, y as u8, (x + y) as u8, 255]);
            }
        }
        // Full-frame unscaled fast path matches input identically.
        let (full, fw, fh) = crop_and_scale_rgba(&src, w, h, None, None, None).expect("full frame");
        assert_eq!((fw, fh), (w, h));
        assert_eq!(full, src);

        // Top-left unscaled crop must slice tightly to (cw, ch), never returning the full frame.
        let (cropped, cw, ch) = crop_and_scale_rgba(
            &src,
            w,
            h,
            Some(CaptureCrop {
                x: 0,
                y: 0,
                width: 2,
                height: 2,
            }),
            None,
            None,
        )
        .expect("top-left crop");
        assert_eq!((cw, ch), (2, 2));
        assert_eq!(
            cropped,
            vec![
                0, 0, 0, 255, // (0, 0)
                1, 0, 1, 255, // (1, 0)
                0, 1, 1, 255, // (0, 1)
                1, 1, 2, 255, // (1, 1)
            ]
        );

        // Downscaling clamps strictly within max_width / max_height and samples exact coordinates.
        let (scaled, sw, sh) =
            crop_and_scale_rgba(&src, w, h, None, Some(2), Some(2)).expect("downscale");
        assert_eq!((sw, sh), (2, 2));
        assert_eq!(
            scaled,
            vec![
                0, 0, 0, 255, // (0, 0)
                2, 0, 2, 255, // (2, 0)
                0, 2, 2, 255, // (0, 2)
                2, 2, 4, 255, // (2, 2)
            ]
        );

        // Invalid dimensions, mismatched lengths, zero max bounds, and u32 crop overflow fail.
        assert!(crop_and_scale_rgba(&[], 0, 4, None, None, None).is_err());
        assert!(crop_and_scale_rgba(&src[..4], w, h, None, None, None).is_err());
        assert!(crop_and_scale_rgba(&src, w, h, None, Some(0), None).is_err());
        assert!(crop_and_scale_rgba(&src, w, h, None, None, Some(0)).is_err());
        assert!(
            crop_and_scale_rgba(
                &src,
                w,
                h,
                Some(CaptureCrop {
                    x: u32::MAX,
                    y: 0,
                    width: 1,
                    height: 1,
                }),
                None,
                None,
            )
            .is_err()
        );
    }
}
