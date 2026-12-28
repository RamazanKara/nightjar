//! Regression tests for `HostManager`, `HostStore`, `PollCancel`, pairing checks,
//! tombstone races, poll cancellation on network reset, and 3+ endpoint probing (#164).

use super::client_pool::HostClientPool;
use super::manager::HostManager;
use super::pairing::{PairSecret, execute_pair_checked};
use super::poll::PollCancel;
use super::tests::{read_http_head, reply_http_xml};
use super::*;
use crate::http::HostClient;
use crate::http::identity::tests::fixture;
use nightjar_policy::hosts::HostReachState;
use std::net::TcpListener;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("nightjar-hosts-reg-{tag}-{nanos}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn repeated_polls_and_reopen_keep_the_answering_lan_endpoint_and_wake_mac() {
    let dir = temp_dir("wake");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        for mac in ["02:AA:BB:CC:DD:01", "00:00:00:00:00:00", "invalid"] {
            let (mut socket, _) = listener.accept().unwrap();
            reply_http_xml(
                &mut socket,
                &format!(
                    r#"<root status_code="200"><uniqueid>pc-wake</uniqueid><hostname>PC</hostname><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><mac>{mac}</mac><LocalIP>192.0.2.77</LocalIP></root>"#
                ),
            );
        }
    });
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let local = EndpointSlot::new("127.0.0.1", port);
    let snap = mgr
        .add_computer_blocking(HostEntry {
            local_endpoint: local.clone(),
            ..Default::default()
        })
        .unwrap();
    // An adapter named by LocalIP may be on another network. The next poll has
    // to be able to reach the address that actually answered discovery.
    assert_eq!(snap.entry.local_endpoint, local);
    drop(mgr);
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    for _ in 0..2 {
        mgr.poll_host("pc-wake", true);
        let snap = mgr.get_snapshot("pc-wake").unwrap();
        assert_eq!(snap.state, HostReachState::Online);
        assert_eq!(snap.active_endpoint, local);
        assert_eq!(snap.entry.shared.mac.as_deref(), Some("02:AA:BB:CC:DD:01"));
        assert_eq!(mgr.store().get_by_uuid("pc-wake").unwrap(), snap.entry);
    }
    server.join().unwrap();
    drop(mgr);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rediscovery_supersedes_a_poll_of_the_sleeping_pc() {
    let dir = temp_dir("wake-race");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let old = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut entry = HostEntry::default();
    entry.shared.unique_id = "pc-wake".into();
    entry.local_endpoint = EndpointSlot::new("127.0.0.1", old.local_addr().unwrap().port());
    mgr.upsert_tuple(entry);
    let poller = mgr.clone();
    let poll = std::thread::spawn(move || poller.poll_host("pc-wake", true));
    let (mut stalled, _) = old.accept().unwrap();
    assert!(read_http_head(&mut stalled).ends_with(b"\r\n\r\n"));
    drop(old);

    let new = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = new.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = new.accept().unwrap();
        reply_http_xml(
            &mut socket,
            r#"<root status_code="200"><uniqueid>pc-wake</uniqueid><hostname>Awake</hostname><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><mac>02:aa:bb:cc:dd:01</mac></root>"#,
        );
    });
    let found = mgr
        .add_computer_blocking(HostEntry {
            local_endpoint: EndpointSlot::new("127.0.0.1", port),
            ..Default::default()
        })
        .unwrap();
    server.join().unwrap();
    assert_eq!(found.state, HostReachState::Online);
    drop(stalled);
    poll.join().unwrap();
    assert_eq!(mgr.get_snapshot("pc-wake").unwrap(), found);
    drop(mgr);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn discovering_another_endpoint_does_not_override_a_pinned_pc() {
    let dir = temp_dir("wake-pin");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let pin = EndpointSlot::new("127.0.0.1", 12345);
    let mut entry = HostEntry::default();
    entry.shared.unique_id = "pc-pin".into();
    entry.pinned_endpoint = pin.clone();
    mgr.upsert_tuple(entry);
    mgr.pin_address("pc-pin", pin.clone()).unwrap();

    let new = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = new.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = new.accept().unwrap();
        reply_http_xml(
            &mut socket,
            r#"<root status_code="200"><uniqueid>pc-pin</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus></root>"#,
        );
    });
    mgr.add_computer_blocking(HostEntry {
        local_endpoint: EndpointSlot::new("127.0.0.1", port),
        ..Default::default()
    });
    server.join().unwrap();
    let snap = mgr.get_snapshot("pc-pin").unwrap();
    assert_eq!(snap.active_endpoint, pin);
    assert_ne!(snap.state, HostReachState::Online);
    drop(mgr);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn host_manager_clear_mutations_persist_across_reload() {
    let dir = temp_dir("clear-persist");
    let cert_pem = fixture().certificate_pem().to_owned();
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();

    let mut entry = HostEntry::default();
    entry.shared.unique_id = "pc-clear".into();
    entry.shared.name = "Rig".into();
    entry.shared.alias = Some("Office".into());
    entry.shared.server_certificate = Some(cert_pem);
    entry.shared.internet_play = Some(r#"{"version":1}"#.into());
    entry.local_endpoint = EndpointSlot::new("192.168.1.20", 47989);
    entry.pinned_endpoint = EndpointSlot::new("100.64.0.20", 47989);
    entry
        .extra
        .insert("future".into(), serde_json::json!("preserved"));
    entry.sync_shared_from_slots();
    mgr.store().upsert(entry.clone()).unwrap();
    mgr.upsert_tuple(entry);

    mgr.pin_address("pc-clear", None).unwrap();
    mgr.rename_computer("pc-clear", None).unwrap();
    mgr.forget_certificate("pc-clear").unwrap();
    mgr.import_internet_play("pc-clear", None).unwrap();
    drop(mgr);

    let reopened = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let snap = reopened.get_snapshot("pc-clear").expect("host still saved");
    assert_eq!(snap.pinned_endpoint, None);
    assert_eq!(snap.entry.pinned_endpoint, None);
    assert_eq!(snap.entry.shared.pinned_address, None);
    assert_eq!(snap.alias, None);
    assert_eq!(snap.entry.shared.alias, None);
    assert_eq!(snap.entry.shared.server_certificate, None);
    assert_eq!(snap.entry.shared.internet_play, None);
    assert_eq!(
        snap.entry.extra.get("future"),
        Some(&serde_json::json!("preserved"))
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn stale_poll_cancel_after_pool_return_does_not_abort_subsequent_checkout() {
    let pool = HostClientPool::new(Arc::new(fixture()));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().unwrap();
            reply_http_xml(
                &mut sock,
                r#"<root status_code="200"><hostname>Box</hostname><uniqueid>pc-pool</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><HttpsPort>47984</HttpsPort></root>"#,
            );
        }
    });

    let old_cancel = PollCancel::new();
    let (first, generation) = pool.take("127.0.0.1", port, 47984, None).unwrap();
    {
        let _guard = old_cancel.register(first.canceller());
        assert!(first.server_info_http(true).is_ok());
    }
    pool.give_back("127.0.0.1", port, None, generation, first);

    // Borrow the same pooled client again, then cancel the OLD scope: must not cancel `second`.
    let (second, generation2) = pool.take("127.0.0.1", port, 47984, None).unwrap();
    old_cancel.cancel();
    assert!(
        second.server_info_http(true).is_ok(),
        "cancelling an already-returned poll scope must not poison the next borrower"
    );
    pool.give_back("127.0.0.1", port, None, generation2, second);
    srv.join().unwrap();
}

