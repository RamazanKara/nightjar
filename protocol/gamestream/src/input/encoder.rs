//! Moonlight input encoding into either a reusable flat batch or individual packets.
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors).
//! Separated from scheduling on 2027-01-01 for [Rubylight](https://github.com/RamazanKara/Rubylight).

use super::packets::InputWire;
use std::time::Instant;

use super::repeat::Repeat;
use crate::control::negotiation::HostCapabilities;
use crate::control::wire::{Delivery, ptype};
use crate::input::event::{InputEvent, MAX_CONTROLLERS, button};
use crate::input::queue::{InputEncoder, InputTransport, Queue, note_sent};
use rubylight_protocol::direct_input::FLAG_ADDITIVE;
use rubylight_protocol::input_repeat::trigger_pulled;

/// The shared scheduler bound to GameStream's packet encoder.
#[repr(transparent)]
pub struct InputQueue(Queue<Moonlight>);

impl std::ops::Deref for InputQueue {
    type Target = Queue<Moonlight>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for InputQueue {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

pub struct Moonlight {
    pub(super) sunshine: bool,
    /// Counts relative mouse motion and controller packets as they leave, for Frame Warp.
    pub(super) frame_warp: Option<std::sync::Arc<crate::frame_warp::FrameWarp>>,
    /// Optional direct-UDP sender (`a=x-rl-direct-input:1`) for continuous input fast path.
    pub(super) direct_input:
        Option<std::sync::Arc<crate::control::driver::direct_input::DirectInputSender>>,
    /// Reusable buffer for encoding direct-UDP input payloads without heap allocation.
    pub(super) direct_scratch: Vec<u8>,
    /// Numbers discrete events and repeats what is unconfirmed, for a host that takes it.
    pub(super) repeat: Option<Box<Repeat>>,
}

/// The controller slots GFE's GameStream takes: its gamepad numbers fold past the fourth, and
/// its mask has four bits.
const GFE_CONTROLLERS: u8 = 4;

/// An encoded input packet for [`crate::control::ControlSession::send_input`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputPacket {
    pub data: Vec<u8>,
    pub channel: u8,
    pub delivery: Delivery,
    /// `data` is the event with its number (`ptype::INPUT_REPEAT`), not the event alone.
    pub numbered: bool,
}

/// Reusable flat buffer of encoded input packets so the control driver encodes and seals input
/// without allocating a `Vec<u8>` per event.
#[derive(Default)]
pub(crate) struct InputBatch {
    bytes: Vec<u8>,
    spans: Vec<(std::ops::Range<usize>, u16, u8, Delivery)>,
}

impl InputBatch {
    pub(crate) fn clear(&mut self) {
        self.bytes.clear();
        self.spans.clear();
    }

    /// Calls `f` with each packet's message type, payload, channel and delivery.
    pub(crate) fn for_each(&self, mut f: impl FnMut(u16, &[u8], u8, Delivery)) {
        for &(ref range, message_type, channel, delivery) in &self.spans {
            f(message_type, &self.bytes[range.clone()], channel, delivery);
        }
    }
}

pub(super) trait InputSink {
    fn push_event(&mut self, event: &InputEvent, sunshine: bool, channel: u8, delivery: Delivery);
    /// A reliable event as its `ptype::INPUT_REPEAT` payload.
    fn push_numbered(&mut self, payload: &[u8], channel: u8);
}

impl InputSink for Vec<InputPacket> {
    fn push_event(&mut self, event: &InputEvent, sunshine: bool, channel: u8, delivery: Delivery) {
        self.push(InputPacket {
            data: event.encode(sunshine),
            channel,
            delivery,
            numbered: false,
        });
    }

