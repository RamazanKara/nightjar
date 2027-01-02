//! Gamepad release, Launch Curtain chord suppression, Guide-hold timing, and controller mouse helpers.

use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::motion_type;
use sdl3_sys::everything::*;

use crate::controller_mouse::TickRules;
use crate::gamepad_types::*;
use nightjar_policy::controller::pad_combo::gate_ms;
use nightjar_policy::stick_pointer::StickPointer;

use super::pad::{GUIDE_TAP, Guide};
use super::protocol::send_state;
use super::{Action, Gamepads, Pad, quit_mask};

impl Pad {
    /// Nothing is held any more, for the PC either.
    fn let_go(&mut self, forced_ctype: u8, mask: u16, queue: &mut InputQueue) {
        self.mouse.release(queue);
        self.touchpad.release(queue);
        self.cancel_touchpad_contacts_for(forced_ctype, queue);
        self.raw_buttons = 0;
        self.deck_extra_sdl = 0;
        self.c_down = false;
        self.raw_axes = [0; 6];
        self.clickpad_swallowed = 0;
        self.back_waiting = false;
        self.guide = Guide::Up;
        self.shortcut_gate = None;
        self.combo_gate = None;
        self.buttons = 0;
        self.lt = 0;
        self.rt = 0;
        self.ls = (0, 0);
        self.rs = (0, 0);
        if self.announced {
            send_state(self, None, mask, queue);
            if self.motion_rates[1].get() != 0 {
                // The sensor's events stop reaching the PC as well: the game would go on
                // turning with the last one.
                let _ =
                    queue.send_controller_motion(self.sent_as, motion_type::GYRO, 0.0, 0.0, 0.0);
            }
        }
    }
}

impl Gamepads {
    pub fn release(&mut self, queue: &mut InputQueue) {
        self.set_deck_imu_sending(false);
        let mask = self.active_mask();
        let forced_ctype = self.forced_ctype;
        for pad in &mut self.pads {
            pad.let_go(forced_ctype, mask, queue);
        }
        self.sc26.release(mask, self.guide_buttons(), queue);
    }

    /// The buttons that open the Control Center when held.
    fn guide_buttons(&self) -> u32 {
        let guide = 1 << SDL_GAMEPAD_BUTTON_GUIDE.0;
        match self.guide_hold {
            None => 0,
            Some(_) if self.back_as_guide && !self.back_opens_menu => {
                guide | 1 << SDL_GAMEPAD_BUTTON_BACK.0
            }
            Some(_) => guide,
        }
    }

    /// The same for the one controller the PC knows as `number`.
    pub(super) fn let_go_of(&mut self, number: u8, mask: u16, queue: &mut InputQueue) {
        self.set_deck_imu_sending(false);
        let forced_ctype = self.forced_ctype;
        let holds = |pad: &&mut Pad| pad.slot() == Some(number);
        for pad in self.pads.iter_mut().filter(holds) {
            pad.let_go(forced_ctype, mask, queue);
        }
        let guide = self.guide_buttons();
        self.sc26.release_number(number, mask, guide, queue);
    }

