//! Registry identity, pairing and rediscovery with two loopback services on one PC.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;

use nightjar_policy::hosts::{CandidateSlot, HostReachState, ProbeCandidate};

use super::manager::{HostManager, LinkAddOutcome};
use super::tests::{reply_http_xml, temp_dir};
use super::{EndpointSlot, HostEntry};
use crate::http::identity::tests::{fixture, fixture_other};

fn service() -> (TcpListener, HostEntry) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut entry = HostEntry {
        local_endpoint: EndpointSlot::new("127.0.0.1", listener.local_addr().unwrap().port()),
        ..Default::default()
    };
    entry.sync_shared_from_slots();
    (listener, entry)
}

fn answer(listener: &TcpListener, id: &str, name: &str) -> std::thread::JoinHandle<()> {
    serve(
        listener,
        xml(id, name, listener.local_addr().unwrap().port()),
    )
}

fn xml(id: &str, name: &str, https: u16) -> String {
    // A plaintext pairing claim must never give the new record a pairing.
    format!(
        r#"<root status_code="200"><uniqueid>{id}</uniqueid><hostname>{name}</hostname><state>MJ_SERVER_FREE</state><PairStatus>1</PairStatus><HttpsPort>{https}</HttpsPort></root>"#
    )
}

fn serve(listener: &TcpListener, xml: String) -> std::thread::JoinHandle<()> {
    let listener = listener.try_clone().unwrap();
    std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        reply_http_xml(&mut socket, &xml);
    })
}

