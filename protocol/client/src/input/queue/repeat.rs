//! Numbered input for a host that takes [`input_repeat`]: discrete events go out over ENet with
//! their number, and every direct-UDP datagram repeats what the host has not confirmed. A press
//! leaves as one packet: its copies follow a little later, or Wi-Fi may hold it back with them.

use std::time::{Duration, Instant};

use rubylight_protocol::direct_input::{FLAG_REPEAT, StreamKey};
use rubylight_protocol::input_repeat::{Sender, trigger_pulled};

use super::poll::note_sent;
use super::{InputQueue, InputSink};
use crate::control::wire::{Delivery, channel};
use crate::input::packets::{InputEvent, MAX_CONTROLLERS};

/// When to look again while the host is silent or the socket is gone.
const SILENT: Duration = Duration::from_millis(100);

/// The host retries failed controller removals on later reports. Keep a refresh
/// from an idle pad that is still reporting, without waking it up or inventing input.
pub(super) const IDLE_REFRESH: Duration = Duration::from_millis(100);

pub(super) struct Repeat {
    sender: Sender,
    /// Earliest time to forward another identical neutral report for each connected pad.
    pub(super) next_idle: [Instant; MAX_CONTROLLERS as usize],
    /// The last datagram, the last time one could not go out, or the messages that go before one.
    last: Option<Instant>,
    /// The last one could not go out.
    refused: bool,
    /// When the control thread will look again.
    armed: Option<Instant>,
    /// The last pointer position sent as a state, for a click to take along.
    position: Option<InputEvent>,
    body: Vec<u8>,
    message: Vec<u8>,
}

impl Repeat {
    pub(super) fn new() -> Self {
        Self {
            sender: Sender::default(),
            next_idle: [Instant::now(); MAX_CONTROLLERS as usize],
            last: None,
            refused: false,
            armed: None,
            position: None,
            body: Vec::with_capacity(256),
            message: Vec::with_capacity(64),
        }
    }

    /// With nothing left to repeat the control thread stops watching: the next event wakes it.
    fn rest(&mut self) {
        if !self.sender.pending() {
            self.armed = None;
        }
    }

    fn due(&self) -> Option<Instant> {
        let wait = self.sender.repeat_after_ms()?;
        let last = self.last?;
        Some(if self.refused {
            last + SILENT
        } else {
            last + Duration::from_millis(u64::from(wait))
        })
    }
}

/// The bits [`InputQueue::send_controller`] adds to a controller's axes for pulled triggers,
/// above its four for axes away from neutral.
pub(super) const TRIGGER_BITS: u8 = 0x30;

/// Those bits for the triggers' values now, after `before`.
pub(super) fn trigger_bits(before: u8, left: u8, right: u8) -> u8 {
    let bit = |value, bit: u8| {
        if trigger_pulled(value, before & bit != 0) {
            bit
        } else {
            0
        }
    };
    bit(left, 0x10) | bit(right, 0x20)
}

/// Whether the events of `channel` are numbered. Screen touch, pen and laptop touchpad are not:
/// their moves are many and travel over ENet, and an event must not overtake them.
fn is_numbered(channel: u8) -> bool {
    const PADS: u8 = MAX_CONTROLLERS;
    matches!(channel, channel::KEYBOARD | channel::MOUSE)
        || (channel::GAMEPAD_BASE..channel::GAMEPAD_BASE + PADS).contains(&channel)
        || (channel::SENSOR_BASE..channel::SENSOR_BASE + PADS).contains(&channel)
}

impl InputQueue {
    /// Whether the control thread has work here, or must stay awake for a repeat.
    pub(crate) fn has_work(&self) -> bool {
        !self.is_empty() || self.repeat_pending()
    }

    fn repeat_pending(&self) -> bool {
        self.repeat.as_ref().is_some_and(|r| r.sender.pending())
    }

    /// Whether a repeat falls due before the control thread looks again. A stick moving at
    /// 1000 Hz so wakes it every few milliseconds, not with every report.
    pub(super) fn repeat_needs_wake(&self) -> bool {
        let Some((repeat, due)) = self.repeat.as_ref().and_then(|r| Some((r, r.due()?))) else {
            return false;
        };
        !repeat
            .armed
            .is_some_and(|at| at <= due && repeat.last.is_none_or(|last| at >= last))
    }

    /// Whether a discrete event may leave although ENet's window is full: the direct datagram
    /// carries it, and a stale copy from ENet later changes nothing.
    pub(super) fn repeat_carries_events(&self) -> bool {
        self.direct_input.is_some()
            && self
                .repeat
                .as_ref()
                .is_some_and(|r| r.sender.log_has_room())
    }

    /// Hands one event to `out`, with its number if the host takes numbers.
    pub(super) fn put<S: InputSink>(
        &mut self,
        event: &InputEvent,
        channel: u8,
        delivery: Delivery,
        out: &mut S,
    ) {
        note_sent(self.frame_warp.as_deref(), event);
        self.mouse_in_batch |= channel == channel::MOUSE;
        // A finger's move or a gyro reading that had to queue is numbered too. Without a number
        // it could reach the host after the finger's lift, which a datagram brought sooner.
        let numbered =
            is_numbered(channel) && (delivery == Delivery::Reliable || self.direct_input.is_some());
        if self.repeat.is_none() || !numbered {
            out.push_event(event, self.sunshine, channel, delivery);
            return;
        }
        // A click lands where the pointer is: the position goes with it if the host may lack it.
        if matches!(
            event,
            InputEvent::MouseButton { .. } | InputEvent::Scroll { .. } | InputEvent::HScroll { .. }
        ) && let Some(position) = self.unconfirmed_position()
        {
            self.put_numbered(&position, channel, out);
        }
        self.put_numbered(event, channel, out);
    }

