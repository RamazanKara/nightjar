//! PCs that swapped addresses, and other networks that use the same ones.

use super::classic_and_links::PEM;
use super::poll::stranger_at;
use super::*;

const HERE: &str = "192.0.2.1";
const ELSEWHERE: &str = "192.0.2.2";

fn pc(server: &str, address: &str) -> HostRecord {
    HostRecord {
        unique_id: server.into(),
        name: server.into(),
        address: address.into(),
        server_certificate: Some(PEM.into()),
        ..Default::default()
    }
}

/// These PCs, none of which answered its last poll.
fn away(records: Vec<HostRecord>) -> Hosts {
    let mut hosts = Hosts::without_discovery(records, Arc::new(|| {}));
    for host in &mut hosts.list {
        host.reach = Reach::Offline;
    }
    hosts
}

/// The check of the PC `id` found `server` at these addresses instead.
fn stranger_answers(hosts: &mut Hosts, id: u64, server: &str, addresses: &[&str]) {
    let source = hosts.get(id).unwrap();
    let seq = source.poll_seq;
    let mut selection = hosts.selection(Some(source), source.record.server_id());
    selection.strangers = addresses
        .iter()
        .map(|address| Stranger {
            address: (*address).into(),
            server: server.into(),
            name: "Den".into(),
        })
        .collect();
    send(hosts, selection.checked(Event::LanMiss { id, seq }));
}

fn no_answer(hosts: &mut Hosts, id: u64) {
    let host = hosts.get(id).unwrap();
    let event = Event::Info {
        id,
        seq: host.info_seq + 1,
        address: host.record.address.clone(),
        path: InfoPath::Plain,
        result: Err("The PC did not answer.".into()),
    };
    send(hosts, event);
}

#[test]
fn an_announcement_goes_to_the_listed_pc_that_answered_it() {
    let mut hosts = away(vec![pc("desk", HERE), pc("den", ELSEWHERE)]);
    let (desk, den) = (hosts.list[0].id, hosts.list[1].id);
    sight(&mut hosts, "Den", HERE, 0);
    assert_eq!(hosts.get(desk).unwrap().announced, [HERE]);

    stranger_answers(&mut hosts, desk, "den", &[HERE]);
    assert_eq!(hosts.list.len(), 2, "no card of its own for a listed PC");
    assert!(hosts.get(desk).unwrap().announced.is_empty());
    assert_eq!(hosts.get(den).unwrap().announced, [HERE]);
    assert_eq!(hosts.get(den).unwrap().record.address, ELSEWHERE, "a hint");

    // Its own answer moves it. Both are saved there now, and the next announcement is not
    // taken for the PC that left.
    let answer = Event::Info {
        id: den,
        seq: 1,
        address: HERE.into(),
        path: InfoPath::Pinned,
        result: Ok(Box::new(native_info_of("den", true))),
    };
    send(&mut hosts, answer);
    assert_eq!(hosts.get(den).unwrap().record.address, HERE);
    sight(&mut hosts, "Den", HERE, 0);
    assert!(hosts.get(desk).unwrap().announced.is_empty());
    assert_eq!(hosts.get(desk).unwrap().record, pc("desk", HERE));
}

#[test]
fn a_device_that_changes_its_answer_is_not_passed_back() {
    let mut hosts = away(vec![pc("desk", HERE), pc("den", ELSEWHERE)]);
    let (desk, den) = (hosts.list[0].id, hosts.list[1].id);
    for _ in 0..2 {
        sight(&mut hosts, "Den", HERE, 0);
        assert_eq!(hosts.get(desk).unwrap().announced, [HERE], "announced");
        stranger_answers(&mut hosts, desk, "den", &[HERE]);
        stranger_answers(&mut hosts, den, "desk", &[HERE]);
        assert!(hosts.list.iter().all(|h| h.announced.is_empty()));
    }
    assert_eq!(hosts.list.len(), 2);
}

