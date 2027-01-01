//! What a player did with controllers while the PC was silent, once it answers again.

use super::*;

fn touch(q: &mut InputQueue, number: u8, event: u8, touchpad: u8, finger: u32) {
    q.send_controller_touch(number, event, touchpad, finger, 0.5, 0.5, 1.0)
        .unwrap();
}

/// The touches among `sent`: controller, event, touchpad and finger.
fn touches(sent: &[Input]) -> Vec<(u8, u8, u8, u32)> {
    sent.iter()
        .filter_map(|input| match input {
            Input::ControllerTouch {
                id,
                event,
                touchpad,
                pointer,
                ..
            } => Some((*id, *event, *touchpad, *pointer)),
            _ => None,
        })
        .collect()
}

/// Fingers put down before the silence and lifted in it: the PC gets each one's end once, and
/// none for the finger that stayed down.
#[test]
fn a_finger_lifted_while_the_pc_was_silent_is_lifted_there_too() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    for (number, touchpad, finger) in [(0, 0, 0), (0, 0, 1), (0, 1, 0), (1, 0, 0)] {
        touch(&mut q, number, touch_event::DOWN, touchpad, finger);
    }
    assert_eq!(take(&mut q, t0).len(), 4);

    touch(&mut q, 0, touch_event::MOVE, 0, 1);
    for number in [0, 1] {
        touch(&mut q, number, touch_event::UP, 0, 0);
        // Another tap with it changes nothing.
        touch(&mut q, number, touch_event::DOWN, 0, 0);
        touch(&mut q, number, touch_event::UP, 0, 0);
    }
    let mut out = Vec::new();
    q.poll(t0, true, &mut out);
    assert!(out.is_empty());
    q.poll(t0, false, &mut out);
    assert!(out.iter().all(|p| p.delivery == Delivery::Reliable));
    let sent: Vec<Input> = out.iter().map(|p| decode(&p.data).unwrap()).collect();
    assert_eq!(
        touches(&sent),
        [(0, touch_event::UP, 0, 0), (1, touch_event::UP, 0, 0)]
    );
    assert!(take(&mut q, t0).is_empty(), "once");
}

/// A cancel for all fingers of a controller stands for each of them, and stays whatever follows.
#[test]
fn a_cancel_for_all_fingers_is_not_replaced_by_one_fingers_end() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    touch(&mut q, 0, touch_event::UP, 0, 1);
    touch(&mut q, 1, touch_event::UP, 0, 1);
    touch(&mut q, 0, touch_event::CANCEL_ALL, 0, 0);
    touch(&mut q, 0, touch_event::UP, 0, 0);
    q.poll(t0, true, &mut Vec::new());
    assert_eq!(
        touches(&take(&mut q, t0)),
        [
            (1, touch_event::UP, 0, 1),
            (0, touch_event::CANCEL_ALL, 0, 0),
            (0, touch_event::UP, 0, 0)
        ]
    );
}

/// The masks among `sent`, each with the controller it came with.
fn masks(sent: &[Input]) -> Vec<(u16, u16)> {
    sent.iter()
        .filter_map(|input| match input {
            Input::Controller { id, active, .. } => Some((*id, *active)),
            _ => None,
        })
        .collect()
}

/// The PC unplugs every controller a mask leaves out: a state from before the other one joined
/// must not unplug it.
#[test]
fn a_controller_that_joined_while_the_pc_was_silent_stays_connected() {
    let mut q = queue(&sunshine());
    let t0 = Instant::now();
    q.send_controller(1, 0b10, button::A, 0, 0, (0, 0), (0, 0))
        .unwrap();
    q.send_controller_arrival(0, 0b11, 1, 0xFFFF, 0).unwrap();
    q.poll(t0, true, &mut Vec::new());
    let sent = take(&mut q, t0);
    assert!(matches!(sent[0], Input::Arrival { id: 0, .. }), "{sent:?}");
    assert_eq!(masks(&sent), [(0, 0b11), (1, 0b11)]);
    assert!(
        matches!(
            sent[2],
            Input::Controller {
                buttons: button::A,
                ..
            }
        ),
        "{sent:?}"
    );
}

