//! The body of every non-2xx answer.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NotPaired,
    PermissionRequired,
    HostControlRequired,
    NotFound,
    InvalidRequest,
    InvalidValue,
    NotWritable,
    NoSession,
    NotSessionOwner,
    SessionBusy,
    DriverRejected,
    TemporarilyUnavailable,
    Internal,
    /// Appears only as an action `reason`: a disconnect without a stream is
    /// idempotent and answers 200.
    NotStreaming,
    /// File transfer: the device lacks Upload files or Download files.
    Forbidden,
    /// File transfer is off on the host.
    FileTransferDisabled,
    /// A file name the host refuses rather than rewrites.
    InvalidName,
    /// The upload ended before its `Content-Length`; nothing was kept.
    IncompleteUpload,
    /// An upload without a `Content-Length`.
    LengthRequired,
    /// An upload over `max_file_bytes`.
    TooLarge,
    /// The transfer folder's volume has no room for the upload.
    InsufficientStorage,
    /// Nobody is signed in to Windows on the host, so there is no folder.
    NoConsoleUser,
    /// The device already has an upload running.
    TransferBusy,
    /// USB devices are off on the host, or this device may not use them there.
    UsbDisabled,
    /// The host already forwards `usb_max_devices` devices, or a tunnel token
    /// was used twice.
    UsbLimit,
    /// Shared folders are off on the host.
    FoldersDisabled,
    /// Windows denies the signed-in user reading a shared folder, or a
    /// folder or file in it.
    FolderUnreadable,
    /// A co-op session the device cannot join: full, ended, private or the
    /// device was removed. The message says which.
    CoopRefused,
    /// Restart, shut down or update while the PC is in use; the message names
    /// the device streaming or what else runs.
    HostInUse,
    /// A power token that expired or was already used: confirm again.
    TokenExpired,
    /// No update to install, or the host can't install it; the message says why.
    UpdateUnavailable,
    /// The PIN of an approval is not the one the new device shows; the device
    /// starts again with a new PIN.
    WrongPin,
    /// The new device did not finish pairing after an approval, so the PIN
    /// could not be confirmed. It counts as a wrong PIN unless the device
    /// finishes later.
    PairingUnconfirmed,
    /// Three wrong PINs ended this address's requests here for a few minutes;
    /// the console on the PC can still pair it.
    PairingEnded,
    /// A wrong PIN just came from this address: it can be approved again in
    /// seconds, and the message says how many.
    PairingCooldown,
    /// Stream DVR refused a clip or recording (the feature is off, a PyroWave stream, no
    /// keyframe yet, another clip is being written, the disk or quota is full); the
    /// message says why in plain English and `GET /dvr` names the reason.
    DvrRefused,
    /// Conditional write (`If-Match`) did not match the resource's current revision; the host
    /// returns HTTP 409 and `X-Hub-Current-Revision`.
    RevisionConflict,
    /// A code from a newer host. Clients treat it by its HTTP status.
    #[serde(other)]
    Unknown,
}

impl ErrorCode {
    /// The HTTP status the host answers with. `NotStreaming` is never sent as
    /// an error, and 409 is what it would mean if it were. `Unknown` is not
    /// something a host emits.
    pub fn status(self) -> u16 {
        match self {
            Self::NotPaired
            | Self::PermissionRequired
            | Self::HostControlRequired
            | Self::Forbidden
            | Self::FileTransferDisabled
            | Self::UsbDisabled
            | Self::FoldersDisabled
            | Self::FolderUnreadable => 403,
            Self::NotFound => 404,
            Self::InvalidRequest | Self::InvalidName | Self::IncompleteUpload => 400,
            Self::LengthRequired => 411,
            Self::TooLarge => 413,
            Self::InvalidValue | Self::NotWritable | Self::WrongPin => 422,
            Self::NoSession
            | Self::NotSessionOwner
            | Self::SessionBusy
            | Self::DriverRejected
            | Self::NotStreaming
            | Self::NoConsoleUser
            | Self::TransferBusy
            | Self::UsbLimit
            | Self::CoopRefused
            | Self::HostInUse
            | Self::TokenExpired
            | Self::UpdateUnavailable
            | Self::PairingUnconfirmed
            | Self::PairingEnded
            | Self::PairingCooldown
            | Self::DvrRefused
            | Self::RevisionConflict => 409,
            Self::InsufficientStorage => 507,
            Self::TemporarilyUnavailable => 503,
            Self::Internal | Self::Unknown => 500,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: ApiError,
}

/// The three optional fields came after the first v1 hosts and clients, so
/// each is absent from the wire when `None`: an older client ignores them and
/// a newer client reads an older host's error without them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    /// Plain English the client can show as it is.
    pub message: String,
    /// The setting a write failed on.
    pub setting: Option<String>,
    pub retry_after_ms: Option<u64>,
    /// A short headline for the failure, in plain English.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What the user can do about it, in plain English.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
    /// Codes and error chains for a bug report; never needed to act on the error.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub technical_detail: Option<String>,
}

impl ApiError {
    /// An error with only its code and message.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            setting: None,
            retry_after_ms: None,
            title: None,
            next_step: None,
            technical_detail: None,
        }
    }

    /// Names the setting the error is about.
    pub fn for_setting(mut self, id: impl Into<String>) -> Self {
        self.setting = Some(id.into());
        self
    }

    pub fn retry_after(mut self, milliseconds: u64) -> Self {
        self.retry_after_ms = Some(milliseconds);
        self
    }
}
