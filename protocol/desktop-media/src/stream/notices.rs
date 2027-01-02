//! What the session and its threads report while streaming: notices and control events.

use super::*;

impl Streaming {
    /// Handles queued notices from the session threads. Control events that need the
    /// controllers are applied to `pads`.
    /// `away`: the window is minimized or hidden.
    pub fn drain_notices(&mut self, pads: &mut Gamepads, away: bool, virtual_keyboard_open: bool) {
        #[cfg(windows)]
        let mut notices = std::mem::take(&mut *lock(&self.shared.notices));
        #[cfg(not(windows))]
        let notices = std::mem::take(&mut *lock(&self.shared.notices));
        // The direct pass queued an HDR histogram notice while drawing; it has no
        // notice path of its own, so it joins the queue here.
        #[cfg(windows)]
        {
            if let Some(text) = self.texture.take_histogram_failed() {
                notices.push(Notice::HistogramFailed(text));
            }
        }
        // The bitrate the PC has just taken, as it was asked for.
        let mut just_set = None;
        for notice in notices {
            match notice {
                Notice::Terminated(code) => {
                    self.exit.get_or_insert(Exit::Terminated(code));
                }
                Notice::DecoderFallback(text) => {
                    let hidden = self.settings.hide_connection_warnings;
                    let toast = self.software_decoding.began(text, hidden);
                    self.needs_redraw = true;
                    if let Some(text) = toast {
                        self.show_toast(text);
                    }
                }
                Notice::HistogramFailed(text) | Notice::DecoderChanged(text) => {
                    if !self.settings.hide_connection_warnings {
                        self.show_toast(text);
                    }
                }
                Notice::NativeFallback(text) => {
                    self.show_toast(text);
                }
                Notice::EchoCancelOff(text) => {
                    if !self.settings.hide_connection_warnings {
                        self.show_toast(text);
                    }
                }
                Notice::PassthroughOpus => {
                    if !self.settings.hide_connection_warnings {
                        self.show_toast(tr(
                            "The PC did not offer PCM audio. This stream plays Opus.",
                        ));
                    }
                }
                Notice::HiResFallback {
                    requested_hz,
                    actual_hz,
                    opus,
                } => {
                    let wanted = format!("{:.1} kHz", requested_hz as f64 / 1000.0)
                        .replace(".0 ", " ");
                    let actual = format!("{:.1} kHz", actual_hz as f64 / 1000.0)
                        .replace(".0 ", " ");
                    let text = if opus {
                        format!("{wanted} sound is unavailable here. Playing Opus at {actual}.")
                    } else {
                        format!("{wanted} sound is unavailable here. Playing PCM at {actual}.")
                    };
                    self.show_toast(text);
                }
                Notice::LaunchWarning(warning) => {
                    if let Some(text) = launch_warning_text(&warning) {
                        // Keep setup notices in Control Center. Surface a missing second pad
                        // at launch if warnings are on. A Steam account change always shows.
                        if launch_alert(&warning.code, self.settings.hide_connection_warnings) {
                            self.show_toast(text.clone());
                        }
                        self.launch_notice = Some(text);
                    }
                }
                Notice::DecoderFailed(text) => {
                    self.exit.get_or_insert(Exit::DecoderFailed(text));
                }
                Notice::RenderDeviceLost(text) => {
                    self.note_render_device_lost(text);
                }
                Notice::MicrophoneFailed(text) => {
                    self.microphone = None;
                    self.microphone_muted = true;
                    // Microphone only says so where it says "Microphone on", not as muted.
                    self.microphone_unavailable = self.plan.mic_only();
                    // One toast per stream, like EchoCancelOff: the failure state above is
                    // reapplied per notice, the words only once.
                    if !self
                        .shared
                        .mic_failed_noted
                        .swap(true, std::sync::atomic::Ordering::Relaxed)
                    {
                        self.show_toast(text);
                    }
                }
                Notice::Clipboard(result) => {
                    self.clipboard_busy = false;
                    match result {
                        Ok(Some(text)) => {
                            let text = std::ffi::CString::new(text);
                            if !text
                                .as_ref()
                                .is_ok_and(|text| unsafe { SDL_SetClipboardText(text.as_ptr()) })
                            {
                                self.show_toast(tr(
                                    "Could not copy the PC clipboard to this device.",
                                ));
                            }
                        }
                        // Sent: the PC's clipboard changed; nothing here needs saying.
                        Ok(None) => {}
                        Err(error) => self.show_toast(error),
                    }
                }
                Notice::ClipboardImage(result) => {
                    self.clipboard_busy = false;
                    match result {
                        Ok(Some(image)) => match crate::clipboard::write(image) {
                            Ok(()) => {}
                            Err(error) => self.show_toast(trf(
                                "Could not put the PC’s image on this device’s clipboard: {}",
                                &[&error],
                            )),
                        },
                        Ok(None) => {}
                        Err(error) => self.show_toast(error),
                    }
                }
                Notice::ClipboardSyncAsync(done) => {
                    if let Some(step) = self
                        .clipboard_sync
                        .as_mut()
                        .map(|sync| sync.async_done(done, Instant::now()))
                    {
                        self.clipboard_sync_step(step);
                    }
                }
                Notice::KeyboardLayout(layout) => {
                    #[cfg(target_os = "linux")]
                    self.on_keyboard_layout_probe(layout);
                    #[cfg(not(target_os = "linux"))]
                    let _ = layout;
                }
                Notice::Control(event) => self.control_event(event, pads),
                Notice::ServerCommand(result) => {
                    let sent = result.and_then(|payload| {
                        self.session
                            .send(ClientMessage::ServerCommand(payload))
                            .map_err(|error| trf("Could not send the command: {}", &[&error]))
                    });
                    self.command.finished(sent.is_ok().then(Instant::now));
                    if let Err(error) = sent {
                        self.show_toast(error);
                    }
                }
                Notice::HostMenu(result) => {
                    if let Err(error) = result {
                        self.show_toast(error);
                    }
                }
                Notice::Guests(answer) => {
                    self.needs_redraw |= self.guests.redraw_for(&answer, self.menu_visible);
                    for toast in self.guests.answered(answer, Instant::now()) {
                        self.show_toast(toast);
                    }
                    if let Some(action) = self.guests.take_pending() {
                        self.guest_action(action);
                    }
                }
                Notice::HostAudio(answer) => {
                    if let Err(error) = self.host_audio.answered(answer) {
                        self.show_toast(error);
                    }
                    let code = match self.host_audio.hires_status() {
                        Some("exact") => 1,
                        Some("converted") => 2,
                        _ => 0,
                    };
                    self.shared
                        .counters
                        .audio_hires_status
                        .store(code, std::sync::atomic::Ordering::Release);
                    self.needs_redraw = true;
                }
                Notice::SpatialSound(look) => self.looked_at_output(look),
                Notice::PartyAudio(answer) => self.party_audio_answered(answer),
                Notice::NetworkChanged(hint, after_loss) => {
                    // A session without roaming (off, or a host that does not roam) never roams,
                    // but still says whether its connection carries on.
                    let change = self.session.network_changed(hint);
                    self.network_changed(change);
                    if after_loss {
                        self.network_returned(change, hint.metered, away);
                    }
                }
                Notice::NetworkLost => {
                    pads.stop_rumble();
                    self.network_lost(away);
                }
                Notice::AdaptiveBitrate(result) => {
                    if result.is_ok() {
                        self.client_took_bitrate = true;
                    }
                    if let Some(error) = apply_adaptive_bitrate_notice(
                        result,
                        &mut self.bitrate_busy,
                        &mut self.adaptive_bitrate,
                        &mut self.facts.bitrate_kbps,
                        &mut self.bitrate_kbps,
                        &mut self.rate_change,
                        &mut self.bitrate_policy,
                        self.facts.format,
                        self.facts.fps.max(1) as u32,
                        (
                            u32::from(self.requested_mode.width),
                            u32::from(self.requested_mode.height),
                        ),
                        self.started.elapsed().as_millis() as u64,
                    ) {
                        self.show_toast(error);
                    }
                }
                Notice::HostAbr(result) => {
                    if let Some(error) = apply_host_abr_notice(
                        result,
                        &mut self.bitrate_busy,
                        &mut self.adaptive_bitrate,
                        &mut self.facts.bitrate_kbps,
                        &mut self.bitrate_kbps,
                        &mut self.host_abr,
                        &mut self.host_abr_start,
                        self.started.elapsed().as_millis() as u64,
                    ) {
                        self.show_toast(error);
                    }
                }
                Notice::HostAbrAction(action) => {
                    if let Some(kbps) = self
                        .host_abr
                        .as_mut()
                        .and_then(|abr| abr.answered(action.as_ref()))
                    {
                        if let Some(action) = &action {
                            eprintln!("nightjar: the PC set {kbps} kbps: {}", action.reason);
                        }
                        self.facts.bitrate_kbps = i32::try_from(kbps).unwrap_or(i32::MAX);
                        self.bitrate_kbps = kbps;
                    }
                }
                Notice::Bitrate { requested, result } => {
                    self.bitrate_busy = false;
                    match result {
                        Ok(kbps) => {
                            just_set = Some(requested);
                            let before = self.facts.bitrate_kbps.max(0) as u32;
                            self.client_took_bitrate = true;
                            self.facts.bitrate_kbps = i32::try_from(kbps).unwrap_or(i32::MAX);
                            // Moved on since: the slider keeps where it stands.
                            if self.bitrate_kbps == requested {
                                self.bitrate_kbps = kbps;
                            }
                            if let Some(rates) = &mut self.rate_change {
                                rates.bitrate_set(kbps, self.started.elapsed().as_millis() as u64);
                            }
                            if let Some(policy) = &mut self.bitrate_policy {
                                policy.applied(
                                    requested,
                                    kbps,
                                    self.started.elapsed().as_millis() as u64,
                                );
                                self.note_smoother_rate(before, kbps);
                            } else {
                                // A manual change replaces the doctor's trial, and a reconnect keeps it.
                                // The set bitrate shows in the overlay and menu; no toast.
                                self.keep_manual_bitrate(kbps);
                                self.doctor.trial.clear();
                            }
                        }
                        Err(error) => {
                            self.adaptive_bitrate = false;
                            self.bitrate_policy = None;
                            self.show_toast(error);
                        }
                    }
                }
                Notice::HealthTrial(outcome, automatic) => {
                    self.bitrate_busy = false;
                    let before = outcome.live_kbps;
                    let confirmed = outcome.result.is_ok();
                    let (kbps, toast) = doctor::finished(&mut self.doctor.trial, outcome);
                    if let Some(kbps) = kbps.filter(|kbps| *kbps > 0) {
                        self.client_took_bitrate = true;
                        self.facts.bitrate_kbps = i32::try_from(kbps).unwrap_or(i32::MAX);
                        super::adaptation::show_doctors_bitrate(
                            &mut self.bitrate_kbps,
                            self.bitrate_again,
                            self.adaptive_bitrate,
                            kbps,
                        );
                        if let Some(rates) = &mut self.rate_change {
                            rates.bitrate_set(kbps, self.started.elapsed().as_millis() as u64);
                        }
                    }
                    // Automatic bitrate or quality started meanwhile: it owns the bitrate from here on.
                    if self.automatic_bitrate() {
                        self.doctor.trial.clear();
                    }
                    if !automatic {
                        self.show_toast(toast);
                    } else if !confirmed {
                        eprintln!("nightjar: skipped automatic bitrate trial: {toast}");
                    } else if let Some(kbps) = kbps {
                        self.note_smoother_rate(before, kbps);
                    }
                }
                Notice::Doctor(answer) => self.doctor_answer(answer),
                Notice::ClientCommand(text) | Notice::UsbMissing(text) => self.show_toast(text),
                Notice::HardwareMetrics { generation, result } => {
                    let answer = hardware_answer(&result);
                    match &result {
                        Err(error) if answer == HardwareAnswer::Unavailable => {
                            eprintln!("nightjar: host hardware readings unavailable: {error}")
                        }
                        Err(error) => eprintln!("nightjar: host hardware readings failed: {error}"),
                        Ok(_) => {}
                    }
                    if self.hardware_poll.answered(
                        generation,
                        self.started.elapsed().as_millis() as u64,
                        answer,
                    ) {
                        self.hardware = result.ok();
                    }
                }
                Notice::Stage(_)
                | Notice::StartWaits(_)
                | Notice::Reconnecting(_)
                | Notice::WaitingFor(_)
                | Notice::Started => {}
            }
        }
        if let Some(kbps) = super::adaptation::waiting_bitrate(
            &mut self.bitrate_again,
            self.bitrate_busy,
            self.adaptive_bitrate,
            just_set,
        ) {
            self.set_bitrate(kbps);
        }
        self.poll_guests();
        self.poll_party_audio();
        self.poll_spatial_sound();
        // A controller forwarded over USB pauses here and comes back once that stops.
        if pads.arbitration_due() {
            let audio = self.controller_audio_available();
            let input = self
                .sends_controllers()
                .then(|| self.session.input_handle());
            let failed = pads.arbitrate_handle(input.as_ref(), audio);
            for why in failed {
                self.show_toast(why.message());
            }
        }
        let sc26_input = self
            .sends_controllers()
            .then(|| self.session.input_handle());
        pads.note_sc26_away(sc26_away(
            self.menu_visible && !self.split_pads_play(),
            self.pads_focused(),
            self.settings.background_controllers,
        ));
        let sc26_send_live = self.sends_controllers()
            && sc26_live_forwarding_allowed(
                (self.menu_visible && !self.split_pads_play()) || self.split_input_held(),
                self.curtain_down(),
                virtual_keyboard_open || self.radial_wheel_visible,
                self.pads_focused(),
                self.settings.background_controllers,
            );
        let sc26_action = pads.poll_sc26_handle_with_local_actions(
            sc26_input.as_ref(),
            sc26_send_live,
            local_controller_action_allowed(self.pads_focused()),
        );
        match local_controller_action(sc26_action, self.pads_focused()) {
            Some(Action::Quit) => self.exit = Some(Exit::User),
            Some(Action::Menu) => self.guide_menu = true,
            Some(Action::Shortcut(combo)) => self.send_pad_shortcut(pads, combo),
            _ => {}
        }
        if let Some(notice) = pads.take_sc26_permission_notice() {
            if !self.settings.hide_connection_warnings {
                self.add_toast(notice);
            } else {
                eprintln!("nightjar: {notice}");
            }
        }
        self.route_microphones(pads);
        let audio_count = pads.pads.iter().filter(|p| p.audio.is_some()).count();
        if audio_count == 0 {
            if self.shared.controller_audio.has_any() {
                lock(&self.shared.controller_audio).clear();
            }
        } else {
            let mut sinks = lock(&self.shared.controller_audio);
            let same = sinks.len() == audio_count
                && sinks
                    .iter()
                    .zip(pads.pads.iter().filter_map(|p| p.audio.as_ref()))
                    .all(|(existing, audio)| {
                        std::ptr::eq(
                            std::sync::Weak::as_ptr(existing),
                            Arc::as_ptr(&audio.playback),
                        )
                    });
            if !same {
                sinks.clear();
                sinks.extend(pads.pads.iter().filter_map(|p| {
                    p.audio
                        .as_ref()
                        .map(|audio| Arc::downgrade(&audio.playback))
                }));
            }
        }
        if !virtual_keyboard_open {
            self.tick_controller_mouse(pads);
        }
        if !virtual_keyboard_open
            && self.sends_controllers()
            && !self.menu_visible
            && (self.pads_focused()
                || (self.settings.background_controllers && !self.curtain_down()))
        {
            // Only while a Guide press is pending: otherwise no input lock or control-thread wake per loop.
            if pads.guide_waiting() {
                let now = Instant::now();
                let suppress_host = self.curtain_down();
                let mut triggered = false;
                self.session
                    .input(|q| triggered = pads.guide_tick_mode(now, suppress_host, q));
                self.guide_menu |= local_guide_menu_allowed(triggered, self.pads_focused());
                if let Some(combo) = pads.take_tick_shortcut() {
                    self.send_pad_shortcut(pads, combo);
                }
            }
            self.guide_waiting = pads.guide_waiting();
        } else {
            self.guide_waiting = false;
        }
        if self.sends_controllers() {
            let mut status = [0u8; 16];
            if self.controller_audio_available() {
                for pad in &pads.pads {
                    if let (Some(slot), Some(audio)) = (pad.slot(), &pad.audio) {
                        status[usize::from(slot)] =
                            audio.status(self.settings.microphone, self.microphone_muted);
                    } else if let Some(slot) = pad.slot().filter(|_| pad.plays_pcm()) {
                        // Bluetooth: playback, no microphone.
                        status[usize::from(slot)] = 1;
                    }
                }
            }
            if status != self.audio_status.0
                || self.audio_status.1.elapsed() >= Duration::from_secs(1)
            {
                for (index, &flags) in status.iter().enumerate() {
                    if flags != 0 || self.audio_status.0[index] != 0 {
                        let _ = self.session.send(ClientMessage::ControllerAudioStatus {
                            controller: index as u16,
                            flags,
                        });
                    }
                }
                self.audio_status = (status, Instant::now());
            }
        }
    }

