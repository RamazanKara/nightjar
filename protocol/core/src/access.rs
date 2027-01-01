//! Reliable, ordered notices for the lifetime of this device's pairing.
//! The grant word is reserved. A notice never grants a right.
pub const ACCESS_UPDATE_MESSAGE_TYPE: u16 = 0x5556;
/// Sent only to the same TLS client certificate after its deadline.
pub const ENDED_REASON: &str = "Your access to this PC has ended.";
pub const SERVERINFO_FIELD: &str = "AccessNoticeVersion";
pub const SERVERINFO_VERSION: u8 = 1;
pub const LAUNCH_PARAMETER: &str = "rlAccessNotice";
pub const WARNING_SECONDS: u32 = 300;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    Ending(u32),
    Ended,
}

impl Notice {
    pub fn encode(self) -> [u8; 10] {
        let mut bytes = [0; 10];
        bytes[0] = 1;
        match self {
            Self::Ending(seconds) => {
                bytes[1..5].copy_from_slice(&seconds.to_le_bytes());
                bytes[9] = 1;
            }
            Self::Ended => bytes[9] = 3,
        }
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 10 || bytes[0] != 1 {
            return None;
        }
        let seconds = u32::from_le_bytes(bytes[1..5].try_into().ok()?);
        match (bytes[9], seconds) {
            (1, 1..=WARNING_SECONDS) => Some(Self::Ending(seconds)),
            (3, 0) => Some(Self::Ended),
            _ => None,
        }
    }
}
