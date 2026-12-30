//! The overlay's statistics: the once-a-second window of measurements and its lines.

use super::macos_vt::VtAcceleration;
use super::overlay::Wording;
use super::packed444::tone::Hdr10Plus;
use super::pipeline::DecoderDescription;
use super::*;
use nightjar_desktop_config::performance::Readings;
use nightjar_policy::color_lut::StreamTransfer;
use nightjar_policy::video_codec::picture::{self, Picture};

fn picture_details(picture: Picture<'_>) -> (&'static str, u8) {
    // Packed full chroma travels as 4:2:0, but the picture shown is 4:4:4.
    let chroma = if picture.packed {
        en("4:4:4 (packed)")
    } else if picture.format & nightjar_core::sdp::VIDEO_FORMAT_MASK_YUV444 != 0 {
        "4:4:4"
    } else {
        "4:2:0"
    };
    let bit_depth = if picture.format & nightjar_core::sdp::VIDEO_FORMAT_MASK_10BIT != 0 {
        10
    } else {
        8
    };
    (chroma, bit_depth)
}

/// Keep device-specific decoder errors verbatim. The other reasons are
/// the report phrases returned by sharp_color::without_444.
fn shown_444_reason(part: &str) -> &str {
    const REASONS: &[&str] = &[
        en("this device decodes no native 4:4:4"),
        crate::full_chroma::NO_GPU_RENDERER,
        en("the PC offers no native 4:4:4"),
        en("the PC and this device share no native 4:4:4 for this codec"),
        en("HDR goes before native 4:4:4"),
        en("packed 4:4:4 failed earlier in this session"),
        en("the PC refused packed 4:4:4 before"),
        en("the PC offers no packed mode"),
        en("no packed mode passed this device's check"),
        en("the PC and this device share no packed mode"),
        en("the PC and this device share no 10-bit packed mode"),
        en("the PC's packed modes aren't known, and HDR needs a 10-bit one"),
        en("PyroWave is chosen, so no other 4:4:4 is asked for"),
    ];
    if REASONS.contains(&part) {
        tr(part)
    } else {
        part
    }
}

fn shown_picture(picture: Picture<'_>) -> String {
    let (chroma, bit_depth) = picture_details(picture);
    let mut shown = String::with_capacity(if picture.without_444.is_some() {
        256
    } else {
        80
    });
    shown.push_str(tr(chroma));
    shown.push(' ');
    crate::strings::fill_into(&mut shown, tr("{}-bit"), &[&bit_depth]);
    shown.push_str(", ");
    shown.push_str(picture.hdr.unwrap_or("SDR"));
    if chroma == "4:2:0" {
        if picture.offered_444 {
            shown.push_str(" (");
            shown.push_str(tr("the PC chose 4:2:0"));
            shown.push(')');
        } else if let Some(reason) = picture.without_444 {
            shown.push_str(tr(" (4:4:4 unavailable)"));
            for part in reason.split("; ").filter(|part| !part.is_empty()) {
                shown.push_str(" · ");
                shown.push_str(shown_444_reason(part));
            }
        }
    }
    shown
}

/// The HDR format of the pictures shown, for Debug's "Picture" line; None for SDR. `packed`: a
/// packed 4:4:4 stream's own words. `static_only`: the "HDR format" setting is "HDR10 only".
/// `peak`: the last picture's HDR10+ peak, which not every way to the screen reads. So without
/// one it is HDR10, and not a claim that the stream has no HDR10+.
fn hdr_words(
    say: Wording,
    transfer: StreamTransfer,
    packed: Option<&str>,
    static_only: bool,
    peak: Option<f32>,
) -> Option<String> {
    match transfer {
        StreamTransfer::Sdr => None,
        StreamTransfer::DolbyVision => Some("Dolby Vision".to_owned()),
        StreamTransfer::Hlg => Some("HLG".to_owned()),
        StreamTransfer::Pq => match (packed, peak) {
            (Some(packed), _) => Some(packed.to_owned()),
            (None, Some(_)) => Hdr10Plus::Asked.line(say, peak),
            (None, None) if static_only => Hdr10Plus::TurnedOff.line(say, None),
            (None, None) => Some("HDR10".to_owned()),
        },
    }
}

/// The overlay's early decode line: frames per second decoded ahead, and the fallbacks of the
/// last interval and in all (`now` and `last` are the early frame and fallback totals).
pub(super) fn early_line(say: Wording, now: (u64, u64), last: (u64, u64), secs: f64) -> String {
    say.fill(
        en("{} early/s, {} whole in the last second, {} fallbacks in all"),
        &[
            &format_args!("{:.0}", now.0.saturating_sub(last.0) as f64 / secs),
            &now.1.saturating_sub(last.1),
            &now.1,
        ],
    )
}

/// The overlay's line while the host holds the bitrate down for the network: whole Mbps from 10,
/// one decimal below, as Nightjar Android says it.
pub(super) fn link_notice_line(notice: &LinkNotice) -> String {
    trf(
        "PC lowered the bitrate to {} Mbps: network",
        &[&link_mbps(notice)],
    )
}

/// The notice's rate in Mbps as the overlay says it.
fn link_mbps(notice: &LinkNotice) -> String {
    let mbps = f64::from(notice.current_kbps) / 1000.0;
    if mbps >= 10.0 {
        format!("{mbps:.0}")
    } else {
        format!("{mbps:.1}")
    }
}

/// The in-stream notice, once per stream, that the PC lowered the bitrate: what happened, the
/// rate and, on a PC that takes this stream's rate changes (`can_keep`), the stream menu's switch
/// that stops it. Elsewhere no remedy would work, so it only says what happened.
pub(super) fn link_lowered_toast(notice: &LinkNotice, can_keep: bool) -> String {
    if can_keep {
        trf(
            "The PC lowered the bitrate to {} Mbps. To keep your bitrate, open the Control Center and turn on Keep my bitrate.",
            &[&link_mbps(notice)],
        )
    } else {
        trf(
            "The PC lowered the bitrate to {} Mbps for the network.",
            &[&link_mbps(notice)],
        )
    }
}

/// The notice for a PC's report that it holds the bitrate down, when it is to be told now. `kept`
/// is the stream menu's Keep my bitrate (`None` on a PC that takes no rate changes, where Never
/// alone keeps it quiet): a takeover the PC refused or never answered no longer counts.
/// Suppressed when `hide_warnings` (`Settings::hide_connection_warnings`) is enabled.
pub(super) fn link_notice_toast(
    notice: &LinkNotice,
    told: bool,
    overlay_visible: bool,
    keep_chosen: bool,
    kept: Option<bool>,
    hide_warnings: bool,
) -> Option<String> {
    (!hide_warnings
        && tell_link_lowered(
            notice.state,
            told,
            overlay_visible,
            kept.unwrap_or(keep_chosen),
        ))
    .then(|| link_lowered_toast(notice, kept.is_some()))
}

/// Whether a PC's report that it holds the bitrate down is told to the player now: the first
/// time in the stream, with the overlay (which has its own line) hidden, and not with "Never".
pub(super) fn tell_link_lowered(
    state: LinkState,
    told: bool,
    overlay_visible: bool,
    keep_bitrate: bool,
) -> bool {
    state != LinkState::Full && !told && !overlay_visible && !keep_bitrate
}

/// The overlay's host pipeline line: the frames per second each host stage handled over the
/// host's last window (0x553D), "-" for a stage the host can't count.
pub(super) fn pipeline_rates_line(say: Wording, report: &PipelineRatesReport) -> String {
    struct Rate(u32);
    impl std::fmt::Display for Rate {
        fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            if self.0 == UNKNOWN {
                out.write_str("-")
            } else {
                write!(out, "{:.1}", f64::from(self.0) / 1000.0)
            }
        }
    }
    say.fill(
        en("{} source, {} captured, {} encoded, {} sent, {} repeated fps"),
        &[
            &Rate(report.source_mhz),
            &Rate(report.capture_mhz),
            &Rate(report.submit_mhz),
            &Rate(report.output_mhz),
            &Rate(report.repeat_mhz),
        ],
    )
}

/// How long the PC's graphics card still drew a picture after the stream took it: a wait inside
/// the encode time that is long while the card is full. `None` where the host does not
/// time it.
pub(super) fn drawing_wait_line(say: Wording, report: &PipelineRatesReport) -> Option<String> {
    let ms = |us: u32| (us != UNKNOWN).then(|| f64::from(us) / 1000.0);
    let (half, most) = (ms(report.drawing_p50_us)?, ms(report.drawing_p95_us)?);
    Some(say.fill(
        en("50% under {} ms, 95% under {} ms"),
        &[&format_args!("{half:.1}"), &format_args!("{most:.1}")],
    ))
}

/// The line logged when any session ends: what the decoder was given, and the frames lost
/// before the picture (skipped because the decoder had newer ones waiting, over the decoder
/// queue, or replaced by a newer one before they were due).
pub(super) fn video_summary(
    submitted: u64,
    skipped: u64,
    queue_overflows: u64,
    replaced: u64,
) -> String {
    format!(
        "nightjar: video: {submitted} frames to the decoder, {skipped} skipped for a newer frame, \
        {queue_overflows} dropped over the decoder queue, {replaced} replaced before they were shown"
    )
}

