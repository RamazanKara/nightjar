//! Launcher helper methods: gamepad navigation repeat, window mode/visibility tracking,
//! host cache saving, stream-move event handling, latency benchmark hooks and pointer/window predicates.

use super::super::*;

/// What a file dialog of the shared folder browser was opened for, with where the browser was
/// then.
pub(crate) enum FolderPick {
    /// The folder to save the PC's file `name` in.
    Download {
        host: u64,
        at: folders_page::Place,
        name: String,
        size: u64,
    },
    /// The file to upload.
    Upload { host: u64, at: folders_page::Place },
}

/// Per-gamepad signed left-stick deflection (`-1`, `0`, `+1`) for `[LEFTX, LEFTY]` UI navigation.
/// Tracking signed direction per `SDL_JoystickID` guarantees rapid opposite flips (`-30000` ->
/// `+30000`) emit immediately, independent pads never block one another, and unplugging a tilted
/// pad clears its entry cleanly (`remove_pad`).
#[derive(Default)]
pub(crate) struct StickNav {
    held: std::collections::HashMap<u32, [i8; 2]>,
}

impl StickNav {
    const ENGAGE: i32 = 24_000;
    const RELEASE: i32 = 12_000;

    /// Updates `slot` (`0` = X, `1` = Y) for `pad` and returns `(previous_sign, new_sign)`.
    pub(crate) fn update(&mut self, pad: u32, slot: usize, value: i16) -> (i8, i8) {
        let prev = self.held.get(&pad).map_or(0, |axes| axes[slot]);
        let v = i32::from(value);
        let next = if v > Self::ENGAGE {
            1
        } else if v < -Self::ENGAGE {
            -1
        } else if prev > 0 && v > Self::RELEASE {
            1
        } else if prev < 0 && v < -Self::RELEASE {
            -1
        } else {
            0
        };
        if next != prev {
            let entry = self.held.entry(pad).or_insert([0, 0]);
            entry[slot] = next;
            if *entry == [0, 0] {
                self.held.remove(&pad);
            }
        }
        (prev, next)
    }

    pub(crate) fn remove_pad(&mut self, pad: u32) {
        self.held.remove(&pad);
    }

    pub(crate) fn any_held(&self) -> bool {
        self.held.values().any(|&[x, y]| x != 0 || y != 0)
    }

    pub(crate) fn clear(&mut self) {
        self.held.clear();
    }
}

/// Per-gamepad LT/RT trigger press state (`[LT, RT]`) with hysteresis for launcher coarse-step
/// shortcuts in Settings (`numpad::KEY_TRIGGER_LEFT` / `KEY_TRIGGER_RIGHT`).
#[derive(Default)]
pub(crate) struct TriggerNav {
    held: std::collections::HashMap<u32, [bool; 2]>,
}

impl TriggerNav {
    const ENGAGE: i32 = 16_000;
    const RELEASE: i32 = 8_000;

    /// Updates trigger `slot` (`0` = LT, `1` = RT) for `pad`; returns `true` on a rising edge.
    pub(crate) fn update(&mut self, pad: u32, slot: usize, value: i16) -> bool {
        let prev = self.held.get(&pad).is_some_and(|t| t[slot]);
        let v = i32::from(value);
        let next = if prev {
            v > Self::RELEASE
        } else {
            v > Self::ENGAGE
        };
        if next != prev {
            let entry = self.held.entry(pad).or_insert([false, false]);
            entry[slot] = next;
            if *entry == [false, false] {
                self.held.remove(&pad);
            }
        }
        !prev && next
    }

    pub(crate) fn remove_pad(&mut self, pad: u32) {
        self.held.remove(&pad);
    }

    pub(crate) fn clear(&mut self) {
        self.held.clear();
    }
}

/// Whether a window currently holds SDL input focus (`SDL_WINDOW_INPUT_FOCUS`).
pub(crate) fn window_input_focused(flags: SDL_WindowFlags) -> bool {
    flags & SDL_WINDOW_INPUT_FOCUS != 0
}

