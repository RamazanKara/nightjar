//! The launcher: its events, controller navigation and frame, the latency bench's frame, and the file
//! dialogs of the shared folder browser.

use std::cell::Cell;

use super::*;
use nightjar_desktop_media::shortcuts_runtime::ButtonSdlExt;

#[cfg(target_os = "macos")]
use nightjar_desktop_media::steam_controller_2026::input_monitoring;

#[cfg(target_os = "macos")]
pub(super) fn show_input_monitoring_help(
    launcher: &mut Launcher,
    action: input_monitoring::Action,
) {
    use input_monitoring::Action;
    let help = match action {
        Action::Request => ui::InputMonitoringHelp::Request,
        Action::Settings => ui::InputMonitoringHelp::Settings,
        Action::Granted => ui::InputMonitoringHelp::Granted,
    };
    launcher.ask(Dialog::InputMonitoring { help });
}

#[cfg(target_os = "macos")]
fn offer_input_monitoring_help(
    launcher: &mut Launcher,
    take_action: impl FnOnce() -> Option<input_monitoring::Action>,
) -> bool {
    if !launcher.settings.controllers || launcher.settings.input_monitoring_help_hidden {
        return false;
    }
    // Granted is a status page only when the user opens help from Settings.
    use input_monitoring::Action;
    let Some(action @ (Action::Request | Action::Settings)) = take_action() else {
        return false;
    };
    show_input_monitoring_help(launcher, action);
    true
}

mod helpers;
pub(crate) use helpers::{
    FolderPick, StickNav, TriggerNav, animations_seen, controllers_focused,
    effective_launcher_window_mode, launcher_focus_after_stream, launcher_gamepad_input_allowed,
    picture_seen, pointer_input, sc26_stream_local_routing_allowed, track_visibility,
    ui_gamepad_navigation_allowed, window_shown,
};
use helpers::{
    decodes_on_device, launcher_button, synth_sc26_mouse_button, synth_sc26_mouse_motion,
};

