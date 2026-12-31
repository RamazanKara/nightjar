//! Host rendezvous service unit and loopback tests.

use super::*;

impl HostService {
    /// Expire the only path without waiting for the host's 45-second idle timer.
    pub(crate) fn expire_peer_for_test(&self) {
        assert!(matches!(paths(self, 1).as_slice(), [path] if path.connected));
        let tunnels = self.shared.tunnels.read().unwrap();
        let (_, path) = tunnels.values().next().unwrap();
        path.close(tunnel::PEER_TIMEOUT);
    }
}

fn config() -> HostConfig {
    HostConfig {
        ports: Ports::default(),
        service: "127.0.0.1".parse().unwrap(),
        per_device_source: false,
        bind: "127.0.0.1:0".parse().unwrap(),
        local_ipv6: Vec::new(),
        stun_servers: Vec::new(),
        bootstrap: Vec::new(),
    }
}

/// The host's paths, once `count` of them are there (a punch starts its path on a thread of
/// its own), or after two seconds.
fn paths(host: &HostService, count: usize) -> Vec<PathStatus> {
    for _ in 0..100 {
        let paths = host.status().paths;
        if paths.len() >= count && paths.iter().all(|path| path.connected) {
            return paths;
        }
        thread::sleep(Duration::from_millis(20));
    }
    host.status().paths
}

#[test]
fn a_device_that_is_not_trying_is_looked_for_less_often() {
    let device = Device {
        id: "a".into(),
        name: "Phone".into(),
        secret: [3; 32],
    };
    let keys = Keys::new(device.secret);
    let mut state = DeviceState {
        tag: keys.device_tag(&[1; 16]),
        keys,
        device,
        published: None,
        publish_retry_at: None,
        publish_failures: 0,
        last_poll: None,
        polling: false,
        heard: None,
        answered: None,
        from_future: None,
    };
    let now = 3_600_000;
    assert_eq!(poll_interval(&state, &[], &[], now), Some(POLL_IDLE));
    // A path that is still being punched, or a record that answered lately, keeps it fast.
    assert_eq!(
        poll_interval(&state, &[state.tag], &[], now),
        Some(POLL_EVERY)
    );
    state.heard = Some(now - ACTIVE_FOR + 1);
    assert_eq!(poll_interval(&state, &[], &[], now), Some(POLL_EVERY));
    state.heard = Some(now - ACTIVE_FOR);
    assert_eq!(poll_interval(&state, &[], &[], now), Some(POLL_IDLE));
    // A connected path that is heard from needs no look at all.
    assert_eq!(poll_interval(&state, &[state.tag], &[state.tag], now), None);
    state.heard = Some(now);
    assert_eq!(poll_interval(&state, &[state.tag], &[state.tag], now), None);
}

/// The loop's once-a-second prune never write-locks the map while every path is open, so the
/// receive thread's per-datagram read lock is never queued behind it; and `receive` holds no
/// lock through a tunnel's handling.
#[test]
fn pruning_paths_leaves_the_receive_lock_alone_unless_one_closed() {
    let host = HostService::start(config()).unwrap();
    let device = Device {
        id: "a".into(),
        name: "Phone".into(),
        secret: [3; 32],
    };
    host.set_devices(vec![device.clone()]);
    let path = Keys::new(device.secret).path(&host.session(), &[9; 16]);
    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut punch =
        wire::Sealer::new(&path.client_to_host, path.tag, [9; 16]).seal(wire::Kind::Punch, 0, &[]);
    host.receive(&mut punch, probe.local_addr().unwrap());
    assert_eq!(paths(&host, 1).len(), 1);

    // A reader (a datagram being looked up) holds the map: the prune must not wait for it.
    let reader = host.shared.tunnels.read().unwrap();
    let (done, finished) = std::sync::mpsc::channel();
    let pruning = host.clone();
    thread::spawn(move || {
        pruning.prune_closed();
        let _ = done.send(());
    });
    assert!(
        finished.recv_timeout(Duration::from_secs(5)).is_ok(),
        "the prune waited for a reader with every path open"
    );
    drop(reader);

    // A closed path is dropped, once the readers are gone.
    for (_, tunnel) in host.shared.tunnels.read().unwrap().values() {
        tunnel.close("test");
    }
    host.prune_closed();
    assert!(host.shared.tunnels.read().unwrap().is_empty());
    host.stop();
}

