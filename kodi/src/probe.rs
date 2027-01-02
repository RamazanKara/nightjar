//! Read-only two-minute hardware probe for Kodi, LibreELEC and CoreELEC boxes.
//!
//! Collects only sanitized technical capability flags (no hostnames, IP addresses, usernames,
//! MACs, serial numbers, or personal paths) and writes a JSON report plus a readable summary.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;

use crate::backend::{Backend, Probes, parse_kv_value, select};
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
    pub v4l2_video_nodes: u32,
    pub v4l2_media_nodes: u32,
    pub input_event_nodes: u32,
    pub alsa_pcm_nodes: u32,
    pub vcodec_profile: Vec<String>,
    pub hdr10_capable: bool,
    pub hlg_capable: bool,
    pub hdr10_plus_capable: bool,
    pub amhdmitx_attr: String,
    pub amhdmitx_dc_cap: Vec<String>,
    pub amhdmitx_hdr_cap: Vec<String>,
    pub display_mode: String,
    pub kodi_service: String,
    pub eventlircd_service: String,
    pub desktop_binary_found: bool,
    pub missing_libs: Vec<String>,
}

impl ProbeReport {
    /// Collect a read-only probe report using optional path prefixes for host tests.
    pub fn collect(
        sysfs_root: &Path,
        dev_root: &Path,
        desktop_bin: Option<&Path>,
        extra_lib_dir: Option<&Path>,
    ) -> Self {
        let sys = |abs: &str| join_root(sysfs_root, abs);
        let dev = |abs: &str| join_root(dev_root, abs);

        let probes = Probes::from_roots(sysfs_root, dev_root);
        let os_release = std::fs::read_to_string(sys("/etc/os-release")).unwrap_or_default();
        let os_id = sanitize_token(&parse_kv_value(&os_release, "ID").unwrap_or_default());
        let os_version =
            sanitize_token(&parse_kv_value(&os_release, "VERSION_ID").unwrap_or_default());
        let kernel_release = parse_kernel_release(
            &std::fs::read_to_string(sys("/proc/sys/kernel/osrelease")).unwrap_or_default(),
        );

        let has_amstream_h264 = dev("/dev/amstream_vframe").exists();
        let has_amstream_hevc = dev("/dev/amstream_hevc_frame").exists();
        let has_video10 = dev("/dev/video10").exists();
        let has_fb0 = dev("/dev/fb0").exists();
        let drm_cards = count_matching(&dev("/dev/dri"), "card");
        let v4l2_video_nodes = count_matching(&dev("/dev"), "video");
        let v4l2_media_nodes = count_matching(&dev("/dev"), "media");
        let input_event_nodes = count_matching(&dev("/dev/input"), "event");
        let alsa_pcm_nodes = count_matching(&dev("/dev/snd"), "pcm");

        let backend = select(RequestedBackend::Auto, &probes);

        let vcodec_raw =
            std::fs::read_to_string(sys("/sys/class/amstream/vcodec_profile")).unwrap_or_default();
        let vcodec_profile = sanitize_lines(&vcodec_raw, 24);

        let hdr_raw = std::fs::read_to_string(sys("/sys/class/amhdmitx/amhdmitx0/hdr_cap"))
            .unwrap_or_default();
        let (hdr10_capable, hlg_capable, hdr10_plus_capable) = parse_hdr_flags(&hdr_raw);
        let amhdmitx_hdr_cap = sanitize_lines(&hdr_raw, 16);

        let amhdmitx_attr = sanitize_token(
            &std::fs::read_to_string(sys("/sys/class/amhdmitx/amhdmitx0/attr")).unwrap_or_default(),
        );
        let amhdmitx_dc_cap = sanitize_lines(
            &std::fs::read_to_string(sys("/sys/class/amhdmitx/amhdmitx0/dc_cap"))
                .unwrap_or_default(),
            24,
        );
        let display_mode = sanitize_token(
            &std::fs::read_to_string(sys("/sys/class/display/mode")).unwrap_or_default(),
        );

        let live_host = sysfs_root.as_os_str().is_empty();
        let kodi_service = query_service_state("kodi.service", live_host, &sys);
        let eventlircd_service = query_service_state("eventlircd.service", live_host, &sys);

        let desktop_binary_found = desktop_bin.is_some_and(Path::is_file);
        let missing_libs = check_required_libs(desktop_bin, extra_lib_dir, sysfs_root);

        Self {
            arch: std::env::consts::ARCH,
            os_id,
            os_version,
            kernel_release,
            backend,
            has_amvideo: probes.has_amvideo,
            has_amstream_h264,
            has_amstream_hevc,
            has_video10,
            has_fb0,
            drm_cards,
            v4l2_video_nodes,
            v4l2_media_nodes,
            input_event_nodes,
            alsa_pcm_nodes,
            vcodec_profile,
            hdr10_capable,
            hlg_capable,
            hdr10_plus_capable,
            amhdmitx_attr,
            amhdmitx_dc_cap,
            amhdmitx_hdr_cap,
            display_mode,
            kodi_service,
            eventlircd_service,
            desktop_binary_found,
            missing_libs,
        }
    }

