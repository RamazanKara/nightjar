//! Socket-free RTSP handshake state machine (OPTIONS, DESCRIBE, SETUP, ANNOUNCE, PLAY).

use std::net::IpAddr;

use super::describe::{parse_opus_configs, DescribeInfo, OpusConfigs};
use super::message::{self, parse_response, RtspRequest, RtspResponse};
use super::transport::RtspCipher;
use super::{
    parse_app_version, ping_payload, rtsp_port_from_session_url, transport_port, url_address,
    HandshakeParams, MicrophoneState, RtspError, RtspOutcome,
};
use crate::sdp;

const DEFAULT_AUDIO_PORT: u16 = 48000;
const DEFAULT_VIDEO_PORT: u16 = 47998;
const DEFAULT_CONTROL_PORT: u16 = 47999;
const DEFAULT_MIC_PORT: u16 = 48001;
const CONTROL_STREAM_ID: &str = "streamid=control/13/0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Options,
    Describe,
    SetupAudio,
    SetupVideo,
    SetupControl,
    SetupMic,
    Announce,
    Play,
    Done,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Stage::Options => "OPTIONS",
            Stage::Describe => "DESCRIBE",
            Stage::SetupAudio => "SETUP streamid=audio",
            Stage::SetupVideo => "SETUP streamid=video",
            Stage::SetupControl => "SETUP streamid=control",
            Stage::SetupMic => "SETUP streamid=mic",
            Stage::Announce => "ANNOUNCE",
            Stage::Play => "PLAY",
            Stage::Done => "done",
        }
    }
}

/// The socket-free handshake. Alternate [`Handshake::next_requests`] and
/// [`Handshake::handle_responses`], one TCP connection per request read to EOF, then call
/// [`Handshake::finish`]. [`Handshake::next_request`] and [`Handshake::handle_response`] do the
/// same one request at a time, with any host.
pub struct Handshake {
    address: IpAddr,
    rtsp_port: u16,
    url_address: String,
    target_url: String,
    sequence: u32,
    /// The CSeq the answer handled next must carry.
    expected_cseq: i32,
    cipher: Option<RtspCipher>,
    stage: Stage,
    awaiting: bool,
    /// How many requests [`Self::next_requests`] handed out that are not answered yet.
    together: usize,
    server_codec_mode_support: u32,
    mic_wanted: bool,
    mic_offered_port: u16,
    has_session: bool,
    describe: Option<DescribeInfo>,
    /// The `x-ss-audio` Dolby codec the ANNOUNCE accepted, which its reply must confirm.
    ss_accept: Option<super::dolby_ss::Accept>,
    rubylight: bool,
    options_cseq: Option<Option<i32>>,
    describe_cseq: Option<i32>,
    pub(super) out: RtspOutcome,
}

