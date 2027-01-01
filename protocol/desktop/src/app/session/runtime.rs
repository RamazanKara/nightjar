//! Stream runtime helpers: Windows timer resolution, pending failure dialogs, Linux start
//! diagnostics, in-stream settings persistence and stream-menu input routing.

use super::super::*;

#[cfg(windows)]
#[link(name = "winmm")]
unsafe extern "system" {
    fn timeBeginPeriod(period: u32) -> u32;
    fn timeEndPeriod(period: u32) -> u32;
}

/// 1 ms scheduler resolution while streaming, so pictures go out on time.
pub(crate) struct TimerResolution;

impl TimerResolution {
    pub(crate) fn begin() -> Self {
        #[cfg(windows)]
        // SAFETY: paired with timeEndPeriod in Drop.
        unsafe {
            timeBeginPeriod(1);
        }
        Self
    }
}

impl Drop for TimerResolution {
    fn drop(&mut self) {
        #[cfg(windows)]
        // SAFETY: paired with timeBeginPeriod.
        unsafe {
            timeEndPeriod(1);
        }
    }
}

/// How long the message of a stream the PC failed waits for the PC's reason.
pub(super) const REASON_WAIT: Duration = Duration::from_secs(5);

/// What ended a stream that nobody ended here.
pub(crate) enum StreamEnd {
    /// The engine's code, or the PC's. The words for it wait until the PC was asked.
    Code {
        code: i32,
        http_port: u16,
        /// [`Streaming::no_picture_yet`]: the stream never came up.
        no_picture_yet: Option<bool>,
        jumbo_untested: bool,
    },
    /// This device's own failure, in words already.
    Words(String),
}

impl StreamEnd {
    /// What the player reads, with the PC's own `reason` where it gave one ([`stream::end_text`]).
    pub(super) fn text(self, reason: Option<&str>) -> Option<String> {
        match self {
            Self::Words(words) => Some(stream::doctor::with_host_reason(words, reason)),
            Self::Code {
                code,
                http_port,
                no_picture_yet,
                jumbo_untested,
            } => {
                let text = stream::end_text(code, http_port, no_picture_yet, reason)?;
                let test = jumbo_untested
                    && reason.is_none_or(str::is_empty)
                    && code == nightjar_core::session::error::NO_VIDEO_TRAFFIC;
                Some(if test {
                    format!("{text}\n\n{}", stream::jumbo_untested_text())
                } else {
                    text
                })
            }
        }
    }

    /// How the page names it: a stream without a single picture never started, for the player.
    pub(super) fn failure(&self) -> ui::Failure {
        match self {
            Self::Code {
                no_picture_yet: Some(_),
                ..
            } => ui::Failure::Start,
            _ => ui::Failure::Stream,
        }
    }
}

/// The end of a stream the PC failed, shown once the poll `seq` of PC `host` answered.
pub(crate) struct PendingEnd {
    pub(crate) host: u64,
    pub(crate) seq: u64,
    pub(super) ended: Option<StreamEnd>,
    pub(crate) health: Option<String>,
    pub(super) again: Option<StreamAgain>,
    pub(crate) until: Instant,
}

/// The start that goes back to a stream that ended with an error, as its card offers it.
pub(crate) struct StreamAgain {
    launch: (u64, i32, bool, LaunchKind),
    app: String,
    kept: StreamKept,
}

impl StreamAgain {
    /// None for the second screen, whose stream the first one starts, and where nothing runs to
    /// go back to.
    pub(super) fn of(streaming: &Streaming) -> Option<Self> {
        if second_screen::this_process() {
            return None;
        }
        let plan = streaming.reconnect_plan(false, false)?;
        let kind = LaunchKind::of_plan(plan.joined, plan.small_stream_input_only, plan.audio_only);
        Some(Self {
            launch: (plan.host_id, plan.app.id, plan.resume, kind),
            app: streaming.facts.app_name.clone(),
            kept: StreamKept::of(&plan),
        })
    }
}

/// Guide held while the Control Center is open. The press that opened it is not in here: it began
/// before, so the button has to be let go first.
#[derive(Default)]
pub(crate) struct MenuHold(Option<(SDL_JoystickID, Instant)>);

impl MenuHold {
    fn button(&mut self, pad: SDL_JoystickID, button: u8, down: bool, now: Instant) {
        if i32::from(button) == SDL_GAMEPAD_BUTTON_GUIDE.0 {
            if down {
                // Another controller's Guide does not start it over.
                self.0.get_or_insert((pad, now));
            } else {
                self.0.take_if(|(held, _)| *held == pad);
            }
        }
    }

    /// How much of `hold` is left; `None` where nothing is held or Guide has no hold.
    pub(crate) fn left(&self, hold: Option<Duration>, now: Instant) -> Option<Duration> {
        let (_, since) = self.0?;
        Some(hold?.saturating_sub(now.saturating_duration_since(since)))
    }
}

#[cfg(test)]
#[test]
fn guide_held_in_the_open_menu_is_due_after_the_hold_and_not_once_let_go() {
    let (start, hold) = (Instant::now(), Some(Duration::from_secs(1)));
    let at = |ms| start + Duration::from_millis(ms);
    let (pad, other) = (SDL_JoystickID(1), SDL_JoystickID(2));
    let guide = SDL_GAMEPAD_BUTTON_GUIDE.0 as u8;
    let mut held = MenuHold::default();
    // The press that opened the menu ends in it.
    held.button(pad, guide, false, at(0));
    assert_eq!(held.left(hold, at(5_000)), None);
    held.button(pad, guide, true, at(0));
    held.button(pad, SDL_GAMEPAD_BUTTON_SOUTH.0 as u8, true, at(100));
    held.button(other, guide, true, at(150));
    held.button(other, guide, false, at(200));
    assert_eq!(held.left(hold, at(400)), Some(Duration::from_millis(600)));
    assert_eq!(held.left(None, at(5_000)), None, "the hold is off");
    assert_eq!(held.left(hold, at(1_000)), Some(Duration::ZERO));
    held.button(pad, guide, false, at(1_100));
    assert_eq!(held.left(hold, at(5_000)), None);
}

