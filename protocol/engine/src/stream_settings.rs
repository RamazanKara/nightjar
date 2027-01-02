//! The settings of a stream: what the client asks for and what both sides agreed on. Nothing
//! here knows how they travel: `sdp` and `rtsp` write and read them in Moonlight's words.
//!
//! [`StreamConfig`], the formats and the capabilities are moonlight-common-c's `Limelight.h`
//! (874ac954, GPL-3.0, Cameron Gutman and contributors), with Rubylight's additions.

use rubylight_protocol::fec_report::FecChoice;

pub const VIDEO_FORMAT_H264: u32 = 0x0001;
pub const VIDEO_FORMAT_H264_HIGH8_444: u32 = 0x0004;
pub const VIDEO_FORMAT_H265: u32 = 0x0100;
pub const VIDEO_FORMAT_H265_MAIN10: u32 = 0x0200;
pub const VIDEO_FORMAT_H265_REXT8_444: u32 = 0x0400;
pub const VIDEO_FORMAT_H265_REXT10_444: u32 = 0x0800;
pub const VIDEO_FORMAT_AV1_MAIN8: u32 = 0x1000;
pub const VIDEO_FORMAT_AV1_MAIN10: u32 = 0x2000;
pub const VIDEO_FORMAT_AV1_HIGH8_444: u32 = 0x4000;
pub const VIDEO_FORMAT_AV1_HIGH10_444: u32 = 0x8000;
pub const VIDEO_FORMAT_PYROWAVE: u32 = 0x01_0000;
pub const VIDEO_FORMAT_PYROWAVE_444: u32 = 0x02_0000;
pub const VIDEO_FORMAT_PYROWAVE_MAIN10: u32 = 0x04_0000;
pub const VIDEO_FORMAT_PYROWAVE_MAIN10_444: u32 = 0x08_0000;
pub const VIDEO_FORMAT_MASK_H264: u32 = 0x000F;
pub const VIDEO_FORMAT_MASK_H265: u32 = 0x0F00;
pub const VIDEO_FORMAT_MASK_AV1: u32 = 0xF000;
pub const VIDEO_FORMAT_MASK_PYROWAVE: u32 = 0x0F_0000;
pub const VIDEO_FORMAT_MASK_10BIT: u32 = 0x0C_AA00;
pub const VIDEO_FORMAT_MASK_YUV444: u32 = 0x0A_CC04;

/// ServerCodecModeSupport bits.
pub const SCM_H264: u32 = 0x0000_0001;
pub const SCM_HEVC: u32 = 0x0000_0100;
pub const SCM_HEVC_MAIN10: u32 = 0x0000_0200;
pub const SCM_AV1_MAIN8: u32 = 0x0001_0000;
pub const SCM_AV1_MAIN10: u32 = 0x0002_0000;
pub const SCM_H264_HIGH8_444: u32 = 0x0004_0000;
pub const SCM_HEVC_REXT8_444: u32 = 0x0008_0000;
pub const SCM_HEVC_REXT10_444: u32 = 0x0010_0000;
pub const SCM_AV1_HIGH8_444: u32 = 0x0020_0000;
pub const SCM_AV1_HIGH10_444: u32 = 0x0040_0000;
pub const SCM_PYROWAVE: u32 = 0x0080_0000;
pub const SCM_PYROWAVE_444: u32 = 0x0100_0000;
pub const SCM_PYROWAVE_MAIN10: u32 = 0x0200_0000;
pub const SCM_PYROWAVE_MAIN10_444: u32 = 0x0400_0000;

/// Streams the client wants encrypted where the host supports it (`encryptionFlags`).
pub const ENCFLG_NONE: u32 = 0;
pub const ENCFLG_AUDIO: u32 = 0x01;
pub const ENCFLG_VIDEO: u32 = 0x02;
pub const ENCFLG_ALL: u32 = 0xFFFF_FFFF;

/// Decoder capabilities; slices per frame go in the top byte.
pub const CAPABILITY_DIRECT_SUBMIT: u32 = 0x1;
pub const CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC: u32 = 0x2;
pub const CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC: u32 = 0x4;
pub const CAPABILITY_SLOW_OPUS_DECODER: u32 = 0x8;
pub const CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION: u32 = 0x10;
pub const CAPABILITY_PULL_RENDERER: u32 = 0x20;
pub const CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1: u32 = 0x40;

pub const fn capability_slices_per_frame(slices: u8) -> u32 {
    (slices as u32) << 24
}

