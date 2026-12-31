//! USB devices on iPhone, iPad and Apple TV, where no app reaches them: the surface of `usb.rs` that
//! the stream and the app name, with nothing behind it.

use nightjar_core::http::native_api::usb::UsbHostState;
use nightjar_core::http::{Availability, HostCapabilities, HostClient, NativeCapabilities};
use nightjar_core::session::Session;
use nightjar_core::usb::{Attachment, Forwarder, UsbMessage};
use nightjar_policy::usb_devices::{Answers, Kind, Stand};
use std::sync::Arc;
use std::time::Instant;

use crate::config::Settings;

/// A device plugged in here. There is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Local {
    pub busid: String,
    pub vid: u16,
    pub pid: u16,
}

pub fn is_controller(_vid: u16, _pid: u16) -> bool {
    false
}

/// What the PC says about USB devices from here. Nothing asks it.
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

pub fn refusal(_offer: Offer) -> Option<&'static str> {
    None
}

/// Whether the PC takes devices from here before a launch. There are none to take.
pub fn takes_ahead(_native: Option<&NativeCapabilities>) -> bool {
    false
}

/// A device that comes along with a stream. There is none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coming {
    pub busid: String,
    pub name: String,
    pub asks: bool,
}

/// What a launch brings to the PC: nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Along {
    pub devices: Vec<Coming>,
    pub once: Vec<String>,
}

/// Never made: no PC's offer is taken up here.
pub struct Panel {
    forwarder: Forwarder,
    pub error: Option<String>,
    pub auto_enabled: bool,
}

impl Panel {
    pub fn new(
        forwarder: Forwarder,
        auto_enabled: bool,
        _auto: Vec<String>,
        _ignored: Vec<String>,
    ) -> Self {
        Self {
            forwarder,
            error: None,
            auto_enabled,
        }
    }

    pub fn ahead(
        _host: &Arc<HostClient>,
        _start: &str,
        _native: Option<&NativeCapabilities>,
        _settings: &Settings,
        _along: &Along,
    ) -> Option<Self> {
        None
    }

    pub fn settle(
        &self,
        _coming: &[Coming],
        _began: Instant,
        _stop: &dyn Fn() -> bool,
    ) -> Vec<String> {
        Vec::new()
    }

    pub fn join(&self, _session: &Session) {}

    pub fn bring_once(&mut self, _once: Vec<String>) {}

    pub fn attachments(&self) -> Vec<Attachment> {
        Vec::new()
    }

    pub fn take_opening_error(&mut self) -> Option<String> {
        None
    }

    pub fn stand(&self, _busid: &str) -> (Stand, Option<String>) {
        (Stand::Here, None)
    }

    pub fn answers(&self, _key: &str) -> Answers {
        Answers::default()
    }

    pub fn found(&mut self, _local: Vec<Local>) {}
    pub fn use_on_pc(&mut self, _busid: &str, _kind: Kind) {}
    pub fn keep_here(&mut self, _busid: &str, _kind: Kind) {}
    pub fn bring_along(&mut self, _busid: &str, _kind: Kind, _on: bool) {}
    pub fn give_back(&mut self, _busid: &str) {}

    pub fn take_notice(&mut self) -> Option<String> {
        None
    }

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

pub mod plugged {
    //! No device is ever plugged in here.

    use nightjar_policy::usb_devices::Facts;

    use super::Local;

    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Found {
        pub local: Local,
        pub facts: Facts,
        pub needs: Option<String>,
        pub asks: Option<String>,
    }

    pub struct Watch;

    impl Watch {
        pub fn start(_waker: crate::hosts::Waker) -> Self {
            Self
        }

        pub fn set_on(&mut self, _on: bool) {}

        pub fn look(&self) {}

        pub fn news(&self) -> Option<Vec<Found>> {
            None
        }
    }

    pub fn prepare(_local: &Local) -> Result<(), String> {
        Ok(())
    }
}