impl App {
    /// The `linux:` line, the present mode for the `video path:` line, and the toasts naming what
    /// hardware decoding is missing (`linux_diagnosis`).
    #[cfg(target_os = "linux")]
    pub(super) fn linux_stream_start(
        &self,
        settings: &config::Settings,
        vsync: bool,
    ) -> Vec<String> {
        let renderer = sdl::renderer_name(self.renderer);
        let device = sdl::renderer_pointer(self.renderer, SDL_PROP_RENDERER_GPU_DEVICE_POINTER);
        let present = if renderer == "gpu" && !device.is_null() {
            let actual = match sdl::present_mode(self.renderer) {
                Some(0) => Some("FIFO"),
                Some(1) => Some("IMMEDIATE"),
                Some(2) => Some("MAILBOX"),
                _ => None,
            };
            let mode = actual.unwrap_or_else(|| {
                // SAFETY: The renderer's live GPU device and its window, on the main thread.
                let supports = |mode| unsafe {
                    SDL_WindowSupportsGPUPresentMode(device.cast(), self.window, mode)
                };
                linux_diagnosis::gpu_present_mode(
                    vsync,
                    supports(SDL_GPU_PRESENTMODE_MAILBOX),
                    supports(SDL_GPU_PRESENTMODE_IMMEDIATE),
                )
            });
            format!("present {mode}")
        } else {
            format!(
                "{renderer} renderer, V-Sync {}",
                if vsync { "on" } else { "off" }
            )
        };
        linux_diagnosis::stream_start(self.hardware(settings), &present)
    }

    /// Notes the game of a stream that just started, for Home's "Recently played". The card after
    /// the first pairing says how to start one, so the first stream ends it.
    pub(super) fn remember_recent(&mut self, connecting: &Connecting) {
        if self.launcher.settings.setup_card_host.take().is_some()
            && let Err(e) = self.store.save_settings(&self.launcher.settings)
        {
            eprintln!("nightjar: saving settings failed: {e}");
        }
        let Some(entry) = connecting.recent_game() else {
            return;
        };
        config::remember(&mut self.launcher.recents, entry);
        if let Err(e) = self.store.save_recents(&self.launcher.recents) {
            eprintln!("nightjar: could not save recent games: {e}");
        }
        self.tell_top_shelf();
    }

    /// Shows the message of a stream the PC failed once the poll after it answered, with the
    /// PC's reason, or after `REASON_WAIT` as that of a PC that does not answer.
    pub(crate) fn show_pending_end(&mut self) {
        let Some(pending) = &self.pending_end else {
            return;
        };
        let host = self.hosts.canonical_id(pending.host);
        let answered = self.hosts.failure_after(host, pending.seq);
        if answered.is_none() && Instant::now() < pending.until {
            return;
        }
        let Some(pending) = self.pending_end.take() else {
            return;
        };
        self.show_stream_end(
            pending.ended,
            pending.health,
            answered.flatten().as_deref(),
            pending.again,
        );
    }

    /// The report of a stream that is over. One that ended with an error gets the card of a failed
    /// start, whose buttons reconnect, open the stream's settings and test the network.
    pub(super) fn show_stream_end(
        &mut self,
        ended: Option<StreamEnd>,
        health: Option<String>,
        reason: Option<&str>,
        again: Option<StreamAgain>,
    ) {
        let failure = ended.as_ref().map(StreamEnd::failure);
        let ended = ended.and_then(|ended| ended.text(reason));
        let failed = ended.is_some();
        let Some((title, body)) = stream::doctor::after_stream(ended, health) else {
            return;
        };
        let title = match failure {
            Some(ui::Failure::Start) => tr("The stream could not start"),
            _ => title,
        };
        // The card's button starts what `failed_launch` holds: never beside another start or
        // under another prompt, whose answer may start something else.
        let alone = matches!(self.launcher.dialog, Dialog::None) && !self.start_waits();
        match again.filter(|_| failed && alone) {
            Some(again) => {
                self.kept = again.kept;
                self.show_failure(
                    again.launch,
                    Some(again.app),
                    None,
                    body,
                    failure.unwrap_or(ui::Failure::Stream),
                );
            }
            // "Now playing on" may have come first; this stream's report waits for it.
            None => self.launcher.ask_after(Dialog::Message {
                title: title.into(),
                body,
            }),
        }
    }

    /// Closes the menu once Guide was held in it for as long as opening it takes.
    pub(crate) fn close_menu_by_hold(&mut self, now: Instant) {
        let hold = split::menu_pads(self.split.as_ref(), &self.pads).guide_hold();
        if self.overlay.menu_hold.left(hold, now) != Some(Duration::ZERO) {
            return;
        }
        self.overlay.menu_hold = MenuHold::default();
        if let Some((streaming, _)) = self.streaming.as_mut() {
            streaming.toggle_menu(self.window, &mut self.pads);
            self.overlay.sync_to_stream(streaming);
        }
    }

