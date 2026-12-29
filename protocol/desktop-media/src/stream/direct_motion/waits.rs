//! The main thread's waits around a present, reading its keys and clicks meanwhile on Windows and
//! macOS.
//!
//! Windows hands a window's input to the thread that made it, the main loop's: keys unless the
//! system keys hook takes them, and the desktop pointer's moves and clicks (a captured mouse has
//! SDL's raw input thread). It took none while V-Sync held it, so they waited up to a refresh.
//! Most of that time Nightjar waits by itself, for the scan, the picture's turn or the swap
//! chain, and [`delay_ns`] reads the input there: SDL makes its events of it and the filter sends
//! them, on this thread.
//!
//! It takes keys and the pointer's messages from the front of the queue, and stops at the first
//! other one for the rest of the wait. So input keeps its order, a click on the window's frame
//! starts no move or resize loop inside the present, and the rest is the main loop's as before.
//! Messages other threads send (a focus change among them) are not taken here either.
//!
//! macOS gives the main thread every key and click, and with a captured mouse its moves too unless
//! GameController reports them. `cocoa` takes them by the same rules from the application's queue.

use std::sync::atomic::Ordering;

use sdl3_sys::everything::SDL_DelayNS;

use super::{Rules, Shared, lock};

/// Waits `ns` as `SDL_DelayNS` does, reading input that comes to this thread meanwhile while the
/// main loop has lent the filter what it needs ([`super::DirectMotion::presenting`]).
pub(in crate::stream) fn delay_ns(ns: u64) {
    #[cfg(windows)]
    if queue::delay(ns) {
        return;
    }
    #[cfg(target_os = "macos")]
    let ns = cocoa::read_input(ns);
    // SAFETY: a plain high-resolution timer sleep.
    unsafe { SDL_DelayNS(ns) };
}

/// Whether [`delay_ns`] reads input now, so a wait in it serves the player better than one in the
/// system's present. Metal's present asks nothing of the kind.
#[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
pub(in crate::stream) fn reads_input() -> bool {
    #[cfg(windows)]
    let reads = queue::is_open();
    #[cfg(not(windows))]
    let reads = false;
    reads
}

/// Whether input the filter would send comes through the main thread on Windows: keys without this
/// stream's hook on the keyboard (`keys_hooked`), and the desktop pointer. The value says whether
/// the pointer's messages may be taken: with a captured mouse too, where SDL makes nothing of a
/// move, so none keeps the keys behind it waiting; not while the touchpad's contacts go to the PC,
/// which the main loop tells from its pointer.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn through_main_thread(rules: Rules, keys_hooked: bool, touchpad: bool) -> Option<bool> {
    rules.keys?;
    let clicks = rules.clicks.filter(|_| !touchpad);
    let desktop_pointer = clicks.is_some_and(|clicks| clicks.pointer.is_some());
    (!keys_hooked || desktop_pointer).then_some(clicks.is_some())
}

/// Whether a window message is input to take during a wait. WM_SYSCHAR is not: Alt+Space opens the
/// window's menu there. Neither are touch and pens, nor the frame's mouse messages.
#[cfg_attr(not(windows), allow(dead_code))]
fn takes(message: u32, pointer: bool) -> bool {
    match message {
        // WM_KEYDOWN, WM_KEYUP, WM_CHAR, WM_DEADCHAR, WM_SYSKEYDOWN, WM_SYSKEYUP.
        0x0100..=0x0105 => true,
        // WM_MOUSEMOVE to WM_MOUSEHWHEEL.
        0x0200..=0x020E => pointer,
        _ => false,
    }
}

/// The end of a Mac's wait that is a plain sleep: an event that comes last takes its time to go
/// through AppKit and SDL, which may not hold the present up.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const SLEPT_NS: u64 = 500_000;

/// How long a Mac's wait of `ns` reads input before it only sleeps; None where it is too short to.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn reading_ns(ns: u64) -> Option<u64> {
    ns.checked_sub(SLEPT_NS).filter(|&reading| reading > 0)
}

