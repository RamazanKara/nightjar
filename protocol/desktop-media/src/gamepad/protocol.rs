//! Host controller protocol reporting, arrival capabilities, battery, rumble, and DualSense triggers.
//!
//! Controller types, capability flags, and arrival/rumble reporting follow moonlight-qt's
//! `app/streaming/input/gamepad.cpp` (GPL-3.0, Cameron Gutman and contributors).

use nightjar_core::control::events::{ADAPTIVE_TRIGGER_LEFT, ADAPTIVE_TRIGGER_RIGHT};
use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::{button, capability, motion_type};
use nightjar_core::session::InputHandle;
use nightjar_policy::controllers::Controllers;
use rubylight_protocol::ps_speaker_pcm::PS_SPEAKER_CAPABILITY;
use sdl3_sys::everything::*;

use crate::controller_layers::MappingLayers;
use crate::gamepad_types::*;
use crate::steam_controller_2026::{
    Sc26Manager, Sc26QueuedEvent, moonlight_buttons_to_sdl_mask, sc26_joystick_id,
    sdl_button_bit_to_moonlight, synth_removed_event, with_sdl_buttons,
};

use super::pad::Guide;
use super::{Action, Gamepads, Pad, quit_mask};
use nightjar_policy::controller::pad_shortcut::trigger_pulled;

/// How long a rumble of the PC lasts at most, in milliseconds. The PC sends one only when it changes
/// and a zero to stop it, which never comes once the connection is gone.
pub(crate) const HOST_RUMBLE_MS: u32 = 30_000;

/// Whether `settings` lend player one the device's own gyro: only iPhone and iPad have one.
pub(crate) fn device_motion(settings: &crate::config::Settings) -> bool {
    cfg!(target_os = "ios") && settings.controller_motion && settings.gamepad_motion_fallback
}

/// The type and capabilities of player one's controller while the device's gyro stands in for the
/// one it lacks. The PC has to hear of a gyro before it takes any motion: on Automatic it plugs an
/// Xbox controller otherwise (nightjar#235). A type chosen in the settings stays, and Xbox has no
/// motion.
fn with_device_motion(kind: u8, caps: u16, connect_as: u8) -> (u8, u16) {
    use nightjar_policy::controller::arrival::motion_overrides_type;
    if drops_motion_and_touchpad_for(connect_as) || caps & capability::GYRO != 0 {
        return (kind, caps);
    }
    let kind = if motion_overrides_type(kind, true, connect_as) {
        CTYPE_PS
    } else {
        kind
    };
    (kind, caps | capability::ACCEL | capability::GYRO)
}

/// Only hardware facts and the main mappings of connected pads cross to the connecting thread.
/// No SDL handles, per-game maps, or access to a controller that's playing another stream.
#[derive(Clone, Default)]
pub struct LaunchControllers {
    pub(crate) playstation_mask: u32,
    pads: Vec<LaunchPad>,
}

#[derive(Clone)]
struct LaunchPad {
    sent: u8,
    key: String,
    main: Mapping,
    /// Direct Steam Controllers derive their capabilities from their protocol instead of SDL.
    sdl: Option<SdlDescription>,
}

#[derive(Clone, Copy)]
struct SdlDescription {
    kind: u8,
    caps: u16,
    physical: u32,
    deck_grips: Option<bool>,
    deck_touchpads: bool,
}

impl SdlDescription {
    fn buttons(self, mapping: &Mapping, swap: bool) -> u32 {
        let mut supported = mapping.map_buttons(self.physical, swap);
        if let Some(all) = self.deck_grips {
            let grips = super::steam_deck_imu::DeckImu::grip_buttons(all, mapping);
            let click = if self.deck_touchpads {
                button::TOUCHPAD
            } else {
                0
            };
            supported |= mapping.map_buttons(moonlight_buttons_to_sdl_mask(grips | click), false);
        }
        supported
    }
}

impl LaunchControllers {
    pub(crate) fn is_empty(&self) -> bool {
        self.pads.is_empty()
    }

    pub(crate) fn add_steam(
        &mut self,
        sc26: &Sc26Manager,
        settings: &crate::config::Settings,
        mut listed: u16,
        mappings: &std::collections::BTreeMap<String, Mapping>,
    ) {
        let players = Controllers::from_saved(settings.controllers, settings.multi_controller);
        self.playstation_mask |= sc26.launch_playstation_mask(settings);
        for (index, key) in sc26.launch_slots() {
            let Some(sent) = players.sent_index(index) else {
                continue;
            };
            if listed & (1 << sent) == 0 {
                listed |= 1 << sent;
                self.pads.push(LaunchPad {
                    sent,
                    main: mappings.get(&key).cloned().unwrap_or_default(),
                    key,
                    sdl: None,
                });
            }
        }
    }

