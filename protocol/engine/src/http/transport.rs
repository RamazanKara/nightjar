//! Blocking HTTP/1.1 over TCP, or over TLS with the client certificate and a pinned server
//! certificate, as NvHTTP.java configures OkHttp.

mod kept;
mod tls;
mod transfer;

pub(crate) use kept::{After, Kept, idle_time, learn};
#[doc(hidden)]
pub use tls::tls_config as pinned_tls_config;
pub(crate) use tls::{io_tls_error, tls_config, tls_config_observe_server_cert, tls_error};
use transfer::{CONTINUE_WAIT, ContinueBy, continue_elapsed};
#[cfg(test)]
use transfer::{PROGRESS_BYTES, Throttle, is_continue_elapsed, send_upload};
pub(crate) use transfer::{Upload, download, download_checked, download_optional, upload};

use super::Error;
use super::wire::{Reader, read_response_with_headers};
use rubylight_traverse::overlay::{self, Destination};
use rubylight_traverse::tunnel::{Protocol, local_end};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
#[cfg(not(target_arch = "wasm32"))]
use socket2::{SockRef, TcpKeepalive};
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv6Addr, Shutdown, SocketAddr, SocketAddrV6, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

static USER_AGENT: OnceLock<String> = OnceLock::new();

/// Every request's `User-Agent` is plain `Nightjar`, with no version: hosts and GitHub learn
/// nothing about which Nightjar version asked. `version` is accepted (and ignored) so existing
/// callers keep their shape. The first call wins.
pub fn set_app_version(version: &str) {
    let _ = USER_AGENT.set(user_agent_for(version));
}

/// Plain `Nightjar`, whatever version was offered: the version itself is never sent.
fn user_agent_for(_version: &str) -> String {
    "Nightjar".into()
}

pub(super) fn user_agent() -> &'static str {
    USER_AGENT.get().map_or("Nightjar", String::as_str)
}

#[derive(Clone, Debug)]
enum Route {
    Native,
    Bridge(Destination),
}

#[derive(Debug, Default)]
struct Routes {
    confirmed: Option<Route>,
    // A pairing or launch can span several connections. Keep even a
    // transient fallback fixed until the last overlapping operation ends.
    pinned: Option<Route>,
    pins: usize,
}

#[doc(hidden)]
pub struct RoutePin<'a>(&'a Mutex<Routes>);

impl Drop for RoutePin<'_> {
    fn drop(&mut self) {
        let mut routes = self.0.lock().unwrap();
        routes.pins -= 1;
        if routes.pins == 0 {
            routes.pinned = None;
        }
    }
}

/// A host address: an IP literal (IPv6 may carry a `%scope`, the number of an interface or, except
/// on Windows, its name) or a host name.
#[derive(Clone, Debug)]
#[doc(hidden)]
pub struct Host {
    /// Without brackets or scope.
    pub name: String,
    pub scope_id: u32,
    route: Arc<Mutex<Routes>>,
}

// Idle-connection settings are keyed by host, port and certificate.
// The last probe result is not part of the address.
impl PartialEq for Host {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name && self.scope_id == other.scope_id
    }
}

impl Eq for Host {}

impl Host {
    pub fn parse(address: &str) -> Result<Self, Error> {
        let mut text = address.trim();
        if let Some(inner) = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
            text = inner;
        }
        if text.is_empty() {
            return Err(Error::InvalidArgument("empty host address".into()));
        }
        let (name, scope) = match text.split_once('%') {
            Some((name, scope)) if name.contains(':') => (name, Some(scope)),
            _ => (text, None),
        };
        let scope_id = match scope {
            Some(scope) => scope
                .parse()
                .ok()
                .or_else(|| Some(crate::wol::scope_id_from_name(scope)).filter(|id| *id != 0))
                .ok_or_else(|| {
                    Error::InvalidArgument(format!("unsupported IPv6 scope: {scope}"))
                })?,
            None => 0,
        };
        // An IPv4-mapped IPv6 literal is used as plain IPv4.
        let name = match name.parse::<Ipv6Addr>() {
            Ok(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => v4.to_string(),
                None => v6.to_string(),
            },
            Err(_) => name.to_owned(),
        };
        Ok(Self {
            name,
            scope_id,
            route: Arc::default(),
        })
    }

    #[doc(hidden)]
    pub fn pin_route(&self) -> RoutePin<'_> {
        self.route.lock().unwrap().pins += 1;
        RoutePin(&self.route)
    }

    fn invalidate(&self, peer: &Destination) {
        let mut routes = self.route.lock().unwrap();
        if matches!(&routes.confirmed, Some(Route::Bridge(current)) if current == peer) {
            routes.confirmed = None;
        }
    }

    // A peer-map match alone includes system Tailscale and LAN namesakes.
    // Confirm the embedded bridge before sending any application data.
    fn select_route(
        &self,
        port: u16,
        budget: Duration,
    ) -> (Option<Destination>, Option<TcpStream>) {
        self.select_route_with(budget, |timeout| {
            overlay::tailscale_connect(&self.name, None, port, timeout)
        })
    }

    #[doc(hidden)]
    pub fn select_route_with(
        &self,
        budget: Duration,
        dial: impl FnOnce(Duration) -> std::io::Result<(Destination, TcpStream)>,
    ) -> (Option<Destination>, Option<TcpStream>) {
        let mut routes = self.route.lock().unwrap();
        let mut first = None;
        if routes.pinned.is_none() && routes.confirmed.is_none() {
            let timeout = budget.min(Duration::from_secs(2));
            let started = std::time::Instant::now();
            if let Ok((peer, mut tcp)) = dial(timeout) {
                // A sleeping PC, a slow relay or a profile still starting
                // must get another chance on the next poll.
                routes.confirmed =
                    match confirm_bridge(&mut tcp, timeout.saturating_sub(started.elapsed())) {
                        Ok(true) => {
                            first = Some(tcp);
                            Some(Route::Bridge(peer))
                        }
                        Ok(false) => Some(Route::Native),
                        Err(_) => None,
                    };
            }
        }
        let route = routes
            .pinned
            .as_ref()
            .or(routes.confirmed.as_ref())
            .cloned()
            .unwrap_or(Route::Native);
        if routes.pins != 0 {
            routes.pinned = Some(route.clone());
        }
        match route {
            Route::Native => (None, None),
            Route::Bridge(peer) => (Some(peer), first),
        }
    }

    #[doc(hidden)]
    pub fn launch_peer(&self, port: u16) -> Option<Destination> {
        self.select_route(port, super::LONG_CONNECT_TIMEOUT).0
    }

    /// The host as it appears in a URL or Host header.
    pub fn url_host(&self) -> String {
        if self.name.contains(':') {
            format!("[{}]", self.name)
        } else {
            self.name.clone()
        }
    }

    fn socket_addrs(&self, port: u16) -> Result<Vec<SocketAddr>, Error> {
        if let Ok(ip) = self.name.parse::<IpAddr>() {
            return Ok(vec![match ip {
                IpAddr::V6(v6) => SocketAddr::V6(SocketAddrV6::new(v6, port, 0, self.scope_id)),
                v4 => SocketAddr::new(v4, port),
            }]);
        }
        #[cfg(any(test, feature = "test-support"))]
        if self.name == "dual-stack.test" {
            return Ok(vec![
                SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(), port),
                SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), port),
            ]);
        }
        Ok((self.name.as_str(), port).to_socket_addrs()?.collect())
    }
}