    /// Services due 250 Hz controller-mouse ticks and updates the next wake deadline. Called both
    /// in `drain_notices` and immediately after `wait_stream_events` so ticks transmit before any
    /// blocking present pass.
    pub fn tick_controller_mouse(&mut self, pads: &mut Gamepads) {
        self.controller_mouse_active = false;
        self.controller_mouse_next_tick = None;
        if self.sends_controllers()
            && !self.menu_visible
            && (self.pads_focused() || self.settings.background_controllers)
            && pads.mouse_active()
        {
            // Release a remote drag before the gamepad can take over the left button.
            self.close_remote_pointer();
            pads.set_mouse_lines(self.mouse_lines());
            let points = self.stick_may_point();
            let mut active = false;
            self.session.input(|q| {
                active = self
                    .direct_motion
                    .with_stick(points, |stick| pads.update_mouse(stick, q));
            });
            self.controller_mouse_active = active;
            let now = Instant::now();
            self.controller_mouse_next_tick = pads.mouse_next_tick_in(now).map(|due| now + due);
        }
        let moved = pads.take_mouse_moves();
        if self.controller_mouse_active && moved != (0, 0) {
            self.remote_keys.pointer_moved = true;
        }
        self.note_stick_moves(self.controller_mouse_active.then_some(moved));
    }

