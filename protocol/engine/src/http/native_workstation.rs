//! Paired Work controller session control over the native API
//! (`/api/native/v1/workstation/*`). Every request carries the device's own
//! opaque attachment token in the body, never in the URL; only a host whose
//! current native capabilities list `workstation.control.v1` and this
//! device's live Work grant (view or control) offers it
//! ([`crate::http::Feature::WorkstationControl`]). Bodies are bounded to
//! 16 KiB, are never logged or cached, and failures are returned as
//! structured [`Error`]s without a fallback request.

use std::time::Duration;

use super::native::{ACTION_READ_TIMEOUT, MAX_JSON_BYTES};
use super::native_api::workstation::{
    Apps, AppsRequest, Browser, BrowserRequest, Displays, DisplaysRequest, FilesReply,
    FilesRequest, MAX_REQUEST_BYTES, Manage, ManageRequest, SessionReply, SessionRequest, Status,
    Viewers, ViewersRequest,
};
use super::Error;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Read timeout for `POST /workstation/session`: covers waiting for a yes at the PC plus a slow
/// cold start of the second desktop.
const WORKSTATION_SESSION_READ_TIMEOUT: Duration = Duration::from_secs(120);

impl<P> crate::http::Client<P> {
    /// `GET /workstation/status`: the workstation's phase, members and this
    /// device's effective grants. Only when the capabilities list
    /// `workstation.control.v1`; the host answers 403 without a live grant.
    pub fn workstation_status(&self) -> Result<Status, Error> {
        self.native(
            super::native_api::workstation::STATUS_PATH.trim_start_matches('/'),
            None,
            MAX_JSON_BYTES,
            ACTION_READ_TIMEOUT,
        )
    }

    /// `POST /workstation/session`: one typed lifetime action, answered with
    /// an attachment ticket or a structured refusal (a bad request is an
    /// `Error::Api`, refusals are 200 answers the caller reads as such).
    pub fn workstation_session(&self, request: &SessionRequest) -> Result<SessionReply, Error> {
        self.workstation_post_with_timeout(
            super::native_api::workstation::SESSION_PATH,
            request,
            WORKSTATION_SESSION_READ_TIMEOUT,
        )
    }

    /// `POST /workstation/viewers`: lists, invites or removes one exact
    /// viewer visit.
    pub fn workstation_viewers(&self, request: &ViewersRequest) -> Result<Viewers, Error> {
        self.workstation_post(super::native_api::workstation::VIEWERS_PATH, request)
    }

    /// `POST /workstation/displays`: reads, applies or matches the
    /// workstation's display arrangement.
    pub fn workstation_displays(&self, request: &DisplaysRequest) -> Result<Displays, Error> {
        self.workstation_post(super::native_api::workstation::DISPLAYS_PATH, request)
    }

    /// `POST /workstation/apps`: lists, launches, transfers or closes the
    /// window of one workstation application.
    pub fn workstation_apps(&self, request: &AppsRequest) -> Result<Apps, Error> {
        self.workstation_post(super::native_api::workstation::APPS_PATH, request)
    }

    /// `POST /workstation/manage`: processes, peripherals and the terminal.
    pub fn workstation_manage(&self, request: &ManageRequest) -> Result<Manage, Error> {
        self.workstation_post(super::native_api::workstation::MANAGE_PATH, request)
    }

    /// `POST /workstation/browser`: issues or revokes an explicit, expiring
    /// browser attach grant. The token is answered exactly once.
    pub fn workstation_browser(&self, request: &BrowserRequest) -> Result<Browser, Error> {
        request
            .validate()
            .map_err(|msg| Error::InvalidArgument(msg.into()))?;
        let reply = self.workstation_post(super::native_api::workstation::BROWSER_PATH, request)?;
        if !nightjar_policy::workstation::browser::matches_request(request, &reply) {
            return Err(Error::Malformed("invalid workstation browser reply".into()));
        }
        Ok(reply)
    }

    /// `POST /workstation/files`: lists approved shared folders, browses
    /// bounded directory pages by opaque IDs, stats an entry, or prepares an
    /// approved upload destination. Never sends or receives OS paths.
    pub fn workstation_files(&self, request: &FilesRequest) -> Result<FilesReply, Error> {
        request
            .validate()
            .map_err(|msg| Error::InvalidArgument(format!("workstation files request: {msg}")))?;
        let reply: FilesReply =
            self.workstation_post(super::native_api::workstation::FILES_PATH, request)?;
        reply
            .validate()
            .map_err(|msg| Error::Malformed(format!("workstation files reply: {msg}")))?;
        Ok(reply)
    }

