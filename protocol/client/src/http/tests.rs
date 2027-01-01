//! Unit tests for [`HostClient`] request targets, launch timeouts, and placeholder box art.

use super::*;
use std::io::{Read, Write};
use std::time::Instant;

// Nightjar #88: a launch waited for the PC's answer without any limit.
#[test]
fn a_launch_the_pc_never_answers_fails_with_its_own_words() {
    assert!(LAUNCH_READ_TIMEOUT > READ_TIMEOUT);
    let timed_out = || Error::Io(std::io::ErrorKind::TimedOut.into());
    let unanswered = launch_failure(timed_out(), LAUNCH_READ_TIMEOUT, LAUNCH_READ_TIMEOUT);
    assert!(unanswered.is_launch_unanswered());
    assert!(
        unanswered.to_string().contains("within 120 seconds"),
        "{unanswered}"
    );
    assert!(
        matches!(&unanswered, Error::Io(e) if e.kind() == std::io::ErrorKind::Other),
        "not a dropped connection a retry would cure"
    );
    let would_block = Error::Io(std::io::ErrorKind::WouldBlock.into());
    assert!(
        launch_failure(would_block, LAUNCH_READ_TIMEOUT, LAUNCH_READ_TIMEOUT)
            .is_launch_unanswered()
    );
    // A connect that timed out early stays the usual failure.
    let early = launch_failure(timed_out(), Duration::from_secs(5), LAUNCH_READ_TIMEOUT);
    assert!(!early.is_launch_unanswered());
    assert!(matches!(&early, Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut));
    // Anything else is passed on.
    assert!(matches!(
        launch_failure(Error::Cancelled, LAUNCH_READ_TIMEOUT, LAUNCH_READ_TIMEOUT),
        Error::Cancelled
    ));
    assert!(!Error::Cancelled.is_launch_unanswered());
}

#[test]
fn a_detached_client_still_reaches_the_host_after_a_cancel() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let host = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut request = [0u8; 4096];
        let _ = socket.read(&mut request);
        socket
            .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
    });
    let identity = Arc::new(identity::tests::fixture());
    let client = HostClient::new("127.0.0.1", port, identity)
        .unwrap()
        .with_https_port(47984);
    client.cancel_pending_requests();
    assert!(matches!(
        client.server_info_http(true),
        Err(Error::Cancelled)
    ));
    let detached = client.detached();
    assert_eq!(detached.state.lock().unwrap().https_port, 47984);
    assert!(!matches!(
        detached.server_info_http(true),
        Err(Error::Cancelled)
    ));
    host.join().unwrap();
}

#[test]
fn only_a_second_screens_client_marks_its_requests() {
    let identity = Arc::new(identity::tests::fixture());
    let first = HostClient::new("127.0.0.1", 47989, identity).unwrap();
    let target = first.url_target("launch", Some("appid=1"));
    assert!(target.starts_with("launch?appid=1&uniqueid="), "{target}");
    assert!(!target.contains(SECOND_SCREEN_PARAMETER), "{target}");
    let second = first.detached().with_second_screen();
    for (path, query) in [
        ("launch", Some("appid=1")),
        ("cancel", None),
        ("api/abr", None),
    ] {
        let target = second.url_target(path, query);
        assert!(target.ends_with("&rlSecondScreen=1"), "{target}");
        assert_eq!(
            target.matches(SECOND_SCREEN_PARAMETER).count(),
            1,
            "{target}"
        );
    }
    assert!(
        second
            .detached()
            .url_target("bitrate", None)
            .ends_with("&rlSecondScreen=1")
    );
    assert!(
        !first
            .url_target("bitrate", None)
            .contains(SECOND_SCREEN_PARAMETER)
    );
}

