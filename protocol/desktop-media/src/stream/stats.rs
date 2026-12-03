//! The overlay's statistics: the once-a-second window of measurements and its lines.

use super::*;

/// The overlay's early decode line: frames per second decoded ahead, and the fallbacks of the
/// last interval and in all (`now` and `last` are the early frame and fallback totals).
pub(super) fn early_line(now: (u64, u64), last: (u64, u64), secs: f64) -> String {
    trf("{} early/s, {} whole in the last second, {} fallbacks in all",
        &[&format!("{:.0}", now.0.saturating_sub(last.0) as f64 / secs), &now.1.saturating_sub(last.1), &now.1])
}

/// The overlay's line while the host holds the bitrate down for the network: whole Mbps from 10,
/// one decimal below, as Nightjar Android says it.
pub(super) fn link_notice_line(notice: &LinkNotice) -> String {
    trf("PC lowered the bitrate to {} Mbps: network", &[&link_mbps(notice)])
}

/// The notice's rate in Mbps as the overlay says it.
fn link_mbps(notice: &LinkNotice) -> String {
    let mbps = f64::from(notice.current_kbps) / 1000.0;
    if mbps >= 10.0 { format!("{mbps:.0}") } else { format!("{mbps:.1}") }
}

/// The in-stream notice, once per stream, that the PC lowered the bitrate: what happened, the
/// rate and, on a PC that takes this stream's rate changes (`can_keep`), the stream menu's switch
/// that stops it. Elsewhere no remedy would work, so it only says what happened.
pub(super) fn link_lowered_toast(notice: &LinkNotice, can_keep: bool) -> String {
    if can_keep {
        trf("The PC lowered the bitrate to {} Mbps. To keep your bitrate, open the Control Center and turn on Keep my bitrate.", &[&link_mbps(notice)])
    } else {
        trf("The PC lowered the bitrate to {} Mbps for the network.", &[&link_mbps(notice)])
    }
}

/// The notice for a PC's report that it holds the bitrate down, when it is to be told now. `kept`
/// is the stream menu's Keep my bitrate (`None` on a PC that takes no rate changes, where Never
/// alone keeps it quiet): a takeover the PC refused or never answered no longer counts.
pub(super) fn link_notice_toast(notice: &LinkNotice, told: bool, overlay_visible: bool, keep_chosen: bool, kept: Option<bool>) -> Option<String> {
    tell_link_lowered(notice.state, told, overlay_visible, kept.unwrap_or(keep_chosen)).then(|| link_lowered_toast(notice, kept.is_some()))
}

/// Whether a PC's report that it holds the bitrate down is told to the player now: the first
/// time in the stream, with the overlay (which has its own line) hidden, and not with "Never".
pub(super) fn tell_link_lowered(state: LinkState, told: bool, overlay_visible: bool, keep_bitrate: bool) -> bool {
    state != LinkState::Full && !told && !overlay_visible && !keep_bitrate
}

/// The overlay's host pipeline line: the frames per second each host stage handled over the
/// host's last window (0x553D), "-" for a stage the host can't count.
pub(super) fn pipeline_rates_line(report: &PipelineRatesReport) -> String {
    let fps = |mhz: u32| if mhz == UNKNOWN { "-".to_owned() } else { format!("{:.1}", f64::from(mhz) / 1000.0) };
    trf("{} source, {} captured, {} encoded, {} sent, {} repeated fps", &[
        &fps(report.source_mhz),
        &fps(report.capture_mhz),
        &fps(report.submit_mhz),
        &fps(report.output_mhz),
        &fps(report.repeat_mhz),
    ])
}

/// The line logged when any session ends: what the decoder was given, and the frames lost
/// before the picture (skipped because the decoder had newer ones waiting, over the decoder
/// queue, or replaced by a newer one before they were due).
pub(super) fn video_summary(submitted: u64, skipped: u64, queue_overflows: u64, replaced: u64) -> String {
    format!("nightjar: video: {submitted} frames to the decoder, {skipped} skipped for a newer frame, \
        {queue_overflows} dropped over the decoder queue, {replaced} replaced before they were shown")
}

/// The line logged when an early decode session ends: the three counters of the decoder and
/// the chunks the queue dropped.
pub(super) fn early_summary(early_frames: u64, fallbacks: u64, chunk_us: u64, chunks_dropped: u64) -> String {
    format!("nightjar: early decode: {early_frames} frames decoded ahead, {fallbacks} fell back to the whole frame, \
        {chunks_dropped} chunks dropped, {:.1} ms of decoding done while frames arrived", chunk_us as f64 / 1000.0)
}

