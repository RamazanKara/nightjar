//! Stream presets, Android's `StreamPreset`: one-tap sets of resolution, frame rate, bitrate, frame
//! pacing, upscaling, VRR and performance settings. The codec, HDR and 4:4:4 choices stay as they
//! are, and a PC's profile still takes priority over them.
//!
//! What both platforms share is here: which values a preset sets and when the settings read as
//! one. Each platform maps them onto its own settings. Bitrate, VRR and upscaling go back to their
//! defaults: on Android the codec's bitrate for the preset's size and rate, VRR off and no
//! upscaling; on desktop Automatic bitrate, VRR where the display has it and bilinear scaling. The
//! resolution is this screen's own, or two thirds of it for Wi-Fi / Away
//! ([`crate::resolution_scale::scaled`] at [`WIFI_AWAY_SCALE`]).

/// A stream preset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Preset {
    /// This screen's resolution at its top refresh rate, with every latency setting on: for games.
    Native,
    /// This screen's resolution at 60 fps, balanced pacing: for reading and work on the PC's desktop.
    DesktopText,
    /// Ultra-low-latency enthusiast profile: native resolution & top refresh rate, V-Sync off
    /// (desktop) or VRR on (Android), tightest decode queue, and every latency switch on.
    Enthusiast,
    /// This screen's resolution at its top refresh rate, paced for the smoothest picture.
    SmoothTv,
    /// Two thirds of this screen's resolution at 60 fps, balanced pacing: for a weaker network.
    WifiAway,
    /// This screen's resolution at 30 fps, with the panel slowed to match and the GPU left alone.
    BatterySaver,
}

/// Frame pacing as a preset sets it (Android's `frame_pacing` values).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pacing {
    /// The newest picture at each refresh: the lowest latency.
    Latency,
    /// No more pictures a second than the stream's frame rate.
    CapFps,
    /// One picture per refresh, the newest: even motion for about a refresh more latency.
    Balanced,
    /// Every picture waits for a refresh: the smoothest motion, for more latency.
    Smoothness,
}

impl Pacing {
    /// Android's saved `frame_pacing` value.
    pub fn key(self) -> &'static str {
        match self {
            Self::Latency => "latency",
            Self::CapFps => "cap-fps",
            Self::Balanced => "balanced",
            Self::Smoothness => "smoothness",
        }
    }
}

/// Battery saver's frame rate.
pub const BATTERY_SAVER_FPS: u32 = 30;

/// Desktop text's and Wi-Fi / Away's frame rate, never above the screen's top rate.
pub const CAPPED_FPS: u32 = 60;

/// Wi-Fi / Away's resolution: two thirds of this screen's (a [`crate::resolution_scale`] step).
pub const WIFI_AWAY_SCALE: u32 = 67;

/// The power settings only Android has: they make a preset Custom only where they exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Power {
    /// Slow the panel to the stream's frame rate (`checkbox_reduce_refresh_rate`).
    pub reduce_refresh: bool,
    /// Ask the decoder for its performance mode (`checkbox_codec_performance`).
    pub codec_performance: bool,
    /// Keep the GPU at its top clocks (`checkbox_gpu_max_clocks`).
    pub gpu_max_clocks: bool,
}

