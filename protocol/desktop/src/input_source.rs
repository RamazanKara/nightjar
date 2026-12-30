//! SDL event classification into [`InputSource`], delegating pure button/hint logic to
//! `nightjar-desktop-ui::input_source`.

use nightjar_desktop_config::pads_view::PadBrand;
use nightjar_desktop_ui::glyphs::Style;
pub use nightjar_desktop_ui::input_source::{InputSource, STICK_HELD};
use sdl3_sys::everything::*;

fn brand_of_sdl_type(kind: SDL_GamepadType) -> PadBrand {
    match kind {
        SDL_GAMEPAD_TYPE_PS3 | SDL_GAMEPAD_TYPE_PS4 | SDL_GAMEPAD_TYPE_PS5 => PadBrand::PlayStation,
        SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO
        | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT
        | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT
        | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR => PadBrand::Nintendo,
        _ => PadBrand::Xbox,
    }
}

/// What this event says of the device in the hand; `None` when it says nothing. `real_pad` gives
/// the type of a gamepad that is a real pad, with a stick.
pub fn of(
    event: &SDL_Event,
    real_pad: impl Fn(SDL_JoystickID) -> Option<SDL_GamepadType>,
) -> Option<InputSource> {
    of_on(cfg!(target_os = "tvos"), event, real_pad)
}

/// [`of`], told whether this is an Apple TV.
fn of_on(
    apple_tv: bool,
    event: &SDL_Event,
    real_pad: impl Fn(SDL_JoystickID) -> Option<SDL_GamepadType>,
) -> Option<InputSource> {
    let pad =
        |id| real_pad(id).map(|kind| InputSource::Pad(Style::of_brands([brand_of_sdl_type(kind)])));
    // SAFETY: union members read by event type.
    unsafe {
        match SDL_EventType(event.r#type) {
            // An Apple TV's Siri Remote presses come as keys of SDL's global keyboard (id 0); a
            // keyboard paired with it has an id of its own.
            SDL_EVENT_KEY_DOWN if apple_tv && event.key.which == SDL_KeyboardID(0) => {
                Some(InputSource::Remote)
            }
            SDL_EVENT_KEY_DOWN => Some(InputSource::Keyboard),
            // An Apple TV has no touch screen: a finger is on the remote's clickpad, before every swipe
            // and press. Taken for a touch, it hid the button hints and resized Home until the key.
            SDL_EVENT_FINGER_DOWN if apple_tv => None,
            SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_WHEEL | SDL_EVENT_FINGER_DOWN => {
                Some(InputSource::None)
            }
            SDL_EVENT_MOUSE_MOTION if event.motion.xrel != 0.0 || event.motion.yrel != 0.0 => {
                Some(InputSource::None)
            }
            SDL_EVENT_GAMEPAD_BUTTON_DOWN => pad(event.gbutton.which),
            SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                let stick = matches!(
                    SDL_GamepadAxis(i32::from(event.gaxis.axis)),
                    SDL_GAMEPAD_AXIS_LEFTX | SDL_GAMEPAD_AXIS_LEFTY
                );
                (stick && i32::from(event.gaxis.value).abs() > STICK_HELD)
                    .then(|| pad(event.gaxis.which))
                    .flatten()
            }
            _ => None,
        }
    }
}

/// Whether this event is a finger on a touch screen (`direct` says which are) or another device's;
/// `None` when it says nothing. [`InputSource`] has one name for a finger and a mouse. A pointer that
/// only moves says nothing either: Windows moves its own after a touch.
pub fn finger(event: &SDL_Event, direct: impl Fn(SDL_TouchID) -> bool) -> Option<bool> {
    // SAFETY: union members read by event type.
    let mouse = unsafe {
        match SDL_EventType(event.r#type) {
            SDL_EVENT_FINGER_DOWN => return direct(event.tfinger.touchID).then_some(true),
            SDL_EVENT_KEY_DOWN | SDL_EVENT_GAMEPAD_BUTTON_DOWN => return Some(false),
            SDL_EVENT_MOUSE_BUTTON_DOWN => event.button.which,
            SDL_EVENT_MOUSE_WHEEL => event.wheel.which,
            _ => return None,
        }
    };
    // SDL makes a mouse of the first finger and of a pen.
    (!matches!(mouse, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID)).then_some(false)
}