    /// Render a concise plain-text summary for screen display.
    pub fn to_summary(&self) -> String {
        let os_line = match (self.os_id.is_empty(), self.os_version.is_empty()) {
            (true, _) => "unknown".to_owned(),
            (false, true) => self.os_id.clone(),
            (false, false) => format!("{} {}", self.os_id, self.os_version),
        };
        let missing_line = if self.missing_libs.is_empty() {
            "none".to_owned()
        } else {
            self.missing_libs.join(", ")
        };
        format!(
            "Nightjar Kodi Probe (no personal data)\n\
             Arch: {}  OS: {}  Kernel: {}\n\
             Detected backend: {}\n\
             Services: kodi={}  eventlircd={}\n\
             DRM cards: {}  V4L2 video/media: {}/{}  Input: {}  ALSA PCM: {}\n\
             Amlogic nodes: amvideo={} h264={} hevc={} video10={} fb0={}\n\
             HDMI HDR: HDR10={}  HLG={}  HDR10+={}  Mode={}  Attr={}\n\
             Missing companion libs: {}\n\
             Next step: share the saved nightjar-kodi-probe.json file.\n",
            self.arch,
            os_line,
            fallback(&self.kernel_release, "unknown"),
            self.backend.as_str(),
            self.kodi_service,
            self.eventlircd_service,
            self.drm_cards,
            self.v4l2_video_nodes,
            self.v4l2_media_nodes,
            self.input_event_nodes,
            self.alsa_pcm_nodes,
            self.has_amvideo,
            self.has_amstream_h264,
            self.has_amstream_hevc,
            self.has_video10,
            self.has_fb0,
            self.hdr10_capable,
            self.hlg_capable,
            self.hdr10_plus_capable,
            fallback(&self.display_mode, "unknown"),
            fallback(&self.amhdmitx_attr, "unknown"),
            missing_line,
        )
    }

    /// Render the sanitized JSON report without personal identifiers.
    pub fn to_json(&self) -> String {
        let value = json!({
            "schema": 2,
            "arch": self.arch,
            "os_id": self.os_id,
            "os_version": self.os_version,
            "kernel": self.kernel_release,
            "backend": self.backend.as_str(),
            "services": {
                "kodi": self.kodi_service,
                "eventlircd": self.eventlircd_service,
            },
            "drm_cards": self.drm_cards,
            "v4l2_video_nodes": self.v4l2_video_nodes,
            "v4l2_media_nodes": self.v4l2_media_nodes,
            "input_event_nodes": self.input_event_nodes,
            "alsa_pcm_nodes": self.alsa_pcm_nodes,
            "amlogic": {
                "amvideo": self.has_amvideo,
                "amstream_vframe": self.has_amstream_h264,
                "amstream_hevc_frame": self.has_amstream_hevc,
                "video10": self.has_video10,
                "fb0": self.has_fb0,
                "vcodec_profile": self.vcodec_profile,
            },
            "hdmi_hdr": {
                "hdr10": self.hdr10_capable,
                "hlg": self.hlg_capable,
                "hdr10_plus": self.hdr10_plus_capable,
                "display_mode": self.display_mode,
                "attr": self.amhdmitx_attr,
                "dc_cap": self.amhdmitx_dc_cap,
                "hdr_cap": self.amhdmitx_hdr_cap,
            },
            "desktop_binary_found": self.desktop_binary_found,
            "missing_libs": self.missing_libs,
        });
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_owned()) + "\n"
    }
}