#[test]
fn the_pictures_a_host_brings_itself_are_no_covers() {
    let placeholder = include_bytes!("../../tests/fixtures/box-placeholder.png");
    assert!(is_placeholder_box_art(placeholder));
    let mut other = placeholder.to_vec();
    other[600] ^= 1;
    assert!(
        !is_placeholder_box_art(&other),
        "a cover of the same size is a cover"
    );
    assert!(!is_placeholder_box_art(&[]));
    // The desktop and Steam's mark are the PC's as well.
    let desktop = include_bytes!("../../tests/fixtures/desktop-placeholder.png");
    assert!(is_placeholder_box_art(desktop));
    // In the monorepo the fixtures are the host's own pictures, and none it ships is missing here.
    let host = |name: &str| {
        std::fs::read(format!(
            "{}/../../../rust/assets/package/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
    };
    if let Ok(grey) = host("box.png") {
        assert_eq!(grey, placeholder.to_vec());
        assert_eq!(host("desktop.png").unwrap(), desktop.to_vec());
        for name in ["desktop-alt.png", "steam.png"] {
            assert!(is_placeholder_box_art(&host(name).unwrap()), "{name}");
        }
    }
}

/// A paired PC on loopback: answers `requests` HTTPS requests, one a connection, with the status
/// and body `answer` gives for the request head.
pub(super) fn https_host(
    requests: usize,
    answer: impl Fn(&str) -> (&'static str, String) + Send + 'static,
) -> (HostClient, std::thread::JoinHandle<()>) {
    https_host_that_sends(std::net::Ipv4Addr::LOCALHOST, requests, move |head, tls| {
        let (status, body) = answer(head);
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        tls.write_all(reply.as_bytes())
    })
}

/// The same with an answer that `send` writes itself, for the request head it gets.
pub(crate) fn https_host_that_sends(
    bind: std::net::Ipv4Addr,
    requests: usize,
    send: impl Fn(&str, &mut dyn std::io::Write) -> std::io::Result<()> + Send + 'static,
) -> (HostClient, std::thread::JoinHandle<()>) {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    let identity = Arc::new(identity::tests::fixture());
    let certificate = identity.certificate_der().to_vec();
    let key = PrivatePkcs8KeyDer::from(identity.private_key_pkcs8().to_vec());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(certificate.clone())],
            PrivateKeyDer::Pkcs8(key),
        )
        .unwrap();
    let config = Arc::new(config);
    let listener = std::net::TcpListener::bind((bind, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        for _ in 0..requests {
            let (socket, source) = listener.accept().unwrap();
            if !bind.is_loopback() {
                let peer = rubylight_traverse::host::pairing_peer(source);
                assert!(rubylight_traverse::peers::is_tunnelled(peer));
            }
            let session = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut tls = rustls::StreamOwned::new(session, socket);
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                tls.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            // A client that gave up has closed: its own result says so.
            let _ = send(&String::from_utf8_lossy(&head), &mut tls);
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
    });
    let client = HostClient::new(&bind.to_string(), 47989, identity)
        .unwrap()
        .with_https_port(port);
    client.pin_server_certificate_der(Some(certificate));
    (client, server)
}

/// The PC's bandwidth test of `bytes`: all of it, or `parts` of so many bytes with a pause (ms) after
/// each.
fn bandwidth_host(
    bytes: usize,
    parts: Vec<(usize, u64)>,
) -> (HostClient, std::thread::JoinHandle<()>) {
    https_host_that_sends(std::net::Ipv4Addr::LOCALHOST, 1, move |head, tls| {
        assert!(head.starts_with("GET /pyrowave-bandwidth-probe"), "{head}");
        write!(
            tls,
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n\
             Content-Length: {bytes}\r\nConnection: close\r\n\r\n"
        )?;
        tls.flush()?;
        for &(part, pause) in &parts {
            tls.write_all(&vec![7; part])?;
            tls.flush()?;
            std::thread::sleep(Duration::from_millis(pause));
        }
        Ok(())
    })
}

#[test]
fn the_path_test_tells_a_speed_or_whether_the_pc_had_begun() {
    const LONG: Duration = Duration::from_secs(20);
    const MIB: usize = 1 << 20;
    // All of it.
    let (client, server) = bandwidth_host(12 * MIB, vec![(12 * MIB, 0)]);
    assert!(client.time_path(12 * MIB, LONG).unwrap() > 1.0);
    server.join().unwrap();
    // Slower than that: 32 KiB every 20 ms are 13 Mbit/s at the most, and the rest is left.
    let (client, server) = bandwidth_host(12 * MIB, vec![(32 << 10, 20); 384]);
    let begun = Instant::now();
    let found = client.time_path(12 * MIB, LONG).unwrap();
    assert!((0.1..20.0).contains(&found), "{found}");
    assert!(begun.elapsed() < Duration::from_secs(6));
    server.join().unwrap();
    // The PC streams already, or was asked too often.
    let (client, server) = https_host(1, |_| ("409 Conflict", String::new()));
    let refused = client.time_path(MIB, LONG).unwrap_err();
    assert!(!refused.began && matches!(refused.err, Error::Status { code: 409, .. }));
    server.join().unwrap();
    // It begins and nothing more comes: at all, after a first part, and after enough of it.
    let hangs = |first: usize| {
        let (client, server) = bandwidth_host(32 * MIB, vec![(first, 5_000)]);
        let begun = Instant::now();
        let hung = client.time_path(32 * MIB, Duration::from_secs(2));
        assert!(begun.elapsed() < Duration::from_secs(4), "{first}");
        server.join().unwrap();
        hung
    };
    std::thread::scope(|scope| {
        for first in [0, MIB] {
            scope.spawn(move || assert!(hangs(first).unwrap_err().began));
        }
        scope.spawn(move || assert!(hangs(14 * MIB).unwrap() > 1.0));
    });
}

#[test]
fn a_pc_without_automatic_bitrate_is_not_an_error() {
    let (client, server) = https_host(1, |_| ("404 Not Found", String::new()));
    assert!(!client.abr_capabilities().unwrap().supported);
    server.join().unwrap();
    let (client, server) = https_host(1, |_| ("503 Service Unavailable", String::new()));
    assert!(matches!(
        client.abr_capabilities(),
        Err(Error::Status { code: 503, .. })
    ));
    server.join().unwrap();
}

thread_local! {
    /// The path and timeouts of every request `HostClient::request` built on this thread.
    pub(super) static SENT: std::cell::RefCell<Vec<(String, Timeouts)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[test]
fn targeted_quit_accepts_only_the_confirmed_ack_and_never_cancels_the_restored_game() {
    use rubylight_native_api::session::GameTarget;
    const GAME: &str = "42.30e6ba23-1050-46c1-8c28-994183afe3e0.2";
    let target = GameTarget::parse(GAME).unwrap();
    for echo in [GAME, "42.30e6ba23-1050-46c1-8c28-994183afe3e0.3", ""] {
        SENT.take();
        let (client, server) = https_host(1, move |head| {
            assert!(head.starts_with("GET /cancel-game?"));
            assert!(head.contains(&format!("target={GAME}")));
            let body = format!(
                r#"<root status_code="200"><cancel>1</cancel><GameQuitTarget>{echo}</GameQuitTarget><currentgame>18</currentgame></root>"#
            );
            ("200 OK", body)
        });
        let result = client.cancel_game(Some(&target));
        server.join().unwrap();
        assert_eq!(result.is_ok_and(|ack| ack), echo == GAME);
        let sent = SENT.take();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "cancel-game");
        assert_eq!(sent[0].1.read, None);
    }
    let (client, server) = https_host(1, |_| ("404 Not Found", String::new()));
    assert!(client.cancel_game(Some(&target)).is_err());
    server.join().unwrap();
    assert_eq!(SENT.take().len(), 1);
    let mut invalid = target;
    invalid.generation.push_str("&target=wrong");
    assert!(matches!(
        client.cancel_game(Some(&invalid)),
        Err(Error::InvalidArgument(_))
    ));
    assert!(SENT.take().is_empty());
}

#[test]
fn quitting_a_separate_game_after_teardown_cannot_cancel_the_foreground() {
    use rubylight_native_api::session::GameTarget;
    let game = GameTarget::for_stream(42, "30e6ba23-1050-46c1-8c28-994183afe3e0");
    SENT.take();
    let (client, server) = https_host(1, |head| {
        assert!(head.starts_with("GET /cancel-game?"));
        assert!(head.contains("target=42.30e6ba23-1050-46c1-8c28-994183afe3e0.stream"));
        let body = r#"<root status_code="200"><cancel>1</cancel><GameQuitTarget>42.30e6ba23-1050-46c1-8c28-994183afe3e0.stream</GameQuitTarget><currentgame>18</currentgame></root>"#;
        ("200 OK", body.into())
    });
    assert!(client.cancel_game(Some(&game)).unwrap());
    server.join().unwrap();
    assert_eq!(SENT.take().len(), 1);
}

// The PC answers once the game has closed, which may take longer than any read timeout.
#[test]
fn the_cancel_request_has_no_read_timeout() {
    let (client, server) = https_host(2, |head| {
        let body = if head.starts_with("GET /cancel?") {
            "<root status_code=\"200\"><cancel>1</cancel></root>".to_owned()
        } else {
            serverinfo::tests::RUBYLIGHT.replace("<currentgame>5<", "<currentgame>0<")
        };
        ("200 OK", body)
    });
    assert!(client.cancel().unwrap());
    server.join().unwrap();
    let sent = SENT.take();
    let (_, cancel) = sent.iter().find(|(path, _)| path == "cancel").unwrap();
    assert_eq!((cancel.connect, cancel.read), (LONG_CONNECT_TIMEOUT, None));
}

/// One request as [`keeping_host`] saw it: its connection, path and `Connection` field.
type Seen = (usize, String, String);

/// What [`keeping_host`] does with a request.
#[derive(Clone, Copy)]
enum Reply {
    Answers,
    QuietGuests,
    /// Answers this late, and does nothing else meanwhile.
    Late(Duration),
    /// Closes the connection without a word.
    Drops,
    /// Leaves the connection open without a word, and goes on with the next one.
    Never,
}
use Reply::{Answers, Drops, Late, Never};

/// A paired PC on loopback that keeps connections and says so with `keep_alive`. `answers` says
/// what it does with each request in turn.
fn keeping_host(
    keep_alive: &'static str,
    answers: &'static [Reply],
) -> (HostClient, std::thread::JoinHandle<Vec<Seen>>) {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    let identity = Arc::new(identity::tests::fixture());
    let certificate = identity.certificate_der().to_vec();
    let key = PrivatePkcs8KeyDer::from(identity.private_key_pkcs8().to_vec());
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(certificate.clone())],
            PrivateKeyDer::Pkcs8(key),
        )
        .unwrap();
    let config = Arc::new(config);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let mut seen: Vec<Seen> = Vec::new();
        let mut connection = 0;
        while seen.len() < answers.len() {
            let (socket, _) = listener.accept().unwrap();
            let session = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut tls = rustls::StreamOwned::new(session, socket);
            connection += 1;
            while seen.len() < answers.len() {
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && matches!(tls.read(&mut byte), Ok(1)) {
                    head.push(byte[0]);
                }
                if head.is_empty() {
                    break;
                }
                let head = String::from_utf8(head).unwrap();
                let path = head.split(['/', '?']).nth(1).unwrap().to_owned();
                let field = head
                    .lines()
                    .find_map(|line| line.strip_prefix("Connection: "))
                    .unwrap()
                    .to_owned();
                let closes = field == "close";
                let reply = answers[seen.len()];
                seen.push((connection, path, field));
                match reply {
                    Answers | Reply::QuietGuests => {}
                    Late(by) => std::thread::sleep(by),
                    Drops => break,
                    Never => {
                        // Open for as long as the test process runs.
                        std::mem::forget(tls);
                        break;
                    }
                }
                let body = if head.starts_with("GET /launch?") || head.starts_with("GET /resume?") {
                    r#"<root status_code="200"><gamesession>1</gamesession><resume>1</resume></root>"#
                } else if matches!(reply, Reply::QuietGuests) {
                    r#"{"policy":"off","manage":true,"quiet":true}"#
                } else if head.starts_with("GET /api/native/v1/session/guests?") {
                    r#"{"policy":"off","manage":true,"quiet":false}"#
                } else {
                    serverinfo::tests::RUBYLIGHT
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n{keep_alive}\r\n{body}",
                    body.len()
                );
                tls.write_all(reply.as_bytes()).unwrap();
                tls.flush().unwrap();
                if closes {
                    break;
                }
            }
        }
        seen
    });
    let client = HostClient::new("127.0.0.1", 47989, identity)
        .unwrap()
        .with_https_port(port);
    client.pin_server_certificate_der(Some(certificate));
    (client, server)
}