/// The line logged when an early decode session ends: the three counters of the decoder and
/// the chunks the queue dropped.
pub(super) fn early_summary(
    early_frames: u64,
    fallbacks: u64,
    chunk_us: u64,
    chunks_dropped: u64,
) -> String {
    format!(
        "nightjar: early decode: {early_frames} frames decoded ahead, {fallbacks} fell back to the whole frame, \
        {chunks_dropped} chunks dropped, {:.1} ms of decoding done while frames arrived",
        chunk_us as f64 / 1000.0
    )
}

/// Whether a stream runs the display check for VRR: every VRR stream (`vrr`: the setting is on and
/// the swap chain tears) that presents with tearing and would pace otherwise without VRR
/// (`fallback`), unless `NIGHTJAR_VRR_CHECK` (`forced`) says off. The VRR setting is on by default,
/// and without the check a fixed refresh display tears.
pub(super) fn checks_display_for_vrr(
    vrr: bool,
    pacing: PacingMode,
    fallback: PacingMode,
    forced: Option<bool>,
) -> bool {
    vrr && pacing != PacingMode::Vsync && fallback != pacing && forced != Some(false)
}

/// Whether a tearing VRR stream whose pacing the check would not change (V-Sync off) still reads
/// the display, for its present mode alone: one that keeps MAILBOX for VRR (`keeps_mailbox`, a
/// Wayland compositor, `present::prefers_immediate`) has to tear on a fixed refresh display.
pub(super) fn checks_display_for_present_mode(
    vrr: bool,
    pacing: PacingMode,
    pacing_check: bool,
    keeps_mailbox: bool,
    forced: Option<bool>,
) -> bool {
    vrr && pacing != PacingMode::Vsync && !pacing_check && keeps_mailbox && forced != Some(false)
}

/// Whether the stream reads the scan line around its presents, and the topic of its log lines:
/// for the VRR display check, for `NIGHTJAR_VRR_SYNC=scan`, which waits on the beam, and for the
/// repeats of a VRR stream (`lfc`). None for every other stream.
pub(super) fn display_probe(vrr: &present::VrrPacing) -> Option<&'static str> {
    if vrr.check
        || vrr.present_check
        || matches!(vrr.sync, present::VrrSync::Scan | present::VrrSync::Blank)
        || vrr.lfc
    {
        Some("display check")
    } else {
        None
    }
}

/// The overlay's pacing, which says why a VRR stream waits for the refresh (or tears without
/// V-Sync) when the display check changed it.
pub(super) fn pacing_label(mode: PacingMode, fell_back: bool) -> &'static str {
    match mode {
        PacingMode::Vsync if fell_back => en("V-Sync: this display does not refresh on present"),
        PacingMode::Immediate if fell_back => {
            en("Immediate: this display does not refresh on present")
        }
        PacingMode::HostTimes => en("VRR, PC frame times"),
        PacingMode::Immediate => en("Immediate"),
        PacingMode::Vsync => en("V-Sync"),
    }
}

/// The overlay's host lines. "Host processing" is the average of the video frame header's per-frame
/// processing time, the same number Artemis and Moonlight show. It must stay that: users compare it
/// with those clients. The host timing reports' present to last packet sent includes the network
/// send and reads several times higher, so it only ever goes under its own "Host to network" label,
/// and a report never replaces or feeds the "Host processing" value.
fn host_lines(lines: &mut Readings, w: &Window) {
    if w.host_latency_n > 0 {
        let ms = w.host_latency as f64 / f64::from(w.host_latency_n) / 10.0;
        lines.plain(en("Host processing"), format!("{ms:.1} ms"));
    }
    if w.timing_n > 0 {
        let ms = |us: u64| us as f64 / f64::from(w.timing_n) / 1000.0;
        lines.host_to_network(ms(w.timing_host_us), ms(w.timing_encode_us));
    }
}

/// Formats the Debug overlay & Copy stats Audio line with codec, live bitrate, channels,
/// sample rate, bit depth, buffer depth, and drop/underrun/concealment counters.
#[allow(clippy::too_many_arguments)]
pub(crate) fn format_audio_line(
    say: Wording,
    codec: u8,
    bitrate_kbps: Option<u32>,
    channels: u64,
    sample_rate_hz: u32,
    bit_depth: u8,
    queued_us: u64,
    dropped: u64,
    underruns: u64,
    concealed: u64,
) -> String {
    use std::fmt::Write;
    let mut audio = String::with_capacity(96);
    if codec != 0 {
        audio.push_str(nightjar_core::audio::passthrough::codec_name(codec));
        audio.push_str(" · ");
    }
    if let Some(kbps) = bitrate_kbps.filter(|&k| k > 0) {
        let _ = write!(audio, "{} Mbps · ", f64::from(kbps) / 1000.0);
    }
    match channels {
        0 => audio.push_str(say.word(en("no output device"))),
        2 => audio.push_str(say.word(en("stereo"))),
        6 => audio.push_str("5.1"),
        8 => audio.push_str("7.1"),
        n => {
            let _ = write!(audio, "{n} ch");
        }
    }
    if sample_rate_hz > 0 {
        if sample_rate_hz.is_multiple_of(1000) {
            let _ = write!(audio, " · {} kHz", sample_rate_hz / 1000);
        } else {
            let _ = write!(audio, " · {:.1} kHz", f64::from(sample_rate_hz) / 1000.0);
        }
    }
    if bit_depth > 0 {
        audio.push_str(" · ");
        if bit_depth == 32 && codec == rubylight_protocol::audio_ext::CODEC_OPUS {
            audio.push_str(say.word(en("32-bit float")));
        } else {
            crate::strings::fill_into(&mut audio, say.word(en("{}-bit")), &[&bit_depth]);
        }
    }
    if channels > 0 {
        crate::strings::fill_into(
            &mut audio,
            say.word(en(", {} ms buffered")),
            &[&format_args!("{:.0}", queued_us as f64 / 1000.0)],
        );
    }
    for (count, template) in [
        (dropped, en(", {} packets dropped to stay in sync")),
        (underruns, en(", {} underruns")),
        (concealed, en(", {} packets concealed")),
    ] {
        if count > 0 {
            crate::strings::fill_into(&mut audio, say.word(template), &[&count]);
        }
    }
    audio
}

/// What the hardware poll makes of the host's answer: a host that does not offer the readings
/// (not advertised, another schema version, 404, 403 or 409) is not asked again this stream.
pub(super) fn hardware_answer(result: &Result<HardwareMetrics, HostApiError>) -> HardwareAnswer {
    use nightjar_core::http::Error;
    match result {
        Ok(m) => HardwareAnswer::Sample {
            sampled_at_unix_ms: m.sampled_at_unix_ms,
            interval_ms: m.interval_ms,
        },
        Err(HostApiError::Unavailable { .. } | HostApiError::UnsupportedVersion) => {
            HardwareAnswer::Unavailable
        }
        Err(HostApiError::Host(
            Error::NotFound(_)
            | Error::Status {
                code: 403 | 404 | 409,
                ..
            }
            | Error::Api {
                status: 403 | 404 | 409,
                ..
            },
        )) => HardwareAnswer::Unavailable,
        Err(_) => HardwareAnswer::Failed,
    }
}

/// Heuristic classifying a decoder description string as software decoding.
fn is_software_decoder_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains(en("software")) || lower.contains("dav1d") || lower.contains("libaom") {
        return true;
    }
    lower.contains("ffmpeg")
        && ![
            "d3d",
            "dxva",
            "vaapi",
            "nvdec",
            "cuda",
            "vulkan",
            "videotoolbox",
            "qsv",
            "v4l2",
            "hw",
            en("hardware"),
        ]
        .iter()
        .any(|hw| lower.contains(hw))
}

impl DecoderDescription {
    fn debug_label(&self) -> String {
        self.label_in(Wording::English)
    }

    fn label_in(&self, say: Wording) -> String {
        let status = match self.vt_acceleration {
            Some(VtAcceleration::Hardware) => say.word(en("hardware")),
            Some(VtAcceleration::Software) => say.word(en("software")),
            Some(VtAcceleration::Unknown) => say.word(en("acceleration unknown")),
            None => return self.name.clone(),
        };
        format!("{} ({status})", self.name)
    }

    fn software(&self, fallback_notice: bool) -> Option<bool> {
        match self.vt_acceleration {
            Some(VtAcceleration::Hardware) => Some(false),
            Some(VtAcceleration::Software) => Some(true),
            Some(VtAcceleration::Unknown) => None,
            None => (!self.name.is_empty())
                .then(|| fallback_notice || is_software_decoder_name(&self.name)),
        }
    }
}

