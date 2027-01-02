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
    assert_eq!(contact.handle(motion), None, "the jump of a landing finger");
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
    contact.handle(finger(SDL_EVENT_FINGER_MOTION, 2, 11, 0.1, 0.1));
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

#[test]
fn a_click_keeps_the_pointer_where_it_is() {
    use std::time::{Duration, Instant};
    let t = Instant::now();
    let ms = Duration::from_millis;
    let button = |down| RemoteEvent::Button { down };
    let moved = |dx, dy| RemoteEvent::Move { dx, dy };

    let mut steady = Steady::default();
    assert!(steady.passes(moved(1.0, 0.0), t).is_some(), "no click");
    assert!(steady.passes(button(true), t).is_some());
    for at in [20, 60, 100] {
        assert!(
            steady.passes(moved(5.0, 20.0), t + ms(at)).is_none(),
            "the press"
        );
    }
    assert!(steady.passes(button(false), t + ms(120)).is_some());
    assert!(
        steady.passes(moved(0.0, -8.0), t + ms(150)).is_none(),
        "it rolls back"
    );
    assert!(
        steady
            .passes(moved(0.0, 2.0), t + ms(120) + LET_GO)
            .is_some()
    );

    // A finger that goes on at once after a click.
    steady.passes(button(false), t);
    assert!(steady.passes(moved(20.0, 0.0), t + ms(10)).is_none());
    assert!(steady.passes(moved(20.0, 0.0), t + ms(20)).is_some());
    assert!(steady.passes(moved(1.0, 0.0), t + ms(30)).is_some());
}

#[test]
fn a_held_button_still_drags() {
    use std::time::{Duration, Instant};
    let t = Instant::now();
    let moved = |dx| RemoteEvent::Move { dx, dy: 0.0 };
    for (early, drags) in [(90.0, false), (130.0, true)] {
        let mut steady = Steady::default();
        steady.passes(RemoteEvent::Button { down: true }, t);
        let at = t + Duration::from_millis(100);
        assert_eq!(steady.passes(moved(early), at).is_some(), drags);
        // What the press itself moved does not count towards a slower drag.
        assert_eq!(steady.passes(moved(20.0), t + CLICK).is_some(), drags);
        assert!(steady.passes(moved(5.0), t + CLICK).is_some());
        assert!(
            steady.passes(moved(0.5), t + CLICK).is_some(),
            "from then on it follows"
        );
    }
    let mut steady = Steady::default();
    steady.passes(RemoteEvent::Button { down: true }, t);
    assert!(steady.passes(RemoteEvent::Lost, t).is_some());
    assert!(
        steady.passes(moved(1.0), t).is_some(),
        "no remote, no button"
    );
}

#[test]
fn a_press_takes_back_what_the_push_moved() {
    use std::time::{Duration, Instant};
    let t = Instant::now();
    let ms = Duration::from_millis;
    let moved = |dx, dy| RemoteEvent::Move { dx, dy };
    let mut steady = Steady::default();
    assert_eq!(steady.back(t), None);
    steady.passes(moved(50.0, 0.0), t);
    steady.passes(moved(1.0, 8.0), t + ms(150));
    steady.passes(moved(0.0, 4.0), t + ms(200));
    // As far as the pointer went, which is less than the finger did.
    let Some(RemoteEvent::Move { dx, dy }) = steady.back(t + ms(210)) else {
        panic!("it was pushed");
    };
    assert!((-0.41..-0.39).contains(&dx) && (-5.1..-4.8).contains(&dy));
    assert_eq!(steady.back(t + ms(400)), None, "the finger lay still");
    // A finger that slides onto something and clicks at once.
    steady.passes(moved(30.0, 0.0), t + ms(205));
    assert_eq!(steady.back(t + ms(210)), None);
    // Pushing rolls it down, further than any other way.
    for (dx, dy, back) in [(0.0, 32.0, true), (0.0, -32.0, false), (-29.0, 6.0, false)] {
        let mut steady = Steady::default();
        steady.passes(moved(dx, dy), t);
        assert_eq!(steady.back(t).is_some(), back, "{dx} {dy}");
        steady.passes(RemoteEvent::Button { down: false }, t);
        assert_eq!(
            steady.passes(moved(dx, -dy), t).is_some(),
            !back,
            "and up again"
        );
    }
    // What a click held back has moved nothing.
    steady.passes(RemoteEvent::Button { down: false }, t + ms(210));
    steady.passes(moved(0.0, 5.0), t + ms(220));
    assert_eq!(steady.back(t + ms(230)), None);
}

#[test]
fn a_slow_finger_aims_and_a_fast_one_goes_all_the_way() {
    let t = Instant::now();
    let went = |each: f32| {
        let mut aim = Aim::default();
        (0..20)
            .map(|i| {
                let event = RemoteEvent::Move { dx: each, dy: 0.0 };
                match aim.at(event, t + Duration::from_millis(16 * i)) {
                    RemoteEvent::Move { dx, .. } => dx,
                    _ => 0.0,
                }
            })
            .collect::<Vec<_>>()
    };
    // Logged: 1.3 to 2.6 a step while aiming, 40 and more in a swipe.
    assert!(went(1.5).iter().all(|dx| (dx / 1.5 - AIMS).abs() < 0.01));
    assert!(went(40.0)[2..].iter().all(|dx| *dx == 40.0));
    let middle = went(8.0)[19] / 8.0;
    assert!(AIMS < middle && middle < 1.0);

    // Suppressed click-release roll does not spike Aim's speed right after LET_GO.
    let mut steady = Steady::default();
    steady.passes(RemoteEvent::Button { down: false }, t);
    let ms = Duration::from_millis;
    assert!(steady.passes(RemoteEvent::Move { dx: 0.0, dy: -30.0 }, t + ms(320)).is_none());
    let Some(RemoteEvent::Move { dx, .. }) =
        steady.passes(RemoteEvent::Move { dx: 2.0, dy: 0.0 }, t + LET_GO)
    else {
        panic!("after LET_GO");
    };
    assert!((dx / 2.0 - AIMS).abs() < 0.01, "got {dx}");
}
