//! Backend selection between CoreELEC (Amlogic), LibreELEC (DRM/KMS/V4L2), and headless mode.

use std::path::Path;

use crate::options::RequestedBackend;

/// Hardware/presentation backend chosen for this run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// CoreELEC Amlogic `/dev/amstream_*` + `/dev/amvideo` + `/dev/fb0`.
    CoreElec,
    /// LibreELEC (and generic Linux KMS) delegating to `nightjar-desktop --kms`.
    LibreElec,
    /// No display hardware opened; used on x86_64 dev boxes with a fake Kodi side.
    Headless,
}

impl Backend {
    /// Stable lowercase identifier emitted in logs and the mock handshake.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CoreElec => "coreelec",
            Self::LibreElec => "libreelec",
            Self::Headless => "headless",
        }
    }
}

/// Device node observations used to pick a backend without side effects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Probes {
    pub has_amvideo: bool,
    pub has_drm_card: bool,
}

impl Probes {
    /// Inspect standard Linux device nodes on this machine.
    pub fn from_filesystem() -> Self {
        let has_amvideo = Path::new("/dev/amvideo").exists();
        let has_drm_card = std::fs::read_dir("/dev/dri")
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
        Self {
            has_amvideo,
            has_drm_card,
        }
    }
}

/// Resolve the active backend from CLI flags and device probes.
pub fn select(requested: RequestedBackend, no_display: bool, probes: Probes) -> Backend {
    if no_display {
        return Backend::Headless;
    }
    match requested {
        RequestedBackend::CoreElec => Backend::CoreElec,
        RequestedBackend::LibreElec => Backend::LibreElec,
        RequestedBackend::Headless => Backend::Headless,
        RequestedBackend::Auto if probes.has_amvideo => Backend::CoreElec,
        RequestedBackend::Auto if probes.has_drm_card => Backend::LibreElec,
        RequestedBackend::Auto => Backend::Headless,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_amvideo_then_drm_then_headless() {
        assert_eq!(
            select(
                RequestedBackend::Auto,
                false,
                Probes {
                    has_amvideo: true,
                    has_drm_card: true,
                }
            ),
            Backend::CoreElec
        );
        assert_eq!(
            select(
                RequestedBackend::Auto,
                false,
                Probes {
                    has_amvideo: false,
                    has_drm_card: true,
                }
            ),
            Backend::LibreElec
        );
        assert_eq!(
            select(
                RequestedBackend::Auto,
                false,
                Probes {
                    has_amvideo: false,
                    has_drm_card: false,
                }
            ),
            Backend::Headless
        );
    }

    #[test]
    fn no_display_always_forces_headless() {
        assert_eq!(
            select(
                RequestedBackend::CoreElec,
                true,
                Probes {
                    has_amvideo: true,
                    has_drm_card: true,
                }
            ),
            Backend::Headless
        );
    }
}
