//! How long a button press waits when the network drops out, on a simulated link in virtual
//! time: Nightjar's control peer, set up as the control driver does, against a host's ENet.
//! Each case runs with stock ENet's resend timing and with Nightjar's.
//!
//! `cargo nextest run -p nightjar-core --test enet_outage --no-capture` prints the tables.

use std::cell::Cell;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;

use nightjar_core::control::driver::configure_peer;
use rusty_enet::{Event, Host, HostSettings, Packet, PeerID, ReadWrite};

type Socket = ReadWrite<SocketAddr, std::io::Error>;

/// ENet's resend timing on the client.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Resend {
    /// Stock ENet: the wait doubles up to two seconds.
    Stock,
    /// As the driver sets its peer up.
    Nightjar,
}

/// The host's side: how often it pings a silent client.
#[derive(Clone, Copy)]
enum HostKind {
    /// 125 ms pings, a resend after a silence.
    Rubylight,
    /// ENet's defaults, as Sunshine, Apollo and GeForce Experience leave them.
    Stock,
}

#[derive(Clone, Copy, Debug)]
struct Link {
    rtt_ms: u64,
    /// Each datagram takes up to this much longer in each direction, in order.
    jitter_ms: u64,
}

const TIMEOUT: Duration = Duration::from_secs(10);

fn host_address() -> SocketAddr {
    "192.0.2.1:47999".parse().unwrap()
}
fn client_address() -> SocketAddr {
    "192.0.2.2:50000".parse().unwrap()
}

struct Net {
    now: Rc<Cell<u64>>,
    link: Link,
    /// Added to each direction's delay: a queue building up on a mobile link.
    queueing_ms: u64,
    host_kind: HostKind,
    host: Host<Socket>,
    client: Host<Socket>,
    host_peer: Option<PeerID>,
    client_peer: PeerID,
    connected: bool,
    to_host: VecDeque<(u64, Vec<u8>)>,
    to_client: VecDeque<(u64, Vec<u8>)>,
    to_host_down: bool,
    to_client_down: bool,
    loss_percent: u64,
    /// Every datagram the client sent, with the time.
    client_sent: Vec<(u64, Vec<u8>)>,
    /// What the host received, with the time.
    received: Vec<(u64, Vec<u8>)>,
    client_received: Vec<(u64, Vec<u8>)>,
    /// Drop every hundredth datagram, even within bursts sent in the same millisecond.
    drop_counter: Option<u32>,
    datagrams: u32,
    arrivals: u32,
    last_arrival: [u64; 2],
    disconnected_at: Option<u64>,
}

/// The same draw for the same millisecond, so both runs of a case see the same link.
fn draw(at: u64, salt: u64) -> u64 {
    let mut x = ((at << 8) | salt).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x ^= x >> 31;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^ (x >> 29)
}

impl Net {
    fn new(link: Link, resend: Resend, host_kind: HostKind, timeout: Duration) -> Self {
        Self::with_channels(link, resend, host_kind, timeout, 2)
    }

    fn with_channels(
        link: Link,
        resend: Resend,
        host_kind: HostKind,
        timeout: Duration,
        channels: usize,
    ) -> Self {
        // ENet takes 0 for "never"; start well away from it.
        let now = Rc::new(Cell::new(1_000_000));
        let settings = |nightjar: bool| {
            let now = now.clone();
            HostSettings {
                peer_limit: 1,
                channel_limit: channels,
                time: Box::new(move || Duration::from_millis(now.get())),
                seed: Some(7),
                round_up_srtt: nightjar,
                ..Default::default()
            }
        };
        let host = Host::new(Socket::new(), settings(false)).unwrap();
        let mut client = Host::new(Socket::new(), settings(true)).unwrap();
        let client_peer = client.connect(host_address(), channels, 0).unwrap().id();
        let mut net = Self {
            now,
            link,
            queueing_ms: 0,
            host_kind,
            host,
            client,
            host_peer: None,
            client_peer,
            connected: false,
            to_host: VecDeque::new(),
            to_client: VecDeque::new(),
            to_host_down: false,
            to_client_down: false,
            loss_percent: 0,
            client_sent: Vec::new(),
            received: Vec::new(),
            client_received: Vec::new(),
            drop_counter: None,
            datagrams: 0,
            arrivals: 0,
            last_arrival: [0; 2],
            disconnected_at: None,
        };
        for _ in 0..5_000 {
            if net.connected && net.host_peer.is_some() {
                break;
            }
            net.tick();
        }
        assert!(net.connected, "the peers did not connect");
        let peer = net.client.peer_mut(net.client_peer);
        configure_peer(peer, timeout);
        if channels == 2 {
            assert_eq!(peer.bulk_channel(), 0, "legacy peers use channel zero");
        }
        if resend == Resend::Stock {
            stock_resend(peer);
        }
        // Enough samples for the round trip time to settle on the link's.
        for i in 0..100_u8 {
            net.send(&[0xff, i]);
            net.run(15);
        }
        net.run(4 * (link.rtt_ms + link.jitter_ms) + 50);
        net
    }

