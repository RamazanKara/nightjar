//! Golden descriptions, written line by line from android_sdp.c for each configuration.

mod extensions;

use super::*;

fn lines(attributes: &[&str]) -> String {
    attributes.iter().map(|a| format!("a={a} \r\n")).collect()
}

fn document(version: i32, family_address: &str, attributes: &[&str], port: u16) -> String {
    format!(
        "v=0\r\no=android 0 {version} IN {family_address}\r\ns=NVIDIA Streaming Client\r\n{}t=0 0\r\nm=video {port}  \r\n",
        lines(attributes)
    )
}

fn params<'a>(
    config: &'a StreamConfig,
    version: [i32; 4],
    address: &str,
    format: u32,
) -> SdpParams<'a> {
    SdpParams {
        config,
        app_version: version,
        address: address.parse().unwrap(),
        video_port: 47998,
        negotiated_video_format: format,
        video_capabilities: config.video_capabilities,
        encryption_supported: 0,
        encryption_requested: 0,
        mic_port: 0,
        mic_single_pkcs7: false,
        high_quality_surround_supported: false,
        pyrowave_records_enabled: false,
        hdr_format: 0,
        hdr_formats_offered: 0,
        packed_hdr10_plus_offered: false,
        audio_codec: 0,
        audio_codecs_offered: 0,
        audio_codec_accept: None,
        video_fec_percentage: None,
        max_video_packet: 0,
        capture_timing: false,
        host_control_messages: &[],
        host_feature_flags: 0,
        fec_gf16_offered: false,
        wifi_keepawake_offered: false,
        hires_pcm_offered: None,
        hires_pcm_version_offered: 0,
        hires_pcm_rates_offered: 0,
        cipher_mask_offered: 0,
    }
}

const SUNSHINE: [i32; 4] = [7, 1, 431, -1];

#[test]
fn hevc_without_rfi_requests_one_reference_and_one_slice() {
    for format in [VIDEO_FORMAT_H265, VIDEO_FORMAT_H265_MAIN10] {
        let config = StreamConfig {
            width: 3840,
            height: 2160,
            fps: 120,
            bitrate_kbps: 130_000,
            packet_size: 1392,
            client_refresh_rate_x100: 12000,
            video_capabilities: CAPABILITY_DIRECT_SUBMIT
                | CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1,
            ..Default::default()
        };
        let sdp = generate(&params(&config, SUNSHINE, "127.0.0.1", format));
        for attr in ["maxNumReferenceFrames", "videoEncoderSlicesPerFrame"] {
            assert!(sdp.text.contains(&format!("a=x-nv-video[0].{attr}:1 \r\n")));
        }
    }
}

