//! TLS connection upgrade helper (`101 Switching Protocols`) used by USB tunneling.

use super::Error;
#[cfg(windows)]
use super::transport::abort_blocked_io;
use super::transport::{
    Abort, Cancel, Request, connect_with_cancels, io_tls_error, tls_error, tls_server_name,
    user_agent, write_timeout,
};
use super::wire::{Reader, read_body, read_head};
use rustls::{ClientConnection, StreamOwned};
#[cfg(not(target_arch = "wasm32"))]
use socket2::{SockRef, TcpKeepalive};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The most of an error body read from a refused upgrade.
const UPGRADE_ERROR_BYTES: usize = 64 * 1024;
/// The most [`Upgraded::close`] waits for a blocked I/O call it aborted to return on Windows.
#[cfg(windows)]
const ABORT_WAIT: Duration = Duration::from_secs(1);

/// Wraps the upgrade handshake socket with deadline enforcement and [`Abort::guard`] so
/// cancellation aborts blocking reads/writes cleanly (matching `DeadlineSocket` in `transport.rs`).
struct UpgradeSocket {
    socket: TcpStream,
    abort: Arc<Abort>,
    deadline: Option<Instant>,
    read_timeout: Option<Duration>,
    write_timeout: Duration,
}

impl UpgradeSocket {
    fn remaining(&self) -> std::io::Result<Option<Duration>> {
        self.deadline
            .map(|deadline| {
                deadline
                    .checked_duration_since(Instant::now())
                    .filter(|duration| !duration.is_zero())
                    .ok_or_else(|| ErrorKind::TimedOut.into())
            })
            .transpose()
    }
}

impl Read for UpgradeSocket {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let left = self.remaining()?;
        if let Some(left) = left {
            let limit = self.read_timeout.map_or(left, |t| t.min(left));
            self.socket.set_read_timeout(Some(limit))?;
        }
        self.abort.guard(|| self.socket.read(bytes))
    }
}

impl Write for UpgradeSocket {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Some(left) = self.remaining()? {
            self.socket
                .set_write_timeout(Some(self.write_timeout.min(left)))?;
        }
        self.abort.guard(|| self.socket.write(bytes))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.abort.guard(|| self.socket.flush())
    }
}

/// Asks the host to switch `request`, over TLS, to `protocol`, with `fields` in the head.
/// Any answer but `101 Switching Protocols` comes back as the response it is, for its error.
/// Aborted when any scope in `cancels` cancels.
pub(crate) fn upgrade(
    request: &Request<'_>,
    cancels: &[&Cancel],
    protocol: &str,
    fields: &[(&str, &str)],
) -> Result<Result<Upgraded, super::transport::Response>, Error> {
    let cancelled = || cancels.iter().any(|cancel| cancel.is_cancelled());
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let config = request
        .tls
        .clone()
        .ok_or_else(|| Error::InvalidArgument("an upgrade needs TLS".into()))?;
    let tcp = connect_with_cancels(
        request.host,
        request.port,
        request.timeouts.connect,
        None,
        cancels,
    )?;
    let peer = tcp.peer_addr()?;
    let abort = Abort::new(&tcp)?;
    let mut ids = Vec::with_capacity(cancels.len());
    let registered = cancels
        .iter()
        .try_for_each(|cancel| cancel.register(&abort).map(|id| ids.push(id)));
    let result = registered.and_then(|()| {
        let wtimeout = write_timeout(request);
        tcp.set_read_timeout(request.timeouts.read)?;
        tcp.set_write_timeout(Some(wtimeout))?;
        tcp.set_nodelay(true)?;
        let deadline = request.timeouts.read.map(|read| Instant::now() + read);
        let guarded = UpgradeSocket {
            socket: tcp,
            abort,
            deadline,
            read_timeout: request.timeouts.read,
            write_timeout: wtimeout,
        };
        let name = tls_server_name(request.host, peer);
        let mut stream = StreamOwned::new(
            ClientConnection::new(config, name).map_err(tls_error)?,
            guarded,
        );
        while stream.conn.is_handshaking() {
            stream
                .conn
                .complete_io(&mut stream.sock)
                .map_err(io_tls_error)?;
        }
        let mut head = format!(
            "GET /{} HTTP/1.1\r\nHost: {}:{}\r\nConnection: Upgrade\r\nUpgrade: {protocol}\r\nUser-Agent: {}\r\n",
            request.target,
            request.host.url_host(),
            request.port,
            user_agent()
        );
        for (name, value) in fields {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes()).map_err(io_tls_error)?;
        stream.flush().map_err(io_tls_error)?;
        let mut reader = Reader {
            stream: &mut stream,
            buffer: Vec::new(),
            eof: false,
        };
        let head = read_head(&mut reader)?;
        if head.status != 101 {
            let body = read_body(&mut reader, &head, UPGRADE_ERROR_BYTES)?;
            return Ok(Err(head.into_response(body)));
        }
        if !head
            .header("Upgrade")
            .is_some_and(|upgrade| upgrade.eq_ignore_ascii_case(protocol))
        {
            return Err(Error::Malformed(format!(
                "the host switched to {:?}, not {protocol}",
                head.header("Upgrade")
            )));
        }
        // Whatever the host sent after its head is the new protocol's.
        let early = std::mem::take(&mut reader.buffer);
        let StreamOwned { conn, sock } = stream;
        let sock = sock.socket;
        // USB devices legitimately sit idle between transfers; use TCP keepalive instead of a
        // short read timeout so dead half-open peers are still detected without breaking idle USB.
        sock.set_read_timeout(None)?;
        sock.set_write_timeout(Some(wtimeout))?;
        #[cfg(not(target_arch = "wasm32"))]
        {
            let keepalive = TcpKeepalive::new()
                .with_time(Duration::from_secs(15))
                .with_interval(Duration::from_secs(5));
            let _ = SockRef::from(&sock).set_tcp_keepalive(&keepalive);
        }
        Ok(Ok(Upgraded {
            socket: sock,
            reading: Mutex::new(ReadScratch::default()),
            writing: Mutex::new(Vec::new()),
            tls: Mutex::new(UpgradedTls { conn, early }),
            closed: AtomicBool::new(false),
            busy: AtomicUsize::new(0),
        }))
    });
    for (cancel, id) in cancels.iter().zip(ids) {
        cancel.unregister(id);
    }
    if cancelled() {
        if let Ok(Ok(upgraded)) = result {
            upgraded.close();
        }
        return Err(Error::Cancelled);
    }
    result
}