    fn workstation_post<Q, R>(&self, path: &str, request: &Q) -> Result<R, Error>
    where
        Q: Serialize,
        R: DeserializeOwned,
    {
        self.workstation_post_with_timeout(path, request, ACTION_READ_TIMEOUT)
    }

    fn workstation_post_with_timeout<Q, R>(
        &self,
        path: &str,
        request: &Q,
        read: Duration,
    ) -> Result<R, Error>
    where
        Q: Serialize,
        R: DeserializeOwned,
    {
        let body = serde_json::to_vec(request)
            .map_err(|e| Error::InvalidArgument(format!("workstation request: {e}")))?;
        if body.len() > MAX_REQUEST_BYTES {
            return Err(Error::InvalidArgument(format!(
                "workstation request is {} bytes, over the {MAX_REQUEST_BYTES} byte limit",
                body.len()
            )));
        }
        self.native(path.trim_start_matches('/'), Some(&body), MAX_JSON_BYTES, read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::native_api::workstation::{SessionAction, SessionRequest};

    #[test]
    fn an_over_limit_request_fails_before_contacting_the_host_without_leaking_its_body() {
        let identity = std::sync::Arc::new(super::super::identity::tests::fixture());
        let client = crate::http::HostClient::new("127.0.0.1", 1, identity).unwrap();
        let secret = "opaque-private-attachment-";
        let request = SessionRequest {
            attachment: format!("{secret}{}", "a".repeat(MAX_REQUEST_BYTES)),
            generation: 1,
            request_id: 1,
            expected_generation: 0,
            expected_revision: 0,
            action: SessionAction::Disconnect {},
        };
        let error = client.workstation_session(&request).unwrap_err();
        assert!(
            matches!(&error, Error::InvalidArgument(message) if message.contains("16384")),
            "{error:?}"
        );
        assert!(!error.to_string().contains(secret));
        assert!(!format!("{request:?}").contains(secret));

        let files_req = crate::http::native_api::workstation::FilesRequest {
            attachment: format!("{secret}{}", "b".repeat(MAX_REQUEST_BYTES)),
            generation: 1,
            request_id: 2,
            operation: crate::http::native_api::workstation::FilesOperation::ListShares {},
        };
        let files_err = client.workstation_files(&files_req).unwrap_err();
        assert!(
            matches!(&files_err, Error::InvalidArgument(_)),
            "{files_err:?}"
        );
        assert!(!files_err.to_string().contains(secret));
        assert!(!format!("{files_req:?}").contains(secret));

        let bad_upload = crate::http::native_api::workstation::FilesRequest {
            attachment: "live-attachment".into(),
            generation: 1,
            request_id: 3,
            operation: crate::http::native_api::workstation::FilesOperation::PrepareUpload {
                share: 10,
                parent_entry: None,
                name: "../escape.txt".into(),
                size: 16,
                sha256: "a".repeat(64),
            },
        };
        let bad_err = client.workstation_files(&bad_upload).unwrap_err();
        assert!(matches!(&bad_err, Error::InvalidArgument(_)), "{bad_err:?}");
    }

    #[test]
    fn workstation_session_timeout_covers_approval_and_slow_cold_start() {
        assert_eq!(WORKSTATION_SESSION_READ_TIMEOUT, Duration::from_secs(120));
        assert!(WORKSTATION_SESSION_READ_TIMEOUT > ACTION_READ_TIMEOUT);
    }

    fn loopback_tls_client(port: u16) -> crate::http::HostClient {
        let identity = std::sync::Arc::new(super::super::identity::tests::fixture());
        let cert_der = identity.certificate_der().to_vec();
        let client = crate::http::HostClient::new("127.0.0.1", 1, identity)
            .unwrap()
            .with_https_port(port);
        client.pin_server_certificate_der(Some(cert_der));
        client
    }

    fn start_request() -> SessionRequest {
        SessionRequest {
            attachment: String::new(),
            generation: 1,
            request_id: 3,
            expected_generation: 0,
            expected_revision: 0,
            action: SessionAction::Start {},
        }
    }

    fn read_http_request(socket: &mut (impl std::io::Read + std::io::Write)) -> String {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 512];
        loop {
            let n = socket.read(&mut chunk).unwrap();
            assert!(n > 0, "client closed before sending request");
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8(buf[..pos + 4].to_vec()).unwrap();
                let content_len = head
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                let body_read = buf.len() - (pos + 4);
                let mut remaining = content_len.saturating_sub(body_read);
                while remaining > 0 {
                    let take = remaining.min(chunk.len());
                    let m = socket.read(&mut chunk[..take]).unwrap();
                    assert!(m > 0, "client closed before finishing request body");
                    remaining -= m;
                }
                return head;
            }
        }
    }

