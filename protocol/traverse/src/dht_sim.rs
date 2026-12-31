//! A simulated internet for whole services: some thousand OpenDHT nodes with Kademlia tables,
//! two STUN servers, and a home router that gives every destination a port of its own. Nodes on
//! it ([`crate::node::Node`]) run their real code on a clock that goes [`SPEED`] times faster.
//! It counts what a home router sees: packets, bytes and different destinations.

use crate::{
    Millis,
    dht::{Id, StoredValue},
    msgpack::{self, Value},
};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// How much faster than real time the simulated internet runs.
const SPEED: u64 = 20;
/// Nodes in the directory, and how many entries in their tables are of nodes long gone.
const NODES: usize = 3_000;
const GONE_PER_CENT: u64 = 15;
/// Values expire after OpenDHT's ten minutes.
const EXPIRES: Millis = 10 * 60_000;
/// How long a home router keeps the port of a destination nothing is sent to (RFC 4787 asks for
/// at least two minutes).
pub(crate) const PORT_KEPT: Millis = 120_000;
/// Half past an hour: no record window changes during a test, unless it asks for that.
const UNIX: u64 = 1_800_001_800;

pub(crate) const STUN: [&str; 2] = ["192.0.2.1:3478", "192.0.2.2:3478"];

/// What one node sent, by when and where to, without the punched paths' own datagrams.
#[derive(Default)]
pub(crate) struct Traffic {
    sent: Mutex<Vec<(Millis, SocketAddr, usize)>>,
    received: AtomicU64,
}

/// What a home router saw of a node in one span of time.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Load {
    pub(crate) packets: usize,
    pub(crate) bytes: usize,
    pub(crate) destinations: usize,
}

impl Traffic {
    pub(crate) fn sent(&self, now: Millis, to: SocketAddr, datagram: &[u8]) {
        if !crate::wire::is_wire(datagram) {
            // With its IPv4 and UDP headers.
            self.sent
                .lock()
                .unwrap()
                .push((now, to, datagram.len() + 28));
        }
    }

    pub(crate) fn received(&self, bytes: usize) {
        self.received
            .fetch_add(bytes as u64 + 28, Ordering::Relaxed);
    }

    pub(crate) fn between(&self, from: Millis, to: Millis) -> Load {
        let sent = self.sent.lock().unwrap();
        let sent = sent.iter().filter(|(at, ..)| (from..to).contains(at));
        let mut load = Load::default();
        let mut destinations = HashSet::new();
        for (_, to, bytes) in sent {
            load.packets += 1;
            load.bytes += bytes;
            destinations.insert(*to);
        }
        load.destinations = destinations.len();
        load
    }

    /// The most ports a router held at once that keeps each for `kept` after its last packet.
    pub(crate) fn most_ports(&self, from: Millis, kept: Millis) -> usize {
        let sent = self.sent.lock().unwrap();
        let mut last: HashMap<SocketAddr, Millis> = HashMap::new();
        let mut most = 0;
        for &(at, to, _) in sent.iter() {
            last.insert(to, at);
            last.retain(|_, used| at.saturating_sub(*used) <= kept);
            if at >= from {
                most = most.max(last.len());
            }
        }
        most
    }
}

struct Peer {
    id: Id,
    address: SocketAddr,
    /// The nodes it knows, by index.
    table: Vec<usize>,
    alive: bool,
    /// Its round trip time.
    away: Millis,
}

struct InAir {
    due: Millis,
    to: Id,
    from: SocketAddr,
    datagram: Vec<u8>,
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

struct World {
    peers: Vec<Peer>,
    by_address: HashMap<SocketAddr, usize>,
    stored: HashMap<(usize, Id), Vec<(Millis, StoredValue)>>,
    /// The router's port for each destination, and when it was last used.
    ports: HashMap<(Id, SocketAddr), (u16, Millis)>,
    next_port: u16,
    in_air: Vec<InAir>,
    /// The router lets nothing out.
    down: bool,
    /// No name resolves.
    nameless: bool,
}

pub(crate) struct Net {
    started: Instant,
    unix: u64,
    bootstrap: SocketAddr,
    world: Mutex<World>,
}

static NETS: Mutex<Vec<Weak<Net>>> = Mutex::new(Vec::new());

/// The first 128 bits, by which the nodes are sorted and compared.
fn prefix(id: &Id) -> u128 {
    u128::from_be_bytes(id[..16].try_into().unwrap())
}

impl Net {
    /// A new internet; a node whose bootstrap is [`Self::bootstrap`] is on it.
    pub(crate) fn new(seed: u64) -> Arc<Self> {
        Self::at(seed, UNIX)
    }

