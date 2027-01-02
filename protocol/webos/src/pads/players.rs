//! The player puts the controllers in order: which one is Player 1 (`policy::controller::
//! player_order`), as the desktop app has it (`desktop-media/src/gamepad/players.rs`).

use nightjar_desktop_config::pads_view::{PlayerRow, player_rows};
use nightjar_policy::controller::player_order::{HELLO_MS, HELLO_STRENGTH, Who};

use super::*;

/// What the game last asked of a controller number. It is the number's, so the controller that
/// takes the number gets it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Asked {
    pub(super) light: Option<[u8; 3]>,
    /// The rate of the accelerometer and of the gyro.
    pub(super) motion: [u16; 2],
    /// Remembered DualSense adaptive trigger effects for this slot.
    pub(super) triggers: crate::dualsense::TriggerMemory,
}

impl Pads {
    pub fn separate_players(&self) -> bool {
        self.controllers == Controllers::PlayerEach
    }

    /// The controllers in the players' order, for a list where a press changes it. Empty with one
    /// controller, and unless every controller is a player of its own.
    pub fn player_rows(&self) -> Vec<PlayerRow> {
        if !self.separate_players() {
            return Vec::new();
        }
        player_rows(
            (self.pads.iter())
                .map(|(&id, pad)| (id as u32, pad.index, pad.controller.name.clone())),
        )
    }

    /// A short pulse on one controller and no other, for "which one is this?": nothing with
    /// Vibration off.
    pub fn say_hello(&self, sdl: &Sdl, id: u32) {
        let strength = rumble::shape(HELLO_STRENGTH, self.rumble_feel);
        if strength != 0
            && let Some(pad) = self.pads.get(&(id as i32)).filter(|p| p.controller.rumble)
        {
            pad.controller.rumble_for(sdl, strength, strength, HELLO_MS);
        }
    }

    /// The numbers that change places when the line of controller `id` is pressed. Their motors
    /// stop, so nothing of the old number stays on. Then [`Self::hand_over`] in a stream or
    /// [`Self::exchange`] before one, and [`Self::settle`].
    pub fn places_to_change(&mut self, sdl: &Sdl, id: u32) -> Option<[u8; 2]> {
        let row = self.player_rows().into_iter().find(|row| row.id == id)?;
        let both = [row.player, row.to?];
        for pad in self.pads.values_mut().filter(|p| both.contains(&p.index)) {
            if pad.motors.running.take().is_some() {
                pad.controller.rumble(sdl, 0, 0);
            }
            if pad.trigger_motors.running.take().is_some() {
                pad.controller.rumble_triggers(sdl, 0, 0);
            }
        }
        Some(both)
    }

    /// The PC's part: everything `both` hold is let go, then each number has the other controller.
    pub fn hand_over(&mut self, both: [u8; 2], queue: &mut InputQueue) {
        let before = both.map(|number| self.plugged_at(number));
        for number in both {
            if let Some(id) = self.id_at(number) {
                self.let_go_of(queue, id);
            }
        }
        self.exchange(both);
        let mask = self.mask();
        // One after the other, so the game never misses both controllers at once.
        for (number, before) in both.into_iter().zip(before) {
            let after = self.plugged_at(number);
            if before != after {
                self.asked[usize::from(number)] = Asked::default();
            }
            if after.is_none()
                || before.is_some() && after != before && queue.needs_controller_unplug()
            {
                let without = mask & !(1 << number);
                let _ = queue.send_controller(number.into(), without, 0, 0, 0, (0, 0), (0, 0));
            }
            if let Some(id) = self.id_at(number) {
                self.announce(queue, id);
            }
        }
    }

    /// The controllers of `both` numbers change them, with what the game wants of the motors.
    pub fn exchange(&mut self, [a, b]: [u8; 2]) {
        let wanted = |pads: &Self, number| {
            let pad = pads.id_at(number).and_then(|id| pads.pads.get(&id));
            pad.map_or_else(Default::default, |p| {
                (p.motors.wanted, p.trigger_motors.wanted)
            })
        };
        let of = [wanted(self, a), wanted(self, b)];
        for pad in self.pads.values_mut() {
            let (now, (motors, triggers)) = match pad.index {
                at if at == a => (b, of[1]),
                at if at == b => (a, of[0]),
                _ => continue,
            };
            (pad.index, pad.sent_as) = (now, now);
            (pad.motors.wanted, pad.trigger_motors.wanted) = (motors, triggers);
        }
        let now: Vec<_> = (self.pads.values()).map(|p| (p.who(), p.index)).collect();
        self.order.choose(&now);
        self.sync_dualsense_hub();
    }

    /// The lights, adaptive triggers and the motion sensors follow the numbers.
    pub fn settle(&mut self, sdl: &Sdl, both: [u8; 2]) {
        for number in both {
            self.show_number(sdl, number);
            let asked = self.asked[usize::from(number)];
            let [accel, gyro] = asked.motion;
            self.set_motion(sdl, number.into(), motion_type::ACCEL, accel);
            self.set_motion(sdl, number.into(), motion_type::GYRO, gyro);
            for pad in self.pads.values_mut().filter(|p| p.index == number) {
                if let Some(ds) = &mut pad.dualsense {
                    let mut state =
                        nightjar_desktop_config::dualsense_reports::OutputState::default();
                    asked.triggers.apply_to(&mut state);
                    if state.triggers_owned {
                        ds.set_adaptive_triggers(
                            0x0C,
                            state.left_trigger[0],
                            state.right_trigger[0],
                            state.left_trigger[1..].try_into().unwrap_or(&[0; 10]),
                            state.right_trigger[1..].try_into().unwrap_or(&[0; 10]),
                        );
                    } else {
                        ds.release_triggers();
                    }
                }
            }
        }
        crate::logf!("players {} and {} changed places", both[0] + 1, both[1] + 1);
    }