#[test]
fn old_nightjar_keeps_pcm_and_redundancy_against_new_host_192khz_describe() {
    use rubylight_protocol::audio_ext;
    // Exact DESCRIBE lines a new v2 host sends when PipeWire allows 48..=192 kHz.
    let sdp_text = document(
        14,
        "IPv4 127.0.0.1",
        &[
            "x-rl-audio.codecs:2",
            "x-rl-audio.pcmFormats:48000,24",
            "x-rl-audio.pcmVersion:2",
            "x-rl-audio.pcmRates:48000,88200,96000,176400,192000",
        ],
        47998,
    );
    // Simulate shipped Nightjar's pre-v2 rules: rejects >176.4 kHz in pcmFormats and
    // skips unknown x-rl-audio.pcmVersion / x-rl-audio.pcmRates lines.
    let old_parse_pcm_format = |line: &str| {
        let fmt = audio_ext::PcmFormat::parse(line)?;
        (fmt.rate_hz <= audio_ext::PCM_MAX_LEGACY_RATE).then_some(fmt)
    };
    let old_hires_offer = sdp_text
        .lines()
        .find_map(|l| l.trim().strip_prefix("a=x-rl-audio.pcmFormats:"))
        .and_then(old_parse_pcm_format);
    assert_eq!(
        old_hires_offer,
        Some(audio_ext::PcmFormat {
            rate_hz: 48_000,
            bits: 24
        }),
        "old Nightjar must still parse pcmFormats:48000,24 and keep redundancy + 24-bit PCM"
    );

    let config = StreamConfig {
        audio_pcm_format: Some(audio_ext::PcmFormat {
            rate_hz: 48_000,
            bits: 24,
        }),
        audio_redundancy: true,
        ..Default::default()
    };
    let mut old_p = params(&config, SUNSHINE, "127.0.0.1", VIDEO_FORMAT_H265);
    old_p.audio_codec = audio_ext::CODEC_PCM;
    old_p.audio_codecs_offered = audio_ext::CODEC_PCM;
    old_p.hires_pcm_offered = old_hires_offer;
    old_p.hires_pcm_version_offered = 0; // old client ignores pcmVersion
    old_p.hires_pcm_rates_offered = 0; // old client ignores pcmRates
    let old_out = generate(&old_p);
    assert!(old_out.audio_redundancy);
    assert_eq!(
        old_out.audio_pcm_format,
        Some(audio_ext::PcmFormat {
            rate_hz: 48_000,
            bits: 24
        })
    );
    assert_eq!(old_out.audio_pcm_version, 1);
    assert!(!old_out.text.contains("x-rl-audio.pcmVersion"));

    // Without pcmVersion:2, rates above 48 kHz must never be negotiated even if offered.
    let cfg_176 = StreamConfig {
        audio_pcm_format: Some(audio_ext::PcmFormat {
            rate_hz: 176_400,
            bits: 24,
        }),
        audio_redundancy: true,
        ..Default::default()
    };
    let mut legacy_hi_p = params(&cfg_176, SUNSHINE, "127.0.0.1", VIDEO_FORMAT_H265);
    legacy_hi_p.audio_codec = audio_ext::CODEC_PCM;
    legacy_hi_p.audio_codecs_offered = audio_ext::CODEC_PCM;
    legacy_hi_p.hires_pcm_offered = Some(audio_ext::PcmFormat {
        rate_hz: 176_400,
        bits: 24,
    });
    legacy_hi_p.hires_pcm_version_offered = 0;
    legacy_hi_p.hires_pcm_rates_offered = 0;
    let legacy_hi_out = generate(&legacy_hi_p);
    assert!(legacy_hi_out.audio_redundancy);
    assert_eq!(legacy_hi_out.audio_pcm_format, None);
    assert_eq!(legacy_hi_out.audio_pcm_version, 0);
    assert!(!legacy_hi_out.text.contains("x-rl-audio.pcmVersion"));

    // New Nightjar against old host (pcmFormats:48000,24, no pcmRates): refuses 192 kHz.
    let old_host_sdp = document(
        14,
        "IPv4 127.0.0.1",
        &["x-rl-audio.codecs:2", "x-rl-audio.pcmFormats:48000,24"],
        47998,
    );
    let parsed_old_host = crate::rtsp::DescribeInfo::parse(&old_host_sdp);
    assert_eq!(parsed_old_host.hires_pcm_rates, 0);
    let cfg_192 = StreamConfig {
        audio_pcm_format: Some(audio_ext::PcmFormat::MAX),
        audio_redundancy: true,
        ..Default::default()
    };
    let mut p_old_host = params(&cfg_192, SUNSHINE, "127.0.0.1", VIDEO_FORMAT_H265);
    p_old_host.audio_codec = audio_ext::CODEC_PCM;
    p_old_host.audio_codecs_offered = audio_ext::CODEC_PCM;
    p_old_host.hires_pcm_offered = parsed_old_host.hires_pcm;
    p_old_host.hires_pcm_rates_offered = parsed_old_host.hires_pcm_rates;
    assert_eq!(generate(&p_old_host).audio_pcm_format, None);

    // New Nightjar against non-contiguous pcmRates (48k, 96k, 192k) WITH pcmVersion:2 accepts
    // 96/192 and refuses 88.2/176.4; WITHOUT pcmVersion:2, >48 kHz is refused.
    let gap_sdp = document(
        14,
        "IPv4 127.0.0.1",
        &[
            "x-rl-audio.codecs:2",
            "x-rl-audio.pcmFormats:48000,24",
            "x-rl-audio.pcmVersion:2",
            "x-rl-audio.pcmRates:48000,96000,192000",
        ],
        47998,
    );
    let parsed_gap = crate::rtsp::DescribeInfo::parse(&gap_sdp);
    assert_eq!(parsed_gap.hires_pcm_version, 2);
    for (rate, allowed) in [
        (88_200, false),
        (96_000, true),
        (176_400, false),
        (192_000, true),
    ] {
        let cfg = StreamConfig {
            audio_pcm_format: Some(audio_ext::PcmFormat {
                rate_hz: rate,
                bits: 24,
            }),
            ..Default::default()
        };
        let mut p = params(&cfg, SUNSHINE, "127.0.0.1", VIDEO_FORMAT_H265);
        p.audio_codec = audio_ext::CODEC_PCM;
        p.audio_codecs_offered = audio_ext::CODEC_PCM;
        p.hires_pcm_offered = parsed_gap.hires_pcm;
        p.hires_pcm_version_offered = parsed_gap.hires_pcm_version;
        p.hires_pcm_rates_offered = parsed_gap.hires_pcm_rates;
        let out = generate(&p);
        assert_eq!(
            out.audio_pcm_format.is_some(),
            allowed,
            "v2 rate {rate} allowed={allowed}"
        );
        if allowed {
            assert_eq!(out.audio_pcm_version, 2);
            assert!(out.text.contains("a=x-rl-audio.pcmVersion:2"));
        }

        // Same rate under v1 offer MUST be rejected.
        p.hires_pcm_version_offered = 1;
        let out_v1 = generate(&p);
        assert_eq!(out_v1.audio_pcm_format, None, "v1 must refuse rate {rate}");
        assert_eq!(out_v1.audio_pcm_version, 0);
        assert!(!out_v1.text.contains("x-rl-audio.pcmVersion"));
    }

    // 48 kHz 24-bit against v1 host (no pcmVersion) negotiates v1 (1200 B) and omits pcmVersion.
    let cfg_48 = StreamConfig {
        audio_pcm_format: Some(audio_ext::PcmFormat {
            rate_hz: 48_000,
            bits: 24,
        }),
        ..Default::default()
    };
    let mut p_48 = params(&cfg_48, SUNSHINE, "127.0.0.1", VIDEO_FORMAT_H265);
    p_48.audio_codec = audio_ext::CODEC_PCM;
    p_48.audio_codecs_offered = audio_ext::CODEC_PCM;
    p_48.hires_pcm_offered = Some(audio_ext::PcmFormat {
        rate_hz: 48_000,
        bits: 24,
    });
    let out_48 = generate(&p_48);
    assert_eq!(out_48.audio_pcm_format, cfg_48.audio_pcm_format);
    assert_eq!(out_48.audio_pcm_version, 1);
    assert!(!out_48.text.contains("x-rl-audio.pcmVersion"));
}

