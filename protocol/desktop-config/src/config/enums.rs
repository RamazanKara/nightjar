//! Desktop settings choice enums and localized label helpers.

use nightjar_policy::video_pacing::FramePacingMode;
use serde::{Deserialize, Serialize};

use super::labels;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodecPreference {
    Auto,
    H264,
    Hevc,
    Av1,
    PyroWave,
    PyroWave444,
}

impl CodecPreference {
    pub fn is_pyrowave(self) -> bool {
        matches!(self, Self::PyroWave | Self::PyroWave444)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioChannels {
    Stereo,
    Surround51,
    Surround71,
    /// Offered where the output plays it (`stream::offers_714`); asked for only from a PC that
    /// reports it.
    Surround714,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowMode {
    /// Exclusive fullscreen at the stream's mode when the display has it.
    Fullscreen,
    /// A borderless window covering the display.
    Borderless,
    Windowed,
    /// macOS: a borderless fullscreen on a Space of its own (`sdl::fullscreen_spaces`), with
    /// swiping, Mission Control and screen sharing; elsewhere, and until Nightjar restarts with
    /// it, Borderless.
    Space,
}

/// Saved by name. A build from before `Automatic` cannot read that value: its settings loader
/// leaves out only this key (`store::keep_readable_settings`), which then reads as its default.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseMode {
    /// The pointer is captured and moves relatively, for games.
    Capture,
    /// The local pointer is the host's pointer, for the desktop.
    Absolute,
    /// Desktop pointer while the PC shows its cursor free, Captured while a game hides, locks or
    /// keeps re-centring it (`nightjar_policy::cursor_mode`); Captured on a PC that cannot report
    /// its cursor (`Feature::AutomaticMouse`). A value written by a newer Nightjar reads as this
    /// too. Keep it last: serde wants the catch-all there.
    #[serde(other)]
    Automatic,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoScaling {
    #[default]
    Fit,
    Fill,
    Stretch,
    Native,
}

impl VideoScaling {
    pub fn label(self) -> &'static str {
        match self {
            Self::Fit => labels::FIT,
            Self::Fill => labels::FILL_CROP,
            Self::Stretch => labels::STRETCH,
            Self::Native => labels::NATIVE_PIXELS,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnalogScrolling {
    Off,
    #[default]
    Right,
    Left,
}

/// The controller chord that leaves the stream (V+ PC's gamepad quit combo). Off by default, as on
/// Android: Start+Select+LB+RB opens the Control Center on every client unless it is chosen here
/// ([`crate::gamepad_types::menu_also_mask`]). Settings saved before 8.1 keep it as their choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GamepadQuitCombo {
    #[default]
    Off,
    StartSelectLbRb,
    SelectLbRbY,
    StartLbRbA,
    StartLbRbB,
    LbRbXY,
    LbRbAB,
}

impl GamepadQuitCombo {
    /// Every combination, without Off. Their names follow the connected controller
    /// (`glyphs::Style::quit_combo`).
    pub const ALL: [Self; 6] = [
        Self::StartSelectLbRb,
        Self::SelectLbRbY,
        Self::StartLbRbA,
        Self::StartLbRbB,
        Self::LbRbXY,
        Self::LbRbAB,
    ];
}

/// "Buttons to show/hide the Control Center": the controller chord that opens the Control Center and
/// closes it again. Start+Select (Start+Back) by default, as before the setting; Unset leaves the
/// menu to Hold Guide, the Back button and the keyboard. The others are the quit combos, never the
/// chosen one ([`crate::gamepad_types::menu_combo_mask`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Option<String>")]
pub enum GamepadMenuCombo {
    Unset,
    #[default]
    StartSelect,
    StartSelectLbRb,
    SelectLbRbY,
    StartLbRbA,
    StartLbRbB,
    LbRbXY,
    LbRbAB,
}

impl GamepadMenuCombo {
    /// In the order the picker lists them.
    pub const ALL: [Self; 8] = [
        Self::Unset,
        Self::StartSelect,
        Self::StartSelectLbRb,
        Self::SelectLbRbY,
        Self::StartLbRbA,
        Self::StartLbRbB,
        Self::LbRbXY,
        Self::LbRbAB,
    ];

    /// The quit combo with the same buttons; None for Unset and Start+Select.
    pub fn quit(self) -> Option<GamepadQuitCombo> {
        match self {
            Self::Unset | Self::StartSelect => None,
            Self::StartSelectLbRb => Some(GamepadQuitCombo::StartSelectLbRb),
            Self::SelectLbRbY => Some(GamepadQuitCombo::SelectLbRbY),
            Self::StartLbRbA => Some(GamepadQuitCombo::StartLbRbA),
            Self::StartLbRbB => Some(GamepadQuitCombo::StartLbRbB),
            Self::LbRbXY => Some(GamepadQuitCombo::LbRbXY),
            Self::LbRbAB => Some(GamepadQuitCombo::LbRbAB),
        }
    }
}

/// A saved value. A test build of the setting saved Start+Select as `null`; a name this version
/// does not know is Start+Select too, as the setting's default.
impl From<Option<String>> for GamepadMenuCombo {
    fn from(saved: Option<String>) -> Self {
        match saved.as_deref() {
            Some("Unset") => Self::Unset,
            Some("StartSelectLbRb") => Self::StartSelectLbRb,
            Some("SelectLbRbY") => Self::SelectLbRbY,
            Some("StartLbRbA") => Self::StartLbRbA,
            Some("StartLbRbB") => Self::StartLbRbB,
            Some("LbRbXY") => Self::LbRbXY,
            Some("LbRbAB") => Self::LbRbAB,
            _ => Self::StartSelect,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DecoderPreference {
    Auto,
    Software,
}

/// PyroWave defaults to `Gpu` on a Mac with Apple silicon, the SDK's native Metal decoder in
/// release builds: less than a third of the CPU decoder's delay at 4K (docs/pyrowave-decode.md). If
/// the GPU is unavailable, the stream falls back to `Cpu` with a notice (`pyrowave_mode::mac_choice`).
/// Intel Macs, iOS and tvOS have no GPU decoder and default to `Cpu`.
/// On Windows and Linux, `Gpu` uses Vulkan and is the default (the ABBAs in docs/pyrowave-decode.md:
/// lower `receive_to_present_ms` at p50 and p95 and no lower fps on every leg). A Linux client
/// without `libpyrowave-shared.so` (a source build; `package-linux.sh -s` ships it) fails the probe
/// like a Windows one without the DLL: PyroWave is not offered, with the reason and the way out
/// (switch to `Cpu`); every other codec works.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PyroWaveDecoder {
    #[cfg_attr(
        any(
            all(target_os = "macos", not(target_arch = "aarch64")),
            target_os = "ios",
            target_os = "tvos"
        ),
        default
    )]
    Cpu,
    #[cfg_attr(
        not(any(
            all(target_os = "macos", not(target_arch = "aarch64")),
            target_os = "ios",
            target_os = "tvos"
        )),
        default
    )]
    Gpu,
}

impl PyroWaveDecoder {
    pub fn label(self) -> &'static str {
        match self {
            Self::Cpu => labels::CPU,
            Self::Gpu => labels::GPU,
        }
    }
}

/// "Native decoders" in Video. Automatic uses FFmpeg on Windows. On Linux it tries
/// VA-API after checking the codec once per GPU and driver version. On tries every
/// eligible native decoder without the check. Off and fallback use FFmpeg.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeDecoding {
    #[default]
    Automatic,
    On,
    Off,
}

