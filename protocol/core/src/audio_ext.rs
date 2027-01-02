//! Audio beyond stock Opus: PCM, AC3 and E-AC3 passthrough codecs, and 7.1.4.
//!
//! A host lists its codecs in the serverinfo element [`CODECS_SERVERINFO_FIELD`] and, per
//! stream, in the DESCRIBE attribute [`CODECS_DESCRIBE_ATTRIBUTE`] (Opus is always set). A
//! client picks one with the ANNOUNCE attribute [`CODEC_ANNOUNCE_ATTRIBUTE`]; 0, Opus or no
//! attribute keeps stock Opus. 7.1.4 shows as bit [`LAYOUT_MASK_714`] of
//! [`LAYOUTS_SERVERINFO_FIELD`] and as the two Opus layouts [`LAYOUT_714`] and
//! [`LAYOUT_714_HQ`] in DESCRIBE.
//!
//! PCM is s16le, interleaved in Moonlight's channel order, on RTP payload type 97 with
//! [`pcm_packet_ms`] per packet so each packet stays within 1200 bytes. AC3 and E-AC3 frames
//! (1536 samples, 32 ms) go out in [`CHUNK_BYTES`] pieces behind a [`ChunkHeader`]; the last
//! piece of a frame is zero-padded, and all pieces carry the frame's RTP timestamp.
//!
//! Hi-Res PCM: a host that lists [`HIRES_PCM_SERVERINFO_FIELD`] and, per stream,
//! [`HIRES_PCM_DESCRIBE_ATTRIBUTE`] (its largest [`PcmFormat`]) takes a client's
//! [`PCM_FORMAT_ANNOUNCE_ATTRIBUTE`] beside the PCM codec: 16- or 24-bit little-endian samples at
//! 44.1, 48, 88.2, 96, 176.4 or 192 kHz (192 kHz stereo only; 96 kHz at most for 7.1 and 7.1.4;
//! [`PcmFormat::fits`]). Such a
//! stream packs [`PcmFormat::frames_per_packet`] sample frames into each packet (at most
//! [`HIRES_PCM_MAX_PAYLOAD`] bytes) and steps its RTP timestamp by that many frames, not by
//! milliseconds: a 44.1 kHz packet is rarely a whole millisecond. Without the attribute PCM stays
//! the 48 kHz s16le above. [`REDUNDANCY_ANNOUNCE_ATTRIBUTE`] says the client takes a repeated
//! audio packet as recovery; the host decides when to send one.
//!
//! The Hi-Res rates, depths and the 96 kHz surround ceiling follow Punktfunk's lossless PCM plane
//! (`punktfunk-core/src/audio/pcm.rs`, Copyright (c) 2026 unom - Enrico Bühler, used under MIT;
//! <https://github.com/punktfunk/punktfunk>); the RTP framing is Rubylight's.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

/// Codec bits.
pub const CODEC_OPUS: u8 = 1;
pub const CODEC_PCM: u8 = 2;
pub const CODEC_AC3: u8 = 4;
pub const CODEC_EAC3: u8 = 8;
/// Every codec bit this version defines.
pub const CODECS_ALL: u8 = CODEC_OPUS | CODEC_PCM | CODEC_AC3 | CODEC_EAC3;

/// Layout bits of [`LAYOUTS_SERVERINFO_FIELD`]. A host sends the field only when it offers
/// 7.1.4, so its value is then 15.
pub const LAYOUT_MASK_STEREO: u8 = 1;
pub const LAYOUT_MASK_51: u8 = 2;
pub const LAYOUT_MASK_71: u8 = 4;
pub const LAYOUT_MASK_714: u8 = 8;

/// Serverinfo element: the codecs the host can send, decimal.
pub const CODECS_SERVERINFO_FIELD: &str = "AudioCodecs";
/// Serverinfo element: the channel layouts the host can send, decimal.
pub const LAYOUTS_SERVERINFO_FIELD: &str = "AudioLayouts";
/// DESCRIBE attribute: the codecs this stream can use.
pub const CODECS_DESCRIBE_ATTRIBUTE: &str = "x-rl-audio.codecs";
/// DESCRIBE attributes: the 7.1.4 Opus layouts at normal and high quality.
pub const LAYOUT_714_DESCRIBE_ATTRIBUTE: &str = "x-rl-audio.layout714";
pub const LAYOUT_714_HQ_DESCRIBE_ATTRIBUTE: &str = "x-rl-audio.layout714Hq";
/// ANNOUNCE attribute: the one codec the client picked.
pub const CODEC_ANNOUNCE_ATTRIBUTE: &str = "x-rl-audio.codec";

