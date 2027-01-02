//! Apple's `CADisplayLink` latch timing for phase lock (#116), and the V-Sync presents that keep at
//! most one picture waiting in front of the display (`OneWaiting`).

use crate::mac_display::DisplayLatch;

#[cfg(target_os = "macos")]
mod awake;
mod depth;
mod fill;
mod follows;
mod grid;
mod lead;
mod one_waiting;
#[cfg(target_os = "macos")]
pub use awake::Awake;
pub use depth::{Reserve, Watch};
pub use fill::{Fill, Filling};
pub use follows::{Fixed, Follows};
pub use lead::PRESENT_LEAD_US;
pub use one_waiting::{OneWaiting, Tally, Turn};

#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
mod present;
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
pub use present::Said;
#[cfg(test)]
mod tests;

/// Helpers converting `CADisplayLink` latch samples into session phase timings.
pub struct PromotionPacer;

impl PromotionPacer {
    /// Converts a `CADisplayLink` latch sample into `(latch_us, period_ns)` on the session clock
    /// (`now_us`) for `stream::phase::Phase` (#116).
    pub fn phase_timing(
        latch: DisplayLatch,
        now_media_secs: f64,
        now_session_us: u64,
    ) -> Option<(i64, i64)> {
        latch.to_phase_timing(now_media_secs, now_session_us)
    }
}

/// Native Apple FFI wrappers backed by `src/stream/macos_metal_present.m`.
#[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
pub mod native {
    use std::ffi::c_void;

    use crate::mac_display::DisplayLatch;

    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct NjDisplayLatch {
        timestamp_secs: f64,
        target_timestamp_secs: f64,
        duration_secs: f64,
        valid: bool,
    }

    unsafe extern "C" {
        fn nj_display_link_new(cocoa_window: *mut c_void) -> *mut c_void;
        fn nj_display_link_pause(link: *mut c_void, paused: bool);
        fn nj_display_link_latest(link: *mut c_void, out: *mut NjDisplayLatch) -> bool;
        fn nj_display_link_media_time() -> f64;
        fn nj_display_link_free(link: *mut c_void);
        fn nj_present_note(drawable: *mut c_void);
        fn nj_present_count() -> u64;
        fn nj_present_take(out: *mut NjShown, most: usize) -> usize;
    }

    /// A present the display told about: its number, and when it was shown (`CACurrentMediaTime`
    /// seconds, 0 for one that was dropped).
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    struct NjShown {
        serial: u64,
        shown_secs: f64,
    }

    /// The patched SDL's global property: the function it calls with each drawable it is about to
    /// present (`metal-command-queue.patch`).
    const PRESENTING: &std::ffi::CStr = c"SDL.metal.presenting";

    /// Has the display tell when it shows SDL's presents. Without the SDL patch nothing is told.
    pub fn tell_shown_times() {
        use sdl3_sys::everything::{SDL_GetGlobalProperties, SDL_SetPointerProperty};
        // SAFETY: `nj_present_note` takes the drawable SDL hands it, and lives as long as the app.
        unsafe {
            SDL_SetPointerProperty(
                SDL_GetGlobalProperties(),
                PRESENTING.as_ptr(),
                nj_present_note as *mut c_void,
            );
        }
    }

    /// Drawables SDL presented since `tell_shown_times`: the number of the last one.
    pub fn presented_so_far() -> u64 {
        // SAFETY: a plain counter.
        unsafe { nj_present_count() }
    }

    /// What the display told since the last call, oldest first.
    pub fn shown_times() -> impl Iterator<Item = (u64, f64)> {
        let mut out = [NjShown::default(); 16];
        // SAFETY: `out` has room for as many as it says.
        let taken = unsafe { nj_present_take(out.as_mut_ptr(), out.len()) };
        out.into_iter()
            .take(taken)
            .map(|shown| (shown.serial, shown.shown_secs))
    }

    /// `CACurrentMediaTime()`, the clock of all these times.
    pub fn media_time() -> f64 {
        // SAFETY: a plain clock.
        unsafe { nj_display_link_media_time() }
    }

    /// `CADisplayLink` latch reader for macOS 14+ phase lock (#116).
    pub struct DisplayLinkLatch {
        raw: *mut c_void,
    }

    impl DisplayLinkLatch {
        /// Starts a `CADisplayLink` attached to `cocoa_window` (returns `None` on macOS 13).
        ///
        /// # Safety
        /// `cocoa_window` must be a live `NSWindow` on the main thread.
        pub unsafe fn new(cocoa_window: *mut c_void) -> Option<Self> {
            if cocoa_window.is_null() {
                return None;
            }
            // SAFETY: caller guarantees `cocoa_window` is a live `NSWindow` on the main thread.
            let raw = unsafe { nj_display_link_new(cocoa_window) };
            (!raw.is_null()).then_some(Self { raw })
        }

        /// Pause callbacks while the stream is hidden. On return the first draw can proceed
        /// immediately, as at startup, even before a fresh timestamp arrives.
        pub fn pause(&mut self, paused: bool) {
            // SAFETY: this latch owns the live NJDisplayLink and stays on the main thread.
            unsafe { nj_display_link_pause(self.raw, paused) };
        }

        /// Returns the latest display latch timing and current `CACurrentMediaTime()` in seconds.
        pub fn latest(&self) -> Option<(DisplayLatch, f64)> {
            let mut out = NjDisplayLatch::default();
            // SAFETY: `self.raw` is a live `NJDisplayLink` and `out` is a valid out-pointer.
            let ok = unsafe { nj_display_link_latest(self.raw, &mut out) };
            if !ok || !out.valid {
                return None;
            }
            let latch = DisplayLatch {
                timestamp_secs: out.timestamp_secs,
                target_timestamp_secs: out.target_timestamp_secs,
                duration_secs: out.duration_secs,
            };
            // SAFETY: plain `CACurrentMediaTime()` query.
            let now_media = unsafe { nj_display_link_media_time() };
            latch.valid().then_some((latch, now_media))
        }
    }

    impl Drop for DisplayLinkLatch {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                // SAFETY: `self.raw` was created by `nj_display_link_new`.
                unsafe { nj_display_link_free(self.raw) };
                self.raw = std::ptr::null_mut();
            }
        }
    }
}