/// Of a controller that came and went in the silence only its goodbye is left, as the PC may
/// still have it from before. What is about to arrive keeps its identity.
#[test]
fn a_controller_that_left_while_the_pc_was_silent_is_not_announced() {
    let mut q = queue(&sunshine());
    q.set_controller_identity(true);
    let t0 = Instant::now();
    q.send_controller_identity(1, 0x057E, 0x2069).unwrap();
    q.send_controller_arrival(1, 0b11, 3, 0xFFFF, 0).unwrap();
    q.send_controller_battery(1, 1, 50).unwrap();
    q.send_controller_motion(1, 1, 1., 2., 3.).unwrap();
    touch(&mut q, 1, touch_event::UP, 0, 0);
    q.send_controller_identity(2, 0x057E, 0x2069).unwrap();
    q.send_controller(1, 0b01, 0, 0, 0, (0, 0), (0, 0)).unwrap();
    q.send_controller(0, 0b01, button::A, 0, 0, (0, 0), (0, 0))
        .unwrap();
    q.poll(t0, true, &mut Vec::new());
    let mut out = Vec::new();
    q.poll(t0, false, &mut out);
    assert_eq!(out.len(), 3, "{out:?}");
    // Byte 8 of an identity is the controller's number.
    let identity = rubylight_protocol::controller_identity::CONTROLLER_IDENTITY_MAGIC;
    assert_eq!(out[0].data[4..8], identity.to_le_bytes());
    assert_eq!(out[0].data[8], 2);
    let states = [&out[1], &out[2]].map(|packet| decode(&packet.data).unwrap());
    assert_eq!(masks(&states), [(0, 0b01), (1, 0b01)]);
}

/// Controllers that leave in the silence each say so themselves, in whatever order they went.
#[test]
fn every_controller_that_left_while_the_pc_was_silent_says_goodbye() {
    for order in [[0u16, 1], [1, 0]] {
        let mut q = queue(&sunshine());
        let t0 = Instant::now();
        q.send_controller_arrival(0, 0b01, 1, 0xFFFF, 0).unwrap();
        q.send_controller_arrival(1, 0b11, 1, 0xFFFF, 0).unwrap();
        take(&mut q, t0);
        q.send_controller(0, 0b11, button::A, 0, 0, (900, 0), (0, 0))
            .unwrap();
        q.poll(t0, true, &mut Vec::new());
        let mut mask = 0b11;
        for number in order {
            mask &= !(1 << number);
            q.send_controller(number, mask, 0, 0, 0, (0, 0), (0, 0))
                .unwrap();
            q.poll(t0, true, &mut Vec::new());
        }
        let sent = take(&mut q, t0);
        assert_eq!(masks(&sent), [(0, 0), (1, 0)], "{sent:?}");
        assert!(sent.iter().all(|state| matches!(
            state,
            Input::Controller {
                buttons: 0,
                sticks: [0, 0, 0, 0],
                ..
            }
        )));
    }
}

#[test]
fn fresh_finger_numbers_during_a_long_gap_keep_a_bounded_replay() {
    let mut q = queue(&sunshine());
    let now = Instant::now();
    touch(&mut q, 1, touch_event::UP, 0, 7);
    for finger in 0..1000 {
        touch(&mut q, 0, touch_event::UP, 0, finger);
        q.poll(now, true, &mut Vec::new());
    }
    let ends = touches(&take(&mut q, now));
    assert!(ends.len() <= 9);
    assert!(ends.contains(&(0, touch_event::CANCEL_ALL, 0, 0)));
    assert!(ends.contains(&(1, touch_event::UP, 0, 7)));
}
