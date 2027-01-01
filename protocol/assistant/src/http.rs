//! Hardened loopback-only Streamable HTTP transport for `rubylight-mcp`.
//!
//! Enforces:
//! - Loopback-only bind address (`!addr.ip().is_loopback()` rejected at startup)
//! - Exact `Host` header validation (`127.0.0.1:<port>`, `[::1]:<port>`,
//!   `localhost:<port>`) to prevent DNS rebinding
//! - Non-loopback `Origin` rejection (`403 Forbidden`)
//! - CSPRNG Bearer token authentication verified in constant time
//!   (`subtle::ConstantTimeEq`, `401 Unauthorized` on missing/invalid)
//! - `2 MiB` maximum request body size (`413 Payload Too Large`)

use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use subtle::ConstantTimeEq;
use tokio_util::sync::CancellationToken;

use crate::ipc::McpIpcClient;
use crate::process::ProcessManager;
use crate::tools::RubylightMcpServer;

/// Maximum allowed HTTP request body size (2 MiB).
pub const DEFAULT_MAX_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;
/// Number of CSPRNG bytes in an auto-generated Bearer token (256 bits).
const GENERATED_TOKEN_BYTES: usize = 32;

/// Configuration for [`build_http_router`].
#[derive(Clone)]
pub struct HttpServerConfig {
    /// Bound loopback port (used to build exact `Host` allowlist).
    pub port: u16,
    /// Shared Bearer token verified on every request.
    pub bearer_token: String,
    /// Whether Profile B (`dev_*`) diagnostic tools are registered.
    pub dev_enabled: bool,
    /// Template localhost IPC client configuration cloned into a dedicated,
    /// disconnected [`McpIpcClient`] per authenticated HTTP MCP session so each
    /// session receives its own bridge `conn_id` and independent lease cleanup.
    pub ipc: Arc<McpIpcClient>,
    /// Cancellation token used to gracefully stop the HTTP service.
    pub cancellation_token: CancellationToken,
}

#[derive(Clone)]
struct SecurityState {
    allowed_hosts: Vec<String>,
    bearer_token: Arc<Vec<u8>>,
    max_body_bytes: usize,
}

/// Validates that `addr` is strictly a loopback address (`127.0.0.1`, `::1`, etc.).
pub fn validate_loopback_addr(addr: SocketAddr) -> Result<SocketAddr, String> {
    if !addr.ip().is_loopback() {
        return Err(format!(
            "refusing to bind --http to non-loopback address {addr}; only loopback (e.g. 127.0.0.1:<port> or [::1]:<port>) is allowed"
        ));
    }
    Ok(addr)
}

/// Generates a 32-byte (256-bit) CSPRNG hex-encoded Bearer token.
pub fn generate_bearer_token() -> Result<String, String> {
    let mut bytes = [0u8; GENERATED_TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|err| format!("CSPRNG token generation failed: {err}"))?;
    Ok(hex::encode(bytes))
}

/// Builds the hardened loopback-only Axum router serving MCP Streamable HTTP
/// at `/mcp`.
pub fn build_http_router(cfg: HttpServerConfig) -> Router {
    build_http_router_with_process_manager(cfg, Arc::new(ProcessManager::new(None)))
}

/// Builds the hardened loopback-only Axum router using a caller-supplied
/// [`ProcessManager`] (for `--manifest` and owned child verification).
pub fn build_http_router_with_process_manager(
    cfg: HttpServerConfig,
    process_manager: Arc<ProcessManager>,
) -> Router {
    let allowed_hosts = vec![
        format!("127.0.0.1:{}", cfg.port),
        format!("[::1]:{}", cfg.port),
        format!("localhost:{}", cfg.port),
    ];

    let security_state = SecurityState {
        allowed_hosts: allowed_hosts.clone(),
        bearer_token: Arc::new(cfg.bearer_token.into_bytes()),
        max_body_bytes: DEFAULT_MAX_HTTP_BODY_BYTES,
    };

    let mut rmcp_config = StreamableHttpServerConfig::default();
    rmcp_config.legacy_session_mode = true;
    rmcp_config.json_response = true;
    rmcp_config.allowed_hosts = allowed_hosts;
    rmcp_config.max_request_body_bytes = DEFAULT_MAX_HTTP_BODY_BYTES;
    rmcp_config.cancellation_token = cfg.cancellation_token;

    let ipc_template = cfg.ipc;
    let dev_enabled = cfg.dev_enabled;
    let service: StreamableHttpService<RubylightMcpServer, LocalSessionManager> =
        StreamableHttpService::new(
            move || {
                let session_ipc = Arc::new(ipc_template.spawn_session_client());
                Ok(RubylightMcpServer::new_with_process_manager(
                    session_ipc,
                    dev_enabled,
                    Arc::clone(&process_manager),
                ))
            },
            Arc::new(LocalSessionManager::default()),
            rmcp_config,
        );

    Router::new()
        .route_service("/mcp", service)
        .layer(DefaultBodyLimit::max(DEFAULT_MAX_HTTP_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            security_state,
            security_middleware,
        ))
}

