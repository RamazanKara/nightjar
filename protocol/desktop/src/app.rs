//! What the app does: the methods of `App`, whose state and main loop are in main.rs.
//!
//! Here: saving, shutting down, pairing links and adding a PC. The rest by area: the launcher's events
//! and frames (`launcher`), what a page asks for (`command`), the window's renderer (`renderer`), starting
//! a stream (`launch`), a running stream (`session`) and what is drawn over the picture (`overlay`).

use super::*;

mod command;
mod control_center;
mod launch;
mod launch_probe;
mod launcher;
mod overlay;
mod renderer;
mod session;
mod win_renderer;

pub(crate) use launch::*;
pub(crate) use launch_probe::*;
pub(crate) use launcher::*;
pub(crate) use overlay::*;
pub(crate) use renderer::*;
pub(crate) use session::*;

/// The name of app `app` on `host`: its entry in the PC's list, else its game in the PC's library.
fn app_name_of(host: &hosts::Host, app: i32) -> Option<String> {
    if let Apps::Loaded(apps) = &host.apps
        && let Some(entry) = apps.iter().find(|a| a.id == app) {
            return Some(entry.name.clone());
        }
    host.library()?.games.iter().find(|g| g.app_id as i32 == app).map(|g| g.title.clone())
}

impl App {
    fn save_edits(&mut self) {
        // Closing Nightjar is leaving it: a start within the grace time stays unlocked.
        if let Some(pin) = self.launcher.pin.as_mut() {
            pin.left();
            pin.flush();
        }
        if let Some(command) = self.launcher.screen.save_command() { self.command(command); }
    }

    fn save_hosts_and_place(&mut self) {
        self.save_hosts();
        // Under gamescope, or straight to the display, the window was never placed from the saved
        // place, so the desktop's stays. A fullscreen launcher keeps the windowed place saved
        // before it, and records the display it is on.
        if !handheld::fills_screen()
            && let Some(placement) = window_place::current(self.window, self.store.window_placement().as_ref())
                && let Err(e) = self.store.save_window_placement(&placement) { eprintln!("nightjar: window place not saved: {e}"); }
    }

    /// Before an update's hand-over, with nothing streaming: the next Nightjar can read these files
    /// as soon as it starts (a new AppImage, or the old program after a setup that stopped), and
    /// would overwrite with what it read what shutdown writes only later.
    pub(crate) fn save_for_next_run(&mut self) {
        self.save_edits();
        self.save_hosts_and_place();
    }

    pub(crate) fn sync_wake_relay(&mut self) {
        // A language whose letters no system font draws queued its notice at startup
        // (`font_loader::note_missing_font`); show it once, beside its log line, like the
        // wake-relay result this sync already toasts.
        if let Some(notice) = crate::font_loader::take_missing_font_notice() {
            self.launcher.toast(notice);
        }
        if let Some(leave) = self.wake_relay_worker.take_leave_finished() {
            self.launcher.settings.wake_relay = false;
            self.launcher.edit_settings.wake_relay = false;
            if let Err(e) = self.store.save_settings(&self.launcher.settings) {
                eprintln!("nightjar: saving settings failed: {e}");
            }
            match leave {
                Ok(()) => self.launcher.toast(tr("Left all PCs")),
                Err(e) => self.launcher.notify(tr("Could not leave every PC"), e),
            }
        }
        let enabled = self.launcher.settings.wake_relay
            && !cfg!(feature = "demo-library")
            && !second_screen::this_process();
        self.wake_relay_worker.sync(
            enabled,
            self.streaming.is_some(),
            self.hosts.identity().cloned(),
        );
        self.launcher.wake_relay = self.wake_relay_worker.status();
    }

    /// Synchronizes the optional system tray icon with `minimize_to_tray` and live wake relay state.
    pub(crate) fn sync_tray(&mut self) {
        let want_active = self.launcher.settings.minimize_to_tray
            && !cfg!(target_os = "ios")
            && !handheld::fills_screen()
            && !second_screen::this_process()
            && !cfg!(feature = "demo-library")
            && self.cli.is_none()
            && self.autostream.is_none();
        self.tray.sync(
            want_active,
            self.launcher.settings.wake_relay,
            &self.launcher.wake_relay,
        );
    }

    /// Handles pending system tray clicks (`Show Nightjar` / `Quit`).
    pub(crate) fn handle_tray_events(&mut self) {
        for event in self.tray.poll() {
            match event {
                tray::TrayEvent::Show => self.show_from_tray(),
                tray::TrayEvent::Quit => {
                    self.quit_requested = true;
                    if let Some((streaming, _)) = self.streaming.as_mut() {
                        streaming.exit = Some(Exit::CloseWindow);
                    }
                    self.running = false;
                }
            }
        }
    }

