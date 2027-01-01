//! "Sharper colored text": one choice, Off or On, for full color detail in a stream. Both
//! clients ask here which way a stream gets it: the codec's own 4:4:4 ([`crate::color::offer`])
//! where this device decodes it and the PC encodes it, else packed full chroma
//! ([`crate::full_chroma::before_launch`]) where the PC and this device share a packed mode.
//!
//! Native comes first: it is the codec's own 4:4:4, needs no packing pass on either side, and runs
//! on every engine and any host that encodes it. Packed is the way for decoders that only handle
//! 4:2:0. HDR takes priority over native 4:4:4 (as before), and packs only where the PC and this
//! device have a 10-bit packed mode in common, so a stream never drops HDR for it.
//!
//! The setting is stored in the two keys older versions read (`prefer_yuv444` or Android's
//! `checkbox_yuv444`, and `experimental_packed_444`): Off is both off, On both on. Android
//! asks through JSON over JNI ([`json`]); desktop calls [`decide`] directly.

use crate::color::{self, Refusal, Wants};
use crate::full_chroma::{self, Unavailable};
use rubylight_protocol::packed444::LAYERED_MODES;

/// What a stream's decision is made from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Input {
    /// The setting is On.
    pub auto: bool,
    /// HDR is on for this stream (the setting and an HDR display).
    pub hdr: bool,
    /// "Less color banding" (10-bit SDR) is on.
    pub sdr10: bool,
    /// PyroWave is the chosen codec: its 4:4:4 is a codec choice of its own.
    pub pyrowave: bool,
    /// The engine can stream packed full chroma (Android's former classic engine could not).
    pub packed_engine: bool,
    /// The formats the codec choice offers without 4:4:4 or 10-bit SDR.
    pub base: u32,
    /// The 4:4:4 and 10-bit formats this device decodes and draws ([`color::offer`]).
    pub decodable: u32,
    /// Why this device decodes none of the others.
    pub decoder_reason: String,
    /// The PC's codec support (`ServerCodecModeSupport`).
    pub host_scm: u32,
    /// The PC's packed modes, from its serverinfo or its last DESCRIBE; None when not known.
    pub host_packed: Option<u8>,
    /// The PC refused the last stream that asked for packed full chroma.
    pub packed_refused_before: bool,
}

/// How a stream gets sharper colored text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The codec's own 4:4:4: offer `formats` (the base formats with the 4:4:4 ones, and with
    /// 10-bit SDR on the 10-bit 4:4:4 format where both sides have it).
    Native { formats: u32 },
    /// Packed full chroma with these modes (`rubylight_protocol::packed444::mode_bit` bits), and
    /// why the codec's own 4:4:4 was not used (`Why::Decoder`, `Why::Host`, or `Why::Hdr`), so
    /// stream logs can explain the choice.
    Packed { modes: u8, native_refusal: Why },
    /// Without it, and why.
    Without(Why),
}

/// Why a stream goes without sharper colored text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// The setting is Off.
    Off,
    /// PyroWave is chosen.
    PyroWave,
    /// HDR is on and the PC and this device have no 10-bit packed mode in common: HDR wins.
    Hdr,
    /// This device decodes no 4:4:4 format and packs none of the PC's modes either, with the
    /// decoder check's reason.
    Decoder(String),
    /// The PC offers no packed mode (or refused it before) where packing was the way left, or it
    /// encodes no 4:4:4 format for this stream.
    Host,
    /// No decoder on this device passed the packed check.
    Device,
    /// The PC and this device each have packed modes, none of them the same.
    NoCommonMode,
}

impl Why {
    /// Whether the player is told, once per PC: a choice of theirs (Off, PyroWave, HDR) needs no word.
    pub fn worth_saying(&self) -> bool {
        !matches!(self, Why::Off | Why::PyroWave | Why::Hdr)
    }

    /// The reason's name on the JSON wire.
    pub fn key(&self) -> &'static str {
        match self {
            Why::Off => "off",
            Why::PyroWave => "pyrowave",
            Why::Hdr => "hdr",
            Why::Decoder(_) => "decoder",
            Why::Host => "host",
            Why::Device => "device",
            Why::NoCommonMode => "no_common_mode",
        }
    }
}

impl From<Unavailable> for Why {
    fn from(value: Unavailable) -> Self {
        match value {
            Unavailable::Host => Why::Host,
            Unavailable::Device => Why::Device,
            Unavailable::NoCommonMode => Why::NoCommonMode,
        }
    }
}