/// The settings a preset is compared with, as the platform reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Current {
    /// The resolution as a share of this screen's: `Some(100)` for its own, `Some(67)` for two
    /// thirds, `None` for any other size.
    pub resolution_scale: Option<u32>,
    /// The screen's top rate as a stream frame rate ([`stream_frame_rate`]), where the platform
    /// knows it; Desktop text and Wi-Fi / Away never stream above it.
    pub screen_fps: Option<u32>,
    /// The frame rate follows the screen's top refresh rate.
    pub fps_follows_screen: bool,
    /// The fixed frame rate, where it doesn't follow the screen.
    pub fps: u32,
    /// The bitrate is the default for this resolution, frame rate and codec.
    pub default_bitrate: bool,
    /// VRR state when the display offers it (`None` when VRR is not offered, where any saved value
    /// matches every preset).
    pub vrr: Option<bool>,
    /// Upscaling is at its default.
    pub default_upscaling: bool,
    /// The frame pacing, where it is one a preset sets.
    pub pacing: Option<Pacing>,
    /// The client's own default pacing. Native sets Low latency, and settings nobody changed
    /// still read as Native.
    pub standard_pacing: Pacing,
    /// Whether the platform's aggressive ultra-low-latency toggle is active (V-Sync off on
    /// desktop; VRR on where offered on Android). Distinguishes [`Preset::Enthusiast`] from
    /// [`Preset::Native`].
    pub ultra_low_latency: bool,
    /// Every latency switch this platform has is on.
    pub latency_switches_on: bool,
    /// Android's power settings; `None` on a platform without them.
    pub power: Option<Power>,
}

impl Preset {
    /// The presets in the chips' order; [`chosen`] takes the first that matches.
    pub const ALL: [Self; 6] = [
        Self::Native,
        Self::DesktopText,
        Self::Enthusiast,
        Self::SmoothTv,
        Self::WifiAway,
        Self::BatterySaver,
    ];

    /// Its name, as the chips show it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Native => "Native (recommended)",
            Self::DesktopText => "Desktop text",
            Self::Enthusiast => "Enthusiast",
            Self::SmoothTv => "Smooth TV",
            Self::WifiAway => "Wi-Fi / Away",
            Self::BatterySaver => "Battery saver",
        }
    }

    /// The frame rate it streams at: `None` for the screen's own top refresh rate
    /// ([`stream_frame_rate`]). Desktop text's and Wi-Fi / Away's 60 fps is never above `screen_fps`, the screen's
    /// top rate where the platform knows it.
    pub fn fps(self, screen_fps: Option<u32>) -> Option<u32> {
        match self {
            Self::Native | Self::Enthusiast | Self::SmoothTv => None,
            Self::DesktopText | Self::WifiAway => {
                Some(screen_fps.map_or(CAPPED_FPS, |top| CAPPED_FPS.min(top.max(1))))
            }
            Self::BatterySaver => Some(BATTERY_SAVER_FPS),
        }
    }

    /// Its resolution as a share of this screen's, in percent ([`crate::resolution_scale`]).
    pub fn resolution_scale(self) -> u32 {
        match self {
            Self::WifiAway => WIFI_AWAY_SCALE,
            Self::Native
            | Self::DesktopText
            | Self::Enthusiast
            | Self::SmoothTv
            | Self::BatterySaver => 100,
        }
    }

    pub fn pacing(self) -> Pacing {
        match self {
            Self::Native | Self::Enthusiast => Pacing::Latency,
            Self::SmoothTv => Pacing::Smoothness,
            Self::DesktopText | Self::WifiAway => Pacing::Balanced,
            Self::BatterySaver => Pacing::CapFps,
        }
    }

    /// Whether this preset enables VRR on displays that offer it: Native keeps VRR on, while
    /// Desktop text, Enthusiast (V-Sync off), Smooth TV, Wi-Fi / Away, and Battery saver turn VRR off so their
    /// immediate presentation or fixed-refresh frame pacing is not overridden by VRR.
    pub fn vrr(self) -> bool {
        self == Self::Native
    }

    /// Whether it enables the aggressive ultra-low-latency mode (V-Sync off / tight decode queue).
    pub fn ultra_low_latency(self) -> bool {
        self == Self::Enthusiast
    }

    /// Whether it turns every latency switch back on. The others leave them as they are.
    pub fn sets_latency_switches(self) -> bool {
        matches!(self, Self::Native | Self::Enthusiast)
    }

    /// Android's power settings it sets: Battery saver slows the panel, drops the codec's
    /// performance mode and the GPU's top clocks; the others undo the first two and leave the
    /// clocks, which are opt-in, alone (`None` there).
    pub fn power(self) -> (bool, bool, Option<bool>) {
        match self {
            Self::Native
            | Self::DesktopText
            | Self::Enthusiast
            | Self::SmoothTv
            | Self::WifiAway => (false, true, None),
            Self::BatterySaver => (true, false, Some(false)),
        }
    }

    /// Whether these settings are this preset's.
    pub fn matches(self, current: &Current) -> bool {
        let fps = match self.fps(current.screen_fps) {
            None => current.fps_follows_screen,
            Some(fps) => !current.fps_follows_screen && current.fps == fps,
        };
        let ull_ok = match self {
            Self::Enthusiast => current.ultra_low_latency,
            Self::Native | Self::DesktopText => !current.ultra_low_latency,
            Self::SmoothTv | Self::WifiAway | Self::BatterySaver => true,
        };
        let pacing_ok = current.pacing == Some(self.pacing())
            || self == Self::Native && current.pacing == Some(current.standard_pacing);
        if current.resolution_scale != Some(self.resolution_scale())
            || !fps
            || !current.default_bitrate
            || current.vrr.is_some_and(|on| on != self.vrr())
            || !current.default_upscaling
            || !pacing_ok
            || !ull_ok
        {
            return false;
        }
        if let Some(power) = current.power {
            let (reduce_refresh, codec_performance, gpu_max_clocks) = self.power();
            if power.reduce_refresh != reduce_refresh
                || power.codec_performance != codec_performance
                || gpu_max_clocks.is_some_and(|on| power.gpu_max_clocks != on)
            {
                return false;
            }
        }
        !self.sets_latency_switches() || current.latency_switches_on
    }
}

