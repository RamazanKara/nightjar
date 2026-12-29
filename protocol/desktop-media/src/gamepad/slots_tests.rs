//! SDL virtual gamepad tests for controller limits, one-player mode, and slot promotion.

use nightjar_core::input::packets::button;

use super::*;

/// A controller left out says why: SDL's error when it cannot be opened, the limit past
/// the host's 16.
#[test]
fn a_controller_that_is_left_out_says_why() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attaches.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        match pads.added(SDL_JoystickID(0x7fff_fff0)) {
            Err(NotOpened::Failed(error)) => assert!(!error.is_empty()),
            other => panic!("{other:?}"),
        }
        assert!(pads.pads.is_empty());

        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar test pad".as_ptr();
        let ids: Vec<_> = (0..=MAX_PADS)
            .map(|_| SDL_AttachVirtualJoystick(&desc))
            .collect();
        assert!(ids.iter().all(|id| id.0 != 0), "{}", crate::sdl::error());
        for id in &ids[..MAX_PADS] {
            pads.added(*id).unwrap();
        }
        assert_eq!(pads.added(ids[MAX_PADS]), Err(NotOpened::Limit));
        assert_eq!(pads.pads.len(), MAX_PADS);
        assert!(NotOpened::Limit.message().contains("16"));

        pads.close_all();
        for id in ids {
            SDL_DetachVirtualJoystick(id);
        }
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// Split screen ends on the side with the second set: it has every controller again, once each,
/// and the Steam Controllers (2026) are read again, whose waker the launcher sleeps on.
#[test]
fn every_controller_comes_back_as_split_screen_ends() {
    use crate::config::Settings;
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attaches.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar test pad".as_ptr();
        let ids = [0; 3].map(|_| SDL_AttachVirtualJoystick(&desc));
        let settings = Settings::default();
        let mut first = Gamepads::default();
        first.set_sc26_waker(Some(std::sync::Arc::new(|| {})));
        first.configure(&settings);
        first.added(ids[0]).unwrap();
        first.added(ids[1]).unwrap();
        let mut second = first.for_second_side(&settings);
        assert!(second.pads.is_empty() && second.sc26_elsewhere && second.sc26_disabled);
        second.added(ids[2]).unwrap();

        let mut told = Vec::new();
        second.take_back(first, |pads, id| {
            told.push(id.0);
            pads.added(id).unwrap();
        });
        let mut now: Vec<_> = second.pads.iter().map(|p| p.id.0).collect();
        now.sort_unstable();
        assert_eq!(now, ids.map(|id| id.0));
        assert_eq!(told, [ids[0].0, ids[1].0]);
        assert_eq!(second.launch_mask(&settings), 0b111, "a slot each");
        assert!(!second.sc26_elsewhere);
        assert!(second.sc26.waker().is_some());

        second.close_all();
        for id in ids {
            SDL_DetachVirtualJoystick(id);
        }
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// A controller without a gyro borrows the phone's: as player one it arrives with motion, as a
/// PlayStation controller where the type is Automatic (nightjar#235).
#[test]
fn player_one_arrives_with_the_phones_gyro() {
    use crate::config::Settings;
    use nightjar_core::control::HostCapabilities;
    use nightjar_core::input::packets::{capability, magic};
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attaches.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar test pad".as_ptr();
        let ids = [0; 2].map(|_| SDL_AttachVirtualJoystick(&desc));
        let mut pads = Gamepads::default();
        pads.configure(&Settings::default());
        for id in ids {
            assert!(id.0 != 0, "{}", crate::sdl::error());
            pads.added(id).unwrap();
        }
        assert!(pads.has_player_one() && !pads.has_gyro());
        // Type and motion capabilities of each player's arrival.
        let arrivals = |pads: &mut Gamepads| {
            let mut queue = InputQueue::new(&HostCapabilities {
                app_version: [7, 1, 431, -1],
                feature_flags: 0x03,
                ..Default::default()
            });
            pads.announce_all(&mut queue);
            let mut out = Vec::new();
            queue.poll(std::time::Instant::now(), false, &mut out);
            out.iter()
                .map(|p| &p.data)
                .filter(|d| {
                    u32::from_le_bytes([d[4], d[5], d[6], d[7]]) == magic::CONTROLLER_ARRIVAL
                })
                .map(|d| {
                    let caps = u16::from_le_bytes([d[10], d[11]]);
                    (d[8], d[9], caps & (capability::ACCEL | capability::GYRO))
                })
                .collect::<Vec<_>>()
        };
        let plain = arrivals(&mut pads);
        assert_eq!(plain.len(), 2);
        assert!(plain.iter().all(|&(_, _, motion)| motion == 0));

        pads.device_motion = true;
        let lent = arrivals(&mut pads);
        let motion = capability::ACCEL | capability::GYRO;
        assert_eq!(lent[0], (0, CTYPE_PS, motion));
        assert_eq!(lent[1], plain[1], "the phone's gyro is player one's alone");

        // Pinned to Xbox it stays one, without motion.
        pads.forced_ctype = CTYPE_XBOX;
        assert_eq!(arrivals(&mut pads)[0], (0, CTYPE_XBOX, 0));

        pads.close_all();
        for id in ids {
            SDL_DetachVirtualJoystick(id);
        }
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// The Control Center opens in the middle of a turn: the sensor's events stop there, and the game
/// would go on turning with the last one. The zero that ends it must not be lost.
#[test]
fn letting_go_of_the_controllers_ends_a_turn_of_the_gyro() {
    use nightjar_core::control::{Delivery, HostCapabilities};
    use nightjar_core::input::packets::{magic, motion_type};
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attaches.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar test pad".as_ptr();
        let ids = [0; 2].map(|_| SDL_AttachVirtualJoystick(&desc));
        let mut pads = Gamepads::default();
        for id in ids {
            assert!(id.0 != 0, "{}", crate::sdl::error());
            pads.added(id).unwrap();
        }
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        pads.announce_all(&mut queue);
        // The game asked the second controller alone for its gyro, and it turns.
        pads.pads[1].motion_rates[1].set(250);
        let _ = queue.send_controller_motion(1, motion_type::GYRO, 0.0, 90.0, 0.0);
        queue.poll(std::time::Instant::now(), false, &mut Vec::new());

        pads.release(&mut queue);
        let mut out = Vec::new();
        queue.poll(std::time::Instant::now(), false, &mut out);
        let turns: Vec<_> = out
            .iter()
            .filter(|p| {
                u32::from_le_bytes(p.data[4..8].try_into().unwrap()) == magic::CONTROLLER_MOTION
            })
            .collect();
        assert_eq!(turns.len(), 1, "only where a turn may be running");
        assert_eq!(turns[0].data[8..10], [1, motion_type::GYRO]);
        assert!(turns[0].data[12..24].iter().all(|byte| *byte == 0));
        assert_eq!(turns[0].delivery, Delivery::Reliable);

        pads.close_all();
        for id in ids {
            SDL_DetachVirtualJoystick(id);
        }
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// SDL keeps a game's colour until the controller is opened again, so the light stayed on the
/// launcher's controllers in the last game's colour.
#[test]
fn a_stream_gives_the_lights_back_that_its_game_set() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static LIGHT: AtomicU32 = AtomicU32::new(0);
    unsafe extern "C" fn record(_: *mut std::ffi::c_void, r: u8, g: u8, b: u8) -> bool {
        LIGHT.store(u32::from_be_bytes([0, r, g, b]), Ordering::SeqCst);
        true
    }
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        // A DualShock 4.
        (desc.vendor_id, desc.product_id) = (0x054c, 0x09cc);
        desc.name = c"Nightjar light pad".as_ptr();
        desc.SetLED = Some(record);
        let id = SDL_AttachVirtualJoystick(&desc);
        assert!(id.0 != 0, "{}", crate::sdl::error());
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        assert!(SDL_SetGamepadPlayerIndex(pads.pads[0].handle, 1));

        pads.set_led(0, 1, 2, 3);
        assert_eq!(LIGHT.load(Ordering::SeqCst), 0x01_02_03);
        pads.reset();
        assert_eq!(LIGHT.load(Ordering::SeqCst), 0x40_00_00, "player 2's red");

        // A stream whose game leaves the light alone does so too.
        LIGHT.store(0x0a_0b_0c, Ordering::SeqCst);
        pads.reset();
        assert_eq!(LIGHT.load(Ordering::SeqCst), 0x0a_0b_0c);

        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// "Controllers" One player: every controller reaches the PC as gamepad 0 with player 1 alone
/// in the mask, and the PC's rumble for it reaches each of them; A player each keeps a gamepad
/// per controller, and Off tells a launch of none.
#[test]
fn one_player_sends_every_controller_as_player_one() {
    use crate::config::Settings;
    use std::sync::atomic::{AtomicU32, Ordering};
    static FIRST: AtomicU32 = AtomicU32::new(0);
    static SECOND: AtomicU32 = AtomicU32::new(0);
    unsafe extern "C" fn rumble_into(userdata: *mut std::ffi::c_void, low: u16, high: u16) -> bool {
        // SAFETY: `userdata` points to one of the `'static AtomicU32`s in this test.
        unsafe {
            (*userdata.cast::<AtomicU32>())
                .store((u32::from(low) << 16) | u32::from(high), Ordering::SeqCst)
        };
        true
    }
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    use nightjar_core::control::HostCapabilities;
    // SAFETY: SDL calls on this test's thread; the descriptors outlive the attaches.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let attach = |rumbled: &'static AtomicU32| {
            let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
            desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
            desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
            desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
            desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
            desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
            desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
            desc.name = c"Nightjar test pad".as_ptr();
            desc.userdata = (rumbled as *const AtomicU32).cast_mut().cast();
            desc.Rumble = Some(rumble_into);
            let id = SDL_AttachVirtualJoystick(&desc);
            assert!(id.0 != 0, "{}", crate::sdl::error());
            id
        };
        let ids = [attach(&FIRST), attach(&SECOND)];
        let one = Settings {
            multi_controller: false,
            ..Default::default()
        };
        let each = Settings::default();
        let off = Settings {
            controllers: false,
            multi_controller: false,
            ..Default::default()
        };
        assert!(one_player(&one) && !one_player(&each) && !one_player(&off));
        let mut pads = Gamepads::default();
        pads.configure(&one);
        for id in ids {
            pads.added(id).unwrap();
        }
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        pads.announce_all(&mut queue);
        let numbers = |pads: &Gamepads| {
            pads.pads
                .iter()
                .map(|p| (p.index, p.sent_as))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            numbers(&pads),
            [(0, 0), (1, 0)],
            "each keeps its slot, both are player 1"
        );
        assert_eq!((pads.active_mask(), pads.launch_mask(&one)), (1, 1));
        let listed = pads.launch_controllers(&one, &Default::default());
        assert!(
            listed.starts_with("0:") && !listed.contains(','),
            "{listed}"
        );
        pads.rumble(0, 0x1111, 0x2222);
        assert_eq!(
            (FIRST.load(Ordering::SeqCst), SECOND.load(Ordering::SeqCst)),
            (0x1111_2222, 0x1111_2222)
        );
        pads.rumble(1, 0x5555, 0x6666);
        assert_eq!(SECOND.load(Ordering::SeqCst), 0x1111_2222, "no gamepad 1");

        // A stick on the second pad must not let go of A on the first, even on arrival.
        let mut packets = Vec::new();
        queue.drain(std::time::Instant::now(), false, &mut packets);
        pads.pads[0].buttons = button::A;
        pads.pads[1].announced = false;
        pads.announce_new(&mut queue);
        for value in [0, 30000] {
            if value != 0 {
                let mut event: SDL_Event = std::mem::zeroed();
                event.gaxis.r#type = SDL_EVENT_GAMEPAD_AXIS_MOTION;
                event.gaxis.which = ids[1];
                event.gaxis.axis = SDL_GAMEPAD_AXIS_LEFTX.0 as u8;
                event.gaxis.value = value;
                pads.handle(&event, &mut queue);
            }
            packets.clear();
            queue.drain(std::time::Instant::now(), false, &mut packets);
            assert_eq!(
                packets.iter().filter(|p| p.data.len() >= 28).count(),
                1,
                "no neutral report before it"
            );
            let report = &packets.iter().rfind(|p| p.data.len() >= 28).unwrap().data;
            assert_eq!(
                u16::from_le_bytes([report[16], report[17]]),
                button::A as u16
            );
            assert_eq!(i16::from_le_bytes([report[20], report[21]]) > 0, value > 0);
        }

        // A player each: a gamepad per controller, and gamepad 1's rumble reaches the second alone.
        pads.configure(&each);
        assert_eq!(numbers(&pads), [(0, 0), (1, 1)]);
        assert_eq!((pads.active_mask(), pads.launch_mask(&each)), (3, 3));
        let listed = pads.launch_controllers(&each, &Default::default());
        assert!(
            listed.starts_with("0:") && listed.contains(",1:"),
            "{listed}"
        );
        pads.rumble(1, 0x3333, 0x4444);
        assert_eq!(
            (FIRST.load(Ordering::SeqCst), SECOND.load(Ordering::SeqCst)),
            (0x1111_2222, 0x3333_4444)
        );
        // Off: a launch tells the PC of none.
        assert_eq!(
            (
                pads.launch_mask(&off),
                pads.launch_controllers(&off, &Default::default()).as_str()
            ),
            (0, "")
        );

        // One player again: player 1 stays while a controller is sent as it, and after the last one goes.
        pads.configure(&one);
        assert_eq!(pads.removed(ids[0]), Some(0));
        pads.send_removed(0, &mut queue);
        assert_eq!(pads.active_mask(), 1);
        assert_eq!(pads.removed(ids[1]), Some(0));
        assert_eq!(pads.active_mask(), 1, "player 1 stays, as Android keeps it");

        pads.close_all();
        for id in ids {
            SDL_DetachVirtualJoystick(id);
        }
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// GFE's GameStream takes four controllers: a fifth is not announced or sent, says so once, and
/// its removal tells the host nothing. Sunshine and its forks keep all 16.
#[test]
fn a_host_that_takes_four_controllers_gets_four() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    use nightjar_core::control::HostCapabilities;
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attaches.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar test pad".as_ptr();
        let ids: Vec<_> = (0..5).map(|_| SDL_AttachVirtualJoystick(&desc)).collect();
        assert!(ids.iter().all(|id| id.0 != 0), "{}", crate::sdl::error());

        // GFE: an appversion without Sunshine's negative fourth part.
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, 0],
            ..Default::default()
        });
        let mut pads = Gamepads::default();
        for id in &ids {
            pads.added(*id).unwrap();
        }
        assert_eq!(
            pads.set_limit(queue.max_controllers()),
            1,
            "the fifth controller has no slot"
        );
        pads.announce_all(&mut queue);
        assert_eq!(pads.active_mask(), 0x0F, "the PC is told of four players");
        assert!(pads.pads[..4].iter().all(|pad| pad.announced));
        assert!(!pads.pads[4].announced, "the fifth is not announced");
        assert_eq!(pad_slots(&pads), [Some(0), Some(1), Some(2), Some(3), None]);
        let name = &pads.pads[0].name;
        assert_eq!(
            pads.player_lines(),
            (1..=4)
                .map(|player| format!("Player {player}: {name}"))
                .collect::<Vec<_>>(),
            "the players as games number them, without the fifth"
        );

        // Nothing the fifth does reaches the PC; its buttons still drive Nightjar's own menu.
        let mut out = Vec::new();
        queue.poll(std::time::Instant::now(), false, &mut out);
        let joystick = SDL_GetGamepadJoystick(pads.pads[4].handle);
        SDL_SetJoystickVirtualButton(joystick, SDL_GAMEPAD_BUTTON_SOUTH.0, true);
        SDL_UpdateJoysticks();
        let mut event: SDL_Event = std::mem::zeroed();
        while SDL_PollEvent(&mut event) {
            pads.handle(&event, &mut queue);
        }
        assert!(
            queue.is_empty(),
            "no state from a controller the host has no slot for"
        );
        assert_eq!(
            pads.pads[4].buttons,
            button::A,
            "the controller itself still works here"
        );

        // One toast a stream, and a removed refused controller tells the host nothing.
        assert_eq!(
            pads.refused_notice().as_deref(),
            Some("This PC takes 4 controllers")
        );
        assert_eq!(pads.refused_notice(), None, "said once");
        assert_eq!(pads.removed(ids[4]), None, "the PC never knew it");
        pads.send_removed(4, &mut queue);
        assert!(queue.is_empty());

        // Sunshine takes all 16: the fifth controller gets its slot on its stream.
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            ..Default::default()
        });
        let mut sunshine = Gamepads::default();
        for id in &ids {
            sunshine.added(*id).unwrap();
        }
        assert_eq!(sunshine.set_limit(queue.max_controllers()), 0);
        sunshine.announce_all(&mut queue);
        assert_eq!(sunshine.active_mask(), 0x1F);
        sunshine.close_all();

        pads.close_all();
        for id in ids {
            SDL_DetachVirtualJoystick(id);
        }
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// A controller the PC has no slot for is not its mouse or keyboard either: neither by holding Start,
/// nor from the Control Center, by its touchpad or a shortcut's combo.
#[test]
fn a_refused_controller_moves_no_mouse_and_sends_no_shortcut() {
    use crate::config::Settings;
    use nightjar_core::control::HostCapabilities;
    use nightjar_policy::controller::pad_shortcut::Combo;
    use std::time::{Duration, Instant};
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attaches.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar test pad".as_ptr();
        let ids: Vec<_> = (0..5).map(|_| SDL_AttachVirtualJoystick(&desc)).collect();
        assert!(ids.iter().all(|id| id.0 != 0), "{}", crate::sdl::error());
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, 0],
            ..Default::default()
        });
        let mut pads = Gamepads::default();
        pads.configure(&Settings {
            controller_mouse: true,
            gamepad_touchpad_as_mouse: true,
            ..Settings::default()
        });
        pads.set_shortcuts(vec![(
            Combo::X,
            crate::shortcuts::Shortcut {
                steps: vec![],
                id: "win".into(),
                name: "win".into(),
                keys: vec!["WIN".into()],
            },
        )]);
        for id in &ids {
            pads.added(*id).unwrap();
        }
        assert_eq!(pads.set_limit(queue.max_controllers()), 1);
        pads.announce_all(&mut queue);
        queue.poll(Instant::now(), false, &mut Vec::new());

        let fifth = ids[4];
        let button = |button: SDL_GamepadButton, down: bool| {
            let mut event: SDL_Event = std::mem::zeroed();
            event.gbutton.r#type = if down {
                SDL_EVENT_GAMEPAD_BUTTON_DOWN
            } else {
                SDL_EVENT_GAMEPAD_BUTTON_UP
            };
            event.gbutton.which = fifth;
            event.gbutton.button = button.0 as u8;
            event.gbutton.down = down;
            event
        };
        let touch = |kind: SDL_EventType, x: f32| {
            let mut event: SDL_Event = std::mem::zeroed();
            event.gtouchpad.r#type = kind;
            event.gtouchpad.which = fifth;
            event.gtouchpad.x = x;
            event.gtouchpad.y = 0.5;
            event
        };
        let mut actions = Vec::new();
        let mut send = |pads: &mut Gamepads, queue: &mut InputQueue, event: SDL_Event| {
            actions.extend(pads.handle(&event, queue));
        };
        // Start held long enough, then A.
        send(
            &mut pads,
            &mut queue,
            button(SDL_GAMEPAD_BUTTON_START, true),
        );
        std::thread::sleep(Duration::from_millis(760));
        send(
            &mut pads,
            &mut queue,
            button(SDL_GAMEPAD_BUTTON_START, false),
        );
        for down in [true, false] {
            send(
                &mut pads,
                &mut queue,
                button(SDL_GAMEPAD_BUTTON_SOUTH, down),
            );
        }
        assert!(!pads.mouse_active());
        // Its touchpad, which is a mouse in the settings, and Select+X.
        send(
            &mut pads,
            &mut queue,
            touch(SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN, 0.2),
        );
        send(
            &mut pads,
            &mut queue,
            touch(SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION, 0.8),
        );
        send(
            &mut pads,
            &mut queue,
            button(SDL_GAMEPAD_BUTTON_TOUCHPAD, true),
        );
        send(
            &mut pads,
            &mut queue,
            button(SDL_GAMEPAD_BUTTON_TOUCHPAD, false),
        );
        for down in [true, false] {
            send(&mut pads, &mut queue, button(SDL_GAMEPAD_BUTTON_BACK, down));
            send(&mut pads, &mut queue, button(SDL_GAMEPAD_BUTTON_WEST, down));
        }
        assert!(actions.is_empty(), "{actions:?}");
        assert!(
            queue.is_empty(),
            "the PC hears nothing of the fifth controller"
        );

        // The Control Center's switch takes the first controller the PC has.
        pads.pads.swap(0, 4);
        assert_eq!(pads.toggle_mouse(&mut queue), Some(true));
        assert!(!pads.pads[0].mouse.active && pads.pads[1].mouse.active);
        // A mouse whose slot goes away is none any more.
        pads.set_limit(1);
        assert!(pads.pads[1].refused && !pads.mouse_active());

        pads.close_all();
        for id in ids {
            SDL_DetachVirtualJoystick(id);
        }
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

