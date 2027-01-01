//! One punched path between a device and its host, and what runs over it.
//!
//! On the device ([`Bridge::Device`]) the tunnel binds the host's own TCP ports (HTTP, HTTPS,
//! RTSP) and media ports (video, audio, control, microphone) on a loopback address, or others in
//! their place where a program of the device is in the way ([`local_end`]). The client
//! talks to that address as if it were the host: each TCP connection becomes a stream of the
//! reliable layer, each media datagram goes through sealed as it came.
//!
//! On the host ([`Bridge::Host`]) each stream becomes a TCP connection to the host's own port,
//! and each media channel a UDP socket that sends to the host's media port. Both connect from a
//! loopback address of the device's own, so the host tells tunnelled devices apart the way it
//! tells devices apart on the network: by address.

use crate::{
    Millis,
    node::{self, Node},
    peers,
    punch::{self, Puncher},
    record::{PathKeys, Ports, Role},
    stream::{Event, Reliable, StreamId},
    wire::{self, CHANNELS, Kind, Opener, Sealer},
};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{
        IpAddr, Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket,
    },
    sync::{
        Arc, Condvar, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

/// The stream targets: which TCP port of the host a stream reaches.
pub const TARGET_HTTP: u8 = 0;
pub const TARGET_HTTPS: u8 = 1;
pub const TARGET_RTSP: u8 = 2;

/// A connected path sends a keepalive when it has sent nothing for this long: NATs drop idle
/// UDP mappings after 30 s or more.
const KEEPALIVE: Millis = 10_000;
/// A connected path that heard something within this long is [`Tunnel::healthy`]: the peer's
/// keepalive (every [`KEEPALIVE`]) and a margin for a lost one.
pub const HEALTHY_FOR: Millis = KEEPALIVE + 5_000;
/// A path that hears nothing for this long is gone.
const IDLE: Millis = 45_000;
pub(crate) const PEER_TIMEOUT: &str = "the other side stopped answering";
/// The device closes a path that carried no connection and no media for this long: the host
/// list's polls and streams keep it up, and a later connect punches again.
const UNUSED: Millis = 120_000;
/// The path thread sleeps until its next deadline (a punch, a retransmission, a keepalive, a
/// timeout), or until something earlier is due, but never longer than this.
const LONGEST_SLEEP: Millis = KEEPALIVE;
/// The sequence numbers each tunnel may send: weeks of a stream at a million datagrams a second.
const TUNNEL_SEQUENCES: u64 = 1 << 40;
/// Where the next tunnel's sequence numbers start, for every tunnel of this process. A path's
/// key depends only on the two sessions, and the host can start a tunnel for a device session
/// again (once it has forgotten that the session ended, while the device still punches for it):
/// each tunnel takes its own [`TUNNEL_SEQUENCES`], so no nonce repeats under a key.
static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);

fn tcp_port(ports: &Ports, target: u8) -> Option<u16> {
    match target {
        TARGET_HTTP => Some(ports.http),
        TARGET_HTTPS => Some(ports.https),
        TARGET_RTSP => Some(ports.rtsp),
        _ => None,
    }
}

fn media_port(ports: &Ports, channel: u8) -> Option<u16> {
    match channel {
        wire::CHANNEL_VIDEO => Some(ports.video),
        wire::CHANNEL_AUDIO => Some(ports.audio),
        wire::CHANNEL_CONTROL => Some(ports.control),
        wire::CHANNEL_MIC => Some(ports.mic),
        _ => None,
    }
}

/// What the tunnel connects to on its side.
#[derive(Clone, Debug)]
pub enum Bridge {
    /// The device: stand in for the host's ports at `local`, a loopback address ([`local_end`]).
    Device { local: IpAddr, ports: Ports },
    /// The host: reach the host's ports at `service` from `source`, the device's loopback
    /// address on this PC. Every socket it opens is registered in [`crate::peers`] under
    /// `device` before it sends, so the host never trusts it as a local peer.
    Host {
        service: IpAddr,
        source: IpAddr,
        ports: Ports,
        device: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Punching,
    Connected(SocketAddr),
    /// Gone, and why.
    Closed(String),
}

/// Maximum unread incoming bytes buffered across local connection writers before applying
/// backpressure to the reliable receive window.
pub(super) const MAX_RECEIVE_QUEUE: usize = crate::stream::SEND_BUFFER;
/// Maximum concurrent TCP streams bridged per host tunnel.
pub(super) const MAX_CONNECTIONS: usize = 64;

struct QueuedData {
    data: Vec<u8>,
    queued: Arc<AtomicUsize>,
}

impl QueuedData {
    fn new(data: Vec<u8>, queued: Arc<AtomicUsize>) -> Self {
        queued.fetch_add(data.len(), Ordering::AcqRel);
        Self { data, queued }
    }