/// Apple TV's own presets, for a TV that shows 120 Hz: a fixed size and rate the HDMI output can be
/// switched to. Unlike the others they also set the codec and leave out HDR, 4:4:4, 10-bit SDR and
/// what draws frames between frames: SDR in plain HEVC is what every such mode can show and the
/// Apple TV keeps up with at this rate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TvPreset {
    FullHd,
    QuadHd,
}

impl TvPreset {
    pub const ALL: [Self; 2] = [Self::FullHd, Self::QuadHd];

    /// The stream's and the output's size.
    pub fn size(self) -> (u32, u32) {
        match self {
            Self::FullHd => (1920, 1080),
            Self::QuadHd => (2560, 1440),
        }
    }

    pub fn fps(self) -> u32 {
        120
    }

    pub fn pacing(self) -> Pacing {
        Pacing::Latency
    }

    /// As [`Preset::vrr`]: the output runs at a fixed 120 Hz.
    pub fn vrr(self) -> bool {
        false
    }

    /// As [`Preset::ultra_low_latency`]: V-Sync off.
    pub fn ultra_low_latency(self) -> bool {
        true
    }
}

/// The preset these settings are, or `None` for Custom.
pub fn chosen(current: &Current) -> Option<Preset> {
    Preset::ALL
        .into_iter()
        .find(|preset| preset.matches(current))
}

