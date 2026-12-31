//! Synchronous and worker-backed Steam Controller (2026) hotplug discovery and scanning.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use nightjar_policy::sc26_hid::{
    self, AttributesBuilder, BATTERY_REPORT_ID, BATTERY_REPORT_SIZE, FEATURE_REPORT_SIZE,
    InputReport, TrackpadTracker, WirelessEvent,
};

use crate::gamepad_types::MAX_PADS;
use crate::usb_arbitration::{self, PadIdentity, Registry};

use super::controller::Sc26Drained;
use super::controller::StateSilence;
use super::hid::{HidBackend, linux_hidraw_permission_notice, select_sc26_interfaces};
use super::manager::{Sc26Driver, Sc26Manager};
use super::mapping::init_and_probe;
use super::worker::{Sc26Worker, WorkerCmd, WorkerEvent, WorkerReport};
use super::{
    BLE_KEEPALIVE_INTERVAL, MAX_REPORTS_PER_TICK, RESCAN_INTERVAL, Sc26ChordState, Sc26Controller,
    UNASSIGNED_SLOT, macos_input_monitoring_notice,
};

pub(super) enum SyncDrainOutcome {
    Alive,
    Removed,
}

impl Sc26Manager {
    pub(super) fn drain_sync_controller(
        &mut self,
        idx: usize,
        motion: bool,
        emit_local_pointer: bool,
        now: Instant,
        drained: &mut Sc26Drained,
    ) -> SyncDrainOutcome {
        let (is_ble, is_puck, linked) = {
            let c = &self.controllers[idx];
            (c.is_ble(), c.is_puck(), c.linked)
        };
        if linked
            && now.saturating_duration_since(self.controllers[idx].last_keepalive_at)
                >= BLE_KEEPALIVE_INTERVAL
        {
            self.controllers[idx].last_keepalive_at = now;
            let imu_enabled = self.controllers[idx].imu_enabled;
            if let Some(device) = self.controllers[idx].device.as_deref_mut() {
                if is_ble {
                    let _ = device
                        .send_feature_report(&sc26_hid::build_clear_digital_mappings_request());
                    let _ = device.send_feature_report(&sc26_hid::build_link_settings_request(
                        true,
                        imu_enabled,
                    ));
                } else {
                    let _ = device
                        .send_feature_report(&sc26_hid::build_link_keepalive_request(imu_enabled));
                }
            }
        }
        let mut buf = [0u8; FEATURE_REPORT_SIZE];
        let mut got_state = false;
        let mut continuous_link = linked;
        for _ in 0..MAX_REPORTS_PER_TICK {
            let len = {
                let Some(device) = self.controllers[idx].device.as_deref_mut() else {
                    return SyncDrainOutcome::Alive;
                };
                match device.read_timeout(&mut buf, 0) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(_) => return SyncDrainOutcome::Removed,
                }
            };
            let report = &buf[..len];
            match sc26_hid::decode_wireless_event(report) {
                Some(WirelessEvent::Disconnected) => {
                    if is_puck {
                        continuous_link = false;
                        self.unlink_controller(idx, drained);
                        continue;
                    }
                    return SyncDrainOutcome::Removed;
                }
                Some(WirelessEvent::Connected) => {
                    if is_puck && !self.controllers[idx].linked {
                        let attrs = self.controllers[idx].probe_for_link();
                        self.link_controller(idx, attrs, drained);
                    }
                    continue;
                }
                None => {}
            }
            if let Some(decoded) = sc26_hid::decode_input_report(report, is_puck) {
                got_state = true;
                // The first state report is what says a controller is there, over every
                // connection: a puck's handle is open without one, and so is a sleeping
                // Bluetooth controller's.
                if !self.controllers[idx].linked {
                    let attrs = self.controllers[idx].probe_for_link();
                    self.link_controller(idx, attrs, drained);
                }
                self.controllers[idx].apply_input_report(
                    decoded,
                    motion,
                    emit_local_pointer,
                    now,
                    drained,
                );
            } else if self.controllers[idx].linked
                && len >= BATTERY_REPORT_SIZE
                && report[0] == BATTERY_REPORT_ID
                && let Some(battery) = sc26_hid::decode_battery_report(report)
            {
                self.controllers[idx].apply_battery_report(battery, &mut drained.events);
            }
        }
        let state_silence = self.state_silence;
        let c = &mut self.controllers[idx];
        // The time before a link that began in this pass is not the controller's silence.
        if c.silence
            .poll(got_state, continuous_link && c.linked, now, state_silence)
        {
            eprintln!(
                "nightjar: SC26 {}: no state report for {} ms, released until the next one",
                c.info.path,
                state_silence.as_millis()
            );
            self.unlink_controller(idx, drained);
        }
        SyncDrainOutcome::Alive
    }

    /// Scans for newly attached Steam Controller HID interfaces, skipping any claimed by
    /// USB forwarding in `arbitration`. Returns slots removed if an already-open device vanished.
    pub fn scan(
        &mut self,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
        force: bool,
    ) -> Vec<u8> {
        self.scan_ex(arbitration, sdl_used_indices, one_player, limit, force)
            .0
    }

    /// Like [`Self::scan`], also returning removed controller indices (for local synthetic unplug
    /// events) and cancelled trackpad contacts from vanished devices.
    pub(crate) fn scan_ex(
        &mut self,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
        force: bool,
    ) -> (Vec<u8>, Vec<u8>, Vec<(u8, sc26_hid::TrackpadEvent)>) {
        match &mut self.driver {
            Sc26Driver::Sync(backend) => {
                let backend = Arc::clone(backend);
                self.scan_ex_sync(
                    backend.as_ref(),
                    arbitration,
                    sdl_used_indices,
                    one_player,
                    limit,
                    force,
                )
            }
            Sc26Driver::Async { .. } => {
                self.scan_ex_async(arbitration, sdl_used_indices, one_player, limit, force)
            }
        }
    }

    fn scan_ex_sync(
        &mut self,
        backend: &dyn HidBackend,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
        force: bool,
    ) -> (Vec<u8>, Vec<u8>, Vec<(u8, sc26_hid::TrackpadEvent)>) {
        self.update_slot_context(sdl_used_indices, one_player, limit);
        let now = Instant::now();
        if !force
            && self
                .last_scan
                .is_some_and(|at| now.duration_since(at) < RESCAN_INTERVAL)
        {
            return (Vec::new(), Vec::new(), Vec::new());
        }
        self.last_scan = Some(now);

        let enumerated = select_sc26_interfaces(backend.enumerate_sc26());
        let present_paths: Vec<&str> = enumerated.iter().map(|d| d.path.as_str()).collect();
        self.open_failures.retain_present(&present_paths);
        self.paused
            .retain(|(path, _)| present_paths.contains(&path.as_str()));

        let mut removed_slots = Vec::new();
        let mut removed_indices = Vec::new();
        let mut cancelled_touches = Vec::new();
        let mut i = 0;
        while i < self.controllers.len() {
            if !present_paths.contains(&self.controllers[i].info.path.as_str()) {
                let mut gone = self.controllers.remove(i);
                if gone.linked && usize::from(gone.index) < MAX_PADS {
                    removed_indices.push(gone.index);
                }
                if gone.linked && !gone.refused && gone.announced {
                    cancelled_touches.extend(gone.take_cancelled_contacts());
                    removed_slots.push(gone.sent_as);
                }
            } else {
                i += 1;
            }
        }

        let forwarded = arbitration.forwarded();
        let generation = arbitration.generation();
        for info in enumerated {
            if self.controllers.iter().any(|c| c.info.path == info.path) {
                continue;
            }
            if self.paused.iter().any(|(path, _)| *path == info.path) {
                continue;
            }
            let identity = PadIdentity {
                vid: info.vid,
                pid: info.pid,
                busid: info.busid.clone(),
                seen: generation,
            };
            if !forwarded.is_empty() {
                let mut open: Vec<(usize, PadIdentity)> = self
                    .controllers
                    .iter()
                    .enumerate()
                    .map(|(i, c)| (i, c.pad_identity()))
                    .collect();
                let candidate_key = open.len();
                open.push((candidate_key, identity.clone()));
                let paused: Vec<(usize, PadIdentity)> = self
                    .paused
                    .iter()
                    .enumerate()
                    .map(|(i, (_, id))| (candidate_key + 1 + i, id.clone()))
                    .collect();
                if usb_arbitration::plan(&open, &paused, &forwarded)
                    .pause
                    .contains(&candidate_key)
                {
                    self.paused.push((info.path, identity));
                    continue;
                }
            }
            let is_puck = sc26_hid::is_sc26_puck(info.vid, info.pid);
            // A controller on its own handle is not opened when every slot is taken. Its slot is
            // chosen when its first state report arrives.
            if !is_puck
                && !(0..MAX_PADS as u8).any(|slot| {
                    !sdl_used_indices.contains(&slot)
                        && !self.controllers.iter().any(|c| c.linked && c.index == slot)
                })
            {
                continue;
            }
            let mut device = match backend.open(&info.path) {
                Ok(device) => {
                    self.open_failures.note_opened(&info.path, backend);
                    self.permission_notice = None;
                    device
                }
                Err(error) => {
                    let outcome = self.open_failures.note_failed(&info.path, &error, backend);
                    if outcome.logged {
                        eprintln!("nightjar: SC26 HID open failed for {}: {error}", info.path);
                    }
                    if outcome.emit_permission_notice {
                        self.permission_notice = Some(macos_input_monitoring_notice());
                    } else if outcome.emit_hidraw_permission_notice {
                        self.permission_notice = Some(linux_hidraw_permission_notice(&info.path));
                    }
                    continue;
                }
            };
            let attributes = if is_puck {
                AttributesBuilder::for_pid(0, info.pid).unwrap_or_default()
            } else {
                init_and_probe(device.as_mut(), info.pid)
            };
            let controller = Sc26Controller {
                link_id: 0,
                mapping: Default::default(),
                settings: Default::default(),
                info,
                device: Some(device),
                index: UNASSIGNED_SLOT,
                sent_as: UNASSIGNED_SLOT,
                linked: false,
                refused: false,
                announced: false,
                needs_probe: false,
                seen_generation: generation,
                attributes,
                trackpads: TrackpadTracker::default(),
                last_input: InputReport::default(),
                last_report: InputReport::default(),
                last_battery: None,
                accel_rate_hz: 0,
                gyro_rate_hz: 0,
                last_accel_at: None,
                last_gyro_at: None,
                last_keepalive_at: now,
                imu_enabled: false,
                prev_local_buttons: 0,
                prev_local_axes: [0; 4],
                local_pad_contacts: [None; 2],
                prev_local_pad_clicks: 0,
                suppressed_buttons: 0,
                suppressed_triggers: Default::default(),
                chord: Sc26ChordState::default(),
                silence: StateSilence::new(now),
                lizard_off: !is_puck,
                fresh_probe: !is_puck,
            };
            let pos = self.controllers.len();
            self.controllers.push(controller);
            let mut discarded = Sc26Drained::default();
            match self.drain_sync_controller(pos, false, false, now, &mut discarded) {
                SyncDrainOutcome::Alive => {
                    let c = &mut self.controllers[pos];
                    // Later the controller may have slept since: it is set up again then.
                    c.fresh_probe = false;
                    if c.linked {
                        c.chord.prev_live_buttons = c.prev_local_buttons;
                    }
                }
                SyncDrainOutcome::Removed => {
                    self.controllers.remove(pos);
                }
            }
        }
        (removed_slots, removed_indices, cancelled_touches)
    }

    fn scan_ex_async(
        &mut self,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
        force: bool,
    ) -> (Vec<u8>, Vec<u8>, Vec<(u8, sc26_hid::TrackpadEvent)>) {
        self.update_slot_context(sdl_used_indices, one_player, limit);
        let mut cmds_to_send: Vec<WorkerCmd> = Vec::new();
        let events_to_process: Vec<WorkerEvent> = {
            let Sc26Driver::Async {
                backend,
                worker,
                waker,
                scanning,
                epoch,
                rescan_interval,
                ble_keepalive_interval,
                staged_events,
                ..
            } = &mut self.driver
            else {
                return (Vec::new(), Vec::new(), Vec::new());
            };
            if worker.is_none() {
                *worker = Sc26Worker::spawn(
                    Arc::clone(backend),
                    arbitration.clone(),
                    *epoch,
                    *rescan_interval,
                    *ble_keepalive_interval,
                    self.state_silence,
                    waker.clone(),
                );
                *scanning = worker.is_some();
            } else if let Some(w) = worker.as_ref()
                && (!*scanning || force)
            {
                w.send(WorkerCmd::EnsureScanning {
                    arbitration: arbitration.clone(),
                    force_scan: force,
                });
                *scanning = true;
            }
            if let Some(w) = worker.as_ref() {
                w.drain_events(*epoch, staged_events);
            }
            if staged_events.is_empty() {
                return (Vec::new(), Vec::new(), Vec::new());
            }
            staged_events.drain(..).collect()
        };

        let now = Instant::now();
        let forwarded = arbitration.forwarded();
        let mut removed_slots = Vec::new();
        let mut removed_indices = Vec::new();
        let mut cancelled_touches = Vec::new();
        let mut deferred_events = VecDeque::new();
        let mut newly_pending_reports = VecDeque::new();
        let mut defer_rest = false;

        for ev in events_to_process {
            if defer_rest {
                deferred_events.push_back(ev);
                continue;
            }
            match ev {
                WorkerEvent::Opened {
                    link_id,
                    epoch,
                    info,
                    attributes,
                    seen_generation,
                    linked,
                    initial_input,
                    initial_battery,
                } => {
                    let has_pending_disconnect = newly_pending_reports.iter().any(
                        |r| matches!(r, WorkerReport::Disconnected { path } if *path == info.path),
                    ) || matches!(
                        &self.driver,
                        Sc26Driver::Async { pending_reports, .. }
                            if pending_reports.iter().any(|r| {
                                matches!(r, WorkerReport::Disconnected { path } if *path == info.path)
                            })
                    );
                    if self.controllers.iter().any(|c| c.info.path == info.path)
                        || has_pending_disconnect
                    {
                        // A preceding `Disconnected` for this path is still buffered in
                        // `pending_reports`; defer this reconnect until after `drain_reports`.
                        deferred_events.push_back(WorkerEvent::Opened {
                            link_id,
                            epoch,
                            info,
                            attributes,
                            seen_generation,
                            linked,
                            initial_input,
                            initial_battery,
                        });
                        defer_rest = true;
                        continue;
                    }
                    let identity = PadIdentity {
                        vid: info.vid,
                        pid: info.pid,
                        busid: info.busid.clone(),
                        seen: seen_generation,
                    };
                    if self.paused.iter().any(|(p, _)| *p == info.path) {
                        cmds_to_send.push(WorkerCmd::PausePaths(vec![info.path]));
                        continue;
                    }
                    if !forwarded.is_empty() {
                        let mut open: Vec<(usize, PadIdentity)> = self
                            .controllers
                            .iter()
                            .enumerate()
                            .map(|(i, c)| (i, c.pad_identity()))
                            .collect();
                        let candidate_key = open.len();
                        open.push((candidate_key, identity.clone()));
                        let paused: Vec<(usize, PadIdentity)> = self
                            .paused
                            .iter()
                            .enumerate()
                            .map(|(i, (_, id))| (candidate_key + 1 + i, id.clone()))
                            .collect();
                        if usb_arbitration::plan(&open, &paused, &forwarded)
                            .pause
                            .contains(&candidate_key)
                        {
                            cmds_to_send.push(WorkerCmd::PausePaths(vec![info.path.clone()]));
                            self.paused.push((info.path, identity));
                            continue;
                        }
                    }
                    #[cfg(target_os = "macos")]
                    let is_puck = sc26_hid::is_sc26_puck(info.vid, info.pid);
                    let (index, sent_as, refused) = if linked {
                        let Some(index) = (0..MAX_PADS as u8).find(|slot| {
                            #[cfg(target_os = "macos")]
                            if !is_puck && self.puck_slots[usize::from(*slot)] {
                                return false;
                            }
                            !sdl_used_indices.contains(slot)
                                && !self
                                    .controllers
                                    .iter()
                                    .any(|c| c.linked && c.index == *slot)
                        }) else {
                            cmds_to_send.push(WorkerCmd::ClosePath(info.path));
                            continue;
                        };
                        (
                            index,
                            if one_player { 0 } else { index },
                            !one_player && index >= limit,
                        )
                    } else {
                        (UNASSIGNED_SLOT, UNASSIGNED_SLOT, false)
                    };
                    let mut controller = Sc26Controller {
                        link_id,
                        mapping: Default::default(),
                        settings: Default::default(),
                        info,
                        device: None,
                        index,
                        sent_as,
                        linked,
                        refused,
                        announced: false,
                        needs_probe: false,
                        seen_generation,
                        attributes,
                        trackpads: TrackpadTracker::default(),
                        last_input: InputReport::default(),
                        last_report: InputReport::default(),
                        last_battery: if linked { initial_battery } else { None },
                        accel_rate_hz: 0,
                        gyro_rate_hz: 0,
                        last_accel_at: None,
                        last_gyro_at: None,
                        last_keepalive_at: now,
                        imu_enabled: false,
                        prev_local_buttons: 0,
                        prev_local_axes: [0; 4],
                        local_pad_contacts: [None; 2],
                        prev_local_pad_clicks: 0,
                        suppressed_buttons: 0,
                        suppressed_triggers: Default::default(),
                        chord: Sc26ChordState::default(),
                        silence: StateSilence::new(now),
                        lizard_off: false,
                        fresh_probe: false,
                    };
                    if linked && let Some(decoded) = initial_input {
                        let mut discarded = Sc26Drained::default();
                        controller.apply_input_report(decoded, false, false, now, &mut discarded);
                        controller.chord.prev_live_buttons = controller.prev_local_buttons;
                    }
                    self.permission_notice = None;
                    if linked {
                        eprintln!("nightjar: {}", controller.arrival_line());
                    }
                    self.controllers.push(controller);
                }
                WorkerEvent::Linked {
                    path,
                    attributes,
                    link_id,
                    ..
                } => {
                    newly_pending_reports.push_back(WorkerReport::Linked {
                        path,
                        attributes,
                        link_id,
                    });
                }
                WorkerEvent::Unlinked { path, .. } => {
                    newly_pending_reports.push_back(WorkerReport::Unlinked { path });
                }
                WorkerEvent::Probed {
                    path, attributes, ..
                } => {
                    if let Some(c) = self.controllers.iter_mut().find(|c| c.info.path == path) {
                        if attributes.build().valid_mask != 0 {
                            c.attributes = attributes;
                        }
                        c.needs_probe = false;
                    }
                }
                WorkerEvent::Paused { path, identity, .. } => {
                    let mut removed_from_open = false;
                    let mut had_held_pointer = false;
                    if let Some(pos) = self.controllers.iter().position(|c| c.info.path == path) {
                        let mut gone = self.controllers.remove(pos);
                        removed_from_open = true;
                        had_held_pointer = gone.prev_local_pad_clicks != 0;
                        if gone.linked && usize::from(gone.index) < MAX_PADS {
                            removed_indices.push(gone.index);
                        }
                        if gone.linked && !gone.refused && gone.announced {
                            cancelled_touches.extend(gone.take_cancelled_contacts());
                            removed_slots.push(gone.sent_as);
                        }
                    }
                    let already_paused = self.paused.iter().any(|(p, _)| *p == path);
                    if !already_paused {
                        self.paused.push((path.clone(), identity));
                    }
                    // Queue a pointer-cancel signal for `drain_reports` when a paused controller
                    // held a local trackpad click, or when `arbitrate_hid` already removed it into
                    // `self.paused` without emitting `SDL_EVENT_GAMEPAD_REMOVED` (`nightjar#418`).
                    if had_held_pointer || (!removed_from_open && already_paused) {
                        newly_pending_reports.push_back(WorkerReport::Disconnected { path });
                    }
                }
                WorkerEvent::Unpaused { path, .. } => {
                    self.paused.retain(|(p, _)| *p != path);
                }
                WorkerEvent::Vanished { path, .. } => {
                    let has_buffered = newly_pending_reports
                        .iter()
                        .any(|r: &WorkerReport| r.path() == path)
                        || matches!(
                            &self.driver,
                            Sc26Driver::Async { pending_reports, .. }
                                if pending_reports.iter().any(|r| r.path() == path)
                        );
                    if has_buffered {
                        newly_pending_reports.push_back(WorkerReport::Disconnected { path });
                    } else if let Some(pos) =
                        self.controllers.iter().position(|c| c.info.path == path)
                    {
                        let mut gone = self.controllers.remove(pos);
                        let had_held_pointer = gone.prev_local_pad_clicks != 0;
                        if gone.linked && usize::from(gone.index) < MAX_PADS {
                            removed_indices.push(gone.index);
                        }
                        if gone.linked && !gone.refused && gone.announced {
                            cancelled_touches.extend(gone.take_cancelled_contacts());
                            removed_slots.push(gone.sent_as);
                        }
                        if had_held_pointer {
                            newly_pending_reports.push_back(WorkerReport::Disconnected { path });
                        }
                    }
                }
                WorkerEvent::Input {
                    path, decoded, at, ..
                } => {
                    newly_pending_reports.push_back(WorkerReport::Input { path, decoded, at });
                }
                WorkerEvent::Battery { path, battery, .. } => {
                    newly_pending_reports.push_back(WorkerReport::Battery { path, battery });
                }
                WorkerEvent::Disconnected { path, .. } => {
                    newly_pending_reports.push_back(WorkerReport::Disconnected { path });
                }
                WorkerEvent::PermissionRequired {
                    linux_hidraw_path, ..
                } => {
                    self.permission_notice = Some(match linux_hidraw_path {
                        Some(path) => linux_hidraw_permission_notice(&path),
                        None => macos_input_monitoring_notice(),
                    });
                }
            }
        }

        if let Sc26Driver::Async {
            worker,
            staged_events,
            pending_reports,
            ..
        } = &mut self.driver
        {
            staged_events.extend(deferred_events);
            pending_reports.extend(newly_pending_reports);
            if let Some(w) = worker.as_ref() {
                for cmd in cmds_to_send {
                    w.send(cmd);
                }
            }
        }
        (removed_slots, removed_indices, cancelled_touches)
    }
}
