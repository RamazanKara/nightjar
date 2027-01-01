//! Unit tests for [`InputQueue`] mouse motion, scrolling, keyboard, text ordering,
//! backpressure and grace-period state holding.

mod devices;
mod grace;
mod order;
mod speaker;

use nightjar_engine::input::queue::code_points;
use super::*;
use crate::control::negotiation::{encryption, feature};
use crate::input::packets::button;
use rubylight_protocol::pen;
use rubylight_wire::input::{decode, Input};

fn sunshine() -> HostCapabilities {
    HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: feature::PEN_TOUCH_EVENTS | feature::CONTROLLER_TOUCH_EVENTS,
        encryption_enabled: encryption::CONTROL_V2,
        control_messages: vec![],
        client_roaming: false,
        direct_input: false,
        progress_ping: false,
        cursor_shape_large: false,
        cursor_state: false,
    }
}

fn gfe() -> HostCapabilities {
    HostCapabilities {
        app_version: [7, 1, 431, 0],
        feature_flags: 0,
        ..sunshine()
    }
}

fn queue(caps: &HostCapabilities) -> InputQueue {
    let mut q = InputQueue::new(caps);
    let mut out = Vec::new();
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(decode(&out[0].data).unwrap(), Input::Haptics(true));
    q
}

fn take(q: &mut InputQueue, now: Instant) -> Vec<Input> {
    let mut out = Vec::new();
    q.poll(now, false, &mut out);
    out.iter().map(|p| decode(&p.data).unwrap()).collect()
}

#[test]
fn relative_motion_sums_and_splits() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    q.send_mouse_move(30_000, 1).unwrap();
    q.send_mouse_move(30_000, -1).unwrap();
    q.send_mouse_move(0, 0).unwrap();
    assert_eq!(q.len(), 1);
    assert_eq!(
        take(&mut q, t0),
        [
            Input::Relative { x: 32767, y: 0 },
            Input::Relative { x: 27233, y: 0 }
        ]
    );
    // Within the batching interval the next motion waits and keeps gathering.
    q.send_mouse_move(5, 5).unwrap();
    let mut out = Vec::new();
    assert_eq!(
        q.poll(t0, false, &mut out),
        Some(t0 + MOTION_BATCHING_INTERVAL)
    );
    assert!(out.is_empty());
    q.send_mouse_move(1, 1).unwrap();
    assert_eq!(
        take(&mut q, t0 + MOTION_BATCHING_INTERVAL),
        [Input::Relative { x: 6, y: 6 }]
    );
}

#[test]
fn unbatched_motion_does_not_wait() {
    let mut q = queue(&sunshine());
    q.set_unbatched(true);
    let t0 = Instant::now();
    q.send_mouse_move(5, 5).unwrap();
    assert_eq!(take(&mut q, t0), [Input::Relative { x: 5, y: 5 }]);
    // The same instant: batched input would wait the interval, unbatched sends now.
    q.send_mouse_move(1, 1).unwrap();
    let mut out = Vec::new();
    assert_eq!(q.poll(t0, false, &mut out), None);
    assert_eq!(out.len(), 1);
}

/// With the fast-mouse floor, unbatched relative motion from an 8 kHz mouse is merged up to
/// the floor, and a 1 kHz report that comes early by jitter still leaves at once.
#[test]
fn a_relative_motion_floor_merges_a_fast_mouse_but_never_delays_a_slow_one() {
    let mut q = queue(&sunshine());
    q.set_unbatched(true);
    q.set_relative_motion_floor(FAST_MOUSE_FLOOR);
    let t0 = Instant::now();
    q.send_mouse_move(2, 0).unwrap();
    assert_eq!(take(&mut q, t0), [Input::Relative { x: 2, y: 0 }]);
    // 8 kHz: reports every 125 us wait for the floor and leave as one packet.
    let step = Duration::from_micros(125);
    for i in 1..4 {
        q.send_mouse_move(1, 0).unwrap();
        let mut out = Vec::new();
        assert_eq!(q.poll(t0 + step * i, false, &mut out), Some(t0 + FAST_MOUSE_FLOOR));
        assert!(out.is_empty());
    }
    let sent = t0 + FAST_MOUSE_FLOOR;
    assert_eq!(take(&mut q, sent), [Input::Relative { x: 3, y: 0 }]);
    // 1 kHz with jitter: a report 0.6 ms after the last packet, then one 0.95 ms after that.
    q.send_mouse_move(1, 0).unwrap();
    let early = sent + Duration::from_micros(600);
    assert_eq!(take(&mut q, early), [Input::Relative { x: 1, y: 0 }]);
    q.send_mouse_move(1, 0).unwrap();
    assert_eq!(take(&mut q, early + Duration::from_micros(950)), [Input::Relative { x: 1, y: 0 }]);
    // Absolute positions keep the unbatched pace.
    q.send_mouse_position(10, 10, 100, 100).unwrap();
    assert_eq!(take(&mut q, early + Duration::from_micros(950)).len(), 1);
}

