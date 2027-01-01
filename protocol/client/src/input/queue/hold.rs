//! Network-grace state holding: captures the latest key, button, controller and contact state
//! while the host is silent, then replays it once contact returns.

use std::time::Instant;

use super::{InputEncoder, InputKind, InputTransport, MAX_MOTION_TYPES, Miss, Pending, Queue};
use crate::input::event::Delivery;
use crate::input::event::feature;
use crate::input::event::{
    InputEvent, MAX_CONTROLLERS, TouchpadContact, modifier, touch_event, touchpad,
};

/// 256 slots for standard keys and 256 slots for keys with `modifier::EXTENDED` set so pairs
/// sharing the same low virtual-key byte (e.g. main Enter vs keypad Enter) never collide.
const HELD_KEYS: usize = 512;
const HELD_MOUSE_BUTTONS: usize = 8;
/// Some clients allocate fresh pointer IDs for every tap, even during a long interruption.
const HELD_FINGERS_PER_PAD: usize = 8;

fn held_key_slot(key_code: u16, modifiers: u8) -> usize {
    let base = usize::from(key_code & 0xFF);
    if (modifiers & modifier::EXTENDED) != 0 {
        base + 256
    } else {
        base
    }
}

/// The latest state of what the host must not lose while it is silent.
pub(super) struct Held {
    keyboard: Vec<Option<Pending>>,
    mouse_buttons: [Option<Pending>; HELD_MOUSE_BUTTONS],
    controllers: [Option<Pending>; MAX_CONTROLLERS as usize],
    arrivals: [Option<Pending>; MAX_CONTROLLERS as usize],
    identities: [Option<Pending>; MAX_CONTROLLERS as usize],
    speaker_bindings: [Option<Pending>; MAX_CONTROLLERS as usize],
    steam_attributes: [Option<Pending>; MAX_CONTROLLERS as usize],
    motion: [[Option<Pending>; MAX_MOTION_TYPES]; MAX_CONTROLLERS as usize],
    batteries: [Option<Pending>; MAX_CONTROLLERS as usize],
    /// Ends of controller touches, one for each finger.
    controller_touch_ends: Vec<Pending>,
    touch: Option<Pending>,
    pen: Option<Pending>,
    touchpad: Option<Pending>,
    dropped: u32,
}

impl Default for Held {
    fn default() -> Self {
        Self {
            keyboard: vec![None; HELD_KEYS],
            mouse_buttons: Default::default(),
            controllers: Default::default(),
            arrivals: Default::default(),
            identities: Default::default(),
            speaker_bindings: Default::default(),
            steam_attributes: Default::default(),
            motion: Default::default(),
            batteries: Default::default(),
            controller_touch_ends: Vec::new(),
            touch: None,
            pen: None,
            touchpad: None,
            dropped: 0,
        }
    }
}

/// Whether this is a controller's last state, whose mask leaves out itself.
fn is_goodbye(state: &Pending) -> bool {
    matches!(state.event, InputEvent::Controller { number, active_mask, .. } if active_mask & (1 << number) == 0)
}

impl Held {
    pub(super) fn clear_speaker_binding(&mut self, slot: u8) {
        if let Some(entry) = self.speaker_bindings.get_mut(usize::from(slot)) {
            *entry = None;
        }
    }

    pub(super) fn clear_steam_attributes(&mut self, slot: u8) {
        if let Some(entry) = self.steam_attributes.get_mut(usize::from(slot)) {
            *entry = None;
        }
    }

    /// Takes over the newest mask of connected controllers. The host unplugs whom a mask leaves
    /// out, so a state from before another controller joined must not bring its old one. What was
    /// held for controllers that are gone goes too, except their own goodbyes: the host may not
    /// unplug one for another's packet, as that can be from before it joined.
    fn set_active(&mut self, mask: u16) {
        for slot in (0..usize::from(MAX_CONTROLLERS)).filter(|slot| mask & (1 << slot) == 0) {
            // An identity alone is a controller's that is about to arrive.
            if self.arrivals[slot].take().is_some() {
                self.identities[slot] = None;
            }
            self.speaker_bindings[slot] = None;
            self.steam_attributes[slot] = None;
            if !self.controllers[slot].as_ref().is_some_and(is_goodbye) {
                self.controllers[slot] = None;
            }
            self.motion[slot] = Default::default();
            self.batteries[slot] = None;
        }
        self.controller_touch_ends.retain(|end| {
            matches!(end.event, InputEvent::ControllerTouch { number, .. } if mask & (1 << number) != 0)
        });
        for state in self.controllers.iter_mut().flatten() {
            if let InputEvent::Controller { active_mask, .. } = &mut state.event {
                *active_mask = mask;
            }
        }
    }
}

impl<T: InputTransport> Queue<T> {
    /// The number of packets held back since the host went silent.
    pub fn held_count(&self) -> u32 {
        self.held.dropped
    }

    pub(super) fn note_held(&mut self, kind: Option<InputKind>) {
        self.watch.missed(kind, Miss::PcSilent, Instant::now());
        self.holding = true;
        self.held.dropped = self.held.dropped.wrapping_add(1);
    }

