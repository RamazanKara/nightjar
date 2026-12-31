//! An address typed without a port, with fake PCs on the usual port and beside it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use nightjar_policy::hosts::EndpointSlot;

use super::beside::PATIENCE;
use super::manager::{HostManager, LinkAddOutcome};
use super::store::HostEntry;
use crate::http::ClientIdentity;

/// What listens on a port: `Some(true)` a Rubylight, `Some(false)` another host, `None` nobody.
struct Fake {
    port: u16,
    asked: Arc<AtomicUsize>,
}

fn fake(what: Option<bool>, id: &'static str, late: Duration) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let asked = Arc::new(AtomicUsize::new(0));
    let Some(rubylight) = what else {
        return Fake { port, asked };
    };
    let count = asked.clone();
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(mut client) = client else { break };
            count.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                read_request(&client);
                std::thread::sleep(late);
                answer(&mut client, id, rubylight);
            });
        }
    });
    Fake { port, asked }
}

fn read_request(client: &TcpStream) {
    let mut reader = BufReader::new(client.try_clone().unwrap());
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 && !line.ends_with("\r\n\r\n") {}
}

fn answer(client: &mut TcpStream, id: &str, rubylight: bool) {
    let version = if rubylight {
        "<RustHostVersion>8.1.2</RustHostVersion>"
    } else {
        ""
    };
    let body = format!(
        r#"<root status_code="200"><hostname>PC</hostname><appversion>7.1.431.-1</appversion><uniqueid>{id}</uniqueid><HttpsPort>1</HttpsPort><PairStatus>0</PairStatus><state>SUNSHINE_SERVER_FREE</state>{version}</root>"#
    );
    let _ = write!(
        client,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
}

/// A Rubylight that answers once the test lets it.
struct Held {
    port: u16,
    let_go: Arc<AtomicBool>,
    /// Whoever asked has stopped waiting for the answer, which takes several seconds.
    given_up: Arc<AtomicBool>,
}

fn held() -> Held {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let let_go = Arc::new(AtomicBool::new(false));
    let given_up = Arc::new(AtomicBool::new(false));
    let (answers, closed) = (let_go.clone(), given_up.clone());
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let Ok(mut client) = client else { break };
            let (answers, closed) = (answers.clone(), closed.clone());
            std::thread::spawn(move || {
                read_request(&client);
                let step = Duration::from_millis(20);
                client.set_read_timeout(Some(step)).unwrap();
                while !answers.load(Ordering::SeqCst) {
                    if matches!(client.read(&mut [0]), Ok(0)) {
                        closed.store(true, Ordering::SeqCst);
                        return;
                    }
                }
                answer(&mut client, "rubylight", true);
            });
        }
    });
    Held {
        port,
        let_go,
        given_up,
    }
}