    fn now(&self) -> u64 {
        self.now.get()
    }

    /// Round trip time plus four variances: the soonest a lost message can be told from a slow
    /// acknowledgement.
    fn base(&self) -> u64 {
        let peer = self.client.peer(self.client_peer);
        (peer.round_trip_time() + 4 * peer.round_trip_time_variance()).as_millis() as u64
    }

    /// When a datagram sent now arrives, behind the ones before it.
    fn arrival_time(&self, salt: u64, queue: &VecDeque<(u64, Vec<u8>)>) -> u64 {
        let jitter = draw(self.now(), salt) % (self.link.jitter_ms + 1);
        let at = self.now() + self.link.rtt_ms / 2 + jitter + self.queueing_ms;
        queue.back().map_or(at, |(last, _)| at.max(*last))
    }

    /// One millisecond: deliver what is due, service both ends, put what they sent on the wire.
    fn tick(&mut self) {
        let now = self.now() + 1;
        self.now.set(now);
        while self.to_host.front().is_some_and(|(at, _)| *at <= now) {
            let (_, datagram) = self.to_host.pop_front().unwrap();
            self.host.socket_mut().write(client_address(), datagram);
        }
        while self.to_client.front().is_some_and(|(at, _)| *at <= now) {
            let (_, datagram) = self.to_client.pop_front().unwrap();
            self.client.socket_mut().write(host_address(), datagram);
        }
        while let Some(event) = self.host.service().unwrap() {
            match event {
                Event::Connect { peer, .. } => {
                    peer.set_timeout(32, 60_000, 60_000);
                    if matches!(self.host_kind, HostKind::Rubylight) {
                        peer.set_ping_interval(125);
                        peer.set_resend_after_silence(true);
                    }
                    self.host_peer = Some(peer.id());
                }
                Event::Disconnect { .. } => {}
                Event::Receive { packet, .. } => self.received.push((now, packet.data().to_vec())),
            }
        }
        while let Some(event) = self.client.service().unwrap() {
            match event {
                Event::Connect { .. } => self.connected = true,
                Event::Disconnect { .. } => self.disconnected_at = Some(now),
                Event::Receive { packet, .. } => {
                    self.client_received.push((now, packet.data().to_vec()))
                }
            }
        }
        while let Some((_, datagram)) = self.host.socket_mut().read() {
            let lost = self.lost(1);
            if !self.to_client_down && !lost {
                let at = self.arrival_time(2, &self.to_client);
                self.to_client.push_back((at, datagram));
            }
        }
        self.send_from_client();
    }

    /// Puts what the client sent on the wire.
    fn send_from_client(&mut self) {
        let now = self.now();
        while let Some((_, datagram)) = self.client.socket_mut().read() {
            self.client_sent.push((now, datagram.clone()));
            let lost = self.lost(3);
            if !self.to_host_down && !lost {
                let at = self.arrival_time(4, &self.to_host);
                self.to_host.push_back((at, datagram));
            }
        }
    }

