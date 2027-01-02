//! Host HTTP pure DTOs, error types, and XML/JSON reply parsers shared by clients without
//! TLS, sockets, or crypto dependencies.

mod apps;
pub(crate) mod capabilities;
mod capabilities_json;
mod coop;
mod device_approval;
mod files_types;
mod folders_types;
mod host_status;
mod launch_types;
mod library_json;
mod luminance;
mod native_types;
mod network_path_types;
mod pc_power;
mod remote_check_types;
mod session_guests;
pub mod transfers;

pub use crate::gamestream::{
    LEGACY_ORDERING, parse_app_list, parse_app_list_with_uuid, serverinfo, xml,
};
pub use apps::{App, AppControl, AppRole, app_control};
pub(crate) use capabilities::video_packet_offer;
pub use capabilities::{
    Availability, Evidence, Family, Feature, HostCapabilities, PERMISSION_CLIPBOARD_READ,
    PERMISSION_CLIPBOARD_SET, PERMISSION_CONTROLLER, PERMISSION_INPUT, PERMISSION_LAUNCH,
    PERMISSION_LIST, PERMISSION_SERVER_COMMAND, PERMISSION_VIEW, PYROWAVE_BANDWIDTH_PROBE_BYTES,
    PYROWAVE_CODEC_BITS, Reason, parse_rubylight_version,
};
pub use coop::{
    Coop, CoopEnd, CoopEndReason, CoopGame, CoopJoined, CoopPhase, CoopPlayer, CoopProblem,
    CoopSession, JoinRequest,
};
pub use device_approval::{
    FEATURE_PAIRING_APPROVE, INVITE_ONE_CLICK, PairingApprove, PairingApproved, PairingDeny,
    PairingInviteInfo, PairingRequest, PairingRequests, normalize_invite_code,
    valid_any_pairing_approval, valid_invite_code, valid_pairing_approval, valid_pairing_pin,
};
pub use files_types::{FileError, FileList, FileRefusal, RemoteFile, TransferCancel, Uploaded};
pub use folders_types::{
    EntryKind, FolderAccess, FolderEntries, FolderEntry, MAX_FOLDER_DEPTH, PART_SUFFIX,
    SharedFolder, check_id, check_path, child_path, collision_name, file_name, has_part_suffix,
    parent_path,
};
pub use host_status::{GameStreamHost, HostPlatform, HostProtocol, HostStatus};
pub use launch_types::HostDisplay;
pub use luminance::DisplayLuminance;
pub use native_types::{
    AddedGame, FEATURE_LIBRARY_ADD, FEATURE_LIBRARY_UNADDED, FEATURE_SESSION_CONTINUE_HERE,
    FEATURE_USB, FilePermissions, GameExtra, MovedTo, NativeCapabilities, NativeLibrary, PlayingOn,
    StreamMove, parse_added, session_held_by_other_device, session_is_active, session_is_suspended,
};
pub use network_path_types::{MAX_NETWORK_PATH_BYTES, NetworkPath};
pub use pc_power::{
    FEATURE_RESTART, FEATURE_SHUTDOWN, FEATURE_UPDATE, HostUpdate, LateRefusal,
    POWER_TOKEN_REFRESH, PcPower, PcPowerOffer, PowerAvailability, PowerRequest, host_words,
    update_arrived,
};
pub use remote_check_types::{
    ConnectionTestStats, REMOTE_CHECK_PROBES, RemoteCheck, RemoteOutcome, verification_problem,
};
pub use serverinfo::{ServerInfo, parse_version_quad};
pub use session_guests::{
    EXPIRED, FEATURE_GUEST_INVITES, FEATURE_SESSION_GUESTS, GAME_OVER, GUEST_CONTROLLER,
    GUEST_KEYBOARD_MOUSE, GUEST_PERMISSIONS, GUEST_VIEW, GUESTS_POLL_MS, GuestAction, GuestNotice,
    GuestRequest, INVITED_JOINS_ONLY, InviteCreate, InviteCreated, KICKED, REVOKED, SessionGuest,
    SessionGuests, guest_ended, guest_notice,
};

/// The Rubylight native API v1 wire types.
pub use rubylight_native_api as native_api;

pub const DEFAULT_HTTP_PORT: u16 = 47989;
pub const DEFAULT_HTTPS_PORT: u16 = 47984;
/// The query parameter on every request a device's second screen makes: the host keeps that stream
/// beside the device's first instead of taking it for the first starting again
/// ([`Feature::SecondScreen`]).
pub const SECOND_SCREEN_PARAMETER: &str = "rlSecondScreen";