impl Handshake {
    pub fn new(params: HandshakeParams) -> Result<Self, RtspError> {
        let mut config = params.config;
        let quad = parse_app_version(&params.app_version);
        let at_least_3_22 = quad[0] > 7
            || (quad[0] == 7 && quad[1] > 1)
            || (quad[0] == 7 && quad[1] == 1 && quad[2] >= 431);
        if !at_least_3_22 {
            return Err(RtspError::Unsupported(
                "GeForce Experience before 3.22 is not supported".into(),
            ));
        }
        if params.server_codec_mode_support == 0 {
            return Err(RtspError::InvalidConfig(
                "ServerCodecModeSupport must be set".into(),
            ));
        }
        let channels = config.audio.channel_count;
        if !(1..=8).contains(&channels)
            && channels != rubylight_protocol::audio_ext::CHANNELS_714
        {
            return Err(RtspError::InvalidConfig(
                "invalid audio configuration".into(),
            ));
        }
        // FEC works in 16-byte blocks; NVENC fails on odd heights.
        config.packet_size -= config.packet_size % 16;
        if config.packet_size <= 0 {
            return Err(RtspError::InvalidConfig("invalid packet size".into()));
        }
        if config.experimental_packed_444 {
            if rubylight_protocol::packed444::Geometry::new(
                config.width as u32,
                config.height as u32,
            )
            .is_none()
            {
                return Err(RtspError::InvalidConfig(
                    "invalid packed 4:4:4 display geometry".into(),
                ));
            }
        } else {
            config.height &= !1;
        }
        let sunshine = quad[3] < 0;
        let mut video_capabilities = config.video_capabilities;
        if config.width == 3840 && config.height == 2160 && !sunshine {
            // GFE's RFI leaves artifacts at 4K.
            video_capabilities &= !sdp::CAPABILITY_REFERENCE_FRAME_INVALIDATION_AVC;
        }
        let rtsp_port = rtsp_port_from_session_url(params.rtsp_session_url.as_deref());
        let session_url = params.rtsp_session_url.as_deref();
        // GFE gives low-quality stereo only to clients it thinks are remote, so the target is
        // faked as 0.0.0.0 unless high-quality audio is wanted.
        let high_quality_audio = config.bitrate_kbps >= sdp::HIGH_AUDIO_BITRATE_THRESHOLD
            && config.audio_capabilities & sdp::CAPABILITY_SLOW_OPUS_DECODER == 0
            && !(channels > 2 && config.standard_surround_opus)
            && (config.location != sdp::StreamLocation::Remote || channels <= 2);
        let (url_address, target_url) = match (
            high_quality_audio,
            session_url.and_then(|u| url_address(u).map(|a| (a, u))),
        ) {
            (true, Some((address, url))) => (address, url.to_owned()),
            (true, None) => {
                let address = sdp::url_safe_address(params.address);
                let url = format!("rtsp://{address}:{rtsp_port}");
                (address, url)
            }
            (false, _) => ("0.0.0.0".to_owned(), format!("rtsp://0.0.0.0:{rtsp_port}")),
        };
        let encrypted = session_url.is_some_and(|u| u.contains("rtspenc://"));
        let cipher = encrypted.then(|| RtspCipher::new(&config.remote_input_aes_key));
        let mic = if config.microphone {
            MicrophoneState::NotOffered
        } else {
            MicrophoneState::Off
        };
        Ok(Self {
            address: params.address,
            rtsp_port,
            url_address,
            target_url,
            sequence: 1,
            expected_cseq: 0,
            cipher,
            stage: Stage::Options,
            awaiting: false,
            together: 0,
            server_codec_mode_support: params.server_codec_mode_support,
            mic_wanted: false,
            mic_offered_port: 0,
            has_session: false,
            describe: None,
            ss_accept: None,
            rubylight: false,
            options_cseq: None,
            describe_cseq: None,
            out: RtspOutcome {
                config,
                app_version: quad,
                session_id: String::new(),
                negotiated_video_format: 0,
                video_capabilities,
                host_reference_frame_invalidation: false,
                sunshine_feature_flags: 0,
                encryption_supported: 0,
                encryption_requested: 0,
                encryption_enabled: 0,
                audio_encryption_enabled: false,
                host_control_messages: Vec::new(),
                host_roaming: false,
                host_direct_input: false,
                progress_ping: false,
                host_pen_barrel_roll: false,
                ps_speaker_pcm: false,
                microphone: mic,
                opus: OpusConfigs::default(),
                high_quality_surround_enabled: false,
                audio_packet_duration_ms: 5,
                audio_codec: 0,
                audio_unchunked: false,
                audio_quality_confirmed: None,
                pyrowave_records_enabled: false,
                audio_port: 0,
                video_port: 0,
                control_port: 0,
                mic_port: 0,
                mic_single_pkcs7: false,
                audio_ping_payload: None,
                video_ping_payload: None,
                control_connect_data: 0,
                sdp: String::new(),
                host_packed444_modes: 0,
                host_dolby: 0,
                hdr_format: 0,
                dolby_vision_full_range: false,
                packed_hdr10_plus: false,
                fec_summaries: false,
                capture_timing: false,
                fec_gf16: false,
                wifi_keepawake_ms: 0,
                audio_pcm_format: None,
                audio_pcm_version: 0,
                audio_redundancy: false,
                cipher_choice: 0,
                audio_aead: false,
            },
        })
    }

    pub fn rtsp_port(&self) -> u16 {
        self.rtsp_port
    }

    pub fn encrypted(&self) -> bool {
        self.cipher.is_some()
    }

    /// The audio port once SETUP audio succeeded; the audio stream may start pinging then.
    pub fn audio_port(&self) -> Option<u16> {
        (self.out.audio_port != 0).then_some(self.out.audio_port)
    }

