use super::*;

const RUBYLIGHT: &str = "a=x-ss-general.featureFlags:3\r\na=x-ss-general.encryptionSupported:15\r\n\
        a=x-ss-general.encryptionRequested:9\r\n\
        a=x-rl-control:0x5530,0x5531,0x5532,0x5533,0x5534,0x5535,0x5536,0x5537\r\n\
        sprop-parameter-sets=AAAAAU\r\na=rtpmap:98 AV1/90000\r\n\
        a=rtpmap:99 PYROWAVE/90000\r\na=x-ss-pyrowave.bitstream:186f0393\r\n\
        a=fmtp:97 surround-params=21101\r\na=fmtp:97 surround-params=642014235\r\n\
        a=fmtp:97 surround-params=85301623457\r\na=fmtp:97 surround-params=21101\r\n\
        a=fmtp:97 surround-params=660014523\r\na=fmtp:97 surround-params=88001672345\r\n\
        a=x-nv-video[0].refPicInvalidation:1\r\n\
        m=audio 48012 RTP/AVP 96\r\na=rtpmap:96 opus/48000/1\r\na=fmtp:96 minptime=10;useinbandfec=1\r\n";

#[test]
fn rubylight_describe() {
    let info = DescribeInfo::parse(RUBYLIGHT);
    assert!(info.av1 && info.hevc && info.pyrowave && info.reference_frame_invalidation);
    assert_eq!(
        (
            info.sunshine_feature_flags,
            info.encryption_supported,
            info.encryption_requested
        ),
        (3, 15, 9)
    );
    assert_eq!(
        info.control_messages,
        [0x5530, 0x5531, 0x5532, 0x5533, 0x5534, 0x5535, 0x5536, 0x5537]
    );
    assert_eq!(info.microphone, Some(48012));
    assert!(!info.roaming, "no advertisement, no roaming");
    // A host that offers no 3.0 extension reads as before.
    assert_eq!((info.hdr_formats, info.audio_codecs), (0, 0));
    assert!(!info.pen_barrel_roll);
    assert_eq!(info.max_video_packet, 0, "no offer, stock packets");
}

#[test]
fn a_stream_offers_the_largest_packet_its_path_carries() {
    let with = |line: &str| DescribeInfo::parse(&format!("{RUBYLIGHT}{line}\r\n")).max_video_packet;
    assert_eq!(with("a=x-rl-max-packet-size:8192"), 8192);
    assert_eq!(with("a=x-rl-max-packet-size:8160"), 8160);
    assert_eq!(with("a=x-rl-max-packet-size:1424"), 1424);
    // Rounded down to 16, capped, and stock or junk is no offer.
    for (line, offered) in [
        ("a=x-rl-max-packet-size:1420", 1408),
        ("a=x-rl-max-packet-size:9000", 8192),
        ("a=x-rl-max-packet-size:1400", 0),
        ("a=x-rl-max-packet-size:0", 0),
        ("a=x-rl-max-packet-size:", 0),
        ("a=x-rl-max-packet-size:-16", 0),
        ("a=x-rl-max-packet-sizex:8192", 0),
    ] {
        assert_eq!(with(line), offered, "{line}");
    }
    // The first line wins, as for every DESCRIBE attribute this client reads.
    assert_eq!(with("a=x-rl-max-packet-size:8192\r\na=x-rl-max-packet-size:1424"), 8192);
}

