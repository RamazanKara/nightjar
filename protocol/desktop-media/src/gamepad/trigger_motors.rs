//! Trigger rumble for Xbox One and Series controllers on Windows, which SDL reads through XInput:
//! XInput knows only the two motors in the grips, so the host's trigger rumble ended there
//! (Rubylight#518). Windows.Gaming.Input has all four. Input and ordinary rumble stay with SDL;
//! a controller's own thread has the triggers, as Windows.Gaming.Input takes a moment to start and
//! a call may wait for the controller. It starts with the controller: Windows drops the rumble for
//! one it hasn't heard from since.
//!
//! SDL's other drivers for these controllers would bring the triggers too, but read the controller
//! in another way for everyone. SDL leaves Raw Input off because Windows can stop reporting it
//! until the PC restarts (libsdl-org/SDL#13047).

use std::cell::Cell;
use std::sync::mpsc::Sender;

use sdl3_sys::everything::*;

/// What the host wants from the motors, 0-65535: grips (low, high) and triggers (left, right).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Levels {
    pub(super) grips: (u16, u16),
    pub(super) triggers: (u16, u16),
}

/// The four motors of one controller whose triggers SDL can't reach.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) struct TriggerMotors {
    wanted: Cell<Levels>,
    /// What Windows.Gaming.Input was told last. It sets all four motors at once, so it also has
    /// the grips from the first trigger rumble until everything is still.
    told: Cell<Levels>,
    /// The thread's inbox.
    orders: Sender<Levels>,
}

impl TriggerMotors {
    pub(super) fn new(orders: Sender<Levels>) -> Self {
        Self {
            wanted: Cell::default(),
            told: Cell::default(),
            orders,
        }
    }

    /// The grips' new level, which SDL has set already. XInput may have silenced the triggers
    /// with it, and stops nothing that Windows.Gaming.Input started.
    pub(super) fn grips(&self, low: u16, high: u16) {
        let triggers = self.wanted.get().triggers;
        self.wanted.set(Levels {
            grips: (low, high),
            triggers,
        });
        if triggers != (0, 0) || self.told.get() != Levels::default() {
            self.tell();
        }
    }

    pub(super) fn triggers(&self, left: u16, right: u16) {
        let wanted = self.wanted.get();
        if wanted.triggers == (left, right) {
            return;
        }
        self.wanted.set(Levels {
            triggers: (left, right),
            ..wanted
        });
        self.tell();
    }

    /// Everything off, for a menu over the game and the end of a stream.
    pub(super) fn still(&self) {
        self.triggers(0, 0);
        self.grips(0, 0);
    }

    fn tell(&self) {
        let levels = self.wanted.get();
        self.told.set(levels);
        let _ = self.orders.send(levels);
    }
}

/// Whether SDL reads a controller of this kind without its trigger motors. `driver` is the mark
/// SDL's drivers leave in the GUID. Steam Input's virtual gamepad has none to reach.
#[cfg_attr(not(windows), allow(dead_code))]
fn sdl_leaves_out(driver: u8, kind: SDL_GamepadType, steam_virtual: bool) -> bool {
    driver == b'x' && kind == SDL_GAMEPAD_TYPE_XBOXONE && !steam_virtual
}

/// The XInput player in the path SDL gives such a controller.
#[cfg_attr(not(windows), allow(dead_code))]
fn player_in(path: &str) -> Option<u32> {
    path.strip_prefix("XInput#")?.parse().ok()
}

/// A controller's sticks (-1 to 1), triggers (0 to 1) and buttons (XInput's bits).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Held {
    buttons: u16,
    axes: [f64; 6],
}

/// Which of `readings` is the controller that holds `held`. None when two could be: a wrong one
/// would shake in another player's hands.
#[cfg_attr(not(windows), allow(dead_code))]
fn the_one(held: &Held, readings: &[Held]) -> Option<usize> {
    let same = |other: &Held| {
        held.buttons == other.buttons
            && (held.axes.iter().zip(&other.axes)).all(|(a, b)| (a - b).abs() < 0.01)
    };
    let mut fits = (0..readings.len()).filter(|&i| same(&readings[i]));
    fits.next().filter(|_| fits.next().is_none())
}

