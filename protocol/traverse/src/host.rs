//! The host's side of the rendezvous: it finds its public address with STUN, publishes its
//! record for every device that has a secret, looks for those devices' records, and answers
//! their punches with a tunnel to its own ports.

use crate::{
    Millis,
    crypto::Key,
    node::{Node, unix_now},
    punch,
    record::{self, Keys, Nat, Ports, Record, Role},
    tunnel::{self, Bridge, State, Tunnel},
    wire,
};
use std::{
    collections::{HashMap, HashSet},
    io,
    net::{IpAddr, Ipv6Addr, SocketAddr},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

// A single-address listener cannot be reached from 127.78/16 on Windows.
// Reserve a source port for Go's explicit bind and hand the permanent WAN
// alias to the accepting task before the bridge forwards any bytes.
struct PairingSource {
    alias: IpAddr,
    _mark: crate::peers::Mark,
    accepted: bool,
}

static PAIRING_SOURCES: std::sync::LazyLock<Mutex<HashMap<SocketAddr, PairingSource>>> =
    std::sync::LazyLock::new(Mutex::default);
static ACCEPTED: std::sync::Condvar = std::sync::Condvar::new();

pub fn pairing_peer(source: SocketAddr) -> SocketAddr {
    let mut sources = PAIRING_SOURCES.lock().unwrap();
    let Some(entry) = sources.get_mut(&source) else {
        return source;
    };
    entry.accepted = true;
    ACCEPTED.notify_all();
    SocketAddr::new(entry.alias, source.port())
}

/// Whether `source` is reserved for a device of the built-in Tailscale, whose name the host would
/// give to whatever connects from there.
pub(crate) fn reserved(source: SocketAddr) -> bool {
    PAIRING_SOURCES.lock().unwrap().contains_key(&source)
}

// Called by tsnet/pairing.go. Port zero begins a reservation. Completing
// a failed dial cancels it immediately. A successful dial waits for accept.
#[doc(hidden)]
#[cfg(not(target_arch = "wasm32"))]
pub extern "C" fn pairing_source(bind: u32, alias: u32, port: u16) -> u16 {
    use socket2::{Domain, Socket, Type};
    use std::net::Ipv4Addr;
    let ip = IpAddr::V4(Ipv4Addr::from(bind));
    if port == 0 {
        let alias = Ipv4Addr::from(alias);
        if !alias.octets().starts_with(&[127, 78]) || ip.is_unspecified() {
            return 0;
        }
        let Ok(socket) = Socket::new(Domain::IPV4, Type::STREAM, None) else {
            return 0;
        };
        if socket.bind(&SocketAddr::new(ip, 0).into()).is_err() {
            return 0;
        }
        let Some(source) = socket.local_addr().ok().and_then(|a| a.as_socket()) else {
            return 0;
        };
        let mut sources = PAIRING_SOURCES.lock().unwrap();
        if sources.contains_key(&source) {
            return 0;
        }
        sources.insert(
            source,
            PairingSource {
                alias: alias.into(),
                _mark: crate::peers::register(source, "tailscale-pairing"),
                accepted: false,
            },
        );
        return source.port();
    }
    let source = SocketAddr::new(ip, port);
    let mut sources = PAIRING_SOURCES.lock().unwrap();
    if alias != 0 {
        (sources, _) = ACCEPTED
            .wait_timeout_while(sources, Duration::from_secs(3), |entries| {
                entries.get(&source).is_some_and(|s| !s.accepted)
            })
            .unwrap();
    }
    u16::from(sources.remove(&source).is_some_and(|s| s.accepted))
}

type MediaSources = HashMap<SocketAddr, (IpAddr, crate::peers::Mark)>;
static MEDIA_SOURCES: std::sync::LazyLock<RwLock<MediaSources>> =
    std::sync::LazyLock::new(RwLock::default);

/// The device a media datagram came from. On a host that listens on one address, those of the
/// built-in Tailscale's devices all come from that one, so compare this and answer `source`.
pub fn media_peer(source: SocketAddr) -> SocketAddr {
    let at = SocketAddr::new(source.ip().to_canonical(), source.port());
    MEDIA_SOURCES
        .read()
        .unwrap()
        .get(&at)
        .map_or(source, |(alias, _)| SocketAddr::new(*alias, source.port()))
}

/// Called by tsnet/streaming.go on a host that listens on one address: names the device a UDP
/// socket on it stands for before it sends its first byte, and none (0) once it is closed.
#[doc(hidden)]
pub extern "C" fn media_source(bind: u32, alias: u32, port: u16) {
    use std::net::Ipv4Addr;
    let source = SocketAddr::from((Ipv4Addr::from(bind), port));
    let mut sources = MEDIA_SOURCES.write().unwrap();
    if alias == 0 {
        sources.remove(&source);
    } else {
        let mark = crate::peers::register(source, "tailnet");
        sources.insert(source, (Ipv4Addr::from(alias).into(), mark));
    }
}

/// STUN again this often: a router's public address can change.
const STUN_EVERY: Millis = 5 * 60_000;
/// Republish a record this often, well inside OpenDHT's 10-minute `USER_DATA` expiration.
const PUBLISH_EVERY: Millis = 5 * 60_000;
/// Look for the record of a device heard from in the last [`ACTIVE_FOR`] this often,
const POLL_EVERY: Millis = punch::HOST_POLL;
/// and for every other device's this often. The device's punch budget covers this wait.
const POLL_IDLE: Millis = punch::HOST_POLL_IDLE;
/// How long a device counts as active after its record last answered this host, or while it
/// has a path open.
const ACTIVE_FOR: Millis = 10 * 60_000;
/// How long after its start the host counts every device as trying to connect.
const JUST_STARTED: Millis = 2 * 60_000;
// A record published just after a slow poll began is found within the device's punch budget:
// the interval from that poll's start, the loop's lateness, one lookup (both windows run at
// once), and the punches.
const _: () =
    assert!(POLL_IDLE + punch::HOST_LOOP + crate::node::LOOKUP_DEADLINE < punch::AFTER_PUBLISH);
// So is one published while the internet was gone and nobody answered the host.
const _: () = assert!(
    crate::directory::QUIET_MAX + punch::HOST_LOOP + crate::node::LOOKUP_DEADLINE
        < punch::AFTER_PUBLISH
);
/// A device's path problem shows this long after the device last tried: one still trying
/// renews it with every punch or record.
const PATH_ERROR_FOR: Millis = 30_000;
/// At most this many devices' records are looked for at once, each on a thread of its own, so
/// one device's slow lookups never hold another's back.
const MAX_POLLS: usize = 4;

#[derive(Clone, Debug)]
pub struct HostConfig {
    pub ports: Ports,
    /// Where the host's own services listen: 127.0.0.1 when they listen everywhere.
    pub service: IpAddr,
    /// Tunnels connect from a loopback address per device (127.77.x.y), so the host tells
    /// devices apart; needs `service` on loopback.
    pub per_device_source: bool,
    /// Where the rendezvous socket binds (port 0 for any; an unspecified IPv6 address
    /// binds one dual-stack socket, see `Node::bind`).
    pub bind: SocketAddr,
    /// This PC's global IPv6 addresses, as the host enumerated and filtered them: published
    /// in the record with the socket's port when the socket is IPv6, so a peer on an
    /// IPv6-only network can punch back even where no STUN server answers over IPv6.
    pub local_ipv6: Vec<Ipv6Addr>,
    pub stun_servers: Vec<String>,
    pub bootstrap: Vec<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    /// A stable id: the host uses the device certificate's SHA-256.
    pub id: String,
    pub name: String,
    pub secret: Key,
}

impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Device")
            .field("id", &self.id)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathStatus {
    pub device: String,
    pub peer: Option<SocketAddr>,
    pub connected: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The rendezvous socket's public addresses, as STUN servers see them.
    pub public: Vec<SocketAddr>,
    pub nat: Nat,
    /// Why STUN found nothing, if it did not.
    pub stun_error: Option<String>,
    /// Devices whose record the DHT took on the last publish.
    pub published: usize,
    pub devices: usize,
    pub dht_error: Option<String>,
    pub paths: Vec<PathStatus>,
    /// Devices whose path did not start lately, by name, and why.
    pub path_errors: Vec<(String, String)>,
}

struct DeviceState {
    device: Device,
    keys: Keys,
    tag: [u8; 8],
    published: Option<(u64, Millis, Vec<SocketAddr>)>,
    publish_retry_at: Option<Millis>,
    publish_failures: u32,
    last_poll: Option<Millis>,
    /// A look for its record is under way.
    polling: bool,
    /// When a fresh record of the device last named this host's session.
    heard: Option<Millis>,
    answered: Option<[u8; 16]>,
    /// The session whose record from the future was reported ([`HostService::clock_differs`]):
    /// nodes keep that record for hours, also once the clock is right.
    from_future: Option<[u8; 16]>,
}

/// How often a device's record is looked for: more often while it is trying to connect, or was
/// lately (its record answered this host, or it has a path in `open`), and while this host has
/// only just started, which a device may have waited for, never while its path is
/// connected and heard from (`healthy`): a record can add nothing to that path, and a device
/// that starts again punches through at once ([`HostService::receive`]) or, once its old path
/// goes quiet, is found here again.
fn poll_interval(
    state: &DeviceState,
    open: &[[u8; 8]],
    healthy: &[[u8; 8]],
    now: Millis,
) -> Option<Millis> {
    if healthy.contains(&state.tag) {
        return None;
    }
    let heard = state
        .heard
        .is_some_and(|at| now.saturating_sub(at) < ACTIVE_FOR);
    Some(
        if heard || now < JUST_STARTED || open.contains(&state.tag) {
            POLL_EVERY
        } else {
            POLL_IDLE
        },
    )
}

/// What starting a device's path needs, copied out of its state so no lock is held meanwhile.
#[derive(Clone)]
struct Peer {
    tag: [u8; 8],
    keys: Keys,
    device: Device,
}

impl Peer {
    fn of(state: &DeviceState) -> Self {
        Self {
            tag: state.tag,
            keys: state.keys.clone(),
            device: state.device.clone(),
        }
    }
}

/// Each open tunnel by its path tag, with the device session it was opened for.
type Tunnels = HashMap<[u8; 8], ([u8; 16], Tunnel)>;

/// A host tunnel's inner source address (the peer address our own services see) mapped to its
/// tunnel for read-mostly outer-peer/family queries.
struct OuterRoute {
    inner_ip: IpAddr,
    tunnel: Tunnel,
}

/// Why a device's path did not start, by its tag: (device name, words, when).
type PathErrors = HashMap<[u8; 8], (String, String, Millis)>;

/// Sessions that already closed or were replaced, remembered until their stamps expire
/// (or for the host's lifetime for unstamped legacy punches, capped per tag and overall).
type EndedSessions = HashMap<([u8; 8], [u8; 16]), u64>;
const MAX_ENDED_PER_TAG: usize = 128;
const MAX_ENDED_TOTAL: usize = 4096;

struct Shared {
    node: Node,
    config: HostConfig,
    session: [u8; 16],
    devices: Mutex<Vec<DeviceState>>,
    network_tags: RwLock<HashSet<[u8; 8]>>,
    /// Read for every datagram, written when a path starts or ends.
    tunnels: RwLock<Tunnels>,
    /// Incremented under `tunnels.write()` on every mutation so the single receive thread
    /// caches active tunnels without locking `tunnels` or cloning `Arc`s on the media hot path.
    tunnels_version: AtomicU64,
    /// Read-mostly inner-IP -> tunnel snapshot for the host's outer peer/family queries.
    /// Replaced only when the tunnel set changes, never touched on steady-state media.
    outer_routes: RwLock<Vec<OuterRoute>>,
    /// Monotonic revision for outer peer connect/roam/disconnect and tunnel replacement/removal.
    outer_route_revision: Arc<AtomicU64>,
    /// Snapshot of active tunnels used by the single `Node` receive thread (zero contention on
    /// steady-state media) and cleared directly on close/prune/stop so no `Arc` cycle can form
    /// through `Node`'s handler and closed tunnels drop immediately.
    receive_cache: Mutex<ReceiveCache>,
    status: Mutex<Status>,
    path_errors: Mutex<PathErrors>,
    /// Path tags currently starting a tunnel, so repeated or burst punches per device start at
    /// most one concurrent open thread.
    starting: Mutex<HashSet<[u8; 8]>>,
    /// Sessions that already closed or were replaced, remembered until their stamps expire.
    ended: Mutex<EndedSessions>,
    /// The records are being published.
    publishing: AtomicBool,
    stop: AtomicBool,
}

#[derive(Default)]
struct ReceiveCache {
    version: Option<u64>,
    tunnels: Vec<([u8; 8], [u8; 16], Tunnel)>,
}

impl ReceiveCache {
    fn refresh(&mut self, shared: &Shared) {
        let current = shared.tunnels_version.load(Ordering::Acquire);
        if self.version == Some(current) {
            return;
        }
        let tunnels = shared.tunnels.read().unwrap();
        let current = shared.tunnels_version.load(Ordering::Acquire);
        self.tunnels.clear();
        self.tunnels.extend(
            tunnels
                .iter()
                .map(|(tag, (session, tunnel))| (*tag, *session, tunnel.clone())),
        );
        self.version = Some(current);
    }

    fn find(&self, tag: &[u8; 8]) -> Option<(&[u8; 16], &Tunnel)> {
        self.tunnels
            .iter()
            .find(|(t, _, _)| t == tag)
            .map(|(_, session, tunnel)| (session, tunnel))
    }
}

enum ExistingDispatch {
    Handled,
    MarkEnded { session: [u8; 16], epoch: u64 },
    Punch { replacing: Option<u64> },
}

#[derive(Clone)]
pub struct HostService {
    shared: Arc<Shared>,
}

impl HostService {
    pub fn start(config: HostConfig) -> io::Result<Self> {
        let node = Node::bind(config.bind, config.bootstrap.clone())?;
        let shared = Arc::new(Shared {
            node: node.clone(),
            config,
            session: crate::crypto::random(),
            devices: Mutex::new(Vec::new()),
            network_tags: RwLock::new(HashSet::new()),
            tunnels: RwLock::new(HashMap::new()),
            tunnels_version: AtomicU64::new(0),
            outer_routes: RwLock::new(Vec::new()),
            outer_route_revision: Arc::new(AtomicU64::new(0)),
            receive_cache: Mutex::new(ReceiveCache::default()),
            status: Mutex::new(Status::default()),
            path_errors: Mutex::new(HashMap::new()),
            starting: Mutex::new(HashSet::new()),
            ended: Mutex::new(HashMap::new()),
            publishing: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let handling = Arc::downgrade(&shared);
        node.set_handler(Box::new(move |datagram, from| {
            if let Some(shared) = handling.upgrade() {
                if crate::overlay::is_virtual(from) && datagram.starts_with(b"RLN1") {
                    let reply = {
                        let devices = shared.devices.lock().unwrap();
                        let allowed = shared.network_tags.read().unwrap();
                        devices
                            .iter()
                            .filter(|device| allowed.contains(&device.tag))
                            .find_map(|device| {
                                crate::overlay::answer(
                                    datagram,
                                    &device.keys,
                                    shared.session,
                                    shared.config.ports,
                                )
                            })
                    };
                    if let Some(reply) = reply {
                        shared.node.send(from, &reply);
                    }
                    return;
                }
                if crate::overlay::is_virtual(from)
                    && !wire::tag(datagram)
                        .is_some_and(|tag| shared.network_tags.read().unwrap().contains(&tag))
                {
                    return;
                }
                HostService { shared }.receive_cached(datagram, from);
            }
        }));
        let service = Self { shared };
        let running = service.clone();
        thread::Builder::new()
            .name("internet play host".into())
            .spawn(move || running.run())?;
        Ok(service)
    }

    /// Admit paired tunnel packets from configured private networks.
    pub fn listen_on_networks(&self) {
        crate::overlay::listen(&self.shared.node);
    }

    /// The host session nonce, also supplied over paired HTTPS.
    pub fn session(&self) -> [u8; 16] {
        self.shared.session
    }

    /// The rendezvous socket's address on this PC.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.shared.node.local_addr()
    }

    /// The devices that have a secret; others' paths close.
    pub fn set_devices(&self, devices: Vec<Device>) {
        self.set_devices_with_networks(devices, &[]);
    }

    /// A subset of the rendezvous devices can use the app's own memberships.
    /// Invites and guests never enter this list, even if they know a provider address.
    pub fn set_devices_with_networks(&self, devices: Vec<Device>, members: &[String]) {
        let mut states = self.shared.devices.lock().unwrap();
        let mut next = Vec::with_capacity(devices.len());
        for device in devices {
            match states.iter().position(|state| state.device == device) {
                Some(index) => next.push(states.swap_remove(index)),
                None => {
                    let keys = Keys::new(device.secret);
                    let tag = keys.device_tag(&self.shared.session);
                    next.push(DeviceState {
                        device,
                        keys,
                        tag,
                        published: None,
                        publish_retry_at: None,
                        publish_failures: 0,
                        last_poll: None,
                        polling: false,
                        heard: None,
                        answered: None,
                        from_future: None,
                    });
                }
            }
        }
        *self.shared.network_tags.write().unwrap() = next
            .iter()
            .filter(|d| members.contains(&d.device.id))
            .map(|d| d.tag)
            .collect();
        *states = next;
        let tags: Vec<[u8; 8]> = states.iter().map(|state| state.tag).collect();
        drop(states);
        let mut ended_closed = Vec::new();
        {
            let mut tunnels = self.shared.tunnels.write().unwrap();
            tunnels.retain(|tag, (session, tunnel)| {
                let keep = tags.contains(tag);
                if !keep {
                    ended_closed.push((*tag, *session, tunnel.epoch()));
                    tunnel.close("the device is no longer paired");
                }
                keep
            });
            if !ended_closed.is_empty() {
                self.shared.tunnels_version.fetch_add(1, Ordering::Release);
                self.refresh_outer_routes(&tunnels);
            }
        }
        let cleared = !ended_closed.is_empty();
        for (tag, session, epoch) in ended_closed {
            self.mark_ended(tag, session, epoch);
        }
        if cleared {
            self.clear_receive_cache();
        }
    }

    /// The connected outer peer address of the host tunnel whose inner source address is
    /// `inner_ip` (canonicalized), or None when no connected tunnel uses that inner address.
    /// Locks only the read-mostly route snapshot, never `status()` or any tunnel state lock.
    pub fn outer_peer_for_inner_ip(&self, inner_ip: IpAddr) -> Option<SocketAddr> {
        let inner_ip = inner_ip.to_canonical();
        let tunnel = {
            let routes = self.shared.outer_routes.read().unwrap();
            routes
                .iter()
                .find(|route| route.inner_ip == inner_ip)
                .map(|route| route.tunnel.clone())
        };
        tunnel.and_then(|tunnel| tunnel.outer_peer())
    }

    /// Whether the outer peer for `inner_ip` is IPv6: `Some(true)` for IPv6, `Some(false)` for
    /// IPv4, `None` when no connected tunnel uses that inner address. Lock-free family snapshot.
    pub fn outer_is_ipv6_for_inner_ip(&self, inner_ip: IpAddr) -> Option<bool> {
        let inner_ip = inner_ip.to_canonical();
        let tunnel = {
            let routes = self.shared.outer_routes.read().unwrap();
            routes
                .iter()
                .find(|route| route.inner_ip == inner_ip)
                .map(|route| route.tunnel.clone())
        };
        tunnel.and_then(|tunnel| tunnel.outer_is_ipv6())
    }

    /// Monotonic revision of outer routes and outer peers: connect, roam, disconnect and tunnel
    /// replacement/removal all advance it. Read-mostly cache invalidation token.
    pub fn outer_route_revision(&self) -> u64 {
        self.shared.outer_route_revision.load(Ordering::Acquire)
    }

    /// Rebuilds the read-mostly inner-IP route snapshot under the tunnels lock. Allocation only
    /// happens here on tunnel add/remove, never on query or packet paths.
    fn refresh_outer_routes(&self, tunnels: &Tunnels) {
        let mut routes: Vec<OuterRoute> = Vec::with_capacity(tunnels.len());
        for (_, tunnel) in tunnels.values() {
            if tunnel.is_closed() {
                continue;
            }
            if let Some(inner_ip) = tunnel.host_source() {
                routes.push(OuterRoute {
                    inner_ip,
                    tunnel: tunnel.clone(),
                });
            }
        }
        routes.sort_by_key(|route| route.inner_ip);
        {
            let mut guard = self.shared.outer_routes.write().unwrap();
            *guard = routes;
            // Publish the new revision only while still under the write guard and after the
            // replacement table is installed, so a reader that sees the new revision cannot
            // observe the old route snapshot.
            self.shared
                .outer_route_revision
                .fetch_add(1, Ordering::AcqRel);
        }
    }

    pub fn status(&self) -> Status {
        let mut status = self.shared.status.lock().unwrap().clone();
        let devices = self.shared.devices.lock().unwrap();
        status.devices = devices.len();
        let names: HashMap<[u8; 8], String> = devices
            .iter()
            .map(|state| (state.tag, state.device.name.clone()))
            .collect();
        drop(devices);
        status.paths = self
            .shared
            .tunnels
            .read()
            .unwrap()
            .iter()
            .filter(|(_, (_, tunnel))| !tunnel.is_closed())
            .map(|(tag, (_, tunnel))| {
                let state = tunnel.state();
                PathStatus {
                    device: names.get(tag).cloned().unwrap_or_default(),
                    peer: match state {
                        State::Connected(peer) => Some(peer),
                        _ => None,
                    },
                    connected: matches!(state, State::Connected(_)),
                }
            })
            .collect();
        let now = self.shared.node.now();
        status.path_errors = self
            .shared
            .path_errors
            .lock()
            .unwrap()
            .values()
            .filter(|(_, _, at)| now.saturating_sub(*at) < PATH_ERROR_FOR)
            .map(|(name, words, _)| (name.clone(), words.clone()))
            .collect();
        status
    }

    /// Notes why `peer`'s path did not start, for [`Status::path_errors`].
    fn path_error(&self, peer: &Peer, words: String) {
        let entry = (peer.device.name.clone(), words, self.shared.node.now());
        self.shared
            .path_errors
            .lock()
            .unwrap()
            .insert(peer.tag, entry);
    }

    /// Notes that `peer` was turned away for its clock, `time` while this PC has `now`: neither side
    /// could tell why otherwise. The limit itself stays, or a captured request could be replayed.
    fn clock_differs(&self, peer: &Peer, now: u64, time: u64) {
        let minutes = now.abs_diff(time).div_ceil(60);
        let apart = match minutes {
            0..120 => format!("{minutes} minutes"),
            120..2880 => format!("{} hours", minutes / 60),
            _ => format!("{} days", minutes / 1440),
        };
        self.path_error(peer, format!(
            "the clocks of {} and this PC are {apart} apart: set the right time on both, then connect again",
            peer.device.name
        ));
    }

    pub(super) fn clear_receive_cache(&self) {
        let stale = {
            let mut cache = self.shared.receive_cache.lock().unwrap();
            cache.version = None;
            std::mem::take(&mut cache.tunnels)
        };
        drop(stale);
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Release);
        let drained: Vec<_> = {
            let mut tunnels = self.shared.tunnels.write().unwrap();
            let drained: Vec<_> = tunnels.drain().collect();
            if !drained.is_empty() {
                self.shared.tunnels_version.fetch_add(1, Ordering::Release);
                self.refresh_outer_routes(&tunnels);
            }
            drained
        };
        self.clear_receive_cache();
        for (_, (_, tunnel)) in drained {
            tunnel.close("the host stopped");
        }
        self.shared.node.clear_handler();
        self.shared.node.stop();
    }

    fn stopped(&self) -> bool {
        self.shared.stop.load(Ordering::Acquire)
    }

    fn source(&self, device: &Device) -> IpAddr {
        if self.shared.config.per_device_source {
            tunnel::loopback_for(77, &device.id)
        } else {
            self.shared.config.service
        }
    }

    /// Without a source address per device, every tunnel reaches the host from the same
    /// address, and the host keys sessions and launches by address: one device at a time, so
    /// one device can never step into another's session.
    fn busy(&self, tunnels: &Tunnels, tag: &[u8; 8]) -> bool {
        !self.shared.config.per_device_source
            && tunnels
                .iter()
                .any(|(other, (_, tunnel))| other != tag && !tunnel.is_closed())
    }

    fn waits(&self, peer: &Peer) {
        self.path_error(peer, format!(
            "{} waits: another device is playing over the internet, and the host listens on one address",
            peer.device.name
        ));
    }

    fn mark_ended(&self, tag: [u8; 8], client: [u8; 16], epoch: u64) {
        let now = unix_now();
        // Legacy unstamped sessions (`epoch == 0`) carry no freshness timestamp, so remember them
        // for the host's lifetime (bounded by `MAX_ENDED_PER_TAG` / `MAX_ENDED_TOTAL`) to stop
        // indefinite replay after 240 s.
        let expires = if epoch == 0 {
            u64::MAX
        } else {
            epoch
                .max(now)
                .saturating_add(record::CLIENT_FRESH_SECONDS * 2)
        };
        let mut ended = self.shared.ended.lock().unwrap();
        ended
            .entry((tag, client))
            .and_modify(|existing| *existing = (*existing).max(expires))
            .or_insert(expires);
        if ended.len() > MAX_ENDED_PER_TAG {
            ended.retain(|_, until| now < *until);
            let tag_count = ended.keys().filter(|(t, _)| *t == tag).count();
            if tag_count > MAX_ENDED_PER_TAG
                && let Some(evict) = ended
                    .iter()
                    .filter(|((t, c), _)| *t == tag && *c != client)
                    .min_by_key(|(_, until)| **until)
                    .map(|(k, _)| *k)
            {
                ended.remove(&evict);
            }
            if ended.len() > MAX_ENDED_TOTAL
                && let Some(evict) = ended
                    .iter()
                    .filter(|(k, _)| **k != (tag, client))
                    .min_by_key(|(_, until)| **until)
                    .map(|(k, _)| *k)
            {
                ended.remove(&evict);
            }
        }
    }

    fn is_ended(&self, tag: [u8; 8], client: [u8; 16]) -> bool {
        let now = unix_now();
        self.shared
            .ended
            .lock()
            .unwrap()
            .get(&(tag, client))
            .is_some_and(|&until| now < until)
    }

    /// Starts (or restarts) the path to a device for its session `client`. The tunnel starts
    /// (sockets bound, threads started) with no lock held, so other paths' media and the
    /// console's status never wait on it.
    fn open(
        &self,
        peer: &Peer,
        client: [u8; 16],
        epoch: u64,
        candidates: Vec<SocketAddr>,
    ) -> Option<Tunnel> {
        if self.is_ended(peer.tag, client) {
            return None;
        }
        {
            let tunnels = self.shared.tunnels.read().unwrap();
            if let Some((session, tunnel)) = tunnels.get(&peer.tag)
                && *session == client
            {
                if tunnel.is_closed() {
                    let prev_epoch = tunnel.epoch();
                    drop(tunnels);
                    self.mark_ended(peer.tag, client, prev_epoch);
                    return None;
                }
                tunnel.add_candidates(&candidates);
                return Some(tunnel.clone());
            }
            if self.busy(&tunnels, &peer.tag) {
                drop(tunnels);
                self.waits(peer);
                return None;
            }
        }
        let keys = peer.keys.path(&self.shared.session, &client);
        let bridge = Bridge::Host {
            service: self.shared.config.service,
            source: self.source(&peer.device),
            ports: self.shared.config.ports,
            device: peer.device.id.clone(),
        };
        let tunnel = match Tunnel::start_with_revision(
            self.shared.node.clone(),
            Role::Host,
            keys,
            client,
            candidates.clone(),
            bridge,
            Some(self.shared.outer_route_revision.clone()),
        ) {
            Ok(tunnel) => tunnel,
            Err(error) => {
                self.path_error(
                    peer,
                    format!("a path to {} could not start: {error}", peer.device.name),
                );
                return None;
            }
        };
        tunnel.set_epoch(epoch);
        let mut tunnels = self.shared.tunnels.write().unwrap();
        // Meanwhile the host may have stopped, or a path for this session or another device
        // may have started.
        if self.stopped() || self.is_ended(peer.tag, client) {
            drop(tunnels);
            tunnel.close("session already ended");
            return None;
        }
        if let Some((session, existing)) = tunnels.get(&peer.tag)
            && *session == client
        {
            if existing.is_closed() {
                let prev_epoch = existing.epoch();
                drop(tunnels);
                tunnel.close("session already ended");
                self.mark_ended(peer.tag, client, prev_epoch);
                return None;
            }
            let existing = existing.clone();
            drop(tunnels);
            tunnel.close("the path started twice");
            existing.add_candidates(&candidates);
            return Some(existing);
        }
        if self.busy(&tunnels, &peer.tag) {
            drop(tunnels);
            tunnel.close("another device is playing over the internet");
            self.waits(peer);
            return None;
        }
        if let Some((_, existing)) = tunnels.get(&peer.tag)
            && !existing.is_closed()
            && epoch <= existing.epoch()
        {
            drop(tunnels);
            tunnel.close("a newer session already started");
            return None;
        }
        let old = tunnels.insert(peer.tag, (client, tunnel.clone()));
        self.shared.tunnels_version.fetch_add(1, Ordering::Release);
        self.refresh_outer_routes(&tunnels);
        drop(tunnels);
        if let Some((old_session, old)) = old {
            self.clear_receive_cache();
            self.mark_ended(peer.tag, old_session, old.epoch());
            old.close("the device connected again");
        }
        self.shared.path_errors.lock().unwrap().remove(&peer.tag);
        Some(tunnel)
    }

    fn classify_existing(
        session: &[u8; 16],
        tunnel: &Tunnel,
        punch_session: Option<[u8; 16]>,
        datagram: &mut [u8],
        from: SocketAddr,
    ) -> ExistingDispatch {
        if !tunnel.is_closed() && punch_session.is_none_or(|punched| punched == *session) {
            tunnel.receive(datagram, from);
            return ExistingDispatch::Handled;
        }
        if tunnel.is_closed() && punch_session == Some(*session) {
            return ExistingDispatch::MarkEnded {
                session: *session,
                epoch: tunnel.epoch(),
            };
        }
        // Protect every active tunnel (both `State::Punching` and `State::Connected`) from being
        // clobbered by older, stale, or unstamped punches.
        ExistingDispatch::Punch {
            replacing: (!tunnel.is_closed()).then(|| tunnel.epoch()),
        }
    }

    /// Hot-path datagram dispatch using the receive thread's versioned tunnel snapshot so
    /// media packets avoid locking `tunnels` or cloning `Arc<Tunnel>` on every packet.
    fn receive_cached(&self, datagram: &mut [u8], from: SocketAddr) {
        let Some(tag) = wire::tag(datagram) else {
            return;
        };
        let punch_session = wire::punch_session(datagram);
        let existing = {
            let mut cache = self.shared.receive_cache.lock().unwrap();
            cache.refresh(&self.shared);
            cache
                .find(&tag)
                .map(|(session, tunnel)| (*session, tunnel.clone()))
        };
        let dispatch = existing.as_ref().map(|(session, tunnel)| {
            Self::classify_existing(session, tunnel, punch_session, datagram, from)
        });
        match dispatch {
            Some(ExistingDispatch::Handled) => {}
            Some(ExistingDispatch::MarkEnded { session, epoch }) => {
                self.mark_ended(tag, session, epoch);
            }
            Some(ExistingDispatch::Punch { replacing }) => {
                self.receive_punch(tag, punch_session, replacing, datagram, from);
            }
            None => {
                self.receive_punch(tag, punch_session, None, datagram, from);
            }
        }
    }

    /// Takes a datagram for a path; an open path decrypts it in place.
    #[cfg_attr(not(test), allow(dead_code))]
    fn receive(&self, datagram: &mut [u8], from: SocketAddr) {
        let Some(tag) = wire::tag(datagram) else {
            return;
        };
        let punch_session = wire::punch_session(datagram);
        // The map is read-locked only for the lookup, never through the tunnel's handling: a
        // writer (a path starting or ending) then waits for a hash lookup, not for the slowest
        // datagram in flight, and every datagram behind it does not wait for that writer.
        let existing = self
            .shared
            .tunnels
            .read()
            .unwrap()
            .get(&tag)
            .map(|(session, tunnel)| (*session, tunnel.clone()));
        let dispatch = existing.as_ref().map(|(session, tunnel)| {
            Self::classify_existing(session, tunnel, punch_session, datagram, from)
        });
        match dispatch {
            Some(ExistingDispatch::Handled) => {}
            Some(ExistingDispatch::MarkEnded { session, epoch }) => {
                self.mark_ended(tag, session, epoch);
            }
            Some(ExistingDispatch::Punch { replacing }) => {
                self.receive_punch(tag, punch_session, replacing, datagram, from);
            }
            None => {
                self.receive_punch(tag, punch_session, None, datagram, from);
            }
        }
    }

    fn receive_punch(
        &self,
        tag: [u8; 8],
        punch_session: Option<[u8; 16]>,
        replacing: Option<u64>,
        datagram: &mut [u8],
        from: SocketAddr,
    ) {
        let Some(client) = punch_session else { return };
        if self.is_ended(tag, client) {
            return;
        }
        let peer = {
            let devices = self.shared.devices.lock().unwrap();
            let Some(state) = devices.iter().find(|state| state.tag == tag) else {
                return;
            };
            Peer::of(state)
        };
        // Only a punch that opens with this device's keys starts a path.
        let keys = peer.keys.path(&self.shared.session, &client);
        // On a copy: the path the punch starts opens it again.
        let Some(opened) = wire::Opener::new(&keys.client_to_host, keys.tag).open(datagram) else {
            return;
        };
        if opened.kind != wire::Kind::Punch {
            return;
        }
        // The device's clock, from a punch of a device that sends it. Stamped punches must be
        // fresh unconditionally (even when `replacing` is `None`), or a captured punch could be
        // replayed after `ended` expires to spawn ghost tunnels or abort an active handshake.
        let stamp = wire::punch_time(&opened.payload);
        if !opened.payload.is_empty() && stamp.is_none() {
            return;
        }
        let now = unix_now();
        if let Some(time) = stamp
            && now.abs_diff(time) > record::CLIENT_FRESH_SECONDS
        {
            // With a path open its clock was right: this one is a replay.
            if replacing.is_none() {
                self.clock_differs(&peer, now, time);
            }
            return;
        }
        if let Some(current) = replacing {
            // An active path whose device started again is replaced at once, without waiting
            // for the old one to time out. Only a fresh punch sealed with this device's keys
            // and sent after the active session began counts: a captured older or unstamped
            // punch cannot break an in-progress handshake or working stream.
            if !stamp.is_some_and(|time| time > current) {
                return;
            }
        }
        // A device that has to wait is told here, without a thread for each of its punches.
        if self.busy(&self.shared.tunnels.read().unwrap(), &tag) {
            self.waits(&peer);
            return;
        }
        // The path starts on a thread of its own: this thread takes every path's media. Punches
        // that come meanwhile (for this device, even with distinct session nonces) are dropped;
        // a real device retries every 100 ms.
        if !self.shared.starting.lock().unwrap().insert(tag) {
            return;
        }
        let opening = self.clone();
        let mut datagram = datagram.to_vec();
        let spawned = thread::Builder::new()
            .name("internet play open".into())
            .spawn(move || {
                let tunnel = opening.open(&peer, client, stamp.unwrap_or(0), vec![from]);
                opening.shared.starting.lock().unwrap().remove(&tag);
                if let Some(tunnel) = tunnel {
                    tunnel.receive(&mut datagram, from);
                }
            });
        if spawned.is_err() {
            self.shared.starting.lock().unwrap().remove(&tag);
        }
    }
}

mod worker;
pub(crate) use worker::stun_retry_delay;

#[cfg(test)]
mod load_tests;
#[cfg(test)]
mod tests;
