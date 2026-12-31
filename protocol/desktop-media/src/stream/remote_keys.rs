//! The Siri Remote as arrow keys on the PC, for an app laid out for a TV.

use super::Streaming;
use super::text_field::REMOTE_BUTTON;
use crate::gamepad::Gamepads;
use nightjar_policy::siri_remote::Use;
use sdl3_sys::everything::*;
use std::time::{Duration, Instant};

/// How long a button is held before it is no short press any more.
const HOLD: Duration = Duration::from_millis(500);

/// What `tvos-remote-swipe.patch` puts in the raw code of an arrow made by a swipe.
pub(super) const SWIPE: u16 = 1;

/// Windows' codes for what the buttons send. The space bar stands for Play/Pause, as Windows
/// and Chrome keep the real media key for themselves.
const ENTER: u16 = 0x0D;
const ESCAPE: u16 = 0x1B;
const SPACE: u16 = 0x20;
const F5: u16 = 0x74;
const LEFT_SHIFT: u16 = 0xA0;
/// A small step of the finger to the left and to the right: keys no keyboard has.
const F15: u16 = 0x7E;
const F16: u16 = 0x7F;

/// How far a finger goes, in widths of the clickpad, before it counts as sliding, and what makes
/// one step then.
const SLIDE_START: f32 = 0.05;
const SLIDE_STEP: f32 = 0.01;
/// The most steps one motion event sends.
const SLIDE_MOST: i32 = 16;

#[derive(Default)]
pub(super) struct RemoteKeys {
    on: bool,
    /// Select, Back or Play/Pause, when it went down, while it has done nothing yet.
    pending: Option<(SDL_Scancode, Instant)>,
    /// The arrows that are down on the PC.
    arrows: Vec<u16>,
    /// A mouse or a controller moved the PC's pointer after the remote's last press.
    pointer_moved: bool,
    slide: Slide,
}

/// A finger that moves sideways over the clickpad, for an app's progress bar.
#[derive(Default)]
struct Slide {
    finger: Option<(SDL_TouchID, SDL_FingerID)>,
    x: f32,
    y: f32,
    sliding: bool,
}

impl Slide {
    /// The steps this event makes, to the right when positive.
    fn handle(&mut self, finger: SDL_TouchFingerEvent) -> i32 {
        let id = (finger.touchID, finger.fingerID);
        match finger.r#type {
            SDL_EVENT_FINGER_DOWN if self.finger.is_none() => {
                *self = Self {
                    finger: Some(id),
                    ..Self::default()
                };
            }
            SDL_EVENT_FINGER_UP | SDL_EVENT_FINGER_CANCELED if self.finger == Some(id) => {
                *self = Self::default();
            }
            SDL_EVENT_FINGER_MOTION
                if self.finger == Some(id) && finger.dx.is_finite() && finger.dy.is_finite() =>
            {
                self.x += finger.dx;
                self.y += finger.dy;
                if !self.sliding {
                    if self.x.abs() < SLIDE_START || self.x.abs() < 2.0 * self.y.abs() {
                        return 0;
                    }
                    self.sliding = true;
                    self.x = SLIDE_STEP.copysign(self.x);
                }
                let steps = (self.x / SLIDE_STEP) as i32;
                self.x -= steps as f32 * SLIDE_STEP;
                return steps.clamp(-SLIDE_MOST, SLIDE_MOST);
            }
            _ => {}
        }
        0
    }

    /// A click moves the finger a little: that contact slides no more.
    fn stop(&mut self) {
        *self = Self::default();
    }
}

#[derive(Debug, PartialEq)]
pub(super) enum Press {
    /// This arrow goes down or up on the PC, which repeats it while it is down.
    Arrow(u16, bool),
    /// This key goes to the PC, down and up.
    Tap(u16),
    /// This arrow goes to the PC with Shift, so that the app can tell a swipe from a press.
    Swipe(u16),
    Nothing,
}

#[derive(Debug, PartialEq)]
enum Held {
    /// Play/Pause: the app reads its page anew.
    Refresh,
    /// Select: Nightjar's Control Center.
    ControlCenter,
    /// Back: tvOS goes to its Home Screen, and the PC hears nothing of it.
    Home,
}

impl RemoteKeys {
    /// "Remote use" decides, for all apps or one of them. Only an Apple TV has the remote,
    /// whatever a settings file from elsewhere says.
    pub(super) fn start(apple_tv: bool, saved: Use) -> Self {
        Self {
            on: apple_tv && saved == Use::TvRemote,
            ..Self::default()
        }
    }

