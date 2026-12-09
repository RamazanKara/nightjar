//! Host controller protocol reporting, arrival capabilities, battery, rumble, and DualSense triggers.
//!
//! Controller types, capability flags, and arrival/rumble reporting follow moonlight-qt's
//! `app/streaming/input/gamepad.cpp` (GPL-3.0, Cameron Gutman and contributors).

use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::{button, capability, motion_type};
use nightjar_core::session::InputHandle;
use nightjar_policy::controllers::Controllers;
use rubylight_protocol::ps_speaker_pcm::PS_SPEAKER_CAPABILITY;
use sdl3_sys::everything::*;

use crate::gamepad_types::*;
use crate::steam_controller_2026::{
    Sc26Manager, Sc26QueuedEvent, moonlight_buttons_to_sdl_mask, sc26_joystick_id,
    sdl_button_bit_to_moonlight, synth_removed_event,
};

use super::pad::Guide;
use super::{Action, Gamepads, Pad, quit_mask};

impl Gamepads {
    /// Rubylight's prepared controller list for a launch with `settings`: empty with "Controllers"
    /// Off, with One player the first controller as player 1 alone.
    pub fn launch_controllers(&self, settings: &crate::config::Settings) -> String {
        let players = Controllers::from_saved(settings.controllers, settings.multi_controller);
        let (_, forced_ctype) = nightjar_policy::controller::resolve_emulated_controller(
            &settings.emulated_controller,
            false,
        );
        let mut listed = 0u16;
        let mut entries: Vec<String> = self
            .pads
            .iter()
            .filter_map(|pad| {
                let sent = players.sent_index(pad.index)?;
                if listed & (1 << sent) != 0 {
                    return None;
                }
                listed |= 1 << sent;
                let (kind, buttons, mut caps) = describe_with(pad, forced_ctype);
                if !settings.controller_motion {
                    caps &= !(capability::ACCEL | capability::GYRO);
                }
                let kind = if kind == CTYPE_UNKNOWN {
                    CTYPE_XBOX
                } else {
                    kind
                };
                Some(format!("{sent}:{kind}:{caps}:{buttons}"))
            })
            .collect();
        entries.extend(self.sc26.launch_controllers(settings, &mut listed));
        entries.join(",")
    }

    /// The gamepad slots a launch sends as PlayStation controllers (`psmap`), as
    /// [`Self::launch_controllers`] numbers them; the launch masks it by the gamepad mask.
    pub fn launch_playstation_mask(&self, settings: &crate::config::Settings) -> u32 {
        let players = Controllers::from_saved(settings.controllers, settings.multi_controller);
        let (_, forced_ctype) = nightjar_policy::controller::resolve_emulated_controller(
            &settings.emulated_controller,
            false,
        );
        let sdl_mask = self
            .pads
            .iter()
            .fold(0, |mask, pad| match players.sent_index(pad.index) {
                Some(sent) if describe_with(pad, forced_ctype).0 == CTYPE_PS && sent < 16 => {
                    mask | (1 << sent)
                }
                _ => mask,
            });
        sdl_mask | self.sc26.launch_playstation_mask(settings)
    }

