//! Input queue polling, motion batching, pen move collapsing and packet emission.

use std::time::Instant;

use rubylight_protocol::direct_input::FLAG_ADDITIVE;

use super::{
    entry_channel, entry_kind, is_controller_setup_for, is_controller_touch_barrier_for,
    is_mouse_entry, Entry, InputBatch, InputKind, InputPacket, InputQueue, InputSink, Pending,
    TEXT_SETTLE,
};
use crate::control::wire::Delivery;
use crate::input::packets::{motion_type, touch_event, InputEvent};

impl InputQueue {
    /// Takes what is ready to send into `out`. `contact_lost` is the driver's view that the
    /// host has been silent through a network grace period. Returns when to call again for
    /// input waiting on a batching interval or the text settle time.
    pub fn poll(
        &mut self,
        now: Instant,
        contact_lost: bool,
        out: &mut Vec<InputPacket>,
    ) -> Option<Instant> {
        self.poll_inner(now, contact_lost, false, false, out).0
    }

    /// Takes everything without waiting for batching intervals, as the C drains its queue
    /// when input stops.
    pub fn drain(&mut self, now: Instant, contact_lost: bool, out: &mut Vec<InputPacket>) {
        self.poll_inner(now, contact_lost, true, false, out);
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
        self.poll_inner(now, contact_lost, false, hold_reliable, out)
    }

    /// Allocation-free drain into a reusable flat [`InputBatch`], for the control driver teardown.
    pub(crate) fn drain_batch(&mut self, now: Instant, contact_lost: bool, out: &mut InputBatch) {
        self.poll_inner(now, contact_lost, true, false, out);
    }