#[test]
fn the_30_extensions_follow_their_attributes() {
    let with = |lines: &str| DescribeInfo::parse(&format!("{RUBYLIGHT}{lines}"));
    let offered = "a=x-rl-video.hdrFormats:15\r\na=x-rl-audio.codecs:15\r\n\
             a=x-ss-general.penBarrelRoll:1\r\n\
             a=x-rl-control:0x5539,0x553a,0x553b,0x553d,0x553e,0x5540\r\n";
    let info = with(offered);
    assert_eq!((info.hdr_formats, info.audio_codecs), (15, 15));
    assert!(info.pen_barrel_roll);
    // The second x-rl-control line adds to the first.
    assert_eq!(info.control_messages.len(), 14);
    assert!(info.control_messages.contains(&0x553e));
    assert_eq!(
        DescribeInfo::parse(&offered.replace("\r\n", "\n")),
        DescribeInfo::parse(offered)
    );
    // Unknown bits are dropped; malformed values are no offer.
    assert_eq!(
        with("a=x-rl-video.hdrFormats:255\r\n").hdr_formats,
        hdr::ALL | hdr::OFFER_FLAGS
    );
    assert_eq!(with("a=x-rl-video.hdrFormats:31\r\n").hdr_formats, 31);
    // The host's offer flags (PyroWave HLG) stay: the ANNOUNCE asks HLG on PyroWave only
    // with it, and never asks for a flag (sdp::announced_hdr_format).
    assert_eq!(with("a=x-rl-video.hdrFormats:131\r\n").hdr_formats, 131);
    assert_eq!(with("a=x-rl-video.hdrFormats:143\r\n").hdr_formats, 143);
    assert_eq!(with("a=x-rl-video.hdrFormats:128\r\n").hdr_formats, 128);
    assert_eq!(with("a=x-rl-video.hdrFormats: 2 \r\n").hdr_formats, 2);
    for line in [
        "a=x-rl-video.hdrFormats:256",
        "a=x-rl-video.hdrFormats:-1",
        "a=x-rl-video.hdrFormats:0x2",
        "a=x-rl-video.hdrFormatsX:2",
        "b=x-rl-video.hdrFormats:2",
    ] {
        assert_eq!(with(&format!("{line}\r\n")).hdr_formats, 0, "{line}");
    }
    assert_eq!(with("a=x-rl-audio.codecs:6\r\n").audio_codecs, 6);
    assert_eq!(with("a=x-rl-audio.codecs:\r\n").audio_codecs, 0);
    for line in [
        "a=x-ss-general.penBarrelRoll:0",
        "a=x-ss-general.penBarrelRoll:",
        "a=x-ss-general.penBarrelRoll:yes",
    ] {
        assert!(!with(&format!("{line}\r\n")).pen_barrel_roll, "{line}");
    }
}

#[test]
fn roaming_needs_the_advertisement() {
    let with = |line: &str| DescribeInfo::parse(&format!("{RUBYLIGHT}{line}\r\n")).roaming;
    assert!(with(rubylight_protocol::roaming::SDP_ATTRIBUTE));
    assert!(with("a=x-rl-roaming:1"));
    assert!(
        with("a=x-rl-roaming:2"),
        "a newer host still speaks version 1"
    );
    assert!(!with("a=x-rl-roaming:0"));
    assert!(!with("a=x-rl-roaming:"));
    assert!(!with("a=x-rl-roaming:yes"));
    assert!(!with("a=x-rl-roamingx:1"));
    assert!(!with("b=x-rl-roaming:1"));
}

#[test]
fn direct_input_needs_the_advertisement() {
    let with = |line: &str| DescribeInfo::parse(&format!("{RUBYLIGHT}{line}\r\n")).direct_input;
    assert!(with(rubylight_protocol::direct_input::SDP_ATTRIBUTE));
    assert!(with("a=x-rl-direct-input:1"));
    assert!(with("a=x-rl-direct-input:2"));
    assert!(!with("a=x-rl-direct-input:0"));
    assert!(!with("a=x-rl-direct-input:"));
    assert!(!with("a=x-rl-direct-input:yes"));
    assert!(!with("b=x-rl-direct-input:1"));
}

