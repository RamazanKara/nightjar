//! Early decode and decoder capability (`RFI` / slice count)
//! decisions for desktop streams.

use super::*;

/// What early decode does on a stream. `NoRecords` is the failure the earlier measurements
/// hit unseen: a host whose version did not parse never offered records, so no chunk ever came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::stream) enum EarlyState {
    Off,
    On,
    NoRecords,
}

pub(in crate::stream) const EARLY_NO_RECORDS: &str = "nightjar: early decode is on but the host sent no PyroWave records \
    (its version did not offer them, or the client did not ask), so frames are decoded whole";

pub(in crate::stream) fn early_state(requested: bool, pyrowave: bool, records: bool) -> EarlyState {
    match (requested && pyrowave, records) {
        (false, _) => EarlyState::Off,
        (true, true) => EarlyState::On,
        (true, false) => EarlyState::NoRecords,
    }
}

/// An on or off switch in an environment variable: `1`, `true`, `yes` or `on`, and `0`, `false`,
/// `no` or `off` (any case). Anything else is not a switch.
pub(in crate::stream) fn flag_value(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// The switch `name` names, if it is set. A value that is not a switch is said so on stderr and
/// ignored, never taken as on or off.
pub fn env_flag(name: &str) -> Option<bool> {
    let text = std::env::var(name).ok()?;
    let value = flag_value(&text);
    if value.is_none() {
        eprintln!(
            "nightjar: {name}={text:?} is not 1, true, yes, on, 0, false, no or off, so it is ignored"
        );
    }
    value
}

/// Whether a backend recovers from a lost frame with reference frame invalidation.
pub(in crate::stream) fn takes_rfi(backend: Hardware) -> bool {
    static VULKAN_RFI: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    static VIDEOTOOLBOX_RFI: std::sync::OnceLock<Option<bool>> = std::sync::OnceLock::new();
    takes_rfi_when(
        backend,
        VULKAN_RFI
            .get_or_init(|| env_flag("NIGHTJAR_VULKAN_RFI"))
            .unwrap_or(false),
        VIDEOTOOLBOX_RFI
            .get_or_init(|| env_flag("NIGHTJAR_VIDEOTOOLBOX_RFI"))
            .unwrap_or(false),
    )
}

/// `takes_rfi`, with Vulkan video taking it when `vulkan` says so and VideoToolbox when
/// `videotoolbox` does.
pub(in crate::stream) fn takes_rfi_when(
    backend: Hardware,
    vulkan: bool,
    videotoolbox: bool,
) -> bool {
    matches!(
        backend,
        Hardware::D3d11(_) | Hardware::Vaapi | Hardware::None
    ) || vulkan && matches!(backend, Hardware::Vulkan(_))
        || videotoolbox && is_videotoolbox(backend)
}

/// VideoToolbox, which exists on macOS and iOS.
fn is_videotoolbox(backend: Hardware) -> bool {
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    return matches!(backend, Hardware::VideoToolbox);
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "tvos")))]
    {
        let _ = backend;
        false
    }
}

/// Four slices shortened software H.264 decode at both CPU budgets. HEVC's tail
/// sometimes grew, so a mixed offer keeps the one-slice default too. The actual
/// decoder opens after ANNOUNCE. An empty HEVC/AV1 probe says nothing about H.264.
pub(super) fn software_slices(formats: u32, cores: usize, requested: Option<bool>) -> bool {
    requested.unwrap_or(cores > 1 && formats == VIDEO_FORMAT_H264)
}

/// The decoder's `CAPABILITY_*` for the launch.
pub(in crate::stream) fn video_capabilities(
    base: &color_probe::Base,
    software: bool,
    rfi: bool,
    slices: bool,
    cores: usize,
) -> u32 {
    let family = |mask: u32| {
        let mut backends = base
            .backends
            .iter()
            .filter(|&&(format, _)| format & mask != 0)
            .peekable();
        backends.peek().is_some() && backends.all(|&(_, backend)| takes_rfi(backend))
    };
    let mut capabilities = 0;
    if rfi && family(VIDEO_FORMAT_MASK_H265) {
        capabilities |= CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC;
    }
    if rfi && family(VIDEO_FORMAT_MASK_AV1) {
        capabilities |= CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1;
    }
    if software && slices {
        capabilities |= capability_slices_per_frame(cores.clamp(1, 4) as u8);
    }
    capabilities
}

/// The setting, unless `NIGHTJAR_EARLY_DECODE` is `1` or `0` (for measurement runs).
pub(in crate::stream) fn early_decode(setting: bool) -> bool {
    match std::env::var("NIGHTJAR_EARLY_DECODE").as_deref() {
        Ok("1") => true,
        Ok("0") => false,
        _ => setting,
    }
}