    /// Whether closing the window (`SDL_EVENT_WINDOW_CLOSE_REQUESTED`) should hide to system tray.
    pub(crate) fn can_hide_to_tray(&self) -> bool {
        let closes_app = self.cli.as_ref().is_some_and(|c| c.launch.quit_on_exit)
            || self.autostream.is_some();
        tray::should_hide_on_close(
            self.launcher.settings.minimize_to_tray,
            self.tray.is_active() && tray::tray_available(),
            self.quit_requested,
            handheld::fills_screen(),
            second_screen::this_process(),
            closes_app,
        )
    }

    /// Hides the window cleanly into the system tray without ending Nightjar.
    pub(crate) fn hide_to_tray(&mut self) {
        self.save_edits();
        // SAFETY: live main-thread SDL_Window.
        unsafe { SDL_HideWindow(self.window) };
    }

    /// Restores and focuses the window from the system tray.
    pub(crate) fn show_from_tray(&mut self) {
        // SAFETY: live main-thread SDL_Window.
        unsafe {
            SDL_ShowWindow(self.window);
            if SDL_GetWindowFlags(self.window) & SDL_WINDOW_MINIMIZED != 0 {
                SDL_RestoreWindow(self.window);
            }
            SDL_RaiseWindow(self.window);
        }
        self.window_changed = true;
    }

    pub(crate) fn shutdown(&mut self) {
        // Remove the tray icon and release the UI feedback audio stream immediately before
        // shutdown/SDL_Quit so no orphan icon or dangling SDL audio stream stays behind.
        self.tray.destroy();
        self.ui_feedback.suspend_for_stream();
        self.hosts.cancel_wake();
        self.wake_relay_worker.stop_and_join();
        self.save_edits();
        self.network_test = None;
        // Its decoders may run on the renderer's device, which goes with the process.
        self.latency_bench.finish();
        self.launcher.latency_bench = self.latency_bench.state();
        // Its input closes now; the process going closes it too.
        if let Some(companion) = self.second_screen.take() {
            companion.end();
            self.second_screen_gone();
        }
        // The PC's automatic bitrate goes off after the window has gone, not with the process.
        self.teardown_kms_hdr_calibration();
        self.gui_back_from_overlay();
        let mut abr_stops: Vec<_> = self.abr_stops.drain(..).map(|(_, stop)| stop).collect();
        let (stop, teardown) = match self.streaming.take() {
            Some((streaming, _)) => streaming.finish(self.window, &mut self.pads),
            None => (None, stream::Teardown::none()),
        };
        abr_stops.extend(stop);
        self.push_teardown(teardown);
        // Sessions an attempt set aside to stop (a recovery that gave up, a previous stop that
        // timed out) are the app's to join too.
        for ended in self.attempts.drain_teardowns() {
            self.push_teardown(ended);
        }
        self.save_hosts_and_place();
        self.pads.close_all();
        self.hdr_cal_painter.release();
        self.gui.destroy();
        let teardowns_pending = self.teardowns_busy();
        let quits_pending = self.hosts.has_pending_quits();
        if self.attempts.is_busy() || self.probe.is_some() || !self.ending_probes.is_empty() || teardowns_pending || quits_pending {
            // Ending a launch or its decoder checks can take seconds: the window goes now rather
            // than sitting frozen meanwhile.
            // SAFETY: the window run() created, still alive.
            unsafe { SDL_HideWindow(self.window) };
        }
        // The connect thread and the decoder checks may be using the renderer's GPU device (a
        // decoder being made on it), so every launch in progress or ending ends first, and a
        // session one started stops, before the renderer goes.
        let wait = stream::LEAVE_WAIT;
        let deadline = Instant::now() + wait;
        let mut checks_stopped = self.probe.take().is_none_or(|probe| probe.finish_until(deadline));
        for probe in std::mem::take(&mut self.ending_probes) {
            checks_stopped &= probe.finish_until(deadline);
        }
        let (renderer, window) = (self.renderer, self.window);
        // A session that stops from here on (a teardown, a launch ending into a reconnect) parks no
        // decoder for the reconnect: the renderer's device is going.
        stream::decoder_cache::retire();
        if !checks_stopped {
            eprintln!("nightjar: a decoder check did not end within {} ms of leaving; the window and its GPU device stay until the process exits, as it may still be using them", wait.as_millis());
        }
        // A session stopping on its own thread joins the decoder and audio threads that used the
        // renderer: they end before it goes, within the same leaving deadline.
        // `join_teardowns`, not `Iterator::all`: every handle is attempted (no
        // short-circuit drop of the rest) and the unfinished ones stay in
        // `self.teardowns`, never dropped while their sessions still stop.
        let teardowns_joined =
            self.join_teardowns(deadline.saturating_duration_since(Instant::now()));
        if !teardowns_joined {
            eprintln!("nightjar: a stream's teardown did not end within {} ms of leaving; the window and its GPU device stay until the process exits, as it may still be using them", wait.as_millis());
        }
        // The launches are cancelled and waited for either way; the renderer goes only when no
        // decoder check is still inside a call that may use it.
        stream::end_all_before(self.attempts.take_all(), deadline.saturating_duration_since(Instant::now()), || {
            // A decoder kept for a reconnect borrows or holds the renderer's device: it goes
            // before it, after the teardowns and launches above ended, which may have parked one.
            if checks_stopped && teardowns_joined && stream::decoder_cache::clear(deadline) {
                // SAFETY: tearing down what run() created, with nothing else using it any more.
                unsafe {
                    crate::sdl::destroy_renderer(renderer);
                    SDL_DestroyWindow(window);
                    // A controller's Bluetooth audio, dropped with the pads above, may still be
                    // inside a write on its own HID handle.
                    nightjar_desktop_media::dualsense_bt_audio::settle(deadline.saturating_duration_since(Instant::now()));
                    SDL_Quit();
                }
            }
        });
        for stop in abr_stops { stop.wait(); }
        self.hosts.wait_quits(deadline.saturating_duration_since(Instant::now()));
    }

