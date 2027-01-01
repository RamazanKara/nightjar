//! Read-only two-minute hardware probe for Kodi, CoreELEC and LibreELEC boxes.
//!
//! Collects only technical capability flags (no hostnames, IP addresses, usernames, MACs,
//! serial numbers, or personal paths) and writes a sanitized JSON report plus a readable
//! plain-text summary suitable for Kodi's text viewer dialog.

use std::io;
use std::path::{Path, PathBuf};

use crate::amcodec::parse_profile;
use crate::amhdr::parse_hdr_cap;
use crate::backend::{Backend, Probes, select};
use crate::options::RequestedBackend;

/// Default filename written inside `--data-dir` when `--report` is omitted.
pub const DEFAULT_REPORT_FILE: &str = "nightjar-kodi-probe.json";

/// Sanitized capability snapshot with zero personal identifiers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeReport {
    pub arch: &'static str,
    pub os_id: String,
    pub os_version: String,
    pub kernel_release: String,
    pub backend: Backend,
    pub has_amvideo: bool,
    pub has_amstream_h264: bool,
    pub has_amstream_hevc: bool,
    pub has_video10: bool,
    pub has_fb0: bool,
    pub drm_cards: u32,
    pub input_event_nodes: u32,
    pub alsa_pcm_nodes: u32,
    pub vcodec_h264: String,
    pub vcodec_hevc: String,
    pub vcodec_av1: String,
    pub hdr10_capable: bool,
    pub hlg_capable: bool,
    pub hdr10_plus_capable: bool,
    pub display_mode: String,
}

impl ProbeReport {
    /// Collect a read-only probe report using optional path prefixes for host tests.
    pub fn collect(sysfs_root: &Path, dev_root: &Path) -> Self {
        let sys = |abs: &str| join_root(sysfs_root, abs);
        let dev = |abs: &str| join_root(dev_root, abs);

        let os_release = std::fs::read_to_string(sys("/etc/os-release")).unwrap_or_default();
        let os_id = sanitize_token(&kv_value(&os_release, "ID").unwrap_or_default());
        let os_version = sanitize_token(&kv_value(&os_release, "VERSION_ID").unwrap_or_default());
        let kernel_release = parse_kernel_release(
            &std::fs::read_to_string(sys("/proc/sys/kernel/osrelease")).unwrap_or_default(),
        );

        let has_amvideo = dev("/dev/amvideo").exists();
        let has_amstream_h264 = dev("/dev/amstream_vframe").exists();
        let has_amstream_hevc = dev("/dev/amstream_hevc_frame").exists();
        let has_video10 = dev("/dev/video10").exists();
        let has_fb0 = dev("/dev/fb0").exists();
        let drm_cards = count_matching(&dev("/dev/dri"), "card");
        let input_event_nodes = count_matching(&dev("/dev/input"), "event");
        let alsa_pcm_nodes = count_matching(&dev("/dev/snd"), "pcm");

        let backend = select(
            RequestedBackend::Auto,
            false,
            Probes {
                has_amvideo,
                has_drm_card: drm_cards > 0,
            },
        );

        let profile_text =
            std::fs::read_to_string(sys("/sys/class/amstream/vcodec_profile")).unwrap_or_default();
        let caps = parse_profile(&profile_text);

        let hdr_text =
            std::fs::read_to_string(sys("/sys/class/amhdmitx/amhdmitx0/hdr_cap")).unwrap_or_default();
        let hdr = parse_hdr_cap(&hdr_text);

        let display_mode = sanitize_token(
            &std::fs::read_to_string(sys("/sys/class/display/mode")).unwrap_or_default(),
        );

        Self {
            arch: std::env::consts::ARCH,
            os_id,
            os_version,
            kernel_release,
            backend,
            has_amvideo,
            has_amstream_h264,
            has_amstream_hevc,
            has_video10,
            has_fb0,
            drm_cards,
            input_event_nodes,
            alsa_pcm_nodes,
            vcodec_h264: format_limits(caps.h264),
            vcodec_hevc: format_limits(caps.hevc),
            vcodec_av1: format_limits(caps.av1),
            hdr10_capable: hdr.supports_hdr10(),
            hlg_capable: hdr.hlg,
            hdr10_plus_capable: hdr.hdr10_plus,
            display_mode,
        }
    }

