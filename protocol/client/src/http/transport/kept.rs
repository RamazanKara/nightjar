//! One HTTPS connection for the requests that follow each other in a launch, instead of a TCP
//! and a TLS handshake (two round trips and two signatures) for each.
//!
//! Only towards a host whose answers say how long it keeps an idle connection
//! (`Keep-Alive: timeout=<seconds>`); every other host is asked to close after each answer, as
//! before. The pinned certificate was checked when the connection opened, and the connection
//! is only used by a request with the same TLS configuration. Sessions are never resumed.
//!
//! A kept connection can have gone dead without a word. A request that only reads therefore
//! doesn't wait out its whole read limit on it: after [`PATIENCE`] it also goes over a new
//! connection, checked like every other, and the first answer counts.

use std::io::{ErrorKind, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use rustls::ClientConfig;

use super::super::Error;
use super::super::wire::{Head, Reader, read_body, read_final_head};
use super::{
    Abort, Cancel, Deadline, Host, Request, Response, TlsStream, abortable, connect_in_turn,
    connect_with_cancels, handshake, head_on, io_tls_error, socket, write_timeout,
};

/// The longest a connection waits for the next request: a launch's follow each other at once.
const IDLE: Duration = Duration::from_secs(4);

/// How long a kept connection may leave a request without the first byte of an answer before
/// the request also goes over a new one; for a request with a short read limit, a third of it.
const PATIENCE: Duration = Duration::from_secs(2);

/// A host that said it keeps connections.
struct Keeping {
    host: Host,
    port: u16,
    certificate: Vec<u8>,
    /// How long an idle connection may wait for a request.
    idle: Duration,
}

impl Keeping {
    fn is(&self, host: &Host, port: u16, certificate: &[u8]) -> bool {
        self.host == *host && self.port == port && self.certificate == certificate
    }
}

static KEEPING: Mutex<Vec<Keeping>> = Mutex::new(Vec::new());

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How long a connection to this host may wait for a request, once one of its answers said so.
pub(crate) fn idle_time(host: &Host, port: u16, certificate: &[u8]) -> Option<Duration> {
    lock(&KEEPING)
        .iter()
        .find(|keeping| keeping.is(host, port, certificate))
        .map(|keeping| keeping.idle)
}

/// Notes what an answer says about keeping connections; one without the header takes it back.
pub(crate) fn learn(host: &Host, port: u16, certificate: &[u8], response: &Response) {
    let idle = response.header("Keep-Alive").and_then(idle_of);
    let mut keeping = lock(&KEEPING);
    keeping.retain(|known| !known.is(host, port, certificate));
    if let Some(idle) = idle {
        keeping.push(Keeping {
            host: host.clone(),
            port,
            certificate: certificate.to_vec(),
            idle,
        });
    }
}

/// Half of the host's `timeout=<seconds>`, so a request never meets the host closing it.
fn idle_of(keep_alive: &str) -> Option<Duration> {
    let seconds: u32 = keep_alive
        .split(',')
        .find_map(|part| part.trim().strip_prefix("timeout="))?
        .parse()
        .ok()?;
    (seconds > 0).then(|| (Duration::from_secs(seconds.into()) / 2).min(IDLE))
}

/// A client's idle connection, if it has one.
#[derive(Default)]
pub(crate) struct Kept(Mutex<Option<Connection>>);

struct Connection {
    stream: TlsStream,
    peer: SocketAddr,
    port: u16,
    tls: Arc<ClientConfig>,
    /// When it is too old for another request.
    until: Instant,
}

/// Whether a request may leave its connection open for the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum After {
    /// Keep it this long. Such a request only reads, so it goes again on a new connection
    /// when a kept one fails or stays silent.
    Keep(Duration),
    /// The host closes it after the answer. The request goes once, whatever happens.
    Close,
    /// Like Close, but wait out early socket timeouts while reading the launch reply.
    Launch,
}

impl Kept {
    /// Closes an idle connection.
    pub(crate) fn clear(&self) {
        *lock(&self.0) = None;
    }

    /// The idle connection for `request`, if it still answers for it.
    fn take(&self, request: &Request<'_>, tls: &Arc<ClientConfig>) -> Option<Connection> {
        let kept = lock(&self.0).take()?;
        (kept.port == request.port
            && Arc::ptr_eq(&kept.tls, tls)
            && Instant::now() < kept.until
            && quiet(&kept.stream.sock.socket))
        .then_some(kept)
    }

