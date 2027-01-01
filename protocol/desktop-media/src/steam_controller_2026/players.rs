//! The Steam Controllers (2026) in the players' order ([`crate::gamepad::Gamepads::change_player`]).

use std::hash::{Hash, Hasher};
use std::time::Duration;

use nightjar_core::input::InputQueue;
use nightjar_policy::controller::player_order::{PlayerOrder, Who};

use super::manager::Sc26Driver;
use super::worker::Output;
use super::{Sc26Controller, Sc26Manager};
use crate::gamepad_types::MAX_PADS;

impl Sc26Controller {
    /// [`crate::pads_view::PadEntry::id`]: from the handle it is on, in the half SDL doesn't count in.
    pub(super) fn pad_id(&self) -> u32 {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        self.info.path.hash(&mut hash);
        hash.finish() as u32 | 1 << 31
    }

    pub(super) fn who(&self) -> Who {
        let serial = self.attributes.build().unit_serial;
        let serial = String::from_utf8_lossy(&serial);
        Who::new(self.key(), serial.trim_end_matches('\0'))
    }

    fn plays(&self) -> bool {
        self.linked && !self.refused && usize::from(self.index) < MAX_PADS
    }
}

impl Sc26Manager {
    fn playing(&self) -> impl Iterator<Item = &Sc26Controller> {
        self.controllers.iter().filter(|c| c.plays())
    }

    pub(crate) fn set_order(&mut self, order: PlayerOrder) {
        self.order = order;
    }

    /// Id, number and name of each.
    pub(crate) fn player_entries(&self) -> impl Iterator<Item = (u32, u8, String)> + '_ {
        self.playing().map(|c| (c.pad_id(), c.index, c.name()))
    }

    pub(crate) fn seats(&self) -> impl Iterator<Item = (u32, Who, u8)> + '_ {
        self.playing().map(|c| (c.pad_id(), c.who(), c.index))
    }

    pub(crate) fn set_number(&mut self, id: u32, number: u8) {
        for c in self.controllers.iter_mut().filter(|c| c.plays()) {
            if c.pad_id() == id {
                (c.index, c.sent_as) = (number, number);
            }
        }
    }

    pub(crate) fn exchange(&mut self, a: u8, b: u8) {
        for c in self.controllers.iter_mut().filter(|c| c.plays()) {
            let now = match c.index {
                at if at == a => b,
                at if at == b => a,
                at => at,
            };
            (c.index, c.sent_as) = (now, now);
        }
    }

    pub(crate) fn release_number(
        &mut self,
        number: u8,
        mask: u16,
        guide: u32,
        queue: &mut InputQueue,
    ) {
        for c in &mut self.controllers {
            if c.linked && c.sent_as == number {
                c.let_go(mask, guide, queue);
            }
        }
    }

    pub(crate) fn announce_number(
        &mut self,
        number: u8,
        mask: u16,
        motion: bool,
        queue: &mut InputQueue,
    ) {
        let forced_ctype = self.forced_ctype;
        for c in self.controllers.iter_mut().filter(|c| c.plays()) {
            if c.sent_as == number {
                c.announce(Some(mask), motion, forced_ctype, queue);
            }
        }
    }

    /// The type and the sensors the one at `number` arrives with.
    pub(crate) fn arrival_at(&self, number: u8, motion: bool) -> Option<(u8, u16)> {
        let c = self.playing().find(|c| c.sent_as == number)?;
        let (kind, caps, _) = c.arrival_spec(self.forced_ctype, motion);
        Some((kind, caps))
    }

    /// One short pulse on the controller with this id.
    pub(crate) fn say_hello(&self, id: u32, strength: u16, lasts: Duration) {
        if let Sc26Driver::Async {
            worker: Some(worker),
            ..
        } = &self.driver
            && let Some(c) = self.playing().find(|c| c.pad_id() == id)
        {
            let (low, high) = (strength, strength);
            worker.send_output(c, Output::Rumble { low, high, lasts });
        }
    }
}