    pub(super) fn on(&self) -> bool {
        self.on
    }

    /// Select, Back and Play/Pause act as they are let go, since a hold means something else.
    pub(super) fn press(&mut self, key: SDL_Scancode, down: bool, raw: u16, now: Instant) -> Press {
        if raw == SWIPE {
            return match arrow(key) {
                Some(arrow) if down => Press::Swipe(arrow),
                _ => Press::Nothing,
            };
        }
        if raw != REMOTE_BUTTON {
            return Press::Nothing; // tvOS's keyboard, as it closes.
        }
        self.slide.stop();
        if let Some(arrow) = arrow(key) {
            if down {
                self.arrows.push(arrow);
            } else if let Some(at) = self.arrows.iter().position(|held| *held == arrow) {
                self.arrows.remove(at);
            } else {
                return Press::Nothing;
            }
            return Press::Arrow(arrow, down);
        }
        let tap = match key {
            SDL_SCANCODE_RETURN => ENTER,
            SDL_SCANCODE_ESCAPE => ESCAPE,
            SDL_SCANCODE_PAUSE => SPACE,
            _ => return Press::Nothing,
        };
        if down {
            self.pending = Some((key, now));
            Press::Nothing
        } else if self.pending.take_if(|(held, _)| *held == key).is_some() {
            Press::Tap(tap)
        } else {
            Press::Nothing
        }
    }

    /// What a button held long enough does, once for each press.
    fn held(&mut self, now: Instant) -> Option<Held> {
        let (key, _) = self
            .pending
            .take_if(|(_, since)| now.duration_since(*since) >= HOLD)?;
        Some(match key {
            SDL_SCANCODE_PAUSE => Held::Refresh,
            SDL_SCANCODE_ESCAPE => Held::Home,
            _ => Held::ControlCenter,
        })
    }

    /// When [`Self::held`] has something to do: a still picture wakes nobody for it.
    pub(super) fn hold_in(&self, now: Instant) -> Option<Duration> {
        self.pending
            .map(|(_, since)| (since + HOLD).saturating_duration_since(now))
    }

    /// What was pressed so far does nothing more. The arrows still down on the PC.
    pub(super) fn forget(&mut self) -> Vec<u16> {
        self.pending = None;
        self.slide.stop();
        std::mem::take(&mut self.arrows)
    }
}

/// Windows' code for an arrow.
fn arrow(key: SDL_Scancode) -> Option<u16> {
    Some(match key {
        SDL_SCANCODE_LEFT => 0x25,
        SDL_SCANCODE_UP => 0x26,
        SDL_SCANCODE_RIGHT => 0x27,
        SDL_SCANCODE_DOWN => 0x28,
        _ => return None,
    })
}

impl Streaming {
    /// Whether the remote's keys are the PC's now. Without the PC's input, under Nightjar's own
    /// overlays and tvOS's keyboard, and as a mouse, the remote does what it does by default.
    fn remote_keys_go_out(&self) -> bool {
        self.remote_keys.on()
            && !self.remote_pointer_on()
            && self.takes_input()
            && self.captured
            && self.focused
            && !self.menu_visible
            && !self.text_field.active()
            && !self.virtual_keyboard_visible
            && !self.radial_wheel_visible
            && self.shortcut_sheet.is_none()
            && !self.overlay_capture.any_open()
            && !self.split_input_held()
            && !self.quick_suspend.paused()
    }

    /// Takes a button or a swipe for the PC; false leaves it to Nightjar.
    pub(super) fn remote_press(&mut self, k: &SDL_KeyboardEvent) -> bool {
        if !self.remote_keys.on() {
            return false;
        }
        if !self.remote_keys_go_out() {
            self.leave_remote_keys();
            return false;
        }
        match self
            .remote_keys
            .press(k.scancode, k.down, k.raw, Instant::now())
        {
            // `raise_all_keys` may have let go of it already.
            Press::Arrow(arrow, false) if !self.keys_down.contains(&arrow) => {}
            Press::Arrow(arrow, down) => self.send_pc_keys(&[(arrow, down, 0, 0)]),
            Press::Tap(key) => self.remote_tap(key),
            Press::Swipe(arrow) => {
                use nightjar_core::input::packets::modifier::SHIFT;
                self.send_pc_keys(&[
                    (LEFT_SHIFT, true, SHIFT, 0),
                    (arrow, true, SHIFT, 0),
                    (arrow, false, SHIFT, 0),
                    (LEFT_SHIFT, false, 0, 0),
                ]);
            }
            Press::Nothing => {}
        }
        if k.down {
            self.remote_pointer_moved(false);
        }
        true
    }

