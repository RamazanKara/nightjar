use super::*;
use crate::http::DisplayLuminance;
use crate::http::capabilities::{Availability, Family, Reason};
use crate::http::serverinfo::{ServerInfo, tests::RUBYLIGHT};
use crate::stream_settings::AudioConfiguration;
use rubylight_protocol::fec_report::FecChoice;

#[test]
fn targeted_quit_is_negotiated_and_separate_streams_keep_their_own_scope() {
    let identity = "42.30e6ba23-1050-46c1-8c28-994183afe3e0.2";
    for resume in [true, false] {
        let reply = |target: &str, advertised: bool| {
            let key = if resume { "resume" } else { "gamesession" };
            let xml = format!(r#"<root status_code="200"><{key}>1</{key}>{target}</root>"#);
            parse_launch_for(&xml, resume, advertised).unwrap().unwrap()
        };
        let field = format!("<GameQuitTarget>{identity}</GameQuitTarget>");
        let accepted = reply(&field, true);
        assert!(accepted.targeted_quit && !accepted.desktop);
        // A guest of the desktop hears it too, without a target to quit.
        assert!(reply("<GameIsDesktop>1</GameIsDesktop>", true).desktop);
        // Nor does a co-op player need one to hear that only controllers reach the game.
        assert!(!accepted.controllers_only);
        assert!(reply("<ControllersOnly>1</ControllersOnly>", true).controllers_only);
        assert_eq!(accepted.game_target.unwrap().to_string(), identity);
        for omitted in [
            "",
            "<GameQuitTarget>bad</GameQuitTarget>",
            "<GameQuitTarget>separate</GameQuitTarget>",
            "<GameQuitTarget>42.bad.stream</GameQuitTarget>",
        ] {
            let denied = reply(omitted, true);
            assert!(denied.targeted_quit && denied.game_target.is_none());
        }
        let stream =
            "<GameQuitTarget>42.30e6ba23-1050-46c1-8c28-994183afe3e0.stream</GameQuitTarget>";
        let separate = reply(stream, true);
        assert!(separate.targeted_quit);
        let target = separate.game_target.unwrap();
        assert!(target.separate);
        assert_eq!(target.generation, "30e6ba23-1050-46c1-8c28-994183afe3e0");
        let refused = format!(
            r#"<root status_code="200"><gamesession>0</gamesession><resume>0</resume>{stream}</root>"#
        );
        assert!(parse_launch_for(&refused, resume, true).unwrap().is_none());
        let old = reply(&field, false);
        assert!(!old.targeted_quit && old.game_target.is_none());
    }
}

fn rubylight() -> HostCapabilities {
    rubylight_host(true)
}

/// The Rubylight fixture, with or without `DisplayScaleVersion`.
fn rubylight_host(display_scale: bool) -> HostCapabilities {
    // The fixture's virtual display driver is not ready; make it ready.
    let mut xml = RUBYLIGHT.replace(
        "<VirtualDisplayDriverReady>false</VirtualDisplayDriverReady>",
        "<VirtualDisplayDriverReady>true</VirtualDisplayDriverReady>",
    );
    if display_scale {
        xml = xml.replace(
            "</root>",
            "<DisplayScaleVersion>1</DisplayScaleVersion></root>",
        );
    }
    ServerInfo::parse(&xml, 47989).unwrap().capabilities
}

fn request() -> LaunchRequest {
    LaunchRequest {
        app_id: 881_448_767,
        ri_key: core::array::from_fn(|i| i as u8),
        ri_key_id: -2_147_483_525,
        ..Default::default()
    }
}

const KEY: &str = "000102030405060708090A0B0C0D0E0F";

#[test]
fn plain_sunshine_launch() {
    let caps = HostCapabilities::UNKNOWN;
    assert_eq!(
        request().query(&caps, false),
        format!(
            "appid=881448767&mode=1920x1080x60&additionalStates=1&sops=1&rikey={KEY}&rikeyid=-2147483525\
                 &localAudioPlayMode=0&surroundAudioInfo=196610&remoteControllersBitmap=0&gcmap=0&psmap=0&gcpersist=0&corever=1"
        )
    );
}

#[test]
fn ten_bit_sdr_says_hdr_mode_zero_and_hdr_still_wins() {
    // Without hdrMode=0 a host streams the 10-bit format as HDR (hardware lane 4a: every
    // 10-bit SDR stream to desktop Nightjar ended at once on an SDR display).
    for caps in [HostCapabilities::UNKNOWN, rubylight()] {
        let sdr = LaunchRequest {
            ten_bit_sdr: true,
            ..request()
        };
        assert_eq!(
            sdr.query(&caps, false),
            request()
                .query(&caps, false)
                .replace("&localAudioPlayMode=", "&hdrMode=0&localAudioPlayMode=")
        );
        let hdr = LaunchRequest {
            hdr: true,
            ..sdr.clone()
        };
        let q = hdr.query(&caps, false);
        assert!(q.contains("&hdrMode=1&") && !q.contains("hdrMode=0"), "{q}");
        let input = LaunchRequest {
            role: AppRole::InputOnly,
            ..sdr
        };
        assert!(!input.query(&caps, false).contains("hdrMode"));
    }
    assert!(!request().query(&rubylight(), false).contains("hdrMode"));
}

#[test]
fn the_display_scale_goes_when_chosen_with_or_without_the_virtual_display_switch() {
    let query = |virtual_display, dpi| {
        LaunchRequest {
            virtual_display,
            virtual_display_dpi: dpi,
            ..request()
        }
        .query(&rubylight(), false)
    };
    assert!(
        !query(true, 0).contains("rlDisplayScale"),
        "0 keeps the PC's own scale"
    );
    assert!(
        query(true, 200).contains("&scaleFactor=100&rlDisplayScale=200"),
        "the render resolution stays 100 %"
    );
    // The host makes a virtual display of its own by default (per_client), so the switch
    // being off does not mean a physical display; the host ignores the scale on one.
    let off = query(false, 200);
    assert!(
        off.contains("&rlDisplayScale=200&") && !off.contains("virtualDisplay"),
        "{off}"
    );
    // An input-only launch has no display.
    let input_only = LaunchRequest {
        role: AppRole::InputOnly,
        virtual_display_dpi: 200,
        ..request()
    }
    .query(&rubylight(), false);
    assert!(!input_only.contains("rlDisplayScale"), "{input_only}");
}

#[test]
fn hosts_without_display_scale_version_get_no_display_scale() {
    // Older Rubylight hosts (2.6.x, 3.0.0-rc.5) ignore rlDisplayScale.
    let request = LaunchRequest {
        virtual_display: true,
        virtual_display_dpi: 200,
        ..request()
    };
    let older = rubylight_host(false);
    assert_eq!(
        older.availability(Feature::DisplayScale),
        Availability::Unsupported(Some(Reason::UpdateHost))
    );
    let query = request.query(&older, false);
    assert!(
        query.contains("&virtualDisplay=1&scaleFactor=100&"),
        "{query}"
    );
    assert!(!query.contains("rlDisplayScale"), "{query}");
    assert!(
        request
            .query(&rubylight_host(true), false)
            .contains("&rlDisplayScale=200&")
    );
}

#[test]
fn rubylight_launch_with_every_extension() {
    let request = LaunchRequest {
        app_uuid: "u 1".into(),
        width: 2560,
        height: 1440,
        fps: 60,
        client_refresh_rate_x100: 5994,
        virtual_display: true,
        virtual_display_scale: 150,
        virtual_display_dpi: 175,
        host_display: HostDisplay::ExtendedPrimary,
        vrr: true,
        hdr: true,
        play_local_audio: true,
        audio: AudioConfiguration::SURROUND_71,
        prepared_controllers: "0:dualsense".into(),
        gamepad_mask: 3,
        persist_gamepads: true,
        ..request()
    };
    assert_eq!(
        request.query(&rubylight(), false),
        format!(
            "appid=881448767&appuuid=u%201&mode=2560x1440x59.94&virtualDisplay=1&scaleFactor=150\
                 &rlDisplayScale=175&hostDisplay=extended_primary&clientVrrRequested=1&vrr=1&additionalStates=1&sops=1\
                 &rikey={KEY}&rikeyid=-2147483525&hdrMode=1&clientHdrCapVersion=0\
                 &clientHdrCapSupportedFlagsInUint32=0&clientHdrCapMetaDataId=NV_STATIC_METADATA_TYPE_1\
                 &clientHdrCapDisplayData=0x0x0x0x0x0x0x0x0x0x0&localAudioPlayMode=1\
                 &surroundAudioInfo=104792072&rlControllers=0:dualsense&remoteControllersBitmap=3&gcmap=3\
                 &psmap=0&gcpersist=1&rlConfirmReplace=0&corever=1"
        )
    );
}

#[test]
fn clipboard_sync_is_asked_only_of_a_rubylight_host() {
    let asked = LaunchRequest {
        clipboard_sync: true,
        ..request()
    };
    assert_eq!(
        asked.query(&rubylight(), false),
        request()
            .query(&rubylight(), false)
            .replace("&corever=1", "&rlClipboardSync=1&corever=1")
    );
    // Remote Input syncs too; a Remote Monitor never asks.
    for (role, asks) in [(AppRole::InputOnly, true), (AppRole::RemoteMonitor, false)] {
        let launch = LaunchRequest {
            role,
            clipboard_sync: true,
            ..request()
        };
        let query = launch.query(&rubylight(), false);
        assert_eq!(
            query.contains("&rlClipboardSync=1"),
            asks,
            "{role:?}: {query}"
        );
    }
    // Other hosts get exactly today's query.
    let caps = HostCapabilities::UNKNOWN;
    assert_eq!(asked.query(&caps, false), request().query(&caps, false));
    assert!(
        !request()
            .query(&rubylight(), false)
            .contains("rlClipboardSync")
    );
}

#[test]
fn launch_curtain_is_asked_only_of_a_host_that_offers_it_for_a_picture() {
    let xml = RUBYLIGHT.replace(
        "</root>",
        "<LaunchCurtainVersion>1</LaunchCurtainVersion></root>",
    );
    let offered = ServerInfo::parse(&xml, 47989).unwrap().capabilities;
    let asked = LaunchRequest {
        launch_curtain: true,
        ..request()
    };
    assert_eq!(
        asked.query(&offered, false),
        request()
            .query(&offered, false)
            .replace("&corever=1", "&rlLaunchCurtain=1&corever=1")
    );
    let newer = ServerInfo::parse(&xml.replace("CurtainVersion>1", "CurtainVersion>2"), 47989)
        .unwrap()
        .capabilities;
    assert_eq!(
        asked.query(&newer, false),
        asked.query(&offered, false).replace(
            "&rlLaunchCurtain=1",
            "&rlLaunchCurtain=1&rlCurtainProgress=1"
        )
    );
    assert!(!request().query(&newer, false).contains("rlCurtainProgress"));
    // Remote Input and Remote Monitor show no game's start.
    for role in [AppRole::InputOnly, AppRole::RemoteMonitor] {
        let launch = LaunchRequest {
            role,
            ..asked.clone()
        };
        assert!(!launch.query(&offered, false).contains("rlLaunchCurtain"));
    }
    // A host without the setting on, and every other host, get exactly today's query.
    for caps in [rubylight(), HostCapabilities::UNKNOWN] {
        assert_eq!(asked.query(&caps, false), request().query(&caps, false));
    }
    assert!(!request().query(&offered, false).contains("rlLaunchCurtain"));
}

#[test]
fn headphone_surround_is_chosen_only_on_a_host_that_offers_it() {
    let native: crate::http::NativeCapabilities = serde_json::from_str(
        r#"{"api_version":1,"host":{"name":"RL","version":"8.0.2","unique_id":"rl"},"features":["audio.headphone_surround"],"permissions":{"list":true,"view":true,"launch":true,"host_control":false}}"#,
    )
    .unwrap();
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let host = ServerInfo::parse(xml, 47989).unwrap().capabilities;
    let offered = host.with_native(&native);
    for (on, value) in [(true, "on"), (false, "off")] {
        let asked = LaunchRequest {
            headphone_surround: Some(on),
            ..request()
        };
        let query = asked.query(&offered, false);
        let parameter = format!("&audioHeadphoneSurround={value}");
        assert_eq!(query.matches(&parameter).count(), 1);
        assert_eq!(
            query.replace(&parameter, ""),
            request().query(&offered, false)
        );
        // Not asked of the same PC before it said what it offers.
        assert_eq!(asked.query(&host, false), request().query(&host, false));
        // Remote Input and Remote Monitor leave the PC's sound alone.
        for role in [AppRole::InputOnly, AppRole::RemoteMonitor] {
            let launch = LaunchRequest {
                role,
                ..asked.clone()
            };
            assert!(!launch.query(&offered, false).contains("HeadphoneSurround"));
        }
        for caps in [rubylight(), HostCapabilities::UNKNOWN] {
            assert_eq!(asked.query(&caps, false), request().query(&caps, false));
        }
    }
    assert!(
        !request()
            .query(&offered, false)
            .contains("HeadphoneSurround")
    );
}

#[test]
fn motion_cover_is_asked_only_by_a_picture_stream_of_a_host_that_offers_it() {
    let xml = RUBYLIGHT.replace(
        "</root>",
        "<MotionCoverVersion>1</MotionCoverVersion></root>",
    );
    let offered = ServerInfo::parse(&xml, 47989).unwrap().capabilities;
    let asked = LaunchRequest {
        motion_cover: true,
        ..request()
    };
    assert_eq!(
        asked.query(&offered, false),
        request()
            .query(&offered, false)
            .replace("&corever=1", "&rlMotionCover=1&corever=1")
    );
    for role in [AppRole::InputOnly, AppRole::RemoteMonitor] {
        let launch = LaunchRequest {
            role,
            ..asked.clone()
        };
        assert!(!launch.query(&offered, false).contains("rlMotionCover"));
    }
    // An older host, and a player who did not turn it on.
    for caps in [rubylight(), HostCapabilities::UNKNOWN] {
        assert_eq!(asked.query(&caps, false), request().query(&caps, false));
    }
    assert!(!request().query(&offered, false).contains("rlMotionCover"));
}

#[test]
fn a_launch_names_the_start_its_usb_devices_came_under() {
    let caps = rubylight();
    let brings = LaunchRequest {
        usb_start: Some("a1b2".into()),
        ..request()
    };
    assert_eq!(
        brings.query(&caps, false),
        request()
            .query(&caps, false)
            .replace("&corever=1", "&rlUsbStart=a1b2&corever=1")
    );
}

#[test]
fn a_picked_monitor_goes_only_to_a_host_that_offers_it_and_only_for_a_monitor_stream() {
    let native: crate::http::NativeCapabilities = serde_json::from_str(
        r#"{"api_version":1,"host":{"name":"PC","version":"8.0.0","unique_id":"pc"},"features":["session.launch_monitor"],"permissions":{"list":true,"view":true,"launch":true,"host_control":false}}"#,
    )
    .unwrap();
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml");
    let old = ServerInfo::parse(xml, 47989).unwrap().capabilities;
    let offered = old.with_native(&native);
    let picked = LaunchRequest {
        launch_monitor: Some("{4d36e96e-e325 & more}".into()),
        ..request()
    };
    let plain = request().query(&offered, false);
    assert_eq!(
        picked.query(&offered, false),
        plain.replace(
            "&corever=1",
            "&rlLaunchMonitor=%7B4d36e96e-e325%20%26%20more%7D&corever=1"
        )
    );
    assert!(!plain.contains("rlLaunchMonitor"));

    // Nothing of it reaches a host that does not list it: the query stays what it was.
    for caps in [old.clone(), rubylight(), HostCapabilities::UNKNOWN] {
        assert_eq!(picked.query(&caps, false), request().query(&caps, false));
    }
    let left_out = |launch: LaunchRequest| {
        let query = launch.query(&offered, false);
        assert!(!query.contains("rlLaunchMonitor"), "{query}");
    };
    // A virtual display is a screen of its own, and the other roles start no picture of a monitor.
    left_out(LaunchRequest {
        virtual_display: true,
        ..picked.clone()
    });
    for role in [AppRole::InputOnly, AppRole::RemoteMonitor] {
        left_out(LaunchRequest {
            role,
            ..picked.clone()
        });
    }
    left_out(LaunchRequest {
        launch_monitor: Some(String::new()),
        ..picked
    });
}

#[test]
fn party_audio_is_asked_when_serverinfo_advertises_version_even_without_native_caps() {
    let xml = RUBYLIGHT.replace("</root>", "<PartyAudioVersion>1</PartyAudioVersion></root>");
    // XML-only capabilities (matching Android preflight before `/capabilities` merge):
    // `Feature::PartyAudio` is still Unknown until native `audio.party` is merged, yet
    // `rlPartyAudio=1` must go out on `/launch` so the host advertises `0x554C` in DESCRIBE.
    let offered = ServerInfo::parse(&xml, 47989).unwrap().capabilities;
    assert!(!offered.has(nightjar_policy::http::Feature::PartyAudio));
    assert!(offered.party_audio_control());
    let asked = LaunchRequest {
        party_audio: true,
        ..request()
    };
    assert_eq!(
        asked.query(&offered, false),
        request()
            .query(&offered, false)
            .replace("&corever=1", "&rlPartyAudio=1&corever=1")
    );
    for role in [AppRole::InputOnly, AppRole::RemoteMonitor] {
        let launch = LaunchRequest {
            role,
            ..asked.clone()
        };
        assert!(!launch.query(&offered, false).contains("rlPartyAudio"));
    }
    for caps in [rubylight(), HostCapabilities::UNKNOWN] {
        assert_eq!(asked.query(&caps, false), request().query(&caps, false));
    }
    assert!(!request().query(&offered, false).contains("rlPartyAudio"));
}

#[test]
fn a_foldables_other_screen_is_named_only_to_a_host_that_offers_it() {
    let offering = |version: &str| {
        let field = format!("<ScreenChangeVersion>{version}</ScreenChangeVersion></root>");
        let xml = RUBYLIGHT.replace("</root>", &field);
        ServerInfo::parse(&xml, 47989).unwrap().capabilities
    };
    let offered = offering("1");
    let plain = LaunchRequest {
        width: 1972,
        height: 1248,
        virtual_display: false,
        virtual_display_scale: 100,
        host_display: HostDisplay::HostDefault,
        ..request()
    };
    let asked = LaunchRequest {
        other_screen: Some((2448, 1848)),
        ..plain.clone()
    };
    assert_eq!(
        asked.query(&offered, false),
        plain.query(&offered, false).replace(
            "&corever=1",
            "&rlScreenChange=1&rlOtherScreen=2448x1848&corever=1"
        )
    );
    // Started on the inner screen, the cover is the other one.
    let inside = LaunchRequest {
        width: 2448,
        height: 1848,
        other_screen: Some((1972, 1248)),
        ..plain.clone()
    };
    assert!(
        inside
            .query(&offered, false)
            .contains("&rlScreenChange=1&rlOtherScreen=1972x1248&")
    );

    // Byte for byte today's query: a host without the offer, one with a version this client does
    // not speak, any other host, and an offer without a second screen.
    let hosts = [
        rubylight(),
        offering("0"),
        offering("2"),
        offering("yes"),
        HostCapabilities::UNKNOWN,
    ];
    for caps in &hosts {
        assert_eq!(asked.query(caps, false), plain.query(caps, false));
    }
    assert!(!plain.query(&offered, false).contains("rlScreenChange"));
    assert!(!plain.query(&offered, false).contains("rlOtherScreen"));

    // And with the offer, whatever keeps the PC's display from having the stream's size, and
    // sizes that are no pair.
    let same = |change: &dyn Fn(&mut LaunchRequest)| {
        let (mut with, mut without) = (asked.clone(), plain.clone());
        change(&mut with);
        change(&mut without);
        without.other_screen = None;
        assert_eq!(with.query(&offered, false), without.query(&offered, false));
    };
    same(&|r| r.role = AppRole::InputOnly);
    same(&|r| r.role = AppRole::RemoteMonitor);
    same(&|r| {
        r.virtual_display = true;
        r.virtual_display_scale = 150;
    });
    same(&|r| (r.width, r.height) = (1248, 1972));
    same(&|r| (r.width, r.height) = (2448, 1848));
    same(&|r| (r.width, r.height) = (70_000, 1248));
    same(&|r| r.other_screen = Some((2447, 1848)));
    same(&|r| r.other_screen = Some((0, 0)));
}

#[test]
fn image_enhancement_choices_go_only_for_what_the_host_offers() {
    let hdr_request = LaunchRequest {
        hdr: true,
        ..request()
    };
    let chosen = LaunchRequest {
        rtx_hdr: Some(true),
        rtx_video: Some(false),
        ..hdr_request.clone()
    };
    // A host without the field, and other hosts, get exactly today's query.
    assert_eq!(rubylight().nvidia_enhancements(), 0);
    assert_eq!(
        chosen.query(&rubylight(), false),
        hdr_request.query(&rubylight(), false)
    );
    let caps = HostCapabilities::UNKNOWN;
    assert_eq!(chosen.query(&caps, false), hdr_request.query(&caps, false));
    // A host offering only RTX Video gets only that choice.
    let video_only = ServerInfo::parse(
        &RUBYLIGHT.replace(
            "</root>",
            "<NvidiaEnhancements>2</NvidiaEnhancements></root>",
        ),
        47989,
    )
    .unwrap()
    .capabilities;
    assert_eq!(video_only.nvidia_enhancements(), 2);
    let query = chosen.query(&video_only, false);
    assert!(
        query.contains("&rlRtxVideo=0&") && !query.contains("rlRtxHdr"),
        "{query}"
    );
    // Both, and following the app sends nothing.
    let both = ServerInfo::parse(
        &RUBYLIGHT.replace(
            "</root>",
            "<NvidiaEnhancements>3</NvidiaEnhancements></root>",
        ),
        47989,
    )
    .unwrap()
    .capabilities;
    let query = chosen.query(&both, false);
    assert!(query.contains("&rlRtxHdr=1&rlRtxVideo=0&"), "{query}");
    assert_eq!(
        hdr_request.query(&both, false),
        hdr_request.query(&rubylight(), false)
    );
    // SDR streams never send rlRtxHdr, while rlRtxVideo still goes.
    for rtx_hdr in [Some(true), Some(false)] {
        let sdr = LaunchRequest {
            hdr: false,
            rtx_hdr,
            rtx_video: Some(false),
            ..request()
        };
        let query = sdr.query(&both, false);
        assert!(
            query.contains("&rlRtxVideo=0&") && !query.contains("rlRtxHdr"),
            "{rtx_hdr:?}: {query}"
        );
    }
    // An input-only session encodes no picture.
    let input_only = LaunchRequest {
        role: AppRole::InputOnly,
        ..chosen
    };
    assert!(!input_only.query(&both, false).contains("rlRtx"));
    // Unknown bits and junk read as nothing more.
    for (text, mask) in [("255", 3), ("x", 0), ("-1", 0)] {
        let caps = ServerInfo::parse(
            &RUBYLIGHT.replace(
                "</root>",
                &format!("<NvidiaEnhancements>{text}</NvidiaEnhancements></root>"),
            ),
            47989,
        )
        .unwrap()
        .capabilities;
        assert_eq!(caps.nvidia_enhancements(), mask, "{text}");
    }
}

#[test]
fn the_fec_choice_goes_only_to_a_host_that_takes_it() {
    let xml = RUBYLIGHT.replace("</root>", "<FecControlVersion>1</FecControlVersion></root>");
    assert_ne!(xml, RUBYLIGHT);
    let fec_host = ServerInfo::parse(&xml, 47989).unwrap().capabilities;
    assert!(fec_host.has(Feature::ClientFec));
    let plain = request().query(&fec_host, false);
    assert!(
        !plain.contains("rlFecPercentage"),
        "no choice, no parameter"
    );
    for (choice, value) in [
        (FecChoice::Host, "host"),
        (FecChoice::Auto, "auto"),
        (FecChoice::Fixed(0), "0"),
        (FecChoice::Fixed(255), "255"),
    ] {
        let asked = LaunchRequest {
            fec: Some(choice),
            ..request()
        };
        assert_eq!(
            asked.query(&fec_host, false),
            plain.replace("&corever=1", &format!("&rlFecPercentage={value}&corever=1"))
        );
        // Hosts without the extension get exactly today's query.
        for caps in [HostCapabilities::UNKNOWN, rubylight()] {
            assert_eq!(asked.query(&caps, false), request().query(&caps, false));
        }
    }
}

#[test]
fn rate_changes_are_asked_for_at_launch_only_when_wanted() {
    for caps in [HostCapabilities::UNKNOWN, rubylight()] {
        let plain = request().query(&caps, false);
        assert!(!plain.contains("rlRateChange"));
        let asked = LaunchRequest {
            rate_change: true,
            fec: Some(FecChoice::Auto),
            ..request()
        };
        let fec = LaunchRequest {
            fec: Some(FecChoice::Auto),
            ..request()
        };
        assert_eq!(
            asked.query(&caps, false),
            fec.query(&caps, false)
                .replace("&corever=1", "&rlRateChange=1&corever=1")
        );
    }
}

#[test]
fn numbered_input_is_asked_only_of_a_host_that_takes_it() {
    let host = |version: &str| {
        let field = format!("<InputRepeatVersion>{version}</InputRepeatVersion></root>");
        let xml = RUBYLIGHT.replace("</root>", &field);
        ServerInfo::parse(&xml, 47989).unwrap().capabilities
    };
    for older in [HostCapabilities::UNKNOWN, rubylight(), host("0")] {
        assert!(!request().query(&older, false).contains("rlInputRepeat"));
    }
    let asked = |role| {
        let launch = LaunchRequest { role, ..request() };
        launch
            .query(&host("1"), false)
            .contains("&rlInputRepeat=1&")
    };
    assert!(asked(AppRole::Stream) && asked(AppRole::InputOnly));
    assert!(!asked(AppRole::RemoteMonitor), "a picture has no input");
}

#[test]
fn only_a_rubylight_host_hears_whether_the_launch_confirms_the_replace() {
    let confirmed = LaunchRequest {
        confirm_replace: true,
        ..request()
    };
    let plain = request().query(&rubylight(), false);
    assert!(
        plain.contains("&gcpersist=0&rlConfirmReplace=0&corever=1"),
        "{plain}"
    );
    assert_eq!(
        confirmed.query(&rubylight(), false),
        plain.replace("rlConfirmReplace=0", "rlConfirmReplace=1")
    );
    // Vibepollo and the rest keep their 60-second relaunch rule and today's query.
    let caps = HostCapabilities::UNKNOWN;
    assert_ne!(caps.family(), Family::Rubylight);
    assert_eq!(confirmed.query(&caps, false), request().query(&caps, false));
    assert!(!request().query(&caps, false).contains(CONFIRM_REPLACE));
}

#[test]
fn only_an_app_that_can_start_the_game_again_asks_about_a_session_switch() {
    let asks = LaunchRequest {
        session_switch: true,
        ..request()
    };
    let plain = request().query(&rubylight(), false);
    assert!(!plain.contains("rlSessionSwitch"), "{plain}");
    assert_eq!(
        asks.query(&rubylight(), false),
        plain.replace("&corever=1", "&rlSessionSwitch=1&corever=1")
    );
    for role in [AppRole::InputOnly, AppRole::RemoteMonitor] {
        let launch = LaunchRequest {
            role,
            ..asks.clone()
        };
        assert!(
            !launch
                .query(&rubylight(), false)
                .contains("rlSessionSwitch")
        );
    }
    let caps = HostCapabilities::UNKNOWN;
    assert_eq!(asks.query(&caps, false), request().query(&caps, false));
}

#[test]
fn display_luminance_goes_to_other_hosts_at_launch_and_to_rubylight_by_control_message() {
    let lit = LaunchRequest {
        display_luminance: DisplayLuminance::from_display(1000.0, 0.005, 400.0, f32::NAN),
        ..request()
    };
    let other = HostCapabilities::UNKNOWN;
    assert!(lit.query(&other, false).ends_with(
        "&gcpersist=0&minBrightness=0.005&maxBrightness=1000.0&maxAverageBrightness=400.0&corever=1"
    ), "{}", lit.query(&other, false));
    assert_eq!(
        lit.query(&rubylight(), false),
        request().query(&rubylight(), false)
    );
    let input = LaunchRequest {
        role: AppRole::InputOnly,
        ..lit.clone()
    };
    assert!(!input.query(&other, false).contains("Brightness"));
    let small = LaunchRequest {
        small_stream_input_only: true,
        ..input
    };
    assert!(!small.query(&other, false).contains("Brightness"));
    // Unknown luminance: nothing, and the host picks its own.
    assert_eq!(
        request().query(&other, false),
        lit.query(&other, false).replace(
            "&minBrightness=0.005&maxBrightness=1000.0&maxAverageBrightness=400.0",
            ""
        )
    );
}

#[test]
fn only_the_replace_prompt_asks_to_confirm() {
    let status = |code, message: &str| Error::Status {
        code,
        message: message.into(),
    };
    assert!(asks_to_confirm_replace(&status(410, REPLACE_PROMPT)));
    // 410 also reports finished actions; other codes are refusals.
    assert!(!asks_to_confirm_replace(&status(
        410,
        "Application terminated"
    )));
    assert!(!asks_to_confirm_replace(&status(409, REPLACE_PROMPT)));
    assert!(!asks_to_confirm_replace(&Error::NotFound(
        REPLACE_PROMPT.into()
    )));
}

#[test]
fn roles_and_gamestream_quirks() {
    let monitor = LaunchRequest {
        role: AppRole::RemoteMonitor,
        gamepad_mask: 1,
        persist_gamepads: true,
        vrr: true,
        ..request()
    };
    let q = monitor.query(&rubylight(), false);
    assert!(q.contains("&remote_monitor=1&mode="));
    assert!(q.contains("&remoteControllersBitmap=0&gcmap=0&psmap=0&gcpersist=0"));
    let input = LaunchRequest {
        role: AppRole::InputOnly,
        hdr: true,
        vrr: true,
        ..request()
    };
    let q = input.query(&rubylight(), false);
    assert!(q.contains("&input_only=1") && !q.contains("hdrMode") && !q.contains("Vrr"));
    assert!(!q.contains("rlMicOnly"));
    let mic = LaunchRequest {
        mic_only: true,
        ..input.clone()
    };
    assert!(
        mic.query(&rubylight(), false)
            .contains("&input_only=1&rlMicOnly=1&mode=")
    );
    let speakers = LaunchRequest {
        speakers_only: true,
        ..input.clone()
    };
    let q = speakers.query(&rubylight(), false);
    assert!(q.contains("&input_only=1&rlSpeakersOnly=1&mode="));
    assert!(!q.contains("rlMicOnly") && !q.contains("remote_monitor"));
    let small = LaunchRequest {
        small_stream_input_only: true,
        ..input
    };
    assert!(!small.query(&rubylight(), false).contains("input_only"));

    let gfe = LaunchRequest {
        width: 2560,
        height: 1440,
        fps: 120,
        ..request()
    };
    let q = gfe.query(&HostCapabilities::UNKNOWN, true);
    assert!(q.contains("&mode=2560x1440x0&") && q.contains("&sops=0&"));
}

#[test]
fn launch_replies() {
    let ok = "<root status_code=\"200\"><gamesession>1</gamesession><sessionUrl0>rtspenc://10.0.0.2:48010</sessionUrl0></root>";
    assert_eq!(
        parse_launch_reply(ok, false).unwrap(),
        Some(Launched {
            game_target: None,
            targeted_quit: false,
            desktop: false,
            controllers_only: false,
            stream_address: None,
            ticket: SessionTicket::GameStream {
                rtsp_session_url: Some("rtspenc://10.0.0.2:48010".into()),
            },
            warning: None,
        })
    );
    assert_eq!(
        parse_launch_reply("<root status_code=\"200\"><resume>0</resume></root>", true).unwrap(),
        None
    );
    assert!(parse_launch_reply(ok, true).is_err());
    assert!(matches!(
        parse_launch_reply(
            "<root status_code=\"503\" status_message=\"busy\"><gamesession>0</gamesession></root>",
            false
        ),
        Err(Error::Status { code: 503, .. })
    ));
}

#[test]
fn psmap_lists_playstation_slots_within_the_sent_gamepads() {
    let mut request = LaunchRequest {
        gamepad_mask: 0b0101,
        playstation_mask: 0x1_0007,
        ..LaunchRequest::default()
    };
    assert!(
        request
            .query(&HostCapabilities::UNKNOWN, false)
            .contains("&gcmap=5&psmap=5&gcpersist=0")
    );
    request.role = AppRole::RemoteMonitor;
    assert!(
        request
            .query(&HostCapabilities::UNKNOWN, false)
            .contains("&gcmap=0&psmap=0&")
    );
}

#[test]
fn hdr10_only_asks_a_host_that_offers_it_to_leave_out_the_dynamic_metadata() {
    let offering = ServerInfo::parse(
        &RUBYLIGHT.replace("</root>", "<HdrDynamicControl>1</HdrDynamicControl></root>"),
        47989,
    )
    .unwrap()
    .capabilities;
    assert!(offering.hdr_dynamic_control());
    assert!(!rubylight().hdr_dynamic_control());
    assert!(!HostCapabilities::UNKNOWN.hdr_dynamic_control());
    let hdr = LaunchRequest {
        hdr: true,
        ..request()
    };
    let only = LaunchRequest {
        hdr_static_only: true,
        ..hdr.clone()
    };
    assert!(only.query(&offering, false).contains("&rlHdrDynamic=0&"));
    // Automatic, other hosts and SDR streams send exactly today's query.
    assert!(!hdr.query(&offering, false).contains("rlHdrDynamic"));
    assert_eq!(
        only.query(&rubylight(), false),
        hdr.query(&rubylight(), false)
    );
    let sdr = LaunchRequest { hdr: false, ..only };
    assert!(!sdr.query(&offering, false).contains("rlHdrDynamic"));
}

#[test]
fn hdr_calibration_parameters_are_capability_gated_for_stock_compatibility() {
    use rubylight_protocol::hdr_calibration::HdrCalibrationVolume;
    let offering = ServerInfo::parse(
        &RUBYLIGHT.replace(
            "</root>",
            "<HdrCalibrationVersion>1</HdrCalibrationVersion></root>",
        ),
        47989,
    )
    .unwrap()
    .capabilities;
    assert!(offering.has(Feature::HdrCalibration));
    assert!(!rubylight().has(Feature::HdrCalibration));
    assert!(!HostCapabilities::UNKNOWN.has(Feature::HdrCalibration));

    let calibrated = HdrCalibrationVolume {
        min_millinits: 5,
        peak_nits: 1450,
        max_fall_nits: 520,
    };
    let req = LaunchRequest {
        hdr: true,
        hdr_calibration: Some(calibrated),
        ..request()
    };
    let query = req.query(&offering, false);
    assert!(query.contains("&rlHdrMinMillinits=5&rlHdrPeakNits=1450&rlHdrMaxFallNits=520&"));

    // Hosts without HdrCalibrationVersion (including stock Moonlight/GFE/older Rubylight)
    // receive zero rlHdr* calibration parameters.
    assert!(!req.query(&rubylight(), false).contains("rlHdrPeakNits"));
    assert!(
        !req.query(&HostCapabilities::UNKNOWN, false)
            .contains("rlHdrPeakNits")
    );
    let input_only = LaunchRequest {
        role: AppRole::InputOnly,
        ..req.clone()
    };
    assert!(!input_only.query(&offering, false).contains("rlHdrPeakNits"));

    // SDR launches omit rlHdr* calibration parameters even when rtx_hdr is enabled.
    for rtx_hdr in [None, Some(true)] {
        let sdr = LaunchRequest {
            hdr: false,
            rtx_hdr,
            ..req.clone()
        };
        let sdr_query = sdr.query(&offering, false);
        assert!(
            !sdr_query.contains("rlHdrPeakNits"),
            "{rtx_hdr:?}: {sdr_query}"
        );
        assert!(
            !sdr_query.contains("rlHdrMinMillinits"),
            "{rtx_hdr:?}: {sdr_query}"
        );
        assert!(
            !sdr_query.contains("rlHdrMaxFallNits"),
            "{rtx_hdr:?}: {sdr_query}"
        );
    }
}

#[test]
fn gamepad_override_parameter_is_capability_gated_and_validated() {
    let offering = ServerInfo::parse(
        &RUBYLIGHT.replace(
            "</root>",
            "<GamepadOverrideVersion>1</GamepadOverrideVersion></root>",
        ),
        47989,
    )
    .unwrap()
    .capabilities;
    assert!(offering.has(Feature::GamepadOverride));
    assert!(!rubylight().has(Feature::GamepadOverride));
    assert!(!HostCapabilities::UNKNOWN.has(Feature::GamepadOverride));

    let steam = LaunchRequest {
        gamepad: Some("vhf_steam".into()),
        ..request()
    };
    assert!(
        steam
            .query(&offering, false)
            .contains("&rlGamepad=vhf_steam&")
    );

    // Canonical case/whitespace normalization succeeds; non-canonical/auto/invalid values omit it.
    let trimmed = LaunchRequest {
        gamepad: Some("  VHF_STEAM ".into()),
        ..request()
    };
    assert!(
        trimmed
            .query(&offering, false)
            .contains("&rlGamepad=vhf_steam&")
    );

    // Input-only still carries gamepads; Remote Monitor has no controllers so it omits rlGamepad.
    let input_only = LaunchRequest {
        role: AppRole::InputOnly,
        ..steam.clone()
    };
    assert!(
        input_only
            .query(&offering, false)
            .contains("&rlGamepad=vhf_steam&")
    );
    let monitor = LaunchRequest {
        role: AppRole::RemoteMonitor,
        ..steam.clone()
    };
    assert!(!monitor.query(&offering, false).contains("rlGamepad"));

    // Hosts without GamepadOverrideVersion never receive rlGamepad.
    assert!(!steam.query(&rubylight(), false).contains("rlGamepad"));
    assert!(
        !steam
            .query(&HostCapabilities::UNKNOWN, false)
            .contains("rlGamepad")
    );
    assert_eq!(
        steam.query(&rubylight(), false),
        request().query(&rubylight(), false)
    );

    // None, "auto", non-canonical aliases, and unknown values are omitted.
    for value in [None, Some(""), Some("auto"), Some("steam"), Some("invalid")] {
        let req = LaunchRequest {
            gamepad: value.map(str::to_owned),
            ..request()
        };
        assert!(
            !req.query(&offering, false).contains("rlGamepad"),
            "{value:?}"
        );
    }
}

#[test]
fn acked_ltr_parameter_is_omitted_when_disabled() {
    let offering = ServerInfo::parse(
        &RUBYLIGHT.replace("</root>", "<LtrAckVersion>1</LtrAckVersion></root>"),
        47989,
    )
    .unwrap()
    .capabilities;
    assert!(offering.has(Feature::AckedLtr));

    let no_ltr = LaunchRequest {
        acked_ltr: false,
        ..request()
    };
    assert!(request().query(&offering, false).contains("&rlLtrAck=1"));
    assert!(!no_ltr.query(&offering, false).contains("rlLtrAck"));
    assert!(
        !request()
            .query(&HostCapabilities::UNKNOWN, false)
            .contains("rlLtrAck")
    );
}

#[test]
fn a_refusal_has_a_reason_only_where_the_host_names_one_this_client_knows() {
    let answer = |verb: &str, extra: &str| {
        let reply = format!(
            r#"<root status_code="503" status_message="Somebody else is signed in"><{verb}>0</{verb}>{extra}</root>"#
        );
        parse_launch_reply(&reply, verb == "resume").unwrap_err()
    };
    for verb in ["gamesession", "resume"] {
        let named = answer(verb, "<launchRefusal>other_account</launchRefusal>");
        assert!(
            matches!(&named, Error::OtherAccount { code: 503, message } if message == "Somebody else is signed in"),
            "{verb}: {named:?}"
        );
        // An older host names nothing, whatever its words say; a newer one may name another reason.
        for extra in [
            "",
            "<launchRefusal/>",
            "<launchRefusal>tomorrow</launchRefusal>",
        ] {
            let plain = answer(verb, extra);
            assert!(
                matches!(&plain, Error::Status { code: 503, message } if message == "Somebody else is signed in"),
                "{verb} {extra}: {plain:?}"
            );
            assert_eq!(
                (plain.to_string(), plain.http_status()),
                (named.to_string(), named.http_status())
            );
        }
    }
}

#[test]
fn a_paused_launch_never_falls_through_to_an_ordinary_launch() {
    let native: crate::http::NativeCapabilities = serde_json::from_str(
        r#"{"api_version":1,"host":{"name":"RL","version":"8.1.6","unique_id":"rl"},"features":["session.quick_suspend","session.pause_and_play"],"permissions":{"list":true,"view":true,"launch":true,"host_control":false}}"#,
    )
    .unwrap();
    let xml =
        include_str!("../../../../app/src/test/resources/protocol/rubylight-30-serverinfo.xml")
            .replace(
                "</root>",
                "<QuickSuspendVersion>1</QuickSuspendVersion></root>",
            );
    let offered = ServerInfo::parse(&xml, 47989)
        .unwrap()
        .capabilities
        .with_native(&native);
    let mut launch = request();
    assert_eq!(
        launch.route(LaunchVerb::Launch, &offered).unwrap(),
        "launch"
    );
    launch.pause_and_play = Some("6b023ddd-1064-4d6c-9224-4d6b41007e82".to_owned());
    assert_eq!(
        launch.route(LaunchVerb::Launch, &offered).unwrap(),
        "launch-paused"
    );
    assert!(launch.route(LaunchVerb::Resume, &offered).is_err());
    assert!(
        launch
            .route(LaunchVerb::Launch, &HostCapabilities::UNKNOWN)
            .is_err()
    );
    launch.confirm_replace = true;
    assert!(launch.route(LaunchVerb::Launch, &offered).is_err());
    launch.confirm_replace = false;
    launch.pause_and_play = Some("".to_owned());
    assert!(launch.route(LaunchVerb::Launch, &offered).is_err());
}

#[test]
fn only_a_full_stream_that_wants_the_running_game_asks_for_it() {
    for role in [AppRole::Stream, AppRole::InputOnly, AppRole::RemoteMonitor] {
        for running_game in [false, true] {
            let launch = LaunchRequest {
                role,
                running_game,
                ..request()
            };
            assert_eq!(
                launch
                    .query(&rubylight(), false)
                    .contains("&rlRunningGame=1"),
                running_game && role == AppRole::Stream
            );
        }
    }
}

#[test]
fn guests_changed_requires_an_offered_version_and_a_full_stream() {
    for version in ["", "0", "1", "2"] {
        let field = format!("<GuestsChangedVersion>{version}</GuestsChangedVersion></root>");
        let caps = ServerInfo::parse(&RUBYLIGHT.replace("</root>", &field), 47989)
            .unwrap()
            .capabilities;
        let caps = HostCapabilities::from_versioned_json(&caps.to_versioned_json().unwrap());
        for role in [AppRole::Stream, AppRole::InputOnly, AppRole::RemoteMonitor] {
            let launch = LaunchRequest { role, ..request() };
            assert_eq!(
                launch.query(&caps, false).contains("&rlGuestsChanged=1&"),
                role == AppRole::Stream && version == "1"
            );
        }
    }
    assert!(
        !request()
            .query(&rubylight(), false)
            .contains("rlGuestsChanged")
    );
}

#[test]
fn access_notice_requires_an_offered_version_and_a_full_stream() {
    for version in ["", "0", "1", "2"] {
        let field = format!("<AccessNoticeVersion>{version}</AccessNoticeVersion></root>");
        let caps = ServerInfo::parse(&RUBYLIGHT.replace("</root>", &field), 47989)
            .unwrap()
            .capabilities;
        let caps = HostCapabilities::from_versioned_json(&caps.to_versioned_json().unwrap());
        for role in [AppRole::Stream, AppRole::InputOnly, AppRole::RemoteMonitor] {
            let launch = LaunchRequest { role, ..request() };
            assert_eq!(
                launch.query(&caps, false).contains("&rlAccessNotice=1&"),
                role == AppRole::Stream && version == "1"
            );
        }
    }
}