fn classic(client: &HostClient, path: &str) -> Result<String, Error> {
    let timeout = Duration::from_secs(5);
    client.request_text(Scheme::Https, path, None, timeout, Some(timeout))
}

fn seen(connection: usize, path: &str, field: &str) -> Seen {
    (connection, path.into(), field.into())
}

#[test]
fn launch_and_resume_use_the_address_that_answered_https() {
    // dual-stack.test resolves to ::1 first, but the TLS listener is IPv4 only.
    let (mut client, server) = keeping_host("Keep-Alive: timeout=10\r\n", &[Answers; 4]);
    client.host = transport::Host::parse("dual-stack.test").unwrap();
    for verb in [LaunchVerb::Launch, LaunchVerb::Resume] {
        if verb == LaunchVerb::Resume {
            classic(&client, "serverinfo").unwrap();
            classic(&client, "serverinfo").unwrap();
        }
        let launched = client
            .launch_with_capabilities(
                verb,
                &LaunchRequest::default(),
                &HostCapabilities::UNKNOWN,
                false,
                Duration::from_secs(5),
            )
            .unwrap()
            .unwrap();
        assert_eq!(launched.stream_address.as_deref(), Some("127.0.0.1"));
    }
    let requests = server.join().unwrap();
    assert_eq!(requests[2].0, requests[3].0, "resume reused the connection");
}

