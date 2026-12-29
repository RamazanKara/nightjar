//! Tests for reading a window's input during a wait: what is taken, in which order, and when.

use super::super::{ClickRules, KeyRules, Rules};
use super::*;
use crate::stream::mouse_mode::PointerMap;

fn rules(desktop_pointer: bool) -> Rules {
    Rules {
        keys: Some(KeyRules {
            system_keys: false,
            right_alt_as_meta: false,
            swap_macos_modifiers: false,
        }),
        clicks: Some(ClickRules {
            nav_buttons: true,
            shift_wheel_vertical: false,
            pointer: desktop_pointer.then_some(PointerMap {
                rect: (0.0, 0.0, 1920.0, 1080.0),
                flipped: false,
                density: 1.0,
                window: (1920.0, 1080.0),
                picture: (1920, 1080),
            }),
        }),
        pads: true,
        pads_local_actions: true,
        stick_points: false,
        right_drag: false,
    }
}

/// With the hook on the keyboard and a captured mouse nothing the filter sends comes through the
/// main thread, so its waits stay plain sleeps.
#[test]
fn only_input_through_the_main_thread_is_read_in_its_waits() {
    assert_eq!(through_main_thread(rules(false), true, false), None);
    assert_eq!(through_main_thread(rules(false), false, false), Some(true));
    assert_eq!(through_main_thread(rules(true), true, false), Some(true));
    // The touchpad's pointer is the main loop's to tell apart: its messages stop the wait's reading.
    assert_eq!(through_main_thread(rules(true), true, true), None);
    assert_eq!(through_main_thread(rules(true), false, true), Some(false));
    // The menu has the keys, or the capture is gone.
    let menu = Rules {
        keys: None,
        ..rules(true)
    };
    assert_eq!(through_main_thread(menu, false, false), None);
}

#[test]
fn a_wait_takes_keys_and_the_pointers_messages_only() {
    for key in 0x0100..=0x0105 {
        assert!(takes(key, false) && takes(key, true), "{key:#x}");
    }
    for pointer in 0x0200..=0x020E {
        assert!(
            !takes(pointer, false) && takes(pointer, true),
            "{pointer:#x}"
        );
    }
    for (other, name) in [
        (0x0008, "WM_KILLFOCUS"),
        (0x0012, "WM_QUIT"),
        (0x00A1, "WM_NCLBUTTONDOWN"),
        (0x00FF, "WM_INPUT"),
        (0x0106, "WM_SYSCHAR"),
        (0x0112, "WM_SYSCOMMAND"),
        (0x0246, "WM_POINTERDOWN"),
        (0x02A3, "WM_MOUSELEAVE"),
        (0x8000, "WM_APP"),
    ] {
        assert!(!takes(other, true), "{name}");
    }
}

