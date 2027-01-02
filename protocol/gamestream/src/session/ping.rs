//! Internal to the sibling Nightjar crates.
//! Moonlight socket pings and optional padded Wi-Fi keep-awake datagrams.
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors).
//! Separated from socket I/O on 2027-01-01 for [Rubylight](https://github.com/RamazanKara/Rubylight).

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const PING_INTERVAL: Duration = Duration::from_millis(500);
const LEGACY_PING: [u8; 4] = *b"PING";

/// The datagram of ping `count`: the RTSP ping payload and a big-endian sequence number
/// (`SS_PING`), or the legacy "PING" without a payload.
pub fn ping_datagram(payload: Option<[u8; 16]>, count: u32) -> Vec<u8> {
    match payload {
        Some(payload) if payload[0] != 0 => {
            let mut out = payload.to_vec();
            out.extend_from_slice(&count.to_be_bytes());
            out
        }
        _ => LEGACY_PING.to_vec(),
    }
}

#[derive(Default)]
struct PingState {
    stopped: bool,
    /// A socket to ping from now on ([`PingHandle::rebind`]).
    next: Option<UdpSocket>,
    /// Connected socket and peer adopted once first-packet settling connects the media socket.
    settled: Option<(UdpSocket, SocketAddr)>,
    /// Ping without waiting out the interval ([`PingHandle::ping_now`]).
    now: bool,
    /// Optional interval for padded `RLKA` returns on the video UDP socket.
    keepawake: Option<Duration>,
}

#[derive(Default)]
struct PingControl {
    state: Mutex<PingState>,
    wake: Condvar,
}

/// Pings `target` from `socket` every 500 ms until stopped (and optionally emits padded
/// `RLKA` Wi-Fi keep-awake datagrams in between). Send errors are ignored: the receive side
/// handles socket failures.
pub struct Pinger {
    control: Arc<PingControl>,
    thread: Option<JoinHandle<()>>,
}

/// Moves a running [`Pinger`] to another socket.
#[derive(Clone)]
pub struct PingHandle(Arc<PingControl>);

impl PingHandle {
    /// Pings from `socket` at once and from then on; the sequence carries on.
    pub fn rebind(&self, socket: UdpSocket, address_changed: bool) {
        let mut state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
        if address_changed {
            state.keepawake = None;
        }
        state.next = Some(socket);
        self.0.wake.notify_all();
    }

    /// Pings at once, then every interval from there; the sequence carries on.
    pub fn ping_now(&self) {
        self.0.state.lock().unwrap_or_else(|p| p.into_inner()).now = true;
        self.0.wake.notify_all();
    }

    /// Enables or disables uplink `RLKA` Wi-Fi keep-awake datagrams on this socket.
    pub fn set_keepawake(&self, keepawake: Option<Duration>) {
        self.0
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .keepawake = keepawake;
        self.0.wake.notify_all();
    }

    /// Adopts the connected socket once first-packet settling connects the media socket.
    /// Needed on Windows where duplicated Winsock handles do not observe `connect()` made on a
    /// sibling handle; also retargets pings when the host answered from another of its addresses.
    pub fn settled(&self, socket: UdpSocket, peer: SocketAddr) {
        self.0
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .settled = Some((socket, peer));
        self.0.wake.notify_all();
    }
}

impl Pinger {
    pub fn start(
        name: &str,
        socket: &UdpSocket,
        target: SocketAddr,
        payload: Option<[u8; 16]>,
    ) -> io::Result<Self> {
        Self::start_with_keepawake(name, socket, target, payload, None)
    }

