//! What a client offers beyond 8-bit 4:2:0: native YUV 4:4:4 and 10-bit SDR. Both clients decide
//! it the same way: from the settings, the formats their decoder decodes and they can draw, and
//! the PC's codec support. Mirrors Android's `Sdr10Policy` and its 4:4:4 offer; no new wire
//! formats, only the existing format bits.
//!
//! 10-bit SDR has no protocol flag of its own: the client offers Main10 formats without asking
//! for HDR in the launch, and the PC encodes 10-bit BT.709. 4:4:4 is the High 4:4:4 (H.264),
//! RExt (HEVC) and High (AV1) 8-bit formats; with both settings on, HEVC RExt 4:4:4 10-bit
//! grants both where the device and the PC have it. HDR takes priority over both.

use crate::stream_settings::*;

/// The 8-bit 4:4:4 formats "Prefer YUV 4:4:4" can add.
pub const YUV444_FORMATS: u32 =
    VIDEO_FORMAT_H264_HIGH8_444 | VIDEO_FORMAT_H265_REXT8_444 | VIDEO_FORMAT_AV1_HIGH8_444;
/// The 10-bit 4:2:0 formats 10-bit SDR can add.
pub const SDR10_FORMATS: u32 = VIDEO_FORMAT_H265_MAIN10 | VIDEO_FORMAT_AV1_MAIN10;
/// The 10-bit 4:4:4 formats "Prefer YUV 4:4:4" and "10-bit color (SDR)" add together. H.264 has
/// none; AV1's (High 4:4:4 10-bit) is not offered, as the decoder check has no fixture for it.
pub const YUV444_10_FORMATS: u32 = VIDEO_FORMAT_H265_REXT10_444;

/// The settings that decide the offer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wants {
    /// "Prefer YUV 4:4:4".
    pub yuv444: bool,
    /// "10-bit color (SDR)".
    pub sdr10: bool,
    /// HDR is on for this stream.
    pub hdr: bool,
    /// The experimental packed full-chroma mode is on.
    pub packed444: bool,
    /// PyroWave is the chosen codec.
    pub pyrowave: bool,
}

/// Why 4:4:4 or 10-bit SDR is not offered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The setting is off.
    Off,
    /// HDR is on: HDR takes priority over 4:4:4, and a 10-bit HDR stream is not SDR.
    Hdr,
    /// Packed full chroma is on: it has its own 4:4:4 and 10-bit handling.
    Packed444,
    /// PyroWave is chosen: its 4:4:4 is the PyroWave 4:4:4 codec, its 10-bit output HDR only.
    PyroWave,
    /// This device decodes or draws none of the formats, with the decoder check's reason.
    Decoder(String),
    /// The PC encodes none of them for the codec that will be streamed.
    Host,
    /// 10-bit SDR only: 4:4:4 is on and the PC takes it, and without 10-bit 4:4:4 on this
    /// device and PC the stream is 4:4:4 or 10-bit, not both.
    Yuv444,
}

impl Refusal {
    /// Whether the player is told: a setting that is off, or HDR (which is the 10-bit stream
    /// they asked for), needs no word.
    pub fn worth_saying(&self) -> bool {
        !matches!(self, Refusal::Off | Refusal::Hdr)
    }
}

/// The formats to offer and what became of each setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// `base` with the 4:4:4 and 10-bit SDR formats that are offered.
    pub formats: u32,
    pub yuv444: Result<(), Refusal>,
    pub sdr10: Result<(), Refusal>,
}

/// The codec family the PC will stream from `formats`, by `DescribeInfo::select_video_format`'s
/// order: AV1, then HEVC, then H.264.
fn streamed_family(formats: u32, host_scm: u32) -> u32 {
    if formats & VIDEO_FORMAT_MASK_AV1 != 0 && host_scm & SCM_AV1_MAIN8 != 0 {
        VIDEO_FORMAT_MASK_AV1
    } else if formats & VIDEO_FORMAT_MASK_H265 != 0 && host_scm & SCM_HEVC != 0 {
        VIDEO_FORMAT_MASK_H265
    } else {
        VIDEO_FORMAT_MASK_H264
    }
}

