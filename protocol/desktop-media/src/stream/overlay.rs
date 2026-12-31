//! The performance overlay's text in its three modes, as Android's `PerformanceOverlay`: Compact's
//! one line behind a health mark, Statistics' stage timings, and Debug's every measurement, each with
//! the host's hardware readings when it sends them. Compact and Statistics speak the chosen
//! language. Debug also keeps the exact English lines for diagnostics and reports.

use nightjar_core::http::{HardwareMetrics, Readings};
use nightjar_desktop_config::performance::Readings as DebugReadings;
use nightjar_policy::overlay::{self as metrics, Health, faster_than_screen, health};
use nightjar_policy::power::{Heat, Meter, Part};
use rubylight_protocol::capture_latency::CaptureLatencyStats;
use std::fmt::Display;

use crate::strings::{en, fill, tr, trf};

/// Whose words a line is made in: the ones on screen, in the chosen language, or English for what
/// is copied into diagnostics and reports. Mark every text given here with `en`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wording {
    Shown,
    English,
}

impl Wording {
    pub(crate) fn word(self, text: &'static str) -> &'static str {
        match self {
            Self::Shown => tr(text),
            Self::English => text,
        }
    }

    pub(crate) fn fill(self, template: &'static str, args: &[&dyn Display]) -> String {
        fill(self.word(template), args)
    }
}

/// One overlay window's measurements; `None` where nothing was measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measures {
    /// Pictures shown on this screen per second.
    pub rendered_fps: Option<f32>,
    pub received_fps: Option<f32>,
    /// The display's refresh rate, which caps the frames it can show.
    pub refresh_hz: Option<f32>,
    /// Video payload received, in Mbit/s.
    pub video_mbps: Option<f32>,
    /// Every video and audio datagram received, FEC parity included, in Mbit/s: the stream's
    /// bandwidth on the wire.
    pub wire_mbps: Option<f32>,
    /// Video frames lost on the way, as measured: what the text says.
    pub loss_percent: Option<f32>,
    /// The loss the mark goes by, `None` while too few frames came to judge it
    /// ([`nightjar_policy::stats::LossWindow`]).
    pub judged_loss_percent: Option<f32>,
    /// Seconds in a row that brought frames and showed none
    /// ([`nightjar_policy::overlay::unshown_ticks`]).
    pub unshown_ticks: u32,
    pub network_ms: Option<f32>,
    pub variance_ms: Option<f32>,
    /// The video header's processing time, the number Artemis and Moonlight show.
    pub host_ms: Option<f32>,
    /// The host timing reports' present to last packet sent: never in `host_ms`.
    pub host_to_network_ms: Option<f32>,
    pub decode_ms: Option<f32>,
    /// Nightjar's own drawing of a frame.
    pub render_ms: Option<f32>,
    /// Frames dropped because the decode queue overflowed: this device's, never in `loss_percent`.
    pub decoder_drops: Option<u64>,
    /// Negotiated video codec short label (e.g. `"HEVC"`, `"AV1"`, `"H.264"`, `"PyroWave"`).
    pub codec: Option<&'static str>,
    /// Chroma subsampling label (e.g. `"4:2:0"`, `"4:4:4"`).
    pub chroma: Option<&'static str>,
    /// Video bit depth (e.g. `8`, `10`).
    pub bit_depth: Option<u8>,
    /// The host's time from a picture's present to the capture holding it, when reported.
    pub capture_ms: Option<f32>,
    /// True when the active decoder is software, false when hardware, `None` when unknown.
    pub decoder_sw: Option<bool>,
}

/// The Compact line: the mark's health and the values after it, empty until one is measured.
#[derive(Clone, Debug, PartialEq)]
pub struct Compact {
    pub health: Health,
    pub text: String,
}

impl Compact {
    /// Returns a copy with device battery percentage and local clock appended when `text` is non-empty.
    #[must_use]
    pub fn with_device_info(&self, battery_percent: Option<u8>, clock: Option<&str>) -> Self {
        if self.text.is_empty() {
            return self.clone();
        }
        let mut text = self.text.clone();
        if let Some(pct) = battery_percent {
            use std::fmt::Write;
            let _ = write!(text, " \u{00b7} {}%", pct.min(100));
        }
        if let Some(clock) = clock.filter(|c| !c.is_empty()) {
            text.push_str(" \u{00b7} ");
            text.push_str(clock);
        }
        Self {
            health: self.health,
            text,
        }
    }
}

impl Default for Compact {
    fn default() -> Self {
        Self {
            health: Health::Unknown,
            text: String::new(),
        }
    }
}

/// "119.9 fps · 8 ms RTT · 0.1% loss": frames shown on this screen, the network round trip and the
/// video frames lost on the way, each once it was measured. The mark judges the shown rate, the
/// only one this device has, against the received rate but at most the display's refresh rate; a
/// stream clearly faster than the display gets "60 Hz screen" after the fps instead of a warning.
pub fn compact(m: &Measures) -> Compact {
    chosen(m, metrics::COMPACT_METRICS, None)
}

/// [`compact`] with the values the player chose (`nightjar_policy::overlay::METRICS`), the host's
/// readings among them where it sends them. While none of the chosen ones is known the frame rate stands
/// in, so the overlay is never an empty mark.
pub fn chosen(m: &Measures, saved: u32, hardware: Option<&HardwareMetrics>) -> Compact {
    let shown = metrics::shown_metrics(saved);
    let line = line(m, shown, hardware);
    if line.text.is_empty() && shown & metrics::METRIC_FPS == 0 {
        return self::line(m, metrics::METRIC_FPS, None);
    }
    line
}

