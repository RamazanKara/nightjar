//! Encrypted RTSP framing (`rtspenc://`) and TCP request/response transport.

use super::RtspError;
use crate::priority::{self, Qos};
use ring::aead;
use rubylight_traverse::tunnel::{self, local_end};
#[cfg(not(target_arch = "wasm32"))]
use socket2::{Domain, Protocol, Socket, Type};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RECEIVE_TIMEOUT: Duration = Duration::from_secs(15);
const RETRY_DELAY: Duration = Duration::from_millis(500);
/// The most payload a TCP segment carries, for IPv4 and IPv6: what fits the smallest packet every
/// route takes. Some networks lose larger packets without a word, so that the start hangs in the
/// first long message. The PC keeps to it too, as TCP tells it when connecting. The stream itself
/// does not run over this connection.
#[cfg(any(target_os = "linux", target_os = "android"))]
const SEGMENT: [u32; 2] = [536, 1220];
const INTERRUPT_SLICE: Duration = Duration::from_millis(50);
const MAX_RESPONSE_SIZE: usize = 1024 * 1024;

pub(super) const ENCRYPTED_RTSP_BIT: u32 = 0x8000_0000;
pub(super) const ENCRYPTED_HEADER: usize = 24;

/// Sunshine's encrypted RTSP: AES-128-GCM with the remote input key. Each message carries
/// its length with the top bit set, a sequence number and the tag; the IV is the sequence
/// number (little-endian) with 'C' or 'H' and 'R' in its last two bytes.
pub(super) struct RtspCipher {
    key: aead::LessSafeKey,
    sequence: u32,
    last_received: Option<u32>,
    strict: bool,
    non_monotonic_before_describe: bool,
}

pub(super) fn rtsp_iv(sequence: u32, origin: u8) -> aead::Nonce {
    let mut iv = [0u8; 12];
    iv[..4].copy_from_slice(&sequence.to_le_bytes());
    iv[10] = origin;
    iv[11] = b'R';
    aead::Nonce::assume_unique_for_key(iv)
}

impl RtspCipher {
    pub(super) fn new(key: &[u8; 16]) -> Self {
        let key = aead::UnboundKey::new(&aead::AES_128_GCM, key).expect("AES-128 key length");
        Self {
            key: aead::LessSafeKey::new(key),
            sequence: 0,
            last_received: None,
            strict: false,
            non_monotonic_before_describe: false,
        }
    }

