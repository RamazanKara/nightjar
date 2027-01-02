//! Tests for direct mouse motion, event-ordering marks and adaptive controller polling.

mod drag_queue;

use std::time::Instant;

use super::sc26_warp_echo_tests::{TestInput, motion_event, test_shared};
use super::*;

#[test]
fn speed_scales_and_fractions_carry_over() {
    let mut rest = (0.0, 0.0);
    assert_eq!(scale(&mut rest, 1.0, -1.0, 1.5), Some((1, -1)));
    assert_eq!(
        scale(&mut rest, 1.0, -1.0, 1.5),
        Some((2, -2)),
        "the halves add up"
    );
    assert_eq!(scale(&mut rest, 1.0, 0.0, 0.25), None);
    assert_eq!(rest, (0.25, 0.0));
    assert_eq!(speed_factor(10), 0.25);
    assert_eq!(speed_factor(1000), 4.0);
}

#[test]
fn non_finite_relative_motion_never_poisons_remainder() {
    let mut rest = (0.0, 0.0);
    assert_eq!(scale(&mut rest, 1.0, -1.0, 1.5), Some((1, -1)));
    assert_eq!(rest, (0.5, -0.5));

    // NaN, +/-Infinity, overflowed scaled delta, and non-finite speed must all be ignored
    // without mutating or poisoning the carried sub-pixel remainder.
    for (xrel, yrel, speed) in [
        (f32::NAN, 0.0, 1.0),
        (0.0, f32::NAN, 1.0),
        (f32::INFINITY, 0.0, 1.0),
        (0.0, f32::NEG_INFINITY, 1.0),
        (f32::NAN, f32::INFINITY, 1.0),
        (f32::MAX, 0.0, 2.0),
        (1.0, -1.0, f32::NAN),
        (1.0, -1.0, f32::INFINITY),
    ] {
        assert_eq!(scale(&mut rest, xrel, yrel, speed), None);
        assert_eq!(rest, (0.5, -0.5));
    }

    // Subsequent finite motion uses the exact unpoisoned remainder (`1.5 + 0.5 = 2.0`).
    assert_eq!(scale(&mut rest, 1.0, -1.0, 1.5), Some((2, -2)));
    assert_eq!(rest, (0.0, 0.0));

    // Pre-poisoned remainder passed in defensively resets to 0.0 before scaling finite input.
    let mut poisoned = (f32::NAN, f32::INFINITY);
    assert_eq!(scale(&mut poisoned, 2.25, -3.75, 1.0), Some((2, -3)));
    assert_eq!(poisoned, (0.25, -0.75));
}

#[test]
fn motion_leaves_at_once_unless_a_click_waits() {
    let mouse = SDL_MouseID(7);
    assert_eq!(
        verdict(SDL_EVENT_MOUSE_MOTION, mouse, true, 0, false, false),
        Verdict::Sent
    );
    assert_eq!(
        verdict(SDL_EVENT_MOUSE_MOTION, mouse, true, 1, false, false),
        Verdict::Pass,
        "behind a click"
    );
    assert_eq!(
        verdict(SDL_EVENT_MOUSE_MOTION, mouse, false, 0, false, false),
        Verdict::Pass,
        "not captured"
    );
    for kind in [
        SDL_EVENT_MOUSE_BUTTON_DOWN,
        SDL_EVENT_MOUSE_BUTTON_UP,
        SDL_EVENT_MOUSE_WHEEL,
    ] {
        assert_eq!(
            verdict(kind, mouse, true, 0, false, false),
            Verdict::Ordered
        );
        assert_eq!(
            verdict(kind, mouse, false, 0, false, false),
            Verdict::Ordered,
            "queued before the capture"
        );
    }
    assert_eq!(
        verdict(SDL_EVENT_KEY_DOWN, mouse, true, 0, false, false),
        Verdict::Pass
    );
}

#[test]
fn touch_and_pen_stay_on_the_main_loop_with_touch_on() {
    for which in [SDL_TOUCH_MOUSEID, SDL_PEN_MOUSEID] {
        assert_eq!(
            verdict(SDL_EVENT_MOUSE_MOTION, which, true, 0, true, false),
            Verdict::Pass
        );
        assert_eq!(
            verdict(SDL_EVENT_MOUSE_MOTION, which, true, 0, false, false),
            Verdict::Sent
        );
    }
}

/// On Linux/Windows when the host lacks native touch (`facts.touch == false`), the shared touch
/// engine handles direct fingers so `SDL_TOUCH_MOUSEID` must be suppressed in BOTH relative and
/// absolute mouse modes while `SDL_PEN_MOUSEID` and real mice/trackpads still pass through.
#[test]
fn desktop_touch_fallback_suppresses_touch_mouse_but_keeps_pen_and_real_mouse() {
    use nightjar_core::input::packets::magic::{MOUSE_BUTTON_DOWN, MOUSE_MOVE_ABS, MOUSE_MOVE_REL};

    let map = PointerMap {
        rect: (0.0, 40.0, 1280.0, 720.0),
        flipped: false,
        density: 1.0,
        window: (1280.0, 800.0),
        picture: (1920, 1080),
    };

    for absolute in [false, true] {
        let mut shared = test_shared(!absolute);
        shared.touch = true;
        shared.pen_touch = false;
        lock(&shared.frozen).rules = Some(Rules {
            clicks: Some(ClickRules {
                nav_buttons: true,
                shift_wheel_vertical: false,
                scroll_speed: 100,
                pointer: absolute.then_some(map),
            }),
            ..PRESENTING
        });

        let mut touch_m = motion_event(SDL_TOUCH_MOUSEID, 640.0, 400.0, 120.0, -80.0);
        let mut touch_b = remote_test_button(SDL_TOUCH_MOUSEID, true);
        let mut pen_m = motion_event(SDL_PEN_MOUSEID, 640.0, 400.0, 10.0, 5.0);
        let mut pen_b = remote_test_button(SDL_PEN_MOUSEID, true);
        let mut real_m = motion_event(SDL_MouseID(7), 650.0, 410.0, 8.0, -4.0);
        let mut real_b = remote_test_button(SDL_MouseID(7), true);

        // SAFETY: each event matches its SDL type tag.
        unsafe {
            assert!(
                route_for_platform(&shared, &mut touch_m, Instant::now, false),
                "absolute={absolute}: SDL_TOUCH_MOUSEID motion stays off the direct wire"
            );
            assert!(!sent(&touch_m));
            assert!(route_for_platform(
                &shared,
                &mut touch_b,
                Instant::now,
                false
            ));
            assert!(!sent(&touch_b));
            // Clear the ORDERED mark from the queued touch button before testing pen & real mouse.
            shared.dispatched(&touch_b);
            shared.unsent_motion.store(false, Ordering::Release);

            let pen_queued = route_for_platform(&shared, &mut pen_m, Instant::now, false);
            assert_eq!(pen_queued, absolute);
            assert!(route_for_platform(&shared, &mut pen_b, Instant::now, false));
            assert!(sent(&pen_b));

            let real_queued = route_for_platform(&shared, &mut real_m, Instant::now, false);
            assert_eq!(real_queued, absolute);
            assert!(route_for_platform(
                &shared,
                &mut real_b,
                Instant::now,
                false
            ));
            assert!(sent(&real_b));
        }

        let expected_move = if absolute {
            MOUSE_MOVE_ABS
        } else {
            MOUSE_MOVE_REL
        };
        assert_eq!(
            remote_packet_kinds(&shared),
            [
                expected_move,
                MOUSE_BUTTON_DOWN,
                expected_move,
                MOUSE_BUTTON_DOWN,
            ],
            "absolute={absolute}: only pen and real mouse reach the host, never SDL_TOUCH_MOUSEID"
        );
    }
}

fn event(kind: SDL_EventType) -> SDL_Event {
    // SAFETY: SDL_Event is plain data; all zero is a valid value.
    let mut event: SDL_Event = unsafe { std::mem::zeroed() };
    event.r#type = kind.0;
    event
}

/// Button down, then a motion SDL built where the marked down was, then button up: the stale
/// mark is cleared, so the queued button up still holds motion back after the down went out.
#[test]
fn a_stale_mark_does_not_let_motion_pass_a_queued_release() {
    let (ordered, queued, queued_pads) = (AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0));
    let mut down = event(SDL_EVENT_MOUSE_BUTTON_DOWN);
    mark(&mut down, ORDERED, Some(&ordered));
    let mut motion = down;
    motion.r#type = SDL_EVENT_MOUSE_MOTION.0;
    mark(&mut motion, 0, None);
    let mut up = down;
    up.r#type = SDL_EVENT_MOUSE_BUTTON_UP.0;
    mark(&mut up, ORDERED, Some(&ordered));
    assert_eq!(ordered.load(Ordering::Acquire), 2);
    release(&ordered, &queued, &queued_pads, &down);
    release(&ordered, &queued, &queued_pads, &motion);
    assert_eq!(
        ordered.load(Ordering::Acquire),
        1,
        "the release still waits"
    );
    release(&ordered, &queued, &queued_pads, &up);
    release(&ordered, &queued, &queued_pads, &up);
    assert_eq!(ordered.load(Ordering::Acquire), 0, "and never below zero");
}

/// The main loop swallows the touchpad's pointer moves while its contacts go to the PC: on
/// Windows SDL's global mouse, where a mouse of its own still goes straight out; elsewhere
/// the system does not say which mouse moved, so every mouse's moves stay on the main loop.
#[test]
fn the_touchpads_pointer_stays_on_the_main_loop_while_contacts_go_out() {
    let global = SDL_MouseID(0);
    assert_eq!(
        verdict(SDL_EVENT_MOUSE_MOTION, global, true, 0, false, true),
        Verdict::Pass
    );
    assert_eq!(
        verdict(SDL_EVENT_MOUSE_MOTION, global, true, 0, false, false),
        Verdict::Sent
    );
    let other = if cfg!(windows) {
        Verdict::Sent
    } else {
        Verdict::Pass
    };
    assert_eq!(
        verdict(SDL_EVENT_MOUSE_MOTION, SDL_MouseID(7), true, 0, false, true),
        other
    );
    assert_eq!(
        verdict(
            SDL_EVENT_MOUSE_MOTION,
            SDL_MouseID(7),
            true,
            0,
            false,
            false
        ),
        Verdict::Sent
    );
}

const KEYS: KeyRules = KeyRules {
    system_keys: false,
    right_alt_as_meta: false,
    swap_macos_modifiers: false,
    command_as_ctrl: false,
};
const PRESENTING: Rules = Rules {
    keys: Some(KEYS),
    clicks: Some(ClickRules {
        nav_buttons: true,
        shift_wheel_vertical: false,
        scroll_speed: 100,
        pointer: None,
    }),
    pads: true,
    pads_local_actions: true,
    stick_points: true,
    right_drag: false,
};

/// Outside the present the main loop reads its events itself and may change what they do, so
/// nothing leaves from the filter then.
#[test]
fn keys_clicks_and_controllers_leave_from_the_filter_only_during_the_present() {
    let a = direct_key(
        Some(PRESENTING),
        (0, 0),
        SDL_SCANCODE_A,
        SDL_KMOD_NONE,
        true,
    )
    .expect("A while presenting");
    assert_eq!(
        Some(a),
        key_input(SDL_SCANCODE_A, SDL_KMOD_NONE, false, false, false, false),
        "mapped as the main loop maps it"
    );
    assert!(direct_click(Some(PRESENTING), (0, 0), true, false, false).is_some());
    assert!(
        direct_click(Some(PRESENTING), (0, 0), true, true, false).is_none(),
        "MCP agent banner isolation must prevent direct clicks from bypassing the main loop"
    );
    assert!(direct_pad(Some(PRESENTING), (0, 0)));
    assert_eq!(
        direct_key(None, (0, 0), SDL_SCANCODE_A, SDL_KMOD_NONE, true),
        None
    );
    assert_eq!(direct_click(None, (0, 0), true, false, false), None);
    assert!(!direct_pad(None, (0, 0)));
    let menu = Rules {
        keys: None,
        clicks: None,
        pads: false,
        pads_local_actions: false,
        stick_points: false,
        right_drag: false,
    };
    assert_eq!(
        direct_key(Some(menu), (0, 0), SDL_SCANCODE_A, SDL_KMOD_NONE, true),
        None,
        "the menu's"
    );
    assert_eq!(direct_click(Some(menu), (0, 0), true, false, false), None);
    assert!(!direct_pad(Some(menu), (0, 0)));
}