#[cfg(windows)]
mod windows_gaming_input {
    use std::sync::Once;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
    use std::time::Duration;

    use sdl3_sys::everything::*;
    use windows::Gaming::Input::{Gamepad, GamepadReading, GamepadVibration};
    use windows::Win32::System::Com::CoIncrementMTAUsage;

    use super::{Held, Levels, TriggerMotors, player_in, sdl_leaves_out, the_one};

    /// How soon a controller that wasn't found is looked for again while its triggers should run.
    const AGAIN: Duration = Duration::from_millis(50);

    impl TriggerMotors {
        /// For an open gamepad whose triggers SDL can't reach.
        pub(in crate::gamepad) fn of(
            handle: *mut SDL_Gamepad,
            steam_virtual: bool,
        ) -> Option<Self> {
            // SAFETY: read-only queries on an open gamepad; the path is read before the next call.
            unsafe {
                let guid = SDL_GetJoystickGUID(SDL_GetGamepadJoystick(handle));
                if !sdl_leaves_out(guid.data[14], SDL_GetGamepadType(handle), steam_virtual) {
                    return None;
                }
                let path = SDL_GetGamepadPath(handle);
                if path.is_null() {
                    return None;
                }
                player_in(&std::ffi::CStr::from_ptr(path).to_string_lossy())
                    .and_then(start)
                    .map(Self::new)
            }
        }
    }

    /// Starts the thread for one controller. It ends, motors off, once the sender is gone.
    fn start(player: u32) -> Option<Sender<Levels>> {
        let (orders, inbox) = channel();
        std::thread::Builder::new()
            .name("trigger-rumble".into())
            .spawn(move || run(player, &inbox))
            .inspect_err(|error| eprintln!("nightjar: no trigger rumble: {error}"))
            .ok()?;
        Some(orders)
    }

    fn run(player: u32, inbox: &Receiver<Levels>) {
        static KEEP_COM: Once = Once::new();
        // For good: Windows.Gaming.Input can outlive a library it needs once the last apartment
        // ends, and crashes then (libsdl-org/SDL#5552).
        // SAFETY: takes no input; the cookie, which only serves to undo it, is dropped.
        KEEP_COM.call_once(|| drop(unsafe { CoIncrementMTAUsage() }));
        // Windows listens to the controllers from this first question on.
        let _ = Gamepad::Gamepads();
        let mut wanted = Levels::default();
        let mut gamepad: Option<Gamepad> = None;
        let mut said = false;
        let mut done = true;
        loop {
            let order = if done || wanted == Levels::default() {
                inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                inbox.recv_timeout(AGAIN)
            };
            let gone = match order {
                Ok(levels) => {
                    wanted = inbox.try_iter().last().unwrap_or(levels);
                    false
                }
                Err(RecvTimeoutError::Timeout) => false,
                Err(RecvTimeoutError::Disconnected) => {
                    wanted = Levels::default();
                    true
                }
            };
            if gamepad.is_none() && wanted != Levels::default() {
                let found = find(player);
                if let (Err(error), false) = (&found, said) {
                    eprintln!("nightjar: XInput controller {player}: no trigger rumble: {error}");
                    said = true;
                }
                gamepad = found.ok().flatten();
                if gamepad.is_some() {
                    eprintln!(
                        "nightjar: XInput controller {player}: trigger rumble through Windows.Gaming.Input"
                    );
                }
            }
            // Windows drops the levels without an error until it has heard from the controller.
            let heard = gamepad.as_ref().map(|pad| {
                let reading = pad.GetCurrentReading()?;
                pad.SetVibration(vibration(wanted))?;
                windows::core::Result::Ok(reading.Timestamp != 0)
            });
            done = matches!(heard, Some(Ok(true)));
            if let Some(Err(_)) = heard {
                gamepad = None;
            }
            if gone {
                return;
            }
        }
    }