/// The beam race in one line (overlay and session end): frames decoded in slices as they arrived,
/// the slice decodes made, and the frames that were not in row order and decoded whole. A host
/// that never sends row order says so instead of showing zeros.
pub(super) fn race_line(frames: u64, slices: u64, unordered: u64) -> String {
    let mut line = format!("{frames} frames in {slices} slices, {unordered} not in row order");
    if frames == 0 && unordered > 0 {
        line.push_str(" (the host is not sending the row order)");
    }
    line
}

/// Whether a stream runs the display check for VRR: every VRR stream (`vrr`: the setting is on and
/// the swap chain tears) that presents with tearing and would pace otherwise without VRR
/// (`fallback`), unless `NIGHTJAR_VRR_CHECK` (`forced`) says off. The VRR setting is on by default,
/// and without the check a fixed refresh display tears.
pub(super) fn checks_display_for_vrr(vrr: bool, pacing: PacingMode, fallback: PacingMode, forced: Option<bool>) -> bool {
    vrr && pacing != PacingMode::Vsync && fallback != pacing && forced != Some(false)
}

/// Whether a tearing VRR stream whose pacing the check would not change (V-Sync off) still reads
/// the display, for its present mode alone: one that keeps MAILBOX for VRR (`keeps_mailbox`, a
/// Wayland compositor, `present::prefers_immediate`) has to tear on a fixed refresh display.
pub(super) fn checks_display_for_present_mode(vrr: bool, pacing: PacingMode, pacing_check: bool, keeps_mailbox: bool, forced: Option<bool>) -> bool {
    vrr && pacing != PacingMode::Vsync && !pacing_check && keeps_mailbox && forced != Some(false)
}

/// Whether the stream reads the scan line around its presents, and the topic of its log lines:
/// for the beam race, for the VRR display check, for `NIGHTJAR_VRR_SYNC=scan`, which waits on
/// the beam, and for the repeats of a VRR stream (`lfc`). None for every other stream.
pub(super) fn display_probe(beam_race: bool, vrr: &present::VrrPacing) -> Option<&'static str> {
    if beam_race {
        Some("beam race")
    } else if vrr.check || vrr.present_check || matches!(vrr.sync, present::VrrSync::Scan | present::VrrSync::Blank) || vrr.lfc {
        Some("display check")
    } else {
        None
    }
}

/// The overlay's pacing, which says why a VRR stream waits for the refresh (or tears without
/// V-Sync) when the display check changed it.
pub(super) fn pacing_label(mode: PacingMode, fell_back: bool) -> &'static str {
    match mode {
        PacingMode::Vsync if fell_back => "V-Sync: this display does not refresh on present",
        PacingMode::Immediate if fell_back => "Immediate: this display does not refresh on present",
        mode => mode.label(),
    }
}

/// The overlay's host lines. "Host processing" is the average of the video frame header's per-frame
/// processing time, the same number Artemis and Moonlight show. It must stay that: users compare it
/// with those clients. The host timing reports' present to last packet sent includes the network
/// send and reads several times higher, so it only ever goes under its own "Host to network" label,
/// and a report never replaces or feeds the "Host processing" value.
pub(super) fn host_lines(w: &Window) -> Vec<(String, String)> {
    let avg = |sum: f64, n: u32| if n > 0 { sum / f64::from(n) } else { 0.0 };
    let mut lines = Vec::new();
    if w.host_latency_n > 0 {
        lines.push((
            "Host processing".into(),
            format!("{:.1} ms", avg(w.host_latency as f64, w.host_latency_n) / 10.0),
        ));
    }
    if w.timing_n > 0 {
        lines.push((
            "Host to network".into(),
            format!(
                "{:.1} ms present to send, {:.1} ms encode",
                avg(w.timing_host_us as f64, w.timing_n) / 1000.0,
                avg(w.timing_encode_us as f64, w.timing_n) / 1000.0
            ),
        ));
    }
    lines
}

/// What the hardware poll makes of the host's answer: a host that does not offer the readings
/// (not advertised, another schema version, 404, 403 or 409) is not asked again this stream.
pub(super) fn hardware_answer(result: &Result<HardwareMetrics, HostApiError>) -> HardwareAnswer {
    use nightjar_core::http::Error;
    match result {
        Ok(m) => HardwareAnswer::Sample { sampled_at_unix_ms: m.sampled_at_unix_ms, interval_ms: m.interval_ms },
        Err(HostApiError::Unavailable { .. } | HostApiError::UnsupportedVersion) => HardwareAnswer::Unavailable,
        Err(HostApiError::Host(Error::NotFound(_) | Error::Status { code: 403 | 404 | 409, .. } | Error::Api { status: 403 | 404 | 409, .. })) => HardwareAnswer::Unavailable,
        Err(_) => HardwareAnswer::Failed,
    }
}