fn confirm_bridge(tcp: &mut TcpStream, timeout: Duration) -> std::io::Result<bool> {
    let mut reply = [0; 5];
    tcp.set_write_timeout(Some(timeout))?;
    tcp.set_read_timeout(Some(timeout))?;
    tcp.write_all(&[0])?;
    tcp.read_exact(&mut reply)?;
    tcp.set_read_timeout(None)?;
    tcp.set_write_timeout(None)?;
    Ok(&reply == b"RLTS1")
}

/// Percent-encodes a query component.
#[doc(hidden)]
pub fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'*') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A random version 4 UUID, which NvHTTP adds to every request.
#[doc(hidden)]
pub fn random_uuid() -> String {
    let mut b = super::crypto::random::<16>();
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h = super::der::hex_encode(&b).to_ascii_lowercase();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

#[derive(Debug)]
#[doc(hidden)]
pub struct Response {
    pub status: u16,
    pub reason: String,
    pub content_type: Option<String>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .rev()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Copy, Debug)]
#[doc(hidden)]
pub struct Timeouts {
    pub connect: Duration,
    /// None: no read timeout, for requests that wait on the user or a launching game.
    pub read: Option<Duration>,
}

/// Open sockets, so another thread can abort requests (NvHTTP.cancelPendingRequests).
#[derive(Default)]
#[doc(hidden)]
pub struct Cancel {
    cancelled: AtomicBool,
    next: AtomicU64,
    sockets: Mutex<Vec<(u64, Arc<Abort>)>>,
}

/// Thread-safe handle for cancelling a [`crate::http::Client`]'s pending or future requests.
#[derive(Clone)]
pub struct HostClientCanceller(pub(super) Arc<Cancel>);

impl HostClientCanceller {
    /// Aborts any in-flight socket I/O and rejects later requests on the linked client.
    pub fn cancel(&self) {
        self.0.cancel();
    }

    /// Signal a short-lived worker to stop without blocking on socket
    /// shutdown. Outstanding I/O keeps its deadline. Use [`Self::cancel`]
    /// when the caller must interrupt a blocking read.
    pub fn cancel_nowait(&self) {
        self.0.cancelled.store(true, Ordering::SeqCst);
    }

    /// Whether [`Self::cancel`], [`Self::cancel_nowait`] or [`crate::http::Client::cancel_pending_requests`] was triggered.
    pub fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

impl Cancel {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let sockets: Vec<_> = self.sockets.lock().unwrap().drain(..).collect();
        for (_, socket) in sockets {
            socket.abort();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub(super) fn register(&self, socket: &Arc<Abort>) -> Result<u64, Error> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.sockets.lock().unwrap().push((id, socket.clone()));
        if self.is_cancelled() {
            socket.abort();
            self.unregister(id);
            return Err(Error::Cancelled);
        }
        Ok(id)
    }

    pub(super) fn unregister(&self, id: u64) {
        self.sockets.lock().unwrap().retain(|(i, _)| *i != id);
    }
}

/// A connection's socket as its cancels hold it. The abort is sticky: every read and write
/// through [`DeadlineSocket`] checks it before it starts, so none begins blocking after a cancel.
#[doc(hidden)]
pub struct Abort {
    socket: TcpStream,
    aborted: AtomicBool,
    /// While a read or write may block on the socket.
    busy: AtomicBool,
}

/// The most [`Abort::abort`] waits for a call it aborted to come back.
#[cfg(windows)]
const ABORT_WAIT: Duration = Duration::from_secs(1);

impl Abort {
    #[doc(hidden)]
    pub fn new(socket: &TcpStream) -> Result<Arc<Self>, Error> {
        Ok(Arc::new(Self {
            socket: socket.try_clone()?,
            aborted: AtomicBool::new(false),
            busy: AtomicBool::new(false),
        }))
    }

    /// Shuts the socket, so any later call fails at once, and aborts the call in progress. A
    /// call that passed its check just before the abort may reach the socket only after
    /// `CancelIoEx` ran; it is aborted again until it returns.
    #[doc(hidden)]
    pub fn abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
        let _ = self.socket.shutdown(Shutdown::Both);
        #[cfg(windows)]
        {
            let until = std::time::Instant::now() + ABORT_WAIT;
            loop {
                abort_blocked_io(&self.socket);
                if !self.busy.load(Ordering::SeqCst) || std::time::Instant::now() >= until {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// Runs `call` on the socket unless it was aborted; `abort` sees it as busy meanwhile.
    #[doc(hidden)]
    pub fn guard<T>(&self, call: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
        self.busy.store(true, Ordering::SeqCst);
        let result = if self.aborted.load(Ordering::SeqCst) {
            Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "the request was cancelled",
            ))
        } else {
            call()
        };
        self.busy.store(false, Ordering::SeqCst);
        result
    }
}

/// Windows does not wake a read or write blocked on a socket that was shut down until the peer
/// answers, which a stalled host never does; this aborts it at once, through any handle of the
/// socket.
#[cfg(windows)]
pub(super) fn abort_blocked_io(socket: &TcpStream) {
    use std::os::windows::io::AsRawSocket;
    unsafe extern "system" {
        fn CancelIoEx(file: *mut std::ffi::c_void, overlapped: *mut std::ffi::c_void) -> i32;
    }
    // SAFETY: `socket` keeps the handle open; a null OVERLAPPED cancels all of its I/O.
    unsafe {
        CancelIoEx(
            socket.as_raw_socket() as *mut std::ffi::c_void,
            std::ptr::null_mut(),
        );
    }
}

#[doc(hidden)]
pub struct Request<'a> {
    pub host: &'a Host,
    pub port: u16,
    /// Path and query, without the leading slash.
    pub target: &'a str,
    pub tls: Option<Arc<ClientConfig>>,
    pub timeouts: Timeouts,
    pub body_limit: usize,
}

#[doc(hidden)]
pub fn get(request: &Request<'_>, cancel: &Cancel) -> Result<Response, Error> {
    send(request, cancel, None)
}

/// A GET whose answer may take as long as it needs, with or without a stated length: only a
/// stall of the read timeout ends it. A host may pace a large clipboard image for minutes.
/// `transfer` ends only this one, at once.
#[doc(hidden)]
pub fn get_while_moving(
    request: &Request<'_>,
    cancel: &Cancel,
    transfer: &Cancel,
) -> Result<Response, Error> {
    connection(
        request,
        &[cancel, transfer],
        Deadline::idle(request),
        Some(write_timeout(request)),
        &request_head(request, None),
        None,
        |stream, _| {
            stream.flush().map_err(io_tls_error)?;
            read_response_with_headers(stream, request.body_limit, &mut |_, _| Ok(()))
        },
    )
}

/// A POST body and its media type.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct Body<'a> {
    pub bytes: &'a [u8],
    pub content_type: &'static str,
}

