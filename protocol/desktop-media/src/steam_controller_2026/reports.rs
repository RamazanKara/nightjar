//! Steam Controller (2026) report draining, `InputQueue` flushing, and host-to-hardware
//! haptics (`0x5504`), settings (`0x5505`), IMU rate (`0x5501`), and release handling.

use std::time::{Duration, Instant};

use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::motion_type;
use nightjar_policy::sc26_hid::{self, FEATURE_REPORT_SIZE};
use rubylight_protocol::steam_controller::{
    STEAM_SETTINGS_LOAD_DEFAULTS, SteamHaptic, SteamSettings,
};

use crate::gamepad::pad::Guide;
use crate::gamepad_types::{
    CTYPE_UNKNOWN, MAX_PADS, Report, drops_motion_and_touchpad_for, effective_connect_as,
};

use super::controller::{Sc26Drained, Sc26PointerEvent, Sc26QueuedEvent};
use super::manager::{Sc26Driver, Sc26Manager};
use super::scan::SyncDrainOutcome;
use super::worker::{Output, RUMBLE_LIMIT, WorkerEvent, WorkerReport};
use super::{sc26_arrival_spec, sc26_joystick_id, synth_removed_event};

impl Sc26Manager {
    /// Drains non-blocking HID reports from all open SC26 controllers outside `InputQueue` locks.
    pub fn drain_reports(&mut self, motion: bool) -> Sc26Drained {
        self.drain_reports_inner(motion, true, Default::default(), Instant::now())
    }

    /// Drains non-blocking HID reports while controlling whether trackpad motion and pad clicks
    /// emit local menu pointer deltas (`emit_local_pointer == true` outside live stream input).
    pub fn drain_reports_with_local_pointer(
        &mut self,
        motion: bool,
        emit_local_pointer: bool,
    ) -> Sc26Drained {
        self.drain_for_stream(motion, emit_local_pointer, Default::default())
    }

    pub(crate) fn drain_for_stream(
        &mut self,
        motion: bool,
        emit_local_pointer: bool,
        wheel: crate::gamepad::WheelCapture,
    ) -> Sc26Drained {
        self.drain_reports_inner(motion, emit_local_pointer, wheel, Instant::now())
    }

    #[cfg(test)]
    pub(crate) fn drain_reports_at(&mut self, motion: bool, now: Instant) -> Sc26Drained {
        self.drain_reports_inner(motion, true, Default::default(), now)
    }

