//! In-process tsnet carrier. The C ABI is defined in ../../tsnet/main.go.

use super::{Config, PacketSocket, Status};
use libloading::Library;
use std::ffi::{CString, c_char};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, atomic::Ordering};
use std::time::Duration;

struct Api {
    start: unsafe extern "C" fn(*const c_char, *const c_char) -> usize,
    poll: unsafe extern "C" fn(usize, u16, u8, *mut u32, *mut u16, *mut u8, i32) -> i32,
    send: unsafe extern "C" fn(usize, *const u8, i32, u32, u16) -> i32,
    recv: unsafe extern "C" fn(usize, *mut u8, i32, *mut u32, *mut u16) -> i32,
    healthy: unsafe extern "C" fn(usize, u32) -> i32,
    path: unsafe extern "C" fn(usize, u32) -> i32,
    close: unsafe extern "C" fn(usize),
}

pub(super) fn available(path: &Path) -> bool {
    load(path).is_ok()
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
    // SAFETY: rlts_start_v1 identifies the ABI. Signatures match the c-shared
    // header, and the static above keeps the library mapped for all calls.
    unsafe {
        Ok(Api {
            start: *lib.get(b"rlts_start_v1").map_err(io::Error::other)?,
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
    let api = load(&config.library)?;
    // SAFETY: the shim copies both NUL-terminated strings before returning.
    let handle = unsafe { (api.start)(state.as_ptr(), network.as_ptr()) };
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
    let mut pending = false;
    let mut buf = [0; 8192];
    while !config.stop.load(Ordering::Acquire) {
        let (mut ip, mut port) = (0, 0);
        // SAFETY: polling has exclusive access to the live handle and outputs.
        let result = unsafe {
            (socket.api.poll)(
                handle,
                config.port,
                config.accept_routes.into(),
                &mut ip,
                &mut port,
                buf.as_mut_ptr(),
                buf.len() as i32,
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
            0 => {}
            1 => {
                socket.local = (Ipv4Addr::from(ip), port).into();
                return Ok(Arc::new(socket));
            }
            n if n > 1 && n as usize <= buf.len() => {
                let url = std::str::from_utf8(&buf[..n as usize]).map_err(io::Error::other)?;
                if url != last_login {
                    pending = false;
                    last_login = url.to_owned();
                    report(Status::Login(last_login.clone()));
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

impl PacketSocket for Socket {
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
