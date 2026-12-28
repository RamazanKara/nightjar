//! The device's side: find the host's record in the DHT, publish its own, punch, and stand in for
//! the host's ports on a loopback address ([`tunnel::local_end`]).

use crate::{
    Millis,
    crypto::Key,
    node::{LOOKUP_DEADLINE, Node, STUN_WAIT, any_dual_stack, unix_now},
    punch,
    record::{self, Keys, Nat, Ports, Record, Role},
    stun,
    tunnel::{self, Bridge, State, Tunnel},
};
use std::{
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

mod discovery;

/// What a device learned about the host on the LAN (`/internet-play/v1`): used while the DHT
/// has nothing newer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostInfo {
    pub session: Option<[u8; 16]>,
    pub endpoints: Vec<SocketAddr>,
    pub nat: Nat,
    pub ports: Ports,
}

#[derive(Clone)]
pub struct ClientConfig {
    /// Local tunnel slot (normally the host ID). Only names the loopback
    /// address. The rendezvous uses the secret, including during an invite.
    pub host_id: String,
    pub secret: Key,
    pub known: Option<HostInfo>,
    pub stun_servers: Vec<String>,
    pub bootstrap: Vec<String>,
    /// How long the tunnel stays silent first, asking no server and sending nothing. Stopped
    /// within it, it never was.
    pub head_start: Duration,
}

impl ClientConfig {
    /// Preferred local address before any platform-specific bind fallback.
    pub fn loopback_for(slot: &str) -> IpAddr {
        tunnel::loopback_for(78, slot)
    }
}

impl std::fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientConfig")
            .field("host_id", &self.host_id)
            .field("known", &self.known)
            .field("stun_servers", &self.stun_servers)
            .field("bootstrap", &self.bootstrap)
            .field("head_start", &self.head_start)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Finding this device's public address and the host's record.
    LookingUp,
    /// Both sides are punching.
    Punching,
    /// Through: the client connects to `address`, a loopback address, with the host's port
    /// numbers ([`tunnel::local_end`]).
    Connected {
        address: IpAddr,
        peer: SocketAddr,
        ports: Ports,
    },
    Failed(String),
    Stopped,
}

/// Why no direct path came up, as [`Status::Failed`] says it. The apps read from these what the
/// player can do about it.
pub const UDP_BLOCKED: &str = "this device's network blocks UDP to the internet";
pub const RECORD_NOT_FOUND: &str = "the PC's record was not found: the PC may be off or asleep, or Play over the internet is off on it";
pub const BOTH_SYMMETRIC: &str = "both networks give each destination another port (symmetric NAT), so no direct path opens; forward the ports on the PC's router, or use IPv6";
pub const RECORD_NOT_STORED: &str =
    "this device's record could not be stored in the DHT, so the PC could not answer";
pub const PORTS_TAKEN: &str = "this device could not open the ports a direct path needs: close other game streaming programs on it and try again, or use a VPN";
pub const PC_SILENT: &str =
    "the PC did not answer: it may be off or asleep, or its network blocks the path";

/// How long an old path's sockets take to close: its threads wake at least twice a second.
const REPLACE_WAIT: Millis = 2_000;
/// Pause before the one-shot cold-start DHT retry when the initial lookup found no host record.
const COLD_START_RETRY_DELAY: Millis = 3_000;
/// Upper bound on waiting for the cold-start DHT retry lookup so offline hosts don't hang for a
/// second full 2-window scan and `CONNECT_WAIT` stays tightly aligned with `PUNCH_WAIT`.
const COLD_START_RETRY_WAIT: Millis = 10_000;

const fn max(a: Millis, b: Millis) -> Millis {
    if a > b { a } else { b }
}

