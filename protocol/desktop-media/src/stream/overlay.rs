//! The performance overlay's text in its three modes, as Android's `PerformanceOverlay`: Compact's
//! one line behind a health mark, Statistics' six lines, and Debug's every measurement, each with
//! the host's hardware readings when it sends them. The labels stay English, as the rest of the
//! overlay.

use nightjar_core::http::{HardwareMetrics, Readings};
use nightjar_policy::overlay::{faster_than_screen, health, Health};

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
    pub loss_percent: Option<f32>,
    pub network_ms: Option<f32>,
    pub variance_ms: Option<f32>,
    /// The video header's processing time, the number Artemis and Moonlight show.
    pub host_ms: Option<f32>,
    /// The host timing reports' present to last packet sent: never in `host_ms`.
    pub host_to_network_ms: Option<f32>,
    pub decode_ms: Option<f32>,
    pub render_ms: Option<f32>,
    /// Frames dropped because the decode queue overflowed: this device's, never in `loss_percent`.
    pub decoder_drops: Option<u64>,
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
        Self { health: self.health, text }
    }
}

/// Device battery percentage sampled at most once every 15 seconds for the compact overlay.
pub fn battery_percent() -> Option<u8> {
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    type CachedBattery = Option<(Instant, Option<u8>)>;

    static CACHE: OnceLock<Mutex<CachedBattery>> = OnceLock::new();
    const REFRESH_INTERVAL: Duration = Duration::from_secs(15);

    let now = Instant::now();
    let cache = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    let stale = guard.is_none_or(|(at, _)| now.duration_since(at) >= REFRESH_INTERVAL);
    if stale {
        let sampled = sample_battery_percent();
        *guard = Some((now, sampled));
        return sampled;
    }
    guard.expect("populated above").1
}

fn sample_battery_percent() -> Option<u8> {
    #[cfg(windows)]
    {
        use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
        let mut status = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut status) }.is_ok()
            && (status.BatteryFlag & 128) == 0
            && status.BatteryFlag != 255
            && status.BatteryLifePercent <= 100
        {
            return Some(status.BatteryLifePercent);
        }
        None
    }
    #[cfg(target_os = "linux")]
    {
        read_linux_battery_sysfs(std::path::Path::new("/sys/class/power_supply"))
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
fn read_linux_battery_sysfs(root: &std::path::Path) -> Option<u8> {
    let entries = std::fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        let Ok(kind) = std::fs::read_to_string(dir.join("type")) else { continue };
        if kind.trim() != "Battery" {
            continue;
        }
        let Ok(capacity) = std::fs::read_to_string(dir.join("capacity")) else { continue };
        if let Ok(pct) = capacity.trim().parse::<u8>()
            && pct <= 100
        {
            return Some(pct);
        }
    }
    None
}

impl Default for Compact {
    fn default() -> Self {
        Self { health: Health::Unknown, text: String::new() }
    }
}

/// "119.9 FPS · 8 ms RTT · 0.1% loss": frames shown on this screen, the network round trip and the
/// video frames lost on the way, each once it was measured. The mark judges the shown rate, the
/// only one this device has, against the received rate but at most the display's refresh rate; a
/// stream clearly faster than the display gets "60 Hz screen" after the FPS instead of a warning.
pub fn compact(m: &Measures) -> Compact {
    let mut values = Vec::new();
    if let Some(fps) = m.rendered_fps {
        values.push(format!("{fps:.1} FPS"));
        if faster_than_screen(m.received_fps, m.refresh_hz) {
            values.push(format!("{:.0} Hz screen", m.refresh_hz.unwrap_or_default()));
        }
    }
    if let Some(ms) = m.network_ms {
        values.push(format!("{ms:.0} ms RTT"));
    }
    if let Some(loss) = m.loss_percent {
        values.push(format!("{loss:.1}% loss"));
    }
    Compact {
        health: health(m.rendered_fps, m.received_fps, m.refresh_hz, m.network_ms, m.loss_percent, m.decode_ms),
        text: values.join(" · "),
    }
}

