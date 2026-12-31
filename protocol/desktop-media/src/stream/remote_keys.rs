//! The Siri Remote as arrow keys on the PC, for an app laid out for a TV.

use super::Streaming;
use crate::gamepad::Gamepads;
use nightjar_policy::siri_remote::Use;
use sdl3_sys::everything::*;
use std::time::{Duration, Instant};

/// How long Select or Play/Pause is held before it does its second thing.
const HOLD: Duration = Duration::from_millis(500);

/// What `tvos-remote-swipe.patch` puts in the raw code of an arrow made by a swipe.
pub(super) const SWIPE: u16 = 1;

/// Windows' codes for what the two buttons send. The space bar stands for Play/Pause, as Windows
/// and Chrome keep the real media key for themselves.
const ENTER: u16 = 0x0D;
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
    /// Select or Play/Pause, when it went down, while it has done nothing yet.
    pending: Option<(SDL_Scancode, Instant)>,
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
    /// The key goes to the PC as a keyboard's would.
    Key,
    /// This one goes to the PC, down and up.
    Tap(u16),
    /// This arrow goes to the PC with Shift, so that the app can tell a swipe from a press.
    Swipe(u16),
    Nothing,
}

#[derive(Debug, PartialEq)]
enum Held {
    /// Play/Pause: the app reads its page anew.
    Refresh,
    /// Select: Nightjar's Control Center. tvOS keeps a held Back for its Home Screen.
    ControlCenter,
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

    /// Select and Play/Pause act as they are let go, since a hold means something else.
    pub(super) fn press(&mut self, key: SDL_Scancode, down: bool, raw: u16, now: Instant) -> Press {
        if raw == SWIPE {
            return match arrow(key) {
                Some(arrow) if down => Press::Swipe(arrow),
                _ => Press::Nothing,
            };
        }
        self.slide.stop();
        let tap = match key {
            SDL_SCANCODE_UP | SDL_SCANCODE_DOWN | SDL_SCANCODE_LEFT | SDL_SCANCODE_RIGHT
            | SDL_SCANCODE_ESCAPE => return Press::Key,
            SDL_SCANCODE_RETURN => ENTER,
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
        Some(if key == SDL_SCANCODE_PAUSE {
            Held::Refresh
        } else {
            Held::ControlCenter
        })
    }

    pub(super) fn forget(&mut self) {
        self.pending = None;
        self.slide.stop();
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
    /// Whether the remote's keys are the PC's now. Its own overlays and the remote as a mouse
    /// come first.
    pub(super) fn remote_keys_go_out(&self) -> bool {
        self.remote_keys.on()
            && !self.remote_pointer_on()
            && self.takes_input()
            && !self.menu_visible
            && !self.text_field.active()
            && !self.virtual_keyboard_visible
            && !self.radial_wheel_visible
            && self.shortcut_sheet.is_none()
            && !self.overlay_capture.any_open()
    }

    pub(super) fn remote_tap(&mut self, key: u16) {
        if self.captured && self.focused {
            self.send_pc_keys(&[(key, true, 0, 0), (key, false, 0, 0)]);
        }
    }

    pub(super) fn remote_swipe(&mut self, arrow: u16) {
        use nightjar_core::input::packets::modifier::SHIFT;
        if self.captured && self.focused {
            self.send_pc_keys(&[
                (LEFT_SHIFT, true, SHIFT, 0),
                (arrow, true, SHIFT, 0),
                (arrow, false, SHIFT, 0),
                (LEFT_SHIFT, false, 0, 0),
            ]);
        }
    }

    /// Sends the small steps of a finger that slides over the clickpad.
    pub(super) fn remote_slide(&mut self, event: &SDL_Event) {
        if !self.remote_keys.on() || !crate::siri_remote::indirect_touch(event) {
            return;
        }
        if !self.remote_keys_go_out() {
            return self.remote_keys.forget();
        }
        // SAFETY: indirect_touch checks the SDL event variant.
        let steps = self.remote_keys.slide.handle(unsafe { event.tfinger });
        for _ in 0..steps.abs() {
            self.remote_tap(if steps < 0 { F15 } else { F16 });
        }
    }

    /// Whether the PC's resting pointer stays off the picture: nothing here moves it.
    pub(super) fn remote_hides_pointer(&self) -> bool {
        self.remote_keys.on() && !self.remote_pointer_on()
    }

    /// Acts on a button that is still held.
    pub fn service_remote_keys(&mut self, window: *mut SDL_Window, pads: &mut Gamepads) {
        if !self.remote_keys_go_out() {
            self.remote_keys.forget();
            return;
        }
        match self.remote_keys.held(Instant::now()) {
            Some(Held::Refresh) => self.remote_tap(F5),
            Some(Held::ControlCenter) => self.toggle_menu(window, pads),
            None => {}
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

    #[test]
    fn arrows_and_back_go_out_both_ways() {
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        let now = Instant::now();
        for key in [
            SDL_SCANCODE_UP,
            SDL_SCANCODE_DOWN,
            SDL_SCANCODE_LEFT,
            SDL_SCANCODE_RIGHT,
            SDL_SCANCODE_ESCAPE,
        ] {
            assert_eq!(keys.press(key, true, 0, now), Press::Key);
            assert_eq!(keys.press(key, false, 0, now), Press::Key);
        }
        assert_eq!(keys.press(SDL_SCANCODE_A, true, 0, now), Press::Nothing);
    }

    #[test]
    fn select_and_play_do_one_thing_short_and_another_held() {
        let t = Instant::now();
        for (key, tap, long) in [
            (SDL_SCANCODE_RETURN, ENTER, Held::ControlCenter),
            (SDL_SCANCODE_PAUSE, SPACE, Held::Refresh),
        ] {
            let mut keys = RemoteKeys::start(true, Use::TvRemote);
            assert_eq!(keys.press(key, true, 0, t), Press::Nothing);
            assert_eq!(keys.held(t + HOLD / 2), None);
            assert_eq!(keys.press(key, false, 0, t), Press::Tap(tap));
            assert_eq!(keys.held(t + HOLD), None, "it was let go");

            assert_eq!(keys.press(key, true, 0, t), Press::Nothing);
            assert_eq!(keys.held(t + HOLD), Some(long));
            assert_eq!(keys.held(t + HOLD * 2), None, "once for each press");
            assert_eq!(keys.press(key, false, 0, t), Press::Nothing);

            // The press that closed the Control Center is not one for the PC.
            keys.press(key, true, 0, t);
            keys.forget();
            assert_eq!(keys.press(key, false, 0, t), Press::Nothing);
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
        keys.press(SDL_SCANCODE_RETURN, true, 0, t);
        keys.press(SDL_SCANCODE_PAUSE, true, 0, t);
        assert_eq!(keys.press(SDL_SCANCODE_RETURN, false, 0, t), Press::Nothing);
        assert_eq!(
            keys.press(SDL_SCANCODE_PAUSE, false, 0, t),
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
