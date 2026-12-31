//! SDL virtual gamepad tests for round-trip input, rumble, quit combos, Guide hold, and Back-as-Guide.

use nightjar_core::input::packets::{button, capability};

use super::*;

static RUMBLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static TRIGGERS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

unsafe extern "C" fn record_rumble(_: *mut std::ffi::c_void, low: u16, high: u16) -> bool {
    RUMBLE.store(
        (u32::from(low) << 16) | u32::from(high),
        std::sync::atomic::Ordering::SeqCst,
    );
    true
}

unsafe extern "C" fn record_triggers(_: *mut std::ffi::c_void, left: u16, right: u16) -> bool {
    TRIGGERS.store(
        (u32::from(left) << 16) | u32::from(right),
        std::sync::atomic::Ordering::SeqCst,
    );
    true
}

/// A standard SDL virtual gamepad.
fn pad_desc() -> SDL_VirtualJoystickDesc {
    // SAFETY: all zero is SDL's empty descriptor.
    let mut desc: SDL_VirtualJoystickDesc = unsafe { std::mem::zeroed() };
    desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
    desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
    desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
    desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
    desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
    desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
    desc.name = c"Nightjar test pad".as_ptr();
    desc
}

fn input_queue() -> InputQueue {
    InputQueue::new(&nightjar_core::control::HostCapabilities {
        app_version: [7, 1, 431, -1],
        feature_flags: 0x03,
        ..Default::default()
    })
}

fn press_button(
    pads: &mut Gamepads,
    queue: &mut InputQueue,
    id: SDL_JoystickID,
    button: i32,
    down: bool,
) -> Option<Action> {
    let event = SDL_Event {
        gbutton: SDL_GamepadButtonEvent {
            r#type: if down {
                SDL_EVENT_GAMEPAD_BUTTON_DOWN
            } else {
                SDL_EVENT_GAMEPAD_BUTTON_UP
            },
            which: id,
            button: button as u8,
            down,
            ..Default::default()
        },
    };
    pads.handle(&event, queue)
}

/// The buttons of `mask`, shoulders first so Start+Select alone (the built-in menu chord) is never
/// all that is held.
fn shoulders_first(mask: u32) -> Vec<i32> {
    let mut buttons: Vec<i32> = (0..32).filter(|b| mask & 1 << b != 0).collect();
    buttons.sort_by_key(|b| {
        ![
            SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0,
            SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER.0,
        ]
        .contains(b)
    });
    buttons
}

