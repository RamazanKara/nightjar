//! Unit tests for HTTP transport wire parsing, probing, hosts, and TLS upgrades.

mod transfers;

use super::super::wire::read_response;
use super::*;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

fn parse(raw: &[u8]) -> Result<Response, Error> {
    read_response(&mut &raw[..], 1024)
}

#[test]
fn bodies_by_length_chunks_and_close() {
    let r = parse(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhelloextra").unwrap();
    assert_eq!((r.status, r.body.as_slice()), (200, &b"hello"[..]));
    let r = parse(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5;x=1\r\nhello\r\n1\r\n!\r\n0\r\n\r\n").unwrap();
    assert_eq!(r.body, b"hello!");
    // A chunk size is hex digits only, with no sign.
    assert!(
        parse(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n+5\r\nhello\r\n0\r\n\r\n")
            .is_err()
    );
    let r = parse(b"HTTP/1.0 404 Not Found\r\nX-A: b\r\n\r\nrest").unwrap();
    assert_eq!(
        (r.status, r.reason.as_str(), r.body.as_slice()),
        (404, "Not Found", &b"rest"[..])
    );
    assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 5000\r\n\r\n").is_err());
    assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhel").is_err());
    assert!(parse(b"garbage\r\n\r\n").is_err());
    // 304 Not Modified returns an empty body immediately even with non-zero Content-Length.
    let not_mod =
        parse(b"HTTP/1.1 304 Not Modified\r\nETag: \"rev:42\"\r\nContent-Length: 999\r\n\r\n")
            .unwrap();
    assert_eq!(not_mod.status, 304);
    assert!(not_mod.body.is_empty());
    assert_eq!(not_mod.header("etag"), Some("\"rev:42\""));
}

#[test]
fn a_content_length_is_digits_and_given_once() {
    let r = parse(b"HTTP/1.1 200 OK\r\ncontent-length: 05\r\n\r\nhello").unwrap();
    assert_eq!(r.body, b"hello");
    for length in [
        "+5",
        "-1",
        "",
        " ",
        "5, 5",
        "0x5",
        "5 5",
        "99999999999999999999999",
    ] {
        let raw = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\nhello");
        let result = parse(raw.as_bytes());
        assert!(
            matches!(&result, Err(Error::Malformed(m)) if m == "invalid Content-Length"),
            "{length:?}: {result:?}"
        );
    }
    for lengths in [
        "Content-Length: 5\r\nContent-Length: 5",
        "Content-Length: 5\r\ncontent-length: 3",
    ] {
        let raw = format!("HTTP/1.1 200 OK\r\n{lengths}\r\n\r\nhello");
        let result = parse(raw.as_bytes());
        assert!(
            matches!(&result, Err(Error::Malformed(m)) if m == "more than one Content-Length"),
            "{lengths:?}: {result:?}"
        );
    }
}

#[test]
fn probe_deadline_closes_a_stalled_body() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // The body never comes: the server holds the connection until the client gives up, so
    // only the probe's deadline can end it. The hang guard is far past that deadline.
    let hang_guard = Duration::from_secs(30);
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(hang_guard)).unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\n\r\n")
            .unwrap();
        let _ = socket.read(&mut [0]);
    });
    let host = Host::parse("127.0.0.1").unwrap();
    let mut headers_seen = false;
    let started = std::time::Instant::now();
    // Long enough that a loaded PC still gets the headers in; 150 ms was not.
    let result = probe(
        &Request {
            host: &host,
            port,
            target: "probe",
            tls: None,
            timeouts: Timeouts {
                connect: Duration::from_secs(1),
                read: None,
            },
            body_limit: 1,
        },
        &Cancel::default(),
        Duration::from_secs(2),
        &mut |_, _, _| {
            headers_seen = true;
            Ok(())
        },
    );
    assert!(
        headers_seen,
        "the headers came after the probe's deadline: {result:?}"
    );
    assert!(result.is_err(), "{result:?}");
    assert!(
        started.elapsed() < hang_guard / 2,
        "the probe waited for the server: {:?}",
        started.elapsed()
    );
    server.join().unwrap();
}

