//! Standalone dual-mode MCP server (`rubylight-mcp`) for Rubylight Host and
//! Nightjar Desktop.
//!
//! Exposes Profile A (`computer-use`, 9 tools) by default and opts into
//! Profile B (`diagnostics`, 8 additional `dev_*` tools) only when `--dev` is
//! explicitly enabled. `--troubleshoot` serves the AI troubleshooting tools
//! instead of either ([`troubleshoot`]). Communicates with the running Nightjar Desktop or
//! Rubylight Host bridge over bounded localhost IPC using the shared
//! [`rubylight_native_api::mcp_ipc`] wire protocol.

mod cli;
pub use cli::run;
pub mod assistant;
pub mod http;
pub mod image_util;
pub mod ipc;
pub mod process;
pub mod tools;
pub mod troubleshoot;

pub use http::{
    DEFAULT_MAX_HTTP_BODY_BYTES, HttpServerConfig, build_http_router,
    build_http_router_with_process_manager, generate_bearer_token, validate_loopback_addr,
};
pub use ipc::{
    CAPTURE_REQUEST_TIMEOUT, CONTROL_REQUEST_TIMEOUT, DoctorEvaluation, IpcTargetMode,
    McpIpcClient, ProbeOutcome, default_socket_candidates, evaluate_doctor_probes,
    resolve_candidates, validate_socket_override, verify_bridge_info_against_manifest,
    windows_socket_candidates,
};
pub use process::{
    ISOLATED_PORT_MAX, ISOLATED_PORT_MIN, ManagedProcess, ProcessAction, ProcessIdentity,
    ProcessManager, RunManifest,
};
pub use tools::{RubylightMcpServer, poll_interval_for_rate_limit};
pub use troubleshoot::TroubleshootServer;