    #[test]
    fn slow_host_past_shortened_action_timeout_succeeds_with_session_timeout() {
        use std::io::Write;
        const TICKET: &str = r#"{"result":"ticket","request_id":3,"ticket":{"attachment_token":"opaque-attachment","generation":2,"role":"control","scope":"e3f9c2a1b6d548e0","work_alpn":"rubylight-work/1","work_port":47991}}"#;
        // Scale 15 s : 120 s down by 1/200 so a 150 ms wait stands in for a 30 s cold start
        // (past the 15 s action timeout, well within the 120 s session timeout).
        let short_action = ACTION_READ_TIMEOUT / 200; // 75 ms
        let scaled_session = WORKSTATION_SESSION_READ_TIMEOUT / 200; // 600 ms
        let host_delay = Duration::from_millis(150);

        let serve_once = move || {
            super::super::transport::fixtures::tls_host(move |mut tls| {
                let head = read_http_request(&mut tls);
                assert!(head.starts_with("POST /api/native/v1/workstation/session?"));
                std::thread::sleep(host_delay);
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{TICKET}",
                    TICKET.len()
                );
                let _ = tls.write_all(reply.as_bytes());
                let _ = tls.flush();
            })
        };

        let (port_short, _, server_short) = serve_once();
        let short_err = loopback_tls_client(port_short)
            .workstation_post_with_timeout::<_, SessionReply>(
                super::super::native_api::workstation::SESSION_PATH,
                &start_request(),
                short_action,
            )
            .unwrap_err();
        assert!(
            matches!(
                &short_err,
                Error::Io(e) if matches!(
                    e.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                )
            ),
            "short action timeout must time out: {short_err:?}"
        );
        let _ = server_short.join();

        let (port_session, _, server_session) = serve_once();
        let reply: SessionReply = loopback_tls_client(port_session)
            .workstation_post_with_timeout(
                super::super::native_api::workstation::SESSION_PATH,
                &start_request(),
                scaled_session,
            )
            .expect("session timeout must accept answer past action timeout");
        assert!(matches!(reply, SessionReply::Ticket { request_id: 3, .. }));
        server_session.join().unwrap();
    }

    #[test]
    fn cancelling_during_workstation_session_returns_promptly_and_closes_host_socket() {
        use std::io::Read;
        let (seen_tx, seen_rx) = std::sync::mpsc::channel();
        let (port, _, server) = super::super::transport::fixtures::tls_host(move |mut tls| {
            let head = read_http_request(&mut tls);
            assert!(head.starts_with("POST /api/native/v1/workstation/session?"));
            let _ = tls.sock.set_read_timeout(Some(Duration::from_secs(5)));
            seen_tx.send(()).unwrap();
            let mut probe = [0u8; 16];
            match tls.read(&mut probe) {
                Ok(0) => true,
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::UnexpectedEof
                            | std::io::ErrorKind::ConnectionReset
                            | std::io::ErrorKind::BrokenPipe
                    ) =>
                {
                    true
                }
                other => panic!("expected host to see disconnect on cancel, got {other:?}"),
            }
        });
        let client = loopback_tls_client(port);
        let canceller = client.canceller();
        let call = std::thread::spawn(move || client.workstation_session(&start_request()));
        seen_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("host must receive session request");
        let cancel_at = std::time::Instant::now();
        canceller.cancel();
        let err = call.join().unwrap().unwrap_err();
        assert!(
            matches!(err, Error::Cancelled),
            "expected Error::Cancelled, got {err:?}"
        );
        assert!(
            cancel_at.elapsed() < Duration::from_secs(2),
            "cancel waited too long: {:?}",
            cancel_at.elapsed()
        );
        assert!(server.join().unwrap(), "host must see client disconnect");
    }
}