    /// Drops the saved library of a PC that is unpaired or removed.
    pub(crate) fn forget_library(&self, host: u64) {
        if let Some(unique_id) = self.hosts.get(host).map(|h| h.record.unique_id.clone()).filter(|id| !id.is_empty()) {
            self.store.forget_library(&unique_id);
        }
    }

    pub(crate) fn save_hosts(&mut self) {
        if let Err(e) = self.host_store.save_records(&self.hosts.records()) {
            eprintln!("nightjar: saving hosts failed: {e}");
            self.save_failed();
        }
    }

    /// Says once a run that a save failed, with the folder Nightjar could not write to: without
    /// it a read-only config folder drops every change at the next start without a word. The
    /// change itself stays for this run. The log keeps every failure.
    pub(crate) fn save_failed(&mut self) {
        if !first_save_failure(&mut self.save_failed_told) {
            return;
        }
        self.launcher.notify(tr("Changes could not be saved"), save_failed_text(self.store.dir()));
    }

    /// Keeps a session's teardown for the joins before a renderer switch or the exit, dropping the
    /// ones that already ended instead of letting the list grow with every stream.
    pub(crate) fn push_teardown(&mut self, teardown: stream::Teardown) {
        self.teardowns.retain(|kept| !kept.finished());
        self.teardowns.push(teardown);
    }

    /// The sessions still stopping, for a launch to wait on: its connect thread joins them before
    /// its first request, as a reconnect joins the session it replaces, and hands back the ones
    /// still running after its wait (`Attempts::drain_teardowns`). While it holds them the attempt
    /// itself is what keeps a renderer switch and the exit waiting.
    pub(crate) fn take_stopping(&mut self) -> Vec<stream::Teardown> {
        self.teardowns.retain(|kept| !kept.finished());
        std::mem::take(&mut self.teardowns)
    }

    /// Whether a session is still stopping on the renderer's GPU device: finished teardowns are
    /// dropped, and the rest block a renderer switch or the exit as a start that has ended does.
    pub(crate) fn teardowns_busy(&mut self) -> bool {
        stream::prune_teardowns(&mut self.teardowns)
    }

    /// Waits up to `wait` for the sessions still stopping to end. False says one is still using the
    /// renderer's device; its handle is kept for the next wait or the exit, never dropped.
    pub(crate) fn join_teardowns(&mut self, wait: std::time::Duration) -> bool {
        let deadline = Instant::now() + wait;
        let mut still = Vec::new();
        let mut stopped = true;
        for mut teardown in std::mem::take(&mut self.teardowns) {
            if !teardown.join_until(deadline) {
                stopped = false;
                still.push(teardown);
            }
        }
        self.teardowns = still;
        stopped
    }

    /// Adds the PC a pairing link names and pairs with its one-time PIN and certificate.
    pub(crate) fn pair_link(&mut self, link: rubylight_protocol::pairing_uri::PairingUri) {
        let id = self.hosts.add_manual(&link.host, Some(link.port));
        self.save_hosts();
        self.launcher.dialog = Dialog::Pairing { host: id, pin: String::new() };
        self.hosts.pair_link(id, link);
    }