impl NativeDecoding {
    pub const ALL: [Self; 3] = [Self::Automatic, Self::On, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => labels::AUTOMATIC,
            Self::On => labels::ON,
            Self::Off => labels::OFF,
        }
    }
}

/// Whether Nightjar asks AMD's Linux Mesa drivers for low-latency VCN decoding (`lowlatencydec`
/// in `AMD_DEBUG` and `RADV_PERFTEST`), read at process start before Mesa loads. `Automatic`
/// leaves it off when a system battery is present (avoiding ~4 W of extra APU power from pinning
/// memory clocks on handhelds and laptops) and turns it on for plugged-in desktops without a
/// battery; `On` and `Off` override that choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AmdLowLatencyDecode {
    #[default]
    Automatic,
    On,
    Off,
}

impl AmdLowLatencyDecode {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))] // the menu is drawn only on Linux
    pub const ALL: [Self; 3] = [Self::Automatic, Self::On, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => labels::AUTOMATIC,
            Self::On => labels::ON,
            Self::Off => labels::OFF,
        }
    }
}

/// How much sound the output takes at a time ("Sound output delay"): `Short` is about 5 ms, `Normal`
/// the system's own 10 ms. `Automatic` is what each output has proven to keep up with: short for
/// PipeWire and Windows' own surround output, normal for standard Windows playback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SoundPeriod {
    #[default]
    Automatic,
    Short,
    Normal,
}

