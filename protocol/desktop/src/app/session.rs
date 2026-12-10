//! A running stream: its start once connected, the second screen, its frames and events, and its end.

use super::*;

mod runtime;
pub(crate) use runtime::{PendingEnd, TimerResolution};
use runtime::{REASON_WAIT, save_stream_settings};

impl App {
    pub(crate) fn begin_stream(
        &mut self,
        connecting: Connecting,
        session: nightjar_core::session::Session,
        facts: stream::Facts,
    ) {
        // Drop the previous stream's handle first: on macOS its observers must be gone
        // before the new ones install, or the old tokens are overwritten and lost.
        drop(self.session_lock.take());
        self.session_lock = Some(stream::session_lock::SessionLock::start());
        self.session_locked = false;
        self.lock_mic_was_muted = false;
        self.ui_feedback.suspend_for_stream();
        ui::feedback_hook::set_stream_active(&self.gui.ctx, true);
        self.overlay = StreamOverlay::default();
        // The Control Center's hints start with what started the stream.
        self.overlay.input = self.launcher.input_source;
        if let Some(auto) = self.autostream.as_mut() {
            auto.streaming_began();
        }
        if let Some(cli) = self.cli.as_mut() {
            cli.streaming_began();
        }
        let settings = connecting.settings.clone();
        self.pads.configure(&settings);
        let display = display_of(self.window);
        let pacing = connecting.pacing;
        eprintln!(
            "nightjar: streaming {}x{}@{} {} at {} kbps, pacing {:?}",
            facts.width,
            facts.height,
            facts.fps,
            stream::codec_name(facts.format),
            facts.bitrate_kbps,
            pacing
        );
        // Without V-Sync the GPU renderer tears where it can (`prefers_immediate`); the property
        // holds for the stream, so the VRR pacing's later interval changes follow it too.
        // A VRR stream without Tear-free VRR accepts tearing (`wl_scanout::vrr_tearing`).
        #[cfg(target_os = "linux")]
        sdl::set_vrr_tearing(stream::wl_scanout::vrr_tearing(
            true,
            stream::wl_scanout::env_on(stream::wl_scanout::VRR_TEARING_ENV),
        ));
        // "HDR brightness follows the desktop": an installed description follows it in place.
        #[cfg(target_os = "linux")]
        stream::wl_scanout::set_brightness(stream::wl_scanout::Brightness::of_setting(
            settings.hdr_desktop_brightness,
        ));
        // The stream draws at 1.0: the launcher's white scale is the launcher's alone.
        #[cfg(target_os = "linux")]
        sdl::launcher_white(self.renderer, false);
        #[cfg(target_os = "linux")]
        sdl::prefer_immediate(
            self.renderer,
            stream::present::prefers_immediate(
                connecting.vrr(),
                sdl::video_driver() == "wayland",
                handheld::gamescope(),
            ),
        );
        // SAFETY: window and renderer calls on the main thread.
        self.set_render_vsync(stream::present::sync_interval(
            pacing,
            stream::present::VrrSync::Off,
        ));
        unsafe {
            #[cfg(target_os = "linux")]
            eprintln!(
                "nightjar: present mode {}",
                sdl::present_mode_name(sdl::present_mode(self.renderer))
            );
            let wanted = if facts.role == nightjar_core::http::AppRole::InputOnly {
                WindowMode::Windowed
            } else {
                settings.window_mode
            };
            match stream_window_mode(wanted, handheld::gamescope(), kms::active()) {
                WindowMode::Fullscreen => {
                    let mut mode: SDL_DisplayMode = std::mem::zeroed();
                    let id = SDL_GetDisplayForWindow(self.window);
                    if SDL_GetClosestFullscreenDisplayMode(
                        id,
                        facts.width,
                        facts.height,
                        fullscreen_refresh_hz(connecting.vrr(), &mode_refresh_rates(id), facts.fps),
                        true,
                        &mut mode,
                    ) {
                        SDL_SetWindowFullscreenMode(self.window, &mode);
                    } else {
                        SDL_SetWindowFullscreenMode(self.window, std::ptr::null());
                    }
                    SDL_SetWindowFullscreen(self.window, true);
                }
                // Own Space is SDL's fullscreen on the desktop's mode, as Borderless: whether that
                // goes to a Space was decided at start (`sdl::fullscreen_spaces`).
                WindowMode::Borderless | WindowMode::Space => {
                    SDL_SetWindowFullscreenMode(self.window, std::ptr::null());
                    SDL_SetWindowFullscreen(self.window, true);
                }
                // The launcher may be fullscreen from its Window setting: a windowed stream
                // leaves it (not under gamescope, where there is no desktop to be on).
                WindowMode::Windowed if !handheld::fills_screen() => {
                    SDL_SetWindowFullscreenMode(self.window, std::ptr::null());
                    SDL_SetWindowFullscreen(self.window, false);
                }
                WindowMode::Windowed => {}
            }
            SDL_SyncWindow(self.window);
        }
        self.remember_recent(&connecting);
        // A stream with full chroma: what its PC offered is kept for the next launch there.
        let outcome = session.outcome();
        let (packed, describe_modes) = (
            outcome.config.experimental_packed_444,
            outcome.host_packed444_modes,
        );
        if let Some(host) = self.hosts.get_mut(connecting.host_id)
            && full_chroma::started(&mut host.record, packed, describe_modes)
        {
            self.save_hosts();
        }
        // A bitrate the player set before a reconnect keeps automatic bitrate off, as it was.
        let manual_bitrate = connecting.plan().bitrate_before_manual.is_some();
        let mut streaming = Streaming::new(connecting, session, facts, display);
        // Load custom mobile virtual pad layouts if saved in the config folder.
        let osc_land_path = self.store.dir().join("osc_layout_landscape.json");
        if let Ok(bytes) = std::fs::read(&osc_land_path)
            && let Ok(layout) = serde_json::from_slice(&bytes)
        {
            streaming.mobile.pad_layout_landscape = layout;
        }
        let osc_port_path = self.store.dir().join("osc_layout_portrait.json");
        if let Ok(bytes) = std::fs::read(&osc_port_path)
            && let Ok(layout) = serde_json::from_slice(&bytes)
        {
            streaming.mobile.pad_layout_portrait = layout;
        }
        #[cfg(target_os = "ios")]
        {
            let ui_win = ios_bridge::uikit_window(self.window);
            let with_mic = settings.microphone
                && !streaming.microphone_muted
                && streaming.facts.role != nightjar_core::http::AppRole::RemoteMonitor
                && streaming.session.microphone_available();
            ios_bridge::configure_audio_session(with_mic, settings.mic_allow_bluetooth);
            streaming.mobile.ios_audio_mic_state = Some((with_mic, settings.mic_allow_bluetooth));
            ios_bridge::request_orientation(ui_win, settings.stream_orientation);
            if settings.hdr && settings.hdr_max_brightness {
                ios_bridge::set_hdr_brightness(ui_win, true);
            }
            if settings.gamepad_motion_fallback && settings.controller_motion {
                ios_bridge::set_device_motion_enabled(true);
            }
            ios_bridge::install_pencil_interaction(ui_win);
        }
        // Before automatic bitrate is turned on below. Another PC's off is not this stream's to wait
        // for: it stays for the app's end.
        if let Some(at) = self
            .abr_stops
            .iter()
            .position(|(host, _)| *host == streaming.host_id)
        {
            streaming.follow_abr_stop(Some(self.abr_stops.swap_remove(at).1));
        }
        streaming.watch_microphone_busy(self.waker.clone());
        self.pads.prepare_audio(
            settings.controllers
                && settings.controller_audio
                && streaming.facts.role != nightjar_core::http::AppRole::RemoteMonitor,
        );
        if !self.is_renderer_lost() {
            streaming.display_changed(self.renderer);
        }
        if stream::own_lowering_at_start(
            manual_bitrate,
            settings.lower_bitrate.keeps(),
            settings.lower_bitrate.busy_controller(),
            streaming.quality_mode != config::QualityMode::Off,
            streaming.facts.link_notice,
        ) {
            streaming.enable_adaptive_bitrate(true);
        }
        if settings.controllers
            && streaming.facts.role != nightjar_core::http::AppRole::RemoteMonitor
        {
            self.pads.set_limit(streaming.facts.controller_limit);
            self.pads.prepare_sc26_announce();
            streaming.session.input(|q| self.pads.announce_all(q));
        }
        // SAFETY: a live window.
        let focused = unsafe { SDL_GetWindowFlags(self.window) & SDL_WINDOW_INPUT_FOCUS != 0 };
        // A stream that opens behind another window starts silent with Mute in background.
        streaming.audio_follows_focus(focused);
        // The launch curtain's buttons keep the pointer; the stream takes it as the curtain lifts.
        let curtain = streaming.curtain_down();
        if focused && !curtain {
            streaming.set_capture(self.window, true);
        } else {
            if !curtain {
                streaming.capture_on_focus();
            }
            // Ensure the OS cursor is visible whenever a stream starts uncaptured (curtain or unfocused).
            // SAFETY: main-thread SDL cursor call.
            unsafe { SDL_ShowCursor() };
            self.pointer.shown();
        }
        let (pyrowave, notices_changed) = match self.hosts.get_mut(streaming.host_id) {
            Some(host) => stream::pyrowave_notice(
                &mut host.record,
                settings.codec.is_pyrowave(),
                streaming.facts.pyrowave_fallback.as_deref(),
                streaming.facts.format,
            ),
            None => (None, false),
        };
        let (frame_warp, frame_warp_changed) = match self.hosts.get_mut(streaming.host_id) {
            Some(host) => stream::frame_warp_notice(
                &mut host.record,
                streaming.facts.frame_warp.is_some(),
                streaming.facts.frame_warp_refused,
            ),
            None => (None, false),
        };
        // Color lines once per PC per kind, like PyroWave above: a reconnect from this PC
        // does not repeat what its first stream already said.
        let (color, color_changed) = match self.hosts.get_mut(streaming.host_id) {
            Some(host) => stream::claimed_color_notice(
                &mut host.record,
                streaming.facts.color_notice.as_deref(),
                streaming.facts.format,
            ),
            None => (streaming.facts.color_notice.clone(), false),
        };
        if notices_changed || frame_warp_changed || color_changed {
            self.save_hosts();
        }
        let hdr_note = std::mem::take(&mut self.hdr_note).then(|| tr(HDR_OFF_NOTE));
        #[cfg(target_os = "linux")]
        let decoder_notes =
            self.linux_stream_start(&settings, pacing == stream::present::PacingMode::Vsync);
        #[cfg(not(target_os = "linux"))]
        let decoder_notes: Vec<String> = Vec::new();
        let packed_note = self.packed_note.take();
        let pyrowave_note = self.pyrowave_note.take();
        let steamos_vrr_overlay_note = self.steamos_vrr_overlay_note.take();
        let dock_vrr_note = self.dock_vrr_note.take();
        let kms_notes = std::mem::take(&mut self.kms_notes);
        let notices: Vec<&str> = hdr_note
            .into_iter()
            .chain(kms_notes.iter().map(String::as_str))
            .chain(packed_note.as_deref())
            .chain(pyrowave_note.as_deref())
            .chain(steamos_vrr_overlay_note.as_deref())
            .chain(dock_vrr_note.as_deref())
            .chain(decoder_notes.iter().map(String::as_str))
            .chain(pyrowave.as_deref())
            .chain(streaming.facts.pyrowave_link.as_deref())
            .chain(streaming.facts.pyrowave_minimum.as_deref())
            .chain(streaming.facts.codec_fallback.as_deref())
            .chain(color.as_deref())
            .chain(streaming.facts.jumbo_fallback.as_deref())
            .chain(frame_warp.as_deref())
            .collect();
        let notices = notices.join("\n");
        let network = &self.launcher.network;
        let profiles = &self.launcher.profiles;
        let selected = profiles.selected(network.kind(&profiles.home_wifi));
        let warning = if network.error.is_some()
            && (profiles.automatic || profiles.mobile_limit_kbps > 0)
        {
            Some(tr(
                "Network details unavailable; automatic profiles and the mobile data limit could not be applied.",
            ))
        } else if selected.is_some_and(|id| !profiles.entries.iter().any(|p| p.id == id)) {
            Some(tr(
                "The selected profile is missing; main settings and PC/game overrides apply.",
            ))
        } else if profiles.automatic
            && profiles.home.is_some()
            && !profiles.home_wifi.is_empty()
            && network.wifi
            && network.ssid.is_none()
        {
            Some(tr("Wi-Fi name unavailable; using the other Wi-Fi profile."))
        } else {
            None
        };
        let pad = handheld::gamescope()
            .then(|| {
                let style =
                    crate::glyphs::Style::of_brands(self.pads.pads.iter().map(gamepad::Pad::brand));
                pad_menu_hint(self.pads.menu_combo(), self.pads.quit_combo(), |combo| {
                    style.quit_combo(combo)
                })
            })
            .flatten();
        let toast = start_toast(
            warning,
            (!notices.is_empty()).then_some(notices.as_str()),
            pad,
        );
        streaming.show_toast(toast);
        // Controllers this PC has no player slot for: said below the start's own notice.
        if let Some(refused) = self.pads.refused_notice() {
            streaming.add_toast(refused);
        }
        // Controllers connected here while a settings layer has Controllers Off: said with the layer,
        // so a PC's or game's own Off is not mistaken for a controller the PC lost.
        if let Some(off) = streaming.controllers_off_notice(self.pads.connected_count()) {
            streaming.add_toast(off);
        }
        if let Some(notice) = self.pads.take_sc26_permission_notice() {
            streaming.add_toast(notice);
        }
        #[cfg(target_os = "windows")]
        if settings.controllers
            && streaming.facts.role != nightjar_core::http::AppRole::RemoteMonitor
            && self.pads.has_sc26()
            && gamepad::local_steam_running()
        {
            eprintln!(
                "nightjar: Steam is running on this PC alongside a Steam Controller; close Steam or disable its Desktop Layout to avoid double inputs"
            );
            streaming.add_toast(tr(
                "Steam is running on this PC alongside your Steam Controller, which can cause double inputs. Close Steam on this PC or turn off Steam’s Desktop Layout for this controller.",
            ));
        }
        // Leaving for Settings or triggering a host update would close Nightjar instead where the
        // stream's end closes it.
        let closes_app = self.cli.as_ref().is_some_and(|cli| cli.launch.quit_on_exit)
            || self.autostream.is_some();
        streaming.closes_app = closes_app;
        // Surface an available in-app host update on stream start and inside the Control Center
        // only when leaving the stream returns to the launcher (otherwise exiting kills the
        // background update worker).
        self.overlay.host_update_version = (!closes_app && !second_screen::this_process())
            .then(|| {
                self.hosts
                    .get(streaming.host_id)
                    .and_then(|h| h.ui_view().update_offer().map(str::to_owned))
            })
            .flatten();
        if let Some(version) = self.overlay.host_update_version.as_deref() {
            streaming.add_toast(trf(
                "Rubylight {} is available. Open the Control Center or the PC card to update.",
                &[&version],
            ));
        }
        // Straight to the display, the pictures go on a display plane from the first one.
        #[cfg(target_os = "linux")]
        {
            let wishes = stream::kms_scanout::Wishes {
                tearing: pacing != stream::present::PacingMode::Vsync,
                tear_free: true,
                vrr: settings.vrr,
                fps: streaming.facts.fps.max(1) as u32,
            };
            streaming.kms = stream::kms_scanout::Scanout::open(
                self.window,
                &sdl::renderer_name(self.renderer),
                &settings,
                wishes,
            );
        }
        self.streaming = Some((streaming, TimerResolution::begin()));
        self.start_second_screen(&settings);
    }