/// Shift held through the main loop, then a click during the present: the click waits, or the
/// PC would get it before Shift. A queued key or controller event holds keys, clicks and
/// controller events back; motion only waits for clicks.
#[test]
fn anything_queued_holds_the_direct_events_after_it() {
    for held in [(1, 0), (0, 1), (2, 3)] {
        assert_eq!(
            direct_key(Some(PRESENTING), held, SDL_SCANCODE_A, SDL_KMOD_NONE, false),
            None,
            "{held:?}"
        );
        assert_eq!(
            direct_click(Some(PRESENTING), held, true, false, false),
            None,
            "{held:?}"
        );
        assert!(!direct_pad(Some(PRESENTING), held), "{held:?}");
    }
    assert_eq!(
        verdict(
            SDL_EVENT_MOUSE_MOTION,
            SDL_MouseID(7),
            true,
            0,
            false,
            false
        ),
        Verdict::Sent,
        "behind a key"
    );
}

/// Nightjar's own chords and F12 (a screenshot) stay with the main loop, and their release
/// goes out as the main loop sends it; a key without a Windows code is the loop's to drop.
#[test]
fn shortcuts_and_keys_without_a_code_stay_on_the_main_loop() {
    let chord = SDL_Keymod(SDL_KMOD_CTRL.0 | SDL_KMOD_ALT.0 | SDL_KMOD_SHIFT.0);
    assert_eq!(
        direct_key(Some(PRESENTING), (0, 0), SDL_SCANCODE_TAB, chord, true),
        None,
        "stream controls"
    );
    assert!(
        direct_key(
            Some(PRESENTING),
            (0, 0),
            SDL_SCANCODE_F12,
            SDL_KMOD_NONE,
            true
        )
        .is_some(),
        "plain F12 reaches the host mid-stream"
    );
    assert!(
        direct_key(Some(PRESENTING), (0, 0), SDL_SCANCODE_TAB, chord, false).is_some(),
        "the chord's release"
    );
    assert!(
        direct_key(
            Some(PRESENTING),
            (0, 0),
            SDL_SCANCODE_TAB,
            SDL_KMOD_NONE,
            true
        )
        .is_some(),
        "Tab alone"
    );
    assert_eq!(
        direct_key(
            Some(PRESENTING),
            (0, 0),
            SDL_SCANCODE_UNKNOWN,
            SDL_KMOD_NONE,
            true
        ),
        None
    );
    let with_system_keys = Rules {
        keys: Some(KeyRules {
            system_keys: true,
            right_alt_as_meta: false,
            swap_macos_modifiers: false,
            command_as_ctrl: false,
        }),
        ..PRESENTING
    };
    for volume in [
        SDL_SCANCODE_MUTE,
        SDL_SCANCODE_VOLUMEDOWN,
        SDL_SCANCODE_VOLUMEUP,
    ] {
        assert_eq!(
            key_input(volume, SDL_KMOD_NONE, true, false, false, false),
            None
        );
        assert_eq!(
            direct_key(Some(with_system_keys), (0, 0), volume, SDL_KMOD_NONE, true),
            None
        );
    }
}

#[test]
fn touch_pen_and_touchpad_clicks_stay_on_the_main_loop() {
    assert_eq!(
        direct_click(Some(PRESENTING), (0, 0), false, false, false),
        None
    );
}

/// A sent key or click is the main loop's to keep track of, never to send again, and holds
/// nothing back; queued keys, controller events and applied actions hold until handled.
#[test]
fn marks_tell_the_main_loop_what_was_sent_and_what_still_holds() {
    let (ordered, queued, queued_pads) = (AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0));
    let mut key = event(SDL_EVENT_KEY_DOWN);
    mark(&mut key, SENT, None);
    assert!(sent(&key));
    assert_eq!(acted(&key), None);
    release(&ordered, &queued, &queued_pads, &key);
    assert_eq!(
        (
            ordered.load(Ordering::Acquire),
            queued.load(Ordering::Acquire),
            queued_pads.load(Ordering::Acquire)
        ),
        (0, 0, 0)
    );
    mark(&mut key, QUEUED, Some(&queued));
    assert!(!sent(&key));
    let mut pad = event(SDL_EVENT_GAMEPAD_BUTTON_DOWN);
    for action in ACTIONS {
        mark(&mut pad, acted_mark(action), Some(&queued_pads));
        assert_eq!(acted(&pad), Some(action));
        assert!(!sent(&pad));
        release(&ordered, &queued, &queued_pads, &pad);
    }
    mark(&mut pad, QUEUED_PAD, Some(&queued_pads));
    assert_eq!(queued_pads.load(Ordering::Acquire), 1);
    // Simulates SDL_FlushEvents discarding gamepad events without losing the queued key count.
    queued_pads.store(0, Ordering::Release);
    assert_eq!(
        queued.load(Ordering::Acquire),
        1,
        "the queued key still holds"
    );
    release(&ordered, &queued, &queued_pads, &key);
    assert_eq!(queued.load(Ordering::Acquire), 0);
    for other in [0, ORDERED, QUEUED, QUEUED_PAD, SENT] {
        assert_eq!(action_of(other), None, "{other:#x}");
    }
}

#[test]
fn sdls_grab_steps_aside_while_the_hook_takes_the_shells_keys() {
    // SDL's hook on the main thread answers only between the present's waits.
    assert!(
        !sdl_grab(true, true),
        "the hook's thread answers Windows instead"
    );
    assert!(sdl_grab(true, false), "no hook: SDL's grab as before");
    assert!(!sdl_grab(false, false));
}

#[test]
fn controller_input_goes_to_the_lent_controllers_and_devices_stay_on_the_main_loop() {
    for kind in [
        SDL_EVENT_GAMEPAD_BUTTON_DOWN,
        SDL_EVENT_GAMEPAD_BUTTON_UP,
        SDL_EVENT_GAMEPAD_AXIS_MOTION,
        SDL_EVENT_GAMEPAD_SENSOR_UPDATE,
    ] {
        assert!(applies_to_pads(kind), "{:#x}", kind.0);
    }
    for kind in [
        SDL_EVENT_GAMEPAD_ADDED,
        SDL_EVENT_GAMEPAD_REMOVED,
        SDL_EVENT_JOYSTICK_BUTTON_DOWN,
        SDL_EVENT_KEY_DOWN,
    ] {
        assert!(!applies_to_pads(kind), "{:#x}", kind.0);
    }
}

#[test]
fn local_outputs_release_the_direct_path_for_the_next_physical_pad() {
    let shared = test_shared(true);
    let mut pads = Gamepads::default();
    pads.filter_host_controllers(true);
    let output = SDL_JoystickID(81);
    pads.remember_output(output);
    for kind in [SDL_EVENT_GAMEPAD_BUTTON_DOWN, SDL_EVENT_GAMEPAD_AXIS_MOTION] {
        let mut queued = event(kind);
        queued.gdevice.which = output;
        assert_eq!(through(&shared, &mut queued), QUEUED_PAD);
        let held = || (0, shared.queued_pads.load(Ordering::Acquire));
        assert!(!direct_pad(Some(PRESENTING), held()));
        assert!(pads.consume_output_event(&queued, None, |e| shared.dispatched(e)));
        assert!(direct_pad(Some(PRESENTING), held()));
    }
    let mut real = event(SDL_EVENT_GAMEPAD_BUTTON_DOWN);
    real.gdevice.which = SDL_JoystickID(82);
    assert!(!pads.consume_output_event(&real, None, |_| panic!("physical pad")));
}

#[test]
fn removing_one_pad_during_a_move_does_not_queue_the_other_pads_input() {
    let shared = test_shared(true);
    lock(&shared.frozen).pads = Some(Lent(Gamepads::default()));
    let loan = Loan(shared.frozen.clone()).for_move();
    let mut unplug = event(SDL_EVENT_GAMEPAD_REMOVED);
    assert_eq!(through(&shared, &mut unplug), 0);
    assert_eq!(shared.queued_pads.load(Ordering::Acquire), 0);
    let mut arrival = event(SDL_EVENT_GAMEPAD_ADDED);
    assert_eq!(through(&shared, &mut arrival), QUEUED_PAD);
    assert_eq!(shared.queued_pads.load(Ordering::Acquire), 1);
    let _pads = loan.take_back();
    assert_eq!(through(&shared, &mut unplug), QUEUED_PAD);
}

/// The controllers go to the filter for the present and come back unchanged; the loop draws
/// with them meanwhile, and nothing is read without a controller or once the present returns.
#[test]
fn lent_controllers_come_back_and_are_read_only_during_the_present() {
    let frozen = Arc::new(Mutex::new(Frozen::default()));
    let mut pads = Gamepads::default();
    pads.swap_face_buttons = true;
    lock(&frozen).pads = Some(Lent(pads));
    let loan = Loan(frozen.clone());
    assert!(
        loan.pads().swap_face_buttons,
        "the loop draws with its own controllers"
    );
    assert!(!freeze(&frozen, Some(PRESENTING)), "no controller to read");
    assert_eq!(lock(&frozen).rules, Some(PRESENTING));
    assert!(!freeze(&frozen, None));
    assert_eq!(lock(&frozen).rules, None);
    assert!(loan.take_back().swap_face_buttons);
    assert!(lock(&frozen).pads.is_none());
}

#[test]
fn take_sent_down_does_not_deadlock_while_loan_pads_is_held() {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let frozen = Arc::new(Mutex::new(Frozen::default()));
        lock(&frozen).pads = Some(Lent(Gamepads::default()));
        let sent_down = Mutex::new(SentDown {
            keys: HashSet::from([0x57u16]),
            buttons: HashSet::from([1u8]),
            ..Default::default()
        });
        let loan = Loan(frozen.clone());
        // Mirrors `draw_overlay(..., &mut pads.pads(), ...)`: `Frozen` is locked while
        // `toggle_menu` -> `raise_all_keys` -> `take_sent_down` runs on the same thread.
        let _pads = loan.pads();
        let (keys, buttons) = take_sent_down_from(&mut lock(&sent_down));
        drop(_pads);
        let _ = loan.take_back();
        let _ = tx.send((keys, buttons));
    });
    let (keys, buttons) = rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("take_sent_down deadlocked while Loan::pads held Frozen");
    assert_eq!(keys, HashSet::from([0x57u16]));
    assert_eq!(buttons, HashSet::from([1u8]));
}

#[test]
fn focus_lost_barrier_blocks_direct_input_until_dispatched() {
    for kind in [
        SDL_EVENT_WINDOW_FOCUS_LOST,
        SDL_EVENT_WINDOW_MINIMIZED,
        SDL_EVENT_WINDOW_HIDDEN,
    ] {
        assert!(is_barrier(kind), "{:#x}", kind.0);
    }
    assert!(!is_barrier(SDL_EVENT_WINDOW_FOCUS_GAINED));
    let (ordered, queued, queued_pads) = (AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0));
    let mut focus_lost = event(SDL_EVENT_WINDOW_FOCUS_LOST);
    mark_barrier(&mut focus_lost, &ordered, &queued);
    let held = (
        ordered.load(Ordering::Acquire),
        queued.load(Ordering::Acquire),
    );
    assert_eq!(held, (1, 1));
    assert_eq!(
        verdict(
            SDL_EVENT_MOUSE_MOTION,
            SDL_MouseID(7),
            true,
            held.0,
            false,
            false
        ),
        Verdict::Pass
    );
    assert_eq!(
        direct_key(Some(PRESENTING), held, SDL_SCANCODE_A, SDL_KMOD_NONE, true),
        None
    );
    assert_eq!(
        direct_click(Some(PRESENTING), held, true, false, false),
        None
    );
    assert!(!direct_pad(Some(PRESENTING), held));
    release(&ordered, &queued, &queued_pads, &focus_lost);
    let held = (
        ordered.load(Ordering::Acquire),
        queued.load(Ordering::Acquire),
    );
    assert_eq!(held, (0, 0));
    assert_eq!(
        verdict(
            SDL_EVENT_MOUSE_MOTION,
            SDL_MouseID(7),
            true,
            held.0,
            false,
            false
        ),
        Verdict::Sent
    );
    assert!(direct_key(Some(PRESENTING), held, SDL_SCANCODE_A, SDL_KMOD_NONE, true).is_some());
    assert!(direct_click(Some(PRESENTING), held, true, false, false).is_some());
    assert!(direct_pad(Some(PRESENTING), held));
}