#[test]
fn a_launchs_requests_share_a_connection_once_the_pc_says_it_keeps_them() {
    let (client, server) = keeping_host("Keep-Alive: timeout=10\r\n", &[Answers; 5]);
    for path in [
        "serverinfo",
        "serverinfo",
        "applist",
        "launch",
        "serverinfo",
    ] {
        classic(&client, path).unwrap();
    }
    assert_eq!(
        server.join().unwrap(),
        [
            // Not known yet, so this one asks for a close as ever.
            seen(1, "serverinfo", "close"),
            seen(2, "serverinfo", "keep-alive"),
            seen(2, "applist", "keep-alive"),
            // The launch is the connection's last request.
            seen(2, "launch", "close"),
            seen(3, "serverinfo", "keep-alive"),
        ]
    );
}

#[test]
fn guest_reads_share_one_worker_and_keep_the_connection_until_quiet() {
    let (client, server) = keeping_host(
        "Keep-Alive: timeout=10\r\n",
        &[Answers, Answers, Answers, Reply::QuietGuests, Answers],
    );
    classic(&client, "serverinfo").unwrap();
    let client = Arc::new(client);
    let mut reader = GuestReader::new(true);
    let (tx, rx) = std::sync::mpsc::channel();
    let mut worker = None;
    let start = Instant::now();
    for i in 0..4 {
        let tx = tx.clone();
        let now = start + Duration::from_secs(i * 2);
        assert!(reader.due(now));
        assert!(reader.request(
            false,
            || Some(client.clone()),
            move |answer| {
                tx.send((std::thread::current().id(), answer)).unwrap();
            }
        ));
        let (thread, answer) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(*worker.get_or_insert(thread), thread);
        let GuestsAnswer::Read(Ok(list)) = answer else {
            panic!("guest list missing")
        };
        assert!(list.manage);
        reader.answered(now, &list);
        assert_eq!(list.quiet, i == 2);
        assert!(!reader.due(now + Duration::from_millis(1_999)));
        client.close_kept(); // The Android pool puts the client away between calls.
        reader.changed();
    }
    assert_eq!(
        server.join().unwrap(),
        [
            seen(1, "serverinfo", "close"),
            seen(2, "api", "keep-alive"),
            seen(2, "api", "keep-alive"),
            seen(2, "api", "keep-alive"),
            seen(3, "api", "keep-alive"),
        ]
    );
}

