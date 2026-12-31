//! "Sharper colored text" at a stream's start: decided before the launch
//! (`nightjar_core::sharp_color::decide`) from what this device decodes, the PC's codec support
//! and packed modes and this device's packed decoders (`nightjar_core::full_chroma`). The codec's
//! own 4:4:4 comes first, packed full chroma second; a stream that can have neither starts
//! without it and says so once per PC, and a stream the PC refused packed after the launch starts
//! once more without it. Android's `SharpColor`, `PackedFallback` and `HostPackedModes`.

use crate::config::{HostRecord, Settings};
use crate::strings::{en, tr};
use nightjar_core::sharp_color::{self, Input, Pick, Why};

/// The start's notice when the PC rules 4:4:4 full color out, or refused it after the launch.
pub const HOST_NOTICE: &str = en("4:4:4 full color is not available from this PC. Starting without it.");
/// The start's notice when this device's decoders rule it out.
pub const DEVICE_NOTICE: &str = en("4:4:4 full color is not available on this device. Starting without it.");

/// The decoder's reason, for the log, when Linux has no GPU renderer to draw either way with.
pub(crate) const NO_GPU_RENDERER: &str = en("no GPU renderer");

/// Why native 4:4:4 was skipped when packed full chroma was picked, formatted for the stream log.
fn native_refusal_summary(why: &Why) -> String {
    match why {
        Why::Decoder(reason) if !reason.is_empty() => format!("decoder ({reason})"),
        Why::Decoder(_) => "decoder".to_owned(),
        Why::Host => "PC does not advertise native 4:4:4 for this codec".to_owned(),
        Why::Hdr => "HDR is on".to_owned(),
        other => format!("{other:?}"),
    }
}

/// The notice for `why`, untranslated; None for the player's own choices (Off, PyroWave, HDR),
/// which go without a word.
pub fn notice(why: &Why) -> Option<&'static str> {
    match why {
        Why::Decoder(_) | Why::Device => Some(DEVICE_NOTICE),
        Why::Host | Why::NoCommonMode => Some(HOST_NOTICE),
        Why::Off | Why::PyroWave | Why::Hdr => None,
    }
}

/// "Sharper colored text" is On.
pub fn automatic(settings: &Settings) -> bool {
    settings.prefer_yuv444
}

/// The settings the decoder checks run with before [`decide`]: On tries the codec's own
/// 4:4:4 first, so they check it (`stream::probes_color`) and the plain formats
/// (`stream::base_probe_formats`) as a stream without packing has them.
pub fn native_probe_settings(settings: &Settings) -> Settings {
    settings.clone()
}

/// What the launch knows before it decides, besides `settings` and the PC's record.
#[derive(Debug)]
pub struct Known<'a> {
    /// The PC's packed modes in its serverinfo.
    pub serverinfo_modes: Option<u8>,
    /// The PC's codec support (`ServerInfo::trusted_codec_mode_support`).
    pub host_scm: u32,
    /// The 4:4:4 and 10-bit formats this device decodes and draws, and why not the others
    /// (`stream::color_probe::probe` with [`native_probe_settings`]).
    pub color_decodable: &'a (u32, String),
    /// The plain formats the stream's decoder decodes (`stream::color_probe::probe_base`).
    pub hardware_decodable: u32,
    /// Linux without the GPU renderer ([`gpu_check`]): neither way can be drawn.
    pub renderer_missing: bool,
}

/// What a launch asks for.
#[derive(Debug, PartialEq, Eq)]
pub struct Decision {
    /// How the stream gets sharper colored text.
    pub pick: Pick,
    /// The packed modes this device offers in the handshake; 0 without full chroma.
    pub modes: u8,
    /// Why the stream starts without 4:4:4, for a problem report ([`sharp_color::without_444`]).
    pub without_444: Option<String>,
    /// What the start says about it.
    pub note: Option<String>,
}

