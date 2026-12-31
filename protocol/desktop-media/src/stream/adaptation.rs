//! Stream mode reconfiguration, adaptive bitrate, rate changes, and stream doctor controls.

use super::*;
use nightjar_policy::stream_menu::{BitrateEditor, LiveBitrate};

/// How long a changed display stays as it is before the stream asks for its size.
const DISPLAY_SETTLE: Duration = Duration::from_millis(300);
/// How long the on-screen controls stay back before the picture gets smaller for them again.
const CONTROLS_BACK: Duration = Duration::from_secs(10);

/// The automatic size of a stream that started above the on-screen controls: that room while they
/// are there, the whole screen once a controller or the switch took them away.
#[derive(Default)]
pub(super) struct ControlsRoom {
    started: bool,
    gone: bool,
    size: Option<(u32, u32)>,
}

impl ControlsRoom {
    /// Whether the stream started above the controls.
    pub(super) fn new(started: bool) -> Self {
        Self {
            started,
            ..Self::default()
        }
    }

    /// Whether the controls set the stream's size, whatever the display's.
    fn keeps_size(&self) -> bool {
        self.started && !self.gone
    }

    /// How long to wait before asking for another size; `None` when nothing changed.
    fn follow(&mut self, there: bool) -> Option<Duration> {
        if !self.started || there != self.gone {
            return None;
        }
        self.gone = !there;
        Some(if there { CONTROLS_BACK } else { DISPLAY_SETTLE })
    }

    /// The size to ask for by a stream that runs at `running` on a screen of `full`.
    fn size(&mut self, running: (u32, u32), full: (u32, u32)) -> (u32, u32) {
        if !self.started {
            full
        } else if self.gone {
            self.size.get_or_insert(running);
            full
        } else {
            self.size.take().unwrap_or(running)
        }
    }
}

/// A change waits until nothing changed for `wait`; a longer wait already running is kept.
fn settle(due: &mut Option<Instant>, now: Instant, wait: Duration) {
    let at = now + wait;
    *due = Some(due.map_or(at, |due| due.max(at)));
}

impl Streaming {
    /// The display changed: the stream asks for its size once that has settled.
    pub(super) fn settle_display(&mut self) {
        settle(&mut self.display_change, Instant::now(), DISPLAY_SETTLE);
    }

    /// Whether the on-screen controls have their place below the picture, on every pass. A
    /// controller that drops out again and again changes the size once each way at most.
    pub fn follow_controls(&mut self, there: bool) {
        if let Some(wait) = self.controls_room.follow(there) {
            settle(&mut self.display_change, Instant::now(), wait);
        }
    }

    pub fn quality_mode(&self) -> QualityMode {
        self.quality_policy
            .as_ref()
            .map_or(QualityMode::Off, quality::Quality::mode)
    }

    pub fn set_quality(&mut self, mode: QualityMode) {
        self.quality_policy = None;
        if !self.facts.reconfigure || mode == QualityMode::Off {
            return;
        }
        self.doctor.trial.clear();
        if !self.request_mode(self.quality_ceiling) {
            return;
        }
        match quality::Quality::new(
            mode,
            self.quality_ceiling,
            self.settings.quality_min_short_edge,
            self.settings.quality_min_fps,
            self.started.elapsed().as_millis() as u64,
        ) {
            Ok(policy) => self.quality_policy = Some(policy),
            Err(error) => {
                eprintln!("nightjar: automatic quality: {error}");
                self.show_toast(tr(MSG_AUTO_QUALITY_NO_MODE));
                return;
            }
        }
        if self.quality_takes_bitrate() {
            self.enable_adaptive_bitrate(true);
        }
    }

    pub(super) fn quality_takes_bitrate(&self) -> bool {
        nightjar_policy::quality::quality_takes_bitrate(
            self.settings.lower_bitrate.keeps()
                || self.rate_change.as_ref().is_some_and(|rates| rates.kept()),
            self.facts.role == AppRole::Stream,
            self.adaptive_bitrate || self.bitrate_busy || self.host_abr_start.is_some(),
            self.client_hint_active(),
            self.plan.bitrate_before_manual.is_some(),
            self.facts.link_notice && !self.client_took_bitrate,
        )
    }

    /// Whether the PC's own `0x5538` link-rate / congestion controllers steer this stream's
    /// bitrate and still have bitrate headroom before automatic quality lowers resolution or FPS.
    pub(super) fn host_link_has_room(&self) -> bool {
        host_link_room_for_stream(
            self.facts.link_notice && !self.client_took_bitrate,
            self.settings.lower_bitrate,
            self.rate_change.as_ref().is_some_and(|rates| rates.kept()),
            self.plan.bitrate_before_manual.is_some(),
            self.adaptive_bitrate || self.host_abr_start.is_some(),
            self.client_hint_active(),
            self.link_notice.as_ref(),
        )
    }

    /// Asks the PC for `request`; false when it could not be sent (a toast says why).
    pub fn set_mode(&mut self, request: Reconfigure) -> bool {
        if !self.request_mode(request) {
            return false;
        }
        self.quality_ceiling = request;
        self.settings.width = u32::from(request.width);
        self.settings.height = u32::from(request.height);
        self.settings.fps = request.fps_millihz.div_ceil(1000);
        self.plan.settings = self.settings.clone();
        true
    }

    pub(super) fn request_mode(&mut self, request: Reconfigure) -> bool {
        if !self.facts.reconfigure || Reconfigure::decode(&request.encode()).is_none() {
            self.show_toast(tr(MSG_CANNOT_USE_MODE));
            return false;
        }
        if let Err(error) = self.session.send(ClientMessage::Reconfigure(request)) {
            self.show_toast(trf(MSG_COULD_NOT_CHANGE_STREAM, &[&error]));
            return false;
        }
        // Before any field takes the asked mode: a request the host does not apply goes back to
        // this.
        if self.mode_before.is_none() {
            let (width, height) = self.stream_sizes.size();
            self.mode_before = Some(ModeBefore::of(
                (width, height, self.facts.fps),
                self.shared.fps_millihz.load(Ordering::Relaxed),
                &self.settings,
            ));
        }
        self.requested_mode = request;
        self.stream_sizes
            .ask((i32::from(request.width), i32::from(request.height)));
        self.pending_mode = Some((request, Instant::now()));
        self.late_mode = None;
        self.fps_evidence = 0;
        self.facts.fps = request.fps_millihz.div_ceil(1000) as i32;
        self.shared
            .fps_millihz
            .store(request.fps_millihz, Ordering::Relaxed);
        *lock(&self.shared.decode_window) = pipeline::DecodeWindow::default();
        self.decode_window_us = session::now_us();
        self.decode_generation += 1;
        if let Some(rate) = &mut self.bitrate_policy {
            rate.set_mode(
                u32::from(request.width),
                u32::from(request.height),
                request.fps_millihz.div_ceil(1000),
            );
        }
        if let Some(rates) = &mut self.rate_change {
            rates.fps_set(request.fps_millihz);
        }
        self.sync_hint_floor(
            u32::from(request.width),
            u32::from(request.height),
            request.fps_millihz.div_ceil(1000),
        );
        true
    }

