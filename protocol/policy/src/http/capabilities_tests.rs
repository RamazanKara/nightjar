//! Unit tests for [`HostCapabilities`], including versioned JSON round-trips and native power/pairing features.

use super::*;

#[test]
fn virtual_display_default_requires_an_explicit_offer_and_working_display() {
    for (offer, capable, ready, expected) in [
        ("", true, true, false),
        ("1", true, true, true),
        ("true", true, true, true),
        ("false", true, true, false),
        ("true", false, true, false),
        ("true", true, false, false),
    ] {
        let field = if offer.is_empty() {
            String::new()
        } else {
            format!("<VirtualDisplayDefault>{offer}</VirtualDisplayDefault>")
        };
        let xml = format!(
            "<root><VirtualDisplayCapable>{capable}</VirtualDisplayCapable><VirtualDisplayDriverReady>{ready}</VirtualDisplayDriverReady>{field}</root>"
        );
        let caps = HostCapabilities::from_server_info_xml(&xml).unwrap();
        assert_eq!(caps.virtual_display_default(), expected);
        let saved = caps.to_versioned_json().unwrap();
        assert_eq!(HostCapabilities::from_versioned_json(&saved), caps);
    }
}

#[test]
fn rubylight_versions() {
    assert_eq!(
        parse_rubylight_version("2.2.21"),
        Some([2, 2, 21, u32::MAX])
    );
    assert_eq!(
        parse_rubylight_version("2.0.0-rc.19"),
        Some([2, 0, 0, 3_000_019])
    );
    assert_eq!(
        parse_rubylight_version("3.0.0-beta.1"),
        Some([3, 0, 0, 2_000_001])
    );
    assert_eq!(
        parse_rubylight_version("3.0.0-alpha.2+abc.1"),
        Some([3, 0, 0, 1_000_002])
    );
    // alpha < beta < rc < release, whatever the numbers.
    let ascending = [
        "3.0.0-alpha.1",
        "3.0.0-alpha.99",
        "3.0.0-beta.1",
        "3.0.0-beta.12",
        "3.0.0-rc.1",
        "3.0.0-rc.30",
        "3.0.0",
    ];
    for pair in ascending.windows(2) {
        assert!(
            parse_rubylight_version(pair[0]).unwrap() < parse_rubylight_version(pair[1]).unwrap(),
            "{pair:?}"
        );
    }
    assert_eq!(
        parse_rubylight_version("2.2.1+abc.1"),
        Some([2, 2, 1, u32::MAX])
    );
    for bad in [
        "",
        "2.2",
        "02.1.1",
        "2.2.1-rc.0",
        "2.2.1+",
        "2.2.1x",
        "3.0.0-beta",
        "3.0.0-beta.0",
        "3.0.0-gamma.1",
    ] {
        assert_eq!(parse_rubylight_version(bad), None, "{bad}");
    }
    assert!(parse_rubylight_version("2.2.1").unwrap() >= HOST_DISPLAY_MODES_VERSION);
    assert!(parse_rubylight_version("2.2.1-rc.3").unwrap() < HOST_DISPLAY_MODES_VERSION);
}

#[test]
fn unknown_hosts_rule_nothing_out() {
    let caps = HostCapabilities::UNKNOWN;
    assert_eq!(caps.family(), Family::Unknown);
    assert!(caps.may_have(Feature::RemoteSessionTiles));
    assert!(!caps.has(Feature::PyroWave));
    assert_eq!(caps.trusted_codec_mode_support(0x0180_0101), 0x0000_0101);
}

/// Sunshine's builds since December 2026 mark MPEG-2 (0x0080_0000) and H.263+ (0x0200_0000) with
/// two of the bits PyroWave hosts use. The reply is written after its `serverinfo` handler.
#[test]
fn sunshines_mpeg2_and_h263_bits_are_not_pyrowave() {
    let sunshine = |more: &str| {
        crate::http::ServerInfo::parse(
            &format!(
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<root status_code=\"200\">\
                 <hostname>Sunshine</hostname><appversion>7.1.431.-1</appversion>\
                 <GfeVersion>3.23.0.74</GfeVersion><uniqueid>5C6D7E8F</uniqueid>\
                 <HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort>\
                 <MaxLumaPixelsHEVC>1869449984</MaxLumaPixelsHEVC><mac>00:00:00:00:00:00</mac>\
                 <LocalIP>127.0.0.1</LocalIP><ServerCodecModeSupport>{}</ServerCodecModeSupport>\
                 <PairStatus>1</PairStatus><currentgame>0</currentgame>\
                 <state>SUNSHINE_SERVER_FREE</state>{more}</root>",
                0x0283_0301
            ),
            47989,
        )
        .unwrap()
    };
    let info = sunshine("");
    assert_eq!(info.server_codec_mode_support, 0x0283_0301);
    assert_eq!(info.trusted_codec_mode_support(), 0x0003_0301);
    assert!(!info.capabilities.may_have(Feature::PyroWave));
    // Vibepollo says it has PyroWave beside the bits: there they keep their meaning.
    let vibepollo = sunshine("<PyroWaveHostLinkMbps>2500</PyroWaveHostLinkMbps>");
    assert_eq!(vibepollo.trusted_codec_mode_support(), 0x0283_0301);
}

#[test]
fn file_transfer_follows_the_native_features_and_permissions() {
    let cases = include_str!("../../../client/tests/fixtures/files/files-capabilities.txt");
    let availability = |name: &str| match name {
        "supported" => Availability::Supported,
        "never" => Availability::Unsupported(None),
        "unknown" => Availability::Unknown,
        "pair" => Availability::Unsupported(Some(Reason::Pair)),
        "update_host" => Availability::Unsupported(Some(Reason::UpdateHost)),
        "file_permission" => Availability::Unsupported(Some(Reason::FilePermission)),
        other => panic!("unknown availability {other}"),
    };
    let (mut count, mut invalid) = (0, 0);
    for line in cases
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let fields: Vec<&str> = line.splitn(4, '|').collect();
        if fields[0] == "invalid" {
            let parsed =
                serde_json::from_str::<super::super::native_types::NativeCapabilities>(fields[2]);
            assert!(parsed.is_err(), "{line}");
            invalid += 1;
            continue;
        }
        let mut caps = super::super::serverinfo::ServerInfo::parse(fields[3], 47989)
            .unwrap()
            .capabilities;
        // Serverinfo alone never decides file transfer on a host with the native API.
        for feature in [Feature::FileUpload, Feature::FileDownload] {
            assert_ne!(
                caps.availability(feature),
                Availability::Supported,
                "{line}"
            );
        }
        if fields[2] != "-" {
            caps = caps.with_native(&serde_json::from_str(fields[2]).unwrap());
        }
        for (feature, expected) in [
            (Feature::FileUpload, fields[0]),
            (Feature::FileDownload, fields[1]),
        ] {
            let expected = availability(expected);
            assert_eq!(caps.availability(feature), expected, "{feature:?} {line}");
            assert_eq!(caps.supported().contains(&feature), expected.is_supported());
        }
        count += 1;
    }
    assert_eq!((count, invalid), (13, 15));
    // Without serverinfo there is nothing to add to.
    let native = serde_json::from_str(
        cases
            .lines()
            .find(|l| l.starts_with("supported|supported|"))
            .unwrap()
            .split('|')
            .nth(2)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        HostCapabilities::UNKNOWN.with_native(&native),
        HostCapabilities::UNKNOWN
    );
}