/// "120 · 8ms · 0%": Compact's values without their labels, behind the same mark, as Android's
/// `PerformanceOverlay.microText`. Whole FPS and milliseconds; loss in whole percent, but with one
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
        values.push(if loss > 0.0 && loss < 1.0 { format!("{loss:.1}%") } else { format!("{loss:.0}%") });
    }
    Compact {
        health: health(m.rendered_fps, m.received_fps, m.refresh_hz, m.network_ms, m.loss_percent, m.decode_ms),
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

fn value(value: Option<f32>, decimals: usize) -> String {
    value.filter(|v| v.is_finite() && *v >= 0.0).map_or_else(|| "—".into(), |v| format!("{v:.decimals$}"))
}

/// Android's six statistics lines: the stream (ending with the received frame rate once measured,
/// as Moonlight and Artemis show the stream's rate on their first line), frame rates, video payload and loss (and the bandwidth on
/// the wire once measured), the network, the host (and its present to sent once reported, under
/// its own label) and this device.
pub fn statistics(stream: &str, m: &Measures) -> Vec<(String, String)> {
    let stream = match m.received_fps.filter(|fps| fps.is_finite() && *fps > 0.0) {
        Some(fps) => format!("{stream} · {fps:.2} FPS"),
        None => stream.to_owned(),
    };
    let mut lines = vec![
        ("Stream".into(), stream),
        ("Frames".into(), format!("{} rendered · {} received FPS", value(m.rendered_fps, 1), value(m.received_fps, 1))),
        ("Video".into(), format!("{} Mbps payload · {}% loss", value(m.video_mbps, 1), value(m.loss_percent, 2))),
    ];
    lines.extend(wire(m));
    lines.push(("Network".into(), format!("{} ms RTT (±{} ms)", value(m.network_ms, 0), value(m.variance_ms, 0))));
    lines.push(("Host processing".into(), format!("{} ms", value(m.host_ms, 1))));
    if m.host_to_network_ms.is_some() {
        lines.push(("Host incl. send".into(), format!("{} ms", value(m.host_to_network_ms, 1))));
    }
    lines.push(("Client".into(), format!("{} ms decode · {} ms render", value(m.decode_ms, 2), value(m.render_ms, 2))));
    if let Some(drops) = m.decoder_drops {
        lines.push(("Decoder drops".into(), decoder_drops_line(drops)));
    }
    lines
}

/// "12 frames, the decoder fell behind": frames dropped over a full decode queue, apart from the
/// network's loss.
pub fn decoder_drops_line(drops: u64) -> String {
    format!("{drops} frame{}, the decoder fell behind", if drops == 1 { "" } else { "s" })
}

/// "On the wire: 53.0 Mbps with FEC and audio", in Statistics and Debug once measured.
pub fn wire(m: &Measures) -> Option<(String, String)> {
    m.wire_mbps.map(|mbps| ("On the wire".into(), format!("{} Mbps with FEC and audio", value(Some(mbps), 1))))
}

/// Video payload in Mbit/s from the bytes received over `secs`.
pub fn video_mbps(bytes: u64, secs: f64) -> Option<f32> {
    (secs > 0.0).then(|| (bytes as f64 * 8.0 / secs / 1_000_000.0) as f32)
}

fn reading(readings: &Readings, key: &str, decimals: usize) -> String {
    value(readings.get(key).map(|v| v as f32), decimals)
}

/// The host's readings, as Android's `withHardwareMetrics`: the CPU and each GPU's usage,
/// temperature and power in Statistics; the sample time and each GPU in full in Debug.
pub fn hardware(metrics: &HardwareMetrics, debug: bool) -> Vec<(String, String)> {
    let mut lines = vec![("PC CPU".into(), format!("{}%", reading(&metrics.cpu, "cpu_usage_percent", 1)))];
    if debug {
        lines.push(("PC sample".into(), format!("{} ms since Unix epoch · Interval: {} ms", metrics.sampled_at_unix_ms, metrics.interval_ms)));
    }
    for gpu in &metrics.gpus {
        let r = &gpu.metrics;
        // The encoder load is left out where the host sends none, as older hosts do.
        let encoder = r.get("gpu_encoder_percent").map(|_| reading(r, "gpu_encoder_percent", 1));
        if !debug {
            let mut line = format!("{}% · {} °C · {} W",
                reading(r, "gpu_usage_percent", 1), reading(r, "gpu_temperature_c", 1), reading(r, "gpu_power_w", 1));
            if let Some(encoder) = &encoder {
                line.push_str(&format!(" · Encoder {encoder}%"));
            }
            lines.push((format!("PC GPU {}", gpu.id), line));
            continue;
        }
        lines.push((format!("GPU {}", gpu.id), if gpu.name.is_empty() { "Unnamed GPU".into() } else { gpu.name.clone() }));
        lines.push(("Usage".into(), format!("{}% · GPU clock: {} MHz · Memory clock: {} MHz",
            reading(r, "gpu_usage_percent", 1), reading(r, "gpu_clock_mhz", 0), reading(r, "gpu_memory_clock_mhz", 0))));
        if let Some(encoder) = encoder {
            lines.push(("Video encoder".into(), format!("{encoder}%")));
        }
        lines.push(("Temperatures".into(), format!("GPU: {} °C · Hotspot: {} °C · Memory: {} °C",
            reading(r, "gpu_temperature_c", 1), reading(r, "gpu_hotspot_temperature_c", 1), reading(r, "gpu_memory_temperature_c", 1))));
        lines.push(("Voltage".into(), format!("{} mV · Fan: {} RPM ({}%)",
            reading(r, "gpu_voltage_mv", 0), reading(r, "gpu_fan_rpm", 0), reading(r, "gpu_fan_percent", 1))));
        lines.push(("Power".into(), format!("GPU: {} W · Board: {} W", reading(r, "gpu_power_w", 1), reading(r, "gpu_board_power_w", 1))));
        lines.push(("VRAM".into(), format!("{} MB ({}%)", reading(r, "gpu_vram_used_mb", 0), reading(r, "gpu_vram_usage_percent", 1))));
    }
    lines
}

/// The load of the PC's video encoder as the overlay's lines say it ("22.5%"), for the Control
/// Center's status row: the busiest GPU's, and `None` where the PC sends none.
pub fn encoder_load(metrics: &HardwareMetrics) -> Option<String> {
    let busiest = metrics
        .gpus
        .iter()
        .filter_map(|gpu| gpu.metrics.get("gpu_encoder_percent").map(|load| load as f32))
        .fold(None, |most: Option<f32>, load| Some(most.map_or(load, |most| most.max(load))))?;
    Some(format!("{}%", value(Some(busiest), 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_with_device_info_appends_battery_and_clock_unless_empty() {
        let base = Compact { health: Health::Good, text: "119.9 FPS \u{00b7} 8 ms".to_owned() };
        assert_eq!(base.with_device_info(Some(84), Some("20:15")).text, "119.9 FPS \u{00b7} 8 ms \u{00b7} 84% \u{00b7} 20:15");
        assert_eq!(base.with_device_info(None, Some("20:15")).text, "119.9 FPS \u{00b7} 8 ms \u{00b7} 20:15");
        assert_eq!(base.with_device_info(Some(120), None).text, "119.9 FPS \u{00b7} 8 ms \u{00b7} 100%");

        let waiting = Compact { health: Health::Good, text: String::new() };
        assert_eq!(waiting.with_device_info(Some(84), Some("20:15")).text, "");

        let dir = std::env::temp_dir().join(format!("nightjar_bat_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("BAT0")).unwrap();
        std::fs::write(dir.join("BAT0/type"), "Battery\n").unwrap();
        std::fs::write(dir.join("BAT0/capacity"), "73\n").unwrap();
        assert_eq!(read_linux_battery_sysfs(&dir), Some(73));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn measured() -> Measures {
        Measures {
            rendered_fps: Some(119.94),
            received_fps: Some(120.0),
            refresh_hz: None,
            video_mbps: Some(48.24),
            wire_mbps: None,
            loss_percent: Some(0.12),
            network_ms: Some(7.6),
            variance_ms: Some(1.2),
            host_ms: Some(3.24),
            host_to_network_ms: None,
            decode_ms: Some(1.234),
            render_ms: Some(0.5),
            decoder_drops: None,
        }
    }

    // Regression (nightjar#80): a decoder that fell behind showed its queue drops as network loss.
    #[test]
    fn decoder_drops_get_their_own_line_not_the_loss() {
        let lines = statistics("s", &Measures { decoder_drops: Some(5), ..measured() });
        assert_eq!(lines.last().unwrap(), &("Decoder drops".to_string(), "5 frames, the decoder fell behind".to_string()));
        assert!(lines.iter().any(|(_, v)| v.ends_with("0.12% loss")));
        assert_eq!(decoder_drops_line(1), "1 frame, the decoder fell behind");
        assert!(!statistics("s", &measured()).iter().any(|(k, _)| k == "Decoder drops"));
    }

    #[test]
    fn micro_is_compacts_numbers_without_their_labels() {
        let m = Measures { rendered_fps: Some(119.94), received_fps: Some(120.0), network_ms: Some(8.0), loss_percent: Some(0.0), decode_ms: Some(4.6), ..Measures::default() };
        assert_eq!(micro(&m), Compact { health: Health::Good, text: "120 · 8ms · 0%".into() });
        let little = Measures { loss_percent: Some(0.4), ..m };
        assert_eq!(micro(&little).text, "120 · 8ms · 0.4%", "a little loss never reads as none");
        let lossy = Measures { loss_percent: Some(2.4), ..m };
        assert_eq!((micro(&lossy).text.as_str(), micro(&lossy).health), ("120 · 8ms · 2%", Health::Fair));
        assert_eq!(micro(&Measures::default()), Compact::default());
    }

    #[test]
    fn compact_shows_what_was_measured_behind_the_health_mark() {
        let line = compact(&measured());
        assert_eq!(line, Compact { health: Health::Good, text: "119.9 FPS · 8 ms RTT · 0.1% loss".into() });
        assert_eq!(compact(&Measures::default()), Compact::default(), "nothing measured: waiting, grey");
        let early = compact(&Measures { network_ms: Some(45.0), ..Default::default() });
        assert_eq!((early.health, early.text.as_str()), (Health::Fair, "45 ms RTT"));
        let lossy = compact(&Measures { loss_percent: Some(6.0), ..measured() });
        assert_eq!(lossy.health, Health::Poor);
        assert_eq!(health_rgb(Health::Fair), [0xff, 0xc8, 0x57]);
        assert_eq!(health_rgb(Health::Unknown), [0x9a, 0xa0, 0xae]);
    }

    // Regression: a 60 Hz screen streaming 120 fps showed an amber mark for a healthy stream.
    #[test]
    fn a_stream_faster_than_the_screen_says_the_screen_rate_instead_of_a_warning() {
        let fast = compact(&Measures { rendered_fps: Some(60.0), refresh_hz: Some(60.0), ..measured() });
        assert_eq!(fast, Compact { health: Health::Good, text: "60.0 FPS · 60 Hz screen · 8 ms RTT · 0.1% loss".into() });
        let unknown = compact(&Measures { rendered_fps: Some(60.0), ..measured() });
        assert_eq!((unknown.health, unknown.text.as_str()), (Health::Poor, "60.0 FPS · 8 ms RTT · 0.1% loss"));
        // A real fault on a screen as fast as the stream: no hint, still red.
        let fault = compact(&Measures { rendered_fps: Some(40.0), received_fps: Some(60.0), refresh_hz: Some(60.0), ..measured() });
        assert_eq!((fault.health, fault.text.as_str()), (Health::Poor, "40.0 FPS · 8 ms RTT · 0.1% loss"));
        let matched = compact(&Measures { rendered_fps: Some(59.94), received_fps: Some(60.0), refresh_hz: Some(59.94), ..measured() });
        assert_eq!((matched.health, matched.text.as_str()), (Health::Good, "59.9 FPS · 8 ms RTT · 0.1% loss"));
    }

    #[test]
    fn statistics_are_androids_six_lines_with_host_to_network_apart() {
        let lines = statistics("1920x1080 120 fps, HEVC", &measured());
        let values: Vec<&str> = lines.iter().map(|(_, v)| v.as_str()).collect();
        assert_eq!(values, [
            "1920x1080 120 fps, HEVC · 120.00 FPS",
            "119.9 rendered · 120.0 received FPS",
            "48.2 Mbps payload · 0.12% loss",
            "8 ms RTT (±1 ms)",
            "3.2 ms",
            "1.23 ms decode · 0.50 ms render",
        ]);
        let reported = statistics("s", &Measures { host_to_network_ms: Some(9.5), ..measured() });
        assert_eq!(reported[5], ("Host incl. send".to_owned(), "9.5 ms".to_owned()));
        assert_eq!(reported[4].0, "Host processing", "the report never replaces Host processing");
        let empty = statistics("s", &Measures::default());
        assert_eq!(empty[0].1, "s", "no frame rate before one was received");
        assert_eq!(empty[3].1, "— ms RTT (±— ms)");
        assert_eq!(empty.len(), 6);
    }

    #[test]
    fn the_bandwidth_on_the_wire_follows_the_video_payload() {
        let lines = statistics("s", &Measures { wire_mbps: Some(53.04), ..measured() });
        assert_eq!(lines[3], ("On the wire".to_owned(), "53.0 Mbps with FEC and audio".to_owned()));
        assert_eq!(lines[4].0, "Network");
        assert_eq!(lines.len(), 7);
    }

    #[test]
    fn video_payload_is_bits_over_the_window() {
        assert_eq!(video_mbps(6_250_000, 1.0), Some(50.0));
        assert_eq!(video_mbps(6_250_000, 2.0), Some(25.0));
        assert_eq!(video_mbps(1, 0.0), None);
    }

    #[test]
    fn hardware_lines_follow_android_in_both_modes() {
        let sample = HardwareMetrics::parse(r#"{"version":1,"sampled_at_unix_ms":1791712800000,"interval_ms":1000,
            "cpu":{"cpu_usage_percent":41.6},
            "gpus":[{"id":0,"name":"","metrics":{"gpu_usage_percent":0,"gpu_temperature_c":61.5,"gpu_clock_mhz":2400}}]}"#).unwrap();
        assert_eq!(hardware(&sample, false), [
            ("PC CPU".to_owned(), "41.6%".to_owned()),
            ("PC GPU 0".to_owned(), "0.0% · 61.5 °C · — W".to_owned()),
        ]);
        let debug = hardware(&sample, true);
        assert_eq!(debug[1].1, "1791712800000 ms since Unix epoch · Interval: 1000 ms");
        assert_eq!(debug[2], ("GPU 0".to_owned(), "Unnamed GPU".to_owned()));
        assert_eq!(debug[3].1, "0.0% · GPU clock: 2400 MHz · Memory clock: — MHz");
        assert_eq!(debug.len(), 8);
        let encoding = HardwareMetrics::parse(r#"{"version":1,"sampled_at_unix_ms":1,"interval_ms":1000,"cpu":{},
            "gpus":[{"id":-5,"name":"NVIDIA","metrics":{"gpu_usage_percent":60,"gpu_encoder_percent":22.5}}]}"#).unwrap();
        assert_eq!(hardware(&encoding, false)[1].1, "60.0% · — °C · — W · Encoder 22.5%");
        let debug = hardware(&encoding, true);
        assert_eq!(debug[4], ("Video encoder".to_owned(), "22.5%".to_owned()));
        assert_eq!(debug.len(), 9);
    }

    /// The Control Center's status row says what the overlay's line says, and nothing for a PC
    /// that sends no encoder load.
    #[test]
    fn the_encoder_load_reads_as_the_overlay_says_it() {
        let silent = HardwareMetrics::parse(r#"{"version":1,"sampled_at_unix_ms":1,"interval_ms":1000,"cpu":{},
            "gpus":[{"id":0,"name":"","metrics":{"gpu_usage_percent":10}}]}"#).unwrap();
        assert_eq!(encoder_load(&silent), None);
        let encoding = HardwareMetrics::parse(r#"{"version":1,"sampled_at_unix_ms":1,"interval_ms":1000,"cpu":{},
            "gpus":[{"id":0,"name":"","metrics":{"gpu_encoder_percent":0}},{"id":1,"name":"","metrics":{"gpu_encoder_percent":22.5}}]}"#).unwrap();
        assert_eq!(encoder_load(&encoding).as_deref(), Some("22.5%"));
        assert_eq!(hardware(&encoding, true).iter().filter(|(key, _)| key == "Video encoder").map(|(_, load)| load.as_str()).collect::<Vec<_>>(), ["0.0%", "22.5%"]);
    }
}