/// 7.1.4's channel count and its WAVEFORMATEXTENSIBLE mask (FL FR FC LFE BL BR SL SR TFL TFR
/// TBL TBR), which the host captures with.
pub const CHANNELS_714: u8 = 12;
pub const CHANNEL_MASK_714: u32 = 0x2D63F;
/// The mask a client sends for 7.1.4 in the launch's `surroundAudioInfo` and ANNOUNCE's
/// `x-nv-audio.surround.channelMask`: Moonlight V+'s `AUDIO_CONFIGURATION_714_SURROUND`
/// (its moonlight-common-c `Limelight.h`), which fits the launch's 16 bits. Hosts read the
/// channel count only.
pub const WIRE_CHANNEL_MASK_714: u16 = 0xF63F;
/// Opus bitrates of [`LAYOUT_714`] and [`LAYOUT_714_HQ`], Foundation Sunshine's.
pub const BITRATE_714: u32 = 600_000;
pub const BITRATE_714_HQ: u32 = 3_072_000;

/// Bitrates the host encodes AC3 and E-AC3 at, by channel count.
pub const AC3_BITRATES: &[(u8, u32)] = &[(2, 192_000), (6, 640_000)];
pub const EAC3_BITRATES: &[(u8, u32)] = &[(2, 256_000), (6, 768_000), (8, 1_024_000)];
/// Samples per AC3 or E-AC3 frame (32 ms at 48 kHz).
pub const AC3_FRAME_SAMPLES: u32 = 1536;
/// Frame bytes per chunk, after the [`ChunkHeader`].
pub const CHUNK_BYTES: usize = 1024;
/// Encoded size of a [`ChunkHeader`].
pub const CHUNK_HEADER_BYTES: usize = 4;
/// Every AC3 or E-AC3 RTP payload's size.
pub const CHUNK_PAYLOAD_BYTES: usize = CHUNK_HEADER_BYTES + CHUNK_BYTES;

const VERSION: u8 = 1;

/// Whether `codec` (one bit, or 0 for Opus) can carry `channels`.
pub fn channels_fit(codec: u8, channels: u8) -> bool {
    match codec {
        0 | CODEC_OPUS | CODEC_PCM => matches!(channels, 2 | 6 | 8 | 12),
        CODEC_AC3 => matches!(channels, 2 | 6),
        CODEC_EAC3 => matches!(channels, 2 | 6 | 8),
        _ => false,
    }
}

/// Milliseconds of PCM per packet for `channels`, so a packet stays within 1200 bytes.
pub fn pcm_packet_ms(channels: u8) -> Option<u8> {
    match channels {
        2 => Some(5),
        6 => Some(2),
        8 | 12 => Some(1),
        _ => None,
    }
}

/// Bytes of 48 kHz s16le PCM per packet for `channels`.
pub fn pcm_packet_bytes(channels: u8) -> Option<usize> {
    pcm_packet_ms(channels).map(|ms| 48 * usize::from(ms) * usize::from(channels) * 2)
}

