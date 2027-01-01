//! Paired Work controller session control over the native API
//! (`/api/native/v1/workstation/*`). Every request carries the device's own
//! opaque attachment token in the body, never in the URL; only a host whose
//! current native capabilities list `workstation.control.v1` and this
//! device's live Work grant (view or control) offers it
//! ([`crate::http::Feature::WorkstationControl`]). Bodies are bounded to
//! 16 KiB, are never logged or cached, and failures are returned as
//! structured [`Error`]s without a fallback request.

use super::native::{ACTION_READ_TIMEOUT, MAX_JSON_BYTES};
use super::native_api::workstation::{
    Apps, AppsRequest, Browser, BrowserRequest, Displays, DisplaysRequest, FilesReply,
    FilesRequest, MAX_REQUEST_BYTES, Manage, ManageRequest, SessionReply, SessionRequest, Status,
    Viewers, ViewersRequest,
};
use super::Error;
use serde::Serialize;
use serde::de::DeserializeOwned;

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
        self.workstation_post(super::native_api::workstation::SESSION_PATH, request)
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
        let body = serde_json::to_vec(request)
            .map_err(|e| Error::InvalidArgument(format!("workstation request: {e}")))?;
        if body.len() > MAX_REQUEST_BYTES {
            return Err(Error::InvalidArgument(format!(
                "workstation request is {} bytes, over the {MAX_REQUEST_BYTES} byte limit",
                body.len()
            )));
        }
        self.native(
            path.trim_start_matches('/'),
            Some(&body),
            MAX_JSON_BYTES,
            ACTION_READ_TIMEOUT,
        )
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
}