#[test]
fn controller_poller_relaxes_when_idle_and_speeds_up_on_input() {
    assert_eq!(POLL_ACTIVE_NS, 1_000_000, "1000 Hz in use, as SDL polls");
    assert_eq!(POLL_IDLE_NS, 4_000_000, "idle controller relaxes to 250 Hz");
    const {
        assert!(
            POLL_IDLE_NS <= 4_000_000,
            "the first input after a pause waits at most 4 ms"
        )
    };
    assert_eq!(
        poller_sleep_ns(500_000, 0),
        POLL_IDLE_NS,
        "no controller input seen yet"
    );
    assert_eq!(
        poller_sleep_ns(1_000_000, 900_000),
        POLL_ACTIVE_NS,
        "recent input stays on 1000 Hz"
    );
    assert_eq!(
        poller_sleep_ns(2_000_000, 1_000_001),
        POLL_ACTIVE_NS,
        "just inside the 1 s hold"
    );
    assert_eq!(
        poller_sleep_ns(2_000_000, 1_000_000),
        POLL_IDLE_NS,
        "idle after 1 s relaxes to 250 Hz"
    );
    assert_eq!(
        poller_sleep_ns_with_mouse(2_000_000, 1_000_000, None),
        POLL_IDLE_NS,
        "inactive controller mouse keeps normal idle sleep"
    );
    assert_eq!(
        poller_sleep_ns_with_mouse(
            2_000_000,
            1_000_000,
            Some(std::time::Duration::from_micros(1_500))
        ),
        1_500_000,
        "active controller mouse clamps idle sleep to its next 250 Hz tick"
    );
    assert_eq!(
        poller_sleep_ns_with_mouse(2_000_000, 1_000_000, Some(std::time::Duration::ZERO)),
        MOUSE_TICK_SLEEP_FLOOR_NS,
        "due mouse tick respects the minimum sleep floor without busy-spinning"
    );
    assert_eq!(
        poller_sleep_ns_with_mouse(
            1_000_000,
            900_000,
            Some(std::time::Duration::from_millis(3))
        ),
        POLL_ACTIVE_NS,
        "active joystick polling never sleeps longer than 1 ms even if the next mouse tick is further out"
    );
}

#[test]
fn a_controller_held_still_stays_on_the_pace_in_use_until_a_second_after_its_release() {
    let shared = test_shared(true);
    let last = || shared.last_pad_activity_us.load(Ordering::Relaxed);
    let sleep = |now_us: u64| poller_sleep_ns(now_us, last());
    // A press at 1 s, then nothing: the trigger stays where it is for a minute.
    shared
        .last_pad_activity_us
        .store(1_000_000, Ordering::Relaxed);
    let mut now_us = 1_000_000;
    while now_us < 61_000_000 {
        now_us += 16_667;
        shared.keep_pads_in_use(now_us, || true);
        assert_eq!(sleep(now_us), POLL_ACTIVE_NS, "held for {now_us} us");
    }
    // Let go: idle after the usual second.
    let released = last();
    shared.keep_pads_in_use(now_us + 900_000, || false);
    assert_eq!(last(), released);
    assert_eq!(sleep(released + POLL_ACTIVE_HOLD_US - 1), POLL_ACTIVE_NS);
    assert_eq!(sleep(released + POLL_ACTIVE_HOLD_US), POLL_IDLE_NS);
    // Input just now: the controllers are not asked.
    shared
        .last_pad_activity_us
        .store(90_000_000, Ordering::Relaxed);
    shared.keep_pads_in_use(90_100_000, || panic!("asked for nothing"));
    assert_eq!(last(), 90_000_000);
    // One lying on the table since the stream began is never in use.
    shared.last_pad_activity_us.store(0, Ordering::Relaxed);
    shared.keep_pads_in_use(95_000_000, || false);
    assert_eq!(sleep(95_000_000), POLL_IDLE_NS);
}

#[test]
fn idle_pads_are_checked_four_times_a_second_without_waking_the_poller() {
    let shared = test_shared(true);
    let mut scans = 0;
    for ms in 1000..2000 {
        shared.keep_pads_in_use(ms * 1000, || {
            scans += 1;
            false
        });
    }
    assert_eq!(scans, 4);
    assert_eq!(shared.last_pad_activity_us.load(Ordering::Relaxed), 0);
}

mod pad_jitter_tests {
    use super::super::*;

    fn ev(kind: SDL_EventType) -> SDL_Event {
        let mut e: SDL_Event = unsafe { std::mem::zeroed() };
        e.r#type = kind.0;
        e
    }

    fn axis_ev(pad: u32, axis: u8, value: i16) -> SDL_Event {
        let mut e = ev(SDL_EVENT_GAMEPAD_AXIS_MOTION);
        (e.gaxis.which, e.gaxis.axis, e.gaxis.value) = (SDL_JoystickID(pad), axis, value);
        e
    }

    fn sensor_ev(sensor: SDL_SensorType, data: [f32; 3]) -> SDL_Event {
        let mut e = ev(SDL_EVENT_GAMEPAD_SENSOR_UPDATE);
        e.gsensor.sensor = sensor.0;
        e.gsensor.data = data;
        e
    }

    #[test]
    fn sub_threshold_stick_drift_and_sensors_do_not_keep_poller_hot() {
        let mut act = PadActivity::default();
        for drift in [1, -1, 64, -128, 256, -256, 0] {
            assert!(!act.is_active(&axis_ev(1, 0, drift)));
        }
        assert!(!act.is_active(&ev(SDL_EVENT_GAMEPAD_SENSOR_UPDATE)));
        assert!(!act.is_active(&sensor_ev(SDL_SENSOR_ACCEL, [0.0, 9.81, 0.0])));
        assert!(
            !act.is_active(&sensor_ev(SDL_SENSOR_GYRO, [0.008, -0.012, 0.005])),
            "resting noise and bias"
        );
        // 2 deg/s, split evenly over the three axes: the smallest peak such a turn can show.
        let slow = 2.0_f32.to_radians() / 3.0_f32.sqrt();
        assert!(
            act.is_active(&sensor_ev(SDL_SENSOR_GYRO, [slow, -slow, slow])),
            "slow aiming"
        );
        assert!(!act.is_active(&sensor_ev(SDL_SENSOR_GYRO, [f32::NAN, 0.5, 0.0])));
        assert!(!act.is_active(&sensor_ev(SDL_SENSOR_GYRO, [f32::INFINITY, 0.0, 0.0])));
        assert!(act.is_active(&sensor_ev(SDL_SENSOR_GYRO, [0.0, -0.05, 0.0])));
        assert!(!act.is_active(&ev(SDL_EVENT_JOYSTICK_BATTERY_UPDATED)));
        assert!(act.is_active(&axis_ev(1, 0, 4000)));
        for drift in [3900, 4150, 3750, 4250] {
            assert!(!act.is_active(&axis_ev(1, 0, drift)));
        }
        assert!(act.is_active(&axis_ev(1, 0, 0)));
        assert!(act.is_active(&ev(SDL_EVENT_GAMEPAD_BUTTON_DOWN)));
        act.remove_pad(1);
        assert_eq!(act.entries, 0);
        assert_eq!(act.pad_count, 0);
        assert!(act.overflow.is_empty());
    }

    #[test]
    fn overflow_ninth_pad_migrates_baselines_when_inline_slot_frees() {
        let mut act = PadActivity::default();
        // Fill all 8 inline pad slots (pads 0..8).
        for pad in 0..8u32 {
            assert!(act.is_active(&axis_ev(pad, 0, 4000)));
        }
        assert_eq!(act.pad_count, 8);
        assert_eq!(act.entries, 8);
        assert!(act.overflow.is_empty());

        // 9th pad (id 8) spills into `overflow` across two standard axes (0, 1) and exotic axis 8.
        assert!(act.is_active(&axis_ev(8, 0, 4000)));
        assert!(act.is_active(&axis_ev(8, 1, -6000)));
        assert!(act.is_active(&axis_ev(8, 8, 5000)));
        assert_eq!(act.pad_count, 8);
        assert_eq!(act.overflow.len(), 3);
        assert_eq!(act.entries, 11);

        // Removing pad 0 frees one inline slot while pad 8's baselines still live in `overflow`.
        act.remove_pad(0);
        assert_eq!(act.pad_count, 7);
        assert_eq!(act.entries, 10);

        // Jitter near pad 8's overflow baseline must migrate pad 8's standard axes cleanly into
        // the freed inline slot with zero false activity.
        for jitter in [4050, 3950, 4200, 3800] {
            assert!(
                !act.is_active(&axis_ev(8, 0, jitter)),
                "overflow baseline must suppress jitter ({jitter}) after inline slot opens"
            );
        }
        assert_eq!(act.pad_count, 8);
        assert_eq!(
            act.overflow.len(),
            1,
            "only exotic axis >= 8 should remain in overflow after migration"
        );
        assert_eq!(act.entries, 10);

        // Second migrated standard axis (axis 1 = -6000) also suppresses jitter and detects center.
        assert!(!act.is_active(&axis_ev(8, 1, -5950)));
        assert!(!act.is_active(&axis_ev(8, 1, -6050)));

        // Return-to-zero on both migrated axes must register as intentional activity.
        assert!(
            act.is_active(&axis_ev(8, 0, 0)),
            "return-to-zero on migrated axis 0 must be active"
        );
        assert!(
            act.is_active(&axis_ev(8, 1, 0)),
            "return-to-zero on migrated axis 1 must be active"
        );
        // Exotic axis 8 in overflow still suppresses jitter and detects return-to-zero.
        assert!(!act.is_active(&axis_ev(8, 8, 5050)));
        assert!(act.is_active(&axis_ev(8, 8, 0)));

        for pad in 1..=8u32 {
            act.remove_pad(pad);
        }
        assert_eq!(act.entries, 0);
        assert_eq!(act.pad_count, 0);
        assert!(act.overflow.is_empty());
    }
}

#[test]
fn idle_discovery_survives_a_present_and_runs_once_under_the_poll_barrier() {
    let poller = Poller {
        state: Arc::default(),
        thread: None,
    };
    poller.discover();
    poller.discover();
    poller.set(true);
    poller.set(false);
    assert!(lock(&poller.state.0).discover);
    let barrier = PollBarrier::new();
    let mut scans = 0;
    poll_loop(
        &poller.state,
        &AtomicU64::new(0),
        &barrier,
        || {
            assert_eq!(lock(&barrier.state).in_update, 1);
            scans += 1;
            None
        },
        |_| {
            let mut state = lock(&poller.state.0);
            assert!(!state.polling && !state.discover);
            state.quit = true;
        },
    );
    assert_eq!(scans, 1);
}

#[test]
fn idle_discovery_respects_usb_suspension_and_shutdown() {
    for quit in [false, true] {
        let state = (
            Mutex::new(PollState {
                discover: true,
                quit,
                ..Default::default()
            }),
            Condvar::new(),
        );
        let barrier = PollBarrier::new();
        if !quit {
            barrier.begin_suspend();
        }
        poll_loop(
            &state,
            &AtomicU64::new(0),
            &barrier,
            || panic!("controller scan during teardown"),
            |_| {
                assert!(!quit);
                let mut state = lock(&state.0);
                assert!(!state.discover);
                state.quit = true;
            },
        );
    }
}

