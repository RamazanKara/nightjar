//! Samsung Tizen `ElementaryMediaStreamSource` (EMSS) track configuration,
//! codec profile/level selection, and packet timing model.
//!
//! Ported from Moonlight Tizen (`brightcraft/moonlight-tizen` v2.0.0,
//! `wasm/wasmplayer.cpp` lines 184-396 and 650-760, `wasm/main.cpp` lines
//! 400-445; Copyright (c) Moonlight Tizen / Moonlight ChromeOS contributors,
//! GPL-3.0). Modified 2027-01-01 by RamazanKara's Rubylight
//! (<https://github.com/RamazanKara/Rubylight>, formerly Butterpollo) into a
//! pure-Rust Tizen-only crate decoupled from Emscripten and Moonlight's C core.
//! Never linked into iOS, iPadOS, or tvOS targets.

use nightjar_gamestream::sdp::{
    VIDEO_FORMAT_AV1_MAIN8, VIDEO_FORMAT_AV1_MAIN10, VIDEO_FORMAT_H264, VIDEO_FORMAT_H265,
    VIDEO_FORMAT_H265_MAIN10,
};

/// Samsung EMSS audio track MIME type (48 kHz S16LE PCM; Samsung SDK 1.39.4.6 VDWASM-626).
pub const EMSS_AUDIO_PCM_MIME: &str = r#"audio/webm; codecs="pcm""#;
/// Standard EMSS audio sample rate in Hz.
pub const EMSS_AUDIO_SAMPLE_RATE: u32 = 48_000;
/// Bounded timeout (ms) for every EMSS open/close state wait so an unsupported
/// stream fails cleanly instead of freezing the TV (`wasmplayer.cpp:39`).
pub const EMSS_SETUP_TIMEOUT_MS: u32 = 5_000;

/// EMSS latency mode (`samsung::wasm::ElementaryMediaStreamSource::LatencyMode`).
/// On Tizen 9.0/10.0 sets where Game Mode freezes frame 1 (`OneLiberty#139`),
/// players can select `Low` instead of `UltraLow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum EmssLatencyMode {
    Normal = 0,
    Low = 1,
    UltraLow = 2,
}

impl EmssLatencyMode {
    pub fn from_u32(value: u32) -> Self {
        match value {
            0 => Self::Normal,
            1 => Self::Low,
            _ => Self::UltraLow,
        }
    }

    /// Exact string accepted by `new tizentvwasm.ElementaryMediaStreamSource(latencyMode, renderingMode)`
    /// (`library_tizen_emss.js:338-342`).
    pub const fn as_emss_str(self) -> &'static str {
        match self {
            Self::Normal => "latency-mode-normal",
            Self::Low => "latency-mode-low",
            Self::UltraLow => "latency-mode-ultra-low",
        }
    }
}

/// EMSS video track configuration matching `ElementaryVideoTrackConfig`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmssVideoConfig {
    pub mime_type: &'static str,
    pub width: u32,
    pub height: u32,
    pub framerate_num: u32,
    pub framerate_den: u32,
    pub decoding_mode: &'static str,
}

/// EMSS audio track configuration matching `ElementaryAudioTrackConfig`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmssAudioConfig {
    pub mime_type: &'static str,
    pub sample_format: &'static str,
    pub channel_layout: &'static str,
    pub channel_count: u32,
    pub sample_rate: u32,
    pub decoding_mode: &'static str,
}

/// One elementary media packet handed to `SideThreadElementaryMediaTrack.appendPacketSync`.
#[derive(Clone, Copy, Debug)]
pub struct EmssPacket<'a> {
    pub pts_sec: f64,
    pub dts_sec: f64,
    pub duration_sec: f64,
    pub is_keyframe: bool,
    pub width: u32,
    pub height: u32,
    pub framerate_num: u32,
    pub framerate_den: u32,
    pub session_id: i32,
    pub data: &'a [u8],
}