/// Whether the launcher takes input again after a stream. SDL gives a window the input focus with a
/// keyboard: where there is none (a touch screen or a mouse alone on Wayland) no focus event ever
/// comes, and the launcher would ignore every tap and click.
pub(crate) fn launcher_focus_after_stream(flags: SDL_WindowFlags, has_keyboard: bool) -> bool {
    window_input_focused(flags) || !has_keyboard
}

/// The button of a press in the launcher, which hears of every one: a button without a meaning
/// there is as much the game's as A and B while a dropped stream reconnects.
pub(crate) fn launcher_button(
    launcher: &mut Launcher,
    press: &SDL_GamepadButtonEvent,
) -> SDL_GamepadButton {
    launcher.pad_pressed = true;
    SDL_GamepadButton(i32::from(press.button))
}

/// Whether the controllers are this window's: it holds the input focus, and no Steam overlay in
/// Game Mode has taken them, which leaves the focus alone (`nightjar#429`).
pub(crate) fn controllers_focused(flags: SDL_WindowFlags) -> bool {
    handheld::overlay::controllers_here(window_input_focused(flags))
}

/// Whether controller navigation of the desktop launcher UI is permitted for the given window
/// flags: requires UI gamepad navigation to be enabled AND the launcher window to be shown and
/// holding input focus so Steam Deck / Big Picture overlays (`...`, Steam button) or another
/// foreground window never double-receive gamepad or SC26 HID input (`nightjar#429`).
pub(crate) fn launcher_gamepad_input_allowed(
    cli_disabled: bool,
    setting_disabled: bool,
    flags: SDL_WindowFlags,
) -> bool {
    ui_gamepad_navigation_allowed(cli_disabled, setting_disabled)
        && controllers_focused(flags)
        && window_shown(flags)
}

/// Whether synthetic SC26 HID gamepad events should route into local in-stream Nightjar UI
/// (Control Center, Launch Curtain, built-in PC keyboard, Radial Quick Wheel). Requires actual
/// window focus and visibility so SteamOS / Big Picture overlays never pass SC26 presses into
/// Nightjar (`nightjar#429`).
pub(crate) const fn sc26_stream_local_routing_allowed(
    focused: bool,
    away: bool,
    local_ui_open: bool,
) -> bool {
    focused && !away && local_ui_open
}

/// Whether controller navigation of the desktop launcher UI is permitted.
///
/// In-stream controller passthrough is never affected by either `--disable-ui-gamepad` or the
/// `disable_ui_gamepad` setting.
pub(crate) const fn ui_gamepad_navigation_allowed(
    cli_disabled: bool,
    setting_disabled: bool,
) -> bool {
    !cli_disabled && !setting_disabled
}

/// The launcher's target window mode from the Window and Windowed launcher settings.
pub(crate) fn effective_launcher_window_mode(
    window_mode: WindowMode,
    windowed_launcher: bool,
) -> WindowMode {
    if windowed_launcher {
        WindowMode::Windowed
    } else {
        window_mode
    }
}

pub(crate) fn apply_screenshot_results(
    results: Vec<Result<std::path::PathBuf, String>>,
    toast: &mut impl FnMut(String),
) -> bool {
    if results.is_empty() {
        return false;
    }
    for result in results {
        match result {
            Ok(path) => {
                eprintln!("nightjar: screenshot {}", path.display());
                toast(trf(
                    "Saved to {}",
                    &[&nightjar_desktop_config::shown_path(&path)],
                ));
            }
            Err(error) => {
                eprintln!("nightjar: screenshot failed: {error}");
                toast(trf("Screenshot failed: {}", &[&error]));
            }
        }
    }
    true
}