impl SoundPeriod {
    pub const ALL: [Self; 3] = [Self::Automatic, Self::Short, Self::Normal];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => labels::AUTOMATIC,
            Self::Short => labels::SHORT,
            Self::Normal => labels::NORMAL,
        }
    }

    /// Whether to ask for the short period: the environment's `1` or `0`, else this choice, where
    /// `automatic` is what the output gets by itself.
    pub fn is_short(self, env_value: Option<&str>, automatic: bool) -> bool {
        match (env_value.map(str::trim), self) {
            (Some("1"), _) => true,
            (Some("0"), _) => false,
            (_, Self::Short) => true,
            (_, Self::Normal) => false,
            (_, Self::Automatic) => automatic,
        }
    }
}

/// Stereo Hi-Res PCM sample rate choice ("Sound quality"); Linux only for now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundQuality {
    #[default]
    Standard,
    Hz88200,
    Hz96000,
    Hz176400,
    Hz192000,
}

impl SoundQuality {
    pub const ALL: [Self; 5] = [
        Self::Standard,
        Self::Hz88200,
        Self::Hz96000,
        Self::Hz176400,
        Self::Hz192000,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Standard => "Standard (48 kHz)",
            Self::Hz88200 => "88.2 kHz",
            Self::Hz96000 => "96 kHz",
            Self::Hz176400 => "176.4 kHz",
            Self::Hz192000 => "192 kHz",
        }
    }

    pub fn pcm_format(self) -> Option<rubylight_protocol::audio_ext::PcmFormat> {
        let rate_hz = match self {
            Self::Standard => return None,
            Self::Hz88200 => 88_200,
            Self::Hz96000 => 96_000,
            Self::Hz176400 => 176_400,
            Self::Hz192000 => 192_000,
        };
        Some(rubylight_protocol::audio_ext::PcmFormat { rate_hz, bits: 24 })
    }
}

/// Live rate verification reported by the PC (never inferred from the dropdown choice).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundQualityStatus {
    Exact,
    Converted,
}

impl SoundQualityStatus {
    pub fn from_host(value: Option<&str>) -> Option<Self> {
        match value {
            Some("exact") => Some(Self::Exact),
            Some("converted") => Some(Self::Converted),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Exact => "Exact",
            Self::Converted => "Converted",
        }
    }
}

/// Whether Nightjar reads a Steam Controller (2026) itself. `Automatic` leaves it to Steam Input
/// under Steam or Gamescope and reads it everywhere else; `On` and `Off` override that choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum SteamControllerDirect {
    #[default]
    Automatic,
    On,
    Off,
}

impl SteamControllerDirect {
    pub const ALL: [Self; 3] = [Self::Automatic, Self::On, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => labels::AUTOMATIC,
            Self::On => labels::ON,
            Self::Off => labels::OFF,
        }
    }
}

/// What draws the window on Linux (Windows always draws with Direct3D 11). `Auto` starts on OpenGL,
/// where VAAPI pictures arrive zero-copy (`dmabuf`), unless a saved setting needs SDL's "gpu"
/// renderer, and moves to it when a stream needs it (`handheld::renderer_switch`); `OpenGl` never
/// leaves OpenGL, so such a stream is refused; `Gpu` draws with the GPU renderer from the start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Renderer {
    #[default]
    Auto,
    OpenGl,
    Gpu,
}

impl Renderer {
    pub const ALL: [Self; 3] = [Self::Auto, Self::OpenGl, Self::Gpu];

    /// The menu's name; the two renderers are named as their APIs, in every language.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => labels::AUTOMATIC,
            Self::OpenGl => "OpenGL",
            Self::Gpu => "GPU (Vulkan)",
        }
    }
}

/// Where Nightjar shows itself on Linux (`kms`): `Automatic` opens a window on the desktop, or,
/// with no Wayland or X11 session (a console or kiosk box), draws straight to the display through
/// DRM KMS; `Desktop` and `Kms` choose one. `--kms` and `--no-kms` choose for one start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DisplayOutput {
    #[default]
    Automatic,
    Desktop,
    Kms,
}

