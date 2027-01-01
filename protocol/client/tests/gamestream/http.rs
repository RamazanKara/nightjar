//! Nightjar polling, app discovery, launch and resume against three explicit capability sets.
//! Real HostClient and HTTP/TLS on loopback. The pairing tests also cover the first HTTP poll.
use super::{
    MockHost, Reply, ServerOptions, client_identity, host_identity, paired_client, read_head,
    request, serve_tls, snapshot::check,
};
use nightjar_core::http::{
    Feature, HostClient, HostDisplay, LaunchRequest, PairResult, ServerInfo,
};
use rubylight_protocol::{
    fec_report::FecChoice,
    session_cipher::{PAKE_FINISH_PATH, PAKE_START_PATH},
};
use rubylight_wire::spake2;
use std::{fmt::Write as _, io::Write, net::TcpListener};

const OLDER: &str = "<RustHostVersion>2.2.21</RustHostVersion><Permission>119480064</Permission><VirtualDisplayCapable>true</VirtualDisplayCapable><VirtualDisplayDriverReady>true</VirtualDisplayDriverReady><ControllerPreparation>1</ControllerPreparation>";
const CURRENT: &str = "<HostPlatform>windows</HostPlatform><NativeApiVersion>1</NativeApiVersion><GameQuitTarget>none</GameQuitTarget><FecControlVersion>1</FecControlVersion><PairingPakeVersion>1</PairingPakeVersion><SessionCiphers>7</SessionCiphers><DisplayScaleVersion>1</DisplayScaleVersion><MaxVideoPacket>8192</MaxVideoPacket><PartyAudioVersion>1</PartyAudioVersion><InputRepeatVersion>1</InputRepeatVersion><MotionCoverVersion>1</MotionCoverVersion><LtrAckVersion>1</LtrAckVersion><FecGf16Version>1</FecGf16Version>";
const TARGET: &str = "42.01234567-89ab-4cde-8123-456789abcdef.0";

fn info(profile: &str, paired: bool) -> String {
    let extras = match profile {
        "sunshine" => String::new(),
        "older" => OLDER.into(),
        "current" => OLDER.replace("2.2.21", "8.3.1") + CURRENT,
        _ => unreachable!(),
    };
    let paired = u8::from(paired);
    format!(
        r#"<root status_code="200"><hostname>Test &amp; PC</hostname><uniqueid>PC-42</uniqueid><appversion>7.1.431.-1</appversion><GfeVersion>3.23.0.74</GfeVersion><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>{paired}</PairStatus><currentgame>42</currentgame><currentgameuuid>u 42</currentgameuuid><state>SUNSHINE_SERVER_BUSY</state><ServerCodecModeSupport>769</ServerCodecModeSupport>{extras}</root>"#
    )
}

fn reply(body: String) -> Reply {
    Reply {
        status: 200,
        content_type: "application/xml",
        cache_control: None,
        body: body.into_bytes(),
    }
}

fn tls(handler: impl Fn(&str, &str, &[u8]) -> Reply + Send + 'static) -> MockHost {
    serve_tls(
        host_identity(),
        ServerOptions {
            mandatory_client_cert: true,
            read_body: true,
            ignore_write_errors: false,
        },
        handler,
    )
}

fn poll(trace: &mut String, info: &ServerInfo) {
    let caps = &info.capabilities;
    let offered: Vec<_> = Feature::ALL.into_iter().filter(|f| caps.has(*f)).collect();
    writeln!(
        trace,
        "host {:?} {:?} {} {:?} {:?} {:?}",
        info.hostname,
        info.host_platform,
        info.unique_id,
        info.app_version,
        info.gfe_version,
        caps.family()
    )
    .unwrap();
    writeln!(
        trace,
        "ports {} {} paired {} state {} game {} {:?} codecs {} permission {:?}",
        info.https_port,
        info.external_port,
        info.paired,
        info.state,
        info.current_game,
        info.current_game_uuid,
        info.server_codec_mode_support,
        info.permission
    )
    .unwrap();
    writeln!(trace, "features {offered:?}").unwrap();
}