#[test]
fn batched_motion_still_waits_by_default() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    q.send_mouse_move(5, 5).unwrap();
    assert_eq!(take(&mut q, t0).len(), 1);
    q.send_mouse_move(1, 1).unwrap();
    let mut out = Vec::new();
    assert_eq!(
        q.poll(t0, false, &mut out),
        Some(t0 + MOTION_BATCHING_INTERVAL)
    );
    assert!(out.is_empty());
}

#[test]
fn a_disabled_queue_sends_nothing() {
    let mut q = InputQueue::new(&sunshine());
    assert_ne!(q.len(), 0, "the haptics enable is queued");
    q.disable();
    assert_eq!(q.len(), 0);
    assert!(q.send_mouse_move(1, 1).is_err());
    assert!(q.send_keyboard(0x41, true, 0, 0).is_err());
    let mut out = Vec::new();
    q.poll(Instant::now(), false, &mut out);
    assert!(out.is_empty());
}

/// While ENet waits for the PC, moves gather behind the click they follow, never in front of it:
/// the press and the release land where the pointer was.
#[test]
fn a_waiting_click_keeps_the_position_it_was_made_at() {
    let at = |x, y| Input::Absolute {
        x,
        y,
        width: 1919,
        height: 1079,
    };
    let left = |down| Input::MouseButton { button: 1, down };
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    q.send_mouse_position(10, 20, 1920, 1080).unwrap();
    q.send_mouse_position(100, 50, 1920, 1080).unwrap();
    q.send_mouse_button(1, true).unwrap();
    q.send_mouse_position(200, 55, 1920, 1080).unwrap();
    q.send_mouse_position(300, 60, 1920, 1080).unwrap();
    q.send_mouse_button(1, false).unwrap();
    q.send_mouse_position(500, 70, 1920, 1080).unwrap();
    assert_eq!(
        take(&mut q, t0 + MOTION_BATCHING_INTERVAL),
        [at(100, 50), left(true), at(300, 60), left(false)],
        "the last move still gathers"
    );
    q.send_mouse_position(600, 80, 1920, 1080).unwrap();
    assert_eq!(
        take(&mut q, t0 + MOTION_BATCHING_INTERVAL * 2),
        [at(600, 80)]
    );
}

#[test]
fn absolute_motion_sends_the_latest_position() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    q.send_mouse_position(10, 10, 1920, 1080).unwrap();
    q.send_mouse_position(20, 30, 1920, 1080).unwrap();
    assert_eq!(
        take(&mut q, t0),
        [Input::Absolute {
            x: 20,
            y: 30,
            width: 1919,
            height: 1079
        }]
    );
    q.send_mouse_move_as_position(5, -40, 1920, 1080).unwrap();
    let later = t0 + MOTION_BATCHING_INTERVAL;
    assert_eq!(
        take(&mut q, later),
        [Input::Absolute {
            x: 25,
            y: 0,
            width: 1919,
            height: 1079
        }]
    );
}