    /// Routes an event to the stream menu while it is open; returns whether the menu consumed it.
    /// With "Buttons to show/hide the Control Center" set, controller buttons pass the menu combo's
    /// gate first: the combo closes the menu, and its buttons do nothing in it on the way.
    pub(crate) fn dispatch_stream_menu(
        &mut self,
        event: &SDL_Event,
        kind: SDL_EventType,
        key_action: Option<Action>,
        repeat: bool,
    ) -> bool {
        use nightjar_policy::controller::menu_combo::{Gate, Step};
        let button = matches!(
            kind,
            SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_BUTTON_UP
        );
        let allowed = button && self.stream_local_controllers_allowed();
        // The gate's held buttons go stale once their releases can go unseen: the window lost focus,
        // a controller left, or its buttons stopped reaching the stream. It starts over.
        if matches!(
            kind,
            SDL_EVENT_WINDOW_FOCUS_LOST | SDL_EVENT_GAMEPAD_REMOVED
        ) || (button && !allowed)
        {
            self.overlay.menu_gate = Gate::default();
            self.overlay.menu_hold = MenuHold::default();
        }
        if allowed {
            // SAFETY: union member read by event type.
            let b = unsafe { event.gbutton };
            self.overlay
                .menu_hold
                .button(b.which, b.button, b.down, Instant::now());
            if b.down && self.pads.finishes_menu_chord(b.which, b.button) {
                return true;
            }
            if b.button < 32 {
                let mask = split::menu_pads(self.split.as_ref(), &self.pads).menu_gate_mask();
                match self.overlay.menu_gate.step(1 << b.button, b.down, mask) {
                    Step::Pass => {}
                    Step::Swallow => return true,
                    Step::Close => {
                        self.overlay.menu_gate = Gate::default();
                        if let Some((streaming, _)) = self.streaming.as_mut() {
                            streaming.toggle_menu(self.window, &mut self.pads);
                            self.overlay.sync_to_stream(streaming);
                        }
                        return true;
                    }
                    Step::Replay => {
                        // The combo button held back on its press, pressed and let go now.
                        let mut press = *event;
                        press.gbutton.r#type = SDL_EVENT_GAMEPAD_BUTTON_DOWN;
                        press.gbutton.down = true;
                        self.dispatch_stream_menu_inner(
                            &press,
                            SDL_EVENT_GAMEPAD_BUTTON_DOWN,
                            None,
                            false,
                        );
                    }
                }
            }
        }
        self.dispatch_stream_menu_inner(event, kind, key_action, repeat)
    }

