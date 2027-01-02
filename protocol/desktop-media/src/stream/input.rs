//! Keyboard, mouse, touch and controller events while streaming.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct KeyInput {
    pub(super) code: u16,
    pub(super) modifiers: u8,
    pub(super) flags: u8,
}

/// Swaps macOS Command (`LGUI`/`RGUI`) and Option (`LALT`/`RALT`) scancodes and held modifier
/// bits so physical Command acts as Windows Alt and physical Option acts as the Windows key.
pub(crate) fn swap_macos_modifier_key(
    scancode: SDL_Scancode,
    held: SDL_Keymod,
) -> (SDL_Scancode, SDL_Keymod) {
    let swapped_scancode = match scancode {
        SDL_SCANCODE_LGUI => SDL_SCANCODE_LALT,
        SDL_SCANCODE_RGUI => SDL_SCANCODE_RALT,
        SDL_SCANCODE_LALT => SDL_SCANCODE_LGUI,
        SDL_SCANCODE_RALT => SDL_SCANCODE_RGUI,
        other => other,
    };
    let mask = SDL_KMOD_LGUI.0 | SDL_KMOD_RGUI.0 | SDL_KMOD_LALT.0 | SDL_KMOD_RALT.0;
    let mut mods = held.0 & !mask;
    if held.0 & SDL_KMOD_LGUI.0 != 0 {
        mods |= SDL_KMOD_LALT.0;
    }
    if held.0 & SDL_KMOD_RGUI.0 != 0 {
        mods |= SDL_KMOD_RALT.0;
    }
    if held.0 & SDL_KMOD_LALT.0 != 0 {
        mods |= SDL_KMOD_LGUI.0;
    }
    if held.0 & SDL_KMOD_RALT.0 != 0 {
        mods |= SDL_KMOD_RGUI.0;
    }
    (swapped_scancode, SDL_Keymod(mods))
}

/// Whether Linux/Windows streams fall back to the shared touch engine in Direct mouse mode
/// when the connected PC does not advertise native multi-touch (`facts.touch == false`).
pub(super) fn desktop_touch_fallback(host_touch: bool) -> bool {
    cfg!(any(target_os = "linux", target_os = "windows")) && !host_touch
}

/// Whether SDL's synthetic touch-mouse events (`SDL_TOUCH_MOUSEID`) must be suppressed so they
/// do not double-fire or jump alongside native touch or the shared touch engine.
pub(super) fn suppress_touch_mouse(host_touch: bool) -> bool {
    host_touch
        || cfg!(any(
            target_os = "ios",
            target_os = "linux",
            target_os = "windows"
        ))
}

/// Whether SDL's synthetic pen-mouse events (`SDL_PEN_MOUSEID`) must be suppressed.
/// On Linux/Windows when the PC lacks native pen/touch, pens keep using `SDL_PEN_MOUSEID`.
pub(super) fn suppress_pen_mouse(host_touch: bool) -> bool {
    host_touch || cfg!(target_os = "ios")
}

/// Whether `which` is an SDL synthetic mouse ID that should be suppressed under the current
/// touch/pen suppression flags.
pub(super) fn suppressed_synthetic_mouse(
    which: SDL_MouseID,
    suppress_touch: bool,
    suppress_pen: bool,
) -> bool {
    (suppress_touch && which == SDL_TOUCH_MOUSEID) || (suppress_pen && which == SDL_PEN_MOUSEID)
}

/// Window size in display-independent logical points (adjusting for HiDPI display scale != 100%)
/// so tap-slop and two-finger scroll thresholds feel consistent across display scales.
unsafe fn desktop_logical_window_size(window: *mut SDL_Window) -> (f32, f32) {
    let mut win_size = (0, 0);
    // SAFETY: caller passes a live `SDL_Window` on the main thread.
    let (display_scale, density_raw) = unsafe {
        SDL_GetWindowSize(window, &mut win_size.0, &mut win_size.1);
        (
            SDL_GetWindowDisplayScale(window),
            SDL_GetWindowPixelDensity(window),
        )
    };
    let (win_w, win_h) = (win_size.0.max(1) as f32, win_size.1.max(1) as f32);
    let density = if density_raw > 0.0 { density_raw } else { 1.0 };
    let ppp = if display_scale > 0.0 {
        display_scale
    } else {
        density
    };
    let pt_scale = density / ppp;
    ((win_w * pt_scale).max(1.0), (win_h * pt_scale).max(1.0))
}

/// Whether SDL made this finger of a device with a path of its own: a pen the PC takes as a
/// pen, and on iPhone and iPad the mouse. Sent too, one stroke reaches the PC twice.
pub(super) fn synthetic_finger(touch: SDL_TouchID, native_pen: bool) -> bool {
    (cfg!(target_os = "ios") && touch == SDL_MOUSE_TOUCHID)
        || (native_pen && touch == SDL_PEN_TOUCHID)
}

/// Whether the stream has the fingers on its picture: with the mouse and keyboard. An iPhone's or
/// iPad's are also the on-screen controller and the taps, so there they stay in a co-op stream,
/// which captures nothing; its PC leaves out what isn't a controller.
pub(super) fn fingers_go_out(own_touch: bool, captured: bool, in_game: bool) -> bool {
    captured || (own_touch && in_game)
}

/// The event filter and the main loop must agree on keys reserved for Nightjar.
pub(super) fn remote_key(apple_tv: bool, which: SDL_KeyboardID) -> bool {
    apple_tv && which == SDL_KeyboardID(0)
}

/// tvOS synthesizes these pointer events from indirect touch, even with touch input off.
/// Keep them available to local UI and leave real SDL mouse IDs alone.
pub(super) fn remote_touch_mouse_event(apple_tv: bool, event: &SDL_Event) -> bool {
    if !apple_tv {
        return false;
    }
    // SAFETY: union fields read by event type.
    unsafe {
        match SDL_EventType(event.r#type) {
            SDL_EVENT_MOUSE_MOTION => event.motion.which == SDL_TOUCH_MOUSEID,
            SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                event.button.which == SDL_TOUCH_MOUSEID
            }
            _ => false,
        }
    }
}

/// A physical Right Alt and its bit on every chord stand for Right GUI together.
/// Windows' added AltGr Ctrl is already filtered by the keyboard hook or SDL. A
/// Ctrl still present here is a real one and must survive the remap.
pub(crate) fn right_alt_to_meta(
    scancode: SDL_Scancode,
    held: SDL_Keymod,
) -> (SDL_Scancode, SDL_Keymod) {
    let key = if scancode == SDL_SCANCODE_RALT {
        SDL_SCANCODE_RGUI
    } else {
        scancode
    };
    let mods = if held & SDL_KMOD_RALT != 0 {
        SDL_Keymod((held.0 & !SDL_KMOD_RALT.0) | SDL_KMOD_RGUI.0)
    } else {
        held
    };
    (key, mods)
}

/// Maps macOS Command (`LGUI`/`RGUI`) scancodes and held modifier bits to Control
/// (`LCTRL`/`RCTRL`) so Command+C/V/Z act like Ctrl+C/V/Z on the PC. Physical Control stays
/// Control and Option stays Option.
pub(crate) fn command_as_ctrl_key(
    scancode: SDL_Scancode,
    held: SDL_Keymod,
) -> (SDL_Scancode, SDL_Keymod) {
    let mapped_scancode = match scancode {
        SDL_SCANCODE_LGUI => SDL_SCANCODE_LCTRL,
        SDL_SCANCODE_RGUI => SDL_SCANCODE_RCTRL,
        other => other,
    };
    let mask = SDL_KMOD_LGUI.0 | SDL_KMOD_RGUI.0;
    let mut mods = held.0 & !mask;
    if held.0 & SDL_KMOD_LGUI.0 != 0 {
        mods |= SDL_KMOD_LCTRL.0;
    }
    if held.0 & SDL_KMOD_RGUI.0 != 0 {
        mods |= SDL_KMOD_RCTRL.0;
    }
    (mapped_scancode, SDL_Keymod(mods))
}

/// What a key sends to the PC, or None for a key without a Windows code.
pub(super) fn key_input(
    scancode: SDL_Scancode,
    held: SDL_Keymod,
    system_keys: bool,
    right_alt_as_meta: bool,
    swap_macos_modifiers: bool,
    command_as_ctrl: bool,
) -> Option<KeyInput> {
    let (scancode, held) = if command_as_ctrl {
        command_as_ctrl_key(scancode, held)
    } else if swap_macos_modifiers {
        swap_macos_modifier_key(scancode, held)
    } else {
        (scancode, held)
    };
    // Exclude local GUI keys before applying the explicit Right Alt mapping.
    let held = if system_keys {
        held
    } else {
        SDL_Keymod(held.0 & !SDL_KMOD_GUI.0)
    };
    let (mapped, held) = if right_alt_as_meta && !(swap_macos_modifiers && !command_as_ctrl) {
        right_alt_to_meta(scancode, held)
    } else {
        (scancode, held)
    };
    let (code, flags) = keymap::virtual_key(mapped, system_keys || mapped != scancode)?;
    let has = |flag: SDL_Keymod| held.0 & flag.0 != 0;
    let mut modifiers = 0u8;
    if has(SDL_KMOD_CTRL) {
        modifiers |= modifier::CTRL;
    }
    if has(SDL_KMOD_ALT) {
        modifiers |= modifier::ALT;
    }
    if has(SDL_KMOD_SHIFT) {
        modifiers |= modifier::SHIFT;
    }
    if has(SDL_KMOD_GUI) {
        modifiers |= modifier::META;
    }
    Some(KeyInput {
        code,
        modifiers,
        flags,
    })
}

/// The PC's button for an SDL mouse button, or None for one it doesn't get.
pub(super) fn mouse_button_code(button: u8, nav_buttons: bool) -> Option<u8> {
    match i32::from(button) {
        SDL_BUTTON_LEFT => Some(mouse_button::LEFT),
        SDL_BUTTON_MIDDLE => Some(mouse_button::MIDDLE),
        SDL_BUTTON_RIGHT => Some(mouse_button::RIGHT),
        SDL_BUTTON_X1 if nav_buttons => Some(mouse_button::X1),
        SDL_BUTTON_X2 if nav_buttons => Some(mouse_button::X2),
        _ => None,
    }
}

/// Whether pointer motion and the wheel go to the PC: captured and in front. A stream that opened
/// behind another window is captured before it is focused (`capture_on_focus`), and a pointer
/// passing over it then must not move or scroll the PC.
/// The events an audio-only session acts on: closing the window ends it, and the window's
/// focus and the audio devices (a headset's microphone) still count. Keys, pointers and
/// controllers stay on this device.
pub(super) fn audio_only_handles(kind: SDL_EventType) -> bool {
    matches!(
        kind,
        SDL_EVENT_QUIT
            | SDL_EVENT_WINDOW_CLOSE_REQUESTED
            | SDL_EVENT_RENDER_DEVICE_RESET
            | SDL_EVENT_RENDER_DEVICE_LOST
            | SDL_EVENT_WINDOW_FOCUS_LOST
            | SDL_EVENT_WINDOW_FOCUS_GAINED
            | SDL_EVENT_AUDIO_DEVICE_ADDED
            | SDL_EVENT_AUDIO_DEVICE_REMOVED
            | SDL_EVENT_AUDIO_DEVICE_FORMAT_CHANGED
            // Controllers still stay on this device, but their shared list must follow hotplug.
            | SDL_EVENT_GAMEPAD_ADDED
            | SDL_EVENT_GAMEPAD_REMOVED
            // For Nightjar's own chords only (audio_only_chord); no key goes to the PC.
            | SDL_EVENT_KEY_DOWN
            | SDL_EVENT_KEY_UP
    )
}

/// The chords an audio-only session keeps: disconnect, full screen and minimize. The rest are about
/// input, the picture or the clipboard, which it does not have.
pub(super) fn audio_only_chord(action: Option<crate::shortcuts::Action>) -> bool {
    use crate::shortcuts::Action;
    matches!(
        action,
        Some(Action::Disconnect | Action::Fullscreen | Action::Minimize)
    )
}

pub(super) fn pointer_goes_out(captured: bool, focused: bool) -> bool {
    captured && focused
}

/// Whether a mouse button event goes to the PC: presses require capture and focus, while
/// releases also pass if the button is currently held in `mouse_down` so none stays stuck.
pub(super) fn mouse_button_goes_out(
    captured: bool,
    focused: bool,
    down: bool,
    was_down: bool,
) -> bool {
    if down {
        pointer_goes_out(captured, focused)
    } else {
        pointer_goes_out(captured, focused) || was_down
    }
}

/// Reconciles a key or mouse button event that `DirectMotion` already sent to the host.
/// Returns `true` when the press was recorded as currently held (i.e. not already released
/// by `raise_all_keys()` or a subsequent `SENT` release).
pub(super) fn reconcile_sent_press<T: Eq + std::hash::Hash>(
    held: &mut HashSet<T>,
    item: T,
    down: bool,
    still_down_in_filter: bool,
) -> bool {
    if down {
        if still_down_in_filter {
            held.insert(item);
            return true;
        }
    } else {
        held.remove(&item);
    }
    false
}

/// Whether a key event goes to the PC: presses require capture and focus, while releases also
/// pass if the key is currently held in `keys_down` so none stays stuck.
pub(super) fn key_goes_out(captured: bool, focused: bool, down: bool, was_down: bool) -> bool {
    if down {
        captured && focused
    } else {
        (captured && focused) || was_down
    }
}

/// A wheel turn as the PC's high-resolution scroll. SDL gives a trackpad's turn in fractions of a
/// notch; the queue carries the fraction to the next turn. `shift_wheel_vertical` is the setting
/// that keeps a Mac's wheel vertical while Shift is held ([`crate::sdl::wheel_turn_under_shift`]),
/// `scroll_speed` the one that scales every turn, in percent.
pub(super) fn send_wheel(
    w: &SDL_MouseWheelEvent,
    shift_wheel_vertical: bool,
    scroll_speed: u32,
    filter: impl FnOnce((f32, f32)) -> (f32, f32),
    q: &mut nightjar_core::input::InputQueue,
) {
    let turn = crate::sdl::wheel_turn(w);
    // SAFETY: SDL's modifier state, readable from any thread.
    let shift = || unsafe { SDL_GetModState() } & SDL_KMOD_SHIFT != 0;
    let shifted = if cfg!(target_os = "macos") && shift_wheel_vertical && shift() {
        crate::sdl::wheel_turn_under_shift(turn)
    } else {
        turn
    };
    // The axis lock counts in the trackpad's own notches, so it comes before the scaling.
    let (x, y) = filter(shifted);
    let speed = scroll_factor(scroll_speed);
    let _ = q.send_wheel_turn(f64::from(x) * speed, f64::from(y) * speed);
}