/// Run the read-only probe, write the JSON report, and return the readable summary.
pub fn run_and_write(
    sysfs_root: &Path,
    dev_root: &Path,
    desktop_bin: Option<&Path>,
    extra_lib_dir: Option<&Path>,
    report_path: &Path,
) -> io::Result<String> {
    let report = ProbeReport::collect(sysfs_root, dev_root, desktop_bin, extra_lib_dir);
    if let Some(parent) = report_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(report_path, report.to_json())?;
    Ok(report.to_summary())
}

/// Check the known companion SONAMEs directly against extra, bundled, and system library dirs
/// without requiring the 50 MB desktop tarball to be downloaded first.
pub fn check_required_libs(
    desktop_bin: Option<&Path>,
    extra_lib_dir: Option<&Path>,
    sysfs_root: &Path,
) -> Vec<String> {
    let required: &[&str] = &["libopus.so.0", "libva.so.2", "libva-drm.so.2"];

    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(extra) = extra_lib_dir {
        search_dirs.push(extra.to_owned());
    }
    if let Some(parent) = desktop_bin.and_then(Path::parent) {
        search_dirs.push(parent.join("lib"));
    }
    for sys_dir in [
        "/usr/lib",
        "/lib",
        "/usr/lib64",
        "/lib64",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/lib/x86_64-linux-gnu",
    ] {
        search_dirs.push(join_root(sysfs_root, sys_dir));
    }

    required
        .iter()
        .filter(|&&soname| !search_dirs.iter().any(|dir| dir.join(soname).exists()))
        .map(|&s| s.to_owned())
        .collect()
}

fn parse_hdr_flags(text: &str) -> (bool, bool, bool) {
    let mut pq = false;
    let mut smd_type1 = false;
    let mut hlg = false;
    let mut hdr10_plus = false;
    for line in text.lines() {
        let low = line.trim().to_ascii_lowercase();
        let enabled = low.ends_with(": 1") || low.ends_with(":1");
        if low.contains("smpte st 2084") && enabled {
            pq = true;
        }
        if low.contains("smd type1") && enabled {
            smd_type1 = true;
        }
        if low.contains("hybrid log-gamma") && enabled {
            hlg = true;
        }
        if low.contains("hdr10plus") && enabled {
            hdr10_plus = true;
        }
    }
    (pq && smd_type1, hlg, hdr10_plus)
}

fn query_service_state(name: &str, live_host: bool, sys: &dyn Fn(&str) -> PathBuf) -> String {
    if live_host && let Ok(out) = Command::new("systemctl").args(["is-active", name]).output() {
        let raw = String::from_utf8_lossy(&out.stdout);
        let token = raw.trim();
        if matches!(
            token,
            "active" | "inactive" | "activating" | "deactivating" | "failed"
        ) {
            return token.to_owned();
        }
    }
    let unit_exists = [
        format!("/usr/lib/systemd/system/{name}"),
        format!("/lib/systemd/system/{name}"),
        format!("/etc/systemd/system/{name}"),
    ]
    .iter()
    .any(|p| sys(p).exists());
    if unit_exists {
        "installed".to_owned()
    } else {
        "not-found".to_owned()
    }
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

fn parse_kernel_release(text: &str) -> String {
    let first = text
        .trim()
        .split(['-', ' ', '_'])
        .next()
        .unwrap_or_default();
    let mut parts = first.split('.').take(2);
    match (parts.next(), parts.next()) {
        (Some(maj), Some(min))
            if !maj.is_empty()
                && !min.is_empty()
                && maj.bytes().all(|b| b.is_ascii_digit())
                && min.bytes().all(|b| b.is_ascii_digit()) =>
        {
            format!("{maj}.{min}")
        }
        _ => String::new(),
    }
}

fn sanitize_token(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ','))
        .take(40)
        .collect()
}

