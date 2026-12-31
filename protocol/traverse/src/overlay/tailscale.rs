//! In-process tsnet carrier. The C ABI is defined in ../../tsnet/main.go.

use super::{Config, Destination, PacketSocket, Status};
use crate::record::Ports;
use libloading::Library;
use std::ffi::{CString, c_char};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, atomic::Ordering};
use std::time::{Duration, Instant};

type Register = extern "C" fn(u32, u32, u16) -> u16;
type BoundPairing = unsafe extern "C" fn(usize, u32, u16, u16, Register) -> i32;
type Mark = extern "C" fn(u32, u32, u16);
type Expects = extern "C" fn(u32) -> u8;
type Stream =
    unsafe extern "C" fn(usize, u32, u16, u16, u16, u16, u16, Register, Mark, Expects) -> i32;

struct Api {
    start: unsafe extern "C" fn(*const c_char, *const c_char, *const c_char) -> usize,
    resolve: unsafe extern "C" fn(usize, *const c_char) -> u32,
    dial: unsafe extern "C" fn(usize, u32, u16, u16, u32) -> u16,
    pairing: unsafe extern "C" fn(usize, u32, u16, u16) -> i32,
    bound_pairing: Option<BoundPairing>,
    stream: Option<Stream>,
    login: unsafe extern "C" fn(usize) -> i32,
    poll: unsafe extern "C" fn(usize, u16, u8, *mut u32, *mut u16, *mut u8, i32, *mut u8) -> i32,
    send: unsafe extern "C" fn(usize, *const u8, i32, u32, u16) -> i32,
    recv: unsafe extern "C" fn(usize, *mut u8, i32, *mut u32, *mut u16) -> i32,
    healthy: unsafe extern "C" fn(usize, u32) -> i32,
    path: unsafe extern "C" fn(usize, u32) -> i32,
    close: unsafe extern "C" fn(usize),
}

pub(super) fn available(path: &Path) -> bool {
    load(path).is_ok()
}

pub(super) fn probe(path: &Path) -> bool {
    // SAFETY: three empty C strings. The shim rejects a non-absolute state
    // path before creating a node. Calling into Go waits for runtime startup.
    load(path)
        .is_ok_and(|api| unsafe { (api.start)(c"".as_ptr(), c"".as_ptr(), c"".as_ptr()) == 0 })
}

fn load(path: &Path) -> io::Result<Api> {
    // The Go runtime outlives individual nodes. Never dlclose it, even if a
    // symbol is missing, or load a second copy into this process.
    static LIBRARY: Mutex<Option<(PathBuf, Library)>> = Mutex::new(None);
    let mut slot = LIBRARY
        .lock()
        .map_err(|_| io::Error::other("tsnet loader failed"))?;
    if !path.is_absolute() && !(cfg!(target_os = "android") && path == Path::new("librltsnet.so")) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected absolute tsnet library path",
        ));
    }
    if slot.is_none() {
        // SAFETY: Config supplies the application-owned provider library.
        let lib = unsafe { Library::new(path) }.map_err(io::Error::other)?;
        *slot = Some((path.to_owned(), lib));
    }
    let (loaded, lib) = slot.as_ref().unwrap();
    if loaded != path {
        return Err(io::Error::other("restart to change the tsnet library"));
    }
    // SAFETY: rlts_start_v2 identifies the ABI. Signatures match the c-shared
    // header, and the static above keeps the library mapped for all calls.
    unsafe {
        Ok(Api {
            start: *lib.get(b"rlts_start_v2").map_err(io::Error::other)?,
            resolve: *lib.get(b"rlts_resolve").map_err(io::Error::other)?,
            dial: *lib.get(b"rlts_dial").map_err(io::Error::other)?,
            pairing: *lib.get(b"rlts_pairing").map_err(io::Error::other)?,
            bound_pairing: lib.get(b"rlts_pairing_bound").ok().map(|f| *f),
            stream: lib.get(b"rlts_stream").ok().map(|f| *f),
            login: *lib.get(b"rlts_login").map_err(io::Error::other)?,
            poll: *lib.get(b"rlts_poll").map_err(io::Error::other)?,
            send: *lib.get(b"rlts_send").map_err(io::Error::other)?,
            recv: *lib.get(b"rlts_recv").map_err(io::Error::other)?,
            healthy: *lib.get(b"rlts_healthy").map_err(io::Error::other)?,
            path: *lib.get(b"rlts_path").map_err(io::Error::other)?,
            close: *lib.get(b"rlts_close").map_err(io::Error::other)?,
        })
    }
}