#[test]
fn jumbo_packets_are_offered_by_a_serverinfo_field_and_zero_means_off() {
    let caps = |field: &str| {
        let xml = format!(
            "<root status_code=\"200\"><uniqueid>uid</uniqueid><state>SUNSHINE_SERVER_FREE</state>\
             <PairStatus>1</PairStatus><RustHostVersion>3.0.0</RustHostVersion>{field}</root>"
        );
        super::super::serverinfo::ServerInfo::parse(&xml, 47989)
            .unwrap()
            .capabilities
    };
    use rubylight_protocol::video_packet::{MAX_VIDEO_PACKET, STOCK_MAX_VIDEO_PACKET};
    assert_eq!(
        caps("<MaxVideoPacket>8192</MaxVideoPacket>").max_video_packet(),
        MAX_VIDEO_PACKET
    );
    assert_eq!(
        caps("<MaxVideoPacket>8160</MaxVideoPacket>").max_video_packet(),
        8160
    );
    assert_eq!(
        caps("<MaxVideoPacket>1424</MaxVideoPacket>").max_video_packet(),
        1424
    );
    assert_eq!(
        caps("<MaxVideoPacket>1420</MaxVideoPacket>").max_video_packet(),
        1408
    );
    assert_eq!(
        caps("<MaxVideoPacket>9000</MaxVideoPacket>").max_video_packet(),
        MAX_VIDEO_PACKET
    );
    assert_eq!(
        caps("<MaxVideoPacket>8193</MaxVideoPacket>").max_video_packet(),
        MAX_VIDEO_PACKET
    );
    assert_eq!(
        caps(&format!(
            "<MaxVideoPacket>{STOCK_MAX_VIDEO_PACKET}</MaxVideoPacket>"
        ))
        .max_video_packet(),
        0
    );
    for field in [
        "<MaxVideoPacket>0</MaxVideoPacket>",
        "<MaxVideoPacket>-16</MaxVideoPacket>",
        "<MaxVideoPacket>x</MaxVideoPacket>",
        "<MaxVideoPacket>999999999999</MaxVideoPacket>",
        "",
    ] {
        assert_eq!(caps(field).max_video_packet(), 0, "{field}");
    }
    assert_eq!(HostCapabilities::UNKNOWN.max_video_packet(), 0);
}

#[test]
fn the_30_extensions_follow_their_serverinfo_bits() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let caps = |field: &str, value: &str| {
        let re = format!("<{field}>{value}</{field}>");
        let start = xml.find(&format!("<{field}>")).unwrap();
        let end = xml[start..].find(&format!("</{field}>")).unwrap() + start + field.len() + 3;
        let xml = format!("{}{re}{}", &xml[..start], &xml[end..]);
        super::super::serverinfo::ServerInfo::parse(&xml, 47989)
            .unwrap()
            .capabilities
    };
    let never = Availability::Unsupported(None);
    for (field, feature, cases) in [
        (
            "HdrFormats",
            Feature::DolbyVision,
            &[
                ("4", true),
                ("8", true),
                ("16", true),
                ("3", false),
                ("x", false),
            ][..],
        ),
        (
            "HdrFormats",
            Feature::Hlg,
            &[
                ("2", true),
                ("131", true),
                ("143", true),
                ("13", false),
                ("128", false),
                ("256", false),
            ],
        ),
        (
            "AudioCodecs",
            Feature::AudioPassthrough,
            &[("2", true), ("4", true), ("8", true), ("1", false)],
        ),
        (
            "AudioLayouts",
            Feature::Surround714,
            &[("8", true), ("7", false)],
        ),
        (
            "FecControlVersion",
            Feature::ClientFec,
            &[("2", true), ("0", false), ("-1", false)],
        ),
        (
            "PipelineRatesVersion",
            Feature::PipelineRates,
            &[("1", true), ("", false)],
        ),
        (
            "SecondScreenVersion",
            Feature::SecondScreen,
            &[("1", true), ("2", true), ("0", false), ("x", false)],
        ),
        (
            "RustHostInternetPlayVersion",
            Feature::InternetPlay,
            &[("1", true), ("0", false), ("", false)],
        ),
        (
            "BandwidthProbeVersion",
            Feature::BandwidthProbe,
            &[("1", true), ("0", false), ("x", false)],
        ),
        (
            "TextInputVersion",
            Feature::TextInput,
            &[("1", true), ("0", false), ("x", false)],
        ),
        (
            "KeyboardLayoutVersion",
            Feature::ClientKeyboardLayout,
            &[("1", true), ("0", false), ("x", false)],
        ),
        (
            "PenBarrelRollVersion",
            Feature::PenBarrelRoll,
            &[("1", true), ("0", false), ("x", false)],
        ),
        (
            "ControllerIdentityVersion",
            Feature::ControllerIdentity,
            &[("1", true), ("0", false), ("x", false)],
        ),
    ] {
        for &(value, supported) in cases {
            let expected = if supported {
                Availability::Supported
            } else {
                never
            };
            assert_eq!(
                caps(field, value).availability(feature),
                expected,
                "{field} {value}"
            );
        }
    }
    let caps = caps("HdrFormats", "15");
    for feature in [
        Feature::UsbForwarding,
        Feature::ImageClipboard,
        Feature::SharedFolders,
        Feature::Coop,
        Feature::MicOnly,
        Feature::SpeakersOnly,
        Feature::ContinueHere,
        Feature::PcRestart,
        Feature::PcShutdown,
        Feature::HostUpdate,
        Feature::PairingApprove,
    ] {
        assert_eq!(
            caps.availability(feature),
            Availability::Unknown,
            "{feature:?}"
        );
    }
    assert!(caps.supported().contains(&Feature::TextInput));
}

