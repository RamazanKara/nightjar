//! What a launch asks the PC for: the stream mode, bitrate, codecs, color and HDR formats,
//! and what to tell the player when the PC streams something else.

use super::*;

/// The codec a format streams, for the log and the overlay. PyroWave names its chroma too: its
/// 4:4:4 is a codec choice of its own and decodes about one and a half times as long.
pub fn codec_name(format: u32) -> &'static str {
    if format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
        match (
            format & VIDEO_FORMAT_MASK_10BIT != 0,
            format & VIDEO_FORMAT_MASK_YUV444 != 0,
        ) {
            (false, false) => "PyroWave",
            (false, true) => "PyroWave 4:4:4",
            (true, false) => "PyroWave 10-bit",
            (true, true) => "PyroWave 10-bit 4:4:4",
        }
    } else if format & VIDEO_FORMAT_MASK_AV1 != 0 {
        if format & VIDEO_FORMAT_MASK_10BIT != 0 {
            "AV1 10-bit"
        } else {
            "AV1"
        }
    } else if format & VIDEO_FORMAT_MASK_H265 != 0 {
        if format & VIDEO_FORMAT_MASK_10BIT != 0 {
            "HEVC Main10"
        } else {
            "HEVC"
        }
    } else {
        "H.264"
    }
}

/// The stream's resolution, rate and bitrate from the settings and display. Delegates to
/// `nightjar_desktop_config::stream_types::stream_mode` so UI previews and stream launches
/// always apply the same native scaling, even-dimension rounding, FPS and bitrate rules.
pub fn stream_mode(settings: &Settings, display: Display) -> (u32, u32, u32, u32) {
    nightjar_desktop_config::stream_types::stream_mode(settings, display)
}

/// The screen's rate the PC is told, x 100, or 0 where the stream may not run at the one the
/// desktop reported: exclusive Fullscreen and a stream straight to the display (`kms_planes`)
/// pick a mode of their own.
pub(super) fn screen_rate_x100(settings: &Settings, display: Display, kms_planes: bool) -> u32 {
    if kms_planes || settings.window_mode == config::WindowMode::Fullscreen {
        0
    } else {
        display.told_refresh_x100()
    }
}

/// The bitrate a stream starts at: the chosen one, or the default for its size and frame rate. A
/// PyroWave stream (intra-only, it breaks up at the conventional default) starts at PyroWave's own
/// default instead, within `link_mbps` (the wired link toward the PC or the slower path behind it,
/// 0 when unknown as in the settings), or at the chosen one raised to PyroWave's floor (`nightjar_policy::pyrowave`).
pub(super) fn start_bitrate(
    settings: &Settings,
    w: u32,
    h: u32,
    fps: u32,
    pyrowave: bool,
    link_mbps: u32,
) -> u32 {
    if pyrowave {
        nightjar_policy::pyrowave::start_kbps(
            settings.bitrate_kbps,
            settings.bitrate_kbps == 0,
            w,
            h,
            fps,
            link_mbps,
        )
    } else if settings.bitrate_kbps == 0 {
        config::default_bitrate_kbps(w, h, fps)
    } else {
        settings
            .bitrate_kbps
            .min(nightjar_policy::bitrate::MAX_BITRATE_KBPS)
    }
}

/// Whether a launch that offers `offered` streams PyroWave: the handshake picks it first when the
/// PC (`scm`, the trusted codec support) encodes a PyroWave format offered
/// (`Describe::select_video_format`). Whatever the codec choice, so a PyroWave choice the PC
/// lacks starts at the conventional bitrate.
pub(super) fn offers_pyrowave(offered: u32, scm: u32) -> bool {
    [
        (SCM_PYROWAVE, VIDEO_FORMAT_PYROWAVE),
        (SCM_PYROWAVE_444, VIDEO_FORMAT_PYROWAVE_444),
        (SCM_PYROWAVE_MAIN10, VIDEO_FORMAT_PYROWAVE_MAIN10),
        (SCM_PYROWAVE_MAIN10_444, VIDEO_FORMAT_PYROWAVE_MAIN10_444),
    ]
    .iter()
    .any(|&(host, client)| scm & host != 0 && offered & client != 0)
}

/// The bitrate setting's warning when PyroWave is chosen and the chosen bitrate is below the level
/// where the project's test scenes kept detail for the stream's `w`x`h` at `fps`, naming it. The
/// bitrate is kept as chosen; the automatic one never goes below that level.
pub fn pyrowave_bitrate_warning(settings: &Settings, w: u32, h: u32, fps: u32) -> Option<String> {
    if !settings.codec.is_pyrowave() || settings.bitrate_kbps == 0 {
        return None;
    }
    pyrowave_minimum_notice(settings.bitrate_kbps, w, h, fps)
}

