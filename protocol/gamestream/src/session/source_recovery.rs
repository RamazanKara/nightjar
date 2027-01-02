//! Internal to the sibling Nightjar crates.
//! Authenticated media source recovery when no video or audio datagrams arrive for
//! [`SILENT_MEDIA_RECOVERY_AFTER`] while the control stream is alive (e.g. a multi-homed host
//! replying from another of its local addresses, which a connected client UDP socket drops).

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

use crate::control::driver::ControlHandle;
use crate::priority::Qos;
use crate::session::net;
use crate::session::ping::PingHandle;
use crate::stream_settings::StreamLocation;

/// Wait this long without any media datagram while control is alive before opening a fresh
/// unconnected socket, re-pinging the host, and admitting authenticated packets from another
/// address of the same host.
pub const SILENT_MEDIA_RECOVERY_AFTER: Duration = Duration::from_secs(2);

/// Maximum rejected datagrams drained in one probe turn so a flood of unauthenticated traffic
/// cannot starve shutdown, roaming socket handoffs, or startup timeouts.
pub const MAX_PROBE_REJECTS_PER_TURN: usize = 64;

/// Parameters needed by a media receive thread to recover from silent connected-socket drops.
#[derive(Clone)]
pub struct MediaSourceRecovery {
    pub target: SocketAddr,
    pub local: SocketAddr,
    pub buffer: usize,
    pub qos: Qos,
    pub location: StreamLocation,
    pub network_priority: bool,
    pub control: ControlHandle,
    pub ping: Option<PingHandle>,
    pub after: Duration,
}

impl MediaSourceRecovery {
    /// Opens a fresh unconnected UDP socket on the same local address and tells the pinger to
    /// re-ping the original host target from the new port immediately.
    pub fn open_probe_socket(&self, warn: impl Fn(&str)) -> io::Result<UdpSocket> {
        let local = net::with_port(self.local, 0);
        let socket = net::bind_udp(
            local,
            self.buffer,
            self.qos,
            self.location,
            self.network_priority,
            warn,
        )?;
        socket.set_nonblocking(true)?;
        if let Some(ping) = &self.ping {
            ping.rebind(socket.try_clone()?, false);
        }
        Ok(socket)
    }

    /// Locks the recovered socket onto `peer` so subsequent reads use kernel source filtering
    /// and batched receive paths, and updates the pinger to use connected sends.
    pub fn lock_peer(&self, socket: &UdpSocket, peer: SocketAddr) -> io::Result<()> {
        socket.connect(peer)?;
        if let Some(ping) = &self.ping {
            ping.rebind(socket.try_clone()?, false);
        }
        Ok(())
    }
}

/// Decision for a datagram received on the unconnected recovery socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceVerdict {
    /// Datagram arrived from the original host address and port.
    AcceptOriginal,
    /// Datagram arrived from another address of this host and proved to belong to this stream.
    AcceptAlternate,
    /// Datagram came from an unexpected port or an unauthenticated alternate address.
    Reject,
}