    pub fn start_with_keepawake(
        name: &str,
        socket: &UdpSocket,
        target: SocketAddr,
        payload: Option<[u8; 16]>,
        keepawake: Option<Duration>,
    ) -> io::Result<Self> {
        let mut socket = socket.try_clone()?;
        let control = Arc::new(PingControl {
            state: Mutex::new(PingState {
                keepawake,
                ..Default::default()
            }),
            wake: Condvar::new(),
        });
        let signal = control.clone();
        let thread = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let mut count = 0u32;
                let mut target = target;
                let mut next_ping = Instant::now();
                let mut active_keepawake = keepawake;
                let send = |sock: &UdpSocket, target: SocketAddr, bytes: &[u8]| {
                    // The receive thread may connect the shared socket once the first media
                    // datagram settles the peer (macOS returns EISCONN on `send_to` afterward).
                    let connected = sock.peer_addr().is_ok();
                    let result = if connected {
                        sock.send(bytes)
                    } else {
                        sock.send_to(bytes, target)
                    };
                    if let Err(err) = result {
                        if !connected && is_already_connected(&err) {
                            let _ = sock.send(bytes);
                        } else if connected && is_not_connected(&err) {
                            let _ = sock.send_to(bytes, target);
                        }
                    }
                };
                loop {
                    let now = Instant::now();
                    let next_wake = if now >= next_ping {
                        count = count.wrapping_add(1);
                        let datagram = ping_datagram(payload, count);
                        send(&socket, target, &datagram);
                        next_ping = now + PING_INTERVAL;
                        active_keepawake
                            .map(|iv| (now + iv).min(next_ping))
                            .unwrap_or(next_ping)
                    } else if let Some(iv) = active_keepawake {
                        send(
                            &socket,
                            target,
                            &rubylight_protocol::wifi_keepawake::UPLINK_DATAGRAM,
                        );
                        (now + iv).min(next_ping)
                    } else {
                        next_ping
                    };
                    let wait = next_wake.saturating_duration_since(Instant::now());
                    let state = signal.state.lock().unwrap_or_else(|p| p.into_inner());
                    let (mut state, _) = signal
                        .wake
                        .wait_timeout_while(state, wait, |s| {
                            !s.stopped
                                && s.next.is_none()
                                && s.settled.is_none()
                                && !s.now
                                && s.keepawake == active_keepawake
                        })
                        .unwrap_or_else(|p| p.into_inner());
                    if state.stopped {
                        break;
                    }
                    active_keepawake = state.keepawake;
                    if state.now {
                        state.now = false;
                        next_ping = Instant::now();
                    }
                    if let Some(next) = state.next.take() {
                        socket = next;
                        state.settled = None;
                        next_ping = Instant::now();
                    } else if let Some((connected, peer)) = state.settled.take() {
                        let changed = peer != target;
                        socket = connected;
                        target = peer;
                        if changed {
                            next_ping = Instant::now();
                        }
                    }
                }
            })?;
        Ok(Self {
            control,
            thread: Some(thread),
        })
    }

    pub fn handle(&self) -> PingHandle {
        PingHandle(self.control.clone())
    }

    /// Tells the thread to end and hands it over, for a join with a limit.
    pub fn signal_stop(mut self) -> Option<JoinHandle<()>> {
        self.signal();
        self.thread.take()
    }

    fn signal(&self) {
        self.control
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .stopped = true;
        self.control.wake.notify_all();
    }

    pub fn stop(&mut self) {
        self.signal();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Pinger {
    fn drop(&mut self) {
        self.stop();
    }
}

fn is_already_connected(err: &io::Error) -> bool {
    // POSIX/Unix (Linux, Android, macOS, iOS): send_to on a connected UDP socket returns EISCONN.
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::EISCONN) {
        return true;
    }
    #[cfg(windows)]
    if err.raw_os_error() == Some(10056) {
        return true;
    }
    let _ = err;
    false
}

