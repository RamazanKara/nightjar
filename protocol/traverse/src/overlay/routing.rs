//! An overlay peer has a process-local address in the IPv6 discard prefix.
//! It never goes to the OS, DHT or STUN. The slot keeps overlapping IPv4 networks apart.

use super::{PORT, Profile, REGISTRY, profiles};
use crate::{
    crypto,
    node::{Node, unix_now},
    record::{Keys, Nat, Record, Role},
    wire,
};
use serde_json::Value;
use std::{
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc,
    },
    task::Poll,
    thread,
    time::{Duration, Instant},
};

const PREFIX: u128 = 0x0100_0000_0000_0000_0000_0000_0000_0000;
pub(crate) const LOST: &str = "private network disconnected";
pub(crate) const RETRY: &[u8] = b"RLN1";
const QUERY: &[u8] = b"RLN1";
static NEXT: AtomicU32 = AtomicU32::new(1);
pub(crate) type Receiver = Arc<dyn Fn(&mut [u8], SocketAddr) -> bool + Send + Sync>;
static HOST: Mutex<Option<Receiver>> = Mutex::new(None);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    id: String,
    addr: SocketAddr,
}

impl Destination {
    pub(super) fn peer(id: String, ip: Ipv4Addr) -> Self {
        Self {
            id,
            addr: (ip, PORT).into(),
        }
    }

    /// Match an already connected tunnel without querying either SDK.
    pub fn carries(&self, peer: SocketAddr) -> bool {
        socket_for(peer)
            .is_some_and(|(p, addr)| self.addr == addr && super::matches_selector(&self.id, &p.id))
    }

    pub fn same_peer(&self, peer: &Self) -> bool {
        self.addr == peer.addr && super::matches_selector(&self.id, &peer.id)
    }

    // Key attempts by the actual local identity and the paired destination.
    // A replacement socket or a different address on this device is the same attempt.
    fn ready(&self, profile: &Profile, tried: &[Self]) -> Option<Self> {
        (super::matches_selector(&profile.id, &self.id)
            && !profile.config.stop.load(Ordering::Acquire)
            && matches!(*profile.status.lock().unwrap(), super::Status::Online(_))
            && !tried
                .iter()
                .any(|d| d.id == profile.id && d.addr == self.addr))
        .then(|| Self {
            id: profile.id.clone(),
            addr: self.addr,
        })
    }

    pub(crate) fn first_ready(targets: &[Self], current: &[Self], tried: &[Self]) -> Option<Self> {
        let profiles = profiles();
        targets
            .iter()
            .filter(|target| current.contains(target))
            .find_map(|target| profiles.iter().find_map(|p| target.ready(p, tried)))
    }

    pub fn parse(value: &Value) -> Vec<Self> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .take(super::LIMIT)
            .filter_map(|v| {
                let id = v["id"].as_str()?;
                let addr: SocketAddr = v["address"].as_str()?.parse().ok()?;
                (id.len() == 32
                    && id.bytes().all(|c| c.is_ascii_hexdigit())
                    && addr.port() == PORT
                    && valid(addr))
                .then(|| Self {
                    id: id.into(),
                    addr,
                })
            })
            .collect()
    }
}

fn valid(addr: SocketAddr) -> bool {
    matches!(addr, SocketAddr::V4(a) if a.port() != 0
        && !a.ip().is_loopback()
        && !a.ip().is_unspecified()
        && !a.ip().is_multicast()
        && !a.ip().is_broadcast())
}

pub fn is_virtual(addr: SocketAddr) -> bool {
    matches!(addr, SocketAddr::V6(v) if u128::from(*v.ip()) >> 64 == PREFIX >> 64)
}
fn address(slot: u32, peer: SocketAddr) -> SocketAddr {
    let SocketAddr::V4(peer) = peer else {
        unreachable!()
    };
    let ip = PREFIX | (u128::from(slot) << 32) | u128::from(u32::from(*peer.ip()));
    SocketAddr::new(Ipv6Addr::from(ip).into(), peer.port())
}
fn unpack(addr: SocketAddr) -> Option<(u32, SocketAddr)> {
    let SocketAddr::V6(addr) = addr else {
        return None;
    };
    let ip = u128::from(*addr.ip());
    (ip >> 64 == PREFIX >> 64).then(|| {
        (
            (ip >> 32) as u32,
            SocketAddr::new(Ipv4Addr::from(ip as u32).into(), addr.port()),
        )
    })
}

pub(super) struct Routes {
    slot: AtomicU32,
    users: Mutex<Vec<crate::tunnel::NetworkPath>>,
    clients: Mutex<Vec<(SocketAddr, Receiver)>>,
}