#[test]
fn sunshine_hevc_1080p60_local_stereo_encrypted() {
    let config = StreamConfig {
        width: 1920,
        height: 1080,
        fps: 60,
        bitrate_kbps: 20000,
        packet_size: 1392,
        client_refresh_rate_x100: 6000,
        encryption_flags: ENCFLG_ALL,
        video_capabilities: CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC,
        ..Default::default()
    };
    let mut p = params(&config, SUNSHINE, "192.168.1.20", VIDEO_FORMAT_H265);
    p.encryption_supported = SS_ENC_CONTROL_V2 | SS_ENC_VIDEO | SS_ENC_AUDIO;
    p.encryption_requested = SS_ENC_CONTROL_V2;
    let sdp = generate(&p);
    assert_eq!(
        sdp.text,
        document(
            14,
            "IPv4 192.168.1.20",
            &[
                "x-ml-general.featureFlags:3",
                "x-ss-general.encryptionEnabled:7",
                "x-ss-video[0].chromaSamplingType:0",
                "x-nv-video[0].clientViewportWd:1920",
                "x-nv-video[0].clientViewportHt:1080",
                "x-nv-video[0].maxFPS:60",
                "x-nv-video[0].packetSize:1360",
                "x-nv-video[0].rateControlMode:4",
                "x-nv-video[0].timeoutLengthMs:7000",
                "x-nv-video[0].framesWithInvalidRefThreshold:0",
                "x-nv-video[0].initialBitrateKbps:16000",
                "x-nv-video[0].initialPeakBitrateKbps:16000",
                "x-nv-vqos[0].bw.minimumBitrateKbps:16000",
                "x-nv-vqos[0].bw.maximumBitrateKbps:16000",
                "x-ml-video.configuredBitrateKbps:20000",
                "x-nv-vqos[0].fec.enable:1",
                "x-nv-vqos[0].videoQualityScoreUpdateTime:5000",
                "x-nv-vqos[0].qosTrafficType:5",
                "x-nv-aqos.qosTrafficType:4",
                "x-nv-general.featureFlags:167",
                "x-nv-general.useReliableUdp:13",
                "x-nv-vqos[0].fec.minRequiredFecPackets:2",
                "x-nv-vqos[0].bllFec.enable:0",
                "x-nv-vqos[0].drc.enable:0",
                "x-nv-general.enableRecoveryMode:0",
                "x-nv-video[0].videoEncoderSlicesPerFrame:1",
                "x-nv-clientSupportHevc:1",
                "x-nv-vqos[0].bitStreamFormat:1",
                "x-nv-video[0].dynamicRangeMode:0",
                "x-nv-video[0].maxNumReferenceFrames:0",
                "x-nv-video[0].clientRefreshRateX100:6000",
                "x-nv-audio.surround.numChannels:2",
                "x-nv-audio.surround.channelMask:3",
                "x-nv-audio.surround.enable:0",
                "x-nv-audio.surround.AudioQuality:0",
                "x-nv-aqos.packetDuration:5",
                "x-nv-video[0].encoderCscMode:2",
            ],
            47998
        )
    );
    assert_eq!(sdp.encryption_enabled, 7);
    assert!(sdp.audio_encryption_enabled);
    assert_eq!((sdp.packet_size, sdp.audio_packet_duration_ms), (1360, 5));
    assert!(!sdp.high_quality_surround_enabled);
}