/// On a window of the test's own.
#[cfg(windows)]
mod window {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, MSG, PM_REMOVE, PeekMessageW,
        PostMessageW, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_KEYDOWN, WM_KEYUP,
        WM_MOUSEMOVE, WNDCLASSW,
    };
    use windows::core::w;

    use super::super::{delay_ns, queue};
    use super::rules;
    use crate::stream::render::delay_lent;

    const F13: usize = 0x7C;
    const F14: usize = 0x7D;

    thread_local! {
        static SEEN: RefCell<Vec<(u32, usize, Instant)>> = const { RefCell::new(Vec::new()) };
    }

    unsafe extern "system" fn note(hwnd: HWND, kind: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if kind < WM_KEYDOWN {
            // SAFETY: Windows' own arguments.
            return unsafe { DefWindowProcW(hwnd, kind, w, l) };
        }
        SEEN.with_borrow_mut(|seen| seen.push((kind, w.0, Instant::now())));
        LRESULT(0)
    }

    fn seen() -> Vec<(u32, usize)> {
        SEEN.with_borrow(|seen| seen.iter().map(|&(kind, w, _)| (kind, w)).collect())
    }

    struct Window(HWND);

    impl Window {
        fn new() -> Self {
            let class = WNDCLASSW {
                lpfnWndProc: Some(note),
                lpszClassName: w!("nightjar-wait-test"),
                ..Default::default()
            };
            // SAFETY: a plain class and a message-only window of it, on this thread.
            unsafe {
                RegisterClassW(&class);
                Self(
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        class.lpszClassName,
                        w!("wait"),
                        WINDOW_STYLE(0),
                        0,
                        0,
                        0,
                        0,
                        Some(HWND_MESSAGE),
                        None,
                        None,
                        None,
                    )
                    .expect("a message-only window"),
                )
            }
        }

        fn id(&self) -> isize {
            self.0.0 as isize
        }

        /// What still waits in this thread's queue, taken out.
        fn left(&self) -> Vec<(u32, usize)> {
            let mut left = Vec::new();
            let mut message = MSG::default();
            // SAFETY: this thread's queue; `message` is live.
            while unsafe { PeekMessageW(&mut message, Some(self.0), 0, 0, PM_REMOVE) }.as_bool() {
                left.push((message.message, message.wParam.0));
            }
            left
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            queue::close();
            // SAFETY: this thread's window.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    fn post(window: isize, kind: u32, key: usize) {
        // SAFETY: posting to a window by its handle, from any thread.
        unsafe { PostMessageW(Some(HWND(window as *mut _)), kind, WPARAM(key), LPARAM(0)) }
            .expect("posted");
    }

    /// Keys and moves are handed over in their order, up to the first message that is the main
    /// loop's; what comes after that one stays behind it.
    #[test]
    fn input_is_read_in_its_order_up_to_another_message() {
        let window = Window::new();
        for (kind, key) in [
            (WM_KEYDOWN, F13),
            (WM_MOUSEMOVE, 0),
            (WM_KEYUP, F13),
            (WM_APP, 0),
            (WM_KEYDOWN, F14),
        ] {
            post(window.id(), kind, key);
        }
        queue::open(window.id(), true);
        let begun = Instant::now();
        assert!(queue::delay(20_000_000));
        assert!(
            begun.elapsed() >= Duration::from_millis(19),
            "waits its time out"
        );
        assert_eq!(
            seen(),
            [(WM_KEYDOWN, F13), (WM_MOUSEMOVE, 0), (WM_KEYUP, F13)]
        );
        assert_eq!(window.left(), [(WM_APP, 0), (WM_KEYDOWN, F14)]);
    }

    /// Without the pointer a move holds the keys behind it back.
    #[test]
    fn a_move_that_is_not_taken_keeps_the_key_behind_it() {
        let window = Window::new();
        post(window.id(), WM_MOUSEMOVE, 0);
        post(window.id(), WM_KEYDOWN, F13);
        queue::open(window.id(), false);
        assert!(queue::delay(5_000_000));
        assert!(seen().is_empty());
        assert_eq!(window.left(), [(WM_MOUSEMOVE, 0), (WM_KEYDOWN, F13)]);
    }

    /// A key pressed during the wait is handed over then, not at its end.
    #[test]
    fn a_key_that_comes_during_the_wait_is_read_then() {
        let window = Window::new();
        queue::open(window.id(), true);
        let id = window.id();
        let begun = Instant::now();
        let presses = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            post(id, WM_KEYDOWN, F13);
        });
        assert!(queue::delay(400_000_000));
        assert!(begun.elapsed() >= Duration::from_millis(399));
        presses.join().unwrap();
        let at = SEEN.with_borrow(|seen| seen.first().expect("the key").2);
        assert!(at - begun < Duration::from_millis(300), "{:?}", at - begun);
    }

    /// The main loop's last wait before a picture is up to 1.5 ms long: a key is read in it too,
    /// once and without cutting the wait short, and then the queue is the main loop's again.
    #[test]
    fn the_last_wait_before_a_picture_reads_a_key_and_lasts_its_time() {
        let window = Window::new();
        let mut read = 0;
        for _ in 0..50 {
            post(window.id(), WM_KEYDOWN, F13);
            let begun = Instant::now();
            delay_lent(
                1_400_000,
                || rules(true),
                |rules| match rules {
                    Some(_) => queue::open(window.id(), true),
                    None => queue::close(),
                },
                delay_ns,
            );
            assert!(begun.elapsed() >= Duration::from_micros(1_300));
            assert!(!queue::is_open());
            // A busy machine may only get to the queue when the time is up.
            let seen = SEEN.take().len();
            assert_eq!(seen + window.left().len(), 1);
            read += seen;
        }
        assert!(read > 0);
    }

    /// Outside a present nothing is read, and the caller sleeps as before.
    #[test]
    fn a_closed_wait_leaves_the_queue_alone() {
        let window = Window::new();
        post(window.id(), WM_KEYDOWN, F13);
        assert!(!queue::is_open() && !queue::delay(1_000_000));
        queue::open(window.id(), true);
        queue::close();
        assert!(!queue::delay(1_000_000));
        assert!(seen().is_empty());
        assert_eq!(window.left(), [(WM_KEYDOWN, F13)]);
    }
}
