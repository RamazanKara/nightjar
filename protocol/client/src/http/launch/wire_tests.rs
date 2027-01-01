//! What leaves the device for a start, as the host reads it: whole requests, not single parameters.

use super::super::serverinfo::{ServerInfo, tests::RUBYLIGHT};
use super::*;
use crate::connect::request::LaunchAsks;
use crate::http::native_api::session::ActionId;
use crate::http::tests::https_host_that_sends;
use crate::http::{DisplayLuminance, HostClient, InternetPlay, SECOND_SCREEN_PARAMETER};
use crate::stream_settings::AudioConfiguration;
use rubylight_protocol::fec_report::FecChoice;
use rubylight_protocol::hdr_calibration::HdrCalibrationVolume;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!(
            "../../../../../app/src/test/resources/protocol/",
            $name,
            "-serverinfo.xml"
        ))
    };
}

const STARTED: &str = r#"<root status_code="200"><gamesession>1</gamesession><resume>1</resume><sessionUrl0>rtsp://127.0.0.1:48010</sessionUrl0></root>"#;

fn caps(xml: &str) -> HostCapabilities {
    ServerInfo::parse(xml, 47989).unwrap().capabilities
}

/// Everything Nightjar can ask for, whatever the host.
fn everything() -> LaunchRequest {
    LaunchRequest {
        app_id: 881_448_767,
        app_uuid: "A1 B2".into(),
        width: 1972,
        height: 1248,
        fps: 60,
        launch_refresh_rate_x100: 5994,
        client_refresh_rate_x100: 5994,
        virtual_display: true,
        virtual_display_dpi: 200,
        host_display: HostDisplay::Exclusive,
        launch_monitor: Some("one".into()),
        vrr: true,
        hdr: true,
        ten_bit_sdr: true,
        audio: AudioConfiguration::SURROUND_51,
        ri_key: core::array::from_fn(|i| i as u8),
        ri_key_id: 7,
        prepared_controllers: "0".into(),
        gamepad_mask: 3,
        playstation_mask: 6,
        persist_gamepads: true,
        fec: FecChoice::parse("20"),
        rate_change: true,
        confirm_replace: true,
        session_switch: true,
        clipboard_sync: true,
        launch_curtain: true,
        running_game: true,
        party_audio: true,
        motion_cover: true,
        usb_start: Some("a1b2".into()),
        headphone_surround: Some(true),
        other_screen: Some((2448, 1848)),
        display_luminance: DisplayLuminance::from_display(1000.0, 0.005, 400.0, 1.0),
        hdr_calibration: Some(HdrCalibrationVolume {
            min_millinits: 5,
            peak_nits: 1000,
            max_fall_nits: 400,
        }),
        rtx_hdr: Some(true),
        rtx_video: Some(true),
        hdr_static_only: true,
        gamepad: Some("vhf_steam".into()),
        ..Default::default()
    }
}

/// The target of a request's first line with its random `uuid` checked and written as `UUID`.
fn target(head: &str) -> String {
    let line = head.lines().next().unwrap();
    let target = line.split(' ').nth(1).unwrap();
    let (before, rest) = target.split_once("&uuid=").unwrap();
    let (uuid, after) = rest.split_at(36);
    assert_eq!(uuid.as_bytes()[14], b'4', "{uuid}");
    assert!(after.is_empty() || after.starts_with('&'), "{after}");
    format!("{before}&uuid=UUID{after}")
}

