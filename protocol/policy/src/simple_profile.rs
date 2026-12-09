//! The simple settings layer: three plain choices — what the stream favours, how much picture
//! quality it may spend, and whether HDR may be used — mapped onto the concrete settings both apps
//! already have. The screen stays this device's own resolution and refresh rate.
//!
//! Everything here is pure: the caller passes what it measured at run time (display size and
//! refresh rate, HDR output, codec support, and what the PC offers), so the mapping follows this
//! device and this PC and never a vendor or model name. A stream keeps its values as concrete
//! settings, so a user who never opens Settings is not touched by this module.
//!
//! The choices are stored by each app (`simple_smoothness`, `simple_picture`, `simple_hdr` on
//! Android, the same fields in desktop Nightjar's `settings.json`). The rows show "Custom" when
//! the current settings match no combination, and "Back to recommended" writes the recommended
//! one: [`chosen`] is that comparison, over exactly the values [`values`] writes.

use serde::{Deserialize, Serialize};

/// What the stream should favour: the measured recommendation, a smooth cadence, a balance, or the
/// lowest delay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Smoothness {
    /// The recommended pace: the newest picture at each refresh, with variable refresh rate where
    /// the screen offers it. It is what a fresh install and Back to recommended use.
    Auto,
    /// Every picture in turn, held for up to four refreshes: the steadiest cadence, a little more
    /// delay. Variable refresh rate is off, since it replaces the pacing.
    Smoothest,
    /// One picture per stream turn, always the newest: smooth fixed-refresh pacing with lower delay
    /// than Smoothest. Variable refresh rate is off so it does not override Balanced pacing.
    Balanced,
    /// Immediate presentation without waiting for V-Sync, VRR, or fractional holds: lowest delay.
    LowestDelay,
}

/// How much picture quality the stream may spend for its data and power.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Picture {
    /// The bitrate for the size and frame rate, and the codec the PC offers.
    Auto,
    /// 1.5× that bitrate: sharper, more network. Nothing is turned down behind the player's back.
    Best,
    /// 0.6× that bitrate, with the bitrate and quality lowered when the link or the device struggles.
    SaveData,
}

/// Whether HDR may be asked for when this screen, decoder and PC can all show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Hdr {
    /// HDR where every part of the chain supports it, SDR otherwise.
    Auto,
    /// SDR always.
    Off,
}

/// The three simple choices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choices {
    pub smoothness: Smoothness,
    pub picture: Picture,
    pub hdr: Hdr,
}

impl Default for Choices {
    fn default() -> Self {
        Self { smoothness: Smoothness::Auto, picture: Picture::Auto, hdr: Hdr::Auto }
    }
}

impl Choices {
    pub fn from_keys(smoothness: &str, picture: &str, hdr: &str) -> Self {
        Self {
            smoothness: Smoothness::from_key(smoothness),
            picture: Picture::from_key(picture),
            hdr: Hdr::from_key(hdr),
        }
    }

    pub fn keys(self) -> (&'static str, &'static str, &'static str) {
        (self.smoothness.key(), self.picture.key(), self.hdr.key())
    }
}

impl Smoothness {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Smoothest, Self::Balanced, Self::LowestDelay];

    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Smoothest => "smoothest",
            Self::Balanced => "balanced",
            Self::LowestDelay => "lowest-delay",
        }
    }

    /// Anything a newer version stored reads as the recommended choice.
    pub fn from_key(key: &str) -> Self {
        Self::ALL.into_iter().find(|choice| choice.key() == key).unwrap_or(Self::Auto)
    }

    /// English label; the apps translate it as they show it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (recommended)",
            Self::Smoothest => "Smoothest",
            Self::Balanced => "Balanced",
            Self::LowestDelay => "Lowest delay",
        }
    }
}