/// The formats in `formats` the PC encodes. A PC that reports no codec support (`0`) encodes
/// none of the 4:4:4 or 10-bit ones.
fn encoded(formats: u32, host_scm: u32) -> u32 {
    [
        (VIDEO_FORMAT_H264_HIGH8_444, SCM_H264_HIGH8_444),
        (VIDEO_FORMAT_H265_REXT8_444, SCM_HEVC_REXT8_444),
        (VIDEO_FORMAT_AV1_HIGH8_444, SCM_AV1_HIGH8_444),
        (VIDEO_FORMAT_H265_REXT10_444, SCM_HEVC_REXT10_444),
        (VIDEO_FORMAT_H265_MAIN10, SCM_HEVC_MAIN10),
        (VIDEO_FORMAT_AV1_MAIN10, SCM_AV1_MAIN10),
    ]
    .into_iter()
    .filter(|&(format, scm)| formats & format != 0 && host_scm & scm != 0)
    .fold(0, |all, (format, _)| all | format)
}

/// Whether the PC encodes 4:4:4 for any codec, not only the one that will be streamed.
pub(crate) fn encodes_444(host_scm: u32) -> bool {
    encoded(YUV444_FORMATS | YUV444_10_FORMATS, host_scm) != 0
}

/// The 4:4:4 and 10-bit formats of the codec families in `base`.
fn of_families(base: u32, formats: u32) -> u32 {
    let mut families = VIDEO_FORMAT_MASK_H264;
    if base & VIDEO_FORMAT_H265 != 0 {
        families |= VIDEO_FORMAT_MASK_H265;
    }
    if base & VIDEO_FORMAT_AV1_MAIN8 != 0 {
        families |= VIDEO_FORMAT_MASK_AV1;
    }
    formats & families
}

/// The AV1 4:4:4 or 10-bit format a stream gives up for HEVC's, or 0. The handshake takes AV1
/// first whatever its chroma and depth, so when the format asked for (4:4:4 before 10-bit, as
/// [`offer`] ranks them) is one this device decodes and the PC encodes only for HEVC, the caller
/// leaves AV1 out of `base` before [`offer`]. Android's `NvConnection.negotiateVideoFormats` does
/// the same. Only for a `base` that offers AV1 and HEVC and is streamed as AV1.
pub fn av1_given_up(base: u32, wants: Wants, decodable: u32, host_scm: u32) -> u32 {
    if wants.hdr || wants.packed444 || wants.pyrowave || base & VIDEO_FORMAT_H265 == 0
        || host_scm & SCM_HEVC == 0 || streamed_family(base, host_scm) != VIDEO_FORMAT_MASK_AV1 {
        return 0;
    }
    for (wanted, av1, hevc) in [
        (wants.yuv444, VIDEO_FORMAT_AV1_HIGH8_444, VIDEO_FORMAT_H265_REXT8_444),
        (wants.sdr10, VIDEO_FORMAT_AV1_MAIN10, VIDEO_FORMAT_H265_MAIN10),
    ] {
        if !wanted {
            continue;
        }
        if encoded(av1 & decodable, host_scm) != 0 {
            return 0;
        }
        if encoded(hevc & decodable, host_scm) != 0 {
            return av1;
        }
    }
    0
}

