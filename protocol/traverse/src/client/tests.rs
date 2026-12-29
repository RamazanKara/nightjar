//! A device's paths while another program holds the PC's port numbers on every address of the device.

use super::*;
use crate::tunnel::{Protocol, held::Held, local_end};

fn held(place: u16) -> (Held, Ports) {
    let held = Held::a_pcs(place);
    let (tcp, udp) = (held.tcp_ports(), held.udp_ports());
    let ports = Ports {
        http: tcp[0],
        https: tcp[1],
        rtsp: tcp[2],
        video: udp[0],
        audio: udp[1],
        control: udp[2],
        mic: udp[3],
    };
    (held, ports)
}

fn config(slot: &str, ports: Ports) -> ClientConfig {
    ClientConfig {
        host_id: slot.into(),
        secret: [0x5a; 32],
        known: Some(HostInfo {
            session: Some([0x11; 16]),
            endpoints: vec!["127.0.0.1:9".parse().unwrap()],
            nat: Nat::None,
            ports,
        }),
        stun_servers: Vec::new(),
        bootstrap: Vec::new(),
        head_start: Duration::ZERO,
    }
}

/// The path's address, None where the system knows only 127.0.0.1 (macOS).
fn address(slot: &str) -> Option<IpAddr> {
    let wanted = ClientConfig::loopback_for(slot);
    (tunnel::bindable_loopback(wanted) == wanted).then_some(wanted)
}

fn started(path: &ClientTunnel) -> Status {
    let deadline = Instant::now() + Duration::from_secs(5);
    while path.status() == Status::LookingUp && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    path.status()
}

/// Another program's ports cost no wait, and a path that starts again has the numbers of the one
/// before it: a stream that waits for it still sends there.
#[test]
fn a_path_opens_at_once_beside_the_program_and_again_on_the_same_ports() {
    let slot = "moved-again";
    let Some(local) = address(slot) else {
        return;
    };
    let (_held, ports) = held(5);
    let video = SocketAddr::new(local, ports.video);
    let mut before = None;
    for _ in 0..3 {
        let began = Instant::now();
        let path = ClientTunnel::start(config(slot, ports));
        assert_eq!(started(&path), Status::Punching);
        assert!(began.elapsed() < Duration::from_millis(REPLACE_WAIT / 2));
        let here = local_end(video, Protocol::Udp);
        assert_ne!(here, video);
        assert_eq!(*before.get_or_insert(here), here);
        path.stop();
    }
}

/// The PC started again with other ports while its path was being opened, and those are free here:
/// how the old path's were moved no longer counts.
#[test]
fn a_replaced_path_leads_to_the_new_ports_and_no_longer_to_the_old() {
    let slot = "moved-replaced";
    let Some(local) = address(slot) else {
        return;
    };
    let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
    let keys = Keys::new([0x5a; 32]);
    let (path, _launch) = ClientTunnel::prepare();
    let target = |ports| Target::known(&config(slot, ports).known.unwrap()).unwrap();
    let ends = |ports: &Ports| {
        let tcp = [ports.http, ports.https, ports.rtsp].map(|port| (port, Protocol::Tcp));
        let udp = [ports.video, ports.audio, ports.control, ports.mic];
        tcp.into_iter()
            .chain(udp.map(|port| (port, Protocol::Udp)))
            .map(|(port, protocol)| local_end(SocketAddr::new(local, port), protocol).port())
            .collect::<Vec<_>>()
    };
    let closed = |ends: &[u16]| {
        let mut listeners = ends[..3].iter();
        listeners.all(|&port| std::net::TcpListener::bind((local, port)).is_ok())
    };
    let (_held, before) = held(6);
    let after = held(6).1;
    let old = path
        .open_path_retrying(&node, &keys, [1; 16], local, target(before))
        .unwrap();
    let moved = ends(&before);
    assert_ne!(moved[0], before.http);
    assert!(!closed(&moved));
    let new = path
        .replace_path(&node, &keys, [1; 16], local, old, target(after))
        .unwrap();
    assert_eq!(ends(&after)[0], after.http);
    assert!(!closed(&ends(&after)));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !closed(&moved) {
        assert!(Instant::now() < deadline, "the old path keeps its ports");
        thread::sleep(Duration::from_millis(10));
    }
    new.tunnel.close("test over");
    node.stop();
}

/// Where no numbers are left, the words say what helps.
#[test]
fn a_device_without_ports_for_a_path_says_what_helps() {
    let slot = "moved-nowhere";
    let Some(local) = address(slot) else {
        return;
    };
    // Takes the HTTP port wherever the path would look for it next, until it would look no further.
    let all_blocks = || {
        let (pc, ports) = held(7);
        let http = SocketAddr::new(local, ports.http);
        let mut taken = vec![pc];
        while let Some(next) = Held::take(&[local_end(http, Protocol::Tcp).port()], &[]) {
            taken.push(next);
        }
        // A program that has one of these numbers at a single address ends this early.
        (taken.len() == 17).then_some((taken, ports))
    };
    let (_taken, ports) = (0..8).find_map(|_| all_blocks()).expect("numbers");
    let path = ClientTunnel::start(config(slot, ports));
    let Status::Failed(words) = started(&path) else {
        panic!("{:?}", path.status());
    };
    assert!(words.starts_with(PORTS_TAKEN), "{words}");
}