#[test]
fn connect_attempts_share_the_probe_deadline() {
    // Two addresses that never answer: each attempt spends its whole budget.
    let addresses: [SocketAddr; 2] = [
        "192.0.2.1:47984".parse().unwrap(),
        "192.0.2.2:47984".parse().unwrap(),
    ];
    let mut budgets = Vec::new();
    let started = std::time::Instant::now();
    let deadline = started + Duration::from_millis(150);
    let result = connect_each(
        &addresses,
        Duration::from_secs(3),
        Some(deadline),
        |_, budget| -> std::io::Result<()> {
            budgets.push(budget);
            std::thread::sleep(budget);
            Err(ErrorKind::TimedOut.into())
        },
    );
    assert!(
        matches!(&result, Err(Error::Io(e)) if e.kind() == ErrorKind::TimedOut),
        "{result:?}"
    );
    assert!(
        budgets.iter().sum::<Duration>() <= Duration::from_millis(150),
        "{budgets:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    // Without a deadline every address gets the connect timeout.
    let mut budgets = Vec::new();
    let result = connect_each(
        &addresses,
        Duration::from_secs(3),
        None,
        |_, budget| -> std::io::Result<()> {
            budgets.push(budget);
            Err(ErrorKind::ConnectionRefused.into())
        },
    );
    assert!(matches!(&result, Err(Error::Io(e)) if e.kind() == ErrorKind::ConnectionRefused));
    assert_eq!(budgets, [Duration::from_secs(3); 2]);
}

/// Linux, macOS and Android name the interface of a link-local address: `ip`, `ifconfig` and
/// Android's discovery all give `fe80::1%wlan0`.
// Linux, Android and Apple: Windows numbers its interfaces.
#[cfg(unix)]
#[test]
fn a_link_local_address_takes_the_name_of_its_interface() {
    let loopback = if cfg!(any(target_os = "linux", target_os = "android")) {
        "lo"
    } else {
        "lo0"
    };
    let host = Host::parse(&format!("fe80::1%{loopback}")).unwrap();
    assert_eq!(host.url_host(), "[fe80::1]");
    assert_ne!(host.scope_id, 0);
    let bracketed = Host::parse(&format!("[fe80::1%{}]", host.scope_id)).unwrap();
    assert_eq!(host, bracketed);
}

#[test]
fn hosts_and_queries() {
    assert_eq!(
        Host::parse("192.168.1.2").unwrap().url_host(),
        "192.168.1.2"
    );
    assert_eq!(
        Host::parse("[fe80::1%3]").unwrap(),
        Host {
            name: "fe80::1".into(),
            scope_id: 3,
            route: Arc::default(),
        }
    );
    assert_eq!(Host::parse("fe80::1").unwrap().url_host(), "[fe80::1]");
    assert_eq!(
        Host::parse("::ffff:10.0.0.1").unwrap().url_host(),
        "10.0.0.1"
    );
    assert_eq!(Host::parse("pc.local").unwrap().url_host(), "pc.local");
    assert!(Host::parse("fe80::1%no-such-link").is_err());
    assert_eq!(encode_query("moto g(60)+"), "moto%20g%2860%29%2B");
    let uuid = random_uuid();
    assert_eq!(
        (uuid.len(), &uuid[14..15], uuid.matches('-').count()),
        (36, "4", 4)
    );
}

#[test]
fn the_user_agent_never_names_the_app_version() {
    assert_eq!(user_agent_for("3.2.3"), "Nightjar");
    assert_eq!(user_agent_for("3.0.0-rc.3"), "Nightjar");
    assert_eq!(user_agent_for("3.2\r\nX-Injected: 1"), "Nightjar");
    assert_eq!(user_agent_for(" "), "Nightjar");
    assert_eq!(user_agent_for(""), "Nightjar");
}

#[test]
fn an_empty_post_has_a_zero_length_and_no_media_type() {
    let host = Host::parse("127.0.0.1").unwrap();
    let request = Request {
        host: &host,
        port: 47984,
        target: "power-actions/v1/sleep?token=ab",
        tls: None,
        timeouts: Timeouts {
            connect: Duration::from_secs(1),
            read: None,
        },
        body_limit: 1,
    };
    assert_eq!(
        request_head(&request, Some(Body::empty())),
        "POST /power-actions/v1/sleep?token=ab HTTP/1.1\r\nHost: 127.0.0.1:47984\r\nConnection: close\r\n\
             User-Agent: Nightjar\r\nContent-Length: 0\r\n\r\n"
    );
    let head = request_head(&request, Some(Body::json(b"{}")));
    assert!(
        head.ends_with("Content-Type: application/json\r\nContent-Length: 2\r\n\r\n"),
        "{head}"
    );
    assert!(
        request_head(&request, None)
            .starts_with("GET /power-actions/v1/sleep?token=ab HTTP/1.1\r\n")
    );
    // A shared folder's upload.
    let head = head_with("PUT", &request, Some(("application/octet-stream", 3)));
    assert!(
        head.starts_with("PUT /power-actions/v1/sleep?token=ab HTTP/1.1\r\n"),
        "{head}"
    );
    assert!(
        head.ends_with("Content-Type: application/octet-stream\r\nContent-Length: 3\r\n\r\n"),
        "{head}"
    );
}

#[test]
fn clipboard_response_type_and_unframed_limit_are_preserved() {
    let response = parse(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 3\r\n\r\nabc").unwrap();
    assert_eq!(
        response.content_type.as_deref(),
        Some("text/plain; charset=utf-8")
    );
    let mut bytes = b"HTTP/1.1 200 OK\r\n\r\n".to_vec();
    bytes.extend_from_slice(&[b'x'; 1025]);
    assert!(read_response(&mut bytes.as_slice(), 1024).is_err());
}

/// Bytes no chunk size divides.
fn file(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i * 7 % 251) as u8).collect()
}

/// A plain-TCP host that hands its one connection to `serve`, which returns what it got.
fn host<T: Send + 'static>(
    serve: impl FnOnce(std::net::TcpStream) -> T + Send + 'static,
) -> (u16, std::thread::JoinHandle<T>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    (
        port,
        std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            serve(socket)
        }),
    )
}

/// Reads a request head and, like the host, lets an upload that expects it go on.
fn read_head_of(socket: &mut (impl Read + Write)) -> String {
    let head = read_head_only(socket);
    if head.contains("\r\nExpect: 100-continue\r\n") {
        socket.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").unwrap();
        socket.flush().unwrap();
    }
    head
}

fn read_head_only(socket: &mut impl Read) -> String {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        socket.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    String::from_utf8(head).unwrap()
}