#[test]
fn gamestream_http_profiles() {
    for profile in ["sunshine", "older", "current"] {
        let xml = info(profile, false);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let plain = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let head = read_head(&mut socket).unwrap();
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}",
                xml.len()
            ).unwrap();
            request::head(&head, port)
        });
        let client = HostClient::new("127.0.0.1", port, client_identity()).unwrap();
        let (unpaired, path) = client.server_info_polled(false).unwrap();
        let mut trace = format!("--- HTTP {path:?} ---\n{}", plain.join().unwrap());
        poll(&mut trace, &unpaired);

        let host = tls(move |method, path, _| {
            assert_eq!(method, "GET");
            let body = match path {
                "/serverinfo"=>info(profile,true),
                "/applist"=>r#"<root status_code="200"><App><AppTitle>Test &amp; Game</AppTitle><UUID>u 42</UUID><IDX>0</IDX><ID>42</ID><IsHdrSupported>1</IsHdrSupported></App></root>"#.into(),
                "/launch"|"/resume"=>{
                    let key=if path=="/launch" {"gamesession"}else{"resume"};
                    let target=if profile=="current" {format!("<GameQuitTarget>{TARGET}</GameQuitTarget>")} else {String::new()};
                    format!(r#"<root status_code="200"><{key}>1</{key}><sessionUrl0>rtspenc://127.0.0.1:48010</sessionUrl0>{target}</root>"#)
                },
                _=>panic!("unexpected {path}")
            };
            reply(body)
        });
        let client = paired_client(&host);
        let (paired, path) = client.server_info_polled(true).unwrap();
        writeln!(trace, "--- HTTPS {path:?} ---").unwrap();
        poll(&mut trace, &paired);
        let apps = client.app_list(&paired.capabilities).unwrap();
        writeln!(trace, "apps {apps:?}").unwrap();
        let request = LaunchRequest {
            app_id: apps[0].id,
            app_uuid: apps[0].uuid.clone(),
            ri_key: core::array::from_fn(|i| i as u8),
            ri_key_id: -9,
            client_refresh_rate_x100: 5994,
            virtual_display: true,
            virtual_display_scale: 125,
            virtual_display_dpi: 150,
            host_display: HostDisplay::ExtendedPrimary,
            vrr: true,
            gamepad_mask: 3,
            playstation_mask: 2,
            prepared_controllers: "0:dualsense".into(),
            fec: Some(FecChoice::Fixed(15)),
            clipboard_sync: true,
            rate_change: true,
            session_switch: true,
            motion_cover: true,
            party_audio: true,
            ..Default::default()
        };
        let launch = client.launch(&request, &paired).unwrap().unwrap();
        let resume = client.resume(&request, &paired).unwrap().unwrap();
        writeln!(trace, "launch {launch:?}\nresume {resume:?}").unwrap();
        for seen in host.seen.lock().unwrap().iter() {
            assert_eq!(
                seen.client_certificate.as_deref(),
                Some(client_identity().certificate_der())
            );
            trace.push_str(&request::head(&seen.head, host.port));
        }
        check(&format!("http/{profile}"), &trace);
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn gamestream_pake() {
    let fingerprint = spake2::cert_fingerprint_der;
    let confirmation = std::sync::Mutex::new(String::new());
    let host = tls(move |method, path, bytes| {
        assert_eq!(method, "POST");
        let body: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        let result = match path {
            PAKE_START_PATH => {
                let msg = body["client_msg_hex"].as_str().unwrap();
                let bytes: Vec<_> = (0..msg.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&msg[i..i + 2], 16).unwrap())
                    .collect();
                let (server, reply) = spake2::start(
                    false,
                    "1234",
                    &fingerprint(client_identity().certificate_der()),
                    &fingerprint(host_identity().certificate_der()),
                );
                let proofs = server.finish(&bytes).unwrap();
                *confirmation.lock().unwrap() = hex(&proofs.client);
                serde_json::json!({"host_msg_hex":hex(&reply),"host_confirm_hex":hex(&proofs.host),"session_id":"fixture"})
            }
            PAKE_FINISH_PATH => {
                assert_eq!(body["client_confirm_hex"], *confirmation.lock().unwrap());
                serde_json::json!({"paired":true})
            }
            _ => panic!("unexpected {path}"),
        };
        Reply {
            content_type: "application/json",
            ..reply(result.to_string())
        }
    });
    let client = HostClient::new("127.0.0.1", 1, client_identity())
        .unwrap()
        .with_device_name("Test device")
        .with_https_port(host.port);
    let server_info = ServerInfo::parse(&info("current", false), 47989).unwrap();
    let paired = client.pair(&server_info, "1234").unwrap();
    assert!(matches!(paired, PairResult::Paired { .. }));
    assert_eq!(
        client.server_certificate_der().as_deref(),
        Some(host_identity().certificate_der())
    );
    let mut trace = String::new();
    for seen in host.seen.lock().unwrap().iter() {
        trace.push_str(&request::head(&seen.head, host.port));
        let body = std::str::from_utf8(&seen.body).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(body).unwrap();
        let key = if seen.path == PAKE_START_PATH {
            "client_msg_hex"
        } else {
            "client_confirm_hex"
        };
        let hex = parsed[key].as_str().unwrap();
        assert!(
            hex.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        writeln!(
            trace,
            "{}",
            body.replace(hex, &format!("[{} hex digits]", hex.len()))
        )
        .unwrap();
    }
    check("http/pake", &trace);
}