/// Errors returned by EMSS configuration or packet submission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmssError {
    UnsupportedFormat(String),
    UnsupportedChannelLayout(u32),
    NotAvailable,
    TrackRejected,
    Timeout,
    BufferFull,
    ExpectsKeyframe,
    AppendFailed(i32),
}

impl EmssError {
    pub fn from_code(code: i32) -> Self {
        match code {
            -1 => Self::NotAvailable,
            -2 => Self::TrackRejected,
            -3 => Self::Timeout,
            -29 => Self::BufferFull,
            -30 => Self::ExpectsKeyframe,
            other => Self::AppendFailed(other),
        }
    }
}

impl std::fmt::Display for EmssError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedFormat(msg) => write!(f, "unsupported video format: {msg}"),
            Self::UnsupportedChannelLayout(ch) => write!(f, "unsupported audio channels: {ch}"),
            Self::NotAvailable => write!(f, "tizentvwasm ElementaryMediaStreamSource unavailable"),
            Self::TrackRejected => write!(f, "Samsung TV rejected the media track configuration"),
            Self::Timeout => write!(f, "media pipeline setup timed out"),
            Self::BufferFull => write!(f, "EMSS decoder buffer full"),
            Self::ExpectsKeyframe => write!(f, "EMSS decoder requires a keyframe (IDR)"),
            Self::AppendFailed(code) => write!(f, "EMSS appendPacket failed (code {code})"),
        }
    }
}

impl std::error::Error for EmssError {}