/// The stream's start notice when the bitrate it actually sends (`kbps`, after the client's and the
/// host's caps) is below the level where the project's test scenes kept detail for `w`x`h` at
/// `fps`, naming it. `None` at or above it, and `None` for a stream that fell back to another
/// codec: the caller decides by the negotiated format.
pub fn pyrowave_minimum_notice(kbps: u32, w: u32, h: u32, fps: u32) -> Option<String> {
    let minimum = nightjar_policy::pyrowave::minimum_kbps(w, h, fps);
    (kbps < minimum).then(|| {
        trf("Below the level where the project's test scenes kept detail for PyroWave: {} Mbps or more at {}x{}, {} fps. Text and textures may lose detail; raise the bitrate or use HEVC or AV1.", &[&minimum.div_ceil(1000), &w, &h, &fps])
    })
}

/// The PyroWave start notices kept for a stream whose negotiated format is `format`: both are
/// dropped when the handshake answered with another codec, since they describe a mode this
/// stream does not run.
pub fn pyrowave_notices_if_stream(
    format: u32,
    link: Option<String>,
    minimum: Option<String>,
) -> (Option<String>, Option<String>) {
    if format & VIDEO_FORMAT_MASK_PYROWAVE == 0 {
        (None, None)
    } else {
        (link, minimum)
    }
}

pub(super) fn capped_bitrate(bitrate: u32, limit: u32) -> u32 {
    if limit == 0 {
        bitrate
    } else {
        bitrate.min(limit)
    }
}

/// The bitrate a launch asks for: [`start_bitrate`], less on a metered network while nobody chose
/// one (`nightjar_policy::metered`), within the limit for mobile data. And whether that network,
/// not the limit, set it.
pub(super) fn launch_bitrate(
    settings: &Settings,
    (w, h, fps): (u32, u32, u32),
    pyrowave: bool,
    link_mbps: u32,
    limit_kbps: u32,
    metered: bool,
) -> (u32, bool) {
    let usual = start_bitrate(settings, w, h, fps, pyrowave, link_mbps);
    let start = if settings.bitrate_kbps == 0 {
        nightjar_policy::metered::automatic_kbps(usual, metered, pyrowave)
    } else {
        usual
    };
    let bitrate = capped_bitrate(start, limit_kbps);
    (bitrate, start < usual && bitrate == start)
}

/// The formats offered for a codec preference, limited to what the host encodes.
pub fn video_formats(preference: CodecPreference, hdr: bool, host_scm: u32) -> u32 {
    let mut formats = match preference {
        CodecPreference::H264 => VIDEO_FORMAT_H264,
        CodecPreference::Hevc => VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265,
        // HEVC too: a device or PC without AV1 streams HEVC (Main10 with HDR), not H.264.
        CodecPreference::Av1 => VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265 | VIDEO_FORMAT_AV1_MAIN8,
        CodecPreference::Auto => VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265,
        CodecPreference::PyroWave => VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265 | VIDEO_FORMAT_PYROWAVE,
        CodecPreference::PyroWave444 => {
            VIDEO_FORMAT_H264
                | VIDEO_FORMAT_H265
                | VIDEO_FORMAT_PYROWAVE
                | VIDEO_FORMAT_PYROWAVE_444
        }
    };
    if hdr {
        if formats & VIDEO_FORMAT_H265 != 0 {
            formats |= VIDEO_FORMAT_H265_MAIN10;
        }
        if formats & VIDEO_FORMAT_AV1_MAIN8 != 0 {
            formats |= VIDEO_FORMAT_AV1_MAIN10;
        }
        if formats & VIDEO_FORMAT_PYROWAVE != 0 {
            formats |= VIDEO_FORMAT_PYROWAVE_MAIN10;
        }
        if formats & VIDEO_FORMAT_PYROWAVE_444 != 0 {
            formats |= VIDEO_FORMAT_PYROWAVE_MAIN10_444;
        }
    }
    // Hosts that report codec support get only what they encode; H.264 always stays.
    if host_scm != 0 {
        if host_scm & SCM_HEVC == 0 {
            formats &= !VIDEO_FORMAT_H265;
        }
        if host_scm & SCM_HEVC_MAIN10 == 0 {
            formats &= !VIDEO_FORMAT_H265_MAIN10;
        }
        if host_scm & SCM_AV1_MAIN8 == 0 {
            formats &= !VIDEO_FORMAT_AV1_MAIN8;
        }
        if host_scm & SCM_AV1_MAIN10 == 0 {
            formats &= !VIDEO_FORMAT_AV1_MAIN10;
        }
        for (scm, format) in [
            (SCM_PYROWAVE, VIDEO_FORMAT_PYROWAVE),
            (SCM_PYROWAVE_444, VIDEO_FORMAT_PYROWAVE_444),
            (SCM_PYROWAVE_MAIN10, VIDEO_FORMAT_PYROWAVE_MAIN10),
            (SCM_PYROWAVE_MAIN10_444, VIDEO_FORMAT_PYROWAVE_MAIN10_444),
        ] {
            if host_scm & scm == 0 {
                formats &= !format;
            }
        }
    }
    formats | VIDEO_FORMAT_H264
}

