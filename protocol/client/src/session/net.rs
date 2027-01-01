//! Addresses and sockets: name resolution, the local address toward the host, the
//! local/remote decision, the media sockets and their pings.
//!
//! Ported from moonlight-common-c (GPL-3.0, Cameron Gutman and contributors):
//! `PlatformSockets.c` (resolveHostName, getLocalAddressByUdpConnect, bindUdpSocket,
//! recvUdpSocket, isPrivateNetworkAddress with Nightjar's `android_sockets.h` prefix fix,
//! isNat64SynthesizedAddress) and the ping threads of `VideoStream.c` and `AudioStream.c`.
//! Modified 2026-12-21 for [Rubylight](https://github.com/RamazanKara/Rubylight) by
//! RamazanKara and contributors: use the padded Wi-Fi sentinel between video pings.

mod batch;
#[cfg(any(target_os = "linux", target_os = "android"))]
mod mmsg;
#[cfg(windows)]
mod uro;

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};

pub use batch::{BatchReceiver, RECEIVE_BATCH};

use crate::priority::{self, Qos};
use crate::sdp::StreamLocation;

/// How long a media receive waits before checking for shutdown and timeouts.
pub const UDP_RECV_POLL_TIMEOUT: Duration = Duration::from_millis(100);
/// How long a media receive that failed waits for the roam's new socket before it ends the
/// session: the rebind follows the route poll, which runs every second.
pub const REBIND_WAIT: Duration = Duration::from_secs(1);
const TEST_PORT_TIMEOUT: Duration = Duration::from_secs(3);
/// Addresses of a name tested at most, the first in the resolver's order (`probeAddressPorts` in
/// the C core's resolve-probe patch).
const PROBED_ADDRESSES: usize = 8;
/// Once an address answers, how much longer an address the resolver put before it may take.
const PREFERENCE_WAIT: Duration = Duration::from_millis(250);
const RCV_BUFFER_SIZE_MIN: usize = 32767;
const RCV_BUFFER_SIZE_STEP: usize = 16384;
const PING_INTERVAL: Duration = Duration::from_millis(500);
const LEGACY_PING: [u8; 4] = *b"PING";

/// Resolves `host` (a name or literal, IPv6 with or without brackets). With several
/// addresses, the most preferred one that accepts a TCP connection on one of `test_ports`
/// wins ([`probe`]), as the C core does; a single address is taken untested.
pub fn resolve(host: &str, test_ports: &[u16]) -> io::Result<SocketAddr> {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let addresses: Vec<SocketAddr> = (host, 0).to_socket_addrs()?.collect();
    let first = *addresses
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no address for host"))?;
    if addresses.len() == 1 {
        return Ok(first);
    }
    probe(
        &addresses,
        test_ports,
        TEST_PORT_TIMEOUT,
        PREFERENCE_WAIT,
        |candidate, timeout| TcpStream::connect_timeout(&candidate, timeout).is_ok(),
    )
    .ok_or_else(|| io::Error::new(io::ErrorKind::ConnectionRefused, NoAnswer))
}

/// None of a name's addresses took a connection on a test port, as [`resolve`] says it: the name
/// itself was found.
#[derive(Debug)]
struct NoAnswer;

impl std::fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no working address for host")
    }
}

impl std::error::Error for NoAnswer {}

/// Runs `resolve` ([`resolve`]) and, when none of the addresses answered, once more after `pause`:
/// a network that drops packets, such as mobile data, can lose every attempt of one round. A name
/// that cannot be looked up fails at once, except where the host `may_open_later` the only port
/// tested.
pub(super) fn resolve_in_two_rounds(
    may_open_later: bool,
    mut resolve: impl FnMut() -> io::Result<SocketAddr>,
    pause: impl FnOnce() -> io::Result<()>,
) -> io::Result<SocketAddr> {
    match resolve() {
        Err(e) if may_open_later || e.get_ref().is_some_and(|e| e.is::<NoAnswer>()) => {
            pause()?;
            resolve()
        }
        first => first,
    }
}

