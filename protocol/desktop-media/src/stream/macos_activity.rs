//! macOS `NSProcessInfo` latency-critical activity guard inhibiting App Nap and timer
//! coalescing while a stream is active (nightjar#274).

use std::ffi::c_void;

unsafe extern "C" {
    fn nj_begin_latency_activity() -> *mut c_void;
    fn nj_end_latency_activity(token: *mut c_void);
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn nj_macos_input_monitoring_access() -> i32;
    fn nj_macos_request_input_monitoring_access() -> bool;
    fn nj_macos_microphone_status() -> i32;
    fn nj_macos_request_microphone_access() -> i32;
    fn nj_macos_install_lock_observers(callback: extern "C" fn(i32));
    fn nj_macos_remove_lock_observers();
}

/// macOS Input Monitoring TCC state (`IOHIDCheckAccess`): Granted (0), Denied (1), Unknown (2).
/// Unknown is not Denied: the user has not been asked yet (or the answer is not known), so
/// callers explain first and may still prompt; Denied means the prompt is spent.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputMonitoringAccess {
    Granted,
    Denied,
    Unknown,
}

#[cfg(target_os = "macos")]
impl InputMonitoringAccess {
    pub(crate) fn from_raw(raw: i32) -> Self {
        match raw {
            1 => Self::Denied,
            2 => Self::Unknown,
            _ => Self::Granted,
        }
    }

    pub(crate) fn is_denied(self) -> bool {
        self == Self::Denied
    }
}

/// The current Input Monitoring state (see [`InputMonitoringAccess`]).
#[cfg(target_os = "macos")]
pub(crate) fn input_monitoring_access() -> InputMonitoringAccess {
    // SAFETY: plain IOKit query (`IOHIDCheckAccess(kIOHIDRequestTypeListenEvent)`).
    InputMonitoringAccess::from_raw(unsafe { nj_macos_input_monitoring_access() })
}

/// Returns `true` when macOS reports Input Monitoring (`kIOHIDRequestTypeListenEvent`) is
/// not granted (`kIOHIDAccessTypeGranted == 0`, `Denied == 1`, `Unknown == 2`).
#[cfg(target_os = "macos")]
pub(crate) fn input_monitoring_missing() -> bool {
    input_monitoring_access() != InputMonitoringAccess::Granted
}

/// macOS microphone TCC state (`AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio`):
/// 0 notDetermined, 1 restricted, 2 denied, 3 authorized.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MicrophoneAccess {
    NotDetermined,
    Restricted,
    Denied,
    Authorized,
}

#[cfg(target_os = "macos")]
impl MicrophoneAccess {
    pub(crate) fn from_raw(raw: i32) -> Self {
        match raw {
            1 => Self::Restricted,
            2 => Self::Denied,
            3 => Self::Authorized,
            _ => Self::NotDetermined,
        }
    }

    /// Whether opening the microphone cannot work until the user acts in Settings.
    pub(crate) fn is_blocked(self) -> bool {
        matches!(self, Self::Denied | Self::Restricted)
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn microphone_access() -> MicrophoneAccess {
    // SAFETY: plain AVFoundation query, no prompt.
    MicrophoneAccess::from_raw(unsafe { nj_macos_microphone_status() })
}

/// Asks for microphone access (prompting when notDetermined, bounded wait in the bridge) and
/// returns the resulting state.
#[cfg(target_os = "macos")]
pub(crate) fn request_microphone_access() -> MicrophoneAccess {
    // SAFETY: AVFoundation request; the bridge bounds the wait and returns a status.
    MicrophoneAccess::from_raw(unsafe { nj_macos_request_microphone_access() })
}

/// Installs the screen lock/unlock observers (`session_lock`); `callback` gets 1 for locked,
/// 0 for unlocked, on the main queue.
#[cfg(target_os = "macos")]
pub(crate) fn install_lock_observers(callback: extern "C" fn(i32)) {
    // SAFETY: the bridge retains the observer blocks until `remove_lock_observers`.
    unsafe { nj_macos_install_lock_observers(callback) }
}

#[cfg(target_os = "macos")]
pub(crate) fn remove_lock_observers() {
    // SAFETY: pairs with `install_lock_observers`.
    unsafe { nj_macos_remove_lock_observers() }
}

/// Prompts macOS to add Nightjar to System Settings › Privacy & Security › Input Monitoring.
#[cfg(target_os = "macos")]
pub(crate) fn request_input_monitoring_access() -> bool {
    // SAFETY: plain IOKit request (`IOHIDRequestAccess(kIOHIDRequestTypeListenEvent)`).
    unsafe { nj_macos_request_input_monitoring_access() }
}

/// Holds an `NSProcessInfo` `NSActivityUserInitiated | NSActivityLatencyCritical` token
/// for the lifetime of an active stream so macOS does not throttle timers or App Nap the
/// client while audio and video packets are arriving.
pub(crate) struct LatencyActivity {
    token: *mut c_void,
}

// SAFETY: `NSProcessInfo` `beginActivityWithOptions:reason:` and `endActivity:` are
// thread-safe, and the opaque activity token may be ended from any thread.
unsafe impl Send for LatencyActivity {}

impl LatencyActivity {
    /// Begins a latency-critical activity, returning `None` if Foundation returned null.
    pub(crate) fn begin() -> Option<Self> {
        // SAFETY: plain Foundation call returning an owned opaque token or null.
        let token = unsafe { nj_begin_latency_activity() };
        (!token.is_null()).then_some(Self { token })
    }
}

impl Drop for LatencyActivity {
    fn drop(&mut self) {
        if !self.token.is_null() {
            // SAFETY: `self.token` was returned by `nj_begin_latency_activity` and is ended
            // exactly once here.
            unsafe { nj_end_latency_activity(self.token) };
            self.token = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn tcc_raw_values_keep_unknown_and_denied_apart() {
        use InputMonitoringAccess::{Denied, Granted, Unknown};
        assert_eq!(InputMonitoringAccess::from_raw(0), Granted);
        assert_eq!(InputMonitoringAccess::from_raw(1), Denied);
        assert_eq!(InputMonitoringAccess::from_raw(2), Unknown, "Unknown is not Denied: not asked yet");
        assert!(!Unknown.is_denied() && Denied.is_denied());
        use MicrophoneAccess::{Authorized, Denied as MicDenied, NotDetermined, Restricted};
        assert_eq!(MicrophoneAccess::from_raw(0), NotDetermined);
        assert_eq!(MicrophoneAccess::from_raw(1), Restricted);
        assert_eq!(MicrophoneAccess::from_raw(2), MicDenied);
        assert_eq!(MicrophoneAccess::from_raw(3), Authorized);
        assert!(MicDenied.is_blocked() && Restricted.is_blocked() && !Authorized.is_blocked());
    }

    #[test]
    fn latency_activity_begins_and_ends_cleanly() {
        let guard = LatencyActivity::begin().expect("NSProcessInfo returns an activity token");
        drop(guard);
    }
}
