//! Windows DXGI waitable-swapchain latency control (`SetMaximumFrameLatency` honoring
//! `NIGHTJAR_D3D11_MAX_LATENCY` + `GetFrameLatencyWaitableObject`).
//!
//! `NIGHTJAR_WIN_DIRECTFLIP=0` disables waitable-latency waits and keeps SDL's default DXGI flip
//! behavior.

use std::sync::OnceLock;

/// Environment escape hatch (`=0` disables waitable-latency optimization).
pub const WIN_DIRECTFLIP_ENV: &str = "NIGHTJAR_WIN_DIRECTFLIP";

/// Target maximum frame latency requested on waitable flip-model swapchains.
pub const TARGET_MAX_FRAME_LATENCY: u32 = 1;

/// Default wait timeout (ms) on `GetFrameLatencyWaitableObject` so an occluded window or DWM
/// stall never blocks the presenting thread indefinitely.
pub const DEFAULT_WAITABLE_TIMEOUT_MS: u32 = 100;

/// Consecutive wait timeouts before waitable waits step aside cleanly for the stream.
pub const MAX_CONSECUTIVE_TIMEOUTS: u32 = 3;

/// Whether Windows DirectFlip / waitable-swapchain optimizations are enabled (`=0` disables).
pub fn directflip_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| directflip_wanted(std::env::var(WIN_DIRECTFLIP_ENV).ok().as_deref()))
}

/// Pure check for [`WIN_DIRECTFLIP_ENV`].
pub fn directflip_wanted(setting: Option<&str>) -> bool {
    setting.map(str::trim) != Some("0")
}

/// Whether DXGI waitable-swapchain waiting is permitted for this present.
///
/// Strictly gated to blocking V-Sync presents (`is_vsync && !no_wait && !blank_present`);
/// `Immediate`, `HostTimes`, and `NoWait` (`DXGI_PRESENT_DO_NOT_WAIT`) modes must
/// never wait on `GetFrameLatencyWaitableObject`.
pub const fn waitable_wait_allowed(is_vsync: bool, no_wait: bool, blank_present: bool) -> bool {
    is_vsync && !no_wait && !blank_present
}

/// Result of waiting on a DXGI frame-latency waitable object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitOutcome {
    /// Swapchain has room for the next frame (`WAIT_OBJECT_0`).
    Signaled,
    /// Wait timed out (`WAIT_TIMEOUT`); caller proceeds without deadlocking.
    TimedOut,
    /// Handle was abandoned or failed (`WAIT_ABANDONED` / `WAIT_FAILED`); disables waitable waits.
    Failed,
    /// Waitable waits are disabled or unavailable; caller proceeds immediately.
    Disabled,
}

/// State machine supervising DXGI waitable-object timeouts, exact 1:1 wait-per-actual-`Present`
/// credit accounting, and clean fallback recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitableLatencyState {
    enabled: bool,
    max_latency: u32,
    consecutive_timeouts: u32,
    total_timeouts: u64,
    total_waits: u64,
    /// True once a `Signaled` wait has acquired a credit for the upcoming `Present` and no actual
    /// `Present` has consumed it yet (prevents double-waiting after early exits or refused presents).
    waited_for_next_present: bool,
    /// Count of actual `Present`s executed without a preceding wait (e.g. while in `Immediate`,
    /// `HostTimes`, or `NoWait` modes), drained non-blockingly when blocking V-Sync resumes.
    unwaited_presents: u64,
    /// True after persistent timeouts disabled waits, while a non-blocking probe on each present
    /// may still find the swap chain has room again (e.g. after a covered window is shown).
    retrying: bool,
}

impl Default for WaitableLatencyState {
    fn default() -> Self {
        Self::new(true)
    }
}