/// Whether `stream`'s main loop has lent the filter its keys for a present on a Mac, whose keys all
/// come through the main thread. The value is [`through_main_thread`]'s.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn lent<I>(stream: &Shared<I>) -> Option<bool> {
    let rules = lock(&stream.frozen).rules?;
    through_main_thread(rules, false, stream.touchpad.load(Ordering::Acquire))
}

/// What a Mac's event says of itself.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
struct MacEvent {
    /// `NSEventType`.
    kind: usize,
    /// `NSEventModifierFlags`.
    held: usize,
    /// A key's virtual key code, 0 for other events.
    key: u16,
    /// A press of a mouse button is on the picture, clear of the window's frame.
    on_picture: bool,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl MacEvent {
    const CONTROL: usize = 1 << 18;
    const COMMAND: usize = 1 << 20;
    const FUNCTION: usize = 1 << 23;

    /// The events a wait looks at: all but the trackpad's touches, gestures and pressure, and the
    /// system's, such as media keys. Those stay in the queue for the main loop, and input behind
    /// them passes them by intent: they say nothing about the window, and a finger at rest would
    /// keep every key waiting.
    const LOOKED_AT: u64 = !(1 << 14 // SystemDefined
        | 1 << 18 // Rotate
        | 1 << 19 // BeginGesture
        | 1 << 20 // EndGesture
        | 1 << 29 // Gesture
        | 1 << 30 // Magnify
        | 1 << 31 // Swipe
        | 1 << 32 // SmartMagnify
        | 1 << 34); // Pressure

    /// Whether the event is input to take during a wait (`pointer`: the pointer's as well). Not a
    /// press AppKit may act on itself: a menu's shortcut, or a click that moves, resizes or closes
    /// the window and returns only once the button is up.
    fn taken(self, pointer: bool) -> bool {
        match self.kind {
            // KeyDown.
            10 => !self.may_be_a_menus(),
            // KeyUp, FlagsChanged.
            11 | 12 => true,
            // LeftMouseDown, RightMouseDown, OtherMouseDown. Control and Command drag a window by
            // any point of it where that is switched on.
            1 | 3 | 25 => {
                let drags = Self::CONTROL | Self::COMMAND;
                pointer && self.on_picture && self.held & drags != drags
            }
            // The buttons' releases, MouseMoved, the drags and ScrollWheel.
            2 | 4 | 26 | 5 | 6 | 7 | 27 | 22 => pointer,
            _ => false,
        }
    }

    /// Whether a press may be a menu's shortcut: with Command, or with the Globe key. The arrows,
    /// F1 and the like carry the Globe key's flag at all times; with Control they move the window.
    fn may_be_a_menus(self) -> bool {
        // F17, F18, F19, F20, then F5 to Up with F1, Home and the like among them.
        let function_key = matches!(self.key, 0x40 | 0x4F | 0x50 | 0x5A | 0x60..=0x7E);
        self.held & Self::COMMAND != 0
            || (self.held & Self::FUNCTION != 0
                && (!function_key || self.held & Self::CONTROL != 0))
    }
}

/// Whether `at` is in the part of a window that is its picture's: `picture` (x, y, width, height)
/// without the rim where a press resizes a window that can be (`resizes`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn on_picture(at: (f64, f64), picture: (f64, f64, f64, f64), resizes: bool) -> bool {
    /// A guess in points, on the wide side, as AppKit does not tell how far in its own reaches. A
    /// press left out for nothing only waits for the main loop.
    const RIM: f64 = 16.0;
    let rim = if resizes { RIM } else { 0.0 };
    let within = |at: f64, from: f64, size: f64| at >= from + rim && at < from + size - rim;
    within(at.0, picture.0, picture.2) && within(at.1, picture.1, picture.3)
}

