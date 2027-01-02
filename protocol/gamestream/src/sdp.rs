//! The stream description the client sends in RTSP ANNOUNCE, built from the
//! [`stream_settings`](crate::stream_settings), which keep their old paths here.
//!
//! Port of Nightjar's `android_sdp.c`, which is moonlight-common-c's `SdpGenerator.c`
//! (874ac954, GPL-3.0, Cameron Gutman and contributors) with Rubylight's PyroWave
//! negotiation, microphone encryption and USB haptics flags. The text matches the C byte for
//! byte for every configuration, including its trailing space before each CRLF.

use std::net::IpAddr;

use rubylight_protocol::fec_report;

pub use crate::stream_settings::{
    AudioConfiguration, CAPABILITY_DIRECT_SUBMIT, CAPABILITY_PULL_RENDERER,
    CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1, CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC,
    CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC, CAPABILITY_SLOW_OPUS_DECODER,
    CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION, COLORSPACE_REC_2020, COLORSPACE_REC_601,
    COLORSPACE_REC_709, COLOR_RANGE_FULL, COLOR_RANGE_LIMITED, ENCFLG_ALL, ENCFLG_AUDIO,
    ENCFLG_NONE, ENCFLG_VIDEO, SCM_AV1_HIGH10_444, SCM_AV1_HIGH8_444, SCM_AV1_MAIN10,
    SCM_AV1_MAIN8, SCM_H264, SCM_H264_HIGH8_444, SCM_HEVC, SCM_HEVC_MAIN10, SCM_HEVC_REXT10_444,
    SCM_HEVC_REXT8_444, SCM_PYROWAVE, SCM_PYROWAVE_444, SCM_PYROWAVE_MAIN10,
    SCM_PYROWAVE_MAIN10_444, StreamConfig, StreamLocation, VIDEO_FORMAT_AV1_HIGH10_444,
    VIDEO_FORMAT_AV1_HIGH8_444, VIDEO_FORMAT_AV1_MAIN10, VIDEO_FORMAT_AV1_MAIN8,
    VIDEO_FORMAT_H264, VIDEO_FORMAT_H264_HIGH8_444, VIDEO_FORMAT_H265, VIDEO_FORMAT_H265_MAIN10,
    VIDEO_FORMAT_H265_REXT10_444, VIDEO_FORMAT_H265_REXT8_444, VIDEO_FORMAT_MASK_10BIT,
    VIDEO_FORMAT_MASK_AV1, VIDEO_FORMAT_MASK_H264, VIDEO_FORMAT_MASK_H265,
    VIDEO_FORMAT_MASK_PYROWAVE, VIDEO_FORMAT_MASK_YUV444, VIDEO_FORMAT_PYROWAVE,
    VIDEO_FORMAT_PYROWAVE_444, VIDEO_FORMAT_PYROWAVE_MAIN10, VIDEO_FORMAT_PYROWAVE_MAIN10_444,
    capability_slices_per_frame, decoder_supports_rfi,
};

/// Sunshine encryption features (`x-ss-general.encryption*`).
pub const SS_ENC_CONTROL_V2: u32 = 0x01;
pub const SS_ENC_VIDEO: u32 = 0x02;
pub const SS_ENC_AUDIO: u32 = 0x04;
pub const SS_ENC_MICROPHONE: u32 = 0x08;

/// Client feature flags (`x-ml-general.featureFlags`).
pub const ML_FF_FEC_STATUS: u32 = 0x01;
pub const ML_FF_SESSION_ID_V1: u32 = 0x02;
pub const ML_FF_HAPTICS_PCM: u32 = 0x04;

/// High-quality surround needs at least this video bitrate (Kbps).
pub const HIGH_AUDIO_BITRATE_THRESHOLD: i32 = 15000;
/// Below this, 10 ms packets save the headers of 5 ms ones, about 70 kbit/s: over 3 % of the
/// stream. They bring no sound earlier or later on a clean link, but a lost one waits 40 ms for
/// its repair instead of 20, so faster streams keep 5 ms (Moonlight changes over at 5000).
pub const LOW_AUDIO_BITRATE_THRESHOLD: i32 = 2000;

/// Encrypted video adds this header to every packet.
const ENC_VIDEO_HEADER_SIZE: i32 = 32;