    fn poll_inner<S: InputSink>(
        &mut self,
        now: Instant,
        contact_lost: bool,
        force: bool,
        hold_reliable: bool,
        out: &mut S,
    ) -> (Option<Instant>, bool) {
        self.mouse_timer_armed = false;
        let hold_reliable =
            hold_reliable && !force && !contact_lost && !self.repeat_carries_events();
        let mut waited_for_window = false;
        if self.holding && !contact_lost {
            if hold_reliable {
                self.watch.waited_for_window(now);
                return (None, true);
            }
            self.release_held(out);
            self.text_ready_at = None;
        }
        let motion_interval = self.motion_interval();
        let relative_interval = self.relative_motion_interval();
        let mut wake: Option<Instant> = None;
        let mut index = 0;
        while index < self.entries.len() {
            if !force {
                let entry = &self.entries[index];
                if matches!(entry, Entry::Text(_)) && !contact_lost {
                    if hold_reliable {
                        waited_for_window = true;
                        index += 1;
                        continue;
                    }
                    // A late wake still satisfies this deadline. Keep it satisfied for later
                    // text until another key or a change of focus can affect the destination.
                    let at = *self.text_ready_at.get_or_insert(now + TEXT_SETTLE);
                    if now < at {
                        wake = Some(wake.map_or(at, |w| w.min(at)));
                        index += 1;
                        continue;
                    }
                }
                // Keep text-before-keyboard/click ordering and never jump a later event past a
                // waiting key (e.g. a modifier before a click) or a mouse button past waiting text
                // (so a click cannot overtake text during `TEXT_SETTLE` and unfocus the field).
                // When `hold_reliable` is active, all reliable entries already remain in `entries`
                // in order while non-conflicting unreliable / Direct-UDP entries continue draining.
                if !hold_reliable && index > 0 {
                    let is_keyboard = matches!(
                        entry,
                        Entry::Event(Pending {
                            event: InputEvent::Keyboard { .. },
                            ..
                        })
                    );
                    let is_mouse_button_after_text = matches!(
                        entry,
                        Entry::Event(Pending {
                            event: InputEvent::MouseButton { .. },
                            ..
                        }) | Entry::MoveAndClick(..)
                    ) && self
                        .entries
                        .iter()
                        .take(index)
                        .any(|e| matches!(e, Entry::Text(_)));
                    if is_keyboard || is_mouse_button_after_text {
                        break;
                    }
                }
                if hold_reliable {
                    match entry {
                        Entry::Controller { .. } => {
                            waited_for_window = true;
                            index += 1;
                            continue;
                        }
                        Entry::Event(pending) if pending.delivery == Delivery::Reliable => {
                            waited_for_window = true;
                            index += 1;
                            continue;
                        }
                        Entry::Motion { number, kind } => {
                            let sensor = &self.sensors[usize::from(*number)][usize::from(*kind - 1)];
                            let is_gyro_park = *kind == motion_type::GYRO
                                && sensor.xyz == [0.0, 0.0, 0.0];
                            if is_gyro_park {
                                waited_for_window = true;
                                index += 1;
                                continue;
                            }
                        }
                        Entry::MoveAndClick(..) => {
                            waited_for_window = true;
                            index += 1;
                            continue;
                        }
                        Entry::RelativeMouse(_) => {
                            let use_direct = !self.holding && self.direct_input.is_some();
                            if !use_direct
                                || self.entries.iter().take(index).any(is_mouse_entry)
                            {
                                waited_for_window = true;
                                index += 1;
                                continue;
                            }
                        }
                        Entry::AbsoluteMouse(_) => {
                            let use_direct = !self.holding && self.direct_input.is_some();
                            let blocked_before =
                                self.entries.iter().take(index).any(is_mouse_entry);
                            let blocked_after =
                                self.entries.iter().skip(index + 1).any(is_mouse_entry);
                            if !use_direct || blocked_before || blocked_after {
                                waited_for_window = true;
                                index += 1;
                                continue;
                            }
                        }
                        _ => {}
                    }
                }
                let blocked_before = match &self.entries[index] {
                    Entry::Event(pending) if pending.delivery != Delivery::Reliable => {
                        match pending.event {
                            InputEvent::ControllerTouch { number, .. } => self
                                .entries
                                .iter()
                                .take(index)
                                .any(|e| is_controller_touch_barrier_for(e, number)),
                            _ => self
                                .entries
                                .iter()
                                .take(index)
                                .any(|e| entry_channel(e) == pending.channel),
                        }
                    }
                    Entry::Motion { number, .. } => self
                        .entries
                        .iter()
                        .take(index)
                        .any(|e| is_controller_setup_for(e, *number)),
                    _ => false,
                };
                if blocked_before {
                    index += 1;
                    continue;
                }
                let entry = &self.entries[index];
                let wait_until = match entry {
                    Entry::RelativeMouse(_)
                        if !self.entries.iter().skip(index + 1).any(is_mouse_entry) =>
                    {
                        self.last_mouse.map(|t| t + relative_interval)
                    }
                    Entry::AbsoluteMouse(_)
                        if !self.entries.iter().skip(index + 1).any(is_mouse_entry) =>
                    {
                        self.last_mouse.map(|t| t + motion_interval)
                    }
                    Entry::Event(Pending {
                        event: InputEvent::Pen { event, tool, buttons, .. },
                        ..
                    }) if touch_event::is_batchable(*event)
                        && !self.has_non_collapsible_pen_after(index, *event, *tool, *buttons) =>
                    {
                        self.last_pen.map(|t| t + motion_interval)
                    }
                    _ => None,
                };
                if let Some(at) = wait_until
                    && now < at
                {
                    if matches!(entry, Entry::RelativeMouse(_) | Entry::AbsoluteMouse(_)) {
                        self.mouse_timer_armed = true;
                    }
                    wake = Some(wake.map_or(at, |w| w.min(at)));
                    if hold_reliable {
                        index += 1;
                        continue;
                    }
                    break;
                }
            }
            let (entry, since) = self.entries.remove(index).expect("entry at index exists");
            let made = entry_kind(&entry);
            match entry {
                Entry::Event(mut pending) => {
                    if let InputEvent::Pen { event, tool, buttons, .. } = pending.event
                        && touch_event::is_batchable(event)
                    {
                        pending = self.collapse_pen(index, pending, event, tool, buttons);
                        self.last_pen = Some(now);
                    }
                    // A pointer event bypassing earlier waiting text cannot restart its timer.
                    if index == 0
                        && pending.delivery == Delivery::Reliable
                        && matches!(
                            pending.event,
                            InputEvent::Keyboard { .. }
                                | InputEvent::MouseButton { .. }
                                | InputEvent::Touch { .. }
                                | InputEvent::Pen { .. }
                                | InputEvent::Touchpad { .. }
                                | InputEvent::TouchpadFrame { .. }
                        )
                    {
                        self.text_ready_at = None;
                    }
                    self.emit(pending, made, contact_lost, out);
                }
                Entry::Controller { id, state, .. } => {
                    if let InputEvent::Controller { number, .. } = state.event {
                        let slot = &mut self.controller_batch[usize::from(number)];
                        if *slot == Some(id) {
                            *slot = None;
                        }
                    }
                    self.emit(state, made, contact_lost, out);
                }
                Entry::MoveAndClick((mut x, mut y), _, _)
                | Entry::RelativeMouse((mut x, mut y)) => {
                    if let Entry::MoveAndClick(_, button, down) = entry {
                        let click = Pending::new(InputEvent::MouseButton { button, down });
                        self.entries.insert(index, Entry::Event(click), since);
                    }
                    let split = |remaining: i32| {
                        remaining.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
                    };
                    let use_direct = !contact_lost && !self.holding && self.direct_input.is_some();
                    while (x, y) != (0, 0) {
                        let (dx, dy) = (split(x), split(y));
                        let event = InputEvent::MouseMove { dx, dy };
                        if !(use_direct && self.try_send_direct(&event, FLAG_ADDITIVE)) {
                            if hold_reliable {
                                break;
                            }
                            self.emit(Pending::new(event), made, contact_lost, out);
                        }
                        x -= i32::from(dx);
                        y -= i32::from(dy);
                    }
                    if (x, y) != (0, 0) {
                        self.entries
                            .insert(index, Entry::RelativeMouse((x, y)), since);
                        waited_for_window = true;
                        index += 1;
                        continue;
                    }
                    self.last_mouse = Some(now);
                }
                Entry::AbsoluteMouse((x, y, width, height)) => {
                    // GFE's scaling cannot reach the far edge without the reference size less one.
                    let event = InputEvent::MousePosition {
                        x,
                        y,
                        width: width.wrapping_sub(1),
                        height: height.wrapping_sub(1),
                    };
                    let use_direct = !contact_lost && !self.holding && self.direct_input.is_some();
                    let has_later_mouse = self.entries.iter().skip(index).any(is_mouse_entry);
                    if use_direct && !has_later_mouse {
                        // Keep continuous coalesced absolute motion on Direct UDP so it stays on
                        // one ordered channel instead of interleaving ENet and Direct UDP.
                        if self.try_send_direct(&event, 0) {
                            self.last_mouse = Some(now);
                        } else if hold_reliable {
                            self.entries.insert(index, entry, since);
                            waited_for_window = true;
                            index += 1;
                            continue;
                        } else {
                            self.last_mouse = Some(now);
                            self.emit(Pending::new(event), made, contact_lost, out);
                        }
                    } else {
                        // Ordered before another queued mouse event (e.g. a click): send reliably
                        // on ENet and also advance the Direct-UDP MousePos watermark so any delayed
                        // earlier direct move cannot snap the cursor back.
                        // A numbered position needs no such mark.
                        if use_direct && self.repeat.is_none() {
                            let _ = self.try_send_direct(&event, 0);
                        }
                        self.last_mouse = Some(now);
                        self.emit(Pending::new(event), made, contact_lost, out);
                    }
                }
                Entry::Motion { number, kind } => {
                    let sensor = &mut self.sensors[usize::from(number)][usize::from(kind - 1)];
                    sensor.dirty = false;
                    let [x, y, z] = sensor.xyz;
                    // A zero gyro reading lets a client park the gyro; it must not be lost.
                    let delivery = if kind == motion_type::GYRO && x == 0.0 && y == 0.0 && z == 0.0
                    {
                        Delivery::Reliable
                    } else {
                        Delivery::Unreliable
                    };
                    let event = InputEvent::ControllerMotion {
                        number,
                        motion_type: kind,
                        x,
                        y,
                        z,
                    };
                    self.emit(
                        Pending {
                            channel: event.channel(),
                            delivery,
                            event,
                        },
                        made,
                        contact_lost,
                        out,
                    );
                }
                Entry::Text(text) => {
                    if contact_lost {
                        // Text typed while the host is silent would arrive late.
                        self.note_held(made);
                        continue;
                    }
                    for code_point in code_points(&text) {
                        self.emit(
                            Pending::new(InputEvent::Text(code_point.to_vec())),
                            made,
                            contact_lost,
                            out,
                        );
                    }
                }
            }
            if !contact_lost {
                self.watch.left(made, since, now);
            }
        }
        if waited_for_window {
            self.watch.waited_for_window(now);
        }
        self.mouse_in_batch = false;
        (wake, waited_for_window)
    }