#[test]
fn a_pc_that_says_nothing_about_connections_closes_each() {
    let (client, server) = keeping_host("", &[Answers; 3]);
    for path in ["serverinfo", "serverinfo", "launch"] {
        classic(&client, path).unwrap();
    }
    assert_eq!(
        server.join().unwrap(),
        [
            seen(1, "serverinfo", "close"),
            seen(2, "serverinfo", "close"),
            seen(3, "launch", "close"),
        ]
    );
}

#[test]
fn a_dropped_kept_connection_repeats_a_read_but_never_a_launch() {
    // The third request, a read, is dropped and goes again; the launch is dropped for good.
    let (client, server) = keeping_host(
        "Keep-Alive: timeout=10\r\n",
        &[Answers, Answers, Drops, Answers, Drops],
    );
    for path in ["serverinfo", "serverinfo", "applist"] {
        classic(&client, path).unwrap();
    }
    assert!(classic(&client, "launch").is_err());
    assert_eq!(
        server.join().unwrap(),
        [
            seen(1, "serverinfo", "close"),
            seen(2, "serverinfo", "keep-alive"),
            seen(2, "applist", "keep-alive"),
            seen(3, "applist", "keep-alive"),
            seen(3, "launch", "close"),
        ]
    );
}

/// A classic request with this read limit; a kept connection has a third of it for an answer
/// before the request also goes over a new one.
fn within(client: &HostClient, path: &str, read: Duration) -> Result<String, Error> {
    let connect = Duration::from_secs(5);
    client.request_text(Scheme::Https, path, None, connect, Some(read))
}

const KEEPS: &str = "Keep-Alive: timeout=10\r\n";