/// What the description depends on besides the configuration.
#[derive(Clone, Debug)]
pub struct SdpParams<'a> {
    pub config: &'a StreamConfig,
    /// The host's `appversion` quad; a negative last part marks Sunshine and its forks.
    pub app_version: [i32; 4],
    pub address: IpAddr,
    pub video_port: u16,
    pub negotiated_video_format: u32,
    /// Video decoder capabilities after the 4K GameStream RFI rule.
    pub video_capabilities: u32,
    pub encryption_supported: u32,
    pub encryption_requested: u32,
    /// Nonzero when the microphone stream was set up.
    pub mic_port: u16,
    /// Host offered single-PKCS#7 microphone framing on `SETUP streamid=mic`.
    pub mic_single_pkcs7: bool,
    pub high_quality_surround_supported: bool,
    pub pyrowave_records_enabled: bool,
    /// The HDR format asked for (`x-rl-video[0].hdrFormat`, one `rubylight_protocol::hdr` bit);
    /// 0 sends nothing and streams stock HDR. Sent only on a 10-bit (HDR) stream, Dolby Vision
    /// 8.1 and 8.4 only on HEVC and 10.1 only on AV1, HLG on PyroWave only with the host's
    /// PyroWave HLG offer flag, and only when `hdr_formats_offered` has it. A Dolby Vision
    /// stream is limited range, whatever [`StreamConfig::color_range`] says, unless
    /// [`StreamConfig::dolby_vision_full_range`] applies.
    pub hdr_format: u8,
    /// The host's `DescribeInfo::hdr_formats`, its offer flags included.
    pub hdr_formats_offered: u8,
    /// The DESCRIBE answer offered `a=x-rl-video.packed444Hdr10Plus:1`.
    pub packed_hdr10_plus_offered: bool,
    /// The audio codec asked for (`x-rl-audio.codec`, one `audio_ext::CODEC_*` bit); 0 sends
    /// nothing and streams Opus. Sent only when `audio_codecs_offered` has it.
    pub audio_codec: u8,
    /// The host's `DescribeInfo::audio_codecs`.
    pub audio_codecs_offered: u8,
    /// The token of the AC3 or E-AC3 offer to accept with `x-ss-audio-codec-accept`
    /// (`rtsp::dolby_ss::pick`), as the host spelled it; `None` sends nothing.
    pub audio_codec_accept: Option<&'a str>,
    /// `x-ml-video.fecPercentage` ([`fec_report::FecChoice::summary_percentage`]), with
    /// `x-ml-video.fecSummaryVersion:1`, for a host whose FEC control the handshake turned on
    /// (`RtspOutcome::fec_summaries`); `None` sends neither.
    pub video_fec_percentage: Option<i32>,
    /// The DESCRIBE `a=x-rl-max-packet-size` offer: the largest video packet this stream may ask
    /// for, including the 32-byte encryption header. 0 sends stock packets, whatever
    /// [`StreamConfig::packet_size`] says.
    pub max_video_packet: u16,
    /// Opt into negotiated capture-start timestamps (`x-ml-video.captureTiming:1`).
    pub capture_timing: bool,
    /// The DESCRIBE answer's `a=x-rl-control` ids, which decide speaker PCM with the next.
    pub host_control_messages: &'a [u16],
    /// The DESCRIBE answer's `x-ss-general.featureFlags`.
    pub host_feature_flags: u32,
    /// The DESCRIBE answer offered `a=x-rl-video.fecGf16:1`.
    pub fec_gf16_offered: bool,
    /// The DESCRIBE answer offered `a=x-rl-video.wifiKeepAwake:1`.
    pub wifi_keepawake_offered: bool,
    /// The DESCRIBE answer offered `a=x-rl-audio.pcmFormats:<hz>,<bits>` (and redundancy).
    pub hires_pcm_offered: Option<rubylight_protocol::audio_ext::PcmFormat>,
    /// The DESCRIBE answer offered `a=x-rl-audio.pcmVersion:<n>` (`0`/`1` = 1200 B, `2` = 1152 B).
    pub hires_pcm_version_offered: u8,
    /// Exact allowed sample rates from `a=x-rl-audio.pcmRates:...`, `0` when absent.
    pub hires_pcm_rates_offered: u8,
    /// The DESCRIBE answer offered `a=x-rl-cipher:<mask>`.
    pub cipher_mask_offered: u8,
}

/// `asked` when it is exactly one bit of `offered`.
fn one_offered_bit(asked: u8, offered: u8) -> Option<u8> {
    (asked.count_ones() == 1 && asked & offered != 0).then_some(asked)
}