fn line(m: &Measures, shown: u32, hardware: Option<&HardwareMetrics>) -> Compact {
    let has = |metric: u32| shown & metric != 0;
    let mut values = Vec::new();
    if let Some(fps) = m.rendered_fps.filter(|_| has(metrics::METRIC_FPS)) {
        values.push(format!("{fps:.1} fps"));
        if faster_than_screen(m.received_fps, m.refresh_hz) {
            let hz = format!("{:.0}", m.refresh_hz.unwrap_or_default());
            values.push(trf("{} Hz screen", &[&hz]));
        }
    }
    if let Some(ms) = m.decode_ms.filter(|_| has(metrics::METRIC_DECODE)) {
        values.push(trf("{} ms decode", &[&format!("{ms:.1}")]));
    }
    if let Some(mbps) = m.video_mbps.filter(|_| has(metrics::METRIC_BITRATE)) {
        values.push(trf("{} Mbps", &[&format!("{mbps:.1}")]));
    }
    if has(metrics::METRIC_RTT_LOSS) {
        if let Some(ms) = m.network_ms {
            values.push(trf("{} ms RTT", &[&format!("{ms:.0}")]));
        }
        if let Some(loss) = m.loss_percent {
            values.push(trf("{}% loss", &[&format!("{loss:.1}")]));
        }
    }
    if let Some(metrics) = hardware.filter(|_| has(metrics::METRIC_HOST_HW)) {
        values.extend(hardware_token(metrics));
    }
    Compact {
        health: health(
            m.rendered_fps,
            m.received_fps,
            m.refresh_hz,
            m.network_ms,
            m.judged_loss_percent,
            m.decode_ms,
            m.unshown_ticks,
        ),
        text: values.join(" · "),
    }
}

/// "CPU 23% GPU 61% 64°C": the host's readings as one value of Compact, the first GPU's as on Android
/// (`PerformanceHudConfig.compactHardwareToken`).
fn hardware_token(metrics: &HardwareMetrics) -> Option<String> {
    let whole = |readings: &Readings, key: &str| {
        let value = readings.get(key).filter(|v| v.is_finite() && *v >= 0.0)?;
        Some(format!("{value:.0}"))
    };
    let cpu = whole(&metrics.cpu, "cpu_usage_percent").map(|cpu| format!("CPU {cpu}%"));
    let gpu = metrics.gpus.first().and_then(|gpu| {
        let used = whole(&gpu.metrics, "gpu_usage_percent")?;
        Some(match whole(&gpu.metrics, "gpu_temperature_c") {
            Some(heat) => format!("GPU {used}% {heat}°C"),
            None => format!("GPU {used}%"),
        })
    });
    let tokens: Vec<String> = cpu.into_iter().chain(gpu).collect();
    (!tokens.is_empty()).then(|| tokens.join(" "))
}

/// "120 · 8ms · 0%": Compact's values without their labels, behind the same mark, as Android's
/// `PerformanceOverlay.microText`. Whole fps and milliseconds; loss in whole percent, but with one
/// decimal below 1 %, so a little loss never reads as none.
pub fn micro(m: &Measures) -> Compact {
    let mut values = Vec::new();
    if let Some(fps) = m.rendered_fps {
        values.push(format!("{fps:.0}"));
    }
    if let Some(ms) = m.network_ms {
        values.push(format!("{ms:.0}ms"));
    }
    if let Some(loss) = m.loss_percent {
        values.push(if loss > 0.0 && loss < 1.0 {
            format!("{loss:.1}%")
        } else {
            format!("{loss:.0}%")
        });
    }
    Compact {
        health: health(
            m.rendered_fps,
            m.received_fps,
            m.refresh_hz,
            m.network_ms,
            m.judged_loss_percent,
            m.decode_ms,
            m.unshown_ticks,
        ),
        text: values.join(" · "),
    }
}

/// The mark's colour, as Android's `healthColor`.
pub fn health_rgb(health: Health) -> [u8; 3] {
    match health {
        Health::Good => [0x69, 0xdb, 0x7c],
        Health::Fair => [0xff, 0xc8, 0x57],
        Health::Poor => [0xff, 0x6b, 0x6b],
        Health::Unknown => [0x9a, 0xa0, 0xae],
    }
}

/// Debug's "Display wait": the average time a decoded frame spent waiting for its turn and in the
/// present call, which "Present wait" also shows alone. `None` before a frame was measured.
pub(super) fn display_wait_line(total_us: u64, frames: u32) -> Option<String> {
    (frames > 0).then(|| {
        format!(
            "{:.2} ms (its turn and the present wait)",
            total_us as f64 / f64::from(frames) / 1000.0
        )
    })
}

fn value(value: Option<f32>, decimals: usize) -> String {
    value
        .filter(|v| v.is_finite() && *v >= 0.0)
        .map_or_else(|| "—".into(), |v| format!("{v:.decimals$}"))
}

/// A label of Statistics that ends in a colon where it is translated, to tell it apart from the
/// same English word elsewhere ("Host" is also whoever opened a party).
fn label(text: &'static str) -> String {
    tr(text).trim_end_matches([':', ' ']).to_owned()
}