/// Selects the lowest codec profile/level MIME string accepted by Samsung's EMSS
/// hardware decoder for `(video_format, width, height, fps)`, matching
/// `brightcraft/moonlight-tizen` v2.0.0 `wasm/wasmplayer.cpp:225-396`.
///
/// Rejects 144 FPS (`brightcraft` v1.20.0: causes EMSS initialization failure on
/// Samsung TVs) and dimensions/rates above codec level limits.
pub fn select_video_mime(
    video_format: u32,
    width: u32,
    height: u32,
    fps: u32,
) -> Result<&'static str, EmssError> {
    if width == 0 || height == 0 || fps == 0 || fps > 120 {
        return Err(EmssError::UnsupportedFormat(format!(
            "{width}x{height}@{fps} FPS is outside supported Samsung TV bounds (max 120 FPS)"
        )));
    }

    if video_format & VIDEO_FORMAT_H264 != 0 {
        let mb_w = u64::from(width).div_ceil(16);
        let mb_h = u64::from(height).div_ceil(16);
        let mb_per_frame = mb_w * mb_h;
        let mb_per_sec = mb_per_frame * u64::from(fps);
        if mb_per_frame <= 3_600 && mb_per_sec <= 108_000 {
            Ok(r#"video/mp4; codecs="avc1.64001F""#)
        } else if mb_per_frame <= 5_120 && mb_per_sec <= 216_000 {
            Ok(r#"video/mp4; codecs="avc1.640020""#)
        } else if mb_per_frame <= 8_192 && mb_per_sec <= 245_760 {
            Ok(r#"video/mp4; codecs="avc1.640029""#)
        } else if mb_per_frame <= 8_704 && mb_per_sec <= 522_240 {
            Ok(r#"video/mp4; codecs="avc1.64002A""#)
        } else if mb_per_frame <= 22_080 && mb_per_sec <= 589_824 {
            Ok(r#"video/mp4; codecs="avc1.640032""#)
        } else if mb_per_frame <= 36_864 && mb_per_sec <= 983_040 {
            Ok(r#"video/mp4; codecs="avc1.640033""#)
        } else if mb_per_frame <= 36_864 && mb_per_sec <= 2_073_600 {
            Ok(r#"video/mp4; codecs="avc1.640034""#)
        } else if mb_per_frame <= 139_264 && mb_per_sec <= 4_177_920 {
            Ok(r#"video/mp4; codecs="avc1.64003C""#)
        } else {
            Err(EmssError::UnsupportedFormat(format!(
                "H.264 {width}x{height}@{fps} exceeds Level 6.0"
            )))
        }
    } else if video_format & VIDEO_FORMAT_H265_MAIN10 != 0 {
        select_hevc_level(width, height, fps, true)
    } else if video_format & VIDEO_FORMAT_H265 != 0 {
        select_hevc_level(width, height, fps, false)
    } else if video_format & VIDEO_FORMAT_AV1_MAIN10 != 0 {
        select_av1_level(width, height, fps, true)
    } else if video_format & VIDEO_FORMAT_AV1_MAIN8 != 0 {
        select_av1_level(width, height, fps, false)
    } else {
        Err(EmssError::UnsupportedFormat(format!(
            "unknown videoFormat 0x{video_format:x}"
        )))
    }
}

fn select_hevc_level(
    width: u32,
    height: u32,
    fps: u32,
    main10: bool,
) -> Result<&'static str, EmssError> {
    let luma = u64::from(width) * u64::from(height);
    let rate = luma * u64::from(fps);
    let mime = if luma <= 552_960 && rate <= 16_588_800 {
        if main10 { r#"video/mp4; codecs="hev1.2.4.L90.B0""# } else { r#"video/mp4; codecs="hev1.1.6.L90.B0""# }
    } else if luma <= 983_040 && rate <= 33_177_600 {
        if main10 { r#"video/mp4; codecs="hev1.2.4.L93.B0""# } else { r#"video/mp4; codecs="hev1.1.6.L93.B0""# }
    } else if luma <= 2_228_224 && rate <= 66_846_720 {
        if main10 { r#"video/mp4; codecs="hev1.2.4.L120.B0""# } else { r#"video/mp4; codecs="hev1.1.6.L120.B0""# }
    } else if luma <= 2_228_224 && rate <= 133_693_440 {
        if main10 { r#"video/mp4; codecs="hev1.2.4.L123.B0""# } else { r#"video/mp4; codecs="hev1.1.6.L123.B0""# }
    } else if luma <= 8_912_896 && rate <= 267_386_880 {
        if main10 { r#"video/mp4; codecs="hev1.2.4.L150.B0""# } else { r#"video/mp4; codecs="hev1.1.6.L150.B0""# }
    } else if luma <= 8_912_896 && rate <= 534_773_760 {
        if main10 { r#"video/mp4; codecs="hev1.2.4.L153.B0""# } else { r#"video/mp4; codecs="hev1.1.6.L153.B0""# }
    } else if luma <= 8_912_896 && rate <= 1_069_547_520 {
        if main10 { r#"video/mp4; codecs="hev1.2.4.L156.B0""# } else { r#"video/mp4; codecs="hev1.1.6.L156.B0""# }
    } else {
        return Err(EmssError::UnsupportedFormat(format!(
            "HEVC{} {width}x{height}@{fps} exceeds Level 5.2",
            if main10 { " Main10" } else { "" }
        )));
    };
    Ok(mime)
}

fn select_av1_level(
    width: u32,
    height: u32,
    fps: u32,
    main10: bool,
) -> Result<&'static str, EmssError> {
    let luma = u64::from(width) * u64::from(height);
    let rate = luma * u64::from(fps);
    let mime = if luma <= 665_856 && rate <= 19_975_680 {
        if main10 { r#"video/mp4; codecs="av01.0.04M.10""# } else { r#"video/mp4; codecs="av01.0.04M.08""# }
    } else if luma <= 1_065_024 && rate <= 31_950_720 {
        if main10 { r#"video/mp4; codecs="av01.0.05M.10""# } else { r#"video/mp4; codecs="av01.0.05M.08""# }
    } else if luma <= 2_359_296 && rate <= 70_778_880 {
        if main10 { r#"video/mp4; codecs="av01.0.08M.10""# } else { r#"video/mp4; codecs="av01.0.08M.08""# }
    } else if luma <= 2_359_296 && rate <= 141_557_760 {
        if main10 { r#"video/mp4; codecs="av01.0.09M.10""# } else { r#"video/mp4; codecs="av01.0.09M.08""# }
    } else if luma <= 8_912_896 && rate <= 267_386_880 {
        if main10 { r#"video/mp4; codecs="av01.0.12M.10""# } else { r#"video/mp4; codecs="av01.0.12M.08""# }
    } else if luma <= 8_912_896 && rate <= 534_773_760 {
        if main10 { r#"video/mp4; codecs="av01.0.13M.10""# } else { r#"video/mp4; codecs="av01.0.13M.08""# }
    } else if luma <= 8_912_896 && rate <= 1_069_547_520 {
        if main10 { r#"video/mp4; codecs="av01.0.14M.10""# } else { r#"video/mp4; codecs="av01.0.14M.08""# }
    } else {
        return Err(EmssError::UnsupportedFormat(format!(
            "AV1{} {width}x{height}@{fps} exceeds Level 5.2",
            if main10 { " Main10" } else { "" }
        )));
    };
    Ok(mime)
}

/// Builds an EMSS hardware video track configuration for the negotiated stream.
pub fn build_video_config(
    video_format: u32,
    width: u32,
    height: u32,
    fps: u32,
) -> Result<EmssVideoConfig, EmssError> {
    let mime_type = select_video_mime(video_format, width, height, fps)?;
    Ok(EmssVideoConfig {
        mime_type,
        width,
        height,
        framerate_num: fps,
        framerate_den: 1,
        decoding_mode: "hardware",
    })
}

/// Builds an EMSS 48 kHz S16LE PCM audio track configuration for 2, 6, or 8 channels.
pub fn build_audio_config(channel_count: u32) -> Result<EmssAudioConfig, EmssError> {
    let channel_layout = match channel_count {
        2 => "ChannelLayoutStereo",
        6 => "ChannelLayout5_1",
        8 => "ChannelLayout7_1",
        other => return Err(EmssError::UnsupportedChannelLayout(other)),
    };
    Ok(EmssAudioConfig {
        mime_type: EMSS_AUDIO_PCM_MIME,
        sample_format: "SampleFormatS16",
        channel_layout,
        channel_count,
        sample_rate: EMSS_AUDIO_SAMPLE_RATE,
        decoding_mode: "hardware",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_expected_emss_mime_profiles() {
        assert_eq!(
            select_video_mime(VIDEO_FORMAT_H264, 1920, 1080, 60).unwrap(),
            r#"video/mp4; codecs="avc1.64002A""#
        );
        assert_eq!(
            select_video_mime(VIDEO_FORMAT_H265, 3840, 2160, 60).unwrap(),
            r#"video/mp4; codecs="hev1.1.6.L153.B0""#
        );
        assert_eq!(
            select_video_mime(VIDEO_FORMAT_H265_MAIN10, 3840, 2160, 60).unwrap(),
            r#"video/mp4; codecs="hev1.2.4.L153.B0""#
        );
        assert_eq!(
            select_video_mime(VIDEO_FORMAT_H265_MAIN10, 3840, 2160, 120).unwrap(),
            r#"video/mp4; codecs="hev1.2.4.L156.B0""#
        );
        assert_eq!(
            select_video_mime(VIDEO_FORMAT_AV1_MAIN8, 3840, 2160, 60).unwrap(),
            r#"video/mp4; codecs="av01.0.13M.08""#
        );
        assert_eq!(
            select_video_mime(VIDEO_FORMAT_AV1_MAIN10, 3840, 2160, 120).unwrap(),
            r#"video/mp4; codecs="av01.0.14M.10""#
        );
    }

    #[test]
    fn rejects_unsupported_144_fps() {
        assert!(select_video_mime(VIDEO_FORMAT_H265, 3840, 2160, 144).is_err());
    }

    #[test]
    fn builds_audio_configs_for_stereo_51_71() {
        assert_eq!(build_audio_config(2).unwrap().channel_layout, "ChannelLayoutStereo");
        assert_eq!(build_audio_config(6).unwrap().channel_layout, "ChannelLayout5_1");
        assert_eq!(build_audio_config(8).unwrap().channel_layout, "ChannelLayout7_1");
        assert!(build_audio_config(4).is_err());
    }
}