#[test]
fn sunshine_av1_4k120_remote_71_with_required_encryption_mic_and_haptics() {
    let config = StreamConfig {
        width: 3840,
        height: 2160,
        fps: 120,
        bitrate_kbps: 150_000,
        packet_size: 1024,
        location: StreamLocation::Remote,
        audio: AudioConfiguration::SURROUND_71,
        client_refresh_rate_x100: 11988,
        color_space: COLORSPACE_REC_2020,
        color_range: COLOR_RANGE_FULL,
        encryption_flags: ENCFLG_NONE,
        video_capabilities: capability_slices_per_frame(4)
            | CAPABILITY_REFERENCE_FRAME_INVALIDATION_AV1,
        audio_capabilities: CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION,
        haptics_pcm: true,
        microphone: true,
        ..Default::default()
    };
    let mut p = params(
        &config,
        SUNSHINE,
        "2001:db8::5",
        VIDEO_FORMAT_AV1_HIGH10_444,
    );
    p.encryption_supported = 15;
    p.encryption_requested = 15;
    p.mic_port = 48001;
    p.high_quality_surround_supported = true;
    p.video_port = 48100;
    let sdp = generate(&p);
    assert_eq!(
        sdp.text,
        document(
            14,
            "IPv6 [2001:db8::5]",
            &[
                "x-ml-general.featureFlags:7",
                "x-ss-general.encryptionEnabled:15",
                "x-ss-video[0].chromaSamplingType:1",
                "x-nv-video[0].clientViewportWd:3840",
                "x-nv-video[0].clientViewportHt:2160",
                "x-nv-video[0].maxFPS:120",
                "x-nv-video[0].packetSize:992",
                "x-nv-video[0].rateControlMode:4",
                "x-nv-video[0].timeoutLengthMs:7000",
                "x-nv-video[0].framesWithInvalidRefThreshold:0",
                "x-nv-video[0].initialBitrateKbps:100000",
                "x-nv-video[0].initialPeakBitrateKbps:100000",
                "x-nv-vqos[0].bw.minimumBitrateKbps:100000",
                "x-nv-vqos[0].bw.maximumBitrateKbps:100000",
                "x-ml-video.configuredBitrateKbps:150000",
                "x-nv-vqos[0].fec.enable:1",
                "x-nv-vqos[0].videoQualityScoreUpdateTime:5000",
                "x-nv-vqos[0].qosTrafficType:0",
                "x-nv-aqos.qosTrafficType:0",
                "x-nv-general.featureFlags:167",
                "x-nv-general.useReliableUdp:13",
                "x-nv-vqos[0].fec.minRequiredFecPackets:2",
                "x-nv-vqos[0].bllFec.enable:0",
                "x-nv-vqos[0].drc.enable:0",
                "x-nv-general.enableRecoveryMode:0",
                "x-nv-video[0].videoEncoderSlicesPerFrame:4",
                "x-nv-vqos[0].bitStreamFormat:2",
                "x-nv-video[0].dynamicRangeMode:1",
                "x-nv-video[0].maxNumReferenceFrames:0",
                "x-nv-video[0].clientRefreshRateX100:11988",
                "x-nv-audio.surround.numChannels:8",
                "x-nv-audio.surround.channelMask:1599",
                "x-nv-audio.surround.enable:1",
                "x-nv-audio.surround.AudioQuality:1",
                "x-nv-aqos.packetDuration:5",
                "x-nv-video[0].encoderCscMode:5",
            ],
            48100
        )
    );
    assert_eq!(sdp.encryption_enabled, 15);
    assert!(sdp.high_quality_surround_enabled);
}