/// The application's queue on a Mac. SDL reads it the same way, on this thread too: its
/// `sendEvent:` makes SDL's events of what AppKit is handed.
#[cfg(target_os = "macos")]
mod cocoa {
    use std::ffi::CStr;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};

    use objc2::encode::{Encode, Encoding};
    use objc2::rc::autoreleasepool;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use sdl3_sys::everything::*;

    use super::super::{lock, served};
    use super::{MacEvent, lent, on_picture, reading_ns};

    /// The run loop's mode for these waits, one of their own: in the usual ones, timers, the main
    /// queue's blocks, the display link and Core Animation run as well, inside the present. What the
    /// system sends comes in it; what other threads post waits for the main loop.
    pub(super) const MODE: &CStr = c"NightjarPresentWait";

    /// `NSWindowStyleMaskResizable` and `NSWindowStyleMaskFullScreen`.
    const RESIZABLE: usize = 1 << 3;
    const FULLSCREEN: usize = 1 << 14;

    #[repr(C)]
    struct Point {
        x: f64,
        y: f64,
    }

    // SAFETY: an `NSPoint`, by the name Objective-C knows it.
    unsafe impl Encode for Point {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    struct Size {
        width: f64,
        height: f64,
    }

    // SAFETY: an `NSSize`, as above.
    unsafe impl Encode for Size {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    struct Rect {
        origin: Point,
        size: Size,
    }

    // SAFETY: an `NSRect`, as above.
    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
    }

    /// Reads input for most of a wait of `ns` while the main loop has lent the filter what it needs.
    /// Returns what is left of the wait, whether it read any or not.
    pub(super) fn read_input(ns: u64) -> u64 {
        let Some(reading) = reading_ns(ns) else {
            return ns;
        };
        let begun = Instant::now();
        if let Some((window, pointer)) = readable() {
            // SAFETY: on the main thread, with SDL's live window, which only this thread closes.
            autoreleasepool(|_| unsafe {
                take_input(window, pointer, begun + Duration::from_nanos(reading));
            });
        }
        ns.saturating_sub(u64::try_from(begun.elapsed().as_nanos()).unwrap_or(u64::MAX))
    }

    /// The window whose input this thread may read now, and whether the pointer's is with it. Only
    /// ever one on the main thread.
    fn readable() -> Option<(*mut AnyObject, bool)> {
        // SAFETY: takes no arguments and never fails.
        if unsafe { libc::pthread_main_np() } == 0 {
            return None;
        }
        // The locks are free again before an event reaches the filter.
        let stream = lock(served())
            .iter()
            .find(|stream| stream.primary.load(Ordering::Acquire))
            .cloned()?;
        let pointer = lent(&stream)?;
        Some((focused_window()?, pointer))
    }

    /// The `NSWindow` with the keyboard, which the stream's is while it lends its keys. None while a
    /// text field has them: the input method may open windows of its own.
    fn focused_window() -> Option<*mut AnyObject> {
        // SAFETY: on the main thread.
        let window = unsafe {
            let window = SDL_GetKeyboardFocus();
            if window.is_null() || SDL_TextInputActive(window) {
                return None;
            }
            SDL_GetPointerProperty(
                SDL_GetWindowProperties(window),
                SDL_PROP_WINDOW_COCOA_WINDOW_POINTER,
                std::ptr::null_mut(),
            )
        };
        (!window.is_null()).then_some(window.cast())
    }

    /// Hands `window` its input from the front of the queue until `until`, or until something the
    /// main loop has to handle first is there: a focus change, another window's event.
    ///
    /// # Safety
    /// On the main thread, inside an autorelease pool; `window` is a live `NSWindow`.
    pub(super) unsafe fn take_input(window: *mut AnyObject, pointer: bool, until: Instant) {
        // SAFETY: AppKit's own calls by their documented types, on the main thread.
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let mode: *mut AnyObject =
                msg_send![class!(NSString), stringWithUTF8String: MODE.as_ptr()];
            loop {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return;
                }
                let until: *mut AnyObject =
                    msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: left.as_secs_f64()];
                let next: *mut AnyObject = msg_send![app,
                    nextEventMatchingMask: MacEvent::LOOKED_AT,
                    untilDate: until,
                    inMode: mode,
                    dequeue: false];
                if next.is_null() || !is_input(next, window, pointer) {
                    return;
                }
                let taken: *mut AnyObject = msg_send![app,
                    nextEventMatchingMask: MacEvent::LOOKED_AT,
                    untilDate: std::ptr::null_mut::<AnyObject>(),
                    inMode: mode,
                    dequeue: true];
                if taken.is_null() {
                    return;
                }
                // Another may have been put in front since the look (`postEvent:atStart:`).
                if !is_input(taken, window, pointer) {
                    let () = msg_send![app, postEvent: taken, atStart: true];
                    return;
                }
                let () = msg_send![app, sendEvent: taken];
            }
        }
    }

    /// Whether `next` is input of `window`'s that a wait takes ([`MacEvent::taken`]).
    ///
    /// # Safety
    /// As for [`event`].
    unsafe fn is_input(next: *mut AnyObject, window: *mut AnyObject, pointer: bool) -> bool {
        // SAFETY: the caller's objects.
        unsafe {
            let its: *mut AnyObject = msg_send![next, window];
            its == window && event(next, window).taken(pointer)
        }
    }

    /// What the rules ask of `event`, one of `window`'s.
    ///
    /// # Safety
    /// A live `NSEvent` and `NSWindow`, on the main thread.
    unsafe fn event(event: *mut AnyObject, window: *mut AnyObject) -> MacEvent {
        // SAFETY: the caller's objects; a key code is asked of key events only, which others raise at.
        unsafe {
            let kind: usize = msg_send![event, type];
            MacEvent {
                kind,
                held: msg_send![event, modifierFlags],
                key: if matches!(kind, 10..=12) {
                    msg_send![event, keyCode]
                } else {
                    0
                },
                on_picture: matches!(kind, 1 | 3 | 25) && {
                    let at: Point = msg_send![event, locationInWindow];
                    let picture: Rect = msg_send![window, contentLayoutRect];
                    let style: usize = msg_send![window, styleMask];
                    on_picture(
                        (at.x, at.y),
                        (
                            picture.origin.x,
                            picture.origin.y,
                            picture.size.width,
                            picture.size.height,
                        ),
                        style & (RESIZABLE | FULLSCREEN) == RESIZABLE,
                    )
                },
            }
        }
    }
}