fn is_not_connected(err: &io::Error) -> bool {
    // POSIX/Unix (Linux, Android, macOS, iOS): send on an unconnected UDP socket returns ENOTCONN.
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::ENOTCONN) {
        return true;
    }
    #[cfg(windows)]
    if err.raw_os_error() == Some(10057) {
        return true;
    }
    err.kind() == io::ErrorKind::NotConnected
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pings_carry_the_payload_and_a_sequence() {
        let ping = ping_datagram(Some(*b"0123456789abcdef"), 2);
        assert_eq!(&ping[..16], b"0123456789abcdef");
        assert_eq!(&ping[16..], &[0, 0, 0, 2]);
        assert_eq!(ping_datagram(None, 1), b"PING");
    }

    #[test]
    fn a_pinger_survives_a_closed_port_and_stops_without_waiting_out_the_interval() {
        // Nothing listens: on loopback the sends draw ICMP port unreachable.
        let target = UdpSocket::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut pinger = Pinger::start("TestPing", &socket, target, None).unwrap();
        std::thread::sleep(PING_INTERVAL + Duration::from_millis(200));
        assert!(!pinger.thread.as_ref().unwrap().is_finished());
        let stopping = std::time::Instant::now();
        pinger.stop();
        assert!(
            stopping.elapsed() < PING_INTERVAL,
            "stop waited for the next ping"
        );
        assert!(pinger.thread.is_none());
    }

    #[test]
    fn a_rebound_pinger_pings_from_the_new_socket_at_once_and_counts_on() {
        let host = UdpSocket::bind("127.0.0.1:0").unwrap();
        host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let old = UdpSocket::bind("127.0.0.1:0").unwrap();
        let new = UdpSocket::bind("127.0.0.1:0").unwrap();
        let payload = Some(*b"0123456789abcdef");
        let mut pinger =
            Pinger::start("TestPing", &old, host.local_addr().unwrap(), payload).unwrap();
        let mut buffer = [0u8; 64];
        let (n, from) = host.recv_from(&mut buffer).unwrap();
        assert_eq!(from, old.local_addr().unwrap());
        assert_eq!(&buffer[..n], ping_datagram(payload, 1));
        let rebinding = std::time::Instant::now();
        pinger.handle().rebind(new.try_clone().unwrap(), false);
        let (n, from) = host.recv_from(&mut buffer).unwrap();
        assert!(
            rebinding.elapsed() < PING_INTERVAL,
            "the rebound pinger waited for its interval"
        );
        assert_eq!(from, new.local_addr().unwrap());
        assert_eq!(&buffer[..n], ping_datagram(payload, 2));
        pinger.stop();
    }

    #[test]
    fn ping_now_sends_immediately_without_waiting_out_the_interval() {
        let host = UdpSocket::bind("127.0.0.1:0").unwrap();
        host.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        let payload = Some(*b"0123456789abcdef");
        let mut pinger =
            Pinger::start("TestPing", &client, host.local_addr().unwrap(), payload).unwrap();
        let mut buffer = [0u8; 64];
        let (n, from) = host.recv_from(&mut buffer).unwrap();
        assert_eq!(from, client.local_addr().unwrap());
        assert_eq!(&buffer[..n], ping_datagram(payload, 1));
        let waking = Instant::now();
        pinger.handle().ping_now();
        let (n, from) = host.recv_from(&mut buffer).unwrap();
        assert!(
            waking.elapsed() < PING_INTERVAL,
            "ping_now waited for the ping interval: {:?}",
            waking.elapsed()
        );
        assert_eq!(from, client.local_addr().unwrap());
        assert_eq!(&buffer[..n], ping_datagram(payload, 2));
        pinger.stop();
    }

    #[test]
    fn uplink_keepawake_follows_a_new_port_but_not_a_new_address() {
        let handle = PingHandle(Arc::new(PingControl::default()));
        let interval = Some(Duration::from_millis(12));
        handle.set_keepawake(interval);
        for changed in [false, true] {
            handle.rebind(UdpSocket::bind("127.0.0.1:0").unwrap(), changed);
            let state = handle.0.state.lock().unwrap();
            assert_eq!(state.keepawake, if changed { None } else { interval });
            assert!(state.next.is_some());
        }
    }

    #[test]
    fn uplink_keepawake_emits_rlka_between_pings_and_stops_cleanly() {
        use rubylight_protocol::wifi_keepawake::{UPLINK_DATAGRAM, UPLINK_INTERVAL_MS};

        let host = UdpSocket::bind("127.0.0.1:0").unwrap();
        host.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        let payload = Some(*b"0123456789abcdef");
        let interval = Duration::from_millis(u64::from(UPLINK_INTERVAL_MS));
        let mut pinger = Pinger::start_with_keepawake(
            "TestKeepAwake",
            &client,
            host.local_addr().unwrap(),
            payload,
            Some(interval),
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut sequence = 0;
        let mut receive = || {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for ping or Wi-Fi return"
            );
            let mut buffer = [0u8; 128];
            let (n, from) = host.recv_from(&mut buffer).unwrap();
            let keepawake = buffer[..n] == UPLINK_DATAGRAM;
            if !keepawake {
                sequence += 1;
                assert_eq!(buffer[..n], ping_datagram(payload, sequence));
            }
            (from, keepawake)
        };
        let original = client.local_addr().unwrap();
        assert_eq!(receive(), (original, false));
        let mut packet = receive();
        while packet == (original, false) {
            packet = receive();
        }
        assert_eq!(packet, (original, true));
        // A new port distinguishes packets sent after disabling keep-awake from any
        // already queued. Ordinary pings must continue with the same sequence.
        let handle = pinger.handle();
        handle.set_keepawake(None);
        let rebound = UdpSocket::bind("127.0.0.1:0").unwrap();
        let current = rebound.local_addr().unwrap();
        handle.rebind(rebound, false);
        packet = receive();
        while packet.0 == original {
            packet = receive();
        }
        assert_eq!(packet, (current, false));
        assert_eq!(receive(), (current, false));
        handle.set_keepawake(Some(interval));
        packet = receive();
        while packet == (current, false) {
            packet = receive();
        }
        assert_eq!(packet, (current, true));
        let stopping = Instant::now();
        pinger.stop();
        assert!(stopping.elapsed() < PING_INTERVAL);
    }

    #[test]
    fn pinger_keeps_sending_when_shared_socket_connects_externally() {
        let host = UdpSocket::bind("127.0.0.1:0").unwrap();
        host.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let target = host.local_addr().unwrap();
        let client = UdpSocket::bind("127.0.0.1:0").unwrap();
        let payload = Some(*b"0123456789abcdef");
        let mut pinger = Pinger::start("TestConnectSwitch", &client, target, payload).unwrap();

        // Ping #1 leaves while the shared socket is unconnected (`send_to`).
        let mut buf = [0u8; 64];
        let (n, _) = host.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], ping_datagram(payload, 1).as_slice());

        // Receive thread connects the shared socket externally (macOS would fail `send_to` with EISCONN).
        client.connect(target).unwrap();
        pinger.handle().ping_now();

        let (n, _) = host.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], ping_datagram(payload, 2).as_slice());
        pinger.handle().ping_now();
        let (n, _) = host.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..n], ping_datagram(payload, 3).as_slice());

        pinger.stop();
    }
}