/// Reads a request body until the client stops sending.
fn read_rest(socket: &mut std::net::TcpStream) -> Vec<u8> {
    let mut body = Vec::new();
    let mut chunk = [0; 64 * 1024];
    while let Ok(n @ 1..) = socket.read(&mut chunk) {
        body.extend_from_slice(&chunk[..n]);
    }
    body
}

fn transfer<'a>(host: &'a Host, port: u16, target: &'a str) -> Request<'a> {
    Request {
        host,
        port,
        target,
        tls: None,
        timeouts: Timeouts {
            connect: Duration::from_secs(1),
            read: Some(Duration::from_secs(10)),
        },
        body_limit: 1024,
    }
}

/// Records every progress call.
fn recorder(calls: &mut Vec<(u64, u64)>) -> impl FnMut(u64, u64) + '_ {
    |done, total| calls.push((done, total))
}

/// From 0 to the total, rising by at least `PROGRESS_BYTES` between the ends.
fn assert_progress(calls: &[(u64, u64)], total: u64) {
    assert_eq!(calls.first(), Some(&(0, total)));
    assert_eq!(calls.last(), Some(&(total, total)));
    assert!(calls.iter().all(|call| call.1 == total), "{calls:?}");
    assert!(calls.windows(2).all(|w| w[0].0 < w[1].0), "{calls:?}");
    assert!(
        calls[1..calls.len() - 1]
            .windows(2)
            .all(|w| w[1].0 - w[0].0 >= PROGRESS_BYTES),
        "{calls:?}"
    );
}

#[test]
fn progress_waits_for_both_bytes_and_time_and_always_reports_the_end() {
    let mut calls = Vec::new();
    let mut throttle = Throttle::start(&mut recorder(&mut calls), 1024 * 1024);
    let start = throttle.at;
    let ms = |ms| start + Duration::from_millis(ms);
    // Enough bytes, too soon; then enough time, too few bytes.
    assert!(!throttle.due(PROGRESS_BYTES, ms(50)));
    assert!(!throttle.due(PROGRESS_BYTES - 1, ms(150)));
    assert!(throttle.due(PROGRESS_BYTES, ms(150)));
    // Both again, counted from the last report.
    assert!(!throttle.due(2 * PROGRESS_BYTES - 1, ms(400)));
    assert!(!throttle.due(3 * PROGRESS_BYTES, ms(249)));
    assert!(throttle.due(3 * PROGRESS_BYTES, ms(250)));
    // The end goes out at once, and only once.
    assert!(throttle.due(1024 * 1024, ms(251)));
    assert!(!throttle.due(1024 * 1024, ms(900)));
    assert_eq!(calls, [(0, 1024 * 1024)]);
    // An empty transfer reports only its start.
    let mut calls = Vec::new();
    let mut throttle = Throttle::start(&mut recorder(&mut calls), 0);
    assert!(!throttle.due(0, std::time::Instant::now()));
    assert_eq!(calls, [(0, 0)]);
}

/// Passes bytes through and calls `trip` once `after` of them went by.
struct Trip<T, F: FnMut()> {
    inner: T,
    after: usize,
    trip: Option<F>,
}

impl<T, F: FnMut()> Trip<T, F> {
    fn new(inner: T, after: usize, trip: F) -> Self {
        Self {
            inner,
            after,
            trip: Some(trip),
        }
    }

    fn count(&mut self, n: usize) {
        self.after = self.after.saturating_sub(n);
        if self.after == 0
            && let Some(mut trip) = self.trip.take()
        {
            trip();
        }
    }
}

impl<T: Read, F: FnMut()> Read for Trip<T, F> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(bytes)?;
        self.count(n);
        Ok(n)
    }
}

impl<T: Write, F: FnMut()> Write for Trip<T, F> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(bytes)?;
        self.count(n);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Cancels `transfer` from another thread after `after`.
fn cancel_later(transfer: &Arc<Cancel>, after: Duration) -> std::thread::JoinHandle<()> {
    let transfer = transfer.clone();
    std::thread::spawn(move || {
        std::thread::sleep(after);
        transfer.cancel();
    })
}

/// A TLS host with the test identity's certificate, and the client config that pins it.
fn tls_host<T: Send + 'static>(
    serve: impl FnOnce(StreamOwned<rustls::ServerConnection, std::net::TcpStream>) -> T + Send + 'static,
) -> (u16, Arc<ClientConfig>, std::thread::JoinHandle<T>) {
    let identity = crate::http::identity::tests::fixture();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(identity.certificate_der().to_vec())],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            identity.private_key_pkcs8().to_vec(),
        )),
    )
    .unwrap();
    let client = tls_config(
        identity.certificate_der(),
        identity.certificate_der(),
        identity.private_key_pkcs8(),
    )
    .unwrap();
    let (port, server) = host(move |socket| {
        let mut tls = StreamOwned::new(
            rustls::ServerConnection::new(Arc::new(config)).unwrap(),
            socket,
        );
        while tls.conn.is_handshaking() {
            tls.conn.complete_io(&mut tls.sock).unwrap();
        }
        serve(tls)
    });
    (port, client, server)
}