/// Dispatch focus before launcher shortcuts and the normal egui fallback. The wheel turns the window
/// under the pointer, focused or not, as every desktop does.
fn dispatch_launcher_focus(gui: &mut gui::Gui, event: &SDL_Event) -> bool {
    // SAFETY: the type is the common SDL event discriminant.
    let kind = SDL_EventType(unsafe { event.r#type });
    if matches!(
        kind,
        SDL_EVENT_WINDOW_FOCUS_LOST | SDL_EVENT_WINDOW_FOCUS_GAINED
    ) {
        gui.set_launcher_focus(kind == SDL_EVENT_WINDOW_FOCUS_GAINED);
        return true;
    }
    !gui.window_focused()
        && needs_launcher_focus(kind, cfg!(any(target_os = "ios", target_os = "tvos")))
}

/// Whether the launcher takes this input only while its window has the focus. iOS and tvOS
/// (`mobile`) give the app no input meant for another window, and the focus is no measure there:
/// iPhone Duo can keep it back after a fold with the app in front (`nj_ios_regain_key`).
fn needs_launcher_focus(kind: SDL_EventType, mobile: bool) -> bool {
    !mobile
        && matches!(
            kind,
            SDL_EVENT_KEY_DOWN
                | SDL_EVENT_KEY_UP
                | SDL_EVENT_TEXT_INPUT
                | SDL_EVENT_TEXT_EDITING
                | SDL_EVENT_MOUSE_BUTTON_DOWN
                | SDL_EVENT_MOUSE_BUTTON_UP
                | SDL_EVENT_FINGER_DOWN
                | SDL_EVENT_FINGER_MOTION
                | SDL_EVENT_FINGER_UP
                | SDL_EVENT_FINGER_CANCELED
        )
}

impl App {
    /// A retry must keep the original PC, app and resume intent, even if discovery has
    /// changed the current selection. The PC may have disappeared while connecting.
    fn attempt_failed(&mut self, connecting: &Connecting, body: String, failure: ui::Failure) {
        let plan = connecting.plan();
        if self.split_launch_failed() {
            // The other side stays on screen, so there is no launcher card to refresh the list.
            if failure == ui::Failure::AppMissing {
                self.hosts.load_apps(plan.host_id);
                self.hosts.refresh_native(plan.host_id, true);
            }
            return;
        }
        if plan.pause_and_play.is_some() && failure != ui::Failure::AppMissing {
            // A retry card only remembers an ordinary launch, never this guarded choice.
            self.failed_launch = None;
            self.launcher
                .message(tr("The stream could not start"), body);
            return;
        }
        let kind = LaunchKind::of_plan(plan.joined, plan.small_stream_input_only, plan.audio_only);
        // An automatic reconnect doesn't join, so the PC says that no game of this device runs. The
        // game may well run: Reconnect joins it, and finds out.
        let body = if plan.joined && !plan.join && body == nightjar_policy::continue_here::APP_GONE
        {
            tr("The connection to the PC was lost.").to_owned()
        } else {
            body
        };
        let mode = stream::stream_mode(&connecting.settings, plan.display);
        let view = ConnectingView {
            host_id: plan.host_id,
            app_id: plan.app.id,
            app: connecting.app_name.clone(),
            host: connecting.host_name.clone(),
            stage: String::new(),
            notice: None,
            hint: None,
        };
        self.failed_launch = (failure != ui::Failure::AppMissing).then_some((
            plan.host_id,
            plan.app.id,
            plan.resume,
            kind,
        ));
        self.kept = self.kept.after(plan);
        self.launcher.connection_failed(
            view,
            body,
            Some(ui::settings_line(mode)),
            if plan.recovery.is_some() && failure == ui::Failure::Start {
                ui::Failure::Reconnect
            } else {
                failure
            },
        );
    }
}

thread_local! {
    /// Monotonic counter bumped on the main thread whenever `handle_launcher_event` processes a
    /// waking SDL event, letting `launcher_frame` tell a timeout wakeup from real input/wakeups.
    static LAUNCHER_WAKE_EVENTS: Cell<u64> = const { Cell::new(0) };
    /// True once the launcher UI has rendered at least one visible frame.
    static LAUNCHER_DRAWN_ONCE: Cell<bool> = const { Cell::new(false) };
    /// When the launcher last drew, for [`App::pace_display`].
    #[cfg(target_os = "ios")]
    static LAUNCHER_DREW: Cell<Option<Instant>> = const { Cell::new(None) };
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

/// The launcher can request its first attachment. Only query SDL for display
/// details when the launcher has work queued or a live session needs servicing.
pub(crate) fn drain_work_intents(
    work: &mut workstation::WorkCoordinator,
    launcher: &mut Launcher,
    hosts: &mut Hosts,
    display: impl FnOnce() -> Display,
) -> bool {
    if !work.has_active_session() && launcher.work_intents().is_empty() {
        return false;
    }
    let display = display();
    let client_display = nightjar_core::http::native_api::workstation::ClientDisplay {
        width: display.width.max(240),
        height: display.height.max(240),
        refresh_millihz: (display.refresh_hz.max(30.0) * 1000.0).round() as u32,
        hdr: launcher.hdr_display,
    };
    work.drain_intents(launcher, hosts, client_display)
}

/// Whether the pass egui asked for, `wait` from now, belongs to this turn of the loop. On iPhone,
/// iPad and Apple TV the turns come `once_per_refresh`, and each looks a moment earlier after the last pass
/// than a whole `frame`: held to the full frame it would skip to the next turn at random, and a page coasting
/// after a flick moved by one and two refreshes in turn, which shook. There less than half a frame
/// early is now.
fn repaint_is_due(wait: Duration, frame: Duration, once_per_refresh: bool) -> bool {
    if once_per_refresh {
        wait < frame / 2
    } else {
        wait.is_zero()
    }
}

/// Maps a launcher `SDL_EVENT_KEY_DOWN` keyboard payload to its launcher hotkey action,
/// ignoring auto-repeated key-down events so holding F11 or F12 does not toggle repeatedly.
pub(crate) fn launcher_hotkey_action(key: &SDL_KeyboardEvent) -> Option<Action> {
    if key.repeat {
        return None;
    }
    shortcuts_runtime::key_action(Scope::Launcher, key.scancode, key.r#mod)
}

/// Visible idle launcher wakeup cadence when waiting for non-animation housekeeping.
pub(crate) const LAUNCHER_IDLE_VISIBLE_MS: i32 = 250;
/// Minimized or hidden-to-tray launcher wakeup ceiling (clamped down by host/nav timers).
pub(crate) const LAUNCHER_IDLE_HIDDEN_MS: i32 = 5_000;
/// Active busy wakeup cadence.
pub(crate) const LAUNCHER_ACTIVE_POLL_MS: i32 = 16;

/// Inputs computing the launcher's `SDL_WaitEventTimeout` budget for one iteration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct LauncherTimeoutInputs {
    pub renderer_lost: bool,
    pub state_changed: bool,
    pub sc26_event: bool,
    pub busy: bool,
    pub seen: bool,
    pub nav_repeat_in: Option<Duration>,
    pub repaint_in: Option<Duration>,
    pub next_host_poll: Option<Duration>,
}

/// Computes the launcher wait timeout in milliseconds, relaxing idle minimized/tray windows up to
/// [`LAUNCHER_IDLE_HIDDEN_MS`] (clamped by scheduled timers) and waking immediately (`0`) when
/// background work already queued a UI update before waiting.
pub(crate) const fn launcher_idle_timeout_ms(i: LauncherTimeoutInputs) -> i32 {
    if i.renderer_lost || i.state_changed || i.sc26_event {
        return 0;
    }
    let mut timeout = if i.busy {
        LAUNCHER_ACTIVE_POLL_MS
    } else if i.seen {
        LAUNCHER_IDLE_VISIBLE_MS
    } else {
        LAUNCHER_IDLE_HIDDEN_MS
    };
    if let Some(next) = i.nav_repeat_in {
        let ms = next.as_millis();
        let capped = if ms > 250 { 250 } else { ms as i32 };
        let step = capped + 1;
        if step < timeout {
            timeout = step;
        }
    }
    if let Some(wait) = i.repaint_in {
        let ms = wait.as_nanos().div_ceil(1_000_000);
        let clamped = if ms > i32::MAX as u128 {
            i32::MAX
        } else {
            ms as i32
        };
        if clamped < timeout {
            timeout = clamped;
        }
    }
    if let Some(wait) = i.next_host_poll {
        let ms = wait.as_nanos().div_ceil(1_000_000);
        let clamped = if ms > i32::MAX as u128 {
            i32::MAX
        } else {
            ms as i32
        };
        if clamped < timeout {
            timeout = clamped;
        }
    }
    timeout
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
            | SDL_EVENT_DISPLAY_DESKTOP_MODE_CHANGED
            | SDL_EVENT_DISPLAY_ADDED
            | SDL_EVENT_DISPLAY_REMOVED
            | SDL_EVENT_DISPLAY_MOVED
            | SDL_EVENT_WINDOW_FOCUS_GAINED
    )
}

/// A focus change alone keeps the same adapter and display.
pub(crate) fn invalidates_decoder_checks(kind: SDL_EventType) -> bool {
    (refreshes_hdr_display(kind) && kind != SDL_EVENT_WINDOW_FOCUS_GAINED)
        || matches!(
            kind,
            SDL_EVENT_RENDER_DEVICE_LOST
                | SDL_EVENT_RENDER_DEVICE_RESET
                | SDL_EVENT_DISPLAY_ORIENTATION
                | SDL_EVENT_DISPLAY_CONTENT_SCALE_CHANGED
        )
}

impl App {
    /// Keeps the screen at its full refresh rate in a stream above 60 fps, and while a page is under a
    /// finger, coasts or animates (the launcher drew within the last moment). iPhone Duo: also in any
    /// stream without a display link of its own. Lets it rest while the home screen stands still.
    #[cfg(target_os = "ios")]
    pub(crate) fn pace_display(&self) {
        let ms_ago = |at: Option<Instant>| at.map(|at| at.elapsed().as_millis() as u64);
        let home = nightjar_policy::power::HomeScreen {
            streaming: self.streaming.is_some() || self.attempts.is_busy(),
            controllers: !self.pads.pads.is_empty(),
            drawn_ms_ago: ms_ago(LAUNCHER_DREW.with(Cell::get)),
            touched_ms_ago: ms_ago(ios_bridge::last_input()),
        };
        ios_bridge::rest_display(home.rests());
        let duo = ios_bridge::known_foldable();
        let moving = LAUNCHER_DREW
            .with(Cell::get)
            .is_some_and(|drew| drew.elapsed() < Duration::from_millis(500));
        let streaming = self.streaming.as_ref().is_some_and(|(streaming, _)| {
            streaming.needs_full_rate() || (duo && !streaming.asks_for_full_rate())
        });
        ios_bridge::hold_full_rate(streaming || moving);
    }

    /// In a stream iOS wants a swipe from the screen's edge twice before it leaves the app, so that a
    /// finger in the game does not. In the launcher the first swipe up goes to the Home Screen.
    #[cfg(target_os = "ios")]
    pub(crate) fn hold_edge_swipes(&self) {
        let hold = if self.streaming.is_some() { c"2" } else { c"0" };
        // SDL asks iOS again only when the value changes.
        sdl::set_hint(SDL_HINT_IOS_HIDE_HOME_INDICATOR, hold);
    }

    /// Asks iOS for a connected monitor while a stream starts (`Streaming::follow_monitor` does while
    /// one runs), and gives it back after: iOS mirrors the device then, launcher and all.
    #[cfg(target_os = "ios")]
    pub(crate) fn follow_monitor_want(&mut self) {
        if self.streaming.is_some() {
            return;
        }
        let want = self.launcher.settings.external_display && self.launch_pending();
        ios_bridge::monitor::want(ios_bridge::uikit_window(self.window), want);
        if !want && !ios_bridge::monitor::window().is_null() {
            ios_bridge::monitor::hide();
            // Settings shows the device's own size again.
            self.launcher.display =
                stream_display_of(self.window, self.launcher.settings.stream_orientation);
        }
    }

    /// With no stream and none on its way, the TV goes back to its own mode. That includes a
    /// reconnect that was given up, which kept the mode for the stream it waited for.
    #[cfg(target_os = "tvos")]
    pub(crate) fn follow_tv_output(&mut self) {
        if self.streaming.is_none() && !self.stream_comes() {
            let keeps_hdr = self.launcher.screen == Screen::HdrCalibration;
            sdl::clear_tv_display_criteria(self.window, keeps_hdr);
        }
    }

    pub(crate) fn refresh_hdr_display(&mut self) {
        self.sync_settings_display(true);
    }

    /// Check before and after navigation. Only entry and display events
    /// need the window's current size, scale and HDR capabilities.
    fn sync_settings_display(&mut self, changed: bool) {
        let refreshed = ui::viewport_scale::sync_settings_display(
            &self.gui.ctx,
            self.launcher.screen,
            &mut self.hdr_probed_for_settings,
            changed,
            || {
                (!self.launcher.tv && !cfg!(target_os = "ios"))
                    .then(|| Gui::overlay_screen(self.window, Scale::of(self.window)))
            },
        );
        if !changed && !refreshed {
            return;
        }
        #[cfg(target_os = "tvos")]
        if self.streaming.is_none() {
            self.launcher.tv_presets = sdl::tv_120_presets();
        }
        let capable = sdl::display_hdr_capable(self.window, self.renderer);
        if self.launcher.hdr_display != capable {
            self.launcher.hdr_display = capable;
            self.window_changed = true;
        }
        #[cfg(windows)]
        {
            self.calibration_display_hdr = sdl::window_monitor_hdr(self.window);
            let switchable = sdl::screen_hdr_switchable(self.window);
            if self.launcher.hdr_switchable != switchable {
                self.launcher.hdr_switchable = switchable;
                self.window_changed = true;
            }
        }
    }
    /// Whether controller navigation of launcher menus is currently enabled.
    pub(crate) fn ui_gamepad_enabled(&self) -> bool {
        ui_gamepad_navigation_allowed(
            self.cli_disable_ui_gamepad,
            self.launcher.settings.disable_ui_gamepad,
        )
    }

    /// Whether gamepad / SC26 HID input may currently drive launcher menus: requires UI gamepad
    /// navigation to be enabled AND the launcher window to be shown and holding SDL input focus
    /// (`nightjar#429`).
    pub(crate) fn launcher_gamepad_allowed(&self) -> bool {
        let flags = if self.window.is_null() {
            SDL_WindowFlags(0)
        } else {
            // SAFETY: SDL window flags query on the main thread.
            unsafe { SDL_GetWindowFlags(self.window) }
        };
        // SDL flags can already reflect a later focus gain in the same event batch.
        self.gui.window_focused()
            && launcher_gamepad_input_allowed(
                self.cli_disable_ui_gamepad,
                self.launcher.settings.disable_ui_gamepad,
                flags,
            )
    }

    /// Gamepad buttons and the left stick become arrow keys, Enter and Escape for egui.
    /// Returns `true` when navigation emitted a key or updated held stick state.
    pub(crate) fn navigate(&mut self, event: &SDL_Event) -> bool {
        // Every way into the menus comes through here, so this is where the controller test has them.
        let captured = self.launcher.controllers_captured();
        if self.streaming.is_none() && (captured || !self.ui_gamepad_enabled()) {
            self.stick_nav.clear();
            self.trigger_nav.clear();
            self.nav_repeat.clear();
            return false;
        }
        // SAFETY: union members read by event type.
        unsafe {
            match SDL_EventType(event.r#type) {
                SDL_EVENT_GAMEPAD_BUTTON_DOWN => {
                    let button = launcher_button(&mut self.launcher, &event.gbutton);
                    let swap = if self.streaming.is_some() {
                        split::menu_pads(self.split.as_ref(), &self.pads).swap_face_buttons
                    } else {
                        self.launcher.settings.swap_face_buttons
                    };
                    let key = match button {
                        SDL_GAMEPAD_BUTTON_DPAD_UP => Some(egui::Key::ArrowUp),
                        SDL_GAMEPAD_BUTTON_DPAD_DOWN => Some(egui::Key::ArrowDown),
                        SDL_GAMEPAD_BUTTON_DPAD_LEFT => Some(egui::Key::ArrowLeft),
                        SDL_GAMEPAD_BUTTON_DPAD_RIGHT => Some(egui::Key::ArrowRight),
                        // What the other buttons do is the binding list's (shortcuts.rs, which Help shows).
                        _ => match shortcuts::Button::from_sdl(button)
                            .and_then(|b| shortcuts::pad_action(b, swap))
                        {
                            Some(Action::OpenSettings) => {
                                if self.streaming.is_none()
                                    && matches!(self.launcher.dialog, Dialog::None)
                                    && !self.launch_pending()
                                {
                                    if let Some(command) = self.launcher.screen.save_command() {
                                        self.command(command);
                                    }
                                    self.launcher.open_settings();
                                }
                                None
                            }
                            Some(action @ (Action::PreviousTab | Action::NextTab)) => {
                                if self.streaming.is_none()
                                    && self.launcher.screen == Screen::HdrCalibration
                                {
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
                                if self.streaming.is_none() && !self.launch_pending() {
                                    // Resolve the current window display BEFORE drawing modals or emitting LUT commands so
                                    // mutations never race across monitor moves, and clear unknown displays immediately.
                                    match screen_of(self.window) {
                                        Some(screen) => {
                                            if self.launcher.current_display_id != screen.id
                                                || self.launcher.current_display_name != screen.name
                                            {
                                                self.launcher.current_display_id =
                                                    screen.id.clone();
                                                self.launcher.current_display_name =
                                                    screen.name.clone();
                                                self.launcher.profiles.screen = Some(screen);
                                                #[cfg(target_os = "linux")]
                                                crate::startup::refresh_linux_vrr_support(
                                                    self.window,
                                                    &mut self.launcher,
                                                );
                                                #[cfg(target_os = "macos")]
                                                crate::startup::refresh_mac_vrr_support(
                                                    self.window,
                                                    &mut self.launcher,
                                                );
                                                self.sync_color_lut_status();
                                            }
                                        }
                                        None => {
                                            if !self.launcher.current_display_id.is_empty()
                                                || !self.launcher.current_display_name.is_empty()
                                            {
                                                self.launcher.current_display_id.clear();
                                                self.launcher.current_display_name.clear();
                                                self.launcher.profiles.screen = None;
                                                self.sync_color_lut_status();
                                            }
                                        }
                                    }
                                    if matches!(self.launcher.dialog, Dialog::ColorLut) {
                                        self.sync_color_lut_status();
                                    }
                                    let mut commands = Vec::new();
                                    self.launcher.step_destination(
                                        &self.gui.ctx,
                                        action == Action::NextTab,
                                        &mut commands,
                                    );
                                    for command in commands {
                                        self.command(command);
                                    }
                                }
                                None
                            }
                            Some(action) => nav_key(action),
                            None => None,
                        },
                    };
                    if let Some(key) = key {
                        if key == egui::Key::Enter
                            && self.streaming.is_none()
                            && self.gui.settings_select(true)
                        {
                            return true;
                        }
                        self.push_nav(key);
                        if matches!(
                            key,
                            egui::Key::ArrowUp
                                | egui::Key::ArrowDown
                                | egui::Key::ArrowLeft
                                | egui::Key::ArrowRight
                        ) {
                            // Gamescope's sidebar may leave SDL focus with the launcher (#429).
                            // Capture the first accepted direction only, without identifying the pad.
                            #[cfg(target_os = "linux")]
                            if self.streaming.is_none() && handheld::gamescope() {
                                static FIRST: std::sync::Once = std::sync::Once::new();
                                FIRST.call_once(|| {
                                    let source = self.pads.launcher_pad_source(event.gbutton.which);
                                    let flags = SDL_GetWindowFlags(self.window);
                                    eprintln!(
                                        "nightjar: Gamescope launcher D-pad: source={source}, input_focus={}, keyboard_focus={}, occluded={}, overlay_watch={}",
                                        helpers::window_input_focused(flags),
                                        SDL_GetKeyboardFocus() == self.window,
                                        flags & SDL_WINDOW_OCCLUDED != 0,
                                        handheld::overlay::watching(),
                                    );
                                });
                            }
                            self.nav_repeat.hold(
                                event.gbutton.which.0,
                                nav_repeat::Input::Button(event.gbutton.button),
                                key,
                                Instant::now(),
                            );
                        }
                        return true;
                    }
                    false
                }
                SDL_EVENT_GAMEPAD_BUTTON_UP => {
                    if self.streaming.is_none()
                        && shortcuts::Button::from_sdl(SDL_GamepadButton(i32::from(
                            event.gbutton.button,
                        )))
                        .and_then(|b| {
                            shortcuts::pad_action(b, self.launcher.settings.swap_face_buttons)
                        }) == Some(Action::Select)
                        && self.gui.settings_select(false)
                    {
                        return true;
                    }
                    self.nav_repeat.release(
                        event.gbutton.which.0,
                        nav_repeat::Input::Button(event.gbutton.button),
                    );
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
                        self.nav_repeat.hold(
                            a.which.0,
                            nav_repeat::Input::Axis(a.axis, next > 0),
                            key,
                            Instant::now(),
                        );
                    } else {
                        self.nav_repeat
                            .release(a.which.0, nav_repeat::Input::Axis(a.axis, prev > 0));
                    }
                    true
                }
                _ => false,
            }
        }
    }

    pub(crate) fn handle_sc26_launcher_events(&mut self, events: &[SDL_Event]) {
        let allowed = self.launcher_gamepad_allowed();
        if !allowed {
            self.stick_nav.clear();
            self.trigger_nav.clear();
            self.nav_repeat.clear();
        }
        for event in events {
            // SAFETY: reading event type and matching union fields.
            let kind = SDL_EventType(unsafe { event.r#type });
            if kind == SDL_EVENT_GAMEPAD_REMOVED {
                let pad_id = unsafe { event.gdevice.which.0 };
                self.stick_nav.remove_pad(pad_id);
                self.trigger_nav.remove_pad(pad_id);
                self.nav_repeat.remove_pad(pad_id);
                self.cancel_sc26_launcher_pointer_buttons();
                continue;
            }
            if !allowed {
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
            ) && self.navigate(event)
            {
                self.window_changed = true;
            }
        }
    }

    /// What the controllers hold in the launcher is let go: they went to another window or a
    /// Steam overlay.
    pub(super) fn drop_launcher_pad_holds(&mut self) {
        self.pads.stop_rumble();
        self.launcher.end_controller_test();
        self.stick_nav.clear();
        self.trigger_nav.clear();
        self.nav_repeat.clear();
        self.cancel_sc26_launcher_pointer_buttons();
    }

    /// Resumes the launcher cleanly after returning from sleep or background on Apple mobile/TV:
    /// clears stale held navigation, restores SDL launcher focus, switches Apple TV hints back to
    /// the Siri Remote if the last gamepad disconnected while asleep, and recovers living-room
    /// focus so the first clickpad press always works.
    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    pub(crate) fn resume_launcher_from_foreground(&mut self) {
        self.drop_launcher_pad_holds();
        self.gui.set_launcher_focus(true);
        if self.launcher.apple_tv
            && self.pads.connected_count() == 0
            && matches!(
                self.launcher.input_source,
                input_source::InputSource::Pad(_)
            )
        {
            self.launcher.input_source = input_source::InputSource::Remote;
        }
        external_display::refresh(&mut self.launcher.profiles, true);
        self.launcher.resume_from_foreground();
    }

    /// Cancels any SC26 trackpad mouse button currently held in `self.gui` (for example on focus
    /// loss, controller removal / USB arbitration, or disabling controllers) without activating
    /// hovered launcher buttons (`nightjar#418`).
    pub(crate) fn cancel_sc26_launcher_pointer_buttons(&mut self) {
        let mut held = Sc26StreamPointerButtons::load(&self.gui);
        if !held.any_held() {
            return;
        }
        let scale = Scale::of(self.window);
        if cancel_sc26_stream_pointer_buttons_in_gui(&mut self.gui, scale, &mut held) {
            held.store(&self.gui);
            self.window_changed = true;
        }
    }

    /// Translates physical SC26 trackpad movement, pad clicks, and forced cancels into local
    /// launcher cursor motion, clicks, and non-clicking off-screen button releases (updating both
    /// SDL's cursor via `SDL_WarpMouseInWindow` and egui's pointer for KMS software cursor +
    /// hover/click routing, `nightjar#418`).
    pub(crate) fn handle_sc26_launcher_pointer(
        &mut self,
        events: &[nightjar_desktop_media::steam_controller_2026::Sc26PointerEvent],
    ) {
        // SAFETY: SDL window flags query on the main thread.
        let flags = if self.window.is_null() {
            SDL_WindowFlags(0)
        } else {
            unsafe { SDL_GetWindowFlags(self.window) }
        };
        let focused = controllers_focused(flags);
        let shown = window_shown(flags);
        let route_local = self.ui_gamepad_enabled()
            && focused
            && shown
            && self.pads.has_sc26()
            && !self.launcher.controllers_captured();
        let mut held_before = Sc26StreamPointerButtons::load(&self.gui);
        if events.is_empty() && !held_before.any_held() {
            return;
        }
        let scale = Scale::of(self.window);
        let connected_pads = self.pads.connected_count();
        let mut pad_drop_cancelled = false;
        if held_before.any_held() && connected_pads < held_before.held_pad_count {
            pad_drop_cancelled =
                cancel_sc26_stream_pointer_buttons_in_gui(&mut self.gui, scale, &mut held_before);
            if pad_drop_cancelled {
                held_before.store(&self.gui);
            }
        }
        // SAFETY: SDL mouse query on the main thread.
        let seed_mouse = unsafe {
            if route_local && SDL_HasMouse() {
                let (mut mx, mut my) = (0.0f32, 0.0f32);
                SDL_GetMouseState(&mut mx, &mut my);
                Some((mx, my))
            } else {
                None
            }
        };
        let pads = &mut self.pads;
        let outcome = route_sc26_launcher_pointer(
            events,
            route_local,
            scale,
            &mut self.gui,
            |ev, window_size| pads.apply_sc26_menu_pointer(ev, window_size, seed_mouse),
        );
        let mut held_after = Sc26StreamPointerButtons::load(&self.gui);
        let target_pad_count = if held_after.any_held() {
            connected_pads
        } else {
            0
        };
        if held_after.held_pad_count != target_pad_count {
            held_after.held_pad_count = target_pad_count;
            held_after.store(&self.gui);
        }
        if outcome.user_pointer_active {
            self.screen_awake.active(Instant::now());
            if self.pointer.input(handheld::Input::Mouse) == Some(true) {
                // SAFETY: SDL cursor call on the main thread.
                unsafe { SDL_ShowCursor() };
            }
            self.launcher.input_source = input_source::InputSource::None;
        }
        if let Some((x, y)) = outcome.warp_to
            && !self.window.is_null()
            && focused
        {
            // SAFETY: live focused launcher window on the main thread.
            unsafe { SDL_WarpMouseInWindow(self.window, x, y) };
        }
        if outcome.gui_changed || pad_drop_cancelled {
            self.window_changed = true;
        }
    }

    fn drain_work_agent_action(&mut self) {
        let Some(action) = self.work.take_agent_action() else {
            return;
        };
        let _ = self
            .work
            .apply_agent_action(action, self.mcp_bridge.as_ref(), &self.hosts);
    }

    pub(super) fn handle_launcher_event(&mut self, event: &SDL_Event) {
        // SAFETY: the event type is the first member of every SDL event.
        let kind = SDL_EventType(unsafe { event.r#type });
        if needs_launcher_focus(kind, false)
            || matches!(
                kind,
                SDL_EVENT_MOUSE_MOTION
                    | SDL_EVENT_MOUSE_WHEEL
                    | SDL_EVENT_GAMEPAD_BUTTON_DOWN
                    | SDL_EVENT_GAMEPAD_BUTTON_UP
            )
        {
            self.rate_page.input(Instant::now());
        } else if matches!(
            kind,
            SDL_EVENT_WINDOW_FOCUS_LOST
                | SDL_EVENT_WINDOW_HIDDEN
                | SDL_EVENT_WINDOW_MINIMIZED
                | SDL_EVENT_WINDOW_OCCLUDED
        ) {
            self.rate_page.interrupt();
        }
        if cfg!(target_os = "tvos") && nightjar_desktop_media::siri_remote::pointer_select(event) {
            return;
        }
        if self.work.handle_sdl_event(event) {
            self.drain_work_agent_action();
            self.window_changed = true;
            return;
        }
        // Global MCP panic kill-switch (`Ctrl+Alt+Esc` / configured `takeover_hotkey`) when the
        // main launcher window holds focus alongside an active local MCP bridge or a Work host
        // advertising `Feature::WorkstationAgent` (including before the first poll completes).
        // SAFETY: `event.r#type` is the leading union discriminant; `event.key` matches `KEY_DOWN`.
        let remote_agent_reachable = self.work.has_active_remote_agent()
            || self
                .work
                .active_host_id()
                .is_some_and(|id| self.hosts.offers_workstation_agent(id));
        if (self.mcp_bridge.is_some() || remote_agent_reachable)
            && SDL_EventType(unsafe { event.r#type }) == SDL_EVENT_KEY_DOWN
            && unsafe { !event.key.repeat }
        {
            let local_hud = self
                .mcp_bridge
                .as_ref()
                .map(mcp_bridge::McpBridge::hud_snapshot);
            // SAFETY: `event.key` is active because `event.r#type == SDL_EVENT_KEY_DOWN`.
            let matched = unsafe {
                workstation::is_work_agent_panic_chord_any(
                    event.key.scancode,
                    event.key.r#mod,
                    &[local_hud.as_ref(), self.work.remote_agent_hud()],
                )
            };
            if matched {
                if self.work.has_active_session() {
                    self.work.release_local_input_for_agent_takeover();
                }
                if let Some(bridge) = self.mcp_bridge.as_ref() {
                    let _ = bridge.trigger_panic_kill_switch();
                    if self.work.has_active_session() {
                        self.work.sync_local_agent_hud(Some(bridge.hud_snapshot()));
                    }
                }
                if self.work.has_active_session() {
                    let _ = self.work.dispatch_remote_agent_action(
                        ui::stream_hud::AgentBannerAction::TakeOver,
                        &self.hosts,
                    );
                }
                self.window_changed = true;
                return;
            }
        }
        let controller_test = self.launcher.controllers_captured();
        if launcher_event_wakes_frame(event, controller_test, self.stick_nav.any_held()) {
            LAUNCHER_WAKE_EVENTS.with(|n| n.set(n.get().wrapping_add(1)));
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        if self.take_pairing_url(event) {
            return;
        }
        log_window_hdr(event);
        // SAFETY: a live window, read on the main thread.
        let window = unsafe { SDL_GetWindowID(self.window) };
        track_visibility(&mut self.launcher, event, window);
        // SAFETY: reading the event type.
        self.window_changed |= window_needs_a_frame(SDL_EventType(unsafe { event.r#type }));
        self.follow_steam_overlay();
        let pad_allowed = self.launcher_gamepad_allowed();
        if let Some(finger) = input_source::finger(event, input_source::is_touch_screen) {
            self.launcher.finger = finger;
            // One plugged in since the start, or one the system only tells of when it is touched.
            self.launcher.touch_screen |= finger && stream::finger_taps::OFFERED;
        }
        if let Some(source) = input_source::of(event, |id| self.pads.real_pad_type(id)) {
            // SAFETY: reading the event type.
            let kind = SDL_EventType(unsafe { event.r#type });
            if self.link_refuses_press(event) {
                return;
            }
            if kind != SDL_EVENT_MOUSE_MOTION {
                self.link_page_used();
            }
            if matches!(source, input_source::InputSource::Pad(_)) {
                if pad_allowed {
                    self.screen_awake.active(Instant::now());
                    self.launcher.input_source = source;
                }
            } else {
                self.launcher.input_source = source;
            }
        }
        // A pointer that only moves takes no ring from the keys.
        self.launcher.clicked |= kind == SDL_EVENT_MOUSE_BUTTON_DOWN;
        if self.note_gamepad_activity(event) && kind == SDL_EVENT_GAMEPAD_AXIS_MOTION {
            self.rate_page.input(Instant::now());
        }
        self.note_render_device(kind);
        self.note_display_colors(kind);
        if kind == SDL_EVENT_SYSTEM_THEME_CHANGED {
            // The System theme follows at once: the next frame has the other look.
            self.launcher.system_light = sdl::system_light();
            self.window_changed = true;
        }
        #[cfg(target_os = "macos")]
        if startup::mac_display_reconfigured(kind) {
            startup::invalidate_mac_display_caches();
        }
        if !cfg!(any(target_os = "ios", target_os = "tvos"))
            && (kind == SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED || another_display(kind))
        {
            window_place::set_minimum_size(self.window);
            if kind == SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED && self.hdr_probed_for_settings {
                self.refresh_hdr_display();
            }
        }
        if another_display(kind) {
            let display = stream_display_of(self.window, self.launcher.settings.stream_orientation);
            self.launcher.display = display;
            self.gui.set_refresh(display.refresh_hz);
            // SAFETY: live window on the main thread.
            self.launcher.fullscreen_modes =
                fullscreen_modes(unsafe { SDL_GetDisplayForWindow(self.window) });
            self.launcher.profiles.screen = screen_of(self.window);
            external_display::refresh(&mut self.launcher.profiles, true);
            #[cfg(target_os = "macos")]
            crate::startup::refresh_mac_vrr_support(self.window, &mut self.launcher);
        }
        #[cfg(target_os = "macos")]
        if !another_display(kind) && startup::mac_display_reconfigured(kind) {
            self.launcher.display =
                stream_display_of(self.window, self.launcher.settings.stream_orientation);
            crate::startup::refresh_mac_vrr_support(self.window, &mut self.launcher);
        }
        // The TV's own mode comes back after a start that found it switched (`sdl::tv_mode`).
        #[cfg(target_os = "tvos")]
        if matches!(
            kind,
            SDL_EVENT_WINDOW_RESIZED | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED
        ) {
            self.launcher.display =
                stream_display_of(self.window, self.launcher.settings.stream_orientation);
        }
        // A phone that folds (iPhone Duo) changes screens as a resize of its window: the size
        // Settings shows follows it. An iPad's does too: it may have been read before the window was
        // laid out. SDL tells the iPad by its idiom, so other iPhones read no screen here.
        // SAFETY: SDL reads the device's kind.
        #[cfg(target_os = "ios")]
        if matches!(
            kind,
            SDL_EVENT_WINDOW_RESIZED | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED
        ) && (startup::ios_phone_panel(self.window).is_some() || unsafe { SDL_IsTablet() })
        {
            self.launcher.display =
                stream_display_of(self.window, self.launcher.settings.stream_orientation);
        }
        #[cfg(windows)]
        if kind == SDL_EVENT_WINDOW_HDR_STATE_CHANGED {
            self.hdr_switch.screen_changed();
        }
        if refreshes_hdr_display(kind) {
            if kind != SDL_EVENT_WINDOW_FOCUS_GAINED {
                sdl::forget_swapchain_answers();
            } else {
                // The player may come from the system's touch settings.
                self.launcher.taps_kept = stream::finger_taps::system_keeps_taps();
            }
            self.refresh_hdr_display();
        }
        // SAFETY: SDL cursor calls on the main thread.
        let p_input = pointer_input(event);
        if p_input != handheld::Input::Controller || pad_allowed {
            match self.pointer.input(p_input) {
                Some(true) => unsafe {
                    SDL_ShowCursor();
                },
                Some(false) => unsafe {
                    SDL_HideCursor();
                },
                None => {}
            }
        }
        let scale = Scale::of(self.window);
        if kind == SDL_EVENT_WINDOW_FOCUS_LOST {
            self.drop_launcher_pad_holds();
        }
        if dispatch_launcher_focus(&mut self.gui, event) {
            return;
        }
        // SAFETY: union members read by event type.
        unsafe {
            match SDL_EventType(event.r#type) {
                SDL_EVENT_QUIT => {
                    self.pads.stop_rumble();
                    self.quit_requested = true;
                    self.running = false;
                }
                SDL_EVENT_WINDOW_CLOSE_REQUESTED => {
                    self.pads.stop_rumble();
                    if self.can_hide_to_tray() {
                        self.give_up_unseen_start();
                        self.hide_to_tray();
                    } else {
                        self.running = false;
                    }
                }
                SDL_EVENT_GAMEPAD_ADDED => {
                    // Split screen's other side may get it, while neither side plays.
                    if !self.split_route_event(event)
                        && let Err(why) = self.pads.added(event.gdevice.which)
                    {
                        self.launcher
                            .notify(tr("Controller not connected"), why.message());
                    }
                }
                SDL_EVENT_GAMEPAD_REMOVED => {
                    self.pads.stop_rumble();
                    self.stick_nav.remove_pad(event.gdevice.which.0);
                    self.trigger_nav.remove_pad(event.gdevice.which.0);
                    self.nav_repeat.remove_pad(event.gdevice.which.0);
                    // Split screen's other side may have it, while neither side plays.
                    self.split_route_event(event);
                    self.pads.removed(event.gdevice.which);
                    // On Apple TV, once the last gamepad disconnects, button hints return to the
                    // Siri Remote immediately rather than staying stuck on controller glyphs.
                    if self.launcher.apple_tv
                        && self.pads.connected_count() == 0
                        && matches!(
                            self.launcher.input_source,
                            input_source::InputSource::Pad(_)
                        )
                    {
                        self.launcher.input_source = input_source::InputSource::Remote;
                    }
                }
                SDL_EVENT_GAMEPAD_BUTTON_DOWN
                | SDL_EVENT_GAMEPAD_BUTTON_UP
                | SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                    if !pad_allowed {
                        self.stick_nav.clear();
                        self.trigger_nav.clear();
                        self.nav_repeat.clear();
                    } else {
                        self.navigate(event);
                    }
                }
                // A stream hotkey being recorded takes every key, F11 and F12 too; an arrow or Enter
                // alone goes on to egui and moves in the dialog.
                SDL_EVENT_KEY_DOWN
                    if self.launcher.recording_hotkey()
                        && !hotkey_sdl::moves_in_hotkey_dialog(
                            event.key.scancode,
                            event.key.r#mod,
                        ) =>
                {
                    if let Some(command) = self.launcher.hotkey_input(hotkey_sdl::hotkey_input(
                        event.key.scancode,
                        event.key.r#mod,
                        event.key.repeat,
                    )) {
                        self.command(command);
                    }
                }
                SDL_EVENT_AUDIO_DEVICE_ADDED | SDL_EVENT_AUDIO_DEVICE_REMOVED => {
                    stream::invalidate_audio_device_cache();
                }
                SDL_EVENT_KEY_DOWN
                    if launcher_hotkey_action(&event.key) == Some(Action::Screenshot) =>
                {
                    self.screenshot_requested = true;
                }
                SDL_EVENT_KEY_DOWN
                    if launcher_hotkey_action(&event.key) == Some(Action::Fullscreen) =>
                {
                    let fullscreen = SDL_GetWindowFlags(self.window) & SDL_WINDOW_FULLSCREEN != 0;
                    SDL_SetWindowFullscreenMode(self.window, std::ptr::null());
                    SDL_SetWindowFullscreen(self.window, !fullscreen);
                }
                SDL_EVENT_MOUSE_MOTION => {
                    if !matches!(event.motion.which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID) {
                        self.pads
                            .sync_sc26_menu_cursor(event.motion.x, event.motion.y);
                    }
                    self.gui.handle(event, scale);
                }
                _ => {
                    self.gui.handle(event, scale);
                }
            }
        }
    }

    /// The start under way: a cancelled one's worker reaped, the worker's answer taken (the stream
    /// begins, or the start failed), and a start that stopped answering ended. Returns whether
    /// anything changed. The launcher's frame runs it, and so does a split screen frame while a
    /// side starts beside the one playing (`app::split`).
    pub(crate) fn poll_attempt(&mut self) -> bool {
        // A cancelled start's worker may still be inside a call that cannot be stopped; it ends on
        // its own, and a stream it makes late is stopped there.
        let was_busy = self.attempts.is_busy();
        self.attempts.reap();
        if was_busy && !self.attempts.is_busy() && self.streaming.is_none() {
            self.ui_feedback.resume_after_stream();
        }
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
                    if decodes_on_device(connecting.plan())
                        && !connecting.plan().device.holds(self.renderer_device())
                    {
                        // SDL made its Direct3D 11 device again while connecting (a driver reset):
                        // the decoder's pictures are on the old device, which nothing draws.
                        let why = connecting
                            .plan()
                            .device
                            .removed_reason()
                            .map_or(String::new(), |why| {
                                format!(" (the old one was removed: {why})")
                            });
                        eprintln!(
                            "nightjar: the renderer's Direct3D 11 device changed while connecting{why}; the stream ends"
                        );
                        self.push_teardown(stream::reap_session(session));
                        self.attempt_failed(&connecting, tr("The graphics driver was reset, which ended the stream. Connect again.").to_owned(), ui::Failure::Start);
                    } else {
                        self.begin_stream(connecting, session, facts);
                        return true;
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
                    self.ui_feedback.resume_after_stream();
                    match failed {
                        ConnectFailed::Message(e) => match gone {
                            Some(c) => {
                                // SAFETY: the launcher owns a live window while connecting.
                                let away = unsafe {
                                    SDL_GetWindowFlags(self.window)
                                        & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN)
                                        != 0
                                };
                                if let Some(mut plan) = c
                                    .failed_video_rejoin(away)
                                    .and_then(|p| self.recover_video(p))
                                {
                                    self.refresh_plan(&mut plan);
                                    let stopping = self.take_stopping();
                                    self.begin_attempt(plan, stopping);
                                } else {
                                    self.attempt_failed(&c, e, ui::Failure::Start);
                                }
                            }
                            None => self.launcher.message(tr("The stream could not start"), e),
                        },
                        ConnectFailed::AppMissing(message) => match gone {
                            Some(c) => self.attempt_failed(&c, message, ui::Failure::AppMissing),
                            None => self
                                .launcher
                                .message(tr("The stream could not start"), message),
                        },
                        ConnectFailed::ConfirmReplace { plan, played } => {
                            if !self.open_play_game_running() {
                                self.ask_replace(plan, played);
                            }
                        }
                        ConnectFailed::Moved { host, app, device } => {
                            self.show_moved(host, app, device)
                        }
                        ConnectFailed::PackedRefused(plan) => {
                            self.restart_without_full_chroma(&plan)
                        }
                    }
                }
            }
        }
        if !answered && self.attempts.overdue(Instant::now()) {
            answered = true;
            // The worker stopped answering (a decoder made or a device created while the driver
            // resets): the screen ends the attempt and says so instead of waiting for ever.
            let connecting = self.attempts.take().expect("an overdue start");
            eprintln!(
                "nightjar: the start did not answer within {} s; the attempt ends",
                stream::CONNECT_TIMEOUT.as_secs()
            );
            // Before the failure is dealt with: split screen's other side may reconnect at once.
            self.ui_feedback.resume_after_stream();
            self.attempt_failed(
                &connecting,
                stream::connect_timeout_text(),
                ui::Failure::Start,
            );
            self.attempts.end(connecting);
        }
        answered
    }

    /// The PC answered a quit: what waited for it starts, or its failure is said.
    pub(crate) fn quit_answered(&mut self, id: u64, result: Result<(), String>) {
        match result {
            Err(e)
                if self
                    .quitting_on_leave
                    .as_ref()
                    .is_some_and(|(host, _)| *host == id) =>
            {
                let (_, name) = self.quitting_on_leave.take().expect("checked above");
                // The game is still running on the PC, which its card shows; a toast, not a modal.
                self.launcher.toast(crate::hosts::quit_failure(&e, &name));
            }
            Ok(()) => {
                if self
                    .quitting_on_leave
                    .as_ref()
                    .is_some_and(|(host, _)| *host == id)
                {
                    self.quitting_on_leave = None;
                }
                if self.pending_launch.is_some_and(|(host, _)| host == id) {
                    let (_, app) = self.pending_launch.take().expect("checked above");
                    self.launch(id, app, false, LaunchKind::Stream, LaunchFrom::Replace);
                }
            }
            Err(e) => {
                if self.pending_launch.is_some_and(|(host, _)| host == id) {
                    self.pending_launch = None;
                }
                let name = self.hosts.get(id).map_or_else(
                    || tr("the running app").to_owned(),
                    |h| crate::ui::running_name(&h.ui_view()),
                );
                self.launcher.toast(crate::hosts::quit_failure(&e, &name));
            }
        }
    }

    /// Whether the player is just in the launcher: nothing streams, starts, ends or waits, nothing
    /// was opened from outside for one stream, and an answer can be saved.
    pub(super) fn launcher_idle_for_question(&mut self) -> bool {
        self.streaming.is_none()
            && self.split.is_none()
            && !self.start_waits()
            && self.pending_replace.is_none()
            && self.pending_end.is_none()
            && !self.attempts.is_busy()
            && !self.teardowns_busy()
            && self.waking.host().is_none()
            && !self.work.has_active_session()
            && self.open_play.run.is_none()
            && !self
                .launcher
                .pin
                .as_ref()
                .is_some_and(pin_ui::PinLock::app_locked)
            && self.autostream.is_none()
            && self.cli.is_none()
            && self.second_screen.is_none()
            && !crate::second_screen::this_process()
            && !self.store.is_read_only()
    }

    pub(crate) fn launcher_frame(&mut self) {
        // The last UI pass can queue a Work action after this loop's event wait.
        let mut state_changed = !self.launcher.work_intents().is_empty();
        // A compositor can hide hotplug from SDL, particularly in handheld game mode.
        if self.streaming.is_none()
            && !self.launch_pending()
            && external_display::refresh(&mut self.launcher.profiles, false)
        {
            self.forget_decoder_checks();
            state_changed = true;
        }
        // Ending attempts that their workers let go of since the last frame (a stuck one stays):
        // the settings below must see what is still in use, not what ended moments ago.
        let was_busy = self.attempts.is_busy();
        self.attempts.reap();
        if was_busy && !self.attempts.is_busy() && self.streaming.is_none() {
            self.ui_feedback.resume_after_stream();
        }
        for ended in self.attempts.drain_teardowns() {
            self.push_teardown(ended);
        }
        // A controller paused while it was forwarded over USB comes back after the stream.
        if self.pads.arbitration_due() {
            state_changed = true;
            for why in self.pads.arbitrate(None, false) {
                self.launcher
                    .notify(tr("Controller not connected"), why.message());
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
            let sc26_pointer = self.pads.take_sc26_pointer_events();
            sc26_event = self.launcher_gamepad_allowed()
                && (!sc26_events.is_empty() || !sc26_pointer.is_empty());
            if sc26_event {
                self.rate_page.input(Instant::now());
            }
            self.handle_sc26_launcher_events(&sc26_events);
            self.handle_sc26_launcher_pointer(&sc26_pointer);
        } else {
            self.cancel_sc26_launcher_pointer_buttons();
        }
        // What Nightjar left shared in usbipd-win when it stopped: asked about once at start.
        #[cfg(windows)]
        {
            use nightjar_desktop_media::usb_windows;
            if let Some(count) = usb_windows::take_start_notice() {
                state_changed = true;
                self.launcher
                    .ask_after(Dialog::ConfirmUsbGiveBack { count });
            }
            match usb_windows::take_given_back() {
                Some(Ok(count)) if count > 0 => {
                    state_changed = true;
                    self.launcher
                        .toast(trf("USB devices given back to Windows: {}", &[&count]));
                }
                Some(Err(why)) => {
                    state_changed = true;
                    self.launcher.notify(tr("USB devices"), why);
                }
                _ => {}
            }
        }
        state_changed |= self.usb_launcher_step();
        #[cfg(target_os = "linux")]
        self.apply_renderer_choice();
        #[cfg(any(target_os = "linux", target_os = "tvos"))]
        self.leave_hdr_after_stream();
        #[cfg(windows)]
        {
            state_changed |= self.hdr_switch_step();
            self.apply_graphics_card();
        }
        #[cfg(windows)]
        let hdr_switch_busy = self.hdr_switch.busy();
        #[cfg(not(windows))]
        let hdr_switch_busy = false;
        // Drain screenshot completions that arrived before wait so toasts render immediately.
        state_changed |= self.drain_screenshot_results();
        // The PC, network and decoder workers each push an SDL event.
        // Leave redraws to the UI's own animation deadlines while they run.
        let busy = self.attempts.is_connecting()
            || self.hdr_wait.is_some()
            || hdr_switch_busy
            || self.waking.host().is_some()
            || self.network_test.is_some()
            || self.launcher.remote.running()
            || self.launcher.files.busy()
            || matches!(self.launcher.dialog, Dialog::Pairing { .. })
            || self.identity.is_some()
            || self.autostream.is_some()
            || self
                .launcher
                .pin
                .as_ref()
                .is_some_and(pin_ui::PinLock::busy)
            || self.work.has_active_session();
        // SAFETY: a live window, read on the main thread.
        let flags_before = unsafe { SDL_GetWindowFlags(self.window) };
        let seen = animations_seen(flags_before);
        let shown_before = window_shown(flags_before);
        let repaint_in = seen
            .then(|| {
                let frame =
                    Duration::from_secs_f32(1.0 / display_of(self.window).refresh_hz.max(30.0));
                self.gui.repaint_in(frame)
            })
            .flatten();
        let now = Instant::now();
        let next_host_poll = (!self.attempts.is_connecting())
            .then(|| {
                self.hosts
                    .next_poll_in(now, shown_before, self.waking.host())
            })
            .flatten();
        // SC26 events and async screenshot encodes wake SDL directly via `self.waker`, so neither
        // needs a 16 ms active-poll clamp when the launcher is otherwise idle.
        let timeout = launcher_idle_timeout_ms(LauncherTimeoutInputs {
            renderer_lost: self.is_renderer_lost(),
            state_changed,
            sc26_event,
            busy,
            seen,
            nav_repeat_in: self.nav_repeat.next(now),
            repaint_in,
            next_host_poll,
        });
        let timeout = self.rate_page.limit_wait(now, timeout);
        let timeout = self
            .probe
            .as_ref()
            .map_or(timeout, |probe| timeout.min(ceil_ms(probe.remaining())));
        let timeout = self
            .cli
            .as_ref()
            .and_then(cli::CliLaunch::usb_left)
            .map_or(timeout, |left| timeout.min(ceil_ms(left)));
        let wake_before = LAUNCHER_WAKE_EVENTS.with(Cell::get);
        if self.wait_launcher_events(timeout, seen) {
            state_changed = true;
        }
        let sdl_event = LAUNCHER_WAKE_EVENTS.with(Cell::get) != wake_before;
        if !self.running {
            return;
        }
        // Drain screenshot completions finishing during wait BEFORE `should_run_launcher_ui` and
        // `gui.run()` so completion toasts appear immediately on the very next drawn frame.
        state_changed |= self.drain_screenshot_results();
        // Before a stream this frame may start, which holds the screen itself.
        let transfer = self.launcher.transfer_needs_screen();
        self.screen_awake.apply(Instant::now(), transfer);
        ios_bridge::finish_in_background(transfer);
        // Before anything this frame launches or draws: SDL lost its device (`recover_renderer`).
        // A Work window can be the only one drawing, and the first to notice.
        #[cfg(windows)]
        if self.work.take_present_failed() {
            let device = self.renderer_device();
            self.recovery.lost |= self.recovery.check_launcher_present_failure(true, device);
        }
        #[cfg(any(windows, target_os = "linux"))]
        if self.is_renderer_lost() {
            state_changed = true;
            self.recover_renderer();
        } else {
            self.work.retry_renderers(Instant::now());
        }
        self.follow_steam_overlay();
        self.follow_steam_layout();
        state_changed |= self.repeat_navigation();
        let had_dialog = !matches!(self.launcher.dialog, Dialog::None);
        if let Some(scanned) = ios_bridge::take_qr_scan_result() {
            self.qr_scanned(scanned);
            state_changed = true;
        }
        self.search_step();
        self.top_shelf_step();
        self.take_search_press();
        #[cfg(target_os = "ios")]
        self.open_waiting_shortcut();
        self.open_waiting_link();
        if !had_dialog && !matches!(self.launcher.dialog, Dialog::None) {
            state_changed = true;
        }
        #[cfg(feature = "demo-library")]
        self.demo_steps();
        let test_events: Vec<_> = self
            .network_test
            .as_ref()
            .map(|test| test.events.try_iter().collect())
            .unwrap_or_default();
        if !test_events.is_empty() {
            state_changed = true;
        }
        let calibrate = self
            .network_test
            .as_ref()
            .is_some_and(|test| test.calibrate);
        for event in test_events {
            match event {
                network_test::Event::Progress(stage) => {
                    self.launcher.dialog = Dialog::NetworkTest { stage, calibrate }
                }
                network_test::Event::Done(result) => {
                    let host = self.network_test.take().unwrap().host;
                    match result {
                        // Its result replaces the running test's dialog, as Android's does.
                        Ok(network_test::Outcome::Connection(result, path)) => {
                            self.keep_connection_speed(host, &result, path);
                            self.launcher.ask(Dialog::ConnectionTest { host, result })
                        }
                        // A pace confirmed twice is a notice; one past some loss limits says why in a dialog.
                        Ok(network_test::Outcome::Pace(calibration, _))
                            if calibration.qualified =>
                        {
                            self.launcher
                                .toast(trf("Saved {} Mbps frame pace", &[&calibration.pace_mbps]));
                            if let Some(host) = self.hosts.get_mut(host) {
                                host.record.pace = Some(calibration);
                                self.save_hosts();
                            }
                        }
                        Ok(network_test::Outcome::Pace(calibration, measurement)) => {
                            let text = trf(
                                "Saved {} Mbps frame pace ({}). Packet loss {}%, worst 100 ms loss {}%, missing frame tails {}%. The calibration applies while the network and endpoint link speeds match.",
                                &[
                                    &calibration.pace_mbps,
                                    &if calibration.qualified {
                                        tr("confirmed twice")
                                    } else {
                                        tr("best measured result; some loss limits exceeded")
                                    },
                                    &format!("{:.2}", measurement.loss),
                                    &format!("{:.2}", measurement.worst_window_loss),
                                    &format!("{:.2}", measurement.tail_loss()),
                                ],
                            );
                            if let Some(host) = self.hosts.get_mut(host) {
                                host.record.pace = Some(calibration);
                                self.save_hosts();
                            }
                            self.launcher.notify(tr("PyroWave calibration"), text);
                        }
                        Err(error) => self
                            .launcher
                            .toast(trf("Network test failed: {}", &[&error])),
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
            if self.launcher.network.unmetered_path != network.unmetered_path {
                self.rate_page.interrupt();
            }
            self.launcher.network = network;
        }
        // A start's decoder checks, run on a worker since the last frame.
        self.probe_step();
        if let Some(receiver) = &self.network_query
            && let Ok(network) = receiver.try_recv()
        {
            state_changed = true;
            if self.launcher.network.unmetered_path != network.unmetered_path {
                self.rate_page.interrupt();
            }
            self.launcher.network = network;
            self.network_query = None;
            if let Some((host, app, resume, kind)) = self.network_launch.take() {
                self.launch_ready(host, app, resume, kind);
            }
        }
        state_changed |= self.backup_step();
        if let Some((export, receiver)) = &self.shortcut_file
            && let Ok(result) = receiver.try_recv()
        {
            state_changed = true;
            let export = *export;
            self.shortcut_file = None;
            match result {
                Ok(Some(path)) if export => {
                    match std::fs::write(&path, self.launcher.shortcuts.encode()) {
                        Ok(()) => {
                            self.launcher.toast(tr("Shortcuts exported"));
                            // Saved in Nightjar's own folder there: offer to pass it on.
                            #[cfg(target_os = "ios")]
                            ios_bridge::share_file(std::ptr::null_mut(), &path);
                        }
                        Err(e) => self
                            .launcher
                            .message(tr("Could not export shortcuts"), e.to_string()),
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
        state_changed |= self.poll_moonlight();
        state_changed |= self.poll_pictures();
        if let Some((title, result)) = self
            .game_shortcut
            .as_ref()
            .and_then(|made| Some((made.title.clone(), made.answer.try_recv().ok()?)))
        {
            state_changed = true;
            self.game_shortcut = None;
            match result {
                Ok(true) if cfg!(windows) => self
                    .launcher
                    .toast(trf("The shortcut to {} is on your desktop.", &[&title])),
                Ok(true) => self
                    .launcher
                    .toast(trf("{} is in your app menu now.", &[&title])),
                Ok(false) => {}
                Err(why) => self
                    .launcher
                    .notify(tr("Could not create the shortcut"), why),
            }
        }
        if let Some(result) = self
            .latency_csv_file
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        {
            state_changed = true;
            self.latency_csv_file = None;
            let kept = self
                .store
                .dir()
                .join("statistics")
                .join(stream::LATENCY_CSV);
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
        if let Some(result) = self
            .color_lut_file
            .as_ref()
            .and_then(|(_, _, _, receiver)| receiver.try_recv().ok())
            && let Some((kind, display_id, display_name, _)) = self.color_lut_file.take()
        {
            state_changed = true;
            match result {
                Ok(None) => {}
                Ok(Some(path)) => match self.store.import_color_lut(
                    &display_id,
                    &display_name,
                    kind,
                    &path,
                    &mut self.launcher.color_lut_store,
                ) {
                    Ok(slot) => {
                        self.launcher.color_lut_error = None;
                        self.sync_color_lut_status();
                        self.launcher.toast(trf(
                            "Imported 3D LUT {} ({}×{}×{}).",
                            &[&slot.label, &slot.size, &slot.size, &slot.size],
                        ));
                    }
                    Err(err) => {
                        self.launcher.color_lut_error = Some(err);
                    }
                },
                Err(err) => {
                    self.launcher.color_lut_error = Some(err);
                }
            }
        }
        if let Some(offers) = self
            .power_probe
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok())
        {
            state_changed = true;
            self.launcher.power = offers;
            self.power_probe = None;
        }
        if let Some((offer, result)) = self
            .power_request
            .as_ref()
            .and_then(|(offer, receiver)| receiver.try_recv().ok().map(|r| (*offer, r)))
        {
            state_changed = true;
            self.power_request = None;
            if let Err(why) = result {
                eprintln!("nightjar: {:?} failed: {why}", offer.action);
                self.launcher.notify(tr(offer.action.failed()), why);
            }
        }
        if let Some(result) = self
            .folder_pick
            .as_ref()
            .and_then(|(_, receiver)| receiver.try_recv().ok())
            && let Some((pick, _)) = self.folder_pick.take()
            && let Some((title, body)) =
                finish_folder_pick(&mut self.launcher.folders, pick, result)
        {
            state_changed = true;
            self.launcher.message(title, body);
        }
        if let Some(receiver) = &self.identity
            && let Ok(result) = receiver.try_recv()
        {
            state_changed = true;
            self.identity = None;
            match result {
                Ok(made) => {
                    let identity = self.keep_first_identity(made);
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
        self.tip_step();
        // SAFETY: SDL window flags are read on the launcher thread.
        let flags = unsafe { SDL_GetWindowFlags(self.window) };
        let visible = if cfg!(any(target_os = "ios", target_os = "tvos")) {
            window_shown(flags) && flags & SDL_WINDOW_OCCLUDED == 0
        } else {
            animations_seen(flags) && controllers_focused(flags)
        };
        let idle = visible
            && self.launcher_idle_for_question()
            && matches!(self.launcher.dialog, Dialog::None)
            && self.network_test.is_none()
            && self.link_page.is_none()
            && !self.stick_nav.any_held()
            && !sc26_event
            && !self.gui.ctx.input(|i| i.pointer.any_down());
        self.check_rate_when_idle(idle);
        if had_pending_end && self.pending_end.is_none() {
            state_changed = true;
        }
        self.save_host_caches();
        // The poll after a stream can merge the PC its card names into another entry.
        if let Dialog::ConnectFailed { launch, .. } = &mut self.launcher.dialog {
            launch.host_id = self.hosts.canonical_id(launch.host_id);
        }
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
                        (Err(error), _) => {
                            eprintln!("nightjar: opening an invite failed: {error}");
                            let failure = nightjar_core::internet::path_failure(&error);
                            self.launcher.notify(
                                tr("Could not join over the internet"),
                                crate::hosts::invite_error(&error, failure),
                            );
                        }
                    }
                }
                HostEvent::Paired { id, result, .. } => {
                    let id = self.hosts.canonical_id(id);
                    if result.is_ok() {
                        self.paired_again(id);
                    }
                    if let Dialog::Pairing { host, .. } = &mut self.launcher.dialog
                        && self.hosts.canonical_id(*host) == id
                    {
                        *host = id;
                    }
                    // The first pairing on this install: the PC's page says that everything is ready.
                    if result.is_ok()
                        && self
                            .launcher
                            .offer_setup_card(id, self.hosts.paired_with(id))
                        && let Err(e) = self.store.save_settings(&self.launcher.settings)
                    {
                        eprintln!("nightjar: saving settings failed: {e}");
                    }
                    if self.launcher.pairing_finished(id, result.map(|_| ())) {
                        self.save_hosts();
                        self.hosts.load_apps(id);
                        self.launcher.open(Screen::Apps(id));
                    }
                }
                HostEvent::Quit { id, result } => self.quit_answered(id, result),
                // A packet that could not be sent at all (no network, no route) ends the wait.
                // Only the running wake ends: a send of a cancelled one may fail after a new one began.
                HostEvent::Wake {
                    id,
                    run,
                    result: Err(e),
                } => {
                    if self.waking.failed(id, run) {
                        self.away_wake.clear();
                        self.launcher.toast(trf("Could not wake the PC: {}", &[&e]));
                    }
                }
                HostEvent::WakeProgress { id, run, status } => {
                    if self.away_wake.active
                        && self
                            .waking
                            .current()
                            .is_some_and(|w| w.host == id && w.run == run)
                    {
                        self.away_wake.status = status;
                    }
                }
                HostEvent::WakeRelayDone {
                    id,
                    run,
                    name,
                    outcome,
                    relays,
                } => {
                    let mut ctx = super::WakeContext {
                        hosts: &mut self.hosts,
                        waking: &mut self.waking,
                        away: &mut self.away_wake,
                        launcher: &mut self.launcher,
                    };
                    super::on_wake_relay_done_at(
                        &mut ctx,
                        id,
                        run,
                        &name,
                        outcome,
                        &relays,
                        Instant::now(),
                    );
                }
                HostEvent::Sleep {
                    id,
                    ask,
                    name,
                    confirmed,
                    both,
                    result,
                } => {
                    let local_offer = both.then(|| self.launcher.local_sleep_offer()).flatten();
                    let local_step = hosts::sleep_both_local_step(
                        confirmed && both,
                        &result,
                        local_offer,
                        self.power_request.is_some(),
                        |offer| self.request_local_power(offer),
                    );
                    let ui_result = result.map(|s| s.into_ui(&mut self.pending_power_handed, ask));
                    match local_step {
                        Some(step) => {
                            self.launcher.sleep_both_answered(
                                id,
                                ask,
                                &name,
                                ui_result,
                                matches!(step, Ok(true)),
                            );
                            if let Err(why) = step {
                                self.launcher.notify(
                                    tr(nightjar_desktop_config::power_types::PowerAction::Sleep
                                        .failed()),
                                    why,
                                );
                            }
                        }
                        None => {
                            self.launcher
                                .sleep_answered(id, ask, &name, confirmed, ui_result);
                        }
                    }
                }
                HostEvent::PcPower {
                    id,
                    ask,
                    name,
                    action,
                    confirmed,
                    result,
                } => self.launcher.pc_power_answered(
                    id,
                    ask,
                    &name,
                    action,
                    confirmed,
                    result.map(|s| s.into_ui(&mut self.pending_power_handed, ask)),
                ),
                HostEvent::HostUpdate { id, name, result } => {
                    self.launcher.update_answered(id, &name, result)
                }
                HostEvent::UsbSetup { id, name, result } => {
                    self.launcher.usb_setup_answered(id, &name, result)
                }
                HostEvent::PairingAnswer {
                    id,
                    request,
                    name,
                    denied,
                    result,
                } => self
                    .launcher
                    .pairing_answered(id, &request, &name, denied, result),
                HostEvent::Unpaired { id, result } => {
                    if crate::hosts::now_unpaired(&result) {
                        self.work.teardown_host_session(
                            id,
                            Some(nightjar_policy::workstation::LossReason::Revoked),
                        );
                        self.work.sync_launcher_attachment(&mut self.launcher);
                        self.forget_library(id);
                    }
                    if let Err(e) = result {
                        let title = if e == crate::hosts::UNPAIR_HERE_ONLY {
                            tr("Unpaired on this device")
                        } else {
                            tr("Could not unpair")
                        };
                        self.launcher.notify(title, e);
                    }
                }
                HostEvent::Session {
                    action,
                    result: Err(e),
                    ..
                } => {
                    let title = match action {
                        ActionId::CloseGame => tr("Could not quit the game"),
                        ActionId::End => tr("Could not end the session"),
                        _ => tr("The session action failed"),
                    };
                    self.launcher.notify(title, e);
                }
                HostEvent::GameUpdate {
                    store,
                    title,
                    result,
                    ..
                } => match result {
                    Ok(true) => self
                        .launcher
                        .toast(nightjar_desktop_ui::console::update_asked(&store, &title)),
                    // Up to date or updating by now: the line on the page says so.
                    Ok(false) => {}
                    Err(e) => self.launcher.notify(tr("Could not update the game"), e),
                },
                // Nothing changed on the PC: the game keeps running and the prompt says why not. No
                // stream follows to use the PIN's grant.
                HostEvent::ContinueHere { result: Err(e), .. } => {
                    self.forget_pin_grant();
                    self.launcher.notify(tr("Could not continue here"), e);
                }
                HostEvent::ContinueHere {
                    id,
                    app,
                    result: Ok(()),
                } => self.launch(id, app, true, LaunchKind::Stream, LaunchFrom::Launcher),
                HostEvent::SelectRead {
                    token,
                    id,
                    app,
                    resume,
                    too,
                    read,
                } if self.select_read.answered(token, id, app) => {
                    self.handle_select_read(id, app, resume, too, read);
                }
                HostEvent::StreamMoved {
                    id,
                    app,
                    device: Some(device),
                } if self.streaming.is_none() && !self.launch_pending() => {
                    eprintln!("nightjar: the stream moved to {device:?}");
                    self.show_moved(id, app, device);
                }
                HostEvent::MoveWatched {
                    id,
                    app,
                    token,
                    read,
                } => self.handle_move_watched(id, app, token, read),
                HostEvent::HubSync { id, engine, .. } => {
                    if let Some(conflict) = engine.conflict
                        && matches!(self.launcher.dialog, Dialog::None)
                    {
                        self.launcher.dialog = Dialog::HubConflict {
                            host: id,
                            conflict: Box::new(conflict),
                        };
                    }
                }
                HostEvent::Action { result: Err(e), .. } => {
                    self.launcher.notify(tr("The PC action failed"), e)
                }
                HostEvent::Workstation { id, reply, .. } => {
                    self.work
                        .handle_event(id, reply, &mut self.launcher, &mut self.hosts);
                    state_changed = true;
                }
                _ => {}
            }
        }
        let teardown_pending = self.teardowns_busy();
        self.work
            .set_stream_audio_suppressed(ui_feedback::launcher_audio_suppressed(
                self.streaming.is_some(),
                self.attempts.is_busy(),
                teardown_pending,
            ));
        let ui_feedback = &mut self.ui_feedback;
        let work_state_changed =
            self.work
                .poll_runtime_with_launcher_suspending(&mut self.launcher, &mut || {
                    if ui_feedback::ISOLATE_WORK_AUDIO {
                        ui_feedback.suspend_for_stream();
                    }
                });
        if work_state_changed {
            state_changed = true;
        }
        if self.work.has_active_session() {
            self.work.sync_local_agent_hud(
                self.mcp_bridge
                    .as_ref()
                    .map(mcp_bridge::McpBridge::hud_snapshot),
            );
            if self.work.poll_remote_agent(&mut self.launcher, &self.hosts) {
                self.window_changed = true;
                self.gui.ctx.request_repaint();
            }
        }
        let orientation = self.launcher.settings.stream_orientation;
        if drain_work_intents(&mut self.work, &mut self.launcher, &mut self.hosts, || {
            stream_display_of(self.window, orientation)
        }) {
            self.window_changed = true;
            self.gui.ctx.request_repaint();
        }
        // Work surfaces are independent SDL windows: render them even when the
        // launcher window is minimized or hidden, while their media is pumped.
        if self.work.has_active_session() {
            if self.work.needs_surface_render() {
                self.work.render_surfaces();
            }
            self.drain_work_agent_action();
        } else if work_state_changed
            && self
                .work
                .sync_post_teardown_ui(&mut self.launcher, &mut self.hosts)
        {
            self.window_changed = true;
            self.gui.ctx.request_repaint();
            state_changed = true;
        }
        // A launch without a network query in flight is waiting for its app list (see
        // `launch_ready`); it goes on once the list is no longer loading.
        if self.network_query.is_none()
            && let Some((host, app, resume, kind)) = self.network_launch
            && !matches!(self.hosts.get(host).map(|h| &h.apps), Some(Apps::Loading))
        {
            self.network_launch = None;
            self.launch_ready(host, app, resume, kind);
        }
        self.wake_step();
        let had_replace = self.pending_replace.is_some();
        self.replace_step();
        self.split_home_step();
        if !self.stream_holds_renderer() && !self.stream_comes() {
            self.lock_watch.stop();
        }
        if had_replace && self.pending_replace.is_none() {
            state_changed = true;
        }
        state_changed |= self.pair_added_step();
        state_changed |= self.take_over_step();
        self.autostream_step();
        self.check_library_decoders();
        self.link_step();
        self.cli_step();
        let had_second_screen = self.second_screen.is_some();
        self.second_screen_step();
        if had_second_screen != self.second_screen.is_some() {
            state_changed = true;
        }
        #[cfg(target_os = "macos")]
        if input_monitoring::pending()
            && self.gui.window_focused()
            && matches!(self.launcher.dialog, Dialog::None)
            && matches!(
                self.launcher.screen,
                Screen::Home | Screen::Hosts | Screen::Apps(_) | Screen::Controllers
            )
            && self.launcher_idle_for_question()
        {
            state_changed |=
                offer_input_monitoring_help(&mut self.launcher, input_monitoring::take_action);
        }
        if self.launcher.settings.balanced_pacing_notice && self.launcher_idle_for_question() {
            state_changed |= self.launcher.ask_balanced_pacing();
        }
        let was_streaming = self.streaming.is_some();
        state_changed |= self.poll_attempt();
        // A stream began: its first frame is the stream's, not the launcher's.
        if !was_streaming && self.streaming.is_some() {
            return;
        }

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
        let controller_test = self.launcher.controllers_captured();
        let busy_or_animating = busy
            || self.screenshot_requested
            || self.latency_bench.timing()
            || cfg!(feature = "demo-library");
        let gui_input_pending = self.gui.input_pending();
        ui_feedback::window_visibility(&mut self.ui_feedback, shown_now);
        if !shown_now {
            if sdl_event || sc26_event || state_changed || busy_or_animating || gui_input_pending {
                self.window_changed = true;
            }
            return;
        }
        let once_per_refresh = cfg!(any(target_os = "ios", target_os = "tvos"));
        // Use the same UIKit snapshot for pacing and layout during a screen change.
        let window = self.window;
        let ios_info =
            std::cell::LazyCell::new(|| ios_bridge::display_info(ios_bridge::uikit_window(window)));
        let repaint_due = animations_seen_now && {
            let display = startup::display_of_with_info(self.window, *ios_info);
            let frame = Duration::from_secs_f32(1.0 / display.refresh_hz.max(30.0));
            self.gui
                .repaint_in(frame)
                .is_some_and(|wait| repaint_is_due(wait, frame, once_per_refresh))
        };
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
        #[cfg(target_os = "ios")]
        LAUNCHER_DREW.with(|drew| drew.set(Some(Instant::now())));

        let launch_notice = self.steamos_vrr_overlay_note.clone();
        self.launcher.reconnecting = self
            .attempts
            .current()
            .is_some_and(|c| c.plan().recovery.is_some());
        let connecting = self
            .attempts
            .current()
            .map(|c| ConnectingView {
                app: c.app_name.clone(),
                host: c.host_name.clone(),
                stage: c.stage.clone(),
                host_id: c.host_id,
                app_id: c.plan().app.id,
                notice: launch_notice.clone(),
                hint: self.connecting_hint(c),
            })
            .or_else(|| {
                self.probe.as_ref().and_then(|probe| {
                    let (host, app, ..) = probe.launch()?;
                    let pc = self.hosts.get(host);
                    Some(ConnectingView {
                        app: pc
                            .and_then(|h| app_name_of(h, app))
                            .unwrap_or_else(|| probe.app_name().to_owned()),
                        host: pc.map_or(String::new(), |h| h.display_name().to_owned()),
                        stage: strings::en("Connecting").into(),
                        host_id: host,
                        app_id: app,
                        notice: launch_notice.clone(),
                        // The PC's and game's own button combination is known with the plan.
                        hint: None,
                    })
                })
            })
            .or_else(|| {
                self.select_read
                    .target()
                    .or_else(|| self.network_launch.map(|(host, app, ..)| (host, app)))
                    .map(|(host, app)| {
                        let pc = self.hosts.get(host);
                        ConnectingView {
                            app: pc
                                .and_then(|h| app_name_of(h, app))
                                .unwrap_or_else(|| tr("Starting stream").into()),
                            host: pc.map_or(String::new(), |h| h.display_name().to_owned()),
                            stage: if self.select_read.target().is_some() {
                                strings::en("Checking your paired PC…")
                            } else if self.network_query.is_none()
                                && pc.is_some_and(|h| matches!(h.apps, Apps::Loading))
                            {
                                strings::en("Loading the games…")
                            } else if self.screen_hdr_coming() {
                                strings::en("Turning on this screen’s HDR")
                            } else {
                                strings::en("Connecting")
                            }
                            .into(),
                            host_id: host,
                            app_id: app,
                            notice: launch_notice,
                            hint: None,
                        }
                    })
            });
        let waking = self
            .waking
            .host()
            .and_then(|id| self.hosts.get(id))
            .map(|h| ui::WakingView {
                host: h.display_name().to_owned(),
                status: if self.away_wake.active {
                    self.away_wake.status.clone()
                } else {
                    String::new()
                },
            });
        #[cfg(feature = "demo-library")]
        let demo_scrolling = self.demo_scrolling();
        self.sync_settings_display(false);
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
        // Resolve the current window display BEFORE drawing modals or emitting LUT commands so
        // mutations never race across monitor moves, and clear unknown displays immediately.
        match screen_of(self.window) {
            Some(screen) => {
                if self.launcher.current_display_id != screen.id
                    || self.launcher.current_display_name != screen.name
                {
                    self.launcher.current_display_id = screen.id.clone();
                    self.launcher.current_display_name = screen.name.clone();
                    self.launcher.profiles.screen = Some(screen);
                    #[cfg(target_os = "linux")]
                    crate::startup::refresh_linux_vrr_support(self.window, &mut self.launcher);
                    #[cfg(target_os = "macos")]
                    crate::startup::refresh_mac_vrr_support(self.window, &mut self.launcher);
                    self.sync_color_lut_status();
                }
            }
            None => {
                if !self.launcher.current_display_id.is_empty()
                    || !self.launcher.current_display_name.is_empty()
                {
                    self.launcher.current_display_id.clear();
                    self.launcher.current_display_name.clear();
                    self.launcher.profiles.screen = None;
                    self.sync_color_lut_status();
                }
            }
        }
        if matches!(self.launcher.dialog, Dialog::ColorLut) {
            self.sync_color_lut_status();
        }
        let hosts_view = self.hosts.ui_view();
        self.usb_ask(&hosts_view);
        let mut commands = Vec::new();
        let previous_screen = self.launcher.screen;
        if self.streaming.is_none() && !self.stream_comes() {
            let host = match previous_screen {
                Screen::Apps(id)
                | Screen::HostDetails(id)
                | Screen::HostSettings(id)
                | Screen::Game { host: id, .. } => self.hosts.get(id),
                Screen::Home | Screen::Hosts => {
                    // A shared page has no destination of its own. Keep
                    // navigation available to a parent stream or if several
                    // PCs are paired and the player could choose another.
                    static NESTED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
                        std::env::var_os("SUNSHINE_APP_ID").is_some()
                            && std::env::var_os("SUNSHINE_CLIENT_GCMAP").is_some()
                    });
                    let mut paired = self.hosts.list.iter().filter(|h| h.paired());
                    paired
                        .next()
                        .filter(|_| !*NESTED && paired.next().is_none())
                }
                _ => None,
            };
            self.pads.launcher_host(host.and_then(|host| {
                nightjar_desktop_media::network::controller_address(
                    host.connect_address(),
                    host.info.as_ref().and_then(|i| i.connected_peer),
                )
            }));
            self.pads.back_in_launcher();
        }
        let launcher = &mut self.launcher;
        if self.open_play.run.is_none()
            && connecting.is_none()
            && waking.is_none()
            && crate::open_play::shows_launcher(
                self.cli.as_ref().is_some_and(|cli| cli.waits()),
                self.autostream.is_some(),
            )
        {
            launcher.returned_to_launcher();
        }
        let mut pads_view = self.pads.view();
        if let Some((stream, _)) = &self.streaming {
            pads_view.stream_players = Some(if stream.can_change_players() {
                self.pads.player_rows()
            } else {
                Vec::new()
            });
            #[cfg(target_os = "linux")]
            {
                launcher.sound_quality_status = stream.sound_quality_status();
            }
        } else {
            #[cfg(target_os = "linux")]
            {
                launcher.sound_quality_status = None;
            }
        }
        let rumble_map = self.pads.rumble_support_map();
        if launcher.pad_rumble_support != rumble_map {
            launcher.pad_rumble_support = rumble_map;
        }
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
        let mobile = startup::mobile_context_with_info(
            self.window,
            self.gui.ctx.zoom_factor(),
            *ios_info,
            Some(launcher.settings.duo_rail_right),
        );
        launcher.set_pointer_context(&self.gui.ctx, mobile);
        ui::feedback_hook::set_sounds_enabled(&self.gui.ctx, launcher.settings.ui_sounds);
        self.gui.apply_launcher_nav(launcher);
        // The same as the gate above, which drops the frames a fade would ask for.
        nightjar_desktop_ui::gui::set_unseen(&self.gui.ctx, !animations_seen_now);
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
        let teardown_pending = self.teardowns_busy();
        let stream_active = ui_feedback::launcher_audio_suppressed(
            self.streaming.is_some(),
            self.attempts.is_busy(),
            teardown_pending,
        );
        let launching_stream = commands.iter().any(|cmd| {
            matches!(
                cmd,
                Command::Launch { .. }
                    | Command::LaunchUnasked { .. }
                    | Command::LaunchInputOnly { .. }
                    | Command::ConfirmReplace
                    | Command::PauseAndPlay
            )
        });
        let work_audio_suppresses = ui_feedback::work_audio_suppresses_interface_sounds(
            ui_feedback::ISOLATE_WORK_AUDIO,
            self.work.playback_audio_active(),
        );
        let sounds_enabled =
            self.launcher.settings.ui_sounds && !launching_stream && !work_audio_suppresses;
        let feedback_batch = ui::feedback_hook::drain(&self.gui.ctx);
        #[cfg(target_os = "ios")]
        let sounds_enabled = sounds_enabled
            && (!feedback_batch.iter().any(|item| item.sound.is_some())
                || !ios_bridge::secondary_audio_silenced());
        let pad_rumble_ok = !self.launcher.settings.rumble_feel.is_off()
            && matches!(
                self.launcher.input_source,
                crate::input_source::InputSource::Pad(_)
            );
        self.ui_feedback.play_batch(
            &feedback_batch,
            stream_active,
            sounds_enabled,
            pad_rumble_ok,
        );
        if !stream_active
            && !self.launcher.settings.rumble_feel.is_off()
            && ui::safe_area::mobile_context(&self.gui.ctx).finger
            && let Some(style) = ui_feedback::touch_style(&feedback_batch)
        {
            ios_bridge::tap_haptic(style);
        }
        self.sync_settings_display(false);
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
            let rescaled =
                sdl::launcher_white(renderer, self.streaming.is_none() && !was_calibrating);
            #[cfg(not(target_os = "linux"))]
            let rescaled = false;
            // The latency benchmark's frames each reach the screen, paced by V-Sync, as Android's
            // Choreographer frames are.
            let must_draw = std::mem::take(&mut self.window_changed)
                || self.screenshot_requested
                || rescaled
                || self.latency_bench.timing()
                || was_calibrating;
            // A screenshot or capture reads the frame back, and so does live glass's timed chain: the
            // frame stays in the GPU renderer's back buffer.
            #[cfg(feature = "demo-library")]
            let read_back =
                self.screenshot_requested || self.demo_capture_pending() || self.gui.glass_timing();
            #[cfg(not(feature = "demo-library"))]
            let read_back = self.screenshot_requested || self.gui.glass_timing();
            sdl::read_back_frames(renderer, read_back);
            let pattern = was_calibrating.then(|| self.launcher.hdr_calibration.pattern());
            let hdr_white_nits = self.launcher.settings.hdr_white_nits;
            let painter = &mut self.hdr_cal_painter;
            // SAFETY: drawing on the live renderer.
            let drew = self.gui.paint_if_changed(renderer, output, must_draw, || {
                if let Some(pattern) = &pattern {
                    painter.paint(renderer, pattern, hdr_white_nits);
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
                self.capture_pending_screenshot("launcher");
                // SAFETY: a live renderer.
                present_failed = !unsafe { SDL_RenderPresent(self.renderer) };
                if !present_failed {
                    self.latency_bench.presented(session_now_ns());
                    self.launcher.latency_bench = self.latency_bench.state();
                }
                static FIRST_FRAME_SAID: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if let Some(line) =
                    first_frame_line(&FIRST_FRAME_SAID, LAUNCH.get().map(|at| at.elapsed()))
                {
                    eprintln!("{line}");
                }
            }
            // Recover a lost Windows D3D11 device before a command launches on it.
            self.recover_after_launcher_present(present_failed);
        }
        for command in commands {
            if !self.link_keeps_quiet(&command) {
                self.command(command);
            }
        }
        if let Screen::Apps(id) = previous_screen
            && previous_screen != self.launcher.screen
            && self.network_launch.is_none()
            && let Some(host) = self.hosts.get_mut(id)
            && matches!(host.apps, Apps::Loading)
        {
            host.library_reads.cancel();
            host.apps = Apps::NotLoaded;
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
        if swapchain_switched
            || was_calibrating != calibrating_after
            || was_calibrating != now_calibrating
        {
            self.window_changed = true;
            self.gui.ctx.request_repaint();
        }
    }

    /// Refreshes the active display's missing-asset flags and renderer support note for the
    /// Color LUT modal.
    pub(crate) fn sync_color_lut_status(&mut self) {
        let entry = self
            .launcher
            .color_lut_store
            .resolve_display(&self.launcher.current_display_id)
            .map(|(e, _, _)| e);
        let sdr_missing = entry
            .and_then(|e| e.sdr.as_ref())
            .is_some_and(|slot| !self.store.color_lut_asset_exists(&slot.file_id));
        let hdr_missing = entry
            .and_then(|e| e.hdr.as_ref())
            .is_some_and(|slot| !self.store.color_lut_asset_exists(&slot.file_id));
        self.launcher.color_lut_missing_assets = (sdr_missing, hdr_missing);

        #[cfg(target_os = "linux")]
        {
            let renderer_name = sdl::renderer_name(self.renderer);
            self.launcher.color_lut_renderer_note = if self.launcher.settings.renderer
                == config::Renderer::OpenGl
            {
                Some(tr("3D LUT color calibration needs the GPU renderer.").to_owned())
            } else if kms::active() && !stream::lut::can_apply_lut_on_renderer(&renderer_name) {
                Some(
                    tr("3D LUT color calibration requires the GPU renderer and is unavailable on KMS video planes.")
                        .to_owned(),
                )
            } else {
                None
            };
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        {
            self.launcher.color_lut_renderer_note = if self.launcher.settings.upscaling
                == config::Upscaling::MetalFx
            {
                Some(
                        tr("3D LUT color calibration requires the GPU renderer and is inactive while MetalFX upscaling is selected.")
                            .to_owned(),
                    )
            } else {
                None
            };
        }
        #[cfg(windows)]
        {
            let renderer_name = sdl::renderer_name(self.renderer);
            self.launcher.color_lut_renderer_note =
                if stream::lut::can_apply_lut_on_renderer(&renderer_name) {
                    None
                } else {
                    Some(
                        tr("3D LUT color calibration requires the GPU or Direct3D 11 renderer.")
                            .to_owned(),
                    )
                };
        }
    }
}

/// Routes drained SC26 trackpad pointer events locally against the launcher's `gui`, reusing
/// the same off-screen non-clicking cancellation and held-button tracking as in-stream overlays
/// (`nightjar#418`).
pub(crate) fn route_sc26_launcher_pointer(
    events: &[nightjar_desktop_media::steam_controller_2026::Sc26PointerEvent],
    route_local: bool,
    scale: Scale,
    gui: &mut Gui,
    apply_event: impl FnMut(
        nightjar_desktop_media::steam_controller_2026::Sc26PointerEvent,
        (f32, f32),
    ) -> Option<
        nightjar_desktop_media::steam_controller_2026::Sc26MenuMouseAction,
    >,
) -> Sc26StreamPointerOutcome {
    route_sc26_pointer_with(
        events,
        route_local && gui.window_focused(),
        scale,
        gui,
        apply_event,
        synth_sc26_mouse_motion,
        synth_sc26_mouse_button,
    )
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
    let Some(at) = folders.state_for(host).map(|open| open.place.clone()) else {
        return;
    };
    if slot.is_some() {
        folders.transfer_refused(
            host,
            tr("A file dialog is already open. Finish it first.").to_owned(),
        );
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
        FolderPick::Download {
            host,
            at,
            name,
            size,
        } => folders.download(host, &at, &name, size, chosen),
        FolderPick::Upload { host, at } => folders.upload(host, &at, chosen),
    };
    (!taken).then(|| {
        (
            tr("Transfer not started").to_owned(),
            tr("The shared folders were closed while the file dialog was open. Open them again to transfer the file.").to_owned(),
        )
    })
}

#[cfg(all(test, target_os = "macos"))]
mod input_monitoring_tests;

#[cfg(test)]
mod focus_tests;

#[cfg(test)]
mod decoder_cache_tests {
    use super::*;

    #[test]
    fn decoder_cache_expires_on_display_or_device_change_only() {
        for event in [
            SDL_EVENT_WINDOW_DISPLAY_CHANGED,
            SDL_EVENT_WINDOW_HDR_STATE_CHANGED,
            SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED,
            SDL_EVENT_DISPLAY_ADDED,
            SDL_EVENT_DISPLAY_REMOVED,
            SDL_EVENT_RENDER_DEVICE_LOST,
            SDL_EVENT_RENDER_DEVICE_RESET,
        ] {
            assert!(invalidates_decoder_checks(event));
        }
        assert!(!invalidates_decoder_checks(SDL_EVENT_WINDOW_FOCUS_GAINED));
        assert!(!invalidates_decoder_checks(SDL_EVENT_MOUSE_MOTION));
    }
}

#[cfg(test)]
mod idle_gate_tests {
    use super::{LauncherUiGate, repaint_is_due, should_run_launcher_ui};
    use std::time::Duration;

    #[test]
    fn a_coasting_page_is_drawn_at_every_refresh() {
        let frame = Duration::from_micros(8_333);
        let early = Duration::from_micros(400);
        assert!(repaint_is_due(early, frame, true));
        assert!(repaint_is_due(Duration::ZERO, frame, true));
        assert!(
            !repaint_is_due(Duration::from_millis(50), frame, true),
            "a later pass still waits"
        );
        assert!(
            !repaint_is_due(early, frame, false),
            "a computer keeps its pace"
        );
    }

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
        assert!(should_run_launcher_ui(LauncherUiGate {
            has_drawn_once: false,
            ..IDLE_FOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            has_drawn_once: false,
            ..IDLE_UNFOCUSED
        }));

        // Focused visible window wakes on both real updates and continuous animations.
        assert!(should_run_launcher_ui(LauncherUiGate {
            sdl_event: true,
            ..IDLE_FOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            sc26_event: true,
            ..IDLE_FOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            state_changed: true,
            ..IDLE_FOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            window_changed: true,
            ..IDLE_FOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            gui_input_pending: true,
            ..IDLE_FOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            busy_or_animating: true,
            ..IDLE_FOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            repaint_due: true,
            ..IDLE_FOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            controller_test: true,
            ..IDLE_FOCUSED
        }));
    }

    #[test]
    fn launcher_ui_gate_paints_unfocused_visible_window_on_real_updates_only() {
        // Visible unfocused windows MUST still paint on real updates (never freeze!).
        assert!(should_run_launcher_ui(LauncherUiGate {
            has_drawn_once: false,
            ..IDLE_UNFOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            sdl_event: true,
            ..IDLE_UNFOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            sc26_event: true,
            ..IDLE_UNFOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            state_changed: true,
            ..IDLE_UNFOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            window_changed: true,
            ..IDLE_UNFOCUSED
        }));
        assert!(should_run_launcher_ui(LauncherUiGate {
            gui_input_pending: true,
            ..IDLE_UNFOCUSED
        }));

        // Continuous animation ticks are suppressed when unfocused (`animations_seen == false`).
        assert!(!should_run_launcher_ui(LauncherUiGate {
            busy_or_animating: true,
            ..IDLE_UNFOCUSED
        }));
        assert!(!should_run_launcher_ui(LauncherUiGate {
            repaint_due: true,
            ..IDLE_UNFOCUSED
        }));
        assert!(!should_run_launcher_ui(LauncherUiGate {
            controller_test: true,
            ..IDLE_UNFOCUSED
        }));
    }

    #[test]
    fn launcher_idle_timeout_relaxes_when_hidden_or_sc26_disabled_and_wakes_on_screenshot() {
        use super::{
            LAUNCHER_ACTIVE_POLL_MS, LAUNCHER_IDLE_HIDDEN_MS, LAUNCHER_IDLE_VISIBLE_MS,
            LauncherTimeoutInputs, launcher_idle_timeout_ms,
        };
        use std::time::Duration;

        let base = LauncherTimeoutInputs::default();
        assert_eq!(launcher_idle_timeout_ms(base), LAUNCHER_IDLE_HIDDEN_MS);
        assert_eq!(
            launcher_idle_timeout_ms(LauncherTimeoutInputs { seen: true, ..base }),
            LAUNCHER_IDLE_VISIBLE_MS
        );
        // Active work clamps to 16 ms; SC26 events and screenshot completions wake via waker -> 0 ms.
        assert_eq!(
            launcher_idle_timeout_ms(LauncherTimeoutInputs {
                seen: true,
                busy: true,
                ..base
            }),
            LAUNCHER_ACTIVE_POLL_MS
        );
        assert_eq!(
            launcher_idle_timeout_ms(LauncherTimeoutInputs {
                seen: true,
                sc26_event: true,
                ..base
            }),
            0
        );
        // Host recheck/wake timer clamps the 5 s minimized budget.
        assert_eq!(
            launcher_idle_timeout_ms(LauncherTimeoutInputs {
                next_host_poll: Some(Duration::from_millis(900)),
                ..base
            }),
            900
        );
        assert_eq!(
            launcher_idle_timeout_ms(LauncherTimeoutInputs {
                state_changed: true,
                ..base
            }),
            0
        );
    }

    #[test]
    fn screenshot_results_drain_before_draw_and_produce_toast_without_extra_interaction() {
        use super::{LauncherTimeoutInputs, launcher_idle_timeout_ms};
        let mut toasts = Vec::new();
        let changed = super::helpers::apply_screenshot_results(
            vec![Ok(std::path::PathBuf::from("/tmp/nightjar-test.png"))],
            &mut |toast| toasts.push(toast),
        );
        assert!(changed);
        assert_eq!(toasts.len(), 1);
        assert!(toasts[0].contains("nightjar-test.png"));
        // Draining completion sets `state_changed = true`, yielding immediate 0 ms draw timeout.
        assert_eq!(
            launcher_idle_timeout_ms(LauncherTimeoutInputs {
                state_changed: changed,
                ..LauncherTimeoutInputs::default()
            }),
            0
        );
    }

    #[test]
    fn sc26_trackpad_pointer_events_move_and_click_egui_launcher_cursor() {
        use super::helpers::{synth_sc26_mouse_button, synth_sc26_mouse_motion};
        use crate::gui::{Gui, Scale};
        use nightjar_desktop_media::steam_controller_2026::{
            Sc26MenuCursor, Sc26MenuMouseAction, Sc26PointerEvent,
        };

        let mut gui = Gui::new();
        let scale = Scale {
            pixels_per_point: 1.0,
            density: 1.0,
            size: egui::Vec2::new(3840.0, 2160.0),
        };
        let mut cursor = Sc26MenuCursor::default();
        let mut clicked = false;

        let run_pass = |gui: &mut Gui, time: f64, clicked: &mut bool| {
            let events = gui.take_events();
            let mut out = gui.ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::Vec2::new(3840.0, 2160.0),
                    )),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let rect = egui::Rect::from_center_size(
                        egui::Pos2::new(2179.2, 950.4),
                        egui::Vec2::new(200.0, 80.0),
                    );
                    if ui.put(rect, egui::Button::new("Settings")).clicked() {
                        *clicked = true;
                    }
                },
            );
            out.textures_delta.clear();
        };

        run_pass(&mut gui, 0.0, &mut clicked);
        let Sc26MenuMouseAction::Motion { x, y, xrel, yrel } = cursor
            .apply(
                Sc26PointerEvent::Move { dx: 0.1, dy: -0.05 },
                (scale.size.x, scale.size.y),
                None,
            )
            .expect("SC26 trackpad move")
        else {
            panic!("expected Motion");
        };
        gui.handle(&synth_sc26_mouse_motion(x, y, xrel, yrel), scale);
        run_pass(&mut gui, 0.05, &mut clicked);
        let pos = gui
            .ctx
            .input(|i| i.pointer.latest_pos())
            .expect("egui pointer updated by SC26 trackpad");
        assert!((pos.x - 2179.2).abs() < 0.5 && (pos.y - 950.4).abs() < 0.5);

        let Sc26MenuMouseAction::Button {
            x: bx,
            y: by,
            primary,
            down,
        } = cursor
            .apply(
                Sc26PointerEvent::Button {
                    primary: true,
                    down: true,
                },
                (scale.size.x, scale.size.y),
                None,
            )
            .expect("press")
        else {
            panic!("expected Button");
        };
        gui.handle(&synth_sc26_mouse_button(bx, by, primary, down), scale);
        run_pass(&mut gui, 0.10, &mut clicked);
        gui.handle(&synth_sc26_mouse_button(bx, by, primary, false), scale);
        run_pass(&mut gui, 0.15, &mut clicked);
        assert!(
            clicked,
            "SC26 right-pad click must click hovered launcher button"
        );
    }

    #[test]
    fn sc26_launcher_cancel_and_focus_loss_release_held_button_without_clicking() {
        use super::{Sc26StreamPointerButtons, route_sc26_launcher_pointer};
        use crate::gui::{Gui, Scale};
        use nightjar_desktop_media::gamepad::Gamepads;
        use nightjar_desktop_media::steam_controller_2026::Sc26PointerEvent;

        let mut gui = Gui::new();
        let scale = Scale {
            pixels_per_point: 1.0,
            density: 1.0,
            size: egui::Vec2::new(1280.0, 720.0),
        };
        let mut pads = Gamepads::default();
        let mut clicked = false;
        let mut secondary_clicked = false;

        let run_launcher_ui =
            |gui: &mut Gui, time: f64, clicked: &mut bool, secondary_clicked: &mut bool| {
                let events = gui.take_events();
                let mut out = gui.ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::Vec2::new(1280.0, 720.0),
                        )),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        // Centered over the default SC26 cursor seed (640, 360).
                        let rect = egui::Rect::from_center_size(
                            egui::Pos2::new(640.0, 360.0),
                            egui::Vec2::new(220.0, 72.0),
                        );
                        let resp = ui.put(rect, egui::Button::new("Launch"));
                        if resp.clicked() {
                            *clicked = true;
                        }
                        if resp.secondary_clicked() {
                            *secondary_clicked = true;
                        }
                    },
                );
                out.textures_delta.clear();
            };

        run_launcher_ui(&mut gui, 0.0, &mut clicked, &mut secondary_clicked);

        // 1. Move onto the launcher button and press & hold right-pad click (primary).
        let press = route_sc26_launcher_pointer(
            &[
                Sc26PointerEvent::Move { dx: 0.0, dy: 0.0 },
                Sc26PointerEvent::Button {
                    primary: true,
                    down: true,
                },
            ],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert!(press.gui_changed && press.user_pointer_active);
        assert!(Sc26StreamPointerButtons::load(&gui).primary);
        run_launcher_ui(&mut gui, 0.05, &mut clicked, &mut secondary_clicked);
        assert!(gui.ctx.input(|i| i.pointer.primary_down()));
        assert!(!clicked);

        // 2. Unplug/cancel the SC26 while holding the launcher button (`Sc26PointerEvent::Cancel`
        //    propagated through `apply_sc26_menu_pointer` -> `Sc26MenuMouseAction::Cancel`):
        //    egui must release cleanly with zero `.clicked()`, zero `any_down()`, and no hover!
        let cancel = route_sc26_launcher_pointer(
            &[Sc26PointerEvent::Cancel],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert!(cancel.gui_changed);
        assert!(!cancel.user_pointer_active);
        assert_eq!(cancel.warp_to, None);
        assert!(!Sc26StreamPointerButtons::load(&gui).any_held());
        run_launcher_ui(&mut gui, 0.10, &mut clicked, &mut secondary_clicked);
        assert!(
            !clicked,
            "unplugging/canceling SC26 in launcher must NEVER click the held button"
        );
        assert!(!secondary_clicked);
        assert!(
            gui.ctx.input(|i| !i.pointer.any_down()),
            "egui pointer must not remain pressed after SC26 cancel"
        );
        assert!(gui.ctx.input(|i| !i.pointer.any_click()));
        assert_eq!(gui.ctx.input(|i| i.pointer.latest_pos()), None);

        // 3. Spurious post-cancel button release is ignored with zero GUI changes or clicks.
        let stray = route_sc26_launcher_pointer(
            &[Sc26PointerEvent::Button {
                primary: true,
                down: false,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert!(!stray.gui_changed);
        assert!(gui.take_events().is_empty());

        // 4. Focus loss (`route_local == false`) while holding primary + secondary clicks in the
        //    launcher also cancels off-screen with zero `.clicked()` / `.secondary_clicked()`.
        let _ = route_sc26_launcher_pointer(
            &[
                Sc26PointerEvent::Button {
                    primary: true,
                    down: true,
                },
                Sc26PointerEvent::Button {
                    primary: false,
                    down: true,
                },
            ],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        run_launcher_ui(&mut gui, 0.15, &mut clicked, &mut secondary_clicked);
        assert!(
            gui.ctx
                .input(|i| i.pointer.primary_down() && i.pointer.secondary_down())
        );

        let focus_lost = route_sc26_launcher_pointer(&[], false, scale, &mut gui, |ev, size| {
            pads.apply_sc26_menu_pointer(ev, size, None)
        });
        assert!(focus_lost.gui_changed);
        assert!(!Sc26StreamPointerButtons::load(&gui).any_held());
        run_launcher_ui(&mut gui, 0.20, &mut clicked, &mut secondary_clicked);
        assert!(!clicked);
        assert!(!secondary_clicked);
        assert!(gui.ctx.input(|i| !i.pointer.any_down()));
        assert_eq!(gui.ctx.input(|i| i.pointer.latest_pos()), None);

        // 5. Afterwards, a normal press + release clicks the launcher button cleanly!
        let _ = route_sc26_launcher_pointer(
            &[Sc26PointerEvent::Button {
                primary: true,
                down: true,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        run_launcher_ui(&mut gui, 0.25, &mut clicked, &mut secondary_clicked);
        assert!(gui.ctx.input(|i| i.pointer.primary_down()));
        let _ = route_sc26_launcher_pointer(
            &[Sc26PointerEvent::Button {
                primary: true,
                down: false,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        run_launcher_ui(&mut gui, 0.30, &mut clicked, &mut secondary_clicked);
        assert!(
            clicked,
            "normal launcher button clicks must still work cleanly after SC26 cancel/focus loss"
        );
    }
}