#[test]
fn poll_barrier_waits_for_inflight_update_and_blocks_reentry() {
    use std::sync::mpsc;
    use std::time::Duration;

    let state = Arc::new((
        Mutex::new(PollState {
            polling: true,
            ..Default::default()
        }),
        Condvar::new(),
    ));
    let last_pad_us = Arc::new(AtomicU64::new(0));
    let barrier = Arc::new(PollBarrier::new());
    let updates = Arc::new(AtomicU32::new(0));

    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    let t_state = state.clone();
    let t_last = last_pad_us.clone();
    let t_barrier = barrier.clone();
    let t_updates = updates.clone();
    let worker = std::thread::spawn(move || {
        let mut first = true;
        poll_loop(
            &t_state,
            &t_last,
            &t_barrier,
            || {
                t_updates.fetch_add(1, Ordering::AcqRel);
                if first {
                    first = false;
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv();
                }
                None
            },
            |_| std::thread::sleep(Duration::from_millis(1)),
        );
    });

    // Wait until the poller thread is inside its update callback.
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("poller entered update");

    // `begin_suspend()` must block until the in-flight update finishes.
    let (paused_tx, paused_rx) = mpsc::channel();
    let p_barrier = barrier.clone();
    let pauser = std::thread::spawn(move || {
        p_barrier.begin_suspend();
        let _ = paused_tx.send(());
    });
    assert!(
        paused_rx.recv_timeout(Duration::from_millis(50)).is_err(),
        "suspend must wait while poller is inside update"
    );

    // Let the in-flight update return: suspend must now unblock immediately.
    release_tx.send(()).unwrap();
    paused_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("suspend completed once update exited");
    pauser.join().unwrap();

    // While suspended, no further updates may run.
    let count_while_suspended = updates.load(Ordering::Acquire);
    std::thread::sleep(Duration::from_millis(25));
    assert_eq!(
        updates.load(Ordering::Acquire),
        count_while_suspended,
        "no updates while suspended"
    );

    // Scoped `pause()` also holds updates out until dropped.
    let pause_guard = barrier.pause();
    barrier.end_suspend();
    std::thread::sleep(Duration::from_millis(25));
    assert_eq!(
        updates.load(Ordering::Acquire),
        count_while_suspended,
        "no updates while scoped pause guard held"
    );

    // Dropping the pause guard allows polling to resume.
    drop(pause_guard);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while updates.load(Ordering::Acquire) <= count_while_suspended
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(
        updates.load(Ordering::Acquire) > count_while_suspended,
        "updates resume after unpause"
    );

    // Clean shutdown.
    {
        let (m, cv) = &*state;
        lock(m).quit = true;
        cv.notify_one();
    }
    worker.join().unwrap();
}

#[test]
fn right_alt_chords_match_on_both_edges_during_present_and_in_the_loop() {
    use nightjar_core::input::packets::modifier;
    for system_keys in [false, true] {
        let rules = Rules {
            keys: Some(KeyRules {
                system_keys,
                right_alt_as_meta: true,
                ..KEYS
            }),
            ..PRESENTING
        };
        for scan in [
            SDL_SCANCODE_C,
            SDL_SCANCODE_V,
            SDL_SCANCODE_X,
            SDL_SCANCODE_A,
            SDL_SCANCODE_Z,
            SDL_SCANCODE_TAB,
            SDL_SCANCODE_SPACE,
        ] {
            let main = key_input(scan, SDL_KMOD_RALT, system_keys, true, false, false).unwrap();
            assert_eq!(main.modifiers, modifier::META);
            for down in [true, false] {
                assert_eq!(
                    direct_key(Some(rules), (0, 0), scan, SDL_KMOD_RALT, down),
                    Some(main)
                );
            }
        }
        let mixed = SDL_KMOD_RALT | SDL_KMOD_LALT | SDL_KMOD_LCTRL;
        assert_eq!(
            key_input(SDL_SCANCODE_C, mixed, system_keys, true, false, false)
                .unwrap()
                .modifiers,
            modifier::META | modifier::CTRL | modifier::ALT
        );
    }
}

#[test]
fn direct_key_maps_macos_command_to_ctrl_while_keeping_raw_stream_hotkeys() {
    use nightjar_core::input::packets::modifier;
    let cmd_ctrl = Rules {
        keys: Some(KeyRules {
            system_keys: false,
            right_alt_as_meta: false,
            swap_macos_modifiers: false,
            command_as_ctrl: true,
        }),
        ..PRESENTING
    };
    assert_eq!(
        direct_key(Some(cmd_ctrl), (0, 0), SDL_SCANCODE_C, SDL_KMOD_LGUI, true),
        Some(KeyInput {
            code: 0x43,
            modifiers: modifier::CTRL,
            flags: 0,
        })
    );
    assert_eq!(
        direct_key(
            Some(cmd_ctrl),
            (0, 0),
            SDL_SCANCODE_RGUI,
            SDL_KMOD_RGUI,
            false
        ),
        Some(KeyInput {
            code: 0xA3,
            modifiers: modifier::CTRL,
            flags: 0,
        })
    );
    let raw_chord = SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LALT.0 | SDL_KMOD_LSHIFT.0);
    assert_eq!(
        direct_key(Some(cmd_ctrl), (0, 0), SDL_SCANCODE_TAB, raw_chord, true),
        None
    );
}

#[test]
fn direct_key_swaps_macos_modifiers_while_keeping_raw_stream_hotkeys() {
    use nightjar_core::input::packets::modifier;
    let swapped = Rules {
        keys: Some(KeyRules {
            system_keys: true,
            right_alt_as_meta: true,
            swap_macos_modifiers: true,
            command_as_ctrl: false,
        }),
        ..PRESENTING
    };
    assert_eq!(
        direct_key(
            Some(swapped),
            (0, 0),
            SDL_SCANCODE_LGUI,
            SDL_KMOD_LGUI,
            true
        ),
        Some(KeyInput {
            code: 0xA4,
            modifiers: modifier::ALT,
            flags: 0
        })
    );
    assert_eq!(
        direct_key(
            Some(swapped),
            (0, 0),
            SDL_SCANCODE_RGUI,
            SDL_KMOD_RGUI,
            true
        ),
        Some(KeyInput {
            code: 0xA5,
            modifiers: modifier::ALT,
            flags: 0
        }),
        "right_alt_as_meta is skipped when swap_macos_modifiers is on"
    );
    assert_eq!(
        direct_key(
            Some(swapped),
            (0, 0),
            SDL_SCANCODE_LALT,
            SDL_KMOD_LALT,
            true
        ),
        Some(KeyInput {
            code: 0x5B,
            modifiers: modifier::META,
            flags: 0
        })
    );
    // Stream hotkeys still match raw physical Control+Option+Shift and stay on the main loop.
    let raw_chord = SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LALT.0 | SDL_KMOD_LSHIFT.0);
    assert_eq!(
        direct_key(Some(swapped), (0, 0), SDL_SCANCODE_TAB, raw_chord, true),
        None
    );
    assert_eq!(
        direct_key(Some(swapped), (0, 0), SDL_SCANCODE_S, raw_chord, true),
        None
    );

    // With system_keys = false, Command still sends Alt and Option drops symmetrically.
    let swapped_no_sys = Rules {
        keys: Some(KeyRules {
            system_keys: false,
            right_alt_as_meta: false,
            swap_macos_modifiers: true,
            command_as_ctrl: false,
        }),
        ..PRESENTING
    };
    assert_eq!(
        direct_key(
            Some(swapped_no_sys),
            (0, 0),
            SDL_SCANCODE_LGUI,
            SDL_KMOD_LGUI,
            true
        ),
        Some(KeyInput {
            code: 0xA4,
            modifiers: modifier::ALT,
            flags: 0
        })
    );
    assert_eq!(
        direct_key(
            Some(swapped_no_sys),
            (0, 0),
            SDL_SCANCODE_LALT,
            SDL_KMOD_LALT,
            true
        ),
        None
    );
    assert_eq!(
        direct_key(
            Some(swapped_no_sys),
            (0, 0),
            SDL_SCANCODE_LALT,
            SDL_KMOD_NONE,
            false
        ),
        None
    );

    // `take_sent_win_keys_from` extracts only VK_LWIN/VK_RWIN and leaves other held keys intact.
    let sent = Mutex::new(SentDown {
        keys: HashSet::from([0xA2, 0xA0, 0x5B, 0x5C]),
        buttons: HashSet::from([1]),
        ..Default::default()
    });
    assert_eq!(take_sent_win_keys_from(&sent), [Some(0x5B), Some(0x5C)]);
    assert_eq!(lock(&sent).keys, HashSet::from([0xA2, 0xA0]));
    assert_eq!(lock(&sent).buttons, HashSet::from([1]));
}

#[test]
fn lent_controller_mouse_ticks_on_poller_only_when_presenting_unblocked() {
    use nightjar_core::control::HostCapabilities;
    use nightjar_core::input::InputQueue;
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    let frozen = Arc::new(Mutex::new(Frozen::default()));
    let mut pads = Gamepads::default();
    pads.push_test_mouse_pad((16_000, -8_000), (0, 0));
    lock(&frozen).pads = Some(Lent(pads));

    let mut queue = InputQueue::new(&HostCapabilities::default());
    let mut packets = Vec::new();
    // Drain the initial `EnableHaptics` event `InputQueue::new` enqueues on creation.
    queue.drain(Instant::now(), false, &mut packets);
    packets.clear();
    let t0 = Instant::now();

    // Outside present (rules == None): never ticks.
    assert_eq!(
        tick_frozen_controller_mouse(&frozen, || (0, 0), t0, |_, run| run(&mut queue, None)),
        None
    );
    queue.drain(t0, false, &mut packets);
    assert!(packets.is_empty());

    // Menu visible / pads disabled (rules.pads == false): never ticks.
    let menu_rules = Rules {
        keys: None,
        clicks: None,
        pads: false,
        pads_local_actions: false,
        stick_points: false,
        right_drag: false,
    };
    lock(&frozen).rules = Some(menu_rules);
    assert_eq!(
        tick_frozen_controller_mouse(&frozen, || (0, 0), t0, |_, run| run(&mut queue, None)),
        None
    );
    queue.drain(t0, false, &mut packets);
    assert!(packets.is_empty());

    // Presenting with pads allowed, but queued events ahead (held != (0, 0)): never ticks.
    lock(&frozen).rules = Some(PRESENTING);
    assert_eq!(
        tick_frozen_controller_mouse(&frozen, || (1, 0), t0, |_, run| run(&mut queue, None)),
        None
    );
    assert_eq!(
        tick_frozen_controller_mouse(&frozen, || (0, 1), t0, |_, run| run(&mut queue, None)),
        None
    );
    queue.drain(t0, false, &mut packets);
    assert!(packets.is_empty());

    // A barrier published after the fast pre-check is caught by the locked recheck before send.
    let calls = Cell::new(0u32);
    assert_eq!(
        tick_frozen_controller_mouse(
            &frozen,
            || {
                let n = calls.get();
                calls.set(n + 1);
                if n == 0 { (0, 0) } else { (1, 1) }
            },
            t0,
            |_, run| run(&mut queue, None),
        ),
        None
    );
    queue.drain(t0, false, &mut packets);
    assert!(
        packets.is_empty(),
        "concurrent barrier must suppress controller-mouse send"
    );

    // A focus barrier or queued key arriving while waiting for the input queue lock is caught by
    // the post-lock recheck inside `with_input` before mouse state advances.
    let barrier = Cell::new((0u32, 0u32));
    assert_eq!(
        tick_frozen_controller_mouse(
            &frozen,
            || barrier.get(),
            t0,
            |_, run| {
                barrier.set((1, 1));
                run(&mut queue, None);
            },
        ),
        None
    );
    queue.drain(t0, false, &mut packets);
    assert!(
        packets.is_empty(),
        "barrier arriving while waiting on the input queue lock must suppress mouse advance"
    );

    // Main thread holds `Frozen` (e.g. `Loan::pads()` during overlay draw): non-blocking skip.
    {
        let _main_guard = lock(&frozen);
        assert_eq!(
            tick_frozen_controller_mouse(&frozen, || (0, 0), t0, |_, run| run(&mut queue, None)),
            None
        );
    }

    // Presenting, unblocked, due tick at t0: sends relative mouse motion and returns full 4 ms.
    let next = tick_frozen_controller_mouse(&frozen, || (0, 0), t0, |_, run| run(&mut queue, None))
        .expect("active controller mouse returns next tick delay");
    assert_eq!(next, crate::controller_mouse::TICK_PERIOD);
    queue.drain(t0, false, &mut packets);
    assert!(
        !packets.is_empty(),
        "due controller-mouse tick during blocking present emitted relative mouse motion"
    );
    packets.clear();

    // Deterministic +1 ms later (strictly before TICK_PERIOD): no send, returns 3 ms remaining.
    let t1 = t0 + Duration::from_millis(1);
    let mut called_t1 = false;
    let rem = tick_frozen_controller_mouse(
        &frozen,
        || (0, 0),
        t1,
        |_, run| {
            called_t1 = true;
            run(&mut queue, None);
        },
    );
    assert!(
        !called_t1,
        "must not double-tick before TICK_PERIOD elapses"
    );
    assert_eq!(
        rem,
        Some(crate::controller_mouse::TICK_PERIOD - Duration::from_millis(1))
    );
    queue.drain(t1, false, &mut packets);
    assert!(packets.is_empty());

    // Deterministic +TICK_PERIOD + 1 ms later: ticks again AND emits a second relative mouse packet.
    let t2 = t0 + crate::controller_mouse::TICK_PERIOD + Duration::from_millis(1);
    let next2 =
        tick_frozen_controller_mouse(&frozen, || (0, 0), t2, |_, run| run(&mut queue, None));
    assert_eq!(next2, Some(crate::controller_mouse::TICK_PERIOD));
    queue.drain(t2, false, &mut packets);
    assert!(
        !packets.is_empty(),
        "second due tick at t2 must emit a fresh relative mouse motion packet"
    );
}