    /// Atomically accounts for freeing this chunk and returns `(previous_queued, new_queued)`
    /// so backpressure wake decisions never race between `load` and `Drop::drop`.
    fn release(mut self) -> (usize, usize) {
        let len = self.data.len();
        self.data.clear();
        let prev = self.queued.fetch_sub(len, Ordering::AcqRel);
        (prev, prev.saturating_sub(len))
    }
}

impl Drop for QueuedData {
    fn drop(&mut self) {
        let len = self.data.len();
        if len != 0 {
            self.queued.fetch_sub(len, Ordering::Release);
        }
    }
}

enum Outgoing {
    Data(QueuedData),
    Finish,
    Reset,
}

struct Connection {
    writer: mpsc::Sender<Outgoing>,
    /// The peer finished its side, and so did ours.
    finished_in: bool,
    finished_out: bool,
}

struct Inner {
    puncher: Puncher,
    reliable: Reliable,
    dispatching: bool,
    peer: Option<SocketAddr>,
    last_sent: Millis,
    connections: HashMap<StreamId, Connection>,
    closed: Option<String>,
}

/// Lock-free `Option<SocketAddr>` for IPv4 endpoints (all internet-play paths), with an
/// `RwLock` fallback if an IPv6 endpoint is ever stored, plus an atomic outer-IP-family
/// snapshot (0 unknown, 4 IPv4, 6 IPv6) for cheap hot-path checks.
struct AtomicAddr {
    /// `0` = None, bit 63 set = IPv4 `(port << 32) | ip_u32`, `1` = IPv6 stored in `v6`.
    packed: AtomicU64,
    /// `0` = None/unknown, `4` = IPv4, `6` = IPv6.
    family: AtomicU8,
    v6: RwLock<Option<SocketAddr>>,
}

impl AtomicAddr {
    const V6_SENTINEL: u64 = 1;
    const V4_FLAG: u64 = 1 << 63;

    fn new() -> Self {
        Self {
            packed: AtomicU64::new(0),
            family: AtomicU8::new(0),
            v6: RwLock::new(None),
        }
    }

    #[inline]
    fn load(&self) -> Option<SocketAddr> {
        let bits = self.packed.load(Ordering::Acquire);
        if bits == 0 {
            None
        } else if bits & Self::V4_FLAG != 0 {
            let ip = Ipv4Addr::from(bits as u32);
            let port = ((bits >> 32) & 0xFFFF) as u16;
            Some(SocketAddr::V4(SocketAddrV4::new(ip, port)))
        } else {
            *self.v6.read().unwrap()
        }
    }

    /// Cheap lock-free outer family: 0 unknown, 4 IPv4, 6 IPv6.
    #[inline]
    fn family(&self) -> u8 {
        self.family.load(Ordering::Acquire)
    }

