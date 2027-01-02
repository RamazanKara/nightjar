//! Internal to the sibling Nightjar crates.
//! First-packet peer settling for media UDP sockets: sockets start bound but unconnected so the
//! first valid packet from the host settles the connected peer without timers or a second port.

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

use crate::control::driver::ControlHandle;
use crate::session::net::{BatchReceiver, NextSocket};
use crate::session::ping::PingHandle;

/// Maximum rejected datagrams consumed in one turn so a flood from a stranger cannot hold up
/// shutdown, roaming socket handoffs, or startup timeouts.
pub const MAX_REJECTS_PER_TURN: usize = 64;

/// Result of one peer-settling step on an unconnected media socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettleOutcome {
    /// The socket is connected to its peer and the datagram that settled it remains queued for
    /// the normal batch receive path.
    Settled,
    /// Timed out, stopped, a roam replacement is pending, or the turn hit the reject budget.
    Wait,
}

/// Decision for a peeked datagram on an unconnected media socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceVerdict {
    /// Datagram arrived from the target host address and port.
    AcceptOriginal,
    /// Datagram arrived from another address of this host and proved to belong to this stream.
    AcceptAlternate,
    /// Datagram came from an unexpected port or an unauthenticated alternate address.
    Reject,
}

/// Admits the target host directly, or another address on the same port only when the datagram
/// passed cryptographic AEAD verification (`authenticated`) or another AEAD channel of this
/// session already proved that exact host IP.
pub fn admit_source(
    target: SocketAddr,
    from: SocketAddr,
    authenticated: bool,
    control: &ControlHandle,
) -> SourceVerdict {
    if from.port() != target.port() {
        return SourceVerdict::Reject;
    }
    let from_ip = from.ip().to_canonical();
    if from_ip == target.ip().to_canonical() {
        return SourceVerdict::AcceptOriginal;
    }
    if authenticated {
        control.note_authenticated_host_ip(from_ip);
        return SourceVerdict::AcceptAlternate;
    }
    if control
        .authenticated_host_ip()
        .is_some_and(|ip| ip.to_canonical() == from_ip)
    {
        return SourceVerdict::AcceptAlternate;
    }
    SourceVerdict::Reject
}