/// Local enqueue-to-input wait is useful decoder telemetry. Desktop has
/// no measurement of network queueing above a recent minimum. The chip's own time
/// (`Counters::chip`) is not judged here: it holds the wait behind other pictures.
fn decoder_stats(timing: &pipeline::DecodeWindow, decode_ms: Option<f32>) -> Stats {
    Stats {
        decode_ms,
        decoder_queue_ms: (timing.samples > 0)
            .then(|| (timing.decoder_queue_us as f64 / f64::from(timing.samples) / 1000.0) as f32),
        queue_ms: None,
        ..Default::default()
    }
}

impl Streaming {
    /// Whether one of Nightjar's own decoders has the stream, not FFmpeg
    /// (`pipeline::Decoder::install_native`).
    pub fn decodes_natively(&self) -> bool {
        lock(&self.shared.decoder).name.ends_with("(direct)")
    }

    /// Recomputes the overlay text once a second. Returns whether it changed.
    pub fn update_overlay(&mut self) -> bool {
        let started = *self.window.started.get_or_insert_with(Instant::now);
        let elapsed = started.elapsed();
        if elapsed < Duration::from_secs(1) {
            return false;
        }
        #[cfg(windows)]
        if let Some(wlan) = self.wlan.as_ref() {
            self.doctor.wlan_status = wlan.status();
        }
        let secs = elapsed.as_secs_f64();
        let stats = self.session.stats();
        // Its own handle: the counters are read on after a toast below borrows the stream.
        let shared = Arc::clone(&self.shared);
        let c = &shared.counters;
        let (decode_us_total, now_samples) = c.decode_totals();
        let chip = c.chip.take(elapsed.as_micros() as u64);
        let now = (
            // The frames that arrived for the decoder: the ones it skipped for a newer frame too.
            stats.frames_submitted + stats.frames_skipped,
            c.decoded.load(Ordering::Relaxed),
            decode_us_total,
            c.decode_errors.load(Ordering::Relaxed),
            c.audio_dropped.load(Ordering::Relaxed),
            c.audio_underruns.load(Ordering::Relaxed),
            c.audio_concealed.load(Ordering::Relaxed),
        );
        let last = self.last_counters;
        self.last_counters = now;
        let decode_samples = now_samples.saturating_sub(self.last_decode_samples);
        self.last_decode_samples = now_samples;
        let received = now.0 - last.0;
        let decoded = now.1 - last.1;
        // Every decoder path records `(us, 1)` atomically via `Counters::record_decode_us`,
        // keeping average decode time exact across decoder transitions and AV1 multi-picture AUs
        // without affecting `decoded_fps`.
        let decode_ms = if decode_samples > 0 {
            now.2.saturating_sub(last.2) as f64 / decode_samples as f64 / 1000.0
        } else {
            0.0
        };
        // Loss counts the network's drops only: frames dropped over a full decode queue are this
        // device's, shown on their own line, and so are the frames a decoder that fell behind skipped.
        let video = (
            stats.video.frames_completed,
            stats.video.frame_drops,
            stats.video.decoder_drops + stats.frames_skipped,
        );
        let (completed, drops) = (video.0 - self.last_video.0, video.1 - self.last_video.1);
        let decoder_drops = video.2 - self.last_video.2;
        self.last_video = video;
        // Only PyroWave's decoder passes over frames for newer ones, when it falls behind.
        let skipped = stats.frames_skipped - self.last_skipped;
        self.last_skipped = stats.frames_skipped;
        if fell_behind(&mut self.behind, skipped, received) {
            eprintln!(
                "nightjar: PyroWave decoding fell behind: {skipped} of {received} frames skipped in the last second, for {BEHIND_SECONDS} seconds in a row"
            );
            if !self.settings.hide_connection_warnings {
                self.add_toast(tr("PyroWave decoding can’t keep up on this device, so frames are being skipped. Lower the resolution, frame rate or bitrate, or choose HEVC."));
            }
        }
        let loss = if completed + drops > 0 {
            drops as f64 * 100.0 / (completed + drops) as f64
        } else {
            0.0
        };
        let measured_loss = (completed + drops > 0).then_some(loss as f32);
        // The text shows the measured loss, the mark, the doctor and the controllers the judged one.
        let judged_loss = self.loss_window.judge(
            stats.video.newest_frame,
            stats.video.frames_completed,
            measured_loss,
        );
        let mut w = std::mem::take(&mut self.window);
        (w.host_latency, w.host_latency_n) = self.host_average.update(
            c.host_latency_total.load(Ordering::Relaxed),
            c.host_latency_frames.load(Ordering::Relaxed),
        );
        let avg = |sum: f64, n: u32| if n > 0 { sum / f64::from(n) } else { 0.0 };
        let measured = |sum: f64, n: u32| {
            if n > 0 {
                format!("{:.3}", sum / f64::from(n) / 1000.0)
            } else {
                String::new()
            }
        };
        self.statistics.push_back(format!(
            "{},{:.3},{:.3},{:.3},{loss:.3},{},{decode_ms:.3},{},{},{},{}\n",
            self.started.elapsed().as_millis(),
            received as f64 / secs,
            decoded as f64 / secs,
            f64::from(w.shown) / secs,
            stats.rtt.map_or_else(String::new, |(rtt, _)| format!(
                "{:.3}",
                rtt.as_secs_f64() * 1000.0
            )),
            measured(w.render_us as f64, w.shown),
            measured(w.timing_host_us as f64, w.timing_n),
            measured(w.latency_us as f64, w.latency_n),
            self.facts.bitrate_kbps
        ));
        if self.statistics.len() > 3600 {
            self.statistics.pop_front();
        }
        let mut lines = Readings::new(
            std::mem::take(&mut self.overlay.lines),
            self.overlay_visible && self.overlay_mode == OverlayMode::Debug,
        );
        let f = &self.facts;
        lines.plain(
            "Stream",
            format!(
                "{} × {} {} fps, {}",
                f.width,
                f.height,
                f.fps,
                codec_name(f.format)
            ),
        );
        #[cfg(target_os = "tvos")]
        {
            unsafe extern "C" {
                fn nj_tv_mode_status() -> *const std::ffi::c_char;
            }
            let (w, h, rate, _) = self.negotiated_video_mode();
            let fast = rate.abs_diff(120_000) < 200;
            let (w, h) = if fast { tv_output_size(w, h) } else { (w, h) };
            // SAFETY: bridge returns a non-null process-lifetime C string.
            let status = unsafe { std::ffi::CStr::from_ptr(nj_tv_mode_status()) };
            let message = if fast && !matches!((w, h), (1920, 1080) | (2560, 1440)) {
                "Choose 1080p or 1440p"
            } else {
                status.to_str().unwrap_or("Unknown")
            };
            lines.plain("HDMI", format!("{w}×{h} target · {message}"));
        }
        // Packed 4:4:4 in HDR: whether the picture follows each scene (HDR10+), or why not.
        let hdr = self.texture.is_hdr();
        let peak = self.texture.packed_peak();
        let packed_hdr_line = hdr
            .then(|| f.packed_hdr10_plus.line(Wording::English, peak))
            .flatten();
        let packed_hdr_shown = hdr
            .then(|| f.packed_hdr10_plus.line(Wording::Shown, peak))
            .flatten();
        let packed = self.plan.packed_modes != 0;
        let transfer = self.texture.stream_transfer();
        let static_only = self.plan.settings.hdr_format.static_metadata_only();
        let peak = self.texture.hdr10_plus_peak();
        let hdr = hdr_words(
            Wording::English,
            transfer,
            packed_hdr_line.as_deref(),
            static_only,
            peak,
        );
        let picture = Picture {
            format: f.format,
            packed,
            offered_444: self.plan.settings.prefer_yuv444,
            without_444: self.plan.without_444.as_deref(),
            hdr: hdr.as_deref(),
        };
        let (chroma, bit_depth) = picture_details(picture);
        let shown = lines.translate.then(|| {
            let hdr = hdr_words(
                Wording::Shown,
                transfer,
                packed_hdr_shown.as_deref(),
                static_only,
                peak,
            );
            shown_picture(Picture {
                hdr: hdr.as_deref(),
                ..picture
            })
        });
        lines.push(en("Picture"), picture::report(picture), shown);
        let decoder = lock(&self.shared.decoder).clone();
        let fallback = self.shared.native_fallback.load(Ordering::Relaxed)
            && !matches!(decoder.name.as_str(), "openh264" | "libde265" | "rav1d");
        let decoder_name = |say| {
            let label = decoder.label_in(say);
            if fallback {
                format!("FFmpeg ({label})")
            } else {
                label
            }
        };
        let translated = (lines.translate && decoder.vt_acceleration.is_some())
            .then(|| decoder_name(Wording::Shown));
        lines.push(en("Decoder"), decoder_name(Wording::English), translated);
        if self.settings.upscaling != config::Upscaling::Bilinear {
            let name = self.upscaling_line(Wording::English);
            let shown = lines.translate.then(|| self.upscaling_line(Wording::Shown));
            lines.push(en("Upscaling"), name, shown);
        }
        if let Some(policy) = &self.quality_policy {
            let name = policy.mode().label();
            lines.push(
                en("Quality"),
                name.into(),
                lines.translate.then(|| tr(name).to_owned()),
            );
        }
        lines.frames(
            received as f64 / secs,
            decoded as f64 / secs,
            f64::from(w.shown) / secs,
        );
        let rtt_ms = stats
            .rtt
            .map(|(rtt, var)| (rtt.as_secs_f64() * 1000.0, var.as_secs_f64() * 1000.0));
        let network = |say| overlay::network_line(say, rtt_ms, loss);
        lines.push(
            en("Network"),
            network(Wording::English),
            lines.translate.then(|| network(Wording::Shown)),
        );
        if w.network_n > 0 && w.network_us / u64::from(w.network_n) >= 50 {
            let ms = avg(w.network_us as f64, w.network_n) / 1000.0;
            lines.phrase(
                en("Receive"),
                en("{} ms first packet to frame"),
                &[&format_args!("{ms:.1}")],
            );
        }
        if now.3 > last.3 {
            lines.phrase(
                en("Decode"),
                en("{} ms, errors"),
                &[&format_args!("{decode_ms:.2}")],
            );
        } else {
            lines.plain(en("Decode"), format!("{decode_ms:.2} ms"));
        }
        if let Some(chip) = &chip {
            let shown = lines.translate.then(|| {
                trf(
                    "{0} ms including queue, up to {1} ms, {2}% busy",
                    &[
                        &format_args!("{:.2}", chip.finish_ms),
                        &format_args!("{:.2}", chip.longest_ms),
                        &format_args!("{:.0}", chip.busy * 100.0),
                    ],
                )
            });
            lines.push(en("Decoded by the chip"), chip.line(), shown);
        }
        if decoder_drops > 0 {
            let drops = |say| overlay::decoder_drops_line(say, decoder_drops);
            lines.push(
                en("Decoder drops"),
                drops(Wording::English),
                lines.translate.then(|| drops(Wording::Shown)),
            );
        }
        if self.facts.early_without_records {
            lines.phrase(
                en("Early decode"),
                en("off, the host sent no PyroWave records"),
                &[],
            );
        }
        if self.facts.early_decode {
            let early = (
                c.early_frames.load(Ordering::Relaxed),
                c.early_fallbacks.load(Ordering::Relaxed),
            );
            let last_early = std::mem::replace(&mut self.last_early, early);
            let early = |say| early_line(say, early, last_early, secs);
            lines.push(
                en("Early decode"),
                early(Wording::English),
                lines.translate.then(|| early(Wording::Shown)),
            );
        }
        lines.plain(
            en("Render"),
            format!("{:.2} ms", avg(w.render_us as f64, w.shown) / 1000.0),
        );
        let present = avg(w.present_us as f64, w.shown) / 1000.0;
        lines.phrase(
            en("Present wait"),
            en("{} ms (GPU, display, compositor)"),
            &[&format_args!("{present:.2}")],
        );
        if let Some(line) = overlay::display_wait_line(w.display_wait_us, w.display_wait_n) {
            let ms = w.display_wait_us as f64 / f64::from(w.display_wait_n) / 1000.0;
            lines.push(
                en("Display wait"),
                line,
                lines
                    .translate
                    .then(|| trf("{} ms including present wait", &[&format_args!("{ms:.2}")])),
            );
        }
        let pacing_line = |say: Wording| {
            let mut pacing = String::with_capacity(96);
            pacing.push_str(say.word(pacing_label(self.pacer.mode, self.vrr.fell_back)));
            if self.pacer.host_grid() {
                pacing.push_str(say.word(en(", PC frame times")));
            }
            if self.vrr.sync != present::VrrSync::Off && self.pacer.mode != PacingMode::Vsync {
                match self.vrr.sync {
                    present::VrrSync::Scan => pacing.push_str(say.word(en(", tear-free"))),
                    present::VrrSync::Present1 if self.vrr.distrusted => {
                        pacing.push_str(say.word(en(", tear-free with V-Sync")))
                    }
                    sync => crate::strings::fill_into(
                        &mut pacing,
                        say.word(en(", VRR sync {}")),
                        &[&sync.label()],
                    ),
                }
                if self.scan_waits.0 > 0 {
                    let ms = self.scan_waits.1 as f64 / f64::from(self.scan_waits.0) / 1e6;
                    crate::strings::fill_into(
                        &mut pacing,
                        say.word(en(" ({0} waits, {1} ms each)")),
                        &[&self.scan_waits.0, &format_args!("{ms:.2}")],
                    );
                }
            }
            if let Some(keeper) = self.keeper.as_ref().filter(|keeper| keeper.repeats > 0) {
                crate::strings::fill_into(
                    &mut pacing,
                    say.word(en(", {} repeats")),
                    &[&keeper.repeats],
                );
            }
            if (self.pacer.mode == PacingMode::HostTimes || self.pacer.host_grid())
                && self.pacer.clock.delay_us().is_some()
            {
                let hold = avg(w.hold_us as f64, w.shown) / 1000.0;
                crate::strings::fill_into(
                    &mut pacing,
                    say.word(en(", hold {0} ms, {1} late")),
                    &[&format_args!("{hold:.1}"), &w.late],
                );
            }
            if w.dropped_pacing > 0 {
                crate::strings::fill_into(
                    &mut pacing,
                    say.word(en(", {} replaced")),
                    &[&w.dropped_pacing],
                );
            }
            pacing
        };
        lines.push(
            en("Pacing"),
            pacing_line(Wording::English),
            lines.translate.then(|| pacing_line(Wording::Shown)),
        );
        if self.phase_lock_enabled() {
            let key = en("Timed to your screen");
            if let Some(lead) = self.phase.lead_us {
                lines.phrase(
                    key,
                    en("ready {} ms before its refresh"),
                    &[&format_args!("{:.2}", f64::from(lead) / 1000.0)],
                );
            } else {
                lines.phrase(key, en("Waiting for display timing"), &[]);
            }
        }
        // With the setting on: what the PC's model learnt and the shift, or that the PC refused it.
        let warp_status = self.frame_warp.as_ref().map(frame_warp::Presenter::status);
        let warp_line = |say| match &warp_status {
            Some(status) if status.warps => Some(frame_warp::status_line(say, Some(status))),
            _ => self.facts.frame_warp_refused.line(say),
        };
        let frame_warp_shown = warp_line(Wording::Shown);
        if let Some(line) = warp_line(Wording::English) {
            lines.push(
                en("Frame Warp"),
                line,
                frame_warp_shown
                    .as_ref()
                    .filter(|_| lines.translate)
                    .cloned(),
            );
        }
        let cover = (self.settings.motion_cover && self.facts.role == AppRole::Stream)
            .then(|| warp_status.and_then(|status| status.cover));
        let cover_shown = cover.map(|cover| frame_warp::cover_line(Wording::Shown, cover));
        if let Some(cover) = cover {
            lines.push(
                en("Lost frames"),
                frame_warp::cover_line(Wording::English, cover),
                cover_shown.as_ref().filter(|_| lines.translate).cloned(),
            );
        }
        let generated = (self.frame_gen.as_mut()).map(|own| own.shared.lines(secs));
        let generated_shown = generated.map(|[line, shown]| {
            lines.push(
                en("Frame generation"),
                line,
                lines.translate.then(|| shown.clone()),
            );
            shown
        });
        // With the Automatic mouse mode setting: the mode it is in, locked, or why it is not.
        let mouse_line = self.mouse_overlay_line();
        if let Some(line) = mouse_line {
            let words = mouse_mode::mouse_line(Wording::English, line);
            lines.push(
                en("Mouse"),
                words.into(),
                lines
                    .translate
                    .then(|| mouse_mode::mouse_line(Wording::Shown, line).into()),
            );
        }
        host_lines(&mut lines, &w);
        let now_us = session::now_us();
        let capture_latency = self
            .capture_latency
            .stats(now_us, self.capture_clock.active_generation(now_us));
        if let Some(latency) = capture_latency {
            overlay::debug_capture_latency(&mut lines, latency);
        } else if w.latency_n > 0 {
            lines.phrase(
                en("Latency"),
                en("{} ms PC frame to display (end to end)"),
                &[&format_args!(
                    "{:.1}",
                    avg(w.latency_us as f64, w.latency_n) / 1000.0
                )],
            );
        }
        let channels = c.audio_channels.load(Ordering::Relaxed);
        let audio_bytes = c.audio_bytes.load(Ordering::Relaxed);
        let audio_delta = audio_bytes.saturating_sub(self.last_audio_bytes);
        self.last_audio_bytes = audio_bytes;
        let audio_kbps = (audio_delta > 0 && secs > 0.0)
            .then(|| ((audio_delta as f64 * 8.0) / (secs * 1000.0)).round() as u32);
        let codec = c.audio_codec.load(Ordering::Relaxed);
        let rate = c.audio_sample_rate.load(Ordering::Relaxed);
        let depth = c.audio_bit_depth.load(Ordering::Relaxed);
        let queued = c.audio_queued_us.load(Ordering::Relaxed);
        let audio = |say| {
            format_audio_line(
                say,
                codec,
                audio_kbps,
                channels,
                rate,
                depth,
                queued,
                now.4.saturating_sub(last.4),
                now.5.saturating_sub(last.5),
                now.6.saturating_sub(last.6),
            )
        };
        lines.push(
            en("Audio"),
            audio(Wording::English),
            lines.translate.then(|| audio(Wording::Shown)),
        );
        let mbps = f64::from(self.facts.bitrate_kbps) / 1000.0;
        let rate = if self.adaptive_bitrate || self.client_hint_active() {
            en("{} Mbps, automatic")
        } else {
            en("{} Mbps")
        };
        lines.phrase(en("Bitrate"), rate, &[&format_args!("{mbps:.1}")]);
        if let Some(report) = &self.pipeline_rates {
            lines.push(
                en("Host pipeline"),
                pipeline_rates_line(Wording::English, report),
                lines
                    .translate
                    .then(|| pipeline_rates_line(Wording::Shown, report)),
            );
            if let Some(value) = drawing_wait_line(Wording::English, report) {
                lines.push(
                    en("Host waits for drawing"),
                    value,
                    if lines.translate {
                        drawing_wait_line(Wording::Shown, report)
                    } else {
                        None
                    },
                );
            }
        }
        if let Some(notice) = &self.link_notice {
            lines.push(
                en("Notice"),
                Wording::English.fill(
                    en("PC lowered the bitrate to {} Mbps: network"),
                    &[&link_mbps(notice)],
                ),
                lines.translate.then(|| link_notice_line(notice)),
            );
        }
        let video_bytes = c.video_bytes.load(Ordering::Relaxed);
        let wire_bytes = self.session.wire_bytes();
        let decoder_sw = decoder.software(self.software_decoding.notice().is_some());
        let rendered_fps =
            (w.shown > 0 || received > 0).then(|| (f64::from(w.shown) / secs) as f32);
        let received_fps = (received > 0).then(|| (received as f64 / secs) as f32);
        let measures = overlay::Measures {
            rendered_fps,
            received_fps,
            refresh_hz: self.active_display().reported_refresh_hz(),
            video_mbps: (received > 0)
                .then(|| {
                    overlay::video_mbps(video_bytes.saturating_sub(self.last_video_bytes), secs)
                })
                .flatten(),
            wire_mbps: (wire_bytes > self.last_wire_bytes)
                .then(|| overlay::video_mbps(wire_bytes - self.last_wire_bytes, secs))
                .flatten(),
            loss_percent: measured_loss,
            judged_loss_percent: judged_loss,
            // A minimized window shows nothing on purpose.
            unshown_ticks: if self.unseen.resting() {
                0
            } else {
                nightjar_policy::overlay::unshown_ticks(
                    self.last_measures.unshown_ticks,
                    rendered_fps,
                    received_fps,
                )
            },
            network_ms: stats
                .rtt
                .map(|(rtt, _)| (rtt.as_secs_f64() * 1000.0) as f32),
            variance_ms: stats
                .rtt
                .map(|(_, var)| (var.as_secs_f64() * 1000.0) as f32),
            host_ms: (w.host_latency_n > 0)
                .then(|| (avg(w.host_latency as f64, w.host_latency_n) / 10.0) as f32),
            host_to_network_ms: (w.timing_n > 0)
                .then(|| (avg(w.timing_host_us as f64, w.timing_n) / 1000.0) as f32),
            decode_ms: (decode_samples > 0).then_some(decode_ms as f32),
            render_ms: (w.shown > 0).then(|| (avg(w.render_us as f64, w.shown) / 1000.0) as f32),
            decoder_drops: (decoder_drops > 0).then_some(decoder_drops),
            codec: Some(codec_name(f.format)),
            chroma: Some(chroma),
            bit_depth: Some(bit_depth),
            // The stutter report's capture figure is the time late pictures lost there, not this.
            capture_ms: (w.capture_n > 0)
                .then(|| (avg(w.capture_us as f64, w.capture_n) / 1000.0) as f32),
            decoder_sw,
        };
        self.last_measures = measures;
        self.last_video_bytes = video_bytes;
        self.last_wire_bytes = wire_bytes;
        if let Some(reading) = self.power_watch.take() {
            self.power.add(now_us / 1000, reading);
        }
        let heat = self.power.latest().heat;
        overlay::wire(&mut lines, &measures);
        if let Some(hz) = measures.refresh_hz.filter(|hz| hz.is_finite() && *hz > 0.0) {
            lines.plain(en("Screen"), format!("{hz:.0} Hz"));
        }
        let mut statistics = overlay::statistics(lines.rows[0].report().1, &measures);
        statistics.extend(capture_latency.and_then(overlay::capture_display));
        let extra =
            |name: &'static str, line: Option<String>| line.map(|line| (tr(name).to_owned(), line));
        statistics.extend(extra(en("Frame Warp"), frame_warp_shown));
        statistics.extend(extra(en("Lost frames"), cover_shown));
        statistics.extend(extra(en("Frame generation"), generated_shown));
        statistics.extend(extra(en("HDR"), packed_hdr_shown));
        let notable = mouse_line.filter(|line| line.notable());
        let notable = notable.map(|line| mouse_mode::mouse_line(Wording::Shown, line).to_owned());
        statistics.extend(extra(en("Mouse"), notable));
        let device = overlay::device_line(
            Wording::Shown,
            overlay::battery_words(Wording::Shown, &self.power),
            heat,
        );
        if let Some(line) = overlay::device_line(Wording::English, self.power.text(), heat) {
            let shown = device.as_ref().filter(|_| lines.translate).cloned();
            lines.push(en("This device"), line, shown);
        }
        statistics.extend(extra(en("This device"), device));
        let now_ms = self.started.elapsed().as_millis() as u64;
        let wanted = self.overlay_visible
            && !self.overlay_mode.one_line()
            && self.facts.role != AppRole::InputOnly;
        if let Some(generation) = self.hardware_poll.due(now_ms, wanted) {
            self.request_hardware(generation);
        }
        if !self.hardware_poll.fresh(now_ms) {
            self.hardware = None;
        }
        if let Some(metrics) = &self.hardware {
            statistics.extend(overlay::hardware(metrics));
            overlay::debug_hardware(metrics, &mut lines);
        }
        self.overlay = Overlay {
            lines: lines.rows,
            statistics,
            compact: overlay::compact(&measures),
            micro: overlay::micro(&measures),
            notice: self.link_notice.as_ref().map(link_notice_line),
        };
        let timing = std::mem::take(&mut *lock(&self.shared.decode_window));
        let now_us = session::now_us();
        // The window since the last tick, or since the last requested mode, which reset it.
        let decode_timing = quality::decode_timing(
            self.decode_generation,
            self.decode_window_us,
            now_us,
            self.facts.fps.max(0) as u32,
            &timing,
        );
        self.decode_window_us = now_us;
        let mut tick = Stats {
            now_ms: self.started.elapsed().as_millis() as u64,
            recent_video: (decoded > 0
                && self
                    .last_arrival
                    .is_some_and(|(_, at)| now_us.saturating_sub(at) < 500_000))
                || (drops > 0
                    && self
                        .last_arrival
                        .is_some_and(|(_, at)| now_us.saturating_sub(at) < 2_500_000)),
            poor_connection: stats.connection_status
                == Some(nightjar_core::control::ConnectionStatus::Poor),
            fps: self.facts.fps.max(0) as u32,
            loss_percent: judged_loss,
            jitter_ms: (self.jitter_ms >= 0.0).then_some(self.jitter_ms as f32),
            received_fps: Some((received as f64 / secs) as f32),
            released_fps: Some((decoded as f64 / secs) as f32),
            shown_fps: (!self.unseen.resting()).then(|| (f64::from(w.shown) / secs) as f32),
            ..decoder_stats(&timing, (decode_samples > 0).then_some(decode_ms as f32))
        };
        self.doctor.timings(&mut tick, now_us);
        // PyroWave also loses records within frames, which both bitrate controllers count.
        let controller_loss = if self.facts.format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
            let record_loss = (timing.record_samples > 0).then(|| {
                (timing.record_loss_milli as f64 / f64::from(timing.record_samples) / 1000.0) as f32
            });
            self.pyrowave_loss_window.judge(
                stats.video.newest_frame,
                stats.video.frames_completed,
                match (measured_loss, record_loss) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                },
            )
        } else {
            judged_loss
        };
        let client = self
            .host_abr
            .is_some()
            .then(|| lock(&self.shared.host_client).clone())
            .flatten();
        if let (Some(abr), Some(client)) = (&mut self.host_abr, client) {
            abr.add(completed, drops, decoded);
            let rtt_ms = stats.rtt.map(|(rtt, _)| rtt.as_secs_f64() * 1000.0);
            if let Some(feedback) = abr.due(tick.now_ms, rtt_ms) {
                let shared = self.shared.clone();
                if let Err(error) =
                    std::thread::Builder::new()
                        .name("host-abr".into())
                        .spawn(move || {
                            let action = client
                                .abr_feedback(&feedback)
                                .map_err(|e| {
                                    eprintln!(
                                        "nightjar: the PC's automatic bitrate report failed: {e}"
                                    )
                                })
                                .ok();
                            shared.notify(Notice::HostAbrAction(action));
                        })
                {
                    eprintln!(
                        "nightjar: could not spawn automatic bitrate feedback thread: {error}"
                    );
                    self.shared.notify(Notice::HostAbrAction(None));
                }
            }
        }
        // As on Android: no samples for input-only, or while a manual bitrate change or trial runs.
        if self.facts.role != AppRole::InputOnly && !(self.bitrate_busy && !self.adaptive_bitrate) {
            // The doctor and tips see even a brief peak.
            let warm = Stats {
                thermal_level: heat.level(),
                ..tick
            };
            self.doctor.add(&warm);
            if self.session.packet_tick(
                stats.video,
                self.facts.bitrate_kbps.max(0) as u32,
                tick.now_ms,
            ) && self.exit.is_none()
            {
                self.exit = Some(Exit::Reconnect);
            }
            if self.focused
                && !self.menu_visible
                && self.facts.format & VIDEO_FORMAT_MASK_PYROWAVE == 0
                && self.doctor.sustained_loss(tick.now_ms)
            {
                self.smooth_network_loss();
            }
            self.tips_tick(&warm, &stats.video);
            #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
            self.generated_heat(tick.now_ms, heat);
            if self.heat_watch.tick(tick.now_ms, heat) {
                eprintln!("nightjar: this device slows itself down because of heat");
                if !self.settings.hide_connection_warnings {
                    self.show_toast(tr(
                        "This device is hot and slows itself down. A lower frame rate or resolution lets it cool.",
                    ));
                }
            }
            // Said while it streams, once: a packed picture copied through memory that this
            // device decodes slower than a frame leaves the stream ever further behind (#80).
            let from_memory = *lock(&self.shared.packed_from_memory);
            if from_memory.is_some() && !self.packed_hint_shown {
                let report = self.doctor.report(tick.now_ms);
                if let Some(hint) = doctor::packed_hint(&report, from_memory) {
                    eprintln!("nightjar: {hint}");
                    self.packed_hint_shown = true;
                    if !self.settings.hide_connection_warnings {
                        self.show_toast(hint);
                    }
                }
            }
        }
        // Only active automatic controllers read this tick. Manual settings and the PC's
        // own bitrate controller keep their usual behaviour.
        tick.thermal_level = self.power.adaptive_heat(now_us / 1000).level();
        let host_link_room = self.quality_policy.is_some() && self.host_link_has_room();
        let quality_target = self.quality_policy.as_mut().and_then(|policy| {
            if self.menu_visible || !self.focused || self.pending_mode.is_some() {
                policy.suspend();
                return None;
            }
            let has_room = self.bitrate_busy
                || self.bitrate_policy.as_ref().is_some_and(|p| p.has_room())
                || self
                    .rate_change
                    .as_ref()
                    .is_some_and(|rates| rates.hint_has_room())
                || host_link_room;
            policy.sample(&tick, has_room, decode_timing.as_ref())
        });
        if let Some(target) = quality_target {
            let applied = self.request_mode(target)
                && self.quality_policy.as_mut().is_some_and(|policy| {
                    policy
                        .applied(target, tick.now_ms)
                        .inspect_err(|error| {
                            eprintln!(
                                "nightjar: automatic quality: {target:?} not applied: {error}"
                            )
                        })
                        .is_ok()
                });
            if !applied {
                self.quality_policy = None;
            }
        }
        if !self.bitrate_busy
            && let Some(policy) = &mut self.bitrate_policy
        {
            if self.menu_visible || !self.focused {
                policy.suspend();
            } else {
                let target = policy.sample(&Stats {
                    loss_percent: controller_loss,
                    ..tick
                });
                if let Some(target) = target {
                    self.bitrate_kbps = target;
                    self.set_bitrate(target);
                }
            }
        }
        if let Some(request) = self
            .rate_change
            .as_mut()
            .and_then(|rates| rates.query_again(self.started.elapsed().as_millis() as u64))
        {
            self.send_rate_query(request);
        }
        if let Some(toast) = self
            .rate_change
            .as_mut()
            .and_then(|rates| rates.expire(self.started.elapsed().as_millis() as u64))
        {
            self.show_toast(toast);
        } // "Never: keep my bitrate": once, as soon as video arrives, whatever has focus.
        {
            let now = self.started.elapsed().as_millis() as u64;
            if let Some(request) = self
                .rate_change
                .as_mut()
                .and_then(|rates| rates.takeover_on_tick(tick.recent_video, now))
            {
                self.send_rate_change(request);
            }
        }
        if !self.menu_visible
            && self.focused
            && let Some(rates) = &mut self.rate_change
        {
            let request = rates.tick(&Stats {
                now_ms: tick.now_ms,
                recent_video: tick.recent_video,
                poor_connection: tick.poor_connection,
                loss_percent: controller_loss,
                queue_ms: tick.queue_ms,
                thermal_level: tick.thermal_level,
                ..Default::default()
            });
            if let Some(request) = request {
                self.send_rate_change(request);
            }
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
    behind.seconds = if skipped >= 3 && skipped * 10 >= received {
        behind.seconds + 1
    } else {
        0
    };
    if behind.seconds >= BEHIND_SECONDS && !behind.said {
        behind.said = true;
        return true;
    }
    false
}

