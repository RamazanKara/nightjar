//! What a stream asks for, from Nightjar's shared settings: the same catalog the desktop app
//! edits (`nightjar_desktop_config`), with each PC's and game's own settings applied first.

use nightjar_desktop_config::config::{AudioChannels, CodecPreference, HostDisplay, Settings};
use nightjar_desktop_config::stream_types::{Display, stream_mode};
use nightjar_policy::viewport_scale::{FormFactor, Viewport, scale};

/// The panel assumed when the TV does not say: 4K at 60 Hz.
const FALLBACK_DISPLAY: Display = Display {
    width: 3840,
    height: 2160,
    refresh_hz: 60.0,
    refresh_reported: false,
};

/// The release file can be a single line like "Rockhopper release 4.4.3-22
/// (goldilocks-gorongosa)" on the LG 65UK6500 or contain a VERSION assignment.
pub fn webos_major() -> Option<u32> {
    parse_webos_major(&std::fs::read_to_string("/etc/starfish-release").ok()?)
}

fn parse_webos_major(release: &str) -> Option<u32> {
    let version = release
        .lines()
        .find_map(|line| line.strip_prefix("VERSION="))
        .or_else(|| release.split_once(" release ").map(|(_, version)| version))?;
    version
        .trim()
        .trim_matches('"')
        .split(['.', '-'])
        .next()?
        .parse()
        .ok()
        .filter(|&major| major != 0)
}

pub fn legacy_panel_limits(webos_major: Option<u32>) -> bool {
    matches!(webos_major, Some(1..=4))
}

/// The panel a "native" stream follows, from what the TV reports (SDL-webOS asks its panel
/// controller and its SoC output rate), else 4K60. The stream follows the panel as it is, above
/// 4K60 too: Settings and the launch say when that may be more than the decoder keeps up with
/// (`nightjar_desktop_ui::ui::tv_stream`). A size or rate no TV has is not trusted.
///
/// Older, unsupported releases use conservative defaults after reports of 4K stutter
/// on webOS 4.4. Explicit sizes and rates still go through `stream_mode` unchanged.
pub fn tv_display(
    panel: Option<(u32, u32)>,
    refresh_hz: Option<u32>,
    webos_major: Option<u32>,
) -> Display {
    let (width, height) = match panel {
        Some((w, h)) if (1280..=7680).contains(&w) && (720..=4320).contains(&h) => (w, h),
        _ => (FALLBACK_DISPLAY.width, FALLBACK_DISPLAY.height),
    };
    let rate = refresh_hz.filter(|hz| (24..=240).contains(hz));
    let display = Display {
        width,
        height,
        refresh_hz: rate.map_or(FALLBACK_DISPLAY.refresh_hz, |hz| hz as f32),
        refresh_reported: rate.is_some(),
    };
    if legacy_panel_limits(webos_major) {
        Display {
            width: width.min(1920),
            height: height.min(1080),
            refresh_hz: display.refresh_hz.min(60.0),
            ..display
        }
    } else {
        display
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// The best the PC offers of HEVC and H.264.
    Auto,
    H264,
    Hevc,
    Av1,
}

#[derive(Clone, Debug)]
pub struct StreamOptions {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
    pub codec: Codec,
    pub hdr: bool,
    pub surround: bool,
    pub play_audio_on_host: bool,
    pub sops: bool,
    pub virtual_display: bool,
    pub virtual_display_scale: u32,
    pub virtual_display_dpi: u32,
    pub host_display: HostDisplay,
}

impl StreamOptions {
    /// `settings` already holds the PC's and the game's own values. Surround plays as 5.1 PCM
    /// where the TV's output takes six channels, else stereo.
    pub fn from_settings(settings: &Settings, display: Display, multichannel: bool) -> Self {
        let (width, height, fps, _) = stream_mode(settings, display);
        let bitrate_kbps = if settings.bitrate_kbps == 0 {
            nightjar_policy::bitrate::default_kbps(width, height, fps)
        } else {
            settings.bitrate_kbps
        };
        let codec = match settings.codec {
            CodecPreference::H264 => Codec::H264,
            CodecPreference::Hevc => Codec::Hevc,
            CodecPreference::Av1 => Codec::Av1,
            // PyroWave needs a GPU decoder the TV lacks.
            CodecPreference::Auto | CodecPreference::PyroWave | CodecPreference::PyroWave444 => Codec::Auto,
        };
        Self {
            width,
            height,
            fps,
            bitrate_kbps,
            codec,
            hdr: settings.hdr,
            surround: multichannel && settings.audio != AudioChannels::Stereo,
            play_audio_on_host: settings.play_audio_on_host,
            sops: false,
            virtual_display: settings.virtual_display,
            virtual_display_scale: settings.virtual_display_scale,
            virtual_display_dpi: settings.virtual_display_dpi,
            host_display: settings.host_display,
        }
    }

    /// Caps the stream at what the legacy NDL v1 path decodes (webOS 4 and earlier): H.264
    /// through 1920x1080 at 60 fps, stereo, no HDR. Applied to the negotiation itself, not
    /// just the native display, so an explicit 4K or HEVC setting still streams on such a TV
    /// instead of failing at the decoder. The stored settings are not touched.
    pub fn limit_to_legacy(&mut self) {
        let scaled = self.width > 1920 || self.height > 1080;
        if scaled {
            let scale = (1920.0 / f64::from(self.width.max(1)))
                .min(1080.0 / f64::from(self.height.max(1)));
            // Even sizes, as encoders require; never below a usable picture.
            let even = |v: f64| ((v as u32) & !1).max(2);
            self.width = even(f64::from(self.width) * scale);
            self.height = even(f64::from(self.height) * scale);
        }
        self.fps = self.fps.min(60);
        self.codec = Codec::H264;
        self.hdr = false;
        self.surround = false;
        if scaled {
            // A bitrate chosen for the bigger picture would swamp the old decoder and the
            // network; the default for the capped size is the ceiling. A bitrate chosen for
            // a picture already inside the cap is the user's and stays.
            let ceiling =
                nightjar_policy::bitrate::default_kbps(self.width, self.height, self.fps);
            self.bitrate_kbps = self.bitrate_kbps.min(ceiling);
        }
    }

    pub fn codec_name(&self) -> &'static str {
        match self.codec {
            Codec::Auto => "Automatic",
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
            Codec::Av1 => "AV1",
        }
    }
}