    fn remote_tap(&mut self, key: u16) {
        self.send_pc_keys(&[(key, true, 0, 0), (key, false, 0, 0)]);
    }

    /// The remote is Nightjar's again: an arrow that is still held goes up on the PC now, as its
    /// own release may come to a menu or to tvOS's keyboard.
    fn leave_remote_keys(&mut self) {
        for arrow in self.remote_keys.forget() {
            if self.keys_down.contains(&arrow) {
                self.send_pc_keys(&[(arrow, false, 0, 0)]);
            }
        }
    }

    /// Sends the small steps of a finger that slides over the clickpad.
    pub(super) fn remote_slide(&mut self, event: &SDL_Event) {
        if !self.remote_keys.on()
            || !crate::siri_remote::indirect_touch(event)
            || !self.remote_keys_go_out()
        {
            return;
        }
        // SAFETY: indirect_touch checks the SDL event variant.
        let steps = self.remote_keys.slide.handle(unsafe { event.tfinger });
        let key = if steps < 0 { F15 } else { F16 };
        let step = [(key, true, 0, 0), (key, false, 0, 0)];
        self.send_pc_keys(&step.repeat(steps.unsigned_abs() as usize));
    }

    /// Whether the PC's resting pointer stays off the picture: until a mouse or a controller
    /// moves it.
    pub(super) fn remote_hides_pointer(&self) -> bool {
        self.remote_keys.on() && !self.remote_pointer_on() && !self.remote_keys.pointer_moved
    }

    /// Whether something here other than the remote points on the PC now.
    pub(super) fn remote_pointer_moved(&mut self, moved: bool) {
        if self.remote_keys.on() && self.remote_keys.pointer_moved != moved {
            self.remote_keys.pointer_moved = moved;
            self.sync_automatic_cursor();
        }
    }

