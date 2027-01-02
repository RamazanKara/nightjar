//! What the app does: the methods of `App`, whose state and main loop are in main.rs.
//!
//! Here: saving, shutting down, pairing links and adding a PC. The rest by area: the launcher's events
//! and frames (`launcher`), what a page asks for (`command`), the window's renderer (`renderer`), starting
//! a stream (`launch`), a running stream (`session`) and what is drawn over the picture (`overlay`).

use super::*;

pub(crate) mod auto_rate;
pub(crate) mod backup;
mod command;
mod control;
mod control_center;
mod dropped_files;
mod launch;
mod launch_probe;
mod launcher;
mod magnifier;
mod overlay;
mod renderer;
mod session;
mod split;
mod tips;
pub(crate) mod usb_plugged;
mod win_renderer;

pub(crate) use launch::*;
pub(crate) use launch_probe::*;
pub(crate) use launcher::*;
pub(crate) use overlay::*;
pub(crate) use renderer::*;
pub(crate) use session::*;
pub(crate) use split::*;

/// The name of app `app` on `host`: its entry in the PC's list, else its game in the PC's library.
fn app_name_of(host: &hosts::Host, app: i32) -> Option<String> {
    if let Apps::Loaded(apps) = &host.apps
        && let Some(entry) = apps.iter().find(|a| a.id == app)
    {
        return Some(entry.name.clone());
    }
    host.library()?
        .games
        .iter()
        .find(|g| g.app_id as i32 == app)
        .map(|g| g.title.clone())
}

impl App {
    fn save_edits(&mut self) {
        // Closing Nightjar is leaving it: a start within the grace time stays unlocked.
        if let Some(pin) = self.launcher.pin.as_mut() {
            pin.left();
            pin.flush();
        }
        if let Some(command) = self.launcher.screen.save_command() {
            self.command(command);
        }
    }

    fn save_hosts_and_place(&mut self) {
        self.save_hosts();
        // Under gamescope, or straight to the display, the window was never placed from the saved
        // place, so the desktop's stays. A fullscreen launcher keeps the windowed place saved
        // before it, and records the display it is on.
        if !handheld::fills_screen()
            && let Some(placement) =
                window_place::current(self.window, self.store.window_placement().as_ref())
            && let Err(e) = self.store.save_window_placement(&placement)
        {
            eprintln!("nightjar: window place not saved: {e}");
        }
    }

    /// Before an update's hand-over, with nothing streaming: the next Nightjar can read these files
    /// as soon as it starts (a new AppImage, or the old program after a setup that stopped), and
    /// would overwrite with what it read what shutdown writes only later.
    pub(crate) fn save_for_next_run(&mut self) {
        self.save_edits();
        self.save_hosts_and_place();
        // It has logged why.
        let _ = self.store.finish_saves();
    }

    pub(crate) fn should_sync_wake_relay(
        dirty: bool,
        synced: Option<(bool, bool, Option<usize>)>,
        key: (bool, bool, Option<usize>),
        busy: bool,
    ) -> bool {
        dirty || synced != Some(key) || busy
    }

    /// The update check follows the Beta releases switch. Turned on, it looks at once, unless the
    /// player keeps automatic checks off.
    pub(crate) fn sync_beta_releases(&mut self) {
        if self.streaming.is_none()
            && self.updates.set_beta(self.launcher.settings.beta_releases)
            && self.launcher.settings.check_updates
        {
            self.check_updates_now();
        }
    }

    pub(crate) fn check_updates_now(&mut self) {
        if self.updates.check_now() {
            self.launcher.update_status = self.updates.ui_status();
            self.launcher.toast(tr("Checking for updates…"));
        }
    }