    /// `kind`: what the player did, for the log.
    pub(super) fn hold(&mut self, mut pending: Pending, kind: Option<InputKind>) {
        self.note_held(kind);
        let touchpad_single = self.feature_flags & feature::TOUCHPAD_EVENTS != 0;
        let held = &mut self.held;
        match pending.event {
            InputEvent::Keyboard {
                key_code,
                modifiers,
                ..
            } => held.keyboard[held_key_slot(key_code, modifiers)] = Some(pending),
            InputEvent::MouseButton { button, .. } => {
                if let Some(slot) = held.mouse_buttons.get_mut(usize::from(button)) {
                    *slot = Some(pending);
                }
            }
            InputEvent::Controller {
                number,
                active_mask,
                ..
            } => {
                held.set_active(active_mask);
                if let Some(slot) = held.controllers.get_mut(usize::from(number)) {
                    *slot = Some(pending);
                }
            }
            InputEvent::ControllerArrival {
                number,
                kind,
                capabilities,
                ..
            } => {
                use rubylight_protocol::ps_speaker_pcm::{CTYPE_PS, PS_SPEAKER_CAPABILITY};
                use rubylight_protocol::steam_controller::{
                    LI_CCAP_STEAM_ATTRIBUTES, LI_CTYPE_STEAM,
                };
                if kind != CTYPE_PS || capabilities & PS_SPEAKER_CAPABILITY == 0 {
                    held.clear_speaker_binding(number);
                }
                if (kind != LI_CTYPE_STEAM || capabilities & LI_CCAP_STEAM_ATTRIBUTES == 0)
                    && let Some(slot) = held.steam_attributes.get_mut(usize::from(number))
                {
                    *slot = None;
                }
                if let Some(slot) = held.arrivals.get_mut(usize::from(number)) {
                    *slot = Some(pending);
                }
            }
            InputEvent::ControllerIdentity { number, .. } => {
                if let Some(slot) = held.identities.get_mut(usize::from(number)) {
                    *slot = Some(pending);
                }
            }
            InputEvent::SpeakerBinding { number, .. } => {
                if let Some(slot) = held.speaker_bindings.get_mut(usize::from(number)) {
                    *slot = Some(pending);
                }
            }
            InputEvent::SteamAttributes(attributes) => {
                if let Some(slot) = held
                    .steam_attributes
                    .get_mut(usize::from(attributes.controller))
                {
                    *slot = Some(pending);
                }
            }
            InputEvent::ControllerMotion {
                number,
                motion_type,
                ..
            } => {
                if (1..=MAX_MOTION_TYPES as u8).contains(&motion_type)
                    && let Some(slots) = held.motion.get_mut(usize::from(number))
                {
                    slots[usize::from(motion_type - 1)] = Some(pending);
                }
            }
            InputEvent::ControllerBattery { number, .. } => {
                if let Some(slot) = held.batteries.get_mut(usize::from(number)) {
                    *slot = Some(pending);
                }
            }
            // The host still has a finger down that was lifted meanwhile. Only that finger's end
            // goes: after a cancel for all, one that stayed down would be dead until its next touch.
            InputEvent::ControllerTouch {
                number,
                event,
                touchpad,
                pointer_id,
                ..
            } if touch_event::is_end(event) => {
                held.controller_touch_ends.retain(|end| {
                    !matches!(
                        end.event,
                        InputEvent::ControllerTouch {
                            number: n,
                            event: e,
                            touchpad: t,
                            pointer_id: p,
                            ..
                        } if n == number
                            && (event == touch_event::CANCEL_ALL
                                || e != touch_event::CANCEL_ALL && (t, p) == (touchpad, pointer_id))
                    )
                });
                let same_pad = |end: &Pending| matches!(end.event, InputEvent::ControllerTouch { number: n, .. } if n == number);
                if held
                    .controller_touch_ends
                    .iter()
                    .filter(|end| same_pad(end))
                    .count()
                    >= HELD_FINGERS_PER_PAD
                {
                    held.controller_touch_ends.retain(|end| !same_pad(end));
                    pending.event = InputEvent::ControllerTouch {
                        number,
                        event: touch_event::CANCEL_ALL,
                        touchpad: 0,
                        pointer_id: 0,
                        x: 0.,
                        y: 0.,
                        pressure: 0.,
                    };
                }
                held.controller_touch_ends.push(pending);
            }
            // Contacts from the silence are cancelled once the host is back.
            InputEvent::Touch { ref mut event, .. } => {
                *event = touch_event::CANCEL_ALL;
                pending.delivery = Delivery::Reliable;
                held.touch = Some(pending);
            }
            InputEvent::Pen { ref mut event, .. } => {
                *event = touch_event::CANCEL_ALL;
                pending.delivery = Delivery::Reliable;
                held.pen = Some(pending);
            }
            InputEvent::Touchpad {
                ref mut event,
                ref mut buttons,
                ..
            } => {
                *event = touch_event::CANCEL_ALL;
                *buttons = 0;
                pending.delivery = Delivery::Reliable;
                held.touchpad = Some(pending);
            }
            InputEvent::TouchpadFrame {
                width_mm,
                height_mm,
                ..
            } => {
                let cancel = if touchpad_single {
                    InputEvent::Touchpad {
                        event: touch_event::CANCEL_ALL,
                        buttons: 0,
                        rotation: touchpad::ROTATION_UNKNOWN,
                        pointer_id: 0,
                        width_mm,
                        height_mm,
                        x: 0.0,
                        y: 0.0,
                        pressure: 0.0,
                        contact_major: 0.0,
                        contact_minor: 0.0,
                    }
                } else {
                    let mut contacts = [TouchpadContact::default(); touchpad::MAX_FRAME_CONTACTS];
                    contacts[0] = TouchpadContact {
                        event: touch_event::CANCEL_ALL,
                        pointer_id: 0,
                        x: 0.0,
                        y: 0.0,
                        pressure: 0.0,
                    };
                    InputEvent::TouchpadFrame {
                        count: 1,
                        buttons: 0,
                        rotation: touchpad::ROTATION_UNKNOWN,
                        width_mm,
                        height_mm,
                        contacts,
                    }
                };
                held.touchpad = Some(Pending {
                    channel: cancel.group(),
                    delivery: Delivery::Reliable,
                    event: cancel,
                });
            }
            // Motion, scrolling, text and the rest from the silence are dropped.
            _ => {}
        }
    }

