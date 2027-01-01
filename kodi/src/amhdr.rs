//! Amlogic HDR10 HDMI transmitter sysfs reader and save/restore guard.
//!
//! Reads `/sys/class/amhdmitx/amhdmitx0/hdr_cap` to determine whether the connected display
//! supports HDR10 (SMPTE ST 2084 + CTA-861 Static Metadata Type 1), chooses a 10-bit `attr`
//! string when requested, and restores the original `attr` and `/sys/class/display/mode`
//! on exit.

use std::path::{Path, PathBuf};

/// Sysfs paths relative to root (prefix is empty on a real CoreELEC box).
pub const HDR_CAP_PATH: &str = "/sys/class/amhdmitx/amhdmitx0/hdr_cap";
pub const ATTR_PATH: &str = "/sys/class/amhdmitx/amhdmitx0/attr";
pub const DISPLAY_MODE_PATH: &str = "/sys/class/display/mode";

/// Parsed subset of `/sys/class/amhdmitx/amhdmitx0/hdr_cap`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HdrCap {
    /// Sink advertises SMPTE ST 2084 (PQ) EOTF.
    pub smpte_st_2084: bool,
    /// Sink advertises CTA-861 Static Metadata Descriptor Type 1.
    pub smd_type1: bool,
    /// Sink advertises HLG EOTF.
    pub hlg: bool,
    /// Sink advertises HDR10+.
    pub hdr10_plus: bool,
}

impl HdrCap {
    /// Whether HDR10 (PQ + static metadata type 1) is supported by the display.
    pub const fn supports_hdr10(self) -> bool {
        self.smpte_st_2084 && self.smd_type1
    }
}

/// Requested output dynamic range for a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputRange {
    Sdr,
    Hdr10,
}

/// Parse Amlogic's `/sys/class/amhdmitx/amhdmitx0/hdr_cap` text format.
pub fn parse_hdr_cap(text: &str) -> HdrCap {
    let mut cap = HdrCap::default();
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        let trimmed = lower.trim();
        if trimmed.contains("smpte st 2084") || trimmed.contains("smpte_st_2084") {
            cap.smpte_st_2084 = match trimmed.split_once(':') {
                Some((_, val)) => val.trim() != "0",
                None => true,
            };
        }
        if trimmed.contains("hybrid log-gamma") || trimmed.contains("hlg") {
            cap.hlg = match trimmed.split_once(':') {
                Some((_, val)) => val.trim() != "0",
                None => true,
            };
        }
        if let Some((_, val)) = trimmed.split_once(':') {
            let val = val.trim();
            if trimmed.starts_with("supported smd type1") {
                cap.smd_type1 = val == "1";
            } else if trimmed.starts_with("hdr10plus supported") {
                cap.hdr10_plus = val == "1";
            }
        }
    }
    cap
}

/// Choose the HDMI `attr` value for `range`, or `None` when no change should be made.
///
/// For `Hdr10`, upgrades 8-bit `444,8bit` / `422,8bit` / `420,8bit` / empty values to `10bit`
/// while preserving the chroma subsampling when the display supports HDR10. For an unsupported
/// display or `Sdr`, returns `None` (never forces HDR10 blindly).
pub fn plan_attr(cap: HdrCap, current_attr: &str, range: OutputRange) -> Option<String> {
    if range != OutputRange::Hdr10 || !cap.supports_hdr10() {
        return None;
    }
    let trimmed = current_attr.trim();
    if trimmed.contains("10bit") || trimmed.contains("12bit") {
        return None;
    }
    if trimmed.starts_with("420") {
        Some("420,10bit".to_owned())
    } else if trimmed.starts_with("422") {
        Some("422,10bit".to_owned())
    } else if trimmed.starts_with("rgb") {
        Some("rgb,10bit".to_owned())
    } else {
        Some("444,10bit".to_owned())
    }
}

/// Active HDR sysfs hold that restores original `attr` and `display/mode` on drop.
pub struct HdrSession {
    saved: Vec<(PathBuf, String)>,
    applied_hdr10: bool,
}

impl HdrSession {
    /// Inspect `hdr_cap` under `sysfs_root`, apply a 10-bit `attr` (and optional `mode`) if
    /// requested and supported, and remember previous values for restoration on drop.
    pub fn enter_with_root(sysfs_root: &Path, range: OutputRange, mode: Option<&str>) -> Self {
        let path = |rel: &str| {
            if sysfs_root.as_os_str().is_empty() {
                PathBuf::from(rel)
            } else {
                sysfs_root.join(rel.trim_start_matches('/'))
            }
        };

        let cap_text = std::fs::read_to_string(path(HDR_CAP_PATH)).unwrap_or_default();
        let cap = parse_hdr_cap(&cap_text);
        let mut saved = Vec::new();
        let mut applied_hdr10 = false;

        let attr_file = path(ATTR_PATH);
        if let Ok(old_attr) = std::fs::read_to_string(&attr_file)
            && let Some(next_attr) = plan_attr(cap, &old_attr, range)
        {
            saved.push((attr_file.clone(), old_attr.trim().to_owned()));
            if std::fs::write(&attr_file, next_attr).is_ok() {
                applied_hdr10 = true;
            }
        }

        if let Some(next_mode) = mode {
            let mode_file = path(DISPLAY_MODE_PATH);
            if let Ok(old_mode) = std::fs::read_to_string(&mode_file) {
                let old_trimmed = old_mode.trim();
                if old_trimmed != next_mode {
                    saved.push((mode_file.clone(), old_trimmed.to_owned()));
                    let _ = std::fs::write(&mode_file, next_mode);
                }
            }
        }

        Self {
            saved,
            applied_hdr10,
        }
    }