    fn has_non_collapsible_pen_after(
        &self,
        index: usize,
        event: u8,
        tool: u8,
        buttons: u8,
    ) -> bool {
        self.entries.iter().skip(index + 1).any(|next| {
            !matches!(
                next,
                Entry::Event(Pending {
                    event: InputEvent::Pen {
                        event: next_event,
                        tool: next_tool,
                        buttons: next_buttons,
                        ..
                    },
                    ..
                }) if *next_event == event && *next_tool == tool && *next_buttons == buttons
            )
        })
    }

    /// Replaces a pen move or hover with the newest one queued right behind it with the same
    /// event, tool and buttons (moonlight-common-c 1f82657, GPL-3.0).
    fn collapse_pen(
        &mut self,
        index: usize,
        mut pending: Pending,
        event: u8,
        tool: u8,
        buttons: u8,
    ) -> Pending {
        while let Some(Entry::Event(Pending {
            event:
                InputEvent::Pen {
                    event: next_event,
                    tool: next_tool,
                    buttons: next_buttons,
                    ..
                },
            ..
        })) = self.entries.get(index)
        {
            if *next_event != event || *next_tool != tool || *next_buttons != buttons {
                break;
            }
            let Some((Entry::Event(next), _)) = self.entries.remove(index) else {
                unreachable!("entry at index was a pen event");
            };
            // A button change travels reliably; the newer move that carries the same
            // buttons takes that over with its place.
            let reliable = matches!(pending.delivery, Delivery::Reliable);
            pending = next;
            if reliable {
                pending.delivery = Delivery::Reliable;
            }
        }
        pending
    }