impl DisplayOutput {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))] // the menu is drawn only on Linux
    pub const ALL: [Self; 3] = [Self::Automatic, Self::Desktop, Self::Kms];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => labels::AUTOMATIC,
            Self::Desktop => labels::DESKTOP,
            Self::Kms => labels::STRAIGHT_TO_DISPLAY,
        }
    }
}

/// Which GPU draws and decodes on a Windows PC with two (`gpu_adapters`), for the whole app:
/// Automatic is Windows' choice, unless YUV 4:4:4 is asked for and only the high-performance GPU
/// decodes it; the others are Windows' per-app preference, set for Nightjar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GraphicsCard {
    #[default]
    Automatic,
    PowerSaving,
    HighPerformance,
}

impl GraphicsCard {
    #[cfg_attr(not(windows), allow(dead_code))] // the menu is drawn only on Windows
    pub const ALL: [Self; 3] = [Self::Automatic, Self::PowerSaving, Self::HighPerformance];

    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => labels::AUTOMATIC,
            Self::PowerSaving => labels::POWER_SAVING,
            Self::HighPerformance => labels::HIGH_PERFORMANCE,
        }
    }
}

/// How Tear-free VRR (`vrr_tear_free`, Windows) waits for a scan under way, "Whole frames under
/// The name of a radial wheel hold button in the settings.
pub fn radial_wheel_button_label(button: nightjar_policy::radial_wheel::HoldButton) -> &'static str {
    use nightjar_policy::radial_wheel::HoldButton;
    match button {
        HoldButton::Start => crate::strings::en("Start"),
        HoldButton::Guide => crate::strings::en("Guide"),
    }
}

/// The name of a use of the Siri Remote in the settings.
pub fn siri_remote_use_label(kind: nightjar_policy::siri_remote::Use) -> &'static str {
    use nightjar_policy::siri_remote::Use;
    match kind {
        Use::Default => labels::DEFAULT,
        Use::Mouse => labels::MOUSE,
        Use::TvRemote => labels::TV_REMOTE_MODE,
    }
}

/// The name of a rumble feel in the settings.
pub fn rumble_feel_label(feel: nightjar_policy::rumble::RumbleFeel) -> &'static str {
    use nightjar_policy::rumble::RumbleFeel;
    match feel {
        RumbleFeel::Off => labels::OFF,
        RumbleFeel::Standard => labels::STANDARD,
        RumbleFeel::Strong => labels::STRONG,
        RumbleFeel::Subtle => labels::SUBTLE,
    }
}

/// Frame pacing without VRR, Android's `frame_pacing` (`FramePacingPolicy`): how decoded pictures
/// wait for the display. `stream::present` applies it; with VRR it does not apply, as on Android.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FramePacing {
    /// Like `Latency`, and no picture is ever held back either: not in a queue after repeated
    /// pictures, not for the one before it, not for Fractional V-Sync. Motion can be less even.
    /// The files hold it as `Latency` and a key of its own (`migrate::split_ultra`), so that a
    /// version before 8.1.3 reads that.
    Ultra,
    /// The pacing before this setting: the newest picture at each refresh, or each picture at once
    /// with V-Sync off. Adds no delay.
    Latency,
    /// V-Sync whatever the V-Sync setting says: the newest picture at each refresh, no tearing.
    Balanced,
    /// V-Sync, and no more pictures a second than the stream's frame rate: a picture that comes
    /// early waits for its slot (at most one frame) instead of replacing the one before it.
    CapFps,
    /// V-Sync, every picture in turn, one a refresh: a picture is skipped only once it is more
    /// than a frame old and a newer one is due.
    Smoothness,
}

impl From<FramePacing> for FramePacingMode {
    fn from(pacing: FramePacing) -> Self {
        match pacing {
            FramePacing::Ultra | FramePacing::Latency => Self::MinLatency,
            FramePacing::Balanced => Self::Balanced,
            FramePacing::CapFps => Self::CapFps,
            FramePacing::Smoothness => Self::MaxSmoothness,
        }
    }
}

impl Default for FramePacing {
    fn default() -> Self {
        Self::STANDARD
    }
}

impl FramePacing {
    /// What a new install starts with: Balanced on Windows, where it is more even for up to
    /// half a refresh of delay.
    /// Low latency elsewhere: on Wayland and with Vulkan its queue is the more even of the two.
    pub const STANDARD: Self = if cfg!(windows) {
        Self::Balanced
    } else {
        Self::Latency
    };