/// A host that answers a GET with `head` and then `body` in uneven pieces.
fn serve_download(head: String, body: Vec<u8>) -> (u16, std::thread::JoinHandle<String>) {
    host(move |mut socket| {
        let request = read_head_of(&mut socket);
        socket.write_all(head.as_bytes()).unwrap();
        for piece in body.chunks(9973) {
            if socket.write_all(piece).is_err() {
                break;
            }
        }
        request
    })
}

#[test]
fn an_upgraded_connection_carries_writes_larger_than_the_tls_buffer() {
    let host_name = Host::parse("127.0.0.1").unwrap();
    let sent: Vec<u8> = (0..1 << 20).map(|at: usize| (at % 251) as u8).collect();
    let length = sent.len();
    let (port, config, server) = tls_host(move |mut tls| {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            tls.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        tls.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: test/1\r\n\r\n",
        )
        .unwrap();
        let mut got = vec![0; length];
        tls.read_exact(&mut got).unwrap();
        // And back, as large.
        tls.write_all(&got).unwrap();
        tls.flush().unwrap();
        got
    });
    let request = Request {
        host: &host_name,
        port,
        target: "tunnel",
        tls: Some(config),
        timeouts: Timeouts {
            connect: Duration::from_secs(1),
            read: Some(Duration::from_secs(10)),
        },
        body_limit: 1024,
    };
    let Ok(Ok(upgraded)) = upgrade(&request, &[&Cancel::default()], "test/1", &[]) else {
        panic!("no upgrade")
    };
    upgraded.write_all(&sent).unwrap();
    let mut back = vec![0; length];
    upgraded.read_exact(&mut back).unwrap();
    assert!(
        server.join().unwrap() == sent,
        "the host got all of it in order"
    );
    assert!(back == sent, "and the client all of its answer");
}

#[test]
fn an_upgraded_connection_reads_while_a_write_waits_for_the_host() {
    let host_name = Host::parse("127.0.0.1").unwrap();
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let (port, config, server) = tls_host(move |mut tls| {
        read_head_of(&mut tls);
        tls.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: test/1\r\n\r\n",
        )
        .unwrap();
        tls.flush().unwrap();
        // Reads nothing more, so the client's large write fills the buffers and blocks; once
        // that write has started (its bytes arrive), sends while it waits.
        tls.sock
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let started = std::time::Instant::now();
        while tls.sock.peek(&mut [0]).unwrap_or(0) == 0 {
            assert!(
                started.elapsed() < Duration::from_secs(3),
                "the client never wrote"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        tls.write_all(b"hello").unwrap();
        tls.flush().unwrap();
        let _ = finished.recv_timeout(Duration::from_secs(10));
    });
    let request = Request {
        host: &host_name,
        port,
        target: "tunnel",
        tls: Some(config),
        timeouts: Timeouts {
            connect: Duration::from_secs(1),
            read: Some(Duration::from_secs(10)),
        },
        body_limit: 1024,
    };
    let Ok(Ok(upgraded)) = upgrade(&request, &[&Cancel::default()], "test/1", &[]) else {
        panic!("no upgrade")
    };
    let upgraded = Arc::new(upgraded);
    let writing = upgraded.clone();
    let writer = std::thread::spawn(move || writing.write_all(&vec![7; 64 << 20]));
    let reading = upgraded.clone();
    let (got, read) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = [0; 5];
        let _ = got.send(reading.read_exact(&mut bytes).map(|()| bytes));
    });
    let read = read.recv_timeout(Duration::from_secs(3));
    upgraded.close();
    let _ = done.send(());
    assert!(
        writer.join().unwrap().is_err(),
        "the host never read the write"
    );
    server.join().unwrap();
    assert_eq!(
        read.expect("the read waited behind the blocked write")
            .unwrap(),
        *b"hello"
    );
}

#[test]
fn closing_an_upgraded_connection_ends_its_tls_cleanly_and_wakes_a_read() {
    let host_name = Host::parse("127.0.0.1").unwrap();
    let (port, config, server) = tls_host(|mut tls| {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            tls.read_exact(&mut byte).unwrap();
            head.push(byte[0]);
        }
        tls.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: test/1\r\n\r\n",
        )
        .unwrap();
        // A host that sees the end as an error tells the client its device failed.
        tls.read(&mut [0; 16]).map_err(|e| e.kind())
    });
    let request = Request {
        host: &host_name,
        port,
        target: "tunnel",
        tls: Some(config),
        timeouts: Timeouts {
            connect: Duration::from_secs(1),
            read: Some(Duration::from_secs(10)),
        },
        body_limit: 1024,
    };
    let Ok(Ok(upgraded)) = upgrade(&request, &[&Cancel::default()], "test/1", &[]) else {
        panic!("no upgrade")
    };
    let upgraded = Arc::new(upgraded);
    let reading = upgraded.clone();
    let reader = std::thread::spawn(move || reading.read(&mut [0; 16]).map_err(|e| e.kind()));
    std::thread::sleep(Duration::from_millis(100));
    let started = std::time::Instant::now();
    upgraded.close();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        server.join().unwrap(),
        Ok(0),
        "the host reads a close_notify"
    );
    assert!(
        matches!(reader.join().unwrap(), Ok(0) | Err(_)),
        "the blocked read returns"
    );
}

