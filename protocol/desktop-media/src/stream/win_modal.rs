//! Keep the picture and the input filter running while Windows owns the window's message loop.

use std::time::{Duration, Instant};

/// A nested system menu must not take the loan back from the move or resize that opened it.
#[derive(Default)]
struct Modal {
    depth: usize,
    last: Option<Instant>,
    closing: bool,
}

impl Modal {
    fn enter(&mut self) -> bool {
        self.depth += 1;
        self.depth == 1 && !self.closing
    }

    fn leave(&mut self) -> bool {
        self.depth = self.depth.saturating_sub(1);
        self.depth == 0
    }

    fn due(&mut self, now: Instant) -> bool {
        // Bound both the renderer's ResizeBuffers work on a fast pointer and frames
        // driven by unrelated timers. Windows' own live-resize timer runs every 10 ms.
        if self.depth == 0
            || self.closing
            || self
                .last
                .is_some_and(|last| now.duration_since(last) < Duration::from_millis(10))
        {
            return false;
        }
        self.last = Some(now);
        true
    }
}

#[cfg(target_os = "windows")]
pub(super) use native::active;

#[cfg(target_os = "windows")]
mod native {
    use super::{Instant, Modal};
    use crate::gamepad::Gamepads;
    use crate::stream::{Streaming, direct_motion::Loan};
    use sdl3_sys::everything::*;
    use std::cell::Cell;
    use std::sync::atomic::Ordering;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        PostMessageW, WM_CANCELMODE, WM_CLOSE, WM_DISPLAYCHANGE, WM_ENTERMENULOOP,
        WM_ENTERSIZEMOVE, WM_EXITMENULOOP, WM_EXITSIZEMOVE, WM_NCDESTROY, WM_TIMER,
        WM_WINDOWPOSCHANGED,
    };

    struct Live<'a> {
        stream: &'a mut Streaming,
        pads: Option<&'a mut Gamepads>,
        loan: Option<Loan>,
        drew: bool,
        repaint: &'a mut dyn FnMut(&mut Streaming, *mut SDL_Renderer),
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        modal: Modal,
        panic: Option<Box<dyn std::any::Any + Send>>,
    }

    thread_local! {
        // The current stack frame, erased only across the synchronous SDL call.
        static LIVE: Cell<*mut ()> = const { Cell::new(std::ptr::null_mut()) };
        static ACTIVE: Cell<bool> = const { Cell::new(false) };
    }

    pub(in crate::stream) fn active() -> bool {
        ACTIVE.get()
    }

    impl Streaming {
        /// Observe this window without taking SDL's one message hook from the touchpad. Right
        /// after it was made: its HDR state is still SDL's report for the monitor it is on.
        pub fn watch_moves(window: *mut SDL_Window) {
            crate::sdl::reported_by_sdl(window);
            // SAFETY: the window owns the subclass until WM_NCDESTROY. Its pointer only
            // identifies it; no stream or renderer lives in the subclass.
            unsafe {
                let hwnd = SDL_GetPointerProperty(
                    SDL_GetWindowProperties(window),
                    SDL_PROP_WINDOW_WIN32_HWND_POINTER,
                    std::ptr::null_mut(),
                );
                if !hwnd.is_null() {
                    let _ = SetWindowSubclass(HWND(hwnd), Some(message), 1, window as usize);
                }
            }
        }

        /// Lend the stream only across the SDL call that can enter DefWindowProc's modal
        /// loop. Event dispatch, dialogs, normal drawing and teardown are all outside it.
        pub fn next_window_event(
            &mut self,
            window: *mut SDL_Window,
            renderer: *mut SDL_Renderer,
            event: &mut SDL_Event,
            ms: i32,
            pads: Option<&mut Gamepads>,
            mut repaint: impl FnMut(&mut Streaming, *mut SDL_Renderer),
        ) -> bool {
            let mut live = Live {
                stream: self,
                pads,
                loan: None,
                drew: false,
                repaint: &mut repaint,
                window,
                renderer,
                modal: Modal::default(),
                panic: None,
            };
            LIVE.set((&raw mut live).cast());
            // SAFETY: this thread owns the live window, event and renderer. The callback
            // catches any panic so it cannot unwind through Windows or outlive this borrow.
            let got = unsafe { SDL_WaitEventTimeout(event, ms) };
            LIVE.set(std::ptr::null_mut());
            if ACTIVE.replace(false) {
                live.stream.direct_motion.presenting(None);
            }
            if let (Some(pads), Some(loan)) = (live.pads, live.loan) {
                *pads = loan.take_back();
            }
            if let Some(payload) = live.panic {
                std::panic::resume_unwind(payload);
            }
            if live.drew && !live.modal.closing && self.exit.is_none() && !self.render_device_lost()
            {
                // Timer ticks are deliberately slower than the display. They are no
                // evidence of network jitter or a congested swap chain.
                self.pump_pictures();
                let dropped = self.pacer.resume_after_move(&mut self.skipped_picture);
                self.window.dropped_pacing += dropped;
                self.shared
                    .counters
                    .replaced
                    .fetch_add(u64::from(dropped), Ordering::Relaxed);
                self.queued_flip = Default::default();
                self.skipped.resume_after_move();
                self.phase.reset();
                (self.held_anchor, self.held_clock, self.held_stats) = Default::default();
            }
            got
        }
    }

    impl Live<'_> {
        fn handle(&mut self, msg: u32) {
            let stream = &mut *self.stream;
            match msg {
                WM_ENTERSIZEMOVE | WM_ENTERMENULOOP if self.modal.enter() => {
                    // Before SDL_ResetKeyboard, so held keys are released through the same
                    // filter that marks each forwarded key and click for the outer loop.
                    if self.loan.is_none()
                        && let Some(pads) = self.pads.as_deref_mut()
                    {
                        self.loan =
                            Some(stream.direct_motion.lend(std::mem::take(pads)).for_move());
                    }
                    ACTIVE.set(true);
                }
                WM_EXITSIZEMOVE | WM_EXITMENULOOP if self.modal.leave() => {
                    ACTIVE.set(false);
                    stream.direct_motion.presenting(None);
                    return;
                }
                WM_CLOSE | WM_NCDESTROY => {
                    self.modal.closing = true;
                    ACTIVE.set(false);
                    stream.direct_motion.presenting(None);
                    return;
                }
                WM_TIMER | WM_WINDOWPOSCHANGED if self.modal.due(Instant::now()) => {
                    // Replay only the current passive overlay, never run the UI here.
                    if stream.exit.is_some()
                        || stream.menu_visible
                        || stream.curtain_down()
                        || stream.interactive_hud_visible()
                        || stream.split_view().is_some()
                        || stream.audio_only()
                        || stream.render_device_lost()
                    {
                        return;
                    }
                    stream.pump_pictures();
                    stream.present(self.renderer, &mut *self.repaint);
                    self.drew = true;
                }
                _ => return,
            }
            // A present takes its own loan back. Keep the filter open between timer ticks.
            stream
                .direct_motion
                .presenting(Some(stream.direct_rules(self.window)));
        }
    }

    unsafe extern "system" fn message(
        hwnd: HWND,
        msg: u32,
        w: WPARAM,
        l: LPARAM,
        id: usize,
        window: usize,
    ) -> LRESULT {
        // SAFETY: original arguments, forwarded once: here for the two messages below, else at the end.
        let forward = || unsafe { DefSubclassProc(hwnd, msg, w, l) };
        let sdl_window = window as *mut SDL_Window;
        let forwarded = match msg {
            // SDL must update its output size before a frame can target the new edges.
            WM_WINDOWPOSCHANGED => {
                crate::sdl::window_moved(hwnd.0, sdl_window);
                let result = forward();
                // SDL's renderer may have read the window's light with the move.
                crate::sdl::draw_at_window_white(sdl_window);
                Some(result)
            }
            WM_DISPLAYCHANGE => {
                let before = crate::sdl::window_light(sdl_window);
                let result = forward();
                crate::sdl::displays_read(sdl_window, before);
                Some(result)
            }
            _ => None,
        };
        if matches!(msg, WM_ENTERSIZEMOVE | WM_ENTERMENULOOP)
            || (active()
                && matches!(
                    msg,
                    WM_TIMER
                        | WM_WINDOWPOSCHANGED
                        | WM_EXITSIZEMOVE
                        | WM_EXITMENULOOP
                        | WM_CLOSE
                        | WM_NCDESTROY
                ))
        {
            let ptr = LIVE.take();
            if !ptr.is_null() {
                // SAFETY: this window's thread installed its Live for just this SDL call.
                // Taking the pointer excludes even recursive dispatch from DXGI.
                let live = unsafe { &mut *ptr.cast::<Live<'_>>() };
                if live.window as usize == window && live.panic.is_none() {
                    if msg == WM_CLOSE {
                        // SAFETY: ask Windows to end the drag. SDL still queues the close.
                        let _ = unsafe {
                            PostMessageW(Some(hwnd), WM_CANCELMODE, WPARAM(0), LPARAM(0))
                        };
                    }
                    if let Err(payload) =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live.handle(msg)))
                    {
                        live.panic = Some(payload);
                        live.modal.closing = true;
                    }
                }
                LIVE.set(ptr);
            }
        }
        if let Some(result) = forwarded {
            return result;
        }
        if msg == WM_NCDESTROY {
            // SAFETY: this window's own subclass, on its thread.
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(message), id) };
        }
        forward()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_and_nested_menu_lend_once_and_keep_drawing_under_a_flood_of_resizes() {
        let mut m = Modal::default();
        let start = Instant::now();
        assert!(!m.due(start));
        assert!(m.enter());
        assert!(!m.enter());
        assert!(!m.leave());
        let draws = (0..2000)
            .filter(|&ms| m.due(start + Duration::from_millis(ms)))
            .count();
        assert_eq!(draws, 200);
        assert!(m.leave());
        assert!(!m.due(start + Duration::from_secs(3)));
    }

    #[test]
    fn closing_during_a_move_stops_drawing_until_the_outer_loop_takes_over() {
        let mut m = Modal::default();
        assert!(m.enter());
        assert!(m.due(Instant::now()));
        m.closing = true;
        assert!(!m.due(Instant::now() + Duration::from_secs(1)));
        assert!(m.leave());
        assert!(!m.enter());
    }
}