/// Tests every port of the first [`PROBED_ADDRESSES`] addresses at once, each pair with
/// `connect` on a thread of its own, so dead addresses cost one `timeout` in all rather than
/// one each. Returns the most preferred address that answered on one of its ports, the
/// earliest in `addresses` (the resolver's order): once one answers, an earlier address still
/// trying gets `preference` more. `None` when none answers within `timeout`. Attempts still
/// running then end at their own timeout, and their answers go nowhere.
fn probe(
    addresses: &[SocketAddr],
    ports: &[u16],
    timeout: Duration,
    preference: Duration,
    connect: impl Fn(SocketAddr, Duration) -> bool + Clone + Send + 'static,
) -> Option<SocketAddr> {
    let addresses = &addresses[..addresses.len().min(PROBED_ADDRESSES)];
    let (tx, rx) = std::sync::mpsc::channel();
    // Attempts still running for each address.
    let mut trying = vec![0usize; addresses.len()];
    for (index, address) in addresses.iter().enumerate() {
        for &port in ports {
            let (tx, connect, candidate) = (tx.clone(), connect.clone(), with_port(*address, port));
            let spawned = std::thread::Builder::new()
                .name("ResolveProbe".into())
                .spawn(move || {
                    let _ = tx.send((index, connect(candidate, timeout)));
                });
            if spawned.is_ok() {
                trying[index] += 1;
            }
        }
    }
    drop(tx);
    let mut answered = vec![false; addresses.len()];
    let mut until = Instant::now() + timeout;
    let mut waiting_for_earlier = false;
    loop {
        let best = answered.iter().position(|&a| a);
        if !trying[..best.unwrap_or(addresses.len())].iter().any(|&t| t > 0) {
            return best.map(|i| addresses[i]);
        }
        if best.is_some() && !waiting_for_earlier {
            waiting_for_earlier = true;
            until = until.min(Instant::now() + preference);
        }
        let Some(left) = until.checked_duration_since(Instant::now()) else {
            return best.map(|i| addresses[i]);
        };
        match rx.recv_timeout(left) {
            Ok((index, ok)) => {
                trying[index] -= 1;
                answered[index] |= ok;
            }
            Err(_) => return best.map(|i| addresses[i]),
        }
    }
}

/// The local address the OS routes toward `remote`, found with a connected UDP socket. The
/// port is 0; an IPv6 scope (of `remote`, kept by the caller) stays, which link-local
/// addresses need to connect and bind.
pub fn local_address_toward(remote: SocketAddr) -> io::Result<SocketAddr> {
    Ok(with_port(connected_toward(remote)?.local_addr()?, 0))
}

/// This device's address toward `remote`, and the largest packet in bytes that the route sends in
/// one piece, where the system tells.
pub(crate) fn route_toward(remote: SocketAddr) -> io::Result<(IpAddr, Option<u32>)> {
    let socket = connected_toward(remote)?;
    Ok((socket.local_addr()?.ip(), mtu(&socket, remote)))
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn mtu(socket: &UdpSocket, remote: SocketAddr) -> Option<u32> {
    use std::os::fd::AsRawFd;
    let (level, name) = match remote {
        SocketAddr::V4(_) => (libc::IPPROTO_IP, libc::IP_MTU),
        SocketAddr::V6(_) => (libc::IPPROTO_IPV6, libc::IPV6_MTU),
    };
    let mut mtu: libc::c_int = 0;
    let mut length = size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: the socket is open, and `mtu` and `length` are live and describe one c_int.
    let result = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            level,
            name,
            (&raw mut mtu).cast(),
            &mut length,
        )
    };
    u32::try_from(mtu).ok().filter(|mtu| result == 0 && *mtu > 0)
}