    /// Dual screen mode: a stream of a game, with a second monitor and a PC that keeps a second
    /// stream beside the first, starts the second screen's process (`second_screen`).
    fn start_second_screen(&mut self, settings: &config::Settings) {
        if !settings.dual_screen || second_screen::this_process() || self.second_screen.is_some() {
            return;
        }
        let Some((streaming, _)) = &self.streaming else {
            return;
        };
        if streaming.mic_only() || streaming.facts.role != nightjar_core::http::AppRole::Stream {
            return;
        }
        let Some(host) = self.hosts.get(streaming.host_id) else {
            return;
        };
        let target = if !host.info.as_ref().is_some_and(|i| {
            i.capabilities
                .has(nightjar_core::http::Feature::SecondScreen)
        }) {
            Err("this PC does not keep a second stream beside the first".to_owned())
        } else {
            // SAFETY: a live window.
            let main = unsafe { SDL_GetDisplayForWindow(self.window) };
            let apps = match &host.apps {
                Apps::Loaded(apps) => apps.as_slice(),
                _ => &[],
            };
            // A joined game is another device's, which the PC does not report as running to this one.
            let joined = streaming.joined().then(|| streaming.app().id);
            let running = second_screen::joined_running(
                host.running_app().map(|id| {
                    (
                        id,
                        host.info
                            .as_ref()
                            .and_then(|i| i.current_game_uuid.as_deref()),
                    )
                }),
                joined,
            );
            second_screen::pick_display(&window_place::display_bounds(), main)
                .ok_or_else(|| "no second monitor".to_owned())
                .and_then(|point| {
                    let (pc, game) = second_screen::target(&host.record, streaming.app(), apps, running)?;
                    // This stream got past the PIN lock: the second screen's does not ask again.
                    let hand_over = match self.launcher.pin.as_ref().map(pin_ui::PinLock::hand_over) {
                        Some(Ok(Some(token))) => token,
                        Some(Ok(None)) | None => String::new(),
                        Some(Err(e)) => {
                            eprintln!("nightjar: dual screen: the PIN lock cannot be handed to the second screen ({e}); it asks for the PIN there");
                            String::new()
                        }
                    };
                    second_screen::Companion::start(&pc, &game, point, joined, &hand_over)
                        .map(|companion| (companion, pc, game, point))
                        .map_err(|e| format!("could not start: {e}"))
                })
        };
        match target {
            Ok((companion, pc, game, point)) => {
                eprintln!(
                    "nightjar: dual screen: the second screen streams {game} from {pc} on the monitor at {},{}",
                    point.0, point.1
                );
                self.second_screen = Some(companion);
            }
            Err(why) => {
                eprintln!("nightjar: dual screen: no second screen: {why}");
                if let Some((streaming, _)) = self.streaming.as_mut() {
                    streaming.show_toast(tr("The second screen could not be opened."));
                }
            }
        }
    }

