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
pub(crate) fn swap_macos_modifier_key(scancode: SDL_Scancode, held: SDL_Keymod) -> (SDL_Scancode, SDL_Keymod) {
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

/// What a key sends to the PC, or None for a key without a Windows code.
pub(super) fn key_input(
    scancode: SDL_Scancode,
    held: SDL_Keymod,
    system_keys: bool,
    right_alt_as_meta: bool,
    swap_macos_modifiers: bool,
) -> Option<KeyInput> {
    let (scancode, held) = if swap_macos_modifiers {
        swap_macos_modifier_key(scancode, held)
    } else {
        (scancode, held)
    };
    let right_alt_as_meta = right_alt_as_meta && !swap_macos_modifiers;
    let has = |flag: SDL_Keymod| held.0 & flag.0 != 0;
    let mapped = if right_alt_as_meta && scancode == SDL_SCANCODE_RALT { SDL_SCANCODE_RGUI } else { scancode };
    let (code, flags) = keymap::virtual_key(mapped, system_keys || (right_alt_as_meta && scancode == SDL_SCANCODE_RALT))?;
    let mut modifiers = 0u8;
    if has(SDL_KMOD_CTRL) {
        modifiers |= modifier::CTRL;
    }
    if has(SDL_KMOD_LALT) || (!right_alt_as_meta && has(SDL_KMOD_RALT)) {
        modifiers |= modifier::ALT;
    }
    if has(SDL_KMOD_SHIFT) {
        modifiers |= modifier::SHIFT;
    }
    if (has(SDL_KMOD_GUI) && system_keys) || (right_alt_as_meta && has(SDL_KMOD_RALT)) {
        modifiers |= modifier::META;
    }
    Some(KeyInput { code, modifiers, flags })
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
/// The events a microphone-only session acts on: closing the window ends it, and the window's
/// focus and the audio devices (a headset's microphone) still count. Keys, pointers and
/// controllers stay on this device.
pub(super) fn mic_only_handles(kind: SDL_EventType) -> bool {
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
            // For Nightjar's own chords only (mic_only_chord); no key goes to the PC.
            | SDL_EVENT_KEY_DOWN
            | SDL_EVENT_KEY_UP
    )
}

/// The chords Microphone only keeps: disconnect, full screen and minimize. The rest are about
/// input, the picture or the clipboard, which it does not have.
pub(super) fn mic_only_chord(action: Option<crate::shortcuts::Action>) -> bool {
    use crate::shortcuts::Action;
    matches!(action, Some(Action::Disconnect | Action::Fullscreen | Action::Minimize))
}

pub(super) fn pointer_goes_out(captured: bool, focused: bool) -> bool {
    captured && focused
}

/// Whether a mouse button event goes to the PC: presses require capture and focus, while
/// releases also pass if the button is currently held in `mouse_down` so none stays stuck.
pub(super) fn mouse_button_goes_out(captured: bool, focused: bool, down: bool, was_down: bool) -> bool {
    if down { pointer_goes_out(captured, focused) } else { pointer_goes_out(captured, focused) || was_down }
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
    if down { captured && focused } else { (captured && focused) || was_down }
}

/// A wheel turn as the PC's high-resolution scroll. SDL gives a trackpad's turn in fractions of a
/// notch; the queue carries the fraction to the next turn.
pub(super) fn send_wheel(w: &SDL_MouseWheelEvent, q: &mut nightjar_core::input::InputQueue) {
    let (x, y) = crate::sdl::wheel_turn(w);
    let _ = q.send_wheel_turn(f64::from(x), f64::from(y));
}

impl Streaming {
    /// Whether Apple Command↔Alt and Option↔Win modifier swapping is active for this stream.
    pub(super) fn swap_macos_modifiers(&self) -> bool {
        cfg!(any(target_os = "macos", target_os = "ios")) && self.settings.swap_macos_modifiers
    }

    /// What the input filter may send while the loop waits in the present: what this loop would
    /// send itself, with nothing changing it meanwhile (`direct_motion::Rules`).
    pub(super) fn direct_rules(&self, window: *mut SDL_Window) -> direct_motion::Rules {
        // SAFETY: a live window.
        let focused = unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0 };
        // A microphone-only session sends the PC no input at all.
        let ours = self.captured && self.focused && !self.menu_visible && !self.plan.mic_only;
        direct_motion::Rules {
            keys: ours.then_some(direct_motion::KeyRules {
                system_keys: self.system_keys(),
                right_alt_as_meta: self.settings.right_alt_as_meta,
                swap_macos_modifiers: self.swap_macos_modifiers(),
            }),
            clicks: (ours && !self.absolute).then_some(direct_motion::ClickRules { nav_buttons: self.settings.mouse_nav_buttons }),
            // The launch curtain's A and B are the main loop's (`curtain_press`).
            pads: !self.menu_visible && !self.curtain_down() && self.facts.role != AppRole::RemoteMonitor && self.settings.controllers && !self.plan.mic_only
                && (focused || self.settings.background_controllers),
        }
    }

    /// Syncs direct Steam Deck HID emission with stream input rules and Quick Suspend state,
    /// starts the hidraw reader on Steam Deck announce independently of motion settings,
    /// and flushes any pending back-grip/pad-click button transitions.
    pub fn sync_deck_imu(&self, window: *mut SDL_Window, pads: &mut Gamepads) {
        let sending = self.direct_rules(window).pads && !self.quick_suspend.paused();
        pads.set_deck_imu_sending(sending);
        if sending {
            let input = self.session.input_handle();
            pads.ensure_deck_imu_started(&input, &self.shared.waker());
            pads.flush_deck_extra_buttons(&input);
        }
    }

    /// "Mute in background": the stream's sound is silenced while the window is not `focused`,
    /// and comes back when it is. The audio keeps playing, as silence, so it stays in step.
    pub fn audio_follows_focus(&self, focused: bool) {
        let muted = self.settings.mute_on_focus_loss && !focused;
        self.shared.background_muted.store(muted, Ordering::Relaxed);
    }

    /// Handles one SDL event while streaming.
    pub fn handle(
        &mut self,
        event: &SDL_Event,
        window: *mut SDL_Window,
        renderer: *mut SDL_Renderer,
        pads: &mut Gamepads,
    ) {
        self.handle_event(event, window, renderer, pads);
        // Automatic mouse mode: motion queued behind this click as relative input started.
        self.motion_after_click(event);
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
            if self.plan.mic_only && !mic_only_handles(kind) {
                return;
            }
            match kind {
                // Closing Microphone only's window goes back to the PCs; quitting still quits.
                SDL_EVENT_WINDOW_CLOSE_REQUESTED if self.plan.mic_only => {
                    self.exit = Some(Exit::User);
                }
                SDL_EVENT_QUIT if self.plan.mic_only => {
                    self.exit.get_or_insert(Exit::CloseWindow);
                }
                SDL_EVENT_QUIT | SDL_EVENT_WINDOW_CLOSE_REQUESTED => {
                    self.exit = Some(Exit::CloseWindow);
                }
                SDL_EVENT_RENDER_DEVICE_RESET | SDL_EVENT_RENDER_DEVICE_LOST => {
                    let reason = render_device_ended(kind).expect("a render device event");
                    eprintln!("nightjar: {reason}");
                    self.note_render_device_lost(reason.into());
                }
                SDL_EVENT_WINDOW_RESIZED | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED => {
                    #[cfg(windows)]
                    {
                        self.last_output_size = (0, 0);
                    }
                    self.sync_confinement(window);
                }
                SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP => self.key(&event.key, direct_motion::sent(event), window, pads),
                SDL_EVENT_TEXT_INPUT if !event.text.text.is_null() => {
                    let text = std::ffi::CStr::from_ptr(event.text.text).to_string_lossy();
                    self.text(&text);
                }
                SDL_EVENT_KEYMAP_CHANGED => self.report_keyboard_layout(),
                // What this app put there came from the PC or its own controls.
                SDL_EVENT_CLIPBOARD_UPDATE if !event.clipboard.owner => {
                    if let Some(step) = self.clipboard_sync.as_mut().map(|sync| sync.changed(Instant::now())) {
                        self.clipboard_sync_step(step);
                    }
                }
                SDL_EVENT_WINDOW_FOCUS_LOST => {
                    self.focused = false;
                    self.audio_follows_focus(false);
                    self.raise_all_keys_with_pad_mask(pads.active_mask());
                    if !self.settings.background_controllers {
                        pads.stop_rumble();
                        self.session.input(|q| pads.release(q));
                    }
                    if self.captured {
                        self.set_capture(window, false);
                        self.captured = true; // recapture on focus
                    }
                }
                SDL_EVENT_WINDOW_FOCUS_GAINED => {
                    self.focused = true;
                    self.audio_follows_focus(true);
                    if self.captured && !self.menu_visible {
                        self.set_capture(window, true);
                    }
                }
                SDL_EVENT_MOUSE_MOTION => {
                    let m = event.motion;
                    if (self.facts.touch || cfg!(target_os = "ios")) && self.captured && matches!(m.which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID) { return; }
                    if !self.captured && !crate::handheld::gamescope() && !SDL_CursorVisible() {
                        SDL_ShowCursor();
                    }
                    if !pointer_goes_out(self.captured, self.focused) {
                        return;
                    }
                    if self.absolute {
                        // Automatic mouse mode: a warp's own motion is never sent.
                        if self.drop_warp_echo(m.x, m.y) {
                            return;
                        }
                        // The PC hid, locked or keeps re-centring its cursor: relative input
                        // starts before this motion goes, and it goes as relative motion, with
                        // what SDL had queued (relative mode flushes that).
                        if self.motion_switches_to_relative(m.which) {
                            self.switch_on_motion(window, (m.xrel, m.yrel));
                            return;
                        }
                        self.absolute_position(m.x, m.y, window, renderer);
                    } else {
                        self.direct_motion.send(m.xrel, m.yrel, self.settings.mouse_speed);
                    }
                }
                SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                    let b = event.button;
                    if direct_motion::sent(event) {
                        if let Some(button) = mouse_button_code(b.button, self.settings.mouse_nav_buttons) {
                            reconcile_sent_press(
                                &mut self.mouse_down,
                                button,
                                b.down,
                                self.direct_motion.is_sent_button_down(button),
                            );
                            self.mouse_buttons_changed(window);
                        }
                        return;
                    }
                    if (self.facts.touch || cfg!(target_os = "ios")) && self.captured && matches!(b.which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID) { return; }
                    if !self.captured {
                        if b.down && !self.curtain_down() {
                            if self.facts.role == AppRole::RemoteMonitor {
                                self.show_toast(tr(
                                    "Remote Monitor is view-only. Use Desktop for mouse and keyboard.",
                                ));
                                return;
                            }
                            // The first click only takes the pointer; the launch curtain's buttons
                            // have it while the curtain is down.
                            self.set_capture(window, true);
                            if self.absolute {
                                self.absolute_position(b.x, b.y, window, renderer);
                            }
                        }
                        return;
                    }
                    let Some(button) = mouse_button_code(b.button, self.settings.mouse_nav_buttons) else { return };
                    if !mouse_button_goes_out(self.captured, self.focused, b.down, self.mouse_down.contains(&button)) {
                        return;
                    }
                    if b.down {
                        self.mouse_down.insert(button);
                    } else {
                        self.mouse_down.remove(&button);
                        self.direct_motion.clear_sent_button(button);
                    }
                    self.session.input(|q| {
                        let _ = q.send_mouse_button(button, b.down);
                    });
                    // The release reaches the PC before any switch it allows.
                    self.mouse_buttons_changed(window);
                }
                SDL_EVENT_MOUSE_WHEEL => {
                    if !pointer_goes_out(self.captured, self.focused) || direct_motion::sent(event) {
                        return;
                    }
                    self.session.input(|q| send_wheel(&event.wheel, q));
                }
                SDL_EVENT_FINGER_DOWN | SDL_EVENT_FINGER_MOTION | SDL_EVENT_FINGER_UP | SDL_EVENT_FINGER_CANCELED => {
                    if !self.captured || !self.focused || self.plan.mic_only { return; }
                    let f = event.tfinger;
                    // Ignore indirect touch devices (e.g. macOS Force Touch trackpads); only direct
                    // touchscreens may drive on-screen controls or screen-touch input.
                    if SDL_GetTouchDeviceType(f.touchID) != SDL_TOUCH_DEVICE_DIRECT {
                        return;
                    }
                    if cfg!(target_os = "ios") {
                        let mut win_size = (0, 0);
                        SDL_GetWindowSize(window, &mut win_size.0, &mut win_size.1);
                        let (win_w, win_h) = (win_size.0.max(1) as f32, win_size.1.max(1) as f32);
                        let portrait = win_h > win_w;
                        let display_scale = SDL_GetWindowDisplayScale(window);
                        let density_raw = SDL_GetWindowPixelDensity(window);
                        let density_val = if density_raw > 0.0 { density_raw } else { 1.0 };
                        let ppp = if display_scale > 0.0 { display_scale } else { density_val };
                        let zoom = self.mobile.ui_zoom_factor.max(0.1);
                        let pt_scale = (density_val / ppp) / zoom;
                        let logical_w = (win_w * pt_scale).max(1.0);
                        let logical_h = (win_h * pt_scale).max(1.0);
                        let px = f.x * logical_w;
                        let py = f.y * logical_h;

                        // 1. Virtual on-screen touch gamepad consumes touches over active pad controls.
                        let osc_active = nightjar_policy::onscreen_pad::should_show_onscreen_pad(
                            self.settings.show_onscreen_controls,
                            self.settings.osc_auto_hide,
                            self.settings.osc_only_l3_r3,
                            pads.connected_count() > 0,
                        ) && self.sends_controllers();
                        if self.mobile.osc_was_active && !osc_active {
                            self.release_virtual_pad(pads);
                        }
                        self.mobile.osc_was_active = osc_active;
                        if osc_active {
                            let safe_pt = self.mobile.safe_insets_for(window);
                            let safe = super::mobile_runtime::SafeInsets {
                                top: safe_pt.top / zoom,
                                bottom: safe_pt.bottom / zoom,
                                left: safe_pt.left / zoom,
                                right: safe_pt.right / zoom,
                            };
                            let bounds = super::mobile_runtime::MobileRuntime::pad_bounds(
                                (logical_w, logical_h),
                                safe,
                            );
                            let scale = (self.settings.osc_scale as f32 / 100.0).clamp(0.6, 1.6);
                            let fid = f.fingerID.0;
                            let deadzone = self.settings.deadzone.max(8);
                            let swap_face = self.settings.swap_face_buttons;
                            let only_l3_r3 = self.settings.osc_only_l3_r3;
                            let stick_mode = self.settings.osc_stick_mode;
                            let (pad_runtime, layout) = self.mobile.pad_parts_mut(portrait);
                            let (consumed, haptic) = match kind {
                                SDL_EVENT_FINGER_DOWN => pad_runtime.touch_down(
                                    fid,
                                    px,
                                    py,
                                    bounds,
                                    layout,
                                    scale,
                                    only_l3_r3,
                                    stick_mode,
                                    deadzone,
                                    swap_face,
                                ),
                                SDL_EVENT_FINGER_MOTION => (
                                    pad_runtime.touch_move(
                                        fid,
                                        px,
                                        py,
                                        bounds,
                                        layout,
                                        scale,
                                        deadzone,
                                        swap_face,
                                    ),
                                    false,
                                ),
                                _ => (
                                    pad_runtime.touch_up(
                                        fid,
                                        bounds,
                                        layout,
                                        scale,
                                        deadzone,
                                        swap_face,
                                    ),
                                    false,
                                ),
                            };
                            if consumed {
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

                        // 2. Mobile 6-mode touch engine (Trackpad, Touchpad, Direct, LocalCursor, MultiTouch, Off).
                        let touch_cfg = super::mobile_runtime::MobileRuntime::touch_config(
                            &self.settings,
                            self.facts.touch,
                        );
                        let fallback = if self.mobile.last_video_rect.is_some() {
                            None
                        } else {
                            let mut area = (0, 0);
                            SDL_GetCurrentRenderOutputSize(renderer, &mut area.0, &mut area.1);
                            let picture = self.picture_size(area);
                            let base_rect = viewport(
                                picture,
                                area,
                                self.settings.video_scaling,
                                self.settings.align_video_top,
                            );
                            let safe_pt = self.mobile.safe_insets_for(window);
                            let adj = super::mobile_runtime::adjust_video_rect(
                                base_rect,
                                area,
                                safe_pt,
                                density_val.clamp(1.0, 4.0),
                                super::mobile_runtime::effective_safe_area_fit(
                                    self.settings.safe_area_fit && cfg!(target_os = "ios"),
                                    self.settings.video_scaling,
                                ),
                                self.settings.picture_position_x,
                                self.settings.picture_position_y,
                                self.mobile.zoom_scale,
                                self.mobile.pan_x,
                                self.mobile.pan_y,
                            );
                            Some((adj, area))
                        };
                        let vp = self.mobile.video_viewport(fallback, (win_w, win_h));
                        let (fx, fy) = if self.settings.flip_screen && cfg!(target_os = "ios") {
                            (1.0 - f.x, 1.0 - f.y)
                        } else {
                            (f.x, f.y)
                        };
                        let now_ms = self.started.elapsed().as_millis() as u64;
                        let mut actions = std::mem::take(&mut self.mobile.touch_actions_scratch);
                        actions.clear();
                        match kind {
                            SDL_EVENT_FINGER_DOWN => self.mobile.touch_sm.finger_down(
                                f.fingerID.0, fx, fy, now_ms, &touch_cfg, vp, &mut actions,
                            ),
                            SDL_EVENT_FINGER_MOTION => self.mobile.touch_sm.finger_move(
                                f.fingerID.0, fx, fy, now_ms, &touch_cfg, vp, &mut actions,
                            ),
                            _ => self.mobile.touch_sm.finger_up(
                                f.fingerID.0, fx, fy, now_ms, kind == SDL_EVENT_FINGER_CANCELED, &touch_cfg, &mut actions,
                            ),
                        }
                        if !actions.is_empty() {
                            let ref_w = (self.facts.width.clamp(1, i32::from(i16::MAX))) as i16;
                            let ref_h = (self.facts.height.clamp(1, i32::from(i16::MAX))) as i16;
                            let mobile = &mut self.mobile;
                            self.session.input(|q| mobile.apply_touch_actions(&actions, (ref_w, ref_h), q));
                            self.needs_redraw = true;
                        }
                        actions.clear();
                        self.mobile.touch_actions_scratch = actions;
                        if !nightjar_policy::touch_modes::TouchStateMachine::forwards_native_multi_touch(&touch_cfg) {
                            return;
                        }
                    }
                    if !self.facts.touch { return; }
                    let density = SDL_GetWindowPixelDensity(window).max(0.01);
                    let (rect, area) = self.mobile.last_video_rect.unwrap_or_else(|| {
                        let mut area = (0, 0);
                        SDL_GetCurrentRenderOutputSize(renderer, &mut area.0, &mut area.1);
                        let picture = self.picture_size(area);
                        let rect = viewport(picture, area, self.settings.video_scaling, self.settings.align_video_top);
                        (rect, area)
                    });
                    if self.settings.flip_screen && cfg!(target_os = "ios") {
                        let mut flipped = *event;
                        flipped.tfinger.x = 1.0 - f.x;
                        flipped.tfinger.y = 1.0 - f.y;
                        self.session.input(|q| self.touch.handle(&flipped, rect, area, density, q));
                    } else {
                        self.session.input(|q| self.touch.handle(event, rect, area, density, q));
                    }
                }
                SDL_EVENT_PEN_MOTION | SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP | SDL_EVENT_PEN_AXIS
                | SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP | SDL_EVENT_PEN_PROXIMITY_OUT => {
                    if !self.facts.touch || !self.captured || !self.focused { return; }
                    let density = SDL_GetWindowPixelDensity(window).max(0.01);
                    let (rect, area) = self.mobile.last_video_rect.unwrap_or_else(|| {
                        let mut area = (0, 0);
                        SDL_GetCurrentRenderOutputSize(renderer, &mut area.0, &mut area.1);
                        let picture = self.picture_size(area);
                        let rect = viewport(picture, area, self.settings.video_scaling, self.settings.align_video_top);
                        (rect, area)
                    });
                    if self.settings.flip_screen && cfg!(target_os = "ios") && kind != SDL_EVENT_PEN_PROXIMITY_OUT {
                        let (mut win_w, mut win_h) = (0, 0);
                        SDL_GetWindowSize(window, &mut win_w, &mut win_h);
                        let (wf, hf) = (win_w.max(1) as f32, win_h.max(1) as f32);
                        let mut flipped = *event;
                        match kind {
                            SDL_EVENT_PEN_MOTION => {
                                flipped.pmotion.x = wf - flipped.pmotion.x;
                                flipped.pmotion.y = hf - flipped.pmotion.y;
                            }
                            SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => {
                                flipped.ptouch.x = wf - flipped.ptouch.x;
                                flipped.ptouch.y = hf - flipped.ptouch.y;
                            }
                            SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => {
                                flipped.pbutton.x = wf - flipped.pbutton.x;
                                flipped.pbutton.y = hf - flipped.pbutton.y;
                            }
                            SDL_EVENT_PEN_AXIS => {
                                flipped.paxis.x = wf - flipped.paxis.x;
                                flipped.paxis.y = hf - flipped.paxis.y;
                            }
                            _ => {}
                        }
                        self.session.input(|q| self.touch.handle(&flipped, rect, area, density, q));
                    } else {
                        self.session.input(|q| self.touch.handle(event, rect, area, density, q));
                    }
                }
                SDL_EVENT_GAMEPAD_ADDED => {
                    if let Err(why) = pads.added(event.gdevice.which) {
                        self.show_toast(why.message());
                    }
                    if self.controller_audio_available() { pads.auto_audio(); }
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
                    self.session.input(|q| pads.release_mouse(event.gdevice.which, q));
                    let removed = pads.removed(event.gdevice.which);
                    if let Some(index) = removed
                        && self.sends_controllers() {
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
                    let focused = SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0;
                    let allowed = self.facts.role != AppRole::RemoteMonitor
                        && self.settings.controllers
                        && (focused || self.settings.background_controllers);
                    if acted.is_none() && !allowed {
                        return;
                    }
                    if launch_curtain::pad_input(kind) && self.curtain_down() && !self.menu_visible {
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
                        match pads.handle_curtain(event) {
                            Some(Action::Quit) => self.exit = Some(Exit::User),
                            Some(Action::Menu) => self.toggle_menu(window, pads),
                            _ => {}
                        }
                        return;
                    }
                    let mut action = acted;
                    if acted.is_none() {
                        self.session.input(|q| action = pads.handle(event, q));
                    }
                    match action {
                        Some(Action::Quit) => self.exit = Some(Exit::User),
                        Some(Action::Menu) => self.toggle_menu(window, pads),
                        Some(Action::Mouse(active)) => self.show_toast(menu_extras::mouse_toast(pads, active, true)),
                        None => {}
                    }
                }
            }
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
        if !self.curtain_down() || self.menu_visible {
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
    pub(super) fn absolute_position(&mut self, x: f32, y: f32, window: *mut SDL_Window, renderer: *mut SDL_Renderer) {
        let sent @ (rx, ry, sw, sh) = self.pointer_map(window, renderer).reference(x, y);
        let queued = self.session.input(|q| q.send_mouse_position(rx, ry, sw, sh).is_ok());
        if let Some(auto) = self.mouse_auto.as_mut().filter(|_| queued) {
            let (x_norm, y_norm) = mouse_mode::sent_norm(sent);
            auto.policy.note_sent(x_norm, y_norm);
        }
    }

    /// `sent`: the input filter sent it while the loop waited in the present.
    pub(super) fn key(&mut self, k: &SDL_KeyboardEvent, sent: bool, window: *mut SDL_Window, pads: &mut Gamepads) {
        let swap_macos = self.swap_macos_modifiers();
        if k.repeat {
            // The PC repeats a held key itself; SDL's repeated text is that key's too.
            let held = key_input(k.scancode, k.r#mod, self.system_keys(), self.settings.right_alt_as_meta, swap_macos)
                .is_some_and(|key| self.keys_down.contains(&key.code));
            if k.down && held {
                self.text_field.key_down(text_field::types(k.key, k.r#mod));
            }
            return;
        }
        if sent {
            if let Some(KeyInput { code, .. }) =
                key_input(k.scancode, k.r#mod, self.system_keys(), self.settings.right_alt_as_meta, swap_macos)
                && reconcile_sent_press(&mut self.keys_down, code, k.down, self.direct_motion.is_sent_key_down(code))
                && self.captured
                && self.focused
            {
                self.text_field.key_down(text_field::types(k.key, k.r#mod));
            }
            return;
        }
        if self.plan.mic_only
            && !(k.down && mic_only_chord(crate::shortcuts_runtime::key_action(crate::shortcuts::Scope::Stream, k.scancode, k.r#mod)))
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
                Some(Action::Capture) => {
                    let on = !self.captured;
                    self.raise_all_keys_with_pad_mask(pads.active_mask());
                    self.set_capture(window, on);
                    let release = crate::shortcuts::chord_for(Scope::Stream, Action::Capture).map(crate::shortcuts::Chord::text);
                    self.show_toast(match (on, release) {
                        (true, Some(keys)) => trf("Input captured. {} releases it.", &[&keys]),
                        (true, None) => tr("Input captured.").to_owned(),
                        (false, _) => tr("Input released. Click the stream to capture it.").to_owned(),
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
                    let on = self.captured;
                    self.set_capture(window, false);
                    self.set_capture(window, on);
                    self.show_toast(if self.absolute {
                        tr("Mouse: desktop pointer")
                    } else {
                        tr("Mouse: captured for games")
                    });
                    return;
                }
                // While automatic mouse mode runs: its mode locked, or automatic again. Otherwise
                // the chord is the PC's.
                Some(Action::MouseModeLock) if self.automatic_mouse_engaged() => {
                    use nightjar_policy::cursor_mode::{Mode, Source};
                    self.release_win_keys();
                    if let Some(decision) = self.toggle_mouse_lock(window) {
                        self.show_toast(match (decision.source, decision.mode) {
                            (Source::Locked, Mode::Absolute) => tr("Mouse: desktop pointer, locked"),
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
                            SDL_SetWindowFullscreenMode(window, std::ptr::null());
                            SDL_SetWindowFullscreen(window, false);
                        } else {
                            let exclusive = self.settings.window_mode
                                == crate::config::WindowMode::Fullscreen
                                && !crate::handheld::gamescope()
                                && !crate::kms::active();
                            if exclusive {
                                let id = SDL_GetDisplayForWindow(window);
                                let mut mode: SDL_DisplayMode = std::mem::zeroed();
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
                                    if top > 0.0 { top } else { self.facts.fps as f32 }
                                } else {
                                    self.facts.fps as f32
                                };
                                if SDL_GetClosestFullscreenDisplayMode(
                                    id,
                                    self.facts.width,
                                    self.facts.height,
                                    refresh_hz,
                                    true,
                                    &mut mode,
                                ) {
                                    SDL_SetWindowFullscreenMode(window, &mode);
                                } else {
                                    SDL_SetWindowFullscreenMode(window, std::ptr::null());
                                }
                            } else {
                                SDL_SetWindowFullscreenMode(window, std::ptr::null());
                            }
                            SDL_SetWindowFullscreen(window, true);
                        }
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
        }
        let Some(KeyInput { code, modifiers, flags }) =
            key_input(k.scancode, k.r#mod, self.system_keys(), self.settings.right_alt_as_meta, swap_macos)
        else {
            return;
        };
        if !key_goes_out(self.captured, self.focused, k.down, self.keys_down.contains(&code)) {
            return;
        }
        if k.down {
            self.keys_down.insert(code);
            self.text_field.key_down(text_field::types(k.key, k.r#mod));
        } else {
            self.keys_down.remove(&code);
            self.direct_motion.clear_sent_key(code);
        }
        self.session.input(|q| {
            let _ = q.send_keyboard(0x8000 | code, k.down, modifiers, flags);
        });
    }

    /// Text from SDL text input: only what a touch keyboard typed goes to the PC, as UTF-8.
    pub(super) fn text(&mut self, text: &str) {
        let Some(text) = self.text_field.text(text) else { return; };
        if !self.captured || !self.focused {
            return;
        }
        self.session.input(|q| {
            if let Err(error) = q.send_text(text) {
                eprintln!("nightjar: text field: could not send text: {error}");
            }
        });
    }
}

#[cfg(test)]
mod mic_only_tests {
    use super::*;

    #[test]
    fn microphone_only_keeps_only_the_chords_that_are_not_about_input() {
        use crate::shortcuts::Action;
        for kept in [Action::Disconnect, Action::Fullscreen, Action::Minimize] {
            assert!(mic_only_chord(Some(kept)), "{kept:?}");
        }
        for dropped in [Action::Capture, Action::MouseMode, Action::MouseModeLock, Action::SendClipboard, Action::StreamControls] {
            assert!(!mic_only_chord(Some(dropped)), "{dropped:?}");
        }
        assert!(!mic_only_chord(None), "an ordinary key never goes");
        assert!(mic_only_handles(SDL_EVENT_KEY_DOWN) && !mic_only_handles(SDL_EVENT_MOUSE_MOTION));
    }

    #[test]
    fn unfocused_stream_drops_presses_but_still_releases_held_keys_and_buttons() {
        assert!(key_goes_out(true, true, true, false));
        assert!(!key_goes_out(true, false, true, false), "unfocused press must not reach host");
        assert!(!key_goes_out(false, true, true, false), "uncaptured press must not reach host");
        assert!(key_goes_out(true, false, false, true), "held key release still goes out");
        assert!(!key_goes_out(true, false, false, false), "unheld key release while unfocused is dropped");

        assert!(mouse_button_goes_out(true, true, true, false));
        assert!(!mouse_button_goes_out(true, false, true, false), "unfocused click must not reach host");
        assert!(mouse_button_goes_out(true, false, false, true), "held mouse button release still goes out");
        assert!(!mouse_button_goes_out(true, false, false, false), "unheld mouse button release while unfocused is dropped");
    }

    #[test]
    fn direct_motion_sent_presses_reconcile_before_early_returns_and_after_raise_all_keys() {
        let mut held = HashSet::new();
        // Press sent by DirectMotion and still down in filter: recorded even if capture later dropped.
        assert!(reconcile_sent_press(&mut held, mouse_button::LEFT, true, true));
        assert!(held.contains(&mouse_button::LEFT));
        // Matching release removes it.
        assert!(!reconcile_sent_press(&mut held, mouse_button::LEFT, false, false));
        assert!(held.is_empty());
        // Press already released by raise_all_keys() before SDL_PollEvent drained it: not re-added.
        assert!(!reconcile_sent_press(&mut held, mouse_button::LEFT, true, false));
        assert!(held.is_empty());
    }

    #[test]
    fn swap_macos_modifier_key_swaps_scancodes_and_modifier_bits_symmetrically() {
        let base_other = SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LSHIFT.0 | SDL_KMOD_CAPS.0);
        for (src_scan, dst_scan, src_mod, dst_mod) in [
            (SDL_SCANCODE_LGUI, SDL_SCANCODE_LALT, SDL_KMOD_LGUI, SDL_KMOD_LALT),
            (SDL_SCANCODE_LALT, SDL_SCANCODE_LGUI, SDL_KMOD_LALT, SDL_KMOD_LGUI),
            (SDL_SCANCODE_RGUI, SDL_SCANCODE_RALT, SDL_KMOD_RGUI, SDL_KMOD_RALT),
            (SDL_SCANCODE_RALT, SDL_SCANCODE_RGUI, SDL_KMOD_RALT, SDL_KMOD_RGUI),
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
    fn key_input_with_swap_macos_modifiers_maps_command_to_alt_and_option_to_win() {
        // With system_keys = true: Command -> VK_LMENU/VK_RMENU (ALT), Option -> VK_LWIN/VK_RWIN (META).
        assert_eq!(
            key_input(SDL_SCANCODE_LGUI, SDL_KMOD_LGUI, true, false, true),
            Some(KeyInput { code: 0xA4, modifiers: modifier::ALT, flags: 0 })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_RGUI, SDL_KMOD_RGUI, true, false, true),
            Some(KeyInput { code: 0xA5, modifiers: modifier::ALT, flags: 0 })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_LALT, SDL_KMOD_LALT, true, false, true),
            Some(KeyInput { code: 0x5B, modifiers: modifier::META, flags: 0 })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_RALT, SDL_KMOD_RALT, true, false, true),
            Some(KeyInput { code: 0x5C, modifiers: modifier::META, flags: 0 })
        );
        // Chords: Command+Tab -> Alt+Tab; Option+D -> Win+D.
        assert_eq!(
            key_input(SDL_SCANCODE_TAB, SDL_KMOD_LGUI, true, false, true),
            Some(KeyInput { code: 0x09, modifiers: modifier::ALT, flags: 0 })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_D, SDL_KMOD_LALT, true, false, true),
            Some(KeyInput { code: 0x44, modifiers: modifier::META, flags: 0 })
        );

        // With system_keys = false: Command STILL sends VK_LMENU/VK_RMENU (ALT), while Option
        // drops symmetrically on both down and up (zero stuck keys) and carries no META bit.
        assert_eq!(
            key_input(SDL_SCANCODE_LGUI, SDL_KMOD_LGUI, false, false, true),
            Some(KeyInput { code: 0xA4, modifiers: modifier::ALT, flags: 0 })
        );
        assert_eq!(
            key_input(SDL_SCANCODE_RGUI, SDL_KMOD_RGUI, false, false, true),
            Some(KeyInput { code: 0xA5, modifiers: modifier::ALT, flags: 0 })
        );
        assert_eq!(key_input(SDL_SCANCODE_LALT, SDL_KMOD_LALT, false, false, true), None);
        assert_eq!(key_input(SDL_SCANCODE_LALT, SDL_KMOD_NONE, false, false, true), None);
        assert_eq!(key_input(SDL_SCANCODE_RALT, SDL_KMOD_RALT, false, false, true), None);
        assert_eq!(key_input(SDL_SCANCODE_RALT, SDL_KMOD_NONE, false, false, true), None);
        assert_eq!(
            key_input(SDL_SCANCODE_D, SDL_KMOD_LALT, false, false, true),
            Some(KeyInput { code: 0x44, modifiers: 0, flags: 0 })
        );
    }

    #[test]
    fn key_input_skips_right_alt_as_meta_when_swap_macos_modifiers_is_enabled() {
        // Physical Right Command (RGUI -> RALT) must stay VK_RMENU (ALT) even when right_alt_as_meta=true.
        for system_keys in [false, true] {
            assert_eq!(
                key_input(SDL_SCANCODE_RGUI, SDL_KMOD_RGUI, system_keys, true, true),
                Some(KeyInput { code: 0xA5, modifiers: modifier::ALT, flags: 0 }),
                "system_keys={system_keys}: Right Command must not be turned back into Win"
            );
            assert_eq!(
                key_input(SDL_SCANCODE_A, SDL_KMOD_RGUI, system_keys, true, true),
                Some(KeyInput { code: 0x41, modifiers: modifier::ALT, flags: 0 }),
                "system_keys={system_keys}: Right Command+A carries ALT, not META"
            );
        }
        // Physical Right Option (RALT -> RGUI) obeys system_keys cleanly rather than bypassing it via right_alt_as_meta.
        assert_eq!(key_input(SDL_SCANCODE_RALT, SDL_KMOD_RALT, false, true, true), None);
        assert_eq!(
            key_input(SDL_SCANCODE_RALT, SDL_KMOD_RALT, true, true, true),
            Some(KeyInput { code: 0x5C, modifiers: modifier::META, flags: 0 })
        );
        // With swap_macos_modifiers=false, right_alt_as_meta still works as before.
        assert_eq!(
            key_input(SDL_SCANCODE_RALT, SDL_KMOD_RALT, false, true, false),
            Some(KeyInput { code: 0x5C, modifiers: modifier::META, flags: 0 })
        );
    }
}
