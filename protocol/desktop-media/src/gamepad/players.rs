//! The player puts the controllers in order: which one is Player 1 (`policy::controller::
//! player_order`), before a stream and during one.

use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::motion_type;
use nightjar_core::session::InputHandle;
use nightjar_policy::controller::player_order::{HELLO_MS, HELLO_STRENGTH, Who};
use nightjar_policy::rumble::shape;
use sdl3_sys::everything::*;

use crate::gamepad_types::{CTYPE_UNKNOWN, CTYPE_XBOX, MAX_PADS};
use crate::pads_view::{PlayerRow, player_rows};

use super::Gamepads;
use super::protocol::{announce, arrival_of, give_light_back, still};

/// What the game last asked of a controller number. It is the number's, so the controller that
/// takes the number gets it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Asked {
    pub(super) light: Option<[u8; 3]>,
    /// The rate of the accelerometer and of the gyro.
    pub(super) motion: [u16; 2],
}

/// Which controller it is when it comes back: its serial number tells two of one model apart.
/// Kept in memory only, never logged.
pub(super) fn who(handle: *mut SDL_Gamepad, key: &str) -> Who {
    // SAFETY: an open gamepad; SDL owns the string.
    let serial = unsafe {
        let serial = SDL_GetGamepadSerial(handle);
        if serial.is_null() {
            String::new()
        } else {
            std::ffi::CStr::from_ptr(serial)
                .to_string_lossy()
                .into_owned()
        }
    };
    Who::new(key, serial)
}

impl Gamepads {
    /// Keep a sleeping controller's place until we know whether the game comes back.
    pub fn keep_players_for_reconnect(&mut self) {
        self.keeping_players = true;
    }