impl App {
    /// Steps a held D-pad direction or stick again (nav_repeat.rs). A hold whose release went to
    /// the stream, or whose controller left, is checked against the controller and dropped.
    /// True when it stepped.
    pub(crate) fn repeat_navigation(&mut self) -> bool {
        if self.streaming.is_none() && !self.launcher_gamepad_allowed() {
            self.nav_repeat.clear();
            return false;
        }
        if self.streaming.is_some() && !self.controllers_focused() {
            self.nav_repeat.clear();
            return false;
        }
        if self.launcher.controllers_captured() {
            self.nav_repeat.clear();
            return false;
        }
        let keys = self.nav_repeat.due(Instant::now(), |pad, input| {
            let sc26_held = match input {
                nav_repeat::Input::Button(button) => {
                    self.pads.sc26_nav_held(pad, Some(button), None)
                }
                nav_repeat::Input::Axis(axis, positive) => {
                    self.pads.sc26_nav_held(pad, None, Some((axis, positive)))
                }
            };
            if let Some(held) = sc26_held {
                return held;
            }
            // SAFETY: SDL gamepad queries on the main thread; a null gamepad has left.
            unsafe {
                let gamepad = SDL_GetGamepadFromID(SDL_JoystickID(pad));
                if gamepad.is_null() {
                    return false;
                }
                match input {
                    nav_repeat::Input::Button(button) => {
                        SDL_GetGamepadButton(gamepad, SDL_GamepadButton(i32::from(button)))
                    }
                    nav_repeat::Input::Axis(axis, positive) => {
                        let value = i32::from(SDL_GetGamepadAxis(
                            gamepad,
                            SDL_GamepadAxis(i32::from(axis)),
                        ));
                        if positive {
                            value > 12000
                        } else {
                            value < -12000
                        }
                    }
                }
            }
        });
        for key in &keys {
            self.push_nav(*key);
        }
        !keys.is_empty()
    }

    /// A controller's navigation key for egui. In the launcher a press with nothing focused
    /// focuses the page's first item (`Launcher::controller_key`); the stream menu focuses Return
    /// to stream itself.
    pub(super) fn push_nav(&mut self, key: egui::Key) {
        if self.streaming.is_none() {
            self.gui.queue_launcher_nav(key);
            return;
        }
        let events = if self.gui.ctx.memory(|m| m.focused().is_none())
            && !egui::Popup::is_any_open(&self.gui.ctx)
            && matches!(
                key,
                egui::Key::ArrowUp
                    | egui::Key::ArrowDown
                    | egui::Key::ArrowLeft
                    | egui::Key::ArrowRight
            ) {
            gui::tap(egui::Key::Tab).to_vec()
        } else {
            gui::tap(key).to_vec()
        };
        for e in events {
            self.gui.push(e);
        }
    }

    /// Puts the launcher's window in the effective launcher mode: Windowed when Windowed launcher
    /// is on or Window is Windowed, otherwise fullscreen on the desktop's mode without a stream's
    /// exclusive mode. Under gamescope, straight to the display, and on the second screen the
    /// window stays as the start made it.
    pub(crate) fn apply_launcher_window_mode(&mut self) {
        let wanted = effective_launcher_window_mode(
            self.launcher.settings.window_mode,
            self.launcher.settings.windowed_launcher,
        );
        self.launcher_window_mode = wanted;
        if cfg!(any(target_os = "ios", target_os = "tvos"))
            || handheld::fills_screen()
            || second_screen::this_process()
        {
            return;
        }
        let windowed = wanted == WindowMode::Windowed;
        // SAFETY: window calls on the main thread.
        unsafe {
            let fullscreen = SDL_GetWindowFlags(self.window) & SDL_WINDOW_FULLSCREEN != 0;
            if windowed && fullscreen {
                SDL_SetWindowFullscreenMode(self.window, std::ptr::null());
                SDL_SetWindowFullscreen(self.window, false);
            } else if !windowed
                && (!fullscreen || !SDL_GetWindowFullscreenMode(self.window).is_null())
            {
                SDL_SetWindowFullscreenMode(self.window, std::ptr::null());
                SDL_SetWindowFullscreen(self.window, true);
            }
        }
        self.window_changed = true;
    }