    /// One that starts at `unix`.
    pub(crate) fn at(seed: u64, unix: u64) -> Arc<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let mut ids: Vec<Id> = (0..NODES)
            .map(|_| {
                let mut id = [0; 20];
                for part in id.chunks_mut(4) {
                    part.copy_from_slice(&(random.next() as u32).to_be_bytes());
                }
                id
            })
            .collect();
        ids.sort_unstable();
        let port = 4_222 + NEXT.fetch_add(1, Ordering::Relaxed) as u16;
        let mut peers: Vec<Peer> = ids
            .iter()
            .enumerate()
            .map(|(index, &id)| Peer {
                id,
                address: SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::new(11, 1, (index >> 8) as u8, index as u8)),
                    port,
                ),
                table: Vec::new(),
                alive: random.next() % 100 >= GONE_PER_CENT,
                away: 30 + random.next() % 170,
            })
            .collect();
        for (index, id) in ids.iter().enumerate() {
            let own = prefix(id);
            let mut table = Vec::new();
            // Eight of each bucket: the nodes that share exactly `shared` first bits with it.
            for shared in 0..24 {
                let low = (own ^ (1 << (127 - shared))) >> (127 - shared) << (127 - shared);
                let high = low | ((1u128 << (127 - shared)) - 1);
                let first = ids.partition_point(|id| prefix(id) < low);
                let end = ids.partition_point(|id| prefix(id) <= high);
                if end - first <= 8 {
                    table.extend(first..end);
                } else {
                    let mut picked = HashSet::new();
                    while picked.len() < 8 {
                        picked.insert(first + random.below(end - first));
                    }
                    table.extend(picked);
                }
            }
            peers[index].table = table;
        }
        let bootstrap = random.below(NODES);
        peers[bootstrap].alive = true;
        let net = Arc::new(Self {
            started: Instant::now(),
            unix,
            bootstrap: peers[bootstrap].address,
            world: Mutex::new(World {
                by_address: peers
                    .iter()
                    .enumerate()
                    .map(|(index, peer)| (peer.address, index))
                    .collect(),
                peers,
                stored: HashMap::new(),
                ports: HashMap::new(),
                next_port: 0,
                in_air: Vec::new(),
                down: false,
                nameless: false,
            }),
        });
        let mut nets = NETS.lock().unwrap();
        nets.retain(|net| net.strong_count() > 0);
        nets.push(Arc::downgrade(&net));
        net
    }

    pub(crate) fn of(bootstrap: &[String]) -> Option<Arc<Self>> {
        let nets = NETS.lock().unwrap();
        nets.iter()
            .filter_map(Weak::upgrade)
            .find(|net| bootstrap.contains(&net.bootstrap.to_string()))
    }

    pub(crate) fn bootstrap(&self) -> Vec<String> {
        vec![self.bootstrap.to_string()]
    }

    pub(crate) fn now(&self) -> Millis {
        self.started.elapsed().as_millis() as Millis * SPEED
    }

    pub(crate) fn unix(&self) -> u64 {
        self.unix + self.now() / 1_000
    }

    pub(crate) fn real(&self, millis: Millis) -> Duration {
        Duration::from_micros(millis * 1_000 / SPEED)
    }

    /// Whether the router lets anything out.
    pub(crate) fn set_down(&self, down: bool) {
        self.world.lock().unwrap().down = down;
    }

    /// Whether no name resolves either, as when the router itself is off.
    pub(crate) fn set_nameless(&self, nameless: bool) {
        self.world.lock().unwrap().nameless = nameless;
    }

    pub(crate) fn is_nameless(&self) -> bool {
        self.world.lock().unwrap().nameless
    }

    /// Every value anybody stored has expired.
    pub(crate) fn expire(&self) {
        self.world.lock().unwrap().stored.clear();
    }

    /// The `count` nodes closest to `target` go away, and everybody forgets them.
    pub(crate) fn vanish(&self, target: &Id, count: usize) {
        let mut world = self.world.lock().unwrap();
        let mut near: Vec<usize> = (0..NODES).filter(|&i| world.peers[i].alive).collect();
        near.sort_by_key(|&index| prefix(&world.peers[index].id) ^ prefix(target));
        near.truncate(count);
        for &index in &near {
            world.peers[index].alive = false;
        }
        for peer in &mut world.peers {
            peer.table.retain(|index| !near.contains(index));
        }
    }

    pub(crate) fn send(&self, sender: Id, to: SocketAddr, datagram: &[u8]) {
        let now = self.now();
        let mut world = self.world.lock().unwrap();
        if world.down {
            return;
        }
        let port = {
            world
                .ports
                .retain(|_, (_, used)| now.saturating_sub(*used) <= PORT_KEPT);
            let next = world.next_port;
            let entry = world.ports.entry((sender, to)).or_insert((next, now));
            entry.1 = now;
            let port = entry.0;
            world.next_port = (next + 1) % 1024;
            33_000 + port
        };
        let (away, reply) = if crate::stun::is_stun(datagram) {
            (40, stun_answer(datagram, port))
        } else {
            let Some(&index) = world.by_address.get(&to) else {
                return;
            };
            if !world.peers[index].alive {
                return;
            }
            let Some(reply) = world.answer(index, now, datagram) else {
                return;
            };
            (world.peers[index].away, reply)
        };
        world.in_air.push(InAir {
            due: now + away,
            to: sender,
            from: to,
            datagram: reply,
        });
    }

    /// What has arrived for `node`.
    pub(crate) fn receive(&self, node: Id) -> Vec<(SocketAddr, Vec<u8>)> {
        let now = self.now();
        let mut world = self.world.lock().unwrap();
        let (due, later) = std::mem::take(&mut world.in_air)
            .into_iter()
            .partition(|datagram| datagram.to == node && datagram.due <= now);
        world.in_air = later;
        let due: Vec<InAir> = due;
        due.into_iter().map(|d| (d.from, d.datagram)).collect()
    }
}