/// What "Prefer YUV 4:4:4" and "10-bit color (SDR)" ask of `color::offer` with these settings.
pub fn color_wants(settings: &Settings, packed444: bool) -> color::Wants {
    color::Wants {
        yuv444: settings.prefer_yuv444,
        sdr10: settings.sdr_10bit,
        hdr: settings.hdr,
        packed444,
        pyrowave: settings.codec.is_pyrowave(),
    }
}

/// Whether a launch checks the decoder (`color_probe::probe`): when one of the settings asks and
/// nothing that takes the stream first (HDR, PyroWave) refuses it anyway.
pub fn probes_color(settings: &Settings) -> bool {
    let wants = color_wants(settings, false);
    (wants.yuv444 || wants.sdr10) && !wants.hdr && !wants.packed444 && !wants.pyrowave
}

/// The formats of `color::YUV444_FORMATS`, `color::SDR10_FORMATS` and `color::YUV444_10_FORMATS`
/// a launch with these settings can offer, which `color_probe::probe` checks: 4:4:4 only with
/// "Prefer YUV 4:4:4", 10-bit only with "10-bit color (SDR)", 10-bit 4:4:4 only with both, each of
/// the codecs the codec choice offers. None without the probe.
pub fn color_probe_formats(settings: &Settings) -> u32 {
    if !probes_color(settings) {
        return 0;
    }
    let base = video_formats(settings.codec, false, 0);
    let mut families = VIDEO_FORMAT_MASK_H264;
    if base & VIDEO_FORMAT_H265 != 0 {
        families |= VIDEO_FORMAT_MASK_H265;
    }
    if base & VIDEO_FORMAT_AV1_MAIN8 != 0 {
        families |= VIDEO_FORMAT_MASK_AV1;
    }
    let mut wanted = 0;
    if settings.prefer_yuv444 {
        wanted |= color::YUV444_FORMATS;
    }
    if settings.sdr_10bit {
        wanted |= color::SDR10_FORMATS;
    }
    if settings.prefer_yuv444 && settings.sdr_10bit {
        wanted |= color::YUV444_10_FORMATS;
    }
    wanted & families
}

/// The formats of `color_probe::BASE_FORMATS` a launch with these settings can offer, which
/// `color_probe::probe_base` checks: none for H.264, AV1 only when AV1 is chosen, Main10 only with HDR.
pub fn base_probe_formats(settings: &Settings) -> u32 {
    video_formats(settings.codec, settings.hdr, 0) & color_probe::BASE_FORMATS
}

/// The formats a launch offers: the codec choice's, and the 4:4:4 and 10-bit ones the settings
/// add where this device (`decodable`, from the probe) and the PC (`scm`) both handle them.
/// Packed full chroma offers the plain formats whatever the PC reports. Launches go through
/// [`offered_formats_decoding`]; this is the same offer with every format decodable.
#[cfg(test)]
pub(super) fn offered_formats(
    settings: &Settings,
    scm: u32,
    decodable: &(u32, String),
) -> color::Offer {
    offered_formats_decoding(settings, scm, decodable, color_probe::BASE_FORMATS, false)
}

/// `offered_formats` without the plain HEVC and AV1 formats (and their Main10 ones) the stream's
/// decoder cannot decode (`hardware_decodable`, of `color_probe::BASE_FORMATS`, from
/// `color_probe::probe_base`): the PC then picks one the hardware decodes, H.264 at least, where
/// FFmpeg would decode it in software. Packed full chroma checks its formats in its own probe.
pub(super) fn offered_formats_decoding(
    settings: &Settings,
    scm: u32,
    decodable: &(u32, String),
    hardware_decodable: u32,
    packed444: bool,
) -> color::Offer {
    let base = if packed444 {
        video_formats(settings.codec, settings.hdr, 0)
    } else {
        let mut base = plain_formats(settings.codec, settings.hdr, scm, hardware_decodable);
        // So do 4:4:4 and 10-bit SDR that only HEVC carries.
        if color::av1_given_up(base, color_wants(settings, false), decodable.0, scm) != 0 {
            base &= !VIDEO_FORMAT_AV1_MAIN8;
        }
        base
    };
    color::offer(
        base,
        color_wants(settings, packed444),
        decodable.0,
        &decodable.1,
        scm,
    )
}