#[test]
fn execute_pair_checked_does_not_trust_unauthenticated_http_pair_status() {
    use std::sync::atomic::{AtomicBool, Ordering};

    // Start an HTTPS server presenting a DIFFERENT certificate than the one pinned on `client`,
    // forcing `server_info_with_cert_check` to fall back to HTTP with `InfoPath::CertificateMismatch`.
    let other_host = crate::http::identity::tests::fixture_other();
    let tls_cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![rustls::pki_types::CertificateDer::from(
                other_host.certificate_der().to_vec(),
            )],
            rustls::pki_types::PrivateKeyDer::Pkcs8(rustls::pki_types::PrivatePkcs8KeyDer::from(
                other_host.private_key_pkcs8().to_vec(),
            )),
        )
        .unwrap(),
    );
    let https_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let https_port = https_listener.local_addr().unwrap().port();
    let https_srv = std::thread::spawn(move || {
        if let Ok((mut tcp, _)) = https_listener.accept()
            && let Ok(mut conn) = rustls::ServerConnection::new(tls_cfg)
        {
            while conn.is_handshaking() {
                if conn.complete_io(&mut tcp).is_err() {
                    break;
                }
            }
        }
    });

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let saw_pair = Arc::new(AtomicBool::new(false));
    let saw_pair_srv = Arc::clone(&saw_pair);
    let srv = std::thread::spawn(move || {
        let (mut sock1, _) = listener.accept().unwrap();
        reply_http_xml(
            &mut sock1,
            &format!(
                r#"<root status_code="200"><hostname>Spoof</hostname><appversion>7.1.431.0</appversion><uniqueid>pc-spoof</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>1</PairStatus><HttpsPort>{https_port}</HttpsPort></root>"#
            ),
        );
        // After refusing the unauthenticated PairStatus=1 shortcut, pairing attempts /pair.
        let (mut sock2, _) = listener.accept().unwrap();
        let head = read_http_head(&mut sock2);
        if String::from_utf8_lossy(&head).contains("/pair?") {
            saw_pair_srv.store(true, Ordering::SeqCst);
        }
        use std::io::{Read, Write};
        let body = r#"<root status_code="200"><paired>0</paired></root>"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = sock2.write_all(reply.as_bytes());
        let _ = sock2.flush();
        let _ = sock2.shutdown(std::net::Shutdown::Write);
        let mut drain = [0u8; 64];
        while matches!(sock2.read(&mut drain), Ok(n) if n > 0) {}
    });

    let identity = Arc::new(fixture());
    let pinned_der = identity.certificate_der().to_vec();
    let client = HostClient::new("127.0.0.1", port, identity)
        .unwrap()
        .with_https_port(https_port);
    client.pin_server_certificate_der(Some(pinned_der));
    let outcome = execute_pair_checked(&client, &PairSecret::Pin("1234".into()), true, false, &[]);
    assert!(
        outcome.is_err(),
        "plain HTTP PairStatus=1 after cert mismatch must never short-circuit as already paired: {outcome:?}"
    );
    assert!(
        saw_pair.load(Ordering::SeqCst),
        "must fall through to /pair when serverinfo came over InfoPath::CertificateMismatch; outcome={outcome:?}"
    );
    srv.join().unwrap();
    https_srv.join().unwrap();
}

