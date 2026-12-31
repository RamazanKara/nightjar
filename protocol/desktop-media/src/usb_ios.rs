//! Stub USB forwarding module for iPhone, iPad and Apple TV, where raw USB device access (IOKit
//! USB / libusb) is unavailable to sandboxed applications. Matches the public surface of `usb.rs`.

use std::sync::Arc;

use nightjar_core::http::native_api::usb::UsbHostState;
use nightjar_core::http::{Availability, HostCapabilities, NativeCapabilities};
use nightjar_core::usb::{Attachment, Forwarder, Phase, UsbDevice, UsbMessage};

/// Formats a `vid:pid` identifier matching Android/Desktop `usb_auto` entries.
pub fn auto_key(vid: u16, pid: u16) -> String {
    format!("{vid:04x}:{pid:04x}")
}

/// Why a plugged-in USB device cannot be forwarded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    NoWinUsb(String),
}

impl Blocked {
    pub fn message(&self) -> String {
        match self {
            Self::NoWinUsb(driver) => driver.clone(),
        }
    }
}

/// Windows usbipd-win offer state (unused on iOS).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UsbipdOffer {
    #[default]
    NotApplicable,
    NotInstalled,
    Ready,
    Shared,
}

impl UsbipdOffer {
    pub fn available(self) -> bool {
        false
    }

    pub fn is_shared(self) -> bool {
        false
    }
}

/// A local USB device entry (always empty on iOS).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    pub busid: String,
    pub vid: u16,
    pub pid: u16,
    pub name: String,
    pub blocked: Option<Blocked>,
    pub kernel: bool,
    pub usbipd: UsbipdOffer,
}

impl Local {
    pub fn can_auto(&self, _already_auto: bool) -> bool {
        false
    }
}

pub fn blocked_message(_local: &Local) -> Option<String> {
    None
}

pub fn ports_of(_busid: &str) -> Vec<u8> {
    Vec::new()
}

pub fn busid(bus: u8, ports: &[u8]) -> String {
    if ports.is_empty() {
        bus.to_string()
    } else {
        let chain = ports.iter().map(u8::to_string).collect::<Vec<_>>().join(".");
        format!("{bus}-{chain}")
    }
}

pub fn list() -> Result<Vec<Local>, String> {
    Ok(Vec::new())
}

pub fn open(_local: &Local, _by_hand: bool) -> Result<Arc<dyn UsbDevice>, String> {
    Err("USB forwarding is not available on iOS.".into())
}

/// No-op USB panel on iOS.
pub struct Panel {
    forwarder: Arc<Forwarder>,
    pub auto_enabled: bool,
    pub error: Option<String>,
}

impl Panel {
    pub fn new(forwarder: Forwarder, _auto_enabled: bool, _auto: Vec<String>, _ignored: Vec<String>) -> Self {
        Self {
            forwarder: Arc::new(forwarder),
            auto_enabled: false,
            error: None,
        }
    }

    pub fn is_opening(&self, _local: &Local) -> bool {
        false
    }

    pub fn local(&mut self) -> &[Local] {
        &[]
    }

    pub fn refresh(&mut self) {}

    pub fn attachments(&self) -> Vec<Attachment> {
        Vec::new()
    }

    pub fn active(&self, _local: &Local) -> Option<Attachment> {
        None
    }

    pub fn active_busid(&self, _busid: &str) -> bool {
        false
    }

    pub fn take_opening_failed(&mut self) -> Option<String> {
        None
    }

    pub fn take_notice(&mut self) -> Option<String> {
        None
    }

    pub fn attach_busid(&mut self, _busid: &str) {}
    pub fn set_auto_busid(&mut self, _busid: &str, _on: bool) {}
    pub fn set_ignored_busid(&mut self, _busid: &str, _on: bool) {}
    pub fn attach_usbipd_busid(&mut self, _busid: &str) {}
    pub fn attach(&mut self, _local: &Local) {}

    pub fn is_auto(&self, _local: &Local) -> bool {
        false
    }

    pub fn is_ignored(&self, _local: &Local) -> bool {
        false
    }

    pub fn set_auto(&mut self, _local: &Local, _on: bool) {}
    pub fn set_ignored(&mut self, _local: &Local, _on: bool) {}

    pub fn take_auto_change(&mut self) -> Option<Vec<String>> {
        None
    }

    pub fn take_ignored_change(&mut self) -> Option<Vec<String>> {
        None
    }

    pub fn usbipd_left(&mut self) -> (usize, bool) {
        (0, false)
    }

    pub fn give_back_usbipd(&mut self) {}

    pub fn helper_installed(&self) -> (bool, bool) {
        (false, false)
    }

    pub fn remove_helper(&mut self) {}

    pub fn detach(&mut self, _request_id: u32) {}

    #[must_use]
    pub fn on_message(&self, _message: UsbMessage) -> Option<Attachment> {
        None
    }

    pub fn open_again(&self, _waited: Attachment) {}
}

impl Drop for Panel {
    fn drop(&mut self) {
        self.forwarder.end();
    }
}

/// What the PC says about USB devices from here: never asked, as none leaves these devices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    pub availability: Availability,
    pub state: Option<UsbHostState>,
}

impl Offer {
    pub const NONE: Self = Self {
        availability: Availability::Unsupported(None),
        state: None,
    };
}

pub fn offer(
    _caps: &HostCapabilities,
    _native: Option<Result<NativeCapabilities, String>>,
) -> Offer {
    Offer::NONE
}

/// Nothing to say about a feature these devices don't have.
pub fn refusal(_offer: Offer) -> Option<&'static str> {
    None
}

pub fn phase_label(_phase: &Phase) -> String {
    String::new()
}

pub fn phase_failed(_phase: &Phase) -> bool {
    false
}
