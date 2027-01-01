//! Nightjar polling, app discovery, launch and resume against three explicit capability sets.
//! Real HostClient and HTTP/TLS on loopback. The pairing tests also cover the first HTTP poll.
use super::{
    MockHost, Reply, ServerOptions, client_identity, host_identity, paired_client, read_head,
    request, serve_tls, snapshot::check,
};
use nightjar_core::http::{AppControl, AppRole, NativeCapabilities};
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
const EXTENSIONS: &str = concat!(
    "<LaunchCurtainVersion>1</LaunchCurtainVersion><ScreenChangeVersion>1</ScreenChangeVersion>",
    "<GuestsChangedVersion>1</GuestsChangedVersion><AutoRateCheckVersion>1</AutoRateCheckVersion>",
    "<HdrDynamicControl>1</HdrDynamicControl><HdrCalibrationVersion>1</HdrCalibrationVersion>",
    "<NvidiaEnhancements>3</NvidiaEnhancements><GamepadOverrideVersion>1</GamepadOverrideVersion>",
    "<QuickSuspendVersion>1</QuickSuspendVersion><SecondScreenVersion>1</SecondScreenVersion>"
);
const NATIVE: &str = r#"{
    "api_version":1,
    "host":{"name":"PC","version":"8.3.1","unique_id":"PC-42"},
    "features":["session.mic_only","session.speakers_only","session.launch_monitor",
        "session.quick_suspend","session.pause_and_play","audio.headphone_surround"],
    "permissions":{"list":true,"view":true,"launch":true,"host_control":true}
}"#;
const TARGET: &str = "42.01234567-89ab-4cde-8123-456789abcdef.0";

fn info(profile: &str, paired: bool) -> String {
    let extras = match profile {
        "sunshine" => String::new(),
        "older" => OLDER.into(),
        "current" => OLDER.replace("2.2.21", "8.3.1") + CURRENT + EXTENSIONS,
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
        info.game_stream().app_version,
        info.game_stream().gfe_version,
        caps.family()
    )
    .unwrap();
    writeln!(
        trace,
        "ports {} {} paired {} state {} game {} {:?} codecs {} permission {:?}",
        info.https_port,
        info.external_port,
        info.paired,
        info.game_stream().state,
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
                "/serverinfo" => info(profile, true),
                "/applist" => concat!(
                    r#"<root status_code="200"><App><AppTitle>Test &amp; Game</AppTitle>"#,
                    "<UUID>u 42</UUID><IDX>0</IDX><ID>42</ID>",
                    "<IsHdrSupported>1</IsHdrSupported></App></root>"
                )
                .into(),
                "/launch" | "/resume" => {
                    let key = if path == "/launch" {
                        "gamesession"
                    } else {
                        "resume"
                    };
                    let target = if profile == "current" {
                        format!("<GameQuitTarget>{TARGET}</GameQuitTarget>")
                    } else {
                        String::new()
                    };
                    format!(
                        r#"<root status_code="200"><{key}>1</{key}><sessionUrl0>rtspenc://127.0.0.1:48010</sessionUrl0>{target}</root>"#
                    )
                }
                _ => panic!("unexpected {path}"),
            };
            reply(body)
        });
        let client = paired_client(&host);
        let (mut paired, path) = client.server_info_polled(true).unwrap();
        if profile == "current" {
            let native: NativeCapabilities = serde_json::from_str(NATIVE).unwrap();
            paired.capabilities = paired.capabilities.with_native(&native);
        }
        writeln!(trace, "--- HTTPS {path:?} ---").unwrap();
        poll(&mut trace, &paired);
        let apps = client.app_list(&paired.capabilities).unwrap();
        for app in &apps {
            assert_eq!(app.control, AppControl::None);
            writeln!(
                trace,
                "app {} title {:?} uuid {:?} index {:?} art {:?} hdr {} desktop {} monitor-resume {} control none",
                app.id, app.name, app.uuid, app.host_index, app.art_version, app.hdr_supported,
                app.desktop, app.monitor_resume
            ).unwrap();
        }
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
        for (verb, result) in [("launch", launch), ("resume", resume)] {
            let target = result
                .game_target
                .map(|t| t.to_string())
                .unwrap_or_default();
            assert!(result.warning.is_none());
            writeln!(
                trace,
                "{verb} target {target:?} targeted {} desktop {} address {:?} rtsp {:?} warning none",
                result.targeted_quit, result.desktop, result.stream_address, result.ticket.rtsp_session_url()
            ).unwrap();
        }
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