/// The plain formats a stream without packed full chroma offers before 4:4:4 and 10-bit SDR: the
/// codec choice's that the PC encodes (`scm`), without the HEVC and AV1 ones (and their Main10
/// ones) the stream's decoder cannot decode (`hardware_decodable`, of `color_probe::BASE_FORMATS`).
/// "Sharper colored text" decides its own 4:4:4 from them (`full_chroma::decide`).
pub fn plain_formats(codec: CodecPreference, hdr: bool, scm: u32, hardware_decodable: u32) -> u32 {
    let mut base =
        video_formats(codec, hdr, scm) & !(color_probe::BASE_FORMATS & !hardware_decodable);
    // HDR on AV1 that decodes only 8-bit streams HEVC Main10 where that decodes: the
    // handshake takes AV1 first, and AV1 8-bit would drop HDR.
    if hdr && base & VIDEO_FORMAT_AV1_MAIN10 == 0 && base & VIDEO_FORMAT_H265_MAIN10 != 0 {
        base &= !VIDEO_FORMAT_AV1_MAIN8;
    }
    // So does HDR on a PC whose PyroWave has no 10-bit mode: the handshake takes PyroWave before
    // every other codec, and its 8-bit formats would drop HDR.
    if hdr
        && base & VIDEO_FORMAT_MASK_PYROWAVE & VIDEO_FORMAT_MASK_10BIT == 0
        && base & VIDEO_FORMAT_MASK_10BIT != 0
    {
        base &= !VIDEO_FORMAT_MASK_PYROWAVE;
    }
    base
}

/// When the codec chosen is one this device's hardware decoder can't decode (`hardware_decodable`,
/// from `color_probe::probe_base`) and the stream runs another: the log line, and what to tell
/// the player. The chosen format is the codec's Main10 one with HDR, and AV1's 4:4:4 or 10-bit
/// one this device's decoder (`color_decodable`, from `color_probe::probe`) lacks when the stream
/// is HEVC's (`color::av1_given_up`). None when the PC doesn't encode it (the offer leaves it out
/// either way), and for Automatic, H.264 and PyroWave (its own notice). Packed full chroma offers AV1's HEVC fallback too, as Android does, and the handshake
/// takes the packed mode both ends have (`select_packed_format`): a stream of another codec is
/// told whichever end lacks the chosen one, as a refusal was before.
pub(super) fn codec_fallback(
    settings: &Settings,
    scm: u32,
    hardware_decodable: u32,
    color_decodable: u32,
    negotiated: u32,
    packed444: bool,
) -> Option<(String, String)> {
    let asked = match (settings.codec, settings.hdr) {
        (CodecPreference::Av1, false) => VIDEO_FORMAT_AV1_MAIN8,
        (CodecPreference::Av1, true) => VIDEO_FORMAT_AV1_MAIN10,
        (CodecPreference::Hevc, false) => VIDEO_FORMAT_H265,
        (CodecPreference::Hevc, true) => VIDEO_FORMAT_H265_MAIN10,
        _ => return None,
    };
    if packed444 {
        // A 10-bit packed mode neither end has streams 8-bit with its own notice: only the codec counts.
        let family = if asked & VIDEO_FORMAT_MASK_AV1 != 0 {
            VIDEO_FORMAT_MASK_AV1
        } else {
            VIDEO_FORMAT_MASK_H265
        };
        if negotiated & family != 0 {
            return None;
        }
        let (asked, streamed) = (codec_name(asked), codec_name(negotiated));
        return Some((
            format!(
                "nightjar: {asked} was chosen with full chroma, but this PC and device have no packed {asked} mode in common; streaming {streamed}"
            ),
            trf(
                "4:4:4 full color cannot run {} with this PC and device, so Nightjar uses {}.",
                &[&asked, &streamed],
            ),
        ));
    }
    // AV1 that decodes but leaves 4:4:4 or 10-bit SDR to HEVC (`color::av1_given_up`): the AV1
    // format asked for is the one HEVC carries instead, checked by the color probe (`color_decodable`).
    let given_up =
        if settings.hdr || negotiated & VIDEO_FORMAT_MASK_H265 == 0 || scm & SCM_AV1_MAIN8 == 0 {
            None
        } else if negotiated & VIDEO_FORMAT_MASK_YUV444 != 0
            && negotiated & VIDEO_FORMAT_MASK_10BIT != 0
        {
            Some((VIDEO_FORMAT_AV1_HIGH10_444, SCM_AV1_HIGH10_444))
        } else if negotiated & VIDEO_FORMAT_MASK_YUV444 != 0 {
            Some((VIDEO_FORMAT_AV1_HIGH8_444, SCM_AV1_HIGH8_444))
        } else if negotiated & VIDEO_FORMAT_MASK_10BIT != 0 {
            Some((VIDEO_FORMAT_AV1_MAIN10, SCM_AV1_MAIN10))
        } else {
            None
        };
    let (asked, decodes, encoded) = match given_up {
        Some((format, host))
            if asked == VIDEO_FORMAT_AV1_MAIN8 && hardware_decodable & asked != 0 =>
        {
            (format, color_decodable & format != 0, scm & host != 0)
        }
        _ => (
            asked,
            hardware_decodable & asked != 0,
            video_formats(settings.codec, settings.hdr, scm) & asked != 0,
        ),
    };
    if decodes || negotiated & asked != 0 || !encoded {
        return None;
    }
    // PyroWave's name has its chroma already.
    let name = |format| {
        if format & VIDEO_FORMAT_MASK_YUV444 != 0 && format & VIDEO_FORMAT_MASK_PYROWAVE == 0 {
            format!("{} 4:4:4", codec_name(format))
        } else {
            codec_name(format).to_owned()
        }
    };
    let (asked, streamed) = (name(asked), name(negotiated));
    Some((
        format!(
            "nightjar: {asked} was chosen, but no hardware decoder here decodes it; streaming {streamed}"
        ),
        trf(
            "This device doesn’t decode {}, so Nightjar uses {}.",
            &[&asked, &streamed],
        ),
    ))
}

