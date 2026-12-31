//! What Play over the internet costs the home router, and how fast a device is found, on the
//! simulated internet ([`crate::dht_sim`]) and, asked for by name, on the real one.

use super::*;
use crate::dht_sim::{Net, STUN};

const MINUTE: Millis = 60_000;

fn start(net: Option<&Net>, devices: u8) -> HostService {
    let list = |entries: &[&str]| entries.iter().map(|&entry| entry.to_owned()).collect();
    let host = HostService::start(HostConfig {
        ports: Ports::default(),
        service: "127.0.0.1".parse().unwrap(),
        per_device_source: true,
        bind: net.map_or_else(crate::node::any_dual_stack, |_| {
            "127.0.0.1:0".parse().unwrap()
        }),
        local_ipv6: Vec::new(),
        stun_servers: list(net.map_or(crate::STUN_SERVERS, |_| &STUN)),
        bootstrap: net.map_or_else(|| list(crate::DHT_BOOTSTRAP), Net::bootstrap),
    })
    .unwrap();
    let salt: [u8; 16] = net.map_or_else(crate::crypto::random, |_| [7; 16]);
    host.set_devices((0..devices).map(|index| device(&salt, index)).collect());
    host
}

fn device(salt: &[u8; 16], index: u8) -> Device {
    Device {
        id: index.to_string(),
        name: format!("Device {index}"),
        secret: crate::crypto::sha256(&[salt, &[index]]),
    }
}

impl HostService {
    fn wait_until(&self, at: Millis) {
        let node = &self.shared.node;
        while node.now() < at {
            thread::sleep(node.wait((at - node.now()).min(500)));
        }
    }

    /// Waits until `done`, for at most `limit`; how long that took.
    fn took(&self, limit: Millis, done: impl Fn(&DeviceState) -> bool, id: &str) -> Option<Millis> {
        let node = &self.shared.node;
        let started = node.now();
        while node.now() - started < limit {
            let devices = self.shared.devices.lock().unwrap();
            if devices
                .iter()
                .any(|state| state.device.id == id && done(state))
            {
                return Some(node.now() - started);
            }
            drop(devices);
            thread::sleep(Duration::from_millis(1));
        }
        None
    }
}

/// A device away from home looks up the host's record and stores its own; how long the lookup
/// took, whether it found the record, and how long after that the host had found the device's.
fn connect(host: &HostService, bootstrap: Vec<String>, id: &str) -> (Millis, bool, Option<Millis>) {
    let keys = {
        let mut devices = host.shared.devices.lock().unwrap();
        let state = devices
            .iter_mut()
            .find(|state| state.device.id == id)
            .unwrap();
        state.heard = None;
        state.answered = None;
        state.keys.clone()
    };
    let bind = host.shared.config.bind;
    let node = Node::bind(bind, bootstrap).unwrap();
    let began = node.now();
    let window = record::window(node.unix());
    // This hour's record or, as the device does, the last one's.
    let found = [window, window - 1].into_iter().any(|window| {
        let (values, _) = node.get(&keys.target(Role::Host, window));
        values
            .iter()
            .filter_map(|value| Record::from_value(&keys, Role::Host, window, value))
            .any(|record| record.session == host.session())
    });
    let looked_up = node.now() - began;
    let record = Record {
        role: Role::Client,
        time: node.unix(),
        session: crate::crypto::random(),
        peer_session: host.session(),
        nat: Nat::Symmetric,
        endpoints: vec!["127.0.0.1:9".parse().unwrap()],
        ports: None,
    };
    let value = record.stored_value(&keys, crate::crypto::random());
    let target = keys.target(Role::Client, record::window(record.time));
    let storing = node.clone();
    let session = record.session;
    let stored = thread::spawn(move || {
        let began = storing.now();
        (storing.put(&target, &value), storing.now() - began)
    });
    let heard = host.took(75_000, |state| state.answered == Some(session), id);
    let (nodes, took) = stored.join().unwrap();
    println!("  device {id}: its record was on {nodes} nodes after {took} ms");
    node.stop();
    // The path it opens leads nowhere: close it, so the next try starts like this one.
    let tunnels = std::mem::take(&mut *host.shared.tunnels.write().unwrap());
    for (_, tunnel) in tunnels.into_values() {
        tunnel.close("measured");
    }
    (looked_up, found, heard)
}

