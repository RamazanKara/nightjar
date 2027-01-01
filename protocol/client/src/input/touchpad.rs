//! A physical touchpad's fingers for a host that takes Foundation Sunshine's touchpad packets
//! (the "Touchpad gestures on the PC" setting): whole frames of the touchpad's contacts become
//! the contact changes the host replays on its own touchpad, so the PC's gestures work. Shared by
//! desktop Nightjar (Windows Raw Input, Linux evdev, macOS trackpad touches) and Android
//! (`SOURCE_TOUCHPAD` with pointer capture).
//!
//! Ported from Moonlight V+ PC: streaming/input/touchpad.cpp (frames to contact changes and
//! the mouse events the system promotes from them, [`Tracker`]).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use crate::input::event::{feature, mouse_button, touch_event, touchpad, TouchpadContact};
use crate::input::InputError;
use crate::input::queue::{InputTransport, Queue};

const MAX_CONTACTS: usize = touchpad::MAX_FRAME_CONTACTS;
/// The system's promoted pointer moves, clicks and scrolls are dropped this long after a frame,
/// so a lost last report cannot leave the mouse off.
const MOUSE_SUPPRESSION: Duration = Duration::from_millis(500);
/// Desktop pointer: how long after a gesture its trailing right click or wheel turn may come.
const GESTURE_TAIL: Duration = Duration::from_millis(250);
/// Desktop pointer: a touchpad's inertial scroll goes on while its turns come this close.
const INERTIA_GAP: Duration = Duration::from_millis(150);

/// One finger as the touchpad gives it, on its surface (0-1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RawContact {
    pub pointer_id: u32,
    pub x: f32,
    pub y: f32,
    pub pressure: f32,
    /// On the surface and not a palm; a contact without it is lifting.
    pub touching: bool,
}

/// A whole hardware frame of one touchpad, or only its button (`contacts: None`).
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Tells touchpads apart; never 0, which is no touchpad.
    pub device: usize,
    pub contacts: Option<Vec<RawContact>>,
    pub button: bool,
    /// The surface's size, 0 when unknown (the host then uses a laptop touchpad's).
    pub width_mm: u16,
    pub height_mm: u16,
}

/// What the tracker sends.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Contacts { contacts: Vec<TouchpadContact>, buttons: u8, width_mm: u16, height_mm: u16 },
    /// The touchpad's button pressed with no finger on it: the host has no contact to carry
    /// it, so it goes as the left mouse button.
    MouseButton(bool),
}

/// Turns frames into contact changes (`handleWindowsTouchpadFrame`) and decides which of the
/// mouse events the system makes of the touchpad are dropped.
#[derive(Default)]
pub struct Tracker {
    active: BTreeMap<u32, TouchpadContact>,
    device: usize,
    button_down: bool,
    mouse_fallback: bool,
    size: (u16, u16),
    last_frame: Option<Instant>,
    /// Mouse buttons (1 << index) whose press was dropped, so their release is too.
    suppressed_buttons: u32,
}

impl Tracker {
    fn has_state(&self) -> bool {
        !self.active.is_empty() || self.button_down || self.mouse_fallback
    }

    pub fn frame(&mut self, frame: Frame, now: Instant) -> Vec<Out> {
        let mut out = Vec::new();
        let has_current = frame.contacts.as_ref().is_some_and(|c| c.iter().take(MAX_CONTACTS).any(|c| c.touching));
        let frame_active = has_current || frame.button;
        if self.has_state() && self.device != frame.device {
            // An empty or late frame of another touchpad must not take over.
            if !frame_active {
                return out;
            }
            out.extend(self.cancel());
        }
        self.device = frame.device;
        self.size = (frame.width_mm, frame.height_mm);
        self.last_frame = Some(now);
        let button_changed = frame.button != self.button_down;
        let mut fallback_changed = false;
        if self.mouse_fallback && !frame.button {
            out.push(Out::MouseButton(false));
            self.mouse_fallback = false;
            fallback_changed = true;
        } else if !self.mouse_fallback && frame.button
            && !(if frame.contacts.is_some() { has_current } else { !self.active.is_empty() })
        {
            out.push(Out::MouseButton(true));
            self.mouse_fallback = true;
            fallback_changed = true;
        }
        let buttons = if frame.button && !self.mouse_fallback { touchpad::BUTTON_PRIMARY } else { 0 };
        let Some(contacts) = frame.contacts else {
            if button_changed && !fallback_changed {
                let moved: Vec<_> = self.active.values().map(|c| TouchpadContact { event: touch_event::MOVE, ..*c }).collect();
                self.push(&mut out, moved, buttons);
            }
            self.button_down = frame.button;
            if self.active.is_empty() && !frame.button {
                self.device = 0;
            }
            return out;
        };
        let mut current = BTreeMap::new();
        for c in contacts.iter().take(MAX_CONTACTS).filter(|c| c.touching) {
            let event = if self.active.contains_key(&c.pointer_id) { touch_event::MOVE } else { touch_event::DOWN };
            current.insert(c.pointer_id, TouchpadContact {
                event,
                pointer_id: c.pointer_id,
                x: c.x.clamp(0.0, 1.0),
                y: c.y.clamp(0.0, 1.0),
                pressure: c.pressure.clamp(0.0, 1.0),
            });
        }
        // Lifted contacts go first, so the host has a free slot when a full frame replaces one.
        let lifted: Vec<_> = self.active.iter().filter(|(id, _)| !current.contains_key(id))
            .map(|(_, c)| TouchpadContact { event: touch_event::UP, ..*c }).collect();
        self.push(&mut out, lifted, buttons);
        self.push(&mut out, current.values().copied().collect(), buttons);
        self.active = current;
        self.button_down = frame.button;
        if self.active.is_empty() && !frame.button {
            self.device = 0;
        }
        out
    }