    pub(crate) fn list(
        &self,
        settings: &crate::config::Settings,
        layers: &MappingLayers,
    ) -> String {
        let (_, forced) = nightjar_policy::controller::resolve_emulated_controller(
            &settings.emulated_controller,
            false,
        );
        self.pads
            .iter()
            .map(|pad| {
                let mapping = layers.resolve(&pad.key, Some(&pad.main));
                let (kind, caps, buttons) = match pad.sdl {
                    Some(sdl) => (
                        sdl.kind,
                        sdl.caps,
                        sdl.buttons(&mapping, settings.swap_face_buttons),
                    ),
                    None => crate::steam_controller_2026::Sc26Controller::arrival_with(
                        &mapping,
                        settings.into(),
                        forced,
                        settings.controller_motion,
                    ),
                };
                format!("{}:{kind}:{caps}:{buttons}", pad.sent)
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    #[cfg(test)]
    pub(crate) fn for_test(key: &str, physical: u32) -> Self {
        Self {
            playstation_mask: 1,
            pads: vec![LaunchPad {
                sent: 0,
                key: key.to_owned(),
                main: Mapping::default(),
                sdl: Some(SdlDescription {
                    kind: CTYPE_PS,
                    caps: 0,
                    physical,
                    deck_grips: None,
                    deck_touchpads: false,
                }),
            }],
        }
    }
}

impl Gamepads {
    /// Whether any controller has a gyro of its own; the device's then stays out of the stream.
    pub fn has_gyro(&self) -> bool {
        self.pads
            .iter()
            // SAFETY: an open SDL gamepad on the thread that owns it.
            .any(|pad| unsafe { SDL_GamepadHasSensor(pad.handle, SDL_SENSOR_GYRO) })
    }

    /// Whether a connected controller is player one. The mask of One player says so without any.
    pub fn has_player_one(&self) -> bool {
        self.pads.iter().any(|pad| !pad.refused && pad.sent_as == 0)
            || self.sc26.active_mask() & 1 != 0
    }

    /// Announces the on-screen controller as player one with the device's gyro
    /// ([`with_device_motion`]). Without it the on-screen controller needs no announcement: the PC
    /// plugs one at its first button.
    pub fn announce_onscreen_motion(&self, queue: &mut InputQueue) {
        let (kind, caps) = with_device_motion(self.forced_ctype, 0, self.forced_ctype);
        if caps == 0 {
            return;
        }
        let buttons = nightjar_policy::controller::arrival::onscreen_pad_buttons(false, false);
        let _ = queue.send_controller_arrival(0, self.active_mask() | 1, kind, buttons, caps);
    }

    /// Capture hardware once, even if a Resume only learns its game's identity after serverinfo.
    /// Scoped remaps affect the supported buttons, never Connect as or the PlayStation mask.
    pub fn launch_snapshot(&self, settings: &crate::config::Settings) -> LaunchControllers {
        let mut snapshot = LaunchControllers::default();
        if !settings.controllers {
            return snapshot;
        }
        let players = Controllers::from_saved(settings.controllers, settings.multi_controller);
        let (_, forced) = nightjar_policy::controller::resolve_emulated_controller(
            &settings.emulated_controller,
            false,
        );
        let device_motion = device_motion(settings) && !self.has_gyro();
        let mut listed = 0u16;
        for pad in &self.pads {
            let Some(sent) = players.sent_index(pad.index).filter(|sent| *sent < 16) else {
                continue;
            };
            let main = self.mappings.get(&pad.key).cloned().unwrap_or_default();
            let mut sdl = sdl_description(pad, &main, forced);
            if !settings.controller_motion {
                sdl.caps &= !(capability::ACCEL | capability::GYRO);
            }
            if device_motion && sent == 0 {
                (sdl.kind, sdl.caps) =
                    with_device_motion(sdl.kind, sdl.caps, main.effective_connect_as(forced));
            }
            if sdl.kind == CTYPE_UNKNOWN {
                sdl.kind = CTYPE_XBOX;
            }
            snapshot.playstation_mask |= u32::from(sdl.kind == CTYPE_PS) << sent;
            if listed & (1 << sent) == 0 {
                listed |= 1 << sent;
                snapshot.pads.push(LaunchPad {
                    sent,
                    key: pad.key.clone(),
                    main,
                    sdl: Some(sdl),
                });
            }
        }
        snapshot.add_steam(&self.sc26, settings, listed, &self.mappings);
        snapshot
    }

    #[cfg(test)]
    pub(crate) fn launch_controllers(
        &self,
        settings: &crate::config::Settings,
        layers: &MappingLayers,
    ) -> String {
        self.launch_snapshot(settings).list(settings, layers)
    }

    /// Scans and probes physical SC26 devices outside the `InputQueue` mutex before stream start
    /// or reconnect announcement so `announce_all` performs zero blocking HID I/O under lock.
    pub fn prepare_sc26_announce(&mut self) {
        if self.sc26_disabled {
            return;
        }
        self.sc26_rescan = false;
        #[cfg(target_os = "macos")]
        self.sc26.set_puck_slots(self.apple_puck_slots());
        // Exclude Steam Virtual Gamepad (`28de:11ff`) and Apple's copy of a Puck from reserved SDL
        // slots so a newly linked physical SC26 claims its slot cleanly before the duplicate pad
        // is evicted below.
        #[cfg(target_os = "macos")]
        let used: Vec<u8> = self
            .pads
            .iter()
            .filter(|p| !p.apple_puck && !p.is_steam_virtual())
            .map(|p| p.index)
            .collect();
        #[cfg(not(target_os = "macos"))]
        let used: Vec<u8> = self
            .pads
            .iter()
            .filter(|p| !p.is_steam_virtual())
            .map(|p| p.index)
            .collect();
        let _ = self.sc26.scan(
            &self.arbitration,
            &used,
            self.one_player,
            self.controller_limit(),
            true,
        );
        self.sc26.probe_needed();
        #[cfg(target_os = "macos")]
        self.evict_duplicate_pads(&mut |_| {}, &mut Vec::new());
        #[cfg(not(target_os = "macos"))]
        if self.suppresses_steam_virtual_gamepad() {
            let virtual_ids: Vec<SDL_JoystickID> = self
                .pads
                .iter()
                .filter(|p| p.is_steam_virtual())
                .map(|p| p.id)
                .collect();
            for id in virtual_ids {
                eprintln!(
                    "nightjar: controller {}: closing duplicate Steam Virtual Gamepad (28de:11ff) while physical Steam Controller HID is active",
                    id.0
                );
                let _ = self.removed(id);
            }
        }
        self.assign_slots();
    }

    /// Tells the host about every controller (at stream start).
    pub fn announce_all(&mut self, queue: &mut InputQueue) {
        self.assign_slots();
        let mask = self.active_mask();
        let forced_ctype = self.forced_ctype;
        let device_motion = self.device_motion && !self.has_gyro();
        let swap = self.swap_face_buttons;
        for pad in self.pads.iter_mut().filter(|pad| !pad.refused) {
            announce(
                pad,
                Some(mask),
                self.motion,
                device_motion,
                swap,
                forced_ctype,
                queue,
            );
        }
        self.sc26.announce_all(mask, self.motion, queue);
    }

    pub fn announce_new(&mut self, queue: &mut InputQueue) {
        let mask = self.active_mask();
        let forced_ctype = self.forced_ctype;
        let device_motion = self.device_motion && !self.has_gyro();
        let mut arrived = self.sc26.has_unannounced();
        let swap = self.swap_face_buttons;
        for pad in self
            .pads
            .iter_mut()
            .filter(|pad| !pad.announced && !pad.refused)
        {
            announce(
                pad,
                (!self.one_player).then_some(mask),
                self.motion,
                device_motion,
                swap,
                forced_ctype,
                queue,
            );
            arrived = true;
        }
        self.sc26.announce_new(mask, self.motion, queue);
        if arrived && self.one_player {
            self.send_removed(0, queue);
        }
    }

    pub(crate) fn has_unannounced(&self) -> bool {
        self.pads.iter().any(|p| !p.announced && !p.refused) || self.sc26.has_unannounced()
    }

    /// Scans for hotplugged physical SC26 devices and drains HID input/battery reports outside the
    /// `InputQueue` mutex. Always flushes disconnects (`scan_removed`, `poll_removed`) and
    /// `cancelled_touches` when `input` is present, while gating new announcements and live
    /// `Input`/`Battery` reports on `send_live`. Locks `input` ONLY when there is actual host work.
    /// Gates local SC26 chords (Hold-Guide, Back-as-menu, Quit/Menu combos) on `local_actions`
    /// while preserving live gameplay forwarding when `send_live` is true.
    pub fn poll_sc26_handle_with_local_actions(
        &mut self,
        input: Option<&InputHandle>,
        send_live: bool,
        local_actions: bool,
    ) -> Option<Action> {
        self.poll_sc26_with(send_live, local_actions, |f| {
            if let Some(handle) = input {
                handle.input(f);
            }
        })
    }

    /// Scans for hotplugged physical SC26 devices and drains HID input/battery reports into `queue`.
    pub fn poll_sc26(&mut self, queue: Option<&mut InputQueue>, send_live: bool) -> Option<Action> {
        self.poll_sc26_with_local_actions(queue, send_live, true)
    }

    /// Scans for hotplugged physical SC26 devices and drains HID input/battery reports into
    /// `queue`, gating local chords on `local_actions`.
    pub fn poll_sc26_with_local_actions(
        &mut self,
        queue: Option<&mut InputQueue>,
        send_live: bool,
        local_actions: bool,
    ) -> Option<Action> {
        let mut queue = queue;
        self.poll_sc26_with(send_live, local_actions, |f| {
            if let Some(q) = queue.as_deref_mut() {
                f(q);
            }
        })
    }

    /// Linux shows the hidraw permission notice. On macOS the launcher owns the dialog,
    /// so drain the notice without displaying a second banner in the launcher or stream.
    pub fn take_sc26_permission_notice(&mut self) -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            let _ = self.sc26.take_permission_notice();
            None
        }
        #[cfg(not(target_os = "macos"))]
        self.sc26.take_permission_notice()
    }

    pub(crate) fn poll_sc26_with(
        &mut self,
        send_live: bool,
        local_actions: bool,
        mut with_queue: impl FnMut(&mut dyn FnMut(&mut InputQueue)),
    ) -> Option<Action> {
        #[cfg(windows)]
        self.poll_outputs(|pads, slot| {
            if send_live {
                with_queue(&mut |q| pads.send_removed(slot, q));
            }
        });
        let back = send_live && !self.sc26_live;
        self.sc26_live = send_live;
        let was_away = back && std::mem::take(&mut self.sc26_away);
        if back && !was_away {
            self.sc26.leave_out_held();
        }
        #[cfg(target_os = "macos")]
        self.return_apple_pucks(send_live, &mut with_queue);
        if self.sc26_disabled && self.sc26.is_empty() {
            #[cfg(target_os = "macos")]
            {
                // Split screen's other side may have begun to read a Puck.
                let mut suppressed_slots = Vec::new();
                self.evict_duplicate_pads(&mut with_queue, &mut suppressed_slots);
                if !suppressed_slots.is_empty() {
                    with_queue(&mut |q| {
                        for &slot in &suppressed_slots {
                            self.send_removed(slot, q);
                        }
                    });
                }
            }
            return None;
        }
        #[cfg(target_os = "macos")]
        self.sc26.set_puck_slots(self.apple_puck_slots());
        let mut used_buf = [0u8; MAX_PADS];
        let mut used_len = 0;
        for pad in &self.pads {
            #[cfg(target_os = "macos")]
            if pad.apple_puck {
                continue;
            }
            if !pad.is_steam_virtual() && used_len < MAX_PADS {
                used_buf[used_len] = pad.index;
                used_len += 1;
            }
        }
        let before_scan = self.sc26.count();
        let force_scan = std::mem::take(&mut self.sc26_rescan);
        let (scan_removed, scan_removed_indices, scan_cancelled) = self.sc26.scan_ex(
            &self.arbitration,
            &used_buf[..used_len],
            self.one_player,
            self.controller_limit(),
            force_scan,
        );
        self.sc26.probe_needed();
        let mut suppressed_slots = Vec::new();
        #[cfg(target_os = "macos")]
        self.evict_duplicate_pads(&mut with_queue, &mut suppressed_slots);
        #[cfg(not(target_os = "macos"))]
        self.evict_steam_virtual_gamepads(&mut with_queue, &mut suppressed_slots);
        if !scan_removed_indices.is_empty() || self.sc26.count() != before_scan {
            self.assign_slots();
        }
        // An intervening assignment resets the scan context. A Puck may still link on
        // the first input report below and must be able to replace its Apple slot.
        #[cfg(target_os = "macos")]
        self.sc26.set_puck_slots(self.apple_puck_slots());
        let before_drain = self.sc26.count();
        let radial = std::mem::take(&mut self.sc26_radial);
        let mut drained = self.sc26.drain_for_stream(
            self.motion,
            !send_live,
            if send_live && local_actions {
                radial
            } else {
                Default::default()
            },
        );
        if was_away {
            // These reports may still be from before Steam's menu closed.
            self.sc26.leave_out_all(&mut drained);
        }
        let after_drain = self.sc26.count();
        let drain_removed_any = after_drain < before_drain || !drained.removed_slots.is_empty();
        #[cfg(target_os = "macos")]
        self.evict_duplicate_pads(&mut with_queue, &mut suppressed_slots);
        #[cfg(not(target_os = "macos"))]
        self.evict_steam_virtual_gamepads(&mut with_queue, &mut suppressed_slots);
        if drained.linked_any || after_drain > before_drain {
            self.assign_slots();
        }
        if !scan_cancelled.is_empty() {
            drained.cancelled_touches.extend(scan_cancelled);
        }
        for idx in scan_removed_indices {
            self.push_sc26_event(synth_removed_event(sc26_joystick_id(idx)));
        }
        for ev in std::mem::take(&mut drained.local_events) {
            self.push_sc26_event(ev);
        }
        if send_live {
            self.sc26_pointer_events.clear();
        } else {
            for ev in std::mem::take(&mut drained.local_pointer) {
                self.push_sc26_pointer_event(ev);
            }
        }

        let mut action = None;
        if send_live {
            // Before Guide hold, shortcut handling and mapping. A different button mapped to
            // Guide can still reach the PC. Local navigation reports are separate.
            #[cfg(target_os = "linux")]
            if self.local_steam_buttons {
                for event in &mut drained.events {
                    if let Sc26QueuedEvent::Input { decoded, .. } = event {
                        decoded.buttons &= !(button::SPECIAL | button::MISC);
                    }
                }
            }
            if local_actions {
                action = self.apply_sc26_live_chords(&mut drained);
            } else {
                self.off_sc26_shortcuts(&drained);
                self.sync_sc26_unfocused_chords(&mut drained);
            }
        }

        let needs_announce = send_live && self.sc26.has_unannounced();
        if !scan_removed.is_empty()
            || !suppressed_slots.is_empty()
            || drained.has_host_work(send_live)
            || needs_announce
        {
            let mask = self.active_mask();
            let motion = self.motion;
            let forced_ctype = self.sc26.forced_ctype();
            let mut drained = Some(drained);
            with_queue(&mut |q| {
                for &slot in &scan_removed {
                    self.send_removed(slot, q);
                }
                for &slot in &suppressed_slots {
                    // A newly linked SC26 may already own `slot` in `self.active_mask()`; clear
                    // its bit when announcing the evicted 28de:11ff removal so the host tears down
                    // the old virtual pad before `sc26.announce_new` re-announces `slot` as Steam.
                    if u16::from(slot) < u16::from(self.controller_limit()) {
                        let cleared_mask = mask & !(1u16 << slot);
                        if let Some(pad) = self.sent_as(u16::from(slot)).find(|pad| pad.announced) {
                            send_state(pad, self.peers(pad.id, q.controller_identity()), mask, q);
                        } else {
                            let _ = q.send_controller(
                                u16::from(slot),
                                cleared_mask,
                                0,
                                0,
                                0,
                                (0, 0),
                                (0, 0),
                            );
                        }
                    }
                }
                if needs_announce {
                    self.sc26.announce_new(mask, motion, q);
                    if self.one_player {
                        self.send_removed(0, q);
                    }
                }
                if let Some(pending) = drained.take() {
                    let sdl = self.sdl_reports(q.controller_identity());
                    let poll_removed = Sc26Manager::flush_combined(
                        pending,
                        mask,
                        motion,
                        forced_ctype,
                        send_live,
                        q,
                        |i, report| self.sc26.share_report(i, report, sdl),
                    );
                    for slot in poll_removed {
                        self.send_removed(slot, q);
                    }
                }
            });
        }
        if drain_removed_any {
            self.assign_slots();
        }
        action
    }

    #[cfg(not(target_os = "macos"))]
    fn evict_steam_virtual_gamepads(
        &mut self,
        with_queue: &mut impl FnMut(&mut dyn FnMut(&mut InputQueue)),
        suppressed: &mut Vec<u8>,
    ) {
        if !self.suppresses_steam_virtual_gamepad() {
            return;
        }
        let virtual_ids: Vec<SDL_JoystickID> = self
            .pads
            .iter()
            .filter(|p| p.is_steam_virtual())
            .map(|p| p.id)
            .collect();
        for id in virtual_ids {
            eprintln!(
                "nightjar: controller {}: closing duplicate Steam Virtual Gamepad (28de:11ff) while physical Steam Controller HID is active",
                id.0
            );
            with_queue(&mut |q| self.release_mouse(id, q));
            if let Some(slot) = self.removed(id) {
                suppressed.push(slot);
            }
        }
    }

    #[cfg(target_os = "macos")]
    /// The slots of Apple's copies of a Puck, which only a Puck's controller may take over.
    fn apple_puck_slots(&self) -> [bool; MAX_PADS] {
        let mut slots = [false; MAX_PADS];
        for pad in self.pads.iter().filter(|pad| pad.apple_puck) {
            if let Some(slot) = slots.get_mut(usize::from(pad.index)) {
                *slot = true;
            }
        }
        slots
    }

    /// Closes the SDL pads that are a directly read Steam Controller (2026) a second time: Steam's
    /// virtual gamepad and Apple's copy of a Puck. The slots the PC knew them by go to `suppressed`.
    #[cfg(target_os = "macos")]
    fn evict_duplicate_pads(
        &mut self,
        with_queue: &mut impl FnMut(&mut dyn FnMut(&mut InputQueue)),
        suppressed: &mut Vec<u8>,
    ) {
        let steam = self.suppresses_steam_virtual_gamepad();
        let puck = self.direct_puck_linked();
        if !steam && !puck {
            return;
        }
        let duplicates: Vec<(SDL_JoystickID, bool)> = self
            .pads
            .iter()
            .filter(|p| (steam && p.is_steam_virtual()) || (puck && p.apple_puck))
            .map(|p| (p.id, p.apple_puck))
            .collect();
        if duplicates.is_empty() {
            return;
        }
        self.apple_puck.removing_duplicates = true;
        for (id, apple_puck) in duplicates {
            let what = if apple_puck {
                "Apple's copy of the Steam Controller Puck"
            } else {
                "duplicate Steam Virtual Gamepad (28de:11ff)"
            };
            eprintln!(
                "nightjar: controller {}: closing {what} while physical Steam Controller HID is active",
                id.0
            );
            with_queue(&mut |q| self.release_mouse(id, q));
            if let Some(slot) = self.removed(id) {
                suppressed.push(slot);
            }
            if apple_puck {
                self.hold_apple_puck(id);
                // Clear navigation repeat held by the SDL copy before the handover.
                self.push_sc26_event(synth_removed_event(id));
            }
        }
        self.apple_puck.removing_duplicates = false;
        // Once for all: a duplicate still open would push a direct controller out of its slot.
        self.assign_slots();
    }

    fn push_sc26_event(&mut self, event: SDL_Event) {
        const MAX_QUEUED: usize = 128;
        if self.sc26_events.len() >= MAX_QUEUED {
            self.sc26_events
                .drain(..self.sc26_events.len() + 1 - MAX_QUEUED);
        }
        self.sc26_events.push(event);
    }

    fn push_sc26_pointer_event(&mut self, event: crate::steam_controller_2026::Sc26PointerEvent) {
        use crate::steam_controller_2026::Sc26PointerEvent;
        const MAX_QUEUED: usize = 64;
        if let Sc26PointerEvent::Move { dx, dy } = event
            && let Some(Sc26PointerEvent::Move {
                dx: prev_dx,
                dy: prev_dy,
            }) = self.sc26_pointer_events.last_mut()
        {
            *prev_dx += dx;
            *prev_dy += dy;
            return;
        }
        if self.sc26_pointer_events.len() >= MAX_QUEUED {
            self.sc26_pointer_events
                .drain(..self.sc26_pointer_events.len() + 1 - MAX_QUEUED);
        }
        self.sc26_pointer_events.push(event);
    }

    fn sync_sc26_unfocused_chords(
        &mut self,
        drained: &mut crate::steam_controller_2026::Sc26Drained,
    ) {
        let back_opens_menu = self.back_opens_menu;
        let back_as_guide = self.back_as_guide && !back_opens_menu;
        let back_bit = 1u32 << SDL_GAMEPAD_BUTTON_BACK.0;
        for ev in &mut drained.events {
            let Sc26QueuedEvent::Input {
                index,
                decoded,
                radial_tap,
                ..
            } = ev
            else {
                continue;
            };
            let Some(c) = self.sc26.find_by_index_mut(*index) else {
                continue;
            };
            let sdl_buttons = moonlight_buttons_to_sdl_mask(decoded.buttons);
            c.chord.prev_live_buttons = sdl_buttons;
            c.chord.raw_buttons = if back_opens_menu {
                sdl_buttons & !back_bit
            } else {
                sdl_buttons
            };
            c.chord.back_waiting = false;
            if !matches!(c.chord.guide, Guide::Tapped(_)) {
                c.chord.guide = Guide::Up;
            }
            if back_opens_menu {
                decoded.buttons &= !button::BACK;
            }
            decoded.buttons = c.chord.visible_buttons(decoded.buttons);
            if back_as_guide && (decoded.buttons & button::BACK) != 0 {
                decoded.buttons = (decoded.buttons & !button::BACK) | button::SPECIAL;
            }
            if matches!(c.chord.guide, Guide::Tapped(_)) {
                c.chord.raw_buttons |= c.chord.guide_bit;
                let tapped = if back_as_guide && c.chord.guide_bit == back_bit {
                    button::SPECIAL
                } else {
                    sdl_button_bit_to_moonlight(c.chord.guide_bit)
                };
                decoded.buttons |= tapped;
            }
            decoded.buttons |= *radial_tap;
            c.map_input(decoded);
        }
    }

    /// Without focus no combo runs; what one hid stays hidden until it is let go.
    fn off_sc26_shortcuts(&mut self, drained: &crate::steam_controller_2026::Sc26Drained) {
        for ev in &drained.events {
            if let Sc26QueuedEvent::Input { index, decoded, .. } = ev
                && let Some(c) = self.sc26.find_by_index_mut(*index)
            {
                let sdl = moonlight_buttons_to_sdl_mask(decoded.buttons);
                if let Some(gate) = &mut c.chord.combo_gate {
                    gate.off(nightjar_policy::controller::pad_combo::sdl_mask_to_moonlight(sdl));
                }
                if let Some(gate) = &mut c.chord.shortcut_gate {
                    gate.off(sdl);
                }
            }
        }
    }

    fn apply_sc26_live_chords(
        &mut self,
        drained: &mut crate::steam_controller_2026::Sc26Drained,
    ) -> Option<Action> {
        let back_opens_menu = self.back_opens_menu;
        let back_as_guide = self.back_as_guide && !back_opens_menu;
        let guide_hold = self.guide_hold;
        let quit = quit_mask(self.quit_combo);
        let menu_combo = super::menu_combo_mask(self.menu_combo, self.quit_combo);
        let menu_also = super::menu_also_mask(self.menu_combo, self.quit_combo);
        let now = std::time::Instant::now();
        let mut action = None;
        let rules = self.shortcut_rules(true);
        // Reports a passed-on Select needs before the one it was in, by that one's place.
        let mut leading = Vec::new();

        for (place, ev) in drained.events.iter_mut().enumerate() {
            let Sc26QueuedEvent::Input {
                connect_as,
                index,
                slot,
                decoded,
                radial_tap,
                touches,
                send_accel,
                send_gyro,
            } = ev
            else {
                continue;
            };
            let Some(c) = self.sc26.find_by_index_mut(*index) else {
                continue;
            };
            let sdl_buttons = moonlight_buttons_to_sdl_mask(decoded.buttons);
            super::pad::watch(&mut c.chord.shortcut_gate, rules, c.chord.prev_live_buttons);
            if !self.button_combos.is_empty() && c.chord.combo_gate.is_none() {
                c.chord.combo_gate = Some(nightjar_policy::controller::pad_combo::Gate::holding(
                    nightjar_policy::controller::pad_combo::sdl_mask_to_moonlight(
                        c.chord.prev_live_buttons,
                    ),
                ));
            }
            let prev_live_sdl = c.chord.prev_live_buttons;
            let changed = sdl_buttons ^ prev_live_sdl;
            c.chord.prev_live_buttons = sdl_buttons;
            let triggers = (decoded.left_trigger, decoded.right_trigger);
            let old_triggers = std::mem::replace(&mut c.chord.prev_triggers, triggers);

            let mut tapped_bit = 0u32;
            let mut neutralize = false;
            if changed != 0 {
                let back_idx = SDL_GAMEPAD_BUTTON_BACK.0 as usize;
                let released = changed & !sdl_buttons;
                let pressed = changed & sdl_buttons;

                // Apply button releases before presses so simultaneous release+press transitions
                // in one HID report (e.g. LB+RB+Back -> LB+RB+Start) never transiently combine
                // released and newly pressed buttons into a phantom quit/menu chord.
                for bit in 0..BUTTON_MAP.len() {
                    let flag = 1u32 << bit;
                    if released & flag == 0 {
                        continue;
                    }
                    let is_guide = bit as i32 == SDL_GAMEPAD_BUTTON_GUIDE.0
                        || (back_as_guide && bit as i32 == SDL_GAMEPAD_BUTTON_BACK.0);
                    if guide_hold.is_some() && is_guide {
                        match c.chord.guide {
                            Guide::Held(_) => {
                                c.chord.raw_buttons |= flag;
                                c.chord.guide_bit = flag;
                                c.chord.guide = Guide::Tapped(now);
                                tapped_bit |= flag;
                                continue;
                            }
                            Guide::Opened | Guide::Tapped(_) => {
                                if c.chord.guide == Guide::Opened {
                                    c.chord.guide = Guide::Up;
                                }
                                continue;
                            }
                            Guide::Up | Guide::Passed => c.chord.guide = Guide::Up,
                        }
                    }

                    if back_opens_menu && bit as i32 == SDL_GAMEPAD_BUTTON_BACK.0 {
                        if std::mem::take(&mut c.chord.back_waiting) {
                            action = Some(Action::Menu);
                        }
                        continue;
                    }
                    c.chord.raw_buttons &= !flag;
                }

                // Process non-Back presses before Back so simultaneous HID presses (e.g.
                // Start+Back+LB+RB arriving in one 1 ms report while back_opens_menu is enabled)
                // see the full non-Back held state before evaluating Back.
                let press_order = (0..BUTTON_MAP.len())
                    .filter(|&b| b != back_idx)
                    .chain(std::iter::once(back_idx));
                for bit in press_order {
                    let flag = 1u32 << bit;
                    if pressed & flag == 0 {
                        continue;
                    }
                    let is_guide = bit as i32 == SDL_GAMEPAD_BUTTON_GUIDE.0
                        || (back_as_guide && bit as i32 == SDL_GAMEPAD_BUTTON_BACK.0);
                    if guide_hold.is_some() && is_guide {
                        if matches!(c.chord.guide, Guide::Tapped(_)) {
                            c.chord.raw_buttons &= !c.chord.guide_bit;
                        }
                        if c.chord.raw_buttons != 0 {
                            c.chord.guide = Guide::Passed;
                        } else {
                            c.chord.guide = Guide::Held(now);
                            c.chord.guide_bit = flag;
                            continue;
                        }
                    } else if matches!(c.chord.guide, Guide::Held(_)) {
                        c.chord.raw_buttons |= c.chord.guide_bit;
                        c.chord.guide = Guide::Passed;
                    }

                    if back_opens_menu && bit as i32 == SDL_GAMEPAD_BUTTON_BACK.0 {
                        let physical_raw = c.chord.raw_buttons & sdl_buttons;
                        let held = physical_raw | flag;
                        if held != quit && held != menu_combo && held != menu_also {
                            c.chord.back_waiting = physical_raw != 0
                                && ((held & !quit) == 0 || super::waits_for(held, menu_also));
                            if !c.chord.back_waiting {
                                action = Some(Action::Menu);
                            }
                            continue;
                        }
                        c.chord.back_waiting = true;
                    } else {
                        c.chord.raw_buttons |= flag;
                    }
                }

                // Evaluate completed chords once against the physically held buttons of this
                // report (intersecting with `sdl_buttons` so synthetic `Guide::Tapped` bits from
                // a just-released Guide/Back-as-Guide button never complete a Quit/Menu chord).
                if pressed != 0 {
                    let held = (c.chord.raw_buttons
                        | if c.chord.back_waiting {
                            1u32 << SDL_GAMEPAD_BUTTON_BACK.0
                        } else {
                            0
                        })
                        & sdl_buttons;
                    if held != 0 && (held == quit || held == menu_combo || held == menu_also) {
                        action = Some(if held == quit {
                            Action::Quit
                        } else {
                            Action::Menu
                        });
                        c.chord.raw_buttons = 0;
                        c.chord.back_waiting = false;
                        c.chord.guide = Guide::Up;
                        neutralize = true;
                    }
                }
            }

            if neutralize {
                c.chord.pause_shortcuts();
                drained
                    .cancelled_touches
                    .extend(c.take_cancelled_contacts());
                *decoded = Default::default();
                *touches = [None, None];
                *send_accel = false;
                *send_gyro = false;
            } else {
                if back_opens_menu {
                    decoded.buttons &= !button::BACK;
                }
                if back_as_guide && (decoded.buttons & button::BACK) != 0 {
                    decoded.buttons = (decoded.buttons & !button::BACK) | button::SPECIAL;
                }
                if matches!(c.chord.guide, Guide::Held(_) | Guide::Opened) {
                    let suppressed = if back_as_guide
                        && c.chord.guide_bit == (1u32 << SDL_GAMEPAD_BUTTON_BACK.0)
                    {
                        button::SPECIAL | button::BACK
                    } else {
                        sdl_button_bit_to_moonlight(c.chord.guide_bit)
                    };
                    decoded.buttons &= !suppressed;
                }
                if tapped_bit != 0 || matches!(c.chord.guide, Guide::Tapped(_)) {
                    let tapped = if back_as_guide
                        && c.chord.guide_bit == (1u32 << SDL_GAMEPAD_BUTTON_BACK.0)
                    {
                        button::SPECIAL
                    } else {
                        sdl_button_bit_to_moonlight(c.chord.guide_bit)
                    };
                    decoded.buttons |= tapped;
                }
                // Step button combinations on the post-escape-shortcut Moonlight button mask (after
                // `back_opens_menu` and held `Guide` stripping) so stripped buttons never leak via tap.
                let post_escape_ml = decoded.buttons & !*radial_tap;
                let post_escape_sdl = moonlight_buttons_to_sdl_mask(post_escape_ml);
                let mut combo_sdl = post_escape_sdl;
                let mut combo_injected = 0u32;
                let ms = nightjar_policy::controller::pad_combo::gate_ms(now);
                let pulled = trigger_pulled(old_triggers.0, triggers.0)
                    || trigger_pulled(old_triggers.1, triggers.1);
                if let Some(gate) = &mut c.chord.combo_gate {
                    let mut prev_ml =
                        nightjar_policy::controller::pad_combo::sdl_mask_to_moonlight(
                            prev_live_sdl,
                        );
                    #[cfg(target_os = "linux")]
                    if self.local_steam_buttons {
                        prev_ml &= !(button::SPECIAL | button::MISC);
                    }
                    if self.back_opens_menu {
                        prev_ml &= !button::BACK;
                    }
                    let passed = (rules.here && pulled && gate.pass_on(&self.button_combos, ms))
                        .then(|| gate.output(prev_ml));
                    let step = if rules.here {
                        gate.step(post_escape_ml, &self.button_combos, ms)
                    } else {
                        gate.off(post_escape_ml);
                        Default::default()
                    };
                    let current = gate.output(post_escape_ml);
                    // Emit both `passed` and `step.before` in order when both occurred in one report,
                    // routing each leading report through `shortcut_gate` too so Select never leaks.
                    for before in [passed, step.before].into_iter().flatten() {
                        let before_sdl =
                            nightjar_policy::controller::pad_combo::moonlight_mask_to_sdl(
                                before.physical,
                            );
                        let sc_leads = if let Some(sc_gate) = &mut c.chord.shortcut_gate {
                            let sc_step = if rules.here {
                                sc_gate.step(before_sdl, rules.assigned, ms)
                            } else {
                                sc_gate.off(before_sdl);
                                Default::default()
                            };
                            if let Some(combo) = sc_step.fired {
                                action = Some(Action::Shortcut(combo));
                            }
                            [sc_step.before, Some(sc_gate.visible(before_sdl))]
                        } else {
                            [Some(before_sdl), None]
                        };
                        for sdl_mask in sc_leads.into_iter().flatten() {
                            let mut first = *decoded;
                            (first.left_trigger, first.right_trigger) = old_triggers;
                            first.buttons =
                                with_sdl_buttons(first.buttons, post_escape_sdl, sdl_mask);
                            first.buttons |= *radial_tap;
                            c.map_input(&mut first);
                            first.buttons |= before.injected;
                            leading.push((
                                place,
                                Sc26QueuedEvent::Input {
                                    connect_as: *connect_as,
                                    index: *index,
                                    slot: *slot,
                                    decoded: first,
                                    radial_tap: 0,
                                    touches: [None, None],
                                    send_accel: false,
                                    send_gyro: false,
                                },
                            ));
                        }
                    }
                    combo_sdl = nightjar_policy::controller::pad_combo::moonlight_mask_to_sdl(
                        current.physical,
                    );
                    combo_injected = current.injected;
                    decoded.buttons = with_sdl_buttons(decoded.buttons, post_escape_sdl, combo_sdl);
                }
                if let Some(gate) = &mut c.chord.shortcut_gate {
                    let passed = (rules.here && pulled && gate.pass_on(ms))
                        .then(|| gate.visible(combo_sdl & !changed));
                    let step = if rules.here {
                        gate.step(combo_sdl, rules.assigned, ms)
                    } else {
                        gate.off(combo_sdl);
                        Default::default()
                    };
                    let visible = gate.visible(combo_sdl);
                    for before in [passed, step.before].into_iter().flatten() {
                        let mut first = *decoded;
                        (first.left_trigger, first.right_trigger) = old_triggers;
                        first.buttons = with_sdl_buttons(first.buttons, combo_sdl, before);
                        first.buttons |= *radial_tap;
                        c.map_input(&mut first);
                        first.buttons |= combo_injected;
                        leading.push((
                            place,
                            Sc26QueuedEvent::Input {
                                connect_as: *connect_as,
                                index: *index,
                                slot: *slot,
                                decoded: first,
                                radial_tap: 0,
                                touches: [None, None],
                                send_accel: false,
                                send_gyro: false,
                            },
                        ));
                    }
                    decoded.buttons = with_sdl_buttons(decoded.buttons, combo_sdl, visible);
                    if let Some(combo) = step.fired {
                        action = Some(Action::Shortcut(combo));
                    }
                }
                decoded.buttons |= *radial_tap;
                c.map_input(decoded);
                decoded.buttons |= combo_injected;
            }
        }
        for (place, first) in leading.into_iter().rev() {
            drained.events.insert(place, first);
        }
        action
    }

    /// Routes host `0x5504` (`SteamHaptic`) directly to matching SC26 hardware.
    pub fn steam_haptic(&mut self, haptic: &rubylight_protocol::steam_controller::SteamHaptic) {
        if self.rumble_feel.is_off() {
            return;
        }
        let _ = self.sc26.handle_haptic(haptic);
    }

    /// Routes host `0x5505` (`SteamSettings`) directly to matching SC26 hardware.
    pub fn steam_settings(
        &mut self,
        settings: &rubylight_protocol::steam_controller::SteamSettings,
    ) {
        let _ = self.sc26.handle_settings(settings);
    }

    /// The host forgets gamepad `index` ([`Self::removed`]): a neutral state with it out of the
    /// mask. With One player another controller still sent as it sends its own state instead, and
    /// player 1 stays in the mask.
    pub fn send_removed(&self, index: u8, queue: &mut InputQueue) {
        // A controller the host had no slot for was never announced: there is nothing to forget.
        if u16::from(index) >= u16::from(self.controller_limit()) {
            return;
        }
        let mask = self.active_mask();
        if let Some(pad) = self.sent_as(u16::from(index)).find(|pad| pad.announced) {
            send_state(
                pad,
                self.peers(pad.id, queue.controller_identity()),
                mask,
                queue,
            );
            return;
        }
        let report = if self.one_player {
            self.sc26.combined(Report::default())
        } else {
            Report::default()
        };
        let _ = queue.send_controller(
            u16::from(index),
            mask,
            report.buttons,
            report.lt,
            report.rt,
            report.ls,
            report.rs,
        );
    }

    /// Rumble from the host for gamepad `index`, on every controller sent as it; motor speeds 0-65535.
    pub fn rumble(&self, index: u16, low: u16, high: u16) {
        use nightjar_policy::rumble::shape;
        // A zero always reaches the motors, even with vibration turned off mid-rumble.
        if self.rumble_feel.is_off() && (low != 0 || high != 0) {
            return;
        }
        self.sc26.rumble(
            Some(index),
            shape(low, self.rumble_feel),
            shape(high, self.rumble_feel),
        );
        for pad in self.sent_as(index) {
            if pad.audio.as_ref().is_some_and(|audio| audio.active())
                || pad.bt_audio.as_ref().is_some_and(|bt| bt.active())
            {
                continue;
            }
            let (low, high) = (shape(low, self.rumble_feel), shape(high, self.rumble_feel));
            // SAFETY: an open gamepad. The host sends 0 to stop before the time is up.
            let sdl = || unsafe {
                SDL_RumbleGamepad(pad.handle, low, high, HOST_RUMBLE_MS);
            };
            #[cfg(any(windows, test))]
            if let Some(motors) = &pad.trigger_motors {
                motors.grips(low, high, sdl);
                continue;
            }
            sdl();
        }
    }

    pub fn rumble_triggers(&self, index: u16, left: u16, right: u16) {
        use nightjar_policy::rumble::shape;
        if self.rumble_feel.is_off() && (left != 0 || right != 0) {
            return;
        }
        for pad in self.sent_as(index) {
            // SAFETY: an open gamepad.
            unsafe {
                SDL_RumbleGamepadTriggers(
                    pad.handle,
                    shape(left, self.rumble_feel),
                    shape(right, self.rumble_feel),
                    HOST_RUMBLE_MS,
                )
            };
            #[cfg(any(windows, test))]
            if let Some(motors) = &pad.trigger_motors {
                motors.triggers(
                    shape(left, self.rumble_feel),
                    shape(right, self.rumble_feel),
                );
            }
        }
    }

    /// Stops local rumble and trigger rumble across every open pad (e.g. when Quick Suspend pauses).
    pub fn stop_rumble(&self) {
        self.feedback_suppressed.set(true);
        self.sc26.rumble(None, 0, 0);
        for pad in &self.pads {
            still(pad);
        }
    }

    /// A short pulse on one controller, so the player holding it feels it arrive on a split
    /// screen side. Nothing with rumble turned off.
    pub fn rumble_hello(&self, id: SDL_JoystickID) {
        if self.rumble_feel.is_off() {
            return;
        }
        if let Some(pad) = self.pads.iter().find(|p| p.id == id) {
            // SAFETY: an open gamepad.
            unsafe { SDL_RumbleGamepad(pad.handle, 0x5000, 0x5000, 150) };
        }
    }

    /// Short, bounded hardware rumble pulse duration for Controller Studio's Rumble Test button.
    pub const STUDIO_RUMBLE_TEST_MS: u32 = 220;

    /// Returns a snapshot map of `pad.key -> rumble_supported` for connected controllers so
    /// Controller Studio can label unsupported controllers while still playing the visual wave.
    pub fn rumble_support_map(&self) -> std::collections::BTreeMap<String, bool> {
        let mut map = std::collections::BTreeMap::new();
        for pad in &self.pads {
            map.insert(pad.key.clone(), pad.rumble_supported());
        }
        for entry in self.sc26.pad_entries() {
            map.entry(entry.key).or_insert(true);
        }
        map
    }

    /// Sends a short, bounded hardware rumble pulse (`STUDIO_RUMBLE_TEST_MS`) to the selected
    /// connected controller (strictly matching `pad_key` when `Some`, or the first connected pad
    /// when `None`), shaped by `feel`. Returns `true` when SDL accepted the rumble command,
    /// `false` when no matching controller exists or the controller does not support rumble.
    /// A directly opened Steam Controller (2026) gets the pulse from its own worker.
    pub fn test_rumble_pad(
        &mut self,
        pad_key: Option<&str>,
        feel: nightjar_policy::rumble::RumbleFeel,
    ) -> bool {
        use nightjar_policy::rumble::shape;
        let pad = match pad_key {
            Some(key) => self.pads.iter_mut().find(|p| p.key == key),
            None => self.pads.first_mut(),
        };
        let low = shape(0x7000, feel);
        let high = shape(0xB000, feel);
        let Some(pad) = pad else {
            let lasts = std::time::Duration::from_millis(Self::STUDIO_RUMBLE_TEST_MS.into());
            return self.sc26.rumble_pulse(pad_key, low, high, lasts);
        };
        if !pad.rumble_supported() {
            return false;
        }
        // SAFETY: `pad.handle` is an open gamepad on the UI thread; pulse is strictly bounded.
        let ok = unsafe { SDL_RumbleGamepad(pad.handle, low, high, Self::STUDIO_RUMBLE_TEST_MS) };
        if !ok {
            pad.rumble_failed = true;
        }
        ok
    }

    pub fn set_led(&self, index: u16, r: u8, g: u8, b: u8) {
        if self.sent_as(index).next().is_some() {
            self.remember(index, |asked| asked.light = Some([r, g, b]));
        }
        for pad in self.sent_as(index) {
            set_pad_light(pad, r, g, b);
            pad.game_light.set(true);
        }
    }

    pub fn adaptive_triggers(
        &self,
        index: u16,
        flags: u8,
        type_left: u8,
        type_right: u8,
        left: &[u8; 10],
        right: &[u8; 10],
    ) {
        // One that arrives after the unplug is not for the next controller in that place.
        if self.sent_as(index).next().is_none() {
            return;
        }
        self.remember_trigger_effect(index, flags, type_left, type_right, left, right);
        if self.feedback_suppressed.get() {
            return;
        }
        for pad in self.sent_as(index) {
            send_trigger_effect(pad, flags, type_left, type_right, left, right);
        }
    }

    /// Keeps the last effect of each trigger separately; a message may carry only one side.
    fn remember_trigger_effect(
        &self,
        index: u16,
        flags: u8,
        type_left: u8,
        type_right: u8,
        left: &[u8; 10],
        right: &[u8; 10],
    ) {
        let mut memory = self.trigger_memory.borrow_mut();
        let Some(slot) = memory.0.get_mut(usize::from(index)) else {
            return;
        };
        if flags & ADAPTIVE_TRIGGER_LEFT != 0 {
            slot.left = Some(super::TriggerSide {
                mode: type_left,
                params: *left,
            });
        }
        if flags & ADAPTIVE_TRIGGER_RIGHT != 0 {
            slot.right = Some(super::TriggerSide {
                mode: type_right,
                params: *right,
            });
        }
    }

    /// Sends the remembered trigger effects again when feedback is allowed once more.
    pub(super) fn replay_trigger_effects(&self) {
        let memory = self.trigger_memory.borrow();
        let empty = [0u8; 10];
        for (index, triggers) in memory.0.iter().enumerate() {
            let flags = (if triggers.left.is_some() {
                ADAPTIVE_TRIGGER_LEFT
            } else {
                0
            }) | (if triggers.right.is_some() {
                ADAPTIVE_TRIGGER_RIGHT
            } else {
                0
            });
            if flags == 0 {
                continue;
            }
            let (type_left, left) = match &triggers.left {
                Some(side) => (side.mode, &side.params),
                None => (0x05, &empty),
            };
            let (type_right, right) = match &triggers.right {
                Some(side) => (side.mode, &side.params),
                None => (0x05, &empty),
            };
            let Ok(index) = u16::try_from(index) else {
                continue;
            };
            for pad in self.sent_as(index) {
                send_trigger_effect(pad, flags, type_left, type_right, left, right);
            }
        }
    }

    /// The host wants motion data from gamepad `index` (rate 0 stops it), from every controller
    /// sent as it.
    pub fn set_motion(
        &mut self,
        index: u16,
        kind: u8,
        rate_hz: u16,
        input: Option<&nightjar_core::session::InputHandle>,
    ) {
        if let Some(sensor) = [motion_type::ACCEL, motion_type::GYRO]
            .iter()
            .position(|known| *known == kind)
        {
            self.remember(index, |asked| asked.motion[sensor] = rate_hz);
        }
        if !self.motion {
            self.sc26.set_motion(index, kind, 0, false);
            return;
        }
        self.sc26.set_motion(index, kind, rate_hz, self.motion);
        let (sensor, slot, label) = match kind {
            motion_type::ACCEL => (SDL_SENSOR_ACCEL, 0usize, "accel"),
            motion_type::GYRO => (SDL_SENSOR_GYRO, 1usize, "gyro"),
            _ => return,
        };
        let pad_indices: Vec<usize> = self
            .pads
            .iter()
            .enumerate()
            .filter_map(|(i, pad)| (u16::from(pad.sent_as) == index).then_some(i))
            .collect();
        let forced_ctype = self.forced_ctype;
        for idx in pad_indices {
            let on = rate_hz != 0 && self.pads[idx].accepts_motion_request_for(forced_ctype);
            let wanted_rate = if on { rate_hz } else { 0 };
            if self.pads[idx].deck_imu.is_none() && self.request_deck_motion(idx, slot, wanted_rate)
            {
                continue;
            }
            let pad = &mut self.pads[idx];
            if let Some(deck_imu) = &mut pad.deck_imu {
                // A grip had the Deck read while the search runs: its end must not bring back the old rate.
                if let Some(search) = &mut self.deck_search {
                    search.update_rate(pad.id, slot, wanted_rate);
                }
                if on {
                    deck_imu.set_host_requested(true);
                }
                deck_imu.set_rate(kind, wanted_rate, input);
                pad.motion_rates[slot].set(wanted_rate);
                continue;
            }
            // SAFETY: an open gamepad.
            unsafe {
                if !SDL_GamepadHasSensor(pad.handle, sensor) {
                    pad.motion_rates[slot].set(0);
                    continue;
                }
                let already = SDL_GamepadSensorEnabled(pad.handle, sensor);
                if !should_apply_motion_rate(pad.motion_rates[slot].get(), wanted_rate, already, on)
                {
                    continue;
                }
                // Nightjar #177: if a Bluetooth controller missed its initial enhanced-mode report
                // right on arrival, SDL3 can still report the sensor enabled and treat another
                // `true` call as a no-op; cycling `false -> true` forces SDL to resend it once per
                // rate transition.
                if should_cycle_sensor(on, already) {
                    let _ = SDL_SetGamepadSensorEnabled(pad.handle, sensor, false);
                }
                if !SDL_SetGamepadSensorEnabled(pad.handle, sensor, on) {
                    eprintln!(
                        "nightjar: gamepad {} ({}) {label} sensor ({rate_hz} Hz, on={on}) failed: {}",
                        pad.sent_as,
                        pad.name,
                        crate::sdl::error()
                    );
                } else {
                    pad.motion_rates[slot].set(wanted_rate);
                }
            }
        }
    }

    /// Stops every motor and sensor and gives the lights back (stream end).
    pub fn reset(&mut self) {
        self.deck_search = None;
        for pad in &self.pads {
            send_trigger_effect(pad, 0x0C, 0x05, 0x05, &[0; 10], &[0; 10]);
        }
        for pad in &mut self.pads {
            if let Some(audio) = pad.audio.take() {
                audio.reset(pad.handle);
            }
            pad.bt_audio = None;
            if let Some(deck_imu) = &mut pad.deck_imu {
                deck_imu.stop();
                if deck_imu.is_host_requested()
                    && !super::steam_deck_imu::wants_steam_deck_motion(pad.mapping.connect_as)
                {
                    if super::steam_deck_imu::remapped_grips(&pad.mapping) != 0 {
                        deck_imu.set_host_requested(false);
                    } else {
                        pad.deck_imu = None;
                    }
                }
            }
            // SAFETY: open gamepads.
            unsafe {
                SDL_RumbleGamepad(pad.handle, 0, 0, 0);
                SDL_RumbleGamepadTriggers(pad.handle, 0, 0, 0);
                SDL_SetGamepadSensorEnabled(pad.handle, SDL_SENSOR_ACCEL, false);
                SDL_SetGamepadSensorEnabled(pad.handle, SDL_SENSOR_GYRO, false);
            }
            give_light_back(pad);
            #[cfg(any(windows, test))]
            if let Some(motors) = &pad.trigger_motors {
                motors.still(|| ());
            }
            for rate in &pad.motion_rates {
                rate.set(0);
            }
            pad.announced = false;
            pad.triggers_elsewhere = Default::default();
            pad.buttons = 0;
            pad.lt = 0;
            pad.rt = 0;
            pad.ls = (0, 0);
            pad.rs = (0, 0);
            pad.mouse = crate::controller_mouse::Mouse::default();
            pad.touchpad = crate::controller_mouse::Touchpad::default();
        }
        // The next stream sets its host's ([`Self::set_limit`]) and emulated controller override.
        self.limit = None;
        self.forced_ctype = CTYPE_UNKNOWN;
        self.refused_notice_shown = false;
        self.feedback_suppressed.set(false);
        *self.trigger_memory.borrow_mut() = super::TriggerMemory::default();
        self.asked.take();
        #[cfg(windows)]
        for sp in &mut self.suspended_pads {
            sp.reset_stream_state();
        }
        self.sc26.reset();
        (self.sc26_live, self.sc26_away) = (false, false);
        self.assign_slots();
    }

    pub fn close_all(&mut self) {
        self.close_all_with_resume(|| {
            #[cfg(windows)]
            crate::stream::direct_motion::end_gamepad_subsystem_suspend();
        });
    }

    fn close_all_with_resume(&mut self, resume_suspend: impl FnOnce()) {
        self.forget_opened();
        self.local_outputs.clear();
        #[cfg(windows)]
        {
            self.output_checks = Default::default();
        }
        #[cfg(target_os = "macos")]
        {
            self.release_direct_puck();
            self.apple_puck.held.clear();
            self.apple_puck.gone_since = None;
            self.apple_puck.returned = false;
        }
        self.sc26.shutdown();
        #[cfg(windows)]
        {
            if self.sdl_suspended {
                resume_suspend();
            }
            self.suspended_pads.clear();
            self.sdl_suspended = false;
        }
        #[cfg(not(windows))]
        let _ = resume_suspend;
        for pad in self.pads.drain(..) {
            if let Some(audio) = &pad.audio {
                audio.reset(pad.handle);
            }
            drop(pad.audio);
            // SAFETY: gamepads we opened.
            unsafe { SDL_CloseGamepad(pad.handle) };
        }
    }
}

// SDL's DS5EffectsState_t excludes the USB/Bluetooth report framing and CRC.
#[cfg_attr(
    all(any(target_os = "ios", target_os = "tvos"), not(test)),
    allow(dead_code)
)]
pub(super) fn trigger_effect(
    flags: u8,
    type_left: u8,
    type_right: u8,
    left: &[u8; 10],
    right: &[u8; 10],
) -> [u8; 47] {
    let mut effect = [0; 47];
    effect[0] = flags & 0x0C;
    effect[10] = type_right;
    effect[11..21].copy_from_slice(right);
    effect[21] = type_left;
    effect[22..32].copy_from_slice(left);
    effect
}

