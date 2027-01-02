//! Exercise SDL's actual queue across both relative-mode flushes without
//! needing a window or a mouse. The input filter still owns all ordering marks.

use super::*;
use crate::stream::automatic_mouse::camera_switch;
use crate::stream::mouse_mode::{AutoMouse, CameraPress};
use nightjar_policy::cursor_mode::HostState;

fn right(down: bool) -> SDL_Event {
    let mut button = left(down);
    button.button.button = SDL_BUTTON_RIGHT as u8;
    button
}

fn motion(x: f32, delta: f32) -> SDL_Event {
    motion_event(SDL_MouseID(1), x, 20.0, delta, 0.0)
}

fn wheel_at(x: f32) -> SDL_Event {
    let mut wheel = event(SDL_EVENT_MOUSE_WHEEL);
    wheel.wheel.y = 1.0;
    wheel.wheel.mouse_x = x;
    wheel.wheel.mouse_y = 20.0;
    wheel
}

fn shortcut() -> SDL_Event {
    let mut key = event(SDL_EVENT_KEY_DOWN);
    key.key.down = true;
    key.key.scancode = SDL_SCANCODE_Z;
    key.key.r#mod = SDL_Keymod(SDL_KMOD_CTRL.0 | SDL_KMOD_ALT.0 | SDL_KMOD_SHIFT.0);
    key
}

/// All events can have the same timestamp. Dispatch them in queue order,
/// using SDL's own flush in place of the platform's capture operation.
fn batch(events: Vec<SDL_Event>, relative: &[(i16, i16)]) -> Vec<f32> {
    dispatch(events, relative, false)
}

fn restore(shared: &Shared<TestInput>, press: CameraPress, now: Instant) -> f32 {
    shared.set_active(false);
    shared.camera_drag.store(false, Ordering::Release);
    let local = press.origin;
    camera_switch(Some(local), || {
        shared.pending_warps.record(local.0, local.1, now);
        flush()
    });
    local.0
}