impl Streaming {
    /// The overlay's value for the raced presenter: what it did, and why it did not when it did not.
    pub(super) fn raced_line(&self) -> String {
        let totals = self.racer.totals;
        match self.pacer.mode {
            PacingMode::BeamRace => {
                let mut line = format!("{} raced, {} whole, {} late slices in {} frames", totals.raced, totals.whole, totals.late_slices, totals.late_frames);
                if totals.abandoned > 0 { line.push_str(&format!(", {} never finished", totals.abandoned)); }
                if let Some(skip) = totals.last_skip { line.push_str(&format!("; last whole: {}", skip.label())); }
                line
            }
            _ if self.race_probe.as_ref().is_some_and(|probe| probe.racing().is_some()) => format!("off, pacing is {}", self.pacer.mode.label()),
            _ => "off until the display check passes".into(),
        }
    }

    /// Recomputes the overlay text once a second. Returns whether it changed.
    pub fn update_overlay(&mut self) -> bool {
        let started = *self.window.started.get_or_insert_with(Instant::now);
        let elapsed = started.elapsed();
        if elapsed < Duration::from_secs(1) {
            return false;
        }
        let secs = elapsed.as_secs_f64();
        let stats = self.session.stats();
        // Its own handle: the counters are read on after a toast below borrows the stream.
        let shared = Arc::clone(&self.shared);
        let c = &shared.counters;
        let now = (
            // The frames that arrived for the decoder: the ones it skipped for a newer frame too.
            stats.frames_submitted + stats.frames_skipped,
            c.decoded.load(Ordering::Relaxed),
            c.decode_us_total.load(Ordering::Relaxed),
            c.decode_errors.load(Ordering::Relaxed),
            c.audio_dropped.load(Ordering::Relaxed),
            c.audio_underruns.load(Ordering::Relaxed),
            c.audio_concealed.load(Ordering::Relaxed),
        );
        let last = self.last_counters;
        self.last_counters = now;
        let received = now.0 - last.0;
        let decoded = now.1 - last.1;
        let decode_ms = if decoded > 0 {
            (now.2 - last.2) as f64 / decoded as f64 / 1000.0
        } else {
            0.0
        };
        // Loss counts the network's drops only: frames dropped over a full decode queue are this
        // device's, shown on their own line, and so are the frames a decoder that fell behind skipped.
        let video = (stats.video.frames_completed, stats.video.frame_drops, stats.video.decoder_drops + stats.frames_skipped);
        let (completed, drops) = (video.0 - self.last_video.0, video.1 - self.last_video.1);
        let decoder_drops = video.2 - self.last_video.2;
        self.last_video = video;
        // Only PyroWave's decoder passes over frames for newer ones, when it falls behind.
        let skipped = stats.frames_skipped - self.last_skipped;
        self.last_skipped = stats.frames_skipped;
        if fell_behind(&mut self.behind, skipped, received) {
            eprintln!("nightjar: PyroWave decoding fell behind: {skipped} of {received} frames skipped in the last second, for {BEHIND_SECONDS} seconds in a row");
            self.add_toast(tr("PyroWave decoding can’t keep up on this device, so frames are being skipped. Lower the resolution, frame rate or bitrate, or choose HEVC."));
        }
        let loss = if completed + drops > 0 {
            drops as f64 * 100.0 / (completed + drops) as f64
        } else {
            0.0
        };
        let mut w = std::mem::take(&mut self.window);
        (w.host_latency, w.host_latency_n) = self.host_average.update(
            c.host_latency_total.load(Ordering::Relaxed), c.host_latency_frames.load(Ordering::Relaxed));
        let avg = |sum: f64, n: u32| if n > 0 { sum / f64::from(n) } else { 0.0 };
        let measured = |sum: f64, n: u32| if n > 0 { format!("{:.3}", sum / f64::from(n) / 1000.0) } else { String::new() };
        self.statistics.push_back(format!("{},{:.3},{:.3},{:.3},{loss:.3},{},{decode_ms:.3},{},{},{},{}\n",
            self.started.elapsed().as_millis(), received as f64 / secs, decoded as f64 / secs, f64::from(w.shown) / secs,
            stats.rtt.map_or_else(String::new, |(rtt, _)| format!("{:.3}", rtt.as_secs_f64() * 1000.0)),
            measured(w.render_us as f64, w.shown), measured(w.timing_host_us as f64, w.timing_n),
            measured(w.latency_us as f64, w.latency_n), self.facts.bitrate_kbps));
        if self.statistics.len() > 3600 { self.statistics.pop_front(); }
        let mut lines = Vec::new();
        let f = &self.facts;
        lines.push((
            "Stream".into(),
            format!("{}x{} {} fps, {}", f.width, f.height, f.fps, codec_name(f.format)),
        ));
        lines.push(("Decoder".into(), lock(&self.shared.decoder_name).clone()));
        if self.settings.upscaling != config::Upscaling::Bilinear {
            lines.push(("Upscaling".into(), self.upscaling_line()));
        }
        if self.quality_mode != QualityMode::Off { lines.push(("Quality".into(), self.quality_mode.label().into())); }
        lines.push((
            "Frames".into(),
            format!(
                "{:.0} in, {:.0} decoded, {:.0} shown",
                received as f64 / secs,
                decoded as f64 / secs,
                f64::from(w.shown) / secs
            ),
        ));
        lines.push((
            "Network".into(),
            match stats.rtt {
                Some((rtt, var)) => format!(
                    "{:.1} ms RTT (±{:.1}), {:.1}% frames lost",
                    rtt.as_secs_f64() * 1000.0,
                    var.as_secs_f64() * 1000.0,
                    loss
                ),
                None => format!("{loss:.1}% frames lost"),
            },
        ));
        if w.network_n > 0 && w.network_us / u64::from(w.network_n) >= 50 {
            lines.push((
                "Receive".into(),
                format!("{:.1} ms first packet to frame", avg(w.network_us as f64, w.network_n) / 1000.0),
            ));
        }
        lines.push((
            "Decode".into(),
            format!("{decode_ms:.2} ms{}", if now.3 > last.3 { ", errors" } else { "" }),
        ));
        if decoder_drops > 0 {
            lines.push(("Decoder drops".into(), overlay::decoder_drops_line(decoder_drops)));
        }
        if self.facts.early_without_records {
            lines.push(("Early decode".into(), "off, the host sent no PyroWave records".into()));
        }
        if self.facts.early_decode {
            let early = (c.early_frames.load(Ordering::Relaxed), c.early_fallbacks.load(Ordering::Relaxed));
            let last_early = std::mem::replace(&mut self.last_early, early);
            lines.push(("Early decode".into(), early_line(early, last_early, secs)));
        }
        if let Some(reason) = self.facts.beam_race_off {
            lines.push(("Beam race".into(), reason.into()));
        }
        if let (true, Some(probe)) = (self.facts.beam_race, &self.race_probe) {
            lines.push(("Beam race".into(), probe.line()));
        }
        if self.facts.beam_race {
            lines.push(("Race slices".into(), race_line(c.race_frames.load(Ordering::Relaxed), c.race_slices.load(Ordering::Relaxed),
                c.race_unordered.load(Ordering::Relaxed))));
        }
        if self.facts.beam_race {
            lines.push(("Raced presenter".into(), self.raced_line()));
        }
        lines.push((
            "Render".into(),
            format!("{:.2} ms", avg(w.render_us as f64, w.shown) / 1000.0),
        ));
        // The present call apart: the wait for the GPU, the display and the compositor is not Nightjar's drawing.
        lines.push((
            "Present wait".into(),
            format!("{:.2} ms (GPU, display, compositor)", avg(w.present_us as f64, w.shown) / 1000.0),
        ));
        let mut pacing = pacing_label(self.pacer.mode, self.vrr.fell_back).to_owned();
        if self.pacer.host_grid() {
            pacing.push_str(", PC frame times");
        }
        if self.vrr.sync != present::VrrSync::Off && self.pacer.mode != PacingMode::Vsync {
            match self.vrr.sync {
                present::VrrSync::Scan => pacing.push_str(", tear-free"),
                present::VrrSync::Present1 if self.vrr.distrusted => pacing.push_str(", tear-free with V-Sync"),
                sync => pacing.push_str(&format!(", VRR sync {}", sync.label())),
            }
            if self.scan_waits.0 > 0 {
                pacing.push_str(&format!(" ({} waits, {:.2} ms each)", self.scan_waits.0, self.scan_waits.1 as f64 / f64::from(self.scan_waits.0) / 1e6));
            }
        }
        if let Some(keeper) = self.keeper.as_ref().filter(|keeper| keeper.repeats > 0 || self.scan_waits.0 > 0) {
            pacing.push_str(&format!(", {} repeats, {} waited for a scan", keeper.repeats, self.scan_waits.0));
        }
        if (self.pacer.mode == PacingMode::HostTimes || self.pacer.host_grid())
            && let Some(delay) = self.pacer.clock.delay_us() {
                pacing.push_str(&format!(
                    ", hold {:.1} ms, {} late",
                    avg(w.hold_us as f64, w.shown) / 1000.0,
                    w.late
                ));
                let _ = delay;
            }
        if w.dropped_pacing > 0 {
            pacing.push_str(&format!(", {} replaced", w.dropped_pacing));
        }
        lines.push(("Pacing".into(), pacing));
        if self.facts.phase_lock && self.pacer.mode == PacingMode::Vsync {
            // The phase lock, named as Android's overlay names it.
            lines.push(("Timed to your screen".into(), self.phase.lead_us.map_or_else(|| "Waiting for display timing".into(),
                |lead| format!("ready {:.2} ms before its refresh", f64::from(lead) / 1000.0))));
        }
        // With the setting on: what the PC's model learnt and the shift, or that the PC refused it.
        let frame_warp_line = match &self.frame_warp {
            Some(presenter) => Some(frame_warp::status_line(Some(&presenter.status()))),
            None => self.facts.frame_warp_refused.line(),
        };
        if let Some(line) = &frame_warp_line {
            lines.push(("Frame Warp".into(), line.clone()));
        }
        lines.extend(host_lines(&w));
        if w.latency_n > 0 {
            lines.push((
                "Latency".into(),
                format!(
                    "{:.1} ms PC frame to display (end to end)",
                    avg(w.latency_us as f64, w.latency_n) / 1000.0
                ),
            ));
        }
        let channels = c.audio_channels.load(Ordering::Relaxed);
        let mut audio = match channels {
            0 => "no output device".to_owned(),
            2 => "stereo".to_owned(),
            6 => "5.1".to_owned(),
            8 => "7.1".to_owned(),
            n => format!("{n} channels"),
        };
        if channels > 0 {
            audio.push_str(&format!(
                ", {:.0} ms buffered",
                c.audio_queued_us.load(Ordering::Relaxed) as f64 / 1000.0
            ));
        }
        if now.4 > last.4 {
            audio.push_str(&format!(", {} packets dropped to stay in sync", now.4 - last.4));
        }
        if now.5 > last.5 {
            audio.push_str(&format!(", {} underruns", now.5 - last.5));
        }
        if now.6 > last.6 {
            audio.push_str(&format!(", {} packets concealed", now.6 - last.6));
        }
        lines.push(("Audio".into(), audio));
        lines.push(("Bitrate".into(), format!("{:.1} Mbps{}", f64::from(self.facts.bitrate_kbps) / 1000.0,
            if self.adaptive_bitrate || self.client_hint_active() { ", automatic" } else { "" })));
        if let Some(report) = &self.pipeline_rates {
            lines.push(("Host pipeline".into(), pipeline_rates_line(report)));
        }
        if let Some(notice) = &self.link_notice {
            lines.push(("Notice".into(), link_notice_line(notice)));
        }
        let video_bytes = c.video_bytes.load(Ordering::Relaxed);
        let wire_bytes = self.session.wire_bytes();
        let measures = overlay::Measures {
            rendered_fps: (w.shown > 0 || received > 0).then(|| (f64::from(w.shown) / secs) as f32),
            received_fps: (received > 0).then(|| (received as f64 / secs) as f32),
            refresh_hz: self.plan.display.reported_refresh_hz(),
            video_mbps: (received > 0).then(|| overlay::video_mbps(video_bytes.saturating_sub(self.last_video_bytes), secs)).flatten(),
            wire_mbps: (wire_bytes > self.last_wire_bytes)
                .then(|| overlay::video_mbps(wire_bytes - self.last_wire_bytes, secs))
                .flatten(),
            loss_percent: (completed + drops > 0).then_some(loss as f32),
            network_ms: stats.rtt.map(|(rtt, _)| (rtt.as_secs_f64() * 1000.0) as f32),
            variance_ms: stats.rtt.map(|(_, var)| (var.as_secs_f64() * 1000.0) as f32),
            host_ms: (w.host_latency_n > 0).then(|| (avg(w.host_latency as f64, w.host_latency_n) / 10.0) as f32),
            host_to_network_ms: (w.timing_n > 0).then(|| (avg(w.timing_host_us as f64, w.timing_n) / 1000.0) as f32),
            decode_ms: (decoded > 0).then_some(decode_ms as f32),
            render_ms: (w.shown > 0).then(|| (avg(w.render_us as f64, w.shown) / 1000.0) as f32),
            decoder_drops: (decoder_drops > 0).then_some(decoder_drops),
        };
        self.last_video_bytes = video_bytes;
        self.last_wire_bytes = wire_bytes;
        lines.extend(overlay::wire(&measures));
        let mut statistics = overlay::statistics(&lines[0].1, &measures);
        statistics.extend(frame_warp_line.map(|line| ("Frame Warp".to_owned(), line)));
        let now_ms = self.started.elapsed().as_millis() as u64;
        let wanted = self.overlay_visible && !self.overlay_mode.one_line() && self.facts.role != AppRole::InputOnly;
        if let Some(generation) = self.hardware_poll.due(now_ms, wanted) {
            self.request_hardware(generation);
        }
        if !self.hardware_poll.fresh(now_ms) {
            self.hardware = None;
        }
        if let Some(metrics) = &self.hardware {
            statistics.extend(overlay::hardware(metrics, false));
            lines.extend(overlay::hardware(metrics, true));
        }
        self.overlay = Overlay {
            lines,
            statistics,
            compact: overlay::compact(&measures),
            micro: overlay::micro(&measures),
            notice: self.link_notice.as_ref().map(link_notice_line),
        };
        let timing = std::mem::take(&mut *lock(&self.shared.decode_window));
        let now_us = session::now_us();
        // The window since the last tick, or since the last requested mode, which reset it.
        let decode_timing = quality::decode_timing(self.decode_generation, self.decode_window_us, now_us, self.facts.fps.max(0) as u32, &timing);
        self.decode_window_us = now_us;
        let mut tick = Stats {
            now_ms: self.started.elapsed().as_millis() as u64,
            recent_video: decoded > 0 && self.last_arrival.is_some_and(|(_, at)| now_us.saturating_sub(at) < 500_000),
            poor_connection: stats.connection_status == Some(nightjar_core::control::ConnectionStatus::Poor),
            fps: self.facts.fps.max(0) as u32,
            loss_percent: (completed + drops > 0).then_some(loss as f32),
            decode_ms: (decoded > 0).then_some(decode_ms as f32),
            jitter_ms: (self.jitter_ms >= 0.0).then_some(self.jitter_ms as f32),
            queue_ms: (timing.samples > 0).then(|| (timing.queue_us as f64 / f64::from(timing.samples) / 1000.0) as f32),
            received_fps: Some((received as f64 / secs) as f32),
            released_fps: Some((decoded as f64 / secs) as f32),
            shown_fps: Some((f64::from(w.shown) / secs) as f32),
            ..Default::default()
        };
        self.doctor.timings(&mut tick, now_us);
        let client = self.host_abr.is_some().then(|| lock(&self.shared.host_client).clone()).flatten();
        if let (Some(abr), Some(client)) = (&mut self.host_abr, client) {
            abr.add(completed, drops, decoded);
            let rtt_ms = stats.rtt.map(|(rtt, _)| rtt.as_secs_f64() * 1000.0);
            if let Some(feedback) = abr.due(tick.now_ms, rtt_ms) {
                let shared = self.shared.clone();
                if let Err(error) = std::thread::Builder::new().name("host-abr".into()).spawn(move || {
                    let action = client.abr_feedback(&feedback)
                        .map_err(|e| eprintln!("nightjar: the PC's automatic bitrate report failed: {e}")).ok();
                    shared.notify(Notice::HostAbrAction(action));
                }) {
                    eprintln!("nightjar: could not spawn automatic bitrate feedback thread: {error}");
                    self.shared.notify(Notice::HostAbrAction(None));
                }
            }
        }
        // As on Android: no samples for input-only, or while a manual bitrate change or trial runs.
        if self.facts.role != AppRole::InputOnly && !(self.bitrate_busy && !self.adaptive_bitrate) {
            self.doctor.add(&tick);
            // Said while it streams, once: a packed picture copied through memory that this
            // device decodes slower than a frame leaves the stream ever further behind (#80).
            let from_memory = *lock(&self.shared.packed_from_memory);
            if from_memory.is_some() && !self.packed_hint_shown {
                let report = self.doctor.report(tick.now_ms);
                if let Some(hint) = doctor::packed_hint(&report, from_memory) {
                    eprintln!("nightjar: {hint}");
                    self.packed_hint_shown = true;
                    self.show_toast(hint);
                }
            }
        }
        let host_link_room = self.quality_policy.is_some() && self.host_link_has_room();
        let quality_target = if let Some(policy) = &mut self.quality_policy {
            if self.menu_visible || !self.focused || self.pending_mode.is_some() { policy.suspend(); None }
            else {
                let has_room = self.bitrate_busy || self.bitrate_policy.as_ref().is_some_and(|p| p.has_room())
                    || self.rate_change.as_ref().is_some_and(|rates| rates.hint_has_room())
                    || host_link_room;
                policy.sample(&tick, has_room, decode_timing.as_ref())
            }
        } else { None };
        if let Some(target) = quality_target {
            let applied = if self.request_mode(target) {
                self.quality_policy.as_mut().expect("active quality policy").applied(target, tick.now_ms)
                    .map_err(|error| eprintln!("nightjar: automatic quality: {target:?} not applied: {error}")).is_ok()
            } else { false };
            if !applied { self.quality_policy = None; self.quality_mode = QualityMode::Off; }
        }
        if !self.bitrate_busy
            && let Some(policy) = &mut self.bitrate_policy {
                if self.menu_visible || !self.focused {
                    policy.suspend();
                } else {
                    let target = if self.facts.format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
                        // PyroWave also loses frames that are recovered without their records.
                        let record_loss = (timing.record_samples > 0)
                            .then(|| (timing.record_loss_milli as f64 / f64::from(timing.record_samples) / 1000.0) as f32);
                        let loss_percent = match (tick.loss_percent, record_loss) {
                            (Some(a), Some(b)) => Some(a.max(b)),
                            (a, b) => a.or(b),
                        };
                        policy.sample(&Stats { loss_percent, ..tick })
                    } else { policy.sample(&tick) };
                    if let Some(target) = target {
                        self.bitrate_kbps = target;
                        self.set_bitrate();
                    }
                }
            }
        if let Some(request) = self.rate_change.as_mut().and_then(|rates| rates.query_again(self.started.elapsed().as_millis() as u64)) {
            self.send_rate_query(request);
        }
        if let Some(toast) = self.rate_change.as_mut().and_then(|rates| rates.expire(self.started.elapsed().as_millis() as u64)) {
            self.show_toast(toast);
        }        // "Never: keep my bitrate": once, as soon as video arrives, whatever has focus.
        {
            let now = self.started.elapsed().as_millis() as u64;
            if let Some(request) = self.rate_change.as_mut().and_then(|rates| rates.takeover_on_tick(tick.recent_video, now)) {
                self.send_rate_change(request);
            }
        }
        if !self.menu_visible && self.focused
            && let Some(rates) = &mut self.rate_change {
                // PyroWave also loses records within frames, as for the PC's adaptive bitrate.
                let record_loss = (self.facts.format & VIDEO_FORMAT_MASK_PYROWAVE != 0 && timing.record_samples > 0)
                    .then(|| (timing.record_loss_milli as f64 / f64::from(timing.record_samples) / 1000.0) as f32);
                let loss_percent = match (tick.loss_percent, record_loss) { (Some(a), Some(b)) => Some(a.max(b)), (a, b) => a.or(b) };
                let request = rates.tick(&Stats {
                    now_ms: tick.now_ms,
                    recent_video: tick.recent_video,
                    poor_connection: tick.poor_connection,
                    loss_percent,
                    queue_ms: tick.queue_ms,
                    thermal_level: tick.thermal_level,
                    ..Default::default()
                });
                if let Some(request) = request { self.send_rate_change(request); }
            }
        self.window.started = Some(Instant::now());
        true
    }
}