/// The codec's own 4:4:4 for `input`: the formats to offer, or why not. HDR takes priority over
/// it and is not asked here.
fn native_offer(input: &Input) -> Result<u32, Why> {
    let wants = Wants { yuv444: true, sdr10: input.sdr10, hdr: false, packed444: false, pyrowave: false };
    // A PC that would stream AV1 without the 4:4:4 format it encodes only for HEVC streams
    // HEVC instead, as `NvConnection.negotiateVideoFormats` and desktop's offer do.
    let mut base = input.base;
    if color::av1_given_up(base, wants, input.decodable, input.host_scm) != 0 {
        base &= !crate::stream_settings::VIDEO_FORMAT_AV1_MAIN8;
    }
    let offer = color::offer(base, wants, input.decodable, &input.decoder_reason, input.host_scm);
    match offer.yuv444 {
        Ok(()) => Ok(offer.formats),
        Err(Refusal::Decoder(reason)) => Err(Why::Decoder(reason)),
        Err(_) => Err(Why::Host),
    }
}

/// How the stream for `input` gets sharper colored text. `device_packed` verifies the packed modes
/// this device decodes; it costs a decode, so it runs only when the packed step needs it.
pub fn decide(input: &Input, device_packed: impl FnOnce() -> u8) -> Pick {
    if !input.auto {
        return Pick::Without(Why::Off);
    }
    if input.pyrowave {
        return Pick::Without(Why::PyroWave);
    }
    // The codec's own 4:4:4. HDR takes priority over it.
    let mut native_refusal = None;
    if !input.hdr {
        match native_offer(input) {
            Ok(formats) => return Pick::Native { formats },
            Err(why) => native_refusal = Some(why),
        }
    }
    let mut packed_refusal = None;
    if input.packed_engine {
        match full_chroma::before_launch(input.host_packed, input.packed_refused_before, device_packed) {
            Ok(modes) if !input.hdr => {
                return Pick::Packed {
                    modes,
                    native_refusal: native_refusal.unwrap_or(Why::Host),
                };
            }
            // With HDR only a 10-bit mode both sides have: a PC whose modes are not known before
            // the launch is not asked for packed with HDR on.
            Ok(modes) => {
                let ten_bit = modes & input.host_packed.unwrap_or(0) & LAYERED_MODES;
                return if ten_bit != 0 {
                    Pick::Packed { modes: ten_bit, native_refusal: Why::Hdr }
                } else {
                    Pick::Without(Why::Hdr)
                };
            }
            Err(unavailable) => packed_refusal = Some(Why::from(unavailable)),
        }
    }
    Pick::Without(limit(native_refusal, packed_refusal))
}

/// [`decide`], and why a stream that asked for 4:4:4 starts without it, in a problem report's words
/// ([`without_444`]).
pub fn decide_and_say(input: &Input, device_packed: impl FnOnce() -> u8) -> (Pick, Option<String>) {
    let mut device_modes = None;
    let pick = decide(input, || *device_modes.insert(device_packed()));
    (pick, without_444(input, device_modes))
}

/// Why a stream that asked for 4:4:4 starts without it, in a problem report's words: what ruled out
/// the codec's own and what ruled out packed, since it is often not the same side ([`Why`] names
/// one, for the notice). None with 4:4:4 and for Off. `device_modes`: what the packed check answered,
/// None where [`decide`] did not run it.
pub fn without_444(input: &Input, device_modes: Option<u8>) -> Option<String> {
    if !input.auto {
        return None;
    }
    // PyroWave's own 4:4:4 is a format of that codec, and nothing here rules it out.
    if input.pyrowave {
        return Some("PyroWave is chosen, so no other 4:4:4 is asked for".to_owned());
    }
    let native = if input.hdr {
        "HDR goes before native 4:4:4".to_owned()
    } else {
        match native_offer(input) {
            Ok(_) => return None,
            Err(Why::Decoder(reason)) if !reason.is_empty() => reason,
            Err(Why::Decoder(_)) => "this device decodes no native 4:4:4".to_owned(),
            Err(_) if color::encodes_444(input.host_scm) => {
                "the PC and this device share no native 4:4:4 for this codec".to_owned()
            }
            Err(_) => "the PC offers no native 4:4:4".to_owned(),
        }
    };
    let asked = full_chroma::before_launch(input.host_packed, input.packed_refused_before, || device_modes.unwrap_or(0));
    let packed = match asked {
        // The app leaves packed out only for the rest of a session in which it failed: the PC
        // refused it, or this device could not go on with it.
        _ if !input.packed_engine => "packed 4:4:4 failed earlier in this session",
        Err(Unavailable::Host) if input.host_packed.is_none() => "the PC refused packed 4:4:4 before",
        Err(Unavailable::Host) => "the PC offers no packed mode",
        Err(Unavailable::Device) => "no packed mode passed this device's check",
        Err(Unavailable::NoCommonMode) => "the PC and this device share no packed mode",
        Ok(_) if !input.hdr => return None,
        Ok(modes) => match input.host_packed {
            None => "the PC's packed modes aren't known, and HDR needs a 10-bit one",
            Some(host) if modes & host & LAYERED_MODES != 0 => return None,
            Some(_) => "the PC and this device share no 10-bit packed mode",
        },
    };
    Some(format!("{native}; {packed}"))
}