/// Capabilities from both discovery APIs. Each mutually exclusive variant gets its
/// complete request line, including parameters appended after the common query.
#[test]
fn gamestream_launch_variants() {
    let host = tls(|method, path, _| {
        assert_eq!(method, "GET");
        if path == "/api/native/v1/capabilities" {
            return Reply {
                content_type: "application/json",
                ..reply(NATIVE.into())
            };
        }
        assert!(matches!(path, "/launch" | "/launch-paused"));
        reply(r#"<root status_code="200"><gamesession>1</gamesession><sessionUrl0>rtspenc://127.0.0.1:48010</sessionUrl0></root>"#.into())
    });
    let mut client = paired_client(&host);
    let mut pc = ServerInfo::parse(&info("current", true), 47989).unwrap();
    let native = client.native_capabilities_with_files().unwrap();
    pc.capabilities = pc.capabilities.with_native(&native);
    let full = LaunchRequest {
        app_id: 42,
        app_uuid: "u 42".into(),
        ri_key: core::array::from_fn(|i| i as u8),
        ri_key_id: -9,
        width: 1972,
        height: 1248,
        other_screen: Some((2448, 1848)),
        launch_monitor: Some("{display & 1}".into()),
        launch_curtain: true,
        running_game: true,
        session_switch: true,
        usb_start: Some("a1b2".into()),
        headphone_surround: Some(true),
        gamepad_mask: 3,
        playstation_mask: 2,
        prepared_controllers: "0:dualsense".into(),
        gamepad: Some("vhf_steam".into()),
        persist_gamepads: true,
        hdr: true,
        hdr_static_only: true,
        hdr_calibration: Some(rubylight_protocol::hdr_calibration::HdrCalibrationVolume {
            min_millinits: 5,
            peak_nits: 1450,
            max_fall_nits: 520,
        }),
        rtx_hdr: Some(true),
        rtx_video: Some(false),
        acked_ltr: true,
        auto_rate: Some(nightjar_policy::rate_check::AutoRate {
            wanted_kbps: 28284,
            link_mbps: 1000,
            remote: true,
            path: "synthetic".into(),
            mobile: false,
        }),
        fec: Some(FecChoice::Fixed(15)),
        rate_change: true,
        clipboard_sync: true,
        motion_cover: true,
        party_audio: true,
        client_refresh_rate_x100: 5994,
        ..Default::default()
    };
    for name in ["hdr", "sdr", "mic", "speakers", "second", "paused"] {
        let mut req = full.clone();
        client.set_second_screen(name == "second");
        match name {
            "sdr" => {
                req.hdr = false;
                req.ten_bit_sdr = true;
            }
            "mic" | "speakers" => {
                req.role = AppRole::InputOnly;
                req.mic_only = name == "mic";
                req.speakers_only = name == "speakers";
            }
            "paused" => req.pause_and_play = Some("01234567-89ab-4cde-8123-456789abcdef".into()),
            _ => {}
        }
        client.launch(&req, &pc).unwrap().unwrap();
        let seen = host.seen.lock().unwrap();
        let captured = request::head(&seen.last().unwrap().head, host.port);
        check(
            &format!("launch/{name}"),
            captured.split_inclusive('\n').next().unwrap(),
        );
    }
    let seen = host.seen.lock().unwrap();
    assert_eq!(seen.len(), 7);
    check("http/native", &request::head(&seen[0].head, host.port));
}