#[test]
fn reading_the_native_capabilities_again_drops_what_the_host_stopped_offering() {
    let cases = include_str!("../../../client/tests/fixtures/files/files-capabilities.txt");
    let fields: Vec<&str> = cases
        .lines()
        .find(|l| l.starts_with("supported|supported|"))
        .unwrap()
        .splitn(4, '|')
        .collect();
    let caps = super::super::serverinfo::ServerInfo::parse(fields[3], 47989)
        .unwrap()
        .capabilities;
    let offered = caps.with_native(&serde_json::from_str(fields[2]).unwrap());
    assert!(offered.has(Feature::FileUpload) && offered.has(Feature::FileDownload));
    let withdrawn = fields[2]
        .replace(r#","files.upload","files.download""#, "")
        .replace(r#","file_upload":true,"file_download":true"#, "");
    let withdrawn = offered.with_native(&serde_json::from_str(&withdrawn).unwrap());
    for feature in [Feature::FileUpload, Feature::FileDownload] {
        assert_eq!(
            withdrawn.availability(feature),
            Availability::Unsupported(None)
        );
    }
    // Older 7.9.x hosts advertising retired or unknown features are ignored cleanly.
    let mut legacy_caps: serde_json::Value = serde_json::from_str(fields[2]).unwrap();
    legacy_caps["features"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::Value::String("neural.frame_generation".into()));
    let merged = caps.with_native(&serde_json::from_value(legacy_caps).unwrap());
    assert!(merged.has(Feature::FileUpload) && merged.has(Feature::FileDownload));
}

#[test]
fn only_a_paired_pc_that_says_so_runs_its_desktop() {
    let caps = |paired: u8, field: &str| {
        let xml =
            format!(r#"<root status_code="200"><PairStatus>{paired}</PairStatus>{field}</root>"#);
        HostCapabilities::from_server_info_xml(&xml).unwrap()
    };
    assert!(!HostCapabilities::UNKNOWN.runs_desktop());
    for field in ["", "<GameIsDesktop>0</GameIsDesktop>"] {
        assert!(!caps(1, field).runs_desktop(), "{field:?}");
    }
    assert!(!caps(0, "<GameIsDesktop>1</GameIsDesktop>").runs_desktop());
    let desktop = caps(1, "<GameIsDesktop>1</GameIsDesktop>");
    assert!(desktop.runs_desktop());
    let saved = desktop.to_versioned_json().unwrap();
    assert_eq!(HostCapabilities::from_versioned_json(&saved), desktop);
}

#[test]
fn the_host_says_itself_what_is_missing_for_usb_devices() {
    use Availability::{Supported, Unsupported};
    let native = |usb: &str, listed: bool, permission: bool| {
        let features = if listed { r#""usb""# } else { "" };
        serde_json::from_str(&format!(
            r#"{{"api_version":1,"host":{{"name":"PC","version":"8.3.2","unique_id":"1"}},
            "features":[{features}],"permissions":{{"list":true,"view":true,"launch":true,
            "host_control":false,"usb":{permission}}}{usb}}}"#
        ))
        .unwrap()
    };
    let caps = HostCapabilities::from_server_info_xml(
        r#"<root status_code="200"><PairStatus>1</PairStatus><RustHostVersion>8.3.2</RustHostVersion><NativeApiVersion>1</NativeApiVersion></root>"#,
    )
    .unwrap();
    let setup = Unsupported(Some(Reason::UsbSetup));
    let permission = Unsupported(Some(Reason::UsbPermission));
    let state = |name: &str| format!(r#","usb":{{"version":2,"state":"{name}"}}"#);
    for (usb, listed, permitted, expected) in [
        (state("ready"), true, true, Supported),
        (state("needs_setup"), false, true, setup),
        (state("setting_up"), false, true, setup),
        (state("needs_restart"), true, true, setup),
        (state("needs_administrator"), false, true, setup),
        (state("off"), false, true, setup),
        (state("not_allowed"), true, false, permission),
        // A newer host's state: what it lists decides, as with a host that tells none.
        (state("next_year"), true, true, Supported),
        (state("next_year"), false, true, Unsupported(None)),
        (String::new(), true, true, Supported),
        (String::new(), true, false, permission),
        (String::new(), false, true, Unsupported(None)),
    ] {
        let read = caps.with_native(&native(&usb, listed, permitted));
        assert_eq!(
            read.availability(Feature::UsbForwarding),
            expected,
            "{usb} listed={listed}"
        );
        // Android keeps the evidence as JSON between its calls.
        let evidence = read.evidence().unwrap();
        assert_eq!(
            Evidence::from_versioned_json(&evidence.to_versioned_json()).as_ref(),
            Some(evidence)
        );
    }
}

#[test]
fn quit_uses_paired_evidence_and_never_chooses_another_game() {
    let identity = "42.30e6ba23-1050-46c1-8c28-994183afe3e0.2";
    let caps = |paired: u8, value: &str| {
        let xml = format!(
            r#"<root status_code="200"><PairStatus>{paired}</PairStatus><GameQuitTarget>{value}</GameQuitTarget></root>"#
        );
        HostCapabilities::from_server_info_xml(&xml).unwrap()
    };
    assert_eq!(HostCapabilities::UNKNOWN.confirmed_quit(42).unwrap(), None);
    assert!(!caps(0, identity).targeted_quit());
    assert_eq!(caps(0, identity).quit_target(), None);
    let known = caps(1, identity);
    assert_eq!(
        known.confirmed_quit(42).unwrap().unwrap().to_string(),
        identity
    );
    assert!(known.confirmed_quit(43).is_err());
    let saved = known.to_versioned_json().unwrap();
    assert_eq!(HostCapabilities::from_versioned_json(&saved), known);
    for unavailable in [
        "none",
        "",
        "separate",
        "42.30e6ba23-1050-46c1-8c28-994183afe3e0.stream",
        "42.no-run.0",
        "42.30e6ba23-1050-46c1-8c28-994183afe3e0.2x",
    ] {
        let supported = caps(1, unavailable);
        assert!(supported.targeted_quit());
        assert!(supported.quit_target().is_none());
        assert!(supported.confirmed_quit(42).is_err());
    }
}

#[test]
fn versioned_json_round_trip_and_validation() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let caps = HostCapabilities::from_server_info_xml(xml).unwrap();
    let json = caps.to_versioned_json().unwrap();
    let restored = HostCapabilities::from_versioned_json(&json);
    assert_eq!(caps, restored);

    // Cached JSON written by older Nightjar builds may carry retired boolean flags; ignore them cleanly.
    let mut legacy: serde_json::Value = serde_json::from_str(&json).unwrap();
    legacy
        .as_object_mut()
        .unwrap()
        .insert("neuralOffered".into(), serde_json::Value::Bool(true));
    assert_eq!(
        HostCapabilities::from_versioned_json(&legacy.to_string()),
        caps
    );

    assert_eq!(HostCapabilities::UNKNOWN.to_versioned_json(), None);
    for damaged in [
        "",
        "{",
        "[]",
        "{\"v\":2}",
        "{\"v\":1}",
        &json.replace("\"v\":1", "\"v\":99"),
        &json.replace("117506048", "4294967296"),
        &json.replace("\"3.1.0\"", "\"\""),
    ] {
        assert_eq!(
            HostCapabilities::from_versioned_json(damaged),
            HostCapabilities::UNKNOWN,
            "{damaged}"
        );
    }
}

#[test]
fn power_update_and_pairing_approve_follow_native_permissions() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let base = HostCapabilities::from_server_info_xml(xml).unwrap();
    let native_json = r#"{"api_version":1,"host":{"name":"RL","version":"3.1.0","unique_id":"rl"},"features":["power.restart","power.shutdown","update","pairing.approve"],"permissions":{"list":true,"view":true,"launch":true,"host_control":false,"restart_shutdown":false,"pairing_approve":false}}"#;
    let caps = base.with_native(&serde_json::from_str(native_json).unwrap());
    assert_eq!(
        caps.availability(Feature::PcRestart),
        Availability::Unsupported(Some(Reason::RestartShutdownPermission))
    );
    assert_eq!(
        caps.availability(Feature::PcShutdown),
        Availability::Unsupported(Some(Reason::RestartShutdownPermission))
    );
    assert_eq!(
        caps.availability(Feature::HostUpdate),
        Availability::Unsupported(None)
    );
    assert_eq!(
        caps.availability(Feature::PairingApprove),
        Availability::Unsupported(Some(Reason::PairingApprovePermission))
    );

    let granted = native_json.replace("\"host_control\":false", "\"host_control\":true");
    let caps = base.with_native(&serde_json::from_str(&granted).unwrap());
    assert!(caps.has(Feature::HostUpdate));
    assert!(caps.has(Feature::PairingApprove));
    assert_eq!(
        caps.availability(Feature::PcRestart),
        Availability::Unsupported(Some(Reason::RestartShutdownPermission))
    );

    let restart_granted =
        granted.replace("\"restart_shutdown\":false", "\"restart_shutdown\":true");
    let caps = base.with_native(&serde_json::from_str(&restart_granted).unwrap());
    assert!(caps.has(Feature::PcRestart));
    assert!(caps.has(Feature::PcShutdown));
    assert_eq!(
        HostCapabilities::from_versioned_json(&caps.to_versioned_json().unwrap()),
        caps
    );
}

#[test]
fn motion_cover_follows_its_serverinfo_version() {
    let caps = |field: &str| {
        let xml = format!(
            "<root status_code=\"200\"><appversion>7.1.431.-1</appversion><uniqueid>u</uniqueid>\
             <state>SUNSHINE_SERVER_FREE</state><currentgame>0</currentgame>\
             <PairStatus>1</PairStatus>\
             <RustHostVersion>8.0.2</RustHostVersion>{field}</root>"
        );
        super::super::serverinfo::ServerInfo::parse(&xml, 47989)
            .unwrap()
            .capabilities
    };
    let offered = caps("<MotionCoverVersion>1</MotionCoverVersion>");
    assert!(offered.has(Feature::MotionCover) && !offered.has(Feature::FrameWarp));
    // A later version only adds to the messages.
    assert!(caps("<MotionCoverVersion>2</MotionCoverVersion>").has(Feature::MotionCover));
    for older in ["", "<MotionCoverVersion>0</MotionCoverVersion>"] {
        assert!(!caps(older).has(Feature::MotionCover), "{older}");
    }
    let json = offered.to_versioned_json().unwrap();
    assert!(HostCapabilities::from_versioned_json(&json).has(Feature::MotionCover));
}

#[test]
fn frame_warp_needs_frame_warp_protocol_2() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let caps = |extra: &str| {
        let xml = xml.replacen("</root>", &format!("{extra}</root>"), 1);
        super::super::serverinfo::ServerInfo::parse(&xml, 47989)
            .unwrap()
            .capabilities
    };
    let update = Availability::Unsupported(Some(Reason::UpdateHost));
    let absent = caps("").availability(Feature::FrameWarp);
    assert!(!absent.is_supported());
    for (field, expected) in [
        (
            "<FrameWarpProtocol>2</FrameWarpProtocol>",
            Availability::Supported,
        ),
        (
            "<FrameWarpProtocol>3</FrameWarpProtocol>",
            Availability::Supported,
        ),
        // A 7.0 host that also lists the old field for some reason still runs Frame Warp 2.
        (
            "<FrameWarpVersion>1</FrameWarpVersion><FrameWarpProtocol>2</FrameWarpProtocol>",
            Availability::Supported,
        ),
        // A host before 7.0: Frame Warp needs the current version there.
        ("<FrameWarpVersion>1</FrameWarpVersion>", update),
        ("<FrameWarpVersion>2</FrameWarpVersion>", update),
        ("<FrameWarpProtocol>1</FrameWarpProtocol>", absent),
        ("<FrameWarpProtocol>bad</FrameWarpProtocol>", absent),
        ("<FrameWarpVersion>bad</FrameWarpVersion>", absent),
    ] {
        assert_eq!(
            caps(field).availability(Feature::FrameWarp),
            expected,
            "{field}"
        );
    }
    // Stored capabilities keep both fields.
    let stored = caps("<FrameWarpVersion>1</FrameWarpVersion>");
    assert_eq!(
        HostCapabilities::from_versioned_json(&stored.to_versioned_json().unwrap()),
        stored
    );
}

