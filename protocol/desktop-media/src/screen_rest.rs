//! "Screen during a stream" on a computer (nightjar#526): after the chosen time without input a
//! stream lets the system turn the screen off, keeps the computer itself awake meanwhile, and takes
//! the screen back with the next input. The rule is `nightjar_policy::screen_rest`.
//!
//! Input takes many ways to the PC, and most never pass the main loop: whoever reads it first calls
//! [`person_did_something`], and the screen's timer only looks at that one count.

use std::time::Instant;

use nightjar_policy::screen_rest::{ScreenRest, axis_in_use};
use sdl3_sys::everything::*;

use crate::sdl::keep_screen_awake;

#[cfg(not(test))]
mod count {
    use std::sync::atomic::{AtomicU64, Ordering};

    static DONE: AtomicU64 = AtomicU64::new(0);

    pub fn add() {
        DONE.fetch_add(1, Ordering::Relaxed);
    }

    pub fn now() -> u64 {
        DONE.load(Ordering::Relaxed)
    }
}

/// Tests run beside each other, so each counts for itself.
#[cfg(test)]
mod count {
    use std::cell::Cell;

    thread_local!(static DONE: Cell<u64> = const { Cell::new(0) });

    pub fn add() {
        DONE.set(DONE.get() + 1);
    }

    pub fn now() -> u64 {
        DONE.get()
    }
}

/// A person used something, whichever stream or side of a split screen it plays in: a key, a mouse,
/// a touch or a controller. Not a motion sensor, nor the drift of a stick at rest.
pub(crate) fn person_did_something() {
    count::add();
}

#[cfg(test)]
pub(crate) fn done_so_far() -> u64 {
    count::now()
}

/// [`person_did_something`] for an event SDL reports, called as the event arrives.
pub(crate) fn note_event(event: &SDL_Event) {
    if is_input(event) {
        person_did_something();
    }
}

/// Whether `event` is the player using something: a key, a mouse, a touch, a pen or a controller. A
/// controller's motion sensor and the drift of a stick at rest are not.
fn is_input(event: &SDL_Event) -> bool {
    // SAFETY: union members read by event type.
    unsafe {
        match SDL_EventType(event.r#type) {
            SDL_EVENT_KEY_DOWN
            | SDL_EVENT_KEY_UP
            | SDL_EVENT_MOUSE_BUTTON_DOWN
            | SDL_EVENT_MOUSE_BUTTON_UP
            | SDL_EVENT_MOUSE_WHEEL
            | SDL_EVENT_FINGER_DOWN
            | SDL_EVENT_FINGER_MOTION
            | SDL_EVENT_FINGER_UP
            | SDL_EVENT_PEN_DOWN
            | SDL_EVENT_PEN_UP
            | SDL_EVENT_PEN_MOTION
            | SDL_EVENT_GAMEPAD_BUTTON_DOWN
            | SDL_EVENT_GAMEPAD_BUTTON_UP
            | SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN
            | SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION
            | SDL_EVENT_GAMEPAD_TOUCHPAD_UP => true,
            SDL_EVENT_MOUSE_MOTION => event.motion.xrel != 0.0 || event.motion.yrel != 0.0,
            SDL_EVENT_GAMEPAD_AXIS_MOTION => axis_in_use(event.gaxis.value),
            _ => false,
        }
    }
}

/// A stream's hold on the screen.
#[derive(Default)]
pub struct StreamScreen {
    rest: ScreenRest,
    /// The count of what a person did at the last [`Self::step`].
    done: u64,
    /// Keeps the computer awake while its screen rests.
    computer: Option<ComputerAwake>,
}