/// Desktop pointer mode on a 1920x1080 picture filling a window of its size.
fn pointing() -> Rules {
    Rules {
        clicks: Some(ClickRules {
            nav_buttons: true,
            shift_wheel_vertical: false,
            scroll_speed: 100,
            pointer: Some(PointerMap {
                rect: (0.0, 0.0, 1920.0, 1080.0),
                flipped: false,
                density: 1.0,
                window: (1920.0, 1080.0),
                picture: (1920, 1080),
            }),
        }),
        ..PRESENTING
    }
}

fn left(down: bool) -> SDL_Event {
    let mut event = event(if down {
        SDL_EVENT_MOUSE_BUTTON_DOWN
    } else {
        SDL_EVENT_MOUSE_BUTTON_UP
    });
    event.button.which = SDL_MouseID(1);
    event.button.button = SDL_BUTTON_LEFT as u8;
    event.button.down = down;
    event
}

fn moved(x: f32, y: f32) -> SDL_Event {
    motion_event(SDL_MouseID(1), x, y, 1.0, 1.0)
}

/// Runs `event` through the filter; the mark it leaves on it.
fn through(shared: &Shared<TestInput>, event: &mut SDL_Event) -> u32 {
    // SAFETY: a complete event of its kind.
    let kept = unsafe { route_with_now(shared, event, std::time::Instant::now) };
    assert!(kept, "the main loop keeps the pointer's state");
    // SAFETY: every event starts with the common header.
    unsafe { event.common.reserved }
}

/// Desktop pointer mode: the pointer's way to a click, the click, its release and the move after it
/// leave during the present as the main loop would have sent them, in their order, and reach the
/// main loop marked so it sends none of them again.
#[test]
fn a_desktop_pointers_moves_and_clicks_leave_in_their_order() {
    let shared = test_shared(false);
    lock(&shared.frozen).rules = Some(pointing());
    for mut event in [
        moved(10.0, 20.0),
        moved(100.0, 50.0),
        left(true),
        moved(300.0, 60.0),
        left(false),
        moved(500.0, 70.0),
    ] {
        assert!(through(&shared, &mut event) != 0 && sent(&event));
    }
    let main_loop = TestInput::new();
    main_loop.with_input(|q| {
        let _ = q.send_mouse_position(10, 20, 1920, 1080);
        let _ = q.send_mouse_position(100, 50, 1920, 1080);
        let _ = q.send_mouse_button(1, true);
        let _ = q.send_mouse_position(300, 60, 1920, 1080);
        let _ = q.send_mouse_button(1, false);
        let _ = q.send_mouse_position(500, 70, 1920, 1080);
    });
    let late = std::time::Instant::now() + std::time::Duration::from_secs(1);
    let packets = shared.input.drain_packets(late);
    assert!(packets.len() >= 4, "{packets:?}");
    assert_eq!(packets, main_loop.drain_packets(late));
    let positions: Vec<_> = lock(&shared.sent_positions).iter().copied().collect();
    let norm = |x, y| super::super::mouse_mode::sent_norm((x, y, 1920, 1080));
    assert_eq!(
        positions,
        [norm(10, 20), norm(100, 50), norm(300, 60), norm(500, 70)],
        "automatic mouse mode knows every one as its own"
    );
}

/// Scroll speed scales a wheel turn or a trackpad's swipe on its way to the PC, and a value outside
/// the slider's range counts as its nearest end.
#[test]
fn scroll_speed_scales_what_the_pc_is_sent() {
    let late = std::time::Instant::now() + std::time::Duration::from_secs(1);
    // Every turn comes to whole clicks: the test's PC takes no smaller ones.
    for (speed, y, turned) in [
        (100, -20.0, -20.0),
        (25, -20.0, -5.0),
        (300, -20.0, -60.0),
        (1, -200.0, -2.0),
        (0, -200.0, -2.0),
    ] {
        let shared = test_shared(true);
        lock(&shared.frozen).rules = Some(Rules {
            clicks: PRESENTING.clicks.map(|clicks| ClickRules {
                scroll_speed: speed,
                ..clicks
            }),
            ..PRESENTING
        });
        let mut turn = SDL_Event {
            wheel: SDL_MouseWheelEvent {
                r#type: SDL_EVENT_MOUSE_WHEEL,
                which: SDL_MouseID(7),
                y,
                ..Default::default()
            },
        };
        assert!(through(&shared, &mut turn) != 0 && sent(&turn));
        let expected = TestInput::new();
        expected.with_input(|q| {
            let _ = q.send_wheel_turn(0.0, turned);
        });
        let packets = shared.input.drain_packets(late);
        assert!(!packets.is_empty(), "{speed} %");
        assert_eq!(packets, expected.drain_packets(late), "{speed} %");
    }
}

/// At 1 % a trackpad's swipe is a tiny part of a click each time. Nothing of it is lost, up or down: the
/// parts add up to the click they are.
#[test]
fn a_slow_scroll_speed_loses_nothing_of_a_swipe() {
    let late = std::time::Instant::now() + std::time::Duration::from_secs(1);
    for y in [0.25, -0.25] {
        let shared = test_shared(true);
        lock(&shared.frozen).rules = Some(Rules {
            clicks: PRESENTING.clicks.map(|clicks| ClickRules {
                scroll_speed: 1,
                ..clicks
            }),
            ..PRESENTING
        });
        // 101 notches of swipe, one hundredth of which is a little more than one click.
        for _ in 0..404 {
            let mut turn = SDL_Event {
                wheel: SDL_MouseWheelEvent {
                    r#type: SDL_EVENT_MOUSE_WHEEL,
                    which: SDL_MouseID(7),
                    y,
                    ..Default::default()
                },
            };
            assert!(through(&shared, &mut turn) != 0 && sent(&turn));
        }
        let expected = TestInput::new();
        expected.with_input(|q| {
            let _ = q.send_wheel_turn(0.0, f64::from(y.signum()));
        });
        let packets = shared.input.drain_packets(late);
        assert!(!packets.is_empty(), "{y}");
        assert_eq!(packets, expected.drain_packets(late), "{y}");
    }
}

/// A move the main loop has not sent holds every later position and click back: sent first, the
/// click would land where the pointer was, and the older position would come last.
#[test]
fn a_waiting_move_holds_a_desktop_pointers_clicks_back() {
    let shared = test_shared(false);
    // Before the present: nothing is lent.
    let mut before = moved(10.0, 20.0);
    assert_eq!(through(&shared, &mut before), 0);
    lock(&shared.frozen).rules = Some(pointing());
    for (mut event, marked) in [
        (moved(100.0, 50.0), 0),
        (left(true), ORDERED),
        (left(false), ORDERED),
        (moved(300.0, 60.0), 0),
    ] {
        assert_eq!(through(&shared, &mut event), marked);
    }
    let late = std::time::Instant::now() + std::time::Duration::from_secs(1);
    assert!(shared.input.drain_packets(late).is_empty());
    assert!(lock(&shared.sent_positions).is_empty());
}

/// A key the main loop keeps (a stream shortcut) holds the click after it back, and the click holds
/// the moves after it; the move between the two is the pointer's alone and goes.
#[test]
fn a_waiting_key_holds_a_desktop_pointers_click_and_the_moves_after_it() {
    let shared = test_shared(false);
    lock(&shared.frozen).rules = Some(pointing());
    shared.queued.store(1, Ordering::Release);
    assert_eq!(through(&shared, &mut moved(100.0, 50.0)), SENT);
    let mut click = left(true);
    assert_eq!(through(&shared, &mut click), ORDERED);
    assert_eq!(through(&shared, &mut moved(300.0, 60.0)), 0);
    let late = std::time::Instant::now() + std::time::Duration::from_secs(1);
    assert_eq!(shared.input.drain_packets(late).len(), 1, "the first move");
}

/// Touch, a pen and the banner's pointer stay on the main loop in desktop pointer mode too, and
/// without a map (something of ours under the pointer) so does every move.
#[test]
fn only_the_mouses_own_moves_leave_in_desktop_pointer_mode() {
    let at = (100.0, 50.0);
    let position = |rules, own, banner| direct_position(rules, 0, own, banner, false, at);
    assert_eq!(
        position(pointing(), true, false),
        Some((100, 50, 1920, 1080))
    );
    assert_eq!(position(pointing(), false, false), None);
    assert_eq!(position(pointing(), true, true), None);
    assert_eq!(position(PRESENTING, true, false), None);
    assert_eq!(
        direct_position(pointing(), 0, true, false, false, (f32::NAN, 50.0)),
        None
    );
    let shared = test_shared(false);
    lock(&shared.frozen).rules = Some(pointing());
    let mut touch = motion_event(SDL_TOUCH_MOUSEID, 100.0, 50.0, 1.0, 1.0);
    assert_eq!(through(&shared, &mut touch), 0);
}

/// The switch to relative input adds up the motion waiting in SDL's queue: a move that went as a
/// position is not in it, but leaves the queue with the rest.
#[test]
fn the_switch_to_relative_input_leaves_sent_positions_out() {
    use super::super::{automatic_mouse::classify_queued_event, mouse_mode::Queued};
    let mut event = moved(100.0, 50.0);
    assert_eq!(
        classify_queued_event(&event, false),
        (Queued::Motion(1.0, 1.0), true)
    );
    mark(&mut event, SENT, None);
    assert_eq!(classify_queued_event(&event, false), (Queued::Other, true));
}

#[test]
fn an_alt_release_waits_for_the_main_loop_while_system_keys_stay_here() {
    let rules = |system_keys| {
        Some(Rules {
            keys: Some(KeyRules {
                system_keys,
                right_alt_as_meta: false,
                swap_macos_modifiers: false,
                command_as_ctrl: false,
            }),
            ..PRESENTING
        })
    };
    let alt = |system_keys, down| {
        direct_key(
            rules(system_keys),
            (0, 0),
            SDL_SCANCODE_LALT,
            SDL_KMOD_LALT,
            down,
        )
        .is_some()
    };
    assert!(alt(false, true), "the press leaves at once");
    assert!(!alt(false, false));
    assert!(alt(true, true) && alt(true, false));
}

