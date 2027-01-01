//! Producer `send_*` methods on [`InputQueue`]: mouse, keyboard, text, controllers,
//! scrolling, touch, pen and laptop touchpad input.

use std::time::Instant;

use nightjar_policy::controller::gyro_button::GyroSample;
use rubylight_protocol::direct_input::FLAG_ADDITIVE;
use rubylight_protocol::pen;

use super::repeat::{IDLE_REFRESH, TRIGGER_BITS, trigger_bits};
use super::{
    Entry, GFE_CONTROLLERS, InputError, InputQueue, MAX_MOTION_TYPES, Pending, WHEEL_DELTA,
    is_mouse_entry,
};
use crate::control::negotiation::feature;
use crate::control::wire::Delivery;
use crate::input::packets::{
    InputEvent, MAX_CONTROLLERS, TouchpadContact, button, capability, motion_type, touch_event,
    touchpad,
};

impl InputQueue {
    pub fn send_mouse_move(&mut self, dx: i16, dy: i16) -> Result<(), InputError> {
        self.check()?;
        if dx == 0 && dy == 0 {
            return Ok(());
        }
        // The pointer was just placed and the host may not know: that comes first.
        if !self.has_mouse_barrier(true)
            && let Some(position) = self.unconfirmed_position()
        {
            let _ = self.offer_event(position);
        }
        let waiting = self.waiting_move();
        let (mut x, mut y) = (i32::from(dx), i32::from(dy));
        if let Some((_, moved)) = waiting {
            x += moved.0;
            y += moved.1;
        }
        if self.direct_input.is_some()
            && !self.holding
            && !self.has_mouse_barrier(true)
        {
            let now = Instant::now();
            let interval = self.relative_motion_interval();
            let due = interval.is_zero()
                || self
                    .last_mouse
                    .is_none_or(|last| now.saturating_duration_since(last) >= interval);
            if due
                && let (Ok(dx), Ok(dy)) = (i16::try_from(x), i16::try_from(y))
                && (dx != 0 || dy != 0)
                && self.try_send_direct(&InputEvent::MouseMove { dx, dy }, FLAG_ADDITIVE)
            {
                if let Some((at, _)) = waiting {
                    self.entries.remove(at);
                    self.mouse_timer_armed = false;
                }
                self.last_mouse = Some(now);
                return Ok(());
            }
        }
        if let Some(entry) = waiting.and_then(|(at, _)| self.entries.get_mut(at)) {
            *entry = Entry::RelativeMouse((x, y));
            return Ok(());
        }
        self.offer(Entry::RelativeMouse((x, y)))
    }

    /// The queued move a new one joins, and its motion so far: the newest entry from the mouse if
    /// that is a move. Behind a click it stays behind, or the click would land elsewhere.
    fn waiting_move(&self) -> Option<(usize, (i32, i32))> {
        let at = self.entries.iter().rposition(is_mouse_entry)?;
        match self.entries[at] {
            Entry::RelativeMouse(moved) => Some((at, moved)),
            _ => None,
        }
    }

    /// An absolute position within a `width` x `height` reference area.
    pub fn send_mouse_position(
        &mut self,
        x: i16,
        y: i16,
        width: i16,
        height: i16,
    ) -> Result<(), InputError> {
        self.check()?;
        let fraction = |v: i16, size: i16| {
            let span = f32::from(size) - 1.0;
            if span <= 0.0 {
                0.0
            } else {
                f32::from(v).clamp(0.0, span) / span
            }
        };
        self.position = (fraction(x, width), fraction(y, height));
        if self.direct_input.is_some()
            && !self.holding
            && !self.has_mouse_barrier(false)
        {
            let now = Instant::now();
            let interval = self.motion_interval();
            let due = self.unbatched
                || self
                    .last_mouse
                    .is_none_or(|last| now.saturating_duration_since(last) >= interval);
            let event = InputEvent::MousePosition {
                x,
                y,
                width: width.wrapping_sub(1),
                height: height.wrapping_sub(1),
            };
            if due && self.try_send_direct(&event, 0) {
                if let Some(pos) = self
                    .entries
                    .iter()
                    .position(|e| matches!(e, Entry::AbsoluteMouse(_)))
                {
                    self.entries.remove(pos);
                    self.mouse_timer_armed = false;
                }
                self.last_mouse = Some(now);
                return Ok(());
            }
        }
        // Only a position nothing from the mouse follows takes the newer one: a click behind it
        // belongs where the pointer was.
        let position = (x, y, width, height);
        let last = self.entries.iter().rposition(is_mouse_entry);
        if let Some(Entry::AbsoluteMouse(waiting)) = last.and_then(|at| self.entries.get_mut(at)) {
            *waiting = position;
            return Ok(());
        }
        self.offer(Entry::AbsoluteMouse(position))
    }