    pub(super) fn sync_hint_floor(&mut self, width: u32, height: u32, fps: u32) {
        if self.facts.format & nightjar_core::sdp::VIDEO_FORMAT_MASK_PYROWAVE != 0
            && let Some(rates) = &mut self.rate_change
        {
            rates.set_hint_floor_kbps(nightjar_policy::pyrowave::minimum_kbps(width, height, fps));
        }
    }

    /// A new rate from the host: whether the stream has refreshes to spare, and what the hold learned.
    pub(super) fn stream_rate_changed(&mut self, fps_millihz: u32) {
        #[cfg(target_os = "windows")]
        {
            self.queued_flip = Default::default();
        }
        self.pacer.set_fps_millihz(fps_millihz);
        if fps_millihz > 0
            && let Some(warp) = self.facts.frame_warp.as_ref()
        {
            warp.set_fps(fps_millihz as f32 / 1000.0);
        }
        self.skipped.restart();
        self.phase.reset();
    }

    /// Applies a mode the PC has shown it took: a confirmation, or the size a timed-out request
    /// asked for arriving after the timeout. Everything the timeout put back is set again, together
    /// with the pacer and the menus.
    pub(super) fn apply_mode(&mut self, mode: Reconfigure) {
        self.facts.fps = mode.fps_millihz.div_ceil(1000) as i32;
        self.facts.width = i32::from(mode.width);
        self.facts.height = i32::from(mode.height);
        self.shared
            .fps_millihz
            .store(mode.fps_millihz, Ordering::Relaxed);
        self.settings.width = u32::from(mode.width);
        self.settings.height = u32::from(mode.height);
        self.settings.fps = mode.fps_millihz.div_ceil(1000);
        self.plan.settings = self.settings.clone();
        self.requested_mode = mode;
        self.decode_generation += 1;
        self.decode_window_us = session::now_us();
        *lock(&self.shared.decode_window) = pipeline::DecodeWindow::default();
        if let Some(rate) = &mut self.bitrate_policy {
            rate.set_mode(
                u32::from(mode.width),
                u32::from(mode.height),
                mode.fps_millihz.div_ceil(1000),
            );
        }
        self.sync_hint_floor(
            u32::from(mode.width),
            u32::from(mode.height),
            mode.fps_millihz.div_ceil(1000),
        );
        if let Some(rates) = &mut self.rate_change {
            rates.fps_set(mode.fps_millihz);
        }
        self.stream_rate_changed(mode.fps_millihz);
    }

    /// One picture's RTP interval toward confirming an fps-only reconfigure: the host's own frame
    /// timestamps show it applied the rate. A request that changes the size is confirmed by the
    /// pictures' size instead (`StreamSizes::arrive`); a request that only changes the rate, or a
    /// size the PC scales down to the one it sends already (`StreamSizes::shows`), has no other
    /// evidence, and without this the pacing stays at the old frame time for the stream.
    pub(super) fn fps_evidence_step(&mut self, ticks: i32) {
        let Some((mode, _)) = self.pending_mode else {
            return;
        };
        if !self
            .stream_sizes
            .shows((i32::from(mode.width), i32::from(mode.height)))
        {
            return;
        }
        // The mode the stream runs at already, as automatic quality asks for when it is turned on:
        // there is nothing to wait for, and a still desktop or a slow game on VRR sends fewer
        // pictures than the rate, which would read as a refusal.
        let unchanged = self
            .mode_before
            .as_ref()
            .is_some_and(|before| before.runs_at(mode.fps_millihz));
        if !unchanged {
            if ticks <= 0 || !shows_rate(ticks as u32, mode.fps_millihz) {
                self.fps_evidence = 0;
                return;
            }
            self.fps_evidence += 1;
            if self.fps_evidence < FPS_EVIDENCE_FRAMES {
                return;
            }
        }
        self.fps_evidence = 0;
        self.stream_sizes.applied();
        self.mode_before = None;
        self.late_mode = None;
        if let Some((mode, _)) = self.pending_mode.take() {
            self.stream_rate_changed(mode.fps_millihz);
        }
    }

    /// The size a change to `display` asks the PC for.
    /// Above the on-screen controls it asks for none: the size there is theirs.
    fn display_request_size(&self, display: Display) -> (u32, u32) {
        if self.controls_room.keeps_size() {
            self.running_size()
        } else {
            display_request_size(&self.settings, display, self.running_size())
        }
    }

    /// The size the stream was last asked to run at, before automatic quality lowers it.
    fn running_size(&self) -> (u32, u32) {
        (
            u32::from(self.quality_ceiling.width),
            u32::from(self.quality_ceiling.height),
        )
    }

    pub fn follow_display(&mut self, display: Display) {
        if display.refresh_hz != self.plan.display.refresh_hz {
            self.skipped.restart();
        }
        let before = self.display_request_size(self.plan.display);
        let asked = self.display_request_size(display);
        settle_again(&mut self.display_change, before, asked, Instant::now());
        self.plan.display = display;
        let active = self.active_display();
        self.pacer
            .set_min_interval_us(active.refresh_interval_us().unwrap_or(0));
        if let Some(warp) = self.frame_warp.as_mut() {
            warp.set_refresh_hz(active.refresh_hz);
        }
        if !self.facts.reconfigure || self.display_change.is_none_or(|due| Instant::now() < due) {
            return;
        }
        self.display_change = None;
        let (width, height) = if self.settings.width == 0 || self.settings.height == 0 {
            self.controls_room.size(self.running_size(), asked)
        } else {
            asked
        };
        let fps = if self.settings.fps == 0 {
            (display.refresh_hz * 1000.0).round() as u32
        } else {
            self.quality_ceiling.fps_millihz
        };
        let Some(request) = quality::target(width, height, fps) else {
            return;
        };
        if request == self.quality_ceiling {
            return;
        }
        let requested = if let Some(policy) = &mut self.quality_policy {
            match policy.rebase(request, self.started.elapsed().as_millis() as u64) {
                Ok(Some(step)) => self.request_mode(step),
                other => {
                    eprintln!("nightjar: automatic quality: no request for {request:?}: {other:?}");
                    self.show_toast(tr(MSG_CANNOT_USE_MODE));
                    false
                }
            }
        } else {
            self.request_mode(request)
        };
        if requested {
            self.quality_ceiling = request;
        } else {
            self.quality_policy = None;
        }
    }