    fn drain_reports_inner(
        &mut self,
        motion: bool,
        emit_local_pointer: bool,
        wheel: crate::gamepad::WheelCapture,
        now: Instant,
    ) -> Sc26Drained {
        if let Sc26Driver::Async {
            worker,
            epoch,
            staged_events,
            pending_reports,
            ..
        } = &mut self.driver
        {
            if let Some(w) = worker.as_ref() {
                w.drain_events(*epoch, staged_events);
            }
            while let Some(front) = staged_events.front() {
                match front {
                    WorkerEvent::Linked { .. }
                    | WorkerEvent::Unlinked { .. }
                    | WorkerEvent::Input { .. }
                    | WorkerEvent::Battery { .. }
                    | WorkerEvent::Disconnected { .. } => {
                        match staged_events.pop_front().unwrap() {
                            WorkerEvent::Linked {
                                path,
                                attributes,
                                link_id,
                                ..
                            } => pending_reports.push_back(WorkerReport::Linked {
                                path,
                                attributes,
                                link_id,
                            }),
                            WorkerEvent::Unlinked { path, .. } => {
                                pending_reports.push_back(WorkerReport::Unlinked { path });
                            }
                            WorkerEvent::Input {
                                path, decoded, at, ..
                            } => {
                                pending_reports.push_back(WorkerReport::Input { path, decoded, at })
                            }
                            WorkerEvent::Battery { path, battery, .. } => {
                                pending_reports.push_back(WorkerReport::Battery { path, battery });
                            }
                            WorkerEvent::Disconnected { path, .. } => {
                                pending_reports.push_back(WorkerReport::Disconnected { path });
                            }
                            _ => unreachable!(),
                        }
                    }
                    _ => break,
                }
            }
            let mut reports = std::mem::take(pending_reports);
            let mut drained = Sc26Drained {
                wheel,
                ..Default::default()
            };
            for report in reports.drain(..) {
                match report {
                    WorkerReport::Linked {
                        path,
                        attributes,
                        link_id,
                    } => {
                        if let Some(pos) = self.controllers.iter().position(|c| c.info.path == path)
                        {
                            self.controllers[pos].link_id = link_id;
                            self.link_controller(pos, Some(attributes), &mut drained);
                        }
                    }
                    WorkerReport::Unlinked { path } => {
                        if let Some(pos) = self.controllers.iter().position(|c| c.info.path == path)
                        {
                            self.unlink_controller(pos, &mut drained);
                        }
                    }
                    WorkerReport::Input { path, decoded, at } => {
                        if let Some(pos) = self
                            .controllers
                            .iter()
                            .position(|c| c.info.path.as_str() == path.as_ref())
                        {
                            if !self.controllers[pos].linked {
                                self.link_controller(pos, None, &mut drained);
                            }
                            self.controllers[pos].apply_input_report(
                                decoded,
                                motion,
                                emit_local_pointer,
                                at,
                                &mut drained,
                            );
                        }
                    }
                    WorkerReport::Battery { path, battery } => {
                        if let Some(c) = self.controllers.iter_mut().find(|c| c.info.path == path) {
                            c.apply_battery_report(battery, &mut drained.events);
                        }
                    }
                    WorkerReport::Disconnected { path } => {
                        if let Some(pos) = self.controllers.iter().position(|c| c.info.path == path)
                        {
                            let mut gone = self.controllers.remove(pos);
                            gone.release_local_pointer(&mut drained.local_pointer);
                            if gone.linked && usize::from(gone.index) < MAX_PADS {
                                drained
                                    .local_events
                                    .push(synth_removed_event(sc26_joystick_id(gone.index)));
                            }
                            if gone.linked && !gone.refused && gone.announced {
                                gone.retire_input(&mut drained);
                            }
                        } else if drained.local_pointer.last() != Some(&Sc26PointerEvent::Cancel) {
                            // Controller was already removed during `scan_ex_async` (`Paused` or
                            // `Vanished`) or `arbitrate_hid`: still emit `Cancel` so any held
                            // overlay pointer button clears without clicking (`nightjar#418`).
                            drained.local_pointer.push(Sc26PointerEvent::Cancel);
                        }
                    }
                }
            }
            if !emit_local_pointer {
                for c in &mut self.controllers {
                    c.suspend_local_pointer_for_live(&mut drained.local_pointer);
                }
            }
            if let Sc26Driver::Async {
                pending_reports, ..
            } = &mut self.driver
            {
                *pending_reports = reports;
            }
            return drained;
        }

        let mut drained = Sc26Drained {
            wheel,
            ..Default::default()
        };
        let mut i = 0;
        while i < self.controllers.len() {
            match self.drain_sync_controller(i, motion, emit_local_pointer, now, &mut drained) {
                SyncDrainOutcome::Alive => i += 1,
                SyncDrainOutcome::Removed => {
                    let mut gone = self.controllers.remove(i);
                    gone.release_local_pointer(&mut drained.local_pointer);
                    if gone.linked && usize::from(gone.index) < MAX_PADS {
                        drained
                            .local_events
                            .push(synth_removed_event(sc26_joystick_id(gone.index)));
                    }
                    if gone.linked && !gone.refused && gone.announced {
                        gone.retire_input(&mut drained);
                    }
                }
            }
        }
        if !emit_local_pointer {
            for c in &mut self.controllers {
                c.suspend_local_pointer_for_live(&mut drained.local_pointer);
            }
        }
        drained
    }

    /// Enqueues previously drained SC26 HID events into `queue` with zero HID I/O.
    pub fn flush_drained(
        drained: Sc26Drained,
        active_mask: u16,
        motion: bool,
        queue: &mut InputQueue,
    ) -> Vec<u8> {
        Self::flush_drained_mode(drained, active_mask, motion, true, queue)
    }