    pub(super) fn enable_strict(&mut self) -> Result<(), RtspError> {
        self.strict = true;
        if self.non_monotonic_before_describe {
            return Err(RtspError::Encryption(
                "replayed or out-of-order RTSP response".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn seal(&mut self, plain: &[u8]) -> Result<Vec<u8>, RtspError> {
        self.sequence = self.sequence.wrapping_add(1);
        let mut body = plain.to_vec();
        let tag = self
            .key
            .seal_in_place_separate_tag(rtsp_iv(self.sequence, b'C'), aead::Aad::empty(), &mut body)
            .map_err(|_| RtspError::Encryption("RTSP encryption failed".into()))?;
        let mut out = Vec::with_capacity(ENCRYPTED_HEADER + body.len());
        out.extend_from_slice(&(ENCRYPTED_RTSP_BIT | plain.len() as u32).to_be_bytes());
        out.extend_from_slice(&self.sequence.to_be_bytes());
        out.extend_from_slice(tag.as_ref());
        out.extend_from_slice(&body);
        Ok(out)
    }

    pub(super) fn open(&mut self, raw: &[u8]) -> Result<Vec<u8>, RtspError> {
        let (plain, sequence) = self.open_after(raw, self.last_received)?;
        self.last_received = Some(
            self.last_received
                .map_or(sequence, |prev| prev.max(sequence)),
        );
        Ok(plain)
    }

    /// Opens the answers to requests that were sent together. The host numbers them as it answers,
    /// in any order, but each must be newer than everything before them and none may repeat.
    pub(super) fn open_together(&mut self, raw: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, RtspError> {
        let before = self.last_received;
        let mut seen: Vec<u32> = Vec::with_capacity(raw.len());
        let mut plain = Vec::with_capacity(raw.len());
        for raw in raw {
            let (opened, sequence) = self.open_after(raw, before)?;
            if seen.contains(&sequence) {
                return Err(RtspError::Encryption("replayed RTSP response".into()));
            }
            seen.push(sequence);
            plain.push(opened);
        }
        self.last_received = seen.into_iter().chain(before).max();
        Ok(plain)
    }

    /// The plain message and its sequence number, which must be past `last` once strict.
    fn open_after(&mut self, raw: &[u8], last: Option<u32>) -> Result<(Vec<u8>, u32), RtspError> {
        let fail = |what: &str| RtspError::Encryption(what.into());
        if raw.len() <= ENCRYPTED_HEADER {
            return Err(fail("RTSP encrypted header too small"));
        }
        let type_and_length = u32::from_be_bytes(raw[..4].try_into().unwrap());
        if type_and_length & ENCRYPTED_RTSP_BIT == 0 {
            return Err(fail("rejecting unencrypted RTSP message"));
        }
        let length = (type_and_length & !ENCRYPTED_RTSP_BIT) as usize;
        if length + ENCRYPTED_HEADER != raw.len() {
            return Err(fail("encrypted RTSP message length mismatch"));
        }
        let sequence = u32::from_be_bytes(raw[4..8].try_into().unwrap());
        let non_monotonic = last.is_some_and(|prev| sequence <= prev);
        if non_monotonic {
            if self.strict {
                return Err(fail("replayed or out-of-order RTSP response"));
            }
            self.non_monotonic_before_describe = true;
        }
        let mut body = raw[ENCRYPTED_HEADER..].to_vec();
        body.extend_from_slice(&raw[8..24]);
        let plain = self
            .key
            .open_in_place(rtsp_iv(sequence, b'H'), aead::Aad::empty(), &mut body)
            .map_err(|_| fail("failed to decrypt RTSP response"))?;
        Ok((plain.to_vec(), sequence))
    }
}

fn sleep_interruptible(duration: Duration, interrupted: &AtomicBool) -> Result<(), RtspError> {
    let until = Instant::now() + duration;
    loop {
        if interrupted.load(Ordering::SeqCst) {
            return Err(RtspError::Interrupted);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(INTERRUPT_SLICE));
    }
}

fn is_connect_pending(error: &io::Error) -> bool {
    if error.kind() == ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(windows)]
    {
        matches!(error.raw_os_error(), Some(10035..=10037))
    }
    // POSIX/Unix (Linux, Android, macOS, iOS): non-blocking TCP connect pending errno codes.
    #[cfg(unix)]
    {
        matches!(
            error.raw_os_error(),
            Some(libc::EINPROGRESS | libc::EALREADY | libc::EINTR)
        )
    }
    // Non-Windows, non-Unix targets rely solely on ErrorKind::WouldBlock above.
    #[cfg(not(any(windows, unix)))]
    false
}

#[cfg(not(target_arch = "wasm32"))]
fn poll_writable(socket: &Socket, timeout: Duration) -> io::Result<bool> {
    let millis = i32::try_from(timeout.as_nanos().div_ceil(1_000_000)).unwrap_or(i32::MAX);
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{POLLWRNORM, WSAPOLLFD, WSAPoll};
        let mut fd = WSAPOLLFD {
            fd: socket.as_raw_socket() as _,
            events: POLLWRNORM,
            revents: 0,
        };
        let ready = unsafe { WSAPoll(&mut fd, 1, millis) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            return if err.kind() == ErrorKind::Interrupted {
                Ok(false)
            } else {
                Err(err)
            };
        }
        Ok(ready > 0 && fd.revents != 0)
    }
    // POSIX/Unix (Linux, Android, macOS, iOS): poll(POLLOUT) waits for non-blocking RTSP connect.
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let mut fd = libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut fd, 1, millis) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            return if err.kind() == ErrorKind::Interrupted {
                Ok(false)
            } else {
                Err(err)
            };
        }
        Ok(ready > 0 && fd.revents != 0)
    }
    // Other platforms without WSAPoll or POSIX poll sleep briefly between checks.
    #[cfg(not(any(windows, unix)))]
    {
        let _ = socket;
        std::thread::sleep(timeout);
        Ok(false)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn start_connect(address: SocketAddr) -> io::Result<(Socket, bool)> {
    let address = local_end(address, tunnel::Protocol::Tcp);
    let socket = Socket::new(
        Domain::for_address(address),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    // A system that refuses it connects with its own size.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let _ = socket.set_tcp_mss(SEGMENT[usize::from(address.is_ipv6())]);
    socket.set_nonblocking(true)?;
    match socket.connect(&address.into()) {
        Ok(()) => Ok((socket, true)),
        Err(e) if is_connect_pending(&e) => Ok((socket, false)),
        Err(e) => Err(e),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn connect_interruptible(
    address: SocketAddr,
    timeout: Duration,
    interrupted: &AtomicBool,
) -> Result<TcpStream, RtspError> {
    if interrupted.load(Ordering::SeqCst) {
        return Err(RtspError::Interrupted);
    }
    let (socket, connected) = start_connect(address)?;
    if !connected {
        let deadline = Instant::now() + timeout;
        loop {
            if interrupted.load(Ordering::SeqCst) {
                return Err(RtspError::Interrupted);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(RtspError::Io(ErrorKind::TimedOut.into()));
            }
            let ready = poll_writable(&socket, left.min(INTERRUPT_SLICE))?;
            if let Some(err) = socket.take_error()? {
                return Err(err.into());
            }
            if ready && socket.peer_addr().is_ok() {
                break;
            }
            if Instant::now() >= deadline {
                return Err(RtspError::Io(ErrorKind::TimedOut.into()));
            }
        }
    }
    socket.set_nonblocking(false)?;
    Ok(socket.into())
}

#[cfg(target_arch = "wasm32")]
fn connect_interruptible(
    _address: SocketAddr,
    _timeout: Duration,
    _interrupted: &AtomicBool,
) -> Result<TcpStream, RtspError> {
    Err(RtspError::Io(io::Error::new(
        ErrorKind::Unsupported,
        "OS sockets are unavailable on wasm32",
    )))
}

/// [`transact`] for `requests` at the same time, with their answers in the same order. The first
/// error in that order is returned, once all have ended.
pub fn transact_together(
    address: SocketAddr,
    requests: &[Vec<u8>],
    interrupted: &AtomicBool,
    network_priority: bool,
    warn: impl Fn(&str) + Sync,
) -> Result<Vec<Vec<u8>>, RtspError> {
    let send = |request: &[u8]| transact(address, request, interrupted, network_priority, &warn);
    let send = &send;
    let Some((first, others)) = requests.split_first() else {
        return Ok(Vec::new());
    };
    std::thread::scope(|scope| {
        let others: Vec<_> = others
            .iter()
            .map(|request| {
                let thread = std::thread::Builder::new()
                    .name("rtsp-setup".into())
                    .spawn_scoped(scope, move || send(request));
                (request, thread)
            })
            .collect();
        let mut answers = vec![send(first)];
        for (request, thread) in others {
            answers.push(match thread {
                Ok(thread) => thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                // No thread left: one after the other, as to any other host.
                Err(_) => send(request),
            });
        }
        answers.into_iter().collect()
    })
}

/// One request on its own connection, read until the host closes it. Connection refusals
/// are retried for 10 seconds: GFE 3.22 answers /launch before it listens for RTSP.
pub fn transact(
    address: SocketAddr,
    request: &[u8],
    interrupted: &AtomicBool,
    network_priority: bool,
    warn: impl Fn(&str),
) -> Result<Vec<u8>, RtspError> {
    let socket = connect(address, interrupted)?;
    exchange(socket, request, interrupted, network_priority, warn)
}

/// One launch, with at most one TCP handshake in flight for the following round.
/// No request bytes are sent until the preceding answers have been accepted.
pub(crate) struct Connections {
    address: SocketAddr,
    #[cfg(not(target_arch = "wasm32"))]
    next: Option<(Instant, Socket)>,
}

impl Connections {
    pub(crate) fn new(address: SocketAddr) -> Self {
        Self {
            address,
            #[cfg(not(target_arch = "wasm32"))]
            next: None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn ready(&mut self) -> Option<TcpStream> {
        let (began, socket) = self.next.take()?;
        // Never wait on a speculative connection or use one near the host's read timeout.
        if began.elapsed() >= Duration::from_secs(2)
            || socket.peer_addr().ok()?.as_socket()?
                != local_end(self.address, tunnel::Protocol::Tcp)
        {
            return None;
        }
        let stream = TcpStream::from(socket);
        // A peer at its connection limit may have accepted and then closed the socket.
        if stream.peek(&mut [0]).err()?.kind() != ErrorKind::WouldBlock {
            return None;
        }
        stream.set_nonblocking(false).ok()?;
        Some(stream)
    }

    #[cfg(target_arch = "wasm32")]
    fn ready(&mut self) -> Option<TcpStream> {
        None
    }

    pub(crate) fn round(
        &mut self,
        requests: &[Vec<u8>],
        prepare_next: bool,
        interrupted: &AtomicBool,
        network_priority: bool,
        warn: impl Fn(&str) + Sync,
    ) -> Result<Vec<Vec<u8>>, RtspError> {
        // A SETUP batch may already use every connection the host allows from this peer.
        let [request] = requests else {
            return transact_together(self.address, requests, interrupted, network_priority, warn);
        };
        let socket = match self.ready() {
            Some(socket) => socket,
            None => connect(self.address, interrupted)?,
        };
        #[cfg(not(target_arch = "wasm32"))]
        if prepare_next {
            self.next = start_connect(self.address)
                .ok()
                .map(|(s, _)| (Instant::now(), s));
        }
        #[cfg(target_arch = "wasm32")]
        let _ = prepare_next;
        exchange(socket, request, interrupted, network_priority, warn).map(|answer| vec![answer])
    }
}

fn connect(address: SocketAddr, interrupted: &AtomicBool) -> Result<TcpStream, RtspError> {
    let mut retries = 0;
    loop {
        match connect_interruptible(address, CONNECT_TIMEOUT, interrupted) {
            Err(RtspError::Io(e)) if e.kind() == ErrorKind::ConnectionRefused && retries < 20 => {
                retries += 1;
                sleep_interruptible(RETRY_DELAY, interrupted)?;
            }
            result => return result,
        }
    }
}

fn exchange(
    mut socket: TcpStream,
    request: &[u8],
    interrupted: &AtomicBool,
    network_priority: bool,
    warn: impl Fn(&str),
) -> Result<Vec<u8>, RtspError> {
    let check = || {
        if interrupted.load(Ordering::SeqCst) {
            Err(RtspError::Interrupted)
        } else {
            Ok(())
        }
    };
    check()?;
    socket.set_nodelay(true)?;
    // "Prioritize stream traffic" raises this connection like the rest, as the former C engine did.
    if let Err(e) = priority::prioritize_socket(&socket, Qos::BestEffort, network_priority) {
        warn(&format!("Could not set the RTSP socket priority: {e}"));
    }
    socket.write_all(request)?;
    let deadline = Instant::now() + RECEIVE_TIMEOUT;
    let mut response = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        check()?;
        let now = Instant::now();
        if now >= deadline {
            return Err(RtspError::Io(ErrorKind::TimedOut.into()));
        }
        socket.set_read_timeout(Some((deadline - now).min(Duration::from_millis(100))))?;
        match socket.read(&mut chunk) {
            Ok(0) => return Ok(response),
            Ok(n) => {
                if response.len() + n > MAX_RESPONSE_SIZE {
                    return Err(RtspError::Malformed(
                        "RTSP response exceeded maximum allowed size".into(),
                    ));
                }
                response.extend_from_slice(&chunk[..n]);
            }
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected() -> (Connections, TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut connections = Connections::new(listener.local_addr().unwrap());
        let client = TcpStream::connect(connections.address).unwrap();
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        client.set_nonblocking(true).unwrap();
        connections.next = Some((Instant::now(), Socket::from(client)));
        (connections, peer)
    }

    #[test]
    fn play_only_uses_a_fresh_quiet_socket_for_the_same_peer() {
        let (mut c, peer) = connected();
        assert_eq!(
            c.ready().unwrap().local_addr().unwrap(),
            peer.peer_addr().unwrap()
        );
        assert!(c.ready().is_none());

        let (mut c, _peer) = connected();
        c.address.set_port(0);
        assert!(c.ready().is_none());

        let (mut c, _peer) = connected();
        c.next.as_mut().unwrap().0 -= Duration::from_secs(3);
        assert!(c.ready().is_none());

        let (mut c, peer) = connected();
        peer.shutdown(std::net::Shutdown::Write).unwrap();
        // Wait for the peer's FIN before asking the nonblocking readiness check.
        let mut socket = &c.next.as_ref().unwrap().1;
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        socket.set_nonblocking(true).unwrap();
        assert!(c.ready().is_none());
    }

    #[test]
    fn interrupt_drops_the_ready_socket_without_sending_play() {
        let (mut c, mut peer) = connected();
        let result = c.round(
            &[b"PLAY".to_vec()],
            false,
            &AtomicBool::new(true),
            false,
            |_| {},
        );
        assert!(matches!(result, Err(RtspError::Interrupted)));
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    /// Some networks lose large packets without a word: neither side of the connection sends one.
    #[test]
    fn both_sides_send_small_segments() {
        for (listen, most) in [("127.0.0.1:0", 536), ("[::1]:0", 1220)] {
            let Ok(listener) = std::net::TcpListener::bind(listen) else {
                eprintln!("skipped: no {listen}");
                continue;
            };
            let ours = connect_interruptible(
                listener.local_addr().unwrap(),
                CONNECT_TIMEOUT,
                &AtomicBool::new(false),
            )
            .unwrap();
            let (theirs, _) = listener.accept().unwrap();
            for (side, stream) in [("Nightjar", ours), ("the PC", theirs)] {
                let size = Socket::from(stream).tcp_mss().unwrap();
                assert!(size <= most, "{side} sends {size} bytes at once ({listen})");
            }
        }
    }
}