#[test]
fn sunshine_pyrowave_with_records_and_pacing_hints() {
    let config = StreamConfig {
        width: 2560,
        height: 1440,
        fps: 240,
        bitrate_kbps: 800_000,
        packet_size: 1392,
        client_refresh_rate_x100: 24000,
        color_space: COLORSPACE_REC_2020,
        encryption_flags: ENCFLG_VIDEO | ENCFLG_AUDIO,
        pyrowave_link_mbps: 2500,
        pyrowave_pace_mbps: 2100,
        video_capabilities: CAPABILITY_REFERENCE_FRAME_INVALIDATION_HEVC,
        audio_capabilities: CAPABILITY_SLOW_OPUS_DECODER,
        ..Default::default()
    };
    let mut p = params(&config, SUNSHINE, "10.0.0.7", VIDEO_FORMAT_PYROWAVE_MAIN10);
    p.encryption_supported = SS_ENC_CONTROL_V2 | SS_ENC_AUDIO;
    p.encryption_requested = SS_ENC_CONTROL_V2;
    p.pyrowave_records_enabled = true;
    let sdp = generate(&p);
    assert_eq!(
        sdp.text,
        document(
            14,
            "IPv4 10.0.0.7",
            &[
                "x-ml-general.featureFlags:3",
                "x-ss-general.encryptionEnabled:5",
                "x-ss-video[0].chromaSamplingType:0",
                "x-nv-video[0].clientViewportWd:2560",
                "x-nv-video[0].clientViewportHt:1440",
                "x-nv-video[0].maxFPS:240",
                "x-nv-video[0].packetSize:1392",
                "x-nv-video[0].rateControlMode:4",
                "x-nv-video[0].timeoutLengthMs:7000",
                "x-nv-video[0].framesWithInvalidRefThreshold:0",
                "x-nv-video[0].initialBitrateKbps:100000",
                "x-nv-video[0].initialPeakBitrateKbps:100000",
                "x-nv-vqos[0].bw.minimumBitrateKbps:100000",
                "x-nv-vqos[0].bw.maximumBitrateKbps:100000",
                "x-ml-video.configuredBitrateKbps:800000",
                "x-nv-vqos[0].fec.enable:1",
                "x-nv-vqos[0].videoQualityScoreUpdateTime:5000",
                "x-nv-vqos[0].qosTrafficType:5",
                "x-nv-aqos.qosTrafficType:4",
                "x-nv-general.featureFlags:167",
                "x-nv-general.useReliableUdp:13",
                "x-nv-vqos[0].fec.minRequiredFecPackets:2",
                "x-nv-vqos[0].bllFec.enable:0",
                "x-nv-vqos[0].drc.enable:0",
                "x-nv-general.enableRecoveryMode:0",
                "x-nv-video[0].videoEncoderSlicesPerFrame:1",
                "x-nv-vqos[0].bitStreamFormat:3",
                "x-ss-video[0].pyrowaveFeatures:1",
                "x-ss-video[0].pyrowavePaceMbps:2100",
                "x-ss-video[0].pyrowaveLinkMbps:2500",
                "x-nv-video[0].dynamicRangeMode:1",
                "x-nv-video[0].maxNumReferenceFrames:1",
                "x-nv-video[0].clientRefreshRateX100:24000",
                "x-nv-audio.surround.numChannels:2",
                "x-nv-audio.surround.channelMask:3",
                "x-nv-audio.surround.enable:0",
                "x-nv-audio.surround.AudioQuality:0",
                "x-nv-aqos.packetDuration:10",
                "x-nv-video[0].encoderCscMode:4",
            ],
            47998
        )
    );
}