#[test]
fn an_upgraded_connection_handles_small_reads_across_multi_record_chunks() {
    let host_name = Host::parse("127.0.0.1").unwrap();
    let payload: Vec<u8> = (0..40_000usize).map(|i| (i * 17 % 251) as u8).collect();
    let expected = payload.clone();
    let (port, config, server) = tls_host(move |mut tls| {
        read_head_of(&mut tls);
        tls.write_all(
            b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: test/1\r\n\r\n",
        )
        .unwrap();
        tls.write_all(&payload).unwrap();
        tls.flush().unwrap();
        let mut echo = vec![0u8; payload.len()];
        tls.read_exact(&mut echo).unwrap();
        echo
    });
    let request = Request {
        host: &host_name,
        port,
        target: "tunnel",
        tls: Some(config),
        timeouts: Timeouts {
            connect: Duration::from_secs(1),
            read: Some(Duration::from_secs(10)),
        },
        body_limit: 1024,
    };
    let Ok(Ok(upgraded)) = upgrade(&request, &[&Cancel::default()], "test/1", &[]) else {
        panic!("no upgrade")
    };
    let mut got = Vec::with_capacity(expected.len());
    let mut small = [0u8; 48];
    while got.len() < expected.len() {
        let max_read = (expected.len() - got.len()).min(small.len());
        let n = upgraded.read(&mut small[..max_read]).unwrap();
        assert!(n > 0);
        got.extend_from_slice(&small[..n]);
    }
    assert_eq!(got, expected);
    // Multiple small writes reuse the per-connection ciphertext buffer cleanly.
    for chunk in expected.chunks(333) {
        upgraded.write_all(chunk).unwrap();
    }
    assert_eq!(server.join().unwrap(), expected);
}

#[test]
fn tls_server_name_falls_back_to_peer_ip_for_non_dns_lan_names() {
    let v4_peer: SocketAddr = "127.0.0.1:47984".parse().unwrap();
    let v6_peer: SocketAddr = "[::1]:47984".parse().unwrap();
    for bad in ["-bad_host", "GAMING PC", "bad..host", "host_name-"] {
        let host = Host::parse(bad).unwrap();
        assert_eq!(
            tls_server_name(&host, v4_peer),
            ServerName::from(v4_peer.ip()),
            "host {bad}"
        );
        assert_eq!(
            tls_server_name(&host, v6_peer),
            ServerName::from(v6_peer.ip()),
            "host {bad}"
        );
    }
    // Valid DNS names and IP literals keep their direct ServerName.
    let dns = Host::parse("gaming-pc.local").unwrap();
    assert_eq!(
        tls_server_name(&dns, v4_peer),
        ServerName::try_from("gaming-pc.local".to_owned()).unwrap()
    );

    // Real TLS handshake succeeds via `open` even when `request.host.name` is rejected as a DNS name.
    let invalid_dns = Host::parse("-bad_host").unwrap();
    let (port, config, server) = tls_host(|mut tls| {
        let head = read_head_of(&mut tls);
        tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
            .unwrap();
        tls.flush().unwrap();
        head
    });
    let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let abort = Abort::new(&tcp).unwrap();
    let request = Request {
        host: &invalid_dns,
        port,
        target: "serverinfo",
        tls: Some(config),
        timeouts: Timeouts {
            connect: Duration::from_secs(2),
            read: Some(Duration::from_secs(2)),
        },
        body_limit: 1024,
    };
    let head = request_head(&request, None);
    let (mut stream, _peer) = open(
        &request,
        tcp,
        abort,
        Deadline::None,
        Some(Duration::from_secs(2)),
        &head,
        None,
    )
    .unwrap();
    stream.flush().unwrap();
    let response = read_response(&mut *stream, 1024).unwrap();
    assert_eq!(
        (response.status, response.body.as_slice()),
        (200, &b"ok"[..])
    );
    assert!(server.join().unwrap().contains("Host: -bad_host:"));
}

#[test]
fn a_request_without_a_read_limit_notices_a_host_that_vanished() {
    let host = Host::parse("127.0.0.1").unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // Quitting a game and the wait for a typed PIN have no limit; everything else has one.
    for read in [None, Some(Duration::from_secs(2))] {
        let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let socket = tcp.try_clone().unwrap();
        let abort = Abort::new(&tcp).unwrap();
        let request = Request {
            host: &host,
            port,
            target: "cancel",
            tls: None,
            timeouts: Timeouts {
                connect: Duration::from_secs(2),
                read,
            },
            body_limit: 1024,
        };
        let head = request_head(&request, None);
        let write_timeout = Some(Duration::from_secs(2));
        let opened = open(
            &request,
            tcp,
            abort,
            Deadline::None,
            write_timeout,
            &head,
            None,
        );
        assert!(opened.is_ok());
        let asks = socket2::SockRef::from(&socket).keepalive().unwrap();
        assert_eq!(asks, read.is_none(), "read limit {read:?}");
    }
}