impl StreamScreen {
    /// Lets go of the screen or takes it back, on each turn of a stream's main loop. `minutes` is the
    /// setting, and `held` says whether a controller is held as it is. One that goes to the PC over
    /// USB counts as held, as its presses are not seen here.
    pub fn step(&mut self, minutes: u32, now: Instant, held: impl FnOnce() -> bool) {
        let done = count::now();
        if std::mem::replace(&mut self.done, done) != done {
            self.rest.input(now);
        }
        let held = || held() || crate::usb_arbitration::Registry::global().takes_input();
        // iOS suspends the app with the screen, and on an Apple TV the screensaver may do the same:
        // the stream would end. Both hide the setting; one from a backup must not count either.
        let minutes = if cfg!(any(target_os = "ios", target_os = "tvos")) {
            0
        } else {
            minutes
        };
        let changed = self.rest.step(minutes, now, held);
        if changed == Some(false) {
            self.computer = None;
        }
        let rests = self.rest.resting();
        // Also after another side of a split screen took the screen for itself.
        // SAFETY: a plain SDL query.
        if rests != unsafe { SDL_ScreenSaverEnabled() } {
            keep_screen_awake(!rests);
        }
        match changed {
            Some(true) => {
                eprintln!("nightjar: no input for {minutes} min: the screen may turn off");
                self.computer = Some(ComputerAwake::hold());
            }
            Some(false) => {
                eprintln!("nightjar: input again: the screen stays on");
                wake_screen();
            }
            None => {}
        }
    }

    /// The stream ended; the answer is whether its screen rested then.
    pub fn ended(&mut self) -> bool {
        let rested = self.rest.resting();
        *self = Self::default();
        rested
    }
}

/// Keeps the computer from going to sleep while only its screen may.
struct ComputerAwake {
    /// The request ends with its connection, which the thread closes once this is dropped.
    #[cfg(target_os = "linux")]
    _until: std::sync::mpsc::Sender<()>,
}

impl ComputerAwake {
    #[cfg(windows)]
    fn hold() -> Self {
        use windows::Win32::System::Power::{
            ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
        };
        // After SDL let go of the screen on this thread, which cleared both.
        // SAFETY: a plain system call.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        Self {}
    }

    /// The desktop portal's request against suspending, which GNOME, KDE and a sandbox share. It
    /// leaves the power button and the lid alone.
    #[cfg(target_os = "linux")]
    fn hold() -> Self {
        let (_until, ended) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || match ask_not_to_suspend() {
            Ok(_connection) => {
                let _ = ended.recv();
            }
            Err(e) => eprintln!("nightjar: the computer may sleep during the stream: {e}"),
        });
        Self { _until }
    }

    /// A Mac's stream holds its own activity (`macos_activity`), which leaves only the screen free.
    #[cfg(not(any(windows, target_os = "linux")))]
    fn hold() -> Self {
        Self {}
    }
}