impl WaitableLatencyState {
    /// Creates a waitable-latency state tracker with an explicit maximum frame latency.
    pub const fn with_max_latency(enabled: bool, max_latency: u32) -> Self {
        Self {
            enabled,
            max_latency,
            consecutive_timeouts: 0,
            total_timeouts: 0,
            total_waits: 0,
            waited_for_next_present: false,
            unwaited_presents: 0,
            retrying: false,
        }
    }

    /// Creates a waitable-latency state tracker (`enabled` reflects switch + swapchain flag)
    /// targeting [`TARGET_MAX_FRAME_LATENCY`].
    pub const fn new(enabled: bool) -> Self {
        Self::with_max_latency(enabled, TARGET_MAX_FRAME_LATENCY)
    }

    /// Whether the presenter should wait on the waitable handle before drawing the next frame.
    pub const fn active(&self) -> bool {
        self.enabled
    }

    /// Whether a prior `Signaled` wait already holds a credit for the upcoming `Present`.
    pub const fn has_wait_credit(&self) -> bool {
        self.waited_for_next_present
    }

    /// Whether the presenter should perform a wait before this frame (requires `allowed` from
    /// [`waitable_wait_allowed`], active waitable state, and no unconsumed wait credit).
    pub const fn should_wait(&self, allowed: bool) -> bool {
        allowed && self.enabled && !self.waited_for_next_present
    }

    /// Number of prior unwaited `Present`s whose semaphore signals should be drained with a 0 ms
    /// non-blocking wait before the next blocking wait.
    pub const fn drain_count(&self) -> u64 {
        self.unwaited_presents
    }

    /// Clears the pending non-blocking drain count once drained.
    pub fn clear_drain(&mut self) {
        self.unwaited_presents = 0;
    }

    /// Configured maximum frame latency (defaults to `1`, honors `NIGHTJAR_D3D11_MAX_LATENCY`).
    pub const fn max_latency(&self) -> u32 {
        self.max_latency
    }

    /// Records the result of one wait operation; consecutive timeouts past
    /// [`MAX_CONSECUTIVE_TIMEOUTS`] or a handle error disable waitable waits cleanly until reset
    /// (for example after display/mode recovery) or, after timeouts, until the handle is seen
    /// signalled without a wait.
    pub fn record(&mut self, outcome: WaitOutcome) -> bool {
        if !self.enabled {
            if self.retrying && matches!(outcome, WaitOutcome::Failed | WaitOutcome::Disabled) {
                self.retrying = false;
                self.waited_for_next_present = false;
                self.unwaited_presents = 0;
            }
            return false;
        }
        self.total_waits = self.total_waits.saturating_add(1);
        match outcome {
            WaitOutcome::Signaled => {
                self.consecutive_timeouts = 0;
                self.waited_for_next_present = true;
                self.retrying = false;
                true
            }
            WaitOutcome::TimedOut => {
                self.consecutive_timeouts = self.consecutive_timeouts.saturating_add(1);
                self.total_timeouts = self.total_timeouts.saturating_add(1);
                if self.consecutive_timeouts >= MAX_CONSECUTIVE_TIMEOUTS {
                    self.enabled = false;
                    self.retrying = true;
                }
                false
            }
            WaitOutcome::Failed | WaitOutcome::Disabled => {
                self.enabled = false;
                self.retrying = false;
                self.waited_for_next_present = false;
                self.unwaited_presents = 0;
                false
            }
        }
    }

    /// Whether persistent timeouts disabled waits, while a non-blocking probe may try the handle
    /// again on later presents.
    pub const fn awaiting_retry(&self) -> bool {
        self.retrying
    }

    /// A probe found the swap chain has room again: re-arm waits with this present's credit. The
    /// caller drains what the presents since the last wait left behind ([`Self::drain_count`]).
    pub fn resume_on_signal(&mut self) {
        if !self.retrying {
            return;
        }
        self.enabled = true;
        self.retrying = false;
        self.consecutive_timeouts = 0;
        self.waited_for_next_present = true;
        self.total_waits = self.total_waits.saturating_add(1);
    }