/// Serverinfo element: the host takes Hi-Res PCM formats ([`PcmFormat`]).
pub const HIRES_PCM_SERVERINFO_FIELD: &str = "AudioHiResPcmVersion";
/// Legacy Hi-Res PCM wire version (8.3.1 / beta.2): 1200-byte payload ceiling.
pub const HIRES_PCM_SERVERINFO_VERSION_V1: u8 = 1;
/// Current Hi-Res PCM wire version: 1152-byte payload ceiling (fits 1280 B IPv6 over Traverse)
/// and required for sample rates above 48 kHz.
pub const HIRES_PCM_SERVERINFO_VERSION: u8 = 2;
/// Serverinfo XML field: highest native Hi-Res PCM sample rate (> 48 kHz) this host can serve.
/// Absent on hosts that only support baseline 48 kHz PCM (Windows, macOS, old hosts, 48 kHz Linux).
pub const HIRES_PCM_MAX_RATE_SERVERINFO_FIELD: &str = "AudioHiResPcmMaxRate";
/// DESCRIBE attribute: the largest PCM format a v1 client may ask for, as [`PcmFormat::to_attr`].
pub const HIRES_PCM_DESCRIBE_ATTRIBUTE: &str = "x-rl-audio.pcmFormats";
/// DESCRIBE attribute: highest Hi-Res PCM wire version this stream supports (`2` = 1152 B and
/// rates above 48 kHz). Absent means version `1` (1200 B).
pub const HIRES_PCM_VERSION_DESCRIBE_ATTRIBUTE: &str = "x-rl-audio.pcmVersion";
/// ANNOUNCE attribute: Hi-Res PCM wire version selected by the client (`2` = 1152 B).
/// Absent means version `1` (1200 B, exact 8.3.1 wire format).
pub const HIRES_PCM_VERSION_ANNOUNCE_ATTRIBUTE: &str = "x-rl-audio.pcmVersion";
/// Additive DESCRIBE attribute: comma-separated list of exact sample rates this stream can keep
/// natively (e.g. `48000,88200,96000,176400,192000`). Older clients ignore it and keep reading
/// [`HIRES_PCM_DESCRIBE_ATTRIBUTE`].
pub const HIRES_PCM_RATES_DESCRIBE_ATTRIBUTE: &str = "x-rl-audio.pcmRates";
/// Highest rate shipped Nightjar builds accept in [`HIRES_PCM_DESCRIBE_ATTRIBUTE`].
pub const PCM_MAX_LEGACY_RATE: u32 = 176_400;
/// ANNOUNCE attribute: the PCM format the client picked, beside [`CODEC_ANNOUNCE_ATTRIBUTE`]
/// naming PCM.
pub const PCM_FORMAT_ANNOUNCE_ATTRIBUTE: &str = "x-rl-audio.pcmFormat";
/// ANNOUNCE attribute: `1` when the client takes a repeated audio packet as recovery.
pub const REDUNDANCY_ANNOUNCE_ATTRIBUTE: &str = "x-rl-audio.redundancy";
/// Sample rates Hi-Res PCM carries: the 44.1 and 48 kHz families up to 192 kHz (192 kHz stereo only).
pub const PCM_RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
/// The highest rate for 5.1 (192 kHz stays stereo-only to bound packet rate).
pub const PCM_MAX_51_RATE: u32 = 176_400;
/// The highest rate for 7.1 and 7.1.4: 176.4 kHz 7.1 is over 4 KB a millisecond.
pub const PCM_MAX_SURROUND_RATE: u32 = 96_000;
/// Sample depths Hi-Res PCM carries. 32-bit float is absent: 24 bits holds the mix.
pub const PCM_BITS_16: u8 = 16;
pub const PCM_BITS_24: u8 = 24;
/// Version 1 (8.3.1 / beta.2) Hi-Res PCM payload ceiling: 1200 bytes (200 stereo 24-bit frames).
pub const HIRES_PCM_MAX_PAYLOAD_V1: usize = 1200;
/// Version 2 Hi-Res PCM payload ceiling: 1152 bytes (192 stereo 24-bit frames = 1.000 ms at
/// 192 kHz). With RTP (12 B), FEC header (12 B), AEAD tag or CBC PKCS#7 pad (16 B), Traverse
/// tunnel overhead (40 B), UDP (8 B), and IPv6 (40 B), total datagram size is exactly 1280 B.
pub const HIRES_PCM_MAX_PAYLOAD_V2: usize = 1152;
/// Default (v1) payload ceiling kept at 8.3.1's exact 1200 bytes; version-aware paths use
/// [`hires_pcm_max_payload`].
pub const HIRES_PCM_MAX_PAYLOAD: usize = HIRES_PCM_MAX_PAYLOAD_V1;

/// Maximum Hi-Res PCM payload size in bytes for the negotiated wire `version`.
pub const fn hires_pcm_max_payload(version: u8) -> usize {
    if version >= HIRES_PCM_SERVERINFO_VERSION {
        HIRES_PCM_MAX_PAYLOAD_V2
    } else {
        HIRES_PCM_MAX_PAYLOAD_V1
    }
}

/// A PCM stream's sample rate and depth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PcmFormat {
    pub rate_hz: u32,
    pub bits: u8,
}

impl PcmFormat {
    /// Legacy PCM: 48 kHz s16le.
    pub const LEGACY: PcmFormat = PcmFormat {
        rate_hz: 48_000,
        bits: PCM_BITS_16,
    };
    /// The most a Hi-Res host offers: 192 kHz, 24-bit (stereo only; 5.1 stops at 176.4 kHz,
    /// 7.1 and 7.1.4 stop at 96 kHz).
    pub const MAX: PcmFormat = PcmFormat {
        rate_hz: 192_000,
        bits: PCM_BITS_24,
    };

    /// The highest Hi-Res format that fits `channels` (192 kHz / 24-bit for stereo;
    /// 176.4 kHz / 24-bit for 5.1; 96 kHz / 24-bit for 7.1 and 7.1.4).
    pub const fn max_for_channels(channels: u8) -> PcmFormat {
        PcmFormat {
            rate_hz: if channels >= 8 {
                PCM_MAX_SURROUND_RATE
            } else if channels >= 6 {
                PCM_MAX_51_RATE
            } else {
                Self::MAX.rate_hz
            },
            bits: PCM_BITS_24,
        }
    }