#[test]
fn quick_suspend_needs_the_serverinfo_field_the_native_feature_and_launch_or_host_control() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let native = |features: &str, launch: bool, host_control: bool| {
        serde_json::from_str::<NativeCapabilities>(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"7.0.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":true,"launch":{launch},"host_control":{host_control}}}}}"#
        ))
        .unwrap()
    };
    // The setting off: neither the field nor the feature.
    let off = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert_eq!(
        off.availability(Feature::QuickSuspend),
        Availability::Unsupported(None)
    );
    let listed = r#""session.quick_suspend""#;
    assert!(
        !off.with_native(&native(listed, true, false))
            .has(Feature::QuickSuspend)
    );
    // On: known once the native capabilities answer.
    let on_xml = xml.replace(
        "</root>",
        "<QuickSuspendVersion>1</QuickSuspendVersion></root>",
    );
    let on = HostCapabilities::from_server_info_xml(&on_xml).unwrap();
    assert_eq!(
        on.availability(Feature::QuickSuspend),
        Availability::Unknown
    );
    assert!(
        on.with_native(&native(listed, true, false))
            .has(Feature::QuickSuspend)
    );
    assert!(
        on.with_native(&native(listed, false, true))
            .has(Feature::QuickSuspend)
    );
    assert!(
        !on.with_native(&native(listed, false, false))
            .has(Feature::QuickSuspend)
    );
    assert!(
        !on.with_native(&native("", true, true))
            .has(Feature::QuickSuspend)
    );
    let targeted = r#""session.targeted_quit""#;
    let announced = HostCapabilities::from_server_info_xml(
        &xml.replace("</root>", "<GameQuitTarget>none</GameQuitTarget></root>"),
    )
    .unwrap();
    let supports = |caps: &HostCapabilities, features, launch, control| {
        caps.with_native(&native(features, launch, control))
            .has(Feature::TargetedQuit)
    };
    assert!(supports(&announced, targeted, true, true));
    assert!(!supports(&off, targeted, true, true));
    let incomplete = off.with_native(&native(targeted, true, true));
    assert!(incomplete.targeted_quit());
    assert!(incomplete.confirmed_quit(42).is_err());
    assert!(!supports(&announced, targeted, true, false));
    assert!(!supports(&announced, targeted, false, true));
    assert!(!supports(&announced, "", true, true));
    let end = r#""session.targeted_end""#;
    let restore = |caps: &HostCapabilities, features, launch, control| {
        caps.with_native(&native(features, launch, control))
            .has(Feature::TargetedEnd)
    };
    assert!(restore(&announced, end, true, false));
    assert!(!restore(&announced, end, false, true));
    assert!(!restore(&announced, targeted, true, true));
    assert!(!restore(&off, end, true, true));
    let both = r#""session.quick_suspend","session.pause_and_play""#;
    let switch = |features, launch, control| {
        on.with_native(&native(features, launch, control))
            .has(Feature::PauseAndPlay)
    };
    assert!(switch(both, true, false));
    assert!(!switch(both, false, true));
    assert!(!switch(listed, true, true));
    assert!(!switch(r#""session.pause_and_play""#, true, false));
    assert!(
        !off.with_native(&native(both, true, true))
            .has(Feature::PauseAndPlay)
    );
    // The cache keeps it.
    let cached = on.with_native(&native(listed, true, false));
    let json = cached.to_versioned_json().unwrap();
    assert!(HostCapabilities::from_versioned_json(&json).has(Feature::QuickSuspend));
}

#[test]
fn stream_dvr_needs_the_serverinfo_field_and_the_native_feature() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let native = |features: &str| -> NativeCapabilities {
        let json = format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"7.0.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":true,"launch":true,"host_control":false,"restart_shutdown":false,"pairing_approve":false}}}}"#
        );
        serde_json::from_str(&json).unwrap()
    };
    // A host without the field keeps no clips, whatever its native API lists.
    let older = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert_eq!(older.availability(Feature::StreamDvr), Availability::NEVER);
    let older_native = older.with_native(&native(r#""stream.dvr""#));
    assert!(!older_native.has(Feature::StreamDvr));

    let with_field = xml.replace("</root>", "<StreamDvrVersion>1</StreamDvrVersion></root>");
    let dvr = HostCapabilities::from_server_info_xml(&with_field).unwrap();
    assert_eq!(
        dvr.availability(Feature::StreamDvr),
        Availability::Unknown,
        "known only once the native API answered"
    );
    let offered = dvr.with_native(&native(r#""stream.dvr""#));
    assert!(offered.has(Feature::StreamDvr));
    let not_listed = dvr.with_native(&native(r#""library""#));
    assert_eq!(
        not_listed.availability(Feature::StreamDvr),
        Availability::NEVER
    );
    let zero = xml.replace("</root>", "<StreamDvrVersion>0</StreamDvrVersion></root>");
    let zero = HostCapabilities::from_server_info_xml(&zero).unwrap();
    assert!(
        !zero
            .with_native(&native(r#""stream.dvr""#))
            .has(Feature::StreamDvr)
    );
    // Stored capabilities keep both halves.
    let back = HostCapabilities::from_versioned_json(&offered.to_versioned_json().unwrap());
    assert!(back.has(Feature::StreamDvr));
}

#[test]
fn away_wake_relay_needs_the_serverinfo_field_and_the_native_feature() {
    let on =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-files-serverinfo.xml");
    let off =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let native = |features: &str, launch: bool, host_control: bool| -> NativeCapabilities {
        serde_json::from_str(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"7.0.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":true,"launch":{launch},"host_control":{host_control}}}}}"#
        ))
        .unwrap()
    };
    let base = HostCapabilities::from_server_info_xml(on).unwrap();
    assert_eq!(
        base.availability(Feature::AwayWakeRelay),
        Availability::Unknown
    );
    let listed = r#""wake.relay""#;
    assert!(
        base.with_native(&native(listed, true, false))
            .has(Feature::AwayWakeRelay)
    );
    assert!(
        base.with_native(&native(listed, false, true))
            .has(Feature::AwayWakeRelay)
    );
    // Without either permission the host refuses the bundle, so it is not offered.
    assert_eq!(
        base.with_native(&native(listed, false, false))
            .availability(Feature::AwayWakeRelay),
        Availability::NEVER
    );
    assert_eq!(
        base.with_native(&native(r#""library""#, true, true))
            .availability(Feature::AwayWakeRelay),
        Availability::NEVER
    );
    // A host without the serverinfo field (or with the setting off) never offers it, whatever
    // its native API lists.
    let old = HostCapabilities::from_server_info_xml(off).unwrap();
    assert!(
        !old.with_native(&native(listed, true, true))
            .has(Feature::AwayWakeRelay)
    );
    let wakes = base.with_native(&native(listed, true, false));
    let restored = HostCapabilities::from_versioned_json(&wakes.to_versioned_json().unwrap());
    assert!(restored.has(Feature::AwayWakeRelay));
}

#[test]
fn stream_doctor_v2_needs_the_native_feature_and_view_or_launch() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let native = |features: &str, view: bool, launch: bool| {
        serde_json::from_str::<NativeCapabilities>(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"7.0.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":{view},"launch":{launch},"host_control":false}}}}"#
        ))
        .unwrap()
    };
    let host = HostCapabilities::from_server_info_xml(xml).unwrap();
    let listed = r#""stream.doctor_v2""#;
    assert!(
        host.with_native(&native(listed, true, false))
            .has(Feature::StreamDoctorV2)
    );
    assert!(
        host.with_native(&native(listed, false, true))
            .has(Feature::StreamDoctorV2)
    );
    assert!(
        !host
            .with_native(&native(listed, false, false))
            .has(Feature::StreamDoctorV2)
    );
    assert!(
        !host
            .with_native(&native("", true, true))
            .has(Feature::StreamDoctorV2)
    );
    let json = host
        .with_native(&native(listed, true, true))
        .to_versioned_json()
        .unwrap();
    assert!(HostCapabilities::from_versioned_json(&json).has(Feature::StreamDoctorV2));
}