    /// The audio ping payload from SETUP audio, for pings sent before the handshake ends.
    pub fn audio_ping_payload(&self) -> Option<[u8; 16]> {
        self.out.audio_ping_payload
    }

    fn quad(&self) -> [i32; 4] {
        self.out.app_version
    }

    fn request(&mut self, method: &str, target: &str) -> RtspRequest {
        let mut request = RtspRequest::new(method, target);
        request
            .option("CSeq", &self.sequence.to_string())
            .option("X-GS-ClientVersion", "14")
            .option("Host", &self.url_address);
        self.expected_cseq = self.sequence as i32;
        self.sequence += 1;
        request
    }

    fn setup(&mut self, target: &str) -> RtspRequest {
        let session = self.out.session_id.clone();
        let has_session = self.has_session;
        let mut request = self.request("SETUP", target);
        if has_session {
            request.option("Session", &session);
        }
        request
            .option("Transport", "unicast;X-GS-ClientPort=50000-50001")
            .option("If-Modified-Since", "Thu, 01 Jan 1970 00:00:00 GMT");
        request
    }

    fn play(&mut self, target: &str) -> RtspRequest {
        let session = self.out.session_id.clone();
        let mut request = self.request("PLAY", target);
        request.option("Session", &session);
        request
    }

    /// The plain request for the current stage, or None when the handshake is complete.
    pub fn next_plain_request(&mut self) -> Result<Option<RtspRequest>, RtspError> {
        if self.awaiting {
            return Err(RtspError::InvalidConfig(
                "previous RTSP response not handled".into(),
            ));
        }
        let request = match self.stage {
            Stage::Done => return Ok(None),
            Stage::Options => {
                let target = self.target_url.clone();
                self.request("OPTIONS", &target)
            }
            Stage::Describe => {
                let target = self.target_url.clone();
                let mut request = self.request("DESCRIBE", &target);
                request
                    .option("Accept", "application/sdp")
                    .option("If-Modified-Since", "Thu, 01 Jan 1970 00:00:00 GMT");
                request
            }
            Stage::SetupAudio => self.setup("streamid=audio/0/0"),
            Stage::SetupVideo => self.setup("streamid=video/0/0"),
            Stage::SetupControl => self.setup(CONTROL_STREAM_ID),
            Stage::SetupMic => self.setup("streamid=mic/0/0"),
            Stage::Announce => {
                let sdp = self.generate_sdp();
                let session = self.out.session_id.clone();
                let mut request = self.request("ANNOUNCE", CONTROL_STREAM_ID);
                request
                    .option("Session", &session)
                    .option("Content-type", "application/sdp")
                    .option("Content-length", &sdp.len().to_string());
                request.payload = sdp.into_bytes();
                request
            }
            Stage::Play => self.play("/"),
        };
        self.awaiting = true;
        Ok(Some(request))
    }

    /// The wire bytes for the current stage (encrypted when the session URL is rtspenc://).
    pub fn next_request(&mut self) -> Result<Option<Vec<u8>>, RtspError> {
        let Some(request) = self.next_plain_request()? else {
            return Ok(None);
        };
        let plain = request.serialize();
        match &mut self.cipher {
            Some(cipher) => cipher.seal(&plain).map(Some),
            None => Ok(Some(plain)),
        }
    }

    /// On a parallel host, a standalone microphone SETUP can open the ANNOUNCE
    /// socket early, and ANNOUNCE can open PLAY. Never add a socket to a SETUP batch.
    pub(crate) fn prepare_next(&self) -> bool {
        matches!(self.stage, Stage::SetupMic | Stage::Announce)
            && self.describe.as_ref().is_some_and(|d| d.parallel_setup)
    }

    /// The wire bytes of the requests to send now, each on its own connection: every SETUP at once
    /// to a host that takes them together, else one. Empty when the handshake is complete.
    pub fn next_requests(&mut self) -> Result<Vec<Vec<u8>>, RtspError> {
        let parallel = self.stage == Stage::SetupAudio
            && self.describe.as_ref().is_some_and(|d| d.parallel_setup);
        if !parallel {
            let request = self.next_request()?;
            self.together = usize::from(request.is_some());
            return Ok(request.into_iter().collect());
        }
        let first_cseq = self.sequence as i32;
        let mut stages = vec![Stage::SetupAudio, Stage::SetupVideo, Stage::SetupControl];
        if self.after_setup() == Stage::SetupMic {
            stages.push(Stage::SetupMic);
        }
        let mut requests = Vec::with_capacity(stages.len());
        for stage in stages {
            self.stage = stage;
            self.awaiting = false;
            requests.extend(self.next_request()?);
        }
        // The answers are handled from the first stage on, in this order.
        self.stage = Stage::SetupAudio;
        self.expected_cseq = first_cseq;
        self.together = requests.len();
        Ok(requests)
    }