    /// Parses `rate,bits` (`96000,24`); a rate or depth this version does not carry is `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let (rate, bits) = text.trim().split_once(',')?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if !digits(rate) || !digits(bits) {
            return None;
        }
        let format = Self {
            rate_hz: rate.parse().ok()?,
            bits: bits.parse().ok()?,
        };
        format.supported().then_some(format)
    }

    /// The attribute value [`parse`](Self::parse) reads back.
    pub fn to_attr(&self) -> String {
        alloc::format!("{},{}", self.rate_hz, self.bits)
    }

    /// A rate and depth this version carries, for some channel count.
    pub fn supported(&self) -> bool {
        PCM_RATES.contains(&self.rate_hz) && matches!(self.bits, PCM_BITS_16 | PCM_BITS_24)
    }

    /// Whether this format carries `channels`: stereo at every rate, 5.1 up to
    /// [`PCM_MAX_51_RATE`], 7.1 and 7.1.4 up to [`PCM_MAX_SURROUND_RATE`].
    pub fn fits(&self, channels: u8) -> bool {
        self.supported()
            && match channels {
                2 => true,
                6 => self.rate_hz <= PCM_MAX_51_RATE,
                8 | 12 => self.rate_hz <= PCM_MAX_SURROUND_RATE,
                _ => false,
            }
    }

    /// Whether a host offering `self` takes `asked`: no higher rate and no deeper samples.
    pub fn covers(&self, asked: &PcmFormat) -> bool {
        asked.rate_hz <= self.rate_hz && asked.bits <= self.bits
    }

    /// Bytes of one sample of one channel.
    pub fn bytes_per_sample(&self) -> usize {
        usize::from(self.bits / 8)
    }

    /// Sample frames (one sample for each channel) in one Hi-Res packet for `channels` under
    /// the negotiated wire `version` (`1` = 1200 B, `2` = 1152 B). The RTP timestamp steps by
    /// this many. `None` when the format does not carry `channels`.
    pub fn frames_per_packet_for_version(&self, channels: u8, version: u8) -> Option<usize> {
        let max_payload = hires_pcm_max_payload(version);
        self.fits(channels)
            .then(|| max_payload / (usize::from(channels) * self.bytes_per_sample()))
    }

    /// Bytes of one Hi-Res packet for `channels` under the negotiated wire `version`.
    pub fn packet_bytes_for_version(&self, channels: u8, version: u8) -> Option<usize> {
        self.frames_per_packet_for_version(channels, version)
            .map(|frames| frames * usize::from(channels) * self.bytes_per_sample())
    }

    /// Sample frames (one sample for each channel) in one v1 (8.3.1, 1200 B) Hi-Res packet.
    pub fn frames_per_packet(&self, channels: u8) -> Option<usize> {
        self.frames_per_packet_for_version(channels, HIRES_PCM_SERVERINFO_VERSION_V1)
    }

    /// Bytes of one v1 (8.3.1, 1200 B) Hi-Res packet for `channels`.
    pub fn packet_bytes(&self, channels: u8) -> Option<usize> {
        self.packet_bytes_for_version(channels, HIRES_PCM_SERVERINFO_VERSION_V1)
    }

    /// The stream's sample bitrate in kbit/s, rounded down.
    pub fn kbps(&self, channels: u8) -> u32 {
        (u64::from(self.rate_hz) * u64::from(self.bits) * u64::from(channels) / 1000) as u32
    }
}

/// Bitmask encoding a subset of [`PCM_RATES`] (bit `i` corresponds to `PCM_RATES[i]`).
pub fn pcm_rates_mask(rates: &[u32]) -> u8 {
    let mut mask = 0u8;
    for &rate in rates {
        if let Some(i) = PCM_RATES.iter().position(|&known| known == rate) {
            mask |= 1u8 << i;
        }
    }
    mask
}

/// Whether `rate_hz` is present in a [`pcm_rates_mask`] bitmask.
pub fn pcm_rates_contains(mask: u8, rate_hz: u32) -> bool {
    PCM_RATES
        .iter()
        .position(|&known| known == rate_hz)
        .is_some_and(|i| mask & (1u8 << i) != 0)
}

/// Whether `mask` contains any rate above 48 kHz.
pub fn pcm_rates_have_hires(mask: u8) -> bool {
    PCM_RATES
        .iter()
        .enumerate()
        .any(|(i, &rate)| rate > 48_000 && mask & (1u8 << i) != 0)
}

/// Parses a comma-separated list of rates from [`HIRES_PCM_RATES_DESCRIBE_ATTRIBUTE`].
/// Malformed tokens invalidate the whole attribute and return `0`.
pub fn parse_pcm_rates(text: &str) -> u8 {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let mut mask = 0u8;
    for part in trimmed.split(',') {
        let part = part.trim();
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return 0;
        }
        let Ok(rate) = part.parse::<u32>() else {
            return 0;
        };
        let Some(i) = PCM_RATES.iter().position(|&known| known == rate) else {
            return 0;
        };
        mask |= 1u8 << i;
    }
    mask
}

