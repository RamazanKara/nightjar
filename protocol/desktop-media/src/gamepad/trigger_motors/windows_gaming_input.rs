//! The thread's hands on Windows: finding a controller in Windows.Gaming.Input, and its motors.

use std::sync::{Arc, Mutex, Once, PoisonError};
use std::time::{Duration, Instant};

use sdl3_sys::everything::*;
use windows::Gaming::Input::{Gamepad, GamepadReading, GamepadVibration};
use windows::Win32::System::Com::CoIncrementMTAUsage;

use super::matching::{Held, Look, Search};
use super::{Levels, Shared, Told, TriggerMotors, player_in, sdl_leaves_out, work};
use crate::gamepad::HOST_RUMBLE_MS;

impl TriggerMotors {
    /// For an open gamepad whose triggers SDL can't reach.
    pub(in crate::gamepad) fn of(handle: *mut SDL_Gamepad, steam_virtual: bool) -> Option<Self> {
        // SAFETY: read-only queries on an open gamepad; the path is read before the next call.
        let player = unsafe {
            let guid = SDL_GetJoystickGUID(SDL_GetGamepadJoystick(handle));
            if !sdl_leaves_out(guid.data[14], SDL_GetGamepadType(handle), steam_virtual) {
                return None;
            }
            let path = SDL_GetGamepadPath(handle);
            if path.is_null() {
                return None;
            }
            player_in(&std::ffi::CStr::from_ptr(path).to_string_lossy())?
        };
        let shared = Shared::new(Duration::from_millis(HOST_RUMBLE_MS.into()));
        let theirs = Arc::clone(&shared);
        std::thread::Builder::new()
            .name("trigger-rumble".into())
            .spawn(move || run(player, &theirs))
            .inspect_err(|error| eprintln!("nightjar: no trigger rumble: {error}"))
            .ok()?;
        Some(Self(shared))
    }
}

fn run(player: u32, shared: &Shared) {
    match Finder::open(player) {
        Ok(mut finder) => work(shared, |levels| finder.tell(levels)),
        Err(error) => {
            shared.state().unavailable = true;
            eprintln!("nightjar: XInput controller {player}: no trigger rumble: {error}");
        }
    }
}

/// The gamepads that are a player's for certain. No other player's thread takes them.
static TAKEN: Mutex<Vec<Gamepad>> = Mutex::new(Vec::new());

/// This player's gamepad, until it is dropped.
struct Taken(Gamepad);

impl Taken {
    fn take(gamepad: Gamepad) -> Option<Self> {
        let mut taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
        if taken.contains(&gamepad) {
            return None;
        }
        taken.push(gamepad.clone());
        Some(Self(gamepad))
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        let mut taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner);
        taken.retain(|gamepad| *gamepad != self.0);
    }
}

struct Finder {
    player: u32,
    xinput: XInput,
    search: Search<Gamepad>,
    found: Option<Taken>,
    /// The motors ran after the last levels.
    running: bool,
}

impl Finder {
    /// An error: this Windows has no Windows.Gaming.Input or no XInput, and won't get them.
    fn open(player: u32) -> windows::core::Result<Self> {
        static KEEP_COM: Once = Once::new();
        // For good: Windows.Gaming.Input can outlive a library it needs once the last apartment
        // ends, and crashes then (libsdl-org/SDL#5552).
        // SAFETY: takes no input; the cookie, which only serves to undo it, is dropped.
        KEEP_COM.call_once(|| drop(unsafe { CoIncrementMTAUsage() }));
        let xinput = XInput::load()?;
        // Windows listens to the controllers from this first question on.
        Gamepad::Gamepads()?;
        Ok(Self {
            player,
            xinput,
            search: Search::default(),
            found: None,
            running: false,
        })
    }

