//! The Siri Remote as arrow keys on the PC, for an app laid out for a TV.

use super::Streaming;
use super::text_field::REMOTE_BUTTON;
use crate::gamepad::Gamepads;
use crate::strings::tr;
use nightjar_policy::siri_remote::Use;
use sdl3_sys::everything::*;
use std::time::{Duration, Instant};

/// How long a button is held before it is no short press any more.
const HOLD: Duration = Duration::from_millis(500);

/// How soon after the last one a press of Play/Pause has to end to count with it: three in a row
/// switch between the TV remote mode and the mouse.
const AGAIN: Duration = Duration::from_millis(400);

/// What `tvos-remote-swipe.patch` puts in the raw code of an arrow made by a swipe.
pub(super) const SWIPE: u16 = 1;

/// The same patch's mark on the release of a button the system took: Siri or tvOS's Control Center
/// came up, or the app left the screen.
const REMOTE_CANCELED: u16 = 3;

/// Windows' codes for what the buttons send. The space bar stands for Play/Pause, as Windows
/// and Chrome keep the real media key for themselves.
const ENTER: u16 = 0x0D;
const ESCAPE: u16 = 0x1B;
const SPACE: u16 = 0x20;
const LEFT: u16 = 0x25;
const UP: u16 = 0x26;
const RIGHT: u16 = 0x27;
const DOWN: u16 = 0x28;
const F5: u16 = 0x74;
const LEFT_SHIFT: u16 = 0xA0;
/// A small step of the finger to the left and to the right: keys no keyboard has.
/// Not F14 and F15, which a Mac takes for its screen's brightness.
const F17: u16 = 0x80;
const F18: u16 = 0x81;

/// How far a finger goes, in widths of the clickpad, before it counts as sliding, and what makes
/// one step then.
/// UIKit names a swipe while the finger still moves; until then nobody knows which it is, so a
/// movement younger than `SWIPE_TIME` does not slide. A finger that goes less than `REST` in that
/// time rests, and its next movement is a new one.
const SWIPE_TIME: Duration = Duration::from_millis(250);
const REST: f32 = 0.015;
const SLIDE_START: f32 = 0.05;
const SLIDE_STEP: f32 = 0.01;
/// The most steps one motion event sends.
const SLIDE_MOST: i32 = 16;
/// UIKit hardly ever names the flick of a finger that lay on the clickpad before. Once the finger
/// is down for `SWIPE_TIME`, a movement is a flick when it goes `FLICK` within `FLICK_TIME`. In a
/// log of an Apple TV, flicks after a rest went 0.27 or more, and slow slides 0.18 at most.
const FLICK: f32 = 0.22;
const FLICK_TIME: Duration = Duration::from_millis(100);

#[derive(Default)]
pub(super) struct RemoteKeys {
    on: bool,
    /// Select, Back or Play/Pause, when it went down, while it has done nothing yet.
    pending: Option<(SDL_Scancode, Instant)>,
    /// How often Play/Pause was pressed in a row, and when last. Only complete presses count, and
    /// anything else that happens starts over ([`Self::start_over`]).
    presses: Option<(u8, Instant)>,
    /// The arrows that are down on the PC.
    arrows: Vec<u16>,
    /// A mouse or a controller moved the PC's pointer after the remote's last press.
    pub(super) pointer_moved: bool,
    /// The mouse movements counted so far.
    motions: u64,
    slide: Slide,
    /// The finger on the clickpad made a flick already, which UIKit may still name.
    flicked: bool,
}

/// What a finger on the clickpad does for the PC.
#[derive(Debug, PartialEq)]
enum Moved {
    /// So many small steps, to the right when positive.
    Steps(i32),
    /// As a swipe that UIKit names.
    Flick(u16),
}

/// A finger that moves sideways over the clickpad, for an app's progress bar.
#[derive(Default)]
struct Slide {
    finger: Option<(SDL_TouchID, SDL_FingerID)>,
    /// How far this movement went.
    x: f32,
    y: f32,
    /// When it left the place the finger rested at.
    since: Option<Instant>,
    /// The part of it that tells whether the finger rests by now.
    part: Option<Part>,
    sliding: bool,
    /// When the finger went down.
    down: Option<Instant>,
    /// It moved since.
    moved: bool,
    /// What it did in the last `FLICK_TIME`.
    recent: Vec<(Instant, f32, f32)>,
}

/// `SWIPE_TIME` of a movement, from `start` on.
#[derive(Clone, Copy)]
struct Part {
    start: Instant,
    last: Instant,
    x: f32,
    y: f32,
}