    /// A GET over the idle connection, or a new one.
    pub(crate) fn get(
        &self,
        request: &Request<'_>,
        tls: &Arc<ClientConfig>,
        cancel: &Cancel,
        after: After,
    ) -> Result<(Response, SocketAddr), Error> {
        let deadline = request
            .timeouts
            .read
            .map(|read| Instant::now() + request.timeouts.connect.saturating_add(read));
        if let Some(mut kept) = self.take(request, tls) {
            kept.stream.sock.start(request, deadline)?;
            let answered = match after {
                After::Keep(_) => patient(kept, request, tls, cancel, after, deadline),
                After::Close | After::Launch => {
                    exchange(&mut kept.stream, request, &[cancel], after)
                        .map(|(response, reusable)| (response, kept.peer, reusable.then_some(kept)))
                }
            };
            match answered {
                Err(_) if cancel.is_cancelled() => return Err(Error::Cancelled),
                Err(_) if matches!(after, After::Keep(_)) => {}
                answered => return self.answered(answered?, after),
            }
        }
        let answered = afresh(None, request, tls, &[cancel], after, deadline);
        self.answered(cancelled_or(answered, cancel)?, after)
    }

    /// Keeps the connection the answer left usable.
    fn answered(
        &self,
        (response, peer, connection): Answered,
        after: After,
    ) -> Result<(Response, SocketAddr), Error> {
        if let (After::Keep(idle), Some(mut connection)) = (after, connection) {
            connection.until = Instant::now() + idle;
            *lock(&self.0) = Some(connection);
        }
        Ok((response, peer))
    }
}

/// An answer, and its connection if that takes another request.
type Answered = (Response, SocketAddr, Option<Connection>);

/// A request that only reads, over a kept connection and, once that stays silent for
/// [`PATIENCE`], over a new one as well. The first answer ends the other.
fn patient(
    mut kept: Connection,
    request: &Request<'_>,
    tls: &Arc<ClientConfig>,
    cancel: &Cancel,
    after: After,
    deadline: Option<Instant>,
) -> Result<Answered, Error> {
    let patience = request
        .timeouts
        .read
        .map_or(PATIENCE, |read| PATIENCE.min(read / 3));
    let abort = kept.stream.sock.abort.clone();
    let answers = abortable(&abort, &[cancel], || {
        ask(&mut kept.stream, request, after)?;
        Ok(kept.stream.sock.arrives_within(patience)?)
    })?;
    // The address it answered at, so a slow name lookup can't hold up the race's end.
    let peer = kept.peer;
    let (end_kept, end_new) = (&Cancel::default(), &Cancel::default());
    std::thread::scope(|scope| {
        let new = match answers {
            false => std::thread::Builder::new()
                .name("second-connection".into())
                .spawn_scoped(scope, move || {
                    let cancels = [cancel, end_new];
                    let answered = afresh(Some(peer), request, tls, &cancels, after, deadline);
                    if answered.is_ok() {
                        end_kept.cancel();
                    }
                    answered
                })
                .ok(),
            true => None,
        };
        let answered = abortable(&abort, &[cancel, end_kept], || {
            answer(&mut kept.stream, request)
        });
        if answered.is_ok() {
            end_new.cancel();
        }
        let new = new.and_then(|new| new.join().ok());
        match (answered, new) {
            (Err(_), Some(Ok(answered))) => Ok(answered),
            (answered, _) => {
                answered.map(|(response, reusable)| (response, kept.peer, reusable.then_some(kept)))
            }
        }
    })
}

/// A request over a new connection: to `peer`, or to wherever its host's name leads.
fn afresh(
    peer: Option<SocketAddr>,
    request: &Request<'_>,
    tls: &Arc<ClientConfig>,
    cancels: &[&Cancel],
    after: After,
    deadline: Option<Instant>,
) -> Result<Answered, Error> {
    if cancels.iter().any(|cancel| cancel.is_cancelled()) {
        return Err(Error::Cancelled);
    }
    let connect = request.timeouts.connect;
    let tcp = match peer {
        Some(peer) => connect_in_turn(&[peer], connect, deadline, cancels),
        None => connect_with_cancels(request.host, request.port, connect, deadline, cancels),
    }?;
    let abort = Abort::new(&tcp)?;
    let limit = deadline.map_or(Deadline::None, Deadline::At);
    let (mut stream, peer) = abortable(&abort.clone(), cancels, || {
        let writes = Some(write_timeout(request));
        let (tcp, peer) = socket(request, tcp, abort, limit, writes, None)?;
        Ok((handshake(tls, request.host, peer, tcp)?, peer))
    })?;
    let (response, reusable) = exchange(&mut stream, request, cancels, after)?;
    let connection = Connection {
        stream,
        peer,
        port: request.port,
        tls: tls.clone(),
        until: Instant::now(),
    };
    Ok((response, peer, reusable.then_some(connection)))
}