    /// Relative motion sent as an absolute position, from the last position sent.
    pub fn send_mouse_move_as_position(
        &mut self,
        dx: i16,
        dy: i16,
        width: i16,
        height: i16,
    ) -> Result<(), InputError> {
        let old_x = (self.position.0 * (f32::from(width) - 1.0) + 0.5) as i16;
        let old_y = (self.position.1 * (f32::from(height) - 1.0) + 0.5) as i16;
        let clamp = |v: i32, max: i16| v.clamp(0, i32::from(max.max(0))) as i16;
        self.send_mouse_position(
            clamp(i32::from(old_x) + i32::from(dx), width),
            clamp(i32::from(old_y) + i32::from(dy), height),
            width,
            height,
        )
    }

    pub fn send_mouse_button(&mut self, button: u8, down: bool) -> Result<(), InputError> {
        self.check()?;
        if down {
            self.play.pressed();
        }
        // In a backlog share space without adding motion across a click. Normally keep the move
        // separate so it can leave by UDP even while the reliable window is closed.
        let len = self.entries.len();
        if len >= 32
            && let Some(entry) = self.entries.get_mut(len - 1)
            && let Entry::RelativeMouse(moved) = *entry
        {
            *entry = Entry::MoveAndClick(moved, button, down);
            self.mouse_timer_armed = false;
            return Ok(());
        }
        self.offer_event(InputEvent::MouseButton { button, down })
    }

    /// A key with a Windows virtual key code. GFE gets the modifier fix-ups the C applies;
    /// `flags` reaches Sunshine hosts only.
    pub fn send_keyboard(
        &mut self,
        key_code: u16,
        down: bool,
        mut modifiers: u8,
        flags: u8,
    ) -> Result<(), InputError> {
        use crate::input::packets::modifier::*;
        self.check()?;
        let mut key_code = key_code;
        if key_code & 0x7FFF == crate::input::packets::KEYPAD_ENTER {
            key_code &= !0x100;
            modifiers |= EXTENDED;
        }
        if !self.sunshine {
            match key_code & 0xFF {
                // GFE drops events carrying META, but the Windows key itself works without it.
                0x5B | 0x5C => modifiers &= !META,
                0xA0 => modifiers |= SHIFT,
                0xA1 => modifiers &= !SHIFT,
                0xA2 => modifiers |= CTRL,
                0xA3 => modifiers &= !CTRL,
                0xA4 => modifiers |= ALT,
                0xA5 => modifiers &= !ALT,
                _ => {}
            }
            modifiers &= !EXTENDED;
        }
        let flags = if self.sunshine { flags } else { 0 };
        self.offer_event(InputEvent::Keyboard {
            key_code,
            down,
            modifiers,
            flags,
        })
    }

    pub fn send_text(&mut self, text: &str) -> Result<(), InputError> {
        self.check()?;
        if text.is_empty() {
            return Ok(());
        }
        self.offer(Entry::Text(text.as_bytes().to_vec()))
    }