fn dispatch(mut events: Vec<SDL_Event>, relative: &[(i16, i16)], captured: bool) -> Vec<f32> {
    let _guard = crate::sdl::TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut auto = AutoMouse::new((1920, 1080), None);
    auto.policy.on_state(
        0,
        HostState {
            visible: true,
            composited: false,
            x_norm: 4096,
            y_norm: 9000,
            clip: None,
        },
        None,
        (1, 1),
    );
    if captured {
        auto.press_right(CameraPress {
            window: 7,
            origin: (100.0, 20.0),
        });
        auto.policy.set_buttons_held(1, true);
        assert!(auto.start_drag(2, (300.0, 0.0), || true).is_some());
    }
    let shared = test_shared(captured);
    shared.camera_drag.store(captured, Ordering::Release);
    let now = Instant::now();
    lock(&shared.frozen).rules = Some(Rules {
        right_drag: true,
        ..pointing()
    });
    for e in &mut events {
        through(&shared, e);
        assert!(!sent(e));
    }
    let mut clicks = Vec::new();
    let mut movements = Vec::new();
    let mut x = 0.0;
    let mut local = 0.0;
    let mut owns = true;
    // SAFETY: this test owns the event subsystem and uses complete SDL
    // events. The buffer passed to SDL_ADDEVENT covers the entire batch.
    unsafe {
        assert!(SDL_InitSubSystem(SDL_INIT_EVENTS));
        let n = events.len() as i32;
        assert_eq!(
            SDL_PeepEvents(events.as_mut_ptr(), n, SDL_ADDEVENT, 0, 0),
            n
        );
        let mut e = SDL_Event::default();
        while SDL_PeepEvents(&mut e, 1, SDL_GETEVENT, SDL_EVENT_FIRST.0, SDL_EVENT_LAST.0) == 1 {
            if shared.pending_warps.consume_event_echo(&e, now) {
                continue;
            }
            match SDL_EventType(e.r#type) {
                SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                    let b = e.button;
                    if !owns {
                        if b.down {
                            // The click takes input back at its own position.
                            owns = true;
                            x = b.x;
                            assert_eq!(local, b.x, "recapture must not jump");
                        }
                    } else if b.button == SDL_BUTTON_RIGHT as u8 {
                        if b.down {
                            auto.press_right(CameraPress {
                                window: b.windowID.0,
                                origin: (b.x, b.y),
                            });
                        } else if let Some(press) = auto.finish_drag(3) {
                            local = restore(&shared, press, now);
                            x = press.origin.0;
                        }
                        auto.policy.set_buttons_held(3, b.down);
                    } else if b.down {
                        if captured {
                            assert_eq!(local, x, "local and PC pointers at the click");
                            assert_eq!(b.x, x, "button position at dispatch");
                        }
                        clicks.push(x);
                    }
                }
                SDL_EVENT_MOUSE_MOTION if !owns && preserved_motion(&e.motion) => {
                    local = e.motion.x;
                }
                SDL_EVENT_MOUSE_MOTION if owns => {
                    let m = e.motion;
                    if let Some((dx, dy)) =
                        auto.start_drag(2, (m.xrel, m.yrel), || camera_switch(None, flush))
                    {
                        shared.pending_warps.clear();
                        shared.send(dx, dy, 1.0);
                        shared.set_active(true);
                    } else if shared.active.load(Ordering::Acquire) {
                        shared.send_queued(m.xrel, m.yrel, 100);
                    } else {
                        if preserved_motion(&m) {
                            local = m.x;
                            shared.pending_warps.record(m.x, m.y, now);
                        }
                        x = m.x;
                    }
                }
                SDL_EVENT_MOUSE_WHEEL if owns => {
                    assert_eq!(e.wheel.mouse_x, x, "wheel position at dispatch");
                }
                SDL_EVENT_KEY_DOWN if !e.key.repeat => {
                    use crate::shortcuts::{Action, Scope};
                    let action = crate::shortcuts_runtime::key_action(
                        Scope::Stream,
                        e.key.scancode,
                        e.key.r#mod,
                    );
                    if matches!(action, Some(Action::Capture | Action::SystemKeys)) {
                        if let Some(press) = auto.release_buttons(3) {
                            local = restore(&shared, press, now);
                        }
                        if action == Some(Action::Capture) {
                            owns = !owns;
                        }
                        // Reapplying capture calls pointer_to_pc before later clicks.
                        if owns {
                            x = local;
                        }
                    }
                }
                _ => {}
            }
            // Drain at each step so the input queue cannot combine motion
            // from opposite sides of a button event and hide a reordering.
            movements.extend(drained(&shared));
            shared.dispatched(&e);
        }
        SDL_QuitSubSystem(SDL_INIT_EVENTS);
    }
    let expected: Vec<_> = relative
        .iter()
        .flat_map(|delta| relative_packets(std::slice::from_ref(delta)))
        .collect();
    assert_eq!(movements, expected);
    clicks
}

fn flush() -> bool {
    // SAFETY: the calling test owns the event subsystem.
    unsafe { SDL_FlushEvent(SDL_EVENT_MOUSE_MOTION.0) };
    true
}

#[test]
fn camera_drag_motion_cannot_pass_a_capture_shortcut() {
    batch(
        vec![
            right(true),
            motion(4.0, 4.0),
            shortcut(),
            motion(94.0, 90.0),
        ],
        &[(4, 0)],
    );
}

#[test]
fn camera_drag_keeps_two_drags_and_the_absolute_move_before_a_click() {
    let clicks = batch(
        vec![
            right(true),
            motion(4.0, 4.0),
            right(false),
            right(true),
            motion(10.0, 6.0),
            right(false),
            motion(84.0, 74.0),
            left(true),
        ],
        &[(4, 0), (6, 0)],
    );
    assert_eq!(clicks, [84.0]);
}

#[test]
fn camera_drag_keeps_sdl_deltas_on_both_sides_of_a_click() {
    batch(
        vec![
            right(true),
            motion(4.0, 4.0),
            left(true),
            motion(12.0, 8.0),
            right(false),
        ],
        &[(4, 0), (8, 0)],
    );
}

#[test]
fn camera_drag_motion_waits_for_a_shortcut_even_in_a_later_batch() {
    let shared = test_shared(true);
    shared.camera_drag.store(true, Ordering::Release);
    lock(&shared.frozen).rules = Some(Rules {
        right_drag: true,
        ..PRESENTING
    });
    let mut key = shortcut();
    through(&shared, &mut key);
    let mut moved = motion(90.0, 90.0);
    // SAFETY: this is a complete SDL mouse movement.
    let kept = unsafe { route_with_now(&shared, &mut moved, Instant::now) };
    assert!(
        kept && !sent(&moved),
        "the shortcut takes input before the move"
    );
    assert!(drained(&shared).is_empty());
    shared.dispatched(&key);
    assert_eq!(shared.ordered.load(Ordering::Acquire), 0);
    assert_eq!(shared.queued.load(Ordering::Acquire), 0);
}

