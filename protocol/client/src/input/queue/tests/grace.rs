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