struct Socket {
    api: Api,
    handle: usize,
    local: SocketAddr,
}

impl Drop for Socket {
    fn drop(&mut self) {
        // SAFETY: start succeeded, the last owner closes exactly once.
        unsafe { (self.api.close)(self.handle) }
    }
}

pub(super) fn open(config: &Config, report: &dyn Fn(Status)) -> io::Result<Arc<dyn PacketSocket>> {
    let state = CString::new(config.state.to_str().ok_or(io::ErrorKind::InvalidInput)?)?;
    let network = CString::new(config.network.as_str())?;
    let hostname = CString::new(config.hostname.as_str())?;
    let api = load(&config.library)?;
    // SAFETY: the shim copies all NUL-terminated strings before returning.
    let handle = unsafe { (api.start)(state.as_ptr(), network.as_ptr(), hostname.as_ptr()) };
    if handle == 0 {
        return Err(io::Error::other(
            "tsnet startup failed. Check profile storage, control URL, provider build and TS_* environment credentials",
        ));
    }
    let mut socket = Socket {
        api,
        handle,
        local: (Ipv4Addr::UNSPECIFIED, 0).into(),
    };
    let mut last_login = String::new();
    let mut last_again = false;
    let mut pending = false;
    let mut refresh = false;
    let mut waiting_again = false;
    let mut buf = [0; 8192];
    while !config.stop.load(Ordering::Acquire) {
        if config.refresh_login.swap(false, Ordering::AcqRel) {
            // SAFETY: self owns the live handle; asking for a fresh login URL is independent of packet I/O.
            if unsafe { (socket.api.login)(handle) } == 0 {
                last_login.clear();
                refresh = true;
            }
        }
        let (mut ip, mut port, mut again) = (0, 0, 0u8);
        // SAFETY: polling has exclusive access to the live handle and outputs.
        let result = unsafe {
            (socket.api.poll)(
                handle,
                config.port,
                config.accept_routes.load(Ordering::Acquire).into(),
                &mut ip,
                &mut port,
                buf.as_mut_ptr(),
                buf.len() as i32,
                &mut again,
            )
        };
        match result {
            -6 => {
                if !pending {
                    report(Status::ApprovalPending);
                    last_login.clear();
                    pending = true;
                }
            }
            0 => {
                if again != 0 && !waiting_again {
                    waiting_again = true;
                    last_again = true;
                    report(Status::Login {
                        url: String::new(),
                        again: true,
                    });
                }
            }
            1 => {
                socket.local = (Ipv4Addr::from(ip), port).into();
                if config.port == super::PORT
                    && let Some((bind, ports)) = services()
                {
                    // SAFETY: the live node owns both listeners until close.
                    // The registration callback has static lifetime. Older
                    // providers must never dial from a trusted LAN address.
                    let result = if bind.is_loopback() {
                        unsafe {
                            (socket.api.pairing)(handle, bind.into(), ports.http, ports.https)
                        }
                    } else {
                        let start = socket.api.bound_pairing.ok_or(io::ErrorKind::Unsupported)?;
                        unsafe {
                            start(
                                handle,
                                bind.into(),
                                ports.http,
                                ports.https,
                                crate::host::pairing_source,
                            )
                        }
                    };
                    if result != 0 {
                        return Err(io::ErrorKind::AddrInUse.into());
                    }
                    if let Some(stream) = socket.api.stream {
                        // SAFETY: as for the pairing listeners above.
                        let result = unsafe {
                            stream(
                                handle,
                                bind.into(),
                                ports.rtsp,
                                ports.video,
                                ports.control,
                                ports.audio,
                                ports.mic,
                                crate::host::pairing_source,
                                crate::host::media_source,
                                expects,
                            )
                        };
                        if result != 0 {
                            return Err(io::ErrorKind::AddrInUse.into());
                        }
                    }
                }
                return Ok(Arc::new(socket));
            }
            n if n > 1 && n as usize <= buf.len() => {
                let url = std::str::from_utf8(&buf[..n as usize]).map_err(io::Error::other)?;
                let again = again != 0;
                waiting_again = false;
                if url != last_login || again != last_again || refresh {
                    pending = false;
                    refresh = false;
                    last_login = url.to_owned();
                    last_again = again;
                    report(Status::Login {
                        url: last_login.clone(),
                        again,
                    });
                    config.login_seq.fetch_add(1, Ordering::AcqRel);
                }
            }
            _ => {
                return Err(io::Error::other(match result {
                    -2 => "tsnet could not apply the subnet route preference",
                    -3 => "tsnet could not bind the requested UDP port",
                    -4 => "tsnet needs an assigned IPv4 address",
                    -5 => "tsnet stopped",
                    -7 => "tsnet returned an invalid login URL",
                    _ => "tsnet status unavailable",
                }));
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(io::ErrorKind::Interrupted.into())
}

/// Whether the device at an address (127.78.x.y) has a launch or a stream.
type Expected = Arc<dyn Fn(IpAddr) -> bool + Send + Sync>;
struct Services {
    bind: Ipv4Addr,
    ports: Ports,
    expected: Expected,
}
static SERVICES: Mutex<Option<Services>> = Mutex::new(None);

fn services() -> Option<(Ipv4Addr, Ports)> {
    let services = SERVICES.lock().unwrap();
    services.as_ref().map(|s| (s.bind, s.ports))
}

/// The host's ports, which a device with the ordinary Tailscale app opens at this PC's tailnet
/// address, and which of these devices it expects media from. Only the host sets these, before
/// enabling membership workers.
pub fn host_ports(
    bind: IpAddr,
    ports: Ports,
    expected: impl Fn(IpAddr) -> bool + Send + Sync + 'static,
) {
    let service = if bind.is_unspecified() {
        Some(Ipv4Addr::LOCALHOST)
    } else if let IpAddr::V4(ip) = bind {
        Some(ip)
    } else {
        None
    };
    *SERVICES.lock().unwrap() = service.map(|bind| Services {
        bind,
        ports,
        expected: Arc::new(expected),
    });
}

// Called by tsnet/streaming.go for a device's first datagram to a media port.
extern "C" fn expects(alias: u32) -> u8 {
    let services = SERVICES.lock().unwrap();
    let Some(expected) = services.as_ref().map(|s| s.expected.clone()) else {
        return 0;
    };
    drop(services);
    expected(Ipv4Addr::from(alias).into()).into()
}

// Never ask the OS resolver to expand a short name before the joined
// tailnets have been checked. IP literals outside Tailscale stay native.
fn lookup(name: &str) -> Option<(Arc<super::Profile>, Ipv4Addr)> {
    let reg = super::REGISTRY.get()?;
    if reg.host || !reg.enabled.load(Ordering::Acquire) {
        return None;
    }
    if let Ok(ip) = name.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(ip) if ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]) => (),
            IpAddr::V6(ip) if ip.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0] => (),
            _ => return None,
        }
    }
    let mut found = None;
    for p in super::profiles() {
        if p.provider != "tailscale" || p.config.stop.load(Ordering::Acquire) {
            continue;
        }
        let socket = p.socket.read().unwrap().clone();
        let ip = socket.and_then(|s| s.resolve_peer(name));
        if let Some(ip) = ip {
            if found.is_some() {
                return None;
            }
            found = Some((p, ip));
        }
    }
    found
}

