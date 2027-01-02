//! Main-loop worker event pump, screensaver policy, launch curtain progression, and 1-second
//! stream health / TV decoder lag monitoring.

use std::sync::Arc;
use std::time::{Duration, Instant};

use nightjar_core::control::ClientMessage;
use nightjar_core::hosts::pairing::PairSecret;
use nightjar_core::http::NativeLibrary;
use nightjar_core::http::bitrate_trial::TrialError;
use nightjar_desktop_config::config::ClassicApps;
use nightjar_desktop_config::strings::{notice_shown, tr, trf};
use nightjar_desktop_ui::console::{Source, opens_on_home};
use nightjar_desktop_ui::hosts_model::{Apps, Art, merge_native};
use nightjar_desktop_ui::ui::doctor_card::copy;
use nightjar_desktop_ui::ui::{Command, Dialog, Failure, HdrCalibrationNotice, Screen};
use nightjar_policy::health::TrialRefused;
use nightjar_policy::http::AppRole;

use crate::decoder_limit::{LARGE_PICTURE_KBPS, Mode, Refused, beyond_documented, refuse};
use crate::logf;
use crate::stream;
use crate::text_follow;

use super::overlay::{MenuPage, Overlay};
use super::session::stream_controls_hint;
use super::{
    ART_RETRY_INTERVAL, AddedPc, App, Event, LAUNCHER_AWAKE, LaunchSpec, Launcher, UiHosts,
};

/// Why the calibration page shows its preview. `None` while the TV shows the pictures and while the
/// page waits for the decoder, when it stays black.
pub(super) fn tv_calibration_notice(hdr_display: bool, failed: bool) -> HdrCalibrationNotice {
    if !hdr_display {
        HdrCalibrationNotice::TvWithoutHdr
    } else if failed {
        HdrCalibrationNotice::TvHdrFailed
    } else {
        HdrCalibrationNotice::None
    }
}

pub(super) fn pause_host_polling(background: bool, connecting: bool, running: bool) -> bool {
    background || connecting || running
}

