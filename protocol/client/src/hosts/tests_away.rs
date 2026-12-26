//! Away from home, over real sockets on loopback: the path over the internet runs beside the
//! rounds, and a paired PC gives its details for it through a VPN too.

use super::manager::HostManager;
use super::tests::{read_http_head, reply_http_xml, temp_dir};
use super::*;
use crate::http::ClientIdentity;
use crate::http::identity::tests::{fixture, fixture_other};
use crate::internet;
use nightjar_policy::away::PathFailure;
use nightjar_policy::hosts::{HostReachState, Whereabouts};
use std::net::{TcpListener, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(any(target_os = "linux", target_os = "windows"))]
#[path = "../../../traverse/src/tunnel/held.rs"]
mod held;

/// A port nothing listens on: it refuses at once.
fn closed_port() -> u16 {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    taken.local_addr().unwrap().port()
}

/// UDP ports nothing holds. A Rubylight that runs on this PC holds the usual ones, and Windows then
/// refuses them on every address.
fn free_media_ports() -> [u16; 4] {
    let taken = [(); 4].map(|()| UdpSocket::bind("127.0.0.1:0").unwrap());
    taken.map(|socket| socket.local_addr().unwrap().port())
}

/// A PC's reply for this device, whose rendezvous socket is at `endpoint`.
fn reply(endpoint: std::net::SocketAddr, session: [u8; 16], http: u16) -> String {
    let tcp = [http, closed_port(), closed_port()];
    reply_naming(endpoint, session, tcp, free_media_ports())
}

/// [`reply`] with all the PC's port numbers.
fn reply_naming(
    endpoint: std::net::SocketAddr,
    session: [u8; 16],
    [http, https, rtsp]: [u16; 3],
    [video, audio, control, mic]: [u16; 4],
) -> String {
    let hex = |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
    format!(
        r#"{{"version":1,"enabled":true,"secret":"{}","session":"{}","endpoints":["{endpoint}"],"ports":{{"http":{http},"https":{https},"rtsp":{rtsp},"video":{video},"audio":{audio},"control":{control},"mic":{mic}}}}}"#,
        hex(&[7; 32]),
        hex(&session),
    )
}

/// A manager away from home that knows one PC, whose own address refuses.
fn away(tag: &str, reply: String) -> (std::path::PathBuf, HostManager) {
    let dir = temp_dir(tag);
    let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
    mgr.set_stun_resolver(Arc::new(|_| None));
    let mut entry = HostEntry::default();
    entry.shared.unique_id = tag.into();
    entry.shared.internet_play = Some(reply);
    entry.local_endpoint = EndpointSlot::new("127.0.0.1", closed_port());
    entry.sync_shared_from_slots();
    mgr.upsert_tuple(entry);
    *mgr.inner.whereabouts.lock().unwrap() = Some(Whereabouts::Away);
    mgr.inner.polling_active.store(true, Ordering::Release);
    (dir, mgr)
}

