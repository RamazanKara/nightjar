//! Sleep on the Wayland socket and on the same worker notification that wakes SDL.
//! Only the presenting thread waits here. The SDL input loan is closed by then.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sdl3_sys::everything::*;

static WAKE: OnceLock<Option<OwnedFd>> = OnceLock::new();
static ARMED: AtomicBool = AtomicBool::new(false);

/// Called after pushing the application's wake event. SDL's Wayland wakeup only
/// fires inside SDL_WaitEventTimeout, which cannot see our private feedback queue.
pub fn wake() {
    if ARMED.load(Ordering::Acquire)
        && let Some(Some(fd)) = WAKE.get()
    {
        // SAFETY: this process's non-blocking eventfd. A full counter is already awake.
        unsafe { libc::eventfd_write(fd.as_raw_fd(), 1) };
    }
}

/// True when the display may be read. The caller cancels its prepared read otherwise.
pub(super) fn readable(display: i32, timeout: Duration) -> bool {
    let wake = WAKE.get_or_init(|| {
        // SAFETY: a fresh descriptor on success, owned for the application's lifetime.
        unsafe {
            let fd = libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK);
            (fd >= 0).then(|| OwnedFd::from_raw_fd(fd))
        }
    });
    let Some(wake) = wake else {
        // Descriptor exhaustion: still wake for input, and check workers as often as before.
        return poll(display, -1, timeout.min(Duration::from_micros(500)));
    };
    ARMED.store(true, Ordering::Release);
    // Check under SDL's queue lock *after* arming. A producer either left an event
    // here or will signal the descriptor. Peeping ignores SDL's poll sentinel.
    // SAFETY: with no buffer SDL only counts queued events, without pumping the display.
    let queued = unsafe {
        SDL_PeepEvents(
            std::ptr::null_mut(),
            0,
            SDL_PEEKEVENT,
            SDL_EVENT_FIRST.0,
            SDL_EVENT_LAST.0,
        )
    };
    let ready = queued == 0 && poll(display, wake.as_raw_fd(), timeout);
    ARMED.store(false, Ordering::Release);
    ready
}

fn poll(display: i32, wake: i32, timeout: Duration) -> bool {
    let input = |fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    let mut fds = [input(display), input(wake)];
    let time = libc::timespec {
        tv_sec: timeout.as_secs() as _,
        tv_nsec: timeout.subsec_nanos() as _,
    };
    // SAFETY: both entries and the timeout are live. A negative wake fd is ignored.
    unsafe {
        if libc::ppoll(fds.as_mut_ptr(), 2, &time, std::ptr::null()) <= 0 {
            return false;
        }
        if fds[1].revents & libc::POLLIN != 0 {
            libc::eventfd_read(wake, &mut 0);
        }
    }
    fds[0].revents & libc::POLLIN != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::unix::net::UnixStream};

    #[test]
    fn only_a_readable_display_calls_for_read_events() {
        let (display, mut compositor) = UnixStream::pair().unwrap();
        // SAFETY: a fresh descriptor, closed by OwnedFd.
        let wake = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        assert!(wake >= 0);
        let wake = unsafe { OwnedFd::from_raw_fd(wake) };
        let ready = || poll(display.as_raw_fd(), wake.as_raw_fd(), Duration::ZERO);
        assert!(!ready());
        // SAFETY: this test's live descriptor.
        unsafe { libc::eventfd_write(wake.as_raw_fd(), 1) };
        assert!(!ready());
        let mut count = 0;
        assert_eq!(
            unsafe { libc::eventfd_read(wake.as_raw_fd(), &mut count) },
            -1
        );
        compositor.write_all(&[1]).unwrap();
        assert!(ready());
    }
}