    fn push_numbered(&mut self, payload: &[u8], channel: u8) {
        self.push(InputPacket {
            data: payload.to_vec(),
            channel,
            delivery: Delivery::Reliable,
            numbered: true,
        });
    }
}

impl InputSink for InputBatch {
    fn push_event(&mut self, event: &InputEvent, sunshine: bool, channel: u8, delivery: Delivery) {
        let start = self.bytes.len();
        event.append_encoded(sunshine, &mut self.bytes);
        let end = self.bytes.len();
        self.spans
            .push((start..end, ptype::INPUT_DATA, channel, delivery));
    }

    fn push_numbered(&mut self, payload: &[u8], channel: u8) {
        let start = self.bytes.len();
        self.bytes.extend_from_slice(payload);
        let end = self.bytes.len();
        self.spans
            .push((start..end, ptype::INPUT_REPEAT, channel, Delivery::Reliable));
    }
}

impl InputEncoder<Moonlight> for Vec<InputPacket> {
    fn encode(&mut self, transport: &mut Moonlight, event: &InputEvent, delivery: Delivery) {
        transport.put(event, event.channel(), delivery, self);
    }
}

impl InputEncoder<Moonlight> for InputBatch {
    fn encode(&mut self, transport: &mut Moonlight, event: &InputEvent, delivery: Delivery) {
        transport.put(event, event.channel(), delivery, self);
    }
}

impl InputQueue {
    pub fn new(caps: &HostCapabilities) -> Self {
        let transport = Moonlight {
            sunshine: caps.is_sunshine(),
            frame_warp: None,
            direct_input: None,
            direct_scratch: Vec::with_capacity(64),
            repeat: caps.repeats_input().then(|| Box::new(Repeat::new())),
        };
        let mut queue = Queue::with_transport(
            transport,
            caps.feature_flags,
            caps.is_sunshine(),
            !caps.is_sunshine(),
        );
        let _ = queue.offer_event(InputEvent::EnableHaptics);
        Self(queue)
    }

    /// Attaches or clears the direct-UDP continuous input sender.
    pub(crate) fn set_direct_input(
        &mut self,
        sender: Option<std::sync::Arc<crate::control::driver::direct_input::DirectInputSender>>,
    ) {
        self.transport.direct_input = sender;
    }

    /// Counts what leaves from now on for Frame Warp (`crate::frame_warp`).
    pub fn set_frame_warp(
        &mut self,
        frame_warp: Option<std::sync::Arc<crate::frame_warp::FrameWarp>>,
    ) {
        self.transport.frame_warp = frame_warp;
    }

    /// Takes what is ready to send into `out`. `contact_lost` is the driver's view that the
    /// host has been silent through a network grace period. Returns when to call again for
    /// input waiting on a batching interval or the text settle time.
    pub fn poll(
        &mut self,
        now: Instant,
        contact_lost: bool,
        out: &mut Vec<InputPacket>,
    ) -> Option<Instant> {
        self.poll_into(now, contact_lost, false, false, out).0
    }

    /// Takes everything without waiting for batching intervals, as the C drains its queue
    /// when input stops.
    pub fn drain(&mut self, now: Instant, contact_lost: bool, out: &mut Vec<InputPacket>) {
        self.poll_into(now, contact_lost, true, false, out);
    }

    /// Polls into `out` while optionally holding ENet-reliable entries back when ENet's reliable
    /// congestion window is full, without stalling Direct-UDP or unreliable/unsequenced entries.
    /// Returns `(next_wake, waited_for_window)`.
    pub(crate) fn poll_batch_with_window(
        &mut self,
        now: Instant,
        contact_lost: bool,
        hold_reliable: bool,
        out: &mut InputBatch,
    ) -> (Option<Instant>, bool) {
        self.poll_into(now, contact_lost, false, hold_reliable, out)
    }

    /// Allocation-free drain into a reusable flat [`InputBatch`], for the control driver teardown.
    pub(crate) fn drain_batch(&mut self, now: Instant, contact_lost: bool, out: &mut InputBatch) {
        self.poll_into(now, contact_lost, true, false, out);
    }