#[cfg(windows)]
pub(super) mod queue {
    use std::cell::Cell;

    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
        TIMER_ALL_ACCESS, WaitForSingleObject,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
        PEEK_MESSAGE_REMOVE_TYPE, PM_NOREMOVE, PM_REMOVE, PeekMessageW, QS_HOTKEY, QS_INPUT,
        QS_POINTER, QS_POSTMESSAGE, QS_TIMER, QS_TOUCH, QUEUE_STATUS_FLAGS, TranslateMessage,
    };
    use windows::core::PCWSTR;

    /// All that waits in the queue but what other threads send and painting. Taking input needs to
    /// see whatever is ahead of it.
    const WAITING: QUEUE_STATUS_FLAGS = QUEUE_STATUS_FLAGS(
        QS_INPUT.0 | QS_TOUCH | QS_POINTER | QS_POSTMESSAGE.0 | QS_HOTKEY.0 | QS_TIMER.0,
    );
    /// The same for `PeekMessageW` (the PM_QS_ flags).
    const PEEKED: PEEK_MESSAGE_REMOVE_TYPE = PEEK_MESSAGE_REMOVE_TYPE(WAITING.0 << 16);
    /// Messages taken before the wait looks at its time again.
    const AT_ONCE: usize = 32;
    /// Wakes in a row that found nothing to take before the wait leaves the queue alone.
    const IDLE_WAKES: u32 = 8;
    /// Past its time by this much, a wait ends without its timer.
    const OVERDUE_MS: u64 = 100;

    /// The window whose input is read, and whether the pointer's is.
    #[derive(Clone, Copy)]
    struct Window {
        hwnd: HWND,
        pointer: bool,
    }

    /// This thread's timer, of the kind `SDL_DelayNS` waits on.
    struct Timer(HANDLE);

    impl Timer {
        fn new() -> Option<Self> {
            // SAFETY: an unnamed timer; the handle is this struct's.
            match unsafe {
                CreateWaitableTimerExW(
                    None,
                    PCWSTR::null(),
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS.0,
                )
            } {
                Ok(handle) => Some(Self(handle)),
                Err(error) => {
                    eprintln!(
                        "nightjar: keys and clicks through the window wait out V-Sync: no timer ({error})"
                    );
                    None
                }
            }
        }

        fn start(&self, ns: u64) -> bool {
            // Negative: from now on, in 100 ns.
            let due = -i64::try_from(ns / 100).unwrap_or(i64::MAX).max(1);
            // SAFETY: this struct's timer.
            unsafe { SetWaitableTimer(self.0, &due, 0, None, None, false) }.is_ok()
        }
    }

    impl Drop for Timer {
        fn drop(&mut self) {
            // SAFETY: this struct's handle, used no more.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    thread_local! {
        static OPEN: Cell<Option<Window>> = const { Cell::new(None) };
        static TIMER: Option<Timer> = Timer::new();
    }

    /// From now on this thread's waits read the input of `hwnd`, a window of its own.
    pub(in super::super) fn open(hwnd: isize, pointer: bool) {
        let hwnd = HWND(hwnd as *mut _);
        OPEN.set((!hwnd.is_invalid()).then_some(Window { hwnd, pointer }));
    }

    pub(in super::super) fn close() {
        OPEN.set(None);
    }

    pub(super) fn is_open() -> bool {
        OPEN.get().is_some()
    }

    /// False when this thread reads no input now: nothing waited yet.
    pub(super) fn delay(ns: u64) -> bool {
        OPEN.get().is_some_and(|window| {
            TIMER.with(|timer| {
                timer
                    .as_ref()
                    .filter(|timer| timer.start(ns))
                    .inspect(|timer| wait(timer.0, ns, window))
                    .is_some()
            })
        })
    }

    enum Took {
        Input,
        Nothing,
        /// Something the main loop has to handle first.
        Other,
    }

    fn wait(timer: HANDLE, ns: u64, window: Window) {
        let limit_ms = u32::try_from(ns / 1_000_000 + OVERDUE_MS).unwrap_or(u32::MAX - 1);
        let mut idle = 0;
        while idle < IDLE_WAKES {
            // The timer comes first when both are ready.
            // SAFETY: a live timer of this thread.
            let woke = unsafe {
                MsgWaitForMultipleObjectsEx(Some(&[timer]), limit_ms, WAITING, MWMO_INPUTAVAILABLE)
            };
            if woke.0 != WAIT_OBJECT_0.0 + 1 {
                if woke == WAIT_OBJECT_0 || woke == WAIT_TIMEOUT {
                    return;
                }
                break;
            }
            match take_input(window) {
                Took::Input => idle = 0,
                Took::Nothing => idle += 1,
                Took::Other => break,
            }
        }
        // The rest of the wait, without the queue.
        // SAFETY: the same timer.
        unsafe { WaitForSingleObject(timer, limit_ms) };
    }

    /// Hands the input at the front of this thread's queue to its window, oldest first.
    fn take_input(window: Window) -> Took {
        for taken in 0..AT_ONCE {
            let mut next = MSG::default();
            // SAFETY: this thread's own queue; `next` is a live MSG.
            let waits =
                unsafe { PeekMessageW(&mut next, None, 0, 0, PM_NOREMOVE | PEEKED) }.as_bool();
            if !waits {
                return if taken == 0 {
                    Took::Nothing
                } else {
                    Took::Input
                };
            }
            let kind = next.message;
            if next.hwnd != window.hwnd || !super::takes(kind, window.pointer) {
                return Took::Other;
            }
            // SAFETY: as above; the message goes to this thread's own window.
            unsafe {
                if PeekMessageW(&mut next, Some(window.hwnd), kind, kind, PM_REMOVE | PEEKED)
                    .as_bool()
                {
                    let _ = TranslateMessage(&next);
                    DispatchMessageW(&next);
                }
            }
        }
        Took::Input
    }
}

#[cfg(test)]
mod tests;