    fn put_numbered<S: InputSink>(&mut self, event: &InputEvent, channel: u8, out: &mut S) {
        let Some(repeat) = &mut self.repeat else {
            return;
        };
        event.encode_into(self.sunshine, &mut self.direct_scratch);
        repeat.message.clear();
        if repeat
            .sender
            .transition(channel, &self.direct_scratch, &mut repeat.message)
        {
            out.push_numbered(&repeat.message, channel);
        } else {
            // No input packet is that long; if one were, it would go unnumbered.
            out.push_event(event, self.sunshine, channel, Delivery::Reliable);
        }
    }

    /// The pointer position the host has not confirmed.
    pub(super) fn unconfirmed_position(&self) -> Option<InputEvent> {
        let repeat = self.repeat.as_ref()?;
        repeat
            .sender
            .unconfirmed(StreamKey::MousePos)
            .then(|| repeat.position.clone())
            .flatten()
    }

    /// An idle pad still carries outstanding input. A due refresh goes after those
    /// retries and must never replace a report the host has yet to confirm.
    pub(super) fn send_idle_pad(&mut self, event: &InputEvent, slot: usize, now: Instant) -> bool {
        let Some(repeat) = &mut self.repeat else {
            return false;
        };
        if now < repeat.next_idle[slot]
            || repeat.sender.unconfirmed(StreamKey::Controller(slot as u8))
        {
            return !repeat.sender.pending() || self.send_repeat(now);
        }
        repeat.next_idle[slot] = now + IDLE_REFRESH;
        self.send_state_with_repeat(event, false)
    }

    /// Sends a continuous event as the newest state, with everything unconfirmed. False when no
    /// datagram can go out; the event then belongs in the queue.
    pub(super) fn send_state(&mut self, event: &InputEvent) -> bool {
        self.send_state_with_repeat(event, !matches!(event, InputEvent::ControllerMotion { .. }))
    }

    fn send_state_with_repeat(&mut self, event: &InputEvent, lasting: bool) -> bool {
        let Some(repeat) = &mut self.repeat else {
            return false;
        };
        event.encode_into(self.sunshine, &mut self.direct_scratch);
        match *event {
            InputEvent::MouseMove { dx, dy } => {
                repeat.sender.motion(i32::from(dx), i32::from(dy));
            }
            _ => {
                if !repeat
                    .sender
                    .state(event.channel(), &self.direct_scratch, lasting)
                {
                    return false;
                }
                if matches!(event, InputEvent::MousePosition { .. }) {
                    repeat.position = Some(event.clone());
                }
            }
        }
        if self.send_repeat(Instant::now()) {
            if !lasting
                && let InputEvent::Controller { number, .. } = *event
                && self
                    .repeat
                    .as_ref()
                    .is_some_and(|r| !r.sender.wrote_refresh(number))
            {
                return true;
            }
            note_sent(self.frame_warp.as_deref(), event);
            return true;
        }
        if let Some(repeat) = &mut self.repeat {
            match *event {
                InputEvent::MouseMove { dx, dy } => {
                    repeat.sender.motion(-i32::from(dx), -i32::from(dy));
                }
                _ => repeat.sender.withdraw(&self.direct_scratch),
            }
        }
        false
    }

    /// Sends a datagram with everything unconfirmed.
    fn send_repeat(&mut self, now: Instant) -> bool {
        let (Some(direct), Some(repeat)) = (&self.direct_input, &mut self.repeat) else {
            return false;
        };
        repeat.last = Some(now);
        repeat.refused = true;
        let Some(seq) = direct.next_seq() else {
            return false;
        };
        if repeat.sender.write(seq, &mut repeat.body) {
            repeat.refused = !direct.send(seq, &repeat.body, FLAG_REPEAT);
        } else {
            repeat.refused = false;
        }
        !repeat.refused
    }

    /// Sends new events and due repeats; the control thread calls it after ENet has them.
    /// `messages_left` says that ENet sent all it had, so the new events are on their way.
    /// Returns when to call again.
    pub(crate) fn poll_repeat(&mut self, now: Instant, messages_left: bool) -> Option<Instant> {
        // Without the direct way ENet alone carries the events, and there is nothing to time.
        self.direct_input.as_ref()?;
        let repeat = self.repeat.as_mut()?;
        // A press right after another goes along with that one's copies.
        let follows = repeat.sender.copies_follow();
        let due = follows && repeat.due().is_none_or(|due| now >= due);
        let left = messages_left && repeat.sender.left_in_messages();
        if left && !due {
            // One that could not go out waits long; the new press tries again soon.
            if !follows || repeat.refused {
                repeat.last = Some(now);
                repeat.refused = false;
            }
        } else if due
            || repeat.sender.pending()
                && (repeat.sender.fresh() || repeat.due().is_none_or(|due| now >= due))
        {
            self.send_repeat(now);
        }
        let repeat = self.repeat.as_mut()?;
        repeat.armed = repeat.due();
        repeat.armed
    }

    /// The host applied the direct datagram `seq` and all before it.
    pub(crate) fn repeat_confirmed(&mut self, seq: u32) {
        if let Some(repeat) = &mut self.repeat {
            repeat.sender.confirmed(seq);
            repeat.rest();
        }
    }

    /// A controller left: its last stick position is not repeated.
    pub(super) fn repeat_forget(&mut self, slot: u8) {
        if let Some(repeat) = &mut self.repeat {
            repeat.sender.forget(channel::GAMEPAD_BASE + slot);
            repeat.rest();
        }
    }
}

#[cfg(test)]
mod tests;