impl ClientTunnel {
    /// Drive the same timeout as the tunnel timer without waiting through 45 seconds of silence.
    pub(crate) fn expire_peer_for_test(&self) {
        let tunnel = self.shared.tunnel.lock().unwrap().clone().unwrap();
        tunnel.close(tunnel::PEER_TIMEOUT);
    }

    pub(crate) fn peer_shutdown_for_test(
        targets: &[Destination],
        failed_at: Instant,
        cancel_before_poll: bool,
    ) -> Self {
        close_before_poll(10, true, &[], targets, Some(failed_at), cancel_before_poll)
    }
}

#[test]
fn fallback_keeps_the_live_session_against_a_stale_signed_directory() {
    let keys = Keys::new([0x5a; 32]);
    let mut known = config(
        "session-refresh",
        Ports {
            http: 47989,
            https: 47984,
            ..Default::default()
        },
    )
    .known
    .unwrap();
    let native = known.endpoints.clone();
    let old = known.session.unwrap();
    let reply = Record {
        role: Role::Host,
        time: 123_456,
        session: [0x22; 16],
        peer_session: [9; 16],
        nat: Nat::Unknown,
        endpoints: vec!["[100::abcd]:47998".parse().unwrap()],
        ports: Some(Ports {
            http: 48001,
            https: 48002,
            ..known.ports
        }),
    };
    let live = LiveSession::learn(&reply, Some(&mut known));
    let target = Target::known(&known).unwrap();
    assert_eq!(target.session, reply.session);
    assert_eq!(target.endpoints, native);
    assert_eq!(target.ports, reply.ports.unwrap());

    let window = record::window(reply.time);
    let entry = |session, time| Record {
        role: Role::Host,
        time,
        session,
        peer_session: [0; 16],
        nat: Nat::None,
        endpoints: native.clone(),
        ports: Some(known.ports),
    };
    for time in [reply.time - 1, reply.time] {
        let stale = entry(old, time);
        let value = stale.stored_value(&keys, crate::crypto::random());
        assert_eq!(
            directory_record(&keys, window, std::slice::from_ref(&value), None),
            Some(stale.clone())
        );
        assert!(directory_record(&keys, window, &[value], Some(live)).is_none());
    }
    // Same-session candidates remain useful. A later PC restart must win.
    for record in [
        entry(reply.session, reply.time - 1),
        entry([0x33; 16], reply.time + 1),
    ] {
        let value = record.stored_value(&keys, crate::crypto::random());
        assert_eq!(
            directory_record(&keys, window, &[value], Some(live)),
            Some(record)
        );
    }
}

#[test]
fn authenticated_close_before_first_connected_poll_does_not_retry_native() {
    check_close_before_poll(8, &[]);
}

#[test]
fn private_retry_close_before_first_poll_recovers_only_an_established_path() {
    check_close_before_poll(9, crate::overlay::RETRY);
}

#[test]
fn cancelling_as_the_receiver_opens_keeps_the_first_result() {
    use crate::wire::{Kind, Sealer};
    let earlier = Instant::now() - Duration::from_secs(55);
    let targets = Destination::parse(&serde_json::json!([{
        "id": "11111111111111111111111111111111", "address": "192.0.2.1:47998"
    }]));
    let keys = Keys::new([0x5a; 32]);
    let local = tunnel::bindable_loopback(ClientConfig::loopback_for("receiver"));
    for cancel_first in [true, false] {
        let (_held, ports) = held(11);
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), vec![]).unwrap();
        let (client, _) = ClientTunnel::prepare_discovery(Discovery {
            reserved: Some(targets[0].clone()),
            targets: targets.clone(),
            public_failure: Some((earlier, UDP_BLOCKED.into())),
            ..Default::default()
        });
        *client.shared.node.lock().unwrap() = Some(node.clone());
        let target = Target {
            session: [2; 16],
            endpoints: vec![],
            nat: Nat::Unknown,
            ports,
        };
        let session = [1; 16];
        let path_keys = keys.path(&target.session, &session);
        let sealer = Sealer::new(&path_keys.host_to_client, path_keys.tag, session);
        let deliver = node.overlay_receiver();
        let peer = "[100::abcd]:47998".parse().unwrap();
        let shutdown = || {
            for kind in [Kind::PunchAck, Kind::Close] {
                assert_eq!(deliver(&mut sealer.seal(kind, 0, &[]), peer), !cancel_first);
            }
        };
        // Run inside handler installation, before open_path returns to the worker.
        let path = client
            .open_path(&node, &keys, session, local, target, |handler| {
                node.set_handler(handler);
                if !cancel_first {
                    shutdown();
                }
                if let Some(prior) = client.take_retry_failure() {
                    client.stop();
                    assert_eq!(prior.retry_since(), Some(earlier));
                    assert!(ClientTunnel::prepare_for_poll(&targets, Some(&prior)).is_none());
                }
                if cancel_first {
                    shutdown();
                }
            })
            .unwrap();
        assert_eq!(client.lookup_count(), 0);
        assert_eq!(path.tunnel.outer_revision() != 0, !cancel_first);
        if cancel_first {
            assert_eq!(client.status(), Status::Stopped);
        } else {
            assert!(matches!(client.status(), Status::Failed(reason)
                if reason.contains("the other side ended the connection")));
            assert_eq!(client.retry_since(), client.ended_at());
        }
        client.stop();
    }
}