/// The video packet size the ANNOUNCE asks for, including the encryption header: `requested`
/// unchanged at or below stock, else the smaller of `requested` and the stream's offer, rounded
/// down to a multiple of 16. A jumbo request without an offer falls back to stock's 1392.
fn jumbo_packet_size(requested: i32, offered: u16) -> i32 {
    use rubylight_protocol::video_packet::{MAX_VIDEO_PACKET, STOCK_MAX_VIDEO_PACKET};
    const STOCK_PACKET_SIZE: i32 = 1392;
    if requested <= i32::from(STOCK_MAX_VIDEO_PACKET) {
        return requested;
    }
    let offer = if offered == 0 {
        STOCK_PACKET_SIZE
    } else {
        i32::from(offered.min(MAX_VIDEO_PACKET))
    };
    let packet = requested.min(offer);
    packet - packet % 16
}

/// The `x-nv-video[0].packetSize` the ANNOUNCE asks for, in whole datagrams: the jumbo size, less
/// the encrypted video header's 32 bytes when the stream is encrypted. A smaller ask than that
/// header (a hand-written setting, a host's tiny offer) is clamped to it: a negative size would
/// reach the PC as an unsigned field and mean a packet larger than any datagram.
pub fn announced_packet_size(requested: i32, offered: u16, encrypted: bool) -> i32 {
    let whole = jumbo_packet_size(requested, offered);
    if encrypted { (whole - ENC_VIDEO_HEADER_SIZE).max(ENC_VIDEO_HEADER_SIZE) } else { whole }
}

/// The HDR format the description asks for, if the stream can carry it: a 10-bit HEVC or AV1
/// stream, Dolby Vision 8.1 and 8.4 only on HEVC and 10.1 only on AV1, neither on a 4:4:4 stream
/// (the host would drop it and its RPUs); on a 10-bit PyroWave
/// stream only HLG, and only when the host offers
/// [`hdr::PYROWAVE_HLG`](rubylight_protocol::hdr::PYROWAVE_HLG).
fn announced_hdr_format(p: &SdpParams<'_>) -> Option<u8> {
    use rubylight_protocol::hdr;
    let format = p.negotiated_video_format;
    let offered = p.hdr_formats_offered;
    one_offered_bit(p.hdr_format, offered & hdr::ALL).filter(|&bit| {
        format & VIDEO_FORMAT_MASK_10BIT != 0
            && if format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
                bit == hdr::HLG && offered & hdr::PYROWAVE_HLG != 0
            } else {
                format & (VIDEO_FORMAT_MASK_H265 | VIDEO_FORMAT_MASK_AV1) != 0
                    && (bit & hdr::DOLBY_VISION_HEVC == 0 || format & VIDEO_FORMAT_MASK_H265 != 0)
                    && (bit & hdr::DOLBY_VISION_AV1 == 0 || format & VIDEO_FORMAT_MASK_AV1 != 0)
                    && (bit & hdr::DOLBY_VISION == 0 || format & VIDEO_FORMAT_MASK_YUV444 == 0)
            }
    })
}

/// The description and the stream settings it fixes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sdp {
    pub text: String,
    /// SS_ENC_* features turned on (Sunshine hosts).
    pub encryption_enabled: u32,
    pub audio_encryption_enabled: bool,
    /// The video packet size after encryption overhead.
    pub packet_size: i32,
    pub high_quality_surround_enabled: bool,
    pub audio_packet_duration_ms: u8,
    /// The HDR format the description asks for, 0 for none (stock HDR).
    pub hdr_format: u8,
    /// The color range the description asks for: limited with a Dolby Vision format, unless
    /// `dolby_vision_full_range`.
    pub color_range: i32,
    /// The description asks for a full-range Dolby Vision 8.1 stream.
    pub dolby_vision_full_range: bool,
    /// The description asks for HDR10+ in its 10-bit packed 4:4:4 stream.
    pub packed_hdr10_plus: bool,
    /// The description asks for controller speaker PCM (0x5602).
    pub ps_speaker_pcm: bool,
    /// The description selected single-PKCS#7 microphone framing (`x-rl-mic.framing:1`).
    pub mic_single_pkcs7: bool,
    /// The description selected GF(2^16) Leopard-RS video FEC (`x-rl-video[0].fecGf16:1`).
    pub fec_gf16: bool,
    /// The description requested Wi-Fi radio keep-awake (`x-rl-video[0].wifiKeepAwake`), in ms.
    pub wifi_keepawake_ms: u16,
    /// The description selected Hi-Res PCM (`x-rl-audio.pcmFormat`).
    pub audio_pcm_format: Option<rubylight_protocol::audio_ext::PcmFormat>,
    /// Negotiated Hi-Res PCM wire version (`0` when unset, `1` = 1200 B, `2` = 1152 B).
    pub audio_pcm_version: u8,
    /// The effective Rubylight audio codec after Hi-Res fallback checks (`0` for Opus).
    pub audio_codec: u8,
    /// The description opted into loss-gated audio redundancy (`x-rl-audio.redundancy:1`).
    pub audio_redundancy: bool,
    /// The description selected a session cipher (`x-rl-cipher.choice`: 0/1 AES-GCM, 2 ChaCha20).
    pub cipher_choice: u8,
    /// The description opted into AEAD audio and microphone encryption (`x-rl-audio.aead:1`).
    pub audio_aead: bool,
}