impl Routes {
    pub(super) fn new() -> Self {
        Self {
            slot: AtomicU32::new(NEXT.fetch_add(1, Ordering::Relaxed)),
            users: Mutex::new(Vec::new()),
            clients: Mutex::new(Vec::new()),
        }
    }
    fn slot(&self) -> u32 {
        self.slot.load(Ordering::Acquire)
    }

    pub(super) fn retire(&self) {
        let paths = std::mem::take(&mut *self.users.lock().unwrap());
        for path in paths {
            path.disconnect();
        }
        self.clients.lock().unwrap().clear();
        // Reopening, even with the same IPv4 address, starts a new generation.
        self.slot
            .store(NEXT.fetch_add(1, Ordering::Relaxed), Ordering::Release);
    }

    pub(super) fn dispatch(&self, peer: SocketAddr, data: &mut [u8]) {
        if !valid(peer) || !(wire::is_wire(data) || data.starts_with(QUERY) && data.len() <= 128) {
            return;
        }
        let receiver = if REGISTRY.get().is_some_and(|r| r.host) {
            HOST.lock().unwrap().clone()
        } else {
            self.clients
                .lock()
                .unwrap()
                .iter()
                .find(|(p, _)| *p == peer)
                .map(|(_, r)| r.clone())
        };
        if let Some(rx) = receiver {
            rx(data, address(self.slot(), peer));
        }
    }
}

pub(crate) fn listen(node: &Node) {
    *HOST.lock().unwrap() = Some(node.overlay_receiver());
}

fn socket_for(to: SocketAddr) -> Option<(Arc<Profile>, SocketAddr)> {
    let (slot, peer) = unpack(to)?;
    let reg = REGISTRY.get()?;
    let list = reg.profiles.lock().unwrap();
    let p = list.iter().find(|p| p.routes.slot() == slot)?;
    Some((p.clone(), peer))
}
pub(crate) fn watch(peer: SocketAddr, path: crate::tunnel::NetworkPath) {
    if let Some((profile, _)) = socket_for(peer) {
        let mut users = profile.routes.users.lock().unwrap();
        users.retain(|p| p.active());
        users.push(path);
    }
}

pub(crate) fn send(to: SocketAddr, data: &[u8]) -> io::Result<usize> {
    if !wire::is_wire(data) && !data.starts_with(QUERY) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let (p, peer) = socket_for(to).ok_or(io::ErrorKind::NotConnected)?;
    let socket = p.socket.read().unwrap();
    socket
        .as_ref()
        .ok_or(io::ErrorKind::NotConnected)?
        .send_to(data, peer)
}

/// The displayed provider is independent of the current peer path. Never make
/// an SDK query under the client's tunnel registry lock.
pub fn provider(addr: SocketAddr) -> Option<crate::path::Path> {
    let (p, _) = socket_for(addr)?;
    Some(if p.provider == "tailscale" {
        crate::path::Path::Tailscale
    } else {
        crate::path::Path::ZeroTier
    })
}

pub fn route(addr: SocketAddr) -> Option<(&'static str, &'static str)> {
    let (p, peer) = socket_for(addr)?;
    let socket = p.socket.read().unwrap();
    Some((
        if p.provider == "tailscale" {
            "tailscale"
        } else {
            "zerotier"
        },
        socket.as_ref()?.path(peer.ip()),
    ))
}

fn seal(record: &Record, keys: &Keys) -> Vec<u8> {
    let mut data = QUERY.to_vec();
    data.extend(record.seal(keys, crypto::random()));
    data
}

pub(crate) fn answer(
    data: &[u8],
    keys: &Keys,
    session: [u8; 16],
    ports: crate::record::Ports,
) -> Option<Vec<u8>> {
    let request = Record::open(keys, Role::Client, data.strip_prefix(QUERY)?)?;
    if request.time.abs_diff(unix_now()) > 300
        || request.ports.is_some()
        || !request.endpoints.is_empty()
    {
        return None;
    }
    Some(seal(
        &Record {
            role: Role::Host,
            session,
            peer_session: request.session,
            time: unix_now(),
            nat: Nat::Unknown,
            endpoints: vec![],
            ports: Some(ports),
        },
        keys,
    ))
}

fn register(profile: &Profile, peer: SocketAddr, rx: Receiver) {
    let mut clients = profile.routes.clients.lock().unwrap();
    clients.retain(|(p, r)| *p != peer && r(&mut [], *p));
    clients.push((peer, rx));
}

const PROBE_INTERVAL: Duration = Duration::from_millis(300);
const PROBE_ROUNDS: u32 = 5;