#[test]
fn gamestream_h264_720p_on_gfe_3_22() {
    let config = StreamConfig {
        width: 1280,
        height: 720,
        fps: 60,
        bitrate_kbps: 10000,
        packet_size: 1024,
        color_space: COLORSPACE_REC_601,
        ..Default::default()
    };
    let p = params(&config, [7, 1, 431, 0], "10.0.0.2", VIDEO_FORMAT_H264);
    let sdp = generate(&p);
    assert_eq!(
        sdp.text,
        document(
            14,
            "IPv4 10.0.0.2",
            &[
                "x-nv-video[0].clientViewportWd:1280",
                "x-nv-video[0].clientViewportHt:720",
                "x-nv-video[0].maxFPS:60",
                "x-nv-video[0].packetSize:1024",
                "x-nv-video[0].rateControlMode:4",
                "x-nv-video[0].timeoutLengthMs:7000",
                "x-nv-video[0].framesWithInvalidRefThreshold:0",
                "x-nv-video[0].initialBitrateKbps:8000",
                "x-nv-video[0].initialPeakBitrateKbps:8000",
                "x-nv-vqos[0].bw.minimumBitrateKbps:8000",
                "x-nv-vqos[0].bw.maximumBitrateKbps:8000",
                "x-nv-vqos[0].fec.enable:1",
                "x-nv-vqos[0].videoQualityScoreUpdateTime:5000",
                "x-nv-vqos[0].qosTrafficType:5",
                "x-nv-aqos.qosTrafficType:4",
                "x-nv-general.featureFlags:135",
                "x-nv-general.useReliableUdp:13",
                "x-nv-vqos[0].fec.minRequiredFecPackets:2",
                "x-nv-vqos[0].bllFec.enable:0",
                "x-nv-vqos[0].drc.enable:0",
                "x-nv-general.enableRecoveryMode:0",
                "x-nv-video[0].videoEncoderSlicesPerFrame:1",
                "x-nv-clientSupportHevc:0",
                "x-nv-vqos[0].bitStreamFormat:0",
                "x-nv-video[0].dynamicRangeMode:0",
                "x-nv-video[0].maxNumReferenceFrames:1",
                "x-nv-video[0].clientRefreshRateX100:0",
                "x-nv-audio.surround.numChannels:2",
                "x-nv-audio.surround.channelMask:3",
                "x-nv-audio.surround.enable:0",
                "x-nv-audio.surround.AudioQuality:0",
                "x-nv-aqos.packetDuration:5",
                "x-nv-video[0].encoderCscMode:0",
            ],
            47998
        )
    );
    assert!(!sdp.audio_encryption_enabled);
}