#[test]
fn keys_wait_behind_an_alt_release_left_to_the_main_loop() {
    let shared = test_shared(false);
    lock(&shared.frozen).rules = Some(Rules {
        keys: Some(KeyRules {
            system_keys: false,
            right_alt_as_meta: false,
            swap_macos_modifiers: false,
            command_as_ctrl: false,
        }),
        ..PRESENTING
    });
    let key = |scancode, down| {
        let mut event = event(if down {
            SDL_EVENT_KEY_DOWN
        } else {
            SDL_EVENT_KEY_UP
        });
        event.key.scancode = scancode;
        event.key.down = down;
        event
    };
    assert_eq!(through(&shared, &mut key(SDL_SCANCODE_LALT, true)), SENT);
    let mut alt_up = key(SDL_SCANCODE_LALT, false);
    assert_eq!(through(&shared, &mut alt_up), QUEUED);
    for down in [true, false] {
        let mut next = key(SDL_SCANCODE_A, down);
        assert_eq!(through(&shared, &mut next), QUEUED, "not past the Alt");
        release(&shared.ordered, &shared.queued, &shared.queued_pads, &next);
    }
    release(
        &shared.ordered,
        &shared.queued,
        &shared.queued_pads,
        &alt_up,
    );
    assert_eq!(through(&shared, &mut key(SDL_SCANCODE_A, true)), SENT);
}

/// A key event of the keyboard.
fn key(scancode: SDL_Scancode, mods: SDL_Keymod, down: bool) -> SDL_Event {
    let mut event = event(if down {
        SDL_EVENT_KEY_DOWN
    } else {
        SDL_EVENT_KEY_UP
    });
    event.key.scancode = scancode;
    event.key.r#mod = mods;
    event.key.down = down;
    event
}

/// The main loop's last wait before a picture, with `during` in place of the time it waits.
fn last_wait(shared: &Shared<TestInput>, rules: Rules, during: impl FnOnce()) {
    let ran = std::cell::Cell::new(false);
    super::super::render::delay_lent(
        // Long enough that no busy machine is done lending only after it.
        60_000_000_000,
        || rules,
        |rules| {
            let polls = freeze(&shared.frozen, rules);
            assert!(!polls, "the controllers are the main loop's");
        },
        |_| {
            during();
            ran.set(true);
        },
    );
    assert!(ran.get(), "waited");
    assert!(lock(&shared.frozen).rules.is_none(), "taken back");
}

/// Outside the present too: what comes in the last 1.5 ms before a picture leaves then, in its
/// order, and the main loop has the input again when the wait ends. Controllers are not lent for it.
#[test]
fn keys_clicks_and_the_pointer_leave_during_the_last_wait_before_a_picture() {
    let shared = test_shared(false);
    let none = SDL_KMOD_NONE;
    let mut before = key(SDL_SCANCODE_W, none, true);
    assert_eq!(through(&shared, &mut before), QUEUED, "nothing is lent yet");
    shared.dispatched(&before);
    let mut pad = event(SDL_EVENT_GAMEPAD_BUTTON_DOWN);
    last_wait(&shared, pointing(), || {
        for mut event in [
            key(SDL_SCANCODE_A, none, true),
            moved(100.0, 50.0),
            left(true),
            left(false),
            key(SDL_SCANCODE_A, none, false),
        ] {
            let mark = through(&shared, &mut event);
            assert!(sent(&event), "{mark:#x}");
        }
        assert_eq!(through(&shared, &mut pad), QUEUED_PAD);
    });
    shared.dispatched(&pad);
    let main_loop = TestInput::new();
    let code = key_input(SDL_SCANCODE_A, none, false, false, false, false).expect("A has a code");
    main_loop.with_input(|q| {
        let _ = q.send_keyboard(0x8000 | code.code, true, code.modifiers, code.flags);
        let _ = q.send_mouse_position(100, 50, 1920, 1080);
        let _ = q.send_mouse_button(1, true);
        let _ = q.send_mouse_button(1, false);
        let _ = q.send_keyboard(0x8000 | code.code, false, code.modifiers, code.flags);
    });
    let late = std::time::Instant::now() + std::time::Duration::from_secs(1);
    assert_eq!(
        shared.input.drain_packets(late),
        main_loop.drain_packets(late),
        "as the main loop would have sent them"
    );
    let mut after = key(SDL_SCANCODE_D, none, true);
    assert_eq!(
        through(&shared, &mut after),
        QUEUED,
        "the main loop's again"
    );
    assert!(shared.input.drain_packets(late).is_empty());
}

/// Alt+Tab, or a stream shortcut, in the last wait: what follows it stays behind it past the end of
/// the wait, until the main loop has handled it, and the Alt that went out is there to be let go.
#[test]
fn a_focus_change_or_a_shortcut_in_the_last_wait_holds_what_follows_for_the_main_loop() {
    let chord = SDL_Keymod(SDL_KMOD_CTRL.0 | SDL_KMOD_ALT.0 | SDL_KMOD_SHIFT.0);
    for (mut own, mark) in [
        (event(SDL_EVENT_WINDOW_FOCUS_LOST), BARRIER),
        (key(SDL_SCANCODE_TAB, chord, true), QUEUED),
    ] {
        let shared = test_shared(false);
        let late = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let mut follows = [key(SDL_SCANCODE_A, SDL_KMOD_NONE, true), left(true)];
        last_wait(&shared, pointing(), || {
            let mut alt = key(SDL_SCANCODE_LALT, SDL_KMOD_LALT, true);
            assert_eq!(through(&shared, &mut alt), SENT);
            assert_eq!(shared.input.drain_packets(late).len(), 1, "Alt");
            assert_eq!(through(&shared, &mut own), mark);
            for event in &mut follows {
                assert!(matches!(through(&shared, event), QUEUED | ORDERED));
            }
        });
        // The next wait without the main loop's events in between, as while the controllers' next
        // reading splits it.
        last_wait(&shared, pointing(), || {
            let mut next = key(SDL_SCANCODE_D, SDL_KMOD_NONE, true);
            assert_eq!(through(&shared, &mut next), QUEUED);
            shared.dispatched(&next);
        });
        assert!(shared.input.drain_packets(late).is_empty(), "{mark:#x}");
        assert_eq!(shared.take_sent_down().0, HashSet::from([0xA4]), "Alt");
        shared.dispatched(&own);
        for event in &follows {
            shared.dispatched(event);
        }
        last_wait(&shared, pointing(), || {
            let mut next = key(SDL_SCANCODE_D, SDL_KMOD_NONE, true);
            assert_eq!(through(&shared, &mut next), SENT);
        });
    }
}

/// What `moves` are on the wire when nothing else is sent.
fn relative_packets(moves: &[(i16, i16)]) -> Vec<nightjar_core::input::InputPacket> {
    let reference = TestInput::new();
    reference.with_input(|q| {
        for &(x, y) in moves {
            let _ = q.send_mouse_move(x, y);
        }
    });
    reference.drain_packets(std::time::Instant::now() + std::time::Duration::from_secs(1))
}

fn drained(shared: &Shared<TestInput>) -> Vec<nightjar_core::input::InputPacket> {
    shared
        .input
        .drain_packets(std::time::Instant::now() + std::time::Duration::from_secs(1))
}

/// The setting that sends the mouse's own motion: what the mouse reported goes to the PC, and
/// SDL's motion for the same movement, which macOS has accelerated, does not.
#[test]
fn the_mouses_own_motion_replaces_what_macos_made_of_it() {
    let shared = test_shared(true);
    shared.raw.store(true, Ordering::Release);
    shared.raw_moved(5.0, -3.0);
    let mut accelerated = motion_event(SDL_MouseID(1), 400.0, 300.0, 20.0, -12.0);
    // SAFETY: a complete event of its kind.
    let kept = unsafe { route_with_now(&shared, &mut accelerated, std::time::Instant::now) };
    assert!(!kept, "the main loop has nothing left to send");
    assert_eq!(drained(&shared), relative_packets(&[(5, -3)]));
}

/// A click the main loop has not sent holds the mouse's own motion back like SDL's; SDL's motion
/// event for that movement then sends it, behind the click.
#[test]
fn the_mouses_own_motion_waits_behind_a_click() {
    let shared = test_shared(true);
    shared.raw.store(true, Ordering::Release);
    shared.ordered.store(1, Ordering::Release);
    shared.raw_moved(4.0, 2.0);
    shared.raw_moved(1.0, 1.0);
    assert!(drained(&shared).is_empty(), "nothing passes the click");
    shared.ordered.store(0, Ordering::Release);
    let mut accelerated = motion_event(SDL_MouseID(1), 400.0, 300.0, 30.0, 18.0);
    // SAFETY: a complete event of its kind.
    unsafe { route_with_now(&shared, &mut accelerated, std::time::Instant::now) };
    assert_eq!(drained(&shared), relative_packets(&[(5, 3)]));
}

/// Without the setting, without a mouse that reports its own motion, and while the pointer is
/// not captured, SDL's motion is what counts and a raw report sends nothing.
#[test]
fn the_mouses_own_motion_is_left_alone_unless_it_is_wanted() {
    let off = test_shared(true);
    off.raw_moved(5.0, -3.0);
    let mut sdl = motion_event(SDL_MouseID(1), 400.0, 300.0, 20.0, -12.0);
    // SAFETY: a complete event of its kind.
    unsafe { route_with_now(&off, &mut sdl, std::time::Instant::now) };
    assert_eq!(drained(&off), relative_packets(&[(20, -12)]));

    let released = test_shared(false);
    released.raw.store(true, Ordering::Release);
    released.raw_moved(5.0, -3.0);
    assert!(drained(&released).is_empty());
    assert_eq!(*lock(&released.raw_pending), (0.0, 0.0));
}

/// A trackpad moves while a mouse is connected: nothing reports its own motion for it, so SDL's
/// goes to the PC, and the mouse's own counts again as soon as the mouse moves.
#[test]
fn a_trackpad_beside_a_mouse_still_moves_the_pointer() {
    let shared = test_shared(true);
    shared.raw.store(true, Ordering::Release);
    let sdl = |at_ms: u64| {
        let mut event = motion_event(SDL_MouseID(1), 400.0, 300.0, 3.0, 2.0);
        event.motion.timestamp = at_ms * 1_000_000;
        // SAFETY: a complete event of its kind.
        unsafe { route_with_now(&shared, &mut event, std::time::Instant::now) };
    };
    // The mouse, whose events SDL may see before its reports; then a long rest.
    for at in [1_000, 1_008, 1_016] {
        sdl(at);
        shared.raw_moved(5.0, -3.0);
    }
    assert_eq!(drained(&shared), relative_packets(&[(5, -3); 3]));
    // Reports held up for a moment: a fast mouse's movements are not sent twice.
    for at in 0..30 {
        sdl(9_000 + at);
    }
    shared.raw_moved(90.0, 60.0);
    assert_eq!(drained(&shared), relative_packets(&[(90, 60)]));
    // The trackpad: heard after 40 ms.
    for at in 0..20 {
        sdl(20_000 + at * 8);
    }
    assert_eq!(drained(&shared), relative_packets(&[(3, 2); 15]));
    shared.raw_moved(1.0, 1.0);
    sdl(20_200);
    assert_eq!(drained(&shared), relative_packets(&[(1, 1)]));
}

fn remote_test_rules(shared: &Shared<TestInput>, pointer: Option<PointerMap>) {
    lock(&shared.frozen).rules = Some(Rules {
        clicks: Some(ClickRules {
            nav_buttons: true,
            shift_wheel_vertical: false,
            scroll_speed: 100,
            pointer,
        }),
        keys: Some(KeyRules {
            system_keys: true,
            right_alt_as_meta: false,
            swap_macos_modifiers: false,
            command_as_ctrl: false,
        }),
        ..Default::default()
    });
}

fn remote_test_button(which: SDL_MouseID, down: bool) -> SDL_Event {
    SDL_Event {
        button: SDL_MouseButtonEvent {
            r#type: if down {
                SDL_EVENT_MOUSE_BUTTON_DOWN
            } else {
                SDL_EVENT_MOUSE_BUTTON_UP
            },
            which,
            button: SDL_BUTTON_LEFT as u8,
            down,
            ..Default::default()
        },
    }
}