impl<'a> Body<'a> {
    /// The clipboard and the other classic actions send plain text.
    pub fn text(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            content_type: "text/plain; charset=utf-8",
        }
    }

    /// The native API.
    pub fn json(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            content_type: "application/json",
        }
    }

    /// A POST without a body or a media type, `Content-Length: 0`: the sleep route refuses
    /// anything else.
    pub fn empty() -> Self {
        Self {
            bytes: &[],
            content_type: "",
        }
    }
}

#[doc(hidden)]
pub fn send(
    request: &Request<'_>,
    cancel: &Cancel,
    body: Option<Body<'_>>,
) -> Result<Response, Error> {
    send_inner(
        None,
        request,
        cancel,
        &[],
        body,
        None,
        &mut |_, _, _| Ok(()),
    )
}

#[doc(hidden)]
pub fn send_request(
    method: &str,
    request: &Request<'_>,
    cancel: &Cancel,
    extra_headers: &[(&str, &str)],
    body: Option<Body<'_>>,
) -> Result<Response, Error> {
    send_inner(
        Some(method),
        request,
        cancel,
        extra_headers,
        body,
        None,
        &mut |_, _, _| Ok(()),
    )
}

/// Wraps `&mut TcpStream` during certificate probing so every read/write is guarded by `Abort`
/// (enabling prompt Windows `CancelIoEx` wakeup) and bounded by a single overall handshake
/// deadline rather than resetting per-syscall timeouts on slow-loris 1-byte trickles.
struct ProbeSocket<'a> {
    tcp: &'a mut TcpStream,
    abort: &'a Abort,
    cancel: &'a Cancel,
    deadline: std::time::Instant,
}

impl ProbeSocket<'_> {
    fn prepare(&mut self) -> std::io::Result<()> {
        if self.cancel.is_cancelled() {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "the request was cancelled",
            ));
        }
        let Some(remaining) = self
            .deadline
            .checked_duration_since(std::time::Instant::now())
        else {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "TLS certificate probe timed out",
            ));
        };
        if remaining.is_zero() {
            return Err(std::io::Error::new(
                ErrorKind::TimedOut,
                "TLS certificate probe timed out",
            ));
        }
        let _ = self.tcp.set_read_timeout(Some(remaining));
        let _ = self.tcp.set_write_timeout(Some(remaining));
        Ok(())
    }
}

impl Read for ProbeSocket<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.prepare()?;
        let tcp = &mut *self.tcp;
        self.abort.guard(|| tcp.read(buf))
    }
}

impl Write for ProbeSocket<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.prepare()?;
        let tcp = &mut *self.tcp;
        self.abort.guard(|| tcp.write(buf))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.prepare()?;
        let tcp = &mut *self.tcp;
        self.abort.guard(|| tcp.flush())
    }
}

/// Performs a TLS handshake against `host:port` to observe the peer server certificate DER
/// (verifying `expected_fingerprint` if supplied), returning it for SPAKE2 binding and pinning.
#[doc(hidden)]
pub fn probe_server_certificate(
    host: &Host,
    port: u16,
    expected_fingerprint: Option<[u8; 32]>,
    client_certificate: &[u8],
    client_key_pkcs8: &[u8],
    timeout: Duration,
    cancel: &Cancel,
) -> Result<Vec<u8>, Error> {
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    let deadline = std::time::Instant::now() + timeout;
    let (tls, observed) =
        tls_config_observe_server_cert(expected_fingerprint, client_certificate, client_key_pkcs8)?;
    let mut tcp = connect_with_cancels(host, port, timeout, None, &[cancel])?;
    let abort = Abort::new(&tcp)?;
    let id = cancel.register(&abort)?;
    let server_name = ServerName::try_from("moonlight").expect("static server name");
    let result = (|| -> Result<Vec<u8>, Error> {
        let mut conn = ClientConnection::new(tls, server_name).map_err(tls_error)?;
        let mut socket = ProbeSocket {
            tcp: &mut tcp,
            abort: &abort,
            cancel,
            deadline,
        };
        while conn.is_handshaking() {
            conn.complete_io(&mut socket).map_err(io_tls_error)?;
        }
        observed
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| Error::Tls("server presented no certificate".into()))
    })();
    cancel.unregister(id);
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    result
}

type HeaderHook<'a> = dyn FnMut(u16, &[(String, String)], SocketAddr) -> Result<(), Error> + 'a;

#[doc(hidden)]
pub fn probe(
    request: &Request<'_>,
    cancel: &Cancel,
    timeout: Duration,
    headers: &mut HeaderHook<'_>,
) -> Result<Response, Error> {
    send_inner(None, request, cancel, &[], None, Some(timeout), headers)
}

