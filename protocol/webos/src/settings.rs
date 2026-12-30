//! What a stream asks for, from Nightjar's shared settings: the same catalog the desktop app
//! edits (`nightjar_desktop_config`), with each PC's and game's own settings applied first.

use nightjar_desktop_config::config::{
    AudioChannels, CodecPreference, ErrorCorrection, HostDisplay, Settings,
};
use nightjar_desktop_config::stream_types::{Display, stream_mode};
use nightjar_policy::viewport_scale::{FormFactor, Viewport, scale};

use crate::decoder_limit::{LARGE_PICTURE_KBPS, Limit, Mode};

/// The panel assumed when the TV does not say: 4K at 60 Hz.
const FALLBACK_DISPLAY: Display = Display {
    width: 3840,
    height: 2160,
    refresh_hz: 60.0,
    refresh_reported: false,
};

/// The release file can be a single line like "Rockhopper release 4.4.3-22
/// (goldilocks-gorongosa)" on the LG 65UK6500 or contain a VERSION assignment. Falls back to
/// NYX's `os_info.json` (`"webos_release": "9.2.1"`) when `/etc/starfish-release` is unavailable.
pub fn webos_major() -> Option<u32> {
    std::fs::read_to_string("/etc/starfish-release")
        .ok()
        .and_then(|release| parse_webos_major(&release))
        .or_else(|| {
            std::fs::read_to_string("/var/run/nyx/os_info.json")
                .ok()
                .and_then(|json| parse_nyx_os_info_major(&json))
        })
}

fn parse_webos_major(release: &str) -> Option<u32> {
    let version = release
        .lines()
        .find_map(|line| line.strip_prefix("VERSION="))
        .or_else(|| release.split_once(" release ").map(|(_, version)| version))?;
    parse_major_number(version)
}

fn parse_nyx_os_info_major(json: &str) -> Option<u32> {
    let (_, rest) = json.split_once("\"webos_release\"")?;
    let (_, after_colon) = rest.split_once(':')?;
    let (_, after_quote) = after_colon.split_once('"')?;
    let (version, _) = after_quote.split_once('"')?;
    parse_major_number(version)
}

