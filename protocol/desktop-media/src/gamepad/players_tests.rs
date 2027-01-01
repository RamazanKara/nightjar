//! Two controllers change places in a stream: what both hold is let go, the PC knows them by their
//! new numbers, and what the game asks of a number reaches the controller that has it now.

use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::time::{Duration, Instant};

use nightjar_core::control::HostCapabilities;
use nightjar_core::input::packets::button;

use super::*;
use crate::config::Settings;

/// What a virtual controller was told last.
#[derive(Default)]
struct Told {
    rumble: AtomicU32,
    light: AtomicU32,
    audio: AtomicU32,
    player: AtomicU32,
}

impl Told {
    /// # Safety
    /// SDL hands back the `userdata` of [`Couch::sit`], which is leaked.
    unsafe fn of<'a>(userdata: *mut std::ffi::c_void) -> &'a Self {
        unsafe { &*userdata.cast::<Self>() }
    }
}

unsafe extern "C" fn rumble(userdata: *mut std::ffi::c_void, low: u16, high: u16) -> bool {
    let value = u32::from(low) << 16 | u32::from(high);
    unsafe { Told::of(userdata) }.rumble.store(value, SeqCst);
    true
}

unsafe extern "C" fn light(userdata: *mut std::ffi::c_void, r: u8, g: u8, b: u8) -> bool {
    let value = u32::from_be_bytes([0, r, g, b]);
    unsafe { Told::of(userdata) }.light.store(value, SeqCst);
    true
}

unsafe extern "C" fn effect(
    userdata: *mut std::ffi::c_void,
    data: *const std::ffi::c_void,
    size: std::ffi::c_int,
) -> bool {
    // SAFETY: SDL passes size bytes at data for this callback.
    if size == 47 && unsafe { *data.cast::<u8>() } & 0xF0 == 0xF0 {
        unsafe { Told::of(userdata) }.audio.fetch_add(1, SeqCst);
    }
    true
}

unsafe extern "C" fn player(userdata: *mut std::ffi::c_void, number: i32) {
    unsafe { Told::of(userdata) }
        .player
        .store(number as u32, SeqCst);
}

/// Controllers on this PC and a stream's queue.
struct Couch {
    pads: Gamepads,
    queue: InputQueue,
    here: Vec<SDL_JoystickID>,
    _sdl: std::sync::MutexGuard<'static, ()>,
}

impl Couch {
    fn new(replaces: bool) -> Self {
        let sdl = crate::sdl::TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // SAFETY: SDL calls on this test's thread.
        unsafe { assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error()) };
        let mut pads = Gamepads::default();
        pads.configure(&Settings::default());
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        queue.set_controller_identity(true);
        queue.set_replaces_controllers(replaces);
        Self {
            pads,
            queue,
            here: Vec::new(),
            _sdl: sdl,
        }
    }

    fn sit(&mut self, vendor: u16, product: u16) -> (SDL_JoystickID, &'static Told) {
        let pad = self.attach(vendor, product);
        self.pads.added(pad.0).unwrap();
        pad
    }

    fn attach(&mut self, vendor: u16, product: u16) -> (SDL_JoystickID, &'static Told) {
        let told: &'static Told = Box::leak(Box::default());
        // SAFETY: a zeroed description is valid; `told` lives as long as the process.
        let id = unsafe {
            let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
            desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
            desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
            desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
            desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
            desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
            desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
            (desc.vendor_id, desc.product_id) = (vendor, product);
            desc.name = c"Nightjar test pad".as_ptr();
            desc.userdata = (told as *const Told).cast_mut().cast();
            desc.Rumble = Some(rumble);
            desc.SetLED = Some(light);
            desc.SendEffect = Some(effect);
            desc.SetPlayerIndex = Some(player);
            SDL_AttachVirtualJoystick(&desc)
        };
        assert!(id.0 != 0, "{}", crate::sdl::error());
        self.here.push(id);
        (id, told)
    }

    fn start(&mut self) {
        self.pads.set_limit(self.queue.max_controllers());
        self.pads.announce_all(&mut self.queue);
        self.sent();
    }

    fn change(&mut self, id: SDL_JoystickID) -> bool {
        let queue = &mut self.queue;
        self.pads.change_player_with(id.0, None, |f| f(queue))
    }

    fn press(&mut self, id: SDL_JoystickID, button: i32, down: bool) {
        // SAFETY: a zeroed event is valid.
        let mut event: SDL_Event = unsafe { std::mem::zeroed() };
        event.gbutton.r#type = if down {
            SDL_EVENT_GAMEPAD_BUTTON_DOWN
        } else {
            SDL_EVENT_GAMEPAD_BUTTON_UP
        };
        event.gbutton.which = id;
        event.gbutton.button = button as u8;
        event.gbutton.down = down;
        self.pads.handle(&event, &mut self.queue);
    }

    fn sent(&mut self) -> Vec<Sent> {
        let mut packets = Vec::new();
        let later = Instant::now() + Duration::from_millis(50);
        self.queue.drain(later, false, &mut packets);
        packets.iter().filter_map(|p| Sent::read(&p.data)).collect()
    }

    fn numbers(&self) -> Vec<(u32, u8)> {
        let rows = self.pads.player_rows();
        rows.iter().map(|row| (row.id, row.player)).collect()
    }
}