/// Another PC may only be starting where one that is met elsewhere was announced.
#[test]
fn an_answer_from_elsewhere_leaves_the_announced_address_for_a_few_more_polls() {
    let mut desk = pc("desk", ELSEWHERE);
    desk.other_addresses = vec![HERE.into()];
    let mut hosts = away(vec![desk]);
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info_of("desk", true));
    sight(&mut hosts, "Den", HERE, 0);
    for _ in 0..ANNOUNCED_POLLS {
        info_lands(&mut hosts, id, native_info_of("desk", true));
        assert_eq!(hosts.list[0].announced, [HERE]);
        assert_eq!(hosts.list[0].record.address, ELSEWHERE);
    }
    info_lands(&mut hosts, id, native_info_of("desk", true));
    assert!(hosts.list[0].announced.is_empty(), "not for ever");

    // Met where it was announced, it was the PC itself, with all of its addresses.
    let addresses = vec![HERE.parse().unwrap(), "fd00::7".parse().unwrap()];
    hosts.apply_discovery("Desk".into(), addresses, 0);
    assert_eq!(hosts.list[0].announced, [HERE, "fd00::7"]);
    let answer = Event::Info {
        id,
        seq: hosts.list[0].info_seq + 1,
        address: HERE.into(),
        path: InfoPath::Pinned,
        result: Ok(Box::new(native_info_of("desk", true))),
    };
    send(&mut hosts, answer);
    assert!(hosts.list[0].announced.is_empty());
    assert_eq!(hosts.list[0].record.address, HERE);
}

#[test]
fn an_unknown_pc_at_a_saved_address_joins_the_list_once() {
    for pinned in [false, true] {
        let mut desk = pc("desk", HERE);
        desk.pinned_address = pinned.then(|| HERE.into());
        let mut hosts = away(vec![desk.clone()]);
        let id = hosts.list[0].id;
        let announce = |hosts: &mut Hosts| {
            let addresses = vec![HERE.parse().unwrap(), "fd00::7".parse().unwrap()];
            hosts.apply_discovery("Den".into(), addresses, 0);
        };
        announce(&mut hosts);
        assert_eq!(hosts.list.len(), 1);
        stranger_answers(&mut hosts, id, "den", &[HERE, "fd00::7"]);
        assert_eq!(hosts.list.len(), 2, "pinned: {pinned}");
        let found = hosts.list[1].id;
        let record = &hosts.list[1].record;
        assert_eq!(
            (record.name.as_str(), record.address.as_str()),
            ("Den", HERE)
        );
        assert_eq!(record.other_addresses, ["fd00::7"]);

        // Announced again before and after it said who it is.
        announce(&mut hosts);
        stranger_answers(&mut hosts, id, "den", &[HERE]);
        info_lands(&mut hosts, found, native_info_of("den", false));
        announce(&mut hosts);
        assert_eq!(hosts.list.len(), 2);
        assert_eq!(hosts.list[0].record, desk);
        assert_eq!(hosts.list[1].record.server_id(), "den");
    }
}

/// A PC that was set up again is another one to Nightjar until the user says so. It then has the
/// controller remaps made for it before, beside those it got since.
#[test]
fn a_pc_set_up_again_gets_its_controller_remaps_back() {
    let remaps = |json| serde_json::from_value(json).unwrap();
    let mut before = pc("before", HERE);
    let mut since = pc("since", ELSEWHERE);
    (before.name, since.name) = ("Desk".into(), "Desk".into());
    before.controller_maps = remaps(serde_json::json!({
        "pc": { "usb:1": { "b16": 1 } },
        "id:7": { "usb:1": { "b17": "own" } },
    }));
    since.controller_maps = remaps(serde_json::json!({ "pc": { "usb:1": { "b16": 2 } } }));
    let mut hosts = away(vec![before, since]);
    let (old, new) = (hosts.list[0].id, hosts.list[1].id);
    assert_eq!(hosts.take_over(old, new), None, "nobody else answers there");
    hosts.get_mut(old).unwrap().error = Some(ANOTHER_PC_ANSWERS.into());
    assert!(hosts.take_over(old, new).is_some());
    let both = remaps(serde_json::json!({
        "pc": { "usb:1": { "b16": 2 } },
        "id:7": { "usb:1": { "b17": "own" } },
    }));
    assert_eq!(hosts.get(new).unwrap().record.controller_maps, both);
}

