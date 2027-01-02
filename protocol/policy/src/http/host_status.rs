//! What a host says about itself, whatever protocol it was asked over. The host list, the checks
//! before a start and the launch decisions read only this.

use serde::{Deserialize, Serialize};

use super::capabilities::HostCapabilities;

/// The host's reported operating system (`<HostPlatform>` from Vibepollo 2.23.1 / Vibeshine 2.25.1
/// and Rubylight 7.4.0+), used to tailor OS-specific shortcut key labels and built-in chords.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostPlatform {
    Windows,
    Linux,
    MacOs,
    #[default]
    #[serde(other)]
    Unknown,
}

impl HostPlatform {
    /// Parses `<HostPlatform>` text (case-insensitive, trimmed).
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
            Some("windows" | "win32" | "win") => Self::Windows,
            Some("linux") => Self::Linux,
            Some("macos" | "darwin" | "osx") => Self::MacOs,
            _ => Self::Unknown,
        }
    }

    /// Canonical wire/JSON token (`"windows"`, `"linux"`, `"macos"`, or `"unknown"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::MacOs => "macos",
            Self::Unknown => "unknown",
        }
    }
}

/// What a host said about itself: who it is, what it runs and what it offers. The side that asked
/// fills it; today that is Moonlight's `/serverinfo` ([`HostStatus::parse`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostStatus {
    /// What only the protocol the host was asked over needs.
    pub protocol: HostProtocol,
    /// "UNKNOWN" when the host sends none.
    pub hostname: String,
    /// Operating system advertised in `<HostPlatform>` (`Unknown` when absent).
    pub host_platform: HostPlatform,
    pub unique_id: String,
    pub gpu_type: Option<String>,
    pub https_port: u16,
    /// Sunshine's dynamic HTTP WAN port; the queried port when absent.
    pub external_port: u16,
    pub mac_address: Option<String>,
    /// Peer of the pinned HTTPS reply, independent of the host's advertised LocalIP.
    pub connected_peer: Option<std::net::SocketAddr>,
    pub local_ip: Option<String>,
    pub external_ip: Option<String>,
    pub paired: bool,
    /// The host reports no session ("..._SERVER_FREE"); an unknown state is not idle.
    pub session_idle: bool,
    /// Zero unless the host is busy (GFE keeps `currentgame` set after a game ends).
    pub current_game: i32,
    pub current_game_uuid: Option<String>,
    /// The video formats the host says it encodes, as Moonlight's `SCM_*` bits.
    pub server_codec_mode_support: u32,
    pub max_luma_pixels_h264: u64,
    pub max_luma_pixels_hevc: u64,
    /// Apollo-family client permissions; None when the host reports none.
    pub permission: Option<u32>,
    /// Server command names by wire index; empty names keep their index.
    pub server_commands: Vec<String>,
    pub encoder_bitrate_supported: bool,
    pub encoder_bitrate_kbps: u32,
    pub initial_encoder_bitrate_kbps: u32,
    pub frame_limiter_enabled: bool,
    pub virtual_display_frame_limiter_enabled: bool,
    pub frame_limiter_fps_limit_millihz: u32,
    pub pyrowave_host_link_mbps: u32,
    pub pyrowave_bandwidth_probe_bytes: u32,
    /// The host serves Vibeshine's UDP burst probe with handshake and wire budget.
    pub pyrowave_burst_probe: bool,
    pub pyrowave_critical_fec_percentage: u32,
    pub pyrowave_min_parity_shards: u32,
    /// The packed full chroma modes the host offers (Rubylight's `Packed444Modes`,
    /// [`crate::full_chroma`]); None when it does not say.
    pub packed444_modes: Option<u8>,
    pub capabilities: HostCapabilities,
    /// Why this device's latest stream on the host failed, in the host's words (Rubylight's
    /// `RustHostLastFailure`); `None` when it does not say.
    pub last_failure: Option<String>,
    /// The host's private-network online counter; a change asks the device to read its addresses again.
    pub private_networks_epoch: u64,
    /// System VPN addresses reported by a paired host (`VpnAddresses`); `None` when the host
    /// did not send the field (older host, unpaired, guest, or invited friend).
    pub vpn_addresses: Option<Vec<String>>,
}

/// The protocol a [`HostStatus`] came over, with what only that protocol's side reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostProtocol {
    GameStream(GameStreamHost),
}

/// The parts of a `/serverinfo` reply only the Moonlight side and its callers use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameStreamHost {
    /// The reply as received, for callers that cache it.
    pub raw: String,
    pub app_version: Option<String>,
    pub gfe_version: Option<String>,
    pub state: String,
}

impl HostStatus {
    /// What `/serverinfo` said beside the shared fields.
    pub fn game_stream(&self) -> &GameStreamHost {
        let HostProtocol::GameStream(host) = &self.protocol;
        host
    }

    /// The codec support to negotiate with (PyroWave bits only from a PyroWave host).
    pub fn trusted_codec_mode_support(&self) -> u32 {
        self.capabilities
            .trusted_codec_mode_support(self.server_codec_mode_support)
    }
}