/// Statistics' lines, the stream's first: it is the panel's heading. What is as everybody expects it
/// is left out and stands in Debug: 4:2:0, a decoder in hardware, a screen as fast as the stream. The
/// frame rates, the video payload (and the stream's bandwidth on the wire once measured), the network
/// with its loss, the host's own time ("Host processing": the number Moonlight shows, never the
/// report's present to sent, which stands behind it under its own name) and this device's.
pub fn statistics(stream: &str, m: &Measures) -> Vec<(String, String)> {
    let mut stream = stream.to_owned();
    if let Some(chroma) = m.chroma.filter(|c| !c.is_empty() && *c != "4:2:0") {
        stream.push_str(&format!(" · {}", tr(chroma)));
    }
    if let Some(depth) = m.bit_depth.filter(|&d| d > 0) {
        stream.push_str(" · ");
        stream.push_str(&trf("{}-bit", &[&depth]));
    }
    if faster_than_screen(m.received_fps, m.refresh_hz) {
        let hz = format!("{:.0}", m.refresh_hz.unwrap_or_default());
        stream.push_str(" · ");
        stream.push_str(&trf("{} Hz screen", &[&hz]));
    }
    let mut video = trf("{} Mbps", &[&value(m.video_mbps, 1)]);
    if let Some(wire) = m.wire_mbps {
        video.push_str(" · ");
        video.push_str(&trf("{} on the wire", &[&value(Some(wire), 1)]));
    }
    let mut lines = vec![
        // Never drawn as a label: the value heads the panel.
        ("Stream".into(), stream),
        (
            "fps".into(),
            trf(
                "{0} shown · {1} received",
                &[&value(m.rendered_fps, 1), &value(m.received_fps, 1)],
            ),
        ),
        (tr("Video").to_owned(), video),
        (
            label(en("Network:")),
            trf(
                "{0} ms ±{1} · {2}% loss",
                &[
                    &value(m.network_ms, 0),
                    &value(m.variance_ms, 0),
                    &value(m.loss_percent, 2),
                ],
            ),
        ),
    ];
    // Only a PC that times its frames says it (Sunshine does; Wolf does not): no line of a dash.
    let host = one_unit([
        (m.host_ms, 1, "{}"),
        (m.host_to_network_ms, 1, en("{} incl. send")),
        (m.capture_ms, 1, en("{} capture")),
    ]);
    lines.extend(host.map(|host| (label(en("Host:")), host)));
    let mut client = one_unit([
        (m.decode_ms, 2, en("{} decode")),
        (m.render_ms, 2, en("{} render")),
    ])
    .unwrap_or_else(|| trf("{} decode", &[&trf("{} ms", &[&"—"])]));
    if m.decoder_sw == Some(true) {
        client.push_str(tr(" · software"));
    }
    lines.push((tr("Client").to_owned(), client));
    if let Some(drops) = m.decoder_drops {
        lines.push((
            tr("Decoder drops").to_owned(),
            decoder_drops_line(Wording::Shown, drops),
        ));
    }
    lines
}