/// The path is on its way from the first round, no round waits for it, and a PC that is off reads
/// as offline after as many rounds as ever.
#[test]
fn away_no_round_waits_for_the_path_and_the_third_reads_offline() {
    let _enabled = internet::test_lock_enabled(true);
    let id = "away-pc-off";
    let pc = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (dir, mgr) = away(id, reply(pc.local_addr().unwrap(), [1; 16], closed_port()));
    let began = Instant::now();
    for state in [
        HostReachState::Unknown,
        HostReachState::Unknown,
        HostReachState::Offline,
    ] {
        mgr.poll_host(id, true);
        assert!(internet::active(id) && !internet::waited_for(id));
        assert_eq!(mgr.get_snapshot(id).unwrap().state, state);
    }
    assert!(began.elapsed() < internet::PUNCH_WAIT / 4);
    let said = mgr.get_snapshot(id).unwrap().unreachable.unwrap();
    assert_eq!(internet::path_failure(&said), PathFailure::Looking);

    // The app closes: nothing goes on looking.
    mgr.stop_polling();
    assert!(!internet::active(id));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Android names the network it is on right after the app starts, which ends every path.
#[test]
fn a_network_named_again_right_after_the_start_costs_no_more_than_a_round() {
    let _enabled = internet::test_lock_enabled(true);
    let id = "away-network-named";
    let pc = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (dir, mgr) = away(id, reply(pc.local_addr().unwrap(), [1; 16], closed_port()));
    // During the first round, not after it: Windows takes two seconds to say that an address
    // refuses, and by then the path has asked its servers.
    std::thread::scope(|scope| {
        let first = scope.spawn(|| mgr.poll_host(id, true));
        while !internet::active(id) && !first.is_finished() {
            std::thread::yield_now();
        }
        assert!(internet::active(id));
        mgr.reset_network_state(true, 0);
    });
    assert!(!internet::active(id));
    mgr.poll_host(id, true);
    assert!(internet::active(id), "{:?}", internet::so_far(id));
    mgr.stop_polling();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The home address often stays silent away from home, and holds the round for seconds. The first
/// answer elsewhere ends the path at once, within the head start in which it asks nobody: at another
/// saved address, or at a forwarded port that only the PC's reply names.
#[test]
fn the_first_direct_answer_ends_the_path_while_the_home_address_stays_silent() {
    let _enabled = internet::test_lock_enabled(true);
    let endpoint = UdpSocket::bind("127.0.0.1:0").unwrap();
    for (id, saved) in [("away-saved", true), ("away-forwarded", false)] {
        // Takes the connection and never answers.
        let silent = TcpListener::bind("127.0.0.1:0").unwrap();
        let http = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = http.local_addr().unwrap().port();
        let beside = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&beside);
        std::thread::spawn(move || {
            for mut socket in http.incoming().map_while(Result::ok) {
                seen.fetch_or(internet::active(id), Ordering::AcqRel);
                reply_http_xml(
                    &mut socket,
                    &format!(
                        r#"<root status_code="200"><hostname>PC</hostname><uniqueid>{id}</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus></root>"#
                    ),
                );
            }
        });
        let mut details = reply(endpoint.local_addr().unwrap(), [1; 16], port);
        if !saved {
            details =
                details.replacen('{', r#"{"externalIpv4":"127.0.0.1","mappedPorts":true,"#, 1);
        }
        let (dir, mgr) = away(id, details);
        {
            let tuple = mgr.get_tuple(id).unwrap();
            let entry = &mut tuple.lock().unwrap().snapshot.entry;
            let home = silent.local_addr().unwrap().port();
            entry.local_endpoint = EndpointSlot::new("127.0.0.1", home);
            entry.manual_endpoint = saved
                .then(|| EndpointSlot::new("127.0.0.1", port))
                .flatten();
            entry.sync_shared_from_slots();
        }
        std::thread::scope(|scope| {
            let round = scope.spawn(|| mgr.poll_host(id, true));
            // Less than the silent address holds the round for.
            let deadline = Instant::now() + Duration::from_secs(5);
            while !beside.load(Ordering::Acquire) || internet::active(id) {
                assert!(
                    Instant::now() < deadline,
                    "{id}: {:?}",
                    internet::so_far(id)
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!round.is_finished(), "{id}");
            drop(silent);
        });
        let snap = mgr.get_snapshot(id).unwrap();
        assert_eq!(snap.state, HostReachState::Online, "{id}");
        assert_eq!(snap.active_endpoint.unwrap().port, port, "{id}");
        assert!(!internet::active(id), "{id}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A chosen address is the only one asked from then on.
#[test]
fn choosing_an_address_ends_the_path_beside_the_rounds() {
    let _enabled = internet::test_lock_enabled(true);
    let id = "away-pinned";
    let pc = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (dir, mgr) = away(id, reply(pc.local_addr().unwrap(), [1; 16], closed_port()));
    mgr.poll_host(id, true);
    assert!(internet::active(id));
    let chosen = EndpointSlot::new("127.0.0.1", closed_port());
    assert!(mgr.pin_address(id, chosen).unwrap());
    assert!(!internet::active(id));
    mgr.poll_host(id, true);
    assert!(!internet::active(id));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A single check has no rounds after it, so nothing runs beside it.
#[test]
fn a_check_without_polling_starts_no_path_beside_it() {
    let _enabled = internet::test_lock_enabled(true);
    let id = "away-one-check";
    let pc = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (dir, mgr) = away(id, reply(pc.local_addr().unwrap(), [1; 16], closed_port()));
    for (polling, paused) in [(false, false), (true, true)] {
        mgr.inner.polling_active.store(polling, Ordering::Release);
        mgr.inner.polling_paused.store(paused, Ordering::Release);
        mgr.poll_host(id, true);
        assert!(!internet::active(id));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The whole way: the path comes through beside the rounds, and the next one finds the PC on it
/// long before the PC would have read as offline.
#[test]
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn a_path_that_came_through_beside_the_rounds_brings_the_pc_online() {
    use rubylight_traverse::host::{Device, HostConfig, HostService};
    let _enabled = internet::test_lock_enabled(true);
    let id = "away-pc-on";
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = http.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut socket in http.incoming().map_while(Result::ok) {
            reply_http_xml(
                &mut socket,
                r#"<root status_code="200"><hostname>PC</hostname><uniqueid>away-pc-on</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>0</PairStatus></root>"#,
            );
        }
    });
    let host = HostService::start(HostConfig {
        ports: rubylight_traverse::record::Ports {
            http: port,
            ..Default::default()
        },
        service: "127.0.0.1".parse().unwrap(),
        per_device_source: false,
        bind: "127.0.0.1:0".parse().unwrap(),
        local_ipv6: Vec::new(),
        stun_servers: Vec::new(),
        bootstrap: Vec::new(),
    })
    .unwrap();
    host.set_devices(vec![Device {
        id: "a".into(),
        name: "Phone".into(),
        secret: [7; 32],
    }]);
    let saved_reply = reply(host.local_addr().unwrap(), host.session(), port);
    let (dir, mgr) = away(id, saved_reply.clone());

    // Windows takes two seconds to say that an address refuses. The path can be through by then, and
    // the first round already finds the PC on it.
    mgr.poll_host(id, true);
    let first = mgr.get_snapshot(id).unwrap().state;
    assert!(
        first == HostReachState::Unknown
            || (cfg!(windows)
                && first == HostReachState::Online
                && internet::connected(id).is_some()),
        "{first:?}"
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while internet::connected(id).is_none() {
        assert!(Instant::now() < deadline, "{:?}", internet::so_far(id));
        std::thread::sleep(Duration::from_millis(20));
    }
    mgr.poll_host(id, true);
    let snap = mgr.get_snapshot(id).unwrap();
    assert_eq!(snap.state, HostReachState::Online);
    assert_eq!(snap.internet_path.as_deref(), Some("punched"));
    let used = snap.active_endpoint.unwrap().address;
    assert!(nightjar_policy::hosts::is_tunnel_address(&used));
    // The PC is reached through it now: it is no longer one that runs beside.
    internet::end_beside(id);
    assert!(internet::waited_for(id));

    // A caller can still have yesterday's reply after the path has learned the new ports.
    let mut stale = crate::http::InternetPlay::parse(&saved_reply).unwrap();
    let live_https = stale.ports.https;
    stale.ports.http = port ^ 1;
    stale.ports.https = live_https ^ 1;
    let (http, https) =
        internet::punch_for_poll(id, &stale, internet::Tried::default(), None).unwrap();
    assert_eq!((http.port(), https), (port, live_https));

    // Home again, where the path in use still reads as connected: the PC's own address goes first.
    {
        let tuple = mgr.get_tuple(id).unwrap();
        let mut tuple = tuple.lock().unwrap();
        tuple.snapshot.state = HostReachState::Unknown;
        tuple.snapshot.active_endpoint = None;
        tuple.snapshot.entry.local_endpoint = EndpointSlot::new("127.0.0.1", port);
        tuple.snapshot.entry.sync_shared_from_slots();
    }
    assert!(internet::connected(id).is_some());
    mgr.poll_host(id, true);
    let snap = mgr.get_snapshot(id).unwrap();
    assert_eq!(snap.active_endpoint.unwrap().address, "127.0.0.1");
    internet::stop(id);
    host.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

/// This computer runs a program that holds the other PC's port numbers on every address, as a PC with
/// Rubylight does. The path comes through all the same: HTTP, HTTPS and the checks around a stream
/// reach the other PC, and what is known and saved of it keeps its own numbers.
#[test]
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn a_path_reaches_the_pc_beside_a_program_that_holds_its_port_numbers() {
    use rubylight_traverse::host::{Device, HostConfig, HostService};
    let _enabled = internet::test_lock_enabled(true);
    let id = "away-beside-rubylight";
    let here = held::Held::a_pcs(8);
    let (tcp, udp) = (here.tcp_ports(), here.udp_ports());
    let tcp: [u16; 3] = tcp.try_into().unwrap();
    let [http, https, _] = tcp;
    let pc = pc(id, &fixture(), true, String::new(), Some(https));
    let host = HostService::start(HostConfig {
        ports: rubylight_traverse::record::Ports {
            http: pc.http,
            https: pc.https,
            ..Default::default()
        },
        service: "127.0.0.1".parse().unwrap(),
        per_device_source: false,
        bind: "127.0.0.1:0".parse().unwrap(),
        local_ipv6: Vec::new(),
        stun_servers: Vec::new(),
        bootstrap: Vec::new(),
    })
    .unwrap();
    host.set_devices(vec![Device {
        id: "a".into(),
        name: "Laptop".into(),
        secret: [7; 32],
    }]);
    let rendezvous = host.local_addr().unwrap();
    let details = reply_naming(rendezvous, host.session(), tcp, udp.try_into().unwrap());
    let (dir, mgr) = away(id, details);
    let saved = {
        let tuple = mgr.get_tuple(id).unwrap();
        let entry = &mut tuple.lock().unwrap().snapshot.entry;
        entry.shared.server_certificate = Some(fixture().certificate_pem().to_owned());
        entry.slots()
    };

    let deadline = Instant::now() + Duration::from_secs(20);
    while mgr.get_snapshot(id).unwrap().state != HostReachState::Online {
        assert!(Instant::now() < deadline, "{:?}", internet::so_far(id));
        mgr.poll_host(id, true);
        std::thread::sleep(Duration::from_millis(20));
    }
    let snap = mgr.get_snapshot(id).unwrap();
    assert_eq!(snap.internet_path.as_deref(), Some("punched"));
    assert!(snap.paired);
    let used = snap.active_endpoint.unwrap();
    assert!(nightjar_policy::hosts::is_tunnel_address(&used.address));
    assert_eq!(used.port, http);
    assert_eq!(snap.entry.shared.https_port, https);
    assert_eq!(snap.entry.slots(), saved);
    let asked = pc.asked.lock().unwrap().clone();
    assert!(
        asked.iter().any(|line| line.contains("/serverinfo")),
        "{asked:?}"
    );

    let before = pc.connections.load(Ordering::Acquire);
    let at = std::net::SocketAddr::new(used.address.parse().unwrap(), http);
    assert_eq!(crate::route::route_problem(&used.address, http), None);
    assert_eq!(
        crate::host_loss::probe_round(at, None),
        crate::host_loss::Round::Answered
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while pc.connections.load(Ordering::Acquire) < before + 2 {
        assert!(Instant::now() < deadline, "a check did not reach the PC");
        std::thread::sleep(Duration::from_millis(5));
    }
    internet::stop(id);
    host.stop();
    let _ = std::fs::remove_dir_all(&dir);
}

/// A PC on loopback with `identity`'s certificate that notes what it is asked over HTTPS.
struct Pc {
    http: u16,
    https: u16,
    /// Those that reached its HTTP port.
    #[cfg_attr(
        not(any(target_os = "linux", target_os = "windows")),
        expect(dead_code, reason = "only the test beside another program counts them")
    )]
    connections: Arc<AtomicUsize>,
    asked: Arc<Mutex<Vec<String>>>,
}

/// `named` is the HTTPS port in its replies, where that is not the one it listens on: a device reaches
/// it through a path.
fn pc(
    id: &str,
    identity: &ClientIdentity,
    paired: bool,
    details: String,
    named: Option<u16>,
) -> Pc {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    use std::io::{Read, Write};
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
    let (http, https) = (
        TcpListener::bind("127.0.0.1:0").unwrap(),
        TcpListener::bind("127.0.0.1:0").unwrap(),
    );
    let ports = (
        http.local_addr().unwrap().port(),
        https.local_addr().unwrap().port(),
    );
    let info = move |id: &str, paired: bool| {
        format!(
            r#"<root status_code="200"><hostname>PC</hostname><uniqueid>{id}</uniqueid><state>MJ_SERVER_FREE</state><PairStatus>{}</PairStatus><HttpsPort>{}</HttpsPort><RustHostInternetPlayVersion>1</RustHostInternetPlayVersion></root>"#,
            u8::from(paired),
            named.unwrap_or(ports.1)
        )
    };
    let (plain, pinned) = (info(id, false), info(id, paired));
    let connections = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&connections);
    std::thread::spawn(move || {
        for mut socket in http.incoming().map_while(Result::ok) {
            counted.fetch_add(1, Ordering::AcqRel);
            let _ = read_http_head(&mut socket);
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{plain}",
                plain.len()
            );
        }
    });
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&asked);
    std::thread::spawn(move || {
        for socket in https.incoming().map_while(Result::ok) {
            let _ = socket.set_read_timeout(Some(Duration::from_secs(5)));
            let session = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
            let mut tls = rustls::StreamOwned::new(session, socket);
            let (mut head, mut byte) = (Vec::new(), [0u8; 1]);
            while !head.ends_with(b"\r\n\r\n") && matches!(tls.read(&mut byte), Ok(1)) {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head);
            let Some(line) = head.lines().next().filter(|line| !line.is_empty()) else {
                continue;
            };
            let (kind, body) = if line.contains("internet-play/v1") {
                ("application/json", &details)
            } else {
                ("application/xml", &pinned)
            };
            noted.lock().unwrap().push(line.to_owned());
            let _ = write!(
                tls,
                "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            tls.conn.send_close_notify();
            let _ = tls.flush();
        }
    });
    Pc {
        http: ports.0,
        https: ports.1,
        connections,
        asked,
    }
}

/// Only the PC this device is paired with is asked for its details, only over its certificate, and
/// through a VPN as at home. A wrong or an unpaired PC is not asked and nothing of it is kept.
#[test]
fn a_paired_pc_gives_its_details_through_a_vpn_and_no_other_does() {
    let _enabled = internet::test_lock_enabled(true);
    let endpoint = "203.0.113.5:40000".parse().unwrap();
    let details = reply(endpoint, [1; 16], 47989);
    let cases: [(&str, bool, Option<ClientIdentity>, bool, bool); 5] = [
        ("through a VPN", true, Some(fixture()), true, true),
        ("at a public address", false, Some(fixture()), true, false),
        (
            "another certificate",
            true,
            Some(fixture_other()),
            true,
            false,
        ),
        (
            "no longer paired there",
            true,
            Some(fixture()),
            false,
            false,
        ),
        ("never paired", true, None, true, false),
    ];
    for (n, (what, vpn, pinned, paired, gets)) in cases.into_iter().enumerate() {
        let id = format!("vpn-pc-{n}");
        let pc = pc(&id, &fixture(), paired, details.clone(), None);
        let dir = temp_dir(&id);
        let mgr = HostManager::open(&dir, Some(Arc::new(fixture()))).unwrap();
        mgr.set_stun_resolver(Arc::new(|_| None));
        mgr.inner.loopback_is_vpn.store(vpn, Ordering::Release);
        let mut entry = HostEntry::default();
        entry.shared.unique_id.clone_from(&id);
        entry.shared.https_port = pc.https;
        entry.shared.server_certificate = pinned.map(|of| of.certificate_pem().to_owned());
        entry.manual_endpoint = EndpointSlot::new("127.0.0.1", pc.http);
        entry.sync_shared_from_slots();
        mgr.upsert_tuple(entry);

        mgr.poll_host(&id, true);
        let kept = mgr.get_snapshot(&id).unwrap().entry.shared.internet_play;
        let asked = pc.asked.lock().unwrap();
        let for_details = asked.iter().any(|line| line.contains("internet-play"));
        assert_eq!(for_details, gets, "{what}: {asked:?}");
        assert_eq!(kept, gets.then(|| details.clone()), "{what}: {asked:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