impl Drop for Couch {
    fn drop(&mut self) {
        self.pads.close_all();
        for id in &self.here {
            // SAFETY: attached by `sit`.
            unsafe { SDL_DetachVirtualJoystick(*id) };
        }
        // SAFETY: matches `new`.
        unsafe { SDL_QuitSubSystem(SDL_INIT_GAMEPAD) };
    }
}

/// What the PC reads of a packet about a controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent {
    State { number: u8, mask: u16, buttons: u16 },
    Arrival { number: u8, mask: u8, kind: u8 },
}

impl Sent {
    fn read(data: &[u8]) -> Option<Self> {
        let word = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
        match u32::from_le_bytes(data.get(4..8)?.try_into().ok()?) {
            0x0C => Some(Self::State {
                number: word(10) as u8,
                mask: word(12),
                buttons: word(16),
            }),
            0x5500_0004 => Some(Self::Arrival {
                number: data[8],
                mask: 0,
                kind: data[9],
            }),
            _ => None,
        }
    }
}

const XBOX: (u16, u16) = (0x045e, 0x0b13);
const DUALSENSE: (u16, u16) = (0x054c, 0x0ce6);
const A: i32 = SDL_GAMEPAD_BUTTON_SOUTH.0;

fn state(number: u8, buttons: u32) -> Sent {
    Sent::State {
        number,
        mask: 3,
        buttons: buttons as u16,
    }
}

fn arrival(number: u8, kind: u8) -> Sent {
    Sent::Arrival {
        number,
        mask: 0,
        kind,
    }
}

#[test]
fn two_controllers_change_places_in_a_stream() {
    let mut couch = Couch::new(true);
    let (xbox, xbox_told) = couch.sit(XBOX.0, XBOX.1);
    let (sense, sense_told) = couch.sit(DUALSENSE.0, DUALSENSE.1);
    couch.start();
    couch.press(xbox, A, true);
    couch.press(sense, SDL_GAMEPAD_BUTTON_EAST.0, true);
    assert_eq!(couch.sent(), [state(0, button::A), state(1, button::B)]);

    assert!(couch.change(sense));
    assert_eq!(couch.numbers(), [(sense.0, 0), (xbox.0, 1)]);
    let sent = couch.sent();
    let first_arrival = sent
        .iter()
        .position(|s| matches!(s, Sent::Arrival { .. }))
        .unwrap();
    // Everything held is let go under the old numbers, before either has a new one.
    for number in [0, 1] {
        assert!(
            sent[..first_arrival].contains(&state(number, 0)),
            "{sent:?}"
        );
    }
    // The DualSense stays one, and neither number is ever without its controller.
    let arrivals: Vec<_> = (sent.iter().copied())
        .filter(|s| matches!(s, Sent::Arrival { .. }))
        .collect();
    assert_eq!(arrivals.len(), 2);
    assert!(arrivals.contains(&arrival(0, CTYPE_PS)), "{sent:?}");
    assert!(arrivals.contains(&arrival(1, CTYPE_XBOX)), "{sent:?}");
    assert!(
        sent.iter()
            .all(|s| !matches!(s, Sent::State { mask, .. } if *mask != 3)),
        "{sent:?}"
    );

    // Input goes under the new number.
    couch.press(sense, A, true);
    assert_eq!(couch.sent(), [state(0, button::A)]);
    // Player 1's rumble reaches the other controller now, and only that.
    couch.pads.rumble(0, 0x1111, 0x2222);
    assert_eq!(sense_told.rumble.load(SeqCst), 0x1111_2222);
    assert_eq!(xbox_told.rumble.load(SeqCst), 0);
    // The player lights follow too.
    assert_eq!(sense_told.player.load(SeqCst), 0);
    assert_eq!(xbox_told.player.load(SeqCst), 1);
}

