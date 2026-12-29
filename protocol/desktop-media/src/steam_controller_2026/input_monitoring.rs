//! Move the permission decision from the HID worker to the foreground Mac launcher.

use crate::stream::macos_activity::{self, InputMonitoringAccess};
use std::sync::atomic::{AtomicBool, Ordering};

// A stream can drain the one-shot toast before the launcher gets another frame.
static PENDING: AtomicBool = AtomicBool::new(false);
static REQUESTED: AtomicBool = AtomicBool::new(false);

pub(super) fn defer() {
    PENDING.store(true, Ordering::Release);
}

pub fn automatic_offer_pending(controllers_enabled: bool, help_hidden: bool) -> bool {
    should_offer_automatically(&PENDING, controllers_enabled, help_hidden)
}

fn should_offer_automatically(
    pending: &AtomicBool,
    controllers_enabled: bool,
    help_hidden: bool,
) -> bool {
    controllers_enabled && !help_hidden && pending.load(Ordering::Acquire)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Request,
    Settings,
    Granted,
}

fn action(access: InputMonitoringAccess, requested: bool) -> Action {
    match access {
        InputMonitoringAccess::Granted => Action::Granted,
        InputMonitoringAccess::Unknown if !requested => Action::Request,
        _ => Action::Settings,
    }
}

/// Recheck after a stream or another dialog. The user may already have granted access.
pub fn take_action() -> Option<Action> {
    take_pending_action(&PENDING, current_action)
}

fn take_pending_action(pending: &AtomicBool, read: impl FnOnce() -> Action) -> Option<Action> {
    if !pending.swap(false, Ordering::AcqRel) {
        return None;
    }
    Some(read()).filter(|action| *action != Action::Granted)
}

/// Open help on demand and consume any older automatic offer.
pub fn open_manually() -> Action {
    manual_action(&PENDING, current_action)
}

fn manual_action(pending: &AtomicBool, read: impl FnOnce() -> Action) -> Action {
    pending.store(false, Ordering::Release);
    read()
}

fn current_action() -> Action {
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
        assert_eq!(action(Unknown, false), Action::Request);
        assert_eq!(action(Unknown, true), Action::Settings);
        for requested in [false, true] {
            assert_eq!(action(Denied, requested), Action::Settings);
            assert_eq!(action(Granted, requested), Action::Granted);
        }
    }

    #[test]
    fn input_monitoring_hidden_or_disabled_preserves_pending() {
        for pending in [false, true] {
            let deferred = AtomicBool::new(pending);
            for enabled in [false, true] {
                for hidden in [false, true] {
                    assert_eq!(
                        should_offer_automatically(&deferred, enabled, hidden),
                        pending && enabled && !hidden,
                    );
                    assert_eq!(deferred.load(Ordering::Acquire), pending);
                }
            }
        }
    }

    #[test]
    fn input_monitoring_manual_help_consumes_pending_and_always_reports_status() {
        for action in [Action::Request, Action::Settings, Action::Granted] {
            for pending in [false, true] {
                let deferred = AtomicBool::new(pending);
                assert_eq!(
                    manual_action(&deferred, || {
                        assert!(!deferred.load(Ordering::Acquire));
                        action
                    }),
                    action,
                );
                assert_eq!(take_pending_action(&deferred, || unreachable!()), None);
            }
        }
    }

    #[test]
    fn input_monitoring_automatic_offer_consumes_pending_and_omits_granted() {
        for (action, expected) in [
            (Action::Request, Some(Action::Request)),
            (Action::Settings, Some(Action::Settings)),
            (Action::Granted, None),
        ] {
            let deferred = AtomicBool::new(true);
            assert_eq!(take_pending_action(&deferred, || action), expected);
            assert_eq!(take_pending_action(&deferred, || unreachable!()), None);
        }
    }
}