#[test]
fn video_format_selection() {
    let info = DescribeInfo::parse(RUBYLIGHT);
    let all = 0x0F_FF05;
    assert_eq!(
        info.select_video_format(all, SCM_PYROWAVE | SCM_PYROWAVE_MAIN10),
        VIDEO_FORMAT_PYROWAVE_MAIN10
    );
    assert_eq!(
        info.select_video_format(
            all & !VIDEO_FORMAT_MASK_PYROWAVE,
            SCM_AV1_MAIN8 | SCM_AV1_MAIN10
        ),
        VIDEO_FORMAT_AV1_MAIN10
    );
    assert_eq!(
        info.select_video_format(
            VIDEO_FORMAT_H265 | VIDEO_FORMAT_H264,
            SCM_HEVC | SCM_HEVC_MAIN10
        ),
        VIDEO_FORMAT_H265
    );
    assert_eq!(
        info.select_video_format(
            VIDEO_FORMAT_H264 | VIDEO_FORMAT_H264_HIGH8_444,
            SCM_H264_HIGH8_444
        ),
        VIDEO_FORMAT_H264_HIGH8_444
    );
    // A future PyroWave bitstream falls back to the ordinary codecs.
    let future = DescribeInfo::parse(&RUBYLIGHT.replace("186f0393", "deadbeef"));
    assert!(!future.pyrowave);
    assert_eq!(
        future.select_video_format(all, SCM_PYROWAVE | SCM_AV1_MAIN8),
        VIDEO_FORMAT_AV1_MAIN8
    );
    // PyroWave needs a complete rtpmap line and a complete bitstream line: look-alikes are ordinary SDP.
    let bitstream = "a=x-ss-pyrowave.bitstream:186f0393";
    for sdp in [
        format!("a=rtpmap:99 PYROWAVE/90000\n{bitstream}\n"),
        format!("a=rtpmap:99 PYROWAVE/90000\r\n{bitstream}"),
    ] {
        assert!(DescribeInfo::parse(&sdp).pyrowave, "{sdp:?}");
    }
    for sdp in [
        format!("PYROWAVE/90000\n{bitstream}\n"),
        format!("AV1/90000\n{bitstream}\n"),
        "a=rtpmap:99 PYROWAVE/90000\n".to_string(),
        format!("a=rtpmap:99 PYROWAVE/90000\n{bitstream}0\n"),
        format!("a=rtpmap:99 PYROWAVE/90000\na=description:{bitstream}\n"),
        format!("a=description:PYROWAVE/90000\n{bitstream}\n"),
        format!("a=rtpmap:99 OTHERPYROWAVE/90000\n{bitstream}\n"),
        format!("a=rtpmap:99 PYROWAVE/900001\n{bitstream}\n"),
        format!("a=rtpmap: PYROWAVE/90000\n{bitstream}\n"),
    ] {
        assert!(!DescribeInfo::parse(&sdp).pyrowave, "{sdp:?}");
    }
    let plain = DescribeInfo::parse("a=x-ss-general.featureFlags:0\r\n");
    assert_eq!(
        plain.select_video_format(all, 0x0FFF_FFFF),
        VIDEO_FORMAT_H264_HIGH8_444
    );
    assert!(plain.microphone.is_none());
}

/// Forced PyroWave with HDR on, against a Rubylight 3.0 host (ServerCodecModeSupport
/// 0x47830301): the formats the Java side hands over keep PyroWave 10-bit, and so does the pick.
#[test]
fn forced_pyrowave_hdr_selects_pyrowave_main10() {
    let info = DescribeInfo::parse(RUBYLIGHT);
    let scm = 0x4783_0301;
    let hdr_codecs = VIDEO_FORMAT_H264
        | VIDEO_FORMAT_H265
        | VIDEO_FORMAT_H265_MAIN10
        | VIDEO_FORMAT_AV1_MAIN8
        | VIDEO_FORMAT_AV1_MAIN10;
    assert_eq!(
        info.select_video_format(hdr_codecs | VIDEO_FORMAT_PYROWAVE_MAIN10, scm),
        VIDEO_FORMAT_PYROWAVE_MAIN10
    );
    assert_eq!(
        info.select_video_format(hdr_codecs | VIDEO_FORMAT_PYROWAVE_MAIN10_444, scm),
        VIDEO_FORMAT_PYROWAVE_MAIN10_444
    );
    // Without PyroWave 10-bit on the device, HDR is AV1 Main10 from the same host.
    assert_eq!(
        info.select_video_format(hdr_codecs | VIDEO_FORMAT_PYROWAVE, scm),
        VIDEO_FORMAT_PYROWAVE
    );
    assert_eq!(
        info.select_video_format(hdr_codecs, scm),
        VIDEO_FORMAT_AV1_MAIN10
    );
}