/// Whether nothing arrived on an idle connection: a host that closed it, or bytes no request
/// asked for, make it useless.
fn quiet(socket: &TcpStream) -> bool {
    if socket.set_nonblocking(true).is_err() {
        return false;
    }
    let nothing = matches!(socket.peek(&mut [0]), Err(e) if e.kind() == ErrorKind::WouldBlock);
    socket.set_nonblocking(false).is_ok() && nothing
}

/// Sends `request` and reads its answer, and whether the connection takes another one.
fn exchange(
    stream: &mut TlsStream,
    request: &Request<'_>,
    cancels: &[&Cancel],
    after: After,
) -> Result<(Response, bool), Error> {
    abortable(&stream.sock.abort.clone(), cancels, || {
        ask(stream, request, after)?;
        stream.sock.launch_response = after == After::Launch;
        answer(stream, request)
    })
}

fn ask(stream: &mut TlsStream, request: &Request<'_>, after: After) -> Result<(), Error> {
    let connection = match after {
        After::Keep(_) => "keep-alive",
        After::Close | After::Launch => "close",
    };
    let head = head_on(connection, "GET", request, &[], None)?;
    stream.write_all(head.as_bytes()).map_err(io_tls_error)?;
    stream.flush().map_err(io_tls_error)
}

fn answer(stream: &mut TlsStream, request: &Request<'_>) -> Result<(Response, bool), Error> {
    let mut reader = Reader {
        stream: &mut *stream,
        buffer: Vec::new(),
        eof: false,
    };
    let head = read_final_head(&mut reader)?;
    let framed = stays_open(&head);
    let body = read_body(&mut reader, &head, request.body_limit)?;
    let whole = framed && reader.buffer.is_empty() && !reader.eof;
    let reusable = whole
        && stream
            .conn
            .process_new_packets()
            .is_ok_and(|state| !state.peer_has_closed() && state.plaintext_bytes_to_read() == 0);
    Ok((head.into_response(body), reusable))
}

/// Whether the answer ends without the connection ending, and the host does not close it.
fn stays_open(head: &Head) -> bool {
    let closes = head
        .header("Connection")
        .is_some_and(|value| value.to_ascii_lowercase().contains("close"));
    let framed = matches!(head.status, 204 | 304)
        || head.header("Content-Length").is_some()
        || head
            .header("Transfer-Encoding")
            .is_some_and(|value| value.eq_ignore_ascii_case("chunked"));
    !closes && framed
}

fn cancelled_or<T>(result: Result<T, Error>, cancel: &Cancel) -> Result<T, Error> {
    match result {
        Err(_) if cancel.is_cancelled() => Err(Error::Cancelled),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_says_how_long_it_keeps_a_connection() {
        for (header, idle) in [
            ("timeout=10", Some(4000)),
            ("timeout=5, max=100", Some(2500)),
            ("max=100, timeout=2", Some(1000)),
            ("timeout=0", None),
            ("timeout=-3", None),
            ("max=100", None),
            ("", None),
        ] {
            assert_eq!(idle_of(header), idle.map(Duration::from_millis), "{header}");
        }
    }

    #[test]
    fn only_a_framed_answer_that_does_not_close_leaves_the_connection_open() {
        for (head, open) in [
            ("Content-Length: 3", true),
            ("Transfer-Encoding: chunked", true),
            ("Content-Length: 3\r\nConnection: close", false),
            ("Content-Length: 3\r\nConnection: Close", false),
            ("Content-Type: text/xml", false),
        ] {
            let raw = format!("HTTP/1.1 200 OK\r\n{head}\r\n\r\n");
            let mut bytes = raw.as_bytes();
            let mut reader = Reader {
                stream: &mut bytes,
                buffer: Vec::new(),
                eof: false,
            };
            assert_eq!(
                stays_open(&read_final_head(&mut reader).unwrap()),
                open,
                "{head}"
            );
        }
    }
}
