//! Platform-neutral coverage of the SDL trackpad event contract.

use super::*;

fn finger(kind: SDL_EventType, touch: u64, id: u64, dx: f32, dy: f32) -> SDL_TouchFingerEvent {
    SDL_TouchFingerEvent {
        r#type: kind,
        touchID: SDL_TouchID(touch),
        fingerID: SDL_FingerID(id),
        dx,
        dy,
        ..Default::default()
    }
}

#[test]
fn contact_requires_a_down_and_keeps_fractional_unclamped_motion() {
    let mut contact = Contact::default();
    let motion = finger(SDL_EVENT_FINGER_MOTION, 2, 11, 0.000_125, -1.5);
    assert_eq!(contact.handle(motion), None);
    assert_eq!(
        contact.handle(finger(SDL_EVENT_FINGER_DOWN, 2, 11, 0.0, 0.0)),
        None
    );
    assert_eq!(
        contact.handle(motion),
        Some(RemoteEvent::Move {
            dx: motion.dx * 1280.0,
            dy: -1080.0
        })
    );
    assert_eq!(
        contact.handle(finger(SDL_EVENT_FINGER_UP, 2, 11, 4.0, 4.0)),
        None
    );
    assert_eq!(contact.handle(motion), None);
}

#[test]
fn contact_ignores_secondary_fingers_and_devices_and_clears_on_cancel() {
    let mut contact = Contact::default();
    for (touch, id) in [(2, 11), (2, 12), (3, 11)] {
        contact.handle(finger(SDL_EVENT_FINGER_DOWN, touch, id, 0.0, 0.0));
    }
    for kind in [SDL_EVENT_FINGER_MOTION, SDL_EVENT_FINGER_CANCELED] {
        assert_eq!(contact.handle(finger(kind, 2, 12, 0.25, 0.5)), None);
        assert_eq!(contact.handle(finger(kind, 3, 11, 0.25, 0.5)), None);
    }
    assert_eq!(
        contact.handle(finger(SDL_EVENT_FINGER_MOTION, 2, 11, 0.25, 0.5)),
        Some(RemoteEvent::Move {
            dx: 320.0,
            dy: 360.0
        })
    );
    assert_eq!(
        contact.handle(finger(SDL_EVENT_FINGER_CANCELED, 2, 11, 1.0, 1.0)),
        None
    );
    assert_eq!(
        contact.handle(finger(SDL_EVENT_FINGER_MOTION, 2, 11, 1.0, 1.0)),
        None
    );
    assert_eq!(
        contact.handle(finger(SDL_EVENT_FINGER_MOTION, 2, 12, 1.0, 1.0)),
        None
    );
}

fn select(which: SDL_KeyboardID, down: bool, repeat: bool) -> SDL_Event {
    SDL_Event {
        key: SDL_KeyboardEvent {
            r#type: if down {
                SDL_EVENT_KEY_DOWN
            } else {
                SDL_EVENT_KEY_UP
            },
            which,
            scancode: SDL_SCANCODE_RETURN,
            down,
            repeat,
            ..Default::default()
        },
    }
}

#[test]
fn select_and_keyboard_return_overlap_in_both_orders() {
    let remote = SELECT_SOURCE;
    let keyboard = SDL_KeyboardID(7);
    for (first, second) in [(remote, keyboard), (keyboard, remote)] {
        let edges: Vec<_> = [
            select(first, true, false),
            select(second, true, false),
            select(first, false, false),
            select(second, false, false),
        ]
        .iter()
        .filter_map(select_edge)
        .collect();
        assert_eq!(
            edges,
            [
                RemoteEvent::Button { down: true },
                RemoteEvent::Button { down: false }
            ]
        );
    }
}

#[test]
fn select_repeat_and_local_return_are_not_pointer_edges() {
    assert_eq!(select_edge(&select(SELECT_SOURCE, true, true)), None);
    assert_eq!(select_edge(&select(SDL_KeyboardID(0), true, false)), None);
}