    fn push(&self, out: &mut Vec<Out>, contacts: Vec<TouchpadContact>, buttons: u8) {
        for chunk in contacts.chunks(MAX_CONTACTS) {
            out.push(Out::Contacts { contacts: chunk.to_vec(), buttons, width_mm: self.size.0, height_mm: self.size.1 });
        }
    }

    /// Lifts everything this touchpad holds on the host (focus or capture lost, the touchpad
    /// removed or another taking over).
    pub fn cancel(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        let cancelled: Vec<_> = self.active.values().map(|c| TouchpadContact { event: touch_event::CANCEL, ..*c }).collect();
        self.push(&mut out, cancelled, 0);
        if self.mouse_fallback {
            out.push(Out::MouseButton(false));
        }
        let suppressed = self.suppressed_buttons;
        *self = Tracker { suppressed_buttons: suppressed, ..Tracker::default() };
        out
    }

    pub fn device(&self) -> usize {
        self.device
    }

    /// Whether fingers or the click are on the touchpad now.
    pub fn touching(&self) -> bool {
        self.has_state()
    }

    /// Pointer moves and scrolls right after a frame are the touchpad again, when they come
    /// from where the system's touchpad pointer comes from (`from_touchpad`).
    pub fn swallows_motion(&self, from_touchpad: bool, now: Instant) -> bool {
        from_touchpad && self.last_frame.is_some_and(|t| now.saturating_duration_since(t) <= MOUSE_SUPPRESSION)
    }

    /// A click the system promotes from the touchpad: the frames carry it (or the mouse
    /// fallback already sent it), and its release goes with it. `button` is the mouse button
    /// (`mouse_button::LEFT` to `X2`, as SDL numbers them too).
    pub fn swallows_button(&mut self, from_touchpad: bool, button: u8, down: bool, captured: bool, now: Instant) -> bool {
        if !from_touchpad || !(mouse_button::LEFT..=mouse_button::X2).contains(&button) {
            return false;
        }
        let mask = 1u32 << button;
        if !down {
            let swallowed = self.suppressed_buttons & mask != 0;
            self.suppressed_buttons &= !mask;
            return swallowed;
        }
        self.suppressed_buttons &= !mask;
        if captured && ((self.mouse_fallback && button == mouse_button::LEFT) || self.swallows_motion(from_touchpad, now)) {
            self.suppressed_buttons |= mask;
            return true;
        }
        false
    }
}

/// The desktop pointer (absolute) mouse mode, where one finger stays this computer's pointer:
/// the fingers reach the PC only while two or more are on the touchpad, as a gesture. Pointer
/// moves are never dropped, so the PC's pointer stays where this computer's is.
#[derive(Default)]
pub struct Gesture {
    on: bool,
    /// The click is held by a press that began here, before a second finger came.
    held: bool,
    /// Until when the wheel turns and right or middle clicks of an ended gesture may come.
    buttons_until: Option<Instant>,
    wheel_until: Option<Instant>,
}

impl Gesture {
    /// Whether the fingers go to the PC now.
    pub fn on(&self) -> bool {
        self.on
    }