    fn lost(&mut self, salt: u64) -> bool {
        let direction = (salt / 2) as usize;
        self.datagrams += 1;
        if self.last_arrival[direction] != self.now() {
            self.last_arrival[direction] = self.now();
            self.arrivals += 1;
        }
        if let Some(count) = &mut self.drop_counter {
            *count += 1;
            return count.is_multiple_of(100);
        }
        draw(self.now(), salt) % 100 < self.loss_percent
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms {
            self.tick();
        }
    }

    fn network(&mut self, down: bool) {
        self.to_host_down = down;
        self.to_client_down = down;
    }

    /// Sends and flushes, as the driver does with input.
    fn send(&mut self, message: &[u8]) {
        let peer = self.client.peer_mut(self.client_peer);
        if peer.send(0, &Packet::reliable(message)).is_ok() {
            self.client.flush();
        }
        self.send_from_client();
    }

    fn arrival(&self, message: &[u8]) -> Option<u64> {
        let mut arrivals = self.received.iter().filter(|(_, data)| data == message);
        let first = arrivals.next().map(|(at, _)| *at);
        assert!(arrivals.next().is_none(), "delivered twice");
        first
    }

    /// Datagrams the client sent from `start` on.
    fn sent_since(&self, start: u64) -> usize {
        self.client_sent
            .iter()
            .filter(|(at, _)| *at >= start)
            .count()
    }
}

/// Mean and worst extra wait after the link is back, and datagrams the client sent, of a press
/// at `CASES` moments of an outage.
#[derive(Debug, Clone, Copy)]
struct Waits {
    mean: f64,
    worst: u64,
    datagrams: f64,
}

const CASES: u64 = 50;

/// `busy`: input every 50 ms before and during the outage besides the press.
fn press_in_an_outage(
    link: Link,
    outage_ms: u64,
    resend: Resend,
    kind: HostKind,
    busy: bool,
) -> Waits {
    let (mut sum, mut worst, mut datagrams) = (0, 0, 0);
    for case in 0..CASES {
        let mut net = Net::new(link, resend, kind, TIMEOUT);
        // Another moment of the link's jitter each time.
        net.run(case * 7);
        let press_at = outage_ms * (2 * case + 1) / (2 * CASES);
        net.network(true);
        let down = net.now();
        for ms in 0..outage_ms {
            if busy && ms % 50 == 0 {
                net.send(&[1, (ms / 50) as u8]);
            }
            if ms == press_at {
                net.send(b"press");
            }
            net.tick();
        }
        net.network(false);
        let restored = net.now();
        let mut waited = 0;
        while net.arrival(b"press").is_none() {
            net.tick();
            waited += 1;
            assert!(waited < 5_000, "the press never arrived");
        }
        // A press the moment the link is back would arrive half a round trip later.
        let extra = (net.now() - restored).saturating_sub(link.rtt_ms / 2);
        net.run(1_000);
        sum += extra;
        worst = worst.max(extra);
        datagrams += net.sent_since(down);
    }
    Waits {
        mean: sum as f64 / CASES as f64,
        worst,
        datagrams: datagrams as f64 / CASES as f64,
    }
}

const LINKS: [Link; 3] = [
    Link {
        rtt_ms: 4,
        jitter_ms: 2,
    },
    Link {
        rtt_ms: 20,
        jitter_ms: 4,
    },
    Link {
        rtt_ms: 80,
        jitter_ms: 10,
    },
];

/// Round trip time plus four variances, ENet's first resend wait, on a settled link.
fn resend_base(link: Link) -> u64 {
    let net = Net::new(link, Resend::Nightjar, HostKind::Rubylight, TIMEOUT);
    net.base()
}