pub const COLORSPACE_REC_601: i32 = 0;
pub const COLORSPACE_REC_709: i32 = 1;
pub const COLORSPACE_REC_2020: i32 = 2;
pub const COLOR_RANGE_LIMITED: i32 = 0;
pub const COLOR_RANGE_FULL: i32 = 1;

/// Channel count and Windows channel mask (MAKE_AUDIO_CONFIGURATION).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AudioConfiguration {
    pub channel_count: u8,
    pub channel_mask: u16,
}

impl AudioConfiguration {
    pub const STEREO: Self = Self {
        channel_count: 2,
        channel_mask: 0x3,
    };
    pub const SURROUND_51: Self = Self {
        channel_count: 6,
        channel_mask: 0x3F,
    };
    pub const SURROUND_71: Self = Self {
        channel_count: 8,
        channel_mask: 0x63F,
    };
    /// Moonlight V+'s `AUDIO_CONFIGURATION_714_SURROUND`, which Foundation Sunshine and
    /// Rubylight hosts stream.
    pub const SURROUND_714: Self = Self {
        channel_count: rubylight_protocol::audio_ext::CHANNELS_714,
        channel_mask: rubylight_protocol::audio_ext::WIRE_CHANNEL_MASK_714,
    };

    /// The `surroundAudioInfo` launch parameter.
    pub fn surround_audio_info(self) -> u32 {
        (self.channel_mask as u32) << 16 | self.channel_count as u32
    }
}

/// Whether the stream crosses the internet; the caller resolves moonlight-common-c's
/// STREAM_CFG_AUTO from the address (private and not NAT64 is local) and caps the packet
/// size for remote streams (1024 for IPv4 and NAT64, 1184 for IPv6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StreamLocation {
    Local,
    Remote,
}