    /// Asks the PC for `kbps` over HTTP, after its answer to the request before.
    pub fn set_bitrate(&mut self, kbps: u32) {
        if !self.facts.runtime_bitrate {
            return;
        }
        if self.bitrate_busy {
            self.bitrate_again = Some(kbps);
            return;
        }
        self.bitrate_again = None;
        let client = lock(&self.shared.host_client)
            .clone()
            .expect("connected HTTP client");
        let shared = self.shared.clone();
        let bitrate = bitrate_to_send(&mut self.bitrate_kbps, kbps, self.plan.bitrate_limit_kbps);
        self.bitrate_busy = true;
        std::thread::spawn(move || {
            let result = client
                .server_info_https()
                .map_err(|e| e.to_string())
                .and_then(|info| {
                    if !info.capabilities.has(Feature::RuntimeBitrate) {
                        return Err("The PC does not allow bitrate changes.".into());
                    }
                    client.set_bitrate(bitrate).map_err(|e| e.to_string())
                });
            shared.notify(Notice::Bitrate {
                requested: bitrate,
                result,
            });
        });
    }

    /// Sends the stream menu's rate change; the host's answer comes back as a toast.
    pub fn change_rates(&mut self) {
        let Some(rates) = &mut self.rate_change else {
            return;
        };
        match rates.menu_change(self.started.elapsed().as_millis() as u64) {
            Ok(request) => self.send_rate_change(request),
            Err(toast) => self.show_toast(toast),
        }
    }

    pub(super) fn send_rate_change(&mut self, request: RateChangeRequest) {
        if let Err(error) = self.session.send(ClientMessage::RateChange(request)) {
            let toast = self
                .rate_change
                .as_mut()
                .expect("rate changes offered")
                .send_failed(&request, &error);
            self.show_toast(toast);
        }
    }

    /// The query for the stream's bitrate as the PC counts it; one that could not go out goes
    /// once more a second later (`RateChange::query_again`), quietly.
    pub(super) fn send_rate_query(&mut self, request: RateChangeRequest) {
        if let Err(error) = self.session.send(ClientMessage::RateChange(request)) {
            let now = self.started.elapsed().as_millis() as u64;
            if let Some(rates) = &mut self.rate_change {
                rates.query_unsent(&request, &error, now);
            }
        }
    }

    pub(super) fn rate_change_result(&mut self, result: &RateChangeResult) {
        let Some(rates) = &mut self.rate_change else {
            return;
        };
        let answer = rates.result(result, self.started.elapsed().as_millis() as u64);
        let before = self.bitrate_kbps;
        if answer.took_bitrate {
            self.client_took_bitrate = true;
        }
        if let Some(kbps) = answer.bitrate_kbps {
            self.facts.bitrate_kbps = i32::try_from(kbps).unwrap_or(i32::MAX);
            self.bitrate_kbps = kbps;
            let now = self.started.elapsed().as_millis() as u64;
            if let Some(policy) = &mut self.bitrate_policy {
                policy.applied(kbps, kbps, now);
            }
        }
        // The player's own rate from the menu, which a reconnect keeps.
        if let Some(kbps) = answer.by_hand {
            self.keep_manual_bitrate(kbps);
        }
        if let Some(fps_millihz) = answer.fps_millihz {
            self.facts.fps = fps_millihz.div_ceil(1000) as i32;
            self.stream_rate_changed(fps_millihz);
            self.shared
                .fps_millihz
                .store(fps_millihz, Ordering::Relaxed);
            *lock(&self.shared.decode_window) = pipeline::DecodeWindow::default();
            self.decode_window_us = session::now_us();
            self.decode_generation += 1;
            self.requested_mode.fps_millihz = fps_millihz;
            if let Some(rate) = &mut self.bitrate_policy {
                let mode = self.requested_mode;
                rate.set_mode(
                    u32::from(mode.width),
                    u32::from(mode.height),
                    fps_millihz.div_ceil(1000),
                );
            }
            let mode = self.requested_mode;
            self.sync_hint_floor(
                u32::from(mode.width),
                u32::from(mode.height),
                fps_millihz.div_ceil(1000),
            );
        }
        if let Some(request) = answer.request {
            self.send_rate_change(request);
        }
        if let Some(toast) = answer.toast {
            self.show_toast(toast);
        } else if answer.took_bitrate
            && answer.by_hand.is_none()
            && self.client_hint_active()
            && let Some(kbps) = answer.bitrate_kbps
        {
            self.note_smoother_rate(before, kbps);
        }
    }

    /// Which bitrate and rate controls the stream menu shows.
    pub fn menu_controls(&self) -> rate_change::MenuControls {
        rate_change::menu_controls(
            self.facts.runtime_bitrate,
            self.facts.reconfigure,
            self.rate_change.is_some(),
        )
    }

    /// The client-hint controller steers this stream's bitrate in place of the PC's adaptive
    /// bitrate.
    pub fn client_hint_active(&self) -> bool {
        self.rate_change
            .as_ref()
            .is_some_and(|rates| rates.hint_active())
    }

    /// What the stream menu's Keep my bitrate shows; `None` hides it, on a PC that did not take
    /// this stream's rate changes. On while the PC keeps the bitrate (after the takeover, the
    /// switch or a bitrate the player chose in the menu) and no controller of this device steers it.
    pub fn bitrate_kept(&self) -> Option<bool> {
        rate_change::keep_switch(self.rate_change.as_ref(), self.adaptive_bitrate)
    }

    /// The actual controller, including a client hint waiting for the PC's first answer.
    pub fn live_bitrate(&self) -> BitrateEditor {
        let can_auto = self.facts.role == AppRole::Stream
            && ((self.facts.runtime_bitrate && self.plan.info.encoder_bitrate_supported)
                || self
                    .rate_change
                    .as_ref()
                    .is_some_and(|rates| rates.hint_available()));
        BitrateEditor::new(
            can_auto,
            self.adaptive_bitrate || self.client_hint_active(),
            self.bitrate_kept(),
        )
    }

    /// Switch controllers deliberately. A late slider step must not become the next
    /// controller's starting rate, or travel with a later frame-rate-only request.
    pub fn choose_live_bitrate(&mut self, mode: LiveBitrate) {
        let editor = self.live_bitrate();
        if mode == editor.selected || !editor.choices().any(|choice| mode == choice) {
            return;
        }
        if let Some(rates) = &mut self.rate_change {
            rates.discard_slider_step();
        } else if self.facts.bitrate_kbps > 0 {
            self.bitrate_kbps = self.facts.bitrate_kbps as u32;
        }
        if mode == LiveBitrate::Keep {
            self.set_bitrate_kept(mode);
            return;
        }
        let auto = mode == LiveBitrate::Auto;
        if auto && (self.bitrate_busy || self.rate_change.as_ref().is_some_and(|r| r.menu_busy())) {
            return;
        }
        if editor.selected == LiveBitrate::Keep
            || (editor.keep && self.settings.lower_bitrate.keeps())
        {
            self.set_bitrate_kept(mode);
        }
        let hint = auto
            && self
                .rate_change
                .as_ref()
                .is_some_and(|r| r.hint_available());
        if let Some(rates) = &mut self.rate_change {
            rates.release();
            rates.set_hint_enabled(hint, self.started.elapsed().as_millis() as u64);
        }
        if hint {
            self.forget_manual_bitrate();
            self.doctor.trial.clear();
        }
        self.enable_adaptive_bitrate(auto && !hint);
    }