/// A device whose path is connected and heard from is not looked for in the DHT; one with
/// no path is.
#[test]
fn a_connected_path_is_not_polled_but_an_absent_device_is() {
    let host = HostService::start(config()).unwrap();
    let phone = Device {
        id: "a".into(),
        name: "Phone".into(),
        secret: [3; 32],
    };
    let tablet = Device {
        id: "b".into(),
        name: "Tablet".into(),
        secret: [5; 32],
    };
    host.set_devices(vec![phone.clone(), tablet.clone()]);
    let path = Keys::new(phone.secret).path(&host.session(), &[9; 16]);
    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut punch =
        wire::Sealer::new(&path.client_to_host, path.tag, [9; 16]).seal(wire::Kind::Punch, 0, &[]);
    host.receive(&mut punch, probe.local_addr().unwrap());
    assert_eq!(paths(&host, 1).len(), 1);

    // The loop's first round may have looked for both before the path was there.
    for state in host.shared.devices.lock().unwrap().iter_mut() {
        state.last_poll = None;
        state.polling = false;
    }
    host.serve_devices();
    let polled = |host: &HostService, id: &str| {
        let devices = host.shared.devices.lock().unwrap();
        devices
            .iter()
            .find(|state| state.device.id == id)
            .unwrap()
            .last_poll
            .is_some()
    };
    assert!(!polled(&host, "a"), "a healthy connected path was polled");
    assert!(polled(&host, "b"), "an absent device was not polled");
    host.stop();
}

/// A device that started again punches through a path that still looks connected, at once;
/// an unstamped, stale, older or forged punch (what a replay on the way can send) cannot.
#[test]
fn a_device_that_started_again_replaces_its_connected_path_at_once() {
    let host = HostService::start(config()).unwrap();
    let device = Device {
        id: "a".into(),
        name: "Phone".into(),
        secret: [3; 32],
    };
    host.set_devices(vec![device.clone()]);
    let keys = Keys::new(device.secret);
    let tag = keys.device_tag(&host.session());
    let punch = |secret: [u8; 32], session: [u8; 16], stamp: Option<u64>| {
        let path = Keys::new(secret).path(&host.session(), &session);
        let payload = stamp.map(wire::punch_stamp);
        wire::Sealer::new(&path.client_to_host, path.tag, session).seal(
            wire::Kind::Punch,
            0,
            payload.as_ref().map_or(&[][..], |bytes| &bytes[..]),
        )
    };
    let session = |host: &HostService| {
        host.shared
            .tunnels
            .read()
            .unwrap()
            .get(&tag)
            .map(|(session, _)| *session)
    };
    let old_address = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let new_address = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let now = unix_now();

    host.receive(
        &mut punch(device.secret, [9; 16], Some(now - 10)),
        old_address.local_addr().unwrap(),
    );
    assert_eq!(paths(&host, 1).len(), 1);
    assert_eq!(session(&host), Some([9; 16]));

    // None of these replaces it: no clock, a stale one, one from before the old session
    // began, or another device's keys.
    let refused = [
        punch(device.secret, [8; 16], None),
        punch(device.secret, [8; 16], Some(now - 1_000)),
        punch(device.secret, [8; 16], Some(now - 10)),
        punch(device.secret, [8; 16], Some(now - 20)),
        punch([4; 32], [8; 16], Some(now)),
    ];
    for mut forged in refused {
        host.receive(&mut forged, new_address.local_addr().unwrap());
    }
    thread::sleep(Duration::from_millis(300));
    assert_eq!(session(&host), Some([9; 16]));
    assert_eq!(paths(&host, 1).len(), 1);

    // The device's next session, stamped after the old one began, takes over in a moment.
    let started = std::time::Instant::now();
    host.receive(
        &mut punch(device.secret, [8; 16], Some(now)),
        new_address.local_addr().unwrap(),
    );
    while session(&host) != Some([8; 16]) && started.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(session(&host), Some([8; 16]));
    let took = started.elapsed();
    // ~0.1 s alone; the bound only says "not the 45 s of a silent path", under a loaded test run.
    assert!(took < Duration::from_secs(5), "{took:?}");
    let paths = paths(&host, 1);
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].peer, Some(new_address.local_addr().unwrap()));

    // The old session's punch, replayed now, does not take it back.
    host.receive(
        &mut punch(device.secret, [9; 16], Some(now - 10)),
        old_address.local_addr().unwrap(),
    );
    host.receive(
        &mut punch(device.secret, [9; 16], None),
        old_address.local_addr().unwrap(),
    );
    thread::sleep(Duration::from_millis(300));
    assert_eq!(session(&host), Some([8; 16]));
    host.stop();
}

#[test]
fn only_a_paired_devices_punch_opens_a_path() {
    let host = HostService::start(config()).unwrap();
    let device = Device {
        id: "a".into(),
        name: "Phone".into(),
        secret: [3; 32],
    };
    host.set_devices(vec![device.clone()]);
    let keys = Keys::new(device.secret);
    let path = keys.path(&host.session(), &[9; 16]);
    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let from = probe.local_addr().unwrap();

    // A stranger's punch with the right tag but another secret opens nothing.
    let stranger = Keys::new([4; 32]).path(&host.session(), &[9; 16]);
    let forged = wire::Sealer::new(&stranger.client_to_host, path.tag, [9; 16]).seal(
        wire::Kind::Punch,
        0,
        &[],
    );
    host.receive(&mut forged.clone(), from);
    assert!(host.status().paths.is_empty());

    let punch =
        wire::Sealer::new(&path.client_to_host, path.tag, [9; 16]).seal(wire::Kind::Punch, 0, &[]);
    host.receive(&mut punch.clone(), from);
    let paths = paths(&host, 1);
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].device, "Phone");
    assert!(paths[0].connected);

    // Unpairing closes it.
    host.set_devices(Vec::new());
    assert!(host.status().paths.is_empty());
    host.stop();
}

