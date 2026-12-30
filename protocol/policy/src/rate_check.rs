//! The conventional Auto budget and the path selected by the platform.
//! Neither a path identifier nor a previous stream's bitrate goes on the wire.

use serde::{Deserialize, Serialize};

mod observe;
pub use observe::{Answer, Observation};

/// A fresh Auto stream on this device. The caller excludes capped, manual,
/// auxiliary and PyroWave streams and honors data-saving settings.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutoRate {
    /// Total negotiated budget, before the host reserves audio, FEC and framing.
    pub wanted_kbps: u32,
    /// Opaque local key for this PC, route and network. Empty when unknown.
    pub path: String,
    /// A remote route, including a VPN or mobile network.
    pub remote: bool,
    /// Uncapped cellular. Only a launch can ask to measure this path.
    pub mobile: bool,
    /// The client port speed that the stream will signal, zero if absent.
    pub link_mbps: u32,
}