    /// Opens an invite to play over the internet: the PC is looked for, paired as a guest and
    /// added; the answer closes the progress dialog.
    pub(crate) fn redeem_invite(&mut self, link: rubylight_protocol::invite_uri::InviteUri) {
        let name = link.shown_name();
        let name = if name.is_empty() {
            tr("the PC").to_owned()
        } else {
            name
        };
        self.launcher.dialog = Dialog::Inviting { name };
        self.hosts.redeem_invite(link);
    }

    /// Shows a link the system opened with Nightjar, once nothing else is in the way: a stream
    /// (this runs only between them), a stream being started, an open dialog or the PIN screen.
    fn open_waiting_link(&mut self) {
        if self.attempts.is_connecting() || self.network_launch.is_some() || self.probe.is_some() || !self.launcher.can_open_link() {
            return;
        }
        let Some(link) = self.links.take() else { return };
        // SAFETY: window calls on the main thread with a live window.
        unsafe {
            SDL_ShowWindow(self.window);
            if SDL_GetWindowFlags(self.window) & SDL_WINDOW_MINIMIZED != 0 {
                SDL_RestoreWindow(self.window);
            }
            SDL_RaiseWindow(self.window);
        }
        self.launcher.open_link(&link);
    }

    /// Add PC: an address adds the PC; a QR pairing link adds it and pairs with the link's
    /// one-time PIN and certificate, at once: it was typed or pasted here on purpose.
    fn add_entry(&mut self, text: &str) {
        match hosts::parse_entry(text) {
            Ok(hosts::Entry::Address(address, port)) => {
                self.hosts.add_manual(&address, port);
                self.save_hosts();
            }
            Ok(hosts::Entry::Link(link)) => self.pair_link(*link),
            // Typed or pasted here on purpose: asked about all the same, as it can come from anyone.
            Ok(hosts::Entry::Invite(link)) => {
                self.launcher.dialog = Dialog::ConfirmInvite { link, shown: None }
            }
            // The link holds a PIN and passphrase: it is not shown back.
            Err(hosts::LINK_INVALID) => self
                .launcher
                .message(tr("Could not pair"), tr(hosts::LINK_INVALID)),
            Err(hosts::INVITE_INVALID) => self.launcher.message(
                tr("Could not join over the internet"),
                tr(hosts::INVITE_INVALID),
            ),
            Err(why) => self.launcher.message(tr(why), text.trim()),
        }
    }
}

/// Saves the PC list, logging a failure (the caller tells the player once: [`App::save_failed`]).
pub(crate) fn save_hosts(store: &config::Store, hosts: &Hosts) -> std::io::Result<()> {
    let saved = nightjar_core::hosts::HostStore::open(store.dir())
        .with_read_only(store.is_read_only())
        .save_records(&hosts.records());
    if let Err(e) = &saved {
        eprintln!("nightjar: saving hosts failed: {e}");
    }
    saved
}

/// The words of a failed save: what happened, that the change lasts only this run, and what to
/// check. The folder is the config folder Nightjar could not write to.
pub(crate) fn save_failed_text(dir: &std::path::Path) -> String {
    trf("Nightjar could not write to {}. Changes apply until Nightjar closes, then go back to how they were; check that the folder is writable.", &[&dir.display()])
}

/// Whether this is the run's first failed save, the one the player is told: `told` then stays
/// true, so a read-only folder is said once instead of at every change.
pub(crate) fn first_save_failure(told: &mut bool) -> bool {
    !std::mem::replace(told, true)
}

/// Keeps the name chosen for a PC on this device, and saves it.
pub(crate) fn rename_host(hosts: &mut Hosts, store: &config::Store, id: u64, alias: &str) -> std::io::Result<()> {
    if hosts.rename(id, alias) {
        save_hosts(store, hosts)?;
    }
    Ok(())
}

/// Forgets a PC: its saved library, covers, recent games and favourites go with it.
pub(crate) fn remove_host(
    hosts: &mut Hosts,
    store: &config::Store,
    recents: &mut Vec<config::Recent>,
    favourites: &mut Vec<config::Favourite>,
    open_game: &mut Option<config::OpenGame>,
    id: u64,
) -> std::io::Result<()> {
    if let Some(unique_id) = hosts.get(id).map(|h| h.record.unique_id.clone()).filter(|id| !id.is_empty()) {
        crate::hosts::hub_cache::clear_host_cache(store.dir(), &unique_id);
        (*recents, *favourites) = store.forget_host(&unique_id, recents, favourites);
        *open_game = store.open_play().game;
    }
    hosts.remove(id);
    save_hosts(store, hosts)
}

/// Minimum analog stick magnitude on `LEFTX`/`LEFTY` that breaks an idle launcher out of
/// `wait_launcher_events` when no navigation stick is held (navigation engages above 24000 and
/// releases below 12000; 16000 filters stick drift and trigger rest noise, #179).
pub(crate) const LAUNCHER_AXIS_WAKE_THRESHOLD: u16 = 16000;