    /// A controller's full state. Calls with unchanged buttons update a state still queued.
    #[allow(clippy::too_many_arguments)]
    pub fn send_controller(
        &mut self,
        number: u16,
        mut active_mask: u16,
        mut buttons: u32,
        left_trigger: u8,
        right_trigger: u8,
        left_stick: (i16, i16),
        right_stick: (i16, i16),
    ) -> Result<(), InputError> {
        self.check()?;
        // Callers that passed a sign-extended 16-bit value set every upper flag with Y.
        if buttons & 0x8000_0000 != 0 {
            buttons &= 0xFFFF;
        }
        // The C button's flag (0x40_0000) is also a Steam Controller's left
        // grip touch (`rubylight_protocol::steam_controller::LEFT_GRIP_TOUCH_FLAG`),
        // so it may not be cleared here for every pad: a host without
        // `ControllerIdentityVersion` would never see the left grip
        // (nightjar#125). The desktop sends its own C press only to a host
        // that takes identities (`send_state` in `gamepad.rs`).
        let number = if self.sunshine {
            number % u16::from(MAX_CONTROLLERS)
        } else {
            // GFE takes four controllers and no extended buttons; MISC stands in for Guide.
            active_mask &= (1 << GFE_CONTROLLERS) - 1;
            if buttons & button::MISC != 0 {
                buttons |= button::SPECIAL;
            }
            number % u16::from(GFE_CONTROLLERS)
        };
        self.known_models &= active_mask;
        let left = self.speaker_slots & !active_mask;
        // The host adds a controller on a packet with its own number: one the mask only names
        // has yet to arrive, and its arrival still takes a speaker binding.
        self.speaker_slots = active_mask & (self.speaker_slots | 1 << number);
        if left != 0 {
            for slot in 0..MAX_CONTROLLERS {
                if left & (1 << slot) != 0 {
                    if let Some(owners) = &self.ps_speaker {
                        owners.set(slot, 0);
                    }
                    self.held.clear_speaker_binding(slot);
                    self.held.clear_steam_attributes(slot);
                    self.controller_direct_state[usize::from(slot)] = None;
                    self.last_controllers[usize::from(slot)] = None;
                    self.repeat_forget(slot);
                }
            }
            for last in self.last_controllers.iter_mut().flatten() {
                if let InputEvent::Controller { active_mask, .. } = last {
                    *active_mask &= !left;
                }
            }
        }
        let now = Instant::now();
        self.play.controller(
            usize::from(number),
            active_mask,
            buttons,
            [left_trigger, right_trigger],
            [left_stick, right_stick],
            now,
        );
        if self.gyro.controller(
            usize::from(number),
            active_mask,
            buttons,
            left_trigger,
            right_trigger,
        ) {
            // A full queue costs this zero, not the state: the next samples bring more.
            let _ = self.queue_motion(number as u8, motion_type::GYRO, [0.0; 3]);
        }
        let event = InputEvent::Controller {
            number,
            active_mask,
            buttons,
            left_trigger,
            right_trigger,
            left_stick,
            right_stick,
        };
        let slot = usize::from(number);
        self.last_controllers[slot] = (active_mask & (1 << slot) != 0).then(|| event.clone());
        let axes_mask = u8::from(left_trigger != 0)
            | (u8::from(right_trigger != 0) << 1)
            | (u8::from(left_stick != (0, 0)) << 2)
            | (u8::from(right_stick != (0, 0)) << 3);
        // With numbered input a trigger's pull is an event as well: a shot must not be lost
        // because the state that held it was, nor merged with its release.
        let pulled =
            self.controller_direct_state[slot].map_or(0, |(_, _, axes)| axes & TRIGGER_BITS);
        let triggers = if self.repeat.is_some() {
            trigger_bits(pulled, left_trigger, right_trigger)
        } else {
            0
        };
        let axes_mask = axes_mask | triggers;
        // Pure analog stick/trigger updates bypass ENet when buttons and active_mask are
        // unchanged and no prior controller event or same-slot touch/setup barrier is
        // queued for this slot. Any individual stick or trigger returning to neutral
        // (`(prev_axes & !axes_mask) != 0`) stays on reliable ENet so a released control
        // never sticks if a UDP datagram is dropped.
        if let Some(direct) = &self.direct_input
            && !self.holding
            && self.controller_batch[slot].is_none()
            && !self.has_controller_touch_barrier_for(number as u8)
            && let Some((prev_mask, prev_buttons, prev_axes)) = self.controller_direct_state[slot]
            && prev_mask == active_mask
            && prev_buttons == buttons
            && (prev_axes & !axes_mask) == 0
            && (axes_mask & !prev_axes & TRIGGER_BITS) == 0
        {
            // A USB pad can report neutral 1000 times a second. Its first report and
            // each release already travel reliably and repeat until confirmed.
            if buttons == 0
                && axes_mask == 0
                && active_mask & (1 << slot) != 0
                && self.repeat.is_some()
                && direct.ready()
            {
                if self.send_idle_pad(&event, slot, now) {
                    return Ok(());
                }
            } else if self.try_send_direct(&event, 0) {
                self.keep_controller_state(slot, active_mask, buttons, axes_mask);
                return Ok(());
            }
        }
        let sunshine = self.sunshine;
        let same_buttons = |queued: &InputEvent| match queued {
            InputEvent::Controller {
                active_mask: old_active,
                buttons: old,
                ..
            } => {
                *old_active == active_mask
                    && pulled == triggers
                    && *old as u16 == buttons as u16
                    && (!sunshine || (*old >> 16) as u16 == (buttons >> 16) as u16)
            }
            _ => false,
        };
        // A stick or trigger back in the middle is the player's doing too, if it was out before.
        let by_player =
            buttons != 0 || axes_mask != 0 || self.controllers_in_use & (1 << slot) != 0;
        if let Some(id) = self.controller_batch[slot]
            && let Some(at) = self
                .entries
                .iter()
                .rposition(|e| matches!(e, Entry::Controller { id: queued, .. } if *queued == id))
            && let Some(Entry::Controller {
                state,
                by_player: counts,
                ..
            }) = self.entries.get_mut(at)
            && same_buttons(&state.event)
        {
            state.event = event;
            if by_player && !*counts {
                // What the player did waits from now on, not since the controller arrived.
                *counts = true;
                self.entries.restart(at, Instant::now());
            }
            self.keep_controller_state(slot, active_mask, buttons, axes_mask);
            return Ok(());
        }
        let id = self.next_id;
        self.next_id += 1;
        self.offer(Entry::Controller {
            id,
            state: Pending::new(event),
            by_player,
        })?;
        self.controller_batch[slot] = Some(id);
        self.keep_controller_state(slot, active_mask, buttons, axes_mask);
        Ok(())
    }