impl Picture {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Best, Self::SaveData];

    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Best => "best",
            Self::SaveData => "save-data",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL.into_iter().find(|choice| choice.key() == key).unwrap_or(Self::Auto)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (recommended)",
            Self::Best => "Best",
            Self::SaveData => "Save data",
        }
    }
}

impl Hdr {
    pub const ALL: [Self; 2] = [Self::Auto, Self::Off];

    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }

    pub fn from_key(key: &str) -> Self {
        Self::ALL.into_iter().find(|choice| choice.key() == key).unwrap_or(Self::Auto)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (recommended)",
            Self::Off => "Off",
        }
    }
}

/// This device's screen, as it reports itself now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Display {
    pub width: u32,
    pub height: u32,
    /// The refresh rate the stream starts at. Rounded, as the hosts take it.
    pub refresh_hz: u32,
    /// The screen shows HDR10 (the format the PC encodes).
    pub hdr: bool,
    /// The screen offers variable refresh rate.
    pub vrr: bool,
}

impl Default for Display {
    fn default() -> Self {
        Self { width: 1920, height: 1080, refresh_hz: 60, hdr: false, vrr: false }
    }
}

impl Display {
    /// The stream frame rate the screen asks for: its own refresh rate, in the hosts' 1–1000 Hz
    /// range. 0 or an unreadable rate is 60 Hz, as the apps start when the screen cannot be read.
    pub fn frame_rate(&self) -> u32 {
        if self.refresh_hz == 0 {
            60
        } else {
            self.refresh_hz.clamp(1, 1000)
        }
    }
}

/// What this device's decoder measured, and which codecs it decodes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decoder {
    pub h264: bool,
    pub hevc: bool,
    pub av1: bool,
    /// It decodes 10-bit HDR at all.
    pub hdr: bool,
}

impl Default for Decoder {
    fn default() -> Self {
        Self { h264: true, hevc: false, av1: false, hdr: false }
    }
}

/// What the paired PC offers. `None` is not known yet, which never rules anything out: the
/// stream's own negotiation then picks what the PC really takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Host {
    pub hdr: Option<bool>,
    pub hevc: Option<bool>,
    pub av1: Option<bool>,
}

/// What this device and PC measured: the mapping's whole input.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub display: Display,
    pub decoder: Decoder,
    pub host: Host,
}

/// The pacing the simple layer asks for (Android's `frame_pacing` and desktop's `FramePacing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Pacing {
    Latency,
    Balanced,
    Smoothest,
}

/// The codec the simple layer asks for. `Auto` lets the stream negotiate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Codec {
    #[default]
    Auto,
    H264,
    Hevc,
    Av1,
}

/// The bitrate the simple layer asks for: the app's usual one, or a fraction of it in tenths of a
/// percent (1500 is 1.5×).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Bitrate {
    Default,
    Factor(u32),
}

/// Whether the quality ladder may lower the resolution for this stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdaptiveQuality {
    Off,
    SavePower,
}

/// The concrete settings the choices mean, for a stream from this device and PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Values {
    /// The stream uses this screen's own size and rate (the apps' native resolution).
    pub native_resolution: bool,
    /// `None` is the screen's own rate, which the simple layer always asks for: a decode time is
    /// not a sustained rate, so nothing measured caps it. `Some(rate)` is a lower rate the player
    /// set by hand, which reads as Custom.
    pub fps: Option<u32>,
    pub pacing: Pacing,
    /// Variable refresh rate where the screen offers it (Auto only; Balanced, Smoothest, and
    /// Lowest delay keep VRR off so their own pacing or immediate presentation takes effect).
    pub vrr: bool,
    /// V-Sync (desktop): on for Auto, Balanced, and Smoothest; off for Lowest delay so frames show
    /// immediately. Platforms without a V-Sync switch ignore this field.
    pub vsync: bool,
    /// Fractional V-Sync (2x–4x even cadence hold): on for Auto, Balanced, and Smoothest; off for
    /// Lowest delay so frames on higher-refresh displays never wait for a held turn.
    pub fractional_vsync: bool,
    /// The decoding and input switches that cut latency stay on.
    pub latency_switches: bool,
    /// Balanced drops late pictures (the newest one at each refresh); always on for the simple layer.
    pub drop_late_frames: bool,
    /// The PC's frame times, a pacing the simple layer does not choose.
    pub host_frame_times: bool,
    /// Real VRR (`present_at_host_times`/`checkbox_real_vrr`) when VRR is on; `None` when VRR is off,
    /// where the value does not change anything.
    pub real_vrr: Option<bool>,
    /// The lower refresh rate setting, off: the screen keeps its own rate.
    pub reduce_refresh: bool,
    /// The content-rate vote, off: the screen keeps its own rate.
    pub content_rate: bool,
    pub bitrate: Bitrate,
    pub codec: Codec,
    pub hdr: bool,
    /// The bitrate drops while the link struggles, instead of a stutter.
    pub adaptive_bitrate: bool,
    pub adaptive_quality: AdaptiveQuality,
}

