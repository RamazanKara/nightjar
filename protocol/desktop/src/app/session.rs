//! A running stream: its start once connected, the second screen, its frames and events, and its end.

use super::*;
use nightjar_policy::launch::Leaving;

mod loop_times;
pub(crate) use loop_times::LoopTimes;
mod runtime;
pub(crate) use runtime::{MenuHold, PendingEnd, StreamDiskIo, StreamEnd, TimerResolution};
use runtime::{REASON_WAIT, StreamAgain, save_stream_settings};

fn numbered_macro(saved: &shortcuts::Shortcuts, digit: usize) -> Option<&shortcuts::Shortcut> {
    saved
        .data
        .iter()
        .filter(|s| !s.steps.is_empty())
        .nth(digit.checked_sub(1)?)
}

#[test]
fn keyboard_macro_numbers_skip_classic_chords_and_reserve_zero_for_cancel() {
    let saved = shortcuts::Shortcuts::parse(r#"{"data":[{"id":"a","name":"A","keys":["A"]},{"id":"b","name":"B","steps":[{"keys":["B"],"hold_ms":50}]}]}"#).unwrap();
    assert!(numbered_macro(&saved, 0).is_none());
    assert_eq!(numbered_macro(&saved, 1).unwrap().id, "b");
    assert!(numbered_macro(&saved, 2).is_none());
}

// Update the presenter last: it has the final say over the shared swapchain's pacing.
fn display_targets<T>(presenter: Option<T>, other: Option<T>) -> impl Iterator<Item = T> {
    other.into_iter().chain(presenter)
}

#[test]
fn a_display_change_reaches_both_sides_before_a_swap() {
    let (mut first, mut second) = (60, 60);
    for rate in display_targets(Some(&mut first), Some(&mut second)) {
        *rate = 120;
    }
    assert_eq!((second, first), (120, 120));
    assert_eq!(display_targets(Some(1), None).collect::<Vec<_>>(), [1]);
    // Windows may check the file out with its own line ends.
    let source = include_str!("session.rs").replace("\r\n", "\n");
    // With the line's start, or it finds this test.
    let change = &source[source.find("\n    fn stream_display_changed(").unwrap()..];
    let change = &change[..change.find("\n    }\n").unwrap()];
    let sides = change.find("stream.display_changed(").unwrap();
    assert!(sides < change.find("presenter.take_swapchain(").unwrap());
}

impl App {
    fn stream_display_changed(&mut self) {
        for stream in display_targets(
            self.streaming.as_mut().map(|(stream, _)| stream),
            self.split.as_mut().and_then(SplitScreen::other_mut),
        ) {
            stream.display_changed(self.renderer);
        }
        // With VRR on only one side, the other's change may have been the last one the shared
        // swapchain took.
        #[cfg(target_os = "linux")]
        if self
            .split
            .as_ref()
            .is_some_and(|split| split.other().is_some())
            && let Some((presenter, _)) = self.streaming.as_mut()
        {
            presenter.take_swapchain(self.renderer);
        }
    }

    fn connected_pad_style(&self) -> crate::glyphs::Style {
        crate::glyphs::Style::of_brands(self.pads.pads.iter().map(gamepad::Pad::brand))
    }

    /// The connecting screen's line on how to get to the Control Center and out, with the input in
    /// hand: until it was opened once on this device, and not for an input-only or sound session, on
    /// the way back into a stream (`kept`) nor on the second screen. The first game says it too
    /// (`StreamOverlay::menu_hint`). None for a finger: iPhone and iPad show a button over the stream.
    pub(crate) fn connecting_hint(&self, start: &Connecting) -> Option<String> {
        use nightjar_core::http::AppRole;
        let (plan, settings) = (start.plan(), &start.settings);
        let role = plan.app.role(plan.small_stream_input_only);
        if self.launcher.settings.control_center_opened
            || role == AppRole::InputOnly
            || plan.audio_only.is_some()
            || self.kept.menu.is_some()
            || second_screen::this_process()
        {
            return None;
        }
        // The stream drops what a controller does with Controllers off and as a remote monitor.
        let pads = settings.controllers && role != AppRole::RemoteMonitor;
        let source = self.launcher.input_source;
        let style = match source {
            input_source::InputSource::Pad(style) => Some(style),
            _ => handheld::gamescope().then(|| self.connected_pad_style()),
        };
        style
            .filter(|_| pads)
            .and_then(|style| {
                styled_pad_menu_hint(
                    style,
                    settings.gamepad_menu_combo,
                    settings.gamepad_quit_combo,
                )
            })
            .or_else(|| {
                (cfg!(target_os = "tvos") && source == input_source::InputSource::Remote)
                    .then(|| tr(REMOTE_MENU_HINT).to_owned())
            })
            .or_else(|| self.finger_menu_hint(settings))
            .or_else(|| {
                // A finger on iOS reads as no source, which elsewhere is a mouse beside a keyboard.
                let keys = source.names_keys()
                    && (!cfg!(target_os = "ios") || source == input_source::InputSource::Keyboard);
                let chord = keys
                    .then(|| shortcuts::chord_for(Scope::Stream, Action::StreamControls))
                    .flatten()?;
                Some(trf(MENU_HINT, &[&chord.text()]))
            })
    }

    /// How a finger opens the Control Center, when one started the stream on Windows or Linux.
    fn finger_menu_hint(&self, settings: &config::Settings) -> Option<String> {
        (self.launcher.finger && self.launcher.touch_screen)
            .then(|| {
                finger_menu_hint(
                    stream::finger_taps::actions(settings),
                    self.launcher.taps_kept,
                    settings.floating_stream_button,
                )
            })
            .flatten()
            .map(str::to_owned)
    }

    /// Keeps the place the player dragged the on-screen menu button to for every later stream.
    fn keep_menu_button_place(&mut self) {
        if let Some(place) = self.overlay.floating_orb.take_moved()
            && let Err(e) = self.store.save_menu_button_place(&place)
        {
            eprintln!("nightjar: the on-screen menu button's place not saved: {e}");
        }
    }

    pub(crate) fn begin_stream(
        &mut self,
        connecting: Connecting,
        session: nightjar_core::session::Session,
        facts: stream::Facts,
    ) {
        // Split screen: the side playing beside this start steps aside for it.
        self.split_park_for(&connecting.settings);
        let locked = self.lock_watch.stream_begins();
        self.ui_feedback.suspend_for_stream();
        self.work.set_stream_audio_suppressed(true);
        ui::feedback_hook::set_stream_active(&self.gui.ctx, true);
        // Split screen's other side may have had it until now.
        self.keep_menu_button_place();
        let magnifier = std::mem::take(&mut self.overlay.magnifier);
        self.overlay = StreamOverlay::default();
        self.overlay.magnifier = magnifier;
        self.overlay.floating_orb =
            ui::stream_hud::FloatingOrbState::at(self.store.menu_button_place());
        // With the start's notices on, every start says it (`start_toast`).
        self.overlay.menu_hint = (connecting.settings.hide_connection_warnings
            && !self.launcher.settings.menu_hint_shown)
            .then(|| self.connecting_hint(&connecting))
            .flatten();
        // Connection can finish before the next launcher frame. A queued
        // Back press must not escape to the overlay or the returning launcher.
        self.gui.cancel_launcher_nav();
        self.launcher.stream_takes_controllers();
        // SAFETY: SDL_GetSystemRAM has no preconditions and returns MiB.
        if cfg!(any(target_os = "ios", target_os = "tvos"))
            || hosts::trim_stream_art(unsafe { SDL_GetSystemRAM() })
        {
            let wide = self.launcher.kept_start().is_some();
            self.hosts.trim_for_stream(
                &self.gui.ctx,
                connecting.host_id,
                connecting.plan().app.id,
                wide,
            );
            self.overlay.curtain_holds_wide = wide;
            self.gui.release_unused_textures();
        }
        self.stick_nav.clear();
        self.trigger_nav.clear();
        self.nav_repeat.clear();
        // Discard any launcher-side SC26 trackpad deltas and cancel any held launcher click state
        // cleanly before the stream starts (`nightjar#418`).
        let _ = self.pads.take_sc26_pointer_events();
        self.cancel_sc26_stream_pointer_buttons();
        Sc26StreamPointerButtons::default().store(&self.gui);
        // The Control Center's hints start with what started the stream.
        self.overlay.input = self.launcher.input_source;
        self.overlay.finger = self.launcher.finger;
        self.launcher.taps_kept = stream::finger_taps::system_keeps_taps();
        if let Some(auto) = self.autostream.as_mut() {
            auto.streaming_began();
        }
        if let Some(cli) = self.cli.as_mut() {
            cli.streaming_began();
        }
        let settings = connecting.settings.clone();
        self.pads.set_layers(connecting.plan().controller_layers());
        self.pads.configure(&settings);
        self.pads.set_shortcuts(self.launcher.combo_shortcuts());
        let display = display_of(self.window);
        self.overlay.cached_display = Some(display);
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
        // Without V-Sync the GPU renderer tears where it can (`prefers_immediate`); the property
        // holds for the stream, so the VRR pacing's later interval changes follow it too.
        // A VRR stream with `vrr_tear_free = false` ("Fastest") presents `IMMEDIATE` on Wayland
        // unless `NIGHTJAR_WAYLAND_VRR_TEARING=0` overrides it (`wl_scanout::vrr_tearing`).
        #[cfg(target_os = "linux")]
        sdl::stream_begins(
            self.renderer,
            stream::wl_scanout::vrr_tearing(
                settings.vrr_tear_free,
                stream::wl_scanout::env_on(stream::wl_scanout::VRR_TEARING_ENV),
            ),
        );
        // "HDR brightness follows the desktop": an installed description follows it in place.
        #[cfg(target_os = "linux")]
        stream::wl_scanout::set_brightness(stream::wl_scanout::Brightness::of_setting(
            settings.hdr_desktop_brightness,
        ));
        #[cfg(target_os = "ios")]
        // SAFETY: The stream starts on the main thread with its live renderer.
        unsafe {
            stream::present::set_hdr_white_nits(self.renderer, settings.hdr_white_nits);
        }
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
                    let id = SDL_GetDisplayForWindow(self.window);
                    let refresh_hz =
                        fullscreen_refresh_hz(connecting.vrr(), &mode_refresh_rates(id), facts.fps);
                    sdl::enter_exclusive_fullscreen(
                        self.window,
                        facts.width,
                        facts.height,
                        refresh_hz,
                    );
                }
                // Own Space is SDL's fullscreen on the desktop's mode, as Borderless: whether that
                // goes to a Space was decided at start (`sdl::fullscreen_spaces`).
                WindowMode::Borderless | WindowMode::Space => {
                    sdl::set_window_fullscreen(self.window, true);
                }
                // The launcher may be fullscreen from its Window setting: a windowed stream
                // leaves it (not under gamescope, where there is no desktop to be on).
                WindowMode::Windowed if !handheld::fills_screen() => {
                    sdl::set_window_fullscreen(self.window, false);
                }
                WindowMode::Windowed => {}
            }
            sdl::sync_window(self.window);
        }
        // Refresh cached display once on the first stream frame after any fullscreen/window mode switch.
        self.overlay.cached_display = None;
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
        let mut streaming = Streaming::new(connecting, session, facts, display, locked);
        streaming.clear_pending_warps();
        self.overlay.leaving = self.leaving(&streaming);
        self.overlay.forget_pc();
        self.overlay.radial_wheel = nightjar_policy::radial_wheel::RadialWheelState::new();
        self.overlay.screenshot_after_menu = false;
        self.overlay.pending_radial_action = None;
        self.overlay.pending_radial_start_tap = None;
        self.pads.stop_rumble();
        (
            streaming.mobile.pad_layout_landscape,
            streaming.mobile.pad_layout_portrait,
        ) = self.store.osc_layouts();
        #[cfg(target_os = "ios")]
        {
            streaming.mobile.pad_layout_below = self.store.osc_below();
        }
        #[cfg(target_os = "ios")]
        if let Some(host) = self.hosts.get(streaming.plan.host_id) {
            let mobile = &mut streaming.mobile;
            mobile.game_pads = self.store.game_pads(
                &host.record.unique_id,
                streaming.plan.app.id,
                &mut mobile.pad_layout_landscape,
                &mut mobile.pad_layout_portrait,
            );
        }
        self.overlay
            .magnifier
            .begin(streaming.plan.reconnecting, || self.store.magnifier());
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            let ui_win = ios_bridge::uikit_window(self.window);
            #[cfg(target_os = "ios")]
            if let Some(size) = startup::ios_phone_panel(self.window) {
                streaming.set_panel_size(size);
            }
            let with_mic = settings.microphone
                && !streaming.microphone_muted
                && streaming.facts.role != nightjar_core::http::AppRole::RemoteMonitor
                && streaming.session.microphone_available();
            ios_bridge::configure_audio_session(with_mic, settings.mic_allow_bluetooth);
            streaming.mobile.ios_audio_mic_state = Some((with_mic, settings.mic_allow_bluetooth));
            ios_bridge::request_orientation(ui_win, settings.stream_orientation);
            if settings.gamepad_motion_fallback && settings.controller_motion {
                ios_bridge::set_device_motion_enabled(true);
            }
            ios_bridge::install_pencil_interaction(ui_win);
            #[cfg(target_os = "tvos")]
            if !streaming.audio_only()
                && streaming.facts.role != nightjar_core::http::AppRole::InputOnly
            {
                let (w, h, fps_millihz, hdr) = streaming.negotiated_video_mode();
                let chosen = streaming.chosen_video_mode();
                sdl::sync_tv_display_criteria(self.window, w, h, fps_millihz, hdr, chosen);
            }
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
            !streaming.audio_only()
                && settings.controllers
                && settings.controller_audio
                && streaming.facts.role != nightjar_core::http::AppRole::RemoteMonitor,
        );
        if !self.is_renderer_lost() {
            streaming.display_changed(self.renderer);
        }
        // iPhone Duo: learn now, while the stream may start on the inner screen whose fold
        // marks the phone, that a later close is a move to the other screen.
        #[cfg(target_os = "ios")]
        let _ = ios_bridge::is_foldable(ios_bridge::uikit_window(self.window));
        if stream::own_lowering_at_start(
            manual_bitrate,
            settings.lower_bitrate.keeps(),
            settings.lower_bitrate.busy_controller(),
            streaming.quality_mode() != config::QualityMode::Off,
            streaming.facts.link_notice,
        ) {
            streaming.enable_adaptive_bitrate(true);
        }
        if !streaming.audio_only()
            && settings.controllers
            && streaming.facts.role != nightjar_core::http::AppRole::RemoteMonitor
        {
            self.pads.set_limit(streaming.facts.controller_limit);
            self.pads.check_host_controllers();
            self.pads.prepare_sc26_announce();
            streaming.session.input(|q| self.pads.announce_all(q));
        }
        // SAFETY: a live window.
        let focused = unsafe { SDL_GetWindowFlags(self.window) & SDL_WINDOW_INPUT_FOCUS != 0 };
        streaming.set_focused(focused);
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
        let pyrowave = streaming
            .plan
            .pyrowave_notice(streaming.facts.pyrowave_fallback.as_deref());
        let (frame_warp, frame_warp_changed) = match self.hosts.get_mut(streaming.host_id) {
            Some(host) => stream::frame_warp_notice(
                &mut host.record,
                streaming.facts.frame_warp.is_some(),
                streaming.facts.frame_warp_refused,
            ),
            None => (None, false),
        };
        // Color lines once per PC per kind: a reconnect from this PC
        // does not repeat what its first stream already said.
        let (color, color_changed) = match self.hosts.get_mut(streaming.host_id) {
            Some(host) => stream::claimed_color_notice(
                &mut host.record,
                streaming.facts.color_notice.as_deref(),
            ),
            None => (None, false),
        };
        let (hdr_lost, hdr_changed) = match self.hosts.get_mut(streaming.host_id) {
            Some(host) => stream::hdr_lost_notice(
                &mut host.record,
                settings.hdr,
                streaming.facts.hdr_lost.as_deref(),
                streaming.facts.format,
            ),
            None => (streaming.facts.hdr_lost.clone(), false),
        };
        if frame_warp_changed || color_changed || hdr_changed {
            self.save_hosts();
        }
        let hdr_note = self.hdr_note.take().or(hdr_lost);
        #[cfg(target_os = "linux")]
        let decoder_notes =
            self.linux_stream_start(&settings, pacing == stream::present::PacingMode::Vsync);
        #[cfg(not(target_os = "linux"))]
        let decoder_notes: Vec<String> = Vec::new();
        let full_color_lost = self.packed_note.take().or_else(|| {
            stream::yuv444_lost(streaming.facts.color_notice.as_deref()).map(str::to_owned)
        });
        let full_color_lost = streaming.plan.full_color_lost_notice(full_color_lost);
        let pyrowave_note = self.pyrowave_note.take();
        let steamos_vrr_overlay_note = if streaming.plan.vrr {
            self.steamos_vrr_overlay_note.take()
        } else {
            self.steamos_vrr_overlay_note = None;
            None
        };
        let kms_notes = std::mem::take(&mut self.kms_notes);
        let notices: Vec<&str> = hdr_note
            .as_deref()
            .into_iter()
            .chain(kms_notes.iter().map(String::as_str))
            .chain(full_color_lost.as_deref())
            .chain(pyrowave_note.as_deref())
            .chain(steamos_vrr_overlay_note.as_deref())
            .chain(decoder_notes.iter().map(String::as_str))
            .chain(pyrowave)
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
        let game_profile = profiles.game_choice(streaming.plan.record.app_profile(
            &streaming.app().uuid,
            streaming.app().id,
            &streaming.app().name,
        ));
        let selected = game_profile
            .map(|p| p.id)
            .or_else(|| profiles.selected(network.kind(&profiles.home_wifi)));
        let warning = if network.error.is_some()
            && (profiles.automatic && game_profile.is_none() || profiles.mobile_limit_kbps > 0)
        {
            Some(tr(
                "Network details unavailable; automatic profiles and the mobile data limit could not be applied.",
            ))
        } else if selected.is_some_and(|id| !profiles.entries.iter().any(|p| p.id == id)) {
            Some(tr(
                "This profile is missing, so Nightjar uses your defaults and custom PC and game settings.",
            ))
        } else if profiles.automatic
            && game_profile.is_none()
            && profiles.home.is_some()
            && !profiles.home_wifi.is_empty()
            && network.wifi
            && network.ssid.is_none()
        {
            Some(tr("Wi-Fi name unavailable; using the other Wi-Fi profile."))
        } else {
            None
        };
        // Under gamescope the controller is the input; on an Apple TV the controller's combo is
        // named when a controller was the last thing pressed, and the remote's Play/Pause
        // (`stream::input`) when the remote was.
        let source = self.launcher.input_source;
        let pad = (handheld::gamescope()
            || (cfg!(target_os = "tvos") && matches!(source, input_source::InputSource::Pad(_))))
        .then(|| {
            styled_pad_menu_hint(
                self.connected_pad_style(),
                self.pads.menu_combo(),
                self.pads.quit_combo(),
            )
        })
        .flatten()
        .or_else(|| {
            (cfg!(target_os = "tvos") && source == input_source::InputSource::Remote)
                .then(|| tr(REMOTE_MENU_HINT).to_owned())
        })
        .or_else(|| self.finger_menu_hint(&settings));
        if let Some(toast) = stream_start_toast(
            settings.hide_connection_warnings,
            warning,
            (!notices.is_empty()).then_some(notices.as_str()),
            pad,
            source.names_keys(),
            [hdr_note.as_deref(), full_color_lost.as_deref(), pyrowave],
        ) {
            streaming.show_toast(toast);
        }
        // It is about the player's money: said also where the start's notices are hidden.
        if let Some(metered) = crate::metered_notice::take(
            self.store.dir(),
            &self.launcher.network,
            settings
                .mobile_bitrate_kbps
                .max(self.launcher.profiles.mobile_limit_kbps),
            streaming.facts.bitrate_lowered,
        ) {
            streaming.add_toast(metered);
        }
        if let Some(restored) = streaming
            .plan
            .recovery
            .as_mut()
            .and_then(|budget| budget.take_video_restored())
        {
            streaming.add_toast(tr(
                "Video stopped, so this stream uses a simpler picture. The next one uses your settings again.",
            ));
            if restored {
                streaming.add_toast(tr(
                    "Nightjar undid the last automatic change after video stopped.",
                ));
            }
        }
        // Controllers this PC has no player slot for: said below the start's own notice.
        if !settings.hide_connection_warnings
            && let Some(refused) = self.pads.refused_notice()
        {
            streaming.add_toast(refused);
        }
        // Controllers connected here while a settings layer has Controllers Off: said with the layer,
        // so a PC's or game's own Off is not mistaken for a controller the PC lost.
        if !settings.hide_connection_warnings
            && let Some(off) = streaming.controllers_off_notice(self.pads.connected_count())
        {
            streaming.add_toast(off);
        }
        if let Some(notice) = self.pads.take_sc26_permission_notice() {
            if !settings.hide_connection_warnings {
                streaming.add_toast(notice);
            } else {
                eprintln!("nightjar: {notice}");
            }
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
            if !settings.hide_connection_warnings {
                streaming.add_toast(tr(
                    "Steam is running on this PC alongside your Steam Controller, which can cause double inputs. Close Steam on this PC or turn off Steam’s Desktop Layout for this controller.",
                ));
            }
        }
        // Leaving for Settings or triggering a host update would close Nightjar instead where the
        // stream's end closes it.
        let closes_app = self.cli.as_ref().is_some_and(|cli| cli.launch.quit_on_exit)
            || self.autostream.is_some();
        streaming.closes_app = closes_app;
        // Surface an available in-app host update silently inside the Control Center only when
        // leaving the stream returns to the launcher (otherwise exiting kills the background
        // update worker); stream-start toast is opt-in only (hidden by default).
        self.overlay.host_update_version = self.host_update_offer(&streaming);
        if let Some(toast) = host_update_start_toast(
            settings.hide_connection_warnings,
            self.overlay.host_update_version.as_deref(),
        ) {
            streaming.add_toast(toast);
        }
        // Straight to the display, the pictures go on a display plane from the first one.
        #[cfg(target_os = "linux")]
        {
            let wishes = stream::kms_scanout::Wishes {
                tearing: pacing != stream::present::PacingMode::Vsync,
                tear_free: settings.vrr_tear_free,
                vrr: settings.vrr,
                fps: streaming.facts.fps.max(1) as u32,
            };
            streaming.kms = stream::kms_scanout::Scanout::open(
                self.window,
                &sdl::renderer_name(self.renderer),
                &settings,
                wishes,
            );
            if streaming.kms.is_some() {
                streaming.send_display_caps(self.renderer);
            }
        }
        self.loop_times = LoopTimes::default();
        let by_hand = input_source::starts_by_hand(
            self.overlay.input,
            self.overlay.finger,
            handheld::gamescope(),
        );
        streaming.note_hand(by_hand, false);
        // A shortcut held behind a launch dialog must not change the return page after play.
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        self.links.discard_if(crate::apple_page_link::is_page_link);
        // Keep a saved look guarded until the stream's controls are prepared.
        self.gui.set_over_video(true);
        self.launcher.finish_plugins();
        if let Some(bridge) = self.mcp_bridge.as_mut() {
            let _ = bridge.set_stream_active(true);
        }
        self.steam_layout.begin_stream();
        self.streaming = Some((streaming, TimerResolution::begin()));
        self.start_second_screen(&settings);
        self.split_began();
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
        if streaming.audio_only() || streaming.facts.role != nightjar_core::http::AppRole::Stream {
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
            let displays = window_place::display_bounds();
            second_screen::pick_display(&displays, main)
                .ok_or_else(|| "no second monitor".to_owned())
                .and_then(|point| {
                    let other = window_place::holding(&displays, point)
                        .filter(|&id| id != main)
                        .ok_or_else(|| "no separate second monitor".to_owned())?;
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
                        .map(|mut companion| {
                            companion.monitors = [main.0, other.0];
                            (companion, pc, game, point)
                        })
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
                    streaming.add_toast(tr("The second screen could not be opened."));
                }
            }
        }
    }

    /// A monitor of one of the two streams is gone: the first stays, the second ends.
    fn second_screen_lost_monitor(&mut self, gone: u32) {
        if let Some(companion) = self.second_screen.take_if(|c| c.monitors.contains(&gone)) {
            eprintln!("nightjar: dual screen: a monitor is gone, the second screen ends");
            companion.end();
            self.second_screen_gone();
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
            streaming.add_toast(tr("The second screen could not be opened."));
        }
    }

    /// The host update the Control Center offers during this stream, if leaving it returns to the
    /// launcher, which installs it.
    pub(crate) fn host_update_offer(&self, streaming: &Streaming) -> Option<String> {
        if streaming.closes_app || second_screen::this_process() {
            return None;
        }
        self.hosts
            .get(streaming.host_id)
            .and_then(|h| h.ui_view().update_offer().map(str::to_owned))
    }

    /// Use the same choice for the Control Center's warning and the actual
    /// disconnect. An explicit CLI choice wins over this game's saved preference.
    pub(crate) fn disconnect_quits(&self, streaming: &Streaming) -> bool {
        if streaming.keep_game_on_leave {
            return false;
        }
        let host = streaming.host_id;
        let app = streaming.app();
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
        nightjar_policy::launch::quits_on_leave(
            chosen && streaming.can_quit_game(),
            ui::policy_role(streaming.facts.role),
            true,
            second_screen::this_process(),
        )
    }

    /// What the Control Center and the wheel call Leave for this stream.
    pub(crate) fn leaving(&self, streaming: &Streaming) -> Leaving {
        Leaving::of(streaming.shows_desktop(), self.disconnect_quits(streaming))
    }

    pub(crate) fn end_stream(&mut self, exit: Exit) {
        // Before the overlay plane's renderer goes with the stream.
        self.gui_back_from_overlay();
        let Some((mut streaming, _timer)) = self.streaming.take() else {
            return;
        };
        if let Some(bridge) = self.mcp_bridge.as_mut() {
            let held = bridge.on_stream_end();
            streaming.release_agent_held(&held);
        }
        self.overlay.clear_editor_keypad();
        // Cancelled, or failed, with the curtain down: the launcher has its own hold on the art.
        self.overlay.drop_curtain_art();
        self.overlay.curtain_kept = None;
        self.overlay.curtain_holds_wide = false;
        // A second Mac process can send a page link during play without an SDL event.
        // Leave the return page alone, just as for links delivered by Launch Services.
        #[cfg(target_os = "macos")]
        self.links.discard_if(crate::apple_page_link::is_page_link);
        // The launcher, and a stream after this one, play with the main mappings again.
        self.pads.set_layers(Default::default());
        // Chosen in the pass that ended the stream, as a step that reconnects is.
        if streaming.keep_menu_changes(&mut self.launcher.settings) {
            let disk_io = &mut self.overlay.disk_io;
            disk_io.schedule_settings(Instant::now(), true, false);
        }
        self.overlay.disk_io.flush_and_join(
            &self.launcher.settings,
            &self.store,
            Some(&streaming),
            &self.waker,
        );
        if let Some(err) = self.overlay.disk_io.take_settings_error() {
            eprintln!("nightjar: saving settings failed: {err}");
            if first_save_failure(&mut self.save_failed_told) {
                self.launcher.notify(
                    tr("Changes could not be saved"),
                    save_failed_text(self.store.dir()),
                );
            }
        }
        self.launcher.lowest_latency_paced |= streaming.paced_by_lowest_latency();
        // Left for the controller editor: Settings opens at its section, and the game keeps running.
        let settings_after = streaming.settings_after.take();
        let install_host_update = std::mem::take(&mut self.overlay.install_host_update);
        self.overlay.host_update_version = None;
        let host = streaming.host_id;
        // The launcher didn't see the window move while the stream had it.
        self.gui.set_refresh(display_of(self.window).refresh_hz);
        self.refresh_hdr_display();
        #[cfg(target_os = "ios")]
        {
            self.launcher.display = startup::device_stream_display_of(
                self.window,
                self.launcher.settings.stream_orientation,
            );
        }
        self.open_play.left_by_player = matches!(exit, Exit::User | Exit::CloseWindow);
        let renderer_lost = self.note_stream_end_device(&exit, &mut streaming);
        // Microphone only has no video; it is going once connected.
        let local_video = matches!(exit, Exit::DecoderFailed(_));
        let reconnect = if streaming.access_ended {
            None
        } else if local_video
            || matches!(exit, Exit::Reconnect)
            || exit.retryable(streaming.video_started() || streaming.audio_only())
        {
            // SAFETY: the window lives as long as the app.
            let away = unsafe {
                SDL_GetWindowFlags(self.window) & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN) != 0
            };
            let plan = streaming.reconnect_plan(!matches!(exit, Exit::Reconnect), away);
            if local_video {
                plan.and_then(|plan| self.recover_video(plan))
            } else {
                plan
            }
        } else {
            None
        };
        // A reconnect keeps the black window on the monitor, so it does not switch to mirroring
        // and back; `App::follow_monitor_want` takes it away when that start ends too.
        if reconnect.is_none() {
            ios_bridge::monitor::hide();
            #[cfg(target_os = "tvos")]
            sdl::clear_tv_display_criteria(self.window, false);
        } else {
            ios_bridge::monitor::note_hdr(None);
        }
        // The stream doctor's report when it found something, unless the stream goes on.
        let health = streaming.health_summary().filter(|_| reconnect.is_none());
        if !local_video {
            self.keep_tip_stream(&mut streaming);
        }
        if std::mem::take(&mut streaming.sound_unsaved) {
            self.save_hosts();
        }
        // Whatever Home said was about the streams before this one.
        self.launcher.tip = None;
        let http_port = streaming.http_port();
        let jumbo_untested = streaming.facts.jumbo_untested;
        let no_picture_yet = streaming.no_picture_yet();
        let host_reason = streaming.host_reason();
        let again = StreamAgain::of(&streaming).filter(|_| reconnect.is_none());
        eprintln!(
            "nightjar: stream ended ({})",
            match &exit {
                Exit::User => "left by the user".to_owned(),
                Exit::CloseWindow => "window closed".to_owned(),
                Exit::Reconnect => "reconnecting".to_owned(),
                Exit::NetworkReturned =>
                    "the network is back where the connection cannot carry on, reconnecting"
                        .to_owned(),
                Exit::RenderDeviceLost(m) | Exit::DecoderFailed(m) => m.clone(),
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
            && self.disconnect_quits(&streaming)
        {
            let app = streaming.app();
            eprintln!(
                "nightjar: quitting {} on the PC, as chosen for leaving its stream",
                app.name
            );
            self.launcher
                .toast(trf("Quitting {} on the PC…", &[&app.name]));
            self.quitting_on_leave = Some((host, app.name.clone()));
            self.hosts.quit_app(host, streaming.quit_target());
        }
        let streaming_app = streaming.app().id;
        if !streaming.closes_app
            && !second_screen::this_process()
            && !streaming.audio_only()
            && streaming.facts.role == nightjar_core::http::AppRole::Stream
            && let Some((ids, finishing)) = streaming.recent_clips()
            && let Some(pc) = self.hosts.get(host)
        {
            self.launcher.remember_clips(
                host,
                &pc.record,
                &streaming.facts.app_name,
                ids,
                (finishing > 0).then(|| (streaming.since_start(), finishing)),
            );
        }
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
        streaming.keep_decoder_for_reconnect(reconnect.is_some() && !renderer_lost && !local_video);
        // Kept for the next stream, which turns the PC's automatic bitrate on only after it is off.
        let stopped_host = streaming.host_id;
        let closes_app = streaming.closes_app;
        self.overlay.floating_orb_finger = None;
        self.keep_menu_button_place();
        if let Some(saved) = self.overlay.magnifier.unsaved()
            && let Err(e) = self.store.save_magnifier(&saved)
        {
            eprintln!("nightjar: the magnifier's place not saved: {e}");
        }
        let mut released_pc_mods = Vec::new();
        self.overlay.pc_keyboard.close(&mut released_pc_mods);
        Self::send_pc_keyboard_events(&mut streaming, &released_pc_mods);
        self.overlay.agent_hud = None;
        self.overlay.measurement_grant = None;
        self.overlay.agent_banner_rect = None;
        let _ = self.overlay.reset_agent_banner_all();
        self.overlay.forget_pc();
        if let Some((which, button, _)) = self.overlay.pending_radial_start_tap.take() {
            let up_ev = Self::synthetic_gamepad_button_event(which, button, false);
            streaming.handle(&up_ev, self.window, self.renderer, &mut self.pads);
        }
        self.overlay.radial_wheel = nightjar_policy::radial_wheel::RadialWheelState::new();
        self.overlay.screenshot_after_menu = false;
        self.overlay.pending_radial_action = None;
        // Drop any queued in-stream SC26 trackpad pointer events so they never leak into the
        // launcher, cancel any held SC26 menu click cleanly, and clear pending warps (`nightjar#418`).
        let _ = self.pads.take_sc26_pointer_events();
        self.cancel_sc26_stream_pointer_buttons();
        streaming.clear_pending_warps();
        let client_commands = streaming.plan.client_commands.clone();
        let access_ended = streaming.access_ended;
        if reconnect.is_some() {
            self.pads.keep_players_for_reconnect();
        }
        let (stop, teardown) = streaming.finish(self.window, &mut self.pads);
        if reconnect.is_none() {
            client_commands.end();
        }
        if self.split.as_ref().is_some_and(|split| split.ends) {
            self.split_over();
        }
        self.ui_feedback.resume_after_stream();
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            let ui_win = ios_bridge::uikit_window(self.window);
            ios_bridge::allow_turning(ui_win, true);
            ios_bridge::request_orientation(
                ui_win,
                nightjar_policy::touch_modes::StreamOrientation::Rotate,
            );
        }
        // A player who just left a stream, maybe with a controller, is still there, unless the
        // screen went off for want of input.
        if !self.stream_screen.ended() {
            self.screen_awake.active(Instant::now());
        }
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
        if reconnect.is_none() && self.running && !access_ended {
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
            // A failure the PC may explain, whether it ended the stream or sent no picture: the
            // message waits for the poll just started, which carries the PC's own words for it
            // where it says them. After a silence the session has asked already.
            let reason_poll = match exit {
                Exit::Terminated(code)
                    if host_reason.is_none()
                        && nightjar_policy::launch::host_may_say_why(
                            code,
                            no_picture_yet == Some(true),
                        ) =>
                {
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
                Exit::User
                | Exit::Reconnect
                | Exit::Ended(None)
                | Exit::Terminated(nightjar_core::session::error::GRACEFUL) => None,
                Exit::Terminated(code) => Some(StreamEnd::Code {
                    code,
                    http_port,
                    no_picture_yet,
                    jumbo_untested,
                }),
                // Not reconnecting after all (minimized since the network came back): the connection is lost.
                Exit::NetworkReturned => Some(StreamEnd::Code {
                    code: nightjar_core::session::error::FAILED,
                    http_port,
                    no_picture_yet,
                    jumbo_untested: false,
                }),
                Exit::RenderDeviceLost(message)
                | Exit::DecoderFailed(message)
                | Exit::Ended(Some(message)) => Some(StreamEnd::Words(message)),
            };
            if self.running && reason_poll.is_none() && ended.is_none() {
                self.refresh_tip();
            }
            match reason_poll {
                _ if access_ended => self.launcher.access_ended(),
                Some(seq) if self.running => {
                    self.pending_end = Some(PendingEnd {
                        host,
                        seq,
                        ended,
                        health,
                        again,
                        until: Instant::now() + REASON_WAIT,
                    });
                }
                _ if self.running => {
                    self.show_stream_end(ended, health, host_reason.as_deref(), again)
                }
                _ => {}
            }
        }
        // Gameplay can consume focus changes without sending them to egui.
        // SAFETY: the launcher owns the same live SDL window on the main thread.
        let (flags, has_keyboard) = unsafe { (SDL_GetWindowFlags(self.window), SDL_HasKeyboard()) };
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        self.launcher.plugin_background(!window_shown(flags));
        self.gui
            .launcher_after_stream(launcher::launcher_focus_after_stream(flags, has_keyboard));
        self.launcher.refocus();
    }

    /// Puts a friend's request to join the game of the side that presents on screen: its Control
    /// Center opens on the Guests page.
    pub(crate) fn show_join_request(&mut self, name: &str) {
        let window = self.window;
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        if !streaming.menu_visible {
            streaming.toggle_menu(window, &mut self.pads);
        }
        if streaming.menu_visible
            && self.overlay.menu.page == stream_menu::Page::Grid
            && self.overlay.session_page.is_none()
            && streaming.shortcut_sheet.is_none()
        {
            // Who waits to join is on the Control Center's Guests page.
            self.overlay.menu.select(
                &self.gui.ctx,
                nightjar_policy::control_center::Module::Guests,
            );
            streaming.needs_redraw = true;
        } else {
            streaming.show_toast(trf("{} wants to join your game", &[&name]));
        }
    }

    pub(crate) fn stream_frame(&mut self) {
        let turn_start = Instant::now();
        // A second screen that fails during the stream says so on it; the launcher's frames
        // only run again once the stream has ended.
        self.second_screen_step();
        self.follow_steam_overlay();
        self.follow_steam_layout();
        // Split screen: the other side runs on, and the keyboard's side presents.
        self.split_step();
        self.usb_stream_step();
        let window = self.window;
        let renderer = self.renderer;
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        let (ios_info, display) = {
            let info = ios_bridge::display_info(ios_bridge::uikit_window(window));
            let changed = info != self.overlay.cached_ios_info;
            self.overlay.cached_ios_info = info;
            if changed || self.overlay.cached_display.is_none() {
                self.overlay.cached_display = Some(startup::display_of_with_info(window, info));
            }
            let display = self.overlay.cached_display.expect("populated above");
            #[cfg(target_os = "tvos")]
            let display = sdl::tv_display(display);
            (info, display)
        };
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        let display = {
            self.overlay.cached_ios_info = None;
            *self
                .overlay
                .cached_display
                .get_or_insert_with(|| startup::display_of_with_info(window, None))
        };
        // The stream menu animates at most once per refresh.
        let menu_frame = Duration::from_secs_f32(1.0 / display.refresh_hz.max(30.0));
        let renderer_lost = self.is_renderer_lost()
            || self
                .streaming
                .as_ref()
                .is_some_and(|(s, _)| s.render_device_lost());
        let wheel_armed = self.radial_wheel_enabled()
            && matches!(
                self.overlay.radial_wheel.phase(),
                nightjar_policy::radial_wheel::Phase::Idle
                    | nightjar_policy::radial_wheel::Phase::HoldPending
            );
        self.pads.set_sc26_radial_button(
            wheel_armed.then(|| self.radial_wheel_button()),
            self.overlay.radial_wheel.owner(),
        );
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        if let Some(info) = ios_info {
            let safe = nightjar_policy::panel_follow::Insets {
                top: info.safe_top.max(0.0),
                bottom: info.safe_bottom.max(0.0),
                left: info.safe_left.max(0.0),
                right: info.safe_right.max(0.0),
            };
            #[cfg(target_os = "ios")]
            if streaming.settings.hdr {
                startup::follow_headroom(window, &info);
            }
            // iPhone Duo half open with the fold lying across the window (a stream in portrait):
            // the picture stands above the fold and the on-screen controls below it. With the
            // fold standing upright (a stream in landscape) the picture keeps the whole screen: a
            // half would show it at about a quarter of its size however little the phone is bent.
            let half_open = ios_bridge::known_foldable()
                .then(|| ios_bridge::fold_division(ios_bridge::uikit_window(window)))
                .flatten();
            if ios_bridge::known_foldable()
                && let Some(free) = streaming.mobile.turn_lock.for_stream(
                    streaming.settings.stream_orientation,
                    half_open.is_some(),
                    turn_start,
                )
            {
                eprintln!(
                    "nightjar: the stream {}",
                    if free {
                        "may turn upright"
                    } else {
                        "stays sideways"
                    }
                );
                ios_bridge::allow_turning(ios_bridge::uikit_window(window), free);
            }
            let fold = half_open.filter(|fold| fold.w > fold.h);
            let (insets, controls) = match fold {
                Some(fold) => {
                    let (mut w, mut h) = (0, 0);
                    // SAFETY: live SDL window on the main thread.
                    unsafe { SDL_GetWindowSize(window, &mut w, &mut h) };
                    let size = (w as f32, h as f32);
                    (
                        nightjar_policy::panel_follow::pane_above_fold(size, safe, fold)
                            .unwrap_or(safe),
                        nightjar_policy::panel_follow::pane_below_fold(size, safe, fold),
                    )
                }
                None => (safe, None),
            };
            let may_be_below = cfg!(target_os = "ios")
                && streaming.settings.osc_below
                && !streaming.settings.osc_only_l3_r3
                && !streaming.mobile.on_monitor
                && self.split.is_none();
            let pad_shown = streaming.onscreen_pad_shown(&self.pads);
            streaming.follow_controls(may_be_below && pad_shown);
            let below = if may_be_below && (pad_shown || self.overlay.osc_editor.active) {
                let (mut w, mut h) = (0, 0);
                // SAFETY: live SDL window on the main thread.
                unsafe { SDL_GetWindowSize(window, &mut w, &mut h) };
                let (vw, vh, _, _) = streaming.negotiated_video_mode();
                // UIKit logical points per inch, independent of Nightjar's interface zoom.
                let mm = if info.is_pad { 132. } else { 160. } / 25.4;
                nightjar_policy::panel_follow::controls_below(
                    (w as f32, h as f32),
                    safe,
                    half_open,
                    (vw as f32, vh as f32),
                    mm,
                )
                .map(|(picture, pad)| {
                    (
                        (picture, mm),
                        nightjar_policy::panel_follow::Insets { top: pad.y, ..safe },
                    )
                })
            } else {
                None
            };
            let above = below.map(|(picture, _)| picture);
            let controls = below.map(|(_, pane)| pane).or(controls);
            let controls = controls.map(|pane| stream::mobile_runtime::SafeInsets {
                top: pane.top,
                bottom: pane.bottom,
                left: pane.left,
                right: pane.right,
            });
            if controls != streaming.mobile.controls_pane || above != streaming.mobile.above_pad {
                // A posture change need not resize the window or deliver finger-up events.
                // Release the old controls and redraw even on a static desktop.
                streaming.forget_fingers(&self.pads);
                streaming.mobile.above_pad = above;
                streaming.mobile.controls_pane = controls;
                streaming.mobile.last_video_rect = None;
                streaming.needs_redraw = true;
            }
            if streaming
                .mobile
                .set_cached_safe_insets(stream::mobile_runtime::SafeInsets {
                    top: insets.top,
                    bottom: insets.bottom,
                    left: insets.left,
                    right: insets.right,
                })
            {
                streaming.needs_redraw = true;
            }
            #[cfg(target_os = "tvos")]
            if !streaming.audio_only()
                && streaming.facts.role != nightjar_core::http::AppRole::InputOnly
            {
                let (w, h, fps_millihz, hdr) = streaming.negotiated_video_mode();
                let chosen = streaming.chosen_video_mode();
                sdl::sync_tv_display_criteria(window, w, h, fps_millihz, hdr, chosen);
                if sdl::take_tv_output_change() {
                    streaming.output_rate_changed(renderer);
                }
            } else {
                // A stream without a picture leaves nothing of the one before it.
                sdl::clear_tv_display_criteria(window, false);
            }
        }
        // SAFETY: the window lives as long as the app.
        let win_flags = if window.is_null() {
            SDL_WindowFlags(0)
        } else {
            unsafe { SDL_GetWindowFlags(window) }
        };
        let focused = launcher::controllers_focused(win_flags);
        let away = win_flags & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN) != 0;
        let local_overlay_open =
            self.overlay.pc_keyboard.visible || self.overlay.radial_wheel.is_overlay_visible();
        let sc26_route_local = launcher::sc26_stream_local_routing_allowed(
            focused,
            away,
            // Split screen: these controllers play on under a menu the other side's drive.
            (streaming.menu_visible && !streaming.split_pads_play())
                || streaming.curtain_down()
                || local_overlay_open,
        );
        streaming.drain_notices(&mut self.pads, away, local_overlay_open);
        // Session locked or unlocked since the last frame: mute and restore once, on
        // the edge — the microphone through `mute_microphone`, playback through the
        // background-mute path (`audio_follows_focus`), each restored as it was.
        if let Some(locked_now) = self.lock_watch.news() {
            // SAFETY: a live window.
            let focused = unsafe { SDL_GetWindowFlags(window) & SDL_WINDOW_INPUT_FOCUS != 0 };
            streaming.follow_session_lock(locked_now, focused, &mut self.pads);
            if let Some((other, pads)) = self.split.as_mut().and_then(|s| s.other_with_pads()) {
                other.follow_session_lock(locked_now, focused, pads);
            }
        }
        let sc26_events = self.pads.take_sc26_events();
        let sc26_pointer = self.pads.take_sc26_pointer_events();
        let sc26_opened_menu =
            !sc26_route_local && streaming.guide_menu_pending() && self.pads.has_sc26();
        if sc26_opened_menu {
            self.overlay.input =
                input_source::InputSource::Pad(nightjar_desktop_ui::glyphs::Style::Xbox);
        }
        if let Some(name) = streaming.open_guide_menu(window, &mut self.pads) {
            self.show_join_request(&name);
        }
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        for event in &sc26_events {
            note_hand(streaming, &self.pads, event);
        }
        // Apply the last change through the release report before committing the sector.
        if self.overlay.radial_wheel.phase() == nightjar_policy::radial_wheel::Phase::WheelOpen
            && let Some(owner) = self.overlay.radial_wheel.owner()
            && let Some((x, y)) = self.pads.take_sc26_wheel_stick(SDL_JoystickID(owner))
            && self.overlay.radial_wheel.update_stick(x, y)
        {
            streaming.needs_redraw = true;
        }
        if !sc26_events.is_empty() {
            if self.overlay.pc_keyboard.visible && !streaming.menu_visible {
                self.dispatch_sc26_pc_keyboard_events(&sc26_events, focused && !away);
            } else {
                self.dispatch_sc26_stream_events(&sc26_events, sc26_route_local, wheel_armed);
            }
        }
        self.handle_sc26_stream_pointer(&sc26_pointer, sc26_route_local, away);
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        streaming.follow_text_field(window);
        // SAFETY: SDL screen-keyboard query on the main thread.
        let has_os_osk = unsafe { SDL_HasScreenKeyboardSupport() };
        let kb_suppressed = streaming.menu_visible
            || streaming.curtain_down()
            || streaming.audio_only()
            || streaming.facts.role == nightjar_core::http::AppRole::RemoteMonitor;
        let kb_field_focused = streaming.text_field_focused();
        let kb_follow_enabled = streaming.settings.keyboard_follows_text_fields;
        let mut kb_released = Vec::new();
        let kb_action = self.overlay.pc_keyboard.sync_text_field(
            kb_field_focused,
            kb_follow_enabled,
            has_os_osk,
            kb_suppressed,
            &mut kb_released,
        );
        match kb_action {
            ui::pc_keyboard::TextFieldAction::AutoOpen => {
                self.open_pc_keyboard(true);
            }
            ui::pc_keyboard::TextFieldAction::AutoClose => {
                Self::send_pc_keyboard_events(streaming, &kb_released);
                self.stick_nav.clear();
                self.nav_repeat.clear();
                let mut held = Sc26StreamPointerButtons::load(&self.gui);
                if cancel_sc26_stream_pointer_buttons_in_gui(
                    &mut self.gui,
                    Scale::of(window),
                    &mut held,
                ) {
                    held.store(&self.gui);
                }
                streaming.set_virtual_keyboard_open(window, false);
                streaming.needs_redraw = true;
            }
            ui::pc_keyboard::TextFieldAction::None => {}
        }
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        streaming.follow_fullscreen(window);
        // Automatic mouse mode: the PC's cursor states the notices brought, with the window.
        streaming.follow_mouse(window);
        // Keep MCP agent banner cursor release aligned if automatic mouse mode switched between
        // absolute and relative modes while an agent approval/active banner is shown.
        streaming.set_agent_banner_capture_release(
            window,
            agent_banner_requires_capture_release(
                self.overlay.agent_hud.as_ref(),
                streaming.is_absolute(),
            ),
            self.overlay.agent_banner_requires_local_pointer(),
        );
        if self.overlay.pc_keyboard.visible && !streaming.menu_visible && streaming.is_captured() {
            streaming.set_capture(window, false);
        }
        streaming.keep_focus_on_duo(window);
        streaming.follow_curtain(window, &mut self.pads);
        #[cfg(windows)]
        streaming.follow_tab_chord(window);
        streaming.pump();
        let device = startup::duo_inner(display);
        streaming.follow_monitor(window, renderer, device);
        streaming.follow_display(streaming.picture_display(device));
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
            self.overlay
                .disk_io
                .request_problem_report(header, &self.waker);
        }
        // Under a Steam overlay they are still read, and dropped: what is pressed in it must not
        // arrive together once it closes.
        let pad_active = handheld::overlay::has_controllers()
            || super::controllers_allowed_for(streaming, self.window);
        self.poll_mcp_bridge_streaming();
        self.follow_dropped();
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        if let Some(toast) = self.overlay.privacy_curtain.poll() {
            streaming.show_toast(toast);
        }
        if let Some(toast) = self.overlay.monitor_switch.poll() {
            streaming.show_toast(toast);
        }
        if let Some(Some(toast)) = self.overlay.frame_generation.poll() {
            streaming.show_toast(toast);
        }
        self.flush_due_radial_start_tap(Instant::now());
        let radial_enabled = self.radial_wheel_enabled();
        let radial_now = self.overlay.radial_now_ms();
        match self.overlay.radial_wheel.poll(radial_enabled, radial_now) {
            nightjar_policy::radial_wheel::PollAction::OpenWheel => {
                self.flush_pending_radial_start_tap();
                self.sync_radial_overlay_isolation();
            }
            nightjar_policy::radial_wheel::PollAction::DisconnectReady(place) => {
                self.leave_by_wheel(place);
            }
            nightjar_policy::radial_wheel::PollAction::None => {
                self.sync_radial_overlay_isolation();
            }
        }
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        streaming.direct_motion.set_radial_button(
            (radial_enabled
                || self.overlay.radial_wheel.phase() != nightjar_policy::radial_wheel::Phase::Idle)
                .then(|| radial_wheel_sdl_button(streaming.settings.gamepad_radial_wheel_button)),
        );
        if pad_active {
            // A controller that only holds a button or stick sends nothing, yet it is in use.
            streaming
                .direct_motion
                .keep_pads_in_use(|| self.pads.held());
        }
        let pause_combos = self.overlay.osc_editor.active
            || self.overlay.pc_keyboard.visible
            || self.overlay.radial_wheel.phase() != nightjar_policy::radial_wheel::Phase::Idle;
        if pause_combos && !self.pads.shortcuts_paused() {
            streaming
                .session
                .input(|q| self.pads.release_active_combos(q));
        }
        self.pads.pause_shortcuts(pause_combos);
        self.stream_screen.step(
            streaming.settings.screen_timeout_minutes,
            Instant::now(),
            || self.pads.in_hand() || self.split.as_ref().is_some_and(|s| s.others_in_hand()),
        );
        let direct_pad_us = streaming.direct_motion.last_pad_activity_us();
        // The launch curtain's ring turns as the menu animates; PC keyboard, radial wheel, and MCP
        // agent banner also drive interactive local UI.
        let radial_visible = self.overlay.radial_wheel.is_overlay_visible();
        // A minimized window drew nothing of the closing menu's fade: it ends here.
        streaming.needs_redraw |= streaming.menu_turn.overdue(Instant::now());
        let menu_visible = streaming.menu_visible
            || streaming.menu_turn.going()
            || streaming.curtain_down()
            || self.overlay.pc_keyboard.visible
            || radial_visible
            || self.overlay.agent_banner_visible();
        let mcp_capture_waiting = should_force_capture_wake(
            self.mcp_bridge.as_mut().is_some_and(|bridge| {
                bridge.prune_expired_captures();
                bridge.has_pending_capture()
            }),
            streaming.kms_overlay_engaged(),
        );
        let tap_wait = next_radial_tap_release_wait(
            self.overlay.pending_radial_start_tap.map(|(_, _, at)| at),
            Instant::now(),
        );
        let wait = if renderer_lost
            || streaming.exit.is_some()
            || mcp_capture_waiting
            || tap_wait == Some(Duration::ZERO)
        {
            stream::Wait::Now
        } else {
            streaming.wait()
        };
        // Split screen: until either side's next picture.
        let wait = match self
            .split
            .as_ref()
            .filter(|s| s.both_play())
            .and_then(SplitScreen::other)
        {
            Some(other) => split_wait(wait, other.wait()),
            None => wait,
        };
        let wait = match wait {
            stream::Wait::For(d) => {
                let mut d = d;
                if let Some(rem) = tap_wait {
                    d = d.min(rem.max(Duration::from_millis(1)));
                }
                let hold = split::menu_pads(self.split.as_ref(), &self.pads).guide_hold();
                if streaming.menu_visible
                    && let Some(rem) = self.overlay.menu_hold.left(hold, Instant::now())
                {
                    d = d.min(rem.max(Duration::from_millis(1)));
                }
                match self.overlay.radial_wheel.phase() {
                    nightjar_policy::radial_wheel::Phase::HoldPending => {
                        let rem = self.overlay.radial_wheel.hold_remaining_ms(radial_now);
                        d = d.min(Duration::from_millis(rem.max(1)));
                    }
                    nightjar_policy::radial_wheel::Phase::DisconnectCountdown => {
                        let rem = self
                            .overlay
                            .radial_wheel
                            .disconnect_remaining_ms(radial_now);
                        d = d.min(Duration::from_millis(rem.clamp(1, 16)));
                    }
                    _ => {}
                }
                if self.pads.has_sc26() && (pad_active || menu_visible) {
                    d = d.min(Duration::from_millis(16));
                }
                if self.overlay.disk_io.has_pending_saves()
                    && let Some(flush_in) = self
                        .overlay
                        .disk_io
                        .next_flush_in(Instant::now(), self.gui.ctx.dragged_id().is_some())
                {
                    d = d.min(flush_in);
                }
                stream::Wait::For(d)
            }
            other => other,
        };
        let request = match wait {
            stream::Wait::Now => Duration::ZERO,
            stream::Wait::For(d) => d,
        };
        let before_events = Instant::now();
        let other = self
            .split
            .as_ref()
            .and_then(SplitScreen::other_with_sdl_pads);
        let (poll_pads, direct_pad_us) = PadPoll::for_sides(
            (pad_active, direct_pad_us),
            other.map(|s| {
                (
                    super::controllers_allowed_for(s, self.window),
                    s.direct_motion.last_pad_activity_us(),
                )
            }),
        );
        self.wait_stream_events(wait, menu_frame, menu_visible, poll_pads, direct_pad_us);
        let after_events = Instant::now();
        self.flush_due_radial_start_tap(after_events);
        self.sync_radial_overlay_isolation();
        #[cfg(target_os = "tvos")]
        if let Some((streaming, _)) = self.streaming.as_mut() {
            streaming.service_remote_pointer(self.window, self.renderer, crate::ios_main::wake);
            streaming.service_remote_keys(self.window, &mut self.pads);
        }
        // Service due 250 Hz controller-mouse ticks immediately after event waiting, before any
        // presentation or render pass can delay packet transmission.
        if !self.overlay.pc_keyboard.visible
            && let Some((streaming, _)) = self.streaming.as_mut()
        {
            streaming.tick_controller_mouse(&mut self.pads);
            streaming.follow_stick(self.window);
        }
        // Closed some other way (by touch), the menu does not see the button let go.
        if self.streaming.as_ref().is_none_or(|(s, _)| !s.menu_visible) {
            self.overlay.menu_hold = MenuHold::default();
        }
        // A held D-pad or stick steps the stream menu or PC keyboard again, as in the launcher.
        if self.streaming.as_ref().is_some_and(|(s, _)| s.menu_visible) {
            self.close_menu_by_hold(after_events);
            if self.repeat_navigation()
                && let Some((s, _)) = self.streaming.as_mut()
            {
                s.needs_redraw = true;
            }
        } else if self.overlay.pc_keyboard.visible {
            if self.repeat_pc_keyboard_navigation()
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
                .is_some_and(|(s, _)| s.render_device_lost());
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        if streaming.menu_visible {
            streaming.floating_button_turned = false;
        }
        if renderer_lost && streaming.exit.is_none() {
            streaming.note_render_device_lost(crate::render_device::lost_reason().into());
        }
        // Never touch the renderer once the device was lost or the stream already decided to exit.
        if let Some(exit) = streaming.exit.take() {
            return self.finish_stream_exit(exit);
        }
        // Without a new picture (a still desktop, a paused game) the menu, PC keyboard, radial wheel,
        // or agent banner draws when egui asks (and the disconnect countdown repaints smoothly).
        if self.overlay.radial_wheel.is_disconnect_countdown_active()
            || ((streaming.menu_visible
                || streaming.menu_turn.going()
                || streaming.curtain_down()
                || self.overlay.pc_keyboard.visible
                || self.overlay.radial_wheel.is_overlay_visible()
                || self.overlay.agent_banner_visible())
                && self
                    .gui
                    .repaint_in(menu_frame)
                    .is_some_and(|wait| wait.is_zero()))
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
                    if let Some((streaming, _)) = self.streaming.as_mut() {
                        streaming.toggle_menu(window, &mut self.pads);
                        streaming.needs_redraw = true;
                    }
                }
                // Windows has no keyboard an app can open: the PC keyboard types there.
                // SAFETY: a query without arguments, on the main thread.
                FingerTapAction::Keyboard
                    if stream::finger_taps::OFFERED
                        && !unsafe { SDL_HasScreenKeyboardSupport() } =>
                {
                    self.toggle_pc_keyboard();
                }
                FingerTapAction::Keyboard => {
                    if let Some((streaming, _)) = self.streaming.as_mut() {
                        streaming.toggle_screen_keyboard(window);
                    }
                }
                FingerTapAction::PcKeyboard => {
                    self.toggle_pc_keyboard();
                }
                FingerTapAction::OnScreenControls => {
                    if let Some((streaming, _)) = self.streaming.as_mut() {
                        streaming.toggle_onscreen_controls(&self.pads);
                    }
                }
                FingerTapAction::FloatingButton => self.turn_floating_button(),
                FingerTapAction::RightClick => {
                    if let Some((streaming, _)) = self.streaming.as_mut() {
                        streaming.right_click(window, self.renderer);
                    }
                }
                FingerTapAction::Escape => {
                    if let Some((streaming, _)) = self.streaming.as_mut() {
                        streaming.session.input(|q| {
                            let _ = q.send_keyboard(0x8000 | 0x1B, true, 0, 0);
                            let _ = q.send_keyboard(0x8000 | 0x1B, false, 0, 0);
                        });
                    }
                }
            }
        }
        let deck_motion_off = self.claim_deck_motion_notice();
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        if let Some(host) = self.hosts.get_mut(streaming.host_id) {
            streaming.keep_sound_memory(&mut host.record);
        }
        streaming.pump();
        if let Some(host) = self.hosts.get(streaming.host_id) {
            if streaming.menu_visible || self.overlay.session_page_requested {
                self.overlay.session_snapshot.update(host);
            }
            let down = streaming.curtain_down();
            self.overlay.curtain_art = down
                .then(|| host.art.get(&streaming.app().id).cloned())
                .flatten();
            if !down {
                self.overlay.curtain_kept = None;
            } else if self.overlay.curtain_kept.is_none() {
                self.overlay.curtain_kept = self.launcher.kept_start();
            }
            self.overlay.curtain_wide = self
                .overlay
                .curtain_kept
                .as_ref()
                .and_then(|_| host.hero_art.get(&streaming.app().id).cloned());
        } else {
            self.overlay.session_snapshot = Default::default();
        }
        if self.overlay.curtain_holds_wide && !streaming.curtain_down() {
            self.overlay.curtain_holds_wide = false;
            self.hosts
                .release_wide(&self.gui.ctx, streaming.host_id, streaming.app().id);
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
                &self.overlay.session_snapshot,
            ));
        }
        self.overlay.sync_to_stream(streaming);
        if streaming.update_overlay() {
            self.overlay.overlay_revision = self.overlay.overlay_revision.wrapping_add(1);
            if streaming.overlay_visible {
                streaming.note_overlay_updated();
            }
        }
        if let Some(kbps) = streaming.take_start_bitrate() {
            let profile = streaming.plan.profile_id.and_then(|id| {
                self.launcher
                    .profiles
                    .entries
                    .iter_mut()
                    .find(|p| p.id == id)
            });
            let app = streaming.app();
            let saved = match config::keep_start_bitrate(
                kbps,
                (&app.uuid, app.id),
                self.hosts
                    .get_mut(streaming.host_id)
                    .map(|host| &mut host.record),
                profile,
                &mut self.launcher.settings,
            ) {
                config::StartBitrateLayer::Game | config::StartBitrateLayer::Pc => {
                    save_hosts(&self.store, &self.hosts)
                }
                config::StartBitrateLayer::Profile => {
                    self.store.save_profiles(&self.launcher.profiles)
                }
                config::StartBitrateLayer::Main => {
                    self.overlay
                        .disk_io
                        .schedule_settings(Instant::now(), true, false);
                    Ok(())
                }
            };
            if let Err(e) = saved {
                eprintln!("nightjar: keeping the bitrate failed: {e}");
                if first_save_failure(&mut self.save_failed_told) {
                    streaming.show_toast(save_failed_text(self.store.dir()));
                }
            }
        }
        save_stream_settings(
            &mut self.launcher.settings,
            &self.store,
            &mut self.overlay,
            streaming,
            self.split.is_some(),
            || self.gui.ctx.dragged_id().is_some(),
            &self.waker,
        );
        if let Some(err) = self.overlay.disk_io.take_settings_error() {
            eprintln!("nightjar: saving settings failed: {err}");
            if first_save_failure(&mut self.save_failed_told) {
                streaming.show_toast(save_failed_text(self.store.dir()));
            }
        }
        if let Some(result) = self.overlay.disk_io.take_problem_report_result() {
            match result {
                Ok(()) => streaming.show_toast(tr("Problem report saved.")),
                Err(e) => streaming.show_toast(format!("{}: {e}", tr("Could not save the report"))),
            }
        }
        // macOS asks for the password for a USB device or to remove Nightjar's USB helper, and
        // its prompt may not say why: the stream does, again and again for as long as the
        // prompt is up.
        if let Some(why) = streaming
            .usb
            .as_mut()
            .and_then(crate::usb::Panel::take_notice)
        {
            streaming.add_toast(why);
        }
        // Background screenshot encodes finishing: surface them here instead of blocking the
        // present thread on the PNG compression.
        for result in sdl::take_screenshot_results() {
            match result {
                Ok(path) => streaming.show_toast(trf(
                    "Saved to {}",
                    &[&nightjar_desktop_config::shown_path(&path)],
                )),
                Err(error) => {
                    eprintln!("nightjar: screenshot failed: {error}");
                    streaming.show_toast(trf("Screenshot failed: {}", &[&error]));
                }
            }
        }
        if let Some((text, at)) = &streaming.toast {
            // The lost-network notice stays until a network returns.
            if at.elapsed() > strings::notice_shown(text) && !streaming.network_lost {
                streaming.toast = None;
                streaming.needs_redraw = true;
            }
        }
        streaming.follow_software_badge(launcher::picture_seen(win_flags));
        if self.overlay.pc_keyboard.visible || self.overlay.radial_wheel.is_overlay_visible() {
            streaming.pause_deck_imu(&mut self.pads);
        } else {
            streaming.sync_deck_imu(window, &mut self.pads);
        }
        if deck_motion_off {
            streaming.add_toast(tr(
                "The Steam Deck’s motion sensor is off, so the PC gets no motion. In Steam’s controller layout for Nightjar, choose a gyro behavior other than None and assign it to an unused back button.",
            ));
        }
        // A native callback may have queued motion while this pass was preparing the frame.
        #[cfg(target_os = "tvos")]
        streaming.service_remote_pointer(window, renderer, crate::ios_main::wake);
        let gui = &mut self.gui;
        // The input filter sends controller input while the present waits (direct_motion.rs).
        // While the built-in PC keyboard or the radial wheel is active/pending, keep
        // controllers local so nothing leaks to the game.
        let radial_idle =
            self.overlay.radial_wheel.phase() == nightjar_policy::radial_wheel::Phase::Idle;
        let lent_pads =
            (!self.overlay.pc_keyboard.visible && radial_idle && self.pads.connected_count() != 0)
                .then(|| streaming.direct_motion.lend(std::mem::take(&mut self.pads)));
        let local_pads = &mut self.pads;
        let shortcuts = &mut self.launcher.shortcuts;
        self.overlay.ui_zoom = self.launcher.settings.ui_zoom;
        self.overlay.control_center_scale = self.launcher.settings.control_center_scale;
        let mut shortcuts_changed = false;
        let mut screenshot = std::mem::take(&mut self.screenshot_requested);
        let mut agent_capture = self.mcp_bridge.as_mut().is_some_and(|bridge| {
            bridge.prune_expired_captures();
            bridge.has_pending_capture()
        });
        if streaming.kms_overlay_engaged() {
            // Linux KMS direct scanout has no readable composited video back buffer; fail pending
            // captures explicitly and avoid arming readback or capturing an overlay-only plane.
            if agent_capture && let Some(bridge) = self.mcp_bridge.as_mut() {
                bridge.fail_pending_captures(
                    nightjar_core::http::native_api::mcp_ipc::McpErrorCode::Unsupported,
                    KMS_CAPTURE_UNSUPPORTED_MSG,
                );
                agent_capture = false;
            }
            if screenshot {
                streaming.show_toast(tr(strings::en(
                    "Screenshots are unavailable during direct KMS video scanout.",
                )));
                screenshot = false;
            }
            sdl::read_back_frames(renderer, false);
        } else {
            if screenshot || agent_capture {
                // Not with a closed Control Center halfway gone.
                streaming.menu_turn.is_gone();
                streaming.needs_redraw = true;
            }
            sdl::read_back_frames(renderer, screenshot || agent_capture);
        }
        let screenshot_dir = &self.screenshot_dir;
        let waker = &self.waker;
        let main_renderer = self.renderer;
        let gui_overlay = &mut self.gui_overlay;
        let mut released_textures = false;
        let overlay = &mut self.overlay;
        let mcp_bridge_opt = &mut self.mcp_bridge;
        let mut agent_capture_done = false;
        let mut screenshot_done = false;
        // Propagate interactive HUD visibility (virtual keyboard, radial quick wheel, or MCP agent
        // banner) BEFORE presentation so Linux KMS and video-only paths draw and display the
        // overlay plane even when performance stats, Control Center, and toasts are all off.
        streaming.set_interactive_hud_visible(
            overlay.pc_keyboard.visible
                || overlay.radial_wheel.is_overlay_visible()
                || overlay.split_panel_shown()
                || overlay.usb.asks(),
            overlay.agent_banner_visible(),
        );
        overlay.magnifier.follow(streaming, window);
        streaming.capture_wanted = screenshot || agent_capture;
        // Split screen: the other side draws into its half of this frame (`stream::split`).
        let mut split_other = split_views(self.split.as_mut(), streaming, renderer);
        // Its controllers leave from the input filter while this frame waits to present, as the
        // side that presents lends its own (`direct_motion`).
        let split_loan = split_other.as_mut().map(|(other, pads)| {
            let loan = other.direct_motion.lend(std::mem::take(*pads));
            other.split_beside(window, true);
            loan
        });
        let before_present = Instant::now();
        streaming.present(renderer, |s, renderer| {
            // On display planes the other side is on a plane of its own (`split_planes_peer`).
            if let Some((other, _)) = split_other.as_mut()
                && !s.kms_engaged()
            {
                split_draw_other(other, s, renderer);
            }
            // The overlay draws into a display plane's own renderer while the planes show the
            // stream (`kms_scanout`): the gui's textures move to the renderer it draws with.
            released_textures |=
                switch_overlay_target(gui_overlay, main_renderer, renderer, gui, overlay);
            // In a video-only frame on a PQ output the overlay's meshes write PQ themselves.
            gui.set_window_state(s.ui_state(renderer));
            let other = split_other.as_ref().map(|(other, _)| &**other);
            if let Some(ref lent) = lent_pads {
                shortcuts_changed = draw_overlay(
                    gui,
                    window,
                    renderer,
                    s,
                    overlay,
                    &mut lent.pads(),
                    shortcuts,
                    other,
                );
            } else {
                shortcuts_changed = draw_overlay(
                    gui, window, renderer, s, overlay, local_pads, shortcuts, other,
                );
            }
            gui.set_window_state(std::ptr::null_mut());
            // Complete screenshots and MCP frame captures ONLY from a readable composited video
            // renderer (never from a KMS overlay-only software plane).
            let readable_video =
                can_readback_composited_frame(renderer == main_renderer, s.kms_overlay_engaged());
            if readable_video && agent_capture {
                let frame = sdl::capture_frame_rgba(renderer);
                // Immediately disarm readback after a single frame so idle cost stays zero.
                sdl::read_back_frames(renderer, false);
                let geom = s.display_geometry(window);
                if let Some(bridge) = mcp_bridge_opt.as_mut() {
                    bridge.fulfill_captures(frame, geom);
                }
                agent_capture_done = true;
            }
            if readable_video && screenshot {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis());
                let path = screenshot_dir.join(format!("nightjar-stream-{stamp}.png"));
                // Only the pixels are copied here; the PNG encodes on a background thread and
                // wakes the main loop via `waker` when the result lands.
                let wake = waker.clone();
                if let Err(e) = sdl::screenshot_async_with_waker(renderer, path, move || wake()) {
                    eprintln!("nightjar: screenshot failed: {e}");
                    s.show_toast(trf("Screenshot failed: {}", &[&e]));
                }
                screenshot_done = true;
            }
        });
        if screenshot || agent_capture {
            sdl::read_back_frames(main_renderer, false);
            // It was left out of that picture.
            streaming.needs_redraw |= overlay.magnifier.is_shown();
        }
        // The present that carried the other side's picture counts it, or keeps it for the next.
        if let Some((other, pads)) = split_other {
            other.split_beside(window, false);
            if let Some(loan) = split_loan {
                *pads = loan.take_back();
            }
            if let Some(flip) = streaming.split_last_flip() {
                other.split_presented(flip);
            }
        }
        let kms_engaged_now = streaming.kms_overlay_engaged();
        if agent_capture && !agent_capture_done {
            if kms_engaged_now {
                if let Some(bridge) = self.mcp_bridge.as_mut() {
                    bridge.fail_pending_captures(
                        nightjar_core::http::native_api::mcp_ipc::McpErrorCode::Unsupported,
                        KMS_CAPTURE_UNSUPPORTED_MSG,
                    );
                }
            } else if streaming.exit.is_some() || streaming.render_device_lost() {
                if let Some(bridge) = self.mcp_bridge.as_mut() {
                    bridge.fail_pending_captures(
                        nightjar_core::http::native_api::mcp_ipc::McpErrorCode::NoSession,
                        "streaming session ended",
                    );
                }
            } else {
                streaming.needs_redraw = true;
            }
        }
        if screenshot && !screenshot_done {
            if kms_engaged_now {
                streaming.show_toast(tr(strings::en(
                    "Screenshots are unavailable during direct KMS video scanout.",
                )));
            } else if streaming.exit.is_none() && !streaming.render_device_lost() {
                self.screenshot_requested = true;
                streaming.needs_redraw = true;
            }
        }
        if let Some(report) = self.loop_times.observe(
            [
                turn_start,
                before_events,
                after_events,
                before_present,
                Instant::now(),
            ],
            request,
            streaming.replaced_pictures(),
        ) {
            eprintln!("{report}");
        }
        if released_textures {
            reset_launcher_textures(&mut self.hosts, &mut self.launcher, &self.gui.ctx);
        }
        if let Some(lent) = lent_pads {
            self.pads = lent.take_back();
        }
        if self.overlay.pc_keyboard.take_closed_by_user() {
            self.close_pc_keyboard(true);
        }
        if let Some(action) = self.overlay.pending_radial_action.take() {
            self.apply_radial_pointer_action(action);
        }
        if self.overlay.take_turn_off_native()
            && let Some((streaming, _)) = self.streaming.as_mut()
        {
            let saved = match streaming.plan.turn_off_native(
                &mut streaming.settings,
                self.hosts
                    .get_mut(streaming.host_id)
                    .map(|host| &mut host.record),
                &mut self.launcher.profiles,
                &mut self.launcher.settings,
            ) {
                Some(config::DecoderOverrideFile::Hosts) => save_hosts(&self.store, &self.hosts),
                Some(config::DecoderOverrideFile::Profiles) => {
                    self.store.save_profiles(&self.launcher.profiles)
                }
                None => Ok(()),
            };
            self.overlay
                .disk_io
                .schedule_settings(Instant::now(), true, false);
            if let Err(error) = saved {
                eprintln!("nightjar: saving the decoder override failed: {error}");
                streaming.show_toast(save_failed_text(self.store.dir()));
            } else {
                streaming.show_toast(tr(
                    "Native decoders are off. FFmpeg will decode the next stream.",
                ));
            }
        }
        if std::mem::take(&mut self.overlay.screenshot_after_menu) {
            self.screenshot_requested = true;
            if let Some((s, _)) = self.streaming.as_mut() {
                s.needs_redraw = true;
            }
        }
        // A shortcut saved or deleted in the stream menu lands in the same file as the settings' list.
        let saved = if shortcuts_changed {
            self.save_shortcuts()
        } else {
            Ok(())
        };
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        if let Err(e) = saved {
            streaming.show_toast(trf("Could not save shortcuts: {}", &[&e]));
        }
        // Groups of keys shown or hidden in the PC keyboard's header, for the next stream too.
        if let Some(shown) = self.overlay.pc_keyboard.take_shown_change() {
            shown.store(&mut self.launcher.settings);
            shown.store(&mut streaming.settings);
            self.overlay
                .disk_io
                .schedule_settings(Instant::now(), true, false);
        }
        let dirty = std::mem::take(&mut self.overlay.osc_layout_dirty);
        if dirty || self.overlay.disk_io.has_pending_saves() {
            let pointer_dragging = self.gui.ctx.dragged_id().is_some();
            if dirty {
                self.overlay.disk_io.schedule_osc(
                    Instant::now(),
                    !self.overlay.osc_editor.active,
                    pointer_dragging,
                    streaming.mobile.above_pad.is_some(),
                );
            }
            self.overlay.disk_io.flush_ready(
                Instant::now(),
                pointer_dragging,
                streaming.menu_visible,
                self.overlay.osc_editor.active,
                &self.launcher.settings,
                &self.store,
                streaming,
                &self.waker,
            );
        }
        if streaming.exit.is_none() {
            streaming.exit = streaming.first_picture_overdue();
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

    /// Whether to say now that Steam Input switched the Steam Deck's motion sensor off: once for
    /// each PC, the first time a game there asks for motion and gets none (nightjar#351).
    fn claim_deck_motion_notice(&mut self) -> bool {
        let Some((streaming, _)) = self.streaming.as_ref() else {
            return false;
        };
        let first = self.pads.take_deck_motion_off()
            && self.hosts.get_mut(streaming.host_id).is_some_and(|host| {
                host.record
                    .claim_notice(nightjar_policy::hosts::NOTICE_DECK_MOTION_OFF)
            });
        if first {
            self.save_hosts();
        }
        first
    }

    pub(crate) fn poll_mcp_bridge_idle(&mut self) {
        let Some(bridge) = self.mcp_bridge.as_mut() else {
            return;
        };
        // Work and a Moonlight stream are distinct consent targets.
        bridge.set_work_active(self.work.has_active_session());
        let _ = bridge.set_stream_active(false);
        let _ = bridge.sweep_watchdog();
        let commands = bridge.drain_commands();
        for queued in commands {
            if queued.is_expired_or_cancelled() {
                continue;
            }
            match queued.cmd {
                mcp_bridge::BridgeCommand::Assist { call, reply } => {
                    let _ = reply.send(assist::need(
                        call,
                        &self.launcher,
                        &self.hosts.list,
                        None,
                        self.window,
                    ));
                }
                cmd => dispatch_idle_mcp_command(bridge, cmd),
            }
        }
        self.overlay.agent_hud = None;
        self.overlay.measurement_grant = None;
        self.overlay.agent_banner_rect = None;
        let _ = self.overlay.reset_agent_banner_all();
    }

    fn poll_mcp_bridge_streaming(&mut self) {
        if std::mem::take(&mut self.overlay.end_measurements) {
            self.assist_click(&ui::AssistClick::End);
        }
        // Visibility events can raise the PIN screen between step() and the first restored frame.
        self.sync_assist();
        let Some(bridge) = self.mcp_bridge.as_mut() else {
            return;
        };
        let poll_start = Instant::now();
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        // The PC can announce the end of access before transport teardown.
        // Revoke and drain as idle before dispatching any queued stream work.
        if streaming.access_ended {
            let held = bridge.on_stream_end();
            streaming.release_agent_held(&held);
            self.overlay.pending_agent_action = None;
            self.poll_mcp_bridge_idle();
            return;
        }
        // The listener may also have been started during this stream.
        let _ = bridge.set_stream_active(true);
        let window = self.window;

        let panic_kill = streaming.take_panic_kill_triggered();
        let mut pending_action = self.overlay.pending_agent_action.take();
        // Keyboard takeover and the visible overlay belong to this window only.
        // SAFETY: the live streaming window is queried only by the UI thread.
        let supervised = !window.is_null()
            && unsafe {
                let flags = SDL_GetWindowFlags(window);
                flags & SDL_WINDOW_INPUT_FOCUS != 0
                    && flags & (SDL_WINDOW_MINIMIZED | SDL_WINDOW_HIDDEN | SDL_WINDOW_OCCLUDED) == 0
            }
            && !self.launcher.pin.as_ref().is_some_and(pin_ui::PinLock::up)
            && !streaming.curtain_down();
        if !supervised {
            if matches!(
                pending_action,
                Some(ui::stream_hud::AgentBannerAction::Approve)
            ) {
                pending_action = None;
            }
            if let Some(held) = bridge.end_unattended_control() {
                streaming.release_agent_held(&held);
                streaming.needs_redraw = true;
            }
        }
        let human_epoch = streaming.human_input_epoch();
        bridge.skip_settling_motion(human_epoch, streaming.human_press_epoch());
        let outcome = apply_mcp_bridge_controls(bridge, panic_kill, pending_action, human_epoch);
        for held in outcome.releases {
            streaming.release_agent_held(&held);
        }
        if outcome.raise_keys {
            streaming.raise_all_keys();
        }
        if outcome.needs_redraw {
            streaming.needs_redraw = true;
        }
        let swept = bridge.sweep_watchdog();
        if !swept.is_empty() {
            streaming.release_agent_held(&swept);
            streaming.raise_all_keys();
            streaming.needs_redraw = true;
        }

        let commands = bridge.drain_commands();
        let idle_poll = commands.is_empty();
        for queued in commands {
            if queued.is_expired_or_cancelled() {
                continue;
            }
            use mcp_bridge::{BridgeCommand, OutgoingResponse};
            use nightjar_core::http::native_api::mcp_ipc::{
                HeldRelease, McpErrorCode, McpIpcResponse, McpResult, MouseActionKind, MouseButton,
            };
            match queued.cmd {
                BridgeCommand::ReleaseHeld(held) => {
                    streaming.release_agent_held(&held);
                    streaming.raise_all_keys();
                    streaming.needs_redraw = true;
                }
                BridgeCommand::SessionStatus { id, reply } => {
                    let geom = streaming.display_geometry(window);
                    let status = bridge.build_session_status(
                        true,
                        "stream",
                        bridge
                            .control_enabled()
                            .then(|| streaming.facts.app_name.clone()),
                        geom,
                        streaming.mcp_held_counts(),
                    );
                    let _ = reply.send(OutgoingResponse::plain(McpIpcResponse::ok(
                        id,
                        McpResult::SessionStatus(status),
                    )));
                }
                BridgeCommand::CaptureFrame(cap) => {
                    if !cap.is_expired_or_cancelled() {
                        if streaming.kms_overlay_engaged() {
                            let _ = cap.reply.send(OutgoingResponse::plain(McpIpcResponse::err(
                                cap.id,
                                McpErrorCode::Unsupported,
                                KMS_CAPTURE_UNSUPPORTED_MSG,
                            )));
                            drop(cap);
                        } else {
                            bridge.queue_capture(cap);
                            streaming.needs_redraw = true;
                        }
                    } else {
                        drop(cap);
                    }
                }
                BridgeCommand::MouseAction {
                    id,
                    expected_epoch,
                    req,
                    reply,
                } => {
                    let action_kind = req.kind;
                    let btn = req.button.unwrap_or(MouseButton::Left);
                    let resp = match bridge.check_action_epoch(expected_epoch) {
                        Ok(()) => {
                            let geom = streaming.display_geometry(window);
                            match streaming.apply_agent_mouse(&req, &geom) {
                                Ok(()) => McpIpcResponse::ok(id, McpResult::Ack { detail: None }),
                                Err(e) => McpIpcResponse::err(id, McpErrorCode::Invalid, e),
                            }
                        }
                        Err((code, msg)) => McpIpcResponse::err(id, code, msg),
                    };
                    let succeeded = resp.ok;
                    if reply.send(OutgoingResponse::plain(resp)).is_err()
                        && succeeded
                        && action_kind == MouseActionKind::Down
                    {
                        // IPC waiter timed out right as Down dispatched: release immediately.
                        streaming.release_agent_held(&HeldRelease {
                            keys: Vec::new(),
                            buttons: vec![btn],
                        });
                        streaming.raise_all_keys();
                    }
                }
                BridgeCommand::KeyboardType {
                    id,
                    expected_epoch,
                    text,
                    reply,
                } => {
                    let resp = match bridge.check_action_epoch(expected_epoch) {
                        Ok(()) => match streaming.apply_agent_text(&text) {
                            Ok(()) => McpIpcResponse::ok(id, McpResult::Ack { detail: None }),
                            Err(e) => McpIpcResponse::err(id, McpErrorCode::Internal, e),
                        },
                        Err((code, msg)) => McpIpcResponse::err(id, code, msg),
                    };
                    let _ = reply.send(OutgoingResponse::plain(resp));
                }
                BridgeCommand::KeyboardHotkey {
                    id,
                    expected_epoch,
                    keys,
                    reply,
                } => {
                    let panic_hotkey = bridge.panic_hotkey();
                    let resp = match bridge.check_action_epoch(expected_epoch) {
                        Ok(()) => match streaming.apply_agent_hotkey(&keys, Some(&panic_hotkey)) {
                            Ok(()) => McpIpcResponse::ok(id, McpResult::Ack { detail: None }),
                            Err(e) => McpIpcResponse::err(id, McpErrorCode::Invalid, e),
                        },
                        Err((code, msg)) => McpIpcResponse::err(id, code, msg),
                    };
                    let _ = reply.send(OutgoingResponse::plain(resp));
                }
                BridgeCommand::ClipboardGet {
                    id,
                    expected_epoch,
                    reply,
                } => match bridge.check_action_epoch(expected_epoch) {
                    Ok(()) => {
                        streaming.spawn_agent_clipboard_get(move |res| {
                            let resp = match res {
                                Ok(text) => McpIpcResponse::ok(id, McpResult::Clipboard { text }),
                                Err((code, msg)) => McpIpcResponse::err(id, code, msg),
                            };
                            let _ = reply.send(OutgoingResponse::plain(resp));
                        });
                    }
                    Err((code, msg)) => {
                        let _ =
                            reply.send(OutgoingResponse::plain(McpIpcResponse::err(id, code, msg)));
                    }
                },
                BridgeCommand::ClipboardSet {
                    id,
                    expected_epoch,
                    text,
                    reply,
                } => match bridge.check_action_epoch(expected_epoch) {
                    Ok(()) => {
                        let allowed = bridge.action_check(expected_epoch);
                        streaming.spawn_agent_clipboard_set(text, allowed, move |res| {
                            let resp = match res {
                                Ok(()) => McpIpcResponse::ok(id, McpResult::Ack { detail: None }),
                                Err((code, msg)) => McpIpcResponse::err(id, code, msg),
                            };
                            let _ = reply.send(OutgoingResponse::plain(resp));
                        });
                    }
                    Err((code, msg)) => {
                        let _ =
                            reply.send(OutgoingResponse::plain(McpIpcResponse::err(id, code, msg)));
                    }
                },
                BridgeCommand::DevTelemetry { id, reply } => {
                    let snap = streaming.mcp_telemetry(bridge.idle_overhead_us());
                    let _ = reply.send(OutgoingResponse::plain(
                        mcp_bridge::McpBridge::ok_telemetry(id, snap),
                    ));
                }
                BridgeCommand::Assist { call, reply } => {
                    let _ = reply.send(assist::need(
                        call,
                        &self.launcher,
                        &self.hosts.list,
                        Some(&mut *streaming),
                        window,
                    ));
                }
                BridgeCommand::DevWatchdogs { id, reply } => {
                    let report = bridge.build_watchdog_report(streaming.mcp_held_counts());
                    let _ = reply.send(OutgoingResponse::plain(McpIpcResponse::ok(
                        id,
                        McpResult::DevWatchdogs(report),
                    )));
                }
            }
        }

        let (snap, consent) = bridge.stream_hud();
        let grant = self
            .launcher
            .assist
            .access
            .as_ref()
            .and_then(|s| s.grant.as_ref());
        if self.overlay.stream_consent != consent
            || self.overlay.measurement_grant.as_ref() != grant
        {
            self.overlay.stream_consent = consent;
            self.overlay.measurement_grant = grant.cloned();
            self.overlay.measurement_activity = self
                .launcher
                .assist
                .access
                .as_ref()
                .map(|a| a.activity.clone())
                .unwrap_or_default();
            self.overlay.overlay_revision = self.overlay.overlay_revision.wrapping_add(1);
            streaming.needs_redraw = true;
        }
        let prev = self.overlay.agent_hud.as_ref();
        let hud_changed = prev.is_none_or(|p| {
            p.active != snap.active
                || p.paused != snap.paused
                || p.state != snap.state
                || (p.cooldown_remaining_ms / 100) != (snap.cooldown_remaining_ms / 100)
                || p.recent_actions.len() != snap.recent_actions.len()
                || p.recent_actions.last().map(|a| (a.timestamp_ms, a.outcome))
                    != snap
                        .recent_actions
                        .last()
                        .map(|a| (a.timestamp_ms, a.outcome))
        });
        if hud_changed {
            streaming.needs_redraw = true;
        }
        self.overlay.agent_hud = Some(snap);
        streaming.set_agent_banner_capture_release(
            window,
            agent_banner_requires_capture_release(
                self.overlay.agent_hud.as_ref(),
                streaming.is_absolute(),
            ),
            self.overlay.agent_banner_requires_local_pointer(),
        );
        if idle_poll {
            bridge.set_idle_overhead_us(poll_start.elapsed().as_micros().min(u64::MAX as u128) as u64);
        }
    }

    pub(super) fn dispatch_stream_event(&mut self, event: &SDL_Event) {
        // The stream ends on it (`render_device_ended`); the launcher then makes the renderer again.
        // SAFETY: reading the event type.
        let kind = SDL_EventType(unsafe { event.r#type });
        self.note_render_device(kind);
        self.note_display_colors(kind);
        #[cfg(windows)]
        if kind == SDL_EVENT_WINDOW_HDR_STATE_CHANGED {
            self.hdr_switch.screen_changed();
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        if self.take_pairing_url(event) {
            return;
        }
        if self.take_dropped(event) {
            return;
        }
        self.follow_steam_overlay();
        if self.streaming.as_mut().is_some_and(|(streaming, _)| {
            streaming.handle_remote_pointer_event(event, self.window, self.renderer)
        }) {
            return;
        }
        // SAFETY: the keyboard member is active for a key press.
        let key_action = (kind == SDL_EVENT_KEY_DOWN)
            .then(|| unsafe {
                shortcuts_runtime::key_action(Scope::Stream, event.key.scancode, event.key.r#mod)
            })
            .flatten();
        // SAFETY: a key event's members.
        let repeat = kind == SDL_EVENT_KEY_DOWN && unsafe { event.key.repeat };
        // A Mac's way out of full screen or out of the stream must also work over the
        // Control Center, the keyboard or the split selector. Keep the stream's normal
        // release and ordering.
        if cfg!(target_os = "macos")
            && !repeat
            && (key_action == Some(Action::Disconnect)
                || (key_action == Some(Action::Fullscreen)
                    // SAFETY: this is the live stream window, on the main thread.
                    && unsafe { SDL_GetWindowFlags(self.window) & SDL_WINDOW_FULLSCREEN != 0 }))
            && let Some((streaming, _)) = self.streaming.as_mut()
        {
            let mut released = Vec::new();
            self.overlay.pc_keyboard.release_modifiers(&mut released);
            Self::send_pc_keyboard_events(streaming, &released);
            streaming.handle(event, self.window, self.renderer, &mut self.pads);
            streaming.direct_motion.dispatched(event);
            return;
        }
        // Split screen: the selector takes what moves the inputs, and the other side's
        // controllers play there.
        if self.split_selector_event(event)
            || self.split_question_event(event)
            || self.split_panel_event(event)
            || self.split_route_event(event)
        {
            self.split_release(event);
            return;
        }
        self.dispatch_stream_event_inner(event, key_action, repeat);
        // A click or wheel turn has gone out (or the menu took it): later motion may pass it.
        if let Some((s, _)) = self.streaming.as_ref() {
            s.direct_motion.dispatched(event);
        }
    }

    fn dispatch_stream_event_inner(
        &mut self,
        event: &SDL_Event,
        key_action: Option<Action>,
        repeat: bool,
    ) {
        // SAFETY: reading the event type.
        let kind = SDL_EventType(unsafe { event.r#type });
        // SAFETY: a live window, read on the main thread.
        let window = unsafe { SDL_GetWindowID(self.window) };
        track_visibility(&mut self.launcher, event, window);
        if kind == SDL_EVENT_QUIT {
            self.quit_requested = true;
        }
        if kind == SDL_EVENT_GAMEPAD_REMOVED {
            // SAFETY: union member matches `SDL_EVENT_GAMEPAD_REMOVED`.
            let pad_id = unsafe { event.gdevice.which.0 };
            self.stick_nav.remove_pad(pad_id);
            self.trigger_nav.remove_pad(pad_id);
            self.nav_repeat.remove_pad(pad_id);
            self.remove_radial_pad(pad_id);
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
        if kind == SDL_EVENT_KEY_DOWN
            && self.overlay.agent_banner_requires_local_pointer()
            // SAFETY: SDL_EVENT_KEY_DOWN selects the keyboard event.
            && unsafe {event.key.scancode} == SDL_SCANCODE_ESCAPE
        {
            self.overlay.pending_agent_action = Some(ui::stream_hud::AgentBannerAction::Deny);
            return;
        }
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
                | SDL_EVENT_WINDOW_RESTORED
                | SDL_EVENT_WINDOW_SHOWN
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
                .is_some_and(|(s, _)| s.render_device_lost())
        {
            if crate::render_device::is_exit_event(kind)
                && let Some((s, _)) = self.streaming.as_mut()
            {
                s.handle(event, self.window, self.renderer, &mut self.pads);
            }
            return;
        }
        if kind == SDL_EVENT_DISPLAY_REMOVED {
            // SAFETY: a display event's member.
            self.second_screen_lost_monitor(unsafe { event.display.displayID.0 });
        }
        if self.streaming.is_none() {
            return;
        }
        #[cfg(target_os = "macos")]
        if startup::mac_display_reconfigured(kind) {
            startup::invalidate_mac_display_caches();
        }
        // iPhone Duo's own headroom updates leave the display as it was (`startup::follow_headroom`).
        #[cfg(target_os = "ios")]
        // SAFETY: the window member is read for a window event only.
        let headroom_only = kind == SDL_EVENT_WINDOW_HDR_STATE_CHANGED
            && unsafe { event.window.data2 } == startup::HEADROOM_ONLY;
        #[cfg(not(target_os = "ios"))]
        let headroom_only = false;
        if matches!(
            kind,
            SDL_EVENT_WINDOW_RESIZED
                | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED
                | SDL_EVENT_WINDOW_DISPLAY_CHANGED
                | SDL_EVENT_WINDOW_DISPLAY_SCALE_CHANGED
                | SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED
                | SDL_EVENT_DISPLAY_DESKTOP_MODE_CHANGED
                | SDL_EVENT_DISPLAY_CONTENT_SCALE_CHANGED
                | SDL_EVENT_DISPLAY_USABLE_BOUNDS_CHANGED
                | SDL_EVENT_DISPLAY_MOVED
                | SDL_EVENT_DISPLAY_ADDED
                | SDL_EVENT_DISPLAY_REMOVED
                | SDL_EVENT_WINDOW_HDR_STATE_CHANGED
        ) && !headroom_only
        {
            self.overlay.zoom_dirty = true;
            self.overlay.cached_display = None;
        }
        let mac_hotplug = cfg!(target_os = "macos")
            && matches!(
                kind,
                SDL_EVENT_DISPLAY_ADDED
                    | SDL_EVENT_DISPLAY_REMOVED
                    | SDL_EVENT_DISPLAY_MOVED
                    | SDL_EVENT_DISPLAY_USABLE_BOUNDS_CHANGED
            );
        if (matches!(
            kind,
            SDL_EVENT_WINDOW_HDR_STATE_CHANGED
                | SDL_EVENT_WINDOW_DISPLAY_CHANGED
                | SDL_EVENT_DISPLAY_CURRENT_MODE_CHANGED
                | SDL_EVENT_DISPLAY_DESKTOP_MODE_CHANGED
                | SDL_EVENT_DISPLAY_ORIENTATION
        ) || mac_hotplug)
            && !headroom_only
        {
            self.stream_display_changed();
        }
        // iPhone Duo: opening or closing the phone moves the app between its outer and inner
        // screens, which UIKit reports as a resize of the window, not a display change. The
        // stream then follows the new screen as it follows a display change: its size, rate,
        // HDR headroom and display link (`startup::ios_phone_panel`).
        #[cfg(target_os = "ios")]
        if matches!(
            kind,
            SDL_EVENT_WINDOW_RESIZED | SDL_EVENT_WINDOW_PIXEL_SIZE_CHANGED
        ) && let Some(size) = startup::ios_phone_panel(self.window)
            && self
                .streaming
                .as_mut()
                .is_some_and(|(streaming, _)| streaming.panel_resized(size))
        {
            // Settings shows the screen's size once the stream ends.
            self.launcher.display =
                stream_display_of(self.window, self.launcher.settings.stream_orientation);
            self.stream_display_changed();
            if let Some((streaming, _)) = self.streaming.as_mut() {
                // The fingers were on the other screen, and the orb lay in another place: both start over.
                streaming.forget_fingers(&self.pads);
            }
            let mut released = Vec::new();
            self.overlay.pc_keyboard.release_modifiers(&mut released);
            if let Some((streaming, _)) = self.streaming.as_mut() {
                Self::send_pc_keyboard_events(streaming, &released);
            }
            self.gui.clear_touch_state();
            self.overlay.magnifier.let_go();
            self.overlay.floating_orb_finger = None;
            self.overlay.floating_orb.last_rect = None;
            if self.overlay.floating_orb.reset_interaction() {
                self.gui.pointer_gone();
            }
        }
        if (kind != SDL_EVENT_GAMEPAD_BUTTON_DOWN || self.stream_controllers_allowed())
            && let Some((streaming, _)) = self.streaming.as_mut()
        {
            note_hand(streaming, &self.pads, event);
        }
        if let Some(finger) = input_source::finger(event, input_source::is_touch_screen)
            && finger != self.overlay.finger
        {
            self.overlay.finger = finger;
            // The round button may come or go with it.
            if let Some((streaming, _)) = self.streaming.as_mut() {
                streaming.needs_redraw = true;
            }
        }
        if matches!(
            kind,
            SDL_EVENT_WINDOW_FOCUS_LOST
                | SDL_EVENT_WINDOW_MINIMIZED
                | SDL_EVENT_WINDOW_HIDDEN
                | SDL_EVENT_WINDOW_OCCLUDED
        ) {
            self.overlay.pending_agent_action = None;
            if let (Some(bridge), Some((streaming, _))) =
                (&self.mcp_bridge, self.streaming.as_mut())
                && let Some(held) = bridge.end_unattended_control()
            {
                streaming.release_agent_held(&held);
                streaming.needs_redraw = true;
            }
        }
        if kind == SDL_EVENT_WINDOW_FOCUS_LOST {
            self.gui.clear_touch_state();
            self.drop_stream_pad_holds();
        }
        if kind == SDL_EVENT_MOUSE_MOTION {
            // Consume SDL motion echoes generated by our own `SDL_WarpMouseInWindow` calls using the
            // same shared guard as `DirectMotion`'s event filter — catching echoes even
            // when `NIGHTJAR_DIRECT_MOTION=0` disables the filter (`nightjar#418`).
            if self
                .streaming
                .as_ref()
                .is_some_and(|(streaming, _)| streaming.consume_warp_echo(event))
            {
                return;
            }
            if self
                .streaming
                .as_ref()
                .is_some_and(|(streaming, _)| !streaming.is_captured_relative())
            {
                // SAFETY: `kind == SDL_EVENT_MOUSE_MOTION` guarantees `event.motion` is active.
                let m = unsafe { event.motion };
                if !matches!(m.which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID) {
                    self.pads.sync_sc26_menu_cursor(m.x, m.y);
                }
            }
        }
        if kind == SDL_EVENT_KEY_DOWN
            && !repeat
            // SAFETY: `kind == SDL_EVENT_KEY_DOWN` guarantees `event.key` is active.
            && unsafe {
                stream::direct_motion::is_panic_kill_chord(
                    event.key.scancode,
                    event.key.r#mod,
                    true,
                )
            }
        {
            if let Some((streaming, _)) = self.streaming.as_mut() {
                streaming.trigger_panic_kill();
                if let Some(bridge) = self.mcp_bridge.as_ref() {
                    let held = bridge.trigger_panic_kill_switch();
                    streaming.release_agent_held(&held);
                }
            }
            return;
        }
        if self.lens_takes_beside_menu(event, kind) {
            return;
        }
        if self
            .streaming
            .as_ref()
            .is_some_and(|(streaming, _)| streaming.menu_visible)
            && self.dispatch_stream_menu(event, kind, key_action, repeat)
        {
            return;
        }
        if key_action.is_none() && self.usb_question_event(event, kind) {
            return;
        }
        if key_action == Some(Action::PcKeyboard) && !repeat {
            self.toggle_pc_keyboard();
            return;
        }
        if self.overlay.pc_keyboard.visible
            && self.dispatch_pc_keyboard_event(event, kind, key_action, repeat)
        {
            return;
        }
        if self.dispatch_radial_wheel_event(event, kind, repeat) {
            return;
        }
        if self.overlay.osc_editor.active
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
        // Interactive MCP AI agent safety/approval/killed banner: hit-test `agent_banner_rect`
        // across mouse, direct touch, and native stylus/pen events (plus synthetic touch/pen
        // mouse duplicates) BEFORE the floating orb, privacy/launch curtain, or stream forwarding
        // so banner interactions (Approve session, Deny, Pause, Take over, Reset, Actions) NEVER
        // leak to the remote PC or prematurely bump `human_input_epoch`.
        let banner_consumed = if self.overlay.agent_banner_rect.is_some()
            || self.overlay.agent_banner_any_pointer_active()
        {
            let direct_touch = matches!(
                kind,
                SDL_EVENT_FINGER_DOWN
                    | SDL_EVENT_FINGER_MOTION
                    | SDL_EVENT_FINGER_UP
                    | SDL_EVENT_FINGER_CANCELED
            ) && unsafe {
                // SAFETY: union member matches the touch finger event checked above.
                SDL_GetTouchDeviceType(event.tfinger.touchID) == SDL_TOUCH_DEVICE_DIRECT
            };
            route_stream_event_to_agent_banner(
                &mut self.overlay,
                &mut self.gui,
                event,
                Scale::of(self.window),
                streaming.is_captured_relative(),
                direct_touch,
                &mut streaming.needs_redraw,
            )
        } else {
            false
        };
        streaming.set_agent_banner_pointer_active(self.overlay.agent_banner_any_pointer_active());
        if banner_consumed {
            return;
        }
        // Optional draggable floating ruby Control Center orb: when visible and targeted by the
        // mouse or touch (or mid-drag), route events to egui without leaking stray clicks to the PC.
        let orb_visible = self
            .overlay
            .floating_button_visible(streaming, streaming.curtain_down());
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
            let direct_touch =
                unsafe { SDL_GetTouchDeviceType(f.touchID) == SDL_TOUCH_DEVICE_DIRECT };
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
                    SDL_EVENT_FINGER_DOWN => {
                        ui::stream_hud::OrbMouseEvent::ButtonDown { pos, primary: true }
                    }
                    SDL_EVENT_FINGER_MOTION => ui::stream_hud::OrbMouseEvent::Motion {
                        pos,
                        buttons_down: true,
                    },
                    _ => ui::stream_hud::OrbMouseEvent::ButtonUp { pos, primary: true },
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
        // A captured mouse has no place on the screen, so it never meets the button a finger brought;
        // the mouse SDL makes of that finger does.
        let placed = cfg!(target_os = "ios")
            || !streaming.is_captured_relative()
            // SAFETY: each member is read for its own event type.
            || unsafe {
                match kind {
                    SDL_EVENT_MOUSE_MOTION => event.motion.which == SDL_TOUCH_MOUSEID,
                    SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                        event.button.which == SDL_TOUCH_MOUSEID
                    }
                    _ => false,
                }
            };
        if orb_visible
            && placed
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
        if self.overlay.magnifier.takes(
            event,
            kind,
            || Scale::of(self.window),
            streaming.is_captured_relative(),
        ) {
            return;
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
            || (streaming.audio_only()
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
        let stream_event = self.overlay.mask_forwarded_pen_event(event);
        if kind == SDL_EVENT_KEY_DOWN && key_action.is_none() && !repeat {
            // SAFETY: the event is a key press.
            let k = unsafe { event.key };
            if let Some(digit) = shortcuts_runtime::macro_digit(k.scancode, k.r#mod) {
                let shortcut = numbered_macro(&self.launcher.shortcuts, digit);
                if (digit == 0 || shortcut.is_some()) && streaming.queue_macro(shortcut) {
                    return;
                }
            }
        }
        streaming.handle(&stream_event, self.window, self.renderer, &mut self.pads);
        if kind == SDL_EVENT_KEY_UP {
            // SAFETY: the event is a key release. Forward the last modifier up before starting.
            let mods = unsafe { event.key.r#mod };
            streaming.finish_macro_hotkey(mods);
        }
        // What opened the Control Center (or acts on the Launch Curtain) names its hints from its first frame on.
        if (streaming.menu_visible || streaming.curtain_down())
            && let Some(source) = input_source::of(event, |id| self.pads.real_pad_type(id))
            && (pad_allowed || !matches!(source, input_source::InputSource::Pad(_)))
        {
            self.overlay.input = source;
        }
    }

    /// With the Control Center open the lens beside its panel is still the player's to move: the
    /// only way to reach it for a mouse the game holds otherwise. A press there that is not on the
    /// lens closes the Control Center, as ever.
    fn lens_takes_beside_menu(&mut self, event: &SDL_Event, kind: SDL_EventType) -> bool {
        let Some((streaming, _)) = self.streaming.as_ref() else {
            return false;
        };
        if !streaming.menu_visible
            || !self.overlay.magnifier.is_shown()
            || streaming.shortcut_sheet.is_some()
            || ui::numpad::is_open(&self.gui.ctx)
            || egui::Popup::is_any_open(&self.gui.ctx)
        {
            return false;
        }
        let points = self.gui.ctx.pixels_per_point();
        let ctx = &self.gui.ctx;
        let covered =
            |x: f32, y: f32| ui::control_center::covers(ctx, egui::pos2(x / points, y / points));
        self.overlay
            .magnifier
            .takes_beside(event, kind, Scale::of(self.window), covered)
    }

    fn send_pc_keyboard_events(streaming: &mut Streaming, events: &[ui::pc_keyboard::PcKeyEvent]) {
        if events.is_empty() {
            return;
        }
        let keys: Vec<(u16, bool, u8, u8)> = events
            .iter()
            .map(|ev| (ev.vk, ev.down, ev.modifiers, ev.flags))
            .collect();
        streaming.send_pc_keys(&keys);
    }

    fn open_pc_keyboard(&mut self, auto: bool) {
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        if streaming.audio_only()
            || streaming.facts.role == nightjar_core::http::AppRole::RemoteMonitor
        {
            return;
        }
        streaming.release_virtual_pad(&self.pads);
        streaming.mobile.osc_was_active = false;
        streaming.raise_all_keys();
        streaming.session.input(|q| self.pads.release(q));
        streaming.pause_deck_imu(&mut self.pads);
        streaming.set_virtual_keyboard_open(self.window, true);
        let mut released = Vec::new();
        self.overlay.pc_keyboard.set_shown(
            ui::pc_keyboard::KeyGroups::from_settings(&streaming.settings),
            &mut released,
        );
        Self::send_pc_keyboard_events(streaming, &released);
        self.overlay.pc_keyboard.open(auto);
        self.overlay.fingers_beside_keyboard.clear();
        self.stick_nav.clear();
        self.nav_repeat.clear();
        streaming.needs_redraw = true;
    }

    fn close_pc_keyboard(&mut self, manual: bool) {
        let mut released = Vec::new();
        self.overlay.pc_keyboard.close(&mut released);
        self.stick_nav.clear();
        self.nav_repeat.clear();
        self.cancel_sc26_stream_pointer_buttons();
        if let Some((streaming, _)) = self.streaming.as_mut() {
            Self::send_pc_keyboard_events(streaming, &released);
            if manual {
                streaming.dismiss_text_field();
            }
            streaming.set_virtual_keyboard_open(self.window, false);
            streaming.needs_redraw = true;
        }
    }

    /// Hides the floating Control Center button where it shows, and shows it where it is hidden.
    fn turn_floating_button(&mut self) {
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        streaming.floating_button_turned = !streaming.floating_button_turned;
        streaming.needs_redraw = true;
        let on = streaming.floating_button_enabled();
        eprintln!(
            "nightjar: floating button turned {} by finger tap",
            if on { "on" } else { "off" }
        );
    }

    fn toggle_pc_keyboard(&mut self) {
        if self.overlay.pc_keyboard.visible {
            self.close_pc_keyboard(true);
        } else {
            self.open_pc_keyboard(false);
        }
    }

    fn radial_wheel_enabled(&self) -> bool {
        let Some((streaming, _)) = self.streaming.as_ref() else {
            return false;
        };
        streaming.settings.gamepad_radial_wheel
            && !streaming.menu_visible
            && !streaming.curtain_down()
            && !self.overlay.pc_keyboard.visible
            && !streaming.audio_only()
            && streaming.facts.role != nightjar_core::http::AppRole::RemoteMonitor
            && self.stream_local_controllers_allowed()
    }

    fn radial_wheel_button(&self) -> SDL_GamepadButton {
        let choice = self
            .streaming
            .as_ref()
            .map(|(streaming, _)| streaming.settings.gamepad_radial_wheel_button)
            .unwrap_or(self.launcher.settings.gamepad_radial_wheel_button);
        radial_wheel_sdl_button(choice)
    }

    fn remove_radial_pad(&mut self, pad_id: u32) {
        if self
            .overlay
            .pending_radial_start_tap
            .is_some_and(|(w, _, _)| w.0 == pad_id)
        {
            self.flush_pending_radial_start_tap();
        }
        if radial_pad_removed(&mut self.overlay.radial_wheel, pad_id) {
            self.sync_radial_overlay_isolation();
        }
    }

    fn send_radial_tap(&mut self, which: SDL_JoystickID, button: SDL_GamepadButton, down: bool) {
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        let event = Self::synthetic_gamepad_button_event(which, button, down);
        streaming.handle(&event, self.window, self.renderer, &mut self.pads);
    }

    pub(super) fn flush_pending_radial_start_tap(&mut self) {
        if let Some((which, button, _)) = self.overlay.pending_radial_start_tap.take() {
            self.send_radial_tap(which, button, false);
        }
    }

    fn flush_due_radial_start_tap(&mut self, now: Instant) {
        if self
            .overlay
            .pending_radial_start_tap
            .is_some_and(|(_, _, at)| now >= at)
        {
            self.flush_pending_radial_start_tap();
        }
    }

    /// Applies full local-overlay capture/isolation whenever the Radial Wheel or its 2-second
    /// Disconnect countdown enters or leaves visibility: releases held keys/mouse buttons/pads
    /// and pauses Steam Deck IMU + DirectMotion + SC26 HID forwarding on entry, and restores
    /// pre-overlay capture cleanly on exit.
    pub(super) fn sync_radial_overlay_isolation(&mut self) {
        let visible = self.overlay.radial_wheel.is_overlay_visible();
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        if streaming.is_radial_wheel_open() == visible {
            return;
        }
        if visible {
            self.pads.stop_rumble();
            streaming.raise_all_keys();
            if !streaming.audio_only() {
                streaming.session.input(|q| self.pads.release(q));
            }
            streaming.pause_deck_imu(&mut self.pads);
            streaming.set_radial_wheel_open(self.window, true);
        } else {
            self.pads.finish_sc26_wheel();
            streaming.set_radial_wheel_open(self.window, false);
        }
        streaming.needs_redraw = true;
    }

    fn synthetic_gamepad_button_event(
        which: SDL_JoystickID,
        button: SDL_GamepadButton,
        down: bool,
    ) -> SDL_Event {
        SDL_Event {
            gbutton: SDL_GamepadButtonEvent {
                r#type: if down {
                    SDL_EVENT_GAMEPAD_BUTTON_DOWN
                } else {
                    SDL_EVENT_GAMEPAD_BUTTON_UP
                },
                which,
                button: button.0 as u8,
                down,
                ..Default::default()
            },
        }
    }

    fn pad_brand_style(&self, pad_id: SDL_JoystickID) -> nightjar_policy::input_glyphs::Style {
        match self.pads.real_pad_type(pad_id) {
            Some(SDL_GAMEPAD_TYPE_PS3 | SDL_GAMEPAD_TYPE_PS4 | SDL_GAMEPAD_TYPE_PS5) => {
                nightjar_policy::input_glyphs::Style::PlayStation
            }
            Some(
                SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_PRO
                | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_LEFT
                | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_RIGHT
                | SDL_GAMEPAD_TYPE_NINTENDO_SWITCH_JOYCON_PAIR,
            ) => nightjar_policy::input_glyphs::Style::Nintendo,
            _ => nightjar_policy::input_glyphs::Style::Xbox,
        }
    }

    fn dispatch_radial_wheel_event(
        &mut self,
        event: &SDL_Event,
        kind: SDL_EventType,
        repeat: bool,
    ) -> bool {
        use nightjar_policy::radial_wheel::{Phase, StartDownAction, StartUpAction};

        let enabled = self.radial_wheel_enabled();
        let overlay_visible = self.overlay.radial_wheel.is_overlay_visible();
        let phase = self.overlay.radial_wheel.phase();

        // While the wheel or 2-second disconnect countdown is visible, Escape cancels and keyboard /
        // pointer / touch / pen events stay strictly local so nothing leaks to the remote game.
        if overlay_visible {
            if kind == SDL_EVENT_KEY_DOWN && !repeat {
                // SAFETY: `kind == SDL_EVENT_KEY_DOWN` guarantees `event.key` is active.
                if unsafe { event.key.scancode } == SDL_SCANCODE_ESCAPE
                    && self.overlay.radial_wheel.on_cancel_button()
                {
                    self.sync_radial_overlay_isolation();
                    return true;
                }
            }
            if matches!(
                kind,
                SDL_EVENT_KEY_DOWN | SDL_EVENT_KEY_UP | SDL_EVENT_TEXT_INPUT
            ) {
                return true;
            }
            if matches!(
                kind,
                SDL_EVENT_MOUSE_MOTION
                    | SDL_EVENT_MOUSE_BUTTON_DOWN
                    | SDL_EVENT_MOUSE_BUTTON_UP
                    | SDL_EVENT_MOUSE_WHEEL
                    | SDL_EVENT_FINGER_DOWN
                    | SDL_EVENT_FINGER_MOTION
                    | SDL_EVENT_FINGER_UP
                    | SDL_EVENT_FINGER_CANCELED
                    | SDL_EVENT_PEN_DOWN
                    | SDL_EVENT_PEN_UP
                    | SDL_EVENT_PEN_MOTION
                    | SDL_EVENT_PEN_AXIS
                    | SDL_EVENT_PEN_BUTTON_DOWN
                    | SDL_EVENT_PEN_BUTTON_UP
            ) {
                self.gui.handle(event, Scale::of(self.window));
                if let Some((s, _)) = self.streaming.as_mut() {
                    s.needs_redraw = true;
                }
                return true;
            }
        }

        match kind {
            SDL_EVENT_GAMEPAD_BUTTON_DOWN | SDL_EVENT_GAMEPAD_BUTTON_UP => {
                // SAFETY: union member matches `SDL_EVENT_GAMEPAD_BUTTON_*`.
                let gb = unsafe { event.gbutton };
                let button = SDL_GamepadButton(i32::from(gb.button));
                let pad_id = gb.which.0;
                let down = kind == SDL_EVENT_GAMEPAD_BUTTON_DOWN;

                let wheel_button = self.radial_wheel_button();
                if button == wheel_button {
                    let now_ms = self.overlay.radial_now_ms();
                    if down {
                        // Flush any earlier deferred button tap release before a new press.
                        self.flush_pending_radial_start_tap();
                        // If another non-wheel button is already held on this controller (e.g.
                        // Select+Start or Guide chords), pass this button straight through.
                        let other_held = phase == Phase::Idle
                            && self.pads.has_other_button_held(gb.which, wheel_button);
                        let allow_hold = radial_allow_start_hold(enabled, phase, other_held);
                        if phase == Phase::Idle {
                            let slots = &self.launcher.settings.radial_wheel_slots;
                            self.overlay.wheel = nightjar_policy::wheel_slots::Wheel::parse(slots);
                            self.overlay
                                .radial_wheel
                                .set_countdown_places(self.overlay.wheel.countdown_places());
                        }
                        match self
                            .overlay
                            .radial_wheel
                            .on_start_down(allow_hold, pad_id, false, now_ms)
                        {
                            StartDownAction::Pass => return false,
                            StartDownAction::HoldStart => {
                                let style = self.pad_brand_style(gb.which);
                                self.overlay.radial_wheel_pad_style = Some(style);
                                self.overlay.input = input_source::InputSource::Pad(
                                    nightjar_desktop_ui::glyphs::Style(style),
                                );
                                return true;
                            }
                            StartDownAction::CancelCountdown => {
                                self.sync_radial_overlay_isolation();
                                return true;
                            }
                            StartDownAction::Swallow => return true,
                        }
                    } else {
                        match radial_release(
                            &mut self.overlay.radial_wheel,
                            pad_id,
                            enabled,
                            now_ms,
                        ) {
                            StartUpAction::Pass => return false,
                            // The HID report already sent the tap in order, before later
                            // buttons from the same poll. Its controller tick releases it.
                            StartUpAction::Tap if self.pads.is_sc26(gb.which) => return true,
                            StartUpAction::Tap => {
                                // Send synthetic down immediately and defer release by ~55 ms so
                                // games polling at 30-60 Hz reliably observe the short press.
                                self.flush_pending_radial_start_tap();
                                self.send_radial_tap(gb.which, wheel_button, true);
                                self.overlay.pending_radial_start_tap = Some((
                                    gb.which,
                                    wheel_button,
                                    Instant::now() + RADIAL_START_TAP_HOLD,
                                ));
                                return true;
                            }
                            StartUpAction::Commit(place) => {
                                self.run_wheel_place(place);
                                return true;
                            }
                            StartUpAction::StartDisconnectCountdown
                            | StartUpAction::Cancel
                            | StartUpAction::Swallow => {
                                self.sync_radial_overlay_isolation();
                                return true;
                            }
                        }
                    }
                }

                // Another button pressed while the wheel button is in `HoldPending`: cancel the
                // hold and replay its press ahead of this button so chords still trigger at once.
                if down && phase == Phase::HoldPending && self.overlay.radial_wheel.on_chord(pad_id)
                {
                    // HID already forwarded the complete chord in the same report.
                    if self.pads.is_sc26(gb.which) {
                        return false;
                    }
                    let down_ev =
                        Self::synthetic_gamepad_button_event(gb.which, wheel_button, true);
                    if let Some((streaming, _)) = self.streaming.as_mut() {
                        streaming.handle(&down_ev, self.window, self.renderer, &mut self.pads);
                    }
                    return false;
                }

                if phase == Phase::WheelOpen {
                    // Enforce single-owner gate: only the controller that opened the wheel may
                    // steer selection or cancel it; non-owner buttons are swallowed while open.
                    if self.overlay.radial_wheel.is_owner(pad_id) {
                        if let Some((up, d, l, r)) = radial_dpad_flags(button) {
                            if self.overlay.radial_wheel.update_dpad_key(up, d, l, r, down)
                                && let Some((s, _)) = self.streaming.as_mut()
                            {
                                s.needs_redraw = true;
                            }
                            return true;
                        }
                        if down && radial_is_cancel_button(button, self.pads.swap_face_buttons) {
                            if self.overlay.radial_wheel.on_cancel_button() {
                                self.sync_radial_overlay_isolation();
                            }
                            return true;
                        }
                    }
                    return true;
                }

                if phase == Phase::DisconnectCountdown {
                    if down
                        && radial_is_cancel_button(button, self.pads.swap_face_buttons)
                        && self.overlay.radial_wheel.on_cancel_button()
                    {
                        self.sync_radial_overlay_isolation();
                    }
                    return true;
                }
                false
            }
            SDL_EVENT_GAMEPAD_AXIS_MOTION if overlay_visible => {
                if phase == Phase::WheelOpen {
                    // SAFETY: union member matches `SDL_EVENT_GAMEPAD_AXIS_MOTION`.
                    let axis = unsafe { event.gaxis };
                    if self.overlay.radial_wheel.is_owner(axis.which.0) {
                        let (lx, ly, rx, ry) = unsafe {
                            let pad = SDL_GetGamepadFromID(axis.which);
                            if pad.is_null() {
                                (0.0, 0.0, 0.0, 0.0)
                            } else {
                                let norm = |a| {
                                    (f32::from(SDL_GetGamepadAxis(pad, a)) / 32767.0)
                                        .clamp(-1.0, 1.0)
                                };
                                (
                                    norm(SDL_GAMEPAD_AXIS_LEFTX),
                                    norm(SDL_GAMEPAD_AXIS_LEFTY),
                                    norm(SDL_GAMEPAD_AXIS_RIGHTX),
                                    norm(SDL_GAMEPAD_AXIS_RIGHTY),
                                )
                            }
                        };
                        let (sx, sy) = if lx.hypot(ly) >= rx.hypot(ry) {
                            (lx, ly)
                        } else {
                            (rx, ry)
                        };
                        if self.overlay.radial_wheel.update_stick(sx, sy)
                            && let Some((s, _)) = self.streaming.as_mut()
                        {
                            s.needs_redraw = true;
                        }
                    }
                }
                true
            }
            SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN
            | SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION
            | SDL_EVENT_GAMEPAD_TOUCHPAD_UP
            | SDL_EVENT_GAMEPAD_SENSOR_UPDATE
                if overlay_visible =>
            {
                true
            }
            _ => false,
        }
    }

    fn apply_radial_pointer_action(&mut self, action: ui::radial_wheel::Action) {
        use nightjar_policy::radial_wheel::StartUpAction;
        match action {
            ui::radial_wheel::Action::None => {}
            ui::radial_wheel::Action::Hover(sector) => {
                if self.overlay.radial_wheel.set_selected_place(sector)
                    && let Some((s, _)) = self.streaming.as_mut()
                {
                    s.needs_redraw = true;
                }
            }
            ui::radial_wheel::Action::Select(sector) => {
                let now_ms = self.overlay.radial_now_ms();
                match self
                    .overlay
                    .radial_wheel
                    .select_place_directly(sector, now_ms)
                {
                    StartUpAction::Commit(picked) => self.run_wheel_place(picked),
                    StartUpAction::StartDisconnectCountdown
                    | StartUpAction::Cancel
                    | StartUpAction::Swallow => {
                        self.sync_radial_overlay_isolation();
                    }
                    StartUpAction::Pass | StartUpAction::Tap => {}
                }
            }
            ui::radial_wheel::Action::Cancel => {
                if self.overlay.radial_wheel.on_cancel_button() {
                    self.sync_radial_overlay_isolation();
                }
            }
        }
    }

    /// Runs what sits in `place` of the wheel, which has just closed.
    fn run_wheel_place(&mut self, place: nightjar_policy::radial_wheel::Place) {
        use nightjar_policy::wheel_slots::Seat;
        let platform = self
            .streaming
            .as_ref()
            .map_or(Default::default(), |(s, _)| s.facts.host_platform);
        let saved = &self.launcher.shortcuts.data;
        let shortcut = match self.overlay.wheel.seat(place, saved, platform) {
            Seat::Action(sector) => {
                self.execute_radial_sector(sector);
                self.sync_radial_overlay_isolation();
                return;
            }
            Seat::Tile(id) => {
                self.sync_radial_overlay_isolation();
                self.run_wheel_tile(id);
                return;
            }
            Seat::BuiltIn {
                id,
                keys: Some(keys),
            } => shortcuts::Shortcut {
                steps: vec![],
                id: id.to_owned(),
                name: String::new(),
                keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            },
            Seat::Shortcut(shortcut) => shortcut.clone(),
            Seat::BuiltIn { keys: None, .. } | Seat::Empty => {
                self.sync_radial_overlay_isolation();
                return;
            }
        };
        // The keys go to the game again first: a shortcut is sent only while they do.
        self.sync_radial_overlay_isolation();
        if let Some((streaming, _)) = self.streaming.as_mut() {
            streaming.send_shortcut(&shortcut);
        }
    }

    /// Runs a Control Center tile from the wheel, if the stream has it now: what needs the menu
    /// opens it at the tile's page, the rest happens at once.
    fn run_wheel_tile(&mut self, id: &str) {
        let Some((s, _)) = self.streaming.as_mut() else {
            return;
        };
        let offers = control_center::wheel_offers(s, &self.overlay, &self.pads);
        let Some(id) = control_center::wheel_tile(&offers, id) else {
            return;
        };
        if control_center::run_action(
            s,
            &mut self.pads,
            self.window,
            &mut self.overlay.screenshot_after_menu,
            id,
        ) {
            return;
        }
        if let Some(page) = control_center::wheel_page(id) {
            s.toggle_menu(self.window, &mut self.pads);
            self.overlay.menu.page = page;
            s.needs_redraw = true;
            return;
        }
        match id {
            "bitrate" => {
                s.toggle_menu(self.window, &mut self.pads);
                self.overlay.menu.tune(&self.gui.ctx);
            }
            "native_page" => {
                s.toggle_menu(self.window, &mut self.pads);
                self.overlay.session_page_requested = true;
            }
            "keyboard" => s.open_screen_keyboard(self.window),
            "magnifier" => {
                self.overlay.magnifier.toggle(s, self.window);
            }
            other => eprintln!("nightjar: the wheel has no action for the tile {other}"),
        }
        s.needs_redraw = true;
    }

    /// The countdown of the way out in `place` ran out: leaves the stream, or quits the game too.
    fn leave_by_wheel(&mut self, place: nightjar_policy::radial_wheel::Place) {
        use nightjar_policy::wheel_slots::Slot;
        let Some((s, _)) = self.streaming.as_mut() else {
            return;
        };
        let Slot::Tile(id) = self.overlay.wheel.slot(place) else {
            s.exit = Some(Exit::User);
            return;
        };
        let offers = control_center::wheel_offers(s, &self.overlay, &self.pads);
        let exit = match control_center::wheel_tile(&offers, id) {
            Some("close_game") => session_page::HostExit::CloseGame,
            Some("quit_game") => session_page::HostExit::QuitApp,
            _ => return,
        };
        self.sync_radial_overlay_isolation();
        let Some((s, _)) = self.streaming.as_mut() else {
            return;
        };
        if s.session_page_available() && !s.menu_visible {
            // The page with the PC's answer stands in the Control Center.
            s.toggle_menu(self.window, &mut self.pads);
        }
        control_center::end_game(s, &mut self.overlay, exit);
        s.needs_redraw = true;
    }

    fn execute_radial_sector(&mut self, sector: nightjar_policy::radial_wheel::Sector) {
        use nightjar_policy::radial_wheel::Sector;
        let Some((s, _)) = self.streaming.as_mut() else {
            return;
        };
        let id = match sector {
            Sector::ControlCenter => {
                if !s.menu_visible {
                    s.toggle_menu(self.window, &mut self.pads);
                }
                return;
            }
            Sector::VirtualKeyboard => return self.toggle_pc_keyboard(),
            Sector::Disconnect => {
                let now_ms = self.overlay.radial_now_ms();
                self.overlay
                    .radial_wheel
                    .start_disconnect_countdown(sector.place(), now_ms);
                s.needs_redraw = true;
                return;
            }
            Sector::ControllerMouse if s.controller_mouse_offered(&self.pads) => "controller_mouse",
            Sector::StatsOverlay => "overlay",
            Sector::Screenshot if control_center::screenshot_available(s) => "screenshot",
            Sector::SaveClip if s.dvr_menu().is_some() => "save_clip",
            Sector::MicMute if s.microphone_available() => "microphone",
            _ => return,
        };
        control_center::run_action(
            s,
            &mut self.pads,
            self.window,
            &mut self.overlay.screenshot_after_menu,
            id,
        );
    }

    fn dispatch_pc_keyboard_event(
        &mut self,
        event: &SDL_Event,
        kind: SDL_EventType,
        key_action: Option<Action>,
        repeat: bool,
    ) -> bool {
        if matches!(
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
        ) {
            return false;
        }
        if key_action == Some(Action::StreamControls) && !repeat {
            let mut released = Vec::new();
            self.overlay.pc_keyboard.release_modifiers(&mut released);
            if let Some((streaming, _)) = self.streaming.as_mut() {
                Self::send_pc_keyboard_events(streaming, &released);
                streaming.toggle_menu(self.window, &mut self.pads);
            }
            return true;
        }
        if key_action == Some(Action::Disconnect) && !repeat {
            let mut released = Vec::new();
            self.overlay.pc_keyboard.close(&mut released);
            if let Some((streaming, _)) = self.streaming.as_mut() {
                Self::send_pc_keyboard_events(streaming, &released);
                streaming.exit = Some(Exit::User);
            }
            return true;
        }
        if kind == SDL_EVENT_KEY_DOWN {
            // SAFETY: `kind == SDL_EVENT_KEY_DOWN` guarantees `event.key` is active.
            let scancode = unsafe { event.key.scancode };
            match pc_keyboard_keydown_decision(
                self.overlay.pc_keyboard.auto_opened,
                scancode,
                repeat,
            ) {
                PcKeyboardKeyDownDecision::DismissAutoAndForwardToStream => {
                    self.close_pc_keyboard(true);
                    return false;
                }
                PcKeyboardKeyDownDecision::CloseManuallyAndConsume => {
                    self.close_pc_keyboard(true);
                    return true;
                }
                PcKeyboardKeyDownDecision::ConsumeInKeyboard => {}
            }
        }
        if matches!(
            kind,
            SDL_EVENT_GAMEPAD_BUTTON_DOWN
                | SDL_EVENT_GAMEPAD_BUTTON_UP
                | SDL_EVENT_GAMEPAD_AXIS_MOTION
                | SDL_EVENT_GAMEPAD_TOUCHPAD_DOWN
                | SDL_EVENT_GAMEPAD_TOUCHPAD_MOTION
                | SDL_EVENT_GAMEPAD_TOUCHPAD_UP
                | SDL_EVENT_GAMEPAD_SENSOR_UPDATE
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
            return self.dispatch_pc_keyboard_gamepad(event, kind);
        }
        if let Some(source) = input_source::of(event, |id| self.pads.real_pad_type(id))
            && !matches!(source, input_source::InputSource::Pad(_))
            && source != self.overlay.input
        {
            self.overlay.input = source;
        }
        if gui::beside_the_screen(event) || self.finger_beside_pc_keyboard(event, kind) {
            return true;
        }
        self.gui.handle(event, Scale::of(self.window));
        if let Some((s, _)) = self.streaming.as_mut() {
            s.needs_redraw = true;
        }
        true
    }

    /// Hands a finger that landed beside the open PC keyboard to the stream, until it lifts, so that
    /// a player without a mouse can type in one window and tap the next. A finger on the keyboard is
    /// the keyboard's, wherever it slides.
    fn finger_beside_pc_keyboard(&mut self, event: &SDL_Event, kind: SDL_EventType) -> bool {
        if !stream::finger_taps::OFFERED
            || !matches!(
                kind,
                SDL_EVENT_FINGER_DOWN
                    | SDL_EVENT_FINGER_MOTION
                    | SDL_EVENT_FINGER_UP
                    | SDL_EVENT_FINGER_CANCELED
            )
        {
            return false;
        }
        // SAFETY: the union member matches the finger event checked above.
        let f = unsafe { event.tfinger };
        let scale = Scale::of(self.window);
        let at = self
            .gui
            .sdl_point_to_egui(f.x * scale.size.x, f.y * scale.size.y, scale);
        if !self
            .overlay
            .takes_finger_beside_keyboard((f.touchID, f.fingerID), kind, at)
        {
            return false;
        }
        if let Some((streaming, _)) = self.streaming.as_mut() {
            streaming.handle(event, self.window, self.renderer, &mut self.pads);
        }
        true
    }

    fn dispatch_pc_keyboard_gamepad(&mut self, event: &SDL_Event, kind: SDL_EventType) -> bool {
        if !self.stream_local_controllers_allowed() {
            return true;
        }
        if let Some(source) = input_source::of(event, |id| self.pads.real_pad_type(id))
            && source != self.overlay.input
        {
            self.overlay.input = source;
            if let Some((s, _)) = self.streaming.as_mut() {
                s.needs_redraw = true;
            }
        }
        match kind {
            SDL_EVENT_GAMEPAD_BUTTON_DOWN => {
                // SAFETY: `kind == SDL_EVENT_GAMEPAD_BUTTON_DOWN` guarantees `event.gbutton` is active.
                let b = unsafe { event.gbutton };
                let button = SDL_GamepadButton(i32::from(b.button));
                if let Some(action) =
                    pc_keyboard_gamepad_button(button, self.pads.swap_face_buttons)
                {
                    if let Some(repeat_key) = pc_keyboard_repeat_key(action) {
                        self.nav_repeat.hold(
                            b.which.0,
                            nav_repeat::Input::Button(b.button),
                            repeat_key,
                            Instant::now(),
                        );
                    }
                    let mut out = Vec::new();
                    let closed = self
                        .overlay
                        .pc_keyboard
                        .handle_gamepad_action(action, &mut out);
                    if let Some((streaming, _)) = self.streaming.as_mut() {
                        Self::send_pc_keyboard_events(streaming, &out);
                        streaming.needs_redraw = true;
                    }
                    if closed {
                        self.close_pc_keyboard(true);
                    }
                }
                true
            }
            SDL_EVENT_GAMEPAD_BUTTON_UP => {
                // SAFETY: `kind == SDL_EVENT_GAMEPAD_BUTTON_UP` guarantees `event.gbutton` is active.
                let b = unsafe { event.gbutton };
                self.nav_repeat
                    .release(b.which.0, nav_repeat::Input::Button(b.button));
                true
            }
            SDL_EVENT_GAMEPAD_AXIS_MOTION => {
                // SAFETY: `kind == SDL_EVENT_GAMEPAD_AXIS_MOTION` guarantees `event.gaxis` is active.
                let a = unsafe { event.gaxis };
                let (slot, neg_act, pos_act, neg_key, pos_key) =
                    match SDL_GamepadAxis(i32::from(a.axis)) {
                        SDL_GAMEPAD_AXIS_LEFTX => (
                            0,
                            ui::pc_keyboard::PcGamepadAction::Left,
                            ui::pc_keyboard::PcGamepadAction::Right,
                            egui::Key::ArrowLeft,
                            egui::Key::ArrowRight,
                        ),
                        SDL_GAMEPAD_AXIS_LEFTY => (
                            1,
                            ui::pc_keyboard::PcGamepadAction::Up,
                            ui::pc_keyboard::PcGamepadAction::Down,
                            egui::Key::ArrowUp,
                            egui::Key::ArrowDown,
                        ),
                        _ => return true,
                    };
                let (prev, next) = self.stick_nav.update(a.which.0, slot, a.value);
                if prev == next {
                    return true;
                }
                if next != 0 {
                    let (action, key) = if next < 0 {
                        (neg_act, neg_key)
                    } else {
                        (pos_act, pos_key)
                    };
                    self.nav_repeat.hold(
                        a.which.0,
                        nav_repeat::Input::Axis(a.axis, next > 0),
                        key,
                        Instant::now(),
                    );
                    let mut out = Vec::new();
                    let _ = self
                        .overlay
                        .pc_keyboard
                        .handle_gamepad_action(action, &mut out);
                    if let Some((streaming, _)) = self.streaming.as_mut() {
                        Self::send_pc_keyboard_events(streaming, &out);
                        streaming.needs_redraw = true;
                    }
                } else {
                    self.nav_repeat
                        .release(a.which.0, nav_repeat::Input::Axis(a.axis, prev > 0));
                }
                true
            }
            _ => true,
        }
    }

    fn dispatch_sc26_pc_keyboard_events(&mut self, events: &[SDL_Event], route_local: bool) {
        if !route_local {
            self.stick_nav.clear();
            self.nav_repeat.clear();
        }
        for event in events {
            // SAFETY: reading event type and matching union fields.
            let kind = SDL_EventType(unsafe { event.r#type });
            if kind == SDL_EVENT_GAMEPAD_REMOVED {
                // SAFETY: `kind == SDL_EVENT_GAMEPAD_REMOVED` guarantees `event.gdevice` is active.
                let pad_id = unsafe { event.gdevice.which.0 };
                self.stick_nav.remove_pad(pad_id);
                self.nav_repeat.remove_pad(pad_id);
                self.remove_radial_pad(pad_id);
                self.cancel_sc26_stream_pointer_buttons();
                continue;
            }
            if !route_local {
                continue;
            }
            if self.overlay.pc_keyboard.visible {
                let _ = self.dispatch_pc_keyboard_gamepad(event, kind);
            }
        }
    }

    /// What the controllers hold in Nightjar's own stream UI is let go: they went to another
    /// window or a Steam overlay.
    pub(super) fn drop_stream_pad_holds(&mut self) {
        self.stick_nav.clear();
        self.trigger_nav.clear();
        self.nav_repeat.clear();
        self.overlay.menu_hold = MenuHold::default();
        self.cancel_sc26_stream_pointer_buttons();
        self.flush_pending_radial_start_tap();
        if self.overlay.radial_wheel.dismiss(true) {
            self.sync_radial_overlay_isolation();
        }
    }

    /// Cancels any SC26 trackpad mouse button currently held in `self.gui` (for example on focus
    /// loss, overlay exit, controller removal / USB arbitration, or stream exit) without
    /// activating hovered egui buttons or forwarding anything to the remote stream (`nightjar#418`).
    fn cancel_sc26_stream_pointer_buttons(&mut self) {
        let mut held = Sc26StreamPointerButtons::load(&self.gui);
        if !held.any_held() {
            return;
        }
        let scale = Scale::of(self.window);
        if cancel_sc26_stream_pointer_buttons_in_gui(&mut self.gui, scale, &mut held) {
            held.store(&self.gui);
            if let Some((streaming, _)) = self.streaming.as_mut() {
                streaming.needs_redraw = true;
            }
        }
    }

    /// Translates drained SC26 trackpad pointer deltas and clicks into local cursor motion and
    /// clicks while an in-stream menu or local overlay is open (Control Center, Launch Curtain,
    /// built-in PC keyboard, Radial Quick Wheel), never leaking events to the remote game stream.
    /// Requires actual SDL window input focus (never `background_controllers`) and a linked SC26
    /// controller. When local routing is inactive (or transitions `true -> false`), drops all
    /// drained events and cleanly cancels any trackpad click still held in `self.gui` without
    /// activating hovered buttons (`nightjar#418`).
    pub(super) fn handle_sc26_stream_pointer(
        &mut self,
        events: &[nightjar_desktop_media::steam_controller_2026::Sc26PointerEvent],
        sc26_route_local: bool,
        away: bool,
    ) {
        let Some((streaming, _)) = self.streaming.as_ref() else {
            return;
        };
        let focused = self.controllers_focused();
        let route_local = Sc26StreamPointerGate {
            sc26_route_local,
            away,
            focused,
            has_sc26: self.pads.has_sc26(),
            sends_controllers: streaming.sends_controllers(),
            audio_only: streaming.audio_only(),
            menu_visible: streaming.menu_visible,
            curtain_takes_pointer: streaming.curtain_takes_pointer(),
            pc_keyboard_visible: self.overlay.pc_keyboard.visible,
            radial_wheel_visible: self.overlay.radial_wheel.is_overlay_visible(),
        }
        .allowed();
        if events.is_empty() && !Sc26StreamPointerButtons::load(&self.gui).any_held() {
            return;
        }
        let scale = Scale::of(self.window);
        let connected_pads = self.pads.connected_count();
        let mut held_before = Sc26StreamPointerButtons::load(&self.gui);
        let mut pad_drop_cancelled = false;
        if held_before.any_held() && connected_pads < held_before.held_pad_count {
            pad_drop_cancelled =
                cancel_sc26_stream_pointer_buttons_in_gui(&mut self.gui, scale, &mut held_before);
            if pad_drop_cancelled {
                held_before.store(&self.gui);
            }
        }
        // SAFETY: SDL mouse state query on the main thread.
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
        let outcome = route_sc26_stream_pointer(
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
            self.overlay.input = input_source::InputSource::None;
        }
        let Some((streaming, _)) = self.streaming.as_mut() else {
            return;
        };
        if outcome.user_pointer_active && !streaming.is_captured() {
            // SAFETY: main-thread SDL cursor visibility call while capture is released.
            unsafe {
                if !SDL_CursorVisible() {
                    SDL_ShowCursor();
                }
            }
            self.pointer.shown();
        }
        if let Some((x, y)) = outcome.warp_to
            && !self.window.is_null()
            && focused
            && !streaming.is_captured()
        {
            // A live focused stream window with capture released, on the main thread; the filter
            // and this loop drop the motion it makes (`nightjar#418`).
            streaming.warp_pointer(self.window, x, y);
        }
        if outcome.gui_changed || pad_drop_cancelled {
            streaming.needs_redraw = true;
        }
    }

    fn repeat_pc_keyboard_navigation(&mut self) -> bool {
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
        let mut stepped = false;
        let mut out = Vec::new();
        for key in keys {
            let action = match key {
                egui::Key::ArrowUp => Some(ui::pc_keyboard::PcGamepadAction::Up),
                egui::Key::ArrowDown => Some(ui::pc_keyboard::PcGamepadAction::Down),
                egui::Key::ArrowLeft => Some(ui::pc_keyboard::PcGamepadAction::Left),
                egui::Key::ArrowRight => Some(ui::pc_keyboard::PcGamepadAction::Right),
                _ => None,
            };
            if let Some(action) = action {
                let _ = self
                    .overlay
                    .pc_keyboard
                    .handle_gamepad_action(action, &mut out);
                stepped = true;
            }
        }
        if !out.is_empty()
            && let Some((streaming, _)) = self.streaming.as_mut()
        {
            Self::send_pc_keyboard_events(streaming, &out);
        }
        stepped
    }
}

/// Tracks SC26 trackpad clicks currently held inside a launcher or in-stream local overlay so
/// closing the menu/overlay (or losing focus / unplugging the SC26 / exiting the stream) always
/// cancels held buttons off-screen instead of clicking or leaving a button stuck down
/// (`nightjar#418`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sc26StreamPointerButtons {
    pub(crate) primary: bool,
    pub(crate) secondary: bool,
    pub(crate) last_pos: (f32, f32),
    /// Connected controller count when a button became held, so USB arbitration pausing one of
    /// multiple controllers immediately cancels held overlay clicks even without a synthetic event.
    pub(crate) held_pad_count: usize,
}

impl Sc26StreamPointerButtons {
    fn id() -> egui::Id {
        egui::Id::unique("nightjar_sc26_stream_pointer_buttons")
    }

    pub(crate) fn load(gui: &Gui) -> Self {
        gui.ctx
            .data(|d| d.get_temp::<Self>(Self::id()).unwrap_or_default())
    }

    pub(crate) fn store(self, gui: &Gui) {
        gui.ctx.data_mut(|d| d.insert_temp(Self::id(), self));
    }

    pub(crate) fn any_held(self) -> bool {
        self.primary || self.secondary
    }
}

/// Result of routing drained SC26 trackpad pointer events for one launcher or in-stream frame
/// (`nightjar#418`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Sc26StreamPointerOutcome {
    /// True when local egui pointer motion, clicks, or held-button releases were delivered.
    pub(crate) gui_changed: bool,
    /// True when user trackpad motion or button press should wake the screen, show the cursor,
    /// and switch overlay/launcher input hints to `InputSource::None`.
    pub(crate) user_pointer_active: bool,
    /// Latest window-space cursor position to warp SDL's cursor to, when motion occurred.
    pub(crate) warp_to: Option<(f32, f32)>,
}

/// Whether an in-stream local menu or overlay is currently accepting SC26 trackpad pointer input.
fn sc26_stream_pointer_local_active(
    menu_visible: bool,
    curtain_takes_pointer: bool,
    pc_keyboard_visible: bool,
    radial_wheel_visible: bool,
) -> bool {
    menu_visible || curtain_takes_pointer || pc_keyboard_visible || radial_wheel_visible
}

/// Builds a synthetic SDL mouse-motion event for SC26 trackpad cursor movement in in-stream local
/// menus (`nightjar#418`).
fn synth_sc26_stream_mouse_motion(x: f32, y: f32, xrel: f32, yrel: f32) -> SDL_Event {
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

/// Builds a synthetic SDL mouse-button event for SC26 trackpad clicks in in-stream local menus
/// (`nightjar#418`).
fn synth_sc26_stream_mouse_button(x: f32, y: f32, primary: bool, down: bool) -> SDL_Event {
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

/// Inputs deciding whether drained SC26 trackpad pointer events may drive local in-stream menus
/// (`nightjar#418`). Requires actual SDL window input focus — never `background_controllers`.
#[derive(Clone, Copy, Debug)]
struct Sc26StreamPointerGate {
    sc26_route_local: bool,
    away: bool,
    focused: bool,
    has_sc26: bool,
    sends_controllers: bool,
    audio_only: bool,
    menu_visible: bool,
    curtain_takes_pointer: bool,
    pc_keyboard_visible: bool,
    radial_wheel_visible: bool,
}

impl Sc26StreamPointerGate {
    fn allowed(self) -> bool {
        self.sc26_route_local
            && !self.away
            && self.focused
            && self.has_sc26
            && self.sends_controllers
            && !self.audio_only
            && sc26_stream_pointer_local_active(
                self.menu_visible,
                self.curtain_takes_pointer,
                self.pc_keyboard_visible,
                self.radial_wheel_visible,
            )
    }
}

/// Cancels any held SC26 launcher or local overlay pointer buttons inside `gui` without activating
/// egui's `.clicked()` / `.secondary_clicked()` on whatever widget lies under the pointer
/// (`nightjar#418`).
///
/// Moves the egui pointer far past `max_click_dist` first to clear click eligibility, releases
/// each held button, and emits `PointerGone` so hover/presence and button state clear cleanly.
pub(crate) fn cancel_sc26_stream_pointer_buttons_in_gui(
    gui: &mut Gui,
    scale: Scale,
    held: &mut Sc26StreamPointerButtons,
) -> bool {
    if !held.any_held() {
        return false;
    }
    let p = scale.point(held.last_pos.0, held.last_pos.1);
    let zoom = gui.ctx.zoom_factor().max(0.01);
    gui.cancel_pointer_buttons([held.primary, held.secondary, false], Some(p / zoom));
    held.primary = false;
    held.secondary = false;
    held.held_pad_count = 0;
    true
}

/// Applies drained SC26 trackpad pointer events locally against `gui` when `route_local` is true;
/// when `route_local` is false (or when [`Sc26PointerEvent::Cancel`] /
/// [`Sc26MenuMouseAction::Cancel`] arrives), cancels any held SC26 click without activating
/// hovered buttons (`nightjar#418`). Shared by both the launcher and in-stream overlays.
pub(crate) fn route_sc26_pointer_with(
    events: &[nightjar_desktop_media::steam_controller_2026::Sc26PointerEvent],
    route_local: bool,
    scale: Scale,
    gui: &mut Gui,
    mut apply_event: impl FnMut(
        nightjar_desktop_media::steam_controller_2026::Sc26PointerEvent,
        (f32, f32),
    ) -> Option<
        nightjar_desktop_media::steam_controller_2026::Sc26MenuMouseAction,
    >,
    mut synth_motion: impl FnMut(f32, f32, f32, f32) -> SDL_Event,
    mut synth_button: impl FnMut(f32, f32, bool, bool) -> SDL_Event,
) -> Sc26StreamPointerOutcome {
    use nightjar_desktop_media::steam_controller_2026::Sc26MenuMouseAction;

    let mut held = Sc26StreamPointerButtons::load(gui);
    if !route_local {
        let mut outcome = Sc26StreamPointerOutcome::default();
        if cancel_sc26_stream_pointer_buttons_in_gui(gui, scale, &mut held) {
            held.store(gui);
            outcome.gui_changed = true;
        }
        return outcome;
    }

    let mut outcome = Sc26StreamPointerOutcome::default();
    let window_size = (scale.size.x, scale.size.y);
    for &event in events {
        let Some(action) = apply_event(event, window_size) else {
            continue;
        };
        match action {
            Sc26MenuMouseAction::Cancel => {
                if cancel_sc26_stream_pointer_buttons_in_gui(gui, scale, &mut held) {
                    outcome.gui_changed = true;
                }
            }
            Sc26MenuMouseAction::Motion { x, y, xrel, yrel } => {
                held.last_pos = (x, y);
                let sdl_event = synth_motion(x, y, xrel, yrel);
                gui.handle(&sdl_event, scale);
                outcome.gui_changed = true;
                outcome.user_pointer_active = true;
                outcome.warp_to = Some((x, y));
            }
            Sc26MenuMouseAction::Button {
                x,
                y,
                primary,
                down,
            } => {
                let was_held = if primary {
                    held.primary
                } else {
                    held.secondary
                };
                if !down && !was_held {
                    continue;
                }
                held.last_pos = (x, y);
                if primary {
                    held.primary = down;
                } else {
                    held.secondary = down;
                }
                if down {
                    outcome.user_pointer_active = true;
                }
                let sdl_event = synth_button(x, y, primary, down);
                gui.handle(&sdl_event, scale);
                outcome.gui_changed = true;
            }
        }
    }
    held.store(gui);
    outcome
}

/// Applies drained SC26 trackpad pointer events locally against `gui` for in-stream overlays.
/// Never forwards anything to the remote stream (`nightjar#418`).
fn route_sc26_stream_pointer(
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
        route_local,
        scale,
        gui,
        apply_event,
        synth_sc26_stream_mouse_motion,
        synth_sc26_stream_mouse_button,
    )
}

/// Side effects returned by [`apply_mcp_bridge_controls`] for the stream to execute.
#[derive(Default)]
struct McpBridgeControlOutcome {
    releases: Vec<nightjar_core::http::native_api::mcp_ipc::HeldRelease>,
    raise_keys: bool,
    needs_redraw: bool,
}

/// Applies panic kill-switch, prior physical human-input epoch synchronization, and pending
/// local MCP agent banner actions in strict safety order:
///
/// 1. Panic kill-switch (if triggered).
/// 2. Drain / synchronize prior `human_input_epoch` **before** applying `pending_action`, so
///    mouse movement on the way to clicking **Approve session** or **Reset** never immediately
///    pauses or preempts the newly approved lease.
/// 3. Apply the local UI banner action (`Approve`, `Deny`, `PauseAgent`, `TakeOver`, `Reset`,
///    or `ToggleFeed`).
fn apply_mcp_bridge_controls(
    bridge: &mcp_bridge::McpBridge,
    panic_kill: bool,
    pending_action: Option<ui::stream_hud::AgentBannerAction>,
    human_input_epoch: u64,
) -> McpBridgeControlOutcome {
    let mut out = McpBridgeControlOutcome::default();
    if panic_kill {
        out.releases.push(bridge.trigger_panic_kill_switch());
        out.raise_keys = true;
        out.needs_redraw = true;
    }
    if let Some(held) = bridge.sync_human_input_epoch(human_input_epoch) {
        out.releases.push(held);
        out.raise_keys = true;
        out.needs_redraw = true;
    }
    if let Some(action) = pending_action {
        match action {
            ui::stream_hud::AgentBannerAction::PauseAgent => {
                if let Some(held) = bridge.pause_for_human() {
                    out.releases.push(held);
                }
                out.raise_keys = true;
                out.needs_redraw = true;
            }
            ui::stream_hud::AgentBannerAction::TakeOver => {
                out.releases.push(bridge.trigger_panic_kill_switch());
                out.raise_keys = true;
                out.needs_redraw = true;
            }
            ui::stream_hud::AgentBannerAction::ToggleFeed => {
                out.needs_redraw = true;
            }
            ui::stream_hud::AgentBannerAction::Approve => {
                if let Err(e) = bridge.approve_shown_session() {
                    eprintln!("nightjar: MCP approval failed: {e}");
                }
                out.needs_redraw = true;
            }
            ui::stream_hud::AgentBannerAction::Deny => {
                out.releases.push(bridge.deny_session());
                out.raise_keys = true;
                out.needs_redraw = true;
            }
            ui::stream_hud::AgentBannerAction::Reset => {
                bridge.reset_killed();
                out.needs_redraw = true;
            }
        }
    }
    out
}

/// Whether the current MCP agent HUD state requires releasing stream mouse capture so the
/// operator has a visible, free local pointer to interact with the banner (`Approve session`,
/// `Deny`, `Pause`, `Take over`, `Actions`) without leaking clicks or relative motion to the
/// remote PC.
///
/// - `AwaitingApproval` ALWAYS releases capture (in both relative and absolute modes) because
///   Approve/Deny are pointer-only decisions with no keyboard shortcut.
/// - `Active` releases **relative** mouse capture (`!absolute_mouse`) so the operator is not
///   locked behind a hidden cursor while the AI agent controls the remote PC.
pub(crate) fn agent_banner_requires_capture_release(
    hud: Option<&nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot>,
    absolute_mouse: bool,
) -> bool {
    let Some(hud) = hud else {
        return false;
    };
    use nightjar_core::http::native_api::mcp_ipc::AgentState;
    match hud.state {
        AgentState::AwaitingApproval => true,
        AgentState::Active => !absolute_mouse,
        AgentState::Disabled | AgentState::Idle | AgentState::HumanPaused | AgentState::Killed => {
            false
        }
    }
}

fn apply_agent_banner_local_pointer(
    overlay: &mut overlay::StreamOverlay,
    gui: &mut Gui,
    local: overlay::AgentBannerLocalPointer,
    needs_redraw: &mut bool,
) {
    if !overlay.floating_orb.dragging && !overlay.floating_orb.pointer_down {
        overlay.floating_orb.hovered = false;
    }
    match local {
        overlay::AgentBannerLocalPointer::SwallowOnly => {}
        overlay::AgentBannerLocalPointer::Move(pos) => {
            gui.push(egui::Event::PointerMoved(pos));
        }
        overlay::AgentBannerLocalPointer::Press(pos) => {
            gui.push(egui::Event::PointerMoved(pos));
            gui.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
        }
        overlay::AgentBannerLocalPointer::Release { pos, pointer_gone } => {
            gui.push(egui::Event::PointerMoved(pos));
            gui.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            if pointer_gone {
                gui.pointer_gone();
            }
        }
        overlay::AgentBannerLocalPointer::PointerGone => {
            gui.pointer_gone();
        }
    }
    *needs_redraw = true;
}

/// Routes a single stream-window SDL event against the MCP AI agent safety/approval/killed banner
/// across mouse, direct touch, native stylus/pen, and synthetic SDL touch/pen-mouse duplicates.
///
/// Returns `true` when the event is consumed locally by the banner and MUST NOT reach the
/// floating orb, launch curtain, `streaming.handle`, or remote PC.
pub(crate) fn route_stream_event_to_agent_banner(
    overlay: &mut overlay::StreamOverlay,
    gui: &mut Gui,
    event: &SDL_Event,
    scale: Scale,
    is_captured_relative: bool,
    direct_touch: bool,
    needs_redraw: &mut bool,
) -> bool {
    // SAFETY: `event.r#type` is the common leading field of `SDL_Event`.
    let kind = SDL_EventType(unsafe { event.r#type });
    if kind == SDL_EVENT_WINDOW_FOCUS_LOST {
        if overlay.reset_agent_banner_all() {
            gui.pointer_gone();
            *needs_redraw = true;
        }
        return false;
    }
    if kind == SDL_EVENT_WINDOW_MOUSE_LEAVE {
        if overlay.reset_agent_banner_pointer() {
            gui.pointer_gone();
            *needs_redraw = true;
        }
        return false;
    }

    let has_banner_or_active =
        overlay.agent_banner_rect.is_some() || overlay.agent_banner_any_pointer_active();
    if !has_banner_or_active {
        if overlay.reset_agent_banner_all() {
            gui.pointer_gone();
            *needs_redraw = true;
        }
        return false;
    }

    // 1. Direct touch events (`SDL_EVENT_FINGER_*`) carry absolute normalized window coordinates
    //    even while mouse capture is relative; isolate any sequence starting inside the banner.
    if direct_touch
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
        let pos = gui.sdl_point_to_egui(f.x * scale.size.x, f.y * scale.size.y, scale);
        let touch_ev = match kind {
            SDL_EVENT_FINGER_DOWN => overlay::AgentBannerTouchEvent::Down {
                finger_id: f.fingerID.0,
                pos,
            },
            SDL_EVENT_FINGER_MOTION => overlay::AgentBannerTouchEvent::Motion {
                finger_id: f.fingerID.0,
                pos,
            },
            SDL_EVENT_FINGER_UP => overlay::AgentBannerTouchEvent::Up {
                finger_id: f.fingerID.0,
                pos,
            },
            _ => overlay::AgentBannerTouchEvent::Canceled {
                finger_id: f.fingerID.0,
            },
        };
        match overlay.route_agent_banner_touch(touch_ev) {
            overlay::AgentBannerContactRouting::ConsumeLocally(local) => {
                apply_agent_banner_local_pointer(overlay, gui, local, needs_redraw);
                return true;
            }
            overlay::AgentBannerContactRouting::PassToStreamAndClearHover => {
                gui.pointer_gone();
                *needs_redraw = true;
            }
            overlay::AgentBannerContactRouting::PassToStream => {}
        }
        return false;
    }

    // 2. Native SDL3 stylus/pen events (`SDL_EVENT_PEN_*`) carry absolute window coordinates
    //    even while mouse capture is relative; isolate strokes, barrel buttons, and hover inside
    //    the banner so stylus input never leaks to a touch/pen-capable remote PC.
    if matches!(
        kind,
        SDL_EVENT_PEN_PROXIMITY_IN
            | SDL_EVENT_PEN_PROXIMITY_OUT
            | SDL_EVENT_PEN_MOTION
            | SDL_EVENT_PEN_DOWN
            | SDL_EVENT_PEN_UP
            | SDL_EVENT_PEN_AXIS
            | SDL_EVENT_PEN_BUTTON_DOWN
            | SDL_EVENT_PEN_BUTTON_UP
    ) {
        // SAFETY: each branch reads only the union member matching `kind`.
        let pen_ev = unsafe {
            match kind {
                SDL_EVENT_PEN_PROXIMITY_IN => overlay::AgentBannerPenEvent::ProximityIn {
                    pen_id: event.pproximity.which.0,
                },
                SDL_EVENT_PEN_PROXIMITY_OUT => overlay::AgentBannerPenEvent::ProximityOut {
                    pen_id: event.pproximity.which.0,
                },
                SDL_EVENT_PEN_MOTION => overlay::AgentBannerPenEvent::Motion {
                    pen_id: event.pmotion.which.0,
                    pos: gui.sdl_point_to_egui(event.pmotion.x, event.pmotion.y, scale),
                    tip_down: (event.pmotion.pen_state & SDL_PEN_INPUT_DOWN)
                        != SDL_PenInputFlags(0),
                },
                SDL_EVENT_PEN_DOWN => overlay::AgentBannerPenEvent::Down {
                    pen_id: event.ptouch.which.0,
                    pos: gui.sdl_point_to_egui(event.ptouch.x, event.ptouch.y, scale),
                },
                SDL_EVENT_PEN_UP => overlay::AgentBannerPenEvent::Up {
                    pen_id: event.ptouch.which.0,
                    pos: gui.sdl_point_to_egui(event.ptouch.x, event.ptouch.y, scale),
                },
                SDL_EVENT_PEN_AXIS => overlay::AgentBannerPenEvent::Axis {
                    pen_id: event.paxis.which.0,
                    pos: gui.sdl_point_to_egui(event.paxis.x, event.paxis.y, scale),
                    tip_down: (event.paxis.pen_state & SDL_PEN_INPUT_DOWN) != SDL_PenInputFlags(0),
                },
                SDL_EVENT_PEN_BUTTON_DOWN => overlay::AgentBannerPenEvent::ButtonDown {
                    pen_id: event.pbutton.which.0,
                    pos: gui.sdl_point_to_egui(event.pbutton.x, event.pbutton.y, scale),
                    button: event.pbutton.button,
                },
                _ => overlay::AgentBannerPenEvent::ButtonUp {
                    pen_id: event.pbutton.which.0,
                    pos: gui.sdl_point_to_egui(event.pbutton.x, event.pbutton.y, scale),
                    button: event.pbutton.button,
                },
            }
        };
        match overlay.route_agent_banner_pen(pen_ev) {
            overlay::AgentBannerContactRouting::ConsumeLocally(local) => {
                apply_agent_banner_local_pointer(overlay, gui, local, needs_redraw);
                return true;
            }
            overlay::AgentBannerContactRouting::PassToStreamAndClearHover => {
                gui.pointer_gone();
                *needs_redraw = true;
            }
            overlay::AgentBannerContactRouting::PassToStream => {}
        }
        return false;
    }

    // 3. Mouse events (real mouse + synthetic SDL touch-mouse / pen-mouse duplicates).
    if matches!(
        kind,
        SDL_EVENT_MOUSE_MOTION
            | SDL_EVENT_MOUSE_BUTTON_DOWN
            | SDL_EVENT_MOUSE_BUTTON_UP
            | SDL_EVENT_MOUSE_WHEEL
    ) {
        // SAFETY: union member matches the mouse event variant checked above.
        let (which, banner_event) = unsafe {
            match kind {
                SDL_EVENT_MOUSE_MOTION => (
                    event.motion.which,
                    overlay::AgentBannerMouseEvent::Motion {
                        pos: gui.sdl_point_to_egui(event.motion.x, event.motion.y, scale),
                        buttons_down: event.motion.state.0 != 0,
                    },
                ),
                SDL_EVENT_MOUSE_BUTTON_DOWN => (
                    event.button.which,
                    overlay::AgentBannerMouseEvent::ButtonDown {
                        pos: gui.sdl_point_to_egui(event.button.x, event.button.y, scale),
                        button: event.button.button,
                    },
                ),
                SDL_EVENT_MOUSE_BUTTON_UP => (
                    event.button.which,
                    overlay::AgentBannerMouseEvent::ButtonUp {
                        pos: gui.sdl_point_to_egui(event.button.x, event.button.y, scale),
                        button: event.button.button,
                    },
                ),
                _ => (
                    event.wheel.which,
                    overlay::AgentBannerMouseEvent::Wheel {
                        pos: gui.sdl_point_to_egui(event.wheel.mouse_x, event.wheel.mouse_y, scale),
                    },
                ),
            }
        };
        // Swallow SDL's synthetic touch/pen mouse events targeting the banner or belonging to an
        // active banner touch/pen sequence so native touch/pen routing drives egui once without
        // double-clicks or leaking clicks to the remote stream.
        if matches!(which, SDL_TOUCH_MOUSEID | SDL_PEN_MOUSEID) {
            if overlay.route_agent_banner_synthetic_mouse(which == SDL_PEN_MOUSEID, banner_event) {
                *needs_redraw = true;
                return true;
            }
            return false;
        }
        let mouse_eligible = (!is_captured_relative
            || overlay.agent_banner_requires_local_pointer())
            && !stream::direct_motion::sent(event);
        if !mouse_eligible {
            if overlay.reset_agent_banner_pointer() {
                gui.pointer_gone();
                *needs_redraw = true;
            }
            return false;
        }
        match overlay.route_agent_banner_mouse(banner_event) {
            overlay::AgentBannerPointerRouting::ConsumeLocally => {
                if !overlay.floating_orb.dragging && !overlay.floating_orb.pointer_down {
                    overlay.floating_orb.hovered = false;
                }
                gui.handle(event, scale);
                *needs_redraw = true;
                return true;
            }
            overlay::AgentBannerPointerRouting::PassToStreamAndClearHover => {
                gui.pointer_gone();
                *needs_redraw = true;
            }
            overlay::AgentBannerPointerRouting::PassToStream => {}
        }
    }
    false
}

/// Hold duration of a synthetic Start tap when the Hold-Start radial wheel releases early.
pub(crate) use nightjar_desktop_media::gamepad::RADIAL_START_TAP_HOLD;

/// Explicit MCP error message when Linux KMS direct video scanout is active without readable
/// composited frame readback.
const KMS_CAPTURE_UNSUPPORTED_MSG: &str =
    "screen capture is unsupported while Linux KMS direct video scanout is active";

/// Whether Start may be withheld for a radial-wheel hold: disabled when the feature is off or
/// when another non-Start button is already held while `Idle` (so Select+Start / Select+LB+RB+Start
/// chords pass straight through immediately).
pub(crate) fn radial_wheel_sdl_button(
    choice: nightjar_policy::radial_wheel::HoldButton,
) -> SDL_GamepadButton {
    match choice {
        nightjar_policy::radial_wheel::HoldButton::Start => SDL_GAMEPAD_BUTTON_START,
        nightjar_policy::radial_wheel::HoldButton::Guide => SDL_GAMEPAD_BUTTON_GUIDE,
    }
}

fn radial_pad_removed(
    wheel: &mut nightjar_policy::radial_wheel::RadialWheelState,
    pad_id: u32,
) -> bool {
    wheel.is_owner(pad_id) && wheel.dismiss(false)
}

/// HID can report a release before the main loop processes the focus event.
fn radial_release(
    wheel: &mut nightjar_policy::radial_wheel::RadialWheelState,
    pad_id: u32,
    enabled: bool,
    now_ms: u64,
) -> nightjar_policy::radial_wheel::StartUpAction {
    use nightjar_policy::radial_wheel::Phase;
    if !enabled
        && wheel.is_owner(pad_id)
        && matches!(wheel.phase(), Phase::HoldPending | Phase::WheelOpen)
    {
        wheel.dismiss(true);
    }
    wheel.on_start_up(pad_id, now_ms)
}

fn radial_allow_start_hold(
    enabled: bool,
    phase: nightjar_policy::radial_wheel::Phase,
    other_button_held: bool,
) -> bool {
    enabled && !(phase == nightjar_policy::radial_wheel::Phase::Idle && other_button_held)
}

/// Remaining wait duration until a deferred synthetic Start tap release is due.
pub(crate) fn next_radial_tap_release_wait(
    release_at: Option<Instant>,
    now: Instant,
) -> Option<Duration> {
    release_at.map(|at| at.saturating_duration_since(now))
}

/// Whether the current `present()` overlay callback targets a readable composited video renderer
/// rather than a Linux KMS overlay-only software plane.
pub(crate) fn can_readback_composited_frame(
    target_is_main_renderer: bool,
    kms_engaged: bool,
) -> bool {
    target_is_main_renderer && !kms_engaged
}

/// Whether pending MCP frame captures should force an immediate `Wait::Now` wakeup (disabled on
/// Linux KMS direct scanout so unsupported captures never spin the main loop).
pub(crate) fn should_force_capture_wake(has_pending_capture: bool, kms_engaged: bool) -> bool {
    has_pending_capture && !kms_engaged
}

/// Maps an SDL D-pad button to the `(up, down, left, right)` flags expected by
/// [`nightjar_policy::radial_wheel::RadialWheelState::update_dpad_key`].
pub(crate) fn radial_dpad_flags(button: SDL_GamepadButton) -> Option<(bool, bool, bool, bool)> {
    match button {
        SDL_GAMEPAD_BUTTON_DPAD_UP => Some((true, false, false, false)),
        SDL_GAMEPAD_BUTTON_DPAD_DOWN => Some((false, true, false, false)),
        SDL_GAMEPAD_BUTTON_DPAD_LEFT => Some((false, false, true, false)),
        SDL_GAMEPAD_BUTTON_DPAD_RIGHT => Some((false, false, false, true)),
        _ => None,
    }
}

/// Whether `button` cancels the open radial wheel or active 2-second disconnect countdown
/// (East/B normally, South/B with `swap_face_buttons`, or Back/Select).
pub(crate) fn radial_is_cancel_button(button: SDL_GamepadButton, swap_face_buttons: bool) -> bool {
    let back_face = if swap_face_buttons {
        SDL_GAMEPAD_BUTTON_SOUTH
    } else {
        SDL_GAMEPAD_BUTTON_EAST
    };
    button == back_face || button == SDL_GAMEPAD_BUTTON_BACK
}

/// Shared keyboard-aware mouse capture policy for closing the built-in PC virtual keyboard or
/// closing Control Center while the virtual keyboard stays visible (covering both relative and
/// absolute mouse modes).
///
/// - While `vk_visible`, `menu_visible`, or `curtain_down` is true, capture MUST stay `false`.
/// - When closing the virtual keyboard, capture is restored ONLY if it was captured beforehand
///   (`Some(true)`), never force-capturing when the user had already released mouse capture.
#[cfg(test)]
pub(crate) fn virtual_keyboard_capture_target(
    vk_visible: bool,
    menu_visible: bool,
    curtain_down: bool,
    capture_before_vk: Option<bool>,
) -> bool {
    if vk_visible || menu_visible || curtain_down {
        return false;
    }
    capture_before_vk.unwrap_or(false)
}

/// Decision for a physical hardware keyboard key-down while the built-in PC virtual keyboard is
/// visible (stream chords `PcKeyboard`, `StreamControls`, `Disconnect`, `Screenshot`, and panic
/// kill are handled before this helper).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PcKeyboardKeyDownDecision {
    /// Dismiss the auto-opened virtual keyboard and let the first physical keystroke pass straight
    /// through to the remote stream.
    DismissAutoAndForwardToStream,
    /// Close the manually opened virtual keyboard locally (on `Escape`) and consume the key.
    CloseManuallyAndConsume,
    /// Keep the manually opened virtual keyboard open and consume the key locally.
    ConsumeInKeyboard,
}

/// Tells the stream what the player uses: a keyboard opens by itself only for a finger or a
/// controller.
fn note_hand(streaming: &mut Streaming, pads: &Gamepads, event: &SDL_Event) {
    let Some(by_hand) = input_source::by_hand(
        event,
        |id| pads.real_pad_type(id),
        input_source::is_touch_screen,
        handheld::gamescope(),
    ) else {
        return;
    };
    // SAFETY: reading the event type.
    let key = SDL_EventType(unsafe { event.r#type }) == SDL_EVENT_KEY_DOWN;
    streaming.note_hand(by_hand, key);
}

pub(crate) fn pc_keyboard_keydown_decision(
    auto_opened: bool,
    scancode: SDL_Scancode,
    repeat: bool,
) -> PcKeyboardKeyDownDecision {
    if auto_opened {
        PcKeyboardKeyDownDecision::DismissAutoAndForwardToStream
    } else if !repeat && scancode == SDL_SCANCODE_ESCAPE {
        PcKeyboardKeyDownDecision::CloseManuallyAndConsume
    } else {
        PcKeyboardKeyDownDecision::ConsumeInKeyboard
    }
}

pub(crate) fn pc_keyboard_gamepad_button(
    button: SDL_GamepadButton,
    swap_face_buttons: bool,
) -> Option<ui::pc_keyboard::PcGamepadAction> {
    use ui::pc_keyboard::PcGamepadAction;
    match button {
        SDL_GAMEPAD_BUTTON_DPAD_UP => Some(PcGamepadAction::Up),
        SDL_GAMEPAD_BUTTON_DPAD_DOWN => Some(PcGamepadAction::Down),
        SDL_GAMEPAD_BUTTON_DPAD_LEFT => Some(PcGamepadAction::Left),
        SDL_GAMEPAD_BUTTON_DPAD_RIGHT => Some(PcGamepadAction::Right),
        SDL_GAMEPAD_BUTTON_SOUTH => Some(if swap_face_buttons {
            PcGamepadAction::Close
        } else {
            PcGamepadAction::PressFocused
        }),
        SDL_GAMEPAD_BUTTON_EAST => Some(if swap_face_buttons {
            PcGamepadAction::PressFocused
        } else {
            PcGamepadAction::Close
        }),
        SDL_GAMEPAD_BUTTON_WEST => Some(PcGamepadAction::Backspace),
        SDL_GAMEPAD_BUTTON_NORTH => Some(PcGamepadAction::Space),
        SDL_GAMEPAD_BUTTON_LEFT_SHOULDER => Some(PcGamepadAction::ToggleShift),
        SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER => Some(PcGamepadAction::SwitchLayout),
        SDL_GAMEPAD_BUTTON_START => Some(PcGamepadAction::Enter),
        SDL_GAMEPAD_BUTTON_BACK => Some(PcGamepadAction::ChooseKeys),
        _ => None,
    }
}

fn pc_keyboard_repeat_key(action: ui::pc_keyboard::PcGamepadAction) -> Option<egui::Key> {
    use ui::pc_keyboard::PcGamepadAction;
    match action {
        PcGamepadAction::Up => Some(egui::Key::ArrowUp),
        PcGamepadAction::Down => Some(egui::Key::ArrowDown),
        PcGamepadAction::Left => Some(egui::Key::ArrowLeft),
        PcGamepadAction::Right => Some(egui::Key::ArrowRight),
        _ => None,
    }
}

/// Every command but an assistant's, which [`App::poll_mcp_bridge_idle`] answers itself.
fn dispatch_idle_mcp_command(bridge: &mcp_bridge::McpBridge, cmd: mcp_bridge::BridgeCommand) {
    use mcp_bridge::{BridgeCommand, OutgoingResponse};
    use nightjar_core::http::native_api::mcp_ipc::{McpErrorCode, McpIpcResponse, McpResult};
    match cmd {
        BridgeCommand::ReleaseHeld(_) | BridgeCommand::Assist { .. } => {}
        BridgeCommand::SessionStatus { id, reply } => {
            let status = bridge.build_session_status(
                false,
                "idle",
                None,
                mcp_bridge::McpBridge::idle_geometry(),
                (0, 0),
            );
            let _ = reply.send(OutgoingResponse::plain(McpIpcResponse::ok(
                id,
                McpResult::SessionStatus(status),
            )));
        }
        BridgeCommand::CaptureFrame(cap) => {
            let _ = cap.reply.send(OutgoingResponse::plain(McpIpcResponse::err(
                cap.id,
                McpErrorCode::NoSession,
                "no active streaming session",
            )));
        }
        BridgeCommand::MouseAction { id, reply, .. }
        | BridgeCommand::KeyboardType { id, reply, .. }
        | BridgeCommand::KeyboardHotkey { id, reply, .. }
        | BridgeCommand::ClipboardGet { id, reply, .. }
        | BridgeCommand::ClipboardSet { id, reply, .. } => {
            let _ = reply.send(OutgoingResponse::plain(McpIpcResponse::err(
                id,
                McpErrorCode::NoSession,
                "no active streaming session",
            )));
        }
        BridgeCommand::DevTelemetry { id, reply } => {
            let _ = reply.send(OutgoingResponse::plain(
                mcp_bridge::McpBridge::no_session_telemetry(id),
            ));
        }
        BridgeCommand::DevWatchdogs { id, reply } => {
            let report = bridge.build_watchdog_report((0, 0));
            let _ = reply.send(OutgoingResponse::plain(McpIpcResponse::ok(
                id,
                McpResult::DevWatchdogs(report),
            )));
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

/// Why an HDR stream straight to the display has no HDR output: `work` is what in its settings
/// needs the GPU renderer (`kms_renderer_work`), `planes` whether it goes on video planes, which
/// show HDR where the display takes it.
pub(crate) fn kms_no_hdr(work: Option<&'static str>, planes: bool) -> String {
    match work {
        Some(work) => trf(
            "{} needs the GPU renderer, which has no HDR output here.",
            &[&tr(work)],
        ),
        None if planes => tr("HDR10 is not available on this display.").to_owned(),
        None => tr("HDR is unavailable on this display with the current renderer.").to_owned(),
    }
}

/// With warnings hidden, keep only the lines about losing HDR, the chosen 4:4:4 or the chosen
/// PyroWave codec (`lost`). They are already in the full list when warnings are visible.
pub(crate) fn stream_start_toast(
    hide_warnings: bool,
    warning: Option<&str>,
    color: Option<&str>,
    pad: Option<String>,
    keys: bool,
    lost: [Option<&str>; 3],
) -> Option<String> {
    let text = if hide_warnings {
        lost.into_iter().flatten().collect::<Vec<_>>().join("\n")
    } else {
        start_toast(warning, color, pad, keys)
    };
    (!text.is_empty()).then_some(text)
}

/// Optional stream-start host update toast; suppressed by default while the Control Center
/// quietly keeps `host_update_version` available.
pub(crate) fn host_update_start_toast(
    hide_warnings: bool,
    version: Option<&str>,
) -> Option<String> {
    if hide_warnings {
        return None;
    }
    version.map(|version| {
        trf(
            "Rubylight {} is available. Open the Control Center or the PC card to update.",
            &[&version],
        )
    })
}

/// The toast a stream starts with: a network warning, the PyroWave fallback and what became of
/// 4:4:4 and 10-bit SDR, else the way to the Control Center: `pad`, the controller's
/// ([`pad_menu_hint`], under gamescope and on an Apple TV), or the stream hotkeys where `keys`
/// (a keyboard in hand, `InputSource::names_keys`); else nothing.
pub(crate) fn start_toast(
    warning: Option<&str>,
    color: Option<&str>,
    pad: Option<String>,
    keys: bool,
) -> String {
    let lines: Vec<&str> = warning.into_iter().chain(color).collect();
    if !lines.is_empty() {
        lines.join("\n")
    } else {
        pad.or_else(|| keys.then(controls_hint)).unwrap_or_default()
    }
}

/// How to get to the Control Center and out of the game, with the buttons or keys that open it, and
/// with the Siri Remote. "Menu", as someone in their first game calls it.
const MENU_HINT: &str = strings::en("Press {} for the menu or to leave");
const REMOTE_MENU_HINT: &str =
    strings::en("Press Play/Pause on the remote for the menu or to leave");

/// How a finger opens the Control Center: the tap set to it, or the round button where the system
/// keeps such taps (`kept`) or the player has it on (`button`).
pub(crate) fn finger_menu_hint(
    taps: nightjar_policy::finger_taps::TapActions,
    kept: bool,
    button: bool,
) -> Option<&'static str> {
    use nightjar_policy::touch_modes::FingerTapAction::ControlCenter;
    if button || (kept && taps.opens_control_center()) {
        Some(tr("Tap the round button for the menu or to leave"))
    } else if taps.three == ControlCenter {
        Some(tr("Tap with three fingers for the menu or to leave"))
    } else if taps.four == ControlCenter {
        Some(tr("Tap with four fingers for the menu or to leave"))
    } else {
        None
    }
}

/// [`pad_menu_hint`] in the names of a controller of `style`.
fn styled_pad_menu_hint(
    style: crate::glyphs::Style,
    menu: crate::config::GamepadMenuCombo,
    quit: crate::config::GamepadQuitCombo,
) -> Option<String> {
    // Start+Back as a PlayStation or Switch controller names them (Options+Share).
    let start_back = (style != crate::glyphs::Style::Xbox)
        .then(|| style.chord(&[style.start(), style.select()]));
    pad_menu_hint(menu, quit, start_back, |combo| style.quit_combo(combo))
}

/// The stream hotkey that opens the controls, as it is bound.
fn controls_key_hint() -> Option<String> {
    shortcuts::chord_for(Scope::Stream, Action::StreamControls)
        .map(|chord| trf("{} opens controls", &[&chord.text()]))
}

/// Under gamescope, where the controller is the input and Steam keeps the Guide button, the
/// start toast names the chosen "Buttons to show/hide the Control Center" (`name`, as the controller
/// names its buttons; `start_back`, Start+Back in the names of a controller that is no Xbox's);
/// None when it is Unset (the hotkeys then), or the same as the quit combo.
pub(crate) fn pad_menu_hint(
    menu: crate::config::GamepadMenuCombo,
    quit: crate::config::GamepadQuitCombo,
    start_back: Option<String>,
    name: impl Fn(crate::config::GamepadQuitCombo) -> String,
) -> Option<String> {
    use crate::config::GamepadMenuCombo;
    match (menu, menu.quit()) {
        (GamepadMenuCombo::Unset, _) => None,
        (_, None) => Some(trf(
            MENU_HINT,
            &[&start_back.as_deref().unwrap_or("Start+Back")],
        )),
        (_, Some(combo)) if combo == quit => None,
        (_, Some(combo)) => Some(trf(MENU_HINT, &[&name(combo)])),
    }
}

/// The stream hotkeys that open the controls, disconnect and release input, as they are bound.
fn controls_hint() -> String {
    use shortcuts::{Chord, chord_for};
    let keys = |action| chord_for(Scope::Stream, action).map(Chord::text);
    let parts = [
        controls_key_hint(),
        keys(Action::Disconnect).map(|k| trf("{} leaves the stream", &[&k])),
        keys(Action::Capture).map(|k| trf("{} frees the mouse", &[&k])),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod pc_keyboard_routing_tests {
    use super::*;
    use ui::pc_keyboard::PcGamepadAction;

    #[test]
    fn gamepad_buttons_map_cleanly_for_xbox_and_swapped_nintendo_layouts() {
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_DPAD_UP, false),
            Some(PcGamepadAction::Up)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_DPAD_DOWN, false),
            Some(PcGamepadAction::Down)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_DPAD_LEFT, false),
            Some(PcGamepadAction::Left)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_DPAD_RIGHT, false),
            Some(PcGamepadAction::Right)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_SOUTH, false),
            Some(PcGamepadAction::PressFocused)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_EAST, false),
            Some(PcGamepadAction::Close)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_SOUTH, true),
            Some(PcGamepadAction::Close)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_EAST, true),
            Some(PcGamepadAction::PressFocused)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_WEST, false),
            Some(PcGamepadAction::Backspace)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_NORTH, false),
            Some(PcGamepadAction::Space)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_LEFT_SHOULDER, false),
            Some(PcGamepadAction::ToggleShift)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER, false),
            Some(PcGamepadAction::SwitchLayout)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_START, false),
            Some(PcGamepadAction::Enter)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_BACK, false),
            Some(PcGamepadAction::ChooseKeys)
        );
        assert_eq!(
            pc_keyboard_gamepad_button(SDL_GAMEPAD_BUTTON_GUIDE, false),
            None
        );
    }

    /// The new stream of a reconnect is built from the plan of the start, with what the player chose
    /// in the stream laid over it (`Streaming::reconnect_plan`).
    #[test]
    fn hidden_keys_stay_hidden_after_a_reconnect_and_the_next_choice_keeps_them() {
        use ui::pc_keyboard::{KeyGroups, PcKeyboardState};
        let press = |kb: &mut PcKeyboardState, right: usize| {
            let mut out = Vec::new();
            kb.handle_gamepad_action(PcGamepadAction::ChooseKeys, &mut out);
            for _ in 0..right {
                kb.handle_gamepad_action(PcGamepadAction::Right, &mut out);
            }
            kb.handle_gamepad_action(PcGamepadAction::PressFocused, &mut out);
            kb.handle_gamepad_action(PcGamepadAction::ChooseKeys, &mut out);
        };
        let open = |settings: &config::Settings| {
            let mut kb = PcKeyboardState::default();
            kb.set_shown(KeyGroups::from_settings(settings), &mut Vec::new());
            kb.open(false);
            kb
        };
        let plan = config::Settings::default();
        let (mut saved, mut stream) = (plan.clone(), plan.clone());

        // The function keys go in the first stream.
        let mut kb = open(&stream);
        press(&mut kb, 0);
        let hidden = kb.take_shown_change().expect("a choice to save");
        hidden.store(&mut saved);
        hidden.store(&mut stream);
        assert!(!saved.pc_keyboard_function_keys);

        // The reconnect.
        let mut again = plan;
        stream::MenuSettings::of(&stream).apply(&mut again);
        let mut kb = open(&again);
        assert_eq!(kb.take_shown_change(), None, "opening saves nothing");
        assert_eq!(KeyGroups::from_settings(&again), hidden);
        assert_eq!(KeyGroups::from_settings(&saved), hidden);

        // Hiding the navigation keys as well leaves the function keys hidden.
        press(&mut kb, 2);
        kb.take_shown_change()
            .expect("a choice to save")
            .store(&mut saved);
        assert_eq!(
            KeyGroups::from_settings(&saved),
            KeyGroups {
                function: false,
                numbers: true,
                navigation: false,
            }
        );
    }

    #[test]
    fn mac_window_exit_reaches_the_stream_before_the_overlays() {
        shortcuts::isolate_thread_hotkeys_for_test();
        let held = SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LALT.0 | SDL_KMOD_LSHIFT.0);
        assert_eq!(
            shortcuts_runtime::key_action(Scope::Stream, SDL_SCANCODE_X, held),
            Some(Action::Fullscreen)
        );
        assert_eq!(
            shortcuts_runtime::key_action(Scope::Stream, SDL_SCANCODE_Q, held),
            Some(Action::Disconnect)
        );
        let source = include_str!("session.rs");
        let dispatch = &source[source.find("pub(super) fn dispatch_stream_event(").unwrap()..];
        let before_overlays = &dispatch[..dispatch.find("self.split_selector_event(").unwrap()];
        let exit = &before_overlays[before_overlays
            .find("key_action == Some(Action::Disconnect)")
            .unwrap()..];
        assert!(exit.contains("key_action == Some(Action::Fullscreen)"));
        assert!(before_overlays.contains("!repeat") && exit.contains("SDL_WINDOW_FULLSCREEN"));
        assert!(exit.contains("pc_keyboard.release_modifiers("));
        assert!(exit.contains("streaming.handle(") && exit.contains("direct_motion.dispatched("));
    }

    #[test]
    fn desktop_pc_keyboard_hotkey_resolves_to_action_pc_keyboard() {
        shortcuts::isolate_thread_hotkeys_for_test();
        let ctrl_alt_shift = SDL_Keymod(SDL_KMOD_LCTRL.0 | SDL_KMOD_LALT.0 | SDL_KMOD_LSHIFT.0);
        assert_eq!(
            shortcuts_runtime::key_action(Scope::Stream, SDL_SCANCODE_K, ctrl_alt_shift),
            Some(Action::PcKeyboard)
        );
        assert_eq!(
            shortcuts_runtime::key_action(Scope::Stream, SDL_SCANCODE_K, SDL_KMOD_NONE),
            None
        );
    }

    #[test]
    fn agent_banner_pointer_routing_captures_full_click_sequence_and_suppresses_remote_stream() {
        use overlay::{AgentBannerMouseEvent, AgentBannerPointerRouting};

        let mut ov = overlay::StreamOverlay::default();
        let rect = egui::Rect::from_min_size(egui::pos2(300.0, 12.0), egui::vec2(420.0, 44.0));
        ov.agent_banner_rect = Some(rect);
        let inside = rect.center();
        let outside = egui::pos2(80.0, 400.0);

        // Hover over banner consumes locally so remote cursor/human_input_epoch are untouched.
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::Motion {
                pos: inside,
                buttons_down: false,
            }),
            AgentBannerPointerRouting::ConsumeLocally
        );
        assert!(!ov.agent_banner_pointer_active);

        // Press inside banner starts a captured sequence; dragging outside and releasing outside
        // STILL consumes the entire press-to-release sequence locally (never reaches remote stream!).
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::ButtonDown {
                pos: inside,
                button: SDL_BUTTON_LEFT as u8,
            }),
            AgentBannerPointerRouting::ConsumeLocally
        );
        assert!(ov.agent_banner_pointer_active);
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::Motion {
                pos: outside,
                buttons_down: true,
            }),
            AgentBannerPointerRouting::ConsumeLocally
        );
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::Wheel { pos: outside }),
            AgentBannerPointerRouting::ConsumeLocally
        );
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::ButtonUp {
                pos: outside,
                button: SDL_BUTTON_LEFT as u8,
            }),
            AgentBannerPointerRouting::ConsumeLocally
        );
        assert!(!ov.agent_banner_pointer_active);

        // Subsequent click outside the banner passes cleanly to the stream.
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::ButtonDown {
                pos: outside,
                button: SDL_BUTTON_LEFT as u8,
            }),
            AgentBannerPointerRouting::PassToStream
        );

        // External drag started on the remote stream crossing over the banner must NOT be stolen.
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::Motion {
                pos: inside,
                buttons_down: true,
            }),
            AgentBannerPointerRouting::PassToStream
        );
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::ButtonUp {
                pos: inside,
                button: SDL_BUTTON_LEFT as u8,
            }),
            AgentBannerPointerRouting::PassToStream
        );

        // Hovering banner then moving off clears egui hover once and passes through.
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::Motion {
                pos: inside,
                buttons_down: false,
            }),
            AgentBannerPointerRouting::ConsumeLocally
        );
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::Motion {
                pos: outside,
                buttons_down: false,
            }),
            AgentBannerPointerRouting::PassToStreamAndClearHover
        );
        assert_eq!(
            ov.route_agent_banner_mouse(AgentBannerMouseEvent::Motion {
                pos: outside,
                buttons_down: false,
            }),
            AgentBannerPointerRouting::PassToStream
        );
    }

    #[test]
    fn approving_or_resetting_via_banner_drains_prior_human_epoch_without_immediate_takeover() {
        use nightjar_core::http::native_api::mcp_ipc::{
            AgentControlAction, AgentGuardConfig, AgentState, IPC_PROTOCOL_VERSION, McpIpcRequest,
            McpOp, McpProfile,
        };
        use std::sync::Arc;

        let wake: crate::hosts::Waker = Arc::new(|| {});
        let bridge = mcp_bridge::McpBridge::new_for_test(
            AgentGuardConfig {
                enabled: true,
                require_session_approval: true,
                human_takeover_cooldown_ms: 5_000,
                ..AgentGuardConfig::default()
            },
            wake,
        );

        // Agent requests control -> AwaitingApproval.
        let req = bridge.dispatch_ipc_for_test(McpIpcRequest {
            id: 1,
            version: IPC_PROTOCOL_VERSION,
            profile: McpProfile::ComputerUse,
            op: McpOp::AgentControl {
                action: AgentControlAction::RequestControl,
                reason: Some("test".to_owned()),
                limit: None,
            },
        });
        assert!(req.ok);
        assert_eq!(bridge.hud_snapshot().state, AgentState::AwaitingApproval);

        // User moved the mouse across the stream window toward the top-center banner (advancing
        // `human_input_epoch` from 0 -> 7), then clicked "Approve session" (which is consumed
        // locally by `route_agent_banner_mouse` and does NOT advance `human_input_epoch`).
        let outcome = apply_mcp_bridge_controls(
            &bridge,
            false,
            Some(ui::stream_hud::AgentBannerAction::Approve),
            7,
        );
        assert!(outcome.needs_redraw);
        assert!(!outcome.raise_keys);
        assert_eq!(
            bridge.hud_snapshot().state,
            AgentState::Active,
            "clicking Approve after moving cursor to banner must activate without immediate takeover"
        );

        // Next poll with the same epoch (7) MUST keep the newly approved lease Active!
        let next = apply_mcp_bridge_controls(&bridge, false, None, 7);
        assert!(!next.raise_keys);
        assert_eq!(bridge.hud_snapshot().state, AgentState::Active);

        // Genuine new physical human input (epoch 8) after approval immediately preempts.
        let preempt = apply_mcp_bridge_controls(&bridge, false, None, 8);
        assert!(preempt.raise_keys);
        assert_eq!(bridge.hud_snapshot().state, AgentState::HumanPaused);

        // Kill switch followed by mouse movement (epoch 12) and Reset banner click drains epoch 12
        // before resetting, leaving state Idle cleanly.
        let _ = apply_mcp_bridge_controls(
            &bridge,
            false,
            Some(ui::stream_hud::AgentBannerAction::TakeOver),
            8,
        );
        assert_eq!(bridge.hud_snapshot().state, AgentState::Killed);

        let reset = apply_mcp_bridge_controls(
            &bridge,
            false,
            Some(ui::stream_hud::AgentBannerAction::Reset),
            12,
        );
        assert!(reset.needs_redraw);
        assert_eq!(bridge.hud_snapshot().state, AgentState::Idle);
    }

    #[test]
    fn auto_opened_virtual_keyboard_dismisses_on_physical_typing_while_manual_stays_open() {
        let mut kb = ui::pc_keyboard::PcKeyboardState::default();

        // Auto-opened by host text field: physical key-down dismisses VK and forwards first key.
        kb.open(true);
        assert!(kb.visible && kb.auto_opened);
        assert_eq!(
            pc_keyboard_keydown_decision(kb.auto_opened, SDL_SCANCODE_A, false),
            PcKeyboardKeyDownDecision::DismissAutoAndForwardToStream
        );
        assert_eq!(
            pc_keyboard_keydown_decision(kb.auto_opened, SDL_SCANCODE_ESCAPE, false),
            PcKeyboardKeyDownDecision::DismissAutoAndForwardToStream
        );
        let mut released = Vec::new();
        kb.close(&mut released);
        assert!(!kb.visible && !kb.auto_opened);

        // Manually opened by Control Center or Ctrl+Alt+Shift+K: physical typing stays consumed
        // in keyboard focus until explicitly dismissed with Esc / B / Close / shortcut.
        kb.open(false);
        assert!(kb.visible && !kb.auto_opened);
        assert_eq!(
            pc_keyboard_keydown_decision(kb.auto_opened, SDL_SCANCODE_A, false),
            PcKeyboardKeyDownDecision::ConsumeInKeyboard
        );
        assert_eq!(
            pc_keyboard_keydown_decision(kb.auto_opened, SDL_SCANCODE_ESCAPE, true),
            PcKeyboardKeyDownDecision::ConsumeInKeyboard,
            "held Escape repeat must not close manually opened keyboard twice"
        );
        assert_eq!(
            pc_keyboard_keydown_decision(kb.auto_opened, SDL_SCANCODE_ESCAPE, false),
            PcKeyboardKeyDownDecision::CloseManuallyAndConsume
        );
    }

    #[test]
    fn virtual_keyboard_capture_policy_preserves_prior_capture_and_keeps_vk_uncaptured_after_menu()
    {
        // Case 1: Stream was captured before VK opened -> closing VK restores capture.
        assert!(virtual_keyboard_capture_target(
            false,
            false,
            false,
            Some(true)
        ));

        // Case 2: User had already released mouse capture before VK opened -> closing VK
        // (manually or on text-field auto-close) MUST keep capture released!
        assert!(!virtual_keyboard_capture_target(
            false,
            false,
            false,
            Some(false)
        ));
        assert!(!virtual_keyboard_capture_target(false, false, false, None));

        // Case 3: Control Center closes while VK stays open -> capture stays off in BOTH
        // relative and absolute mouse modes (policy is independent of `streaming.absolute`).
        assert!(!virtual_keyboard_capture_target(
            true,
            false,
            false,
            Some(true)
        ));
        assert!(!virtual_keyboard_capture_target(
            true,
            false,
            false,
            Some(false)
        ));

        // Control Center or launch curtain still open -> never captures even on VK close.
        assert!(!virtual_keyboard_capture_target(
            false,
            true,
            false,
            Some(true)
        ));
        assert!(!virtual_keyboard_capture_target(
            false,
            false,
            true,
            Some(true)
        ));
    }

    fn test_scale_1280x720() -> Scale {
        Scale {
            pixels_per_point: 1.0,
            density: 1.0,
            size: egui::vec2(1280.0, 720.0),
        }
    }

    fn pump_banner_frame(
        gui: &mut Gui,
        overlay: &mut overlay::StreamOverlay,
        time: f64,
    ) -> Option<ui::stream_hud::AgentBannerAction> {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 720.0));
        let events = gui.take_events();
        let mut emitted = None;
        let mut out = gui.ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                screen_rect: Some(screen),
                events,
                ..Default::default()
            },
            |ui| {
                if let Some(hud) = overlay.agent_hud.as_ref() {
                    let (action, rect) = ui::stream_hud::agent_banner_with_rect(
                        ui.ctx(),
                        hud,
                        &mut overlay.agent_feed_open,
                        12.0,
                    );
                    overlay.agent_banner_rect = rect;
                    emitted = action;
                }
            },
        );
        out.textures_delta.clear();
        emitted
    }

    fn make_touch_event(
        kind: SDL_EventType,
        finger_id: u64,
        x_norm: f32,
        y_norm: f32,
    ) -> SDL_Event {
        // SAFETY: `SDL_Event` is a plain C union; zero-initializing and filling `tfinger` is sound.
        let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
        ev.tfinger.r#type = kind;
        ev.tfinger.touchID = SDL_TouchID(1);
        ev.tfinger.fingerID = SDL_FingerID(finger_id);
        ev.tfinger.x = x_norm;
        ev.tfinger.y = y_norm;
        ev.tfinger.pressure = 1.0;
        ev
    }

    fn make_mouse_event(
        kind: SDL_EventType,
        which: SDL_MouseID,
        x: f32,
        y: f32,
        button: u8,
        down: bool,
        buttons_mask: u32,
    ) -> SDL_Event {
        // SAFETY: `SDL_Event` is a plain C union; zero-initializing and filling the matching variant is sound.
        let mut ev: SDL_Event = unsafe { std::mem::zeroed() };
        match kind {
            SDL_EVENT_MOUSE_MOTION => {
                ev.motion.r#type = kind;
                ev.motion.which = which;
                ev.motion.x = x;
                ev.motion.y = y;
                ev.motion.state = SDL_MouseButtonFlags(buttons_mask);
            }
            SDL_EVENT_MOUSE_BUTTON_DOWN | SDL_EVENT_MOUSE_BUTTON_UP => {
                ev.button.r#type = kind;
                ev.button.which = which;
                ev.button.x = x;
                ev.button.y = y;
                ev.button.button = button;
                ev.button.down = down;
            }
            SDL_EVENT_MOUSE_WHEEL => {
                ev.wheel.r#type = kind;
                ev.wheel.which = which;
                ev.wheel.mouse_x = x;
                ev.wheel.mouse_y = y;
                ev.wheel.y = 1.0;
            }
            _ => unreachable!(),
        }
        ev
    }

    fn test_agent_hud(
        state: nightjar_core::http::native_api::mcp_ipc::AgentState,
    ) -> nightjar_core::http::native_api::mcp_ipc::AgentHudSnapshot {
        use nightjar_core::http::native_api::mcp_ipc::{AgentHudSnapshot, AgentState};
        AgentHudSnapshot {
            enabled: true,
            active: state == AgentState::Active,
            paused: state == AgentState::HumanPaused,
            state,
            takeover_hotkey: "Ctrl+Alt+Esc".to_owned(),
            cooldown_remaining_ms: 0,
            recent_actions: Vec::new(),
        }
    }

    #[test]
    fn agent_banner_touch_sequence_is_consumed_locally_and_never_forwarded_to_stream() {
        use nightjar_core::http::native_api::mcp_ipc::AgentState;

        let mut gui = Gui::new();
        let mut ov = overlay::StreamOverlay::default();
        ov.agent_hud = Some(test_agent_hud(AgentState::AwaitingApproval));
        let scale = test_scale_1280x720();
        for t in [1.0, 1.05, 1.1] {
            let _ = pump_banner_frame(&mut gui, &mut ov, t);
        }
        let banner_rect = ov.agent_banner_rect.expect("approval banner rect rendered");
        let approve_center = gui
            .ctx
            .read_response(egui::Id::unique("agent-banner-approve"))
            .expect("Approve button rendered")
            .rect
            .center();
        assert!(banner_rect.contains(approve_center));

        let mut needs_redraw = false;
        let norm_x = approve_center.x / scale.size.x;
        let norm_y = approve_center.y / scale.size.y;

        // Real SDL3 touch-down also emits synthetic `SDL_TOUCH_MOUSEID` mouse events:
        // verify they are swallowed so egui is not double-clicked and nothing reaches the stream.
        let synth_down = make_mouse_event(
            SDL_EVENT_MOUSE_BUTTON_DOWN,
            SDL_TOUCH_MOUSEID,
            approve_center.x,
            approve_center.y,
            SDL_BUTTON_LEFT as u8,
            true,
            1,
        );
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &synth_down,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));

        // Finger 1 taps Approve inside `agent_banner_rect` (even when mouse capture is relative!).
        let f1_down = make_touch_event(SDL_EVENT_FINGER_DOWN, 1, norm_x, norm_y);
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &f1_down,
            scale,
            true,
            true,
            &mut needs_redraw,
        ));
        assert!(ov.agent_banner_any_pointer_active());
        assert_eq!(pump_banner_frame(&mut gui, &mut ov, 1.15), None);

        // Secondary finger 2 touching inside banner is also swallowed locally without leaking.
        let f2_down = make_touch_event(SDL_EVENT_FINGER_DOWN, 2, norm_x, norm_y);
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &f2_down,
            scale,
            true,
            true,
            &mut needs_redraw,
        ));

        // External finger 3 starting OUTSIDE banner passes straight to the remote stream!
        let f3_down = make_touch_event(SDL_EVENT_FINGER_DOWN, 3, 0.1, 0.8);
        assert!(!route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &f3_down,
            scale,
            true,
            true,
            &mut needs_redraw,
        ));
        // External finger 3 dragging over the banner MUST NOT be stolen mid-stroke.
        let f3_over = make_touch_event(SDL_EVENT_FINGER_MOTION, 3, norm_x, norm_y);
        assert!(!route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &f3_over,
            scale,
            true,
            true,
            &mut needs_redraw,
        ));

        // Finger 1 moves slightly and lifts on Approve -> triggers Approve action locally!
        let synth_up = make_mouse_event(
            SDL_EVENT_MOUSE_BUTTON_UP,
            SDL_TOUCH_MOUSEID,
            approve_center.x,
            approve_center.y,
            SDL_BUTTON_LEFT as u8,
            false,
            0,
        );
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &synth_up,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
        let f1_up = make_touch_event(SDL_EVENT_FINGER_UP, 1, norm_x, norm_y);
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &f1_up,
            scale,
            true,
            true,
            &mut needs_redraw,
        ));
        assert_eq!(
            pump_banner_frame(&mut gui, &mut ov, 1.2),
            Some(ui::stream_hud::AgentBannerAction::Approve),
            "tapping Approve on touchscreen must trigger Approve locally"
        );

        // Finger 2 drags outside banner and lifts -> STILL consumed locally, never leaks!
        let f2_move_out = make_touch_event(SDL_EVENT_FINGER_MOTION, 2, 0.1, 0.9);
        let f2_up_out = make_touch_event(SDL_EVENT_FINGER_UP, 2, 0.1, 0.9);
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &f2_move_out,
            scale,
            true,
            true,
            &mut needs_redraw,
        ));
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &f2_up_out,
            scale,
            true,
            true,
            &mut needs_redraw,
        ));
        assert!(!ov.agent_banner_any_pointer_active());
    }

    #[test]
    fn agent_banner_pen_sequence_is_consumed_locally_and_never_forwarded_to_stream() {
        use nightjar_core::http::native_api::mcp_ipc::AgentState;

        let mut gui = Gui::new();
        let mut ov = overlay::StreamOverlay::default();
        ov.agent_hud = Some(test_agent_hud(AgentState::Active));
        let scale = test_scale_1280x720();
        for t in [1.0, 1.05, 1.1] {
            let _ = pump_banner_frame(&mut gui, &mut ov, t);
        }
        let takeover_center = gui
            .ctx
            .read_response(egui::Id::unique("agent-banner-takeover"))
            .expect("Take over button rendered")
            .rect
            .center();

        let mut needs_redraw = false;

        // Pen hover over banner consumes locally (never forwards to remote pen stream).
        // SAFETY: zero-initializing `SDL_Event` and populating pen fields is sound.
        let mut hover: SDL_Event = unsafe { std::mem::zeroed() };
        hover.pmotion.r#type = SDL_EVENT_PEN_MOTION;
        hover.pmotion.which = SDL_PenID(7);
        hover.pmotion.x = takeover_center.x;
        hover.pmotion.y = takeover_center.y;
        hover.pmotion.pen_state = SDL_PenInputFlags(0);
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &hover,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));

        // Synthetic SDL pen-mouse down on banner is swallowed cleanly.
        let synth_pen_down = make_mouse_event(
            SDL_EVENT_MOUSE_BUTTON_DOWN,
            SDL_PEN_MOUSEID,
            takeover_center.x,
            takeover_center.y,
            SDL_BUTTON_LEFT as u8,
            true,
            1,
        );
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &synth_pen_down,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));

        // Pen tip down on Take over button starts banner-owned stroke.
        let mut down: SDL_Event = unsafe { std::mem::zeroed() };
        down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
        down.ptouch.which = SDL_PenID(7);
        down.ptouch.x = takeover_center.x;
        down.ptouch.y = takeover_center.y;
        down.ptouch.pen_state = SDL_PEN_INPUT_DOWN;
        down.ptouch.down = true;
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &down,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
        assert!(ov.agent_banner_any_pointer_active());
        assert_eq!(pump_banner_frame(&mut gui, &mut ov, 1.15), None);

        // Pressure axis and barrel button events during banner stroke are swallowed locally.
        let mut axis: SDL_Event = unsafe { std::mem::zeroed() };
        axis.paxis.r#type = SDL_EVENT_PEN_AXIS;
        axis.paxis.which = SDL_PenID(7);
        axis.paxis.x = 100.0;
        axis.paxis.y = 500.0;
        axis.paxis.pen_state = SDL_PEN_INPUT_DOWN;
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &axis,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));

        let mut btn_down: SDL_Event = unsafe { std::mem::zeroed() };
        btn_down.pbutton.r#type = SDL_EVENT_PEN_BUTTON_DOWN;
        btn_down.pbutton.which = SDL_PenID(7);
        btn_down.pbutton.x = 100.0;
        btn_down.pbutton.y = 500.0;
        btn_down.pbutton.button = 1;
        btn_down.pbutton.down = true;
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &btn_down,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));

        let mut btn_up = btn_down;
        btn_up.pbutton.r#type = SDL_EVENT_PEN_BUTTON_UP;
        btn_up.pbutton.down = false;
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &btn_up,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));

        // Pen tip up on Take over button fires TakeOver locally and clears stroke ownership.
        let synth_pen_up = make_mouse_event(
            SDL_EVENT_MOUSE_BUTTON_UP,
            SDL_PEN_MOUSEID,
            takeover_center.x,
            takeover_center.y,
            SDL_BUTTON_LEFT as u8,
            false,
            0,
        );
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &synth_pen_up,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
        let mut up: SDL_Event = unsafe { std::mem::zeroed() };
        up.ptouch.r#type = SDL_EVENT_PEN_UP;
        up.ptouch.which = SDL_PenID(7);
        up.ptouch.x = takeover_center.x;
        up.ptouch.y = takeover_center.y;
        up.ptouch.pen_state = SDL_PenInputFlags(0);
        up.ptouch.down = false;
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &up,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
        assert!(!ov.agent_banner_any_pointer_active());
        assert_eq!(
            pump_banner_frame(&mut gui, &mut ov, 1.2),
            Some(ui::stream_hud::AgentBannerAction::TakeOver),
            "stylus tap on Take over button must trigger TakeOver locally"
        );

        // External pen stroke starting outside banner passes straight to remote stream!
        let mut ext_down: SDL_Event = unsafe { std::mem::zeroed() };
        ext_down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
        ext_down.ptouch.which = SDL_PenID(9);
        ext_down.ptouch.x = 120.0;
        ext_down.ptouch.y = 480.0;
        ext_down.ptouch.pen_state = SDL_PEN_INPUT_DOWN;
        ext_down.ptouch.down = true;
        assert!(!route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &ext_down,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
        // Dragging that external pen stroke across the banner must NOT steal it mid-stroke.
        let mut ext_drag: SDL_Event = unsafe { std::mem::zeroed() };
        ext_drag.pmotion.r#type = SDL_EVENT_PEN_MOTION;
        ext_drag.pmotion.which = SDL_PenID(9);
        ext_drag.pmotion.x = takeover_center.x;
        ext_drag.pmotion.y = takeover_center.y;
        ext_drag.pmotion.pen_state = SDL_PEN_INPUT_DOWN;
        assert!(!route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &ext_drag,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));

        // Standalone hover barrel-button press over banner -> move outside while holding ->
        // axis outside -> tip down/up outside -> button up: ALL must be consumed locally so
        // held barrel button state never leaks through pen motion/axis into touch.rs!
        let mut hover_btn_down: SDL_Event = unsafe { std::mem::zeroed() };
        hover_btn_down.pbutton.r#type = SDL_EVENT_PEN_BUTTON_DOWN;
        hover_btn_down.pbutton.which = SDL_PenID(11);
        hover_btn_down.pbutton.x = takeover_center.x;
        hover_btn_down.pbutton.y = takeover_center.y;
        hover_btn_down.pbutton.button = 1;
        hover_btn_down.pbutton.down = true;
        hover_btn_down.pbutton.pen_state = SDL_PEN_INPUT_BUTTON_1;
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &hover_btn_down,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
        assert!(ov.agent_banner_any_pointer_active());

        let mut hover_move_out: SDL_Event = unsafe { std::mem::zeroed() };
        hover_move_out.pmotion.r#type = SDL_EVENT_PEN_MOTION;
        hover_move_out.pmotion.which = SDL_PenID(11);
        hover_move_out.pmotion.x = 120.0;
        hover_move_out.pmotion.y = 500.0;
        hover_move_out.pmotion.pen_state = SDL_PEN_INPUT_BUTTON_1;
        assert!(
            route_stream_event_to_agent_banner(
                &mut ov,
                &mut gui,
                &hover_move_out,
                scale,
                true,
                false,
                &mut needs_redraw,
            ),
            "pen motion outside banner while holding a banner-started barrel button must stay consumed locally"
        );

        let mut hover_axis_out: SDL_Event = unsafe { std::mem::zeroed() };
        hover_axis_out.paxis.r#type = SDL_EVENT_PEN_AXIS;
        hover_axis_out.paxis.which = SDL_PenID(11);
        hover_axis_out.paxis.x = 120.0;
        hover_axis_out.paxis.y = 500.0;
        hover_axis_out.paxis.pen_state = SDL_PEN_INPUT_BUTTON_1;
        assert!(
            route_stream_event_to_agent_banner(
                &mut ov,
                &mut gui,
                &hover_axis_out,
                scale,
                true,
                false,
                &mut needs_redraw,
            ),
            "pen axis outside banner while holding a banner-started barrel button must stay consumed locally"
        );

        let mut hover_tip_down_out: SDL_Event = unsafe { std::mem::zeroed() };
        hover_tip_down_out.ptouch.r#type = SDL_EVENT_PEN_DOWN;
        hover_tip_down_out.ptouch.which = SDL_PenID(11);
        hover_tip_down_out.ptouch.x = 120.0;
        hover_tip_down_out.ptouch.y = 500.0;
        hover_tip_down_out.ptouch.pen_state =
            SDL_PenInputFlags(SDL_PEN_INPUT_DOWN.0 | SDL_PEN_INPUT_BUTTON_1.0);
        hover_tip_down_out.ptouch.down = true;
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &hover_tip_down_out,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
        let mut hover_tip_up_out = hover_tip_down_out;
        hover_tip_up_out.ptouch.r#type = SDL_EVENT_PEN_UP;
        hover_tip_up_out.ptouch.down = false;
        hover_tip_up_out.ptouch.pen_state = SDL_PEN_INPUT_BUTTON_1;
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &hover_tip_up_out,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));

        let mut hover_btn_up = hover_btn_down;
        hover_btn_up.pbutton.r#type = SDL_EVENT_PEN_BUTTON_UP;
        hover_btn_up.pbutton.x = 120.0;
        hover_btn_up.pbutton.y = 500.0;
        hover_btn_up.pbutton.down = false;
        hover_btn_up.pbutton.pen_state = SDL_PenInputFlags(0);

        // Pressing a SECOND barrel button outside the banner while still holding the first
        // banner-started barrel button (tip raised) must ALSO stay consumed locally through
        // release of both buttons (in either order) so touch.rs never sees the held mask!
        let mut second_btn_down: SDL_Event = unsafe { std::mem::zeroed() };
        second_btn_down.pbutton.r#type = SDL_EVENT_PEN_BUTTON_DOWN;
        second_btn_down.pbutton.which = SDL_PenID(11);
        second_btn_down.pbutton.x = 120.0;
        second_btn_down.pbutton.y = 500.0;
        second_btn_down.pbutton.button = 2;
        second_btn_down.pbutton.down = true;
        second_btn_down.pbutton.pen_state =
            SDL_PenInputFlags(SDL_PEN_INPUT_BUTTON_1.0 | SDL_PEN_INPUT_BUTTON_2.0);
        assert!(
            route_stream_event_to_agent_banner(
                &mut ov,
                &mut gui,
                &second_btn_down,
                scale,
                true,
                false,
                &mut needs_redraw,
            ),
            "second barrel button pressed outside while holding a banner-started barrel button must stay consumed locally"
        );
        // Release button 1 first; button 2 is still held so ownership stays active.
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &hover_btn_up,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
        assert!(ov.agent_banner_any_pointer_active());
        let mut second_btn_motion = hover_move_out;
        second_btn_motion.pmotion.pen_state = SDL_PEN_INPUT_BUTTON_2;
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &second_btn_motion,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
        // Now release button 2 outside; ownership clears cleanly.
        let mut second_btn_up = second_btn_down;
        second_btn_up.pbutton.r#type = SDL_EVENT_PEN_BUTTON_UP;
        second_btn_up.pbutton.down = false;
        second_btn_up.pbutton.pen_state = SDL_PenInputFlags(0);
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &second_btn_up,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
        assert!(!ov.agent_banner_any_pointer_active());

        // Once the barrel button is released, outside pen motion passes to stream again.
        let mut after_release_motion = hover_move_out;
        after_release_motion.pmotion.pen_state = SDL_PenInputFlags(0);
        assert!(!route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &after_release_motion,
            scale,
            true,
            false,
            &mut needs_redraw,
        ));
    }

    /// Minimal remote pen encoder mirroring `desktop-media/src/stream/touch.rs` (`Touch::handle`)
    /// so session tests inspect the exact wire packets queued into `nightjar_core::input::InputQueue`.
    struct TestRemotePenSink {
        pen_id: Option<SDL_PenID>,
        down: bool,
        sent: bool,
        queue: nightjar_core::input::InputQueue,
    }

    impl TestRemotePenSink {
        fn new() -> Self {
            let mut queue =
                nightjar_core::input::InputQueue::new(&nightjar_core::control::HostCapabilities {
                    feature_flags: 1,
                    ..Default::default()
                });
            // Drain initial `EnableHaptics` packet queued at construction.
            let mut init = Vec::new();
            queue.drain(std::time::Instant::now(), false, &mut init);
            Self {
                pen_id: None,
                down: false,
                sent: false,
                queue,
            }
        }

        fn send(&mut self, event: u8, state: SDL_PenInputFlags, x: f32, y: f32) {
            let tool = if state & SDL_PEN_INPUT_ERASER_TIP != SDL_PenInputFlags(0) {
                2
            } else {
                1
            };
            let buttons = ((state.0 >> 1) & 7) as u8;
            if self
                .queue
                .send_pen(
                    event,
                    tool,
                    buttons,
                    x / 1280.0,
                    y / 720.0,
                    if self.down { 0.5 } else { 0.0 },
                    0.0,
                    0.0,
                    u16::MAX,
                    u8::MAX,
                    rubylight_protocol::pen::ROLL_UNKNOWN,
                )
                .is_ok()
            {
                self.sent = true;
                if matches!(
                    event,
                    nightjar_core::input::packets::touch_event::UP
                        | nightjar_core::input::packets::touch_event::CANCEL
                        | nightjar_core::input::packets::touch_event::HOVER_LEAVE
                ) {
                    self.down = false;
                }
            }
        }

        fn handle(&mut self, event: &SDL_Event) {
            use nightjar_core::input::packets::touch_event;
            // SAFETY: each union member matches the SDL event type checked below.
            unsafe {
                let kind = SDL_EventType(event.r#type);
                if kind == SDL_EVENT_PEN_PROXIMITY_OUT {
                    if self.pen_id == Some(event.pproximity.which) {
                        self.pen_id = None;
                        if self.sent || self.down {
                            if self.down {
                                self.send(touch_event::CANCEL, SDL_PenInputFlags(0), 0.0, 0.0);
                            }
                            self.send(touch_event::HOVER_LEAVE, SDL_PenInputFlags(0), 0.0, 0.0);
                        }
                        self.sent = false;
                    }
                    return;
                }
                let (id, state, x, y) = match kind {
                    SDL_EVENT_PEN_MOTION => (
                        event.pmotion.which,
                        event.pmotion.pen_state,
                        event.pmotion.x,
                        event.pmotion.y,
                    ),
                    SDL_EVENT_PEN_DOWN | SDL_EVENT_PEN_UP => (
                        event.ptouch.which,
                        event.ptouch.pen_state,
                        event.ptouch.x,
                        event.ptouch.y,
                    ),
                    SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => (
                        event.pbutton.which,
                        event.pbutton.pen_state,
                        event.pbutton.x,
                        event.pbutton.y,
                    ),
                    SDL_EVENT_PEN_AXIS => (
                        event.paxis.which,
                        event.paxis.pen_state,
                        event.paxis.x,
                        event.paxis.y,
                    ),
                    _ => return,
                };
                if *self.pen_id.get_or_insert(id) != id {
                    return;
                }
                match kind {
                    SDL_EVENT_PEN_DOWN => {
                        self.send(touch_event::DOWN, state, x, y);
                        self.down = true;
                    }
                    SDL_EVENT_PEN_UP if self.down => {
                        self.send(touch_event::UP, state, x, y);
                    }
                    SDL_EVENT_PEN_UP => {}
                    SDL_EVENT_PEN_BUTTON_DOWN | SDL_EVENT_PEN_BUTTON_UP => {
                        self.send(touch_event::BUTTON_ONLY, state, x, y);
                    }
                    _ if self.down => {
                        self.send(touch_event::MOVE, state, x, y);
                    }
                    _ if state & SDL_PEN_INPUT_DOWN != SDL_PenInputFlags(0) => {}
                    _ => {
                        self.send(touch_event::HOVER, state, x, y);
                    }
                }
            }
        }

        fn drain_pen_packets(&mut self) -> Vec<(u8, u8)> {
            let mut raw = Vec::new();
            self.queue.drain(std::time::Instant::now(), false, &mut raw);
            raw.into_iter().map(|p| (p.data[8], p.data[10])).collect()
        }
    }

    #[test]
    fn mixed_pen_barrel_release_masks_local_buttons_in_queued_remote_packets() {
        use nightjar_core::http::native_api::mcp_ipc::AgentState;
        use nightjar_core::input::packets::touch_event;

        let mut gui = Gui::new();
        let mut ov = overlay::StreamOverlay::default();
        ov.agent_hud = Some(test_agent_hud(AgentState::Active));
        let scale = test_scale_1280x720();
        for t in [1.0, 1.05, 1.1] {
            let _ = pump_banner_frame(&mut gui, &mut ov, t);
        }
        let banner_pos = ov.agent_banner_rect.expect("banner rect").center();
        let mut sink = TestRemotePenSink::new();
        let mut needs_redraw = false;

        let mut dispatch = |ov: &mut overlay::StreamOverlay,
                            gui: &mut Gui,
                            sink: &mut TestRemotePenSink,
                            ev: &SDL_Event| {
            let consumed = route_stream_event_to_agent_banner(
                ov,
                gui,
                ev,
                scale,
                true,
                false,
                &mut needs_redraw,
            );
            if !consumed {
                let forwarded = ov.mask_forwarded_pen_event(ev);
                sink.handle(&forwarded);
            }
            consumed
        };

        // 1. Remote tip down + remote barrel button 1 outside the banner.
        // SAFETY: zero-initializing `SDL_Event` and populating matching union fields is sound.
        let mut remote_down: SDL_Event = unsafe { std::mem::zeroed() };
        remote_down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
        remote_down.ptouch.which = SDL_PenID(7);
        remote_down.ptouch.x = 120.0;
        remote_down.ptouch.y = 500.0;
        remote_down.ptouch.pen_state = SDL_PEN_INPUT_DOWN;
        remote_down.ptouch.down = true;
        assert!(!dispatch(&mut ov, &mut gui, &mut sink, &remote_down));

        let mut remote_b1_down: SDL_Event = unsafe { std::mem::zeroed() };
        remote_b1_down.pbutton.r#type = SDL_EVENT_PEN_BUTTON_DOWN;
        remote_b1_down.pbutton.which = SDL_PenID(7);
        remote_b1_down.pbutton.x = 120.0;
        remote_b1_down.pbutton.y = 500.0;
        remote_b1_down.pbutton.button = 1;
        remote_b1_down.pbutton.down = true;
        remote_b1_down.pbutton.pen_state =
            SDL_PenInputFlags(SDL_PEN_INPUT_DOWN.0 | SDL_PEN_INPUT_BUTTON_1.0);
        assert!(!dispatch(&mut ov, &mut gui, &mut sink, &remote_b1_down));
        assert_eq!(
            sink.drain_pen_packets(),
            vec![(touch_event::DOWN, 0), (touch_event::BUTTON_ONLY, 0b001)]
        );

        // 2. Local barrel button 2 pressed over the banner -> consumed locally (zero packets).
        let mut local_b2_down: SDL_Event = unsafe { std::mem::zeroed() };
        local_b2_down.pbutton.r#type = SDL_EVENT_PEN_BUTTON_DOWN;
        local_b2_down.pbutton.which = SDL_PenID(7);
        local_b2_down.pbutton.x = banner_pos.x;
        local_b2_down.pbutton.y = banner_pos.y;
        local_b2_down.pbutton.button = 2;
        local_b2_down.pbutton.down = true;
        local_b2_down.pbutton.pen_state = SDL_PenInputFlags(
            SDL_PEN_INPUT_DOWN.0 | SDL_PEN_INPUT_BUTTON_1.0 | SDL_PEN_INPUT_BUTTON_2.0,
        );
        assert!(dispatch(&mut ov, &mut gui, &mut sink, &local_b2_down));
        assert!(sink.drain_pen_packets().is_empty());

        // 3. Remote drag motion, axis, and tip-up carry raw BUTTON_1 | BUTTON_2 in SDL's state,
        //    but forwarded remote packets MUST mask out locally owned BUTTON_2 (sending only 0b001).
        let mut mixed_motion: SDL_Event = unsafe { std::mem::zeroed() };
        mixed_motion.pmotion.r#type = SDL_EVENT_PEN_MOTION;
        mixed_motion.pmotion.which = SDL_PenID(7);
        mixed_motion.pmotion.x = banner_pos.x;
        mixed_motion.pmotion.y = banner_pos.y;
        mixed_motion.pmotion.pen_state = SDL_PenInputFlags(
            SDL_PEN_INPUT_DOWN.0 | SDL_PEN_INPUT_BUTTON_1.0 | SDL_PEN_INPUT_BUTTON_2.0,
        );
        assert!(!dispatch(&mut ov, &mut gui, &mut sink, &mixed_motion));
        assert_eq!(sink.drain_pen_packets(), vec![(touch_event::MOVE, 0b001)]);

        let mut mixed_axis: SDL_Event = unsafe { std::mem::zeroed() };
        mixed_axis.paxis.r#type = SDL_EVENT_PEN_AXIS;
        mixed_axis.paxis.which = SDL_PenID(7);
        mixed_axis.paxis.x = banner_pos.x;
        mixed_axis.paxis.y = banner_pos.y;
        mixed_axis.paxis.axis = SDL_PEN_AXIS_PRESSURE;
        mixed_axis.paxis.value = 0.75;
        mixed_axis.paxis.pen_state = SDL_PenInputFlags(
            SDL_PEN_INPUT_DOWN.0 | SDL_PEN_INPUT_BUTTON_1.0 | SDL_PEN_INPUT_BUTTON_2.0,
        );
        assert!(!dispatch(&mut ov, &mut gui, &mut sink, &mixed_axis));
        assert_eq!(sink.drain_pen_packets(), vec![(touch_event::MOVE, 0b001)]);

        let mut remote_up: SDL_Event = unsafe { std::mem::zeroed() };
        remote_up.ptouch.r#type = SDL_EVENT_PEN_UP;
        remote_up.ptouch.which = SDL_PenID(7);
        remote_up.ptouch.x = banner_pos.x;
        remote_up.ptouch.y = banner_pos.y;
        remote_up.ptouch.down = false;
        remote_up.ptouch.pen_state =
            SDL_PenInputFlags(SDL_PEN_INPUT_BUTTON_1.0 | SDL_PEN_INPUT_BUTTON_2.0);
        assert!(!dispatch(&mut ov, &mut gui, &mut sink, &remote_up));
        assert_eq!(sink.drain_pen_packets(), vec![(touch_event::UP, 0b001)]);

        // 4. Local tip press on banner + releasing remote button 1 MUST transmit buttons == 0b000
        //    (never leaking local BUTTON_2 or local DOWN!).
        let mut local_down: SDL_Event = unsafe { std::mem::zeroed() };
        local_down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
        local_down.ptouch.which = SDL_PenID(7);
        local_down.ptouch.x = banner_pos.x;
        local_down.ptouch.y = banner_pos.y;
        local_down.ptouch.down = true;
        local_down.ptouch.pen_state = SDL_PenInputFlags(
            SDL_PEN_INPUT_DOWN.0 | SDL_PEN_INPUT_BUTTON_1.0 | SDL_PEN_INPUT_BUTTON_2.0,
        );
        assert!(dispatch(&mut ov, &mut gui, &mut sink, &local_down));
        assert!(sink.drain_pen_packets().is_empty());

        let mut remote_b1_up: SDL_Event = unsafe { std::mem::zeroed() };
        remote_b1_up.pbutton.r#type = SDL_EVENT_PEN_BUTTON_UP;
        remote_b1_up.pbutton.which = SDL_PenID(7);
        remote_b1_up.pbutton.x = banner_pos.x;
        remote_b1_up.pbutton.y = banner_pos.y;
        remote_b1_up.pbutton.button = 1;
        remote_b1_up.pbutton.down = false;
        remote_b1_up.pbutton.pen_state =
            SDL_PenInputFlags(SDL_PEN_INPUT_DOWN.0 | SDL_PEN_INPUT_BUTTON_2.0);
        assert!(!dispatch(&mut ov, &mut gui, &mut sink, &remote_b1_up));
        assert_eq!(
            sink.drain_pen_packets(),
            vec![(touch_event::BUTTON_ONLY, 0b000)],
            "releasing remote barrel button 1 must not leak locally owned barrel button 2"
        );
    }

    #[test]
    fn mixed_pen_proximity_out_clears_banner_and_cancels_remote_proximity_without_leaking_banner_only()
     {
        use nightjar_core::http::native_api::mcp_ipc::AgentState;
        use nightjar_core::input::packets::touch_event;

        let mut gui = Gui::new();
        let mut ov = overlay::StreamOverlay::default();
        ov.agent_hud = Some(test_agent_hud(AgentState::Active));
        let scale = test_scale_1280x720();
        for t in [1.0, 1.05, 1.1] {
            let _ = pump_banner_frame(&mut gui, &mut ov, t);
        }
        let banner_pos = ov.agent_banner_rect.expect("banner rect").center();
        let mut sink = TestRemotePenSink::new();
        let mut needs_redraw = false;

        let dispatch = |ov: &mut overlay::StreamOverlay,
                        gui: &mut Gui,
                        sink: &mut TestRemotePenSink,
                        needs_redraw: &mut bool,
                        ev: &SDL_Event| {
            let consumed =
                route_stream_event_to_agent_banner(ov, gui, ev, scale, true, false, needs_redraw);
            if !consumed {
                let forwarded = ov.mask_forwarded_pen_event(ev);
                sink.handle(&forwarded);
            }
            consumed
        };

        // Case A: Remote stroke + remote button 1 outside, PLUS local button 2 on banner ->
        // ProximityOut must clear local banner ownership AND emit CANCEL + HOVER_LEAVE remotely.
        // SAFETY: zero-initializing `SDL_Event` and populating matching union fields is sound.
        let mut remote_down: SDL_Event = unsafe { std::mem::zeroed() };
        remote_down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
        remote_down.ptouch.which = SDL_PenID(7);
        remote_down.ptouch.x = 120.0;
        remote_down.ptouch.y = 500.0;
        remote_down.ptouch.down = true;
        remote_down.ptouch.pen_state = SDL_PEN_INPUT_DOWN;
        assert!(!dispatch(
            &mut ov,
            &mut gui,
            &mut sink,
            &mut needs_redraw,
            &remote_down,
        ));

        let mut remote_b1: SDL_Event = unsafe { std::mem::zeroed() };
        remote_b1.pbutton.r#type = SDL_EVENT_PEN_BUTTON_DOWN;
        remote_b1.pbutton.which = SDL_PenID(7);
        remote_b1.pbutton.x = 120.0;
        remote_b1.pbutton.y = 500.0;
        remote_b1.pbutton.button = 1;
        remote_b1.pbutton.down = true;
        remote_b1.pbutton.pen_state =
            SDL_PenInputFlags(SDL_PEN_INPUT_DOWN.0 | SDL_PEN_INPUT_BUTTON_1.0);
        assert!(!dispatch(
            &mut ov,
            &mut gui,
            &mut sink,
            &mut needs_redraw,
            &remote_b1,
        ));
        let _ = sink.drain_pen_packets();

        let mut local_b2: SDL_Event = unsafe { std::mem::zeroed() };
        local_b2.pbutton.r#type = SDL_EVENT_PEN_BUTTON_DOWN;
        local_b2.pbutton.which = SDL_PenID(7);
        local_b2.pbutton.x = banner_pos.x;
        local_b2.pbutton.y = banner_pos.y;
        local_b2.pbutton.button = 2;
        local_b2.pbutton.down = true;
        local_b2.pbutton.pen_state = SDL_PenInputFlags(
            SDL_PEN_INPUT_DOWN.0 | SDL_PEN_INPUT_BUTTON_1.0 | SDL_PEN_INPUT_BUTTON_2.0,
        );
        assert!(dispatch(
            &mut ov,
            &mut gui,
            &mut sink,
            &mut needs_redraw,
            &local_b2,
        ));
        assert!(ov.agent_banner_any_pointer_active());

        needs_redraw = false;
        let mut prox_out: SDL_Event = unsafe { std::mem::zeroed() };
        prox_out.pproximity.r#type = SDL_EVENT_PEN_PROXIMITY_OUT;
        prox_out.pproximity.which = SDL_PenID(7);
        assert!(!dispatch(
            &mut ov,
            &mut gui,
            &mut sink,
            &mut needs_redraw,
            &prox_out,
        ));
        assert!(!ov.agent_banner_any_pointer_active());
        assert!(needs_redraw);
        assert_eq!(
            sink.drain_pen_packets(),
            vec![(touch_event::CANCEL, 0), (touch_event::HOVER_LEAVE, 0)],
            "mixed proximity-out must cancel remote tip stroke and leave remote proximity"
        );

        // Case B: Pure banner-only pen (hover + down inside banner -> ProximityOut) clears local
        // banner tracking and emits ZERO remote packets.
        let mut banner_down: SDL_Event = unsafe { std::mem::zeroed() };
        banner_down.ptouch.r#type = SDL_EVENT_PEN_DOWN;
        banner_down.ptouch.which = SDL_PenID(12);
        banner_down.ptouch.x = banner_pos.x;
        banner_down.ptouch.y = banner_pos.y;
        banner_down.ptouch.down = true;
        banner_down.ptouch.pen_state = SDL_PEN_INPUT_DOWN;
        assert!(dispatch(
            &mut ov,
            &mut gui,
            &mut sink,
            &mut needs_redraw,
            &banner_down,
        ));
        let mut banner_prox_out: SDL_Event = unsafe { std::mem::zeroed() };
        banner_prox_out.pproximity.r#type = SDL_EVENT_PEN_PROXIMITY_OUT;
        banner_prox_out.pproximity.which = SDL_PenID(12);
        assert!(!dispatch(
            &mut ov,
            &mut gui,
            &mut sink,
            &mut needs_redraw,
            &banner_prox_out,
        ));
        assert!(!ov.agent_banner_any_pointer_active());
        assert!(
            sink.drain_pen_packets().is_empty(),
            "purely banner-only proximity-out must not emit any remote pen packets"
        );
    }

    #[test]
    fn captured_relative_mouse_releases_for_approval_and_active_banner_without_leaking_clicks() {
        use nightjar_core::http::native_api::mcp_ipc::AgentState;

        let mut capture = stream::OverlayCaptureState::default();
        let mut captured = true;
        let absolute_mouse = false; // Fullscreen relative-mouse gaming!

        // 1. Agent requests control -> AwaitingApproval requires capture release!
        let awaiting = test_agent_hud(AgentState::AwaitingApproval);
        assert!(agent_banner_requires_capture_release(
            Some(&awaiting),
            absolute_mouse
        ));
        assert!(agent_banner_requires_capture_release(Some(&awaiting), true));
        assert_eq!(capture.set_agent_banner(true, captured, false), Some(false));
        captured = false;
        let is_captured_relative = captured && !absolute_mouse;
        assert!(
            !is_captured_relative,
            "relative capture must be released during AwaitingApproval"
        );

        // 2. Render approval banner and click Approve session via real SDL mouse events:
        //    entire click sequence is consumed locally and triggers Approve!
        let mut gui = Gui::new();
        let mut ov = overlay::StreamOverlay::default();
        ov.agent_hud = Some(awaiting);
        let scale = test_scale_1280x720();
        for t in [1.0, 1.05, 1.1] {
            let _ = pump_banner_frame(&mut gui, &mut ov, t);
        }
        let approve_center = gui
            .ctx
            .read_response(egui::Id::unique("agent-banner-approve"))
            .expect("Approve button rendered")
            .rect
            .center();
        let mut needs_redraw = false;
        let hw_mouse = SDL_MouseID(1);
        let mv = make_mouse_event(
            SDL_EVENT_MOUSE_MOTION,
            hw_mouse,
            approve_center.x,
            approve_center.y,
            0,
            false,
            0,
        );
        let dn = make_mouse_event(
            SDL_EVENT_MOUSE_BUTTON_DOWN,
            hw_mouse,
            approve_center.x,
            approve_center.y,
            SDL_BUTTON_LEFT as u8,
            true,
            1,
        );
        let up = make_mouse_event(
            SDL_EVENT_MOUSE_BUTTON_UP,
            hw_mouse,
            approve_center.x,
            approve_center.y,
            SDL_BUTTON_LEFT as u8,
            false,
            0,
        );
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &mv,
            scale,
            is_captured_relative,
            false,
            &mut needs_redraw,
        ));
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &dn,
            scale,
            is_captured_relative,
            false,
            &mut needs_redraw,
        ));
        assert!(ov.agent_banner_any_pointer_active());
        let _ = pump_banner_frame(&mut gui, &mut ov, 1.15);
        assert!(route_stream_event_to_agent_banner(
            &mut ov,
            &mut gui,
            &up,
            scale,
            is_captured_relative,
            false,
            &mut needs_redraw,
        ));
        assert!(!ov.agent_banner_any_pointer_active());
        assert_eq!(
            pump_banner_frame(&mut gui, &mut ov, 1.2),
            Some(ui::stream_hud::AgentBannerAction::Approve)
        );

        // 3. After Approve -> Active in relative mode keeps capture released so the user can
        //    click Take over / Pause immediately without leaking clicks!
        let active = test_agent_hud(AgentState::Active);
        assert!(agent_banner_requires_capture_release(
            Some(&active),
            absolute_mouse
        ));
        assert!(!agent_banner_requires_capture_release(Some(&active), true));
        assert_eq!(capture.set_agent_banner(true, captured, false), None);

        // 4. User clicks Take over -> Killed releases the banner capture hold and restores prior
        //    relative-mouse capture (`true`) cleanly!
        let killed = test_agent_hud(AgentState::Killed);
        assert!(!agent_banner_requires_capture_release(
            Some(&killed),
            absolute_mouse
        ));
        assert_eq!(capture.set_agent_banner(false, captured, false), Some(true));

        // 5. If user had ALREADY released input (`captured = false`) before AwaitingApproval,
        //    denying MUST keep capture released (`false`) instead of recapturing!
        let mut released_capture = stream::OverlayCaptureState::default();
        assert_eq!(
            released_capture.set_agent_banner(true, false, false),
            Some(false)
        );
        assert_eq!(
            released_capture.set_agent_banner(false, false, false),
            Some(false)
        );
    }

    #[test]
    fn nested_overlay_release_input_auto_vk_menu_host_lowers_field_close_menu_keeps_input_released()
    {
        let mut capture = stream::OverlayCaptureState::default();
        let mut kb = ui::pc_keyboard::PcKeyboardState::default();
        let mut released_keys = Vec::new();

        // Step 1: User explicitly releases input (`captured = false`).
        let mut captured = false;

        // Step 2: Host focuses text field -> VK auto-opens, preserving pre-overlay `false`.
        assert_eq!(
            kb.sync_text_field(true, true, false, false, &mut released_keys),
            ui::pc_keyboard::TextFieldAction::AutoOpen
        );
        kb.open(true);
        assert_eq!(
            capture.set_virtual_keyboard(true, captured, false),
            Some(false)
        );
        captured = false;
        assert_eq!(capture.pre_overlay_capture(), Some(false));

        // Step 3: User opens Control Center (`menu_visible = true`).
        assert_eq!(capture.set_menu(true, captured, false), Some(false));
        captured = false;
        assert_eq!(capture.pre_overlay_capture(), Some(false));

        // Step 4: Host lowers its text field while Control Center is still open -> VK auto-closes.
        //         `pre_overlay_capture = Some(false)` MUST be preserved for Control Center close!
        assert_eq!(
            kb.sync_text_field(false, true, false, true, &mut released_keys),
            ui::pc_keyboard::TextFieldAction::AutoClose
        );
        assert!(!kb.visible);
        assert_eq!(
            capture.set_virtual_keyboard(false, captured, false),
            Some(false)
        );
        captured = false;
        assert_eq!(capture.pre_overlay_capture(), Some(false));

        // Step 5: User closes Control Center -> input MUST remain released (`false`), NEVER recaptured!
        let final_capture = capture
            .set_menu(false, captured, false)
            .expect("closing last overlay yields explicit capture target");
        assert!(
            !final_capture,
            "closing Control Center after host lowered text field must keep input released"
        );
        assert!(!capture.any_open());
        assert_eq!(capture.pre_overlay_capture(), None);
    }

    #[test]
    fn idle_mcp_clipboard_commands_return_no_session() {
        use nightjar_core::http::native_api::mcp_ipc::{AgentGuardConfig, McpErrorCode};
        let bridge = mcp_bridge::McpBridge::new_for_test(
            AgentGuardConfig {
                enabled: true,
                require_session_approval: false,
                ..AgentGuardConfig::default()
            },
            Arc::new(|| {}),
        );

        let (tx_get, rx_get) = std::sync::mpsc::sync_channel(1);
        dispatch_idle_mcp_command(
            &bridge,
            mcp_bridge::BridgeCommand::ClipboardGet {
                id: 1,
                expected_epoch: 0,
                reply: tx_get,
            },
        );
        let get_resp = rx_get.recv().expect("get reply").resp;
        assert!(!get_resp.ok);
        assert_eq!(get_resp.error.unwrap().code, McpErrorCode::NoSession);

        let (tx_set, rx_set) = std::sync::mpsc::sync_channel(1);
        dispatch_idle_mcp_command(
            &bridge,
            mcp_bridge::BridgeCommand::ClipboardSet {
                id: 2,
                expected_epoch: 0,
                text: "should-not-write-local".to_owned(),
                reply: tx_set,
            },
        );
        let set_resp = rx_set.recv().expect("set reply").resp;
        assert!(!set_resp.ok);
        assert_eq!(set_resp.error.unwrap().code, McpErrorCode::NoSession);
    }

    #[test]
    fn radial_wheel_dpad_and_cancel_button_mappings_respect_face_swap() {
        assert_eq!(
            radial_dpad_flags(SDL_GAMEPAD_BUTTON_DPAD_UP),
            Some((true, false, false, false))
        );
        assert_eq!(
            radial_dpad_flags(SDL_GAMEPAD_BUTTON_DPAD_DOWN),
            Some((false, true, false, false))
        );
        assert_eq!(
            radial_dpad_flags(SDL_GAMEPAD_BUTTON_DPAD_LEFT),
            Some((false, false, true, false))
        );
        assert_eq!(
            radial_dpad_flags(SDL_GAMEPAD_BUTTON_DPAD_RIGHT),
            Some((false, false, false, true))
        );
        assert_eq!(radial_dpad_flags(SDL_GAMEPAD_BUTTON_NORTH), None);

        assert!(radial_is_cancel_button(SDL_GAMEPAD_BUTTON_EAST, false));
        assert!(!radial_is_cancel_button(SDL_GAMEPAD_BUTTON_SOUTH, false));
        assert!(radial_is_cancel_button(SDL_GAMEPAD_BUTTON_SOUTH, true));
        assert!(!radial_is_cancel_button(SDL_GAMEPAD_BUTTON_EAST, true));
        assert!(radial_is_cancel_button(SDL_GAMEPAD_BUTTON_BACK, false));
        assert!(radial_is_cancel_button(SDL_GAMEPAD_BUTTON_BACK, true));
    }

    #[test]
    fn radial_wheel_button_selects_start_or_guide_and_suppresses_guide_menu_hold() {
        use nightjar_policy::radial_wheel::{HoldButton, suppresses_guide_menu_hold};
        assert_eq!(
            radial_wheel_sdl_button(HoldButton::Start).0,
            SDL_GAMEPAD_BUTTON_START.0
        );
        assert_eq!(
            radial_wheel_sdl_button(HoldButton::Guide).0,
            SDL_GAMEPAD_BUTTON_GUIDE.0
        );
        assert!(!suppresses_guide_menu_hold(true, HoldButton::Start));
        assert!(suppresses_guide_menu_hold(true, HoldButton::Guide));
        assert!(!suppresses_guide_menu_hold(false, HoldButton::Guide));
    }

    #[test]
    fn radial_wheel_owner_release_after_focus_loss_or_removal_never_taps() {
        use nightjar_policy::radial_wheel::{
            HOLD_DELAY_MS, Phase, PollAction, RadialWheelState, StartDownAction, StartUpAction,
        };
        for id in [
            7,
            nightjar_desktop_media::steam_controller_2026::sc26_joystick_id(0).0,
        ] {
            for open in [false, true] {
                let mut wheel = RadialWheelState::new();
                for unplug in [false, true] {
                    assert_eq!(
                        wheel.on_start_down(true, id, false, 0),
                        StartDownAction::HoldStart
                    );
                    if open {
                        assert_eq!(wheel.poll(true, HOLD_DELAY_MS), PollAction::OpenWheel);
                        assert!(wheel.update_stick(1.0, 0.0));
                    }
                    if unplug {
                        assert!(!radial_pad_removed(&mut wheel, id + 1));
                        assert!(radial_pad_removed(&mut wheel, id));
                    } else {
                        assert_eq!(
                            radial_release(&mut wheel, id, false, HOLD_DELAY_MS),
                            StartUpAction::Swallow
                        );
                    }
                    assert_eq!(wheel.phase(), Phase::Idle);
                    assert_eq!(wheel.owner(), None);
                }
            }
        }
    }

    #[test]
    fn radial_wheel_start_chord_gate_tap_hold_and_kms_capture_guards() {
        use nightjar_policy::radial_wheel::{Phase, RadialWheelState, StartDownAction};

        // Start-after-Select/LB/RB chord fix: if another non-Start button is held while Idle,
        // `radial_allow_start_hold` returns false so Start passes through immediately.
        assert!(radial_allow_start_hold(true, Phase::Idle, false));
        assert!(!radial_allow_start_hold(true, Phase::Idle, true));
        assert!(!radial_allow_start_hold(false, Phase::Idle, false));
        assert!(radial_allow_start_hold(
            true,
            Phase::DisconnectCountdown,
            true
        ));

        let mut rw = RadialWheelState::new();
        assert_eq!(
            rw.on_start_down(radial_allow_start_hold(true, rw.phase(), true), 7, false, 0),
            StartDownAction::Pass,
            "Start pressed after Select/LB/RB must pass straight through"
        );

        // Short-tap Start hold duration (~55 ms) clamps stream_frame wait timeout cleanly.
        assert_eq!(RADIAL_START_TAP_HOLD, Duration::from_millis(55));
        let t0 = Instant::now();
        let release_at = t0 + RADIAL_START_TAP_HOLD;
        assert_eq!(next_radial_tap_release_wait(None, t0), None);
        assert_eq!(
            next_radial_tap_release_wait(Some(release_at), t0 + Duration::from_millis(20)),
            Some(Duration::from_millis(35))
        );
        assert_eq!(
            next_radial_tap_release_wait(Some(release_at), release_at),
            Some(Duration::ZERO)
        );

        // Linux KMS direct-scanout safety: never read back overlay-only KMS target and never
        // force busy `Wait::Now` wakes when KMS is engaged.
        assert!(can_readback_composited_frame(true, false));
        assert!(!can_readback_composited_frame(false, false));
        assert!(!can_readback_composited_frame(true, true));
        assert!(!can_readback_composited_frame(false, true));
        assert!(should_force_capture_wake(true, false));
        assert!(!should_force_capture_wake(true, true));
        assert!(!should_force_capture_wake(false, false));
    }

    #[test]
    fn sc26_stream_pointer_moves_and_clicks_local_overlays_with_dpi_and_zero_remote_leakage() {
        use crate::gui::{Gui, Scale};
        use nightjar_desktop_media::gamepad::Gamepads;
        use nightjar_desktop_media::steam_controller_2026::Sc26PointerEvent;

        // Local pointer routing is active for Control Center, Launch Curtain (uncaptured),
        // built-in PC keyboard, and Radial Quick Wheel, and inactive during plain gameplay.
        assert!(!sc26_stream_pointer_local_active(
            false, false, false, false
        ));
        assert!(sc26_stream_pointer_local_active(true, false, false, false));
        assert!(sc26_stream_pointer_local_active(false, true, false, false));
        assert!(sc26_stream_pointer_local_active(false, false, true, false));
        assert!(sc26_stream_pointer_local_active(false, false, false, true));

        let mut gui = Gui::new();
        // HiDPI Retina-style scale (`density == pixels_per_point == 2.0`, window 1920x1080 pts).
        let scale = Scale {
            pixels_per_point: 2.0,
            density: 2.0,
            size: egui::Vec2::new(1920.0, 1080.0),
        };
        let mut pads = Gamepads::default();
        let mut clicked = false;
        let mut secondary_clicked = false;
        let mut overlay = StreamOverlay::default();
        overlay.agent_banner_rect = Some(egui::Rect::from_min_size(
            egui::Pos2::new(20.0, 20.0),
            egui::Vec2::new(400.0, 60.0),
        ));

        let run_pass =
            |gui: &mut Gui, time: f64, clicked: &mut bool, secondary_clicked: &mut bool| {
                let events = gui.take_events();
                let mut out = gui.ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::Vec2::new(1920.0, 1080.0),
                        )),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        // Window center (960, 540) + span (1080 * 1.2 = 1296) * (0.1, -0.05)
                        // = (1089.6, 475.2).
                        let rect = egui::Rect::from_center_size(
                            egui::Pos2::new(1089.6, 475.2),
                            egui::Vec2::new(180.0, 72.0),
                        );
                        let resp = ui.put(rect, egui::Button::new("Resume"));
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

        run_pass(&mut gui, 0.0, &mut clicked, &mut secondary_clicked);

        // 1. Trackpad motion while `sc26_route_local == true` moves local cursor & reports warp.
        let move_outcome = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Move { dx: 0.1, dy: -0.05 }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert!(move_outcome.gui_changed);
        assert!(move_outcome.user_pointer_active);
        let (wx, wy) = move_outcome
            .warp_to
            .expect("SC26 trackpad motion must warp visible OS cursor");
        assert!((wx - 1089.6).abs() < 0.5 && (wy - 475.2).abs() < 0.5);
        assert!(
            !overlay.agent_banner_any_pointer_active(),
            "local SC26 overlay pointer routing must not leave stale agent-banner capture state"
        );

        // Warp echo within slop does not pull cursor away; real physical mouse sync updates it.
        pads.sync_sc26_menu_cursor(wx + 0.5, wy - 0.5);
        run_pass(&mut gui, 0.05, &mut clicked, &mut secondary_clicked);
        let pos = gui
            .ctx
            .input(|i| i.pointer.latest_pos())
            .expect("egui pointer moved by SC26 trackpad");
        assert!((pos.x - 1089.6).abs() < 0.5 && (pos.y - 475.2).abs() < 0.5);

        // 2. Right-pad primary click presses & releases the hovered local Control Center button.
        let down_outcome = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Button {
                primary: true,
                down: true,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert!(down_outcome.gui_changed && down_outcome.user_pointer_active);
        assert_eq!(down_outcome.warp_to, None);
        assert!(Sc26StreamPointerButtons::load(&gui).primary);
        run_pass(&mut gui, 0.10, &mut clicked, &mut secondary_clicked);
        assert!(gui.ctx.input(|i| i.pointer.primary_down()));

        let up_outcome = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Button {
                primary: true,
                down: false,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert!(up_outcome.gui_changed);
        assert!(!up_outcome.user_pointer_active);
        assert!(!Sc26StreamPointerButtons::load(&gui).any_held());
        run_pass(&mut gui, 0.15, &mut clicked, &mut secondary_clicked);
        assert!(
            clicked,
            "SC26 right-pad click must activate hovered in-stream menu button"
        );

        // 3. Left-pad secondary click delivers right-click cleanly without sticking.
        let _ = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Button {
                primary: false,
                down: true,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        run_pass(&mut gui, 0.20, &mut clicked, &mut secondary_clicked);
        assert!(gui.ctx.input(|i| i.pointer.secondary_down()));
        let _ = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Button {
                primary: false,
                down: false,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        run_pass(&mut gui, 0.25, &mut clicked, &mut secondary_clicked);
        assert!(
            secondary_clicked,
            "SC26 left-pad click must deliver secondary click to local overlay"
        );

        // 4. Motion clamps cleanly to window bounds (`[0, w - 1] x [0, h - 1]`).
        let clamped = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Move { dx: 5.0, dy: -5.0 }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert_eq!(clamped.warp_to, Some((1919.0, 0.0)));
        assert!(!overlay.agent_banner_any_pointer_active());
    }

    #[test]
    fn sc26_stream_pointer_drained_while_inactive_is_dropped_and_releases_held_clicks() {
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

        let step_gui = |gui: &mut Gui, time: f64| {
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
                |_ui| {},
            );
            out.textures_delta.clear();
        };

        step_gui(&mut gui, 0.0);

        // 1. Start moving and holding both primary & secondary pad clicks inside a local menu.
        let open_outcome = route_sc26_stream_pointer(
            &[
                Sc26PointerEvent::Move { dx: 0.05, dy: 0.05 },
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
        assert!(open_outcome.gui_changed && open_outcome.user_pointer_active);
        let menu_pos = open_outcome.warp_to.expect("moved inside open menu");
        step_gui(&mut gui, 0.05);
        assert!(
            gui.ctx
                .input(|i| i.pointer.primary_down() && i.pointer.secondary_down())
        );
        assert!(Sc26StreamPointerButtons::load(&gui).any_held());

        // 2. Local menu closes (`route_local: true -> false`) while clicks are still held and
        //    extra drained pointer events arrive on the same frame: drop the drained events AND
        //    release both held buttons cleanly in egui.
        let mut applied_when_closed = false;
        let close_outcome = route_sc26_stream_pointer(
            &[
                Sc26PointerEvent::Move { dx: 0.3, dy: -0.2 },
                Sc26PointerEvent::Button {
                    primary: true,
                    down: true,
                },
            ],
            false,
            scale,
            &mut gui,
            |ev, size| {
                applied_when_closed = true;
                pads.apply_sc26_menu_pointer(ev, size, None)
            },
        );
        assert!(
            !applied_when_closed,
            "drained SC26 pointer events must not be applied when sc26_route_local is false"
        );
        assert!(close_outcome.gui_changed);
        assert!(!close_outcome.user_pointer_active);
        assert_eq!(close_outcome.warp_to, None);
        assert!(!Sc26StreamPointerButtons::load(&gui).any_held());
        step_gui(&mut gui, 0.10);
        assert!(
            gui.ctx.input(|i| !i.pointer.any_down()),
            "held SC26 menu clicks must be released when local overlay closes"
        );
        assert_eq!(
            gui.ctx.input(|i| i.pointer.latest_pos()),
            None,
            "pointer presence clears when releasing held SC26 menu clicks on close"
        );

        // 3. Subsequent drained events while `route_local == false` (e.g. unfocused gameplay) are
        //    silently dropped and leave zero queued events for a later menu or launcher.
        let dropped = route_sc26_stream_pointer(
            &[
                Sc26PointerEvent::Move { dx: -0.4, dy: 0.4 },
                Sc26PointerEvent::Button {
                    primary: true,
                    down: true,
                },
            ],
            false,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert_eq!(dropped, Sc26StreamPointerOutcome::default());
        assert!(
            gui.take_events().is_empty(),
            "dropped SC26 pointer events must not queue any egui events"
        );
        assert!(
            pads.take_sc26_pointer_events().is_empty(),
            "drained SC26 pointer queue stays empty for later menu or launcher"
        );

        // 4. Reopening a local menu with no new events replays nothing and keeps the pre-close
        //    cursor anchor intact (dropped events did not move it).
        let reopened = route_sc26_stream_pointer(&[], true, scale, &mut gui, |ev, size| {
            pads.apply_sc26_menu_pointer(ev, size, None)
        });
        assert_eq!(reopened, Sc26StreamPointerOutcome::default());
        assert!(gui.take_events().is_empty());
        let check_anchor = pads
            .apply_sc26_menu_pointer(
                Sc26PointerEvent::Button {
                    primary: true,
                    down: false,
                },
                (scale.size.x, scale.size.y),
                None,
            )
            .expect("anchor query");
        assert_eq!(
            check_anchor,
            nightjar_desktop_media::steam_controller_2026::Sc26MenuMouseAction::Button {
                x: menu_pos.0,
                y: menu_pos.1,
                primary: true,
                down: false,
            }
        );
    }

    #[test]
    fn sc26_forced_release_on_focus_loss_never_clicks_egui_button_or_mcp_approve() {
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
        let mut approve_clicked = false;
        let mut approve_secondary_clicked = false;

        let run_approve_ui =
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
                            egui::Vec2::new(200.0, 64.0),
                        );
                        let resp = ui.put(rect, egui::Button::new("Approve"));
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

        run_approve_ui(
            &mut gui,
            0.0,
            &mut approve_clicked,
            &mut approve_secondary_clicked,
        );

        // 1. Move onto MCP Approve button and press primary pad click down.
        let press = route_sc26_stream_pointer(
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
        run_approve_ui(
            &mut gui,
            0.05,
            &mut approve_clicked,
            &mut approve_secondary_clicked,
        );
        assert!(gui.ctx.input(|i| i.pointer.primary_down()));
        assert!(!approve_clicked);

        // 2. Window loses focus (forced release via `route_local == false`): MUST NOT activate
        //    Approve `.clicked()`, and MUST clear both egui button state and held tracking.
        let forced = route_sc26_stream_pointer(&[], false, scale, &mut gui, |ev, size| {
            pads.apply_sc26_menu_pointer(ev, size, None)
        });
        assert!(forced.gui_changed);
        assert!(!Sc26StreamPointerButtons::load(&gui).any_held());
        run_approve_ui(
            &mut gui,
            0.10,
            &mut approve_clicked,
            &mut approve_secondary_clicked,
        );
        assert!(
            !approve_clicked,
            "forced release on focus loss must NEVER activate Approve .clicked()"
        );
        assert!(!approve_secondary_clicked);
        assert!(
            gui.ctx.input(|i| !i.pointer.any_down()),
            "egui pointer buttons must be cleanly released after forced cancel"
        );
        assert!(
            gui.ctx.input(|i| !i.pointer.any_click()),
            "egui must record zero pointer click on forced cancel"
        );
        assert_eq!(gui.ctx.input(|i| i.pointer.latest_pos()), None);

        // 3. Same-frame press + forced cancel (e.g. press and immediate controller unplug in one
        //    batch) and secondary-button forced cancel also produce zero button activations.
        let same_frame = route_sc26_stream_pointer(
            &[
                Sc26PointerEvent::Button {
                    primary: true,
                    down: true,
                },
                Sc26PointerEvent::Button {
                    primary: false,
                    down: true,
                },
                Sc26PointerEvent::Cancel,
            ],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert!(same_frame.gui_changed);
        assert!(!Sc26StreamPointerButtons::load(&gui).any_held());
        run_approve_ui(
            &mut gui,
            0.15,
            &mut approve_clicked,
            &mut approve_secondary_clicked,
        );
        assert!(!approve_clicked);
        assert!(!approve_secondary_clicked);
        assert!(gui.ctx.input(|i| !i.pointer.any_down()));

        // 4. After regaining focus, a genuine intentional press + release clicks Approve normally.
        let _ = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Button {
                primary: true,
                down: true,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        run_approve_ui(
            &mut gui,
            0.20,
            &mut approve_clicked,
            &mut approve_secondary_clicked,
        );
        assert!(gui.ctx.input(|i| i.pointer.primary_down()));
        let _ = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Button {
                primary: true,
                down: false,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        run_approve_ui(
            &mut gui,
            0.25,
            &mut approve_clicked,
            &mut approve_secondary_clicked,
        );
        assert!(
            approve_clicked,
            "normal intentional click after refocus must still activate button"
        );
    }

    #[test]
    fn sc26_local_pointer_requires_actual_sdl_focus_not_background_controllers() {
        use crate::gui::{Gui, Scale};
        use nightjar_desktop_media::gamepad::Gamepads;
        use nightjar_desktop_media::steam_controller_2026::Sc26PointerEvent;

        let background_controllers = true;
        let focused = false;
        let sends_controllers = true;
        let audio_only = false;
        // Background controller permission would allow gameplay controllers when unfocused...
        assert!(sends_controllers && !audio_only && (focused || background_controllers));

        // ...but local SC26 pointer routing MUST require actual SDL input focus across every
        // local overlay surface (Control Center, Launch Curtain, PC keyboard, Radial Wheel).
        for (menu, curtain, kb, radial) in [
            (true, false, false, false),
            (false, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let unfocused_gate = Sc26StreamPointerGate {
                sc26_route_local: true,
                away: false,
                focused,
                has_sc26: true,
                sends_controllers,
                audio_only,
                menu_visible: menu,
                curtain_takes_pointer: curtain,
                pc_keyboard_visible: kb,
                radial_wheel_visible: radial,
            };
            assert!(
                !unfocused_gate.allowed(),
                "unfocused visible overlay must never accept SC26 local pointer even with background_controllers = true"
            );
            let focused_gate = Sc26StreamPointerGate {
                focused: true,
                ..unfocused_gate
            };
            assert!(focused_gate.allowed());
        }

        // Verify zero moves and zero clicks reach egui when `focused == false`.
        let mut gui = Gui::new();
        let scale = Scale {
            pixels_per_point: 1.0,
            density: 1.0,
            size: egui::Vec2::new(1280.0, 720.0),
        };
        let mut pads = Gamepads::default();
        let mut clicked = false;
        let route_local = Sc26StreamPointerGate {
            sc26_route_local: true,
            away: false,
            focused: false,
            has_sc26: true,
            sends_controllers: true,
            audio_only: false,
            menu_visible: true,
            curtain_takes_pointer: false,
            pc_keyboard_visible: false,
            radial_wheel_visible: false,
        }
        .allowed();
        assert!(!route_local);

        let mut applied = false;
        let outcome = route_sc26_stream_pointer(
            &[
                Sc26PointerEvent::Move { dx: 0.0, dy: 0.0 },
                Sc26PointerEvent::Button {
                    primary: true,
                    down: true,
                },
                Sc26PointerEvent::Button {
                    primary: true,
                    down: false,
                },
            ],
            route_local,
            scale,
            &mut gui,
            |ev, size| {
                applied = true;
                pads.apply_sc26_menu_pointer(ev, size, None)
            },
        );
        assert!(!applied);
        assert_eq!(outcome, Sc26StreamPointerOutcome::default());
        assert!(gui.take_events().is_empty());

        let events = gui.take_events();
        let mut out = gui.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::Vec2::new(1280.0, 720.0),
                )),
                time: Some(0.05),
                events,
                ..Default::default()
            },
            |ui| {
                let rect = egui::Rect::from_center_size(
                    egui::Pos2::new(640.0, 360.0),
                    egui::Vec2::new(200.0, 64.0),
                );
                if ui.put(rect, egui::Button::new("Resume")).clicked() {
                    clicked = true;
                }
            },
        );
        out.textures_delta.clear();
        assert!(!clicked);
    }

    #[test]
    fn sc26_warp_echo_consumed_across_capture_restoration_and_expires_cleanly() {
        use nightjar_desktop_media::stream::direct_motion::{PendingWarps, WARP_ECHO_TTL};

        let warps = PendingWarps::new();
        let t0 = Instant::now();

        // 1. SC26 warps cursor while virtual keyboard is open; keyboard then auto-closes and
        //    restores capture BEFORE SDL drains its queued `SDL_EVENT_MOUSE_MOTION` echo.
        warps.record(1089.6, 475.2, t0);

        // Synthetic touch/pen motion at the same position must NEVER consume the SC26 warp entry.
        let mut touch_motion = synth_sc26_stream_mouse_motion(1090.0, 475.0, 0.0, 0.0);
        touch_motion.motion.which = SDL_TOUCH_MOUSEID;
        assert!(!warps.consume_event_echo(&touch_motion, t0 + Duration::from_millis(5)));
        let mut pen_motion = synth_sc26_stream_mouse_motion(1090.0, 475.0, 0.0, 0.0);
        pen_motion.motion.which = SDL_PEN_MOUSEID;
        assert!(!warps.consume_event_echo(&pen_motion, t0 + Duration::from_millis(5)));

        // Queued Windows SDL warp echo arrives after capture restoration with rounded coordinates
        // and non-zero relative delta: MUST be consumed before stream dispatch!
        let warp_echo = synth_sc26_stream_mouse_motion(1090.0, 475.0, 129.6, -64.8);
        assert!(
            warps.consume_event_echo(&warp_echo, t0 + Duration::from_millis(8)),
            "queued SC26 warp echo after capture restoration must be consumed and never sent to remote stream"
        );

        // Subsequent real mouse motion at the exact same coordinate is NOT consumed.
        assert!(
            !warps.consume_event_echo(&warp_echo, t0 + Duration::from_millis(12)),
            "warp echo must only be consumed once"
        );

        // 2. Coalesced warps: older warp is also dropped when a newer warp's echo matches.
        warps.record(200.0, 300.0, t0 + Duration::from_millis(20));
        warps.record(450.0, 500.0, t0 + Duration::from_millis(22));
        let coalesced_echo = synth_sc26_stream_mouse_motion(450.0, 500.0, 250.0, 200.0);
        assert!(warps.consume_event_echo(&coalesced_echo, t0 + Duration::from_millis(25)));
        let older = synth_sc26_stream_mouse_motion(200.0, 300.0, 0.0, 0.0);
        assert!(!warps.consume_event_echo(&older, t0 + Duration::from_millis(26)));

        // 3. Platforms that emit no motion event for `SDL_WarpMouseInWindow` expire cleanly past TTL.
        warps.record(600.0, 400.0, t0 + Duration::from_millis(30));
        let late_real_motion = synth_sc26_stream_mouse_motion(600.0, 400.0, 10.0, 0.0);
        assert!(
            !warps.consume_event_echo(
                &late_real_motion,
                t0 + Duration::from_millis(30) + WARP_ECHO_TTL + Duration::from_millis(10)
            ),
            "unmatched pending SC26 warp must expire cleanly past TTL"
        );
        assert!(warps.is_empty());
    }

    #[test]
    fn sc26_controller_removal_cancels_held_overlay_button_with_zero_click() {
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

        let run_overlay = |gui: &mut Gui, time: f64, clicked: &mut bool| {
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
                    let rect = egui::Rect::from_center_size(
                        egui::Pos2::new(640.0, 360.0),
                        egui::Vec2::new(200.0, 64.0),
                    );
                    if ui.put(rect, egui::Button::new("Leave")).clicked() {
                        *clicked = true;
                    }
                },
            );
            out.textures_delta.clear();
        };

        run_overlay(&mut gui, 0.0, &mut clicked);

        // Case A: Controller removed / paused for USB arbitration emits `Sc26PointerEvent::Cancel`
        // while the overlay stays open (`route_local == true`).
        let _ = route_sc26_stream_pointer(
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
        run_overlay(&mut gui, 0.05, &mut clicked);
        assert!(gui.ctx.input(|i| i.pointer.primary_down()));
        assert!(Sc26StreamPointerButtons::load(&gui).primary);

        let cancel_outcome = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Cancel],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert!(cancel_outcome.gui_changed);
        assert!(!Sc26StreamPointerButtons::load(&gui).any_held());
        run_overlay(&mut gui, 0.10, &mut clicked);
        assert!(!clicked, "controller removal cancel must not click button");
        assert!(gui.ctx.input(|i| !i.pointer.any_down()));
        assert_eq!(gui.ctx.input(|i| i.pointer.latest_pos()), None);

        // Case B: `SDL_EVENT_GAMEPAD_REMOVED` triggers direct cancellation (both Control Center
        // and virtual keyboard dispatch), and any stray trailing button-up is ignored.
        let _ = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Button {
                primary: true,
                down: true,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        run_overlay(&mut gui, 0.15, &mut clicked);
        assert!(gui.ctx.input(|i| i.pointer.primary_down()));

        let mut held = Sc26StreamPointerButtons::load(&gui);
        assert!(cancel_sc26_stream_pointer_buttons_in_gui(
            &mut gui, scale, &mut held
        ));
        held.store(&gui);
        let stray_up = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Button {
                primary: true,
                down: false,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        assert!(!stray_up.gui_changed);
        run_overlay(&mut gui, 0.20, &mut clicked);
        assert!(!clicked);
        assert!(gui.ctx.input(|i| !i.pointer.any_down()));

        // Case C: USB arbitration pauses the last SC26 (`has_sc26 == false`) while the overlay
        // stays open -> gate transitions false and cancels any held click with zero activation.
        let _ = route_sc26_stream_pointer(
            &[Sc26PointerEvent::Button {
                primary: true,
                down: true,
            }],
            true,
            scale,
            &mut gui,
            |ev, size| pads.apply_sc26_menu_pointer(ev, size, None),
        );
        run_overlay(&mut gui, 0.25, &mut clicked);
        assert!(gui.ctx.input(|i| i.pointer.primary_down()));

        let paused_gate = Sc26StreamPointerGate {
            sc26_route_local: true,
            away: false,
            focused: true,
            has_sc26: false,
            sends_controllers: true,
            audio_only: false,
            menu_visible: true,
            curtain_takes_pointer: false,
            pc_keyboard_visible: false,
            radial_wheel_visible: false,
        };
        assert!(!paused_gate.allowed());
        let paused_outcome =
            route_sc26_stream_pointer(&[], paused_gate.allowed(), scale, &mut gui, |ev, size| {
                pads.apply_sc26_menu_pointer(ev, size, None)
            });
        assert!(paused_outcome.gui_changed);
        assert!(!Sc26StreamPointerButtons::load(&gui).any_held());
        run_overlay(&mut gui, 0.30, &mut clicked);
        assert!(!clicked);
        assert!(gui.ctx.input(|i| !i.pointer.any_down()));
    }
}
