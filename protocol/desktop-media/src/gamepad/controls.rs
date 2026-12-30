//! Gamepad release, Launch Curtain chord suppression, Guide-hold timing, and controller mouse helpers.

use nightjar_core::input::InputQueue;
use nightjar_core::input::packets::motion_type;
use sdl3_sys::everything::*;

use crate::controller_mouse::TickRules;
use crate::gamepad_types::*;
use nightjar_policy::controller::pad_shortcut::Gate;
use nightjar_policy::stick_pointer::StickPointer;

use super::pad::{GUIDE_TAP, Guide, gate_ms};
use super::protocol::send_state;
use super::{Action, Gamepads, quit_mask};

impl Gamepads {
    pub fn release(&mut self, queue: &mut InputQueue) {
        self.set_deck_imu_sending(false);
        let mask = self.active_mask();
        let forced_ctype = self.forced_ctype;
        for pad in &mut self.pads {
            pad.mouse.release(queue);
            pad.touchpad.release(queue);
            pad.cancel_touchpad_contacts_for(forced_ctype, queue);
            pad.raw_buttons = 0;
            pad.c_down = false;
            pad.raw_axes = [0; 6];
            pad.clickpad_swallowed = 0;
            pad.back_waiting = false;
            pad.guide = Guide::Up;
            pad.shortcut_gate = None;
            pad.buttons = 0;
            pad.lt = 0;
            pad.rt = 0;
            pad.ls = (0, 0);
            pad.rs = (0, 0);
            if pad.announced {
                send_state(pad, None, mask, queue);
                if pad.motion_rates[1].get() != 0 {
                    // The sensor's events stop reaching the PC as well: the game would go on
                    // turning with the last one.
                    let _ =
                        queue.send_controller_motion(pad.sent_as, motion_type::GYRO, 0.0, 0.0, 0.0);
                }
            }
        }
        self.sc26.release(mask, queue);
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
                pad.shortcut_gate = None;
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
            }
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
            if sc.chord.tick_shortcuts(gate_ms(now)) && !suppress_host {
                let mut buttons = sc.last_input.buttons;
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

    /// A Guide press, or a Select held back for a shortcut's combo, waits on [`Self::guide_tick`]:
    /// the stream loop wakes often until it is settled.
    pub fn guide_waiting(&self) -> bool {
        let waits = |guide: Guide, gate: Option<Gate>| {
            matches!(guide, Guide::Held(_) | Guide::Tapped(_))
                || gate.is_some_and(|gate| gate.due_in(0).is_some())
        };
        self.pads
            .iter()
            .any(|pad| waits(pad.guide, pad.shortcut_gate))
            || self
                .sc26
                .controllers()
                .iter()
                .any(|sc| waits(sc.chord.guide, sc.chord.shortcut_gate))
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
        use super::pad::{Guide, Pad};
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
            key: "test-pad".into(),
            name: "Test Pad".into(),
            mapping: Mapping::default(),
            raw_buttons: 0,
            raw_axes: [0; 6],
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
            touchpad_contacts: Vec::new(),
            deck_imu: None,
            rumble_failed: false,
        });
    }

    /// What the user chose for the controller's buttons in the stream menu.
    pub fn menu_buttons(&self) -> &nightjar_policy::stream_menu::Buttons {
        &self.menu_buttons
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
        self.sc26_radial = super::WheelCapture {
            button: button.map_or(0, |b| 1 << b.0),
            owner,
        };
    }

    /// Keep a short tap down across HID reports until the main loop's deferred release.
    pub fn sc26_radial_tap(
        &mut self,
        id: SDL_JoystickID,
        button: SDL_GamepadButton,
        down: bool,
        queue: &mut InputQueue,
    ) {
        let Some(c) = self.sc26.find_by_synthetic_id_mut(id) else {
            return;
        };
        #[cfg(target_os = "linux")]
        if self.local_steam_buttons && button == SDL_GAMEPAD_BUTTON_GUIDE {
            return;
        }
        use crate::steam_controller_2026::sdl_button_bit_to_moonlight;
        use nightjar_core::input::packets::button;
        let bit = sdl_button_bit_to_moonlight(1 << button.0);
        if !down && c.chord.radial_tap != bit {
            return;
        }
        c.chord.radial_tap = if down { bit } else { 0 };
        let index = c.index;
        // A different local button may have gone down during the tap timer.
        let mut buttons = c.last_input.buttons;
        #[cfg(target_os = "linux")]
        if self.local_steam_buttons {
            buttons &= !(button::SPECIAL | button::MISC);
        }
        if self.back_opens_menu {
            buttons &= !button::BACK;
        }
        if matches!(c.chord.guide, Guide::Held(_) | Guide::Opened) {
            buttons &= !sdl_button_bit_to_moonlight(c.chord.guide_bit);
        }
        let buttons = c.chord.visible_buttons(buttons);
        let sdl = self.sdl_reports(queue.controller_identity());
        self.sc26.send_buttons_override(
            index,
            self.active_mask(),
            self.motion,
            buttons,
            sdl,
            queue,
        );
    }

    pub fn is_sc26(&self, id: SDL_JoystickID) -> bool {
        self.sc26.has_synthetic_id(id)
    }

    /// The HID controller has no SDL handle. Its reports use positive Y for up.
    pub fn sc26_wheel_stick(&self, id: SDL_JoystickID) -> Option<(f32, f32)> {
        let input = &self.sc26.find_by_synthetic_id(id)?.last_input;
        let axis = |value: i16| (f32::from(value) / 32767.0).clamp(-1.0, 1.0);
        let stick = |(x, y)| (axis(x), -axis(y));
        let left = stick(input.left_stick);
        let right = stick(input.right_stick);
        Some(if left.0.hypot(left.1) >= right.0.hypot(right.1) {
            left
        } else {
            right
        })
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
        if let Some(c) = self.sc26.find_by_synthetic_id(id) {
            return crate::steam_controller_2026::moonlight_buttons_to_sdl_mask(
                c.last_input.buttons,
            ) & !exclude_bit
                != 0;
        }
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
            return false;
        }
        if let Some(sc) = self.sc26.find_by_synthetic_id(id) {
            return sc.chord.raw_buttons & !exclude_bit != 0;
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