    /// Records that an actual `Present` succeeded (not refused, not failed, not device-lost).
    /// Consumes the pending 1:1 wait credit if we waited for this present, or records an unwaited
    /// present so re-entering blocking V-Sync drains excess DXGI semaphore signals.
    pub fn note_presented(&mut self) {
        if self.waited_for_next_present {
            self.waited_for_next_present = false;
        } else if self.enabled || self.retrying {
            self.unwaited_presents = self.unwaited_presents.saturating_add(1);
        }
    }

    /// Re-arms waitable latency tracking after a swapchain recreate or display change.
    pub fn reset(&mut self, enabled: bool) {
        self.enabled = enabled;
        self.retrying = false;
        self.consecutive_timeouts = 0;
        self.waited_for_next_present = false;
        self.unwaited_presents = 0;
    }

    /// Total `(waits, timeouts)` recorded.
    pub const fn stats(&self) -> (u64, u64) {
        (self.total_waits, self.total_timeouts)
    }
}

/// Windows DXGI waitable-swapchain handle.
#[cfg(windows)]
pub mod native {
    use sdl3_sys::everything::*;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::Graphics::Dxgi::{
        DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT, IDXGISwapChain,
        IDXGISwapChain2,
    };
    use windows::Win32::System::Threading::WaitForSingleObject;
    use windows::core::Interface;

    use super::{
        DEFAULT_WAITABLE_TIMEOUT_MS, WaitOutcome, WaitableLatencyState, directflip_enabled,
    };

    /// Owns the `HANDLE` returned by `IDXGISwapChain2::GetFrameLatencyWaitableObject` and closes
    /// it deterministically in `Drop`.
    pub struct WaitableSwapChain {
        handle: HANDLE,
        swapchain_ptr: usize,
        pub state: WaitableLatencyState,
    }

    impl WaitableSwapChain {
        /// Queries SDL's D3D11 DXGI swapchain and, when created with
        /// `DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT`, applies `NIGHTJAR_D3D11_MAX_LATENCY`
        /// (default `1`; `0` opts out and leaves DXGI's default depth untouched) and retains its
        /// waitable object. Returns `None` cleanly on non-waitable swapchains, when
        /// `NIGHTJAR_D3D11_MAX_LATENCY=0`, or when `NIGHTJAR_WIN_DIRECTFLIP=0`.
        ///
        /// # Safety
        /// `renderer` must be the live D3D11 `SDL_Renderer` on the presenting thread.
        pub unsafe fn attach(renderer: *mut SDL_Renderer) -> Option<Self> {
            if !directflip_enabled() {
                return None;
            }
            let max_latency = crate::sdl::d3d11_max_latency_from_env();
            if max_latency == 0 {
                return None;
            }
            let raw = crate::render_device::live_renderer_pointer(
                renderer,
                SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER,
            );
            if raw.is_null() {
                return None;
            }
            // SAFETY: borrowed live DXGI swapchain from SDL's D3D11 renderer on this thread.
            unsafe {
                let sc1 = IDXGISwapChain::from_raw_borrowed(&raw)?;
                let sc2: IDXGISwapChain2 = sc1.cast().ok()?;
                let desc: DXGI_SWAP_CHAIN_DESC1 = sc2.GetDesc1().ok()?;
                if desc.Flags & DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32 == 0 {
                    return None;
                }
                if sc2.SetMaximumFrameLatency(max_latency).is_err() {
                    return None;
                }
                let handle = sc2.GetFrameLatencyWaitableObject();
                if handle.is_invalid() {
                    return None;
                }
                Some(Self {
                    handle,
                    swapchain_ptr: raw as usize,
                    state: WaitableLatencyState::with_max_latency(true, max_latency),
                })
            }
        }