/// The offer for `wants`. `base` is what the codec choice offers without these settings;
/// `decodable` the formats of [`YUV444_FORMATS`], [`SDR10_FORMATS`] and [`YUV444_10_FORMATS`]
/// this device decodes and draws, and `decoder_reason` why the others are not; `host_scm` the
/// PC's codec support. With both settings on, the streamed family's 10-bit 4:4:4 format grants
/// both where this device and the PC have it (the handshake ranks it first); otherwise 4:4:4
/// wins and 10-bit SDR says why.
pub fn offer(base: u32, wants: Wants, decodable: u32, decoder_reason: &str, host_scm: u32) -> Offer {
    let family = streamed_family(base, host_scm);
    let decoder = || Refusal::Decoder(decoder_reason.to_owned());
    let yuv444_10 = if wants.yuv444 && wants.sdr10 && !wants.hdr && !wants.packed444 && !wants.pyrowave {
        encoded(of_families(base, YUV444_10_FORMATS) & decodable, host_scm) & family
    } else {
        0
    };
    let yuv444 = (|| {
        if !wants.yuv444 {
            return Err(Refusal::Off);
        }
        if wants.hdr {
            return Err(Refusal::Hdr);
        }
        if wants.packed444 {
            return Err(Refusal::Packed444);
        }
        if wants.pyrowave {
            return Err(Refusal::PyroWave);
        }
        if yuv444_10 != 0 {
            return Ok(yuv444_10);
        }
        let wanted = of_families(base, YUV444_FORMATS);
        if wanted & decodable == 0 {
            return Err(decoder());
        }
        // Only the streamed family's 4:4:4 format can be picked.
        let usable = encoded(wanted & decodable, host_scm) & family;
        if usable == 0 { Err(Refusal::Host) } else { Ok(usable) }
    })();
    let sdr10 = (|| {
        if !wants.sdr10 {
            return Err(Refusal::Off);
        }
        if wants.hdr {
            return Err(Refusal::Hdr);
        }
        if wants.pyrowave {
            return Err(Refusal::PyroWave);
        }
        if wants.packed444 {
            return Err(Refusal::Packed444);
        }
        if yuv444_10 != 0 {
            return Ok(yuv444_10);
        }
        let wanted = of_families(base, SDR10_FORMATS);
        if wanted & decodable == 0 {
            return Err(decoder());
        }
        let usable = encoded(wanted & decodable, host_scm) & family;
        if usable == 0 {
            return Err(Refusal::Host);
        }
        // The pick order ranks Main10 above 8-bit 4:4:4: leaving 10-bit out keeps 4:4:4.
        if yuv444.is_ok() { Err(Refusal::Yuv444) } else { Ok(usable) }
    })();
    Offer {
        formats: base | yuv444.as_ref().map_or(0, |f| *f) | sdr10.as_ref().map_or(0, |f| *f),
        yuv444: yuv444.map(|_| ()),
        sdr10: sdr10.map(|_| ()),
    }
}

/// What to tell the player once the stream's format is known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    /// 4:4:4 was asked for and the stream is 4:2:0.
    Yuv444Unavailable(Refusal),
    /// 10-bit SDR was asked for and is not offered.
    Sdr10Unavailable(Refusal),
    /// 10-bit SDR was offered and the PC streams 8-bit.
    Sdr10NotAccepted,
}

/// The notices for a stream that `offer` was made for and that streams `negotiated`.
pub fn notices(offer: &Offer, negotiated: u32) -> Vec<Notice> {
    let mut notices = Vec::new();
    match &offer.yuv444 {
        Err(refusal) if refusal.worth_saying() => notices.push(Notice::Yuv444Unavailable(refusal.clone())),
        // The PC took another codec or profile than the 4:4:4 one offered.
        Ok(()) if negotiated & VIDEO_FORMAT_MASK_YUV444 == 0 => notices.push(Notice::Yuv444Unavailable(Refusal::Host)),
        _ => {}
    }
    match &offer.sdr10 {
        Err(refusal) if refusal.worth_saying() => notices.push(Notice::Sdr10Unavailable(refusal.clone())),
        Ok(()) if negotiated & VIDEO_FORMAT_MASK_10BIT == 0 => notices.push(Notice::Sdr10NotAccepted),
        _ => {}
    }
    notices
}