fn tls_service<const N: usize>(
    other: crate::http::ClientIdentity,
    replies: [Option<&'static str>; N],
) -> (u16, std::thread::JoinHandle<()>) {
    tls_replies(other, replies, "200 OK")
}

fn tls_replies<const N: usize>(
    other: crate::http::ClientIdentity,
    replies: [Option<&'static str>; N],
    status: &'static str,
) -> (u16, std::thread::JoinHandle<()>) {
    tls_pair_status(other, replies, status, true)
}

fn tls_pair_status<const N: usize>(
    other: crate::http::ClientIdentity,
    replies: [Option<&'static str>; N],
    status: &'static str,
    paired: bool,
) -> (u16, std::thread::JoinHandle<()>) {
    tls_bodies(other, replies, status, move |id, port| {
        let mut body = xml(id, "Verified", port);
        if !paired {
            body = body.replace("<PairStatus>1", "<PairStatus>0");
        }
        body
    })
}

fn tls_bodies<const N: usize>(
    other: crate::http::ClientIdentity,
    replies: [Option<&'static str>; N],
    status: &'static str,
    body: impl Fn(&str, u16) -> String + Send + 'static,
) -> (u16, std::thread::JoinHandle<()>) {
    let (tls, endpoint) = service();
    let port = endpoint.shared.http_port;
    let config = Arc::new(
        rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![other.certificate_der().to_vec().into()],
                rustls::pki_types::PrivatePkcs8KeyDer::from(other.private_key_pkcs8().to_vec())
                    .into(),
            )
            .unwrap(),
    );
    let verifier = std::thread::spawn(move || {
        for id in replies {
            let (socket, _) = tls.accept().unwrap();
            let conn = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut stream = rustls::StreamOwned::new(conn, socket);
            let request = stream.read_exact(&mut [0; 4]);
            let Some(id) = id else {
                assert!(
                    request.is_err(),
                    "expected the client to reject this certificate"
                );
                continue;
            };
            request.unwrap();
            let body = body(id, port);
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
            stream.flush().unwrap();
        }
    });
    (port, verifier)
}

#[test]
fn siblings_poll_by_exact_id_and_keep_their_keys_across_reopen_and_removal() {
    let dir = temp_dir("siblings");
    let open = || HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let mgr = open();
    let (a, first) = service();
    let (b, second) = service();
    let key = format!("pc#{}", second.shared.http_port);
    for (listener, entry, name, expected) in [
        (&a, &first, "A", "pc"),
        (&b, &second, "B", &key),
        (&a, &first, "A", "pc"),
    ] {
        let concurrent = (name == "B").then(|| answer(&a, "pc", "A"));
        let server = answer(listener, "pc", name);
        let snap = mgr.add_computer_blocking(entry.clone()).unwrap();
        server.join().unwrap();
        if let Some(old) = concurrent {
            old.join().unwrap();
        }
        assert_eq!(snap.entry.shared.unique_id, expected);
        assert!(!snap.paired);
    }
    mgr.rename_computer(&key, Some("Second")).unwrap();
    drop(mgr);

    let mgr = open();
    assert_eq!(mgr.snapshots().len(), 2);
    // Stale alternative slots must not let one sibling steal the other's poll.
    for (id, listener, other, name) in [
        ("pc", &a, &second, "First refreshed"),
        (key.as_str(), &b, &first, "Second refreshed"),
    ] {
        let mut entry = mgr.get_snapshot(id).unwrap().entry;
        let mut alternate = ProbeCandidate {
            slot: CandidateSlot::Remote,
            address: other.shared.address.clone(),
            port: other.shared.http_port,
            https_port: 0,
        };
        assert!(!mgr.owns_endpoint(&entry, &alternate));
        alternate.address = "127.78.1.1".into();
        assert!(mgr.owns_endpoint(&entry, &alternate));
        entry.manual_endpoint = other.local_endpoint.clone();
        mgr.upsert_tuple(entry);
        let server = answer(listener, "pc", name);
        mgr.poll_host(id, true);
        server.join().unwrap();
        let snap = mgr.get_snapshot(id).unwrap();
        assert_eq!(snap.state, HostReachState::Online);
        assert_eq!(snap.entry.shared.name, name);
        assert!(!snap.paired);
    }

    // Android's ad-hoc check supplies only the registry key and address slots.
    let mut ephemeral = second.clone();
    ephemeral.shared.unique_id = key.clone();
    let server = answer(&b, "pc", "Transient");
    let result = mgr.poll_details(ephemeral, HostReachState::Unknown, None);
    server.join().unwrap();
    assert!(result.ok);
    assert_eq!(result.snapshot.entry.shared.unique_id, key);
    assert!(!result.snapshot.paired);

    mgr.remove_computer("pc").unwrap();
    let server = answer(&b, "pc", "Rediscovered");
    let snap = mgr.add_computer_blocking(second.clone()).unwrap();
    server.join().unwrap();
    assert_eq!(snap.entry.shared.unique_id, key);
    assert_eq!(snap.alias.as_deref(), Some("Second"));
    assert_eq!(mgr.store().all().len(), 1);
    assert!(mgr.get_snapshot("pc").is_none());

    for wrong in ["another", &key] {
        let server = answer(&b, wrong, "Wrong");
        mgr.poll_host(&key, true);
        server.join().unwrap();
        let after = mgr.get_snapshot(&key).unwrap();
        assert!(after.server_info.is_none());
        assert_eq!(after.entry, snap.entry);
        assert_eq!(
            mgr.store().all().as_slice(),
            std::slice::from_ref(&snap.entry)
        );
    }
    let server = answer(&b, "another", "Impersonator");
    let mut known = second.clone();
    known.shared.unique_id = key.clone();
    assert!(mgr.add_computer_blocking(known).is_none());
    server.join().unwrap();
    let server = answer(&b, &key, "Impersonator");
    assert!(mgr.add_computer_blocking(second).is_none());
    server.join().unwrap();
    mgr.remove_computer(&key).unwrap();
    assert!(mgr.store().all().is_empty());
    assert!(mgr.meta().get_alias(&key).is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saved_pin_and_sibling_link_claims_stay_independent() {
    let dir = temp_dir("sibling-cert");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, mut first) = service();
    let (b, mut second) = service();
    first.shared.unique_id = "pc".into();
    first.shared.address = "LOCALHOST".into();
    first.local_endpoint = None;
    first.shared.server_certificate = Some(fixture().certificate_pem().into());
    mgr.store().upsert(first.clone()).unwrap();
    let key = format!("pc#{}", second.shared.http_port);
    second.shared.server_certificate = first.shared.server_certificate.clone();
    second.shared.internet_play = Some("unrelated".into());
    let other = fixture_other();
    let sha = crate::http::certificate_sha256_der(other.certificate_der());
    let (old_port, old_tls) = tls_service(fixture(), [Some("pc")]);
    let (new_port, new_tls) = tls_service(fixture_other(), [None]);
    let old = serve(&a, xml("pc", "A", old_port));
    let server = serve(&b, xml("pc", "B", new_port));
    let (result, added) = mgr.add_computer_for_link(second.clone(), sha);
    server.join().unwrap();
    assert_eq!(result, LinkAddOutcome::Added);
    old.join().unwrap();
    old_tls.join().unwrap();
    new_tls.join().unwrap();
    let snap = added.unwrap();
    assert_eq!(snap.entry.shared.unique_id, key);
    assert!(!snap.paired);
    assert!(snap.entry.shared.server_certificate.is_none());
    assert!(snap.entry.shared.internet_play.is_none());
    // Neither a replaced service at this key nor a stale PIN exchange can overwrite a pin.
    let mut stale = snap.clone();
    stale.entry.extra.clear();
    assert!(mgr.save_pairing(&stale, other.certificate_der()).is_err());
    stale = snap.clone();
    let mut moved = stale.request_endpoint();
    moved.port = first.shared.http_port;
    stale.active_endpoint = Some(moved);
    assert!(mgr.save_pairing(&stale, other.certificate_der()).is_err());
    assert_eq!(mgr.get_snapshot(&key).unwrap().entry, snap.entry);
    mgr.save_pairing(&snap, other.certificate_der()).unwrap();
    assert!(
        mgr.save_pairing(&snap, fixture().certificate_der())
            .is_err()
    );
    assert_eq!(
        mgr.store()
            .get_by_uuid(&key)
            .unwrap()
            .server_certificate_der()
            .as_deref(),
        Some(other.certificate_der())
    );
    drop(mgr);

    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    // Re-adding must verify the sibling's own pin and the raw ID over HTTPS.
    let (port, verifier) = tls_service(fixture_other(), [Some("pc"), Some("different")]);
    let server = serve(&b, xml("pc", "Discovery", port));
    let verified = mgr.add_computer_blocking(second.clone()).unwrap();
    server.join().unwrap();
    assert!(verified.paired);
    assert_eq!(verified.entry.shared.name, "Verified");
    assert_eq!(verified.entry.shared.unique_id, key);
    mgr.poll_host(&key, true);
    verifier.join().unwrap();
    let rejected = mgr.get_snapshot(&key).unwrap();
    assert!(rejected.server_info.is_none());
    assert_eq!(rejected.entry, verified.entry);

    let server = answer(&b, "pc", "Wrong");
    let wrong = crate::http::certificate_sha256_der(fixture().certificate_der());
    assert_eq!(
        mgr.add_computer_for_link(second, wrong),
        (LinkAddOutcome::CertificateMismatch, None)
    );
    server.join().unwrap();
    assert_eq!(mgr.store().get_by_uuid("pc"), Some(first));
    assert_eq!(
        mgr.store()
            .get_by_uuid(&key)
            .unwrap()
            .server_certificate_der()
            .unwrap(),
        other.certificate_der()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ordinary_multi_address_hosts_keep_alternative_ports_and_literal_hash_ids() {
    let dir = temp_dir("alternate-port");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, mut first) = service();
    let (b, second) = service();
    let (c, third) = service();
    first.shared.other_http_ports.push(second.shared.http_port);
    let id = "pc#123";
    let server = answer(&a, id, "Original");
    mgr.add_computer_blocking(first.clone()).unwrap();
    server.join().unwrap();
    let server = answer(&b, id, "Alternate");
    let updated = mgr.add_computer_blocking(second).unwrap();
    server.join().unwrap();
    assert_eq!(updated.entry.shared.unique_id, id);
    let server = answer(&a, id, "Original again");
    let updated = mgr.add_computer_blocking(first).unwrap();
    server.join().unwrap();
    assert_eq!(updated.entry.shared.unique_id, id);
    let server = answer(&a, "pc", "Wrong");
    mgr.poll_host(id, true);
    server.join().unwrap();
    assert!(mgr.get_snapshot(id).unwrap().server_info.is_none());
    // Same ID at a different address and port is a rediscovery.
    let mut moved = updated.entry;
    moved.local_endpoint = EndpointSlot::new("192.0.2.1", moved.shared.http_port);
    drop(mgr);
    let store = super::HostStore::open(&dir);
    moved.sync_shared_from_slots();
    store.replace_entry(moved).unwrap();
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let server = answer(&c, id, "Moved");
    let found = mgr.add_computer_blocking(third).unwrap();
    server.join().unwrap();
    assert_eq!(found.entry.shared.unique_id, id);
    assert_eq!(mgr.snapshots().len(), 1);
    assert!(
        found
            .entry
            .shared
            .other_addresses
            .contains(&"192.0.2.1".to_owned())
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn removal_during_rediscovery_does_not_recreate_the_record() {
    let dir = temp_dir("remove-during-add");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (listener, entry) = service();
    let server = answer(&listener, "pc", "Original");
    mgr.add_computer_blocking(entry.clone()).unwrap();
    server.join().unwrap();

    let other = mgr.clone();
    let discovery = std::thread::spawn(move || other.add_computer_blocking(entry));
    let (mut socket, _) = listener.accept().unwrap();
    mgr.remove_computer("pc").unwrap();
    reply_http_xml(&mut socket, &xml("pc", "Late", 47984));
    assert!(discovery.join().unwrap().is_none());
    assert!(mgr.snapshots().is_empty());
    assert!(mgr.store().all().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn saved_pairing_follows_a_new_port_without_creating_a_clone() {
    let dir = temp_dir("sibling-move");
    let (old, mut saved) = service();
    let (new, moved) = service();
    drop(old);
    saved.shared.unique_id = "pc".into();
    saved.shared.server_certificate = Some(fixture_other().certificate_pem().into());
    saved.shared.internet_play = Some("preserved".into());
    saved.local_endpoint = None; // Legacy flat hosts.json.
    super::HostStore::open(&dir).upsert(saved.clone()).unwrap();
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();

    let (port, wrong) = tls_service(fixture(), [None]);
    let server = serve(&new, xml("pc", "Different pin", port));
    assert!(mgr.add_computer_blocking(moved.clone()).is_none());
    server.join().unwrap();
    wrong.join().unwrap();
    assert_eq!(mgr.store().all(), vec![saved.clone()]);

    let (port, verified) = tls_service(fixture_other(), [Some("pc")]);
    let server = serve(&new, xml("pc", "Moved", port));
    let found = mgr.add_computer_blocking(moved.clone()).unwrap();
    server.join().unwrap();
    verified.join().unwrap();
    assert_eq!(found.entry.shared.unique_id, "pc");
    assert!(found.paired);
    assert_eq!(
        found.entry.shared.server_certificate,
        saved.shared.server_certificate
    );
    assert_eq!(found.entry.shared.internet_play, saved.shared.internet_play);
    assert_eq!(found.entry.local_endpoint, moved.local_endpoint);
    assert_eq!(mgr.snapshots().len(), 1);
    assert_eq!(mgr.store().all(), vec![found.entry]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn removing_another_pc_during_discovery_does_not_cancel_the_add() {
    let dir = temp_dir("sibling-unrelated");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, first) = service();
    let server = answer(&a, "A", "A");
    mgr.add_computer_blocking(first).unwrap();
    server.join().unwrap();
    let (b, second) = service();
    let other = mgr.clone();
    let discovery = std::thread::spawn(move || other.add_computer_blocking(second));
    let (mut socket, _) = b.accept().unwrap();
    mgr.remove_computer("A").unwrap();
    reply_http_xml(&mut socket, &xml("B", "B", 47984));
    let found = discovery.join().unwrap().unwrap();
    assert_eq!(found.entry.shared.unique_id, "B");
    assert_eq!(mgr.store().all(), vec![found.entry]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn paired_sibling_polls_a_mapped_port_used_by_another_address() {
    let _internet = crate::internet::test_lock_enabled(true);
    let dir = temp_dir("sibling-mapped");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (tls_port, tls) = tls_service(fixture_other(), [Some("pc"), Some("pc")]);
    let (listener, route) = service();
    let mapped = route.shared.http_port;
    let mut first = HostEntry::default();
    first.shared.unique_id = "pc".into();
    first.local_endpoint = EndpointSlot::new("127.0.0.2", mapped);
    mgr.upsert_tuple(first);

    let (old, mut second) = service();
    // Both LAN services use .2. The mapped address must differ from the LAN IP.
    second.local_endpoint = EndpointSlot::new("127.0.0.2", second.shared.http_port);
    let key = format!("pc#{}", second.shared.http_port);
    second.set_host_key(key.clone(), "pc");
    second.shared.server_certificate = Some(fixture_other().certificate_pem().into());
    second.shared.internet_play = Some(format!(
        r#"{{"version":1,"enabled":false,"externalIpv4":"127.0.0.1","mappedPorts":true,"ports":{{"http":{mapped},"https":{tls_port},"rtsp":48010,"video":47998,"audio":48000,"control":47999,"mic":48002}}}}"#
    ));
    mgr.upsert_tuple(second.clone());
    drop(old);
    // The fallback goes directly to HTTPS. The ephemeral check uses the remote slot.
    assert!(mgr.poll_host(&key, true));
    let found = mgr.get_snapshot(&key).unwrap();
    assert!(found.paired);
    assert_eq!(found.active_endpoint, route.local_endpoint);
    assert_eq!(found.entry.local_endpoint, second.local_endpoint);
    assert_eq!(found.entry.server_id(), "pc");
    assert_eq!(found.entry.shared.unique_id, key);
    assert_eq!(found.internet_path.as_deref(), Some("mapped"));

    let server = serve(&listener, xml("pc", "WAN", tls_port));
    let ephemeral = mgr.poll_details(
        HostEntry {
            shared: super::SharedHostFields {
                unique_id: key.clone(),
                ..Default::default()
            },
            remote_endpoint: route.local_endpoint,
            ..Default::default()
        },
        HostReachState::Unknown,
        None,
    );
    assert!(ephemeral.ok && ephemeral.snapshot.paired);
    assert_eq!(ephemeral.snapshot.entry.shared.unique_id, key);
    server.join().unwrap();
    tls.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn two_http_listeners_for_one_https_service_do_not_create_siblings() {
    let dir = temp_dir("sibling-shared-https");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, first) = service();
    let (b, second) = service();
    let server = serve(&a, xml("pc", "Original", 47984));
    mgr.add_computer_blocking(first).unwrap();
    server.join().unwrap();
    let old = serve(&a, xml("pc", "Original", 47984));
    let new = serve(&b, xml("pc", "Forwarded", 47984));
    let found = mgr.add_computer_blocking(second).unwrap();
    assert_eq!(found.entry.shared.unique_id, "pc");
    assert_eq!(mgr.store().all(), vec![found.entry]);
    old.join().unwrap();
    new.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_saved_pin_blocks_plaintext_polls() {
    let dir = temp_dir("sibling-invalid-pin");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (listener, mut entry) = service();
    entry.shared.unique_id = "pc".into();
    entry.shared.server_certificate = Some("broken".into());
    mgr.upsert_tuple(entry.clone());
    mgr.poll_host("pc", true);
    let known = mgr.get_snapshot("pc").unwrap();
    assert!(known.another_certificate);
    entry.shared.server_certificate = None;
    let ephemeral = mgr.poll_details(entry, HostReachState::Unknown, None);
    assert!(!ephemeral.ok && ephemeral.snapshot.another_certificate);
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn copied_pin_splits_only_when_both_https_services_are_live_and_distinct() {
    for (separate, refused) in [(false, false), (true, false), (true, true)] {
        let dir = temp_dir(if separate { "copied-pin" } else { "shared-pin" });
        let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
        let (a, mut first) = service();
        let (b, second) = service();
        first.shared.unique_id = "pc".into();
        first.shared.server_certificate = Some(fixture_other().certificate_pem().into());
        mgr.upsert_tuple(first.clone());

        let (new_port, new_tls) = if refused {
            tls_replies(fixture_other(), [Some("pc")], "401 Unauthorized")
        } else if separate {
            tls_service(fixture_other(), [Some("pc")])
        } else {
            tls_service(fixture_other(), [Some("pc"); 2])
        };
        let old_tls = separate.then(|| tls_service(fixture_other(), [Some("pc")]));
        let old_port = old_tls.as_ref().map_or(new_port, |(port, _)| *port);
        let old = serve(&a, xml("pc", "Original", old_port));
        let new = serve(&b, xml("pc", "Discovery", new_port));
        let fallback = refused.then(|| serve(&b, xml("pc", "Discovery", new_port)));
        let found = mgr.add_computer_blocking(second.clone()).unwrap();
        if separate {
            assert_eq!(
                found.entry.shared.unique_id,
                format!("pc#{}", second.shared.http_port)
            );
            assert_eq!(mgr.get_snapshot("pc").unwrap().entry, first);
            assert!(!found.paired && found.entry.shared.server_certificate.is_none());
        } else {
            assert_eq!(found.entry.shared.unique_id, "pc");
            assert!(found.paired);
            assert_eq!(mgr.snapshots().len(), 1);
        }
        old.join().unwrap();
        new.join().unwrap();
        new_tls.join().unwrap();
        if let Some(thread) = fallback {
            thread.join().unwrap();
        }
        if let Some((_, tls)) = old_tls {
            tls.join().unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn stale_manual_alternate_does_not_hide_a_moving_paired_sibling() {
    let dir = temp_dir("sibling-stale-alternate");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (_a, mut first) = service();
    let (b, mut second) = service();
    let (new, moved) = service();
    first.shared.unique_id = "pc".into();
    first.shared.server_certificate = Some(fixture().certificate_pem().into());
    first.manual_endpoint = moved.local_endpoint.clone();
    let original = mgr.upsert_tuple(first);
    let key = format!("pc#{}", second.shared.http_port);
    second.set_host_key(key.clone(), "pc");
    second.shared.server_certificate = Some(fixture_other().certificate_pem().into());
    mgr.upsert_tuple(second);
    drop(b);

    let (port, tls) = tls_service(fixture_other(), [None, Some("pc")]);
    let server = serve(&new, xml("pc", "Moved", port));
    let found = mgr.add_computer_blocking(moved.clone()).unwrap();
    assert_eq!(found.entry.shared.unique_id, key);
    assert_eq!(found.entry.local_endpoint, moved.local_endpoint);
    assert!(found.paired);
    assert_eq!(mgr.get_snapshot("pc").unwrap(), original);
    assert_eq!(mgr.snapshots().len(), 2);
    server.join().unwrap();
    tls.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn copied_pin_after_dhcp_change_keeps_aliases_on_their_established_ports() {
    let dir = temp_dir("sibling-dhcp");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (_a, mut first) = service();
    let (b, moved) = service();
    let (unknown, ambiguous) = service();
    let mut second = moved.clone();
    let key = format!("pc#{}", second.shared.http_port);
    first.shared.unique_id = "pc".into();
    second.set_host_key(key.clone(), "pc");
    for (mut entry, alias) in [(first, "A"), (second, "B")] {
        entry.local_endpoint = EndpointSlot::new("192.0.2.1", entry.shared.http_port);
        entry.shared.server_certificate = Some(fixture_other().certificate_pem().into());
        let id = entry.shared.unique_id.clone();
        mgr.upsert_tuple(entry);
        mgr.rename_computer(&id, Some(alias)).unwrap();
    }
    let before = mgr.snapshots();
    let (port, tls) = tls_service(fixture_other(), [Some("pc"); 2]);
    let server = serve(&unknown, xml("pc", "Ambiguous", port));
    assert!(mgr.add_computer_blocking(ambiguous).is_none());
    server.join().unwrap();
    assert_eq!(mgr.snapshots(), before);

    let server = serve(&b, xml("pc", "Moved", port));
    let found = mgr.add_computer_blocking(moved).unwrap();
    assert_eq!(found.entry.shared.unique_id, key);
    assert_eq!(found.alias.as_deref(), Some("B"));
    let original = mgr.get_snapshot("pc").unwrap();
    assert_eq!(original.entry.shared.address, "192.0.2.1");
    assert_eq!(original.alias.as_deref(), Some("A"));
    server.join().unwrap();
    tls.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_new_service_can_claim_a_migrated_hosts_stale_manual_route() {
    let dir = temp_dir("sibling-reused-manual");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, mut first) = service();
    let (b, second) = service();
    first.shared.unique_id = "pc".into();
    first.shared.server_certificate = Some(fixture().certificate_pem().into());
    first.manual_endpoint = second.local_endpoint.clone();
    let saved = mgr.upsert_tuple(first);

    let (new_port, new_tls) = tls_service(fixture_other(), [None]);
    let (old_port, old_tls) = tls_service(fixture(), [Some("pc")]);
    let old = serve(&a, xml("pc", "Original", old_port));
    let new = serve(&b, xml("pc", "New", new_port));
    let found = mgr.add_computer_blocking(second.clone()).unwrap();
    assert_eq!(
        found.entry.shared.unique_id,
        format!("pc#{}", second.shared.http_port)
    );
    assert!(!found.paired);
    assert_eq!(mgr.get_snapshot("pc").unwrap(), saved);
    // The old manual choice remains in A's address list. It must not be
    // allowed to steal B's new service endpoint or invalidate either poll.
    assert!(
        !mgr.pin_address("pc", second.local_endpoint.clone())
            .unwrap()
    );
    assert_eq!(mgr.get_snapshot("pc").unwrap(), saved);
    assert_eq!(mgr.meta().get_pinned("pc"), None);
    assert_eq!(
        mgr.get_snapshot(&found.entry.shared.unique_id).unwrap(),
        found
    );
    for thread in [old, new, old_tls, new_tls] {
        thread.join().unwrap();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn pinning_a_different_route_discards_the_previous_https_port() {
    let dir = temp_dir("sibling-pin-route");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, first) = service();
    let server = serve(&a, xml("pc", "PC", 47984));
    let saved = mgr.add_computer_blocking(first).unwrap();
    server.join().unwrap();
    assert_eq!(saved.request_https_port(), 47984);
    let target = EndpointSlot::new("192.0.2.1", 49989);
    assert!(mgr.pin_address("pc", target.clone()).unwrap());
    let changed = mgr.get_snapshot("pc").unwrap();
    assert_eq!(changed.active_endpoint, target);
    assert!(changed.server_info.is_none());
    assert_eq!(changed.request_https_port(), 0);
    assert_eq!(changed.state, HostReachState::Unknown);
    assert_eq!(mgr.store().get_by_uuid("pc").unwrap().shared.https_port, 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn matching_link_after_pinned_401_can_pair_again_without_trusting_http() {
    re_pair_after_refusal(false);
}

#[test]
fn matching_link_after_dhcp_and_revocation_identifies_a_distinct_pin() {
    re_pair_after_refusal(true);
}

fn re_pair_after_refusal(moved: bool) {
    let dir = temp_dir(if moved {
        "sibling-moved-revoked"
    } else {
        "sibling-revoked"
    });
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, candidate) = service();
    let mut saved = candidate.clone();
    saved.shared.unique_id = "pc".into();
    saved.shared.server_certificate = Some(fixture_other().certificate_pem().into());
    let (_b, mut other) = service();
    let other_key = format!("pc#{}", other.shared.http_port);
    if moved {
        saved.local_endpoint = EndpointSlot::new("192.0.2.1", candidate.shared.http_port);
        saved.sync_shared_from_slots();
        other.set_host_key(other_key.clone(), "pc");
        other.shared.server_certificate = Some(fixture().certificate_pem().into());
        mgr.upsert_tuple(other);
    }
    mgr.upsert_tuple(saved);
    let pin = crate::http::certificate_sha256_der(fixture_other().certificate_der());
    let (port, tls) = tls_replies(fixture_other(), [Some("pc")], "401 Unauthorized");
    let discovery = serve(&a, xml("pc", "Discovery", port));
    let fallback = serve(&a, xml("pc", "Discovery", port));
    let (outcome, snap) = mgr.add_computer_for_link(candidate, pin);
    assert_eq!(outcome, LinkAddOutcome::Added);
    let found = snap.unwrap();
    assert_eq!(found.entry.shared.unique_id, "pc");
    assert!(!found.paired && found.entry.shared.server_certificate.is_none());
    if moved {
        let all = mgr.snapshots();
        assert_eq!(all.len(), 2);
        let sibling = all
            .iter()
            .find(|s| s.entry.shared.unique_id == other_key)
            .unwrap();
        assert_eq!(
            sibling.entry.server_certificate_der().as_deref(),
            Some(fixture().certificate_der())
        );
    }
    for thread in [discovery, fallback, tls] {
        thread.join().unwrap();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn copied_pin_after_dhcp_change_does_not_pair_the_unpaired_sibling() {
    rediscover_unpaired_sibling("copied", fixture_other(), Some("pc"), "200 OK");
}

#[test]
fn copied_pin_refusing_the_client_after_dhcp_still_identifies_the_unpaired_sibling() {
    rediscover_unpaired_sibling("refused", fixture_other(), Some("pc"), "401 Unauthorized");
}

#[test]
fn separate_pin_after_dhcp_does_not_duplicate_the_unpaired_sibling_when_a_moved_first() {
    rediscover_unpaired_sibling("separate", fixture(), None, "200 OK");
}

fn rediscover_unpaired_sibling(
    case: &str,
    identity: crate::http::ClientIdentity,
    reply: Option<&'static str>,
    status: &'static str,
) {
    let dir = temp_dir(&format!("sibling-unpaired-dhcp-{case}"));
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, mut first) = service();
    let reused_port = first.clone();
    let (b, moved) = service();
    first.shared.unique_id = "pc".into();
    if reply.is_some() {
        first.local_endpoint = EndpointSlot::new("192.0.2.1", first.shared.http_port);
    }
    first.shared.server_certificate = Some(fixture_other().certificate_pem().into());
    let original = mgr.upsert_tuple(first);
    let key = format!("pc#{}", moved.shared.http_port);
    let mut second = moved.clone();
    second.set_host_key(key.clone(), "pc");
    second.local_endpoint = EndpointSlot::new("192.0.2.1", moved.shared.http_port);
    mgr.upsert_tuple(second);
    mgr.rename_computer(&key, Some("Unpaired")).unwrap();

    let assert_ambiguous_move_refused = |listener: &TcpListener, ambiguous: HostEntry| {
        // Address and port both changed. An unpaired response under a copied
        // certificate cannot revoke the saved PC or replace its routes.
        let (port, tls) = tls_pair_status(fixture_other(), [Some("pc")], "200 OK", false);
        let server = serve(listener, xml("pc", "Ambiguous", port));
        let before = mgr.snapshots();
        assert!(mgr.add_computer_blocking(ambiguous).is_none());
        assert_eq!(mgr.snapshots(), before);
        server.join().unwrap();
        tls.join().unwrap();
    };
    if status == "200 OK" && reply.is_some() {
        let (unknown, ambiguous) = service();
        assert_ambiguous_move_refused(&unknown, ambiguous);
    }

    let (port, tls) = tls_replies(identity, [reply], status);
    let server = serve(&b, xml("pc", "Moved", port));
    let fallback = (status == "401 Unauthorized").then(|| serve(&b, xml("pc", "Moved", port)));
    let found = mgr.add_computer_blocking(moved).unwrap();
    assert_eq!(found.entry.shared.unique_id, key);
    assert_eq!(found.alias.as_deref(), Some("Unpaired"));
    assert!(!found.paired && found.entry.shared.server_certificate.is_none());
    assert_eq!(mgr.get_snapshot("pc").unwrap(), original);
    assert_eq!(mgr.snapshots().len(), 2);
    if status == "200 OK" && reply.is_some() {
        // B is now at its new address. A has yet to move. Neither an unused
        // port nor A's old port proves which installation just answered.
        let (unknown, ambiguous) = service();
        assert_ambiguous_move_refused(&unknown, ambiguous);
        assert_ambiguous_move_refused(&a, reused_port);
    }
    if let Some(thread) = fallback {
        thread.join().unwrap();
    }
    server.join().unwrap();
    tls.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_moved_siblings_old_port_can_be_reused_without_rekeying_or_stealing_literal_ids() {
    let dir = temp_dir("sibling-reused-key");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, mut first) = service();
    first.shared.unique_id = "pc".into();
    let original = mgr.upsert_tuple(first);
    let (b, old) = service();
    let key = format!("pc#{}", old.shared.http_port);
    let mut second = old.clone();
    second.set_host_key(key.clone(), "pc");
    second.shared.server_certificate = Some(fixture_other().certificate_pem().into());
    mgr.upsert_tuple(second);
    mgr.rename_computer(&key, Some("Moved")).unwrap();

    let (new, moved) = service();
    let (port, tls) = tls_service(fixture_other(), [Some("pc")]);
    let server = serve(&new, xml("pc", "Moved", port));
    // Keep the old port reserved while simulating an unavailable service.
    let old_socket = b.try_clone().unwrap();
    let unavailable = std::thread::spawn(move || drop(old_socket.accept().unwrap()));
    let migrated = mgr.add_computer_blocking(moved).unwrap();
    assert_eq!(migrated.entry.shared.unique_id, key);
    assert!(migrated.paired);
    for thread in [server, tls, unavailable] {
        thread.join().unwrap();
    }

    let mut literal = HostEntry::default();
    literal.shared.unique_id = "pc#1".into();
    mgr.store().upsert(literal.clone()).unwrap();
    let (port, tls) = tls_service(fixture(), [None]);
    let server = serve(&b, xml("pc", "New", port));
    let proof = answer(&a, "pc", "Original");
    let added = mgr.add_computer_blocking(old.clone()).unwrap();
    assert_eq!(added.entry.server_id(), "pc");
    assert_ne!(added.entry.shared.unique_id, key);
    assert_ne!(added.entry.shared.unique_id, "pc#1");
    assert!(!added.paired);
    assert_eq!(mgr.get_snapshot("pc").unwrap(), original);
    assert_eq!(mgr.get_snapshot(&key).unwrap(), migrated);
    assert_eq!(mgr.store().get_by_uuid("pc#1"), Some(literal));
    for thread in [server, tls, proof] {
        thread.join().unwrap();
    }

    drop(mgr);
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let server = answer(&b, "pc", "New");
    let found = mgr.add_computer_blocking(old).unwrap();
    assert_eq!(found.entry.shared.unique_id, added.entry.shared.unique_id);
    assert_eq!(
        mgr.get_snapshot(&key).unwrap().alias.as_deref(),
        Some("Moved")
    );
    server.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// The refusal Sunshine and Wolf send a client they do not know, over any HTTP status.
const REFUSAL: &str = r#"<root status_code="401" query="/serverinfo" status_message="The client is not authorized"/>"#;
/// Sunshine's web UI presents the same certificate and answers this to everybody.
const WEB_UI: &str = r#"{"status_code":401,"status":false,"error":"Unauthorized"}"#;

#[test]
fn a_moved_pc_that_forgot_this_device_can_be_paired_again_without_a_link() {
    for (case, status, body, shared, accepted) in [
        ("sunshine", "200 OK", REFUSAL, false, true),
        ("wolf", "401 Unauthorized", REFUSAL, false, true),
        ("web-ui", "401 Unauthorized", WEB_UI, false, false),
        ("shared", "200 OK", REFUSAL, true, false),
    ] {
        let dir = temp_dir(&format!("moved-revoked-{case}"));
        let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
        let (a, candidate) = service();
        let mut saved = candidate.clone();
        saved.shared.unique_id = "pc".into();
        saved.shared.server_certificate = Some(fixture_other().certificate_pem().into());
        // Nothing listens at the saved address any more.
        saved.local_endpoint = EndpointSlot::new("127.0.0.2", candidate.shared.http_port);
        saved.sync_shared_from_slots();
        if shared {
            // A cloned installation can keep the certificate under another ID. The refusal
            // carries no ID of its own, so it cannot say which of the two forgot us.
            let mut clone = saved.clone();
            clone.shared.unique_id = "clone".into();
            mgr.upsert_tuple(clone);
        }
        mgr.upsert_tuple(saved);
        mgr.rename_computer("pc", Some("Den")).unwrap();
        let before = mgr.snapshots();

        let (port, tls) = tls_bodies(fixture_other(), [Some("pc")], status, move |_, _| {
            body.into()
        });
        let discovery = serve(&a, xml("pc", "Discovery", port));
        let fallback = serve(&a, xml("pc", "Discovery", port));
        let found = mgr.add_computer_blocking(candidate.clone());
        for thread in [discovery, fallback, tls] {
            thread.join().unwrap();
        }
        assert_eq!(found.is_some(), accepted, "{case}");
        if let Some(found) = found {
            assert_eq!(found.entry.shared.unique_id, "pc");
            assert_eq!(found.alias.as_deref(), Some("Den"));
            assert_eq!(found.state, HostReachState::Online);
            assert_eq!(found.active_endpoint, candidate.local_endpoint);
            assert!(!found.paired && found.entry.shared.server_certificate.is_none());
            assert_eq!(mgr.snapshots().len(), 1);
        } else {
            assert_eq!(mgr.snapshots(), before, "{case}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn discovery_keeps_an_online_pc_on_the_adapter_it_answers_on() {
    let dir = temp_dir("adapters");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, second) = service();
    let port = second.shared.http_port;
    let mut saved = second.clone();
    saved.shared.unique_id = "pc".into();
    saved.local_endpoint = EndpointSlot::new("localhost", port);
    saved.sync_shared_from_slots();
    let first = saved.local_endpoint.clone();
    mgr.upsert_tuple(saved);
    let server = answer(&a, "pc", "PC");
    mgr.poll_host("pc", true);
    server.join().unwrap();
    assert_eq!(
        mgr.get_snapshot("pc").unwrap().state,
        HostReachState::Online
    );

    let server = answer(&a, "pc", "PC");
    let found = mgr.discover_computer(second.clone()).unwrap();
    server.join().unwrap();
    assert_eq!(found.active_endpoint, first);
    assert_eq!(found.entry.local_endpoint, first);
    // Polls try the other adapter once this one stops answering, also after a restart.
    let kept = mgr
        .store()
        .get_by_uuid("pc")
        .unwrap()
        .shared
        .other_addresses;
    assert_eq!(kept, ["127.0.0.1"]);

    // A PC that no longer answers there follows the sighting.
    mgr.invalidate_state("pc");
    let server = answer(&a, "pc", "PC");
    let found = mgr.discover_computer(second.clone()).unwrap();
    server.join().unwrap();
    assert_eq!(found.active_endpoint, second.local_endpoint);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_pin_exchange_is_not_saved_for_another_server_id_under_the_same_key() {
    // "pc#48989" is the second service of "pc" with the marker, and a PC of its own without it.
    let key = "pc#48989";
    let der = fixture_other().certificate_der().to_vec();
    for (saved_id, selected_id) in [("pc", key), (key, "pc")] {
        let dir = temp_dir("pairing-id");
        let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
        let mut entry = HostEntry {
            local_endpoint: EndpointSlot::new("192.0.2.1", 48989),
            ..Default::default()
        };
        entry.set_host_key(key.into(), saved_id);
        entry.sync_shared_from_slots();
        let current = mgr.upsert_tuple(entry);
        assert_eq!(current.entry.server_id(), saved_id);

        // Only the server ID differs, so nothing else can be the reason for the refusal.
        let mut selected = current.clone();
        selected.entry.set_host_key(key.into(), selected_id);
        assert_eq!(selected.entry.server_id(), selected_id);
        assert_eq!(selected.entry.shared, current.entry.shared);
        assert!(mgr.save_pairing(&selected, &der).is_err());
        assert_eq!(mgr.get_snapshot(key).unwrap(), current);

        mgr.save_pairing(&current, &der).unwrap();
        assert!(mgr.get_snapshot(key).unwrap().paired);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn a_finished_pin_exchange_survives_a_poll_that_changes_the_pcs_address() {
    let dir = temp_dir("pairing-route");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, found) = service();
    let port = found.shared.http_port;
    // Added by name. The first poll afterwards prefers the address the PC reports.
    let mut named = HostEntry {
        manual_endpoint: EndpointSlot::new("localhost", port),
        ..Default::default()
    };
    named.shared.manual = true;
    named.sync_shared_from_slots();
    let server = answer(&a, "pc", "PC");
    let selected = mgr.add_computer_blocking(named).unwrap();
    server.join().unwrap();
    assert_eq!(selected.request_endpoint().address, "localhost");
    let mut local = selected.entry.clone();
    local.local_endpoint = found.local_endpoint.clone();
    mgr.upsert_tuple(local);
    let server = answer(&a, "pc", "PC");
    // Both routes are probed, the preferred one wins.
    let other = answer(&a, "pc", "PC");
    mgr.poll_host("pc", true);
    let current = mgr.get_snapshot("pc").unwrap();
    assert_eq!(current.request_endpoint().address, "127.0.0.1");

    let der = fixture_other().certificate_der().to_vec();
    // An address that is not the PC's, or an exchange with another service, still fails.
    let mut foreign = selected.clone();
    foreign.active_endpoint = EndpointSlot::new("192.0.2.9", port);
    assert!(mgr.save_pairing(&foreign, &der).is_err());
    let mut other_port = selected.clone();
    other_port.server_info.as_mut().unwrap().https_port ^= 1;
    assert!(mgr.save_pairing(&other_port, &der).is_err());
    assert!(!mgr.get_snapshot("pc").unwrap().paired);

    mgr.save_pairing(&selected, &der).unwrap();
    assert!(mgr.get_snapshot("pc").unwrap().paired);
    // The selection had no pin. Neither a new pin nor a new fixed address may be overwritten.
    assert!(mgr.save_pairing(&selected, &der).is_err());
    let selected = mgr.get_snapshot("pc").unwrap();
    assert!(
        mgr.pin_address("pc", EndpointSlot::new("192.0.2.1", port))
            .unwrap()
    );
    assert!(mgr.save_pairing(&selected, &der).is_err());
    drop((server, other));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A cloned PC, or a second service on the same PC, has the ID and certificate of the saved one
/// but never knew this device. Its answer must not cost the saved PC its pairing.
#[test]
fn a_copy_that_does_not_know_this_device_never_ends_the_saved_pairing() {
    use super::poll::{PollIpError, PollIpSuccess};
    use super::siblings::Service;
    use crate::http::{InfoPath, ServerInfo};
    use nightjar_policy::hosts::PollErrorKind;

    const OLD: &str = "192.168.1.10";
    const NEW: &str = "192.168.1.11";
    const AWAY: &str = "203.0.113.5";
    let pin = fixture_other().certificate_der().to_vec();
    let link = crate::http::certificate_sha256_der(&pin);
    let mut saved = HostEntry {
        local_endpoint: EndpointSlot::new(OLD, 47989),
        ..Default::default()
    };
    saved.shared.unique_id = "pc".into();
    saved.set_server_certificate_der(Some(&pin));
    saved.sync_shared_from_slots();
    // What the saved address and the one the PC is connected at answer: None for nothing, else
    // whether it still knows this device.
    for (at_saved, away, port, link, accepted) in [
        (Some(true), None, 47989, None, false),
        (Some(false), None, 47989, None, true),
        (None, None, 47989, None, true),
        (None, None, 48989, None, false),
        (Some(true), None, 47989, Some(link), true),
        (None, Some(true), 47989, None, false),
        (None, Some(false), 47989, None, true),
        (None, Some(true), 47989, Some(link), true),
    ] {
        // Sunshine refuses, Rubylight answers that this device is not paired.
        for path in [InfoPath::Refused, InfoPath::Pinned] {
            let answer = |candidate: &ProbeCandidate, path: InfoPath, paired: bool| {
                let mut info = ServerInfo::parse(&xml("pc", "PC", 47984), candidate.port).unwrap();
                info.paired = paired;
                PollIpSuccess {
                    candidate: candidate.clone(),
                    info,
                    path,
                    should_clear_cert: path != InfoPath::Plain && !paired,
                }
            };
            let probe = ProbeCandidate {
                slot: CandidateSlot::Local,
                address: NEW.into(),
                port,
                https_port: 0,
            };
            let service = Service::from_entry(&saved, saved.local_endpoint.clone(), &probe)
                .expect("readable pin")
                .connected_at(EndpointSlot::new(AWAY, 47989).map(|ep| (ep, 47984)));
            let resolved = Service::resolve(
                &[service],
                &answer(&probe, InfoPath::Plain, false),
                link,
                "pc#48989",
                |candidate, cert| {
                    assert_eq!(cert, Some(pin.as_slice()));
                    if candidate.address == NEW {
                        return Ok(answer(candidate, path, false));
                    }
                    assert_eq!(candidate.port, 47989);
                    let answers = if candidate.address == AWAY {
                        away
                    } else {
                        assert_eq!(candidate.address, OLD);
                        at_saved
                    };
                    match answers {
                        Some(true) => Ok(answer(candidate, InfoPath::Pinned, true)),
                        Some(false) => Ok(answer(candidate, path, false)),
                        None => Err(PollIpError {
                            candidate: candidate.clone(),
                            kind: PollErrorKind::Unreachable,
                            message: None,
                        }),
                    }
                },
                |_| false,
                |_| false,
            );
            let case = format!(
                "{at_saved:?} {away:?} {port} link={} {path:?}",
                link.is_some()
            );
            match resolved {
                Ok((key, win)) => {
                    assert!(accepted, "{case}");
                    assert_eq!(key, "pc", "{case}");
                    assert!(win.should_clear_cert, "{case}");
                    assert_eq!(win.candidate.address, NEW, "{case}");
                }
                Err(why) => {
                    assert!(!accepted, "{case}");
                    assert_eq!(why, LinkAddOutcome::CertificateMismatch, "{case}");
                }
            }
        }
    }
}

/// Only a PC that answers right now is connected anywhere: a stale address is not asked.
#[test]
fn a_saved_pc_is_also_asked_at_the_address_it_is_connected_at() {
    use super::siblings::Service;

    let dir = temp_dir("connected-at");
    let mgr = HostManager::open(&dir, None).unwrap();
    let mut saved = HostEntry {
        local_endpoint: EndpointSlot::new("192.168.1.10", 47989),
        ..Default::default()
    };
    saved.shared.unique_id = "pc".into();
    saved.shared.https_port = 47984;
    saved.sync_shared_from_slots();
    let entry = mgr.upsert_tuple(saved).entry;
    let probe = ProbeCandidate {
        slot: CandidateSlot::Local,
        address: "192.168.1.11".into(),
        port: 47989,
        https_port: 0,
    };
    let away = EndpointSlot::new("203.0.113.5", 47989);
    for (state, active, connected) in [
        (HostReachState::Online, away.clone(), away.clone()),
        (HostReachState::Offline, away, None),
        (HostReachState::Online, entry.local_endpoint.clone(), None),
    ] {
        let tuple = mgr.get_tuple("pc").unwrap();
        {
            let mut tuple = tuple.lock().unwrap();
            tuple.snapshot.state = state;
            tuple.snapshot.active_endpoint = active;
        }
        let expected = Service::from_entry(&entry, entry.primary().cloned(), &probe)
            .unwrap()
            .connected_at(connected.clone().map(|ep| (ep, 47984)));
        assert!(
            mgr.services("pc", &probe).unwrap() == [expected],
            "{state:?} {connected:?}"
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn discovery_does_not_remember_an_address_that_refused_this_device() {
    let dir = temp_dir("refused-alternative");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, second) = service();
    let mut saved = second.clone();
    saved.shared.unique_id = "pc".into();
    saved.shared.server_certificate = Some(fixture_other().certificate_pem().into());
    saved.local_endpoint = EndpointSlot::new("localhost", second.shared.http_port);
    saved.sync_shared_from_slots();
    mgr.upsert_tuple(saved.clone());
    // The same service accepts this device first and refuses it from then on.
    let (port, tls) = tls_bodies(
        fixture_other(),
        [Some("pc"), Some("refused")],
        "200 OK",
        |id, port| {
            if id == "pc" {
                xml(id, "PC", port)
            } else {
                REFUSAL.into()
            }
        },
    );
    let discovery = serve(&a, xml("pc", "PC", port));
    saved.shared.unique_id.clear();
    saved.shared.server_certificate = None;
    let online = mgr.add_computer_blocking(saved).unwrap();
    discovery.join().unwrap();
    assert!(online.paired && online.state == HostReachState::Online);
    assert_eq!(
        online.active_endpoint.as_ref().unwrap().address,
        "localhost"
    );

    let discovery = serve(&a, xml("pc", "PC", port));
    let fallback = serve(&a, xml("pc", "PC", port));
    assert_eq!(mgr.discover_computer(second).as_ref(), Some(&online));
    for thread in [discovery, fallback, tls] {
        thread.join().unwrap();
    }
    assert_eq!(mgr.get_snapshot("pc").unwrap(), online);
    assert!(online.entry.shared.other_addresses.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_poll_ends_a_pairing_for_a_refusal_but_not_for_the_web_uis_401() {
    for (case, body, forgot) in [("refusal", REFUSAL, true), ("web-ui", WEB_UI, false)] {
        let dir = temp_dir(&format!("poll-{case}"));
        let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
        let (a, mut saved) = service();
        let http = saved.shared.http_port;
        saved.shared.unique_id = "pc".into();
        saved.shared.server_certificate = Some(fixture_other().certificate_pem().into());
        let before = mgr.upsert_tuple(saved);
        let (port, tls) = tls_bodies(
            fixture_other(),
            [Some("pc"), Some("pc")],
            "401 Unauthorized",
            move |_, _| body.into(),
        );
        // The HTTPS port, then the fallback after the 401.
        let servers = [(); 2].map(|()| serve(&a, xml("pc", "Elsewhere", port)));
        mgr.poll_host("pc", true);
        for server in servers {
            server.join().unwrap();
        }
        let after = mgr.get_snapshot("pc").unwrap();
        assert_eq!(after.paired, !forgot, "{case}");
        assert_eq!(after.state == HostReachState::Online, forgot, "{case}");
        if !forgot {
            assert_eq!(after.entry, before.entry);
            assert_eq!(after.active_endpoint, before.active_endpoint);
        }
        assert_eq!(
            after.entry.shared.server_certificate.is_none(),
            forgot,
            "{case}"
        );

        // Desktop polls with the client itself.
        let (client, _) = mgr
            .pool()
            .take(
                "127.0.0.1",
                http,
                port,
                Some(fixture_other().certificate_der()),
            )
            .unwrap();
        let server = serve(&a, xml("pc", "Elsewhere", port));
        assert_eq!(client.server_info_polled(true).is_ok(), forgot, "{case}");
        server.join().unwrap();
        tls.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// Away from home a copy of the PC holds the PC's saved address, while the PC answers elsewhere.
#[test]
fn a_refusal_at_the_saved_address_leaves_the_pairing_of_a_pc_connected_elsewhere() {
    // What the PC answers where it is connected: None for nothing.
    for (case, answer, kept) in [
        ("accepts", Some(true), true),
        ("refuses", Some(false), false),
        ("silent", None, false),
    ] {
        let dir = temp_dir(&format!("connected-{case}"));
        let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
        let (copy, mut saved) = service();
        let (pc, elsewhere) = service();
        saved.shared.unique_id = "pc".into();
        saved.shared.server_certificate = Some(fixture_other().certificate_pem().into());
        let copy_at = saved.local_endpoint.clone();
        mgr.upsert_tuple(saved);
        {
            let tuple = mgr.get_tuple("pc").unwrap();
            let mut tuple = tuple.lock().unwrap();
            tuple.snapshot.state = HostReachState::Online;
            tuple.snapshot.active_endpoint = elsewhere.local_endpoint.clone();
        }
        let refusing = || {
            tls_bodies(fixture_other(), [Some("pc")], "200 OK", |_, _| {
                REFUSAL.into()
            })
        };
        // The HTTPS port, then the fallback after a refusal.
        let (port, tls) = refusing();
        let mut threads = vec![tls];
        threads.extend([(); 2].map(|()| serve(&copy, xml("pc", "Copy", port))));
        match answer {
            Some(paired) => {
                let (port, tls) = if paired {
                    tls_service(fixture_other(), [Some("pc")])
                } else {
                    refusing()
                };
                threads.push(tls);
                let replies = if paired { 1 } else { 2 };
                threads.extend((0..replies).map(|_| serve(&pc, xml("pc", "PC", port))));
            }
            None => drop(pc),
        }
        mgr.poll_host("pc", true);
        let after = mgr.get_snapshot("pc").unwrap();
        assert_eq!(after.paired, kept, "{case}");
        assert_eq!(
            after.entry.shared.server_certificate.is_some(),
            kept,
            "{case}"
        );
        assert_eq!(after.state, HostReachState::Online, "{case}");
        let at = if kept {
            &elsewhere.local_endpoint
        } else {
            &copy_at
        };
        assert_eq!(&after.active_endpoint, at, "{case}");
        assert_eq!(after.entry.local_endpoint, copy_at, "{case}");
        for thread in threads {
            thread.join().unwrap();
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn a_typed_address_tells_a_refusing_saved_pc_from_no_answer() {
    let dir = temp_dir("typed-refusal");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, mut typed) = service();
    // The PC is saved under another port, so its refusal cannot be told from a second service's.
    let (_, mut saved) = service();
    saved.shared.unique_id = "pc".into();
    saved.shared.server_certificate = Some(fixture_other().certificate_pem().into());
    mgr.upsert_tuple(saved);
    let before = mgr.snapshots();
    typed.manual_endpoint = typed.local_endpoint.take();
    typed.shared.manual = true;
    typed.sync_shared_from_slots();
    let (port, tls) = tls_bodies(fixture_other(), [Some("pc")], "200 OK", |_, _| {
        REFUSAL.into()
    });
    let discovery = serve(&a, xml("pc", "PC", port));
    let fallback = serve(&a, xml("pc", "PC", port));
    assert_eq!(
        mgr.add_typed_computer(typed.clone()),
        Err(LinkAddOutcome::CertificateMismatch)
    );
    for thread in [discovery, fallback, tls] {
        thread.join().unwrap();
    }
    drop(a);
    assert_eq!(
        mgr.add_typed_computer(typed),
        Err(LinkAddOutcome::Unreachable)
    );
    assert_eq!(mgr.snapshots(), before);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_poll_that_finds_the_pc_while_a_refusal_is_checked_keeps_the_pairing() {
    let dir = temp_dir("found-meanwhile");
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let (a, copy) = service();
    let mut saved = copy.clone();
    saved.shared.unique_id = "pc".into();
    saved.shared.server_certificate = Some(fixture_other().certificate_pem().into());
    saved.local_endpoint = EndpointSlot::new("localhost", copy.shared.http_port);
    saved.sync_shared_from_slots();
    mgr.upsert_tuple(saved);
    // The copy refuses first. The PC then accepts the poll.
    let (port, tls) = tls_bodies(
        fixture_other(),
        [Some("refused"), Some("pc")],
        "200 OK",
        |id, port| {
            if id == "pc" {
                xml(id, "PC", port)
            } else {
                REFUSAL.into()
            }
        },
    );
    let discovery = serve(&a, xml("pc", "Copy", port));
    let adding = {
        let mgr = mgr.clone();
        std::thread::spawn(move || mgr.add_typed_computer(copy))
    };
    discovery.join().unwrap();
    // The refused add now waits for its HTTP fallback. It gets it after the poll.
    let (mut fallback, _) = a.accept().unwrap();
    let ports = serve(&a, xml("pc", "PC", port));
    mgr.poll_host("pc", true);
    ports.join().unwrap();
    let found = mgr.get_snapshot("pc").unwrap();
    assert!(found.paired && found.state == HostReachState::Online);
    reply_http_xml(&mut fallback, &xml("pc", "Copy", port));
    assert_eq!(
        adding.join().unwrap(),
        Err(LinkAddOutcome::CertificateMismatch)
    );
    tls.join().unwrap();
    assert_eq!(mgr.get_snapshot("pc").unwrap(), found);
    std::fs::remove_dir_all(dir).unwrap();
}

/// What Nightjar 8.0.1 saved: a paired PC, one added by address and never paired, and one whose
/// own ID looks like a key 8.0.2 makes for a second service. `PORT` and `CERT` are the live service's.
const HOSTS_8_0_1: &str = r#"[
  {
    "unique_id": "pc",
    "name": "Desk",
    "alias": null,
    "address": "127.0.0.1",
    "http_port": PORT,
    "https_port": 0,
    "other_addresses": [
      "desk.example",
      "2001:db8::7",
      "203.0.113.9"
    ],
    "other_http_ports": [
      47989,
      48989
    ],
    "pinned_address": null,
    "remote_address": "203.0.113.9",
    "server_certificate": CERT,
    "mac": "02:AA:BB:CC:DD:01",
    "wake_macs": [],
    "wake_broadcasts": [
      "192.0.2.255"
    ],
    "own_wake_macs": [
      "02:AA:BB:CC:DD:02"
    ],
    "manual": true,
    "quit_on_leave": [
      "uuid:game-1"
    ],
    "notices": [
      "PYROWAVE_FALLBACK"
    ],
    "full_chroma": {
      "modes": 3,
      "refused": false,
      "under": "8.0.1"
    },
    "internet_play": "{\"version\":1}",
    "local_endpoint": {
      "address": "127.0.0.1",
      "port": PORT
    },
    "remote_endpoint": {
      "address": "203.0.113.9",
      "port": 48989
    },
    "manual_endpoint": {
      "address": "desk.example",
      "port": 47989
    },
    "ipv6_endpoint": {
      "address": "2001:db8::7",
      "port": 47989
    },
    "kept_by_the_desktop": true
  },
  {
    "unique_id": "never-paired",
    "name": "Attic",
    "alias": null,
    "address": "192.0.2.20",
    "http_port": 47989,
    "https_port": 0,
    "other_addresses": [],
    "other_http_ports": [],
    "pinned_address": null,
    "remote_address": null,
    "server_certificate": null,
    "mac": null,
    "wake_macs": [],
    "wake_broadcasts": [],
    "own_wake_macs": [],
    "manual": true,
    "quit_on_leave": [],
    "notices": [],
    "full_chroma": {
      "modes": null,
      "refused": false
    },
    "internet_play": null,
    "manual_endpoint": {
      "address": "192.0.2.20",
      "port": 47989
    }
  },
  {
    "unique_id": "pc#47989",
    "name": "Odd ID",
    "alias": null,
    "address": "192.0.2.30",
    "http_port": 47989,
    "https_port": 47984,
    "other_addresses": [],
    "other_http_ports": [],
    "pinned_address": null,
    "remote_address": null,
    "server_certificate": null,
    "mac": null,
    "wake_macs": [],
    "wake_broadcasts": [],
    "own_wake_macs": [],
    "manual": false,
    "quit_on_leave": [],
    "notices": [],
    "full_chroma": {
      "modes": null,
      "refused": false
    },
    "internet_play": null,
    "local_endpoint": {
      "address": "192.0.2.30",
      "port": 47989
    }
  }
]"#;

const HOST_META_8_0_1: &str = r#"{
  "hosts": {
    "never-paired": {
      "pinned_address": {
        "address": "192.0.2.21",
        "port": 48989
      }
    },
    "pc": {
      "notices": [
        "shown-once"
      ],
      "alias": "Living room"
    }
  },
  "imported_sources": [
    "HostNames"
  ]
}"#;

#[test]
fn an_upgrade_from_8_0_1_keeps_every_pc_its_pairing_and_its_names() {
    let dir = temp_dir("upgrade-801");
    let (listener, service) = service();
    let saved = HOSTS_8_0_1
        .replace("PORT", &service.shared.http_port.to_string())
        .replace(
            "CERT",
            &serde_json::to_string(fixture().certificate_pem()).unwrap(),
        );
    std::fs::write(dir.join("hosts.json"), &saved).unwrap();
    std::fs::write(dir.join("host_meta.json"), HOST_META_8_0_1).unwrap();
    std::fs::write(dir.join(".hosts_migrated"), "1\n").unwrap();

    // The same bytes come back: nothing is lost here, and 8.0.1 could read the file again.
    let store = super::HostStore::open(&dir);
    let before = store.all();
    store.save_records(&before).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("hosts.json")).unwrap(),
        saved
    );
    assert!(!dir.join("hosts.json.bad").exists());

    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    let ids = |mgr: &HostManager| {
        let mut ids: Vec<_> = mgr
            .snapshots()
            .iter()
            .map(|s| {
                (
                    s.entry.shared.unique_id.clone(),
                    s.entry.server_id().to_owned(),
                )
            })
            .collect();
        ids.sort();
        ids
    };
    let same = |id: &str| (id.to_owned(), id.to_owned());
    let expected = [same("never-paired"), same("pc"), same("pc#47989")];
    assert_eq!(ids(&mgr), expected);
    let desk = mgr.get_snapshot("pc").unwrap();
    assert!(desk.paired);
    assert_eq!(desk.alias.as_deref(), Some("Living room"));
    assert_eq!(desk.active_endpoint, service.local_endpoint);
    let attic = mgr.get_snapshot("never-paired").unwrap();
    assert!(!attic.paired);
    assert_eq!(
        attic.active_endpoint,
        EndpointSlot::new("192.0.2.21", 48989)
    );

    // The first poll after the upgrade finds the same PC, still paired, and makes no second one.
    let (https, tls) = tls_service(fixture(), [Some("pc")]);
    let http = serve(&listener, xml("pc", "Desk", https));
    assert!(mgr.poll_host("pc", true));
    http.join().unwrap();
    tls.join().unwrap();
    let polled = mgr.get_snapshot("pc").unwrap();
    assert_eq!(polled.state, HostReachState::Online);
    assert!(polled.paired);
    assert_eq!(ids(&mgr), expected);
    let after = store.all();
    assert_eq!(
        after[1..],
        before[1..],
        "the other PCs are left as they were"
    );
    assert_eq!(
        after[0].shared.server_certificate,
        before[0].shared.server_certificate
    );
    assert_eq!(after[0].remote_endpoint, before[0].remote_endpoint);
    assert_eq!(after[0].manual_endpoint, before[0].manual_endpoint);
    assert_eq!(after[0].shared.mac, before[0].shared.mac);
    assert_eq!(
        after[0].shared.own_wake_macs,
        before[0].shared.own_wake_macs
    );
    assert_eq!(
        after[0].shared.quit_on_leave,
        before[0].shared.quit_on_leave
    );
    assert_eq!(after[0].extra, before[0].extra);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn library_reloads_only_from_the_paired_pc_on_an_alternate_route() {
    use super::{
        client_pool::HostClientPool,
        library::{Library, LibraryTarget},
    };
    let pool = Arc::new(HostClientPool::new(Arc::new(fixture())));
    let (listener, entry) = service();
    let closed = entry.shared.http_port;
    drop(listener);
    let (stranger, wrong) = tls_service(fixture(), [Some("other")]);
    let (correct, good) = tls_bodies(
        fixture(),
        [Some("pc"), Some("apps")],
        "200 OK",
        |id, port| {
            if id == "pc" {
                xml(id, "Verified", port)
            } else {
                r#"<root status_code="200"><App><AppTitle>Alpha</AppTitle><ID>1</ID></App></root>"#
                    .into()
            }
        },
    );
    let candidate = |port| ProbeCandidate {
        slot: CandidateSlot::Local,
        address: "127.0.0.1".into(),
        port,
        https_port: port,
    };
    let identity = fixture();
    let target = |pinned| LibraryTarget {
        pool: &pool,
        server: "pc",
        cert: identity.certificate_der(),
        current: candidate(closed),
        pinned,
        second_screen: false,
        verify_current: false,
    };
    let mut library = Library::default();
    let read = library.begin();
    assert!(read.load(target(true), || panic!("manual route")).is_err());
    let (unknown, old) = service();
    unknown.set_nonblocking(true).unwrap();
    let mut reassigned = candidate(old.shared.http_port);
    reassigned.https_port = 0;
    let reply = read
        .load(target(false), || {
            vec![reassigned, candidate(stranger), candidate(correct)]
        })
        .unwrap();
    assert_eq!(
        unknown.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(reply.moved, Some(candidate(correct)));
    assert!(reply.xml.contains("Alpha"));
    wrong.join().unwrap();
    good.join().unwrap();
    library.cancel();
    assert!(matches!(
        read.load(target(false), || panic!()),
        Err(crate::http::Error::Cancelled)
    ));
}