/// Prints one table and checks that no press waits longer than the cap allows.
fn presses_arrive_soon(title: &str, kind: HostKind, busy: bool) {
    // One string, as the tests print at the same time.
    let mut table = format!(
        "\n{title}: ms the press waits after the outage, datagrams sent\n\
         | RTT | outage | mean before | after | worst before | after | datagrams before | after |\n\
         |---|---|---|---|---|---|---|---|\n"
    );
    for link in LINKS {
        let base = resend_base(link);
        for outage_ms in [50, 150, 300, 1_000] {
            let before = press_in_an_outage(link, outage_ms, Resend::Stock, kind, busy);
            let after = press_in_an_outage(link, outage_ms, Resend::Nightjar, kind, busy);
            table += &format!(
                "| {} | {outage_ms} | {:.0} | {:.0} | {} | {} | {:.1} | {:.1} |\n",
                link.rtt_ms,
                before.mean,
                after.mean,
                before.worst,
                after.worst,
                before.datagrams,
                after.datagrams
            );
            // One capped wait, plus one round trip when ENet's own resend was near.
            let cap = (2 * base).max(30) + base + link.jitter_ms + 2;
            assert!(
                after.worst <= cap,
                "{after:?} on {link:?}, more than {cap} ms\n{table}"
            );
            assert!(
                after.mean <= before.mean + 1.,
                "{after:?} against {before:?}\n{table}"
            );
        }
    }
    eprintln!("{table}");
}

#[test]
fn a_press_in_an_outage_arrives_soon_after_it() {
    presses_arrive_soon("one press", HostKind::Rubylight, false);
    // The case this is about: ENet's doubling holds a press back well past the outage.
    let before = press_in_an_outage(LINKS[0], 300, Resend::Stock, HostKind::Rubylight, false);
    assert!(
        before.worst > 100,
        "{before:?}: stock ENet no longer shows the backoff"
    );
}

#[test]
fn a_press_among_other_input_in_an_outage_arrives_soon_after_it() {
    presses_arrive_soon(
        "input every 50 ms besides the press",
        HostKind::Rubylight,
        true,
    );
}

#[test]
fn a_press_for_a_host_with_stock_enet_arrives_soon_after_an_outage() {
    presses_arrive_soon(
        "one press, a host with ENet's defaults",
        HostKind::Stock,
        false,
    );
}

/// Input every 20 ms, numbered, over ten seconds of a link that `shape` changes by the
/// millisecond. Returns the network with everything delivered.
fn steady_input(link: Link, resend: Resend, shape: impl Fn(&mut Net, u64)) -> (Net, u64) {
    let mut net = Net::new(link, resend, HostKind::Rubylight, TIMEOUT);
    let start = net.now();
    for ms in 0..10_000 {
        shape(&mut net, ms);
        if ms % 20 == 0 {
            net.send(&message(ms / 20));
        }
        net.tick();
    }
    shape(&mut net, 0);
    net.loss_percent = 0;
    net.run(6_000);
    (net, start)
}

/// A message no other bytes in a datagram look like.
fn message(i: u64) -> [u8; 8] {
    let [low, high, ..] = i.to_le_bytes();
    [0xA5, 0x5A, 0xC3, 0x3C, low, high, 0x99, 0x66]
}