#[test]
fn what_the_game_set_for_a_number_goes_to_the_controller_that_has_it_now() {
    let mut couch = Couch::new(true);
    let (first, first_told) = couch.sit(DUALSENSE.0, DUALSENSE.1);
    let (second, second_told) = couch.sit(DUALSENSE.0, DUALSENSE.1);
    couch.start();
    couch.pads.set_led(0, 0xFF, 0x80, 0);
    couch.pads.rumble(0, 0x7000, 0x7000);
    couch.pads.set_motion(0, motion_type::GYRO, 250, None);
    let trigger = [7u8; 10];
    couch
        .pads
        .adaptive_triggers(0, 0x0C, 2, 2, &trigger, &trigger);

    assert!(couch.change(second));
    assert_eq!(first_told.rumble.load(SeqCst), 0, "its rumble ended");
    assert_eq!(second_told.light.load(SeqCst), 0xFF_8000);
    assert_ne!(first_told.light.load(SeqCst), 0xFF_8000, "its own again");
    let asked = couch.pads.asked.get();
    assert_eq!((asked[0].motion, asked[1].motion), ([0, 250], [0, 0]));
    let memory = couch.pads.trigger_memory.borrow();
    assert!(memory.0[0].left.is_some() && memory.0[1].left.is_none());
    drop(memory);

    // And back.
    assert!(couch.change(first));
    assert_eq!(first_told.light.load(SeqCst), 0xFF_8000);
    assert_eq!(couch.numbers(), [(first.0, 0), (second.0, 1)]);
}

/// A host that keeps the type it plugged first has to see the number leave, one at a time.
#[test]
fn a_host_that_ignores_a_second_arrival_sees_the_number_leave_first() {
    let mut couch = Couch::new(false);
    couch.sit(XBOX.0, XBOX.1);
    let (sense, _) = couch.sit(DUALSENSE.0, DUALSENSE.1);
    couch.start();
    assert!(couch.change(sense));
    let sent: Vec<_> = (couch.sent().into_iter())
        .filter(|s| matches!(s, Sent::Arrival { .. }) || *s != state(0, 0) && *s != state(1, 0))
        .collect();
    let gone = |number: u8| Sent::State {
        number,
        mask: 3 & !(1 << number),
        buttons: 0,
    };
    assert_eq!(
        sent,
        [
            gone(1),
            arrival(1, CTYPE_XBOX),
            gone(0),
            arrival(0, CTYPE_PS)
        ]
    );

    // Two of one type: nothing has to leave.
    let mut couch = {
        drop(couch);
        Couch::new(false)
    };
    couch.sit(XBOX.0, XBOX.1);
    let (second, _) = couch.sit(XBOX.0, XBOX.1);
    couch.start();
    assert!(couch.change(second));
    assert!((couch.sent().iter()).all(|s| !matches!(s, Sent::State { mask, .. } if *mask != 3)));
}

