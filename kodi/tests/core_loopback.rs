//! Integration test proving `nightjar-kodi` (with `--features protocol`) pairs over real
//! loopback HTTP/mTLS through `nightjar-core`/`nightjar-policy` and streams in `--no-display`
//! mode against the repo's own loopback test host (`session_loopback/host.rs`).

#![cfg(feature = "protocol")]

#[path = "../../protocol/client/tests/session_loopback/host.rs"]
mod host;
#[path = "../../protocol/client/tests/session_loopback/media.rs"]
mod media;

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use nightjar_core::http::{ClientIdentity, HostClient, crypto, der};
use nightjar_core::sdp::{SCM_H264, StreamConfig, VIDEO_FORMAT_H264};
use nightjar_core::session::{HostInfo, Interrupt, Location, SessionConfig};
use nightjar_core::video::FrameType;
use nightjar_kodi::session_bridge::{
    NoDisplayVideoSink, PairBridgeError, pair_with_host, start_headless_stream,
};
use nightjar_policy::hosts::PairFailureKind;
use rustls::pki_types::pem::PemObject as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use host::{Media, start_host};
use media::{KEY, PACKET_SIZE, Packetizer, audio_stream, h264_idr, h264_p};

fn until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    pred()
}

#[derive(Default)]
struct PairingState {
    pin: String,
    key: Option<[u8; 16]>,
    client_cert: Option<Vec<u8>>,
    server_secret: [u8; 16],
    server_challenge: [u8; 16],
    client_hash: Vec<u8>,
}

fn xml_reply(fields: &[(&str, String)]) -> String {
    let mut s = "<root status_code=\"200\">".to_owned();
    for (k, v) in fields {
        s.push_str(&format!("<{k}>{v}</{k}>"));
    }
    s + "</root>"
}

fn read_http_target(stream: &mut impl Read) -> Option<String> {
    let mut buf = Vec::new();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader.read_line(&mut line).ok()?;
    if n == 0 {
        return None;
    }
    let target = line.split_whitespace().nth(1)?.to_owned();
    loop {
        buf.clear();
        let bytes = reader.read_until(b'\n', &mut buf).ok()?;
        if bytes == 0 || buf == b"\r\n" || buf == b"\n" {
            break;
        }
    }
    Some(target)
}

