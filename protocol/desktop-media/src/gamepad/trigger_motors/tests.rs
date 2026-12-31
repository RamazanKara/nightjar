use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

use super::matching::{Held, Look, Search};
use super::*;
use crate::gamepad::{Gamepads, describe};
use nightjar_core::input::packets::capability;

const SOON: Duration = Duration::from_secs(5);
const LONG: Duration = Duration::from_secs(60);

fn levels(grips: (u16, u16), triggers: (u16, u16)) -> Levels {
    Levels { grips, triggers }
}

/// A controller as both APIs leave it: XInput silences the triggers, and Windows.Gaming.Input
/// sets all four motors.
#[derive(Clone, Default)]
struct Controller(Arc<Mutex<Levels>>);

impl Controller {
    fn xinput(&self, low: u16, high: u16) {
        *self.0.lock().unwrap() = levels((low, high), (0, 0));
    }

    fn runs(&self) -> Levels {
        *self.0.lock().unwrap()
    }
}

/// The real thread's work on a [`Controller`]. Each call into Windows is announced on `calls`, and
/// takes until `go` lets it end, when the controller has the levels.
struct Rig {
    motors: Option<TriggerMotors>,
    controller: Controller,
    calls: Receiver<Levels>,
    go: Sender<Told>,
    thread: Option<JoinHandle<()>>,
}

impl Rig {
    fn new(limit: Duration) -> Self {
        let shared = Shared::new(limit);
        let controller = Controller::default();
        let ((called, calls), (go, going)) = (channel(), channel());
        let thread = std::thread::spawn({
            let (shared, controller) = (Arc::clone(&shared), controller.clone());
            move || {
                work(&shared, |levels| {
                    let _ = called.send(levels);
                    let told = going.recv().unwrap_or(Told::Reached);
                    if told == Told::Reached {
                        *controller.0.lock().unwrap() = levels;
                    }
                    told
                });
            }
        });
        Self {
            motors: Some(TriggerMotors(shared)),
            controller,
            calls,
            go,
            thread: Some(thread),
        }
    }

    fn motors(&self) -> &TriggerMotors {
        self.motors.as_ref().unwrap()
    }

    fn grips(&self, low: u16, high: u16) {
        (self.motors()).grips(low, high, || self.controller.xinput(low, high));
    }

    /// The next call into Windows, which then doesn't return yet.
    fn call(&self) -> Levels {
        self.calls.recv_timeout(SOON).expect("Windows is told")
    }

    /// The next call, which ends with `told`.
    fn told(&self, told: Told) -> Levels {
        let levels = self.call();
        self.go.send(told).unwrap();
        levels
    }

    fn quiet(&self) -> bool {
        self.calls.recv_timeout(AGAIN * 4).is_err()
    }

    /// Lets every call end from here on, and the controller go. What it was told last.
    fn end(mut self) -> Option<Levels> {
        self.motors = None;
        (self.go, _) = channel();
        self.thread.take().unwrap().join().unwrap();
        self.calls.try_iter().last()
    }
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
        let triggers = |pads: &Gamepads| describe(&pads.pads[0]).2 & capability::TRIGGER_RUMBLE;
        assert_eq!(triggers(&pads), 0);

        let mut rig = Rig::new(LONG);
        let shared = Arc::clone(&rig.motors().0);
        pads.pads[0].trigger_motors = rig.motors.take();
        assert_ne!(triggers(&pads), 0);
        shared.state().unavailable = true;
        assert_eq!(triggers(&pads), 0, "this Windows can't");
        shared.state().unavailable = false;

        pads.rumble(0, 7, 8);
        assert!(rig.quiet(), "ordinary rumble stays with SDL");
        pads.rumble_triggers(0, 100, 200);
        assert_eq!(rig.told(Told::Reached), levels((7, 8), (100, 200)));
        pads.stop_rumble();
        while rig.told(Told::Reached) != Levels::default() {}
        pads.rumble_triggers(0, 100, 200);
        assert_eq!(rig.told(Told::Reached), levels((0, 0), (100, 200)));
        pads.reset();
        assert_eq!(rig.told(Told::Reached), Levels::default(), "it ends");