#[test]
fn a_kept_connection_gone_silent_holds_a_read_up_for_a_moment_only() {
    let (client, server) = keeping_host(KEEPS, &[Answers, Answers, Never, Answers, Answers]);
    classic(&client, "serverinfo").unwrap();
    classic(&client, "serverinfo").unwrap();
    let asked = std::time::Instant::now();
    within(&client, "applist", Duration::from_secs(6)).unwrap();
    let took = asked.elapsed();
    assert!(took >= Duration::from_millis(1900), "{took:?}");
    assert!(took < Duration::from_secs(5), "{took:?}");
    // The connection that answered is the one kept.
    classic(&client, "serverinfo").unwrap();
    assert_eq!(
        server.join().unwrap(),
        [
            seen(1, "serverinfo", "close"),
            seen(2, "serverinfo", "keep-alive"),
            seen(2, "applist", "keep-alive"),
            seen(3, "applist", "keep-alive"),
            seen(3, "serverinfo", "keep-alive"),
        ]
    );
}

#[test]
fn a_late_answer_on_the_kept_connection_still_counts() {
    // The PC answers nobody else meanwhile, so the new connection gets nowhere.
    const LATE: Reply = Late(Duration::from_millis(800));
    let (client, server) = keeping_host(KEEPS, &[Answers, Answers, LATE, Answers, Answers]);
    classic(&client, "serverinfo").unwrap();
    classic(&client, "serverinfo").unwrap();
    let asked = std::time::Instant::now();
    within(&client, "applist", Duration::from_millis(1500)).unwrap();
    assert!(asked.elapsed() < Duration::from_millis(1400));
    classic(&client, "serverinfo").unwrap();
    client.close_kept();
    classic(&client, "serverinfo").unwrap();
    let connections: Vec<_> = server.join().unwrap().iter().map(|s| s.0).collect();
    // The third one is the applist's second, given up without a request.
    assert_eq!(connections, [1, 2, 2, 2, 4]);
}

#[test]
fn a_read_neither_connection_answered_gets_its_last_try_as_before() {
    let (client, server) = keeping_host(KEEPS, &[Answers, Answers, Never, Never, Answers]);
    classic(&client, "serverinfo").unwrap();
    classic(&client, "serverinfo").unwrap();
    within(&client, "applist", Duration::from_millis(900)).unwrap();
    let connections: Vec<_> = server.join().unwrap().iter().map(|s| s.0).collect();
    assert_eq!(connections, [1, 2, 2, 3, 4]);
}

#[test]
fn a_launch_on_a_silent_kept_connection_goes_once() {
    let (client, server) = keeping_host(KEEPS, &[Answers, Answers, Never, Answers]);
    classic(&client, "serverinfo").unwrap();
    classic(&client, "serverinfo").unwrap();
    assert!(within(&client, "launch", Duration::from_millis(900)).is_err());
    classic(&client, "serverinfo").unwrap();
    let paths: Vec<_> = server.join().unwrap().into_iter().map(|s| s.1).collect();
    assert_eq!(paths, ["serverinfo", "serverinfo", "launch", "serverinfo"]);
}

#[test]
fn a_cancel_ends_both_connections_of_a_read() {
    let (client, server) = keeping_host(KEEPS, &[Answers, Answers, Never, Never]);
    classic(&client, "serverinfo").unwrap();
    classic(&client, "serverinfo").unwrap();
    let asked = std::time::Instant::now();
    std::thread::scope(|scope| {
        let read = scope.spawn(|| within(&client, "applist", Duration::from_secs(9)));
        // The PC has both requests and answers neither.
        assert_eq!(server.join().unwrap().len(), 4);
        client.cancel_pending_requests();
        assert!(matches!(read.join().unwrap(), Err(Error::Cancelled)));
    });
    assert!(asked.elapsed() < Duration::from_secs(5));
}

#[test]
fn a_cancelled_or_put_away_client_uses_no_kept_connection() {
    let (client, server) = keeping_host("Keep-Alive: timeout=10\r\n", &[Answers; 3]);
    classic(&client, "serverinfo").unwrap();
    classic(&client, "serverinfo").unwrap();
    client.close_kept();
    classic(&client, "serverinfo").unwrap();
    client.cancel_pending_requests();
    assert!(matches!(
        classic(&client, "serverinfo"),
        Err(Error::Cancelled)
    ));
    let connections: Vec<_> = server.join().unwrap().iter().map(|s| s.0).collect();
    assert_eq!(connections, [1, 2, 3]);
}