/// Whether the launch says `hdrMode=0`: an SDR stream that offers a 10-bit format. Without it a
/// host streams that format as HDR, and an SDR display ends the stream. The format is picked
/// after the launch, so a stream that ends up 8-bit says it too: for an 8-bit format it means
/// what saying nothing does.
pub(super) fn launches_ten_bit_sdr(settings: &Settings, offer: &color::Offer) -> bool {
    !settings.hdr && offer.formats & VIDEO_FORMAT_MASK_10BIT != 0
}

/// The HDR format beyond stock HDR10 to ask a Rubylight host for (one `rubylight_protocol::hdr`
/// bit, 0 for stock HDR10), as Android's HdrFormatPolicy picks it. Dolby Vision where the client
/// reads its RPUs (`reads_dolby_vision`: the Windows draw pass, whose tone map takes each frame's
/// peak from them): profile 10.1 on AV1 Main10 before 8.1 on HEVC Main10, as the handshake takes
/// AV1 first, both with the HDR10 base layer every other path shows as HDR10. Not with packed
/// full chroma, which draws PQ only. Never HLG: Android asks for it only on a display without
/// HDR10, and every desktop HDR output takes PQ. A host that lists no formats (every other
/// host, `host_formats` -1) gets 0, and the ANNOUNCE asks only for what the stream's DESCRIBE
/// offers for its codec (`sdp::announced_hdr_format`).
pub(super) fn hdr_format(
    hdr: bool,
    host_formats: i32,
    formats: u32,
    packed444: bool,
    reads_dolby_vision: bool,
) -> u8 {
    use rubylight_protocol::hdr;
    if !hdr || host_formats <= 0 || packed444 || !reads_dolby_vision {
        return 0;
    }
    let host = host_formats as u8;
    if host & hdr::DV_101 != 0 && formats & VIDEO_FORMAT_AV1_MAIN10 != 0 {
        hdr::DV_101
    } else if host & hdr::DV_81 != 0 && formats & VIDEO_FORMAT_H265_MAIN10 != 0 {
        hdr::DV_81
    } else {
        0
    }
}

/// [`hdr_format`] for a stream with these settings, whose "HDR format" choice narrows the host's
/// formats first.
pub(super) fn settings_hdr_format(
    settings: &Settings,
    host_formats: i32,
    formats: u32,
    reads_dolby_vision: bool,
    packed444: bool,
) -> u8 {
    let host_formats = settings.hdr_format.mask(host_formats);
    hdr_format(
        settings.hdr,
        host_formats,
        formats,
        packed444,
        reads_dolby_vision,
    )
}

/// The Windows draw pass reads Dolby Vision RPUs for its tone map, unless `NIGHTJAR_D3D11_PASS=0`
/// leaves the pictures to SDL. Nothing else does.
#[cfg(windows)]
pub(super) fn reads_dolby_vision() -> bool {
    direct::enabled()
}

#[cfg(not(windows))]
pub(super) fn reads_dolby_vision() -> bool {
    false
}

/// `hdr_format`, or the bit `NIGHTJAR_HDR_FORMAT` asks for instead (tests: HLG, which desktop never
/// picks itself), said in the log when it is not stock HDR10.
pub(super) fn asked_hdr_format(picked: u8) -> u8 {
    let format = match hint_env("NIGHTJAR_HDR_FORMAT") {
        Some(bit) => {
            let bit = u8::try_from(bit).unwrap_or(0);
            eprintln!(
                "nightjar: NIGHTJAR_HDR_FORMAT asks the host for HDR format {bit} (picked: {picked})"
            );
            bit
        }
        None => picked,
    };
    let name = match format {
        rubylight_protocol::hdr::DV_101 => "Dolby Vision profile 10.1",
        rubylight_protocol::hdr::DV_81 => "Dolby Vision profile 8.1",
        rubylight_protocol::hdr::DV_84 => "Dolby Vision profile 8.4",
        rubylight_protocol::hdr::HLG => "HLG",
        _ => "",
    };
    if !name.is_empty() {
        eprintln!("nightjar: asking the host for {name} where the stream's codec takes it");
    }
    format
}