#[test]
fn a_host_on_one_address_serves_one_device_at_a_time() {
    let host = HostService::start(config()).unwrap();
    let phone = Device {
        id: "a".into(),
        name: "Phone".into(),
        secret: [3; 32],
    };
    let tablet = Device {
        id: "b".into(),
        name: "Tablet".into(),
        secret: [5; 32],
    };
    host.set_devices(vec![phone.clone(), tablet.clone()]);
    let punch = |device: &Device, session: [u8; 16]| {
        let path = Keys::new(device.secret).path(&host.session(), &session);
        wire::Sealer::new(&path.client_to_host, path.tag, session).seal(wire::Kind::Punch, 0, &[])
    };
    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let from = probe.local_addr().unwrap();

    host.receive(&mut punch(&phone, [9; 16]), from);
    assert_eq!(paths(&host, 1).len(), 1);
    host.receive(&mut punch(&tablet, [8; 16]), from);
    for _ in 0..100 {
        if !host.status().path_errors.is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let status = host.status();
    assert_eq!(status.paths.len(), 1);
    assert_eq!(status.paths[0].device, "Phone");
    // The tablet's wait is its own, not the DHT's.
    assert_eq!(status.path_errors.len(), 1);
    assert_eq!(status.path_errors[0].0, "Tablet");
    assert!(status.path_errors[0].1.contains("waits"));
    assert_eq!(status.dht_error, None);

    // Once the phone's path is gone, the tablet gets one, and its wait is over.
    host.set_devices(vec![tablet.clone()]);
    host.receive(&mut punch(&tablet, [8; 16]), from);
    let paths = paths(&host, 1);
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].device, "Tablet");
    assert!(host.status().path_errors.is_empty());
    host.stop();
}

#[test]
fn an_ended_session_cannot_be_reopened_until_stamp_expires() {
    let host = HostService::start(config()).unwrap();
    let device = Device {
        id: "a".into(),
        name: "Phone".into(),
        secret: [3; 32],
    };
    host.set_devices(vec![device.clone()]);
    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let from = probe.local_addr().unwrap();
    let now = unix_now();
    let punch_msg = |session: [u8; 16], stamp: Option<u64>| {
        let path = Keys::new(device.secret).path(&host.session(), &session);
        let payload = stamp.map(wire::punch_stamp);
        wire::Sealer::new(&path.client_to_host, path.tag, session).seal(
            wire::Kind::Punch,
            0,
            payload.as_ref().map_or(&[][..], |b| &b[..]),
        )
    };

    host.receive(&mut punch_msg([9; 16], Some(now)), from);
    assert_eq!(paths(&host, 1).len(), 1);

    for (_, tunnel) in host.shared.tunnels.read().unwrap().values() {
        tunnel.close("ended");
    }
    host.prune_closed();
    assert!(host.shared.tunnels.read().unwrap().is_empty());

    // Replaying the closed session's punch (with or without stamp) must not reopen it.
    host.receive(&mut punch_msg([9; 16], Some(now)), from);
    host.receive(&mut punch_msg([9; 16], None), from);
    thread::sleep(Duration::from_millis(150));
    assert!(host.shared.tunnels.read().unwrap().is_empty());

    // A fresh session for the same device opens normally.
    host.receive(&mut punch_msg([8; 16], Some(now)), from);
    assert_eq!(paths(&host, 1).len(), 1);
    host.stop();
}

#[test]
fn stun_retry_backs_off_on_failure_and_resets_on_success() {
    assert_eq!(worker::stun_retry_delay(false, 0), (5_000, 1));
    assert_eq!(worker::stun_retry_delay(false, 1), (10_000, 2));
    assert_eq!(worker::stun_retry_delay(false, 2), (20_000, 3));
    assert_eq!(worker::stun_retry_delay(false, 10), (STUN_EVERY, 11));
    assert_eq!(worker::stun_retry_delay(true, 4), (STUN_EVERY, 0));
}