#[test]
fn decoder_backlog_neither_cuts_bitrate_nor_holds_a_clean_links_recovery() {
    use nightjar_policy::{bitrate::AdaptiveBitrateController, client_hint::Bitrate};
    for (fps, wait) in [(120, 21), (60, 35)] {
        let timing = pipeline::DecodeWindow {
            decoder_queue_us: u64::from(fps) * wait * 1000,
            samples: fps,
            ..Default::default()
        };
        let local = decoder_stats(&timing, Some(2.0));
        assert_eq!(local.decoder_queue_ms, Some(wait as f32));
        assert_eq!(local.queue_ms, None);
        let clean = |second: u64| Stats {
            now_ms: second * 1000,
            fps,
            recent_video: true,
            loss_percent: Some(0.0),
            jitter_ms: Some(1.0),
            ..local
        };
        let congested = |second| Stats {
            queue_ms: Some(wait as f32),
            ..clean(second)
        };
        let mut rate = AdaptiveBitrateController::new(100_000, 100_000, fps, 0);
        for second in 1..=10 {
            assert_eq!(rate.sample(&clean(second)), None);
        }
        assert_eq!(
            (11..=15).find_map(|s| rate.sample(&congested(s))),
            Some(80_000)
        );

        let mut hint = Bitrate::new(100_000, 0, 0);
        let cut = hint
            .sample(&Stats {
                loss_percent: Some(8.0),
                ..clean(3)
            })
            .unwrap();
        hint.applied(cut, 3000);
        for second in 5..=10 {
            assert_eq!(hint.sample(&congested(second)), None);
        }
        assert!(
            (11..=15)
                .find_map(|s| hint.sample(&clean(s)))
                .is_some_and(|kbps| kbps > cut)
        );
    }
}