    /// Cocoa / UIKit delivers a URL opened by Launch Services or Universal Links as an SDL drop event.
    /// Queue it for the same confirmation and certificate checks as a command-line link.
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    pub(crate) fn take_pairing_url(&mut self, event: &SDL_Event) -> bool {
        unsafe {
            if SDL_EventType(event.r#type) != SDL_EVENT_DROP_FILE || event.drop.data.is_null() {
                return false;
            }
            if let Ok(url) = std::ffi::CStr::from_ptr(event.drop.data).to_str()
                && cli::is_link(url)
            {
                if crate::apple_page_link::take_page_link(
                    url,
                    self.apple_page_link_blocked(),
                    &self.links,
                    &mut self.open_play,
                    &mut self.launcher.dialog,
                ) {
                    return true;
                }
                self.links.put(url.to_owned());
                return true;
            }
        }
        false
    }

    /// Saves updated native libraries and classic app lists drained from the host worker.
    pub(super) fn save_host_caches(&mut self) {
        for (unique_id, library) in self.hosts.take_library_saves() {
            if let Err(e) = self.store.save_library(&unique_id, &library) {
                eprintln!("nightjar: saving the library failed: {e}");
            }
        }
        for (unique_id, apps) in self.hosts.take_classic_saves() {
            match apps {
                Some(apps) => {
                    if let Err(e) = self.store.save_classic_apps(&unique_id, &apps) {
                        eprintln!("nightjar: saving the app list failed: {e}");
                    }
                }
                None => self.store.forget_classic_apps(&unique_id),
            }
        }
    }

    /// Handles the PC's answer to who currently plays a selected game.
    pub(super) fn handle_select_read(
        &mut self,
        id: u64,
        app: i32,
        resume: bool,
        too: bool,
        read: Option<nightjar_core::http::StreamMove>,
    ) {
        if self.streaming.is_some() || self.launch_pending() {
            eprintln!(
                "nightjar: another stream started while the PC said who plays; this start is dropped"
            );
            return;
        }
        let playing = read.as_ref().and_then(|read| {
            self.hosts
                .get(id)
                .and_then(|h| ui::playing_elsewhere(&h.ui_view(), app, read))
        });
        let press_failed = read.as_ref().is_some_and(|read| read.press_failed);
        let known = self.hosts.get(id).and_then(|h| match &h.apps {
            hosts::Apps::Loaded(apps) => apps.iter().find(|known| known.id == app),
            _ => None,
        });
        let playing_on = read.as_ref().and_then(|read| read.playing_on.as_ref());
        let target = ui::join_target(known, app, playing_on);
        let (asked, asked_resume) = ui::asked_start(known, app, resume, playing_on);
        match select_step(resume, too, playing, press_failed) {
            SelectStep::Ask(name, device) => {
                let join = self.hosts.offers_session_guests(id);
                self.launcher.ask_after(Dialog::ContinueHere {
                    host: id,
                    app: asked,
                    resume: asked_resume,
                    name,
                    device,
                    join,
                })
            }
            SelectStep::Join => self.launch(
                id,
                target,
                true,
                LaunchKind::JoinRunning,
                LaunchFrom::Launcher,
            ),
            SelectStep::Start => {
                self.launch(id, app, resume, LaunchKind::Stream, LaunchFrom::Launcher)
            }
        }
    }

    /// Handles a move-watch poll answer while the "Now playing on" dialog is open.
    pub(super) fn handle_move_watched(
        &mut self,
        id: u64,
        app: i32,
        token: u64,
        read: Result<nightjar_core::http::StreamMove, String>,
    ) {
        if self.move_watch.answered(token) {
            match read {
                // Still moved, as far as the PC says.
                Ok(read) if read.moved_to.is_some() => {}
                Ok(read) => {
                    self.move_watch.done();
                    if nightjar_policy::continue_here::came_back(false, read.owns_game) {
                        eprintln!("nightjar: the move failed; the game is this device's again");
                        self.launcher.game_came_back(id, app);
                    } else if read.press_failed {
                        eprintln!("nightjar: the move failed; the game stayed with another device");
                        self.launcher.move_failed(id, app);
                    }
                }
                Err(e) => eprintln!("nightjar: could not ask the PC whether the move failed: {e}"),
            }
            self.watch_moved_prompt();
        }
    }