/// Hands the body over as it arrives, with or without a stated length. `timeout` bounds the
/// whole answer; without one it fails only once nothing moved for the read timeout.
#[doc(hidden)]
pub fn probe_stream(
    request: &Request<'_>,
    cancel: &Cancel,
    timeout: Option<Duration>,
    headers: &mut HeaderHook<'_>,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), Error>,
) -> Result<u64, Error> {
    let deadline = timeout.map_or_else(
        || Deadline::idle(request),
        |timeout| Deadline::At(std::time::Instant::now() + timeout),
    );
    let head_str = request_head(request, None);
    let too_large = || {
        Error::Malformed(format!(
            "host response exceeds the {} byte limit",
            request.body_limit
        ))
    };
    connection(
        request,
        &[cancel],
        deadline,
        Some(write_timeout(request)),
        &head_str,
        None,
        |stream, peer| {
            stream.flush().map_err(io_tls_error)?;
            let mut reader = Reader {
                stream,
                buffer: Vec::new(),
                eof: false,
            };
            let head = super::wire::read_final_head(&mut reader)?;
            headers(head.status, &head.headers, peer)?;
            let mut total = 0usize;
            if head
                .header("Transfer-Encoding")
                .is_some_and(|t| t.eq_ignore_ascii_case("chunked"))
            {
                loop {
                    let line = reader.line()?;
                    let size_text = line.split(';').next().unwrap_or_default().trim();
                    let mut left = size_text
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit())
                        .then(|| usize::from_str_radix(size_text, 16).ok())
                        .flatten()
                        .ok_or_else(|| Error::Malformed("invalid chunk size".into()))?;
                    if left == 0 {
                        break;
                    }
                    if left > request.body_limit.saturating_sub(total) {
                        return Err(too_large());
                    }
                    while left > 0 {
                        if reader.buffer.is_empty() && !reader.fill()? {
                            return Err(Error::Malformed(
                                "connection closed before the HTTP body ended".into(),
                            ));
                        }
                        let take = left.min(reader.buffer.len());
                        on_chunk(&reader.buffer[..take])?;
                        reader.buffer.drain(..take);
                        total += take;
                        left -= take;
                    }
                    if !reader.line()?.is_empty() {
                        return Err(Error::Malformed("invalid chunk terminator".into()));
                    }
                }
            } else if let Some(len) = head.content_length()? {
                let len = usize::try_from(len)
                    .ok()
                    .filter(|l| *l <= request.body_limit)
                    .ok_or_else(too_large)?;
                while total < len {
                    if reader.buffer.is_empty() && !reader.fill()? {
                        return Err(Error::Malformed(
                            "connection closed before the HTTP body ended".into(),
                        ));
                    }
                    let take = (len - total).min(reader.buffer.len());
                    on_chunk(&reader.buffer[..take])?;
                    reader.buffer.drain(..take);
                    total += take;
                }
            } else {
                loop {
                    if !reader.buffer.is_empty() {
                        let take = reader.buffer.len();
                        if take > request.body_limit.saturating_sub(total) {
                            return Err(too_large());
                        }
                        let chunk = std::mem::take(&mut reader.buffer);
                        on_chunk(&chunk)?;
                        total += take;
                    }
                    if !reader.fill()? {
                        break;
                    }
                }
            }
            Ok(total as u64)
        },
    )
}

pub(super) fn send_inner(
    method: Option<&str>,
    request: &Request<'_>,
    cancel: &Cancel,
    extra_headers: &[(&str, &str)],
    body: Option<Body<'_>>,
    timeout: Option<Duration>,
    headers: &mut HeaderHook<'_>,
) -> Result<Response, Error> {
    let deadline = timeout
        .or_else(|| {
            request
                .timeouts
                .read
                .map(|read| request.timeouts.connect.saturating_add(read))
        })
        .map_or(Deadline::None, |limit| {
            Deadline::At(std::time::Instant::now() + limit)
        });
    let head = head_with_headers(
        method.unwrap_or(if body.is_some() { "POST" } else { "GET" }),
        request,
        extra_headers,
        body.map(|b| (b.content_type, b.bytes.len() as u64)),
    )?;
    connection(
        request,
        &[cancel],
        deadline,
        Some(write_timeout(request)),
        &head,
        None,
        |stream, peer| {
            if let Some(body) = body {
                stream.write_all(body.bytes).map_err(io_tls_error)?;
            }
            stream.flush().map_err(io_tls_error)?;
            read_response_with_headers(stream, request.body_limit, &mut |status,
                                                                         fields: &[(
                String,
                String,
            )]| {
                headers(status, fields, peer)
            })
        },
    )
}

/// How long one write may block on the buffered requests.
pub(super) fn write_timeout(request: &Request<'_>) -> Duration {
    request.timeouts.connect.max(Duration::from_secs(5))
}

/// A connected stream, plain or TLS.
trait Stream: Read + Write {}

impl<T: Read + Write> Stream for T {}

/// How long a request may take, beyond the timeout of each call.
#[derive(Clone, Copy)]
enum Deadline {
    None,
    /// The whole request, connecting included, ends by then.
    At(std::time::Instant),
    /// A transfer fails once nothing moved for this long, whichever calls waited.
    Idle(Duration),
}

impl Deadline {
    /// The read timeout, as the most a transfer may stall.
    fn idle(request: &Request<'_>) -> Self {
        request.timeouts.read.map_or(Deadline::None, Deadline::Idle)
    }
}

/// Connects, sends `head` and hands the stream to `exchange`, which writes any body and reads
/// the answer; any of `cancels` can abort it from another thread. Whatever fails once one is
/// set (a reset, or a body cut short by the shutdown) is `Error::Cancelled`.
fn connection<T>(
    request: &Request<'_>,
    cancels: &[&Cancel],
    deadline: Deadline,
    write_timeout: Option<Duration>,
    head: &str,
    continue_by: Option<&ContinueBy>,
    exchange: impl FnOnce(&mut dyn Stream, SocketAddr) -> Result<T, Error>,
) -> Result<T, Error> {
    let cancelled = || cancels.iter().any(|cancel| cancel.is_cancelled());
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let connect_by = match deadline {
        Deadline::At(at) => Some(at),
        _ => None,
    };
    let result = connect_with_cancels(
        request.host,
        request.port,
        request.timeouts.connect,
        connect_by,
        cancels,
    )
    .and_then(|tcp| {
        let abort = Abort::new(&tcp)?;
        abortable(&abort.clone(), cancels, || {
            let (mut stream, peer) = open(
                request,
                tcp,
                abort,
                deadline,
                write_timeout,
                head,
                continue_by,
            )?;
            exchange(&mut *stream, peer)
        })
    });
    match result {
        Err(_) if cancelled() => Err(Error::Cancelled),
        other => other,
    }
}

/// Runs `call` on a connection that any of `cancels` can end from another thread meanwhile.
fn abortable<T>(
    abort: &Arc<Abort>,
    cancels: &[&Cancel],
    call: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let mut ids = Vec::with_capacity(cancels.len());
    let result = cancels
        .iter()
        .try_for_each(|cancel| cancel.register(abort).map(|id| ids.push(id)))
        .and_then(|()| call());
    for (cancel, id) in cancels.iter().zip(ids) {
        cancel.unregister(id);
    }
    result
}