#[test]
fn headphone_surround_needs_only_the_native_feature() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let host = HostCapabilities::from_server_info_xml(xml).unwrap();
    let native = |features: &str| {
        serde_json::from_str::<NativeCapabilities>(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"7.0.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":false,"launch":true,"host_control":false}}}}"#
        ))
        .unwrap()
    };
    assert!(!host.has(Feature::HeadphoneSurround));
    assert!(
        !host
            .with_native(&native(r#""audio.night_mode""#))
            .has(Feature::HeadphoneSurround)
    );
    let offered = host.with_native(&native(r#""audio.headphone_surround""#));
    assert!(offered.has(Feature::HeadphoneSurround));
    let json = offered.to_versioned_json().unwrap();
    assert!(HostCapabilities::from_versioned_json(&json).has(Feature::HeadphoneSurround));
}

#[test]
fn launch_curtain_needs_the_serverinfo_field_or_the_native_feature() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let native = |features: &str| {
        serde_json::from_str::<NativeCapabilities>(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"7.0.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":true,"launch":true,"host_control":false}}}}"#
        ))
        .unwrap()
    };
    let off = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert_eq!(
        off.availability(Feature::LaunchCurtain),
        Availability::Unsupported(None)
    );
    assert!(!off.with_native(&native("")).has(Feature::LaunchCurtain));
    assert!(
        off.with_native(&native(r#""session.launch_curtain""#))
            .has(Feature::LaunchCurtain)
    );
    // Known from serverinfo alone, before a launch.
    let on_xml = xml.replace(
        "</root>",
        "<LaunchCurtainVersion>1</LaunchCurtainVersion></root>",
    );
    let on = HostCapabilities::from_server_info_xml(&on_xml).unwrap();
    assert!(on.has(Feature::LaunchCurtain));
    let json = on.to_versioned_json().unwrap();
    assert!(HostCapabilities::from_versioned_json(&json).has(Feature::LaunchCurtain));
}

#[test]
fn party_audio_needs_the_serverinfo_field_and_the_native_feature() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let native = |features: &str| -> NativeCapabilities {
        serde_json::from_str(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"7.0.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":true,"launch":true,"host_control":false}}}}"#
        ))
        .unwrap()
    };
    let older = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert_eq!(older.availability(Feature::PartyAudio), Availability::NEVER);
    assert!(
        !older
            .with_native(&native(r#""audio.party""#))
            .has(Feature::PartyAudio)
    );

    let with_field = xml.replace("</root>", "<PartyAudioVersion>1</PartyAudioVersion></root>");
    let party = HostCapabilities::from_server_info_xml(&with_field).unwrap();
    assert_eq!(
        party.availability(Feature::PartyAudio),
        Availability::Unknown
    );
    let offered = party.with_native(&native(r#""audio.party""#));
    assert!(offered.has(Feature::PartyAudio));
    assert_eq!(
        party
            .with_native(&native(r#""library""#))
            .availability(Feature::PartyAudio),
        Availability::NEVER
    );
    let zero = xml.replace("</root>", "<PartyAudioVersion>0</PartyAudioVersion></root>");
    let zero = HostCapabilities::from_server_info_xml(&zero).unwrap();
    assert!(
        !zero
            .with_native(&native(r#""audio.party""#))
            .has(Feature::PartyAudio)
    );
    let restored = HostCapabilities::from_versioned_json(&offered.to_versioned_json().unwrap());
    assert!(restored.has(Feature::PartyAudio));
}

#[test]
fn large_cursor_requests_need_cursor_shape_version_2() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let v2 = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert!(v2.cursor_shape_large());
    assert_eq!(v2.native_features() & 4, 4);
    let v1 = xml.replace(
        "<CursorShapeVersion>2</CursorShapeVersion>",
        "<CursorShapeVersion>1</CursorShapeVersion>",
    );
    let v1 = HostCapabilities::from_server_info_xml(&v1).unwrap();
    assert!(!v1.cursor_shape_large());
    assert_eq!(v1.native_features() & 4, 0);
    assert!(v1.has(Feature::CursorShape), "version 1 still sends shapes");
    assert!(!v2.has(Feature::AutomaticMouse) && !v2.cursor_state());
}

#[test]
fn one_byte_server_commands_match_rubylight_hosts() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    assert!(
        HostCapabilities::from_server_info_xml(xml)
            .unwrap()
            .one_byte_server_commands()
    );
    let apollo = HostCapabilities::from_server_info_xml(
        "<root status_code=\"200\"><Permission>255</Permission><ServerCmd>1</ServerCmd></root>",
    )
    .unwrap();
    assert!(!apollo.one_byte_server_commands());
    assert!(!HostCapabilities::UNKNOWN.one_byte_server_commands());
}

#[test]
fn protocol_extension_capability_predicates_match_host_evidence() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let rl = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert!(rl.supports_client_wireless_hint());
    assert!(!rl.may_probe_foundation_abr());
    assert!(rl.uses_legacy_vrr_query());
    assert!(rl.receives_display_caps_in_stream());
    assert!(rl.supports_confirm_replace_query());
    assert!(rl.supports_clipboard_sync_query());

    let sunshine = HostCapabilities::from_server_info_xml(
        "<root status_code=\"200\"><appversion>7.1.431.-1</appversion></root>",
    )
    .unwrap();
    let apollo = HostCapabilities::from_server_info_xml(
        "<root status_code=\"200\"><appversion>7.1.431.-1</appversion><Permission>255</Permission><ServerCommand>Sleep</ServerCommand></root>",
    )
    .unwrap();
    let vibepollo = HostCapabilities::from_server_info_xml(include_str!(
        "../../../../app/src/test/resources/protocol/vibepollo-serverinfo.xml"
    ))
    .unwrap();
    let gamestream = HostCapabilities::from_server_info_xml(
        "<root status_code=\"200\"><appversion>7.1.431.0</appversion><state>MJOLNIR_STATE_SERVER_FREE</state></root>",
    )
    .unwrap();
    // Mixed evidence: GameStream (`MJOLNIR`) wins over a stray `RustHostVersion` tag,
    // matching `Evidence::family()`'s precedence.
    let mixed_gamestream = HostCapabilities::from_server_info_xml(
        "<root status_code=\"200\"><appversion>7.1.431.0</appversion><state>MJOLNIR_STATE_SERVER_FREE</state><RustHostVersion>7.0.0</RustHostVersion></root>",
    )
    .unwrap();
    assert_eq!(sunshine.family(), Family::Sunshine);
    assert_eq!(apollo.family(), Family::Apollo);
    assert_eq!(vibepollo.family(), Family::Vibepollo);
    assert!(vibepollo.has(Feature::RuntimeBitrate));
    assert_eq!(gamestream.family(), Family::GameStream);
    assert_eq!(mixed_gamestream.family(), Family::GameStream);

    for (label, caps, expect_abr) in [
        ("sunshine", &sunshine, true),
        ("apollo", &apollo, true),
        ("vibepollo", &vibepollo, false),
        ("gamestream", &gamestream, true),
        ("mixed_gamestream", &mixed_gamestream, true),
    ] {
        assert!(!caps.one_byte_server_commands(), "{label}");
        assert!(!caps.supports_client_wireless_hint(), "{label}");
        assert_eq!(caps.may_probe_foundation_abr(), expect_abr, "{label}");
        assert!(!caps.uses_legacy_vrr_query(), "{label}");
        assert!(!caps.receives_display_caps_in_stream(), "{label}");
        assert!(!caps.supports_confirm_replace_query(), "{label}");
        assert!(!caps.supports_clipboard_sync_query(), "{label}");
    }
    assert!(HostCapabilities::UNKNOWN.may_probe_foundation_abr());
}

#[test]
fn automatic_mouse_needs_cursor_shape_version_3() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let v3 = xml.replace(
        "<CursorShapeVersion>2</CursorShapeVersion>",
        "<CursorShapeVersion>3</CursorShapeVersion>",
    );
    let v3 = HostCapabilities::from_server_info_xml(&v3).unwrap();
    assert!(v3.has(Feature::AutomaticMouse));
    assert!(v3.cursor_state() && v3.cursor_shape_large());
    assert_eq!(v3.native_features() & 0b1100, 0b1100);
    let restored = HostCapabilities::from_versioned_json(&v3.to_versioned_json().unwrap());
    assert!(
        restored.has(Feature::AutomaticMouse),
        "kept with the PC's stored capabilities"
    );
}

#[test]
fn workstation_workspaces_needs_the_current_native_listing_and_live_view_permission() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let native = |features: &str, view: bool, launch: bool, host_control: bool| {
        serde_json::from_str::<NativeCapabilities>(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"8.0.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":{view},"launch":{launch},"host_control":{host_control}}}}}"#
        ))
        .unwrap()
    };
    let listed = r#""workstation.workspaces.v1""#;
    let base = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert_eq!(
        base.availability(Feature::WorkstationWorkspaces),
        Availability::Unknown,
        "known only once the paired native capabilities answered"
    );

    // Advertised: the exact current native listing plus View streams.
    let advertised = native(listed, true, false, false);
    assert!(advertised.offers_workstation_workspaces());
    let offered = base.with_native(&advertised);
    assert!(offered.has(Feature::WorkstationWorkspaces));
    let restored = HostCapabilities::from_versioned_json(&offered.to_versioned_json().unwrap());
    assert!(!restored.has(Feature::WorkstationWorkspaces));
    let mut stale: serde_json::Value =
        serde_json::from_str(&offered.to_versioned_json().unwrap()).unwrap();
    assert!(stale.get("workstationWorkspacesOffered").is_none());
    stale["workstationWorkspacesOffered"] = true.into();
    assert!(
        !HostCapabilities::from_versioned_json(&stale.to_string())
            .has(Feature::WorkstationWorkspaces)
    );
    let mut wrong_version = native(listed, true, true, true);
    wrong_version.capabilities.api_version = 0;
    assert!(!wrong_version.offers_workstation_workspaces());
    assert!(
        !base
            .with_native(&wrong_version)
            .has(Feature::WorkstationWorkspaces)
    );

    // Unsupported: gaming grants alone never enable it without the current listing.
    assert_eq!(
        base.with_native(&native("", true, true, true))
            .availability(Feature::WorkstationWorkspaces),
        Availability::Unsupported(None)
    );
    // A non-Rubylight host that really serves the paired native v1 API and lists it still gates
    // only on the listing and View, never on the host's brand.
    let other_host = HostCapabilities::from_server_info_xml(
        "<root status_code=\"200\"><appversion>7.1.431.-1</appversion><uniqueid>u</uniqueid>\
         <PairStatus>1</PairStatus><Permission>4294967295</Permission>\
         <NativeApiVersion>1</NativeApiVersion></root>",
    )
    .unwrap();
    assert!(
        other_host
            .with_native(&native(listed, true, false, false))
            .has(Feature::WorkstationWorkspaces)
    );
    assert_eq!(
        HostCapabilities::UNKNOWN.availability(Feature::WorkstationWorkspaces),
        Availability::Unknown
    );
    let no_native_api = HostCapabilities::from_server_info_xml(include_str!(
        "../../../../app/src/test/resources/protocol/sunshine-serverinfo.xml"
    ))
    .unwrap();
    assert_eq!(
        no_native_api
            .with_native(&native(listed, true, true, true))
            .availability(Feature::WorkstationWorkspaces),
        Availability::Unsupported(None)
    );

    // Permission lost: the feature stays listed but live View is withdrawn; Launch and Host
    // control do not substitute for it.
    let no_view = native(listed, false, true, true);
    assert!(!no_view.offers_workstation_workspaces());
    let lost_view = base.with_native(&no_view);
    assert_eq!(
        lost_view.availability(Feature::WorkstationWorkspaces),
        Availability::Unsupported(Some(Reason::ViewPermission))
    );
    assert!(!lost_view.has(Feature::WorkstationWorkspaces));
    // A refreshed listing that withdraws the feature also disables it.
    let withdrawn_caps = native("", true, true, true);
    assert!(!withdrawn_caps.offers_workstation_workspaces());
    let withdrawn = offered.with_native(&withdrawn_caps);
    assert_eq!(
        withdrawn.availability(Feature::WorkstationWorkspaces),
        Availability::Unsupported(None)
    );
}