/// Whether `event` is a real stream-waking event rather than background joystick poll completion,
/// raw duplicate joystick traffic, passive sensor noise, or sub-delta stick drift (`pad_active`:
/// whether `PadActivity` classified a gamepad axis/sensor event as active, #179).
pub(crate) fn stream_event_wakes_wait(
    kind: SDL_EventType,
    pad_event_active: bool,
    motion_forwarded: bool,
) -> bool {
    match kind {
        SDL_EVENT_GAMEPAD_UPDATE_COMPLETE
        | SDL_EVENT_GAMEPAD_REMAPPED
        | SDL_EVENT_GAMEPAD_STEAM_HANDLE_UPDATED
        | SDL_EVENT_JOYSTICK_AXIS_MOTION
        | SDL_EVENT_JOYSTICK_BALL_MOTION
        | SDL_EVENT_JOYSTICK_HAT_MOTION
        | SDL_EVENT_JOYSTICK_BUTTON_DOWN
        | SDL_EVENT_JOYSTICK_BUTTON_UP
        | SDL_EVENT_JOYSTICK_ADDED
        | SDL_EVENT_JOYSTICK_REMOVED
        | SDL_EVENT_JOYSTICK_UPDATE_COMPLETE
        | SDL_EVENT_SENSOR_UPDATE => false,
        SDL_EVENT_GAMEPAD_SENSOR_UPDATE => motion_forwarded && pad_event_active,
        SDL_EVENT_GAMEPAD_AXIS_MOTION => pad_event_active,
        _ => true,
    }
}

/// Whether a launcher event should break out of [`App::wait_launcher_events`] and redraw a frame
/// immediately. Passive controller sensor ticks, raw joystick/update-complete events ignored by
/// the launcher, and sub-threshold stick noise stay inside the wait loop when Controller Test is
/// not open (Nightjar #179).
pub(crate) fn launcher_event_wakes_frame(
    event: &SDL_Event,
    controller_test: bool,
    stick_held: bool,
) -> bool {
    if controller_test {
        return true;
    }
    // SAFETY: union members read according to SDL event type.
    unsafe {
        match SDL_EventType(event.r#type) {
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
            | SDL_EVENT_JOYSTICK_UPDATE_COMPLETE => false,
            SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                let nav_axis = matches!(
                    SDL_GamepadAxis(i32::from(event.gaxis.axis)),
                    SDL_GAMEPAD_AXIS_LEFTX | SDL_GAMEPAD_AXIS_LEFTY
                );
                nav_axis
                    && (stick_held
                        || event.gaxis.value.unsigned_abs() > LAUNCHER_AXIS_WAKE_THRESHOLD)
            }
            _ => true,
        }
    }
}

/// Rounds a positive wait up to whole milliseconds so a sub-millisecond remainder never truncates
/// to `0` and turns `SDL_WaitEventTimeout` into a non-blocking busy-spin (Nightjar #179).
pub(crate) fn ceil_ms(duration: Duration) -> i32 {
    duration.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32
}

/// Next `SDL_WaitEventTimeout` slice inside [`App::wait_launcher_events`].
pub(crate) fn launcher_wait_slice_ms(remaining: Duration, pad_wait: Duration) -> i32 {
    ceil_ms(remaining.min(pad_wait))
}

/// Adaptive polling cadence for `SDL_UpdateJoysticks()` with `SDL_HINT_AUTO_UPDATE_JOYSTICKS=0`.
///
/// SDL3's automatic joystick update forces `SDL_WaitEventTimeout` to wake every 1 ms whenever
/// any controller is open (always true on Steam Deck and Windows handhelds), even in an idle
/// launcher or while streaming with keyboard and mouse. Polling explicitly keeps active gameplay
/// responsive while cutting idle wakeups dramatically.
#[derive(Debug, Default)]
pub(crate) struct PadPoll {
    last_poll: Option<Instant>,
    last_activity: Option<Instant>,
    /// Last monotonic µs timestamp observed from `DirectMotion::last_pad_activity_us()`.
    last_direct_us: u64,
}

