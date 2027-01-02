//! [`Sc26Manager`] core state, slot assignment, launch metadata, controller announcements,
//! synthetic-ID navigation lookups, USB forwarding arbitration, and lifecycle management.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use nightjar_core::input::InputQueue;
use nightjar_policy::controller::player_order::PlayerOrder;
use nightjar_policy::sc26_hid::{self, AttributesBuilder, InputReport, TrackpadTracker};
use sdl3_sys::everything::*;

use crate::gamepad_types::{BUTTON_MAP, CTYPE_PS, CTYPE_UNKNOWN, MAX_PADS, Report};
use crate::pads_view::{PadBrand, PadEntry};
use crate::usb_arbitration::{self, PadIdentity, Registry};

#[cfg(target_os = "linux")]
use super::backend::LinuxHidrawBackend;
#[cfg(not(target_os = "linux"))]
use super::backend::SdlHidBackend;
use super::controller::{Sc26Drained, Sc26QueuedEvent};
use super::hid::{HidBackend, OpenFailureTracker};
use super::worker::{Sc26Waker, Sc26Worker, WorkerCmd, WorkerEvent, WorkerReport};
use super::{
    BLE_KEEPALIVE_INTERVAL, RESCAN_INTERVAL, STATE_SILENCE, Sc26ChordState, Sc26Controller,
    UNASSIGNED_SLOT, sc26_joystick_id, synth_removed_event,
};

pub(super) enum Sc26Driver {
    Sync(Arc<dyn HidBackend>),
    Async {
        backend: Arc<dyn HidBackend>,
        worker: Option<Sc26Worker>,
        waker: Option<Sc26Waker>,
        scanning: bool,
        epoch: u64,
        rescan_interval: Duration,
        ble_keepalive_interval: Duration,
        staged_events: VecDeque<WorkerEvent>,
        pending_reports: VecDeque<WorkerReport>,
        arbitration_seq: u64,
        pending_arbitration_seq: Option<u64>,
    },
}

/// Manages all directly claimed physical Steam Controller (2026) HID devices alongside SDL pads.
pub struct Sc26Manager {
    pub(super) driver: Sc26Driver,
    pub(super) controllers: Vec<Sc26Controller>,
    pub(super) paused: Vec<(String, PadIdentity)>,
    pub(super) open_failures: OpenFailureTracker,
    pub(super) permission_notice: Option<String>,
    pub(super) last_scan: Option<Instant>,
    pub(super) sdl_taken: [bool; MAX_PADS],
    #[cfg(target_os = "macos")]
    /// Slots not in `sdl_taken` that only a Puck's controller may take ([`Self::set_puck_slots`]).
    pub(super) puck_slots: [bool; MAX_PADS],
    pub(super) one_player: bool,
    pub(super) limit: u8,
    pub(super) forced_ctype: u8,
    /// Who is Player 1, as the player chose it: one that links again gets its number back.
    pub(super) order: PlayerOrder,
    /// How long a linked controller may send no state report before it is released.
    pub(super) state_silence: Duration,
}

impl Default for Sc26Manager {
    fn default() -> Self {
        #[cfg(target_os = "linux")]
        let backend: Arc<dyn HidBackend> = Arc::new(LinuxHidrawBackend::default());
        #[cfg(not(target_os = "linux"))]
        let backend: Arc<dyn HidBackend> = Arc::new(SdlHidBackend::default());
        Self::with_worker_backend(backend)
    }
}

impl Drop for Sc26Manager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Sc26Manager {
    pub(crate) fn filter_host_controllers(&mut self, local: bool) {
        let backend = match &self.driver {
            Sc26Driver::Sync(backend) | Sc26Driver::Async { backend, .. } => backend,
        };
        backend.filter_host_controllers(local);
        self.last_scan = None;
    }

    /// Creates a synchronous `Sc26Manager` backed by `backend` (used by deterministic unit tests).
    pub fn with_backend(backend: Arc<dyn HidBackend>) -> Self {
        Self {
            driver: Sc26Driver::Sync(backend),
            controllers: Vec::new(),
            paused: Vec::new(),
            open_failures: OpenFailureTracker::default(),
            permission_notice: None,
            last_scan: None,
            sdl_taken: [false; MAX_PADS],
            #[cfg(target_os = "macos")]
            puck_slots: [false; MAX_PADS],
            one_player: false,
            limit: MAX_PADS as u8,
            forced_ctype: CTYPE_UNKNOWN,
            order: PlayerOrder::new(),
            state_silence: STATE_SILENCE,
        }
    }