#[test]
fn stop_drops_node_and_receive_cache_without_arc_cycle() {
    let host = HostService::start(config()).unwrap();
    let device = Device {
        id: "cycle-dev".into(),
        name: "Phone".into(),
        secret: [0x5A; 32],
    };
    host.set_devices(vec![device.clone()]);
    let session = [0x42; 16];
    let path = Keys::new(device.secret).path(&host.session(), &session);
    let sealer = wire::Sealer::new(&path.client_to_host, path.tag, session);

    // Send a real UDP punch + media packet to the host's Node socket so the receive thread
    // populates `ReceiveCache` with a strong `Tunnel` clone.
    let sender = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let target = host.local_addr().unwrap();
    let punch = sealer.seal(wire::Kind::Punch, 0, &wire::punch_stamp(unix_now()));
    sender.send_to(&punch, target).unwrap();
    assert_eq!(paths(&host, 1).len(), 1);

    let media = sealer.seal(wire::Kind::Keepalive, 0, &[]);
    sender.send_to(&media, target).unwrap();
    let cache_deadline = std::time::Instant::now() + Duration::from_secs(2);
    while host.shared.receive_cache.lock().unwrap().tunnels.is_empty()
        && std::time::Instant::now() < cache_deadline
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !host.shared.receive_cache.lock().unwrap().tunnels.is_empty(),
        "receive thread should populate ReceiveCache on wire traffic"
    );

    // `prune_closed` must immediately release cached tunnels without waiting for another packet.
    for (_, tunnel) in host.shared.tunnels.read().unwrap().values() {
        tunnel.close("closed for prune check");
    }
    host.prune_closed();
    assert!(
        host.shared.receive_cache.lock().unwrap().tunnels.is_empty(),
        "prune_closed must clear ReceiveCache immediately"
    );

    // Reopen with a new session, repopulate cache, and verify `set_devices` clears it too.
    let session2 = [0x43; 16];
    let path2 = Keys::new(device.secret).path(&host.session(), &session2);
    let sealer2 = wire::Sealer::new(&path2.client_to_host, path2.tag, session2);
    sender
        .send_to(
            &sealer2.seal(wire::Kind::Punch, 0, &wire::punch_stamp(unix_now())),
            target,
        )
        .unwrap();
    assert_eq!(paths(&host, 1).len(), 1);
    sender
        .send_to(&sealer2.seal(wire::Kind::Keepalive, 0, &[]), target)
        .unwrap();
    let cache_deadline = std::time::Instant::now() + Duration::from_secs(2);
    while host.shared.receive_cache.lock().unwrap().tunnels.is_empty()
        && std::time::Instant::now() < cache_deadline
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!host.shared.receive_cache.lock().unwrap().tunnels.is_empty());

    let weak_host = Arc::downgrade(&host.shared);
    let node_probe = host.shared.node.alive_probe();

    host.set_devices(Vec::new());
    assert!(
        host.shared.receive_cache.lock().unwrap().tunnels.is_empty(),
        "set_devices removing a paired device must clear ReceiveCache immediately"
    );

    // Re-add and open one more tunnel right before `stop()` to prove `stop()` drops everything
    // with zero `Arc` cycle.
    host.set_devices(vec![device.clone()]);
    let session3 = [0x44; 16];
    let path3 = Keys::new(device.secret).path(&host.session(), &session3);
    let sealer3 = wire::Sealer::new(&path3.client_to_host, path3.tag, session3);
    sender
        .send_to(
            &sealer3.seal(wire::Kind::Punch, 0, &wire::punch_stamp(unix_now())),
            target,
        )
        .unwrap();
    assert_eq!(paths(&host, 1).len(), 1);
    sender
        .send_to(&sealer3.seal(wire::Kind::Keepalive, 0, &[]), target)
        .unwrap();
    let cache_deadline = std::time::Instant::now() + Duration::from_secs(2);
    while host.shared.receive_cache.lock().unwrap().tunnels.is_empty()
        && std::time::Instant::now() < cache_deadline
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!host.shared.receive_cache.lock().unwrap().tunnels.is_empty());

    host.stop();
    assert!(host.shared.receive_cache.lock().unwrap().tunnels.is_empty());
    drop(host);

    let drop_deadline = std::time::Instant::now() + Duration::from_secs(3);
    while (weak_host.upgrade().is_some() || node_probe.is_alive())
        && std::time::Instant::now() < drop_deadline
    {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(
        weak_host.upgrade().is_none(),
        "HostService::shared leaked after stop()"
    );
    assert!(
        !node_probe.is_alive(),
        "Node::shared leaked after HostService::stop() (Arc cycle through ReceiveCache)"
    );
}

