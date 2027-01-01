//! GameStream packet checks for the shared touchpad.
use super::touchpad::*;
use super::InputError;
use super::event::{feature, mouse_button, touch_event, touchpad};
use std::time::{Duration, Instant};
use crate::input::InputQueue;

fn contact(id: u32, x: f32, touching: bool) -> RawContact {
    RawContact { pointer_id: id, x, y: 0.5, pressure: 0.0, touching }
}

fn frame(contacts: &[(u32, f32)], button: bool) -> Frame {
    Frame { device: 7, contacts: Some(contacts.iter().map(|&(id, x)| contact(id, x, true)).collect()), button, width_mm: 100, height_mm: 60 }
}

fn events(out: &[Out]) -> Vec<(Vec<(u8, u32)>, u8)> {
    out.iter().filter_map(|o| match o {
        Out::Contacts { contacts, buttons, .. } => Some((contacts.iter().map(|c| (c.event, c.pointer_id)).collect(), *buttons)),
        Out::MouseButton(_) => None,
    }).collect()
}

#[test]
fn fingers_go_down_move_and_lift_with_the_click_on_them() {
    let t = Instant::now();
    let mut tr = Tracker::default();
    assert_eq!(events(&tr.frame(frame(&[(1, 0.2)], false), t)), [(vec![(touch_event::DOWN, 1)], 0)]);
    assert!(tr.touching());
    assert_eq!(events(&tr.frame(frame(&[(1, 0.3), (2, 0.6)], false), t)),
        [(vec![(touch_event::MOVE, 1), (touch_event::DOWN, 2)], 0)]);
    // A click with fingers on it rides on their contacts.
    assert_eq!(events(&tr.frame(frame(&[(1, 0.3), (2, 0.6)], true), t)),
        [(vec![(touch_event::MOVE, 1), (touch_event::MOVE, 2)], touchpad::BUTTON_PRIMARY)]);
    // Lifted fingers go first, in their own packet.
    assert_eq!(events(&tr.frame(frame(&[(2, 0.6), (3, 0.1)], false), t)),
        [(vec![(touch_event::UP, 1)], 0), (vec![(touch_event::MOVE, 2), (touch_event::DOWN, 3)], 0)]);
    assert_eq!(events(&tr.cancel()), [(vec![(touch_event::CANCEL, 2), (touch_event::CANCEL, 3)], 0)]);
    assert!(tr.cancel().is_empty());
    assert!(!tr.touching());
}

/// (event, id) of every packet's contacts, and the click bit.
fn step(
    g: &mut Gesture,
    tr: &mut Tracker,
    fingers: &[(u32, f32)],
    t: Instant,
) -> Vec<(Vec<(u8, u32)>, u8)> {
    events(&g.frame(tr, frame(fingers, false), t))
}

#[test]
fn desktop_pointer_sends_fingers_only_while_two_or_more_are_down() {
    use touch_event::{DOWN, MOVE, UP};
    let t = Instant::now();
    let (mut g, mut tr) = (Gesture::default(), Tracker::default());
    let none: [(Vec<(u8, u32)>, u8); 0] = [];
    assert_eq!(step(&mut g, &mut tr, &[(1, 0.2)], t), none);
    assert_eq!(step(&mut g, &mut tr, &[(1, 0.3)], t), none);
    assert_eq!(
        step(&mut g, &mut tr, &[(1, 0.3), (2, 0.6)], t),
        [(vec![(DOWN, 1), (DOWN, 2)], 0)]
    );
    assert_eq!(
        step(&mut g, &mut tr, &[(1, 0.3), (2, 0.6), (3, 0.8)], t),
        [(vec![(MOVE, 1), (MOVE, 2), (DOWN, 3)], 0)]
    );
    assert_eq!(
        step(&mut g, &mut tr, &[(1, 0.3), (2, 0.6)], t),
        [(vec![(UP, 3)], 0), (vec![(MOVE, 1), (MOVE, 2)], 0)]
    );
    // One left: all are lifted in one packet, so the PC never has a lone finger to move with.
    assert_eq!(
        step(&mut g, &mut tr, &[(1, 0.3)], t),
        [(vec![(UP, 1), (UP, 2)], 0)]
    );
    assert!(!g.on() && !tr.touching());
    assert_eq!(step(&mut g, &mut tr, &[(1, 0.5)], t), none);
    assert_eq!(step(&mut g, &mut tr, &[], t), none);
}