fn parse_major_number(version: &str) -> Option<u32> {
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

/// On webOS 9 (webOS 24) and newer, attaching SDL-webOS's 1x1 transparent Wayland cursor surface
/// (`SDL_ShowCursor(SDL_FALSE)` or `SDL_SetRelativeMouseMode(SDL_TRUE)` without
/// `SDL_MOUSE_RELATIVE_CURSOR_VISIBLE=1`) corrupts `surface-manager`'s pointer state and causes
/// the Magic Remote cursor to lag and freeze across the TV until reboot. Avoiding SDL's hidden
/// cursor surface keeps the Magic Remote responsive while `SDL_webOSCursorVisibility(0)` and
/// relative mouse deltas continue to work.
pub fn avoids_sdl_cursor_hide(webos_major: Option<u32>) -> bool {
    webos_major.is_some_and(|major| major >= 9)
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
    /// The panel's rate x 100 where the TV reported it, else 0.
    pub screen_rate_x100: u32,
    pub bitrate_kbps: u32,
    /// The bitrate is Automatic's, not one the player chose.
    pub bitrate_automatic: bool,
    pub codec: Codec,
    pub hdr: bool,
    /// 10-bit color without HDR (10-bit SDR color); HDR wins where both are on.
    pub sdr_10bit: bool,
    pub surround: bool,
    pub play_audio_on_host: bool,
    pub sops: bool,
    pub virtual_display: bool,
    pub virtual_display_scale: u32,
    pub virtual_display_dpi: u32,
    pub host_display: HostDisplay,
    /// How long a silent network may last before the stream ends (Network dropout timeout).
    pub network_grace_ms: u32,
    /// Display phase lock (`0x5530`): report display-refresh timing to compatible hosts.
    pub phase_lock: bool,
    /// Emulated controller, `auto` for the PC's own choice; empty with controllers off.
    pub emulated_controller: String,
    /// Video error correction (FEC) choice (`rlFecPercentage` / `x-ml-video.fecPercentage`).
    pub error_correction: ErrorCorrection,
}

impl StreamOptions {
    /// `settings` already holds the PC's and the game's own values. Surround plays as 5.1 PCM
    /// where the TV's output takes six channels, else stereo.
    pub fn from_settings(settings: &Settings, display: Display, multichannel: bool) -> Self {
        let (width, height, fps, _) = stream_mode(settings, display);
        // The settings store Automatic as 0. A number set for PyroWave, which the TV does not play,
        // was not chosen for the codec it plays instead.
        let bitrate_automatic = settings.bitrate_kbps == 0 || settings.codec.is_pyrowave();
        let bitrate_kbps = if settings.bitrate_kbps == 0 {
            nightjar_policy::bitrate::default_kbps(width, height, fps)
        } else {
            settings
                .bitrate_kbps
                .min(nightjar_policy::bitrate::MAX_BITRATE_KBPS)
        };
        let codec = match settings.codec {
            CodecPreference::H264 => Codec::H264,
            CodecPreference::Hevc => Codec::Hevc,
            CodecPreference::Av1 => Codec::Av1,
            // PyroWave needs a GPU decoder the TV lacks.
            CodecPreference::Auto | CodecPreference::PyroWave | CodecPreference::PyroWave444 => {
                Codec::Auto
            }
        };
        Self {
            width,
            height,
            fps,
            screen_rate_x100: display.told_refresh_x100(),
            bitrate_kbps,
            bitrate_automatic,
            codec,
            hdr: settings.hdr,
            sdr_10bit: settings.sdr_10bit,
            surround: multichannel && settings.audio != AudioChannels::Stereo,
            play_audio_on_host: settings.play_audio_on_host,
            sops: false,
            virtual_display: settings.virtual_display,
            virtual_display_scale: settings.virtual_display_scale,
            virtual_display_dpi: settings.virtual_display_dpi,
            host_display: settings.host_display,
            network_grace_ms: settings.network_grace_ms,
            phase_lock: settings.phase_lock,
            emulated_controller: if settings.controllers {
                settings.emulated_controller.clone()
            } else {
                String::new()
            },
            error_correction: settings.error_correction,
        }
    }

    /// A TV limit may have prevented a saved choice from running. This stream cannot judge it.
    pub fn hides_picture_choice(&self, settings: &Settings) -> bool {
        (settings.bitrate_kbps != 0 && settings.bitrate_kbps != self.bitrate_kbps)
            || (settings.fps != 0 && settings.fps != self.fps)
            || (settings.hdr && !self.hdr)
            || match settings.codec {
                CodecPreference::Auto => false,
                CodecPreference::H264 => self.codec != Codec::H264,
                CodecPreference::Hevc => self.codec != Codec::Hevc,
                CodecPreference::Av1 => self.codec != Codec::Av1,
                CodecPreference::PyroWave | CodecPreference::PyroWave444 => true,
            }
    }

    /// Only a display-following dimension or refresh rate may change on a decoder retry.
    /// Keep a lower measured start or an in-stream bitrate the player chose.
    pub fn simplify_picture(&mut self, settings: &Settings) -> bool {
        let native = settings.width == 0 || settings.height == 0;
        let Some([w, h, rate]) = nightjar_policy::recovery::video_retry(
            settings.auto_reconnect,
            false,
            !settings.dual_screen,
            settings.codec.is_pyrowave(),
            [
                if native { self.width } else { 0 },
                if native { self.height } else { 0 },
                if settings.fps == 0 { self.fps } else { 0 },
            ],
        ) else {
            return false;
        };
        if w == 0 && rate == 0 {
            return false;
        }
        if w != 0 {
            (self.width, self.height) = (w, h);
        }
        if rate != 0 {
            self.fps = rate;
        }
        if self.bitrate_automatic && !settings.lower_bitrate.keeps() {
            self.bitrate_kbps = self
                .bitrate_kbps
                .min(nightjar_policy::bitrate::default_kbps(
                    self.width,
                    self.height,
                    self.fps,
                ));
        }
        true
    }

    /// Remote Input shows no picture: the plainest stream, as on the desktop, which every TV and
    /// PC takes. The PC's display and sound settings stay the player's.
    pub fn for_input_only(&mut self) {
        (self.width, self.height, self.fps) = (1280, 720, 60);
        self.codec = Codec::H264;
        (self.hdr, self.sdr_10bit, self.surround) = (false, false, false);
    }

    /// Caps the stream at what the legacy NDL v1 path decodes (webOS 4 and earlier): H.264
    /// within the TV's own `limit`, stereo, no HDR. Applied before stream notices and negotiation
    /// so explicit 4K/HEVC/HDR/surround settings still stream and the user sees a notice when an
    /// explicit choice was adjusted. Returns `true` if any setting was narrowed or changed.
    pub fn limit_to_legacy(&mut self, limit: Limit) -> bool {
        let before = (
            self.width,
            self.height,
            self.fps,
            self.bitrate_kbps,
            self.codec,
            self.hdr,
            self.surround,
            self.sdr_10bit,
        );
        let mode = limit.fit(Mode {
            width: self.width,
            height: self.height,
            fps: self.fps,
        });
        let scaled = (mode.width, mode.height) != (self.width, self.height);
        (self.width, self.height, self.fps) = (mode.width, mode.height, mode.fps);
        let codec_narrowed = !matches!(self.codec, Codec::Auto | Codec::H264);
        self.codec = Codec::H264;
        self.hdr = false;
        self.sdr_10bit = false;
        self.surround = false;
        // Above 1080p60 a bitrate the player chose stays as chosen until the TV showed nothing at
        // it: `PictureWatch` looks after the picture there. Automatic keeps to LG's figure.
        let chosen_stays = mode.above_safe() && !self.bitrate_automatic;
        if scaled && !chosen_stays {
            // A bitrate chosen for the bigger picture would swamp the old decoder and the
            // network; the default for the capped size is the ceiling. A bitrate chosen for
            // a picture already inside the cap is the user's and stays.
            let ceiling = nightjar_policy::bitrate::default_kbps(self.width, self.height, self.fps);
            self.bitrate_kbps = self.bitrate_kbps.min(ceiling);
        }
        if mode.above_safe() {
            let most = if self.bitrate_automatic {
                LARGE_PICTURE_KBPS
            } else {
                limit.chosen_kbps
            };
            self.bitrate_kbps = self.bitrate_kbps.min(most);
        }
        self.width != before.0
            || self.height != before.1
            || self.fps != before.2
            || self.bitrate_kbps != before.3
            || codec_narrowed
            || self.hdr != before.5
            || self.surround != before.6
            || self.sdr_10bit != before.7
    }

    /// Like [`Self::limit_to_legacy`], but also checks the user's original settings so preferences
    /// already dropped during legacy initialization (such as surround audio when `multichannel` is
    /// `false`, or PyroWave mapped to `Codec::Auto`) still report an accurate adjustment notice.
    pub fn limit_to_legacy_for(&mut self, settings: &Settings, limit: Limit) -> bool {
        let narrowed = self.limit_to_legacy(limit);
        narrowed
            || settings.audio != AudioChannels::Stereo
            || !matches!(
                settings.codec,
                CodecPreference::Auto | CodecPreference::H264
            )
            || settings.hdr
    }

    /// The bitrate a start with these options begins with, for a stream that runs at `set_kbps`
    /// now; `limit` is an older TV's. None where such a start could not keep `set_kbps`, as with a
    /// picture set larger than the TV plays: then there is nothing to offer.
    pub fn next_start_kbps(mut self, limit: Option<Limit>, set_kbps: u32) -> Option<u32> {
        if let Some(limit) = limit {
            let mut kept = Self {
                bitrate_kbps: set_kbps,
                bitrate_automatic: false,
                ..self.clone()
            };
            kept.limit_to_legacy(limit);
            if kept.bitrate_kbps != set_kbps {
                return None;
            }
            self.limit_to_legacy(limit);
        }
        Some(self.bitrate_kbps)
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

/// webOSTV.js deviceInfo().hdr10 reads this Boolean. Access may be denied to a native app.
pub fn hdr10_support() -> Option<bool> {
    hdr10_answer(&crate::locale::ask_webos(
        "luna://com.webos.service.config/getConfigs",
        r#"{"configNames":["tv.model.supportHDR"]}"#,
    )?)
}

fn hdr10_answer(answer: &[u8]) -> Option<bool> {
    let reply: serde_json::Value = serde_json::from_slice(answer).ok()?;
    if reply["returnValue"].as_bool() == Some(false) {
        return None;
    }
    reply["configs"]["tv.model.supportHDR"].as_bool()
}

/// Only Recommended and the calibration page use this. Without an answer a 4K TV counts as HDR10 and
/// a smaller one does not; never on NDL v1.
pub fn recommended_hdr(
    path: crate::ndl::MediaPath,
    display: Display,
    support: Option<bool>,
) -> bool {
    path == crate::ndl::MediaPath::DirectMedia
        && support.unwrap_or(display.width >= 3840 && display.height >= 2160)
}

#[cfg(test)]
mod hdr_tests {
    use super::*;
    use crate::ndl::MediaPath::{DirectMedia, Legacy, Unavailable};
    use nightjar_policy::simple_profile as simple;

    #[test]
    fn only_a_boolean_hdr_answer_overrides_the_panel_default() {
        assert_eq!(
            hdr10_answer(br#"{"returnValue":true,"configs":{"tv.model.supportHDR":false}}"#),
            Some(false)
        );
        assert_eq!(
            hdr10_answer(br#"{"configs":{"tv.model.supportHDR":true}}"#),
            Some(true)
        );
        for answer in [
            r#"{"returnValue":false,"configs":{"tv.model.supportHDR":true}}"#,
            r#"{"configs":{"tv.model.supportHDR":"false"}}"#,
            r#"{"configs":{}}"#,
            "no reply",
        ] {
            assert_eq!(hdr10_answer(answer.as_bytes()), None);
        }
    }

    #[test]
    fn hdr_auto_follows_the_video_path_and_the_tv() {
        let uhd = tv_display(Some((3840, 2160)), None, Some(5));
        let hd = tv_display(Some((1920, 1080)), None, Some(5));
        let auto = |path, display, answer| {
            let mut caps = simple::Capabilities::default();
            caps.display.hdr = recommended_hdr(path, display, answer);
            caps.decoder.hdr = true;
            caps.decoder.hevc = true;
            simple::values(simple::recommended(&caps), &caps).hdr
        };
        assert!(!auto(Legacy, uhd, Some(true)));
        assert!(!auto(Unavailable, uhd, None));
        assert!(!auto(DirectMedia, uhd, Some(false)));
        assert!(auto(DirectMedia, hd, Some(true)));
        assert!(auto(DirectMedia, uhd, None));
        assert!(!auto(DirectMedia, hd, None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tv_display_follows_the_panel() {
        let d = tv_display(Some((1920, 1080)), Some(60), None);
        assert_eq!(
            (d.width, d.height, d.refresh_hz, d.refresh_reported),
            (1920, 1080, 60.0, true)
        );
        let d = tv_display(Some((1920, 1080)), Some(50), None);
        assert_eq!(d.refresh_hz, 50.0);
    }

    #[test]
    fn tv_display_falls_back_to_4k60() {
        let d = tv_display(None, None, None);
        assert_eq!(
            (d.width, d.height, d.refresh_hz, d.refresh_reported),
            (3840, 2160, 60.0, false)
        );
        // A size or rate no TV has is not trusted.
        let d = tv_display(Some((640, 480)), Some(0), None);
        assert_eq!(
            (d.width, d.height, d.refresh_hz, d.refresh_reported),
            (3840, 2160, 60.0, false)
        );
        assert_eq!(tv_display(Some((15360, 8640)), Some(500), None).width, 3840);
    }

    #[test]
    fn decoder_retry_only_simplifies_display_following_options() {
        let d = tv_display(Some((3840, 2160)), Some(120), None);
        let auto = Settings::default();
        let mut options = StreamOptions::from_settings(&auto, d, false);
        options.bitrate_kbps = 4_000;
        assert!(options.simplify_picture(&auto));
        assert_eq!(
            (options.width, options.height, options.fps),
            (1280, 720, 60)
        );
        assert_eq!(options.bitrate_kbps, 4_000);
        assert!(!options.simplify_picture(&auto));

        let manual = Settings {
            width: 2560,
            height: 1440,
            fps: 90,
            bitrate_kbps: 32_000,
            codec: CodecPreference::Hevc,
            ..Settings::default()
        };
        let mut options = StreamOptions::from_settings(&manual, d, false);
        assert!(!options.simplify_picture(&manual));
        let auto_rate = Settings { fps: 0, ..manual };
        let mut options = StreamOptions::from_settings(&auto_rate, d, false);
        assert!(options.simplify_picture(&auto_rate));
        assert_eq!(
            (options.width, options.height, options.fps),
            (2560, 1440, 60)
        );
        assert_eq!(options.bitrate_kbps, 32_000);
        assert_eq!(options.codec, Codec::Hevc);

        for excluded in [
            Settings {
                auto_reconnect: false,
                ..Settings::default()
            },
            Settings {
                dual_screen: true,
                ..Settings::default()
            },
            Settings {
                codec: CodecPreference::PyroWave,
                ..Settings::default()
            },
        ] {
            let mut options = StreamOptions::from_settings(&excluded, d, false);
            assert!(!options.simplify_picture(&excluded));
        }
    }

    #[test]
    fn automatic_follows_the_whole_panel() {
        let settings = Settings::default();
        // A 120 Hz 4K panel streams at 4K120, an 8K one at 8K: the TV warns, it does not hold back.
        let options = StreamOptions::from_settings(
            &settings,
            tv_display(Some((3840, 2160)), Some(120), None),
            false,
        );
        assert_eq!(
            (options.width, options.height, options.fps),
            (3840, 2160, 120)
        );
        let options = StreamOptions::from_settings(
            &settings,
            tv_display(Some((7680, 4320)), Some(60), None),
            false,
        );
        assert_eq!(
            (options.width, options.height, options.fps),
            (7680, 4320, 60)
        );
        let options = StreamOptions::from_settings(&settings, tv_display(None, None, None), false);
        assert_eq!(options.fps, 60);
    }

    #[test]
    fn a_stream_takes_the_pc_display_and_the_dropout_timeout_from_the_settings() {
        let settings = Settings {
            host_display: HostDisplay::Extended,
            virtual_display_scale: 150,
            virtual_display_dpi: 200,
            network_grace_ms: 30_000,
            error_correction: ErrorCorrection::Auto,
            ..Settings::default()
        };
        let options = StreamOptions::from_settings(&settings, tv_display(None, None, None), false);
        assert_eq!(options.host_display, HostDisplay::Extended);
        assert_eq!(options.virtual_display_scale, 150);
        assert_eq!(options.virtual_display_dpi, 200);
        assert_eq!(options.network_grace_ms, 30_000);
        assert_eq!(options.error_correction, ErrorCorrection::Auto);
        assert_eq!(options.emulated_controller, "auto");
        let off = Settings {
            controllers: false,
            emulated_controller: "vhf_ds5".into(),
            ..Settings::default()
        };
        let options = StreamOptions::from_settings(&off, tv_display(None, None, None), false);
        assert!(options.emulated_controller.is_empty());
    }

    #[test]
    fn the_pc_is_told_the_panels_rate_only_when_the_tv_reported_one() {
        let told = |hz| {
            let display = tv_display(Some((3840, 2160)), hz, Some(8));
            StreamOptions::from_settings(&Settings::default(), display, false).screen_rate_x100
        };
        assert_eq!(told(Some(120)), 12000);
        assert_eq!(told(None), 0);
    }

    #[test]
    fn old_webos_caps_the_native_display_at_1080p60() {
        // A 4K panel on webOS 4.4: native stops at 1080p60, reported rate and all.
        let d = tv_display(Some((3840, 2160)), Some(120), Some(4));
        assert_eq!(
            (d.width, d.height, d.refresh_hz, d.refresh_reported),
            (1920, 1080, 60.0, true)
        );
        // The 4K60 fallback is capped the same way when the panel says nothing.
        let d = tv_display(None, None, Some(4));
        assert_eq!((d.width, d.height, d.refresh_hz), (1920, 1080, 60.0));
        // A smaller panel under the cap is left alone.
        let d = tv_display(Some((1280, 720)), Some(50), Some(4));
        assert_eq!((d.width, d.height, d.refresh_hz), (1280, 720, 50.0));
        // webOS 5 and newer, and an unreadable version, keep the whole panel.
        assert_eq!(
            tv_display(Some((3840, 2160)), Some(120), Some(5)).width,
            3840
        );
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
            let settings = Settings {
                width,
                height,
                fps,
                ..Settings::default()
            };
            let options = StreamOptions::from_settings(&settings, display, false);
            assert_eq!((options.width, options.height, options.fps), expected);
        }
    }

    #[test]
    fn legacy_limits_hide_a_trial_but_automatic_picture_choices_do_not() {
        let display = tv_display(Some((3840, 2160)), Some(120), Some(4));
        let mut settings = Settings {
            width: 3840,
            height: 2160,
            fps: 0,
            bitrate_kbps: 40_000,
            ..Settings::default()
        };
        let mut options = StreamOptions::from_settings(&settings, display, false);
        assert!(!options.hides_picture_choice(&settings));
        options.limit_to_legacy(Limit::from_answer(None));
        assert_eq!(options.bitrate_kbps, 20_000);
        assert!(options.hides_picture_choice(&settings));
        settings.bitrate_kbps = 0;
        assert!(!options.hides_picture_choice(&settings));
        settings.fps = 120;
        assert!(options.hides_picture_choice(&settings));
        settings.fps = 0;
        settings.codec = CodecPreference::Hevc;
        assert!(options.hides_picture_choice(&settings));
    }

    #[test]
    fn legacy_limit_caps_negotiation_at_h264_1080p60_stereo() {
        let safe = Limit::from_answer(None);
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
        assert!(options.limit_to_legacy(safe));
        assert_eq!(
            (options.width, options.height, options.fps),
            (1920, 1080, 60)
        );
        assert_eq!(options.codec, Codec::H264);
        assert!(!options.hdr && !options.surround);
        assert_eq!(options.bitrate_kbps, 20_000);
        assert!(
            !options.limit_to_legacy(safe),
            "idempotent once already capped"
        );

        // Ultrawide keeps its shape inside the cap, with even sizes.
        let mut wide = StreamOptions::from_settings(
            &Settings {
                width: 3440,
                height: 1440,
                fps: 60,
                ..Settings::default()
            },
            tv_display(None, None, Some(4)),
            false,
        );
        wide.limit_to_legacy(safe);
        assert_eq!((wide.width, wide.height), (1920, 802));

        // Already inside the cap: only codec, HDR and surround are forced.
        let mut small = StreamOptions::from_settings(
            &Settings {
                width: 1280,
                height: 720,
                fps: 30,
                bitrate_kbps: 5_000,
                ..Settings::default()
            },
            tv_display(None, None, Some(4)),
            false,
        );
        small.limit_to_legacy(safe);
        assert_eq!(
            (small.width, small.height, small.fps, small.bitrate_kbps),
            (1280, 720, 30, 5_000)
        );

        // Remote Input asks for nothing a legacy TV would have to narrow.
        let mut input = small;
        (input.width, input.height, input.fps) = (3840, 2160, 120);
        (input.codec, input.hdr, input.surround) = (Codec::Av1, true, true);
        input.for_input_only();
        assert_eq!((input.width, input.height, input.fps), (1280, 720, 60));
        assert_eq!(input.codec, Codec::H264);
        assert!(!input.limit_to_legacy(safe));

        // Surround-only preference with multichannel=false (as on legacy init) still reports adjustment.
        let surround_only = Settings {
            width: 1920,
            height: 1080,
            fps: 60,
            audio: AudioChannels::Surround51,
            ..Settings::default()
        };
        let mut opts =
            StreamOptions::from_settings(&surround_only, tv_display(None, None, Some(4)), false);
        assert!(opts.limit_to_legacy_for(&surround_only, safe));
        assert!(!opts.surround);

        // PyroWave-only preference on legacy reports legacy H.264 adjustment rather than "Automatic".
        let pyrowave_only = Settings {
            width: 1920,
            height: 1080,
            fps: 60,
            codec: CodecPreference::PyroWave,
            ..Settings::default()
        };
        let mut opts =
            StreamOptions::from_settings(&pyrowave_only, tv_display(None, None, Some(4)), false);
        assert!(opts.limit_to_legacy_for(&pyrowave_only, safe));
        assert_eq!(opts.codec, Codec::H264);

        // Default 1080p60 Auto/Stereo/SDR settings need no legacy adjustment notice.
        let defaults = Settings::default();
        let mut opts =
            StreamOptions::from_settings(&defaults, tv_display(None, None, Some(4)), false);
        assert!(!opts.limit_to_legacy_for(&defaults, safe));
    }

    /// The TV's own limit raises what a player may choose on webOS 4, not what Native and
    /// Automatic choose there.
    #[test]
    fn an_older_4k_tv_streams_4k_only_when_asked_to() {
        let uhd = |fps| {
            Limit::from_answer(Some(Mode {
                width: 3840,
                height: 2160,
                fps,
            }))
        };
        let stream = |settings: &Settings, limit| {
            let display = tv_display(Some((3840, 2160)), Some(60), Some(4));
            let mut options = StreamOptions::from_settings(settings, display, false);
            let told = options.limit_to_legacy_for(settings, limit);
            let mode = (options.width, options.height, options.fps);
            (mode, options.bitrate_kbps, told)
        };
        let native = Settings::default();
        for limit in [uhd(60), uhd(30), Limit::from_answer(None)] {
            assert_eq!(
                stream(&native, limit),
                ((1920, 1080, 60), 20_000, false),
                "{limit:?}"
            );
        }
        let chosen = |bitrate_kbps| Settings {
            width: 3840,
            height: 2160,
            fps: 60,
            bitrate_kbps,
            ..Settings::default()
        };
        // LG documents 50 Mbps for 4K H.264: the default there is 80.
        assert_eq!(
            stream(&chosen(0), uhd(60)),
            ((3840, 2160, 60), LARGE_PICTURE_KBPS, true)
        );
        assert_eq!(
            stream(&chosen(30_000), uhd(60)),
            ((3840, 2160, 60), 30_000, false)
        );
        assert_eq!(
            stream(&chosen(0), uhd(30)),
            ((2560, 1440, 60), 35_556, true)
        );
        assert_eq!(
            stream(&chosen(0), Limit::from_answer(None)),
            ((1920, 1080, 60), 20_000, true)
        );
    }

    /// Above 1080p60 LG's figure holds Automatic only. Which of the two it is comes from the
    /// setting: 80 Mbps chosen by hand is also what Automatic would take for 4K at 60 fps.
    #[test]
    fn an_older_tv_keeps_a_bitrate_chosen_by_hand_above_1080p() {
        let uhd = |fps| {
            Limit::from_answer(Some(Mode {
                width: 3840,
                height: 2160,
                fps,
            }))
        };
        let no_answer = Limit::from_answer(None);
        // More than LG's figure was too much for this one.
        let mut held = uhd(60);
        held.chosen_kbps = LARGE_PICTURE_KBPS;
        let stream = |(width, height), bitrate_kbps, limit| {
            let settings = Settings {
                width,
                height,
                fps: 60,
                bitrate_kbps,
                ..Settings::default()
            };
            let display = tv_display(Some((3840, 2160)), Some(60), Some(4));
            let mut options = StreamOptions::from_settings(&settings, display, false);
            let told = options.limit_to_legacy_for(&settings, limit);
            let once = (options.width, options.height, options.bitrate_kbps);
            // Connecting applies the limit a second time.
            assert!(!options.limit_to_legacy(limit), "{once:?}");
            assert_eq!((options.width, options.height, options.bitrate_kbps), once);
            (once, told)
        };
        let (uhd_picture, qhd, full_hd) = ((3840, 2160), (2560, 1440), (1920, 1080));
        for (picture, kbps, limit, expected) in [
            // Automatic above 1080p.
            (uhd_picture, 0, uhd(60), ((3840, 2160, 50_000), true)),
            (uhd_picture, 0, uhd(30), ((2560, 1440, 35_556), true)),
            (qhd, 0, uhd(60), ((2560, 1440, 35_556), false)),
            // Chosen above 1080p, also where the TV gets a smaller picture than was chosen.
            (uhd_picture, 80_000, uhd(60), ((3840, 2160, 80_000), false)),
            (uhd_picture, 60_000, uhd(30), ((2560, 1440, 60_000), true)),
            (qhd, 60_000, uhd(60), ((2560, 1440, 60_000), false)),
            (uhd_picture, 80_000, held, ((3840, 2160, 50_000), true)),
            (uhd_picture, 40_000, held, ((3840, 2160, 40_000), false)),
            (full_hd, 80_500, held, ((1920, 1080, 80_500), false)),
            // 1080p.
            (full_hd, 0, uhd(60), ((1920, 1080, 20_000), false)),
            (full_hd, 80_500, uhd(60), ((1920, 1080, 80_500), false)),
            // A TV without an answer plays 1080p: a bitrate for a larger picture does not fit it.
            (uhd_picture, 0, no_answer, ((1920, 1080, 20_000), true)),
            (uhd_picture, 60_000, no_answer, ((1920, 1080, 20_000), true)),
            (full_hd, 80_500, no_answer, ((1920, 1080, 80_500), false)),
        ] {
            assert_eq!(
                stream(picture, kbps, limit),
                expected,
                "{picture:?} at {kbps} kbps, {limit:?}"
            );
        }
    }

    /// "The next stream starts with …" in the Control Center.
    #[test]
    fn the_next_start_is_what_an_older_tv_lets_it_begin_with() {
        let uhd = Limit::from_answer(Some(Mode {
            width: 3840,
            height: 2160,
            fps: 60,
        }));
        let mut held = uhd;
        held.chosen_kbps = LARGE_PICTURE_KBPS;
        let no_answer = Limit::from_answer(None);
        let next = |(width, height), bitrate_kbps, limit, now| {
            let settings = Settings {
                width,
                height,
                fps: 60,
                bitrate_kbps,
                ..Settings::default()
            };
            let display = tv_display(Some((3840, 2160)), Some(60), Some(4));
            StreamOptions::from_settings(&settings, display, false).next_start_kbps(limit, now)
        };
        let (uhd_picture, full_hd) = ((3840, 2160), (1920, 1080));
        for (picture, kbps, limit, now, expected) in [
            // webOS 5 and later.
            (uhd_picture, 0, None, 50_000, Some(80_000)),
            (uhd_picture, 0, Some(uhd), 50_000, Some(50_000)),
            (uhd_picture, 80_000, Some(uhd), 60_000, Some(80_000)),
            (full_hd, 80_500, Some(uhd), 30_000, Some(80_500)),
            // Kept or not, the next start has no more than this.
            (uhd_picture, 80_000, Some(held), 80_000, None),
            (uhd_picture, 80_000, Some(held), 40_000, Some(50_000)),
            (uhd_picture, 60_000, Some(no_answer), 40_000, None),
            (uhd_picture, 60_000, Some(no_answer), 15_000, Some(20_000)),
        ] {
            assert_eq!(
                next(picture, kbps, limit, now),
                expected,
                "{picture:?} at {kbps} kbps, now {now}, {limit:?}"
            );
        }
    }

    #[test]
    fn a_bitrate_keeps_to_the_apps_limit_and_pyrowaves_is_not_chosen_for_h264() {
        let options = |codec, bitrate_kbps| {
            let settings = Settings {
                codec,
                bitrate_kbps,
                width: 3840,
                height: 2160,
                fps: 60,
                ..Settings::default()
            };
            let display = tv_display(Some((3840, 2160)), Some(60), Some(4));
            StreamOptions::from_settings(&settings, display, false)
        };
        let most = nightjar_policy::bitrate::MAX_BITRATE_KBPS;
        let chosen = options(CodecPreference::Auto, most + 1);
        assert_eq!(
            (chosen.bitrate_kbps, chosen.bitrate_automatic),
            (most, false)
        );
        let mut pyrowave = options(CodecPreference::PyroWave, 500_000);
        assert_eq!(pyrowave.bitrate_kbps, 500_000);
        pyrowave.limit_to_legacy(Limit::from_answer(Some(Mode {
            width: 3840,
            height: 2160,
            fps: 60,
        })));
        assert_eq!(pyrowave.bitrate_kbps, LARGE_PICTURE_KBPS);
    }

    #[test]
    fn webos_major_parses_the_release_file() {
        assert_eq!(
            parse_webos_major("Rockhopper release 4.4.3-22 (goldilocks-gorongosa)\n"),
            Some(4)
        );
        assert_eq!(parse_webos_major("VERSION=4.4.0\n"), Some(4));
        assert_eq!(
            parse_webos_major("NAME=webOS\nVERSION=\"23.20.1\"\n"),
            Some(23)
        );
        assert_eq!(parse_webos_major("VERSION=0.0"), None);
        assert_eq!(parse_webos_major("prerelease 4.0"), None);
        assert_eq!(parse_webos_major(""), None);
        assert_eq!(parse_webos_major("VERSION=\n"), None);
    }

    #[test]
    fn nyx_os_info_and_cursor_hide_workaround_detect_webos_9_and_newer() {
        assert_eq!(
            parse_nyx_os_info_major(r#"{"core_os_release":"9.2.1-2608","webos_release":"9.2.1"}"#),
            Some(9)
        );
        assert_eq!(
            parse_nyx_os_info_major(r#"{"webos_release": "8.3.0"}"#),
            Some(8)
        );
        assert_eq!(parse_nyx_os_info_major(r#"{"webos_release":"0.0"}"#), None);
        assert_eq!(parse_nyx_os_info_major("{}"), None);

        assert!(!avoids_sdl_cursor_hide(None));
        assert!(!avoids_sdl_cursor_hide(Some(4)));
        assert!(!avoids_sdl_cursor_hide(Some(8)));
        assert!(avoids_sdl_cursor_hide(Some(9)));
        assert!(avoids_sdl_cursor_hide(Some(10)));
        assert!(avoids_sdl_cursor_hide(Some(24)));
    }
}
