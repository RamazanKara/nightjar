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
}

/// Returns `true` when macOS reports Input Monitoring (`kIOHIDRequestTypeListenEvent`) is
/// not granted (`kIOHIDAccessTypeGranted == 0`, `Denied == 1`, `Unknown == 2`).
#[cfg(target_os = "macos")]
pub(crate) fn input_monitoring_missing() -> bool {
    // SAFETY: plain IOKit query (`IOHIDCheckAccess(kIOHIDRequestTypeListenEvent)`).
    unsafe { nj_macos_input_monitoring_access() != 0 }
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

    #[test]
    fn latency_activity_begins_and_ends_cleanly() {
        let guard = LatencyActivity::begin().expect("NSProcessInfo returns an activity token");
        drop(guard);
    }
}