    /// The latency benchmark's part of a launcher frame (`latency_bench`): leaving its page, or a
    /// start under way, stops it; on the page the device it reports is read once, the test
    /// advances, and while the timing test runs this frame is a sample.
    pub(super) fn latency_bench_frame(&mut self) {
        if self.launcher.screen != Screen::LatencyBenchmark || self.launch_pending() {
            if self.latency_bench.running() || self.latency_bench.device.is_some() {
                self.latency_bench.leave();
            }
            self.launcher.latency_bench = self.latency_bench.state();
            return;
        }
        if self.latency_bench.device.is_none() {
            self.latency_bench.device = Some(self.latency_device());
        }
        self.latency_bench.step(Instant::now());
        if self.latency_bench.timing() {
            let vblank = stream::phase::timing(
                self.renderer,
                display_of(self.window).refresh_hz,
                1,
                &mut Default::default(),
            )
            .map(|(latch_us, _)| latch_us.saturating_mul(1000));
            self.latency_bench.frame(vblank, session_now_ns());
        }
        self.launcher.latency_bench = self.latency_bench.state();
    }

    /// What the latency benchmark reports about this device: the display mode's refresh rate, the
    /// default output's audio format and the renderer's GPU.
    pub(crate) fn latency_device(&self) -> latency_bench_state::Device {
        let display = display_of(self.window);
        #[cfg(windows)]
        let gpu = gpu_adapters::renderer_gpu(self.renderer_device());
        #[cfg(not(windows))]
        let gpu = None;
        latency_bench_state::Device {
            panel_hz: display.refresh_reported.then_some(display.refresh_hz),
            audio: latency_bench::audio_format(),
            gpu,
        }
    }

    /// An input event's wait for the latency benchmark while its test runs.
    pub(crate) fn latency_input(&mut self, event: &SDL_Event) {
        if !self.latency_bench.timing() {
            return;
        }
        // SAFETY: SDL is up.
        self.latency_bench
            .input_event(event, unsafe { SDL_GetTicksNS() });
    }

    pub(super) fn drain_screenshot_results(&mut self) -> bool {
        self.drain_screenshot_results_with(sdl::take_screenshot_results)
    }

    pub(super) fn drain_screenshot_results_with(
        &mut self,
        mut poll: impl FnMut() -> Vec<Result<std::path::PathBuf, String>>,
    ) -> bool {
        apply_screenshot_results(poll(), &mut |toast| self.launcher.toast(toast))
    }

    /// Captures the just-drawn frame into an async PNG encode if a screenshot was requested.
    pub(super) fn capture_pending_screenshot(&mut self, label: &str) {
        if !std::mem::take(&mut self.screenshot_requested) {
            return;
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis());
        let path = self
            .screenshot_dir
            .join(format!("nightjar-{label}-{stamp}.png"));
        // Only the pixels are copied here; the PNG encodes on a background thread and wakes the
        // main loop via `self.waker` as soon as the result lands.
        let wake = self.waker.clone();
        if let Err(e) = sdl::screenshot_async_with_waker(self.renderer, path, move || wake()) {
            eprintln!("nightjar: screenshot failed: {e}");
            self.launcher.toast(trf("Screenshot failed: {}", &[&e]));
        }
    }
}

/// Whether `plan`'s decoder makes its pictures on the renderer's device (D3D11VA, PyroWave on the
/// GPU), so that a stream whose device changed while connecting cannot show them.
pub(super) fn decodes_on_device(plan: &LaunchPlan) -> bool {
    matches!(plan.hardware, Hardware::D3d11(_)) || plan.gpu_decoder.is_some()
}

/// A stick or trigger past this counts as controller use for the pointer; jitter below it does not.
const POINTER_AXIS_THRESHOLD: i16 = 12000;