#[test]
fn desktop_pointer_keeps_a_drag_here_and_takes_a_two_finger_click() {
    let t = Instant::now();
    let (mut g, mut tr) = (Gesture::default(), Tracker::default());
    // Pressed with one finger, then a second one drags: all of it stays the local mouse's.
    assert!(g.frame(&mut tr, frame(&[(1, 0.2)], true), t).is_empty());
    assert!(
        g.frame(&mut tr, frame(&[(1, 0.2), (2, 0.6)], true), t)
            .is_empty()
    );
    assert!(!g.on());
    assert!(!g.swallows_button(&mut tr, mouse_button::LEFT, false, t));
    g.frame(&mut tr, frame(&[], false), t);
    // Both fingers and the click in one frame: the click rides on them, also to its end.
    assert_eq!(
        events(&g.frame(&mut tr, frame(&[(3, 0.2), (4, 0.6)], true), t)),
        [(
            vec![(touch_event::DOWN, 3), (touch_event::DOWN, 4)],
            touchpad::BUTTON_PRIMARY
        )]
    );
    assert!(g.swallows_button(&mut tr, mouse_button::RIGHT, true, t));
    assert!(g.swallows_button(&mut tr, mouse_button::RIGHT, false, t));
}

#[test]
fn desktop_pointer_drops_the_gestures_wheel_and_clicks_but_not_a_mouses() {
    let t = Instant::now();
    let (mut g, mut tr) = (Gesture::default(), Tracker::default());
    assert!(!g.swallows_wheel(0.0, -0.3, true, t));
    g.frame(&mut tr, frame(&[(1, 0.2), (2, 0.6)], false), t);
    assert!(g.swallows_wheel(0.0, -0.3, true, t));
    assert!(
        g.swallows_wheel(0.0, 1.0, false, t),
        "no finer scrolling to tell it by"
    );
    assert!(!g.swallows_wheel(0.0, -1.0, true, t), "a mouse's notch");
    g.frame(&mut tr, frame(&[], false), t);
    // Inertia: kept while the turns keep coming, over once they pause.
    let at = |ms| t + Duration::from_millis(ms);
    assert!(g.swallows_wheel(0.0, -0.3, true, at(200)));
    assert!(g.swallows_wheel(0.0, -0.1, true, at(340)));
    assert!(!g.swallows_wheel(0.0, -0.1, true, at(500)));
    // The two-finger tap's right click comes after the lift; a left click passes.
    assert!(!g.swallows_button(&mut tr, mouse_button::LEFT, true, at(100)));
    assert!(g.swallows_button(&mut tr, mouse_button::RIGHT, true, at(100)));
    assert!(g.swallows_button(&mut tr, mouse_button::RIGHT, false, at(600)));
    assert!(!g.swallows_button(&mut tr, mouse_button::RIGHT, true, at(600)));
}

#[test]
fn cancel_in_mid_gesture_lifts_everything_once() {
    let t = Instant::now();
    let (mut g, mut tr) = (Gesture::default(), Tracker::default());
    step(&mut g, &mut tr, &[(1, 0.2), (2, 0.6)], t);
    assert_eq!(
        events(&g.cancel(&mut tr)),
        [(vec![(touch_event::CANCEL, 1), (touch_event::CANCEL, 2)], 0)]
    );
    assert!(!g.on() && g.cancel(&mut tr).is_empty());
    assert!(!g.swallows_wheel(0.0, -0.3, true, t));
}