/// A paired PC that keeps the heads of the requests it gets in `seen`.
fn pc(
    requests: usize,
    seen: Arc<Mutex<Vec<String>>>,
    answer: impl Fn(&str) -> String + Send + 'static,
) -> (HostClient, std::thread::JoinHandle<()>) {
    https_host_that_sends(Ipv4Addr::LOCALHOST, requests, move |head, tls| {
        seen.lock().unwrap().push(head.to_owned());
        let body = answer(head);
        let kind = if body.starts_with('{') {
            "application/json"
        } else {
            "application/xml"
        };
        write!(
            tls,
            "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    })
}

/// The heads the host gets for `calls`, answered with `answer`.
fn heads(
    requests: usize,
    answer: impl Fn(&str) -> String + Send + 'static,
    calls: impl FnOnce(HostClient),
) -> Vec<String> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (client, host) = pc(requests, seen.clone(), answer);
    calls(client);
    host.join().unwrap();
    seen.lock().unwrap().clone()
}

#[test]
fn other_hosts_get_the_same_request_whatever_this_device_wants() {
    let id = crate::http::identity::tests::fixture()
        .unique_id()
        .to_owned();
    // The rate and the display are all that differs, by what each offers.
    let display = "&virtualDisplay=1&scaleFactor=100";
    for (host, rate, display, sops) in [
        (fixture!("sunshine"), "60", String::new(), 1),
        (fixture!("apollo"), "59.94", display.to_owned(), 1),
        (
            fixture!("vibepollo"),
            "59.94",
            format!("{display}&clientVrrRequested=1"),
            1,
        ),
        (fixture!("gamestream"), "60", String::new(), 0),
    ] {
        let query = format!(
            "appid=881448767&appuuid=A1%20B2&mode=1972x1248x{rate}{display}&additionalStates=1&sops={sops}\
             &rikey=000102030405060708090A0B0C0D0E0F&rikeyid=7\
             &hdrMode=1&clientHdrCapVersion=0&clientHdrCapSupportedFlagsInUint32=0\
             &clientHdrCapMetaDataId=NV_STATIC_METADATA_TYPE_1&clientHdrCapDisplayData=0x0x0x0x0x0x0x0x0x0x0\
             &localAudioPlayMode=0&surroundAudioInfo=4128774&rlControllers=0\
             &remoteControllersBitmap=3&gcmap=3&psmap=2&gcpersist=1\
             &minBrightness=0.005&maxBrightness=1000.0&maxAverageBrightness=400.0\
             &rlRateChange=1&rlRunningGame=1&rlUsbStart=a1b2&corever=1"
        );
        let info = ServerInfo::parse(host, 47989).unwrap();
        let sent = heads(
            2,
            |_| STARTED.into(),
            |client| {
                let request = everything();
                client.launch(&request, &info).unwrap().unwrap();
                client.resume(&request, &info).unwrap().unwrap();
            },
        );
        for (head, verb) in sent.iter().zip(["launch", "resume"]) {
            assert_eq!(
                target(head),
                format!("/{verb}?{query}&uniqueid={id}&uuid=UUID"),
            );
        }
    }
}

#[test]
fn a_native_request_names_the_device_the_request_and_a_second_screen() {
    let id = crate::http::identity::tests::fixture()
        .unique_id()
        .to_owned();
    for second in [false, true] {
        let sent = heads(
            4,
            |_| "{}".into(),
            move |client| {
                let client = if second {
                    client.with_second_screen()
                } else {
                    client
                };
                // What they answer does not matter here.
                let _ = client.native_capabilities();
                let _ = client.library_with_unadded(true);
                let _ = client.session_action(ActionId::End);
                let _ = client.launch(&LaunchRequest::default(), &rubylight_info());
            },
        );
        let end = if second {
            format!("uniqueid={id}&uuid=UUID&{SECOND_SCREEN_PARAMETER}=1")
        } else {
            format!("uniqueid={id}&uuid=UUID")
        };
        let targets: Vec<String> = sent.iter().map(|head| target(head)).collect();
        assert_eq!(targets[0], format!("/api/native/v1/capabilities?{end}"));
        assert!(
            targets[1].starts_with("/api/native/v1/library?"),
            "{targets:?}"
        );
        assert_eq!(targets[2], format!("/api/native/v1/session/end?{end}"));
        assert!(sent[2].starts_with("POST "), "{}", sent[2]);
        assert!(targets[3].starts_with("/launch?appid=0&"), "{targets:?}");
        for target in &targets {
            assert!(target.ends_with(&end), "{target}");
            assert_eq!(target.matches('?').count(), 1, "{target}");
        }
    }
}

fn rubylight_info() -> ServerInfo {
    ServerInfo::parse(RUBYLIGHT, 47989).unwrap()
}

/// The start over Nightjar's own Tailscale: the PC itself says how to reach it, and the launch
/// then goes through that tunnel, which RTSP and media use too.
#[test]
fn a_start_over_tailscale_asks_the_pc_first_and_launches_through_the_tunnel() {
    const PLAY: &str = r#"{"version":1,"enabled":true,"ports":{"http":47989,"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}"#;
    let launches = Arc::new(Mutex::new(Vec::new()));
    let (end, tunnel) = pc(1, launches.clone(), |_| STARTED.into());
    let https = end.https_port_cached();
    let answer = |head: &str| {
        if head.starts_with("GET /serverinfo?") {
            RUBYLIGHT.replace(
                "</root>",
                "<RustHostInternetPlayVersion>1</RustHostInternetPlayVersion></root>",
            )
        } else {
            PLAY.into()
        }
    };
    let asked = heads(2, answer, |client| {
        let client = client.with_second_screen();
        let over = client
            .over_tailscale(|host_id, reply| {
                assert_eq!(host_id, "0123-ABCD");
                assert_eq!(reply, InternetPlay::parse(PLAY).unwrap());
                Ok(("127.0.0.1:47001".parse().unwrap(), https))
            })
            .unwrap();
        assert_eq!(over.http_port, 47001);
        let launched = over
            .launch_with_capabilities(
                LaunchVerb::Launch,
                &LaunchRequest::default(),
                &HostCapabilities::UNKNOWN,
                false,
                Duration::from_secs(5),
            )
            .unwrap()
            .unwrap();
        // The session goes where the launch went, not to the address the PC was added with.
        assert_eq!(launched.stream_address.as_deref(), Some("127.0.0.1"));
        // A player's Cancel reaches the tunnel's requests too.
        client.cancel_pending_requests();
        assert!(over.is_cancelled());
    });
    tunnel.join().unwrap();
    assert!(asked[0].starts_with("GET /serverinfo?"), "{}", asked[0]);
    assert!(
        asked[1].starts_with("GET /internet-play/v1?"),
        "{}",
        asked[1]
    );
    let launches = launches.lock().unwrap();
    assert!(launches[0].starts_with("GET /launch?appid=0&"));
    assert!(target(&launches[0]).ends_with("&uuid=UUID&rlSecondScreen=1"));

    // No tunnel, no launch: the words for it reach the player, or the player's own Cancel does.
    for cancel in [false, true] {
        heads(2, answer, |client| {
            let failed = client.over_tailscale(|_, _| {
                if cancel {
                    client.cancel_pending_requests();
                }
                Err("the PC did not answer".into())
            });
            match failed {
                Err(Error::Cancelled) => assert!(cancel),
                Err(Error::Io(e)) => {
                    assert!(!cancel);
                    assert_eq!(e.to_string(), "the PC did not answer");
                }
                _ => panic!("a start without a tunnel"),
            }
        });
    }
}

/// What the client acts on after the launch is what the query said, for every kind of host and role.
#[test]
fn what_a_launch_asked_for_is_what_its_query_says() {
    let offers = RUBYLIGHT.replace(
        "</root>",
        "<LaunchCurtainVersion>1</LaunchCurtainVersion><ScreenChangeVersion>1</ScreenChangeVersion></root>",
    );
    let (mut all, mut none) = (0, 0);
    for caps in [
        HostCapabilities::UNKNOWN,
        caps(fixture!("sunshine")),
        caps(fixture!("apollo")),
        caps(fixture!("vibepollo")),
        caps(fixture!("gamestream")),
        caps(fixture!("rubylight")),
        caps(RUBYLIGHT),
        caps(&offers),
    ] {
        for role in [AppRole::Stream, AppRole::RemoteMonitor, AppRole::InputOnly] {
            for bits in 0..16_u8 {
                let request = LaunchRequest {
                    role,
                    width: 1972,
                    height: 1248,
                    clipboard_sync: bits & 1 != 0,
                    launch_curtain: bits & 2 != 0,
                    other_screen: (bits & 4 != 0).then_some((2448, 1848)),
                    host_display: if bits & 8 != 0 {
                        HostDisplay::Physical
                    } else {
                        HostDisplay::HostDefault
                    },
                    ..Default::default()
                };
                let query = request.query(&caps, false);
                let asks = request.asks(&caps);
                assert_eq!(asks.clipboard_sync, query.contains("&rlClipboardSync=1"));
                assert_eq!(asks.launch_curtain, query.contains("&rlLaunchCurtain=1"));
                assert_eq!(
                    asks.other_screen.is_some(),
                    query.contains("&rlScreenChange=1&"),
                    "{query}"
                );
                all += u32::from(
                    asks.clipboard_sync && asks.launch_curtain && asks.other_screen.is_some(),
                );
                none += u32::from(asks == LaunchAsks::default());
            }
        }
    }
    assert!(all > 0 && none > 0, "{all} {none}");
}

#[test]
fn a_ticket_tells_the_session_what_the_host_said() {
    let sunshine = ServerInfo::parse(fixture!("sunshine"), 47989).unwrap();
    let launched = parse_launch_reply(STARTED, false).unwrap().unwrap();
    assert_eq!(
        launched.ticket.rtsp_session_url(),
        Some("rtsp://127.0.0.1:48010")
    );
    let host = launched
        .ticket
        .host_info("192.0.2.10".into(), &sunshine, 0x301);
    assert_eq!(host.address, "192.0.2.10");
    assert_eq!(host.app_version, "7.1.431.-1");
    assert_eq!(
        host.rtsp_session_url.as_deref(),
        Some("rtsp://127.0.0.1:48010")
    );
    assert_eq!(host.server_codec_mode_support, 0x301);

    // An old GFE names no URL, and a host may name neither its version nor its formats.
    let silent = ServerInfo::synthetic(true, 0, "", true, false, false, None);
    let old = parse_launch_reply(r#"<root status_code="200"><resume>1</resume></root>"#, true);
    let host = old
        .unwrap()
        .unwrap()
        .ticket
        .host_info("pc".into(), &silent, 0);
    assert_eq!(host.rtsp_session_url, None);
    assert_eq!(host.app_version, "7.1.431.-1");
    assert_eq!(host.server_codec_mode_support, SCM_H264);
}
