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
    let (tx, rx) = mpsc::channel();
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
    // Another profile with overlapping addresses never answers the challenge.
    start_worker(
        &other,
        Arc::new(Link {
            to_peer: mpsc::channel().0,
            local: device,
            healthy: AtomicBool::new(true),
            fatal: AtomicBool::new(false),
        }),
    );
    start_worker(
        &p,
        Arc::new(Link {
            to_peer: tx,
            local: device,
            healthy: AtomicBool::new(true),
            fatal: AtomicBool::new(false),
        }),
    );
    let target = Destination {
        id: p.id.clone(),
        addr: server,
    };
    let slot = p.routes.slot();
    let endpoint = p.clone();
    let lose_punches = Arc::new(AtomicBool::new(true));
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
    // A native invitation also carries a rendezvous secret. A network query
    // using that secret must receive no reply until explicitly admitted.
    host.listen_on_networks();
    let phone = Device {
        id: "phone".into(),
        name: "Phone".into(),
        secret,
    };
    host.set_devices(vec![phone.clone()]);
    let unpaired = Node::bind("127.0.0.1:0".parse().unwrap(), vec![]).unwrap();
    let unanswered = probe(&unpaired, &Keys::new(secret), std::slice::from_ref(&target)).unwrap();
    wait_for(|| match unanswered.poll() {
        Poll::Ready(reply) => {
            assert!(reply.is_none());
            true
        }
        Poll::Pending => false,
    });
    drop(unanswered);
    unpaired.stop();
    host.set_devices_with_networks(
        vec![Device {
            id: "phone".into(),
            name: "Phone".into(),
            secret,
        }],
        &["phone".to_owned()],
    );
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
    let received = |socket: &std::net::UdpSocket| {
        let mut packet = [0; 1024];
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let (size, _) = socket.recv_from(&mut packet).unwrap();
        packet[..size].to_vec()
    };
    assert!(wire::punch_session(&received(&sink)).is_some());
    assert!(crate::stun::is_stun(&received(&stun)));
    connected(&relayed, address(slot, server));
    relayed.stop();
    let stale = start_with([42; 16], sink.local_addr().unwrap(), vec![]);
    connected(&stale, address(slot, server));
    host.set_devices(vec![]);
    assert!(host.status().paths.is_empty());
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
