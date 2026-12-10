//! Session-lock state for the stream: while the desktop is locked (logind `LockedHint` on
//! Linux, `com.apple.screenIsLocked/Unlocked` distributed notifications on macOS), the app
//! mutes the microphone and playback audio instead of streaming sound into a locked room.
//!
//! This module only observes and records the state ([`is_locked`]); the consuming hooks live
//! in the desktop app's session code (see the hook lines in the change report). Linux polls
//! `LockedHint` on a background thread over the system bus (the login1 talk-name is already
//! granted); macOS registers DistributedNotificationCenter observers whose callbacks land on
//! the main queue, so delivery needs the main run loop to pump — device-verify that.

use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "linux")]
use std::sync::Arc;

static LOCKED: AtomicBool = AtomicBool::new(false);

/// Whether the desktop session is currently locked.
pub fn is_locked() -> bool {
    LOCKED.load(Ordering::Acquire)
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn set_locked(locked: bool) {
    if LOCKED.swap(locked, Ordering::AcqRel) != locked {
        eprintln!(
            "nightjar: session {}",
            if locked { "locked: microphone and playback mute until unlock" } else { "unlocked" }
        );
    }
}

#[cfg(target_os = "macos")]
extern "C" fn on_lock_notification(locked: i32) {
    set_locked(locked != 0);
}

/// Handle keeping the observers/poller alive; dropping it stops them.
pub struct SessionLock {
    #[cfg(target_os = "macos")]
    installed: bool,
    #[cfg(target_os = "linux")]
    stop: Arc<AtomicBool>,
    #[cfg(target_os = "linux")]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SessionLock {
    /// Starts observing session lock state. Never fails: an observer that cannot start
    /// simply never reports locked (the stream behaves as before).
    pub fn start() -> Self {
        #[cfg(target_os = "macos")]
        {
            super::macos_activity::install_lock_observers(on_lock_notification);
            Self { installed: true }
        }
        #[cfg(target_os = "linux")]
        {
            let stop = Arc::new(AtomicBool::new(false));
            let thread_stop = stop.clone();
            let thread = std::thread::Builder::new()
                .name("nightjar-session-lock".into())
                .spawn(move || poll_logind_locked(&thread_stop))
                .ok();
            Self { stop, thread }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            Self {}
        }
    }
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if self.installed {
            super::macos_activity::remove_lock_observers();
        }
        #[cfg(target_os = "linux")]
        {
            self.stop.store(true, Ordering::Release);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

/// Linux: polls the session's `LockedHint` (logind) until `stop`. `PrepareForSleep` is not
/// subscribed: `LockedHint` covers locking, and sleep itself pauses the stream's threads.
#[cfg(target_os = "linux")]
fn poll_logind_locked(stop: &AtomicBool) {
    use zbus::blocking::{connection::Builder, Proxy};
    let session_path = (|| -> zbus::Result<String> {
        let connection = Builder::system()
            .method_timeout(std::time::Duration::from_secs(5))
            .build()?;
        let manager = Proxy::new(
            &connection,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )?;
        let pid = u32::try_from(std::process::id()).unwrap_or(0);
        let path: zbus::zvariant::OwnedObjectPath =
            manager.call("GetSessionByPID", &(pid,))?;
        Ok(path.as_str().to_owned())
    })();
    let Ok(path) = session_path else {
        eprintln!("nightjar: session lock: no logind session found, lock muting unavailable");
        return;
    };
    while !stop.load(Ordering::Acquire) {
        let locked = (|| -> Option<bool> {
            let connection = Builder::system()
                .method_timeout(std::time::Duration::from_secs(5))
                .build()
                .ok()?;
            let session = Proxy::new(
                &connection,
                "org.freedesktop.login1",
                path.as_str(),
                "org.freedesktop.login1.Session",
            )
            .ok()?;
            session.get_property::<bool>("LockedHint").ok()
        })();
        if let Some(locked) = locked {
            set_locked(locked);
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_state_starts_unlocked_and_toggles() {
        set_locked(false);
        assert!(!is_locked());
        set_locked(true);
        assert!(is_locked());
        set_locked(false);
        assert!(!is_locked());
    }
}
