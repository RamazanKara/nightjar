//! Exercise the real host and device tunnel workers over a private packet queue.
use super::*;
use crate::{
    client::{ClientConfig, ClientTunnel, HostInfo, Status},
    host::{Device, HostConfig, HostService},
    overlay::{Config, Registry, selector, validate},
    record::Ports,
};
use std::{sync::atomic::AtomicBool, thread, time::Instant};

#[test]
fn profiles_are_scoped_and_never_accept_credentials_or_public_networks() {
    assert!(validate("tailscale", "https://user@example.com").is_err());
    assert!(validate("tailscale", "https://example.com/?key=abc").is_err());
    assert!(validate("tailscale", "http://example.com").is_err());
    assert!(validate("tailscale", "").is_ok());
    assert!(validate("zerotier", "ff0000ffff000000").is_err());
    assert_eq!(
        validate("zerotier", "ABCD123456781234").unwrap(),
        "abcd123456781234"
    );
    assert_ne!(selector("tailscale", ""), selector("zerotier", ""));
    let peer = "192.0.2.1:99".parse().unwrap();
    assert_ne!(address(1, peer), address(2, peer));
    assert_eq!(unpack(address(1, peer)), Some((1, peer)));
    assert_eq!(unpack(peer), None);
    let id = selector("tailscale", "");
    for addr in [
        "127.0.0.1:47998",
        "192.0.2.10:22",
        "[::1]:47998",
        "224.0.0.1:47998",
    ] {
        assert!(Destination::parse(&serde_json::json!([{"id":id,"address":addr}])).is_empty());
    }
}

#[test]
fn only_the_paired_device_can_refresh_a_host_session() {
    let keys = Keys::new([1; 32]);
    let request = Record {
        role: Role::Client,
        time: unix_now(),
        session: [2; 16],
        peer_session: [0; 16],
        nat: Nat::Unknown,
        endpoints: vec![],
        ports: None,
    };
    let packet = seal(&request, &keys);
    let reply = answer(&packet, &keys, [3; 16], Ports::default()).unwrap();
    let record = Record::open(&keys, Role::Host, &reply[4..]).unwrap();
    assert_eq!(record.session, [3; 16]);
    assert_eq!(record.peer_session, [2; 16]);
    assert!(answer(&packet, &Keys::new([4; 32]), [3; 16], Ports::default()).is_none());
    assert!(answer(&reply, &keys, [3; 16], Ports::default()).is_none());
    let old = Record {
        time: unix_now() - 600,
        ..request
    };
    assert!(answer(&seal(&old, &keys), &keys, [3; 16], Ports::default()).is_none());
}

struct Link {
    to_peer: mpsc::Sender<(SocketAddr, Vec<u8>)>,
    local: SocketAddr,
    healthy: AtomicBool,
    fatal: AtomicBool,
}

impl crate::overlay::PacketSocket for Link {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }
    fn healthy(&self) -> bool {
        self.healthy.load(Ordering::Acquire)
    }
    fn recv_from(&self, _: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        thread::sleep(Duration::from_millis(5));
        if self.fatal.load(Ordering::Acquire) {
            return Err(io::ErrorKind::NetworkDown.into());
        }
        Err(io::ErrorKind::TimedOut.into())
    }
    fn send_to(&self, data: &[u8], to: SocketAddr) -> io::Result<usize> {
        self.to_peer
            .send((to, data.to_vec()))
            .map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(data.len())
    }
}

fn profile(provider: &str) -> Arc<Profile> {
    Arc::new(Profile {
        id: selector(provider, ""),
        provider: provider.into(),
        config: Config {
            network: String::new(),
            state: Default::default(),
            library: Default::default(),
            port: 0,
            planet: None,
            accept_routes: false,
            stop: Arc::new(AtomicBool::new(false)),
        },
        socket: std::sync::RwLock::new(None),
        routes: Routes::new(),
        status: Mutex::new(super::super::Status::Connecting),
        removing: AtomicBool::new(false),
        _lease: None,
        worker: Mutex::new(None),
    })
}

fn wait_for(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(6);
    while !condition() {
        assert!(Instant::now() < deadline, "network state did not converge");
        thread::sleep(Duration::from_millis(10));
    }
}