/// What a launcher event is for the pointer (handheld::Pointer). Touch and pen arrive as mouse
/// events too, but a tap is not the trackpad, so they leave the pointer as it is. Triggers are
/// excluded from controller axes because Steam Deck / Steam Controller mouse layouts bind LT/RT
/// to clicks while still reporting analog trigger motion (`nightjar#418`).
pub(crate) fn pointer_input(event: &SDL_Event) -> handheld::Input {
    let synthetic = |which: SDL_MouseID| matches!(which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID);
    // SAFETY: union members read by event type.
    unsafe {
        match SDL_EventType(event.r#type) {
            SDL_EVENT_GAMEPAD_BUTTON_DOWN => handheld::Input::Controller,
            SDL_EVENT_GAMEPAD_AXIS_MOTION
                if !matches!(
                    SDL_GamepadAxis(i32::from(event.gaxis.axis)),
                    SDL_GAMEPAD_AXIS_LEFT_TRIGGER | SDL_GAMEPAD_AXIS_RIGHT_TRIGGER
                ) && event.gaxis.value.unsigned_abs() > POINTER_AXIS_THRESHOLD as u16 =>
            {
                handheld::Input::Controller
            }
            SDL_EVENT_MOUSE_MOTION if !synthetic(event.motion.which) => handheld::Input::Mouse,
            SDL_EVENT_MOUSE_BUTTON_DOWN if !synthetic(event.button.which) => handheld::Input::Mouse,
            SDL_EVENT_MOUSE_WHEEL if !synthetic(event.wheel.which) => handheld::Input::Mouse,
            _ => handheld::Input::Other,
        }
    }
}

/// Both the launcher and a running stream receive window visibility events, also those of Work's
/// windows, which say nothing of Nightjar's own (`window`).
pub(crate) fn track_visibility(launcher: &mut Launcher, event: &SDL_Event, window: SDL_WindowID) {
    // SAFETY: reading the event type.
    let kind = SDL_EventType(unsafe { event.r#type });
    let of_window = matches!(
        kind,
        SDL_EVENT_WINDOW_MINIMIZED
            | SDL_EVENT_WINDOW_HIDDEN
            | SDL_EVENT_WINDOW_RESTORED
            | SDL_EVENT_WINDOW_SHOWN
    );
    // SAFETY: the window member of these events.
    if of_window && unsafe { event.window.windowID } != window {
        return;
    }
    match kind {
        SDL_EVENT_WINDOW_MINIMIZED | SDL_EVENT_WINDOW_HIDDEN => {
            launcher.plugin_background(true);
            if let Some(pin) = &mut launcher.pin {
                pin.left();
            }
        }
        SDL_EVENT_WINDOW_RESTORED | SDL_EVENT_WINDOW_SHOWN => {
            launcher.plugin_background(false);
            if let Some(pin) = &mut launcher.pin {
                pin.returned();
            }
        }
        SDL_EVENT_WILL_ENTER_BACKGROUND | SDL_EVENT_DID_ENTER_BACKGROUND => {
            launcher.plugin_background(true);
        }
        SDL_EVENT_DID_ENTER_FOREGROUND => launcher.plugin_background(false),
        _ => {}
    }
}

/// Whether anyone can see the launcher animate: its window shown, not minimized or covered, and in
/// front. Otherwise no animation asks for frames.
pub(crate) fn animations_seen(flags: SDL_WindowFlags) -> bool {
    flags & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN | SDL_WINDOW_OCCLUDED) == 0
        && flags & SDL_WINDOW_INPUT_FOCUS != 0
}

/// Whether the window is on screen at all: not minimized or hidden.
pub(crate) fn window_shown(flags: SDL_WindowFlags) -> bool {
    flags & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN) == 0
}

/// Whether somebody can look at the stream's picture: its window on screen and not covered. Under
/// Wayland a minimized window only counts as covered. The one with the keys is seen in any case.
pub(crate) fn picture_seen(flags: SDL_WindowFlags) -> bool {
    window_shown(flags)
        && flags & (SDL_WINDOW_OCCLUDED | SDL_WINDOW_INPUT_FOCUS) != SDL_WINDOW_OCCLUDED
}

