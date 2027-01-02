//! Stream network recovery, microphone routing, input capture, clipboard, menu, and accessors.

use super::mouse_mode::{self, CursorMode};
use super::*;

/// What a click says in a stream whose PC takes no mouse and keyboard; `None` where it takes
/// them. `controllers_only` is the PC's own word (`ControllersOnly`), never the app's name.
pub(super) fn no_input_hint(role: AppRole, controllers_only: bool) -> Option<&'static str> {
    if role == AppRole::RemoteMonitor {
        return Some(tr(
            "Remote Monitor is view-only. Use Desktop for mouse and keyboard.",
        ));
    }
    controllers_only
        .then(|| tr("Use the first controller on this device. Keyboard and mouse stay on the PC."))
}

/// Whether the player is in the game, as opposed to Nightjar's own controls: where the stream has
/// the mouse and keyboard (`captured`), and where it would have them if its PC took any.
pub(super) fn in_game(wanted: bool, captured: bool, controllers_only: bool) -> bool {
    captured || (wanted && controllers_only)
}

/// Whether a session's controller input and feedback go to the PC.
pub(super) fn sends_controllers_to_host(
    audio_only: bool,
    settings: &Settings,
    role: AppRole,
) -> bool {
    !audio_only && sends_controllers(settings, role)
}

impl Streaming {
    /// The route toward the PC went away: a frozen picture is never silent. The notice stays
    /// until a network returns; `away`: the window is minimized or hidden.
    pub(super) fn network_lost(&mut self, away: bool) {
        eprintln!("nightjar: the stream's network was lost");
        self.release_shortcut();
        self.network_lost = true;
        self.show_toast(tr(lost_notice(
            &self.settings,
            self.reconnects_on_its_own(away),
        )));
    }

    #[cfg(windows)]
    fn refresh_wlan_streaming(&mut self) {
        if !self.facts.wlan_streaming {
            return;
        }
        if let Some(wlan) = self.wlan.as_ref() {
            wlan.rearm();
        } else {
            self.wlan = wlan::StreamingMode::begin(self.session.remote_address());
        }
        self.doctor.wlan_status = self
            .wlan
            .as_ref()
            .map_or(wlan::Status::Inactive, wlan::StreamingMode::status);
    }

    /// Notes a network change that moved the stream's route, whether or not the network was lost
    /// first: [`carried_packet_size`] reads it.
    pub(super) fn network_changed(&mut self, change: NetworkChange) {
        if change != NetworkChange::CarriesOn {
            self.network_moved = true;
            #[cfg(windows)]
            self.refresh_wlan_streaming();
        }
    }

    /// A network is back after the route was gone; `change`: what it means for the session
    /// ([`reconnects_on_return`]).
    pub(super) fn network_returned(&mut self, change: NetworkChange, metered: bool, away: bool) {
        if !std::mem::take(&mut self.network_lost) {
            return;
        }
        #[cfg(windows)]
        self.refresh_wlan_streaming();
        if self.toast.as_ref().is_some_and(|(text, _)| {
            *text == tr(NETWORK_LOST) || *text == tr(NETWORK_LOST_RECONNECTING)
        }) {
            self.toast = None;
            self.needs_redraw = true;
        }
        if change != NetworkChange::CannotContinue || self.exit.is_some() {
            return;
        }
        if !reconnects_on_return(
            change,
            metered,
            &self.settings,
            self.reconnects_on_its_own(away),
        ) {
            eprintln!(
                "nightjar: the network is back on another address the stream did not roam to; \
                its connection times out"
            );
            return;
        }
        eprintln!(
            "nightjar: the network is back on another address the stream did not roam to: reconnecting now"
        );
        self.retry_now = true;
        self.exit = Some(Exit::NetworkReturned);
    }

    /// Whether a dropped stream would reconnect on its own now: its video started ([`Exit::retryable`])
    /// and [`automatic_rejoin`] has a plan with an attempt left in its budget. Spends nothing.
    fn reconnects_on_its_own(&self, away: bool) -> bool {
        self.video_started()
            && automatic_rejoin(
                &self.plan,
                self.facts.role,
                self.settings.auto_reconnect,
                away,
                self.connected_ms(),
                false,
                true,
            )
            .and_then(|plan| plan.recovery)
            .is_some_and(|budget| budget.allows_attempt(recovery::now_ms()))
    }

    /// Whether video started: this connection showed a picture, or an earlier one of its automatic
    /// reconnect chain did ([`LaunchPlan::video_shown`]). A reconnect after a real drop that has no
    /// picture yet when it drops again keeps reconnecting until its budget is spent; a stream that
    /// never showed video does not reconnect (Moonlight V+ PC 6792aeed).
    pub fn video_started(&self) -> bool {
        nightjar_policy::recovery::video_started(self.first_frame, self.plan.video_shown)
    }

    /// Low latency really paced this stream's pictures: they waited for a refresh, and VRR and
    /// V-Sync off left the pacing in charge.
    pub fn paced_by_lowest_latency(&self) -> bool {
        self.video_started() && self.pacer.paced(crate::config::FramePacing::Latency)
    }

    fn connected_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// The plan that starts the stream again; `automatic` after a drop, `away` while the window is
    /// minimized or hidden.
    pub fn reconnect_plan(&self, automatic: bool, away: bool) -> Option<LaunchPlan> {
        let mut plan = if automatic {
            automatic_rejoin(
                &self.plan,
                self.facts.role,
                self.settings.auto_reconnect,
                away,
                self.connected_ms(),
                // Only shorten the wait for an already retryable exit. A host refusal
                // after resuming must still show its reason (Exit::retryable).
                self.retry_now
                    || (crate::ios_bridge::known_foldable()
                        && self
                            .mobile
                            .resumed_at
                            .is_some_and(|at| at.elapsed() < Duration::from_secs(10))),
                self.video_started(),
            )?
        } else {
            let mut plan = rejoin(self.plan.clone(), self.facts.role)?;
            plan.recovery = None;
            plan.video_shown = false;
            plan
        };
        plan.microphone_muted =
            input::muted_by_player(self.muted_before_lock, self.microphone_muted);
        // What the player picked in the stream menu holds after a reconnect.
        MenuSettings::of(&self.settings).apply(&mut plan.settings);
        // The packets the running session negotiated: a resume of it asks for the same size and
        // probes nothing while the old one may still be live.
        plan.negotiated_packet_size = if self.settings.packet_size == 0
            && self.facts.packet_size == nightjar_policy::doctor_v2::packets::SMALL
        {
            0 // The new route checks its own packet memory, including an undo.
        } else {
            carried_packet_size(self.facts.packet_size, self.network_moved)
        };
        // Automatic bitrate and the client-hint controller never run together; whichever owned the
        // rate leaves its cut. A Foundation PC's own controller cannot be told where to start
        // (`AbrRequest` has no starting rate), so its cut is not carried.
        let owned = self.bitrate_policy.is_some() || self.client_hint_active();
        plan.resume_bitrate_kbps = reconnect_bitrate_start(
            automatic,
            owned,
            self.plan.bitrate_before_manual.is_some(),
            self.bitrate_kbps,
        );
        plan.resume_quality = if automatic {
            self.quality_policy
                .as_ref()
                .and_then(quality::Quality::current)
        } else {
            None
        };
        // A mouse mode locked with its hotkeys holds for the stream, its automatic reconnects too.
        if automatic {
            mouse_mode::carry_lock(
                self.host_id,
                self.plan.app.id,
                self.mouse_auto
                    .as_ref()
                    .and_then(|auto| auto.policy.locked()),
            );
            system_keys::carry(self.host_id, self.plan.app.id, self.system_keys_toggled);
            self.carry_remote_pointer();
        }
        Some(plan)
    }

    /// A bitrate the player set in the stream menu: every reconnect of this stream starts at it,
    /// with automatic bitrate off as it is now (Android's `GameRecovery.putSessionBitrate`): a
    /// chosen bitrate keeps this device's own lowering off at the start (`own_lowering_at_start`).
    pub(super) fn keep_manual_bitrate(&mut self, kbps: u32) {
        self.plan
            .bitrate_before_manual
            .get_or_insert(self.settings.bitrate_kbps);
        self.settings.bitrate_kbps = kbps;
        self.plan.settings = self.settings.clone();
    }

    /// [`LaunchPlan::start_bitrate`] of this stream; None too where the PC takes the number for
    /// its encoder's own (over HTTP, or an older one), as a start with it would look worse, and in
    /// split screen, where it is a side's share of the whole screen's.
    pub fn start_bitrate(&self) -> Option<StartBitrate> {
        if self.split.is_some() {
            return None;
        }
        self.rate_change
            .as_ref()
            .filter(|rates| rates.counts_as_start())?;
        let pyrowave = self.facts.format & nightjar_core::sdp::VIDEO_FORMAT_MASK_PYROWAVE != 0;
        self.plan
            .start_bitrate(self.facts.bitrate_kbps, pyrowave)
            .filter(|_| !crate::second_screen::this_process())
    }

    /// The player keeps the bitrate set in this stream for the next ones.
    pub fn keep_start_bitrate(&mut self) {
        if self.start_bitrate() == Some(StartBitrate::Offered) {
            let kbps = self.plan.settings.bitrate_kbps;
            self.plan.bitrate_before_manual = Some(kbps);
            self.start_bitrate_change = Some(kbps);
        }
    }

    /// The bitrate the settings are to keep for the next streams, once
    /// (`config::keep_start_bitrate`).
    pub fn take_start_bitrate(&mut self) -> Option<u32> {
        self.start_bitrate_change.take()
    }

    /// Automatic bitrate is on again: a reconnect starts from the settings' own bitrate with it.
    pub(super) fn forget_manual_bitrate(&mut self) {
        if let Some(kbps) = self.plan.bitrate_before_manual.take() {
            self.settings.bitrate_kbps = kbps;
            if !self.settings.lower_bitrate.keeps() {
                self.settings.lower_bitrate =
                    nightjar_policy::choices::LowerBitrate::WhenFramesLost;
            }
            self.plan.settings = self.settings.clone();
        }
    }

    pub fn microphone_available(&self) -> bool {
        self.settings.microphone
            && (self.session.microphone_available() || self.controller_audio_available())
            && self.facts.role != AppRole::RemoteMonitor
    }

    pub fn video_scaling(&self) -> (config::VideoScaling, bool) {
        (self.settings.video_scaling, self.settings.align_video_top)
    }

    pub fn set_video_scaling(&mut self, mode: config::VideoScaling, top: bool) {
        self.settings.video_scaling = mode;
        self.settings.align_video_top = top;
        self.session.input(|q| self.touch.release(q));
        self.needs_redraw = true;
    }

    pub fn controller_audio_available(&self) -> bool {
        !cfg!(any(target_os = "ios", target_os = "tvos"))
            && self.sends_controllers()
            && self.settings.controller_audio
    }

    /// Whether this session tells the host about controllers: not with Controllers off, never
    /// from a view-only remote monitor, and never in an audio-only stream.
    pub fn sends_controllers(&self) -> bool {
        sends_controllers_to_host(self.audio_only(), &self.settings, self.facts.role)
    }

    /// Shared by the stream menu, Settings, and a delayed press in either.
    pub fn can_change_players(&self) -> bool {
        nightjar_policy::controller::player_order::can_change(
            self.sends_controllers(),
            self.settings.multi_controller,
            self.plan.join || self.joined(),
            self.facts.controllers_only,
        )
    }

    /// The PC's answer, or the library ID until it answers. None means neither is known,
    /// Some(None) means the PC explicitly reported no Steam game.
    pub fn steam_game(&self) -> Option<Option<u32>> {
        self.running_game
    }

    /// The notice that Controllers is Off while `connected` controllers are on this device: once a
    /// stream, at its start or for the first controller connected during it.
    pub fn controllers_off_notice(&mut self, connected: usize) -> Option<String> {
        self.controllers_off
            .take(&self.settings, &self.plan.controllers_from, connected)
    }

    pub fn mute_microphone(&mut self, muted: bool, pads: &mut Gamepads) {
        self.microphone_muted = muted;
        self.microphone = None;
        if !muted {
            for audio in pads.pads.iter_mut().filter_map(|pad| pad.audio.as_mut()) {
                audio.host_muted = false;
            }
        }
        self.route_microphones(pads);
    }