/// Seconds in a row in which PyroWave's decoder must pass over at least one in ten of the frames
/// that arrived (and three or more) before the stream says it can't keep up. A skip now and then
/// is the decoder catching up after a slow frame; this is a decoder that stays behind, which the
/// overlay otherwise shows only as dropped frames.
pub(super) const BEHIND_SECONDS: u32 = 5;

/// The seconds in a row PyroWave's decoder has been behind, and whether the stream said so.
#[derive(Default)]
pub(super) struct Behind {
    seconds: u32,
    said: bool,
}

/// Counts one second's skipped and arrived frames; true once a stream, when the decoder has been
/// behind for [`BEHIND_SECONDS`] in a row.
pub(super) fn fell_behind(behind: &mut Behind, skipped: u64, received: u64) -> bool {
    behind.seconds = if skipped >= 3 && skipped * 10 >= received { behind.seconds + 1 } else { 0 };
    if behind.seconds >= BEHIND_SECONDS && !behind.said {
        behind.said = true;
        return true;
    }
    false
}

#[cfg(test)]
mod link_lowered_tests {
    use super::*;

    #[test]
    fn the_lowered_bitrate_is_told_once_without_the_overlay_and_never_with_never() {
        // (state, told, overlay, keep)
        assert!(tell_link_lowered(LinkState::Limited, false, false, false));
        assert!(tell_link_lowered(LinkState::Floor, false, false, false));
        assert!(!tell_link_lowered(LinkState::Full, false, false, false), "at the full rate there is nothing to tell");
        assert!(!tell_link_lowered(LinkState::Limited, true, false, false), "once per stream");
        assert!(!tell_link_lowered(LinkState::Limited, false, true, false), "the overlay has its own line");
        assert!(!tell_link_lowered(LinkState::Limited, false, false, true), "not with Never");
    }