    /// Keeps the presenting side's idle wait loop awake (20 ms cap) when Split Screen's second side
    /// has a pending Guide hold, keyboard shortcut, or button combination timer.
    pub fn note_peer_guide_waiting(&mut self, waiting: bool) {
        self.guide_waiting |= waiting;
    }

    pub(super) fn control_event(&mut self, event: ControlEvent, pads: &mut Gamepads) {
        match event {
            ControlEvent::ControllerHaptics(pcm) if self.controller_audio_available() => {
                pads.pcm(pcm, false)
            }
            ControlEvent::ControllerSpeaker(pcm) if self.controller_audio_available() => {
                pads.pcm(pcm, true)
            }
            ControlEvent::ControllerAudioControl(payload) if self.controller_audio_available() => {
                pads.audio_control(&payload);
                if pads
                    .pads
                    .iter()
                    .any(|p| p.audio.as_ref().is_some_and(|a| a.host_muted))
                {
                    self.microphone_muted = true;
                    self.microphone = None;
                }
            }
            ControlEvent::Rumble {
                controller,
                low_frequency,
                high_frequency,
            } => {
                if self.rumble_allowed() || (low_frequency == 0 && high_frequency == 0) {
                    pads.rumble(controller, low_frequency, high_frequency);
                    let now_ms = self.started.elapsed().as_millis() as u64;
                    let combined = low_frequency.max(high_frequency);
                    let dev_amp = (combined >> 8) as u8;
                    self.mobile
                        .rumble_mixer
                        .set_device_host_amplitude(dev_amp, now_ms);
                    #[cfg(any(target_os = "ios", target_os = "tvos"))]
                    self.mobile
                        .host_rumble(low_frequency, high_frequency, &self.settings, pads);
                }
            }
            ControlEvent::RumbleTriggers {
                controller,
                left,
                right,
            } => {
                if self.rumble_allowed() || (left == 0 && right == 0) {
                    pads.rumble_triggers(controller, left, right);
                }
            }
            ControlEvent::SetControllerLed {
                controller,
                r,
                g,
                b,
            } => pads.set_led(controller, r, g, b),
            ControlEvent::AdaptiveTriggers {
                controller,
                event_flags,
                type_left,
                type_right,
                left,
                right,
            } => {
                pads.adaptive_triggers(
                    controller,
                    event_flags,
                    type_left,
                    type_right,
                    &left,
                    &right,
                );
            }
            ControlEvent::SetMotionEventState {
                controller,
                motion_type,
                report_rate_hz,
            } if self.sends_controllers() => {
                let input = self.session.input_handle();
                pads.set_motion(controller, motion_type, report_rate_hz, Some(&input));
            }
            ControlEvent::HostTiming(records) => {
                if let Some(csv) = &self.timing_csv {
                    csv.reports(&records);
                }
                for (r, extra) in records {
                    self.window.host_timing(&r, extra.as_ref());
                    self.doctor.host_sent(r.frame, r.host_us, r.send_us);
                    self.timings.push_back((r.frame, u64::from(r.host_us)));
                    if self.timings.len() > 64 {
                        self.timings.pop_front();
                    }
                }
            }
            ControlEvent::LinkNotice(notice) => {
                // A cut before the PC's answer to the bitrate query: that answer may hold it.
                if let Some(rates) = &mut self.rate_change {
                    if notice.state != LinkState::Full {
                        rates.pc_lowered();
                    }
                    if !self.client_took_bitrate {
                        let (cur, ceil) = if notice.state == LinkState::Full {
                            (1, 1)
                        } else {
                            (notice.current_kbps, notice.ceiling_kbps)
                        };
                        rates.sync_host_link(cur, ceil);
                    }
                }
                if self.settings.bitrate_kbps == 0 && notice.state != LinkState::Full {
                    self.note_smoother_rate(notice.ceiling_kbps, notice.current_kbps);
                } else if let Some(toast) = super::stats::link_notice_toast(
                    &notice,
                    self.link_lowered_told,
                    self.overlay_visible,
                    self.settings.lower_bitrate.keeps(),
                    self.bitrate_kept(),
                ) {
                    self.link_lowered_told = true;
                    self.show_toast(toast);
                }
                self.link_notice = (notice.state != LinkState::Full).then_some(notice);
            }
            ControlEvent::PipelineRates(report) => self.pipeline_rates = Some(report),
            ControlEvent::RateChange(result) => self.rate_change_result(&result),
            ControlEvent::QuickSuspend(report) => {
                let was_paused = self.quick_suspend.paused();
                self.quick_suspend_state(report);
                if !was_paused && self.quick_suspend.paused() {
                    pads.stop_rumble();
                    pads.set_deck_imu_sending(false);
                }
            }
            ControlEvent::StreamDvrState(state) => self.dvr_state(state),
            ControlEvent::StreamDvrClip(clip) => self.dvr_clip(&clip),
            ControlEvent::AccessNotice(notice) => match notice {
                rubylight_protocol::access::Notice::Ending(_) => self.show_toast(tr(
                    "Save your game. Access to this PC ends in 5 minutes or less.",
                )),
                rubylight_protocol::access::Notice::Ended => self.access_ended = true,
            },
            ControlEvent::GuestsChanged => self.guests.reader.changed(),
            ControlEvent::RunningGame(app) => {
                eprintln!("nightjar: Steam layout: PC reported app ID={app:?}");
                self.running_game = Some(app);
            }
            ControlEvent::LaunchCurtain(state) => self.curtain_heard(state),
            ControlEvent::PartyAudio(state) => self.party_audio_wire_sync(state),
            ControlEvent::ClockSync { reply, received } => {
                let receive_us =
                    session::now_us().saturating_sub(received.elapsed().as_micros() as u64);
                self.offset.add(&reply, receive_us);
                self.capture_clock
                    .accept_clock_sync_reply(&reply, receive_us);
            }
            ControlEvent::CaptureClock { reply, received } => {
                let receive_us =
                    session::now_us().saturating_sub(received.elapsed().as_micros() as u64);
                self.capture_clock.accept_capture_reply(&reply, receive_us);
            }
            ControlEvent::HdrMode { enabled, metadata } => {
                self.texture.set_hdr_mode(enabled, metadata);
                self.needs_redraw = true;
            }
            ControlEvent::CursorShape(shape) => match self.cursor.apply(shape) {
                Ok(true) => self.needs_redraw = true,
                Ok(false) => {}
                Err(error) => {
                    // The default arrow stands in for the sprite now.
                    self.needs_redraw |= self.cursor.draws_overlay();
                    self.cursor_error(error);
                }
            },
            ControlEvent::CursorPosition(pos) => {
                if self.cursor.apply_position(pos) {
                    self.needs_redraw = true;
                }
            }
            // Applied with the window right after the notices (`Streaming::follow_mouse`).
            ControlEvent::CursorState(state) if self.cursor.automatic => {
                if let Some(auto) = self.mouse_auto.as_mut() {
                    auto.heard(state);
                }
            }
            ControlEvent::CursorShapeRejected(reason) if self.cursor.enabled => {
                if self.cursor.default_cursor() {
                    self.needs_redraw = true;
                }
                self.cursor_error(reason.to_owned());
            }
            ControlEvent::SteamHaptic(haptic) => {
                if self.rumble_allowed() {
                    pads.steam_haptic(&haptic);
                }
            }
            ControlEvent::SteamSettings(settings) => pads.steam_settings(&settings),
            ControlEvent::SteamRejected {
                message_type,
                error,
            } => {
                eprintln!(
                    "nightjar: dropping Steam Controller message {message_type:#06x}: {error:?}"
                );
            }
            ControlEvent::Roam(event) => eprintln!("nightjar: {event}"),
            #[cfg(target_os = "ios")]
            ControlEvent::TextInput(notice) => {
                if self.facts.text_input && self.settings.keyboard_follows_text_fields {
                    let playing = self.session.input(|q| q.playing(Instant::now()));
                    self.text_field.notice_ios(
                        &notice,
                        crate::ios_bridge::known_foldable(),
                        text_field::request(true, false, &self.plan.info.capabilities).field_rect,
                        playing,
                    );
                }
            }
            #[cfg(not(target_os = "ios"))]
            ControlEvent::TextInput(notice) => {
                let playing = self.session.input(|q| q.playing(Instant::now()));
                let remote_pointer = self.remote_pointer_on();
                self.text_field
                    .notice_from_host(&notice, playing, remote_pointer);
            }
            ControlEvent::ClipboardSync(frame) => {
                if let Some(step) = self
                    .clipboard_sync
                    .as_mut()
                    .map(|sync| sync.received(frame, Instant::now()))
                {
                    self.clipboard_sync_step(step);
                }
            }
            ControlEvent::ClipboardSyncRejected(bytes) => {
                if let Some(step) = self
                    .clipboard_sync
                    .as_mut()
                    .map(|sync| sync.rejected(bytes))
                {
                    self.clipboard_sync_step(step);
                }
            }
            ControlEvent::Usb(message) => match &self.usb {
                Some(usb) => {
                    if let Some(waited) = usb.on_message(message) {
                        // It worked here until now: a key held on it would stay down on the PC.
                        self.raise_all_keys();
                        if let Some(usb) = &self.usb {
                            usb.open_again(waited);
                        }
                    }
                }
                None => eprintln!("nightjar: USB: ignored {message:?}: USB forwarding is off here"),
            },
            ControlEvent::FrameWarpModel(model) => {
                if let Some(line) = self
                    .frame_warp
                    .as_mut()
                    .and_then(|presenter| presenter.model(&model))
                {
                    eprintln!("{line}");
                }
            }
            _ => {}
        }
    }

