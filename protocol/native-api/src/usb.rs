//! USB devices of a client on the host: whether the host takes them and the
//! one step before it does (`/usb/setup`), and `GET /usb/tunnel`, the byte
//! pipe of one forwarded USB device (feature `usb`).
//!
//! The client asks for a device on the `0x553A` control channel and gets a
//! token back in its `TUNNEL_READY` message. It then opens this path on the
//! mutual-TLS port with `Connection: Upgrade`, [`UPGRADE`] and the token in
//! [`TOKEN_HEADER`], and the host answers `101 Switching Protocols`. After
//! that the bytes are standard USB/IP: the client is the USB/IP server and the
//! host its client.

use serde::{Deserialize, Serialize};

/// What the host speaks about USB devices: 2 adds [`UsbHost`], [`SETUP_PATH`]
/// and the waiting state of `0x553A`. A host before that has no [`UsbHost`].
pub const USB_VERSION: u32 = 2;

/// `GET` tells where the PC stands, `POST` with an empty body starts the one
/// fixed installation. Both answer with a [`UsbSetup`].
pub const SETUP_PATH: &str = "/usb/setup";

/// Whether the PC takes USB devices from the calling device now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsbHostState {
    Ready,
    /// One press of Set up away, from this device or in the console.
    NeedsSetup,
    /// The driver is being installed.
    SettingUp,
    /// Set up is done; the PC has to restart once before it works.
    NeedsRestart,
    /// The PC's administrator has to install the driver (Linux).
    NeedsAdministrator,
    /// The owner turned USB devices off in the console.
    Off,
    /// This device may not use USB devices on the PC.
    NotAllowed,
    /// A state from a newer host.
    #[default]
    #[serde(other)]
    Unknown,
}

/// USB in the capabilities. None from hosts that take no USB devices (macOS)
/// and from ones before version 2.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbHost {
    /// [`USB_VERSION`] of the host.
    pub version: u32,
    pub state: UsbHostState,
}

/// The answer of [`SETUP_PATH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbSetup {
    pub state: UsbHostState,
    /// Why the last installation failed.
    #[serde(default)]
    pub error: Option<String>,
}

/// Path under [`crate::PREFIX`].
pub const TUNNEL_PATH: &str = "/usb/tunnel";
/// The `Upgrade` header value.
pub const UPGRADE: &str = "rubylight-usbip/1";
/// The header carrying the token, as 32 lowercase hex digits.
pub const TOKEN_HEADER: &str = "X-Rubylight-Usb-Token";
/// Bytes in a token before hex encoding.
pub const TOKEN_BYTES: usize = 16;
/// Seconds a token stays usable. A token works once, for the device whose
/// certificate asked for it.
pub const TOKEN_TTL_SECS: u64 = 30;