    fn keep_controller_state(&mut self, slot: usize, active_mask: u16, buttons: u32, axes: u8) {
        self.controller_direct_state[slot] = Some((active_mask, buttons, axes));
        let in_use = u16::from(buttons != 0 || axes != 0);
        self.controllers_in_use = (self.controllers_in_use & !(1 << slot)) | (in_use << slot);
        if in_use == 0
            && let Some(repeat) = &mut self.repeat
        {
            repeat.next_idle[slot] = Instant::now() + IDLE_REFRESH;
        }
    }

    /// Tells a host with `ControllerIdentityVersion` which controller `number` is, by its USB
    /// vendor and product. Send it before the arrival: the host chooses the virtual pad then.
    /// Nothing is sent to any other host.
    pub fn send_controller_identity(
        &mut self,
        number: u8,
        vendor: u16,
        product: u16,
    ) -> Result<(), InputError> {
        self.check()?;
        if !self.controller_identity {
            return Ok(());
        }
        let number = number % MAX_CONTROLLERS;
        let bit = 1 << number;
        // An unknown model has no identity to announce, unless it replaces a known
        // controller in a live slot. Then the old identity must go before arrival.
        let known = (vendor, product) != (0, 0);
        if !known && self.known_models & bit == 0 {
            return Ok(());
        }
        self.offer_event(InputEvent::ControllerIdentity {
            number,
            vendor,
            product,
        })?;
        if known {
            self.known_models |= bit;
        } else {
            self.known_models &= !bit;
        }
        Ok(())
    }

    /// Sends a physical Steam Controller (2026)'s firmware attributes (`0x5500_0008`) on a Sunshine
    /// stream before its `LI_CTYPE_STEAM` arrival. Nothing is sent to GFE hosts.
    pub fn send_steam_attributes(
        &mut self,
        mut attributes: rubylight_protocol::steam_controller::SteamAttributes,
    ) -> Result<(), InputError> {
        self.check()?;
        if !self.sunshine {
            return Ok(());
        }
        attributes.controller %= MAX_CONTROLLERS;
        self.offer_event(InputEvent::SteamAttributes(attributes))
    }

    /// Announces a controller to Sunshine hosts, then sends a neutral state for hosts that do
    /// not take arrivals.
    pub fn send_controller_arrival(
        &mut self,
        number: u8,
        active_mask: u16,
        kind: u8,
        supported_buttons: u32,
        capabilities: u16,
    ) -> Result<(), InputError> {
        self.send_controller_capabilities(number, kind, supported_buttons, capabilities)?;
        self.send_controller(
            u16::from(number % MAX_CONTROLLERS),
            active_mask,
            0,
            0,
            0,
            (0, 0),
            (0, 0),
        )
    }