    /// The second screen's process has ended or is ending: the PIN lock it was handed opens
    /// nothing any more.
    pub(crate) fn second_screen_gone(&self) {
        if let Some(pin) = &self.launcher.pin {
            pin.end_hand_over();
        }
    }

    /// The second screen ends with the first screen's stream, a reconnect aside, and a second
    /// screen that failed says so.
    pub(crate) fn second_screen_step(&mut self) {
        if self.streaming.is_none()
            && !self.attempts.is_connecting()
            && !self.has_pending_device_reconnect()
        {
            if let Some(companion) = self.second_screen.take() {
                companion.end();
                self.second_screen_gone();
            }
            return;
        }
        let Some(companion) = self.second_screen.as_mut() else {
            return;
        };
        let failed = match companion.exited() {
            None => return,
            Some(Ok(status)) if status.success() => {
                eprintln!("nightjar: dual screen: the second screen closed");
                false
            }
            Some(Ok(status)) => {
                eprintln!(
                    "nightjar: dual screen: the second screen failed ({status}); its log is in logs/second-screen"
                );
                true
            }
            Some(Err(e)) => {
                eprintln!("nightjar: dual screen: the second screen cannot be watched: {e}");
                true
            }
        };
        self.second_screen = None;
        self.second_screen_gone();
        if failed && let Some((streaming, _)) = self.streaming.as_mut() {
            streaming.show_toast(tr("The second screen could not be opened."));
        }
    }