    #[test]
    fn the_link_notice_event_shows_the_notice_as_the_switch_and_never_say() {
        let notice = LinkNotice { state: LinkState::Limited, reason: rubylight_protocol::control::LinkReason::Network, ceiling_kbps: 50_000, current_kbps: 18_400 };
        // (told, overlay, Never chosen, the switch)
        assert!(link_notice_toast(&notice, false, false, false, Some(false)).is_some_and(|t| t.contains("Keep my bitrate")));
        assert!(link_notice_toast(&notice, false, false, true, Some(true)).is_none(), "the PC keeps it");
        assert!(link_notice_toast(&notice, false, false, true, Some(false)).is_some(), "a refused takeover: Never alone does not keep it quiet");
        assert!(link_notice_toast(&notice, false, false, true, None).is_none(), "no rate changes: Never keeps it quiet");
        assert!(link_notice_toast(&notice, false, false, false, None).is_some_and(|t| !t.contains("Keep")));
        assert!(link_notice_toast(&notice, false, true, false, Some(false)).is_none(), "the overlay shows it");
        assert!(link_notice_toast(&notice, true, false, false, Some(false)).is_none(), "once");
    }

    #[test]
    fn the_notice_says_what_happened_the_rate_and_the_switch_only_where_it_works() {
        let notice = LinkNotice { state: LinkState::Limited, reason: rubylight_protocol::control::LinkReason::Network, ceiling_kbps: 50_000, current_kbps: 18_400 };
        let text = link_lowered_toast(&notice, true);
        assert!(text.contains("18 Mbps") && text.contains("Control Center") && text.contains("Keep my bitrate"), "{text}");
        // A PC that takes no rate changes: no remedy that would not work.
        let text = link_lowered_toast(&notice, false);
        assert!(text.contains("18 Mbps") && !text.contains("Keep") && !text.contains("Settings"), "{text}");
    }
}