/// The decision's input, from the settings, the PC's record and what the launch found.
fn input<'a>(settings: &Settings, record: &HostRecord, known: &'a Known<'a>) -> Input {
    let memory = &record.full_chroma;
    let (host_packed, refused_before) = (memory.known(known.serverinfo_modes), memory.refused_before(known.serverinfo_modes));
    let (decodable, decoder_reason) = if known.renderer_missing {
        (0, NO_GPU_RENDERER.to_owned())
    } else {
        known.color_decodable.clone()
    };
    Input {
        auto: automatic(settings),
        hdr: settings.hdr,
        sdr10: settings.sdr_10bit,
        pyrowave: settings.codec.is_pyrowave(),
        packed_engine: true,
        base: crate::stream::plain_formats(settings.codec, settings.hdr, known.host_scm, known.hardware_decodable),
        decodable,
        decoder_reason,
        host_scm: known.host_scm,
        host_packed,
        packed_refused_before: refused_before,
    }
}

/// Whether [`decide`] would run its `device_modes` check for this launch. It costs a decode, so a
/// start asks first and runs it on a worker before deciding; `refused_now` decides without it.
pub fn needs_device_modes(settings: &Settings, record: &HostRecord, known: &Known, refused_now: bool) -> bool {
    !refused_now && !known.renderer_missing && sharp_color::needs_device_modes(&input(settings, record, known))
}

/// Decides sharper colored text for a launch of `settings` on the PC of `record`, and leaves the
/// native pick in `settings.prefer_yuv444` (with packed full chroma carried by [`Decision::modes`]).
/// `device_modes` checks the packed modes this device's decoders pass (and what to say when none
/// did); it costs a decode, so it runs only when the packed step needs it ([`needs_device_modes`]
/// says so before the start runs it elsewhere). `refused_now`: the PC refused packed after this
/// start's launch, and the start runs once more without it (the native step had already ruled
/// itself out). A start without the 4:4:4 the player chose always says so.
pub fn decide(settings: &mut Settings, record: &HostRecord, known: &Known, refused_now: bool,
    device_modes: impl FnOnce() -> (u8, Option<String>)) -> Decision {
    if refused_now && automatic(settings) {
        eprintln!("nightjar: full chroma: the PC refused it after the launch; starting again without it");
        // Whatever packed modes the PC says it has: it refused them for this very stream.
        let refused = Input { host_packed: None, packed_refused_before: true, ..input(settings, record, known) };
        let without_444 = sharp_color::without_444(&refused, None);
        settings.prefer_yuv444 = false;
        return Decision { pick: Pick::Without(Why::Host), modes: 0, without_444, note: Some(tr(HOST_NOTICE).to_owned()) };
    }
    let input = input(settings, record, known);
    let mut device_note = None;
    let (pick, without_444) = sharp_color::decide_and_say(&input, || {
        let (modes, note) = device_modes();
        device_note = note;
        modes
    });
    let (native, modes, note) = match &pick {
        Pick::Native { formats } => {
            eprintln!(
                "nightjar: sharper colored text: the codec's own 4:4:4, offering {formats:#x} (host_scm={:#x}, decodable={:#x})",
                input.host_scm, input.decodable
            );
            (true, 0, None)
        }
        Pick::Packed { modes, native_refusal } => {
            eprintln!(
                "nightjar: sharper colored text: packed full chroma, modes {modes:#x} (native 4:4:4 skipped: {}; host_scm={:#x}, decodable={:#x})",
                native_refusal_summary(native_refusal),
                input.host_scm,
                input.decodable,
            );
            (false, *modes, None)
        }
        Pick::Without(Why::Off) => (false, 0, None),
        Pick::Without(why) => {
            let from = if known.serverinfo_modes.is_some() { "serverinfo" } else if input.packed_refused_before { "a refusal before" } else { "last stream" };
            eprintln!("nightjar: sharper colored text: starting without it ({why:?}): PC packed modes {} ({from}), 4:4:4 decodable {:#x}",
                input.host_packed.map_or_else(|| "unknown".to_owned(), |modes| format!("{modes:#x}")), input.decodable);
            // The packed check's own reason, such as a packed picture larger than the decoder opens, says more.
            let note = notice(why).map(|text| device_note.unwrap_or_else(|| tr(text).to_owned()));
            (false, 0, note)
        }
    };
    settings.prefer_yuv444 = native;
    Decision { pick, modes, without_444, note }
}