    /// Enqueues cancelled touches unconditionally and gates live input/battery events on
    /// `send_live`, always returning unplugged slots so disconnect cleanup never strands pads.
    pub fn flush_drained_mode(
        drained: Sc26Drained,
        active_mask: u16,
        motion: bool,
        send_live: bool,
        queue: &mut InputQueue,
    ) -> Vec<u8> {
        Self::flush_drained_mode_with(
            drained,
            active_mask,
            motion,
            CTYPE_UNKNOWN,
            send_live,
            queue,
        )
    }

    /// Like [`Self::flush_drained_mode`], applying the stream's `forced_ctype` override to button,
    /// touchpad, and motion filtering.
    pub fn flush_drained_mode_with(
        drained: Sc26Drained,
        active_mask: u16,
        motion: bool,
        forced_ctype: u8,
        send_live: bool,
        queue: &mut InputQueue,
    ) -> Vec<u8> {
        Self::flush_combined(
            drained,
            active_mask,
            motion,
            forced_ctype,
            send_live,
            queue,
            |_, report| report,
        )
    }

    pub(crate) fn flush_combined(
        drained: Sc26Drained,
        active_mask: u16,
        motion: bool,
        forced_ctype: u8,
        send_live: bool,
        queue: &mut InputQueue,
        mut combine: impl FnMut(u8, Report) -> Report,
    ) -> Vec<u8> {
        for (slot, ev) in drained.cancelled_touches {
            let _ = queue.send_controller_touch(
                slot,
                ev.event,
                ev.touchpad,
                ev.pointer_id,
                0.0,
                0.0,
                0.0,
            );
        }
        if !send_live {
            return drained.removed_slots;
        }
        let has_identity = queue.controller_identity();
        for ev in drained.events {
            match ev {
                Sc26QueuedEvent::Input {
                    index,
                    connect_as,
                    slot,
                    decoded,
                    touches,
                    send_accel,
                    send_gyro,
                    ..
                } => {
                    let (kind, caps, allowed_buttons) =
                        sc26_arrival_spec(effective_connect_as(connect_as, forced_ctype), motion);
                    let drop_touch_motion = drops_motion_and_touchpad_for(kind);
                    let buttons = sc26_hid::filter_button_flags(
                        kind,
                        caps,
                        decoded.buttons
                            & (allowed_buttons | nightjar_core::input::packets::button::TOUCHPAD),
                        has_identity,
                    );
                    // Emit trackpad MOVE/UP before send_controller so simultaneous stick/button
                    // updates never emit a stale-coordinate HID report ~50 us before the new
                    // touch sample or release (nightjar#395). Keep DOWN after send_controller so
                    // initial controller state always precedes the first contact.
                    if !drop_touch_motion {
                        for touch in touches
                            .iter()
                            .flatten()
                            .filter(|t| t.event != sc26_hid::touch_event::DOWN)
                        {
                            let _ = queue.send_controller_touch(
                                slot,
                                touch.event,
                                touch.touchpad,
                                touch.pointer_id,
                                touch.x,
                                touch.y,
                                touch.pressure,
                            );
                        }
                    }
                    let report = combine(
                        index,
                        Report {
                            buttons,
                            lt: decoded.left_trigger,
                            rt: decoded.right_trigger,
                            ls: decoded.left_stick,
                            rs: decoded.right_stick,
                        },
                    );
                    let _ = queue.send_controller(
                        u16::from(slot),
                        active_mask,
                        report.buttons,
                        report.lt,
                        report.rt,
                        report.ls,
                        report.rs,
                    );
                    if !drop_touch_motion {
                        for touch in touches
                            .iter()
                            .flatten()
                            .filter(|t| t.event == sc26_hid::touch_event::DOWN)
                        {
                            let _ = queue.send_controller_touch(
                                slot,
                                touch.event,
                                touch.touchpad,
                                touch.pointer_id,
                                touch.x,
                                touch.y,
                                touch.pressure,
                            );
                        }
                        if send_accel {
                            let [ax, ay, az] = decoded.accel_ms2;
                            let _ =
                                queue.send_controller_motion(slot, motion_type::ACCEL, ax, ay, az);
                        }
                        if send_gyro {
                            let [gx, gy, gz] = decoded.gyro_dps;
                            let _ =
                                queue.send_controller_motion(slot, motion_type::GYRO, gx, gy, gz);
                        }
                    }
                }
                Sc26QueuedEvent::Battery {
                    slot,
                    state,
                    percentage,
                    ..
                } => {
                    let _ = queue.send_controller_battery(slot, state, percentage);
                }
            }
        }
        drained.removed_slots
    }