#[cfg(test)]
mod behind_tests {
    use super::*;

    #[test]
    fn a_decoder_that_stays_behind_is_named_once_and_a_catch_up_now_and_then_never() {
        let mut behind = Behind::default();
        // 12 of 120 frames skipped each second: said on the fifth second, then never again.
        let said: Vec<bool> = (0..12).map(|_| fell_behind(&mut behind, 12, 120)).collect();
        assert_eq!(said.iter().filter(|s| **s).count(), 1);
        assert!(said[BEHIND_SECONDS as usize - 1]);
        // Skips under one in ten, or fewer than three, or a good second between, never add up.
        let mut catching_up = Behind::default();
        for second in 0..60 {
            let (skipped, received) = match second % 3 { 0 => (11, 120), 1 => (2, 10), _ => (12, 120) };
            assert!(!fell_behind(&mut catching_up, skipped, received), "second {second}");
        }
        let mut gap = Behind::default();
        for second in 0..20 {
            let skipped = if second % BEHIND_SECONDS == BEHIND_SECONDS - 1 { 0 } else { 30 };
            assert!(!fell_behind(&mut gap, skipped, 120), "second {second}");
        }
    }
}

#[cfg(test)]
mod host_line_tests {
    use super::*;

    #[test]
    fn host_processing_averages_received_frames_over_two_windows_like_artemis() {
        let mut average = HostAverage::default();
        // First second: 60 frames of 0.5 ms (5 units). Nothing earlier to add.
        assert_eq!(average.update(300, 60), (300, 60));
        // Second second: 60 frames of 1.0 ms. The overlay sums both seconds.
        assert_eq!(average.update(900, 120), (900, 120));
        // Third second: only the last two seconds count, the first has dropped out.
        assert_eq!(average.update(1200, 180), (900, 120));
        // A window without frames carrying a header value leaves the previous one standing.
        assert_eq!(average.update(1200, 180), (300, 60));
        assert_eq!(average.update(1200, 180), (0, 0));
        let w = Window { host_latency: 900, host_latency_n: 120, ..Default::default() };
        assert_eq!(host_lines(&w), vec![("Host processing".to_owned(), "0.8 ms".to_owned())]);
    }

