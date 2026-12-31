//! USB devices of a client on the host: whether the host takes them and the
//! one step before it does (`/usb/setup`), `POST /usb/attach`, which brings a
//! device there before the stream starts, and `GET /usb/tunnel`, the byte pipe
//! of one forwarded USB device (feature `usb`).
//!
//! The client asks for a device on the `0x553A` control channel and gets a
//! token back in its `TUNNEL_READY` message. It then opens this path on the
//! mutual-TLS port with `Connection: Upgrade`, [`UPGRADE`] and the token in
//! [`TOKEN_HEADER`], and the host answers `101 Switching Protocols`. After
//! that the bytes are standard USB/IP: the client is the USB/IP server and the
//! host its client.

use serde::{Deserialize, Serialize};

/// What the host speaks about USB devices: 2 adds [`UsbHost`], [`SETUP_PATH`]
/// and the waiting state of `0x553A`; 3 adds [`ATTACH_PATH`]. A host before 2
/// has no [`UsbHost`].
pub const USB_VERSION: u32 = 3;
/// The first [`USB_VERSION`] with [`ATTACH_PATH`].
pub const ATTACH_VERSION: u32 = 3;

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

/// `POST` carries `0x553A` before there is a control stream to carry it: a
/// [`UsbAttach`] in, a [`UsbAttachAnswer`] back. The device belongs to the
/// stream whose launch names the same start, which goes on with it on the control stream.
pub const ATTACH_PATH: &str = "/usb/attach";
/// The `/launch` and `/resume` parameter that names the [`UsbAttach::start`] whose devices the
/// stream goes on with, those that come when it is up already as well.
pub const START_OPTION: &str = "rlUsbStart";
/// Whether `start` may name one: 1 to 32 letters or digits.
pub fn valid_start(start: &str) -> bool {
    (1..=32).contains(&start.len()) && start.bytes().all(|b| b.is_ascii_alphanumeric())
}
/// Seconds a device brought by [`ATTACH_PATH`] stays without a stream or a
/// launch of the device that brought it.
pub const AHEAD_SECS: u64 = 30;

/// The body of [`ATTACH_PATH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbAttach {
    /// Names the start of a stream these devices belong to, picked by the
    /// client ([`valid_start`]) and named in its launch ([`START_OPTION`]). A new
    /// one gives back what an earlier start of the same device left.
    pub start: String,
    /// One `0x553A` message, byte by byte. Without one the host only tells what
    /// it has to say since the last answer.
    #[serde(default)]
    pub message: Option<Vec<u8>>,
}

/// What the host says, in order: `0x553A` messages, byte by byte. Empty once
/// the stream runs, whose control stream carries them then.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbAttachAnswer {
    #[serde(default)]
    pub messages: Vec<Vec<u8>>,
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