#[test]
fn gfe_rules() {
    let mut q = queue(&gfe());
    let t0 = Instant::now();
    q.send_controller(
        6,
        0xFF,
        button::MISC | button::PADDLE1,
        0,
        0,
        (0, 0),
        (0, 0),
    )
    .unwrap();
    q.send_keyboard(0xA1, true, super::super::packets::modifier::SHIFT | 0x10, 7)
        .unwrap();
    q.send_keyboard(0x5B, true, super::super::packets::modifier::META, 0)
        .unwrap();
    assert_eq!(q.send_high_res_hscroll(10), Err(InputError::Unsupported));
    assert_eq!(
        q.send_touch(1, 1, 0., 0., 0., 0., 0., 0),
        Err(InputError::Unsupported)
    );
    assert_eq!(
        q.send_controller_battery(0, 1, 1),
        Err(InputError::Unsupported)
    );
    q.send_high_res_scroll(60).unwrap();
    q.send_high_res_scroll(90).unwrap();
    q.send_high_res_scroll(-10).unwrap();
    let sent = take(&mut q, t0);
    assert_eq!(
        sent[0],
        Input::Controller {
            id: 2,
            active: 0xF,
            buttons: button::SPECIAL,
            left_trigger: 0,
            right_trigger: 0,
            sticks: [0; 4]
        }
    );
    assert_eq!(
        sent[1],
        Input::Keyboard {
            key: 0xA1,
            modifiers: 0,
            flags: 0,
            down: true
        }
    );
    assert_eq!(
        sent[2],
        Input::Keyboard {
            key: 0x5B,
            modifiers: 0,
            flags: 0,
            down: true
        }
    );
    assert_eq!(
        sent[3],
        Input::Scroll {
            amount: 120,
            horizontal: false
        }
    );
    assert_eq!(sent.len(), 4);
}

#[test]
fn text_waits_then_goes_one_code_point_per_packet() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    q.send_keyboard(0x41, true, 0, 0).unwrap();
    q.send_text("aé€😀").unwrap();
    let mut out = Vec::new();
    assert_eq!(q.poll(t0, false, &mut out), Some(t0 + TEXT_SETTLE));
    assert_eq!(out.len(), 1);
    let sent = take(&mut q, t0 + TEXT_SETTLE);
    assert_eq!(
        sent,
        ["a", "é", "€", "😀"]
            .map(|s| Input::Text(s.into()))
            .to_vec()
    );
    assert_eq!(code_points(&[b'a', 0xFF, b'b']), vec![&b"a"[..]]);
}

#[test]
fn text_leaves_on_the_keyboard_channel_and_is_numbered_with_keys() {
    let caps = HostCapabilities {
        control_messages: vec![rubylight_protocol::input_repeat::INPUT_REPEAT_MESSAGE_TYPE],
        direct_input: true,
        ..sunshine()
    };
    let mut q = queue(&caps);
    let t0 = Instant::now();
    q.send_text("a").unwrap();
    let mut out = Vec::new();
    assert_eq!(q.poll(t0, false, &mut out), Some(t0 + TEXT_SETTLE));
    q.poll(t0 + TEXT_SETTLE, false, &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].channel, channel::KEYBOARD);
    assert!(out[0].numbered);
}

#[test]
fn silent_host_input_is_held_then_replaced_by_the_current_state() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    let mut out = Vec::new();
    q.send_keyboard(0x41, true, 0, 0).unwrap();
    q.send_keyboard(0x42, true, 0, 0).unwrap();
    q.send_keyboard(0x41, false, 0, 0).unwrap();
    q.send_mouse_button(1, true).unwrap();
    q.send_mouse_move(10, 10).unwrap();
    q.send_touch(touch_event::DOWN, 1, 0.5, 0.5, 1., 0., 0., 0)
        .unwrap();
    q.send_controller(0, 1, button::A, 0, 0, (5, 5), (0, 0))
        .unwrap();
    q.send_text("x").unwrap();
    q.poll(t0, true, &mut out);
    assert!(out.is_empty());
    assert!(q.is_holding());
    assert!(q.held_count() >= 7);

    q.poll(t0, false, &mut out);
    let sent: Vec<Input> = out.iter().map(|p| decode(&p.data).unwrap()).collect();
    assert_eq!(
        sent,
        [
            Input::Keyboard {
                key: 0x41,
                modifiers: 0,
                flags: 0,
                down: false
            },
            Input::Keyboard {
                key: 0x42,
                modifiers: 0,
                flags: 0,
                down: true
            },
            Input::MouseButton {
                button: 1,
                down: true
            },
            Input::Controller {
                id: 0,
                active: 1,
                buttons: button::A,
                left_trigger: 0,
                right_trigger: 0,
                sticks: [5, 5, 0, 0]
            },
            Input::Touch {
                event: 7,
                id: 1,
                x: 0.5,
                y: 0.5,
                pressure: 1.,
                major: 0.,
                minor: 0.,
                rotation: 0
            },
        ]
    );
    assert_eq!(out.last().unwrap().delivery, Delivery::Reliable);
    assert!(!q.is_holding());
}