fn remote_packet_kinds(shared: &Shared<TestInput>) -> Vec<u32> {
    shared
        .input
        .drain_packets(Instant::now())
        .iter()
        .map(|p| u32::from_le_bytes(p.data[4..8].try_into().unwrap()))
        .collect()
}

#[test]
fn remote_pointer_shared_left_keeps_the_first_press_and_last_release() {
    use nightjar_core::input::packets::magic::{MOUSE_BUTTON_DOWN, MOUSE_BUTTON_UP};

    for filter in [false, true] {
        for remote_first in [false, true] {
            for remote_releases_first in [false, true] {
                let shared = Arc::new(test_shared(false));
                remote_test_rules(&shared, None);
                let physical = |down| {
                    if filter {
                        let mut event = remote_test_button(SDL_MouseID(7), down);
                        // SAFETY: a valid SDL button event.
                        assert!(unsafe {
                            route_for_platform(&shared, &mut event, Instant::now, true)
                        });
                        assert!(sent(&event));
                        assert_eq!(
                            lock(&shared.sent_down)
                                .buttons
                                .contains(&mouse_button::LEFT),
                            down
                        );
                    } else {
                        shared.physical_click(true, mouse_button::LEFT, down, false);
                    }
                };
                if !remote_first {
                    physical(true);
                }
                let release_remote = shared.press_remote_left();
                if remote_first {
                    physical(true);
                }
                assert_eq!(remote_packet_kinds(&shared), [MOUSE_BUTTON_DOWN]);
                if remote_releases_first {
                    release_remote.release(true);
                    assert!(remote_packet_kinds(&shared).is_empty());
                    physical(false);
                } else {
                    physical(false);
                    assert!(remote_packet_kinds(&shared).is_empty());
                    release_remote.release(true);
                }
                assert_eq!(remote_packet_kinds(&shared), [MOUSE_BUTTON_UP]);
            }
        }
    }
}

#[test]
fn remote_pointer_click_drag_and_gate_close_have_ordered_packets() {
    use crate::siri_remote::RemoteEvent;
    use crate::stream::remote_pointer::{Dispatch, RemotePointer};
    use nightjar_core::input::packets::magic::{
        MOUSE_BUTTON_DOWN, MOUSE_BUTTON_UP, MOUSE_MOVE_REL,
    };

    for end in 0..5 {
        let shared = Arc::new(test_shared(false));
        let mut remote = RemotePointer::default();
        let down = RemoteEvent::Button { down: true };
        let up = RemoteEvent::Button { down: false };
        let apply = |remote: &mut RemotePointer, open, event| {
            remote.dispatch(open, event, || shared.press_remote_left())
        };
        assert_eq!(apply(&mut remote, true, up), Dispatch::Ignore);
        assert!(remote_packet_kinds(&shared).is_empty());
        assert_eq!(apply(&mut remote, true, down), Dispatch::Button);
        assert_eq!(apply(&mut remote, true, down), Dispatch::Ignore);
        assert_eq!(remote_packet_kinds(&shared), [MOUSE_BUTTON_DOWN]);
        if end != 0 {
            let event = RemoteEvent::Move { dx: 4.0, dy: -3.0 };
            let Dispatch::Move(dx, dy) = apply(&mut remote, true, event) else {
                panic!("drag motion must pass while the button is held");
            };
            shared.send(dx, dy, speed_factor(100));
            assert_eq!(remote_packet_kinds(&shared), [MOUSE_MOVE_REL]);
        }
        match end {
            0 | 1 => assert_eq!(apply(&mut remote, true, up), Dispatch::Button),
            2 => assert_eq!(apply(&mut remote, false, up), Dispatch::Stop),
            3 => assert_eq!(apply(&mut remote, true, RemoteEvent::Lost), Dispatch::Stop),
            _ => remote.close(),
        }
        assert_eq!(apply(&mut remote, false, down), Dispatch::Stop);
        assert_eq!(
            apply(
                &mut remote,
                false,
                RemoteEvent::Move {
                    dx: 100.0,
                    dy: 50.0
                }
            ),
            Dispatch::Stop
        );
        assert_eq!(apply(&mut remote, true, RemoteEvent::Lost), Dispatch::Stop);
        assert_eq!(apply(&mut remote, true, up), Dispatch::Ignore);
        drop(remote);
        assert_eq!(remote_packet_kinds(&shared), [MOUSE_BUTTON_UP]);
        let expected_presses = if end <= 1 { 2 } else { 1 };
        assert_eq!(
            shared.human_press_epoch.load(Ordering::Acquire),
            expected_presses
        );
    }
}

#[test]
fn remote_touch_mouse_never_orders_or_forwards_tvos_input() {
    for touch in [false, true] {
        for captured in [false, true] {
            let mut shared = test_shared(captured);
            shared.touch = touch;
            if captured {
                remote_test_rules(&shared, None);
            }
            let mut motion = motion_event(SDL_TOUCH_MOUSEID, 20.0, 30.0, 6.0, 6.0);
            let mut down = remote_test_button(SDL_TOUCH_MOUSEID, true);
            let mut up = remote_test_button(SDL_TOUCH_MOUSEID, false);
            for event in [&mut motion, &mut down, &mut up] {
                assert!(super::super::input::remote_touch_mouse_event(true, event));
                assert!(!super::super::input::remote_touch_mouse_event(false, event));
                let (queued, _) =
                    super::super::automatic_mouse::classify_pointer_event(event, touch, true);
                assert_eq!(queued, super::super::mouse_mode::Queued::Other);
                // SAFETY: all events were initialized with matching type and union member.
                assert!(unsafe { route_for_platform(&shared, event, Instant::now, true) });
                assert!(!sent(event));
            }
            assert!(!unsent_pointer_event(true, &motion));
            assert_eq!(shared.ordered.load(Ordering::Acquire), 0);
            assert!(!shared.unsent_motion.load(Ordering::Acquire));
            assert_eq!(shared.human_input_epoch.load(Ordering::Acquire), 0);
            assert_eq!(*lock(&shared.tracked_pointer), None);
            assert!(remote_packet_kinds(&shared).is_empty());

            let mut real = motion_event(SDL_MouseID(7), 23.0, 31.0, 3.0, 1.0);
            assert!(unsent_pointer_event(true, &real));
            // SAFETY: a valid motion event for a real mouse.
            assert_eq!(
                unsafe { route_for_platform(&shared, &mut real, Instant::now, true) },
                !captured
            );
            assert_eq!(*lock(&shared.tracked_pointer), Some((23.0, 31.0)));
            assert_eq!(
                shared.human_input_epoch.load(Ordering::Acquire),
                u64::from(captured)
            );
        }
    }
}

#[test]
fn delivered_remote_pause_orders_later_keyboard_input_behind_the_control_center() {
    use nightjar_core::input::packets::magic::KEY_DOWN;
    let shared = test_shared(true);
    remote_test_rules(&shared, None);
    let press = |id, scancode| SDL_Event {
        key: SDL_KeyboardEvent {
            r#type: SDL_EVENT_KEY_DOWN,
            which: SDL_KeyboardID(id),
            scancode,
            down: true,
            ..Default::default()
        },
    };
    let mut play = press(0, SDL_SCANCODE_PAUSE);
    let mut paired = press(9, SDL_SCANCODE_W);
    // SAFETY: valid SDL keyboard events.
    unsafe {
        assert!(route_for_platform(&shared, &mut play, Instant::now, true));
        assert!(route_for_platform(&shared, &mut paired, Instant::now, true));
    }
    assert!(!sent(&play));
    assert!(!sent(&paired));
    assert_eq!(shared.queued.load(Ordering::Acquire), 2);
    assert_eq!(shared.human_press_epoch.load(Ordering::Acquire), 2);
    assert!(remote_packet_kinds(&shared).is_empty());
    for event in [&play, &paired] {
        release(&shared.ordered, &shared.queued, &shared.queued_pads, event);
    }
    let mut paired = press(9, SDL_SCANCODE_W);
    // SAFETY: a valid later SDL keyboard press.
    assert!(unsafe { route_for_platform(&shared, &mut paired, Instant::now, true) });
    assert!(sent(&paired));
    assert_eq!(remote_packet_kinds(&shared), [KEY_DOWN]);
}

#[test]
fn remote_touch_mouse_clears_stale_filter_marks_without_releasing_other_events() {
    let shared = test_shared(true);
    shared.ordered.store(1, Ordering::Release);
    shared.queued.store(1, Ordering::Release);
    shared.queued_pads.store(1, Ordering::Release);
    for dirty in [SENT, SENT_CLICK, ORDERED, QUEUED, QUEUED_PAD, BARRIER] {
        let motion = motion_event(SDL_TOUCH_MOUSEID, 5.0, 5.0, 1.0, 1.0);
        let button = remote_test_button(SDL_TOUCH_MOUSEID, true);
        for mut event in [motion, button] {
            event.common.reserved = dirty;
            // SAFETY: valid SDL motion and mouse button events, with SDL's common header dirtied.
            assert!(unsafe { route_for_platform(&shared, &mut event, Instant::now, true) });
            assert!(!sent(&event));
            release(&shared.ordered, &shared.queued, &shared.queued_pads, &event);
            assert_eq!(shared.ordered.load(Ordering::Acquire), 1);
            assert_eq!(shared.queued.load(Ordering::Acquire), 1);
            assert_eq!(shared.queued_pads.load(Ordering::Acquire), 1);
        }
    }
    assert!(remote_packet_kinds(&shared).is_empty());
}

#[test]
fn remote_warp_echo_never_consumes_later_real_mouse_motion_at_the_same_point() {
    let shared = test_shared(true);
    let mut echo = motion_event(SDL_MouseID(0), 44.0, 45.0, 5.0, 5.0);
    let mut real = echo;
    UIKIT_WARP.set(true);
    // SAFETY: both motion events have valid matching union members.
    assert!(!unsafe { route_for_platform(&shared, &mut echo, Instant::now, true) });
    UIKIT_WARP.set(false);
    assert!(remote_packet_kinds(&shared).is_empty());
    // SAFETY: a valid later mouse motion at the same location.
    assert!(!unsafe { route_for_platform(&shared, &mut real, Instant::now, true) });
    assert_eq!(*lock(&shared.tracked_pointer), Some((44.0, 45.0)));
    assert_eq!(
        remote_packet_kinds(&shared),
        [nightjar_core::input::packets::magic::MOUSE_MOVE_REL]
    );
}

#[test]
fn remote_pointer_drop_and_physical_release_all_keys_send_one_up() {
    use crate::siri_remote::RemoteEvent;
    use crate::stream::remote_pointer::{Dispatch, RemotePointer};
    use nightjar_core::input::packets::magic::{MOUSE_BUTTON_DOWN, MOUSE_BUTTON_UP};

    let shared = Arc::new(test_shared(true));
    remote_test_rules(&shared, None);
    let mut remote = RemotePointer::default();
    assert_eq!(
        remote.dispatch(true, RemoteEvent::Button { down: true }, || {
            shared.press_remote_left()
        }),
        Dispatch::Button
    );
    let mut button = remote_test_button(SDL_MouseID(7), true);
    // SAFETY: a valid SDL mouse press while the filter has click rules.
    assert!(unsafe { route_for_platform(&shared, &mut button, Instant::now, true) });
    assert_eq!(remote_packet_kinds(&shared), [MOUSE_BUTTON_DOWN]);

    // The same release operations used by raise_all_keys, with a disconnect still queued.
    remote.close();
    assert!(shared.take_sent_down().1.is_empty());
    assert!(!lock(&shared.sent_down).physical_left);
    assert_eq!(
        remote.dispatch(true, RemoteEvent::Lost, || panic!("Lost cannot press")),
        Dispatch::Stop
    );
    drop(remote);
    assert_eq!(remote_packet_kinds(&shared), [MOUSE_BUTTON_UP]);

    let mut remote = RemotePointer::default();
    remote.dispatch(true, RemoteEvent::Button { down: true }, || {
        shared.press_remote_left()
    });
    drop(remote);
    assert_eq!(
        remote_packet_kinds(&shared),
        [MOUSE_BUTTON_DOWN, MOUSE_BUTTON_UP]
    );
}