pub fn tailscale_peer(name: &str) -> Option<Destination> {
    let (p, ip) = lookup(name)?;
    Some(Destination::peer(p.id.clone(), ip))
}

pub fn tailscale_connect(
    name: &str,
    expected: Option<&Destination>,
    port: u16,
    timeout: Duration,
) -> io::Result<(Destination, TcpStream)> {
    let (p, ip) = lookup(name).ok_or(io::ErrorKind::NotConnected)?;
    let peer = Destination::peer(p.id.clone(), ip);
    if expected.is_some_and(|expected| *expected != peer) {
        return Err(io::ErrorKind::NotConnected.into());
    }
    let socket = p
        .socket
        .read()
        .unwrap()
        .clone()
        .ok_or(io::ErrorKind::NotConnected)?;
    Ok((peer, socket.dial_peer(ip, port, timeout)?))
}

/// How long [`connected`] waits at most.
const ARRIVES: Duration = Duration::from_millis(250);

/// Takes a connection whose other end is connected already. macOS hands it to the listener up to a few
/// milliseconds after it told the other end.
fn connected<T>(mut accept: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let until = Instant::now() + ARRIVES;
    loop {
        match accept() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(1));
            }
            result => return result,
        }
    }
}

impl PacketSocket for Socket {
    fn resolve_peer(&self, name: &str) -> Option<Ipv4Addr> {
        let name = CString::new(name).ok()?;
        // SAFETY: resolve copies the input and never retains the pointer.
        let ip = unsafe { (self.api.resolve)(self.handle, name.as_ptr()) };
        (ip != 0).then(|| ip.into())
    }

