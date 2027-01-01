//! Operations a running session exposes to application and media threads.
//! Socket and transport state stay on the driver's handle.

use std::time::Duration;

use super::{ClientMessage, ConnectionStatus, HdrMetadata, SendError, driver};
use crate::input::InputQueue;

#[derive(Clone)]
pub struct ControlHandle(driver::ControlHandle);

impl From<driver::ControlHandle> for ControlHandle {
    fn from(driver: driver::ControlHandle) -> Self {
        Self(driver)
    }
}

impl ControlHandle {
    pub fn send(&self, message: ClientMessage) -> Result<(), SendError> {
        self.0.send(message)
    }

    pub fn with_input<R>(&self, f: impl FnOnce(&mut InputQueue) -> R) -> R {
        self.0.with_input(f)
    }

    pub fn request_idr_frame(&self) {
        self.0.with_session(|s| s.request_idr_frame());
    }

    pub fn send_clock_sync_probe(&self, client_us: u64) -> Result<u32, SendError> {
        self.0.with_session(|s| s.send_clock_sync_probe(client_us))
    }

    pub fn send_capture_clock_probe(&self, client_us: u64) -> Result<(), SendError> {
        self.0
            .with_session(|s| s.send_capture_clock_probe(client_us))
    }

    pub fn hdr(&self) -> (bool, Option<HdrMetadata>) {
        self.0
            .with_session_quiet(|s| (s.hdr_enabled(), s.hdr_metadata()))
    }

    pub fn connection_status(&self) -> ConnectionStatus {
        self.0.with_session_quiet(|s| s.connection_status())
    }

    pub fn round_trip_time(&self) -> Option<(Duration, Duration)> {
        self.0.round_trip_time()
    }

    pub fn said_goodbye(&self) -> bool {
        self.0.said_goodbye()
    }

    pub fn gave_up(&self) -> bool {
        self.0.gave_up()
    }

    pub fn contact_lost(&self) -> bool {
        self.0.contact_lost()
    }

    pub fn stop(&self) {
        self.0.stop()
    }
}