/// What a stream's current settings say, for [`matches`]: the apps read their own stored values
/// into this, with a `None` frame rate when it follows the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Current {
    pub native_resolution: bool,
    pub fps: Option<u32>,
    /// `None` is a pacing the simple layer does not set (the frame rate limit, the PC's frame
    /// times): the settings read as Custom.
    pub pacing: Option<Pacing>,
    pub vrr: bool,
    /// V-Sync on platforms that expose a V-Sync switch (desktop); `None` on platforms without one
    /// (Android), where it does not cause a mismatch.
    pub vsync: Option<bool>,
    /// Fractional V-Sync (`checkbox_fractional_vsync` / `fractional_vsync`); `None` falls back to
    /// matching the profile's default for callers that omit the field.
    pub fractional_vsync: Option<bool>,
    pub latency_switches: bool,
    pub drop_late_frames: bool,
    pub host_frame_times: bool,
    pub real_vrr: bool,
    pub reduce_refresh: bool,
    pub content_rate: bool,
    /// The bitrate the stream would use, against the app's bitrate for the size and rate.
    pub bitrate_milli: Option<u32>,
    pub codec: Codec,
    pub hdr: bool,
    pub adaptive_bitrate: bool,
    /// `None` is a quality mode the simple layer does not set (Prefer motion, Prefer detail).
    pub adaptive_quality: Option<AdaptiveQuality>,
    /// The choices last stored by the player, when there are any: a choice the settings still match
    /// is shown as itself, so Auto and an equal profile are told apart.
    pub stored_smoothness: Option<Smoothness>,
    pub stored_picture: Option<Picture>,
    pub stored_hdr: Option<Hdr>,
}

/// The profile "Auto (recommended)" starts from: the newest picture at each refresh, with variable
/// refresh rate where the screen offers it, the bitrate for the size and rate, and HDR wherever the
/// whole chain supports it.
pub fn recommended(_capabilities: &Capabilities) -> Choices {
    Choices { smoothness: Smoothness::Auto, picture: Picture::Auto, hdr: Hdr::Auto }
}