    fn dispatch_stream_menu_inner(
        &mut self,
        event: &SDL_Event,
        kind: SDL_EventType,
        key_action: Option<Action>,
        repeat: bool,
    ) -> bool {
        let pad_allowed = self.stream_local_controllers_allowed();
        if !pad_allowed
            && matches!(
                kind,
                SDL_EVENT_GAMEPAD_BUTTON_DOWN
                    | SDL_EVENT_GAMEPAD_BUTTON_UP
                    | SDL_EVENT_GAMEPAD_AXIS_MOTION
                    | SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN
                    | SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION
                    | SDL_EVENT_GAMEPAD_TOUCHPAD_UP
            )
        {
            return true;
        }
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return false;
        };
        // What is in the hand names the Control Center's hints.
        let pads = split::menu_pads(self.split.as_ref(), &self.pads);
        if let Some(source) = input_source::of(event, |id| pads.real_pad_type(id))
            && source != self.overlay.input
        {
            self.overlay.input = source;
            streaming.needs_redraw = true;
        }
        let back = overlay::menu_back(event, pads.swap_face_buttons);
        let popup_open = egui::Popup::is_any_open(&self.gui.ctx);
        if popup_open && back {
            if kind == SDL_EVENT_GAMEPAD_BUTTON_DOWN {
                for e in gui::tap(egui::Key::Escape) {
                    self.gui.push(e);
                }
                streaming.needs_redraw = true;
                return true;
            }
            // Let keyboard Escape fall through to egui so the open ComboBox/popup closes first.
            self.gui.handle(event, Scale::of(self.window));
            streaming.needs_redraw = true;
            return true;
        }
        let page = self.overlay.menu.page != stream_menu::Page::Grid;
        match menu_step(
            key_action,
            back,
            repeat,
            streaming.shortcut_sheet.is_some(),
            self.overlay.session_page.is_some(),
            self.overlay.menu.is_nested(),
        ) {
            MenuStep::Pass => {}
            MenuStep::Swallow => return true,
            MenuStep::ToggleSheet => {
                streaming.toggle_shortcut_sheet(self.window, &mut self.pads);
                if std::mem::take(&mut streaming.close_session_page_requested) {
                    self.overlay.close_session_page(streaming);
                }
                self.overlay.sync_to_stream(streaming);
                return true;
            }
            MenuStep::CloseSessionPage => {
                if self
                    .overlay
                    .session_page
                    .as_mut()
                    .is_some_and(|p| p.confirming.take().is_some())
                {
                    streaming.needs_redraw = true;
                    return true;
                }
                self.overlay.close_session_page(streaming);
                return true;
            }
            MenuStep::CloseSheet => {
                streaming.close_shortcut_sheet(self.window, &mut self.pads);
                return true;
            }
            MenuStep::ClosePage => {
                self.overlay
                    .back_from_page(&self.gui.ctx, &mut streaming.pending_command);
                streaming.needs_redraw = true;
                return true;
            }
            MenuStep::CloseMenu => {
                streaming.pending_command = None;
                streaming.toggle_menu(self.window, &mut self.pads);
                self.overlay.sync_to_stream(streaming);
                return true;
            }
        }
        // Y, X, LB and RB run their assigned tiles (LT and RT step from group to group).
        if kind == SDL_EVENT_GAMEPAD_BUTTON_DOWN
            && !page
            && self.overlay.session_page.is_none()
            && streaming.shortcut_sheet.is_none()
        {
            // SAFETY: union member read by event type.
            let button = SDL_GamepadButton(i32::from(unsafe { event.gbutton.button }));
            // Split screen: the left stick's click shows the other side.
            let sides = self.overlay.split_card.is_some();
            if self.overlay.menu.button(button) || (sides && self.overlay.menu.other_side(button)) {
                streaming.needs_redraw = true;
                return true;
            }
        }
        // LT and RT step through the Control Center's groups, one for each pull; on a page a
        // card opened, on the Session page and on the sheet they do nothing.
        if kind == SDL_EVENT_GAMEPAD_AXIS_MOTION {
            // SAFETY: union member read by event type.
            let axis = unsafe { event.gaxis };
            let right = match SDL_GamepadAxis(i32::from(axis.axis)) {
                SDL_GAMEPAD_AXIS_LEFT_TRIGGER => Some(false),
                SDL_GAMEPAD_AXIS_RIGHT_TRIGGER => Some(true),
                _ => None,
            };
            if let Some(right) = right {
                let covered =
                    self.overlay.session_page.is_some() || streaming.shortcut_sheet.is_some();
                if self.overlay.menu.trigger(right, axis.value, covered) {
                    streaming.needs_redraw = true;
                }
                return true;
            }
        }
        if matches!(
            kind,
            SDL_EVENT_GAMEPAD_BUTTON_DOWN
                | SDL_EVENT_GAMEPAD_BUTTON_UP
                | SDL_EVENT_GAMEPAD_AXIS_MOTION
        ) {
            let changed = self.navigate(event);
            if (kind != SDL_EVENT_GAMEPAD_AXIS_MOTION || changed)
                && let Some((s, _)) = self.streaming.as_mut()
            {
                s.needs_redraw = true;
            }
            return true;
        }
        if matches!(
            kind,
            SDL_EVENT_GAMEPAD_SENSOR_UPDATE
                | SDL_EVENT_SENSOR_UPDATE
                | SDL_EVENT_GAMEPAD_UPDATE_COMPLETE
                | SDL_EVENT_GAMEPAD_REMAPPED
                | SDL_EVENT_GAMEPAD_STEAM_HANDLE_UPDATED
                | SDL_EVENT_JOYSTICK_AXIS_MOTION
                | SDL_EVENT_JOYSTICK_BALL_MOTION
                | SDL_EVENT_JOYSTICK_HAT_MOTION
                | SDL_EVENT_JOYSTICK_BUTTON_DOWN
                | SDL_EVENT_JOYSTICK_BUTTON_UP
                | SDL_EVENT_JOYSTICK_ADDED
                | SDL_EVENT_JOYSTICK_REMOVED
                | SDL_EVENT_JOYSTICK_BATTERY_UPDATED
                | SDL_EVENT_JOYSTICK_UPDATE_COMPLETE
        ) {
            return true;
        }
        if kind == SDL_EVENT_WINDOW_FOCUS_LOST {
            self.gui.clear_touch_state();
        }
        if !matches!(
            kind,
            SDL_EVENT_QUIT
                | SDL_EVENT_WINDOW_CLOSE_REQUESTED
                | SDL_EVENT_WINDOW_FOCUS_LOST
                | SDL_EVENT_WINDOW_FOCUS_GAINED
                | SDL_EVENT_GAMEPAD_ADDED
                | SDL_EVENT_GAMEPAD_REMOVED
                | SDL_EVENT_AUDIO_DEVICE_ADDED
                | SDL_EVENT_AUDIO_DEVICE_REMOVED
                | SDL_EVENT_CLIPBOARD_UPDATE
                | SDL_EVENT_KEYMAP_CHANGED
                | SDL_EVENT_RENDER_DEVICE_RESET
                | SDL_EVENT_RENDER_DEVICE_LOST
        ) {
            if !gui::beside_the_screen(event) {
                self.gui.handle(event, Scale::of(self.window));
                streaming.needs_redraw = true;
            }
            return true;
        }
        false
    }

    /// Routes synthetic SC26 gamepad transitions into Control Center navigation or Launch Curtain
    /// dismissal/chords while cleaning up stick/repeat state on SC26 unplug.
    pub(crate) fn dispatch_sc26_stream_events(
        &mut self,
        events: &[SDL_Event],
        route_local: bool,
        wheel_armed: bool,
    ) {
        if !route_local {
            self.stick_nav.clear();
            self.nav_repeat.clear();
        }
        for event in events {
            // SAFETY: reading event type and matching union fields.
            let kind = SDL_EventType(unsafe { event.r#type });
            if kind == SDL_EVENT_GAMEPAD_REMOVED {
                let pad_id = unsafe { event.gdevice.which.0 };
                self.stick_nav.remove_pad(pad_id);
                self.nav_repeat.remove_pad(pad_id);
                self.remove_radial_pad(pad_id);
                self.overlay.menu_gate = Default::default();
                self.overlay.menu_hold = MenuHold::default();
                self.cancel_sc26_stream_pointer_buttons();
                continue;
            }
            // Physical button edges are emitted even while HID reports go straight to the PC.
            // Always consume an owner's release, including after the window lost focus.
            if matches!(
                kind,
                SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_BUTTON_UP
            ) && (self.overlay.radial_wheel.phase()
                != nightjar_policy::radial_wheel::Phase::Idle
                || (wheel_armed && kind == SDL_EVENT_GAMEPAD_BUTTON_DOWN))
                && self.dispatch_radial_wheel_event(event, kind, false)
            {
                continue;
            }
            if !route_local {
                continue;
            }
            let Some((streaming, _)) = self.streaming.as_ref() else {
                return;
            };
            if streaming.menu_visible {
                let _ = self.dispatch_stream_menu(event, kind, None, false);
            } else if streaming.curtain_down() && self.stream_local_controllers_allowed() {
                if let Some(source) = input_source::of(event, |id| self.pads.real_pad_type(id))
                    && source != self.overlay.input
                {
                    self.overlay.input = source;
                }
                let window = self.window;
                if let Some((streaming, _)) = self.streaming.as_mut() {
                    streaming.handle_sc26_curtain(event, window, &mut self.pads);
                }
            }
        }
    }
}

/// Persists the overlay, bitrate-keep, touch, scaling and automatic-USB changes made in the stream menu
/// without blocking the video-present thread: discrete toggles queue immediately to the async
/// writer, while overlay opacity slider drags debounce until release (or 250 ms idle).
pub(super) fn save_stream_settings(
    settings: &mut config::Settings,
    store: &Store,
    overlay: &mut StreamOverlay,
    streaming: &mut Streaming,
    split_active: bool,
    pointer_dragging: impl FnOnce() -> bool,
    waker: &hosts::Waker,
) {
    let now = Instant::now();
    let mut discrete_changed = false;
    if let Some((shown, mode, corner)) = streaming.take_overlay_change() {
        settings.overlay = shown.unwrap_or(settings.overlay);
        settings.overlay_mode = mode.unwrap_or(settings.overlay_mode);
        settings.overlay_position = corner.unwrap_or(settings.overlay_position);
        discrete_changed = true;
    }
    if let Some(size) = streaming.take_overlay_size_change() {
        settings.overlay_size = size;
        discrete_changed = true;
    }
    if let Some(metrics) = streaming.take_compact_metrics_change() {
        settings.compact_overlay_metrics = metrics;
        discrete_changed = true;
    }
    discrete_changed |= streaming.keep_menu_changes(settings);
    if streaming.menu_visible
        && settings.control_center_favorites != streaming.settings.control_center_favorites
    {
        settings
            .control_center_favorites
            .clone_from(&streaming.settings.control_center_favorites);
        discrete_changed = true;
    }
    // Opened once, by whatever way: the connecting screen stops saying how.
    if streaming.menu_visible && !settings.control_center_opened {
        settings.control_center_opened = true;
        discrete_changed = true;
    }
    let ready = streaming.toast.is_none() && streaming.has_picture();
    if let Some(hint) = overlay.say_menu_hint(settings, streaming.menu_visible, ready) {
        streaming.show_toast(hint);
        discrete_changed = true;
    }
    if overlay.offer_native_note(settings, &streaming.settings, split_active, || {
        streaming.toast.is_none()
            && streaming.split_view().is_none()
            && streaming.decodes_natively()
    }) {
        streaming.show_toast(tr(super::super::overlay::NATIVE_NOTE));
        discrete_changed = true;
    }
    let opacity = streaming.take_overlay_opacity_change();
    // Where the sound plays for the next stream (Control Center -> Audio): saved to the main
    // settings without altering the running stream.
    if let Some(next) = overlay.next_sound_destination.take() {
        (settings.play_audio_on_host, settings.mute_audio) = next.to_saved();
        discrete_changed = true;
    }
    overlay.saved_sound_destination = Some(nightjar_policy::choices::SoundDestination::from_saved(
        settings.play_audio_on_host,
        settings.mute_audio,
    ));
    // Keep my bitrate turned on or off in the stream menu: Lower bitrate's choice in the main
    // settings, stored as Settings stores Never or The PC decides.
    if let Some(keep) = streaming.take_keep_change() {
        stream::store_keep(settings, keep);
        discrete_changed = true;
    }
    // A device ticked or unticked for automatic USB forwarding or hidden in the stream controls.
    if let Some(auto) = streaming
        .usb
        .as_mut()
        .and_then(crate::usb::Panel::take_auto_change)
    {
        settings.usb_auto = auto;
        discrete_changed = true;
    }
    if let Some(ignored) = streaming
        .usb
        .as_mut()
        .and_then(crate::usb::Panel::take_ignored_change)
    {
        settings.usb_ignored = ignored;
        discrete_changed = true;
    }
    let disk_io = &mut overlay.disk_io;
    if !discrete_changed && opacity.is_none() && !disk_io.has_pending_saves() {
        return;
    }
    let pointer_dragging = pointer_dragging();
    if let Some(opacity) = opacity {
        settings.overlay_panel_opacity = opacity;
        disk_io.schedule_settings(now, false, pointer_dragging);
    }
    if discrete_changed {
        disk_io.schedule_settings(now, true, pointer_dragging);
    }
    disk_io.flush_ready(
        now,
        pointer_dragging,
        streaming.menu_visible,
        overlay.osc_editor.active,
        settings,
        store,
        streaming,
        waker,
    );
}

const STREAM_IO_DEBOUNCE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PendingSave {
    pub(crate) deadline: Instant,
    pub(crate) immediate: bool,
    pub(crate) saw_drag: bool,
}

impl PendingSave {
    fn schedule(prev: Option<Self>, now: Instant, immediate: bool, pointer_dragging: bool) -> Self {
        let saw_drag = prev.is_some_and(|p| p.saw_drag) || pointer_dragging;
        let was_immediate = prev.is_some_and(|p| p.immediate);
        Self {
            deadline: now + STREAM_IO_DEBOUNCE,
            immediate: immediate || was_immediate,
            saw_drag,
        }
    }

    pub(crate) fn should_flush(
        self,
        now: Instant,
        pointer_dragging: bool,
        force_flush: bool,
    ) -> bool {
        if pointer_dragging {
            return force_flush;
        }
        force_flush || self.immediate || self.saw_drag || now >= self.deadline
    }
}

type OscLayouts = (
    Store,
    Option<config::GamePads>,
    nightjar_policy::onscreen_pad::PadLayout,
    nightjar_policy::onscreen_pad::PadLayout,
);

#[derive(Default)]
struct DiskWorkerQueue {
    settings: Option<(Store, Box<config::Settings>)>,
    osc: Option<OscLayouts>,
    below: Option<(Store, [nightjar_policy::onscreen_pad::PadLayout; 2])>,
    stop: bool,
}

impl DiskWorkerQueue {
    fn is_empty(&self) -> bool {
        self.settings.is_none() && self.osc.is_none() && self.below.is_none()
    }
}

struct DiskIoWorker {
    shared: std::sync::Arc<(std::sync::Mutex<DiskWorkerQueue>, std::sync::Condvar)>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl DiskIoWorker {
    fn spawn(
        error_tx: std::sync::mpsc::Sender<String>,
        waker: hosts::Waker,
    ) -> Result<Self, String> {
        let shared = std::sync::Arc::new((
            std::sync::Mutex::new(DiskWorkerQueue::default()),
            std::sync::Condvar::new(),
        ));
        let worker_shared = std::sync::Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("nightjar-stream-io".into())
            .spawn(move || {
                let (lock, cvar) = &*worker_shared;
                loop {
                    let (settings_job, osc_job, below_job) = {
                        let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
                        while queue.is_empty() && !queue.stop {
                            queue = cvar.wait(queue).unwrap_or_else(|e| e.into_inner());
                        }
                        if queue.is_empty() {
                            return;
                        }
                        (queue.settings.take(), queue.osc.take(), queue.below.take())
                    };
                    if let Some((store, settings)) = settings_job
                        && let Err(e) = store.save_settings(&settings)
                    {
                        let _ = error_tx.send(e.to_string());
                        waker();
                    }
                    if let Some((store, layout)) = below_job
                        && let Err(e) = store.save_osc_below(&layout)
                    {
                        let _ = error_tx.send(e.to_string());
                        waker();
                    }
                    if let Some((store, game, landscape, portrait)) = osc_job
                        && let Err(e) = match game {
                            Some(pads) => store.save_game_pads(pads, landscape, portrait),
                            None => store.save_osc_layouts(&landscape, &portrait),
                        }
                    {
                        let _ = error_tx.send(e.to_string());
                        waker();
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            shared,
            handle: Some(handle),
        })
    }

    fn enqueue_settings(&self, store: Store, settings: config::Settings) {
        let (lock, cvar) = &*self.shared;
        let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
        queue.settings = Some((store, Box::new(settings)));
        cvar.notify_one();
    }

    fn enqueue_below(&self, store: Store, layout: [nightjar_policy::onscreen_pad::PadLayout; 2]) {
        let (lock, cvar) = &*self.shared;
        let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
        queue.below = Some((store, layout));
        cvar.notify_one();
    }

    fn enqueue_osc(
        &self,
        store: Store,
        game: Option<config::GamePads>,
        landscape: nightjar_policy::onscreen_pad::PadLayout,
        portrait: nightjar_policy::onscreen_pad::PadLayout,
    ) {
        let (lock, cvar) = &*self.shared;
        let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
        queue.osc = Some((store, game, landscape, portrait));
        cvar.notify_one();
    }

    fn stop_and_join(&mut self) {
        if let Some(handle) = self.handle.take() {
            {
                let (lock, cvar) = &*self.shared;
                let mut queue = lock.lock().unwrap_or_else(|e| e.into_inner());
                queue.stop = true;
                cvar.notify_all();
            }
            let _ = handle.join();
        }
    }
}

impl Drop for DiskIoWorker {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

/// Manages non-blocking background disk persistence during an active stream so problem-report
/// exports, overlay-opacity slider drags, and OSC layout drags never stall SDL presentation.
#[derive(Default)]
pub(crate) struct StreamDiskIo {
    problem_report_rx: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
    problem_report_err: Option<String>,
    settings_pending: Option<PendingSave>,
    osc_pending: Option<PendingSave>,
    // A turn can change the active layout while a drag is waiting to be saved.
    overlay_changed: bool,
    below_changed: bool,
    worker: Option<DiskIoWorker>,
    error_tx: Option<std::sync::mpsc::Sender<String>>,
    error_rx: Option<std::sync::mpsc::Receiver<String>>,
    pending_errors: std::collections::VecDeque<String>,
}

impl StreamDiskIo {
    pub(crate) fn request_problem_report(&mut self, header: String, waker: &hosts::Waker) {
        if self.problem_report_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let wake = waker.clone();
        match std::thread::Builder::new()
            .name("nightjar-problem-report".into())
            .spawn(move || {
                let res = logfile::logs_dir()
                    .and_then(|dir| logfile::write_report(&dir, &header))
                    .map(|_| ())
                    .map_err(|e| e.to_string());
                let _ = tx.send(res);
                wake();
            }) {
            Ok(_) => self.problem_report_rx = Some(rx),
            Err(e) => {
                self.problem_report_err = Some(e.to_string());
                waker();
            }
        }
    }

    pub(crate) fn take_problem_report_result(&mut self) -> Option<Result<(), String>> {
        if let Some(err) = self.problem_report_err.take() {
            return Some(Err(err));
        }
        let rx = self.problem_report_rx.as_ref()?;
        match rx.try_recv() {
            Ok(res) => {
                self.problem_report_rx = None;
                Some(res)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.problem_report_rx = None;
                Some(Err("problem report worker exited unexpectedly".into()))
            }
        }
    }

    pub(crate) fn schedule_settings(
        &mut self,
        now: Instant,
        immediate: bool,
        pointer_dragging: bool,
    ) {
        self.settings_pending = Some(PendingSave::schedule(
            self.settings_pending,
            now,
            immediate,
            pointer_dragging,
        ));
    }

    pub(crate) fn schedule_osc(
        &mut self,
        now: Instant,
        immediate: bool,
        pointer_dragging: bool,
        below: bool,
    ) {
        self.overlay_changed |= !below;
        self.below_changed |= below;
        self.osc_pending = Some(PendingSave::schedule(
            self.osc_pending,
            now,
            immediate,
            pointer_dragging,
        ));
    }

    pub(crate) fn note_drag(&mut self, pointer_dragging: bool) {
        if pointer_dragging {
            if let Some(p) = &mut self.settings_pending {
                p.saw_drag = true;
            }
            if let Some(p) = &mut self.osc_pending {
                p.saw_drag = true;
            }
        }
    }

    pub(crate) fn has_pending_saves(&self) -> bool {
        self.settings_pending.is_some() || self.osc_pending.is_some()
    }

    pub(crate) fn next_flush_in(&self, now: Instant, pointer_dragging: bool) -> Option<Duration> {
        if pointer_dragging {
            return None;
        }
        [self.settings_pending, self.osc_pending]
            .into_iter()
            .flatten()
            .map(|p| {
                if p.immediate || p.saw_drag {
                    Duration::ZERO
                } else {
                    p.deadline.saturating_duration_since(now)
                }
            })
            .min()
    }

    fn save_layouts(&mut self, store: &Store, streaming: &Streaming, waker: &hosts::Waker) {
        let below = std::mem::take(&mut self.below_changed);
        let overlay = std::mem::take(&mut self.overlay_changed);
        let mobile = &streaming.mobile;
        match self.ensure_worker(waker) {
            Ok(worker) => {
                if below {
                    worker.enqueue_below(store.clone(), mobile.pad_layout_below.clone());
                }
                if overlay {
                    worker.enqueue_osc(
                        store.clone(),
                        mobile.game_pads.clone(),
                        mobile.pad_layout_landscape.clone(),
                        mobile.pad_layout_portrait.clone(),
                    );
                }
            }
            Err(e) => self.pending_errors.push_back(e),
        }
    }

    fn ensure_worker(&mut self, waker: &hosts::Waker) -> Result<&DiskIoWorker, String> {
        if self.worker.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            let worker = DiskIoWorker::spawn(tx.clone(), waker.clone())?;
            self.error_tx = Some(tx);
            self.error_rx = Some(rx);
            self.worker = Some(worker);
        }
        Ok(self.worker.as_ref().expect("populated above"))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn flush_ready(
        &mut self,
        now: Instant,
        pointer_dragging: bool,
        menu_visible: bool,
        osc_editor_active: bool,
        settings: &config::Settings,
        store: &Store,
        streaming: &Streaming,
        waker: &hosts::Waker,
    ) {
        self.note_drag(pointer_dragging);
        if let Some(pending) = self.settings_pending
            && pending.should_flush(now, pointer_dragging, !menu_visible)
        {
            self.settings_pending = None;
            if !store.is_read_only() {
                match self.ensure_worker(waker) {
                    Ok(worker) => worker.enqueue_settings(store.clone(), settings.clone()),
                    Err(e) => self.pending_errors.push_back(e),
                }
            }
        }
        if let Some(pending) = self.osc_pending
            && pending.should_flush(now, pointer_dragging, !osc_editor_active)
        {
            self.osc_pending = None;
            if !store.is_read_only() {
                self.save_layouts(store, streaming, waker);
            }
        }
    }

    pub(crate) fn take_settings_error(&mut self) -> Option<String> {
        if let Some(err) = self.pending_errors.pop_front() {
            return Some(err);
        }
        self.error_rx.as_ref()?.try_recv().ok()
    }

    /// Flushes any debounced writes and joins the background I/O worker before returning to
    /// the launcher or exiting so launcher/shutdown `Store` operations never race it.
    pub(crate) fn flush_and_join(
        &mut self,
        settings: &config::Settings,
        store: &Store,
        streaming: Option<&Streaming>,
        waker: &hosts::Waker,
    ) {
        if !store.is_read_only() {
            if self.settings_pending.take().is_some() {
                match self.ensure_worker(waker) {
                    Ok(worker) => worker.enqueue_settings(store.clone(), settings.clone()),
                    Err(e) => self.pending_errors.push_back(e),
                }
            }
            if self.osc_pending.take().is_some()
                && let Some(streaming) = streaming
            {
                self.save_layouts(store, streaming, waker);
            }
        } else {
            self.settings_pending = None;
            self.osc_pending = None;
        }
        if let Some(mut worker) = self.worker.take() {
            worker.stop_and_join();
        }
        self.error_tx = None;
    }
}

#[cfg(test)]
mod disk_io_tests {
    use super::*;
    use nightjar_policy::onscreen_pad::PadLayout;

    #[test]
    fn pending_save_debounces_until_drag_release_or_250ms_idle() {
        let t0 = Instant::now();
        // Dragging holds off writes even past 250 ms until release or force flush.
        let p = PendingSave::schedule(None, t0, false, true);
        assert!(p.saw_drag);
        assert!(!p.should_flush(t0 + Duration::from_millis(500), true, false));
        assert!(p.should_flush(t0 + Duration::from_millis(500), true, true));
        // Releasing the pointer flushes immediately even before 250 ms.
        assert!(p.should_flush(t0 + Duration::from_millis(10), false, false));

        // Non-drag incremental change (e.g. keyboard arrows) waits for the 250 ms idle deadline.
        let p2 = PendingSave::schedule(None, t0, false, false);
        assert!(!p2.saw_drag);
        assert!(!p2.should_flush(t0 + Duration::from_millis(249), false, false));
        assert!(p2.should_flush(t0 + Duration::from_millis(250), false, false));
        assert!(p2.should_flush(t0 + Duration::from_millis(10), false, true));

        // Discrete immediate change flushes right away when not dragging.
        let p3 = PendingSave::schedule(None, t0, true, false);
        assert!(p3.should_flush(t0, false, false));
    }

    #[test]
    fn idle_disk_io_needs_no_drag_state_until_a_save_is_scheduled() {
        let mut io = StreamDiskIo::default();
        let now = Instant::now();
        assert!(!io.has_pending_saves());
        io.schedule_settings(now, false, false);
        assert!(io.has_pending_saves());
        io.settings_pending = None;
        io.schedule_osc(now, false, true, false);
        assert!(io.has_pending_saves());
        assert_eq!(io.next_flush_in(now, true), None);
        assert_eq!(io.next_flush_in(now, false), Some(Duration::ZERO));
    }

    #[test]
    fn disk_io_worker_writes_settings_and_osc_layouts_and_coalesces_on_join() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-stream-disk-io-{}-{}",
            std::process::id(),
            crate::startup::session_now_ns()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::at(dir.clone()).unwrap();
        let mut settings = config::Settings {
            overlay_panel_opacity: 55,
            ..config::Settings::default()
        };
        let waker: hosts::Waker = std::sync::Arc::new(|| {});

        let mut io = StreamDiskIo::default();
        let worker = io.ensure_worker(&waker).unwrap();
        worker.enqueue_settings(store.clone(), settings.clone());
        settings.overlay_panel_opacity = 90;
        worker.enqueue_settings(store.clone(), settings.clone());
        let mut land = PadLayout::default_landscape();
        land.controls.values_mut().for_each(|c| c.scale = 1.25);
        let port = PadLayout::default_portrait();
        worker.enqueue_osc(store.clone(), None, land.clone(), port.clone());
        let mut below = PadLayout::default_below();
        below.controls.values_mut().for_each(|c| c.scale = 0.9);
        let below = [below, PadLayout::default_below()];
        worker.enqueue_below(store.clone(), below.clone());

        io.flush_and_join(&settings, &store, None, &waker);
        assert!(io.take_settings_error().is_none());

        let reloaded = store.settings();
        assert_eq!(reloaded.overlay_panel_opacity, 90);
        let saved_land: PadLayout =
            serde_json::from_slice(&std::fs::read(dir.join("osc_layout_landscape.json")).unwrap())
                .unwrap();
        assert_eq!(saved_land, land);
        let saved_port: PadLayout =
            serde_json::from_slice(&std::fs::read(dir.join("osc_layout_portrait.json")).unwrap())
                .unwrap();
        assert_eq!(saved_port, port);
        assert_eq!(store.osc_below(), below);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Where no new file fits, on a full disk or in a read-only folder, the layout saved before must
    /// stay: writing over it instead would empty it first.
    // Unix (Linux and macOS): a folder without the write permission takes no new file, but the files
    // in it stay writable.
    #[cfg(unix)]
    #[test]
    fn a_touch_layout_that_cannot_be_saved_leaves_the_one_before_and_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!(
            "nightjar-stream-osc-{}-{}",
            std::process::id(),
            crate::startup::session_now_ns()
        ));
        let store = Store::at(dir.clone()).unwrap();
        let before = PadLayout::default_landscape();
        let port = PadLayout::default_portrait();
        store.save_osc_layouts(&before, &port).unwrap();
        let allow = |mode| {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        allow(0o500);
        // Root may write there all the same.
        if std::fs::write(dir.join("probe"), b"").is_ok() {
            allow(0o700);
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }

        let mut moved = before.clone();
        moved.controls.values_mut().for_each(|c| c.scale = 1.25);
        let waker: hosts::Waker = std::sync::Arc::new(|| {});
        let mut io = StreamDiskIo::default();
        let worker = io.ensure_worker(&waker).unwrap();
        worker.enqueue_osc(store.clone(), None, moved, port);
        io.flush_and_join(&store.settings(), &store, None, &waker);
        allow(0o700);

        assert!(io.take_settings_error().is_some());
        let kept: PadLayout =
            serde_json::from_slice(&std::fs::read(dir.join("osc_layout_landscape.json")).unwrap())
                .unwrap();
        assert_eq!(kept, before);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stream from the command line beside the open launcher, which saved another frame rate
    /// since: opening the Control Center for the first time must not bring the old one back.
    #[test]
    fn opening_the_control_center_leaves_what_another_window_saved() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-stream-opened-{}-{}",
            std::process::id(),
            crate::startup::session_now_ns()
        ));
        let store = Store::at(dir.clone()).unwrap();
        let mut ours = store.settings();
        assert!(ours.fps != 90 && !ours.control_center_opened);
        let launcher = Store::at(dir.clone()).unwrap();
        let theirs = config::Settings {
            fps: 90,
            ..launcher.settings()
        };
        launcher.save_settings(&theirs).unwrap();

        let waker: hosts::Waker = std::sync::Arc::new(|| {});
        let mut io = StreamDiskIo::default();
        ours.control_center_opened = true;
        io.schedule_settings(Instant::now(), true, false);
        io.flush_and_join(&ours, &store, None, &waker);
        let saved = store.settings();
        assert!(saved.control_center_opened);
        assert_eq!(saved.fps, 90);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_streams_save_preserves_an_unreadable_settings_file() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-stream-unreadable-{}-{}",
            std::process::id(),
            crate::startup::session_now_ns()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let raw_bytes = vec![0xff, 0xfe, 0x00, 0x01];
        std::fs::write(&path, &raw_bytes).unwrap();

        let store = Store::at(dir.clone()).unwrap();
        let waker: hosts::Waker = std::sync::Arc::new(|| {});
        let mut io = StreamDiskIo::default();
        let worker = io.ensure_worker(&waker).unwrap();
        worker.enqueue_settings(store.clone(), config::Settings::default());
        // The worker says it before it stops.
        let err = io
            .error_rx
            .as_ref()
            .unwrap()
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert!(err.contains("could not be read"));
        assert_eq!(std::fs::read(&path).unwrap(), raw_bytes);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