/// A PC on this computer that answers as `server`, named `name`. Returns its port.
fn answers_as(server: &str, name: &str) -> u16 {
    use std::io::{BufRead, BufReader, Write};

    let body = format!(
        r#"<root status_code="200"><hostname>{name}</hostname><uniqueid>{server}</uniqueid><PairStatus>0</PairStatus><state>MJ_SERVER_FREE</state></root>"#
    );
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for client in socket.incoming() {
            let mut client = client.unwrap();
            let mut reader = BufReader::new(client.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) && !line.ends_with("\r\n\r\n") {}
            let _ = write!(
                client,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

fn unpaired(server: &str, address: &str, port: u16) -> HostRecord {
    HostRecord {
        http_port: port,
        server_certificate: None,
        ..pc(server, address)
    }
}

/// These PCs, asked over the network, and what tells that an answer is in.
fn asked(records: Vec<HostRecord>) -> (Hosts, Receiver<()>) {
    let (wake, ready) = channel();
    let mut hosts = Hosts::without_discovery(
        records,
        Arc::new(move || {
            let _ = wake.send(());
        }),
    );
    hosts.set_identity(Arc::new(ClientIdentity::generate().unwrap()));
    (hosts, ready)
}

fn drain_until(hosts: &mut Hosts, ready: &Receiver<()>, done: impl Fn(&Hosts) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done(hosts) {
        let left = deadline.saturating_duration_since(Instant::now());
        ready.recv_timeout(left).expect("the PCs are checked");
        hosts.drain(&egui::Context::default());
    }
}

/// Real checks over HTTP: the PC that is found there moves, the one that is not keeps its place.
#[test]
fn a_pc_at_another_ones_old_address_is_found_by_its_announcement() {
    let port = answers_as("den", "Den");
    // On another network with the same addresses the saved PC still reads as online at first.
    for reach in [Reach::Offline, Reach::Online] {
        let (mut hosts, ready) = asked(vec![
            unpaired("desk", "127.0.0.1", port),
            unpaired("den", "127.0.0.2", port),
        ]);
        hosts.list[0].reach = reach;
        hosts.list[1].reach = Reach::Offline;
        sight(&mut hosts, "Den", "127.0.0.1", port);
        if reach == Reach::Online {
            // As far as anyone can tell its own announcement, so it waits for the next poll.
            assert!(hosts.list.iter().all(|h| h.last_poll.is_none()));
            hosts.poll(true, None);
        }
        drain_until(&mut hosts, &ready, |hosts| {
            hosts.list[0].reach == Reach::Offline && hosts.list[1].reach == Reach::Online
        });
        assert_eq!(hosts.list.len(), 2);
        assert_eq!(hosts.list[0].record.server_id(), "desk");
        assert_eq!(hosts.list[1].record.address, "127.0.0.1");
    }

    // A paired PC's check ends at the other certificate. Who has it is asked over HTTP.
    let saved = |server: &str| HostRecord {
        server_certificate: Some(PEM.into()),
        ..unpaired(server, "127.0.0.1", port)
    };
    let identity = Arc::new(ClientIdentity::generate().unwrap());
    let client = client_for(&identity, &unpaired("desk", "127.0.0.1", port), "127.0.0.1").unwrap();
    let mismatch = Err(nightjar_core::http::Error::CertificateMismatch);
    let met = stranger_at(&client, &mismatch, &saved("desk")).unwrap();
    assert_eq!(
        (met.unique_id.as_str(), met.hostname.as_str()),
        ("den", "Den")
    );
    // The same server ID with another certificate is no other PC: it was set up again.
    assert!(stranger_at(&client, &mismatch, &saved("den")).is_none());
}

/// A check ends once the PC itself answers. Who answers after that is taken in by the next one.
#[test]
fn a_pc_that_answers_too_late_for_one_check_is_found_by_the_next() {
    let port = answers_as("desk", "Desk");
    let mut desk = unpaired("desk", "127.0.0.1", port);
    desk.other_addresses = vec![HERE.into()];
    let (mut hosts, ready) = asked(vec![desk]);
    let host = &mut hosts.list[0];
    host.reach = Reach::Online;
    host.announce(vec![HERE.into()], false);
    host.strangers.lock().unwrap().push(Stranger {
        address: HERE.into(),
        server: "den".into(),
        name: "Den".into(),
    });
    hosts.poll(true, None);
    drain_until(&mut hosts, &ready, |hosts| hosts.list.len() == 2);
    let den = &hosts.list[1].record;
    assert_eq!((den.name.as_str(), den.address.as_str()), ("Den", HERE));
    assert!(hosts.list[0].strangers.lock().unwrap().is_empty());
}

#[test]
fn an_address_a_known_pc_has_left_adds_the_pc_that_answers_there() {
    let mut hosts = away(vec![pc("desk", HERE)]);
    let desk = hosts.list[0].id;
    let added = hosts.add_manual(HERE, None);
    assert_ne!(added, desk);
    assert_eq!(hosts.add_manual(HERE, None), added, "asked for twice");
    assert_eq!(hosts.records(), [pc("desk", HERE)], "not saved unanswered");

    info_lands(&mut hosts, added, native_info_of("den", false));
    assert_eq!(hosts.canonical_id(added), added);
    let saved = hosts.records();
    assert_eq!(saved[0], pc("desk", HERE), "still paired, as it was");
    assert_eq!(
        (saved[1].server_id(), saved[1].address.as_str()),
        ("den", HERE)
    );
}

#[test]
fn an_added_address_that_stays_silent_or_is_the_known_pc_leaves_one_card() {
    for answers in [false, true] {
        let mut hosts = away(vec![pc("desk", HERE)]);
        let desk = hosts.list[0].id;
        // Typed right after the start, before the listed PC was asked.
        hosts.list[0].reach = Reach::Unknown;
        let added = hosts.add_typed(HERE, None);
        assert_ne!(added, desk);
        if answers {
            info_lands(&mut hosts, added, native_info_of("desk", true));
        } else {
            no_answer(&mut hosts, added);
        }
        assert_eq!(hosts.list.len(), 1, "answers: {answers}");
        assert_eq!(hosts.canonical_id(added), desk);
        let record = &hosts.list[0].record;
        assert!(record.manual && record.server_certificate.is_some());
        assert_eq!(hosts.records().len(), 1);
    }
}

#[test]
fn a_known_pc_that_is_at_the_address_is_added_at_once() {
    let mut hosts = away(vec![pc("desk", HERE), pc("den", HERE)]);
    let (desk, den) = (hosts.list[0].id, hosts.list[1].id);
    hosts.list[1].reach = Reach::Online;
    assert_eq!(
        hosts.add_manual(HERE, None),
        den,
        "the one that answers there"
    );
    assert_eq!(hosts.add_typed(HERE, None), den);
    // A link to it with another certificate is refused, whoever else is listed there.
    let link = PairingUri {
        host: HERE.into(),
        port: DEFAULT_HTTP_PORT,
        otp: "4821".into(),
        passphrase: "hunter2".into(),
        unique_id: "den".into(),
        cert_sha256: [9; 32],
        name: "Den".into(),
    };
    assert_eq!(hosts.add_linked(&link), den);
    // An address from the command line, before any PC was asked.
    hosts.list[0].reach = Reach::Unknown;
    hosts.list[1].reach = Reach::Offline;
    assert_eq!(hosts.add_manual(HERE, None), desk);
    assert_eq!(hosts.list.len(), 2);
}

/// The router gives the PC an address before the device that had it has left the network.
#[test]
fn an_announcement_with_the_pcs_own_ipv6_address_stays_with_it() {
    let mut desk = pc("desk", ELSEWHERE);
    desk.other_addresses = vec!["fd00::7".into()];
    let mut hosts = away(vec![desk]);
    let id = hosts.list[0].id;
    let addresses = vec![HERE.parse().unwrap(), "fd00::7".parse().unwrap()];
    hosts.apply_discovery("Desk".into(), addresses, 0);
    stranger_answers(&mut hosts, id, "den", &[HERE]);
    assert_eq!(hosts.list.len(), 1);
    assert_eq!(
        hosts.list[0].announced,
        [HERE, "fd00::7"],
        "asked there again"
    );
    // Unless the other PC answers at that one too.
    stranger_answers(&mut hosts, id, "den", &[HERE, "fd00::7"]);
    assert_eq!(hosts.list.len(), 2);
    assert!(hosts.list[0].announced.is_empty());
}

/// A check over the internet can take half a minute to fail. The PC is back meanwhile.
#[test]
fn an_older_failed_check_does_not_take_a_pc_offline_that_answered_as_a_new_one() {
    let mut hosts = away(vec![pc("desk", HERE)]);
    let id = hosts.list[0].id;
    let host = &mut hosts.list[0];
    (host.poll_seq, host.background_poll) = (1, Some(1));
    (host.polling, host.checking) = (true, true);
    let added = hosts.add_typed(HERE, None);
    assert_ne!(added, id);
    let answer = Event::Info {
        id: added,
        seq: 1,
        address: HERE.into(),
        path: InfoPath::Pinned,
        result: Ok(Box::new(native_info_of("desk", true))),
    };
    send(&mut hosts, answer);
    assert_eq!(hosts.list.len(), 1);
    let host = &hosts.list[0];
    assert_eq!((host.reach, host.checking), (Reach::Online, false));
    assert!(
        !host.latest_poll().paired,
        "the answer was to a different card's poll"
    );
    let late = Event::Info {
        id,
        seq: 1,
        address: HERE.into(),
        path: InfoPath::Plain,
        result: Err("The PC did not answer.".into()),
    };
    send(&mut hosts, late);
    let host = &hosts.list[0];
    assert_eq!(host.reach, Reach::Online);
    assert!(
        !host.polling && host.background_poll.is_none(),
        "asked again when due"
    );
    hosts.list[0].poll_seq += 1;
    assert!(!hosts.list[0].latest_poll().paired, "still waiting");
    info_lands(&mut hosts, id, native_info_of("desk", true));
    assert!(hosts.list[0].latest_poll().paired);
}

/// A router that gives the PC another address every day: each poll and each wake asks all the
/// addresses that are kept.
#[test]
fn a_pc_that_moves_every_day_keeps_its_last_addresses_and_the_ones_typed_for_it() {
    let mut desk = pc("desk", "192.168.1.1");
    // A name, Tailscale, and WireGuard with a private network of its own.
    let typed = ["desk.example.net", "100.101.102.103", "10.8.0.2", "fd12::2"].map(String::from);
    desk.other_addresses = typed.to_vec();
    let mut hosts = away(vec![desk]);
    let id = hosts.list[0].id;
    for day in 2..=100 {
        let event = Event::Info {
            id,
            seq: hosts.get(id).unwrap().info_seq + 1,
            address: format!("192.168.1.{day}"),
            path: InfoPath::Pinned,
            result: Ok(Box::new(native_info_of("desk", true))),
        };
        send(&mut hosts, event);
    }
    let record = &hosts.get(id).unwrap().record;
    assert_eq!(record.address, "192.168.1.100");
    let last = (96..=99).map(|day| format!("192.168.1.{day}"));
    let kept: Vec<String> = typed.into_iter().chain(last).collect();
    assert_eq!(record.other_addresses, kept);
}

#[test]
fn a_pc_paired_again_is_compared_once_its_network_adapters_are_read() {
    let mut old = pc("old", HERE);
    old.wake_macs = vec!["00:1a:2b:3c:4d:5e".into()];
    let mut hosts = away(vec![old, pc("new", ELSEWHERE)]);
    let (old, new) = (hosts.list[0].id, hosts.list[1].id);
    let answer = |paired: u8| {
        let xml = format!(
            "<root status_code=\"200\"><hostname>PC</hostname><uniqueid>new</uniqueid>\
             <PairStatus>{paired}</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>"
        );
        ServerInfo::parse(&xml, 47989).unwrap()
    };
    for (info, may) in [
        (answer(0), true),
        (answer(1), false),
        (native_info_of("new", true), true),
    ] {
        hosts.list[1].info = Some(info);
        assert_eq!(hosts.list[1].may_list_adapters(), may);
    }
    assert!(hosts.adapters_unread(old, new), "nothing read yet");
    native_lands(&mut hosts, new, native_caps(&[feature::WAKE], false));
    assert!(
        hosts.adapters_unread(old, new),
        "it lists adapters, but the read failed"
    );
    hosts.list[1].record.wake_macs = vec!["00:1a:2b:3c:4d:5f".into()];
    assert!(!hosts.adapters_unread(old, new));

    hosts.list[1].record.wake_macs.clear();
    let mut without = native_caps(&[], false);
    without.capabilities.features.retain(|f| f != feature::WAKE);
    hosts.list[1].native.capabilities = Some(without);
    assert!(!hosts.adapters_unread(old, new), "it never lists them");
}

#[test]
fn a_pc_that_only_used_the_address_once_does_not_take_the_place_of_its_card() {
    // Two PCs that swapped addresses: `old` is off, and the other one answers where it is now.
    let mut other = pc("other", ELSEWHERE);
    other.other_addresses = vec![HERE.into()];
    let mut hosts = away(vec![other, pc("old", HERE)]);
    let (other, old) = (hosts.list[0].id, hosts.list[1].id);
    assert!(!hosts.answers_at_address_of(other, old), "it is away");
    hosts.list[0].reach = Reach::Online;
    assert!(!hosts.answers_at_address_of(other, old), "it is elsewhere");

    hosts.list[0].record.address = HERE.into();
    assert!(hosts.answers_at_address_of(other, old));
}

/// `desk` with a new certificate: HTTP names its HTTPS port, where another certificate answers.
/// Returns its port, and what it was asked over HTTP.
fn renewed_desk() -> (u16, Arc<Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Write};

    let listen = || std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let new = ClientIdentity::generate().unwrap();
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![new.certificate_der().to_vec().into()],
        rustls::pki_types::PrivatePkcs8KeyDer::from(new.private_key_pkcs8().to_vec()).into(),
    )
    .unwrap();
    let config = Arc::new(config);
    let https = listen();
    let https_port = https.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for client in https.incoming() {
            let mut client = client.unwrap();
            let mut tls = rustls::ServerConnection::new(config.clone()).unwrap();
            while tls.is_handshaking() && tls.complete_io(&mut client).is_ok() {}
        }
    });
    let body = format!(
        r#"<root status_code="200"><hostname>Desk</hostname><appversion>7.1.431.0</appversion><uniqueid>desk</uniqueid><HttpsPort>{https_port}</HttpsPort><PairStatus>0</PairStatus><paired>0</paired><state>SUNSHINE_SERVER_FREE</state></root>"#
    );
    let http = listen();
    let port = http.local_addr().unwrap().port();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    std::thread::spawn(move || {
        for client in http.incoming() {
            let mut client = client.unwrap();
            let mut reader = BufReader::new(client.try_clone().unwrap());
            let mut first = String::new();
            let _ = reader.read_line(&mut first);
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 0) && !line.ends_with("\r\n\r\n") {}
            log.lock().unwrap().push(first);
            let _ = write!(
                client,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (port, asked)
}

/// The saved `desk`, whose check met its new certificate.
fn desk_with_a_new_certificate() -> (Hosts, Receiver<()>, u64, Arc<Mutex<Vec<String>>>) {
    let (port, asked_for) = renewed_desk();
    let mut desk = pc("desk", "127.0.0.1");
    desk.http_port = port;
    desk.alias = Some("Living room".into());
    desk.own_wake_macs = vec!["00:1a:2b:3c:4d:5e".into()];
    let (mut hosts, ready) = asked(vec![desk]);
    let id = hosts.list[0].id;
    // The HTTPS port is learned from an answer.
    hosts.list[0].record.https_port = client_for(
        &ClientIdentity::generate().unwrap().into(),
        &unpaired("desk", "127.0.0.1", port),
        "127.0.0.1",
    )
    .unwrap()
    .server_info_http(true)
    .unwrap()
    .https_port;
    hosts.poll(true, None);
    drain_until(&mut hosts, &ready, |hosts| {
        hosts.list[0].reach == Reach::Offline
    });
    assert_eq!(hosts.list[0].error.as_deref(), Some(ANOTHER_PC_ANSWERS));
    (hosts, ready, id, asked_for)
}

/// "Pair again" for a PC that kept its ID and got a new certificate: it pairs on its own card,
/// whose old pin stays until the new pairing is through and whose settings stay for good.
#[test]
fn a_pc_with_a_new_certificate_is_paired_again_on_its_own_card() {
    let (mut hosts, ready, id, asked_for) = desk_with_a_new_certificate();
    assert!(!hosts.renewed(id), "nobody asked for it");
    let before = hosts.list[0].record.clone();
    let (address, port) = (before.address.clone(), before.http_port);
    let added = hosts.add_typed(&address, Some(port));
    assert_ne!(added, id);
    drain_until(&mut hosts, &ready, |hosts| {
        hosts.canonical_id(added) == id && hosts.polling_seq(id).is_none()
    });
    assert!(hosts.renewed(id));
    assert_eq!(hosts.list.len(), 1);
    assert_eq!(
        hosts.list[0].record.server_certificate,
        before.server_certificate
    );

    // The PIN is asked for on the PC. It does not take it here, so the old pairing stays.
    hosts.pair(id, "1234".into(), None);
    let request = hosts.pairing_generation;
    drain_until(&mut hosts, &ready, |hosts| hosts.pairing.is_none());
    assert!(
        asked_for
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("/pair")),
        "it was asked to pair: {asked_for:?}"
    );
    assert_eq!(
        hosts.list[0].record.server_certificate,
        before.server_certificate
    );

    let new = ClientIdentity::generate().unwrap();
    let paired = Event::Paired {
        id,
        request,
        result: Ok(new.certificate_pem().into()),
    };
    send(&mut hosts, paired);
    let record = &hosts.list[0].record;
    assert_eq!(
        record.server_certificate.as_deref(),
        Some(new.certificate_pem())
    );
    assert_eq!(record.alias, before.alias);
    assert_eq!(record.own_wake_macs, before.own_wake_macs);
    assert!(!hosts.renewed(id));
}

/// Another PC that answers there is no reason to pair the card of the one that left.
#[test]
fn a_different_pc_at_the_address_is_not_the_old_one_renewed() {
    let mut hosts = away(vec![pc("desk", HERE)]);
    let desk = hosts.list[0].id;
    let added = hosts.add_typed(HERE, None);
    info_lands(&mut hosts, added, native_info_of("den", false));
    assert!(!hosts.renewed(desk) && !hosts.renewed(added));
    assert_eq!(hosts.list.len(), 2);
}

#[test]
fn unpair_lets_go_of_a_pc_with_a_new_certificate_and_says_so() {
    // Also where its card does not show the new certificate yet.
    for noticed in [true, false] {
        let (mut hosts, ready, id, _) = desk_with_a_new_certificate();
        if !noticed {
            hosts.list[0].reach = Reach::Online;
            hosts.list[0].error = None;
        }
        let before = hosts.list[0].record.clone();
        hosts.unpair(id).unwrap();
        let mut said = None;
        let deadline = Instant::now() + Duration::from_secs(20);
        while said.is_none() {
            ready
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("the PC is asked");
            said = hosts
                .drain(&egui::Context::default())
                .0
                .into_iter()
                .find_map(|event| match event {
                    Event::Unpaired { result, .. } => Some(result),
                    _ => None,
                });
        }
        assert_eq!(said, Some(Err(UNPAIR_HERE_ONLY.into())));
        let record = &hosts.list[0].record;
        assert_eq!(record.server_certificate, None);
        assert_eq!(record.alias, before.alias);
    }
    // Away or asleep it can still be asked later: the pairing stays.
    let mut hosts = away(vec![pc("desk", "127.0.0.1")]);
    let (wake, ready) = channel();
    hosts.waker = Arc::new(move || {
        let _ = wake.send(());
    });
    hosts.set_identity(Arc::new(ClientIdentity::generate().unwrap()));
    hosts.list[0].record.http_port = 1;
    hosts.list[0].record.https_port = 1;
    let id = hosts.list[0].id;
    hosts.unpair(id).unwrap();
    ready.recv_timeout(Duration::from_secs(20)).unwrap();
    hosts.drain(&egui::Context::default());
    assert!(hosts.list[0].record.server_certificate.is_some());
}

/// A link-local address holds on one network card alone. A PC that answers there keeps the address
/// it is saved under, met there for the first time or not, and requests go there meanwhile.
#[test]
fn a_link_local_answer_never_replaces_the_saved_address() {
    const LINK: &str = "fe80::7%en0";
    let answer = |hosts: &mut Hosts, id: u64, address: &str, path| {
        let event = Event::Info {
            id,
            seq: hosts.get(id).unwrap().info_seq + 1,
            address: address.into(),
            path,
            result: Ok(Box::new(native_info_of("desk", path == InfoPath::Pinned))),
        };
        send(hosts, event);
    };
    for (online, known) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut desk = pc("desk", HERE);
        if known {
            desk.other_addresses = vec![LINK.into()];
        }
        let mut hosts = away(vec![desk]);
        let id = hosts.list[0].id;
        if online {
            info_lands(&mut hosts, id, native_info_of("desk", true));
        }
        sight(&mut hosts, "Desk", LINK, 0);
        if !known {
            let met = hosts.list[1].id;
            answer(&mut hosts, met, LINK, InfoPath::Plain);
        }
        assert_eq!(hosts.list.len(), 1);
        answer(&mut hosts, id, LINK, InfoPath::Pinned);
        let host = hosts.get(id).unwrap();
        assert_eq!(host.record.address, HERE, "online {online}, known {known}");
        assert_eq!(host.record.other_addresses, [LINK]);
        assert_eq!(host.connect_address(), LINK, "it answered there");
        assert_eq!(
            host.path(),
            Some(nightjar_core::internet::InternetPath::Lan),
            "not from afar"
        );

        answer(&mut hosts, id, HERE, InfoPath::Pinned);
        assert_eq!(hosts.get(id).unwrap().connect_address(), HERE);
    }

    // First met there, it moves to the address for every network once it names one.
    let mut hosts = away(vec![pc("desk", LINK)]);
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info_of("desk", true));
    hosts.apply_discovery("Desk".into(), vec![HERE.into(), LINK.into()], 0);
    assert_eq!(hosts.get(id).unwrap().announced, [HERE, LINK]);
    answer(&mut hosts, id, HERE, InfoPath::Pinned);
    assert_eq!(hosts.get(id).unwrap().record.address, HERE);
}