    /// Creates an asynchronous `Sc26Manager` whose HID enumeration, probing, keep-alive, reading,
    /// output/feature writes, and BLE close cleanup run on a dedicated `nightjar-sc26` thread.
    pub fn with_worker_backend(backend: Arc<dyn HidBackend>) -> Self {
        Self::with_worker_backend_intervals(backend, RESCAN_INTERVAL, BLE_KEEPALIVE_INTERVAL)
    }

    /// The same manager with `state_silence` as the time after which a controller without state
    /// reports is released. To be set before the first scan.
    #[cfg(test)]
    pub(super) fn with_state_silence(mut self, state_silence: Duration) -> Self {
        self.state_silence = state_silence;
        self
    }

    pub(super) fn with_worker_backend_intervals(
        backend: Arc<dyn HidBackend>,
        rescan_interval: Duration,
        ble_keepalive_interval: Duration,
    ) -> Self {
        Self {
            driver: Sc26Driver::Async {
                backend,
                worker: None,
                waker: None,
                scanning: false,
                epoch: 0,
                rescan_interval,
                ble_keepalive_interval,
                staged_events: VecDeque::new(),
                pending_reports: VecDeque::new(),
                arbitration_seq: 0,
                pending_arbitration_seq: None,
            },
            controllers: Vec::new(),
            paused: Vec::new(),
            open_failures: OpenFailureTracker::default(),
            permission_notice: None,
            last_scan: None,
            sdl_taken: [false; MAX_PADS],
            #[cfg(target_os = "macos")]
            puck_slots: [false; MAX_PADS],
            one_player: false,
            limit: MAX_PADS as u8,
            forced_ctype: CTYPE_UNKNOWN,
            order: PlayerOrder::new(),
            state_silence: STATE_SILENCE,
        }
    }

    /// Takes a one-time notice when macOS denied raw HID access to a physical SC26 controller
    /// due to missing Input Monitoring permission (`nightjar#336`).
    pub fn take_permission_notice(&mut self) -> Option<String> {
        self.permission_notice.take()
    }

    /// The wake callback installed with [`Self::set_waker`].
    pub fn waker(&self) -> Option<Arc<dyn Fn() + Send + Sync>> {
        match &self.driver {
            Sc26Driver::Async { waker, .. } => waker.clone(),
            Sc26Driver::Sync(_) => None,
        }
    }

    /// Installs or clears the wake callback invoked when the background worker publishes events
    /// into an empty outbox, calling it immediately if unread events are already queued.
    pub fn set_waker(&mut self, waker: Option<Arc<dyn Fn() + Send + Sync>>) {
        if let Sc26Driver::Async {
            waker: slot,
            worker,
            staged_events,
            pending_reports,
            ..
        } = &mut self.driver
        {
            *slot = waker.clone();
            let mut pending = !staged_events.is_empty() || !pending_reports.is_empty();
            if let Some(w) = worker.as_ref() {
                *w.shared.waker.lock().unwrap_or_else(|p| p.into_inner()) = waker.clone();
                if w.has_events() {
                    pending = true;
                }
            }
            if pending && let Some(wake) = waker {
                wake();
            }
        }
    }

    /// Sets the active stream's forced controller type override (`LI_CTYPE_*` or `0` for default
    /// `LI_CTYPE_STEAM`).
    pub fn set_forced_ctype(&mut self, forced_ctype: u8) {
        self.forced_ctype = nightjar_policy::controller::maps::lenient_connect_as(forced_ctype);
    }

    pub fn forced_ctype(&self) -> u8 {
        self.forced_ctype
    }

    /// True when no SC26 HID handles (linked controllers, idle wireless pucks or silent ones) are
    /// open.
    pub fn is_empty(&self) -> bool {
        self.controllers.is_empty()
    }

    /// True when the background `nightjar-sc26` HID worker thread is currently spawned.
    pub fn has_worker(&self) -> bool {
        matches!(
            &self.driver,
            Sc26Driver::Async {
                worker: Some(_),
                ..
            }
        )
    }

    /// Whether a controller is held as it is.
    pub(crate) fn held(&self) -> bool {
        self.controllers.iter().any(Sc26Controller::held)
    }

    /// Number of currently linked physical SC26 controllers (excludes idle wireless pucks).
    pub fn count(&self) -> usize {
        self.controllers.iter().filter(|c| c.linked).count()
    }

    #[cfg(target_os = "macos")]
    /// Whether a controller is linked through a wireless Puck.
    pub(crate) fn has_linked_puck(&self) -> bool {
        self.controllers.iter().any(|c| c.linked && c.is_puck())
    }