/// The screen's top refresh rate as a stream frame rate, Android's
/// `DisplayFrameRatePolicy.streamFrameRate`: rounded, in the host's 1–1000 Hz launch range.
pub fn stream_frame_rate(panel_hz: f32) -> u32 {
    if panel_hz.is_nan() {
        return 1;
    }
    panel_hz.round().clamp(1.0, 1000.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn native() -> Current {
        Current {
            resolution_scale: Some(100),
            screen_fps: None,
            fps_follows_screen: true,
            fps: 0,
            default_bitrate: true,
            vrr: Some(true),
            default_upscaling: true,
            pacing: Some(Pacing::Latency),
            standard_pacing: Pacing::Latency,
            ultra_low_latency: false,
            latency_switches_on: true,
            power: None,
        }
    }

    /// With Balanced as the client's default (Windows), Native's own Low latency and the
    /// default both read as Native, and as no other preset.
    #[test]
    fn a_tv_preset_is_a_mode_of_its_own_and_reads_as_no_shared_preset() {
        for preset in TvPreset::ALL {
            let (width, height) = preset.size();
            assert_eq!(width * 9, height * 16);
            assert_eq!(preset.fps(), 120);
            // A fixed size is no share of the screen, so none of the others matches it.
            let current = Current {
                resolution_scale: None,
                fps_follows_screen: false,
                fps: preset.fps(),
                ..native()
            };
            assert_eq!(chosen(&current), None);
        }
    }

    #[test]
    fn the_clients_default_pacing_reads_as_native() {
        let balanced = Current {
            pacing: Some(Pacing::Balanced),
            ..native()
        };
        assert_eq!(chosen(&balanced), None, "where Low latency is the default");
        let windows = Current {
            standard_pacing: Pacing::Balanced,
            ..balanced
        };
        assert_eq!(chosen(&windows), Some(Preset::Native));
        for (pacing, reads) in [
            (Pacing::Latency, Some(Preset::Native)),
            (Pacing::Smoothness, None),
            (Pacing::CapFps, None),
        ] {
            let current = Current {
                pacing: Some(pacing),
                ..windows
            };
            assert_eq!(chosen(&current), reads, "{pacing:?}");
        }
        let enthusiast = Current {
            vrr: Some(false),
            ultra_low_latency: true,
            ..windows
        };
        assert_eq!(
            chosen(&enthusiast),
            None,
            "Enthusiast means Low latency only"
        );
    }

    fn battery() -> Current {
        Current {
            fps_follows_screen: false,
            fps: 30,
            vrr: Some(false),
            pacing: Some(Pacing::CapFps),
            latency_switches_on: false,
            ..native()
        }
    }

    fn smooth_tv() -> Current {
        Current {
            vrr: Some(false),
            pacing: Some(Pacing::Smoothness),
            latency_switches_on: false,
            ..native()
        }
    }

    fn wifi_away() -> Current {
        Current {
            resolution_scale: Some(67),
            fps_follows_screen: false,
            fps: 60,
            vrr: Some(false),
            pacing: Some(Pacing::Balanced),
            latency_switches_on: false,
            ..native()
        }
    }

    fn desktop_text() -> Current {
        Current {
            resolution_scale: Some(100),
            ..wifi_away()
        }
    }

    /// What a platform reads after it set `preset`'s values (`latency_switches_on` as it was).
    fn set(preset: Preset, screen_fps: Option<u32>, latency_switches_on: bool) -> Current {
        let fps = preset.fps(screen_fps);
        Current {
            resolution_scale: Some(preset.resolution_scale()),
            screen_fps,
            fps_follows_screen: fps.is_none(),
            fps: fps.unwrap_or(0),
            vrr: Some(preset.vrr()),
            pacing: Some(preset.pacing()),
            ultra_low_latency: preset.ultra_low_latency(),
            latency_switches_on: preset.sets_latency_switches() || latency_switches_on,
            ..native()
        }
    }

    #[test]
    fn the_defaults_are_native() {
        assert_eq!(chosen(&native()), Some(Preset::Native));
        assert_eq!(chosen(&battery()), Some(Preset::BatterySaver));
        assert_eq!(chosen(&smooth_tv()), Some(Preset::SmoothTv));
        assert_eq!(chosen(&wifi_away()), Some(Preset::WifiAway));
        assert_eq!(chosen(&desktop_text()), Some(Preset::DesktopText));
    }

    #[test]
    fn each_preset_set_reads_as_itself_and_no_other() {
        for screen_fps in [None, Some(30), Some(60), Some(120)] {
            for switches in [false, true] {
                for preset in Preset::ALL {
                    let current = set(preset, screen_fps, switches);
                    assert_eq!(chosen(&current), Some(preset), "{current:?}");
                    for other in Preset::ALL.into_iter().filter(|o| *o != preset) {
                        assert!(
                            !other.matches(&current),
                            "{other:?} matches {preset:?}: {current:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_presets_differ_from_each_other() {
        let values = |p: Preset| {
            (
                p.resolution_scale(),
                p.fps(Some(120)),
                p.pacing(),
                p.ultra_low_latency(),
                p.sets_latency_switches(),
                p.power(),
            )
        };
        for a in Preset::ALL {
            for b in Preset::ALL.into_iter().filter(|b| *b != a) {
                assert_ne!(values(a), values(b), "{a:?} and {b:?}");
            }
        }
        assert_eq!(
            Preset::ALL.map(Preset::label),
            [
                "Native (recommended)",
                "Desktop text",
                "Enthusiast",
                "Smooth TV",
                "Wi-Fi / Away",
                "Battery saver"
            ]
        );
    }

    #[test]
    fn native_and_battery_saver_keep_their_values() {
        assert_eq!(
            (
                Preset::Native.resolution_scale(),
                Preset::Native.fps(Some(144)),
                Preset::Native.pacing()
            ),
            (100, None, Pacing::Latency)
        );
        assert_eq!(
            (
                Preset::Native.sets_latency_switches(),
                Preset::Native.power()
            ),
            (true, (false, true, None))
        );
        assert_eq!(
            (
                Preset::BatterySaver.resolution_scale(),
                Preset::BatterySaver.fps(Some(24)),
                Preset::BatterySaver.pacing()
            ),
            (100, Some(30), Pacing::CapFps)
        );
        assert_eq!(
            (
                Preset::BatterySaver.sets_latency_switches(),
                Preset::BatterySaver.power()
            ),
            (false, (true, false, Some(false)))
        );
    }

    #[test]
    fn smooth_tv_and_wifi_away_set_their_outcomes() {
        assert_eq!(
            (
                Preset::SmoothTv.resolution_scale(),
                Preset::SmoothTv.fps(Some(120)),
                Preset::SmoothTv.pacing().key()
            ),
            (100, None, "smoothness")
        );
        assert_eq!(
            (
                Preset::WifiAway.resolution_scale(),
                Preset::WifiAway.pacing().key()
            ),
            (67, "balanced")
        );
        assert_eq!(
            crate::resolution_scale::scaled(1920, 1080, Preset::WifiAway.resolution_scale()),
            (1280, 720),
            "two thirds"
        );
        // 60 fps, never above the screen's top rate.
        assert_eq!(Preset::WifiAway.fps(None), Some(60));
        assert_eq!(Preset::WifiAway.fps(Some(120)), Some(60));
        assert_eq!(Preset::WifiAway.fps(Some(50)), Some(50));
        for preset in [Preset::SmoothTv, Preset::WifiAway] {
            assert!(
                !preset.sets_latency_switches(),
                "{preset:?} leaves the latency switches"
            );
            assert_eq!(
                preset.power(),
                Preset::Native.power(),
                "{preset:?} powers like Native"
            );
            assert!(preset.matches(&Current {
                latency_switches_on: true,
                ..set(preset, Some(120), false)
            }));
        }
        assert!(!Preset::WifiAway.matches(&Current {
            resolution_scale: Some(100),
            ..wifi_away()
        }));
        assert!(
            !Preset::WifiAway.matches(&Current {
                fps: 50,
                ..wifi_away()
            }),
            "50 fps only where the screen tops out there"
        );
        assert!(Preset::WifiAway.matches(&Current {
            fps: 50,
            screen_fps: Some(50),
            ..wifi_away()
        }));
    }

    /// Where Balanced is the client's default, a 60 Hz screen's untouched settings stay Native: its
    /// rate follows the screen, and Desktop text's is fixed.
    #[test]
    fn desktop_text_and_the_defaults_stay_apart_on_a_60_hz_screen() {
        for (screen_fps, fps) in [(None, 60), (Some(50), 50), (Some(60), 60), (Some(144), 60)] {
            let text = Current {
                standard_pacing: Pacing::Balanced,
                ..set(Preset::DesktopText, screen_fps, true)
            };
            assert_eq!((text.resolution_scale, text.fps), (Some(100), fps));
            assert_eq!(chosen(&text), Some(Preset::DesktopText));
            let without_vsync = Current {
                ultra_low_latency: true,
                ..text
            };
            assert_eq!(chosen(&without_vsync), None, "Balanced needs V-Sync");
            let untouched = Current {
                fps_follows_screen: true,
                vrr: None,
                ..text
            };
            assert_eq!(chosen(&untouched), Some(Preset::Native));
        }
    }

    #[test]
    fn any_preset_value_changed_reads_as_custom() {
        let changes: [fn(&mut Current); 8] = [
            |c| c.resolution_scale = None,
            |c| c.resolution_scale = Some(75),
            |c| c.fps_follows_screen = false,
            |c| c.default_bitrate = false,
            |c| c.vrr = Some(!c.vrr.unwrap_or(true)),
            |c| c.default_upscaling = false,
            |c| c.pacing = None,
            |c| c.latency_switches_on = false,
        ];
        for change in changes {
            let mut current = native();
            change(&mut current);
            if current.fps_follows_screen {
                assert_eq!(chosen(&current), None, "{current:?}");
            } else {
                // A fixed rate other than 30 or 60 is no preset either.
                current.fps = 45;
                assert_eq!(chosen(&current), None, "{current:?}");
            }
        }
        for base in [smooth_tv(), wifi_away(), desktop_text()] {
            // Not the frame rate's source (the 60 fps ones' is fixed already) or the latency switches.
            for (_, change) in changes
                .iter()
                .enumerate()
                .filter(|(i, _)| ![2, 7].contains(i))
            {
                let mut current = base;
                change(&mut current);
                assert_eq!(chosen(&current), None, "{current:?}");
            }
        }
    }

    #[test]
    fn battery_saver_leaves_the_latency_switches_alone() {
        assert!(Preset::BatterySaver.matches(&Current {
            latency_switches_on: true,
            ..battery()
        }));
        assert!(!Preset::BatterySaver.matches(&Current {
            fps: 60,
            ..battery()
        }));
        assert!(Preset::Native.sets_latency_switches());
        assert!(!Preset::BatterySaver.sets_latency_switches());
    }

    #[test]
    fn android_power_settings_count_only_where_they_exist() {
        let native_power = Power {
            reduce_refresh: false,
            codec_performance: true,
            gpu_max_clocks: true,
        };
        assert!(
            Preset::Native.matches(&Current {
                power: Some(native_power),
                ..native()
            }),
            "GPU clocks are Native's to leave"
        );
        assert!(!Preset::Native.matches(&Current {
            power: Some(Power {
                reduce_refresh: true,
                ..native_power
            }),
            ..native()
        }));
        let saver = Power {
            reduce_refresh: true,
            codec_performance: false,
            gpu_max_clocks: false,
        };
        assert!(Preset::BatterySaver.matches(&Current {
            power: Some(saver),
            ..battery()
        }));
        assert!(!Preset::BatterySaver.matches(&Current {
            power: Some(Power {
                gpu_max_clocks: true,
                ..saver
            }),
            ..battery()
        }));
        assert!(Preset::SmoothTv.matches(&Current {
            power: Some(native_power),
            ..smooth_tv()
        }));
        assert!(!Preset::WifiAway.matches(&Current {
            power: Some(saver),
            ..wifi_away()
        }));
    }

    #[test]
    fn frame_rates_follow_android() {
        assert_eq!(Preset::Native.fps(None), None);
        assert_eq!(Preset::BatterySaver.fps(None), Some(30));
        assert_eq!(Preset::Native.pacing().key(), "latency");
        assert_eq!(Preset::BatterySaver.pacing().key(), "cap-fps");
        assert_eq!(stream_frame_rate(119.88), 120);
        assert_eq!(stream_frame_rate(59.94), 60);
        assert_eq!(stream_frame_rate(0.0), 1);
        assert_eq!(stream_frame_rate(5000.0), 1000);
        assert_eq!(stream_frame_rate(f32::NAN), 1);
    }
}