    /// Announces another physical controller sharing an active player. The caller follows
    /// with the combined state so the game never sees a release between the two reports.
    pub fn send_controller_capabilities(
        &mut self,
        number: u8,
        kind: u8,
        supported_buttons: u32,
        mut capabilities: u16,
    ) -> Result<(), InputError> {
        self.check()?;
        let number = number % MAX_CONTROLLERS;
        self.controller_direct_state[usize::from(number)] = None;
        self.controllers_in_use &= !(1 << number);
        if capabilities & capability::DUAL_TOUCHPAD != 0 {
            capabilities |= capability::TOUCHPAD;
        }
        if self.sunshine {
            self.tell_of_joining(number);
            capabilities = self.bind_speaker(number, kind, capabilities);
            self.offer_event(InputEvent::ControllerArrival {
                number,
                kind,
                capabilities,
                supported_buttons,
            })?;
        }
        Ok(())
    }

    /// Names the controller `joining` in the others' states before its arrival leaves. A host
    /// unplugs whom a state leaves out, and one from before may still be on its way to it: the
    /// reliable state here goes ahead of the arrival and makes that one count for nothing.
    fn tell_of_joining(&mut self, joining: u8) {
        let bit = 1 << joining;
        if self.speaker_slots & bit != 0 {
            return;
        }
        for at in 0..self.entries.len() {
            if let Some(Entry::Controller { state, .. }) = self.entries.get_mut(at)
                && let InputEvent::Controller {
                    number,
                    active_mask,
                    ..
                } = &mut state.event
                && *number != u16::from(joining)
            {
                *active_mask |= bit;
            }
        }
        for slot in 0..usize::from(MAX_CONTROLLERS) {
            if slot == usize::from(joining) {
                continue;
            }
            let Some(InputEvent::Controller { active_mask, .. }) = &mut self.last_controllers[slot]
            else {
                continue;
            };
            if *active_mask & bit != 0 {
                continue;
            }
            *active_mask |= bit;
            if self.controller_batch[slot].is_none() {
                let Some(event) = self.last_controllers[slot].clone() else {
                    continue;
                };
                let id = self.next_id;
                self.next_id += 1;
                let entry = Entry::Controller {
                    id,
                    state: Pending::new(event),
                    by_player: false,
                };
                if self.offer(entry).is_err() {
                    continue;
                }
                self.controller_batch[slot] = Some(id);
            }
            if let Some((mask, ..)) = &mut self.controller_direct_state[slot] {
                *mask |= bit;
            }
        }
    }