fn manager(tag: &str) -> (HostManager, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("nightjar-beside-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let identity = Arc::new(ClientIdentity::generate().unwrap());
    (HostManager::open(&dir, Some(identity)).unwrap(), dir)
}

fn typed(port: u16) -> HostEntry {
    HostEntry {
        manual_endpoint: EndpointSlot::new("127.0.0.1", port),
        ..Default::default()
    }
}

/// The ports of the listed PCs, once the side ports had their time.
fn listed(manager: &HostManager) -> Vec<u16> {
    std::thread::sleep(Duration::from_millis(1500));
    let mut ports: Vec<u16> = manager
        .snapshots()
        .iter()
        .filter_map(|s| s.entry.manual_endpoint.as_ref().map(|slot| slot.port))
        .collect();
    ports.sort_unstable();
    ports
}

fn sorted(mut ports: Vec<u16>) -> Vec<u16> {
    ports.sort_unstable();
    ports
}

#[test]
fn a_rubylight_beside_another_host_is_added_too() {
    let (manager, dir) = manager("both");
    let usual = fake(Some(false), "apollo", Duration::ZERO);
    let side = fake(Some(true), "rubylight", Duration::ZERO);
    let added = manager
        .add_beside(typed(usual.port), &[side.port], PATIENCE)
        .unwrap();
    assert_eq!(added.entry.shared.unique_id, "apollo");
    assert_eq!(listed(&manager), sorted(vec![usual.port, side.port]));
    drop(manager);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn only_the_side_port_answering_adds_that_pc() {
    let (manager, dir) = manager("side");
    let usual = fake(None, "", Duration::ZERO);
    let none = fake(None, "", Duration::ZERO);
    let side = fake(Some(true), "rubylight", Duration::from_millis(200));
    let added = manager
        .add_beside(typed(usual.port), &[none.port, side.port], PATIENCE)
        .unwrap();
    assert_eq!(added.entry.shared.unique_id, "rubylight");
    assert_eq!(listed(&manager), [side.port]);
    drop(manager);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_saved_pc_that_does_not_match_the_side_port_says_so() {
    let (manager, dir) = manager("mismatch");
    let usual = fake(None, "", Duration::ZERO);
    let side = fake(Some(true), "rubylight", Duration::ZERO);
    let mut saved = typed(1);
    saved.shared.unique_id = "rubylight".into();
    saved.shared.server_certificate = Some("not a certificate".into());
    manager.upsert_tuple(saved);
    let result = manager.add_beside(typed(usual.port), &[side.port], PATIENCE);
    assert_eq!(result.unwrap_err(), LinkAddOutcome::CertificateMismatch);
    drop(manager);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn with_nothing_beside_the_usual_answer_is_all() {
    let (manager, dir) = manager("usual");
    let usual = fake(Some(true), "only", Duration::ZERO);
    let none = fake(None, "", Duration::ZERO);
    assert!(
        manager
            .add_beside(typed(usual.port), &[none.port], PATIENCE)
            .is_ok()
    );
    assert_eq!(listed(&manager), [usual.port]);
    drop(manager);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn nothing_anywhere_is_unreachable() {
    let (manager, dir) = manager("none");
    let usual = fake(None, "", Duration::ZERO);
    let none = fake(None, "", Duration::ZERO);
    let result = manager.add_beside(typed(usual.port), &[none.port], PATIENCE);
    assert_eq!(result.unwrap_err(), LinkAddOutcome::Unreachable);
    assert!(listed(&manager).is_empty());
    drop(manager);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn another_program_on_the_side_port_is_left_alone() {
    let (manager, dir) = manager("other");
    let usual = fake(Some(false), "apollo", Duration::ZERO);
    let other = fake(Some(false), "sunshine", Duration::ZERO);
    assert!(
        manager
            .add_beside(typed(usual.port), &[other.port], PATIENCE)
            .is_ok()
    );
    assert_eq!(listed(&manager), [usual.port]);

    let silent = fake(None, "", Duration::ZERO);
    let result = manager.add_beside(typed(silent.port), &[other.port], PATIENCE);
    assert_eq!(result.unwrap_err(), LinkAddOutcome::Unreachable);
    assert!(other.asked.load(Ordering::SeqCst) >= 1);
    assert_eq!(listed(&manager), [usual.port]);
    drop(manager);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_slow_side_port_holds_nothing_up() {
    let (manager, dir) = manager("slow");
    let usual = fake(Some(false), "apollo", Duration::ZERO);
    let slow = held();
    // Whoever waited for that port would wait until it is given up, on a machine of any speed.
    let patience = Duration::from_secs(60);
    let added = manager.add_beside(typed(usual.port), &[slow.port], patience);
    assert!(!slow.given_up.load(Ordering::SeqCst));
    assert_eq!(added.unwrap().entry.shared.unique_id, "apollo");
    assert_eq!(listed(&manager), [usual.port]);
    drop(manager);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_side_port_past_its_time_is_neither_waited_for_nor_added() {
    let (manager, dir) = manager("late");
    let usual = fake(Some(false), "apollo", Duration::ZERO);
    let silent = fake(None, "", Duration::ZERO);
    let (beside_usual, beside_silent) = (held(), held());
    let patience = Duration::from_millis(200);
    let result = manager.add_beside(typed(usual.port), &[beside_usual.port], patience);
    assert!(result.is_ok());
    let result = manager.add_beside(typed(silent.port), &[beside_silent.port], patience);
    assert!(!beside_silent.given_up.load(Ordering::SeqCst));
    assert_eq!(result.unwrap_err(), LinkAddOutcome::Unreachable);
    std::thread::sleep(patience + Duration::from_secs(1));
    for slow in [&beside_usual, &beside_silent] {
        slow.let_go.store(true, Ordering::SeqCst);
    }
    assert_eq!(listed(&manager), [usual.port]);
    drop(manager);
    let _ = std::fs::remove_dir_all(dir);
}