/// The interface size a TV's 1920×1080 plane gets on a first start: Nightjar's TV rule
/// (`nightjar_policy::viewport_scale`, as on Android TV), rounded to an Interface size step.
pub fn tv_zoom_percent() -> u32 {
    let viewport = Viewport {
        width_dp: 1920.0,
        height_dp: 1080.0,
        dpi: 0.0,
        form: FormFactor::Tv,
        user_scale_pct: 100,
        tv_compact: false,
    };
    let percent = (scale(&viewport).ui * 100.0).round() as u32;
    nightjar_policy::settings_catalog_gen::UI_ZOOM_STEPS
        .iter()
        .copied()
        .min_by_key(|step| step.abs_diff(percent))
        .unwrap_or(150)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tv_display_follows_the_panel() {
        let d = tv_display(Some((1920, 1080)), Some(60), None);
        assert_eq!((d.width, d.height, d.refresh_hz, d.refresh_reported), (1920, 1080, 60.0, true));
        let d = tv_display(Some((1920, 1080)), Some(50), None);
        assert_eq!(d.refresh_hz, 50.0);
    }

    #[test]
    fn tv_display_falls_back_to_4k60() {
        let d = tv_display(None, None, None);
        assert_eq!((d.width, d.height, d.refresh_hz, d.refresh_reported), (3840, 2160, 60.0, false));
        // A size or rate no TV has is not trusted.
        let d = tv_display(Some((640, 480)), Some(0), None);
        assert_eq!((d.width, d.height, d.refresh_hz, d.refresh_reported), (3840, 2160, 60.0, false));
        assert_eq!(tv_display(Some((15360, 8640)), Some(500), None).width, 3840);
    }

    #[test]
    fn automatic_follows_the_whole_panel() {
        let settings = Settings::default();
        // A 120 Hz 4K panel streams at 4K120, an 8K one at 8K: the TV warns, it does not hold back.
        let options = StreamOptions::from_settings(&settings, tv_display(Some((3840, 2160)), Some(120), None), false);
        assert_eq!((options.width, options.height, options.fps), (3840, 2160, 120));
        let options = StreamOptions::from_settings(&settings, tv_display(Some((7680, 4320)), Some(60), None), false);
        assert_eq!((options.width, options.height, options.fps), (7680, 4320, 60));
        let options = StreamOptions::from_settings(&settings, tv_display(None, None, None), false);
        assert_eq!(options.fps, 60);
    }

    #[test]
    fn old_webos_caps_the_native_display_at_1080p60() {
        // A 4K panel on webOS 4.4: native stops at 1080p60, reported rate and all.
        let d = tv_display(Some((3840, 2160)), Some(120), Some(4));
        assert_eq!((d.width, d.height, d.refresh_hz, d.refresh_reported), (1920, 1080, 60.0, true));
        // The 4K60 fallback is capped the same way when the panel says nothing.
        let d = tv_display(None, None, Some(4));
        assert_eq!((d.width, d.height, d.refresh_hz), (1920, 1080, 60.0));
        // A smaller panel under the cap is left alone.
        let d = tv_display(Some((1280, 720)), Some(50), Some(4));
        assert_eq!((d.width, d.height, d.refresh_hz), (1280, 720, 50.0));
        // webOS 5 and newer, and an unreadable version, keep the whole panel.
        assert_eq!(tv_display(Some((3840, 2160)), Some(120), Some(5)).width, 3840);
        assert_eq!(tv_display(Some((3840, 2160)), Some(120), None).width, 3840);
    }

    #[test]
    fn old_webos_respects_explicit_resolution_and_frame_rate_independently() {
        let display = tv_display(Some((3840, 2160)), Some(120), Some(4));
        for (width, height, fps, expected) in [
            (0, 0, 0, (1920, 1080, 60)),
            (3840, 2160, 0, (3840, 2160, 60)),
            (0, 0, 120, (1920, 1080, 120)),
            (3840, 2160, 120, (3840, 2160, 120)),
        ] {
            let settings = Settings { width, height, fps, ..Settings::default() };
            let options = StreamOptions::from_settings(&settings, display, false);
            assert_eq!((options.width, options.height, options.fps), expected);
        }
    }

    #[test]
    fn legacy_limit_caps_negotiation_at_h264_1080p60_stereo() {
        let settings = Settings {
            width: 3840,
            height: 2160,
            fps: 120,
            bitrate_kbps: 80_000,
            codec: CodecPreference::Hevc,
            hdr: true,
            audio: AudioChannels::Surround51,
            ..Settings::default()
        };
        let mut options = StreamOptions::from_settings(
            &settings,
            tv_display(Some((3840, 2160)), Some(120), Some(4)),
            true,
        );
        options.limit_to_legacy();
        assert_eq!((options.width, options.height, options.fps), (1920, 1080, 60));
        assert_eq!(options.codec, Codec::H264);
        assert!(!options.hdr && !options.surround);
        assert_eq!(options.bitrate_kbps, 20_000);

        // Ultrawide keeps its shape inside the cap, with even sizes.
        let mut wide = StreamOptions::from_settings(
            &Settings { width: 3440, height: 1440, fps: 60, ..Settings::default() },
            tv_display(None, None, Some(4)),
            false,
        );
        wide.limit_to_legacy();
        assert_eq!((wide.width, wide.height), (1920, 802));

        // Already inside the cap: only codec, HDR and surround are forced.
        let mut small = StreamOptions::from_settings(
            &Settings { width: 1280, height: 720, fps: 30, bitrate_kbps: 5_000, ..Settings::default() },
            tv_display(None, None, Some(4)),
            false,
        );
        small.limit_to_legacy();
        assert_eq!((small.width, small.height, small.fps, small.bitrate_kbps), (1280, 720, 30, 5_000));
    }

    #[test]
    fn webos_major_parses_the_release_file() {
        assert_eq!(
            parse_webos_major("Rockhopper release 4.4.3-22 (goldilocks-gorongosa)\n"),
            Some(4)
        );
        assert_eq!(parse_webos_major("VERSION=4.4.0\n"), Some(4));
        assert_eq!(parse_webos_major("NAME=webOS\nVERSION=\"23.20.1\"\n"), Some(23));
        assert_eq!(parse_webos_major("VERSION=0.0"), None);
        assert_eq!(parse_webos_major("prerelease 4.0"), None);
        assert_eq!(parse_webos_major(""), None);
        assert_eq!(parse_webos_major("VERSION=\n"), None);
    }
}