    fn tell(&mut self, levels: Levels) -> Told {
        let runs = levels != Levels::default();
        // A controller that was away came back as another gamepad, perhaps behind SDL's back.
        if runs && !self.running && self.found.as_ref().is_some_and(|pad| !listed(&pad.0)) {
            self.found = None;
        }
        if self.found.is_none() && levels.triggers != (0, 0) {
            let seen = self.look().ok().flatten();
            let sure = self.search.look(seen, Instant::now());
            self.found = sure.and_then(Taken::take);
            if self.found.is_some() {
                eprintln!(
                    "nightjar: XInput controller {}: trigger rumble through Windows.Gaming.Input",
                    self.player
                );
            }
        }
        let Some(Taken(pad)) = &self.found else {
            return Told::NotFound;
        };
        // Windows drops the levels without an error until it has heard from the controller.
        let heard = pad.GetCurrentReading().and_then(|reading| {
            pad.SetVibration(vibration(levels))?;
            Ok(reading.Timestamp != 0)
        });
        self.running = runs && heard.is_ok();
        match heard {
            Ok(true) => Told::Reached,
            Ok(false) => Told::Unheard,
            Err(_) => {
                self.found = None;
                Told::NotFound
            }
        }
    }

    /// The gamepad held as the player's controller is right now.
    fn look(&self) -> windows::core::Result<Option<Gamepad>> {
        let Some(before) = self.xinput.held(self.player) else {
            return Ok(None);
        };
        let gamepads: Vec<Gamepad> = Gamepad::Gamepads()?.into_iter().collect();
        let taken = TAKEN.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let held = (gamepads.iter())
            .map(|pad| {
                let reading = pad.GetCurrentReading()?;
                let known = reading.Timestamp != 0 && !taken.contains(pad);
                Ok(known.then(|| held(&reading)))
            })
            .collect::<windows::core::Result<Vec<_>>>()?;
        // One that moved meanwhile could look like another.
        let Some(player) = (self.xinput.held(self.player)).filter(|now| *now == before) else {
            return Ok(None);
        };
        let look = Look {
            player,
            others: (0..4)
                .filter(|&other| other != self.player)
                .filter_map(|other| self.xinput.held(other))
                .collect(),
            gamepads: held,
        };
        Ok(look.only().map(|i| gamepads[i].clone()))
    }
}

fn listed(gamepad: &Gamepad) -> bool {
    Gamepad::Gamepads().is_ok_and(|all| all.into_iter().any(|other| other == *gamepad))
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

fn held(reading: &GamepadReading) -> Held {
    // XInput's bit for each of Windows.Gaming.Input's, from its lowest: Menu, View, A, B, X, Y,
    // the D-pad (up, down, left, right), the shoulders and the sticks.
    const BITS: [u16; 14] = [
        0x10, 0x20, 0x1000, 0x2000, 0x4000, 0x8000, 0x1, 0x2, 0x4, 0x8, 0x100, 0x200, 0x40, 0x80,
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
struct XInput {
    get: GetState,
    /// Keeps `get` there.
    _library: libloading::os::windows::Library,
}

impl XInput {
    fn load() -> windows::core::Result<Self> {
        use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
        let missing = |error| {
            windows::core::Error::new(windows::Win32::Foundation::E_FAIL, format!("{error}"))
        };
        // SAFETY: Windows' own library, from its system folder, and XInputGetState's documented
        // signature.
        unsafe {
            let library = Library::load_with_flags("xinput1_4.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)
                .map_err(missing)?;
            let get = *library
                .get::<GetState>(b"XInputGetState\0")
                .map_err(missing)?;
            Ok(Self {
                get,
                _library: library,
            })
        }
    }

    fn held(&self, player: u32) -> Option<Held> {
        let mut state = State::default();
        // SAFETY: a player below four and a buffer of XINPUT_STATE's layout.
        let error = unsafe { (self.get)(player, &mut state) };
        let [lx, ly, rx, ry] = state.sticks.map(|v| (f64::from(v) / 32767.0).max(-1.0));
        let [lt, rt] = state.triggers.map(|v| f64::from(v) / 255.0);
        (error == 0).then_some(Held {
            buttons: state.buttons,
            axes: [lt, rt, lx, ly, rx, ry],
        })
    }
}