#[test]
fn one_that_drops_out_gets_its_number_back_and_before_a_stream_the_order_closes_up() {
    let mut couch = Couch::new(true);
    let (xbox, _) = couch.sit(XBOX.0, XBOX.1);
    let (sense, _) = couch.sit(DUALSENSE.0, DUALSENSE.1);
    let (third, _) = couch.sit(0x057e, 0x2009);
    // Before a stream: no PC to tell.
    assert!(couch.pads.change_player(third.0, None));
    assert!(!couch.pads.change_player(third.0, None), "Player 1 already");
    assert_eq!(couch.numbers(), [(third.0, 0), (sense.0, 1), (xbox.0, 2)]);
    couch.start();

    let drop_out = |couch: &mut Couch, id: SDL_JoystickID| {
        couch.pads.removed(id);
        // SAFETY: attached by `sit`.
        unsafe { SDL_DetachVirtualJoystick(id) };
        couch.here.retain(|at| *at != id);
    };
    // Both leave, and come back the other way round.
    drop_out(&mut couch, third);
    drop_out(&mut couch, xbox);
    assert_eq!(
        couch.pads.active_mask(),
        0b010,
        "the one left keeps its number"
    );
    let (xbox, _) = couch.sit(XBOX.0, XBOX.1);
    let (third, _) = couch.sit(0x057e, 0x2009);
    assert_eq!(couch.numbers(), [(third.0, 0), (sense.0, 1), (xbox.0, 2)]);

    // Player 1 is off as the next stream starts: the order closes up, and opens again for it.
    drop_out(&mut couch, third);
    couch.pads.reset();
    assert_eq!(couch.numbers(), [(sense.0, 0), (xbox.0, 1)]);
    let (third, _) = couch.sit(0x057e, 0x2009);
    assert_eq!(couch.numbers(), [(third.0, 0), (sense.0, 1), (xbox.0, 2)]);
}

#[test]
fn without_a_choice_and_with_one_player_everything_stays_as_it_is() {
    let mut couch = Couch::new(true);
    let (only, _) = couch.sit(XBOX.0, XBOX.1);
    couch.start();
    assert!(
        couch.numbers().is_empty(),
        "one controller has nobody to change with"
    );
    assert!(!couch.change(only));
    let (second, _) = couch.sit(XBOX.0, XBOX.1);
    couch.pads.removed(only);
    assert_eq!(couch.pads.pads[0].index, 1, "nobody moves up by itself");
    assert_eq!(couch.pads.pads[0].id.0, second.0);
    couch.sit(XBOX.0, XBOX.1);

    couch.pads.configure(&Settings {
        multi_controller: false,
        ..Default::default()
    });
    assert!(couch.numbers().is_empty());
    assert!(!couch.change(second));
    assert!(
        couch
            .sent()
            .iter()
            .all(|s| !matches!(s, Sent::Arrival { .. }))
    );
}

#[test]
fn hello_reaches_one_controller_and_none_with_vibration_off() {
    let mut couch = Couch::new(true);
    let (first, first_told) = couch.sit(XBOX.0, XBOX.1);
    let (second, second_told) = couch.sit(XBOX.0, XBOX.1);
    couch.pads.configure(&Settings {
        rumble_feel: nightjar_policy::rumble::RumbleFeel::Off,
        ..Default::default()
    });
    couch.pads.say_hello(second.0);
    assert_eq!(second_told.rumble.load(SeqCst), 0);
    couch.pads.configure(&Settings::default());
    assert!(!couch.pads.change_player(first.0, None));
    assert_eq!(first_told.rumble.load(SeqCst), 0);
    assert!(couch.pads.change_player(second.0, None));
    assert_ne!(second_told.rumble.load(SeqCst), 0);
    assert_eq!(first_told.rumble.load(SeqCst), 0);
}

#[test]
fn returning_the_game_light_restores_the_usb_audio_report() {
    let mut couch = Couch::new(true);
    let (id, told) = couch.sit(DUALSENSE.0, DUALSENSE.1);
    // SAFETY: the dummy backend and the gamepad live on this test's SDL thread.
    unsafe {
        SDL_SetHint(SDL_HINT_AUDIO_DRIVER, c"dummy".as_ptr());
        assert!(SDL_InitSubSystem(SDL_INIT_AUDIO));
    }
    let pad = &mut couch.pads.pads[0];
    assert_eq!(pad.id.0, id.0);
    pad.audio = Some(
        crate::controller_audio::Audio::open(SDL_AUDIO_DEVICE_DEFAULT_PLAYBACK, pad.handle)
            .unwrap(),
    );
    couch.pads.set_led(0, 7, 8, 9);
    assert_ne!(told.audio.swap(0, SeqCst), 0);
    protocol::give_light_back(&couch.pads.pads[0]);
    let restored = told.audio.load(SeqCst);
    drop(couch.pads.pads[0].audio.take());
    // SAFETY: matches the subsystem initialization above.
    unsafe { SDL_QuitSubSystem(SDL_INIT_AUDIO) };
    assert_eq!(restored, 1);
}