/// Whether this event puts a finger, a pen, a controller or a remote in the player's hand (`true`)
/// or a mouse or a real keyboard (`false`); `None` when it says neither. `gamescope` makes a mouse
/// of its touch screen and trackpads, so a click says nothing there.
pub fn by_hand(
    event: &SDL_Event,
    real_pad: impl Fn(SDL_JoystickID) -> Option<SDL_GamepadType>,
    direct: impl Fn(SDL_TouchID) -> bool,
    gamescope: bool,
) -> Option<bool> {
    // SAFETY: reading the event type.
    match SDL_EventType(unsafe { event.r#type }) {
        SDL_EVENT_PEN_DOWN => Some(true),
        SDL_EVENT_KEY_DOWN | SDL_EVENT_GAMEPAD_BUTTON_DOWN => {
            of(event, real_pad).map(|source| source != InputSource::Keyboard)
        }
        SDL_EVENT_FINGER_DOWN => finger(event, direct),
        // A wheel turn is no click.
        SDL_EVENT_MOUSE_BUTTON_DOWN if !gamescope => finger(event, direct),
        _ => None,
    }
}

/// The same for what started a stream, before any event of its own.
pub fn starts_by_hand(source: InputSource, finger: bool, gamescope: bool) -> bool {
    match source {
        InputSource::Pad(_) | InputSource::Remote => true,
        InputSource::Keyboard => false,
        InputSource::None => finger || gamescope,
    }
}

/// Whether `touch` is a touch screen, not a touchpad.
pub fn is_touch_screen(touch: SDL_TouchID) -> bool {
    // SAFETY: a query on the main thread; an unknown device has no type.
    unsafe { SDL_GetTouchDeviceType(touch) == SDL_TOUCH_DEVICE_DIRECT }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_desktop_ui::glyphs::{self, Piece};

    fn event(kind: SDL_EventType) -> SDL_Event {
        // SAFETY: SDL_Event is plain data, and all zeroes is a valid one.
        let mut event: SDL_Event = unsafe { std::mem::zeroed() };
        event.r#type = kind.0;
        event
    }

    fn sony(_: SDL_JoystickID) -> Option<SDL_GamepadType> {
        Some(SDL_GAMEPAD_TYPE_PS5)
    }

    fn no_stick(_: SDL_JoystickID) -> Option<SDL_GamepadType> {
        None
    }

    #[test]
    fn a_finger_is_told_from_the_mouse_sdl_makes_of_it() {
        let screen = |_| true;
        let touch = event(SDL_EVENT_FINGER_DOWN);
        assert_eq!(finger(&touch, screen), Some(true));
        assert_eq!(finger(&touch, |_| false), None, "a touchpad");
        let mut mouse = event(SDL_EVENT_MOUSE_BUTTON_DOWN);
        assert_eq!(finger(&mouse, screen), Some(false));
        mouse.button.which = SDL_TOUCH_MOUSEID;
        assert_eq!(finger(&mouse, screen), None);
        assert_eq!(finger(&event(SDL_EVENT_KEY_DOWN), screen), Some(false));
        assert_eq!(finger(&event(SDL_EVENT_MOUSE_MOTION), screen), None);
        assert_eq!(finger(&event(SDL_EVENT_FINGER_UP), screen), None);
    }

    #[test]
    fn a_hand_is_told_from_a_mouse_and_a_keyboard() {
        let screen = |_| true;
        let says = |event: &SDL_Event, gamescope| by_hand(event, sony, screen, gamescope);
        assert_eq!(says(&event(SDL_EVENT_FINGER_DOWN), false), Some(true));
        assert_eq!(says(&event(SDL_EVENT_PEN_DOWN), false), Some(true));
        assert_eq!(
            says(&event(SDL_EVENT_GAMEPAD_BUTTON_DOWN), false),
            Some(true)
        );
        let mut key = event(SDL_EVENT_KEY_DOWN);
        key.key.which = SDL_KeyboardID(1);
        assert_eq!(says(&key, false), Some(false));
        assert_eq!(says(&key, true), Some(false));
        let mut click = event(SDL_EVENT_MOUSE_BUTTON_DOWN);
        assert_eq!(says(&click, false), Some(false));
        assert_eq!(says(&click, true), None, "a tap, under gamescope");
        click.button.which = SDL_TOUCH_MOUSEID;
        assert_eq!(says(&click, false), None, "the finger said it");
        assert_eq!(says(&event(SDL_EVENT_MOUSE_MOTION), false), None);
        assert_eq!(says(&event(SDL_EVENT_MOUSE_WHEEL), false), None);

        assert!(starts_by_hand(
            InputSource::Pad(Style::PlayStation),
            false,
            false
        ));
        assert!(starts_by_hand(InputSource::None, true, false), "a tap");
        assert!(!starts_by_hand(InputSource::None, false, false), "a click");
        assert!(!starts_by_hand(InputSource::Keyboard, false, true));
        assert!(starts_by_hand(InputSource::None, false, true), "gamescope");
    }

    #[test]
    fn each_device_says_what_it_is() {
        let mut key = event(SDL_EVENT_KEY_DOWN);
        let global = if cfg!(target_os = "tvos") {
            InputSource::Remote
        } else {
            InputSource::Keyboard
        };
        assert_eq!(of(&key, sony), Some(global));
        key.key.which = SDL_KeyboardID(1);
        assert_eq!(of(&key, sony), Some(InputSource::Keyboard));
        assert_eq!(
            of(&event(SDL_EVENT_MOUSE_BUTTON_DOWN), sony),
            Some(InputSource::None)
        );
        assert_eq!(
            of(&event(SDL_EVENT_MOUSE_WHEEL), sony),
            Some(InputSource::None)
        );
        assert_eq!(
            of(&event(SDL_EVENT_GAMEPAD_BUTTON_DOWN), sony),
            Some(InputSource::Pad(Style::PlayStation))
        );
        assert_eq!(
            of(&event(SDL_EVENT_WINDOW_RESIZED), sony),
            None,
            "a window event says nothing"
        );
    }

    #[test]
    fn a_finger_on_an_apple_tvs_remote_changes_no_device() {
        let (finger, key) = (event(SDL_EVENT_FINGER_DOWN), event(SDL_EVENT_KEY_DOWN));
        assert_eq!(of_on(true, &finger, sony), None);
        assert_eq!(of_on(true, &key, sony), Some(InputSource::Remote));
        let click = event(SDL_EVENT_MOUSE_BUTTON_DOWN);
        assert_eq!(of_on(true, &click, sony), Some(InputSource::None));
        assert_eq!(
            of_on(false, &finger, sony),
            Some(InputSource::None),
            "a touch screen"
        );
    }

    #[test]
    fn a_mouse_that_did_not_move_says_nothing() {
        let mut still = event(SDL_EVENT_MOUSE_MOTION);
        assert_eq!(of(&still, sony), None);
        still.motion.xrel = 3.0;
        assert_eq!(of(&still, sony), Some(InputSource::None));
    }

    #[test]
    fn a_device_with_no_stick_is_no_pad() {
        assert_eq!(of(&event(SDL_EVENT_GAMEPAD_BUTTON_DOWN), no_stick), None);
    }

    #[test]
    fn a_drifting_stick_says_nothing() {
        let mut stick = event(SDL_EVENT_GAMEPAD_AXIS_MOTION);
        stick.gaxis.axis = SDL_GAMEPAD_AXIS_LEFTX.0 as u8;
        stick.gaxis.value = 9000;
        assert_eq!(of(&stick, sony), None, "at rest it drifts");
        stick.gaxis.value = -30000;
        assert_eq!(of(&stick, sony), Some(InputSource::Pad(Style::PlayStation)));
        stick.gaxis.axis = SDL_GAMEPAD_AXIS_LEFT_TRIGGER.0 as u8;
        assert_eq!(of(&stick, sony), None, "a trigger moves no focus");
    }

    #[test]
    fn the_hints_name_what_the_buttons_really_do() {
        let word = |pieces: Vec<Piece>| match pieces.as_slice() {
            [Piece::Face(name)] => (*name).to_owned(),
            other => panic!("one face button: {other:?}"),
        };
        assert_eq!(word(InputSource::Pad(Style::Xbox).go(false)), "A");
        assert_eq!(word(InputSource::Pad(Style::Xbox).more(false)), "Y");
        assert_eq!(
            word(InputSource::Pad(Style::Xbox).go(true)),
            "B",
            "the Nintendo layout setting trades them"
        );
        assert_eq!(
            glyphs::spoken(&InputSource::Keyboard.go(false)),
            if cfg!(any(
                target_os = "macos",
                target_os = "ios",
                target_os = "tvos"
            )) {
                "Return"
            } else {
                "Enter"
            }
        );
        assert_eq!(glyphs::spoken(&InputSource::Keyboard.more(false)), "F");
        assert!(InputSource::None.go(false).is_empty() && InputSource::None.more(false).is_empty());
    }
}