#[test]
fn stale_invalid_or_punch_ack_datagrams_are_rejected_without_active_tunnel() {
    let host = HostService::start(config()).unwrap();
    let device = Device {
        id: "stale-dev".into(),
        name: "Phone".into(),
        secret: [0x33; 32],
    };
    host.set_devices(vec![device.clone()]);
    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let from = probe.local_addr().unwrap();
    let host_addr = host.local_addr().unwrap();
    let now = unix_now();

    let seal = |session: [u8; 16], kind: wire::Kind, payload: &[u8]| {
        let path = Keys::new(device.secret).path(&host.session(), &session);
        wire::Sealer::new(&path.client_to_host, path.tag, session).seal(kind, 0, payload)
    };

    // Stale past, stale future, malformed non-empty payload, and PunchAck must all be ignored
    // even when `replacing` is `None` (both on `receive` and via real UDP `receive_cached`).
    let stale_past = now - record::CLIENT_FRESH_SECONDS - 10;
    let stale_future = now + record::CLIENT_FRESH_SECONDS + 10;
    let mut rejected = [
        seal([1; 16], wire::Kind::Punch, &wire::punch_stamp(stale_past)),
        seal([2; 16], wire::Kind::Punch, &wire::punch_stamp(stale_future)),
        seal([3; 16], wire::Kind::Punch, &[1, 2, 3]),
        seal([4; 16], wire::Kind::PunchAck, &wire::punch_stamp(now)),
    ];
    for pkt in &rejected {
        probe.send_to(pkt, host_addr).unwrap();
    }
    for pkt in &mut rejected {
        host.receive(pkt, from);
    }
    thread::sleep(Duration::from_millis(200));
    assert!(
        host.shared.tunnels.read().unwrap().is_empty(),
        "stale/malformed/PunchAck packets must not spawn tunnels when replacing is None"
    );
    let words = |host: &HostService| {
        let errors = host.status().path_errors;
        errors.into_iter().map(|(_, words)| words).next()
    };
    assert_eq!(
        words(&host).unwrap(),
        "the clocks of Phone and this PC are 3 minutes apart: set the right time on both, then connect again"
    );

    // A fresh stamped punch still opens normally over `receive_cached`.
    let fresh = seal([5; 16], wire::Kind::Punch, &wire::punch_stamp(now));
    probe.send_to(&fresh, host_addr).unwrap();
    assert_eq!(paths(&host, 1).len(), 1);
    assert_eq!(words(&host), None, "the clocks agree again");
    // With that path open, an old punch is a replay and says nothing about clocks.
    let replay = seal([6; 16], wire::Kind::Punch, &wire::punch_stamp(stale_past));
    probe.send_to(&replay, host_addr).unwrap();
    thread::sleep(Duration::from_millis(200));
    assert_eq!(words(&host), None);
    host.stop();
}

#[test]
fn active_punching_tunnel_is_protected_against_stale_older_and_unstamped_punches() {
    let host = HostService::start(config()).unwrap();
    let device = Device {
        id: "punching-dev".into(),
        name: "Phone".into(),
        secret: [0x77; 32],
    };
    host.set_devices(vec![device.clone()]);
    let keys = Keys::new(device.secret);
    let tag = keys.device_tag(&host.session());
    let peer = Peer {
        tag,
        keys: keys.clone(),
        device: device.clone(),
    };
    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let from = probe.local_addr().unwrap();
    let host_addr = host.local_addr().unwrap();
    let now = unix_now();

    // Open a tunnel directly (as `poll_device` does): it starts in `State::Punching` before any
    // punch arrives, with `epoch = now - 10`.
    let session1 = [0x11; 16];
    let tunnel1 = host
        .open(&peer, session1, now - 10, vec![from])
        .expect("initial punching tunnel");
    assert!(matches!(tunnel1.state(), State::Punching));

    let punch = |session: [u8; 16], payload: &[u8]| {
        let path = keys.path(&host.session(), &session);
        wire::Sealer::new(&path.client_to_host, path.tag, session).seal(
            wire::Kind::Punch,
            0,
            payload,
        )
    };
    let active_session = || {
        host.shared
            .tunnels
            .read()
            .unwrap()
            .get(&tag)
            .map(|(s, _)| *s)
    };

    // Unstamped, stale, older, and same-epoch punches must NOT clobber `State::Punching` on
    // either `receive_cached` or `receive`.
    let mut blocked = [
        punch([0x12; 16], &[]),
        punch([0x13; 16], &wire::punch_stamp(now - 600)),
        punch([0x14; 16], &wire::punch_stamp(now - 20)),
        punch([0x15; 16], &wire::punch_stamp(now - 10)),
    ];
    for pkt in &blocked {
        probe.send_to(pkt, host_addr).unwrap();
    }
    for pkt in &mut blocked {
        host.receive(pkt, from);
    }
    thread::sleep(Duration::from_millis(200));
    assert_eq!(active_session(), Some(session1));
    assert!(!tunnel1.is_closed());

    // A fresh punch with a strictly newer timestamp replaces the punching tunnel immediately.
    let session2 = [0x16; 16];
    probe
        .send_to(&punch(session2, &wire::punch_stamp(now)), host_addr)
        .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while active_session() != Some(session2) && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(active_session(), Some(session2));
    assert!(host.is_ended(tag, session1));
    host.stop();
}