    /// Polls all connected SC26 controllers for HID input/battery reports. Returns any slots whose
    /// HID handle failed (unplugged) so the caller can notify the host.
    pub fn poll_all(
        &mut self,
        queue: Option<&mut InputQueue>,
        active_mask: u16,
        motion: bool,
    ) -> Vec<u8> {
        let drained = self.drain_reports(motion);
        match queue {
            Some(q) => Self::flush_drained_mode_with(
                drained,
                active_mask,
                motion,
                self.forced_ctype,
                true,
                q,
            ),
            None => drained.removed_slots,
        }
    }

    /// Routes host `0x5504` (`SteamHaptic`) directly to matching SC26 hardware via HID output report.
    pub fn handle_haptic(&mut self, haptic: &SteamHaptic) -> bool {
        let Some((buf, len)) = sc26_hid::encode_haptic_output_report(haptic) else {
            return false;
        };
        let mut delivered = false;
        let worker = match &self.driver {
            Sc26Driver::Async { worker, .. } => worker.as_ref(),
            Sc26Driver::Sync(_) => None,
        };
        for c in &mut self.controllers {
            if !c.linked || c.refused || u16::from(c.sent_as) != haptic.controller {
                continue;
            }
            if let Some(device) = c.device.as_deref_mut() {
                if device.write_output(&buf[..len]).is_ok() {
                    delivered = true;
                }
            } else if let Some(w) = worker {
                let mut data = [0u8; FEATURE_REPORT_SIZE];
                data[..len].copy_from_slice(&buf[..len]);
                w.send_output(c, Output::Write { data, len });
                delivered = true;
            }
        }
        delivered
    }

    /// Standard rumble for the controllers sent as `index`, or for every one when `None`. The
    /// worker keeps it going until zero, for [`RUMBLE_LIMIT`] at most, and leaves it out while the
    /// host sends `0x5504` haptics.
    pub fn rumble(&self, index: Option<u16>, low: u16, high: u16) {
        let Sc26Driver::Async {
            worker: Some(w), ..
        } = &self.driver
        else {
            return;
        };
        for c in &self.controllers {
            if c.linked && !c.refused && index.is_none_or(|index| u16::from(c.sent_as) == index) {
                w.send_output(
                    c,
                    Output::Rumble {
                        low,
                        high,
                        lasts: RUMBLE_LIMIT,
                    },
                );
            }
        }
    }

    /// One rumble of length `lasts`, for Controller Studio, on the first controller with this key
    /// ([`Self::pad_entries`]), or on the first of all when `None`. `false` when there is none.
    pub fn rumble_pulse(&self, key: Option<&str>, low: u16, high: u16, lasts: Duration) -> bool {
        let Sc26Driver::Async {
            worker: Some(w), ..
        } = &self.driver
        else {
            return false;
        };
        let Some(c) = self.controllers.iter().find(|c| {
            c.linked && usize::from(c.index) < MAX_PADS && key.is_none_or(|key| c.key() == key)
        }) else {
            return false;
        };
        w.send_output(c, Output::Rumble { low, high, lasts });
        true
    }