#[test]
fn a_slow_jittery_or_mobile_link_sees_no_resend_storm() {
    let slow = Link {
        rtt_ms: 300,
        jitter_ms: 60,
    };
    let mobile = Link {
        rtt_ms: 60,
        jitter_ms: 30,
    };
    type Shape = fn(&mut Net, u64);
    let cases: [(&str, Link, Shape, f64); 5] = [
        ("300 ms, up to 120 ms jitter", slow, |_, _| {}, 1.02),
        (
            "the same with 3 % loss",
            slow,
            |net, _| net.loss_percent = 3,
            1.1,
        ),
        (
            "60 ms, up to 60 ms jitter, 3 % loss",
            mobile,
            |net, _| net.loss_percent = 3,
            1.1,
        ),
        // Every 2.5 s the uplink's queue grows to 800 ms and empties again.
        (
            "60 ms, queue to 800 ms",
            mobile,
            |net, ms| {
                let at = ms % 2_500;
                net.queueing_ms = if at < 800 {
                    at
                } else {
                    1_600_u64.saturating_sub(at)
                };
            },
            1.5,
        ),
        (
            "60 ms, a 200 ms dropout every 2 s",
            mobile,
            |net, ms| {
                let down = ms % 2_000 >= 1_800;
                net.network(down);
            },
            1.5,
        ),
    ];
    eprintln!(
        "\n| input every 20 ms | datagrams before | after | input delay mean before | after | worst before | after |"
    );
    eprintln!("|---|---|---|---|---|---|---|");
    for (name, link, shape, most) in cases {
        let (before, start) = steady_input(link, Resend::Stock, shape);
        let (after, _) = steady_input(link, Resend::Nightjar, shape);
        let delays = |net: &Net| {
            let delays: Vec<u64> = (0..500)
                .map(|i| net.arrival(&message(i)).expect("lost") - start - i * 20)
                .collect();
            let mean = delays.iter().sum::<u64>() as f64 / 500.;
            (mean, delays.into_iter().max().unwrap())
        };
        let (sent_before, sent_after) = (before.sent_since(start), after.sent_since(start));
        let (was, is) = (delays(&before), delays(&after));
        eprintln!(
            "| {name} | {sent_before} | {sent_after} | {:.0} | {:.0} | {} | {} |",
            was.0, is.0, was.1, is.1
        );
        assert!(
            sent_after as f64 <= sent_before as f64 * most,
            "{name}: {sent_after} datagrams against {sent_before}"
        );
        assert!(
            is.0 <= was.0 + 1.,
            "{name}: input arrived later, {is:?} against {was:?}"
        );
        assert_eq!(after.disconnected_at, None);
        // In order, so nothing stale lands on something newer.
        let order: Vec<&Vec<u8>> = after
            .received
            .iter()
            .filter(|(at, _)| *at > start)
            .map(|(_, data)| data)
            .collect();
        let expected: Vec<Vec<u8>> = (0..500).map(|i| message(i).to_vec()).collect();
        assert!(
            order.into_iter().eq(expected.iter()),
            "{name}: out of order"
        );
    }
}

#[test]
fn a_hundred_messages_in_an_outage_resend_no_faster_than_the_link_answers() {
    eprintln!(
        "\n| 100 messages, 1 s outage, RTT | datagrams before | after | bytes before | after | peak per 100 ms after |"
    );
    eprintln!("|---|---|---|---|---|---|");
    for link in [
        LINKS[0],
        LINKS[1],
        LINKS[2],
        Link {
            rtt_ms: 300,
            jitter_ms: 60,
        },
    ] {
        let run = |resend| {
            let mut net = Net::new(link, resend, HostKind::Rubylight, TIMEOUT);
            let (start, base) = (net.now(), net.base());
            net.network(true);
            for i in 0..100 {
                net.send(&message(i));
            }
            net.run(1_000);
            net.network(false);
            let restored = net.now();
            net.run(4_000);
            for i in 0..100 {
                assert!(net.arrival(&message(i)).is_some(), "message {i} lost");
            }
            // The base only grows in the outage's wake: check what the outage itself saw.
            for i in 0..100 {
                let needle = message(i);
                let sent: Vec<u64> = net
                    .client_sent
                    .iter()
                    .filter(|(at, data)| {
                        (start..=restored).contains(at) && data.windows(8).any(|w| w == needle)
                    })
                    .map(|(at, _)| *at)
                    .collect();
                assert!(sent.len() >= 2, "message {i} was not resent on {link:?}");
                for pair in sent.windows(2) {
                    let gap = pair[1] - pair[0];
                    assert!(
                        gap >= base,
                        "message {i} resent after {gap} ms, base {base}, {link:?}"
                    );
                }
            }
            let sent: Vec<(u64, usize)> = net
                .client_sent
                .iter()
                .filter(|(at, _)| *at >= start)
                .map(|(at, data)| (*at, data.len()))
                .collect();
            let peak = (start..restored)
                .map(|from| {
                    sent.iter()
                        .filter(|(at, _)| (from..from + 100).contains(at))
                        .count()
                })
                .max()
                .unwrap();
            (
                sent.len(),
                sent.iter().map(|(_, len)| len).sum::<usize>(),
                peak,
            )
        };
        let (before, after) = (run(Resend::Stock), run(Resend::Nightjar));
        eprintln!(
            "| {} | {} | {} | {} | {} | {} |",
            link.rtt_ms, before.0, after.0, before.1, after.1, after.2
        );
    }
}