async fn security_middleware(
    State(state): State<SecurityState>,
    req: Request,
    next: Next,
) -> Response {
    let headers = req.headers();

    if !is_allowed_host(headers, &state.allowed_hosts) {
        return (StatusCode::FORBIDDEN, "forbidden: invalid Host header").into_response();
    }

    if !is_allowed_origin(headers) {
        return (StatusCode::FORBIDDEN, "forbidden: non-loopback Origin").into_response();
    }

    if !is_valid_bearer(headers, &state.bearer_token) {
        let mut resp = (
            StatusCode::UNAUTHORIZED,
            "unauthorized: invalid bearer token",
        )
            .into_response();
        resp.headers_mut().insert(
            header::WWW_AUTHENTICATE,
            HeaderValue::from_static("Bearer realm=\"rubylight-mcp\""),
        );
        return resp;
    }

    if let Some(cl) = headers.get(header::CONTENT_LENGTH)
        && let Ok(cl_str) = cl.to_str()
        && let Ok(len) = cl_str.trim().parse::<usize>()
        && len > state.max_body_bytes
    {
        return (StatusCode::PAYLOAD_TOO_LARGE, "payload exceeds 2 MiB limit").into_response();
    }

    let (parts, body) = req.into_parts();
    let limited_bytes = match http_body_util::BodyExt::collect(http_body_util::Limited::new(
        body,
        state.max_body_bytes,
    ))
    .await
    {
        Ok(collected) => collected.to_bytes(),
        Err(_) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "payload exceeds 2 MiB limit").into_response();
        }
    };

    let req = Request::from_parts(parts, Body::from(limited_bytes));
    next.run(req).await
}

fn is_allowed_host(headers: &HeaderMap, allowed_hosts: &[String]) -> bool {
    let mut values = headers.get_all(header::HOST).iter();
    let Some(first) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    let Ok(host) = first.to_str() else {
        return false;
    };
    allowed_hosts
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

fn is_allowed_origin(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(header::ORIGIN).iter();
    let Some(first) = values.next() else {
        // Non-browser MCP clients do not send Origin.
        return true;
    };
    if values.next().is_some() {
        return false;
    }
    let Ok(origin) = first.to_str() else {
        return false;
    };
    if origin.eq_ignore_ascii_case("null") {
        return false;
    }
    let Ok(uri) = origin.parse::<Uri>() else {
        return false;
    };
    let Some(scheme) = uri.scheme_str() else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") {
        return false;
    }
    let Some(host) = uri.host() else {
        return false;
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "::1" | "[::1]" | "localhost"
    )
}

fn is_valid_bearer(headers: &HeaderMap, expected_token: &[u8]) -> bool {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let Some(first) = values.next() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    let Ok(raw) = first.to_str() else {
        return false;
    };
    let Some(provided) = raw.strip_prefix("Bearer ") else {
        return false;
    };
    if provided.is_empty() {
        return false;
    }
    bool::from(provided.as_bytes().ct_eq(expected_token))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_validation_rejects_wildcards_and_lan() {
        assert!(validate_loopback_addr("127.0.0.1:0".parse().unwrap()).is_ok());
        assert!(validate_loopback_addr("[::1]:8080".parse().unwrap()).is_ok());
        assert!(validate_loopback_addr("0.0.0.0:8080".parse().unwrap()).is_err());
        assert!(validate_loopback_addr("[::]:8080".parse().unwrap()).is_err());
        assert!(validate_loopback_addr("192.168.1.10:8080".parse().unwrap()).is_err());
    }

    #[test]
    fn host_origin_and_bearer_checks() {
        let allowed = vec![
            "127.0.0.1:9000".to_owned(),
            "[::1]:9000".to_owned(),
            "localhost:9000".to_owned(),
        ];

        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:9000"));
        assert!(is_allowed_host(&h, &allowed));
        h.insert(header::HOST, HeaderValue::from_static("LOCALHOST:9000"));
        assert!(is_allowed_host(&h, &allowed));
        h.insert(header::HOST, HeaderValue::from_static("evil.example:9000"));
        assert!(!is_allowed_host(&h, &allowed));
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1"));
        assert!(!is_allowed_host(&h, &allowed));

        let mut o = HeaderMap::new();
        assert!(is_allowed_origin(&o));
        o.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:3000"),
        );
        assert!(is_allowed_origin(&o));
        o.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        assert!(!is_allowed_origin(&o));
        o.insert(header::ORIGIN, HeaderValue::from_static("null"));
        assert!(!is_allowed_origin(&o));
        o.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://localhost.evil.example"),
        );
        assert!(!is_allowed_origin(&o));

        let mut a = HeaderMap::new();
        a.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Bearer secret123"),
        );
        assert!(is_valid_bearer(&a, b"secret123"));
        assert!(!is_valid_bearer(&a, b"secret124"));
        assert!(!is_valid_bearer(&a, b"secret12"));
        a.insert(header::AUTHORIZATION, HeaderValue::from_static("Basic abc"));
        assert!(!is_valid_bearer(&a, b"abc"));
    }

    #[test]
    fn generated_token_is_64_hex_chars_and_unique() {
        let t1 = generate_bearer_token().unwrap();
        let t2 = generate_bearer_token().unwrap();
        assert_eq!(t1.len(), 64);
        assert_eq!(t2.len(), 64);
        assert_ne!(t1, t2);
        assert!(t1.chars().all(|c| c.is_ascii_hexdigit()));
    }
}