fn sanitize_lines(text: &str, max_lines: usize) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(max_lines)
        .map(|l| {
            l.chars()
                .filter(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, ' ' | '.' | '-' | '_' | ':' | ',' | ';' | '+')
                })
                .take(80)
                .collect()
        })
        .collect()
}

fn fallback<'a>(value: &'a str, default: &'a str) -> &'a str {
    if value.is_empty() { default } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_sanitized_report_with_amlogic_v4l2_and_missing_libs() {
        let dir = std::env::temp_dir().join(format!("nightjar-probe-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in [
            "etc",
            "proc/sys/kernel",
            "sys/class/amstream",
            "sys/class/amhdmitx/amhdmitx0",
            "sys/class/display",
            "usr/lib/systemd/system",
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
            "h264:1080p;\nmh264:4k;\nhevc_fb:4k, 10bit;\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("sys/class/amhdmitx/amhdmitx0/hdr_cap"),
            "SMPTE ST 2084: 1\nSupported SMD type1: 1\n",
        )
        .unwrap();
        std::fs::write(dir.join("sys/class/amhdmitx/amhdmitx0/attr"), "420,10bit\n").unwrap();
        std::fs::write(
            dir.join("sys/class/amhdmitx/amhdmitx0/dc_cap"),
            "420,10bit\n444,8bit\n",
        )
        .unwrap();
        std::fs::write(dir.join("sys/class/display/mode"), "2160p60hz\n").unwrap();
        std::fs::write(dir.join("usr/lib/systemd/system/kodi.service"), "").unwrap();
        std::fs::write(dir.join("usr/lib/libva.so.2"), "").unwrap();
        std::fs::write(dir.join("dev/amvideo"), "").unwrap();
        std::fs::write(dir.join("dev/video10"), "").unwrap();
        std::fs::write(dir.join("dev/media0"), "").unwrap();
        std::fs::write(dir.join("dev/input/event0"), "").unwrap();
        std::fs::write(dir.join("dev/snd/pcmC0D0p"), "").unwrap();

        let report_path = dir.join("out/nightjar-kodi-probe.json");
        let summary = run_and_write(&dir, &dir, None, None, &report_path).expect("probe succeeds");
        let json = std::fs::read_to_string(&report_path).unwrap();

        assert!(summary.contains("Detected backend: coreelec"));
        assert!(summary.contains("HDR10=true"));
        assert!(summary.contains("Attr=420,10bit"));
        assert!(json.contains("\"h264:1080p;\""));
        assert!(json.contains("\"v4l2_video_nodes\": 1"));
        assert!(json.contains("\"v4l2_media_nodes\": 1"));
        assert!(json.contains("\"kodi\": \"installed\""));
        assert!(json.contains("\"eventlircd\": \"not-found\""));
        assert!(json.contains("\"libopus.so.0\""));
        assert!(!json.contains("\"libva.so.2\""));
        assert!(!json.contains("private-host"));
        assert!(!json.contains("Secret Box"));
        assert!(!json.contains("Bob"));
        assert!(!json.contains(&dir.to_string_lossy().to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hdr_cap_supported_zero_is_not_reported_as_hdr() {
        let sdr = "HDR10Plus Supported: 0\n\
                   Supported SMD type1: 0\n\
                   SMPTE ST 2084: 0\n\
                   Hybrid Log-Gamma: 0\n";
        assert_eq!(parse_hdr_flags(sdr), (false, false, false));

        let hdr = "HDR10Plus Supported: 1\n\
                   SMPTE ST 2084: 1\n\
                   Supported SMD type1: 1\n\
                   Hybrid Log-Gamma: 1\n";
        assert_eq!(parse_hdr_flags(hdr), (true, true, true));
    }
}
