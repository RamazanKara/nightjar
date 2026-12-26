//! The path over the internet and desktop's own poll, over real sockets on loopback: when it starts,
//! what ends it and which one is waited for. No server on the internet is asked.

use super::poll::internet_reply;
use super::*;
use nightjar_core::internet;
use std::net::{SocketAddr, TcpListener, UdpSocket};
use std::sync::atomic::AtomicBool;

/// Play over the internet on, for one test at a time.
struct On(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

fn on() -> On {
    static ONE: Mutex<()> = Mutex::new(());
    let guard = ONE.lock().unwrap_or_else(|e| e.into_inner());
    internet::ask_no_servers();
    internet::set_enabled(true);
    On(guard)
}

impl Drop for On {
    fn drop(&mut self) {
        internet::set_enabled(false);
    }
}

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

/// What a PC tells a paired device about its end of the path, which leads to its port `http`.
fn details(rendezvous: SocketAddr, session: [u8; 16], http: u16) -> String {
    let session: String = session.iter().map(|b| format!("{b:02x}")).collect();
    let [video, audio, control, mic] = free_media_ports();
    format!(
        r#"{{"version":1,"enabled":true,"secret":"{}","session":"{session}","endpoints":["{rendezvous}"],"ports":{{"http":{http},"https":{},"rtsp":{},"video":{video},"audio":{audio},"control":{control},"mic":{mic}}}}}"#,
        "07".repeat(32),
        closed_port(),
        closed_port(),
    )
}

/// The same of one that is off: nobody answers at `rendezvous`.
fn silent(rendezvous: &UdpSocket) -> String {
    details(rendezvous.local_addr().unwrap(), [1; 16], closed_port())
}

/// A PC saved with its address on this computer.
fn saved(id: &str, http: u16, details: &str) -> HostRecord {
    HostRecord {
        unique_id: id.into(),
        address: "127.0.0.1".into(),
        http_port: http,
        internet_play: Some(details.into()),
        settings: Some(serde_json::from_str(r#"{"internet_play":true}"#).unwrap()),
        ..Default::default()
    }
}

/// [`saved`], with a home network that this device is not on.
fn away(id: &str, http: u16, details: &str) -> HostRecord {
    HostRecord {
        wake_broadcasts: vec!["192.0.2.255".into()],
        ..saved(id, http, details)
    }
}

/// The PC, checked for the first time since the start, and what tells that an answer is in.
fn checked(record: HostRecord) -> (Hosts, u64, Receiver<()>) {
    let (wake, ready) = channel();
    let mut hosts = Hosts::without_discovery(
        vec![record],
        Arc::new(move || {
            let _ = wake.send(());
        }),
    );
    hosts.set_identity(Arc::new(ClientIdentity::generate().unwrap()));
    let id = hosts.list[0].id;
    assert_eq!(hosts.list[0].reach, Reach::Unknown);
    hosts.poll_one(id);
    (hosts, id, ready)
}

/// Waits for the answer of the check that is out.
fn landed(hosts: &mut Hosts, ready: &Receiver<()>) -> Reach {
    let deadline = Instant::now() + Duration::from_secs(20);
    while hosts.list[0].asked_poll.is_some() {
        let left = deadline.saturating_duration_since(Instant::now());
        ready.recv_timeout(left).expect("the PC is checked");
        hosts.drain(&egui::Context::default());
    }
    hosts.list[0].reach
}

/// Without a network nothing is looked for: such a computer runs these tests too.
fn has_network() -> bool {
    !super::wake_relay::own_subnets().is_empty()
}

/// A PC on this computer: its port, and whether a path ran beside the poll that asked it.
fn answering(id: &'static str) -> (u16, Arc<AtomicBool>) {
    use std::io::{BufRead, BufReader, Write};
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = http.local_addr().unwrap().port();
    let beside = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&beside);
    std::thread::spawn(move || {
        for mut client in http.incoming().map_while(Result::ok) {
            let runs = internet::active(id) && !internet::waited_for(id);
            seen.fetch_or(runs, std::sync::atomic::Ordering::AcqRel);
            let mut reader = BufReader::new(client.try_clone().unwrap());
            let mut head = String::new();
            while reader.read_line(&mut head).is_ok_and(|n| n > 0) && !head.ends_with("\r\n\r\n") {}
            let body = format!(
                r#"<root status_code="200"><hostname>PC</hostname><uniqueid>{id}</uniqueid><PairStatus>0</PairStatus><state>MJ_SERVER_FREE</state></root>"#
            );
            let _ = write!(
                client,
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (port, beside)
}

#[test]
fn away_the_first_poll_starts_the_path_and_the_pcs_own_answer_ends_it() {
    const ID: &str = "desktop-away-answers";
    let _on = on();
    let (port, beside) = answering(ID);
    let rendezvous = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (mut hosts, _, ready) = checked(away(ID, port, &silent(&rendezvous)));
    assert_eq!(landed(&mut hosts, &ready), Reach::Online);
    let started = beside.load(std::sync::atomic::Ordering::Acquire);
    assert_eq!(started, has_network(), "beside the poll");
    assert!(!internet::active(ID), "ended by the answer");
}

/// A path that came through beside the polls is asked before the PC's own addresses. Once in use it
/// is not: a laptop that comes home would wait for the old one, which reads as connected for a while.
#[test]
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn a_new_path_is_asked_first_and_the_one_in_use_only_after_the_pcs_own_addresses() {
    use nightjar_core::internet::InternetPath;
    use rubylight_traverse::host::{Device, HostConfig, HostService};
    const ID: &str = "desktop-came-home";
    let _on = on();
    let (port, _) = answering(ID);
    let pc = HostService::start(HostConfig {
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
    pc.set_devices(vec![Device {
        id: "a".into(),
        name: "Laptop".into(),
        secret: [7; 32],
    }]);
    let way = details(pc.local_addr().unwrap(), pc.session(), port);
    // The PC listens on 127.0.0.1 alone, so its saved address refuses.
    let refusing = HostRecord {
        address: "127.0.0.2".into(),
        // The saved LAN port can differ from the port the tunnel actually opened.
        ..saved(ID, closed_port(), &way)
    };
    // As a poll away from home starts it, whatever network this computer is on.
    let reply = internet_reply(&refusing).unwrap();
    internet::start_beside(ID, &reply, &Default::default());
    let deadline = Instant::now() + Duration::from_secs(20);
    while !internet::came_through_beside(ID) {
        assert!(Instant::now() < deadline, "{:?}", internet::so_far(ID));
        std::thread::sleep(Duration::from_millis(20));
    }
    let (mut there, _, ready) = checked(refusing);
    assert_eq!(landed(&mut there, &ready), Reach::Online);
    assert_eq!(there.list[0].path(), Some(InternetPath::Punched));

    assert!(internet::connected(ID).is_some() && !internet::came_through_beside(ID));
    let (mut home, _, ready) = checked(saved(ID, port, &way));
    assert_eq!(landed(&mut home, &ready), Reach::Online);
    assert_eq!(home.list[0].path(), Some(InternetPath::Lan));
    internet::stop(ID);
    pc.stop();
}

#[test]
fn away_a_silent_pc_is_offline_at_once_and_looked_for_until_that_is_switched_off() {
    const ID: &str = "desktop-away-off";
    let _on = on();
    let rendezvous = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (mut hosts, id, ready) = checked(away(ID, closed_port(), &silent(&rendezvous)));
    assert_eq!(landed(&mut hosts, &ready), Reach::Offline);
    assert_eq!(internet::active(ID), has_network());
    assert!(!internet::waited_for(ID));

    // Off for this PC alone: its next poll ends what still looks for it.
    hosts.list[0].record.settings =
        Some(serde_json::from_str(r#"{"internet_play":false}"#).unwrap());
    hosts.poll_one(id);
    landed(&mut hosts, &ready);
    assert!(!internet::active(ID));
}

/// As right after an invite over the internet: somebody waits for the path already, so the poll
/// does too, though the PC reads as neither away nor offline.
#[test]
fn a_poll_waits_for_a_path_that_is_waited_for_already() {
    const ID: &str = "desktop-waited";
    let _on = on();
    let rendezvous = UdpSocket::bind("127.0.0.1:0").unwrap();
    let record = saved(ID, closed_port(), &silent(&rendezvous));
    internet::tunnel(ID, &internet_reply(&record).unwrap()).unwrap();
    assert!(internet::waited_for(ID));
    let (mut hosts, _, ready) = checked(record);
    // Its address refuses at once.
    std::thread::sleep(Duration::from_secs(1));
    hosts.drain(&egui::Context::default());
    assert!(hosts.list[0].asked_poll.is_some(), "it waits");
    assert_eq!(hosts.list[0].reach, Reach::Unknown);
    internet::stop(ID);
    assert_eq!(landed(&mut hosts, &ready), Reach::Offline);
}