/// Why a host request failed.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Tls(String),
    /// The host presented a certificate other than the pinned one.
    CertificateMismatch,
    /// An HTTP status other than 2xx, or a reply whose `status_code` is not 200. Hosts use
    /// 401 for unpaired clients; 599 is synthesized when a cancel left another client's game.
    Status {
        code: i32,
        message: String,
    },
    /// [`Error::Status`] for a launch the host names a reason for
    /// (`rubylight_protocol::session_switch::OTHER_ACCOUNT`): this device came back by itself, and
    /// another account is signed in to Windows now.
    OtherAccount {
        code: i32,
        message: String,
    },
    /// HTTP 404.
    NotFound(String),
    /// A non-2xx answer from the native API, with the host's error body. `status` is the HTTP
    /// status, which an `ErrorCode::Unknown` from a newer host is handled by. Boxed: with its
    /// optional title, next step and technical detail the body is large, and every
    /// `Result<_, Error>` would carry its size.
    Api {
        status: u16,
        error: Box<native_api::error::ApiError>,
    },
    Malformed(String),
    /// HTTPS needs the host certificate from pairing.
    NotPaired,
    InvalidIdentity(String),
    InvalidArgument(String),
    /// Ended by `HostClient::cancel_pending_requests`.
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Tls(e) => write!(f, "TLS: {e}"),
            Error::CertificateMismatch => f.write_str("Server certificate mismatch"),
            Error::Status { code, message } | Error::OtherAccount { code, message } => {
                write!(f, "host error {code}: {message}")
            }
            Error::NotFound(url) => write!(f, "not found: {url}"),
            Error::Api { error, .. } => f.write_str(&error.message),
            Error::Malformed(e) => f.write_str(e),
            Error::NotPaired => f.write_str("the host is not paired"),
            Error::InvalidIdentity(e) => write!(f, "invalid client identity: {e}"),
            Error::InvalidArgument(e) => f.write_str(e),
            Error::Cancelled => f.write_str("request cancelled"),
        }
    }
}

impl std::error::Error for Error {}

/// The PC took a launch or resume and gave no answer within its limit; carried in an [`Error::Io`]
/// of kind `Other`, so it is not mistaken for a dropped connection that a retry would cure.
#[derive(Debug)]
pub struct LaunchUnanswered {
    pub seconds: u64,
}

impl std::fmt::Display for LaunchUnanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The PC didn't answer the start within {} seconds. Try again, or check what the PC is doing.",
            self.seconds
        )
    }
}

impl std::error::Error for LaunchUnanswered {}

impl Error {
    /// A refreshed listing can revoke workspace access before we send the
    /// attachment. Retire the client's private catalog just as for a POST refusal.
    pub fn workspace_access_lost() -> Self {
        use native_api::error::{ApiError, ErrorCode};
        Self::Api {
            status: 403,
            error: Box::new(ApiError::new(
                ErrorCode::PermissionRequired,
                "This PC does not offer workstation workspaces.",
            )),
        }
    }

    /// Whether this is a launch or resume the PC never answered ([`LaunchUnanswered`]).
    pub fn is_launch_unanswered(&self) -> bool {
        matches!(self, Error::Io(e) if e.get_ref().is_some_and(|inner| inner.is::<LaunchUnanswered>()))
    }

    /// The native API's error body, if this is one.
    pub fn api_error(&self) -> Option<&native_api::error::ApiError> {
        match self {
            Error::Api { error, .. } => Some(error.as_ref()),
            _ => None,
        }
    }

    /// The HTTP status of a host answer, whatever kind of error it became.
    pub fn http_status(&self) -> Option<u16> {
        match self {
            Error::Api { status, .. } => Some(*status),
            Error::Status { code, .. } | Error::OtherAccount { code, .. } => {
                u16::try_from(*code).ok()
            }
            Error::NotFound(_) => Some(404),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

/// Why an optional host API (hardware metrics, network path) gave no answer.
#[derive(Debug)]
pub enum HostApiError {
    /// The host does not offer the feature to this client, so nothing was sent;
    /// `availability` says what would change that.
    Unavailable {
        feature: Feature,
        availability: Availability,
    },
    /// The host answered with a schema version this client does not read.
    UnsupportedVersion,
    Host(Error),
}

impl HostApiError {
    pub fn require(capabilities: &HostCapabilities, feature: Feature) -> Result<(), Self> {
        match capabilities.availability(feature) {
            Availability::Supported => Ok(()),
            availability => Err(HostApiError::Unavailable {
                feature,
                availability,
            }),
        }
    }
}

impl std::fmt::Display for HostApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostApiError::Unavailable { feature, .. } => {
                write!(f, "the host does not offer {feature:?}")
            }
            HostApiError::UnsupportedVersion => f.write_str("unsupported host API version"),
            HostApiError::Host(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for HostApiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            HostApiError::Host(e) => Some(e),
            _ => None,
        }
    }
}

impl From<Error> for HostApiError {
    fn from(e: Error) -> Self {
        HostApiError::Host(e)
    }
}