/// Linux's check of what needs the GPU renderer, before a stream's other checks: `missing` says
/// what to tell when a need finds none. Sharper colored text does not refuse the stream: both its
/// ways are left out, Ok(true), and [`decide`] starts without it as on a decoder without it. Any
/// other need that refuses without the renderer (`handheld::refused_without_gpu`) does, with
/// `missing`'s words.
#[cfg_attr(windows, allow(dead_code))]
pub fn gpu_check(settings: &Settings, missing: impl Fn(&'static str) -> Option<String>) -> Result<bool, String> {
    let left_out = automatic(settings) && missing("4:4:4").is_some();
    let rest = Settings {
        prefer_yuv444: settings.prefer_yuv444 && !left_out,
        ..settings.clone()
    };
    match rest.gpu_need().filter(|&need| crate::handheld::refused_without_gpu(need)).and_then(missing) {
        Some(advice) => Err(advice),
        None => Ok(left_out),
    }
}

/// A packed stream started: its modes are remembered and an earlier refusal ends. True when
/// `record` changed.
pub fn started(record: &mut HostRecord, packed: bool, describe_modes: u8) -> bool {
    packed && record.full_chroma.started(describe_modes)
}

/// The PC refused full chroma after a launch. True when `record` changed.
pub fn refused(record: &mut HostRecord) -> bool {
    record.full_chroma.refused()
}

/// A launch on the PC of `record`, from this client at `client_version` to a PC that says
/// `host_version`: a refusal given under other versions ends, so the PC is asked again after
/// either side was updated (Android's `HostPackedModes.refused`). True when `record` changed.
pub fn renew(record: &mut HostRecord, client_version: &str, host_version: Option<&str>) -> bool {
    record.full_chroma.renew(&nightjar_core::full_chroma::stamp(client_version, host_version))
}

/// The user switched full chroma: a PC that refused it is asked again. True when `record` changed.
pub fn ask_again(record: &mut HostRecord) -> bool {
    record.full_chroma.ask_again()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream::color_probe::BASE_FORMATS;
    use nightjar_core::color::{SDR10_FORMATS, YUV444_10_FORMATS, YUV444_FORMATS};
    use nightjar_core::sdp::{SCM_H264, SCM_HEVC, SCM_HEVC_REXT8_444, VIDEO_FORMAT_H265_REXT8_444};

    const HEVC8: u8 = 1;
    const HEVC10: u8 = 2;
    const AV1_8: u8 = 4;
    /// A PC that encodes HEVC but none of its 4:4:4 formats.
    const PLAIN_SCM: u32 = SCM_H264 | SCM_HEVC;
    /// A PC that encodes HEVC RExt 4:4:4 too.
    const SCM_444: u32 = PLAIN_SCM | SCM_HEVC_REXT8_444;
    /// This device decodes and draws every 4:4:4 and 10-bit format, or none of them.
    static DECODES_444: (u32, String) = (YUV444_FORMATS | SDR10_FORMATS | YUV444_10_FORMATS, String::new());
    static DECODES_NONE: (u32, String) = (0, String::new());

    /// "Sharper colored text" On.
    fn on() -> Settings {
        Settings { prefer_yuv444: true, ..Settings::default() }
    }

    fn known(host_scm: u32, serverinfo_modes: Option<u8>, color_decodable: &'static (u32, String)) -> Known<'static> {
        Known { serverinfo_modes, host_scm, color_decodable, hardware_decodable: BASE_FORMATS, renderer_missing: false }
    }

    /// A PC that encodes no 4:4:4 to a device that decodes it: the packed step decides alone.
    fn packed_pc(serverinfo_modes: Option<u8>) -> Known<'static> {
        known(PLAIN_SCM, serverinfo_modes, &DECODES_444)
    }

    #[test]
    fn the_codecs_own_444_is_picked_before_packed() {
        let (mut settings, mut record) = (on(), HostRecord::default());
        record.claim_notice(NOTICE_PACKED_UNAVAILABLE);
        let both = known(SCM_444, Some(HEVC8), &DECODES_444);
        let decision = decide(&mut settings, &record, &both, false, || panic!("no packed check is spent"));
        let &Pick::Native { formats } = &decision.pick else { panic!("{decision:?}") };
        assert_ne!(formats & VIDEO_FORMAT_H265_REXT8_444, 0, "{formats:#x}");
        assert_eq!((decision.modes, decision.note.as_deref()), (0, None));
        assert!(settings.prefer_yuv444 && decision.modes == 0, "the launch offers 4:4:4 and asks for no packing");
        // The next start there changes nothing.
        let mut settings = on();
        assert!(!decide(&mut settings, &record, &both, false, || panic!("no packed check is spent")).record_changed);
    }

    #[test]
    fn packed_runs_where_the_codecs_own_444_does_not() {
        // This device decodes no 4:4:4 format, or the PC encodes none: packed, with the device's
        // modes and the reason native 4:4:4 was skipped.
        for (native_refused, expected_refusal) in [
            (known(SCM_444, Some(HEVC8 | HEVC10), &DECODES_NONE), Why::Decoder(String::new())),
            (packed_pc(Some(HEVC8 | HEVC10)), Why::Host),
        ] {
            let (mut settings, mut record) = (on(), HostRecord::default());
            let decision = decide(&mut settings, &record, &native_refused, false, || (HEVC8, None));
            assert_eq!(
                decision,
                Decision {
                    pick: Pick::Packed { modes: HEVC8, native_refusal: expected_refusal },
                    modes: HEVC8,
                    without_444: None,
                    note: None,
                }
            );
            assert!(decision.modes != 0 && !settings.prefer_yuv444, "the launch asks for packing and offers no 4:4:4");
        }
    }

    /// Issue #169: against an NVIDIA RTX-style host that advertises native H.264/HEVC 4:4:4
    /// (8-bit and 10-bit), AV1 4:2:0, and all four packed modes, a client whose decoder handles
    /// native HEVC 4:4:4 picks native HEVC 4:4:4 over packed across Auto, HEVC, and AV1 codec
    /// choices; when the decoder lacks native 4:4:4, packed fallback runs and names the decoder
    /// failure reason.
    #[test]
    fn nvidia_host_with_native_hevc_444_and_packed_picks_native_when_decoder_supports_it() {
        use crate::config::CodecPreference;
        use nightjar_core::sdp::{
            SCM_AV1_MAIN10, SCM_AV1_MAIN8, SCM_H264_HIGH8_444, SCM_HEVC_MAIN10, SCM_HEVC_REXT10_444,
            VIDEO_FORMAT_AV1_MAIN8, VIDEO_FORMAT_H265_REXT10_444,
        };
        let nvidia_scm = SCM_H264 | SCM_HEVC | SCM_HEVC_MAIN10 | SCM_AV1_MAIN8 | SCM_AV1_MAIN10
            | SCM_H264_HIGH8_444 | SCM_HEVC_REXT8_444 | SCM_HEVC_REXT10_444;
        let all_packed = Some(HEVC8 | HEVC10 | AV1_8 | 8);
        let decodes_hevc_444 = (VIDEO_FORMAT_H265_REXT8_444 | VIDEO_FORMAT_H265_REXT10_444, String::new());
        let known_native = Known {
            serverinfo_modes: all_packed,
            host_scm: nvidia_scm,
            color_decodable: &decodes_hevc_444,
            hardware_decodable: BASE_FORMATS,
            renderer_missing: false,
        };
        for codec in [CodecPreference::Auto, CodecPreference::Hevc, CodecPreference::Av1] {
            let (mut settings, mut record) = (Settings { codec, ..on() }, HostRecord::default());
            let decision = decide(&mut settings, &record, &known_native, false, || panic!("packed check must not run"));
            let &Pick::Native { formats } = &decision.pick else { panic!("{codec:?}: {decision:?}") };
            assert_ne!(formats & VIDEO_FORMAT_H265_REXT8_444, 0, "{codec:?}: {formats:#x}");
            assert_eq!(formats & VIDEO_FORMAT_AV1_MAIN8, 0, "{codec:?}: AV1 4:2:0 must yield to HEVC 4:4:4");
            assert!(settings.prefer_yuv444);
            assert_eq!(decision.modes, 0);
        }
        // With 10-bit SDR on as well, native HEVC 4:4:4 10-bit wins over packed.
        let (mut settings, mut record) = (Settings { sdr_10bit: true, ..on() }, HostRecord::default());
        let decision = decide(&mut settings, &record, &known_native, false, || panic!("packed check must not run"));
        let &Pick::Native { formats } = &decision.pick else { panic!("{decision:?}") };
        assert_ne!(formats & VIDEO_FORMAT_H265_REXT10_444, 0, "{formats:#x}");

        // Without a native 4:4:4 decoder, packed fallback still works and explains why native was skipped.
        let failed_probe = (0, "HEVC 4:4:4: VideoToolbox: unsupported".to_owned());
        let known_fallback = Known { color_decodable: &failed_probe, ..known_native };
        let (mut settings, mut record) = (on(), HostRecord::default());
        let decision = decide(&mut settings, &record, &known_fallback, false, || (HEVC8 | HEVC10, None));
        assert_eq!(
            decision.pick,
            Pick::Packed {
                modes: HEVC8 | HEVC10,
                native_refusal: Why::Decoder("HEVC 4:4:4: VideoToolbox: unsupported".to_owned()),
            }
        );
        assert!(decision.modes != 0 && !settings.prefer_yuv444);
    }

    /// A launch starts the packed decode on a worker only where `decide` would run it; deciding
    /// without it would show the device as the side that ruled sharper colored text out.
    #[test]
    fn the_packed_decode_is_started_exactly_where_the_decision_needs_it() {
        fn agreeing(settings: &Settings, known: &Known) -> bool {
            let record = HostRecord::default();
            let needed = needs_device_modes(settings, &record, known, false);
            let mut asked = false;
            let mut settings = settings.clone();
            let mut record = record.clone();
            decide(&mut settings, &record, known, false, || { asked = true; (HEVC8, None) });
            assert_eq!(needed, asked, "{settings:?}");
            needed
        }
        assert!(!agreeing(&on(), &known(SCM_444, Some(HEVC8), &DECODES_444)), "the codec's own 4:4:4");
        assert!(agreeing(&on(), &packed_pc(Some(HEVC8))), "packed is the way left");
        assert!(!agreeing(&on(), &packed_pc(Some(0))), "the PC rules packed out");
        assert!(agreeing(&Settings { hdr: true, ..on() }, &known(SCM_444, Some(HEVC10), &DECODES_444)), "HDR packs in 10 bits");
        assert!(!agreeing(&Settings::default(), &packed_pc(Some(HEVC8))), "the setting is off");
        // The restart after a refusal decides without it, and Linux without the GPU renderer has
        // nothing to probe (its check would only say so).
        let record = HostRecord::default();
        assert!(!needs_device_modes(&on(), &record, &packed_pc(Some(HEVC8)), true));
        let missing = Known { renderer_missing: true, ..packed_pc(Some(HEVC8)) };
        assert!(!needs_device_modes(&on(), &record, &missing, false));
    }

    #[test]
    fn hdr_stays_and_packs_only_with_a_ten_bit_mode_both_have() {
        let hdr = || Settings { hdr: true, ..on() };
        let mut record = HostRecord::default();
        // No 10-bit packed mode in common: HDR wins without a word, and native 4:4:4 is not tried.
        let mut settings = hdr();
        let decision = decide(&mut settings, &record, &known(SCM_444, Some(HEVC8 | HEVC10), &DECODES_444), false, || (HEVC8, None));
        assert_eq!(decision, Decision {
            pick: Pick::Without(Why::Hdr),
            modes: 0,
            without_444: Some("HDR goes before native 4:4:4; the PC and this device share no 10-bit packed mode".to_owned()),
            note: None,
        });
        assert!(settings.hdr && !settings.prefer_yuv444 && decision.modes == 0);
        // A PC whose modes are not known before the launch is not asked with HDR on.
        let mut settings = hdr();
        let decision = decide(&mut settings, &record, &known(SCM_444, None, &DECODES_444), false, || (HEVC8 | HEVC10, None));
        assert_eq!(decision.pick, Pick::Without(Why::Hdr));
        assert!(settings.hdr && decision.modes == 0);
        // A 10-bit mode both have: packed, in HDR.
        let mut settings = hdr();
        let decision = decide(&mut settings, &record, &known(SCM_444, Some(HEVC8 | HEVC10), &DECODES_444), false, || (HEVC8 | HEVC10, None));
        assert_eq!((decision.pick, decision.modes), (Pick::Packed { modes: HEVC10, native_refusal: Why::Hdr }, HEVC10));
        assert!(settings.hdr && decision.modes != 0 && !settings.prefer_yuv444);
    }

    #[test]
    fn the_notice_names_the_side_that_rules_it_out() {
        fn start(mut settings: Settings, known: &Known, device: u8) -> (Pick, Option<String>) {
            let mut record = HostRecord::default();
            let decision = decide(&mut settings, &record, known, false, || (device, None));
            assert!(!settings.prefer_yuv444 && decision.modes == 0, "{decision:?}");
            (decision.pick, decision.note)
        }
        assert_eq!(HOST_NOTICE, "4:4:4 full color is not available from this PC. Starting without it.");
        assert_eq!(DEVICE_NOTICE, "4:4:4 full color is not available on this device. Starting without it.");
        assert_eq!(notice(&Why::Decoder("no decoder".into())), Some(DEVICE_NOTICE));
        assert_eq!(notice(&Why::Device), Some(DEVICE_NOTICE));
        assert_eq!(notice(&Why::Host), Some(HOST_NOTICE));
        assert_eq!(notice(&Why::NoCommonMode), Some(HOST_NOTICE));
        for chosen in [Why::Off, Why::PyroWave, Why::Hdr] {
            assert_eq!(notice(&chosen), None, "{chosen:?}");
        }
        let (device, host) = (Some(DEVICE_NOTICE.to_owned()), Some(HOST_NOTICE.to_owned()));
        // This device decodes no 4:4:4 and the PC packs nothing: packing was the way left, so the PC is why.
        assert_eq!(start(on(), &known(SCM_444, Some(0), &DECODES_NONE), HEVC8), (Pick::Without(Why::Host), host.clone()));
        // The PC packs and this device takes neither way: the decoder is why.
        assert_eq!(start(on(), &known(SCM_444, Some(HEVC8), &DECODES_NONE), 0), (Pick::Without(Why::Decoder(String::new())), device.clone()));
        // The PC encodes no 4:4:4 and packs nothing: the PC is why.
        assert_eq!(start(on(), &packed_pc(Some(0)), HEVC8), (Pick::Without(Why::Host), host.clone()));
        // With HDR there is no native step: no packed decoder here, or no packed mode in common.
        let hdr = Settings { hdr: true, ..on() };
        assert_eq!(start(hdr.clone(), &known(SCM_444, Some(HEVC10), &DECODES_444), 0), (Pick::Without(Why::Device), device));
        assert_eq!(start(hdr, &known(SCM_444, Some(AV1_8), &DECODES_444), HEVC8), (Pick::Without(Why::NoCommonMode), host));
        // The player's own choices go without a word.
        assert_eq!(start(Settings::default(), &known(SCM_444, Some(HEVC8), &DECODES_444), HEVC8), (Pick::Without(Why::Off), None));
        let pyrowave = Settings { codec: crate::config::CodecPreference::PyroWave, ..on() };
        assert_eq!(start(pyrowave, &known(SCM_444, Some(HEVC8), &DECODES_444), HEVC8), (Pick::Without(Why::PyroWave), None));
    }

    #[test]
    fn a_pc_without_either_way_starts_without_it_and_says_so_every_time() {
        let neither = || Decision {
            pick: Pick::Without(Why::Host),
            modes: 0,
            without_444: Some("the PC offers no native 4:4:4; the PC offers no packed mode".to_owned()),
            note: Some(HOST_NOTICE.to_owned()),
        };
        let mut record = HostRecord::default();
        for _ in 0..2 {
            let mut settings = on();
            let decision = decide(&mut settings, &record, &packed_pc(Some(0)), false, || panic!("no decode is spent"));
            assert_eq!(decision, neither());
            assert!(decision.modes == 0 && !settings.prefer_yuv444, "the launch asks for neither");
            assert!(!started(&mut record, false, 0));
        }
    }

    #[test]
    fn a_decoder_without_either_way_starts_without_it() {
        let (mut settings, mut record) = (on(), HostRecord::default());
        let decision = decide(&mut settings, &record, &known(SCM_444, Some(HEVC8), &DECODES_NONE), false, || (0, None));
        assert_eq!(decision.note.as_deref(), Some(DEVICE_NOTICE));
        assert!(decision.modes == 0 && !settings.prefer_yuv444);
        // The packed check's own reason, such as a packed picture larger than the decoder opens, is said instead.
        let (mut settings, mut record) = (on(), HostRecord::default());
        let decision = decide(&mut settings, &record, &packed_pc(None), false, || (0, Some("too large".into())));
        assert_eq!(decision.note.as_deref(), Some("too large"));
    }

    #[test]
    fn sharper_colored_text_without_the_gpu_renderer_starts_without_it_and_says_so() {
        let no_gpu = |need: &'static str| Some(format!("{need} needs the GPU renderer"));
        assert_eq!(gpu_check(&on(), no_gpu), Ok(true), "left out, not refused");
        assert_eq!(gpu_check(&Settings { prefer_yuv444: true, ..Settings::default() }, no_gpu), Ok(true));
        // Another need still refuses, in its own words.
        assert_eq!(gpu_check(&Settings { sdr_10bit: true, ..on() }, no_gpu), Err("10-bit SDR needs the GPU renderer".into()));
        // HDR says it in its own check.
        assert_eq!(gpu_check(&Settings { hdr: true, ..on() }, no_gpu), Ok(true));
        // With the renderer, or without sharper colored text, nothing is left out.
        assert_eq!(gpu_check(&on(), |_| None), Ok(false));
        assert_eq!(gpu_check(&Settings::default(), no_gpu), Ok(false));
        // The launch then decides as for a decoder without either way: without it, and says so.
        let mut record = HostRecord::default();
        let missing = Known { renderer_missing: true, ..known(SCM_444, Some(HEVC8), &DECODES_444) };
        let mut settings = on();
        let decision = decide(&mut settings, &record, &missing, false, || (0, None));
        assert_eq!(decision.pick, Pick::Without(Why::Decoder(NO_GPU_RENDERER.to_owned())));
        assert_eq!(decision.without_444.as_deref(), Some("no GPU renderer; no packed mode passed this device's check"));
        assert_eq!(decision.note.as_deref(), Some(DEVICE_NOTICE));
        assert!(!settings.prefer_yuv444 && decision.modes == 0);
    }

    #[test]
    fn a_refusal_after_the_launch_starts_again_without_it_and_says_so() {
        let (mut settings, mut record) = (on(), HostRecord::default());
        assert!(refused(&mut record));
        let decision = decide(&mut settings, &record, &known(SCM_444, Some(HEVC8), &DECODES_NONE), true, || panic!("not asked"));
        assert_eq!(decision, Decision {
            pick: Pick::Without(Why::Host),
            modes: 0,
            // The PC names a packed mode in its serverinfo and refused it all the same.
            without_444: Some("this device decodes no native 4:4:4; the PC refused packed 4:4:4 before".to_owned()),
            note: Some(HOST_NOTICE.to_owned()),
        });
        assert!(decision.modes == 0 && !settings.prefer_yuv444);
        let mut settings = on();
        let decision = decide(&mut settings, &record, &known(SCM_444, Some(HEVC8), &DECODES_444), true, || panic!("not asked"));
        assert_eq!(decision.pick, Pick::Without(Why::Host));
        assert!(decision.modes == 0 && !settings.prefer_yuv444, "native 4:4:4 is not tried again");
        // A start that did not ask is not turned into anything.
        let mut off = Settings::default();
        assert_eq!(decide(&mut off, &record, &known(SCM_444, None, &DECODES_444), true, || panic!("not asked")).note, None);
    }

    #[test]
    fn a_remembered_refusal_holds_until_a_stream_starts_with_it_or_the_setting_is_switched() {
        let mut record = HostRecord::default();
        refused(&mut record);
        // A PC that does not say its modes is not asked again at every launch.
        let mut settings = on();
        let decision = decide(&mut settings, &record, &packed_pc(None), false, || panic!("no decode is spent"));
        assert_eq!(decision.note.as_deref(), Some(HOST_NOTICE));
        assert_eq!(decision.modes, 0);
        assert_eq!(decision.without_444.as_deref(), Some("the PC offers no native 4:4:4; the PC refused packed 4:4:4 before"));
        // Its serverinfo naming modes outranks it.
        let mut settings = on();
        assert_eq!(decide(&mut settings, &record, &packed_pc(Some(HEVC8)), false, || (HEVC8, None)).modes, HEVC8);
        // Switching the setting asks again.
        assert!(ask_again(&mut record));
        assert!(!ask_again(&mut record));
        let mut settings = on();
        assert_eq!(decide(&mut settings, &record, &packed_pc(None), false, || (HEVC8, None)).modes, HEVC8);
        // So does a stream that starts with it; one without it changes nothing.
        refused(&mut record);
        assert!(!started(&mut record, false, HEVC8));
        assert!(started(&mut record, true, HEVC8));
        assert!(!record.full_chroma.refused && record.full_chroma.modes == Some(HEVC8));
        // The kept modes rule out a device without them before the next launch.
        let mut settings = on();
        assert_eq!(decide(&mut settings, &record, &packed_pc(None), false, || (4, None)).modes, 0);
        // The record survives a save.
        let saved: HostRecord = serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
        assert_eq!(saved.full_chroma, record.full_chroma);
    }

    #[test]
    fn a_refusal_is_asked_again_after_an_update_on_either_side() {
        let mut record = HostRecord::default();
        assert!(renew(&mut record, "0.9.0", Some("3.11.2")));
        refused(&mut record);
        // The same versions: the PC is not asked again.
        assert!(!renew(&mut record, "0.9.0", Some("3.11.2")));
        let mut settings = on();
        assert_eq!(decide(&mut settings, &record, &packed_pc(None), false, || panic!("no decode is spent")).modes, 0);
        // The PC was updated: asked again.
        assert!(renew(&mut record, "0.9.0", Some("3.12.0")));
        let mut settings = on();
        assert_eq!(decide(&mut settings, &record, &packed_pc(None), false, || (HEVC8, None)).modes, HEVC8);
        // This client was updated: asked again, also on a PC that does not say its version.
        renew(&mut record, "0.9.0", None);
        refused(&mut record);
        assert!(renew(&mut record, "0.9.1", None));
        let mut settings = on();
        assert_eq!(decide(&mut settings, &record, &packed_pc(None), false, || (HEVC8, None)).modes, HEVC8);
        // The versions survive a save.
        let saved: HostRecord = serde_json::from_str(&serde_json::to_string(&record).unwrap()).unwrap();
        assert_eq!(saved.full_chroma.under, "0.9.1/");
    }
}