    /// The choices on this platform. Apple's displays have no `Ultra`: nothing there tells it from
    /// `Latency`, which one saved elsewhere reads as.
    pub const ALL: &'static [Self] = if cfg!(target_vendor = "apple") {
        &[
            Self::Latency,
            Self::Balanced,
            Self::CapFps,
            Self::Smoothness,
        ]
    } else {
        &[
            Self::Ultra,
            Self::Latency,
            Self::Balanced,
            Self::CapFps,
            Self::Smoothness,
        ]
    };

    /// The choice this platform's list marks for it.
    pub fn offered(self) -> Self {
        self.among(Self::ALL)
    }

    /// Itself where `choices` has it, else `Latency`: only `Ultra` is ever missing.
    pub(crate) fn among(self, choices: &[Self]) -> Self {
        if choices.contains(&self) {
            self
        } else {
            Self::Latency
        }
    }

    pub fn label(self) -> &'static str {
        match self.offered() {
            Self::Ultra => labels::ULTRA_LOW_LATENCY,
            Self::Latency => labels::LOW_LATENCY,
            Self::Balanced => labels::BALANCED,
            Self::CapFps => labels::BALANCED_FPS_LIMIT,
            Self::Smoothness => labels::SMOOTHEST_VIDEO,
        }
    }

    /// Every mode but `Ultra` and `Latency` waits for the refresh.
    pub fn forces_vsync(self) -> bool {
        !matches!(self, Self::Ultra | Self::Latency)
    }

    /// Whether no picture may be held back for another's sake.
    pub fn never_holds(self) -> bool {
        self.offered() == Self::Ultra
    }
}

/// macOS only: what physical Command keys send during a stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacCommandKey {
    /// Send Command as the Windows key when Send system keys is on (or as Alt when Swap Command
    /// and Option is enabled); otherwise Command stays with this Mac.
    #[default]
    Default,
    /// Send Command as Ctrl so copy, paste and undo work as on a Mac.
    Ctrl,
}

impl MacCommandKey {
    pub const ALL: [Self; 2] = [Self::Default, Self::Ctrl];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => labels::WINDOWS_KEY,
            Self::Ctrl => labels::CTRL,
        }
    }
}

/// Microphone echo cancellation, Android's `list_mic_echo_cancel` (`MicProcessing.Echo`):
/// automatic leaves it off only when this device plays through headphones or a headset.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MicEcho {
    #[default]
    Auto,
    On,
    Off,
}

impl MicEcho {
    pub const ALL: [Self; 3] = [Self::Auto, Self::On, Self::Off];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => labels::AUTOMATIC,
            Self::On => labels::ON,
            Self::Off => labels::OFF,
        }
    }

    /// Whether echo cancellation runs: `private_output` is a playback device that keeps the
    /// stream's sound out of the microphone (headphones, a headset), when that is known.
    pub fn wanted(self, private_output: bool) -> bool {
        self == Self::On || (self == Self::Auto && !private_output)
    }
}

/// "Theme" (Android's `ThemeChoice`): System follows the system's light or dark setting, Light is
/// the day look even on a dark system, Dark is the night look, OLED black its black-surfaced
/// variant. High contrast wins over all four. Dark by default: the look desktop Nightjar had
/// before the choice.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    System,
    #[default]
    Dark,
    Oled,
    /// Last, as in Android's `ThemeChoice`, so the stored values of the older choices stay.
    Light,
}

impl Theme {
    pub const ALL: [Self; 4] = [Self::System, Self::Dark, Self::Oled, Self::Light];