    /// Keep my bitrate turned on or off in the stream menu. On sends the bitrate the player last
    /// chose in this stream, else the stream's own, as one bitrate change (nothing when the PC
    /// already keeps it) and stops this device's own lowering. Off sends nothing: the PC has no
    /// message that takes the bitrate back, so the stream keeps it and the notice says the choice
    /// applies from the next stream. Either is kept as Lower bitrate's choice in the main
    /// settings, as the overlay's switch is (`take_keep_change`).
    fn set_bitrate_kept(&mut self, mode: LiveBitrate) {
        if self.rate_change.is_none() {
            return;
        }
        let keep = mode == LiveBitrate::Keep;
        let now = self.started.elapsed().as_millis() as u64;
        if keep {
            let request = self
                .rate_change
                .as_mut()
                .and_then(|rates| rates.keep_now(now));
            if self.adaptive_bitrate || self.host_abr_start.is_some() {
                self.enable_adaptive_bitrate(false);
            }
            if let Some(request) = request {
                self.send_rate_change(request);
            }
        } else {
            if let Some(rates) = &mut self.rate_change {
                rates.release();
            }
            if mode == LiveBitrate::Manual {
                eprintln!(
                    "nightjar: keep my bitrate turned off in the stream menu: The PC decides from the next stream; this stream keeps its bitrate"
                );
                self.show_toast(tr(MSG_PC_DECIDES_NEXT_STREAM));
            }
        }
        rate_change::store_keep(&mut self.settings, keep);
        // A reconnect starts from the plan: it sends the takeover again on the PC's new session.
        rate_change::store_keep(&mut self.plan.settings, keep);
        self.keep_change = Some(keep);
    }

    /// Keep my bitrate as the stream menu last turned it, once: the main settings keep it as
    /// Lower bitrate's choice. Only that value, since the stream's may be a PC's, game's or
    /// profile's own (as `take_overlay_change`).
    pub fn take_keep_change(&mut self) -> Option<bool> {
        self.keep_change.take()
    }

    /// Automatic bitrate, automatic quality or the client-hint controller owns the bitrate.
    pub(super) fn automatic_bitrate(&self) -> bool {
        bitrate_automatic(
            self.adaptive_bitrate,
            self.quality_mode(),
            self.rate_change.as_ref(),
        )
    }

    pub fn enable_adaptive_bitrate(&mut self, enabled: bool) {
        if enabled && self.bitrate_busy {
            return;
        }
        if enabled && self.client_hint_active() {
            eprintln!(
                "nightjar: client-hint bitrate adapts this stream; the PC's adaptive bitrate stays off"
            );
            return;
        }
        if disable_abr_state(
            &mut self.bitrate_policy,
            &mut self.adaptive_bitrate,
            &mut self.host_abr,
            &mut self.host_abr_start,
        ) {
            self.spawn_host_abr_stop();
        }
        if !enabled {
            return;
        }
        self.forget_manual_bitrate();
        self.adaptive_bitrate = self.facts.runtime_bitrate && self.facts.role == AppRole::Stream;
        if !self.adaptive_bitrate {
            // A PC without Rubylight's runtime bitrate may run its own controller (Foundation).
            if self.facts.role == AppRole::Stream {
                self.start_host_abr();
            }
            return;
        }
        self.doctor.trial.clear();
        let client = lock(&self.shared.host_client)
            .clone()
            .expect("connected HTTP client");
        let shared = self.shared.clone();
        self.bitrate_busy = true;
        let limit = self.plan.bitrate_limit_kbps;
        // After an automatic reconnect the first start is from the rate it had cut to, once; the
        // stream's start bitrate stays the ceiling.
        let resume = self.plan.resume_bitrate_kbps.take();
        std::thread::spawn(move || {
            let result = client
                .server_info_https()
                .map_err(|e| e.to_string())
                .and_then(|info| {
                    if !info.capabilities.has(Feature::RuntimeBitrate)
                        || info.encoder_bitrate_kbps == 0
                        || info.initial_encoder_bitrate_kbps == 0
                    {
                        return Err(
                            "The PC did not provide an encoder budget for automatic bitrate."
                                .into(),
                        );
                    }
                    let start = automatic_bitrate_start(info.encoder_bitrate_kbps, resume);
                    let applied = client
                        .set_bitrate(capped_bitrate(start, limit))
                        .map_err(|e| e.to_string())?;
                    Ok((
                        capped_bitrate(info.initial_encoder_bitrate_kbps.max(applied), limit),
                        applied,
                    ))
                });
            shared.notify(Notice::AdaptiveBitrate(result));
        });
    }

    /// Asks a Foundation PC to run its own bitrate controller up to the stream's bitrate, as
    /// Moonlight V+ PC's `startSunshineAbr` does. Other PCs answer 404: nothing changes there.
    /// The start may outlive the stream (only `finish` ends it while in flight: `bitrate_busy` holds
    /// the setting): its own client is not cancelled by `finish`, and `AbrStart` decides who turns
    /// the PC's controller off.
    fn start_host_abr(&mut self) {
        let Some(client) = lock(&self.shared.host_client)
            .as_ref()
            .map(|c| c.detached())
        else {
            return;
        };
        let shared = self.shared.clone();
        let max_kbps = self.facts.bitrate_kbps.max(0) as u32;
        let start = host_abr::AbrStart::default();
        self.host_abr_start = Some(start.clone());
        self.bitrate_busy = true;
        let stopping = self.host_abr_stop.take();
        std::thread::spawn(move || {
            // An off sent just before must not land after this on.
            if let Some(stop) = stopping {
                stop.wait();
            }
            let result = match client.abr_capabilities() {
                Ok(caps) if caps.supported => client
                    .configure_abr(&AbrRequest::balanced_up_to(max_kbps))
                    .map(Some)
                    .map_err(|e| trf(MSG_HOST_ABR_START_FAILED, &[&e])),
                Ok(_) => Ok(None),
                Err(e) => Err(trf(MSG_HOST_ABR_START_FAILED, &[&e])),
            };
            if matches!(result, Ok(Some(_))) && !start.turned_on() {
                // The stream ended or ABR was turned off while the PC turned it on: nobody else will turn it off.
                if let Err(e) = client.configure_abr(&AbrRequest::off()) {
                    eprintln!("nightjar: the PC's automatic bitrate did not stop: {e}");
                }
                // Still clear `bitrate_busy` on the stream if it is running.
                shared.notify(Notice::HostAbr(Ok(None)));
                return;
            }
            shared.notify(Notice::HostAbr(result));
        });
    }