#[test]
fn removed_host_is_not_resurrected_by_mutations() {
    let dir = temp_dir("tombstone");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();

    let mut entry = HostEntry::default();
    entry.shared.unique_id = "pc-gone".into();
    entry.shared.name = "Gone".into();
    entry.local_endpoint = EndpointSlot::new("192.168.1.99", 47989);
    entry.sync_shared_from_slots();
    mgr.store().upsert(entry.clone()).unwrap();
    mgr.upsert_tuple(entry);

    mgr.remove_computer("pc-gone").unwrap();
    mgr.pin_address("pc-gone", EndpointSlot::new("192.168.1.99", 47989))
        .unwrap();
    mgr.rename_computer("pc-gone", Some("Zombie")).unwrap();
    mgr.set_remote_endpoint("pc-gone", EndpointSlot::new("203.0.113.5", 47989))
        .unwrap();
    mgr.forget_certificate("pc-gone").unwrap();
    mgr.import_internet_play("pc-gone", Some(r#"{"version":1}"#))
        .unwrap();

    assert!(mgr.get_snapshot("pc-gone").is_none());
    assert!(mgr.store().get_by_uuid("pc-gone").is_none());
    assert_eq!(mgr.meta().get_alias("pc-gone"), None);
    assert_eq!(mgr.meta().get_pinned("pc-gone"), None);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reset_network_state_and_invalidate_cancel_blocked_poll_promptly() {
    for use_reset in [true, false] {
        let dir = temp_dir(if use_reset {
            "cancel-reset"
        } else {
            "cancel-inv"
        });
        let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
        mgr.set_stun_resolver(Arc::new(|_| None));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (accepted_tx, accepted_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let srv = std::thread::spawn(move || {
            let (sock, _) = listener.accept().unwrap();
            let _ = accepted_tx.send(());
            // Hold the TCP socket open without answering until the test finishes.
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
            drop(sock);
        });

        let mut entry = HostEntry::default();
        entry.shared.unique_id = "pc-stall".into();
        entry.shared.name = "Stall".into();
        entry.local_endpoint = EndpointSlot::new("127.0.0.1", port);
        entry.sync_shared_from_slots();
        mgr.upsert_tuple(entry);

        let poller_mgr = mgr.clone();
        let poller = std::thread::spawn(move || poller_mgr.poll_host("pc-stall", true));
        accepted_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("poll connected to stalling listener");

        let start = Instant::now();
        if use_reset {
            mgr.reset_network_state(true, mgr.now_ms() + 1);
        } else {
            mgr.invalidate_state("pc-stall");
        }
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_secs(2),
            "should cancel in-flight poll promptly instead of stalling ({elapsed:?})"
        );
        let _ = poller.join();
        let _ = release_tx.send(());
        let _ = srv.join();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn three_plus_endpoints_preserved_in_other_addresses_and_probed() {
    let dir = temp_dir("three-endpoints");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    mgr.set_stun_resolver(Arc::new(|_| None));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        reply_http_xml(
            &mut sock,
            r#"<root status_code="200"><hostname>MultiHome</hostname><uniqueid>pc-multi</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort></root>"#,
        );
    });

    // First record has a working endpoint (`127.0.0.1`) in `manual_endpoint` plus LAN & WAN.
    let mut first = HostEntry::default();
    first.shared.unique_id = "pc-multi".into();
    first.shared.name = "MultiHome".into();
    first.shared.http_port = port;
    first.local_endpoint = EndpointSlot::new("192.0.2.10", port);
    first.manual_endpoint = EndpointSlot::new("127.0.0.1", port);
    first.remote_endpoint = EndpointSlot::new("198.51.100.10", port);
    first.sync_shared_from_slots();
    mgr.upsert_tuple(first);

    // Updating `manual_endpoint` to a Tailscale IP must preserve `127.0.0.1` in `other_addresses`.
    let mut update = HostEntry::default();
    update.shared.unique_id = "pc-multi".into();
    update.shared.http_port = port;
    update.manual_endpoint = EndpointSlot::new("100.64.10.20", port);
    let merged = mgr.upsert_tuple(update);
    assert!(
        merged
            .entry
            .shared
            .other_addresses
            .contains(&"127.0.0.1".to_owned()),
        "displaced endpoint must be preserved in other_addresses: {:?}",
        merged.entry.shared.other_addresses
    );

    // Polling must probe `other_addresses` and reach `127.0.0.1:port` even though the 3 primary
    // slots (LAN, Tailscale manual, WAN) are unreachable.
    assert!(mgr.poll_host("pc-multi", true));
    let online = mgr.get_snapshot("pc-multi").unwrap();
    assert_eq!(online.state, HostReachState::Online);
    assert_eq!(online.active_endpoint, EndpointSlot::new("127.0.0.1", port));

    srv.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_new_internet_address_of_the_router_replaces_the_former_one() {
    let dir = temp_dir("wan-changes");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let seen = |remote: &str| {
        let mut entry = HostEntry::default();
        entry.shared.unique_id = "pc".into();
        entry.local_endpoint = EndpointSlot::new("192.168.1.10", 47989);
        entry.remote_endpoint = EndpointSlot::new(remote, 47989);
        mgr.upsert_tuple(entry).entry
    };
    seen("203.0.113.1");
    let entry = seen("203.0.113.2");
    assert_eq!(
        entry.remote_endpoint,
        EndpointSlot::new("203.0.113.2", 47989)
    );
    // Whoever has the former one now would be asked at every poll.
    assert!(
        entry.shared.other_addresses.is_empty(),
        "{:?}",
        entry.shared.other_addresses
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn meta_and_wake_stores_refuse_corrupt_overwrite_and_clear_guard_after_good_read() {
    let dir = temp_dir("store-guard-clear");

    // HostStore: corrupt `hosts.json` prevents migration from falsely completing, then valid JSON
    // clears unreadable state.
    let hosts = HostStore::open(&dir);
    std::fs::write(dir.join("hosts.json"), b"{corrupt").unwrap();
    assert!(hosts.import_legacy_if_needed(Vec::new()).is_err());
    assert!(!hosts.has_migrated_legacy());
    std::fs::write(dir.join("hosts.json"), b"[]").unwrap();
    assert!(hosts.all().is_empty());
    assert!(hosts.save_records::<HostEntry>(&[]).is_ok());

    // HostMetaStore: unreadable file refuses overwrite, good read clears guard.
    let meta = HostMetaStore::open(&dir);
    std::fs::write(meta.path(), b"not json").unwrap();
    assert!(meta.get_alias("u1").is_none());
    assert!(meta.set_alias("u1", Some("Rig")).is_err());
    std::fs::write(meta.path(), b"{}").unwrap();
    assert!(meta.get_alias("u1").is_none());
    assert!(meta.set_alias("u1", Some("Rig")).unwrap());
    assert_eq!(meta.get_alias("u1").as_deref(), Some("Rig"));

    // WakeTargetsStore: unreadable file refuses overwrite, NotFound/good read clears guard.
    let wol = crate::wol::WakeTargetsStore::open(&dir);
    std::fs::write(wol.path(), b"{bad").unwrap();
    assert!(wol.manual("u1").is_empty());
    assert!(
        wol.store_manual("u1", &["aa:bb:cc:dd:ee:01".into()])
            .is_err()
    );
    std::fs::remove_file(wol.path()).unwrap();
    assert!(wol.manual("u1").is_empty());
    assert!(
        wol.store_manual("u1", &["aa:bb:cc:dd:ee:01".into()])
            .is_ok()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn add_invited_computer_preserves_internet_play_and_path_on_existing_host() {
    let dir = temp_dir("invite-existing");
    let cert_pem = fixture().certificate_pem().to_owned();
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();

    let mut existing = HostEntry::default();
    existing.shared.unique_id = "pc-inv".into();
    existing.shared.name = "Existing".into();
    existing.local_endpoint = EndpointSlot::new("192.168.1.50", 47989);
    existing.shared.server_certificate = Some(cert_pem.clone());
    existing.sync_shared_from_slots();
    mgr.store().upsert(existing.clone()).unwrap();
    mgr.upsert_tuple(existing);

    let mut invited = HostEntry::default();
    invited.shared.unique_id = "pc-inv".into();
    invited.shared.name = "Existing".into();
    invited.shared.server_certificate = Some(cert_pem);
    let reply = r#"{"version":1,"servers":[{"host":"relay.example","port":47989}]}"#;
    assert!(mgr.add_invited_computer(invited, reply).unwrap());

    let snap = mgr.get_snapshot("pc-inv").unwrap();
    assert_eq!(snap.entry.shared.internet_play.as_deref(), Some(reply));
    assert!(snap.internet_path.is_some());
    assert!(snap.paired);

    let saved = mgr.store().get_by_uuid("pc-inv").unwrap();
    assert_eq!(saved.shared.internet_play.as_deref(), Some(reply));
    // Its home address too, which would otherwise be gone after a restart.
    assert_eq!(saved.shared.address, "192.168.1.50");
    assert_eq!(saved.local_endpoint, snap.entry.local_endpoint);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pinned_add_refuses_unpinned_impostor_when_https_verification_fails() {
    let dir = temp_dir("pinned-add-impostor");
    let cert_pem = fixture().certificate_pem().to_owned();
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    // Unused closed port for HTTPS so pinned HTTPS re-poll fails cleanly.
    let closed_https = TcpListener::bind("127.0.0.1:0").unwrap();
    let https_port = closed_https.local_addr().unwrap().port();
    drop(closed_https);

    let mut known = HostEntry::default();
    known.shared.unique_id = "pc-known".into();
    known.shared.name = "RealRig".into();
    known.local_endpoint = EndpointSlot::new("10.0.0.99", 47989);
    known.shared.server_certificate = Some(cert_pem);
    known.sync_shared_from_slots();
    mgr.upsert_tuple(known);

    let srv = std::thread::spawn(move || {
        for _ in 0..3 {
            let (mut sock, _) = listener.accept().unwrap();
            reply_http_xml(
                &mut sock,
                &format!(
                    r#"<root status_code="200"><hostname>FakeRig</hostname><uniqueid>pc-known</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><HttpsPort>{https_port}</HttpsPort><LocalIP>127.0.0.1</LocalIP></root>"#
                ),
            );
        }
    });

    let mut cand = HostEntry::default();
    cand.shared.http_port = port;
    cand.local_endpoint = EndpointSlot::new("127.0.0.1", port);
    cand.sync_shared_from_slots();
    assert!(mgr.add_computer_blocking(cand.clone()).is_none());

    let cert_sha = crate::http::certificate_sha256_der(fixture().certificate_der());
    let wrong = crate::http::certificate_sha256_der(
        crate::http::identity::tests::fixture_other().certificate_der(),
    );
    assert_eq!(
        mgr.add_computer_for_link(cand.clone(), wrong),
        (super::manager::LinkAddOutcome::CertificateMismatch, None)
    );
    let (outcome, snap) = mgr.add_computer_for_link(cand, cert_sha);
    assert_eq!(outcome, super::manager::LinkAddOutcome::Unreachable);
    assert!(snap.is_none());

    let still = mgr.get_snapshot("pc-known").unwrap();
    assert_eq!(still.entry.shared.name, "RealRig");
    assert_eq!(
        still.entry.local_endpoint,
        EndpointSlot::new("10.0.0.99", 47989)
    );
    srv.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn poll_commits_before_blocking_stun_drops_locks_for_listener_and_backs_off_stun() {
    let _internet = crate::internet::test_lock_enabled(true);
    let dir = temp_dir("poll-stun-backoff");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    mgr.set_allow_loopback_stun_for_test(true);

    let (stun_entered_tx, stun_entered_rx) = mpsc::channel();
    let online_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let online_flag = Arc::clone(&online_seen);
    let mgr_for_cb = mgr.clone();
    mgr.set_listener(Some(Arc::new(
        move |snap: &super::manager::HostSnapshot| {
            if snap.state == HostReachState::Online {
                // Re-entering public snapshot/removal paths inside listener must not deadlock.
                assert!(
                    mgr_for_cb
                        .get_snapshot(&snap.entry.shared.unique_id)
                        .is_some()
                );
                online_flag.store(true, std::sync::atomic::Ordering::Release);
            }
        },
    )));

    let stun_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let stun_calls_cb = Arc::clone(&stun_calls);
    let online_in_stun = Arc::clone(&online_seen);
    mgr.set_stun_resolver(Arc::new(move |_| {
        stun_calls_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let _ = stun_entered_tx.send(online_in_stun.load(std::sync::atomic::Ordering::Acquire));
        None
    }));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().unwrap();
            reply_http_xml(
                &mut sock,
                r#"<root status_code="200"><hostname>LanBox</hostname><uniqueid>pc-stun</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort></root>"#,
            );
        }
    });

    let mut entry = HostEntry::default();
    entry.shared.unique_id = "pc-stun".into();
    entry.shared.name = "LanBox".into();
    entry.shared.http_port = port;
    entry.local_endpoint = EndpointSlot::new("127.0.0.1", port);
    entry.sync_shared_from_slots();
    mgr.upsert_tuple(entry);

    assert!(mgr.poll_host("pc-stun", true));
    assert!(
        stun_entered_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap(),
        "listener must see Online before blocking STUN resolver runs"
    );
    assert_eq!(stun_calls.load(std::sync::atomic::Ordering::SeqCst), 1);

    // Second immediate poll hits STUN failure backoff and skips STUN.
    let _ = mgr.poll_host("pc-stun", true);
    assert_eq!(stun_calls.load(std::sync::atomic::Ordering::SeqCst), 1);

    srv.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn legacy_stun_is_not_sent_while_play_over_the_internet_is_off() {
    let _internet = crate::internet::test_lock_enabled(false);
    let dir = temp_dir("poll-stun-off");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    mgr.set_allow_loopback_stun_for_test(true);

    let stun_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let stun_calls_cb = Arc::clone(&stun_calls);
    mgr.set_stun_resolver(Arc::new(move |_| {
        stun_calls_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        None
    }));

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut sock, _) = listener.accept().unwrap();
            reply_http_xml(
                &mut sock,
                r#"<root status_code="200"><hostname>LanBox</hostname><uniqueid>pc-stun-off</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort></root>"#,
            );
        }
    });

    let mut entry = HostEntry::default();
    entry.shared.unique_id = "pc-stun-off".into();
    entry.shared.name = "LanBox".into();
    entry.shared.http_port = port;
    entry.local_endpoint = EndpointSlot::new("127.0.0.1", port);
    entry.sync_shared_from_slots();
    mgr.upsert_tuple(entry);

    assert!(mgr.poll_host("pc-stun-off", true));
    let _ = mgr.poll_host("pc-stun-off", true);
    assert_eq!(
        stun_calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "legacy STUN must not be resolved while Play over the internet is off"
    );
    let snap = mgr.get_snapshot("pc-stun-off").unwrap();
    assert_eq!(snap.entry.remote_endpoint, None);

    srv.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn applist_poller_reports_updated_unchanged_failed_and_stops_promptly() {
    use super::applist::{ApplistPollOutcome, ApplistPollerHandle};
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::io::{Read, Write};

    let host_id = fixture();
    let cert_der = host_id.certificate_der().to_vec();
    let tls_cfg = Arc::new(
        rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(cert_der.clone())],
                PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
                    host_id.private_key_pkcs8().to_vec(),
                )),
            )
            .unwrap(),
    );

    let pool = Arc::new(HostClientPool::new(Arc::new(fixture())));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();

    let srv = std::thread::spawn(move || {
        let xml =
            r#"<root status_code="200"><App><AppTitle>Alpha</AppTitle><ID>1</ID></App></root>"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{xml}",
            xml.len()
        );
        // 1st & 2nd polls: valid TLS XML replies (Updated then Unchanged).
        for _ in 0..2 {
            if let Ok((mut s, _)) = listener.accept() {
                let mut conn = rustls::ServerConnection::new(Arc::clone(&tls_cfg)).unwrap();
                let mut tls = rustls::Stream::new(&mut conn, &mut s);
                let mut buf = [0u8; 512];
                let _ = tls.read(&mut buf);
                let _ = tls.write_all(reply.as_bytes());
                let _ = tls.flush();
            }
        }
        // 3rd poll: non-TLS close triggers Failed immediately without blocking 5s.
        if let Ok((mut s, _)) = listener.accept() {
            let _ = s.write_all(b"NOT_TLS\r\n");
        }
        // 4th poll: stalled socket to prove `stop()` returns promptly.
        if let Ok((_stalled, _)) = listener.accept() {
            std::thread::sleep(Duration::from_millis(600));
        }
    });

    let (tx, rx) = mpsc::channel();
    let handle = ApplistPollerHandle::start_with_outcomes(
        pool,
        "127.0.0.1".into(),
        port,
        port,
        cert_der,
        Box::new(move |ev| {
            let _ = tx.send(ev);
        }),
    );

    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        ApplistPollOutcome::Updated(ref u) if u.apps.len() == 1
    ));
    handle.poll_now();
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        ApplistPollOutcome::Unchanged
    ));
    handle.poll_now();
    assert!(matches!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        ApplistPollOutcome::Failed(_)
    ));

    handle.poll_now();
    std::thread::sleep(Duration::from_millis(40));
    let started = Instant::now();
    handle.stop();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "stop took {:?}",
        started.elapsed()
    );
    let _ = srv.join();
}

