//! Paired PC timings and fixed, client-clocked short form of /pyrowave-udp-probe.
use serde::{Deserialize, Serialize};

pub const BURSTS: usize = 24;
pub const PACKETS: usize = 48;
pub const BYTES: usize = 1440;
pub const TOKEN: usize = 32;
pub const LIMIT_MS: u64 = 500;
pub const MODES: usize = 32;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Facts {
    pub fingerprint: String,
    pub encoders: Vec<Encoder>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Encoder {
    pub codec: Codec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub encode_p95_us: u32,
    pub max_kbps: u32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    H264,
    Hevc,
    Av1,
    #[serde(other)]
    Unknown,
}