#[test]
fn camera_drag_release_in_the_next_batch_rebases_the_move_before_a_click() {
    // At right-up SDL still counts relative movement from the drag's end
    // at 400. The desktop pointer returns to 100 and moves five from there.
    let clicks = dispatch(
        vec![right(false), motion(405.0, 5.0), left(true)],
        &[],
        true,
    );
    assert_eq!(clicks, [105.0]);
}

#[test]
fn camera_drag_a_return_over_the_origin_is_earlier_than_the_warp() {
    let press = |x| {
        let mut e = right(true);
        e.button.x = x;
        e.button.y = 20.0;
        e
    };
    batch(
        vec![
            press(100.0),
            motion(104.0, 4.0),
            right(false),
            press(104.0),
            motion(100.0, -4.0),
            right(false),
        ],
        &[(4, 0), (-4, 0)],
    );
}

#[test]
fn camera_drag_only_queued_motion_can_pass_the_warp_guard() {
    let warps = PendingWarps::default();
    let now = Instant::now();
    warps.record(100.0, 20.0, now);
    let mut earlier = motion(100.0, -4.0);
    earlier.common.reserved = PRESERVED_MOTION;
    assert!(!warps.consume_event_echo(&earlier, now));
    assert!(warps.consume_event_echo(&motion(100.0, 0.0), now));
    assert!(!warps.consume_event_echo(&motion(100.0, 0.0), now));
}

fn at(mut button: SDL_Event, x: f32) -> SDL_Event {
    button.button.x = x;
    button.button.y = 20.0;
    button
}

#[test]
fn camera_drag_clicks_stay_in_order_across_keys_and_recapture() {
    let walk = |repeat| {
        let mut key = event(SDL_EVENT_KEY_DOWN);
        key.key.scancode = SDL_SCANCODE_W;
        key.key.down = true;
        key.key.repeat = repeat;
        key
    };
    let mut system = shortcut();
    system.key.scancode = SDL_SCANCODE_G;
    let up = right(false);
    let moved = motion(405.0, 5.0);
    let press = at(left(true), 405.0);
    let lift = at(left(false), 405.0);
    let cases = [
        ("repeat", vec![up, walk(true), moved, press], vec![105.0]),
        ("ordinary", vec![up, walk(false), moved, press], vec![105.0]),
        (
            "recapture",
            vec![shortcut(), moved, press, lift, press],
            vec![105.0],
        ),
        (
            "system keys",
            vec![
                system,
                wheel_at(400.0),
                at(left(true), 400.0),
                at(left(false), 400.0),
                moved,
                press,
            ],
            vec![100.0, 105.0],
        ),
    ];
    for (name, events, expected) in cases {
        assert_eq!(dispatch(events, &[], true), expected, "{name}");
    }
}

#[test]
fn camera_drag_subsequent_moves_follow_each_new_release_in_order() {
    // All events were generated while still captured from x = 100. The
    // second camera movement must not shift the point of either click.
    let clicks = dispatch(
        vec![
            right(false),
            motion(405.0, 5.0),
            at(right(true), 405.0),
            motion(409.0, 4.0),
            at(right(false), 409.0),
            at(left(true), 409.0),
            at(left(false), 409.0),
            motion(416.0, 7.0),
            at(left(true), 416.0),
            at(left(false), 416.0),
            motion(413.0, -3.0),
            at(left(true), 413.0),
        ],
        &[(4, 0)],
        true,
    );
    assert_eq!(clicks, [105.0, 112.0, 109.0]);
}