fn pad_slots(pads: &Gamepads) -> Vec<Option<u8>> {
    pads.pads.iter().map(Pad::slot).collect()
}

/// A controller the host refused takes the slot of one that is unplugged, and the PC hears its
/// arrival: GFE with five pads, unplug the second, and the fifth becomes player 2.
#[test]
fn a_refused_controller_takes_a_freed_slot() {
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    use nightjar_core::control::HostCapabilities;
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attaches.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar test pad".as_ptr();
        let ids: Vec<_> = (0..5).map(|_| SDL_AttachVirtualJoystick(&desc)).collect();
        assert!(ids.iter().all(|id| id.0 != 0), "{}", crate::sdl::error());

        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, 0],
            ..Default::default()
        });
        let mut pads = Gamepads::default();
        for id in &ids {
            pads.added(*id).unwrap();
        }
        pads.set_limit(queue.max_controllers());
        pads.announce_all(&mut queue);
        assert_eq!(pad_slots(&pads), [Some(0), Some(1), Some(2), Some(3), None]);

        assert_eq!(
            pads.removed(ids[1]),
            Some(1),
            "the PC knew the unplugged one as player 2"
        );
        assert_eq!(
            pad_slots(&pads),
            [Some(0), Some(2), Some(3), Some(1)],
            "the fifth took the freed slot"
        );
        let promoted = pads.pads.iter().find(|pad| pad.id == ids[4]).unwrap();
        assert_eq!(promoted.index, 1);
        assert!(!promoted.announced, "the PC has not heard of it yet");
        assert_eq!(pads.active_mask(), 0x0F, "all four slots are players again");
        assert!(
            pads.refused_notice().is_none(),
            "no controller is left without a slot"
        );

        // The slot's old controller is neutralised, then the new one arrives in it.
        let mut out = Vec::new();
        queue.poll(std::time::Instant::now(), false, &mut out);
        out.clear();
        pads.send_removed(1, &mut queue);
        pads.announce_new(&mut queue);
        assert!(
            pads.pads
                .iter()
                .find(|pad| pad.id == ids[4])
                .unwrap()
                .announced,
            "the PC heard its arrival"
        );
        queue.poll(std::time::Instant::now(), false, &mut out);
        assert!(
            !out.is_empty(),
            "the freed slot's controller reaches the PC"
        );

        pads.close_all();
        for id in ids {
            SDL_DetachVirtualJoystick(id);
        }
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// An idle Steam Controller (2026) wireless puck (`28DE:1304`) must never consume Player 1 or
/// announce a phantom gamepad; a real SDL gamepad gets Player 1 (`0x1`), and when a Steam
/// Controller links through the puck mid-stream it takes Player 2 (`0x3`) and announces cleanly
/// (nightjar#279).
#[test]
fn idle_sc26_puck_yields_player_one_to_real_gamepad_and_announces_on_link() {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use crate::config::Settings;
    use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
    use nightjar_core::control::HostCapabilities;
    use nightjar_core::input::packets::magic;
    use nightjar_policy::sc26_hid::{
        HID_VENDOR_USAGE_PAGE, INPUT_REPORT_WIRELESS_ID, INPUT_REPORT_WIRELESS_SIZE,
        SC26_BLE_PRODUCT_ID, SC26_PUCK_PRODUCT_ID, SC26_USB_PRODUCT_ID, VALVE_VENDOR_ID,
        WIRELESS_EVENT_DISCONNECT, WIRELESS_EVENT_REPORT_ID, sc26_btn,
    };
    use rubylight_protocol::steam_controller::LI_CTYPE_STEAM;

    #[derive(Default)]
    struct MockState {
        devices: Vec<HidDeviceInfo>,
        reports: VecDeque<Vec<u8>>,
    }
    struct MockDev(Arc<Mutex<MockState>>);
    impl HidDevice for MockDev {
        fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
            let Some(pkt) = self.0.lock().unwrap().reports.pop_front() else {
                return Ok(0);
            };
            let n = pkt.len().min(buf.len());
            buf[..n].copy_from_slice(&pkt[..n]);
            Ok(n)
        }
        fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
            Ok(report.len())
        }
        fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
            Ok(report.len())
        }
        fn get_feature_report(&mut self, _buf: &mut [u8]) -> Result<usize, String> {
            Ok(0)
        }
    }
    struct MockBackend(Arc<Mutex<MockState>>);
    impl HidBackend for MockBackend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            self.0.lock().unwrap().devices.clone()
        }
        fn open(&self, path: &str) -> Result<Box<dyn HidDevice>, String> {
            // A controller on its own handle sends state reports; an idle puck has none.
            let puck =
                self.0.lock().unwrap().devices.iter().any(|d| {
                    d.path == path && nightjar_policy::sc26_hid::is_sc26_puck(d.vid, d.pid)
                });
            let device = MockDev(Arc::clone(&self.0));
            Ok(if puck {
                Box::new(device)
            } else {
                crate::steam_controller_2026::reporting_for_test(device)
            })
        }
    }

    let drain_pkts = |q: &mut InputQueue| -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        q.poll(std::time::Instant::now(), false, &mut out);
        out.into_iter().map(|p| p.data).collect()
    };
    let pkt_magic = |pkt: &[u8]| u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);

    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the virtual joystick is detached before teardown.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let each = Settings::default();
        let puck_state = Arc::new(Mutex::new(MockState {
            devices: vec![HidDeviceInfo {
                path: "/dev/hidraw-puck".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_PUCK_PRODUCT_ID,
                usage_page: HID_VENDOR_USAGE_PAGE,
                interface_number: 2,
                busid: Some("1-1".into()),
            }],
            reports: VecDeque::new(),
        }));
        let mut pads = Gamepads {
            sc26: Sc26Manager::with_backend(Arc::new(MockBackend(Arc::clone(&puck_state)))),
            ..Default::default()
        };
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            ..Default::default()
        });
        let _ = drain_pkts(&mut queue);

        // 1. Idle puck alone: launch_mask == 0, active_mask == 0, announce_all announces 0 pads.
        pads.prepare_sc26_announce();
        assert!(!pads.has_sc26());
        assert_eq!(pads.launch_mask(&each), 0);
        assert_eq!(pads.active_mask(), 0);
        assert!(
            pads.launch_controllers(&each, &Default::default())
                .is_empty()
        );
        pads.announce_all(&mut queue);
        assert!(
            drain_pkts(&mut queue).is_empty(),
            "idle puck alone must not send any controller arrival"
        );

        // 2. Attach a real SDL gamepad alongside the idle puck: real gamepad gets Player 1 (0x1).
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"GameSir Xbox Controller".as_ptr();
        let pad_id = SDL_AttachVirtualJoystick(&desc);
        assert!(pad_id.0 != 0, "{}", crate::sdl::error());
        pads.added(pad_id).unwrap();
        assert_eq!(pads.pads[0].index, 0);
        assert_eq!(pads.pads[0].sent_as, 0);
        assert_eq!(pads.launch_mask(&each), 0x1);
        assert_eq!(pads.active_mask(), 0x1);
        pads.announce_all(&mut queue);
        let arrivals: Vec<_> = drain_pkts(&mut queue)
            .into_iter()
            .filter(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL)
            .collect();
        assert_eq!(arrivals.len(), 1);
        assert_eq!(arrivals[0][8], 0, "only real gamepad at Player 1 arrives");

        // 3. Steam Controller links on the idle puck mid-stream: gets Player 2 (0x3) and announces.
        let mut r45 = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
        r45[0] = INPUT_REPORT_WIRELESS_ID;
        r45[2..6].copy_from_slice(&sc26_btn::A.to_le_bytes());
        puck_state.lock().unwrap().reports.push_back(r45);
        let _ = pads.poll_sc26(Some(&mut queue), true);
        assert!(pads.has_sc26());
        assert_eq!(pads.active_mask(), 0x3);
        assert_eq!(pads.launch_mask(&each), 0x3);
        let linked_arrivals: Vec<_> = drain_pkts(&mut queue)
            .into_iter()
            .filter(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL)
            .collect();
        assert_eq!(linked_arrivals.len(), 1);
        assert_eq!(linked_arrivals[0][8], 1, "linked SC26 takes Player 2");
        assert_eq!(linked_arrivals[0][9], LI_CTYPE_STEAM);

        // Both drivers contribute to Single player, even when only one changes.
        pads.configure(&Settings {
            multi_controller: false,
            ..Default::default()
        });
        pads.pads[0].buttons = button::B;
        let mut report = vec![0u8; INPUT_REPORT_WIRELESS_SIZE];
        report[0] = INPUT_REPORT_WIRELESS_ID;
        report[2..6].copy_from_slice(&sc26_btn::X.to_le_bytes());
        puck_state.lock().unwrap().reports.push_back(report);
        pads.poll_sc26(Some(&mut queue), true);
        let packets = drain_pkts(&mut queue);
        let state = packets.iter().rfind(|p| p.len() >= 28).unwrap();
        assert_eq!(
            u16::from_le_bytes([state[16], state[17]]),
            (button::B | button::X) as u16
        );
        assert_eq!(pads.peers(pad_id, true).unwrap()[1].buttons, button::X);
        pads.configure(&each);

        // 4. Wireless disconnect returns puck to idle and leaves real gamepad at Player 1 (0x1).
        puck_state
            .lock()
            .unwrap()
            .reports
            .push_back(vec![WIRELESS_EVENT_REPORT_ID, WIRELESS_EVENT_DISCONNECT]);
        let _ = pads.poll_sc26(Some(&mut queue), true);
        assert!(!pads.has_sc26());
        assert_eq!(pads.active_mask(), 0x1);
        assert_eq!(pads.launch_mask(&each), 0x1);

        // 5. Wired 0x1302 and BLE 0x1303 are still immediately linked and announced at startup.
        for (pid, path, iface) in [
            (SC26_USB_PRODUCT_ID, "/dev/hidraw-usb", 2),
            (SC26_BLE_PRODUCT_ID, "ble://sc26", -1),
        ] {
            let st = Arc::new(Mutex::new(MockState {
                devices: vec![HidDeviceInfo {
                    path: path.into(),
                    vid: VALVE_VENDOR_ID,
                    pid,
                    usage_page: HID_VENDOR_USAGE_PAGE,
                    interface_number: iface,
                    busid: None,
                }],
                reports: VecDeque::new(),
            }));
            let mut immediate = Gamepads {
                sc26: Sc26Manager::with_backend(Arc::new(MockBackend(st))),
                ..Default::default()
            };
            let mut q = InputQueue::new(&HostCapabilities {
                app_version: [7, 1, 431, -1],
                ..Default::default()
            });
            let _ = drain_pkts(&mut q);
            immediate.prepare_sc26_announce();
            assert!(immediate.has_sc26());
            assert_eq!(immediate.launch_mask(&each), 0x1);
            assert_eq!(immediate.active_mask(), 0x1);
            immediate.announce_all(&mut q);
            let immediate_arrivals: Vec<_> = drain_pkts(&mut q)
                .into_iter()
                .filter(|p| pkt_magic(p) == magic::CONTROLLER_ARRIVAL)
                .collect();
            assert_eq!(immediate_arrivals.len(), 1);
            assert_eq!(immediate_arrivals[0][8], 0);
            assert_eq!(immediate_arrivals[0][9], LI_CTYPE_STEAM);
            immediate.close_all();
        }

        pads.close_all();
        SDL_DetachVirtualJoystick(pad_id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// A PC's and a game's remaps play for their stream alone: in the launch's list, on the controllers
/// there are and one that comes meanwhile, and not on split screen's other side or afterwards.
#[test]
fn a_games_remaps_last_for_its_stream() {
    use crate::config::Settings;
    use crate::controller_layers::{ControlLayer, MappingLayers};
    use nightjar_core::input::packets::button;
    use nightjar_policy::controller::map_layers::Target;
    const PADDLE1: usize = 16;
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attaches.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar test pad".as_ptr();
        let ids = [0; 3].map(|_| SDL_AttachVirtualJoystick(&desc));
        let settings = Settings::default();
        let mut pads = Gamepads::default();
        pads.configure(&settings);
        pads.added(ids[0]).unwrap();
        let key = pads.pads[0].key.clone();
        let mut main = Mapping::default();
        main.buttons[PADDLE1] = Some(button::A);
        pads.apply_pad_mapping(&key, &main);

        let remap = |target| {
            let mut layer = ControlLayer::default();
            layer.set_button(PADDLE1, Some(target));
            std::collections::BTreeMap::from([(key.clone(), layer)])
        };
        let layers = MappingLayers {
            pc: remap(Target::To(i64::from(button::B))),
            game: remap(Target::Own),
        };
        let buttons = |list: String| -> u32 {
            let first = list.split(',').next().unwrap();
            first.split(':').nth(3).unwrap().parse().unwrap()
        };
        let plain = buttons(pads.launch_controllers(&settings, &Default::default()));
        let game = buttons(pads.launch_controllers(&settings, &layers));
        assert_eq!(plain & button::PADDLE1, 0, "the main mapping makes it A");
        assert_eq!(game & button::PADDLE1, button::PADDLE1);
        assert_eq!(pads.pads[0].mapping, main, "the list changes nothing yet");

        pads.set_layers(layers.clone());
        pads.added(ids[1]).unwrap();
        assert!(
            pads.pads
                .iter()
                .all(|p| p.mapping.buttons[PADDLE1].is_none())
        );
        assert_eq!(pads.mappings[&key], main, "the main mapping stays as saved");

        // The other side has the main mapping until its own stream begins.
        let mut second = pads.for_second_side(&settings);
        second.added(ids[2]).unwrap();
        assert_eq!(second.pads[0].mapping, main);
        second.set_layers(MappingLayers {
            pc: layers.pc,
            ..Default::default()
        });
        assert_eq!(second.pads[0].mapping.buttons[PADDLE1], Some(button::B));
        // The first side plays on, and has the other's controller with its own remaps.
        pads.take_back(second, |pads, id| pads.added(id).unwrap());
        assert_eq!(pads.pads.len(), 3);
        assert!(
            pads.pads
                .iter()
                .all(|p| p.mapping.buttons[PADDLE1].is_none())
        );

        pads.set_layers(Default::default());
        assert!(pads.pads.iter().all(|p| p.mapping == main));
        pads.close_all();
        for id in ids {
            SDL_DetachVirtualJoystick(id);
        }
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// A Steam Controller (2026) is read beside SDL: a game's remaps reach it as they do SDL's, in the
/// launch's list, on arrival and in play, and are gone after the stream.
#[test]
fn a_steam_controller_plays_with_a_games_remaps() {
    use crate::config::Settings;
    use crate::controller_layers::{ControlLayer, MappingLayers};
    use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
    use nightjar_core::control::negotiation::HostCapabilities;
    use nightjar_core::input::packets::{button, magic};
    use nightjar_policy::controller::map_layers::Target;
    use nightjar_policy::sc26_hid::{
        HID_VENDOR_USAGE_PAGE, INPUT_REPORT_ID, INPUT_REPORT_SIZE, SC26_USB_PRODUCT_ID,
        VALVE_VENDOR_ID, sc26_btn,
    };
    use std::sync::{Arc, Mutex};
    type Reports = Arc<Mutex<Vec<Vec<u8>>>>;
    struct Device(Reports);
    impl HidDevice for Device {
        fn read_timeout(&mut self, buf: &mut [u8], _: i32) -> Result<usize, String> {
            let mut reports = self.0.lock().unwrap();
            if reports.is_empty() {
                return Ok(0);
            }
            let report = reports.remove(0);
            buf[..report.len()].copy_from_slice(&report);
            Ok(report.len())
        }
        fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
            Ok(report.len())
        }
        fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
            Ok(report.len())
        }
        fn get_feature_report(&mut self, _: &mut [u8]) -> Result<usize, String> {
            Ok(0)
        }
    }
    struct Backend(Reports);
    impl HidBackend for Backend {
        fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
            vec![HidDeviceInfo {
                path: "/dev/hidraw-usb".into(),
                vid: VALVE_VENDOR_ID,
                pid: SC26_USB_PRODUCT_ID,
                usage_page: HID_VENDOR_USAGE_PAGE,
                interface_number: 2,
                busid: Some("1-1".into()),
            }]
        }
        fn open(&self, _: &str) -> Result<Box<dyn HidDevice>, String> {
            Ok(crate::steam_controller_2026::reporting_for_test(Device(
                Arc::clone(&self.0),
            )))
        }
    }

    const PADDLE1: usize = 16;
    let key = format!("usb:{VALVE_VENDOR_ID:04x}:{SC26_USB_PRODUCT_ID:04x}");
    let settings = Settings::default();
    let reports = Reports::default();
    let mut pads = Gamepads {
        sc26: Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&reports)))),
        ..Default::default()
    };
    let mut main = Mapping::default();
    main.buttons[PADDLE1] = Some(button::A);
    pads.apply_pad_mapping(&key, &main);
    let mut layer = ControlLayer::default();
    layer.set_button(PADDLE1, Some(Target::To(i64::from(button::B))));
    let layers = MappingLayers {
        game: std::collections::BTreeMap::from([(key.clone(), layer)]),
        ..Default::default()
    };
    pads.prepare_sc26_announce();
    assert!(pads.has_sc26());
    let paddle_is_sent = |list: String| {
        let sent: u32 = list.split(':').nth(3).unwrap().parse().unwrap();
        sent & button::PADDLE1 != 0
    };
    let mut kept = MappingLayers::default();
    let mut own = ControlLayer::default();
    own.set_button(PADDLE1, Some(Target::Own));
    kept.game.insert(key, own);
    assert!(!paddle_is_sent(pads.launch_controllers(&settings, &layers)));
    assert!(paddle_is_sent(pads.launch_controllers(&settings, &kept)));

    let mut queue = InputQueue::new(&HostCapabilities {
        app_version: [7, 1, 431, -1],
        ..Default::default()
    });
    let packets = |queue: &mut InputQueue, wanted: u32| -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        queue.poll(std::time::Instant::now(), false, &mut out);
        out.into_iter()
            .map(|p| p.data)
            .filter(|p| u32::from_le_bytes([p[4], p[5], p[6], p[7]]) == wanted)
            .collect()
    };
    let press = |pads: &mut Gamepads, queue: &mut InputQueue| -> u32 {
        for bits in [sc26_btn::R4, 0] {
            let mut report = vec![0; INPUT_REPORT_SIZE];
            report[0] = INPUT_REPORT_ID;
            report[2..6].copy_from_slice(&bits.to_le_bytes());
            reports.lock().unwrap().push(report);
        }
        pads.poll_sc26(Some(queue), true);
        packets(queue, magic::MULTI_CONTROLLER)
            .iter()
            .map(|p| {
                let word = |at: usize| u32::from(u16::from_le_bytes([p[at], p[at + 1]]));
                word(30) << 16 | word(16)
            })
            .fold(0, |all, buttons| all | buttons)
    };
    pads.configure(&settings);
    pads.sc26_disabled = false;
    pads.prepare_sc26_announce();
    pads.announce_all(&mut queue);
    assert_eq!(press(&mut pads, &mut queue), button::A, "the main mapping");
    pads.set_layers(layers);
    assert_eq!(press(&mut pads, &mut queue), button::B, "the game's");
    pads.set_layers(Default::default());
    assert_eq!(press(&mut pads, &mut queue), button::A, "over again");
}