#[test]
fn opus_layouts() {
    let stereo = parse_opus_configs(RUBYLIGHT, 2).unwrap();
    assert_eq!(
        (
            stereo.normal.streams,
            stereo.normal.coupled_streams,
            stereo.high_quality
        ),
        (1, 1, None)
    );
    let surround = parse_opus_configs(RUBYLIGHT, 6).unwrap();
    assert_eq!(
        (surround.normal.streams, surround.normal.coupled_streams),
        (4, 2)
    );
    // GFE's order with LFE moved after C matches OpusLayout::select(6, false, None).
    assert_eq!(surround.normal.mapping[..6], [0, 1, 4, 5, 2, 3]);
    let hq = surround.high_quality.unwrap();
    assert_eq!(
        (hq.streams, hq.coupled_streams, hq.mapping[..6].to_vec()),
        (6, 0, vec![0, 1, 4, 5, 2, 3])
    );
    let seven = parse_opus_configs(RUBYLIGHT, 8).unwrap();
    assert_eq!((seven.normal.streams, seven.normal.coupled_streams), (5, 3));
    assert_eq!(seven.normal.mapping[..8], [0, 1, 6, 7, 2, 3, 4, 5]);
    assert!(parse_opus_configs("", 6).is_err());
    assert!(parse_opus_configs("", 8).is_err());
    assert!(parse_opus_configs("a=fmtp:97 surround-params=64201", 6).is_err());
    assert!(parse_opus_configs(RUBYLIGHT, 13).is_err());
}

/// 7.1.4 as Foundation Sunshine and Rubylight's DESCRIBE send it, in the comma form, and V+'s
/// fallback when a host sends none.
#[test]
fn seven_one_four_layouts() {
    use rubylight_protocol::audio_ext::{layout_714_lines, LAYOUT_714, LAYOUT_714_HQ};
    let sdp = format!("{RUBYLIGHT}{}", layout_714_lines().concat());
    let configs = parse_opus_configs(&sdp, 12).unwrap();
    let config = |layout: rubylight_protocol::audio_ext::Layout| OpusConfig {
        sample_rate: 48000,
        channel_count: 12,
        streams: layout.streams,
        coupled_streams: layout.coupled,
        mapping: layout.mapping,
    };
    assert_eq!(configs.normal, config(LAYOUT_714));
    assert_eq!(configs.high_quality, Some(config(LAYOUT_714_HQ)));
    assert_eq!(
        (configs.normal.streams, configs.normal.coupled_streams),
        (8, 4)
    );
    assert_eq!(
        configs.normal.mapping,
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]
    );
    // The 12-channel lines leave 5.1 and 7.1 as they were.
    assert_eq!(
        parse_opus_configs(&sdp, 8).unwrap(),
        parse_opus_configs(RUBYLIGHT, 8).unwrap()
    );
    // A host without the lines: V+'s fallback, normal quality only.
    let fallback = parse_opus_configs(RUBYLIGHT, 12).unwrap();
    assert_eq!(
        (fallback.normal, fallback.high_quality),
        (config(LAYOUT_714), None)
    );
    // V+ takes ; : | too, and a delimited 7.1 line.
    let other = parse_opus_configs(
        "a=fmtp:97 surround-params=12;8;4;0;1;2;3;4;5;6;7;8;9;10;11\r\n",
        12,
    )
    .unwrap();
    assert_eq!(other.normal, config(LAYOUT_714));
    let seven =
        parse_opus_configs("a=fmtp:97 surround-params=8,5,3,0,1,4,5,6,7,2,3\r\n", 8).unwrap();
    assert_eq!(seven.normal.mapping[..8], [0, 1, 4, 3, 5, 6, 7, 2]);
    for bad in [
        "a=fmtp:97 surround-params=12,8,4,0,1,2,3,4,5,6,7,8,9,10\r\n",
        "a=fmtp:97 surround-params=12,8,4,0,1,2,3,4,5,6,7,8,9,10,x\r\n",
        "a=fmtp:97 surround-params=12,8,4,0,1,2,3,4,5,6,7,8,9,10,256\r\n",
        "a=fmtp:97 surround-params=12,8,4,0,1,2,3,4,5,6,7,8,9,10 11\r\n",
    ] {
        assert!(parse_opus_configs(bad, 12).is_err(), "{bad}");
    }
}