/// How long [`Upgraded::close`] waits to send the host its close_notify.
const CLOSE_NOTIFY_WAIT: Duration = Duration::from_millis(100);
/// Per-connection receive buffer size matching a TLS record payload budget so reads take
/// encrypted TCP bytes directly without `MSG_PEEK` probes or per-call allocations.
const READ_SCRATCH_BYTES: usize = 16 * 1024;

/// A TLS connection the host switched to another protocol. One thread may read while others
/// write: a read waits for socket bytes outside the TLS lock and feeds them to rustls without
/// holding `tls` across blocking I/O, and a write holds `tls` only to encrypt into a reusable
/// per-connection buffer, never while the socket takes the records.
///
/// Lock order: `reading` before `tls`; `writing` before `tls` (`close` never acquires `reading`).
pub struct Upgraded {
    /// Single handle used for `read`, `write_all` and `close_notify`, so `shutdown` and Windows
    /// `CancelIoEx` wake every blocked reader and writer reliably.
    socket: TcpStream,
    /// Serializes readers and retains a reusable receive buffer plus any unconsumed TLS bytes.
    reading: Mutex<ReadScratch>,
    /// Orders writers and retains a reusable TLS record buffer across writes.
    writing: Mutex<Vec<u8>>,
    tls: Mutex<UpgradedTls>,
    /// Sticky close flag checked before every blocking socket call.
    closed: AtomicBool,
    /// Number of threads currently inside a blocking socket call (`read`, `write_all`).
    busy: AtomicUsize,
}

#[derive(Default)]
struct ReadScratch {
    buf: Vec<u8>,
    pos: usize,
    len: usize,
}

struct UpgradedTls {
    conn: ClientConnection,
    /// Plaintext read past the response head.
    early: Vec<u8>,
}