#[test]
fn cancellable_connect_handles_loopback_refusal_and_cancellation() {
    // 1. Live loopback listener connects cleanly and produces a working blocking socket.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        sock.write_all(b"hi").unwrap();
    });
    let host = Host::parse("127.0.0.1").unwrap();
    let cancel = Cancel::default();
    let mut tcp =
        connect_with_cancels(&host, port, Duration::from_secs(2), None, &[&cancel]).unwrap();
    let mut buf = [0u8; 2];
    tcp.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, b"hi");
    server.join().unwrap();

    // 2. Pre-cancelled token aborts immediately without blocking.
    cancel.cancel();
    let err =
        connect_with_cancels(&host, port, Duration::from_secs(5), None, &[&cancel]).unwrap_err();
    assert!(matches!(err, Error::Cancelled), "{err:?}");

    // 3. Closed loopback port fails with ConnectionRefused (not TimedOut) and can be cancelled
    //    mid-SYN well before Windows' ~2 s loopback SYN retry finishes.
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed.local_addr().unwrap().port();
    drop(closed);
    let mid_cancel = Arc::new(Cancel::default());
    let trigger = cancel_later(&mid_cancel, Duration::from_millis(50));
    let started = std::time::Instant::now();
    let err = connect_with_cancels(
        &host,
        closed_port,
        Duration::from_secs(5),
        None,
        &[&mid_cancel],
    )
    .unwrap_err();
    trigger.join().unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(600),
        "mid-connect cancellation took too long: {:?}",
        started.elapsed()
    );
    assert!(
        matches!(err, Error::Cancelled)
            || matches!(&err, Error::Io(e) if e.kind() == ErrorKind::ConnectionRefused || e.kind() == ErrorKind::Interrupted),
        "unexpected error on cancelled connect: {err:?}"
    );

    let fresh = Cancel::default();
    let started = std::time::Instant::now();
    let err = connect_with_cancels(&host, closed_port, Duration::from_secs(5), None, &[&fresh])
        .unwrap_err();
    assert!(
        matches!(&err, Error::Io(e) if e.kind() == ErrorKind::ConnectionRefused),
        "expected ConnectionRefused on closed port, got {err:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "closed port connect timed out instead of detecting refusal: {:?}",
        started.elapsed()
    );
}