    fn vibration(levels: Levels) -> GamepadVibration {
        let share = |level: u16| f64::from(level) / f64::from(u16::MAX);
        GamepadVibration {
            LeftMotor: share(levels.grips.0),
            RightMotor: share(levels.grips.1),
            LeftTrigger: share(levels.triggers.0),
            RightTrigger: share(levels.triggers.1),
        }
    }

    /// Windows.Gaming.Input's gamepad for an XInput player. Neither names the other's, so with
    /// several connected it is the one that is held the same way. None: not listed yet (Windows
    /// fills the list some time after the first question), or not certain.
    fn find(player: u32) -> windows::core::Result<Option<Gamepad>> {
        let gamepads: Vec<Gamepad> = Gamepad::Gamepads()?.into_iter().collect();
        let Some(xinput) = XInput::load() else {
            return Ok(None);
        };
        let players = (0..4).filter(|&p| xinput.held(p).is_some()).count();
        if gamepads.len() < players {
            return Ok(None);
        }
        if let ([only], 1) = (&gamepads[..], players) {
            return Ok(Some(only.clone()));
        }
        let before = xinput.held(player);
        let readings = (gamepads.iter())
            .map(|pad| pad.GetCurrentReading().map(|reading| held(&reading)))
            .collect::<Result<Vec<_>, _>>()?;
        // One that moved meanwhile could look like another.
        let Some(now) = xinput.held(player).filter(|now| Some(*now) == before) else {
            return Ok(None);
        };
        Ok(the_one(&now, &readings).map(|i| gamepads[i].clone()))
    }

    fn held(reading: &GamepadReading) -> Held {
        // XInput's bit for each of Windows.Gaming.Input's, from its lowest: Menu, View, A, B, X, Y,
        // the D-pad (up, down, left, right), the shoulders and the sticks.
        const BITS: [u16; 14] = [
            0x10, 0x20, 0x1000, 0x2000, 0x4000, 0x8000, 0x1, 0x2, 0x4, 0x8, 0x100, 0x200, 0x40,
            0x80,
        ];
        let buttons = (BITS.iter().enumerate())
            .filter(|(i, _)| reading.Buttons.0 & 1 << i != 0)
            .fold(0, |all, (_, bit)| all | bit);
        Held {
            buttons,
            axes: [
                reading.LeftTrigger,
                reading.RightTrigger,
                reading.LeftThumbstickX,
                reading.LeftThumbstickY,
                reading.RightThumbstickX,
                reading.RightThumbstickY,
            ],
        }
    }

    /// `XINPUT_STATE`.
    #[repr(C)]
    #[derive(Default)]
    struct State {
        packet: u32,
        buttons: u16,
        triggers: [u8; 2],
        sticks: [i16; 4],
    }

    type GetState = unsafe extern "system" fn(u32, *mut State) -> u32;

    /// Loaded as SDL does: a Windows without it still starts Nightjar.
    struct XInput(libloading::os::windows::Library);

    impl XInput {
        fn load() -> Option<Self> {
            use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
            // SAFETY: Windows' own library, from its system folder.
            unsafe { Library::load_with_flags("xinput1_4.dll", LOAD_LIBRARY_SEARCH_SYSTEM32) }
                .ok()
                .map(Self)
        }

        fn held(&self, player: u32) -> Option<Held> {
            let mut state = State::default();
            // SAFETY: XInputGetState's documented signature, a player below four and a buffer of
            // XINPUT_STATE's layout, in a library that `self` keeps loaded.
            let error = unsafe {
                let get = self.0.get::<GetState>(b"XInputGetState\0").ok()?;
                get(player, &mut state)
            };
            let [lx, ly, rx, ry] = state.sticks.map(|v| (f64::from(v) / 32767.0).max(-1.0));
            let [lt, rt] = state.triggers.map(|v| f64::from(v) / 255.0);
            (error == 0).then_some(Held {
                buttons: state.buttons,
                axes: [lt, rt, lx, ly, rx, ry],
            })
        }
    }
}

#[cfg(test)]
mod tests;