#[test]
fn a_release_is_never_dropped_for_a_full_queue() {
    let mut q = queue(&sunshine());
    for _ in 0..MAX_QUEUED {
        q.send_touch(touch_event::MOVE, 1, 0.5, 0.5, 1., 0., 0., 0).unwrap();
    }
    q.send_mouse_button(1, true).expect("a move gives way to a press");
    let mut out = Vec::new();
    q.drain(Instant::now(), false, &mut out);
    assert_eq!(out.len(), MAX_QUEUED, "the queue stays bounded");
    assert_eq!(decode(&out.last().unwrap().data).unwrap(), Input::MouseButton { button: 1, down: true });
}

#[test]
fn stopped_and_full_queues_refuse_input() {
    let mut q = queue(&sunshine());
    for i in 0..MAX_QUEUED {
        q.send_mouse_button(1, i % 2 == 0).unwrap();
    }
    assert_eq!(q.send_mouse_button(1, true), Err(InputError::QueueFull));
    let mut out = Vec::new();
    q.drain(Instant::now(), false, &mut out);
    assert_eq!(out.len(), MAX_QUEUED);
    q.stop();
    assert_eq!(q.send_keyboard(1, true, 0, 0), Err(InputError::Stopped));
}

// A trackpad sends a fraction of a notch per event: the fraction is carried to the next turn,
// not truncated away, so a slow scroll still reaches the PC.
#[test]
fn a_wheel_turn_smaller_than_a_unit_is_carried_to_the_next() {
    let mut q = queue(&gfe());
    for _ in 0..999 {
        q.send_wheel_turn(0.0, 0.001).unwrap();
    }
    let mut out = Vec::new();
    q.poll(Instant::now(), false, &mut out);
    assert!(out.is_empty(), "999 turns of 1/1000 notch are 119.88 of the 120 in a click");
    q.send_wheel_turn(0.0, 0.001).unwrap();
    out.clear();
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(decode(&out[0].data).unwrap(), Input::Scroll { amount: 120, horizontal: false });
}

// On a host that takes whole clicks only, the accumulator owns the clicks of a turn whose send
// failed: the next turn must not send them a second time.
#[test]
fn a_failed_wheel_send_does_not_scroll_twice_on_the_next_turn() {
    let mut q = queue(&gfe());
    for i in 0..MAX_QUEUED {
        q.send_mouse_button(1, i % 2 == 0).unwrap();
    }
    assert_eq!(q.send_wheel_turn(0.0, 1.5), Err(InputError::QueueFull));
    let mut out = Vec::new();
    q.drain(Instant::now(), false, &mut out);
    out.clear();
    q.send_wheel_turn(0.0, 0.5).unwrap();
    q.drain(Instant::now(), false, &mut out);
    let sent: i32 = out
        .iter()
        .map(|p| match decode(&p.data).unwrap() {
            Input::Scroll { amount, .. } => i32::from(amount),
            other => panic!("unexpected {other:?}"),
        })
        .sum();
    assert_eq!(sent, 240, "two notches were turned, two clicks go out");
}

#[test]
fn a_failed_mouse_move_does_not_leak_delta_into_the_next_move() {
    let mut q = queue(&gfe());
    for i in 0..MAX_QUEUED {
        q.send_mouse_button(1, i % 2 == 0).unwrap();
    }
    assert_eq!(q.send_mouse_move(15, -9), Err(InputError::QueueFull));
    let mut out = Vec::new();
    q.drain(Instant::now(), false, &mut out);
    out.clear();
    q.send_mouse_move(3, 4).unwrap();
    q.drain(Instant::now(), false, &mut out);
    assert_eq!(out.len(), 1);
    assert_eq!(
        decode(&out[0].data).unwrap(),
        Input::Relative { x: 3, y: 4 }
    );
}

// The vertical axis goes first: a host that refuses horizontal scroll (GFE) must not cost the
// turn's scroll.
#[test]
fn a_wheel_turn_sends_the_vertical_axis_when_the_horizontal_one_is_refused() {
    let mut q = queue(&gfe());
    assert_eq!(q.send_wheel_turn(1.0, 1.0), Err(InputError::Unsupported), "GFE takes no horizontal scroll");
    let mut out = Vec::new();
    q.poll(Instant::now(), false, &mut out);
    assert_eq!(out.len(), 1, "the vertical click went out");
    assert_eq!(decode(&out[0].data).unwrap(), Input::Scroll { amount: 120, horizontal: false });
}