    fn dial_peer(&self, peer: Ipv4Addr, port: u16, timeout: Duration) -> io::Result<TcpStream> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let local = listener.local_addr()?.port();
        let ms = timeout.as_millis().min(u32::MAX.into()) as u32;
        // SAFETY: the handle stays live during the bounded dial. The shim
        // returns the source port only after connecting to this listener.
        let source = unsafe { (self.api.dial)(self.handle, peer.into(), port, local, ms) };
        if source == 0 {
            return Err(io::ErrorKind::ConnectionRefused.into());
        }
        listener.set_nonblocking(true)?;
        let (stream, from) = connected(|| listener.accept())?;
        if from != SocketAddr::from((Ipv4Addr::LOCALHOST, source)) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        stream.set_nonblocking(false)?;
        Ok(stream)
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }

    fn healthy(&self) -> bool {
        let IpAddr::V4(ip) = self.local.ip() else {
            return false;
        };
        // SAFETY: self owns the live handle. The shim only queries local
        // status and never acquires the packet socket for this check.
        unsafe { (self.api.healthy)(self.handle, ip.into()) == 1 }
    }

    fn send_to(&self, data: &[u8], to: SocketAddr) -> io::Result<usize> {
        let SocketAddr::V4(to) = to else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let size = i32::try_from(data.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: net.PacketConn supports concurrent I/O. The shim only reads
        // these bytes during this call, and self keeps the handle alive.
        let n = unsafe {
            (self.api.send)(
                self.handle,
                data.as_ptr(),
                size,
                u32::from(*to.ip()),
                to.port(),
            )
        };
        usize::try_from(n).map_err(|_| io::Error::other("tsnet send failed"))
    }

    fn recv_from(&self, data: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let (mut ip, mut port) = (0, 0);
        let size = i32::try_from(data.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: the shim borrows the three writable buffers only for this call.
        let n =
            unsafe { (self.api.recv)(self.handle, data.as_mut_ptr(), size, &mut ip, &mut port) };
        match n {
            -2 => Err(io::ErrorKind::TimedOut.into()),
            n if n >= 0 && n <= size => Ok((n as usize, (Ipv4Addr::from(ip), port).into())),
            _ => Err(io::Error::other("tsnet receive failed")),
        }
    }

    fn path(&self, peer: IpAddr) -> &'static str {
        let IpAddr::V4(ip) = peer else {
            return "unknown";
        };
        // SAFETY: self keeps the handle alive throughout the query.
        match unsafe { (self.api.path)(self.handle, ip.into()) } {
            1 => "direct",
            2 => "peer-relay",
            3 => "derp",
            _ => "unknown",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dial whose connection comes a moment late connects, and one that never comes ends soon.
    #[test]
    fn a_connection_that_comes_a_moment_late_is_taken() {
        let late = || -> io::Result<TcpStream> { Err(io::ErrorKind::WouldBlock.into()) };
        let mut asked = 0;
        let taken = connected(|| {
            asked += 1;
            if asked < 4 {
                late().map(|_| 0)
            } else {
                Ok(asked)
            }
        });
        assert_eq!(taken.unwrap(), 4);
        let started = Instant::now();
        assert_eq!(
            connected(late).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(started.elapsed() >= ARRIVES);
        // Anything else is an answer.
        let refused = connected(|| -> io::Result<()> { Err(io::ErrorKind::Other.into()) });
        assert_eq!(refused.unwrap_err().kind(), io::ErrorKind::Other);
    }
}