/// The concrete settings a set of choices means on this device and PC.
pub fn values(choices: Choices, capabilities: &Capabilities) -> Values {
    let display = &capabilities.display;
    let decoder = &capabilities.decoder;
    let host = &capabilities.host;
    // The codec stays Auto: a stream negotiates the best one both ends decode, and forcing a codec
    // the PC does not offer would fail the start instead of improving it. The decoder's codecs still
    // matter for HDR, which needs a 10-bit one both ends carry.
    let codec = Codec::Auto;
    let bitrate = match choices.picture {
        Picture::Auto => Bitrate::Default,
        Picture::Best => Bitrate::Factor(1500),
        Picture::SaveData => Bitrate::Factor(600),
    };
    // The screen's own rate: a decoder's benchmark time measures how long one frame takes to
    // decode, which says nothing about how many frames a second it sustains, so it never caps the
    // stream. A lower rate is the player's own choice and reads as Custom.
    let fps = None;
    let hdr = choices.hdr == Hdr::Auto
        && display.hdr
        && decoder.hdr
        && (decoder.hevc || decoder.av1)
        && host.hdr != Some(false)
        && (host.hevc != Some(false) || host.av1 != Some(false));
    Values {
        native_resolution: true,
        fps,
        pacing: match choices.smoothness {
            Smoothness::Auto | Smoothness::LowestDelay => Pacing::Latency,
            Smoothness::Balanced => Pacing::Balanced,
            Smoothness::Smoothest => Pacing::Smoothest,
        },
        // Only Auto uses VRR where the screen offers it: Balanced and Smoothest turn VRR off so
        // their fixed-refresh pacing is not overridden by VRR, and Lowest delay turns VRR, V-Sync,
        // and fractional V-Sync off so frames present immediately.
        vrr: choices.smoothness == Smoothness::Auto && display.vrr,
        vsync: choices.smoothness != Smoothness::LowestDelay,
        fractional_vsync: choices.smoothness != Smoothness::LowestDelay,
        latency_switches: true,
        drop_late_frames: true,
        host_frame_times: false,
        real_vrr: (choices.smoothness == Smoothness::Auto && display.vrr).then_some(true),
        reduce_refresh: false,
        content_rate: false,
        bitrate,
        codec,
        hdr,
        adaptive_bitrate: choices.picture == Picture::SaveData,
        adaptive_quality: if choices.picture == Picture::SaveData {
            AdaptiveQuality::SavePower
        } else {
            AdaptiveQuality::Off
        },
    }
}

/// Whether a stream's settings are exactly what these choices write on this device and PC.
pub fn matches(choices: Choices, capabilities: &Capabilities, current: &Current) -> bool {
    let (Some(pacing), Some(adaptive_quality)) = (current.pacing, current.adaptive_quality) else {
        return false;
    };
    let wanted = values(choices, capabilities);
    let expected = Values {
        native_resolution: current.native_resolution,
        fps: current.fps,
        pacing,
        vrr: current.vrr,
        vsync: current.vsync.unwrap_or(wanted.vsync),
        fractional_vsync: current.fractional_vsync.unwrap_or(wanted.fractional_vsync),
        latency_switches: current.latency_switches,
        drop_late_frames: current.drop_late_frames,
        host_frame_times: current.host_frame_times,
        // Real VRR only matters with VRR on; off, its stored value changes nothing.
        real_vrr: wanted.vrr.then_some(current.real_vrr),
        reduce_refresh: current.reduce_refresh,
        content_rate: current.content_rate,
        bitrate: match current.bitrate_milli {
            None => Bitrate::Default,
            Some(milli) => Bitrate::Factor(milli),
        },
        codec: current.codec,
        hdr: current.hdr,
        adaptive_bitrate: current.adaptive_bitrate,
        adaptive_quality,
    };
    wanted == expected
}

/// The choices a stream's settings are, or `None` for Custom. Only the choices the player last stored
/// count: a hand change that happens to equal another profile still reads as Custom. A request from
/// before the stored choices existed reads as the recommended combination when it matches exactly.
pub fn chosen(current: &Current, capabilities: &Capabilities) -> Option<Choices> {
    let stored = match (current.stored_smoothness, current.stored_picture, current.stored_hdr) {
        (Some(smoothness), Some(picture), Some(hdr)) => Choices { smoothness, picture, hdr },
        (None, None, None) => recommended(capabilities),
        _ => return None,
    };
    // The HDR row shows what the stream does, not what a choice was meant to do. A fresh install
    // stores nothing (Android) or Auto (desktop), and the HDR switch it never set leaves the stream
    // in SDR, so the row reads Off until the player chooses Auto or turns HDR on in the Video
    // settings. A stream that asks for HDR reads Auto. On a chain that cannot show HDR at all both
    // choices stream the same SDR picture, so the stored choice stands there.
    let shown = Choices { hdr: shown_hdr(stored.hdr, capabilities, current), ..stored };
    matches(shown, capabilities, current).then_some(shown)
}