    /// Handles the whole answers to [`Self::next_requests`], in the order of the requests.
    pub fn handle_responses(&mut self, raw: &[Vec<u8>]) -> Result<(), RtspError> {
        if raw.is_empty() || raw.len() != std::mem::take(&mut self.together) {
            return Err(RtspError::InvalidConfig(
                "RTSP responses do not match the requests".into(),
            ));
        }
        if let [only] = raw {
            return self.handle_response(only);
        }
        if raw.iter().any(Vec::is_empty) {
            return Err(RtspError::Malformed(
                "SETUP: the host closed without a response".into(),
            ));
        }
        let plain = match &mut self.cipher {
            Some(cipher) => cipher.open_together(raw)?,
            None => raw.to_vec(),
        };
        let first_cseq = self.expected_cseq;
        for (index, plain) in plain.iter().enumerate() {
            self.expected_cseq = first_cseq + index as i32;
            self.handle_plain_response(&parse_response(plain)?)?;
        }
        Ok(())
    }

    fn generate_sdp(&mut self) -> String {
        let describe = self
            .describe
            .clone()
            .unwrap_or_else(|| DescribeInfo::parse(""));
        let audio_codec = crate::audio::passthrough::pick_codec(
            self.out.config.audio_passthrough,
            describe.audio_codecs,
            self.out.config.audio.channel_count,
        );
        self.out.host_dolby =
            super::dolby_ss::offered(&describe, self.out.config.audio.channel_count);
        // Without Rubylight's own codec, the `x-ss-audio` dialect's Dolby offer.
        self.ss_accept = super::dolby_ss::pick(
            describe.ss_audio_offer.as_ref().filter(|_| audio_codec == 0),
            self.out.config.audio_passthrough,
            self.out.config.audio.channel_count,
        );
        let sdp = sdp::generate(&sdp::SdpParams {
            config: &self.out.config,
            app_version: self.quad(),
            address: self.address,
            video_port: self.out.video_port,
            negotiated_video_format: self.out.negotiated_video_format,
            video_capabilities: self.out.video_capabilities,
            encryption_supported: describe.encryption_supported,
            encryption_requested: describe.encryption_requested,
            mic_port: self.out.mic_port,
            mic_single_pkcs7: self.out.mic_single_pkcs7,
            high_quality_surround_supported: self.out.opus.high_quality.is_some(),
            pyrowave_records_enabled: self.out.pyrowave_records_enabled,
            hdr_format: self.out.config.hdr_format,
            hdr_formats_offered: describe.hdr_formats,
            packed_hdr10_plus_offered: describe.packed_hdr10_plus,
            audio_codec,
            audio_codecs_offered: describe.audio_codecs,
            audio_codec_accept: self.ss_accept.as_ref().map(|accept| accept.token.as_str()),
            video_fec_percentage: self
                .out
                .fec_summaries
                .then(|| self.out.config.video_fec.summary_percentage()),
            max_video_packet: describe.max_video_packet,
            capture_timing: self.out.capture_timing,
            host_control_messages: &describe.control_messages,
            host_feature_flags: describe.sunshine_feature_flags,
            fec_gf16_offered: describe.fec_gf16,
            wifi_keepawake_offered: describe.wifi_keepawake,
            hires_pcm_offered: describe.hires_pcm,
            hires_pcm_version_offered: describe.hires_pcm_version,
            hires_pcm_rates_offered: describe.hires_pcm_rates,
            cipher_mask_offered: describe.cipher_mask,
        });
        self.out.ps_speaker_pcm = sdp.ps_speaker_pcm;
        self.out.mic_single_pkcs7 = sdp.mic_single_pkcs7;
        self.out.audio_codec = sdp.audio_codec;
        self.out.encryption_enabled = sdp.encryption_enabled;
        self.out.audio_encryption_enabled = sdp.audio_encryption_enabled;
        self.out.config.packet_size = sdp.packet_size;
        self.out.high_quality_surround_enabled = sdp.high_quality_surround_enabled;
        self.out.audio_packet_duration_ms = sdp.audio_packet_duration_ms;
        self.out.hdr_format = sdp.hdr_format;
        self.out.dolby_vision_full_range = sdp.dolby_vision_full_range;
        self.out.packed_hdr10_plus = sdp.packed_hdr10_plus;
        self.out.config.color_range = sdp.color_range;
        self.out.fec_gf16 = sdp.fec_gf16;
        self.out.wifi_keepawake_ms = sdp.wifi_keepawake_ms;
        self.out.audio_pcm_format = sdp.audio_pcm_format;
        self.out.audio_pcm_version = sdp.audio_pcm_version;
        self.out.audio_redundancy = sdp.audio_redundancy;
        self.out.cipher_choice = sdp.cipher_choice;
        self.out.audio_aead = sdp.audio_aead;
        self.out.sdp = sdp.text.clone();
        sdp.text
    }

