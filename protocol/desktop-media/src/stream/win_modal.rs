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
    use crate::stream::Streaming;
    use sdl3_sys::everything::*;
    use std::cell::Cell;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        PostMessageW, WM_CANCELMODE, WM_CLOSE, WM_ENTERMENULOOP, WM_ENTERSIZEMOVE, WM_EXITMENULOOP,
        WM_EXITSIZEMOVE, WM_NCDESTROY, WM_TIMER, WM_WINDOWPOSCHANGED,
    };

    struct Live {
        stream: *mut Streaming,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        modal: Modal,
        panic: Option<Box<dyn std::any::Any + Send>>,
    }

    thread_local! {
        static LIVE: Cell<Option<Live>> = const { Cell::new(None) };
        static ACTIVE: Cell<bool> = const { Cell::new(false) };
    }

    pub(in crate::stream) fn active() -> bool {
        ACTIVE.get()
    }

    impl Streaming {
        /// Observe this window without taking SDL's one message hook from the touchpad.
        pub fn watch_moves(window: *mut SDL_Window) {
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
        ) -> bool {
            LIVE.set(Some(Live {
                stream: self,
                window,
                renderer,
                modal: Modal::default(),
                panic: None,
            }));
            // SAFETY: this thread owns the live window, event and renderer. The callback
            // catches any panic so it cannot unwind through Windows or outlive this borrow.
            let got = unsafe { SDL_WaitEventTimeout(event, ms) };
            let live = LIVE.take().expect("window event scope");
            if ACTIVE.replace(false) {
                self.direct_motion.presenting(None);
            }
            if let Some(payload) = live.panic {
                std::panic::resume_unwind(payload);
            }
            got
        }
    }

    impl Live {
        fn handle(&mut self, msg: u32) {
            // SAFETY: only on the owning thread inside next_window_event. LIVE is empty until this
            // borrow ends, including if DXGI sends a message during a resize.
            let stream = unsafe { &mut *self.stream };
            match msg {
                WM_ENTERSIZEMOVE | WM_ENTERMENULOOP if self.modal.enter() => {
                    // Before SDL_ResetKeyboard, so held keys are released through the same
                    // filter that marks each forwarded key and click for the outer loop.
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
                    // A plain video pass. UI and private overlays must never be painted over.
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
                    stream.present(self.renderer, |_, _| {});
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
            let Some(mut live) = LIVE.take() else {
                // SAFETY: forward a recursive call without touching the lent stream.
                return unsafe { DefSubclassProc(hwnd, msg, w, l) };
            };
            if live.window as usize == window && live.panic.is_none() {
                if msg == WM_CLOSE {
                    // SAFETY: ask Windows to end the drag. SDL still queues the close.
                    let _ =
                        unsafe { PostMessageW(Some(hwnd), WM_CANCELMODE, WPARAM(0), LPARAM(0)) };
                }
                if let Err(payload) =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live.handle(msg)))
                {
                    live.panic = Some(payload);
                    live.modal.closing = true;
                }
            }
            LIVE.set(Some(live));
        }
        // SAFETY: the original arguments, forwarded once even on a nested call.
        unsafe {
            if msg == WM_NCDESTROY {
                let _ = RemoveWindowSubclass(hwnd, Some(message), id);
            }
            DefSubclassProc(hwnd, msg, w, l)
        }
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