    /// What `frame` sends: everything while two or more fingers are down, all of them lifted
    /// as soon as fewer are.
    pub fn frame(&mut self, tracker: &mut Tracker, mut frame: Frame, now: Instant) -> Vec<Out> {
        let fingers = frame
            .contacts
            .as_ref()
            .map(|c| c.iter().filter(|c| c.touching).count());
        if !self.on {
            if fingers.is_some_and(|n| n >= 2) && !self.held {
                self.on = true;
            } else {
                self.held = frame.button;
                return Vec::new();
            }
        } else if tracker.device() != frame.device && tracker.device() != 0 {
            // Another touchpad's frames do not touch the gesture.
            return Vec::new();
        }
        if fingers.is_some_and(|n| n < 2) {
            // Lifted, not cancelled: a two-finger tap stays a tap on the PC.
            frame.contacts = Some(Vec::new());
            frame.button = false;
            self.on = false;
            self.held = false;
            self.buttons_until = Some(now + GESTURE_TAIL);
            self.wheel_until = Some(now + GESTURE_TAIL);
        }
        tracker.frame(frame, now)
    }

    /// Lifts everything on the PC: focus or capture lost, the mouse mode changed.
    pub fn cancel(&mut self, tracker: &mut Tracker) -> Vec<Out> {
        *self = Gesture::default();
        tracker.cancel()
    }

    /// A wheel turn from where the touchpad's pointer comes from. A turn of whole notches is a
    /// real mouse's where the system's touchpad scrolls finer than that (`notched`).
    pub fn swallows_wheel(&mut self, x: f32, y: f32, notched: bool, now: Instant) -> bool {
        if notched && (x != 0.0 || y != 0.0) && x.fract() == 0.0 && y.fract() == 0.0 {
            return false;
        }
        if self.on {
            return true;
        }
        let trailing = self.wheel_until.is_some_and(|until| now <= until);
        if trailing {
            self.wheel_until = self.wheel_until.max(Some(now + INERTIA_GAP));
        }
        trailing
    }

    /// A click from where the touchpad's pointer comes from: the frames carry a gesture's, and
    /// its release goes with it. A release whose press went out is not dropped.
    pub fn swallows_button(
        &mut self,
        tracker: &mut Tracker,
        button: u8,
        down: bool,
        now: Instant,
    ) -> bool {
        if !(mouse_button::LEFT..=mouse_button::X2).contains(&button) {
            return false;
        }
        let mask = 1u32 << button;
        if !down {
            let swallowed = tracker.suppressed_buttons & mask != 0;
            tracker.suppressed_buttons &= !mask;
            return swallowed;
        }
        tracker.suppressed_buttons &= !mask;
        let tail =
            button != mouse_button::LEFT && self.buttons_until.is_some_and(|until| now <= until);
        if self.on || tail {
            tracker.suppressed_buttons |= mask;
            return true;
        }
        false
    }
}

/// How the host takes touchpad contacts: a frame per packet, or one contact per packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Frame,
    Individual,
}

impl Transport {
    pub fn of(feature_flags: u32) -> Option<Transport> {
        if feature_flags & feature::TOUCHPAD_FRAME_EVENTS != 0 {
            Some(Transport::Frame)
        } else if feature_flags & feature::TOUCHPAD_EVENTS != 0 {
            Some(Transport::Individual)
        } else {
            None
        }
    }

    /// Queues what the tracker sends; the first error other than a stopped stream.
    pub fn send<T: InputTransport>(self, outs: Vec<Out>, queue: &mut Queue<T>) -> Result<(), InputError> {
        let mut first = Ok(());
        for out in outs {
            let sent = match out {
                Out::MouseButton(down) => queue.send_mouse_button(mouse_button::LEFT, down),
                Out::Contacts { contacts, buttons, width_mm, height_mm } => match self {
                    Transport::Frame => queue.send_touchpad_frame(&contacts, buttons, width_mm, height_mm),
                    Transport::Individual => contacts.iter().try_for_each(|c| queue.send_touchpad(*c, buttons, width_mm, height_mm)),
                },
            };
            match sent {
                Ok(()) | Err(InputError::Stopped) => {}
                Err(e) => {
                    eprintln!("nightjar: touchpad input not sent: {e:?}");
                    if first.is_ok() {
                        first = Err(e);
                    }
                }
            }
        }
        first
    }
}

/// A touchpad axis' length in millimetres from its range and resolution in units per
/// millimetre (evdev's `input_absinfo`, Android's motion range), 0 when unknown.
pub fn length_mm(min: i32, max: i32, units_per_mm: f32) -> u16 {
    let extent = f64::from(max) - f64::from(min);
    if extent <= 0.0 || !units_per_mm.is_finite() || units_per_mm <= 0.0 {
        return 0;
    }
    (extent / f64::from(units_per_mm)).clamp(1.0, f64::from(u16::MAX)).round() as u16
}

/// A value on its range as 0-1.
pub fn unit(value: f32, min: f32, max: f32) -> f32 {
    if max <= min || !value.is_finite() {
        return 0.0;
    }
    ((value - min) / (max - min)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