#[doc(hidden)]
pub fn connect(
    host: &Host,
    port: u16,
    timeout: Duration,
    deadline: Option<std::time::Instant>,
) -> Result<TcpStream, Error> {
    connect_with_cancels(host, port, timeout, deadline, &[])
}

#[doc(hidden)]
pub fn connect_with_cancels(
    host: &Host,
    port: u16,
    timeout: Duration,
    deadline: Option<std::time::Instant>,
    cancels: &[&Cancel],
) -> Result<TcpStream, Error> {
    if cancels.iter().any(|c| c.is_cancelled()) {
        return Err(Error::Cancelled);
    }
    let budget = deadline.map_or(timeout, |d| {
        timeout.min(d.saturating_duration_since(std::time::Instant::now()))
    });
    let (peer, first) = host.select_route(port, budget);
    if cancels.iter().any(|c| c.is_cancelled()) {
        return Err(Error::Cancelled);
    }
    if let Some(peer) = peer {
        let result = first.map_or_else(
            || {
                overlay::tailscale_connect(&host.name, Some(&peer), port, budget)
                    .map(|(_, tcp)| tcp)
            },
            Ok,
        );
        if result.is_err() {
            host.invalidate(&peer);
        }
        if cancels.iter().any(|c| c.is_cancelled()) {
            return Err(Error::Cancelled);
        }
        return result.map_err(Error::Io);
    }
    let mut addresses = host.socket_addrs(port)?;
    for address in &mut addresses {
        *address = local_end(*address, Protocol::Tcp);
    }
    if addresses.len() > 1 {
        connect_happy_eyeballs(&addresses, timeout, deadline, cancels)
    } else {
        connect_in_turn(&addresses, timeout, deadline, cancels)
    }
}

fn connect_in_turn(
    addresses: &[SocketAddr],
    timeout: Duration,
    deadline: Option<std::time::Instant>,
    cancels: &[&Cancel],
) -> Result<TcpStream, Error> {
    connect_each_with(addresses, timeout, deadline, cancels, |address, budget| {
        connect_timeout_cancellable(address, budget, cancels)
    })
}

/// Non-blocking TCP connect that checks `cancels` every ~15 ms so cancelling a poll or request
/// never blocks for the full connect timeout on a silent/blackholed address.
#[cfg(not(target_arch = "wasm32"))]
fn connect_timeout_cancellable(
    address: &SocketAddr,
    timeout: Duration,
    cancels: &[&Cancel],
) -> std::io::Result<TcpStream> {
    use socket2::{Domain, Protocol, SockAddr, Socket, Type};
    let is_cancelled = || cancels.iter().any(|cancel| cancel.is_cancelled());
    if is_cancelled() {
        return Err(std::io::Error::new(ErrorKind::Interrupted, "cancelled"));
    }
    let socket = Socket::new(
        Domain::for_address(*address),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    socket.set_nonblocking(true)?;
    match socket.connect(&SockAddr::from(*address)) {
        Ok(()) => {}
        Err(err) if is_connect_in_progress(&err) => {
            let deadline = std::time::Instant::now() + timeout;
            loop {
                if is_cancelled() {
                    return Err(std::io::Error::new(ErrorKind::Interrupted, "cancelled"));
                }
                let Some(remaining) = deadline
                    .checked_duration_since(std::time::Instant::now())
                    .filter(|left| !left.is_zero())
                else {
                    return Err(ErrorKind::TimedOut.into());
                };
                match poll_connect_ready(&socket, remaining.min(Duration::from_millis(15)))? {
                    ConnectPoll::Pending => continue,
                    ConnectPoll::Ready => {
                        if let Some(err) = socket.take_error()? {
                            return Err(err);
                        }
                        break;
                    }
                    ConnectPoll::Failed => {
                        return Err(socket
                            .take_error()?
                            .unwrap_or_else(|| ErrorKind::ConnectionRefused.into()));
                    }
                }
            }
        }
        Err(err) => return Err(err),
    }
    if is_cancelled() {
        return Err(std::io::Error::new(ErrorKind::Interrupted, "cancelled"));
    }
    socket.set_nonblocking(false)?;
    Ok(socket.into())
}

#[cfg(not(target_arch = "wasm32"))]
enum ConnectPoll {
    Pending,
    Ready,
    Failed,
}

#[cfg(not(target_arch = "wasm32"))]
fn is_connect_in_progress(err: &std::io::Error) -> bool {
    if err.kind() == ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Networking::WinSock::{WSAEINPROGRESS, WSAEWOULDBLOCK};
        matches!(err.raw_os_error(), Some(code) if code == WSAEWOULDBLOCK || code == WSAEINPROGRESS)
    }
    // POSIX/Unix (Linux, Android, macOS, iOS): non-blocking TCP connect returns EINPROGRESS.
    #[cfg(unix)]
    {
        err.raw_os_error() == Some(libc::EINPROGRESS)
    }
    // Non-Windows, non-Unix targets rely solely on ErrorKind::WouldBlock above.
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

#[cfg(windows)]
fn poll_connect_ready(socket: &socket2::Socket, timeout: Duration) -> std::io::Result<ConnectPoll> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{FD_SET, SOCKET_ERROR, TIMEVAL, select};
    let raw = socket.as_raw_socket() as usize;
    let mut write_set = FD_SET {
        fd_count: 1,
        fd_array: [0; 64],
    };
    write_set.fd_array[0] = raw;
    let mut except_set = write_set;
    let tv = TIMEVAL {
        tv_sec: timeout.as_secs().min(i32::MAX as u64) as i32,
        tv_usec: timeout.subsec_micros() as i32,
    };
    // SAFETY: `write_set`, `except_set` and `tv` are valid locals; `socket` stays open.
    let rc = unsafe {
        select(
            0,
            std::ptr::null_mut(),
            &mut write_set,
            &mut except_set,
            &tv,
        )
    };
    if rc == SOCKET_ERROR {
        Err(std::io::Error::last_os_error())
    } else if rc == 0 {
        Ok(ConnectPoll::Pending)
    } else if except_set.fd_count > 0 {
        Ok(ConnectPoll::Failed)
    } else {
        Ok(ConnectPoll::Ready)
    }
}