    /// Cancels pending local controller chords (Hold-Guide, Back-waiting, Start-hold controller
    /// mouse toggle) when window focus is lost while background controllers keep running, so a
    /// partial chord started while focused cannot fire after refocus. When `clear_curtain_buttons`
    /// is true (the Launch Curtain is down, so unfocused button releases are dropped), also clears
    /// tracked curtain button masks on SDL and SC26 controllers.
    pub fn clear_local_chords(&mut self, clear_curtain_buttons: bool) {
        for pad in &mut self.pads {
            pad.back_waiting = false;
            pad.mouse.cancel_hold();
            if clear_curtain_buttons || !matches!(pad.guide, Guide::Tapped(_)) {
                pad.guide = Guide::Up;
            }
            // A Select still waiting goes on to the PC with the controllers' other input.
            if clear_curtain_buttons {
                pad.raw_buttons = 0;
                pad.deck_extra_sdl = 0;
                pad.shortcut_gate = None;
                pad.combo_gate = None;
            } else {
                let raw = pad.raw_all_buttons();
                if let Some(gate) = &mut pad.combo_gate {
                    gate.off_sdl(raw);
                }
            }
        }
        for sc in self.sc26.controllers_mut() {
            sc.chord.back_waiting = false;
            if clear_curtain_buttons || !matches!(sc.chord.guide, Guide::Tapped(_)) {
                sc.chord.guide = Guide::Up;
            }
            if clear_curtain_buttons {
                sc.chord.raw_buttons = 0;
                sc.chord.pause_shortcuts();
            } else {
                sc.chord.pause_combos();
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn local_steam_buttons_enabled(&self) -> bool {
        self.local_steam_buttons
    }

    #[cfg(not(target_os = "linux"))]
    fn local_steam_buttons_enabled(&self) -> bool {
        false
    }

    /// Returns and clears any keyboard shortcut fired by a pending combo expiring in `guide_tick_mode`.
    pub fn take_tick_shortcut(&mut self) -> Option<super::Combo> {
        self.pending_tick_shortcut.take()
    }

    /// Releases any active or tapped button-combination target or physical tap on focus loss or
    /// local overlay open, sending updated reports whenever visible output changed.
    pub fn release_active_combos(&mut self, queue: &mut InputQueue) {
        let (pad_settings, forced_ctype, mask, motion) = (
            self.pad_settings(),
            self.forced_ctype,
            self.active_mask(),
            self.motion,
        );
        for i in 0..self.pads.len() {
            let raw_all = self.pads[i].raw_all_buttons();
            let changed = self.pads[i]
                .combo_gate
                .as_mut()
                .is_some_and(|gate| gate.off_sdl(raw_all));
            if changed && self.pads[i].announced {
                self.pads[i].update_with(pad_settings, forced_ctype);
                let pad = &self.pads[i];
                send_state(
                    pad,
                    self.peers(pad.id, queue.controller_identity()),
                    mask,
                    queue,
                );
            }
        }
        let local_steam = self.local_steam_buttons_enabled();
        let mut sc26_release: Vec<(u8, u32)> = Vec::new();
        for sc in self.sc26.controllers_mut() {
            let changed = sc.chord.pause_combos();
            if changed && sc.announced && !sc.refused {
                let buttons =
                    sc26_post_escape(sc.last_input.buttons, local_steam, self.back_opens_menu);
                sc26_release.push((sc.index, sc.chord.visible_buttons(buttons)));
            }
        }
        for (index, buttons) in sc26_release {
            let sdl = self.sdl_reports(queue.controller_identity());
            self.sc26
                .send_buttons_override(index, mask, motion, buttons, sdl, queue);
        }
    }

    /// Tracks local escape chords (Menu, Quit, Hold-Guide) while the Launch Curtain hides the PC
    /// screen, without sending controller state or short Guide taps to the host.
    pub fn handle_curtain(&mut self, event: &SDL_Event) -> Option<Action> {
        let back_as_guide = self.back_as_guide && !self.back_opens_menu;
        let back_opens_menu = self.back_opens_menu;
        let guide_hold = self.guide_hold;
        let quit = quit_mask(self.quit_combo);
        let menu_combo = super::menu_combo_mask(self.menu_combo, self.quit_combo);
        // Start+Back by default, and then Start+Back+LB+RB as well.
        let menu = super::menu_also_mask(self.menu_combo, self.quit_combo);
        // SAFETY: union members read by event type.
        unsafe {
            let kind = SDL_EventType(event.r#type);
            if !matches!(
                kind,
                SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_BUTTON_UP
            ) {
                return None;
            }
            let b = event.gbutton;
            if usize::from(b.button) >= BUTTON_MAP.len() {
                return None;
            }
            if let Some(sc) = self.sc26.find_by_synthetic_id_mut(b.which) {
                return step_curtain_chord(
                    &mut sc.chord.raw_buttons,
                    &mut sc.chord.back_waiting,
                    &mut sc.chord.guide,
                    &mut sc.chord.guide_bit,
                    b.button,
                    b.down,
                    back_as_guide,
                    back_opens_menu,
                    guide_hold,
                    quit,
                    menu,
                    menu_combo,
                );
            }
            let pad = self.find(b.which)?;
            step_curtain_chord(
                &mut pad.raw_buttons,
                &mut pad.back_waiting,
                &mut pad.guide,
                &mut pad.guide_bit,
                b.button,
                b.down,
                back_as_guide,
                back_opens_menu,
                guide_hold,
                quit,
                menu,
                menu_combo,
            )
        }
    }

    /// Holding Guide, on the stream loop's tick: true when a Guide held for the setting's time opens
    /// the stream menu. A short press's release goes out here once the PC has seen it down (unless
    /// `suppress_host` is set while the Launch Curtain hides the screen).
    pub fn guide_tick(&mut self, now: std::time::Instant, queue: &mut InputQueue) -> bool {
        self.guide_tick_mode(now, false, queue)
    }

    pub fn guide_tick_mode(
        &mut self,
        now: std::time::Instant,
        suppress_host: bool,
        queue: &mut InputQueue,
    ) -> bool {
        let (pad_settings, forced_ctype, mask, motion) = (
            self.pad_settings(),
            self.forced_ctype,
            self.active_mask(),
            self.motion,
        );
        let mut open = false;
        let rules = self.shortcut_rules(!suppress_host);
        for i in 0..self.pads.len() {
            let pad = &mut self.pads[i];
            let mut changed = false;
            match pad.guide {
                Guide::Held(at)
                    if self
                        .guide_hold
                        .is_some_and(|hold| now.duration_since(at) >= hold) =>
                {
                    pad.guide = Guide::Opened;
                    open = true;
                }
                Guide::Tapped(at) if suppress_host || now.duration_since(at) >= GUIDE_TAP => {
                    pad.raw_buttons &= !pad.guide_bit;
                    pad.guide = Guide::Up;
                    if !suppress_host {
                        pad.update_with(pad_settings, forced_ctype);
                        changed = true;
                    }
                }
                _ => {}
            }
            if pad
                .combo_gate
                .as_mut()
                .is_some_and(|gate| gate.tick(&self.button_combos, now))
                && !suppress_host
            {
                let (visible_sdl, _) = pad.combo_visible_sdl(pad.raw_all_buttons());
                let (fired, _) = pad.step_shortcuts(visible_sdl, rules, now);
                if let Some(combo) = fired {
                    self.pending_tick_shortcut = Some(combo);
                }
                pad.update_with(pad_settings, forced_ctype);
                changed = true;
            }
            if pad
                .shortcut_gate
                .as_mut()
                .is_some_and(|gate| gate.tick(gate_ms(now)))
                && !suppress_host
            {
                pad.update_with(pad_settings, forced_ctype);
                changed = true;
            }
            if changed {
                let pad = &self.pads[i];
                send_state(
                    pad,
                    self.peers(pad.id, queue.controller_identity()),
                    mask,
                    queue,
                );
            }
        }
        let local_steam = self.local_steam_buttons_enabled();
        let mut sc26_release: Vec<(u8, u32)> = Vec::new();
        for sc in self.sc26.controllers_mut() {
            match sc.chord.guide {
                Guide::Held(at)
                    if self
                        .guide_hold
                        .is_some_and(|hold| now.duration_since(at) >= hold) =>
                {
                    sc.chord.guide = Guide::Opened;
                    open = true;
                }
                Guide::Tapped(at) if suppress_host || now.duration_since(at) >= GUIDE_TAP => {
                    let released_bit = sc.chord.guide_bit;
                    sc.chord.raw_buttons &= !released_bit;
                    sc.chord.guide = Guide::Up;
                    if !suppress_host {
                        let clear_mask = if pad_settings.back_as_guide
                            && released_bit == (1u32 << SDL_GAMEPAD_BUTTON_BACK.0)
                        {
                            nightjar_core::input::packets::button::SPECIAL
                                | nightjar_core::input::packets::button::BACK
                        } else {
                            crate::steam_controller_2026::sdl_button_bit_to_moonlight(released_bit)
                        };
                        let mut buttons = sc.last_input.buttons & !clear_mask;
                        if self.back_opens_menu {
                            buttons &= !nightjar_core::input::packets::button::BACK;
                        }
                        sc26_release.push((sc.index, sc.chord.visible_buttons(buttons)));
                    }
                }
                _ => {}
            }
            let tap_ended = sc.chord.radial_tap.is_some_and(|(_, at)| {
                suppress_host || now.saturating_duration_since(at) >= super::RADIAL_START_TAP_HOLD
            });
            if tap_ended {
                sc.chord.radial_tap = None;
            }
            let combo_ticked = sc.chord.tick_combos(&self.button_combos, gate_ms(now));
            if combo_ticked && !suppress_host {
                let raw =
                    sc26_post_escape(sc.last_input.buttons, local_steam, self.back_opens_menu);
                let post_combo_ml = sc
                    .chord
                    .combo_gate
                    .as_ref()
                    .map_or(raw, |g| g.output(raw).physical);
                let post_combo_sdl =
                    nightjar_policy::controller::pad_combo::moonlight_mask_to_sdl(post_combo_ml);
                if let Some(sc_gate) = &mut sc.chord.shortcut_gate
                    && let Some(combo) = sc_gate.step(post_combo_sdl, rules.assigned, gate_ms(now)).fired
                {
                    self.pending_tick_shortcut = Some(combo);
                }
            }
            if (combo_ticked || sc.chord.tick_shortcuts(gate_ms(now)) || tap_ended)
                && !suppress_host
            {
                let mut buttons =
                    sc26_post_escape(sc.last_input.buttons, local_steam, self.back_opens_menu);
                if matches!(sc.chord.guide, Guide::Held(_) | Guide::Opened) {
                    buttons &= !crate::steam_controller_2026::sdl_button_bit_to_moonlight(
                        sc.chord.guide_bit,
                    );
                }
                sc26_release.push((sc.index, sc.chord.visible_buttons(buttons)));
            }
        }
        for (index, buttons) in sc26_release {
            let sdl = self.sdl_reports(queue.controller_identity());
            self.sc26
                .send_buttons_override(index, mask, motion, buttons, sdl, queue);
        }
        open
    }

    /// A Guide press, a Select held back for a shortcut's combo, or a pending/tapping button
    /// combination waits on [`Self::guide_tick`]: the stream loop wakes often until settled.
    pub fn guide_waiting(&self) -> bool {
        self.pads.iter().any(|pad| {
            matches!(pad.guide, Guide::Held(_) | Guide::Tapped(_))
                || pad.shortcut_gate.is_some_and(|g| g.due_in(0).is_some())
                || pad.combo_gate.is_some_and(|g| g.waiting())
        }) || self.sc26.controllers().iter().any(|sc| {
            sc.chord.radial_tap.is_some()
                || matches!(sc.chord.guide, Guide::Held(_) | Guide::Tapped(_))
                || sc
                    .chord
                    .shortcut_gate
                    .is_some_and(|g| g.due_in(0).is_some())
                || sc.chord.combo_gate.is_some_and(|g| g.due_in(0).is_some())
        })
    }

    pub fn update_mouse(
        &mut self,
        pointer: Option<&mut StickPointer>,
        queue: &mut InputQueue,
    ) -> bool {
        self.update_mouse_at(std::time::Instant::now(), pointer, queue)
    }

    /// The picture's lines from now on, 0 where a stick may turn a game's view
    /// (`nightjar_policy::controller::state_machine::mouse_picture_speed`).
    pub fn set_mouse_lines(&mut self, lines: i32) {
        self.mouse_lines = lines;
    }

    /// Advances controller-emulated mouse ticks at the caller-supplied monotonic timestamp `now`
    /// so both the poller thread and deterministic unit tests share one clock reading per tick.
    /// With `pointer` the sticks move this device's pointer and send positions, else relative moves.
    pub fn update_mouse_at(
        &mut self,
        now: std::time::Instant,
        mut pointer: Option<&mut StickPointer>,
        queue: &mut InputQueue,
    ) -> bool {
        let mut active = false;
        let rules = TickRules {
            scrolling: self.analog_scrolling,
            precision: self.mouse_fixed_step,
            sensitivity_percent: self.mouse_emulation_sensitivity,
            lines: self.mouse_lines,
        };
        for pad in &mut self.pads {
            if pad.refused {
                continue;
            }
            active |= pad.mouse.active;
            pad.mouse
                .tick(pad.report(), rules, pointer.as_deref_mut(), now, queue);
        }
        active
    }

    /// The relative moves the controller mouse sent since the last call, added up, from the main
    /// loop's ticks and from those it lent the controllers for.
    pub fn take_mouse_moves(&mut self) -> (i32, i32) {
        self.pads.iter_mut().fold((0, 0), |sum, pad| {
            let (x, y) = std::mem::take(&mut pad.mouse.moved);
            (sum.0 + x, sum.1 + y)
        })
    }

    /// Remaining time until the next 250 Hz controller-mouse tick, or `None` when inactive.
    pub fn mouse_next_tick_in(&self, now: std::time::Instant) -> Option<std::time::Duration> {
        self.pads
            .iter()
            .filter_map(|pad| pad.mouse.next_tick_in(now))
            .min()
    }

    /// Test-only: pushes a synthetic gamepad with active controller mouse emulation and preset
    /// stick deflection (no SDL handle) for `direct_motion` poller tests.
    #[cfg(test)]
    pub(crate) fn push_test_mouse_pad(&mut self, ls: (i16, i16), rs: (i16, i16)) {
        use crate::gamepad_types::Mapping;
        use sdl3_sys::everything::{SDL_GAMEPAD_BUTTON_GUIDE, SDL_JoystickID};
        let mut mouse = crate::controller_mouse::Mouse::default();
        mouse.active = true;
        self.pads.push(Pad {
            audio: None,
            bt_audio: None,
            id: SDL_JoystickID(self.pads.len() as u32 + 1),
            handle: std::ptr::null_mut(),
            index: self.pads.len() as u8,
            sent_as: 0,
            who: nightjar_policy::controller::player_order::Who::new("test-pad", ""),
            key: "test-pad".into(),
            name: "Test Pad".into(),
            mapping: Mapping::default(),
            raw_buttons: 0,
            deck_extra_sdl: 0,
            raw_axes: [0; 6],
            triggers_elsewhere: Default::default(),
            usb_id: (0, 0),
            steam_virtual: false,
            #[cfg(target_os = "macos")]
            apple_puck: false,
            c_down: false,
            mouse,
            touchpad: crate::controller_mouse::Touchpad::default(),
            buttons: 0,
            lt: 0,
            rt: 0,
            ls,
            rs,
            motion_rates: Default::default(),
            game_light: Default::default(),
            announced: true,
            refused: false,
            has_touchpad_click: false,
            clickpad_swallowed: 0,
            back_waiting: false,
            guide: Guide::Up,
            guide_bit: 1 << SDL_GAMEPAD_BUTTON_GUIDE.0,
            shortcut_gate: None,
            combo_gate: None,
            touchpad_contacts: Vec::new(),
            deck_imu: None,
            rumble_failed: false,
            #[cfg(any(windows, test))]
            trigger_motors: None,
        });
    }

    /// What the user chose for the controller's buttons in the stream menu.
    pub fn menu_buttons(&self) -> &nightjar_policy::stream_menu::Buttons {
        &self.menu_buttons
    }

    /// How long Guide is held for the Control Center, if it is.
    pub fn guide_hold(&self) -> Option<std::time::Duration> {
        self.guide_hold
    }

    /// The chosen "Buttons to show/hide the Control Center".
    pub fn menu_combo(&self) -> crate::config::GamepadMenuCombo {
        self.menu_combo
    }

    /// The buttons the open Control Center holds back for its combo (`menu_combo::Gate`), as
    /// `1 << SDL_GamepadButton` bits: 0 for Start+Back, which the menu takes as it always has
    /// (Back closes it), and for Unset.
    pub fn menu_gate_mask(&self) -> u32 {
        match self.menu_combo {
            crate::config::GamepadMenuCombo::StartSelect => 0,
            menu => super::menu_combo_mask(menu, self.quit_combo),
        }
    }

    /// Whether `button` is a shoulder pressed while the Start+Back that opened the Control Center are
    /// still down: the rest of Start+Back+LB+RB, held as on Android. The open menu leaves it alone,
    /// or it would send the clipboard (LB) or open the commands (RB).
    pub fn finishes_menu_chord(&self, id: SDL_JoystickID, button: u8) -> bool {
        let button = i32::from(button);
        if self.menu_combo != crate::config::GamepadMenuCombo::StartSelect
            || (button != SDL_GAMEPAD_BUTTON_LEFT_SHOULDER.0
                && button != SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER.0)
        {
            return false;
        }
        let chord = [SDL_GAMEPAD_BUTTON_START, SDL_GAMEPAD_BUTTON_BACK];
        if let Some(pad) = self.pads.iter().find(|p| p.id == id) {
            return !pad.handle.is_null()
                // SAFETY: `pad.handle` is an open gamepad on the UI thread.
                && chord.iter().all(|b| unsafe { SDL_GetGamepadButton(pad.handle, *b) });
        }
        self.sc26.find_by_synthetic_id(id).is_some_and(|sc| {
            chord
                .iter()
                .all(|b| sc.chord.prev_live_buttons & 1 << b.0 != 0)
        })
    }

    pub fn quit_combo(&self) -> crate::config::GamepadQuitCombo {
        self.quit_combo
    }

    /// Whether Back opens the stream controls, as the settings chose.
    pub fn back_opens_menu(&self) -> bool {
        self.back_opens_menu
    }

    /// Any controller drives the mouse.
    pub fn mouse_active(&self) -> bool {
        self.pads.iter().any(|pad| pad.mouse.active)
    }

    /// The stream menu's controller mouse switch, as in V+ PC: the first controller's mouse turns
    /// on, or every active one turns off. None without a controller the PC takes.
    pub fn toggle_mouse(&mut self, queue: &mut InputQueue) -> Option<bool> {
        if self.mouse_active() {
            for pad in self.pads.iter_mut().filter(|pad| pad.mouse.active) {
                pad.mouse.toggle(queue);
            }
            return Some(false);
        }
        let first = self.pads.iter_mut().find(|pad| !pad.refused)?;
        Some(first.mouse.toggle(queue))
    }

    pub fn release_mouse(&mut self, id: SDL_JoystickID, queue: &mut InputQueue) {
        let forced_ctype = self.forced_ctype;
        if let Some(pad) = self.find(id) {
            pad.mouse.release(queue);
            pad.touchpad.release(queue);
            pad.cancel_touchpad_contacts_for(forced_ctype, queue);
        }
    }

    /// Reserve just this button in the next live Steam Controller poll. HID state still goes
    /// straight to the PC, while the physical transitions drive the same wheel as SDL.
    pub fn set_sc26_radial_button(
        &mut self,
        button: Option<SDL_GamepadButton>,
        owner: Option<u32>,
    ) {
        #[cfg(target_os = "linux")]
        let local_only = self.local_steam_buttons && button == Some(SDL_GAMEPAD_BUTTON_GUIDE);
        #[cfg(not(target_os = "linux"))]
        let local_only = false;
        self.sc26_radial = super::WheelCapture {
            local_only,
            button: button.map_or(0, |b| 1 << b.0),
            owner,
        };
    }

    pub fn is_sc26(&self, id: SDL_JoystickID) -> bool {
        self.sc26.has_synthetic_id(id)
    }

    /// One change per batch. A later report after release belongs to the game.
    pub fn take_sc26_wheel_stick(&mut self, id: SDL_JoystickID) -> Option<(f32, f32)> {
        self.sc26
            .find_by_synthetic_id_mut(id)?
            .chord
            .radial_stick
            .take()
    }

    pub fn finish_sc26_wheel(&mut self) {
        for c in self.sc26.controllers_mut() {
            c.finish_wheel();
        }
    }

    /// Whether any button other than `exclude` is currently held on the controller identified by
    /// `id` (checks both tracked `raw_buttons` and live SDL button state when available), so
    /// chords pressed before Start (such as Select+Start or Select+LB+RB+Start) pass through
    /// immediately instead of being withheld by the Hold-Start radial wheel.
    pub fn has_other_button_held(&self, id: SDL_JoystickID, exclude: SDL_GamepadButton) -> bool {
        let exclude_bit = if exclude.0 >= 0 && exclude.0 < 32 {
            1u32 << (exclude.0 as u32)
        } else {
            0
        };
        // A direct HID press reaches the wheel only if its own report armed it.
        if let Some(pad) = self.pads.iter().find(|p| p.id == id) {
            if pad.raw_buttons & !exclude_bit != 0 {
                return true;
            }
            if !pad.handle.is_null() {
                // SAFETY: `pad.handle` is an open gamepad on the UI thread.
                unsafe {
                    for b in 0..SDL_GAMEPAD_BUTTON_COUNT.0 {
                        if b != exclude.0 && SDL_GetGamepadButton(pad.handle, SDL_GamepadButton(b))
                        {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }
}

#[allow(clippy::too_many_arguments)]
fn step_curtain_chord(
    raw_buttons: &mut u32,
    back_waiting: &mut bool,
    guide_state: &mut Guide,
    guide_bit: &mut u32,
    button: u8,
    down: bool,
    back_as_guide: bool,
    back_opens_menu: bool,
    guide_hold: Option<std::time::Duration>,
    quit: u32,
    menu: u32,
    menu_combo: u32,
) -> Option<Action> {
    let flag = 1u32 << button;
    let guide = i32::from(button) == SDL_GAMEPAD_BUTTON_GUIDE.0
        || (back_as_guide && i32::from(button) == SDL_GAMEPAD_BUTTON_BACK.0);
    if guide_hold.is_some() && guide {
        match (down, *guide_state) {
            (true, _) if *raw_buttons != 0 => *guide_state = Guide::Passed,
            (true, _) => {
                *guide_state = Guide::Held(std::time::Instant::now());
                *guide_bit = flag;
                return None;
            }
            (false, Guide::Held(_) | Guide::Opened | Guide::Tapped(_)) => {
                *guide_state = Guide::Up;
                return None;
            }
            (false, Guide::Up | Guide::Passed) => *guide_state = Guide::Up,
        }
    } else if down && matches!(*guide_state, Guide::Held(_)) {
        *raw_buttons |= *guide_bit;
        *guide_state = Guide::Passed;
    }
    if back_opens_menu && i32::from(button) == SDL_GAMEPAD_BUTTON_BACK.0 {
        if !down {
            return std::mem::take(back_waiting).then_some(Action::Menu);
        }
        let held = *raw_buttons | flag;
        if held != quit && held != menu && held != menu_combo {
            *back_waiting =
                *raw_buttons != 0 && (held & !quit == 0 || super::waits_for(held, menu));
            return (!*back_waiting).then_some(Action::Menu);
        }
        *back_waiting = true;
    } else if down {
        *raw_buttons |= flag;
    } else {
        *raw_buttons &= !flag;
    }
    let held = *raw_buttons
        | if *back_waiting {
            1 << SDL_GAMEPAD_BUTTON_BACK.0
        } else {
            0
        };
    if down && (held == quit || held == menu || (menu_combo != 0 && held == menu_combo)) {
        *raw_buttons = 0;
        *back_waiting = false;
        *guide_state = Guide::Up;
        return Some(if held == quit {
            Action::Quit
        } else {
            Action::Menu
        });
    }
    None
}

fn sc26_post_escape(mut buttons: u32, _local_steam_buttons: bool, back_opens_menu: bool) -> u32 {
    #[cfg(target_os = "linux")]
    if _local_steam_buttons {
        use nightjar_core::input::packets::button;
        buttons &= !(button::SPECIAL | button::MISC);
    }
    if back_opens_menu {
        buttons &= !nightjar_core::input::packets::button::BACK;
    }
    buttons
}