/// The longest [`ClientTunnel`] takes to connect or fail: STUN beside the PC's record in two
/// windows, an optional bounded cold-start retry lookup, a path replaced when that record names a
/// newer session, this device's record, then [`punch::AFTER_PUBLISH`]. A caller that waits for it
/// waits this long.
pub const CONNECT_WAIT: Duration = Duration::from_millis(
    max(STUN_WAIT, 2 * LOOKUP_DEADLINE)
        + COLD_START_RETRY_DELAY
        + COLD_START_RETRY_WAIT
        + REPLACE_WAIT
        + punch::PUBLISH
        + punch::AFTER_PUBLISH,
);

/// Where the PC is: from its record in the DHT, or from what the LAN told.
#[derive(Clone, Debug)]
struct Target {
    session: [u8; 16],
    endpoints: Vec<SocketAddr>,
    nat: Nat,
    ports: Ports,
}

impl Target {
    fn from_record(record: Record) -> Self {
        Self {
            session: record.session,
            ports: record.ports.unwrap_or_default(),
            endpoints: record.endpoints,
            nat: record.nat,
        }
    }

    fn known(info: &HostInfo) -> Option<Self> {
        let session = info.session?;
        let usable = !info
            .endpoints
            .iter()
            .any(|e| crate::overlay::is_virtual(*e))
            && !info.endpoints.is_empty()
            && info.ports.http != 0
            && info.ports.https != 0;
        usable.then(|| Self {
            session,
            endpoints: info.endpoints.clone(),
            nat: info.nat,
            ports: info.ports,
        })
    }
}

/// A path being punched towards a [`Target`].
struct Path {
    target: Target,
    tunnel: Tunnel,
}

/// This device's record on its way into the DHT, and how long punching may go on.
struct Publication {
    stored: mpsc::Receiver<usize>,
    /// How many DHT nodes took the record's copies (bucketed and legacy), once the puts
    /// returned; zero only when neither copy was stored anywhere.
    confirmed: Option<usize>,
    /// The record's time, also its DHT sequence number.
    time: u64,
    /// Until the put returns: its longest run, then [`punch::AFTER_PUBLISH`]. After: that long
    /// from its return.
    deadline: Instant,
}

impl Publication {
    fn poll(&mut self, node: &Node, tunnel: &Tunnel) {
        if self.confirmed.is_some() {
            return;
        }
        let confirmed = match self.stored.try_recv() {
            Ok(confirmed) => confirmed,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => 0,
        };
        self.confirmed = Some(confirmed);
        self.deadline = Instant::now() + Duration::from_millis(punch::AFTER_PUBLISH);
        tunnel.hold_punching_until(node.now() + punch::AFTER_PUBLISH);
    }
}

/// A live challenge response is more recent evidence than a cached directory
/// entry from the same second. Both times come from the host's clock.
#[derive(Clone, Copy)]
struct LiveSession {
    session: [u8; 16],
    time: u64,
}

impl LiveSession {
    fn learn(reply: &Record, known: Option<&mut HostInfo>) -> Self {
        if let Some(known) = known {
            known.session = Some(reply.session);
            if let Some(ports) = reply.ports {
                known.ports = ports;
            }
        }
        Self {
            session: reply.session,
            time: reply.time,
        }
    }
}

fn directory_record(
    keys: &Keys,
    window: u64,
    item: &crate::dht::Item,
    live: Option<LiveSession>,
) -> Option<Record> {
    let record = Record::from_item(keys, Role::Host, window, item)?;
    // Filter before a current-window result can cancel sibling lookups.
    if live.is_some_and(|seen| record.session != seen.session && record.time <= seen.time) {
        return None;
    }
    Some(record)
}

/// Looks the PC's record up on a thread of its own, concurrently across bucketed and legacy keys
/// in this window and the previous one. Cancels remaining lookups once a current-window record
/// answers. The answer is None when there is none, or when the thread could not start.
fn look_up(node: &Node, keys: &Keys, live: Option<LiveSession>) -> mpsc::Receiver<Option<Record>> {
    let (sender, receiver) = mpsc::channel();
    let (node, keys) = (node.clone(), keys.clone());
    let _ = thread::Builder::new()
        .name("internet play lookup".into())
        .spawn(move || {
            let queries = keys.lookup_queries(Role::Host, unix_now(), false);
            let targets: Vec<(&[u8; 32], &[u8])> = queries
                .iter()
                .map(|(_, public, salt)| (public, salt.as_slice()))
                .collect();
            let current_window = queries[0].0;
            let found = node
                .get_concurrent(
                    &targets,
                    None,
                    |index, item| directory_record(&keys, queries[index].0, &item, live),
                    |index, _| queries[index].0 == current_window,
                )
                .into_iter()
                .flatten()
                .next();
            let _ = sender.send(found);
        });
    receiver
}