        /// Whether this handle still belongs to `renderer`'s active swapchain.
        pub fn matches(&self, renderer: *mut SDL_Renderer) -> bool {
            let raw = crate::render_device::live_renderer_pointer(
                renderer,
                SDL_PROP_RENDERER_D3D11_SWAPCHAIN_POINTER,
            );
            !raw.is_null() && raw as usize == self.swapchain_ptr
        }

        /// Whether this handle should wait before the upcoming present (`allowed` from
        /// [`super::waitable_wait_allowed`]).
        pub fn should_wait(&self, allowed: bool) -> bool {
            !self.handle.is_invalid()
                && (self.state.should_wait(allowed) || (allowed && self.state.awaiting_retry()))
        }

        /// Checks a disabled-but-retrying handle without blocking. A signal re-arms waits with
        /// this present's credit; a timeout leaves the retry for the next present; a handle error
        /// ends waiting for good.
        fn retry_now(&mut self) -> WaitOutcome {
            // SAFETY: `self.handle` is a live waitable event handle owned by `self`.
            let rc = unsafe { WaitForSingleObject(self.handle, 0) };
            if rc == WAIT_OBJECT_0 {
                self.state.resume_on_signal();
                self.drain_unwaited();
                WaitOutcome::Signaled
            } else if rc == WAIT_TIMEOUT {
                WaitOutcome::Disabled
            } else {
                self.state.record(WaitOutcome::Failed);
                WaitOutcome::Failed
            }
        }

        /// Takes the signals that presents without a wait left behind, without blocking: each would
        /// let a later wait through while a picture is still queued.
        fn drain_unwaited(&mut self) {
            for _ in 0..self.state.drain_count() {
                // SAFETY: `self.handle` is a live waitable event handle owned by `self`.
                if unsafe { WaitForSingleObject(self.handle, 0) } != WAIT_OBJECT_0 {
                    break;
                }
            }
            self.state.clear_drain();
        }

        /// Waits up to `timeout_ms` for the swapchain's frame-latency waitable object to signal,
        /// preserving exact 1:1 wait-per-actual-`Present` semantics (returns immediately if a
        /// wait credit from an unpresented/refused frame is already held, and drains any excess
        /// semaphore tokens from prior unwaited presents non-blockingly).
        pub fn wait(&mut self, timeout_ms: u32) -> WaitOutcome {
            if self.handle.is_invalid() {
                return WaitOutcome::Disabled;
            }
            if !self.state.active() {
                if !self.state.awaiting_retry() {
                    return WaitOutcome::Disabled;
                }
                return self.retry_now();
            }
            if self.state.has_wait_credit() {
                return WaitOutcome::Signaled;
            }
            self.drain_unwaited();
            // SAFETY: `self.handle` is a live waitable event handle owned by `self`.
            let rc = unsafe { WaitForSingleObject(self.handle, timeout_ms) };
            let outcome = if rc == WAIT_OBJECT_0 {
                WaitOutcome::Signaled
            } else if rc == WAIT_TIMEOUT {
                WaitOutcome::TimedOut
            } else {
                WaitOutcome::Failed
            };
            self.state.record(outcome);
            outcome
        }

        /// Whether the swapchain has room for a frame now, taken for the next `Present` when it has.
        /// Finding none is no timeout: it says nothing about the handle.
        pub fn free_now(&mut self) -> bool {
            if self.handle.is_invalid() {
                return true;
            }
            if !self.state.active() {
                if !self.state.awaiting_retry() {
                    return true;
                }
                // While waits are off a picture goes out as it did, signal or not.
                self.retry_now();
                return true;
            }
            if self.state.has_wait_credit() {
                return true;
            }
            self.drain_unwaited();
            // SAFETY: `self.handle` is a live waitable event handle owned by `self`.
            let free = unsafe { WaitForSingleObject(self.handle, 0) } == WAIT_OBJECT_0;
            if free {
                self.state.record(WaitOutcome::Signaled);
            }
            free
        }