#[cfg(test)]
mod link_lowered_tests {
    use super::*;

    #[test]
    fn the_lowered_bitrate_is_told_once_without_the_overlay_and_never_with_never() {
        // (state, told, overlay, keep)
        assert!(tell_link_lowered(LinkState::Limited, false, false, false));
        assert!(tell_link_lowered(LinkState::Floor, false, false, false));
        assert!(
            !tell_link_lowered(LinkState::Full, false, false, false),
            "at the full rate there is nothing to tell"
        );
        assert!(
            !tell_link_lowered(LinkState::Limited, true, false, false),
            "once per stream"
        );
        assert!(
            !tell_link_lowered(LinkState::Limited, false, true, false),
            "the overlay has its own line"
        );
        assert!(
            !tell_link_lowered(LinkState::Limited, false, false, true),
            "not with Never"
        );
    }

    #[test]
    fn the_link_notice_event_shows_the_notice_as_the_switch_and_never_say() {
        let notice = LinkNotice {
            state: LinkState::Limited,
            reason: rubylight_protocol::control::LinkReason::Network,
            ceiling_kbps: 50_000,
            current_kbps: 18_400,
        };
        // (told, overlay, Never chosen, the switch, hide_warnings)
        assert!(
            link_notice_toast(&notice, false, false, false, Some(false), true).is_none(),
            "suppressed by default when hide_connection_warnings is on"
        );
        assert!(
            link_notice_toast(&notice, false, false, false, Some(false), false)
                .is_some_and(|t| t.contains("Keep my bitrate"))
        );
        assert!(
            link_notice_toast(&notice, false, false, true, Some(true), false).is_none(),
            "the PC keeps it"
        );
        assert!(
            link_notice_toast(&notice, false, false, true, Some(false), false).is_some(),
            "a refused takeover: Never alone does not keep it quiet"
        );
        assert!(
            link_notice_toast(&notice, false, false, true, None, false).is_none(),
            "no rate changes: Never keeps it quiet"
        );
        assert!(
            link_notice_toast(&notice, false, false, false, None, false)
                .is_some_and(|t| !t.contains("Keep"))
        );
        assert!(
            link_notice_toast(&notice, false, true, false, Some(false), false).is_none(),
            "the overlay shows it"
        );
        assert!(
            link_notice_toast(&notice, true, false, false, Some(false), false).is_none(),
            "once"
        );
    }