#[cfg(windows)]
fn mtu(socket: &UdpSocket, remote: SocketAddr) -> Option<u32> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        IP_MTU, IPPROTO_IP, IPPROTO_IPV6, IPV6_MTU, SOCKET, getsockopt,
    };
    let (level, name) = match remote {
        SocketAddr::V4(_) => (IPPROTO_IP, IP_MTU),
        SocketAddr::V6(_) => (IPPROTO_IPV6, IPV6_MTU),
    };
    let mut mtu = 0u32;
    let mut length = size_of::<u32>() as i32;
    // SAFETY: the socket is open, and `mtu` and `length` are live and describe one DWORD.
    let result = unsafe {
        getsockopt(
            socket.as_raw_socket() as SOCKET,
            level,
            name,
            (&raw mut mtu).cast(),
            &mut length,
        )
    };
    (result == 0 && mtu > 0).then_some(mtu)
}

#[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
fn mtu(_: &UdpSocket, _: SocketAddr) -> Option<u32> {
    None
}

/// A UDP socket the system has picked the route to `remote` for. Nothing is sent.
fn connected_toward(remote: SocketAddr) -> io::Result<UdpSocket> {
    let bind: SocketAddr = match remote {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let socket = UdpSocket::bind(bind)?;
    socket.connect(remote)?;
    Ok(socket)
}

/// Where the media of `host`'s `port` go: over a direct path the PC's port may have another number on
/// this device.
pub fn media_target(host: SocketAddr, port: u16) -> SocketAddr {
    use rubylight_traverse::tunnel::{local_end, Protocol};
    local_end(with_port(host, port), Protocol::Udp)
}

/// `address` with another port, keeping an IPv6 scope.
pub fn with_port(mut address: SocketAddr, port: u16) -> SocketAddr {
    address.set_port(port);
    address
}

fn in_prefix(address: &[u8; 16], prefix: &[u8], bits: usize) -> bool {
    (0..bits).all(|i| {
        let mask = 0x80u8 >> (i % 8);
        address[i / 8] & mask == prefix[i / 8] & mask
    })
}

/// moonlight-common-c's isPrivateNetworkAddress: RFC 1918 and link-local IPv4 (not CGN);
/// link-local, site-local and unique-local IPv6.
pub fn is_private(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => {
            let a = u32::from(v4);
            a & 0xFF00_0000 == 0x0A00_0000
                || a & 0xFFF0_0000 == 0xAC10_0000
                || a & 0xFFFF_0000 == 0xC0A8_0000
                || a & 0xFFFF_0000 == 0xA9FE_0000
        }
        IpAddr::V6(v6) => {
            let o = v6.octets();
            // Exclude Tailscale's fd7a:115c:a1e0::/48 overlay range from LAN classification.
            if in_prefix(&o, &[0xfd, 0x7a, 0x11, 0x5c, 0xa1, 0xe0], 48) {
                return false;
            }
            in_prefix(&o, &[0xfe, 0x80], 10)
                || in_prefix(&o, &[0xfe, 0xc0], 10)
                || in_prefix(&o, &[0xfc, 0x00], 7)
        }
    }
}

/// Whether `remote` is on this device's own link, for an IPv6 global unicast
/// address ([`is_private`] never matches those): the local address a connected
/// UDP socket picks toward it — a connect sends nothing — shares its /64, the
/// subnet a SLAAC LAN puts its hosts in. Conservative by construction: anything
/// else (IPv4, loopback, no route, a different /64) is false, which keeps the
/// caller's private-only behaviour as the fallback. The host side asks the same
/// question of its routing table (`routed_same_link`); this crate has no
/// route-table API, so the /64 the OS itself chose is the on-link evidence.
pub fn is_on_link(remote: IpAddr) -> bool {
    let IpAddr::V6(remote) = remote else {
        return false;
    };
    if remote.is_loopback() || remote.is_unspecified() {
        return false;
    }
    let Ok(local) = local_address_toward(SocketAddr::new(IpAddr::V6(remote), 0)) else {
        return false;
    };
    let IpAddr::V6(local) = local.ip() else {
        return false;
    };
    on_link_64(local, remote)
}

