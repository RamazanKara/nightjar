//! Nightjar's public handshake against frozen Sunshine and pre-parallel Rubylight offers.
//! The Windows reconnect tests exercise both transports against today's actual server.
use super::snapshot::check;
use nightjar_core::{
    rtsp::{Handshake, HandshakeParams, MicrophoneState},
    sdp::{ENCFLG_ALL, SCM_H264, SCM_HEVC, StreamConfig, VIDEO_FORMAT_H264, VIDEO_FORMAT_H265},
};
use rubylight_wire::{
    crypto,
    rtsp::{Request, response},
};
use std::fmt::Write;

const KEY: [u8; 16] = [7; 16];
const SUNSHINE: &str = "a=x-ss-general.featureFlags:3\r\na=x-ss-general.encryptionSupported:7\r\na=x-ss-general.encryptionRequested:1\r\nsprop-parameter-sets=AAAAAU\r\na=fmtp:97 surround-params=21101\r\n";
const OLDER: &str = "a=x-rl-control:0x5530,0x5536\r\na=x-nv-video[0].refPicInvalidation:1\r\nm=audio 48002 RTP/AVP 96\r\na=rtpmap:96 opus/48000/1\r\n";

fn reply(req: &Request, older: bool) -> Vec<u8> {
    let mut headers = Vec::new();
    let mut body = String::new();
    match req.method.as_str() {
        "DESCRIBE" => {
            body = SUNSHINE.into();
            if older {
                body = body
                    .replace("Supported:7", "Supported:15")
                    .replace("Requested:1", "Requested:9")
                    + OLDER;
            }
            headers.push(("Content-Type", "application/sdp".into()));
        }
        "SETUP" => {
            let port = match req.target.as_str() {
                "streamid=audio/0/0" => 48000,
                "streamid=video/0/0" => 47998,
                "streamid=control/13/0" => 47999,
                "streamid=mic/0/0" if older => 48002,
                other => panic!("unexpected SETUP {other}"),
            };
            headers.push(("Session", "DEADBEEFCAFE;timeout = 90".into()));
            headers.push(("Transport", format!("server_port={port}")));
            headers.push(if port == 47999 {
                ("X-SS-Connect-Data", "305419896".into())
            } else {
                ("X-SS-Ping-Payload", "0123456789abcdef".into())
            });
        }
        "OPTIONS" | "PLAY" | "ANNOUNCE" => {}
        method => panic!("unexpected {method}"),
    }
    response(req.cseq, 200, "OK", &headers, body.as_bytes())
}

fn iv(seq: u32, origin: u8) -> [u8; 12] {
    let mut iv = [0; 12];
    iv[..4].copy_from_slice(&seq.to_le_bytes());
    iv[10..].copy_from_slice(&[origin, b'R']);
    iv
}

#[test]
fn gamestream_rtsp_profiles() {
    for (profile, older) in [("sunshine", false), ("older", true)] {
        let scheme = if older { "rtspenc" } else { "rtsp" };
        let mut client = Handshake::new(HandshakeParams {
            address: "127.0.0.1".parse().unwrap(),
            app_version: "7.1.431.-1".into(),
            server_codec_mode_support: SCM_H264 | SCM_HEVC,
            rtsp_session_url: Some(format!("{scheme}://127.0.0.1:48010")),
            config: StreamConfig {
                width: 1920,
                height: 1080,
                fps: 60,
                client_refresh_rate_x100: 5994,
                supported_video_formats: VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265,
                microphone: true,
                remote_input_aes_key: KEY,
                encryption_flags: ENCFLG_ALL,
                prefer_chacha20: Some(true),
                fec_gf16: true,
                ..Default::default()
            },
        })
        .unwrap();
        let mut trace = String::new();
        let mut seq = 0_u32;
        while let Some(wire) = client.next_request().unwrap() {
            seq += 1;
            let plain = if older {
                assert_eq!(
                    &wire[..4],
                    &((wire.len() - 24) as u32 | 0x80000000).to_be_bytes()
                );
                assert_eq!(&wire[4..8], &seq.to_be_bytes());
                writeln!(trace, "encrypted {seq}").unwrap();
                crypto::gcm_open(&KEY, &iv(seq, b'C'), &wire[8..24], &wire[24..]).unwrap()
            } else {
                wire
            };
            let req = Request::parse(&plain).unwrap();
            let text = String::from_utf8(plain).unwrap();
            writeln!(trace, "{}", text.replace('\\', "\\\\").replace('\r', "\\r")).unwrap();
            let reply = reply(&req, older);
            let wire = if older {
                let (tag, data) = crypto::gcm_seal(&KEY, &iv(seq, b'H'), &reply).unwrap();
                let mut wire = ((data.len() as u32) | 0x80000000).to_be_bytes().to_vec();
                wire.extend_from_slice(&seq.to_be_bytes());
                wire.extend_from_slice(&tag);
                wire.extend(data);
                wire
            } else {
                reply
            };
            client.handle_response(&wire).unwrap();
        }
        let out = client.finish().unwrap();
        let microphone = match out.microphone {
            MicrophoneState::Off => "off",
            MicrophoneState::On => "on",
            MicrophoneState::Unavailable => "unavailable",
            MicrophoneState::NotOffered => "not offered",
        };
        writeln!(
            trace,
            "session {} video {} audio {} control {} mic {} {microphone}",
            out.session_id, out.video_port, out.audio_port, out.control_port, out.mic_port
        )
        .unwrap();
        writeln!(
            trace,
            "codec {} encryption {} cipher {} gf16 {}",
            out.negotiated_video_format, out.encryption_enabled, out.cipher_choice, out.fec_gf16
        )
        .unwrap();
        writeln!(trace, "control messages {:x?}", out.host_control_messages).unwrap();
        writeln!(
            trace,
            "connect {} audio ping {:?} video ping {:?}",
            out.control_connect_data, out.audio_ping_payload, out.video_ping_payload
        )
        .unwrap();
        writeln!(
            trace,
            "packet {} audio ms {} capture timing {}",
            out.config.packet_size, out.audio_packet_duration_ms, out.capture_timing
        )
        .unwrap();
        check(&format!("rtsp/{profile}"), &trace);
    }
}