    /// Sends the latest held state: identities and arrivals, then releases before presses, then controller
    /// state and lifted fingers, then touch and pen cancels.
    pub(super) fn release_held<S: InputEncoder<T>>(&mut self, out: &mut S) {
        let held = std::mem::take(&mut self.held);
        self.holding = false;
        let mut send = |pending: &Option<Pending>, out: &mut S| {
            if let Some(p) = pending {
                self.put(&p.event, p.channel, p.delivery, out);
            }
        };
        let is_down = |p: &Option<Pending>| {
            matches!(
                p,
                Some(Pending {
                    event: InputEvent::Keyboard { down: true, .. }
                        | InputEvent::MouseButton { down: true, .. },
                    ..
                })
            )
        };
        // Each identity, speaker binding, and Steam attributes packet goes before the arrivals:
        // the host picks the pad and takes the binding or attributes on arrival.
        for slot in held
            .identities
            .iter()
            .chain(&held.speaker_bindings)
            .chain(&held.steam_attributes)
            .chain(&held.arrivals)
        {
            send(slot, out);
        }
        for slot in held
            .keyboard
            .iter()
            .chain(&held.mouse_buttons)
            .filter(|p| !is_down(p))
        {
            send(slot, out);
        }
        for slot in held
            .keyboard
            .iter()
            .chain(&held.mouse_buttons)
            .filter(|p| is_down(p))
        {
            send(slot, out);
        }
        for number in 0..usize::from(MAX_CONTROLLERS) {
            send(&held.controllers[number], out);
            send(&held.motion[number][0], out);
            send(&held.motion[number][1], out);
            send(&held.batteries[number], out);
        }
        for end in held.controller_touch_ends {
            send(&Some(end), out);
        }
        send(&held.touch, out);
        send(&held.pen, out);
        send(&held.touchpad, out);
        if held.touchpad.is_some() {
            self.touchpad_buttons = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::input::packets::InputWire;
    use super::*;
    use crate::control::negotiation::HostCapabilities;
    use crate::input::InputQueue;

    #[test]
    fn extended_and_standard_keys_do_not_collide_in_held_table() {
        let caps = HostCapabilities {
            app_version: [7, 1, 431, -1],
            ..Default::default()
        };
        let mut queue = InputQueue::new(&caps);
        let now = Instant::now();
        let mut out = Vec::new();
        queue.drain(now, false, &mut out);
        out.clear();

        // Main Enter (VK_RETURN = 0x0D, non-extended) pressed down, then keypad Enter
        // (same low byte 0x0D, modifier::EXTENDED) released during host silence.
        queue.hold(
            Pending::new(InputEvent::Keyboard {
                key_code: 0x800D,
                down: true,
                modifiers: 0,
                flags: 0,
            }),
            Some(InputKind::Key),
        );
        queue.hold(
            Pending::new(InputEvent::Keyboard {
                key_code: 0x800D,
                down: false,
                modifiers: modifier::EXTENDED,
                flags: 0,
            }),
            Some(InputKind::Key),
        );

        assert!(queue.held.keyboard[0x0D].is_some());
        assert!(queue.held.keyboard[0x0D + 256].is_some());

        queue.poll(now, false, &mut out);
        assert_eq!(out.len(), 2, "both main and keypad Enter must replay");
        // Release replays before press.
        assert_eq!(
            out[0].data,
            InputEvent::Keyboard {
                key_code: 0x800D,
                down: false,
                modifiers: modifier::EXTENDED,
                flags: 0,
            }
            .encode(true)
        );
        assert_eq!(
            out[1].data,
            InputEvent::Keyboard {
                key_code: 0x800D,
                down: true,
                modifiers: 0,
                flags: 0,
            }
            .encode(true)
        );
    }
}
