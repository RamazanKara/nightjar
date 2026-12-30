//! A reliable nudge to refresh GET /session/guests. No names or permissions travel here.
//! The client reads once on start, so changes before it connected need no replay.

pub const GUESTS_CHANGED_MESSAGE_TYPE: u16 = 0x555F;
pub const SERVERINFO_FIELD: &str = "GuestsChangedVersion";
pub const SERVERINFO_VERSION: u8 = 1;
pub const LAUNCH_PARAMETER: &str = "rlGuestsChanged";
pub const NOTICE: [u8; 1] = [1];

/// Version 1 has no fields. Allow later senders to append some.
pub fn decode(bytes: &[u8]) -> bool {
    bytes.starts_with(&NOTICE)
}