    fn emit<S: InputSink>(
        &mut self,
        pending: Pending,
        kind: Option<InputKind>,
        contact_lost: bool,
        out: &mut S,
    ) {
        if contact_lost {
            self.hold(pending, kind);
            return;
        }
        self.put(&pending.event, pending.channel, pending.delivery, out);
    }
}

/// Counts a packet that goes on the wire for Frame Warp: relative mouse motion and controller
/// state, exactly as sent.
pub(super) fn note_sent(frame_warp: Option<&crate::frame_warp::FrameWarp>, event: &InputEvent) {
    let Some(frame_warp) = frame_warp else { return };
    match *event {
        InputEvent::MouseMove { dx, dy } => frame_warp.note_mouse(dx, dy),
        InputEvent::Controller {
            number,
            right_stick,
            ..
        } => frame_warp.note_controller(number, right_stick),
        InputEvent::ControllerMotion {
            number,
            motion_type,
            x,
            y,
            z,
        } => frame_warp.note_motion(number, motion_type, [x, y, z]),
        _ => {}
    }
}

/// Splits UTF-8 into code points by their lead bytes, stopping at an invalid one as the C
/// does.
pub(super) fn code_points(text: &[u8]) -> Vec<&[u8]> {
    let mut points = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let lead = text[i];
        let len = match lead {
            b if b & 0x80 == 0 => 1,
            b if b & 0xE0 == 0xC0 => 2,
            b if b & 0xF0 == 0xE0 => 3,
            b if b & 0xF8 == 0xF0 => 4,
            _ => break,
        };
        points.push(&text[i..(i + len).min(text.len())]);
        i += len;
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::negotiation::HostCapabilities;
    use crate::input::packets::mouse_button;

    #[test]
    fn mouse_button_waits_behind_settling_text() {
        let caps = HostCapabilities {
            app_version: [7, 1, 431, -1],
            ..Default::default()
        };
        let mut queue = InputQueue::new(&caps);
        let t0 = Instant::now();
        let mut out = Vec::new();
        queue.drain(t0, false, &mut out);
        out.clear();

        // Queue text followed immediately by a left click.
        queue.send_text("hi").unwrap();
        queue.send_mouse_button(mouse_button::LEFT, true).unwrap();

        // During TEXT_SETTLE, the click must NOT overtake the text.
        let wake = queue.poll(t0, false, &mut out);
        assert!(out.is_empty(), "click must wait behind settling text");
        assert_eq!(wake, Some(t0 + TEXT_SETTLE));

        // Once TEXT_SETTLE elapses, text emits strictly before the mouse click.
        queue.poll(t0 + TEXT_SETTLE, false, &mut out);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].data, InputEvent::Text(b"h".to_vec()).encode(true));
        assert_eq!(out[1].data, InputEvent::Text(b"i".to_vec()).encode(true));
        assert_eq!(
            out[2].data,
            InputEvent::MouseButton {
                button: mouse_button::LEFT,
                down: true,
            }
            .encode(true)
        );
    }
}
