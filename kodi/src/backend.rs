//! Backend detection between LibreELEC (supported) and CoreELEC (reported honestly as
//! not supported yet) without misidentifying ordinary desktop Linux distributions.

use std::path::{Path, PathBuf};

use crate::options::RequestedBackend;

/// Hardware/OS backend detected for this box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// CoreELEC (Amlogic) — not supported yet; probe works, streaming is declined cleanly.
    CoreElec,
    /// LibreELEC (DRM/KMS/V4L2) delegating to `nightjar-desktop --kms`.
    LibreElec,
    /// Ordinary desktop Linux or unsupported box without LibreELEC/CoreELEC appliance setup.
    Unsupported,
}

impl Backend {
    /// Stable lowercase identifier emitted in logs and probe JSON.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CoreElec => "coreelec",
            Self::LibreElec => "libreelec",
            Self::Unsupported => "unsupported",
        }
    }
}

/// Read-only filesystem observations used to detect the box backend.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Probes {
    pub os_id: String,
    pub has_amvideo: bool,
    pub has_drm_card: bool,
    pub has_kodi_service: bool,
}

impl Probes {
    /// Inspect standard Linux paths under optional `sysfs_root` / `dev_root` prefixes.
    pub fn from_roots(sysfs_root: &Path, dev_root: &Path) -> Self {
        let sys = |abs: &str| join_root(sysfs_root, abs);
        let dev = |abs: &str| join_root(dev_root, abs);

        let os_release = std::fs::read_to_string(sys("/etc/os-release")).unwrap_or_default();
        let os_id = parse_kv_value(&os_release, "ID")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let has_amvideo = dev("/dev/amvideo").exists();
        let has_drm_card = std::fs::read_dir(dev("/dev/dri"))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("card"))
            });
        let has_kodi_service = [
            "/usr/lib/systemd/system/kodi.service",
            "/lib/systemd/system/kodi.service",
            "/etc/systemd/system/kodi.service",
        ]
        .iter()
        .any(|p| sys(p).exists());

        Self {
            os_id,
            has_amvideo,
            has_drm_card,
            has_kodi_service,
        }
    }

    /// Inspect the live filesystem.
    pub fn from_filesystem() -> Self {
        Self::from_roots(Path::new(""), Path::new(""))
    }
}

/// Resolve the active backend from CLI flags and read-only box probes.
pub fn select(requested: RequestedBackend, probes: &Probes) -> Backend {
    match requested {
        RequestedBackend::CoreElec => Backend::CoreElec,
        RequestedBackend::LibreElec => Backend::LibreElec,
        RequestedBackend::Auto => {
            if probes.os_id == "coreelec" || probes.has_amvideo {
                Backend::CoreElec
            } else if probes.has_drm_card
                && (probes.os_id == "libreelec" || probes.has_kodi_service)
            {
                Backend::LibreElec
            } else {
                Backend::Unsupported
            }
        }
    }
}

/// Parse a `KEY=value` line from `/etc/os-release`, stripping surrounding quotes.
pub fn parse_kv_value(text: &str, key: &str) -> Option<String> {
    let prefix = format!("{key}=");
    text.lines().find_map(|line| {
        line.trim()
            .strip_prefix(&prefix)
            .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_owned())
    })
}

fn join_root(root: &Path, abs: &str) -> PathBuf {
    if root.as_os_str().is_empty() {
        PathBuf::from(abs)
    } else {
        root.join(abs.trim_start_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_linux_with_drm_card_is_not_misidentified_as_libreelec() {
        let ubuntu = Probes {
            os_id: "ubuntu".to_owned(),
            has_amvideo: false,
            has_drm_card: true,
            has_kodi_service: false,
        };
        assert_eq!(
            select(RequestedBackend::Auto, &ubuntu),
            Backend::Unsupported
        );

        let le = Probes {
            os_id: "libreelec".to_owned(),
            has_amvideo: false,
            has_drm_card: true,
            has_kodi_service: true,
        };
        assert_eq!(select(RequestedBackend::Auto, &le), Backend::LibreElec);

        let ce = Probes {
            os_id: "coreelec".to_owned(),
            has_amvideo: true,
            has_drm_card: true,
            has_kodi_service: true,
        };
        assert_eq!(select(RequestedBackend::Auto, &ce), Backend::CoreElec);
    }
}