/// The client's stream configuration (moonlight-common-c's STREAM_CONFIGURATION plus the
/// decoder capabilities and Nightjar's per-connection choices).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamConfig {
    pub width: i32,
    pub height: i32,
    pub fps: i32,
    /// Includes FEC; the encoder gets about 80%.
    pub bitrate_kbps: i32,
    /// Maximum video packet size; rounded down to a multiple of 16.
    pub packet_size: i32,
    pub location: StreamLocation,
    pub audio: AudioConfiguration,
    /// VIDEO_FORMAT_* the decoder takes.
    pub supported_video_formats: u32,
    pub experimental_packed_444: bool,
    /// Packed modes verified by the platform's raw-plane renderer and decoder.
    pub packed444_modes: u8,
    /// Selected by the RTSP handshake, independently of the saved preference.
    pub packed444_version: u8,
    /// The display's refresh rate x 100; 0 when unknown.
    pub client_refresh_rate_x100: i32,
    pub color_space: i32,
    pub color_range: i32,
    /// ENCFLG_* streams to encrypt where the host supports it; remote input always is.
    pub encryption_flags: u32,
    /// The `rikey` sent at launch; also the encrypted RTSP key.
    pub remote_input_aes_key: [u8; 16],
    pub remote_input_aes_iv: [u8; 16],
    /// The client's wired link speed toward the host (host pacing, any codec); 0 when unknown or
    /// on Wi-Fi or cellular.
    pub pyrowave_link_mbps: i32,
    /// A loss-free pace found by calibration; 0 when none.
    pub pyrowave_pace_mbps: i32,
    /// The client's route to the host is Wi-Fi or cellular, so a Rubylight host paces for a
    /// wireless link from the first frame. False when wired, unknown or undeterminable.
    pub client_wireless: bool,
    /// Granted OS UDP video receive buffer in KiB (`x-rl-video[0].recvBufKiB`); 0 when unknown.
    pub recv_buf_kib: u32,
    /// The rate x 100 the screen shows this stream at (`x-rl-video[0].screenRateX100`), only
    /// where the platform told it; 0 when unknown. Lossless Scaling on the PC generates no more
    /// frames than that. `client_refresh_rate_x100` can hold the stream's own rate instead.
    pub screen_rate_x100: u32,
    /// CAPABILITY_* of the video decoder, with slices per frame in the top byte.
    pub video_capabilities: u32,
    /// CAPABILITY_* of the audio decoder.
    pub audio_capabilities: u32,
    /// The `audio_ext::CODEC_*` bits besides Opus (PCM, AC3, E-AC3) the audio output can play
    /// for `audio`'s channels, when the user turned passthrough on; 0 streams Opus.
    pub audio_passthrough: u8,
    /// Optional explicit Dolby AC-3 / E-AC-3 quality override (`Some(true)` = HQ, `Some(false)` =
    /// standard) sent in `x-nv-audio.surround.AudioQuality` when Dolby is negotiated (Vibeshine
    /// PR #430). `None` selects HQ when `bitrate_kbps >= HIGH_AUDIO_BITRATE_THRESHOLD` and the
    /// audio decoder is not flagged slow.
    pub dolby_audio_quality: Option<bool>,
    /// Request standard coupled surround Opus (`x-nv-audio.surround.AudioQuality:0`, 4 streams / 2
    /// coupled for 5.1) instead of uncoupled high-quality surround while keeping the 5 ms packet
    /// duration. Used by hardware Opus decoders such as webOS NDL that only accept the standard
    /// 5.1 layout in passthrough.
    pub standard_surround_opus: bool,
    /// Ask for PCM controller haptics (Nightjar's USB DualSense setting).
    pub haptics_pcm: bool,
    /// Ask for Nonary's controller speaker PCM (0x5602) where `control::ps_speaker::offer`
    /// allows it: the app plays a controller speaker.
    pub ps_speaker_pcm: bool,
    /// The user turned the microphone on.
    pub microphone: bool,
    /// The host frames PyroWave records (HostCapabilities PyroWaveRecords).
    pub pyrowave_records_supported: bool,
    /// Ask the host to send PyroWave records in picture row order (`pyrowaveRowOrder`), which a
    /// client that decodes bands as they arrive relies on. Only sent with records.
    pub pyrowave_row_order: bool,
    /// The HDR format to ask a Rubylight 3.0 host for (one `rubylight_protocol::hdr` bit), 0 for
    /// stock HDR. The ANNOUNCE carries it only under `SdpParams::hdr_format`'s rules.
    pub hdr_format: u8,
    /// The platform takes a Dolby Vision 8.1 stream full range. The ANNOUNCE asks for it only
    /// with that format, [`COLOR_RANGE_FULL`] and the host's
    /// [`hdr::DV_81_FULL_RANGE`](rubylight_protocol::hdr::DV_81_FULL_RANGE) offer flag.
    pub dolby_vision_full_range: bool,
    /// This client can apply HDR10+ to the picture it unpacks from a packed 4:4:4 stream. The
    /// ANNOUNCE asks for it only on a 10-bit packed stream whose host offers it.
    pub packed_hdr10_plus: bool,
    /// The video FEC to ask a Foundation Sunshine host for in the ANNOUNCE
    /// (`SdpParams::video_fec_percentage`); Rubylight hosts take it at launch instead.
    pub video_fec: FecChoice,
    /// Opt into GF(2^16) Leopard-RS video FEC when the host offers it (and PyroWave record
    /// framing is not active).
    pub fec_gf16: bool,
    /// Requested Hi-Res PCM format (`x-rl-audio.pcmFormat`) when PCM passthrough is selected;
    /// `None` keeps legacy 48 kHz s16le.
    pub audio_pcm_format: Option<rubylight_protocol::audio_ext::PcmFormat>,
    /// True when `CODEC_PCM` was added to `audio_passthrough` only to carry a requested Hi-Res
    /// `audio_pcm_format` while the player left PCM passthrough off. If the host cannot offer
    /// that exact Hi-Res format, SDP falls back to Opus instead of forcing 48 kHz 16-bit PCM.
    pub audio_force_pcm_for_hires: bool,
    /// Accept loss-gated repeated audio packets (`x-rl-audio.redundancy:1`) when the host offers it.
    pub audio_redundancy: bool,
    /// Preference for ChaCha20-Poly1305 (`None` = auto based on target HW AES support).
    pub prefer_chacha20: Option<bool>,
    /// Opt into authenticated AEAD encryption for audio and microphone packets when offered.
    pub audio_aead: bool,
    /// Opt into host Wi-Fi radio keep-awake gap-fill datagrams when offered on wireless links.
    pub wifi_keepawake: bool,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 60,
            bitrate_kbps: 20000,
            packet_size: 1392,
            location: StreamLocation::Local,
            audio: AudioConfiguration::STEREO,
            supported_video_formats: VIDEO_FORMAT_H264,
            experimental_packed_444: false,
            packed444_modes: 0,
            packed444_version: rubylight_protocol::packed444::VERSION,
            client_refresh_rate_x100: 0,
            color_space: COLORSPACE_REC_709,
            color_range: COLOR_RANGE_LIMITED,
            encryption_flags: ENCFLG_NONE,
            remote_input_aes_key: [0; 16],
            remote_input_aes_iv: [0; 16],
            pyrowave_link_mbps: 0,
            pyrowave_pace_mbps: 0,
            client_wireless: false,
            recv_buf_kib: 0,
            screen_rate_x100: 0,
            video_capabilities: 0,
            audio_capabilities: 0,
            audio_passthrough: 0,
            dolby_audio_quality: None,
            standard_surround_opus: false,
            haptics_pcm: false,
            ps_speaker_pcm: false,
            microphone: false,
            pyrowave_records_supported: false,
            pyrowave_row_order: false,
            hdr_format: 0,
            dolby_vision_full_range: false,
            packed_hdr10_plus: false,
            video_fec: FecChoice::Host,
            fec_gf16: false,
            audio_pcm_format: None,
            audio_force_pcm_for_hires: false,
            audio_redundancy: true,
            prefer_chacha20: None,
            audio_aead: true,
            wifi_keepawake: false,
        }
    }
}