        /// Waits with [`DEFAULT_WAITABLE_TIMEOUT_MS`].
        pub fn wait_default(&mut self) -> WaitOutcome {
            self.wait(DEFAULT_WAITABLE_TIMEOUT_MS)
        }

        /// Records an actual completed `Present` (neither refused nor failed nor device-lost).
        pub fn note_presented(&mut self) {
            self.state.note_presented();
        }
    }

    impl Drop for WaitableSwapChain {
        fn drop(&mut self) {
            if !self.handle.is_invalid() {
                // SAFETY: `GetFrameLatencyWaitableObject` returns a handle owned by the caller.
                unsafe {
                    let _ = CloseHandle(self.handle);
                }
                self.handle = HANDLE::default();
            }
        }
    }
}

#[cfg(test)]
mod credit_tests {
    use super::*;

    #[test]
    fn waitable_latency_enforces_strict_1_to_1_vsync_credit_gating() {
        // Gated strictly to blocking V-Sync presents.
        assert!(waitable_wait_allowed(true, false, false));
        assert!(
            !waitable_wait_allowed(false, false, false),
            "Immediate/HostTimes must not wait"
        );
        assert!(
            !waitable_wait_allowed(true, true, false),
            "NoWait mode must not wait"
        );
        assert!(
            !waitable_wait_allowed(true, false, true),
            "blank_present must not wait"
        );

        let mut state = WaitableLatencyState::new(true);
        assert!(state.should_wait(true));
        assert!(!state.should_wait(false));

        // 1. Wait succeeds -> credit held; a second wait before Present is suppressed.
        assert!(state.record(WaitOutcome::Signaled));
        assert!(state.has_wait_credit());
        assert!(
            !state.should_wait(true),
            "refused/aborted frame must not double-wait"
        );

        // 2. Actual Present completes -> credit consumed, next frame (or redraw) waits 1:1.
        state.note_presented();
        assert!(!state.has_wait_credit());
        assert!(state.should_wait(true));

        // 3. Timed-out wait does NOT acquire a semaphore credit (still needs to wait next frame).
        assert!(!state.record(WaitOutcome::TimedOut));
        assert!(!state.has_wait_credit());
        assert!(state.should_wait(true));

        // 4. Presents executed while in Immediate/NoWait mode accumulate drain credits.
        state.note_presented();
        state.note_presented();
        assert_eq!(state.drain_count(), 2);
        state.clear_drain();
        assert_eq!(state.drain_count(), 0);

        // 5. Long unwaited stretches (e.g. >1024 frames in VRR/Immediate) must not clamp drain_count.
        for _ in 0..2500 {
            state.note_presented();
        }
        assert_eq!(state.drain_count(), 2500);
        state.clear_drain();
        assert_eq!(state.drain_count(), 0);
    }

    #[test]
    fn timeouts_leave_a_retry_that_a_signal_resumes_with_credit() {
        let mut state = WaitableLatencyState::new(true);
        for _ in 0..MAX_CONSECUTIVE_TIMEOUTS {
            state.record(WaitOutcome::TimedOut);
        }
        assert!(!state.active());
        assert!(state.awaiting_retry());
        // Presents meanwhile each leave a signal, or the wait would let a second picture queue up.
        state.note_presented();
        state.note_presented();
        state.resume_on_signal();
        assert!(state.active() && !state.awaiting_retry());
        assert!(state.has_wait_credit());
        assert_eq!(state.drain_count(), 2);
        state.clear_drain();
        state.note_presented();
        assert!(!state.has_wait_credit());

        // A failed retry ends waiting for good rather than probing a broken handle on every frame.
        for _ in 0..MAX_CONSECUTIVE_TIMEOUTS {
            state.record(WaitOutcome::TimedOut);
        }
        assert!(state.awaiting_retry());
        assert!(!state.record(WaitOutcome::Failed));
        assert!(!state.active() && !state.awaiting_retry());
    }
}
