//! `GET /pairing/requests`, `POST /pairing/approve` and `POST /pairing/deny`:
//! a device with Host control approves another device's pairing request from
//! the couch, while the host lists [`crate::feature::PAIRING_APPROVE`].
use serde::{Deserialize, Serialize};

/// `GET /pairing/requests`, and the answer of `POST /pairing/deny`. The
/// requests never carry a certificate.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRequests {
    pub requests: Vec<PairingRequest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingRequest {
    /// Names the request in an approve or deny.
    pub id: String,
    /// The name the device chose for itself (sanitized for invite requests).
    pub name: String,
    /// Where the request came from, which the device does not choose.
    pub address: String,
    pub age_seconds: u64,
    /// Present when this request comes from a friend invite link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<PairingInviteInfo>,
}

/// Details shown on the owner's approval window for a friend invite request.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingInviteInfo {
    pub invite_id: u32,
    /// Formatted 6-digit visual confirmation code (`482-917`) shown on both screens.
    pub code: String,
    /// One of `"view"`, `"controller"`, `"controller-keyboard-mouse"`.
    pub permission: String,
    /// Plain-language action line (`"Wants to watch"`, `"Wants to play with a controller"`, ...).
    pub action: String,
    /// Unix seconds when the invite and invited device's access end.
    pub expires: u64,
    /// True when the request arrived from outside the local network.
    pub from_internet: bool,
    /// `"From the internet"` or `"From your network"`.
    pub origin: String,
    /// True when the owner must type the 6-digit code instead of approving with one click.
    pub require_code: bool,
    /// Plain one-sentence explanation when `require_code` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The body of `POST /pairing/approve`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairingApprove {
    pub id: String,
    /// The four digits the new device shows.
    pub pin: String,
}

/// The body of `POST /pairing/deny`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairingDeny {
    pub id: String,
}

/// The answer of an approval once the new device has finished pairing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingApproved {
    pub name: String,
}