    #[cfg(target_os = "macos")]
    /// Whether a wireless Puck is open or temporarily yielded for USB forwarding.
    pub(crate) fn owns_puck(&self) -> bool {
        self.controllers.iter().any(Sc26Controller::is_puck)
            || self
                .paused
                .iter()
                .any(|(_, id)| sc26_hid::is_sc26_puck(id.vid, id.pid))
    }

    #[cfg(target_os = "macos")]
    /// The slots of SDL pads that a Puck's controller replaces, for the scan and drain that follow:
    /// it may take one of them, a controller on its cable or Bluetooth may not.
    pub(crate) fn set_puck_slots(&mut self, slots: [bool; MAX_PADS]) {
        self.puck_slots = slots;
    }

    /// Human-readable names of currently linked physical SC26 controllers (excludes idle wireless pucks).
    pub fn connected_names(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.controllers
            .iter()
            .filter(|c| c.linked)
            .map(|c| sc26_hid::product_name(c.info.pid))
    }

    /// Total open SC26 HID handles, including idle wireless puck receivers waiting for a controller.
    pub fn open_count(&self) -> usize {
        self.controllers.len()
    }

    pub fn paused_count(&self) -> usize {
        self.paused.len()
    }

    pub fn used_indices(&self) -> impl Iterator<Item = u8> + '_ {
        self.controllers
            .iter()
            .filter(|c| c.linked && usize::from(c.index) < MAX_PADS)
            .map(|c| c.index)
    }

    pub(super) fn update_slot_context(
        &mut self,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
    ) {
        let mut taken = [false; MAX_PADS];
        for &slot in sdl_used_indices {
            if let Some(entry) = taken.get_mut(usize::from(slot)) {
                *entry = true;
            }
        }
        self.sdl_taken = taken;
        self.one_player = one_player;
        self.limit = limit.clamp(1, MAX_PADS as u8);
    }

    fn allocate_slot_for(&self, exclude_pos: Option<usize>) -> (u8, u8, bool) {
        let limit = usize::from(self.limit).min(MAX_PADS);
        let mut taken = self.sdl_taken;
        #[cfg(target_os = "macos")]
        {
            let puck = exclude_pos
                .and_then(|pos| self.controllers.get(pos))
                .is_some_and(Sc26Controller::is_puck);
            for (slot, held) in taken.iter_mut().zip(self.puck_slots) {
                if held {
                    *slot = !puck;
                }
            }
        }
        for (pos, c) in self.controllers.iter().enumerate() {
            if Some(pos) == exclude_pos || !c.linked {
                continue;
            }
            if let Some(entry) = taken.get_mut(usize::from(c.index)) {
                *entry = true;
            }
        }
        if self.one_player {
            let index = (0..MAX_PADS)
                .find(|&slot| !taken[slot])
                .map_or(UNASSIGNED_SLOT, |slot| slot as u8);
            return (index, 0, false);
        }
        let back = (exclude_pos.and_then(|pos| self.controllers.get(pos)))
            .and_then(|c| {
                let used = (0..MAX_PADS)
                    .filter(|&slot| slot >= limit || taken[slot])
                    .fold(0, |mask, slot| mask | (1 << slot));
                self.order.seat(&c.who(), used)
            })
            .map(usize::from);
        if let Some(slot) = back.or_else(|| (0..limit).find(|&slot| !taken[slot])) {
            let slot = slot as u8;
            return (slot, slot, false);
        }
        let local_index = (limit..MAX_PADS)
            .find(|&slot| !taken[slot])
            .map_or(UNASSIGNED_SLOT, |slot| slot as u8);
        (local_index, local_index, true)
    }

    pub(super) fn link_controller(
        &mut self,
        pos: usize,
        attributes: Option<AttributesBuilder>,
        drained: &mut Sc26Drained,
    ) {
        let Some(current) = self.controllers.get(pos) else {
            return;
        };
        if current.linked {
            if let Some(attrs) = attributes
                && attrs.build().valid_mask != 0
            {
                self.controllers[pos].attributes = attrs;
            }
            return;
        }
        // First, as its serial number tells which one came back.
        if let Some(attrs) = attributes
            && attrs.build().valid_mask != 0
        {
            self.controllers[pos].attributes = attrs;
        }
        let (index, sent_as, refused) = self.allocate_slot_for(Some(pos));
        let c = &mut self.controllers[pos];
        c.linked = true;
        c.index = index;
        c.sent_as = sent_as;
        c.refused = refused;
        c.announced = false;
        c.needs_probe = false;
        c.trackpads = TrackpadTracker::default();
        c.last_input = InputReport::default();
        c.last_battery = None;
        c.accel_rate_hz = 0;
        c.gyro_rate_hz = 0;
        c.last_accel_at = None;
        c.last_gyro_at = None;
        c.imu_enabled = false;
        c.prev_local_buttons = 0;
        c.prev_local_axes = [0; 4];
        c.local_pad_contacts = [None; 2];
        c.prev_local_pad_clicks = 0;
        c.suppressed_buttons = 0;
        c.suppressed_triggers = Default::default();
        c.chord = Sc26ChordState::default();
        eprintln!("nightjar: {}", c.arrival_line());
        drained.linked_any = true;
    }

    pub(super) fn unlink_controller(&mut self, pos: usize, drained: &mut Sc26Drained) {
        let Some(c) = self.controllers.get_mut(pos) else {
            return;
        };
        if !c.linked {
            return;
        }
        c.release_local_pointer(&mut drained.local_pointer);
        if usize::from(c.index) < MAX_PADS {
            drained
                .local_events
                .push(synth_removed_event(sc26_joystick_id(c.index)));
        }
        if !c.refused && c.announced {
            c.retire_input(drained);
        }
        c.linked = false;
        // A puck's controller left with its settings. One on its own handle may only be silent.
        c.lizard_off &= !c.is_puck();
        c.fresh_probe = false;
        c.index = UNASSIGNED_SLOT;
        c.sent_as = UNASSIGNED_SLOT;
        c.refused = false;
        c.announced = false;
        c.needs_probe = false;
        c.attributes = AttributesBuilder::for_pid(0, c.info.pid).unwrap_or_default();
        c.trackpads = TrackpadTracker::default();
        c.last_input = InputReport::default();
        c.last_battery = None;
        c.accel_rate_hz = 0;
        c.gyro_rate_hz = 0;
        c.last_accel_at = None;
        c.last_gyro_at = None;
        c.imu_enabled = false;
        c.prev_local_buttons = 0;
        c.prev_local_axes = [0; 4];
        c.local_pad_contacts = [None; 2];
        c.prev_local_pad_clicks = 0;
        c.chord = Sc26ChordState::default();
    }

    /// Reassigns slots alongside SDL pads when `OnePlayer` or the host controller limit changes.
    pub fn assign_slots(&mut self, sdl_taken: &[bool; MAX_PADS], one_player: bool, limit: u8) {
        self.sdl_taken = *sdl_taken;
        #[cfg(target_os = "macos")]
        {
            self.puck_slots = [false; MAX_PADS];
        }
        self.one_player = one_player;
        self.limit = limit.clamp(1, MAX_PADS as u8);

        for c in &mut self.controllers {
            if !c.linked {
                c.index = UNASSIGNED_SLOT;
                c.sent_as = UNASSIGNED_SLOT;
                c.refused = false;
                c.announced = false;
            }
        }

        let limit = usize::from(self.limit).min(MAX_PADS);
        if one_player {
            let mut taken = *sdl_taken;
            for c in &self.controllers {
                if !c.linked {
                    continue;
                }
                let idx = usize::from(c.index);
                if idx < MAX_PADS && !taken[idx] {
                    taken[idx] = true;
                }
            }
            for c in &mut self.controllers {
                if !c.linked {
                    continue;
                }
                let idx = usize::from(c.index);
                if idx >= MAX_PADS || sdl_taken[idx] {
                    c.index = (0..MAX_PADS)
                        .find(|&slot| !taken[slot])
                        .map(|slot| {
                            taken[slot] = true;
                            slot as u8
                        })
                        .unwrap_or(UNASSIGNED_SLOT);
                }
                c.sent_as = 0;
                c.refused = false;
            }
            return;
        }
        let mut taken = *sdl_taken;
        for c in &self.controllers {
            if !c.linked {
                continue;
            }
            let idx = usize::from(c.index);
            if idx < MAX_PADS && !sdl_taken[idx] {
                taken[idx] = true;
            }
        }
        for c in &mut self.controllers {
            if !c.linked {
                continue;
            }
            let idx = usize::from(c.index);
            if idx >= limit || sdl_taken[idx] {
                let Some(slot) = (0..limit).find(|&slot| !taken[slot]) else {
                    c.refused = true;
                    c.announced = false;
                    if idx >= MAX_PADS || sdl_taken[idx] {
                        c.index = (limit..MAX_PADS)
                            .find(|&slot| !taken[slot])
                            .map(|slot| {
                                taken[slot] = true;
                                slot as u8
                            })
                            .unwrap_or(UNASSIGNED_SLOT);
                    }
                    c.sent_as = c.index;
                    continue;
                };
                if idx < MAX_PADS && !sdl_taken[idx] {
                    taken[idx] = false;
                }
                c.index = slot as u8;
                c.announced = false;
                taken[slot] = true;
            }
            c.sent_as = c.index;
            c.refused = false;
        }
    }

    pub fn active_mask(&self) -> u16 {
        self.controllers
            .iter()
            .filter(|c| c.linked && !c.refused && usize::from(c.sent_as) < MAX_PADS)
            .fold(0, |m, c| m | (1 << c.sent_as))
    }

    /// The slot each linked controller is sent as, with its name.
    pub fn players(&self) -> impl Iterator<Item = (u8, &str)> + '_ {
        self.controllers
            .iter()
            .filter(|c| c.linked && !c.refused && usize::from(c.sent_as) < MAX_PADS)
            .map(|c| (c.sent_as, sc26_hid::product_name(c.info.pid)))
    }

    pub fn launch_mask(&self) -> u32 {
        self.controllers
            .iter()
            .filter(|c| c.linked && usize::from(c.index) < MAX_PADS)
            .fold(0, |m, c| m | (1 << c.index))
    }

    /// The physical controllers a launch can send. No HID handles leave the owning thread.
    pub(crate) fn launch_slots(&self) -> impl Iterator<Item = (u8, String)> + '_ {
        self.controllers
            .iter()
            .filter(|c| c.linked && usize::from(c.index) < MAX_PADS)
            .map(|c| (c.index, c.key()))
    }

    /// PlayStation bitmask contribution for linked SC26 controllers when `emulated_controller`
    /// overrides them to PlayStation (`psmap`).
    pub fn launch_playstation_mask(&self, settings: &crate::config::Settings) -> u32 {
        let (_, forced_ctype) = nightjar_policy::controller::resolve_emulated_controller(
            &settings.emulated_controller,
            false,
        );
        let players = nightjar_policy::controllers::Controllers::from_saved(
            settings.controllers,
            settings.multi_controller,
        );
        self.controllers
            .iter()
            .filter(|c| c.linked && usize::from(c.index) < MAX_PADS)
            .filter(|c| c.mapping.effective_connect_as(forced_ctype) == CTYPE_PS)
            .fold(0, |mask, c| match players.sent_index(c.index) {
                Some(sent) if sent < 16 => mask | (1 << sent),
                _ => mask,
            })
    }

    pub fn has_refused(&self) -> bool {
        self.controllers.iter().any(|c| c.linked && c.refused)
    }

    pub fn refused_count(&self) -> usize {
        self.controllers
            .iter()
            .filter(|c| c.linked && c.refused)
            .count()
    }

    pub fn has_unannounced(&self) -> bool {
        self.controllers
            .iter()
            .any(|c| c.linked && !c.refused && !c.announced)
    }

    /// Runs hardware feature probes for any controller that needs one (e.g. after reconnect
    /// `reset()`) outside the `InputQueue` mutex.
    pub fn probe_needed(&mut self) {
        for c in &mut self.controllers {
            c.probe_if_needed();
        }
    }

    pub fn announce_all(&mut self, active_mask: u16, motion: bool, queue: &mut InputQueue) {
        let forced_ctype = self.forced_ctype;
        for c in &mut self.controllers {
            if c.linked && !c.refused {
                c.announce(Some(active_mask), motion, forced_ctype, queue);
            }
        }
    }

    pub fn announce_new(&mut self, active_mask: u16, motion: bool, queue: &mut InputQueue) {
        let forced_ctype = self.forced_ctype;
        for c in &mut self.controllers {
            if c.linked && !c.announced && !c.refused {
                c.announce(
                    (!self.one_player).then_some(active_mask),
                    motion,
                    forced_ctype,
                    queue,
                );
            }
        }
    }

    pub(crate) fn has_synthetic_id(&self, id: SDL_JoystickID) -> bool {
        self.controllers
            .iter()
            .any(|c| c.linked && usize::from(c.index) < MAX_PADS && sc26_joystick_id(c.index) == id)
    }

    pub(crate) fn find_by_synthetic_id(&self, id: SDL_JoystickID) -> Option<&Sc26Controller> {
        self.controllers.iter().find(|c| {
            c.linked && usize::from(c.index) < MAX_PADS && sc26_joystick_id(c.index) == id
        })
    }

    pub(crate) fn find_by_synthetic_id_mut(
        &mut self,
        id: SDL_JoystickID,
    ) -> Option<&mut Sc26Controller> {
        self.controllers.iter_mut().find(|c| {
            c.linked && usize::from(c.index) < MAX_PADS && sc26_joystick_id(c.index) == id
        })
    }

    pub(crate) fn find_by_index_mut(&mut self, index: u8) -> Option<&mut Sc26Controller> {
        self.controllers
            .iter_mut()
            .find(|c| c.linked && c.index == index)
    }

    pub(crate) fn controllers(&self) -> &[Sc26Controller] {
        &self.controllers
    }

    pub(crate) fn controllers_mut(&mut self) -> &mut [Sc26Controller] {
        &mut self.controllers
    }

    pub(crate) fn nav_button_held(&self, id: SDL_JoystickID, button: u8) -> Option<bool> {
        let c = self.find_by_synthetic_id(id)?;
        Some(
            usize::from(button) < BUTTON_MAP.len()
                && (c.prev_local_buttons & (1u32 << button)) != 0,
        )
    }

    pub(crate) fn nav_axis_value(&self, id: SDL_JoystickID, axis: u8) -> Option<i16> {
        let c = self.find_by_synthetic_id(id)?;
        match SDL_GamepadAxis(i32::from(axis)) {
            SDL_GAMEPAD_AXIS_LEFTX => Some(c.prev_local_axes[0]),
            SDL_GAMEPAD_AXIS_LEFTY => Some(c.prev_local_axes[1]),
            SDL_GAMEPAD_AXIS_LEFT_TRIGGER => Some(c.prev_local_axes[2]),
            SDL_GAMEPAD_AXIS_RIGHT_TRIGGER => Some(c.prev_local_axes[3]),
            _ => Some(0),
        }
    }

    pub(crate) fn combined(&self, sdl: Report) -> Report {
        self.controllers
            .iter()
            .filter(|c| c.linked && !c.refused && c.announced)
            .fold(sdl, |all, c| all.with(c.chord.sent))
    }

    pub(crate) fn share_report(&mut self, index: u8, report: Report, sdl: Report) -> Report {
        if !self.one_player {
            return report;
        }
        if let Some(c) = self.find_by_index_mut(index) {
            c.chord.sent = report;
        }
        self.combined(sdl)
    }

    /// Sends a controller's current state with an explicit Moonlight button mask (e.g. releasing
    /// a short Guide tap after `GUIDE_TAP`).
    pub(crate) fn send_buttons_override(
        &mut self,
        index: u8,
        active_mask: u16,
        motion: bool,
        buttons_override: u32,
        sdl: Report,
        queue: &mut InputQueue,
    ) {
        let forced_ctype = self.forced_ctype;
        let Some(c) = self.find_by_index_mut(index) else {
            return;
        };
        if c.refused || !c.announced {
            return;
        }
        let (kind, caps, allowed_buttons) = c.arrival_spec(forced_ctype, motion);
        let mut input = c.last_input;
        input.buttons = (buttons_override | c.chord.radial_tap.map_or(0, |(bit, _)| bit))
            & !c.suppressed_buttons;
        c.map_input(&mut input);
        input.buttons |= c.chord.injected_buttons();
        let buttons = sc26_hid::filter_button_flags(
            kind,
            caps,
            input.buttons & allowed_buttons,
            queue.controller_identity(),
        );
        let slot = c.sent_as;
        let report = Report {
            buttons,
            lt: input.left_trigger,
            rt: input.right_trigger,
            ls: input.left_stick,
            rs: input.right_stick,
        };
        let report = self.share_report(index, report, sdl);
        let _ = queue.send_controller(
            u16::from(slot),
            active_mask,
            report.buttons,
            report.lt,
            report.rt,
            report.ls,
            report.rs,
        );
    }

    /// The reports are the PC's from the next drain on ([`Sc26Controller::leave_out_held`]).
    pub(crate) fn leave_out_held(&mut self) {
        for c in &mut self.controllers {
            c.leave_out_held();
        }
    }

    /// The reports are the PC's after `drained`: no button or trigger in it was pressed for the PC.
    pub(crate) fn leave_out_all(&mut self, drained: &mut Sc26Drained) {
        for c in &mut self.controllers {
            c.leave_out_held();
            c.leave_out_held_triggers();
        }
        for event in &mut drained.events {
            if let Sc26QueuedEvent::Input { decoded, .. } = event {
                decoded.buttons &= sc26_hid::TOUCH_ONLY_FLAGS;
                (decoded.left_trigger, decoded.right_trigger) = (0, 0);
            }
        }
    }

    /// Resets per-stream announcement and IMU state at stream end so reconnects re-probe and
    /// re-send `0x5500_0008`.
    pub fn reset(&mut self) {
        self.forced_ctype = CTYPE_UNKNOWN;
        for c in &mut self.controllers {
            c.announced = false;
            c.chord.radial_tap = None;
            c.chord.radial_held = 0;
            c.chord.radial_stick = None;
            c.suppressed_buttons = 0;
            c.suppressed_triggers = Default::default();
            c.chord.sent = Report::default();
            c.needs_probe = c.linked;
            c.accel_rate_hz = 0;
            c.gyro_rate_hz = 0;
            c.last_accel_at = None;
            c.last_gyro_at = None;
            let _ = c.sync_imu(false);
            c.local_pad_contacts = [None; 2];
            c.trackpads = TrackpadTracker::default();
        }
        if let Sc26Driver::Async {
            worker: Some(w),
            epoch,
            ..
        } = &self.driver
        {
            w.send(WorkerCmd::Reset { epoch: *epoch });
        }
    }

    /// Yields open SC26 HID handles that match active USB-forwarding claims and resumes paused ones
    /// outside `InputQueue` locks. Returns cancelled trackpad touches and removed slots.
    pub fn arbitrate_hid(
        &mut self,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
    ) -> (Vec<(u8, sc26_hid::TrackpadEvent)>, Vec<u8>) {
        let forwarded = arbitration.forwarded();
        let open: Vec<(usize, PadIdentity)> = self
            .controllers
            .iter()
            .enumerate()
            .map(|(i, c)| (i, c.pad_identity()))
            .collect();
        let pause_base = open.len();
        let paused: Vec<(usize, PadIdentity)> = self
            .paused
            .iter()
            .enumerate()
            .map(|(i, (_, id))| (pause_base + i, id.clone()))
            .collect();
        let plan = usb_arbitration::plan(&open, &paused, &forwarded);
        let pause_paths: Vec<String> = plan
            .pause
            .into_iter()
            .filter_map(|i| self.controllers.get(i).map(|c| c.info.path.clone()))
            .collect();
        let resume_paths: Vec<String> = plan
            .resume
            .into_iter()
            .filter_map(|i| {
                i.checked_sub(pause_base)
                    .and_then(|idx| self.paused.get(idx))
                    .map(|(p, _)| p.clone())
            })
            .collect();

        let mut cancelled_touches = Vec::new();
        let mut removed = Vec::new();
        for path in &pause_paths {
            if let Some(pos) = self.controllers.iter().position(|c| c.info.path == *path) {
                let mut gone = self.controllers.remove(pos);
                let identity = gone.pad_identity();
                if gone.linked && !gone.refused && gone.announced {
                    cancelled_touches.extend(gone.take_cancelled_contacts());
                    removed.push(gone.sent_as);
                }
                // Drop closes the HID handle immediately in sync mode so USB forwarding can open it.
                drop(gone);
                self.paused.push((path.clone(), identity));
            }
        }

        if let Sc26Driver::Async {
            worker,
            arbitration_seq,
            pending_arbitration_seq,
            ..
        } = &mut self.driver
        {
            if let Some(w) = worker.as_ref() {
                let had_pauses = !pause_paths.is_empty();
                if had_pauses {
                    w.send(WorkerCmd::PausePaths(pause_paths));
                }
                if !resume_paths.is_empty() {
                    for path in &resume_paths {
                        self.paused.retain(|(p, _)| p != path);
                    }
                    w.send(WorkerCmd::ResumePaths {
                        paths: resume_paths,
                        arbitration: arbitration.clone(),
                    });
                }
                // Ask the worker to close matching HID handles and confirm asynchronously via
                // `arbitration_acked`, without blocking the SDL main thread for 250 ms or falsely
                // reporting `Registry::applied` before handles are actually closed.
                let need_ack = had_pauses || !forwarded.is_empty() || arbitration.any_opening();
                if need_ack {
                    *arbitration_seq += 1;
                    let seq = *arbitration_seq;
                    *pending_arbitration_seq = Some(seq);
                    w.send(WorkerCmd::UpdateArbitration {
                        seq,
                        arbitration: arbitration.clone(),
                    });
                } else {
                    *pending_arbitration_seq = None;
                    w.send(WorkerCmd::UpdateArbitration {
                        seq: 0,
                        arbitration: arbitration.clone(),
                    });
                }
            } else {
                *pending_arbitration_seq = None;
                if !resume_paths.is_empty() {
                    for path in &resume_paths {
                        self.paused.retain(|(p, _)| p != path);
                    }
                }
            }
            return (cancelled_touches, removed);
        }

        if !resume_paths.is_empty() {
            for path in &resume_paths {
                self.paused.retain(|(p, _)| p != path);
            }
            let _ = self.scan(arbitration, sdl_used_indices, one_player, limit, true);
        }
        (cancelled_touches, removed)
    }

    /// True while an async `UpdateArbitration` handle-close command is awaiting worker ACK.
    pub fn has_pending_arbitration(&self) -> bool {
        matches!(
            &self.driver,
            Sc26Driver::Async {
                worker: Some(_),
                pending_arbitration_seq: Some(_),
                ..
            }
        )
    }

    /// Non-blockingly polls whether any pending `UpdateArbitration` was acknowledged by
    /// `nightjar-sc26` after closing matching HID handles. Returns `true` once `Registry::applied`
    /// may safely advance.
    pub fn poll_arbitration_applied(&mut self) -> bool {
        let Sc26Driver::Async {
            worker,
            pending_arbitration_seq,
            ..
        } = &mut self.driver
        else {
            return true;
        };
        let Some(seq) = *pending_arbitration_seq else {
            return true;
        };
        let Some(w) = worker.as_ref() else {
            *pending_arbitration_seq = None;
            return true;
        };
        if w.shared.arbitration_acked.load(Ordering::Acquire) >= seq {
            *pending_arbitration_seq = None;
            true
        } else {
            false
        }
    }

    /// Yields open SC26 HID handles that match active USB-forwarding claims and resumes paused ones
    /// when forwarding ends. Returns removed slots so the host clears them immediately.
    pub fn arbitrate(
        &mut self,
        arbitration: &Registry,
        sdl_used_indices: &[u8],
        one_player: bool,
        limit: u8,
        queue: Option<&mut InputQueue>,
    ) -> Vec<u8> {
        let (cancelled_touches, removed) =
            self.arbitrate_hid(arbitration, sdl_used_indices, one_player, limit);
        if let Some(q) = queue {
            for (slot, ev) in cancelled_touches {
                let _ = q.send_controller_touch(
                    slot,
                    ev.event,
                    ev.touchpad,
                    ev.pointer_id,
                    0.0,
                    0.0,
                    0.0,
                );
            }
        }
        removed
    }

    /// Exposes connected SC26 controllers as [`PadEntry`] items for Controller Studio telemetry.
    pub fn pad_entries(&self) -> Vec<PadEntry> {
        self.controllers
            .iter()
            .filter(|c| c.linked && usize::from(c.index) < MAX_PADS)
            .map(|c| {
                let raw = c.preview_raw();
                PadEntry {
                    id: c.pad_id(),
                    index: c.index,
                    key: c.key(),
                    name: c.name(),
                    brand: PadBrand::Xbox,
                    read_raw: Some(Arc::new(move || raw)),
                }
            })
            .collect()
    }

    /// Closes all active SC26 controllers without blocking the main thread (in worker mode, the
    /// `nightjar-sc26` thread releases handles, restores BLE lizard mode, and parks until re-enabled).
    pub fn close_all(&mut self) {
        self.controllers.clear();
        self.paused.clear();
        self.open_failures.clear();
        self.permission_notice = None;
        if let Sc26Driver::Async {
            worker,
            scanning,
            epoch,
            staged_events,
            pending_reports,
            pending_arbitration_seq,
            ..
        } = &mut self.driver
        {
            *epoch = epoch.wrapping_add(1);
            *scanning = false;
            *pending_arbitration_seq = None;
            staged_events.clear();
            pending_reports.clear();
            if let Some(w) = worker.as_ref() {
                w.send(WorkerCmd::CloseAll { epoch: *epoch });
            }
        }
    }

    /// Stops and joins the `nightjar-sc26` background worker so all HID handles are closed (and
    /// BLE lizard mode is restored) before `SDL_Quit()` or process exit.
    pub fn shutdown(&mut self) {
        self.controllers.clear();
        self.paused.clear();
        self.open_failures.clear();
        self.permission_notice = None;
        if let Sc26Driver::Async {
            worker,
            scanning,
            epoch,
            staged_events,
            pending_reports,
            pending_arbitration_seq,
            ..
        } = &mut self.driver
        {
            *epoch = epoch.wrapping_add(1);
            *scanning = false;
            *pending_arbitration_seq = None;
            staged_events.clear();
            pending_reports.clear();
            if let Some(mut w) = worker.take() {
                w.shutdown();
            }
        }
    }
}