/// Whether two IPv6 addresses share their /64: on the same SLAAC link.
fn on_link_64(local: Ipv6Addr, remote: Ipv6Addr) -> bool {
    !local.is_loopback() && local.segments()[..4] == remote.segments()[..4]
}

/// The IPv4 address embedded in an IPv6 address under an RFC 6052 prefix of `bits`.
fn rfc6052_embedded(address: &[u8; 16], bits: usize) -> [u8; 4] {
    // Byte 8 (bits 64-71) is reserved and skipped.
    let positions: Vec<usize> = (bits / 8..16).filter(|&i| i != 8).take(4).collect();
    let mut out = [0u8; 4];
    for (slot, &at) in out.iter_mut().zip(&positions) {
        *slot = address[at];
    }
    out
}

/// Whether `address` is under a NAT64 prefix of `candidates` (the IPv6 answers for
/// `ipv4only.arpa`, RFC 7050).
pub fn is_nat64_with(address: &Ipv6Addr, candidates: &[Ipv6Addr]) -> bool {
    const WELL_KNOWN: [[u8; 4]; 2] = [[192, 0, 0, 170], [192, 0, 0, 171]];
    let target = address.octets();
    candidates.iter().any(|candidate| {
        let c = candidate.octets();
        [32, 40, 48, 56, 64, 96].iter().any(|&bits| {
            WELL_KNOWN.contains(&rfc6052_embedded(&c, bits)) && c[..bits / 8] == target[..bits / 8]
        })
    })
}

/// moonlight-common-c's isNat64SynthesizedAddress: discovers the NAT64 prefix through DNS.
pub fn is_nat64(address: IpAddr) -> bool {
    let IpAddr::V6(v6) = address else {
        return false;
    };
    let Ok(answers) = ("ipv4only.arpa.", 0).to_socket_addrs() else {
        return false;
    };
    let candidates: Vec<Ipv6Addr> = answers
        .filter_map(|a| match a.ip() {
            IpAddr::V6(v6) => Some(v6),
            IpAddr::V4(_) => None,
        })
        .collect();
    is_nat64_with(&v6, &candidates)
}

/// A media socket's receive buffer: the size asked for and the size the OS granted. Linux caps
/// it at `net.core.rmem_max` (often 208 KiB) without an error, so only reading it back tells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReceiveBuffer {
    pub asked: usize,
    pub granted: usize,
}

impl ReceiveBuffer {
    /// The OS granted less than asked: a burst beyond it is lost before it is read.
    pub fn short(&self) -> bool {
        self.granted < self.asked
    }

    /// Usable granted receive buffer in KiB, rounded down conservatively (at least 1 when nonzero).
    pub fn granted_kib(&self) -> u32 {
        if self.granted == 0 {
            0
        } else {
            (self.granted / 1024).clamp(1, u32::MAX as usize) as u32
        }
    }

    /// The log line for a socket that carries `what`; a short one says how to raise the cap.
    pub fn describe(&self, what: &str) -> String {
        let kib = |bytes: usize| bytes.div_ceil(1024);
        if !self.short() {
            return format!("{what} receive buffer: {} KiB, as asked", kib(self.granted));
        }
        let raise = if cfg!(any(target_os = "linux", target_os = "android")) {
            format!(" (the system's cap: raise it with `sudo sysctl -w net.core.rmem_max={}`)", self.asked)
        } else {
            String::new()
        };
        format!(
            "{what} receive buffer: the system granted {} KiB of the {} KiB asked{raise}",
            kib(self.granted),
            kib(self.asked)
        )
    }
}

