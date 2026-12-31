use std::sync::mpsc::{Receiver, channel};

use super::*;
use crate::gamepad::{Gamepads, describe};
use nightjar_core::input::packets::capability;

fn all(orders: &Receiver<Levels>) -> Vec<Levels> {
    orders.try_iter().collect()
}

fn levels(grips: (u16, u16), triggers: (u16, u16)) -> Levels {
    Levels { grips, triggers }
}

/// The controllers whose triggers SDL leaves out on Windows, by what SDL says of them.
#[test]
fn only_xbox_one_and_series_controllers_over_xinput_need_help() {
    assert!(sdl_leaves_out(b'x', SDL_GAMEPAD_TYPE_XBOXONE, false));
    assert!(!sdl_leaves_out(b'x', SDL_GAMEPAD_TYPE_XBOX360, false));
    assert!(!sdl_leaves_out(b'x', SDL_GAMEPAD_TYPE_XBOXONE, true));
    assert!(!sdl_leaves_out(b'h', SDL_GAMEPAD_TYPE_XBOXONE, false));
    assert_eq!(player_in("XInput#2"), Some(2));
    assert_eq!(player_in(r"\\?\HID#VID_045E&PID_0B12"), None);
}

/// Rubylight#518: the host hears of the trigger motors, and its trigger rumble reaches them on a
/// controller whose triggers SDL can't run (`SDL_RumbleGamepadTriggers` fails, as over XInput).
#[test]
fn the_hosts_trigger_rumble_reaches_a_controller_sdl_reads_through_xinput() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        let id = SDL_AttachVirtualJoystick(&desc);
        assert_ne!(id.0, 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        assert_eq!(describe(&pads.pads[0]).2 & capability::TRIGGER_RUMBLE, 0);

        let (orders, inbox) = channel();
        pads.pads[0].trigger_motors = Some(TriggerMotors::new(orders));
        assert_ne!(describe(&pads.pads[0]).2 & capability::TRIGGER_RUMBLE, 0);

        pads.rumble(0, 7, 8);
        assert_eq!(all(&inbox), [], "ordinary rumble stays with SDL");
        pads.rumble_triggers(0, 100, 200);
        assert_eq!(all(&inbox), [levels((7, 8), (100, 200))]);

        pads.stop_rumble();
        assert_eq!(all(&inbox).last(), Some(&Levels::default()), "a menu opens");
        pads.rumble_triggers(0, 100, 200);
        pads.reset();
        assert_eq!(all(&inbox).last(), Some(&Levels::default()), "it ends");

        pads.removed(id);
        assert!(inbox.recv().is_err(), "the thread ends with the controller");
        assert!(SDL_DetachVirtualJoystick(id));
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// Windows.Gaming.Input sets all four motors at once, so none it started may be left running.
#[test]
fn grips_follow_until_everything_is_still() {
    let (orders, inbox) = channel();
    let motors = TriggerMotors::new(orders);
    motors.triggers(0, 0);
    motors.grips(5, 6);
    motors.grips(0, 0);
    assert_eq!(all(&inbox), []);

    motors.triggers(1, 2);
    motors.triggers(1, 2);
    motors.grips(5, 6);
    motors.triggers(0, 0);
    motors.grips(3, 4);
    motors.grips(0, 0);
    assert_eq!(
        all(&inbox),
        [
            levels((0, 0), (1, 2)),
            levels((5, 6), (1, 2)),
            levels((5, 6), (0, 0)),
            levels((3, 4), (0, 0)),
            levels((0, 0), (0, 0)),
        ]
    );
    motors.grips(9, 9);
    assert_eq!(all(&inbox), [], "SDL's alone again");
}

#[test]
fn with_several_controllers_only_a_certain_one_shakes() {
    let still = Held::default();
    let pressed = Held {
        buttons: 0x1000,
        ..still
    };
    let drifting = Held {
        axes: [0.0, 0.0, 0.031, -0.02, 0.0, 0.0],
        ..still
    };
    assert_eq!(the_one(&pressed, &[still, pressed]), Some(1));
    assert_eq!(the_one(&drifting, &[drifting, still]), Some(0));
    assert_eq!(the_one(&still, &[still, still]), None);
    assert_eq!(the_one(&pressed, &[still, drifting]), None);
}