    #[test]
    fn the_notice_says_what_happened_the_rate_and_the_switch_only_where_it_works() {
        let notice = LinkNotice {
            state: LinkState::Limited,
            reason: rubylight_protocol::control::LinkReason::Network,
            ceiling_kbps: 50_000,
            current_kbps: 18_400,
        };
        let text = link_lowered_toast(&notice, true);
        assert!(
            text.contains("18 Mbps")
                && text.contains("Control Center")
                && text.contains("Keep my bitrate"),
            "{text}"
        );
        // A PC that takes no rate changes: no remedy that would not work.
        let text = link_lowered_toast(&notice, false);
        assert!(
            text.contains("18 Mbps") && !text.contains("Keep") && !text.contains("Settings"),
            "{text}"
        );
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
            let (skipped, received) = match second % 3 {
                0 => (11, 120),
                1 => (2, 10),
                _ => (12, 120),
            };
            assert!(
                !fell_behind(&mut catching_up, skipped, received),
                "second {second}"
            );
        }
        let mut gap = Behind::default();
        for second in 0..20 {
            let skipped = if second % BEHIND_SECONDS == BEHIND_SECONDS - 1 {
                0
            } else {
                30
            };
            assert!(!fell_behind(&mut gap, skipped, 120), "second {second}");
        }
    }
}