impl<'a> App<'a> {
    pub fn pump(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            self.on_event(event);
        }
        self.finish_media_failure();
        if self
            .overlay
            .toast
            .as_ref()
            .is_some_and(|(text, at)| at.elapsed() > notice_shown(text))
        {
            self.overlay.toast = None;
            self.dirty = true;
        }
        if self
            .guide_check_until
            .is_some_and(|until| Instant::now() >= until)
        {
            self.guide_check_until = None;
        }
        if let Some(running) = &mut self.running {
            running.media.flush_phase_actions(|action| {
                let report = match action {
                    crate::phase::PhaseAction::Report(report) => report,
                    crate::phase::PhaseAction::Release => {
                        rubylight_protocol::phase_lock::Report::RELEASE
                    }
                };
                running
                    .session
                    .send(ClientMessage::PhaseLockReport(report))
                    .is_ok()
            });
            if running.media.stalled() != self.overlay.stalled {
                self.overlay.stalled = !self.overlay.stalled;
                self.dirty = true;
            }
            running.rooted.hdr(running.media.hdr_active());
        } else if self.connecting.is_none() {
            self.rooted.no_stream_follows();
        }
        self.repeat_navigation();
        let changed_pads = self.pads.poll_dualsense_routes();
        if !changed_pads.is_empty() {
            self.pads_view = self.pads.view();
            self.dirty = true;
            if let Some(running) = &self.running {
                let pads = &self.pads;
                running.session.input(|q| {
                    for id in changed_pads {
                        pads.announce(q, id);
                    }
                });
            }
        }
        if self.running.is_some() {
            let still = self.overlay.open || self.background;
            self.pads.keep_rumbling(self.sdl, Instant::now(), still);
            if let Some(running) = &mut self.running {
                let status = self.pads.controller_audio_status();
                if status != running.controller_audio_status.0
                    || running.controller_audio_status.1.elapsed() >= Duration::from_secs(1)
                {
                    for (index, &flags) in status.iter().enumerate() {
                        if flags != 0 || running.controller_audio_status.0[index] != 0 {
                            let _ = running.session.send(ClientMessage::ControllerAudioStatus {
                                controller: index as u16,
                                flags,
                            });
                        }
                    }
                    running.controller_audio_status = (status, Instant::now());
                }
            }
            if self.overlay.telemetry.is_some() {
                self.poll_clock_probe();
            }
            let previous = self.overlay.sample;
            self.update_stats();
            if previous != self.overlay.sample {
                self.smooth_network_loss();
            }
        }
        if self.overlay.rates.unanswered(Instant::now()) {
            self.overlay.bitrate_busy = false;
            self.bitrate_answered(Err(tr("the PC did not answer").to_owned()), false);
        }
        self.tip_step();
        self.follow_curtain();
        self.hold_ok_tick(Instant::now());
        if !self.background {
            self.wake_step(Instant::now());
        }
        // Sees the background itself, and ends a start that was waiting.
        self.open_play_step();
        // A held Guide opens the Control Center once held long enough; a short press goes to the PC.
        if self.streaming_input()
            && let Some(running) = &self.running
        {
            let pads = &mut self.pads;
            let now = Instant::now();
            let mut open = false;
            running.session.input(|q| open = pads.guide_tick(q, now));
            if open {
                self.open_menu();
            }
        }
        if self.running.is_some() && self.overlay.curtain.is_none() {
            self.poll_guests();
            self.poll_doctor();
            self.poll_frame_generation();
        }
        if self.streaming_input()
            && let Some(running) = &self.running
        {
            let now = Instant::now();
            if self.pads.mouse_next_tick_in(now) == Some(Duration::ZERO) {
                let pads = &mut self.pads;
                running.session.input(|q| pads.mouse_tick(q, now));
            }
        }
        if self
            .overlay
            .shortcut_held
            .as_ref()
            .is_some_and(|playback| playback.deadline() <= Instant::now())
        {
            self.advance_shortcut(Instant::now(), false);
        }
        self.sync_stream_input_mode();
        self.sync_pad_grab();
        self.sync_hdr_calibration();
        self.sync_screensaver();
        self.sync_host_polling();
        if !self.background {
            self.sync_search(Instant::now());
        }
    }

    /// Whether the calibration page shows and its test pictures can. A TV without HDR10 gets the
    /// page's preview, and so does a smaller one than 4K that does not say whether it has it
    /// (`recommended_hdr`): a preview does no harm, a wrong HDR picture leads to wrong values.
    fn wants_hdr_calibration(&self) -> bool {
        !self.background
            && self.running.is_none()
            && self.connecting.is_none()
            && self.launcher.screen == Screen::HdrCalibration
            && self.launcher.hdr_display
    }

    /// When the calibration page needs the next step without any input.
    pub(super) fn hdr_calibration_due(&self) -> Option<Instant> {
        let within = |ms| Some(Instant::now() + Duration::from_millis(ms));
        if self.hdr_cal.active() {
            // The TV's player tells of an error at any time and wakes nobody.
            self.hdr_cal.next_flush_at().or_else(|| within(500))
        } else if self.wants_hdr_calibration() && !self.hdr_cal.failed() {
            within(50)
        } else {
            None
        }
    }

    /// Reconciles NDL HDR10 calibration plane ownership with `Screen::HdrCalibration` and flushes
    /// any pending pattern burst frames.
    pub(super) fn sync_hdr_calibration(&mut self) {
        // A stream that just ended may still be giving the decoder back.
        let want_active = self.wants_hdr_calibration() && crate::stream::decoder_free();
        let was_active = self.hdr_cal.active();
        let pattern = self.launcher.hdr_calibration.pattern();
        let output_hdr = self.hdr_cal.sync(want_active, &pattern);
        let notice = tv_calibration_notice(self.launcher.hdr_display, self.hdr_cal.failed());
        if self.launcher.hdr_calibration_output_hdr != output_hdr
            || self.launcher.hdr_calibration_notice != notice
        {
            self.launcher.hdr_calibration_output_hdr = output_hdr;
            self.launcher.hdr_calibration_notice = notice;
            self.dirty = true;
        }
        if was_active != self.hdr_cal.active() {
            self.dirty = true;
        }
    }

    /// Keeps looking for a first PC, and tells the pages whether a search runs and could find one.
    fn sync_search(&mut self, now: Instant) {
        let empty = self.model.list.is_empty();
        self.hosts.keep_searching(empty, now);
        let searching = self.hosts.searching();
        let offline = empty && !nightjar_core::route::on_a_network();
        if self.model.discovering != searching || self.launcher.network.offline != offline {
            self.model.discovering = searching;
            self.launcher.network.offline = offline;
            self.dirty = true;
        }
    }

    /// Reconcile here so disconnect, a failed connection and reconnect all
    /// restore polling without separate bookkeeping at every exit.
    pub(super) fn sync_host_polling(&mut self) {
        let paused = pause_host_polling(
            self.background,
            self.connecting.is_some(),
            self.running.is_some(),
        );
        if paused != self.polling_paused {
            self.polling_paused = paused;
            self.hosts.set_polling_paused(paused);
        }
    }

    fn sync_screensaver(&mut self) {
        let now = Instant::now();
        let streaming = self.streaming();
        if self.was_streaming && !streaming {
            self.launcher_awake_until = Some(now + LAUNCHER_AWAKE);
        }
        self.was_streaming = streaming;
        if self.launcher_awake_until.is_some_and(|until| now >= until) {
            self.launcher_awake_until = None;
        }
        let want_awake = streaming
            || self.launcher_awake_until.is_some()
            || (!self.background && self.launcher.screen == Screen::HdrCalibration);
        if self.screen_awake_applied != Some(want_awake) {
            self.sdl.keep_screen_awake(want_awake);
            self.screen_awake_applied = Some(want_awake);
        }
    }

    /// A PC added by hand is there to be paired: start that at once, unless the player has moved on.
    fn added(&mut self, pc: &AddedPc) {
        let unpaired = self
            .id_of(&pc.uuid)
            .filter(|id| self.model.get(*id).is_some_and(|host| !host.paired()));
        match unpaired {
            Some(host) if self.may_ask_to_pair() => self.command(Command::Pair(host)),
            _ => self.launcher.toast(trf("{} was added.", &[&pc.name])),
        }
    }

    /// Nothing else is open that a PIN would cover.
    fn may_ask_to_pair(&self) -> bool {
        matches!(self.launcher.dialog, Dialog::None)
            && self.connecting.is_none()
            && self.running.is_none()
    }

    fn on_event(&mut self, event: Event) {
        if let Some(session_id) = event.stream_session_id()
            && self.is_connecting_session(session_id)
            && let Some(connecting) = self.connecting.as_mut()
        {
            if connecting.pending_events.len() < 256
                || matches!(event, Event::StreamEnded { .. } | Event::AccessEnded { .. })
            {
                connecting.pending_events.push(event);
            }
            return;
        }
        match event {
            Event::InviteCode(shown) => {
                if let Dialog::Inviting { code, .. } = &mut self.launcher.dialog {
                    *code = Some(shown);
                    self.dirty = true;
                }
            }
            Event::Invited { result } => {
                if matches!(self.launcher.dialog, Dialog::Inviting { .. }) {
                    self.launcher.dialog = Dialog::None;
                }
                self.sync_model();
                match result {
                    Ok((uuid, name)) => {
                        if let Some(id) = self.id_of(&uuid) {
                            self.ensure_apps(id, true);
                            self.launcher.open(Screen::Apps(id));
                        }
                        self.launcher.notify(
                            tr("Invite accepted"),
                            trf(
                                "{} is on your list now. Join a game someone plays there; they let you in.",
                                &[&name],
                            ),
                        );
                    }
                    Err(error) => {
                        let failure = nightjar_core::internet::path_failure(&error);
                        self.launcher.notify(
                            tr("Could not join over the internet"),
                            nightjar_desktop_ui::hosts_model::invite_error(&error, failure),
                        );
                    }
                }
                self.dirty = true;
            }
            Event::HostsChanged => self.sync_model(),
            Event::Panel { display, hdr } => {
                self.launcher.display = display;
                self.launcher.hdr_display = hdr;
                self.dirty = true;
            }
            Event::MouseTaken => self.usb_mouse_taken(),
            Event::SystemLanguage(language) => {
                self.launcher.system_languages = vec![language];
                self.dirty = true;
            }
            #[cfg(any(feature = "root", test))]
            Event::Rooted(news) => {
                let streams = self.connecting.is_some() || self.running.is_some();
                if news == crate::rooted::News::OfferRestore && !streams {
                    self.launcher.ask_after(Dialog::ConfirmWebosGameModeRestore);
                }
                self.dirty = true;
            }
            Event::Added { address, result } => {
                self.sync_model();
                match result {
                    Ok(pc) => self.added(&pc),
                    // Never behind a stream, where the form would wait unseen.
                    Err(e) if self.connecting.is_some() || self.running.is_some() => {
                        logf!("the PC at {address} was not added: {e}");
                    }
                    // The typed address stays: one wrong digit is not the whole address again.
                    Err(e) => self.launcher.ask_after(Dialog::AddHost {
                        text: address,
                        error: Some(e),
                    }),
                }
                self.dirty = true;
            }
            Event::PairAgain { uuid } => {
                if let Some(host) = self.id_of(&uuid).filter(|_| self.may_ask_to_pair()) {
                    let pin = self.show_pin(host);
                    self.hosts.pair_renewed(&uuid, PairSecret::Pin(pin));
                }
                self.dirty = true;
            }
            Event::Paired {
                uuid,
                attempt,
                result,
            } => {
                self.sync_model();
                if let Some(id) = self.id_of(&uuid)
                    && pairing_ended(&mut self.launcher, &self.hosts.pairing, id, attempt, result)
                {
                    self.ensure_apps(id, true);
                }
                self.dirty = true;
            }
            Event::Apps {
                uuid,
                result,
                cancel,
            } => {
                let Some(result) = current_library(&cancel, result) else {
                    return;
                };
                if let Some(id) = self.id_of(&uuid)
                    && let Some(host) = self.model.get_mut(id)
                {
                    match result {
                        Ok((mut apps, info)) => {
                            apps.sort_by_key(|a| a.host_index.unwrap_or(u32::MAX));
                            let mut info = *info;
                            merge_native(&mut info, host.native.capabilities.as_ref());
                            host.info = Some(info);
                            // Home's games for a PC without the native library, kept for when it is off.
                            if host.native_api() {
                                host.set_classic_apps(None);
                            } else if host.record.server_certificate.is_some() {
                                let classic = ClassicApps::of(&apps);
                                if host.set_classic_apps(Some(classic.clone()))
                                    && let Err(e) = self.store.save_classic_apps(&uuid, &classic)
                                {
                                    logf!("saving the games of {uuid} failed: {e}");
                                }
                            }
                            host.apps = Apps::Loaded(Arc::new(apps));
                        }
                        // A loaded list stays: the PC may be away only for a moment, and Reconnect
                        // finds its game there.
                        Err(e) if matches!(host.apps, Apps::Loaded(_)) => {
                            logf!("reading the games of {uuid} again failed: {e}");
                            if matches!(self.launcher.dialog, Dialog::None)
                                && self.connecting.is_none()
                            {
                                self.launcher.toast(e);
                            }
                        }
                        Err(e) => host.apps = Apps::Failed(e),
                    }
                    self.dirty = true;
                }
            }
            Event::Cover {
                uuid,
                app_id,
                version,
                image,
                prepared,
            } => {
                let Some(id) = self.id_of(&uuid) else {
                    return;
                };
                let egui = self.egui.clone();
                if let Some(host) = self.model.get_mut(id)
                    && host.art_versions.get(&app_id) == Some(&version)
                    // The disk cache already has the result of a request overtaken by a stream.
                    && !matches!(host.art.get(&app_id), Some(Art::Dropped))
                {
                    let art = egui.load_texture(
                        format!("art-{id}-{app_id}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    nightjar_desktop_ui::ambient::register_prepared(&egui, art.id(), prepared);
                    Arc::make_mut(&mut host.art).insert(app_id, Art::Ready(art));
                    self.art_landed = true;
                    self.dirty = true;
                }
            }
            Event::Native { uuid, result } => {
                let Some(id) = self.id_of(&uuid) else {
                    return;
                };
                if let Some(host) = self.model.get_mut(id) {
                    host.native.loading = false;
                    let mut library_read = false;
                    match result {
                        Ok(read) => {
                            let read = *read;
                            host.native.error = None;
                            host.native.pairing_requests = read.pairing_requests;
                            host.native.update = read.update;
                            if let Some(info) = host.info.as_mut() {
                                merge_native(info, Some(&read.capabilities));
                            }
                            host.native.capabilities = Some(read.capabilities);
                            if let Some(NativeLibrary {
                                library,
                                last_played,
                                playtime_minutes,
                                collections,
                                ..
                            }) = read.library
                            {
                                host.native.library = Some(Arc::new(library));
                                host.native.last_played = Arc::new(last_played);
                                host.native.playtime_minutes = Arc::new(playtime_minutes);
                                host.native.collections = Arc::new(collections);
                                host.native.library_live = true;
                                host.set_classic_apps(None);
                                library_read = true;
                            }
                            match read.session {
                                Ok(session) => host.native.session = Some(session),
                                Err(e) => host.native.error = Some(e),
                            }
                        }
                        Err(e) => {
                            host.native.pairing_requests.clear();
                            host.native.error = Some(e);
                        }
                    }
                    if library_read
                        && self.connecting.is_none()
                        && self.running.is_none()
                        && opens_home(self.just_started, &self.launcher, &self.model)
                    {
                        self.just_started = false;
                        self.launcher.go(Screen::Home);
                    }
                    self.dirty = true;
                }
            }
            Event::CoverMissing {
                uuid,
                app_id,
                version,
            } => {
                if let Some(id) = self.id_of(&uuid)
                    && let Some(host) = self.model.get_mut(id)
                    && host.art_versions.get(&app_id) == Some(&version)
                {
                    Arc::make_mut(&mut host.art).insert(app_id, Art::Missing);
                    Arc::make_mut(&mut host.art_retry).remove(&app_id);
                    self.dirty = true;
                }
            }
            Event::CoverFailed {
                uuid,
                app_id,
                version,
            } => {
                if let Some(id) = self.id_of(&uuid)
                    && let Some(host) = self.model.get_mut(id)
                    && host.art_versions.get(&app_id) == Some(&version)
                    && matches!(host.art.get(&app_id), Some(Art::Loading))
                {
                    Arc::make_mut(&mut host.art).insert(app_id, Art::Missing);
                    Arc::make_mut(&mut host.art_retry)
                        .insert(app_id, Instant::now() + ART_RETRY_INTERVAL);
                    self.dirty = true;
                }
            }
            Event::WideArt {
                uuid,
                app_id,
                version,
                art,
            } => {
                let egui = self.egui.clone();
                if let Some(id) = self.id_of(&uuid)
                    && let Some(host) = self.model.get_mut(id)
                    && host.hero_art_versions.get(&app_id) == Some(&version)
                    && !matches!(host.hero_art.get(&app_id), Some(Art::Dropped))
                {
                    let art = match art {
                        Some((image, prepared)) => {
                            let texture = egui.load_texture(
                                format!("wide-{id}-{app_id}"),
                                image,
                                egui::TextureOptions::LINEAR,
                            );
                            nightjar_desktop_ui::ambient::register_prepared(
                                &egui,
                                texture.id(),
                                prepared,
                            );
                            self.art_landed = true;
                            Art::Ready(texture)
                        }
                        None => Art::Missing,
                    };
                    Arc::make_mut(&mut host.hero_art).insert(app_id, art);
                    Arc::make_mut(&mut host.hero_art_retry).remove(&app_id);
                    self.dirty = true;
                }
            }
            Event::CardArt {
                uuid,
                app_id,
                version,
                image,
            } => {
                let egui = self.egui.clone();
                if let Some(id) = self.id_of(&uuid)
                    && let Some(host) = self.model.get_mut(id)
                    && host.card_art.awaits(app_id, &version)
                    && !matches!(host.card_art.art.get(&app_id), Some(Art::Dropped))
                {
                    let texture = image.map(|image| {
                        let linear = egui::TextureOptions::LINEAR;
                        egui.load_texture(format!("card-{id}-{app_id}"), image, linear)
                    });
                    self.art_landed |= texture.is_some();
                    host.card_art.land(app_id, texture, None);
                    self.dirty = true;
                }
            }
            Event::WideArtFailed {
                uuid,
                app_id,
                version,
                card: true,
            } => {
                if let Some(id) = self.id_of(&uuid)
                    && let Some(host) = self.model.get_mut(id)
                {
                    let again = Instant::now() + ART_RETRY_INTERVAL;
                    host.card_art.fail(app_id, &version, again);
                    self.dirty = true;
                }
            }
            Event::WideArtFailed {
                uuid,
                app_id,
                version,
                card: false,
            } => {
                if let Some(id) = self.id_of(&uuid)
                    && let Some(host) = self.model.get_mut(id)
                    && host.hero_art_versions.get(&app_id) == Some(&version)
                    && matches!(host.hero_art.get(&app_id), Some(Art::Loading))
                {
                    Arc::make_mut(&mut host.hero_art).insert(app_id, Art::Missing);
                    Arc::make_mut(&mut host.hero_art_retry)
                        .insert(app_id, Instant::now() + ART_RETRY_INTERVAL);
                    self.dirty = true;
                }
            }
            Event::Quit { uuid, result } => {
                if let Err(e) = result {
                    self.launcher.notify(tr("Could not quit the game"), e);
                }
                if let Some(id) = self.id_of(&uuid) {
                    self.hosts.refresh(&uuid);
                    self.load_apps(id);
                }
                self.dirty = true;
            }
            Event::ControlAction { uuid, result } => {
                if let Err(e) = result {
                    self.launcher.notify(tr("The PC action failed"), e);
                }
                if let Some(id) = self.id_of(&uuid) {
                    self.hosts.refresh(&uuid);
                    self.load_apps(id);
                }
                self.dirty = true;
            }
            Event::GameUpdate {
                uuid,
                store,
                title,
                result,
            } => {
                match result {
                    Ok(true) => {
                        self.toast(nightjar_desktop_ui::console::update_asked(&store, &title));
                    }
                    // Up to date or updating by now: the line on the page says so.
                    Ok(false) => {}
                    Err(e) => self.launcher.notify(tr("Could not update the game"), e),
                }
                // The library says what the store does: read it at the next turn.
                if let Some(host) = self.id_of(&uuid).and_then(|id| self.model.get_mut(id)) {
                    host.native.full_at = None;
                }
                self.dirty = true;
            }
            Event::RefreshHost { uuid } => {
                if let Some(id) = self.id_of(&uuid) {
                    self.hosts.refresh(&uuid);
                    self.load_apps(id);
                }
            }
            Event::Woke { host, run, result } => {
                if let Err(e) = result {
                    self.wake_not_sent(host, run, e);
                }
            }
            Event::Stage { session_id, stage } => {
                if self.is_connecting_session(session_id)
                    && let Some(connecting) = self.connecting.as_mut()
                {
                    connecting.view.stage = stage;
                    self.dirty = true;
                }
            }
            Event::StreamStarted {
                session_id,
                running,
            } => {
                if !self.is_connecting_session(session_id) {
                    // Cancelled or superseded while it started.
                    stream::stop(*running, None);
                    return;
                }
                let Some(connecting) = self.connecting.take() else {
                    stream::stop(*running, None);
                    return;
                };
                logf!("stream started: {} ({})", running.app_name, running.codec);
                let curtain_offered = running
                    .media
                    .offers(rubylight_protocol::launch_curtain::LAUNCH_CURTAIN_STATE_MESSAGE_TYPE);
                let curtain_native =
                    self.model
                        .get(connecting.launch.host)
                        .and_then(|h| h.native.capabilities.as_ref())
                        .is_some_and(|c| {
                            c.capabilities.features.iter().any(|f| {
                                f == nightjar_core::http::native_api::feature::LAUNCH_CURTAIN
                            })
                        });
                // The PC may have changed games since the launcher last read its app list.
                let (id, uuid) = &running.controller_game;
                let layers = self
                    .model
                    .get(connecting.launch.host)
                    .map(|host| host.record.mapping_layers(uuid, *id))
                    .unwrap_or_default();
                let pads = &mut self.pads;
                pads.set_layers(layers);
                running.session.input(|q| {
                    // Every stream starts with the controllers playing, not as a mouse.
                    pads.mouse_off(q);
                    pads.announce_all(q);
                });
                self.held_keys.clear();
                self.pads.held_mouse_buttons.clear();
                if !connecting.launch.intent.control_tile && !connecting.recovering {
                    self.remember_game(&running);
                }
                self.running_launch = Some(connecting.launch);
                let kept_start = self.launcher.kept_start();
                super::render::trim_stream_art(
                    &mut self.model,
                    &self.egui,
                    (connecting.launch.host, connecting.launch.app),
                    kept_start.is_some(),
                );
                self.art_used.clear();
                self.art_landed = false;
                self.overlay = Overlay {
                    bitrate_kbps: running.bitrate_kbps,
                    curtain_native,
                    ..Overlay::default()
                };
                self.overlay.guests.reader = nightjar_core::http::GuestReader::new(
                    running
                        .media
                        .offers(rubylight_protocol::guests_changed::GUESTS_CHANGED_MESSAGE_TYPE),
                );
                self.overlay.suspend.offered = running
                    .media
                    .offers(rubylight_protocol::quick_suspend::QUICK_SUSPEND_MESSAGE_TYPE);
                self.overlay.replay.offered = running
                    .media
                    .offers(rubylight_protocol::stream_dvr::DVR_STATE_MESSAGE_TYPE);
                if self.overlay.suspend.offered {
                    let request = self
                        .overlay
                        .suspend
                        .request(rubylight_protocol::quick_suspend::Op::QueryState);
                    let _ = running.session.send(ClientMessage::QuickSuspend(request));
                }
                if self.overlay.replay.offered {
                    let request = self
                        .overlay
                        .replay
                        .request(rubylight_protocol::stream_dvr::Op::QueryState);
                    let _ = running.session.send(ClientMessage::StreamDvr(request));
                }
                self.overlay.rates.offered = running
                    .media
                    .offers(rubylight_protocol::rate_change::RATE_CHANGE_MESSAGE_TYPE);
                if running.auto_rate
                    && running
                        .media
                        .offers(rubylight_protocol::control::LINK_NOTICE_MESSAGE_TYPE)
                {
                    let _ = running.session.send(ClientMessage::LinkNoticeRequest(
                        rubylight_protocol::control::LinkNoticeRequest { enabled: true },
                    ));
                }
                if self.overlay.rates.offered {
                    let query = self.overlay.rates.query();
                    let _ = running.session.send(ClientMessage::RateChange(query));
                }
                self.text_follow = Default::default();
                self.keyboard_explained = false;
                let reported = running
                    .media
                    .offers(rubylight_protocol::text_input::TEXT_INPUT_MESSAGE_TYPE)
                    && running.role != AppRole::RemoteMonitor;
                match text_follow::refusal(
                    self.stream_follows_text,
                    reported,
                    self.sdl.has_screen_keyboard(),
                ) {
                    None => {
                        let request = ClientMessage::TextInputRequest(text_follow::REQUEST);
                        match running.session.send(request) {
                            Ok(()) => logf!("text fields: the TV's keyboard follows the PC's"),
                            Err(error) => logf!("text fields: could not ask the PC: {error}"),
                        }
                    }
                    Some(why) => logf!("text fields: not followed: {why}"),
                }
                let mut curtain = nightjar_policy::launch_curtain::Curtain::new(Instant::now());
                if running.role == AppRole::Stream && curtain.offered(curtain_offered).is_none() {
                    self.overlay.curtain = Some(curtain);
                    self.overlay.curtain_kept = kept_start;
                } else {
                    self.release_curtain_art();
                }
                let mut running = *running;
                let recovered = running.recovery.as_mut().and_then(|b| b.take_video_restored())
                    .map(|restored| {
                        let simpler = tr("Video stopped, so this stream uses a simpler picture. The next one uses your settings again.");
                        if restored {
                            format!("{simpler}\n{}", tr("Nightjar undid the last automatic change after video stopped."))
                        } else {
                            simpler.to_owned()
                        }
                    });
                let notice = running.notice.clone();
                let steam_account_kept = running.steam_account_kept.take();
                if running.role != AppRole::InputOnly {
                    let hdr = running.media.hdr_active();
                    running.rooted = self.rooted.stream(&self.launcher.settings, hdr);
                }
                self.running = Some(running);
                self.sync_telemetry();
                self.sync_stream_input_mode();
                nightjar_desktop_ui::theme::set_over_video(&self.egui, true);
                self.launcher.finish_plugins();
                // Whose saves the game opens comes before everything else.
                let mut toast = steam_account_kept.or(recovered).or(notice);
                if toast.is_none() {
                    // The first game says it once, in the words of the connecting screen.
                    let first = connecting.view.hint.clone();
                    let first = first.filter(|_| !self.launcher.settings.menu_hint_shown);
                    if first.is_some() {
                        self.launcher.settings.menu_hint_shown = true;
                        // Written when Nightjar leaves the screen, not while the stream starts.
                        self.launcher.settings_dirty = true;
                    }
                    toast =
                        stream_start_controls_toast(self.stream_shows.hide_warnings, first, || {
                            stream_controls_hint(
                                self.input_source,
                                self.pads.start_back_count(),
                                self.stream_capture_system_keys,
                            )
                        });
                }
                if let Some(text) = toast {
                    self.overlay.toast = Some((text, Instant::now()));
                }
                self.dirty = true;
                // Replay any control events that arrived before `StreamStarted` landed on the UI thread.
                for pending in connecting.pending_events {
                    self.on_event(pending);
                }
            }
            Event::ConfirmReplace {
                session_id,
                played,
                pause,
            } => {
                if self.is_connecting_session(session_id)
                    && let Some(connecting) = self.connecting.take()
                {
                    self.restore_pads();
                    if self.occupied_at_start() {
                        return;
                    }
                    let (running, played_on) = match played {
                        Some(played) => (played.app.title, Some(played.device)),
                        None => (
                            self.model.get(connecting.launch.host).map_or_else(
                                || tr("the running app").to_owned(),
                                nightjar_desktop_ui::ui::running_name,
                            ),
                            None,
                        ),
                    };
                    let can_pause = pause.is_some();
                    let running = pause.as_ref().map_or(running, |p| p.title().to_owned());
                    self.pending_replace = Some((connecting.launch, pause));
                    self.launcher.ask(Dialog::ConfirmReplace {
                        app: connecting.view.app,
                        running,
                        played_on,
                        can_pause,
                    });
                    self.dirty = true;
                }
            }
            Event::StreamFailed {
                session_id,
                message,
                failure,
            } => {
                if self.is_connecting_session(session_id)
                    && let Some(connecting) = self.connecting.take()
                {
                    self.restore_pads();
                    let missing = matches!(failure, stream::StartFailure::AppMissing);
                    if connecting.guarded && !missing {
                        self.failed = None;
                        self.launcher
                            .message(tr("The stream could not start"), message);
                        self.dirty = true;
                        return;
                    }
                    self.failed = match failure {
                        stream::StartFailure::AppMissing => None,
                        stream::StartFailure::Video(picture) => {
                            if self.retry_local_video(connecting.launch, picture) {
                                return;
                            }
                            Some(connecting.launch.again())
                        }
                        stream::StartFailure::Other => Some(connecting.launch),
                    };
                    self.launcher.connection_failed(
                        connecting.view,
                        message,
                        Some(connecting.mode),
                        if missing {
                            Failure::AppMissing
                        } else if connecting.recovering {
                            Failure::Reconnect
                        } else {
                            Failure::Start
                        },
                    );
                    self.dirty = true;
                }
            }
            Event::StreamMoved { session_id, device } => {
                if self.is_connecting_session(session_id)
                    && let Some(connecting) = self.connecting.take()
                {
                    logf!("the game to resume plays on another device");
                    self.restore_pads();
                    if self.occupied_at_start() {
                        return;
                    }
                    let LaunchSpec { host, app, .. } = connecting.launch;
                    self.launcher
                        .ask_after(Dialog::NowPlaying { host, app, device });
                    self.dirty = true;
                }
            }
            Event::PlayedElsewhere { session_id, read } => {
                if self.is_connecting_session(session_id)
                    && let Some(connecting) = self.connecting.take()
                {
                    self.restore_pads();
                    if self.occupied_at_start() {
                        return;
                    }
                    self.played_elsewhere(connecting.launch, &read);
                    self.dirty = true;
                }
            }
            Event::AccessEnded { session_id } => {
                if self.is_running_session(session_id) {
                    self.end_stream(false, None);
                    self.tip_due.now = false;
                    self.launcher.access_ended();
                }
            }
            Event::StreamEnded {
                session_id,
                code,
                reason,
            } => {
                if self.is_running_session(session_id)
                    && (code == 0 || !self.finish_media_failure())
                {
                    self.stream_dropped(code, reason);
                }
            }
            Event::Rumble {
                session_id,
                controller,
                low,
                high,
            } => {
                if self.is_running_session(session_id) {
                    self.pads.rumble(self.sdl, controller, low, high);
                }
            }
            Event::TriggerRumble {
                session_id,
                controller,
                left,
                right,
            } => {
                if self.is_running_session(session_id) {
                    self.pads.rumble_triggers(self.sdl, controller, left, right);
                }
            }
            Event::Led {
                session_id,
                controller,
                rgb,
            } => {
                if self.is_running_session(session_id) {
                    self.pads.set_led(self.sdl, controller, rgb);
                }
            }
            Event::AdaptiveTriggers {
                session_id,
                controller,
                event_flags,
                type_left,
                type_right,
                left,
                right,
            } => {
                if self.is_running_session(session_id) {
                    self.pads.adaptive_triggers(
                        controller,
                        event_flags,
                        type_left,
                        type_right,
                        &left,
                        &right,
                    );
                }
            }
            Event::Motion {
                session_id,
                controller,
                kind,
                rate_hz,
            } => {
                if self.is_running_session(session_id) {
                    self.pads.set_motion(self.sdl, controller, kind, rate_hz);
                }
            }
            Event::ConnectionPoor { session_id, poor } => {
                if self.is_running_session(session_id) && self.overlay.poor != poor {
                    self.overlay.poor = poor;
                    self.dirty = true;
                }
            }
            Event::PageAnswered => self.dirty = true,
            Event::Toast(text) => self.toast(text),
            Event::SaveFailed { what, error } => self.save_failed(what, &error),
            Event::GuestsChanged { session_id } => {
                if self.is_running_session(session_id) {
                    self.overlay.guests.reader.changed();
                }
            }
            Event::Guests { session_id, answer } => {
                if !self.is_running_session(session_id) {
                    return;
                }
                for line in self.overlay.guests.answered(answer, Instant::now()) {
                    self.toast(line);
                }
                if let Some(action) = self.overlay.guests.take_pending() {
                    self.guest_action(action);
                }
                if let Some(name) = self.overlay.guests.take_prompt() {
                    if !self.overlay.open {
                        self.open_menu();
                    }
                    if self.overlay.page == MenuPage::Grid {
                        self.overlay.select_guests = true;
                    } else {
                        self.toast(trf("{} wants to join your game", &[&name]));
                    }
                }
                if self.overlay.open {
                    self.dirty = true;
                }
            }
            Event::HostAudio { session_id, answer } => {
                if !self.is_running_session(session_id) {
                    return;
                }
                if let Err(text) = self.overlay.host_audio.answered(answer) {
                    self.toast(text);
                }
                if self.overlay.open {
                    self.dirty = true;
                }
            }
            Event::Power(crate::power::Answer::Power {
                uuid,
                ask,
                name,
                action,
                confirmed,
                result,
            }) => {
                let Some(id) = self.id_of(&uuid) else {
                    return;
                };
                if let Some(at) = result.as_ref().ok().and_then(|step| step.handed()) {
                    self.handed.insert(ask, at);
                }
                match action {
                    None => self.launcher.sleep_answered(
                        id,
                        ask,
                        &name,
                        confirmed,
                        result.map(|s| s.sleep()),
                    ),
                    Some(action) => self.launcher.pc_power_answered(
                        id,
                        ask,
                        &name,
                        action,
                        confirmed,
                        result.map(|s| s.pc_power()),
                    ),
                }
                if confirmed {
                    // The PC goes away: read it again soon.
                    self.hosts.refresh(&uuid);
                }
                self.dirty = true;
            }
            Event::Power(crate::power::Answer::Update { uuid, name, result }) => {
                if let Some(id) = self.id_of(&uuid) {
                    let done = !matches!(
                        result,
                        Ok(nightjar_desktop_ui::hosts_model::UpdateStep::Started(_)
                            | nightjar_desktop_ui::hosts_model::UpdateStep::Waiting(_))
                    );
                    self.launcher.update_answered(id, &name, result);
                    if done {
                        if let Some(host) = self.model.get_mut(id) {
                            host.native.full_at = None;
                        }
                        self.hosts.refresh(&uuid);
                        self.sync_model();
                    }
                    self.dirty = true;
                }
            }
            Event::PairingAnswer {
                uuid,
                request,
                name,
                denied,
                result,
            } => {
                if let Some(id) = self.id_of(&uuid) {
                    self.launcher
                        .pairing_answered(id, &request, &name, denied, result);
                    // The list of devices waiting is read again with the host's other news.
                    if let Some(host) = self.model.get_mut(id) {
                        host.native.full_at = None;
                    }
                    self.sync_model();
                    self.dirty = true;
                }
            }
            Event::TextField { session_id, kind } => {
                if self.is_running_session(session_id) {
                    self.follow_text_field(kind);
                }
            }
            Event::Suspend { session_id, report } => {
                if !self.is_running_session(session_id) {
                    return;
                }
                if let Some(line) = self.overlay.suspend.answered(report) {
                    self.toast(line);
                } else if self.overlay.open {
                    self.dirty = true;
                }
            }
            Event::ReplayState { session_id, report } => {
                if self.is_running_session(session_id) {
                    self.overlay.replay.state(report);
                    if self.overlay.open {
                        self.dirty = true;
                    }
                }
            }
            Event::ReplayClip { session_id, clip } => {
                if self.is_running_session(session_id) {
                    let line = self.overlay.replay.clip(&clip);
                    self.toast(line);
                }
            }
            Event::Curtain { session_id, state } => {
                if self.is_running_session(session_id)
                    && let Some(c) = self.overlay.curtain.as_mut()
                {
                    c.heard(Instant::now(), state);
                    self.dirty = true;
                }
            }
            Event::Bitrate { session_id, result } => {
                if !self.is_running_session(session_id) {
                    return;
                }
                self.overlay.bitrate_busy = false;
                self.bitrate_answered(result, false);
            }
            Event::LinkNotice { session_id, notice } => {
                if self.is_running_session(session_id)
                    && notice.limited()
                    && self.running.as_ref().is_some_and(|stream| stream.auto_rate)
                {
                    self.note_reduction(notice.ceiling_kbps, notice.current_kbps);
                }
            }
            Event::HealthTrial {
                session_id,
                outcome,
            } => {
                if !self.is_running_session(session_id) {
                    return;
                }
                self.overlay.bitrate_busy = false;
                match outcome.result {
                    Ok(applied) => {
                        self.overlay
                            .auto_trial
                            .applied(outcome.undo, outcome.live_kbps, applied);
                        self.overlay.bitrate_kbps = applied;
                        if outcome.undo {
                            self.toast(trf("PC applied {} Mbps", &[&copy::mbps(applied)]));
                        } else {
                            self.note_reduction(outcome.live_kbps, applied);
                        }
                    }
                    Err(TrialError::Refused(TrialRefused::Replaced)) if outcome.undo => {
                        self.overlay.auto_trial.clear();
                        self.toast(tr("The PC’s bitrate has changed since the trial. Undo was cancelled to preserve that change.").to_owned());
                    }
                    Err(error) => {
                        logf!("automatic bitrate trial: {error:?}");
                        if outcome.undo {
                            // The PC may answer next time. Keep the trial for another attempt.
                            self.bitrate_answered(
                                Err(tr("the PC did not answer").to_owned()),
                                true,
                            );
                        }
                    }
                }
            }
            Event::RateChange { session_id, result } => {
                if !self.is_running_session(session_id) {
                    return;
                }
                let started = self.running.as_ref().map_or(0, |r| r.bitrate_kbps);
                if let Some(result) = self.overlay.rates.answered(&result, started) {
                    self.overlay.bitrate_busy = false;
                    self.bitrate_answered(result, false);
                }
            }
            Event::Doctor { session_id, answer } => {
                if !self.is_running_session(session_id) {
                    return;
                }
                if let Some(result) = self.overlay.doctor.answered(answer, Instant::now()) {
                    self.bitrate_answered(result, true);
                }
                if self.overlay.open {
                    self.dirty = true;
                }
            }
        }
    }

    fn smooth_network_loss(&mut self) {
        let Some(running) = &self.running else { return };
        // Modern PCs send their own link reductions. Only a host without that controller
        // gets the doctor's one reversible step, and only while a solo Auto stream is moving.
        if running.auto_rate
            && running.runtime_bitrate
            && !self.background
            && !self.overlay.open
            && !self.overlay.tried
            && !self.overlay.bitrate_by_hand
            && !self.overlay.stalled
            && !self.overlay.doctor.applying()
            && !self.overlay.bitrate_busy
            && self.overlay.doctor_undo_kbps.is_none()
            && self.overlay.doctor.owner()
            && self.overlay.doctor.undo().is_none()
            && !running
                .media
                .offers(rubylight_protocol::control::LINK_NOTICE_MESSAGE_TYPE)
            && self
                .overlay
                .health
                .sustained_loss(self.overlay.started.elapsed().as_millis() as u64)
        {
            self.health_trial(false);
        }
    }

    fn note_reduction(&mut self, before: u32, applied: u32) {
        if applied > 0
            && applied < before
            && !self.overlay.bitrate_by_hand
            && !self.overlay.reduction_announced
            && !self.stream_shows.overlay
        {
            self.overlay.reduction_announced = true;
            self.toast(trf(
                "Lowered the bitrate to {} Mbps for smoother play.",
                &[&copy::mbps(applied)],
            ));
        }
    }

    /// The bitrate the PC changed the stream to, or why it did not. The PC's own `trial` ends with
    /// the stream and names the encoder's bitrate, so a reconnect keeps the one from before it.
    pub(super) fn bitrate_answered(&mut self, result: Result<u32, String>, trial: bool) {
        match result {
            Ok(kbps) => {
                self.overlay.bitrate_kbps = kbps;
                if let Some(running) = self.running.as_mut().filter(|_| !trial) {
                    running.bitrate_kbps = kbps;
                    running.bitrate_automatic &= !self.overlay.bitrate_by_hand;
                }
                self.overlay.next_start_kbps = self
                    .overlay
                    .bitrate_by_hand
                    .then(|| self.next_start_kbps())
                    .flatten();
                self.toast(trf("PC applied {} Mbps", &[&copy::mbps(kbps)]));
            }
            Err(e) => {
                let why = e.trim_end_matches('.');
                self.toast(trf("Bitrate not changed: {}.", &[&why]));
            }
        }
    }

    /// The curtain lifts once the host says the game is in front, the picture came and its
    /// watch ran out, saying why where the game is not (yet) there.
    fn follow_curtain(&mut self) {
        let (Some(running), Some(c)) = (&self.running, self.overlay.curtain.as_mut()) else {
            return;
        };
        let now = Instant::now();
        let before = c.view();
        if running
            .media
            .frames
            .load(std::sync::atomic::Ordering::Relaxed)
            > 0
        {
            c.picture(now);
        }
        c.tick(now);
        let changed = c.view() != before;
        let lift = c.lifted().cloned();
        if changed {
            self.dirty = true;
        }
        let Some(lift) = lift else {
            return;
        };
        self.overlay.curtain = None;
        self.release_curtain_art();
        self.sync_stream_input_mode();
        if let Some(words) = lift.notice() {
            let text = match lift.reason() {
                Some(reason) => format!("{} {reason}", tr(words.en)),
                None => tr(words.en).to_owned(),
            };
            self.toast(text);
        }
        self.dirty = true;
    }

    /// The launch curtain is up, or never came: nothing of a start is kept during play.
    pub(super) fn release_curtain_art(&mut self) {
        self.overlay.curtain_kept = None;
        if let Some(launch) = self.running_launch {
            let playing = (launch.host, launch.app);
            super::render::release_wide(&mut self.model, &self.egui, playing);
        }
    }

    /// Only the statistics switch subscribes. Opening the menu alone keeps normal playback.
    pub(super) fn sync_telemetry(&mut self) {
        let Some(running) = &self.running else {
            return;
        };
        let enabled =
            self.stream_shows.overlay && !self.background && running.role != AppRole::InputOnly;
        running.media.telemetry.sync(
            &mut self.overlay.telemetry,
            enabled,
            |kind| running.media.offers(kind),
            |request| {
                let _ = running.session.send(request);
            },
        );
        if !enabled {
            self.overlay.stats.clear();
        }
    }

    fn poll_clock_probe(&self) {
        let Some(running) = &self.running else {
            return;
        };
        let now_us = nightjar_core::session::now_us();
        match running.media.telemetry.begin_probe(now_us) {
            Some(crate::telemetry::ClockProbe::ClockSync) => {
                let _ = running.session.send_clock_sync_probe(now_us);
            }
            Some(crate::telemetry::ClockProbe::CaptureClock) => {
                let _ = running.session.send_capture_clock_probe(now_us);
            }
            None => {}
        }
    }

    fn update_stats(&mut self) {
        let Some(running) = &self.running else {
            return;
        };
        let now = Instant::now();
        if self
            .overlay
            .sample
            .is_some_and(|(at, ..)| now.duration_since(at) < Duration::from_secs(1))
        {
            return;
        }
        let stats = running.session.stats();
        let decoded = running
            .media
            .frames
            .load(std::sync::atomic::Ordering::Relaxed);
        let received = stats.video.frames_completed;
        let (rx_fps, dec_fps) = match self.overlay.sample {
            Some((at, r, d)) => {
                let dt = now.duration_since(at).as_secs_f64().max(0.001);
                (
                    received.saturating_sub(r) as f64 / dt,
                    decoded.saturating_sub(d) as f64 / dt,
                )
            }
            None => (0.0, 0.0),
        };
        let drops = stats.video.frame_drops;
        let loss_percent = self.overlay.sample.and_then(|(_, previous, _)| {
            frame_loss(
                received.saturating_sub(previous),
                drops.saturating_sub(self.overlay.health_drops),
            )
        });
        self.overlay.sample = Some((now, received, decoded));
        self.overlay.health_drops = drops;
        // Pictures waiting inside the TV (NDL's render buffer), beside the ones in Nightjar's queue.
        let frame_ms = 1000.0 / running.fps.max(1) as f32;
        if let Some(report) = running.media.take_query_report() {
            logf!("{report}");
        }
        let tv_buffer = running.media.take_render_buffer();
        let waiting =
            stats.decode_queue_len as f32 + tv_buffer.map_or(0.0, |(_, most)| most as f32);
        // Each stage a frame passes that Nightjar can see, this second.
        running.media.take_timing(&mut self.overlay.timing);
        let summary = self.overlay.timing.summary();
        let rtt_ms = stats.rtt.map(|(rtt, _)| rtt.as_secs_f32() * 1000.0);
        let sample = nightjar_policy::stats::Stats {
            now_ms: self.overlay.started.elapsed().as_millis() as u64,
            recent_video: rx_fps > 0.5,
            poor_connection: self.overlay.poor,
            fps: running.fps,
            loss_percent: self.overlay.health_loss.judge(
                stats.video.newest_frame,
                received,
                loss_percent,
            ),
            jitter_ms: stats.rtt.map(|(_, var)| var.as_secs_f32() * 1000.0),
            queue_ms: Some(waiting * frame_ms),
            received_fps: Some(rx_fps as f32),
            released_fps: Some(dec_fps as f32),
            host_p95_ms: summary.as_ref().and_then(|t| t.host.map(|(_, p95)| p95)),
            ..Default::default()
        };
        self.overlay.health.add(&sample);
        if running
            .session
            .packet_tick(stats.video, self.overlay.bitrate_kbps, sample.now_ms)
        {
            self.reconnect();
            return;
        }
        if self.launcher.settings.stream_tips {
            let large_kbps = self
                .overlay
                .large
                .tick(stats.video.large_frame_bytes, stats.video.large_frame_us);
            super::tips::tick(&mut self.overlay.tips, running, &sample, large_kbps);
        }
        let queue_ms = sample.queue_ms.unwrap_or(0.0);
        let submit_avg_ms = summary.as_ref().map(|t| t.submit_avg_ms);
        if !self.overlay.decoder_behind_warned {
            if self.overlay.started.elapsed() >= Duration::from_secs(5)
                && tv_decoder_behind_tick(
                    rx_fps,
                    dec_fps,
                    frame_ms,
                    queue_ms,
                    loss_percent.unwrap_or_default(),
                    submit_avg_ms,
                )
            {
                self.overlay.decoder_behind_ticks =
                    self.overlay.decoder_behind_ticks.saturating_add(1);
                if self.overlay.decoder_behind_ticks >= 4 {
                    self.overlay.decoder_behind_warned = true;
                    logf!(
                        "decoder: TV decoder falling behind ({}x{}@{} rx={rx_fps:.1} dec={dec_fps:.1} queue={queue_ms:.0}ms submit={:.1}ms)",
                        running.width,
                        running.height,
                        running.fps,
                        submit_avg_ms.unwrap_or(0.0),
                    );
                    // Only an older TV has a figure to go down to.
                    let picture = Mode {
                        width: running.width,
                        height: running.height,
                        fps: running.fps,
                    };
                    let too_much = (crate::ndl::legacy().is_some()
                        && beyond_documented(picture, running.bitrate_kbps))
                    .then_some(running.bitrate_kbps);
                    if too_much.is_some() {
                        refuse(Refused::Bitrate);
                        // The Control Center may be offering this bitrate for the next one.
                        let offered = self.overlay.next_start_kbps;
                        self.overlay.next_start_kbps = offered.and_then(|_| self.next_start_kbps());
                    }
                    let hide = self.stream_shows.hide_warnings;
                    if let Some(warning) = tv_decoder_behind_toast(hide, too_much) {
                        self.overlay.toast = Some((warning, Instant::now()));
                        self.dirty = true;
                    }
                }
            } else {
                self.overlay.decoder_behind_ticks = 0;
            }
        }
        if !self.stream_shows.overlay && !self.overlay.open {
            return;
        }
        let health = nightjar_policy::overlay::health(
            sample.released_fps,
            sample.received_fps,
            None,
            rtt_ms,
            sample.loss_percent,
            None,
            0,
        );
        let mut now = trf("{} fps", &[&format!("{rx_fps:.0}")]);
        if let Some(rtt) = rtt_ms {
            now = format!("{now} · {}", trf("{} ms", &[&format!("{rtt:.0}")]));
        }
        self.overlay.standing = Some((health, now));
        let rtt = stats.rtt.map_or_else(
            || "–".to_owned(),
            |(rtt, var)| format!("{} ms ± {}", rtt.as_millis(), var.as_millis()),
        );
        self.overlay.stats = vec![
            (
                "Video".into(),
                format!(
                    "{}×{} · {} fps · {}{}",
                    running.width,
                    running.height,
                    running.fps,
                    running.codec,
                    if running.media.hdr_active() {
                        " HDR"
                    } else {
                        ""
                    }
                ),
            ),
            ("Received".into(), format!("{rx_fps:.1} fps")),
            ("Decoded".into(), format!("{dec_fps:.1} fps")),
            (
                "TV buffer".into(),
                match tv_buffer {
                    Some((now, most)) => format!(
                        "{now} frames · ≈ {:.0} ms (most {most})",
                        now as f32 * frame_ms
                    ),
                    None => "–".to_owned(),
                },
            ),
            ("Round trip".into(), rtt),
        ];
        // The stages of the delay Nightjar can see; the TV's decoding and picture processing it
        // cannot, so they are not in the sum.
        if let Some(t) = &summary {
            let details = self.overlay.telemetry.as_mut().and_then(|display| {
                display.sample(&running.media.telemetry, false);
                display.lines(&mut self.overlay.stats)
            });
            if details.is_none() {
                if let Some((avg, p95)) = t.host {
                    self.overlay
                        .stats
                        .push(("PC encode".into(), format!("{avg:.1} ms (p95 {p95:.1})")));
                }
                self.overlay.stats.push((
                    "Frame transfer".into(),
                    format!("{:.1} ms (most {:.1})", t.arrive.0, t.arrive.1),
                ));
                self.overlay.stats.push((
                    "Nightjar".into(),
                    format!("{:.2} ms (most {:.1})", t.handoff.0, t.handoff.1),
                ));
            }
            self.overlay.stats.push((
                "Frame size".into(),
                format!("{:.0} KB (most {:.0})", t.kb.0, t.kb.1),
            ));
            let tv_ms = tv_buffer.map_or(0.0, |(now, _)| now as f32 * frame_ms);
            let sum = rtt_ms.unwrap_or(0.0) / 2.0
                + t.host.map_or(0.0, |(avg, _)| avg)
                + t.arrive.0
                + t.handoff.0
                + tv_ms;
            self.overlay.stats.push((
                "Measured delay".into(),
                format!("≈ {sum:.0} ms + TV decoding and picture"),
            ));
        }
        self.overlay.stats.extend([(
            "Frames lost".into(),
            format!(
                "{} · recovered {}",
                stats.video.frame_drops, stats.video.packets_recovered
            ),
        )]);
        self.dirty = true;
    }
}

/// Compare counts over the same interval, even when a busy TV samples late.
pub(super) fn frame_loss(completed: u64, dropped: u64) -> Option<f32> {
    let total = completed.saturating_add(dropped);
    (total > 0).then(|| dropped as f32 * 100.0 / total as f32)
}

/// Whether a 1-second webOS stats tick shows the TV's hardware decoder falling behind the
/// incoming stream (Rubylight #248): decoded FPS < 85% of received FPS, saturated decoder queue
/// without network loss, or `NDL_DirectVideoPlay` blocking >= 80% of a frame interval.
pub(super) fn tv_decoder_behind_tick(
    rx_fps: f64,
    dec_fps: f64,
    frame_ms: f32,
    queue_ms: f32,
    loss_percent: f32,
    submit_avg_ms: Option<f32>,
) -> bool {
    if rx_fps < 15.0 {
        return false;
    }
    let throughput_behind = dec_fps < rx_fps * 0.85;
    let buffer_saturated = loss_percent < 2.0 && queue_ms >= (frame_ms * 4.0).max(50.0);
    let submit_stalled = submit_avg_ms.is_some_and(|avg| avg >= frame_ms * 0.8);
    throughput_behind || buffer_saturated || submit_stalled
}

/// Shows how pairing `attempt` with `host` ended, unless the player cancelled it or began another
/// one since. Whether the PC is paired now.
pub(super) fn pairing_ended(
    launcher: &mut Launcher,
    pairing: &crate::pairing::Attempts,
    host: u64,
    attempt: u64,
    result: Result<(), String>,
) -> bool {
    pairing.answered(attempt) && launcher.pairing_finished(host, result)
}

/// Whether the PC list the app started on gives way to Home: "Startup screen" is Home, a PC's
/// library came in, and the player has not done anything yet. The desktop has its libraries on disk
/// and starts on Home at once.
pub(super) fn opens_home(just_started: bool, launcher: &Launcher, model: &UiHosts) -> bool {
    let sources: Vec<Source> = model.list.iter().map(Source::of).collect();
    just_started
        && launcher.screen == Screen::Hosts
        && matches!(launcher.dialog, Dialog::None)
        && opens_on_home(launcher.settings.console_home, &sources)
}

/// How to get to the Control Center and out, as a stream starts: what the `first` game says, and at
/// every start for whoever turned `hide_warnings` off.
pub(super) fn stream_start_controls_toast(
    hide_warnings: bool,
    first: Option<String>,
    every: impl FnOnce() -> String,
) -> Option<String> {
    first.or_else(|| (!hide_warnings).then(every))
}

/// Live TV decoder-behind toast; suppressed by default while `hide_warnings` is enabled. Where the
/// bitrate was `too_much` for an older TV, the next stream gets less, and the player always hears so.
pub(super) fn tv_decoder_behind_toast(
    hide_warnings: bool,
    too_much: Option<u32>,
) -> Option<String> {
    if let Some(kbps) = too_much {
        return Some(trf(
            "This TV can’t keep up with {} Mbps. The next stream will use at most {} Mbps.",
            &[&copy::mbps(kbps), &copy::mbps(LARGE_PICTURE_KBPS)],
        ));
    }
    (!hide_warnings)
        .then(|| nightjar_desktop_ui::ui::tv_stream::decoder_falling_behind_warning().to_owned())
}

pub(super) fn current_library<T>(
    cancel: &nightjar_core::hosts::poll::PollCancel,
    result: T,
) -> Option<T> {
    (!cancel.is_cancelled()).then_some(result)
}