/// Whether `NIGHTJAR_HDR_FORMAT` explicitly asks the host for HLG (used on macOS to select SDL's
/// `"gpu"` renderer so HLG pictures route through `PlanesPass` with BT.2100 HLG OOTF).
pub fn hlg_requested() -> bool {
    hint_env("NIGHTJAR_HDR_FORMAT").and_then(|bit| u8::try_from(bit).ok())
        == Some(rubylight_protocol::hdr::HLG)
}

fn refusal_text(refusal: &color::Refusal) -> String {
    use color::Refusal;
    match refusal {
        Refusal::Off | Refusal::Hdr => String::new(),
        Refusal::Packed444 => {
            tr("4:4:4 full color is on and uses its own 4:4:4 and 10-bit handling.").into()
        }
        Refusal::PyroWave => {
            tr("PyroWave is chosen, and it has its own 4:4:4 and 10-bit modes.").into()
        }
        Refusal::Decoder(why) => trf("this device can’t decode or draw it ({}).", &[why]),
        Refusal::Host => tr("the PC doesn’t encode it for this codec.").into(),
        Refusal::Yuv444 => {
            tr("4:4:4 full color is on, and the PC supports 4:4:4 or 10-bit, not both.").into()
        }
    }
}

/// What to tell the player once the stream that `offer` was made for streams `negotiated`: what
/// was granted, or why not, one line each; None when neither setting was on or had a word.
pub(super) fn color_notice(offer: &color::Offer, negotiated: u32) -> Option<String> {
    let mut lines = Vec::new();
    if offer.yuv444.is_ok() && negotiated & VIDEO_FORMAT_MASK_YUV444 != 0 {
        lines.push(tr("Streaming in YUV 4:4:4.").to_owned());
    }
    if offer.sdr10.is_ok() && negotiated & VIDEO_FORMAT_MASK_10BIT != 0 {
        lines.push(tr("Streaming 10-bit color (SDR).").to_owned());
    }
    for notice in color::notices(offer, negotiated) {
        lines.push(match notice {
            color::Notice::Yuv444Unavailable(refusal) => trf(
                "4:4:4 full color is not available for this stream: {}",
                &[&refusal_text(&refusal)],
            ),
            color::Notice::Sdr10Unavailable(refusal) => trf(
                "10-bit SDR isn’t used, so the stream is 8-bit: {}",
                &[&refusal_text(&refusal)],
            ),
            color::Notice::Sdr10NotAccepted => {
                tr("This PC didn’t accept 10-bit, so the stream is 8-bit.").to_owned()
            }
        });
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// HDR was asked for and the stream is 8-bit: the PC and this device share no 10-bit format of the
/// chosen codec or the ones it falls back to. What to tell the player, as Android does
/// (`Facts::hdr_lost`). H.264 has no HDR format to lose.
pub(super) fn hdr_notice(settings: &Settings, negotiated: u32) -> Option<String> {
    let hdr_formats = video_formats(settings.codec, settings.hdr, 0) & VIDEO_FORMAT_MASK_10BIT != 0;
    (settings.hdr && hdr_formats && negotiated & VIDEO_FORMAT_MASK_10BIT == 0).then(|| {
        tr("The PC and this device share no HDR codec, so the stream is in SDR.").to_owned()
    })
}

/// The [`hdr_notice`] of a stream (`lost`) once per PC, like [`pyrowave_notice`], until HDR streams
/// from it again. `hdr` and `format` are the stream's. Returns the text to show and whether
/// `record` changed.
pub fn hdr_lost_notice(
    record: &mut HostRecord,
    hdr: bool,
    lost: Option<&str>,
    format: u32,
) -> (Option<String>, bool) {
    const NOTICE: &str = "HDR_UNAVAILABLE";
    match lost {
        Some(text) => {
            let first = record.claim_notice(NOTICE);
            (first.then(|| text.to_owned()), first)
        }
        None if hdr && format & VIDEO_FORMAT_MASK_10BIT != 0 => (None, record.reset_notice(NOTICE)),
        None => (None, false),
    }
}

/// Per-PC keys for the lines of [`color_notice`], one per kind, in Android `HostNotices` style.
const COLOR_YUV444_GRANTED: &str = "COLOR_YUV444_GRANTED";
const COLOR_SDR10_GRANTED: &str = "COLOR_SDR10_GRANTED";
const COLOR_YUV444_UNAVAILABLE: &str = "COLOR_YUV444_UNAVAILABLE";
const COLOR_SDR10_UNAVAILABLE: &str = "COLOR_SDR10_UNAVAILABLE";
const COLOR_SDR10_NOT_ACCEPTED: &str = "COLOR_SDR10_NOT_ACCEPTED";

/// Which kind of line `line` is, by the words `color_notice` made it with (in this language, so
/// a German line keys like an English one). None for a line no kind here recognizes.
fn color_line_kind(line: &str) -> Option<&'static str> {
    if line == tr("Streaming in YUV 4:4:4.") {
        Some(COLOR_YUV444_GRANTED)
    } else if line == tr("Streaming 10-bit color (SDR).") {
        Some(COLOR_SDR10_GRANTED)
    } else if line == tr("This PC didn’t accept 10-bit, so the stream is 8-bit.") {
        Some(COLOR_SDR10_NOT_ACCEPTED)
    } else if line.starts_with(&trf(
        "4:4:4 full color is not available for this stream: {}",
        &[&""],
    )) {
        Some(COLOR_YUV444_UNAVAILABLE)
    } else if line.starts_with(&trf(
        "10-bit SDR isn’t used, so the stream is 8-bit: {}",
        &[&""],
    )) {
        Some(COLOR_SDR10_UNAVAILABLE)
    } else {
        None
    }
}

/// The color notice once per PC per kind, like [`pyrowave_notice`]: each line of the joined
/// `color_notice` text is told the first time a stream from this PC says it, then not again
/// until the opposite happens (a grant clears its refusal and a refusal clears its grant, so
/// losing the feature later is told again). `notice` is `Facts::color_notice`; `negotiated` is
/// the stream format. Returns the lines still to tell and whether `record` changed.
pub fn claimed_color_notice(
    record: &mut HostRecord,
    notice: Option<&str>,
    negotiated: u32,
) -> (Option<String>, bool) {
    let mut told = Vec::new();
    let mut changed = false;
    let mut granted = [false, false]; // YUV 4:4:4, 10-bit SDR
    let mut refused = [false, false];
    if let Some(notice) = notice {
        for line in notice.lines() {
            let kind = color_line_kind(line);
            let key = kind.unwrap_or(line);
            match kind {
                Some(COLOR_YUV444_GRANTED) => granted[0] = true,
                Some(COLOR_SDR10_GRANTED) => granted[1] = true,
                Some(COLOR_YUV444_UNAVAILABLE) => refused[0] = true,
                Some(COLOR_SDR10_UNAVAILABLE) | Some(COLOR_SDR10_NOT_ACCEPTED) => refused[1] = true,
                _ => {}
            }
            if record.claim_notice(key) {
                told.push(line.to_owned());
                changed = true;
            }
        }
    }
    // The opposite outcome since: what was refused is granted now (or warned-off again), so the
    // other kind may be told again when it next happens.
    if granted[0] || negotiated & VIDEO_FORMAT_MASK_YUV444 != 0 {
        changed |= record.reset_notice(COLOR_YUV444_UNAVAILABLE);
    }
    if refused[0] {
        changed |= record.reset_notice(COLOR_YUV444_GRANTED);
    }
    if granted[1] {
        changed |= record.reset_notice(COLOR_SDR10_UNAVAILABLE)
            | record.reset_notice(COLOR_SDR10_NOT_ACCEPTED);
    }
    if refused[1] {
        changed |= record.reset_notice(COLOR_SDR10_GRANTED);
    }
    (!told.is_empty())
        .then(|| told.join("\n"))
        .map_or((None, changed), |text| (Some(text), changed))
}

/// When PyroWave was chosen and the stream runs another codec: the log line saying why, and
/// what to tell the player. A device that can't decode PyroWave never gets here: the launch
/// stops first with its reason (`pyrowave_mode::availability`).
/// `scm` is the codec support trusted for the offer, `reported` the serverinfo value before
/// `trusted_codec_mode_support`.
pub(super) fn pyrowave_fallback(
    codec: CodecPreference,
    (scm, reported): (u32, u32),
    offered: u32,
    negotiated: u32,
) -> Option<(String, String)> {
    if !codec.is_pyrowave() || negotiated & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
        return None;
    }
    let name = codec_name(negotiated);
    // The PC has PyroWave and the offer left it out for HDR (`plain_formats`).
    let without_hdr = offered & VIDEO_FORMAT_MASK_PYROWAVE == 0
        && scm & (SCM_PYROWAVE | SCM_PYROWAVE_444) != 0
        && negotiated & VIDEO_FORMAT_MASK_10BIT != 0;
    let why = if without_hdr {
        "the host has no PyroWave HDR"
    } else if offered & VIDEO_FORMAT_MASK_PYROWAVE == 0 {
        "the host does not offer it"
    } else if scm == 0 {
        "the host reports no trusted codec support and chose another codec"
    } else {
        "the host chose another codec"
    };
    Some((
        format!(
            "nightjar: PyroWave was chosen, but {why} (codec support {scm:#x}, reported {reported:#x}); streaming {name}"
        ),
        if without_hdr {
            trf(
                "This PC has no PyroWave HDR, so the HDR stream uses {}.",
                &[&name],
            )
        } else {
            trf(
                "This PC doesn’t offer PyroWave, so Nightjar uses {}.",
                &[&name],
            )
        },
    ))
}