    /// Render a concise plain-text summary for screen display.
    pub fn to_summary(&self) -> String {
        let os_line = match (self.os_id.is_empty(), self.os_version.is_empty()) {
            (true, _) => "unknown".to_owned(),
            (false, true) => self.os_id.clone(),
            (false, false) => format!("{} {}", self.os_id, self.os_version),
        };
        format!(
            "Nightjar Kodi Probe (no personal data)\n\
             Arch: {}  OS: {}  Kernel: {}\n\
             Detected backend: {}\n\
             Amlogic nodes: amvideo={} h264={} hevc={} video10={} fb0={}\n\
             DRM cards: {}  Input nodes: {}  ALSA PCM nodes: {}\n\
             Amlogic caps: H.264={}  HEVC={}  AV1={}\n\
             HDMI HDR: HDR10={}  HLG={}  HDR10+={}  Mode={}\n\
             Next step: share the saved nightjar-kodi-probe.json file.\n",
            self.arch,
            os_line,
            if self.kernel_release.is_empty() {
                "unknown"
            } else {
                &self.kernel_release
            },
            self.backend.as_str(),
            self.has_amvideo,
            self.has_amstream_h264,
            self.has_amstream_hevc,
            self.has_video10,
            self.has_fb0,
            self.drm_cards,
            self.input_event_nodes,
            self.alsa_pcm_nodes,
            self.vcodec_h264,
            self.vcodec_hevc,
            self.vcodec_av1,
            self.hdr10_capable,
            self.hlg_capable,
            self.hdr10_plus_capable,
            if self.display_mode.is_empty() {
                "unknown"
            } else {
                &self.display_mode
            },
        )
    }

    /// Render the sanitized JSON report without personal identifiers.
    pub fn to_json(&self) -> String {
        format!(
            "{{\n  \"schema\": 1,\n  \"arch\": \"{}\",\n  \"os_id\": \"{}\",\n  \"os_version\": \"{}\",\n  \"kernel\": \"{}\",\n  \"backend\": \"{}\",\n  \"amlogic\": {{\n    \"amvideo\": {},\n    \"amstream_vframe\": {},\n    \"amstream_hevc_frame\": {},\n    \"video10\": {},\n    \"fb0\": {},\n    \"h264\": \"{}\",\n    \"hevc\": \"{}\",\n    \"av1\": \"{}\"\n  }},\n  \"drm_cards\": {},\n  \"input_event_nodes\": {},\n  \"alsa_pcm_nodes\": {},\n  \"hdmi_hdr\": {{\n    \"hdr10\": {},\n    \"hlg\": {},\n    \"hdr10_plus\": {},\n    \"display_mode\": \"{}\"\n  }}\n}}\n",
            json_escape(self.arch),
            json_escape(&self.os_id),
            json_escape(&self.os_version),
            json_escape(&self.kernel_release),
            json_escape(self.backend.as_str()),
            self.has_amvideo,
            self.has_amstream_h264,
            self.has_amstream_hevc,
            self.has_video10,
            self.has_fb0,
            json_escape(&self.vcodec_h264),
            json_escape(&self.vcodec_hevc),
            json_escape(&self.vcodec_av1),
            self.drm_cards,
            self.input_event_nodes,
            self.alsa_pcm_nodes,
            self.hdr10_capable,
            self.hlg_capable,
            self.hdr10_plus_capable,
            json_escape(&self.display_mode),
        )
    }
}

/// Run the read-only probe, write the JSON report, and return the readable summary.
pub fn run_and_write(
    sysfs_root: &Path,
    dev_root: &Path,
    report_path: &Path,
) -> io::Result<String> {
    let report = ProbeReport::collect(sysfs_root, dev_root);
    if let Some(parent) = report_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(report_path, report.to_json())?;
    Ok(report.to_summary())
}