/// The usable size of `socket`'s receive buffer. Linux reports twice the size asked for (the
/// kernel doubles it for its bookkeeping, socket(7)), so it is halved there.
fn granted_receive_buffer(socket: &Socket) -> io::Result<usize> {
    let size = socket.recv_buffer_size()?;
    Ok(if cfg!(any(target_os = "linux", target_os = "android")) {
        size / 2
    } else {
        size
    })
}

/// A UDP socket bound to `local` (with its IPv6 scope) on an ephemeral port, with the
/// receive buffer stepped down from `buffer_size` until the OS accepts it (0 keeps the
/// default). `qos` sets the queue priority as moonlight-common-c's `setSocketQos` does
/// (`network_priority` is "prioritize stream traffic"), and `location` whether its packets are
/// marked on the wire ([`priority::marks_media`]). A kernel that refuses it is not an
/// error, the same as there, but `warn` hears about it, and about a receive buffer smaller than
/// asked ([`ReceiveBuffer::short`]).
pub fn bind_udp(
    local: SocketAddr,
    buffer_size: usize,
    qos: Qos,
    location: StreamLocation,
    network_priority: bool,
    warn: impl Fn(&str),
) -> io::Result<UdpSocket> {
    let (socket, buffer) =
        bind_udp_sized(local, buffer_size, qos, location, network_priority, &warn)?;
    if let Some(buffer) = buffer.filter(ReceiveBuffer::short) {
        warn(&buffer.describe(&format!("{qos:?}")));
    }
    Ok(socket)
}

static TOS_REFUSED: AtomicBool = AtomicBool::new(false);

fn set_recv_buffer_stepped(socket: &Socket, buffer_size: usize) {
    let _ = set_recv_buffer_with(buffer_size, |size| {
        socket.set_recv_buffer_size(size).is_ok()
    });
}

/// Sets the largest accepted receive buffer up to `buffer_size` (down to `RCV_BUFFER_SIZE_MIN`)
/// via exponential halving to bracket the OS cap followed by binary search to
/// `RCV_BUFFER_SIZE_STEP` (16 KiB) granularity.
fn set_recv_buffer_with(buffer_size: usize, mut try_set: impl FnMut(usize) -> bool) -> usize {
    if buffer_size == 0 {
        return 0;
    }
    if try_set(buffer_size) {
        return buffer_size;
    }
    if buffer_size <= RCV_BUFFER_SIZE_MIN {
        return 0;
    }
    let mut high = buffer_size;
    let mut low = (buffer_size / 2).max(RCV_BUFFER_SIZE_MIN);
    loop {
        if try_set(low) {
            break;
        }
        if low <= RCV_BUFFER_SIZE_MIN {
            return 0;
        }
        high = low;
        low = (low / 2).max(RCV_BUFFER_SIZE_MIN);
    }
    while high.saturating_sub(low) > RCV_BUFFER_SIZE_STEP {
        let mid = low + (high - low) / 2;
        if try_set(mid) {
            low = mid;
        } else {
            high = mid;
        }
    }
    low
}

/// Probes the OS-granted UDP receive buffer for `local`'s address family without binding a port,
/// so the client can announce `x-rl-video[0].recvBufKiB` in RTSP ANNOUNCE before binding the
/// media socket. Returns `None` if `buffer_size` is 0 or the socket/option query fails.
pub fn probe_udp_recv_buffer(local: SocketAddr, buffer_size: usize) -> Option<ReceiveBuffer> {
    if buffer_size == 0 {
        return None;
    }
    let socket = Socket::new(
        Domain::for_address(local),
        Type::DGRAM,
        Some(Protocol::UDP),
    )
    .ok()?;
    set_recv_buffer_stepped(&socket, buffer_size);
    let granted = granted_receive_buffer(&socket).ok()?;
    Some(ReceiveBuffer {
        asked: buffer_size,
        granted,
    })
}