        pads.removed(id);
        assert_eq!(rig.end(), None, "the thread ends with the controller");
        assert!(SDL_DetachVirtualJoystick(id));
        SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
    }
}

/// Windows.Gaming.Input sets all four motors at once: the grips' rumble that starts while the
/// triggers are being stopped has to survive that, whichever call ends first.
#[test]
fn grips_that_start_as_the_triggers_stop_keep_running() {
    for ends_before_sdl in [false, true] {
        let rig = Rig::new(LONG);
        rig.motors().triggers(1, 2);
        rig.told(Told::Reached);
        rig.motors().triggers(0, 0);
        assert_eq!(rig.call(), Levels::default(), "being stopped");
        rig.motors().grips(5, 6, || {
            if ends_before_sdl {
                rig.go.send(Told::Reached).unwrap();
            }
            rig.controller.xinput(5, 6);
        });
        if !ends_before_sdl {
            rig.go.send(Told::Reached).unwrap();
        }
        assert_eq!(rig.told(Told::Reached), levels((5, 6), (0, 0)));
        while rig.calls.recv_timeout(AGAIN * 4).is_ok() {
            rig.go.send(Told::Reached).unwrap();
        }
        assert_eq!(rig.controller.runs(), levels((5, 6), (0, 0)));

        rig.grips(0, 0);
        assert_eq!(rig.told(Told::Reached), Levels::default());
        assert!(rig.quiet());
        rig.grips(9, 9);
        assert!(rig.quiet(), "SDL's alone again");
        rig.end();
    }
}

#[test]
fn a_menu_stops_all_four_motors_in_one_step() {
    let rig = Rig::new(LONG);
    rig.motors().triggers(1, 2);
    rig.told(Told::Reached);
    rig.grips(5, 6);
    assert_eq!(rig.call(), levels((5, 6), (1, 2)));
    rig.motors().still(|| rig.controller.xinput(0, 0));
    rig.go.send(Told::Reached).unwrap();
    assert_eq!(rig.told(Told::Reached), Levels::default());
    assert!(rig.quiet());
    assert_eq!(rig.controller.runs(), Levels::default());

    // The thread at its own pace, which may look in between.
    for _ in 0..100 {
        rig.go.send(Told::Reached).unwrap();
    }
    rig.motors().triggers(1, 2);
    rig.grips(5, 6);
    while rig.call() != levels((5, 6), (1, 2)) {}
    rig.motors().still(|| rig.controller.xinput(0, 0));
    while let levels @ Levels { grips: (5, 6), .. } = rig.call() {
        assert_eq!(levels.triggers, (1, 2), "the grips alone");
    }
    rig.end();
}

/// SDL ends a rumble the host doesn't repeat. So does the thread, which nothing wakes then.
#[test]
fn a_stalled_host_leaves_nothing_running() {
    let rig = Rig::new(AGAIN * 2);
    rig.motors().triggers(1, 2);
    assert_eq!(rig.told(Told::Reached), levels((0, 0), (1, 2)));
    assert_eq!(rig.told(Told::Reached), Levels::default());
    assert!(rig.quiet());
    rig.motors().triggers(1, 2);
    assert_eq!(rig.told(Told::Reached), levels((0, 0), (1, 2)), "it's back");
    rig.end();

    let rig = Rig::new(LONG);
    rig.motors().triggers(1, 2);
    rig.told(Told::Reached);
    let ends = || rig.motors().0.state().triggers.until;
    let first = ends();
    rig.motors().triggers(1, 2);
    assert!(ends() > first, "the host repeated it");
    assert!(rig.quiet(), "which the controller needn't hear");
    rig.end();
}