/// An SDL virtual gamepad: arrival, a button press and stick motion reach the host's
/// input queue, and the host's rumble reaches the device.
#[test]
fn virtual_gamepad_round_trip() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc = pad_desc();
        desc.Rumble = Some(record_rumble);
        desc.RumbleTriggers = Some(record_triggers);
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());

        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        assert_eq!(pads.pads.len(), 1, "{}", crate::sdl::error());
        let mut queue = input_queue();
        let before = queue.len();
        pads.announce_all(&mut queue);
        assert!(queue.len() > before, "arrival queued");

        let joystick = SDL_GetGamepadJoystick(pads.pads[0].handle);
        SDL_SetJoystickVirtualButton(joystick, SDL_GAMEPAD_BUTTON_SOUTH.0, true);
        SDL_SetJoystickVirtualAxis(joystick, SDL_GAMEPAD_AXIS_LEFTY.0, -32768);
        SDL_UpdateJoysticks();
        let queued = queue.len();
        let mut event: SDL_Event = std::mem::zeroed();
        while SDL_PollEvent(&mut event) {
            pads.handle(&event, &mut queue);
        }
        assert_eq!(pads.pads[0].buttons, button::A);
        assert_eq!(
            pads.pads[0].ls.1, 32767,
            "stick up is positive for the host"
        );
        assert!(queue.len() > queued, "controller state queued");

        pads.pads[0].mapping.buttons[0] = Some(button::X);
        pads.pads[0].mapping.buttons[1] = Some(button::X);
        SDL_SetJoystickVirtualButton(joystick, SDL_GAMEPAD_BUTTON_EAST.0, true);
        SDL_UpdateJoysticks();
        while SDL_PollEvent(&mut event) {
            pads.handle(&event, &mut queue);
        }
        assert_eq!(pads.pads[0].buttons, button::X);
        SDL_SetJoystickVirtualButton(joystick, SDL_GAMEPAD_BUTTON_SOUTH.0, false);
        SDL_UpdateJoysticks();
        while SDL_PollEvent(&mut event) {
            pads.handle(&event, &mut queue);
        }
        assert_eq!(
            pads.pads[0].buttons,
            button::X,
            "a second physical button still holds the target"
        );
        SDL_SetJoystickVirtualButton(joystick, SDL_GAMEPAD_BUTTON_EAST.0, false);
        SDL_UpdateJoysticks();
        while SDL_PollEvent(&mut event) {
            pads.handle(&event, &mut queue);
        }
        assert_eq!(pads.pads[0].buttons, 0);

        pads.rumble(0, 0x1234, 0x5678);
        assert_eq!(
            RUMBLE.load(std::sync::atomic::Ordering::SeqCst),
            0x1234_5678
        );
        // A feel reaches the motors through its curve: Strong lifts a weak level and keeps full
        // strength, Subtle caps it.
        pads.rumble_feel = nightjar_policy::rumble::RumbleFeel::Strong;
        pads.rumble(0, 0x1000, 0xFFFF);
        let strong = RUMBLE.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            strong >> 16,
            u32::from(nightjar_policy::rumble::shape(
                0x1000,
                nightjar_policy::rumble::RumbleFeel::Strong
            ))
        );
        assert!(strong >> 16 > 0x1000, "Strong lifts a weak level");
        assert_eq!(strong & 0xFFFF, 0xFFFF);
        pads.rumble_feel = nightjar_policy::rumble::RumbleFeel::Subtle;
        pads.rumble(0, 0xFFFF, 0xFFFF);
        assert_eq!(
            RUMBLE.load(std::sync::atomic::Ordering::SeqCst),
            (39_321 << 16) | 39_321
        );
        pads.rumble_feel = nightjar_policy::rumble::RumbleFeel::Standard;
        pads.rumble(0, 0x1234, 0x5678);
        assert_eq!(
            RUMBLE.load(std::sync::atomic::Ordering::SeqCst),
            0x1234_5678
        );
        pads.rumble_feel = nightjar_policy::rumble::RumbleFeel::Off;
        pads.rumble(0, 0x4321, 0x8765);
        assert_eq!(
            RUMBLE.load(std::sync::atomic::Ordering::SeqCst),
            0x1234_5678
        );
        pads.rumble(0, 0, 0);
        assert_eq!(
            RUMBLE.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a stop reaches the motors even with vibration turned off"
        );

        // A pad with trigger motors tells the host so, and the host's trigger
        // rumble (0x5500) reaches SDL's own trigger call, not the grip motors.
        assert_ne!(
            describe(&pads.pads[0]).2 & capability::TRIGGER_RUMBLE,
            0,
            "the pad's arrival says it has trigger rumble"
        );
        pads.rumble_feel = nightjar_policy::rumble::RumbleFeel::Standard;
        pads.rumble_triggers(0, 0x1234, 0x5678);
        assert_eq!(
            TRIGGERS.load(std::sync::atomic::Ordering::SeqCst),
            0x1234_5678
        );
        pads.rumble_feel = nightjar_policy::rumble::RumbleFeel::Off;
        pads.rumble_triggers(0, 0x4321, 0x8765);
        assert_eq!(
            TRIGGERS.load(std::sync::atomic::Ordering::SeqCst),
            0x1234_5678,
            "Turn off vibration stops trigger rumble too"
        );
        pads.rumble_triggers(0, 0, 0);
        assert_eq!(
            TRIGGERS.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "a trigger stop still goes through with vibration turned off"
        );
        pads.rumble_feel = nightjar_policy::rumble::RumbleFeel::Standard;

        pads.release(&mut queue);
        assert_eq!(pads.pads[0].buttons, 0);
        assert_eq!(pads.pads[0].ls, (0, 0));
        pads.pads[0].mapping.buttons[SDL_GAMEPAD_BUTTON_START.0 as usize] = Some(0);
        pads.pads[0].mapping.buttons[SDL_GAMEPAD_BUTTON_BACK.0 as usize] = Some(0);
        SDL_SetJoystickVirtualButton(joystick, SDL_GAMEPAD_BUTTON_START.0, true);
        SDL_SetJoystickVirtualButton(joystick, SDL_GAMEPAD_BUTTON_BACK.0, true);
        SDL_UpdateJoysticks();
        let mut menu = false;
        while SDL_PollEvent(&mut event) {
            menu |= pads.handle(&event, &mut queue) == Some(Action::Menu);
        }
        assert!(menu);
        assert_eq!(pads.pads[0].buttons, 0);
        pads.back_opens_menu = true;
        let event = SDL_Event {
            gbutton: SDL_GamepadButtonEvent {
                r#type: SDL_EVENT_GAMEPAD_BUTTON_DOWN,
                which: id,
                button: SDL_GAMEPAD_BUTTON_BACK.0 as u8,
                down: true,
                ..Default::default()
            },
        };
        assert_eq!(pads.handle(&event, &mut queue), Some(Action::Menu));
        assert_eq!(pads.pads[0].buttons, 0);

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// On an iPhone or iPad a short press of the home button is for the Home Screen and the PC never has
/// it. A hold still opens the menu, and a chord or another device's press is the PC's.
#[test]
fn a_short_home_button_press_is_for_the_home_screen() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let desc = pad_desc();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        let mut queue = input_queue();
        pads.announce_all(&mut queue);
        let hold = std::time::Duration::from_secs(1);
        pads.guide_hold = Some(hold);
        pads.guide_goes_home = true;
        let home = SDL_GAMEPAD_BUTTON_GUIDE.0;

        let queued = queue.len();
        press_button(&mut pads, &mut queue, id, home, true);
        assert!(!pads.take_home_press(), "not before it is let go");
        press_button(&mut pads, &mut queue, id, home, false);
        assert_eq!(queue.len(), queued, "the PC never has it");
        assert!(pads.take_home_press());
        assert!(!pads.take_home_press(), "once");

        press_button(&mut pads, &mut queue, id, home, true);
        assert!(pads.guide_tick(std::time::Instant::now() + hold, &mut queue));
        press_button(&mut pads, &mut queue, id, home, false);
        assert!(!pads.take_home_press(), "a hold is the menu's");

        let south = SDL_GAMEPAD_BUTTON_SOUTH.0;
        for (button, down) in [(home, true), (south, true), (south, false), (home, false)] {
            press_button(&mut pads, &mut queue, id, button, down);
        }
        assert!(!pads.take_home_press(), "a chord is the PC's");

        pads.guide_goes_home = false;
        press_button(&mut pads, &mut queue, id, home, true);
        press_button(&mut pads, &mut queue, id, home, false);
        assert!(!pads.take_home_press());
        assert_eq!(pads.pads[0].buttons, button::SPECIAL, "the PC's elsewhere");

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// A chord the host may claim (its menu opens on L3+R3 held by default, and the chord can
/// change) is ordinary input here: both stick clicks reach the host for as long as they are
/// held, and no Nightjar action comes of it.
#[test]
fn stick_clicks_held_together_reach_the_host_and_are_no_action() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let desc = pad_desc();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        let mut queue = input_queue();
        pads.announce_all(&mut queue);
        let joystick = SDL_GetGamepadJoystick(pads.pads[0].handle);
        let mut event: SDL_Event = std::mem::zeroed();
        for stick in [
            SDL_GAMEPAD_BUTTON_LEFT_STICK,
            SDL_GAMEPAD_BUTTON_RIGHT_STICK,
        ] {
            SDL_SetJoystickVirtualButton(joystick, stick.0, true);
            SDL_UpdateJoysticks();
            let queued = queue.len();
            while SDL_PollEvent(&mut event) {
                assert_eq!(pads.handle(&event, &mut queue), None);
            }
            assert!(queue.len() > queued, "each click is sent");
        }
        assert_eq!(pads.pads[0].buttons, button::LS_CLK | button::RS_CLK);
        assert!(pads.take_stick_clicks(), "noted for the floating button");
        assert!(!pads.take_stick_clicks(), "once");
        // Held for two seconds: nothing local fires, and both stay down for the host.
        std::thread::sleep(std::time::Duration::from_secs(2));
        assert!(!pads.update_mouse(None, &mut queue));
        assert_eq!(pads.pads[0].buttons, button::LS_CLK | button::RS_CLK);
        for stick in [
            SDL_GAMEPAD_BUTTON_LEFT_STICK,
            SDL_GAMEPAD_BUTTON_RIGHT_STICK,
        ] {
            SDL_SetJoystickVirtualButton(joystick, stick.0, false);
        }
        SDL_UpdateJoysticks();
        while SDL_PollEvent(&mut event) {
            assert_eq!(pads.handle(&event, &mut queue), None);
        }
        assert_eq!(pads.pads[0].buttons, 0);
        assert!(!pads.take_stick_clicks(), "nor by letting go");
        // One stick alone, or both with another button held, is the game's.
        let (left, right) = (
            SDL_GAMEPAD_BUTTON_LEFT_STICK.0,
            SDL_GAMEPAD_BUTTON_RIGHT_STICK.0,
        );
        for buttons in [
            vec![left],
            vec![right],
            vec![SDL_GAMEPAD_BUTTON_SOUTH.0, left, right],
        ] {
            for down in [true, false] {
                for button in &buttons {
                    press_button(&mut pads, &mut queue, id, *button, down);
                }
            }
            assert!(!pads.take_stick_clicks(), "{buttons:?}");
        }

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// Every quit combo in the settings leaves the stream when its last button goes down, and only
/// the chosen one does; the menu chord and the stream menu's mouse switch keep working.
#[test]
fn the_chosen_quit_combo_leaves_the_stream() {
    use crate::config::{GamepadMenuCombo, GamepadQuitCombo};
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let desc = pad_desc();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        let mut queue = input_queue();
        pads.announce_all(&mut queue);
        let press = |pads: &mut Gamepads, queue: &mut InputQueue, button: i32, down: bool| {
            press_button(pads, queue, id, button, down)
        };
        for chosen in GamepadQuitCombo::ALL {
            pads.quit_combo = chosen;
            for combo in GamepadQuitCombo::ALL {
                let buttons = shoulders_first(quit_mask(combo));
                let mut actions = Vec::new();
                for button in &buttons {
                    actions.push(press(&mut pads, &mut queue, *button, true));
                }
                for button in &buttons {
                    press(&mut pads, &mut queue, *button, false);
                }
                let quit = actions.last() == Some(&Some(Action::Quit));
                assert_eq!(
                    quit,
                    combo == chosen,
                    "{combo:?} held with {chosen:?} chosen"
                );
                assert!(
                    actions[..actions.len() - 1].iter().all(Option::is_none),
                    "{combo:?}: {actions:?}"
                );
                assert_eq!(pads.pads[0].raw_buttons, 0);
            }
            assert_eq!(
                press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_START.0, true),
                None
            );
            assert_eq!(
                press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_BACK.0, true),
                Some(Action::Menu),
                "{chosen:?}"
            );
            press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_START.0, false);
            press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_BACK.0, false);
        }
        // With Back opening the stream controls, a combo with Select still leaves the stream,
        // Select before or after its other button, and Back never reaches the PC; Back alone
        // opens the controls on press, Back over a held shoulder on release.
        pads.back_opens_menu = true;
        let back = SDL_GAMEPAD_BUTTON_BACK.0;
        for chosen in [
            GamepadQuitCombo::StartSelectLbRb,
            GamepadQuitCombo::SelectLbRbY,
        ] {
            pads.quit_combo = chosen;
            for reversed in [false, true] {
                let mut buttons = shoulders_first(quit_mask(chosen));
                if reversed {
                    buttons[2..].reverse();
                }
                let mut actions = Vec::new();
                for button in &buttons {
                    actions.push(press(&mut pads, &mut queue, *button, true));
                    assert_eq!(
                        pads.pads[0].buttons & button::BACK,
                        0,
                        "Back stays Nightjar's"
                    );
                }
                for button in &buttons {
                    actions.push(press(&mut pads, &mut queue, *button, false));
                }
                assert_eq!(
                    actions[buttons.len() - 1],
                    Some(Action::Quit),
                    "{chosen:?} {buttons:?}: {actions:?}"
                );
                assert_eq!(
                    actions.iter().filter(|a| a.is_some()).count(),
                    1,
                    "{chosen:?} {buttons:?}: {actions:?}"
                );
                assert_eq!(pads.pads[0].raw_buttons, 0);
            }
            assert_eq!(
                press(&mut pads, &mut queue, back, true),
                Some(Action::Menu),
                "{chosen:?}"
            );
            assert_eq!(press(&mut pads, &mut queue, back, false), None);
            assert_eq!(
                press(
                    &mut pads,
                    &mut queue,
                    SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0,
                    true
                ),
                None
            );
            assert_eq!(
                press(&mut pads, &mut queue, back, true),
                None,
                "{chosen:?}: Back waits over a shoulder"
            );
            assert_eq!(
                press(&mut pads, &mut queue, back, false),
                Some(Action::Menu),
                "{chosen:?}"
            );
            assert_eq!(
                press(
                    &mut pads,
                    &mut queue,
                    SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0,
                    false
                ),
                None
            );
        }
        // Combos without Select: Back opens the controls on press even over their buttons. By
        // default it waits over a shoulder, as Start+Select+LB+RB opens them too.
        pads.quit_combo = GamepadQuitCombo::StartLbRbA;
        let by_default = std::mem::replace(&mut pads.menu_combo, GamepadMenuCombo::Unset);
        assert_eq!(
            press(
                &mut pads,
                &mut queue,
                SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0,
                true
            ),
            None
        );
        assert_eq!(press(&mut pads, &mut queue, back, true), Some(Action::Menu));
        assert_eq!(press(&mut pads, &mut queue, back, false), None);
        pads.menu_combo = by_default;
        assert_eq!(press(&mut pads, &mut queue, back, true), None);
        assert_eq!(
            press(&mut pads, &mut queue, back, false),
            Some(Action::Menu)
        );
        press(
            &mut pads,
            &mut queue,
            SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0,
            false,
        );
        assert_eq!(
            press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_START.0, true),
            None
        );
        assert_eq!(
            press(&mut pads, &mut queue, back, true),
            Some(Action::Menu),
            "the menu chord still opens the controls"
        );
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_START.0, false);
        press(&mut pads, &mut queue, back, false);
        pads.back_opens_menu = false;

        assert_eq!(
            quit_mask(GamepadQuitCombo::StartSelectLbRb),
            1 << SDL_GAMEPAD_BUTTON_START.0
                | 1 << SDL_GAMEPAD_BUTTON_BACK.0
                | 1 << SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0
                | 1 << SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER.0,
            "the default stays moonlight-qt's"
        );

        assert!(!pads.mouse_active());
        assert_eq!(pads.toggle_mouse(&mut queue), Some(true));
        assert!(pads.mouse_active());
        assert_eq!(pads.toggle_mouse(&mut queue), Some(false));
        assert!(!pads.mouse_active());

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        assert_eq!(
            Gamepads::default().toggle_mouse(&mut queue),
            None,
            "no controller, no switch"
        );
    }
}