#[test]
fn poll_device_finds_previous_window_record_concurrently_without_waiting_on_dead_current_lookup() {
    let dht_peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    dht_peer
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let dht_addr = dht_peer.local_addr().unwrap();

    let mut cfg = config();
    cfg.bootstrap = vec![dht_addr.to_string()];
    let host = HostService::start(cfg).unwrap();
    let device = Device {
        id: "a".into(),
        name: "Phone".into(),
        secret: [7; 32],
    };
    let keys = Keys::new(device.secret);
    // Pick a timestamp inside the first CLIENT_FRESH_SECONDS of an hour so both current and
    // previous windows are queried concurrently.
    let current_window = record::window(unix_now());
    let unix = current_window * record::WINDOW_SECONDS + 10;
    let prev_window = current_window - 1;
    let client_session = [0x44; 16];
    let client_record = Record {
        role: Role::Client,
        time: unix - 20,
        session: client_session,
        peer_session: host.session(),
        nat: Nat::None,
        endpoints: vec!["127.0.0.1:49000".parse().unwrap()],
        ports: None,
    };
    let prev_value = client_record.stored_value(&keys, [2; 12]);
    let prev_target = keys.target(Role::Client, prev_window);

    let responder = thread::spawn(move || {
        let mut buf = [0u8; 2048];
        for _ in 0..8 {
            let Ok((len, from)) = dht_peer.recv_from(&mut buf) else {
                break;
            };
            let Some(msg) = crate::msgpack::decode(&buf[..len]) else {
                continue;
            };
            let Some(tid) = msg.get("t").and_then(crate::msgpack::Value::as_u64) else {
                continue;
            };
            let Some(target) = msg
                .get("a")
                .and_then(|a| a.get("h"))
                .and_then(crate::msgpack::Value::as_bytes)
            else {
                continue;
            };
            if target == prev_target {
                let reply = crate::msgpack::Value::map([
                    ("t", crate::msgpack::Value::Uint(tid)),
                    ("y", crate::msgpack::Value::str("r")),
                    (
                        "r",
                        crate::msgpack::Value::map([
                            ("id", crate::msgpack::Value::bin([6u8; 20])),
                            ("token", crate::msgpack::Value::bin(*b"tok")),
                            (
                                "values",
                                crate::msgpack::Value::Array(vec![prev_value.to_msgpack()]),
                            ),
                        ]),
                    ),
                ])
                .encode();
                let _ = dht_peer.send_to(&reply, from);
                break;
            }
            // Drop current-window lookup to simulate a missing/blackholed query.
        }
    });

    host.set_devices(vec![device.clone()]);
    let started = std::time::Instant::now();
    let queries = keys.lookup_targets(Role::Client, unix, true);
    host.poll_device(&device.id, &keys, unix, &queries);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "poll_device serialized or waited on dead current-window query: {:?}",
        started.elapsed()
    );
    let heard = host
        .shared
        .devices
        .lock()
        .unwrap()
        .iter()
        .find(|s| s.device.id == device.id)
        .and_then(|s| s.heard);
    assert!(heard.is_some());
    host.stop();
    responder.join().unwrap();
}