    pub(super) fn route_microphones(&mut self, pads: &mut Gamepads) {
        let permitted = !self.plan.speakers_only()
            && self.settings.microphone
            && self.facts.role != AppRole::RemoteMonitor;
        let mut controller_route = false;
        for pad in &mut pads.pads {
            let Some(audio) = &mut pad.audio else {
                continue;
            };
            if audio.host_muted {
                self.microphone_muted = true;
            }
            match audio.capture(permitted, self.microphone_muted, &self.shared) {
                Ok(active) => controller_route |= active,
                Err(error) => {
                    self.microphone_muted = true;
                    self.show_toast(error);
                }
            }
        }
        if self.microphone_muted {
            for audio in pads.pads.iter_mut().filter_map(|pad| pad.audio.as_mut()) {
                let _ = audio.capture(permitted, true, &self.shared);
            }
        }
        if self
            .microphone
            .as_ref()
            .is_some_and(microphone::Microphone::take_reopen_requested)
        {
            self.microphone = None;
        }
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            let want_mic = permitted
                && !self.microphone_muted
                && !controller_route
                && self.session.microphone_available();
            let target = (want_mic, self.settings.mic_allow_bluetooth);
            if self.mobile.ios_audio_mic_state != Some(target) {
                let enabling =
                    want_mic && !self.mobile.ios_audio_mic_state.is_some_and(|(was, _)| was);
                #[cfg(target_os = "ios")]
                if want_mic || self.mobile.ios_audio_mic_state.is_some_and(|(was, _)| was) {
                    self.shared.changing_microphone();
                }
                if enabling {
                    crate::ios_bridge::request_mic_permission();
                }
                crate::ios_bridge::configure_audio_session(
                    want_mic,
                    self.settings.mic_allow_bluetooth,
                );
                self.mobile.ios_audio_mic_state = Some(target);
            }
        }
        if !permitted || self.microphone_muted || controller_route {
            self.microphone = None;
        } else if self.microphone.is_none()
            && self.session.microphone_available()
            && !(cfg!(any(target_os = "ios", target_os = "tvos"))
                && crate::ios_bridge::audio_is_interrupted())
        {
            match microphone::Microphone::open(
                self.shared.clone(),
                microphone::echo_for(self.plan.mic_only(), self.settings.mic_echo_cancel),
                self.settings.mic_gain,
                mic_dsp::Choice::of(&self.settings),
                &self.settings.mic_input_device,
                self.settings.mic_input_channel,
            ) {
                Ok(microphone) => {
                    self.microphone = Some(microphone);
                    self.microphone_unavailable = false;
                }
                Err(error) => {
                    self.microphone_muted = true;
                    self.microphone_unavailable = self.plan.mic_only();
                    self.show_toast(error);
                }
            }
        }
        if self.sends_controllers() {
            for pad in &mut pads.pads {
                // The gamepad number the PC knows the controller as (player 1 for each with One
                // player), and none for a controller this host has no slot for.
                let Some(sent_as) = pad.slot() else {
                    continue;
                };
                let sent_as = u16::from(sent_as);
                let Some(audio) = &mut pad.audio else {
                    continue;
                };
                while let Some(packet) = audio.microphone_packet(sent_as) {
                    if let Err(error) = self
                        .session
                        .send(ClientMessage::ControllerMicrophone(packet))
                    {
                        self.shared.notify(Notice::MicrophoneFailed(format!(
                            "Controller microphone forwarding stopped: {error}"
                        )));
                        break;
                    }
                }
            }
        }
        pads.update_audio();
        if pads.reap_bt_audio() {
            if self.sends_controllers() {
                self.session.input(|q| pads.announce_new(q));
            }
            self.show_toast(trf(
                "Controller audio unavailable: {}",
                &[&tr("The device stopped answering.")],
            ));
        }
    }

    pub fn save_statistics(&mut self, directory: &std::path::Path) {
        self.export_statistics = false;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let path = directory.join(format!("nightjar-{stamp}.csv"));
        let csv = statistics_csv(&self.statistics);
        match std::fs::create_dir_all(directory).and_then(|_| std::fs::write(&path, csv)) {
            Ok(()) => self.show_toast(trf(MSG_STATS_SAVED, &[&path.display()])),
            Err(error) => self.show_toast(trf(MSG_STATS_SAVE_FAILED, &[&error])),
        }
    }

    /// Keeps this stream's once-a-second measurements at `path` for Settings → Advanced → Export
    /// latency CSV, as Android keeps its last stream's latency CSV. Written once as the stream
    /// ends, from rows the overlay's window collects anyway: no work during the stream. A stream
    /// without a second of measurements leaves the last one's file. False when nothing was written.
    pub fn keep_latency_csv(&self, path: &std::path::Path) -> std::io::Result<bool> {
        if self.statistics.is_empty() {
            return Ok(false);
        }
        if let Some(directory) = path.parent() {
            std::fs::create_dir_all(directory)?;
        }
        std::fs::write(path, statistics_csv(&self.statistics)).map(|()| true)
    }

    /// A stream that opened behind another window captures input (and with it the keyboard
    /// grab) once it comes to the front, as after a focus loss, not only at the first click.
    pub fn capture_on_focus(&mut self) {
        self.captured = self.takes_input();
        self.in_game = in_game(true, self.captured, self.facts.controllers_only);
    }

    /// Whether the controllers are this window's. Steam's overlays in Game Mode take them without
    /// taking its focus (`nightjar#429`).
    pub(super) fn pads_focused(&self) -> bool {
        crate::handheld::overlay::controllers_here(self.focused)
    }

    /// The controllers went to another window or a Steam overlay: the PC sees what they hold let
    /// go, unless they play on in the background.
    pub fn controllers_lost(&mut self, pads: &mut Gamepads) {
        self.guide_menu = false;
        if self.audio_only() {
            pads.clear_local_chords(self.curtain_down());
        } else if !self.settings.background_controllers {
            pads.stop_rumble();
            self.session.input(|q| pads.release(q));
            pads.leave_out_triggers();
        } else {
            self.session.input(|q| pads.release_active_combos(q));
            pads.clear_local_chords(self.curtain_down());
        }
        self.guide_waiting = pads.guide_waiting();
    }

    /// Records the window's input-focus state when the stream starts before any SDL focus event
    /// arrives (including while the Launch Curtain defers `set_capture`).
    pub fn set_focused(&mut self, focused: bool) {
        if !focused {
            self.reset_shortcuts();
            self.release_shortcut();
        }
        self.focused = focused;
    }

    /// Once per pass: the hook keeps the Tab of a stream hotkey Windows would take, while that
    /// hotkey can act and the grab does not have the keyboard.
    #[cfg(windows)]
    pub fn follow_tab_chord(&mut self, window: *mut SDL_Window) {
        // SAFETY: a live window.
        let focused = unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0 };
        let grab = system_keys::keyboard_grab(self.captured, self.system_keys());
        let on = system_keys::tab_guard(
            system_keys::tab_chord_action(),
            focused,
            grab,
            self.menu_visible,
            self.audio_only(),
        );
        self.direct_motion.tab_guard(window, on);
    }

    /// "Send system keys" as it holds now: with "System keys only in full screen", only while
    /// the window is full screen, which the Fullscreen and the Borderless window mode both are.
    pub(super) fn system_keys(&self) -> bool {
        system_keys::sent_now(
            self.system_keys_toggled,
            self.settings.capture_system_keys,
            self.settings.system_keys_fullscreen_only,
            self.fullscreen,
        )
    }

    /// Whether there is anything to keep here: not where the stream takes no keys, and not in
    /// gamescope, on a bare display or on an iPhone, iPad or Apple TV.
    pub fn system_keys_offered(&self) -> bool {
        self.takes_input()
            && !crate::handheld::gamescope()
            && !crate::kms::active()
            && !cfg!(any(target_os = "ios", target_os = "tvos"))
    }

    /// The hotkey and the Control Center row: system keys to the PC, or kept here.
    pub fn toggle_system_keys(&mut self, window: *mut SDL_Window) {
        let to_pc = !self.system_keys();
        // What is held goes up, an Alt or Win without opening anything on the PC.
        self.mask_lone_modifier();
        self.raise_all_keys();
        self.system_keys_toggled = Some(to_pc);
        if self.focused {
            self.reapply_capture(window);
        }
        self.show_toast(if to_pc {
            tr("System keys such as Alt+Tab now go to the PC.")
        } else {
            tr("System keys such as Alt+Tab now stay on this computer.")
        });
    }

    /// Where the system keys go now, for the Control Center's row.
    pub fn system_keys_go_out(&self) -> bool {
        self.system_keys()
    }

    /// Before a lone Alt or Win goes up on the PC: the key it ignores, so no menu opens.
    pub(super) fn mask_lone_modifier(&mut self) {
        let Some((code, _)) = self.lone_modifier.take() else {
            return;
        };
        let held = if matches!(code, 0xA4 | 0xA5) {
            modifier::ALT
        } else {
            modifier::META
        };
        self.session.input(|q| {
            let _ = q.send_keyboard(0x8000 | system_keys::NEUTRAL_VK, true, held, 0);
            let _ = q.send_keyboard(0x8000 | system_keys::NEUTRAL_VK, false, held, 0);
        });
    }

    /// Once per pass: with "System keys only in full screen", the window going full screen or
    /// back to a window takes the system keys with it.
    pub fn follow_fullscreen(&mut self, window: *mut SDL_Window) {
        // SAFETY: a live window.
        let fullscreen = unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_FULLSCREEN != 0 };
        let before = self.system_keys();
        self.fullscreen = fullscreen;
        if self.system_keys() != before {
            // A key held across the change would stay down on the PC.
            self.raise_all_keys();
            if self.focused {
                self.reapply_capture(window);
            }
        }
        #[cfg(target_os = "macos")]
        let _ = self.follow_mac_window(window, None);
    }

    /// Whether this stream captures the mouse and keyboard: not a view-only remote monitor, and
    /// not a co-op stream, whose PC takes only controllers, and not Microphone only, which sends
    /// nothing but the microphone.
    pub(super) fn takes_input(&self) -> bool {
        no_input_hint(self.facts.role, self.facts.controllers_only).is_none() && !self.audio_only()
    }

    /// What a click says where the stream takes no mouse and keyboard.
    pub(super) fn no_input_hint(&self) -> Option<&'static str> {
        no_input_hint(self.facts.role, self.facts.controllers_only)
    }

    /// What the cursor request (`0x5540`) depends on now.
    pub(super) fn cursor_ask(&self, window: *mut SDL_Window) -> mouse_mode::CursorAsk {
        // iOS draws its pointer on the device, never on the monitor that has the picture.
        let sdl_cursor_shows = if self.mobile.on_monitor {
            false
        } else if crate::kms::active() {
            // SAFETY: a live window; its renderer, if any, lives as long.
            let renderer = unsafe { SDL_GetRenderer(window) };
            renderer.is_null()
                || !crate::kms::sdl_cursor_hidden(&crate::sdl::renderer_name(renderer))
        } else {
            true
        };
        mouse_mode::CursorAsk {
            captured: self.captured,
            absolute: self.absolute,
            setting: true,
            host_shapes: self.facts.cursor_shapes,
            host_position: self.facts.cursor_position,
            sdl_cursor_shows,
            overlay_only: self.cursor.overlay_only,
            kms_engaged: self.kms_engaged(),
            automatic: self.mouse_auto.is_some(),
        }
    }

    /// The cursor request this stream would send now, and what it would ask.
    fn cursor_request(&self, window: *mut SDL_Window) -> (mouse_mode::CursorAsk, CursorRequest) {
        let ask = self.cursor_ask(window);
        let mode = mouse_mode::cursor_mode_asked(ask);
        let automatic = mode == CursorMode::Automatic;
        let overlay_mode = mode == CursorMode::OverlaySprite;
        let position_only = mode == CursorMode::PositionOnly;
        let request = CursorRequest {
            enabled: mode != CursorMode::Off,
            overlay_mode,
            want_position: (overlay_mode || automatic || position_only)
                && self.facts.cursor_position,
            automatic,
        };
        (ask, request)
    }

    /// What the cursor last asked of the PC.
    fn cursor_asked(&self) -> CursorRequest {
        CursorRequest {
            enabled: self.cursor.enabled,
            overlay_mode: self.cursor.overlay_mode,
            want_position: self.cursor.want_position,
            automatic: self.cursor.automatic,
        }
    }

    /// Whether the cursor request would change now: automatic mouse mode follows video planes
    /// that engage or give up during the stream.
    pub(super) fn cursor_request_changed(&self, window: *mut SDL_Window) -> bool {
        self.cursor_request(window).1 != self.cursor_asked()
    }

    /// Synchronizes the host cursor shape/position request (`0x5540`) with the current input
    /// capture, mouse mode, and KMS direct-scanout state. In automatic mouse mode it asks once,
    /// for shapes, positions and state, and keeps that across its switches.
    ///
    /// While a menu has the mouse the stream's cursor is off here as after any release, but the PC
    /// is not told so ([`mouse_mode::keeps_cursor_out`]): it would draw its cursor into the video,
    /// a second one beside this device's. Closing the menu asks anew, which starts the PC over.
    pub(super) fn sync_cursor_mode(&mut self, window: *mut SDL_Window) {
        let (ask, request) = self.cursor_request(window);
        self.note_automatic_blocked(mouse_mode::automatic_blocked(ask));
        let asked = self.cursor_asked();
        let kept_out = mouse_mode::keeps_cursor_out(
            ask,
            asked.enabled || self.cursor_kept_out,
            self.overlay_capture.menu_has_mouse(),
        );
        let changed = request != asked || (self.cursor_kept_out && !kept_out);
        let ask_pc = || {
            self.session
                .send(ClientMessage::CursorShapeRequest {
                    enabled: request.enabled,
                    want_position: request.want_position,
                    want_state: request.automatic,
                })
                .is_ok()
        };
        if changed && (kept_out || ask_pc()) {
            self.cursor_kept_out = kept_out;
            let was_automatic = self.cursor.automatic;
            self.cursor.clear();
            if ask.overlay_only {
                eprintln!(
                    "nightjar: cursor overlay: local {}, automatic {}, absolute input {}",
                    request.enabled, request.automatic, self.absolute
                );
            }
            self.cursor.enabled = request.enabled;
            self.cursor.overlay_mode = request.overlay_mode;
            self.cursor.want_position = request.want_position;
            self.cursor.automatic = request.automatic;
            self.needs_redraw = true;
            if was_automatic && !request.automatic {
                let absolute = self.absolute;
                self.automatic_mouse_ended();
                if self.absolute != absolute {
                    // Back to Captured: what it asks for itself.
                    self.sync_cursor_mode(window);
                }
            }
        }
    }

    /// Whether the stream shows more pictures than iOS may leave the screen refreshes for: the
    /// stream's own display link accepts 60 a second, SDL's 80.
    #[cfg(target_os = "ios")]
    pub fn needs_full_rate(&self) -> bool {
        // A monitor's pictures follow its own display link.
        self.facts.fps > 60 && !self.on_monitor()
    }

    /// Whether the stream's own display link runs, which asks iOS for the full refresh rate.
    #[cfg(target_os = "ios")]
    pub fn asks_for_full_rate(&self) -> bool {
        self.macos_display_link.is_some()
    }

    /// iPhone Duo, once a pass: moving to its other screen takes the focus for a moment, and the
    /// stream drops every touch until it is back. Where the app stands in front and the focus did not
    /// return by itself, the stream takes it again.
    pub fn keep_focus_on_duo(&mut self, window: *mut SDL_Window) {
        const PATIENCE: Duration = Duration::from_millis(300);
        if !crate::ios_bridge::known_foldable() {
            return;
        }
        // SAFETY: a live window.
        let has = unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0 };
        if has && self.focused {
            self.mobile.unfocused_since = None;
            return;
        }
        let since = *self.mobile.unfocused_since.get_or_insert_with(Instant::now);
        if since.elapsed() < PATIENCE {
            return;
        }
        self.mobile.unfocused_since = None;
        if !has {
            // SDL answers with the window's focus event, which the stream takes as any other.
            if crate::ios_bridge::regain_key(crate::ios_bridge::uikit_window(window)) {
                eprintln!("nightjar: the focus did not come back after a fold, taking it");
            }
            return;
        }
        eprintln!("nightjar: the stream missed the focus coming back, taking input again");
        self.focused = true;
        self.audio_follows_focus(true);
        if self.captured && !self.overlay_capture.any_open() && !self.agent_approval_holds_cursor {
            self.set_capture(window, true);
        }
        self.needs_redraw = true;
    }

    /// iPhone Duo: the fingers held as the app moved to its other screen are gone, whether or not
    /// UIKit said so. One kept would make every later tap a second finger's.
    pub fn forget_fingers(&mut self, pads: &Gamepads) {
        self.raise_all_keys_with_pad_mask(pads.active_mask());
    }

    /// Sets the capture again as it is, after something it depends on changed. A co-op stream holds no
    /// mouse, but its player stays in the game.
    pub(super) fn reapply_capture(&mut self, window: *mut SDL_Window) {
        self.set_capture(window, self.in_game);
    }

    /// Mouse capture: relative motion with a hidden, confined pointer.
    pub fn set_capture(&mut self, window: *mut SDL_Window, on: bool) {
        self.capture(window, on, true);
    }

    /// After moving the Mac window, the caller sends a fresh position from AppKit.
    pub(super) fn capture(&mut self, window: *mut SDL_Window, on: bool, send_pointer: bool) {
        self.focused = unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0 };
        let wanted = on && !self.agent_approval_holds_cursor;
        let on = wanted && self.takes_input();
        if let Some(press) = self.mouse_auto.as_mut().and_then(|auto| {
            let origin =
                auto.capture_changed(recovery::now_ms(), on, self.focused, self.menu_visible);
            self.direct_motion
                .set_camera_drag(matches!(auto.camera, mouse_mode::CameraDrag::Captured(_)));
            origin
        }) {
            // Never warp into another window or send a position after releasing input.
            if self.focused {
                self.return_to_absolute(window, Some(press.origin));
            } else {
                self.absolute = true;
            }
        }
        self.captured = on;
        self.in_game = in_game(wanted, on, self.facts.controllers_only);
        self.close_remote_pointer_if_blocked(window);
        #[cfg(target_os = "macos")]
        if !on || !self.focused {
            self.release_trackpad();
        }
        if !on {
            *self.direct_motion.stick() = None;
        }
        // Automatic mouse mode: motion held for a click from before is stale now.
        if let Some(auto) = self.mouse_auto.as_mut() {
            auto.after_clicks.clear();
        }
        self.sync_cursor_mode(window);
        // SAFETY: a live window.
        unsafe {
            if self.absolute {
                SDL_SetWindowRelativeMouseMode(window, false);
                // Automatic mouse mode shows the OS cursor as the PC's state says, below.
                if !self.cursor.automatic {
                    if on && !self.cursor.enabled {
                        SDL_HideCursor();
                    } else {
                        SDL_ShowCursor();
                    }
                }
            } else {
                let relative = SDL_SetWindowRelativeMouseMode(window, on);
                if on && (!cfg!(target_os = "ios") || relative) {
                    // `sync_cursor_mode` -> `cursor.clear()` resets to SDL's default arrow and
                    // calls `SDL_ShowCursor()`; when relative mouse mode was already active,
                    // `SDL_SetWindowRelativeMouseMode` is a no-op and would otherwise leave
                    // SDL's arrow visible (for example on Linux KMS OpenGL once video planes
                    // end automatic mouse mode).
                    SDL_HideCursor();
                } else {
                    SDL_ShowCursor();
                }
            }
            let grab = system_keys::keyboard_grab(on, self.system_keys());
            let sdl_grab = self.direct_motion.keyboard_grab(window, grab);
            let _keyboard =
                system_keys::log_keyboard_grab_result(SDL_SetWindowKeyboardGrab(window, sdl_grab));
            #[cfg(target_os = "ios")]
            {
                self.mobile.retry_mouse = on
                    && self.focused
                    && !self.absolute
                    && SDL_HasMouse()
                    && !SDL_GetWindowRelativeMouseMode(window);
                if self.mobile.retry_mouse {
                    SDL_ShowCursor();
                    self.add_toast(tr("Mouse capture failed. Tap the stream to try again."));
                }
                if self.focused && sdl_grab && !_keyboard && SDL_HasKeyboard() {
                    self.add_toast(tr("System shortcuts stay on this device."));
                }
            }
            // The Mac's shortcuts are the session's: only while this window is in front.
            #[cfg(target_os = "macos")]
            self.direct_motion
                .set_mac_system_keys(window, grab && self.focused);
        }
        self.direct_motion.set_active(
            on && !self.absolute
                && self.focused
                && !self.radial_wheel_visible
                && !self.agent_banner_pointer_active
                && !self.agent_approval_holds_cursor,
            self.settings.mouse_speed,
        );
        // Automatic mouse mode & pointer region lock: confinement and Windows IME follow capture.
        self.sync_confinement(window);
        self.sync_automatic_cursor();
        self.sync_ime(window);
        if on && send_pointer {
            // Taken back in desktop pointer: the PC's cursor comes to the pointer.
            self.pointer_to_pc(window);
        }
    }

    pub fn raise_all_keys(&mut self) {
        let active_pads_mask = self.mobile.last_active_pads_mask;
        self.raise_all_keys_with_pad_mask(active_pads_mask);
    }

    pub(super) fn raise_all_keys_with_pad_mask(&mut self, active_pads_mask: u16) {
        self.reset_shortcuts();
        self.close_remote_pointer();
        // Its arrows go up with the other keys.
        self.remote_keys.forget();
        self.text_field.forget_keys();
        self.release_shortcut();
        self.lone_modifier = None;
        if cfg!(target_os = "tvos") && std::mem::take(&mut self.physical_left_in_mouse_down) {
            self.mouse_down.remove(&mouse_button::LEFT);
        }
        let (direct_keys, direct_buttons) = self.direct_motion.take_sent_down();
        let ref_size = (
            self.facts.width.clamp(1, i32::from(i16::MAX)) as i16,
            self.facts.height.clamp(1, i32::from(i16::MAX)) as i16,
        );
        let mut mobile_actions = std::mem::take(&mut self.mobile.touch_actions_scratch);
        mobile_actions.clear();
        let flush_pad = self.mobile.reset_touch(&mut mobile_actions);
        #[cfg(target_os = "ios")]
        self.text_field.cancel_tap();
        let mobile = &mut self.mobile;
        let keys_down = &mut self.keys_down;
        let mouse_down = &mut self.mouse_down;
        let touch = &mut self.touch;
        self.session.input(|q| {
            release_held_inputs(keys_down, mouse_down, direct_keys, direct_buttons, touch, q);
            if !mobile_actions.is_empty() {
                mobile.apply_touch_actions(&mobile_actions, ref_size, q);
            }
            if flush_pad {
                mobile.flush_virtual_pad(active_pads_mask, None, q);
            }
        });
        mobile_actions.clear();
        self.mobile.touch_actions_scratch = mobile_actions;
        // Every synthetic release goes through here, even when the same
        // window keeps capture (fullscreen or the system-keys shortcut).
        self.direct_motion.set_camera_drag(false);
        if let Some(press) = self
            .mouse_auto
            .as_mut()
            .and_then(|auto| auto.release_buttons(recovery::now_ms()))
        {
            // SAFETY: main thread. A window that has gone away returns null.
            let window = unsafe { SDL_GetWindowFromID(SDL_WindowID(press.window)) };
            self.restore_camera_drag(window, press.origin);
        }
    }

    /// Drawing and hit testing use the same controller settings on both screens.
    pub fn onscreen_pad_shown(&self, pads: &Gamepads) -> bool {
        nightjar_policy::onscreen_pad::should_show_onscreen_pad(
            self.settings.show_onscreen_controls,
            self.settings.osc_auto_hide,
            self.settings.osc_only_l3_r3,
            pads.connected_count() > 0,
        ) && self.sends_controllers()
    }

    pub fn toggle_onscreen_controls(&mut self, pads: &Gamepads) {
        let on = !self.settings.show_onscreen_controls;
        self.settings.show_onscreen_controls = on;
        if !on {
            self.release_virtual_pad(pads);
            self.mobile.osc_was_active = false;
        }
        self.needs_redraw = true;
    }

    /// Clears and flushes the virtual on-screen gamepad while preserving any physical controller
    /// occupying slot 0 so hiding OSC or entering the layout editor never sticks virtual buttons
    /// or zeroes a held physical pad.
    pub fn release_virtual_pad(&mut self, pads: &Gamepads) {
        let had_pad = self.mobile.pad_runtime.state
            != nightjar_policy::onscreen_pad::VirtualGamepadState::default()
            || self.mobile.last_pad_sent;
        self.mobile.pad_runtime.clear();
        if !had_pad {
            return;
        }
        let active_mask = pads.active_mask();
        let phys_slot0 =
            super::mobile_runtime::MobileRuntime::physical_slot0_report(pads, &self.settings);
        let mobile = &mut self.mobile;
        self.session.input(|q| {
            mobile.flush_virtual_pad(active_mask, phys_slot0, q);
        });
    }

    /// Sends On-Screen PC Keyboard key events while recording pressed virtual keys in `keys_down`
    /// so focus loss, Control Center open, or stream disconnect releases latched modifiers cleanly.
    pub fn send_pc_keys(&mut self, events: &[(u16, bool, u8, u8)]) {
        if events.is_empty() {
            return;
        }
        // Not ahead of a password that is still being cleared, and its Done.
        if self.text_field.is_sending() {
            self.text_field
                .behind_clearing(super::text_field::Out::Keys(events.to_vec()));
        } else {
            self.send_keys_now(events);
        }
    }

    pub(super) fn send_keys_now(&mut self, events: &[(u16, bool, u8, u8)]) {
        let keys_down = &mut self.keys_down;
        self.session.input(|q| send_keys(keys_down, events, q));
    }

    /// Whether the release of `key` has to go out: it is down on the PC, or its press still waits
    /// behind a password. One too many does no harm.
    pub(super) fn needs_release(&self, key: u16) -> bool {
        self.keys_down.contains(&key) || self.text_field.is_sending()
    }

    /// Releases any currently-held Windows keys (`VK_LWIN`/`VK_RWIN`) while other modifiers stay
    /// down on the host, so consumed stream hotkeys (such as macOS `Control+Option+Shift+<key>`
    /// with `swap_macos_modifiers`) never leave Windows seeing a bare Win tap.
    pub fn release_win_keys(&mut self) {
        let direct_win = self.direct_motion.take_sent_win_keys();
        self.session.input(|q| {
            release_held_win_keys(&mut self.keys_down, direct_win, q);
        });
    }

    /// Negotiated stream video mode `(width, height, fps_millihz, hdr)` for display criteria
    /// matching (e.g. tvOS `AVDisplayCriteria`), reflecting both initial negotiation and live
    /// mid-stream reconfigurations or fractional frame-rate changes. Never `requested_mode`: the
    /// Control Center's size editor steps through rates there before one is applied, and a TV goes
    /// dark for a moment at each change of its mode.
    pub fn negotiated_video_mode(&self) -> (i32, i32, u32, bool) {
        let fps_millihz = match self.shared.fps_millihz.load(Ordering::Relaxed) {
            running @ 1000.. => running,
            _ => self.facts.fps.max(0) as u32 * 1000,
        };
        (
            self.facts.width,
            self.facts.height,
            fps_millihz,
            self.hdr_output.is_some(),
        )
    }

    /// The size and rate (millihertz) the stream was set to, which automatic quality may be below
    /// for a while.
    pub fn chosen_video_mode(&self) -> (i32, i32, u32) {
        let mode = self.quality_ceiling;
        (mode.width.into(), mode.height.into(), mode.fps_millihz)
    }

    /// Current lock-free physical human-input preemption epoch.
    pub fn human_input_epoch(&self) -> u64 {
        self.direct_motion.human_input_epoch()
    }

    /// The part of [`Self::human_input_epoch`] that wasn't mouse movement. Read it second.
    pub fn human_press_epoch(&self) -> u64 {
        self.direct_motion.human_press_epoch()
    }

    /// Returns whether the physical `Ctrl+Alt+Esc` panic kill-switch was triggered (without clearing).
    pub fn panic_kill_triggered(&self) -> bool {
        self.direct_motion.panic_kill_triggered()
    }

    /// Atomically reads and clears the physical `Ctrl+Alt+Esc` panic kill-switch latch.
    pub fn take_panic_kill_triggered(&self) -> bool {
        self.direct_motion.take_panic_kill()
    }

    /// Immediately releases all locally held keys/buttons and latches the panic kill-switch flag.
    pub fn trigger_panic_kill(&mut self) {
        self.raise_all_keys();
        self.direct_motion.trigger_panic_kill();
    }

    /// Moves this device's pointer to `(x, y)` in window units. The motion events that makes are
    /// dropped before they reach the remote PC — even after relative capture is restored
    /// (`nightjar#418`, [`direct_motion::PendingWarps`]).
    pub fn warp_pointer(&self, window: *mut SDL_Window, x: f32, y: f32) {
        self.direct_motion.warp(x, y, || {
            // SAFETY: a live window, on the main thread.
            unsafe { SDL_WarpMouseInWindow(window, x, y) }
        });
    }

    /// Consumes a matching pending warp echo on the main-loop path (shared with
    /// `DirectMotion`'s event filter so whichever path sees the echo first consumes it once).
    pub fn consume_warp_echo(&self, event: &SDL_Event) -> bool {
        self.direct_motion.consume_warp_echo(event)
    }

    /// Clears any pending in-stream warp-echo targets (called on stream begin/end).
    pub fn clear_pending_warps(&self) {
        self.direct_motion.clear_pending_warps();
    }

    /// Returns the active display geometry mapping logical window units to stream pixels.
    pub fn display_geometry(
        &self,
        window: *mut SDL_Window,
    ) -> rubylight_native_api::mcp_ipc::DisplayGeometry {
        let stream_w = self.facts.width.max(1) as u32;
        let stream_h = self.facts.height.max(1) as u32;
        let (mut logical_w, mut logical_h, mut dpi_scale) = (stream_w, stream_h, 1.0_f32);
        if !window.is_null() {
            let (mut ww, mut wh) = (0_i32, 0_i32);
            // SAFETY: `window` is a live SDL window on the main thread.
            unsafe {
                SDL_GetWindowSize(window, &mut ww, &mut wh);
                let scale = SDL_GetWindowDisplayScale(window);
                if scale.is_finite() && scale > 0.0 {
                    dpi_scale = scale;
                }
            }
            if ww > 0 && wh > 0 {
                logical_w = ww as u32;
                logical_h = wh as u32;
            }
        }
        rubylight_native_api::mcp_ipc::DisplayGeometry {
            stream_width: stream_w,
            stream_height: stream_h,
            logical_width: logical_w,
            logical_height: logical_h,
            dpi_scale,
            display_id: None,
            spectator_isolated: false,
        }
    }

    /// Returns `(held_keys, held_buttons)` currently tracked by the stream.
    pub fn mcp_held_counts(&self) -> (usize, usize) {
        (self.keys_down.len(), self.mouse_down.len())
    }

    /// Builds a lightweight telemetry snapshot for `DevTelemetry`.
    pub fn mcp_telemetry(
        &self,
        mcp_idle_overhead_us: u64,
    ) -> rubylight_native_api::mcp_ipc::TelemetrySnapshot {
        let stats = self.session.stats();
        let (network_ms, jitter_buffer_ms) = stats
            .rtt
            .map(|(rtt, var)| (rtt.as_secs_f64() * 1000.0, var.as_secs_f64() * 1000.0))
            .unwrap_or((0.0, 0.0));
        let bytes = stats
            .video
            .packets_received
            .saturating_mul(self.facts.packet_size.max(0) as u64);
        let chroma_444 = self.facts.format & nightjar_core::sdp::VIDEO_FORMAT_MASK_YUV444 != 0;
        let hdr = present::hdr_negotiated(self.settings.hdr, self.facts.format);
        rubylight_native_api::mcp_ipc::TelemetrySnapshot {
            frames: stats.video.frames_completed,
            packets: stats.video.packets_received,
            bytes,
            idr_requests: stats.frames_need_idr,
            frames_lost_on_send: stats.video.frame_drops,
            frames_replaced: self.replaced_pictures(),
            fps: self.facts.fps.max(0) as f64,
            capture_ms: 0.0,
            encode_ms: 0.0,
            network_ms,
            decode_ms: 0.0,
            present_ms: 0.0,
            pacing_variance_ms: jitter_buffer_ms,
            jitter_buffer_ms,
            packet_loss_pct: if stats.video.frames_completed > 0 {
                (stats.video.frame_drops as f64
                    / (stats.video.frames_completed + stats.video.frame_drops) as f64)
                    * 100.0
            } else {
                0.0
            },
            bitrate_kbps: self.bitrate_kbps.max(self.facts.bitrate_kbps.max(0) as u32),
            codec: codec_name(self.facts.format).to_ascii_lowercase(),
            chroma_444,
            hdr,
            mcp_idle_overhead_us,
        }
    }

    /// Injects an authorized agent mouse action through `self.session.input(...)`.
    /// Never bumps the physical human-input preemption epoch.
    pub fn apply_agent_mouse(
        &mut self,
        req: &rubylight_native_api::mcp_ipc::MouseActionReq,
        geom: &rubylight_native_api::mcp_ipc::DisplayGeometry,
    ) -> Result<(), String> {
        use rubylight_native_api::mcp_ipc::{MouseActionKind, MouseButton};
        let ref_w = geom.stream_width.clamp(1, i16::MAX as u32) as i16;
        let ref_h = geom.stream_height.clamp(1, i16::MAX as u32) as i16;
        let map_pt = |x: f64, y: f64| -> Result<(i16, i16), String> {
            let (px, py) = geom.logical_to_stream(x, y).map_err(str::to_owned)?;
            let sx = ((px as u64 * ref_w as u64) / geom.stream_width.max(1) as u64)
                .min((ref_w - 1) as u64) as i16;
            let sy = ((py as u64 * ref_h as u64) / geom.stream_height.max(1) as u64)
                .min((ref_h - 1) as u64) as i16;
            Ok((sx, sy))
        };
        let start_pt = match (req.x, req.y) {
            (Some(x), Some(y)) => Some(map_pt(x, y)?),
            (None, None) => None,
            _ => return Err("both x and y must be provided together".to_owned()),
        };
        let btn = agent_mouse_button(req.button.unwrap_or(MouseButton::Left));
        let mut send_err: Option<String> = None;

        match req.kind {
            MouseActionKind::Move => {
                let (x, y) = start_pt.ok_or_else(|| "move requires x and y".to_owned())?;
                self.session.input(|q| {
                    if let Err(e) = q.send_mouse_position(x, y, ref_w, ref_h) {
                        send_err = Some(e.to_string());
                    }
                });
            }
            MouseActionKind::Click => {
                self.session.input(|q| {
                    if let Some((x, y)) = start_pt
                        && let Err(e) = q.send_mouse_position(x, y, ref_w, ref_h)
                    {
                        send_err = Some(e.to_string());
                        return;
                    }
                    if let Err(e) = execute_agent_click_once(q, &mut self.mouse_down, btn) {
                        send_err = Some(e);
                    }
                });
                if send_err.is_some() && self.mouse_down.contains(&btn) {
                    self.raise_all_keys();
                }
            }
            MouseActionKind::DoubleClick => {
                self.session.input(|q| {
                    if let Some((x, y)) = start_pt
                        && let Err(e) = q.send_mouse_position(x, y, ref_w, ref_h)
                    {
                        send_err = Some(e.to_string());
                        return;
                    }
                    for _ in 0..2 {
                        if let Err(e) = execute_agent_click_once(q, &mut self.mouse_down, btn) {
                            send_err = Some(e);
                            return;
                        }
                    }
                });
                if send_err.is_some() && self.mouse_down.contains(&btn) {
                    self.raise_all_keys();
                }
            }
            MouseActionKind::RightClick => {
                let right = agent_mouse_button(MouseButton::Right);
                self.session.input(|q| {
                    if let Some((x, y)) = start_pt
                        && let Err(e) = q.send_mouse_position(x, y, ref_w, ref_h)
                    {
                        send_err = Some(e.to_string());
                        return;
                    }
                    if let Err(e) = execute_agent_click_once(q, &mut self.mouse_down, right) {
                        send_err = Some(e);
                    }
                });
                if send_err.is_some() && self.mouse_down.contains(&right) {
                    self.raise_all_keys();
                }
            }
            MouseActionKind::Down => {
                self.session.input(|q| {
                    if let Err(e) = execute_agent_mouse_down(
                        q,
                        &mut self.mouse_down,
                        btn,
                        start_pt,
                        ref_w,
                        ref_h,
                    ) {
                        send_err = Some(e);
                    }
                });
            }
            MouseActionKind::Up => {
                self.session.input(|q| {
                    if let Err(e) =
                        execute_agent_mouse_up(q, &mut self.mouse_down, btn, start_pt, ref_w, ref_h)
                    {
                        send_err = Some(e);
                    }
                });
            }
            MouseActionKind::Drag => {
                let (x, y) = start_pt.ok_or_else(|| "drag requires x and y".to_owned())?;
                let (to_x, to_y) = match (req.to_x, req.to_y) {
                    (Some(tx), Some(ty)) => map_pt(tx, ty)?,
                    _ => return Err("drag requires to_x and to_y".to_owned()),
                };
                self.session.input(|q| {
                    if let Err(e) = execute_agent_drag(
                        q,
                        &mut self.mouse_down,
                        btn,
                        (x, y),
                        (to_x, to_y),
                        ref_w,
                        ref_h,
                    ) {
                        send_err = Some(e);
                    }
                });
                if send_err.is_some() {
                    self.raise_all_keys();
                }
            }
            MouseActionKind::Scroll => {
                self.session.input(|q| {
                    if let Some((x, y)) = start_pt
                        && let Err(e) = q.send_mouse_position(x, y, ref_w, ref_h)
                    {
                        send_err = Some(e.to_string());
                        return;
                    }
                    if let Err(e) =
                        q.send_wheel_turn(f64::from(req.scroll_x), f64::from(req.scroll_y))
                    {
                        send_err = Some(e.to_string());
                    }
                });
            }
        }
        match send_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Injects authorized agent UTF-8 text through `self.session.input(...)`.
    /// Never bumps the physical human-input preemption epoch.
    pub fn apply_agent_text(&mut self, text: &str) -> Result<(), String> {
        if text.is_empty() {
            return Ok(());
        }
        let mut send_err: Option<String> = None;
        self.session.input(|q| {
            if let Err(e) = q.send_text(text) {
                send_err = Some(e.to_string());
            }
        });
        match send_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Injects an authorized agent hotkey chord (press in order, release in reverse order)
    /// through `self.session.input(...)`. Rejects `Ctrl+Alt+Esc` and any configured
    /// `panic_hotkey`. Never bumps the physical human-input preemption epoch.
    pub fn apply_agent_hotkey(
        &mut self,
        keys: &[String],
        configured_panic_hotkey: Option<&str>,
    ) -> Result<(), String> {
        let resolved =
            resolve_agent_hotkey_keys(keys, self.system_keys(), configured_panic_hotkey)?;
        let mut send_err: Option<String> = None;
        self.session.input(|q| {
            if let Err(e) = execute_agent_hotkey(q, &mut self.keys_down, &resolved) {
                send_err = Some(e);
            }
        });
        if send_err.is_some() {
            self.raise_all_keys();
        }
        match send_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Routes an authorized MCP `ClipboardSet` through host clipboard sync without mutating
    /// the local desktop clipboard, returning `Unsupported` when host clipboard sync is disabled.
    /// The PC is asked what it allows first, which can take a while: `allowed` tells right
    /// before the text goes out whether the agent is still in control.
    pub fn spawn_agent_clipboard_set(
        &self,
        text: String,
        allowed: impl Fn() -> Result<(), (rubylight_native_api::mcp_ipc::McpErrorCode, String)>
        + Send
        + 'static,
        on_done: impl FnOnce(Result<(), (rubylight_native_api::mcp_ipc::McpErrorCode, String)>)
        + Send
        + 'static,
    ) {
        use rubylight_native_api::mcp_ipc::McpErrorCode;
        if !self.facts.clipboard {
            on_done(Err((
                McpErrorCode::Unsupported,
                "host clipboard sync is disabled or unsupported".to_owned(),
            )));
            return;
        }
        let Some(client) = lock(&self.shared.host_client).clone() else {
            on_done(Err((
                McpErrorCode::NoSession,
                "host clipboard client is unavailable".to_owned(),
            )));
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("nightjar-mcp-clip-set".into())
            .spawn(move || {
                let res = client
                    .server_info_https()
                    .map_err(|e| (McpErrorCode::Internal, e.to_string()))
                    .and_then(|info| {
                        if !info.capabilities.has(Feature::Clipboard)
                            || info.permission.is_some_and(|p| {
                                p & nightjar_core::http::PERMISSION_CLIPBOARD_SET == 0
                            })
                        {
                            return Err((
                                McpErrorCode::Unsupported,
                                "host clipboard sync is disabled or denied by the PC".to_owned(),
                            ));
                        }
                        allowed()?;
                        client
                            .send_clipboard(&text)
                            .map_err(|e| (McpErrorCode::Internal, e.to_string()))
                    });
                on_done(res);
            });
        if let Err(e) = spawned {
            eprintln!("nightjar: failed to spawn MCP clipboard-set worker: {e}");
        }
    }

    /// Routes an authorized MCP `ClipboardGet` through host clipboard sync instead of leaking
    /// the local desktop clipboard, returning `Unsupported` when host clipboard sync is disabled.
    pub fn spawn_agent_clipboard_get(
        &self,
        on_done: impl FnOnce(Result<String, (rubylight_native_api::mcp_ipc::McpErrorCode, String)>)
        + Send
        + 'static,
    ) {
        use rubylight_native_api::mcp_ipc::McpErrorCode;
        if !self.facts.clipboard {
            on_done(Err((
                McpErrorCode::Unsupported,
                "host clipboard sync is disabled or unsupported".to_owned(),
            )));
            return;
        }
        let Some(client) = lock(&self.shared.host_client).clone() else {
            on_done(Err((
                McpErrorCode::NoSession,
                "host clipboard client is unavailable".to_owned(),
            )));
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("nightjar-mcp-clip-get".into())
            .spawn(move || {
                let res = client
                    .server_info_https()
                    .map_err(|e| (McpErrorCode::Internal, e.to_string()))
                    .and_then(|info| {
                        if !info.capabilities.has(Feature::Clipboard)
                            || info.permission.is_some_and(|p| {
                                p & nightjar_core::http::PERMISSION_CLIPBOARD_READ == 0
                            })
                        {
                            return Err((
                                McpErrorCode::Unsupported,
                                "host clipboard sync is disabled or denied by the PC".to_owned(),
                            ));
                        }
                        client
                            .clipboard()
                            .map_err(|e| (McpErrorCode::Internal, e.to_string()))
                    });
                on_done(res);
            });
        if let Err(e) = spawned {
            eprintln!("nightjar: failed to spawn MCP clipboard-get worker: {e}");
        }
    }

    /// Releases any agent-held keyboard keys and mouse buttons reported by `AgentGuard`.
    /// Never bumps the physical human-input preemption epoch.
    pub fn release_agent_held(&mut self, release: &rubylight_native_api::mcp_ipc::HeldRelease) {
        if release.is_empty() {
            return;
        }
        let vks: Vec<u16> = release
            .keys
            .iter()
            .filter_map(|name| agent_vk_for_name(name).map(|(vk, _, _)| vk))
            .collect();
        let btns: Vec<u8> = release
            .buttons
            .iter()
            .copied()
            .map(agent_mouse_button)
            .collect();
        for vk in &vks {
            self.keys_down.remove(vk);
        }
        for btn in &btns {
            self.mouse_down.remove(btn);
        }
        self.session.input(|q| {
            for vk in vks {
                let _ = q.send_keyboard(0x8000 | vk, false, 0, 0);
            }
            for btn in btns {
                let _ = q.send_mouse_button(btn, false);
            }
        });
    }

    /// Sends this device's clipboard to the PC (`send == true`) or fetches the PC's clipboard
    /// (`send == false`). Handles images as well as text when the host supports
    /// `image_clipboard`: a copy that holds both goes as its text ([`nightjar_policy::clipboard::goes_as_text`]).
    pub fn clipboard(&mut self, send: bool) {
        if (!self.facts.clipboard && !self.facts.image_clipboard) || self.clipboard_busy {
            return;
        }
        let client = lock(&self.shared.host_client)
            .clone()
            .expect("connected HTTP client");
        let text_supported = self.facts.clipboard;
        let image_supported = self.facts.image_clipboard;
        if send {
            // SAFETY: SDL clipboard queries run on the main thread; SDL_GetClipboardText returns
            // either null or a newly allocated NUL-terminated buffer freed with SDL_free.
            let read = unsafe {
                if !SDL_HasClipboardText() {
                    Ok(String::new())
                } else {
                    let text = SDL_GetClipboardText();
                    if text.is_null() {
                        Err(())
                    } else {
                        let value = std::ffi::CStr::from_ptr(text)
                            .to_string_lossy()
                            .into_owned();
                        SDL_free(text.cast());
                        Ok(value)
                    }
                }
            };
            let as_text = text_supported
                && read
                    .as_ref()
                    .is_ok_and(|text| nightjar_policy::clipboard::goes_as_text(text));
            let mut image_error_msg = None;
            if image_supported && !as_text {
                match crate::clipboard::read() {
                    Ok(Some(local)) => {
                        let shared = self.shared.clone();
                        self.clipboard_busy = true;
                        std::thread::spawn(move || {
                            let result = crate::clipboard::to_png(local)
                                .map_err(|e| trf(MSG_LOCAL_CLIPBOARD_PNG_FAILED, &[&e]))
                                .and_then(|png| {
                                    client
                                        .send_clipboard_image(&png)
                                        .map_err(|e| image_error(e, true))
                                })
                                .map(|()| None);
                            shared.notify(Notice::ClipboardImage(result));
                        });
                        return;
                    }
                    Ok(None) => {
                        if !text_supported {
                            self.show_toast(tr(MSG_LOCAL_CLIPBOARD_NO_IMAGE));
                            return;
                        }
                    }
                    Err(error) => {
                        if !text_supported {
                            self.show_toast(trf(MSG_LOCAL_CLIPBOARD_IMAGE_READ_FAILED, &[&error]));
                            return;
                        }
                        image_error_msg =
                            Some(trf(MSG_LOCAL_CLIPBOARD_IMAGE_READ_FAILED, &[&error]));
                    }
                }
            }
            let text = match non_empty_clipboard_text(read) {
                Ok(value) => value,
                Err(message) => {
                    if let Some(err) = image_error_msg {
                        self.show_toast(err);
                    } else {
                        self.show_toast(tr(message));
                    }
                    return;
                }
            };
            let shared = self.shared.clone();
            self.clipboard_busy = true;
            std::thread::spawn(move || {
                let result = client
                    .server_info_https()
                    .map_err(|e| e.to_string())
                    .and_then(|info| {
                        if !info.capabilities.has(Feature::Clipboard)
                            || info.permission.is_some_and(|p| {
                                p & nightjar_core::http::PERMISSION_CLIPBOARD_SET == 0
                            })
                        {
                            return Err("The PC denied clipboard access.".into());
                        }
                        client
                            .send_clipboard(&text)
                            .map(|_| None)
                            .map_err(|e| e.to_string())
                    });
                shared.notify(Notice::Clipboard(result));
            });
        } else {
            let shared = self.shared.clone();
            self.clipboard_busy = true;
            std::thread::spawn(move || {
                let text = text_supported.then(|| {
                    let info = client.server_info_https().map_err(|e| e.to_string())?;
                    if !info.capabilities.has(Feature::Clipboard)
                        || info.permission.is_some_and(|p| {
                            p & nightjar_core::http::PERMISSION_CLIPBOARD_READ == 0
                        })
                    {
                        return Err("The PC denied clipboard access.".into());
                    }
                    client.clipboard().map_err(|e| e.to_string())
                });
                let image = image_supported
                    .then_some(|| client.clipboard_image().map_err(|e| image_error(e, false)));
                shared.notify(match pc_copy(text, image) {
                    PcCopy::Text(result) => Notice::Clipboard(result.map(Some)),
                    PcCopy::Image(result) => Notice::ClipboardImage(result.and_then(|png| {
                        crate::clipboard::from_png(&png)
                            .map(Some)
                            .map_err(|e| trf(MSG_HOST_IMAGE_READ_FAILED, &[&e]))
                    })),
                });
            });
        }
    }

    /// Opens the stream menu when a held Guide asked for it on the last tick, and returns a new
    /// join-request guest name if one arrived (`None` otherwise) so the UI shell can switch to the
    /// Guests page or show a toast.
    pub fn guide_menu_pending(&self) -> bool {
        self.guide_menu
    }

    pub fn open_guide_menu(
        &mut self,
        window: *mut SDL_Window,
        pads: &mut Gamepads,
    ) -> Option<String> {
        if std::mem::take(&mut self.guide_menu)
            && !self.menu_visible
            && local_controller_action_allowed(self.pads_focused())
        {
            self.toggle_menu(window, pads);
        }
        self.guests.take_prompt()
    }

    /// Whether incoming host rumble/haptic feedback should drive local motors right now.
    pub(super) fn rumble_allowed(&self) -> bool {
        (!self.menu_visible || self.split_pads_play())
            && !self.split_input_held()
            && !self.quick_suspend.paused()
            && !self.network_lost
            && (self.pads_focused() || self.settings.background_controllers)
    }

    /// What the menu had open ends with it.
    pub(super) fn end_menu_pages(&mut self, window: *mut SDL_Window) {
        self.flush_party_audio();
        self.session_page_open = false;
        self.session_page_busy = false;
        self.close_session_page_requested = false;
        self.shortcut_sheet = None;
        // The menu's own text field takes no more text once it closes.
        // SAFETY: a live window on the main thread.
        unsafe {
            if SDL_TextInputActive(window) && !SDL_StopTextInput(window) {
                eprintln!("nightjar: could not stop the menu's text input");
            }
        }
    }

    pub fn toggle_menu(&mut self, window: *mut SDL_Window, pads: &mut Gamepads) {
        // While End or Close game runs, the Session page stays so its answer (or failure) shows.
        if self.menu_visible && self.session_page_busy {
            return;
        }
        self.menu_visible = !self.menu_visible;
        let planes = self.kms_overlay_engaged();
        self.menu_turn
            .turned(self.menu_visible, planes, Instant::now());
        if self.menu_visible {
            // Keep the keyboard closed until the next tap, even if Start keeps focus.
            if cfg!(target_os = "ios") {
                self.text_field.put_away();
            }
            pads.stop_rumble();
            self.refresh_host_audio();
            self.look_at_output();
        } else {
            self.end_menu_pages(window);
        }
        self.text_field.apply(window, self.menu_visible);
        self.raise_all_keys_with_pad_mask(pads.active_mask());
        // Split screen: these controllers played on under a menu the other side's drove.
        if !self.split_pads_play() && !self.audio_only() {
            self.session.input(|q| pads.release(q));
            pads.leave_out_triggers();
        }
        // The launch curtain's buttons keep the pointer until it lifts (`follow_curtain`), and
        // nested overlays (built-in PC virtual keyboard, MCP agent banner, or pre-menu released
        // input) keep capture off until all overlays close and restore the saved pre-overlay state.
        let target = self
            .overlay_capture
            .set_menu(self.menu_visible, self.in_game, self.curtain_down())
            .unwrap_or(false);
        self.set_capture(window, target);
        self.needs_redraw = true;
    }

    /// Whether the PC speaks the Rubylight native API, so the Session page has something to show.
    pub fn session_page_available(&self) -> bool {
        self.facts.role == AppRole::Stream && self.plan.info.capabilities.has(Feature::NativeApi)
    }

    /// Returns the active shared host HTTP client, if connected.
    pub fn host_client(&self) -> Option<Arc<HostClient>> {
        lock(&self.shared.host_client).clone()
    }

    /// A guest may leave but has no game to quit on the PC.
    pub fn can_quit_game(&self) -> bool {
        let target = lock(&self.shared.game_target);
        !target.0 || target.1.is_some()
    }

    /// Whether the stream shows the PC's desktop, as its host says: there is no game to quit.
    pub fn shows_desktop(&self) -> bool {
        self.facts.role == AppRole::Stream && self.shared.desktop.load(Ordering::Relaxed)
    }

    /// Only an older PC without targeted Quit uses an unscoped request.
    pub fn quit_target(
        &self,
    ) -> Result<Option<nightjar_core::http::native_api::session::GameTarget>, HttpError> {
        self.shared.quit_target()
    }

    /// Marks the stream to quit the remote app on leave and exit cleanly.
    pub fn quit_app_and_leave(&mut self) {
        self.quit_on_leave = true;
        self.exit = Some(Exit::User);
    }

    /// The stream menu's header on its first page: the game's name over the stream's mode
    /// (`2560 × 1440 · 144 fps · HEVC HDR`, nightjar_policy::stream_menu::mode_line), the PC's name while
    /// the mode is not known. A remote monitor or input session keeps the menu's title.
    pub fn menu_header(&self) -> (String, String) {
        let place = format!("{} · {}", self.facts.app_name, self.facts.host_name);
        if self.facts.role != AppRole::Stream || self.facts.app_name.trim().is_empty() {
            return (tr(MSG_STREAM_MENU).to_owned(), place);
        }
        let size = |v: i32| u32::try_from(v).unwrap_or(0);
        let hdr = present::hdr_negotiated(self.settings.hdr, self.facts.format);
        let mode = nightjar_policy::stream_menu::mode_line(
            size(self.facts.width),
            size(self.facts.height),
            size(self.facts.fps),
            self.facts.format,
            hdr,
        );
        (
            self.facts.app_name.clone(),
            mode.unwrap_or_else(|| self.facts.host_name.clone()),
        )
    }

    /// Ctrl+Alt+Shift+H, or Help in the stream controls: the shortcut sheet opens over
    /// the stream (from the controls when they or the Session page are open), and the chord again
    /// closes it and the controls. It draws only while shown, like the controls.
    pub fn toggle_shortcut_sheet(&mut self, window: *mut SDL_Window, pads: &mut Gamepads) {
        let session_page = self.session_page_open.then_some(self.session_page_busy);
        match sheet_chord(self.menu_visible, self.shortcut_sheet, session_page) {
            SheetChord::Stay => {}
            SheetChord::Close => self.toggle_menu(window, pads),
            SheetChord::Open(from) => {
                if self.menu_visible {
                    if self.session_page_open && !self.session_page_busy {
                        self.session_page_open = false;
                        self.close_session_page_requested = true;
                    }
                } else {
                    self.toggle_menu(window, pads);
                }
                if self.menu_visible && !self.session_page_open {
                    self.shortcut_sheet = Some(from);
                    self.close_remote_pointer();
                    self.needs_redraw = true;
                }
            }
        }
    }

    /// Escape or B on the shortcut sheet: back to the controls it was opened from, or to the game
    /// when its chord opened it.
    pub fn close_shortcut_sheet(&mut self, window: *mut SDL_Window, pads: &mut Gamepads) {
        match self.shortcut_sheet.take() {
            Some(Sheet::FromChord) => self.toggle_menu(window, pads),
            Some(Sheet::FromMenu) | None => self.needs_redraw = true,
        }
    }

    pub fn send_shortcut(&mut self, shortcut: &crate::shortcuts::Shortcut) {
        let ready = self.focused && self.captured && self.facts.role != AppRole::RemoteMonitor;
        let system_keys = self
            .system_keys_toggled
            .unwrap_or(self.settings.capture_system_keys);
        if let Some(why) = shortcut_refusal(ready, system_keys, &shortcut.keys).or_else(|| {
            shortcut
                .steps
                .iter()
                .find_map(|step| shortcut_refusal(ready, system_keys, &step.keys))
        }) {
            self.show_toast(tr(why));
            return;
        }
        // A shortcut still held goes up first, so this one is pressed in full.
        self.release_shortcut();
        if self.shortcut_held.is_some() {
            self.show_toast(trf(
                MSG_SHORTCUT_NOT_SENT,
                &[&nightjar_core::input::InputError::QueueFull],
            ));
            return;
        }
        let now = Instant::now();
        match crate::shortcuts_runtime::Playback::new(shortcut, now) {
            Ok(playback) => {
                self.shortcut_held = Some(Box::new(playback));
                self.advance_shortcut(now, false);
            }
            Err(error) => self.show_toast(trf(MSG_SHORTCUT_NOT_SENT, &[&error])),
        }
    }

    /// The saved shortcut of a controller combo, unless it was deleted since the button was pressed.
    pub(super) fn send_pad_shortcut(
        &mut self,
        pads: &Gamepads,
        combo: nightjar_policy::controller::pad_shortcut::Combo,
    ) {
        if let Some(shortcut) = pads.shortcut_of(combo) {
            self.send_shortcut(&shortcut);
        }
    }

    pub(super) fn release_shortcut_when_due(&mut self, now: Instant) {
        if self
            .shortcut_release_in(now)
            .is_some_and(|wait| wait.is_zero())
        {
            self.advance_shortcut(now, !self.focused || !self.captured || self.menu_visible);
        }
    }

    pub(super) fn shortcut_release_in(&self, now: Instant) -> Option<Duration> {
        self.shortcut_held
            .as_ref()
            .map(|playback| playback.due_in(now))
    }

    /// Wait for the keyboard trigger's modifiers to go up before pressing the first macro key.
    pub fn queue_macro(&mut self, shortcut: Option<&crate::shortcuts::Shortcut>) -> bool {
        let ready = self.focused
            && self.captured
            && !self.menu_visible
            && !self.curtain_down()
            && !self.audio_only();
        if !self
            .pending_macro
            .queue_macro(shortcut, ready, self.shortcut_held.is_some())
        {
            return false;
        }
        self.advance_shortcut(Instant::now(), true);
        true
    }

    pub fn finish_macro_hotkey(&mut self, mods: SDL_Keymod) {
        if let Some(shortcut) = self.pending_macro.finish_macro_hotkey(mods) {
            self.send_shortcut(&shortcut);
        }
    }

    fn release_shortcut(&mut self) {
        self.pending_macro = Default::default();
        if self.shortcut_held.is_some() {
            self.advance_shortcut(Instant::now(), true);
        }
    }

    fn advance_shortcut(&mut self, now: Instant, cancel: bool) {
        let Some(mut playback) = self.shortcut_held.take() else {
            return;
        };
        let result = self
            .session
            .input(|q| playback.advance(now, cancel, &self.keys_down, q));
        match result {
            // Only a full queue can recover. A stopped stream must never spin on a past deadline.
            Ok(()) | Err(nightjar_core::input::InputError::QueueFull) if !playback.finished() => {
                self.shortcut_held = Some(playback);
            }
            Err(error) => self.show_toast(trf(MSG_SHORTCUT_NOT_SENT, &[&error])),
            Ok(()) => {}
        }
    }

    /// What the user changed of the overlay since the settings last kept it: the stream menu and
    /// the shortcut change the global setting too, as on Android. Only the changed values, since
    /// the others may be this PC's, game's or profile's own and are not the global ones.
    pub fn take_overlay_change(&mut self) -> Option<OverlayChange> {
        let now = (self.overlay_visible, self.overlay_mode, self.overlay_corner);
        let change = overlay_change(self.overlay_kept, now)?;
        self.overlay_kept = now;
        Some(change)
    }

    /// Writes what the user changed in the stream menu since the settings last kept it (touch input,
    /// on-screen controls, audio haptics, video scaling) into `settings`; whether anything was.
    pub fn keep_menu_changes(&mut self, settings: &mut config::Settings) -> bool {
        let now = MenuSettings::of(&self.settings);
        if now == self.menu_kept {
            return false;
        }
        now.store_changes(self.menu_kept, settings);
        self.menu_kept = now;
        true
    }

    /// The overlay opacity the user chose in the Control Center since the settings last kept it.
    pub fn take_overlay_opacity_change(&mut self) -> Option<u32> {
        (self.overlay_opacity != self.overlay_opacity_kept).then(|| {
            self.overlay_opacity_kept = self.overlay_opacity;
            self.overlay_opacity
        })
    }

    /// The overlay size the user chose in the Control Center since the settings last kept it.
    pub fn take_overlay_size_change(&mut self) -> Option<u32> {
        (self.overlay_size != self.overlay_size_kept).then(|| {
            self.overlay_size_kept = self.overlay_size;
            self.overlay_size
        })
    }

    /// The values the user chose for Compact in the Control Center since the settings last kept them.
    pub fn take_compact_metrics_change(&mut self) -> Option<u32> {
        (self.compact_metrics != self.compact_metrics_kept).then(|| {
            self.compact_metrics_kept = self.compact_metrics;
            self.compact_metrics
        })
    }

    /// Whether the stream has shown its first picture.
    pub fn has_picture(&self) -> bool {
        self.first_frame
    }

    /// A stream that is to show the PC's picture and hasn't yet: whether this PC keeps why such a
    /// stream failed. None once a picture was there, and for a stream without one.
    pub fn no_picture_yet(&self) -> Option<bool> {
        let shows = self.facts.role != AppRole::InputOnly && !self.audio_only();
        (shows && !self.video_started()).then(|| self.plan.info.capabilities.keeps_failure_reason())
    }

    /// Ends a stream that shows nothing although the engine, which ends one whose video never
    /// comes, goes on: the PC's picture is here and this device doesn't show it. That is the
    /// decoder's failure, which has its own way out, and no firewall's. None while there is still
    /// time, and once a picture was shown.
    pub fn first_picture_overdue(&mut self) -> Option<Exit> {
        /// As long as the engine gives a picture whose first packet is here.
        const SHOWING: Duration = Duration::from_secs(10);
        if self.facts.role == AppRole::InputOnly || self.audio_only() || self.first_frame {
            return None;
        }
        if self.session.stats().video.frames_completed > 0 {
            let since = *self.picture_came.get_or_insert_with(Instant::now);
            return (since.elapsed() > SHOWING).then(|| {
                Exit::DecoderFailed(tr("Nightjar couldn’t show the video on this device.").into())
            });
        }
        // The engine's own limits have passed: it doesn't answer any more.
        let engine = self.plan.first_video_wait() + SHOWING + Duration::from_secs(2);
        (self.since_start() > engine).then_some(Exit::Terminated(
            nightjar_core::session::error::NO_VIDEO_TRAFFIC,
        ))
    }

    /// [`LaunchPlan::http_port`] of this stream's PC.
    pub fn http_port(&self) -> u16 {
        self.plan.http_port()
    }

    /// Why the PC ended this stream, when the session asked it after a silence.
    pub fn host_reason(&self) -> Option<String> {
        lock(&self.shared.host_reason).clone()
    }

    /// The app this stream started or joined.
    pub fn app(&self) -> &App {
        &self.plan.app
    }

    /// Whether this stream began by joining the game the PC runs, another device's too. A reconnect
    /// keeps it (`LaunchPlan::joined`).
    pub fn joined(&self) -> bool {
        self.plan.joined
    }

    /// Input-only through a small ordinary stream: video and audio arrive and are discarded.
    pub fn small_stream_input_only(&self) -> bool {
        self.plan.small_stream_input_only
    }

    /// Input stays local in both one-way audio modes.
    pub fn audio_only(&self) -> bool {
        self.plan.audio_only.is_some()
    }

    /// Microphone only: starts asking the PC every few seconds whether another device's
    /// microphone plays (`GET /session`); `wake` redraws when that changes.
    pub fn watch_microphone_busy(&mut self, wake: Waker) {
        if !self.plan.mic_only() || !self.plan.info.capabilities.has(Feature::MicOnly) {
            return;
        }
        let identity = self.plan.identity.clone();
        let record = self.plan.record.clone();
        self.microphone_busy = MicrophoneBusyWatch::start(
            move || {
                host_client_for(&identity, &record, &record.address)
                    .map(|c| move || c.microphone_busy().map_err(|e| e.to_string()))
            },
            wake,
            MICROPHONE_BUSY_EVERY,
        );
    }

    /// Whether the PC said, last time it was asked, that another device's microphone plays.
    pub fn microphone_busy(&self) -> bool {
        self.microphone_busy
            .as_ref()
            .is_some_and(MicrophoneBusyWatch::busy)
    }

    pub fn since_start(&self) -> Duration {
        self.started.elapsed()
    }

    /// The stream ends into a reconnect, on its own or by the player's choice: the decoder's
    /// device and codec context are kept for the session that follows it when it is the same
    /// stream (`stream::pipeline::Decoder::cleanup`).
    pub fn keep_decoder_for_reconnect(&self, keep: bool) {
        self.shared.keep_decoder.store(keep, Ordering::Relaxed);
    }

    #[cfg(windows)]
    pub fn take_device(&mut self) -> crate::media::DeviceRef {
        std::mem::take(&mut self.plan.device)
    }
    pub fn device_removed(&self) -> bool {
        self.plan.device.is_removed()
    }
    /// Shared atomic latch set by any decoder thread that observes `VK_ERROR_DEVICE_LOST` or
    /// `Notice::RenderDeviceLost`; kept by `Recovery` across asynchronous teardown so late device
    /// loss after `Streaming` drops still triggers renderer recovery.
    pub fn loss_flag(&self) -> Arc<std::sync::atomic::AtomicBool> {
        self.shared.render_device_lost.clone()
    }
    /// Whether this stream observed render-device loss independently of which `Exit` reason won
    /// `self.exit` (covers native Vulkan `VK_ERROR_DEVICE_LOST`, SDL render-device events, and
    /// Windows D3D11 device removal).
    pub fn render_device_lost(&self) -> bool {
        self.render_device_lost
            || self.shared.render_device_lost.load(Ordering::Acquire)
            || self.device_removed()
    }
    pub fn note_render_device_lost(&mut self, reason: String) {
        record_render_device_lost(
            &mut self.render_device_lost,
            &mut self.retry_now,
            &mut self.exit,
            reason,
        );
    }
    pub fn check_render_device_lost(&mut self) -> bool {
        let lost = crate::render_device::event_pending() || self.device_removed();
        if lost {
            self.note_render_device_lost(crate::render_device::lost_reason().into());
        }
        lost
    }
}

/// Records render-device loss independently of `exit`: an earlier termination or decoder error
/// keeps its user-facing `exit` reason while the device-loss latch still forces renderer recovery.
fn record_render_device_lost(
    render_device_lost: &mut bool,
    retry_now: &mut bool,
    exit: &mut Option<Exit>,
    reason: String,
) {
    *render_device_lost = true;
    *retry_now = true;
    exit.get_or_insert(Exit::RenderDeviceLost(reason));
}

/// What "Get clipboard" takes from the PC.
#[derive(Debug, PartialEq, Eq)]
enum PcCopy {
    Text(Result<String, String>),
    Image(Result<Vec<u8>, String>),
}

/// The PC's `text` where it is what was copied, else its picture; `image` is asked for only then. A PC
/// that offers one of the two leaves the other out.
fn pc_copy(
    text: Option<Result<String, String>>,
    image: Option<impl FnOnce() -> Result<Option<Vec<u8>>, String>>,
) -> PcCopy {
    let as_text = matches!(&text, Some(Ok(text)) if nightjar_policy::clipboard::goes_as_text(text));
    let picture = image.filter(|_| !as_text).map(|image| image());
    match (picture, text) {
        (Some(Ok(Some(png))), _) => PcCopy::Image(Ok(png)),
        (Some(Err(_)), Some(Ok(text))) if !text.is_empty() => PcCopy::Text(Ok(text)),
        (Some(Err(error)), _) => PcCopy::Image(Err(error)),
        (_, Some(text)) => PcCopy::Text(text),
        (_, None) => PcCopy::Image(Err(tr(MSG_HOST_CLIPBOARD_NO_IMAGE).to_owned())),
    }
}

/// Validates a local clipboard read before sending it to the PC: empty text refuses the send so
/// an empty clipboard never wipes the PC's clipboard.
fn non_empty_clipboard_text(read: Result<String, ()>) -> Result<String, &'static str> {
    match read {
        Err(()) => Err(MSG_LOCAL_CLIPBOARD_READ_FAILED),
        Ok(value) if value.is_empty() => Err(MSG_LOCAL_CLIPBOARD_NO_TEXT),
        Ok(value) => Ok(value),
    }
}

pub(super) fn modifier_bit_for_vk(vk: u16) -> u8 {
    match vk {
        0xA0 | 0xA1 => modifier::SHIFT,
        0xA2 | 0xA3 => modifier::CTRL,
        0xA4 | 0xA5 => modifier::ALT,
        0x5B | 0x5C => modifier::META,
        _ => 0,
    }
}

fn execute_agent_click_once(
    q: &mut nightjar_core::input::InputQueue,
    mouse_down: &mut HashSet<u8>,
    btn: u8,
) -> Result<(), String> {
    if let Err(e) = q.send_mouse_button(btn, true) {
        return Err(e.to_string());
    }
    mouse_down.insert(btn);
    if let Err(e) = q.send_mouse_button(btn, false) {
        eprintln!("nightjar: agent click release failed for button {btn}: {e}");
        return Err(format!("click release failed: {e}"));
    }
    mouse_down.remove(&btn);
    Ok(())
}

fn execute_agent_mouse_down(
    q: &mut nightjar_core::input::InputQueue,
    mouse_down: &mut HashSet<u8>,
    btn: u8,
    start_pt: Option<(i16, i16)>,
    ref_w: i16,
    ref_h: i16,
) -> Result<(), String> {
    if let Some((x, y)) = start_pt
        && let Err(e) = q.send_mouse_position(x, y, ref_w, ref_h)
    {
        return Err(e.to_string());
    }
    if let Err(e) = q.send_mouse_button(btn, true) {
        return Err(e.to_string());
    }
    mouse_down.insert(btn);
    Ok(())
}

fn execute_agent_mouse_up(
    q: &mut nightjar_core::input::InputQueue,
    mouse_down: &mut HashSet<u8>,
    btn: u8,
    start_pt: Option<(i16, i16)>,
    ref_w: i16,
    ref_h: i16,
) -> Result<(), String> {
    if let Some((x, y)) = start_pt
        && let Err(e) = q.send_mouse_position(x, y, ref_w, ref_h)
    {
        return Err(e.to_string());
    }
    if let Err(e) = q.send_mouse_button(btn, false) {
        eprintln!("nightjar: agent mouse up failed for button {btn}: {e}");
        return Err(e.to_string());
    }
    mouse_down.remove(&btn);
    Ok(())
}

fn execute_agent_drag(
    q: &mut nightjar_core::input::InputQueue,
    mouse_down: &mut HashSet<u8>,
    btn: u8,
    from: (i16, i16),
    to: (i16, i16),
    ref_w: i16,
    ref_h: i16,
) -> Result<(), String> {
    execute_agent_drag_with(
        q,
        mouse_down,
        btn,
        from,
        to,
        (ref_w, ref_h),
        |q, x, y, w, h| q.send_mouse_position(x, y, w, h),
    )
}

fn execute_agent_drag_with(
    q: &mut nightjar_core::input::InputQueue,
    mouse_down: &mut HashSet<u8>,
    btn: u8,
    from: (i16, i16),
    to: (i16, i16),
    (ref_w, ref_h): (i16, i16),
    mut send_pos: impl FnMut(
        &mut nightjar_core::input::InputQueue,
        i16,
        i16,
        i16,
        i16,
    ) -> Result<(), nightjar_core::input::InputError>,
) -> Result<(), String> {
    send_pos(q, from.0, from.1, ref_w, ref_h).map_err(|e| e.to_string())?;
    q.send_mouse_button(btn, true).map_err(|e| e.to_string())?;
    mouse_down.insert(btn);
    let move_err = send_pos(q, to.0, to.1, ref_w, ref_h)
        .err()
        .map(|e| e.to_string());
    let release_err = match q.send_mouse_button(btn, false) {
        Ok(()) => {
            mouse_down.remove(&btn);
            None
        }
        Err(e) => {
            eprintln!("nightjar: agent drag release failed for button {btn}: {e}");
            Some(format!("drag release failed: {e}"))
        }
    };
    match (move_err, release_err) {
        (None, None) => Ok(()),
        (Some(m), None) => Err(m),
        (None, Some(r)) => Err(r),
        (Some(m), Some(r)) => Err(format!("{m}; {r}")),
    }
}

fn resolve_agent_hotkey_keys(
    keys: &[String],
    system_keys: bool,
    configured_panic_hotkey: Option<&str>,
) -> Result<Vec<(u16, u8, u8)>, String> {
    if keys.is_empty() {
        return Err("hotkey requires at least one key".to_owned());
    }
    if rubylight_native_api::mcp_ipc::guard::hotkey_matches_panic(keys, configured_panic_hotkey) {
        return Err("agent cannot invoke the panic kill-switch chord".to_owned());
    }
    let mut resolved = Vec::with_capacity(keys.len());
    let mut combined_mods = 0u8;
    let mut has_esc = false;
    for name in keys {
        let (vk, mod_bit, flags) =
            agent_vk_for_name(name).ok_or_else(|| format!("unknown hotkey key: {name}"))?;
        if mod_bit == modifier::META && !system_keys {
            return Err(tr(MSG_SHORTCUT_NEEDS_SYSTEM_KEYS).to_owned());
        }
        if vk == 0x1B {
            has_esc = true;
        }
        combined_mods |= mod_bit;
        resolved.push((vk, mod_bit, flags));
    }
    if has_esc && (combined_mods & modifier::CTRL) != 0 && (combined_mods & modifier::ALT) != 0 {
        return Err("agent cannot invoke the panic kill-switch chord".to_owned());
    }
    Ok(resolved)
}

fn execute_agent_hotkey(
    q: &mut nightjar_core::input::InputQueue,
    keys_down: &mut HashSet<u16>,
    resolved: &[(u16, u8, u8)],
) -> Result<(), String> {
    let mut active_mods = 0u8;
    let mut pressed: Vec<(u16, u8, u8)> = Vec::with_capacity(resolved.len());
    let mut first_err: Option<String> = None;
    for &(vk, mod_bit, flags) in resolved {
        active_mods |= mod_bit;
        if let Err(e) = q.send_keyboard(0x8000 | vk, true, active_mods, flags) {
            first_err = Some(e.to_string());
            break;
        }
        keys_down.insert(vk);
        pressed.push((vk, active_mods, flags));
    }
    let mut release_errs: Vec<String> = Vec::new();
    for (vk, mods, flags) in pressed.into_iter().rev() {
        match q.send_keyboard(0x8000 | vk, false, mods & !modifier_bit_for_vk(vk), flags) {
            Ok(()) => {
                keys_down.remove(&vk);
            }
            Err(e) => {
                eprintln!("nightjar: agent hotkey release failed for vk {vk:#x}: {e}");
                release_errs.push(format!("vk {vk:#x}: {e}"));
            }
        }
    }
    match (first_err, release_errs.is_empty()) {
        (None, true) => Ok(()),
        (Some(e), true) => Err(e),
        (None, false) => Err(format!(
            "hotkey release failed: {}",
            release_errs.join(", ")
        )),
        (Some(e), false) => Err(format!(
            "{e}; hotkey release failed: {}",
            release_errs.join(", ")
        )),
    }
}

fn agent_mouse_button(btn: rubylight_native_api::mcp_ipc::MouseButton) -> u8 {
    use rubylight_native_api::mcp_ipc::MouseButton;
    match btn {
        MouseButton::Left => mouse_button::LEFT,
        MouseButton::Right => mouse_button::RIGHT,
        MouseButton::Middle => mouse_button::MIDDLE,
        MouseButton::X1 => mouse_button::X1,
        MouseButton::X2 => mouse_button::X2,
    }
}

fn agent_vk_for_name(name: &str) -> Option<(u16, u8, u8)> {
    let lower = name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }
    let hit = match lower.as_str() {
        "ctrl" | "control" | "lctrl" => (0xA2, modifier::CTRL, 0),
        "rctrl" => (0xA3, modifier::CTRL, 0),
        "shift" | "lshift" => (0xA0, modifier::SHIFT, 0),
        "rshift" => (0xA1, modifier::SHIFT, 0),
        "alt" | "option" | "lalt" => (0xA4, modifier::ALT, 0),
        "ralt" | "altgr" => (0xA5, modifier::ALT, 0),
        "win" | "meta" | "super" | "cmd" | "command" | "lwin" => (0x5B, modifier::META, 0),
        "rwin" => (0x5C, modifier::META, 0),
        "esc" | "escape" => (0x1B, 0, 0),
        "enter" | "return" => (0x0D, 0, 0),
        "tab" => (0x09, 0, 0),
        "space" => (0x20, 0, 0),
        "backspace" | "bs" => (0x08, 0, 0),
        "delete" | "del" => (0x2E, 0, 0),
        "insert" | "ins" => (0x2D, 0, 0),
        "home" => (0x24, 0, 0),
        "end" => (0x23, 0, 0),
        "pageup" | "pgup" => (0x21, 0, 0),
        "pagedown" | "pgdn" => (0x22, 0, 0),
        "up" | "arrowup" => (0x26, 0, 0),
        "down" | "arrowdown" => (0x28, 0, 0),
        "left" | "arrowleft" => (0x25, 0, 0),
        "right" | "arrowright" => (0x27, 0, 0),
        "capslock" => (0x14, 0, 0),
        "printscreen" | "prtsc" => (0x2C, 0, 0),
        "pause" => (0x13, 0, 0),
        ";" | "semicolon" => (0xBA, 0, 0),
        "=" | "equals" | "plus" => (0xBB, 0, 0),
        "," | "comma" => (0xBC, 0, 0),
        "-" | "minus" => (0xBD, 0, 0),
        "." | "period" => (0xBE, 0, 0),
        "/" | "slash" => (0xBF, 0, 0),
        "`" | "grave" | "backtick" => (0xC0, 0, 0),
        "[" | "leftbracket" => (0xDB, 0, 0),
        "\\" | "backslash" => (0xDC, 0, 0),
        "]" | "rightbracket" => (0xDD, 0, 0),
        "'" | "apostrophe" | "quote" => (0xDE, 0, 0),
        s if s.starts_with('f') && s.len() <= 3 => {
            let n: u16 = s[1..].parse().ok()?;
            if !(1..=24).contains(&n) {
                return None;
            }
            (0x70 + (n - 1), 0, 0)
        }
        s if s.len() == 1 => {
            let b = s.as_bytes()[0];
            if b.is_ascii_lowercase() {
                (u16::from(b.to_ascii_uppercase()), 0, 0)
            } else if b.is_ascii_digit() {
                (u16::from(b), 0, 0)
            } else if b == b' ' {
                (0x20, 0, 0)
            } else {
                return None;
            }
        }
        _ => return None,
    };
    Some(hit)
}

const VK_LWIN: u16 = 0x5B;
const VK_RWIN: u16 = 0x5C;

/// Releases any currently-held Windows keys (`VK_LWIN`/`VK_RWIN`) from both the main loop and
/// `DirectMotion` while leaving other held keys/modifiers untouched.
fn release_held_win_keys(
    keys_down: &mut HashSet<u16>,
    direct_win_keys: [Option<u16>; 2],
    q: &mut nightjar_core::input::InputQueue,
) {
    for win_key in [VK_LWIN, VK_RWIN] {
        let was_main = keys_down.remove(&win_key);
        let was_direct = direct_win_keys.contains(&Some(win_key));
        if was_main || was_direct {
            let _ = q.send_keyboard(0x8000 | win_key, false, 0, 0);
        }
    }
}

/// Sends `events` and notes in `keys_down` what they hold down on the PC. Keys that still wait
/// behind a password are not noted yet: their release may be dropped there, and has to come from
/// [`release_held_inputs`] then.
pub(super) fn send_keys(
    keys_down: &mut HashSet<u16>,
    events: &[(u16, bool, u8, u8)],
    q: &mut nightjar_core::input::InputQueue,
) {
    for &(vk, down, modifiers, flags) in events {
        if down {
            keys_down.insert(vk);
        } else {
            keys_down.remove(&vk);
        }
        let _ = q.send_keyboard(0x8000 | vk, down, modifiers, flags);
    }
}

/// Releases every key, mouse button and touch point currently held by either the main loop or
/// `DirectMotion` (before SDL's queue has been drained). Windows keys (`VK_LWIN`/`VK_RWIN`) go up
/// before Ctrl/Shift/Alt so Windows never observes a bare Win tap.
fn release_held_inputs(
    keys_down: &mut HashSet<u16>,
    mouse_down: &mut HashSet<u8>,
    direct_keys: HashSet<u16>,
    direct_buttons: HashSet<u8>,
    touch: &mut touch::Touch,
    q: &mut nightjar_core::input::InputQueue,
) {
    keys_down.extend(direct_keys);
    mouse_down.extend(direct_buttons);
    touch.release(q);
    for win_key in [VK_LWIN, VK_RWIN] {
        if keys_down.remove(&win_key) {
            let _ = q.send_keyboard(0x8000 | win_key, false, 0, 0);
        }
    }
    for key in keys_down.drain() {
        let _ = q.send_keyboard(0x8000 | key, false, 0, 0);
    }
    for button in mouse_down.drain() {
        let _ = q.send_mouse_button(button, false);
    }
}

/// The cursor request (`0x5540`) as sent, or as it would be sent now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CursorRequest {
    enabled: bool,
    /// The sprite draws the PC's cursor (Captured with positions).
    overlay_mode: bool,
    want_position: bool,
    /// Automatic mouse mode: positions and state, in both of its modes.
    automatic: bool,
}

#[cfg(test)]
mod direct_motion_raise_keys_tests {
    use super::*;
    use nightjar_core::control::HostCapabilities;
    use nightjar_core::input::InputQueue;
    use nightjar_core::input::packets::magic;

    #[test]
    fn raise_all_keys_releases_direct_motion_sent_key_and_mouse_before_sdl_poll() {
        let mut queue = InputQueue::new(&HostCapabilities::default());
        // Simulate DirectMotion sending W (0x57) and Left Mouse Button (1) DOWN during present,
        // followed immediately by open_guide_menu()/follow_fullscreen() -> raise_all_keys()
        // before wait_stream_events() drains the SDL queue (`keys_down` and `mouse_down` are empty).
        let mut keys_down = HashSet::new();
        let mut mouse_down = HashSet::new();
        let direct_keys = HashSet::from([0x57u16]);
        let direct_buttons = HashSet::from([mouse_button::LEFT]);
        let mut touch = touch::Touch::default();

        release_held_inputs(
            &mut keys_down,
            &mut mouse_down,
            direct_keys,
            direct_buttons,
            &mut touch,
            &mut queue,
        );

        assert!(keys_down.is_empty());
        assert!(mouse_down.is_empty());
        let mut packets = Vec::new();
        queue.drain(Instant::now(), false, &mut packets);
        let magics: Vec<u32> = packets
            .iter()
            .filter(|p| p.data.len() >= 8)
            .map(|p| u32::from_le_bytes(p.data[4..8].try_into().unwrap()))
            .collect();
        assert!(
            magics.contains(&magic::KEY_UP),
            "expected KEY_UP in {magics:#x?}"
        );
        assert!(
            magics.contains(&magic::MOUSE_BUTTON_UP),
            "expected MOUSE_BUTTON_UP in {magics:#x?}"
        );

        // Also verify deduplication when a key/button is in both sets.
        let mut keys_down = HashSet::from([0x57u16]);
        let mut mouse_down = HashSet::from([mouse_button::LEFT]);
        release_held_inputs(
            &mut keys_down,
            &mut mouse_down,
            HashSet::from([0x57u16]),
            HashSet::from([mouse_button::LEFT]),
            &mut touch,
            &mut queue,
        );
        let mut dedup_packets = Vec::new();
        queue.drain(Instant::now(), false, &mut dedup_packets);
        assert_eq!(
            dedup_packets.len(),
            2,
            "each held key/button is released once"
        );
    }

    /// Spreadsheet cells are on the PC's clipboard as text and as a picture of themselves.
    #[test]
    fn a_copy_with_text_and_a_picture_is_fetched_as_its_text() {
        let get = |text: Option<Result<&str, &str>>, image: Option<Result<Option<&[u8]>, &str>>| {
            pc_copy(
                text.map(|text| text.map(str::to_owned).map_err(str::to_owned)),
                image.map(|image| {
                    move || {
                        image
                            .map(|png| png.map(<[u8]>::to_vec))
                            .map_err(str::to_owned)
                    }
                }),
            )
        };
        let (png, cells) = (Some(&b"png"[..]), "Name\tScore\r\nAda\t3\r\n");
        let text = |text: &str| PcCopy::Text(Ok(text.to_owned()));
        let image = PcCopy::Image(Ok(b"png".to_vec()));
        assert_eq!(get(Some(Ok(cells)), Some(Ok(png))), text(cells));
        // A picture alone, one a browser copied with its link, and one from a PC that failed to read text.
        assert_eq!(get(Some(Ok("")), Some(Ok(png))), image);
        assert_eq!(
            get(Some(Ok("https://a.example/b.png")), Some(Ok(png))),
            image
        );
        assert_eq!(get(Some(Err("no text")), Some(Ok(png))), image);
        assert_eq!(get(None, Some(Ok(png))), image);
        // A link that was copied as such, with or without an answer about pictures.
        let link = "https://a.example/";
        assert_eq!(get(Some(Ok(link)), Some(Ok(None))), text(link));
        assert_eq!(get(Some(Ok(link)), Some(Err("too large"))), text(link));
        assert_eq!(get(Some(Ok(link)), None), text(link));
        // The reason is the picture's where only a picture was there.
        let refused = PcCopy::Image(Err("too large".to_owned()));
        assert_eq!(get(Some(Ok("")), Some(Err("too large"))), refused);
        let denied = PcCopy::Text(Err("denied".to_owned()));
        assert_eq!(get(Some(Err("denied")), Some(Ok(None))), denied);
    }

    #[test]
    fn empty_local_clipboard_is_refused_before_sending() {
        assert_eq!(
            non_empty_clipboard_text(Ok(String::new())),
            Err(MSG_LOCAL_CLIPBOARD_NO_TEXT)
        );
        assert_eq!(
            non_empty_clipboard_text(Err(())),
            Err(MSG_LOCAL_CLIPBOARD_READ_FAILED)
        );
        assert_eq!(non_empty_clipboard_text(Ok("   ".into())), Ok("   ".into()));
        assert_eq!(
            non_empty_clipboard_text(Ok("copied".into())),
            Ok("copied".into())
        );
    }

    fn key_up_vks(queue: &mut InputQueue) -> Vec<u16> {
        let mut packets = Vec::new();
        queue.drain(Instant::now(), false, &mut packets);
        packets
            .iter()
            .filter(|p| {
                p.data.len() >= 11
                    && u32::from_le_bytes(p.data[4..8].try_into().unwrap()) == magic::KEY_UP
            })
            .map(|p| u16::from_le_bytes(p.data[9..11].try_into().unwrap()) & 0x00FF)
            .collect()
    }

    #[test]
    fn raise_all_keys_releases_win_keys_before_ctrl_shift_and_alt() {
        let mut queue = InputQueue::new(&HostCapabilities::default());
        let mut keys_down = HashSet::from([0xA2u16, 0xA0u16, 0xA4u16, VK_LWIN]);
        let direct_keys = HashSet::from([0xA3u16, 0xA1u16, VK_RWIN]);
        let mut mouse_down = HashSet::new();
        let mut touch = touch::Touch::default();

        release_held_inputs(
            &mut keys_down,
            &mut mouse_down,
            direct_keys,
            HashSet::new(),
            &mut touch,
            &mut queue,
        );

        let vks = key_up_vks(&mut queue);
        assert_eq!(vks.len(), 7, "all 7 keys released once: {vks:#x?}");
        assert_eq!(
            &vks[..2],
            &[VK_LWIN, VK_RWIN],
            "VK_LWIN and VK_RWIN must be released before Ctrl/Shift/Alt: {vks:#x?}"
        );
        for other in [0xA0u16, 0xA1, 0xA2, 0xA3, 0xA4] {
            assert!(
                vks[2..].contains(&other),
                "expected {other:#x} released after Win keys: {vks:#x?}"
            );
        }
    }

    #[test]
    fn release_held_win_keys_releases_win_without_disturbing_ctrl_or_shift() {
        let mut queue = InputQueue::new(&HostCapabilities::default());
        let mut keys_down = HashSet::from([0xA2u16, 0xA0u16, VK_LWIN]);
        release_held_win_keys(&mut keys_down, [Some(VK_LWIN), Some(VK_RWIN)], &mut queue);

        assert_eq!(key_up_vks(&mut queue), vec![VK_LWIN, VK_RWIN]);
        assert_eq!(keys_down, HashSet::from([0xA2u16, 0xA0u16]));
    }

    #[test]
    fn render_device_loss_latches_even_when_termination_already_claimed_exit() {
        let mut lost = false;
        let mut retry_now = false;
        let mut exit = Some(Exit::Terminated(-1));

        record_render_device_lost(&mut lost, &mut retry_now, &mut exit, "device lost".into());

        assert!(
            lost,
            "render_device_lost must latch even if exit was already set"
        );
        assert!(retry_now);
        assert!(
            matches!(exit, Some(Exit::Terminated(-1))),
            "first exit reason stays intact while recovery latch is recorded separately"
        );

        let shared = pipeline::Shared::new(Arc::new(|| {}), 2);
        assert!(!shared.render_device_lost.load(Ordering::Acquire));
        shared.notify(Notice::Terminated(-1));
        assert!(!shared.render_device_lost.load(Ordering::Acquire));
        shared.notify(Notice::RenderDeviceLost("VK_ERROR_DEVICE_LOST".into()));
        assert!(shared.render_device_lost.load(Ordering::Acquire));
    }

    fn fill_queue_reliable(q: &mut InputQueue, count: usize) {
        // Fill with non-unreliable keyboard presses so `drop_unreliable()` cannot evict them.
        // `InputQueue::new` pre-queues GFE's haptics enable packet, so fill by target `len()`.
        let mut i = 0usize;
        while q.len() < count {
            let vk = 0x41u16 + (i % 26) as u16;
            q.send_keyboard(0x8000 | vk, true, 0, 0)
                .expect("pre-fill reliable queue slot");
            i += 1;
        }
    }

    fn mouse_button_events(q: &mut InputQueue) -> Vec<(u8, bool)> {
        let mut packets = Vec::new();
        q.drain(Instant::now(), false, &mut packets);
        packets
            .iter()
            .filter_map(|p| {
                if p.data.len() < 9 {
                    return None;
                }
                let kind = u32::from_le_bytes(p.data[4..8].try_into().unwrap());
                if kind == magic::MOUSE_BUTTON_DOWN {
                    Some((p.data[8], true))
                } else if kind == magic::MOUSE_BUTTON_UP {
                    Some((p.data[8], false))
                } else {
                    None
                }
            })
            .collect()
    }

    fn keyboard_events(q: &mut InputQueue) -> Vec<(u16, bool)> {
        let mut packets = Vec::new();
        q.drain(Instant::now(), false, &mut packets);
        packets
            .iter()
            .filter_map(|p| {
                if p.data.len() < 11 {
                    return None;
                }
                let kind = u32::from_le_bytes(p.data[4..8].try_into().unwrap());
                let vk = u16::from_le_bytes(p.data[9..11].try_into().unwrap()) & 0x00FF;
                if kind == magic::KEY_DOWN {
                    Some((vk, true))
                } else if kind == magic::KEY_UP {
                    Some((vk, false))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Exercise the same hit rectangles, controller and transport as a stream.
    /// Both suspend_for_background and finish drain through reset_shortcuts.
    #[test]
    fn shortcut_panel_fingers_hold_across_drawing_and_release_at_the_transport() {
        use super::super::shortcut_panel::Shortcuts;
        use nightjar_policy::{
            panel_follow::Rect,
            shortcut_panel::{Contact, Layout, Panel, Placement, Target},
            touch_modes::TouchMode,
        };

        let size = [1194., 834.];
        let viewport = Rect {
            x: 0.,
            y: 24.,
            w: 1194.,
            h: 790.,
        };
        let keys = HashSet::new();
        let mouse = HashSet::new();
        let touch = |panel: &mut Shortcuts, target: Target, id, phase, now| {
            panel.grid.refresh(&panel.state);
            let r = panel
                .grid
                .targets
                .iter()
                .find(|(_, t)| *t == target)
                .unwrap()
                .0;
            let position = [r.x + r.w / 2., r.y + r.h / 2.];
            let hit = panel.grid.hit(position);
            assert!(
                panel
                    .state
                    .finger(id, phase, hit, (position, size), 9., now)
            );
        };
        for exit in ["lift", "fold", "switch", "cancel", "suspend and finish"] {
            let mut queue = InputQueue::new(&HostCapabilities::default());
            let mut panel = Shortcuts::new(
                Panel {
                    placement: Placement::Left,
                    layouts: Layout::examples(|s| s),
                    ..Panel::default()
                },
                TouchMode::Direct,
            );
            panel.grid.arrange(&panel.state, size, viewport);
            touch(&mut panel, Target::Button(6), 1, Contact::Down, 10);
            panel.flush(&keys, &mouse, &mut queue);
            assert_eq!(keyboard_events(&mut queue), [(0x20, true)], "{exit}");
            panel.state.pen(Some(true), 25);
            panel.state.tick(12_000, size);
            panel.flush(&keys, &mouse, &mut queue);
            assert!(keyboard_events(&mut queue).is_empty());
            assert!(panel.holds_key(0x20));
            match exit {
                "lift" => touch(&mut panel, Target::Button(6), 1, Contact::Up, 12_020),
                "fold" => touch(&mut panel, Target::Close, 2, Contact::Down, 12_020),
                "switch" => {
                    touch(&mut panel, Target::Layouts, 2, Contact::Down, 12_020);
                    touch(&mut panel, Target::Layout(1), 3, Contact::Down, 12_060);
                    assert_eq!(panel.state.panel.selected, 1);
                    assert_eq!(panel.state.touch, TouchMode::Direct);
                }
                "cancel" => touch(&mut panel, Target::Button(6), 1, Contact::Cancel, 12_020),
                _ => panel.cancel(),
            }
            panel.flush(&keys, &mouse, &mut queue);
            assert_eq!(keyboard_events(&mut queue), [(0x20, false)], "{exit}");
            assert!(!panel.holds_key(0x20));
            panel.cancel();
            panel.state.tick(20_000, size);
            panel.flush(&keys, &mouse, &mut queue);
            assert!(keyboard_events(&mut queue).is_empty(), "{exit}");
        }
    }

    #[test]
    fn shortcut_panel_cancel_releases_a_toggle_and_held_mouse_together() {
        use nightjar_policy::shortcut_panel::{Binding, Button, Panel, Press};
        let mut panel =
            super::super::shortcut_panel::Shortcuts::new(Panel::default(), Default::default());
        let keys = HashSet::new();
        let mouse = HashSet::new();
        let mut queue = InputQueue::new(&HostCapabilities::default());
        let key = Button::new(0, "Line", "SHIFT", Press::Toggle);
        let mut button = Button::new(1, "Drag", "SPACE", Press::Hold);
        button.binding = Binding::Mouse(1);
        panel.state.engine.down(1, &key, 10);
        panel.state.engine.up(1);
        panel.flush(&keys, &mouse, &mut queue);
        assert_eq!(keyboard_events(&mut queue), [(0xa0, true)]);
        panel.state.engine.down(2, &button, 15);
        panel.flush(&keys, &mouse, &mut queue);
        assert_eq!(mouse_button_events(&mut queue), [(1, true)]);
        panel.cancel();
        panel.flush(&keys, &mouse, &mut queue);
        assert!(!panel.holds_button(1) && !panel.holds_key(0xa0));
        let mut packets = Vec::new();
        queue.drain(Instant::now(), false, &mut packets);
        let kinds: Vec<_> = packets
            .iter()
            .map(|packet| u32::from_le_bytes(packet.data[4..8].try_into().unwrap()))
            .collect();
        assert_eq!(kinds, [magic::MOUSE_BUTTON_UP, magic::KEY_UP]);
    }

    #[test]
    fn shortcut_panel_retries_a_release_and_respects_the_physical_keyboard() {
        use nightjar_policy::shortcut_panel::{Button, Panel, Press};
        let mut panel =
            super::super::shortcut_panel::Shortcuts::new(Panel::default(), Default::default());
        let mut queue = InputQueue::new(&HostCapabilities::default());
        let keyboard = HashSet::from([0xa2]);
        let mouse = HashSet::new();
        let key = Button::new(0, "Undo", "CTRL+SHIFT+Z", Press::Hold);
        panel.state.engine.down(1, &key, 1);
        panel.flush(&keyboard, &mouse, &mut queue);
        assert_eq!(keyboard_events(&mut queue), [(0xa0, true), (90, true)]);
        assert!(panel.holds_key(0xa2));
        assert_eq!(panel.modifiers(), modifier::CTRL | modifier::SHIFT);
        let limit = nightjar_core::input::queue::MAX_QUEUED;
        fill_queue_reliable(&mut queue, limit);
        // The transport reserves extra slots specifically for releases.
        assert!((0..limit).any(|_| queue.send_keyboard(0x8041, false, 0, 0).is_err()));
        panel.state.cancel();
        panel.flush(&keyboard, &mouse, &mut queue);
        assert!(panel.state.engine.has_pending());
        keyboard_events(&mut queue);
        panel.flush(&keyboard, &mouse, &mut queue);
        assert_eq!(keyboard_events(&mut queue), [(90, false), (0xa0, false)]);
        assert!(!panel.state.engine.has_pending());
    }

    #[test]
    fn agent_mouse_down_does_not_record_button_when_queue_full() {
        let mut queue = InputQueue::new(&HostCapabilities::default());
        fill_queue_reliable(&mut queue, nightjar_core::input::queue::MAX_QUEUED);
        let mut mouse_down = HashSet::new();
        let err = execute_agent_mouse_down(&mut queue, &mut mouse_down, 1, None, 1920, 1080);
        assert!(err.is_err());
        assert!(
            mouse_down.is_empty(),
            "mouse_down must stay empty when down send fails"
        );
    }

    #[test]
    fn agent_mouse_up_retains_button_when_release_fails() {
        let mut queue = InputQueue::new(&HostCapabilities::default());
        queue.stop();
        let mut mouse_down = HashSet::from([1u8]);
        let err = execute_agent_mouse_up(&mut queue, &mut mouse_down, 1, None, 1920, 1080);
        assert!(err.is_err());
        assert!(
            mouse_down.contains(&1),
            "mouse_down must keep button until release succeeds"
        );
    }

    #[test]
    fn agent_drag_releases_button_when_move_fails_after_down() {
        let mut queue = InputQueue::new(&HostCapabilities::default());
        // `InputQueue::send_mouse_position` coalesces back-to-back moves into the same
        // `absolute_dirty` slot, so simulate the second move failing (e.g. post-drain QueueFull)
        // while verifying `button_up` still runs via the release reserve.
        fill_queue_reliable(&mut queue, nightjar_core::input::queue::MAX_QUEUED - 2);
        let mut mouse_down = HashSet::new();
        let mut move_calls = 0usize;
        let err = execute_agent_drag_with(
            &mut queue,
            &mut mouse_down,
            1,
            (10, 10),
            (200, 200),
            (1920, 1080),
            |q, x, y, w, h| {
                move_calls += 1;
                if move_calls == 2 {
                    Err(nightjar_core::input::InputError::QueueFull)
                } else {
                    q.send_mouse_position(x, y, w, h)
                }
            },
        );
        assert!(err.is_err(), "move_to failure must propagate error");
        assert!(
            mouse_down.is_empty(),
            "button must be released and cleared after partial drag failure"
        );
        assert_eq!(
            mouse_button_events(&mut queue),
            vec![(1, true), (1, false)],
            "drag cleanup must pair every button press with a release"
        );
    }

    #[test]
    fn agent_drag_does_not_press_or_record_when_down_fails() {
        let mut queue = InputQueue::new(&HostCapabilities::default());
        // Only 1 slot: move(from) succeeds, button_down hits QueueFull.
        fill_queue_reliable(&mut queue, nightjar_core::input::queue::MAX_QUEUED - 1);
        let mut mouse_down = HashSet::new();
        let err = execute_agent_drag(
            &mut queue,
            &mut mouse_down,
            1,
            (10, 10),
            (200, 200),
            1920,
            1080,
        );
        assert!(err.is_err());
        assert!(mouse_down.is_empty());
        assert!(mouse_button_events(&mut queue).is_empty());
    }

    #[test]
    fn agent_hotkey_releases_pressed_modifiers_when_later_key_fails() {
        let mut queue = InputQueue::new(&HostCapabilities::default());
        // Leave exactly 1 slot: Ctrl down succeeds, 'C' down fails, Ctrl up uses release reserve.
        fill_queue_reliable(&mut queue, nightjar_core::input::queue::MAX_QUEUED - 1);
        let mut keys_down = HashSet::new();
        let chord = [(0xA2u16, modifier::CTRL, 0), (0x43u16, 0, 0)];
        let err = execute_agent_hotkey(&mut queue, &mut keys_down, &chord);
        assert!(err.is_err(), "partial hotkey press must return error");
        assert!(
            keys_down.is_empty(),
            "pressed modifier must be released and cleared on partial failure"
        );
        let events = keyboard_events(&mut queue);
        assert!(events.contains(&(0xA2, true)));
        assert!(events.contains(&(0xA2, false)));
    }

    #[test]
    fn agent_hotkey_does_not_record_keys_when_stopped() {
        let mut queue = InputQueue::new(&HostCapabilities::default());
        queue.stop();
        let mut keys_down = HashSet::new();
        let err = execute_agent_hotkey(&mut queue, &mut keys_down, &[(0xA2u16, modifier::CTRL, 0)]);
        assert!(err.is_err());
        assert!(keys_down.is_empty());
    }

    #[test]
    fn resolve_agent_hotkey_rejects_default_and_configured_panic_hotkeys() {
        assert!(
            resolve_agent_hotkey_keys(
                &["Ctrl".to_owned(), "Alt".to_owned(), "Esc".to_owned()],
                true,
                Some("Ctrl+Shift+F12"),
            )
            .is_err()
        );
        assert!(
            resolve_agent_hotkey_keys(
                &["Shift".to_owned(), "Ctrl".to_owned(), "F12".to_owned()],
                true,
                Some("Ctrl+Shift+F12"),
            )
            .is_err()
        );
        assert!(
            resolve_agent_hotkey_keys(
                &["Ctrl".to_owned(), "C".to_owned()],
                true,
                Some("Ctrl+Shift+F12"),
            )
            .is_ok()
        );
    }
}