// A full queue keeps a small reserve for releases: a burst of presses cannot take the room a
// key or button going up needs.
#[test]
fn a_release_fits_the_reserve_above_a_full_queue() {
    let mut q = queue(&sunshine());
    for i in 0..MAX_QUEUED {
        q.send_mouse_button(1, i % 2 == 0).unwrap();
    }
    assert_eq!(q.send_keyboard(0x41, true, 0, 0), Err(InputError::QueueFull), "a press does not take the reserve");
    q.send_keyboard(0x41, false, 0, 0).expect("a release fits its reserve");
    let mut out = Vec::new();
    q.drain(Instant::now(), false, &mut out);
    assert_eq!(out.len(), MAX_QUEUED + 1, "one release above the bound");
    assert!(matches!(decode(&out.last().unwrap().data).unwrap(), Input::Keyboard { key: 0x41, down: false, .. }));
}

#[test]
fn discrete_events_flush_preceding_batched_motion_without_waiting() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();

    // Prime last_mouse and last_pen so the batch interval would normally apply.
    q.send_mouse_move(1, 0).unwrap();
    q.send_pen(touch_event::MOVE, 1, 0, 0.1, 0.5, 0.5, 0., 0., 0, 0, pen::ROLL_UNKNOWN)
        .unwrap();
    assert_eq!(take(&mut q, t0).len(), 2);

    // Relative mouse move followed by a click flushes both immediately in order.
    q.send_mouse_move(4, 5).unwrap();
    q.send_mouse_button(1, true).unwrap();
    let mut out = Vec::new();
    assert_eq!(q.poll(t0, false, &mut out), None);
    let sent: Vec<Input> = out.iter().map(|p| decode(&p.data).unwrap()).collect();
    assert_eq!(
        sent,
        [
            Input::Relative { x: 4, y: 5 },
            Input::MouseButton {
                button: 1,
                down: true
            }
        ]
    );

    // Absolute mouse position followed by a click flushes both immediately.
    q.send_mouse_position(10, 20, 100, 100).unwrap();
    q.send_mouse_button(1, false).unwrap();
    out.clear();
    assert_eq!(q.poll(t0, false, &mut out), None);
    assert_eq!(out.len(), 2);

    // Pen move followed by a pen button change flushes the move immediately.
    q.send_pen(touch_event::MOVE, 1, 0, 0.2, 0.5, 0.5, 0., 0., 0, 0, pen::ROLL_UNKNOWN)
        .unwrap();
    q.send_pen(touch_event::UP, 1, 0, 0.2, 0.5, 0.5, 0., 0., 0, 0, pen::ROLL_UNKNOWN)
        .unwrap();
    out.clear();
    assert_eq!(q.poll(t0, false, &mut out), None);
    assert_eq!(out.len(), 2);
}

#[test]
fn pending_text_does_not_block_unrelated_channels_while_preserving_keyboard_order() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    q.send_text("hi").unwrap();
    q.send_controller(0, 1, button::A, 0, 0, (0, 0), (0, 0)).unwrap();
    q.send_mouse_button(1, true).unwrap();
    q.send_keyboard(0x41, true, 0, 0).unwrap();
    q.send_mouse_button(1, false).unwrap();

    // Unrelated controller input bypasses waiting text; mouse clicks and keyboard events
    // wait behind settling text so a click cannot overtake typed characters and change focus.
    let mut out = Vec::new();
    assert_eq!(q.poll(t0, false, &mut out), Some(t0 + TEXT_SETTLE));
    let first: Vec<Input> = out.iter().map(|p| decode(&p.data).unwrap()).collect();
    assert!(matches!(
        first.as_slice(),
        [Input::Controller { buttons: button::A, .. }]
    ), "{first:?}");

    let rest = take(&mut q, t0 + TEXT_SETTLE);
    assert_eq!(
        rest,
        [
            Input::Text("h".into()),
            Input::Text("i".into()),
            Input::MouseButton {
                button: 1,
                down: true,
            },
            Input::Keyboard {
                key: 0x41,
                modifiers: 0,
                flags: 0,
                down: true
            },
            Input::MouseButton {
                button: 1,
                down: false
            }
        ]
    );
}

#[test]
fn consecutive_text_streams_without_rewaiting_settle() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    q.send_text("a").unwrap();
    let mut out = Vec::new();
    assert_eq!(q.poll(t0, false, &mut out), Some(t0 + TEXT_SETTLE));
    assert_eq!(take(&mut q, t0 + TEXT_SETTLE), [Input::Text("a".into())]);

    // Back-to-back text events within the settle window emit immediately without another settle wait.
    q.send_text("b").unwrap();
    assert_eq!(
        take(&mut q, t0 + TEXT_SETTLE + Duration::from_millis(5)),
        [Input::Text("b".into())]
    );
}