#[test]
fn a_game_stream_host_keeps_both_xbox_slots_even_when_the_physical_types_differ() {
    let mut couch = Couch::new(false);
    couch.queue = InputQueue::new(&HostCapabilities {
        app_version: [7, 1, 431, 0],
        ..Default::default()
    });
    couch.sit(XBOX.0, XBOX.1);
    let (sense, _) = couch.sit(DUALSENSE.0, DUALSENSE.1);
    couch.start();
    assert!(couch.change(sense));
    let sent = couch.sent();
    assert!(!sent.is_empty());
    assert!(
        sent.iter()
            .all(|p| matches!(p, Sent::State { mask: 3, .. })),
        "{sent:?}"
    );
}

#[test]
fn two_swaps_and_a_return_from_sleep_never_revive_a_previous_types_effects() {
    let mut couch = Couch::new(true);
    let (sense, _) = couch.sit(DUALSENSE.0, DUALSENSE.1);
    let (xbox, _) = couch.sit(XBOX.0, XBOX.1);
    couch.start();
    couch.pads.set_led(0, 4, 5, 6);
    couch.pads.set_motion(0, motion_type::GYRO, 250, None);
    couch
        .pads
        .adaptive_triggers(0, 0x0C, 2, 2, &[7; 10], &[7; 10]);
    assert!(couch.change(xbox));
    assert!(couch.change(sense));
    assert_eq!(couch.pads.asked.get()[0], players::Asked::default());
    assert_eq!(
        *couch.pads.trigger_memory.borrow(),
        TriggerMemory::default()
    );
    couch.pads.removed(xbox);
    // SAFETY: attached by sit.
    unsafe { SDL_DetachVirtualJoystick(xbox) };
    couch.here.retain(|at| *at != xbox);
    let (back, _) = couch.sit(XBOX.0, XBOX.1);
    couch.pads.announce_new(&mut couch.queue);
    couch.pads.set_led(0, 4, 5, 6);
    assert!(couch.change(back));
    assert_eq!(couch.pads.asked.get()[0], players::Asked::default());
}

#[test]
fn an_unidentified_pad_replaces_a_known_model_before_arrival() {
    use rubylight_protocol::controller_identity::ControllerIdentity;
    let mut couch = Couch::new(true);
    couch.sit(0x057e, 0x2069);
    let (other, _) = couch.sit(0, 0);
    couch.start();
    assert!(couch.change(other));
    let mut packets = Vec::new();
    couch.queue.drain(
        Instant::now() + Duration::from_millis(50),
        false,
        &mut packets,
    );
    let mut identity = None;
    for packet in packets {
        if let Ok(i) = ControllerIdentity::decode(&packet.data)
            && i.controller == 0
        {
            identity = Some((i.vendor, i.product));
        }
        if matches!(
            Sent::read(&packet.data),
            Some(Sent::Arrival { number: 0, .. })
        ) {
            assert_eq!(identity, Some((0, 0)));
            return;
        }
    }
    panic!("missing replacement");
}

#[test]
fn reconnect_leaves_a_sleeping_players_place_open() {
    let mut couch = Couch::new(true);
    let (a, _) = couch.sit(XBOX.0, XBOX.1);
    let (b, _) = couch.sit(DUALSENSE.0, DUALSENSE.1);
    couch.start();
    assert!(couch.change(b));
    couch.pads.removed(b);
    // SAFETY: attached by sit.
    unsafe { SDL_DetachVirtualJoystick(b) };
    couch.here.retain(|at| *at != b);
    couch.pads.keep_players_for_reconnect();
    couch.pads.reset();
    couch.pads.configure(&Settings::default());
    couch.start();
    assert_eq!(couch.pads.active_mask(), 2);
    let (back, _) = couch.sit(DUALSENSE.0, DUALSENSE.1);
    assert_eq!(couch.numbers(), [(back.0, 0), (a.0, 1)]);
}