    /// Acts on a button that is still held.
    pub fn service_remote_keys(&mut self, window: *mut SDL_Window, pads: &mut Gamepads) {
        if !self.remote_keys_go_out() {
            return self.leave_remote_keys();
        }
        match self.remote_keys.held(Instant::now()) {
            Some(Held::Refresh) => self.remote_tap(F5),
            Some(Held::ControlCenter) => self.toggle_menu(window, pads),
            Some(Held::Home) | None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_apple_tv_set_to_it_takes_the_remote() {
        for (apple_tv, saved, on) in [
            (true, Use::TvRemote, true),
            (true, Use::Default, false),
            (true, Use::Mouse, false),
            (false, Use::TvRemote, false),
        ] {
            assert_eq!(RemoteKeys::start(apple_tv, saved).on(), on, "{saved:?}");
        }
    }

    const BUTTON: u16 = REMOTE_BUTTON;

    #[test]
    fn arrows_go_down_and_up_and_none_stays_down() {
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        let now = Instant::now();
        for (key, code) in [
            (SDL_SCANCODE_LEFT, 0x25),
            (SDL_SCANCODE_UP, 0x26),
            (SDL_SCANCODE_RIGHT, 0x27),
            (SDL_SCANCODE_DOWN, 0x28),
        ] {
            assert_eq!(keys.press(key, true, BUTTON, now), Press::Arrow(code, true));
            assert_eq!(
                keys.press(key, false, BUTTON, now),
                Press::Arrow(code, false)
            );
            assert_eq!(keys.press(key, false, BUTTON, now), Press::Nothing);
        }
        assert!(keys.forget().is_empty());
        // Something opened over the stream with an arrow held: it is let go once.
        keys.press(SDL_SCANCODE_UP, true, BUTTON, now);
        assert_eq!(keys.forget(), [0x26]);
        assert!(keys.forget().is_empty());
        assert_eq!(
            keys.press(SDL_SCANCODE_UP, false, BUTTON, now),
            Press::Nothing
        );
        assert_eq!(
            keys.press(SDL_SCANCODE_A, true, BUTTON, now),
            Press::Nothing
        );
    }

    #[test]
    fn what_tvos_keyboard_types_is_no_button() {
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        let now = Instant::now();
        assert_eq!(
            keys.press(SDL_SCANCODE_RETURN, true, 0, now),
            Press::Nothing
        );
        assert_eq!(
            keys.press(SDL_SCANCODE_RETURN, false, 0, now),
            Press::Nothing
        );
    }

    #[test]
    fn a_short_press_does_one_thing_and_a_held_one_another() {
        let t = Instant::now();
        for (key, tap, long) in [
            (SDL_SCANCODE_RETURN, ENTER, Held::ControlCenter),
            (SDL_SCANCODE_ESCAPE, ESCAPE, Held::Home),
            (SDL_SCANCODE_PAUSE, SPACE, Held::Refresh),
        ] {
            let mut keys = RemoteKeys::start(true, Use::TvRemote);
            assert_eq!(keys.hold_in(t), None);
            assert_eq!(keys.press(key, true, BUTTON, t), Press::Nothing);
            assert_eq!(keys.hold_in(t + HOLD / 2), Some(HOLD / 2));
            assert_eq!(keys.hold_in(t + HOLD * 2), Some(Duration::ZERO));
            assert_eq!(keys.held(t + HOLD / 2), None);
            assert_eq!(keys.press(key, false, BUTTON, t), Press::Tap(tap));
            assert_eq!(keys.held(t + HOLD), None, "it was let go");

            assert_eq!(keys.press(key, true, BUTTON, t), Press::Nothing);
            assert_eq!(keys.held(t + HOLD), Some(long));
            assert_eq!(keys.held(t + HOLD * 2), None, "once for each press");
            assert_eq!(keys.press(key, false, BUTTON, t), Press::Nothing);

            // The press that closed the Control Center is not one for the PC.
            keys.press(key, true, BUTTON, t);
            keys.forget();
            assert_eq!(keys.press(key, false, BUTTON, t), Press::Nothing);
        }
    }

    #[test]
    fn a_swipe_is_one_arrow_of_its_own_kind() {
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        let t = Instant::now();
        for (key, code) in [
            (SDL_SCANCODE_LEFT, 0x25),
            (SDL_SCANCODE_UP, 0x26),
            (SDL_SCANCODE_RIGHT, 0x27),
            (SDL_SCANCODE_DOWN, 0x28),
        ] {
            assert_eq!(keys.press(key, true, SWIPE, t), Press::Swipe(code));
            assert_eq!(keys.press(key, false, SWIPE, t), Press::Nothing);
        }
    }

    #[test]
    fn letting_go_of_one_button_leaves_the_other_waiting() {
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        let t = Instant::now();
        keys.press(SDL_SCANCODE_RETURN, true, BUTTON, t);
        keys.press(SDL_SCANCODE_PAUSE, true, BUTTON, t);
        assert_eq!(
            keys.press(SDL_SCANCODE_RETURN, false, BUTTON, t),
            Press::Nothing
        );
        assert_eq!(
            keys.press(SDL_SCANCODE_PAUSE, false, BUTTON, t),
            Press::Tap(SPACE)
        );
    }

    fn finger(kind: SDL_EventType, dx: f32, dy: f32) -> SDL_TouchFingerEvent {
        SDL_TouchFingerEvent {
            r#type: kind,
            touchID: SDL_TouchID(1),
            fingerID: SDL_FingerID(2),
            dx,
            dy,
            ..Default::default()
        }
    }

    #[test]
    fn a_finger_slides_in_small_steps_once_it_means_it() {
        let mut slide = Slide::default();
        let moved = |dx, dy| finger(SDL_EVENT_FINGER_MOTION, dx, dy);
        assert_eq!(slide.handle(moved(0.5, 0.0)), 0, "no finger is down");
        slide.handle(finger(SDL_EVENT_FINGER_DOWN, 0.0, 0.0));
        assert_eq!(slide.handle(moved(0.03, 0.0)), 0, "a resting finger");
        assert_eq!(slide.handle(moved(0.03, 0.0)), 1);
        assert_eq!(slide.handle(moved(0.025, 0.0)), 2);
        assert_eq!(slide.handle(moved(0.0075, 0.0)), 1, "the rest is kept");
        assert_eq!(slide.handle(moved(-0.025, 0.0)), -2);
        assert_eq!(slide.handle(moved(0.9, 0.0)), SLIDE_MOST);
        slide.stop();
        assert_eq!(slide.handle(moved(0.5, 0.0)), 0, "a click ends it");

        slide.handle(finger(SDL_EVENT_FINGER_DOWN, 0.0, 0.0));
        assert_eq!(slide.handle(moved(0.1, 0.2)), 0, "a swipe down");
        slide.handle(finger(SDL_EVENT_FINGER_UP, 0.0, 0.0));
        assert_eq!(slide.handle(moved(0.5, 0.0)), 0);
    }
}