    /// The reconnect was cancelled or failed. A new game starts without gaps.
    pub fn back_in_launcher(&mut self) {
        // The PC launched Nightjar itself for a remote player. Their pad must
        // reach the launcher too. A launch back to this PC still turns it off.
        static NESTED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            std::env::var_os("SUNSHINE_APP_ID").is_some()
                && std::env::var_os("SUNSHINE_CLIENT_GCMAP").is_some()
        });
        if self.relay_outputs != *NESTED {
            self.relay_host_controllers(*NESTED);
        }
        if std::mem::take(&mut self.keeping_players) {
            self.assign_slots();
        }
    }

    /// The controllers in the players' order, for a list where a press changes it. Empty with one
    /// controller, and with "Controllers" One player, where there is nothing to change.
    pub fn player_rows(&self) -> Vec<PlayerRow> {
        if self.one_player {
            return Vec::new();
        }
        player_rows(
            (self.pads.iter().filter(|pad| !pad.refused))
                .map(|pad| (pad.id.0, pad.index, pad.name.clone()))
                .chain(self.sc26.player_entries()),
        )
    }

    /// A short pulse on one controller ([`PlayerRow::id`]) and no other, for "which one is this?".
    /// As strong as the Vibration setting has it, so nothing with vibration off.
    pub fn say_hello(&self, id: u32) {
        let strength = shape(HELLO_STRENGTH, self.rumble_feel);
        if self.rumble_feel.is_off() || strength == 0 {
            return;
        }
        if let Some(pad) = self.pads.iter().find(|pad| pad.id.0 == id) {
            // SAFETY: an open gamepad. One without motors only says no.
            unsafe { SDL_RumbleGamepad(pad.handle, strength, strength, HELLO_MS) };
            return;
        }
        let lasts = std::time::Duration::from_millis(HELLO_MS.into());
        self.sc26.say_hello(id, strength, lasts);
    }

    /// The player pressed the line of controller `id`: it changes places with Player 1
    /// ([`nightjar_policy::controller::player_order::change`]). During a stream the PC has both let go first, and then knows them
    /// by their new numbers. False when nothing changed.
    pub fn change_player(&mut self, id: u32, input: Option<&InputHandle>) -> bool {
        let changed = self.change_player_with(id, input, |f| {
            if let Some(handle) = input {
                handle.input(f);
            }
        });
        if changed {
            self.say_hello(id);
        }
        changed
    }

    pub(super) fn change_player_with(
        &mut self,
        id: u32,
        input: Option<&InputHandle>,
        with_queue: impl FnOnce(&mut dyn FnMut(&mut InputQueue)),
    ) -> bool {
        let row = self.player_rows().into_iter().find(|row| row.id == id);
        let Some(both) = row.and_then(|row| Some([row.player, row.to?])) else {
            return false;
        };
        // A short pulse or a held trigger effect must not stay on the one that changes.
        for number in both {
            self.sc26.rumble(Some(number.into()), 0, 0);
            for pad in self.sent_as(number.into()) {
                still(pad);
            }
        }
        let mut done = false;
        with_queue(&mut |queue| {
            if !std::mem::replace(&mut done, true) {
                self.hand_over(both, queue);
            }
        });
        if !done {
            self.exchange(both);
        }
        let now = self.seats();
        let chosen: Vec<_> = now.into_iter().map(|(_, who, at)| (who, at)).collect();
        self.order.choose(&chosen);
        self.sc26.set_order(self.order.clone());
        self.assign_slots();
        for number in both {
            self.light_up(number);
            let asked = self.asked.get()[usize::from(number)];
            for (kind, rate) in [motion_type::ACCEL, motion_type::GYRO]
                .into_iter()
                .zip(asked.motion)
            {
                self.set_motion(number.into(), kind, rate, input);
            }
        }
        if !self.feedback_suppressed.get() {
            self.replay_trigger_effects();
        }
        eprintln!(
            "nightjar: players {} and {} changed places",
            both[0] + 1,
            both[1] + 1
        );
        true
    }

    /// The PC's part: everything `both` hold is let go, then each number has the other controller.
    fn hand_over(&mut self, both: [u8; 2], queue: &mut InputQueue) {
        let before = both.map(|number| self.arrival_at(number));
        let mask = self.active_mask();
        for number in both {
            self.let_go_of(number, mask, queue);
        }
        self.exchange(both);
        let mask = self.active_mask();
        // One after the other, so the game never misses both controllers at once.
        for (number, before) in both.into_iter().zip(before) {
            let after = self.arrival_at(number);
            if before != after {
                self.remember(number.into(), |asked| *asked = Asked::default());
                self.trigger_memory.borrow_mut().forget(number);
            }
            let gone = after.is_none()
                || before.is_some() && after != before && queue.needs_controller_unplug();
            if gone {
                let without = mask & !(1 << number);
                let _ = queue.send_controller(number.into(), without, 0, 0, 0, (0, 0), (0, 0));
            }
            let device_motion = self.device_motion && !self.has_gyro();
            for pad in self
                .pads
                .iter_mut()
                .filter(|pad| pad.slot() == Some(number))
            {
                announce(
                    pad,
                    Some(mask),
                    self.motion,
                    device_motion,
                    self.swap_face_buttons,
                    self.forced_ctype,
                    queue,
                );
            }
            self.sc26.announce_number(number, mask, self.motion, queue);
        }
    }

    /// The type and the sensors the PC plugs for the controller at `number`.
    fn arrival_at(&self, number: u8) -> Option<(u8, u16)> {
        let sdl = (self.pads.iter())
            .find(|pad| pad.slot() == Some(number))
            .map(|pad| arrival_of(pad, self.motion, self.swap_face_buttons, self.forced_ctype));
        let (kind, caps) = sdl.or_else(|| self.sc26.arrival_at(number, self.motion))?;
        // The PC takes one it is not told the type of for an Xbox controller.
        Some((
            if kind == CTYPE_UNKNOWN {
                CTYPE_XBOX
            } else {
                kind
            },
            caps,
        ))
    }

    fn exchange(&mut self, [a, b]: [u8; 2]) {
        for pad in &mut self.pads {
            let now = match pad.index {
                at if pad.refused => at,
                at if at == a => b,
                at if at == b => a,
                at => at,
            };
            if pad.index != now {
                (pad.index, pad.sent_as) = (now, now);
            }
        }
        self.sc26.exchange(a, b);
    }

    /// Every connected controller with its number. One the host has no place for is left out.
    fn seats(&self) -> Vec<(u32, Who, u8)> {
        let mut seats: Vec<_> = (self.pads.iter())
            .filter(|pad| !pad.refused)
            .map(|pad| (pad.id.0, pad.who.clone(), pad.index))
            .chain(self.sc26.seats())
            .collect();
        seats.sort_by_key(|&(_, _, number)| number);
        seats
    }

    /// Before a stream the chosen order closes up: Player 1 is there even when the one who was it
    /// is off.
    pub(super) fn line_up(&mut self) {
        if self.keeping_players
            || self.limit.is_some()
            || self.one_player
            || !self.order.is_chosen()
        {
            return;
        }
        let seats = self.seats();
        let present: Vec<Who> = seats.iter().map(|(_, who, _)| who.clone()).collect();
        let mut moved = Vec::new();
        for (number, at) in self.order.arrange(&present).into_iter().enumerate() {
            let (id, _, before) = &seats[at];
            let number = number as u8;
            if *before != number {
                moved.push(number);
                if let Some(pad) = self.pads.iter_mut().find(|pad| pad.id.0 == *id) {
                    (pad.index, pad.sent_as) = (number, number);
                } else {
                    self.sc26.set_number(*id, number);
                }
            }
        }
        for number in moved {
            self.light_up(number);
        }
    }

    /// The number a controller that connects gets back from the player's choice, if it is free.
    pub(super) fn seat_of(&self, who: &Who, used: &[u8]) -> Option<u8> {
        if self.one_player {
            return None;
        }
        let past_limit = self.controller_limit()..MAX_PADS as u8;
        let taken = (used.iter().copied().chain(past_limit)).fold(0u16, |mask, number| {
            mask | 1u16.checked_shl(number.into()).unwrap_or(0)
        });
        self.order.seat(who, taken)
    }

    /// Shows `number` on the controller that has it: the player lights, and the colour the game
    /// gave that number, else the controller's own.
    pub(super) fn light_up(&self, number: u8) {
        let light = self.asked.get()[usize::from(number)].light;
        for pad in self.pads.iter().filter(|pad| pad.slot() == Some(number)) {
            // SAFETY: an open gamepad.
            unsafe { SDL_SetGamepadPlayerIndex(pad.handle, number.into()) };
            match light {
                Some([r, g, b]) => self.set_led(number.into(), r, g, b),
                None => give_light_back(pad),
            }
        }
    }

    /// Keeps what the game asks of `number` ([`Asked`]).
    pub(super) fn remember(&self, number: u16, change: impl FnOnce(&mut Asked)) {
        let mut asked = self.asked.get();
        if let Some(of) = asked.get_mut(usize::from(number)) {
            change(of);
            self.asked.set(asked);
        }
    }
}

/// Nothing asked of any number.
pub(super) type AskedOfAll = std::cell::Cell<[Asked; MAX_PADS]>;