    /// What the PC said about how this stream started, for the Control Center's Quick page: the
    /// same words as its toast, for as long as the stream runs.
    pub fn launch_notice(&self) -> Option<&str> {
        self.launch_notice.as_deref()
    }

    /// The load of the PC's video encoder as last read, for the Control Center's Picture page;
    /// `None` while the PC's readings are not asked for or say nothing of the encoder.
    pub fn encoder_load(&self) -> Option<String> {
        self.hardware
            .as_ref()
            .and_then(super::overlay::encoder_load)
    }

    fn cursor_error(&mut self, error: String) {
        eprintln!("nightjar: cursor: {error}");
        if !self.cursor_warning {
            self.cursor_warning = true;
            if !self.settings.hide_connection_warnings {
                self.show_toast(tr(
                    "The PC’s cursor could not be drawn; using the default pointer.",
                ));
            }
        }
    }
}

/// Applies a completed `Notice::AdaptiveBitrate` result. Always clears `bitrate_busy`; if adaptive
/// bitrate was disabled while the request was in flight, ignores the stale result.
#[allow(clippy::too_many_arguments)]
fn apply_adaptive_bitrate_notice(
    result: Result<(u32, u32), String>,
    bitrate_busy: &mut bool,
    adaptive_bitrate: &mut bool,
    facts_bitrate_kbps: &mut i32,
    bitrate_kbps: &mut u32,
    rate_change: &mut Option<rate_change::RateChange>,
    bitrate_policy: &mut Option<bitrate::Bitrate>,
    format: u32,
    fps: u32,
    mode: (u32, u32),
    now_ms: u64,
) -> Option<String> {
    *bitrate_busy = false;
    if !*adaptive_bitrate {
        return None;
    }
    match result {
        Ok((ceiling, current)) => {
            *facts_bitrate_kbps = i32::try_from(current).unwrap_or(i32::MAX);
            *bitrate_kbps = current;
            if let Some(rates) = rate_change {
                rates.bitrate_set(current, now_ms);
            }
            *bitrate_policy = Some(bitrate::Bitrate::new(
                format, ceiling, current, fps, mode, now_ms,
            ));
            None
        }
        Err(error) => {
            *adaptive_bitrate = false;
            Some(error)
        }
    }
}