fn join_root(root: &Path, abs: &str) -> PathBuf {
    if root.as_os_str().is_empty() {
        PathBuf::from(abs)
    } else {
        root.join(abs.trim_start_matches('/'))
    }
}

fn count_matching(dir: &Path, prefix: &str) -> u32 {
    std::fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(prefix))
        })
        .count() as u32
}

fn kv_value(text: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    text.lines().find_map(|line| {
        line.trim()
            .strip_prefix(&prefix)
            .map(|v| v.trim_matches('"').to_owned())
    })
}

/// Keep only leading `major.minor` kernel version digits (strips host/build strings).
fn parse_kernel_release(text: &str) -> String {
    let first = text.trim().split(['-', ' ', '_']).next().unwrap_or_default();
    let mut parts = first.split('.').take(2);
    match (parts.next(), parts.next()) {
        (Some(maj), Some(min))
            if maj.bytes().all(|b| b.is_ascii_digit())
                && min.bytes().all(|b| b.is_ascii_digit())
                && !maj.is_empty()
                && !min.is_empty() =>
        {
            format!("{maj}.{min}")
        }
        _ => String::new(),
    }
}

fn sanitize_token(text: &str) -> String {
    text.split(':')
        .next()
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(32)
        .collect()
}

fn format_limits(limits: Option<crate::amcodec::Limits>) -> String {
    match limits {
        None => "none".to_owned(),
        Some(l) if l.uhd && l.ten_bit => "4k-10bit".to_owned(),
        Some(l) if l.uhd => "4k-8bit".to_owned(),
        Some(l) if l.ten_bit => "hd-10bit".to_owned(),
        Some(_) => "hd-8bit".to_owned(),
    }
}

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_sanitized_report_without_personal_data() {
        let dir = std::env::temp_dir().join(format!("nightjar-probe-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in [
            "etc",
            "proc/sys/kernel",
            "sys/class/amstream",
            "sys/class/amhdmitx/amhdmitx0",
            "sys/class/display",
            "dev/dri",
            "dev/input",
            "dev/snd",
        ] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(
            dir.join("etc/os-release"),
            "ID=coreelec\nVERSION_ID=\"21.3\"\nPRETTY_NAME=\"Secret Box Bob\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("proc/sys/kernel/osrelease"),
            "5.15.137-user-private-host\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("sys/class/amstream/vcodec_profile"),
            "mh264:4k;\nhevc_fb:4k, 10bit;\nav1_unsupport:;\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("sys/class/amhdmitx/amhdmitx0/hdr_cap"),
            "SMPTE ST 2084: 1\nSupported SMD type1: 1\n",
        )
        .unwrap();
        std::fs::write(dir.join("sys/class/display/mode"), "2160p60hz\n").unwrap();
        std::fs::write(dir.join("dev/amvideo"), "").unwrap();
        std::fs::write(dir.join("dev/amstream_hevc_frame"), "").unwrap();
        std::fs::write(dir.join("dev/input/event0"), "").unwrap();
        std::fs::write(dir.join("dev/input/event1"), "").unwrap();
        std::fs::write(dir.join("dev/snd/pcmC0D0p"), "").unwrap();

        let report_path = dir.join("out/nightjar-kodi-probe.json");
        let summary = run_and_write(&dir, &dir, &report_path).expect("probe succeeds");
        let json = std::fs::read_to_string(&report_path).unwrap();

        assert!(summary.contains("Detected backend: coreelec"));
        assert!(summary.contains("HDR10=true"));
        assert!(json.contains("\"kernel\": \"5.15\""));
        assert!(json.contains("\"hevc\": \"4k-10bit\""));
        assert!(json.contains("\"input_event_nodes\": 2"));
        assert!(json.contains("\"alsa_pcm_nodes\": 1"));
        assert!(!json.contains("private-host"));
        assert!(!json.contains("Secret Box"));
        assert!(!json.contains("Bob"));
        assert!(!json.contains(&dir.to_string_lossy().to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kernel_release_strips_custom_suffixes() {
        assert_eq!(parse_kernel_release("6.12.25-v8-16k+"), "6.12");
        assert_eq!(parse_kernel_release("weird"), "");
    }
}