/// The host's adaptive trigger effect, on a DualSense.
fn send_trigger_effect(
    pad: &Pad,
    flags: u8,
    type_left: u8,
    type_right: u8,
    left: &[u8; 10],
    right: &[u8; 10],
) {
    // SAFETY: an open gamepad.
    unsafe {
        if SDL_GetGamepadType(pad.handle) == SDL_GAMEPAD_TYPE_PS5 {
            #[cfg(any(target_os = "ios", target_os = "tvos"))]
            for (flag, is_left, mode, bytes) in [
                (0x04, false, type_right, right),
                (0x08, true, type_left, left),
            ] {
                if flags & flag != 0 {
                    let trigger = super::trigger_modes::decode(mode, bytes);
                    let set = crate::ios_bridge::set_trigger(pad.handle, is_left, trigger);
                    super::trigger_modes::log_once(mode, set);
                }
            }
            #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
            {
                let effect = trigger_effect(flags, type_left, type_right, left, right);
                SDL_SendGamepadEffect(pad.handle, effect.as_ptr().cast(), effect.len() as i32);
            }
        }
    }
}

/// A pad's own button word for the host. The C button is a Switch 2 Pro
/// Controller's, and its flag (0x40_0000) is also a Steam Controller's left
/// grip touch, so a host that takes no controller identities gets neither
/// (nightjar#125).
fn pad_host_buttons(buttons: u32, controller_identity: bool) -> u32 {
    host_buttons(buttons, controller_identity)
}