impl Slide {
    /// The steps this event makes, to the right when positive.
    fn handle(&mut self, finger: SDL_TouchFingerEvent, now: Instant) -> i32 {
        let id = (finger.touchID, finger.fingerID);
        let down = self.finger == Some(id);
        match finger.r#type {
            SDL_EVENT_FINGER_DOWN if self.finger.is_none() => {
                *self = Self {
                    finger: Some(id),
                    down: Some(now),
                    ..Self::default()
                };
            }
            SDL_EVENT_FINGER_UP | SDL_EVENT_FINGER_CANCELED if down => {
                *self = Self::default();
            }
            SDL_EVENT_FINGER_MOTION if down && finger.dx.is_finite() && finger.dy.is_finite() => {
                // tvOS tells of a finger that comes down in one jump, also of one that then rests.
                // With the trembling after it, that would pass for a slow slide.
                if !std::mem::replace(&mut self.moved, true) {
                    return 0;
                }
                if !self.sliding {
                    self.follow_rest(finger.dx, finger.dy, now);
                }
                self.x += finger.dx;
                self.y += finger.dy;
                if !self.sliding {
                    if self
                        .since
                        .is_none_or(|since| now.duration_since(since) < SWIPE_TIME)
                        || self.x.abs() < SLIDE_START
                        || self.x.abs() < 2.0 * self.y.abs()
                    {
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

    /// The arrow of a flick after a rest, which this motion event completes. That contact does
    /// nothing more, as after a swipe that UIKit names.
    fn flick(&mut self, finger: SDL_TouchFingerEvent, now: Instant) -> Option<u16> {
        if finger.r#type != SDL_EVENT_FINGER_MOTION
            || self.finger != Some((finger.touchID, finger.fingerID))
            || self.sliding
            || !finger.dx.is_finite()
            || !finger.dy.is_finite()
        {
            return None;
        }
        self.recent
            .retain(|(at, ..)| now.duration_since(*at) < FLICK_TIME);
        self.recent.push((now, finger.dx, finger.dy));
        if now.duration_since(self.down?) < SWIPE_TIME {
            return None;
        }
        let (x, y) = self
            .recent
            .iter()
            .fold((0.0, 0.0), |(x, y), (_, dx, dy)| (x + dx, y + dy));
        let arrow = if x.abs() >= FLICK && x.abs() >= 2.0 * y.abs() {
            if x < 0.0 { LEFT } else { RIGHT }
        } else if y.abs() >= FLICK && y.abs() >= 2.0 * x.abs() {
            if y < 0.0 { UP } else { DOWN }
        } else {
            return None;
        };
        self.stop();
        Some(arrow)
    }

    /// Finds when the finger left its rest. A thumb that rests on the clickpad still trembles, and
    /// tvOS reports nothing at all while it lies quite still.
    fn follow_rest(&mut self, dx: f32, dy: f32, now: Instant) {
        let mut part = self.part.unwrap_or(Part {
            start: now,
            last: now,
            x: 0.0,
            y: 0.0,
        });
        if now.duration_since(part.start) >= SWIPE_TIME {
            if part.x.hypot(part.y) < REST || now.duration_since(part.last) >= SWIPE_TIME {
                (self.x, self.y, self.since) = (0.0, 0.0, None);
            }
            (part.start, part.x, part.y) = (now, 0.0, 0.0);
        }
        part.last = now;
        part.x += dx;
        part.y += dy;
        if part.x.hypot(part.y) >= REST {
            self.since.get_or_insert(now);
        }
        self.part = Some(part);
    }

    /// A click moves the finger a little, and a swipe is one: that contact slides no more.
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
    /// The remote becomes the mouse.
    Mouse,
    /// The button was held long enough, and let go before [`RemoteKeys::held`] was asked.
    Held(Held),
    Nothing,
}

#[derive(Debug, PartialEq)]
pub(super) enum Held {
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

    fn finger(&mut self, finger: SDL_TouchFingerEvent, now: Instant) -> Moved {
        if finger.r#type == SDL_EVENT_FINGER_DOWN {
            self.flicked = false;
        }
        if let Some(arrow) = self.slide.flick(finger, now) {
            self.flicked = true;
            return Moved::Flick(arrow);
        }
        Moved::Steps(self.slide.handle(finger, now))
    }

    /// Select, Back and Play/Pause act as they are let go, since a hold means something else.
    /// `held` says which keys are down on the PC: one a paired keyboard holds stays that keyboard's.
    pub(super) fn press(
        &mut self,
        key: SDL_Scancode,
        down: bool,
        raw: u16,
        now: Instant,
        held: impl Fn(u16) -> bool,
    ) -> Press {
        if key != SDL_SCANCODE_PAUSE || raw == REMOTE_CANCELED {
            self.presses = None;
        }
        if raw == SWIPE {
            // UIKit may still call a movement a swipe that slides already.
            return match arrow(key) {
                Some(arrow) if down && !self.slide.sliding && !self.flicked => {
                    self.slide.stop();
                    Press::Swipe(arrow)
                }
                _ => Press::Nothing,
            };
        }
        if !matches!(raw, REMOTE_BUTTON | REMOTE_CANCELED) {
            return Press::Nothing;
        }
        self.slide.stop();
        if let Some(arrow) = arrow(key) {
            if down {
                if held(arrow) {
                    return Press::Nothing;
                }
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
            return Press::Nothing;
        }
        if raw != REMOTE_CANCELED
            && self.pending.is_some_and(|(held, _)| held == key)
            && let Some(held) = self.held(now)
        {
            return Press::Held(held);
        }
        if let Some((_, since)) = self.pending.take_if(|(held, _)| *held == key)
            && raw != REMOTE_CANCELED
        {
            // The app got the first two, which undo each other, so none has to wait for the next.
            if tap == SPACE && self.third(since, now) {
                Press::Mouse
            } else {
                Press::Tap(tap)
            }
        } else {
            Press::Nothing
        }
    }

    /// Play/Pause while the remote is the mouse: true for the third press in a row.
    fn mouse_press(&mut self, down: bool, raw: u16, now: Instant) -> bool {
        let since = self.pending.take();
        if raw != REMOTE_BUTTON {
            self.start_over();
        } else if down {
            self.pending = Some((SDL_SCANCODE_PAUSE, now));
        } else if let Some((_, since)) = since {
            return self.third(since, now);
        }
        false
    }

    /// Counts a press of Play/Pause that began at `since`; true for the third in a row. A hold is
    /// no press.
    fn third(&mut self, since: Instant, now: Instant) -> bool {
        let before = self
            .presses
            .take()
            .filter(|(_, last)| now.duration_since(*last) < AGAIN)
            .map_or(0, |(count, _)| count);
        if now.duration_since(since) >= HOLD {
            return false;
        }
        self.presses = (before < 2).then_some((before + 1, now));
        before == 2
    }

    /// Whether Play/Pause was pressed, but not three times: once, when no other press can follow.
    /// One that is down right now may be the next.
    fn no_third(&mut self, now: Instant) -> bool {
        if self.pending.is_some() {
            return false;
        }
        self.presses
            .take_if(|(_, last)| now.duration_since(*last) >= AGAIN)
            .is_some()
    }

    /// What a button held long enough does, once for each press.
    fn held(&mut self, now: Instant) -> Option<Held> {
        let (key, _) = self
            .pending
            .take_if(|(_, since)| now.duration_since(*since) >= HOLD)?;
        self.presses = None;
        Some(match key {
            SDL_SCANCODE_PAUSE => Held::Refresh,
            SDL_SCANCODE_ESCAPE => Held::Home,
            _ => Held::ControlCenter,
        })
    }

    /// `motions` counts the mouse's movements, also those the event filter sent and kept from the
    /// main loop.
    pub(super) fn follow_mouse(&mut self, motions: u64) {
        self.pointer_moved |= motions > self.motions;
        self.motions = self.motions.max(motions);
    }

    /// The presses so far are no part of three, and open no Control Center.
    pub(super) fn start_over(&mut self) {
        self.presses = None;
    }

    /// What was pressed so far does nothing more. The arrows still down on the PC.
    pub(super) fn forget(&mut self) -> Vec<u16> {
        self.pending = None;
        self.start_over();
        self.slide.stop();
        std::mem::take(&mut self.arrows)
    }
}

/// Windows' code for an arrow.
fn arrow(key: SDL_Scancode) -> Option<u16> {
    Some(match key {
        SDL_SCANCODE_LEFT => LEFT,
        SDL_SCANCODE_UP => UP,
        SDL_SCANCODE_RIGHT => RIGHT,
        SDL_SCANCODE_DOWN => DOWN,
        _ => return None,
    })
}

/// A key for [`Streaming::send_pc_keys`]: the key, down, the modifiers and the flags.
type KeyEvent = (u16, bool, u8, u8);

/// `key`, down and up; nothing while it is `held`, as its release would let go of that one.
fn tap(key: u16, held: impl Fn(u16) -> bool) -> Vec<KeyEvent> {
    if held(key) {
        return Vec::new();
    }
    vec![(key, true, 0, 0), (key, false, 0, 0)]
}

/// `arrow` with Shift, which stays down where it is `held`.
fn swipe(arrow: u16, held: impl Fn(u16) -> bool) -> Vec<KeyEvent> {
    use nightjar_core::input::packets::modifier::SHIFT;
    if held(arrow) {
        return Vec::new();
    }
    let mut events = vec![(arrow, true, SHIFT, 0), (arrow, false, SHIFT, 0)];
    if !held(LEFT_SHIFT) {
        events.insert(0, (LEFT_SHIFT, true, SHIFT, 0));
        events.push((LEFT_SHIFT, false, 0, 0));
    }
    events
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
    pub(super) fn remote_press(
        &mut self,
        k: &SDL_KeyboardEvent,
        window: *mut SDL_Window,
        pads: &mut Gamepads,
    ) -> bool {
        if !self.remote_keys.on() {
            return false;
        }
        if !self.remote_keys_go_out() {
            self.leave_remote_keys();
            return false;
        }
        let press = {
            // As `pc_key_held`, beside the borrow of `remote_keys`.
            let (down, sent) = (&self.keys_down, &self.direct_motion);
            let held = |key: u16| down.contains(&key) || sent.is_sent_key_down(key);
            self.remote_keys
                .press(k.scancode, k.down, k.raw, Instant::now(), held)
        };
        match press {
            // `raise_all_keys` may have let go of it already.
            Press::Arrow(arrow, false) if !self.needs_release(arrow) => {}
            Press::Arrow(arrow, down) => self.send_pc_keys(&[(arrow, down, 0, 0)]),
            // Select now would be Enter, and send a form before its next field is filled.
            Press::Tap(ENTER) if self.text_field.next_waits() => {}
            Press::Tap(key) => self.remote_tap(key),
            Press::Swipe(arrow) => self.send_pc_keys(&swipe(arrow, |key| self.pc_key_held(key))),
            Press::Mouse if self.remote_pointer_offered() => {
                self.toggle_remote_pointer();
                self.show_toast(tr(
                    "Mouse mode. Press Play/Pause three times to switch back.",
                ));
            }
            Press::Mouse => self.remote_tap(SPACE),
            Press::Held(held) => self.remote_held(held, window, pads),
            Press::Nothing => {}
        }
        if k.down {
            self.remote_keys.pointer_moved = false;
        }
        true
    }

    /// Play/Pause while the remote is the mouse in a stream that has the TV remote mode: three
    /// presses go back to it. One opens the Control Center, once no other follows. Under anything
    /// that keeps the mouse from the PC, it opens at once, as by default.
    pub(super) fn remote_pointer_press(
        &mut self,
        k: &SDL_KeyboardEvent,
        window: *mut SDL_Window,
    ) -> bool {
        if !self.remote_keys.on() || !self.remote_pointer_on() {
            return false;
        }
        if k.scancode == SDL_SCANCODE_ESCAPE && k.down {
            self.text_field.forget_chosen();
        }
        if k.scancode != SDL_SCANCODE_PAUSE || self.remote_pointer_block_reason(window).is_some() {
            return false;
        }
        if self.remote_keys.mouse_press(k.down, k.raw, Instant::now()) {
            self.toggle_remote_pointer();
            // Select may have been down.
            self.mouse_buttons_changed(window);
            self.remote_keys.pointer_moved = false;
            self.show_toast(tr("TV remote mode"));
        }
        true
    }

    /// Whether `key` is down on the PC. The event filter sends a paired keyboard's keys ahead of
    /// the main loop.
    fn pc_key_held(&self, key: u16) -> bool {
        self.keys_down.contains(&key) || self.direct_motion.is_sent_key_down(key)
    }

    fn remote_tap(&mut self, key: u16) {
        self.send_pc_keys(&tap(key, |key| self.pc_key_held(key)));
    }

    /// The remote is Nightjar's again: an arrow that is still held goes up on the PC now, as its
    /// own release may come to a menu or to tvOS's keyboard.
    pub(super) fn leave_remote_keys(&mut self) {
        for arrow in self.remote_keys.forget() {
            if self.needs_release(arrow) {
                self.send_pc_keys(&[(arrow, false, 0, 0)]);
            }
        }
    }

    /// Sends the small steps of a finger that slides over the clickpad, and its flicks that UIKit
    /// doesn't name.
    pub(super) fn remote_slide(&mut self, event: &SDL_Event) {
        if !self.remote_keys.on()
            || !crate::siri_remote::indirect_touch(event)
            || !self.remote_keys_go_out()
        {
            return;
        }
        // SAFETY: indirect_touch checks the SDL event variant.
        let finger = unsafe { event.tfinger };
        let steps = match self.remote_keys.finger(finger, Instant::now()) {
            Moved::Steps(0) => return,
            Moved::Steps(steps) => steps,
            Moved::Flick(arrow) => {
                self.send_pc_keys(&swipe(arrow, |key| self.pc_key_held(key)));
                self.remote_keys.pointer_moved = false;
                return;
            }
        };
        let key = if steps < 0 { F17 } else { F18 };
        let step = tap(key, |key| self.pc_key_held(key));
        self.send_pc_keys(&step.repeat(steps.unsigned_abs() as usize));
    }

    /// Whether the PC's resting pointer stays off the picture: until a mouse or a controller
    /// moves it.
    fn remote_hides_pointer(&self) -> bool {
        self.remote_keys.on() && !self.remote_pointer_on() && !self.remote_keys.pointer_moved
    }

    /// Acts on a button that is still held, and hides or shows the PC's pointer. tvOS's display
    /// link starts a pass at least ten times a second, so this needs no wake of its own.
    pub fn service_remote_keys(&mut self, window: *mut SDL_Window, pads: &mut Gamepads) {
        self.remote_keys
            .follow_mouse(self.direct_motion.mouse_motions());
        if self.cursor.remote_hides(self.remote_hides_pointer()) {
            self.needs_redraw = true;
        }
        if self.remote_keys.on()
            && self.remote_pointer_on()
            && !self.text_field.active()
            && self.remote_pointer_block_reason(window).is_none()
        {
            if self.remote_keys.no_third(Instant::now()) {
                self.toggle_menu(window, pads);
            }
            return;
        }
        if !self.remote_keys_go_out() {
            return self.leave_remote_keys();
        }
        if let Some(held) = self.remote_keys.held(Instant::now()) {
            self.remote_held(held, window, pads);
        }
    }

    fn remote_held(&mut self, held: Held, window: *mut SDL_Window, pads: &mut Gamepads) {
        match held {
            Held::Refresh => self.remote_tap(F5),
            Held::ControlCenter => self.toggle_menu(window, pads),
            Held::Home => {}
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

    /// No key is down on the PC.
    fn none(_: u16) -> bool {
        false
    }

    #[test]
    fn a_press_the_system_takes_does_nothing_but_let_go() {
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        let t = Instant::now();
        for key in [SDL_SCANCODE_RETURN, SDL_SCANCODE_ESCAPE, SDL_SCANCODE_PAUSE] {
            keys.press(key, true, BUTTON, t, none);
            assert_eq!(
                keys.press(key, false, REMOTE_CANCELED, t, none),
                Press::Nothing
            );
            assert_eq!(keys.held(t + HOLD), None);
        }
        keys.press(SDL_SCANCODE_UP, true, BUTTON, t, none);
        assert_eq!(
            keys.press(SDL_SCANCODE_UP, false, REMOTE_CANCELED, t, none),
            Press::Arrow(0x26, false)
        );
    }

    #[test]
    fn a_key_a_paired_keyboard_holds_stays_down() {
        assert_eq!(swipe(0x25, none).len(), 4);
        let with_shift = swipe(0x25, |key| key == LEFT_SHIFT);
        assert!(with_shift.iter().all(|(key, ..)| *key == 0x25));
        assert_eq!(with_shift.len(), 2);
        assert!(swipe(0x25, |key| key == 0x25).is_empty());
        assert_eq!(tap(ENTER, none).len(), 2);
        assert!(tap(ENTER, |key| key == ENTER).is_empty());

        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        let now = Instant::now();
        for down in [true, false] {
            assert_eq!(
                keys.press(SDL_SCANCODE_LEFT, down, BUTTON, now, |key| key == 0x25),
                Press::Nothing
            );
        }
    }

    #[test]
    fn the_mouse_brings_the_pointer_back_until_the_next_press() {
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        keys.follow_mouse(0);
        assert!(!keys.pointer_moved);
        keys.follow_mouse(3);
        assert!(keys.pointer_moved);
        keys.pointer_moved = false;
        keys.follow_mouse(3);
        // A press counted between the two reads.
        keys.follow_mouse(2);
        keys.follow_mouse(3);
        assert!(!keys.pointer_moved);
    }

    #[test]
    fn one_movement_is_a_swipe_or_a_slide() {
        let t = Instant::now();
        let late = t + SWIPE_TIME;
        let moved = |dx| finger(SDL_EVENT_FINGER_MOTION, dx, 0.0);
        // A flick: nothing before UIKit names it, nothing after.
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        keys.slide
            .handle(finger(SDL_EVENT_FINGER_DOWN, 0.0, 0.0), t);
        assert_eq!(keys.slide.handle(moved(0.3), t + SWIPE_TIME / 2), 0);
        assert_eq!(
            keys.press(SDL_SCANCODE_RIGHT, true, SWIPE, t, none),
            Press::Swipe(0x27)
        );
        assert_eq!(keys.slide.handle(moved(0.3), late), 0);
        // A slide that UIKit names a swipe later on goes on as a slide.
        keys.slide.stop();
        keys.slide
            .handle(finger(SDL_EVENT_FINGER_DOWN, 0.0, 0.0), t);
        assert_eq!(keys.slide.handle(moved(0.04), t), 0, "it came down");
        for at in [t, t + SWIPE_TIME / 2] {
            assert_eq!(keys.slide.handle(moved(0.1), at), 0);
        }
        assert_eq!(keys.slide.handle(moved(0.1), late), 1);
        assert_eq!(
            keys.press(SDL_SCANCODE_RIGHT, true, SWIPE, late, none),
            Press::Nothing
        );
        assert_eq!(keys.slide.handle(moved(0.025), late), 2);
    }

    /// Contacts from a log of an Apple TV: milliseconds since the finger went down, and how far it
    /// went, in thousandths of the clickpad.
    #[test]
    fn a_flick_after_a_rest_is_a_swipe_that_uikit_does_not_name() {
        let t = Instant::now();
        let slides = |keys: &mut RemoteKeys, turned: bool, events: &[(u64, i16, i16)]| {
            keys.finger(finger(SDL_EVENT_FINGER_DOWN, 0.0, 0.0), t);
            let mut did = Vec::new();
            for &(at, dx, dy) in events {
                let (dx, dy) = (f32::from(dx) / 1000.0, f32::from(dy) / 1000.0);
                let (dx, dy) = if turned { (dy, dx) } else { (dx, dy) };
                let moved = finger(SDL_EVENT_FINGER_MOTION, dx, dy);
                match keys.finger(moved, t + Duration::from_millis(at)) {
                    Moved::Steps(0) => {}
                    moved => did.push(moved),
                }
            }
            did
        };
        let left: &[_] = &[
            (802, -15, -6),
            (832, -63, 0),
            (847, -62, 0),
            (862, -42, 0),
            (878, -38, 0),
            (891, -68, 20),
            (907, -39, 24),
        ];
        // It trembles for a second first.
        let right: &[_] = &[
            (565, -19, -11),
            (611, -1, 0),
            (1284, -1, 0),
            (2066, 0, 4),
            (2157, 95, 4),
            (2170, 82, 24),
            (2186, 63, 17),
            (2201, 56, 13),
            (2231, 80, 22),
        ];
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        for (events, across, upright) in [(left, LEFT, UP), (right, RIGHT, DOWN)] {
            for (turned, arrow) in [(false, across), (true, upright)] {
                assert_eq!(
                    slides(&mut keys, turned, events),
                    [Moved::Flick(arrow)],
                    "one, and nothing after it"
                );
                // UIKit names it after all.
                assert_eq!(
                    keys.press(SDL_SCANCODE_RIGHT, true, SWIPE, t, none),
                    Press::Nothing
                );
            }
        }
        // Logged: one jump as the finger came down, and trembling until the flick.
        let after_a_jump: [(u16, &[_]); 5] = [
            (
                LEFT,
                &[
                    (913, -46, -6),
                    (957, -1, 0),
                    (988, -1, 0),
                    (1123, -1, 0),
                    (1170, -1, 0),
                    (1212, -1, 0),
                    (1288, -1, 0),
                    (1318, -1, 0),
                    (1378, -1, 0),
                    (1424, -2, 0),
                    (1438, -3, 0),
                    (1483, -31, 0),
                    (1527, -73, -2),
                    (1558, -177, -17),
                    (1573, -40, 0),
                ],
            ),
            (
                LEFT,
                &[
                    (450, -46, -4),
                    (509, -1, 0),
                    (524, -1, 0),
                    (569, -1, 0),
                    (582, -1, 0),
                    (614, -2, 0),
                    (629, -1, 0),
                    (644, -1, 0),
                    (660, -1, 0),
                    (674, -2, 0),
                    (717, -1, 0),
                    (733, -21, 0),
                    (750, -28, 0),
                    (779, -110, 0),
                    (794, -77, 0),
                    (809, -85, 0),
                ],
            ),
            (
                LEFT,
                &[
                    (611, -44, 7),
                    (864, -1, 0),
                    (895, -1, 0),
                    (931, -1, 0),
                    (939, -1, 0),
                    (971, -2, 0),
                    (986, -2, 0),
                    (1016, -13, 0),
                    (1030, -16, 0),
                    (1045, -28, 0),
                    (1060, -39, 0),
                    (1075, -65, -2),
                    (1090, -47, 0),
                    (1119, -108, 0),
                    (1135, -33, 0),
                ],
            ),
            (
                RIGHT,
                &[
                    (570, 13, 43),
                    (630, -2, 0),
                    (646, -1, 0),
                    (674, -1, 0),
                    (690, -1, 0),
                    (736, -1, 0),
                    (781, -1, 0),
                    (991, 19, 0),
                    (1006, 53, 0),
                    (1020, 85, 0),
                    (1035, 59, 15),
                    (1049, 47, 20),
                    (1095, 68, 30),
                ],
            ),
            (
                RIGHT,
                &[
                    (720, 39, 50),
                    (764, -1, 0),
                    (794, -1, 0),
                    (808, -1, 0),
                    (840, -1, 0),
                    (869, -1, 0),
                    (885, -1, 0),
                    (915, -1, 0),
                    (928, -1, 0),
                    (990, 16, 0),
                    (1004, 52, 0),
                    (1020, 68, -20),
                    (1048, 137, 0),
                    (1063, 46, 0),
                ],
            ),
        ];
        for (arrow, events) in after_a_jump {
            assert_eq!(slides(&mut keys, false, events), [Moved::Flick(arrow)]);
        }
        // A flick without a rest is UIKit's to name.
        let quick = [(47, 87, -9), (60, 66, -4), (92, 130, 0), (122, 95, 0)];
        assert_eq!(slides(&mut keys, false, &quick), []);
        assert_eq!(
            keys.press(SDL_SCANCODE_RIGHT, true, SWIPE, t, none),
            Press::Swipe(RIGHT)
        );
        // A slow slide that starts quickly.
        let slow = [
            (126, 30, 39),
            (156, 28, 0),
            (170, 20, 0),
            (186, 21, 0),
            (199, 21, 0),
            (245, 47, -9),
            (260, 16, -6),
            (291, 13, -6),
            (306, 13, -6),
            (320, 20, -7),
            (396, 17, 0),
            (441, 5, 0),
            (545, 24, 0),
        ];
        let did = slides(&mut keys, false, &slow);
        assert!(!did.is_empty());
        assert!(did.iter().all(|did| matches!(did, Moved::Steps(1..))));
    }

    /// A thumb rests on the clickpad most of the time: that is no part of its next movement.
    #[test]
    fn a_rest_before_a_flick_or_a_slide_does_not_count() {
        let ms = |ms| Duration::from_millis(ms);
        let moved = |dx| finger(SDL_EVENT_FINGER_MOTION, dx, 0.0);
        for trembling in [false, true] {
            let mut keys = RemoteKeys::start(true, Use::TvRemote);
            let mut t = Instant::now();
            keys.slide
                .handle(finger(SDL_EVENT_FINGER_DOWN, 0.0, 0.0), t);
            // It settles, then rests for two seconds.
            assert_eq!(keys.slide.handle(moved(0.03), t), 0);
            for i in 0..200 {
                t += ms(10);
                if trembling {
                    let dx = if i % 2 == 0 { 0.004 } else { -0.004 };
                    assert_eq!(keys.slide.handle(moved(dx), t), 0);
                }
            }
            // The flick, which UIKit names after a while.
            for _ in 0..10 {
                t += ms(10);
                assert_eq!(keys.slide.handle(moved(0.04), t), 0, "{trembling}");
            }
            assert_eq!(
                keys.press(SDL_SCANCODE_RIGHT, true, SWIPE, t, none),
                Press::Swipe(0x27)
            );

            // The same rest, then a slow slide: a tenth of the clickpad in a second.
            keys.slide
                .handle(finger(SDL_EVENT_FINGER_DOWN, 0.0, 0.0), t);
            assert_eq!(keys.slide.handle(moved(0.03), t), 0);
            t += ms(2000);
            let mut steps = 0;
            for i in 0..100 {
                t += ms(10);
                let now = keys.slide.handle(moved(0.001), t);
                assert!(i >= 25 || now == 0, "no step in the first quarter second");
                steps += now;
            }
            assert!((4..=6).contains(&steps), "{steps}");
        }
    }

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
            assert_eq!(
                keys.press(key, true, BUTTON, now, none),
                Press::Arrow(code, true)
            );
            assert_eq!(
                keys.press(key, false, BUTTON, now, none),
                Press::Arrow(code, false)
            );
            assert_eq!(keys.press(key, false, BUTTON, now, none), Press::Nothing);
        }
        assert!(keys.forget().is_empty());
        // Something opened over the stream with an arrow held: it is let go once.
        keys.press(SDL_SCANCODE_UP, true, BUTTON, now, none);
        assert_eq!(keys.forget(), [0x26]);
        assert!(keys.forget().is_empty());
        assert_eq!(
            keys.press(SDL_SCANCODE_UP, false, BUTTON, now, none),
            Press::Nothing
        );
        assert_eq!(
            keys.press(SDL_SCANCODE_A, true, BUTTON, now, none),
            Press::Nothing
        );
    }

    /// The passes are some milliseconds apart, and a button can come up between two of them.
    #[test]
    fn a_hold_that_ends_before_the_next_pass_is_no_tap() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        for (key, long) in [
            (SDL_SCANCODE_RETURN, Held::ControlCenter),
            (SDL_SCANCODE_ESCAPE, Held::Home),
            (SDL_SCANCODE_PAUSE, Held::Refresh),
        ] {
            let mut keys = RemoteKeys::start(true, Use::TvRemote);
            let mut press = |down, raw, at| keys.press(key, down, raw, t + ms(at), none);
            press(true, REMOTE_BUTTON, 0);
            assert_eq!(press(false, REMOTE_BUTTON, 505), Press::Held(long));
            press(true, REMOTE_BUTTON, 1000);
            assert_eq!(press(false, REMOTE_CANCELED, 1505), Press::Nothing);
            assert_eq!(keys.held(t + ms(2000)), None, "once for each press");
        }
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
            assert_eq!(keys.press(key, true, BUTTON, t, none), Press::Nothing);
            assert_eq!(keys.held(t + HOLD / 2), None);
            assert_eq!(keys.press(key, false, BUTTON, t, none), Press::Tap(tap));
            assert_eq!(keys.held(t + HOLD), None, "it was let go");

            assert_eq!(keys.press(key, true, BUTTON, t, none), Press::Nothing);
            assert_eq!(keys.held(t + HOLD), Some(long));
            assert_eq!(keys.held(t + HOLD * 2), None, "once for each press");
            assert_eq!(keys.press(key, false, BUTTON, t, none), Press::Nothing);

            // The press that closed the Control Center is not one for the PC.
            keys.press(key, true, BUTTON, t, none);
            keys.forget();
            assert_eq!(keys.press(key, false, BUTTON, t, none), Press::Nothing);
        }
    }

    #[test]
    fn the_third_quick_play_pause_is_the_mouse_and_the_app_gets_two() {
        let t = Instant::now();
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        let mut play = |at: u64| {
            let at = t + Duration::from_millis(at);
            keys.press(SDL_SCANCODE_PAUSE, true, BUTTON, at, none);
            keys.press(SDL_SCANCODE_PAUSE, false, BUTTON, at, none)
        };
        for (at, does) in [
            (0, Press::Tap(SPACE)),
            (300, Press::Tap(SPACE)),
            (600, Press::Mouse),
            (900, Press::Tap(SPACE)),
            (1200, Press::Tap(SPACE)),
            // Too late for a third: it is a first one.
            (1700, Press::Tap(SPACE)),
            (2000, Press::Tap(SPACE)),
            (2300, Press::Mouse),
        ] {
            assert_eq!(play(at), does, "{at}");
        }
    }

    /// Play/Pause goes down or up; true where that switches.
    fn play(keys: &mut RemoteKeys, mouse: bool, down: bool, raw: u16, at: Instant) -> bool {
        if mouse {
            keys.mouse_press(down, raw, at)
        } else {
            keys.press(SDL_SCANCODE_PAUSE, down, raw, at, none) == Press::Mouse
        }
    }

    #[test]
    fn three_complete_presses_in_a_row_switch_and_anything_else_starts_over() {
        type Between = fn(&mut RemoteKeys, bool, Instant);
        let ms = Duration::from_millis;
        let cases: [(&str, bool, Between); 9] = [
            ("nothing", true, |_, _, _| {}),
            ("a cancelled press", false, |keys, mouse, t| {
                play(keys, mouse, true, BUTTON, t);
                play(keys, mouse, false, REMOTE_CANCELED, t);
            }),
            ("a hold", false, |keys, mouse, t| {
                play(keys, mouse, true, BUTTON, t - HOLD);
                play(keys, mouse, false, BUTTON, t);
            }),
            ("a hold that did something", false, |keys, mouse, t| {
                play(keys, mouse, true, BUTTON, t - HOLD);
                keys.held(t);
                play(keys, mouse, false, BUTTON, t);
            }),
            // Select as the mouse, a paired keyboard, the PC's input taken away.
            ("another input", false, |keys, _, _| keys.start_over()),
            // The menu, the curtain, an overlay, tvOS's keyboard, the focus, the background.
            ("the remote left the PC", false, |keys, _, _| {
                keys.forget();
            }),
            ("Select", false, |keys, _, t| {
                keys.press(SDL_SCANCODE_RETURN, true, BUTTON, t, none);
                keys.press(SDL_SCANCODE_RETURN, false, BUTTON, t, none);
            }),
            ("an arrow", false, |keys, _, t| {
                keys.press(SDL_SCANCODE_UP, true, BUTTON, t, none);
            }),
            ("a swipe", false, |keys, _, t| {
                keys.press(SDL_SCANCODE_UP, true, SWIPE, t, none);
            }),
        ];
        for mouse in [false, true] {
            for (what, switches, between) in cases {
                let t = Instant::now() + ms(1000);
                let mut keys = RemoteKeys::start(true, Use::TvRemote);
                for at in [t, t + ms(150)] {
                    assert!(!play(&mut keys, mouse, true, BUTTON, at));
                    assert!(!play(&mut keys, mouse, false, BUTTON, at));
                }
                between(&mut keys, mouse, t + ms(200));
                if !switches {
                    assert!(
                        !keys.no_third(t + AGAIN * 4),
                        "{what}: no Control Center later"
                    );
                }
                play(&mut keys, mouse, true, BUTTON, t + ms(300));
                assert_eq!(
                    play(&mut keys, mouse, false, BUTTON, t + ms(300)),
                    switches,
                    "{what}, mouse: {mouse}"
                );
            }
        }
    }

    #[test]
    fn a_press_of_the_mouse_opens_the_control_center_once_no_other_follows() {
        let t = Instant::now();
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        assert!(!keys.no_third(t));
        play(&mut keys, true, true, BUTTON, t);
        assert!(!keys.no_third(t + AGAIN), "it is still down");
        play(&mut keys, true, false, BUTTON, t);
        assert!(!keys.no_third(t + AGAIN / 2));
        // The next one is down as the time is over.
        play(&mut keys, true, true, BUTTON, t + AGAIN / 2);
        assert!(!keys.no_third(t + AGAIN));
        play(&mut keys, true, false, BUTTON, t + AGAIN);
        assert!(!keys.no_third(t + AGAIN));
        assert!(keys.no_third(t + AGAIN * 2));
        assert!(!keys.no_third(t + AGAIN * 3), "once");

        // A release without its press: that one was for the menu.
        play(&mut keys, true, false, BUTTON, t);
        assert!(!keys.no_third(t + AGAIN));
        // The third switched: nothing is left.
        for third in [false, false, true] {
            play(&mut keys, true, true, BUTTON, t);
            assert_eq!(play(&mut keys, true, false, BUTTON, t), third);
        }
        assert!(!keys.no_third(t + AGAIN));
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
            assert_eq!(keys.press(key, true, SWIPE, t, none), Press::Swipe(code));
            assert_eq!(keys.press(key, false, SWIPE, t, none), Press::Nothing);
        }
    }

    #[test]
    fn letting_go_of_one_button_leaves_the_other_waiting() {
        let mut keys = RemoteKeys::start(true, Use::TvRemote);
        let t = Instant::now();
        keys.press(SDL_SCANCODE_RETURN, true, BUTTON, t, none);
        keys.press(SDL_SCANCODE_PAUSE, true, BUTTON, t, none);
        assert_eq!(
            keys.press(SDL_SCANCODE_RETURN, false, BUTTON, t, none),
            Press::Nothing
        );
        assert_eq!(
            keys.press(SDL_SCANCODE_PAUSE, false, BUTTON, t, none),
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
        let t = Instant::now();
        let late = t + SWIPE_TIME;
        let moved = |dx, dy| finger(SDL_EVENT_FINGER_MOTION, dx, dy);
        assert_eq!(slide.handle(moved(0.5, 0.0), late), 0, "no finger is down");
        slide.handle(finger(SDL_EVENT_FINGER_DOWN, 0.0, 0.0), t);
        assert_eq!(slide.handle(moved(0.04, 0.0), t), 0, "it came down");
        for at in [t, t + SWIPE_TIME / 2] {
            assert_eq!(slide.handle(moved(0.02, 0.0), at), 0, "too soon");
        }
        assert_eq!(slide.handle(moved(0.005, 0.0), late), 0, "too short");
        assert_eq!(slide.handle(moved(0.01, 0.0), late), 1);
        assert_eq!(slide.handle(moved(0.025, 0.0), late), 2);
        assert_eq!(
            slide.handle(moved(0.0075, 0.0), late),
            1,
            "the rest is kept"
        );
        assert_eq!(slide.handle(moved(-0.025, 0.0), late), -2);
        assert_eq!(slide.handle(moved(0.9, 0.0), late), SLIDE_MOST);
        slide.stop();
        assert_eq!(slide.handle(moved(0.5, 0.0), late), 0, "a click ends it");

        slide.handle(finger(SDL_EVENT_FINGER_DOWN, 0.0, 0.0), t);
        for at in [t, t + SWIPE_TIME / 2, late] {
            assert_eq!(slide.handle(moved(0.1, 0.2), at), 0, "a swipe down");
        }
        slide.handle(finger(SDL_EVENT_FINGER_UP, 0.0, 0.0), t);
        assert_eq!(slide.handle(moved(0.5, 0.0), late), 0);
    }
}
