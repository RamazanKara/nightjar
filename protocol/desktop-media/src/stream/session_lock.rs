//! Session-lock state for the stream: while the desktop is locked (logind `LockedHint` on
//! Linux, `com.apple.screenIsLocked/Unlocked` distributed notifications on macOS), the app
//! mutes the microphone and playback audio instead of streaming sound into a locked room.
//!
//! This module only observes and records the state ([`is_locked`]); the consuming hooks live
//! in the desktop app's session code (see the hook lines in the change report). Linux polls
//! `LockedHint` on a background thread over one reused system-bus connection (rebuilt with
//! backoff after an error; the login1 talk-name is already granted); macOS registers
//! DistributedNotificationCenter observers whose callbacks land on
//! the main queue, so delivery needs the main run loop to pump — device-verify that.

#[cfg(target_os = "linux")]
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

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
    finished: Arc<AtomicBool>,
    #[cfg(target_os = "linux")]
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SessionLock {
    /// Starts observing session lock state. Never fails: an observer that cannot start
    /// simply never reports locked (the stream behaves as before).
    pub fn start() -> Self {
        // A previous stream may have left this set (it ended while locked, observers gone):
        // start from unlocked; live transitions (and the Linux poller's first read) correct it.
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        set_locked(false);
        #[cfg(target_os = "macos")]
        {
            super::macos_activity::install_lock_observers(on_lock_notification);
            Self { installed: true }
        }
        #[cfg(target_os = "linux")]
        {
            let stop = Arc::new(AtomicBool::new(false));
            let finished = Arc::new(AtomicBool::new(false));
            let thread_stop = stop.clone();
            let thread_finished = finished.clone();
            let thread = std::thread::Builder::new()
                .name("nightjar-session-lock".into())
                .spawn(move || {
                    poll_logind_locked(&thread_stop);
                    thread_finished.store(true, Ordering::Release);
                })
                .ok();
            Self {
                stop,
                finished,
                thread,
            }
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
                // Stop is only checked between polls, and one in-flight D-Bus call can
                // take up to its 5 s method timeout, so an unbounded join here (this
                // handle is replaced on the UI thread at stream attach) could hitch it
                // for seconds. Give the poller a short deadline to notice stop and
                // finish; past it, detach it (it exits after its in-flight call) and say so.
                if !join_with_timeout(thread, &self.finished, std::time::Duration::from_secs(2)) {
                    eprintln!(
                        "nightjar: session lock: poller did not stop within 2 s; \
                         detaching it (it exits after its in-flight logind call)"
                    );
                }
            }
        }
    }
}

/// Sleeps for `duration` in short slices so `stop` is noticed promptly instead of only
/// after the whole sleep. Returns true when stopped (or the deadline passed while stopped).
#[cfg(target_os = "linux")]
fn sleep_unless_stopped(stop: &AtomicBool, duration: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + duration;
    loop {
        if stop.load(Ordering::Acquire) {
            return true;
        }
        let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
            return stop.load(Ordering::Acquire);
        };
        if remaining.is_zero() {
            return false;
        }
        std::thread::sleep(remaining.min(std::time::Duration::from_millis(50)));
    }
}

/// Backoff after a failed connection generation: sleeps out the current backoff (unless
/// stopped), then doubles it up to 5 s. Returns true when stopped. A successful poll
/// resets the backoff to 1 s.
#[cfg(target_os = "linux")]
fn rebuild_backoff_sleep(stop: &AtomicBool, backoff: &mut std::time::Duration) -> bool {
    let stopped = sleep_unless_stopped(stop, *backoff);
    *backoff = (*backoff * 2).min(std::time::Duration::from_secs(5));
    stopped
}