/// "3.2 ms · 9.5 incl. send · 2.4 capture": the times that were measured, each with its decimals and
/// its name (`{}` alone for none); the first carries the unit for all. `None` where there is none.
fn one_unit<const N: usize>(times: [(Option<f32>, usize, &'static str); N]) -> Option<String> {
    let mut line = String::new();
    for (ms, decimals, name) in times {
        let Some(ms) = ms.filter(|ms| ms.is_finite() && *ms >= 0.0) else {
            continue;
        };
        let mut ms = format!("{ms:.decimals$}");
        if line.is_empty() {
            ms = trf("{} ms", &[&ms]);
        } else {
            line.push_str(" · ");
        }
        line.push_str(&fill(tr(name), &[&ms]));
    }
    (!line.is_empty()).then_some(line)
}

/// [`Meter::text`] for the screen or for a report.
pub(super) fn battery_words(say: Wording, meter: &Meter) -> Option<String> {
    meter.worded(|part| match part {
        Part::Draw(watts) => say.fill(en("{} W from the battery"), &[&format!("{watts:.1}")]),
        Part::Left(0, minutes) => say.fill(en("{} min left"), &[&minutes]),
        Part::Left(hours, minutes) => say.fill(
            en("{0} h {1} min left"),
            &[&hours, &format!("{minutes:02}")],
        ),
        Part::Percent(percent) => format!("{percent}%"),
        Part::PluggedIn => say.word(en("plugged in")).to_owned(),
    })
}

/// "9.8 W from the battery · 2 h 40 min left · 71% · hot, slowing itself down": what the stream
/// costs this device ([`nightjar_policy::power::Meter::text`]) and what heat does to it. `None`
/// for a PC without a battery that is not hot.
pub(super) fn device_line(say: Wording, battery: Option<String>, heat: Heat) -> Option<String> {
    let heat = match heat {
        Heat::Normal => None,
        Heat::Warm => Some(say.word(en("warm"))),
        Heat::Hot => Some(say.word(en("hot, slowing itself down"))),
    };
    match (battery, heat) {
        (Some(battery), Some(heat)) => Some(format!("{battery} · {heat}")),
        (Some(battery), None) => Some(battery),
        (None, heat) => heat.map(str::to_owned),
    }
}

/// Submission alone cannot support a capture-to-display measurement in Statistics.
pub(super) fn capture_display(latency: CaptureLatencyStats) -> Option<(String, String)> {
    latency
        .display_confirmed
        .then(|| (tr("Capture to display").to_owned(), latency.format_interval()))
}

/// Keep the capture interval, clock uncertainty and p95 together.
pub(super) fn debug_capture_latency(lines: &mut DebugReadings, latency: CaptureLatencyStats) {
    let shown = lines.translate.then(|| {
        let end = if latency.display_confirmed {
            tr("Capture to display")
        } else {
            tr("Capture to submit")
        };
        let p95 = (latency.p95_us + 50) / 100;
        format!(
            "{end} {} · p95 {}.{} ms",
            latency.format_interval(),
            p95 / 10,
            p95 % 10
        )
    });
    lines.push(en("Latency"), latency.format_hud(true), shown);
}

/// "12 frames, the decoder fell behind": frames dropped over a full decode queue, apart from the
/// network's loss.
pub(super) fn decoder_drops_line(say: Wording, drops: u64) -> String {
    let template = if drops == 1 {
        en("{} frame, the decoder fell behind")
    } else {
        en("{} frames, the decoder fell behind")
    };
    say.fill(template, &[&drops])
}

/// The Session page's "Connection": Debug's "Network" line of the last window, on screen.
pub fn connection_line(m: &Measures) -> String {
    network_line(
        Wording::Shown,
        m.network_ms
            .zip(m.variance_ms)
            .map(|(rtt, var)| (rtt.into(), var.into())),
        m.loss_percent.unwrap_or_default().into(),
    )
}

/// "7.6 ms RTT (±1.2), 0.1% frames lost", the round trip and its variance once measured.
pub(super) fn network_line(say: Wording, rtt_ms: Option<(f64, f64)>, loss: f64) -> String {
    let loss = format_args!("{loss:.1}");
    match rtt_ms {
        Some((rtt, var)) => say.fill(
            en("{0} ms RTT (±{1}), {2}% frames lost"),
            &[&format_args!("{rtt:.1}"), &format_args!("{var:.1}"), &loss],
        ),
        None => say.fill(en("{}% frames lost"), &[&loss]),
    }
}

/// "On the wire: 53.0 Mbps with FEC and audio", in Debug once measured; Statistics has the figure
/// beside the video's.
pub(super) fn wire(lines: &mut DebugReadings, m: &Measures) {
    if let Some(mbps) = m.wire_mbps {
        lines.phrase(
            en("On the wire"),
            en("{} Mbps with FEC and audio"),
            &[&value(Some(mbps), 1)],
        );
    }
}

/// Video payload in Mbit/s from the bytes received over `secs`.
pub fn video_mbps(bytes: u64, secs: f64) -> Option<f32> {
    (secs > 0.0).then(|| (bytes as f64 * 8.0 / secs / 1_000_000.0) as f32)
}

fn reading(readings: &Readings, key: &str, decimals: usize) -> String {
    value(readings.get(key).map(|v| v as f32), decimals)
}

/// The host's readings, as Android's `withHardwareMetrics`: the CPU and each GPU's usage,
/// temperature and power in whole numbers in Statistics, with the GPU's name only where there are
/// several; the sample time and each GPU in full in Debug.
pub fn hardware(metrics: &HardwareMetrics) -> Vec<(String, String)> {
    let mut lines = vec![(
        tr("PC CPU").to_owned(),
        format!("{}%", reading(&metrics.cpu, "cpu_usage_percent", 0)),
    )];
    let labels = nightjar_policy::overlay::gpu_labels(metrics.gpus.iter().map(|g| g.name.as_str()));
    for (index, gpu) in metrics.gpus.iter().enumerate() {
        let r = &gpu.metrics;
        let encoder = r
            .get("gpu_encoder_percent")
            .map(|_| reading(r, "gpu_encoder_percent", 0));
        let mut line = format!(
            "{}% · {} °C · {}",
            reading(r, "gpu_usage_percent", 0),
            reading(r, "gpu_temperature_c", 0),
            trf("{} W", &[&reading(r, "gpu_power_w", 0)])
        );
        if let Some(encoder) = &encoder {
            line.push_str(" · ");
            line.push_str(&trf("encoder {}%", &[encoder]));
        }
        let label = if metrics.gpus.len() == 1 {
            tr("PC GPU").to_owned()
        } else {
            labels
                .get(index)
                .filter(|s| !s.is_empty())
                .cloned()
                .unwrap_or_else(|| trf("PC GPU {}", &[&(index + 1)]))
        };
        lines.push((label, line));
    }
    lines
}

pub(super) fn debug_hardware(metrics: &HardwareMetrics, lines: &mut DebugReadings) {
    lines.plain(
        en("PC CPU"),
        format!("{}%", reading(&metrics.cpu, "cpu_usage_percent", 1)),
    );
    lines.phrase(
        en("PC sample"),
        en("{0} ms since Unix epoch · Interval: {1} ms"),
        &[&metrics.sampled_at_unix_ms, &metrics.interval_ms],
    );
    for gpu in &metrics.gpus {
        let r = &gpu.metrics;
        lines.gpu(format!("GPU {}", gpu.id), &gpu.name);
        lines.phrase(
            en("Usage"),
            en("{0}% · GPU clock: {1} MHz · Memory clock: {2} MHz"),
            &[
                &reading(r, "gpu_usage_percent", 1),
                &reading(r, "gpu_clock_mhz", 0),
                &reading(r, "gpu_memory_clock_mhz", 0),
            ],
        );
        if r.get("gpu_encoder_percent").is_some() {
            lines.plain(
                en("Video encoder"),
                format!("{}%", reading(r, "gpu_encoder_percent", 1)),
            );
        }
        lines.phrase(
            en("Temperatures"),
            en("GPU: {0} °C · Hotspot: {1} °C · Memory: {2} °C"),
            &[
                &reading(r, "gpu_temperature_c", 1),
                &reading(r, "gpu_hotspot_temperature_c", 1),
                &reading(r, "gpu_memory_temperature_c", 1),
            ],
        );
        lines.phrase(
            en("Voltage"),
            en("{0} mV · Fan: {1} RPM ({2}%)"),
            &[
                &reading(r, "gpu_voltage_mv", 0),
                &reading(r, "gpu_fan_rpm", 0),
                &reading(r, "gpu_fan_percent", 1),
            ],
        );
        lines.phrase_as(
            en("Power"),
            en("Power consumption"),
            en("GPU: {0} W · Board: {1} W"),
            &[
                &reading(r, "gpu_power_w", 1),
                &reading(r, "gpu_board_power_w", 1),
            ],
        );
        lines.plain(
            "VRAM",
            format!(
                "{} MB ({}%)",
                reading(r, "gpu_vram_used_mb", 0),
                reading(r, "gpu_vram_usage_percent", 1)
            ),
        );
    }
}

/// The load of the PC's video encoder as the overlay's lines say it ("22.5%"), for the Control
/// Center's status row: the busiest GPU's, and `None` where the PC sends none.
pub fn encoder_load(metrics: &HardwareMetrics) -> Option<String> {
    let busiest = metrics
        .gpus
        .iter()
        .filter_map(|gpu| {
            gpu.metrics
                .get("gpu_encoder_percent")
                .map(|load| load as f32)
        })
        .fold(None, |most: Option<f32>, load| {
            Some(most.map_or(load, |most| most.max(load)))
        })?;
    Some(format!("{}%", value(Some(busiest), 1)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::{Lang, with_lang};

    fn reported(add: impl FnOnce(&mut DebugReadings)) -> Vec<(String, String)> {
        let mut lines = DebugReadings::new(Vec::new(), true);
        add(&mut lines);
        lines
            .rows
            .iter()
            .map(|row| {
                let (key, value) = row.report();
                (key.to_owned(), value.to_owned())
            })
            .collect()
    }

    fn hardware(metrics: &HardwareMetrics, debug: bool) -> Vec<(String, String)> {
        if debug {
            reported(|rows| debug_hardware(metrics, rows))
        } else {
            super::hardware(metrics)
        }
    }

    #[test]
    fn compact_with_device_info_appends_battery_and_clock_unless_empty() {
        let base = Compact {
            health: Health::Good,
            text: "119.9 fps \u{00b7} 8 ms".to_owned(),
        };
        assert_eq!(
            base.with_device_info(Some(84), Some("20:15")).text,
            "119.9 fps \u{00b7} 8 ms \u{00b7} 84% \u{00b7} 20:15"
        );
        assert_eq!(
            base.with_device_info(None, Some("20:15")).text,
            "119.9 fps \u{00b7} 8 ms \u{00b7} 20:15"
        );
        assert_eq!(
            base.with_device_info(Some(120), None).text,
            "119.9 fps \u{00b7} 8 ms \u{00b7} 100%"
        );

        let waiting = Compact {
            health: Health::Good,
            text: String::new(),
        };
        assert_eq!(waiting.with_device_info(Some(84), Some("20:15")).text, "");
    }

    #[test]
    fn this_devices_line_has_what_is_known() {
        let battery = || Some("9.8 W from the battery · 71%".to_owned());
        assert_eq!(device_line(Wording::English, None, Heat::Normal), None);
        assert_eq!(
            device_line(Wording::English, battery(), Heat::Normal),
            battery()
        );
        assert_eq!(
            device_line(Wording::English, None, Heat::Warm).unwrap(),
            "warm"
        );
        assert_eq!(
            device_line(Wording::English, battery(), Heat::Hot).unwrap(),
            "9.8 W from the battery · 71% · hot, slowing itself down"
        );
    }

    fn measured() -> Measures {
        Measures {
            rendered_fps: Some(119.94),
            received_fps: Some(120.0),
            refresh_hz: None,
            video_mbps: Some(48.24),
            wire_mbps: None,
            loss_percent: Some(0.12),
            judged_loss_percent: Some(0.12),
            unshown_ticks: 0,
            network_ms: Some(7.6),
            variance_ms: Some(1.2),
            host_ms: Some(3.24),
            host_to_network_ms: None,
            decode_ms: Some(1.234),
            render_ms: Some(0.5),
            decoder_drops: None,
            codec: None,
            chroma: None,
            bit_depth: None,
            capture_ms: None,
            decoder_sw: None,
        }
    }

    #[test]
    fn the_display_wait_is_an_average_over_measured_frames() {
        assert_eq!(display_wait_line(0, 0), None);
        assert_eq!(
            display_wait_line(12_300, 3).as_deref(),
            Some("4.10 ms (its turn and the present wait)")
        );
    }

    #[test]
    fn statistics_surfaces_structured_chroma_depth_hz_capture_and_hw_sw_decoder() {
        let pro = Measures {
            codec: Some("HEVC"),
            chroma: Some("4:4:4"),
            bit_depth: Some(10),
            refresh_hz: Some(144.0),
            capture_ms: Some(2.4),
            decoder_sw: Some(true),
            ..measured()
        };
        let lines = statistics("2560 × 1440 120 fps, HEVC", &pro);
        assert_eq!(
            lines[0],
            (
                "Stream".to_owned(),
                "2560 × 1440 120 fps, HEVC · 4:4:4 · 10-bit".to_owned()
            )
        );
        assert!(
            lines
                .iter()
                .any(|(k, v)| k == "Host" && v == "3.2 ms · 2.4 capture"),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|(k, v)| k == "Client" && v.ends_with(" · software")),
            "{lines:?}"
        );
        let hw = statistics(
            "2560 × 1440 120 fps, HEVC",
            &Measures {
                decoder_sw: Some(false),
                ..pro
            },
        );
        assert!(
            hw.iter()
                .any(|(k, v)| k == "Client" && v == "1.23 ms decode · 0.50 render"),
            "the usual case needs no word: {hw:?}"
        );
        // 4:2:0 says nothing new; a stream faster than the screen does.
        let slow_screen = statistics(
            "2560 × 1440 120 fps, HEVC",
            &Measures {
                chroma: Some("4:2:0"),
                refresh_hz: Some(60.0),
                ..pro
            },
        );
        assert_eq!(
            slow_screen[0].1,
            "2560 × 1440 120 fps, HEVC · 10-bit · 60 Hz screen"
        );
    }

    #[test]
    fn debug_keeps_capture_endpoint_p95_and_conservative_bound() {
        let stats = CaptureLatencyStats {
            display_confirmed: true,
            median_us: 14_250,
            p95_us: 16_800,
            uncertainty_us: 1_001,
            eligible: 120,
            displayed: 120,
        };
        assert_eq!(
            reported(|rows| debug_capture_latency(rows, stats))[0],
            (
                "Latency".to_owned(),
                "14.3 ms (±1.1 ms) · p95 16.8 ms capture to display".to_owned()
            )
        );
        assert_eq!(
            capture_display(stats),
            Some(("Capture to display".into(), "14.3 ms (±1.1 ms)".into()))
        );
        let submit = CaptureLatencyStats {
            display_confirmed: false,
            displayed: 0,
            ..stats
        };
        assert_eq!(capture_display(submit), None);
        assert_eq!(
            reported(|rows| debug_capture_latency(rows, submit))[0],
            (
                "Latency".to_owned(),
                "14.3 ms (±1.1 ms) · p95 16.8 ms capture to submit".to_owned()
            )
        );
    }

    // Regression (nightjar#80): a decoder that fell behind showed its queue drops as network loss.
    #[test]
    fn decoder_drops_get_their_own_line_not_the_loss() {
        let lines = statistics(
            "s",
            &Measures {
                decoder_drops: Some(5),
                ..measured()
            },
        );
        assert_eq!(
            lines.last().unwrap(),
            &(
                "Decoder drops".to_string(),
                "5 frames, the decoder fell behind".to_string()
            )
        );
        assert!(lines.iter().any(|(_, v)| v.ends_with("0.12% loss")));
        assert_eq!(
            decoder_drops_line(Wording::English, 1),
            "1 frame, the decoder fell behind"
        );
        assert!(
            !statistics("s", &measured())
                .iter()
                .any(|(k, _)| k == "Decoder drops")
        );
    }

    #[test]
    fn compact_shows_the_values_the_player_chose() {
        use nightjar_policy::overlay::{
            METRIC_BITRATE, METRIC_DECODE, METRIC_FPS, METRIC_HOST_HW, METRIC_RTT_LOSS, METRICS,
        };
        let m = Measures {
            rendered_fps: Some(119.94),
            received_fps: Some(120.0),
            refresh_hz: Some(120.0),
            video_mbps: Some(45.04),
            network_ms: Some(8.0),
            loss_percent: Some(0.1),
            decode_ms: Some(4.62),
            ..Measures::default()
        };
        let pc = HardwareMetrics::parse(
            r#"{"version":1,"sampled_at_unix_ms":1,"interval_ms":1000,"cpu":{"cpu_usage_percent":23.4},
            "gpus":[{"id":0,"name":"GPU","metrics":{"gpu_usage_percent":61,"gpu_temperature_c":64.2}}]}"#,
        )
        .unwrap();
        let line = |chosen_metrics| chosen(&m, chosen_metrics, Some(&pc)).text;
        assert_eq!(
            line(METRICS.iter().sum()),
            "119.9 fps · 4.6 ms decode · 45.0 Mbps · 8 ms RTT · 0.1% loss · CPU 23% GPU 61% 64°C"
        );
        assert_eq!(line(METRIC_FPS), "119.9 fps");
        assert_eq!(
            line(METRIC_DECODE | METRIC_BITRATE),
            "4.6 ms decode · 45.0 Mbps"
        );
        assert_eq!(line(METRIC_RTT_LOSS), "8 ms RTT · 0.1% loss");
        assert_eq!(line(METRIC_HOST_HW), "CPU 23% GPU 61% 64°C");
        assert_eq!(
            compact(&m).text,
            "119.9 fps · 8 ms RTT · 0.1% loss",
            "a new install's"
        );
        assert_eq!(
            chosen(&m, METRIC_HOST_HW, None).text,
            "119.9 fps",
            "a PC that sends no readings"
        );
        assert_eq!(chosen(&m, METRIC_FPS, None).health, compact(&m).health);
    }

    #[test]
    fn micro_is_compacts_numbers_without_their_labels() {
        let m = Measures {
            rendered_fps: Some(119.94),
            received_fps: Some(120.0),
            network_ms: Some(8.0),
            loss_percent: Some(0.0),
            judged_loss_percent: Some(0.0),
            decode_ms: Some(4.6),
            ..Measures::default()
        };
        assert_eq!(
            micro(&m),
            Compact {
                health: Health::Good,
                text: "120 · 8ms · 0%".into()
            }
        );
        let little = Measures {
            loss_percent: Some(0.4),
            judged_loss_percent: Some(0.4),
            ..m
        };
        assert_eq!(
            micro(&little).text,
            "120 · 8ms · 0.4%",
            "a little loss never reads as none"
        );
        let lossy = Measures {
            loss_percent: Some(2.4),
            judged_loss_percent: Some(2.4),
            ..m
        };
        assert_eq!(
            (micro(&lossy).text.as_str(), micro(&lossy).health),
            ("120 · 8ms · 2%", Health::Fair)
        );
        assert_eq!(micro(&Measures::default()), Compact::default());
    }

    #[test]
    fn a_loss_of_too_few_frames_to_judge_shows_but_does_not_mark() {
        // A still picture, two frames a second, one of them lost.
        let still = Measures {
            rendered_fps: Some(1.0),
            received_fps: Some(1.0),
            loss_percent: Some(66.7),
            judged_loss_percent: None,
            ..measured()
        };
        assert_eq!(
            compact(&still),
            Compact {
                health: Health::Good,
                text: "1.0 fps · 8 ms RTT · 66.7% loss".into()
            }
        );
        assert_eq!(micro(&still).health, Health::Good);
        let judged = Measures {
            judged_loss_percent: Some(66.7),
            ..still
        };
        assert_eq!(compact(&judged).health, Health::Poor);
        // Frames that come and are not shown, second after second.
        let stuck = Measures {
            rendered_fps: Some(0.0),
            unshown_ticks: 3,
            ..still
        };
        assert_eq!(compact(&stuck).health, Health::Poor);
        assert_eq!(micro(&stuck).health, Health::Poor);
    }

    #[test]
    fn compact_shows_what_was_measured_behind_the_health_mark() {
        let line = compact(&measured());
        assert_eq!(
            line,
            Compact {
                health: Health::Good,
                text: "119.9 fps · 8 ms RTT · 0.1% loss".into()
            }
        );
        assert_eq!(
            compact(&Measures::default()),
            Compact::default(),
            "nothing measured: waiting, grey"
        );
        let early = compact(&Measures {
            network_ms: Some(45.0),
            ..Default::default()
        });
        assert_eq!(
            (early.health, early.text.as_str()),
            (Health::Fair, "45 ms RTT")
        );
        let lossy = compact(&Measures {
            loss_percent: Some(6.0),
            judged_loss_percent: Some(6.0),
            ..measured()
        });
        assert_eq!(lossy.health, Health::Poor);
        assert_eq!(health_rgb(Health::Fair), [0xff, 0xc8, 0x57]);
        assert_eq!(health_rgb(Health::Unknown), [0x9a, 0xa0, 0xae]);
    }

    // Regression: a 60 Hz screen streaming 120 fps showed an amber mark for a healthy stream.
    #[test]
    fn a_stream_faster_than_the_screen_says_the_screen_rate_instead_of_a_warning() {
        let fast = compact(&Measures {
            rendered_fps: Some(60.0),
            refresh_hz: Some(60.0),
            ..measured()
        });
        assert_eq!(
            fast,
            Compact {
                health: Health::Good,
                text: "60.0 fps · 60 Hz screen · 8 ms RTT · 0.1% loss".into()
            }
        );
        let unknown = compact(&Measures {
            rendered_fps: Some(60.0),
            ..measured()
        });
        assert_eq!(
            (unknown.health, unknown.text.as_str()),
            (Health::Poor, "60.0 fps · 8 ms RTT · 0.1% loss")
        );
        // A real fault on a screen as fast as the stream: no hint, still red.
        let fault = compact(&Measures {
            rendered_fps: Some(40.0),
            received_fps: Some(60.0),
            refresh_hz: Some(60.0),
            ..measured()
        });
        assert_eq!(
            (fault.health, fault.text.as_str()),
            (Health::Poor, "40.0 fps · 8 ms RTT · 0.1% loss")
        );
        let matched = compact(&Measures {
            rendered_fps: Some(59.94),
            received_fps: Some(60.0),
            refresh_hz: Some(59.94),
            ..measured()
        });
        assert_eq!(
            (matched.health, matched.text.as_str()),
            (Health::Good, "59.9 fps · 8 ms RTT · 0.1% loss")
        );
    }

    #[test]
    fn statistics_are_six_lines_with_host_to_network_apart() {
        let lines = statistics("1920 × 1080 120 fps, HEVC", &measured());
        let values: Vec<&str> = lines.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(
            values,
            [
                "1920 × 1080 120 fps, HEVC",
                "119.9 shown · 120.0 received",
                "48.2 Mbps",
                "8 ms ±1 · 0.12% loss",
                "3.2 ms",
                "1.23 ms decode · 0.50 render",
            ]
        );
        let reported = statistics(
            "s",
            &Measures {
                host_to_network_ms: Some(9.5),
                ..measured()
            },
        );
        assert!(
            !reported.iter().any(|(label, _)| label == "Latency"),
            "{reported:?}"
        );
        assert_eq!(
            reported[4],
            ("Host".to_owned(), "3.2 ms · 9.5 incl. send".to_owned()),
            "the report never replaces the host's processing time"
        );
        let only_reported = statistics(
            "s",
            &Measures {
                host_ms: None,
                host_to_network_ms: Some(9.5),
                ..measured()
            },
        );
        assert_eq!(
            only_reported[4].1, "9.5 ms incl. send",
            "it keeps its name where it stands alone"
        );
        let empty = statistics("s", &Measures::default());
        assert_eq!(empty[0].1, "s");
        assert_eq!(empty[3].1, "— ms ±— · —% loss");
        // A PC that sends no frame timing (Wolf) gets no Host line of a dash.
        assert!(empty.iter().all(|(label, _)| label != "Host"));
        assert_eq!(empty.len(), 5);
    }

    #[test]
    fn the_bandwidth_on_the_wire_follows_the_video_payload() {
        let lines = statistics(
            "s",
            &Measures {
                wire_mbps: Some(53.04),
                ..measured()
            },
        );
        assert_eq!(
            lines[2],
            (
                "Video".to_owned(),
                "48.2 Mbps · 53.0 on the wire".to_owned()
            )
        );
        assert_eq!(lines[3].0, "Network");
        assert_eq!(lines.len(), 6);
    }

    #[test]
    fn video_payload_is_bits_over_the_window() {
        assert_eq!(video_mbps(6_250_000, 1.0), Some(50.0));
        assert_eq!(video_mbps(6_250_000, 2.0), Some(25.0));
        assert_eq!(video_mbps(1, 0.0), None);
    }

    #[test]
    fn debug_gpu_watts_use_a_consumption_label_and_keep_the_report_key() {
        let sample = HardwareMetrics::parse(
            r#"{"version":1,"sampled_at_unix_ms":1,"interval_ms":1000,"cpu":{},
            "gpus":[{"id":0,"name":"GPU","metrics":{"gpu_power_w":12.5,"gpu_board_power_w":20}}]}"#,
        )
        .unwrap();
        with_lang(Lang::De, || {
            let mut debug = DebugReadings::new(Vec::new(), true);
            debug_hardware(&sample, &mut debug);
            let power = debug.rows.iter().find(|r| r.report().0 == "Power").unwrap();
            assert_eq!(power.report().1, "GPU: 12.5 W · Board: 20.0 W");
            assert_eq!(power.shown().0, "Leistungsaufnahme");
            assert!(power.shown().1.contains("12.5 W"));
        });
    }

    #[test]
    fn hardware_lines_follow_android_in_both_modes() {
        let sample = HardwareMetrics::parse(r#"{"version":1,"sampled_at_unix_ms":1791712800000,"interval_ms":1000,
            "cpu":{"cpu_usage_percent":41.6},
            "gpus":[{"id":0,"name":"","metrics":{"gpu_usage_percent":0,"gpu_temperature_c":61.5,"gpu_clock_mhz":2400}}]}"#).unwrap();
        assert_eq!(
            hardware(&sample, false),
            [
                ("PC CPU".to_owned(), "42%".to_owned()),
                ("PC GPU".to_owned(), "0% · 62 °C · — W".to_owned()),
            ]
        );
        assert_eq!(hardware(&sample, true)[0].1, "41.6%");
        let mut named = sample.clone();
        named.gpus[0].name = "AMD Radeon(TM) 780M Graphics".into();
        named.gpus[0].id = -2147388038;
        assert_eq!(hardware(&named, false)[1].0, "PC GPU", "the only one");
        assert_eq!(hardware(&named, true)[2].0, "GPU -2147388038");
        named.gpus.push(sample.gpus[0].clone());
        let two = hardware(&named, false);
        assert_eq!(
            (two[1].0.as_str(), two[2].0.as_str()),
            ("Radeon 780M", "PC GPU 2")
        );
        let debug = hardware(&sample, true);
        assert_eq!(
            debug[1].1,
            "1791712800000 ms since Unix epoch · Interval: 1000 ms"
        );
        assert_eq!(debug[2], ("GPU 0".to_owned(), "Unnamed GPU".to_owned()));
        assert_eq!(
            debug[3].1,
            "0.0% · GPU clock: 2400 MHz · Memory clock: — MHz"
        );
        assert_eq!(debug.len(), 8);
        let encoding = HardwareMetrics::parse(r#"{"version":1,"sampled_at_unix_ms":1,"interval_ms":1000,"cpu":{},
            "gpus":[{"id":-5,"name":"NVIDIA","metrics":{"gpu_usage_percent":60,"gpu_encoder_percent":22.5}}]}"#).unwrap();
        assert_eq!(
            hardware(&encoding, false)[1].1,
            "60% · — °C · — W · encoder 22%"
        );
        let debug = hardware(&encoding, true);
        assert_eq!(debug[4], ("Video encoder".to_owned(), "22.5%".to_owned()));
        assert_eq!(debug.len(), 9);
    }

    /// The Control Center's status row says what the overlay's line says, and nothing for a PC
    /// that sends no encoder load.
    #[test]
    fn the_encoder_load_reads_as_the_overlay_says_it() {
        let silent = HardwareMetrics::parse(
            r#"{"version":1,"sampled_at_unix_ms":1,"interval_ms":1000,"cpu":{},
            "gpus":[{"id":0,"name":"","metrics":{"gpu_usage_percent":10}}]}"#,
        )
        .unwrap();
        assert_eq!(encoder_load(&silent), None);
        let encoding = HardwareMetrics::parse(r#"{"version":1,"sampled_at_unix_ms":1,"interval_ms":1000,"cpu":{},
            "gpus":[{"id":0,"name":"","metrics":{"gpu_encoder_percent":0}},{"id":1,"name":"","metrics":{"gpu_encoder_percent":22.5}}]}"#).unwrap();
        assert_eq!(encoder_load(&encoding).as_deref(), Some("22.5%"));
        assert_eq!(
            hardware(&encoding, true)
                .iter()
                .filter(|(key, _)| key == "Video encoder")
                .map(|(_, load)| load.as_str())
                .collect::<Vec<_>>(),
            ["0.0%", "22.5%"]
        );
    }

    fn everything() -> Measures {
        Measures {
            rendered_fps: Some(60.0),
            received_fps: Some(120.0),
            refresh_hz: Some(60.0),
            wire_mbps: Some(53.04),
            host_to_network_ms: Some(9.5),
            capture_ms: Some(2.4),
            decoder_sw: Some(true),
            decoder_drops: Some(5),
            chroma: Some("4:4:4 (packed)"),
            bit_depth: Some(10),
            ..measured()
        }
    }

    fn texts(lines: &[(String, String)]) -> Vec<String> {
        lines.iter().map(|(k, v)| format!("{k}: {v}")).collect()
    }

    #[test]
    fn english_compact_and_statistics_read_as_before() {
        assert_eq!(
            compact(&everything()).text,
            "60.0 fps · 60 Hz screen · 8 ms RTT · 0.1% loss"
        );
        assert_eq!(
            texts(&statistics("s", &everything())),
            [
                "Stream: s · 4:4:4 (packed) · 10-bit · 60 Hz screen",
                "fps: 60.0 shown · 120.0 received",
                "Video: 48.2 Mbps · 53.0 on the wire",
                "Network: 8 ms ±1 · 0.12% loss",
                "Host: 3.2 ms · 9.5 incl. send · 2.4 capture",
                "Client: 1.23 ms decode · 0.50 render · software",
                "Decoder drops: 5 frames, the decoder fell behind",
            ]
        );
    }

    #[test]
    fn compact_and_statistics_speak_german() {
        with_lang(Lang::De, || {
            assert_eq!(
                compact(&everything()).text,
                "60.0 fps · 60-Hz-Bildschirm · 8 ms RTT · 0.1 % Verlust"
            );
            assert_eq!(
                texts(&statistics("s", &everything())),
                [
                    "Stream: s · 4:4:4 (gepackt) · 10-Bit · 60-Hz-Bildschirm",
                    "fps: 60.0 gezeigt · 120.0 empfangen",
                    "Video: 48.2 Mbit/s · 53.0 auf der Leitung",
                    "Netzwerk: 8 ms ±1 · 0.12 % Verlust",
                    "Host: 3.2 ms · 9.5 mit Senden · 2.4 Aufnahme",
                    "Client: 1.23 ms Dekodierung · 0.50 Rendern · Software",
                    "Decoder-Verluste: 5 Bilder, der Decoder kam nicht hinterher",
                ]
            );
            assert_eq!(
                device_line(Wording::Shown, None, Heat::Hot).as_deref(),
                Some("heiß, bremst sich selbst")
            );
        });
    }

    #[test]
    fn what_is_copied_into_reports_stays_english() {
        let sample = HardwareMetrics::parse(
            r#"{"version":1,"sampled_at_unix_ms":1,"interval_ms":1000,"cpu":{},"gpus":[]}"#,
        )
        .unwrap();
        with_lang(Lang::De, || {
            assert_eq!(
                decoder_drops_line(Wording::English, 5),
                "5 frames, the decoder fell behind"
            );
            assert_eq!(
                device_line(Wording::English, None, Heat::Warm).as_deref(),
                Some("warm")
            );
            assert_eq!(
                network_line(Wording::English, Some((7.6, 1.2)), 0.12),
                "7.6 ms RTT (±1.2), 0.1% frames lost"
            );
            assert_eq!(
                connection_line(&measured()),
                "7.6 ms RTT (±1.2), 0.1 % Bilder verloren"
            );
            assert_eq!(hardware(&sample, true)[0].0, "PC CPU");
            assert_eq!(
                reported(|rows| wire(rows, &everything()))[0].0,
                "On the wire"
            );
            assert_eq!(hardware(&sample, false)[0].0, "PC-CPU");
        });
    }
}