impl PadPoll {
    /// Hotplug check when no controllers are open (or controllers are disabled for a stream).
    pub(crate) const ENUM_INTERVAL: Duration = Duration::from_secs(2);
    /// Launcher UI cadence when a controller is connected and the window is visible.
    pub(crate) const LAUNCHER_INTERVAL: Duration = Duration::from_millis(16);
    /// Launcher cadence while minimized or hidden.
    pub(crate) const LAUNCHER_HIDDEN_INTERVAL: Duration = Duration::from_millis(250);
    /// Stream cadence while a controller was used recently: 1000 Hz, as SDL's own poll.
    pub(crate) const STREAM_ACTIVE_INTERVAL: Duration = Duration::from_millis(1);
    /// Stream cadence while open controllers have been idle (mouse/keyboard play, cutscenes): the
    /// first input after a pause waits at most this long.
    pub(crate) const STREAM_IDLE_INTERVAL: Duration = Duration::from_millis(4);
    /// How long after the last controller input the stream stays on `STREAM_ACTIVE_INTERVAL`.
    pub(crate) const ACTIVE_HOLD: Duration = Duration::from_secs(1);

    /// Target polling interval for the current state.
    pub(crate) fn interval(&self, now: Instant, pads_open: bool, streaming: bool, sends_to_stream: bool, window_seen: bool) -> Duration {
        if !pads_open {
            return Self::ENUM_INTERVAL;
        }
        if !streaming {
            return if window_seen { Self::LAUNCHER_INTERVAL } else { Self::LAUNCHER_HIDDEN_INTERVAL };
        }
        if !sends_to_stream {
            return Self::ENUM_INTERVAL;
        }
        if self.last_activity.is_some_and(|at| now.saturating_duration_since(at) < Self::ACTIVE_HOLD) {
            Self::STREAM_ACTIVE_INTERVAL
        } else {
            Self::STREAM_IDLE_INTERVAL
        }
    }

    /// How long until the next `SDL_UpdateJoysticks()` call is due (`Duration::ZERO` when due now).
    pub(crate) fn next_in(&self, now: Instant, pads_open: bool, streaming: bool, sends_to_stream: bool, window_seen: bool) -> Duration {
        let Some(last) = self.last_poll else {
            return Duration::ZERO;
        };
        let interval = self.interval(now, pads_open, streaming, sends_to_stream, window_seen);
        interval.saturating_sub(now.saturating_duration_since(last))
    }

    /// Marks that `SDL_UpdateJoysticks()` just ran.
    pub(crate) fn polled(&mut self, now: Instant) {
        self.last_poll = Some(now);
    }

    /// Records controller input (or a controller connect) so streaming uses the active cadence.
    pub(crate) fn note_activity(&mut self, now: Instant) {
        self.last_activity = Some(now);
    }

    /// Syncs controller events handled directly by `DirectMotion`'s event filter during present
    /// (those events are consumed by the filter and never reach the main loop).
    pub(crate) fn sync_direct(&mut self, direct_pad_us: u64, now: Instant) {
        if direct_pad_us != 0 && direct_pad_us != self.last_direct_us {
            self.last_direct_us = direct_pad_us;
            self.note_activity(now);
        }
    }
}

/// How `stream_frame` waits out a short duration: `SDL_WaitEventTimeout` above 1.5 ms,
/// and `SDL_DelayNS` (kernel high-resolution timer, no CPU busy-spin) for sub-1.5 ms tails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StreamSleep {
    /// Wait for SDL events up to this many milliseconds.
    EventTimeoutMs(i32),
    /// Kernel timer sleep for this many nanoseconds (clamped >= 1 us so Windows' waitable timer
    /// never rounds a positive sub-microsecond wait to zero).
    DelayNs(u64),
}

pub(crate) fn stream_sleep(duration: Duration, pad_wait: Option<Duration>) -> StreamSleep {
    if duration > Duration::from_micros(1500) {
        let frame_ms = (duration.as_micros() / 1000).saturating_sub(1).max(1).min(i32::MAX as u128) as i32;
        let ms = match pad_wait {
            Some(pad) => frame_ms.min(ceil_ms(pad).max(1)),
            None => frame_ms,
        };
        StreamSleep::EventTimeoutMs(ms)
    } else {
        StreamSleep::DelayNs((duration.as_nanos() as u64).max(1_000))
    }
}

pub(super) fn controllers_allowed_for(
    s: &Streaming,
    window: *mut SDL_Window,
    background_controllers: bool,
) -> bool {
    // SAFETY: the window lives as long as the app.
    let focused = unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0 };
    s.sends_controllers() && !s.mic_only() && (focused || background_controllers)
}