/// How long after the network stopped the client gave up, with input every 50 ms.
fn gives_up_after(
    link: Link,
    resend: Resend,
    timeout: Duration,
    shape: impl Fn(&mut Net, u64),
) -> Option<u64> {
    let mut net = Net::new(link, resend, HostKind::Rubylight, timeout);
    let start = net.now();
    for ms in 0..timeout.as_millis() as u64 * 2 + 5_000 {
        shape(&mut net, ms);
        // The first second only: later input would wait in the driver's queue.
        if ms < 1_000 && ms % 50 == 0 {
            net.send(&message(ms / 50));
        }
        net.tick();
        if let Some(at) = net.disconnected_at {
            return Some(at - start);
        }
    }
    None
}

#[test]
fn the_client_gives_up_on_a_dead_link_exactly_when_it_did() {
    eprintln!("\n| dead link | RTT | timeout | gives up after, before | after |");
    eprintln!("|---|---|---|---|---|");
    type Shape = fn(&mut Net, u64);
    let both: Shape = |net, _| net.network(true);
    let to_host: Shape = |net, _| net.to_host_down = true;
    let to_client: Shape = |net, _| net.to_client_down = true;
    for link in LINKS {
        for (name, shape) in [
            ("both ways", both),
            ("to the host", to_host),
            ("to the client", to_client),
        ] {
            for timeout in [TIMEOUT, Duration::from_secs(60)] {
                let before = gives_up_after(link, Resend::Stock, timeout, shape);
                let after = gives_up_after(link, Resend::Nightjar, timeout, shape);
                eprintln!(
                    "| {name} | {} | {timeout:?} | {before:?} | {after:?} |",
                    link.rtt_ms
                );
                assert!(before.is_some(), "stock ENet kept a dead link");
                assert_eq!(after, before, "{name} on {link:?}");
            }
        }
        // The host is heard for 200 ms of every 1.7 s and never hears the client: the resend
        // after a silence applies, and must not move the end either.
        let flapping: Shape = |net, ms| {
            net.to_host_down = true;
            net.to_client_down = ms % 1_700 < 1_500;
        };
        let before = gives_up_after(link, Resend::Stock, TIMEOUT, flapping);
        let after = gives_up_after(link, Resend::Nightjar, TIMEOUT, flapping);
        eprintln!(
            "| the host comes and goes | {} | {TIMEOUT:?} | {before:?} | {after:?} |",
            link.rtt_ms
        );
        assert!(before.is_some(), "stock ENet kept a host it never reached");
        assert_eq!(after, before, "the host comes and goes on {link:?}");
    }
}

/// The end must not depend on where a resend happens to fall: over many round trip times the last
/// one before the timeout comes anywhere, also right behind an early copy.
#[test]
fn a_host_that_never_hears_the_client_is_given_up_on_as_before_at_any_distance() {
    for rtt_ms in (60..=300).step_by(10) {
        for jitter_ms in [0, 10] {
            let link = Link { rtt_ms, jitter_ms };
            for heard_ms in [0, 200, 1_700] {
                // Never heard, now and then, or always.
                let shape = |net: &mut Net, ms: u64| {
                    net.to_host_down = true;
                    net.to_client_down = ms % 1_700 < 1_700 - heard_ms;
                };
                let before = gives_up_after(link, Resend::Stock, TIMEOUT, shape);
                let after = gives_up_after(link, Resend::Nightjar, TIMEOUT, shape);
                assert!(before.is_some(), "stock ENet kept a dead link");
                assert_eq!(after, before, "{link:?}, heard for {heard_ms} ms");
            }
        }
    }
}

/// Back to stock ENet's timing.
fn stock_resend(peer: &mut rusty_enet::Peer<Socket>) {
    peer.set_resend_cap(0, 0);
    peer.set_resend_after_silence(false);
}

#[derive(Debug, Copy, Clone)]
enum Traffic {
    Interactive,
    Bulk,
    Mixed,
}