/// Joins `thread` once `finished` is set, waiting at most `timeout`. Returns false (with
/// the handle dropped, which detaches the thread) when the deadline passes first.
#[cfg(target_os = "linux")]
fn join_with_timeout(
    thread: std::thread::JoinHandle<()>,
    finished: &AtomicBool,
    timeout: std::time::Duration,
) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    let mut thread = Some(thread);
    loop {
        if finished.load(Ordering::Acquire) {
            let _ = thread
                .take()
                .expect("join handle until joined or timed out")
                .join();
            return true;
        }
        if deadline
            .checked_duration_since(std::time::Instant::now())
            .is_none()
        {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// How many consecutive first-generation failures (no session found yet) before the
/// poller says lock muting is unavailable. Until then a failure is treated as transient:
/// the poller backs off and retries, so a logind or bus that is still starting when the
/// stream begins does not lose lock muting for the whole stream.
#[cfg(any(target_os = "linux", test))]
const FIRST_GENERATION_LOG_FAILURES: u32 = 3;

/// Counts one consecutive first-generation failure; returns true when this is the
/// failure to log (the [`FIRST_GENERATION_LOG_FAILURES`]-th in a row, so the log
/// appears once per run of failures, not on the first transient one).
#[cfg(any(target_os = "linux", test))]
fn first_generation_failed(consecutive: &mut u32) -> bool {
    *consecutive = consecutive.saturating_add(1);
    *consecutive == FIRST_GENERATION_LOG_FAILURES
}

/// Linux: polls the session's `LockedHint` (logind) until `stop`, reusing one system-bus
/// connection for every poll on it and rebuilding that connection (with backoff) only
/// after an error. `PrepareForSleep` is not subscribed: `LockedHint` covers locking, and
/// sleep itself pauses the stream's threads.
#[cfg(target_os = "linux")]
fn poll_logind_locked(stop: &AtomicBool) {
    use zbus::blocking::{Proxy, connection::Builder};
    let pid = std::process::id();
    let mut session_path: Option<String> = None;
    let mut first_gen_failures: u32 = 0;
    let mut backoff = std::time::Duration::from_secs(1);
    'generations: while !stop.load(Ordering::Acquire) {
        // One connection generation: built here, then reused for every poll until an
        // error ends the generation (the old code built a fresh system-bus connection
        // every second).
        let connection = match Builder::system()
            .map(|builder| builder.method_timeout(std::time::Duration::from_secs(5)))
            .and_then(|builder| builder.build())
        {
            Ok(connection) => connection,
            Err(error) => {
                if session_path.is_none()
                    && first_generation_failed(&mut first_gen_failures)
                {
                    eprintln!(
                        "nightjar: session lock: building the system-bus connection keeps failing ({error}); lock muting unavailable until it succeeds (still retrying)"
                    );
                }
                if rebuild_backoff_sleep(stop, &mut backoff) {
                    break;
                }
                continue;
            }
        };
        let path = if let Some(path) = session_path.clone() {
            path
        } else {
            let found = (|| -> zbus::Result<String> {
                let manager = Proxy::new(
                    &connection,
                    "org.freedesktop.login1",
                    "/org/freedesktop/login1",
                    "org.freedesktop.login1.Manager",
                )?;
                let path: zbus::zvariant::OwnedObjectPath =
                    manager.call("GetSessionByPID", &(pid,))?;
                Ok(path.as_str().to_owned())
            })();
            let path = match found {
                Ok(path) => path,
                Err(error) => {
                    if first_generation_failed(&mut first_gen_failures) {
                        eprintln!(
                            "nightjar: session lock: finding this process's logind session (GetSessionByPID) keeps failing ({error}); lock muting unavailable until it succeeds (still retrying)"
                        );
                    }
                    if rebuild_backoff_sleep(stop, &mut backoff) {
                        break 'generations;
                    }
                    continue 'generations;
                }
            };
            session_path = Some(path.clone());
            path
        };
        let session = match Proxy::new(
            &connection,
            "org.freedesktop.login1",
            path.as_str(),
            "org.freedesktop.login1.Session",
        ) {
            Ok(session) => session,
            Err(_) => {
                if rebuild_backoff_sleep(stop, &mut backoff) {
                    break;
                }
                continue;
            }
        };
        while !stop.load(Ordering::Acquire) {
            match session.get_property::<bool>("LockedHint") {
                Ok(locked) => {
                    set_locked(locked);
                    first_gen_failures = 0;
                    backoff = std::time::Duration::from_secs(1);
                }
                // The connection/generation is suspect: end it and rebuild below.
                Err(_) => break,
            }
            if sleep_unless_stopped(stop, std::time::Duration::from_secs(1)) {
                break 'generations;
            }
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        if rebuild_backoff_sleep(stop, &mut backoff) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn poll_sleep_wakes_promptly_when_stopped() {
        let stop = Arc::new(AtomicBool::new(false));
        let setter = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(20));
                stop.store(true, Ordering::Release);
            })
        };
        let started = std::time::Instant::now();
        assert!(sleep_unless_stopped(
            &stop,
            std::time::Duration::from_secs(30)
        ));
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "sleep must wake on stop, took {:?}",
            started.elapsed()
        );
        setter.join().unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn bounded_join_waits_for_finish_but_not_past_the_deadline() {
        // A poller that flags itself finished is joined.
        let finished = Arc::new(AtomicBool::new(false));
        let thread = {
            let finished = finished.clone();
            std::thread::spawn(move || finished.store(true, Ordering::Release))
        };
        assert!(join_with_timeout(
            thread,
            &finished,
            std::time::Duration::from_secs(2)
        ));

        // One that never flags finished is detached at the deadline, not joined forever.
        let never = Arc::new(AtomicBool::new(false));
        let stuck = std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(200));
        });
        let started = std::time::Instant::now();
        assert!(!join_with_timeout(
            stuck,
            &never,
            std::time::Duration::from_millis(20)
        ));
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn a_transient_first_failure_is_not_the_giving_up_log() {
        // The first failure says nothing (the poller retries it); the third in a
        // row is the one the "unavailable" log is reserved for, and no later
        // failure repeats it until a success resets the count.
        let mut consecutive = 0;
        assert!(!first_generation_failed(&mut consecutive));
        assert!(!first_generation_failed(&mut consecutive));
        assert!(first_generation_failed(&mut consecutive));
        assert!(!first_generation_failed(&mut consecutive));
        consecutive = 0;
        assert!(!first_generation_failed(&mut consecutive));
    }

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