#[test]
fn happy_eyeballs_falls_back_after_stagger_and_interleaves_families() {
    let v6_a: SocketAddr = "[2001:db8::1]:47984".parse().unwrap();
    let v6_b: SocketAddr = "[2001:db8::2]:47984".parse().unwrap();
    let v4_a: SocketAddr = "192.0.2.1:47984".parse().unwrap();
    assert_eq!(
        interleave_address_families(&[v6_a, v6_b, v4_a]),
        vec![v6_a, v4_a, v6_b]
    );

    // 1. Stalled primary (v6_a) triggers staggered fallback to v4_a after HAPPY_EYEBALLS_DELAY
    //    instead of waiting for the full 3 s connect timeout, and cancels the losing v6_a attempt.
    let (cancelled, v6_cancelled) = std::sync::mpsc::channel();
    let started = std::time::Instant::now();
    let winner = connect_happy_eyeballs_with(
        &[v6_a, v4_a],
        Duration::from_secs(3),
        None,
        &[],
        HAPPY_EYEBALLS_DELAY,
        move |addr, budget, cancel| {
            if addr == v6_a {
                let until = std::time::Instant::now() + budget;
                while std::time::Instant::now() < until {
                    if cancel.is_cancelled() {
                        let _ = cancelled.send(());
                        return Err(std::io::Error::new(ErrorKind::Interrupted, "cancelled"));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(ErrorKind::TimedOut.into())
            } else {
                std::thread::sleep(Duration::from_millis(5));
                Ok(addr)
            }
        },
    )
    .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(winner, v4_a);
    assert!(
        elapsed >= HAPPY_EYEBALLS_DELAY.saturating_sub(Duration::from_millis(30))
            && elapsed < Duration::from_secs(2),
        "expected ~250 ms Happy Eyeballs fallback, took {elapsed:?}"
    );
    // The loser gives up by itself after its 3 s budget, without ever reporting a cancel.
    v6_cancelled
        .recv_timeout(Duration::from_secs(10))
        .expect("losing attempt must be cancelled");

    // 2. Fast error on primary launches secondary immediately without waiting out the stagger.
    let stagger = Duration::from_secs(30);
    let started = std::time::Instant::now();
    let winner = connect_happy_eyeballs_with(
        &[v6_a, v4_a],
        Duration::from_secs(60),
        None,
        &[],
        stagger,
        move |addr, _, _| {
            if addr == v6_a {
                Err(ErrorKind::ConnectionRefused.into())
            } else {
                Ok(addr)
            }
        },
    )
    .unwrap();
    assert_eq!(winner, v4_a);
    assert!(
        started.elapsed() < stagger,
        "fast primary error should fall back immediately, took {:?}",
        started.elapsed()
    );

    // 3. Fast primary answers before stagger: secondary is never attempted.
    let attempts = Arc::new(AtomicU64::new(0));
    let attempts_worker = Arc::clone(&attempts);
    let winner = connect_happy_eyeballs_with(
        &[v6_a, v4_a],
        Duration::from_secs(60),
        None,
        &[],
        stagger,
        move |addr, _, _| {
            attempts_worker.fetch_add(1, Ordering::SeqCst);
            Ok(addr)
        },
    )
    .unwrap();
    assert_eq!(winner, v6_a);
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
}

#[test]
fn an_early_launch_read_timeout_uses_only_the_remaining_budget() {
    use std::cell::Cell;
    let limit = Duration::from_secs(1);
    let elapsed = Cell::new(Duration::from_millis(997));
    let mut reads = 0;
    let error = read_launch_response(
        limit,
        &AtomicBool::new(false),
        || {
            reads += 1;
            Err(std::io::Error::new(ErrorKind::TimedOut, "original timeout"))
        },
        || elapsed.get(),
        |wait| {
            assert_eq!(wait, Duration::from_millis(3));
            elapsed.set(elapsed.get() + wait);
        },
    )
    .unwrap_err();
    assert_eq!(reads, 1);
    assert_eq!(error.to_string(), "original timeout");
    assert_eq!(elapsed.get(), limit);
    assert!(
        super::super::launch_failure(Error::Io(error), elapsed.get(), limit).is_launch_unanswered()
    );
}

#[test]
fn cancelling_a_launch_ends_the_wait_after_an_early_timeout() {
    let aborted = AtomicBool::new(false);
    let mut waits = 0;
    let error = read_launch_response(
        Duration::from_secs(120),
        &aborted,
        || Err(ErrorKind::WouldBlock.into()),
        || Duration::from_secs(1),
        |wait| {
            waits += 1;
            assert_eq!(waits, 1);
            assert!(wait <= Duration::from_millis(15));
            aborted.store(true, Ordering::SeqCst);
        },
    )
    .unwrap_err();
    // The enclosing HTTPS exchange maps the original error to Error::Cancelled.
    assert_eq!(waits, 1);
    assert_eq!(error.kind(), ErrorKind::WouldBlock);
}

#[test]
fn a_completed_launch_read_or_expired_timeout_never_waits() {
    for reply in [
        Ok(1),
        Err(ErrorKind::ConnectionAborted),
        Err(ErrorKind::TimedOut),
    ] {
        let result = read_launch_response(
            Duration::from_secs(1),
            &AtomicBool::new(false),
            || reply.map_err(Into::into),
            || {
                assert_eq!(reply, Err(ErrorKind::TimedOut));
                Duration::from_secs(1)
            },
            |_| panic!("unexpected wait"),
        );
        assert_eq!(result.map_err(|e| e.kind()), reply);
    }
}

fn tailnet_candidate() -> Destination {
    Destination::parse(&serde_json::json!([{
        "id":"1234567890abcdef1234567890abcdef","address":"100.64.1.1:47998"
    }]))
    .pop()
    .unwrap()
}

#[test]
fn pooled_client_retries_a_failed_or_slow_probe_and_rechecks_lost_peers() {
    use crate::hosts::client_pool::HostClientPool;
    let pool = HostClientPool::new(Arc::new(crate::http::identity::tests::fixture()));
    let name = "100.64.1.1";
    let budget = Duration::from_secs(2);
    let (client, generation) = pool.take(name, 47989, 0, None).unwrap();
    let (peer, _) = client
        .host
        .select_route_with(budget, |_| Err(ErrorKind::ConnectionRefused.into()));
    assert!(peer.is_none());
    pool.give_back(name, 47989, None, generation, client);

    let (client, generation) = pool.take(name, 47989, 0, None).unwrap();
    let (port, slow) = host(|mut socket| {
        let mut buf = [0];
        // Wait until the client's read timeout closes the probe socket.
        socket.read_exact(&mut buf).unwrap();
        assert_eq!(socket.read(&mut buf).unwrap(), 0);
    });
    let (peer, _) = client
        .host
        .select_route_with(Duration::from_millis(100), |_| {
            Ok((
                tailnet_candidate(),
                TcpStream::connect(("127.0.0.1", port))?,
            ))
        });
    assert!(peer.is_none());
    slow.join().unwrap();
    pool.give_back(name, 47989, None, generation, client);

    let (client, _) = pool.take(name, 47989, 0, None).unwrap();
    let (port, awake) = host(|mut socket| {
        let mut probe = [1];
        socket.read_exact(&mut probe).unwrap();
        assert_eq!(probe, [0]);
        socket.write_all(b"RLTS1").unwrap();
    });
    let (peer, first) = client.host.select_route_with(budget, |_| {
        Ok((
            tailnet_candidate(),
            TcpStream::connect(("127.0.0.1", port))?,
        ))
    });
    assert_eq!(peer, Some(tailnet_candidate()));
    assert!(first.is_some());
    awake.join().unwrap();

    // A mapped peer vanishes before the next dial. Do not send the rest
    // of an active exchange over a different path, even on a detached client.
    let pin = client.host.pin_route();
    let detached = client.detached();
    assert!(
        matches!(connect(&detached.host, 47989, budget, None), Err(Error::Io(e)) if e.kind() == ErrorKind::NotConnected)
    );
    assert_eq!(client.host.launch_peer(47989), peer);
    drop(pin);
    let (peer, _) = client
        .host
        .select_route_with(budget, |_| Err(ErrorKind::NotConnected.into()));
    assert!(peer.is_none());
}

#[test]
fn pairing_keeps_a_transient_native_fallback_only_until_the_exchange_ends() {
    let host = Host::parse("pc").unwrap();
    let budget = Duration::from_secs(2);
    let pin = host.pin_route();
    let (peer, _) = host.select_route_with(budget, |_| Err(ErrorKind::TimedOut.into()));
    assert!(peer.is_none());
    host.select_route_with(budget, |_| panic!("changed paths during pairing"));
    drop(pin);
    let mut retried = false;
    host.select_route_with(budget, |_| {
        retried = true;
        Err(ErrorKind::TimedOut.into())
    });
    assert!(retried);
}

#[test]
fn a_system_tailnet_peer_leaves_the_entire_client_on_the_native_route() {
    use crate::http::{HostCapabilities, LaunchRequest, LaunchVerb, serverinfo, tests::https_host};
    let (mut client, server) = https_host(2, |head| {
        if head.starts_with("GET /serverinfo?") {
            ("200 OK", serverinfo::tests::RUBYLIGHT.to_owned())
        } else {
            assert!(head.starts_with("GET /launch?"));
            (
                "200 OK",
                r#"<root status_code="200"><gamesession>1</gamesession></root>"#.into(),
            )
        }
    });
    client.host = Host::parse("dual-stack.test").unwrap();
    let candidate = tailnet_candidate();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let system = std::thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        let mut probe = [1];
        tcp.read_exact(&mut probe).unwrap();
        assert_eq!(probe, [0]);
        tcp.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").unwrap();
    });
    let (peer, bridge) = client.host.select_route_with(Duration::from_secs(2), |_| {
        Ok((candidate, TcpStream::connect(address)?))
    });
    assert!(peer.is_none() && bridge.is_none());
    system.join().unwrap();
    client.host.select_route_with(Duration::from_secs(2), |_| {
        panic!("definite native reply was not cached")
    });
    client.server_info_https().unwrap();
    let launch = client
        .launch_with_capabilities(
            LaunchVerb::Launch,
            &LaunchRequest::default(),
            &HostCapabilities::UNKNOWN,
            false,
            Duration::from_secs(5),
        )
        .unwrap()
        .unwrap();
    assert_eq!(launch.stream_address.as_deref(), Some("127.0.0.1"));
    server.join().unwrap();
}