fn start_worker(profile: &Arc<Profile>, link: Arc<Link>) {
    let p = profile.clone();
    *profile.worker.lock().unwrap() = Some(thread::spawn(move || {
        p.serve(link, Duration::from_millis(10));
    }));
    wait_for(|| profile.socket.read().unwrap().is_some());
}

#[test]
fn revoked_or_failed_socket_withdraws_address_and_recovery_uses_a_fresh_slot() {
    let p = profile("tailscale");
    for fatal in [true, false] {
        let local = if fatal {
            "192.0.2.3:12"
        } else {
            "192.0.2.4:12"
        }
        .parse()
        .unwrap();
        let link = Arc::new(Link {
            to_peer: mpsc::channel().0,
            local,
            healthy: AtomicBool::new(true),
            fatal: AtomicBool::new(false),
        });
        let slot = p.routes.slot();
        start_worker(&p, link.clone());
        assert!(
            matches!(*p.status.lock().unwrap(),super::super::Status::Online(addr) if addr==local)
        );
        if fatal {
            link.fatal.store(true, Ordering::Release)
        } else {
            link.healthy.store(false, Ordering::Release)
        }
        wait_for(|| p.socket.read().unwrap().is_none());
        p.worker.lock().unwrap().take().unwrap().join().unwrap();
        assert_ne!(p.routes.slot(), slot);
        assert!(matches!(
            *p.status.lock().unwrap(),
            super::super::Status::Connecting
        ));
    }
}

/// Simulate a native route that only becomes available on the fresh
/// client session after provider failure. No delay or timer drives the switch.
fn native_on_retry(host: SocketAddr) -> Node {
    let gate = Node::bind("127.0.0.1:0".parse().unwrap(), vec![]).unwrap();
    let socket = gate.clone();
    let blocked = Mutex::new(None);
    let client = Mutex::new(None);
    gate.set_handler(Box::new(move |data, from| {
        if from == host {
            if let Some(peer) = *client.lock().unwrap() {
                socket.send(peer, data);
            }
        } else {
            if let Some(session) = wire::punch_session(data) {
                if *blocked.lock().unwrap().get_or_insert(session) == session {
                    return;
                }
                *client.lock().unwrap() = Some(from);
            }
            if *client.lock().unwrap() == Some(from) {
                socket.send(host, data);
            }
        }
    }));
    gate
}