/// Formats a [`pcm_rates_mask`] bitmask ascending as `48000,96000,192000`.
pub fn format_pcm_rates(mask: u8) -> String {
    let mut out = String::new();
    for (i, &rate) in PCM_RATES.iter().enumerate() {
        if mask & (1u8 << i) != 0 {
            if !out.is_empty() {
                out.push(',');
            }
            let _ = write!(out, "{rate}");
        }
    }
    out
}

/// Highest contiguous rate starting from 48 kHz (capped at [`PCM_MAX_LEGACY_RATE`]) present in
/// `mask`, safe for older Nightjar builds that read [`HIRES_PCM_DESCRIBE_ATTRIBUTE`] as a ceiling.
pub fn legacy_max_pcm_rate(mask: u8) -> u32 {
    let mut best = 48_000;
    for &rate in &[88_200, 96_000, 176_400] {
        if pcm_rates_contains(mask, rate) {
            best = rate;
        } else {
            break;
        }
    }
    best
}

/// Unpack four signed little-endian 24-bit samples from three words into `f32` (`[-1.0, 1.0)`).
/// Keep their sign bit in bit 31 and compensate for the shift in the scale, so even the largest
/// magnitude still has at most 24 significant bits.
pub fn unpack_pcm24(bytes: &[u8], pcm: &mut [f32]) {
    const SCALE: f32 = 1.0 / 2_147_483_648.0;
    let (blocks, tail) = bytes.as_chunks::<12>();
    let (frames, remaining) = pcm.as_chunks_mut::<4>();
    for (block, dst) in blocks.iter().zip(frames) {
        let word = |at| u32::from_le_bytes(block[at..at + 4].try_into().unwrap());
        let (a, b, c) = (word(0), word(4), word(8));
        *dst = [
            a << 8,
            ((a >> 24) | (b << 8)) << 8,
            ((b >> 16) | (c << 16)) << 8,
            c & !0xff,
        ]
        .map(|v| v as i32 as f32 * SCALE);
    }
    for (dst, &[a, b, c]) in remaining.iter_mut().zip(tail.as_chunks::<3>().0) {
        *dst = i32::from_le_bytes([0, a, b, c]) as f32 * SCALE;
    }
}

/// Chunks an AC3 or E-AC3 frame of `len` bytes takes.
pub fn chunks_for(len: usize) -> usize {
    len.div_ceil(CHUNK_BYTES)
}

/// Header of one AC3 or E-AC3 chunk: version, flags (bit 0 first chunk of the frame, bit 1
/// last), and the frame's index, which wraps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChunkHeader {
    pub first: bool,
    pub last: bool,
    pub frame_index: u16,
}

impl ChunkHeader {
    const FIRST: u8 = 1;
    const LAST: u8 = 2;

    pub fn encode(&self) -> [u8; CHUNK_HEADER_BYTES] {
        let flags =
            if self.first { Self::FIRST } else { 0 } | if self.last { Self::LAST } else { 0 };
        let index = self.frame_index.to_le_bytes();
        [VERSION, flags, index[0], index[1]]
    }

    /// Parses the header at the start of a chunk payload; only [`VERSION`]
    /// is read, so another version drops silently instead of being misread
    /// at these offsets (the bytes after the header are the chunk's audio).
    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() < CHUNK_HEADER_BYTES || data[0] != VERSION {
            return None;
        }
        Some(Self {
            first: data[1] & Self::FIRST != 0,
            last: data[1] & Self::LAST != 0,
            frame_index: u16::from_le_bytes([data[2], data[3]]),
        })
    }
}

/// An Opus multistream layout of 12 channels: channel count, streams, coupled streams and
/// the channel mapping, as in `a=x-rl-audio.layout714:12,8,4,0,1,2,3,4,5,6,7,8,9,10,11`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub channels: u8,
    pub streams: u8,
    pub coupled: u8,
    pub mapping: [u8; 12],
}

/// 7.1.4 at [`BITRATE_714`]: Foundation Sunshine's layout (`audio.cpp` `stream_configs`,
/// `map_surround714`), which Moonlight V+ also assumes when a host sends no parameters. Four
/// coupled streams (FL FR, FC LFE, BL BR, SL SR) and the four heights mono, mapped in order.
pub const LAYOUT_714: Layout = Layout {
    channels: 12,
    streams: 8,
    coupled: 4,
    mapping: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
};
/// 7.1.4 at [`BITRATE_714_HQ`]: one mono stream per channel.
pub const LAYOUT_714_HQ: Layout = Layout {
    channels: 12,
    streams: 12,
    coupled: 0,
    mapping: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
};

