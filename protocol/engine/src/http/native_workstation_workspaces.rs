//! Paired Work controller workspace sync over the native API (`POST /workstation/workspaces`).
//! The request carries the device's own opaque attachment token in the body, never in the URL;
//! only a host whose current native capabilities list `workstation.workspaces.v1` and this
//! device's live View streams permission offers it ([`crate::http::Feature::WorkstationWorkspaces`]).
//! Bodies are bounded to 16 KiB, are never logged or cached, and failures are returned as
//! structured [`Error`]s without a fallback request.

use super::native::{ACTION_READ_TIMEOUT, MAX_JSON_BYTES};
use super::native_api::workstation_workspaces::{MAX_REQUEST_BYTES, PATH, Request, Response};
use super::Error;

impl<P> crate::http::Client<P> {
    /// `POST /workstation/workspaces`: lists, saves or deletes paired workspace entries under the
    /// caller's attached Work controller. The host checks the attachment, generation, access
    /// path and live permissions on every call. The request body is limited to
    /// [`MAX_REQUEST_BYTES`] (16 KiB); over-limit requests fail before any connection is opened.
    /// A stale attachment or generation, unsupported host, or offline PC is returned as an error
    /// with no fallback.
    pub fn workstation_workspaces(&self, request: &Request) -> Result<Response, Error> {
        let body = serde_json::to_vec(request)
            .map_err(|e| Error::InvalidArgument(format!("workstation workspaces: {e}")))?;
        if body.len() > MAX_REQUEST_BYTES {
            return Err(Error::InvalidArgument(format!(
                "workstation workspaces request is {} bytes, over the {MAX_REQUEST_BYTES} byte limit",
                body.len()
            )));
        }
        self.native(
            PATH.trim_start_matches('/'),
            Some(&body),
            MAX_JSON_BYTES,
            ACTION_READ_TIMEOUT,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::native_api::workstation_workspaces::Operation;

    #[test]
    fn an_over_limit_request_fails_before_contacting_the_host_without_leaking_its_body() {
        let identity = std::sync::Arc::new(super::super::identity::tests::fixture());
        let client = crate::http::HostClient::new("127.0.0.1", 1, identity).unwrap();
        let secret = "opaque-private-attachment-";
        let request = Request {
            attachment: format!("{secret}{}", "a".repeat(MAX_REQUEST_BYTES)),
            generation: 1,
            request_id: 1,
            operation: Operation::List {},
        };
        let error = client.workstation_workspaces(&request).unwrap_err();
        assert!(
            matches!(&error, Error::InvalidArgument(message) if message.contains("16384")),
            "{error:?}"
        );
        assert!(!error.to_string().contains(secret));
        assert!(!format!("{request:?}").contains(secret));
    }
}