    /// Scans and probes physical SC26 devices outside the `InputQueue` mutex before stream start
    /// or reconnect announcement so `announce_all` performs zero blocking HID I/O under lock.
    pub fn prepare_sc26_announce(&mut self) {
        if self.sc26_disabled {
            return;
        }
        // Exclude Steam Virtual Gamepad (`28de:11ff`) from reserved SDL slots so a newly linked
        // physical SC26 claims its slot cleanly before the duplicate virtual pad is evicted below.
        let used: Vec<u8> = self
            .pads
            .iter()
            .filter(|p| !super::is_steam_virtual_gamepad(p.usb_id.0, p.usb_id.1))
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
        if self.suppresses_steam_virtual_gamepad() {
            let virtual_ids: Vec<SDL_JoystickID> = self
                .pads
                .iter()
                .filter(|p| super::is_steam_virtual_gamepad(p.usb_id.0, p.usb_id.1))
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
        for pad in self.pads.iter_mut().filter(|pad| !pad.refused) {
            announce(pad, mask, self.motion, forced_ctype, queue);
        }
        self.sc26.announce_all(mask, self.motion, queue);
    }

    pub fn announce_new(&mut self, queue: &mut InputQueue) {
        let mask = self.active_mask();
        let forced_ctype = self.forced_ctype;
        for pad in self
            .pads
            .iter_mut()
            .filter(|pad| !pad.announced && !pad.refused)
        {
            announce(pad, mask, self.motion, forced_ctype, queue);
        }
        self.sc26.announce_new(mask, self.motion, queue);
    }

    pub(crate) fn has_unannounced(&self) -> bool {
        self.pads.iter().any(|p| !p.announced && !p.refused) || self.sc26.has_unannounced()
    }

    /// Scans for hotplugged physical SC26 devices and drains HID input/battery reports outside the
    /// `InputQueue` mutex. Always flushes disconnects (`scan_removed`, `poll_removed`) and
    /// `cancelled_touches` when `input` is present, while gating new announcements and live
    /// `Input`/`Battery` reports on `send_live`. Locks `input` ONLY when there is actual host work.
    pub fn poll_sc26_handle(
        &mut self,
        input: Option<&InputHandle>,
        send_live: bool,
    ) -> Option<Action> {
        self.poll_sc26_with(send_live, |f| {
            if let Some(handle) = input {
                handle.input(f);
            }
        })
    }

    /// Scans for hotplugged physical SC26 devices and drains HID input/battery reports into `queue`.
    pub fn poll_sc26(&mut self, queue: Option<&mut InputQueue>, send_live: bool) -> Option<Action> {
        let mut queue = queue;
        self.poll_sc26_with(send_live, |f| {
            if let Some(q) = queue.as_deref_mut() {
                f(q);
            }
        })
    }

    /// Takes a one-time notice when macOS denied raw HID access to a physical SC26 controller
    /// due to missing Input Monitoring permission (`nightjar#336`).
    pub fn take_sc26_permission_notice(&mut self) -> Option<String> {
        self.sc26.take_permission_notice()
    }

    pub(crate) fn poll_sc26_with(
        &mut self,
        send_live: bool,
        mut with_queue: impl FnMut(&mut dyn FnMut(&mut InputQueue)),
    ) -> Option<Action> {
        if self.sc26_disabled && self.sc26.is_empty() {
            return None;
        }
        let mut used_buf = [0u8; MAX_PADS];
        let mut used_len = 0;
        for pad in &self.pads {
            if !super::is_steam_virtual_gamepad(pad.usb_id.0, pad.usb_id.1) && used_len < MAX_PADS
            {
                used_buf[used_len] = pad.index;
                used_len += 1;
            }
        }
        let before_scan = self.sc26.count();
        let (scan_removed, scan_removed_indices, scan_cancelled) = self.sc26.scan_ex(
            &self.arbitration,
            &used_buf[..used_len],
            self.one_player,
            self.controller_limit(),
            false,
        );
        self.sc26.probe_needed();
        let mut suppressed_slots = Vec::new();
        self.evict_steam_virtual_gamepads(&mut with_queue, &mut suppressed_slots);
        if !scan_removed_indices.is_empty() || self.sc26.count() != before_scan {
            self.assign_slots();
        }
        let before_drain = self.sc26.count();
        let mut drained = self.sc26.drain_reports(self.motion);
        let after_drain = self.sc26.count();
        let drain_removed_any = after_drain < before_drain || !drained.removed_slots.is_empty();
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

        let mut action = None;
        if send_live {
            action = self.apply_sc26_live_chords(&mut drained);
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
                            send_state(pad, mask, q);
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
                }
                if let Some(pending) = drained.take() {
                    let poll_removed = Sc26Manager::flush_drained_mode_with(
                        pending,
                        mask,
                        motion,
                        forced_ctype,
                        send_live,
                        q,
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
            .filter(|p| super::is_steam_virtual_gamepad(p.usb_id.0, p.usb_id.1))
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

    fn push_sc26_event(&mut self, event: SDL_Event) {
        const MAX_QUEUED: usize = 128;
        if self.sc26_events.len() >= MAX_QUEUED {
            self.sc26_events.drain(..self.sc26_events.len() + 1 - MAX_QUEUED);
        }
        self.sc26_events.push(event);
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
        // The chosen menu combo, Start+Back by default, is the only menu chord.
        let menu = menu_combo;
        let now = std::time::Instant::now();
        let mut action = None;

        for ev in &mut drained.events {
            let Sc26QueuedEvent::Input {
                index,
                decoded,
                touches,
                send_accel,
                send_gyro,
                ..
            } = ev
            else {
                continue;
            };
            let Some(c) = self.sc26.find_by_index_mut(*index) else {
                continue;
            };
            let sdl_buttons = moonlight_buttons_to_sdl_mask(decoded.buttons);
            let changed = sdl_buttons ^ c.chord.prev_live_buttons;
            c.chord.prev_live_buttons = sdl_buttons;

            let mut tapped_bit = 0u32;
            let mut neutralize = false;
            // Process non-Back buttons before Back so simultaneous HID presses (e.g. Start+Back+LB+RB
            // arriving in one 1 ms report while back_opens_menu is enabled) complete the quit/menu chord.
            let back_idx = SDL_GAMEPAD_BUTTON_BACK.0 as usize;
            let bit_order = (0..BUTTON_MAP.len())
                .filter(|&b| b != back_idx)
                .chain(std::iter::once(back_idx));
            for bit in bit_order {
                let flag = 1u32 << bit;
                if changed & flag == 0 {
                    continue;
                }
                let down = (sdl_buttons & flag) != 0;
                let is_guide = bit as i32 == SDL_GAMEPAD_BUTTON_GUIDE.0
                    || (back_as_guide && bit as i32 == SDL_GAMEPAD_BUTTON_BACK.0);
                if guide_hold.is_some() && is_guide {
                    match (down, c.chord.guide) {
                        (true, held) => {
                            if matches!(held, Guide::Tapped(_)) {
                                c.chord.raw_buttons &= !c.chord.guide_bit;
                            }
                            if c.chord.raw_buttons != 0 {
                                c.chord.guide = Guide::Passed;
                            } else {
                                c.chord.guide = Guide::Held(now);
                                c.chord.guide_bit = flag;
                                continue;
                            }
                        }
                        (false, Guide::Held(_)) => {
                            c.chord.raw_buttons |= flag;
                            c.chord.guide_bit = flag;
                            c.chord.guide = Guide::Tapped(now);
                            tapped_bit |= flag;
                            continue;
                        }
                        (false, Guide::Opened | Guide::Tapped(_)) => {
                            if c.chord.guide == Guide::Opened {
                                c.chord.guide = Guide::Up;
                            }
                            continue;
                        }
                        (false, Guide::Up | Guide::Passed) => c.chord.guide = Guide::Up,
                    }
                } else if down && matches!(c.chord.guide, Guide::Held(_)) {
                    c.chord.raw_buttons |= c.chord.guide_bit;
                    c.chord.guide = Guide::Passed;
                }

                if back_opens_menu && bit as i32 == SDL_GAMEPAD_BUTTON_BACK.0 {
                    if !down {
                        if std::mem::take(&mut c.chord.back_waiting) {
                            action = Some(Action::Menu);
                        }
                        continue;
                    }
                    let held = c.chord.raw_buttons | flag;
                    if held != quit && held != menu && held != menu_combo {
                        c.chord.back_waiting = c.chord.raw_buttons != 0
                            && ((held & !quit) == 0 || super::waits_for(held, menu_combo));
                        if !c.chord.back_waiting {
                            action = Some(Action::Menu);
                        }
                        continue;
                    }
                    c.chord.back_waiting = true;
                } else if down {
                    c.chord.raw_buttons |= flag;
                } else {
                    c.chord.raw_buttons &= !flag;
                }

                let held = c.chord.raw_buttons
                    | if c.chord.back_waiting {
                        1u32 << SDL_GAMEPAD_BUTTON_BACK.0
                    } else {
                        0
                    };
                if down && (held == quit || held == menu || (menu_combo != 0 && held == menu_combo)) {
                    action = Some(if held == quit {
                        Action::Quit
                    } else {
                        Action::Menu
                    });
                    c.chord.raw_buttons = 0;
                    c.chord.back_waiting = false;
                    c.chord.guide = Guide::Up;
                    neutralize = true;
                    break;
                }
            }

            if neutralize {
                drained.cancelled_touches.extend(c.take_cancelled_contacts());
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
            }
        }
        action
    }

    /// Routes host `0x5504` (`SteamHaptic`) directly to matching SC26 hardware.
    pub fn steam_haptic(&mut self, haptic: &rubylight_protocol::steam_controller::SteamHaptic) {
        if self.disable_rumble {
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
            send_state(pad, mask, queue);
            return;
        }
        let _ = queue.send_controller(u16::from(index), mask, 0, 0, 0, (0, 0), (0, 0));
    }

    /// Rumble from the host for gamepad `index`, on every controller sent as it; motor speeds 0-65535.
    pub fn rumble(&self, index: u16, low: u16, high: u16) {
        use nightjar_policy::rumble::shape;
        if self.disable_rumble {
            return;
        }
        for pad in self.sent_as(index) {
            if pad.audio.as_ref().is_some_and(|audio| audio.active())
                || pad.bt_audio.as_ref().is_some_and(|bt| bt.active())
            {
                continue;
            }
            // SAFETY: an open gamepad. A long duration; the host sends 0 to stop.
            unsafe {
                SDL_RumbleGamepad(
                    pad.handle,
                    shape(low, self.rumble_feel),
                    shape(high, self.rumble_feel),
                    30_000,
                )
            };
        }
    }

    pub fn rumble_triggers(&self, index: u16, left: u16, right: u16) {
        use nightjar_policy::rumble::shape;
        if self.disable_rumble {
            return;
        }
        for pad in self.sent_as(index) {
            // SAFETY: an open gamepad.
            unsafe {
                SDL_RumbleGamepadTriggers(
                    pad.handle,
                    shape(left, self.rumble_feel),
                    shape(right, self.rumble_feel),
                    30_000,
                )
            };
        }
    }

    /// Stops local rumble and trigger rumble across every open pad (e.g. when Quick Suspend pauses).
    pub fn stop_rumble(&self) {
        for pad in &self.pads {
            // SAFETY: open gamepads.
            unsafe {
                SDL_RumbleGamepad(pad.handle, 0, 0, 0);
                SDL_RumbleGamepadTriggers(pad.handle, 0, 0, 0);
            }
        }
    }

    pub fn set_led(&self, index: u16, r: u8, g: u8, b: u8) {
        for pad in self.sent_as(index) {
            // SAFETY: an open gamepad.
            unsafe { SDL_SetGamepadLED(pad.handle, r, g, b) };
            if let Some(audio) = &pad.audio {
                audio.send(pad.handle);
            }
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
        for pad in self.sent_as(index) {
            send_trigger_effect(pad, flags, type_left, type_right, left, right);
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
            if on && self.pads[idx].deck_imu.is_none() {
                let _ = self.attach_deck_imu_on_demand(idx);
            }
            let pad = &mut self.pads[idx];
            if let Some(deck_imu) = &mut pad.deck_imu {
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

    /// Stops every motor and sensor (stream end).
    pub fn reset(&mut self) {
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
                    pad.deck_imu = None;
                }
            }
            // SAFETY: open gamepads.
            unsafe {
                SDL_RumbleGamepad(pad.handle, 0, 0, 0);
                SDL_RumbleGamepadTriggers(pad.handle, 0, 0, 0);
                SDL_SetGamepadSensorEnabled(pad.handle, SDL_SENSOR_ACCEL, false);
                SDL_SetGamepadSensorEnabled(pad.handle, SDL_SENSOR_GYRO, false);
            }
            for rate in &pad.motion_rates {
                rate.set(0);
            }
            pad.announced = false;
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
        #[cfg(windows)]
        for sp in &mut self.suspended_pads {
            sp.reset_stream_state();
        }
        self.sc26.reset();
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
            let effect = trigger_effect(flags, type_left, type_right, left, right);
            SDL_SendGamepadEffect(pad.handle, effect.as_ptr().cast(), effect.len() as i32);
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

pub(super) fn send_state(pad: &Pad, mask: u16, queue: &mut InputQueue) {
    let deck_extra = pad
        .deck_imu
        .as_ref()
        .map_or(0, |imu| imu.extra_buttons());
    send_state_with_extra(pad, deck_extra, mask, queue);
}

pub(super) fn send_state_with_extra(
    pad: &Pad,
    deck_extra: u32,
    mask: u16,
    queue: &mut InputQueue,
) {
    if pad.refused {
        return;
    }
    let report = if pad.mouse.active {
        Report::default()
    } else {
        pad.report_with_extra(deck_extra)
    };
    let _ = queue.send_controller(
        u16::from(pad.sent_as),
        mask,
        pad_host_buttons(report.buttons, queue.controller_identity()),
        report.lt,
        report.rt,
        report.ls,
        report.rs,
    );
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn describe(pad: &Pad) -> (u8, u32, u16) {
    describe_with(pad, CTYPE_UNKNOWN)
}

pub(super) fn describe_with(pad: &Pad, forced_ctype: u8) -> (u8, u32, u16) {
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
        let effective = pad.mapping.effective_connect_as(forced_ctype);
        let kind = pad.mapping.arrival_type_with_override(detected, forced_ctype);
        let mut supported = 0u32;
        for (i, flag) in BUTTON_MAP.iter().enumerate() {
            if SDL_GamepadHasButton(pad.handle, SDL_GamepadButton(i as i32)) {
                supported |= pad.mapping.buttons[i].unwrap_or(*flag);
            }
        }
        let props = SDL_GetGamepadProperties(pad.handle);
        let has = |name: *const std::ffi::c_char| SDL_GetBooleanProperty(props, name, false);
        let mut caps = 0u16;
        if pad.plays_pcm() {
            caps |= nightjar_core::control::haptics::CAPABILITY;
        }
        if SDL_GamepadHasAxis(pad.handle, SDL_GAMEPAD_AXIS_LEFT_TRIGGER) {
            caps |= capability::ANALOG_TRIGGERS;
        }
        if has(SDL_PROP_GAMEPAD_CAP_RUMBLE_BOOLEAN) {
            caps |= capability::RUMBLE;
        }
        if has(SDL_PROP_GAMEPAD_CAP_TRIGGER_RUMBLE_BOOLEAN) {
            caps |= capability::TRIGGER_RUMBLE;
        }
        if has(SDL_PROP_GAMEPAD_CAP_RGB_LED_BOOLEAN) {
            caps |= capability::RGB_LED;
        }
        let touchpads = SDL_GetNumGamepadTouchpads(pad.handle);
        let deck_touchpads = pad.has_deck_imu() && matches!(effective, CTYPE_PS | CTYPE_STEAM);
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
        (kind, supported, arrival_capabilities_for(caps, effective))
    }
}

fn announce(pad: &mut Pad, mask: u16, motion: bool, forced_ctype: u8, queue: &mut InputQueue) {
    if pad.refused {
        return;
    }
    let (kind, supported, mut caps) = describe_with(pad, forced_ctype);
    if !motion {
        caps &= !(capability::ACCEL | capability::GYRO);
    }
    // A PlayStation controller that plays a speaker can take a host's speaker PCM (0x5602);
    // the queue keeps the flag only on a stream that has it, and only on the arrival.
    if kind == CTYPE_PS && pad.plays_pcm() {
        caps |= PS_SPEAKER_CAPABILITY;
    }
    // Which controller it is goes first, so the host can choose its virtual pad on arrival
    // (a Switch 2 Pro Controller its own); the queue sends it only to a host that takes it.
    if pad.usb_id != (0, 0) {
        let _ = queue.send_controller_identity(pad.sent_as, pad.usb_id.0, pad.usb_id.1);
    }
    let _ = queue.send_controller_arrival(pad.sent_as, mask, kind, supported, caps);
    pad.announced = true;
    if caps & capability::BATTERY_STATE != 0 {
        let mut percent = -1;
        let state = unsafe { SDL_GetGamepadPowerInfo(pad.handle, &mut percent) };
        send_battery(pad, state, percent, queue);
    }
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
            let default_launch = pads.launch_controllers(&Settings::default());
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
                &Mapping { connect_as: CTYPE_PS, ..Mapping::default() },
            );
            pads.pads[0].deck_imu = Some(DeckImu::new(PathBuf::from("test-deck-hidraw")));
            pads.refresh_deck_imu();
            assert_eq!(describe(&pads.pads[0]).2 & motion_caps, motion_caps);

            let with_motion = pads.launch_controllers(&Settings::default());
            let parsed_caps: u16 = with_motion.split(':').nth(2).unwrap().parse().unwrap();
            assert_eq!(parsed_caps & motion_caps, motion_caps);

            let no_motion = pads.launch_controllers(&Settings {
                controller_motion: false,
                ..Settings::default()
            });
            let parsed_no_motion: u16 = no_motion.split(':').nth(2).unwrap().parse().unwrap();
            assert_eq!(parsed_no_motion & motion_caps, 0);

            pads.set_motion(0, motion_type::ACCEL, 125, None);
            pads.set_motion(0, motion_type::GYRO, 250, None);
            assert_eq!(pads.pads[0].motion_rates[0].get(), 125);
            assert_eq!(pads.pads[0].motion_rates[1].get(), 250);

            pads.apply_pad_mapping(
                &key,
                &Mapping { connect_as: CTYPE_XBOX, ..Mapping::default() },
            );
            assert_eq!(describe(&pads.pads[0]).2 & motion_caps, 0);
            pads.set_motion(0, motion_type::GYRO, 250, None);
            assert_eq!(pads.pads[0].motion_rates[1].get(), 0);

            pads.apply_pad_mapping(
                &key,
                &Mapping { connect_as: CTYPE_PS, ..Mapping::default() },
            );
            pads.pads[0].deck_imu = Some(DeckImu::new(PathBuf::from("test-deck-hidraw")));
            pads.refresh_deck_imu();
            pads.set_motion(0, motion_type::GYRO, 250, None);
            pads.reset();
            assert!(pads.pads[0].has_deck_imu(), "device path kept across stream reset");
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
                &Mapping { connect_as: CTYPE_XBOX, ..Mapping::default() },
            );
            let (_, _, xbox_caps) = describe(&pads.pads[0]);
            assert_eq!(xbox_caps & (motion_caps | touch_caps), 0);
            assert!(!pads.pads[0].exposes_motion());

            pads.close_all();
            SDL_DetachVirtualJoystick(id);
            SDL_QuitSubSystem(SDL_INIT_GAMEPAD);
        }
    }

    #[test]
    fn poll_sc26_skips_assign_slots_on_steady_state_frames() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};
        use crate::steam_controller_2026::{HidBackend, HidDevice, HidDeviceInfo, Sc26Manager};
        use nightjar_policy::sc26_hid::{INPUT_REPORT_ID, INPUT_REPORT_SIZE, sc26_btn};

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
                Ok(Box::new(Dev(Arc::clone(&self.0))))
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
                    .find(|d| u32::from_le_bytes([d[4], d[5], d[6], d[7]]) == magic::CONTROLLER_ARRIVAL)
                    .expect("controller arrival packet");
                let kind = pkt[9];
                let caps = u16::from_le_bytes([pkt[10], pkt[11]]);
                (kind, caps)
            };

            // Under "auto", per-controller Connect as (PlayStation) is honored.
            let auto_settings = Settings::default();
            let listed_auto = pads.launch_controllers(&auto_settings);
            assert_eq!(listed_auto.split(':').nth(1).unwrap(), "2", "{listed_auto}");
            assert_eq!(pads.launch_playstation_mask(&auto_settings), 1);
            assert_eq!(arrival_of(&mut pads).0, CTYPE_PS);

            // Stream emulated_controller = "steam" overrides per-controller Connect as to Steam Controller.
            let steam_settings = Settings {
                emulated_controller: "steam".into(),
                ..Settings::default()
            };
            let listed_steam = pads.launch_controllers(&steam_settings);
            assert_eq!(listed_steam.split(':').nth(1).unwrap(), "4", "{listed_steam}");
            assert_eq!(pads.launch_playstation_mask(&steam_settings), 0);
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
            let listed_xbox = pads.launch_controllers(&xbox_settings);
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
}