impl Layout {
    /// Parses the attribute value; anything but 12 channels in a consistent layout is `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut numbers = text.split(',').map(|part| {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse::<u8>().ok()
        });
        let mut next = || numbers.next().flatten();
        let (channels, streams, coupled) = (next()?, next()?, next()?);
        let mut mapping = [0; 12];
        for entry in &mut mapping {
            *entry = next()?;
        }
        if numbers.next().is_some() {
            return None;
        }
        let layout = Self {
            channels,
            streams,
            coupled,
            mapping,
        };
        layout.valid().then_some(layout)
    }

    /// The attribute value [`parse`](Self::parse) reads back.
    pub fn to_attr(&self) -> String {
        let mut out = String::new();
        let numbers = [self.channels, self.streams, self.coupled]
            .into_iter()
            .chain(self.mapping);
        for (index, number) in numbers.enumerate() {
            let separator = if index == 0 { "" } else { "," };
            let _ = write!(out, "{separator}{number}");
        }
        out
    }

    fn valid(&self) -> bool {
        self.channels == CHANNELS_714
            && self.coupled <= self.streams
            && u16::from(self.streams) + u16::from(self.coupled) == u16::from(self.channels)
            && self.mapping.iter().all(|&entry| entry < self.channels)
    }
}

/// The DESCRIBE lines that offer 7.1.4: ours, then Foundation Sunshine's `surround-params`
/// in its comma form (mapping entries reach 11), normal before high quality as
/// moonlight-common-c reads them. Stock clients look up `surround-params=6` or `8` only, so
/// they skip the `12,` lines.
pub fn layout_714_lines() -> Vec<String> {
    let ours = [
        (LAYOUT_714_DESCRIBE_ATTRIBUTE, LAYOUT_714),
        (LAYOUT_714_HQ_DESCRIBE_ATTRIBUTE, LAYOUT_714_HQ),
    ]
    .map(|(attribute, layout)| alloc::format!("a={attribute}:{}\r\n", layout.to_attr()));
    let surround_params = [LAYOUT_714, LAYOUT_714_HQ]
        .map(|layout| alloc::format!("a=fmtp:97 surround-params={}\r\n", layout.to_attr()));
    ours.into_iter().chain(surround_params).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hires_formats_parse_only_what_is_carried() {
        assert_eq!(
            PcmFormat::parse("176400,24"),
            Some(PcmFormat {
                rate_hz: 176_400,
                bits: 24
            })
        );
        assert_eq!(
            PcmFormat::parse(" 44100,16 "),
            Some(PcmFormat {
                rate_hz: 44_100,
                bits: 16
            })
        );
        for format in [PcmFormat::LEGACY, PcmFormat::MAX] {
            assert_eq!(PcmFormat::parse(&format.to_attr()), Some(format));
        }
        assert_eq!(PcmFormat::MAX.to_attr(), "192000,24");
        for text in [
            "",
            "96000",
            "96000,",
            ",24",
            "384000,24",
            "96000,32",
            "96000,8",
            "+96000,24",
            "96000, 24",
            "96000,24,1",
            "32000,16",
            "0,16",
        ] {
            assert_eq!(PcmFormat::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn surround_stops_at_96_khz_51_at_176_4_and_stereo_reaches_192() {
        for rate in PCM_RATES {
            for bits in [PCM_BITS_16, PCM_BITS_24] {
                let format = PcmFormat {
                    rate_hz: rate,
                    bits,
                };
                assert!(format.fits(2), "{format:?}");
                assert_eq!(format.fits(6), rate <= 176_400, "{format:?}");
                assert_eq!(format.fits(8), rate <= 96_000, "{format:?}");
                assert_eq!(format.fits(12), rate <= 96_000, "{format:?}");
                assert!(!format.fits(4) && !format.fits(1), "{format:?}");
            }
        }
        assert!(PcmFormat::MAX.covers(&PcmFormat::LEGACY));
        assert!(!PcmFormat::LEGACY.covers(&PcmFormat::MAX));
        assert!(
            !PcmFormat {
                rate_hz: 384_000,
                bits: 24
            }
            .supported()
        );
    }

    #[test]
    fn hires_packets_stay_within_1200_bytes_and_step_by_frames() {
        let hi = PcmFormat::MAX;
        // v1 (8.3.1 / beta.2): 1200-byte ceiling verbatim.
        assert_eq!(hi.frames_per_packet(2), Some(200));
        assert_eq!(hi.packet_bytes(2), Some(1200));
        assert_eq!(hi.frames_per_packet_for_version(2, 1), Some(200));
        assert_eq!(hi.packet_bytes_for_version(2, 1), Some(1200));
        // v2: 1152-byte ceiling (192 stereo 24-bit frames = 1.000 ms at 192 kHz), fitting 1280 B
        // IPv6 even over Traverse UDP tunnel (+40 B overhead).
        assert_eq!(hi.frames_per_packet_for_version(2, 2), Some(192));
        assert_eq!(hi.packet_bytes_for_version(2, 2), Some(1152));
        // Traverse IPv6: 40 B IPv6 + 8 B UDP + 40 B Traverse + 12 B RTP + 12 B FEC + 1152 + 16 tag/pad = 1280 B.
        assert_eq!(
            40 + 8 + 40 + 12 + 12 + 16 + hi.packet_bytes_for_version(2, 2).unwrap(),
            1280
        );
        let cbc_padded = (hi.packet_bytes_for_version(2, 2).unwrap() / 16 + 1) * 16;
        assert_eq!(40 + 8 + 40 + 12 + 12 + cbc_padded, 1280);
        assert_eq!(hi.frames_per_packet(6), None, "5.1 stops at 176.4 kHz");
        assert_eq!(hi.frames_per_packet(8), None, "7.1 stops at 96 kHz");
        let surround = PcmFormat {
            rate_hz: 96_000,
            bits: 24,
        };
        assert_eq!(surround.frames_per_packet_for_version(8, 1), Some(50));
        assert_eq!(surround.frames_per_packet_for_version(12, 1), Some(33));
        assert_eq!(surround.packet_bytes_for_version(12, 1), Some(33 * 36));
        assert_eq!(surround.frames_per_packet_for_version(8, 2), Some(48));
        assert_eq!(surround.frames_per_packet_for_version(12, 2), Some(32));
        assert_eq!(surround.packet_bytes_for_version(12, 2), Some(32 * 36));
        for version in [1u8, 2u8] {
            let max_payload = hires_pcm_max_payload(version);
            for rate in PCM_RATES {
                for bits in [PCM_BITS_16, PCM_BITS_24] {
                    for channels in [2, 6, 8, 12] {
                        let format = PcmFormat {
                            rate_hz: rate,
                            bits,
                        };
                        if let Some(bytes) = format.packet_bytes_for_version(channels, version) {
                            assert!(bytes <= max_payload, "v{version} {format:?} {channels}");
                            assert!(
                                bytes + usize::from(channels) * format.bytes_per_sample()
                                    > max_payload
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(hi.kbps(2), 9_216);
        assert_eq!(surround.kbps(12), 27_648);
        assert_eq!(PcmFormat::LEGACY.kbps(2), 1_536);
    }

    #[test]
    fn pcm_rates_mask_round_trips_and_caps_legacy_at_first_gap() {
        let all = pcm_rates_mask(&[48_000, 88_200, 96_000, 176_400, 192_000]);
        assert_eq!(format_pcm_rates(all), "48000,88200,96000,176400,192000");
        assert_eq!(parse_pcm_rates("192000,48000,96000"), pcm_rates_mask(&[48_000, 96_000, 192_000]));
        assert_eq!(legacy_max_pcm_rate(all), 176_400);
        let gapped = pcm_rates_mask(&[48_000, 96_000, 192_000]);
        assert_eq!(legacy_max_pcm_rate(gapped), 48_000);
        assert!(pcm_rates_contains(gapped, 96_000));
        assert!(!pcm_rates_contains(gapped, 88_200));
        assert!(pcm_rates_have_hires(gapped));
        assert!(!pcm_rates_have_hires(pcm_rates_mask(&[48_000])));
        for bad in ["", "48000,", "48000,384000", "abc", "-48000"] {
            assert_eq!(parse_pcm_rates(bad), 0, "{bad:?}");
        }
        let mut out = [0.0f32; 5];
        let mut bytes = Vec::new();
        for code in [-8_388_608i32, 8_388_607, -1, 0, 1] {
            bytes.extend_from_slice(&code.to_le_bytes()[..3]);
        }
        unpack_pcm24(&bytes, &mut out);
        assert_eq!(out[0].to_bits(), (-1.0f32).to_bits());
        assert_eq!(out[1].to_bits(), (8_388_607.0f32 / 8_388_608.0).to_bits());
        assert_eq!(out[2].to_bits(), (-1.0f32 / 8_388_608.0).to_bits());
        assert_eq!(out[3].to_bits(), 0.0f32.to_bits());
        assert_eq!(out[4].to_bits(), (1.0f32 / 8_388_608.0).to_bits());
    }

    #[test]
    fn codec_and_layout_bits_are_distinct() {
        let codecs = [CODEC_OPUS, CODEC_PCM, CODEC_AC3, CODEC_EAC3];
        assert_eq!(codecs.iter().fold(0, |all, bit| all | bit), CODECS_ALL);
        assert_eq!(codecs.iter().map(|bit| bit.count_ones()).sum::<u32>(), 4);
        let layouts = [
            LAYOUT_MASK_STEREO,
            LAYOUT_MASK_51,
            LAYOUT_MASK_71,
            LAYOUT_MASK_714,
        ];
        assert_eq!(layouts.iter().fold(0, |all, bit| all | bit), 15);
        assert_eq!(CHANNEL_MASK_714.count_ones(), 12);
    }

    #[test]
    fn codecs_take_their_channel_counts() {
        for channels in [2, 6, 8, 12] {
            assert!(channels_fit(0, channels));
            assert!(channels_fit(CODEC_OPUS, channels));
            assert!(channels_fit(CODEC_PCM, channels));
        }
        assert!(channels_fit(CODEC_AC3, 6) && !channels_fit(CODEC_AC3, 8));
        assert!(channels_fit(CODEC_EAC3, 8) && !channels_fit(CODEC_EAC3, 12));
        assert!(!channels_fit(CODEC_PCM, 4) && !channels_fit(CODEC_PCM | CODEC_AC3, 2));
        for (channels, _) in AC3_BITRATES {
            assert!(channels_fit(CODEC_AC3, *channels));
        }
        for (channels, _) in EAC3_BITRATES {
            assert!(channels_fit(CODEC_EAC3, *channels));
        }
    }

    #[test]
    fn pcm_packets_stay_within_1200_bytes() {
        for (channels, ms, bytes) in [(2, 5, 960), (6, 2, 1152), (8, 1, 768), (12, 1, 1152)] {
            assert_eq!(pcm_packet_ms(channels), Some(ms), "{channels}");
            assert_eq!(pcm_packet_bytes(channels), Some(bytes), "{channels}");
        }
        assert_eq!(pcm_packet_ms(4), None);
        assert_eq!(pcm_packet_bytes(0), None);
    }

    #[test]
    fn chunks_round_trip_and_cover_a_frame() {
        let header = ChunkHeader {
            first: true,
            last: false,
            frame_index: 0x1234,
        };
        assert_eq!(header.encode(), [1, 1, 0x34, 0x12]);
        assert_eq!(ChunkHeader::decode(&header.encode()), Some(header));
        let last = ChunkHeader {
            first: false,
            last: true,
            frame_index: u16::MAX,
        };
        assert_eq!(last.encode(), [1, 2, 0xFF, 0xFF]);
        assert_eq!(
            ChunkHeader::decode(&[1, 3, 0, 0, 9]),
            Some(ChunkHeader {
                first: true,
                last: true,
                frame_index: 0
            })
        );
        assert_eq!(
            ChunkHeader::decode(&[2, 3, 0, 0, 9]),
            None,
            "only the version this decoder parses is read"
        );
        assert_eq!(ChunkHeader::decode(&[0, 1, 0, 0]), None);
        assert_eq!(ChunkHeader::decode(&[1, 1, 0]), None);
        assert_eq!(CHUNK_PAYLOAD_BYTES, 1028);
        for (len, chunks) in [(0, 0), (1, 1), (1024, 1), (1025, 2), (2560, 3), (4096, 4)] {
            assert_eq!(chunks_for(len), chunks, "{len}");
        }
    }

    #[test]
    fn layouts_parse_and_print() {
        assert_eq!(LAYOUT_714.to_attr(), "12,8,4,0,1,2,3,4,5,6,7,8,9,10,11");
        assert_eq!(LAYOUT_714_HQ.to_attr(), "12,12,0,0,1,2,3,4,5,6,7,8,9,10,11");
        for layout in [LAYOUT_714, LAYOUT_714_HQ] {
            assert_eq!(Layout::parse(&layout.to_attr()), Some(layout));
        }
        // The last two are Foundation Sunshine's 7.1.4 DESCRIBE lines, byte for byte.
        assert_eq!(
            layout_714_lines(),
            [
                "a=x-rl-audio.layout714:12,8,4,0,1,2,3,4,5,6,7,8,9,10,11\r\n",
                "a=x-rl-audio.layout714Hq:12,12,0,0,1,2,3,4,5,6,7,8,9,10,11\r\n",
                "a=fmtp:97 surround-params=12,8,4,0,1,2,3,4,5,6,7,8,9,10,11\r\n",
                "a=fmtp:97 surround-params=12,12,0,0,1,2,3,4,5,6,7,8,9,10,11\r\n",
            ]
        );
        for text in [
            "",
            "12,7,5",
            "12,7,5,0,1,10,11,2,3,4,5,6,7,8",
            "12,7,5,0,1,10,11,2,3,4,5,6,7,8,9,0",
            "12,7,6,0,1,10,11,2,3,4,5,6,7,8,9",
            "12,5,7,0,1,10,11,2,3,4,5,6,7,8,9",
            "12,7,5,0,1,10,12,2,3,4,5,6,7,8,9",
            "8,4,4,0,1,4,5,2,3,6,7,0,0,0,0",
            "12,7,5,0,1,10,11,2,3,4,5,6,7,8,+9",
            "12,7,5,0,1,10,11,2,3,4,5,6,7,8, 9",
            "12,7,5,0,1,10,11,2,3,4,5,6,7,8,",
            "12,7,5,0,1,10,11,2,3,4,5,6,7,8,256",
        ] {
            assert_eq!(Layout::parse(text), None, "{text:?}");
        }
    }
}