#[test]
fn local_outputs_never_take_the_physical_controllers_place() {
    let mut couch = Couch::new(true);
    let settings = Settings {
        multi_controller: true,
        controllers: true,
        ..Default::default()
    };
    couch.pads.configure(&settings);
    couch.pads.filter_host_controllers(true);
    // Two co-op players' outputs and an identical model on the desk. The second
    // output arrives during play. Stand in only for the OS identity lookup.
    let (first, one) = couch.attach(XBOX.0, XBOX.1);
    couch.pads.local_outputs.push(first);
    couch.pads.added(first).unwrap();
    let (desk, real) = couch.sit(XBOX.0, XBOX.1);
    assert_eq!(couch.pads.launch_mask(&settings), 1);
    assert_eq!(couch.pads.pads[0].id.0, desk.0);
    let list = couch
        .pads
        .launch_controllers(&settings, &Default::default());
    assert_eq!(list.split(',').count(), 1);
    assert!(list.starts_with("0:"));
    couch.start();
    let (second, two) = couch.attach(XBOX.0, XBOX.1);
    couch.pads.local_outputs.push(second);
    couch.pads.added(second).unwrap();
    couch.press(first, A, true);
    couch.press(second, A, true);
    assert!(couch.sent().is_empty());
    couch.press(desk, A, true);
    assert_eq!(
        couch.sent(),
        [Sent::State {
            number: 0,
            mask: 1,
            buttons: button::A as u16
        }]
    );
    couch.pads.rumble(0, 0x1111, 0x2222);
    assert_ne!(real.rumble.load(SeqCst), 0);
    assert_eq!((one.rumble.load(SeqCst), two.rumble.load(SeqCst)), (0, 0));
}

#[test]
fn local_outputs_can_play_on_a_different_pc_and_never_drive_the_local_menu() {
    let mut couch = Couch::new(true);
    couch.pads.filter_host_controllers(true);
    let (id, _) = couch.attach(XBOX.0, XBOX.1);
    couch.pads.local_outputs.push(id);
    couch.pads.added(id).unwrap();
    // SAFETY: SDL events may be zero initialized.
    let mut event: SDL_Event = unsafe { std::mem::zeroed() };
    event.gbutton.r#type = SDL_EVENT_GAMEPAD_BUTTON_DOWN;
    event.gbutton.which = id;
    assert!(couch.pads.suppresses_output_event(&event));
    couch.pads.filter_host_controllers(false);
    assert!(!couch.pads.suppresses_output_event(&event));
    assert_eq!(couch.pads.connected_count(), 1);
    couch.pads.launcher_host(None);
    couch.pads.back_in_launcher();
    assert_eq!(couch.pads.connected_count(), 1);
    couch
        .pads
        .launcher_host(Some(std::net::Ipv4Addr::LOCALHOST.into()));
    assert_eq!(couch.pads.connected_count(), 0);
    assert!(couch.pads.suppresses_output_event(&event));
    couch.pads.removed(id);
    assert!(couch.pads.local_outputs.is_empty());
}

#[test]
fn local_outputs_are_rechecked_before_launch_and_can_feed_the_remote_split() {
    let mut couch = Couch::new(true);
    let (id, _) = couch.sit(XBOX.0, XBOX.1);
    // The host's mark arrived after the pad. Forwarding to a second
    // computer should work even if another side filters the same id.
    couch.pads.remember_output(id);
    let mut other = Gamepads::default();
    other.filter_host_controllers(true);
    other.remember_output(id);
    // SAFETY: the button event is initialized before dispatch.
    let mut event: SDL_Event = unsafe { std::mem::zeroed() };
    event.gbutton.r#type = SDL_EVENT_GAMEPAD_BUTTON_DOWN;
    event.gbutton.which = id;
    assert!(!other.consume_output_event(&event, Some(&couch.pads), |_| panic!("remote pad")));
    couch.pads.filter_host_controllers(true);
    assert_eq!(couch.pads.connected_count(), 0);
    let destination =
        |peer| crate::network::controller_address("computer.local", peer, Some("127.0.0.1"));
    couch.pads.launcher_host(destination(None));
    assert_eq!(couch.pads.connected_count(), 1);
    // Only the actual peer changed, the hostname and LocalIP stayed the same.
    couch
        .pads
        .launcher_host(destination(Some(std::net::Ipv4Addr::LOCALHOST.into())));
    assert_eq!(couch.pads.connected_count(), 0);
    couch
        .pads
        .launcher_host(destination(Some("192.0.2.1".parse().unwrap())));
    assert_eq!(couch.pads.connected_count(), 1);
}