    #[test]
    fn host_processing_is_the_header_average_and_a_host_report_never_changes_it() {
        // Header values are in 100 us units: 3 frames of 5, 5 and 5 are 0.5 ms.
        let header = Window { host_latency: 15, host_latency_n: 3, ..Default::default() };
        let lines = host_lines(&header);
        assert_eq!(lines, vec![("Host processing".to_owned(), "0.5 ms".to_owned())]);
        // Reports say 5.0 ms present to send: a separate line, the processing line is unchanged.
        let both = Window { timing_host_us: 15_000, timing_encode_us: 1_200, timing_n: 3, ..header };
        let lines = host_lines(&both);
        assert_eq!(lines[0], ("Host processing".to_owned(), "0.5 ms".to_owned()));
        assert_eq!(lines[1].0, "Host to network");
        assert_eq!(lines[1].1, "5.0 ms present to send, 0.4 ms encode");
        // Reports alone never produce a "Host processing" line.
        let reports = Window { timing_host_us: 15_000, timing_encode_us: 1_200, timing_n: 3, ..Default::default() };
        assert!(host_lines(&reports).iter().all(|(label, _)| label != "Host processing"));
    }
}

#[cfg(test)]
mod early_tests {
    use super::*;

    #[test]
    fn the_overlay_line_and_the_session_summary_carry_the_counters() {
        assert_eq!(early_line((130, 3), (70, 2), 2.0), "30 early/s, 1 whole in the last second, 3 fallbacks in all");
        let summary = early_summary(1200, 4, 8_500, 7);
        for part in ["1200 frames decoded ahead", "4 fell back", "7 chunks dropped", "8.5 ms"] {
            assert!(summary.contains(part), "{summary}");
        }
        let video = video_summary(3600, 40, 12, 5);
        for part in ["3600 frames to the decoder", "40 skipped for a newer frame", "12 dropped over the decoder queue", "5 replaced"] {
            assert!(video.contains(part), "{video}");
        }
    }
}