/// Whether [`decide`] would run its `device_packed` check for `input`: the codec's own 4:4:4 is
/// not the way, the packed step is, and the PC does not rule packed out. A launch asks before it
/// decides, so the decode the check costs runs where it does not hold the caller's thread.
pub fn needs_device_modes(input: &Input) -> bool {
    if !input.auto || input.pyrowave || !input.packed_engine {
        return false;
    }
    if !input.hdr && native_offer(input).is_ok() {
        return false;
    }
    full_chroma::device_modes_needed(input.host_packed, input.packed_refused_before)
}

/// The side that rules a stream out, from each step's refusal (None: the step did not run). Packed
/// is the way left for a device whose decoder has no 4:4:4 of the codec's own, so a PC that offers
/// no packed mode (or refused it before) is the limit even then; the device is named only where the
/// PC could have streamed it and this device can't take it.
fn limit(native: Option<Why>, packed: Option<Why>) -> Why {
    match (native, packed) {
        (_, Some(Why::Host)) => Why::Host,
        (Some(native), _) => native,
        (None, Some(packed)) => packed,
        (None, None) => Why::Hdr,
    }
}

/// One JSON request in, one JSON answer out, for Android's `SharpColor` (JNI): `{"ok": …}` or
/// `{"error": "invalid", "detail": …}`. The wire contract is `sharp_color_contract.json`, which
/// this crate's test and the app's test both read.
///
/// The request is `{"op": "decide", …}` with [`Input`]'s fields (`host_packed` may be null) and
/// `device_modes`: null until the app has verified them. When the packed step needs them and they
/// are null, the answer is `{"need_device_modes": true}`; the app verifies and asks again with them.
/// Otherwise the answer is one of `{"pick": "native", "formats": n}`, `{"pick": "packed",
/// "modes": n, "native_why": "hdr" | "decoder" | "host", "native_detail": text}` and
/// `{"pick": "without", "why": "off" | "pyrowave" | "hdr" | "decoder" | "host" | "device" |
/// "no_common_mode", "detail": text, "tell": bool}`, where `detail` / `native_detail` is the
/// decoder's reason (empty for the others) and `tell` says whether the player hears about it.
pub mod json {
    use super::*;
    use serde_json::{json, Value};

    #[derive(serde::Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case")]
    enum Request {
        Decide {
            auto: bool,
            hdr: bool,
            sdr10: bool,
            pyrowave: bool,
            packed_engine: bool,
            base: u32,
            decodable: u32,
            #[serde(default)]
            decoder_reason: String,
            host_scm: u32,
            host_packed: Option<u8>,
            packed_refused_before: bool,
            device_modes: Option<u8>,
        },
    }

    fn answer(pick: Pick) -> Value {
        match pick {
            Pick::Native { formats } => json!({"pick": "native", "formats": formats}),
            Pick::Packed { modes, native_refusal } => {
                let native_detail = match &native_refusal {
                    Why::Decoder(reason) => reason.clone(),
                    _ => String::new(),
                };
                json!({
                    "pick": "packed",
                    "modes": modes,
                    "native_why": native_refusal.key(),
                    "native_detail": native_detail,
                })
            }
            Pick::Without(why) => {
                let detail = match &why {
                    Why::Decoder(reason) => reason.clone(),
                    _ => String::new(),
                };
                json!({"pick": "without", "why": why.key(), "detail": detail, "tell": why.worth_saying()})
            }
        }
    }