    pub(crate) fn sync_wake_relay(&mut self) {
        // A language whose letters no system font draws queued its notice at startup
        // (`font_loader::note_missing_font`); show it once, beside its log line, like the
        // wake-relay result this sync already toasts.
        if self.streaming.is_none()
            && let Some(notice) = crate::font_loader::take_missing_font_notice()
        {
            self.launcher.toast(notice);
        }
        let enabled = self.launcher.settings.wake_relay
            && !cfg!(feature = "demo-library")
            && !second_screen::this_process();
        let streaming = self.streaming.is_some();
        let identity = self.hosts.identity();
        let key = (
            enabled,
            streaming,
            identity.map(|id| Arc::as_ptr(id) as usize),
        );
        let dirty = std::mem::replace(&mut self.wake_relay_dirty, false);
        if !Self::should_sync_wake_relay(
            dirty,
            self.wake_relay_synced,
            key,
            self.launcher.wake_relay.busy,
        ) {
            return;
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
        self.wake_relay_worker
            .sync(enabled, streaming, identity.cloned());
        self.launcher.wake_relay = self.wake_relay_worker.status();
        self.wake_relay_synced = Some(key);
    }

    /// Synchronizes the localhost MCP IPC bridge with live `Settings` (zero allocations when unchanged).
    pub(crate) fn sync_mcp_bridge(&mut self) {
        let s = &self.launcher.settings;
        let sig = (
            s.mcp_allow_requests,
            s.assistant_safety.cooldown_ms,
            s.assistant_safety.rate,
        );
        if sig == self.mcp_settings_sig {
            return;
        }
        self.mcp_settings_sig = sig;
        self.apply_mcp_bridge_config();
    }

    /// Explicitly retries starting the local MCP IPC bridge (triggered by the Settings Setup Card Retry button).
    pub(crate) fn retry_mcp_bridge(&mut self) {
        self.apply_mcp_bridge_config();
    }

    fn apply_mcp_bridge_config(&mut self) {
        let (held, status) = mcp_bridge::follow(
            &mut self.mcp_bridge,
            &self.launcher.settings,
            &self.mcp_bridge_cli,
            &self.waker,
        );
        if !held.is_empty()
            && let Some((streaming, _)) = self.streaming.as_mut()
        {
            streaming.release_agent_held(&held);
            streaming.raise_all_keys();
            streaming.needs_redraw = true;
        }
        if self.mcp_bridge.is_none() {
            // Nothing keeps these current any more.
            self.launcher.assist = ui::AssistView::default();
            self.overlay.agent_hud = None;
            self.overlay.measurement_grant = None;
            self.overlay.agent_banner_rect = None;
            let _ = self.overlay.reset_agent_banner_all();
        }
        if let (Some(bridge), Some(pin)) = (&self.mcp_bridge, &mut self.launcher.pin) {
            bridge.watch_pin(pin);
        }
        self.launcher.mcp_bridge_status = status;
    }

    /// Keeps the AI troubleshooting card current and tells the player when an assistant waits
    /// for an answer.
    pub(crate) fn sync_assist(&mut self) {
        let Some(bridge) = &self.mcp_bridge else {
            return;
        };
        // A PIN screen disables requests synchronously. Unlocking allows a new
        // question only. Focus and minimization never revoke measurements.
        let assist = bridge.assist();
        if self.launcher.settings.mcp_allow_requests
            && !self.launcher.pin.as_ref().is_some_and(pin_ui::PinLock::up)
            && !assist.enabled()
        {
            assist.set_enabled(true);
        }
        let Some(view) = assist.view(self.assist_viewed) else {
            return;
        };
        self.assist_viewed = Some(Instant::now());
        self.window_changed |= self.launcher.assist.access != view.access;
        let notice = view.new_since(&self.launcher.assist);
        self.launcher.assist = view;
        let Some(notice) = notice else {
            return;
        };
        match self.streaming.as_mut() {
            Some((streaming, _)) => streaming.add_toast(tr(notice)),
            None => self.launcher.toast(tr(notice)),
        }
    }

    /// Keep the scope visible in the task switcher while the player uses another app.
    pub(crate) fn sync_assist_title(&mut self) {
        let title = assist::title(
            &self.launcher.assist,
            self.overlay
                .agent_hud
                .as_ref()
                .is_some_and(|hud| hud.active),
            self.launcher.pin.as_ref().is_some_and(pin_ui::PinLock::up),
        );
        if title != self.assist_title && !self.window.is_null()
            && let Ok(text) = std::ffi::CString::new(title.unwrap_or("Nightjar"))
            // SAFETY: this is the main thread and the window and string are live.
            && unsafe { SDL_SetWindowTitle(self.window, text.as_ptr()) }
        {
            self.assist_title = title;
        }
    }

    /// The player's click on the AI troubleshooting card.
    pub(crate) fn assist_click(&mut self, click: &ui::AssistClick) {
        let Some(bridge) = self.mcp_bridge.as_ref() else {
            return;
        };
        if matches!(
            click,
            ui::AssistClick::Allow(_)
                | ui::AssistClick::Right(_, _, true)
                | ui::AssistClick::Apply(_)
                | ui::AssistClick::Undo(_)
        ) && bridge.decisions_blocked()
        {
            self.launcher
                .toast(tr("Pause control and wait ten seconds before deciding."));
            return;
        }
        let store = &self.store;
        let mut saved = None;
        let done = bridge
            .assist()
            .click(click, &self.launcher.settings, |next| {
                store.save_settings(&next).map_err(|e| e.to_string())?;
                saved = Some(next);
                Ok(())
            });
        if let Some(settings) = saved {
            self.launcher.settings = settings;
            // The rest of a save: what else follows the settings.
            self.command(ui::Command::SaveSettings);
        }
        self.sync_assist();
        match done {
            Ok(()) if matches!(click, ui::AssistClick::Apply(_) | ui::AssistClick::Undo(_)) => {
                self.launcher
                    .toast(tr("Saved. It counts from the next stream."));
            }
            Ok(()) => {}
            Err(refusal) => self.launcher.toast(ui::assist_refusal(&refusal)),
        }
    }

    /// Synchronizes the optional system tray icon with `minimize_to_tray` and live wake relay state.
    pub(crate) fn sync_tray(&mut self) {
        let want_active = self.launcher.settings.minimize_to_tray
            && !cfg!(any(target_os = "ios", target_os = "tvos"))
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
        if !self.tray.is_active() {
            return;
        }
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
        let closes_app =
            self.cli.as_ref().is_some_and(|c| c.launch.quit_on_exit) || self.autostream.is_some();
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
        self.ui_feedback.suspend_for_stream();
        self.pads.stop_rumble();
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
        self.launcher.plugin_background(false);
        self.window_changed = true;
    }

    /// Runs the end command of every stream, launch or pending replacement this process still
    /// holds, so a graceful exit counts as an end; a killed process leaves its note instead.
    fn finish_client_commands(&mut self) {
        if let Some((streaming, _)) = self.streaming.as_ref() {
            streaming.plan.client_commands.end();
        }
        if let Some(split) = &self.split {
            split.finish_client_commands();
        }
        #[cfg(any(windows, target_os = "linux"))]
        if let Some(plan) = &self.recovery.pending_reconnect {
            plan.client_commands.end();
        }
        if let Some(plan) = self.pending_replace.as_ref() {
            plan.client_commands.end();
        }
        if let Some(commands) = self.pending_client_commands.as_ref() {
            commands.end();
        }
        self.attempts.finish_client_commands();
    }

    pub(crate) fn shutdown(&mut self) {
        // The second Nightjar gives Steam its choice of controller layouts back.
        self.steam_layout = Default::default();
        self.launcher.finish_plugins();
        // Remove the tray icon, stop any active controller test rumble, and release the UI
        // feedback audio stream immediately before shutdown/SDL_Quit so no orphan icon, stuck
        // rumble motor, or dangling SDL audio stream stays behind.
        self.finish_client_commands();
        self.pads.stop_rumble();
        if let Some(split) = &self.split {
            split.stop_rumble();
        }
        self.work.shutdown();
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
        self.overlay.disk_io.flush_and_join(
            &self.launcher.settings,
            &self.store,
            self.streaming.as_ref().map(|(s, _)| s),
            &self.waker,
        );
        if let Some(err) = self.overlay.disk_io.take_settings_error() {
            eprintln!("nightjar: saving settings failed: {err}");
        }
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
        // It has logged why.
        let _ = self.store.finish_saves();
        self.pads.close_all();
        self.hdr_cal_painter.release();
        self.gui.destroy();
        let teardowns_pending = self.teardowns_busy();
        let quits_pending = self.hosts.has_pending_quits();
        if self.attempts.is_busy()
            || self.probe.is_some()
            || !self.ending_probes.is_empty()
            || teardowns_pending
            || quits_pending
        {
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
        let mut checks_stopped = self
            .probe
            .take()
            .is_none_or(|probe| probe.finish_until(deadline));
        for probe in std::mem::take(&mut self.ending_probes) {
            checks_stopped &= probe.finish_until(deadline);
        }
        checks_stopped &= stream::pyrowave_mode::settings_probe_finish_until(deadline);
        let (renderer, window) = (self.renderer, self.window);
        // A session that stops from here on (a teardown, a launch ending into a reconnect) parks no
        // decoder for the reconnect: the renderer's device is going.
        stream::decoder_cache::retire();
        if !checks_stopped {
            eprintln!(
                "nightjar: a decoder check did not end within {} ms of leaving; the window and its GPU device stay until the process exits, as it may still be using them",
                wait.as_millis()
            );
        }
        // A session stopping on its own thread joins the decoder and audio threads that used the
        // renderer: they end before it goes, within the same leaving deadline.
        // `join_teardowns`, not `Iterator::all`: every handle is attempted (no
        // short-circuit drop of the rest) and the unfinished ones stay in
        // `self.teardowns`, never dropped while their sessions still stop.
        let teardowns_joined =
            self.join_teardowns(deadline.saturating_duration_since(Instant::now()));
        if !teardowns_joined {
            eprintln!(
                "nightjar: a stream's teardown did not end within {} ms of leaving; the window and its GPU device stay until the process exits, as it may still be using them",
                wait.as_millis()
            );
        }
        // The launches are cancelled and waited for either way; the renderer goes only when no
        // decoder check is still inside a call that may use it.
        stream::end_all_before(
            self.attempts.take_all(),
            deadline.saturating_duration_since(Instant::now()),
            || {
                // A decoder kept for a reconnect borrows or holds the renderer's device: it goes
                // before it, after the teardowns and launches above ended, which may have parked one.
                if checks_stopped && teardowns_joined && stream::decoder_cache::clear(deadline) {
                    // SAFETY: tearing down what run() created, with nothing else using it any more.
                    unsafe {
                        let destroyed = crate::sdl::destroy_renderer(renderer);
                        if destroyed {
                            SDL_DestroyWindow(window);
                        }
                        // A controller's Bluetooth audio, dropped with the pads above, may still be
                        // inside a write on its own HID handle.
                        nightjar_desktop_media::dualsense_bt_audio::settle(
                            deadline.saturating_duration_since(Instant::now()),
                        );
                        if destroyed {
                            SDL_Quit();
                        } else {
                            eprintln!(
                                "nightjar: deferred Vulkan decode cleanup on the renderer's GPU device did not settle; the window and SDL stay until the process exits"
                            );
                        }
                    }
                }
            },
        );
        for stop in abr_stops {
            stop.wait();
        }
        self.hosts
            .wait_quits(deadline.saturating_duration_since(Instant::now()));
    }

    /// Drops the saved library of a PC that is unpaired or removed.
    pub(crate) fn forget_library(&self, host: u64) {
        if let Some(unique_id) = self
            .hosts
            .get(host)
            .map(|h| h.record.unique_id.clone())
            .filter(|id| !id.is_empty())
        {
            self.store.forget_library(&unique_id);
        }
    }

    pub(crate) fn save_hosts(&mut self) {
        if save_hosts(&self.store, &self.hosts).is_err() {
            self.save_failed();
        }
    }

    pub(crate) fn set_device_hidden(&mut self, key: String, hidden: bool) {
        let keys = self.launcher.device_visibility(key, hidden);
        match self.store.save_hidden_devices(&keys) {
            Ok(()) => self.launcher.saved_device_visibility(keys),
            Err(e) => {
                eprintln!("nightjar: could not save hidden devices: {e}");
                self.save_failed();
            }
        }
    }

    /// Says once a run that a save failed, with the folder Nightjar could not write to: without
    /// it a read-only config folder drops every change at the next start without a word. The
    /// change itself stays for this run. The log keeps every failure.
    pub(crate) fn save_failed(&mut self) {
        if !first_save_failure(&mut self.save_failed_told) {
            return;
        }
        self.launcher.notify(
            tr("Changes could not be saved"),
            save_failed_text(self.store.dir()),
        );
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
        let id = self.hosts.add_linked(&link);
        self.save_hosts();
        self.launcher.ask(Dialog::Pairing {
            host: id,
            pin: String::new(),
        });
        self.hosts.pair_link(id, link);
    }

    /// Opens an invite to play over the internet: the PC is looked for, paired as a guest and
    /// added; the answer closes the progress dialog.
    pub(crate) fn redeem_invite(&mut self, link: rubylight_protocol::invite_uri::ParsedInvite) {
        let name = link.shown_name();
        let name = if name.is_empty() {
            tr("the PC").to_owned()
        } else {
            name
        };
        self.launcher.dialog = Dialog::Inviting { name, code: None };
        self.hosts.redeem_invite(link);
    }

    /// Shows a link the system opened with Nightjar, once nothing else is in the way: a stream
    /// (this runs only between them), a stream being started, an open dialog or the PIN screen.
    fn open_waiting_link(&mut self) {
        // A Mac can also receive a shortcut through the command line or another instance,
        // bypassing the SDL drop handler. A countdown must not keep its own shortcut waiting.
        #[cfg(target_os = "macos")]
        if self.apple_page_link_blocked() {
            self.links.discard_if(crate::apple_page_link::is_page_link);
        } else if self.open_play.run.is_some()
            && self
                .links
                .waits_with(|url| crate::apple_page_link::Destination::parse(url).is_some())
        {
            self.open_play.cancel_unarmed(&mut self.launcher.dialog);
        }
        let Some(link) = crate::play_link::take_waiting_link(
            &self.links,
            !self.launch_pending() && self.launcher.can_open_link(),
            || self.busy_for_play_link(),
        ) else {
            return;
        };
        self.show_from_tray();
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        if let Some(destination) = crate::apple_page_link::Destination::parse(&link) {
            self.open_apple_page(destination);
            return;
        }
        if rubylight_protocol::play_uri::PlayUri::is_link(&link) {
            self.open_play_link(&link);
        } else {
            self.launcher.open_link(&link);
        }
    }

    /// Add PC's camera closed with something: a pairing code pairs at once, as Add PC's pasted link
    /// does.
    pub(crate) fn qr_scanned(&mut self, scan: crate::ios_bridge::QrScan) {
        use crate::ios_bridge::QrScan;
        let refused = match &scan {
            QrScan::NotAllowed => Some(hosts::CAMERA_NOT_ALLOWED),
            QrScan::NoCamera => Some(hosts::NO_CAMERA),
            QrScan::Code(text) => hosts::scanned_code_refusal(text),
        };
        match (refused, scan) {
            (Some(why), _) => self.launcher.no_code_scanned(tr(why)),
            (None, QrScan::Code(text)) if self.launcher.locked() => self.links.put(text),
            (None, QrScan::Code(text)) => {
                self.launcher.dialog = Dialog::None;
                self.add_entry(&text);
            }
            (None, _) => {}
        }
    }

    /// The next answer of this PC starts its pairing, while the player stays on this page.
    pub(crate) fn pair_when_answered(&mut self, id: u64) {
        self.added = Some((id, self.launcher.screen, Instant::now() + ADDED_WAIT));
    }

    /// PC `id` has paired. If that began with "Pair again" on another card, it takes its place, once
    /// it is known to be that PC.
    pub(crate) fn paired_again(&mut self, id: u64) {
        let asked = self.pair_again;
        let Some((old, _)) = asked.filter(|(_, new)| self.hosts.canonical_id(*new) == id) else {
            return;
        };
        self.pair_again = None;
        if self.hosts.answers_at_address_of(id, old) {
            self.take_over_soon(old, id);
        }
    }

    /// PC `id` takes the place of the card `old` once [`Self::take_over_step`] knows it is that PC.
    pub(crate) fn take_over_soon(&mut self, old: u64, id: u64) {
        self.taking_over = Some((old, id, Instant::now() + ADAPTERS_WAIT));
    }

    /// Puts a PC that was paired again in the place of its old card. It waits for the PC's network
    /// adapters, because another PC can have the same name; one without the native API, which has no
    /// list of them, is taken by its name. Whether anything changed on screen.
    pub(crate) fn take_over_step(&mut self) -> bool {
        let Some((old, id, until)) = self.taking_over else {
            return false;
        };
        let id = self.hosts.canonical_id(id);
        // A settings page holds a copy that is saved when it closes, over what moves here.
        if let Screen::HostSettings(open) | Screen::AppSettings(open) = self.launcher.screen
            && [old, id].contains(&self.hosts.canonical_id(open))
        {
            return false;
        }
        if self.hosts.adapters_unread(old, id) {
            if Instant::now() < until {
                return false;
            }
            if self
                .hosts
                .get(id)
                .is_none_or(hosts::Host::may_list_adapters)
            {
                // The read failed or never came, so this can be another PC: both cards stay, and
                // "Pair again" compares them once more.
                self.taking_over = None;
                return false;
            }
        }
        self.taking_over = None;
        let replaced = replace_host(
            &mut self.hosts,
            &self.store,
            &mut self.launcher.recents,
            &mut self.launcher.favourites,
            &mut self.launcher.open_game,
            (old, id),
        );
        if replaced.is_err() {
            self.save_failed();
        }
        true
    }

    /// Starts pairing with a PC added by its address once it answers, as Android and webOS do, or
    /// says that nothing answered. Whether anything changed on screen.
    pub(crate) fn pair_added_step(&mut self) -> bool {
        let Some((id, page, until)) = self.added else {
            return false;
        };
        let id = self.hosts.canonical_id(id);
        let renewed = self.hosts.renewed(id)
            && self
                .pair_again
                .is_some_and(|(_, new)| self.hosts.canonical_id(new) == id);
        let step = added_step(
            self.hosts
                .get(id)
                .map(|pc| (pc.reach, pc.paired() && !renewed)),
            renewed,
            self.hosts.identity().is_none()
                || self.hosts.polling_seq(id).is_some()
                || self.hosts.beside_waiting(id),
            self.launcher.screen == page
                && !self.start_waits()
                && self.launcher.can_open_link()
                && !self.launcher.pin.as_ref().is_some_and(|pin| pin.up()),
            Instant::now() >= until,
        );
        match step {
            AddedStep::Wait => return false,
            AddedStep::Pair => self.command(Command::Pair(id)),
            AddedStep::NoAnswer => {
                // Another listed PC can stand for the new card by now.
                self.pair_again
                    .take_if(|(_, new)| self.hosts.canonical_id(*new) == id);
                let answered = self
                    .hosts
                    .list
                    .iter()
                    .any(|pc| pc.reach == hosts::Reach::Online);
                let error = self.hosts.get(id).and_then(|pc| pc.error.as_deref());
                self.launcher
                    .toast(no_answer_text(error, cfg!(target_os = "ios"), answered));
            }
            // It may be a PC that was paired all along and only now found at this address.
            AddedStep::Done => {
                if self.hosts.get(id).is_some_and(hosts::Host::paired) {
                    self.hosts.refresh_native(id, true);
                    self.paired_again(id);
                }
            }
        }
        self.added = None;
        step != AddedStep::Done
    }

    /// Add PC: an address adds the PC; a QR pairing link adds it and pairs with the link's
    /// one-time PIN and certificate, at once: it was typed or pasted here on purpose.
    fn add_entry(&mut self, text: &str) {
        match hosts::parse_entry(text) {
            Ok(hosts::Entry::Address(address, port)) => {
                let id = self.hosts.add_typed(&address, port);
                self.pair_when_answered(id);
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
            Err(hosts::INVITE_NEWER) => self.launcher.message(
                tr("Could not join over the internet"),
                tr(hosts::INVITE_NEWER),
            ),
            Err(why) => self.launcher.message(tr(why), text.trim()),
        }
    }
}

/// How long a PC added by its address may take to answer and still be paired on its own.
const ADDED_WAIT: Duration = Duration::from_secs(15);
/// How long a PC that was paired again may take to list its network adapters.
const ADAPTERS_WAIT: Duration = Duration::from_secs(10);

/// What a PC just added by its address needs next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AddedStep {
    Wait,
    Pair,
    NoAnswer,
    Done,
}

/// `pc`: how the PC was reached and whether it is paired, none once it left the list. `renewed`:
/// it answered "Pair again" with a new certificate, so its card reads as away. `busy`: it
/// is still being asked, or this device has no key to pair with yet. `free`: nothing else is open
/// or starting; otherwise the player went on to something and pairs from the PC's card.
pub(crate) fn added_step(
    pc: Option<(hosts::Reach, bool)>,
    renewed: bool,
    busy: bool,
    free: bool,
    late: bool,
) -> AddedStep {
    match pc {
        // A PC that forgot this device still reads as paired until it answers.
        Some((_, true)) if busy && !late => AddedStep::Wait,
        // A paired PC that is away gets the same words: its owner added it again to find it.
        None | Some((hosts::Reach::Online, true)) => AddedStep::Done,
        Some(_) if !free => AddedStep::Done,
        Some((hosts::Reach::Online, _)) if !busy => AddedStep::Pair,
        Some(_) if renewed && !busy => AddedStep::Pair,
        // Apple's systems refuse the first try while they still ask about the local network.
        Some((hosts::Reach::Offline, _)) if !busy && !cfg!(target_vendor = "apple") => {
            AddedStep::NoAnswer
        }
        Some(_) if late => AddedStep::NoAnswer,
        Some(_) => AddedStep::Wait,
    }
}

/// Why a PC added by its address cannot be paired, from the `error` on its card: something else
/// answers there, or nothing does.
fn no_answer_text(error: Option<&str>, ios: bool, answered: bool) -> String {
    if error == Some(hosts::ANOTHER_PC_ANSWERS) {
        return tr(hosts::ANOTHER_PC_ANSWERS).to_owned();
    }
    nightjar_desktop_config::failure_text::added_pc_silent_text(ios, answered)
}

/// Saves the PC list, logging a failure (the caller tells the player once: [`App::save_failed`]).
pub(crate) fn save_hosts(store: &config::Store, hosts: &Hosts) -> std::io::Result<()> {
    let saved = store.save_hosts(&hosts.records());
    if let Err(e) = &saved {
        eprintln!("nightjar: saving hosts failed: {e}");
    }
    saved
}

/// The words of a failed save: what happened, that the change lasts only this run, and what to
/// check. The folder is the config folder Nightjar could not write to.
pub(crate) fn save_failed_text(dir: &std::path::Path) -> String {
    trf(
        "Nightjar could not write to {}. Changes apply until Nightjar closes, then go back to how they were; check that the folder is writable.",
        &[&dir.display()],
    )
}

/// Whether this is the run's first failed save, the one the player is told: `told` then stays
/// true, so a read-only folder is said once instead of at every change.
pub(crate) fn first_save_failure(told: &mut bool) -> bool {
    !std::mem::replace(told, true)
}

/// Keeps the name chosen for a PC on this device, and saves it.
pub(crate) fn rename_host(
    hosts: &mut Hosts,
    store: &config::Store,
    id: u64,
    alias: &str,
) -> std::io::Result<()> {
    if hosts.rename(id, alias) {
        save_hosts(store, hosts)?;
    }
    Ok(())
}

/// Forgets a PC: its saved library, covers, chosen pictures, recent games and favourites go with it.
pub(crate) fn remove_host(
    hosts: &mut Hosts,
    store: &config::Store,
    recents: &mut Vec<config::Recent>,
    favourites: &mut Vec<config::Favourite>,
    open_game: &mut Option<config::OpenGame>,
    id: u64,
) -> std::io::Result<()> {
    if let Some(unique_id) = hosts
        .get(id)
        .map(|h| h.record.unique_id.clone())
        .filter(|id| !id.is_empty())
    {
        crate::hosts::hub_cache::clear_host_cache(store.dir(), &unique_id);
        let forget = |pictures: &ChosenPictures| pictures.forget_host(&unique_id);
        if let Err(e) = crate::pictures::change(hosts, store, forget) {
            eprintln!("nightjar: a removed PC's chosen pictures stay: {e}");
        }
        (*recents, *favourites) = store.forget_host(&unique_id, recents, favourites);
        *open_game = store.open_play().game;
    }
    hosts.remove(id);
    save_hosts(store, hosts)
}

/// Puts PC `new` in the place of `old`, which was set up again: the name given here, the settings,
/// the chosen pictures, the recent games and the favourites go on there, and the old card goes. With
/// another name of its own, `new` may be another PC, and both stay.
pub(crate) fn replace_host(
    hosts: &mut Hosts,
    store: &config::Store,
    recents: &mut Vec<config::Recent>,
    favourites: &mut Vec<config::Favourite>,
    open_game: &mut Option<config::OpenGame>,
    (old, new): (u64, u64),
) -> std::io::Result<()> {
    let Some((from, to)) = hosts.take_over(old, new) else {
        return Ok(());
    };
    let move_over = |pictures: &ChosenPictures| pictures.move_host(&from, &to);
    if let Err(e) = crate::pictures::change(hosts, store, move_over) {
        eprintln!("nightjar: chosen pictures did not move to the PC's new card: {e}");
    }
    let moved = store.move_games(&from, &to, recents, favourites);
    remove_host(hosts, store, recents, favourites, open_game, old).and(moved)
}

/// Minimum analog stick magnitude on `LEFTX`/`LEFTY` that breaks an idle launcher out of
/// `wait_launcher_events` when no navigation stick is held (navigation engages above 24000 and
/// releases below 12000; 16000 filters stick drift and trigger rest noise, #179).
pub(crate) const LAUNCHER_AXIS_WAKE_THRESHOLD: u16 = 16000;

/// Whether `event` requires waking `wait_stream_events` before the next frame/repeat/repaint
/// deadline. High-frequency stream-forwarded inputs (1–8 kHz mouse motion, clicks, keys, touch,
/// gamepad buttons/sticks/touchpad/gyro) are forwarded immediately in [`App::dispatch_stream_event`]
/// and only wake presentation when they trigger a local visual redraw (`needs_redraw`), guide
/// menu, or exit.
pub(crate) fn stream_event_wakes_wait(kind: SDL_EventType) -> bool {
    !matches!(
        kind,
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
            | SDL_EVENT_SENSOR_UPDATE
            | SDL_EVENT_MOUSE_MOTION
            | SDL_EVENT_MOUSE_BUTTON_DOWN
            | SDL_EVENT_MOUSE_BUTTON_UP
            | SDL_EVENT_MOUSE_WHEEL
            | SDL_EVENT_KEY_DOWN
            | SDL_EVENT_KEY_UP
            | SDL_EVENT_TEXT_INPUT
            | SDL_EVENT_TEXT_EDITING
            | SDL_EVENT_FINGER_DOWN
            | SDL_EVENT_FINGER_MOTION
            | SDL_EVENT_FINGER_UP
            | SDL_EVENT_FINGER_CANCELED
            | SDL_EVENT_GAMEPAD_BUTTON_DOWN
            | SDL_EVENT_GAMEPAD_BUTTON_UP
            | SDL_EVENT_GAMEPAD_AXIS_MOTION
            | SDL_EVENT_GAMEPAD_SENSOR_UPDATE
            | SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN
            | SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION
            | SDL_EVENT_GAMEPAD_TOUCHPAD_UP
    )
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
    duration
        .as_nanos()
        .div_ceil(1_000_000)
        .min(i32::MAX as u128) as i32
}

/// Runtime media polling cadence while a Workstation session is active.
const WORK_MEDIA_POLL_MS: i32 = 2;

/// Next `SDL_WaitEventTimeout` slice inside [`App::wait_launcher_events`].
pub(crate) fn launcher_wait_slice_ms(remaining: Duration, pad_wait: Duration) -> i32 {
    ceil_ms(remaining.min(pad_wait))
}

/// Picture and navigation waits were measured at loop entry. Only egui's repaint
/// delay is relative to the time after polling the controllers and dispatching events.
fn stream_deadline(
    started: Instant,
    polled: Instant,
    picture_in: Duration,
    repeat_in: Option<Duration>,
    repaint_in: Option<Duration>,
) -> Instant {
    let wait = repeat_in.map_or(picture_in, |next| {
        picture_in.min(next + Duration::from_millis(1))
    });
    let deadline = started + wait;
    repaint_in.map_or(deadline, |next| deadline.min(polled + next))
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
    /// Hotplug check when no controllers are open (or controllers are disabled for the UI/stream).
    pub(crate) const ENUM_INTERVAL: Duration = Duration::from_secs(2);
    /// Launcher UI cadence when a controller is connected, enabled for UI navigation, and the window is visible.
    pub(crate) const LAUNCHER_INTERVAL: Duration = Duration::from_millis(16);
    /// Launcher cadence while minimized or hidden: only hotplug detection runs (`ENUM_INTERVAL`).
    pub(crate) const LAUNCHER_HIDDEN_INTERVAL: Duration = Self::ENUM_INTERVAL;
    /// Stream cadence while a controller was used recently: 1000 Hz, as SDL's own poll.
    pub(crate) const STREAM_ACTIVE_INTERVAL: Duration = Duration::from_millis(1);
    /// Stream cadence while open controllers have been idle (mouse/keyboard play, cutscenes): the
    /// first input after a pause waits at most this long.
    pub(crate) const STREAM_IDLE_INTERVAL: Duration = Duration::from_millis(4);
    /// How long after the last controller input the stream stays on `STREAM_ACTIVE_INTERVAL`.
    pub(crate) const ACTIVE_HOLD: Duration = Duration::from_secs(1);

    /// Target polling interval for the current state (assuming launcher UI gamepad polling is enabled).
    #[cfg(test)]
    pub(crate) fn interval(
        &self,
        now: Instant,
        pads_open: bool,
        streaming: bool,
        sends_to_stream: bool,
        window_seen: bool,
    ) -> Duration {
        self.interval_for(
            now,
            pads_open,
            streaming,
            sends_to_stream,
            window_seen,
            true,
        )
    }

    /// Target polling interval for the current state, also accounting for whether launcher UI
    /// gamepad polling is active (`ui_gamepad_enabled` or interactive Controller Test).
    pub(crate) fn interval_for(
        &self,
        now: Instant,
        pads_open: bool,
        streaming: bool,
        sends_to_stream: bool,
        window_seen: bool,
        ui_gamepad_active: bool,
    ) -> Duration {
        if !pads_open {
            return Self::ENUM_INTERVAL;
        }
        if !streaming {
            return if !window_seen {
                Self::LAUNCHER_HIDDEN_INTERVAL
            } else if !ui_gamepad_active {
                Self::ENUM_INTERVAL
            } else {
                Self::LAUNCHER_INTERVAL
            };
        }
        if !sends_to_stream {
            return Self::ENUM_INTERVAL;
        }
        if self
            .last_activity
            .is_some_and(|at| now.saturating_duration_since(at) < Self::ACTIVE_HOLD)
        {
            Self::STREAM_ACTIVE_INTERVAL
        } else {
            Self::STREAM_IDLE_INTERVAL
        }
    }

    /// How long until the next `SDL_UpdateJoysticks()` call is due (`Duration::ZERO` when due now).
    pub(crate) fn next_in(
        &self,
        now: Instant,
        pads_open: bool,
        streaming: bool,
        sends_to_stream: bool,
        window_seen: bool,
    ) -> Duration {
        self.next_in_for(
            now,
            pads_open,
            streaming,
            sends_to_stream,
            window_seen,
            true,
        )
    }

    /// How long until the next `SDL_UpdateJoysticks()` call is due, factoring `ui_gamepad_active`.
    pub(crate) fn next_in_for(
        &self,
        now: Instant,
        pads_open: bool,
        streaming: bool,
        sends_to_stream: bool,
        window_seen: bool,
        ui_gamepad_active: bool,
    ) -> Duration {
        let Some(last) = self.last_poll else {
            return Duration::ZERO;
        };
        let interval = self.interval_for(
            now,
            pads_open,
            streaming,
            sends_to_stream,
            window_seen,
            ui_gamepad_active,
        );
        interval.saturating_sub(now.saturating_duration_since(last))
    }

    /// One SDL poll serves both sides, at the cadence of the most recently used controller.
    fn for_sides(main: (bool, u64), other: Option<(bool, u64)>) -> (bool, u64) {
        match other {
            Some((true, last)) => (true, main.1.max(last)),
            _ => main,
        }
    }

    /// Marks the time of an SDL poll or a request for one.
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

/// How `stream_frame` waits out a short duration: `SDL_WaitEventTimeout` above 1.5 ms, and the
/// kernel's high-resolution timer (no CPU busy-spin) for sub-1.5 ms tails, which read keys, clicks
/// and the pointer too (`Streaming::delay_lending`).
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
        let frame_ms = (duration.as_micros() / 1000)
            .saturating_sub(1)
            .max(1)
            .min(i32::MAX as u128) as i32;
        let ms = match pad_wait {
            Some(pad) => frame_ms.min(ceil_ms(pad).max(1)),
            None => frame_ms,
        };
        StreamSleep::EventTimeoutMs(ms)
    } else {
        let tail = match pad_wait {
            Some(pad) => duration.min(pad),
            None => duration,
        };
        StreamSleep::DelayNs((tail.as_nanos() as u64).max(1_000))
    }
}

fn controllers_allowed_for(s: &Streaming, window: *mut SDL_Window) -> bool {
    // SAFETY: the window lives as long as the app.
    let focused = launcher::controllers_focused(unsafe { SDL_GetWindowFlags(window) });
    s.sends_controllers() && !s.audio_only() && controller_focus_allows(&s.settings, focused)
}

fn controller_focus_allows(settings: &config::Settings, focused: bool) -> bool {
    focused || settings.background_controllers
}

impl App {
    /// Updates `pad_activity` and bumps `pad_poll` when `event` is real controller input or hotplug;
    /// returns whether `event` was active controller motion/buttons.
    pub(super) fn note_gamepad_activity(&mut self, event: &SDL_Event) -> bool {
        // SAFETY: union members read by SDL event type.
        let kind = SDL_EventType(unsafe { event.r#type });
        if kind == SDL_EVENT_GAMEPAD_REMOVED {
            self.pad_activity
                .remove_pad(unsafe { event.gdevice.which.0 });
            return false;
        }
        let active = kind == SDL_EVENT_GAMEPAD_ADDED || self.pad_activity.is_active(event);
        if active {
            self.pad_poll.note_activity(Instant::now());
        }
        active
    }

    pub(super) fn controllers_focused(&self) -> bool {
        !self.window.is_null()
            // SAFETY: SDL window flags query on the main thread.
            && launcher::controllers_focused(unsafe { SDL_GetWindowFlags(self.window) })
    }

    /// Follows Steam's overlays in Game Mode, which take the controllers but not the window's
    /// focus (`nightjar#429`). When one opens, held buttons and sticks are let go as when the
    /// window loses its focus. Keyboard, mouse and sound stay as they are.
    pub(super) fn follow_steam_overlay(&mut self) {
        // Split screen: the other side's controllers go with this one's.
        let mut other = self
            .split
            .as_mut()
            .and_then(split::SplitScreen::other_with_pads);
        if self.pads.connected_count() != 0
            || other
                .as_ref()
                .is_some_and(|(_, pads)| pads.connected_count() != 0)
        {
            handheld::overlay::watch(self.window);
        }
        if !handheld::overlay::take_opened() {
            return;
        }
        if let Some((other, pads)) = other.as_mut() {
            other.controllers_lost(pads);
        }
        if let Some((streaming, _)) = self.streaming.as_mut() {
            streaming.controllers_lost(&mut self.pads);
            self.drop_stream_pad_holds();
        } else {
            self.drop_launcher_pad_holds();
        }
    }

    // SDL polls all open joysticks together, including those assigned to the other PC.
    fn stream_pads_open(&self) -> bool {
        !self.pads.pads.is_empty()
            || self
                .split
                .as_ref()
                .and_then(SplitScreen::other_with_sdl_pads)
                .is_some()
    }

    pub(super) fn stream_controllers_allowed(&self) -> bool {
        let Some((s, _)) = self.streaming.as_ref() else {
            return false;
        };
        controllers_allowed_for(s, self.window)
    }

    /// Local in-stream Nightjar UI (Control Center, PC keyboard, Radial Quick Wheel, Launch
    /// Curtain) always requires actual window input focus — never `background_controllers` —
    /// so external overlays such as Steam Deck Big Picture never drive Nightjar menus (`nightjar#429`).
    pub(super) fn stream_local_controllers_allowed(&self) -> bool {
        self.stream_controllers_allowed() && self.controllers_focused()
    }

    pub(crate) fn stream_wake_after_dispatch(
        kind: SDL_EventType,
        guide_waiting: bool,
        running: bool,
        screenshot_requested: bool,
        needs_visual_or_exit: bool,
    ) -> bool {
        stream_event_wakes_wait(kind)
            || guide_waiting
            || !running
            || screenshot_requested
            || needs_visual_or_exit
    }

    /// What every event from SDL's queue passes first, in the launcher and in a stream.
    fn note_polled(&mut self, event: &SDL_Event) {
        // SAFETY: reading the event type.
        let kind = SDL_EventType(unsafe { event.r#type });
        if matches!(
            kind,
            SDL_EVENT_RENDER_DEVICE_LOST | SDL_EVENT_RENDER_DEVICE_RESET
        ) {
            self.library_probe.renderer_lost();
        }
        if launcher::invalidates_decoder_checks(kind) {
            self.forget_decoder_checks();
        }
        if kind.0 == self.wake_event {
            self.wake_relay_dirty = true;
        }
        self.pads.note_joystick(event);
    }

    fn poll_stream_event(&mut self, event: &SDL_Event) -> bool {
        if self.pads.consume_output_event(
            event,
            self.split.as_ref().map(|s| s.other_controllers()),
            |event| self.split_release(event),
        ) {
            return false;
        }
        #[cfg(target_os = "macos")]
        if split::suppresses_puck_event(self.split.as_ref(), &self.pads, event) {
            return false;
        }
        let kind = SDL_EventType(unsafe { event.r#type });
        self.note_polled(event);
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
        self.dispatch_stream_event(event);
        Self::stream_wake_after_dispatch(
            kind,
            self.pads.guide_waiting()
                || self
                    .split
                    .as_ref()
                    .is_some_and(|s| s.other_controllers().guide_waiting()),
            self.running,
            self.screenshot_requested,
            self.streaming
                .as_ref()
                .is_none_or(|(s, _)| s.exit.is_some() || s.needs_redraw || s.guide_menu_pending()),
        )
    }

    fn poll_launcher_event(&mut self, event: &SDL_Event) -> bool {
        if self.pads.consume_output_event(
            event,
            self.split.as_ref().map(|s| s.other_controllers()),
            |_| {},
        ) {
            return false;
        }
        #[cfg(target_os = "macos")]
        if split::suppresses_puck_event(self.split.as_ref(), &self.pads, event) {
            return false;
        }
        self.note_polled(event);
        let controller_test = self.launcher.controllers_captured();
        let woke = launcher_event_wakes_frame(event, controller_test, self.stick_nav.any_held());
        self.latency_input(event);
        self.handle_launcher_event(event);
        woke
    }

    pub(crate) fn launcher_pad_poll_active(&self) -> bool {
        self.ui_gamepad_enabled() || self.launcher.controllers_captured()
    }

    /// Polls launcher events with adaptive joystick cadence instead of SDL's 1000 Hz wakeup.
    /// Loops internally across joystick poll slices until either a waking event arrives or
    /// `timeout` elapses, avoiding redundant launcher redraws while a controller sits idle (#179).
    /// Returns `true` when Work media polling reported a lifecycle/UI state change.
    pub(super) fn wait_launcher_events(&mut self, timeout: i32, seen: bool) -> bool {
        let ui_pad_active = self.launcher_pad_poll_active();
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            let _ = timeout;
            let now = Instant::now();
            let pads_open = !self.pads.pads.is_empty();
            if self
                .pad_poll
                .next_in_for(now, pads_open, false, false, seen, ui_pad_active)
                .is_zero()
            {
                // SAFETY: SDL joystick update on the main thread.
                unsafe { SDL_UpdateJoysticks() };
                self.pad_poll.polled(now);
            }
            let mut queued = std::mem::take(&mut self.pending_ios_events);
            for event in queued.drain(..) {
                let _ = self.poll_launcher_event(event.event());
            }
            self.pending_ios_events = queued;
            // SAFETY: non-blocking event drain inside UIKit's SDL_AppIterate callback.
            let mut event: SDL_Event = unsafe { std::mem::zeroed() };
            while unsafe { SDL_PollEvent(&mut event) } {
                let _ = self.poll_launcher_event(&event);
            }
            return false;
        }
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        {
            let deadline = if timeout > 0 {
                Some(Instant::now() + Duration::from_millis(timeout as u64))
            } else {
                None
            };
            loop {
                let now = Instant::now();
                let pads_open = !self.pads.pads.is_empty();
                if self
                    .pad_poll
                    .next_in_for(now, pads_open, false, false, seen, ui_pad_active)
                    .is_zero()
                {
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
                    return false;
                }
                let work_active = self.work.has_active_session();
                // Work sessions carry 5 ms audio blocks and live video over TLS.
                // Pump the runtime media path while waiting for launcher input
                // instead of holding those records until the 16 ms UI tick.
                let mut work_progressed = false;
                if work_active {
                    let ui_feedback = &mut self.ui_feedback;
                    let media = self.work.poll_runtime_media_step_suspending(&mut || {
                        if ui_feedback::ISOLATE_WORK_AUDIO {
                            ui_feedback.suspend_for_stream();
                        }
                    });
                    if media.state_changed {
                        return true;
                    }
                    work_progressed = media.progressed;
                }
                let Some(deadline) = deadline else {
                    return false;
                };
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return false;
                }
                let pad_wait = self.pad_poll.next_in_for(
                    Instant::now(),
                    !self.pads.pads.is_empty(),
                    false,
                    false,
                    seen,
                    ui_pad_active,
                );
                if pad_wait.is_zero() {
                    continue;
                }
                if work_progressed {
                    continue;
                }
                let mut slice = launcher_wait_slice_ms(remaining, pad_wait).max(1);
                if work_active {
                    slice = slice.min(WORK_MEDIA_POLL_MS);
                }
                // SAFETY: event polling on the main thread.
                if unsafe { SDL_WaitEventTimeout(&mut event, slice) } {
                    woke |= self.poll_launcher_event(&event);
                    while unsafe { SDL_PollEvent(&mut event) } {
                        woke |= self.poll_launcher_event(&event);
                    }
                    if woke || !self.running {
                        return false;
                    }
                }
            }
        }
    }

    /// One SDL update covers both sides. A Windows rescan with no open controllers can
    /// take several frames, so let the existing input thread do that scan between presents.
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    fn poll_due_stream_pads(&mut self, now: Instant, pads_open: bool, pad_active: bool) -> bool {
        if !self
            .pad_poll
            .next_in(now, pads_open, true, pad_active, true)
            .is_zero()
        {
            return false;
        }
        self.pad_poll.polled(now);
        #[cfg(target_os = "windows")]
        if !pads_open
            && self
                .streaming
                .as_ref()
                .is_some_and(|(s, _)| s.direct_motion.request_pad_discovery())
        {
            return true;
        }
        // SAFETY: update on the main thread, including all polls of connected controllers.
        unsafe { SDL_UpdateJoysticks() };
        true
    }

    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    fn next_stream_event(&mut self, event: &mut SDL_Event, ms: i32) -> bool {
        #[cfg(target_os = "windows")]
        if let Some((stream, _)) = self.streaming.as_mut() {
            // The same ownership rules as the ordinary present. Only a modal
            // entry actually moves the controllers out of the application.
            let pads = (!self.overlay.pc_keyboard.visible
                && self.overlay.radial_wheel.phase() == nightjar_policy::radial_wheel::Phase::Idle
                && self.pads.connected_count() != 0
                && stream.split_view().is_none())
            .then_some(&mut self.pads);
            return stream.next_window_event(
                self.window,
                self.renderer,
                event,
                ms,
                pads,
                |s, renderer| {
                    if self.gui.overlay_shown().is_some() {
                        self.gui.set_window_state(s.ui_state(renderer));
                        self.gui.overlay_repaint(renderer);
                    }
                },
            );
        }
        // SAFETY: a live event on the window thread. A zero timeout is SDL_PollEvent.
        unsafe { SDL_WaitEventTimeout(event, ms) }
    }

    fn flush_stream_pen(&mut self) {
        if let Some((streaming, _)) = self.streaming.as_mut() {
            streaming.flush_pen();
        }
    }

    /// Waits for stream events or the next present time, using `Streaming::delay_lending` for
    /// sub-1.5 ms tails (and `SDL_DelayPrecise` only for Beam Race) with adaptive joystick polling.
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
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            let _ = (wait, menu_frame, menu_visible);
            let pads_open = self.stream_pads_open();
            // Input that started this pass is read in it, before the next poll is due.
            if crate::ios_main::take_pad_moved()
                || self
                    .pad_poll
                    .next_in(now, pads_open, true, pad_active, true)
                    .is_zero()
            {
                // SAFETY: SDL joystick update on the main thread.
                unsafe { SDL_UpdateJoysticks() };
                self.pad_poll.polled(now);
            }
            let mut queued = std::mem::take(&mut self.pending_ios_events);
            for event in queued.drain(..) {
                let _ = self.poll_stream_event(event.event());
            }
            self.pending_ios_events = queued;
            // SAFETY: non-blocking event drain inside UIKit's SDL_AppIterate callback.
            let mut event: SDL_Event = unsafe { std::mem::zeroed() };
            while unsafe { SDL_PollEvent(&mut event) } {
                let _ = self.poll_stream_event(&event);
            }
            self.flush_stream_pen();
            return;
        }
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        // SAFETY: event calls on the main thread.
        unsafe {
            let mut event: SDL_Event = std::mem::zeroed();
            self.poll_due_stream_pads(now, self.stream_pads_open(), pad_active);
            let mut woke = false;
            while self.next_stream_event(&mut event, 0) {
                woke |= self.poll_stream_event(&event);
            }
            self.flush_stream_pen();
            if woke {
                return;
            }
            match wait {
                stream::Wait::Now => {}
                stream::Wait::For(duration) => {
                    let repeat_in = self.nav_repeat.next(now);
                    // `wait` knows when a redraw asked for already has its turn.
                    let redraws = (self.streaming.as_ref()).is_some_and(|(s, _)| s.needs_redraw);
                    let repaint_in = if menu_visible && !redraws {
                        self.gui.repaint_in(menu_frame)
                    } else {
                        None
                    };
                    let deadline =
                        stream_deadline(now, Instant::now(), duration, repeat_in, repaint_in);
                    loop {
                        let now = Instant::now();
                        let remaining = deadline.saturating_duration_since(now);
                        if remaining.is_zero() {
                            break;
                        }
                        let pads_open = self.stream_pads_open();
                        if self.poll_due_stream_pads(now, pads_open, pad_active) {
                            while self.next_stream_event(&mut event, 0) {
                                woke |= self.poll_stream_event(&event);
                            }
                            self.flush_stream_pen();
                            if woke {
                                return;
                            }
                            continue;
                        }
                        let pad_wait = (pads_open && pad_active).then(|| {
                            self.pad_poll
                                .next_in(now, pads_open, true, pad_active, true)
                        });
                        #[cfg(target_os = "linux")]
                        if let Some((streaming, _)) = &self.streaming
                            && streaming.wait_for_presentation(
                                pad_wait.map_or(remaining, |pad| pad.min(remaining)),
                            )
                        {
                            // Pump SDL below, then let present() take the private answers.
                            break;
                        }
                        match stream_sleep(remaining, pad_wait) {
                            StreamSleep::EventTimeoutMs(ms) => {
                                if self.next_stream_event(&mut event, ms) {
                                    woke |= self.poll_stream_event(&event);
                                    while self.next_stream_event(&mut event, 0) {
                                        woke |= self.poll_stream_event(&event);
                                    }
                                    self.flush_stream_pen();
                                    if woke {
                                        return;
                                    }
                                }
                            }
                            StreamSleep::DelayNs(ns) => {
                                match self.streaming.as_ref() {
                                    Some((streaming, _)) => {
                                        streaming.delay_lending(self.window, ns);
                                    }
                                    None => SDL_DelayNS(ns),
                                }
                                if Instant::now() >= deadline {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            self.poll_due_stream_pads(Instant::now(), self.stream_pads_open(), pad_active);
            while self.next_stream_event(&mut event, 0) {
                let _ = self.poll_stream_event(&event);
            }
            self.flush_stream_pen();
        }
    }
}

#[cfg(test)]
pub(crate) use win_renderer::windows_needs_linear;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod idle_poll_tests {
    use super::*;

    #[test]
    fn pad_poll_relaxes_hidden_launcher_and_disabled_ui_gamepad() {
        let now = Instant::now();
        let mut poll = PadPoll::default();
        poll.polled(now);

        assert_eq!(
            PadPoll::LAUNCHER_HIDDEN_INTERVAL,
            PadPoll::ENUM_INTERVAL,
            "minimized/hidden launcher only checks hotplug at 2 s"
        );
        assert_eq!(
            poll.next_in_for(now, true, false, false, false, true),
            PadPoll::ENUM_INTERVAL
        );
        assert_eq!(
            poll.next_in_for(now, true, false, false, true, false),
            PadPoll::ENUM_INTERVAL,
            "--disable-ui-gamepad relaxes visible launcher joystick poll to 2 s"
        );
        assert_eq!(
            poll.next_in_for(now, true, false, false, true, true),
            PadPoll::LAUNCHER_INTERVAL,
            "active launcher gamepad navigation still polls at 16 ms when visible"
        );
    }
}