    fn store(&self, addr: Option<SocketAddr>) {
        // Serialize all transitions under `v6.write()` (writes only happen on endpoint
        // change/roam, never on steady-state packets) so concurrent stores cannot tear
        // `packed` against `v6`. Keep `*v6` populated on V6 -> V4 so a lock-free `load()`
        // that just observed `V6_SENTINEL` returns the previous V6 address instead of a
        // phantom `None`.
        let mut v6 = self.v6.write().unwrap();
        match addr {
            None => {
                self.packed.store(0, Ordering::Release);
                self.family.store(0, Ordering::Release);
                *v6 = None;
            }
            Some(SocketAddr::V4(v4)) => {
                let bits =
                    Self::V4_FLAG | (u64::from(v4.port()) << 32) | u64::from(u32::from(*v4.ip()));
                self.packed.store(bits, Ordering::Release);
                self.family.store(4, Ordering::Release);
            }
            Some(addr_v6 @ SocketAddr::V6(_)) => {
                *v6 = Some(addr_v6);
                self.packed.store(Self::V6_SENTINEL, Ordering::Release);
                self.family.store(6, Ordering::Release);
            }
        }
    }
}

struct Shared {
    node: Node,
    role: Role,
    bridge: Bridge,
    sealer: Sealer,
    /// Apart from `inner`, so decrypting a datagram never waits on the reliable layer.
    opener: Mutex<Opener>,
    inner: Mutex<Inner>,
    /// The peer while the path is connected and open, else None: `inner`'s state, kept here so
    /// media needs no `inner` lock or `RwLock` on the IPv4 hot path. Written only with `inner`
    /// held ([`Tunnel::publish`]).
    connected: AtomicAddr,
    /// Monotonic revision shared with the host (or local to this tunnel): bumped whenever the
    /// outer peer connects, roams or disconnects, and by the host on tunnel replacement/removal.
    outer_revision: Arc<AtomicU64>,
    /// Local media-socket sends dropped because the nonblocking bridge socket was congested.
    local_congestion_drops: AtomicU64,
    /// When an authenticated datagram last came in.
    last_heard: AtomicU64,
    /// When the path last carried media or a stream segment, or a connection opened.
    last_used: AtomicU64,
    capacity: Condvar,
    /// Wakes the path thread ([`Tunnel::wake_by`]); `woken` says it was woken.
    wake: Condvar,
    woken: Mutex<bool>,
    /// What the path thread sleeps until, u64::MAX while it is awake.
    sleeping_until: AtomicU64,
    /// When the device's session began on its clock (unix seconds, 0 unknown): from the stamp
    /// of the punch that started the path, or the device's record. The host replaces a connected
    /// path only for a session that began later ([`Tunnel::set_epoch`]).
    epoch: AtomicU64,
    /// How often the path thread went round.
    #[cfg(test)]
    rounds: AtomicU64,
    #[cfg(test)]
    dispatch_during_open: AtomicBool,
    stopped: AtomicBool,
    queued: Arc<AtomicUsize>,
    /// The device's media sockets, and where its client last sent from on each. Taken on close so
    /// the UDP ports drop as soon as each media forwarder wakes, even while another handle still
    /// holds `Arc<Shared>`.
    media: Vec<RwLock<Option<Arc<MediaEnd>>>>,
    listeners: Mutex<Vec<SocketAddr>>,
    /// Tells [`local_end`] of the device's ports until the path closes.
    registration: Mutex<Option<own_ports::Registration>>,
}

struct MediaEnd {
    socket: UdpSocket,
    client: AtomicAddr,
    /// The host side's registration of this socket as a tunnelled peer.
    _mark: Option<peers::Mark>,
}

#[derive(Clone)]
pub struct Tunnel {
    shared: Arc<Shared>,
}

/// Only weak references are held by a membership. A migrated path belongs
/// to its new peer and must survive removal of the old membership.
pub(crate) struct NetworkPath(std::sync::Weak<Shared>, SocketAddr);

impl NetworkPath {
    pub(crate) fn active(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|s| s.connected.load() == Some(self.1))
    }

    pub(crate) fn disconnect(self) {
        if let Some(shared) = self.0.upgrade()
            && shared.connected.load() == Some(self.1)
        {
            Tunnel { shared }.close(crate::overlay::LOST);
        }
    }
}

impl Tunnel {
    /// Starts a path: binds the bridge's sockets, then punches `candidates` while the node's
    /// handler feeds it datagrams ([`Tunnel::receive`]). `session` is the device's session nonce.
    pub fn start(
        node: Node,
        role: Role,
        keys: PathKeys,
        session: [u8; 16],
        candidates: Vec<SocketAddr>,
        bridge: Bridge,
    ) -> io::Result<Self> {
        Self::start_with_revision(node, role, keys, session, candidates, bridge, None)
    }