/// The Control Center combo opens the menu when its last button goes down, and does it again to
/// close it: Start+Back by default, another chosen one in its place, none when Unset; a combo that
/// is also the quit combo (a hand-edited file) still leaves the stream.
#[test]
fn the_chosen_menu_combo_shows_and_hides_the_menu() {
    use crate::config::{GamepadMenuCombo, GamepadQuitCombo};
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let desc = pad_desc();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        let mut queue = input_queue();
        pads.announce_all(&mut queue);
        let press = |pads: &mut Gamepads, queue: &mut InputQueue, button: i32, down: bool| {
            press_button(pads, queue, id, button, down)
        };
        let hold = |pads: &mut Gamepads, queue: &mut InputQueue, combo: GamepadQuitCombo| {
            let buttons = shoulders_first(quit_mask(combo));
            let actions: Vec<_> = buttons
                .iter()
                .map(|b| press(pads, queue, *b, true))
                .collect();
            for b in &buttons {
                press(pads, queue, *b, false);
            }
            assert!(
                actions[..actions.len() - 1].iter().all(Option::is_none),
                "{combo:?}: {actions:?}"
            );
            assert_eq!(pads.pads[0].raw_buttons, 0);
            *actions.last().unwrap()
        };
        let menu = |combo: GamepadQuitCombo| {
            GamepadMenuCombo::ALL
                .into_iter()
                .find(|m| m.quit() == Some(combo))
                .unwrap()
        };
        let start_back = |pads: &mut Gamepads, queue: &mut InputQueue| {
            assert_eq!(press(pads, queue, SDL_GAMEPAD_BUTTON_START.0, true), None);
            let action = press(pads, queue, SDL_GAMEPAD_BUTTON_BACK.0, true);
            press(pads, queue, SDL_GAMEPAD_BUTTON_START.0, false);
            press(pads, queue, SDL_GAMEPAD_BUTTON_BACK.0, false);
            action
        };
        pads.quit_combo = GamepadQuitCombo::StartSelectLbRb;
        // With nothing chosen to leave, all four open the menu, whichever goes down last, and a
        // shoulder that follows Start+Select is the chord's, not the open menu's.
        let leave = std::mem::take(&mut pads.quit_combo);
        assert_eq!(pads.quit_combo, GamepadQuitCombo::Off);
        for back_opens in [false, true] {
            pads.back_opens_menu = back_opens;
            let (lb, rb) = (
                SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0,
                SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER.0,
            );
            let (start, back) = (SDL_GAMEPAD_BUTTON_START.0, SDL_GAMEPAD_BUTTON_BACK.0);
            for held in [[lb, rb, start, back], [lb, rb, back, start]] {
                let actions = held.map(|b| press(&mut pads, &mut queue, b, true));
                assert_eq!(
                    actions,
                    [None, None, None, Some(Action::Menu)],
                    "{held:?}, Back opens it: {back_opens}"
                );
                assert!(
                    held.iter()
                        .all(|&b| press(&mut pads, &mut queue, b, false).is_none())
                );
            }
        }
        pads.back_opens_menu = false;
        let joystick = SDL_GetGamepadJoystick(pads.pads[0].handle);
        let shoulder = SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0 as u8;
        assert!(!pads.finishes_menu_chord(id, shoulder), "nothing is held");
        for button in [SDL_GAMEPAD_BUTTON_START, SDL_GAMEPAD_BUTTON_BACK] {
            assert!(SDL_SetJoystickVirtualButton(joystick, button.0, true));
        }
        SDL_UpdateGamepads();
        assert!(pads.finishes_menu_chord(id, shoulder));
        assert!(!pads.finishes_menu_chord(id, SDL_GAMEPAD_BUTTON_SOUTH.0 as u8));
        for button in [SDL_GAMEPAD_BUTTON_START, SDL_GAMEPAD_BUTTON_BACK] {
            assert!(SDL_SetJoystickVirtualButton(joystick, button.0, false));
        }
        SDL_UpdateGamepads();
        assert!(!pads.finishes_menu_chord(id, shoulder));
        pads.quit_combo = leave;
        // Start+Select by default, as before the setting: it opens the menu and, again, closes it.
        assert_eq!(pads.menu_combo, GamepadMenuCombo::StartSelect);
        assert_eq!(start_back(&mut pads, &mut queue), Some(Action::Menu));
        assert_eq!(start_back(&mut pads, &mut queue), Some(Action::Menu));
        // Unset: no chord opens the menu; the quit combo still leaves.
        pads.menu_combo = GamepadMenuCombo::Unset;
        assert_eq!(
            start_back(&mut pads, &mut queue),
            None,
            "Unset opens nothing"
        );
        for combo in GamepadQuitCombo::ALL {
            let unset = hold(&mut pads, &mut queue, combo);
            assert_eq!(
                unset,
                (combo == pads.quit_combo).then_some(Action::Quit),
                "{combo:?} with the menu combo Unset"
            );
        }
        for chosen in GamepadQuitCombo::ALL
            .into_iter()
            .filter(|&c| c != GamepadQuitCombo::StartSelectLbRb)
        {
            pads.menu_combo = menu(chosen);
            // Once to show the menu, once more to hide it: the stream toggles it on each Menu.
            assert_eq!(
                hold(&mut pads, &mut queue, chosen),
                Some(Action::Menu),
                "{chosen:?} opens"
            );
            assert_eq!(
                hold(&mut pads, &mut queue, chosen),
                Some(Action::Menu),
                "{chosen:?} closes"
            );
            assert_eq!(
                hold(&mut pads, &mut queue, GamepadQuitCombo::StartSelectLbRb),
                Some(Action::Quit),
                "the quit combo still leaves with {chosen:?}"
            );
            assert_eq!(
                start_back(&mut pads, &mut queue),
                None,
                "Start+Back is replaced with {chosen:?}"
            );
        }
        // Start+Select+LB+RB as the menu combo (with another quit combo): Start and Select first,
        // as a player holds it, open nothing until the shoulders complete it.
        pads.quit_combo = GamepadQuitCombo::LbRbAB;
        pads.menu_combo = GamepadMenuCombo::StartSelectLbRb;
        let held = [
            SDL_GAMEPAD_BUTTON_START.0,
            SDL_GAMEPAD_BUTTON_BACK.0,
            SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0,
            SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER.0,
        ];
        let actions: Vec<_> = held
            .iter()
            .map(|&b| press(&mut pads, &mut queue, b, true))
            .collect();
        assert_eq!(actions, [None, None, None, Some(Action::Menu)]);
        for b in held {
            press(&mut pads, &mut queue, b, false);
        }
        // The same combination for both: it leaves, as the quit combo says.
        pads.quit_combo = GamepadQuitCombo::LbRbXY;
        pads.menu_combo = GamepadMenuCombo::LbRbXY;
        assert_eq!(
            hold(&mut pads, &mut queue, GamepadQuitCombo::LbRbXY),
            Some(Action::Quit)
        );
        assert_eq!(
            menu_combo_mask(GamepadMenuCombo::LbRbXY, GamepadQuitCombo::LbRbXY),
            0
        );
        assert_eq!(
            menu_combo_mask(GamepadMenuCombo::Unset, GamepadQuitCombo::LbRbXY),
            0
        );
        assert_eq!(
            menu_combo_mask(GamepadMenuCombo::StartSelect, GamepadQuitCombo::LbRbXY),
            crate::shortcuts::stream_controls_mask()
        );
        assert_eq!(
            menu_combo_mask(GamepadMenuCombo::LbRbAB, GamepadQuitCombo::LbRbXY),
            quit_mask(GamepadQuitCombo::LbRbAB)
        );
        // The open menu holds back a chosen combo's buttons, but takes Start+Back as it always has.
        assert_eq!(
            pads.menu_gate_mask(),
            0,
            "the same combination for both is none"
        );
        pads.menu_combo = GamepadMenuCombo::LbRbAB;
        assert_eq!(pads.menu_gate_mask(), quit_mask(GamepadQuitCombo::LbRbAB));
        pads.menu_combo = GamepadMenuCombo::StartSelect;
        assert_eq!(pads.menu_gate_mask(), 0);

        // With Back opening the stream controls, a menu combo with Select still completes,
        // Select before or after its other button.
        pads.quit_combo = GamepadQuitCombo::StartSelectLbRb;
        pads.menu_combo = GamepadMenuCombo::SelectLbRbY;
        pads.back_opens_menu = true;
        for reversed in [false, true] {
            let mut buttons = shoulders_first(quit_mask(GamepadQuitCombo::SelectLbRbY));
            if reversed {
                buttons[2..].reverse();
            }
            let mut actions = Vec::new();
            for b in &buttons {
                actions.push(press(&mut pads, &mut queue, *b, true));
            }
            for b in &buttons {
                actions.push(press(&mut pads, &mut queue, *b, false));
            }
            assert_eq!(
                actions[buttons.len() - 1],
                Some(Action::Menu),
                "{buttons:?}: {actions:?}"
            );
            assert_eq!(
                actions.iter().filter(|a| a.is_some()).count(),
                1,
                "{buttons:?}: {actions:?}"
            );
            assert_eq!(pads.pads[0].raw_buttons, 0);
        }
        pads.back_opens_menu = false;

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// Holding Guide for the chosen time opens the stream menu and the PC never sees it; a short
/// press still reaches the PC whole, Guide in a chord goes through, and Off sends it on press
/// (nightjar#63).
#[test]
fn holding_guide_opens_the_menu_and_a_short_press_reaches_the_pc() {
    use crate::config::GamepadQuitCombo;
    use std::time::{Duration, Instant};
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let desc = pad_desc();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        let mut queue = input_queue();
        pads.announce_all(&mut queue);
        let press = |pads: &mut Gamepads, queue: &mut InputQueue, button: i32, down: bool| {
            press_button(pads, queue, id, button, down)
        };
        let guide = SDL_GAMEPAD_BUTTON_GUIDE.0;

        // Off: Guide reaches the PC on press, as before.
        assert_eq!(press(&mut pads, &mut queue, guide, true), None);
        assert_eq!(pads.pads[0].buttons, button::SPECIAL);
        press(&mut pads, &mut queue, guide, false);
        assert_eq!(pads.pads[0].buttons, 0);
        assert!(!pads.guide_tick(Instant::now() + Duration::from_secs(5), &mut queue));

        pads.guide_hold = Some(Duration::from_secs(1));
        // A short press: held back on press, sent on release, let go after the tap time.
        let queued = queue.len();
        assert_eq!(press(&mut pads, &mut queue, guide, true), None);
        assert_eq!(pads.pads[0].buttons, 0);
        assert_eq!(
            queue.len(),
            queued,
            "nothing goes out while it may still be a hold"
        );
        assert!(pads.guide_waiting());
        assert!(!pads.guide_tick(Instant::now(), &mut queue));
        press(&mut pads, &mut queue, guide, false);
        assert_eq!(
            pads.pads[0].buttons,
            button::SPECIAL,
            "the short press reaches the PC"
        );
        assert!(queue.len() > queued);
        assert!(!pads.guide_tick(Instant::now(), &mut queue));
        assert_eq!(
            pads.pads[0].buttons,
            button::SPECIAL,
            "held long enough for the PC to see"
        );
        assert!(!pads.guide_tick(Instant::now() + GUIDE_TAP, &mut queue));
        assert_eq!(pads.pads[0].buttons, 0);
        assert!(!pads.guide_waiting());

        // A hold: the tick opens the menu once, and the release is swallowed.
        let queued = queue.len();
        press(&mut pads, &mut queue, guide, true);
        assert!(!pads.guide_tick(Instant::now() + Duration::from_millis(900), &mut queue));
        assert!(pads.guide_tick(Instant::now() + Duration::from_millis(1100), &mut queue));
        assert!(
            !pads.guide_tick(Instant::now() + Duration::from_millis(1200), &mut queue),
            "opens once"
        );
        assert_eq!(press(&mut pads, &mut queue, guide, false), None);
        assert_eq!(pads.pads[0].buttons, 0);
        assert_eq!(queue.len(), queued, "the PC never sees a held Guide");
        assert!(!pads.guide_waiting());

        // Guide then A: a chord for the PC, Guide first.
        press(&mut pads, &mut queue, guide, true);
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_SOUTH.0, true);
        assert_eq!(pads.pads[0].buttons, button::SPECIAL | button::A);
        assert!(
            !pads.guide_tick(Instant::now() + Duration::from_secs(2), &mut queue),
            "a chord never opens the menu"
        );
        press(&mut pads, &mut queue, guide, false);
        assert_eq!(pads.pads[0].buttons, button::A);
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_SOUTH.0, false);
        // A then Guide: Guide joins the held button right away.
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_SOUTH.0, true);
        press(&mut pads, &mut queue, guide, true);
        assert_eq!(pads.pads[0].buttons, button::SPECIAL | button::A);
        press(&mut pads, &mut queue, guide, false);
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_SOUTH.0, false);
        assert_eq!(pads.pads[0].raw_buttons, 0);

        // The quit combos and the menu chord still work.
        for combo in GamepadQuitCombo::ALL {
            pads.quit_combo = combo;
            let mut buttons: Vec<i32> =
                (0..32).filter(|b| quit_mask(combo) & 1 << b != 0).collect();
            buttons.sort_by_key(|b| {
                ![
                    SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0,
                    SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER.0,
                ]
                .contains(b)
            });
            let actions: Vec<_> = buttons
                .iter()
                .map(|b| press(&mut pads, &mut queue, *b, true))
                .collect();
            for b in &buttons {
                press(&mut pads, &mut queue, *b, false);
            }
            assert_eq!(actions.last(), Some(&Some(Action::Quit)), "{combo:?}");
        }
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_START.0, true);
        assert_eq!(
            press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_BACK.0, true),
            Some(Action::Menu)
        );
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_START.0, false);
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_BACK.0, false);

        // Opening the menu releases everything, a held Guide too.
        press(&mut pads, &mut queue, guide, true);
        pads.release(&mut queue);
        assert!(!pads.guide_waiting());

        // Turned off mid-press: the held Guide is dropped, not chorded into the next button.
        // The default is 1 s, as on Android.
        pads.configure(&crate::config::Settings::default());
        assert_eq!(pads.guide_hold, Some(Duration::from_secs(1)));
        press(&mut pads, &mut queue, guide, true);
        pads.configure(&crate::config::Settings {
            guide_hold_ms: 0,
            ..Default::default()
        });
        assert!(!pads.guide_waiting());
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_SOUTH.0, true);
        assert_eq!(pads.pads[0].buttons, button::A);
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_SOUTH.0, false);
        press(&mut pads, &mut queue, guide, false);
        assert_eq!(pads.pads[0].buttons, 0);

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// With "Back button as Guide" a held Back opens the stream menu as a held Guide does, a short
/// press reaches the PC as Guide, and the quit combo with Select still leaves the stream.
#[test]
fn back_as_guide_holds_for_the_menu_and_keeps_the_quit_combo() {
    use crate::config::{GamepadQuitCombo, Settings};
    use std::time::{Duration, Instant};
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let desc = pad_desc();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        // Guide held for 1 s opens the menu by default.
        pads.configure(&Settings {
            back_as_guide: true,
            controller_mouse: false,
            ..Default::default()
        });
        pads.added(id).unwrap();
        let mut queue = input_queue();
        pads.announce_all(&mut queue);
        let press = |pads: &mut Gamepads, queue: &mut InputQueue, button: i32, down: bool| {
            press_button(pads, queue, id, button, down)
        };
        let back = SDL_GAMEPAD_BUTTON_BACK.0;

        // A short press: kept back while it may be a hold, then Guide for the PC, let go after the tap time.
        assert_eq!(press(&mut pads, &mut queue, back, true), None);
        assert_eq!(pads.pads[0].buttons, 0);
        press(&mut pads, &mut queue, back, false);
        assert_eq!(pads.pads[0].buttons, button::SPECIAL);
        assert!(!pads.guide_tick(Instant::now() + GUIDE_TAP, &mut queue));
        assert_eq!((pads.pads[0].buttons, pads.pads[0].raw_buttons), (0, 0));
        // A hold opens the menu, and the PC never sees it.
        press(&mut pads, &mut queue, back, true);
        assert!(pads.guide_tick(Instant::now() + Duration::from_millis(1100), &mut queue));
        assert_eq!(press(&mut pads, &mut queue, back, false), None);
        assert_eq!(pads.pads[0].buttons, 0);
        // Over a held button Back goes to the PC as Guide at once.
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_SOUTH.0, true);
        press(&mut pads, &mut queue, back, true);
        assert_eq!(pads.pads[0].buttons, button::SPECIAL | button::A);
        press(&mut pads, &mut queue, back, false);
        press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_SOUTH.0, false);
        assert_eq!((pads.pads[0].buttons, pads.pads[0].raw_buttons), (0, 0));

        // The quit combo with Select still leaves the stream, Select first or last.
        pads.quit_combo = GamepadQuitCombo::StartSelectLbRb;
        let shoulders = [
            SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0,
            SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER.0,
        ];
        for order in [
            [back, shoulders[0], shoulders[1], SDL_GAMEPAD_BUTTON_START.0],
            [shoulders[0], shoulders[1], SDL_GAMEPAD_BUTTON_START.0, back],
        ] {
            let actions: Vec<_> = order
                .iter()
                .map(|b| press(&mut pads, &mut queue, *b, true))
                .collect();
            for b in &order {
                press(&mut pads, &mut queue, *b, false);
            }
            assert_eq!(
                actions.last(),
                Some(&Some(Action::Quit)),
                "{order:?}: {actions:?}"
            );
            assert!(
                actions[..3].iter().all(Option::is_none),
                "{order:?}: {actions:?}"
            );
            assert_eq!(pads.pads[0].raw_buttons, 0);
            assert!(!pads.guide_waiting());
        }

        // Without the hold Back reaches the PC as Guide on press.
        pads.configure(&Settings {
            back_as_guide: true,
            guide_hold_ms: 0,
            controller_mouse: false,
            ..Default::default()
        });
        assert_eq!(press(&mut pads, &mut queue, back, true), None);
        assert_eq!(pads.pads[0].buttons, button::SPECIAL);
        press(&mut pads, &mut queue, back, false);
        assert_eq!(pads.pads[0].buttons, 0);
        // "Back opens the stream menu" wins: Back is Nightjar's and the PC gets nothing.
        pads.configure(&Settings {
            back_as_guide: true,
            back_opens_menu: true,
            controller_mouse: false,
            ..Default::default()
        });
        assert_eq!(press(&mut pads, &mut queue, back, true), Some(Action::Menu));
        assert_eq!(pads.pads[0].buttons, 0);
        press(&mut pads, &mut queue, back, false);

        // Under the Launch Curtain, Start+Back opens Control Center and Hold-Guide works without
        // sending controller state to the host.
        pads.configure(&Settings {
            controller_mouse: false,
            ..Default::default()
        });
        let queued_before = queue.len();
        let curtain_press = |pads: &mut Gamepads, button: i32, down: bool| {
            let event = SDL_Event {
                gbutton: SDL_GamepadButtonEvent {
                    r#type: if down {
                        SDL_EVENT_GAMEPAD_BUTTON_DOWN
                    } else {
                        SDL_EVENT_GAMEPAD_BUTTON_UP
                    },
                    which: id,
                    button: button as u8,
                    down,
                    ..Default::default()
                },
            };
            pads.handle_curtain(&event)
        };
        assert_eq!(
            curtain_press(&mut pads, SDL_GAMEPAD_BUTTON_START.0, true),
            None
        );
        assert_eq!(curtain_press(&mut pads, back, true), Some(Action::Menu));
        curtain_press(&mut pads, back, false);
        curtain_press(&mut pads, SDL_GAMEPAD_BUTTON_START.0, false);
        assert_eq!(
            curtain_press(&mut pads, SDL_GAMEPAD_BUTTON_GUIDE.0, true),
            None
        );
        assert!(pads.guide_tick_mode(
            Instant::now() + Duration::from_millis(1100),
            true,
            &mut queue
        ));
        assert_eq!(
            curtain_press(&mut pads, SDL_GAMEPAD_BUTTON_GUIDE.0, false),
            None
        );
        assert_eq!(
            queue.len(),
            queued_before,
            "curtain chord handling sends nothing to the host"
        );

        // If the Launch Curtain lifts mid-Guide hold, releasing Guide afterwards must not send a
        // Guide tap to the PC.
        assert_eq!(
            curtain_press(&mut pads, SDL_GAMEPAD_BUTTON_GUIDE.0, true),
            None
        );
        pads.clear_curtain_state();
        assert_eq!(
            press(&mut pads, &mut queue, SDL_GAMEPAD_BUTTON_GUIDE.0, false),
            None
        );
        assert_eq!(
            queue.len(),
            queued_before,
            "Guide held across curtain lift sends no tap"
        );

        // Releasing or disconnecting a pad with an active touchpad finger cancels the contact on
        // the host (including in OnePlayer mode where slot 0 stays active).
        pads.pads[0].touchpad_contacts.push((0, 2));
        pads.release(&mut queue);
        assert!(pads.pads[0].touchpad_contacts.is_empty());
        let after_release = queue.len();
        assert!(
            after_release > queued_before,
            "touchpad cancel queued on release"
        );
        pads.one_player = true;
        pads.pads[0].touchpad_contacts.push((0, 3));
        assert_eq!(pads.removed_with(id, Some(&mut queue)), Some(0));
        assert!(
            queue.len() > after_release,
            "touchpad cancel queued on disconnect in OnePlayer mode"
        );

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// Steam's sidebar opens in Game Mode while A and a stick are held, and B closes it again
/// (`nightjar#429`). The gate is the one the stream's event loop uses.
#[test]
fn a_steam_overlay_lets_go_of_what_is_held_and_keeps_its_own_presses() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    use crate::handheld::overlay;
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let desc = pad_desc();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        let mut queue = input_queue();
        pads.announce_all(&mut queue);
        let joystick = SDL_GetGamepadJoystick(pads.pads[0].handle);
        let press = |button: SDL_GamepadButton, down| {
            SDL_SetJoystickVirtualButton(joystick, button.0, down);
        };
        let pump = |pads: &mut Gamepads, queue: &mut InputQueue| {
            SDL_UpdateJoysticks();
            let mut event: SDL_Event = std::mem::zeroed();
            while SDL_PollEvent(&mut event) {
                if crate::stream::controller_gate(true, true, false).stream {
                    pads.handle(&event, queue);
                } else {
                    pads.went_elsewhere(&event);
                }
            }
            if overlay::take_opened() {
                pads.release(queue);
                pads.leave_out_triggers();
            }
        };
        let pull = |axis: SDL_GamepadAxis, value: i16| {
            SDL_SetJoystickVirtualAxis(joystick, axis.0, value);
        };
        pull(SDL_GAMEPAD_AXIS_LEFT_TRIGGER, i16::MIN);
        pull(SDL_GAMEPAD_AXIS_RIGHT_TRIGGER, i16::MIN);

        press(SDL_GAMEPAD_BUTTON_SOUTH, true);
        SDL_SetJoystickVirtualAxis(joystick, SDL_GAMEPAD_AXIS_LEFTY.0, -32768);
        pump(&mut pads, &mut queue);
        assert_eq!(pads.pads[0].buttons, button::A);

        overlay::set_for_test(true);
        let held = queue.len();
        pump(&mut pads, &mut queue);
        assert!(queue.len() > held, "the PC sees them let go");
        assert_eq!((pads.pads[0].buttons, pads.pads[0].ls), (0, (0, 0)));

        // The sidebar's own presses go nowhere, nor does letting go of what was held before.
        let quiet = queue.len();
        press(SDL_GAMEPAD_BUTTON_SOUTH, false);
        SDL_SetJoystickVirtualAxis(joystick, SDL_GAMEPAD_AXIS_LEFTY.0, 0);
        press(SDL_GAMEPAD_BUTTON_DPAD_DOWN, true);
        press(SDL_GAMEPAD_BUTTON_EAST, true);
        pump(&mut pads, &mut queue);
        assert_eq!((queue.len(), pads.pads[0].raw_buttons), (quiet, 0));

        // It closed on B's press: its release is no press for the PC, and the next one counts.
        // A trigger pulled in it tells every change. It is up until it is let go once.
        pull(SDL_GAMEPAD_AXIS_LEFT_TRIGGER, i16::MAX);
        pump(&mut pads, &mut queue);
        overlay::set_for_test(false);
        for value in [30_000, 10_000] {
            pull(SDL_GAMEPAD_AXIS_LEFT_TRIGGER, value);
            pump(&mut pads, &mut queue);
            assert_eq!((pads.pads[0].buttons, pads.pads[0].lt), (0, 0));
        }
        pull(SDL_GAMEPAD_AXIS_LEFT_TRIGGER, i16::MIN);
        pump(&mut pads, &mut queue);
        pull(SDL_GAMEPAD_AXIS_LEFT_TRIGGER, i16::MAX);
        pump(&mut pads, &mut queue);
        assert_eq!(pads.pads[0].lt, 255);

        // Held as the next one opens, without a change while it is open. A worn trigger that never
        // gets back to its rest: the next pull counts all the same.
        overlay::set_for_test(true);
        pump(&mut pads, &mut queue);
        overlay::set_for_test(false);
        for (value, sent) in [(30_000, 0), (6_000, 0), (32_767, 255)] {
            pull(SDL_GAMEPAD_AXIS_LEFT_TRIGGER, value);
            pump(&mut pads, &mut queue);
            assert_eq!(pads.pads[0].lt, sent, "{value}");
        }
        // Nothing of it stays for the next stream.
        pads.leave_out_triggers();
        assert!(pads.pads[0].triggers_elsewhere[0].is_held());
        pads.reset();
        assert!(!pads.pads[0].triggers_elsewhere[0].is_held());
        pads.announce_all(&mut queue);
        pull(SDL_GAMEPAD_AXIS_LEFT_TRIGGER, i16::MIN);
        press(SDL_GAMEPAD_BUTTON_EAST, false);
        press(SDL_GAMEPAD_BUTTON_DPAD_DOWN, false);
        pump(&mut pads, &mut queue);
        assert_eq!(pads.pads[0].buttons, 0);
        press(SDL_GAMEPAD_BUTTON_SOUTH, true);
        pump(&mut pads, &mut queue);
        assert_eq!(pads.pads[0].buttons, button::A);

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