#[test]
fn fast_mouse_floor_is_not_shadowed_by_default_batching() {
    let mut q = queue(&sunshine());
    q.set_relative_motion_floor(FAST_MOUSE_FLOOR);
    let t0 = Instant::now();

    // First report leaves immediately and records last_mouse.
    q.send_mouse_move(2, 0).unwrap();
    assert_eq!(take(&mut q, t0), [Input::Relative { x: 2, y: 0 }]);

    // 4 kHz report at +250 us is batched to the 500 us floor, not 1000 us.
    q.send_mouse_move(3, 0).unwrap();
    let mut out = Vec::new();
    assert_eq!(
        q.poll(t0 + Duration::from_micros(250), false, &mut out),
        Some(t0 + FAST_MOUSE_FLOOR)
    );
    assert!(out.is_empty());
    let sent = t0 + FAST_MOUSE_FLOOR;
    assert_eq!(take(&mut q, sent), [Input::Relative { x: 3, y: 0 }]);

    // 1 kHz report arriving at +750 us leaves immediately without waiting to 1000 us.
    q.send_mouse_move(4, 1).unwrap();
    out.clear();
    assert_eq!(q.poll(sent + Duration::from_micros(750), false, &mut out), None);
    assert_eq!(
        out.iter().map(|p| decode(&p.data).unwrap()).collect::<Vec<_>>(),
        [Input::Relative { x: 4, y: 1 }]
    );

    // AbsoluteMouse and Pen still use the default 1 ms MOTION_BATCHING_INTERVAL.
    let abs_t = sent + Duration::from_micros(750);
    q.send_mouse_position(10, 20, 100, 100).unwrap();
    out.clear();
    assert_eq!(
        q.poll(abs_t + Duration::from_micros(750), false, &mut out),
        Some(abs_t + MOTION_BATCHING_INTERVAL)
    );
    assert!(out.is_empty());
    assert_eq!(take(&mut q, abs_t + MOTION_BATCHING_INTERVAL).len(), 1);

    let pen_t = abs_t + MOTION_BATCHING_INTERVAL;
    q.send_pen(touch_event::MOVE, 1, 0, 0.2, 0.5, 0.5, 0., 0., 0, 0, pen::ROLL_UNKNOWN)
        .unwrap();
    assert_eq!(take(&mut q, pen_t).len(), 1);
    q.send_pen(touch_event::MOVE, 1, 0, 0.3, 0.5, 0.5, 0., 0., 0, 0, pen::ROLL_UNKNOWN)
        .unwrap();
    out.clear();
    assert_eq!(
        q.poll(pen_t + Duration::from_micros(750), false, &mut out),
        Some(pen_t + MOTION_BATCHING_INTERVAL)
    );
    assert!(out.is_empty());
    assert_eq!(take(&mut q, pen_t + MOTION_BATCHING_INTERVAL).len(), 1);
}

#[test]
fn explicit_motion_batching_interval_still_bounds_relative_floor() {
    let mut q = queue(&sunshine());
    q.set_relative_motion_floor(FAST_MOUSE_FLOOR);
    q.set_motion_batching_interval(Duration::from_millis(2));
    let t0 = Instant::now();
    q.send_mouse_move(1, 0).unwrap();
    assert_eq!(take(&mut q, t0).len(), 1);

    // Explicit 2 ms override holds relative mouse past 750 us up to 2 ms.
    q.send_mouse_move(2, 0).unwrap();
    let mut out = Vec::new();
    assert_eq!(
        q.poll(t0 + Duration::from_micros(750), false, &mut out),
        Some(t0 + Duration::from_millis(2))
    );
    assert!(out.is_empty());
    assert_eq!(take(&mut q, t0 + Duration::from_millis(2)).len(), 1);

    // An explicit interval shorter than relative_floor still honors relative_floor.
    let t1 = t0 + Duration::from_millis(2);
    q.set_motion_batching_interval(Duration::from_micros(200));
    q.send_mouse_move(3, 0).unwrap();
    out.clear();
    assert_eq!(
        q.poll(t1 + Duration::from_micros(250), false, &mut out),
        Some(t1 + FAST_MOUSE_FLOOR)
    );
    assert!(out.is_empty());
    assert_eq!(take(&mut q, t1 + FAST_MOUSE_FLOOR).len(), 1);
}