#[test]
fn low_resolution_gfe_3_26_drc_quirk() {
    let config = StreamConfig {
        width: 640,
        height: 480,
        ..Default::default()
    };
    let text = generate(&params(
        &config,
        [7, 1, 450, 0],
        "10.1.1.1",
        VIDEO_FORMAT_H264,
    ))
    .text;
    assert!(text.contains("a=x-nv-vqos[0].drc.enable:1 \r\na=x-nv-vqos[0].drc.tableType:2 \r\n"));

    let text = generate(&params(
        &config,
        [7, 1, 431, 0],
        "10.1.1.1",
        VIDEO_FORMAT_H264,
    ))
    .text;
    assert!(text.contains("a=x-nv-vqos[0].drc.enable:0 \r\n"));
}

#[test]
fn audio_packet_duration_rules() {
    let duration = |bitrate, audio_capabilities| {
        let config = StreamConfig {
            bitrate_kbps: bitrate,
            audio_capabilities,
            ..Default::default()
        };
        generate(&params(&config, SUNSHINE, "10.0.0.1", VIDEO_FORMAT_H264)).audio_packet_duration_ms
    };
    assert_eq!(
        duration(1999, CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION),
        10
    );
    assert_eq!(
        duration(2000, CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION),
        5
    );
    assert_eq!(duration(1999, 0), 5);
    assert_eq!(duration(20000, CAPABILITY_SLOW_OPUS_DECODER), 10);
    assert_eq!(
        duration(20000, CAPABILITY_SUPPORTS_ARBITRARY_AUDIO_DURATION),
        5
    );
}

#[test]
fn host_requested_encryption_overrides_the_client_opt_out_only_on_request() {
    let config = StreamConfig {
        encryption_flags: ENCFLG_NONE,
        ..Default::default()
    };
    let mut p = params(&config, SUNSHINE, "10.0.0.1", VIDEO_FORMAT_H264);
    p.encryption_supported = 7;
    p.encryption_requested = 1;
    let sdp = generate(&p);
    assert_eq!(sdp.encryption_enabled, 1);
    assert!(!sdp.audio_encryption_enabled);
    assert!(sdp.text.contains("a=x-nv-general.featureFlags:135 \r\n"));
    // The microphone is encrypted only once its stream exists.
    p.encryption_supported = 15;
    assert_eq!(generate(&p).encryption_enabled, 1);
    p.mic_port = 48001;
    assert_eq!(generate(&p).encryption_enabled, 9);
}

#[test]
fn speaker_pcm_is_asked_only_of_a_host_without_0x5533_or_touchpad_packets() {
    let config = StreamConfig {
        width: 1920,
        height: 1080,
        fps: 60,
        bitrate_kbps: 20000,
        packet_size: 1392,
        encryption_flags: ENCFLG_ALL,
        ps_speaker_pcm: true,
        ..Default::default()
    };
    let ask = |config: &StreamConfig, messages: &[u16], features: u32, supported: u32| {
        let mut p = params(config, SUNSHINE, "192.168.1.20", VIDEO_FORMAT_H265);
        p.encryption_supported = supported;
        p.host_control_messages = messages;
        p.host_feature_flags = features;
        let sdp = generate(&p);
        let flag = sdp.text.contains("a=x-ml-general.featureFlags:11 ");
        assert_eq!(flag, sdp.ps_speaker_pcm, "{}", sdp.text);
        sdp.ps_speaker_pcm
    };
    assert!(ask(&config, &[], 3, SS_ENC_CONTROL_V2), "Vibepollo");
    assert!(!ask(&config, &[0x5530, 0x5533], 3, SS_ENC_CONTROL_V2), "Rubylight");
    assert!(!ask(&config, &[], 0x13, SS_ENC_CONTROL_V2), "Foundation touchpad");
    assert!(!ask(&config, &[], 3, 0), "old control encryption");
    let unasked = StreamConfig {
        ps_speaker_pcm: false,
        ..config.clone()
    };
    assert!(!ask(&unasked, &[], 3, SS_ENC_CONTROL_V2));
    let mut gfe = params(&config, [7, 1, 431, 0], "192.168.1.20", VIDEO_FORMAT_H265);
    gfe.encryption_supported = SS_ENC_CONTROL_V2;
    assert!(!generate(&gfe).ps_speaker_pcm, "GameStream");
}