    /// Android's `theme_choice_names`.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => labels::SYSTEM,
            Self::Dark => labels::DARK,
            Self::Oled => labels::OLED_BLACK,
            Self::Light => labels::LIGHT,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum QualityMode {
    #[default]
    Off,
    Motion,
    Detail,
    Battery,
}

impl QualityMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => labels::OFF,
            Self::Motion => labels::PREFER_MOTION,
            Self::Detail => labels::PREFER_DETAIL,
            Self::Battery => labels::SAVE_POWER,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredUpscaling")]
pub enum Upscaling {
    #[default]
    Bilinear,
    Fsr1,
    Sgsr1,
    /// The GPU vendor's video super resolution and, on NVIDIA, RTX Video HDR (`stream::enhance`);
    /// offered only where the probe finds them (Direct3D 11).
    Ai,
    /// macOS 13+ and iOS 16+ MetalFX spatial scaler, offered after a device probe.
    MetalFx,
}

/// How a stored upscaling reads: the removed Temporal (SGSR 2) choice, in the settings file and in every
/// PC, game and profile layer, becomes SGSR 1.
#[derive(Deserialize)]
enum StoredUpscaling {
    Bilinear,
    Fsr1,
    Sgsr1,
    Sgsr2,
    Ai,
    MetalFx,
}

impl From<StoredUpscaling> for Upscaling {
    fn from(stored: StoredUpscaling) -> Self {
        match stored {
            StoredUpscaling::Bilinear => Self::Bilinear,
            StoredUpscaling::Fsr1 => Self::Fsr1,
            StoredUpscaling::Sgsr1 | StoredUpscaling::Sgsr2 => Self::Sgsr1,
            StoredUpscaling::Ai => Self::Ai,
            StoredUpscaling::MetalFx => Self::MetalFx,
        }
    }
}

impl Upscaling {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bilinear => "Bilinear",
            Self::Fsr1 => "FSR 1",
            Self::Sgsr1 => "SGSR 1",
            Self::Ai => labels::AI_ENHANCEMENT,
            Self::MetalFx => "MetalFX",
        }
    }

    /// The shader upscalers (`stream::upscale`), which take the sharpness setting.
    pub fn is_shader(self) -> bool {
        matches!(self, Self::Fsr1 | Self::Sgsr1)
    }
}

/// What the performance overlay shows while it is on, stored as Android's
/// `performance_overlay_mode` values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayMode {
    /// Compact's three numbers without their labels, in smaller text: for an overlay that stays on.
    Micro,
    /// Six lines of stream measurements, with the host's CPU and GPU when it offers them.
    #[serde(alias = "expanded")]
    Statistics,
    /// Every measurement and decoder diagnostic, with each GPU's readings in full.
    #[serde(alias = "advanced")]
    Debug,
    /// One line: rendered FPS, network round trip and frame loss behind a health mark. Also
    /// what an unknown value reads as, as Android's `normalizeMode`; keep it last: serde wants
    /// the catch-all there.
    #[default]
    #[serde(other)]
    Compact,
}

impl OverlayMode {
    /// Micro or Compact: one line behind the health mark, without the host's hardware readings.
    pub fn one_line(self) -> bool {
        matches!(self, Self::Micro | Self::Compact)
    }

    pub const ALL: [Self; 4] = [Self::Micro, Self::Compact, Self::Statistics, Self::Debug];

    pub fn label(self) -> &'static str {
        match self {
            Self::Micro => labels::MICRO,
            Self::Compact => labels::COMPACT,
            Self::Statistics => labels::STATISTICS,
            Self::Debug => labels::DEBUG,
        }
    }
}

/// The corner the performance overlay sits in, stored as Android's
/// `performance_overlay_position` values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayCorner {
    TopRight,
    BottomLeft,
    BottomRight,
    /// Also what an unknown value reads as; keep it last: serde wants the catch-all there.
    #[default]
    #[serde(other)]
    TopLeft,
}

impl OverlayCorner {
    pub const ALL: [Self; 4] = [
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::TopLeft => labels::TOP_LEFT,
            Self::TopRight => labels::TOP_RIGHT,
            Self::BottomLeft => labels::BOTTOM_LEFT,
            Self::BottomRight => labels::BOTTOM_RIGHT,
        }
    }
}

/// Frame generation on this device, stored as Android's `list_frame_generation` values
/// (`nightjar_core::frame_gen::Method` by name, and off).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameGeneration {
    /// The fastest search that is right on this graphics chip.
    Automatic,
    /// Nightjar's own search, in a shader.
    Own,
    /// The search built into the graphics chip or its driver.
    Chip,
    /// Also what an unknown value reads as; keep it last: serde wants the catch-all there.
    #[default]
    #[serde(other)]
    Off,
}

impl FrameGeneration {
    pub const ALL: [Self; 4] = [Self::Off, Self::Automatic, Self::Own, Self::Chip];

    pub fn on(self) -> bool {
        self != Self::Off
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => labels::OFF,
            Self::Automatic => labels::AUTOMATIC,
            Self::Own => labels::NIGHTJARS_OWN,
            Self::Chip => labels::GRAPHICS_CHIPS_OWN,
        }
    }

    /// The choices for this device. The graphics chip's own is left out where the system offers no
    /// search of one, unless it is `selected` already. Whether it works is known at a stream's start,
    /// which says so and uses Nightjar's own instead.
    pub fn offered(selected: Self) -> impl Iterator<Item = Self> {
        Self::offered_where(selected, chip_may_search())
    }

    fn offered_where(selected: Self, chip: bool) -> impl Iterator<Item = Self> {
        (Self::ALL.into_iter()).filter(move |&each| each != Self::Chip || chip || selected == each)
    }
}

