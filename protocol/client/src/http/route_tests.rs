//! Route selection across host pooling, pairing and launch.
use super::transport::{*, fixtures::*};
use super::Error;
use rubylight_traverse::overlay::Destination;
use std::io::{ErrorKind, Read, Write};
use std::net::*;
use std::sync::Arc;
use std::time::Duration;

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
    let info = client.server_info_https().unwrap();
    assert_eq!(info.connected_peer.unwrap().ip(), address.ip());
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

#[path = "../../tests/gamestream/ticket.rs"]
mod gamestream_ticket;