/// The PyroWave fallback notice once per PC, like Android's `HostNotices`: the text the first time
/// a stream from it falls back, then nothing until PyroWave streams from it again. Reconnects
/// and later streams stay quiet. `fallback` and `format` are the stream's (`Facts`). Returns the
/// text to show and whether `record` changed.
pub fn pyrowave_notice(
    record: &mut HostRecord,
    chosen: bool,
    fallback: Option<&str>,
    format: u32,
) -> (Option<String>, bool) {
    use crate::config::NOTICE_PYROWAVE_FALLBACK;
    match fallback {
        Some(text) => {
            let first = record.claim_notice(NOTICE_PYROWAVE_FALLBACK);
            (first.then(|| text.to_owned()), first)
        }
        None if chosen && format & VIDEO_FORMAT_MASK_PYROWAVE != 0 => {
            (None, record.reset_notice(NOTICE_PYROWAVE_FALLBACK))
        }
        None => (None, false),
    }
}

#[cfg(test)]
mod claimed_color_tests {
    use super::*;

    #[test]
    fn each_color_line_is_told_once_per_pc_until_the_opposite_happens() {
        let refused = "4:4:4 full color is not available for this stream: the PC doesn’t encode it for this codec.\n10-bit SDR isn’t used, so the stream is 8-bit: the PC doesn’t encode it for this codec.";
        let mut pc = HostRecord::default();
        let mut other = HostRecord::default();
        // The first stream from this PC says both refusals; a reconnect says neither again.
        // (The negotiated formats here are only bit-checked: no 4:4:4 and no 10-bit bits.)
        assert_eq!(
            claimed_color_notice(&mut pc, Some(refused), 0),
            (Some(refused.to_owned()), true)
        );
        assert_eq!(
            claimed_color_notice(&mut pc, Some(refused), 0),
            (None, false)
        );
        // Another PC is told.
        assert_eq!(
            claimed_color_notice(&mut other, Some(refused), 0)
                .0
                .as_deref(),
            Some(refused)
        );
        // The 10-bit refusal is per kind: a grant line alone is still told once.
        let granted = "Streaming 10-bit color (SDR).";
        assert_eq!(
            claimed_color_notice(&mut pc, Some(granted), VIDEO_FORMAT_MASK_10BIT),
            (Some(granted.to_owned()), true)
        );
        assert_eq!(
            claimed_color_notice(&mut pc, Some(granted), VIDEO_FORMAT_MASK_10BIT),
            (None, false)
        );
        // Granting cleared the refusal: losing 10-bit SDR is told again.
        let lost = "This PC didn’t accept 10-bit, so the stream is 8-bit.";
        assert_eq!(
            claimed_color_notice(&mut pc, Some(lost), 0).0.as_deref(),
            Some(lost)
        );
        // A 4:4:4 grant clears its refusal: losing it later is told again.
        let yuv_granted = "Streaming in YUV 4:4:4.";
        assert_eq!(
            claimed_color_notice(&mut pc, Some(yuv_granted), VIDEO_FORMAT_MASK_YUV444)
                .0
                .as_deref(),
            Some(yuv_granted)
        );
        let yuv_refused = "4:4:4 full color is not available for this stream: the PC doesn’t encode it for this codec.";
        assert_eq!(
            claimed_color_notice(&mut pc, Some(yuv_refused), 0)
                .0
                .as_deref(),
            Some(yuv_refused)
        );
        // No color notice: nothing to tell, nothing claimed, but a 4:4:4 format clears its refusal.
        assert_eq!(
            claimed_color_notice(&mut pc, None, VIDEO_FORMAT_MASK_YUV444),
            (None, true),
            "the 4:4:4 refusal is forgotten"
        );
        assert_eq!(
            claimed_color_notice(&mut pc, Some(yuv_refused), 0)
                .0
                .as_deref(),
            Some(yuv_refused)
        );
    }

    #[test]
    fn av1_ten_bit_444_fallback_reports_high10_444_instead_of_high8_444() {
        let settings = Settings {
            codec: CodecPreference::Av1,
            hdr: false,
            ..Settings::default()
        };
        let scm = SCM_AV1_MAIN8 | SCM_AV1_HIGH10_444 | SCM_HEVC_REXT10_444;
        let hardware_decodable = VIDEO_FORMAT_AV1_MAIN8 | VIDEO_FORMAT_H265_REXT10_444;
        let color_decodable = VIDEO_FORMAT_H265_REXT10_444;
        let (log, notice) = codec_fallback(
            &settings,
            scm,
            hardware_decodable,
            color_decodable,
            VIDEO_FORMAT_H265_REXT10_444,
            false,
        )
        .expect("fallback notice expected for AV1 10-bit 4:4:4 -> HEVC Main10 4:4:4");
        assert!(log.contains("AV1 10-bit 4:4:4"), "unexpected log: {log}");
        assert!(log.contains("HEVC Main10 4:4:4"), "unexpected log: {log}");
        assert!(
            notice.contains("AV1 10-bit 4:4:4"),
            "unexpected notice: {notice}"
        );
    }
}