/// Linux has a chip's own search only in NVIDIA's driver (`VK_NV_optical_flow`); Windows (Direct3D 12)
/// and Apple (VideoToolbox) bring one for any chip.
fn chip_may_search() -> bool {
    #[cfg(target_os = "linux")]
    {
        static NVIDIA: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            std::path::Path::new("/proc/driver/nvidia/version").exists()
        });
        *NVIDIA
    }
    #[cfg(not(target_os = "linux"))]
    {
        cfg!(any(windows, target_vendor = "apple"))
    }
}

/// "When Nightjar opens": the setting behind `nightjar_policy::open_play::Opens`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenOnStart {
    #[default]
    Pcs,
    Last,
    Chosen,
}

impl OpenOnStart {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pcs => labels::SHOW_MY_PCS,
            Self::Last => labels::CONTINUE_LAST_GAME,
            Self::Chosen => labels::CHOSEN_GAME,
        }
    }

    pub fn opens(self) -> nightjar_policy::open_play::Opens {
        use nightjar_policy::open_play::Opens;
        match self {
            Self::Pcs => Opens::Pcs,
            Self::Last => Opens::Last,
            Self::Chosen => Opens::Chosen,
        }
    }
}

/// How Home lays out its library rows (Android's `home_view_layout`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HomeLayout {
    /// Every game of a row, line under line.
    Grid,
    /// Every game of a row as a line of its own: a small cover, the title, its store and when it
    /// was last played.
    List,
    /// One line per row, as many covers as fit and an "All N" tile for the rest. Also what an
    /// unknown value reads as; keep it last: serde wants the catch-all there.
    #[default]
    #[serde(other)]
    Rows,
}

impl HomeLayout {
    pub const ALL: [Self; 3] = [Self::Grid, Self::List, Self::Rows];

    pub fn label(self) -> &'static str {
        match self {
            Self::Grid => labels::GRID,
            Self::List => labels::LIST,
            Self::Rows => labels::ROWS,
        }
    }
}

/// Whether Home splits its library by store, by type or by collection (Android's `home_view_group`).
pub use nightjar_policy::console::{HomeGroup, HomeOrder, HomeSort};

/// Desktop localized `.label()` helper for the shared `HomeGroup`, `HomeSort`, and `HomeOrder` enums.
pub trait HomeEnumLabel: Copy {
    fn label(self) -> &'static str;
}

impl HomeEnumLabel for HomeGroup {
    fn label(self) -> &'static str {
        match self {
            Self::Store => labels::STORE,
            Self::Type => labels::TYPE,
            Self::Collection => labels::COLLECTION,
            Self::Installation => labels::INSTALLATION,
            Self::None => labels::NONE,
        }
    }
}

impl HomeEnumLabel for HomeSort {
    fn label(self) -> &'static str {
        match self {
            Self::Title => labels::TITLE,
            Self::LastPlayed => labels::LAST_PLAYED,
            Self::Playtime => labels::PLAY_TIME,
            Self::HostOrder => labels::HOST_ORDER,
        }
    }
}

impl HomeEnumLabel for HomeOrder {
    fn label(self) -> &'static str {
        match self {
            Self::Ascending => labels::ASCENDING,
            Self::Descending => labels::DESCENDING,
        }
    }
}

/// The size of Home's covers (Android's `home_view_size`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardSize {
    Small,
    Large,
    /// Also what an unknown value reads as; keep it last: serde wants the catch-all there.
    #[default]
    #[serde(other)]
    Medium,
}