#[test]
fn camera_drag_does_not_replay_local_moves_after_focus_loss() {
    let _guard = crate::sdl::TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut batch = [
        event(SDL_EVENT_WINDOW_FOCUS_LOST),
        event(SDL_EVENT_WINDOW_FOCUS_GAINED),
        motion(405.0, 5.0),
    ];
    // SAFETY: this test owns the event subsystem and the three-event buffer.
    unsafe {
        assert!(SDL_InitSubSystem(SDL_INIT_EVENTS));
        assert_eq!(SDL_PeepEvents(batch.as_mut_ptr(), 3, SDL_ADDEVENT, 0, 0), 3);
        camera_switch(Some((100.0, 20.0)), flush);
        assert_eq!(
            SDL_PeepEvents(
                batch.as_mut_ptr(),
                3,
                SDL_GETEVENT,
                SDL_EVENT_FIRST.0,
                SDL_EVENT_LAST.0
            ),
            3
        );
        SDL_QuitSubSystem(SDL_INIT_EVENTS);
        assert_eq!(batch[2].motion.x, 405.0);
        assert!(!preserved_motion(&batch[2].motion));
    }
}

#[test]
fn camera_drag_raw_reports_do_not_cross_the_release() {
    for raw in [false, true] {
        for early in [false, true] {
            let settings = crate::config::Settings {
                raw_mouse: raw,
                right_drag_camera: true,
                ..Default::default()
            };
            let drag = settings.camera_drag_available(true);
            let shared = test_shared(drag);
            if !drag {
                lock(&shared.frozen).rules = Some(pointing());
            }
            shared.raw.store(raw, Ordering::Release);
            shared.camera_drag.store(drag, Ordering::Release);
            let mut key = event(SDL_EVENT_KEY_DOWN);
            key.key.down = true;
            key.key.scancode = SDL_SCANCODE_W;
            through(&shared, &mut key);
            drained(&shared);
            shared.raw_moved(4.0, 0.0);
            let mut first = motion(404.0, 4.0);
            through(&shared, &mut first);
            if early {
                shared.raw_moved(5.0, 0.0);
            }
            let mut up = at(right(false), 404.0);
            through(&shared, &mut up);
            if !early {
                shared.raw_moved(5.0, 0.0);
            }
            let mut next = motion(409.0, 5.0);
            through(&shared, &mut next);
            shared.dispatched(&key);
            let expected = if drag {
                // SAFETY: this is a complete SDL motion event.
                let m = unsafe { first.motion };
                shared.send_queued(m.xrel, m.yrel, 100);
                relative_packets(&[(4, 0)])
            } else {
                // The ordinary visible pointer keeps both positions. Neither
                // raw callback may add another relative movement.
                let reference = TestInput::new();
                reference.with_input(|q| {
                    let _ = q.send_mouse_position(404, 20, 1920, 1080);
                    let _ = q.send_mouse_button(mouse_button::RIGHT, false);
                    let _ = q.send_mouse_position(409, 20, 1920, 1080);
                });
                reference.drain_packets(Instant::now() + std::time::Duration::from_secs(1))
            };
            assert_eq!(
                drained(&shared),
                expected,
                "raw={raw}, report before up={early}"
            );
            shared.set_active(false);
            shared.dispatched(&up);
            shared.set_active(true);
            shared.send_raw_pending();
            assert!(drained(&shared).is_empty());
            assert_eq!(drag, !raw);
            assert!(settings.camera_drag_available(false));
        }
    }
}

#[test]
#[cfg(target_os = "linux")]
fn camera_drag_focus_regain_preserves_both_sides_of_a_click() {
    let click = at(left(true), 105.0);
    focus_regain(&[motion(105.0, 5.0), click], None);
    focus_regain(&[click], Some(105.0));
}

#[test]
#[cfg(target_os = "linux")]
fn camera_drag_focus_regain_positions_before_a_wheel_turn() {
    focus_regain(&[wheel_at(105.0)], Some(105.0));
}

#[test]
#[cfg(target_os = "linux")]
fn camera_drag_focus_regain_skips_native_pen_motion_before_a_click() {
    let pen = motion_event(SDL_PEN_MOUSEID, 88.0, 20.0, 2.0, 0.0);
    let click = at(left(true), 105.0);
    focus_regain(&[pen, click], Some(105.0));
}

#[test]
#[cfg(target_os = "linux")]
fn camera_drag_focus_regain_skips_touch_disabled_buttons_and_sent_motion() {
    let mut touch = at(left(true), 90.0);
    touch.button.which = SDL_TOUCH_MOUSEID;
    let mut back = at(left(true), 92.0);
    back.button.button = SDL_BUTTON_X1 as u8;
    let mut sent = motion(96.0, 4.0);
    sent.common.reserved = SENT;
    focus_regain(&[touch, back, sent, at(left(true), 105.0)], Some(105.0));
}

