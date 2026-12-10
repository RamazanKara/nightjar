//! The launcher: its events, controller navigation and frame, the latency bench's frame, and the file
//! dialogs of the shared folder browser.

use std::cell::Cell;

use super::*;
use nightjar_desktop_media::shortcuts_runtime::ButtonSdlExt;

mod helpers;
pub(crate) use helpers::{
    animations_seen, effective_launcher_window_mode, pointer_input, ui_gamepad_navigation_allowed,
    window_shown, FolderPick, StickNav, TriggerNav,
};
use helpers::decodes_on_device;

thread_local! {
    /// Monotonic counter bumped on the main thread whenever `handle_launcher_event` processes a
    /// waking SDL event, letting `launcher_frame` tell a timeout wakeup from real input/wakeups.
    static LAUNCHER_WAKE_EVENTS: Cell<u64> = const { Cell::new(0) };
    /// True once the launcher UI has rendered at least one visible frame.
    static LAUNCHER_DRAWN_ONCE: Cell<bool> = const { Cell::new(false) };
}

/// Inputs deciding whether the launcher should run egui layout/paint/present on this iteration
/// after background draining (`pads.poll_sc26`, `hosts.drain`, workers) has already run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LauncherUiGate {
    /// Window is on screen (not minimized or hidden: `window_shown`).
    pub shown: bool,
    /// Window is visible, unobstructed, and focused (`animations_seen`); continuous animations
    /// (`busy_or_animating`, `repaint_due`, `controller_test`) only tick while this is true.
    pub animations_seen: bool,
    /// At least one visible launcher frame has already been rendered.
    pub has_drawn_once: bool,
    /// `wait_launcher_events` delivered at least one waking SDL event.
    pub sdl_event: bool,
    /// SC26 HID controller produced launcher events.
    pub sc26_event: bool,
    /// Host polling, workers, arbitration, update checks, or nav repeat changed state.
    pub state_changed: bool,
    /// Window geometry/visibility/theme flag (`self.window_changed`).
    pub window_changed: bool,
    /// Active spinner, connecting/waking/pairing/file op, screenshot, or latency bench.
    pub busy_or_animating: bool,
    /// egui's requested `repaint_in` delay has elapsed (`Some(Duration::ZERO)`).
    pub repaint_due: bool,
    /// Controller test screen continuously reads live stick/trigger values.
    pub controller_test: bool,
    /// egui already has queued input events waiting to be consumed.
    pub gui_input_pending: bool,
}

/// Returns whether the launcher should execute its egui UI + tessellation + present pass.
/// Minimized/hidden windows skip UI work completely. Visible unfocused windows still paint on
/// real updates (first frame, SDL/SC26 input, state/window changes, or queued egui input) while
/// suppressing continuous animation ticks (`busy_or_animating`, `repaint_due`, `controller_test`).
pub(crate) const fn should_run_launcher_ui(g: LauncherUiGate) -> bool {
    if !g.shown {
        return false;
    }
    let real_update = !g.has_drawn_once
        || g.sdl_event
        || g.sc26_event
        || g.state_changed
        || g.window_changed
        || g.gui_input_pending;
    let animation_tick =
        g.animations_seen && (g.busy_or_animating || g.repaint_due || g.controller_test);
    real_update || animation_tick
}

/// SDL events that can change whether this window's display supports HDR (`nightjar#276`):
/// HDR state changes, display/mode changes, display hotplug, or regaining window focus (after
/// toggling OS HDR in another window).
pub(crate) fn refreshes_hdr_display(kind: SDL_EventType) -> bool {
    matches!(
        kind,
        SDL_EVENT_WINDOW_HDR_STATE_CHANGED
            | SDL_EVENT_WINDOW_DISPLAY_CHANGED
            | SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED
            | SDL_EVENT_DISPLAY_ADDED
            | SDL_EVENT_DISPLAY_REMOVED
            | SDL_EVENT_WINDOW_FOCUS_GAINED
    )
}

impl App {
    /// Refreshes `launcher.hdr_display` from the single-source-of-truth display HDR probe.
    pub(crate) fn refresh_hdr_display(&mut self) {
        let capable = sdl::display_hdr_capable(self.window, self.renderer);
        if self.launcher.hdr_display != capable {
            self.launcher.hdr_display = capable;
            self.window_changed = true;
        }
    }
    /// Whether controller navigation of launcher menus is currently enabled.
    pub(crate) fn ui_gamepad_enabled(&self) -> bool {
        ui_gamepad_navigation_allowed(
            self.cli_disable_ui_gamepad,
            self.launcher.settings.disable_ui_gamepad,
        )
    }