#[test]
fn remote_touch_mouse_does_not_send_absolute_position_or_block_the_real_mouse() {
    use nightjar_core::input::packets::magic::MOUSE_MOVE_ABS;

    let mut shared = test_shared(false);
    shared.touch = false;
    remote_test_rules(
        &shared,
        Some(PointerMap {
            rect: (0.0, 0.0, 640.0, 480.0),
            flipped: false,
            density: 1.0,
            window: (640.0, 480.0),
            picture: (1920, 1080),
        }),
    );
    let mut synthetic = motion_event(SDL_TOUCH_MOUSEID, 20.0, 30.0, 6.0, 6.0);
    let mut real = motion_event(SDL_MouseID(7), 24.0, 35.0, 4.0, 5.0);
    // SAFETY: both events contain a matching SDL motion payload.
    unsafe {
        assert!(route_for_platform(
            &shared,
            &mut synthetic,
            Instant::now,
            true
        ));
        assert!(route_for_platform(&shared, &mut real, Instant::now, true));
    }
    assert!(!sent(&synthetic));
    assert!(sent(&real));
    assert_eq!(*lock(&shared.tracked_pointer), Some((24.0, 35.0)));
    assert_eq!(remote_packet_kinds(&shared), [MOUSE_MOVE_ABS]);
}

#[test]
fn remote_pointer_lost_keeps_a_physical_left_press_held() {
    use crate::siri_remote::RemoteEvent;
    use crate::stream::remote_pointer::{Dispatch, RemotePointer};
    use nightjar_core::input::packets::magic::{MOUSE_BUTTON_DOWN, MOUSE_BUTTON_UP};
    let shared = Arc::new(test_shared(true));
    remote_test_rules(&shared, None);
    let mut remote = RemotePointer::default();
    remote.dispatch(true, RemoteEvent::Button { down: true }, || {
        shared.press_remote_left()
    });
    let mut down = remote_test_button(SDL_MouseID(7), true);
    // SAFETY: a valid SDL mouse button event.
    assert!(unsafe { route_for_platform(&shared, &mut down, Instant::now, true) });
    assert_eq!(remote_packet_kinds(&shared), [MOUSE_BUTTON_DOWN]);
    assert_eq!(
        remote.dispatch(true, RemoteEvent::Lost, || panic!("Lost cannot press")),
        Dispatch::Stop
    );
    drop(remote);
    assert!(remote_packet_kinds(&shared).is_empty());
    let mut up = remote_test_button(SDL_MouseID(7), false);
    // SAFETY: a valid SDL mouse button event.
    assert!(unsafe { route_for_platform(&shared, &mut up, Instant::now, true) });
    assert_eq!(remote_packet_kinds(&shared), [MOUSE_BUTTON_UP]);
}

#[test]
fn camera_drag_orders_both_edges_and_first_move_but_leaves_left_drag_alone() {
    for (enabled, button, direct) in [
        (true, SDL_BUTTON_RIGHT, false),
        (true, SDL_BUTTON_LEFT, true),
        (false, SDL_BUTTON_RIGHT, true),
    ] {
        let shared = test_shared(false);
        lock(&shared.frozen).rules = Some(Rules {
            right_drag: enabled,
            ..pointing()
        });
        let click = |down| {
            let mut event = left(down);
            event.button.button = button as u8;
            event
        };
        for mut event in [click(true), moved(10.0, 20.0), click(false)] {
            through(&shared, &mut event);
            assert_eq!(sent(&event), direct);
        }
    }
    // A release during another present must also hold back the following motion.
    let shared = test_shared(true);
    lock(&shared.frozen).rules = Some(Rules {
        right_drag: true,
        ..PRESENTING
    });
    let mut release = left(false);
    release.button.button = SDL_BUTTON_RIGHT as u8;
    through(&shared, &mut release);
    assert!(!sent(&release));
    let mut motion = moved(20.0, 10.0);
    through(&shared, &mut motion);
    assert!(!sent(&motion));
}

#[test]
fn flushing_gamepad_events_clears_queued_pads_across_both_split_screen_streams() {
    let stream_a = Arc::new(test_shared(false));
    let stream_b = Arc::new(test_shared(false));
    stream_a.queued_pads.store(3, Ordering::Release);
    stream_b.queued_pads.store(2, Ordering::Release);

    clear_served_queued_pads(&[stream_a.clone(), stream_b.clone()]);
    assert_eq!(stream_a.queued_pads.load(Ordering::Acquire), 0);
    assert_eq!(stream_b.queued_pads.load(Ordering::Acquire), 0);

    // Even after Stream B closes and leaves `served`, flushing still clears Stream A.
    stream_a.queued_pads.store(1, Ordering::Release);
    clear_served_queued_pads(std::slice::from_ref(&stream_a));
    assert_eq!(stream_a.queued_pads.load(Ordering::Acquire), 0);
}

#[test]
fn radial_wheel_only_queues_the_selected_button_during_present() {
    for selected in [SDL_GAMEPAD_BUTTON_GUIDE, SDL_GAMEPAD_BUTTON_START] {
        for button in [SDL_GAMEPAD_BUTTON_GUIDE, SDL_GAMEPAD_BUTTON_START] {
            let shared = test_shared(true);
            let mut pads = Gamepads::default();
            pads.push_test_mouse_pad((0, 0), (0, 0));
            // The test pad starts in mouse mode. Turn it off before the first edge so the
            // filter has no local mouse-mode notification to forward to the main loop.
            assert_eq!(
                shared.input.with_input(|q| pads.toggle_mouse(q)),
                Some(false)
            );
            lock(&shared.frozen).pads = Some(Lent(pads));
            lock(&shared.frozen).rules = Some(PRESENTING);
            shared
                .radial_button
                .store(selected.0 as u32, Ordering::Release);
            for down in [true, false] {
                let mut ev = event(if down {
                    SDL_EVENT_GAMEPAD_BUTTON_DOWN
                } else {
                    SDL_EVENT_GAMEPAD_BUTTON_UP
                });
                ev.gbutton.which = SDL_JoystickID(1);
                ev.gbutton.button = button.0 as u8;
                ev.gbutton.down = down;
                // SAFETY: a complete button event.
                let queued = unsafe { route_with_now(&shared, &mut ev, Instant::now) };
                assert_eq!(
                    queued,
                    button == selected,
                    "selected={}, button={}, down={down}",
                    selected.0,
                    button.0
                );
                if queued {
                    assert!(shared.input.drain_packets(Instant::now()).is_empty());
                    shared.dispatched(&ev);
                }
            }
        }
    }
}

#[test]
fn split_park_releases_the_wheel_button_during_present() {
    for button in [SDL_GAMEPAD_BUTTON_START, SDL_GAMEPAD_BUTTON_GUIDE] {
        let shared = test_shared(true);
        let mut pads = Gamepads::default();
        pads.push_test_mouse_pad((0, 0), (0, 0));
        assert_eq!(
            shared.input.with_input(|q| pads.toggle_mouse(q)),
            Some(false)
        );
        lock(&shared.frozen).pads = Some(Lent(pads));
        lock(&shared.frozen).rules = Some(PRESENTING);
        shared
            .radial_button
            .store(button.0 as u32, Ordering::Release);
        shared.set_primary(false);
        for down in [true, false] {
            let mut ev = event(if down {
                SDL_EVENT_GAMEPAD_BUTTON_DOWN
            } else {
                SDL_EVENT_GAMEPAD_BUTTON_UP
            });
            ev.gbutton.which = SDL_JoystickID(1);
            ev.gbutton.button = button.0 as u8;
            ev.gbutton.down = down;
            // SAFETY: a complete button event.
            assert!(!unsafe { route_with_now(&shared, &mut ev, Instant::now) });
        }
        assert_eq!(shared.radial_button.load(Ordering::Acquire), u32::MAX);
    }
}

/// Nothing the filter keeps from the main loop, or hands to another side of a split screen, is lost
/// on the screen's timer (`screen_rest`).
#[test]
fn whatever_passes_the_filter_counts_as_a_person_at_the_device() {
    use crate::screen_rest::done_so_far;
    let shared = test_shared(true);
    let counted = |event: &mut SDL_Event| {
        let before = done_so_far();
        // SAFETY: a complete event of its kind.
        let kept = unsafe { route_with_now(&shared, event, std::time::Instant::now) };
        (kept, done_so_far() != before)
    };
    let mut motion = moved(100.0, 50.0);
    assert_eq!(counted(&mut motion), (false, true), "sent from the filter");
    assert_eq!(
        counted(&mut key(SDL_SCANCODE_A, SDL_KMOD_NONE, true)),
        (true, true)
    );
    assert_eq!(counted(&mut left(true)), (true, true));
    assert_eq!(
        counted(&mut event(SDL_EVENT_GAMEPAD_BUTTON_DOWN)),
        (true, true)
    );
    let mut stick = event(SDL_EVENT_GAMEPAD_AXIS_MOTION);
    stick.gaxis.value = 20_000;
    assert_eq!(counted(&mut stick), (true, true));
    stick.gaxis.value = 3_000;
    assert_eq!(counted(&mut stick), (true, false), "a drifting stick");
    let mut gyro = event(SDL_EVENT_GAMEPAD_SENSOR_UPDATE);
    gyro.gsensor.sensor = SDL_SENSOR_GYRO.0;
    gyro.gsensor.data = [3.0, 3.0, 3.0];
    assert_eq!(
        counted(&mut gyro),
        (true, false),
        "a controller's motion sensor"
    );
}

/// The filter keeps captured motion from the main loop; TV remote mode still shows the pointer.
#[test]
fn captured_motion_counts_as_the_mouses_and_a_remote_press_does_not() {
    use super::super::remote_keys::RemoteKeys;
    let shared = test_shared(true);
    let mut keys = RemoteKeys::default();
    let press = |keys: &mut RemoteKeys| {
        let mut press = key(SDL_SCANCODE_UP, SDL_KMOD_NONE, true);
        // SAFETY: a valid SDL keyboard event.
        assert!(unsafe { route_for_platform(&shared, &mut press, Instant::now, true) });
        keys.pointer_moved = false;
        keys.follow_mouse(shared.mouse_motions());
        assert!(!keys.pointer_moved);
    };
    press(&mut keys);
    for _ in 0..2 {
        let mut motion = motion_event(SDL_MouseID(4), 5.0, 5.0, 3.0, 1.0);
        // SAFETY: a valid SDL motion event.
        let queued = unsafe { route_for_platform(&shared, &mut motion, Instant::now, true) };
        assert!(!queued, "the main loop never sees it");
        keys.follow_mouse(shared.mouse_motions());
        assert!(keys.pointer_moved);
        press(&mut keys);
    }
}

/// What an Apple TV drops in the background was counted here first.
#[test]
fn a_remote_press_and_a_motion_sample_hold_input_back_until_dispatched() {
    let shared = test_shared(false);
    lock(&shared.frozen).rules = Some(PRESENTING);
    let mut sample = event(SDL_EVENT_GAMEPAD_SENSOR_UPDATE);
    sample.gsensor.which = SDL_JoystickID(9);
    for mut dropped in [key(SDL_SCANCODE_UP, SDL_KMOD_NONE, true), sample] {
        let paired = |down| {
            let mut next = key(SDL_SCANCODE_A, SDL_KMOD_NONE, down);
            next.key.which = SDL_KeyboardID(7);
            // SAFETY: a valid SDL keyboard event.
            assert!(unsafe { route_for_platform(&shared, &mut next, Instant::now, true) });
            let direct = sent(&next);
            shared.dispatched(&next);
            direct
        };
        // SAFETY: a valid SDL event of its kind.
        assert!(unsafe { route_for_platform(&shared, &mut dropped, Instant::now, true) });
        assert!(!paired(true));
        shared.dispatched(&dropped);
        assert!(paired(true));
        assert!(paired(false));
    }
}