fn check_close_before_poll(place: u16, close: &[u8]) {
    let targets = Destination::parse(&serde_json::json!([{
        "id": "11111111111111111111111111111111", "address": "192.0.2.1:47998"
    }]));
    let earlier = Instant::now() - Duration::from_secs(5);
    for failure in [None, Some(earlier)] {
        for ack in [false, true] {
            let client = close_before_poll(place, ack, close, &targets, failure, false);
            let inherited = failure.is_some() && !ack;
            let recover = close == crate::overlay::RETRY && !inherited;
            assert_eq!(client.lookup_count(), usize::from(recover));
            if close.is_empty() {
                assert!(matches!(client.status(), Status::Failed(reason)
                    if reason.contains("the other side ended the connection")));
            } else {
                assert_eq!(client.status(), Status::Failed(UDP_BLOCKED.into()));
            }
            assert_eq!(
                client.retry_since().unwrap() == earlier,
                inherited,
                "ack={ack}, previous failure={failure:?}, close={close:?}"
            );
            client.stop();
        }
    }
}

fn close_before_poll(
    place: u16,
    acknowledge: bool,
    close: &[u8],
    targets: &[Destination],
    failed_at: Option<Instant>,
    cancel_before_poll: bool,
) -> ClientTunnel {
    use crate::wire::{Kind, Sealer};
    let slot = "close-before-poll";
    let local = tunnel::bindable_loopback(ClientConfig::loopback_for(slot));
    let (_held, ports) = held(place);
    let node = Node::bind("127.0.0.1:0".parse().unwrap(), vec![]).unwrap();
    // One provider already answered. A late continuation is still under
    // the first public failure's cooldown until a path connects.
    let mut discovery = Discovery {
        targets: targets.to_vec(),
        reserved: failed_at.map(|_| targets[0].clone()),
        public_failure: failed_at.map(|at| (at, UDP_BLOCKED.into())),
        ..Default::default()
    };
    discovery.tried.lock().unwrap().push(targets[0].clone());
    let (client, _launch) = ClientTunnel::prepare_discovery(discovery.clone());
    let keys = Keys::new([0x5a; 32]);
    let session = [1; 16];
    let peer = "[100::abcd]:47998".parse().unwrap();
    let target = Target {
        session: [2; 16],
        endpoints: vec![peer],
        nat: Nat::Unknown,
        ports,
    };
    let path_keys = keys.path(&target.session, &session);
    let sealer = Sealer::new(&path_keys.host_to_client, path_keys.tag, session);
    let path = client
        .open_path_retrying(&node, &keys, session, local, target)
        .unwrap();
    if acknowledge {
        path.tunnel
            .receive(&mut sealer.seal(Kind::PunchAck, 0, &[]), peer);
        assert!(matches!(path.tunnel.state(), State::Connected(_)));
    }
    path.tunnel
        .receive(&mut sealer.seal(Kind::Close, 0, close), peer);
    assert_eq!(client.status(), Status::Punching);
    if cancel_before_poll {
        assert!(client.take_retry_failure().is_none());
        assert!(!client.is_active());
    }
    let reason = match client.wait_for_fallback(&path, local, None) {
        Ok(true) => {
            assert_eq!(close, crate::overlay::RETRY);
            client.resume_discovery(&node, &path, &mut discovery);
            assert_eq!(client.retry_since(), failed_at.filter(|_| !acknowledge));
            let mut offline = config(slot, ports);
            offline.known = None;
            client
                .discover(&node, &keys, local, &mut offline, discovery)
                .unwrap_err()
        }
        Ok(false) => panic!("the path was not cancelled"),
        Err(reason) => {
            if acknowledge {
                // A cancellation here must already see the terminal close,
                // before the worker returns its error to the launcher.
                assert_eq!(client.status(), Status::Failed(reason.clone()));
                assert!(client.take_retry_failure().is_none());
            }
            reason
        }
    };
    client.set(Status::Failed(reason));
    node.stop();
    client
}