    /// Routes host `0x5505` (`SteamSettings`) directly to matching SC26 hardware via HID feature
    /// report. On every transport the registers the link owns are filtered out
    /// ([`sc26_hid::HOST_SETTINGS_RESERVED`]) and the link settings follow a
    /// `LOAD_DEFAULT_SETTINGS` (`0x8E`), so a host can neither bring the firmware's mouse and
    /// keyboard back nor stop the gyro.
    pub fn handle_settings(&mut self, settings: &SteamSettings) -> bool {
        if sc26_hid::encode_settings_feature_report(settings).is_none() {
            return false;
        }
        let filtered_report = sc26_hid::encode_filtered_settings_feature_report(settings);
        let reapply_link = settings.command == STEAM_SETTINGS_LOAD_DEFAULTS;
        let mut delivered = false;
        let worker = match &self.driver {
            Sc26Driver::Async { worker, .. } => worker.as_ref(),
            Sc26Driver::Sync(_) => None,
        };
        for c in &mut self.controllers {
            if !c.linked || c.refused || u16::from(c.sent_as) != settings.controller {
                continue;
            }
            let Some(report) = filtered_report else {
                // Every triple of the 0x87 was link-owned: absorbed without a hardware write.
                delivered = true;
                continue;
            };
            let imu_enabled = c.imu_enabled;
            if let Some(device) = c.device.as_deref_mut() {
                if device.send_feature_report(&report).is_ok() {
                    delivered = true;
                    if reapply_link {
                        let _ = device.send_feature_report(&sc26_hid::build_link_settings_request(
                            true,
                            imu_enabled,
                        ));
                    }
                }
            } else if let Some(w) = worker {
                w.send_output(
                    c,
                    Output::SendSettings {
                        report,
                        reapply_link,
                    },
                );
                delivered = true;
            }
        }
        delivered
    }

    /// Applies host motion rate updates (`0x5501`) and enables/disables hardware IMU streaming.
    pub fn set_motion(&mut self, index: u16, kind: u8, rate_hz: u16, motion_enabled: bool) {
        let worker = match &self.driver {
            Sc26Driver::Async { worker, .. } => worker.as_ref(),
            Sc26Driver::Sync(_) => None,
        };
        for c in &mut self.controllers {
            if !c.linked || u16::from(c.sent_as) != index {
                continue;
            }
            let connect_as = c.mapping.effective_connect_as(self.forced_ctype);
            let effective = if motion_enabled && !drops_motion_and_touchpad_for(connect_as) {
                rate_hz
            } else {
                0
            };
            match kind {
                motion_type::ACCEL => {
                    c.accel_rate_hz = effective;
                    c.last_accel_at = None;
                }
                motion_type::GYRO => {
                    c.gyro_rate_hz = effective;
                    c.last_gyro_at = None;
                }
                _ => continue,
            }
            let want_imu = c.accel_rate_hz != 0 || c.gyro_rate_hz != 0;
            if c.sync_imu(want_imu)
                && c.device.is_none()
                && let Some(w) = worker
            {
                w.send_output(c, Output::SetImu { enabled: want_imu });
            }
        }
    }

    /// Releases held buttons, cancels trackpad contacts and ends a turn of the gyro on stream pause
    /// or focus loss.
    /// `guide`: the buttons that open the Control Center when held, 0 where none does.
    pub fn release(&mut self, active_mask: u16, guide: u32, queue: &mut InputQueue) {
        for c in &mut self.controllers {
            c.let_go(active_mask, guide, queue);
        }
    }
}

impl super::Sc26Controller {
    /// Nothing is held any more, for the PC either.
    pub(super) fn let_go(&mut self, active_mask: u16, guide: u32, queue: &mut InputQueue) {
        self.chord.sent = Report::default();
        self.chord.radial_tap = None;
        self.chord.raw_buttons = 0;
        self.chord.back_waiting = false;
        // Its next report still says that Guide is held, as after it closed the Control Center: the PC
        // gets it again once it was let go.
        let guide = self.prev_local_buttons & guide;
        self.chord.guide = if guide == 0 {
            Guide::Up
        } else {
            self.chord.guide_bit = guide;
            Guide::Opened
        };
        // From the buttons really held: a fired combo's stay hidden after the menu too.
        self.chord.pause_shortcuts();
        self.chord.prev_live_buttons = self.prev_local_buttons;
        if self.linked && !self.refused && self.announced {
            self.cancel_contacts(queue);
            let slot = self.sent_as;
            let _ = queue.send_controller(slot.into(), active_mask, 0, 0, 0, (0, 0), (0, 0));
            if self.gyro_rate_hz != 0 {
                let _ = queue.send_controller_motion(slot, motion_type::GYRO, 0.0, 0.0, 0.0);
            }
        }
    }
}