/// Round-trip time 40 ms. Count datagrams and distinct arrival times at each
/// end on the clean link, where all datagrams in a batch wake the reader once.
fn transfer(
    from_host: bool,
    protected: bool,
    traffic: Traffic,
    loss: bool,
    channels: usize,
) -> (u32, u32, Vec<u64>) {
    use rubylight_protocol::control::BULK_CHANNEL;

    let mut net = Net::with_channels(
        Link {
            rtt_ms: 40,
            jitter_ms: 0,
        },
        Resend::Nightjar,
        HostKind::Rubylight,
        TIMEOUT,
        channels,
    );
    net.received.clear();
    net.client_received.clear();
    net.drop_counter = loss.then_some(88); // Drop a fragment of the first frame.
    net.datagrams = 0;
    net.arrivals = 0;
    let id = if from_host {
        net.host_peer.unwrap()
    } else {
        net.client_peer
    };
    let sender = if from_host {
        &mut net.host
    } else {
        &mut net.client
    };
    let tx = sender.peer_mut(id);
    if !protected {
        tx.set_bulk_channel(u8::MAX);
    } else if from_host {
        tx.set_bulk_channel(BULK_CHANNEL);
    }
    let protected = protected && channels > usize::from(BULK_CHANNEL);
    let bulk = tx.bulk_channel();
    assert_eq!(bulk, if protected { BULK_CHANNEL } else { 0 });
    let frames = [vec![1; 60 * 1024], vec![2; 65_490], vec![3; 64_540]];
    let loaded = !matches!(traffic, Traffic::Interactive);
    let frames = if loaded { &frames[..] } else { &frames[..0] };
    for frame in frames {
        tx.send(bulk, &Packet::reliable(frame.as_slice())).unwrap();
    }
    sender.flush();
    assert_eq!(sender.peer(id).has_unsent_reliable(), loaded && !protected);
    net.run(2);
    let sent = net.now();
    let sender = if from_host {
        &mut net.host
    } else {
        &mut net.client
    };
    let urgent = match traffic {
        Traffic::Bulk => &[][..],
        _ if from_host => &[0, 0],
        // Touch at 120 Hz during a 40 ms RTT, plus a recovery request.
        _ => &[1, 1, 1, 1, 1, 0],
    };
    for &channel in urgent {
        sender
            .peer_mut(id)
            .send(channel, &Packet::reliable(&[9; 64][..]))
            .unwrap();
    }
    sender.flush();
    net.run(1_000);
    let received = if from_host {
        net.client_received
    } else {
        net.received
    };
    let mut large = received
        .iter()
        .filter(|(_, p)| p.len() > 64)
        .map(|(_, p)| p);
    for frame in frames {
        assert_eq!(large.next(), Some(frame));
    }
    assert_eq!(received.len(), frames.len() + urgent.len());
    let waits: Vec<_> = received
        .iter()
        .filter(|(_, p)| p.len() == 64)
        .map(|(at, _)| at - sent)
        .collect();
    println!(
        "host={from_host} protected={protected} traffic={traffic:?} loss={loss} urgent_ms={waits:?} datagrams={} arrivals={} complete={}",
        net.datagrams,
        net.arrivals,
        received.last().unwrap().0 - sent
    );
    (net.datagrams, net.arrivals, waits)
}

#[test]
fn bulk_transfers_leave_room_for_urgent_messages_in_both_directions() {
    use Traffic::*;
    for from_host in [false, true] {
        let baseline = transfer(from_host, false, Interactive, false, 8);
        assert_eq!(transfer(from_host, true, Interactive, false, 8), baseline);
        let bulk_only = transfer(from_host, false, Bulk, false, 8);
        let reserved = transfer(from_host, true, Bulk, false, 8);
        assert_eq!(bulk_only.1, reserved.1);
        for loss in [false, true] {
            let old = transfer(from_host, false, Mixed, loss, 8);
            let new = transfer(from_host, true, Mixed, loss, 8);
            assert_eq!(transfer(from_host, true, Mixed, loss, 6), old);
            assert!(old.2.iter().all(|&ms| ms >= 80));
            assert_eq!(new.2, baseline.2);
        }
    }
}
