//! Pure invite error classification, known-PC certificate conflict check, and punched-tunnel
//! address detection shared across Nightjar Android and Desktop.

use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

/// Canonical engine error string for a link that is not a Nightjar invite.
pub const NOT_AN_INVITE: &str = "This is not a Nightjar invite link";
/// Canonical engine error string for an expired invite.
pub const EXPIRED: &str = "This invite has expired. Ask for a new one.";
/// Canonical engine error string for an invite refused by the host.
pub const REFUSED: &str = "The PC did not accept this invite: it was already used, taken back or has expired. Ask for a new one.";
/// Canonical engine error string when the PC owner declined or did not answer the invite request.
pub const DECLINED: &str =
    "The PC owner didn’t let this device in, or the request timed out. Ask them to try again.";
/// Canonical engine error string for an invite link from a newer Nightjar version.
pub const NEWER_VERSION: &str = "Update Nightjar to open this invite.";
/// Canonical engine error string when internet play is disabled on the client.
pub const INTERNET_OFF: &str =
    "Turn on Play over the internet in Nightjar's settings, then open the invite again.";
/// Canonical error string when an invite names a known PC paired with another certificate.
pub const KNOWN_PC: &str =
    "This invite is for a PC that is already on your list with another certificate.";

/// Around the PC's own words in the engine's error string for an invite it refused.
const PC_SAYS: (&str, &str) = ("The PC says: “", "”");

/// The engine's error string for an invite the PC refused for `reason`, the text of a
/// [`PcReason`](super::PcReason): always a quote, as anyone can write it.
pub fn invite_refused_because(reason: &str) -> String {
    format!("{}{reason}{}", PC_SAYS.0, PC_SAYS.1)
}

/// The PC's own words in an engine error string, for a client to quote in its language.
pub fn invite_pc_reason(msg: &str) -> Option<&str> {
    msg.strip_prefix(PC_SAYS.0)?.strip_suffix(PC_SAYS.1)
}

/// Typed invite error category mapped to localized strings by each client UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InviteErrorKind {
    NotAnInvite = 0,
    Expired = 1,
    Refused = 2,
    InternetOff = 3,
    KnownPc = 4,
    Other = 5,
    /// The PC's own words, see [`invite_pc_reason`].
    PcSays = 6,
    Declined = 7,
    NewerVersion = 8,
}

/// Classifies an invite error message into a known [`InviteErrorKind`].
pub fn classify_invite_error(msg: &str) -> InviteErrorKind {
    match msg {
        NOT_AN_INVITE => InviteErrorKind::NotAnInvite,
        EXPIRED => InviteErrorKind::Expired,
        REFUSED => InviteErrorKind::Refused,
        INTERNET_OFF => InviteErrorKind::InternetOff,
        KNOWN_PC => InviteErrorKind::KnownPc,
        DECLINED => InviteErrorKind::Declined,
        NEWER_VERSION => InviteErrorKind::NewerVersion,
        _ if invite_pc_reason(msg).is_some() => InviteErrorKind::PcSays,
        _ => InviteErrorKind::Other,
    }
}

/// Whether an invite names a known PC that is already paired with a certificate whose SHA-256
/// differs from `link_fp_sha256`.
pub fn invite_claims_known_pc(
    existing_cert_sha256: Option<[u8; 32]>,
    link_fp_sha256: [u8; 32],
) -> bool {
    existing_cert_sha256.is_some_and(|pinned| pinned != link_fp_sha256)
}

/// Whether `ip` is the loopback endpoint of an internet play tunnel (`127.78.x.y`).
pub fn is_tunnel_address(ip: &str) -> bool {
    ip.trim()
        .parse::<Ipv4Addr>()
        .is_ok_and(|addr| addr.octets()[..2] == [127, 78])
}