impl Gamepads {
    /// Keep a stable order even when two sticks point opposite ways with equal force.
    pub(super) fn peers(&self, id: SDL_JoystickID, identity: bool) -> Option<[Report; 2]> {
        if !self.one_player {
            return None;
        }
        let i = self.pads.iter().position(|p| p.id == id)?;
        Some([
            sdl_report(&self.pads[..i], identity),
            self.sc26
                .combined(sdl_report(&self.pads[i + 1..], identity)),
        ])
    }

    pub(super) fn sdl_reports(&self, identity: bool) -> Report {
        if !self.one_player {
            return Report::default();
        }
        sdl_report(&self.pads, identity)
    }
}

fn sdl_report(pads: &[Pad], identity: bool) -> Report {
    let mut report = pads
        .iter()
        .filter(|p| p.announced && !p.refused && !p.mouse.active)
        .map(Pad::report)
        .fold(Report::default(), Report::with);
    report.buttons = pad_host_buttons(report.buttons, identity);
    report
}

pub(super) fn send_state(pad: &Pad, peers: Option<[Report; 2]>, mask: u16, queue: &mut InputQueue) {
    let deck_extra = if pad.combo_gate.is_some() {
        0
    } else {
        pad.deck_imu.as_ref().map_or(0, |imu| imu.extra_buttons())
    };
    send_state_with_extra(pad, peers, deck_extra, mask, queue);
}