#[test]
fn a_click_without_a_finger_is_the_left_mouse_button() {
    let t = Instant::now();
    let mut tr = Tracker::default();
    let out = tr.frame(Frame { device: 7, contacts: None, button: true, width_mm: 0, height_mm: 0 }, t);
    assert_eq!(out, [Out::MouseButton(true)]);
    // The system's own promoted left click is dropped, and so is its release.
    assert!(tr.swallows_button(true, mouse_button::LEFT, true, true, t));
    assert!(tr.swallows_button(true, mouse_button::LEFT, false, true, t));
    let out = tr.frame(Frame { device: 7, contacts: None, button: false, width_mm: 0, height_mm: 0 }, t);
    assert_eq!(out, [Out::MouseButton(false)]);
    // A held fallback click is released when the touchpad is cancelled.
    tr.frame(Frame { device: 7, contacts: None, button: true, width_mm: 0, height_mm: 0 }, t);
    assert_eq!(tr.cancel(), [Out::MouseButton(false)]);
}

#[test]
fn the_pointer_is_dropped_only_right_after_a_frame_and_only_from_the_touchpad() {
    let t = Instant::now();
    let mut tr = Tracker::default();
    assert!(!tr.swallows_motion(true, t));
    tr.frame(frame(&[(1, 0.2)], false), t);
    assert!(tr.swallows_motion(true, t + Duration::from_millis(500)));
    assert!(!tr.swallows_motion(true, t + Duration::from_millis(501)));
    // Another mouse keeps working.
    assert!(!tr.swallows_motion(false, t));
    assert!(!tr.swallows_button(false, mouse_button::LEFT, true, true, t));
    // A release whose press went through is not dropped.
    assert!(!tr.swallows_button(true, mouse_button::RIGHT, false, true, t));
    tr.cancel();
    assert!(!tr.swallows_motion(true, t));
}

#[test]
fn another_touchpad_takes_over_only_with_a_finger_or_click() {
    let t = Instant::now();
    let mut tr = Tracker::default();
    tr.frame(frame(&[(1, 0.2)], false), t);
    let other = |contacts: Option<Vec<RawContact>>| Frame { device: 9, contacts, button: false, width_mm: 0, height_mm: 0 };
    assert!(tr.frame(other(Some(vec![])), t).is_empty());
    assert_eq!(events(&tr.frame(other(Some(vec![contact(4, 0.5, true)])), t)),
        [(vec![(touch_event::CANCEL, 1)], 0), (vec![(touch_event::DOWN, 4)], 0)]);
    assert_eq!(tr.device(), 9);
}

#[test]
fn the_host_picks_frames_over_single_contacts() {
    assert_eq!(Transport::of(feature::PEN_TOUCH_EVENTS), None);
    assert_eq!(Transport::of(feature::TOUCHPAD_EVENTS), Some(Transport::Individual));
    assert_eq!(Transport::of(feature::TOUCHPAD_EVENTS | feature::TOUCHPAD_FRAME_EVENTS), Some(Transport::Frame));
}

#[test]
fn ranges_give_the_surface_size_and_position() {
    // evdev: 0-1200 at 12 units per mm.
    assert_eq!(length_mm(0, 1200, 12.0), 100);
    assert_eq!(length_mm(-600, 600, 12.0), 100);
    assert_eq!(length_mm(0, 1200, 0.0), 0);
    assert_eq!(length_mm(5, 5, 10.0), 0);
    assert_eq!(unit(600.0, 0.0, 1200.0), 0.5);
    assert_eq!(unit(-5.0, 0.0, 1200.0), 0.0);
    assert_eq!(unit(5.0, 3.0, 3.0), 0.0);
}

#[test]
fn frames_reach_the_host_as_touchpad_packets() {
    use crate::control::negotiation::HostCapabilities;
    let caps = |feature_flags| HostCapabilities { app_version: [7, 1, 431, -1], feature_flags, ..HostCapabilities::default() };
    let mut q = InputQueue::new(&caps(feature::TOUCHPAD_EVENTS | feature::TOUCHPAD_FRAME_EVENTS));
    let mut tr = Tracker::default();
    let outs = tr.frame(frame(&[(1, 0.2), (2, 0.4)], false), Instant::now());
    assert_eq!(Transport::Frame.send(outs, &mut q), Ok(()));
    let mut without = InputQueue::new(&caps(0));
    let outs = tr.frame(frame(&[(1, 0.3)], false), Instant::now());
    assert_eq!(Transport::Frame.send(outs, &mut without), Err(InputError::Unsupported));
}