// POSIX/Unix (Linux, Android, macOS, iOS): poll(POLLOUT) waits for non-blocking TCP connect.
#[cfg(unix)]
fn poll_connect_ready(socket: &socket2::Socket, timeout: Duration) -> std::io::Result<ConnectPoll> {
    use std::os::unix::io::AsRawFd;
    let mut pfd = libc::pollfd {
        fd: socket.as_raw_fd(),
        events: libc::POLLOUT,
        revents: 0,
    };
    let ms = timeout.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
    // SAFETY: `pfd` points to one valid entry and `socket` remains open during the call.
    let rc = unsafe { libc::poll(&mut pfd, 1, ms) };
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        if err.kind() == ErrorKind::Interrupted {
            Ok(ConnectPoll::Pending)
        } else {
            Err(err)
        }
    } else if rc == 0 {
        Ok(ConnectPoll::Pending)
    } else if pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
        Ok(ConnectPoll::Failed)
    } else {
        Ok(ConnectPoll::Ready)
    }
}

// Other platforms without WinSock select or POSIX poll fall back to sleeping before retry.
#[cfg(not(any(windows, unix, target_arch = "wasm32")))]
fn poll_connect_ready(
    _socket: &socket2::Socket,
    timeout: Duration,
) -> std::io::Result<ConnectPoll> {
    std::thread::sleep(timeout);
    Ok(ConnectPoll::Ready)
}

#[cfg(target_arch = "wasm32")]
fn connect_timeout_cancellable(
    _address: &SocketAddr,
    _timeout: Duration,
    _cancels: &[&Cancel],
) -> std::io::Result<TcpStream> {
    Err(std::io::Error::new(
        ErrorKind::Unsupported,
        "OS sockets are unavailable on wasm32",
    ))
}

/// Server name for rustls: uses `host.name` when it is a valid DNS name or IP literal, and
/// falls back to the connected `peer.ip()` for LAN/NetBIOS names (such as `GAMING_PC`) that
/// rustls rejects as DNS names. Certificate identity is always enforced by the pinned cert.
pub(super) fn tls_server_name(host: &Host, peer: SocketAddr) -> ServerName<'static> {
    ServerName::try_from(host.name.clone()).unwrap_or_else(|_| ServerName::from(peer.ip()))
}

/// Delay before starting the next address in Happy Eyeballs (RFC 8305 §5, matching
/// `session::net::PREFERENCE_WAIT`).
const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(250);

/// Orders resolved addresses per RFC 8305 §4, alternating address families starting with the
/// resolver's first address so a blackholed family falls back after one stagger interval.
fn interleave_address_families(addresses: &[SocketAddr]) -> Vec<SocketAddr> {
    let Some(first) = addresses.first() else {
        return Vec::new();
    };
    let first_is_v6 = first.is_ipv6();
    let mut primary = addresses
        .iter()
        .copied()
        .filter(|a| a.is_ipv6() == first_is_v6);
    let mut secondary = addresses
        .iter()
        .copied()
        .filter(|a| a.is_ipv6() != first_is_v6);
    let mut out = Vec::with_capacity(addresses.len());
    loop {
        let a = primary.next();
        let b = secondary.next();
        if let Some(addr) = a {
            out.push(addr);
        }
        if let Some(addr) = b {
            out.push(addr);
        }
        if a.is_none() && b.is_none() {
            break;
        }
    }
    out
}

fn connect_happy_eyeballs(
    addresses: &[SocketAddr],
    timeout: Duration,
    deadline: Option<std::time::Instant>,
    cancels: &[&Cancel],
) -> Result<TcpStream, Error> {
    connect_happy_eyeballs_with(
        addresses,
        timeout,
        deadline,
        cancels,
        HAPPY_EYEBALLS_DELAY,
        |address, budget, race_cancel| {
            connect_timeout_cancellable(&address, budget, &[race_cancel])
        },
    )
}

/// Staggered Happy Eyeballs connect: launches the preferred address immediately, falls back
/// immediately on fast failure or after `stagger` on a stalled/blackholed address, and cancels
/// all losing attempts as soon as the first connection succeeds.
fn connect_happy_eyeballs_with<S, F>(
    addresses: &[SocketAddr],
    timeout: Duration,
    deadline: Option<std::time::Instant>,
    cancels: &[&Cancel],
    stagger: Duration,
    attempt: F,
) -> Result<S, Error>
where
    S: Send + 'static,
    F: Fn(SocketAddr, Duration, &Cancel) -> std::io::Result<S> + Clone + Send + 'static,
{
    let ordered = interleave_address_families(addresses);
    let is_cancelled = || cancels.iter().any(|cancel| cancel.is_cancelled());
    if is_cancelled() {
        return Err(Error::Cancelled);
    }
    if ordered.is_empty() {
        return Err(Error::Io(ErrorKind::NotFound.into()));
    }
    let race_cancel = Arc::new(Cancel::default());
    let (tx, rx) = std::sync::mpsc::channel::<std::io::Result<S>>();
    let mut tx = Some(tx);
    let mut next_idx = 0usize;
    let mut in_flight = 0usize;
    let mut next_launch = Some(std::time::Instant::now());
    let mut last: Option<std::io::Error> = None;
    loop {
        if is_cancelled() {
            race_cancel.cancel();
            return Err(Error::Cancelled);
        }
        let now = std::time::Instant::now();
        if let Some(dl) = deadline
            && now >= dl
        {
            race_cancel.cancel();
            return Err(Error::Io(ErrorKind::TimedOut.into()));
        }
        if next_idx < ordered.len() && (in_flight == 0 || next_launch.is_some_and(|at| now >= at)) {
            let budget = match deadline {
                None => timeout,
                Some(dl) => match dl
                    .checked_duration_since(now)
                    .filter(|left| !left.is_zero())
                {
                    Some(left) => timeout.min(left),
                    None => {
                        race_cancel.cancel();
                        return Err(Error::Io(ErrorKind::TimedOut.into()));
                    }
                },
            };
            let addr = ordered[next_idx];
            next_idx += 1;
            next_launch = (next_idx < ordered.len()).then(|| now + stagger);
            let tx_worker = if next_idx >= ordered.len() {
                tx.take().expect("last worker takes final sender")
            } else {
                tx.as_ref()
                    .expect("sender alive while addresses remain")
                    .clone()
            };
            let attempt_worker = attempt.clone();
            let worker_cancel = Arc::clone(&race_cancel);
            match std::thread::Builder::new()
                .name(format!("http-connect-{next_idx}"))
                .spawn(move || {
                    let res = attempt_worker(addr, budget, &worker_cancel);
                    let _ = tx_worker.send(res);
                }) {
                Ok(_) => in_flight += 1,
                Err(err) => last = Some(err),
            }
            continue;
        }
        if in_flight == 0 && next_idx >= ordered.len() {
            return Err(Error::Io(
                last.unwrap_or_else(|| ErrorKind::NotFound.into()),
            ));
        }
        let mut wait = Duration::from_millis(15);
        if let Some(at) = next_launch {
            wait = wait.min(at.saturating_duration_since(now));
        }
        if let Some(dl) = deadline {
            wait = wait.min(dl.saturating_duration_since(now));
        }
        match rx.recv_timeout(wait) {
            Ok(Ok(stream)) => {
                race_cancel.cancel();
                if is_cancelled() {
                    return Err(Error::Cancelled);
                }
                return Ok(stream);
            }
            Ok(Err(err)) => {
                in_flight = in_flight.saturating_sub(1);
                last = Some(err);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                in_flight = 0;
                if next_idx >= ordered.len() {
                    return Err(Error::Io(
                        last.unwrap_or_else(|| ErrorKind::NotFound.into()),
                    ));
                }
            }
        }
    }
}