impl World {
    /// What a directory node answers to a `get` or a `put`.
    fn answer(&mut self, index: usize, now: Millis, datagram: &[u8]) -> Option<Vec<u8>> {
        let query = msgpack::decode(datagram)?;
        let tid = query.get("t")?.as_u64()?;
        let arguments = query.get("a")?;
        let target: Id = arguments.get("h")?.as_bytes()?.try_into().ok()?;
        let id = ("id", Value::bin(self.peers[index].id));
        let reply = if query.get("q")?.as_str()? == "put" {
            let value = StoredValue::from_msgpack(arguments.get("values")?.as_array()?.first()?)?;
            let vid = Value::Uint(value.id);
            let stored = self.stored.entry((index, target)).or_default();
            stored.retain(|(_, known)| known.id != value.id);
            stored.push((now, value));
            Value::map([id, ("vid", vid)])
        } else {
            let mut near = self.peers[index].table.clone();
            near.sort_by_key(|&other| prefix(&self.peers[other].id) ^ prefix(&target));
            let mut compact = Vec::new();
            for &other in near.iter().take(8) {
                let peer = &self.peers[other];
                compact.extend(peer.id);
                let IpAddr::V4(ip) = peer.address.ip() else {
                    unreachable!()
                };
                compact.extend(ip.octets());
                compact.extend(peer.address.port().to_be_bytes());
            }
            let values = self
                .stored
                .get(&(index, target))
                .map_or_else(Vec::new, |v| {
                    v.iter()
                        .filter(|(at, _)| now.saturating_sub(*at) < EXPIRES)
                        .map(|(_, value)| value.to_msgpack())
                        .collect()
                });
            Value::map([
                id,
                ("n4", Value::bin(compact)),
                ("token", Value::bin(*b"token")),
                ("values", Value::Array(values)),
            ])
        };
        Some(
            Value::map([
                ("r", reply),
                ("t", Value::Uint(tid)),
                ("y", Value::str("r")),
            ])
            .encode(),
        )
    }
}

/// A STUN server's answer to `request` that came from public `port`.
fn stun_answer(request: &[u8], port: u16) -> Vec<u8> {
    let mut answer = vec![0x01, 0x01, 0, 12];
    answer.extend(&request[4..20]);
    answer.extend([0x00, 0x20, 0, 8, 0, 1]);
    answer.extend((port ^ 0x2112).to_be_bytes());
    let ip = u32::from(Ipv4Addr::new(198, 51, 100, 1)) ^ crate::stun::COOKIE;
    answer.extend(ip.to_be_bytes());
    answer
}
