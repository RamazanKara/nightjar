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

/// The first minutes with 4 and 10 devices, and what is left once every key is known: eight
/// nodes a device, which the router knows by then.
#[test]
fn a_start_and_the_time_after_are_light_on_the_router() {
    thread::scope(|scope| {
        for (devices, minute, held, steady) in [(4, 130, 150, 40), (10, 260, 300, 100)] {
            scope.spawn(move || {
                let net = Net::new(1);
                let host = start(Some(&net), devices);
                host.wait_until(3 * MINUTE + 30_000);
                let traffic = host.shared.node.traffic();
                let first = traffic.between(0, MINUTE);
                assert!(first.destinations <= minute, "{devices} devices: {first:?}");
                let most = traffic.most_ports(0, 5 * MINUTE);
                assert!(most <= held, "{devices} devices: {most} ports");
                let later = traffic.between(2 * MINUTE + 30_000, 3 * MINUTE + 30_000);
                assert!(later.destinations <= steady, "{devices} devices: {later:?}");
                // Light, not idle: every device is still looked for four times a minute.
                assert!(later.packets >= usize::from(devices) * 3 * 8, "{later:?}");
                assert_eq!(host.status().published, usize::from(devices));
                host.stop();
            });
        }
    });
}

/// How long the host may take to find a device's record: its slower rate, its loop, the time
/// the record takes to be stored, and some for this machine.
const FOUND: Millis = POLL_IDLE + punch::HOST_LOOP + 6_000;

#[test]
fn a_device_is_found_as_soon_as_the_hosts_record_is_out() {
    let net = Net::new(2);
    let host = start(Some(&net), 4);
    let first = host
        .took(MINUTE, |state| state.published.is_some(), "0")
        .unwrap();
    assert!(first < 15_000, "published after {first} ms");
    let (_, found, heard) = connect(&host, net.bootstrap(), "0");
    assert!(found, "the device did not find the host's record");
    let heard = heard.expect("the host never found the device's record");
    assert!(heard < FOUND, "found after {heard} ms");
    host.stop();
}

/// The nodes that hold the records go away: the next ones take their place at once.
#[test]
fn a_device_is_found_after_the_nodes_closest_to_its_key_are_gone() {
    let net = Net::new(3);
    let host = start(Some(&net), 1);
    host.wait_until(MINUTE);
    let window = record::window(host.shared.node.unix());
    let keys = Keys::new(device(&[7; 16], 0).secret);
    net.vanish(&keys.target(Role::Client, window), 12);
    let (_, _, heard) = connect(&host, net.bootstrap(), "0");
    let heard = heard.expect("the host never found the device's record");
    assert!(heard < FOUND + 6_000, "found after {heard} ms");
    host.stop();
}

/// At the full hour every key changes: the old ones are still looked at meanwhile, and the new
/// ones do not all come at once.
#[test]
fn a_new_hour_is_light_and_finds_devices() {
    let hour = 1_800_003_600;
    let net = Net::at(4, hour - 120);
    let host = start(Some(&net), 10);
    host.wait_until(2 * MINUTE + 5_000);
    let (_, found, heard) = connect(&host, net.bootstrap(), "9");
    assert!(found, "the device did not find the host's record");
    let heard = heard.expect("the host never found the device's record");
    assert!(heard < 2 * FOUND, "found after {heard} ms");
    host.wait_until(5 * MINUTE);
    let change = host.shared.node.traffic().between(2 * MINUTE, 3 * MINUTE);
    assert!(change.destinations <= 320, "{change:?}");
    host.stop();
}

/// A router that lets nothing through gets a few packets a minute, and once it does again a
/// device is found as if nothing had been.
#[test]
fn nobody_answers_and_the_host_gets_quiet_until_somebody_does() {
    let net = Net::new(5);
    let host = start(Some(&net), 4);
    host.wait_until(MINUTE + 30_000);
    net.set_down(true);
    host.wait_until(4 * MINUTE);
    // Both STUN servers for three seconds each time, ever less often, and a few lookups' first
    // queries.
    let quiet = host.shared.node.traffic().between(2 * MINUTE, 4 * MINUTE);
    assert!(quiet.packets <= 2 * 40, "{quiet:?}");
    assert!(quiet.destinations <= 40, "{quiet:?}");
    net.set_down(false);
    let (_, _, heard) = connect(&host, net.bootstrap(), "2");
    let heard = heard.expect("the host never found the device's record");
    assert!(
        heard < crate::directory::QUIET_MAX + FOUND,
        "found after {heard} ms"
    );
    host.stop();
}

/// A PC wakes before its network does: everything is due while nobody answers, and the internet
/// is back in the middle of the lookups. Both records still end up where the other side looks.
#[test]
fn a_connection_that_comes_back_during_a_lookup_hides_nobody() {
    thread::scope(|scope| {
        for seed in 10..18 {
            scope.spawn(move || {
                let net = Net::new(seed);
                let host = start(Some(&net), 1);
                host.wait_until(20_000);
                assert_eq!(host.status().published, 1);
                net.set_down(true);
                net.expire();
                for state in host.shared.devices.lock().unwrap().iter_mut() {
                    state.published.as_mut().unwrap().0 -= 1;
                    state.last_poll = Some(0);
                }
                host.wait_until(23_500);
                net.set_down(false);
                host.wait_until(40_000);
                let (_, found, heard) = connect(&host, net.bootstrap(), "0");
                assert!(found, "{seed}: the device did not find the host's record");
                let heard = heard.expect("the host never found the device's record");
                assert!(heard < FOUND, "{seed}: found after {heard} ms");
                host.stop();
            });
        }
    });
}

/// After a power cut the PC is up before the router: once that is, the record follows soon.
#[test]
fn a_host_that_starts_before_the_router_is_found_soon_after() {
    let net = Net::new(6);
    net.set_down(true);
    net.set_nameless(true);
    let host = start(Some(&net), 1);
    host.wait_until(80_000);
    net.set_nameless(false);
    net.set_down(false);
    let took = host.took(2 * MINUTE, |state| state.published.is_some(), "0");
    let took = took.expect("the host never published its record");
    assert!(took < 40_000, "published after {took} ms");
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