impl App {
    /// Updates `pad_activity` and bumps `pad_poll` when `event` is real controller input or hotplug;
    /// returns whether `event` was active controller motion/buttons.
    pub(super) fn note_gamepad_activity(&mut self, event: &SDL_Event) -> bool {
        // SAFETY: union members read by SDL event type.
        let kind = SDL_EventType(unsafe { event.r#type });
        if kind == SDL_EVENT_GAMEPAD_REMOVED {
            self.pad_activity.remove_pad(unsafe { event.gdevice.which.0 });
            return false;
        }
        let active = kind == SDL_EVENT_GAMEPAD_ADDED || self.pad_activity.is_active(event);
        if active {
            self.pad_poll.note_activity(Instant::now());
        }
        active
    }

    pub(super) fn stream_controllers_allowed(&self) -> bool {
        let Some((s, _)) = self.streaming.as_ref() else {
            return false;
        };
        controllers_allowed_for(s, self.window, self.launcher.settings.background_controllers)
    }

    fn poll_stream_event(&mut self, event: &SDL_Event) -> bool {
        let kind = SDL_EventType(unsafe { event.r#type });
        let pad_allowed = self.stream_controllers_allowed();
        let pad_event_active = pad_allowed
            && matches!(
                kind,
                SDL_EVENT_GAMEPAD_AXIS_MOTION | SDL_EVENT_GAMEPAD_SENSOR_UPDATE
            )
            && self.pad_activity.is_active(event);
        if pad_event_active {
            self.pad_poll.note_activity(Instant::now());
        }
        let motion_forwarded = pad_allowed && self.pads.motion;
        self.dispatch_stream_event(event);
        let woke = if !pad_allowed
            && matches!(
                kind,
                SDL_EVENT_GAMEPAD_BUTTON_DOWN
                    | SDL_EVENT_GAMEPAD_BUTTON_UP
                    | SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN
                    | SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION
                    | SDL_EVENT_GAMEPAD_TOUCHPAD_UP
                    | SDL_EVENT_GAMEPAD_AXIS_MOTION
                    | SDL_EVENT_GAMEPAD_SENSOR_UPDATE
            ) {
            false
        } else {
            stream_event_wakes_wait(kind, pad_event_active, motion_forwarded)
        };
        woke
            || !self.running
            || self.screenshot_requested
            || self
                .streaming
                .as_ref()
                .is_none_or(|(s, _)| s.exit.is_some() || s.needs_redraw || s.guide_menu_pending())
    }

    fn poll_launcher_event(&mut self, event: &SDL_Event) -> bool {
        let controller_test =
            self.launcher.screen == Screen::Controllers && self.launcher.controller_test;
        let woke = launcher_event_wakes_frame(event, controller_test, self.stick_nav.any_held());
        self.latency_input(event);
        self.handle_launcher_event(event);
        woke
    }

    /// Polls launcher events with adaptive joystick cadence instead of SDL's 1000 Hz wakeup.
    /// Loops internally across 16 ms joystick poll slices until either a waking event arrives or
    /// `timeout` elapses, avoiding redundant launcher redraws while a controller sits idle (#179).
    pub(super) fn wait_launcher_events(&mut self, timeout: i32, seen: bool) {
        #[cfg(target_os = "ios")]
        {
            let _ = timeout;
            let now = Instant::now();
            let pads_open = !self.pads.pads.is_empty();
            if self.pad_poll.next_in(now, pads_open, false, false, seen).is_zero() {
                // SAFETY: SDL joystick update on the main thread.
                unsafe { SDL_UpdateJoysticks() };
                self.pad_poll.polled(now);
            }
            let queued = std::mem::take(&mut self.pending_ios_events);
            for event in queued {
                let _ = self.poll_launcher_event(&event);
            }
            // SAFETY: non-blocking event drain inside UIKit's SDL_AppIterate callback.
            let mut event: SDL_Event = unsafe { std::mem::zeroed() };
            while unsafe { SDL_PollEvent(&mut event) } {
                let _ = self.poll_launcher_event(&event);
            }
            return;
        }
        #[cfg(not(target_os = "ios"))]
        {
            let deadline = if timeout > 0 {
                Some(Instant::now() + Duration::from_millis(timeout as u64))
            } else {
                None
            };
            loop {
                let now = Instant::now();
                let pads_open = !self.pads.pads.is_empty();
                if self.pad_poll.next_in(now, pads_open, false, false, seen).is_zero() {
                    // SAFETY: SDL joystick update on the main thread.
                    unsafe { SDL_UpdateJoysticks() };
                    self.pad_poll.polled(now);
                }
                // SAFETY: event polling on the main thread.
                let mut event: SDL_Event = unsafe { std::mem::zeroed() };
                let mut woke = false;
                while unsafe { SDL_PollEvent(&mut event) } {
                    woke |= self.poll_launcher_event(&event);
                }
                if woke || !self.running {
                    return;
                }
                let Some(deadline) = deadline else {
                    return;
                };
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return;
                }
                let pad_wait =
                    self.pad_poll.next_in(Instant::now(), !self.pads.pads.is_empty(), false, false, seen);
                if pad_wait.is_zero() {
                    continue;
                }
                let slice = launcher_wait_slice_ms(remaining, pad_wait).max(1);
                // SAFETY: event polling on the main thread.
                if unsafe { SDL_WaitEventTimeout(&mut event, slice) } {
                    woke |= self.poll_launcher_event(&event);
                    while unsafe { SDL_PollEvent(&mut event) } {
                        woke |= self.poll_launcher_event(&event);
                    }
                    if woke || !self.running {
                        return;
                    }
                }
            }
        }
    }

    /// Waits for stream events or the next present time, using `SDL_DelayNS` for sub-1.5 ms tails
    /// (and `SDL_DelayPrecise` only for Beam Race) with adaptive joystick polling.
    pub(super) fn wait_stream_events(
        &mut self,
        wait: stream::Wait,
        menu_frame: Duration,
        menu_visible: bool,
        pad_active: bool,
        direct_pad_us: u64,
    ) {
        let now = Instant::now();
        self.pad_poll.sync_direct(direct_pad_us, now);
        #[cfg(target_os = "ios")]
        {
            let _ = (wait, menu_frame, menu_visible);
            let pads_open = !self.pads.pads.is_empty();
            if self.pad_poll.next_in(now, pads_open, true, pad_active, true).is_zero() {
                // SAFETY: SDL joystick update on the main thread.
                unsafe { SDL_UpdateJoysticks() };
                self.pad_poll.polled(now);
            }
            let queued = std::mem::take(&mut self.pending_ios_events);
            for event in queued {
                let _ = self.poll_stream_event(&event);
            }
            // SAFETY: non-blocking event drain inside UIKit's SDL_AppIterate callback.
            let mut event: SDL_Event = unsafe { std::mem::zeroed() };
            while unsafe { SDL_PollEvent(&mut event) } {
                let _ = self.poll_stream_event(&event);
            }
            return;
        }
        #[cfg(not(target_os = "ios"))]
        // SAFETY: event calls on the main thread.
        unsafe {
            let mut event: SDL_Event = std::mem::zeroed();
            let pads_open = !self.pads.pads.is_empty();
            if self.pad_poll.next_in(now, pads_open, true, pad_active, true).is_zero() {
                SDL_UpdateJoysticks();
                self.pad_poll.polled(now);
            }
            let mut woke = false;
            while SDL_PollEvent(&mut event) {
                woke |= self.poll_stream_event(&event);
            }
            if woke {
                return;
            }
            match wait {
                stream::Wait::Now => {}
                stream::Wait::For(duration) => {
                    // A held direction in the stream menu wakes the loop for its next step.
                    let duration = self.nav_repeat.next(now).map_or(duration, |next| duration.min(next + Duration::from_millis(1)));
                    // An animating menu wakes it for egui's next frame, at most once per refresh.
                    let duration = match self.gui.repaint_in(menu_frame) {
                        Some(wait) if menu_visible => duration.min(wait),
                        _ => duration,
                    };
                    let deadline = Instant::now() + duration;
                    loop {
                        let now = Instant::now();
                        let remaining = deadline.saturating_duration_since(now);
                        if remaining.is_zero() {
                            break;
                        }
                        let pads_open = !self.pads.pads.is_empty();
                        if self.pad_poll.next_in(now, pads_open, true, pad_active, true).is_zero() {
                            SDL_UpdateJoysticks();
                            self.pad_poll.polled(now);
                            while SDL_PollEvent(&mut event) {
                                woke |= self.poll_stream_event(&event);
                            }
                            if woke {
                                return;
                            }
                            continue;
                        }
                        let pad_wait = (pads_open && pad_active)
                            .then(|| self.pad_poll.next_in(now, pads_open, true, pad_active, true));
                        match stream_sleep(remaining, pad_wait) {
                            StreamSleep::EventTimeoutMs(ms) => {
                                if SDL_WaitEventTimeout(&mut event, ms) {
                                    woke |= self.poll_stream_event(&event);
                                    while SDL_PollEvent(&mut event) {
                                        woke |= self.poll_stream_event(&event);
                                    }
                                    if woke {
                                        return;
                                    }
                                }
                            }
                            StreamSleep::DelayNs(ns) => {
                                SDL_DelayNS(ns);
                                break;
                            }
                        }
                    }
                }
            }
            let after = Instant::now();
            if self.pad_poll.next_in(after, !self.pads.pads.is_empty(), true, pad_active, true).is_zero() {
                SDL_UpdateJoysticks();
                self.pad_poll.polled(after);
            }
            while SDL_PollEvent(&mut event) {
                let _ = self.poll_stream_event(&event);
            }
        }
    }
}

#[cfg(test)]
pub(crate) use win_renderer::windows_needs_linear;

#[cfg(test)]
mod tests;