impl CardSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    pub fn label(self) -> &'static str {
        match self {
            Self::Small => labels::SMALL,
            Self::Medium => labels::MEDIUM,
            Self::Large => labels::LARGE,
        }
    }

    /// A cover's widest against the medium one's, as on Android.
    pub fn scale(self) -> f32 {
        match self {
            Self::Small => 0.75,
            Self::Medium => 1.0,
            Self::Large => 1.3,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReduceMotion {
    Reduce,
    Full,
    /// Reduce when the operating system asks for it (Windows: animations off). A value written
    /// by a newer Nightjar reads as this too, instead of dropping every setting. Keep it last:
    /// serde wants the catch-all there.
    #[default]
    #[serde(other)]
    System,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    English,
    German,
    Spanish,
    French,
    Italian,
    Japanese,
    Korean,
    Polish,
    PortugueseBrazil,
    Russian,
    Turkish,
    Ukrainian,
    Vietnamese,
    ChineseSimplified,
    ChineseTraditional,
    /// The system's language when Nightjar has it, else English; also what an unknown value
    /// from a newer Nightjar reads as. Keep it last: serde wants the catch-all there.
    #[default]
    #[serde(other)]
    System,
}

impl Language {
    /// The choices in the settings, System default first.
    pub const ALL: [Language; 16] = [
        Language::System,
        Language::English,
        Language::German,
        Language::Spanish,
        Language::French,
        Language::Italian,
        Language::Japanese,
        Language::Korean,
        Language::Polish,
        Language::PortugueseBrazil,
        Language::Russian,
        Language::Turkish,
        Language::Ukrainian,
        Language::Vietnamese,
        Language::ChineseSimplified,
        Language::ChineseTraditional,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum HostDisplay {
    #[default]
    HostDefault,
    Exclusive,
    ExtendedPrimary,
    Extended,
    ExtendedIsolated,
    ExtendedPrimaryIsolated,
    Physical,
}

/// The video FEC this client asks for (`rlFecPercentage` from Rubylight, `x-ml-video.fecPercentage`
/// from Foundation Sunshine, at most 100 %): the PC's own, automatic from this device's loss
/// reports, or a fixed share. Other PCs keep their own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ErrorCorrection {
    #[default]
    Host,
    Auto,
    Percent(u8),
}

impl ErrorCorrection {
    /// The fixed shares the settings offer; a hand-edited file may hold any 0-255.
    pub const PERCENTAGES: [u8; 4] =
        nightjar_policy::settings_catalog_gen::ERROR_CORRECTION_PERCENTAGES;
}

impl From<ErrorCorrection> for rubylight_protocol::fec_report::FecChoice {
    fn from(value: ErrorCorrection) -> Self {
        match value {
            ErrorCorrection::Host => Self::Host,
            ErrorCorrection::Auto => Self::Auto,
            ErrorCorrection::Percent(percentage) => Self::Fixed(percentage),
        }
    }
}

/// How workstation keyboard shortcuts are routed between this device and the remote PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkShortcutMode {
    Local,
    Remote,
    #[default]
    Smart,
}

impl WorkShortcutMode {
    pub const ALL: [Self; 3] = [Self::Smart, Self::Local, Self::Remote];

    pub fn label(self) -> &'static str {
        match self {
            Self::Local => labels::WORK_SHORTCUT_LOCAL,
            Self::Remote => labels::WORK_SHORTCUT_REMOTE,
            Self::Smart => labels::WORK_SHORTCUT_SMART,
        }
    }
}

#[cfg(test)]
mod mouse_mode_tests {
    use super::MouseMode;

    /// The three modes keep their saved names; a value from a newer Nightjar reads as Automatic,
    /// so it does not cost the setting.
    #[test]
    fn mouse_modes_keep_their_names_and_a_newer_value_reads_as_automatic() {
        for (mode, name) in [
            (MouseMode::Capture, "\"Capture\""),
            (MouseMode::Absolute, "\"Absolute\""),
            (MouseMode::Automatic, "\"Automatic\""),
        ] {
            assert_eq!(serde_json::to_string(&mode).unwrap(), name);
            assert_eq!(serde_json::from_str::<MouseMode>(name).unwrap(), mode);
        }
        assert_eq!(
            serde_json::from_str::<MouseMode>("\"Touchpad\"").unwrap(),
            MouseMode::Automatic
        );
    }
}

#[cfg(test)]
mod frame_generation_tests {
    use super::FrameGeneration::{self, *};

    #[test]
    fn the_chips_own_search_is_offered_where_there_may_be_one_or_it_is_chosen() {
        let offered =
            |selected, chip| FrameGeneration::offered_where(selected, chip).collect::<Vec<_>>();
        assert_eq!(offered(Off, true), FrameGeneration::ALL);
        assert_eq!(offered(Own, false), [Off, Automatic, Own]);
        assert_eq!(offered(Chip, false), FrameGeneration::ALL);
    }
}