#[test]
fn gamepad_override_version_round_trips_and_is_capability_gated() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let absent = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert_eq!(
        absent.availability(Feature::GamepadOverride),
        Availability::Unsupported(None)
    );
    for version in ["1", "2"] {
        let with_field = xml.replace(
            "</root>",
            &format!("<GamepadOverrideVersion>{version}</GamepadOverrideVersion></root>"),
        );
        let offered = HostCapabilities::from_server_info_xml(&with_field).unwrap();
        assert!(offered.has(Feature::GamepadOverride), "{version}");
        let restored = HostCapabilities::from_versioned_json(&offered.to_versioned_json().unwrap());
        assert_eq!(restored, offered);
        assert!(restored.has(Feature::GamepadOverride), "{version}");
    }
    for bad in ["0", "-1", "bad", "", "65536"] {
        let with_bad = xml.replace(
            "</root>",
            &format!("<GamepadOverrideVersion>{bad}</GamepadOverrideVersion></root>"),
        );
        let caps = HostCapabilities::from_server_info_xml(&with_bad).unwrap();
        assert_eq!(
            caps.availability(Feature::GamepadOverride),
            Availability::Unsupported(None),
            "{bad}"
        );
    }
    // Unrecognized hosts stay Unknown; HostCapabilities::UNKNOWN stays Unknown.
    let unknown_host = HostCapabilities::from_server_info_xml(
        "<root status_code=\"200\"><appversion>7.1.431.0</appversion></root>",
    )
    .unwrap();
    assert_eq!(
        unknown_host.availability(Feature::GamepadOverride),
        Availability::Unknown
    );
    assert_eq!(
        HostCapabilities::UNKNOWN.availability(Feature::GamepadOverride),
        Availability::Unknown
    );
    // Stored JSON from before gamepadOverrideVersion existed still loads cleanly.
    let older_json = absent
        .to_versioned_json()
        .unwrap()
        .replace(",\"gamepadOverrideVersion\":-1", "")
        .replace("\"gamepadOverrideVersion\":-1,", "");
    assert!(!older_json.contains("gamepadOverrideVersion"));
    let older = HostCapabilities::from_versioned_json(&older_json);
    assert_eq!(
        older.availability(Feature::GamepadOverride),
        Availability::Unsupported(None)
    );
}

#[test]
fn pairing_guide_is_available_unpaired_only_from_the_known_serverinfo_version() {
    let parse = |fields: &str| {
        HostCapabilities::from_server_info_xml(&format!(
            "<root status_code=\"200\">{fields}</root>"
        ))
        .unwrap()
    };
    // Unpaired without permissions still reads the exact known version as informational copy.
    for host in [
        "<PairingGuide>1</PairingGuide>",
        "<PairStatus>0</PairStatus><Permission>0</Permission><RustHostVersion>3.1.0</RustHostVersion><PairingGuide>1</PairingGuide>",
        "<appversion>7.1.431.-1</appversion><PairingGuide>1</PairingGuide>",
    ] {
        let caps = parse(host);
        assert_eq!(
            caps.availability(Feature::PairingGuide),
            Availability::Supported,
            "{host}"
        );
        assert!(caps.has(Feature::PairingGuide), "{host}");
        let stored = caps.to_versioned_json().unwrap();
        assert_eq!(
            HostCapabilities::from_versioned_json(&stored).availability(Feature::PairingGuide),
            Availability::Supported,
            "{host}"
        );
    }
    // Absent, malformed and zero versions stay generic rather than claiming guidance.
    let host = "<RustHostVersion>3.1.0</RustHostVersion>";
    for bad in [
        "",
        "<PairingGuide>0</PairingGuide>",
        "<PairingGuide>-1</PairingGuide>",
        "<PairingGuide>bad</PairingGuide>",
        "<PairingGuide>+1</PairingGuide>",
        "<PairingGuide>01</PairingGuide>",
        "<PairingGuide>1<Version/></PairingGuide>",
        "<PairingGuide>0</PairingGuide><PairingGuide>1</PairingGuide>",
        "<PairingGuide>1</PairingGuide><PairingGuide>1</PairingGuide>",
        "<PairingGuide>1</PairingGuide><PairingGuide>0</PairingGuide>",
        "<PairingGuide></PairingGuide>",
        "<PairingGuide>65536</PairingGuide>",
    ] {
        let caps = parse(&format!("{host}{bad}"));
        assert_eq!(
            caps.availability(Feature::PairingGuide),
            Availability::Unsupported(None),
            "{bad}"
        );
        assert!(!caps.has(Feature::PairingGuide), "{bad}");
    }
    // A newer version is never inferred as supported by this client.
    let newer = parse(&format!("{host}<PairingGuide>2</PairingGuide>"));
    assert_eq!(
        newer.availability(Feature::PairingGuide),
        Availability::Unsupported(None)
    );
    assert!(!newer.has(Feature::PairingGuide));
    assert_eq!(
        parse("<appversion>7.1.431.0</appversion>").availability(Feature::PairingGuide),
        Availability::Unknown
    );
    assert_eq!(
        HostCapabilities::UNKNOWN.availability(Feature::PairingGuide),
        Availability::Unknown
    );
    // Stored JSON from before pairingGuideVersion existed still loads as generic.
    let offered = parse(&format!("{host}<PairingGuide>1</PairingGuide>"))
        .to_versioned_json()
        .unwrap();
    let older = offered
        .replace(",\"pairingGuideVersion\":1", "")
        .replace("\"pairingGuideVersion\":1,", "");
    assert!(!older.contains("pairingGuideVersion"));
    assert_eq!(
        HostCapabilities::from_versioned_json(&older).availability(Feature::PairingGuide),
        Availability::Unsupported(None)
    );
}