/// Whether the decoder can recover with reference frame invalidation for this format.
pub fn decoder_supports_rfi(format: u32, video_capabilities: u32) -> bool {
    (format & VIDEO_FORMAT_MASK_H264 != 0
        && video_capabilities & CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC != 0)
        || (format & VIDEO_FORMAT_MASK_H265 != 0
            && video_capabilities & CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC != 0)
        || (format & VIDEO_FORMAT_MASK_AV1 != 0
            && video_capabilities & CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1 != 0)
}

/// One Opus multistream layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpusConfig {
    pub sample_rate: u32,
    pub channel_count: u8,
    pub streams: u8,
    pub coupled_streams: u8,
    pub mapping: [u8; MAX_CHANNELS],
}

/// The most channels a layout has: 7.1.4.
pub const MAX_CHANNELS: usize = 12;

/// The microphone after negotiation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MicrophoneState {
    /// Not requested.
    Off,
    NotOffered,
    /// Offered without encryption, or the host refused its SETUP or PLAY.
    Unavailable,
    On,
}

/// What a started stream is, for the apps: what both sides agreed on, whatever protocol they
/// agreed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NegotiatedStream {
    /// The configuration as streamed: packet size rounded to 16 and less encryption
    /// overhead, height even.
    pub config: StreamConfig,
    pub negotiated_video_format: u32,
    /// What the host encrypts: 1 control, 2 video, 4 audio, 8 the microphone.
    pub encryption_enabled: u32,
    /// The control messages the host takes beyond Moonlight's, by their ids.
    pub host_control_messages: Vec<u16>,
    /// The host takes client roaming probes.
    pub host_roaming: bool,
    /// The host takes direct-UDP continuous input.
    pub host_direct_input: bool,
    /// The stream takes pen barrel roll; send it only with `Feature::PenBarrelRoll` too.
    pub host_pen_barrel_roll: bool,
    /// The host takes pen and touch events, not only a mouse.
    pub host_pen_touch: bool,
    pub microphone: MicrophoneState,
    /// The `audio_ext::CODEC_*` bit the stream carries; 0 for stock Opus.
    pub audio_codec: u8,
    /// The AC3 or E-AC3 frames of `audio_codec` come unchunked, one whole frame per datagram.
    pub audio_unchunked: bool,
    /// The Hi-Res PCM format, or `None` for legacy 48 kHz s16le.
    pub audio_pcm_format: Option<rubylight_protocol::audio_ext::PcmFormat>,
    /// Negotiated Hi-Res PCM wire version (`0` unset, `1` = 1200 B, `2` = 1152 B).
    pub audio_pcm_version: u8,
    /// The packed 4:4:4 modes the host offered (`packed444::mode_bit`), 0 without.
    pub host_packed444_modes: u8,
    /// PyroWave frames carry their records' sizes, so decoding can begin before a frame is whole.
    pub pyrowave_records_enabled: bool,
    /// The packed 4:4:4 stream carries HDR10+.
    pub packed_hdr10_plus: bool,
    /// Video frames carry the time their capture started.
    pub capture_timing: bool,
    /// GF(2^16) Leopard-RS video FEC is on.
    pub fec_gf16: bool,
    /// The Wi-Fi radio keep-awake interval in ms, 0 when off.
    pub wifi_keepawake_ms: u16,
}