/// The lightweight outer query APIs follow authenticated connect, roam (IPv4 and IPv6),
/// disconnect and replacement without `status()`, without locking every tunnel, and without
/// allocating, while `outer_route_revision` advances monotonically on every change.
#[test]
fn outer_peer_family_and_route_revision_track_connect_roam_disconnect_and_replace() {
    let host = HostService::start(config()).unwrap();
    let device = Device {
        id: "wan-dev".into(),
        name: "Phone".into(),
        secret: [0x51; 32],
    };
    host.set_devices(vec![device.clone()]);
    let inner_ip: IpAddr = host.shared.config.service;
    let mapped_inner: IpAddr = "::ffff:127.0.0.1".parse().unwrap();
    let keys = Keys::new(device.secret);
    let sealer_for = |session: [u8; 16]| {
        let path = keys.path(&host.session(), &session);
        wire::Sealer::new(&path.client_to_host, path.tag, session)
    };
    let initial_revision = host.outer_route_revision();

    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let from = probe.local_addr().unwrap();
    let now = unix_now();
    let sealer = sealer_for([0x23; 16]);
    let mut punch = sealer.seal(wire::Kind::Punch, 0, &wire::punch_stamp(now));
    host.receive(&mut punch, from);
    assert_eq!(paths(&host, 1).len(), 1);
    let wait_outer = |expected: Option<SocketAddr>| {
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            if host.outer_peer_for_inner_ip(inner_ip) == expected {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "outer peer did not become {expected:?}, stayed {:?}",
                host.outer_peer_for_inner_ip(inner_ip)
            );
            thread::sleep(Duration::from_millis(10));
        }
    };
    wait_outer(Some(from));

    // Queries must not touch status() or the tunnels lock.
    {
        let _status = host.shared.status.lock().unwrap();
        let _tunnels = host.shared.tunnels.write().unwrap();
        assert_eq!(host.outer_peer_for_inner_ip(inner_ip), Some(from));
        assert_eq!(host.outer_peer_for_inner_ip(mapped_inner), Some(from));
        assert_eq!(host.outer_is_ipv6_for_inner_ip(inner_ip), Some(false));
        assert_eq!(host.outer_is_ipv6_for_inner_ip(mapped_inner), Some(false));
    }
    let after_connect = host.outer_route_revision();
    assert!(
        after_connect > initial_revision,
        "connect did not advance revision: {initial_revision} -> {after_connect}"
    );

    // Authenticated roam to another IPv4 address advances the peer and revision.
    let roamed_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let roamed = roamed_socket.local_addr().unwrap();
    let mut keepalive = sealer.seal(wire::Kind::Keepalive, 0, &[]);
    host.receive(&mut keepalive, roamed);
    assert_eq!(host.outer_peer_for_inner_ip(inner_ip), Some(roamed));
    assert_eq!(host.outer_is_ipv6_for_inner_ip(inner_ip), Some(false));
    let after_roam = host.outer_route_revision();
    assert!(after_roam > after_connect);

    // Authenticated roam to an IPv6 outer endpoint flips the atomic family snapshot.
    let v6_peer: SocketAddr = "[2001:db8::77]:40000".parse().unwrap();
    let mut keepalive_v6 = sealer.seal(wire::Kind::Keepalive, 0, &[]);
    host.receive(&mut keepalive_v6, v6_peer);
    assert_eq!(host.outer_peer_for_inner_ip(inner_ip), Some(v6_peer));
    assert_eq!(host.outer_is_ipv6_for_inner_ip(inner_ip), Some(true));
    let after_roam_v6 = host.outer_route_revision();
    assert!(after_roam_v6 > after_roam);

    // Disconnect clears the peer and family, and advances revision even before prune.
    let tunnels: Vec<Tunnel> = host
        .shared
        .tunnels
        .read()
        .unwrap()
        .values()
        .map(|(_, tunnel)| tunnel.clone())
        .collect();
    assert_eq!(tunnels.len(), 1);
    tunnels[0].close("test disconnect");
    assert_eq!(host.outer_peer_for_inner_ip(inner_ip), None);
    assert_eq!(host.outer_is_ipv6_for_inner_ip(inner_ip), None);
    let after_disconnect = host.outer_route_revision();
    assert!(after_disconnect > after_roam_v6);

    host.prune_closed();
    assert_eq!(host.outer_peer_for_inner_ip(inner_ip), None);
    let after_prune = host.outer_route_revision();
    assert!(after_prune > after_disconnect);

    // A newer session replaces the old tunnel (removal/insertion) and advances revision.
    let new_from_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let new_from = new_from_socket.local_addr().unwrap();
    let new_sealer = sealer_for([0x24; 16]);
    let mut new_punch = new_sealer.seal(
        wire::Kind::Punch,
        0,
        &wire::punch_stamp(unix_now().max(now) + 2),
    );
    host.receive(&mut new_punch, new_from);
    wait_outer(Some(new_from));
    assert_eq!(host.outer_is_ipv6_for_inner_ip(inner_ip), Some(false));
    let after_replace = host.outer_route_revision();
    assert!(
        after_replace > after_prune,
        "replacement did not advance revision: {after_prune} -> {after_replace}"
    );

    host.stop();
}

#[test]
fn device_and_client_config_debug_redact_secrets() {
    let device = Device {
        id: "dev-1".into(),
        name: "Phone".into(),
        secret: [0xA5; 32],
    };
    let dev_dbg = format!("{device:?}");
    assert!(!dev_dbg.contains("secret"), "{dev_dbg}");
    assert!(!dev_dbg.contains("165"), "{dev_dbg}");

    let cfg = crate::client::ClientConfig {
        host_id: "host-1".into(),
        secret: [0x5A; 32],
        known: None,
        stun_servers: Vec::new(),
        bootstrap: Vec::new(),
        head_start: Duration::ZERO,
    };
    let cfg_dbg = format!("{cfg:?}");
    assert!(!cfg_dbg.contains("secret"), "{cfg_dbg}");
    assert!(!cfg_dbg.contains("90"), "{cfg_dbg}");
}

#[test]
fn unstamped_ended_session_stays_blocked_and_starting_deduplicates_per_tag() {
    let host = HostService::start(config()).unwrap();
    let device = Device {
        id: "legacy-dev".into(),
        name: "Phone".into(),
        secret: [0x66; 32],
    };
    host.set_devices(vec![device.clone()]);
    let keys = Keys::new(device.secret);
    let tag = keys.device_tag(&host.session());
    let probe = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let from = probe.local_addr().unwrap();

    // Unstamped legacy session (`epoch == 0`) stays recorded in `ended` with `u64::MAX`
    // so it cannot be replayed after 240 s.
    let legacy_session = [0x91; 16];
    host.mark_ended(tag, legacy_session, 0);
    assert_eq!(
        host.shared
            .ended
            .lock()
            .unwrap()
            .get(&(tag, legacy_session))
            .copied(),
        Some(u64::MAX)
    );
    assert!(host.is_ended(tag, legacy_session));

    // While `tag` is already in `starting`, a burst of punches for distinct sessions of the
    // same device must not open a tunnel or insert a second concurrent start entry.
    host.shared.starting.lock().unwrap().insert(tag);
    let now = unix_now();
    for b in 1u8..=4 {
        let session = [b; 16];
        let path = keys.path(&host.session(), &session);
        let mut punch = wire::Sealer::new(&path.client_to_host, path.tag, session).seal(
            wire::Kind::Punch,
            0,
            &wire::punch_stamp(now),
        );
        host.receive(&mut punch, from);
    }
    thread::sleep(Duration::from_millis(120));
    assert!(
        host.shared.tunnels.read().unwrap().is_empty(),
        "punches arriving while tag is already starting must be coalesced"
    );
    host.shared.starting.lock().unwrap().remove(&tag);

    // Once `starting` clears, a fresh punch opens normally.
    let session = [0x99; 16];
    let path = keys.path(&host.session(), &session);
    let mut punch = wire::Sealer::new(&path.client_to_host, path.tag, session).seal(
        wire::Kind::Punch,
        0,
        &wire::punch_stamp(now),
    );
    host.receive(&mut punch, from);
    assert_eq!(paths(&host, 1).len(), 1);
    host.stop();
}