/// What a controller arrives with is what it sends, also with the Nintendo layout.
#[test]
fn the_nintendo_layout_counts_for_the_buttons_a_controller_arrives_with() {
    use crate::config::Settings;
    use nightjar_core::input::packets::button;
    let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
    // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
    unsafe {
        assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
        let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
        desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
        desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
        desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
        desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
        desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
        desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
        desc.name = c"Nightjar test pad".as_ptr();
        let id = SDL_AttachVirtualJoystick(&desc);
        let mut pads = Gamepads::default();
        pads.added(id).unwrap();
        let key = pads.pads[0].key.clone();
        let mut mapping = Mapping::default();
        mapping.buttons[1] = Some(button::X);
        pads.apply_pad_mapping(&key, &mapping);
        for (swap, never) in [(false, button::B), (true, button::A)] {
            let settings = Settings {
                swap_face_buttons: swap,
                ..Settings::default()
            };
            let every = mapping.map_buttons((1 << BUTTON_MAP.len()) - 1, swap);
            assert_eq!(every & never, 0);
            let list = pads.launch_controllers(&settings, &Default::default());
            let sent: u32 = list.split(':').nth(3).unwrap().parse().unwrap();
            assert_eq!(sent, every, "swap {swap}");
        }
        pads.close_all();
        SDL_DetachVirtualJoystick(id);
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}