    /// The request of the stream before that turns the PC's controller off, while it may still
    /// be in flight: a start here waits for it, and `finish` hands it on when none started.
    pub fn follow_abr_stop(&mut self, stop: Option<host_abr::AbrStop>) {
        if self.host_abr_stop.is_none() {
            self.host_abr_stop = stop;
        }
    }

    /// Turns a Foundation PC's controller off again (V+ PC's `stopSunshineAbr`), on its own
    /// thread and client: `finish` cancels the stream's requests right after, and a dead network
    /// would hold the window for the request's timeouts.
    pub(super) fn stop_host_abr(&mut self) {
        if self.host_abr.take().is_some() {
            self.adaptive_bitrate = false;
        }
        // On, though its answer may not have come yet; a start still in flight turns it off itself.
        if !self.host_abr_start.take().is_some_and(|start| start.end()) {
            return;
        }
        self.spawn_host_abr_stop();
    }

    fn spawn_host_abr_stop(&mut self) {
        let Some(client) = lock(&self.shared.host_client)
            .as_ref()
            .map(|c| c.detached())
        else {
            return;
        };
        self.host_abr_stop = Some(host_abr::AbrStop::spawn(move || {
            if let Err(e) = client.configure_abr(&AbrRequest::off()) {
                eprintln!("nightjar: the PC's automatic bitrate did not stop: {e}");
            }
        }));
    }

    /// The trial the doctor offers with this report: none while automatic bitrate or quality owns
    /// the bitrate, the host cannot change it mid-stream or another bitrate request runs.
    pub(super) fn trial_offer(&self, report: &nightjar_policy::health::Report) -> TrialOffer {
        let automatic = self.automatic_bitrate();
        self.doctor.trial.offer(
            report.can_suggest_bitrate(),
            self.facts.bitrate_kbps.max(0) as u32,
            self.facts.runtime_bitrate,
            automatic,
            self.bitrate_busy,
        )
    }

    /// The stream doctor's report for the stream menu, and the trial it offers.
    pub fn health(&mut self) -> (String, TrialOffer) {
        let report = self
            .doctor
            .report(self.started.elapsed().as_millis() as u64);
        let offer = self.trial_offer(&report);
        let mut text = doctor::report_text(&report);
        let packed = doctor::packed_hint(&report, *lock(&self.shared.packed_from_memory));
        for hint in [
            packed,
            self.doctor.receive_buffer_hint(),
            self.wifi_hint(&report),
        ]
        .into_iter()
        .flatten()
        {
            text.push_str("\n\n");
            text.push_str(&hint);
        }
        if offer != TrialOffer::None {
            text.push_str("\n\n");
            text.push_str(doctor::trial_help());
        }
        (text, offer)
    }

    /// What to change on this device's Wi-Fi: its driver refused streaming mode, or its stalls come
    /// on a beat.
    fn wifi_hint(&self, report: &nightjar_policy::health::Report) -> Option<String> {
        self.doctor
            .wlan_streaming_hint()
            .or_else(|| doctor::scan_hint(report, self.facts.wireless, doctor_v2::platform()))
    }

    /// Runs the step `offer` names if the doctor still offers it: lowers the host's live encoder
    /// bitrate by a fifth, or goes back to the bitrate before the trial.
    pub fn health_trial(&mut self, offer: TrialOffer) {
        self.run_health_trial(offer, false);
    }

    /// A legacy PC can expose a live encoder rate but have no controller. Reuse the doctor's
    /// reversible step only in that gap. The PC's 0x5538, Foundation and client controllers each
    /// already have a feedback loop, so none may be displaced, even while still starting up.
    pub(super) fn smooth_network_loss(&mut self) {
        if self.settings.bitrate_kbps == 0
            && self.facts.runtime_bitrate
            && !self.facts.link_notice
            && !self.client_took_bitrate
            && !self.plan.joined
            && !self.plan.start_or_resume
            && !self.plan.reconnecting
            && self.host_abr.is_none()
            && self.pending_mode.is_none()
            && !self.doctor_v2.applying
            && self.quality_takes_bitrate()
            && !self.automatic_bitrate()
        {
            self.run_health_trial(TrialOffer::Try, true);
        }
    }

    /// Announce only a confirmed reduction, once, and only when the overlay isn't showing it.
    pub(super) fn note_smoother_rate(&mut self, previous: u32, applied: u32) {
        if applied > 0
            && applied < previous
            && !self.link_lowered_told
            && !self.overlay_visible
            && !self
                .bitrate_kept()
                .unwrap_or_else(|| self.settings.lower_bitrate.keeps())
        {
            self.link_lowered_told = true;
            self.show_toast(trf(
                "Lowered the bitrate to {} Mbps for smoother play.",
                &[&doctor::number(f64::from(applied) / 1000., 1)],
            ));
        }
    }

    fn run_health_trial(&mut self, offer: TrialOffer, automatic: bool) {
        let report = self
            .doctor
            .report(self.started.elapsed().as_millis() as u64);
        if offer == TrialOffer::None || self.trial_offer(&report) != offer {
            return;
        }
        let client = lock(&self.shared.host_client)
            .clone()
            .expect("connected HTTP client");
        let shared = self.shared.clone();
        let trial = self.doctor.trial;
        self.doctor.tried = true;
        self.bitrate_busy = true;
        std::thread::spawn(move || {
            let outcome = client.bitrate_trial(trial, offer == TrialOffer::Undo);
            shared.notify(Notice::HealthTrial(outcome, automatic));
        });
    }

    /// Copies a report (the Stream Doctor card's, `doctor_card::report`) to this device's clipboard.
    pub fn copy_report(&mut self, text: &str) {
        let text = std::ffi::CString::new(text);
        if text
            .as_ref()
            .is_ok_and(|text| unsafe { SDL_SetClipboardText(text.as_ptr()) })
        {
            self.show_toast(tr(MSG_REPORT_COPIED));
        } else {
            self.show_toast(tr(MSG_REPORT_COPY_FAILED));
        }
    }