/// [`bind_udp`], returning the receive buffer the OS granted instead of warning about it (None
/// with `buffer_size` 0, or when it cannot be read back, which `warn` hears).
pub fn bind_udp_sized(
    local: SocketAddr,
    buffer_size: usize,
    qos: Qos,
    location: StreamLocation,
    network_priority: bool,
    warn: impl Fn(&str),
) -> io::Result<(UdpSocket, Option<ReceiveBuffer>)> {
    let address = with_port(local, 0);
    let socket = Socket::new(
        Domain::for_address(address),
        Type::DGRAM,
        Some(Protocol::UDP),
    )?;
    socket.bind(&address.into())?;
    // Before the priority: on Linux, IP_TOS resets SO_PRIORITY.
    if priority::marks_media(location)
        && let Err(e) = priority::mark_media_socket(&socket, qos, address.is_ipv6())
    {
        // Once per process: a network or OS that refuses it refuses it for every socket.
        if !TOS_REFUSED.swap(true, Ordering::Relaxed) {
            warn(&format!(
                "Could not mark the {qos:?} socket's DSCP, sending unmarked: {e}"
            ));
        }
    }
    if let Err(e) = priority::prioritize_socket(&socket, qos, network_priority) {
        warn(&format!("Could not set the {qos:?} socket priority: {e}"));
    }
    set_recv_buffer_stepped(&socket, buffer_size);
    let buffer = match buffer_size {
        0 => None,
        asked => match granted_receive_buffer(&socket) {
            Ok(granted) => Some(ReceiveBuffer { asked, granted }),
            Err(e) => {
                warn(&format!("Could not read the {qos:?} receive buffer size back: {e}"));
                None
            }
        },
    };
    let socket: UdpSocket = socket.into();
    socket.set_read_timeout(Some(UDP_RECV_POLL_TIMEOUT))?;
    Ok((socket, buffer))
}

/// What a failed receive means.
enum Failure {
    /// The poll timeout.
    Timeout,
    /// An ICMP port-unreachable report (a ping sent before the host bound its port): receive
    /// again, as recvUdpSocket does.
    Retry,
    Fatal(io::Error),
}

fn failure(e: io::Error) -> Failure {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted => {
            Failure::Timeout
        }
        io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused => Failure::Retry,
        // WSA_IO_PENDING, which some Windows systems return instead of a timeout.
        _ if cfg!(windows) && e.raw_os_error() == Some(997) => Failure::Timeout,
        // WSAENETRESET (10052): TTL expired / interface reset on a connected UDP socket.
        _ if cfg!(windows) && e.raw_os_error() == Some(10052) => Failure::Retry,
        _ => Failure::Fatal(e),
    }
}

/// One receive (`Ok(None)` on timeout); skips ICMP port-unreachable as in `recvUdpSocket`.
#[cfg(test)]
pub fn receive(socket: &UdpSocket, buffer: &mut [u8]) -> io::Result<Option<usize>> {
    loop {
        match socket.recv(buffer).map_err(failure) {
            Ok(n) => return Ok(Some(n)),
            Err(Failure::Timeout) => return Ok(None),
            Err(Failure::Retry) => {}
            Err(Failure::Fatal(e)) => return Err(e),
        }
    }
}

/// A stop flag that sleeping threads wake up for.
#[derive(Default)]
pub struct StopSignal {
    stopped: Mutex<bool>,
    wake: Condvar,
}

impl StopSignal {
    pub fn stop(&self) {
        *self.stopped.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.wake.notify_all();
    }

    /// Sleeps up to `timeout`; returns whether the signal was stopped.
    pub fn sleep(&self, timeout: Duration) -> bool {
        let guard = self.stopped.lock().unwrap_or_else(|p| p.into_inner());
        let (guard, _) = self
            .wake
            .wait_timeout_while(guard, timeout, |stopped| !*stopped)
            .unwrap_or_else(|p| p.into_inner());
        *guard
    }
}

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