impl Upgraded {
    fn tls(&self) -> std::sync::MutexGuard<'_, UpgradedTls> {
        self.tls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Runs a blocking socket call unless [`Self::close`] has already been called; [`Self::close`]
    /// sees `busy > 0` meanwhile and retries `abort_blocked_io` until every blocked call returns.
    fn guard_io<T>(&self, call: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
        struct BusyGuard<'a>(&'a AtomicUsize);
        impl Drop for BusyGuard<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        self.busy.fetch_add(1, Ordering::SeqCst);
        let _guard = BusyGuard(&self.busy);
        if self.closed.load(Ordering::SeqCst) {
            return Err(std::io::Error::new(
                ErrorKind::ConnectionAborted,
                "the upgraded connection was closed",
            ));
        }
        call()
    }

    /// Reads what arrived, waiting for it; 0 once the host closed.
    pub fn read(&self, bytes: &mut [u8]) -> std::io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let mut scratch = self
            .reading
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            {
                let mut tls = self.tls();
                if !tls.early.is_empty() {
                    let n = bytes.len().min(tls.early.len());
                    bytes[..n].copy_from_slice(&tls.early[..n]);
                    tls.early.drain(..n);
                    return Ok(n);
                }
                while scratch.pos < scratch.len {
                    let mut slice = &scratch.buf[scratch.pos..scratch.len];
                    let taken = tls.conn.read_tls(&mut slice)?;
                    if taken == 0 {
                        break;
                    }
                    scratch.pos += taken;
                    tls.conn
                        .process_new_packets()
                        .map_err(|e| std::io::Error::new(ErrorKind::InvalidData, e))?;
                }
                match tls.conn.reader().read(bytes) {
                    Ok(n) => return Ok(n),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => {}
                    // The host closed without close_notify.
                    Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(0),
                    Err(e) => return Err(e),
                }
                if scratch.pos < scratch.len {
                    return Err(std::io::Error::new(
                        ErrorKind::InvalidData,
                        "TLS incoming buffer stalled",
                    ));
                }
            }
            if scratch.buf.is_empty() {
                scratch.buf.resize(READ_SCRATCH_BYTES, 0);
            }
            let n = match self.guard_io(|| (&self.socket).read(&mut scratch.buf)) {
                Ok(0) => return Ok(0),
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            scratch.pos = 0;
            scratch.len = n;
        }
    }

    /// Fills `bytes`; `UnexpectedEof` when the host closed first.
    pub fn read_exact(&self, mut bytes: &mut [u8]) -> std::io::Result<()> {
        while !bytes.is_empty() {
            match self.read(bytes)? {
                0 => return Err(ErrorKind::UnexpectedEof.into()),
                n => bytes = &mut bytes[n..],
            }
        }
        Ok(())
    }

    /// Sends `bytes` whole, as one write.
    pub fn write_all(&self, mut bytes: &[u8]) -> std::io::Result<()> {
        let mut records = self
            .writing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        records.clear();
        while !bytes.is_empty() {
            if self.closed.load(Ordering::SeqCst) {
                return Err(std::io::Error::new(
                    ErrorKind::ConnectionAborted,
                    "the upgraded connection was closed",
                ));
            }
            {
                // Encrypts under the TLS lock; a blocked socket write below must not hold it,
                // or the read that would drain the host's side waits behind it.
                let mut tls = self.tls();
                let conn = &mut tls.conn;
                // rustls takes as much as its send buffer holds, 64 KiB, and none until it drained.
                let n = conn.writer().write(bytes)?;
                if n == 0 && !conn.wants_write() {
                    return Err(ErrorKind::WriteZero.into());
                }
                bytes = &bytes[n..];
                while conn.wants_write() {
                    conn.write_tls(&mut *records)?;
                }
            }
            let result = self.guard_io(|| (&self.socket).write_all(&records));
            records.clear();
            result?;
        }
        Ok(())
    }

    /// Closes the connection, waking a blocked read or write. The host first gets a TLS
    /// close_notify, a clean end, unless a write that holds the connection doesn't finish
    /// within [`CLOSE_NOTIFY_WAIT`]: the shutdown wakes it.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        let deadline = Instant::now() + CLOSE_NOTIFY_WAIT;
        fn wait<T>(lock: &Mutex<T>, deadline: Instant) -> Option<std::sync::MutexGuard<'_, T>> {
            loop {
                match lock.try_lock() {
                    Ok(guard) => break Some(guard),
                    Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                        break Some(poisoned.into_inner());
                    }
                    Err(std::sync::TryLockError::WouldBlock) if Instant::now() >= deadline => {
                        break None;
                    }
                    Err(std::sync::TryLockError::WouldBlock) => {
                        std::thread::sleep(Duration::from_millis(1))
                    }
                }
            }
        }
        // The close_notify goes after any write's records, never inside them: it waits for
        // the writers, then for the TLS state.
        let writing = wait(&self.writing, deadline);
        let tls = writing.as_ref().and_then(|_| wait(&self.tls, deadline));
        if let Some(mut tls) = tls {
            tls.conn.send_close_notify();
            // Never waits long on a host that stopped reading.
            let _ = self.socket.set_write_timeout(Some(CLOSE_NOTIFY_WAIT));
            let mut socket_ref = &self.socket;
            while tls.conn.wants_write() && tls.conn.write_tls(&mut socket_ref).is_ok_and(|n| n > 0)
            {
            }
        }
        let _ = self.socket.shutdown(Shutdown::Both);
        #[cfg(windows)]
        {
            let until = Instant::now() + ABORT_WAIT;
            loop {
                abort_blocked_io(&self.socket);
                if self.busy.load(Ordering::SeqCst) == 0 || Instant::now() >= until {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}