    /// The report for the screen after the stream when it found something; the log gets it either way.
    pub fn health_summary(&mut self) -> Option<String> {
        if self.facts.role == AppRole::InputOnly {
            return None;
        }
        let report = self
            .doctor
            .report(self.started.elapsed().as_millis() as u64);
        eprintln!("nightjar: stream health: {}", doctor::log_line(&report));
        let packed = doctor::packed_hint(&report, *lock(&self.shared.packed_from_memory));
        if let Some(hint) = &packed {
            eprintln!("nightjar: {hint}");
        }
        // "Hide connection warnings" (on by default) suppresses automatic post-stream
        // "Why did my stream stutter?" popups; manual Stream Doctor inside the Control Center
        // still shows the full report on demand.
        if self.settings.hide_connection_warnings {
            return None;
        }
        let buffer = self.doctor.receive_buffer_hint();
        let wifi_hint = self.wifi_hint(&report);
        let summary = doctor::summary(&report, false);
        self.tips.router_told = summary.is_some() && report.channel_scan.is_some();
        summary.map(|summary| {
            [packed, buffer, wifi_hint]
                .into_iter()
                .flatten()
                .fold(summary, |text, hint| format!("{text}\n\n{hint}"))
        })
    }
}

/// The bitrate to ask the PC for, within this device's limit. The slider follows it there, unless
/// it has moved on from `kbps` since: those steps go out by themselves.
fn bitrate_to_send(slider: &mut u32, kbps: u32, limit: u32) -> u32 {
    let capped = capped_bitrate(kbps, limit);
    if *slider == kbps {
        *slider = capped;
    }
    capped
}

/// The PC changed the bitrate for the Stream Doctor. The slider shows it, unless a number of the
/// player's still waits to go out and automatic bitrate has not taken over.
pub(super) fn show_doctors_bitrate(
    slider: &mut u32,
    waiting: Option<u32>,
    automatic: bool,
    kbps: u32,
) {
    if waiting.is_none() || automatic {
        *slider = kbps;
    }
}

/// The bitrate that waited for the answer to another request, to send now: once, and not when the
/// PC was just asked for that very number or automatic bitrate has taken over.
pub(super) fn waiting_bitrate(
    waiting: &mut Option<u32>,
    busy: bool,
    automatic: bool,
    just_set: Option<u32>,
) -> Option<u32> {
    if busy {
        return None;
    }
    waiting
        .take()
        .filter(|kbps| !automatic && just_set != Some(*kbps))
}

/// Clears client and host adaptive-bitrate state; returns `true` if a Foundation host ABR
/// controller had already turned on and needs an asynchronous `AbrRequest::off()` stop.
fn disable_abr_state(
    bitrate_policy: &mut Option<bitrate::Bitrate>,
    adaptive_bitrate: &mut bool,
    host_abr: &mut Option<host_abr::HostAbr>,
    host_abr_start: &mut Option<host_abr::AbrStart>,
) -> bool {
    *bitrate_policy = None;
    *host_abr = None;
    *adaptive_bitrate = false;
    host_abr_start.take().is_some_and(|start| start.end())
}

fn host_link_room_for_stream(
    host_link_notice: bool,
    lower_bitrate: nightjar_policy::choices::LowerBitrate,
    kept: bool,
    manual_bitrate: bool,
    busy_on: bool,
    hint_on: bool,
    notice: Option<&LinkNotice>,
) -> bool {
    nightjar_policy::quality::host_steers_link_bitrate(
        host_link_notice,
        lower_bitrate.keeps(),
        kept,
        manual_bitrate,
        busy_on,
        hint_on,
    ) && match notice {
        Some(n) => {
            nightjar_policy::quality::host_link_has_room(n.state, n.current_kbps, n.ceiling_kbps)
        }
        None => nightjar_policy::quality::host_link_has_room(LinkState::Full, 0, 0),
    }
}

/// The size a change to `display` asks the PC for: the display's own with Native at the chosen
/// scale, else the size the stream runs at (`running`), whatever the display's.
fn display_request_size(settings: &Settings, display: Display, running: (u32, u32)) -> (u32, u32) {
    if settings.width == 0 || settings.height == 0 {
        let (w, h, _, _) = crate::stream::negotiate::stream_mode(settings, display);
        ((w.clamp(256, 8192) + 1) & !1, (h.clamp(256, 8192) + 1) & !1)
    } else {
        running
    }
}