/// nightjar#346: a report names the kind and the time of input that left late, and nothing of what
/// was pressed.
#[test]
fn late_input_is_told_with_its_kind_and_cause_but_not_its_key() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    q.send_keyboard(0x41, true, 0, 0).unwrap();
    let mut out = InputBatch::default();
    let ms = Duration::from_millis;
    assert!(q.poll_batch_with_window(t0 + ms(20), false, true, &mut out).1, "the window is full");
    assert_eq!(q.watch_line(t0 + ms(20), false), None, "nothing is late yet");
    q.poll_batch_with_window(t0 + ms(150), false, false, &mut out);
    let line = q.watch_line(t0 + ms(350), false).expect("late input is told");
    assert!(line.starts_with("Input: 1 late, 0 missed; last late: key, 1"), "{line}");
    assert!(line.contains("behind input the PC had not confirmed, 0.2 s ago"), "{line}");
    assert!(!line.contains("65") && !line.contains("41"), "{line}");

    // The next one is counted at once and told once the lines are apart, or as the stream ends.
    q.note_arrival(InputKind::Controller, ms(80));
    assert_eq!(q.watch_line(t0 + ms(500), false), None);
    let line = q.watch_line(t0 + ms(500), true).expect("the end does not wait");
    assert!(line.contains("last late: controller, 80 ms before it reached"), "{line}");
    assert_eq!(q.watch_line(t0 + ms(60_000), true), None, "told once");
}

#[test]
fn missed_input_is_told_with_why_it_never_reached_the_pc() {
    let mut q = queue(&sunshine());
    for i in 0..MAX_QUEUED {
        q.send_mouse_button(1, i % 2 == 0).unwrap();
    }
    assert!(q.send_keyboard(0x41, true, 0, 0).is_err());
    let line = q.watch_line(Instant::now(), false).expect("missed input is told");
    assert!(line.contains("1 missed; last missed: key, the send queue was full"), "{line}");

    let mut q = queue(&sunshine());
    q.send_mouse_button(1, true).unwrap();
    q.poll(Instant::now(), true, &mut Vec::new());
    let line = q.watch_line(Instant::now(), false).expect("input for a silent PC is told");
    assert!(line.contains("last missed: mouse button, the PC did not answer"), "{line}");
}

/// Input in time leaves no line, and neither does a controller that waited for the connection.
#[test]
fn input_in_time_leaves_no_line() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    q.send_controller_arrival(0, 1, 1, 0, 0).unwrap();
    q.poll(t0 + Duration::from_secs(3), false, &mut Vec::new());
    q.send_mouse_move(3, 4).unwrap();
    q.poll(Instant::now(), false, &mut Vec::new());
    assert_eq!(q.watch_line(t0 + Duration::from_secs(4), true), None);
}

/// A controller that arrives before the connection is no late input, but what the player does with
/// it meanwhile is, from that moment on.
#[test]
fn only_what_the_player_did_with_a_waiting_controller_is_late() {
    let ms = Duration::from_millis;
    let line_after = |act: &dyn Fn(&mut InputQueue), contact_lost: bool| {
        let mut q = queue(&sunshine());
        q.send_controller_arrival(0, 1, 1, 0, 0).unwrap();
        std::thread::sleep(ms(300));
        act(&mut q);
        let acted = Instant::now();
        q.poll(acted + ms(100), contact_lost, &mut Vec::new());
        q.watch_line(acted + ms(100), true)
    };
    let stick = |q: &mut InputQueue, x: i16| q.send_controller(0, 1, 0, 0, 0, (x, 0), (0, 0)).unwrap();

    // Another neutral state, as a second controller's arrival brings one, or the PC silent.
    let neutral = line_after(&|q| q.send_controller(0, 3, 0, 0, 0, (0, 0), (0, 0)).unwrap(), false);
    assert_eq!(neutral, None);
    assert_eq!(line_after(&|_| {}, true), None, "nothing the player did was missed");

    // Merged into the arrival's state: late since the stick moved, not since the controller came.
    let moved = line_after(&|q| stick(q, 9000), false).expect("a moved stick is late");
    assert!(moved.starts_with("Input: 1 late, 0 missed; last late: controller, 1"), "{moved}");
    let tapped = line_after(
        &|q| {
            stick(q, 9000);
            stick(q, 0);
        },
        false,
    )
    .expect("a stick that is back in the middle was moved all the same");
    assert!(tapped.starts_with("Input: 1 late, 0 missed; last late: controller, 1"), "{tapped}");

    // Letting go counts after the pressed state has left, also behind a touch.
    let mut q = queue(&sunshine());
    q.send_controller(0, 1, button::A, 0, 0, (0, 0), (0, 0)).unwrap();
    q.poll(Instant::now(), false, &mut Vec::new());
    q.send_controller_touch(0, touch_event::DOWN, 0, 1, 0.5, 0.5, 1.0).unwrap();
    q.poll(Instant::now(), false, &mut Vec::new());
    q.send_controller(0, 1, 0, 0, 0, (0, 0), (0, 0)).unwrap();
    q.poll(Instant::now() + ms(100), false, &mut Vec::new());
    let line = q.watch_line(Instant::now() + ms(100), true).expect("the release is late");
    assert!(line.starts_with("Input: 1 late"), "{line}");
}