/// Applies a completed `Notice::HostAbr` result. Always clears `bitrate_busy`; if host ABR was
/// cancelled (`host_abr_start` already taken by `stop_host_abr`), ignores the stale result.
#[allow(clippy::too_many_arguments)]
fn apply_host_abr_notice(
    result: Result<Option<nightjar_core::http::foundation::AbrConfigured>, String>,
    bitrate_busy: &mut bool,
    adaptive_bitrate: &mut bool,
    facts_bitrate_kbps: &mut i32,
    bitrate_kbps: &mut u32,
    host_abr: &mut Option<host_abr::HostAbr>,
    host_abr_start: &mut Option<host_abr::AbrStart>,
    now_ms: u64,
) -> Option<String> {
    *bitrate_busy = false;
    if host_abr_start.is_none() {
        return None;
    }
    match result {
        Ok(Some(configured)) => {
            let abr =
                host_abr::HostAbr::new(&configured, (*facts_bitrate_kbps).max(0) as u32, now_ms);
            eprintln!(
                "nightjar: the PC's automatic bitrate is on: {} kbps, at most {} kbps",
                abr.current_kbps, configured.max_bitrate
            );
            *facts_bitrate_kbps = i32::try_from(abr.current_kbps).unwrap_or(i32::MAX);
            *bitrate_kbps = abr.current_kbps;
            *host_abr = Some(abr);
            *adaptive_bitrate = true;
            None
        }
        Ok(None) => {
            *host_abr_start = None;
            eprintln!("nightjar: the PC has no automatic bitrate");
            None
        }
        Err(error) => {
            *host_abr_start = None;
            Some(error)
        }
    }
}