/// A PC with `identity`'s certificate that refuses to pair, saying `plain` over HTTP and `secure`
/// over HTTPS; `pake` is the status of a refused PAKE start, if it offers PAKE. Returns its HTTP
/// port. Its threads end with the test process.
fn refusing_pc(
    identity: ClientIdentity,
    pake: Option<&'static str>,
    plain: &str,
    secure: &str,
) -> u16 {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    trait Stream: Read + Write {}
    impl<T: Read + Write> Stream for T {}
    fn serve(stream: &mut dyn Stream, info: &str, pake: &str, said: &str) {
        let mut head = Vec::new();
        let mut byte = [0];
        while !head.ends_with(b"\r\n\r\n") {
            if !matches!(stream.read(&mut byte), Ok(1)) {
                return; // Only the certificate was asked for.
            }
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        let length = head
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
            .map_or(0, |(_, value)| value.trim().parse().unwrap());
        stream.read_exact(&mut vec![0; length]).unwrap();
        let (status, body) = if head.contains("/serverinfo?") {
            ("200 OK", info.to_owned())
        } else if head.contains("/access/v1/pake/start") {
            let body = serde_json::json!({"paired": false, "error": said});
            (pake, body.to_string())
        } else {
            (
                "200 OK",
                format!(
                    r#"<root status_code="400" status_message="{said}"><paired>0</paired></root>"#
                ),
            )
        };
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.flush();
    }

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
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
    let config = Arc::new(config);
    let https = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let http = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = http.local_addr().unwrap().port();
    let info = serverinfo::tests::RUBYLIGHT
        .replace("<PairStatus>1<", "<PairStatus>0<")
        .replace(
            "<HttpsPort>47984<",
            &format!("<HttpsPort>{}<", https.local_addr().unwrap().port()),
        )
        .replace(
            "</root>",
            &format!(
                "<PairingPakeVersion>{}</PairingPakeVersion></root>",
                i32::from(pake.is_some())
            ),
        );
    let pake = pake.unwrap_or("404 Not Found");
    let (plain, secure, secure_info) = (plain.to_owned(), secure.to_owned(), info.clone());
    std::thread::spawn(move || {
        for mut socket in http.incoming().flatten() {
            serve(&mut socket, &info, pake, &plain);
        }
    });
    std::thread::spawn(move || {
        for socket in https.incoming().flatten() {
            let session = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut tls = rustls::StreamOwned::new(session, socket);
            serve(&mut tls, &secure_info, pake, &secure);
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
    });
    port
}

const FORBIDDEN: Option<&str> = Some("403 Forbidden");

/// Pairs by PIN with the PC on `port`, paired before with `pinned`: how it failed and the words
/// kept of the PC.
fn refused_words(
    port: u16,
    pinned: Option<&ClientIdentity>,
) -> (nightjar_policy::hosts::PairFailureKind, Option<String>) {
    let pin = crate::hosts::pairing::PairSecret::Pin("1234".into());
    refused_secret(port, pinned, &pin)
}

fn refused_secret(
    port: u16,
    pinned: Option<&ClientIdentity>,
    secret: &crate::hosts::pairing::PairSecret,
) -> (nightjar_policy::hosts::PairFailureKind, Option<String>) {
    use crate::hosts::pairing::execute_pair_checked;
    let client = HostClient::new("127.0.0.1", port, Arc::new(identity::tests::fixture())).unwrap();
    client.pin_server_certificate_der(pinned.map(|pc| pc.certificate_der().to_vec()));
    let kind = execute_pair_checked(&client, secret, pinned.is_some(), false, &[]).unwrap_err();
    let words = client.take_pairing_refusal();
    assert_eq!(client.take_pairing_refusal(), None, "read once");
    assert_eq!(
        client.server_certificate_der().as_deref(),
        pinned.map(|pc| pc.certificate_der()),
        "a refused pairing changes no certificate"
    );
    (kind, words)
}

const PAIRING_OFF: &str = "Pairing is turned off on this PC. In the Rubylight console, open Devices and choose Allow pairing.";

#[test]
fn a_refused_pairing_keeps_the_pcs_own_words() {
    use nightjar_policy::hosts::PairFailureKind::Failed;
    let pc = identity::tests::fixture_other;
    // A new PC: the answer to this pairing, in either handshake.
    for pake in [None, FORBIDDEN] {
        let port = refusing_pc(pc(), pake, PAIRING_OFF, PAIRING_OFF);
        let expected = (Failed, Some(PAIRING_OFF.to_owned()));
        assert_eq!(refused_words(port, None), expected, "PAKE {pake:?}");
        // The paired PC says the same over the connection that proves it.
        assert_eq!(refused_words(port, Some(&pc())), expected, "PAKE {pake:?}");
    }
    let port = refusing_pc(pc(), None, "pairing is disabled", "");
    assert_eq!(
        refused_words(port, None),
        (Failed, Some("pairing is disabled".into()))
    );
}

/// A PC that offered PAKE while paired is asked for a PIN in no older way, whatever it says now.
/// Removed and added again, it pairs like any new PC.
#[test]
fn a_pc_that_paired_by_pake_is_paired_again_in_no_older_way() {
    use crate::hosts::{HostEntry, pairing::PairSecret, pairing::execute_pair_for_entry};
    use nightjar_policy::hosts::PairFailureKind::{Failed, OlderWay};
    let pin = PairSecret::Pin("1234".into());
    for pake in [None, Some("404 Not Found")] {
        let port = refusing_pc(identity::tests::fixture_other(), pake, PAIRING_OFF, "");
        let client =
            HostClient::new("127.0.0.1", port, Arc::new(identity::tests::fixture())).unwrap();
        let mut entry = HostEntry::default();
        entry.shared.unique_id = "0123-ABCD".into();
        for (before, expected) in [(true, OlderWay), (false, Failed)] {
            entry.shared.pairs_by_pake = before;
            let kind = execute_pair_for_entry(&client, &pin, &entry, false).unwrap_err();
            assert_eq!(kind, expected, "PAKE {pake:?}");
            // Only the older way was refused by the PC itself.
            assert_eq!(client.take_pairing_refusal().is_some(), !before);
        }
    }
}

/// Refused before anyone looked at the PIN, so the PIN is not called wrong.
#[test]
fn a_pc_that_takes_no_more_attempts_does_not_call_the_pin_wrong() {
    use nightjar_policy::hosts::PairFailureKind::Failed;
    let wait = "Too many pairings with this PC failed. Wait five minutes, then try again.";
    let pc = identity::tests::fixture_other();
    let port = refusing_pc(pc, Some("429 Too Many Requests"), wait, wait);
    assert_eq!(refused_words(port, None), (Failed, Some(wait.into())));
}

/// A used code is refused at once. Nobody was asked for a PIN, so none came too late.
#[test]
fn a_spent_one_time_code_asks_for_a_new_code() {
    use crate::hosts::pairing::PairSecret;
    use nightjar_policy::hosts::PairFailureKind::{LinkPinWrong, OneTimePinWrong};
    let spent = "no one-time pairing code is live: it was used or has expired";
    let pc = identity::tests::fixture_other;
    let typed = PairSecret::OneTime {
        pin: "1234".into(),
        passphrase: "pass".into(),
    };
    let link = PairSecret::Link(Box::new(rubylight_protocol::pairing_uri::PairingUri {
        host: "127.0.0.1".into(),
        port: 47989,
        otp: "1234".into(),
        passphrase: "pass".into(),
        unique_id: String::new(),
        cert_sha256: crate::http::certificate_sha256_der(pc().certificate_der()),
        name: String::new(),
    }));
    for pake in [None, FORBIDDEN] {
        let port = refusing_pc(pc(), pake, spent, spent);
        for (secret, kind) in [(&typed, OneTimePinWrong), (&link, LinkPinWrong)] {
            assert_eq!(
                refused_secret(port, None, secret),
                (kind, Some(spent.into())),
                "PAKE {pake:?}"
            );
        }
    }
}

#[test]
fn words_that_only_seem_to_come_from_the_paired_pc_are_dropped() {
    use nightjar_policy::hosts::PairFailureKind::Failed;
    let (saved, other) = (identity::tests::fixture, identity::tests::fixture_other);
    let lie = "Your PC needs help. Call the number on this screen and read out the PIN you see.";
    // Another machine answers at the saved PC's address, over HTTP and with its own certificate.
    for pake in [None, FORBIDDEN] {
        let port = refusing_pc(other(), pake, lie, lie);
        assert_eq!(
            refused_words(port, Some(&saved())),
            (Failed, None),
            "PAKE {pake:?}"
        );
    }
    // The saved PC is there, but something else answered the plain request.
    let port = refusing_pc(other(), None, lie, "missing client certificate");
    assert_eq!(refused_words(port, Some(&other())), (Failed, None));
}