#[test]
fn standard_surround_opus_requests_normal_51_at_5ms() {
    let config = StreamConfig {
        bitrate_kbps: 150_000,
        audio: AudioConfiguration::SURROUND_51,
        standard_surround_opus: true,
        ..Default::default()
    };
    let mut p = params(&config, SUNSHINE, "10.0.0.1", VIDEO_FORMAT_H265);
    p.high_quality_surround_supported = true;
    let sdp = generate(&p);
    assert!(!sdp.high_quality_surround_enabled);
    assert_eq!(sdp.audio_packet_duration_ms, 5);
    assert!(
        sdp.text.contains("a=x-nv-audio.surround.AudioQuality:0 \r\n"),
        "{}",
        sdp.text
    );
    assert!(
        sdp.text.contains("a=x-nv-aqos.packetDuration:5 \r\n"),
        "{}",
        sdp.text
    );

    // Without the opt-in, the same 5.1 stream still asks for high-quality uncoupled surround.
    let hq_config = StreamConfig {
        standard_surround_opus: false,
        ..config.clone()
    };
    let mut p_hq = params(&hq_config, SUNSHINE, "10.0.0.1", VIDEO_FORMAT_H265);
    p_hq.high_quality_surround_supported = true;
    let sdp_hq = generate(&p_hq);
    assert!(sdp_hq.high_quality_surround_enabled);
    assert_eq!(sdp_hq.audio_packet_duration_ms, 5);
    assert!(
        sdp_hq
            .text
            .contains("a=x-nv-audio.surround.AudioQuality:1 \r\n"),
        "{}",
        sdp_hq.text
    );
}

#[test]
fn hires_fallback_does_not_force_pcm_when_passthrough_was_off() {
    use rubylight_protocol::audio_ext::{CODEC_PCM, PcmFormat};
    let config = StreamConfig {
        audio_passthrough: CODEC_PCM,
        audio_pcm_format: Some(PcmFormat {
            rate_hz: 96_000,
            bits: 24,
        }),
        audio_force_pcm_for_hires: true,
        ..Default::default()
    };
    let mut p = params(&config, SUNSHINE, "10.0.0.1", VIDEO_FORMAT_H264);
    p.audio_codec = CODEC_PCM;
    p.audio_codecs_offered = CODEC_PCM;
    p.hires_pcm_offered = Some(PcmFormat {
        rate_hz: 48_000,
        bits: 24,
    });
    let sdp = generate(&p);
    assert_eq!(sdp.audio_pcm_format, None);
    assert_eq!(sdp.audio_codec, 0, "must fall back to Opus, not 16-bit PCM");
    assert!(
        !sdp.text.contains("x-rl-audio.codec:"),
        "must not emit CODEC_PCM when passthrough was off: {}",
        sdp.text
    );

    // When the player explicitly enabled Audio passthrough, keep 48 kHz 16-bit PCM.
    let explicit = StreamConfig {
        audio_force_pcm_for_hires: false,
        ..config
    };
    let mut p_explicit = params(&explicit, SUNSHINE, "10.0.0.1", VIDEO_FORMAT_H264);
    p_explicit.audio_codec = CODEC_PCM;
    p_explicit.audio_codecs_offered = CODEC_PCM;
    p_explicit.hires_pcm_offered = Some(PcmFormat {
        rate_hz: 48_000,
        bits: 24,
    });
    let sdp_explicit = generate(&p_explicit);
    assert_eq!(sdp_explicit.audio_pcm_format, None);
    assert_eq!(sdp_explicit.audio_codec, CODEC_PCM);
    assert!(
        sdp_explicit
            .text
            .contains(&format!("x-rl-audio.codec:{CODEC_PCM}")),
        "{}",
        sdp_explicit.text
    );
}
