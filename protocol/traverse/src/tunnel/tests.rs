//! Loopback tunnel transport, idle wake, and address allocation tests.

use super::*;
use crate::record::Keys;

/// A device and a host tunnel on loopback, punching each other through real sockets: an HTTP
/// exchange and a media datagram go through both ways.
#[test]
fn a_device_reaches_the_hosts_tcp_and_media_ports_through_the_tunnel() {
    reaches_the_host_at([127, 0, 0, 1].into());
}

/// A host that listens on IPv6 only (`address_family = ipv6`).
#[test]
fn a_device_reaches_a_host_that_listens_on_ipv6_only() {
    let address = IpAddr::V6(std::net::Ipv6Addr::LOCALHOST);
    if UdpSocket::bind((address, 0)).is_ok() {
        reaches_the_host_at(address);
    }
}

fn reaches_the_host_at(address: IpAddr) {
    // The "host's" services: an echo server on TCP and a UDP echo for video.
    let service = TcpListener::bind((address, 0)).unwrap();
    let video = UdpSocket::bind((address, 0)).unwrap();
    let ports = Ports {
        http: service.local_addr().unwrap().port(),
        video: video.local_addr().unwrap().port(),
        ..Ports::default()
    };
    // The services answer only a peer registered as tunnelled: the tunnel connects from
    // `address` here, as a host bound to one address connects from that address, and must
    // still never look like a program on this PC.
    thread::spawn(move || {
        for connection in service.incoming() {
            let mut connection = connection.unwrap();
            let tunnelled = crate::peers::is_tunnelled(connection.peer_addr().unwrap());
            let mut request = [0u8; 4];
            connection.read_exact(&mut request).unwrap();
            connection
                .write_all(if tunnelled { b"pong" } else { b"locl" })
                .unwrap();
        }
    });
    thread::spawn(move || {
        let mut buffer = [0u8; 64];
        let (length, from) = video.recv_from(&mut buffer).unwrap();
        if crate::peers::is_tunnelled(from) {
            video.send_to(&buffer[..length], from).unwrap();
        } else {
            video.send_to(b"local", from).unwrap();
        }
    });

    let keys = Keys::new([5; 32]).path(&[1; 16], &[2; 16]);
    let host_node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let device_node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let host = Tunnel::start(
        host_node.clone(),
        Role::Host,
        keys,
        [2; 16],
        vec![device_node.local_addr().unwrap()],
        Bridge::Host {
            service: address,
            source: address,
            ports,
            device: "test device".into(),
        },
    )
    .unwrap();
    // The device binds the host's ports on its own loopback address; the test's services
    // hold them on 127.0.0.1, so it takes another.
    let local = bindable_loopback("127.0.0.2".parse().unwrap());
    if local == IpAddr::from([127, 0, 0, 1]) {
        return; // A system without 127/8 (macOS): nothing to test here.
    }
    let device = Tunnel::start(
        device_node.clone(),
        Role::Client,
        keys,
        [2; 16],
        vec![host_node.local_addr().unwrap()],
        Bridge::Device { local, ports },
    )
    .unwrap();
    let (h, d) = (host.clone(), device.clone());
    host_node.set_handler(Box::new(move |datagram, from| h.receive(datagram, from)));
    device_node.set_handler(Box::new(move |datagram, from| d.receive(datagram, from)));
    for _ in 0..100 {
        if matches!(device.state(), State::Connected(_))
            && matches!(host.state(), State::Connected(_))
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        matches!(device.state(), State::Connected(_)),
        "{:?}",
        device.state()
    );

    let mut tcp = TcpStream::connect((local, ports.http)).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    tcp.write_all(b"ping").unwrap();
    let mut reply = [0u8; 4];
    tcp.read_exact(&mut reply).unwrap();
    assert_eq!(&reply, b"pong");

    let client = UdpSocket::bind((local, 0)).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    client.send_to(b"frame", (local, ports.video)).unwrap();
    let mut buffer = [0u8; 64];
    let (length, _) = client.recv_from(&mut buffer).unwrap();
    assert_eq!(&buffer[..length], b"frame");

    device.close("test over");
    for _ in 0..50 {
        if host.is_closed() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(host.is_closed());
    host_node.stop();
    device_node.stop();
}

/// A connected path with nothing to send sleeps until its keepalive, instead of going
/// round 50 times a second.
#[test]
fn an_idle_path_sleeps_until_its_next_deadline() {
    let keys = Keys::new([6; 32]).path(&[1; 16], &[2; 16]);
    let host_node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let device_node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let start = |node: &Node, role, peer: &Node, bridge| {
        let peer = vec![peer.local_addr().unwrap()];
        Tunnel::start(node.clone(), role, keys, [2; 16], peer, bridge).unwrap()
    };
    let host = start(
        &host_node,
        Role::Host,
        &device_node,
        Bridge::Host {
            service: "127.0.0.1".parse().unwrap(),
            source: "127.0.0.1".parse().unwrap(),
            ports: Ports::default(),
            device: "idle test".into(),
        },
    );
    // No ports: the device side binds nothing.
    let device = start(
        &device_node,
        Role::Client,
        &host_node,
        Bridge::Device {
            local: "127.0.0.1".parse().unwrap(),
            ports: Ports::default(),
        },
    );
    let (h, d) = (host.clone(), device.clone());
    host_node.set_handler(Box::new(move |datagram, from| h.receive(datagram, from)));
    device_node.set_handler(Box::new(move |datagram, from| d.receive(datagram, from)));
    for _ in 0..100 {
        if matches!(device.state(), State::Connected(_))
            && matches!(host.state(), State::Connected(_))
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(matches!(device.state(), State::Connected(_)));
    // Let the last punches and answers settle, then count a second of rounds.
    thread::sleep(Duration::from_millis(300));
    let before = device.shared.rounds.load(Ordering::Relaxed);
    thread::sleep(Duration::from_secs(1));
    let rounds = device.shared.rounds.load(Ordering::Relaxed) - before;
    assert!(rounds <= 3, "{rounds} rounds in a second");
    assert!(!device.is_closed());

    // A stream segment waiting for its acknowledgement (the host hears nothing for now)
    // makes it sleep until the retransmission is due, not spin.
    host_node.set_handler(Box::new(|_, _| {}));
    let before = device.shared.rounds.load(Ordering::Relaxed);
    device
        .shared
        .inner
        .lock()
        .unwrap()
        .reliable
        .open(TARGET_HTTP);
    device.flush();
    thread::sleep(Duration::from_millis(500));
    let rounds = device.shared.rounds.load(Ordering::Relaxed) - before;
    assert!(
        rounds <= 5,
        "{rounds} rounds in half a second with a segment in flight"
    );
    let h = host.clone();
    host_node.set_handler(Box::new(move |datagram, from| h.receive(datagram, from)));

    // A close wakes it at once.
    device.close("test over");
    for _ in 0..50 {
        if host.is_closed() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(host.is_closed());
    host_node.stop();
    device_node.stop();
}

/// A device's punches say when they were sent, the host's say nothing.
#[test]
fn only_a_devices_punches_carry_its_clock() {
    let keys = Keys::new([7; 32]).path(&[1; 16], &[2; 16]);
    let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let stamp_of = |role: Role, bridge: Bridge| {
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
        let tunnel = Tunnel::start(
            node.clone(),
            role,
            keys,
            [2; 16],
            vec![peer.local_addr().unwrap()],
            bridge,
        )
        .unwrap();
        let mut buffer = [0u8; 256];
        let (length, _) = peer.recv_from(&mut buffer).unwrap();
        let opener = match role {
            Role::Client | Role::WakeRequester => &keys.client_to_host,
            Role::Host | Role::WakeRelay => &keys.host_to_client,
        };
        let opened = Opener::new(opener, keys.tag)
            .open(&buffer[..length])
            .unwrap();
        assert_eq!(opened.kind, Kind::Punch);
        tunnel.close("test over");
        node.stop();
        wire::punch_time(&opened.payload)
    };
    let device = stamp_of(
        Role::Client,
        Bridge::Device {
            local: "127.0.0.1".parse().unwrap(),
            ports: Ports::default(),
        },
    );
    let sent = device.expect("a device's punch carries its clock");
    assert!(node::unix_now().abs_diff(sent) <= 5);
    let host = stamp_of(
        Role::Host,
        Bridge::Host {
            service: "127.0.0.1".parse().unwrap(),
            source: "127.0.0.1".parse().unwrap(),
            ports: Ports::default(),
            device: "stamp test".into(),
        },
    );
    assert_eq!(host, None);
}

#[test]
fn loopback_addresses_are_stable_and_spread() {
    assert_eq!(loopback_for(78, "host-a"), loopback_for(78, "host-a"));
    assert_ne!(loopback_for(78, "host-a"), loopback_for(78, "host-b"));
    let IpAddr::V4(ip) = loopback_for(77, "x") else {
        panic!()
    };
    assert_eq!(ip.octets()[..2], [127, 77]);
    assert!(ip.is_loopback());
}

#[test]
fn a_stalled_connection_bounds_queued_bytes_and_closes_receive_window() {
    let local = bindable_loopback("127.0.0.3".parse().unwrap());
    if local == IpAddr::from([127, 0, 0, 1]) {
        return;
    }
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let ports = Ports {
        http: service.local_addr().unwrap().port(),
        ..Ports::default()
    };
    let (accepted_tx, accepted_rx) = mpsc::channel();
    thread::spawn(move || {
        let (conn, _) = service.accept().unwrap();
        let _ = accepted_tx.send(conn);
    });

    let keys = Keys::new([9; 32]).path(&[1; 16], &[2; 16]);
    let host_node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let device_node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let host = Tunnel::start(
        host_node.clone(),
        Role::Host,
        keys,
        [2; 16],
        vec![device_node.local_addr().unwrap()],
        Bridge::Host {
            service: "127.0.0.1".parse().unwrap(),
            source: "127.0.0.1".parse().unwrap(),
            ports,
            device: "backpressure".into(),
        },
    )
    .unwrap();
    let device = Tunnel::start(
        device_node.clone(),
        Role::Client,
        keys,
        [2; 16],
        vec![host_node.local_addr().unwrap()],
        Bridge::Device { local, ports },
    )
    .unwrap();
    let (h, d) = (host.clone(), device.clone());
    host_node.set_handler(Box::new(move |datagram, from| h.receive(datagram, from)));
    device_node.set_handler(Box::new(move |datagram, from| d.receive(datagram, from)));
    for _ in 0..100 {
        if matches!(device.state(), State::Connected(_))
            && matches!(host.state(), State::Connected(_))
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(matches!(device.state(), State::Connected(_)));

    let mut tcp = TcpStream::connect((local, ports.http)).unwrap();
    tcp.set_write_timeout(Some(Duration::from_millis(250)))
        .unwrap();
    let mut server_conn = accepted_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    // Flood ~1.6 MiB while server_conn reads nothing: host queued bytes must remain bounded.
    let chunk = vec![0x5au8; 64 * 1024];
    let mut sent_total = 0usize;
    let sender = thread::spawn(move || {
        for _ in 0..25 {
            match tcp.write(&chunk) {
                Ok(n) if n > 0 => sent_total += n,
                Ok(_) | Err(_) => break,
            }
        }
        let _ = tcp.shutdown(Shutdown::Write);
        sent_total
    });
    thread::sleep(Duration::from_millis(300));
    let queued = host.shared.queued.load(Ordering::Acquire);
    assert!(
        queued <= MAX_RECEIVE_QUEUE + crate::stream::MAX_PAYLOAD,
        "queued bytes {queued} exceeded bound {}",
        MAX_RECEIVE_QUEUE
    );

    let mut got = Vec::new();
    server_conn
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let _ = server_conn.read_to_end(&mut got);
    let sent_total = sender.join().unwrap();
    assert_eq!(got.len(), sent_total);
    assert_eq!(host.shared.queued.load(Ordering::Acquire), 0);

    device.close("test over");
    host.close("test over");
    host_node.stop();
    device_node.stop();
}

/// A path's key depends only on the two sessions, so a tunnel the host starts again for a device
/// session must not count from where the last one did.
#[test]
fn a_tunnel_started_again_for_a_device_session_never_repeats_a_sequence_number() {
    let keys = Keys::new([8; 32]).path(&[1; 16], &[2; 16]);
    let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let device = UdpSocket::bind("127.0.0.1:0").unwrap();
    device
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let mut seen = Vec::new();
    for _ in 0..3 {
        let host = Tunnel::start(
            node.clone(),
            Role::Host,
            keys,
            [2; 16],
            vec![device.local_addr().unwrap()],
            Bridge::Host {
                service: "127.0.0.1".parse().unwrap(),
                source: "127.0.0.1".parse().unwrap(),
                ports: Ports::default(),
                device: "restart test".into(),
            },
        )
        .unwrap();
        // Its punches, each under the same key: a fresh opener per datagram, as a listener that
        // kept none would.
        let mut buffer = [0u8; 2048];
        let mut punches = 0;
        while let Ok((length, _)) = device.recv_from(&mut buffer) {
            let mut opener = wire::Opener::new(&keys.host_to_client, keys.tag);
            if opener.open(&buffer[..length]).is_some() {
                seen.push(u64::from_be_bytes(buffer[16..24].try_into().unwrap()));
                punches += 1;
            }
            if punches >= 2 {
                break;
            }
        }
        assert!(punches > 0, "the tunnel sent nothing");
        host.close("started again");
    }
    node.stop();
    let mut distinct = seen.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), seen.len(), "sequence numbers {seen:?}");
}

/// Closing a device tunnel wakes its media forwarder threads promptly so a replacement tunnel
/// on the same loopback ports binds without waiting for the 500 ms recv_from timeout.
#[test]
fn closing_a_device_tunnel_releases_media_ports_promptly_and_reconnect_retries() {
    use crate::client::{ClientConfig, ClientTunnel, HostInfo, Status};
    use std::time::Instant;

    let local = bindable_loopback(loopback_for(78, "net02-restart-host"));
    // Pick unused ports on `local` so the test never collides with a running host.
    let probe_tcp = || {
        TcpListener::bind((local, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let probe_udp = || {
        UdpSocket::bind((local, 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    };
    let ports = Ports {
        http: probe_tcp(),
        https: probe_tcp(),
        rtsp: probe_tcp(),
        video: probe_udp(),
        audio: probe_udp(),
        control: probe_udp(),
        mic: probe_udp(),
    };
    let make_config = || ClientConfig {
        host_id: "net02-restart-host".into(),
        secret: [0x5a; 32],
        known: Some(HostInfo {
            session: Some([0x11; 16]),
            endpoints: vec!["127.0.0.1:9".parse().unwrap()],
            nat: crate::record::Nat::None,
            ports,
        }),
        stun_servers: Vec::new(),
        bootstrap: Vec::new(),
        head_start: Duration::ZERO,
    };

    let first = ClientTunnel::start(make_config());
    let deadline = Instant::now() + Duration::from_secs(2);
    while !matches!(first.status(), Status::Punching) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        matches!(first.status(), Status::Punching),
        "first tunnel status: {:?}",
        first.status()
    );

    let restarted = Instant::now();
    first.stop();
    drop(first);

    let second = ClientTunnel::start(make_config());
    let deadline = Instant::now() + Duration::from_secs(2);
    while matches!(second.status(), Status::LookingUp) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    let elapsed = restarted.elapsed();
    let status = second.status();
    second.stop();
    assert!(
        matches!(status, Status::Punching),
        "back-to-back reconnect failed with {status:?} after {elapsed:?}"
    );
    assert!(
        elapsed < Duration::from_millis(450),
        "closing should wake media sockets before the 500 ms recv timeout ({elapsed:?})"
    );
}

/// Dropping buffered `QueuedData` on `Outgoing::Reset` must happen BEFORE `wake_by(0)` so
/// `Tunnel::run` immediately observes the decremented `shared.queued` byte count instead of
/// going back to sleep for up to `LONGEST_SLEEP` (10 s).
#[test]
fn bridge_connection_reset_releases_backpressure_before_waking_run_loop() {
    use std::time::Instant;
    let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let keys = crate::record::Keys::new([0x33; 32]).path(&[1; 16], &[2; 16]);
    let tunnel = Tunnel::start(
        node.clone(),
        Role::Host,
        keys,
        [2; 16],
        Vec::new(),
        Bridge::Host {
            service: "127.0.0.1".parse().unwrap(),
            source: "127.0.0.1".parse().unwrap(),
            ports: Ports::default(),
            device: "backpressure-test".into(),
        },
    )
    .unwrap();
    // Wait until Tunnel::run has entered its sleep loop.
    let deadline = Instant::now() + Duration::from_secs(2);
    while tunnel.shared.sleeping_until.load(Ordering::SeqCst) == u64::MAX
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(5));
    }

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let client = TcpStream::connect(addr).unwrap();
    let (_server, _) = listener.accept().unwrap();

    let (tx, rx) = mpsc::channel();
    // Queue Reset followed by >= MAX_RECEIVE_QUEUE bytes of buffered data that won't be read.
    tx.send(Outgoing::Reset).unwrap();
    let buffered = QueuedData::new(vec![0u8; MAX_RECEIVE_QUEUE], tunnel.shared.queued.clone());
    tx.send(Outgoing::Data(buffered)).unwrap();
    assert_eq!(
        tunnel.shared.queued.load(Ordering::Acquire),
        MAX_RECEIVE_QUEUE
    );

    let rounds_before = tunnel.shared.rounds.load(Ordering::Relaxed);
    let started = Instant::now();
    tunnel.bridge_connection(1, client, rx, None);
    // `writes` must already be dropped when `bridge_connection` returns and before `wake_by(0)`.
    assert_eq!(tunnel.shared.queued.load(Ordering::Acquire), 0);

    let wake_deadline = Instant::now() + Duration::from_millis(500);
    while tunnel.shared.rounds.load(Ordering::Relaxed) <= rounds_before
        && Instant::now() < wake_deadline
    {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        tunnel.shared.rounds.load(Ordering::Relaxed) > rounds_before,
        "Tunnel::run did not wake promptly after Reset released backpressure ({:?})",
        started.elapsed()
    );
    tunnel.close("test done");
    node.stop();
}

#[test]
fn atomic_addr_concurrent_v6_v4_transitions_never_return_phantom_none() {
    let addr = Arc::new(AtomicAddr::new());
    let v4_a: SocketAddr = "203.0.113.10:47998".parse().unwrap();
    let v4_b: SocketAddr = "198.51.100.20:48000".parse().unwrap();
    let v6_a: SocketAddr = "[2001:db8::1]:47998".parse().unwrap();
    let v6_b: SocketAddr = "[2001:db8::2]:48000".parse().unwrap();

    // Seed with a non-None address before launching concurrent readers/writers.
    addr.store(Some(v6_a));
    assert_eq!(addr.load(), Some(v6_a));

    let done = Arc::new(AtomicBool::new(false));
    let mut readers = Vec::new();
    for _ in 0..4 {
        let addr = Arc::clone(&addr);
        let done = Arc::clone(&done);
        readers.push(thread::spawn(move || {
            let mut loads = 0usize;
            while !done.load(Ordering::Acquire) {
                let got = addr.load();
                assert!(
                    matches!(got, Some(a) if a == v4_a || a == v4_b || a == v6_a || a == v6_b),
                    "concurrent v6<->v4 transitions produced invalid/phantom address: {got:?}"
                );
                let family = addr.family();
                assert!(
                    family == 4 || family == 6,
                    "concurrent transitions produced unknown outer family {family}"
                );
                loads += 1;
            }
            loads
        }));
    }

    // Two concurrent writers rapidly alternating V6 <-> V4 to stress both phantom-None
    // reads and concurrent-write tearing.
    let w1_addr = Arc::clone(&addr);
    let w1 = thread::spawn(move || {
        for i in 0..20_000u32 {
            w1_addr.store(Some(if i % 2 == 0 { v6_a } else { v4_a }));
        }
    });
    let w2_addr = Arc::clone(&addr);
    let w2 = thread::spawn(move || {
        for i in 0..20_000u32 {
            w2_addr.store(Some(if i % 2 == 0 { v4_b } else { v6_b }));
        }
    });

    w1.join().unwrap();
    w2.join().unwrap();
    done.store(true, Ordering::Release);
    for reader in readers {
        let _ = reader.join().unwrap();
    }

    // Explicit None transition still clears cleanly, and subsequent V6/V4 stores work.
    addr.store(None);
    assert_eq!(addr.load(), None);
    addr.store(Some(v6_b));
    assert_eq!(addr.load(), Some(v6_b));
    addr.store(Some(v4_a));
    assert_eq!(addr.load(), Some(v4_a));
    addr.store(None);
    assert_eq!(addr.load(), None);
}

#[test]
fn the_first_request_cannot_overtake_the_opening_of_its_stream() {
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = service.local_addr().unwrap();
    let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let host = Tunnel::start(
        node.clone(),
        Role::Host,
        Keys::new([7; 32]).path(&[1; 16], &[2; 16]),
        [2; 16],
        Vec::new(),
        Bridge::Host {
            service: address.ip(),
            source: address.ip(),
            ports: Ports {
                rtsp: address.port(),
                ..Ports::default()
            },
            device: "dispatch".into(),
        },
    )
    .unwrap();

    // Run the receiver's dispatch while the path thread has taken Opened but has
    // yet to register the writer. Both segments have already reached Reliable.
    let mut device = Reliable::new(true);
    let stream = device.open(TARGET_RTSP);
    device.write(stream, b"OPTIONS");
    {
        let mut inner = host.shared.inner.lock().unwrap();
        host.shared
            .dispatch_during_open
            .store(true, Ordering::Relaxed);
        while let Some(segment) = device.poll_transmit(0) {
            inner.reliable.handle(&segment, 0);
        }
    }
    host.dispatch();

    let (mut tcp, _) = service.accept().unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut request = [0; 7];
    let result = tcp.read_exact(&mut request);
    host.close("test done");
    node.stop();
    result.unwrap();
    assert_eq!(&request, b"OPTIONS");
}

#[test]
fn opened_enforces_connection_cap_and_rejects_duplicate_stream_ids() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let ports = Ports {
        http: listener.local_addr().unwrap().port(),
        ..Ports::default()
    };
    let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let keys = Keys::new([0x44; 32]).path(&[1; 16], &[2; 16]);
    let tunnel = Tunnel::start(
        node.clone(),
        Role::Host,
        keys,
        [2; 16],
        Vec::new(),
        Bridge::Host {
            service: "127.0.0.1".parse().unwrap(),
            source: "127.0.0.1".parse().unwrap(),
            ports,
            device: "cap-test".into(),
        },
    )
    .unwrap();

    // Seed stream 1 and verify a duplicate `opened(1, ..)` is reset without replacing it or
    // spawning a TCP connect thread.
    let (tx1, rx1) = mpsc::channel();
    let mut keep_rxs = vec![rx1];
    {
        let mut inner = tunnel.shared.inner.lock().unwrap();
        inner.connections.insert(
            1,
            Connection {
                writer: tx1,
                finished_in: false,
                finished_out: false,
            },
        );
    }
    tunnel.opened(1, TARGET_HTTP);
    {
        let mut inner = tunnel.shared.inner.lock().unwrap();
        assert_eq!(inner.connections.len(), 1);
        assert!(
            inner.reliable.poll_transmit(0).is_some(),
            "duplicate stream ID must queue a reliable reset"
        );
        // Existing stream 1 channel must remain intact.
        inner.connections[&1]
            .writer
            .send(Outgoing::Finish)
            .expect("original stream 1 channel should not be replaced");
    }
    assert!(matches!(keep_rxs[0].try_recv(), Ok(Outgoing::Finish)));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );

    // Fill up to MAX_CONNECTIONS and verify stream MAX_CONNECTIONS + 1 is reset without spawning.
    {
        let mut inner = tunnel.shared.inner.lock().unwrap();
        for id in 2..=(MAX_CONNECTIONS as StreamId) {
            let (tx, rx) = mpsc::channel();
            keep_rxs.push(rx);
            inner.connections.insert(
                id,
                Connection {
                    writer: tx,
                    finished_in: false,
                    finished_out: false,
                },
            );
        }
        while inner.reliable.poll_transmit(0).is_some() {}
    }
    let overflow_id = (MAX_CONNECTIONS + 1) as StreamId;
    tunnel.opened(overflow_id, TARGET_HTTP);
    {
        let mut inner = tunnel.shared.inner.lock().unwrap();
        assert_eq!(inner.connections.len(), MAX_CONNECTIONS);
        assert!(!inner.connections.contains_key(&overflow_id));
        assert!(
            inner.reliable.poll_transmit(0).is_some(),
            "connection cap overflow must queue a reliable reset"
        );
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );

    tunnel.close("test done");
    node.stop();
}

#[test]
fn media_receive_error_backoff_distinguishes_timeouts_and_fatal_errors() {
    let mut consecutive = 0;
    assert_eq!(
        node::recv_error_backoff(
            &io::Error::from(io::ErrorKind::WouldBlock),
            &mut consecutive
        ),
        None
    );
    assert_eq!(consecutive, 0);

    // Persistent errors (e.g. EBADF/ENETDOWN) back off immediately instead of hot-spinning.
    let fatal = io::Error::from(io::ErrorKind::InvalidInput);
    assert!(node::recv_error_backoff(&fatal, &mut consecutive).is_some());
    assert_eq!(consecutive, 1);
}

/// A burst of independently sealed mixed-size media datagrams crosses both tunnel forwards
/// (sealed in place, sendmmsg-batched where available), the nonblocking node receive batch,
/// and the bounded media drain: every datagram arrives and opens to its original payload.
#[test]
fn burst_of_mixed_size_media_datagrams_through_tunnel_all_arrive_intact() {
    let service = UdpSocket::bind("127.0.0.1:0").unwrap();
    // 96 mixed-size datagrams up to 9 KiB (~236 KiB total) exceed Windows' default 64 KiB
    // loopback UDP receive buffer when the burst runs under heavy parallel test load.
    let _ = socket2::SockRef::from(&service).set_recv_buffer_size(2 << 20);
    service
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let ports = Ports {
        video: service.local_addr().unwrap().port(),
        ..Ports::default()
    };
    let local = bindable_loopback("127.0.0.5".parse().unwrap());
    if local == IpAddr::from([127, 0, 0, 1]) {
        return; // A system without 127/8 (macOS): nothing to test here.
    }
    let keys = Keys::new([0x61; 32]).path(&[1; 16], &[2; 16]);
    let host_node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let device_node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let host = Tunnel::start(
        host_node.clone(),
        Role::Host,
        keys,
        [2; 16],
        vec![device_node.local_addr().unwrap()],
        Bridge::Host {
            service: "127.0.0.1".parse().unwrap(),
            source: "127.0.0.1".parse().unwrap(),
            ports,
            device: "burst device".into(),
        },
    )
    .unwrap();
    let device = Tunnel::start(
        device_node.clone(),
        Role::Client,
        keys,
        [2; 16],
        vec![host_node.local_addr().unwrap()],
        Bridge::Device { local, ports },
    )
    .unwrap();
    let (h, d) = (host.clone(), device.clone());
    host_node.set_handler(Box::new(move |datagram, from| h.receive(datagram, from)));
    device_node.set_handler(Box::new(move |datagram, from| d.receive(datagram, from)));
    for _ in 0..100 {
        if matches!(device.state(), State::Connected(_))
            && matches!(host.state(), State::Connected(_))
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(
        matches!(device.state(), State::Connected(_)),
        "device state: {:?}",
        device.state()
    );
    assert!(
        matches!(host.state(), State::Connected(_)),
        "host state: {:?}",
        host.state()
    );

    let sizes = [16usize, 64, 300, 1200, 4200, 9000];
    let payloads: Vec<Vec<u8>> = (0..96)
        .map(|index| {
            let size = sizes[index % sizes.len()];
            let mut payload = vec![0u8; size];
            payload[..4].copy_from_slice(&(index as u32).to_be_bytes());
            for (offset, byte) in payload[4..].iter_mut().enumerate() {
                *byte = (index * 31 + offset * 17) as u8;
            }
            payload
        })
        .collect();
    let expected = payloads.clone();
    let receiver = thread::spawn(move || {
        let mut seen = vec![false; expected.len()];
        let mut malformed = 0usize;
        let mut timed_out = false;
        let mut buffer = vec![0u8; 65_536];
        for _ in 0..expected.len() {
            let Ok((length, _)) = service.recv_from(&mut buffer) else {
                timed_out = true;
                break;
            };
            if length < 4 {
                malformed += 1;
                continue;
            }
            let index = u32::from_be_bytes(buffer[..4].try_into().unwrap()) as usize;
            if index >= expected.len()
                || seen[index]
                || expected[index].as_slice() != &buffer[..length]
            {
                malformed += 1;
                continue;
            }
            seen[index] = true;
        }
        (
            seen.iter().filter(|seen| **seen).count(),
            malformed,
            timed_out,
        )
    });

    let client = UdpSocket::bind((local, 0)).unwrap();
    let _ = socket2::SockRef::from(&client).set_send_buffer_size(2 << 20);
    for payload in &payloads {
        client.send_to(payload, (local, ports.video)).unwrap();
    }
    let (received, malformed, timed_out) = receiver.join().unwrap();
    assert_eq!(malformed, 0, "malformed or duplicate media datagrams");
    assert!(
        !timed_out && received == payloads.len(),
        "missing media datagrams in burst (received {received}/{}, timed_out={timed_out})",
        payloads.len()
    );

    device.close("burst test over");
    host.close("burst test over");
    host_node.stop();
    device_node.stop();
}

#[test]
fn host_bridge_skips_zero_ports_and_drops_unauthorized_udp_injections() {
    let service = UdpSocket::bind("127.0.0.1:0").unwrap();
    let ports = Ports {
        http: 0,
        https: 0,
        rtsp: 0,
        video: service.local_addr().unwrap().port(),
        audio: 0,
        control: 0,
        mic: 0,
    };
    let local = bindable_loopback("127.0.0.6".parse().unwrap());
    if local == IpAddr::from([127, 0, 0, 1]) {
        return;
    }
    let keys = Keys::new([0x71; 32]).path(&[1; 16], &[2; 16]);
    let host_node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let device_node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let host = Tunnel::start(
        host_node.clone(),
        Role::Host,
        keys,
        [2; 16],
        vec![device_node.local_addr().unwrap()],
        Bridge::Host {
            service: "127.0.0.1".parse().unwrap(),
            source: "127.0.0.1".parse().unwrap(),
            ports,
            device: "udp-filter-test".into(),
        },
    )
    .unwrap();
    let device = Tunnel::start(
        device_node.clone(),
        Role::Client,
        keys,
        [2; 16],
        vec![host_node.local_addr().unwrap()],
        Bridge::Device { local, ports },
    )
    .unwrap();
    let (h, d) = (host.clone(), device.clone());
    host_node.set_handler(Box::new(move |datagram, from| h.receive(datagram, from)));
    device_node.set_handler(Box::new(move |datagram, from| d.receive(datagram, from)));
    for _ in 0..100 {
        if matches!(device.state(), State::Connected(_))
            && matches!(host.state(), State::Connected(_))
        {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(matches!(device.state(), State::Connected(_)));
    assert!(matches!(host.state(), State::Connected(_)));

    // Zero ports (audio=1, control=2, mic=3) must not allocate host media sockets.
    assert!(host.shared.media[0].read().unwrap().is_some());
    assert!(host.shared.media[1].read().unwrap().is_none());
    assert!(host.shared.media[2].read().unwrap().is_none());
    assert!(host.shared.media[3].read().unwrap().is_none());

    // Register client's local UDP address by sending one video datagram through the device side.
    let client_udp = UdpSocket::bind((local, 0)).unwrap();
    client_udp
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    client_udp.send_to(b"hello", (local, ports.video)).unwrap();
    let mut buf = [0u8; 256];
    service
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let (n, host_media_addr) = service.recv_from(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"hello");

    // A spoofed local UDP sender on an unrelated port must NOT be forwarded to the remote client.
    let attacker = UdpSocket::bind("127.0.0.1:0").unwrap();
    assert_ne!(attacker.local_addr().unwrap().port(), ports.video);
    attacker.send_to(b"spoofed", host_media_addr).unwrap();
    assert!(
        client_udp.recv_from(&mut buf).is_err(),
        "unauthorized UDP sender was forwarded through host media bridge"
    );

    // Legitimate packet from the configured service port IS forwarded to the client.
    service.send_to(b"legit", host_media_addr).unwrap();
    let (n, _) = client_udp
        .recv_from(&mut buf)
        .expect("legitimate service packet should arrive");
    assert_eq!(&buf[..n], b"legit");

    device.close("test over");
    host.close("test over");
    host_node.stop();
    device_node.stop();
}

#[test]
fn dead_reliable_layer_closes_tunnel_even_under_full_receive_backpressure() {
    let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let keys = Keys::new([0x72; 32]).path(&[1; 16], &[2; 16]);
    let tunnel = Tunnel::start(
        node.clone(),
        Role::Host,
        keys,
        [2; 16],
        Vec::new(),
        Bridge::Host {
            service: "127.0.0.1".parse().unwrap(),
            source: "127.0.0.1".parse().unwrap(),
            ports: Ports::default(),
            device: "dead-bp".into(),
        },
    )
    .unwrap();

    // Saturate receive backpressure AND drive the reliable layer to Dead.
    tunnel
        .shared
        .queued
        .store(MAX_RECEIVE_QUEUE, Ordering::Release);
    {
        let mut inner = tunnel.shared.inner.lock().unwrap();
        inner.reliable.open(1);
        for t in (0..120_000u64).step_by(200) {
            while inner.reliable.poll_transmit(t).is_some() {}
            if inner.reliable.is_dead() {
                break;
            }
        }
        assert!(inner.reliable.is_dead());
    }
    tunnel.wake_by(0);

    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !tunnel.is_closed() && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        tunnel.is_closed(),
        "tunnel must close promptly when reliable is dead even at MAX_RECEIVE_QUEUE"
    );
    node.stop();
}

/// A path of Play over the internet never gets the port that names a device of the built-in
/// Tailscale to the host.
#[test]
fn a_tunnel_never_connects_from_a_port_kept_for_a_tailnet_device() {
    use crate::host::{pairing_peer, pairing_source};
    use std::net::Ipv4Addr;
    let (bind, alias) = (Ipv4Addr::LOCALHOST, Ipv4Addr::new(127, 78, 4, 9));
    let source = SocketAddr::from((bind, pairing_source(bind.into(), alias.into(), 0)));
    let refused = bridge::register_source(source, "phone").unwrap_err();
    assert_eq!(refused.kind(), io::ErrorKind::AddrInUse);
    assert_eq!(pairing_source(bind.into(), 0, source.port()), 0);

    // Given back, the port is a tunnel's like any other, and the host sees no tailnet device.
    let mark = bridge::register_source(source, "phone").unwrap();
    assert!(crate::peers::is_tunnelled(source));
    assert!(!crate::peers::on_tailnet(pairing_peer(source).ip()));
    drop(mark);
    // The host may still read what the connection sent just before it closed.
    assert!(crate::peers::is_tunnelled(source));
}