pub(super) fn send_state_with_extra(
    pad: &Pad,
    peers: Option<[Report; 2]>,
    deck_extra: u32,
    mask: u16,
    queue: &mut InputQueue,
) {
    if pad.refused {
        return;
    }
    let mut report = if pad.mouse.active {
        Report::default()
    } else {
        pad.report_with_extra(deck_extra)
    };
    report.buttons = pad_host_buttons(report.buttons, queue.controller_identity());
    if let Some([before, after]) = peers {
        report = before.with(report).with(after);
    }
    let _ = queue.send_controller(
        u16::from(pad.sent_as),
        mask,
        report.buttons,
        report.lt,
        report.rt,
        report.ls,
        report.rs,
    );
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn describe(pad: &Pad) -> (u8, u32, u16) {
    describe_with(pad, &pad.mapping, false, CTYPE_UNKNOWN)
}

/// What `pad` arrives as with `mapping`: its type, the buttons it sends and its capabilities.
/// `swap` is the Nintendo layout.
pub(super) fn describe_with(
    pad: &Pad,
    mapping: &Mapping,
    swap: bool,
    forced_ctype: u8,
) -> (u8, u32, u16) {
    let sdl = sdl_description(pad, mapping, forced_ctype);
    (sdl.kind, sdl.buttons(mapping, swap), sdl.caps)
}

fn sdl_description(pad: &Pad, mapping: &Mapping, forced_ctype: u8) -> SdlDescription {
    // SAFETY: an open gamepad; read-only queries.
    unsafe {
        let detected = if super::steam_deck_imu::is_steam_deck_pad(pad.usb_id, &pad.name) {
            CTYPE_STEAM
        } else {
            match SDL_GetGamepadType(pad.handle) {
                SDL_GAMEPAD_TYPE_XBOX360 | SDL_GAMEPAD_TYPE_XBOXONE => CTYPE_XBOX,
                SDL_GAMEPAD_TYPE_PS3 | SDL_GAMEPAD_TYPE_PS4 | SDL_GAMEPAD_TYPE_PS5 => CTYPE_PS,
                SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO
                | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT
                | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT
                | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR => CTYPE_NINTENDO,
                _ => CTYPE_UNKNOWN,
            }
        };
        let effective = mapping.effective_connect_as(forced_ctype);
        let kind = mapping.arrival_type_with_override(detected, forced_ctype);
        let has_button = |i: &usize| SDL_GamepadHasButton(pad.handle, SDL_GamepadButton(*i as i32));
        let physical = (0..BUTTON_MAP.len())
            .filter(has_button)
            .fold(0, |all, i| all | 1 << i);
        let props = SDL_GetGamepadProperties(pad.handle);
        let has = |name: *const std::ffi::c_char| SDL_GetBooleanProperty(props, name, false);
        let mut caps = 0u16;
        if pad.plays_pcm() {
            caps |= nightjar_core::control::haptics::CAPABILITY;
        }
        if SDL_GamepadHasAxis(pad.handle, SDL_GAMEPAD_AXIS_LEFT_TRIGGER)
            || SDL_GamepadHasAxis(pad.handle, SDL_GAMEPAD_AXIS_RIGHT_TRIGGER)
        {
            caps |= capability::ANALOG_TRIGGERS;
        }
        if has(SDL_PROP_GAMEPAD_CAP_RUMBLE_BOOLEAN) {
            caps |= capability::RUMBLE;
        }
        if has(SDL_PROP_GAMEPAD_CAP_TRIGGER_RUMBLE_BOOLEAN) {
            caps |= capability::TRIGGER_RUMBLE;
        }
        #[cfg(any(windows, test))]
        if (pad.trigger_motors.as_ref()).is_some_and(|motors| motors.available()) {
            caps |= capability::TRIGGER_RUMBLE;
        }
        if has(SDL_PROP_GAMEPAD_CAP_RGB_LED_BOOLEAN) {
            caps |= capability::RGB_LED;
        }
        let touchpads = SDL_GetNumGamepadTouchpads(pad.handle);
        let deck_touchpads = pad.has_deck_imu() && matches!(effective, CTYPE_PS | CTYPE_STEAM);
        let deck_grips = pad.deck_imu.as_ref().map(|imu| imu.all_grips(mapping));
        if touchpads > 0 || deck_touchpads {
            caps |= capability::TOUCHPAD;
        }
        if touchpads > 1 || deck_touchpads {
            caps |= capability::DUAL_TOUCHPAD;
        }
        if pad.exposes_motion_for(forced_ctype) {
            if SDL_GamepadHasSensor(pad.handle, SDL_SENSOR_ACCEL) || pad.has_deck_imu() {
                caps |= capability::ACCEL;
            }
            if SDL_GamepadHasSensor(pad.handle, SDL_SENSOR_GYRO) || pad.has_deck_imu() {
                caps |= capability::GYRO;
            }
        }
        let mut percent = -1;
        let state = SDL_GetGamepadPowerInfo(pad.handle, &mut percent);
        if state != SDL_POWERSTATE_UNKNOWN
            && state != SDL_POWERSTATE_NO_BATTERY
            && state != SDL_POWERSTATE_ERROR
        {
            caps |= capability::BATTERY_STATE;
        }
        SdlDescription {
            kind,
            caps: arrival_capabilities_for(caps, effective),
            physical,
            deck_grips,
            deck_touchpads,
        }
    }
}

/// Nothing moves on this controller any more: motors, haptics and the triggers' resistance.
pub(super) fn still(pad: &Pad) {
    if let Some(audio) = &pad.audio {
        audio.stop_haptics();
    }
    if let Some(bt) = &pad.bt_audio {
        bt.stop_haptics();
    }
    // Adaptive trigger resistance stays on the controller until it is let go.
    send_trigger_effect(pad, 0x0C, 0x05, 0x05, &[0; 10], &[0; 10]);
    // SAFETY: an open gamepad.
    let sdl = || unsafe {
        SDL_RumbleGamepad(pad.handle, 0, 0, 0);
        SDL_RumbleGamepadTriggers(pad.handle, 0, 0, 0);
    };
    #[cfg(any(windows, test))]
    if let Some(motors) = &pad.trigger_motors {
        motors.still(sdl);
        return;
    }
    sdl();
}

// An SDL light report can also reset the DualSense audio route.
fn set_pad_light(pad: &Pad, r: u8, g: u8, b: u8) {
    // SAFETY: an open gamepad.
    unsafe { SDL_SetGamepadLED(pad.handle, r, g, b) };
    if let Some(audio) = &pad.audio {
        audio.send(pad.handle);
    }
}

/// The game's colour is over: the light is the controller's own again.
pub(super) fn give_light_back(pad: &Pad) {
    if pad.game_light.take() {
        // SAFETY: an open gamepad.
        let player = unsafe { SDL_GetGamepadPlayerIndex(pad.handle) };
        let [r, g, b] = pad.brand().resting_light(player);
        set_pad_light(pad, r, g, b);
    }
}

/// The type and the sensors a controller arrives with: what makes the PC plug another one.
pub(super) fn arrival_of(pad: &Pad, motion: bool, swap: bool, forced_ctype: u8) -> (u8, u16) {
    let (kind, _, caps) = describe_with(pad, &pad.mapping, swap, forced_ctype);
    let mut plugs = capability::TOUCHPAD;
    if motion {
        plugs |= capability::ACCEL | capability::GYRO;
    }
    (kind, caps & plugs)
}

pub(super) fn announce(
    pad: &mut Pad,
    mask: Option<u16>,
    motion: bool,
    device_motion: bool,
    swap: bool,
    forced_ctype: u8,
    queue: &mut InputQueue,
) {
    if pad.refused {
        return;
    }
    let (mut kind, supported, mut caps) = describe_with(pad, &pad.mapping, swap, forced_ctype);
    // Steam Input can supply the physical ID behind an Xbox layout. Only the live arrival
    // carries that ID: without it a Steam arrival can be mistaken for a Deck. Keep exactly
    // the buttons and sensors SDL reported, even when the host recognizes the controller.
    if queue.controller_identity()
        && pad.is_steam_virtual()
        && nightjar_policy::sc26_hid::is_sc26(pad.usb_id.0, pad.usb_id.1)
        && pad.mapping.effective_connect_as(forced_ctype) == CTYPE_UNKNOWN
    {
        kind = CTYPE_STEAM;
    }
    if !motion {
        caps &= !(capability::ACCEL | capability::GYRO);
    }
    if device_motion && pad.sent_as == 0 {
        let connect_as = pad.mapping.effective_connect_as(forced_ctype);
        (kind, caps) = with_device_motion(kind, caps, connect_as);
    }
    // A PlayStation controller that plays a speaker can take a host's speaker PCM (0x5602);
    // the queue keeps the flag only on a stream that has it, and only on the arrival.
    if kind == CTYPE_PS && pad.plays_pcm() {
        caps |= PS_SPEAKER_CAPABILITY;
    }
    // Which controller it is goes first, so the host can choose its virtual pad on arrival
    // (Switch 2 Pro, individual Joy-Con L/R, etc.); the queue sends it only to a host that takes it.
    // SAFETY: pad.handle is an open SDL_Gamepad for the lifetime of pad.
    let gamepad_type = unsafe { SDL_GetGamepadType(pad.handle) };
    let identity = effective_controller_identity(pad.usb_id, gamepad_type);
    if identity != (0, 0) || queue.replaces_controllers() {
        let _ = queue.send_controller_identity(pad.sent_as, identity.0, identity.1);
    }
    if let Some(mask) = mask {
        let _ = queue.send_controller_arrival(pad.sent_as, mask, kind, supported, caps);
    } else {
        let _ = queue.send_controller_capabilities(pad.sent_as, kind, supported, caps);
    }
    pad.announced = true;
    if caps & capability::BATTERY_STATE != 0 {
        let mut percent = -1;
        let state = unsafe { SDL_GetGamepadPowerInfo(pad.handle, &mut percent) };
        send_battery(pad, state, percent, queue);
    }
}

/// Resolves the USB `(vendor, product)` identity sent to the host: preserves non-zero hardware
/// IDs, normalizes combined Joy-Con pairs whose backend reported a single-half PID, and
/// synthesizes Nintendo Joy-Con (L/R/Pair) identities when a Bluetooth stack omits them while SDL
/// still identifies the Joy-Con type (`Rubylight#325`).
pub(super) fn effective_controller_identity(
    usb_id: (u16, u16),
    gamepad_type: SDL_GamepadType,
) -> (u16, u16) {
    use rubylight_protocol::controller_identity::{
        NINTENDO, SWITCH_JOYCON_LEFT, SWITCH_JOYCON_PAIR, SWITCH_JOYCON_RIGHT,
        is_switch_joycon_left, is_switch_joycon_right,
    };
    if gamepad_type == SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR
        && (usb_id == (0, 0)
            || is_switch_joycon_left(usb_id.0, usb_id.1)
            || is_switch_joycon_right(usb_id.0, usb_id.1))
    {
        return (NINTENDO, SWITCH_JOYCON_PAIR);
    }
    if usb_id != (0, 0) {
        return usb_id;
    }
    match gamepad_type {
        SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT => (NINTENDO, SWITCH_JOYCON_LEFT),
        SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT => (NINTENDO, SWITCH_JOYCON_RIGHT),
        _ => (0, 0),
    }
}

/// The percentage worth showing: iOS gives 0 with no state for a controller that does not say.
pub(super) fn battery_left(state: SDL_PowerState, percent: i32) -> Option<u8> {
    let known = matches!(
        state,
        SDL_POWERSTATE_ON_BATTERY | SDL_POWERSTATE_CHARGING | SDL_POWERSTATE_CHARGED
    );
    let percent = u8::try_from(percent).ok().filter(|left| *left <= 100)?;
    (known || (state == SDL_POWERSTATE_UNKNOWN && percent > 0)).then_some(percent)
}

pub(super) fn send_battery(pad: &Pad, state: SDL_PowerState, percent: i32, queue: &mut InputQueue) {
    if pad.refused {
        return;
    }
    let state_code = match state {
        SDL_POWERSTATE_ON_BATTERY => BATTERY_DISCHARGING,
        SDL_POWERSTATE_CHARGING => BATTERY_CHARGING,
        SDL_POWERSTATE_CHARGED => BATTERY_FULL,
        SDL_POWERSTATE_NO_BATTERY => BATTERY_NOT_PRESENT,
        _ => BATTERY_UNKNOWN,
    };
    let percent = if (0..=100).contains(&percent) {
        percent as u8
    } else {
        BATTERY_PERCENT_UNKNOWN
    };
    let _ = queue.send_controller_battery(pad.sent_as, state_code, percent);
}

/// Whether `set_motion` should disable before re-enabling a sensor so SDL3 re-sends its
/// Bluetooth enhanced-mode report on host watchdog retries (Nightjar #177).
fn should_cycle_sensor(want_on: bool, already_enabled: bool) -> bool {
    want_on && already_enabled
}

/// Whether `set_motion` should touch SDL's sensor state: skips repeated identical states once applied,
/// while applying changes in rate or mismatched SDL sensor state.
fn should_apply_motion_rate(
    prev_rate: u16,
    wanted_rate: u16,
    already_enabled: bool,
    want_on: bool,
) -> bool {
    prev_rate != wanted_rate || already_enabled != want_on
}

#[cfg(test)]
mod tests {
    use super::super::steam_deck_imu::DeckImu;
    use super::{describe, should_apply_motion_rate, should_cycle_sensor};
    use crate::config::Settings;
    use crate::gamepad::Gamepads;
    use crate::gamepad_types::{CTYPE_PS, CTYPE_XBOX, Mapping};
    use nightjar_core::input::packets::{capability, motion_type};
    use sdl3_sys::everything::*;
    use std::path::PathBuf;

    #[test]
    fn a_battery_is_shown_only_when_the_controller_says_how_full_it_is() {
        use super::battery_left;
        assert_eq!(battery_left(SDL_POWERSTATE_ON_BATTERY, 0), Some(0));
        assert_eq!(battery_left(SDL_POWERSTATE_CHARGING, 64), Some(64));
        assert_eq!(battery_left(SDL_POWERSTATE_UNKNOWN, 80), Some(80));
        assert_eq!(battery_left(SDL_POWERSTATE_UNKNOWN, 0), None);
        assert_eq!(battery_left(SDL_POWERSTATE_ON_BATTERY, -1), None);
        assert_eq!(battery_left(SDL_POWERSTATE_NO_BATTERY, 50), None);
    }

    #[test]
    fn re_enabling_an_already_enabled_sensor_cycles_off_then_on() {
        assert!(should_cycle_sensor(true, true));
        assert!(!should_cycle_sensor(true, false));
        assert!(!should_cycle_sensor(false, true));
        assert!(!should_cycle_sensor(false, false));
    }

    #[test]
    fn repeated_identical_motion_rate_is_skipped() {
        assert!(
            should_apply_motion_rate(0, 250, true, true),
            "first enable even if SDL left enabled"
        );
        assert!(
            !should_apply_motion_rate(250, 250, true, true),
            "repeated host state does not cycle"
        );
        assert!(
            should_apply_motion_rate(250, 125, true, true),
            "changed rate reapplies"
        );
        assert!(
            should_apply_motion_rate(250, 0, true, false),
            "disabling reapplies"
        );
        assert!(
            !should_apply_motion_rate(0, 0, false, false),
            "repeated disable skipped"
        );
    }

    #[test]
    fn deck_imu_advertises_motion_respects_xbox_pin_and_keeps_device_on_reset() {
        let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
        // SAFETY: SDL calls on this test's thread; the descriptor outlives the attach.
        unsafe {
            assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
            let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
            desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
            desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
            desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
            desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
            desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
            desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
            desc.name = c"Steam Virtual Gamepad".as_ptr();
            let id = SDL_AttachVirtualJoystick(&desc);
            assert!(id.0 != 0, "{}", crate::sdl::error());

            let mut pads = Gamepads::default();
            pads.configure(&Settings::default());
            pads.added(id).unwrap();
            pads.pads[0].deck_imu = Some(DeckImu::new(PathBuf::from("test-deck-hidraw")));
            pads.refresh_deck_imu();

            // Under Automatic (`CTYPE_UNKNOWN`), Steam Deck stays Xbox with no IMU sensors so
            // XInput-only games receive input out of the box (#221).
            let motion_caps = capability::ACCEL | capability::GYRO;
            assert!(!pads.pads[0].has_deck_imu());
            let (kind, _, caps) = describe(&pads.pads[0]);
            assert_eq!(caps & motion_caps, 0);
            let default_launch = pads.launch_controllers(&Settings::default(), &Default::default());
            let parsed_default_caps: u16 =
                default_launch.split(':').nth(2).unwrap().parse().unwrap();
            assert_eq!(parsed_default_caps & motion_caps, 0);
            assert_eq!(kind, rubylight_protocol::steam_controller::LI_CTYPE_STEAM);
            assert_ne!(kind, CTYPE_PS);

            // Pinning to PlayStation (or Nintendo) attaches the hidraw IMU and advertises motion
            // when `controller_motion` is enabled.
            let key = pads.pads[0].key.clone();
            pads.apply_pad_mapping(
                &key,
                &Mapping {
                    connect_as: CTYPE_PS,
                    ..Mapping::default()
                },
            );
            pads.pads[0].deck_imu = Some(DeckImu::new(PathBuf::from("test-deck-hidraw")));
            pads.refresh_deck_imu();
            assert_eq!(describe(&pads.pads[0]).2 & motion_caps, motion_caps);

            let with_motion = pads.launch_controllers(&Settings::default(), &Default::default());
            let parsed_caps: u16 = with_motion.split(':').nth(2).unwrap().parse().unwrap();
            assert_eq!(parsed_caps & motion_caps, motion_caps);

            let no_motion = pads.launch_controllers(
                &Settings {
                    controller_motion: false,
                    ..Settings::default()
                },
                &Default::default(),
            );
            let parsed_no_motion: u16 = no_motion.split(':').nth(2).unwrap().parse().unwrap();
            assert_eq!(parsed_no_motion & motion_caps, 0);

            pads.set_motion(0, motion_type::ACCEL, 125, None);
            pads.set_motion(0, motion_type::GYRO, 250, None);
            assert_eq!(pads.pads[0].motion_rates[0].get(), 125);
            assert_eq!(pads.pads[0].motion_rates[1].get(), 250);

            pads.apply_pad_mapping(
                &key,
                &Mapping {
                    connect_as: CTYPE_XBOX,
                    ..Mapping::default()
                },
            );
            assert_eq!(describe(&pads.pads[0]).2 & motion_caps, 0);
            pads.set_motion(0, motion_type::GYRO, 250, None);
            assert_eq!(pads.pads[0].motion_rates[1].get(), 0);

            pads.apply_pad_mapping(
                &key,
                &Mapping {
                    connect_as: CTYPE_PS,
                    ..Mapping::default()
                },
            );
            pads.pads[0].deck_imu = Some(DeckImu::new(PathBuf::from("test-deck-hidraw")));
            pads.refresh_deck_imu();
            pads.set_motion(0, motion_type::GYRO, 250, None);
            pads.reset();
            assert!(
                pads.pads[0].has_deck_imu(),
                "device path kept across stream reset"
            );
            assert_eq!(pads.pads[0].motion_rates[0].get(), 0);
            assert_eq!(pads.pads[0].motion_rates[1].get(), 0);

            pads.close_all();
            SDL_DetachVirtualJoystick(id);
            SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        }
    }

    #[test]
    fn native_steam_deck_with_sdl_sensors_exposes_motion_under_automatic() {
        let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
        // SAFETY: SDL calls on this test's thread; descriptors outlive attach.
        unsafe {
            assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
            let sensors = [
                SDL_VirtualJoystickSensorDesc {
                    r#type: SDL_SENSOR_ACCEL,
                    rate: 250.0,
                },
                SDL_VirtualJoystickSensorDesc {
                    r#type: SDL_SENSOR_GYRO,
                    rate: 250.0,
                },
            ];
            let touchpads = [
                SDL_VirtualJoystickTouchpadDesc {
                    nfingers: 1,
                    ..Default::default()
                },
                SDL_VirtualJoystickTouchpadDesc {
                    nfingers: 1,
                    ..Default::default()
                },
            ];
            let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
            desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
            desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
            desc.vendor_id = 0x28de;
            desc.product_id = 0x1205;
            desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
            desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
            desc.ntouchpads = touchpads.len() as u16;
            desc.touchpads = touchpads.as_ptr();
            desc.nsensors = sensors.len() as u16;
            desc.sensors = sensors.as_ptr();
            desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
            desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
            desc.name = c"Steam Deck Controller".as_ptr();
            let id = SDL_AttachVirtualJoystick(&desc);
            assert!(id.0 != 0, "{}", crate::sdl::error());

            let mut pads = Gamepads::default();
            pads.configure(&Settings::default());
            pads.added(id).unwrap();

            // Physical Steam Deck (`28de:1205`) opened directly via SDL3 advertises Steam type,
            // dual touchpads, and motion sensors under Automatic (`CTYPE_UNKNOWN`).
            let motion_caps = capability::ACCEL | capability::GYRO;
            let touch_caps = capability::TOUCHPAD | capability::DUAL_TOUCHPAD;
            let (kind, _, caps) = describe(&pads.pads[0]);
            assert_eq!(kind, rubylight_protocol::steam_controller::LI_CTYPE_STEAM);
            assert_eq!(caps & motion_caps, motion_caps);
            assert_eq!(caps & touch_caps, touch_caps);
            assert!(pads.pads[0].exposes_motion());

            // Explicit Xbox pin still suppresses motion and touchpads.
            let key = pads.pads[0].key.clone();
            pads.apply_pad_mapping(
                &key,
                &Mapping {
                    connect_as: CTYPE_XBOX,
                    ..Mapping::default()
                },
            );
            let (_, _, xbox_caps) = describe(&pads.pads[0]);
            assert_eq!(xbox_caps & (motion_caps | touch_caps), 0);
            assert!(!pads.pads[0].exposes_motion());

            pads.close_all();
            SDL_DetachVirtualJoystick(id);
            SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn input_monitoring_does_not_also_show_a_permission_banner() {
        use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
        use crate::usb_arbitration::Registry;

        struct Denied;
        impl HidBackend for Denied {
            fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
                vec![HidDeviceInfo {
                    path: "denied".into(),
                    vid: 0x28DE,
                    pid: 0x1302,
                    usage_page: 0xFF00,
                    interface_number: 2,
                    busid: None,
                }]
            }
            fn open(&self, _: &str) -> Result<Box<dyn HidDevice>, String> {
                Err("Operation not permitted".into())
            }
            fn input_monitoring_access_raw(&self) -> i32 {
                1
            }
            fn input_monitoring_missing(&self) -> bool {
                true
            }
        }

        let mut control = Sc26Manager::with_backend(std::sync::Arc::new(Denied));
        control.scan(&Registry::default(), &[], false, 4, true);
        assert!(control.take_permission_notice().is_some());

        let mut pads = Gamepads {
            sc26: Sc26Manager::with_backend(std::sync::Arc::new(Denied)),
            ..Default::default()
        };
        pads.sc26.scan(&Registry::default(), &[], false, 4, true);
        assert_eq!(pads.take_sc26_permission_notice(), None);
        assert_eq!(pads.sc26.take_permission_notice(), None);
    }

    #[test]
    fn poll_sc26_skips_assign_slots_on_steady_state_frames() {
        use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
        use nightjar_policy::sc26_hid::{INPUT_REPORT_ID, INPUT_REPORT_SIZE, sc26_btn};
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct St {
            present: bool,
            fail_read: bool,
            reports: VecDeque<Vec<u8>>,
        }
        struct Dev(Arc<Mutex<St>>);
        impl HidDevice for Dev {
            fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
                let mut st = self.0.lock().unwrap();
                if st.fail_read {
                    return Err("unplugged".into());
                }
                let Some(pkt) = st.reports.pop_front() else {
                    return Ok(0);
                };
                let n = pkt.len().min(buf.len());
                buf[..n].copy_from_slice(&pkt[..n]);
                Ok(n)
            }
            fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
                Ok(report.len())
            }
            fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
                Ok(report.len())
            }
            fn get_feature_report(&mut self, _buf: &mut [u8]) -> Result<usize, String> {
                Ok(0)
            }
        }
        struct Backend(Arc<Mutex<St>>);
        impl HidBackend for Backend {
            fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
                if self.0.lock().unwrap().present {
                    vec![HidDeviceInfo {
                        path: "sc26-steady-0".into(),
                        vid: 0x28DE,
                        pid: 0x1302,
                        usage_page: 0xFF00,
                        interface_number: 2,
                        busid: None,
                    }]
                } else {
                    Vec::new()
                }
            }
            fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
                Ok(crate::steam_controller_2026::reporting_for_test(Dev(
                    Arc::clone(&self.0),
                )))
            }
        }

        let st = Arc::new(Mutex::new(St::default()));
        let mut pads = Gamepads {
            sc26: Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&st)))),
            ..Default::default()
        };

        // Steady state with 0 SC26 devices must never invoke `assign_slots()`.
        for _ in 0..10 {
            let _ = pads.poll_sc26(None, false);
        }
        assert_eq!(
            pads.assign_slots_calls, 0,
            "steady-state empty polls must not call assign_slots()"
        );

        // Connecting an SC26 triggers `assign_slots()` once.
        st.lock().unwrap().present = true;
        pads.prepare_sc26_announce();
        let after_connect = pads.assign_slots_calls;
        assert!(after_connect >= 1);

        // Steady-state frames with an SC26 streaming input reports must not call `assign_slots()`.
        let mut pkt = vec![0u8; INPUT_REPORT_SIZE];
        pkt[0] = INPUT_REPORT_ID;
        pkt[2..6].copy_from_slice(&sc26_btn::A.to_le_bytes());
        for seq in 1u8..=5 {
            pkt[1] = seq;
            st.lock().unwrap().reports.push_back(pkt.clone());
            let _ = pads.poll_sc26(None, false);
        }
        assert_eq!(
            pads.assign_slots_calls, after_connect,
            "steady-state streaming polls must not call assign_slots()"
        );

        // Disconnecting an SC26 during `drain_reports` calls `assign_slots()` once.
        {
            let mut guard = st.lock().unwrap();
            guard.present = false;
            guard.fail_read = true;
        }
        let _ = pads.poll_sc26(None, false);
        assert_eq!(
            pads.assign_slots_calls,
            after_connect + 1,
            "SC26 disconnect must invoke assign_slots() to promote any waiting pad"
        );
    }

    #[cfg(windows)]
    #[test]
    fn close_all_resumes_poll_barrier_when_sdl_suspended() {
        let mut pads = Gamepads::default();

        // When not suspended, `close_all_with_resume` must not call `end_gamepad_subsystem_suspend`.
        let mut resumed = 0usize;
        pads.close_all_with_resume(|| resumed += 1);
        assert_eq!(resumed, 0);
        assert!(!pads.sdl_suspended);

        // When `sdl_suspended == true`, `close_all_with_resume` must resume `PollBarrier` once and
        // clear `sdl_suspended`.
        pads.sdl_suspended = true;
        pads.close_all_with_resume(|| resumed += 1);
        assert_eq!(resumed, 1);
        assert!(!pads.sdl_suspended);

        // Exercise the real `close_all()` path paired with `begin_gamepad_subsystem_suspend()` so
        // the global `PollBarrier` is cleanly resumed and never stranded suspended.
        crate::stream::direct_motion::begin_gamepad_subsystem_suspend();
        pads.sdl_suspended = true;
        pads.close_all();
        assert!(!pads.sdl_suspended);
    }

    #[test]
    fn emulated_controller_override_applies_to_launch_controllers_and_arrival() {
        use crate::config::Settings;
        use crate::gamepad_types::CTYPE_STEAM;
        use nightjar_core::control::HostCapabilities;
        use nightjar_core::input::InputQueue;
        use nightjar_core::input::packets::magic;

        let _sdl = crate::sdl::TEST_LOCK.lock().unwrap();
        // SAFETY: SDL calls on this test's thread; descriptor outlives attach.
        unsafe {
            assert!(SDL_Init(SDL_INIT_GAMEPAD), "{}", crate::sdl::error());
            let sensors = [
                SDL_VirtualJoystickSensorDesc {
                    r#type: SDL_SENSOR_ACCEL,
                    rate: 250.0,
                },
                SDL_VirtualJoystickSensorDesc {
                    r#type: SDL_SENSOR_GYRO,
                    rate: 250.0,
                },
            ];
            let touchpads = [SDL_VirtualJoystickTouchpadDesc {
                nfingers: 1,
                ..Default::default()
            }];
            let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
            desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
            desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
            desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
            desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
            desc.nsensors = sensors.len() as u16;
            desc.sensors = sensors.as_ptr();
            desc.ntouchpads = touchpads.len() as u16;
            desc.touchpads = touchpads.as_ptr();
            desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
            desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
            desc.name = c"Nightjar test pad".as_ptr();
            let id = SDL_AttachVirtualJoystick(&desc);
            assert!(id.0 != 0, "{}", crate::sdl::error());

            let mut pads = Gamepads::default();
            pads.configure(&Settings::default());
            pads.added(id).unwrap();
            let key = pads.pads[0].key.clone();
            pads.apply_pad_mapping(
                &key,
                &Mapping {
                    connect_as: CTYPE_PS,
                    ..Mapping::default()
                },
            );

            let arrival_of = |pads: &mut Gamepads| -> (u8, u16) {
                let mut queue = InputQueue::new(&HostCapabilities {
                    app_version: [7, 1, 431, -1],
                    feature_flags: 0x03,
                    ..Default::default()
                });
                let mut out = Vec::new();
                queue.poll(std::time::Instant::now(), false, &mut out);
                out.clear();
                pads.announce_all(&mut queue);
                queue.poll(std::time::Instant::now(), false, &mut out);
                let pkt = out
                    .into_iter()
                    .map(|p| p.data)
                    .find(|d| {
                        u32::from_le_bytes([d[4], d[5], d[6], d[7]]) == magic::CONTROLLER_ARRIVAL
                    })
                    .expect("controller arrival packet");
                let kind = pkt[9];
                let caps = u16::from_le_bytes([pkt[10], pkt[11]]);
                (kind, caps)
            };

            // Under "auto", per-controller Connect as (PlayStation) is honored.
            let auto_settings = Settings::default();
            let listed_auto = pads.launch_controllers(&auto_settings, &Default::default());
            assert_eq!(listed_auto.split(':').nth(1).unwrap(), "2", "{listed_auto}");
            assert_eq!(pads.launch_snapshot(&auto_settings).playstation_mask, 1);
            assert_eq!(arrival_of(&mut pads).0, CTYPE_PS);

            // Stream emulated_controller = "steam" overrides per-controller Connect as to Steam Controller.
            let steam_settings = Settings {
                emulated_controller: "steam".into(),
                ..Settings::default()
            };
            let listed_steam = pads.launch_controllers(&steam_settings, &Default::default());
            assert_eq!(
                listed_steam.split(':').nth(1).unwrap(),
                "4",
                "{listed_steam}"
            );
            assert_eq!(pads.launch_snapshot(&steam_settings).playstation_mask, 0);
            pads.configure(&steam_settings);
            let (steam_kind, steam_caps) = arrival_of(&mut pads);
            assert_eq!(steam_kind, CTYPE_STEAM);
            assert_eq!(
                steam_caps & rubylight_protocol::steam_controller::LI_CCAP_STEAM_ATTRIBUTES,
                0,
                "non-SC26 SDL pad announced as Steam must not advertise LI_CCAP_STEAM_ATTRIBUTES"
            );

            // Stream emulated_controller = "vhf_xbox_one" forces Xbox and drops motion + touchpad caps.
            let xbox_settings = Settings {
                emulated_controller: "vhf_xbox_one".into(),
                ..Settings::default()
            };
            let listed_xbox = pads.launch_controllers(&xbox_settings, &Default::default());
            let xbox_parts: Vec<&str> = listed_xbox.split(':').collect();
            assert_eq!(xbox_parts[1], "1", "{listed_xbox}");
            let xbox_launch_caps: u16 = xbox_parts[2].parse().unwrap();
            assert_eq!(
                xbox_launch_caps
                    & (capability::ACCEL
                        | capability::GYRO
                        | capability::TOUCHPAD
                        | capability::DUAL_TOUCHPAD),
                0
            );
            pads.configure(&xbox_settings);
            let (xbox_kind, xbox_caps) = arrival_of(&mut pads);
            assert_eq!(xbox_kind, CTYPE_XBOX);
            assert_eq!(
                xbox_caps
                    & (capability::ACCEL
                        | capability::GYRO
                        | capability::TOUCHPAD
                        | capability::DUAL_TOUCHPAD),
                0
            );

            // Reset clears forced_ctype so the next "auto" stream falls back to per-controller Connect as.
            pads.reset();
            pads.configure(&auto_settings);
            assert_eq!(arrival_of(&mut pads).0, CTYPE_PS);

            pads.close_all();
            SDL_DetachVirtualJoystick(id);
            SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        }
    }

    #[test]
    fn test_rumble_pad_strictly_matches_key_and_latches_rumble_failed() {
        let _lock = crate::sdl::TEST_LOCK.lock().unwrap();
        // SAFETY: single-threaded SDL gamepad subsystem init/teardown under TEST_LOCK.
        unsafe {
            assert!(SDL_InitSubSystem(SDL_INIT_GAMEPAD));
            let mut desc: SDL_VirtualJoystickDesc = std::mem::zeroed();
            desc.version = std::mem::size_of::<SDL_VirtualJoystickDesc>() as u32;
            desc.r#type = SDL_JOYSTICK_TYPE_GAMEPAD.0 as u16;
            desc.naxes = SDL_GAMEPAD_AXIS_COUNT.0 as u16;
            desc.nbuttons = SDL_GAMEPAD_BUTTON_COUNT.0 as u16;
            desc.button_mask = (1u32 << SDL_GAMEPAD_BUTTON_COUNT.0) - 1;
            desc.axis_mask = (1u32 << SDL_GAMEPAD_AXIS_COUNT.0) - 1;
            desc.name = c"Nightjar rumble test pad".as_ptr();
            let id = SDL_AttachVirtualJoystick(&desc);
            assert_ne!(id.0, 0);
            let mut pads = Gamepads::default();
            pads.configure(&Settings::default());
            pads.added(id).unwrap();
            assert_eq!(pads.pads.len(), 1);
            let real_key = pads.pads[0].key.clone();

            // Requesting rumble for an unknown or disconnected key must NOT fall back to
            // rumbling the first connected SDL pad.
            assert!(!pads.test_rumble_pad(
                Some("disconnected-key"),
                nightjar_policy::rumble::RumbleFeel::Standard
            ));

            // Latching `rumble_failed` persists across `rumble_support_map()` rebuilds.
            pads.pads[0].rumble_failed = true;
            assert!(!pads.pads[0].rumble_supported());
            assert_eq!(pads.rumble_support_map().get(&real_key), Some(&false));

            pads.close_all();
            SDL_DetachVirtualJoystick(id);
            SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        }
    }

    mod sc26_chord_pad {
        use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo};
        use nightjar_policy::sc26_hid::{INPUT_REPORT_ID, INPUT_REPORT_SIZE};
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        pub(super) struct St {
            pub(super) reports: VecDeque<Vec<u8>>,
        }
        struct Dev(Arc<Mutex<St>>);
        impl HidDevice for Dev {
            fn read_timeout(&mut self, buf: &mut [u8], _timeout_ms: i32) -> Result<usize, String> {
                let Some(pkt) = self.0.lock().unwrap().reports.pop_front() else {
                    return Ok(0);
                };
                let n = pkt.len().min(buf.len());
                buf[..n].copy_from_slice(&pkt[..n]);
                Ok(n)
            }
            fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
                Ok(report.len())
            }
            fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
                Ok(report.len())
            }
            fn get_feature_report(&mut self, _buf: &mut [u8]) -> Result<usize, String> {
                Ok(0)
            }
        }
        pub(super) struct Backend(pub(super) Arc<Mutex<St>>);
        impl HidBackend for Backend {
            fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
                vec![HidDeviceInfo {
                    path: "sc26-chord-0".into(),
                    vid: 0x28DE,
                    pid: 0x1302,
                    usage_page: 0xFF00,
                    interface_number: 2,
                    busid: None,
                }]
            }
            fn open(&self, _path: &str) -> Result<Box<dyn HidDevice>, String> {
                Ok(crate::steam_controller_2026::reporting_for_test(Dev(
                    Arc::clone(&self.0),
                )))
            }
        }
        pub(super) fn make_report(seq: u8, buttons: u32) -> Vec<u8> {
            let mut pkt = vec![0u8; INPUT_REPORT_SIZE];
            pkt[0] = INPUT_REPORT_ID;
            pkt[1] = seq;
            pkt[2..6].copy_from_slice(&buttons.to_le_bytes());
            pkt
        }
    }

    /// A Steam Controller read directly reports what it holds again and again, so B that closes
    /// Steam's menu is still in the first reports after it (`nightjar#471`).
    #[test]
    fn what_a_steam_controller_held_in_steams_menu_waits_until_it_is_let_go() {
        use super::button;
        use crate::steam_controller_2026::Sc26Manager;
        use nightjar_core::control::HostCapabilities;
        use nightjar_core::input::InputQueue;
        use nightjar_core::input::packets::magic::MULTI_CONTROLLER;
        use nightjar_policy::sc26_hid::sc26_btn;
        use rubylight_protocol::steam_controller::LEFT_GRIP_TOUCH_FLAG;
        use sc26_chord_pad::{Backend, St, make_report};
        use std::sync::{Arc, Mutex};

        let st = Arc::new(Mutex::new(St::default()));
        let mut pads = Gamepads {
            sc26: Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&st)))),
            ..Default::default()
        };
        pads.configure(&Settings {
            controllers: true,
            ..Settings::default()
        });
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        pads.prepare_sc26_announce();
        pads.announce_all(&mut queue);
        // The buttons, right trigger and left stick the PC has after one report.
        let mut seq = 0;
        let mut poll = |pads: &mut Gamepads, here: bool, buttons: u32, trigger: i16| {
            seq += 1;
            let mut packet = make_report(seq, buttons);
            packet[8..10].copy_from_slice(&trigger.to_le_bytes());
            packet[10..12].copy_from_slice(&i16::MAX.to_le_bytes());
            st.lock().unwrap().reports.push_back(packet);
            pads.note_sc26_away(!here);
            pads.poll_sc26_with_local_actions(Some(&mut queue), here, here);
            let mut out = Vec::new();
            queue.drain(std::time::Instant::now(), false, &mut out);
            out.into_iter()
                .filter(|p| p.data.len() >= 34 && p.data[4..8] == MULTI_CONTROLLER.to_le_bytes())
                .map(|p| {
                    let d = p.data;
                    let word = |at: usize| u32::from(u16::from_le_bytes([d[at], d[at + 1]]));
                    let stick = i16::from_le_bytes([d[20], d[21]]);
                    (word(16) | word(30) << 16, d[19], stick)
                })
                .next_back()
        };
        let grip = sc26_btn::LEFT_GRIP_TOUCH;
        let (full, half) = (i16::MAX, 12_000);

        // The player holds the bumper and the trigger, then opens Steam's menu.
        let (buttons, rt, _) = poll(&mut pads, true, sc26_btn::R | grip, full).unwrap();
        assert_eq!((buttons, rt), (button::RB | LEFT_GRIP_TOUCH_FLAG, 255));
        assert_eq!(poll(&mut pads, false, sc26_btn::R | grip, full), None);
        // B and a back button go down in it, and B closes it.
        let held = sc26_btn::R | sc26_btn::B | sc26_btn::L4 | grip;
        assert_eq!(poll(&mut pads, false, held, full), None);
        for trigger in [full, half] {
            assert_eq!(
                poll(&mut pads, true, held, trigger),
                Some((LEFT_GRIP_TOUCH_FLAG, 0, i16::MAX)),
                "nothing of it was pressed for the PC, and a stick counts from where it stands"
            );
        }
        // Another button is a press at once. Letting go of B sends nothing for it.
        let (buttons, rt, _) = poll(&mut pads, true, held | sc26_btn::A, half).unwrap();
        assert_eq!((buttons, rt), (button::A | LEFT_GRIP_TOUCH_FLAG, 0));
        let (buttons, ..) = poll(&mut pads, true, sc26_btn::R, 0).unwrap();
        assert_eq!(buttons, 0);
        // From then on each of them is the PC's again.
        let (buttons, rt, _) = poll(&mut pads, true, sc26_btn::B | sc26_btn::L4, half).unwrap();
        assert_eq!(buttons, button::B | button::PADDLE2);
        assert!(rt > 30, "{rt}");

        // B and the trigger go down after the last look, just before Steam's menu closes.
        assert_eq!(poll(&mut pads, false, 0, 0), None);
        for _ in 0..2 {
            let (buttons, rt, _) = poll(&mut pads, true, sc26_btn::B, full).unwrap();
            assert_eq!((buttons, rt), (0, 0));
        }
        // The trigger is still held through a second menu.
        assert_eq!(poll(&mut pads, false, 0, full), None);
        for trigger in [full, half] {
            assert_eq!(poll(&mut pads, true, 0, trigger).unwrap().1, 0);
        }
        // It is worn and never gets back to its rest: the next pull counts all the same.
        assert_eq!(poll(&mut pads, true, 0, 6_000).unwrap().1, 0);
        assert_eq!(poll(&mut pads, true, 0, full).unwrap().1, 255);

        // Guide held as the Control Center closes, which holding it does, is not the PC's. With the
        // hold turned off it is.
        poll(&mut pads, true, 0, 0);
        for (hold, special) in [(1_000, 0), (0, button::SPECIAL)] {
            pads.configure(&Settings {
                controllers: true,
                guide_hold_ms: hold,
                ..Settings::default()
            });
            poll(&mut pads, true, sc26_btn::STEAM, 0);
            pads.release(&mut InputQueue::new(&HostCapabilities::default()));
            for _ in 0..2 {
                let (buttons, ..) =
                    poll(&mut pads, true, sc26_btn::STEAM | sc26_btn::A, 0).unwrap();
                assert_eq!(buttons, button::A | special, "hold {hold}");
            }
            poll(&mut pads, true, 0, 0);
            // The next press is the PC's: as a tap where a hold opens the Control Center.
            let down = poll(&mut pads, true, sc26_btn::STEAM, 0);
            let up = poll(&mut pads, true, 0, 0);
            let sent = [down, up].map(|sent| sent.map_or(0, |(buttons, ..)| buttons));
            assert!(sent.contains(&button::SPECIAL), "hold {hold}: {sent:?}");
            std::thread::sleep(super::super::pad::GUIDE_TAP);
            poll(&mut pads, true, 0, 0);
        }

        // A stream that ends in Steam's menu leaves nothing of it to the next one.
        assert_eq!(poll(&mut pads, false, 0, full), None);
        pads.reset();
        assert_eq!((pads.sc26_live, pads.sc26_away), (false, false));
    }

    #[test]
    fn sc26_radial_wheel_holds_only_its_button_and_replays_short_taps() {
        use crate::steam_controller_2026::Sc26Manager;
        use nightjar_core::control::HostCapabilities;
        use nightjar_core::input::InputQueue;
        use nightjar_policy::radial_wheel::HoldButton;
        use nightjar_policy::sc26_hid::sc26_btn;
        use sc26_chord_pad::{Backend, St, make_report};
        use std::sync::{Arc, Mutex};

        for (choice, selected, hid, flag, other, other_flag) in [
            (
                HoldButton::Guide,
                SDL_GAMEPAD_BUTTON_GUIDE,
                sc26_btn::STEAM,
                super::button::SPECIAL,
                sc26_btn::VIEW,
                super::button::PLAY,
            ),
            (
                HoldButton::Start,
                SDL_GAMEPAD_BUTTON_START,
                sc26_btn::VIEW,
                super::button::PLAY,
                sc26_btn::STEAM,
                super::button::SPECIAL,
            ),
        ] {
            let st = Arc::new(Mutex::new(St::default()));
            let mut pads = Gamepads {
                sc26: Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&st)))),
                ..Default::default()
            };
            pads.configure(&Settings {
                controllers: true,
                guide_hold_ms: 0,
                gamepad_radial_wheel: true,
                gamepad_radial_wheel_button: choice,
                ..Settings::default()
            });
            let mut queue = InputQueue::new(&HostCapabilities {
                app_version: [7, 1, 431, -1],
                feature_flags: 0x03,
                ..Default::default()
            });
            pads.prepare_sc26_announce();
            pads.announce_all(&mut queue);
            let reports = |queue: &mut InputQueue| {
                let mut out = Vec::new();
                queue.drain(std::time::Instant::now(), false, &mut out);
                out.into_iter()
                    .filter_map(|p| {
                        let d = p.data;
                        (d.len() >= 18
                            && d[4..8]
                                == nightjar_core::input::packets::magic::MULTI_CONTROLLER
                                    .to_le_bytes())
                        .then(|| u32::from(u16::from_le_bytes([d[16], d[17]])))
                    })
                    .collect::<Vec<_>>()
            };
            let _ = reports(&mut queue);
            let id = crate::steam_controller_2026::sc26_joystick_id(0);
            let poll = |pads: &mut Gamepads, q: &mut InputQueue, seq, buttons, focused| {
                let mut packet = make_report(seq, buttons);
                packet[16..18].copy_from_slice(&i16::MAX.to_le_bytes());
                st.lock().unwrap().reports.push_back(packet);
                let owner = pads
                    .sc26
                    .find_by_synthetic_id(id)
                    .filter(|c| c.chord.radial_held != 0)
                    .map(|_| id.0);
                pads.set_sc26_radial_button(Some(selected), owner);
                pads.poll_sc26_with_local_actions(Some(q), true, focused);
                reports(q)
            };
            let sent = poll(&mut pads, &mut queue, 1, hid, true);
            assert!(
                sent.iter().all(|buttons| buttons & flag == 0),
                "{choice:?} leaked: {sent:?}"
            );
            assert!(pads.take_sc26_events().iter().any(|e| unsafe {
                e.r#type == SDL_EVENT_GAMEPAD_BUTTON_DOWN.0 && e.gbutton.button == selected.0 as u8
            }));
            assert_eq!(pads.take_sc26_wheel_stick(id), Some((0.0, -1.0)));
            // A short tap survives intervening physical reports until the scheduled release.
            let tap = poll(&mut pads, &mut queue, 2, 0, true);
            assert!(tap.iter().any(|b| b & flag != 0));
            assert!(pads.guide_waiting());
            assert!(
                poll(&mut pads, &mut queue, 3, 0, true)
                    .iter()
                    .all(|b| b & flag != 0)
            );
            pads.guide_tick(
                std::time::Instant::now() + std::time::Duration::from_millis(60),
                &mut queue,
            );
            assert!(reports(&mut queue).iter().any(|b| b & flag == 0));
            assert!(
                poll(&mut pads, &mut queue, 4, other, true)
                    .iter()
                    .any(|b| b & other_flag != 0)
            );
            poll(&mut pads, &mut queue, 5, 0, true);
            poll(&mut pads, &mut queue, 6, hid, true);
            for (seq, buttons) in [(7, hid), (8, 0)] {
                assert!(
                    poll(&mut pads, &mut queue, seq, buttons, false)
                        .iter()
                        .all(|b| b & flag == 0)
                );
            }
            #[cfg(target_os = "linux")]
            {
                pads.local_steam_buttons = true;
                poll(&mut pads, &mut queue, 9, hid, true);
                let tap = poll(&mut pads, &mut queue, 10, 0, true);
                assert_eq!(
                    tap.iter().any(|b| b & flag != 0),
                    choice == HoldButton::Start,
                );
                pads.guide_tick(
                    std::time::Instant::now() + std::time::Duration::from_millis(60),
                    &mut queue,
                );
                let _ = reports(&mut queue);
                pads.local_steam_buttons = false;
            }
            poll(&mut pads, &mut queue, 9, hid, true);
            assert!(
                poll(&mut pads, &mut queue, 10, hid | sc26_btn::A, true)
                    .iter()
                    .any(|b| b & flag != 0)
            );

            let batch =
                |pads: &mut Gamepads, q: &mut InputQueue, live: bool, inputs: &[(u32, i16)]| {
                    let _ = pads.take_sc26_events();
                    for (i, &(buttons, x)) in inputs.iter().enumerate() {
                        let mut packet = make_report(i as u8 + 11, buttons);
                        packet[14..16].copy_from_slice(&x.to_le_bytes());
                        st.lock().unwrap().reports.push_back(packet);
                    }
                    pads.set_sc26_radial_button(live.then_some(selected), None);
                    pads.poll_sc26_with_local_actions(Some(q), live, true);
                    reports(q)
                };
            // A+Start is already sent even if A comes up in the same frame.
            let a = sc26_btn::A;
            let sent = batch(
                &mut pads,
                &mut queue,
                true,
                &[(0, 0), (a, 0), (a | hid, 0), (hid, 0)],
            );
            assert!(sent.iter().any(|b| b & flag != 0));
            let presses = |pads: &mut Gamepads| {
                pads.take_sc26_events()
                    .iter()
                    .filter(|e| unsafe {
                        e.r#type == SDL_EVENT_GAMEPAD_BUTTON_DOWN.0
                            && e.gbutton.button == selected.0 as u8
                    })
                    .count()
            };
            assert_eq!(presses(&mut pads), 0);
            // A later button cannot turn a completed tap into a chord.
            let sent = batch(
                &mut pads,
                &mut queue,
                true,
                &[(0, 0), (hid, 0), (0, 0), (a, 0)],
            );
            let tap = sent.iter().position(|b| b & flag != 0).unwrap();
            let next = sent.iter().position(|b| b & super::button::A != 0).unwrap();
            assert!(tap < next, "tap must precede A: {sent:?}");
            assert_eq!(presses(&mut pads), 1);
            assert!(!pads.has_other_button_held(id, selected));
            let sent = batch(
                &mut pads,
                &mut queue,
                true,
                &[(0, 0), (hid, 0), (0, 0), (hid, 0), (0, 0)],
            );
            let mut taps: Vec<_> = sent.iter().map(|b| b & flag != 0).collect();
            taps.dedup();
            assert!(taps.ends_with(&[false, true, false, true]), "{sent:?}");
            assert_eq!(presses(&mut pads), 2);

            batch(&mut pads, &mut queue, true, &[(0, 0), (hid, 0)]);
            pads.release(&mut queue);
            let _ = reports(&mut queue);
            // A resting stick cannot erase the trackpad's selection. Releasing both at
            // once commits the final deflection, even with another report after release.
            batch(&mut pads, &mut queue, false, &[(hid, 0), (hid, 12)]);
            assert_eq!(pads.take_sc26_wheel_stick(id), None);
            batch(
                &mut pads,
                &mut queue,
                false,
                &[(hid, i16::MAX), (0, 0), (0, i16::MIN)],
            );
            assert_eq!(pads.take_sc26_wheel_stick(id), Some((1., 0.)));
            assert_eq!(pads.take_sc26_wheel_stick(id), None);
            for (key, bit) in [
                (sc26_btn::B, super::button::B),
                (sc26_btn::DPAD_RIGHT, super::button::RIGHT),
                (sc26_btn::R3, super::button::RS_CLK),
                (
                    sc26_btn::RIGHT_PAD_CLICK,
                    rubylight_protocol::steam_controller::RIGHT_PAD_CLICK_FLAG,
                ),
            ] {
                batch(&mut pads, &mut queue, false, &[(key, 0)]);
                pads.finish_sc26_wheel();
                let sent = batch(&mut pads, &mut queue, true, &[(key, 10000), (key, 20000)]);
                assert!(sent.iter().all(|b| b & bit == 0));
                let buttons = |pads: &Gamepads| {
                    pads.sc26
                        .find_by_synthetic_id(id)
                        .unwrap()
                        .last_input
                        .buttons
                };
                assert_eq!(buttons(&pads) & bit, 0);
                batch(&mut pads, &mut queue, true, &[(0, 0), (key, 0)]);
                assert_ne!(buttons(&pads) & bit, 0);
                batch(&mut pads, &mut queue, true, &[(0, 0)]);
            }
        }
    }

    #[test]
    fn sc26_simultaneous_back_release_and_start_press_does_not_trigger_quit() {
        use super::Action;
        use crate::steam_controller_2026::Sc26Manager;
        use nightjar_core::control::HostCapabilities;
        use nightjar_core::input::InputQueue;
        use nightjar_policy::sc26_hid::sc26_btn;
        use sc26_chord_pad::{Backend, St, make_report};
        use std::sync::{Arc, Mutex};

        // SC26 HID buttons: MENU = Back, VIEW = Start, L = LB, R = RB.
        let lb_rb_back = sc26_btn::L | sc26_btn::R | sc26_btn::MENU;
        let lb_rb_start = sc26_btn::L | sc26_btn::R | sc26_btn::VIEW;
        let start_back_rb = sc26_btn::VIEW | sc26_btn::MENU | sc26_btn::R;
        let start_back_lb = sc26_btn::VIEW | sc26_btn::MENU | sc26_btn::L;
        let all_four = sc26_btn::L | sc26_btn::R | sc26_btn::MENU | sc26_btn::VIEW;

        for back_opens_menu in [false, true] {
            let st = Arc::new(Mutex::new(St::default()));
            let mut pads = Gamepads {
                sc26: Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&st)))),
                ..Default::default()
            };
            pads.configure(&Settings {
                controllers: true,
                back_opens_menu,
                gamepad_quit_combo: crate::config::GamepadQuitCombo::StartSelectLbRb,
                ..Settings::default()
            });
            let mut queue = InputQueue::new(&HostCapabilities {
                app_version: [7, 1, 431, -1],
                feature_flags: 0x03,
                ..Default::default()
            });
            pads.prepare_sc26_announce();
            pads.announce_all(&mut queue);

            // 1. Hold LB + RB + Back.
            st.lock()
                .unwrap()
                .reports
                .push_back(make_report(1, lb_rb_back));
            assert_eq!(pads.poll_sc26(Some(&mut queue), true), None);

            // 2. Simultaneously release Back and press Start in one HID report (LB + RB + Start):
            // must NEVER trigger Quit because all 4 buttons were never held together.
            st.lock()
                .unwrap()
                .reports
                .push_back(make_report(2, lb_rb_start));
            let swap_action = pads.poll_sc26(Some(&mut queue), true);
            assert_ne!(
                swap_action,
                Some(Action::Quit),
                "LB+RB+Back -> LB+RB+Start in one report must not trigger Quit (back_opens_menu={back_opens_menu})"
            );
            if back_opens_menu {
                assert_eq!(swap_action, Some(Action::Menu));
            } else {
                assert_eq!(swap_action, None);
            }

            // 3. Same release+press swap on non-Back buttons (Start+Back+RB -> Start+Back+LB)
            // must also never transiently match LB+RB+Back+Start.
            st.lock().unwrap().reports.push_back(make_report(3, 0));
            let _ = pads.poll_sc26(Some(&mut queue), true);
            st.lock()
                .unwrap()
                .reports
                .push_back(make_report(4, start_back_rb));
            assert_eq!(pads.poll_sc26(Some(&mut queue), true), None);
            st.lock()
                .unwrap()
                .reports
                .push_back(make_report(5, start_back_lb));
            assert_eq!(
                pads.poll_sc26(Some(&mut queue), true),
                None,
                "Start+Back+RB -> Start+Back+LB must not trigger Quit"
            );

            // 4. Genuinely holding all four buttons (LB+RB+Back+Start) still triggers Quit,
            // both incrementally and when pressed simultaneously in one report.
            st.lock().unwrap().reports.push_back(make_report(6, 0));
            let _ = pads.poll_sc26(Some(&mut queue), true);
            st.lock()
                .unwrap()
                .reports
                .push_back(make_report(7, lb_rb_back));
            assert_eq!(pads.poll_sc26(Some(&mut queue), true), None);
            st.lock()
                .unwrap()
                .reports
                .push_back(make_report(8, all_four));
            assert_eq!(
                pads.poll_sc26(Some(&mut queue), true),
                Some(Action::Quit),
                "genuine LB+RB+Back+Start hold must trigger Quit (back_opens_menu={back_opens_menu})"
            );

            st.lock().unwrap().reports.push_back(make_report(9, 0));
            let _ = pads.poll_sc26(Some(&mut queue), true);
            st.lock()
                .unwrap()
                .reports
                .push_back(make_report(10, all_four));
            assert_eq!(
                pads.poll_sc26(Some(&mut queue), true),
                Some(Action::Quit),
                "simultaneous LB+RB+Back+Start press must trigger Quit (back_opens_menu={back_opens_menu})"
            );
        }

        // With nothing chosen to leave, all four in one report open the Control Center.
        for back_opens_menu in [false, true] {
            let st = Arc::new(Mutex::new(St::default()));
            let mut pads = Gamepads {
                sc26: Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&st)))),
                ..Default::default()
            };
            pads.configure(&Settings {
                controllers: true,
                back_opens_menu,
                ..Settings::default()
            });
            let mut queue = InputQueue::new(&HostCapabilities {
                app_version: [7, 1, 431, -1],
                feature_flags: 0x03,
                ..Default::default()
            });
            pads.prepare_sc26_announce();
            pads.announce_all(&mut queue);
            st.lock()
                .unwrap()
                .reports
                .push_back(make_report(1, all_four));
            assert_eq!(
                pads.poll_sc26(Some(&mut queue), true),
                Some(Action::Menu),
                "back_opens_menu={back_opens_menu}"
            );
        }

        // 5. With back_as_guide=true, back_opens_menu=false, and Guide hold enabled:
        // releasing Back produces a synthetic Guide::Tapped bit for tap delivery, which must
        // NOT complete a phantom Quit (Back -> LB+RB+Start) or Menu (Back -> Start) chord,
        // while preserving synthetic Guide tap delivery and genuine four-button Quit.
        let st = Arc::new(Mutex::new(St::default()));
        let mut pads = Gamepads {
            sc26: Sc26Manager::with_backend(Arc::new(Backend(Arc::clone(&st)))),
            ..Default::default()
        };
        pads.configure(&Settings {
            controllers: true,
            back_opens_menu: false,
            back_as_guide: true,
            guide_hold_ms: 500,
            gamepad_quit_combo: crate::config::GamepadQuitCombo::StartSelectLbRb,
            gamepad_menu_combo: crate::config::GamepadMenuCombo::StartSelect,
            ..Settings::default()
        });
        let mut queue = InputQueue::new(&HostCapabilities {
            app_version: [7, 1, 431, -1],
            feature_flags: 0x03,
            ..Default::default()
        });
        pads.prepare_sc26_announce();
        pads.announce_all(&mut queue);

        let drain_special_tap = |queue: &mut InputQueue| -> bool {
            let mut out = Vec::new();
            queue.poll(std::time::Instant::now(), false, &mut out);
            out.into_iter().any(|p| {
                let d = p.data;
                d.len() >= 18
                    && u32::from_le_bytes([d[4], d[5], d[6], d[7]])
                        == nightjar_core::input::packets::magic::MULTI_CONTROLLER
                    && (u16::from_le_bytes([d[16], d[17]]) & (super::button::SPECIAL as u16)) != 0
            })
        };

        // 5a) Press Back alone, then release Back + press LB+RB+Start in the same HID report.
        st.lock()
            .unwrap()
            .reports
            .push_back(make_report(11, sc26_btn::MENU));
        assert_eq!(pads.poll_sc26(Some(&mut queue), true), None);
        let _ = drain_special_tap(&mut queue);
        st.lock()
            .unwrap()
            .reports
            .push_back(make_report(12, lb_rb_start));
        assert_eq!(
            pads.poll_sc26(Some(&mut queue), true),
            None,
            "synthetic Back-as-Guide tap must not complete Quit with LB+RB+Start"
        );
        assert!(
            drain_special_tap(&mut queue),
            "synthetic Guide tap must still be delivered when Back releases alongside LB+RB+Start"
        );

        // 5b) Press Back alone, then release Back + press Start in the same HID report.
        st.lock().unwrap().reports.push_back(make_report(13, 0));
        let _ = pads.poll_sc26(Some(&mut queue), true);
        st.lock()
            .unwrap()
            .reports
            .push_back(make_report(14, sc26_btn::MENU));
        assert_eq!(pads.poll_sc26(Some(&mut queue), true), None);
        let _ = drain_special_tap(&mut queue);
        st.lock()
            .unwrap()
            .reports
            .push_back(make_report(15, sc26_btn::VIEW));
        assert_eq!(
            pads.poll_sc26(Some(&mut queue), true),
            None,
            "synthetic Back-as-Guide tap must not complete Start+Back Menu chord"
        );
        assert!(
            drain_special_tap(&mut queue),
            "synthetic Guide tap must still be delivered when Back releases alongside Start"
        );

        // 5c) Genuine four-button Quit (Back held -> LB+RB+Back+Start) still triggers Quit.
        st.lock().unwrap().reports.push_back(make_report(16, 0));
        let _ = pads.poll_sc26(Some(&mut queue), true);
        st.lock()
            .unwrap()
            .reports
            .push_back(make_report(17, sc26_btn::MENU));
        assert_eq!(pads.poll_sc26(Some(&mut queue), true), None);
        st.lock()
            .unwrap()
            .reports
            .push_back(make_report(18, all_four));
        assert_eq!(
            pads.poll_sc26(Some(&mut queue), true),
            Some(Action::Quit),
            "genuine LB+RB+Back+Start hold with back_as_guide=true must still trigger Quit"
        );
    }

    #[test]
    fn zero_rumble_reaches_sc26_with_vibration_off() {
        use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        #[derive(Default)]
        struct St {
            outputs: Vec<Vec<u8>>,
        }
        struct Dev(Arc<Mutex<St>>);
        impl HidDevice for Dev {
            fn read_timeout(&mut self, _: &mut [u8], _: i32) -> Result<usize, String> {
                Ok(0)
            }
            fn write_output(&mut self, report: &[u8]) -> Result<usize, String> {
                self.0.lock().unwrap().outputs.push(report.to_vec());
                Ok(report.len())
            }
            fn send_feature_report(&mut self, report: &[u8]) -> Result<usize, String> {
                Ok(report.len())
            }
            fn get_feature_report(&mut self, _: &mut [u8]) -> Result<usize, String> {
                Ok(0)
            }
        }
        struct Backend(Arc<Mutex<St>>);
        impl HidBackend for Backend {
            fn enumerate_sc26(&self) -> Vec<HidDeviceInfo> {
                vec![HidDeviceInfo {
                    path: "sc26-stop-0".into(),
                    vid: 0x28DE,
                    pid: 0x1302,
                    usage_page: 0xFF00,
                    interface_number: 2,
                    busid: None,
                }]
            }
            fn open(&self, _: &str) -> Result<Box<dyn HidDevice>, String> {
                Ok(crate::steam_controller_2026::reporting_for_test(Dev(
                    Arc::clone(&self.0),
                )))
            }
        }

        let state = Arc::new(Mutex::new(St::default()));
        let mut pads = Gamepads {
            sc26: Sc26Manager::with_worker_backend(Arc::new(Backend(Arc::clone(&state)))),
            ..Default::default()
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while pads.sc26.count() == 0 {
            assert!(Instant::now() < deadline, "the SC26 worker did not link");
            let _ = pads.poll_sc26(None, false);
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = pads.poll_sc26(None, false);

        let on = [0x80, 0, 0xFF, 0xFF, 0x34, 0x12, 0, 0xCD, 0xAB, 0];
        let off = [0x80, 0, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0];
        pads.rumble(0, 0x1234, 0xABCD);
        let wait_for = |what: &str, done: &mut dyn FnMut() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !done() {
                assert!(Instant::now() < deadline, "timed out: {what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_for("rumble on", &mut || {
            state.lock().unwrap().outputs.iter().any(|o| o == &on)
        });
        pads.rumble_feel = nightjar_policy::rumble::RumbleFeel::Off;
        pads.rumble(0, 0, 0);
        wait_for("rumble off despite vibration off", &mut || {
            state.lock().unwrap().outputs.iter().any(|o| o == &off)
        });
        pads.sc26.shutdown();
    }
}