#[cfg(windows)]
impl Drop for ComputerAwake {
    fn drop(&mut self) {
        use windows::Win32::System::Power::{ES_CONTINUOUS, SetThreadExecutionState};
        // SAFETY: a plain system call, on the thread that made the request.
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

#[cfg(target_os = "linux")]
fn ask_not_to_suspend() -> zbus::Result<zbus::blocking::Connection> {
    use std::collections::HashMap;
    use zbus::zvariant::Value;
    /// `org.freedesktop.portal.Inhibit`'s flag for suspending.
    const SUSPEND: u32 = 4;
    let connection = zbus::blocking::connection::Builder::session()?
        .method_timeout(std::time::Duration::from_secs(5))
        .build()?;
    let options = HashMap::from([("reason", Value::from("Streaming a game"))]);
    connection.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.Inhibit"),
        "Inhibit",
        &("", SUSPEND, options),
    )?;
    Ok(connection)
}

/// Turns on a screen that went off meanwhile: the system does it for its own keyboard and mouse,
/// not for a controller.
fn wake_screen() {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
        };
        // A mouse move by nothing: input to Windows, no movement to the game.
        let still = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: MOUSEEVENTF_MOVE,
                    ..MOUSEINPUT::default()
                },
            },
        };
        // SAFETY: one initialized input of the size given.
        unsafe { SendInput(&[still], std::mem::size_of::<INPUT>() as i32) };
    }
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn nj_macos_wake_display();
        }
        // SAFETY: a plain system call (macos_activity.m).
        unsafe { nj_macos_wake_display() };
    }
    // Off the main thread: a desktop that does not answer must not hold up the stream.
    #[cfg(target_os = "linux")]
    std::thread::spawn(|| {
        let woken = zbus::blocking::connection::Builder::session()
            .map(|builder| builder.method_timeout(std::time::Duration::from_secs(2)))
            .and_then(zbus::blocking::connection::Builder::build)
            .and_then(|connection| {
                connection.call_method(
                    Some("org.freedesktop.ScreenSaver"),
                    "/org/freedesktop/ScreenSaver",
                    Some("org.freedesktop.ScreenSaver"),
                    "SimulateUserActivity",
                    &(),
                )
            });
        if let Err(e) = woken {
            eprintln!("nightjar: the desktop did not take the request to turn the screen on: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: SDL_EventType) -> SDL_Event {
        // SAFETY: an all-zero event is a valid one of its type.
        let mut event: SDL_Event = unsafe { std::mem::zeroed() };
        event.r#type = kind.0;
        event
    }

    fn axis(value: i16) -> SDL_Event {
        let mut event = event(SDL_EVENT_GAMEPAD_AXIS_MOTION);
        event.gaxis.value = value;
        event
    }

    fn motion(x: f32) -> SDL_Event {
        let mut event = event(SDL_EVENT_MOUSE_MOTION);
        event.motion.xrel = x;
        event
    }

    #[test]
    fn every_device_counts_as_input_and_a_controller_lying_there_does_not() {
        for kind in [
            SDL_EVENT_KEY_DOWN,
            SDL_EVENT_MOUSE_BUTTON_DOWN,
            SDL_EVENT_MOUSE_WHEEL,
            SDL_EVENT_FINGER_DOWN,
            SDL_EVENT_PEN_MOTION,
            SDL_EVENT_GAMEPAD_BUTTON_DOWN,
            SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION,
        ] {
            assert!(is_input(&event(kind)), "{:#x}", kind.0);
        }
        assert!(is_input(&axis(i16::MAX)));
        assert!(is_input(&motion(1.0)));
        assert!(!is_input(&axis(2_500)), "a stick's drift");
        assert!(!is_input(&motion(0.0)), "a pointer that did not move");
        for kind in [
            SDL_EVENT_GAMEPAD_SENSOR_UPDATE,
            SDL_EVENT_GAMEPAD_ADDED,
            SDL_EVENT_WINDOW_FOCUS_GAINED,
            SDL_EVENT_USER,
        ] {
            assert!(!is_input(&event(kind)), "{:#x}", kind.0);
        }
    }

    /// Whatever reads an input first counts it, and the screen's timer sees it at its next turn.
    #[test]
    fn what_a_person_did_holds_the_screen_whoever_read_it() {
        const MINUTE: std::time::Duration = std::time::Duration::from_secs(60);
        let start = Instant::now();
        let mut screen = StreamScreen::default();
        screen.step(5, start, || false);
        screen.step(5, start + MINUTE * 4, || false);
        person_did_something();
        screen.step(5, start + MINUTE * 6, || false);
        assert!(!screen.rest.resting(), "used since");
        note_event(&event(SDL_EVENT_GAMEPAD_SENSOR_UPDATE));
        note_event(&axis(2_500));
        screen.step(5, start + MINUTE * 11, || false);
        assert!(screen.rest.resting(), "a gyro and a drifting stick are nobody");
        note_event(&event(SDL_EVENT_GAMEPAD_BUTTON_DOWN));
        screen.step(5, start + MINUTE * 12, || false);
        assert!(!screen.rest.resting(), "any press takes the screen back");
    }
}