    /// A PlayStation arrival asking for speaker PCM (0x4000) keeps it only on a stream that
    /// negotiated it, behind a binding queued just before it on the same channel; any other
    /// type's 0x4000 (a Steam Controller's attributes) is left alone.
    fn bind_speaker(&mut self, number: u8, kind: u8, capabilities: u16) -> u16 {
        use rubylight_protocol::ps_speaker_pcm::{CTYPE_PS, PS_SPEAKER_CAPABILITY};
        if kind != CTYPE_PS {
            if let Some(owners) = &self.ps_speaker {
                owners.set(number, 0);
            }
            self.held.clear_speaker_binding(number);
            return capabilities;
        }
        let Some(owners) = self.ps_speaker.clone() else {
            return capabilities & !PS_SPEAKER_CAPABILITY;
        };
        let present = self.speaker_slots & (1 << number) != 0;
        self.speaker_slots |= 1 << number;
        if capabilities & PS_SPEAKER_CAPABILITY == 0 {
            owners.set(number, 0);
            self.held.clear_speaker_binding(number);
            return capabilities;
        }
        if present {
            // The same controller announced again (its audio changed): the host ignores a
            // binding for its slot, and one that keeps the binding it took plays on.
            return if owners.get(u16::from(number)) != 0 {
                capabilities
            } else {
                self.held.clear_speaker_binding(number);
                capabilities & !PS_SPEAKER_CAPABILITY
            };
        }
        owners.set(number, 0);
        self.held.clear_speaker_binding(number);
        let bound = crate::control::ps_speaker::next_owner().filter(|owner| {
            self.offer_event(InputEvent::SpeakerBinding {
                number,
                owner: *owner,
            })
            .is_ok()
        });
        match bound {
            Some(owner) => {
                owners.set(number, owner);
                capabilities
            }
            None => {
                // The arrival most likely finds the queue full too. Announced again, it is bound then.
                self.speaker_slots &= !(1 << number);
                capabilities & !PS_SPEAKER_CAPABILITY
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_controller_touch(
        &mut self,
        number: u8,
        event: u8,
        touchpad: u8,
        pointer_id: u32,
        x: f32,
        y: f32,
        pressure: f32,
    ) -> Result<(), InputError> {
        self.check()?;
        if self.feature_flags & feature::CONTROLLER_TOUCH_EVENTS == 0 {
            return Err(InputError::Unsupported);
        }
        let number = number % MAX_CONTROLLERS;
        let touch = InputEvent::ControllerTouch {
            number,
            event,
            touchpad,
            pointer_id,
            x,
            y,
            pressure,
        };
        if event == touch_event::MOVE
            && !self.holding
            && self.direct_input.is_some()
            && !self.has_controller_touch_barrier_for(number)
            && self.try_send_direct(&touch, 0)
        {
            return Ok(());
        }
        // Keep subsequent controller updates ordered behind this touch: do not let a
        // later send_controller coalesce into an earlier queued Entry::Controller ahead
        // of this touch, and force the next controller update onto reliable ENet even
        // if poll() drains this queued touch (including a non-direct MOVE) first on
        // another thread (nightjar#395).
        let slot = usize::from(number);
        self.controller_batch[slot] = None;
        self.controller_direct_state[slot] = None;
        self.offer_event(touch)
    }

    /// Accelerometer (m/s², gravity included) or gyroscope (deg/s); only the latest value per
    /// controller and sensor is sent.
    pub fn send_controller_motion(
        &mut self,
        number: u8,
        kind: u8,
        x: f32,
        y: f32,
        z: f32,
    ) -> Result<(), InputError> {
        self.check()?;
        if !(1..=MAX_MOTION_TYPES as u8).contains(&kind) {
            return Err(InputError::Invalid);
        }
        if self.feature_flags & feature::CONTROLLER_TOUCH_EVENTS == 0 {
            return Err(InputError::Unsupported);
        }
        let number = number % MAX_CONTROLLERS;
        let mut xyz = [x, y, z];
        if kind == motion_type::GYRO {
            match self.gyro.sample(usize::from(number), xyz == [0.0; 3]) {
                GyroSample::Send => {}
                GyroSample::Rest => xyz = [0.0; 3],
                GyroSample::Drop => return Ok(()),
            }
        }
        self.queue_motion(number, kind, xyz)
    }

    /// A checked sample on its way, straight to the PC or into the queue.
    fn queue_motion(&mut self, number: u8, kind: u8, xyz: [f32; 3]) -> Result<(), InputError> {
        let is_gyro_park = kind == motion_type::GYRO && xyz == [0.0; 3];
        let can_direct = !is_gyro_park
            && !self.sensors[usize::from(number)][usize::from(kind - 1)].dirty
            && self.direct_input.is_some()
            && !self.holding
            && !self.has_controller_setup_for(number);
        if can_direct {
            let [x, y, z] = xyz;
            let motion = InputEvent::ControllerMotion {
                number,
                motion_type: kind,
                x,
                y,
                z,
            };
            if self.try_send_direct(&motion, 0) {
                return Ok(());
            }
        }
        let sensor = &mut self.sensors[usize::from(number)][usize::from(kind - 1)];
        sensor.xyz = xyz;
        if !sensor.dirty {
            self.offer(Entry::Motion { number, kind })?;
            self.sensors[usize::from(number)][usize::from(kind - 1)].dirty = true;
        }
        Ok(())
    }

    pub fn send_controller_battery(
        &mut self,
        number: u8,
        state: u8,
        percentage: u8,
    ) -> Result<(), InputError> {
        self.check()?;
        if !self.sunshine {
            return Err(InputError::Unsupported);
        }
        let number = number % MAX_CONTROLLERS;
        self.offer_event(InputEvent::ControllerBattery {
            number,
            state,
            percentage,
        })
    }

    /// Whole wheel clicks.
    pub fn send_scroll(&mut self, clicks: i8) -> Result<(), InputError> {
        self.send_high_res_scroll(i16::from(clicks) * WHEEL_DELTA as i16)
    }

    /// Scroll in 1/120 of a click. GFE's virtual HID devices take only whole clicks, so for
    /// them amounts are gathered into clicks.
    pub fn send_high_res_scroll(&mut self, amount: i16) -> Result<(), InputError> {
        self.check()?;
        if amount == 0 {
            return Ok(());
        }
        if !self.batched_scroll {
            return self.offer_event(InputEvent::Scroll { amount });
        }
        if (self.scroll_accumulator < 0 && amount > 0)
            || (self.scroll_accumulator > 0 && amount < 0)
        {
            self.scroll_accumulator = 0;
        }
        self.scroll_accumulator += i32::from(amount);
        while self.scroll_accumulator.abs() >= WHEEL_DELTA {
            let click = if self.scroll_accumulator > 0 {
                WHEEL_DELTA
            } else {
                -WHEEL_DELTA
            };
            self.offer_event(InputEvent::Scroll {
                amount: click as i16,
            })?;
            self.scroll_accumulator -= click;
        }
        Ok(())
    }

    /// A wheel turn in the events' units: one is a whole notch, and a trackpad sends a fraction of
    /// one per event. The fraction that is not a whole 1/120 of a click waits for the next turn,
    /// so a slow scroll still moves the page instead of vanishing in the conversion. The vertical
    /// axis goes first: a host that refuses horizontal scroll (GFE) must not cost the turn's
    /// scroll, and a full queue on one axis must not drop the other.
    pub fn send_wheel_turn(&mut self, x: f64, y: f64) -> Result<(), InputError> {
        let vertical = self.send_wheel_axis(y, true);
        let horizontal = self.send_wheel_axis(x, false);
        vertical.and(horizontal)
    }

    fn send_wheel_axis(&mut self, units: f64, vertical: bool) -> Result<(), InputError> {
        self.check()?;
        if !units.is_finite() || units == 0.0 {
            return Ok(());
        }
        let held = if vertical {
            self.wheel_units.1
        } else {
            self.wheel_units.0
        };
        let total = held + units * f64::from(WHEEL_DELTA);
        let whole = total.trunc().clamp(-32_000.0, 32_000.0) as i16;
        if whole == 0 {
            if vertical {
                self.wheel_units.1 = total
            } else {
                self.wheel_units.0 = total
            };
            return Ok(());
        }
        let result = if vertical {
            self.send_high_res_scroll(whole)
        } else {
            self.send_high_res_hscroll(whole)
        };
        let kept = match &result {
            Ok(()) => total - f64::from(whole),
            // The host never takes this axis: nothing would ever carry the fraction.
            Err(InputError::Unsupported) => 0.0,
            // The accumulator already owns the whole clicks of this axis: keeping them here too
            // would send them again with the next turn.
            Err(_) if vertical && self.batched_scroll => total - f64::from(whole),
            Err(_) => total,
        };
        if vertical {
            self.wheel_units.1 = kept
        } else {
            self.wheel_units.0 = kept
        };
        result
    }

    pub fn send_hscroll(&mut self, clicks: i8) -> Result<(), InputError> {
        self.send_high_res_hscroll(i16::from(clicks) * WHEEL_DELTA as i16)
    }

    pub fn send_high_res_hscroll(&mut self, amount: i16) -> Result<(), InputError> {
        self.check()?;
        if !self.sunshine {
            return Err(InputError::Unsupported);
        }
        if amount == 0 {
            return Ok(());
        }
        self.offer_event(InputEvent::HScroll { amount })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_touch(
        &mut self,
        event: u8,
        pointer_id: u32,
        x: f32,
        y: f32,
        pressure_or_distance: f32,
        contact_major: f32,
        contact_minor: f32,
        rotation: u16,
    ) -> Result<(), InputError> {
        self.check()?;
        if self.feature_flags & feature::PEN_TOUCH_EVENTS == 0 {
            return Err(InputError::Unsupported);
        }
        if event == touch_event::DOWN {
            self.play.pressed();
        }
        self.offer_event(InputEvent::Touch {
            event,
            pointer_id,
            x,
            y,
            pressure_or_distance,
            contact_major,
            contact_minor,
            rotation,
        })
    }

    /// `rotation` is the tilt's direction (stock), `roll` the barrel roll in degrees 0-359
    /// clockwise or [`pen::ROLL_UNKNOWN`]; the roll goes only to a host that takes it.
    #[allow(clippy::too_many_arguments)]
    pub fn send_pen(
        &mut self,
        event: u8,
        tool: u8,
        buttons: u8,
        x: f32,
        y: f32,
        pressure_or_distance: f32,
        contact_major: f32,
        contact_minor: f32,
        rotation: u16,
        tilt: u8,
        roll: u16,
    ) -> Result<(), InputError> {
        self.check()?;
        if self.feature_flags & feature::PEN_TOUCH_EVENTS == 0 {
            return Err(InputError::Unsupported);
        }
        if event == touch_event::DOWN {
            self.play.pressed();
        }
        // Moves and hovers without a button or tool change may be dropped for a newer one;
        // a tool change goes reliably (moonlight-common-c 1f82657, GPL-3.0).
        let delivery = if touch_event::is_batchable(event)
            && buttons == self.pen_buttons
            && tool == self.pen_tool
        {
            Delivery::Unreliable
        } else {
            Delivery::Reliable
        };
        let event = InputEvent::Pen {
            event,
            tool,
            buttons,
            x,
            y,
            pressure_or_distance,
            contact_major,
            contact_minor,
            rotation,
            tilt,
            roll: if self.pen_barrel_roll && roll < 360 {
                roll
            } else {
                pen::ROLL_UNKNOWN
            },
        };
        self.offer(Entry::Event(Pending {
            channel: event.channel(),
            delivery,
            event,
        }))?;
        // Only once it is queued: a refused event leaves the buttons and tool the host last
        // got, so the change tried again is still a change.
        self.pen_buttons = buttons;
        self.pen_tool = tool;
        Ok(())
    }

    /// `LiSendTouchpadFrameEvent`: the contacts of one laptop touchpad frame, at most
    /// [`touchpad::MAX_FRAME_CONTACTS`]. A host without `TOUCHPAD_FRAME_EVENTS` refuses it.
    pub fn send_touchpad_frame(
        &mut self,
        contacts: &[TouchpadContact],
        buttons: u8,
        width_mm: u16,
        height_mm: u16,
    ) -> Result<(), InputError> {
        self.check()?;
        if self.feature_flags & feature::TOUCHPAD_FRAME_EVENTS == 0 {
            return Err(InputError::Unsupported);
        }
        if contacts.len() > touchpad::MAX_FRAME_CONTACTS {
            return Err(InputError::Invalid);
        }
        let mut frame = [TouchpadContact::default(); touchpad::MAX_FRAME_CONTACTS];
        frame[..contacts.len()].copy_from_slice(contacts);
        // Only a frame of moves with no button change may be dropped for a newer one.
        let batchable = contacts.iter().all(|c| touch_event::is_batchable(c.event));
        let delivery = self.touchpad_delivery(batchable, buttons);
        let event = InputEvent::TouchpadFrame {
            count: contacts.len() as u8,
            buttons,
            rotation: touchpad::ROTATION_UNKNOWN,
            width_mm,
            height_mm,
            contacts: frame,
        };
        self.offer(Entry::Event(Pending {
            channel: event.channel(),
            delivery,
            event,
        }))?;
        self.touchpad_buttons = buttons;
        Ok(())
    }

    /// `LiSendTouchpadEvent`: one laptop touchpad contact. A host without `TOUCHPAD_EVENTS`
    /// refuses it.
    pub fn send_touchpad(
        &mut self,
        contact: TouchpadContact,
        buttons: u8,
        width_mm: u16,
        height_mm: u16,
    ) -> Result<(), InputError> {
        self.check()?;
        if self.feature_flags & feature::TOUCHPAD_EVENTS == 0 {
            return Err(InputError::Unsupported);
        }
        let delivery = self.touchpad_delivery(touch_event::is_batchable(contact.event), buttons);
        let event = InputEvent::Touchpad {
            event: contact.event,
            buttons,
            rotation: touchpad::ROTATION_UNKNOWN,
            pointer_id: contact.pointer_id,
            width_mm,
            height_mm,
            x: contact.x,
            y: contact.y,
            pressure: contact.pressure,
            contact_major: 0.0,
            contact_minor: 0.0,
        };
        self.offer(Entry::Event(Pending {
            channel: event.channel(),
            delivery,
            event,
        }))?;
        self.touchpad_buttons = buttons;
        Ok(())
    }

    /// Moves without a button change may be dropped; a click or release never is.
    fn touchpad_delivery(&self, batchable: bool, buttons: u8) -> Delivery {
        if batchable && buttons == self.touchpad_buttons {
            Delivery::Unreliable
        } else {
            Delivery::Reliable
        }
    }
}