/// Tries the addresses in turn, each for `timeout` but never past `deadline`; a deadline that
/// runs out before an address answers fails with `TimedOut`.
#[cfg(test)]
fn connect_each<S>(
    addresses: &[SocketAddr],
    timeout: Duration,
    deadline: Option<std::time::Instant>,
    attempt: impl FnMut(&SocketAddr, Duration) -> std::io::Result<S>,
) -> Result<S, Error> {
    connect_each_with(addresses, timeout, deadline, &[], attempt)
}

fn connect_each_with<S>(
    addresses: &[SocketAddr],
    timeout: Duration,
    deadline: Option<std::time::Instant>,
    cancels: &[&Cancel],
    mut attempt: impl FnMut(&SocketAddr, Duration) -> std::io::Result<S>,
) -> Result<S, Error> {
    let mut last = None;
    for address in addresses {
        if cancels.iter().any(|cancel| cancel.is_cancelled()) {
            return Err(Error::Cancelled);
        }
        let budget = match deadline {
            None => timeout,
            Some(deadline) => match deadline
                .checked_duration_since(std::time::Instant::now())
                .filter(|left| !left.is_zero())
            {
                Some(left) => timeout.min(left),
                None => return Err(Error::Io(ErrorKind::TimedOut.into())),
            },
        };
        match attempt(address, budget) {
            Ok(stream) => return Ok(stream),
            Err(_) if cancels.iter().any(|cancel| cancel.is_cancelled()) => {
                return Err(Error::Cancelled);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(Error::Io(
        last.unwrap_or_else(|| ErrorKind::NotFound.into()),
    ))
}

/// For a request that waits as long as the host needs, for a PIN to be typed or a game to close:
/// has the system ask a silent host whether it is still there. Its network stack answers however
/// long the host itself takes. One that slept, crashed or lost its network never closes the
/// connection, and the read would wait for ever: it now fails after about two minutes.
fn notice_a_vanished_host(tcp: &TcpStream) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let keepalive = TcpKeepalive::new()
            .with_time(Duration::from_secs(30))
            .with_interval(Duration::from_secs(10));
        let _ = SockRef::from(tcp).set_tcp_keepalive(&keepalive);
    }
    #[cfg(target_arch = "wasm32")]
    let _ = tcp;
}

/// Sets the timeouts, completes any TLS handshake, writes `head` and arms `continue_by`.
fn open(
    request: &Request<'_>,
    tcp: TcpStream,
    abort: Arc<Abort>,
    deadline: Deadline,
    write_timeout: Option<Duration>,
    head: &str,
    continue_by: Option<&ContinueBy>,
) -> Result<(Box<dyn Stream>, SocketAddr), Error> {
    let (tcp, peer) = socket(request, tcp, abort, deadline, write_timeout, continue_by)?;
    let mut stream: Box<dyn Stream> = match &request.tls {
        None => Box::new(tcp),
        Some(config) => Box::new(handshake(config, request.host, peer, tcp)?),
    };
    stream.write_all(head.as_bytes()).map_err(io_tls_error)?;
    if let Some(continue_by) = continue_by {
        continue_by.set(Some(std::time::Instant::now() + CONTINUE_WAIT));
    }
    Ok((stream, peer))
}

type TlsStream = StreamOwned<ClientConnection, DeadlineSocket>;

/// A connected socket with the request's timeouts, and the host's address.
fn socket(
    request: &Request<'_>,
    tcp: TcpStream,
    abort: Arc<Abort>,
    deadline: Deadline,
    write_timeout: Option<Duration>,
    continue_by: Option<&ContinueBy>,
) -> Result<(DeadlineSocket, SocketAddr), Error> {
    let peer = tcp.peer_addr()?;
    tcp.set_read_timeout(request.timeouts.read)?;
    tcp.set_write_timeout(write_timeout)?;
    tcp.set_nodelay(true)?;
    if request.timeouts.read.is_none() {
        notice_a_vanished_host(&tcp);
    }
    let (deadline, idle) = match deadline {
        Deadline::None => (None, None),
        Deadline::At(at) => (Some(at), None),
        Deadline::Idle(idle) => (Some(std::time::Instant::now() + idle), Some(idle)),
    };
    let tcp = DeadlineSocket {
        socket: tcp,
        abort,
        deadline,
        idle,
        read_timeout: request.timeouts.read,
        write_timeout,
        continue_by: continue_by.cloned(),
        capped: false,
        launch_response: false,
    };
    Ok((tcp, peer))
}

fn handshake(
    config: &Arc<ClientConfig>,
    host: &Host,
    peer: SocketAddr,
    tcp: DeadlineSocket,
) -> Result<TlsStream, Error> {
    let name = tls_server_name(host, peer);
    let connection = ClientConnection::new(config.clone(), name).map_err(tls_error)?;
    let mut stream = StreamOwned::new(connection, tcp);
    while stream.conn.is_handshaking() {
        stream
            .conn
            .complete_io(&mut stream.sock)
            .map_err(io_tls_error)?;
    }
    Ok(stream)
}

fn request_head(request: &Request<'_>, body: Option<Body<'_>>) -> String {
    head(
        request,
        body.map(|body| (body.content_type, body.bytes.len() as u64)),
    )
}

/// A GET, or a POST of `(media type, length)`.
fn head(request: &Request<'_>, body: Option<(&str, u64)>) -> String {
    head_with(if body.is_some() { "POST" } else { "GET" }, request, body)
}

fn head_with(method: &str, request: &Request<'_>, body: Option<(&str, u64)>) -> String {
    head_with_headers(method, request, &[], body).expect("standard request headers contain no CRLF")
}

fn head_with_headers(
    method: &str,
    request: &Request<'_>,
    extra_headers: &[(&str, &str)],
    body: Option<(&str, u64)>,
) -> Result<String, Error> {
    head_on("close", method, request, extra_headers, body)
}

/// [`head_with_headers`] with its `Connection` field.
fn head_on(
    connection: &str,
    method: &str,
    request: &Request<'_>,
    extra_headers: &[(&str, &str)],
    body: Option<(&str, u64)>,
) -> Result<String, Error> {
    let mut head = format!(
        "{method} /{} HTTP/1.1\r\nHost: {}:{}\r\nConnection: {connection}\r\nUser-Agent: {}\r\n",
        request.target,
        request.host.url_host(),
        request.port,
        user_agent()
    );
    for (name, value) in extra_headers {
        if name.contains(['\r', '\n', ':']) || value.contains(['\r', '\n']) {
            return Err(Error::InvalidArgument(format!("invalid header {name}")));
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if let Some((content_type, length)) = body {
        if !content_type.is_empty() {
            head.push_str(&format!("Content-Type: {content_type}\r\n"));
        }
        head.push_str(&format!("Content-Length: {length}\r\n"));
    }
    head.push_str("\r\n");
    Ok(head)
}

struct DeadlineSocket {
    socket: TcpStream,
    /// Every read and write goes through it, so a cancel ends them all.
    abort: Arc<Abort>,
    deadline: Option<std::time::Instant>,
    /// Moves `deadline` this far ahead after every byte.
    idle: Option<Duration>,
    read_timeout: Option<Duration>,
    write_timeout: Option<Duration>,
    /// While armed, reads end by then with [`ContinueElapsed`].
    continue_by: Option<ContinueBy>,
    /// Whether the last read had its timeout cut short by `continue_by`.
    capped: bool,
    launch_response: bool,
}

impl DeadlineSocket {
    /// Takes the timeouts of the next request on a kept connection.
    fn start(
        &mut self,
        request: &Request<'_>,
        deadline: Option<std::time::Instant>,
    ) -> Result<(), Error> {
        self.deadline = deadline;
        self.read_timeout = request.timeouts.read;
        self.write_timeout = Some(write_timeout(request));
        self.socket.set_read_timeout(self.read_timeout)?;
        self.socket.set_write_timeout(self.write_timeout)?;
        Ok(())
    }

    /// Whether something arrives within `wait`, without taking it. A connection that ended or
    /// failed counts: the next read says so.
    fn arrives_within(&self, wait: Duration) -> std::io::Result<bool> {
        self.socket.set_read_timeout(Some(wait))?;
        let peeked = self.abort.guard(|| self.socket.peek(&mut [0]));
        self.socket.set_read_timeout(self.read_timeout)?;
        Ok(!matches!(
            peeked,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
        ))
    }

    fn remaining(&self) -> std::io::Result<Option<Duration>> {
        self.deadline
            .map(|deadline| {
                deadline
                    .checked_duration_since(std::time::Instant::now())
                    .filter(|duration| !duration.is_zero())
                    .ok_or_else(|| ErrorKind::TimedOut.into())
            })
            .transpose()
    }

    /// Moves the idle deadline once a call moved at least `whole` bytes: any read, but only a
    /// write the socket took whole. A blocking write comes back short only when its timeout ran
    /// out with part of it sent, as Linux reports it (Windows fails it). The space freed during
    /// that wait then takes the next writes at once: counting the short write would let them
    /// restart the timeout, again and again, for a host that reads nothing.
    fn moved(&mut self, result: std::io::Result<usize>, whole: usize) -> std::io::Result<usize> {
        if let (Ok(moved), Some(idle)) = (&result, self.idle)
            && *moved > 0
            && *moved >= whole
        {
            self.deadline = Some(std::time::Instant::now() + idle);
        }
        result
    }
}

/// Windows can report SO_RCVTIMEO early and leave the socket indeterminate.
/// Keep that error until the deadline without touching the socket again.
fn read_launch_response(
    limit: Duration,
    aborted: &AtomicBool,
    read: impl FnOnce() -> std::io::Result<usize>,
    elapsed: impl Fn() -> Duration,
    mut sleep: impl FnMut(Duration),
) -> std::io::Result<usize> {
    let result = read();
    if matches!(&result, Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock))
    {
        while !aborted.load(Ordering::SeqCst) {
            let remaining = limit.saturating_sub(elapsed());
            if remaining.is_zero() {
                break;
            }
            // Poll cancellation at the same interval as a pending connect.
            sleep(remaining.min(Duration::from_millis(15)));
        }
    }
    result
}

impl Read for DeadlineSocket {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let left = self.remaining()?;
        let wait = self
            .continue_by
            .as_ref()
            .and_then(|by| by.get())
            .map(|by| by.saturating_duration_since(std::time::Instant::now()));
        if wait.is_some_and(|wait| wait.is_zero()) {
            return Err(continue_elapsed());
        }
        let limit = [self.read_timeout, left].into_iter().flatten().min();
        if self.launch_response
            && let Some(limit) = limit
        {
            self.socket.set_read_timeout(Some(limit))?;
            let started = std::time::Instant::now();
            return read_launch_response(
                limit,
                &self.abort.aborted,
                || self.abort.guard(|| self.socket.read(bytes)),
                || started.elapsed(),
                std::thread::sleep,
            );
        }
        let capped = wait.filter(|wait| limit.is_none_or(|limit| *wait < limit));
        if left.is_some() || capped.is_some() || self.capped {
            self.socket.set_read_timeout(capped.or(limit))?;
            self.capped = capped.is_some();
        }
        let read = self.abort.guard(|| self.socket.read(bytes));
        if capped.is_some()
            && matches!(&read, Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock))
        {
            return Err(continue_elapsed());
        }
        self.moved(read, 1)
    }
}

impl Write for DeadlineSocket {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Some(left) = self.remaining()? {
            self.socket.set_write_timeout(Some(
                self.write_timeout.map_or(left, |timeout| timeout.min(left)),
            ))?;
        }
        let written = self.abort.guard(|| self.socket.write(bytes));
        self.moved(written, bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.socket.flush()
    }
}

pub use super::upgrade::Upgraded;
pub(crate) use super::upgrade::upgrade;

#[cfg(test)]
mod tests;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod fixtures;
