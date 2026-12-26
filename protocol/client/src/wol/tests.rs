//! Unit tests for `nightjar_core::wol` planning, UDP send semantics, and `WakeTargetsStore`.

use super::*;
use std::collections::BTreeMap;

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("nightjar-wol-{tag}-{nanos}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn plan_and_send_handle_dns_fallback_and_best_effort_v6() {
    let links = Links {
        broadcasts: [std::net::Ipv4Addr::new(192, 168, 1, 255)].into(),
        ipv6: [5].into(),
    };
    let host = WakeHost {
        mac: Some("02-7C-16-B4-13-4F"),
        endpoints: &[("127.0.0.1".into(), 47989)],
        wake_macs: &[],
        wake_broadcasts: &["10.0.0.255".into()],
        own_wake_macs: &["0a:00:27:00:00:05".into()],
        fallback_http_port: 47989,
    };
    let p = plan(&host, &links).unwrap();
    assert_eq!(p.payloads.len(), 2);
    assert!(p.destinations.contains(&"127.0.0.1:47998".parse().unwrap()));
    assert!(p.destinations.contains(&"10.0.0.255:9".parse().unwrap()));

    let res = send(&p, |_, dest| {
        if dest.is_ipv6() {
            Err(io::Error::other("no v6"))
        } else {
            Ok(())
        }
    });
    assert!(res.is_ok());
}

#[test]
fn wake_bursts_reach_the_lan_before_dns_and_do_not_repeat_resolved_addresses() {
    let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
    receiver
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
    let direct = "127.0.0.1:9".parse().unwrap();
    let via_name = "127.0.0.2:9".parse().unwrap();
    let links = Links {
        ipv6: [1].into(),
        ..Links::default()
    };
    let host = WakeHost {
        mac: Some("00:00:00:00:00:00"),
        endpoints: &[("pc.local".into(), 48000), ("127.0.0.1".into(), 47989)],
        wake_macs: &["02:aa:bb:cc:dd:01".into()],
        wake_broadcasts: &[],
        own_wake_macs: &[],
        fallback_http_port: 47989,
    };
    for _ in 0..3 {
        let mut batches = 0;
        prepare(&host, &links)
            .unwrap()
            .send_with(
                |plan| {
                    batches += 1;
                    if batches == 2 {
                        assert_eq!(plan.destinations, [via_name].into());
                        assert!(plan.best_effort.is_empty());
                        return Err("unavailable remote path".into());
                    }
                    assert!(
                        plan.destinations
                            .contains(&"255.255.255.255:48009".parse().unwrap())
                    );
                    assert!(plan.destinations.contains(&direct));
                    assert!(!plan.best_effort.is_empty());
                    send(plan, |payload, addr| {
                        // Deliver one destination to an ephemeral loopback port only.
                        if addr == direct {
                            sender.send_to(payload, receiver.local_addr()?)?;
                        }
                        Ok(())
                    })
                },
                |names| {
                    assert_eq!(names, &[("pc.local".to_string(), 48000)]);
                    for _ in 0..3 {
                        let mut packet = [0; 128];
                        let len = receiver
                            .recv(&mut packet)
                            .expect("broadcasts must not wait for DNS");
                        assert_eq!(len, 102);
                        assert_eq!(packet[..6], [0xff; 6]);
                        for mac in packet[6..len].as_chunks::<6>().0 {
                            assert_eq!(*mac, [2, 0xaa, 0xbb, 0xcc, 0xdd, 1]);
                        }
                    }
                    [direct, via_name].into()
                },
            )
            .unwrap();
        assert_eq!(batches, 2);
    }
}

#[test]
fn plan_preserves_scoped_ipv6_endpoints() {
    let host = WakeHost {
        mac: Some("02:7c:16:b4:13:4f"),
        endpoints: &[
            ("fe80::1%wlan0".into(), 47989),
            ("[fe80::2%3]".into(), 47989),
        ],
        wake_macs: &[],
        wake_broadcasts: &[],
        own_wake_macs: &[],
        fallback_http_port: 47989,
    };
    let p = plan(&host, &Links::default()).unwrap();
    assert!(p.destinations.iter().any(|d| matches!(
        d,
        SocketAddr::V6(v6) if *v6.ip() == "fe80::1".parse::<std::net::Ipv6Addr>().unwrap() && v6.port() == 47998
    )));
    assert!(p.destinations.iter().any(|d| matches!(
        d,
        SocketAddr::V6(v6) if *v6.ip() == "fe80::2".parse::<std::net::Ipv6Addr>().unwrap() && v6.scope_id() == 3 && v6.port() == 47998
    )));
}

#[test]
fn wake_targets_store_persists_isolates_manual_and_imports_idempotently() {
    let dir = temp_dir("store");
    let store = WakeTargetsStore::open(&dir);
    assert!(!store.has_mac("pc", Some("00:00:00:00:00:00")));
    assert!(!store.has_mac("pc", Some("invalid")));

    store
        .store_manual("pc", &["0a:00:27:00:00:05".into()])
        .unwrap();
    let b = vec!["192.168.004.255".into()];
    store
        .store_raw(
            "pc",
            Some("02:7c:16:b4:13:4f"),
            [("02:7c:16:b4:13:4f", b.as_slice())],
        )
        .unwrap();

    let loaded = store.load("pc");
    assert_eq!(loaded.macs, vec!["02:7c:16:b4:13:4f", "0a:00:27:00:00:05"]);
    assert_eq!(loaded.broadcasts, vec!["192.168.4.255"]);
    assert!(store.has_mac("pc", None));
    assert!(store.has_mac("pc", Some("00:00:00:00:00:00")));

    // Legacy import does not overwrite existing host entry.
    let mut legacy_hosts = BTreeMap::new();
    legacy_hosts.insert(
        "pc".into(),
        WakeTargetEntry {
            macs: vec!["aa:bb:cc:dd:ee:ff".into()],
            broadcasts: vec![],
        },
    );
    legacy_hosts.insert(
        "legacy".into(),
        WakeTargetEntry {
            macs: vec!["11:22:33:44:55:66".into()],
            broadcasts: vec!["10.1.0.255".into()],
        },
    );
    assert!(
        store
            .import_legacy(legacy_hosts.clone(), BTreeMap::new())
            .unwrap()
    );
    assert!(!store.import_legacy(legacy_hosts, BTreeMap::new()).unwrap());
    assert_eq!(store.load("pc").macs[0], "02:7c:16:b4:13:4f");
    assert_eq!(store.load("legacy").macs, vec!["11:22:33:44:55:66"]);

    store.forget("pc").unwrap();
    assert_eq!(store.load("pc").macs, vec!["0a:00:27:00:00:05"]);
    store.forget_host("pc").unwrap();
    assert!(store.load("pc").macs.is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unavailable_ipv4_socket_does_not_block_ipv6_wake() {
    let receiver = UdpSocket::bind("[::1]:0").unwrap();
    receiver
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let plan = Plan {
        payloads: vec![magic_packet("02:01:02:03:04:05").unwrap()],
        destinations: [
            "255.255.255.255:9".parse().unwrap(),
            receiver.local_addr().unwrap(),
        ]
        .into(),
        best_effort: BTreeSet::new(),
    };
    send_bound(
        &plan,
        Err(io::ErrorKind::Unsupported.into()),
        UdpSocket::bind("[::1]:0"),
    )
    .unwrap();
    let mut packet = [0; 102];
    assert_eq!(receiver.recv(&mut packet).unwrap(), packet.len());
    assert_eq!(packet, plan.payloads[0]);
}