    /// Outside a stream the chosen order closes up: Player 1 is there even when the one who was it
    /// is off.
    pub fn line_up(&mut self, sdl: &Sdl, reconnecting: bool) {
        for number in self.close_up(reconnecting) {
            self.show_number(sdl, number);
        }
    }

    /// [`Self::line_up`] without the lights; the numbers that have another controller now.
    pub(super) fn close_up(&mut self, reconnecting: bool) -> Vec<u8> {
        // A reconnect continues the same game, including places left open for sleeping pads.
        if reconnecting || !self.separate_players() || !self.order.is_chosen() {
            return Vec::new();
        }
        let mut seats: Vec<_> = (self.pads.iter())
            .map(|(&id, pad)| (pad.index, id, pad.who()))
            .collect();
        seats.sort_by_key(|&(number, ..)| number);
        let present: Vec<Who> = seats.iter().map(|(.., who)| who.clone()).collect();
        let mut moved = Vec::new();
        for (number, at) in (0u8..).zip(self.order.arrange(&present)) {
            if seats[at].0 != number
                && let Some(pad) = self.pads.get_mut(&seats[at].1)
            {
                (pad.index, pad.sent_as) = (number, number);
                moved.push(number);
            }
        }
        if !moved.is_empty() {
            self.sync_dualsense_hub();
        }
        moved
    }

    /// The number a controller that connects gets: the one the player gave it, if it is free, else
    /// the first free one.
    pub(super) fn number_for(&self, who: &Who) -> Option<u8> {
        let taken = (self.pads.values()).fold(0u16, |mask, pad| mask | (1 << pad.index));
        let chosen = (self.controllers == Controllers::PlayerEach)
            .then(|| self.order.seat(who, taken))
            .flatten();
        chosen.or_else(|| (0..MAX_PADS as u8).find(|n| taken & (1 << n) == 0))
    }

    /// Shows its number on the controller that has `number`, once the player has chosen an order.
    pub fn show_number(&mut self, sdl: &Sdl, number: u8) {
        if !self.order.is_chosen() {
            return;
        }
        let light = self.asked[usize::from(number)].light;
        for pad in self.pads.values_mut().filter(|p| p.index == number) {
            pad.controller.set_player(sdl, number.into());
            let direct = pad.dualsense.as_ref().is_some_and(|ds| ds.has_direct_hid());
            if let Some(ds) = pad.dualsense.as_mut().filter(|ds| ds.has_direct_hid()) {
                let leds = match number {
                    0 => 0x04,
                    1 => 0x0A,
                    2 => 0x15,
                    3 => 0x1B,
                    _ => 0x1F,
                };
                ds.set_player_leds(leds);
            }
            if !pad.controller.led && !direct {
                continue;
            }
            match light {
                Some(rgb) => {
                    if let Some(ds) = pad.dualsense.as_mut().filter(|ds| ds.has_direct_hid()) {
                        ds.set_lightbar(rgb);
                    } else {
                        pad.controller.set_led(sdl, rgb);
                    }
                }
                None if pad.game_light => {
                    let own = pad.brand().resting_light(number.into());
                    if let Some(ds) = pad.dualsense.as_mut().filter(|ds| ds.has_direct_hid()) {
                        ds.set_lightbar(own);
                    } else {
                        pad.controller.set_led(sdl, own);
                    }
                }
                None => {}
            }
            pad.game_light = light.is_some();
        }
    }

    /// The player number of controller `instance_id`, from 0.
    pub fn number_of(&self, instance_id: i32) -> Option<u8> {
        self.pads.get(&instance_id).map(|pad| pad.index)
    }

    fn id_at(&self, number: u8) -> Option<i32> {
        (self.pads.iter())
            .find(|(_, pad)| pad.index == number)
            .map(|(&id, _)| id)
    }

    /// The type and the sensors the PC plugs for the controller at `number`. It takes one it is not
    /// told the type of for an Xbox controller.
    fn plugged_at(&self, number: u8) -> Option<(u8, u16)> {
        let pad = self.pads.get(&self.id_at(number)?)?;
        let kind = match pad.arrival_kind() {
            CTYPE_UNKNOWN => CTYPE_XBOX,
            kind => kind,
        };
        let sensors = capability::ACCEL | capability::GYRO | capability::TOUCHPAD;
        Some((kind, self.capabilities(pad) & sensors))
    }
}

impl Pad {
    /// Which controller it is when it comes back. Kept in memory only, never logged.
    pub(super) fn who(&self) -> Who {
        Who::new(self.key.clone(), self.controller.serial.clone())
    }
}

#[cfg(test)]
#[path = "players_tests.rs"]
mod tests;