/// What Scroll speed multiplies a wheel turn by; a value from a hand-edited file stays in the
/// slider's range.
pub(super) fn scroll_factor(scroll_speed: u32) -> f64 {
    f64::from(scroll_speed.clamp(1, 300)) / 100.0
}

pub(super) fn panel_direct_rules(
    mut rules: direct_motion::Rules,
    shortcuts: Option<&shortcut_panel::Shortcuts>,
) -> direct_motion::Rules {
    if let Some(panel) = shortcuts {
        if panel.blocks_direct_keys() {
            rules.keys = None;
        }
        if panel.blocks_direct_clicks() {
            rules.clicks = None;
        }
    }
    rules
}

impl Streaming {
    /// Whether macOS Command keys act as Control in this stream.
    pub(super) fn command_as_ctrl(&self) -> bool {
        cfg!(target_os = "macos")
            && self.settings.macos_command_key == crate::config::MacCommandKey::Ctrl
    }

    /// Whether Apple Command↔Alt and Option↔Win modifier swapping is active for this stream.
    pub(super) fn swap_macos_modifiers(&self) -> bool {
        cfg!(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )) && self.settings.swap_macos_modifiers
    }

    /// What the input filter may send while the loop waits in the present: what this loop would
    /// send itself, with nothing changing it meanwhile (`direct_motion::Rules`).
    pub(super) fn direct_rules(&self, window: *mut SDL_Window) -> direct_motion::Rules {
        // SAFETY: a live window.
        let focused = unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0 };
        let pads_focused = crate::handheld::overlay::controllers_here(focused);
        // A microphone-only session sends the PC no input at all.
        let held = self.split_input_held();
        let ours = self.captured
            && self.focused
            && !self.menu_visible
            && !held
            && !self.audio_only()
            && !self.agent_approval_holds_cursor;
        let rules = direct_motion::Rules {
            keys: ours.then_some(direct_motion::KeyRules {
                system_keys: self.system_keys(),
                right_alt_as_meta: self.settings.right_alt_as_meta,
                swap_macos_modifiers: self.swap_macos_modifiers(),
                command_as_ctrl: self.command_as_ctrl(),
            }),
            clicks: if !ours || self.agent_banner_pointer_active {
                None
            } else if self.absolute {
                self.direct_pointer(window)
                    .map(|map| direct_motion::ClickRules {
                        nav_buttons: self.settings.mouse_nav_buttons,
                        shift_wheel_vertical: self.settings.shift_wheel_vertical,
                        scroll_speed: self.settings.scroll_speed,
                        pointer: Some(map),
                    })
            } else {
                Some(direct_motion::ClickRules {
                    nav_buttons: self.settings.mouse_nav_buttons,
                    shift_wheel_vertical: self.settings.shift_wheel_vertical,
                    scroll_speed: self.settings.scroll_speed,
                    pointer: None,
                })
            },
            // The launch curtain's A and B are the main loop's (`curtain_press`).
            pads: (!self.menu_visible || self.split_pads_play())
                && !held
                && !self.curtain_down()
                && self.facts.role != AppRole::RemoteMonitor
                && self.settings.controllers
                && !self.audio_only()
                && (pads_focused || self.settings.background_controllers),
            pads_local_actions: local_controller_action_allowed(pads_focused),
            stick_points: self.stick_may_point(),
            right_drag: self.camera_drag_enabled()
                && self.mouse_auto.as_ref().is_some_and(|auto| {
                    auto.policy.locked().is_none()
                        && (self.absolute || auto.camera != mouse_mode::CameraDrag::Idle)
                }),
        };
        panel_direct_rules(rules, self.mobile.shortcuts.as_deref())
    }

    /// Desktop pointer mode: the map the input filter sends the pointer's positions with during a
    /// present, for a captured, focused stream. None while the main loop would do more with a move
    /// or a click than send it: something of ours can be under the pointer, a warp's own motion is
    /// still to come, or the next motion switches automatic mouse mode to relative input.
    fn direct_pointer(&self, window: *mut SDL_Window) -> Option<mouse_mode::PointerMap> {
        let ours_under_it = self.curtain_down()
            || self.interactive_hud_visible()
            || self.radial_wheel_visible
            || self.floating_button_enabled()
            || self.lens_reads_texture();
        let auto_acts = self.mouse_auto.as_ref().is_some_and(|auto| {
            auto.camera != mouse_mode::CameraDrag::Idle
                || auto.policy.awaiting_relative(recovery::now_ms())
        });
        // iOS reads clicks for its text fields as well.
        if cfg!(target_os = "ios")
            || ours_under_it
            || auto_acts
            || self.direct_motion.pending_warps().expected(Instant::now())
        {
            return None;
        }
        // SAFETY: a live window.
        let renderer = unsafe { SDL_GetRenderer(window) };
        (!renderer.is_null()).then(|| self.pointer_map(window, renderer))
    }

    /// Syncs direct Steam Deck HID emission with stream input rules and Quick Suspend state,
    /// starts the hidraw reader on Steam Deck announce independently of motion settings,
    /// and flushes any pending back-grip/pad-click button transitions.
    pub fn sync_deck_imu(&self, window: *mut SDL_Window, pads: &mut Gamepads) {
        pads.set_feedback_allowed(self.rumble_allowed());
        let sending = self.direct_rules(window).pads && !self.quick_suspend.paused();
        pads.set_deck_imu_sending(sending);
        if sending {
            let input = self.session.input_handle();
            pads.ensure_deck_imu_started(&input, &self.shared.waker());
            pads.flush_deck_extra_buttons(&input);
        }
    }

    /// "Mute in background" and session-lock muting: silences playback while the OS session is
    /// locked (regardless of `mute_on_focus_loss` or window focus) or while unfocused with
    /// `mute_on_focus_loss` enabled. Audio keeps playing as silence so it stays in step; with
    /// that setting the output closes after a moment (`Audio::follow_background`).
    pub fn audio_follows_focus(&self, focused: bool) {
        let muted = audio_should_mute(
            self.session_locked,
            self.settings.mute_on_focus_loss,
            focused,
        );
        self.shared.background_muted.store(muted, Ordering::Relaxed);
        // iOS and tvOS hand the sound on by themselves, and an output opened again behind another
        // app would take it back.
        let unused = self.settings.mute_on_focus_loss
            && !focused
            && !cfg!(any(target_os = "ios", target_os = "tvos"));
        output_unused(
            &self.shared.output_unused_us,
            unused,
            nightjar_core::session::now_us(),
        );
    }

    /// The computer was locked or unlocked: the microphone and the sound are muted meanwhile, and
    /// then as they were before.
    pub fn follow_session_lock(&mut self, locked: bool, focused: bool, pads: &mut Gamepads) {
        let muted = lock_mutes(&mut self.muted_before_lock, locked, self.microphone_muted);
        self.mute_microphone(muted, pads);
        self.set_session_locked(locked, focused);
    }

    /// Updates session-lock mute state independently of `mute_on_focus_loss`, and re-evaluates
    /// playback mute against the current window focus.
    fn set_session_locked(&mut self, locked: bool, focused: bool) {
        self.session_locked = locked;
        self.audio_follows_focus(focused);
    }

    pub(super) fn focus_returned(&mut self, window: *mut SDL_Window, timestamp: u64, moved: bool) {
        self.focused = true;
        self.focus_gained_at = timestamp;
        // NSDistributedNotificationCenter can miss an unlock notification; re-read when locked.
        #[cfg(target_os = "macos")]
        if self.session_locked
            && let Some(locked) = super::macos_activity::screen_locked()
        {
            self.set_session_locked(locked, true);
        }
        // The player may come from the system's touch settings.
        self.taps_kept = finger_taps::system_keeps_taps();
        self.audio_follows_focus(true);
        if self.captured && !self.overlay_capture.any_open() && !self.agent_approval_holds_cursor {
            self.capture(window, true, !moved);
        }
    }

    /// Handles one SDL event while streaming.
    pub fn handle(
        &mut self,
        event: &SDL_Event,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        pads: &mut Gamepads,
    ) {
        self.remote_slide(event);
        if self.handle_remote_pointer_event(event, window, renderer)
            || remote_touch_mouse_event(cfg!(target_os = "tvos"), event)
        {
            return;
        }
        // SAFETY: every event starts with its type; SDL is up.
        let (kind, now) = unsafe { (SDL_EventType(event.r#type), SDL_GetTicksNS()) };
        let pointer = pointer_goes_out(self.captured, self.focused) && !self.menu_visible;
        let pads_out = !self.menu_visible
            && (self.pads_focused() || self.settings.background_controllers)
            && self.sends_controllers();
        if late_input::waited_for_the_pc(kind, direct_motion::sent(event), pointer, pads_out)
            && let Some((kind, waited)) = self.lateness.late(event, now)
        {
            self.session.input(|q| q.note_arrival(kind, waited));
        }
        self.handle_event(event, window, renderer, pads);
        // Automatic mouse mode: motion queued behind this click as relative input started.
        self.motion_after_click(event);
    }

    #[cfg(target_os = "ios")]
    fn follows_pointer(&self) -> bool {
        // Legacy Duo also needs a tap to confirm a notice without geometry.
        self.facts.text_input && self.settings.keyboard_follows_text_fields
    }

    fn handle_event(
        &mut self,
        event: &SDL_Event,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        pads: &mut Gamepads,
    ) {
        // SAFETY: union members read by event type.
        unsafe {
            let kind = SDL_EventType(event.r#type);
            if self.touchpad_swallows(event) {
                return;
            }
            // macOS: hiding or minimizing gives the Mac's shortcuts back even when an audio-only
            // session drops the event below.
            #[cfg(target_os = "macos")]
            if self.audio_only()
                && matches!(kind, SDL_EVENT_WINDOW_MINIMIZED | SDL_EVENT_WINDOW_HIDDEN)
            {
                self.direct_motion.set_mac_system_keys(window, false);
            }
            if self.audio_only() && !audio_only_handles(kind) {
                return;
            }
            match kind {
                // Closing an audio-only window goes back to the PCs; quitting still quits.
                SDL_EVENT_WINDOW_CLOSE_REQUESTED if self.audio_only() => {
                    #[cfg(target_os = "macos")]
                    self.direct_motion.set_mac_system_keys(window, false);
                    self.exit = Some(Exit::User);
                }
                SDL_EVENT_QUIT if self.audio_only() => {
                    #[cfg(target_os = "macos")]
                    self.direct_motion.set_mac_system_keys(window, false);
                    self.exit.get_or_insert(Exit::CloseWindow);
                }
                SDL_EVENT_QUIT | SDL_EVENT_WINDOW_CLOSE_REQUESTED => {
                    #[cfg(target_os = "macos")]
                    self.direct_motion.set_mac_system_keys(window, false);
                    self.exit = Some(Exit::CloseWindow);
                }
                SDL_EVENT_RENDER_DEVICE_RESET | SDL_EVENT_RENDER_DEVICE_LOST => {
                    let reason = render_device_ended(kind).expect("a render device event");
                    eprintln!("nightjar: {reason}");
                    self.note_render_device_lost(reason.into());
                }
                SDL_EVENT_WINDOW_RESIZED | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED => {
                    if let Some(panel) = &mut self.mobile.shortcuts {
                        panel.state.clear_pen_touch();
                    }
                    #[cfg(target_os = "ios")]
                    {
                        // Release contacts in the old coordinate space once per resize gesture.
                        if self.mobile.resize_at.replace(Instant::now()).is_none() {
                            self.raise_all_keys_with_pad_mask(pads.active_mask());
                        }
                        // Rotation can swap the edges without changing the physical panel.
                        self.mobile.last_video_rect = None;
                        self.text_field.cancel_tap();
                        self.needs_redraw = true;
                    }
                    #[cfg(any(windows, target_os = "linux"))]
                    {
                        self.last_output_size = (0, 0);
                    }
                    self.sync_confinement(window);
                }
                SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP => {
                    if !direct_motion::sent(event) && !event.key.repeat {
                        self.direct_motion.note_human_input();
                    }
                    self.key(&event.key, direct_motion::sent(event), window, pads);
                }
                SDL_EVENT_TEXT_INPUT if !event.text.text.is_null() => {
                    let text = std::ffi::CStr::from_ptr(event.text.text).to_string_lossy();
                    self.text(&text);
                }
                SDL_EVENT_KEYMAP_CHANGED => self.report_keyboard_layout(),
                // What this app put there came from the PC or its own controls.
                SDL_EVENT_CLIPBOARD_UPDATE if !event.clipboard.owner => {
                    if let Some(step) = self
                        .clipboard_sync
                        .as_mut()
                        .map(|sync| sync.changed(Instant::now()))
                    {
                        self.clipboard_sync_step(step);
                    }
                }
                SDL_EVENT_WINDOW_FOCUS_LOST => {
                    // Unconditional: even without capture (or with a stale grab), losing focus is
                    // never the PC's keyboard anymore.
                    #[cfg(target_os = "macos")]
                    self.direct_motion.set_mac_system_keys(window, false);
                    self.focused = false;
                    #[cfg(target_os = "macos")]
                    self.mac_window.focus_lost();
                    self.close_remote_pointer();
                    if system_keys::masks_release(
                        !self.system_keys(),
                        self.lone_modifier,
                        false,
                        self.focus_gained_at,
                    ) {
                        self.mask_lone_modifier();
                    }
                    self.audio_follows_focus(false);
                    automatic_mouse::release_on_focus_loss(
                        self.mouse_auto.as_ref().map(|auto| auto.camera),
                        || {
                            self.raise_all_keys_with_pad_mask(pads.active_mask());
                            self.controllers_lost(pads);
                            if self.captured {
                                self.set_capture(window, false);
                                self.captured = true; // recapture on focus
                                self.in_game = true;
                            }
                        },
                    );
                }
                SDL_EVENT_WINDOW_MINIMIZED | SDL_EVENT_WINDOW_HIDDEN
                    if cfg!(any(target_os = "macos", target_os = "tvos")) =>
                {
                    self.close_remote_pointer();
                    #[cfg(target_os = "macos")]
                    self.direct_motion.set_mac_system_keys(window, false);
                }
                SDL_EVENT_WINDOW_FOCUS_GAINED => {
                    #[cfg(target_os = "macos")]
                    if self
                        .follow_mac_window(window, Some(event.window.timestamp))
                        .is_some()
                    {
                        return;
                    }
                    self.focus_returned(window, event.window.timestamp, false);
                }
                SDL_EVENT_MOUSE_MOTION => {
                    let m = event.motion;
                    self.direct_motion.track_unfiltered_motion(m);
                    if self.fingers_go_out() && self.suppresses_synthetic_mouse(m.which) {
                        return;
                    }
                    if !self.captured && !crate::handheld::gamescope() && !SDL_CursorVisible() {
                        SDL_ShowCursor();
                    }
                    // The filter sent a marked one (`direct_motion`): its position is out already.
                    if direct_motion::sent(event) {
                        return;
                    }
                    let to_pc = pointer_goes_out(self.captured, self.focused);
                    if to_pc {
                        self.direct_motion.note_human_motion();
                        if self.absolute {
                            if self.start_camera_drag(window, &m) {
                                return;
                            }
                            if self.motion_switches_to_relative(m.which) {
                                self.switch_on_motion(window, (m.xrel, m.yrel));
                                return;
                            }
                        }
                    }
                    // Replay a saved movement only at its turn. A shortcut can
                    // read the pointer before an earlier click. After release,
                    // the move stays local and only in this focused window.
                    if direct_motion::preserved_motion(&m)
                        && self.absolute
                        && self.focused
                        && !self.menu_visible
                        && !self.agent_approval_holds_cursor
                        && (self.captured || SDL_GetMouseFocus() == window)
                    {
                        self.warp_pointer(window, m.x, m.y);
                    }
                    if !to_pc {
                        return;
                    }
                    if self.absolute {
                        let map = self.pointer_map(window, renderer);
                        #[cfg(target_os = "ios")]
                        if self.follows_pointer() {
                            self.text_field.mouse(kind, m.which, m.x, m.y, &map);
                        }
                        self.send_absolute_position(map.reference(m.x, m.y));
                    } else {
                        self.direct_motion
                            .send(m.xrel, m.yrel, self.settings.mouse_speed);
                    }
                }
                SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                    let b = event.button;
                    if direct_motion::sent(event) {
                        if let Some(button) =
                            mouse_button_code(b.button, self.settings.mouse_nav_buttons)
                        {
                            #[cfg(target_os = "ios")]
                            if button == mouse_button::LEFT
                                && self.captured
                                && self.focused
                                && self.follows_pointer()
                            {
                                // The filter already sent this captured click to the PC.
                                self.text_field.relative_mouse(
                                    kind,
                                    b.which,
                                    direct_motion::click_motion(event, self.direct_motion.counts()),
                                );
                            }
                            reconcile_sent_press(
                                &mut self.mouse_down,
                                button,
                                b.down,
                                self.direct_motion.is_sent_button_down(button),
                            );
                            if cfg!(target_os = "tvos") && button == mouse_button::LEFT {
                                self.physical_left_in_mouse_down =
                                    self.mouse_down.contains(&button);
                            }
                            self.mouse_buttons_changed(window);
                        }
                        return;
                    }
                    if self.fingers_go_out() && self.suppresses_synthetic_mouse(b.which) {
                        return;
                    }
                    #[cfg(target_os = "macos")]
                    if b.down && !self.focused {
                        super::mac_window::cocoa::activate_window(window);
                    }
                    if !self.captured {
                        if self.agent_approval_holds_cursor {
                            return;
                        }
                        self.direct_motion.note_human_input();
                        if b.down
                            && !self.curtain_down()
                            && !self.virtual_keyboard_visible
                            && !self.radial_wheel_visible
                        {
                            if let Some(why) = self.no_input_hint() {
                                self.show_toast(why);
                                return;
                            }
                            // The first click only takes the pointer; the launch curtain's buttons
                            // have it while the curtain is down.
                            self.overlay_capture.note_explicit_capture(true);
                            self.set_capture(window, true);
                            if self.absolute {
                                self.absolute_position(b.x, b.y, window, renderer);
                            }
                        }
                        return;
                    }
                    self.direct_motion.note_human_input();
                    let Some(button) = mouse_button_code(b.button, self.settings.mouse_nav_buttons)
                    else {
                        return;
                    };
                    if !mouse_button_goes_out(
                        self.captured,
                        self.focused,
                        b.down,
                        self.mouse_down.contains(&button),
                    ) {
                        return;
                    }
                    #[cfg(target_os = "ios")]
                    if button == mouse_button::LEFT && self.follows_pointer() {
                        if self.absolute {
                            let map = self.pointer_map(window, renderer);
                            self.text_field.mouse(kind, b.which, b.x, b.y, &map);
                            if b.down
                                && text_field::request(true, false, &self.plan.info.capabilities)
                                    .field_rect
                            {
                                // The picture can pan under a stationary pointer.
                                self.send_absolute_position(map.reference(b.x, b.y));
                            }
                        } else {
                            self.text_field.relative_mouse(
                                kind,
                                b.which,
                                direct_motion::click_motion(event, self.direct_motion.counts()),
                            );
                        }
                    }
                    if b.down {
                        self.mouse_down.insert(button);
                    } else {
                        self.mouse_down.remove(&button);
                        if !cfg!(target_os = "tvos") || button != mouse_button::LEFT {
                            self.direct_motion.clear_sent_button(button);
                        }
                    }
                    if cfg!(target_os = "tvos") && button == mouse_button::LEFT {
                        self.physical_left_in_mouse_down = b.down;
                        self.direct_motion.physical_click(button, b.down);
                    } else if !self
                        .mobile
                        .shortcuts
                        .as_ref()
                        .is_some_and(|p| p.holds_button(button))
                    {
                        self.session.input(|q| {
                            let _ = q.send_mouse_button(button, b.down);
                        });
                    }
                    if button == mouse_button::RIGHT
                        && !matches!(b.which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID)
                        && self.camera_drag_enabled()
                    {
                        if b.down {
                            if let Some(auto) = self.mouse_auto.as_mut() {
                                auto.press_right(mouse_mode::CameraPress {
                                    window: b.windowID.0,
                                    origin: (b.x, b.y),
                                });
                            }
                        } else {
                            self.end_camera_drag(window);
                        }
                    }
                    // The release reaches the PC before any switch it allows.
                    self.mouse_buttons_changed(window);
                }
                SDL_EVENT_MOUSE_WHEEL => {
                    if !pointer_goes_out(self.captured, self.focused) || direct_motion::sent(event)
                    {
                        return;
                    }
                    self.direct_motion.note_human_input();
                    let vertical = self.settings.shift_wheel_vertical;
                    let speed = self.settings.scroll_speed;
                    let direct_motion = &self.direct_motion;
                    self.session.input(|q| {
                        send_wheel(
                            &event.wheel,
                            vertical,
                            speed,
                            |t| direct_motion.filter_wheel(t),
                            q,
                        )
                    });
                }
                SDL_EVENT_FINGER_DOWN
                | SDL_EVENT_FINGER_MOTION
                | SDL_EVENT_FINGER_UP
                | SDL_EVENT_FINGER_CANCELED => {
                    // A tap opens the Control Center also where nothing goes to the PC.
                    let goes_out = self.fingers_go_out() || self.touches_beside_keyboard();
                    if !self.focused || self.audio_only() || !(goes_out || finger_taps::OFFERED) {
                        return;
                    }
                    let f = event.tfinger;
                    if synthetic_finger(f.touchID, self.facts.touch) {
                        return;
                    }
                    // Ignore indirect touch devices (e.g. macOS Force Touch trackpads); only direct
                    // touchscreens may drive on-screen controls or screen-touch input.
                    if SDL_GetTouchDeviceType(f.touchID) != SDL_TOUCH_DEVICE_DIRECT {
                        return;
                    }
                    #[cfg(target_os = "ios")]
                    if kind == SDL_EVENT_FINGER_DOWN
                        && self.captured
                        && !self.absolute
                        && !self.overlay_capture.any_open()
                        && !self.agent_approval_holds_cursor
                        && self.mobile.retry_mouse
                        && SDL_HasMouse()
                        && !SDL_GetWindowRelativeMouseMode(window)
                    {
                        self.set_capture(window, true);
                        // A refused retry must leave touch controls usable.
                        self.mobile.retry_mouse = false;
                        if SDL_GetWindowRelativeMouseMode(window) {
                            self.show_toast(tr("Mouse: captured for games"));
                            return;
                        }
                    }
                    let now_ms = self.started.elapsed().as_millis() as u64;
                    if cfg!(any(target_os = "ios", target_os = "tvos")) {
                        let mut win_size = (0, 0);
                        SDL_GetWindowSize(window, &mut win_size.0, &mut win_size.1);
                        let (win_w, win_h) = (win_size.0.max(1) as f32, win_size.1.max(1) as f32);
                        let portrait = win_h > win_w;
                        let display_scale = SDL_GetWindowDisplayScale(window);
                        let density_raw = SDL_GetWindowPixelDensity(window);
                        let density_val = if density_raw > 0.0 { density_raw } else { 1.0 };
                        let ppp = if display_scale > 0.0 {
                            display_scale
                        } else {
                            density_val
                        };
                        let zoom = self.mobile.ui_zoom_factor.max(0.1);
                        let pt_scale = (density_val / ppp) / zoom;
                        let logical_w = (win_w * pt_scale).max(1.0);
                        let logical_h = (win_h * pt_scale).max(1.0);
                        let px = f.x * logical_w;
                        let py = f.y * logical_h;

                        let mut panel_held = false;
                        let mut panel_flush = Vec::new();
                        let mut event_now = now_ms;
                        if self.mobile.shortcuts.is_some() && self.captured && !self.menu_visible {
                            use nightjar_policy::shortcut_panel::Contact;
                            let phase = match kind {
                                SDL_EVENT_FINGER_DOWN => Contact::Down,
                                SDL_EVENT_FINGER_UP => Contact::Up,
                                SDL_EVENT_FINGER_CANCELED => Contact::Cancel,
                                _ => Contact::Move,
                            };
                            // A busy frame can deliver staggered contacts together. Use
                            // the original interval for the simultaneous tap check.
                            let age_ms = if f.timestamp == 0 {
                                0
                            } else {
                                SDL_GetTicksNS().saturating_sub(f.timestamp) / 1_000_000
                            };
                            event_now = now_ms.saturating_sub(age_ms);
                            match self.panel_finger_event(
                                *event,
                                f.fingerID.0,
                                f.touchID == SDL_PEN_TOUCHID,
                                phase,
                                [px, py],
                                [logical_w, logical_h],
                                event_now,
                                goes_out,
                            ) {
                                shortcut_panel::FingerOutcome::Consumed { reset, flush } => {
                                    if reset {
                                        self.reset_panel_fingers();
                                    } else {
                                        self.flush_deferred_fingers(flush, window, renderer);
                                    }
                                    return;
                                }
                                shortcut_panel::FingerOutcome::Hold => {
                                    panel_held = true;
                                }
                                shortcut_panel::FingerOutcome::Pass { flush } => {
                                    panel_flush = flush;
                                }
                            }
                        }
                        // 1. Virtual on-screen touch gamepad consumes touches over active pad controls.
                        let osc_active = self.onscreen_pad_shown(pads);
                        if self.mobile.osc_was_active && !osc_active {
                            self.release_virtual_pad(pads);
                        }
                        self.mobile.osc_was_active = osc_active;
                        if osc_active {
                            // The pane below iPhone Duo's fold is wider than tall: the landscape layout's.
                            let pane = self.mobile.controls_pane;
                            let portrait =
                                portrait && (pane.is_none() || self.mobile.above_pad.is_some());
                            let safe_pt =
                                pane.unwrap_or_else(|| self.mobile.safe_insets_for(window));
                            let safe = super::mobile_runtime::SafeInsets {
                                top: safe_pt.top / zoom,
                                bottom: safe_pt.bottom / zoom,
                                left: safe_pt.left / zoom,
                                right: safe_pt.right / zoom,
                            };
                            let mut bounds = super::mobile_runtime::MobileRuntime::pad_bounds(
                                (logical_w, logical_h),
                                safe,
                            );
                            if let Some((_, mm)) = self.mobile.above_pad {
                                bounds.below_mm = mm / zoom;
                            }
                            let scale =
                                nightjar_policy::onscreen_pad::pad_scale(self.settings.osc_scale);
                            let fid = f.fingerID.0;
                            let deadzone = self.settings.deadzone.max(8);
                            let swap_face = self.settings.swap_face_buttons;
                            let only_l3_r3 = self.settings.osc_only_l3_r3;
                            let stick_mode = self.settings.osc_stick_mode;
                            let (pad_runtime, layout) = self.mobile.pad_parts_mut(portrait);
                            let (consumed, haptic) = match kind {
                                SDL_EVENT_FINGER_DOWN => pad_runtime.touch_down(
                                    fid, px, py, bounds, layout, scale, only_l3_r3, stick_mode,
                                    deadzone, swap_face,
                                ),
                                SDL_EVENT_FINGER_MOTION => (
                                    pad_runtime.touch_move(
                                        fid, px, py, bounds, layout, scale, deadzone, swap_face,
                                    ),
                                    false,
                                ),
                                _ => (
                                    pad_runtime
                                        .touch_up(fid, bounds, layout, scale, deadzone, swap_face),
                                    false,
                                ),
                            };
                            if consumed {
                                if let Some(panel) = &mut self.mobile.shortcuts {
                                    let extra = panel.consume_osc_finger(panel_held);
                                    panel_flush.extend(extra);
                                }
                                self.flush_deferred_fingers(panel_flush, window, renderer);
                                if kind == SDL_EVENT_FINGER_DOWN {
                                    self.mobile.touch_sm.stop_scroll();
                                }
                                if haptic && self.settings.osc_haptics {
                                    crate::ios_bridge::tap_haptic(0);
                                }
                                let pad_mask = pads.active_mask();
                                let phys_slot0 =
                                    super::mobile_runtime::MobileRuntime::physical_slot0_report(
                                        pads,
                                        &self.settings,
                                    );
                                let mobile = &mut self.mobile;
                                self.session.input(|q| {
                                    mobile.flush_virtual_pad(pad_mask, phys_slot0, q);
                                });
                                self.needs_redraw = true;
                                return;
                            }
                        }
                        if panel_held {
                            return;
                        }
                        self.flush_deferred_fingers(panel_flush, window, renderer);
                        self.forward_mobile_finger(event, event_now, goes_out, window, renderer);
                        return;
                    }
                    self.forward_mobile_finger(event, now_ms, goes_out, window, renderer);
                }
                SDL_EVENT_PEN_MOTION
                | SDL_EVENT_PEN_DOWN
                | SDL_EVENT_PEN_UP
                | SDL_EVENT_PEN_AXIS
                | SDL_EVENT_PEN_BUTTON_DOWN
                | SDL_EVENT_PEN_BUTTON_UP
                | SDL_EVENT_PEN_PROXIMITY_OUT => {
                    if let Some(panel) = &mut self.mobile.shortcuts {
                        let down = match kind {
                            SDL_EVENT_PEN_DOWN => Some(true),
                            SDL_EVENT_PEN_UP | SDL_EVENT_PEN_PROXIMITY_OUT => Some(false),
                            _ => None,
                        };
                        use nightjar_policy::shortcut_panel::Contact;
                        let now = self.started.elapsed().as_millis() as u64;
                        panel.state.pen(down, now);
                        let pen_pos = |px: f32, py: f32| {
                            let (mut width, mut height) = (0, 0);
                            SDL_GetWindowSize(window, &mut width, &mut height);
                            let scale = SDL_GetWindowDisplayScale(window);
                            let ratio = if scale > 0. {
                                SDL_GetWindowPixelDensity(window).max(0.01) / scale
                            } else {
                                1.
                            } / self.mobile.ui_zoom_factor.max(0.1);
                            (
                                [px * ratio, py * ratio],
                                [width.max(1) as f32 * ratio, height.max(1) as f32 * ratio],
                            )
                        };
                        let (phase, pos, size) = match kind {
                            SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => {
                                let (pos, size) = pen_pos(event.ptouch.x, event.ptouch.y);
                                (
                                    if kind == SDL_EVENT_PEN_DOWN {
                                        Contact::Down
                                    } else {
                                        Contact::Up
                                    },
                                    pos,
                                    size,
                                )
                            }
                            SDL_EVENT_PEN_MOTION => {
                                let (pos, size) = pen_pos(event.pmotion.x, event.pmotion.y);
                                (Contact::Move, pos, size)
                            }
                            SDL_EVENT_PEN_AXIS => {
                                let (pos, size) = pen_pos(event.paxis.x, event.paxis.y);
                                (Contact::Move, pos, size)
                            }
                            SDL_EVENT_PEN_PROXIMITY_OUT => (Contact::Cancel, [0.; 2], [1.; 2]),
                            _ => (Contact::Move, [0.; 2], [1.; 2]),
                        };
                        if phase == Contact::Move
                            && self.touch.pen_down()
                            && size[0] > 0.0
                            && size[1] > 0.0
                        {
                            panel
                                .state
                                .pen_touch([pos[0] / size[0], pos[1] / size[1]], now);
                        }
                        if self.panel_pen(phase, pos, size, now, window, renderer) {
                            self.session.input(|q| self.touch.leave_hover(q));
                            return;
                        }
                        if !self.touch.pen_down()
                            && matches!(kind, SDL_EVENT_PEN_MOTION | SDL_EVENT_PEN_AXIS)
                            && self
                                .mobile
                                .shortcuts
                                .as_mut()
                                .is_some_and(|p| p.wants_pen_down(pos))
                        {
                            self.session.input(|q| self.touch.leave_hover(q));
                            return;
                        }
                    }
                    if !self.facts.touch || !self.captured || !self.focused {
                        return;
                    }
                    if kind == SDL_EVENT_PEN_DOWN {
                        self.direct_motion.note_human_input();
                    }
                    let density = SDL_GetWindowPixelDensity(window).max(0.01);
                    let (rect, area) = self.mobile.last_video_rect.unwrap_or_else(|| {
                        let mut area = (0, 0);
                        SDL_GetCurrentRenderOutputSize(renderer, &mut area.0, &mut area.1);
                        let picture = self.picture_size(area);
                        #[cfg(target_os = "ios")]
                        let rect = self.mobile.video_rect(
                            picture,
                            area,
                            density.clamp(1.0, 4.0),
                            self.mobile.safe_insets_for(window),
                            &self.settings,
                        );
                        #[cfg(not(target_os = "ios"))]
                        let rect = viewport(
                            picture,
                            area,
                            self.settings.video_scaling,
                            self.settings.align_video_top,
                        );
                        (rect, area)
                    });
                    let mut surface = (0, 0);
                    SDL_GetCurrentRenderOutputSize(renderer, &mut surface.0, &mut surface.1);
                    let (rect, area) = self.mobile.picture_on_surface((rect, area), surface);
                    let flipped;
                    let event = if self.flips_picture()
                        && cfg!(target_os = "ios")
                        && kind != SDL_EVENT_PEN_PROXIMITY_OUT
                    {
                        let (mut win_w, mut win_h) = (0, 0);
                        SDL_GetWindowSize(window, &mut win_w, &mut win_h);
                        let wf =
                            (2.0 * rect.x + rect.w) * win_w.max(1) as f32 / area.0.max(1) as f32;
                        let hf =
                            (2.0 * rect.y + rect.h) * win_h.max(1) as f32 / area.1.max(1) as f32;
                        flipped = super::touch::flip_pen_event(event, wf, hf);
                        &flipped
                    } else {
                        event
                    };
                    #[cfg(target_os = "ios")]
                    if self.follows_pointer() {
                        let pen = match kind {
                            SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => {
                                let p = event.ptouch;
                                Some((p.which, p.x, p.y))
                            }
                            SDL_EVENT_PEN_MOTION => {
                                let p = event.pmotion;
                                Some((p.which, p.x, p.y))
                            }
                            SDL_EVENT_PEN_PROXIMITY_OUT => Some((event.pproximity.which, 0.0, 0.0)),
                            _ => None,
                        };
                        if let Some((id, x, y)) = pen {
                            self.text_field
                                .pen(kind, id, (x * density, y * density), rect, area);
                        }
                    }
                    self.session
                        .input(|q| self.touch.handle(event, rect, area, density, q));
                }
                SDL_EVENT_GAMEPAD_ADDED => {
                    if let Err(why) = pads.added(event.gdevice.which) {
                        self.show_toast(why.message());
                    }
                    if self.audio_only() {
                        return;
                    }
                    if self.controller_audio_available() {
                        pads.auto_audio();
                    }
                    if self.sends_controllers() {
                        self.session.input(|q| pads.announce_new(q));
                        if let Some(refused) = pads.refused_notice() {
                            self.show_toast(refused);
                        }
                    } else if let Some(off) = self.controllers_off_notice(pads.connected_count()) {
                        self.add_toast(off);
                    }
                }
                SDL_EVENT_GAMEPAD_REMOVED => {
                    // Release simulated mouse/touchpad state under the input lock, then close the
                    // gamepad outside it so joining the Deck IMU worker cannot deadlock on `input`.
                    if !self.audio_only() {
                        self.session
                            .input(|q| pads.release_mouse(event.gdevice.which, q));
                    }
                    let removed = pads.removed(event.gdevice.which);
                    if let Some(index) = removed
                        && self.sends_controllers()
                    {
                        // A controller the host had refused may have taken the freed slot:
                        // its neutral state and arrival follow the removed one's.
                        self.session.input(|q| {
                            pads.send_removed(index, q);
                            pads.announce_new(q);
                        });
                    }
                }
                SDL_EVENT_AUDIO_DEVICE_ADDED => {
                    self.shared
                        .audio_devices_changed
                        .fetch_add(1, Ordering::AcqRel);
                    crate::stream::invalidate_audio_device_cache();
                    if let Some(mic) = &mut self.microphone {
                        mic.note_audio_devices_changed();
                    }
                    if self.controller_audio_available() {
                        pads.auto_audio();
                        self.session.input(|q| pads.announce_new(q));
                    }
                    self.route_microphones(pads);
                }
                SDL_EVENT_AUDIO_DEVICE_REMOVED => {
                    self.shared
                        .audio_devices_changed
                        .fetch_add(1, Ordering::AcqRel);
                    crate::stream::invalidate_audio_device_cache();
                    if let Some(mic) = &mut self.microphone {
                        mic.note_audio_devices_changed();
                    }
                    pads.removed_audio_device(event.adevice.which);
                    if self.sends_controllers() {
                        self.session.input(|q| pads.announce_new(q));
                    }
                    self.route_microphones(pads);
                }
                SDL_EVENT_AUDIO_DEVICE_FORMAT_CHANGED => {
                    self.shared
                        .audio_devices_changed
                        .fetch_add(1, Ordering::AcqRel);
                }
                _ => {
                    // A controller event the input filter applied while the loop waited in the
                    // present: only its action is left.
                    let acted = direct_motion::acted(event);
                    let ControllerGate { stream, focused } = controller_gate(
                        SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0,
                        self.sends_controllers(),
                        self.settings.background_controllers,
                    );
                    if acted.is_none() && !stream {
                        pads.went_elsewhere(event);
                        return;
                    }
                    if launch_curtain::pad_input(kind) && self.curtain_down() && !self.menu_visible
                    {
                        if !local_controller_action_allowed(focused) {
                            return;
                        }
                        if kind == SDL_EVENT_GAMEPAD_BUTTON_DOWN
                            && pads.curtain_button_clean(event.gbutton.which)
                            && self.curtain_press(
                                launch_curtain::pad_press(
                                    event.gbutton.button,
                                    pads.swap_face_buttons,
                                ),
                                pads,
                            )
                        {
                            return;
                        }
                        match local_controller_action(pads.handle_curtain(event), focused) {
                            Some(Action::Quit) => self.exit = Some(Exit::User),
                            Some(Action::Menu) => self.toggle_menu(window, pads),
                            _ => {}
                        }
                        return;
                    }
                    let mut action = acted;
                    let allow_local = local_controller_action_allowed(focused);
                    if acted.is_none() {
                        self.direct_motion.note_pad_human_input(event);
                        self.session.input(|q| {
                            action = pads.handle_with_local_actions(event, allow_local, q)
                        });
                    }
                    match local_controller_action(action, focused) {
                        Some(Action::Quit) => self.exit = Some(Exit::User),
                        Some(Action::Menu) => self.toggle_menu(window, pads),
                        Some(Action::Mouse(active)) => {
                            self.show_toast(menu_extras::mouse_toast(pads, active, true))
                        }
                        Some(Action::Shortcut(combo)) => self.send_pad_shortcut(pads, combo),
                        None => {}
                    }
                }
            }
        }
    }

    /// Flushes any coalesced pen sample once the current SDL event drain pass has folded in
    /// all of the sample's motion and axis events.
    pub fn flush_pen(&mut self) {
        if self.touch.has_pending_pen() {
            self.session.input(|q| self.touch.flush_pen(q));
        }
    }

    /// Routes a synthetic SC26 gamepad event while the Launch Curtain is down (without menu):
    /// plain A/B acts on the curtain, and Hold-Guide / Back / Quit / Menu chords still fire.
    pub fn handle_sc26_curtain(
        &mut self,
        event: &SDL_Event,
        window: *mut SDL_Window,
        pads: &mut Gamepads,
    ) -> bool {
        if !self.curtain_down()
            || self.menu_visible
            || !local_controller_action_allowed(self.focused)
        {
            return false;
        }
        // SAFETY: union members read by event type.
        unsafe {
            let kind = SDL_EventType(event.r#type);
            if !launch_curtain::pad_input(kind) {
                return false;
            }
            if kind == SDL_EVENT_GAMEPAD_BUTTON_DOWN
                && pads.curtain_button_clean(event.gbutton.which)
                && self.curtain_press(
                    launch_curtain::pad_press(event.gbutton.button, pads.swap_face_buttons),
                    pads,
                )
            {
                return true;
            }
            match pads.handle_curtain(event) {
                Some(Action::Quit) => self.exit = Some(Exit::User),
                Some(Action::Menu) => self.toggle_menu(window, pads),
                _ => {}
            }
            true
        }
    }

    pub(super) fn picture_size(&self, area: (i32, i32)) -> (i32, i32) {
        if self.facts.role == AppRole::InputOnly {
            return area;
        }
        let tex = self.texture.size();
        if tex.0 > 0 && tex.1 > 0 {
            tex
        } else {
            (self.facts.width.max(0), self.facts.height.max(0))
        }
    }

    /// The window point `(x, y)` as the PC's absolute position: in the picture's displayed
    /// rectangle, clamped into it (`mouse_mode::PointerMap::reference`). Automatic mouse mode
    /// keeps it, normalized as the PC reports its cursor, to know its echo.
    pub(super) fn absolute_position(
        &mut self,
        x: f32,
        y: f32,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
    ) {
        self.send_absolute_position(self.pointer_map(window, renderer).reference(x, y));
    }

    fn suppresses_synthetic_mouse(&self, which: SDL_MouseID) -> bool {
        suppressed_synthetic_mouse(
            which,
            suppress_touch_mouse(self.facts.touch),
            suppress_pen_mouse(self.facts.touch),
        )
    }

    /// Sends actions produced by the shared touch engine on desktop Direct-mouse fallback and
    /// informs automatic mouse mode / stick pointer of any sent absolute positions.
    fn apply_desktop_touch_actions(
        &mut self,
        actions: &[nightjar_policy::touch_modes::TouchAction],
    ) {
        use nightjar_policy::touch_modes::TouchAction;
        if actions.is_empty() {
            return;
        }
        let ref_size = (
            self.facts.width.clamp(1, i32::from(i16::MAX)) as i16,
            self.facts.height.clamp(1, i32::from(i16::MAX)) as i16,
        );
        let has_abs = actions
            .iter()
            .any(|a| matches!(a, TouchAction::AbsoluteMouse { .. }));
        if has_abs {
            self.note_filter_positions();
        }
        let mobile = &mut self.mobile;
        self.session
            .input(|q| mobile.apply_touch_actions(actions, ref_size, q));
        for &action in actions {
            if let TouchAction::AbsoluteMouse { nx, ny } = action {
                let sent =
                    super::mobile_runtime::MobileRuntime::absolute_mouse_ref(nx, ny, ref_size);
                let (x_norm, y_norm) = mouse_mode::sent_norm(sent);
                self.direct_motion.stick_goes_on_from((x_norm, y_norm));
                if let Some(auto) = self.mouse_auto.as_mut() {
                    auto.policy.note_sent(x_norm, y_norm);
                }
            }
        }
    }

    /// Advances pending tap releases (two-finger right-click) and flicked two-finger scroll
    /// momentum for the Linux/Windows Direct-mouse touch fallback.
    pub(super) fn tick_desktop_touch(&mut self, window: *mut SDL_Window) {
        let now_ms = self.started.elapsed().as_millis() as u64;
        // SAFETY: `window` is the live stream window on the main thread.
        let logical = unsafe { desktop_logical_window_size(window) };
        let vp = self.mobile.video_viewport(None, logical);
        let scroll_run_on = self.scroll_run_on();
        self.mobile
            .heed_other_input(self.direct_motion.human_press_epoch(), self.focused);
        let mut actions = std::mem::take(&mut self.mobile.touch_actions_scratch);
        actions.clear();
        self.mobile
            .tick_desktop_direct(now_ms, &self.settings, scroll_run_on, vp, &mut actions);
        if self.focused && self.fingers_go_out() && !self.audio_only() && !self.curtain_down() {
            self.apply_desktop_touch_actions(&actions);
        }
        actions.clear();
        self.mobile.touch_actions_scratch = actions;
    }

    /// [`fingers_go_out`] for this device and now.
    fn fingers_go_out(&self) -> bool {
        let own_touch = cfg!(any(target_os = "ios", target_os = "tvos"));
        fingers_go_out(own_touch, self.captured, self.in_game)
    }

    /// Whether a finger beside the PC keyboard goes to the PC: the keyboard holds the mouse and the
    /// controller, but there is room for a finger next to it.
    fn touches_beside_keyboard(&self) -> bool {
        finger_taps::OFFERED
            && self.virtual_keyboard_visible
            && !self.menu_visible
            && self.takes_input()
            && self.overlay_capture.pre_overlay_capture() == Some(true)
    }

    /// Leaves a finished tap to the app's next pass, after the PC took its touches back.
    fn finger_tapped(&mut self, tap: nightjar_policy::finger_taps::Tap, goes_out: bool) {
        use nightjar_policy::touch_modes::FingerTapAction;
        // Whatever the system's setting says: it let this one through.
        self.taps_kept = false;
        let sends = matches!(
            tap.action,
            FingerTapAction::RightClick | FingerTapAction::Escape
        );
        if goes_out || !sends {
            self.mobile.tapped_at = Some(tap.at);
            self.mobile.pending_gestures.push(tap.action);
        }
    }

    /// Forwards a direct touch event past the shortcut panel and on-screen gamepad to the mobile
    /// 6-mode touch engine and (when native multi-touch is active) `Touch::handle`.
    pub(super) fn forward_mobile_finger(
        &mut self,
        event: &SDL_Event,
        now_ms: u64,
        goes_out: bool,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
    ) {
        // SAFETY: caller passes only `SDL_EVENT_FINGER_*` and live SDL handles.
        unsafe {
            let kind = SDL_EventType(event.r#type);
            let f = event.tfinger;
            let mut fallback = None;
            let mut flipped_touch = None;
            if cfg!(any(target_os = "ios", target_os = "tvos")) {
                let mut win_size = (0, 0);
                SDL_GetWindowSize(window, &mut win_size.0, &mut win_size.1);
                let (win_w, win_h) = (win_size.0.max(1) as f32, win_size.1.max(1) as f32);
                let density_raw = SDL_GetWindowPixelDensity(window);
                let density_val = if density_raw > 0.0 { density_raw } else { 1.0 };

                // 2. Mobile 6-mode touch engine (Trackpad, Touchpad, Direct, LocalCursor, MultiTouch, Off).
                let touch_cfg = self.mobile.touch_config_for_source(
                    &self.settings,
                    self.facts.touch,
                    f.touchID == SDL_PEN_TOUCHID,
                );
                if self.mobile.last_video_rect.is_none() && !renderer.is_null() {
                    let mut area = (0, 0);
                    SDL_GetCurrentRenderOutputSize(renderer, &mut area.0, &mut area.1);
                    let rect = self.mobile.video_rect(
                        self.picture_size(area),
                        area,
                        density_val.clamp(1.0, 4.0),
                        self.mobile.safe_insets_for(window),
                        &self.settings,
                    );
                    fallback = Some((rect, area));
                }
                let vp = self.mobile.video_viewport(fallback, (win_w, win_h));
                // A direct contact belongs to the picture or to the black surround for
                // its lifetime, even if it later crosses the edge. Trackpads use both.
                let fid = f.fingerID.0;
                if kind == SDL_EVENT_FINGER_DOWN {
                    self.mobile.outside_picture.retain(|&id| id != fid);
                    if self.mobile.above_pad.is_some()
                        && matches!(
                            touch_cfg.mode,
                            nightjar_policy::touch_modes::TouchMode::Direct
                                | nightjar_policy::touch_modes::TouchMode::MultiTouch
                        )
                        && (f.x < vp.x
                            || f.y < vp.y
                            || f.x >= vp.x + vp.w
                            || f.y >= vp.y + vp.h
                            || self
                                .mobile
                                .controls_pane
                                .is_some_and(|p| f.y * win_h >= p.top))
                    {
                        self.mobile.touch_beside_picture(fid);
                        return;
                    }
                } else if self.mobile.outside_picture.contains(&fid) {
                    if kind != SDL_EVENT_FINGER_MOTION {
                        self.mobile.outside_picture.retain(|&id| id != fid);
                    }
                    return;
                }
                if self.flips_picture() {
                    flipped_touch = Some(self.mobile.flipped_touch(vp, f.x, f.y));
                }
                let (fx, fy) = flipped_touch.unwrap_or((f.x, f.y));
                #[cfg(target_os = "ios")]
                if kind == SDL_EVENT_FINGER_DOWN
                    && self.facts.text_input
                    && self.settings.keyboard_follows_text_fields
                {
                    self.text_field.finger_down((fx, fy), vp, touch_cfg.mode);
                }
                let mut actions = std::mem::take(&mut self.mobile.touch_actions_scratch);
                actions.clear();
                match kind {
                    SDL_EVENT_FINGER_DOWN => self.mobile.touch_sm.finger_down(
                        f.fingerID.0,
                        fx,
                        fy,
                        now_ms,
                        &touch_cfg,
                        vp,
                        &mut actions,
                    ),
                    SDL_EVENT_FINGER_MOTION => self.mobile.touch_sm.finger_move(
                        f.fingerID.0,
                        fx,
                        fy,
                        now_ms,
                        &touch_cfg,
                        vp,
                        &mut actions,
                    ),
                    _ => {
                        let _single_tap = self.mobile.touch_sm.finger_up(
                            f.fingerID.0,
                            fx,
                            fy,
                            now_ms,
                            kind == SDL_EVENT_FINGER_CANCELED,
                            &touch_cfg,
                            &mut actions,
                        );
                        #[cfg(target_os = "ios")]
                        self.text_field.finger_up(_single_tap);
                    }
                }
                if !actions.is_empty() {
                    #[cfg(target_os = "ios")]
                    {
                        self.mobile
                            .map_direct_touch(&touch_cfg, vp, (fx, fy), &mut actions);
                    }
                    let ref_w = (self.facts.width.clamp(1, i32::from(i16::MAX))) as i16;
                    let ref_h = (self.facts.height.clamp(1, i32::from(i16::MAX))) as i16;
                    let mobile = &mut self.mobile;
                    self.session
                        .input(|q| mobile.apply_touch_actions(&actions, (ref_w, ref_h), q));
                    self.needs_redraw = true;
                }
                actions.clear();
                self.mobile.touch_actions_scratch = actions;
                if !nightjar_policy::touch_modes::TouchStateMachine::forwards_native_multi_touch(
                    &touch_cfg,
                ) {
                    return;
                }
            }
            let followed;
            let event = if finger_taps::OFFERED && !self.curtain_down() {
                let mut size = (0, 0);
                SDL_GetWindowSize(window, &mut size.0, &mut size.1);
                let tap;
                (followed, tap) = self.touch.follow_taps(
                    event,
                    (size.0 as f32, size.1 as f32),
                    self.mobile.finger_tap_actions(&self.settings),
                );
                if let Some(tap) = tap {
                    self.finger_tapped(tap, goes_out);
                }
                &followed
            } else {
                event
            };
            if !goes_out {
                return;
            }
            if !self.facts.touch {
                if desktop_touch_fallback(self.facts.touch)
                    && !self.curtain_down()
                    && f.touchID != SDL_PEN_TOUCHID
                    && f.touchID != SDL_MOUSE_TOUCHID
                {
                    if kind == SDL_EVENT_FINGER_DOWN {
                        self.direct_motion.note_human_input();
                    }
                    let logical = desktop_logical_window_size(window);
                    if self.mobile.last_video_rect.is_none() && !renderer.is_null() {
                        let mut area = (0, 0);
                        SDL_GetCurrentRenderOutputSize(renderer, &mut area.0, &mut area.1);
                        let rect = viewport(
                            self.picture_size(area),
                            area,
                            self.settings.video_scaling,
                            self.settings.align_video_top,
                        );
                        fallback = Some((rect, area));
                    }
                    let vp = self.mobile.video_viewport(fallback, logical);
                    let scroll_run_on = self.scroll_run_on();
                    let mut actions = std::mem::take(&mut self.mobile.touch_actions_scratch);
                    actions.clear();
                    self.mobile.handle_desktop_direct_finger(
                        event,
                        now_ms,
                        &self.settings,
                        scroll_run_on,
                        vp,
                        &mut actions,
                    );
                    self.apply_desktop_touch_actions(&actions);
                    actions.clear();
                    self.mobile.touch_actions_scratch = actions;
                }
                return;
            }
            if kind == SDL_EVENT_FINGER_DOWN {
                self.direct_motion.note_human_input();
            }
            let density = SDL_GetWindowPixelDensity(window).max(0.01);
            let (rect, area) = self.mobile.last_video_rect.or(fallback).unwrap_or_else(|| {
                let mut area = (0, 0);
                if !renderer.is_null() {
                    SDL_GetCurrentRenderOutputSize(renderer, &mut area.0, &mut area.1);
                }
                let picture = self.picture_size(area);
                let rect = viewport(
                    picture,
                    area,
                    self.settings.video_scaling,
                    self.settings.align_video_top,
                );
                (rect, area)
            });
            // iPhone Duo: Windows gets the finger's real size (elsewhere none is known).
            let contact = crate::ios_bridge::known_foldable()
                .then(|| crate::ios_bridge::finger_radius(f.fingerID.0))
                .flatten();
            self.touch.set_contact(contact.map(|radius| radius * 2.0));
            if let Some((x, y)) = flipped_touch {
                let mut flipped = *event;
                flipped.tfinger.x = x;
                flipped.tfinger.y = y;
                self.session
                    .input(|q| self.touch.handle(&flipped, rect, area, density, q));
            } else {
                self.session
                    .input(|q| self.touch.handle(event, rect, area, density, q));
            }
        }
    }

    /// The right click of a finger tap or an Apple Pencil: where the fingers were, when a touch
    /// screen says so and the PC's pointer follows positions.
    pub fn right_click(&mut self, window: *mut SDL_Window, renderer: *mut SDL_Renderer) {
        if let Some((x, y)) = self.mobile.tapped_at.take()
            && self.absolute
        {
            self.absolute_position(x, y, window, renderer);
        }
        if self
            .mobile
            .shortcuts
            .as_ref()
            .is_some_and(|p| p.holds_button(mouse_button::RIGHT))
        {
            return;
        }
        self.session.input(|q| {
            for down in [true, false] {
                let _ = q.send_mouse_button(mouse_button::RIGHT, down);
            }
        });
    }

    pub(super) fn send_absolute_position(&mut self, sent: (i16, i16, i16, i16)) {
        self.note_filter_positions();
        let (rx, ry, sw, sh) = sent;
        let queued = self
            .session
            .input(|q| q.send_mouse_position(rx, ry, sw, sh).is_ok());
        if !queued {
            return;
        }
        let (x_norm, y_norm) = mouse_mode::sent_norm(sent);
        self.direct_motion.stick_goes_on_from((x_norm, y_norm));
        if let Some(auto) = self.mouse_auto.as_mut() {
            auto.policy.note_sent(x_norm, y_norm);
        }
    }

    /// `sent`: the input filter sent it while the loop waited in the present.
    pub(super) fn key(
        &mut self,
        k: &SDL_KeyboardEvent,
        sent: bool,
        window: *mut SDL_Window,
        pads: &mut Gamepads,
    ) {
        // SDL reports Siri Remote buttons as global keyboard events. Keep them local even
        // while input is captured. A paired keyboard still sends Pause and arrows to the PC.
        if remote_key(cfg!(target_os = "tvos"), k.which) {
            let typing = text_field::is_tv_typing(k.raw, self.text_field.active());
            if !typing
                && (self.remote_pointer_press(k, window) || self.remote_press(k, window, pads))
            {
                return;
            }
            if k.down && !k.repeat && k.scancode == SDL_SCANCODE_PAUSE {
                self.toggle_menu(window, pads);
            } else if typing {
                // What tvOS's keyboard types also comes as this keyboard's keys.
                let active = self.text_field.active();
                match text_field::typed(k.scancode, k.down, k.raw, active) {
                    text_field::Typed::Key(key)
                        if self.captured
                            && self.focused
                            && self.text_field.takes_key(key, Instant::now()) =>
                    {
                        self.send_typed(text_field::Out::Key(key));
                        if k.scancode == SDL_SCANCODE_RETURN
                            && self.remote_keys.on()
                            && self.remote_pointer_on()
                        {
                            self.text_field.done();
                        }
                    }
                    text_field::Typed::Clear if self.captured && self.focused => {
                        self.text_field.clear_password();
                    }
                    text_field::Typed::Close => self.text_field.put_away(),
                    _ => {}
                }
            } else if self.remote_keys.on() && k.down && k.raw != remote_keys::SWIPE {
                // Select and Back on the launch curtain, while it is down.
                self.curtain_press(launch_curtain::key_press(k.scancode), pads);
            }
            return;
        }
        let swap_macos = self.swap_macos_modifiers();
        let command_as_ctrl = self.command_as_ctrl();
        if k.repeat {
            // The PC repeats a held key itself; SDL's repeated text is that key's too.
            let held = key_input(
                k.scancode,
                k.r#mod,
                self.system_keys(),
                self.settings.right_alt_as_meta,
                swap_macos,
                command_as_ctrl,
            )
            .is_some_and(|key| self.keys_down.contains(&key.code));
            if k.down && held {
                self.text_field.key_down(text_field::types(k.key, k.r#mod));
            }
            return;
        }
        // Global panic kill-switch: intercept Ctrl+Alt+Esc BEFORE shortcuts or host forwarding.
        if direct_motion::is_panic_kill_chord(k.scancode, k.r#mod, k.down) {
            self.raise_all_keys_with_pad_mask(pads.active_mask());
            self.direct_motion.trigger_panic_kill();
            return;
        }
        if sent {
            if let Some(KeyInput { code, .. }) = key_input(
                k.scancode,
                k.r#mod,
                self.system_keys(),
                self.settings.right_alt_as_meta,
                swap_macos,
                command_as_ctrl,
            ) && reconcile_sent_press(
                &mut self.keys_down,
                code,
                k.down,
                self.direct_motion.is_sent_key_down(code),
            ) {
                self.lone_modifier = system_keys::lone_after_press(code, k.timestamp);
                if !self.captured || !self.focused {
                    return;
                }
                self.text_field.key_down(text_field::types(k.key, k.r#mod));
            }
            return;
        }
        if self.audio_only()
            && !(k.down
                && audio_only_chord(crate::shortcuts_runtime::key_action(
                    crate::shortcuts::Scope::Stream,
                    k.scancode,
                    k.r#mod,
                )))
        {
            return;
        }
        // Nightjar's own chords (shortcuts.rs, the list the help shows); every other key goes to the PC.
        if k.down {
            use crate::shortcuts::{Action, Scope};
            use crate::shortcuts_runtime::key_action;
            match key_action(Scope::Stream, k.scancode, k.r#mod) {
                Some(Action::StreamControls) => {
                    self.toggle_menu(window, pads);
                    return;
                }
                Some(Action::StreamShortcuts) => {
                    self.toggle_shortcut_sheet(window, pads);
                    return;
                }
                Some(Action::FetchClipboard) => {
                    self.release_win_keys();
                    self.clipboard(false);
                    return;
                }
                Some(Action::SendClipboard) => {
                    self.release_win_keys();
                    self.clipboard(true);
                    return;
                }
                Some(Action::Disconnect) => {
                    self.raise_all_keys_with_pad_mask(pads.active_mask());
                    self.exit = Some(Exit::User);
                    return;
                }
                Some(Action::Capture) if self.facts.controllers_only => {
                    self.controllers_only_key(k.scancode);
                    return;
                }
                Some(Action::Capture) => {
                    let on = !self.captured && !self.agent_approval_holds_cursor;
                    self.raise_all_keys_with_pad_mask(pads.active_mask());
                    self.overlay_capture.note_explicit_capture(on);
                    self.set_capture(window, on);
                    let release = crate::shortcuts::chord_for(Scope::Stream, Action::Capture)
                        .map(crate::shortcuts::Chord::text);
                    self.show_toast(match (on, release) {
                        (true, Some(keys)) => trf("Your mouse and keyboard control the PC. {} frees them.", &[&keys]),
                        (true, None) => tr("Your mouse and keyboard control the PC.").to_owned(),
                        (false, _) => {
                            tr("Your mouse and keyboard are free. Click the stream to control the PC again.").to_owned()
                        }
                    });
                    return;
                }
                Some(Action::Overlay) => {
                    self.release_win_keys();
                    self.overlay_visible = !self.overlay_visible;
                    self.needs_redraw = true;
                    return;
                }
                Some(Action::MouseMode) => {
                    use nightjar_policy::cursor_mode::Mode;
                    self.release_win_keys();
                    // Wherever automatic mouse mode can run on this stream: the other mode,
                    // locked, from now on (before the PC's first state too).
                    if let Some(mode) = self.switch_mouse_lock(window) {
                        self.show_toast(if mode == Mode::Absolute {
                            tr("Mouse: desktop pointer, locked")
                        } else {
                            tr("Mouse: captured, locked")
                        });
                        return;
                    }
                    // Where it cannot, as it always has.
                    self.absolute = !self.absolute;
                    self.pointer_starts_at_pc();
                    let on = self.in_game;
                    self.set_capture(window, false);
                    self.set_capture(window, on);
                    self.show_toast(if self.absolute {
                        tr("Mouse: desktop pointer")
                    } else {
                        tr("Mouse: captured for games")
                    });
                    return;
                }
                Some(Action::SystemKeys) if self.system_keys_offered() => {
                    self.toggle_system_keys(window);
                    return;
                }
                // While automatic mouse mode runs: its mode locked, or automatic again. Otherwise
                // the chord is the PC's.
                Some(Action::MouseModeLock) if self.automatic_mouse_engaged() => {
                    use nightjar_policy::cursor_mode::{Mode, Source};
                    self.release_win_keys();
                    if let Some(decision) = self.toggle_mouse_lock(window) {
                        self.show_toast(match (decision.source, decision.mode) {
                            (Source::Locked, Mode::Absolute) => {
                                tr("Mouse: desktop pointer, locked")
                            }
                            (Source::Locked, _) => tr("Mouse: captured, locked"),
                            _ => tr("Mouse: automatic"),
                        });
                    }
                    return;
                }
                Some(Action::Fullscreen) => {
                    // SAFETY: a live window on the main thread.
                    unsafe {
                        let fullscreen = SDL_GetWindowFlags(window) & SDL_WINDOW_FULLSCREEN != 0;
                        if fullscreen {
                            crate::sdl::set_window_fullscreen(window, false);
                        } else {
                            let exclusive = self.settings.window_mode
                                == crate::config::WindowMode::Fullscreen
                                && !crate::handheld::gamescope()
                                && !crate::kms::active();
                            if exclusive {
                                let id = SDL_GetDisplayForWindow(window);
                                let refresh_hz = if self.plan.vrr {
                                    let mut count = 0;
                                    let modes = SDL_GetFullscreenDisplayModes(id, &mut count);
                                    let mut top = 0.0f32;
                                    if !modes.is_null() {
                                        for i in 0..count.max(0) as usize {
                                            if let Some(m) = (*modes.add(i)).as_ref() {
                                                top = top.max(m.refresh_rate);
                                            }
                                        }
                                        SDL_free(modes.cast());
                                    }
                                    if top > 0.0 {
                                        top
                                    } else {
                                        self.facts.fps as f32
                                    }
                                } else {
                                    self.facts.fps as f32
                                };
                                crate::sdl::enter_exclusive_fullscreen(
                                    window,
                                    self.facts.width,
                                    self.facts.height,
                                    refresh_hz,
                                );
                            } else {
                                crate::sdl::set_window_fullscreen(window, true);
                            }
                        }
                        crate::sdl::sync_window(window);
                    }
                    self.raise_all_keys_with_pad_mask(pads.active_mask());
                    return;
                }
                Some(Action::Minimize) => {
                    self.raise_all_keys_with_pad_mask(pads.active_mask());
                    // SAFETY: a live window.
                    unsafe { SDL_MinimizeWindow(window) };
                    return;
                }
                // F12 is the main loop's (a screenshot); the rest are the launcher's.
                _ => {}
            }
            // Enter and Escape on the launch curtain, while it is down.
            if self.curtain_press(launch_curtain::key_press(k.scancode), pads) {
                return;
            }
            self.controllers_only_key(k.scancode);
        }
        let Some(KeyInput {
            code,
            modifiers,
            flags,
        }) = key_input(
            k.scancode,
            k.r#mod,
            self.system_keys(),
            self.settings.right_alt_as_meta,
            swap_macos,
            command_as_ctrl,
        )
        else {
            return;
        };
        if !key_goes_out(
            self.captured,
            self.focused,
            k.down,
            self.keys_down.contains(&code),
        ) {
            return;
        }
        if !k.down
            && system_keys::lone_after_press(code, 0).is_some()
            // SAFETY: a live window.
            && system_keys::masks_release(
                !self.system_keys(),
                self.lone_modifier,
                unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0 },
                self.focus_gained_at,
            )
        {
            self.mask_lone_modifier();
        }
        if k.down {
            self.lone_modifier = system_keys::lone_after_press(code, k.timestamp);
            self.keys_down.insert(code);
            self.text_field.key_down(text_field::types(k.key, k.r#mod));
        } else {
            self.keys_down.remove(&code);
            self.direct_motion.clear_sent_key(code);
        }
        let modifiers = if let Some(panel) = &self.mobile.shortcuts {
            if panel.holds_key(code) {
                return;
            }
            modifiers | panel.modifiers()
        } else {
            modifiers
        };
        self.session.input(|q| {
            let _ = q.send_keyboard(0x8000 | code, k.down, modifiers, flags);
        });
    }

    /// A key in a stream that takes only controllers, once a stream: a modifier may be the
    /// device's own Alt+Tab, so it says nothing yet.
    fn controllers_only_key(&mut self, scancode: SDL_Scancode) {
        if self.facts.controllers_only
            && !self.controllers_only_told
            && !(SDL_SCANCODE_LCTRL..=SDL_SCANCODE_RGUI).contains(&scancode)
            && let Some(why) = self.no_input_hint()
        {
            self.controllers_only_told = true;
            self.show_toast(why);
        }
    }

    /// Text from SDL text input: only what a touch keyboard typed goes to the PC, as UTF-8.
    pub(super) fn text(&mut self, text: &str) {
        let Some(text) = self.text_field.text(text) else {
            return;
        };
        if !self.captured || !self.focused {
            return;
        }
        self.send_typed(text_field::Out::Text(text.to_owned()));
    }

    /// Sends what the system's keyboard typed, behind a password that is still being cleared.
    fn send_typed(&mut self, out: text_field::Out) {
        if let Some(out) = self.text_field.behind_clearing(out) {
            self.send_out(out);
        }
    }

    fn send_out(&mut self, out: text_field::Out) {
        match out {
            text_field::Out::Key(key) | text_field::Out::Cursor(key) => {
                self.send_keys_now(&[(key, true, 0, 0), (key, false, 0, 0)]);
            }
            text_field::Out::Keys(events) => self.send_keys_now(&events),
            text_field::Out::Text(text) => self.session.input(|q| {
                if let Err(error) = q.send_text(&text) {
                    eprintln!("nightjar: text field: could not send text: {error}");
                }
            }),
        }
    }

    /// Apple TV: the next portion of a password that is being cleared, once per pass.
    pub(super) fn clear_password_on(&mut self) {
        if !self.text_field.is_sending() {
            return;
        }
        let waiting = self.session.input(|q| q.len());
        let takes = self.captured && self.focused && !self.menu_visible;
        for out in self.text_field.portion(waiting, takes, Instant::now()) {
            self.send_out(out);
        }
    }
}

/// Whether the microphone is muted as the computer is locked or unlocked, or as a stream begins
/// during either. `before`: whether it was (`muted`) as the lock began, however often a stream
/// hears of the same lock.
pub(super) fn lock_mutes(before: &mut Option<bool>, locked: bool, muted: bool) -> bool {
    if locked {
        before.get_or_insert(muted);
        true
    } else {
        before.take().unwrap_or(muted)
    }
}

/// Whether the player has the microphone muted: what a reconnect starts with. During a lock that
/// is what was `before` it, not the lock's own mute (`muted`).
pub(super) fn muted_by_player(before: Option<bool>, muted: bool) -> bool {
    before.unwrap_or(muted)
}

/// Whether audio output should be muted: a locked OS session always mutes (regardless of
/// `mute_on_focus_loss`), while focus loss only mutes when `mute_on_focus_loss` is enabled.
fn audio_should_mute(session_locked: bool, mute_on_focus_loss: bool, focused: bool) -> bool {
    session_locked || (mute_on_focus_loss && !focused)
}

/// Notes since when the sound output has no use (`Shared::output_unused_us`).
fn output_unused(since_us: &std::sync::atomic::AtomicU64, unused: bool, now_us: u64) {
    if !unused {
        since_us.store(0, Ordering::Release);
    } else if since_us.load(Ordering::Relaxed) == 0 {
        since_us.store(now_us.max(1), Ordering::Release);
    }
}

#[test]
fn only_the_apple_tv_remote_keeps_global_keyboard_events_local() {
    assert!(remote_key(true, SDL_KeyboardID(0)));
    assert!(!remote_key(true, SDL_KeyboardID(1)));
    assert!(!remote_key(false, SDL_KeyboardID(0)));
}

#[cfg(test)]
mod mic_only_tests {
    use super::*;
    use nightjar_core::input::packets::KEYPAD_ENTER;

    #[test]
    fn audio_only_keeps_only_the_chords_that_are_not_about_input() {
        use crate::shortcuts::Action;
        for kept in [Action::Disconnect, Action::Fullscreen, Action::Minimize] {
            assert!(audio_only_chord(Some(kept)), "{kept:?}");
        }
        for dropped in [
            Action::Capture,
            Action::MouseMode,
            Action::MouseModeLock,
            Action::SendClipboard,
            Action::StreamControls,
        ] {
            assert!(!audio_only_chord(Some(dropped)), "{dropped:?}");
        }
        assert!(!audio_only_chord(None), "an ordinary key never goes");
        assert!(
            audio_only_handles(SDL_EVENT_KEY_DOWN) && !audio_only_handles(SDL_EVENT_MOUSE_MOTION)
        );
        assert!(
            audio_only_handles(SDL_EVENT_GAMEPAD_ADDED)
                && audio_only_handles(SDL_EVENT_GAMEPAD_REMOVED)
                && audio_only_handles(SDL_EVENT_AUDIO_DEVICE_ADDED)
                && audio_only_handles(SDL_EVENT_AUDIO_DEVICE_REMOVED),
            "hotplug keeps the local controller list and audio routing current"
        );
    }

    #[test]
    fn audio_only_sends_no_controller_input_or_feedback_to_the_pc() {
        let settings = crate::config::Settings {
            controllers: true,
            controller_audio: true,
            ..Default::default()
        };
        for role in [AppRole::Stream, AppRole::InputOnly] {
            assert!(!super::super::controls::sends_controllers_to_host(
                true, &settings, role
            ));
            assert!(super::super::controls::sends_controllers_to_host(
                false, &settings, role
            ));
        }
    }

    #[test]
    fn unfocused_stream_drops_presses_but_still_releases_held_keys_and_buttons() {
        assert!(key_goes_out(true, true, true, false));
        assert!(
            !key_goes_out(true, false, true, false),
            "unfocused press must not reach host"
        );
        assert!(
            !key_goes_out(false, true, true, false),
            "uncaptured press must not reach host"
        );
        assert!(
            key_goes_out(true, false, false, true),
            "held key release still goes out"
        );
        assert!(
            !key_goes_out(true, false, false, false),
            "unheld key release while unfocused is dropped"
        );

        assert!(mouse_button_goes_out(true, true, true, false));
        assert!(
            !mouse_button_goes_out(true, false, true, false),
            "unfocused click must not reach host"
        );
        assert!(
            mouse_button_goes_out(true, false, false, true),
            "held mouse button release still goes out"
        );
        assert!(
            !mouse_button_goes_out(true, false, false, false),
            "unheld mouse button release while unfocused is dropped"
        );
    }

    #[test]
    fn direct_motion_sent_presses_reconcile_before_early_returns_and_after_raise_all_keys() {
        let mut held = HashSet::new();
        // Press sent by DirectMotion and still down in filter: recorded even if capture later dropped.
        assert!(reconcile_sent_press(
            &mut held,
            mouse_button::LEFT,
            true,
            true
        ));
        assert!(held.contains(&mouse_button::LEFT));
        // Matching release removes it.
        assert!(!reconcile_sent_press(
            &mut held,
            mouse_button::LEFT,
            false,
            false
        ));
        assert!(held.is_empty());
        // Press already released by raise_all_keys() before SDL_PollEvent drained it: not re-added.
        assert!(!reconcile_sent_press(
            &mut held,
            mouse_button::LEFT,
            true,
            false
        ));
        assert!(held.is_empty());
    }

    #[test]
    fn swap_macos_modifier_key_swaps_scancodes_and_modifier_bits_symmetrically() {
        let base_other = SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LSHIFT.0 | SDL_KMOD_CAPS.0);
        for (src_scan, dst_scan, src_mod, dst_mod) in [
            (
                SDL_SCANCODE_LGUI,
                SDL_SCANCODE_LALT,
                SDL_KMOD_LGUI,
                SDL_KMOD_LALT,
            ),
            (
                SDL_SCANCODE_LALT,
                SDL_SCANCODE_LGUI,
                SDL_KMOD_LALT,
                SDL_KMOD_LGUI,
            ),
            (
                SDL_SCANCODE_RGUI,
                SDL_SCANCODE_RALT,
                SDL_KMOD_RGUI,
                SDL_KMOD_RALT,
            ),
            (
                SDL_SCANCODE_RALT,
                SDL_SCANCODE_RGUI,
                SDL_KMOD_RALT,
                SDL_KMOD_RGUI,
            ),
        ] {
            let held = SDL_Keymod(base_other.0 | src_mod.0);
            let (out_scan, out_mod) = swap_macos_modifier_key(src_scan, held);
            assert_eq!(out_scan.0, dst_scan.0);
            assert_eq!(out_mod.0, base_other.0 | dst_mod.0);
            // Involution: swapping twice restores original scancode and modifier bits.
            let (back_scan, back_mod) = swap_macos_modifier_key(out_scan, out_mod);
            assert_eq!((back_scan.0, back_mod.0), (src_scan.0, held.0));
        }
        // Unrelated scancodes stay untouched, and both LGUI + LALT held simultaneously both stay set.
        let both = SDL_Keymod(SDL_KMOD_LGUI.0 | SDL_KMOD_LALT.0 | SDL_KMOD_RCTRL.0);
        let (a_scan, a_mod) = swap_macos_modifier_key(SDL_SCANCODE_A, both);
        assert_eq!((a_scan.0, a_mod.0), (SDL_SCANCODE_A.0, both.0));
    }

    #[test]
    fn a_pen_the_pc_takes_as_a_pen_is_no_finger_too() {
        assert!(synthetic_finger(SDL_PEN_TOUCHID, true));
        assert!(
            !synthetic_finger(SDL_PEN_TOUCHID, false),
            "no pen on this PC: the finger stands in"
        );
        assert!(
            !synthetic_finger(SDL_TouchID(7), true),
            "a real finger beside the pen"
        );
    }

    #[test]
    fn keypad_enter_is_a_key_of_its_own() {
        let key =
            |scancode| key_input(scancode, SDL_KMOD_NONE, false, false, false, false).unwrap();
        assert_eq!(key(SDL_SCANCODE_RETURN).code, 0x0D);
        assert_eq!(key(SDL_SCANCODE_KP_ENTER).code, KEYPAD_ENTER);
    }

    #[test]
    fn key_input_with_command_as_ctrl_maps_both_command_keys_to_ctrl() {
        for system_keys in [false, true] {
            // Left and right Command send VK_LCONTROL / VK_RCONTROL with CTRL modifier.
            assert_eq!(
                key_input(
                    SDL_SCANCODE_LGUI,
                    SDL_KMOD_LGUI,
                    system_keys,
                    false,
                    false,
                    true
                ),
                Some(KeyInput {
                    code: 0xA2,
                    modifiers: modifier::CTRL,
                    flags: 0,
                })
            );
            assert_eq!(
                key_input(
                    SDL_SCANCODE_RGUI,
                    SDL_KMOD_RGUI,
                    system_keys,
                    false,
                    false,
                    true
                ),
                Some(KeyInput {
                    code: 0xA3,
                    modifiers: modifier::CTRL,
                    flags: 0,
                })
            );
            // Copy, paste, undo and redo chords work with either side's Command key.
            for (scan, code) in [
                (SDL_SCANCODE_C, 0x43),
                (SDL_SCANCODE_V, 0x56),
                (SDL_SCANCODE_Z, 0x5A),
            ] {
                for held in [SDL_KMOD_LGUI, SDL_KMOD_RGUI] {
                    assert_eq!(
                        key_input(scan, held, system_keys, false, false, true),
                        Some(KeyInput {
                            code,
                            modifiers: modifier::CTRL,
                            flags: 0,
                        })
                    );
                }
            }
            assert_eq!(
                key_input(
                    SDL_SCANCODE_Z,
                    SDL_KMOD_LGUI | SDL_KMOD_LSHIFT,
                    system_keys,
                    false,
                    false,
                    true,
                ),
                Some(KeyInput {
                    code: 0x5A,
                    modifiers: modifier::CTRL | modifier::SHIFT,
                    flags: 0,
                })
            );
            // Physical Ctrl still sends Ctrl; Option stays Alt (not Win).
            assert_eq!(
                key_input(
                    SDL_SCANCODE_C,
                    SDL_KMOD_LCTRL,
                    system_keys,
                    false,
                    false,
                    true
                ),
                Some(KeyInput {
                    code: 0x43,
                    modifiers: modifier::CTRL,
                    flags: 0,
                })
            );
            assert_eq!(
                key_input(
                    SDL_SCANCODE_LALT,
                    SDL_KMOD_LALT,
                    system_keys,
                    false,
                    false,
                    true
                ),
                Some(KeyInput {
                    code: 0xA4,
                    modifiers: modifier::ALT,
                    flags: 0,
                })
            );
            // Command as Ctrl wins over swap_macos_modifiers.
            assert_eq!(
                key_input(
                    SDL_SCANCODE_LGUI,
                    SDL_KMOD_LGUI,
                    system_keys,
                    false,
                    true,
                    true
                ),
                Some(KeyInput {
                    code: 0xA2,
                    modifiers: modifier::CTRL,
                    flags: 0,
                })
            );
            // Outside capture or focus, presses are blocked, while a held mapped Ctrl releases.
            assert!(!key_goes_out(false, true, true, false));
            assert!(!key_goes_out(true, false, true, false));
            assert!(key_goes_out(false, true, false, true));
            assert!(key_goes_out(true, false, false, true));
        }
    }

    #[test]
    fn key_input_with_swap_macos_modifiers_maps_command_to_alt_and_option_to_win() {
        // With system_keys = true: Command -> VK_LMENU/VK_RMENU (ALT), Option -> VK_LWIN/VK_RWIN (META).
        assert_eq!(
            key_input(SDL_SCANCODE_LGUI, SDL_KMOD_LGUI, true, false, true, false),
            Some(KeyInput {
                code: 0xA4,
                modifiers: modifier::ALT,
                flags: 0
            })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_RGUI, SDL_KMOD_RGUI, true, false, true, false),
            Some(KeyInput {
                code: 0xA5,
                modifiers: modifier::ALT,
                flags: 0
            })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_LALT, SDL_KMOD_LALT, true, false, true, false),
            Some(KeyInput {
                code: 0x5B,
                modifiers: modifier::META,
                flags: 0
            })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_RALT, SDL_KMOD_RALT, true, false, true, false),
            Some(KeyInput {
                code: 0x5C,
                modifiers: modifier::META,
                flags: 0
            })
        );
        // Chords: Command+Tab -> Alt+Tab; Option+D -> Win+D.
        assert_eq!(
            key_input(SDL_SCANCODE_TAB, SDL_KMOD_LGUI, true, false, true, false),
            Some(KeyInput {
                code: 0x09,
                modifiers: modifier::ALT,
                flags: 0
            })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_D, SDL_KMOD_LALT, true, false, true, false),
            Some(KeyInput {
                code: 0x44,
                modifiers: modifier::META,
                flags: 0
            })
        );

        // With system_keys = false: Command STILL sends VK_LMENU/VK_RMENU (ALT), while Option
        // drops symmetrically on both down and up (zero stuck keys) and carries no META bit.
        assert_eq!(
            key_input(SDL_SCANCODE_LGUI, SDL_KMOD_LGUI, false, false, true, false),
            Some(KeyInput {
                code: 0xA4,
                modifiers: modifier::ALT,
                flags: 0
            })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_RGUI, SDL_KMOD_RGUI, false, false, true, false),
            Some(KeyInput {
                code: 0xA5,
                modifiers: modifier::ALT,
                flags: 0
            })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_LALT, SDL_KMOD_LALT, false, false, true, false),
            None
        );
        assert_eq!(
            key_input(SDL_SCANCODE_LALT, SDL_KMOD_NONE, false, false, true, false),
            None
        );
        assert_eq!(
            key_input(SDL_SCANCODE_RALT, SDL_KMOD_RALT, false, false, true, false),
            None
        );
        assert_eq!(
            key_input(SDL_SCANCODE_RALT, SDL_KMOD_NONE, false, false, true, false),
            None
        );
        assert_eq!(
            key_input(SDL_SCANCODE_D, SDL_KMOD_LALT, false, false, true, false),
            Some(KeyInput {
                code: 0x44,
                modifiers: 0,
                flags: 0
            })
        );
    }

    #[test]
    fn key_input_skips_right_alt_as_meta_when_swap_macos_modifiers_is_enabled() {
        // Physical Right Command (RGUI -> RALT) must stay VK_RMENU (ALT) even when right_alt_as_meta=true.
        for system_keys in [false, true] {
            assert_eq!(
                key_input(
                    SDL_SCANCODE_RGUI,
                    SDL_KMOD_RGUI,
                    system_keys,
                    true,
                    true,
                    false
                ),
                Some(KeyInput {
                    code: 0xA5,
                    modifiers: modifier::ALT,
                    flags: 0
                }),
                "system_keys={system_keys}: Right Command must not be turned back into Win"
            );
            assert_eq!(
                key_input(
                    SDL_SCANCODE_A,
                    SDL_KMOD_RGUI,
                    system_keys,
                    true,
                    true,
                    false
                ),
                Some(KeyInput {
                    code: 0x41,
                    modifiers: modifier::ALT,
                    flags: 0
                }),
                "system_keys={system_keys}: Right Command+A carries ALT, not META"
            );
        }
        // Physical Right Option (RALT -> RGUI) obeys system_keys cleanly rather than bypassing it via right_alt_as_meta.
        assert_eq!(
            key_input(SDL_SCANCODE_RALT, SDL_KMOD_RALT, false, true, true, false),
            None
        );
        assert_eq!(
            key_input(SDL_SCANCODE_RALT, SDL_KMOD_RALT, true, true, true, false),
            Some(KeyInput {
                code: 0x5C,
                modifiers: modifier::META,
                flags: 0
            })
        );
        // With swap_macos_modifiers=false, right_alt_as_meta still works as before.
        assert_eq!(
            key_input(SDL_SCANCODE_RALT, SDL_KMOD_RALT, false, true, false, false),
            Some(KeyInput {
                code: 0x5C,
                modifiers: modifier::META,
                flags: 0
            })
        );
    }

    #[test]
    fn a_lock_mutes_the_microphone_and_an_unlock_leaves_it_as_it_was() {
        for was in [false, true] {
            let mut before = None;
            assert!(lock_mutes(&mut before, true, was));
            // Told again, as split screen's other side starts during the lock.
            assert!(lock_mutes(&mut before, true, true));
            assert_eq!(lock_mutes(&mut before, false, true), was);
            assert_eq!(before, None, "for the next lock");
            // An unlock it was not locked for, as the lock ended just before the stream began.
            assert_eq!(lock_mutes(&mut before, false, was), was);
        }
    }

    /// A stream that drops during a lock and comes back during it: silent, and after the unlock as
    /// the player had it, however often it drops.
    #[test]
    fn a_reconnect_during_a_lock_stays_muted_and_unlocks_as_the_player_had_it() {
        for was in [false, true] {
            let mut before = None;
            let mut muted = lock_mutes(&mut before, true, was);
            for _ in 0..2 {
                let plan = muted_by_player(before.take(), muted);
                assert_eq!(plan, was, "the lock's mute is not the player's");
                muted = lock_mutes(&mut before, true, plan);
                assert!(muted, "the microphone stays closed");
            }
            assert_eq!(lock_mutes(&mut before, false, muted), was);
        }
        assert!(muted_by_player(None, true));
        assert!(!muted_by_player(None, false));
    }

    #[test]
    fn session_lock_mutes_independently_of_focus_loss_setting() {
        // Default mute_on_focus_loss = false: locked session must still mute even if focused.
        assert!(audio_should_mute(true, false, true));
        assert!(audio_should_mute(true, false, false));
        assert!(!audio_should_mute(false, false, false));
        assert!(!audio_should_mute(false, false, true));
        // With mute_on_focus_loss = true: unlocking restores focus-based muting.
        assert!(audio_should_mute(true, true, true));
        assert!(audio_should_mute(false, true, false));
        assert!(!audio_should_mute(false, true, true));
    }

    /// Focus events repeat: the output counts from the first one.
    #[test]
    fn an_unused_output_counts_from_when_the_window_went_to_the_background() {
        let since = std::sync::atomic::AtomicU64::new(0);
        for (unused, now, kept) in [(true, 5, 5), (true, 9, 5), (false, 10, 0), (true, 12, 12)] {
            output_unused(&since, unused, now);
            assert_eq!(since.load(Ordering::Relaxed), kept);
        }
    }

    #[test]
    fn desktop_direct_touch_fallback_tap_drag_scroll_and_right_click_in_both_mouse_modes() {
        use nightjar_core::control::HostCapabilities;
        use nightjar_core::input::packets::magic::{
            MOUSE_BUTTON_DOWN, MOUSE_BUTTON_UP, MOUSE_MOVE_ABS, MOUSE_MOVE_REL, SCROLL,
        };
        use nightjar_policy::touch_modes::FingerTapAction;

        let finger = |kind: SDL_EventType, id: u64, x: f32, y: f32, at_ms: u64| -> SDL_Event {
            SDL_Event {
                tfinger: SDL_TouchFingerEvent {
                    r#type: kind,
                    timestamp: at_ms * 1_000_000,
                    touchID: SDL_TouchID(1),
                    fingerID: SDL_FingerID(id),
                    x,
                    y,
                    pressure: 0.5,
                    ..Default::default()
                },
            }
        };

        let magic = |data: &[u8]| u32::from_le_bytes(data[4..8].try_into().unwrap());
        let abs_xy = |data: &[u8]| {
            (
                i16::from_be_bytes(data[8..10].try_into().unwrap()),
                i16::from_be_bytes(data[10..12].try_into().unwrap()),
                i16::from_be_bytes(data[14..16].try_into().unwrap()),
                i16::from_be_bytes(data[16..18].try_into().unwrap()),
            )
        };
        let drain = |q: &mut nightjar_core::input::InputQueue| -> Vec<Vec<u8>> {
            let mut out = Vec::new();
            q.drain(std::time::Instant::now(), false, &mut out);
            out.into_iter().map(|p| p.data.to_vec()).collect()
        };

        // 16:9 stream (1920x1080) letterboxed in a 16:10 Steam Deck display at 100% and 150% scale.
        for (absolute, area, logical) in [
            (false, (1280, 800), (1280.0, 800.0)),
            (true, (1280, 800), (1280.0, 800.0)),
            (false, (1920, 1200), (1280.0, 800.0)),
        ] {
            let mut mobile = super::super::mobile_runtime::MobileRuntime::new();
            let rect =
                present::viewport((1920, 1080), area, crate::config::VideoScaling::Fit, false);
            mobile.keep_video_rect((1920, 1080), rect, area);
            let vp = mobile.video_viewport(None, logical);
            let settings = crate::config::Settings::default();
            let scroll_run_on =
                absolute.then_some(nightjar_policy::touch_modes::WINDOWS_POINTS_PER_NOTCH);
            let mut q = nightjar_core::input::InputQueue::new(&HostCapabilities {
                feature_flags: 0, // PC takes NO native touch (`facts.touch == false`).
                ..Default::default()
            });
            let _ = drain(&mut q);

            // Synthetic SDL_TOUCH_MOUSEID must be suppressed, while SDL_PEN_MOUSEID and real mouse stay active.
            assert!(
                suppressed_synthetic_mouse(
                    SDL_TOUCH_MOUSEID,
                    suppress_touch_mouse(false),
                    suppress_pen_mouse(false),
                ) == cfg!(any(
                    target_os = "ios",
                    target_os = "linux",
                    target_os = "windows"
                ))
            );
            assert_eq!(
                suppressed_synthetic_mouse(
                    SDL_PEN_MOUSEID,
                    suppress_touch_mouse(false),
                    suppress_pen_mouse(false),
                ),
                cfg!(target_os = "ios")
            );
            assert!(!suppressed_synthetic_mouse(
                SDL_MouseID(7),
                suppress_touch_mouse(false),
                suppress_pen_mouse(false),
            ));

            // 1. Tap at video center (0.5, 0.5) -> MOUSE_MOVE_ABS at center + LEFT down/up.
            let mut actions = Vec::new();
            mobile.handle_desktop_direct_finger(
                &finger(SDL_EVENT_FINGER_DOWN, 1, 0.5, 0.5, 100),
                100,
                &settings,
                scroll_run_on,
                vp,
                &mut actions,
            );
            mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
            actions.clear();
            mobile.handle_desktop_direct_finger(
                &finger(SDL_EVENT_FINGER_UP, 1, 0.5, 0.5, 150),
                150,
                &settings,
                scroll_run_on,
                vp,
                &mut actions,
            );
            mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
            let tap_pkts = drain(&mut q);
            let tap_kinds: Vec<u32> = tap_pkts.iter().map(|p| magic(p)).collect();
            assert_eq!(
                tap_kinds,
                [MOUSE_MOVE_ABS, MOUSE_BUTTON_DOWN, MOUSE_BUTTON_UP],
                "absolute={absolute}, area={area:?}: tap emits absolute pos + single left click"
            );
            assert_eq!(abs_xy(&tap_pkts[0]), (960, 540, 1919, 1079));
            assert_eq!(tap_pkts[1][8], mouse_button::LEFT);
            assert_eq!(tap_pkts[2][8], mouse_button::LEFT);

            // 2. Tap at top edge of letterboxed 16:9 picture (y = 0.05 in 16:10 -> video y = 0).
            actions.clear();
            mobile.handle_desktop_direct_finger(
                &finger(SDL_EVENT_FINGER_DOWN, 2, 0.25, 0.05, 300),
                300,
                &settings,
                scroll_run_on,
                vp,
                &mut actions,
            );
            mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
            actions.clear();
            mobile.handle_desktop_direct_finger(
                &finger(SDL_EVENT_FINGER_UP, 2, 0.25, 0.05, 340),
                340,
                &settings,
                scroll_run_on,
                vp,
                &mut actions,
            );
            mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
            let top_pkts = drain(&mut q);
            assert_eq!(abs_xy(&top_pkts[0]), (480, 0, 1919, 1079));

            // 3. Drag: down -> move -> up emits absolute positions while holding LEFT.
            actions.clear();
            for (ev, ts) in [
                (finger(SDL_EVENT_FINGER_DOWN, 3, 0.25, 0.5, 500), 500),
                (finger(SDL_EVENT_FINGER_MOTION, 3, 0.75, 0.5, 520), 520),
                (finger(SDL_EVENT_FINGER_UP, 3, 0.75, 0.5, 560), 560),
            ] {
                mobile.handle_desktop_direct_finger(
                    &ev,
                    ts,
                    &settings,
                    scroll_run_on,
                    vp,
                    &mut actions,
                );
                mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
                actions.clear();
            }
            let drag_pkts = drain(&mut q);
            let drag_kinds: Vec<u32> = drag_pkts.iter().map(|p| magic(p)).collect();
            assert_eq!(
                drag_kinds,
                [
                    MOUSE_MOVE_ABS,
                    MOUSE_BUTTON_DOWN,
                    MOUSE_MOVE_ABS,
                    MOUSE_BUTTON_UP
                ]
            );
            assert_eq!(abs_xy(&drag_pkts[0]), (480, 540, 1919, 1079));
            assert_eq!(abs_xy(&drag_pkts[2]), (1439, 540, 1919, 1079));

            // 4. Two-finger scroll: cancels held left click and sends MOUSE_HIRES_SCROLL.
            for (ev, ts) in [
                (finger(SDL_EVENT_FINGER_DOWN, 4, 0.4, 0.6, 700), 700),
                (finger(SDL_EVENT_FINGER_DOWN, 5, 0.6, 0.6, 705), 705),
                (finger(SDL_EVENT_FINGER_MOTION, 4, 0.4, 0.4, 720), 720),
                (finger(SDL_EVENT_FINGER_MOTION, 5, 0.6, 0.4, 725), 725),
                (finger(SDL_EVENT_FINGER_UP, 4, 0.4, 0.4, 760), 760),
                (finger(SDL_EVENT_FINGER_UP, 5, 0.6, 0.4, 765), 765),
            ] {
                mobile.handle_desktop_direct_finger(
                    &ev,
                    ts,
                    &settings,
                    scroll_run_on,
                    vp,
                    &mut actions,
                );
                mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
                actions.clear();
            }
            let scroll_pkts = drain(&mut q);
            assert!(
                scroll_pkts.iter().any(|p| magic(p) == SCROLL),
                "two-finger drag must emit high-res scroll packets"
            );
            // Settle any residual two-finger scroll momentum before the next gesture.
            mobile.touch_sm.stop_scroll();

            // 5. Two-finger quick tap -> right-click down, released by tick_desktop_direct.
            for (ev, ts) in [
                (finger(SDL_EVENT_FINGER_DOWN, 6, 0.4, 0.5, 1000), 1000),
                (finger(SDL_EVENT_FINGER_DOWN, 7, 0.6, 0.5, 1005), 1005),
                (finger(SDL_EVENT_FINGER_UP, 6, 0.4, 0.5, 1060), 1060),
                (finger(SDL_EVENT_FINGER_UP, 7, 0.6, 0.5, 1065), 1065),
            ] {
                mobile.handle_desktop_direct_finger(
                    &ev,
                    ts,
                    &settings,
                    scroll_run_on,
                    vp,
                    &mut actions,
                );
                mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
                actions.clear();
            }
            let down_pkts = drain(&mut q);
            assert!(
                down_pkts
                    .iter()
                    .any(|p| magic(p) == MOUSE_BUTTON_DOWN && p[8] == mouse_button::RIGHT),
                "two-finger tap presses right mouse button"
            );
            mobile.tick_desktop_direct(1120, &settings, scroll_run_on, vp, &mut actions);
            mobile.apply_touch_actions(&actions, (1920, 1080), &mut q);
            actions.clear();
            let up_pkts = drain(&mut q);
            assert_eq!(up_pkts.len(), 1);
            assert_eq!(magic(&up_pkts[0]), MOUSE_BUTTON_UP);
            assert_eq!(up_pkts[0][8], mouse_button::RIGHT);

            // 6. Three-finger tap does NOT double-fire inside desktop_direct_touch_config
            //    (handled exclusively by `follow_taps`).
            let cfg = super::super::mobile_runtime::MobileRuntime::desktop_direct_touch_config(
                &settings,
                scroll_run_on,
            );
            assert_eq!(cfg.three_finger_tap, FingerTapAction::None);
            assert_eq!(cfg.four_finger_tap, FingerTapAction::None);

            // 7. Mixed use: real mouse relative motion immediately after finger lift works cleanly.
            let _ = q.send_mouse_move(12, -6);
            let mouse_pkts = drain(&mut q);
            assert_eq!(mouse_pkts.len(), 1);
            assert_eq!(magic(&mouse_pkts[0]), MOUSE_MOVE_REL);
        }

        // 8. Co-op / uncaptured (`goes_out == false`) gates out host input on desktop.
        assert!(!fingers_go_out(false, false, true));
        assert!(!fingers_go_out(false, false, false));

        // 9. When `facts.touch == true`, desktop fallback is OFF and native touch sends
        //    byte-identical touch packets (no mouse packets).
        assert!(!desktop_touch_fallback(true));
        let mut touch_a = super::super::touch::Touch::default();
        let mut touch_b = super::super::touch::Touch::default();
        let caps = HostCapabilities {
            feature_flags: 1,
            ..Default::default()
        };
        let mut q_a = nightjar_core::input::InputQueue::new(&caps);
        let mut q_b = nightjar_core::input::InputQueue::new(&caps);
        let _ = drain(&mut q_a);
        let _ = drain(&mut q_b);
        let rect = present::letterbox((1920, 1080), (1280, 800));
        let events = [
            finger(SDL_EVENT_FINGER_DOWN, 1, 0.5, 0.5, 100),
            finger(SDL_EVENT_FINGER_MOTION, 1, 0.6, 0.5, 120),
            finger(SDL_EVENT_FINGER_UP, 1, 0.6, 0.5, 160),
        ];
        for ev in &events {
            let (followed, _) = touch_a.follow_taps(
                ev,
                (1280.0, 800.0),
                super::super::finger_taps::actions(&crate::config::Settings::default()),
            );
            touch_a.handle(&followed, rect, (1280, 800), 1.0, &mut q_a);
            touch_b.handle(ev, rect, (1280, 800), 1.0, &mut q_b);
        }
        assert_eq!(drain(&mut q_a), drain(&mut q_b));
    }
}