#[test]
fn wifi_keepawake_version_round_trips_and_is_capability_gated() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let absent = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert_eq!(
        absent.availability(Feature::WifiKeepAwake),
        Availability::Unsupported(None)
    );
    for version in ["1", "2"] {
        let with_field = xml.replace(
            "</root>",
            &format!("<WifiKeepAwakeVersion>{version}</WifiKeepAwakeVersion></root>"),
        );
        let offered = HostCapabilities::from_server_info_xml(&with_field).unwrap();
        assert!(offered.has(Feature::WifiKeepAwake), "{version}");
        let restored = HostCapabilities::from_versioned_json(&offered.to_versioned_json().unwrap());
        assert_eq!(restored, offered);
        assert!(restored.has(Feature::WifiKeepAwake), "{version}");
    }
    for bad in ["0", "-1", "bad", "", "65536"] {
        let with_bad = xml.replace(
            "</root>",
            &format!("<WifiKeepAwakeVersion>{bad}</WifiKeepAwakeVersion></root>"),
        );
        let caps = HostCapabilities::from_server_info_xml(&with_bad).unwrap();
        assert_eq!(
            caps.availability(Feature::WifiKeepAwake),
            Availability::Unsupported(None),
            "{bad}"
        );
    }
    let unknown_host = HostCapabilities::from_server_info_xml(
        "<root status_code=\"200\"><appversion>7.1.431.0</appversion></root>",
    )
    .unwrap();
    assert_eq!(
        unknown_host.availability(Feature::WifiKeepAwake),
        Availability::Unknown
    );
    assert_eq!(
        HostCapabilities::UNKNOWN.availability(Feature::WifiKeepAwake),
        Availability::Unknown
    );
    let older_json = absent
        .to_versioned_json()
        .unwrap()
        .replace(",\"wifiKeepAwakeVersion\":-1", "")
        .replace("\"wifiKeepAwakeVersion\":-1,", "");
    assert!(!older_json.contains("wifiKeepAwakeVersion"));
    let older = HostCapabilities::from_versioned_json(&older_json);
    assert_eq!(
        older.availability(Feature::WifiKeepAwake),
        Availability::Unsupported(None)
    );
}

#[test]
fn numbered_input_needs_its_serverinfo_version() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let absent = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert_eq!(
        absent.availability(Feature::InputRepeat),
        Availability::Unsupported(None)
    );
    let with = |value: &str| {
        let field = format!("<InputRepeatVersion>{value}</InputRepeatVersion></root>");
        HostCapabilities::from_server_info_xml(&xml.replace("</root>", &field)).unwrap()
    };
    let offered = with("1");
    assert!(offered.has(Feature::InputRepeat));
    let restored = HostCapabilities::from_versioned_json(&offered.to_versioned_json().unwrap());
    assert_eq!(restored, offered);
    for bad in ["0", "-1", "bad", ""] {
        assert!(!with(bad).has(Feature::InputRepeat), "{bad}");
    }
}

#[test]
fn guest_launch_requires_an_explicit_serverinfo_offer() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    for (field, offered) in [
        ("", false),
        ("<GuestLaunchVersion>0</GuestLaunchVersion>", false),
        ("<GuestLaunchVersion>1</GuestLaunchVersion>", true),
    ] {
        let caps = HostCapabilities::from_server_info_xml(
            &xml.replace("</root>", &format!("{field}</root>")),
        )
        .unwrap();
        assert_eq!(caps.has(Feature::GuestLaunch), offered);
        let saved = caps.to_versioned_json().unwrap();
        assert_eq!(HostCapabilities::from_versioned_json(&saved), caps);
    }
}

#[test]
fn screen_change_needs_exactly_the_version_this_client_speaks() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let with = |version: &str| {
        let field = format!("<ScreenChangeVersion>{version}</ScreenChangeVersion></root>");
        HostCapabilities::from_server_info_xml(&xml.replace("</root>", &field)).unwrap()
    };
    let offered = with("1");
    assert!(offered.has(Feature::ScreenChange));
    let json = offered.to_versioned_json().unwrap();
    let restored = HostCapabilities::from_versioned_json(&json);
    assert_eq!(restored, offered);
    assert!(restored.has(Feature::ScreenChange));
    assert_eq!(
        with("2").availability(Feature::ScreenChange),
        Availability::Unsupported(Some(Reason::UpdateHost))
    );
    for bad in ["0", "-1", "bad", "", "65536"] {
        assert_eq!(
            with(bad).availability(Feature::ScreenChange),
            Availability::Unsupported(None),
            "{bad:?}"
        );
    }
    // A host without the field, now or in what an older Nightjar stored.
    let absent = HostCapabilities::from_server_info_xml(xml).unwrap();
    let older = json
        .replace(",\"screenChangeVersion\":1", "")
        .replace("\"screenChangeVersion\":1,", "");
    assert!(!older.contains("screenChangeVersion"));
    for caps in [absent, HostCapabilities::from_versioned_json(&older)] {
        assert_eq!(
            caps.availability(Feature::ScreenChange),
            Availability::Unsupported(None)
        );
    }
    assert_eq!(
        HostCapabilities::UNKNOWN.availability(Feature::ScreenChange),
        Availability::Unknown
    );
}

#[test]
fn picking_the_monitor_a_stream_starts_on_needs_the_pc_to_list_it_and_launch() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let host = HostCapabilities::from_server_info_xml(xml).unwrap();
    let native = |feature: &str, launch: bool| -> NativeCapabilities {
        serde_json::from_str(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"8.0.0","unique_id":"rl"}},"features":["{feature}"],"permissions":{{"list":true,"view":true,"launch":{launch},"host_control":false}}}}"#
        ))
        .unwrap()
    };
    // Unknown until the PC's native capabilities answer: nothing is shown on a guess.
    assert_eq!(
        host.availability(Feature::LaunchMonitor),
        Availability::Unknown
    );
    let offered = host.with_native(&native("session.launch_monitor", true));
    assert!(offered.has(Feature::LaunchMonitor));
    assert_eq!(
        HostCapabilities::from_versioned_json(&offered.to_versioned_json().unwrap()),
        offered
    );
    // Watching is not launching, and switching in a stream is another feature.
    for caps in [
        host.with_native(&native("session.launch_monitor", false)),
        host.with_native(&native("session.monitor_switch", true)),
    ] {
        assert_eq!(
            caps.availability(Feature::LaunchMonitor),
            Availability::NEVER
        );
    }
}