    /// Gamepad buttons and the left stick become arrow keys, Enter and Escape for egui.
    /// Returns `true` when navigation emitted a key or updated held stick state.
    pub(crate) fn navigate(&mut self, event: &SDL_Event) -> bool {
        if self.streaming.is_none() && !self.ui_gamepad_enabled() {
            self.stick_nav.clear();
            self.trigger_nav.clear();
            self.nav_repeat.clear();
            return false;
        }
        // SAFETY: union members read by event type.
        unsafe {
            match SDL_EventType(event.r#type) {
                SDL_EVENT_GAMEPAD_BUTTON_DOWN => {
                    let swap = if self.streaming.is_some() { self.pads.swap_face_buttons } else { self.launcher.settings.swap_face_buttons };
                    let button = SDL_GamepadButton(i32::from(event.gbutton.button));
                    let key = match button {
                        SDL_GAMEPAD_BUTTON_DPAD_UP => Some(egui::Key::ArrowUp),
                        SDL_GAMEPAD_BUTTON_DPAD_DOWN => Some(egui::Key::ArrowDown),
                        SDL_GAMEPAD_BUTTON_DPAD_LEFT => Some(egui::Key::ArrowLeft),
                        SDL_GAMEPAD_BUTTON_DPAD_RIGHT => Some(egui::Key::ArrowRight),
                        // What the other buttons do is the binding list's (shortcuts.rs, which Help shows).
                        _ => match shortcuts::Button::from_sdl(button).and_then(|b| shortcuts::pad_action(b, swap)) {
                            Some(Action::OpenSettings) => {
                                if self.streaming.is_none() && matches!(self.launcher.dialog, Dialog::None) && !self.attempts.is_connecting() && self.probe.is_none() {
                                    if let Some(command) = self.launcher.screen.save_command() { self.command(command); }
                                    self.launcher.open_settings();
                                }
                                None
                            }
                            Some(action @ (Action::PreviousTab | Action::NextTab)) => {
                                if self.streaming.is_none() && self.launcher.screen == Screen::HdrCalibration {
                                    return {
                                        let key = if action == Action::NextTab {
                                            egui::Key::PageUp
                                        } else {
                                            egui::Key::PageDown
                                        };
                                        self.push_nav(key);
                                        true
                                    };
                                }
                                if self.streaming.is_none() && !self.attempts.is_connecting() && self.probe.is_none() {
                                    let mut commands = Vec::new();
                                    self.launcher.step_destination(&self.gui.ctx, action == Action::NextTab, &mut commands);
                                    for command in commands { self.command(command); }
                                }
                                None
                            }
                            Some(action) => nav_key(action),
                            None => None,
                        },
                    };
                    if let Some(key) = key {
                        self.push_nav(key);
                        if matches!(key, egui::Key::ArrowUp | egui::Key::ArrowDown | egui::Key::ArrowLeft | egui::Key::ArrowRight) {
                            self.nav_repeat.hold(event.gbutton.which.0, nav_repeat::Input::Button(event.gbutton.button), key, Instant::now());
                        }
                        return true;
                    }
                    false
                }
                SDL_EVENT_GAMEPAD_BUTTON_UP => {
                    self.nav_repeat.release(event.gbutton.which.0, nav_repeat::Input::Button(event.gbutton.button));
                    true
                }
                SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                    let a = event.gaxis;
                    match SDL_GamepadAxis(i32::from(a.axis)) {
                        SDL_GAMEPAD_AXIS_LEFT_TRIGGER if self.streaming.is_none() => {
                            if self.trigger_nav.update(a.which.0, 0, a.value) {
                                self.push_nav(ui::numpad::KEY_TRIGGER_LEFT);
                                return true;
                            }
                            return false;
                        }
                        SDL_GAMEPAD_AXIS_RIGHT_TRIGGER if self.streaming.is_none() => {
                            if self.trigger_nav.update(a.which.0, 1, a.value) {
                                self.push_nav(ui::numpad::KEY_TRIGGER_RIGHT);
                                return true;
                            }
                            return false;
                        }
                        _ => {}
                    }
                    let (slot, key_neg, key_pos) = match SDL_GamepadAxis(i32::from(a.axis)) {
                        SDL_GAMEPAD_AXIS_LEFTX => (0, egui::Key::ArrowLeft, egui::Key::ArrowRight),
                        SDL_GAMEPAD_AXIS_LEFTY => (1, egui::Key::ArrowUp, egui::Key::ArrowDown),
                        _ => return false,
                    };
                    let (prev, next) = self.stick_nav.update(a.which.0, slot, a.value);
                    if prev == next {
                        return false;
                    }
                    if next != 0 {
                        let key = if next < 0 { key_neg } else { key_pos };
                        self.push_nav(key);
                        self.nav_repeat.hold(a.which.0, nav_repeat::Input::Axis(a.axis, next > 0), key, Instant::now());
                    } else {
                        self.nav_repeat.release(a.which.0, nav_repeat::Input::Axis(a.axis, prev > 0));
                    }
                    true
                }
                _ => false,
            }
        }
    }

    pub(crate) fn handle_sc26_launcher_events(&mut self, events: &[SDL_Event]) {
        for event in events {
            // SAFETY: reading event type and matching union fields.
            let kind = SDL_EventType(unsafe { event.r#type });
            if kind == SDL_EVENT_GAMEPAD_REMOVED {
                let pad_id = unsafe { event.gdevice.which.0 };
                self.stick_nav.remove_pad(pad_id);
                self.trigger_nav.remove_pad(pad_id);
                self.nav_repeat.remove_pad(pad_id);
                continue;
            }
            if !self.ui_gamepad_enabled() {
                continue;
            }
            if let Some(source) = input_source::of(event, |id| self.pads.real_pad_type(id)) {
                if matches!(source, input_source::InputSource::Pad(_)) {
                    self.screen_awake.active(Instant::now());
                }
                self.launcher.input_source = source;
            }
            if matches!(
                kind,
                SDL_EVENT_GAMEPAD_BUTTON_DOWN
                    | SDL_EVENT_GAMEPAD_BUTTON_UP
                    | SDL_EVENT_GAMEPAD_AXIS_MOTION
            ) && (self.launcher.screen != Screen::Controllers || !self.launcher.controller_test)
                && self.navigate(event)
            {
                self.window_changed = true;
            }
        }
    }

    pub(super) fn handle_launcher_event(&mut self, event: &SDL_Event) {
        let controller_test =
            self.launcher.screen == Screen::Controllers && self.launcher.controller_test;
        if launcher_event_wakes_frame(event, controller_test, self.stick_nav.any_held()) {
            LAUNCHER_WAKE_EVENTS.with(|n| n.set(n.get().wrapping_add(1)));
        }
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if self.take_pairing_url(event) { return; }
        log_window_hdr(event);
        self.track_visibility(event);
        // SAFETY: reading the event type.
        self.window_changed |= window_needs_a_frame(SDL_EventType(unsafe { event.r#type }));
        if let Some(source) = input_source::of(event, |id| self.pads.real_pad_type(id)) {
            if matches!(source, input_source::InputSource::Pad(_)) {
                if self.ui_gamepad_enabled() {
                    self.screen_awake.active(Instant::now());
                    self.launcher.input_source = source;
                }
            } else {
                self.launcher.input_source = source;
            }
        }
        // SAFETY: reading the event type.
        let kind = SDL_EventType(unsafe { event.r#type });
        self.note_gamepad_activity(event);
        self.note_render_device(kind);
        if kind == SDL_EVENT_SYSTEM_THEME_CHANGED {
            // The System theme follows at once: the next frame has the other look.
            self.launcher.system_light = sdl::system_light();
            self.window_changed = true;
        }
        if !cfg!(target_os = "ios") && (kind == SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED || another_display(kind)) {
            window_place::set_minimum_size(self.window);
        }
        if another_display(kind) {
            self.gui.set_refresh(display_of(self.window).refresh_hz);
            self.launcher.profiles.screen = screen_of(self.window);
        }
        if refreshes_hdr_display(kind) {
            if kind != SDL_EVENT_WINDOW_FOCUS_GAINED {
                sdl::forget_swapchain_answers();
            }
            self.refresh_hdr_display();
        }
        // SAFETY: SDL cursor calls on the main thread.
        match self.pointer.input(pointer_input(event)) {
            Some(true) => unsafe { SDL_ShowCursor(); },
            Some(false) => unsafe { SDL_HideCursor(); },
            None => {}
        }
        let scale = Scale::of(self.window);
        // SAFETY: union members read by event type.
        unsafe {
            match SDL_EventType(event.r#type) {
                SDL_EVENT_QUIT => {
                    self.quit_requested = true;
                    self.running = false;
                }
                SDL_EVENT_WINDOW_CLOSE_REQUESTED => {
                    if self.can_hide_to_tray() {
                        self.hide_to_tray();
                    } else {
                        self.running = false;
                    }
                }
                SDL_EVENT_GAMEPAD_ADDED => {
                    if let Err(why) = self.pads.added(event.gdevice.which) {
                        self.launcher.notify(tr("Controller not connected"), why.message());
                    }
                }
                SDL_EVENT_GAMEPAD_REMOVED => {
                    self.stick_nav.remove_pad(event.gdevice.which.0);
                    self.trigger_nav.remove_pad(event.gdevice.which.0);
                    self.nav_repeat.remove_pad(event.gdevice.which.0);
                    self.pads.removed(event.gdevice.which);
                }
                SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_BUTTON_UP | SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                    if self.ui_gamepad_enabled()
                        && (self.launcher.screen != Screen::Controllers || !self.launcher.controller_test)
                    {
                        self.navigate(event);
                    }
                }
                // A stream hotkey being recorded takes every key, F11 and F12 too; an arrow or Enter
                // alone goes on to egui and moves in the dialog.
                SDL_EVENT_KEY_DOWN if self.launcher.recording_hotkey() && !hotkey_sdl::moves_in_hotkey_dialog(event.key.scancode, event.key.r#mod) => {
                    if let Some(command) = self.launcher.hotkey_input(hotkey_sdl::hotkey_input(event.key.scancode, event.key.r#mod, event.key.repeat)) {
                        self.command(command);
                    }
                }
                SDL_EVENT_AUDIO_DEVICE_ADDED | SDL_EVENT_AUDIO_DEVICE_REMOVED => {
                    stream::invalidate_audio_device_cache();
                }
                SDL_EVENT_KEY_DOWN if !event.key.repeat && shortcuts_runtime::key_action(Scope::Launcher, event.key.scancode, event.key.r#mod) == Some(Action::Screenshot) => {
                    self.screenshot_requested = true;
                }
                SDL_EVENT_KEY_DOWN if shortcuts_runtime::key_action(Scope::Launcher, event.key.scancode, event.key.r#mod) == Some(Action::Fullscreen) => {
                    let fullscreen = SDL_GetWindowFlags(self.window) & SDL_WINDOW_FULLSCREEN != 0;
                    SDL_SetWindowFullscreenMode(self.window, std::ptr::null());
                    SDL_SetWindowFullscreen(self.window, !fullscreen);
                }
                _ => {
                    self.gui.handle(event, scale);
                }
            }
        }
    }

    pub(crate) fn launcher_frame(&mut self) {
        let mut state_changed = false;
        // Ending attempts that their workers let go of since the last frame (a stuck one stays):
        // the settings below must see what is still in use, not what ended moments ago.
        self.attempts.reap();
        for ended in self.attempts.drain_teardowns() {
            self.push_teardown(ended);
        }
        // A controller paused while it was forwarded over USB comes back after the stream.
        if self.pads.arbitration_due() {
            state_changed = true;
            for why in self.pads.arbitrate(None, false) {
                self.launcher.notify(tr("Controller not connected"), why.message());
            }
        }
        // Scan and drain physical SC26 HID pads only when controllers are enabled so Lizard Mode
        // stays untouched while Controllers is Off.
        let mut sc26_event = false;
        if self.launcher.settings.controllers {
            let _ = self.pads.poll_sc26(None, false);
            if let Some(notice) = self.pads.take_sc26_permission_notice() {
                state_changed = true;
                self.launcher.toast(notice);
            }
            let sc26_events = self.pads.take_sc26_events();
            sc26_event = !sc26_events.is_empty();
            self.handle_sc26_launcher_events(&sc26_events);
        }
        // What Nightjar left shared in usbipd-win when it stopped: asked about once at start.
        #[cfg(windows)]
        {
            use nightjar_desktop_media::usb_windows;
            if let Some(count) = usb_windows::take_start_notice() {
                state_changed = true;
                self.launcher.ask_after(Dialog::ConfirmUsbGiveBack { count });
            }
            match usb_windows::take_given_back() {
                Some(Ok(count)) if count > 0 => {
                    state_changed = true;
                    self.launcher.toast(trf("USB devices given back to Windows: {}", &[&count]));
                }
                Some(Err(why)) => {
                    state_changed = true;
                    self.launcher.notify(tr("USB devices"), why);
                }
                _ => {}
            }
        }
        #[cfg(target_os = "linux")]
        self.apply_renderer_choice();
        #[cfg(target_os = "linux")]
        self.leave_hdr_after_stream();
        #[cfg(windows)]
        self.apply_graphics_card();
        // Wait for input or a worker; animate the spinner while something runs.
        let busy = self.attempts.is_connecting() || self.waking.host().is_some() || self.network_launch.is_some() || self.network_test.is_some()
            || self.probe.is_some()
            || self.launcher.remote.running() || self.launcher.files.busy()
            || matches!(self.launcher.dialog, Dialog::Pairing { .. })
            || self.identity.is_some() || self.autostream.is_some()
            || self.launcher.pin.as_ref().is_some_and(pin_ui::PinLock::busy);
        let frame = Duration::from_secs_f32(1.0 / display_of(self.window).refresh_hz.max(30.0));
        // SAFETY: a live window, read on the main thread.
        let seen = animations_seen(unsafe { SDL_GetWindowFlags(self.window) });
        let timeout = if busy || (seen && self.launcher.settings.controllers && self.pads.has_sc26()) {
            16
        } else {
            250
        };
        // A held direction wakes the loop for its next step.
        let timeout = self.nav_repeat.next(Instant::now()).map_or(timeout, |next| timeout.min(next.as_millis().min(250) as i32 + 1));
        // So does egui while it animates or settles a layout, at most once per refresh: without
        // this, a scroll, a hover fade or an opening list moved only when the next input came.
        // Not while nobody can see it: minimized, hidden, covered or in the background, the loop
        // keeps its own wake for workers and input.
        let timeout = if self.is_renderer_lost() { 0 } else if seen { self.gui.repaint_in(frame).map_or(timeout, |wait| timeout.min(ceil_ms(wait))) } else { timeout };
        let wake_before = LAUNCHER_WAKE_EVENTS.with(Cell::get);
        self.wait_launcher_events(timeout, seen);
        let sdl_event = LAUNCHER_WAKE_EVENTS.with(Cell::get) != wake_before;
        if !self.running {
            return;
        }
        // Before a stream this frame may start, which holds the screen itself.
        self.screen_awake.apply(Instant::now());
        // Before anything this frame launches or draws: SDL lost its device (`recover_renderer`).
        #[cfg(windows)]
        if self.is_renderer_lost() {
            state_changed = true;
            self.recover_renderer();
        }
        state_changed |= self.repeat_navigation();
        let had_dialog = !matches!(self.launcher.dialog, Dialog::None);
        #[cfg(target_os = "ios")]
        if let Some(scanned) = ios_bridge::take_qr_scan_result() {
            self.links.put(scanned);
            state_changed = true;
        }
        self.open_waiting_link();
        if !had_dialog && !matches!(self.launcher.dialog, Dialog::None) {
            state_changed = true;
        }
        #[cfg(feature = "demo-library")]
        self.demo_steps();
        let test_events: Vec<_> = self.network_test.as_ref().map(|test| test.events.try_iter().collect()).unwrap_or_default();
        if !test_events.is_empty() {
            state_changed = true;
        }
        let calibrate = self.network_test.as_ref().is_some_and(|test| test.calibrate);
        for event in test_events {
            match event {
                network_test::Event::Progress(stage) => self.launcher.dialog = Dialog::NetworkTest { stage, calibrate },
                network_test::Event::Done(result) => {
                    let host = self.network_test.take().unwrap().host;
                    match result {
                        // Its result replaces the running test's dialog, as Android's does.
                        Ok(network_test::Outcome::Connection(result)) => self.launcher.ask(Dialog::ConnectionTest { host, result }),
                        // A pace confirmed twice is a notice; one past some loss limits says why in a dialog.
                        Ok(network_test::Outcome::Pace(calibration, _)) if calibration.qualified => {
                            self.launcher.toast(trf("Saved {} Mbps frame pace", &[&calibration.pace_mbps]));
                            if let Some(host) = self.hosts.get_mut(host) { host.record.pace = Some(calibration); self.save_hosts(); }
                        }
                        Ok(network_test::Outcome::Pace(calibration, measurement)) => {
                            let text = trf("Saved {} Mbps frame pace ({}). Packet loss {}%, worst 100 ms loss {}%, missing frame tails {}%. The calibration applies while the network and endpoint link speeds match.",
                                &[&calibration.pace_mbps, &if calibration.qualified { tr("confirmed twice") } else { tr("best measured result; some loss limits exceeded") },
                                &format!("{:.2}", measurement.loss), &format!("{:.2}", measurement.worst_window_loss), &format!("{:.2}", measurement.tail_loss())]);
                            if let Some(host) = self.hosts.get_mut(host) { host.record.pace = Some(calibration); self.save_hosts(); }
                            self.launcher.notify(tr("PyroWave calibration"), text);
                        }
                        Err(error) => self.launcher.toast(trf("Network test failed: {}", &[&error])),
                    }
                }
            }
        }
        // Before a start's own read, which is the newer of the two when both are in.
        self.network_watch.pace(self.launcher.screen.network_pace());
        if let Some(network) = self.network_watch.latest() {
            if network != self.launcher.network {
                state_changed = true;
            }
            self.launcher.network = network;
        }
        // A start's decoder checks, run on a worker since the last frame.
        self.probe_step();
        if let Some(receiver) = &self.network_query
            && let Ok(network) = receiver.try_recv() {
                state_changed = true;
                self.launcher.network = network;
                self.network_query = None;
                if let Some((host, app, resume, kind)) = self.network_launch.take() { self.launch_ready(host, app, resume, kind); }
            }
        if let Some((export, receiver)) = &self.shortcut_file
            && let Ok(result) = receiver.try_recv() {
                state_changed = true;
                let export = *export;
                self.shortcut_file = None;
                match result {
                    Ok(Some(path)) if export => {
                        match std::fs::write(&path, self.launcher.shortcuts.encode()) {
                            Ok(()) => self.launcher.toast(tr("Shortcuts exported")),
                            Err(e) => self.launcher.message(tr("Could not export shortcuts"), e.to_string()),
                        }
                    }
                    Ok(Some(path)) => match shortcuts::read(&path) {
                        Ok(entries) => self.launcher.dialog = Dialog::ImportShortcuts(entries),
                        Err(e) => self.launcher.message(tr("Could not import shortcuts"), e),
                    },
                    Ok(None) => {}
                    Err(e) => self.launcher.message(tr("File dialog unavailable"), e),
                }
            }
        if let Some(result) = self.latency_csv_file.as_ref().and_then(|receiver| receiver.try_recv().ok()) {
            state_changed = true;
            self.latency_csv_file = None;
            let kept = self.store.dir().join("statistics").join(stream::LATENCY_CSV);
            match result.map(|chosen| chosen.map(|path| std::fs::copy(&kept, &path))) {
                Ok(None) => {}
                Ok(Some(Ok(_))) => self.launcher.toast(tr("Latency CSV saved.")),
                Ok(Some(Err(e))) => {
                    eprintln!("nightjar: latency CSV: {e}");
                    self.launcher.toast(tr("Could not save the latency CSV."));
                }
                Err(e) => self.launcher.message(tr("File dialog unavailable"), e),
            }
        }
        if let Some(offers) = self.power_probe.as_ref().and_then(|receiver| receiver.try_recv().ok()) {
            state_changed = true;
            self.launcher.power = offers;
            self.power_probe = None;
        }
        if let Some((offer, result)) = self.power_request.as_ref().and_then(|(offer, receiver)| receiver.try_recv().ok().map(|r| (*offer, r))) {
            state_changed = true;
            self.power_request = None;
            if let Err(why) = result {
                eprintln!("nightjar: {:?} failed: {why}", offer.action);
                self.launcher.notify(tr(offer.action.failed()), why);
            }
        }
        if let Some(result) = self.folder_pick.as_ref().and_then(|(_, receiver)| receiver.try_recv().ok())
            && let Some((pick, _)) = self.folder_pick.take()
                && let Some((title, body)) = finish_folder_pick(&mut self.launcher.folders, pick, result) {
                    state_changed = true;
                    self.launcher.message(title, body);
                }
        if let Some(receiver) = &self.identity
            && let Ok(result) = receiver.try_recv() {
                state_changed = true;
                self.identity = None;
                match result {
                    Ok(identity) => {
                        let saved = nightjar_core::hosts::IdentityFile {
                            unique_id: identity.unique_id().to_owned(),
                            certificate_pem: identity.certificate_pem().to_owned(),
                            private_key_pem: identity.private_key_pem().to_owned(),
                        };
                        if let Err(e) = self.identity_store.save_identity(&saved) {
                            eprintln!("nightjar: saving the pairing key failed: {e}");
                            self.launcher.notify(
                                crate::strings::tr("Could not save this choice"),
                                crate::strings::trf(
                                    "The pairing key could not be saved, so the PCs paired with this device have to be paired again after a restart: {}",
                                    &[&e],
                                ),
                            );
                        }
                        self.hosts.set_identity(Arc::new(identity));
                        self.launcher.identity_ready = true;
                        self.hosts.poll(true, None);
                    }
                    Err(e) => self.launcher.notify(tr("No pairing key"), e),
                }
            }
        // While the window is minimized or hidden only the PC being woken and those just quit or
        // left are polled: the others are asked again, all at once, when it is back.
        if !self.attempts.is_connecting() {
            // SAFETY: a live window, read on the main thread.
            let shown = window_shown(unsafe { SDL_GetWindowFlags(self.window) });
            state_changed |= self.hosts.poll_tracked(shown, self.waking.host());
        }
        let (events, changed, drained_any) = self.hosts.drain_tracked(&self.gui.ctx);
        if changed || drained_any || !events.is_empty() {
            state_changed = true;
        }
        if changed {
            self.save_hosts();
        }
        let had_pending_end = self.pending_end.is_some();
        self.show_pending_end();
        if had_pending_end && self.pending_end.is_none() {
            state_changed = true;
        }
        self.save_host_caches();
        for event in events {
            match event {
                HostEvent::Invited { result, id } => {
                    if matches!(self.launcher.dialog, Dialog::Inviting { .. }) {
                        self.launcher.dialog = Dialog::None;
                    }
                    match (result, id) {
                        (Ok(redeemed), Some(id)) => {
                            self.save_hosts();
                            // A punched invite swaps the invite tunnel for the device's own tunnel;
                            // wait for `apply_invite`'s poll to bring it online so `follow_native`
                            // / `follow_classic` loads apps instead of failing into `Apps::Failed`.
                            if redeemed.path != nightjar_core::internet::InternetPath::Punched {
                                self.hosts.load_apps(id);
                            }
                            self.launcher.open(Screen::Apps(id));
                            self.launcher.notify(
                                tr("Invite accepted"),
                                trf("{} is on your list now. Join a game someone plays there; they let you in.", &[&redeemed.name]),
                            );
                        }
                        (Ok(_), None) => {}
                        (Err(error), _) => self.launcher.notify(
                            tr("Could not join over the internet"),
                            crate::hosts::invite_error(&error),
                        ),
                    }
                }
                HostEvent::Paired { id, result, .. } => {
                    let id = self.hosts.canonical_id(id);
                    if let Dialog::Pairing { host, .. } = &mut self.launcher.dialog
                        && self.hosts.canonical_id(*host) == id
                    {
                        *host = id;
                    }
                    // The first pairing on this install: Home says what Auto set up for this PC.
                    if result.is_ok() && self.launcher.offer_setup_card(id, self.hosts.paired_with(id))
                        && let Err(e) = self.store.save_settings(&self.launcher.settings) {
                            eprintln!("nightjar: saving settings failed: {e}");
                        }
                    if self.launcher.pairing_finished(id, result.map(|_| ())) {
                        self.save_hosts();
                        self.hosts.load_apps(id);
                        self.launcher.open(Screen::Apps(id));
                    }
                }
                HostEvent::Quit { id, result } => match result {
                    Err(e) if self.quitting_on_leave.as_ref().is_some_and(|(host, _)| *host == id) => {
                        let (_, name) = self.quitting_on_leave.take().expect("checked above");
                        // The game is still running on the PC, which its card shows; a toast, not a modal.
                        self.launcher.toast(crate::hosts::quit_failure(&e, &name));
                    }
                    Ok(()) => {
                        if self.quitting_on_leave.as_ref().is_some_and(|(host, _)| *host == id) { self.quitting_on_leave = None; }
                        if self.pending_launch.is_some_and(|(host, _)| host == id) {
                            let (_, app) = self.pending_launch.take().expect("checked above");
                            self.launch(id, app, false, LaunchKind::Stream, LaunchFrom::Replace);
                        }
                    }
                    Err(e) => {
                        if self.pending_launch.is_some_and(|(host, _)| host == id) {
                            self.pending_launch = None;
                        }
                        let name = self.hosts.get(id).map_or_else(|| tr("the running app").to_owned(), |h| crate::ui::running_name(&h.ui_view()));
                        self.launcher.toast(crate::hosts::quit_failure(&e, &name));
                    }
                },
                // A packet that could not be sent at all (no network, no route) ends the wait.
                // Only the running wake ends: a send of a cancelled one may fail after a new one began.
                HostEvent::Wake { id, run, result: Err(e) } => {
                    if self.waking.failed(id, run) {
                        self.away_wake.clear();
                        self.launcher.toast(trf("Could not wake the PC: {}", &[&e]));
                    }
                }
                HostEvent::WakeProgress { id, run, status } => {
                    if self.away_wake.active && self.waking.current().is_some_and(|w| w.host == id && w.run == run) {
                        self.away_wake.status = status;
                    }
                }
                HostEvent::WakeRelayDone { id, run, name, outcome, relays } => {
                    let mut ctx = super::WakeContext {
                        hosts: &mut self.hosts,
                        waking: &mut self.waking,
                        away: &mut self.away_wake,
                        launcher: &mut self.launcher,
                    };
                    super::on_wake_relay_done_at(&mut ctx, id, run, &name, outcome, &relays, Instant::now());
                }
                HostEvent::Sleep { id, ask, name, confirmed, result } => self.launcher.sleep_answered(id, ask, &name, confirmed, result.map(|s| s.into_ui(&mut self.pending_power_handed, ask))),
                HostEvent::PcPower { id, ask, name, action, confirmed, result } => self.launcher.pc_power_answered(id, ask, &name, action, confirmed, result.map(|s| s.into_ui(&mut self.pending_power_handed, ask))),
                HostEvent::HostUpdate { id, name, result } => self.launcher.update_answered(id, &name, result.map(hosts::UpdateStep::into_ui)),
                HostEvent::PairingAnswer { id, request, name, denied, result } => self.launcher.pairing_answered(id, &request, &name, denied, result),
                HostEvent::Unpaired { id, result } => {
                    if crate::hosts::now_unpaired(&result) {
                        self.forget_library(id);
                    }
                    if let Err(e) = result {
                        self.launcher.notify(tr("Could not unpair"), e);
                    }
                }
                HostEvent::Session { action, result: Err(e), .. } => {
                    let title = match action {
                        ActionId::CloseGame => tr("Could not quit the game"),
                        ActionId::End => tr("Could not end the session"),
                        _ => tr("The session action failed"),
                    };
                    self.launcher.notify(title, e);
                }
                // Nothing changed on the PC: the game keeps running and the prompt says why not. No
                // stream follows to use the PIN's grant.
                HostEvent::ContinueHere { result: Err(e), .. } => {
                    self.forget_pin_grant();
                    self.launcher.notify(tr("Could not continue here"), e);
                }
                HostEvent::ContinueHere { id, app, result: Ok(()) } => self.launch(id, app, true, LaunchKind::Stream, LaunchFrom::Launcher),
                HostEvent::SelectRead { id, app, resume, too, read } => self.handle_select_read(id, app, resume, too, read),
                HostEvent::StreamMoved { id, app, device: Some(device) } if self.streaming.is_none() && !self.attempts.is_connecting() => {
                    eprintln!("nightjar: the stream moved to {device}");
                    self.show_moved(id, app, device);
                }
                HostEvent::MoveWatched { id, app, token, read } => self.handle_move_watched(id, app, token, read),
                HostEvent::HubSync { id, engine, .. } => {
                    if let Some(conflict) = engine.conflict
                        && matches!(self.launcher.dialog, Dialog::None)
                    {
                        self.launcher.dialog = Dialog::HubConflict { host: id, conflict: Box::new(conflict) };
                    }
                }
                HostEvent::Action { result: Err(e), .. } => self.launcher.notify(tr("The PC action failed"), e),
                _ => {}
            }
        }
        // A launch without a network query in flight is waiting for its app list (see
        // `launch_ready`); it goes on once the list is no longer loading.
        if self.network_query.is_none()
            && let Some((host, app, resume, kind)) = self.network_launch
                && !matches!(self.hosts.get(host).map(|h| &h.apps), Some(Apps::Loading)) {
                    self.network_launch = None;
                    self.launch_ready(host, app, resume, kind);
                }
        self.wake_step();
        let had_replace = self.pending_replace.is_some();
        self.replace_step();
        if had_replace && self.pending_replace.is_none() {
            state_changed = true;
        }
        self.autostream_step();
        self.cli_step();
        let had_second_screen = self.second_screen.is_some();
        self.second_screen_step();
        if had_second_screen != self.second_screen.is_some() {
            state_changed = true;
        }
        // A cancelled start's worker may still be inside a call that cannot be stopped; it ends on
        // its own, and a stream it makes late is stopped there.
        self.attempts.reap();
        for ended in self.attempts.drain_teardowns() {
            self.push_teardown(ended);
        }
        // The worker's answer comes first: one that arrives just as its deadline passes is a
        // result, not silence (a start that keeps reporting stages moves its deadline, `poll`).
        let mut answered = false;
        if let Some(c) = self.attempts.current_mut() {
            match c.poll() {
                Ok(Some((session, facts))) => {
                    answered = true;
                    let connecting = self.attempts.take().expect("connecting");
                    for ended in connecting.take_teardowns() {
                        self.push_teardown(ended);
                    }
                    if decodes_on_device(connecting.plan()) && !connecting.plan().device.holds(self.renderer_device()) {
                        // SDL made its Direct3D 11 device again while connecting (a driver reset):
                        // the decoder's pictures are on the old device, which nothing draws.
                        let why = connecting.plan().device.removed_reason().map_or(String::new(), |why| format!(" (the old one was removed: {why})"));
                        eprintln!("nightjar: the renderer's Direct3D 11 device changed while connecting{why}; the stream ends");
                        self.push_teardown(stream::reap_session(session));
                        self.launcher.notify(tr("The stream could not start"), tr("The graphics driver was reset, which ended the stream. Connect again."));
                    } else {
                        self.begin_stream(connecting, session, facts);
                        return;
                    }
                }
                Ok(None) => {}
                Err(failed) => {
                    answered = true;
                    // A recovery that gave up may have set a session aside to stop: keep its
                    // teardown before the attempt goes.
                    for ended in self.attempts.drain_teardowns() {
                        self.push_teardown(ended);
                    }
                    let gone = self.attempts.take();
                    match failed {
                        ConnectFailed::Message(e) => match gone {
                            Some(c) => {
                                let plan = c.plan();
                                let launch = (plan.host_id, plan.app.id, plan.resume, LaunchKind::of_plan(plan.join, plan.small_stream_input_only, plan.mic_only));
                                let mode = stream::stream_mode(&c.settings, plan.display);
                                self.start_failed(launch, Some(c.app_name.clone()), Some(mode), e);
                            }
                            None => self.launcher.message(tr("The stream could not start"), e),
                        },
                        ConnectFailed::ConfirmReplace(plan) => {
                            if !self.open_play_game_running() {
                                self.ask_replace(plan);
                            }
                        }
                        ConnectFailed::Moved { host, app, device } => self.show_moved(host, app, device),
                        ConnectFailed::PackedRefused(plan) => self.restart_without_full_chroma(&plan),
                    }
                }
            }
        }
        if !answered && self.attempts.overdue(Instant::now()) {
            state_changed = true;
            // The worker stopped answering (a decoder made or a device created while the driver
            // resets): the screen ends the attempt and says so instead of waiting for ever.
            let connecting = self.attempts.take().expect("an overdue start");
            eprintln!("nightjar: the start did not answer within {} s; the attempt ends", stream::CONNECT_TIMEOUT.as_secs());
            let plan = connecting.plan();
            let launch = (plan.host_id, plan.app.id, plan.resume, LaunchKind::of_plan(plan.join, plan.small_stream_input_only, plan.mic_only));
            let mode = stream::stream_mode(&connecting.settings, plan.display);
            let name = connecting.app_name.clone();
            self.attempts.end(connecting);
            self.start_failed(launch, Some(name), Some(mode), stream::connect_timeout_text());
        }
        state_changed |= answered;

        // Outside the frame: egui can run it twice, and the answer comes only once.
        if let Some(part) = self.updates.step() {
            state_changed = true;
            self.save_for_next_run();
            if self.updates.hand_over(&part) {
                self.running = false;
            } else if let Some(pin) = self.launcher.pin.as_mut() {
                // Nightjar stays open after all, so it wasn't left.
                pin.returned();
            }
        }
        if let Some(toast) = self.updates.answer().and_then(update_check::Answer::toast) {
            state_changed = true;
            self.launcher.toast(toast);
        }
        let update_status = self.updates.ui_status();
        if self.launcher.update_status != update_status {
            self.launcher.update_status = update_status;
            state_changed = true;
        }
        self.latency_bench_frame();

        // Skip egui layout/tessellation/present while minimized/hidden or when the wait woke
        // solely from its polling timeout with no SDL, SC26, host, or worker state change and
        // no due repaint (background `pads.poll_sc26` and `hosts.drain` already ran above).
        // Visible unfocused windows still paint on real updates while suppressing continuous
        // animation ticks (`animations_seen`).
        // SAFETY: a live window, read on the main thread.
        let flags_now = unsafe { SDL_GetWindowFlags(self.window) };
        let shown_now = window_shown(flags_now);
        let animations_seen_now = animations_seen(flags_now);
        let controller_test =
            self.launcher.screen == Screen::Controllers && self.launcher.controller_test;
        let busy_or_animating = busy
            || self.screenshot_requested
            || self.latency_bench.timing()
            || cfg!(feature = "demo-library");
        let gui_input_pending = self.gui.input_pending();
        if !shown_now {
            if sdl_event || sc26_event || state_changed || busy_or_animating || gui_input_pending {
                self.window_changed = true;
            }
            return;
        }
        let repaint_due = animations_seen_now
            && self.gui.repaint_in(frame).is_some_and(|wait| wait.is_zero());
        if !should_run_launcher_ui(LauncherUiGate {
            shown: shown_now,
            animations_seen: animations_seen_now,
            has_drawn_once: LAUNCHER_DRAWN_ONCE.with(Cell::get),
            sdl_event,
            sc26_event,
            state_changed,
            window_changed: self.window_changed,
            busy_or_animating,
            repaint_due,
            controller_test,
            gui_input_pending,
        }) {
            return;
        }
        LAUNCHER_DRAWN_ONCE.with(|drawn| drawn.set(true));

        let launch_notice = match (&self.steamos_vrr_overlay_note, &self.dock_vrr_note) {
            (Some(a), Some(b)) => Some(format!("{a}\n{b}")),
            (Some(a), None) => Some(a.clone()),
            (None, Some(b)) => Some(b.clone()),
            (None, None) => None,
        };
        let connecting = self.attempts.current().map(|c| ConnectingView {
            app: c.app_name.clone(),
            host: c.host_name.clone(),
            stage: c.stage.clone(),
            host_id: c.host_id,
            app_id: c.plan().app.id,
            notice: launch_notice.clone(),
        }).or_else(|| self.probe.as_ref().map(|probe| {
            let (host, app, ..) = probe.launch();
            let pc = self.hosts.get(host);
            ConnectingView {
                app: pc.and_then(|h| app_name_of(h, app)).unwrap_or_else(|| probe.app_name().to_owned()),
                host: pc.map_or(String::new(), |h| h.display_name().to_owned()),
                stage: probe.stage().into(),
                host_id: host,
                app_id: app,
                notice: launch_notice.clone(),
            }
        })).or_else(|| self.network_launch.map(|(host, app, ..)| {
            let pc = self.hosts.get(host);
            ConnectingView {
                app: pc.and_then(|h| app_name_of(h, app)).unwrap_or_else(|| tr("Starting stream").into()),
                host: pc.map_or(String::new(), |h| h.display_name().to_owned()),
                // What the player waits for; the network read behind it is the log's business.
                stage: strings::en("Connecting").into(),
                host_id: host,
                app_id: app,
                notice: launch_notice,
            }
        }));
        let waking = self.waking.host().and_then(|id| self.hosts.get(id)).map(|h| ui::WakingView {
            host: h.display_name().to_owned(),
            status: if self.away_wake.active { self.away_wake.status.clone() } else { String::new() },
        });
        #[cfg(feature = "demo-library")]
        let demo_scrolling = self.demo_scrolling();
        if self.launcher.screen == Screen::Settings {
            if !self.hdr_probed_for_settings {
                self.refresh_hdr_display();
                self.hdr_probed_for_settings = true;
            }
        } else {
            self.hdr_probed_for_settings = false;
        }
        // Sync the HDR calibration swapchain BEFORE `gui.run` so any renderer recreation
        // (and its egui font-atlas rebuild) happens before building the frame's UI output,
        // never between `gui.run` and `paint_if_changed`.
        self.sync_hdr_calibration_swapchain();
        let was_calibrating = self.launcher.screen == Screen::HdrCalibration;
        let kms_cal_renderer = self.kms_hdr_cal_overlay_renderer();
        if was_calibrating {
            let hdr_active = kms_cal_renderer.is_some() || sdl::hdr_available(self.renderer);
            self.launcher.hdr_calibration_output_hdr = hdr_active;
            self.launcher.hdr_calibration_notice =
                ui::calibration_notice(hdr_active, kms::active());
        }
        let mut commands = Vec::new();
        let launcher = &mut self.launcher;
        let hosts_view = self.hosts.ui_view();
        let pads_view = self.pads.view();
        let updates = &mut self.updates;
        self.gui.set_readable(true);
        self.gui.set_over_video(false);
        if kms_cal_renderer.is_some() {
            self.gui.set_over_video(true);
        }
        // The stream menu's demo pages stand in for a stream.
        #[cfg(feature = "demo-library")]
        if launcher.demo_menu.is_some() {
            self.gui.set_over_video(true);
        }
        let ui_renderer = kms_cal_renderer.unwrap_or(self.renderer);
        ui::safe_area::set_mobile_context(
            &self.gui.ctx,
            startup::mobile_context(self.window, self.gui.ctx.zoom_factor()),
        );
        ui::feedback_hook::set_sounds_enabled(&self.gui.ctx, launcher.settings.ui_sounds);
        let output = self.gui.run(self.window, ui_renderer, |ui| {
            #[cfg(feature = "demo-library")]
            if demo_scrolling {
                ui.ctx().request_repaint();
            }
            updates.show(ui.ctx());
            commands = launcher.ui(
                ui,
                View {
                    hosts: &hosts_view,
                    pads: &pads_view,
                    connecting: connecting.clone(),
                    waking: waking.clone(),
                },
            );
        });
        let stream_active = self.streaming.is_some();
        let sounds_enabled = self.launcher.settings.ui_sounds;
        let feedback_batch = ui::feedback_hook::drain(&self.gui.ctx);
        let pad_rumble_ok = !self.launcher.settings.disable_rumble
            && matches!(self.launcher.input_source, crate::input_source::InputSource::Pad(_));
        self.ui_feedback.play_batch(
            &feedback_batch,
            stream_active,
            sounds_enabled,
            pad_rumble_ok,
        );
        if self.launcher.screen == Screen::Settings && !self.hdr_probed_for_settings {
            self.refresh_hdr_display();
            self.hdr_probed_for_settings = true;
        }
        if let Some(screen) = screen_of(self.window)
            && self.launcher.current_display_id != screen.id
        {
            self.launcher.current_display_id = screen.id.clone();
            self.launcher.current_display_name = screen.name.clone();
            self.launcher.profiles.screen = Some(screen);
        }
        let calibrating_after = self.launcher.screen == Screen::HdrCalibration;
        // Before the frame's commands, so a cover it asks for is sized for this window.
        self.hosts.covers_shown(&self.gui.ctx, &self.store);
        self.gui.platform(self.window, &output.platform_output);
        if self.title_bar != *theme::NIGHT {
            self.title_bar = *theme::NIGHT;
            crate::blend_title_bar(self.window, self.title_bar, *theme::ON_SURFACE);
        }
        if kms_cal_renderer.is_some() {
            // Direct Linux tty/KMS HDR10 calibration owns the CRTC planes: paint the HUD onto
            // the ARGB8888 overlay plane with the sRGB -> PQ (~150 nits) LUT and commit
            // atomically, skipping `SDL_RenderPresent` on the hidden OpenGL renderer.
            self.window_changed = false;
            self.present_kms_hdr_calibration(ui_renderer, output, calibrating_after);
        } else {
            let renderer = self.renderer;
            // On a PQ renderer the launcher draws its white at the compositor's SDR white,
            // except during HDR calibration where exact 1:1 absolute PQ nits must be preserved.
            #[cfg(target_os = "linux")]
            let rescaled = sdl::launcher_white(renderer, self.streaming.is_none() && !was_calibrating);
            #[cfg(not(target_os = "linux"))]
            let rescaled = false;
            // The latency benchmark's frames each reach the screen, paced by V-Sync, as Android's
            // Choreographer frames are.
            let must_draw = std::mem::take(&mut self.window_changed) || self.screenshot_requested || rescaled || self.latency_bench.timing() || was_calibrating;
            // A screenshot or capture reads the frame back, and so does live glass's timed chain: the
            // frame stays in the GPU renderer's back buffer.
            #[cfg(feature = "demo-library")]
            let read_back = self.screenshot_requested || self.demo_capture_pending() || self.gui.glass_timing();
            #[cfg(not(feature = "demo-library"))]
            let read_back = self.screenshot_requested || self.gui.glass_timing();
            sdl::read_back_frames(renderer, read_back);
            let pattern = was_calibrating.then(|| self.launcher.hdr_calibration.pattern());
            let painter = &mut self.hdr_cal_painter;
            // SAFETY: drawing on the live renderer.
            let drew = self.gui.paint_if_changed(renderer, output, must_draw, || {
                if let Some(pattern) = &pattern {
                    painter.paint(renderer, pattern);
                } else {
                    unsafe {
                        SDL_SetRenderDrawColor(renderer, 0x14, 0x16, 0x1F, 255);
                        SDL_RenderClear(renderer);
                    }
                }
            });
            let mut present_failed = false;
            if drew && !self.is_renderer_lost() {
                #[cfg(feature = "demo-library")]
                self.demo_drew();
                self.take_screenshot("launcher");
                // SAFETY: a live renderer.
                present_failed = !unsafe { SDL_RenderPresent(self.renderer) };
                if !present_failed {
                    self.latency_bench.presented(session_now_ns());
                    self.launcher.latency_bench = self.latency_bench.state();
                }
                static FIRST_FRAME_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
                if let Some(line) = first_frame_line(&FIRST_FRAME_SAID, LAUNCH.get().map(|at| at.elapsed())) {
                    eprintln!("{line}");
                }
            }
            // Recover a lost Windows D3D11 device before a command launches on it.
            self.recover_after_launcher_present(present_failed);
        }
        for command in commands {
            self.command(command);
        }
        // Apply post-frame HDR calibration screen transitions AFTER `paint_if_changed`/present so
        // recreating the swapchain never wipes egui's font atlas mid-frame.
        let now_calibrating = self.launcher.screen == Screen::HdrCalibration;
        if !now_calibrating {
            self.hdr_cal_painter.release();
        }
        let swapchain_switched = self.sync_hdr_calibration_swapchain();
        if now_calibrating {
            let hdr_active = self.kms_hdr_calibration_active() || sdl::hdr_available(self.renderer);
            self.launcher.hdr_calibration_output_hdr = hdr_active;
            self.launcher.hdr_calibration_notice =
                ui::calibration_notice(hdr_active, kms::active());
        }
        if swapchain_switched || was_calibrating != calibrating_after || was_calibrating != now_calibrating {
            self.window_changed = true;
            self.gui.ctx.request_repaint();
        }
    }
}

/// The key egui gets for a controller button's launcher action (`shortcuts::PAD`).
fn nav_key(action: Action) -> Option<egui::Key> {
    match action {
        Action::Select => Some(egui::Key::Enter),
        Action::Back => Some(egui::Key::Escape),
        Action::Options => Some(egui::Key::F2),
        _ => None,
    }
}

/// Opens the dialog choosing where the shared folder browser of `host` saves a download, or
/// what it uploads. One dialog at a time: with one open, the page says so.
pub(crate) fn start_folder_pick(
    slot: &mut Option<(FolderPick, sdl::FileChoice)>,
    folders: &mut folders_page::SharedFolders,
    host: u64,
    pick: impl FnOnce(folders_page::Place) -> FolderPick,
    choose: impl FnOnce() -> sdl::FileChoice,
) {
    // Only the browser's own page asks.
    let Some(at) = folders.state_for(host).map(|open| open.place.clone()) else { return };
    if slot.is_some() {
        folders.transfer_refused(host, tr("A file dialog is already open. Finish it first.").to_owned());
        return;
    }
    *slot = Some((pick(at), choose()));
}

/// Starts what a dialog of the shared folder browser chose; the message to show, if any.
pub(crate) fn finish_folder_pick(
    folders: &mut folders_page::SharedFolders,
    pick: FolderPick,
    result: Result<Option<PathBuf>, String>,
) -> Option<(String, String)> {
    let chosen = match result {
        Err(e) => return Some((tr("File dialog unavailable").to_owned(), e)),
        // Cancelled.
        Ok(None) => return None,
        Ok(Some(chosen)) => chosen,
    };
    let taken = match pick {
        FolderPick::Download { host, at, name, size } => folders.download(host, &at, &name, size, chosen),
        FolderPick::Upload { host, at } => folders.upload(host, &at, chosen),
    };
    (!taken).then(|| {
        (
            tr("Transfer not started").to_owned(),
            tr("The shared folders were closed while the file dialog was open. Open them again to transfer the file.").to_owned(),
        )
    })
}

#[cfg(test)]
mod idle_gate_tests {
    use super::{LauncherUiGate, should_run_launcher_ui};

    const IDLE_FOCUSED: LauncherUiGate = LauncherUiGate {
        shown: true,
        animations_seen: true,
        has_drawn_once: true,
        sdl_event: false,
        sc26_event: false,
        state_changed: false,
        window_changed: false,
        busy_or_animating: false,
        repaint_due: false,
        controller_test: false,
        gui_input_pending: false,
    };

    const IDLE_UNFOCUSED: LauncherUiGate = LauncherUiGate {
        animations_seen: false,
        ..IDLE_FOCUSED
    };

    #[test]
    fn launcher_ui_gate_skips_minimized_and_idle_timeout_frames() {
        // Minimized or hidden windows skip UI work even when events or animations are active.
        assert!(!should_run_launcher_ui(LauncherUiGate {
            shown: false,
            animations_seen: false,
            has_drawn_once: false,
            sdl_event: true,
            sc26_event: true,
            state_changed: true,
            window_changed: true,
            busy_or_animating: true,
            repaint_due: true,
            controller_test: true,
            gui_input_pending: true,
        }));

        // Pure polling-timeout wakeup with no state change or due repaint skips launcher_frame().
        assert!(!should_run_launcher_ui(IDLE_FOCUSED));
        assert!(!should_run_launcher_ui(IDLE_UNFOCUSED));

        // First visible frame draws immediately (focused or unfocused).
        assert!(should_run_launcher_ui(LauncherUiGate { has_drawn_once: false, ..IDLE_FOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { has_drawn_once: false, ..IDLE_UNFOCUSED }));

        // Focused visible window wakes on both real updates and continuous animations.
        assert!(should_run_launcher_ui(LauncherUiGate { sdl_event: true, ..IDLE_FOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { sc26_event: true, ..IDLE_FOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { state_changed: true, ..IDLE_FOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { window_changed: true, ..IDLE_FOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { gui_input_pending: true, ..IDLE_FOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { busy_or_animating: true, ..IDLE_FOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { repaint_due: true, ..IDLE_FOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { controller_test: true, ..IDLE_FOCUSED }));
    }

    #[test]
    fn launcher_ui_gate_paints_unfocused_visible_window_on_real_updates_only() {
        // Visible unfocused windows MUST still paint on real updates (never freeze!).
        assert!(should_run_launcher_ui(LauncherUiGate { has_drawn_once: false, ..IDLE_UNFOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { sdl_event: true, ..IDLE_UNFOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { sc26_event: true, ..IDLE_UNFOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { state_changed: true, ..IDLE_UNFOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { window_changed: true, ..IDLE_UNFOCUSED }));
        assert!(should_run_launcher_ui(LauncherUiGate { gui_input_pending: true, ..IDLE_UNFOCUSED }));

        // Continuous animation ticks are suppressed when unfocused (`animations_seen == false`).
        assert!(!should_run_launcher_ui(LauncherUiGate { busy_or_animating: true, ..IDLE_UNFOCUSED }));
        assert!(!should_run_launcher_ui(LauncherUiGate { repaint_due: true, ..IDLE_UNFOCUSED }));
        assert!(!should_run_launcher_ui(LauncherUiGate { controller_test: true, ..IDLE_UNFOCUSED }));
    }
}