    pub(crate) fn poll_repeat(&mut self, now: Instant, messages_left: bool) -> Option<Instant> {
        self.transport.poll_repeat(now, messages_left)
    }

    pub(crate) fn repeat_confirmed(&mut self, seq: u32) {
        self.transport.repeat_confirmed(seq);
    }
}

impl InputTransport for Moonlight {
    fn has_direct(&self) -> bool {
        self.direct_input.is_some()
    }
    fn direct_ready(&self) -> bool {
        self.direct_input
            .as_ref()
            .is_some_and(|direct| direct.ready())
    }
    fn repeats(&self) -> bool {
        self.repeat.is_some()
    }
    /// Those bits for the triggers' values now, after `before`.
    fn trigger_bits(&self, before: u8, left: u8, right: u8) -> u8 {
        let bit = |value, bit: u8| {
            if trigger_pulled(value, before & bit != 0) {
                bit
            } else {
                0
            }
        };
        bit(left, 0x10) | bit(right, 0x20)
    }

    fn pending(&self) -> bool {
        self.repeat_pending()
    }
    fn needs_wake(&self) -> bool {
        self.repeat_needs_wake()
    }
    fn carries_events(&self) -> bool {
        self.repeat_carries_events()
    }
    fn unconfirmed_position(&self) -> Option<InputEvent> {
        self.unconfirmed_position()
    }
    fn forget(&mut self, slot: u8) {
        self.repeat_forget(slot);
    }
    fn neutral(&mut self, slot: usize) {
        if let Some(repeat) = &mut self.repeat {
            repeat.next_idle[slot] = Instant::now() + super::repeat::IDLE_REFRESH;
        }
    }
    fn idle_pad(&mut self, event: &InputEvent, slot: usize, now: Instant) -> bool {
        self.send_idle_pad(event, slot, now)
    }

    fn max_controllers(&self) -> u8 {
        if self.sunshine {
            MAX_CONTROLLERS
        } else {
            GFE_CONTROLLERS
        }
    }

    fn controller(&self, number: u16, active_mask: &mut u16, buttons: &mut u32) -> u16 {
        if self.sunshine {
            number % u16::from(MAX_CONTROLLERS)
        } else {
            // GFE takes four controllers and no extended buttons; MISC stands in for Guide.
            *active_mask &= (1 << GFE_CONTROLLERS) - 1;
            if *buttons & button::MISC != 0 {
                *buttons |= button::SPECIAL;
            }
            number % u16::from(GFE_CONTROLLERS)
        }
    }

    fn keyboard(&self, key_code: u16, modifiers: &mut u8, flags: &mut u8) {
        use crate::input::event::modifier::*;
        if !self.sunshine {
            match key_code & 0xFF {
                // GFE drops events carrying META, but the Windows key itself works without it.
                0x5B | 0x5C => *modifiers &= !META,
                0xA0 => *modifiers |= SHIFT,
                0xA1 => *modifiers &= !SHIFT,
                0xA2 => *modifiers |= CTRL,
                0xA3 => *modifiers &= !CTRL,
                0xA4 => *modifiers |= ALT,
                0xA5 => *modifiers &= !ALT,
                _ => {}
            }
            *modifiers &= !EXTENDED;
            *flags = 0;
        }
    }

    fn try_direct(&mut self, event: &InputEvent, mouse_pending: bool) -> bool {
        if self.repeat.is_some() {
            return self.send_state(event);
        }
        if mouse_pending && event.group() == crate::input::event::Group::Mouse {
            return false;
        }
        let Some(direct) = &self.direct_input else {
            return false;
        };
        event.encode_into(self.sunshine, &mut self.direct_scratch);
        let flags = if matches!(event, InputEvent::MouseMove { .. }) {
            FLAG_ADDITIVE
        } else {
            0
        };
        if direct.try_send(&self.direct_scratch, flags) {
            note_sent(self.frame_warp.as_deref(), event);
            true
        } else {
            false
        }
    }
}