/// The PC's ordinary address also answers here. A start must not go there: its RTSP and media would
/// come from another peer than the one the launch came from.
#[test]
fn a_start_over_the_embedded_tailnet_never_uses_the_ordinary_route() {
    use crate::http::{HostCapabilities, HostClient, LaunchRequest, LaunchVerb};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let identity = crate::http::identity::tests::fixture();
    let client = HostClient::new("127.0.0.1", 47989, Arc::new(identity))
        .unwrap()
        .with_https_port(listener.local_addr().unwrap().port());
    client.pin_server_certificate_der(Some(
        crate::http::identity::tests::fixture()
            .certificate_der()
            .to_vec(),
    ));
    let (port, bridge) = host(|mut socket| {
        socket.read_exact(&mut [0]).unwrap();
        socket.write_all(b"RLTS1").unwrap();
    });
    let (peer, _) = client.host.select_route_with(Duration::from_secs(2), |_| {
        Ok((
            tailnet_candidate(),
            TcpStream::connect(("127.0.0.1", port))?,
        ))
    });
    assert_eq!(peer, Some(tailnet_candidate()));
    bridge.join().unwrap();
    for verb in [LaunchVerb::Launch, LaunchVerb::Resume] {
        // The peer is gone by now, so the first question to it fails, and nothing else is tried.
        let pin = client.host.pin_route();
        assert_eq!(client.host.launch_peer(47989), peer);
        let started = client.launch_with_capabilities(
            verb,
            &LaunchRequest::default(),
            &HostCapabilities::UNKNOWN,
            false,
            Duration::from_secs(5),
        );
        assert!(
            matches!(&started, Err(Error::Io(e)) if e.kind() == ErrorKind::NotConnected),
            "{started:?}"
        );
        let asked = listener.accept().map(|_| ()).map_err(|e| e.kind());
        assert_eq!(asked, Err(ErrorKind::WouldBlock), "{verb:?}");
        drop(pin);
        client.host.select_route_with(Duration::from_secs(2), |_| {
            let (port, _) = host(|mut socket| {
                socket.read_exact(&mut [0]).unwrap();
                socket.write_all(b"RLTS1").unwrap();
            });
            Ok((
                tailnet_candidate(),
                TcpStream::connect(("127.0.0.1", port))?,
            ))
        });
    }
}

/// Slow pieces of a picture, once with its length stated and once chunked.
#[test]
fn clipboard_download_keeps_receiving_past_the_normal_request_deadline() {
    let host_name = Host::parse("127.0.0.1").unwrap();
    let body = [
        b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".as_slice(),
        &1u32.to_be_bytes(),
        &1u32.to_be_bytes(),
    ]
    .concat();
    for chunked in [false, true] {
        let pieces = body.clone();
        let (port, server) = host(move |mut socket| {
            read_head_of(&mut socket);
            let length = if chunked {
                "Transfer-Encoding: chunked"
            } else {
                "Content-Length: 24"
            };
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\n{length}\r\n\r\n"
            )
            .unwrap();
            for piece in pieces.chunks(2) {
                std::thread::sleep(Duration::from_millis(100));
                let piece = if chunked {
                    [b"2\r\n", piece, b"\r\n"].concat()
                } else {
                    piece.to_vec()
                };
                if socket.write_all(&piece).is_err() {
                    return;
                }
            }
            if chunked {
                let _ = socket.write_all(b"0\r\n\r\n");
            }
        });
        let mut request = transfer(&host_name, port, "api/v1/clipboard/blob/id");
        request.timeouts.connect = Duration::from_millis(250);
        request.timeouts.read = Some(Duration::from_millis(650));
        let image = get_while_moving(&request, &Cancel::default(), &Cancel::default()).unwrap();
        assert_eq!(image.body, body, "chunked: {chunked}");
        server.join().unwrap();
    }
}

#[path = "../../../tests/gamestream/ticket.rs"]
mod gamestream_ticket;
