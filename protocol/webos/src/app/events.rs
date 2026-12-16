//! Main-loop worker event pump, screensaver policy, launch curtain progression, and 1-second
//! stream health / TV decoder lag monitoring.

use std::sync::Arc;
use std::time::{Duration, Instant};

use nightjar_core::control::ClientMessage;
use nightjar_core::http::NativeLibrary;
use nightjar_desktop_config::config::ClassicApps;
use nightjar_desktop_ui::hosts_model::{Apps, Art, merge_native};
use nightjar_desktop_ui::ui::Dialog;

use crate::logf;
use crate::stream;

use super::overlay::{MenuPage, Overlay};
use super::session::stream_controls_hint;
use super::{ART_RETRY_INTERVAL, App, Event, LAUNCHER_AWAKE};

impl<'a> App<'a> {
    pub fn pump(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            self.on_event(event);
        }
        if self
            .overlay
            .toast
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(4))
        {
            self.overlay.toast = None;
            self.dirty = true;
        }
        if self.guide_check_until.is_some_and(|until| Instant::now() >= until) {
            self.guide_check_until = None;
        }
        if self.running.is_some() {
            self.update_stats();
        }
        self.follow_curtain();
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
        }
        if self.streaming_input()
            && self.pads.mouse_active()
            && let Some(running) = &self.running
        {
            let pads = &mut self.pads;
            let now = Instant::now();
            running.session.input(|q| pads.mouse_tick(q, now));
        }
        if self
            .overlay
            .shortcut_held
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_millis(80))
        {
            self.release_shortcut();
        }
        self.sync_stream_input_mode();
        self.sync_screensaver();
        self.sync_host_polling();
    }

    /// The background serverinfo polls run only while no stream is connecting or running:
    /// each one is a fresh TLS handshake competing with the stream for the TV's CPU, and
    /// the control session already reports a dropped PC. Reconciled here every pump, so
    /// quit, disconnect, failure, backgrounding and reconnect all land in the right state
    /// without each exit path having to remember; resuming forces one immediate pass per
    /// PC inside the manager, so the list is never stale after a stream.
    fn sync_host_polling(&mut self) {
        let paused = self.connecting.is_some() || self.running.is_some();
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
        let want_awake = streaming || self.launcher_awake_until.is_some();
        if self.screen_awake_applied != Some(want_awake) {
            self.sdl.keep_screen_awake(want_awake);
            self.screen_awake_applied = Some(want_awake);
        }
    }

    fn on_event(&mut self, event: Event) {
        if let Some(session_id) = event.stream_session_id()
            && self.is_connecting_session(session_id)
            && let Some(connecting) = self.connecting.as_mut()
        {
            if connecting.pending_events.len() < 256 || matches!(event, Event::StreamEnded { .. }) {
                connecting.pending_events.push(event);
            }
            return;
        }
        match event {
            Event::HostsChanged => self.sync_model(),
            Event::Panel(display) => self.launcher.display = display,
            Event::Added { result } => {
                self.sync_model();
                match result {
                    Ok(name) => self.launcher.toast(format!("Added {name}.")),
                    Err(e) => self.launcher.message("PC not found", e),
                }
                self.dirty = true;
            }
            Event::Paired { uuid, result } => {
                self.sync_model();
                if let Some(id) = self.id_of(&uuid)
                    && self.launcher.pairing_finished(id, result)
                {
                    self.load_apps(id);
                }
                self.dirty = true;
            }
            Event::Apps { uuid, result } => {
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
                ambient,
                prepared,
            } => {
                let Some(id) = self.id_of(&uuid) else {
                    return;
                };
                let egui = self.egui.clone();
                if let Some(host) = self.model.get_mut(id)
                    && host.art_versions.get(&app_id) == Some(&version)
                {
                    let glow = nightjar_desktop_ui::ambient::glow_of(&ambient);
                    Arc::make_mut(&mut host.ambient_glow).insert(app_id, glow);
                    let ambient = egui.load_texture(
                        format!("ambient-{id}-{app_id}"),
                        ambient,
                        egui::TextureOptions::LINEAR,
                    );
                    let ambient_id = ambient.id();
                    Arc::make_mut(&mut host.ambient).insert(app_id, ambient);
                    let art = egui.load_texture(
                        format!("art-{id}-{app_id}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    );
                    nightjar_desktop_ui::ambient::register_prepared(
                        &egui,
                        Some(art.id()),
                        Some(ambient_id),
                        prepared,
                    );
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
                    self.dirty = true;
                }
            }
            Event::CoverMissing { uuid, app_id, version } => {
                if let Some(id) = self.id_of(&uuid)
                    && let Some(host) = self.model.get_mut(id)
                    && host.art_versions.get(&app_id) == Some(&version)
                {
                    Arc::make_mut(&mut host.art).insert(app_id, Art::Missing);
                    Arc::make_mut(&mut host.art_retry).remove(&app_id);
                    self.dirty = true;
                }
            }
            Event::CoverFailed { uuid, app_id, version } => {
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
            Event::Quit { uuid, result } => {
                if let Err(e) = result {
                    self.launcher.message("The game was not closed", e);
                }
                if let Some(id) = self.id_of(&uuid) {
                    self.hosts.refresh(&uuid);
                    self.load_apps(id);
                }
                self.dirty = true;
            }
            Event::RefreshHost { uuid } => {
                if let Some(id) = self.id_of(&uuid) {
                    self.hosts.refresh(&uuid);
                    self.load_apps(id);
                }
            }
            Event::Woke { result } => {
                if let Err(e) = result {
                    self.launcher.message("Wake-on-LAN failed", e);
                    self.dirty = true;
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
            Event::StreamStarted { session_id, running } => {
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
                let curtain_native = self
                    .model
                    .get(connecting.launch.host)
                    .and_then(|h| h.native.capabilities.as_ref())
                    .is_some_and(|c| {
                        c.capabilities
                            .features
                            .iter()
                            .any(|f| f == nightjar_core::http::native_api::feature::LAUNCH_CURTAIN)
                    });
                let pads = &mut self.pads;
                running.session.input(|q| {
                    // Every stream starts with the controllers playing, not as a mouse.
                    pads.mouse_off(q);
                    pads.announce_all(q);
                });
                self.held_keys.clear();
                self.held_mouse_buttons.clear();
                self.running_launch = Some(connecting.launch);
                self.overlay = Overlay {
                    bitrate_kbps: running.bitrate_kbps,
                    curtain_native,
                    ..Overlay::default()
                };
                self.overlay.suspend.offered = running
                    .media
                    .offers(rubylight_protocol::quick_suspend::QUICK_SUSPEND_MESSAGE_TYPE);
                self.overlay.replay.offered = running
                    .media
                    .offers(rubylight_protocol::stream_dvr::DVR_STATE_MESSAGE_TYPE);
                if self.overlay.suspend.offered {
                    let request = self.overlay.suspend.request(rubylight_protocol::quick_suspend::Op::QueryState);
                    let _ = running.session.send(ClientMessage::QuickSuspend(request));
                }
                if self.overlay.replay.offered {
                    let request = self.overlay.replay.request(rubylight_protocol::stream_dvr::Op::QueryState);
                    let _ = running.session.send(ClientMessage::StreamDvr(request));
                }
                let mut curtain = nightjar_policy::launch_curtain::Curtain::new(Instant::now());
                if curtain.offered(curtain_offered).is_none() {
                    self.overlay.curtain = Some(curtain);
                }
                self.running = Some(*running);
                self.sync_stream_input_mode();
                nightjar_desktop_ui::theme::set_over_video(&self.egui, true);
                let hint = stream_controls_hint(self.pads.count(), self.stream_capture_system_keys);
                self.overlay.toast = Some((hint.to_owned(), Instant::now()));
                self.dirty = true;
                // Replay any control events that arrived before `StreamStarted` landed on the UI thread.
                for pending in connecting.pending_events {
                    self.on_event(pending);
                }
            }
            Event::ConfirmReplace { session_id } => {
                if self.is_connecting_session(session_id)
                    && let Some(connecting) = self.connecting.take()
                {
                    self.restore_pads();
                    let running = self
                        .model
                        .get(connecting.launch.host)
                        .map_or_else(
                            || "the running app".to_owned(),
                            nightjar_desktop_ui::ui::running_name,
                        );
                    self.pending_replace = Some(connecting.launch);
                    self.launcher.ask(Dialog::ConfirmReplace {
                        app: connecting.view.app,
                        running,
                    });
                    self.dirty = true;
                }
            }
            Event::StreamFailed { session_id, message } => {
                if self.is_connecting_session(session_id)
                    && let Some(connecting) = self.connecting.take()
                {
                    self.restore_pads();
                    self.failed = Some(connecting.launch);
                    self.launcher.start_failed(connecting.view, message, None);
                    self.dirty = true;
                }
            }
            Event::StreamEnded { session_id, message } => {
                if self.is_running_session(session_id) {
                    let graceful = message == stream::termination_text(0);
                    self.end_stream(false, (!graceful).then_some(message));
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
            Event::Toast(text) => self.toast(text),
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
                        self.toast(format!("{name} wants to join your game"));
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
            Event::Power(crate::power::Answer::Power { uuid, ask, name, action, confirmed, result }) => {
                let Some(id) = self.id_of(&uuid) else {
                    return;
                };
                if let Some(at) = result.as_ref().ok().and_then(|step| step.handed()) {
                    self.handed.insert(ask, at);
                }
                match action {
                    None => self.launcher.sleep_answered(id, ask, &name, confirmed, result.map(|s| s.sleep())),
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
            Event::PairingAnswer { uuid, request, name, denied, result } => {
                if let Some(id) = self.id_of(&uuid) {
                    self.launcher.pairing_answered(id, &request, &name, denied, result);
                    // The list of devices waiting is read again with the host's other news.
                    if let Some(host) = self.model.get_mut(id) {
                        host.native.full_at = None;
                    }
                    self.sync_model();
                    self.dirty = true;
                }
            }
            Event::Suspend { session_id, report } => {
                if !self.is_running_session(session_id) {
                    return;
                }
                if let Some(line) = self.overlay.suspend.answered(report) {
                    self.toast(line.to_owned());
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
                match result {
                    Ok(kbps) => {
                        self.overlay.bitrate_kbps = kbps;
                        if let Some(running) = self.running.as_mut() {
                            running.bitrate_kbps = kbps;
                        }
                        self.toast(format!(
                            "Bitrate {}",
                            nightjar_desktop_ui::stream_overlay_widgets::bitrate_label(kbps)
                        ));
                    }
                    Err(e) => self.toast(format!("The PC kept its bitrate: {e}")),
                }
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
        if running.media.frames.load(std::sync::atomic::Ordering::Relaxed) > 0 {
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
        self.sync_stream_input_mode();
        if let Some(words) = lift.notice() {
            let text = match lift.reason() {
                Some(reason) => format!("{} {reason}", words.en),
                None => words.en.to_owned(),
            };
            self.toast(text);
        }
        self.dirty = true;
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
        let decoded = running.media.frames.load(std::sync::atomic::Ordering::Relaxed);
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
        self.overlay.sample = Some((now, received, decoded));
        let drops = stats.video.frame_drops;
        let frames = (rx_fps + 0.5) as u64;
        // Pictures waiting inside the TV (NDL's render buffer), beside the ones in Nightjar's queue.
        let frame_ms = 1000.0 / running.fps.max(1) as f32;
        let tv_buffer = running.media.take_render_buffer();
        let waiting = stats.decode_queue_len as f32 + tv_buffer.map_or(0.0, |(_, most)| most as f32);
        // Each stage a frame passes that Nightjar can see, this second.
        let summary = running.media.take_timing().summary();
        let rtt_ms = stats.rtt.map(|(rtt, _)| rtt.as_secs_f32() * 1000.0);
        let sample = nightjar_policy::stats::Stats {
            now_ms: self.overlay.started.elapsed().as_millis() as u64,
            recent_video: rx_fps > 0.5,
            poor_connection: self.overlay.poor,
            fps: running.fps,
            loss_percent: Some(if frames > 0 {
                (drops.saturating_sub(self.overlay.health_drops) as f32 * 100.0 / frames as f32).min(100.0)
            } else {
                0.0
            }),
            jitter_ms: stats.rtt.map(|(_, var)| var.as_secs_f32() * 1000.0),
            queue_ms: Some(waiting * frame_ms),
            received_fps: Some(rx_fps as f32),
            released_fps: Some(dec_fps as f32),
            host_p95_ms: summary.as_ref().and_then(|t| t.host.map(|(_, p95)| p95)),
            ..Default::default()
        };
        self.overlay.health_drops = drops;
        self.overlay.health.add(&sample);
        let loss_percent = sample.loss_percent.unwrap_or(0.0);
        let queue_ms = sample.queue_ms.unwrap_or(0.0);
        let submit_avg_ms = summary.as_ref().map(|t| t.submit_avg_ms);
        if !self.overlay.decoder_behind_warned {
            if self.overlay.started.elapsed() >= Duration::from_secs(5)
                && tv_decoder_behind_tick(
                    rx_fps,
                    dec_fps,
                    frame_ms,
                    queue_ms,
                    loss_percent,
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
                    let warning = nightjar_desktop_ui::ui::tv_stream::decoder_falling_behind_warning().to_owned();
                    self.overlay.toast = Some((warning, Instant::now()));
                    self.dirty = true;
                }
            } else {
                self.overlay.decoder_behind_ticks = 0;
            }
        }
        if !self.launcher.settings.overlay && !self.overlay.open {
            return;
        }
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
                    if running.media.hdr_active() { " HDR" } else { "" }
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
            if let Some((avg, p95)) = t.host {
                self.overlay.stats.push(("PC encode".into(), format!("{avg:.1} ms (p95 {p95:.1})")));
            }
            self.overlay.stats.push(("Frame transfer".into(), format!("{:.1} ms (most {:.1})", t.arrive.0, t.arrive.1)));
            self.overlay.stats.push(("Nightjar".into(), format!("{:.2} ms (most {:.1})", t.handoff.0, t.handoff.1)));
            self.overlay.stats.push(("Frame size".into(), format!("{:.0} KB (most {:.0})", t.kb.0, t.kb.1)));
            let tv_ms = tv_buffer.map_or(0.0, |(now, _)| now as f32 * frame_ms);
            let sum = rtt_ms.unwrap_or(0.0) / 2.0 + t.host.map_or(0.0, |(avg, _)| avg) + t.arrive.0 + t.handoff.0 + tv_ms;
            self.overlay.stats.push(("Measured delay".into(), format!("≈ {sum:.0} ms + TV decoding and picture")));
        }
        self.overlay.stats.extend([
            (
                "Frames lost".into(),
                format!("{} · recovered {}", stats.video.frame_drops, stats.video.packets_recovered),
            ),
        ]);
        self.dirty = true;
    }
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