    /// Whether 10-bit HDR10 output attribute was applied for this session.
    pub const fn applied_hdr10(&self) -> bool {
        self.applied_hdr10
    }
}

impl Drop for HdrSession {
    fn drop(&mut self) {
        for (path, value) in self.saved.iter().rev() {
            let _ = std::fs::write(path, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LG_OLED_HDR_CAP: &str = "\
HDR10Plus Supported: 1
HDR Static Metadata:
    Supported EOTF:
        Traditional SDR: 1
        Traditional HDR: 0
        SMPTE ST 2084: 1
        Hybrid Log-Gamma: 1
    Supported SMD type1: 1
    Luminance Data
        Max: 800
";

    const SDR_ONLY_CAP: &str = "\
HDR10Plus Supported: 0
HDR Static Metadata:
    Supported EOTF:
        Traditional SDR: 1
    Supported SMD type1: 0
";

    #[test]
    fn parses_hdr10_capable_and_sdr_only_displays() {
        let hdr = parse_hdr_cap(LG_OLED_HDR_CAP);
        assert!(hdr.smpte_st_2084);
        assert!(hdr.smd_type1);
        assert!(hdr.hlg);
        assert!(hdr.hdr10_plus);
        assert!(hdr.supports_hdr10());

        let sdr = parse_hdr_cap(SDR_ONLY_CAP);
        assert!(!sdr.supports_hdr10());

        let zero_pq = parse_hdr_cap("SMPTE ST 2084: 0\nSupported SMD type1: 1\n");
        assert!(!zero_pq.smpte_st_2084);
        assert!(!zero_pq.supports_hdr10());
    }

    #[test]
    fn plans_ten_bit_attr_only_when_supported_and_needed() {
        let hdr = parse_hdr_cap(LG_OLED_HDR_CAP);
        assert_eq!(
            plan_attr(hdr, "444,8bit\n", OutputRange::Hdr10).as_deref(),
            Some("444,10bit")
        );
        assert_eq!(
            plan_attr(hdr, "420,8bit", OutputRange::Hdr10).as_deref(),
            Some("420,10bit")
        );
        assert_eq!(plan_attr(hdr, "444,10bit", OutputRange::Hdr10), None);
        assert_eq!(plan_attr(hdr, "444,8bit", OutputRange::Sdr), None);

        let sdr = parse_hdr_cap(SDR_ONLY_CAP);
        assert_eq!(plan_attr(sdr, "444,8bit", OutputRange::Hdr10), None);
    }

    #[test]
    fn session_saves_and_restores_attr_and_mode() {
        let dir = std::env::temp_dir().join(format!("nightjar-amhdr-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cap_file = dir.join(HDR_CAP_PATH.trim_start_matches('/'));
        let attr_file = dir.join(ATTR_PATH.trim_start_matches('/'));
        let mode_file = dir.join(DISPLAY_MODE_PATH.trim_start_matches('/'));
        std::fs::create_dir_all(cap_file.parent().unwrap()).unwrap();
        std::fs::create_dir_all(mode_file.parent().unwrap()).unwrap();
        std::fs::write(&cap_file, LG_OLED_HDR_CAP).unwrap();
        std::fs::write(&attr_file, "420,8bit\n").unwrap();
        std::fs::write(&mode_file, "1080p24hz\n").unwrap();

        {
            let session = HdrSession::enter_with_root(&dir, OutputRange::Hdr10, Some("1080p60hz"));
            assert!(session.applied_hdr10());
            assert_eq!(std::fs::read_to_string(&attr_file).unwrap(), "420,10bit");
            assert_eq!(std::fs::read_to_string(&mode_file).unwrap(), "1080p60hz");
        }

        assert_eq!(std::fs::read_to_string(&attr_file).unwrap(), "420,8bit");
        assert_eq!(std::fs::read_to_string(&mode_file).unwrap(), "1080p24hz");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_leaves_attr_alone_on_sdr_display() {
        let dir = std::env::temp_dir().join(format!("nightjar-amhdr-sdr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cap_file = dir.join(HDR_CAP_PATH.trim_start_matches('/'));
        let attr_file = dir.join(ATTR_PATH.trim_start_matches('/'));
        std::fs::create_dir_all(cap_file.parent().unwrap()).unwrap();
        std::fs::write(&cap_file, SDR_ONLY_CAP).unwrap();
        std::fs::write(&attr_file, "444,8bit").unwrap();

        let session = HdrSession::enter_with_root(&dir, OutputRange::Hdr10, None);
        assert!(!session.applied_hdr10());
        assert_eq!(std::fs::read_to_string(&attr_file).unwrap(), "444,8bit");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