/// Decides whether a datagram from `from` may be admitted while recovering a silent media
/// socket. Never admits an alternate IP unless the datagram itself passed cryptographic AEAD
/// verification (`authenticated`) or another AEAD channel of this session already proved that
/// exact host IP.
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
    use crate::video::{Frame, VIDEO_FORMAT_MASK_H264, VideoConfig, VideoReceiver};
    use aes_gcm::aead::generic_array::GenericArray;
    use aes_gcm::aead::{AeadInPlace, KeyInit};
    use rubylight_wire::aead_media::{AudioAeadSealer, MediaSuite};
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::{Arc, Mutex, mpsc};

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
        // Linux routes the whole 127.0.0.0/8 prefix locally.
        if UdpSocket::bind((Ipv4Addr::new(127, 0, 0, 2), 0)).is_ok() {
            return Some((first, Ipv4Addr::new(127, 0, 0, 2)));
        }
        // On macOS/Windows, pair loopback with any non-loopback IPv4 interface address.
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
        // Authenticated datagram from another IP of the host is admitted and recorded.
        assert_eq!(
            admit_source(target, other_ip_same_port, true, &control),
            SourceVerdict::AcceptAlternate
        );
        assert_eq!(
            control.authenticated_host_ip(),
            Some(other_ip_same_port.ip())
        );
        // Sibling stream may now trust that authenticated host IP, never a third IP.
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
    fn silent_video_recovers_from_authenticated_second_host_address_and_rejects_forgeries() {
        let Some((host_a, host_b)) = two_local_ipv4s() else {
            return;
        };
        let host_rx = UdpSocket::bind((host_a, 0)).unwrap();
        let video_port = host_rx.local_addr().unwrap().port();
        // Bind second host IP on the exact same UDP port (simulating wildcard egress from IP B).
        let Ok(host_tx_b) = UdpSocket::bind((host_b, video_port)) else {
            return;
        };
        host_rx
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();

        let key = [0x42u8; 16];
        let wrong_key = [0x99u8; 16];
        let target = SocketAddr::new(host_a.into(), video_port);
        let client_sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        client_sock.connect(target).unwrap();

        let listener = LogListener::new();
        let parts = Parts::new(listener.clone(), false, false);
        let control = test_handle("127.0.0.1:0").unwrap();
        let mut cfg = crate::video::tests::config(VIDEO_FORMAT_MASK_H264);
        cfg.encryption_key = Some(key);
        let receiver = VideoReceiver::new(cfg);
        let video_shared = Arc::new(VideoShared::new(receiver));
        let (frame_tx, frame_rx) = mpsc::channel();
        let recovery = MediaSourceRecovery {
            target,
            local: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0),
            buffer: 0,
            qos: Qos::Video,
            location: StreamLocation::Local,
            network_priority: false,
            control: control.clone(),
            ping: None,
            after: Duration::from_millis(250),
        };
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
            recovery: Some(recovery),
        };
        let (mut video, pending) =
            VideoStream::listen(start, video_shared.clone(), parts.shared.clone(), control)
                .unwrap();
        video
            .attach(pending, Box::new(CaptureDecoder(frame_tx)))
            .unwrap();

        // Wait for the initial ping on the connected socket and send valid video from host_b:
        // the connected socket MUST drop it while bound to host_a.
        let mut buf = [0u8; 64];
        let (_, first_client) = host_rx.recv_from(&mut buf).unwrap();
        let mut host = crate::video::tests::Host::new();
        let idr = crate::video::tests::h264_idr();
        for pkt in encrypt_video_packets(&key, host.frame(&idr, 2), 1) {
            host_tx_b.send_to(&pkt, first_client).unwrap();
        }
        assert!(
            frame_rx.recv_timeout(Duration::from_millis(120)).is_err(),
            "connected socket must drop datagrams from host's second address before recovery"
        );

        // Wait for recovery to open a fresh socket and re-ping from a new client port.
        let recovery_client = loop {
            let (_, peer) = host_rx.recv_from(&mut buf).unwrap();
            if peer != first_client {
                break peer;
            }
        };

        // Send forged / wrong-key / keep-awake datagrams from host_b: all MUST be rejected.
        for pkt in encrypt_video_packets(&wrong_key, host.frame(&idr, 2), 2) {
            host_tx_b.send_to(&pkt, recovery_client).unwrap();
        }
        host_tx_b
            .send_to(
                &rubylight_protocol::wifi_keepawake::DATAGRAM,
                recovery_client,
            )
            .unwrap();
        host_tx_b
            .send_to(b"not-a-valid-video-packet", recovery_client)
            .unwrap();
        assert!(
            frame_rx.recv_timeout(Duration::from_millis(120)).is_err(),
            "forged or keep-awake datagrams must never be accepted or lock the socket"
        );
        assert_eq!(video_shared.stats().decrypt_failures, 0);

        // Now send an authentic multi-packet AEAD-encrypted IDR frame from host_b: packet 0
        // authenticates and locks the socket onto host_b, and the remaining packets arrive
        // through the normal connected BatchReceiver path to decode frame 3.
        for pkt in encrypt_video_packets(&key, host.frame(&idr, 2), 3) {
            host_tx_b.send_to(&pkt, recovery_client).unwrap();
        }
        let decoded = frame_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("authenticated video from host's second address must recover the stream");
        assert_eq!(decoded, 3);

        drop(video);
        let logs = listener.logs();
        assert!(
            logs.iter()
                .any(|l| l.contains("No video datagrams") && l.contains("re-pinging")),
            "expected recovery start log, got {logs:?}"
        );
        assert!(
            logs.iter()
                .any(|l| l.contains("Video arrived from another address of this host")),
            "expected authenticated recovery log, got {logs:?}"
        );
    }

    #[test]
    fn silent_audio_recovers_from_authenticated_second_host_address_and_rejects_forgeries() {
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
        let client_sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        client_sock.connect(target).unwrap();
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
        let recovery = MediaSourceRecovery {
            target,
            local: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0),
            buffer: 0,
            qos: Qos::Audio,
            location: StreamLocation::Local,
            network_priority: false,
            control,
            ping: Some(pinger.handle()),
            after: Duration::from_millis(250),
        };
        let audio = audio_recv::start_with_recovery(
            &client_sock,
            next_socket,
            receiver,
            Box::new(CaptureAudio(audio_tx)),
            true,
            parts.audio_shared.clone(),
            parts.shared.clone(),
            Some(recovery),
        )
        .unwrap();

        let mut buf = [0u8; 64];
        let (_, first_client) = host_rx.recv_from(&mut buf).unwrap();
        let recovery_client = loop {
            let (_, peer) = host_rx.recv_from(&mut buf).unwrap();
            if peer != first_client {
                break peer;
            }
        };

        // Forged AEAD packet from host_b must be rejected.
        let mut bad_sealer = AudioAeadSealer::new(MediaSuite::Aes128Gcm, &wrong_key, key_id);
        let mut wire = Vec::new();
        bad_sealer
            .seal_rtp(97, 0, &[1, 2, 3, 4], &mut wire)
            .unwrap();
        host_tx_b.send_to(&wire, recovery_client).unwrap();
        assert!(audio_rx.recv_timeout(Duration::from_millis(120)).is_err());

        // Authentic AEAD audio packets from host_b (enough to pass initial 500 ms drop window).
        let mut sealer = AudioAeadSealer::new(MediaSuite::Aes128Gcm, &key, key_id);
        for i in 0u32..110 {
            sealer
                .seal_rtp(97, i * 240, &[0x7Eu8; 16], &mut wire)
                .unwrap();
            host_tx_b.send_to(&wire, recovery_client).unwrap();
        }
        let played = audio_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("authenticated audio from host's second address must recover");
        assert_eq!(played, vec![0x7Eu8; 16]);

        drop(audio);
        drop(pinger);
        let logs = listener.logs();
        assert!(
            logs.iter()
                .any(|l| l.contains("Audio arrived from another address of this host")),
            "expected authenticated audio recovery log, got {logs:?}"
        );
    }

    #[test]
    fn unencrypted_video_rejects_unverified_alternate_host_and_dead_control_skips_recovery() {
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

        // 1. Unencrypted video must never accept packets from an unauthenticated alternate IP.
        let client_sock = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        client_sock.connect(target).unwrap();
        let listener = LogListener::new();
        let parts = Parts::new(listener.clone(), false, false);
        let control = test_handle("127.0.0.1:0").unwrap();
        let receiver = VideoReceiver::new(VideoConfig {
            format: VIDEO_FORMAT_MASK_H264,
            packet_size: 1024,
            app_version: [7, 1, 431, -1],
            rfi: false,
            pyrowave_records: false,
            colorspace: 0,
            encryption_key: None,
            early_chunks: false,
            capture_timing: false,
        });
        let video_shared = Arc::new(VideoShared::new(receiver));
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
            recovery: Some(MediaSourceRecovery {
                target,
                local: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0),
                buffer: 0,
                qos: Qos::Video,
                location: StreamLocation::Local,
                network_priority: false,
                control: control.clone(),
                ping: None,
                after: Duration::from_millis(150),
            }),
        };
        let (mut video, pending) =
            VideoStream::listen(start, video_shared, parts.shared.clone(), control).unwrap();
        video
            .attach(pending, Box::new(CaptureDecoder(frame_tx)))
            .unwrap();
        let mut buf = [0u8; 64];
        let (_, first_client) = host_rx.recv_from(&mut buf).unwrap();
        let recovery_client = loop {
            let (_, peer) = host_rx.recv_from(&mut buf).unwrap();
            if peer != first_client {
                break peer;
            }
        };
        let mut host = crate::video::tests::Host::new();
        let idr = crate::video::tests::h264_idr();
        for pkt in host.frame(&idr, 2) {
            host_tx_b.send_to(&pkt, recovery_client).unwrap();
        }
        assert!(
            frame_rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "unencrypted video from an unverified alternate IP must be rejected"
        );
        drop(video);

        // 2. When control is NOT alive, recovery must not trigger.
        let dead_control = test_handle("127.0.0.1:0").unwrap();
        dead_control.stop();
        assert!(!dead_control.is_alive());
        let client_sock2 = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        client_sock2.connect(target).unwrap();
        let listener2 = LogListener::new();
        let parts2 = Parts::new(listener2.clone(), false, false);
        let receiver2 = VideoReceiver::new(VideoConfig {
            format: VIDEO_FORMAT_MASK_H264,
            packet_size: 1024,
            app_version: [7, 1, 431, -1],
            rfi: false,
            pyrowave_records: false,
            colorspace: 0,
            encryption_key: Some([0x11u8; 16]),
            early_chunks: false,
            capture_timing: false,
        });
        let (frame_tx2, _frame_rx2) = mpsc::channel();
        let start2 = VideoStart {
            socket: client_sock2,
            target,
            ping_payload: Some(*b"0123456789abcdef"),
            direct_submit: false,
            receive_coalescing: false,
            next_socket: parts2.video_next_socket.clone(),
            fps: 60,
            idr_request_interval: Duration::from_millis(500),
            uplink_keepawake: None,
            first_video_wait: Duration::from_millis(450),
            recovery: Some(MediaSourceRecovery {
                target,
                local: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 0),
                buffer: 0,
                qos: Qos::Video,
                location: StreamLocation::Local,
                network_priority: false,
                control: dead_control.clone(),
                ping: None,
                after: Duration::from_millis(120),
            }),
        };
        let (mut video2, pending2) = VideoStream::listen(
            start2,
            Arc::new(VideoShared::new(receiver2)),
            parts2.shared.clone(),
            dead_control,
        )
        .unwrap();
        video2
            .attach(pending2, Box::new(CaptureDecoder(frame_tx2)))
            .unwrap();
        std::thread::sleep(Duration::from_millis(300));
        drop(video2);
        let logs2 = listener2.logs();
        assert!(
            !logs2.iter().any(|l| l.contains("No video datagrams")),
            "dead control stream must not trigger recovery, got {logs2:?}"
        );
    }
}