#[cfg(test)]
mod host_line_tests {
    fn host_lines(w: &Window) -> Vec<(String, String)> {
        let mut lines = Readings::new(Vec::new(), false);
        super::host_lines(&mut lines, w);
        lines
            .rows
            .iter()
            .map(|row| {
                let (key, value) = row.report();
                (key.to_owned(), value.to_owned())
            })
            .collect()
    }

    use rubylight_protocol::control::{HostTiming, HostTimingExtra};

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
        let w = Window {
            host_latency: 900,
            host_latency_n: 120,
            ..Default::default()
        };
        assert_eq!(
            host_lines(&w),
            vec![("Host processing".to_owned(), "0.8 ms".to_owned())]
        );
    }

    #[test]
    fn capture_is_the_reports_capture_time_of_every_picture() {
        let mut w = Window::default();
        let timing = HostTiming {
            host_us: 8_300,
            encode_us: 2_300,
            ..Default::default()
        };
        for capture_us in [80, 120] {
            let extra = HostTimingExtra {
                capture_us,
                ..Default::default()
            };
            w.host_timing(&timing, Some(&extra));
        }
        // A PC with the short report: its pictures count for the host lines and not for this one.
        w.host_timing(&timing, None);
        assert_eq!((w.capture_us, w.capture_n), (200, 2));
        assert_eq!((w.timing_host_us, w.timing_n), (24_900, 3));
        assert_eq!(w.timing_encode_us, 6_900);
    }

    #[test]
    fn host_processing_is_the_header_average_and_a_host_report_never_changes_it() {
        // Header values are in 100 us units: 3 frames of 5, 5 and 5 are 0.5 ms.
        let header = Window {
            host_latency: 15,
            host_latency_n: 3,
            ..Default::default()
        };
        let lines = host_lines(&header);
        assert_eq!(
            lines,
            vec![("Host processing".to_owned(), "0.5 ms".to_owned())]
        );
        // Reports say 5.0 ms present to send: a separate line, the processing line is unchanged.
        let both = Window {
            timing_host_us: 15_000,
            timing_encode_us: 1_200,
            timing_n: 3,
            ..header
        };
        let lines = host_lines(&both);
        assert_eq!(
            lines[0],
            ("Host processing".to_owned(), "0.5 ms".to_owned())
        );
        assert_eq!(lines[1].0, "Host to network");
        assert_eq!(lines[1].1, "5.0 ms present to send, 0.4 ms encode");
        // Reports alone never produce a "Host processing" line.
        let reports = Window {
            timing_host_us: 15_000,
            timing_encode_us: 1_200,
            timing_n: 3,
            ..Default::default()
        };
        assert!(
            host_lines(&reports)
                .iter()
                .all(|(label, _)| label != "Host processing")
        );
    }
}

#[cfg(test)]
mod picture_tests {
    use super::*;

    #[test]
    fn debug_picture_distinguishes_the_pcs_choice_from_a_decoder_refusal() {
        use crate::strings::{Lang, with_lang};
        let host = Picture {
            offered_444: true,
            ..Picture::default()
        };
        let local = Picture {
            without_444: Some(
                "this device decodes no native 4:4:4; no packed mode passed this device's check",
            ),
            ..Picture::default()
        };
        with_lang(Lang::De, || {
            assert_eq!(
                picture::report(host),
                "4:2:0 8-bit (4:4:4 not used: the PC chose 4:2:0), SDR"
            );
            assert_eq!(
                picture::report(local),
                "4:2:0 8-bit (4:4:4 not used: this device decodes no native 4:4:4; no packed mode passed this device's check), SDR"
            );
            assert!(shown_picture(host).contains("der PC hat 4:2:0 gewählt"));
            let shown = shown_picture(local);
            assert!(shown.contains("dieses Gerät kann natives 4:4:4 nicht dekodieren"));
            assert!(shown.contains("kein gepackter Modus hat den Gerätetest bestanden"));
            let driver = Picture {
                without_444: Some("HEVC 4:4:4 / VideoToolbox (-12906)"),
                ..local
            };
            assert!(shown_picture(driver).contains("VideoToolbox (-12906)"));
        });
    }

    /// nightjar#360: a report names the HDR format, not only that HDR is on.
    #[test]
    fn a_report_names_the_hdr_format() {
        let says = |transfer, packed, static_only, peak| {
            hdr_words(Wording::English, transfer, packed, static_only, peak).unwrap_or_default()
        };
        let pq = StreamTransfer::Pq;
        assert_eq!(says(StreamTransfer::Sdr, None, false, None), "");
        assert_eq!(says(StreamTransfer::Hlg, None, false, None), "HLG");
        assert_eq!(
            says(StreamTransfer::DolbyVision, None, false, None),
            "Dolby Vision"
        );
        assert_eq!(
            says(pq, None, false, Some(620.0)),
            "HDR10+, scene peak 620 nits"
        );
        assert_eq!(says(pq, None, false, None), "HDR10");
        assert_eq!(says(pq, None, true, None), "HDR10 (HDR10 only is chosen)");
        let packed = Hdr10Plus::NotOffered.line(Wording::English, None);
        assert_eq!(
            says(pq, packed.as_deref(), false, None),
            "HDR10, this PC sends no HDR10+ with packed 4:4:4"
        );
    }
}

#[cfg(test)]
mod early_tests {
    use super::*;

    #[test]
    fn the_overlay_line_and_the_session_summary_carry_the_counters() {
        assert_eq!(
            early_line(Wording::English, (130, 3), (70, 2), 2.0),
            "30 early/s, 1 whole in the last second, 3 fallbacks in all"
        );
        let summary = early_summary(1200, 4, 8_500, 7);
        for part in [
            "1200 frames decoded ahead",
            "4 fell back",
            "7 chunks dropped",
            "8.5 ms",
        ] {
            assert!(summary.contains(part), "{summary}");
        }
        let video = video_summary(3600, 40, 12, 5);
        for part in [
            "3600 frames to the decoder",
            "40 skipped for a newer frame",
            "12 dropped over the decoder queue",
            "5 replaced",
        ] {
            assert!(video.contains(part), "{video}");
        }
    }
}

/// Client-side platform and graphics details for the Stream & device diagnostics view.
pub struct ClientDiagnostics<'a> {
    pub version: &'a str,
    pub os: &'a str,
    pub arch: &'a str,
    pub renderer: &'a str,
    pub decoder: &'a str,
    pub display: Option<String>,
}