    /// Handles the whole response to the last request (decrypting it when needed).
    pub fn handle_response(&mut self, raw: &[u8]) -> Result<(), RtspError> {
        if !self.awaiting {
            return Err(RtspError::InvalidConfig(
                "no RTSP request outstanding".into(),
            ));
        }
        if raw.is_empty() {
            return Err(RtspError::Malformed(format!(
                "{}: the host closed without a response",
                self.stage.name()
            )));
        }
        let plain = match &mut self.cipher {
            Some(cipher) => cipher.open(raw)?,
            None => raw.to_vec(),
        };
        let response = parse_response(&plain)?;
        if self.rubylight
            && self.cipher.is_some()
            && response.sequence() != Some(self.expected_cseq)
        {
            return Err(RtspError::Malformed(format!(
                "{}: RTSP CSeq mismatch",
                self.stage.name()
            )));
        }
        self.handle_plain_response(&response)
    }

    /// Handles a parsed response to the last request.
    pub fn handle_plain_response(&mut self, response: &RtspResponse) -> Result<(), RtspError> {
        self.awaiting = false;
        let expected_seq = self.expected_cseq;
        if self.stage == Stage::Options {
            self.options_cseq = Some(response.sequence());
        } else if self.stage == Stage::Describe {
            self.describe_cseq = response.sequence();
        }
        if self.rubylight {
            match response.sequence() {
                Some(cseq) if cseq == expected_seq => {}
                Some(cseq) => {
                    return Err(RtspError::Malformed(format!(
                        "{}: unexpected RTSP CSeq {cseq} (expected {expected_seq})",
                        self.stage.name()
                    )));
                }
                None => {
                    return Err(RtspError::Malformed(format!(
                        "{}: missing RTSP CSeq (expected {expected_seq})",
                        self.stage.name()
                    )));
                }
            }
        }
        let stage = self.stage;
        let ok = response.status_code == 200;
        let failed = || RtspError::Status {
            request: stage.name(),
            code: response.status_code,
            reason: response
                .payload
                .as_ref()
                .and_then(|p| std::str::from_utf8(p).ok())
                .filter(|p| !p.is_empty())
                .unwrap_or(&response.status_text)
                .chars()
                .take(1024)
                .collect(),
        };
        self.stage = match stage {
            Stage::Done => {
                return Err(RtspError::InvalidConfig(
                    "handshake already complete".into(),
                ))
            }
            Stage::Options => {
                if !ok {
                    return Err(failed());
                }
                Stage::Describe
            }
            Stage::Describe => {
                if !ok {
                    return Err(failed());
                }
                let text = response
                    .payload_text()
                    .ok_or_else(|| RtspError::Malformed("DESCRIBE has no content".into()))?;
                self.handle_describe(&text, response)?
            }
            Stage::SetupAudio => {
                if !ok {
                    return Err(failed());
                }
                self.out.audio_port = transport_port(response).unwrap_or(DEFAULT_AUDIO_PORT);
                self.out.audio_ping_payload = ping_payload(response);
                let session = response.option("Session").ok_or_else(|| {
                    RtspError::Malformed("SETUP streamid=audio has no session".into())
                })?;
                // Only the first token: "DEADBEEFCAFE;timeout = 90".
                let token = session.split(';').next().unwrap_or_default();
                if token.is_empty() {
                    return Err(RtspError::Malformed(
                        "SETUP streamid=audio has a malformed session".into(),
                    ));
                }
                self.out.session_id = token.to_owned();
                self.has_session = true;
                Stage::SetupVideo
            }
            Stage::SetupVideo => {
                if !ok {
                    return Err(failed());
                }
                self.out.video_ping_payload = ping_payload(response);
                self.out.video_port = transport_port(response).unwrap_or(DEFAULT_VIDEO_PORT);
                Stage::SetupControl
            }
            Stage::SetupControl => {
                if !ok {
                    return Err(failed());
                }
                self.out.control_connect_data = response
                    .option("X-SS-Connect-Data")
                    .map_or(0, |d| message::strtol(d, 0).0 as u32);
                self.out.control_port = transport_port(response).unwrap_or(DEFAULT_CONTROL_PORT);
                self.after_setup()
            }
            Stage::SetupMic => {
                if ok {
                    self.out.mic_port =
                        transport_port(response).unwrap_or(if self.mic_offered_port != 0 {
                            self.mic_offered_port
                        } else {
                            DEFAULT_MIC_PORT
                        });
                    self.out.mic_single_pkcs7 = response
                        .option(rubylight_protocol::mic::FRAMING_HEADER)
                        .is_some_and(rubylight_protocol::mic::offers_single_pkcs7);
                    self.out.microphone = MicrophoneState::On;
                } else {
                    // A host that refuses costs only the microphone.
                    self.out.mic_single_pkcs7 = false;
                    self.out.microphone = MicrophoneState::Unavailable;
                }
                Stage::Announce
            }
            Stage::Announce => {
                if !ok {
                    let error = failed();
                    // Rubylight answers 400 naming packed 4:4:4 in each of its ANNOUNCE refusals of
                    // it (disabled, a mode that failed its probe, a geometry its encoder cannot take).
                    if let RtspError::Status { code, reason, .. } = &error
                        && self.out.config.experimental_packed_444
                        && *code == 400
                        && reason.to_ascii_lowercase().contains("packed")
                    {
                        return Err(RtspError::PackedRefused(format!(
                            "host refused packed 4:4:4 at ANNOUNCE: {code} {reason}"
                        )));
                    }
                    return Err(error);
                }
                // Dolby only once the host confirms the codec accepted; else Opus.
                if let Some(accept) = &self.ss_accept {
                    self.out.audio_codec = super::dolby_ss::confirm(accept, response)?;
                    self.out.audio_unchunked = self.out.audio_codec != 0;
                }
                if self.out.audio_codec
                    & (rubylight_protocol::audio_ext::CODEC_AC3
                        | rubylight_protocol::audio_ext::CODEC_EAC3)
                    != 0
                {
                    self.out.audio_quality_confirmed =
                        super::dolby_ss::confirm_audio_quality(response);
                }
                Stage::Play
            }
            Stage::Play => {
                if !ok {
                    return Err(failed());
                }
                Stage::Done
            }
        };
        Ok(())
    }