fn poll_lookup(lookup: &mut Option<mpsc::Receiver<Option<Record>>>) -> Option<Record> {
    let found = match lookup.as_ref()?.try_recv() {
        Ok(found) => found,
        Err(mpsc::TryRecvError::Disconnected) => None,
        Err(mpsc::TryRecvError::Empty) => return None,
    };
    *lookup = None;
    found
}

struct Shared {
    status: Mutex<Status>,
    tunnel: Mutex<Option<Tunnel>>,
    node: Mutex<Option<Node>>,
    ended_at: Mutex<Option<Instant>>,
    stop: AtomicBool,
}

#[derive(Clone)]
pub struct ClientTunnel {
    shared: Arc<Shared>,
}

/// A lost close packet is indistinguishable from transport failure. Explicit
/// peer shutdown or revocation must still end the attempt.
fn retry_native(reason: &str) -> bool {
    matches!(reason, crate::overlay::LOST | tunnel::PEER_TIMEOUT)
}

impl ClientTunnel {
    /// Starts connecting in the background; [`ClientTunnel::status`] tells how it goes.
    pub fn start(config: ClientConfig) -> Self {
        let (tunnel, launch) = Self::prepare();
        launch(config);
        tunnel
    }

    /// Register the handle before the worker can bind ports. Stopping it
    /// between registration and launch prevents a cancelled start.
    pub fn prepare() -> (Self, impl FnOnce(ClientConfig)) {
        Self::prepare_with_networks(Vec::new())
    }

    pub fn prepare_with_networks(
        networks: Vec<crate::overlay::Destination>,
    ) -> (Self, impl FnOnce(ClientConfig)) {
        let shared = Arc::new(Shared {
            status: Mutex::new(Status::LookingUp),
            tunnel: Mutex::new(None),
            node: Mutex::new(None),
            ended_at: Mutex::new(None),
            stop: AtomicBool::new(false),
        });
        let tunnel = Self { shared };
        (tunnel.clone(), move |config| {
            tunnel.launch(config, networks)
        })
    }

    fn launch(self, config: ClientConfig, networks: Vec<crate::overlay::Destination>) {
        if self.stopped() {
            return;
        }
        let working = self.clone();
        let spawned = thread::Builder::new()
            .name("internet play connect".into())
            .spawn(move || {
                let outcome = working.connect(config, &networks);
                if let Err(reason) = outcome {
                    working.set(Status::Failed(reason));
                }
                // The path is gone or never came: nothing listens on the node any more.
                if let Some(node) = working.shared.node.lock().unwrap().take() {
                    node.stop();
                }
            });
        if let Err(error) = spawned {
            self.set(Status::Failed(format!("could not start: {error}")));
        }
    }

    pub fn status(&self) -> Status {
        let status = self.shared.status.lock().unwrap().clone();
        if let Status::Connected { peer, .. } = status
            // A path that ended since is reported as such.
            && let Some(tunnel) = self.shared.tunnel.lock().unwrap().as_ref()
            && let State::Closed(reason) = tunnel.state()
        {
            if crate::overlay::is_virtual(peer) && retry_native(&reason) && !self.stopped() {
                return Status::LookingUp;
            }
            return Status::Failed(format!("the connection over the internet ended: {reason}"));
        }
        status
    }

    /// True for handles to the same connection attempt, including while it starts.
    pub fn same_attempt(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }

    pub fn is_active(&self) -> bool {
        matches!(
            self.status(),
            Status::LookingUp | Status::Punching | Status::Connected { .. }
        )
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Release);
        {
            let mut ended = self.shared.ended_at.lock().unwrap();
            ended.get_or_insert_with(Instant::now);
        }
        if let Some(tunnel) = self.shared.tunnel.lock().unwrap().take() {
            tunnel.close("the device disconnected");
        }
        if let Some(node) = self.shared.node.lock().unwrap().take() {
            node.set_handler(Box::new(|_, _| {}));
            node.stop();
        }
        self.set(Status::Stopped);
    }

    pub fn ended_at(&self) -> Option<Instant> {
        *self.shared.ended_at.lock().unwrap()
    }

    fn set(&self, status: Status) {
        let is_terminal = matches!(status, Status::Failed(_) | Status::Stopped);
        let mut current = self.shared.status.lock().unwrap();
        if *current != Status::Stopped {
            *current = status;
        }
        drop(current);
        if is_terminal {
            let mut ended = self.shared.ended_at.lock().unwrap();
            ended.get_or_insert_with(Instant::now);
        }
    }

    fn stopped(&self) -> bool {
        self.shared.stop.load(Ordering::Acquire)
    }

    fn connect(
        &self,
        mut config: ClientConfig,
        networks: &[crate::overlay::Destination],
    ) -> Result<(), String> {
        let begins = Instant::now() + config.head_start;
        while Instant::now() < begins {
            if self.stopped() {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(25).min(begins - Instant::now()));
        }
        if self.stopped() {
            return Ok(());
        }
        let node = Node::bind(any_dual_stack(), config.bootstrap.clone())
            .map_err(|error| format!("no UDP socket for the internet path: {error}"))?;
        *self.shared.node.lock().unwrap() = Some(node.clone());
        let keys = Keys::new(config.secret);
        let local = tunnel::bindable_loopback(ClientConfig::loopback_for(&config.host_id));
        let Some(discovery::Native {
            client_session,
            mut lookup,
            known,
            answers,
            live,
        }) = self.discover(&node, &keys, local, &mut config, networks)?
        else {
            return Ok(());
        };
        let mut own: Vec<SocketAddr> = Vec::new();
        for answer in &answers {
            if !own.contains(answer) {
                own.push(*answer);
            }
        }
        let nat = node.local_addr().map_or(Nat::Unknown, |local| {
            Nat::from_mapping(stun::mapping(local, &answers))
        });
        if self.stopped() {
            return Ok(());
        }

        let mut path = match known {
            Some(path) => path,
            None => {
                // Nothing to punch yet: the PC's record decides.
                let mut found = None;
                if let Some(receiver) = lookup.take() {
                    while !self.stopped() {
                        match receiver.recv_timeout(Duration::from_millis(100)) {
                            Ok(record) => {
                                found = record;
                                break;
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                }
                if self.stopped() {
                    return Ok(());
                }
                // Cold-start invite race: the host may still be finishing STUN + its first DHT
                // put when the friend opens the link right after it was created. Retry once after
                // a brief pause if STUN succeeded on this side, bounded to `COLD_START_RETRY_WAIT`.
                if found.is_none() && !answers.is_empty() {
                    let retry_at = Instant::now() + Duration::from_millis(COLD_START_RETRY_DELAY);
                    while !self.stopped() && Instant::now() < retry_at {
                        thread::sleep(Duration::from_millis(100));
                    }
                    if self.stopped() {
                        return Ok(());
                    }
                    let retry = look_up(&node, &keys, live);
                    let retry_deadline =
                        Instant::now() + Duration::from_millis(COLD_START_RETRY_WAIT);
                    while !self.stopped() && Instant::now() < retry_deadline {
                        let wait = retry_deadline
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(100));
                        match retry.recv_timeout(wait) {
                            Ok(record) => {
                                found = record;
                                break;
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    }
                }
                if self.stopped() {
                    return Ok(());
                }
                let Some(record) = found else {
                    return Err(if answers.is_empty() {
                        UDP_BLOCKED.to_owned()
                    } else {
                        RECORD_NOT_FOUND.to_owned()
                    });
                };
                self.open_path_retrying(
                    &node,
                    &keys,
                    client_session,
                    local,
                    Target::from_record(record),
                )?
            }
        };
        if self.stopped() {
            return Ok(());
        }
        let mut publication = self.publish(&node, &keys, &path, client_session, nat, &own, 0);

        let mut closed_reason = None;
        while !self.stopped() {
            match path.tunnel.state() {
                State::Connected(peer) => {
                    self.wait_connected(&path, local, peer);
                    return Ok(());
                }
                State::Closed(reason) => {
                    closed_reason = Some(reason);
                    break;
                }
                State::Punching => {}
            }
            let found = poll_lookup(&mut lookup);
            if let Some(target) = found.map(Target::from_record) {
                if target.session == path.target.session {
                    path.tunnel
                        .add_candidates(&punch::candidates(&target.endpoints, target.nat));
                } else {
                    // The PC started again since the LAN told: a new path, and a record for it.
                    path = self.replace_path(&node, &keys, client_session, local, path, target)?;
                    let after = publication.time + 1;
                    publication =
                        self.publish(&node, &keys, &path, client_session, nat, &own, after);
                }
            }
            publication.poll(&node, &path.tunnel);
            if Instant::now() >= publication.deadline {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        if self.stopped() {
            return Ok(());
        }
        path.tunnel.close("no path");
        Err(match closed_reason.as_deref() {
            Some(reason) if reason != "no punch got through" => reason.to_owned(),
            _ if nat == Nat::Symmetric && path.target.nat == Nat::Symmetric => {
                BOTH_SYMMETRIC.to_owned()
            }
            _ if publication.confirmed == Some(0) => RECORD_NOT_STORED.to_owned(),
            _ => PC_SILENT.to_owned(),
        })
    }

    fn wait_connected(&self, path: &Path, local: IpAddr, peer: SocketAddr) {
        self.set(Status::Connected {
            address: local,
            peer,
            ports: path.target.ports,
        });
        path.tunnel.wait_closed();
    }

    /// A peer can connect and close between two observations. Inspect the
    /// terminal reason in the same place whether or not we saw Connected.
    /// Retry only a provider failure, never a direct path that won the race.
    fn wait_for_fallback(&self, path: &Path, local: IpAddr) -> Result<bool, String> {
        const NO_PUNCH: &str = "private network unavailable";
        let deadline = Instant::now() + Duration::from_secs(2);
        while !self.stopped() {
            match path.tunnel.state() {
                State::Connected(peer) => {
                    self.wait_connected(path, local, peer);
                    if !crate::overlay::is_virtual(peer) {
                        return Ok(false);
                    }
                }
                State::Closed(reason) if retry_native(&reason) || reason == NO_PUNCH => {
                    return Ok(true);
                }
                State::Closed(reason) => {
                    return Err(format!("the connection over the internet ended: {reason}"));
                }
                State::Punching if Instant::now() >= deadline => {
                    // close preserves a peer's reason if shutdown won the race.
                    path.tunnel.close(NO_PUNCH);
                }
                State::Punching => thread::sleep(Duration::from_millis(20)),
            }
        }
        Ok(false)
    }

    /// Starts punching `target`, retrying briefly on `AddrInUse` while a previous tunnel's
    /// local TCP/UDP sockets finish closing. Another program's ports cost no wait
    /// ([`tunnel::local_end`]).
    fn open_path_retrying(
        &self,
        node: &Node,
        keys: &Keys,
        client_session: [u8; 16],
        local: IpAddr,
        target: Target,
    ) -> Result<Path, String> {
        let deadline = Instant::now() + Duration::from_millis(REPLACE_WAIT);
        loop {
            match self.open_path(node, keys, client_session, local, target.clone()) {
                Err((true, _)) if Instant::now() < deadline && !self.stopped() => {
                    thread::sleep(Duration::from_millis(25))
                }
                Err((_, message)) => return Err(message),
                Ok(path) => return Ok(path),
            }
        }
    }

    /// Starts punching `target` and makes it the path the node's datagrams go to.
    /// Returns `(addr_in_use, message)` on error so callers can retry transient socket teardown.
    fn open_path(
        &self,
        node: &Node,
        keys: &Keys,
        client_session: [u8; 16],
        local: IpAddr,
        target: Target,
    ) -> Result<Path, (bool, String)> {
        if target.ports.http == 0 || target.ports.https == 0 {
            return Err((false, "the PC did not say which ports it uses".to_owned()));
        }
        let tunnel = Tunnel::start(
            node.clone(),
            Role::Client,
            keys.path(&target.session, &client_session),
            client_session,
            punch::candidates(&target.endpoints, target.nat),
            Bridge::Device {
                local,
                ports: target.ports,
            },
        )
        .map_err(|error| {
            let busy = error.kind() == std::io::ErrorKind::AddrInUse;
            let message = if busy {
                format!(
                    "the PC's ports are already in use on {local}. Two connections cannot share the same local address and ports. Close the other connection and try again"
                )
            } else {
                format!("{PORTS_TAKEN} ({error})")
            };
            (busy, message)
        })?;
        let receiving = tunnel.clone();
        node.set_handler(Box::new(move |datagram, from| {
            receiving.receive(datagram, from)
        }));
        *self.shared.tunnel.lock().unwrap() = Some(tunnel.clone());
        if self.stopped() {
            // `stop` ran meanwhile and closed the path before this one, or none.
            tunnel.close("the device disconnected");
        }
        self.set(Status::Punching);
        Ok(Path { target, tunnel })
    }

    /// Closes `old` and opens a path to `target` on the same ports once `old` let them go.
    fn replace_path(
        &self,
        node: &Node,
        keys: &Keys,
        client_session: [u8; 16],
        local: IpAddr,
        old: Path,
        target: Target,
    ) -> Result<Path, String> {
        old.tunnel.close("the PC started again");
        node.set_handler(Box::new(|_, _| {}));
        self.shared.tunnel.lock().unwrap().take();
        drop(old);
        self.open_path_retrying(node, keys, client_session, local, target)
    }

    /// Stores this device's record for `path` on a thread of its own, so punching goes on
    /// meanwhile: the host learns this device's endpoints and session from it. The record's
    /// time is at least `after`, which a record it replaces needs.
    #[allow(clippy::too_many_arguments)]
    fn publish(
        &self,
        node: &Node,
        keys: &Keys,
        path: &Path,
        client_session: [u8; 16],
        nat: Nat,
        own: &[SocketAddr],
        after: u64,
    ) -> Publication {
        let record = Record {
            role: Role::Client,
            time: unix_now().max(after),
            session: client_session,
            peer_session: path.target.session,
            nat,
            endpoints: own.to_vec(),
            ports: None,
        };
        let time = record.time;
        path.tunnel
            .hold_punching_until(punch::device_deadline(node.now()));
        let deadline =
            Instant::now() + Duration::from_millis(punch::PUBLISH + punch::AFTER_PUBLISH);
        let (sender, stored) = mpsc::channel();
        let (node, keys) = (node.clone(), keys.clone());
        let _ = thread::Builder::new()
            .name("internet play publish".into())
            .spawn(move || {
                let [bucketed, legacy] =
                    record.items(&keys, record::window(record.time), crate::crypto::random());
                // Dual-publish compat: a host that has not upgraded looks up only the legacy
                // static name, so the same record goes out under it concurrently too. Neither put
                // stands in the other's way; the count sent back totals both, so it is zero only
                // when neither copy was stored anywhere.
                let (bucketed_stored, legacy_stored) = node.put_both(&bucketed, &legacy);
                let stored = bucketed_stored + legacy_stored;
                let _ = sender.send(stored);
            });
        Publication {
            stored,
            confirmed: None,
            time,
            deadline,
        }
    }
}

#[cfg(test)]
mod tests;