    /// Like [`Tunnel::start`], publishing outer-peer changes into `revision` so the host can
    /// expose one monotonic route revision across every tunnel plus replacement/removal.
    pub(crate) fn start_with_revision(
        node: Node,
        role: Role,
        keys: PathKeys,
        session: [u8; 16],
        candidates: Vec<SocketAddr>,
        bridge: Bridge,
        outer_revision: Option<Arc<AtomicU64>>,
    ) -> io::Result<Self> {
        let (send_key, receive_key) = match role {
            Role::Host | Role::WakeRelay => (keys.host_to_client, keys.client_to_host),
            Role::Client | Role::WakeRequester => (keys.client_to_host, keys.host_to_client),
        };
        let now = node.now();
        let mut media_ends = Vec::with_capacity(CHANNELS);
        // Every port is bound before a thread starts, so a port in use leaves no thread behind
        // holding the others.
        let mut listeners = Vec::new();
        let mut registration = None;
        match &bridge {
            Bridge::Device { local, ports } => {
                let sockets = own_ports::open(*local, ports)?;
                listeners = sockets.listeners;
                registration = Some(sockets.registration);
                media_ends.extend(sockets.media.into_iter().map(|socket| {
                    socket.map(|socket| {
                        Arc::new(MediaEnd {
                            socket,
                            client: AtomicAddr::new(),
                            _mark: None,
                        })
                    })
                }));
            }
            Bridge::Host {
                source,
                ports,
                device,
                ..
            } => {
                for channel in 0..CHANNELS as u8 {
                    media_ends.push(match media_port(ports, channel).filter(|port| *port != 0) {
                        Some(_) => {
                            let socket = node::bind_media_udp(SocketAddr::new(*source, 0))?;
                            // Registered before the first datagram reaches the host's media ports.
                            let mark = peers::register(socket.local_addr()?, device);
                            Some(Arc::new(MediaEnd {
                                socket,
                                client: AtomicAddr::new(),
                                _mark: Some(mark),
                            }))
                        }
                        None => None,
                    });
                }
            }
        }
        for end in media_ends.iter().flatten() {
            end.socket.set_nonblocking(true)?;
        }
        let media = media_ends.iter().cloned().map(RwLock::new).collect();
        let shared = Arc::new(Shared {
            role,
            bridge: bridge.clone(),
            sealer: Sealer::starting_at(
                &send_key,
                keys.tag,
                session,
                NEXT_SEQ.fetch_add(TUNNEL_SEQUENCES, Ordering::Relaxed),
            ),
            opener: Mutex::new(Opener::new(&receive_key, keys.tag)),
            inner: Mutex::new(Inner {
                puncher: Puncher::new(candidates, now),
                reliable: Reliable::new(role == Role::Client),
                dispatching: false,
                peer: None,
                last_sent: now,
                connections: HashMap::new(),
                closed: None,
            }),
            connected: AtomicAddr::new(),
            outer_revision: outer_revision.unwrap_or_else(|| Arc::new(AtomicU64::new(0))),
            local_congestion_drops: AtomicU64::new(0),
            last_heard: AtomicU64::new(now),
            last_used: AtomicU64::new(now),
            node,
            capacity: Condvar::new(),
            wake: Condvar::new(),
            woken: Mutex::new(false),
            sleeping_until: AtomicU64::new(u64::MAX),
            epoch: AtomicU64::new(0),
            #[cfg(test)]
            rounds: AtomicU64::new(0),
            #[cfg(test)]
            dispatch_during_open: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            queued: Arc::new(AtomicUsize::new(0)),
            media,
            listeners: Mutex::new(Vec::new()),
            registration: Mutex::new(registration),
        });
        let tunnel = Self { shared };
        for (listener, target) in listeners {
            tunnel
                .shared
                .listeners
                .lock()
                .unwrap()
                .push(listener.local_addr()?);
            let accepting = tunnel.clone();
            thread::Builder::new()
                .name("internet play accept".into())
                .spawn(move || accepting.accept(listener, target))?;
        }
        for (channel, end) in media_ends.into_iter().enumerate() {
            if let Some(end) = end {
                let forwarding = tunnel.clone();
                thread::Builder::new()
                    .name("internet play media".into())
                    .spawn(move || forwarding.forward_media(channel as u8, end))?;
            }
        }
        let ticking = tunnel.clone();
        thread::Builder::new()
            .name("internet play path".into())
            .spawn(move || ticking.run())?;
        Ok(tunnel)
    }

    pub fn state(&self) -> State {
        let inner = self.shared.inner.lock().unwrap();
        if let Some(reason) = &inner.closed {
            return State::Closed(reason.clone());
        }
        match inner.puncher.state() {
            punch::State::Connected(_) => {
                State::Connected(inner.peer.expect("a connected path has a peer"))
            }
            _ => State::Punching,
        }
    }

    /// Notes when the device's session began, in unix seconds.
    pub fn set_epoch(&self, unix: u64) {
        self.shared.epoch.store(unix, Ordering::Relaxed);
    }

    /// When the device's session began (unix seconds), 0 when unknown.
    pub fn epoch(&self) -> u64 {
        self.shared.epoch.load(Ordering::Relaxed)
    }

    /// The connected outer peer address this path currently sends to, if connected.
    pub fn outer_peer(&self) -> Option<SocketAddr> {
        self.shared.connected.load()
    }

    /// Whether the connected outer path is IPv6: `Some(false)` for IPv4, `Some(true)` for IPv6,
    /// `None` while not connected.
    pub fn outer_is_ipv6(&self) -> Option<bool> {
        match self.shared.connected.family() {
            4 => Some(false),
            6 => Some(true),
            _ => None,
        }
    }

    /// Monotonic revision of outer peer connect/roam/disconnect (and host replacement/removal).
    pub fn outer_revision(&self) -> u64 {
        self.shared.outer_revision.load(Ordering::Acquire)
    }

    /// The host-side inner source address this tunnel connects from, if it is a host tunnel.
    pub(crate) fn host_source(&self) -> Option<IpAddr> {
        match &self.shared.bridge {
            Bridge::Host { source, .. } => Some(source.to_canonical()),
            Bridge::Device { .. } => None,
        }
    }

    /// Congestion drops seen by this tunnel: its own local media-socket send drops plus the
    /// node socket's congestion drops from [`Node::congestion_drops`]. The node counter is
    /// shared across every tunnel and rendezvous datagram on that socket, not broken down per
    /// tunnel.
    pub fn congestion_drops(&self) -> u64 {
        self.shared
            .node
            .congestion_drops()
            .saturating_add(self.shared.local_congestion_drops.load(Ordering::Relaxed))
    }