    pub fn call(request: &str) -> String {
        let answer = match serde_json::from_str::<Request>(request) {
            Err(e) => return json!({"error": "invalid", "detail": e.to_string()}).to_string(),
            Ok(Request::Decide {
                auto,
                hdr,
                sdr10,
                pyrowave,
                packed_engine,
                base,
                decodable,
                decoder_reason,
                host_scm,
                host_packed,
                packed_refused_before,
                device_modes,
            }) => {
                let input = Input { auto, hdr, sdr10, pyrowave, packed_engine, base, decodable, decoder_reason, host_scm, host_packed, packed_refused_before };
                let mut asked = false;
                let pick = decide(&input, || {
                    asked = true;
                    device_modes.unwrap_or(0)
                });
                if asked && device_modes.is_none() {
                    json!({"need_device_modes": true})
                } else {
                    answer(pick)
                }
            }
        };
        json!({ "ok": answer }).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{YUV444_FORMATS, SDR10_FORMATS, YUV444_10_FORMATS};
    use crate::stream_settings::*;

    const HEVC: u32 = VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265;
    const AV1: u32 = VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265 | VIDEO_FORMAT_AV1_MAIN8;
    const SCM_444: u32 = SCM_H264 | SCM_HEVC | SCM_HEVC_MAIN10 | SCM_H264_HIGH8_444 | SCM_HEVC_REXT8_444 | SCM_HEVC_REXT10_444;
    const SCM_420: u32 = SCM_H264 | SCM_HEVC | SCM_HEVC_MAIN10;
    // Packed modes: HEVC 8-bit 1, HEVC 10-bit 2, AV1 8-bit 4, AV1 10-bit 8.
    const HEVC_8: u8 = 1;
    const HEVC_10: u8 = 2;
    const AV1_8: u8 = 4;

    fn auto() -> Input {
        Input {
            auto: true,
            packed_engine: true,
            base: HEVC,
            decodable: YUV444_FORMATS | SDR10_FORMATS | YUV444_10_FORMATS,
            host_scm: SCM_444,
            host_packed: Some(HEVC_8 | HEVC_10),
            ..Input::default()
        }
    }

    /// The decision, and whether the packed check ran; `needs_device_modes` must agree with the
    /// check `decide` runs, since a launch starts it before deciding.
    fn decided(input: &Input, device: u8) -> (Pick, bool) {
        let mut asked = false;
        let pick = decide(input, || {
            asked = true;
            device
        });
        assert_eq!(needs_device_modes(input), asked, "the pre-check names the decode decide runs");
        (pick, asked)
    }

    /// Its name, the stream, the packed modes this device decodes, the way the stream gets, whether
    /// the packed check ran, and the reason in a problem report.
    type Case = (&'static str, Input, u8, Pick, bool, Option<&'static str>);

    #[test]
    fn each_case_picks_its_way_and_says_why() {
        let cases: Vec<Case> = vec![
            ("off", Input { auto: false, ..auto() }, HEVC_8, Pick::Without(Why::Off), false, None),
            (
                "PyroWave",
                Input { pyrowave: true, ..auto() },
                HEVC_8,
                Pick::Without(Why::PyroWave),
                false,
                Some("PyroWave is chosen, so no other 4:4:4 is asked for"),
            ),
            ("native accepted", auto(), HEVC_8, Pick::Native { formats: HEVC | VIDEO_FORMAT_H265_REXT8_444 }, false, None),
            (
                "native refused by the decoder, then packed",
                Input { decodable: SDR10_FORMATS, decoder_reason: "no 4:4:4 profile".into(), ..auto() },
                HEVC_8,
                Pick::Packed { modes: HEVC_8, native_refusal: Why::Decoder("no 4:4:4 profile".into()) },
                true,
                None,
            ),
            (
                "native refused by the host, then packed",
                Input { host_scm: SCM_420, ..auto() },
                HEVC_8,
                Pick::Packed { modes: HEVC_8, native_refusal: Why::Host },
                true,
                None,
            ),
            (
                "neither side: the PC encodes no 4:4:4 and has no packed mode",
                Input { host_scm: SCM_420, host_packed: Some(0), ..auto() },
                HEVC_8,
                Pick::Without(Why::Host),
                false,
                Some("the PC offers no native 4:4:4; the PC offers no packed mode"),
            ),
            (
                "HDR with a 10-bit packed mode on both sides",
                Input { hdr: true, ..auto() },
                HEVC_8 | HEVC_10,
                Pick::Packed { modes: HEVC_10, native_refusal: Why::Hdr },
                true,
                None,
            ),
            (
                "NVIDIA-style host with AV1 4:2:0, HEVC 4:4:4 and all packed modes picks native HEVC 4:4:4",
                Input {
                    base: AV1,
                    host_scm: SCM_444 | SCM_AV1_MAIN8 | SCM_AV1_MAIN10,
                    host_packed: Some(0x0f),
                    decodable: VIDEO_FORMAT_H265_REXT8_444,
                    ..auto()
                },
                0x0f,
                Pick::Native { formats: HEVC | VIDEO_FORMAT_H265_REXT8_444 },
                false,
                None,
            ),
            (
                "HDR without a 10-bit packed mode in common: HDR wins",
                Input { hdr: true, ..auto() },
                HEVC_8,
                Pick::Without(Why::Hdr),
                true,
                Some("HDR goes before native 4:4:4; the PC and this device share no 10-bit packed mode"),
            ),
            (
                "HDR on a PC whose packed modes are not known before the launch",
                Input { hdr: true, host_packed: None, ..auto() },
                HEVC_8 | HEVC_10,
                Pick::Without(Why::Hdr),
                true,
                Some("HDR goes before native 4:4:4; the PC's packed modes aren't known, and HDR needs a 10-bit one"),
            ),
            (
                "AV1 given up for HEVC RExt",
                Input { base: AV1, host_scm: SCM_444 | SCM_AV1_MAIN8, ..auto() },
                HEVC_8,
                Pick::Native { formats: HEVC | VIDEO_FORMAT_H265_REXT8_444 },
                false,
                None,
            ),
            (
                "10-bit SDR with native: RExt 4:4:4 10-bit",
                Input { sdr10: true, ..auto() },
                HEVC_8,
                Pick::Native { formats: HEVC | VIDEO_FORMAT_H265_REXT10_444 },
                false,
                None,
            ),
            (
                "an engine without a packed path",
                Input { packed_engine: false, decodable: SDR10_FORMATS, decoder_reason: "no 4:4:4 profile".into(), ..auto() },
                HEVC_8,
                Pick::Without(Why::Decoder("no 4:4:4 profile".into())),
                false,
                Some("no 4:4:4 profile; packed 4:4:4 failed earlier in this session"),
            ),
            (
                "the device's packed check finds nothing: the native refusal is said first",
                Input { host_scm: SCM_420, ..auto() },
                0,
                Pick::Without(Why::Host),
                true,
                Some("the PC offers no native 4:4:4; no packed mode passed this device's check"),
            ),
            (
                "a decoder without 4:4:4 and a PC without a packed mode: the PC is the limit",
                Input { decodable: SDR10_FORMATS, decoder_reason: "no 4:4:4 profile".into(), host_packed: Some(0), ..auto() },
                HEVC_8,
                Pick::Without(Why::Host),
                false,
                Some("no 4:4:4 profile; the PC offers no packed mode"),
            ),
            (
                "a decoder without 4:4:4 and a PC that refused packed before",
                Input { decodable: SDR10_FORMATS, decoder_reason: "no 4:4:4 profile".into(), host_packed: None, packed_refused_before: true, ..auto() },
                HEVC_8,
                Pick::Without(Why::Host),
                false,
                Some("no 4:4:4 profile; the PC refused packed 4:4:4 before"),
            ),
            (
                "a PC that packs and a device that takes neither way: the device is the limit",
                Input { decodable: SDR10_FORMATS, decoder_reason: "no 4:4:4 profile".into(), ..auto() },
                0,
                Pick::Without(Why::Decoder("no 4:4:4 profile".into())),
                true,
                Some("no 4:4:4 profile; no packed mode passed this device's check"),
            ),
            (
                "no packed mode in common after a native refusal by the decoder",
                Input { decodable: 0, decoder_reason: "no 4:4:4 profile".into(), host_packed: Some(AV1_8), ..auto() },
                HEVC_8,
                Pick::Without(Why::Decoder("no 4:4:4 profile".into())),
                true,
                Some("no 4:4:4 profile; the PC and this device share no packed mode"),
            ),
            (
                "HDR and a PC that offers no packed mode",
                Input { hdr: true, host_packed: Some(0), ..auto() },
                HEVC_8 | HEVC_10,
                Pick::Without(Why::Host),
                false,
                Some("HDR goes before native 4:4:4; the PC offers no packed mode"),
            ),
        ];
        for (name, input, device, pick, checked, why) in cases {
            assert_eq!(decided(&input, device), (pick.clone(), checked), "{name}");
            assert_eq!(decide_and_say(&input, || device), (pick, why.map(str::to_owned)), "{name}");
        }
    }

    /// The row a problem report makes of them. Each names the side that ruled its way out: the PC of
    /// the first does encode 4:4:4, that of the second does pack, and nobody asked the third's.
    #[test]
    fn a_report_blames_only_the_side_that_ruled_a_way_out() {
        use nightjar_policy::video_codec::picture::{report, Picture};
        let row = |input: Input, device: u8, format: u32, hdr: Option<&str>| {
            let without_444 = decide_and_say(&input, || device).1;
            report(Picture { format, hdr, without_444: without_444.as_deref(), ..Picture::default() })
        };
        let hdr10 = Some("HDR10");
        assert_eq!(
            row(Input { hdr: true, host_packed: Some(0), ..auto() }, HEVC_10, VIDEO_FORMAT_H265_MAIN10, hdr10),
            "4:2:0 10-bit (4:4:4 not used: HDR goes before native 4:4:4; the PC offers no packed mode), HDR10"
        );
        assert_eq!(
            row(Input { host_scm: SCM_420, ..auto() }, 0, VIDEO_FORMAT_H265, None),
            "4:2:0 8-bit (4:4:4 not used: the PC offers no native 4:4:4; no packed mode passed this device's check), SDR"
        );
        assert_eq!(
            row(Input { hdr: true, host_packed: None, ..auto() }, HEVC_10, VIDEO_FORMAT_H265_MAIN10, hdr10),
            "4:2:0 10-bit (4:4:4 not used: HDR goes before native 4:4:4; the PC's packed modes aren't known, and HDR needs a 10-bit one), HDR10"
        );
        // A device that decodes only H.264's, and a PC that streams HEVC: neither side has none.
        let h264_only = Input { decodable: VIDEO_FORMAT_H264_HIGH8_444, host_packed: Some(AV1_8), ..auto() };
        assert_eq!(
            row(h264_only, HEVC_8, VIDEO_FORMAT_H265, None),
            "4:2:0 8-bit (4:4:4 not used: the PC and this device share no native 4:4:4 for this codec; \
             the PC and this device share no packed mode), SDR"
        );
        let unsaid = Input { decodable: 0, ..auto() };
        assert_eq!(
            row(unsaid, 0, VIDEO_FORMAT_H265, None),
            "4:2:0 8-bit (4:4:4 not used: this device decodes no native 4:4:4; no packed mode passed this device's check), SDR"
        );
        // PyroWave chosen: a PC without it streams HEVC, and PyroWave's own 4:4:4 needs no reason.
        let pyrowave = Input { pyrowave: true, ..auto() };
        assert_eq!(
            row(pyrowave.clone(), HEVC_8, VIDEO_FORMAT_H265, None),
            "4:2:0 8-bit (4:4:4 not used: PyroWave is chosen, so no other 4:4:4 is asked for), SDR"
        );
        assert_eq!(row(pyrowave, HEVC_8, VIDEO_FORMAT_PYROWAVE_444, None), "4:4:4 8-bit, SDR");
    }

    #[test]
    fn only_a_reason_the_player_did_not_choose_is_said() {
        for why in [Why::Off, Why::PyroWave, Why::Hdr] {
            assert!(!why.worth_saying(), "{why:?}");
        }
        for why in [Why::Decoder(String::new()), Why::Host, Why::Device, Why::NoCommonMode] {
            assert!(why.worth_saying(), "{why:?}");
        }
    }

    /// The wire contract with the app: each request as `SharpColor.java` sends it, and the answer.
    /// The app's test reads the same file, so a change on either side of the JNI call fails one.
    #[test]
    fn answers_each_request_of_the_shared_contract_exactly() {
        let cases: Vec<serde_json::Value> = serde_json::from_str(include_str!("sharp_color_contract.json")).unwrap();
        assert!(cases.len() >= 6);
        for case in cases {
            let request = case["request"].to_string();
            let answer: serde_json::Value = serde_json::from_str(&json::call(&request)).unwrap();
            assert_eq!(answer, case["response"], "{}", case["name"]);
        }
    }

    #[test]
    fn json_names_a_bad_request() {
        let answer: serde_json::Value = serde_json::from_str(&json::call(r#"{"op":"nope"}"#)).unwrap();
        assert_eq!(answer["error"], "invalid");
    }
}