struct Probe {
    replies: mpsc::Receiver<Record>,
    peers: Vec<SocketAddr>,
    deadline: Instant,
    // Dropping the probe wakes the sender, even if a native tunnel stays up.
    _cancel: mpsc::Sender<()>,
}

impl Probe {
    pub(crate) fn poll(&self) -> Poll<Option<Record>> {
        match self.replies.try_recv() {
            Ok(mut found) => {
                // Race authenticated punches on the other matching memberships too.
                for peer in &self.peers {
                    if !found.endpoints.contains(peer) {
                        found.endpoints.push(*peer);
                    }
                }
                Poll::Ready(Some(found))
            }
            Err(mpsc::TryRecvError::Empty) if Instant::now() < self.deadline => Poll::Pending,
            Err(_) => Poll::Ready(None),
        }
    }
}

/// Keep challenging newly available identities until a path connects. Each
/// authenticated reply is consumed once, even when several arrive together.
pub(crate) struct Probes<'a> {
    node: &'a Node,
    keys: &'a Keys,
    targets: &'a [Destination],
    tried: &'a Mutex<Vec<Destination>>,
    pending: Vec<Probe>,
}

impl<'a> Probes<'a> {
    pub(crate) fn new(
        node: &'a Node,
        keys: &'a Keys,
        targets: &'a [Destination],
        tried: &'a Mutex<Vec<Destination>>,
    ) -> Self {
        Self {
            node,
            keys,
            targets,
            tried,
            pending: Vec::new(),
        }
    }

    pub(crate) fn pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(crate) fn next_reply(&mut self) -> Option<Record> {
        self.pending
            .extend(probe(self.node, self.keys, self.targets, self.tried));
        let mut answer = None;
        self.pending.retain(|probe| {
            if answer.is_some() {
                return true;
            }
            match probe.poll() {
                Poll::Pending => true,
                Poll::Ready(reply) => {
                    answer = reply;
                    false
                }
            }
        });
        answer
    }
}

/// Send the current challenge on admitted networks only. A stale public directory entry
/// cannot override the live, paired answer. No server name or key leaves in clear text.
fn probe(
    node: &Node,
    keys: &Keys,
    targets: &[Destination],
    tried: &Mutex<Vec<Destination>>,
) -> Option<Probe> {
    if targets.is_empty() {
        return None;
    }
    let profiles = profiles();
    let mut ready = vec![];
    let mut tried = tried.lock().unwrap();
    for target in targets {
        for profile in &profiles {
            if let Some(route) = target.ready(profile, &tried) {
                tried.push(route);
                ready.push((
                    profile,
                    target.addr,
                    address(profile.routes.slot(), target.addr),
                ));
            }
        }
    }
    drop(tried);
    if ready.is_empty() {
        return None;
    }
    let challenge = crypto::random();
    let request = seal(
        &Record {
            role: Role::Client,
            time: unix_now(),
            session: challenge,
            peer_session: [0; 16],
            nat: Nat::Unknown,
            endpoints: vec![],
            ports: None,
        },
        keys,
    );
    let (tx, rx) = mpsc::sync_channel(4);
    let deliver = node.overlay_receiver();
    let keys = keys.clone();
    let receiver: Receiver = Arc::new(move |data, from| {
        if let Some(response) = data.strip_prefix(QUERY) {
            if let Some(mut found) = Record::open(&keys, Role::Host, response)
                && found.peer_session == challenge
                && found.ports.is_some()
            {
                found.endpoints = vec![from];
                found.nat = Nat::Unknown;
                let _ = tx.try_send(found);
            }
            true
        } else {
            deliver(data, from)
        }
    });
    let mut peers = vec![];
    for (profile, addr, peer) in ready {
        register(profile, addr, receiver.clone());
        peers.push(peer);
    }
    let (cancel, stopped) = mpsc::channel();
    let probe = Probe {
        replies: rx,
        peers: peers.clone(),
        deadline: Instant::now() + PROBE_INTERVAL * PROBE_ROUNDS,
        _cancel: cancel,
    };
    let node = node.clone();
    thread::Builder::new()
        .name("private network probe".into())
        .spawn(move || {
            for _ in 0..PROBE_ROUNDS {
                for &peer in &peers {
                    if node.is_stopped() || stopped.try_recv() != Err(mpsc::TryRecvError::Empty) {
                        return;
                    }
                    let _ = send(peer, &request);
                }
                if stopped.recv_timeout(PROBE_INTERVAL) != Err(mpsc::RecvTimeoutError::Timeout) {
                    break;
                }
            }
        })
        .ok()?;
    Some(probe)
}

#[cfg(test)]
mod tests;
