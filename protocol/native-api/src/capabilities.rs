//! `GET /capabilities`.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// The version of the path that answered.
    pub api_version: u32,
    pub host: HostInfo,
    /// Features available to the caller. Recheck when grants or attachments change.
    pub features: Vec<String>,
    /// The calling device's permissions.
    pub permissions: Permissions,
    /// Whether the PC takes USB devices from the calling device, and what is
    /// missing. Omitted by hosts that never do and by older ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usb: Option<crate::usb::UsbHost>,
    /// Active physical monitor privacy curtain modes this host can show
    /// (for example `["blank"]` on a Mac and `["blank", "poster"]` on Windows
    /// and Linux). Omitted when the caller cannot access the privacy curtain,
    /// or by older hosts (which offer both when [`crate::feature::PRIVACY_CURTAIN`]
    /// is listed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privacy_curtain_modes: Option<Vec<crate::privacy_curtain::PrivacyCurtainMode>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    pub name: String,
    pub version: String,
    pub unique_id: String,
    /// Host operating system description (e.g. `"Windows 11 24H2 (26100.3476)"`).
    /// Omitted by older or third-party hosts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// Primary hardware GPU adapter name. Omitted by older or third-party hosts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<String>,
    /// Primary GPU driver version string. Omitted by older or third-party hosts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_driver: Option<String>,
    /// Optional host build git commit hash. Omitted when unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_commit: Option<String>,
    /// Lowercase hex SHA-256 of the host Web Console's leaf TLS certificate (port 47990),
    /// which is distinct from the pairing identity certificate on port 47984. Omitted by older hosts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub console_cert_sha256: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Permissions {
    pub list: bool,
    pub view: bool,
    pub launch: bool,
    pub host_control: bool,
    /// Upload files (device bit `1 << 18`). Missing from hosts before file
    /// transfer, which then reads as not granted.
    #[serde(default)]
    pub file_upload: bool,
    /// Download files (device bit `1 << 19`).
    #[serde(default)]
    pub file_download: bool,
    /// The device may attach USB devices: its own `allow_usb` flag, and without one, on the
    /// owner's own devices, Keyboard together with Mouse. Missing from hosts before 3.0, which
    /// then reads as not granted.
    #[serde(default)]
    pub usb: bool,
    /// The device has at least one shared folder grant (`shared_folders`).
    /// Missing from hosts before 3.0, which then reads as not granted.
    #[serde(default)]
    pub shared_folders: bool,
    /// The device may join other devices' co-op sessions: its own `coop_join`
    /// flag, never a permission bit. Missing from hosts before 3.0, which then
    /// reads as not granted.
    #[serde(default)]
    pub coop_join: bool,
    /// The device may restart and shut down the PC: its own
    /// `allow_restart_shutdown` flag, never a permission bit. Missing from
    /// older hosts, which then reads as not granted.
    #[serde(default)]
    pub restart_shutdown: bool,
    /// The device holds "Approve new devices": its own `pairing_approve` flag,
    /// which allows the `/pairing` routes and nothing else. Host control allows
    /// them too. Missing from older hosts, which then reads as not granted.
    #[serde(default)]
    pub pairing_approve: bool,
    /// The device may put the PC to sleep or hibernate it: its own `allow_sleep`
    /// flag, never a permission bit. Missing from older hosts, which then reads
    /// as not granted.
    #[serde(default)]
    pub sleep: bool,
}