    fn after_setup(&self) -> Stage {
        if self.mic_wanted {
            Stage::SetupMic
        } else {
            Stage::Announce
        }
    }

    fn handle_describe(&mut self, text: &str, response: &RtspResponse) -> Result<Stage, RtspError> {
        let info = DescribeInfo::parse(text);
        let rubylight = !info.control_messages.is_empty()
            || info.roaming
            || text.lines().any(|line| {
                line.trim_end_matches('\r').starts_with("a=x-rl-")
            });
        if rubylight {
            if self.options_cseq != Some(Some(1)) {
                return Err(RtspError::Malformed(format!(
                    "{}: unexpected or missing RTSP CSeq",
                    Stage::Options.name()
                )));
            }
            if self.describe_cseq != Some(2) {
                return Err(RtspError::Malformed(format!(
                    "{}: unexpected or missing RTSP CSeq",
                    Stage::Describe.name()
                )));
            }
            if let Some(cipher) = &mut self.cipher {
                cipher.enable_strict()?;
            }
            self.rubylight = true;
        }
        let config = self.out.config.clone();
        let format = if config.experimental_packed_444 {
            info.select_packed_format(&config)?
        } else {
            info.select_video_format(
                config.supported_video_formats,
                self.server_codec_mode_support,
            )
        };
        let pyrowave = format & sdp::VIDEO_FORMAT_MASK_PYROWAVE != 0;
        // DESCRIBE can withdraw a PyroWave offer made in serverinfo.
        if !pyrowave && config.supported_video_formats & sdp::VIDEO_FORMAT_MASK_PYROWAVE != 0 {
            self.out.config.bitrate_kbps = nightjar_policy::bitrate::pyrowave_fallback_kbps(
                config.bitrate_kbps.max(0) as u32,
                config.width as u32,
                config.height as u32,
                config.fps as u32,
            ) as i32;
        }
        if config.experimental_packed_444 {
            self.out.config.packed444_version = info.packed_version(format);
        }
        self.out.host_packed444_modes = info.packed444_modes;
        self.out.pyrowave_records_enabled = pyrowave && config.pyrowave_records_supported;
        if pyrowave {
            self.out.video_capabilities &= !sdp::CAPABILITY_DIRECT_SUBMIT;
        }
        self.out.negotiated_video_format = format;
        self.out.host_reference_frame_invalidation = info.reference_frame_invalidation;
        self.out.sunshine_feature_flags = info.sunshine_feature_flags;
        self.out.encryption_supported = info.encryption_supported;
        self.out.encryption_requested = info.encryption_requested;
        self.out.encryption_enabled = 0;
        self.out.host_control_messages = info.control_messages.clone();
        self.out.host_roaming = info.roaming;
        self.out.host_direct_input = info.direct_input;
        self.out.progress_ping = config.client_wireless
            && !pyrowave
            && text
                .lines()
                .any(|line| line == rubylight_protocol::control::PROGRESS_OFFER);
        self.out.host_pen_barrel_roll = info.pen_barrel_roll;
        // V+'s VideoFecControlSupported: a Sunshine host that offers fecControlVersion 1, off
        // PyroWave (which keeps its own FEC). A host that takes Rubylight's FEC reports keeps them.
        self.out.fec_summaries = self.quad()[3] < 0
            && !pyrowave
            && info.fec_control
            && !info
                .control_messages
                .contains(&rubylight_protocol::fec_report::FEC_REPORT_MESSAGE_TYPE);
        // Capture-timing appends 8 bytes to each frame header and uses 0x5510/0x5511 probes (or
        // Rubylight's 0x5537). Never collide with 0x5510 FecSummary when 0x5537 is unavailable.
        self.out.capture_timing = self.quad()[3] < 0
            && info.capture_timing
            && (!self.out.fec_summaries
                || info
                    .control_messages
                    .contains(&rubylight_protocol::control::CLOCK_SYNC_MESSAGE_TYPE));
        // A host takes a microphone only encrypted.
        if config.microphone {
            match info.microphone {
                None => self.out.microphone = MicrophoneState::NotOffered,
                Some(_) if info.encryption_supported & sdp::SS_ENC_MICROPHONE == 0 => {
                    self.out.microphone = MicrophoneState::Unavailable
                }
                Some(port) => {
                    self.mic_wanted = true;
                    self.mic_offered_port = port;
                }
            }
        }
        self.out.opus = parse_opus_configs(text, config.audio.channel_count)?;
        let setup = crate::control::HostCapabilities::rtsp_setup(
            self.encrypted(),
            info.parallel_setup,
            &response.options,
        );
        self.describe = Some(info);
        let Some(setup) = setup else {
            return Ok(Stage::SetupAudio);
        };
        self.out.session_id = rubylight_protocol::rtsp_parallel::SESSION.into();
        self.has_session = true;
        self.out.audio_port = setup.audio;
        self.out.video_port = setup.video;
        self.out.control_port = setup.control;
        self.out.audio_ping_payload = Some(setup.ping);
        self.out.video_ping_payload = Some(setup.ping);
        self.out.control_connect_data = setup.connect_data;
        Ok(self.after_setup())
    }

    pub fn finish(self) -> Result<RtspOutcome, RtspError> {
        if self.stage != Stage::Done {
            return Err(RtspError::InvalidConfig(format!(
                "handshake stopped at {}",
                self.stage.name()
            )));
        }
        Ok(self.out)
    }
}