#[test]
fn stale_session_without_stun_or_dht_connects_and_revoke_ends_the_path() {
    let server = "192.0.2.1:47998".parse().unwrap();
    let device = "192.0.2.2:52000".parse().unwrap();
    let (tx, rx) = mpsc::channel::<(SocketAddr, Vec<u8>)>();
    let p = profile("tailscale");
    let other = profile("zerotier");
    let root = std::env::temp_dir().join(format!(
        "network-test-{:x}",
        u64::from_ne_bytes(crypto::random())
    ));
    for active in [&p, &other] {
        let dir = root.join(&active.id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("profile.json"), "{}").unwrap();
    }
    assert!(
        REGISTRY
            .set(Registry {
                host: false,
                enabled: AtomicBool::new(true),
                root: root.clone(),
                edits: Mutex::new(()),
                profiles: Mutex::new(vec![p.clone(), other.clone()]),
            })
            .is_ok()
    );
    let target = Destination {
        id: p.id.clone(),
        addr: server,
    };
    let slot = p.routes.slot();
    let endpoint = p.clone();
    let lose_punches = Arc::new(AtomicBool::new(false));
    let dropping = lose_punches.clone();
    let link = thread::spawn(move || {
        while let Ok((to, mut data)) = rx.recv() {
            if dropping.load(Ordering::Acquire) && !data.starts_with(QUERY) {
                continue;
            }
            if to == server {
                let deliver = HOST.lock().unwrap().clone().unwrap();
                deliver(&mut data, address(slot, device));
            } else {
                assert_eq!(to, device);
                endpoint.routes.dispatch(server, &mut data);
            }
        }
    });
    let ports = Ports {
        http: 49371,
        https: 49372,
        rtsp: 49373,
        control: 49374,
        video: 49375,
        audio: 49376,
        mic: 49377,
    };
    let host = HostService::start(HostConfig {
        ports,
        service: "127.0.0.1".parse().unwrap(),
        per_device_source: false,
        bind: "127.0.0.1:0".parse().unwrap(),
        local_ipv6: vec![],
        stun_servers: vec![],
        bootstrap: vec![],
    })
    .unwrap();
    let secret = [8; 32];
    host.listen_on_networks();
    let phone = Device {
        id: "phone".into(),
        name: "Phone".into(),
        secret,
    };
    host.set_devices_with_networks(vec![phone.clone()], &["phone".to_owned()]);
    let native = host.local_addr().unwrap();
    let start_with = |session, endpoint, stun_servers| {
        let (client, start) = ClientTunnel::prepare_with_networks(vec![
            target.clone(),
            Destination {
                id: other.id.clone(),
                addr: server,
            },
        ]);
        start(ClientConfig {
            host_id: "overlay".into(),
            secret,
            known: Some(HostInfo {
                session: Some(session),
                endpoints: vec![endpoint],
                ports,
                nat: Nat::None,
            }),
            stun_servers,
            bootstrap: vec![],
            head_start: Duration::ZERO,
        });
        client
    };
    let connect = |session| start_with(session, native, vec![]);
    let connected = |client: &ClientTunnel, expected: SocketAddr| {
        wait_for(|| matches!(client.status(), Status::Connected {peer,..} if peer == expected));
    };
    let received = |socket: &std::net::UdpSocket| {
        let mut packet = [0; 1024];
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let (size, _) = socket.recv_from(&mut packet).unwrap();
        packet[..size].to_vec()
    };
    // Both memberships are still connecting when the first native punch
    // leaves. A matching link becomes ready in the same attempt.
    let sink = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let late = start_with(host.session(), sink.local_addr().unwrap(), vec![]);
    assert!(wire::punch_session(&received(&sink)).is_some());
    // The first link can answer discovery but drops all subsequent punches.
    let (silent, ignored) = mpsc::channel();
    start_worker(
        &other,
        Arc::new(Link {
            to_peer: silent,
            local: device,
            healthy: AtomicBool::new(true),
            fatal: AtomicBool::new(false),
        }),
    );
    let query = ignored.recv_timeout(Duration::from_secs(2)).unwrap().1;
    let mut reply = answer(&query, &Keys::new(secret), host.session(), ports).unwrap();
    // The silent provider has not exhausted its five challenge rounds.
    // The public announcement must already have started by the third.
    for _ in 0..2 {
        ignored.recv_timeout(Duration::from_secs(2)).unwrap();
    }
    assert!(late.published());
    other.routes.dispatch(server, &mut reply);
    // Wait until punching has selected these candidates. A second authenticated
    // answer for the same session must still be able to join the race.
    loop {
        let data = ignored.recv_timeout(Duration::from_secs(2)).unwrap().1;
        if wire::punch_session(&data).is_some() {
            break;
        }
    }
    start_worker(
        &p,
        Arc::new(Link {
            to_peer: tx,
            local: device,
            healthy: AtomicBool::new(true),
            fatal: AtomicBool::new(false),
        }),
    );
    connected(&late, address(slot, server));
    assert_eq!(late.lookup_count(), 1);
    late.stop();
    wait_for(|| host.status().paths.is_empty());

    // A restored explicit-default node should never hide the other identity.
    let mut legacy = profile("tailscale");
    Arc::get_mut(&mut legacy).unwrap().id = selector("tailscale", super::super::DEFAULT_CONTROL);
    let list = &REGISTRY.get().unwrap().profiles;
    list.lock().unwrap().insert(0, legacy.clone());
    // A matching membership starting after native has won cannot move the path.
    let direct = connect(host.session());
    connected(&direct, native);
    let (silent, _discard) = mpsc::channel();
    start_worker(
        &legacy,
        Arc::new(Link {
            to_peer: silent,
            local: device,
            healthy: AtomicBool::new(true),
            fatal: AtomicBool::new(false),
        }),
    );
    connected(&direct, native);
    assert!(legacy.routes.clients.lock().unwrap().is_empty());
    direct.stop();
    wait_for(|| host.status().paths.is_empty());

    for _ in 0..2 {
        let client = start_with(host.session(), sink.local_addr().unwrap(), vec![]);
        connected(&client, address(slot, server));
        assert_eq!(client.lookup_count(), 1);
        client.stop();
        wait_for(|| host.status().paths.is_empty());
        list.lock().unwrap().reverse();
    }
    legacy.config.stop.store(true, Ordering::Release);
    legacy
        .worker
        .lock()
        .unwrap()
        .take()
        .unwrap()
        .join()
        .unwrap();
    list.lock()
        .unwrap()
        .retain(|profile| profile.id != legacy.id);

    // An invite cannot use a private network without explicit admission.
    host.set_devices(vec![phone.clone()]);
    let unpaired = Node::bind("127.0.0.1:0".parse().unwrap(), vec![]).unwrap();
    let mut tried = Vec::new();
    let targets = std::slice::from_ref(&target);
    let unanswered = probe(&unpaired, &Keys::new(secret), targets, &mut tried).unwrap();
    assert!(probe(&unpaired, &Keys::new(secret), targets, &mut tried).is_none());
    wait_for(|| match unanswered.poll() {
        Poll::Ready(reply) => {
            assert!(reply.is_none());
            true
        }
        Poll::Pending => false,
    });
    drop(unanswered);
    unpaired.stop();
    host.set_devices_with_networks(vec![phone.clone()], &["phone".to_owned()]);
    lose_punches.store(true, Ordering::Release);
    // A provider with an authenticated answer but dropped tunnel packets still
    // refreshes the session for a native retry.
    let blocked = |session| {
        let gate = native_on_retry(native);
        let client = start_with(session, gate.local_addr().unwrap(), vec![]);
        (client, gate)
    };
    let (failed, gate) = blocked([42; 16]);
    connected(&failed, gate.local_addr().unwrap());
    failed.stop();
    wait_for(|| host.status().paths.is_empty());
    gate.stop();
    lose_punches.store(false, Ordering::Release);
    // Both routes work, including a provider that responds immediately.
    for session in [host.session(), [42; 16]] {
        let direct = connect(session);
        connected(&direct, native);
        direct.stop();
        wait_for(|| host.status().paths.is_empty());
    }
    // An unreachable native endpoint must not prevent a provider from
    // connecting. Observe the actual native punch and STUN request even
    // though the provider wins and stays up.
    let sink = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let stun = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let relayed = start_with(
        host.session(),
        sink.local_addr().unwrap(),
        vec![stun.local_addr().unwrap().to_string()],
    );
    connected(&relayed, address(slot, server));
    assert!(wire::punch_session(&received(&sink)).is_some());
    assert!(crate::stun::is_stun(&received(&stun)));
    connected(&relayed, address(slot, server));
    relayed.stop();
    let stale = start_with([42; 16], sink.local_addr().unwrap(), vec![]);
    connected(&stale, address(slot, server));
    host.set_devices(vec![]);
    assert!(host.status().paths.is_empty());
    wait_for(
        || matches!(stale.status(), Status::Failed(reason) if reason.contains("the other side ended the connection")),
    );
    stale.stop();
    host.set_devices_with_networks(vec![phone], &["phone".to_owned()]);
    // Only the client times out. Neither membership has been removed on the
    // device, and a close from a no-longer-reachable host cannot get through.
    let (isolated, gate) = blocked(host.session());
    connected(&isolated, address(slot, server));
    lose_punches.store(true, Ordering::Release);
    isolated.expire_peer_for_test();
    connected(&isolated, gate.local_addr().unwrap());
    isolated.stop();
    wait_for(|| host.status().paths.is_empty());
    gate.stop();
    lose_punches.store(false, Ordering::Release);
    // In the other direction the host expires first and its close reaches
    // the device. Retry with a fresh native session without a client timeout.
    let (one_way, gate) = blocked(host.session());
    connected(&one_way, address(slot, server));
    host.expire_peer_for_test();
    wait_for(|| match one_way.status() {
        Status::Connected { peer, .. } => peer == gate.local_addr().unwrap(),
        Status::Failed(reason) => panic!("host timeout ended the attempt: {reason}"),
        _ => false,
    });
    one_way.stop();
    wait_for(|| host.status().paths.is_empty());
    gate.stop();
    let (client, gate) = blocked([42; 16]);
    connected(&client, address(slot, server));
    super::super::remove(&other.id).unwrap();
    connected(&client, address(slot, server));
    super::super::remove(&p.id).unwrap();
    assert!(socket_for(address(slot, server)).is_none());
    connected(&client, gate.local_addr().unwrap());
    assert!(
        !host
            .status()
            .paths
            .iter()
            .any(|path| path.connected && path.peer.is_some_and(is_virtual))
    );
    client.stop();
    gate.stop();
    host.stop();
    link.join().unwrap();
    std::fs::remove_dir(root).unwrap();
}