#[test]
fn privacy_curtain_monitor_switch_and_dvr_download_are_capability_gated_with_view_or_launch() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let native = |features: &str, view: bool, launch: bool| -> NativeCapabilities {
        serde_json::from_str(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"8.0.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":{view},"launch":{launch},"host_control":false}}}}"#
        ))
        .unwrap()
    };
    let host = HostCapabilities::from_server_info_xml(xml).unwrap();

    for (feature, wire_name) in [
        (Feature::PrivacyCurtain, r#""session.privacy_curtain""#),
        (Feature::MonitorSwitch, r#""session.monitor_switch""#),
        (Feature::FrameGeneration, r#""session.frame_generation""#),
        (Feature::DvrDownload, r#""stream.dvr.download""#),
    ] {
        // Before GET /capabilities answers, native features stay Unknown (never Supported).
        assert_eq!(
            host.availability(feature),
            Availability::Unknown,
            "{feature:?}"
        );
        assert!(!host.has(feature), "{feature:?}");

        // Listed with View or Launch -> Supported and survives versioned JSON cache round-trip.
        let view_only = host.with_native(&native(wire_name, true, false));
        assert!(view_only.has(feature), "{feature:?} with view");
        let launch_only = host.with_native(&native(wire_name, false, true));
        assert!(launch_only.has(feature), "{feature:?} with launch");
        let cached = HostCapabilities::from_versioned_json(&view_only.to_versioned_json().unwrap());
        assert_eq!(cached, view_only, "{feature:?} json round-trip");
        assert!(cached.has(feature), "{feature:?} restored");

        // Listed without View or Launch -> NEVER.
        assert_eq!(
            host.with_native(&native(wire_name, false, false))
                .availability(feature),
            Availability::NEVER,
            "{feature:?} list-only"
        );
        // Not listed -> NEVER even with View + Launch.
        assert_eq!(
            host.with_native(&native(r#""library""#, true, true))
                .availability(feature),
            Availability::NEVER,
            "{feature:?} omitted"
        );
    }

    // Non-native hosts (Sunshine, Apollo, GameStream) never offer these features.
    for non_native in [
        "<root status_code=\"200\"><appversion>7.1.431.-1</appversion></root>",
        "<root status_code=\"200\"><appversion>7.1.431.-1</appversion><Permission>255</Permission><ServerCommand>Sleep</ServerCommand></root>",
        "<root status_code=\"200\"><appversion>7.1.431.0</appversion><state>MJOLNIR_STATE_SERVER_FREE</state></root>",
    ] {
        let other = HostCapabilities::from_server_info_xml(non_native).unwrap();
        for feature in [
            Feature::PrivacyCurtain,
            Feature::MonitorSwitch,
            Feature::FrameGeneration,
            Feature::DvrDownload,
            Feature::WorkstationAgent,
        ] {
            assert_eq!(other.availability(feature), Availability::NEVER);
        }
    }
}

#[test]
fn privacy_curtain_modes_support_mac_blank_only_and_legacy_hosts() {
    use rubylight_native_api::privacy_curtain::PrivacyCurtainMode as Mode;

    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let host = HostCapabilities::from_server_info_xml(xml).unwrap();
    let parse = |raw: &str| -> NativeCapabilities { serde_json::from_str(raw).unwrap() };

    // Legacy Windows/Linux host: feature listed, privacy_curtain_modes omitted -> both modes.
    let legacy = host.with_native(&parse(
        r#"{"api_version":1,"host":{"name":"PC","version":"8.0.0","unique_id":"pc"},"features":["session.privacy_curtain"],"permissions":{"list":true,"view":true,"launch":true,"host_control":false}}"#,
    ));
    assert!(legacy.has(Feature::PrivacyCurtain));
    assert_eq!(
        legacy.privacy_curtain_modes(),
        vec![Mode::Blank, Mode::Poster]
    );

    // New Windows/Linux host: feature listed + both modes -> both modes.
    let win = host.with_native(&parse(
        r#"{"api_version":1,"host":{"name":"PC","version":"8.3.0","unique_id":"pc"},"features":["session.privacy_curtain"],"privacy_curtain_modes":["blank","poster"],"permissions":{"list":true,"view":true,"launch":true,"host_control":false}}"#,
    ));
    assert!(win.has(Feature::PrivacyCurtain));
    assert_eq!(win.privacy_curtain_modes(), vec![Mode::Blank, Mode::Poster]);

    // Mac host: feature omitted so old Nightjar stays quiet, modes = ["blank"] -> blank-only.
    let mac = host.with_native(&parse(
        r#"{"api_version":1,"host":{"name":"Mac","version":"8.3.0","unique_id":"mac"},"features":["library"],"privacy_curtain_modes":["blank"],"permissions":{"list":true,"view":true,"launch":true,"host_control":false}}"#,
    ));
    assert!(mac.has(Feature::PrivacyCurtain));
    assert_eq!(mac.privacy_curtain_modes(), vec![Mode::Blank]);
    let cached = HostCapabilities::from_versioned_json(&mac.to_versioned_json().unwrap());
    assert_eq!(cached, mac);
    assert_eq!(cached.privacy_curtain_modes(), vec![Mode::Blank]);

    // Mac without View or Launch -> never offered.
    let mac_list_only = host.with_native(&parse(
        r#"{"api_version":1,"host":{"name":"Mac","version":"8.3.0","unique_id":"mac"},"features":["library"],"privacy_curtain_modes":["blank"],"permissions":{"list":true,"view":false,"launch":false,"host_control":false}}"#,
    ));
    assert_eq!(
        mac_list_only.availability(Feature::PrivacyCurtain),
        Availability::NEVER
    );
    assert!(mac_list_only.privacy_curtain_modes().is_empty());

    // Empty or unknown-only modes -> never offered.
    for modes in ["[]", r#"["future_mode"]"#] {
        let empty = host.with_native(&parse(&format!(
            r#"{{"api_version":1,"host":{{"name":"X","version":"8.3.0","unique_id":"x"}},"features":["session.privacy_curtain"],"privacy_curtain_modes":{modes},"permissions":{{"list":true,"view":true,"launch":true,"host_control":false}}}}"#
        )));
        assert_eq!(
            empty.availability(Feature::PrivacyCurtain),
            Availability::NEVER
        );
        assert!(empty.privacy_curtain_modes().is_empty());
    }

    // Legacy persisted versioned JSON (has privacyCurtainOffered:true, no privacyCurtainModes)
    // restores both modes.
    let mut saved: serde_json::Value =
        serde_json::from_str(&legacy.to_versioned_json().unwrap()).unwrap();
    saved.as_object_mut().unwrap().remove("privacyCurtainModes");
    let restored = HostCapabilities::from_versioned_json(&saved.to_string());
    assert!(restored.has(Feature::PrivacyCurtain));
    assert_eq!(
        restored.privacy_curtain_modes(),
        vec![Mode::Blank, Mode::Poster]
    );
}

#[test]
fn game_updates_are_capability_gated_with_launch() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let native = |features: &str, launch: bool| -> NativeCapabilities {
        serde_json::from_str(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"8.0.2","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":true,"launch":{launch},"host_control":false}}}}"#
        ))
        .unwrap()
    };
    let host = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert_eq!(
        host.availability(Feature::GameUpdates),
        Availability::Unknown
    );
    let offered = host.with_native(&native(r#""library.updates""#, true));
    assert!(offered.has(Feature::GameUpdates));
    let cached = HostCapabilities::from_versioned_json(&offered.to_versioned_json().unwrap());
    assert_eq!(cached, offered);
    for (features, launch) in [(r#""library.updates""#, false), (r#""library""#, true)] {
        assert_eq!(
            host.with_native(&native(features, launch))
                .availability(Feature::GameUpdates),
            Availability::NEVER
        );
    }
}

#[test]
fn workstation_agent_is_capability_gated_with_view_launch_or_host_control() {
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let native = |features: &str,
                  view: bool,
                  launch: bool,
                  host_control: bool|
     -> NativeCapabilities {
        serde_json::from_str(&format!(
            r#"{{"api_version":1,"host":{{"name":"RL","version":"8.0.0","unique_id":"rl"}},"features":[{features}],"permissions":{{"list":true,"view":{view},"launch":{launch},"host_control":{host_control}}}}}"#
        ))
        .unwrap()
    };
    let host = HostCapabilities::from_server_info_xml(xml).unwrap();
    assert_eq!(
        host.availability(Feature::WorkstationAgent),
        Availability::Unknown
    );
    assert!(!host.has(Feature::WorkstationAgent));

    for (view, launch, host_control) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let caps = host.with_native(&native(
            r#""workstation_agent""#,
            view,
            launch,
            host_control,
        ));
        assert!(caps.has(Feature::WorkstationAgent));
        let cached = HostCapabilities::from_versioned_json(&caps.to_versioned_json().unwrap());
        assert_eq!(cached, caps);
        assert!(cached.has(Feature::WorkstationAgent));
    }

    assert_eq!(
        host.with_native(&native(r#""workstation_agent""#, false, false, false))
            .availability(Feature::WorkstationAgent),
        Availability::NEVER
    );
    assert_eq!(
        host.with_native(&native(r#""library""#, true, true, true))
            .availability(Feature::WorkstationAgent),
        Availability::NEVER
    );
}