#[test]
fn pairing_source_is_wan_before_connect_and_after_close() {
    use std::net::Ipv4Addr;
    let bind = Ipv4Addr::LOCALHOST;
    let alias = Ipv4Addr::new(127, 78, 4, 5);
    let port = pairing_source(bind.into(), alias.into(), 0);
    assert_ne!(port, 0);
    let source = SocketAddr::from((bind, port));
    assert!(crate::peers::is_tunnelled(source));
    let peer = pairing_peer(source);
    assert_eq!(peer.ip(), alias);
    assert_eq!(pairing_source(bind.into(), alias.into(), port), 1);
    assert!(!crate::peers::is_tunnelled(source));
    assert!(crate::peers::is_tunnelled(peer));
    assert_eq!(pairing_peer(source), source);

    let port = pairing_source(bind.into(), alias.into(), 0);
    assert_ne!(port, 0);
    assert_eq!(pairing_source(bind.into(), 0, port), 0);
    assert!(!crate::peers::is_tunnelled((bind, port).into()));
}

#[test]
fn pairing_source_bound_dial_uses_the_registered_port() {
    use socket2::{Domain, Socket, Type};
    use std::net::{Ipv4Addr, TcpListener};
    let bind =
        std::env::var("RUBYLIGHT_TEST_BIND").map_or(Ipv4Addr::LOCALHOST, |v| v.parse().unwrap());
    let alias = Ipv4Addr::new(127, 78, 4, 6);
    let listener = TcpListener::bind((bind, 0)).unwrap();
    let port = pairing_source(bind.into(), alias.into(), 0);
    assert_ne!(port, 0);
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None).unwrap();
    socket.bind(&SocketAddr::from((bind, port)).into()).unwrap();
    socket
        .connect_timeout(
            &listener.local_addr().unwrap().into(),
            Duration::from_secs(3),
        )
        .unwrap();
    let (_, source) = listener.accept().unwrap();
    assert_eq!(source, SocketAddr::from((bind, port)));
    assert!(crate::peers::is_tunnelled(source));
    assert_eq!(pairing_peer(source).ip(), alias);
    assert_eq!(pairing_source(bind.into(), alias.into(), port), 1);
    assert!(!crate::peers::is_tunnelled(source));
}

/// RTSP and media sockets of the built-in Tailscale's devices can have one port number at once.
#[test]
fn a_media_socket_keeps_its_device_when_a_connection_with_its_port_ends() {
    use std::net::Ipv4Addr;
    let bind = Ipv4Addr::LOCALHOST;
    let (phone, tablet) = (Ipv4Addr::new(127, 78, 4, 7), Ipv4Addr::new(127, 78, 4, 8));
    let port = pairing_source(bind.into(), tablet.into(), 0);
    let source = SocketAddr::from((bind, port));
    media_source(bind.into(), phone.into(), port);
    assert_eq!(media_peer(source).ip(), phone);
    assert_eq!(pairing_peer(source).ip(), tablet);
    assert_eq!(pairing_source(bind.into(), tablet.into(), port), 1);
    assert_eq!(media_peer(source).ip(), phone);
    let mapped = SocketAddr::new(bind.to_ipv6_mapped().into(), port);
    assert_eq!(media_peer(mapped).ip(), phone);
    assert!(crate::peers::is_tunnelled(source));

    // And the other way round.
    let port = pairing_source(bind.into(), tablet.into(), 0);
    let other = SocketAddr::from((bind, port));
    media_source(bind.into(), phone.into(), port);
    media_source(bind.into(), 0, port);
    assert!(crate::peers::is_tunnelled(other));
    assert_eq!(pairing_source(bind.into(), 0, port), 0);
    assert!(!crate::peers::is_tunnelled(other));

    media_source(bind.into(), 0, source.port());
    assert_eq!(media_peer(source), source);
    assert!(!crate::peers::is_tunnelled(source));
}