#[test]
fn store_ignores_empty_unique_id_and_cleans_stale_tmp_files() {
    let dir = temp_dir("empty_id_and_stale_tmp");
    let store = HostStore::open(&dir);
    let mut empty = HostEntry::default();
    empty.shared.name = "Alpha".into();
    assert!(!store.upsert(empty.clone()).unwrap());
    assert!(!store.replace_entry(empty).unwrap());
    assert!(store.all().is_empty());

    let stale = dir.join("hosts.json.99999.0.tmp");
    std::fs::write(&stale, b"stale").unwrap();
    let mut valid = HostEntry::default();
    valid.shared.unique_id = "pc-alpha".into();
    valid.shared.name = "Alpha".into();
    valid.local_endpoint = EndpointSlot::new("10.0.0.1", 47989);
    valid.sync_shared_from_slots();
    // Fresh tmp (< STALE_TMP_AGE) stays untouched; an entry save only prunes aged tmps safely.
    assert!(store.upsert(valid).unwrap());
    assert_eq!(store.all().len(), 1);
    assert!(stale.exists());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn parallel_poll_direct_cancellable_wakes_and_exits_immediately_on_cancel() {
    use super::poll::parallel_poll_direct_cancellable;
    use nightjar_policy::hosts::{CandidateSlot, PollErrorKind, ProbeCandidate};

    let l1 = TcpListener::bind("127.0.0.1:0").unwrap();
    let p1 = l1.local_addr().unwrap().port();
    let l2 = TcpListener::bind("127.0.0.1:0").unwrap();
    let p2 = l2.local_addr().unwrap().port();
    let (acc1_tx, acc1_rx) = mpsc::channel();
    let (acc2_tx, acc2_rx) = mpsc::channel();
    let (rel_tx, rel_rx) = mpsc::channel();
    let srv1 = std::thread::spawn(move || {
        let (_s, _) = l1.accept().unwrap();
        let _ = acc1_tx.send(());
        let _ = rel_rx.recv_timeout(Duration::from_secs(5));
    });
    let (rel2_tx, rel2_rx) = mpsc::channel();
    let srv2 = std::thread::spawn(move || {
        let (_s, _) = l2.accept().unwrap();
        let _ = acc2_tx.send(());
        let _ = rel2_rx.recv_timeout(Duration::from_secs(5));
    });

    let pool = Arc::new(HostClientPool::new(Arc::new(fixture())));
    let cancel = PollCancel::new();
    let candidates = vec![
        ProbeCandidate {
            slot: CandidateSlot::Local,
            address: "127.0.0.1".into(),
            port: p1,
            https_port: 0,
        },
        ProbeCandidate {
            slot: CandidateSlot::Manual,
            address: "127.0.0.1".into(),
            port: p2,
            https_port: 0,
        },
    ];
    let cancel_bg = cancel.clone();
    let trigger = std::thread::spawn(move || {
        let a1 = acc1_rx.recv_timeout(Duration::from_secs(2)).is_ok();
        let a2 = acc2_rx.recv_timeout(Duration::from_secs(2)).is_ok();
        std::thread::sleep(Duration::from_millis(20));
        let t0 = Instant::now();
        cancel_bg.cancel();
        (t0, a1, a2)
    });

    let outcome =
        parallel_poll_direct_cancellable(&pool, &candidates, None, None, true, Some(&cancel));
    let (cancelled_at, a1, a2) = trigger.join().unwrap();
    let wake_latency = cancelled_at.elapsed();
    let _ = rel_tx.send(());
    let _ = rel2_tx.send(());
    if !a1 {
        let _ = std::net::TcpStream::connect(("127.0.0.1", p1));
    }
    if !a2 {
        let _ = std::net::TcpStream::connect(("127.0.0.1", p2));
    }
    let _ = srv1.join();
    let _ = srv2.join();

    assert!(outcome.winner.is_none());
    assert_eq!(outcome.last_error, Some(PollErrorKind::Cancelled));
    assert!(
        wake_latency < Duration::from_millis(500),
        "parallel_poll_direct_cancellable took too long after cancel: {wake_latency:?}"
    );
}

#[test]
fn stale_pre_roam_stun_rejected_across_reset_network_state() {
    let _internet = crate::internet::test_lock_enabled(true);
    let dir = temp_dir("stale-stun-roam");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    mgr.set_allow_loopback_stun_for_test(true);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = std::thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        reply_http_xml(
            &mut sock,
            r#"<root status_code="200"><hostname>RoamBox</hostname><uniqueid>pc-roam-stun</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort></root>"#,
        );
    });

    let (stun_entered_tx, stun_entered_rx) = mpsc::channel();
    let (stun_release_tx, stun_release_rx) = mpsc::channel();
    let release_rx = Arc::new(std::sync::Mutex::new(stun_release_rx));
    // Custom STUN resolver ignores cancellation (mirrors Android's bound-socket hook) and returns
    // a stale pre-roam public IP after `reset_network_state` completes.
    mgr.set_stun_resolver(Arc::new(move |ext_port| {
        let _ = stun_entered_tx.send(());
        let _ = release_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5));
        Some(EndpointSlot {
            address: "203.0.113.99".into(),
            port: if ext_port == 0 { 47989 } else { ext_port },
        })
    }));

    let mut entry = HostEntry::default();
    entry.shared.unique_id = "pc-roam-stun".into();
    entry.shared.name = "RoamBox".into();
    entry.local_endpoint = EndpointSlot::new("127.0.0.1", port);
    entry.sync_shared_from_slots();
    mgr.store().upsert(entry.clone()).unwrap();
    mgr.upsert_tuple(entry);

    let poller_mgr = mgr.clone();
    let poller = std::thread::spawn(move || poller_mgr.poll_host("pc-roam-stun", true));

    // The poll writes hosts.json first, which took seven seconds on a PC that was building.
    stun_entered_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("poll entered STUN resolution outside network_lock");

    // Simulate OS network roam while pre-roam STUN is still in flight.
    let reset_start = Instant::now();
    mgr.reset_network_state(true, mgr.now_ms() + 10_000);
    assert!(
        reset_start.elapsed() < Duration::from_secs(1),
        "reset_network_state must not block on in-flight STUN ({:?})",
        reset_start.elapsed()
    );

    // Let the stale pre-roam STUN return its old IP.
    let _ = stun_release_tx.send(());
    let _ = poller.join();
    let _ = srv.join();

    let snap = mgr.get_snapshot("pc-roam-stun").expect("host exists");
    assert_eq!(
        snap.entry.remote_endpoint, None,
        "stale pre-roam STUN result must not commit after reset_network_state"
    );
    assert_eq!(
        mgr.store()
            .get_by_uuid("pc-roam-stun")
            .unwrap()
            .remote_endpoint,
        None,
        "stale pre-roam STUN result must not persist to hosts.json"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn poll_host_and_poll_over_the_internet_skip_wan_when_internet_play_disabled() {
    use super::poll::poll_over_the_internet_cancellable;
    use crate::internet::Tried;

    let _internet = crate::internet::test_lock_enabled(false);
    let dir = temp_dir("internet-disabled");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    mgr.set_stun_resolver(Arc::new(|_| None));

    // Unreachable local port (guaranteed immediate ECONNREFUSED).
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed.local_addr().unwrap().port();
    drop(closed);

    // Non-blocking WAN listener representing `externalIpv4`: must receive zero connections.
    let wan_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let wan_port = wan_listener.local_addr().unwrap().port();
    wan_listener.set_nonblocking(true).unwrap();

    let secret_hex = "42".repeat(32);
    let reply_json = format!(
        r#"{{"version":1,"enabled":true,"externalIpv4":"127.0.0.1","mappedPorts":true,"secret":"{secret_hex}","ports":{{"http":{wan_port},"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}}}"#
    );

    let mut entry = HostEntry::default();
    entry.shared.unique_id = "pc-internet-off".into();
    entry.shared.name = "SleepPC".into();
    entry.local_endpoint = EndpointSlot::new("127.0.0.1", closed_port);
    entry.shared.internet_play = Some(reply_json.clone());
    entry.sync_shared_from_slots();
    mgr.upsert_tuple(entry);

    // Repeated polls transition the host to Offline without touching WAN or starting a tunnel.
    for _ in 0..4 {
        let _ = mgr.poll_host("pc-internet-off", true);
    }
    let snap = mgr.get_snapshot("pc-internet-off").unwrap();
    assert_eq!(snap.state, HostReachState::Offline);
    assert!(
        matches!(wan_listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "WAN externalIpv4 must not be probed while Play over the internet is disabled"
    );
    assert!(!crate::internet::active("pc-internet-off"));

    // Defense-in-depth: direct `poll_over_the_internet_cancellable` also refuses without probing.
    let pool = Arc::new(HostClientPool::new(Arc::new(fixture())));
    let fail = poll_over_the_internet_cancellable(
        &pool,
        "pc-internet-off",
        &reply_json,
        Some("pc-internet-off"),
        None,
        &[],
        Tried {
            lan: true,
            ipv6: false,
            mapped: false,
        },
        false,
        true,
        None,
    )
    .expect_err("poll_over_the_internet_cancellable must refuse when internet play is off");
    assert!(
        fail.reason.contains("off in Nightjar's settings"),
        "unexpected refusal reason: {}",
        fail.reason
    );
    assert!(
        matches!(wan_listener.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "direct poll_over_the_internet_cancellable must not open WAN TCP sockets when disabled"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn poll_over_the_internet_probes_wan_candidates_in_parallel_preserving_ipv6_preference() {
    use super::poll::poll_over_the_internet_cancellable;
    use crate::internet::Tried;
    use std::sync::atomic::{AtomicBool, Ordering};

    let _internet = crate::internet::test_lock_enabled(true);
    let Ok(v6_listener) = TcpListener::bind("[::1]:0") else {
        return;
    };
    let port = v6_listener.local_addr().unwrap().port();
    let Ok(v4_listener) = TcpListener::bind(("127.0.0.1", port)) else {
        return;
    };

    let v4_accepted = Arc::new(AtomicBool::new(false));
    let v4_accepted_v4 = Arc::clone(&v4_accepted);
    let v4_accepted_v6 = Arc::clone(&v4_accepted);
    let xml = r#"<root status_code="200"><hostname>WanBox</hostname><uniqueid>pc-wan-par</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><HttpsPort>47984</HttpsPort></root>"#;

    let v4_srv = std::thread::spawn(move || {
        let (mut sock, _) = v4_listener.accept().unwrap();
        v4_accepted_v4.store(true, Ordering::SeqCst);
        reply_http_xml(&mut sock, xml);
    });
    let v6_srv = std::thread::spawn(move || {
        let (mut sock, _) = v6_listener.accept().unwrap();
        let waited = Instant::now();
        while !v4_accepted_v6.load(Ordering::SeqCst) && waited.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(5));
        }
        reply_http_xml(&mut sock, xml);
    });

    let secret_hex = "42".repeat(32);
    // Duplicate `::1` verifies WAN deduplication; mapped `127.0.0.1` races in parallel with `::1`.
    let reply_json = format!(
        r#"{{"version":1,"enabled":true,"ipv6":["::1","::1"],"externalIpv4":"127.0.0.1","mappedPorts":true,"secret":"{secret_hex}","ports":{{"http":{port},"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}}}"#
    );
    let pool = Arc::new(HostClientPool::new(Arc::new(fixture())));
    let (addr, win) = poll_over_the_internet_cancellable(
        &pool,
        "pc-wan-par",
        &reply_json,
        Some("pc-wan-par"),
        None,
        &[],
        Tried {
            lan: true,
            ipv6: false,
            mapped: false,
        },
        true,
        false,
        None,
    )
    .expect("parallel WAN poll should succeed");

    v4_srv.join().unwrap();
    v6_srv.join().unwrap();
    assert!(
        v4_accepted.load(Ordering::SeqCst),
        "IPv4 WAN candidate should be probed concurrently with IPv6"
    );
    assert!(
        addr.is_ipv6() && addr.port() == port,
        "IPv6 preference must win over faster IPv4 reply: got {addr}"
    );
    assert_eq!(win.info.unique_id, "pc-wan-par");
}

#[test]
fn poll_host_skips_wan_remote_and_internet_play_when_vpn_active_but_keeps_remote_only() {
    let _internet = crate::internet::test_lock_enabled(true);
    let dir = temp_dir("vpn-skip-wan");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    mgr.set_stun_resolver(Arc::new(|_| None));
    mgr.set_vpn_active(true);

    // Sleeping LAN host: local endpoint refuses, while Remote slot and internet_play externalIpv4
    // point at listening sockets that must never receive a SYN or punch while VPN is active.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = closed.local_addr().unwrap().port();
    drop(closed);

    let wan_remote = TcpListener::bind("127.0.0.1:0").unwrap();
    let wan_remote_port = wan_remote.local_addr().unwrap().port();
    wan_remote.set_nonblocking(true).unwrap();

    let wan_internet = TcpListener::bind("127.0.0.1:0").unwrap();
    let wan_internet_port = wan_internet.local_addr().unwrap().port();
    wan_internet.set_nonblocking(true).unwrap();

    // No `secret`: the re-admission poll below must probe the WAN candidates and finish, not
    // start a real hole-punch tunnel (which waits out `PUNCH_WAIT`, far over the test budget).
    // `punch_cancellable` refuses fast without one; the early-poll assertions still prove the
    // fallback is never entered pre-threshold because both WAN ports are listening sockets.
    let reply_json = format!(
        r#"{{"version":1,"enabled":true,"externalIpv4":"127.0.0.1","mappedPorts":true,"ports":{{"http":{wan_internet_port},"https":47984,"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}}}"#
    );

    let mut sleeping = HostEntry::default();
    sleeping.shared.unique_id = "pc-vpn-sleep".into();
    sleeping.shared.name = "SleepOverWg".into();
    sleeping.local_endpoint = EndpointSlot::new("127.0.0.1", closed_port);
    sleeping.remote_endpoint = EndpointSlot::new("127.0.0.1", wan_remote_port);
    sleeping.shared.internet_play = Some(reply_json);
    sleeping.sync_shared_from_slots();
    mgr.upsert_tuple(sleeping);

    // Polls starting with 0, 1 and 2 consecutive failures stay under `VPN_WAN_RETRY_FAILURES`
    // (3): the VPN filter must hold both WAN paths back while the LAN candidate keeps failing.
    for _ in 0..3 {
        let _ = mgr.poll_host("pc-vpn-sleep", true);
    }
    let sleep_snap = mgr.get_snapshot("pc-vpn-sleep").unwrap();
    assert_eq!(sleep_snap.state, HostReachState::Offline);
    assert!(
        matches!(wan_remote.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "Remote WAN slot must be skipped during VPN polling when a Local slot is configured"
    );
    assert!(
        matches!(wan_internet.accept(), Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "internet_play WAN fallback must be skipped while VPN is active"
    );
    assert!(
        !crate::internet::active("pc-vpn-sleep"),
        "UDP hole-punch tunnel must not start while VPN is active"
    );

    // The next poll starts with 3 consecutive failures, so the WAN candidates are re-admitted
    // despite the VPN: both listening sockets now get probed. Accept-and-close makes each probe
    // fail fast (EOF) instead of waiting out the read timeout on a silent socket, and with no
    // winner the host stays Offline.
    let (remote_tx, remote_rx) = mpsc::channel();
    let remote_acc = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match wan_remote.accept() {
                Ok((sock, _)) => {
                    drop(sock);
                    let _ = remote_tx.send(());
                    return;
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(_) => return,
            }
        }
    });
    let (internet_tx, internet_rx) = mpsc::channel();
    let internet_acc = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match wan_internet.accept() {
                Ok((sock, _)) => {
                    drop(sock);
                    let _ = internet_tx.send(());
                    return;
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(_) => return,
            }
        }
    });

    let _ = mgr.poll_host("pc-vpn-sleep", true);
    remote_acc.join().unwrap();
    internet_acc.join().unwrap();
    assert!(
        remote_rx.recv_timeout(Duration::from_secs(2)).is_ok(),
        "Remote WAN slot must be re-admitted once consecutive failures reach the threshold"
    );
    assert!(
        internet_rx.recv_timeout(Duration::from_secs(2)).is_ok(),
        "internet_play WAN fallback must be re-admitted once consecutive failures reach the threshold"
    );
    let sleep_snap2 = mgr.get_snapshot("pc-vpn-sleep").unwrap();
    assert_eq!(sleep_snap2.state, HostReachState::Offline);

    // Remote-only host (no Local or Manual slot): Remote remains reachable even while VPN is
    // active, and a `<LocalIP>` advertised by serverinfo must not self-poison Poll #2 into
    // dropping Remote.
    let remote_only_srv_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let remote_only_port = remote_only_srv_listener.local_addr().unwrap().port();
    let srv = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut sock, _) = remote_only_srv_listener.accept().unwrap();
            reply_http_xml(
                &mut sock,
                r#"<root status_code="200"><hostname>RemoteOnlyPC</hostname><uniqueid>pc-vpn-remote-only</uniqueid><LocalIP>192.168.1.50</LocalIP><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus><HttpsPort>47984</HttpsPort></root>"#,
            );
        }
    });

    let mut remote_only = HostEntry::default();
    remote_only.shared.unique_id = "pc-vpn-remote-only".into();
    remote_only.shared.name = "RemoteOnlyPC".into();
    remote_only.remote_endpoint = EndpointSlot::new("127.0.0.1", remote_only_port);
    remote_only.sync_shared_from_slots();
    mgr.upsert_tuple(remote_only);

    assert!(mgr.poll_host("pc-vpn-remote-only", true));
    let remote_snap = mgr.get_snapshot("pc-vpn-remote-only").unwrap();
    assert_eq!(remote_snap.state, HostReachState::Online);
    assert_eq!(remote_snap.entry.local_endpoint, None);
    assert_eq!(
        remote_snap.active_endpoint,
        EndpointSlot::new("127.0.0.1", remote_only_port)
    );

    // Poll #2 must keep reaching Remote rather than pivoting to the unreachable `<LocalIP>`.
    let _ = mgr.poll_host("pc-vpn-remote-only", true);
    let remote_snap2 = mgr.get_snapshot("pc-vpn-remote-only").unwrap();
    assert_eq!(remote_snap2.state, HostReachState::Online);
    assert_eq!(remote_snap2.entry.local_endpoint, None);
    assert_eq!(
        remote_snap2.active_endpoint,
        EndpointSlot::new("127.0.0.1", remote_only_port)
    );

    srv.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}