#[test]
fn split_guide_hold_stays_local_on_the_side_without_a_wheel() {
    use std::time::{Duration, Instant};
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: all SDL calls on this thread, only a virtual pad.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let desc = pad_desc();
        let id = SDL_AttachVirtualJoystick(&desc);
        assert_ne!(id.0, 0);
        let settings = crate::config::Settings {
            guide_hold_ms: 450,
            gamepad_radial_wheel: true,
            gamepad_radial_wheel_button: nightjar_policy::radial_wheel::HoldButton::Guide,
            ..Default::default()
        };
        let mut first = Gamepads::default();
        first.configure(&settings);
        assert!(first.guide_hold.is_none());
        let mut other = first.for_second_side(&settings);
        other.added(id).unwrap();
        let mut queue = input_queue();
        other.announce_all(&mut queue);
        let before = queue.len();
        press_button(&mut other, &mut queue, id, SDL_GAMEPAD_BUTTON_GUIDE.0, true);
        let opens = other.guide_tick(Instant::now() + Duration::from_millis(500), &mut queue);
        press_button(
            &mut other,
            &mut queue,
            id,
            SDL_GAMEPAD_BUTTON_GUIDE.0,
            false,
        );
        other.set_split_parked(false, &settings);
        assert!(other.guide_hold.is_none());
        let mut settings = settings;
        settings.guide_hold_ms = 0;
        first.set_split_parked(true, &settings);
        first.configure(&settings);
        assert_eq!(
            first.guide_hold,
            Some(Duration::from_millis(
                nightjar_policy::radial_wheel::HOLD_DELAY_MS
            ))
        );
        first.set_split_parked(false, &settings);
        assert!(first.guide_hold.is_none());
        other.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        assert!(opens);
        assert_eq!(queue.len(), before, "neither edge reaches the PC");
    }
}