/// The URL form of an address: IPv6 in brackets.
pub fn url_safe_address(address: IpAddr) -> String {
    match address {
        IpAddr::V4(v4) => v4.to_string(),
        IpAddr::V6(v6) => format!("[{v6}]"),
    }
}

struct Attributes(String);

impl Attributes {
    fn add(&mut self, name: &str, value: impl std::fmt::Display) {
        self.0.push_str(&format!("a={name}:{value} \r\n"));
    }
}

/// Whether a PyroWave stream's per-frame byte budget approaches Moonlight's GF(2^8) 4-block
/// record-framing ceiling (3000 shards per frame with critical FEC). High-refresh streams
/// (e.g. 4K at 120-240 Hz up to ~3.5-7 Gbps) fit comfortably in GF(2^8) record framing, keeping
/// critical-only FEC, early chunk streaming, and partial-frame recovery; lower-FPS or higher-rate
/// frames that exceed 90% of the GF(2^8) ceiling switch automatically to GF(2^16).
pub(crate) fn pyrowave_needs_gf16(bitrate_kbps: i32, fps: i32, packet_size: i32) -> bool {
    if bitrate_kbps <= 0 {
        return false;
    }
    let fps = u64::from(fps.max(1) as u32);
    let payload_per_packet = u64::from((packet_size.max(17) - 16) as u32);
    let gf8_safe_frame_bytes = payload_per_packet * 3000 * 90 / 100;
    let frame_bytes = u64::from(bitrate_kbps as u32) * 125 / fps;
    frame_bytes > gf8_safe_frame_bytes
}