#[test]
fn control_message_lists() {
    assert_eq!(
        parse_control_messages("a=x-rl-control: 0x5530 ,21809,0x5530,0xZZ,70000,\r\nx"),
        [0x5530, 21809]
    );
    assert_eq!(
        parse_control_messages("a=x-rl-control:0x\r\na=x-rl-control:0X10"),
        [16]
    );
    assert!(parse_control_messages("b=x-rl-control:1").is_empty());
}

/// A host at full offer today: 9 stock messages, the 19 extensions in the
/// host's document order, then the reserved `0x5550`-`0x5557` range. That is
/// more than the old 32-id cap, which dropped the newest ids first (DVR
/// `0x554A`, Quick Suspend `0x554B`, Party Audio `0x554C`); all of them stay.
#[test]
fn a_maximal_offer_keeps_every_control_message() {
    let extensions = [
        0x5508, 0x5539, 0x553A, 0x553B, 0x553C, 0x553D, 0x553E, 0x5540, 0x5542, 0x5543, 0x5544,
        0x5545, 0x5546, 0x5547, 0x5548, 0x5549, 0x554A, 0x554B, 0x554C,
    ];
    let expected: Vec<u16> = (0x5530..=0x5538)
        .chain(extensions)
        .chain(0x5550..=0x5557)
        .collect();
    let line = |ids: &[u16]| {
        ids.iter()
            .map(|id| format!("{id:#x}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let sdp = format!(
        "a=x-rl-control:{}\r\na=x-rl-control:{}\r\na=x-rl-control:{}\r\n",
        line(&expected[..9]),
        line(&expected[9..28]),
        line(&expected[28..]),
    );
    let info = DescribeInfo::parse(&sdp);
    assert_eq!(info.control_messages, expected);
    for newest in [0x554A, 0x554B, 0x554C, 0x5557] {
        assert!(info.control_messages.contains(&newest), "{newest:#x}");
    }
}

#[test]
fn attributes_parse_like_strtoul() {
    assert_eq!(sdp_attribute_u32("a=x:0x10\r\n", "x"), Some(16));
    assert_eq!(sdp_attribute_u32("a=x:-1\r\n", "x"), Some(u32::MAX));
    assert_eq!(sdp_attribute_u32("a=y:1", "x"), None);
}

#[test]
fn main10_alone_never_offers_eight_bit_hevc() {
    let info = DescribeInfo::parse("a=x-rl-hevc-main10:1\r\n");
    let scm = SCM_H264 | SCM_HEVC_MAIN10;
    assert!(!info.hevc);
    assert_eq!(
        info.select_video_format(VIDEO_FORMAT_H265_MAIN10, scm),
        VIDEO_FORMAT_H265_MAIN10
    );
    assert_eq!(
        info.select_video_format(VIDEO_FORMAT_H265, scm),
        VIDEO_FORMAT_H264
    );
    assert_eq!(
        info.select_video_format(VIDEO_FORMAT_H265_MAIN10, SCM_H264),
        VIDEO_FORMAT_H264
    );
    assert_eq!(
        DescribeInfo::parse("").select_video_format(VIDEO_FORMAT_H265_MAIN10, scm),
        VIDEO_FORMAT_H264
    );
}