    /// The path is connected and its peer was heard from lately ([`HEALTHY_FOR`]): there is
    /// nothing to look for in the DHT on its behalf.
    pub fn healthy(&self) -> bool {
        let silent = self
            .shared
            .node
            .now()
            .saturating_sub(self.shared.last_heard.load(Ordering::Relaxed));
        !self.is_closed() && silent <= HEALTHY_FOR && matches!(self.state(), State::Connected(_))
    }

    /// More addresses for the peer, learned after the start.
    pub fn add_candidates(&self, more: &[SocketAddr]) {
        let mut inner = self.shared.inner.lock().unwrap();
        inner.puncher.add(more);
        self.publish(&inner);
        drop(inner);
        self.wake_by(0);
    }

    /// Blocks until the path is closed.
    pub fn wait_closed(&self) {
        let mut inner = self.shared.inner.lock().unwrap();
        while inner.closed.is_none() {
            inner = self.shared.capacity.wait(inner).unwrap();
        }
    }

    /// Wakes the path thread when `at` (the node's clock) comes before what it sleeps until.
    /// Called after the change that makes `at` due, so a thread about to sleep sees either the
    /// change or the wake.
    fn wake_by(&self, at: Millis) {
        if at < self.shared.sleeping_until.load(Ordering::SeqCst) {
            *self.shared.woken.lock().unwrap() = true;
            self.shared.wake.notify_one();
        }
    }

    /// Punches on at least until `deadline` (the node's clock): the peer finds this side's
    /// record later.
    pub fn hold_punching_until(&self, deadline: Millis) {
        self.shared
            .inner
            .lock()
            .unwrap()
            .puncher
            .hold_until(deadline);
    }

