//! Tests for reading a window's input during a wait: what is taken, in which order, and when.

use super::super::sc26_warp_echo_tests::test_shared;
use super::super::{ClickRules, KeyRules, Rules};
use super::*;
use crate::stream::mouse_mode::PointerMap;

fn rules(desktop_pointer: bool) -> Rules {
    Rules {
        keys: Some(KeyRules {
            system_keys: false,
            right_alt_as_meta: false,
            swap_macos_modifiers: false,
            command_as_ctrl: false,
        }),
        clicks: Some(ClickRules {
            nav_buttons: true,
            shift_wheel_vertical: false,
            scroll_speed: 100,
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

/// A Mac's wait reads until shortly before its time and sleeps the rest, also in all.
#[test]
fn a_macs_wait_reads_until_shortly_before_its_time() {
    assert_eq!(reading_ns(8_000_000), Some(7_500_000));
    assert_eq!(reading_ns(SLEPT_NS + 1), Some(1));
    for short in [0, 1, SLEPT_NS - 1, SLEPT_NS] {
        assert_eq!(reading_ns(short), None, "{short} ns only sleep");
    }
    for ns in [600_000, 4_166_667, 16_666_667, u64::MAX] {
        assert_eq!(reading_ns(ns).unwrap() + SLEPT_NS, ns);
    }
}

/// Outside a present, and while the menu has the keys, a Mac's wait reads nothing.
#[test]
fn a_macs_wait_reads_only_what_the_main_loop_has_lent() {
    let stream = test_shared(false);
    assert_eq!(lent(&stream), None);
    let lend = |rules| lock(&stream.frozen).rules = Some(rules);
    lend(rules(false));
    assert_eq!(lent(&stream), Some(true));
    // The touchpad's pointer is the main loop's to tell apart.
    stream.touchpad.store(true, Ordering::Release);
    assert_eq!(lent(&stream), Some(false));
    stream.touchpad.store(false, Ordering::Release);
    lend(Rules {
        clicks: None,
        ..rules(true)
    });
    assert_eq!(lent(&stream), Some(false));
    lend(Rules {
        keys: None,
        ..rules(true)
    });
    assert_eq!(lent(&stream), None);
}

fn mac_event(kind: usize) -> MacEvent {
    MacEvent {
        kind,
        held: 0,
        key: 0,
        on_picture: true,
    }
}

#[test]
fn a_macs_wait_takes_keys_and_the_pointers_events_only() {
    for (key, name) in [(10, "KeyDown"), (11, "KeyUp"), (12, "FlagsChanged")] {
        let event = mac_event(key);
        assert!(event.taken(false) && event.taken(true), "{name}");
    }
    // The three buttons' presses and releases, MouseMoved, the three drags and ScrollWheel.
    for pointer in [1, 3, 25, 2, 4, 26, 5, 6, 7, 27, 22] {
        let event = mac_event(pointer);
        assert!(!event.taken(false) && event.taken(true), "{pointer}");
    }
    for (other, name) in [
        (8, "MouseEntered"),
        (9, "MouseExited"),
        (13, "AppKitDefined: a focus change, a moved window"),
        (14, "SystemDefined"),
        (15, "ApplicationDefined"),
        (16, "Periodic"),
        (17, "CursorUpdate"),
        (23, "TabletPoint"),
        (24, "TabletProximity"),
        (29, "Gesture"),
        (34, "Pressure"),
        (64, "one of a later macOS"),
    ] {
        assert!(!mac_event(other).taken(true), "{name}");
    }
}

/// A wait looks past the trackpad and the system's events, and stops at any other it does not take.
#[test]
fn a_macs_wait_sees_all_that_concerns_the_window() {
    let looked_at = |kind: u32| MacEvent::LOOKED_AT & (1 << kind) != 0;
    for kind in 0..64 {
        let passed_by = matches!(kind, 14 | 18..=20 | 29..=32 | 34);
        assert_eq!(looked_at(kind), !passed_by, "{kind}");
        assert!(
            looked_at(kind) || !mac_event(kind as usize).taken(true),
            "{kind}"
        );
    }
}

/// A press a menu may act on is the main loop's, its release and the modifiers are not.
#[test]
fn a_macs_wait_leaves_the_menus_shortcuts_alone() {
    const SHIFT: usize = 1 << 17;
    const OPTION: usize = 1 << 19;
    const KEYPAD: usize = 1 << 21;
    let (control, command, globe) = (MacEvent::CONTROL, MacEvent::COMMAND, MacEvent::FUNCTION);
    let press = |key, held| {
        MacEvent {
            held,
            key,
            ..mac_event(10)
        }
        .taken(true)
    };
    let (q, f, left, f4) = (0x0C, 0x03, 0x7B, 0x76);
    for held in [0, SHIFT, control, OPTION, SHIFT | control | OPTION] {
        assert!(press(q, held), "{held:#x}");
    }
    for held in [command, command | SHIFT, command | control, globe] {
        assert!(!press(q, held) && !press(f, held), "{held:#x}");
    }
    // The arrows and F keys have the Globe key's flag without it.
    assert!(press(left, globe | KEYPAD) && press(f4, globe) && press(f4, globe | OPTION));
    assert!(!press(left, globe | KEYPAD | control) && !press(left, globe | command));
    for kind in [11, 12] {
        let event = MacEvent {
            held: command,
            key: q,
            ..mac_event(kind)
        };
        assert!(event.taken(true), "{kind}");
    }
}

/// A press that may move, resize or close the window would not come back before the button is up.
#[test]
fn a_macs_wait_leaves_clicks_on_the_frame_alone() {
    for press in [1, 3, 25] {
        let on_frame = MacEvent {
            on_picture: false,
            ..mac_event(press)
        };
        let drags = MacEvent {
            held: MacEvent::CONTROL | MacEvent::COMMAND,
            ..mac_event(press)
        };
        let one = MacEvent {
            held: MacEvent::CONTROL,
            ..mac_event(press)
        };
        assert!(!on_frame.taken(true) && !drags.taken(true) && one.taken(true));
    }
    // A release ends no such thing, wherever it is.
    let release = MacEvent {
        on_picture: false,
        ..mac_event(2)
    };
    assert!(release.taken(true));

    let picture = (0.0, 0.0, 1280.0, 720.0);
    assert!(on_picture((640.0, 360.0), picture, true));
    // The title bar is above it.
    assert!(
        !on_picture((640.0, 730.0), picture, true) && !on_picture((640.0, 720.0), picture, false)
    );
    for rim in [(3.0, 360.0), (1277.0, 360.0), (640.0, 3.0), (640.0, 717.0)] {
        assert!(!on_picture(rim, picture, true), "{rim:?} resizes");
        assert!(on_picture(rim, picture, false), "{rim:?} in fullscreen");
    }
    assert!(!on_picture((f64::NAN, 360.0), picture, false));
}

/// On AppKit's queue. It hands events out on the main thread only, which the test runner keeps until
/// it ends: the test starts itself again and looks at the queue in that process's exit.
#[cfg(target_os = "macos")]
mod mac {
    use std::cell::{Cell, RefCell};
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use objc2::encode::{Encode, Encoding};
    use objc2::rc::autoreleasepool;
    use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Sel};
    use objc2::{class, msg_send, sel};

    use super::super::super::{lock, served};
    use super::super::cocoa;

    const AGAIN: &str = "NIGHTJAR_TEST_MAC_WAIT";
    /// The exit code of a process whose looks at the queue all came out right.
    const ALL_RIGHT: i32 = 42;

    const F13: u16 = 0x69;
    const F14: u16 = 0x6B;
    const COMMAND: usize = 1 << 20;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> *const c_void;
    }

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(
            queue: *const c_void,
            context: *mut c_void,
            work: extern "C" fn(*mut c_void),
        );
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point(f64, f64);

    // SAFETY: an `NSPoint`, by the name Objective-C knows it.
    unsafe impl Encode for Point {
        const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    struct Size(f64, f64);

    // SAFETY: an `NSSize`, as above.
    unsafe impl Encode for Size {
        const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
    }

    #[repr(C)]
    struct Rect(Point, Size);

    // SAFETY: an `NSRect`, as above.
    unsafe impl Encode for Rect {
        const ENCODING: Encoding = Encoding::Struct("CGRect", &[Point::ENCODING, Size::ENCODING]);
    }

    thread_local! {
        static SEEN: RefCell<Vec<(usize, u16, Instant)>> = const { RefCell::new(Vec::new()) };
        /// An event to put in front of the queue right after the next look at it.
        static CUTS_IN: Cell<*mut AnyObject> = const { Cell::new(std::ptr::null_mut()) };
    }

    fn key_of(event: *mut AnyObject, kind: usize) -> u16 {
        if matches!(kind, 10 | 11) {
            // SAFETY: a key's event has a key code.
            unsafe { msg_send![event, keyCode] }
        } else {
            0
        }
    }

    /// In the place of SDL's own `sendEvent:`.
    extern "C" fn note(_app: &AnyObject, _name: Sel, event: *mut AnyObject) {
        // SAFETY: the event AppKit or the wait hands over.
        let kind: usize = unsafe { msg_send![event, type] };
        SEEN.with_borrow_mut(|seen| seen.push((kind, key_of(event, kind), Instant::now())));
    }

    /// AppKit's own, with [`CUTS_IN`] after a look that takes nothing out.
    extern "C" fn next_event(
        app: &AnyObject,
        _name: Sel,
        mask: u64,
        until: *mut AnyObject,
        mode: *mut AnyObject,
        dequeue: Bool,
    ) -> *mut AnyObject {
        // SAFETY: the caller's arguments, handed on, and an event of the test's.
        unsafe {
            let next: *mut AnyObject = msg_send![super(app, class!(NSApplication)),
                nextEventMatchingMask: mask,
                untilDate: until,
                inMode: mode,
                dequeue: dequeue];
            if !dequeue.as_bool() {
                let cuts_in = CUTS_IN.replace(std::ptr::null_mut());
                if !cuts_in.is_null() {
                    let () = msg_send![app, postEvent: cuts_in, atStart: true];
                }
            }
            next
        }
    }

    extern "C" fn post_late(app: &AnyObject, _name: Sel, event: *mut AnyObject) {
        // SAFETY: the event `Window::key_after` made, on the main thread.
        unsafe { msg_send![app, postEvent: event, atStart: false] }
    }

    fn seen() -> Vec<(usize, u16)> {
        SEEN.take()
            .iter()
            .map(|&(kind, key, _)| (kind, key))
            .collect()
    }

    /// A window of 640 x 360 with a title bar, on no screen.
    struct Window {
        app: *mut AnyObject,
        window: *mut AnyObject,
    }

    impl Window {
        fn new() -> Self {
            let mut app = ClassBuilder::new("NightjarWaitTestApp", class!(NSApplication))
                .expect("a class of the test's own");
            // SAFETY: `sendEvent:` takes an event and returns nothing, as `note` does. The window is
            // titled, closable and resizable, with a buffer of its own, and made at once.
            unsafe {
                app.add_method(sel!(sendEvent:), note as extern "C" fn(_, _, _));
                app.add_method(sel!(postLate:), post_late as extern "C" fn(_, _, _));
                app.add_method(
                    sel!(nextEventMatchingMask:untilDate:inMode:dequeue:),
                    next_event as extern "C" fn(_, _, _, _, _, _) -> _,
                );
                let app: &AnyClass = app.register();
                let app: *mut AnyObject = msg_send![app, sharedApplication];
                let window: *mut AnyObject = msg_send![class!(NSWindow), alloc];
                let window: *mut AnyObject = msg_send![window,
                    initWithContentRect: Rect(Point(200.0, 200.0), Size(640.0, 360.0)),
                    styleMask: 1_usize | 1 << 1 | 1 << 3,
                    backing: 2_usize,
                    defer: false];
                assert!(!window.is_null());
                let new = Self { app, window };
                new.settle();
                new
            }
        }

        /// AppKit tells a new window where it is, a while after the application has started. Like any
        /// such event it would end a wait's reading.
        fn settle(&self) {
            let latest = Instant::now() + Duration::from_secs(1);
            while !self.left().contains(&(13, 0)) && Instant::now() < latest {
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn number(&self) -> isize {
            // SAFETY: the live window.
            unsafe { msg_send![self.window, windowNumber] }
        }

        fn key_event(&self, kind: usize, key: u16, held: usize) -> *mut AnyObject {
            // SAFETY: a key's event for the live window.
            unsafe {
                let none: *mut AnyObject = msg_send![class!(NSString), string];
                msg_send![class!(NSEvent),
                    keyEventWithType: kind,
                    location: Point(0.0, 0.0),
                    modifierFlags: held,
                    timestamp: 0.0_f64,
                    windowNumber: self.number(),
                    context: std::ptr::null_mut::<AnyObject>(),
                    characters: none,
                    charactersIgnoringModifiers: none,
                    isARepeat: false,
                    keyCode: key]
            }
        }

        fn key(&self, kind: usize, key: u16, held: usize) {
            let event = self.key_event(kind, key, held);
            // SAFETY: the event just made, on the main thread.
            let () = unsafe { msg_send![self.app, postEvent: event, atStart: false] };
        }

        /// A key that comes `secs` into the next wait: by a timer in the waits' own mode, which leaves
        /// out what other threads post. The keyboard's own events do come in it.
        fn key_after(&self, secs: f64, key: u16) {
            let event = self.key_event(10, key, 0);
            // SAFETY: the application keeps the event until it calls `postLate:`, which takes one.
            unsafe {
                let mode: *mut AnyObject =
                    msg_send![class!(NSString), stringWithUTF8String: cocoa::MODE.as_ptr()];
                let modes: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: mode];
                let () = msg_send![self.app,
                    performSelector: sel!(postLate:),
                    withObject: event,
                    afterDelay: secs,
                    inModes: modes];
            }
        }

        fn mouse(&self, kind: usize, at: Point) {
            // SAFETY: an event of the kind AppKit makes for the mouse, for the live window.
            unsafe {
                let event: *mut AnyObject = msg_send![class!(NSEvent),
                    mouseEventWithType: kind,
                    location: at,
                    modifierFlags: 0_usize,
                    timestamp: 0.0_f64,
                    windowNumber: self.number(),
                    context: std::ptr::null_mut::<AnyObject>(),
                    eventNumber: 0_isize,
                    clickCount: 1_isize,
                    pressure: 1.0_f32];
                let () = msg_send![self.app, postEvent: event, atStart: false];
            }
        }

        /// SystemDefined, AppKitDefined or ApplicationDefined.
        fn other_event(&self, kind: usize) -> *mut AnyObject {
            // SAFETY: as above.
            unsafe {
                msg_send![class!(NSEvent),
                    otherEventWithType: kind,
                    location: Point(0.0, 0.0),
                    modifierFlags: 0_usize,
                    timestamp: 0.0_f64,
                    windowNumber: self.number(),
                    context: std::ptr::null_mut::<AnyObject>(),
                    subtype: 0_i16,
                    data1: 0_isize,
                    data2: 0_isize]
            }
        }

        fn other(&self, kind: usize) {
            let event = self.other_event(kind);
            // SAFETY: the event just made, on the main thread.
            let () = unsafe { msg_send![self.app, postEvent: event, atStart: false] };
        }

        fn wait(&self, pointer: bool, ms: u64) -> Duration {
            let begun = Instant::now();
            // SAFETY: on the main thread, with the live window.
            autoreleasepool(|_| unsafe {
                cocoa::take_input(self.window, pointer, begun + Duration::from_millis(ms));
            });
            begun.elapsed()
        }

        /// What still waits in the queue, taken out.
        fn left(&self) -> Vec<(usize, u16)> {
            let mut left = Vec::new();
            loop {
                // SAFETY: the application's queue, on the main thread.
                let next: *mut AnyObject = unsafe {
                    let mode: *mut AnyObject = msg_send![class!(NSString),
                        stringWithUTF8String: c"kCFRunLoopDefaultMode".as_ptr()];
                    msg_send![self.app,
                        nextEventMatchingMask: u64::MAX,
                        untilDate: std::ptr::null_mut::<AnyObject>(),
                        inMode: mode,
                        dequeue: true]
                };
                if next.is_null() {
                    return left;
                }
                // SAFETY: the event just taken.
                let (kind, its): (usize, *mut AnyObject) =
                    unsafe { (msg_send![next, type], msg_send![next, window]) };
                // AppKit has events of its own for a new application.
                if its == self.window {
                    left.push((kind, key_of(next, kind)));
                }
            }
        }
    }

    /// As off the main thread, where AppKit raises.
    #[test]
    fn a_wait_with_nothing_lent_only_sleeps() {
        let left = cocoa::read_input(3_000_000);
        assert!((1..=3_000_000).contains(&left), "{left}");
        let begun = Instant::now();
        super::super::delay_ns(3_000_000);
        assert!(begun.elapsed() >= Duration::from_millis(3));
    }

    #[test]
    fn the_queue_is_read_in_its_order_up_to_what_is_the_main_loops() {
        // SAFETY: the dictionary is only asked for; one leaks in a test.
        if unsafe { CGSessionCopyCurrentDictionary() }.is_null() {
            eprintln!("skipped: nobody is logged in at this Mac's screen, so it has no windows");
            return;
        }
        if std::env::var_os(AGAIN).is_some() {
            // SAFETY: runs once, on the main thread, when the test runner has ended.
            assert_eq!(unsafe { libc::atexit(on_the_main_thread) }, 0);
            return;
        }
        let name = concat!(
            module_path!(),
            "::the_queue_is_read_in_its_order_up_to_what_is_the_main_loops"
        );
        let name = name.split_once("::").expect("a crate's name in front").1;
        let again = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .env(AGAIN, "1")
            .output()
            .expect("this test's own program");
        assert_eq!(
            again.status.code(),
            Some(ALL_RIGHT),
            "{}",
            String::from_utf8_lossy(&again.stderr)
        );
    }

    extern "C" fn on_the_main_thread() {
        let looks = std::panic::catch_unwind(|| autoreleasepool(|_| look_at_the_queue()));
        // SAFETY: ends this process, which is the test's own.
        unsafe { libc::_exit(if looks.is_ok() { ALL_RIGHT } else { 1 }) }
    }

    fn look_at_the_queue() {
        const DOWN: usize = 10;
        const UP: usize = 11;
        const PRESS: usize = 1;
        const RELEASE: usize = 2;
        const MOVED: usize = 5;
        let window = Window::new();

        // The first key and the first move load parts of AppKit, on a slow Mac for longer than the
        // wait measured below.
        window.key(DOWN, F13, 0);
        window.mouse(MOVED, Point(320.0, 180.0));
        window.key(UP, F13, 0);
        window.other(15);
        window.wait(true, 5_000);
        assert_eq!(seen(), [(DOWN, F13), (MOVED, 0), (UP, F13)]);
        assert_eq!(window.left(), [(15, 0)]);

        // In order, past the system's event, up to one that is the main loop's.
        window.key(DOWN, F13, 0);
        window.other(14);
        window.mouse(MOVED, Point(320.0, 180.0));
        window.key(UP, F13, 0);
        window.other(15);
        window.key(DOWN, F14, 0);
        let took = window.wait(true, 40);
        assert_eq!(seen(), [(DOWN, F13), (MOVED, 0), (UP, F13)]);
        assert!(
            took < Duration::from_millis(40),
            "sleeps the rest: {took:?}"
        );
        assert_eq!(window.left(), [(14, 0), (15, 0), (DOWN, F14)]);

        // Without the pointer a move keeps the key behind it waiting.
        window.mouse(MOVED, Point(320.0, 180.0));
        window.key(DOWN, F13, 0);
        window.wait(false, 20);
        assert_eq!(seen(), []);
        assert_eq!(window.left(), [(MOVED, 0), (DOWN, F13)]);

        // What cuts in between the look and the taking is judged by itself: Quit, of the same kind,
        // or an event that is the main loop's goes back in front, and input is taken before the key.
        for (cuts_in, first) in [
            (window.key_event(DOWN, 0x0C, COMMAND), (DOWN, 0x0C)),
            (window.other_event(15), (15, 0)),
        ] {
            window.key(DOWN, F13, 0);
            CUTS_IN.set(cuts_in);
            window.wait(true, 20);
            assert_eq!(seen(), []);
            assert_eq!(window.left(), [first, (DOWN, F13)]);
        }
        window.key(DOWN, F13, 0);
        CUTS_IN.set(window.key_event(DOWN, F14, 0));
        window.wait(true, 20);
        assert_eq!(seen(), [(DOWN, F14), (DOWN, F13)]);
        assert_eq!(window.left(), []);

        // Quit stays the main loop's.
        window.key(DOWN, 0x0C, COMMAND);
        window.wait(true, 20);
        assert_eq!(seen(), []);
        assert_eq!(window.left(), [(DOWN, 0x0C)]);

        // A click on the picture, then one on the title bar.
        window.mouse(PRESS, Point(320.0, 180.0));
        window.mouse(RELEASE, Point(320.0, 180.0));
        window.mouse(PRESS, Point(320.0, 370.0));
        window.wait(true, 20);
        assert_eq!(seen(), [(PRESS, 0), (RELEASE, 0)]);
        assert_eq!(window.left(), [(PRESS, 0)]);

        // A key that comes meanwhile is read then, and the wait goes on.
        window.key_after(0.02, F13);
        let begun = Instant::now();
        let took = window.wait(true, 400);
        assert!(took >= Duration::from_millis(399), "{took:?}");
        let (_, key, at) = SEEN.take()[0];
        assert_eq!(key, F13);
        assert!(at - begun < Duration::from_millis(300), "{:?}", at - begun);

        // Nothing but the queue runs meanwhile: no block of the main queue does.
        static RAN: AtomicBool = AtomicBool::new(false);
        extern "C" fn ran(_: *mut c_void) {
            RAN.store(true, Ordering::Release);
        }
        // SAFETY: the main queue lives as long as the process, and `ran` needs no context.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, std::ptr::null_mut(), ran) };
        window.wait(true, 20);
        assert!(!RAN.load(Ordering::Acquire));

        // With nothing lent the time it took to find that out is off the wait: here for a lock.
        const NS: u64 = 200_000_000;
        let (locked, is_locked) = mpsc::channel();
        let holder = std::thread::spawn(move || {
            let streams = lock(served());
            locked.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(50));
            let released = Instant::now();
            drop(streams);
            released
        });
        is_locked.recv().unwrap();
        let begun = Instant::now();
        let left = Duration::from_nanos(cocoa::read_input(NS));
        let held = holder.join().unwrap().saturating_duration_since(begun);
        let slack = Duration::from_millis(5);
        assert!(
            left + held <= Duration::from_nanos(NS) + slack,
            "{left:?} left after {held:?}"
        );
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