pub fn generate(p: &SdpParams<'_>) -> Sdp {
    let c = p.config;
    let quad = p.app_version;
    let sunshine = quad[3] < 0;
    let at_least = |a: i32, b: i32, d: i32| {
        quad[0] > a
            || (quad[0] == a && quad[1] > b)
            || (quad[0] == a && quad[1] == b && quad[2] >= d)
    };
    let address = url_safe_address(p.address);
    let format = p.negotiated_video_format;
    let mut a = Attributes(String::new());
    let mut enabled = 0u32;
    let mut audio_encryption = false;
    let ps_speaker_pcm = crate::control::ps_speaker::offer(
        c.ps_speaker_pcm,
        sunshine,
        p.encryption_supported & SS_ENC_CONTROL_V2 != 0,
        p.host_control_messages,
        p.host_feature_flags,
    );

    let mut mic_single_pkcs7 = false;
    if sunshine {
        let flags = ML_FF_FEC_STATUS
            | ML_FF_SESSION_ID_V1
            | if c.haptics_pcm { ML_FF_HAPTICS_PCM } else { 0 }
            | if ps_speaker_pcm { crate::control::ps_speaker::FEATURE } else { 0 };
        a.add("x-ml-general.featureFlags", flags);
        // New-style control encryption is cheap, so it is on whenever supported.
        if p.encryption_supported & SS_ENC_CONTROL_V2 != 0 {
            enabled |= SS_ENC_CONTROL_V2;
        }
        // A host that requests encryption gets it even when the client opted out.
        for (feature, flag) in [(SS_ENC_VIDEO, ENCFLG_VIDEO), (SS_ENC_AUDIO, ENCFLG_AUDIO)] {
            if (p.encryption_supported & feature != 0 && c.encryption_flags & flag != 0)
                || (p.encryption_requested & feature != 0 && c.encryption_flags & flag == 0)
            {
                enabled |= feature;
            }
        }
        // Hosts never take the microphone unencrypted.
        if p.mic_port != 0 && p.encryption_supported & SS_ENC_MICROPHONE != 0 {
            enabled |= SS_ENC_MICROPHONE;
            if p.mic_single_pkcs7 {
                mic_single_pkcs7 = true;
            }
        }
        a.add("x-ss-general.encryptionEnabled", enabled);
        if mic_single_pkcs7 {
            a.add(
                rubylight_protocol::mic::FRAMING_ATTRIBUTE,
                rubylight_protocol::mic::FRAMING_SINGLE_PKCS7,
            );
        }
        a.add(
            "x-ss-video[0].chromaSamplingType",
            u8::from(format & VIDEO_FORMAT_MASK_YUV444 != 0),
        );
    }

    a.add("x-nv-video[0].clientViewportWd", c.width);
    if c.experimental_packed_444 {
        a.add(
            rubylight_protocol::packed444::REQUEST_ATTRIBUTE,
            c.packed444_version,
        );
    }
    a.add("x-nv-video[0].clientViewportHt", c.height);
    a.add("x-nv-video[0].maxFPS", c.fps);
    let video_enabled = enabled & SS_ENC_VIDEO != 0;
    let packet_size = announced_packet_size(c.packet_size, p.max_video_packet, video_enabled);
    a.add("x-nv-video[0].packetSize", packet_size);
    // Foundation Sunshine's client FEC control, where V+'s SdpGenerator.c puts it.
    if let Some(percentage) = p.video_fec_percentage {
        a.add(fec_report::FEC_PERCENTAGE_ATTRIBUTE, percentage);
        a.add(fec_report::FEC_SUMMARY_VERSION_ATTRIBUTE, "1");
    }
    if sunshine && p.capture_timing {
        a.add(rubylight_protocol::capture_latency::ANNOUNCE_ATTRIBUTE, "1");
    }
    a.add("x-nv-video[0].rateControlMode", "4");
    a.add("x-nv-video[0].timeoutLengthMs", "7000");
    a.add("x-nv-video[0].framesWithInvalidRefThreshold", "0");

    // Packed streams also reserve room for encrypted packet headers and keyframe
    // overshoot: the legacy 20% reserve exceeds the wire budget with 20% FEC.
    let remote = c.location == StreamLocation::Remote;
    let video_share = if c.experimental_packed_444 {
        0.70
    } else {
        0.80
    };
    let mut adjusted = (c.bitrate_kbps as f64 * video_share) as i32;
    if remote && adjusted > 500 {
        adjusted -= 500;
    }
    adjusted = adjusted.min(if c.experimental_packed_444 {
        140_000
    } else {
        100_000
    });
    a.add("x-nv-video[0].initialBitrateKbps", adjusted);
    a.add("x-nv-video[0].initialPeakBitrateKbps", adjusted);
    a.add("x-nv-vqos[0].bw.minimumBitrateKbps", adjusted);
    a.add("x-nv-vqos[0].bw.maximumBitrateKbps", adjusted);
    if sunshine {
        a.add("x-ml-video.configuredBitrateKbps", c.bitrate_kbps as u32);
    }
    a.add("x-nv-vqos[0].fec.enable", "1");
    a.add("x-nv-vqos[0].videoQualityScoreUpdateTime", "5000");
    // QoS tags only on a LAN, where they cannot black-hole traffic at an ISP.
    if c.location == StreamLocation::Local {
        a.add("x-nv-vqos[0].qosTrafficType", "5");
        a.add("x-nv-aqos.qosTrafficType", "4");
    } else {
        a.add("x-nv-vqos[0].qosTrafficType", "0");
        a.add("x-nv-aqos.qosTrafficType", "0");
    }

    // Remote input encryption is always on (GFE 3.22+ / Sunshine).
    let mut flags = 0x07 | 0x80;
    if c.encryption_flags & ENCFLG_AUDIO != 0 || enabled & SS_ENC_AUDIO != 0 {
        flags |= 0x20;
        audio_encryption = true;
    }
    a.add("x-nv-general.featureFlags", flags);
    // The encrypted control protocol, which also encrypts input.
    a.add("x-nv-general.useReliableUdp", "13");
    // At least 2 FEC packets even for tiny frames.
    a.add("x-nv-vqos[0].fec.minRequiredFecPackets", "2");
    // BLL-FEC lowers FEC far below the set percentage; GFE then uses the legacy scheme.
    a.add("x-nv-vqos[0].bllFec.enable", "0");
    if at_least(7, 1, 446) && (c.width < 720 || c.height < 540) {
        // GFE 3.26 crashes at very low resolutions unless DRC has a static table.
        a.add("x-nv-vqos[0].drc.enable", "1");
        a.add("x-nv-vqos[0].drc.tableType", "2");
    } else {
        a.add("x-nv-vqos[0].drc.enable", "0");
    }
    // Recovery mode can change the FEC percentage mid-frame.
    a.add("x-nv-general.enableRecoveryMode", "0");

    let hdr_format = announced_hdr_format(p);
    let dolby_vision_full_range = hdr_format == Some(rubylight_protocol::hdr::DV_81)
        && p.hdr_formats_offered & rubylight_protocol::hdr::DV_81_FULL_RANGE != 0
        && c.color_range == COLOR_RANGE_FULL
        && c.dolby_vision_full_range;
    let channels = c.audio.channel_count as i32;
    let slices = match (p.video_capabilities >> 24) as u8 {
        0 => 1,
        n => n,
    };
    a.add("x-nv-video[0].videoEncoderSlicesPerFrame", slices);
    if format & VIDEO_FORMAT_MASK_PYROWAVE != 0 {
        a.add("x-nv-vqos[0].bitStreamFormat", "3");
        if p.pyrowave_records_enabled {
            a.add("x-ss-video[0].pyrowaveFeatures", "1");
            // A host that does not know the key ignores it; one that does needs records for it.
            if c.pyrowave_row_order {
                a.add("x-ss-video[0].pyrowaveRowOrder", "1");
            }
        }
        // The calibrated pace is a PyroWave frame pace, only when known.
        if c.pyrowave_pace_mbps > 0 {
            a.add("x-ss-video[0].pyrowavePaceMbps", c.pyrowave_pace_mbps);
        }
    } else if format & VIDEO_FORMAT_MASK_AV1 != 0 {
        a.add("x-nv-vqos[0].bitStreamFormat", "2");
    } else if format & VIDEO_FORMAT_MASK_H265 != 0 {
        a.add("x-nv-clientSupportHevc", "1");
        a.add("x-nv-vqos[0].bitStreamFormat", "1");
    } else {
        a.add("x-nv-clientSupportHevc", "0");
        a.add("x-nv-vqos[0].bitStreamFormat", "0");
    }
    // This client's own wired-link speed, for every codec so a host can cap its pacing; only
    // when known (0 on Wi-Fi, cellular or an unreadable port).
    if c.pyrowave_link_mbps > 0 {
        a.add("x-ss-video[0].pyrowaveLinkMbps", c.pyrowave_link_mbps);
    }
    // Only ever 1: a wired or unknown route sends nothing, never a 0.
    if c.client_wireless {
        a.add("x-rl-video[0].clientWireless", 1);
    }
    // Granted OS UDP video receive buffer in KiB, for Sunshine/Rubylight hosts to avoid
    // bursting large keyframes past a constrained kernel socket buffer (e.g. 256 KiB on Android TV).
    // Older and third-party hosts ignore unknown attributes; legacy GFE hosts never see x-rl-* lines.
    if sunshine && c.recv_buf_kib > 0 {
        a.add(rubylight_protocol::video_packet::RECV_BUF_KIB_ATTRIBUTE, c.recv_buf_kib);
    }
    // The screen's own rate, never a guess: without it a host goes by the stream's rate.
    if sunshine && c.screen_rate_x100 > 0 {
        a.add(rubylight_protocol::video_packet::SCREEN_RATE_X100_ATTRIBUTE, c.screen_rate_x100);
    }
    // The 3.0 extensions, only when asked for and offered: a host without them never sees
    // the keys.
    if let Some(hdr_format) = hdr_format {
        a.add(rubylight_protocol::hdr::ANNOUNCE_ATTRIBUTE, hdr_format);
    }
    if dolby_vision_full_range {
        a.add(rubylight_protocol::hdr::FULL_RANGE_ANNOUNCE_ATTRIBUTE, 1);
    }
    let packed_hdr10_plus = c.packed_hdr10_plus
        && p.packed_hdr10_plus_offered
        && c.experimental_packed_444
        && format & VIDEO_FORMAT_MASK_10BIT != 0;
    if packed_hdr10_plus {
        a.add(rubylight_protocol::packed444::HDR10_PLUS_ANNOUNCE_ATTRIBUTE, 1);
    }
    let v2_offered =
        p.hires_pcm_version_offered >= rubylight_protocol::audio_ext::HIRES_PCM_SERVERINFO_VERSION;
    let audio_pcm_format = c
        .audio_pcm_format
        .filter(|fmt| {
            p.audio_codec == rubylight_protocol::audio_ext::CODEC_PCM
                && p.hires_pcm_offered.is_some_and(|max| {
                    // Rates above 48 kHz require explicit v2 negotiation (1152 B, Traverse IPv6 safe).
                    if fmt.rate_hz > 48_000 && !v2_offered {
                        return false;
                    }
                    let rate_ok = if p.hires_pcm_rates_offered != 0 {
                        rubylight_protocol::audio_ext::pcm_rates_contains(
                            p.hires_pcm_rates_offered,
                            fmt.rate_hz,
                        )
                    } else if v2_offered {
                        fmt.rate_hz <= max.rate_hz
                    } else {
                        fmt.rate_hz <= 48_000 && fmt.rate_hz <= max.rate_hz
                    };
                    rate_ok && fmt.bits <= max.bits && fmt.fits(channels as u8)
                })
        });
    let audio_pcm_version = if audio_pcm_format.is_some() {
        if v2_offered {
            rubylight_protocol::audio_ext::HIRES_PCM_SERVERINFO_VERSION
        } else {
            rubylight_protocol::audio_ext::HIRES_PCM_SERVERINFO_VERSION_V1
        }
    } else {
        0
    };
    let audio_codec = if c.audio_force_pcm_for_hires
        && p.audio_codec == rubylight_protocol::audio_ext::CODEC_PCM
        && audio_pcm_format.is_none()
    {
        0
    } else {
        p.audio_codec
    };
    let rl_audio_codec = one_offered_bit(audio_codec, p.audio_codecs_offered);
    if let Some(codec) = rl_audio_codec {
        a.add(rubylight_protocol::audio_ext::CODEC_ANNOUNCE_ATTRIBUTE, codec);
    }
    if let Some(token) = p.audio_codec_accept {
        a.add(crate::rtsp::dolby_ss::ACCEPT_ATTRIBUTE, token);
    }
    let dolby_selected = rl_audio_codec.is_some_and(|bit| {
        bit & (rubylight_protocol::audio_ext::CODEC_AC3 | rubylight_protocol::audio_ext::CODEC_EAC3)
            != 0
    }) || p.audio_codec_accept.is_some();
    // 7.4 parity extensions: strictly capability-gated on DESCRIBE offers so stock/older hosts
    // never see them.
    let wants_gf16 = c.fec_gf16
        || (format & VIDEO_FORMAT_MASK_PYROWAVE != 0
            && pyrowave_needs_gf16(c.bitrate_kbps, c.fps, packet_size));
    let fec_gf16 = p.fec_gf16_offered && wants_gf16;
    if fec_gf16 {
        a.add(rubylight_protocol::fec_gf16::ANNOUNCE_ATTRIBUTE, 1);
    }
    let wifi_keepawake_ms = if sunshine && p.wifi_keepawake_offered && c.wifi_keepawake {
        let interval = rubylight_protocol::wifi_keepawake::DEFAULT_INTERVAL_MS;
        a.add(rubylight_protocol::wifi_keepawake::ANNOUNCE_ATTRIBUTE, interval);
        interval
    } else {
        0
    };
    if let Some(fmt) = audio_pcm_format {
        a.add(
            rubylight_protocol::audio_ext::PCM_FORMAT_ANNOUNCE_ATTRIBUTE,
            fmt.to_attr(),
        );
        if audio_pcm_version >= rubylight_protocol::audio_ext::HIRES_PCM_SERVERINFO_VERSION {
            a.add(
                rubylight_protocol::audio_ext::HIRES_PCM_VERSION_ANNOUNCE_ATTRIBUTE,
                audio_pcm_version,
            );
        }
    }
    let audio_redundancy = p.hires_pcm_offered.is_some() && c.audio_redundancy;
    if audio_redundancy {
        a.add(rubylight_protocol::audio_ext::REDUNDANCY_ANNOUNCE_ATTRIBUTE, 1);
    }
    let prefer_chacha = c
        .prefer_chacha20
        .unwrap_or_else(rubylight_wire::aead_media::current_target_prefers_chacha20);
    let cipher_choice = if prefer_chacha
        && p.cipher_mask_offered & rubylight_protocol::session_cipher::MASK_CHACHA20_POLY1305 != 0
        && (enabled & (SS_ENC_CONTROL_V2 | SS_ENC_VIDEO) != 0)
    {
        a.add(
            rubylight_protocol::session_cipher::CHOICE_ANNOUNCE_ATTRIBUTE,
            rubylight_protocol::session_cipher::MASK_CHACHA20_POLY1305,
        );
        rubylight_protocol::session_cipher::MASK_CHACHA20_POLY1305
    } else {
        0
    };
    // Chunked AC3/E-AC3 shares one RTP timestamp across a frame's chunks, which disagrees with
    // Moonlight's 4+2 RS-FEC constant-step header reconstruction; keep it on legacy CBC so
    // FEC-recovered chunks stay valid.
    let chunked_dolby = matches!(
        p.audio_codec,
        rubylight_protocol::audio_ext::CODEC_AC3 | rubylight_protocol::audio_ext::CODEC_EAC3
    ) && p.audio_codec_accept.is_none();
    let audio_aead = c.audio_aead
        && !chunked_dolby
        && p.cipher_mask_offered & rubylight_protocol::session_cipher::MASK_AEAD_AUDIO_MIC != 0
        && (audio_encryption || (p.mic_port != 0 && enabled & SS_ENC_MICROPHONE != 0));
    if audio_aead {
        a.add(
            rubylight_protocol::session_cipher::AUDIO_AEAD_ANNOUNCE_ATTRIBUTE,
            1,
        );
    }
    a.add(
        "x-nv-video[0].dynamicRangeMode",
        u8::from(format & VIDEO_FORMAT_MASK_10BIT != 0),
    );
    // A decoder with RFI takes the codec's maximum reference frames; others get one.
    let references = if decoder_supports_rfi(format, p.video_capabilities) {
        "0"
    } else {
        "1"
    };
    a.add("x-nv-video[0].maxNumReferenceFrames", references);
    a.add(
        "x-nv-video[0].clientRefreshRateX100",
        c.client_refresh_rate_x100,
    );
    a.add("x-nv-audio.surround.numChannels", channels);
    a.add(
        "x-nv-audio.surround.channelMask",
        c.audio.channel_mask as i32,
    );
    a.add("x-nv-audio.surround.enable", u8::from(channels > 2));

    let slow_opus = c.audio_capabilities & CAPABILITY_SLOW_OPUS_DECODER != 0;
    let high_quality = c.bitrate_kbps >= HIGH_AUDIO_BITRATE_THRESHOLD
        && channels > 2
        && p.high_quality_surround_supported
        && !slow_opus
        && !c.standard_surround_opus;
    let wire_audio_quality = if dolby_selected {
        c.dolby_audio_quality
            .unwrap_or(c.bitrate_kbps >= HIGH_AUDIO_BITRATE_THRESHOLD && !slow_opus)
    } else {
        high_quality
    };
    let duration = if high_quality {
        5
    } else if slow_opus
        || (c.audio_capabilities & CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION != 0
            && c.bitrate_kbps < LOW_AUDIO_BITRATE_THRESHOLD)
    {
        10
    } else {
        5
    };
    a.add("x-nv-audio.surround.AudioQuality", u8::from(wire_audio_quality));
    a.add("x-nv-aqos.packetDuration", duration);
    // The host's RPUs describe limited-range video unless full range was asked for above. Host
    // 6.4.1 sends a full-range stream without RPUs, which takes an NVIDIA Shield down
    // (nightjar#193).
    let color_range = if hdr_format
        .is_some_and(|bit| bit & rubylight_protocol::hdr::DOLBY_VISION != 0)
        && !dolby_vision_full_range
    {
        COLOR_RANGE_LIMITED
    } else {
        c.color_range
    };
    a.add(
        "x-nv-video[0].encoderCscMode",
        (c.color_space << 1) | color_range,
    );

    let family = if p.address.is_ipv4() { "IPv4" } else { "IPv6" };
    let video_port = p.video_port;
    let text = format!(
        "v=0\r\no=android 0 14 IN {family} {address}\r\ns=NVIDIA Streaming Client\r\n{}t=0 0\r\nm=video {video_port}  \r\n",
        a.0
    );
    Sdp {
        text,
        encryption_enabled: enabled,
        audio_encryption_enabled: audio_encryption,
        packet_size,
        high_quality_surround_enabled: high_quality,
        audio_packet_duration_ms: duration,
        hdr_format: hdr_format.unwrap_or(0),
        color_range,
        dolby_vision_full_range,
        packed_hdr10_plus,
        ps_speaker_pcm,
        mic_single_pkcs7,
        fec_gf16,
        wifi_keepawake_ms,
        audio_pcm_format,
        audio_pcm_version,
        audio_codec,
        audio_redundancy,
        cipher_choice,
        audio_aead,
    }
}

#[cfg(test)]
mod tests;