/// Builds a synthetic SDL mouse-motion event for SC26 trackpad launcher cursor movement
/// (`nightjar#418`).
pub(crate) fn synth_sc26_mouse_motion(x: f32, y: f32, xrel: f32, yrel: f32) -> SDL_Event {
    // SAFETY: an all-zero SDL_Event is a valid value of the C union.
    let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
    ev.motion = SDL_MouseMotionEvent {
        r#type: SDL_EVENT_MOUSE_MOTION,
        which: SDL_MouseID(0),
        x,
        y,
        xrel,
        yrel,
        ..Default::default()
    };
    ev
}

/// Builds a synthetic SDL mouse-button event for SC26 trackpad clicks in launcher menus
/// (`nightjar#418`).
pub(crate) fn synth_sc26_mouse_button(x: f32, y: f32, primary: bool, down: bool) -> SDL_Event {
    // SAFETY: an all-zero SDL_Event is a valid value of the C union.
    let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
    ev.button = SDL_MouseButtonEvent {
        r#type: if down {
            SDL_EVENT_MOUSE_BUTTON_DOWN
        } else {
            SDL_EVENT_MOUSE_BUTTON_UP
        },
        which: SDL_MouseID(0),
        button: if primary {
            SDL_BUTTON_LEFT as u8
        } else {
            SDL_BUTTON_RIGHT as u8
        },
        down,
        clicks: 1,
        x,
        y,
        ..Default::default()
    };
    ev
}

#[cfg(test)]
mod screenshot_tests {
    use super::*;

    #[test]
    fn apply_screenshot_results_emits_toasts_and_marks_changed() {
        let mut toasts = Vec::new();
        assert!(!apply_screenshot_results(Vec::new(), &mut |t| toasts.push(t)));
        assert!(toasts.is_empty());

        let changed = apply_screenshot_results(
            vec![
                Ok(std::path::PathBuf::from("/tmp/nightjar-shot.png")),
                Err("disk full".to_owned()),
            ],
            &mut |t| toasts.push(t),
        );
        assert!(changed);
        assert_eq!(toasts.len(), 2);
        assert!(toasts[0].contains("nightjar-shot.png"));
        assert!(toasts[1].contains("disk full"));
    }

    #[test]
    fn unfocused_or_hidden_window_suppresses_launcher_and_local_stream_gamepad_routing() {
        let focused_shown = SDL_WINDOW_INPUT_FOCUS;
        let unfocused_overlay = SDL_WindowFlags(0);
        let minimized = SDL_WINDOW_INPUT_FOCUS | SDL_WINDOW_MINIMIZED;
        let hidden = SDL_WINDOW_INPUT_FOCUS | SDL_WINDOW_HIDDEN;

        assert!(launcher_gamepad_input_allowed(false, false, focused_shown));
        assert!(!launcher_gamepad_input_allowed(
            false,
            false,
            unfocused_overlay
        ));
        assert!(!launcher_gamepad_input_allowed(false, false, minimized));
        assert!(!launcher_gamepad_input_allowed(false, false, hidden));
        assert!(!launcher_gamepad_input_allowed(true, false, focused_shown));
        assert!(!launcher_gamepad_input_allowed(false, true, focused_shown));

        // Steam's sidebar in Game Mode leaves the window its focus and takes the controllers.
        handheld::overlay::set_for_test(true);
        assert!(window_input_focused(focused_shown) && !controllers_focused(focused_shown));
        assert!(!launcher_gamepad_input_allowed(false, false, focused_shown));
        handheld::overlay::set_for_test(false);
        assert!(launcher_gamepad_input_allowed(false, false, focused_shown));

        assert!(sc26_stream_local_routing_allowed(true, false, true));
        assert!(!sc26_stream_local_routing_allowed(false, false, true));
        assert!(!sc26_stream_local_routing_allowed(true, true, true));
        assert!(!sc26_stream_local_routing_allowed(true, false, false));
    }
}
