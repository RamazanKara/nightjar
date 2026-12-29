//! macOS shows a Steam Controller Puck to SDL a second time, through Apple's GameController, beside
//! the controllers Nightjar reads from the Puck itself. While one of those is linked Apple's copy
//! stays closed, so a press counts once. Without direct access (Input Monitoring not allowed, or
//! Steam Input in charge) Apple's copy is the only one, and plays.

use std::ffi::CStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nightjar_core::input::InputQueue;
use sdl3_sys::everything::*;

use super::Gamepads;

#[derive(Default)]
pub(super) struct State {
    /// SDL devices to reopen if direct access is lost.
    pub(super) held: Vec<SDL_JoystickID>,
    pub(super) gone_since: Option<Instant>,
    pub(super) returned: bool,
    /// Defer assigning slots until the last duplicate has closed.
    pub(super) removing_duplicates: bool,
    direct: Arc<AtomicBool>,
}

impl State {
    pub(super) fn for_second_side(&self) -> Self {
        Self {
            direct: Arc::clone(&self.direct),
            ..Self::default()
        }
    }
}

/// How long no handle on a Puck is open before Apple's copy is read again. An unplugged Puck takes
/// its copy with it sooner, and a failed read opens the Puck again with the next scan.
pub(super) const RETURN_AFTER: Duration = Duration::from_secs(2);

/// Whether SDL's description of a controller is Apple's copy of a Puck. SDL gives a controller of
/// Apple's GameController that it does not know `05ac:0004`, so the name has to match too.
/// `driver` is the mark SDL's drivers leave in the GUID, `m` for GameController.
pub(crate) fn is_apple_puck(name: &str, vid: u16, pid: u16, driver: u8) -> bool {
    driver == b'm' && (vid, pid) == (0x05ac, 0x0004) && name == "Steam Controller Puck"
}

impl Gamepads {
    /// Whether `id`, open or not, is Apple's copy of a Puck.
    pub(super) fn is_apple_puck_id(id: SDL_JoystickID) -> bool {
        // SAFETY: read-only SDL queries by instance id; the name is read before the next call.
        unsafe {
            let driver = match SDL_GetGamepadGUIDForID(id).data[14] {
                // The tests' virtual controllers stand for GameController's.
                b'v' if cfg!(test) => b'm',
                driver => driver,
            };
            // SDL mappings can reuse a name across devices with identical IDs.
            let vid = SDL_GetGamepadVendorForID(id);
            let pid = SDL_GetGamepadProductForID(id);
            let name = SDL_GetJoystickNameForID(id);
            !name.is_null()
                && is_apple_puck(&CStr::from_ptr(name).to_string_lossy(), vid, pid, driver)
        }
    }

    /// Whether Nightjar reads a controller from a Puck itself now, on either side of a split screen.
    pub(super) fn direct_puck_linked(&self) -> bool {
        if self.sc26_elsewhere {
            return self.apple_puck.direct.load(Ordering::Relaxed);
        }
        // Once linked, keep ownership across sleep and USB forwarding, including on the
        // other split-screen side. A receiver that has never linked does not claim a slot.
        let linked = !self.sc26_disabled
            && (self.sc26.has_linked_puck()
                || (self.apple_puck.direct.load(Ordering::Relaxed) && self.sc26.owns_puck()));
        if self.apple_puck.direct.load(Ordering::Relaxed) != linked {
            self.apple_puck.direct.store(linked, Ordering::Relaxed);
        }
        linked
    }

    /// The other split-screen side may still hold a suppressed SDL handle when this
    /// side closes the direct driver. Only the driver owner can release it.
    pub(super) fn release_direct_puck(&self) {
        if !self.sc26_elsewhere {
            self.apple_puck.direct.store(false, Ordering::Relaxed);
        }
    }

    /// SDL can still deliver queued button and axis events after the duplicate handle closes.
    pub fn suppresses_puck_event(&self, event: &SDL_Event) -> bool {
        // SAFETY: read the union member for this event type. Removal must still get through.
        unsafe {
            match SDL_EventType(event.r#type) {
                SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_BUTTON_UP => {
                    self.is_suppressed_puck(event.gbutton.which)
                }
                SDL_EVENT_GAMEPAD_AXIS_MOTION => self.is_suppressed_puck(event.gaxis.which),
                _ => false,
            }
        }
    }

    pub(super) fn is_suppressed_puck(&self, id: SDL_JoystickID) -> bool {
        self.apple_puck.held.contains(&id)
    }

    /// Keeps Apple's copy `id` closed, to come back if direct access to the Puck ends.
    pub(super) fn hold_apple_puck(&mut self, id: SDL_JoystickID) {
        if !self.is_suppressed_puck(id) {
            self.apple_puck.held.push(id);
        }
    }

    /// Opens Apple's copies again once Nightjar has had no Puck open for [`RETURN_AFTER`], and
    /// tells the PC of them as soon as the stream sends controllers (`send_live`). A Puck that is
    /// open with its controller asleep keeps them closed: that controller is read directly when it
    /// wakes. One forwarded over USB is the PC's.
    pub(super) fn return_apple_pucks(
        &mut self,
        send_live: bool,
        with_queue: &mut impl FnMut(&mut dyn FnMut(&mut InputQueue)),
    ) {
        if self.apple_puck.held.is_empty() || self.direct_puck_linked() {
            self.apple_puck.gone_since = None;
        } else if self
            .apple_puck
            .gone_since
            .get_or_insert_with(Instant::now)
            .elapsed()
            >= RETURN_AFTER
        {
            self.apple_puck.gone_since = None;
            for id in std::mem::take(&mut self.apple_puck.held) {
                // SAFETY: an SDL query by instance id. One unplugged meanwhile has nothing to open.
                if !unsafe { SDL_IsGamepad(id) } {
                    continue;
                }
                eprintln!(
                    "nightjar: controller {}: the Steam Controller Puck is no longer read directly; reading it through Apple's GameController",
                    id.0
                );
                // `added` logs a failure.
                self.apple_puck.returned |= self.added(id).is_ok();
            }
        }
        if send_live && std::mem::take(&mut self.apple_puck.returned) {
            with_queue(&mut |q| self.announce_new(q));
        }
    }
}

#[cfg(test)]
mod tests;
