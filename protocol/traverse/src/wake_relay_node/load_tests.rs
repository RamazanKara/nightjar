//! What a wake relay costs the home router, on the simulated internet ([`crate::dht_sim`]).

use super::*;
use crate::{
    dht_sim::{Net, STUN},
    wake_relay::device_id,
};
use std::net::IpAddr;

const MINUTE: Millis = 60_000;

struct NoLan;

impl Lan for NoLan {
    fn interfaces(&self) -> Vec<Interface> {
        Vec::new()
    }

    fn send(&self, _: &Burst) -> usize {
        0
    }

    fn is_up(&self, _: SocketAddr) -> bool {
        false
    }
}

fn start(net: &Net) -> WakeRelayPeer {
    let relay = WakeRelayPeer::start(
        RelayConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            stun_servers: STUN.map(str::to_owned).into(),
            bootstrap: net.bootstrap(),
        },
        Arc::new(NoLan),
    )
    .unwrap();
    relay.set_enrollments(vec![Enrollment {
        target_id: "PC".into(),
        target_name: "Gaming PC".into(),
        epoch: 1,
        secret: [11; 32],
        macs: vec![[2, 0, 0, 0, 0, 1]],
        broadcasts: Vec::new(),
        address: Some(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 30))),
        http_port: 47989,
        devices: (0..4).map(|n| device_id(&format!("device {n}"))).collect(),
    }]);
    relay
}

fn wait_until(node: &Node, at: Millis) {
    while node.now() < at {
        thread::sleep(node.wait((at - node.now()).min(500)));
    }
}

#[test]
fn a_relay_is_as_light_on_the_router_as_the_host_and_gets_quiet_like_it() {
    let net = Net::new(6);
    let relay = start(&net);
    let node = &relay.shared.node;
    wait_until(node, 3 * MINUTE);
    let first = node.traffic().between(0, MINUTE);
    assert!(first.destinations <= 130, "{first:?}");
    let steady = node.traffic().between(2 * MINUTE, 3 * MINUTE);
    assert!(steady.destinations <= 40, "{steady:?}");
    assert!(steady.packets >= 4 * 3 * 8, "{steady:?}");
    assert_eq!(relay.status().published, 4);

    net.set_down(true);
    wait_until(node, 5 * MINUTE + 30_000);
    let quiet = node
        .traffic()
        .between(3 * MINUTE + 30_000, 5 * MINUTE + 30_000);
    assert!(quiet.packets <= 2 * 40, "{quiet:?}");
    net.set_down(false);
    let lost = node.now();
    while relay.status().public.is_empty() || node.is_quiet() {
        assert!(node.now() - lost < 30_000, "{:?}", relay.status());
        thread::sleep(node.wait(500));
    }
    relay.stop();
}

/// After a power cut the relay is up before the router: once that is, its records follow soon.
#[test]
fn a_relay_that_starts_before_the_router_is_found_soon_after() {
    let net = Net::new(6);
    net.set_down(true);
    net.set_nameless(true);
    let relay = start(&net);
    let node = &relay.shared.node;
    wait_until(node, 80_000);
    net.set_nameless(false);
    net.set_down(false);
    while relay.status().published == 0 {
        assert!(node.now() < 120_000, "nothing published after 40 s");
        thread::sleep(node.wait(200));
    }
    relay.stop();
}

/// The relay's lines of the table (`host::load_tests::load_table`).
#[test]
#[ignore = "a measurement"]
fn relay_load_table() {
    let net = Net::new(1);
    let relay = start(&net);
    let node = &relay.shared.node;
    wait_until(node, 4 * MINUTE);
    for minute in 0..4 {
        let load = node
            .traffic()
            .between(minute * MINUTE, (minute + 1) * MINUTE);
        println!("relay, 4 devices, minute {}: {load:?}", minute + 1);
    }
    let most = |kept| node.traffic().most_ports(0, kept);
    println!(
        "  most ports held: {} and {}",
        most(2 * MINUTE),
        most(5 * MINUTE)
    );
    relay.stop();
}