fn report(net: Option<&Net>, devices: u8, minutes: Millis, tries: u8) {
    let host = start(net, devices);
    let begin = host.shared.node.now();
    let first = host.took(3 * MINUTE, |state| state.published.is_some(), "0");
    let last = (0..devices)
        .map(|id| {
            host.took(
                3 * MINUTE,
                |state| state.published.is_some(),
                &id.to_string(),
            )
        })
        .collect::<Option<Vec<_>>>()
        .map(|_| host.shared.node.now() - begin);
    host.wait_until(begin + minutes * MINUTE);
    let traffic = host.shared.node.traffic();
    println!("{devices} devices: first record after {first:?} ms, last after {last:?} ms");
    for minute in 0..minutes {
        let from = begin + minute * MINUTE;
        println!(
            "  minute {}: {:?}",
            minute + 1,
            traffic.between(from, from + MINUTE)
        );
    }
    println!(
        "  most ports held: {} (kept 2 minutes), {} (kept 5 minutes); after 3 minutes {} and {}",
        traffic.most_ports(0, 2 * MINUTE),
        traffic.most_ports(0, 5 * MINUTE),
        traffic.most_ports(begin + 3 * MINUTE, 2 * MINUTE),
        traffic.most_ports(begin + 3 * MINUTE, 5 * MINUTE),
    );
    let bootstrap = host.shared.config.bootstrap.clone();
    let mut waits = Vec::new();
    for index in 0..tries {
        let tried = connect(&host, bootstrap.clone(), &(index % devices).to_string());
        if net.is_none() {
            println!(
                "  device {index}: looked up in {} ms, found {}, heard after {:?} ms",
                tried.0, tried.1, tried.2
            );
        }
        waits.push(tried);
    }
    let mut heard: Vec<_> = waits
        .iter()
        .map(|tried| tried.2.unwrap_or(Millis::MAX))
        .collect();
    heard.sort_unstable();
    if let (Some(most), Some(middle)) = (heard.last(), heard.get(heard.len() / 2)) {
        println!(
            "  a device's record is found after {middle} ms (median), {most} ms (longest) of {tries}; host record found {} times",
            waits.iter().filter(|tried| tried.1).count()
        );
    }
    host.stop();
}

fn number(name: &str, default: Millis) -> Millis {
    std::env::var(name).map_or(default, |value| value.parse().unwrap())
}

/// One line of the table: `RL_DEVICES=4 cargo test -p rubylight-traverse load_table -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn load_table() {
    report(
        Some(&Net::new(number("RL_SEED", 1))),
        number("RL_DEVICES", 1) as u8,
        number("RL_MINUTES", 8),
        number("RL_TRIES", 20) as u8,
    );
}

/// The same against the public directory with throwaway keys.
#[test]
#[ignore = "asks the real internet"]
fn live_load() {
    report(
        None,
        number("RL_DEVICES", 1) as u8,
        number("RL_MINUTES", 4),
        number("RL_TRIES", 3) as u8,
    );
}

/// How two nodes that know nothing find the same random key in the public directory.
#[test]
#[ignore = "asks the real internet"]
fn live_lookup() {
    let bootstrap: Vec<String> = crate::DHT_BOOTSTRAP.iter().map(|&e| e.to_owned()).collect();
    for _ in 0..1 {
        let target: crate::dht::Id = {
            let half: [u8; 16] = crate::crypto::random();
            crate::crypto::sha256(&[&half])[..20].try_into().unwrap()
        };
        let mut sets: Vec<Vec<SocketAddr>> = Vec::new();
        for _ in 0..2 {
            let node = Node::bind(crate::node::any_dual_stack(), bootstrap.clone()).unwrap();
            for _ in 0..3 {
                let began = node.now();
                let (_, writable) = node.get(&target);
                let load = node.traffic().between(began, node.now() + 1);
                println!(
                    "{} ms, {load:?}, {} answered in all",
                    node.now() - began,
                    writable.len()
                );
                sets.push(writable.iter().map(|w| w.0).collect());
            }
            node.stop();
        }
        for set in &sets {
            let shared = set.iter().filter(|a| sets[0].contains(a)).count();
            let v6 = set.iter().filter(|a| a.is_ipv6()).count();
            println!(
                "  {} of {} in common with the first, {v6} over IPv6; closest {:?}",
                shared,
                set.len(),
                set.iter()
                    .map(|a| sets[0].iter().position(|b| a == b))
                    .collect::<Vec<_>>()
            );
        }
    }
}

/// How long after a device begins to store its record a look at the closest nodes finds it, by
/// a node that knows them already, and on how many of those it is.
#[test]
#[ignore = "asks the real internet"]
fn live_record_spreads() {
    let list = |entries: &[&str]| entries.iter().map(|&entry| entry.to_owned()).collect();
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let bind = crate::node::any_dual_stack;
                let host = Node::bind(bind(), list(crate::DHT_BOOTSTRAP)).unwrap();
                let device = Node::bind(bind(), list(crate::DHT_BOOTSTRAP)).unwrap();
                let half: [u8; 16] = crate::crypto::random();
                let target: crate::dht::Id =
                    crate::crypto::sha256(&[&half])[..20].try_into().unwrap();
                host.get(&target);
                host.get(&target);
                let value = crate::dht::StoredValue::new(7, vec![1; 200]);
                let began = std::time::Instant::now();
                let ms = move || began.elapsed().as_millis();
                let mut lines = Vec::new();
                thread::scope(|scope| {
                    let storing = scope.spawn(|| (device.put(&target, &value), ms()));
                    for _ in 0..12 {
                        let from = ms();
                        let (values, writable) = host.get(&target);
                        lines.push(format!(
                            "{from}+{} ms: {} values, {} nodes",
                            ms() - from,
                            values.len(),
                            writable.len()
                        ));
                        thread::sleep(Duration::from_millis(1500));
                    }
                    lines.push(format!("stored on {:?}", storing.join().unwrap()));
                });
                println!("{}", lines.join("\n") + "\n");
                host.stop();
                device.stop();
            });
        }
    });
}