/// A paired PC that offered the newer way to pair is asked for a PIN in no older one, and its card
/// stays as it was.
#[test]
fn pair_again_takes_no_older_way_from_a_pc_that_offered_the_newer_one() {
    let (mut hosts, ready, id, asked_for) = desk_with_a_new_certificate();
    hosts.list[0].record.pairs_by_pake = true;
    let before = hosts.list[0].record.clone();
    let added = hosts.add_typed(&before.address, Some(before.http_port));
    drain_until(&mut hosts, &ready, |hosts| {
        hosts.canonical_id(added) == id && hosts.polling_seq(id).is_none()
    });
    hosts.pair(id, "1234".into(), None);
    let mut said = None;
    while said.is_none() {
        ready.recv_timeout(Duration::from_secs(20)).expect("an end");
        said = hosts
            .drain(&egui::Context::default())
            .0
            .into_iter()
            .find_map(|event| match event {
                Event::Paired { result, .. } => Some(result),
                _ => None,
            });
    }
    assert_eq!(said, Some(Err(PAIR_OLDER_WAY.into())));
    assert!(
        !asked_for
            .lock()
            .unwrap()
            .iter()
            .any(|line| line.contains("/pair")),
        "no PIN is asked for: {asked_for:?}"
    );
    assert_eq!(
        hosts.list[0].record.server_certificate,
        before.server_certificate
    );
}

/// Only the paired PC itself says how it pairs.
#[test]
fn a_paired_pc_is_remembered_to_offer_the_newer_way_to_pair() {
    let offers = |paired: bool| {
        let xml = format!(
            "<root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><PairStatus>{}</PairStatus><PairingPakeVersion>1</PairingPakeVersion><state>SUNSHINE_SERVER_FREE</state></root>",
            u8::from(paired)
        );
        ServerInfo::parse(&xml, 47989).unwrap()
    };
    let (mut hosts, _ready) = asked(vec![paired_record("uid")]);
    let id = hosts.list[0].id;
    info_lands(&mut hosts, id, native_info());
    assert!(!hosts.list[0].record.pairs_by_pake, "it offers none");
    info_lands(&mut hosts, id, offers(true));
    assert!(hosts.list[0].record.pairs_by_pake);
    assert!(hosts.list[0].record.to_shared_fields().pairs_by_pake);
    // Its answers without it change nothing, another PC at the address does.
    info_lands(&mut hosts, id, native_info());
    assert!(hosts.list[0].record.pairs_by_pake);
    info_lands(&mut hosts, id, native_info_of("other", false));
    assert!(!hosts.list[0].record.pairs_by_pake);
}