/// A waiting display change that asks for another size than before waits anew: an iPad that turns
/// can report sizes on the way that no screen has, and nothing asks again once the right one is
/// there. With no change waiting, a new size alone (Split View, Stage Manager) starts none. A
/// window size that asks for the same stream leaves the wait as it is, so it holds up no new
/// refresh rate.
fn settle_again(due: &mut Option<Instant>, before: (u32, u32), asked: (u32, u32), now: Instant) {
    if due.is_some() && before != asked {
        settle(due, now, DISPLAY_SETTLE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_policy::choices::LowerBitrate;
    use rubylight_protocol::control::LinkReason;

    const ABOVE: (u32, u32) = (1206, 1400);
    const FULL: (u32, u32) = (2622, 1206);

    /// Plays controls that are there or gone at each second and returns every size asked for, as
    /// `follow_display` asks: once the change settled, and only for another size than the running one.
    fn sizes_asked(started: bool, seconds: &[bool]) -> Vec<(usize, (u32, u32))> {
        let mut room = ControlsRoom::new(started);
        let (start, mut due) = (Instant::now(), None);
        let mut running = if started { ABOVE } else { FULL };
        let mut asked = Vec::new();
        for (second, &there) in seconds.iter().enumerate() {
            for tenth in 0..10 {
                let now = start + Duration::from_millis(second as u64 * 1000 + tenth * 100);
                if let Some(wait) = room.follow(there) {
                    settle(&mut due, now, wait);
                }
                if due.is_none_or(|due| now < due) {
                    continue;
                }
                due = None;
                let size = room.size(running, FULL);
                if size != running {
                    running = size;
                    asked.push((second, size));
                }
            }
        }
        asked
    }

    #[test]
    fn the_stream_fills_the_screen_when_the_controls_leave_and_makes_room_once_they_stay() {
        let mut seconds = [true; 60];
        seconds[5..20].fill(false);
        assert_eq!(sizes_asked(true, &seconds), [(5, FULL), (30, ABOVE)]);
        // A stream that never made room, and one of a fixed size, asks for nothing.
        assert_eq!(sizes_asked(false, &seconds), []);
    }

    #[test]
    fn a_controller_that_drops_again_and_again_changes_the_size_once_each_way_at_most() {
        let mut seconds = [true; 60];
        for second in (5..15).step_by(2) {
            seconds[second] = false;
        }
        assert_eq!(sizes_asked(true, &seconds), [(5, FULL), (24, ABOVE)]);
        // Connected all along and out for a moment three times: the picture stays full.
        let mut seconds = [false; 60];
        for second in [20, 23, 26] {
            seconds[second] = true;
        }
        assert_eq!(sizes_asked(true, &seconds), [(0, FULL)]);
    }

    #[test]
    fn a_turn_keeps_the_longer_wait_and_the_room_above_the_controls() {
        let now = Instant::now();
        let mut due = None;
        settle(&mut due, now, CONTROLS_BACK);
        settle(&mut due, now, DISPLAY_SETTLE);
        assert_eq!(due, Some(now + CONTROLS_BACK));
        let mut room = ControlsRoom::new(true);
        assert_eq!(room.size(ABOVE, FULL), ABOVE);
    }

    fn sized(width: u32, height: u32) -> Display {
        Display {
            width,
            height,
            refresh_hz: 120.0,
            refresh_reported: true,
        }
    }

    #[test]
    fn a_waiting_display_change_goes_out_on_time_while_the_size_holds() {
        let now = Instant::now();
        let mut due = Some(now + DISPLAY_SETTLE);
        let later = now + Duration::from_millis(100);
        settle_again(&mut due, (2420, 1668), (2420, 1668), later);
        assert_eq!(due, Some(now + DISPLAY_SETTLE));
    }

    #[test]
    fn another_size_starts_the_wait_of_a_display_change_over() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let native = (2420, 1668);
        for (label, other) in [
            ("width", (2422, 1668)),
            ("height", (2420, 1670)),
            ("turned", (1668, 2420)),
        ] {
            let mut due = Some(at(300));
            settle_again(&mut due, native, other, at(100));
            assert_eq!(due, Some(at(400)), "{label}");
        }
        // A size on the way that is gone again: both changes count, the last one is waited on.
        let passing = (2422, 1668);
        let mut due = Some(at(300));
        let mut before = native;
        for (ms, asked, expected) in [
            (100, passing, 400),
            (250, passing, 400),
            (290, native, 590),
            (400, native, 590),
        ] {
            settle_again(&mut due, before, asked, at(ms));
            before = asked;
            assert_eq!(due, Some(at(expected)), "after {ms} ms");
        }
    }

    #[test]
    fn another_size_alone_waits_for_no_display_change() {
        let mut due = None;
        settle_again(&mut due, (2420, 1668), (1212, 1668), Instant::now());
        assert_eq!(due, None);
    }

    /// The controls' longer wait stays, and above them a turn asks for no other size.
    #[test]
    fn another_size_keeps_the_wait_for_the_controls() {
        let now = Instant::now();
        let mut due = Some(now + CONTROLS_BACK);
        settle_again(&mut due, (2420, 1668), (1668, 2420), now);
        assert_eq!(due, Some(now + CONTROLS_BACK));
        let mut room = ControlsRoom::new(true);
        assert!(room.keeps_size());
        room.follow(false);
        assert!(!room.keeps_size());
        room.follow(true);
        assert!(room.keeps_size());
        assert!(!ControlsRoom::new(false).keeps_size());
    }

    /// A window dragged to new sizes holds up a waiting refresh rate only where the stream takes
    /// its size from the window.
    #[test]
    fn a_window_size_the_stream_does_not_take_keeps_the_wait() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let running = (1920, 1080);
        let fixed = Settings {
            width: 1920,
            height: 1080,
            fps: 0,
            ..Default::default()
        };
        let native = Settings {
            width: 0,
            height: 0,
            fps: 0,
            ..Default::default()
        };
        let mut before = sized(2420, 1668);
        let (mut fixed_due, mut native_due) = (Some(at(300)), Some(at(300)));
        for (ms, width) in [(100, 2000), (200, 1600), (290, 1211)] {
            let shown = Display {
                refresh_hz: 60.0,
                ..sized(width, 1668)
            };
            for (settings, due) in [(&fixed, &mut fixed_due), (&native, &mut native_due)] {
                let was = display_request_size(settings, before, running);
                let asked = display_request_size(settings, shown, running);
                settle_again(due, was, asked, at(ms));
            }
            before = shown;
            assert_eq!(fixed_due, Some(at(300)), "fixed size after {ms} ms");
            assert_eq!(native_due, Some(at(ms + 300)), "Native after {ms} ms");
        }
    }

    #[test]
    fn a_display_change_asks_for_the_native_size_at_its_scale() {
        let mut settings = Settings {
            width: 0,
            height: 0,
            ..Default::default()
        };
        let asked = |settings: &Settings, width| {
            display_request_size(settings, sized(width, 1668), (1920, 1080))
        };
        assert_eq!(asked(&settings, 2420), (2420, 1668));
        assert_eq!(asked(&settings, 2421), (2422, 1668));
        // Both widths make the same picture at 75 %, so one on the way holds nothing up there.
        settings.native_scale = 75;
        assert_eq!(asked(&settings, 2420), (1816, 1252));
        assert_eq!(asked(&settings, 2421), (1816, 1252));
    }

    /// The size before is the plan's, which the same pass overwrites.
    #[test]
    fn the_wait_compares_with_the_display_before_it_is_replaced() {
        let source = include_str!("adaptation.rs");
        let body = &source[source.find("pub fn follow_display(").unwrap()..];
        let compared = body.find("settle_again(&mut self.display_change").unwrap();
        let replaced = body.find("self.plan.display = display;").unwrap();
        let sent = body.find("self.display_change = None;").unwrap();
        assert!(compared < replaced && replaced < sent);
    }

    #[test]
    fn a_bitrate_set_while_the_pc_answers_goes_out_once_afterwards() {
        let mut waiting = Some(30_000);
        assert_eq!(waiting_bitrate(&mut waiting, true, false, None), None);
        assert_eq!(waiting, Some(30_000), "it waits for the answer");
        // An answer, an error or the stream doctor's own bitrate: the player's goes out, once.
        assert_eq!(
            waiting_bitrate(&mut waiting, false, false, Some(20_000)),
            Some(30_000)
        );
        assert_eq!(waiting_bitrate(&mut waiting, false, false, None), None);
        // Moved away and back to what the PC has just set: nothing to send.
        waiting = Some(20_000);
        assert_eq!(
            waiting_bitrate(&mut waiting, false, false, Some(20_000)),
            None
        );
        assert_eq!(waiting, None);
        // Automatic bitrate owns the bitrate from here on.
        waiting = Some(30_000);
        assert_eq!(waiting_bitrate(&mut waiting, false, true, None), None);
        assert_eq!(waiting, None, "nor later");
    }

    /// The answer took so long that the slider moved on from the number that waited for it.
    #[test]
    fn a_waiting_bitrate_does_not_pull_the_slider_back() {
        let mut slider = 45_000;
        assert_eq!(bitrate_to_send(&mut slider, 40_000, 0), 40_000);
        assert_eq!(slider, 45_000, "steps not sent yet stay");
        assert_eq!(bitrate_to_send(&mut slider, 45_000, 42_000), 42_000);
        assert_eq!(slider, 42_000, "this device's limit");
        // The doctor's trial ends while the player's 30 Mbps wait: the slider shows what goes out.
        slider = 30_000;
        show_doctors_bitrate(&mut slider, Some(30_000), false, 15_000);
        assert_eq!(slider, 30_000);
        show_doctors_bitrate(&mut slider, Some(30_000), true, 15_000);
        assert_eq!(slider, 15_000, "automatic bitrate: nothing goes out");
        slider = 30_000;
        show_doctors_bitrate(&mut slider, None, false, 15_000);
        assert_eq!(slider, 15_000);
    }

    /// Disabling adaptive bitrate (including from Keep my bitrate) must succeed even
    /// while a start request is still in flight (`bitrate_busy == true`).
    #[test]
    fn disabling_abr_for_keep_bitrate_proceeds_while_bitrate_busy() {
        let mut rates = rate_change::RateChange::new(20_000, 60_000, false, 0, 0);
        let mut adaptive_bitrate = true;
        let mut bitrate_policy = Some(bitrate::Bitrate::new(
            VIDEO_FORMAT_H265,
            20_000,
            20_000,
            60,
            (1920, 1080),
            0,
        ));
        let mut host_abr = None;
        let mut host_abr_start: Option<host_abr::AbrStart> = None;
        let bitrate_busy = true;

        // The Keep path while `bitrate_busy == true`.
        let request = rates.keep_now(1_000);
        assert!(request.is_some(), "keep_now sends takeover request");
        assert!(bitrate_busy, "in-flight ABR start must not block disabling");
        if adaptive_bitrate || host_abr_start.is_some() {
            let needs_stop = disable_abr_state(
                &mut bitrate_policy,
                &mut adaptive_bitrate,
                &mut host_abr,
                &mut host_abr_start,
            );
            assert!(!needs_stop);
        }
        assert!(!adaptive_bitrate);
        assert!(bitrate_policy.is_none());
        assert_eq!(
            rate_change::keep_switch(Some(&rates), adaptive_bitrate),
            Some(true)
        );
    }

    #[test]
    fn disabling_in_flight_host_abr_cancels_pending_start_or_requests_stop() {
        // Pending start (not yet turned on): `disable_abr_state` cancels it so the worker turns it off itself.
        let pending = host_abr::AbrStart::default();
        let mut adaptive = false;
        let mut policy = None;
        let mut host_abr = None;
        let mut host_start = Some(pending.clone());
        assert!(!disable_abr_state(
            &mut policy,
            &mut adaptive,
            &mut host_abr,
            &mut host_start
        ));
        assert!(host_start.is_none());
        assert!(
            !pending.turned_on(),
            "worker sees cancelled start and sends AbrRequest::off()"
        );

        // Start already turned on on the host (notice queued, not yet drained): `disable_abr_state` requests stop.
        let active = host_abr::AbrStart::default();
        assert!(active.turned_on());
        let mut host_start = Some(active);
        assert!(disable_abr_state(
            &mut policy,
            &mut adaptive,
            &mut host_abr,
            &mut host_start
        ));
        assert!(host_start.is_none());
    }

    #[test]
    fn host_link_notice_steers_room_only_under_pc_decides_without_client_takeover() {
        let limited_above = LinkNotice {
            state: LinkState::Limited,
            reason: LinkReason::Network,
            ceiling_kbps: 50_000,
            current_kbps: 40_000,
        };
        let limited_cut = LinkNotice {
            current_kbps: 32_500,
            ..limited_above
        };
        let floor = LinkNotice {
            state: LinkState::Floor,
            current_kbps: 5_000,
            ..limited_above
        };

        assert!(host_link_room_for_stream(
            true,
            LowerBitrate::Off,
            false,
            false,
            false,
            false,
            None
        ));
        assert!(host_link_room_for_stream(
            true,
            LowerBitrate::Off,
            false,
            false,
            false,
            false,
            Some(&limited_above)
        ));
        assert!(!host_link_room_for_stream(
            true,
            LowerBitrate::Off,
            false,
            false,
            false,
            false,
            Some(&limited_cut)
        ));
        assert!(!host_link_room_for_stream(
            true,
            LowerBitrate::Off,
            false,
            false,
            false,
            false,
            Some(&floor)
        ));

        // Non-0x5538 hosts, "keep", Keep my bitrate, manual bitrate, or active client ABR never claim host link room;
        // if "sooner" stopped or was turned off before any client bitrate write, the active 0x5538 host still steers.
        assert!(!host_link_room_for_stream(
            false,
            LowerBitrate::Off,
            false,
            false,
            false,
            false,
            None
        ));
        assert!(!host_link_room_for_stream(
            true,
            LowerBitrate::WhenFramesLost,
            false,
            false,
            false,
            true,
            None
        ));
        assert!(host_link_room_for_stream(
            true,
            LowerBitrate::WhenFramesLost,
            false,
            false,
            false,
            false,
            None
        ));
        assert!(!host_link_room_for_stream(
            true,
            LowerBitrate::Keep,
            false,
            false,
            false,
            false,
            None
        ));
        assert!(!host_link_room_for_stream(
            true,
            LowerBitrate::Off,
            true,
            false,
            false,
            false,
            None
        ));
        assert!(!host_link_room_for_stream(
            true,
            LowerBitrate::Off,
            false,
            true,
            false,
            false,
            None
        ));
        assert!(!host_link_room_for_stream(
            true,
            LowerBitrate::Off,
            false,
            false,
            true,
            false,
            None
        ));
        assert!(!host_link_room_for_stream(
            true,
            LowerBitrate::Off,
            false,
            false,
            false,
            true,
            None
        ));

        // Once the client wrote any bitrate this session (`client_took_bitrate`), host `0x5538` stood back
        // even if Keep my bitrate or Stream Doctor trial is later turned off/undone.
        use rubylight_protocol::rate_change::{Outcome, Reason, Status};
        let mut rates = rate_change::RateChange::new(20_000, 60_000, false, 0, 0);
        let query = rates.query_request(0);
        let q_ans = rates.result(
            &RateChangeResult {
                serial: query.serial,
                bitrate_kbps: 20_000,
                fps_millihz: 60_000,
                bitrate: Outcome::UNCHANGED,
                fps: Outcome::UNCHANGED,
                own_kbps: 0,
            },
            100,
        );
        assert!(
            !q_ans.took_bitrate,
            "query never takes host bitrate ownership"
        );
        let keep_req = rates.keep_now(1_000).unwrap();
        let k_ans = rates.result(
            &RateChangeResult {
                serial: keep_req.serial,
                bitrate_kbps: 20_000,
                fps_millihz: 60_000,
                bitrate: Outcome {
                    status: Status::Applied,
                    reason: Reason::None,
                },
                fps: Outcome::UNCHANGED,
                own_kbps: 0,
            },
            1_100,
        );
        assert!(k_ans.took_bitrate);
        rates.release();
        assert!(!host_link_room_for_stream(
            !k_ans.took_bitrate,
            LowerBitrate::Off,
            rates.kept(),
            false,
            false,
            false,
            None
        ));
        assert!(nightjar_policy::quality::quality_takes_bitrate(
            rates.kept(),
            true,
            false,
            false,
            false,
            !k_ans.took_bitrate
        ));
    }
}
