//! Paired Auto checks use the stream's video UDP port, including through a
//! port forward. Only a client that echoed the challenge at this address gets
//! data. None of these datagrams is a GameStream ping or a stream control.
use serde::{Deserialize, Serialize};
use std::time::Duration;

pub const PATH: &str = "session/auto-rate-check";
pub const FRESH: Duration = Duration::from_secs(60);
pub const RATE: std::ops::RangeInclusive<u32> = 4_000..=200_000;
pub const MOBILE_MAX_KBPS: u32 = 32_000;
/// Wire bytes per datagram, including Ethernet, IP and UDP.
pub const WIRE: u32 = 1200;
pub const DURATION_US: u32 = 230_000;
pub const MAX_LATE_US: u32 = 6_000;

/// The rate for conventional Auto, including all stream overhead.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub wanted_kbps: u32,
    #[serde(default)]
    pub link_mbps: u32,
}

/// Single use, valid only from the same paired device and route.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub port: u16,
    pub ticket: String,
    pub kbps: u32,
}

impl Offer {
    pub fn token(&self) -> Option<u128> {
        (self.port != 0 && RATE.contains(&self.kbps) && self.ticket.len() == 32)
            .then(|| u128::from_str_radix(&self.ticket, 16).ok())?
    }

    pub fn launch_value(&self) -> String {
        format!("{}:{}:{}", self.port, self.kbps, self.ticket)
    }

    pub fn from_launch(value: &str) -> Option<Self> {
        let (port, rest) = value.split_once(':')?;
        let (kbps, ticket) = rest.split_once(':')?;
        let offer = Self {
            port: port.parse().ok()?,
            kbps: kbps.parse().ok()?,
            ticket: ticket.into(),
        };
        offer.token()?;
        Some(offer)
    }

    pub fn packets(&self) -> u32 {
        (u64::from(self.kbps) * u64::from(DURATION_US) / u64::from(WIRE * 8_000)) as u32
    }

    pub fn sent_us(&self, sequence: u32) -> u32 {
        (u64::from(sequence) * u64::from(WIRE * 8_000) / u64::from(self.kbps.max(1))) as u32
    }
}

pub const HEADER: usize = 29;
const MAGIC: &[u8; 4] = b"\0NJ\x01";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    Hello,
    Challenge(u64),
    Start(u64),
    Packet {
        sequence: u32,
        sent_us: u32,
    },
    /// Zero means the requested rate fits. Otherwise the measured wire kbps.
    Report(u32),
    Cancel,
}

impl Message {
    pub fn encode(self, token: u128) -> [u8; HEADER] {
        let (kind, value) = match self {
            Self::Hello => (0, 0),
            Self::Challenge(n) => (1, n),
            Self::Start(n) => (2, n),
            Self::Packet { sequence, sent_us } => {
                (3, (u64::from(sequence) << 32) | u64::from(sent_us))
            }
            Self::Report(n) => (4, u64::from(n)),
            Self::Cancel => (5, 0),
        };
        let mut bytes = [0; HEADER];
        bytes[..4].copy_from_slice(MAGIC);
        bytes[4..20].copy_from_slice(&token.to_be_bytes());
        bytes[20] = kind;
        bytes[21..].copy_from_slice(&value.to_be_bytes());
        bytes
    }

    pub fn decode(bytes: &[u8]) -> Option<(u128, Self)> {
        if bytes.len() < HEADER || !bytes.starts_with(MAGIC) {
            return None;
        }
        let token = u128::from_be_bytes(bytes[4..20].try_into().ok()?);
        let value = u64::from_be_bytes(bytes[21..HEADER].try_into().ok()?);
        let message = match bytes[20] {
            0 => Self::Hello,
            1 => Self::Challenge(value),
            2 => Self::Start(value),
            3 => Self::Packet {
                sequence: (value >> 32) as u32,
                sent_us: value as u32,
            },
            4 => Self::Report(value.try_into().ok()?),
            5 => Self::Cancel,
            _ => return None,
        };
        Some((token, message))
    }
}

pub fn payload(address: std::net::IpAddr) -> usize {
    WIRE as usize
        - if address.to_canonical().is_ipv4() {
            66
        } else {
            86
        }
}