/// SDL repeats the grips every two seconds on its own, and that silences the triggers.
#[test]
fn triggers_come_back_after_sdl_repeats_the_grips() {
    let rig = Rig::new(LONG);
    rig.grips(5, 6);
    rig.motors().triggers(1, 2);
    let both = levels((5, 6), (1, 2));
    assert_eq!(rig.told(Told::Reached), both);
    rig.controller.xinput(5, 6);
    assert_eq!(rig.told(Told::Reached), both);
    assert_eq!(rig.call(), both);
    assert_eq!(rig.controller.runs(), both);
    rig.end();
}

/// Windows drops what it is told before it has heard from the controller.
#[test]
fn a_controller_is_told_again_until_it_is_there() {
    let rig = Rig::new(LONG);
    rig.motors().triggers(1, 2);
    for told in [Told::NotFound, Told::Unheard, Told::Reached] {
        assert_eq!(rig.told(told), levels((0, 0), (1, 2)));
    }
    assert!(rig.quiet());
    assert_eq!(rig.end(), Some(Levels::default()), "still as it goes");
}

const A: Held = Held {
    buttons: 0x1000,
    axes: [0.0; 6],
};
const B: Held = Held {
    buttons: 0x2000,
    axes: [0.0; 6],
};
const STILL: Held = Held {
    buttons: 0,
    axes: [0.0, 0.0, 0.031, -0.02, 0.0, 0.0],
};

fn only(player: Held, others: &[Held], gamepads: &[Option<Held>]) -> Option<usize> {
    let look = Look {
        player,
        others: others.to_vec(),
        gamepads: gamepads.to_vec(),
    };
    look.only()
}

#[test]
fn with_several_controllers_only_a_certain_one_shakes() {
    assert_eq!(only(A, &[B], &[Some(B), Some(A)]), Some(1));
    let pulled = Held {
        axes: [0.0, 1.0, 0.2, -0.1, 0.0, 0.0],
        ..STILL
    };
    assert_eq!(
        only(pulled, &[STILL], &[Some(pulled), Some(STILL)]),
        Some(0)
    );
    assert_eq!(only(A, &[B], &[Some(A), Some(A)]), None, "two fit");
    assert_eq!(
        only(A, &[A], &[Some(A), Some(STILL)]),
        None,
        "another holds it so"
    );
    let idle = [Some(STILL), Some(Held::default())];
    assert_eq!(
        only(STILL, &[Held::default()], &idle),
        None,
        "in still hands"
    );
    assert_eq!(only(A, &[B], &[None, Some(B)]), None, "not heard from yet");
    assert_eq!(only(A, &[B], &[Some(A)]), None, "one isn't listed yet");
    assert_eq!(only(STILL, &[], &[None]), Some(0), "there is no other");
    assert_eq!(only(A, &[], &[]), None);
}

/// The two APIs are a few milliseconds apart: as a button goes from one player to the other,
/// Windows.Gaming.Input still shows it on the first one's controller.
#[test]
fn a_reading_that_lags_binds_no_other_players_controller() {
    let began = Instant::now();
    let at = |ms| began + Duration::from_millis(ms);
    let mut search = Search::default();
    // Player 0's is gamepad 0. Player 1 has just let go of the button player 0 pressed.
    let late = only(A, &[STILL], &[Some(STILL), Some(A)]);
    assert_eq!(late, Some(1), "one look alone is wrong");
    assert_eq!(search.look(late, at(0)), None);
    let right = only(A, &[STILL], &[Some(A), Some(STILL)]);
    assert_eq!(search.look(right, at(25)), None, "it was another one");
    assert_eq!(search.look(right, at(30)), None, "too soon");
    assert_eq!(search.look(right, at(50)), Some(0));

    let mut search = Search::default();
    assert_eq!(search.look(late, at(0)), None);
    assert_eq!(search.look(None, at(25)), None);
    assert_eq!(search.look(late, at(50)), None, "not in a row");
}