fn launch_alert(code: &str, hidden: bool) -> bool {
    use nightjar_core::http::launch_warning::{
        LAUNCH_MONITOR_NOT_ALLOWED, LAUNCH_MONITOR_UNAVAILABLE, PAIR_CONTROLLERS,
        STEAM_ACCOUNT_KEPT,
    };
    // The stream shows another monitor than the one asked for: say so where it is looked for.
    let says_why = matches!(
        code,
        PAIR_CONTROLLERS | LAUNCH_MONITOR_UNAVAILABLE | LAUNCH_MONITOR_NOT_ALLOWED
    );
    code == STEAM_ACCOUNT_KEPT || (!hidden && says_why)
}

/// Name the two controller settings as they appear in this app, and say in the player's language
/// why the stream does not show the monitor they picked. For other warnings prefer the PC's cleaned
/// text, then the local fallback if known.
fn launch_warning_text(warning: &nightjar_core::http::LaunchWarning) -> Option<String> {
    use nightjar_core::http::launch_warning::{
        LAUNCH_MONITOR_NOT_ALLOWED, LAUNCH_MONITOR_UNAVAILABLE, PAIR_CONTROLLERS,
        VIRTUAL_DISPLAY_DISABLED_BY_CLIENT, VIRTUAL_DISPLAY_UNAVAILABLE,
    };
    if warning.code == LAUNCH_MONITOR_UNAVAILABLE {
        return Some(
            tr("The monitor you picked is not available, so this stream shows the PC’s own choice.")
                .into(),
        );
    }
    if warning.code == LAUNCH_MONITOR_NOT_ALLOWED {
        return Some(
            tr("The PC does not let this device pick a monitor, so this stream shows the PC’s own choice. To change that, allow Keyboard for this device in Rubylight on the PC.")
                .into(),
        );
    }
    if warning.code == PAIR_CONTROLLERS {
        return Some(trf(
            "To use two controllers, choose {0} under {1}. Then select a different controller in each game.",
            &[&tr("Separate players"), &tr("Controllers")],
        ));
    }
    if let Some(message) = &warning.message {
        return Some(message.clone());
    }
    match warning.code.as_str() {
        VIRTUAL_DISPLAY_UNAVAILABLE => Some(tr("The PC’s virtual display is unavailable, so this stream shows its physical display.").into()),
        VIRTUAL_DISPLAY_DISABLED_BY_CLIENT => Some(tr("This device asked for the PC’s own display, so the stream does not use a virtual display.").into()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nightjar_core::http::foundation::AbrConfigured;

    #[test]
    fn split_games_controller_hint_respects_hidden_warnings() {
        assert!(launch_alert("split_game_controllers", false));
        assert!(!launch_alert("split_game_controllers", true));
        assert!(launch_alert("steam_account_kept", true));
        assert!(!launch_alert("other", false));
        for monitor in ["launch_monitor_unavailable", "launch_monitor_not_allowed"] {
            assert!(launch_alert(monitor, false));
            assert!(!launch_alert(monitor, true));
        }
    }

    #[test]
    fn a_monitor_that_is_not_there_is_explained_in_the_players_language() {
        use crate::strings::{Lang, with_lang};
        // The PC's words are in the PC's language, and each reason asks for another remedy.
        for (code, remedy) in [
            ("launch_monitor_unavailable", "is not available"),
            (
                "launch_monitor_not_allowed",
                "allow Keyboard for this device",
            ),
        ] {
            let warning = nightjar_core::http::LaunchWarning {
                code: code.into(),
                message: Some("What the PC says.".into()),
            };
            let english = launch_warning_text(&warning).unwrap();
            assert!(english.contains("the PC’s own choice"), "{english}");
            assert!(english.contains(remedy), "{english}");
            for lang in Lang::all() {
                with_lang(lang, || {
                    let text = launch_warning_text(&warning).unwrap();
                    assert_eq!(text == english, lang == Lang::En, "{lang:?}: {text}");
                });
            }
        }
    }

    #[test]
    fn split_games_controller_hint_uses_the_players_language_even_with_host_text() {
        use crate::strings::{Lang, with_lang};
        let mut warning = nightjar_core::http::LaunchWarning {
            code: "split_game_controllers".into(),
            message: Some("For two controllers, choose Separate players in Nightjar’s Controllers setting and select a different controller in each game.".into()),
        };
        with_lang(Lang::De, || {
            let expected = "Wähle für zwei Controller unter „Controller“ die Option „Getrennte Spieler“. Wähle dann in jedem Spiel einen anderen Controller.";
            assert_eq!(launch_warning_text(&warning).as_deref(), Some(expected));
            warning.message = None;
            assert_eq!(launch_warning_text(&warning).as_deref(), Some(expected));
        });
    }

    #[test]
    fn launch_warnings_prefer_the_pcs_text_and_know_two_codes() {
        use nightjar_core::http::LaunchWarning;
        let warning = |code: &str, message: Option<&str>| LaunchWarning {
            code: code.into(),
            message: message.map(Into::into),
        };
        assert_eq!(
            launch_warning_text(&warning("display_scale", Some("Scale lowered."))).as_deref(),
            Some("Scale lowered.")
        );
        assert!(
            launch_warning_text(&warning("virtual_display_unavailable", None))
                .is_some_and(|t| t.contains("physical display"))
        );
        assert!(
            launch_warning_text(&warning("virtual_display_disabled_by_client", None)).is_some()
        );
        assert_eq!(launch_warning_text(&warning("future_code", None)), None);
    }

    #[test]
    fn late_adaptive_bitrate_completion_after_disable_is_ignored_and_clears_busy() {
        let mut busy = true;
        let mut adaptive = false;
        let mut facts_kbps = 25_000;
        let mut kbps = 25_000;
        let mut rates = Some(rate_change::RateChange::new(25_000, 60_000, false, 0, 0));
        let mut policy = None;

        // Stale Ok completion after user disabled ABR: busy clears, policy stays None, bitrate unchanged.
        let toast = apply_adaptive_bitrate_notice(
            Ok((25_000, 12_000)),
            &mut busy,
            &mut adaptive,
            &mut facts_kbps,
            &mut kbps,
            &mut rates,
            &mut policy,
            VIDEO_FORMAT_H265,
            60,
            (1920, 1080),
            1_000,
        );
        assert!(toast.is_none());
        assert!(!busy);
        assert!(!adaptive);
        assert!(policy.is_none());
        assert_eq!((facts_kbps, kbps), (25_000, 25_000));

        // Stale Err completion after disable: no spurious error toast.
        busy = true;
        let toast = apply_adaptive_bitrate_notice(
            Err("stale failure".into()),
            &mut busy,
            &mut adaptive,
            &mut facts_kbps,
            &mut kbps,
            &mut rates,
            &mut policy,
            VIDEO_FORMAT_H265,
            60,
            (1920, 1080),
            2_000,
        );
        assert!(toast.is_none());
        assert!(!busy);
    }

    #[test]
    fn late_host_abr_completion_after_disable_is_ignored_while_active_start_succeeds() {
        let configured = AbrConfigured {
            success: true,
            enabled: true,
            initial_bitrate: 15_000,
            max_bitrate: 30_000,
            ..Default::default()
        };
        let mut busy = true;
        let mut adaptive = false;
        let mut facts_kbps = 30_000;
        let mut kbps = 30_000;
        let mut host_abr = None;
        // `stop_host_abr()` already took `host_abr_start` when ABR was disabled.
        let mut host_abr_start = None;

        let toast = apply_host_abr_notice(
            Ok(Some(configured.clone())),
            &mut busy,
            &mut adaptive,
            &mut facts_kbps,
            &mut kbps,
            &mut host_abr,
            &mut host_abr_start,
            1_000,
        );
        assert!(toast.is_none());
        assert!(!busy);
        assert!(
            !adaptive,
            "stale HostAbr must not re-enable adaptive_bitrate"
        );
        assert!(host_abr.is_none());
        assert_eq!((facts_kbps, kbps), (30_000, 30_000));

        // Normal (non-cancelled) Foundation start: `host_abr_start` is Some while `adaptive` starts false.
        busy = true;
        host_abr_start = Some(host_abr::AbrStart::default());
        let toast = apply_host_abr_notice(
            Ok(Some(configured)),
            &mut busy,
            &mut adaptive,
            &mut facts_kbps,
            &mut kbps,
            &mut host_abr,
            &mut host_abr_start,
            2_000,
        );
        assert!(toast.is_none());
        assert!(!busy);
        assert!(adaptive);
        assert!(host_abr.is_some());
        assert_eq!((facts_kbps, kbps), (15_000, 15_000));
    }
}