/// A keyboard for the PC's text field may not open while somebody plays (`playing`), and it does
/// for a controller that works the mouse: the PC has that one at rest, and gets its clicks.
#[test]
fn a_controller_in_use_plays_until_the_player_clicks() {
    for caps in [sunshine(), gfe()] {
        let mut q = queue(&caps);
        let later = Instant::now() + Duration::from_secs(60);
        assert!(!q.playing(Instant::now()));
        q.send_controller(0, 1, 0, 0, 0, (0, 0), (0, 0)).unwrap();
        assert!(!q.playing(Instant::now()), "connected, and at rest");
        q.send_controller(0, 1, 0, 0, 255, (0, 0), (0, 0)).unwrap();
        q.send_mouse_button(1, true).unwrap();
        assert!(q.playing(later), "a held trigger");
        q.send_controller(0, 1, 0, 0, 0, (0, 0), (0, 0)).unwrap();
        assert!(q.playing(Instant::now()) && !q.playing(later));
        q.send_mouse_move(3, 0).unwrap();
        q.send_mouse_button(1, false).unwrap();
        assert!(q.playing(Instant::now()), "only a press tells");
        q.send_mouse_button(1, true).unwrap();
        assert!(!q.playing(Instant::now()));
    }
}

#[test]
fn keypad_enter_goes_out_as_an_extended_enter_both_ways() {
    let mut q = queue(&sunshine());
    q.send_keyboard(0x8000 | crate::input::packets::KEYPAD_ENTER, true, 0x01, 0)
        .unwrap();
    q.send_keyboard(0x8000 | crate::input::packets::KEYPAD_ENTER, false, 0, 0)
        .unwrap();
    let key = |modifiers, down| Input::Keyboard {
        key: 0x0D,
        modifiers,
        flags: 0,
        down,
    };
    let mut out = Vec::new();
    q.poll(Instant::now(), false, &mut out);
    let decoded: Vec<_> = out
        .iter()
        .map(|packet| {
            // The decoder keeps just the virtual key, so check the full wire value here.
            assert_eq!(&packet.data[9..11], &0x800Du16.to_le_bytes());
            decode(&packet.data).unwrap()
        })
        .collect();
    assert_eq!(decoded, [key(0x11, true), key(0x10, false)]);
}

#[test]
fn another_encoder_gets_batched_events_and_ordered_releases() {
    struct Local;
    impl InputTransport for Local {
        fn has_direct(&self) -> bool {
            false
        }
        fn repeats(&self) -> bool {
            false
        }
        fn try_direct(&mut self, _: &InputEvent, _: bool) -> bool {
            false
        }
    }

    #[derive(Default)]
    struct Events(Vec<InputEvent>);
    impl InputEncoder<Local> for Events {
        fn encode(&mut self, _: &mut Local, event: &InputEvent, _: Delivery) {
            self.0.push(event.clone());
        }
    }

    let mut queue = Queue::with_transport(Local, 0, true, false);
    queue.send_mouse_move(3, -1).unwrap();
    queue.send_mouse_move(2, 4).unwrap();
    queue.send_mouse_button(1, true).unwrap();
    queue.send_mouse_button(1, false).unwrap();
    let mut events = Events::default();
    queue.poll_into(Instant::now(), false, true, false, &mut events);
    assert_eq!(
        events.0,
        [
            InputEvent::MouseMove { dx: 5, dy: 3 },
            InputEvent::MouseButton {
                button: 1,
                down: true
            },
            InputEvent::MouseButton {
                button: 1,
                down: false
            },
        ]
    );
}