/// Settles an unconnected media socket onto its host peer by peeking incoming datagrams without
/// consuming an accepted packet, so the normal [`BatchReceiver`] path reads it (including any
/// coalesced URO/GRO burst).
#[allow(clippy::too_many_arguments)]
pub fn settle_peer(
    what: &str,
    socket: &UdpSocket,
    next_socket: &NextSocket,
    batch: &mut BatchReceiver,
    target: SocketAddr,
    control: &ControlHandle,
    ping: Option<&PingHandle>,
    timeout: Duration,
    rejected: &mut u64,
    authenticate: impl Fn(&[u8]) -> bool,
    log: impl Fn(&str),
) -> io::Result<SettleOutcome> {
    if socket.peer_addr().is_ok() {
        return Ok(SettleOutcome::Settled);
    }
    let mut discarded = 0usize;
    loop {
        if next_socket.is_pending() {
            return Ok(SettleOutcome::Wait);
        }
        let Some((datagram, from)) = batch.peek_from(socket)? else {
            if discarded > 0 || timeout.is_zero() {
                return Ok(SettleOutcome::Wait);
            }
            if !next_socket.wait_readable(socket, timeout)? {
                return Ok(SettleOutcome::Wait);
            }
            continue;
        };
        let same_port = from.port() == target.port();
        let from_ip = from.ip().to_canonical();
        let needs_auth = same_port
            && from_ip != target.ip().to_canonical()
            && !control
                .authenticated_host_ip()
                .is_some_and(|ip| ip.to_canonical() == from_ip);
        let authenticated = needs_auth && authenticate(datagram);
        match admit_source(target, from, authenticated, control) {
            SourceVerdict::AcceptOriginal => {
                socket.connect(from)?;
                if let Some(ping) = ping
                    && let Ok(clone) = socket.try_clone()
                {
                    ping.settled(clone, from);
                }
                return Ok(SettleOutcome::Settled);
            }
            SourceVerdict::AcceptAlternate => {
                socket.connect(from)?;
                if let Some(ping) = ping
                    && let Ok(clone) = socket.try_clone()
                {
                    ping.settled(clone, from);
                }
                if *rejected > 0 {
                    log(&format!(
                        "{what} arrived from another address of this host ({from}, authenticated); connected socket to it (rejected {} unauthenticated datagrams)",
                        *rejected
                    ));
                } else {
                    log(&format!(
                        "{what} arrived from another address of this host ({from}, authenticated); connected socket to it"
                    ));
                }
                return Ok(SettleOutcome::Settled);
            }
            SourceVerdict::Reject => {
                batch.discard_one(socket);
                *rejected += 1;
                discarded += 1;
                if discarded >= MAX_REJECTS_PER_TURN {
                    return Ok(SettleOutcome::Wait);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioConfig, AudioReceiver};
    use crate::control::driver::test_handle;
    use crate::session::audio_recv;
    use crate::session::net::NextSocket;
    use crate::session::parts::Parts;
    use crate::session::ping::Pinger;
    use crate::session::video_recv::{VideoShared, VideoStart, VideoStream};
    use crate::session::{
        AudioRenderer, AudioSetup, DecodeStatus, Listener, VideoDecoder, VideoSetup,
    };
    use crate::video::{Frame, VIDEO_FORMAT_MASK_H264, VideoReceiver};
    use aes_gcm::aead::generic_array::GenericArray;
    use aes_gcm::aead::{AeadInPlace, KeyInit};
    use rubylight_wire::aead_media::{AudioAeadSealer, MediaSuite};
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Instant;

    struct LogListener(Mutex<Vec<String>>);

    impl LogListener {
        fn new() -> Arc<Self> {
            Arc::new(Self(Mutex::new(Vec::new())))
        }

        fn logs(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    impl Listener for LogListener {
        fn log(&self, message: &str) {
            self.0.lock().unwrap().push(message.to_owned());
        }

        fn warn(&self, message: &str) {
            self.0.lock().unwrap().push(format!("WARN: {message}"));
        }
    }

    struct CaptureDecoder(mpsc::Sender<u32>);

    impl VideoDecoder for CaptureDecoder {
        fn setup(&mut self, _setup: &VideoSetup) -> Result<(), i32> {
            Ok(())
        }
        fn start(&mut self) {}
        fn submit(&mut self, frame: &Frame) -> DecodeStatus {
            let _ = self.0.send(frame.number);
            DecodeStatus::Ok
        }
        fn stop(&mut self) {}
        fn cleanup(&mut self) {}
    }

    struct CaptureAudio(mpsc::Sender<Vec<u8>>);

    impl AudioRenderer for CaptureAudio {
        fn init(&mut self, _setup: &AudioSetup) -> Result<(), i32> {
            Ok(())
        }
        fn start(&mut self) {}
        fn play(&mut self, data: Option<&[u8]>) {
            if let Some(bytes) = data {
                let _ = self.0.send(bytes.to_vec());
            }
        }
        fn stop(&mut self) {}
        fn cleanup(&mut self) {}
    }

    fn encrypt_video_packets(key: &[u8; 16], packets: Vec<Vec<u8>>, frame: u32) -> Vec<Vec<u8>> {
        let cipher = aes_gcm::Aes128Gcm::new(GenericArray::from_slice(key));
        packets
            .into_iter()
            .enumerate()
            .map(|(n, mut rtp)| {
                let mut iv = [0u8; 12];
                iv[0..4].copy_from_slice(&frame.to_le_bytes());
                iv[4..12].copy_from_slice(&(n as u64).to_le_bytes());
                let tag = cipher
                    .encrypt_in_place_detached(GenericArray::from_slice(&iv), &[], &mut rtp)
                    .unwrap();
                let mut out = Vec::with_capacity(32 + rtp.len());
                out.extend_from_slice(&iv);
                out.extend_from_slice(&frame.to_le_bytes());
                out.extend_from_slice(tag.as_slice());
                out.extend_from_slice(&rtp);
                out
            })
            .collect()
    }

    /// Two distinct IPv4 addresses reachable from `127.0.0.1` on this machine, so the host
    /// can receive pings on address A and reply from address B on the same port.
    fn two_local_ipv4s() -> Option<(Ipv4Addr, Ipv4Addr)> {
        let first = Ipv4Addr::LOCALHOST;
        if UdpSocket::bind((Ipv4Addr::new(127, 0, 0, 2), 0)).is_ok() {
            return Some((first, Ipv4Addr::new(127, 0, 0, 2)));
        }
        let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect("192.0.2.1:80").ok()?;
        if let IpAddr::V4(second) = socket.local_addr().ok()?.ip()
            && second != first
            && !second.is_unspecified()
            && UdpSocket::bind((second, 0)).is_ok()
        {
            return Some((first, second));
        }
        None
    }

    #[test]
    fn admit_source_rejects_unauthenticated_and_wrong_port_and_accepts_authenticated_host() {
        let control = test_handle("127.0.0.1:0").unwrap();
        let target: SocketAddr = "192.0.2.10:47998".parse().unwrap();
        let other_ip_same_port: SocketAddr = "192.0.2.20:47998".parse().unwrap();
        let third_ip_same_port: SocketAddr = "192.0.2.30:47998".parse().unwrap();
        let wrong_port: SocketAddr = "192.0.2.20:47999".parse().unwrap();

        assert_eq!(
            admit_source(target, wrong_port, true, &control),
            SourceVerdict::Reject
        );
        assert_eq!(
            admit_source(target, other_ip_same_port, false, &control),
            SourceVerdict::Reject
        );
        assert_eq!(
            admit_source(target, target, false, &control),
            SourceVerdict::AcceptOriginal
        );
        assert_eq!(
            admit_source(target, other_ip_same_port, true, &control),
            SourceVerdict::AcceptAlternate
        );
        assert_eq!(
            control.authenticated_host_ip(),
            Some(other_ip_same_port.ip())
        );
        assert_eq!(
            admit_source(target, other_ip_same_port, false, &control),
            SourceVerdict::AcceptAlternate
        );
        assert_eq!(
            admit_source(target, third_ip_same_port, false, &control),
            SourceVerdict::Reject
        );
    }

    #[test]
    fn video_settles_on_authenticated_second_host_address_and_rejects_wrong_key() {
        let Some((host_a, host_b)) = two_local_ipv4s() else {
            return;
        };
        let host_rx = UdpSocket::bind((host_a, 0)).unwrap();
        let video_port = host_rx.local_addr().unwrap().port();
        let Ok(host_tx_b) = UdpSocket::bind((host_b, video_port)) else {
            return;
        };
        host_rx
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();

        let key = [0x42u8; 16];
        let wrong_key = [0x99u8; 16];
        let target = SocketAddr::new(host_a.into(), video_port);
        // Unconnected wildcard client socket, as start.rs now opens.
        let client_sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let client_port = client_sock.local_addr().unwrap().port();

        let listener = LogListener::new();
        let parts = Parts::new(listener.clone(), false, false);
        let control = test_handle("127.0.0.1:0").unwrap();
        let mut cfg = crate::video::tests::config(VIDEO_FORMAT_MASK_H264);
        cfg.encryption_key = Some(key);
        let video_shared = Arc::new(VideoShared::new(VideoReceiver::new(cfg)));
        let (frame_tx, frame_rx) = mpsc::channel();
        let start = VideoStart {
            socket: client_sock,
            target,
            ping_payload: Some(*b"0123456789abcdef"),
            direct_submit: false,
            receive_coalescing: true,
            next_socket: parts.video_next_socket.clone(),
            fps: 60,
            idr_request_interval: Duration::from_millis(500),
            uplink_keepawake: None,
            first_video_wait: Duration::from_secs(5),
        };
        let (mut video, pending) =
            VideoStream::listen(start, video_shared.clone(), parts.shared.clone(), control)
                .unwrap();
        video
            .attach(pending, Box::new(CaptureDecoder(frame_tx)))
            .unwrap();

        let mut buf = [0u8; 64];
        let (_, peer) = host_rx.recv_from(&mut buf).unwrap();
        assert_eq!(peer.port(), client_port, "must stay on the first ping port");
        let reply_ip = if host_b.is_loopback() {
            peer.ip()
        } else {
            IpAddr::V4(host_b)
        };
        let reply_to = SocketAddr::new(reply_ip, peer.port());

        // Wrong-key, keep-awake, and garbage packets from host_b are dropped without settling.
        let mut host = crate::video::tests::Host::new();
        let idr = crate::video::tests::h264_idr();
        for pkt in encrypt_video_packets(&wrong_key, host.frame(&idr, 2), 1) {
            host_tx_b.send_to(&pkt, reply_to).unwrap();
        }
        host_tx_b
            .send_to(&rubylight_protocol::wifi_keepawake::DATAGRAM, reply_to)
            .unwrap();
        host_tx_b
            .send_to(b"not-a-valid-video-packet", reply_to)
            .unwrap();
        assert!(
            frame_rx.recv_timeout(Duration::from_millis(120)).is_err(),
            "wrong-key or keep-awake packets must not settle or decode"
        );
        assert_eq!(video_shared.stats().decrypt_failures, 0);

        // Authentic multi-packet IDR frame from host_b settles immediately on packet 0 (without
        // losing packet 0, even if coalesced) and decodes the full frame.
        for pkt in encrypt_video_packets(&key, host.frame(&idr, 2), 2) {
            host_tx_b.send_to(&pkt, reply_to).unwrap();
        }
        let decoded = frame_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("authenticated video from host's second address must settle and decode");
        assert_eq!(decoded, 2);

        // Pings continue after connect on the same socket.
        host_tx_b
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let (n, from) = host_tx_b.recv_from(&mut buf).unwrap();
        assert_eq!(from.port(), client_port);
        assert!(n >= 16);

        drop(video);
        let logs = listener.logs();
        assert!(
            logs.iter()
                .any(|l| l.contains("Video arrived from another address of this host")),
            "expected authenticated settle log, got {logs:?}"
        );
    }

    #[test]
    fn audio_settles_on_authenticated_second_host_address_and_rejects_wrong_key() {
        let Some((host_a, host_b)) = two_local_ipv4s() else {
            return;
        };
        let host_rx = UdpSocket::bind((host_a, 0)).unwrap();
        let audio_port = host_rx.local_addr().unwrap().port();
        let Ok(host_tx_b) = UdpSocket::bind((host_b, audio_port)) else {
            return;
        };
        host_rx
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();

        let key = [0x55u8; 16];
        let wrong_key = [0xAAu8; 16];
        let key_id = 7u32;
        let target = SocketAddr::new(host_a.into(), audio_port);
        let client_sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let pinger = Pinger::start(
            "TestAudioPing",
            &client_sock,
            target,
            Some(*b"fedcba9876543210"),
        )
        .unwrap();

        let listener = LogListener::new();
        let parts = Parts::new(listener.clone(), false, false);
        let control = test_handle("127.0.0.1:0").unwrap();
        let mut receiver = AudioReceiver::new(AudioConfig {
            packet_duration_ms: 5,
            encryption: None,
        });
        receiver.enable_aead(MediaSuite::Aes128Gcm, key, key_id);
        let (audio_tx, audio_rx) = mpsc::channel();
        let next_socket = Arc::new(NextSocket::default());
        let audio = audio_recv::start_with_peer(
            &client_sock,
            next_socket,
            receiver,
            Box::new(CaptureAudio(audio_tx)),
            true,
            parts.audio_shared.clone(),
            parts.shared.clone(),
            Some((target, control, Some(pinger.handle()))),
        )
        .unwrap();

        let mut buf = [0u8; 64];
        let (_, peer) = host_rx.recv_from(&mut buf).unwrap();
        let reply_ip = if host_b.is_loopback() {
            peer.ip()
        } else {
            IpAddr::V4(host_b)
        };
        let reply_to = SocketAddr::new(reply_ip, peer.port());

        let mut bad_sealer = AudioAeadSealer::new(MediaSuite::Aes128Gcm, &wrong_key, key_id);
        let mut wire = Vec::new();
        bad_sealer
            .seal_rtp(97, 0, &[1, 2, 3, 4], &mut wire)
            .unwrap();
        host_tx_b.send_to(&wire, reply_to).unwrap();
        assert!(audio_rx.recv_timeout(Duration::from_millis(120)).is_err());

        let mut sealer = AudioAeadSealer::new(MediaSuite::Aes128Gcm, &key, key_id);
        for i in 0u32..110 {
            sealer
                .seal_rtp(97, i * 240, &[0x7Eu8; 16], &mut wire)
                .unwrap();
            host_tx_b.send_to(&wire, reply_to).unwrap();
        }
        let played = audio_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("authenticated audio from host's second address must settle");
        assert_eq!(played, vec![0x7Eu8; 16]);

        // Pings continue onto the settled alternate address on macOS, Linux, and Windows.
        host_tx_b
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let (n, from) = host_tx_b.recv_from(&mut buf).unwrap();
        assert_eq!(from.port(), peer.port());
        assert!(n >= 16);

        drop(audio);
        drop(pinger);
        let logs = listener.logs();
        assert!(
            logs.iter()
                .any(|l| l.contains("Audio arrived from another address of this host")),
            "expected authenticated audio settle log, got {logs:?}"
        );
    }

    #[test]
    fn unencrypted_video_rejects_unverified_second_host_address() {
        let Some((host_a, host_b)) = two_local_ipv4s() else {
            return;
        };
        let host_rx = UdpSocket::bind((host_a, 0)).unwrap();
        let video_port = host_rx.local_addr().unwrap().port();
        let Ok(host_tx_b) = UdpSocket::bind((host_b, video_port)) else {
            return;
        };
        host_rx
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let target = SocketAddr::new(host_a.into(), video_port);

        let client_sock = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        let listener = LogListener::new();
        let parts = Parts::new(listener.clone(), false, false);
        let control = test_handle("127.0.0.1:0").unwrap();
        let cfg = crate::video::tests::config(VIDEO_FORMAT_MASK_H264);
        let video_shared = Arc::new(VideoShared::new(VideoReceiver::new(cfg)));
        let (frame_tx, frame_rx) = mpsc::channel();
        let start = VideoStart {
            socket: client_sock,
            target,
            ping_payload: Some(*b"0123456789abcdef"),
            direct_submit: false,
            receive_coalescing: false,
            next_socket: parts.video_next_socket.clone(),
            fps: 60,
            idr_request_interval: Duration::from_millis(500),
            uplink_keepawake: None,
            first_video_wait: Duration::from_secs(5),
        };
        let (mut video, pending) =
            VideoStream::listen(start, video_shared, parts.shared.clone(), control).unwrap();
        video
            .attach(pending, Box::new(CaptureDecoder(frame_tx)))
            .unwrap();

        let mut buf = [0u8; 64];
        let (_, peer) = host_rx.recv_from(&mut buf).unwrap();
        let reply_ip = if host_b.is_loopback() {
            peer.ip()
        } else {
            IpAddr::V4(host_b)
        };
        let reply_to = SocketAddr::new(reply_ip, peer.port());
        let mut host = crate::video::tests::Host::new();
        let idr = crate::video::tests::h264_idr();
        for pkt in host.frame(&idr, 2) {
            host_tx_b.send_to(&pkt, reply_to).unwrap();
        }
        assert!(
            frame_rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "unencrypted video from an unverified alternate IP must never be admitted"
        );
        drop(video);
    }

    #[test]
    fn slow_host_answering_only_first_ping_port_after_three_seconds_still_decodes() {
        let host_rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        host_rx
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let target = host_rx.local_addr().unwrap();
        let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let first_port = client_sock.local_addr().unwrap().port();

        let listener = LogListener::new();
        let parts = Parts::new(listener.clone(), false, false);
        let control = test_handle("127.0.0.1:0").unwrap();
        let key = [0x33u8; 16];
        let mut cfg = crate::video::tests::config(VIDEO_FORMAT_MASK_H264);
        cfg.encryption_key = Some(key);
        let video_shared = Arc::new(VideoShared::new(VideoReceiver::new(cfg)));
        let (frame_tx, frame_rx) = mpsc::channel();
        let start = VideoStart {
            socket: client_sock,
            target,
            ping_payload: Some(*b"0123456789abcdef"),
            direct_submit: false,
            receive_coalescing: true,
            next_socket: parts.video_next_socket.clone(),
            fps: 60,
            idr_request_interval: Duration::from_millis(500),
            uplink_keepawake: None,
            first_video_wait: Duration::from_secs(6),
        };
        let (mut video, pending) =
            VideoStream::listen(start, video_shared, parts.shared.clone(), control).unwrap();
        video
            .attach(pending, Box::new(CaptureDecoder(frame_tx)))
            .unwrap();

        // Capture ONLY the first ping's port (as Sunshine/Apollo/older hosts do) and wait > 3 s.
        let mut buf = [0u8; 64];
        let (_, learned_peer) = host_rx.recv_from(&mut buf).unwrap();
        assert_eq!(learned_peer.port(), first_port);
        std::thread::sleep(Duration::from_millis(3100));

        // Every ping during the slow start stayed on the same port; send the first IDR frame there.
        let mut host = crate::video::tests::Host::new();
        let idr = crate::video::tests::h264_idr();
        for pkt in encrypt_video_packets(&key, host.frame(&idr, 2), 1) {
            host_rx.send_to(&pkt, learned_peer).unwrap();
        }
        let decoded = frame_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("slow host answering only the first ping port must decode");
        assert_eq!(decoded, 1);
        drop(video);
    }

    #[test]
    fn coalesced_or_batched_first_burst_is_not_lost_when_settling_peer() {
        let host_rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        host_rx
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let target = host_rx.local_addr().unwrap();
        let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();

        let listener = LogListener::new();
        let parts = Parts::new(listener.clone(), false, false);
        let control = test_handle("127.0.0.1:0").unwrap();
        let key = [0x66u8; 16];
        let mut cfg = crate::video::tests::config(VIDEO_FORMAT_MASK_H264);
        cfg.encryption_key = Some(key);
        let video_shared = Arc::new(VideoShared::new(VideoReceiver::new(cfg)));
        let (frame_tx, frame_rx) = mpsc::channel();

        // Queue an entire multi-packet IDR burst on the unconnected socket BEFORE VideoRecv even
        // starts reading (on Windows URO / Linux GRO, back-to-back equal-sized UDP packets can
        // coalesce into one queued read). Packet 0 settles the peer via peek_from and MUST still
        // reach the decoder intact alongside packets 1..N.
        let client_addr = client_sock.local_addr().unwrap();
        let mut host = crate::video::tests::Host::new();
        let idr = crate::video::tests::h264_idr();
        let packets = encrypt_video_packets(&key, host.frame(&idr, 2), 1);
        assert!(packets.len() >= 3, "IDR fixture must span multiple packets");
        for pkt in &packets {
            host_rx.send_to(pkt, client_addr).unwrap();
        }

        let start = VideoStart {
            socket: client_sock,
            target,
            ping_payload: Some(*b"0123456789abcdef"),
            direct_submit: false,
            receive_coalescing: true,
            next_socket: parts.video_next_socket.clone(),
            fps: 60,
            idr_request_interval: Duration::from_millis(500),
            uplink_keepawake: None,
            first_video_wait: Duration::from_secs(5),
        };
        let (mut video, pending) =
            VideoStream::listen(start, video_shared, parts.shared.clone(), control).unwrap();
        video
            .attach(pending, Box::new(CaptureDecoder(frame_tx)))
            .unwrap();

        let decoded = frame_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the datagram that settled the peer must reach the decoder intact");
        assert_eq!(decoded, 1);
        drop(video);
    }

    #[test]
    fn stranger_flood_does_not_hold_up_stop_or_roaming() {
        let host_rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let target = host_rx.local_addr().unwrap();

        // Part 1: stop while still unsettled under a continuous stranger flood finishes promptly.
        {
            let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
            let client_addr = client_sock.local_addr().unwrap();
            let flood_stop = Arc::new(AtomicBool::new(false));
            let flood_flag = flood_stop.clone();
            let flooder = std::thread::spawn(move || {
                let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
                let junk = [0xEEu8; 64];
                while !flood_flag.load(Ordering::Relaxed) {
                    let _ = stranger.send_to(&junk, client_addr);
                }
            });
            let listener = LogListener::new();
            let parts = Parts::new(listener, false, false);
            let control = test_handle("127.0.0.1:0").unwrap();
            let mut cfg = crate::video::tests::config(VIDEO_FORMAT_MASK_H264);
            cfg.encryption_key = Some([0x77u8; 16]);
            let video_shared = Arc::new(VideoShared::new(VideoReceiver::new(cfg)));
            let (frame_tx, _frame_rx) = mpsc::channel();
            let start = VideoStart {
                socket: client_sock,
                target,
                ping_payload: Some(*b"0123456789abcdef"),
                direct_submit: false,
                receive_coalescing: false,
                next_socket: parts.video_next_socket.clone(),
                fps: 60,
                idr_request_interval: Duration::from_millis(500),
                uplink_keepawake: None,
                first_video_wait: Duration::from_secs(5),
            };
            let (mut video, pending) =
                VideoStream::listen(start, video_shared, parts.shared.clone(), control).unwrap();
            video
                .attach(pending, Box::new(CaptureDecoder(frame_tx)))
                .unwrap();
            std::thread::sleep(Duration::from_millis(50));
            let stop_started = Instant::now();
            video.stop_receiving();
            parts.video_next_socket.wake_for_stop();
            drop(video);
            let stop_elapsed = stop_started.elapsed();
            flood_stop.store(true, Ordering::Relaxed);
            let _ = flooder.join();
            assert!(
                stop_elapsed < Duration::from_secs(1),
                "stop took too long while unsettled under stranger flood: {stop_elapsed:?}"
            );
        }

        // Part 2: roaming while unsettled under a stranger flood adopts the roamed connected
        // socket, decodes on it, and stops promptly.
        let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        let client_addr = client_sock.local_addr().unwrap();

        let flood_stop = Arc::new(AtomicBool::new(false));
        let flood_flag = flood_stop.clone();
        let flooder = std::thread::spawn(move || {
            let stranger = UdpSocket::bind("127.0.0.1:0").unwrap();
            let junk = [0xEEu8; 64];
            while !flood_flag.load(Ordering::Relaxed) {
                let _ = stranger.send_to(&junk, client_addr);
            }
        });

        let listener = LogListener::new();
        let parts = Parts::new(listener.clone(), false, false);
        let control = test_handle("127.0.0.1:0").unwrap();
        let mut cfg = crate::video::tests::config(VIDEO_FORMAT_MASK_H264);
        cfg.encryption_key = Some([0x77u8; 16]);
        let video_shared = Arc::new(VideoShared::new(VideoReceiver::new(cfg)));
        let (frame_tx, frame_rx) = mpsc::channel();
        let start = VideoStart {
            socket: client_sock,
            target,
            ping_payload: Some(*b"0123456789abcdef"),
            direct_submit: false,
            receive_coalescing: false,
            next_socket: parts.video_next_socket.clone(),
            fps: 60,
            idr_request_interval: Duration::from_millis(500),
            uplink_keepawake: None,
            first_video_wait: Duration::from_secs(5),
        };
        let (mut video, pending) =
            VideoStream::listen(start, video_shared, parts.shared.clone(), control).unwrap();
        video
            .attach(pending, Box::new(CaptureDecoder(frame_tx)))
            .unwrap();

        // Give the stranger flood a moment to hammer the socket, then trigger a roam handoff.
        std::thread::sleep(Duration::from_millis(60));
        let roamed_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        roamed_sock.connect(target).unwrap();
        roamed_sock.set_nonblocking(true).unwrap();
        let roamed_addr = roamed_sock.local_addr().unwrap();
        parts.video_next_socket.set(roamed_sock);

        // Once the roam's connected socket is adopted, a real frame on the roamed port decodes
        // promptly despite the flood still hitting the old port.
        std::thread::sleep(Duration::from_millis(40));
        let mut host = crate::video::tests::Host::new();
        let idr = crate::video::tests::h264_idr();
        for pkt in encrypt_video_packets(&[0x77u8; 16], host.frame(&idr, 2), 1) {
            host_rx.send_to(&pkt, roamed_addr).unwrap();
        }
        let decoded = frame_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("roam handoff must not be starved by a stranger flood");
        assert_eq!(decoded, 1);

        let stop_started = Instant::now();
        video.stop_receiving();
        parts.video_next_socket.wake_for_stop();
        drop(video);
        let stop_elapsed = stop_started.elapsed();
        flood_stop.store(true, Ordering::Relaxed);
        let _ = flooder.join();
        assert!(
            stop_elapsed < Duration::from_secs(1),
            "stop took too long after roam under stranger flood: {stop_elapsed:?}"
        );
    }

    #[test]
    #[ignore = "TTFP comparison microbenchmark (20 starts each, run explicitly with --nocapture)"]
    fn bench_ttfp_connected_vs_first_packet_settle() {
        let key = [0x24u8; 16];
        let idr = crate::video::tests::h264_idr();
        let measure = |pre_connect: bool| -> Vec<u128> {
            let mut samples = Vec::with_capacity(20);
            for _ in 0..20 {
                let host_rx = UdpSocket::bind("127.0.0.1:0").unwrap();
                host_rx
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let target = host_rx.local_addr().unwrap();
                let client_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
                if pre_connect {
                    client_sock.connect(target).unwrap();
                }
                let listener = LogListener::new();
                let parts = Parts::new(listener, false, false);
                let control = test_handle("127.0.0.1:0").unwrap();
                let mut cfg = crate::video::tests::config(VIDEO_FORMAT_MASK_H264);
                cfg.encryption_key = Some(key);
                let video_shared = Arc::new(VideoShared::new(VideoReceiver::new(cfg)));
                let (frame_tx, frame_rx) = mpsc::channel();
                let started = Instant::now();
                let start = VideoStart {
                    socket: client_sock,
                    target,
                    ping_payload: Some(*b"0123456789abcdef"),
                    direct_submit: false,
                    receive_coalescing: true,
                    next_socket: parts.video_next_socket.clone(),
                    fps: 60,
                    idr_request_interval: Duration::from_millis(500),
                    uplink_keepawake: None,
                    first_video_wait: Duration::from_secs(5),
                };
                let (mut video, pending) =
                    VideoStream::listen(start, video_shared, parts.shared.clone(), control)
                        .unwrap();
                video
                    .attach(pending, Box::new(CaptureDecoder(frame_tx)))
                    .unwrap();
                let mut buf = [0u8; 64];
                let (_, peer) = host_rx.recv_from(&mut buf).unwrap();
                let mut host = crate::video::tests::Host::new();
                for pkt in encrypt_video_packets(&key, host.frame(&idr, 2), 1) {
                    host_rx.send_to(&pkt, peer).unwrap();
                }
                let decoded = frame_rx.recv_timeout(Duration::from_secs(2)).unwrap();
                assert_eq!(decoded, 1);
                samples.push(started.elapsed().as_micros());
                video.stop_receiving();
                parts.video_next_socket.wake_for_stop();
                drop(video);
            }
            samples.sort_unstable();
            samples
        };
        let connected = measure(true);
        let settled = measure(false);
        let median = |s: &[u128]| (s[s.len() / 2 - 1] + s[s.len() / 2]) / 2;
        println!(
            "TTFP_BENCH pre_connect_median_us={} settle_median_us={} pre_connect_p90_us={} settle_p90_us={}",
            median(&connected),
            median(&settled),
            connected[17],
            settled[17],
        );
    }
}