    pub(crate) fn end_stream(&mut self, exit: Exit) {
        // Before the overlay plane's renderer goes with the stream.
        self.gui_back_from_overlay();
        let Some((mut streaming, _timer)) = self.streaming.take() else {
            return;
        };
        // The lock watch belongs to the stream: stop it with the stream, so no
        // observer or poller outlives the stream it was started for.
        drop(self.session_lock.take());
        // Left for the controller editor: Settings opens at its section, and the game keeps running.
        let settings_after = streaming.settings_after.take();
        let install_host_update = std::mem::take(&mut self.overlay.install_host_update);
        self.overlay.host_update_version = None;
        let host = streaming.host_id;
        // The launcher didn't see the window move while the stream had it.
        self.gui.set_refresh(display_of(self.window).refresh_hz);
        self.refresh_hdr_display();
        self.open_play.left_by_player = matches!(exit, Exit::User | Exit::CloseWindow);
        let renderer_lost = self.note_stream_end_device(&exit, &mut streaming);
        // Microphone only has no video; it is going once connected.
        let reconnect = if matches!(exit, Exit::Reconnect)
            || exit.retryable(streaming.video_started() || streaming.mic_only())
        {
            // SAFETY: the window lives as long as the app.
            let away = unsafe {
                SDL_GetWindowFlags(self.window) & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN) != 0
            };
            streaming.reconnect_plan(!matches!(exit, Exit::Reconnect), away)
        } else {
            None
        };
        // The stream doctor's report when it found something, unless the stream goes on.
        let health = streaming.health_summary().filter(|_| reconnect.is_none());
        eprintln!(
            "nightjar: stream ended ({})",
            match &exit {
                Exit::User => "left by the user".to_owned(),
                Exit::CloseWindow => "window closed".to_owned(),
                Exit::Reconnect => "reconnecting".to_owned(),
                Exit::NetworkReturned =>
                    "the network is back where the connection cannot carry on, reconnecting"
                        .to_owned(),
                Exit::RenderDeviceLost(m) => m.clone(),
                Exit::Terminated(code) => format!("host or transport error {code}"),
                Exit::Ended(None) => "ended by the PC".to_owned(),
                Exit::Ended(Some(m)) => m.clone(),
            }
        );
        // Quit on leave: only a leave the player asked for quits the game; a stream that is still
        // up when it ends that way was connected. The second screen's leave never does: the
        // game is the first screen's too.
        if let Some(section) = settings_after {
            self.launcher.open_settings_section(section);
        }
        if matches!(exit, Exit::User)
            && settings_after.is_none()
            && !install_host_update
            && !second_screen::this_process()
        {
            let app = streaming.app();
            // Quit game confirmed in the stream menu, or the launch's own choice to quit on leaving.
            // moonlight-qt's --quit-after or --no-quit-after on the command line stands for the game's own choice.
            let given = self
                .cli
                .as_ref()
                .filter(|cli| cli.host == host)
                .and_then(|cli| cli.launch.options.quit_after);
            let chosen = streaming.quit_on_leave
                || given.unwrap_or_else(|| {
                    self.hosts
                        .get(host)
                        .is_some_and(|h| h.record.quits_on_leave(&app.uuid, app.id))
                });
            if nightjar_policy::launch::quits_on_leave(
                chosen,
                ui::policy_role(streaming.facts.role),
                true,
                second_screen::this_process(),
            ) {
                eprintln!(
                    "nightjar: quitting {} on the PC, as chosen for leaving its stream",
                    app.name
                );
                self.launcher
                    .toast(trf("Quitting {} on the PC…", &[&app.name]));
                self.quitting_on_leave = Some((host, app.name.clone()));
                self.hosts.quit_app(host);
            }
        }
        let streaming_app = streaming.app().id;
        // Settings → Advanced → Export latency CSV saves this file: the measurements of the last
        // stream, written once now.
        let csv = self
            .store
            .dir()
            .join("statistics")
            .join(stream::LATENCY_CSV);
        if let Err(e) = streaming.keep_latency_csv(&csv) {
            eprintln!("nightjar: latency CSV {}: {e}", csv.display());
        }
        // A reconnect of the same stream starts on the decoder this one leaves when its
        // parameters still hold and the render device is still alive: never keep a decoder on a
        // lost device.
        streaming.keep_decoder_for_reconnect(reconnect.is_some() && !renderer_lost);
        // Kept for the next stream, which turns the PC's automatic bitrate on only after it is off.
        let stopped_host = streaming.host_id;
        let closes_app = streaming.closes_app;
        self.overlay.floating_orb_finger = None;
        let mut released_pc_mods = Vec::new();
        self.overlay.pc_keyboard.release_modifiers(&mut released_pc_mods);
        if !released_pc_mods.is_empty() {
            let keys: Vec<(u16, bool, u8, u8)> = released_pc_mods
                .iter()
                .map(|ev| (ev.vk, ev.down, ev.modifiers, ev.flags))
                .collect();
            streaming.send_pc_keys(&keys);
        }
        self.overlay.pc_keyboard.visible = false;
        let (stop, teardown) = streaming.finish(self.window, &mut self.pads);
        self.ui_feedback.resume_after_stream();
        #[cfg(target_os = "ios")]
        {
            let ui_win = ios_bridge::uikit_window(self.window);
            ios_bridge::request_orientation(
                ui_win,
                nightjar_policy::touch_modes::StreamOrientation::Rotate,
            );
        }
        // A player who just left a stream, maybe with a controller, is still there.
        self.screen_awake.active(Instant::now());
        // The ones that reached their PC are done with; another PC's stays beside this one.
        self.abr_stops.retain(|(_, stop)| !stop.finished());
        self.abr_stops.extend(stop.map(|stop| (stopped_host, stop)));
        // The stream's cursor shows the pointer again on leaving.
        self.pointer.shown();
        // The launcher's window takes the Window setting again: a stream leaves the screen in its
        // own mode (an exclusive one with Fullscreen). The second screen's process ends with the
        // stream and keeps its windowed window.
        if second_screen::this_process() {
            // SAFETY: a window call on the main thread.
            unsafe {
                SDL_SetWindowFullscreen(self.window, false);
            }
        } else if restores_launcher_window_mode_on_exit(reconnect.is_some()) {
            self.apply_launcher_window_mode();
        }
        self.set_render_vsync(1);
        self.hosts.refresh_after_exit(host);
        if install_host_update && !closes_app && !second_screen::this_process() {
            self.hosts.install_update(host);
        }
        // A reconnect asks the PC itself before it launches.
        if reconnect.is_none() && self.running {
            self.hosts.read_stream_move(
                host,
                streaming_app,
                matches!(exit, Exit::User | Exit::CloseWindow),
            );
        }
        if let Some(plan) = reconnect {
            self.start_or_defer_reconnect(plan, teardown, renderer_lost);
        } else {
            self.push_teardown(teardown);
            // A failure the PC ended the stream on: the message waits for the poll just started,
            // which carries the PC's own words for it where it says them.
            let reason_poll = match exit {
                Exit::Terminated(code) if stream::host_ended_stream(code) => {
                    self.hosts.polling_seq(host)
                }
                _ => None,
            };
            let ended = match exit {
                Exit::CloseWindow => {
                    if !self.quit_requested && self.can_hide_to_tray() {
                        self.hide_to_tray();
                    } else {
                        self.running = false;
                    }
                    None
                }
                Exit::User | Exit::Reconnect | Exit::Ended(None) => None,
                Exit::Terminated(code) => stream::termination_text(code),
                // Not reconnecting after all (minimized since the network came back): the connection is lost.
                Exit::NetworkReturned => {
                    stream::termination_text(nightjar_core::session::error::FAILED)
                }
                Exit::RenderDeviceLost(message) | Exit::Ended(Some(message)) => Some(message),
            };
            match reason_poll {
                Some(seq) if self.running => {
                    self.pending_end = Some(PendingEnd {
                        host,
                        seq,
                        ended,
                        health,
                        until: Instant::now() + REASON_WAIT,
                    });
                }
                _ => {
                    if let Some((title, body)) =
                        stream::doctor::after_stream(ended, health).filter(|_| self.running)
                    {
                        self.launcher.message(title, body);
                    }
                }
            }
        }
        // egui forgets held modifiers from before the stream.
        self.gui.push(egui::Event::WindowFocused(true));
        self.launcher.refocus();
    }

    pub(crate) fn stream_frame(&mut self) {
        // A second screen that fails during the stream says so on it; the launcher's frames
        // only run again once the stream has ended.
        self.second_screen_step();
        let window = self.window;
        let renderer = self.renderer;
        #[cfg(target_os = "ios")]
        let ios_info = ios_bridge::display_info(ios_bridge::uikit_window(window));
        #[cfg(not(target_os = "ios"))]
        let ios_info: Option<ios_bridge::DisplayInfo> = None;
        let display = startup::display_of_with_info(window, ios_info);
        self.overlay.cached_ios_info = ios_info;
        // The stream menu animates at most once per refresh.
        let menu_frame = Duration::from_secs_f32(1.0 / display.refresh_hz.max(30.0));
        let renderer_lost = self.is_renderer_lost()
            || self
                .streaming
                .as_ref()
                .is_some_and(|(s, _)| s.device_removed());
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        #[cfg(target_os = "ios")]
        if let Some(info) = ios_info {
            streaming
                .mobile
                .set_cached_safe_insets(stream::mobile_runtime::SafeInsets {
                    top: info.safe_top.max(0.0),
                    bottom: info.safe_bottom.max(0.0),
                    left: info.safe_left.max(0.0),
                    right: info.safe_right.max(0.0),
                });
        }
        // SAFETY: the window lives as long as the app.
        let away =
            unsafe { SDL_GetWindowFlags(window) & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN) != 0 };
        let sc26_route_local = streaming.menu_visible || streaming.curtain_down();
        streaming.drain_notices(&mut self.pads, away);
        // Session locked or unlocked since the last frame: mute and restore once, on
        // the edge — the microphone through `mute_microphone`, playback through the
        // background-mute path (`audio_follows_focus`), each restored as it was.
        let locked_now = stream::session_lock::is_locked();
        if locked_now != self.session_locked {
            self.session_locked = locked_now;
            if locked_now {
                self.lock_mic_was_muted = streaming.microphone_muted;
                streaming.mute_microphone(true, &mut self.pads);
            } else {
                let was_muted = self.lock_mic_was_muted;
                streaming.mute_microphone(was_muted, &mut self.pads);
            }
            // SAFETY: a live window.
            let focused = unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0 };
            streaming.audio_follows_focus(focused && !locked_now);
        }
        let sc26_events = self.pads.take_sc26_events();
        let sc26_opened_menu =
            !sc26_route_local && streaming.guide_menu_pending() && self.pads.has_sc26();
        if sc26_opened_menu {
            self.overlay.input =
                input_source::InputSource::Pad(nightjar_desktop_ui::glyphs::Style::Xbox);
        }
        if let Some(name) = streaming.open_guide_menu(window, &mut self.pads) {
            if !streaming.menu_visible {
                streaming.toggle_menu(window, &mut self.pads);
            }
            if streaming.menu_visible
                && self.overlay.menu_page == stream_menu::Page::Grid
                && self.overlay.session_page.is_none()
                && streaming.shortcut_sheet.is_none()
            {
                // Who waits to join is on the Control Center's Guests page.
                self.overlay.center.select(
                    &self.gui.ctx,
                    nightjar_policy::control_center::Module::Guests,
                );
                streaming.needs_redraw = true;
            } else {
                streaming.show_toast(trf("{} wants to join your game", &[&name]));
            }
        }
        if !sc26_events.is_empty() {
            self.dispatch_sc26_stream_events(&sc26_events, sc26_route_local);
        }
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        streaming.follow_text_field(window);
        streaming.follow_fullscreen(window);
        // Automatic mouse mode: the PC's cursor states the notices brought, with the window.
        streaming.follow_mouse(window);
        streaming.follow_curtain(window, &mut self.pads);
        #[cfg(windows)]
        streaming.follow_tab_chord(window);
        streaming.pump();
        streaming.follow_display(display);
        if streaming.export_statistics {
            streaming.save_statistics(&self.store.dir().join("statistics"));
        }
        if std::mem::take(&mut streaming.export_problem_report) {
            let renderer_name = sdl::renderer_name(self.renderer);
            let diag = streaming.diagnostics_text(VERSION, &renderer_name);
            let header = format!(
                "Nightjar {VERSION} / {} {}\nRenderer {renderer_name} (decoder setting {:?})\n\
                Redacted logs, oldest line first; addresses, PC names, user folders, PINs and credentials are removed.\n\n\
                Stream & device diagnostics:\n{diag}",
                std::env::consts::OS,
                std::env::consts::ARCH,
                self.launcher.settings.decoder,
            );
            match logfile::logs_dir().and_then(|dir| logfile::write_report(&dir, &header)) {
                Ok(_) => streaming.show_toast(tr("Problem report saved.")),
                Err(e) => streaming.show_toast(format!("{}: {e}", tr("Could not save the report"))),
            }
        }
        let pad_active = super::controllers_allowed_for(
            streaming,
            self.window,
            self.launcher.settings.background_controllers,
        );
        let direct_pad_us = streaming.direct_motion.last_pad_activity_us();
        // The launch curtain's ring turns as the menu animates.
        let menu_visible = streaming.menu_visible || streaming.curtain_down();
        let wait = if renderer_lost || streaming.exit.is_some() {
            stream::Wait::Now
        } else {
            streaming.wait()
        };
        let wait = match wait {
            stream::Wait::For(d) if self.pads.has_sc26() && (pad_active || menu_visible) => {
                stream::Wait::For(d.min(Duration::from_millis(16)))
            }
            other => other,
        };
        self.wait_stream_events(wait, menu_frame, menu_visible, pad_active, direct_pad_us);
        // A held D-pad or stick steps the stream menu again, as in the launcher.
        if self.streaming.as_ref().is_some_and(|(s, _)| s.menu_visible) {
            if self.repeat_navigation()
                && let Some((s, _)) = self.streaming.as_mut()
            {
                s.needs_redraw = true;
            }
        } else {
            self.nav_repeat.clear();
        }
        let renderer_lost = self.is_renderer_lost()
            || self
                .streaming
                .as_ref()
                .is_some_and(|(s, _)| s.device_removed());
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        if renderer_lost && streaming.exit.is_none() {
            streaming.note_render_device_lost(crate::render_device::lost_reason().into());
        }
        // Never touch the renderer once the device was lost or the stream already decided to exit.
        if let Some(exit) = streaming.exit.take() {
            return self.finish_stream_exit(exit);
        }
        // Without a new picture (a still desktop, a paused game) the menu draws when egui asks.
        if (streaming.menu_visible || streaming.curtain_down())
            && self
                .gui
                .repaint_in(menu_frame)
                .is_some_and(|wait| wait.is_zero())
        {
            streaming.needs_redraw = true;
        }
        streaming.pump_touchpad(window);
        streaming.tick_mobile(window, &mut self.pads);
        let gestures = std::mem::take(&mut streaming.mobile.pending_gestures);
        for gesture in gestures {
            use nightjar_policy::touch_modes::FingerTapAction;
            match gesture {
                FingerTapAction::None => {}
                FingerTapAction::ControlCenter => {
                    streaming.toggle_menu(window, &mut self.pads);
                    streaming.needs_redraw = true;
                }
                FingerTapAction::Keyboard => {
                    streaming.toggle_screen_keyboard(window);
                }
                FingerTapAction::PcKeyboard => {
                    if self.overlay.pc_keyboard.visible {
                        let mut released = Vec::new();
                        self.overlay.pc_keyboard.release_modifiers(&mut released);
                        if !released.is_empty() {
                            let keys: Vec<(u16, bool, u8, u8)> = released
                                .iter()
                                .map(|ev| (ev.vk, ev.down, ev.modifiers, ev.flags))
                                .collect();
                            streaming.send_pc_keys(&keys);
                        }
                    } else {
                        streaming.release_virtual_pad(&self.pads);
                        streaming.mobile.osc_was_active = false;
                    }
                    self.overlay.pc_keyboard.visible = !self.overlay.pc_keyboard.visible;
                    streaming.needs_redraw = true;
                }
                FingerTapAction::OnScreenControls => {
                    streaming.settings.show_onscreen_controls =
                        !streaming.settings.show_onscreen_controls;
                    if !streaming.settings.show_onscreen_controls {
                        streaming.release_virtual_pad(&self.pads);
                        streaming.mobile.osc_was_active = false;
                    }
                    streaming.needs_redraw = true;
                }
                FingerTapAction::RightClick => {
                    streaming.session.input(|q| {
                        let _ = q.send_mouse_button(
                            nightjar_core::input::packets::mouse_button::RIGHT,
                            true,
                        );
                        let _ = q.send_mouse_button(
                            nightjar_core::input::packets::mouse_button::RIGHT,
                            false,
                        );
                    });
                }
                FingerTapAction::Escape => {
                    streaming.session.input(|q| {
                        let _ = q.send_keyboard(0x8000 | 0x1B, true, 0, 0);
                        let _ = q.send_keyboard(0x8000 | 0x1B, false, 0, 0);
                    });
                }
            }
        }
        streaming.pump();
        if let Some(host) = self.hosts.get(streaming.host_id) {
            self.overlay.hints = host.native.session_hints();
            self.overlay.curtain_art = streaming
                .curtain_down()
                .then(|| host.art.get(&streaming.app().id).cloned())
                .flatten();
        }
        if std::mem::take(&mut streaming.close_session_page_requested) {
            self.overlay.close_session_page(streaming);
        }
        if self.overlay.session_page_requested {
            let link = self
                .launcher
                .network
                .description(&self.launcher.profiles.home_wifi);
            self.overlay.session_page_requested = false;
            self.overlay.session_link = link;
            self.overlay.session_page = Some(page_hosts::open_session_page(
                streaming,
                self.waker.clone(),
                self.overlay.pending_exit.take(),
            ));
        }
        self.overlay.sync_to_stream(streaming);
        if streaming.update_overlay() && streaming.overlay_visible {
            streaming.note_overlay_updated();
        }
        save_stream_settings(
            &mut self.launcher.settings,
            &self.store,
            &mut self.save_failed_told,
            streaming,
        );
        // macOS asks for the password for a USB device or to remove Nightjar's USB helper, and
        // its prompt may not say why: the stream does, again and again for as long as the
        // prompt is up.
        if let Some(why) = streaming.usb.as_mut().and_then(crate::usb::Panel::take_notice) {
            streaming.add_toast(why);
        }
        // Background screenshot encodes finishing: surface them here instead of blocking the
        // present thread on the PNG compression.
        for result in sdl::take_screenshot_results() {
            match result {
                Ok(path) => streaming.show_toast(trf("Saved to {}", &[&path.display()])),
                Err(error) => {
                    eprintln!("nightjar: screenshot failed: {error}");
                    streaming.show_toast(trf("Screenshot failed: {}", &[&error]));
                }
            }
        }
        if let Some((_, at)) = &streaming.toast {
            // The lost-network notice stays until a network returns.
            if at.elapsed() > stream::TOAST_SHOWN && !streaming.network_lost {
                streaming.toast = None;
                streaming.needs_redraw = true;
            }
        }
        streaming.sync_deck_imu(window, &mut self.pads);
        let gui = &mut self.gui;
        // The input filter sends controller input while the present waits (direct_motion.rs).
        let pads = streaming.direct_motion.lend(std::mem::take(&mut self.pads));
        let shortcuts = &mut self.launcher.shortcuts;
        self.overlay.ui_zoom = self.launcher.settings.ui_zoom;
        self.overlay.control_center_scale = self.launcher.settings.control_center_scale;
        let mut shortcuts_changed = false;
        let screenshot = std::mem::take(&mut self.screenshot_requested);
        sdl::read_back_frames(renderer, screenshot);
        let dir = self.screenshot_dir.clone();
        let main_renderer = self.renderer;
        let gui_overlay = &mut self.gui_overlay;
        let mut released_textures = false;
        let overlay = &mut self.overlay;
        streaming.present(renderer, |s, renderer| {
            // The overlay draws into a display plane's own renderer while the planes show the
            // stream (`kms_scanout`): the gui's textures move to the renderer it draws with.
            released_textures |=
                switch_overlay_target(gui_overlay, main_renderer, renderer, gui, overlay);
            // In a video-only frame on a PQ output the overlay's meshes write PQ themselves.
            gui.set_window_state(s.ui_state(renderer));
            shortcuts_changed = draw_overlay(
                gui,
                window,
                renderer,
                s,
                overlay,
                &mut pads.pads(),
                shortcuts,
            );
            gui.set_window_state(std::ptr::null_mut());
            if screenshot {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis());
                let path = dir.join(format!("nightjar-stream-{stamp}.png"));
                // Only the pixels are copied here; the PNG encodes on a background thread and
                // the toast above announces it when it lands.
                match sdl::screenshot_async(renderer, path) {
                    Ok(()) => {}
                    Err(e) => {
                        eprintln!("nightjar: screenshot failed: {e}");
                        s.show_toast(trf("Screenshot failed: {}", &[&e]));
                    }
                }
            }
        });
        if released_textures {
            reset_launcher_textures(&mut self.hosts, &mut self.launcher, &self.gui.ctx);
        }
        self.pads = pads.take_back();
        // A shortcut saved or deleted in the stream menu lands in the same file as the settings' list.
        if shortcuts_changed && let Err(e) = self.store.save_shortcuts(&self.launcher.shortcuts) {
            streaming.show_toast(trf("Could not save shortcuts: {}", &[&e]));
        }
        if std::mem::take(&mut self.overlay.osc_layout_dirty) {
            let dir = self.store.dir();
            if let Ok(json) = serde_json::to_vec_pretty(&streaming.mobile.pad_layout_landscape) {
                let _ = std::fs::write(dir.join("osc_layout_landscape.json"), json);
            }
            if let Ok(json) = serde_json::to_vec_pretty(&streaming.mobile.pad_layout_portrait) {
                let _ = std::fs::write(dir.join("osc_layout_portrait.json"), json);
            }
        }
        // No picture for 12 s after the start means the stream never came up.
        if streaming.facts.role != nightjar_core::http::AppRole::InputOnly
            && !streaming.has_picture()
            && streaming.since_start() > Duration::from_secs(12)
            && streaming.exit.is_none()
        {
            streaming.exit = Some(Exit::Terminated(
                nightjar_core::session::error::NO_VIDEO_TRAFFIC,
            ));
        }
        if let Some(auto) = &self.autostream
            && streaming.exit.is_none()
            && auto.ran_its_time()
        {
            streaming.exit = Some(Exit::User);
        }
        if let Some(exit) = streaming.exit.take() {
            self.finish_stream_exit(exit);
        }
    }

    pub(super) fn dispatch_stream_event(&mut self, event: &SDL_Event) {
        // The stream ends on it (`render_device_ended`); the launcher then makes the renderer again.
        // SAFETY: reading the event type.
        self.note_render_device(SDL_EventType(unsafe { event.r#type }));
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        if self.take_pairing_url(event) {
            return;
        }
        self.dispatch_stream_event_inner(event);
        // A click or wheel turn has gone out (or the menu took it): later motion may pass it.
        if let Some((s, _)) = self.streaming.as_ref() {
            s.direct_motion.dispatched(event);
        }
    }

    fn dispatch_stream_event_inner(&mut self, event: &SDL_Event) {
        self.track_visibility(event);
        // SAFETY: reading the event type.
        let kind = SDL_EventType(unsafe { event.r#type });
        if kind == SDL_EVENT_QUIT {
            self.quit_requested = true;
        }
        if kind == SDL_EVENT_GAMEPAD_REMOVED {
            // SAFETY: union member matches `SDL_EVENT_GAMEPAD_REMOVED`.
            let pad_id = unsafe { event.gdevice.which.0 };
            self.stick_nav.remove_pad(pad_id);
            self.trigger_nav.remove_pad(pad_id);
            self.nav_repeat.remove_pad(pad_id);
        }
        if matches!(
            kind,
            SDL_EVENT_AUDIO_DEVICE_ADDED | SDL_EVENT_AUDIO_DEVICE_REMOVED
        ) {
            stream::invalidate_audio_device_cache();
            self.overlay.controller_audio.invalidate();
        }
        if kind == SDL_EVENT_GAMEPAD_REMOVED || self.stream_controllers_allowed() {
            self.note_gamepad_activity(event);
        }
        // A stream keeps the night look; the launcher it returns to has the system's theme.
        if kind == SDL_EVENT_SYSTEM_THEME_CHANGED {
            self.launcher.system_light = sdl::system_light();
        }
        if kind.0 == self.wake_event {
            // The Session page's worker published something new.
            if let Some((s, _)) = self.streaming.as_mut()
                && self.overlay.session_page.is_some()
            {
                s.needs_redraw = true;
            }
            return;
        }
        // SAFETY: a key event's members.
        let key_action = (kind == SDL_EVENT_KEY_DOWN)
            .then(|| unsafe {
                shortcuts_runtime::key_action(Scope::Stream, event.key.scancode, event.key.r#mod)
            })
            .flatten();
        // SAFETY: a key event's members.
        let repeat = kind == SDL_EVENT_KEY_DOWN && unsafe { event.key.repeat };
        if key_action == Some(Action::Screenshot) && !repeat {
            self.screenshot_requested = true;
            if let Some((s, _)) = self.streaming.as_mut() {
                s.release_win_keys();
                s.needs_redraw = true;
            }
            return;
        }
        log_window_hdr(event);
        if matches!(
            kind,
            SDL_EVENT_WINDOW_RESIZED
                | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED
                | SDL_EVENT_WINDOW_EXPOSED
                | SDL_EVENT_WINDOW_HDR_STATE_CHANGED
                | SDL_EVENT_WINDOW_DISPLAY_CHANGED
        ) && let Some((s, _)) = self.streaming.as_mut()
        {
            s.needs_redraw = true;
        }
        if self.is_renderer_lost()
            || self
                .streaming
                .as_ref()
                .is_some_and(|(s, _)| s.device_removed())
        {
            if crate::render_device::is_exit_event(kind)
                && let Some((s, _)) = self.streaming.as_mut()
            {
                s.handle(event, self.window, self.renderer, &mut self.pads);
            }
            return;
        }
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        if matches!(
            kind,
            SDL_EVENT_WINDOW_HDR_STATE_CHANGED
                | SDL_EVENT_WINDOW_DISPLAY_CHANGED
                | SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED
        ) {
            streaming.display_changed(self.renderer);
        }
        if kind == SDL_EVENT_WINDOW_FOCUS_LOST {
            self.gui.clear_touch_state();
        }
        if streaming.menu_visible && self.dispatch_stream_menu(event, kind, key_action, repeat) {
            return;
        }
        if (self.overlay.osc_editor.active || self.overlay.pc_keyboard.visible)
            && !matches!(
                kind,
                SDL_EVENT_QUIT
                    | SDL_EVENT_WINDOW_CLOSE_REQUESTED
                    | SDL_EVENT_WINDOW_FOCUS_LOST
                    | SDL_EVENT_WINDOW_FOCUS_GAINED
                    | SDL_EVENT_GAMEPAD_ADDED
                    | SDL_EVENT_GAMEPAD_REMOVED
                    | SDL_EVENT_AUDIO_DEVICE_ADDED
                    | SDL_EVENT_AUDIO_DEVICE_REMOVED
                    | SDL_EVENT_RENDER_DEVICE_RESET
                    | SDL_EVENT_RENDER_DEVICE_LOST
            )
        {
            self.gui.handle(event, Scale::of(self.window));
            if let Some((s, _)) = self.streaming.as_mut() {
                s.needs_redraw = true;
            }
            return;
        }
        let pad_allowed = self.stream_controllers_allowed();
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        // Optional draggable floating ruby Control Center orb: when visible and targeted by the
        // mouse or touch (or mid-drag), route events to egui without leaking stray clicks to the PC.
        let orb_visible = !self.overlay.osc_editor.active
            && ui::stream_hud::floating_button_visible_for(
                cfg!(target_os = "ios"),
                streaming.floating_button_enabled(),
                streaming.is_captured_relative(),
                streaming.is_focused(),
                streaming.menu_visible,
                streaming.curtain_down(),
                streaming.mic_only(),
            );
        if !orb_visible
            || matches!(
                kind,
                SDL_EVENT_WINDOW_FOCUS_LOST | SDL_EVENT_WINDOW_MOUSE_LEAVE
            )
        {
            self.overlay.floating_orb_finger = None;
            if self.overlay.floating_orb.reset_interaction() {
                self.gui.pointer_gone();
                streaming.needs_redraw = true;
            }
        }
        if orb_visible
            && matches!(
                kind,
                SDL_EVENT_FINGER_DOWN
                    | SDL_EVENT_FINGER_MOTION
                    | SDL_EVENT_FINGER_UP
                    | SDL_EVENT_FINGER_CANCELED
            )
        {
            // SAFETY: union member matches the touch finger event checked above.
            let f = unsafe { event.tfinger };
            // SAFETY: querying SDL touch device type on the main thread.
            let direct_touch = unsafe { SDL_GetTouchDeviceType(f.touchID) == SDL_TOUCH_DEVICE_DIRECT };
            let orb_owns_finger = match kind {
                SDL_EVENT_FINGER_DOWN => direct_touch && self.overlay.floating_orb_finger.is_none(),
                _ => direct_touch && self.overlay.floating_orb_finger == Some(f.fingerID),
            };
            if orb_owns_finger {
                if kind == SDL_EVENT_FINGER_CANCELED {
                    self.overlay.floating_orb_finger = None;
                    self.overlay.floating_orb.reset_interaction();
                    self.gui.pointer_gone();
                    streaming.needs_redraw = true;
                    return;
                }
                let scale = Scale::of(self.window);
                let zoom = self.gui.ctx.zoom_factor().max(0.01);
                let p = scale.point(f.x * scale.size.x, f.y * scale.size.y);
                let pos = egui::Pos2::new(p.x / zoom, p.y / zoom);
                let orb_event = match kind {
                    SDL_EVENT_FINGER_DOWN => ui::stream_hud::OrbMouseEvent::ButtonDown {
                        pos,
                        primary: true,
                    },
                    SDL_EVENT_FINGER_MOTION => ui::stream_hud::OrbMouseEvent::Motion {
                        pos,
                        buttons_down: true,
                    },
                    _ => ui::stream_hud::OrbMouseEvent::ButtonUp {
                        pos,
                        primary: true,
                    },
                };
                match self.overlay.floating_orb.route_mouse_event(orb_event) {
                    ui::stream_hud::OrbPointerRouting::ConsumeInOrb => {
                        match kind {
                            SDL_EVENT_FINGER_DOWN => {
                                self.overlay.floating_orb_finger = Some(f.fingerID);
                                self.gui.push(egui::Event::PointerMoved(pos));
                                self.gui.push(egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Primary,
                                    pressed: true,
                                    modifiers: egui::Modifiers::NONE,
                                });
                            }
                            SDL_EVENT_FINGER_MOTION => {
                                self.gui.push(egui::Event::PointerMoved(pos));
                            }
                            _ => {
                                self.overlay.floating_orb_finger = None;
                                self.gui.push(egui::Event::PointerButton {
                                    pos,
                                    button: egui::PointerButton::Primary,
                                    pressed: false,
                                    modifiers: egui::Modifiers::NONE,
                                });
                                self.gui.pointer_gone();
                            }
                        }
                        streaming.needs_redraw = true;
                        return;
                    }
                    ui::stream_hud::OrbPointerRouting::PassToStreamAndClearHover => {
                        if kind == SDL_EVENT_FINGER_UP {
                            self.overlay.floating_orb_finger = None;
                        }
                        self.gui.pointer_gone();
                        streaming.needs_redraw = true;
                    }
                    ui::stream_hud::OrbPointerRouting::PassToStream => {
                        if kind == SDL_EVENT_FINGER_UP {
                            self.overlay.floating_orb_finger = None;
                        }
                    }
                }
            }
        }
        if orb_visible
            && matches!(
                kind,
                SDL_EVENT_MOUSE_MOTION | SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP
            )
        {
            let scale = Scale::of(self.window);
            let zoom = self.gui.ctx.zoom_factor().max(0.01);
            // SAFETY: union member matches the mouse event variant checked above.
            let orb_event = unsafe {
                if kind == SDL_EVENT_MOUSE_MOTION {
                    let p = scale.point(event.motion.x, event.motion.y);
                    ui::stream_hud::OrbMouseEvent::Motion {
                        pos: egui::Pos2::new(p.x / zoom, p.y / zoom),
                        buttons_down: event.motion.state.0 != 0,
                    }
                } else {
                    let p = scale.point(event.button.x, event.button.y);
                    let pos = egui::Pos2::new(p.x / zoom, p.y / zoom);
                    let primary = i32::from(event.button.button) == SDL_BUTTON_LEFT;
                    if kind == SDL_EVENT_MOUSE_BUTTON_DOWN {
                        ui::stream_hud::OrbMouseEvent::ButtonDown { pos, primary }
                    } else {
                        ui::stream_hud::OrbMouseEvent::ButtonUp { pos, primary }
                    }
                }
            };
            match self.overlay.floating_orb.route_mouse_event(orb_event) {
                ui::stream_hud::OrbPointerRouting::ConsumeInOrb => {
                    self.gui.handle(event, scale);
                    streaming.needs_redraw = true;
                    return;
                }
                ui::stream_hud::OrbPointerRouting::PassToStreamAndClearHover => {
                    self.gui.pointer_gone();
                    streaming.needs_redraw = true;
                }
                ui::stream_hud::OrbPointerRouting::PassToStream => {}
            }
        }
        // Microphone only's window has its own buttons; its chords still reach the stream. The
        // launch curtain's buttons take the pointer while it is down.
        let curtain = streaming.curtain_takes_pointer()
            && matches!(
                kind,
                SDL_EVENT_MOUSE_MOTION
                    | SDL_EVENT_MOUSE_BUTTON_DOWN
                    | SDL_EVENT_MOUSE_BUTTON_UP
                    | SDL_EVENT_MOUSE_WHEEL
                    | SDL_EVENT_WINDOW_MOUSE_LEAVE
            );
        if curtain
            || (streaming.mic_only()
                && !matches!(
                    kind,
                    SDL_EVENT_QUIT
                        | SDL_EVENT_WINDOW_CLOSE_REQUESTED
                        | SDL_EVENT_WINDOW_FOCUS_LOST
                        | SDL_EVENT_WINDOW_FOCUS_GAINED
                        | SDL_EVENT_AUDIO_DEVICE_ADDED
                        | SDL_EVENT_AUDIO_DEVICE_REMOVED
                        | SDL_EVENT_RENDER_DEVICE_RESET
                        | SDL_EVENT_RENDER_DEVICE_LOST
                ))
        {
            self.gui.handle(event, Scale::of(self.window));
            streaming.needs_redraw = true;
        }
        streaming.handle(event, self.window, self.renderer, &mut self.pads);
        // What opened the Control Center (or acts on the Launch Curtain) names its hints from its first frame on.
        if (streaming.menu_visible || streaming.curtain_down())
            && let Some(source) = input_source::of(event, |id| self.pads.real_pad_type(id))
            && (pad_allowed || !matches!(source, input_source::InputSource::Pad(_)))
        {
            self.overlay.input = source;
        }
    }
}

pub(crate) use super::overlay::menu_step;

/// The stream's window mode: gamescope scales the window itself, so no exclusive mode change there.
/// Straight to the display (`kms`) the window keeps the display's mode at any setting: a window
/// size or an exclusive mode would make SDL's KMSDRM set the mode nearest it, and the stream's
/// own mode (its rate at the display's size) is the video planes' (`kms_scanout`).
pub(crate) fn stream_window_mode(mode: WindowMode, gamescope: bool, kms: bool) -> WindowMode {
    match mode {
        _ if kms => WindowMode::Borderless,
        WindowMode::Fullscreen if gamescope => WindowMode::Borderless,
        mode => mode,
    }
}

/// Whether leaving a session should restore the launcher's own window mode: an automatic
/// reconnect immediately launches the next stream on the same fullscreen/borderless surface.
pub(crate) fn restores_launcher_window_mode_on_exit(reconnecting: bool) -> bool {
    !reconnecting
}

/// A setting that needs the GPU renderer, off for a stream straight to the display where the
/// renderer could not be made (`kms::without_gpu`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) const KMS_GPU_OFF: &str = strings::en(
    "{} is off for this stream: the GPU renderer could not be made while drawing straight to the display.",
);

/// An HDR stream under gamescope without HDR output plays in SDR and says so (handheld.rs).
pub(crate) const HDR_OFF_NOTE: &str =
    strings::en("HDR is off: gamescope offers no HDR output here, so this stream is in SDR.");

/// The toast a stream starts with: a network warning, the PyroWave fallback and what became of
/// 4:4:4 and 10-bit SDR, else the way to the Control Center: `pad`, the controller's
/// ([`pad_menu_hint`], under gamescope), or the stream hotkeys.
pub(crate) fn start_toast(
    warning: Option<&str>,
    color: Option<&str>,
    pad: Option<String>,
) -> String {
    let lines: Vec<&str> = warning.into_iter().chain(color).collect();
    if !lines.is_empty() {
        lines.join("\n")
    } else {
        pad.unwrap_or_else(controls_hint)
    }
}

/// Under gamescope, where the controller is the input and Steam keeps the Guide button, the
/// start toast names the chosen "Buttons to show/hide the Control Center" (`name`, as the controller
/// names its buttons); None when it is Unset (the hotkeys then), or the same as the quit combo.
pub(crate) fn pad_menu_hint(
    menu: crate::config::GamepadMenuCombo,
    quit: crate::config::GamepadQuitCombo,
    name: impl Fn(crate::config::GamepadQuitCombo) -> String,
) -> Option<String> {
    use crate::config::GamepadMenuCombo;
    match (menu, menu.quit()) {
        (GamepadMenuCombo::Unset, _) => None,
        (_, None) => Some(tr("Start+Back opens the Control Center").to_owned()),
        (_, Some(combo)) if combo == quit => None,
        (_, Some(combo)) => Some(trf("{} opens the Control Center", &[&name(combo)])),
    }
}

/// The stream hotkeys that open the controls, disconnect and release input, as they are bound.
fn controls_hint() -> String {
    use shortcuts::{Chord, chord_for};
    let keys = |action| chord_for(Scope::Stream, action).map(Chord::text);
    let parts = [
        keys(Action::StreamControls).map(|k| trf("{} opens controls", &[&k])),
        keys(Action::Disconnect).map(|k| trf("{} disconnects", &[&k])),
        keys(Action::Capture).map(|k| trf("{} releases input", &[&k])),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}
