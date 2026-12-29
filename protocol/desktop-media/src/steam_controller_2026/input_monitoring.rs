//! Move the permission decision from the HID worker to the foreground Mac launcher.

use crate::stream::macos_activity::{self, InputMonitoringAccess};
use std::sync::atomic::{AtomicBool, Ordering};

// A stream can drain the one-shot toast before the launcher gets another frame.
static PENDING: AtomicBool = AtomicBool::new(false);
static REQUESTED: AtomicBool = AtomicBool::new(false);

pub(super) fn defer() {
    PENDING.store(true, Ordering::Release);
}

pub fn pending() -> bool {
    PENDING.load(Ordering::Acquire)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Request,
    Settings,
}

fn action(access: InputMonitoringAccess, requested: bool) -> Option<Action> {
    match access {
        InputMonitoringAccess::Granted => None,
        InputMonitoringAccess::Unknown if !requested => Some(Action::Request),
        _ => Some(Action::Settings),
    }
}

/// Recheck after a stream or another dialog. The user may already have granted access.
pub fn take_action() -> Option<Action> {
    if !PENDING.swap(false, Ordering::AcqRel) {
        return None;
    }
    action(
        macos_activity::input_monitoring_access(),
        REQUESTED.load(Ordering::Acquire),
    )
}

/// Only an explicit button press may ask macOS. A request can return before the user answers.
pub fn request() {
    if macos_activity::input_monitoring_access() == InputMonitoringAccess::Unknown
        && !REQUESTED.swap(true, Ordering::AcqRel)
    {
        let _ = macos_activity::request_input_monitoring_access();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_monitoring_only_offers_a_first_request_for_unknown_access() {
        use InputMonitoringAccess::*;
        assert_eq!(action(Unknown, false), Some(Action::Request));
        assert_eq!(action(Unknown, true), Some(Action::Settings));
        for requested in [false, true] {
            assert_eq!(action(Denied, requested), Some(Action::Settings));
            assert_eq!(action(Granted, requested), None);
        }
    }
}
