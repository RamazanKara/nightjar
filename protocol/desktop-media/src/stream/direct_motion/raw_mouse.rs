//! macOS: the mouse's own motion, from GameController's GCMouse (`macos_raw_mouse.m`). SDL's
//! relative motion on a Mac is what macOS made of it with its tracking speed and pointer
//! acceleration; a game on the PC wants the counts the mouse reported.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use super::{Shared, lock, served};

/// A mouse reports its own motion.
static MICE: AtomicBool = AtomicBool::new(false);
/// The streams that asked for the reports; they run while there is one.
static USERS: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" {
    fn nj_raw_mouse_start(moved: extern "C" fn(f32, f32), count: extern "C" fn(i32));
    fn nj_raw_mouse_stop();
}

/// On GameController's queue: the motion goes to the stream that takes the mouse.
extern "C" fn moved(dx: f32, dy: f32) {
    let stream = lock(served())
        .iter()
        .find(|s| s.primary.load(Ordering::Acquire) && s.raw_now())
        .cloned();
    if let Some(stream) = stream {
        stream.raw_moved(dx, dy);
    }
}

/// A mouse came or went. Without one (a trackpad that reports none, say) SDL's motion is sent.
extern "C" fn count(mice: i32) {
    MICE.store(mice > 0, Ordering::Release);
    for stream in lock(served()).iter() {
        stream
            .raw
            .store(stream.raw_wanted && mice > 0, Ordering::Release);
    }
}

/// `stream`, which is served and has the setting on, gets the mouse's own motion from now on.
/// Main thread.
pub(super) fn start(stream: &Arc<Shared>) {
    if USERS.fetch_add(1, Ordering::AcqRel) == 0 {
        // SAFETY: the callbacks are functions of this module and read only the served list, which
        // outlives them. `count` runs before this returns and sets every served stream.
        unsafe { nj_raw_mouse_start(moved, count) };
    } else {
        stream
            .raw
            .store(MICE.load(Ordering::Acquire), Ordering::Release);
    }
}

/// A stream that called [`start`] ends. Main thread; the served list is not locked.
pub(super) fn stop() {
    if USERS.fetch_sub(1, Ordering::AcqRel) == 1 {
        // SAFETY: no callback runs once this returns.
        unsafe { nj_raw_mouse_stop() };
        MICE.store(false, Ordering::Release);
    }
}