/// The connected media socket only accepts datagrams from the host. A separate local
/// socket can wake the same poll even when the old interface has disappeared.
#[derive(Default)]
pub struct NextSocket {
    socket: Mutex<Option<UdpSocket>>,
    pending: AtomicBool,
    wake: OnceLock<(UdpSocket, UdpSocket)>,
    set: Condvar,
}

impl NextSocket {
    /// Called once before starting the reader. Both sockets are connected to loopback
    /// so only the writer can signal the reader. No wake bytes enter the media stream.
    pub fn prepare(&self, socket: &UdpSocket) -> io::Result<()> {
        let pair = |ip: IpAddr| -> io::Result<_> {
            let reader = UdpSocket::bind((ip, 0))?;
            let writer = UdpSocket::bind((ip, 0))?;
            reader.connect(writer.local_addr()?)?;
            writer.connect(reader.local_addr()?)?;
            reader.set_nonblocking(true)?;
            writer.set_nonblocking(true)?;
            Ok((reader, writer))
        };
        let wake =
            pair(Ipv4Addr::LOCALHOST.into()).or_else(|_| pair(Ipv6Addr::LOCALHOST.into()))?;
        let _ = self.wake.set(wake);
        socket.set_nonblocking(true)
    }

    pub fn set(&self, socket: UdpSocket) {
        let mut slot = self.socket.lock().unwrap_or_else(|p| p.into_inner());
        let signal = slot.replace(socket).is_none();
        self.pending.store(true, Ordering::Release);
        if signal && let Some((_, writer)) = self.wake.get() {
            let _ = writer.send(&[1]);
        }
        self.set.notify_all();
    }