/// Formats a copyable plain-text Stream & device diagnostics snapshot covering client hardware,
/// optional host platform/GPU/driver metadata, the picture check
/// ([`nightjar_policy::picture_diagnostics::section`]) and live stream/audio metrics.
pub fn format_diagnostics_report(
    client: &ClientDiagnostics<'_>,
    app_name: &str,
    host_name: &str,
    host: &HostDiagnostics,
    picture_check: &str,
    overlay_lines: &[(String, String)],
) -> String {
    let mut out = String::new();
    out.push_str("Client\n");
    out.push_str(&format!(
        "  Nightjar: {} ({} {})\n",
        client.version, client.os, client.arch
    ));
    if !client.renderer.is_empty() {
        out.push_str(&format!("  Renderer: {}\n", client.renderer));
    }
    if !client.decoder.is_empty() {
        out.push_str(&format!("  Decoder: {}\n", client.decoder));
    }
    if let Some(display) = &client.display
        && !display.is_empty()
    {
        out.push_str(&format!("  Display: {display}\n"));
    }
    out.push_str("\nHost\n");
    if !host_name.is_empty() {
        out.push_str(&format!("  PC: {host_name}\n"));
    }
    if let Some(version) = host.version.as_deref().filter(|s| !s.is_empty()) {
        match host.git_commit.as_deref().filter(|s| !s.is_empty()) {
            Some(sha) => out.push_str(&format!("  Version: {version} ({sha})\n")),
            None => out.push_str(&format!("  Version: {version}\n")),
        }
    }
    if let Some(os) = host.os.as_deref().filter(|s| !s.is_empty()) {
        out.push_str(&format!("  OS: {os}\n"));
    }
    if let Some(gpu) = host.gpu.as_deref().filter(|s| !s.is_empty()) {
        out.push_str(&format!("  GPU: {gpu}\n"));
    }
    if let Some(driver) = host.gpu_driver.as_deref().filter(|s| !s.is_empty()) {
        out.push_str(&format!("  Driver: {driver}\n"));
    }
    out.push_str(picture_check);
    out.push_str("\nStream\n");
    if !app_name.is_empty() {
        out.push_str(&format!("  App: {app_name}\n"));
    }
    for (label, value) in overlay_lines {
        out.push_str(&format!("  {label}: {value}\n"));
    }
    out
}

impl Streaming {
    /// Formats the Debug overlay lines as plain text for Copy performance stats.
    pub fn overlay_copy_text(&self) -> String {
        if self.overlay.lines.is_empty() {
            return String::new();
        }
        let mut out = format!("{} · {}\n", self.facts.app_name, self.facts.host_name);
        for (label, value) in self.overlay.lines.iter().map(|line| line.report()) {
            out.push_str(&format!("{label}: {value}\n"));
        }
        out
    }

    /// Formats the selectable Stream & device diagnostics text shown in Control Center and
    /// embedded in in-stream problem reports.
    pub fn diagnostics_text(&self, client_version: &str, client_renderer: &str) -> String {
        let decoder = lock(&self.shared.decoder).debug_label();
        let output = self.active_display();
        let display = output.reported_refresh_hz().map(|hz| {
            format!(
                "{} × {} @ {:.2} Hz",
                output.width, output.height, hz
            )
        });
        let client = ClientDiagnostics {
            version: client_version,
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            renderer: client_renderer,
            decoder: &decoder,
            display,
        };
        let lines = self.overlay.lines.iter().map(|row| {
            let (key, value) = row.report();
            (key.to_owned(), value.to_owned())
        });
        #[cfg(any(target_os = "linux", windows))]
        let lines = lines.chain(
            self.evenness_line()
                .map(|line| ("Evenness".to_owned(), line)),
        );
        let lines: Vec<_> = lines.collect();
        format_diagnostics_report(
            &client,
            &self.facts.app_name,
            &self.facts.host_name,
            &self.facts.host_diagnostics,
            &self.picture_check(),
            &lines,
        )
    }

    /// How evenly the stream's pictures came on the screen so far (`evenness::Evenness`), for the
    /// log at its end and a problem report.
    #[cfg(target_os = "linux")]
    pub(super) fn evenness_line(&self) -> Option<String> {
        self.glass.evenness_line(self.vrr_display().as_ref())
    }

    /// The display, to find its output by, while the stream runs VRR on it.
    #[cfg(target_os = "linux")]
    pub(super) fn vrr_display(&self) -> Option<drm_vrr::Display> {
        let display = self.plan.display;
        (self.plan.vrr && self.vrr.display_vrr()).then(|| drm_vrr::Display {
            name: None,
            width: display.width,
            height: display.height,
            refresh_hz: f64::from(display.refresh_hz),
        })
    }

    /// As on Linux, from what Windows tells of the screen (`screen_times::ScreenTimes`).
    #[cfg(windows)]
    pub(super) fn evenness_line(&self) -> Option<String> {
        self.screen_times.line()
    }
}

#[cfg(test)]
mod audio_and_diagnostics_tests {
    use super::*;
    use rubylight_protocol::audio_ext::{CODEC_OPUS, CODEC_PCM};

    #[test]
    fn videotoolbox_status_controls_decoder_label_and_software_flag() {
        for (name, status, suffix, software) in [
            (
                "h264 videotoolbox (direct)",
                VtAcceleration::Hardware,
                en("hardware"),
                Some(false),
            ),
            (
                "h264 videotoolbox (direct)",
                VtAcceleration::Software,
                "software",
                Some(true),
            ),
            (
                "h264 videotoolbox (direct)",
                VtAcceleration::Unknown,
                "acceleration unknown",
                None,
            ),
            (
                "hevc_videotoolbox",
                VtAcceleration::Unknown,
                "acceleration unknown",
                None,
            ),
        ] {
            let decoder = DecoderDescription {
                name: name.into(),
                vt_acceleration: Some(status),
            };
            assert_eq!(decoder.debug_label(), format!("{name} ({suffix})"));
            assert_eq!(decoder.software(false), software);
            assert_eq!(decoder.software(true), software);
            assert_eq!(decoder.name, name);
        }
    }

    #[test]
    fn audio_line_surfaces_codec_bitrate_channels_sample_rate_and_bit_depth() {
        let opus = format_audio_line(
            Wording::English,
            CODEC_OPUS,
            Some(128),
            2,
            48_000,
            32,
            20_000,
            0,
            0,
            0,
        );
        assert_eq!(
            opus,
            "Opus · 0.128 Mbps · stereo · 48 kHz · 32-bit float, 20 ms buffered"
        );

        let pcm = format_audio_line(
            Wording::English,
            CODEC_PCM,
            Some(1536),
            6,
            48_000,
            16,
            15_000,
            2,
            1,
            3,
        );
        assert!(
            pcm.contains("PCM · 1.536 Mbps · 5.1 · 48 kHz · 16-bit, 15 ms buffered"),
            "{pcm}"
        );
        assert!(pcm.contains("2 packets dropped to stay in sync"), "{pcm}");
        assert!(pcm.contains("1 underruns"), "{pcm}");
        assert!(pcm.contains("3 packets concealed"), "{pcm}");

        let muted = format_audio_line(
            Wording::English,
            CODEC_OPUS,
            None,
            0,
            48_000,
            32,
            0,
            0,
            0,
            0,
        );
        assert_eq!(muted, "Opus · no output device · 48 kHz · 32-bit float");
    }

    #[test]
    fn diagnostics_report_includes_host_metadata_and_degrades_gracefully_for_older_hosts() {
        let client = ClientDiagnostics {
            version: "7.2.0",
            os: "windows",
            arch: "x86_64",
            renderer: "direct3d11",
            decoder: "Direct3D 11",
            display: Some("2560 × 1440 @ 120.00 Hz".into()),
        };
        let full_host = HostDiagnostics {
            version: Some("7.2.0".into()),
            os: Some("Windows 11 Pro 24H2 (build 26100)".into()),
            gpu: Some("AMD Radeon RX 9070 XT".into()),
            gpu_driver: Some("32.0.13031.3015".into()),
            git_commit: Some("abc1234".into()),
        };
        let lines = vec![
            ("Stream".into(), "2560 × 1440 · 120 fps · HEVC".into()),
            (
                "Audio".into(),
                "Opus · 0.128 Mbps · stereo · 48 kHz · 32-bit float, 18 ms buffered".into(),
            ),
        ];
        let check = "\nPicture check\n  Scaling: none, 1:1\n";
        let full =
            format_diagnostics_report(&client, "Hades II", "Desk PC", &full_host, check, &lines);
        assert!(
            full.contains(
                "Driver: 32.0.13031.3015\n\nPicture check\n  Scaling: none, 1:1\n\nStream\n"
            ),
            "{full}"
        );
        for expected in [
            "Nightjar: 7.2.0 (windows x86_64)",
            "Renderer: direct3d11",
            "Decoder: Direct3D 11",
            "Display: 2560 × 1440 @ 120.00 Hz",
            "Version: 7.2.0 (abc1234)",
            "OS: Windows 11 Pro 24H2 (build 26100)",
            "GPU: AMD Radeon RX 9070 XT",
            "Driver: 32.0.13031.3015",
            "Audio: Opus · 0.128 Mbps · stereo · 48 kHz · 32-bit float, 18 ms buffered",
        ] {
            assert!(full.contains(expected), "missing {expected:?} in:\n{full}");
        }

        // Older or third-party host with only app_version and no Native API host diagnostics.
        let legacy_host = HostDiagnostics {
            version: Some("7.1.431.-1".into()),
            ..Default::default()
        };
        let legacy =
            format_diagnostics_report(&client, "Desktop", "Legacy PC", &legacy_host, "", &lines);
        assert!(
            legacy.contains("Version: 7.1.431.-1\n\nStream\n"),
            "{legacy}"
        );
        assert!(!legacy.contains("OS:"), "{legacy}");
        assert!(!legacy.contains("GPU:"), "{legacy}");
        assert!(!legacy.contains("Driver:"), "{legacy}");
    }
}