    /// Mirrors `inner`'s connected peer into `connected`; called with `inner` held after any
    /// change to its peer, punch state or closing, so the two never disagree for long.
    fn publish(&self, inner: &Inner) {
        let peer = match inner.puncher.state() {
            punch::State::Connected(_) if inner.closed.is_none() => inner.peer,
            _ => None,
        };
        // Written only when it changes: the media threads read it for every datagram.
        if self.shared.connected.load() != peer {
            self.shared.connected.store(peer);
            if let Some(addr) = peer.filter(|addr| crate::overlay::is_virtual(*addr)) {
                crate::overlay::watch(addr, NetworkPath(Arc::downgrade(&self.shared), addr));
            }
            self.shared.outer_revision.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Ends the path and tells the peer.
    pub fn close(&self, reason: &str) {
        let (peer, retry) = {
            let mut inner = self.shared.inner.lock().unwrap();
            // A host timeout can still reach the device on a one-way link.
            // Keep the first reason if shutdown raced the timer.
            let reason = inner
                .closed
                .get_or_insert_with(|| reason.to_owned())
                .as_str();
            let retry = reason == crate::overlay::LOST
                || (self.shared.role == Role::Host && reason == PEER_TIMEOUT);
            self.publish(&inner);
            for (_, connection) in inner.connections.drain() {
                let _ = connection.writer.send(Outgoing::Reset);
            }
            (inner.peer, retry)
        };
        if let Some(peer) = peer {
            let payload = if retry && crate::overlay::is_virtual(peer) {
                crate::overlay::RETRY
            } else {
                &[]
            };
            self.shared
                .node
                .send(peer, &self.shared.sealer.seal(Kind::Close, 0, payload));
        }
        if !self.shared.stopped.swap(true, Ordering::AcqRel) {
            drop(self.shared.registration.lock().unwrap().take());
            // Wake the accept threads, which block in accept.
            for address in self.shared.listeners.lock().unwrap().iter() {
                let _ = TcpStream::connect_timeout(address, Duration::from_millis(200));
            }
            // Detach and wake the media forwarder threads, which otherwise wait up to 500 ms in
            // recv_from while holding the UDP sockets open.
            for slot in &self.shared.media {
                if let Some(end) = slot.write().unwrap().take()
                    && let Ok(address) = end.socket.local_addr()
                {
                    let _ = end.socket.send_to(&[0], address);
                }
            }
            self.shared.capacity.notify_all();
            self.wake_by(0);
        }
    }

    pub fn is_closed(&self) -> bool {
        self.shared.stopped.load(Ordering::Acquire)
    }

    /// Takes a datagram the node received for this path's tag, and decrypts it in place.
    pub fn receive(&self, datagram: &mut [u8], from: SocketAddr) {
        let now = self.shared.node.now();
        if self.is_closed() {
            return;
        }
        let opened = self.shared.opener.lock().unwrap().open_in_place(datagram);
        let Some((kind, channel, payload)) = opened else {
            return;
        };
        let payload = &datagram[payload];
        if self.shared.last_heard.load(Ordering::Relaxed) < now {
            self.shared.last_heard.fetch_max(now, Ordering::Relaxed);
        }
        if matches!(kind, Kind::Media | Kind::Stream)
            && self.shared.last_used.load(Ordering::Relaxed) < now
        {
            self.shared.last_used.fetch_max(now, Ordering::Relaxed);
        }
        // Media from the connected peer's address changes nothing in `inner`: it skips the
        // reliable layer's lock entirely.
        if kind == Kind::Media && self.shared.connected.load() == Some(from) {
            self.media_in(channel, payload);
            return;
        }
        let mut inner = self.shared.inner.lock().unwrap();
        if inner.closed.is_some() {
            return;
        }
        // Authenticated datagrams move the path to where they came from so a NAT that changed
        // the peer's port keeps working. Skip overwriting `inner.peer` on `Kind::Close`, and on
        // `Kind::Punch` / `Kind::PunchAck` once already connected when the packet arrives from a
        // different address than the current published `inner.peer` (which tracks NAT migrations,
        // unlike `punch::State::Connected(_)`). Still answer `Punch` with `PunchAck` so the
        // sender can proceed; `Stream`/`Media`/`Keepalive` migrate the peer.
        let keep_peer = matches!(kind, Kind::Close)
            || (matches!(kind, Kind::Punch | Kind::PunchAck)
                && matches!(inner.puncher.state(), punch::State::Connected(_))
                && inner.peer.is_some_and(|current| from != current));
        if !keep_peer {
            inner.peer = Some(from);
        }
        match kind {
            Kind::Punch => {
                inner.puncher.on_punch(from);
                self.publish(&inner);
                drop(inner);
                self.send_to(from, Kind::PunchAck, 0, &[]);
                return;
            }
            Kind::PunchAck => inner.puncher.on_ack(from),
            Kind::Stream => {
                if !matches!(inner.puncher.state(), punch::State::Connected(_)) {
                    inner.puncher.on_ack(from);
                }
                inner.reliable.handle(payload, now);
            }
            Kind::Media => {
                self.publish(&inner);
                drop(inner);
                self.media_in(channel, payload);
                return;
            }
            Kind::Close => {
                let reason = if crate::overlay::is_virtual(from) && payload == crate::overlay::RETRY
                {
                    crate::overlay::LOST
                } else {
                    "the other side ended the connection"
                };
                inner.closed = Some(reason.into());
                self.publish(&inner);
                drop(inner);
                self.close(reason);
                return;
            }
            // A wake relay's datagrams never belong on a tunnel's path.
            Kind::Keepalive | Kind::WakeRequest | Kind::WakeStatus => {}
        }
        self.publish(&inner);
        drop(inner);
        self.dispatch();
        self.flush();
    }

    fn send_to(&self, to: SocketAddr, kind: Kind, channel: u8, payload: &[u8]) {
        self.shared
            .node
            .send(to, &self.shared.sealer.seal(kind, channel, payload));
        self.shared.inner.lock().unwrap().last_sent = self.shared.node.now();
    }

    /// Sends what the reliable layer has ready.
    fn flush(&self) {
        // A retransmission due earlier than the path thread planned, or a dead stream layer,
        // is the path thread's.
        if let Some(due) = self.transmit() {
            self.wake_by(due);
        }
    }

    /// [`Tunnel::flush`] without waking the path thread, for the path thread itself (its next
    /// sleep reckons with the stream layer anyway): when the stream layer next needs it, 0 when
    /// it died.
    fn transmit(&self) -> Option<Millis> {
        let now = self.shared.node.now();
        let mut inner = self.shared.inner.lock().unwrap();
        let peer = inner.peer?;
        if !matches!(inner.puncher.state(), punch::State::Connected(_)) {
            return None;
        }
        let mut sent = false;
        let mut segment = Vec::new();
        let mut sealed = Vec::new();
        while inner.reliable.poll_transmit_into(now, &mut segment) {
            self.shared
                .sealer
                .seal_into(Kind::Stream, 0, &segment, &mut sealed);
            self.shared.node.send(peer, &sealed);
            sent = true;
        }
        if sent {
            inner.last_sent = now;
        }
        if inner.reliable.is_dead() {
            Some(0)
        } else {
            inner.reliable.next_timeout()
        }
    }

    /// Hands the reliable layer's events to the connections.
    fn dispatch(&self) {
        // The receive and path threads both drain this queue. Keep one dispatcher
        // until it sees the queue empty under the same lock, or Data can overtake
        // Opened while the writer is still being registered.
        let mut inner = self.shared.inner.lock().unwrap();
        if inner.dispatching {
            return;
        }
        inner.dispatching = true;
        loop {
            if inner.reliable.is_dead() {
                inner.dispatching = false;
                drop(inner);
                self.close(PEER_TIMEOUT);
                return;
            }
            if self.shared.queued.load(Ordering::Acquire) >= MAX_RECEIVE_QUEUE {
                break;
            }
            let Some(event) = inner.reliable.poll_event() else {
                break;
            };
            drop(inner);
            match event {
                Event::Opened { stream, target } => self.opened(stream, target),
                Event::Data { stream, data } => {
                    let chunk = QueuedData::new(data, self.shared.queued.clone());
                    self.to_connection(stream, Outgoing::Data(chunk));
                }
                Event::Finished { stream } => {
                    self.to_connection(stream, Outgoing::Finish);
                    let mut inner = self.shared.inner.lock().unwrap();
                    if let Some(connection) = inner.connections.get_mut(&stream) {
                        connection.finished_in = true;
                        if connection.finished_out {
                            inner.connections.remove(&stream);
                        }
                    }
                }
                Event::Reset { stream } => {
                    self.to_connection(stream, Outgoing::Reset);
                    self.shared
                        .inner
                        .lock()
                        .unwrap()
                        .connections
                        .remove(&stream);
                }
                Event::Dead => {
                    self.close(PEER_TIMEOUT);
                }
            }
            inner = self.shared.inner.lock().unwrap();
        }
        inner.dispatching = false;
        drop(inner);
        self.shared.capacity.notify_all();
    }

    fn to_connection(&self, stream: StreamId, write: Outgoing) {
        let inner = self.shared.inner.lock().unwrap();
        if let Some(connection) = inner.connections.get(&stream) {
            let _ = connection.writer.send(write);
        }
    }

    /// The host side: a stream opened, so connect to the host's port it names.
    fn opened(&self, stream: StreamId, target: u8) {
        #[cfg(test)]
        if self
            .shared
            .dispatch_during_open
            .swap(false, Ordering::Relaxed)
        {
            self.dispatch();
        }
        let Bridge::Host {
            service,
            source,
            ports,
            device,
        } = &self.shared.bridge
        else {
            // A host never opens streams towards a device.
            self.shared.inner.lock().unwrap().reliable.reset(stream);
            return;
        };
        let Some(port) = tcp_port(ports, target).filter(|port| *port != 0) else {
            self.shared.inner.lock().unwrap().reliable.reset(stream);
            return;
        };
        let (writer, writes) = mpsc::channel();
        {
            let mut inner = self.shared.inner.lock().unwrap();
            if inner.connections.len() >= MAX_CONNECTIONS || inner.connections.contains_key(&stream)
            {
                inner.reliable.reset(stream);
                return;
            }
            inner.connections.insert(
                stream,
                Connection {
                    writer,
                    finished_in: false,
                    finished_out: false,
                },
            );
        }
        let (service, source) = (SocketAddr::new(*service, port), *source);
        let device = device.clone();
        let tunnel = self.clone();
        let spawned = thread::Builder::new()
            .name("internet play connect".into())
            .spawn(move || match connect_from(source, service, &device) {
                Ok((tcp, mark)) => {
                    tunnel.bridge_connection(stream, tcp, writes, Some(Arc::new(mark)))
                }
                Err(_) => {
                    let mut inner = tunnel.shared.inner.lock().unwrap();
                    inner.connections.remove(&stream);
                    inner.reliable.reset(stream);
                    drop(inner);
                    tunnel.flush();
                }
            });
        if spawned.is_err() {
            let mut inner = self.shared.inner.lock().unwrap();
            inner.connections.remove(&stream);
            inner.reliable.reset(stream);
        }
    }
}

mod bridge;
#[cfg(test)]
pub(crate) mod held;
mod own_ports;
use bridge::connect_from;
pub use bridge::{bindable_loopback, loopback_for};
pub use own_ports::{Protocol, local_end};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod peer_guard_tests {
    use super::*;

    #[test]
    fn punch_from_other_addr_and_close_do_not_overwrite_connected_peer() {
        let node = Node::bind(SocketAddr::from(([127, 0, 0, 1], 0)), Vec::new()).unwrap();
        let peer_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        peer_sock
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let alt_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        alt_sock
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let primary = peer_sock.local_addr().unwrap();
        let alternate = alt_sock.local_addr().unwrap();
        let keys = crate::record::Keys::new([0x42; 32]).path(&[1; 16], &[2; 16]);
        let client_sealer = wire::Sealer::new(&keys.client_to_host, keys.tag, [2; 16]);
        let bridge = Bridge::Host {
            service: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            source: loopback_for(77, "peer-guard-test"),
            ports: crate::record::Ports {
                http: 47989,
                https: 47984,
                rtsp: 48010,
                control: 47999,
                video: 47998,
                audio: 48000,
                mic: 0,
            },
            device: "peer-guard-test".into(),
        };
        let tunnel = Tunnel::start(
            node.clone(),
            Role::Host,
            keys,
            [2; 16],
            vec![primary],
            bridge,
        )
        .unwrap();

        // Establish connection from `primary`.
        let mut punch1 = client_sealer.seal(Kind::Punch, 0, &[]);
        tunnel.receive(&mut punch1, primary);
        assert_eq!(tunnel.shared.inner.lock().unwrap().peer, Some(primary));
        assert_eq!(tunnel.state(), State::Connected(primary));

        // A Punch from `alternate` must NOT overwrite `inner.peer` (still replies PunchAck).
        let mut punch2 = client_sealer.seal(Kind::Punch, 0, &[]);
        tunnel.receive(&mut punch2, alternate);
        assert_eq!(tunnel.shared.inner.lock().unwrap().peer, Some(primary));
        let mut ack_buf = [0u8; 256];
        let (len, _) = alt_sock.recv_from(&mut ack_buf).unwrap();
        assert!(len > 0);

        // A Close from `alternate` must NOT overwrite `inner.peer` before closing.
        let mut close_pkt = client_sealer.seal(Kind::Close, 0, &[]);
        tunnel.receive(&mut close_pkt, alternate);
        assert_eq!(tunnel.shared.inner.lock().unwrap().peer, Some(primary));
        assert!(tunnel.is_closed());
        node.stop();
    }

    #[test]
    fn delayed_punch_ack_and_stale_punch_after_nat_migration_do_not_revert_peer() {
        let node = Node::bind(SocketAddr::from(([127, 0, 0, 1], 0)), Vec::new()).unwrap();
        let old_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        old_sock
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let migrated_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let third_sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let old_addr = old_sock.local_addr().unwrap();
        let migrated_addr = migrated_sock.local_addr().unwrap();
        let third_addr = third_sock.local_addr().unwrap();
        let keys = crate::record::Keys::new([0x55; 32]).path(&[3; 16], &[4; 16]);
        let client_sealer = wire::Sealer::new(&keys.client_to_host, keys.tag, [4; 16]);
        let bridge = Bridge::Host {
            service: IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            source: loopback_for(78, "peer-migration-test"),
            ports: crate::record::Ports {
                http: 47989,
                https: 47984,
                rtsp: 48010,
                control: 47999,
                video: 47998,
                audio: 48000,
                mic: 0,
            },
            device: "peer-migration-test".into(),
        };
        let tunnel = Tunnel::start(
            node.clone(),
            Role::Host,
            keys,
            [4; 16],
            vec![old_addr],
            bridge,
        )
        .unwrap();

        // Connect initially from `old_addr`.
        let mut punch = client_sealer.seal(Kind::Punch, 0, &[]);
        tunnel.receive(&mut punch, old_addr);
        assert_eq!(tunnel.state(), State::Connected(old_addr));
        assert_eq!(tunnel.shared.inner.lock().unwrap().peer, Some(old_addr));

        // Simulate NAT migration via an authenticated Media datagram from `migrated_addr`.
        let mut media = client_sealer.seal(Kind::Media, 0, &[1, 2, 3, 4]);
        tunnel.receive(&mut media, migrated_addr);
        assert_eq!(
            tunnel.shared.inner.lock().unwrap().peer,
            Some(migrated_addr)
        );
        // Puncher still holds the original Connected(old_addr), so guard must check `inner.peer`.
        assert_eq!(
            tunnel.shared.inner.lock().unwrap().puncher.state(),
            punch::State::Connected(old_addr)
        );
        assert_eq!(tunnel.state(), State::Connected(migrated_addr));

        // Delayed PunchAck from the old address must NOT revert `inner.peer`.
        let mut delayed_ack = client_sealer.seal(Kind::PunchAck, 0, &[]);
        tunnel.receive(&mut delayed_ack, old_addr);
        assert_eq!(
            tunnel.shared.inner.lock().unwrap().peer,
            Some(migrated_addr)
        );

        // PunchAck from an unrelated third address must NOT overwrite `inner.peer`.
        let mut other_ack = client_sealer.seal(Kind::PunchAck, 0, &[]);
        tunnel.receive(&mut other_ack, third_addr);
        assert_eq!(
            tunnel.shared.inner.lock().unwrap().peer,
            Some(migrated_addr)
        );

        // Stale Punch from the old address must NOT revert `inner.peer` (still sends PunchAck).
        let mut stale_punch = client_sealer.seal(Kind::Punch, 0, &[]);
        tunnel.receive(&mut stale_punch, old_addr);
        assert_eq!(
            tunnel.shared.inner.lock().unwrap().peer,
            Some(migrated_addr)
        );
        let mut ack_buf = [0u8; 256];
        let (len, _) = old_sock.recv_from(&mut ack_buf).unwrap();
        assert!(len > 0);

        tunnel.close("done");
        node.stop();
    }
}