    /// Drain queued datagrams before polling. On Linux, skip the empty probe when
    /// isolated arrivals have needed poll. A rebind wins even if the old host never
    /// stops sending. A move returns zero so the caller can take the replacement
    /// before handling a real timeout.
    pub fn receive(
        &self,
        batch: &mut BatchReceiver,
        socket: &UdpSocket,
        timeout: Duration,
    ) -> io::Result<usize> {
        if self.pending.load(Ordering::Acquire) {
            return Ok(0);
        }
        #[cfg(target_os = "linux")]
        let poll_first = std::mem::take(&mut batch.polled) && batch.isolated(socket);
        #[cfg(not(target_os = "linux"))]
        let poll_first = false;
        if !poll_first || timeout.is_zero() {
            let count = batch.receive(socket)?;
            if count != 0 || timeout.is_zero() {
                return Ok(count);
            }
        }
        #[cfg(target_os = "linux")]
        {
            batch.polled = true;
        }
        let (reader, _) = self
            .wake
            .get()
            .expect("prepared before starting the reader");
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(0);
            }
            let (media, wake) = wait_media(socket, reader, left)?;
            if wake {
                // A move taken between batches can leave its signal queued.
                let _ = reader.recv(&mut [0]);
            }
            if self.pending.load(Ordering::Acquire) || (!wake && !media) {
                return Ok(0);
            }
            if media {
                return batch.receive(socket);
            }
        }
    }

    fn take_locked(&self, slot: &mut Option<UdpSocket>) -> Option<UdpSocket> {
        let socket = slot.take()?;
        self.pending.store(false, Ordering::Release);
        Some(socket)
    }

    pub fn take(&self) -> Option<UdpSocket> {
        self.take_locked(&mut self.socket.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// The next socket once it is set, waiting up to `timeout` for it: a receive that failed
    /// with the network may be ahead of the rebind. None after `timeout`, or soon after `stop`.
    pub fn wait(&self, timeout: Duration, stop: &AtomicBool) -> Option<UdpSocket> {
        let deadline = Instant::now() + timeout;
        let mut socket = self.socket.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if let Some(next) = self.take_locked(&mut socket) {
                return Some(next);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || stop.load(Ordering::Acquire) {
                return None;
            }
            socket = self
                .set
                .wait_timeout(socket, left.min(UDP_RECV_POLL_TIMEOUT))
                .unwrap_or_else(|p| p.into_inner())
                .0;
        }
    }
}

fn wait_media(socket: &UdpSocket, wake: &UdpSocket, timeout: Duration) -> io::Result<(bool, bool)> {
    let ms = i32::try_from(timeout.as_micros().div_ceil(1000)).unwrap_or(i32::MAX);
    // POSIX poll is shared by Linux, Android, macOS and iOS.
    #[cfg(unix)]
    let (ready, fds) = {
        use std::os::fd::AsRawFd;
        let mut fds = [socket, wake].map(|s| libc::pollfd {
            fd: s.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        // SAFETY: both descriptors remain open and the array has two writable entries.
        (unsafe { libc::poll(fds.as_mut_ptr(), 2, ms) }, fds)
    };
    #[cfg(windows)]
    let (ready, fds) = {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{POLLRDNORM, WSAPOLLFD, WSAPoll};
        let mut fds = [socket, wake].map(|s| WSAPOLLFD {
            fd: s.as_raw_socket() as _,
            events: POLLRDNORM,
            revents: 0,
        });
        // SAFETY: both sockets and poll entries live until WSAPoll returns.
        (unsafe { WSAPoll(fds.as_mut_ptr(), 2, ms) }, fds)
    };
    if ready < 0 {
        #[cfg(windows)]
        let error = uro::last_error();
        // POSIX poll reports errno on Linux, Android, macOS and iOS.
        #[cfg(unix)]
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok((fds[0].revents != 0, fds[1].revents != 0))
}

#[derive(Default)]
struct PingState {
    stopped: bool,
    /// A socket to ping from now on ([`PingHandle::rebind`]).
    next: Option<UdpSocket>,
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
                let mut connected = socket.peer_addr().is_ok();
                let mut next_ping = Instant::now();
                let mut active_keepawake = keepawake;
                let send = |sock: &UdpSocket, connected: bool, bytes: &[u8]| {
                    let _ = if connected {
                        sock.send(bytes)
                    } else {
                        sock.send_to(bytes, target)
                    };
                };
                loop {
                    let now = Instant::now();
                    let next_wake = if now >= next_ping {
                        count = count.wrapping_add(1);
                        let datagram = ping_datagram(payload, count);
                        send(&socket, connected, &datagram);
                        next_ping = now + PING_INTERVAL;
                        active_keepawake
                            .map(|iv| (now + iv).min(next_ping))
                            .unwrap_or(next_ping)
                    } else if let Some(iv) = active_keepawake {
                        send(
                            &socket,
                            connected,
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
                        connected = next.peer_addr().is_ok();
                        socket = next;
                        next_ping = Instant::now();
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

#[cfg(all(test, any(target_os = "linux", target_os = "android", windows)))]
pub(crate) mod receive_bench;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod deadline_tests {
    use super::*;

    #[test]
    fn next_socket_receive_returns_timeout_despite_spurious_wake_bytes() {
        let next = NextSocket::default();
        let media = UdpSocket::bind("127.0.0.1:0").unwrap();
        next.prepare(&media).unwrap();
        let (_, writer) = next.wake.get().unwrap();
        // Queue spurious wake bytes without setting `pending`.
        let _ = writer.send(&[1]);
        let _ = writer.send(&[1]);
        let mut batch = BatchReceiver::new(&media, 1_500, false);
        let start = Instant::now();
        let count = next
            .receive(&mut batch, &media, Duration::from_millis(60))
            .unwrap();
        let elapsed = start.elapsed();
        assert_eq!(count, 0);
        assert!(
            elapsed < Duration::from_secs(1),
            "spurious wakes must not extend receive deadline: {elapsed:?}"
        );
    }
}