#[cfg(target_os = "linux")]
fn focus_regain(before_move: &[SDL_Event], expected: Option<f32>) {
    use crate::stream::{
        automatic_mouse::{recapture_position, release_on_focus_loss},
        mouse_mode::CameraDrag,
    };
    let _guard = crate::sdl::TEST_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    // SAFETY: the dummy video driver runs entirely in process. Hiding and showing
    // its window drives real SDL focus changes before the main loop handles them.
    unsafe {
        assert!(SDL_SetHint(SDL_HINT_VIDEO_DRIVER, c"dummy".as_ptr()));
        assert!(SDL_InitSubSystem(SDL_INIT_VIDEO));
        let window = SDL_CreateWindow(c"camera".as_ptr(), 640, 480, SDL_WindowFlags(0));
        assert!(!window.is_null());
        assert!(SDL_SetWindowRelativeMouseMode(window, true));
        SDL_FlushEvents(SDL_EVENT_FIRST.0, SDL_EVENT_LAST.0);
        assert!(SDL_HideWindow(window));
        assert!(SDL_ShowWindow(window));
        assert_eq!(SDL_GetKeyboardFocus(), window);
        assert!(SDL_GetWindowRelativeMouseMode(window));
        SDL_WarpMouseInWindow(window, 125.0, 20.0);
        let mut moves = before_move.to_vec();
        moves.push(motion(125.0, 20.0));
        let id = SDL_GetWindowID(window);
        for e in &mut moves {
            match SDL_EventType(e.r#type) {
                SDL_EVENT_MOUSE_MOTION => e.motion.windowID = id,
                SDL_EVENT_MOUSE_WHEEL => e.wheel.windowID = id,
                SDL_EVENT_MOUSE_BUTTON_DOWN => e.button.windowID = id,
                _ => unreachable!(),
            }
        }
        let point = |e: &SDL_Event| match SDL_EventType(e.r#type) {
            SDL_EVENT_MOUSE_MOTION => ("move", e.motion.x),
            SDL_EVENT_MOUSE_WHEEL => ("wheel", e.wheel.mouse_x),
            SDL_EVENT_MOUSE_BUTTON_DOWN => ("click", e.button.x),
            _ => unreachable!(),
        };
        let count = moves.len() as i32;
        assert_eq!(
            SDL_PeepEvents(moves.as_mut_ptr(), count, SDL_ADDEVENT, 0, 0),
            count
        );
        let mut position = None;
        let mut event = SDL_Event::default();
        let mut seen = Vec::new();
        while SDL_PeepEvents(
            &mut event,
            1,
            SDL_GETEVENT,
            SDL_EVENT_FIRST.0,
            SDL_EVENT_LAST.0,
        ) == 1
        {
            match SDL_EventType(event.r#type) {
                SDL_EVENT_WINDOW_FOCUS_LOST => {
                    let press = CameraPress {
                        window: SDL_GetWindowID(window).0,
                        origin: (100.0, 20.0),
                    };
                    release_on_focus_loss(Some(CameraDrag::Captured(press)), || {
                        assert!(SDL_SetWindowRelativeMouseMode(window, false));
                    });
                }
                SDL_EVENT_WINDOW_FOCUS_GAINED => {
                    let mut current = (0.0, 0.0);
                    SDL_GetMouseState(&mut current.0, &mut current.1);
                    assert_eq!(
                        recapture_position(window, false, true, true, false),
                        Some(current)
                    );
                    // Native touch and pen are on. Mouse navigation buttons are off.
                    position = Some(recapture_position(window, true, true, true, false));
                }
                SDL_EVENT_MOUSE_MOTION | SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_WHEEL => {
                    seen.push(point(&event));
                }
                _ => {}
            }
        }
        SDL_DestroyWindow(window);
        SDL_QuitSubSystem(SDL_INIT_VIDEO);
        SDL_ResetHint(SDL_HINT_VIDEO_DRIVER);
        assert_eq!(seen, moves.iter().map(point).collect::<Vec<_>>());
        assert_eq!(position, Some(expected.map(|x| (x, 20.0))));
    }
}