/// The HDR choice the HDR row shows for a stream in `current`: Auto while it asks for HDR, Off while
/// HDR could stream but is turned off, and the stored choice on a chain that cannot show HDR.
fn shown_hdr(stored: Hdr, capabilities: &Capabilities, current: &Current) -> Hdr {
    let could = values(Choices { hdr: Hdr::Auto, ..Choices::default() }, capabilities).hdr;
    match (current.hdr, could) {
        (true, _) => Hdr::Auto,
        (false, true) => Hdr::Off,
        (false, false) => stored,
    }
}

/// The JNI wire format: one JSON request in, one JSON answer out. Android's
/// `SimpleProfileModel` sends these; `protocol/android/src/simple_profile.rs` checks the answers
/// against the shared contract file.
pub mod json {
    use super::*;
    use serde_json::{json, Value};

    #[derive(Deserialize)]
    struct Request {
        op: String,
        #[serde(default)]
        smoothness: Option<String>,
        #[serde(default)]
        picture: Option<String>,
        #[serde(default)]
        hdr: Option<String>,
        #[serde(default)]
        display: Option<Display>,
        #[serde(default)]
        decoder: Option<Decoder>,
        #[serde(default)]
        host: Option<Host>,
        #[serde(default)]
        current: Option<Current>,
    }

    fn choices(request: &Request) -> Choices {
        Choices::from_keys(
            request.smoothness.as_deref().unwrap_or("auto"),
            request.picture.as_deref().unwrap_or("auto"),
            request.hdr.as_deref().unwrap_or("auto"),
        )
    }

    fn capabilities(request: &Request) -> Capabilities {
        Capabilities {
            display: request.display.unwrap_or_default(),
            decoder: request.decoder.unwrap_or_default(),
            host: request.host.unwrap_or_default(),
        }
    }

    fn bitrate(value: Bitrate) -> Value {
        match value {
            Bitrate::Default => json!({"mode": "default"}),
            Bitrate::Factor(milli) => json!({"mode": "factor", "milli": milli}),
        }
    }

    fn values_json(values: &Values) -> Value {
        json!({
            "native_resolution": values.native_resolution,
            "fps": values.fps,
            "pacing": values.pacing,
            "vrr": values.vrr,
            "vsync": values.vsync,
            "fractional_vsync": values.fractional_vsync,
            "latency_switches": values.latency_switches,
            "drop_late_frames": values.drop_late_frames,
            "host_frame_times": values.host_frame_times,
            "real_vrr": values.real_vrr,
            "reduce_refresh": values.reduce_refresh,
            "content_rate": values.content_rate,
            "bitrate": bitrate(values.bitrate),
            "codec": values.codec,
            "hdr": values.hdr,
            "adaptive_bitrate": values.adaptive_bitrate,
            "adaptive_quality": values.adaptive_quality,
        })
    }

    pub fn call(request: &str) -> String {
        let request: Request = match serde_json::from_str(request) {
            Ok(request) => request,
            Err(error) => return json!({"error": "invalid", "detail": error.to_string()}).to_string(),
        };
        let capabilities = capabilities(&request);
        let answer = match request.op.as_str() {
            "recommended" => json!(recommended(&capabilities)),
            "values" => values_json(&values(choices(&request), &capabilities)),
            "chosen" => match request.current {
                Some(current) => json!({"choices": chosen(&current, &capabilities)}),
                None => return json!({"error": "invalid", "detail": "chosen needs current"}).to_string(),
            },
            other => return json!({"error": "invalid", "detail": format!("unknown op {other}")}).to_string(),
        };
        json!({"ok": answer}).to_string()
    }
}

#[cfg(test)]
mod tests;