fn write_http_xml(stream: &mut impl Write, body: &str) {
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

struct RealPairingServer {
    http_port: u16,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl RealPairingServer {
    fn start(pin: &str) -> Self {
        let host_pem = include_str!("../../protocol/client/tests/fixtures/tls/host.pem");
        let host_key = include_str!("../../protocol/client/tests/fixtures/tls/host.key");
        let host_id = Arc::new(
            ClientIdentity::from_pem("fedcba9876543210", host_pem, host_key)
                .expect("host fixture identity"),
        );

        let cert = CertificateDer::from_pem_slice(host_pem.as_bytes()).expect("host cert der");
        let key = PrivateKeyDer::from_pem_slice(host_key.as_bytes()).expect("host key der");
        let tls_cfg = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .expect("rustls server config"),
        );

        let http_listener = TcpListener::bind("127.0.0.1:0").expect("bind http");
        let https_listener = TcpListener::bind("127.0.0.1:0").expect("bind https");
        let http_port = http_listener.local_addr().unwrap().port();
        let https_port = https_listener.local_addr().unwrap().port();
        http_listener.set_nonblocking(true).unwrap();
        https_listener.set_nonblocking(true).unwrap();

        let state = Arc::new(Mutex::new(PairingState {
            pin: pin.to_owned(),
            server_secret: [0x11; 16],
            server_challenge: [0x22; 16],
            ..Default::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));

        let http_stop = stop.clone();
        let http_state = state.clone();
        let http_id = host_id.clone();
        let t_http = thread::spawn(move || {
            while !http_stop.load(Ordering::Relaxed) {
                let Ok((mut stream, _)) = http_listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let _ = stream.set_nonblocking(false);
                let Some(target) = read_http_target(&mut stream) else {
                    continue;
                };
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let body = match path {
                    "/serverinfo" => xml_reply(&[
                        ("hostname", "loopback-host".into()),
                        ("appversion", "7.1.431.-1".into()),
                        ("GfeVersion", "3.23.0.74".into()),
                        ("uniqueid", "fedcba9876543210".into()),
                        ("HttpsPort", https_port.to_string()),
                        ("ExternalPort", http_port.to_string()),
                        ("PairStatus", "0".into()),
                        ("currentgame", "0".into()),
                        ("state", "SUNSHINE_SERVER_FREE".into()),
                    ]),
                    "/pair" => handle_pair_query(query, &mut http_state.lock().unwrap(), &http_id),
                    "/unpair" => xml_reply(&[("paired", "0".into())]),
                    _ => xml_reply(&[("error", path.to_owned())]),
                };
                write_http_xml(&mut stream, &body);
            }
        });

        let https_stop = stop.clone();
        let t_https = thread::spawn(move || {
            while !https_stop.load(Ordering::Relaxed) {
                let Ok((mut tcp, _)) = https_listener.accept() else {
                    thread::sleep(Duration::from_millis(5));
                    continue;
                };
                let _ = tcp.set_nonblocking(false);
                let Ok(mut conn) = rustls::ServerConnection::new(tls_cfg.clone()) else {
                    continue;
                };
                let mut tls = rustls::Stream::new(&mut conn, &mut tcp);
                let Some(target) = read_http_target(&mut tls) else {
                    continue;
                };
                let body = if target.starts_with("/pair") {
                    xml_reply(&[("paired", "1".into())])
                } else {
                    xml_reply(&[("paired", "0".into())])
                };
                write_http_xml(&mut tls, &body);
            }
        });

        Self {
            http_port,
            stop,
            threads: vec![t_http, t_https],
        }
    }
}

impl Drop for RealPairingServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(("127.0.0.1", self.http_port));
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

fn handle_pair_query(query: &str, state: &mut PairingState, host_id: &ClientIdentity) -> String {
    let args: HashMap<String, String> = query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
    if args.get("phrase").map(String::as_str) == Some("getservercert") {
        let salt = der::hex_decode(&args["salt"]).unwrap();
        let pem = String::from_utf8(der::hex_decode(&args["clientcert"]).unwrap()).unwrap();
        state.client_cert = Some(der::pem_decode(&pem, "CERTIFICATE").unwrap());
        let mut salted = salt;
        salted.extend_from_slice(state.pin.as_bytes());
        state.key = Some(crypto::sha256(&salted)[..16].try_into().unwrap());
        return xml_reply(&[
            ("paired", "1".into()),
            (
                "plaincert",
                der::hex_encode(host_id.certificate_pem().as_bytes()),
            ),
        ]);
    }
    let key = state.key.expect("key derived in getservercert");
    if let Some(v) = args.get("clientchallenge") {
        let challenge = crypto::aes_ecb(&key, &der::hex_decode(v).unwrap(), false);
        let sig = &der::parse_certificate(host_id.certificate_der())
            .unwrap()
            .signature;
        let mut response = crypto::sha256(&[&challenge[..], sig, &state.server_secret].concat());
        response.extend_from_slice(&state.server_challenge);
        let encrypted = crypto::aes_ecb(&key, &response, true);
        return xml_reply(&[
            ("paired", "1".into()),
            ("challengeresponse", der::hex_encode(&encrypted)),
        ]);
    }
    if let Some(v) = args.get("serverchallengeresp") {
        state.client_hash = crypto::aes_ecb(&key, &der::hex_decode(v).unwrap(), false);
        let mut secret = state.server_secret.to_vec();
        secret.extend_from_slice(&host_id.sign(&state.server_secret).unwrap());
        return xml_reply(&[
            ("paired", "1".into()),
            ("pairingsecret", der::hex_encode(&secret)),
        ]);
    }
    if let Some(v) = args.get("clientpairingsecret") {
        let secret = der::hex_decode(v).unwrap();
        let client = der::parse_certificate(state.client_cert.as_ref().unwrap()).unwrap();
        let expected = crypto::sha256(
            &[&state.server_challenge[..], &client.signature, &secret[..16]].concat(),
        );
        let ok = expected == state.client_hash
            && crypto::verify(&client, &secret[..16], &secret[16..]).unwrap();
        return xml_reply(&[("paired", if ok { "1" } else { "0" }.into())]);
    }
    xml_reply(&[("paired", "0".into())])
}

#[test]
fn pairs_and_streams_headless_against_repo_loopback_host() {
    let client_id = Arc::new(
        ClientIdentity::from_pem(
            "0123456789abcdef",
            include_str!("../../protocol/client/tests/fixtures/tls/client.pem"),
            include_str!("../../protocol/client/tests/fixtures/tls/client.key"),
        )
        .expect("client fixture identity"),
    );

    // 1. Wrong PIN classifies cleanly through nightjar-policy over real HTTP.
    let wrong_server = RealPairingServer::start("1234");
    let wrong_client = HostClient::new("127.0.0.1", wrong_server.http_port, client_id.clone())
        .expect("host client");
    let wrong_info = wrong_client.server_info(true).expect("serverinfo");
    match pair_with_host(&wrong_client, &wrong_info, "9999") {
        Err(PairBridgeError::Rejected(PairFailureKind::PinWrong)) => {}
        other => panic!("expected PinWrong, got {other:?}"),
    }
    drop(wrong_server);

    // 2. Correct PIN completes full 4-step HTTP pairing + pinned HTTPS pairchallenge.
    let server = RealPairingServer::start("4242");
    let client = HostClient::new("127.0.0.1", server.http_port, client_id).expect("host client");
    let info = client.server_info(true).expect("serverinfo");
    let cert_pem = pair_with_host(&client, &info, "4242").expect("pairing succeeds");
    assert!(cert_pem.contains("BEGIN CERTIFICATE"));
    drop(server);

    // 3. Start the repo's real loopback RTSP + ENet + UDP FakeHost and stream headless.
    let host = start_host(None);
    let config = SessionConfig {
        stream: StreamConfig {
            width: 1280,
            height: 720,
            fps: 60,
            packet_size: PACKET_SIZE as i32,
            remote_input_aes_key: KEY,
            supported_video_formats: VIDEO_FORMAT_H264,
            ..Default::default()
        },
        location: Location::Auto,
        receive_coalescing: true,
        ..Default::default()
    };
    let (session, stats) = start_headless_stream(
        &HostInfo {
            address: "127.0.0.1".into(),
            app_version: "7.1.431.-1".into(),
            rtsp_session_url: Some(format!("rtsp://127.0.0.1:{}", host.rtsp_port)),
            server_codec_mode_support: SCM_H264,
        },
        config,
        &Interrupt::default(),
    )
    .expect("headless session starts");

    assert!(stats.lock().unwrap().started);
    assert_eq!(stats.lock().unwrap().stages.len(), 11);

    let video_peer = host.peer(Media::Video);
    let audio_peer = host.peer(Media::Audio);

    let mut packetizer = Packetizer {
        seq: 100,
        spi: 0,
        frame: 1,
    };
    for (payload, kind) in [(&h264_idr(), 2u8), (&h264_p(), 1u8), (&h264_p(), 1u8)] {
        for pkt in packetizer.frame(payload, kind) {
            host.video.send_to(&pkt, video_peer).expect("send video");
        }
        thread::sleep(Duration::from_millis(20));
    }
    let audio_pkts = audio_stream(200);
    let (backlog, playable) = audio_pkts.split_at(audio_pkts.len() / 2);
    for pkt in backlog {
        host.audio.send_to(pkt, audio_peer).expect("send audio backlog");
    }
    thread::sleep(Duration::from_millis(50));
    for pkt in playable {
        host.audio.send_to(pkt, audio_peer).expect("send audio");
    }

    let ok = until(Duration::from_secs(5), || {
        let s = stats.lock().unwrap();
        s.video_frames.len() >= 2 && s.audio_packets >= 4
    });
    assert!(ok, "timed out waiting for media: {:?}", *stats.lock().unwrap());

    {
        let s = stats.lock().unwrap();
        assert_eq!(s.video_frames[0].1, FrameType::Idr);
        assert!(s.video_frames.len() >= 2);
        assert!(s.audio_packets >= 4);
    }

    drop(session);

    // 4. Verify the headless video sink enforces the HEVC multi-slice TV-stick guard.
    let guard_stats = Arc::new(Mutex::new(Default::default()));
    let mut hevc_sink = NoDisplayVideoSink::new(guard_stats.clone(), true);
    nightjar_core::session::VideoDecoder::setup(
        &mut hevc_sink,
        &nightjar_core::session::VideoSetup {
            format: 0x0100, // H.265
            width: 1920,
            height: 1080,
            fps: 60,
            chroma_packing: 0,
            logical_width: 1920,
            logical_height: 1080,
            color_space: 0,
            color_range: 0,
        },
    )
    .unwrap();
    let multi = [0, 0, 0, 1, 1 << 1, 1, 0xaa, 0, 0, 1, 1 << 1, 1, 0xbb];
    let frame = nightjar_core::video::Frame {
        number: 1,
        frame_type: FrameType::P,
        data: multi.to_vec().into(),
        buffers: vec![nightjar_core::video::FrameBuffer {
            kind: nightjar_core::video::BufferType::PicData,
            range: 0..multi.len(),
        }],
        ..Default::default()
    };
    assert_eq!(
        nightjar_core::session::VideoDecoder::submit(&mut hevc_sink, &frame),
        nightjar_core::session::DecodeStatus::NeedIdr
    );
    assert_eq!(guard_stats.lock().unwrap().rejected_hevc_multi_slice, 1);
}
