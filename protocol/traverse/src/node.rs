//! One UDP socket for everything internet play sends: STUN queries, DHT lookups and the
//! punched paths. Using the one socket matters: the public address STUN reports and the DHT
//! record publishes is the NAT mapping of this socket, the one the peer punches.
//!
//! A thread receives and sorts datagrams by their first bytes (STUN, KRPC, [`crate::wire`]).
//! STUN queries and DHT lookups block the thread that asks; punched paths get their datagrams
//! through a handler.

use crate::{
    Millis,
    dht::{self, FragmentAssembler, Id, Lookup, Message, StoredValue, Tid},
    directory::Directory,
    stun, udp,
};
use std::{
    collections::HashMap,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV6, ToSocketAddrs, UdpSocket},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

/// Takes the datagrams of punched paths: (datagram, sender). The datagram is the receive
/// buffer itself, which the handler may decrypt in place.
pub type Handler = Box<dyn Fn(&mut [u8], SocketAddr) + Send + Sync>;

/// How long a lookup may take in all.
pub const LOOKUP_DEADLINE: Millis = 20_000;
/// How long STUN servers get to answer.
pub const STUN_WAIT: Millis = 3_000;
/// Once every query in one address family has answered, wait at most this long for the other
/// family in case it is silently blackholed rather than failing immediately with unreachable.
const STUN_FAMILY_GRACE: Millis = 400;
/// How long a put waits for the nodes' confirmations after its lookup.
pub const PUT_WAIT: Millis = 3_000;
/// The bootstrap names' addresses are kept this long: hostnames of DHT routers change rarely, and
/// a lookup that reached no node resolves them again at once.
const BOOTSTRAP_KEPT: Millis = 30 * 60_000;
/// A resolution that found nothing (no DNS yet, or the name is gone) is tried again after this.
const BOOTSTRAP_RETRY: Millis = 10_000;
/// How long the receive thread waits in `poll`/`WSAPoll` before refreshing the handler and
/// checking for stop: the same 250 ms wake the old socket read timeout provided.
const NODE_POLL_TIMEOUT: Duration = Duration::from_millis(250);
/// The receive buffer asked for the node's own internet play socket (STUN, DHT and the
/// tunnel's datagrams share it). The OS may grant less; smaller sizes are tried down to
/// [`RECEIVE_BUFFER_MIN`], as Nightjar's session sockets do.
pub const RECEIVE_BUFFER: usize = 8 << 20;
/// The receive buffer asked for each tunnel media end: a forwarder thread wakes on every
/// datagram, so a bounded queue keeps tunnelled latency low where the node's 8 MiB would
/// bank hundreds of milliseconds of 4K video. The OS may grant less, down to
/// [`RECEIVE_BUFFER_MIN`].
pub(crate) const MEDIA_RECEIVE_BUFFER: usize = 512 << 10;
/// The send buffer asked for every internet play socket: prevents bursts of 4K video/FEC
/// datagrams from overflowing the default Windows/macOS send buffer.
pub const SEND_BUFFER: usize = 4 << 20;
const RECEIVE_BUFFER_MIN: usize = 32767;
const RECEIVE_BUFFER_STEP: usize = 16384;
/// Per-datagram scratch buffer size for UDP receives: covers AC-3/E-AC-3 (4160 B+), jumbo
/// video packets, and any valid IPv4/IPv6 UDP payload without truncation or `WSAEMSGSIZE`.
pub(crate) const UDP_BUFFER_SIZE: usize = 65_536;

/// Requests `target` bytes via `set`, falling back by exponential halving and binary search
/// down to `step` granularity (stopping at `min`) so capped OSes converge in O(log N) calls.
fn set_buffer_stepped(
    mut set: impl FnMut(usize) -> io::Result<()>,
    target: usize,
    min: usize,
    step: usize,
) {
    if set(target).is_ok() {
        return;
    }
    let mut hi = target;
    let mut lo = (target / 2).max(min);
    while set(lo).is_err() {
        if lo <= min {
            return;
        }
        hi = lo;
        lo = (lo / 2).max(min);
    }
    while hi.saturating_sub(lo) > step {
        let mid = lo + (hi - lo) / 2;
        let aligned = (mid / step) * step;
        let probe = if aligned > lo { aligned } else { mid };
        if set(probe).is_ok() {
            lo = probe;
        } else {
            hi = probe;
        }
    }
}

/// Disables Winsock's `SIO_UDP_CONNRESET` so an ICMP Port Unreachable from a dead peer or
/// NAT hole-punch probe does not surface as `WSAECONNRESET` on a shared UDP receive socket.
#[cfg(windows)]
fn disable_udp_connreset(socket: &socket2::Socket) {
    use std::os::windows::io::AsRawSocket;

    // SIO_UDP_CONNRESET = IOC_IN (0x8000_0000) | IOC_VENDOR (0x1800_0000) | 12
    const SIO_UDP_CONNRESET: u32 = 0x9800_000C;

    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSAIoctl(
            s: usize,
            dw_io_control_code: u32,
            lpv_in_buffer: *const std::ffi::c_void,
            cb_in_buffer: u32,
            lpv_out_buffer: *mut std::ffi::c_void,
            cb_out_buffer: u32,
            lpcb_bytes_returned: *mut u32,
            lp_overlapped: *mut std::ffi::c_void,
            lp_completion_routine: *const std::ffi::c_void,
        ) -> i32;
    }

    let behavior: u32 = 0; // FALSE
    let mut bytes_returned: u32 = 0;
    // SAFETY: `socket` is a live Winsock UDP socket handle; `behavior` and `bytes_returned`
    // are valid aligned 4-byte stack values for synchronous `SIO_UDP_CONNRESET`.
    unsafe {
        WSAIoctl(
            socket.as_raw_socket() as usize,
            SIO_UDP_CONNRESET,
            (&raw const behavior).cast(),
            std::mem::size_of::<u32>() as u32,
            std::ptr::null_mut(),
            0,
            &raw mut bytes_returned,
            std::ptr::null_mut(),
            std::ptr::null(),
        );
    }
}

/// A UDP socket bound at `address`, with as much of [`RECEIVE_BUFFER`] and [`SEND_BUFFER`] as
/// the OS grants.
pub fn bind_udp(address: SocketAddr) -> io::Result<UdpSocket> {
    bind_udp_sized(address, RECEIVE_BUFFER)
}

/// A UDP socket for a tunnel media end: the node's send buffer, but only
/// [`MEDIA_RECEIVE_BUFFER`] of receive queue so a stalled forwarder cannot bank latency.
pub(crate) fn bind_media_udp(address: SocketAddr) -> io::Result<UdpSocket> {
    bind_udp_sized(address, MEDIA_RECEIVE_BUFFER)
}

#[cfg(not(target_arch = "wasm32"))]
fn bind_udp_sized(address: SocketAddr, receive_buffer: usize) -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(
        Domain::for_address(address),
        Type::DGRAM,
        Some(Protocol::UDP),
    )?;
    if address.is_ipv6() {
        // A dual-stack socket: one `::` socket carries both families where the platform
        // allows it, so STUN and the DHT reach either. Where it refuses, the IPv6 side
        // still works and IPv4 sends simply go nowhere.
        let _ = socket.set_only_v6(false);
    }
    #[cfg(windows)]
    disable_udp_connreset(&socket);
    set_buffer_stepped(
        |size| socket.set_recv_buffer_size(size),
        receive_buffer,
        RECEIVE_BUFFER_MIN,
        RECEIVE_BUFFER_STEP,
    );
    set_buffer_stepped(
        |size| socket.set_send_buffer_size(size),
        SEND_BUFFER,
        RECEIVE_BUFFER_MIN,
        RECEIVE_BUFFER_STEP,
    );
    socket.bind(&address.into())?;
    Ok(socket.into())
}

#[cfg(target_arch = "wasm32")]
fn bind_udp_sized(_address: SocketAddr, _receive_buffer: usize) -> io::Result<UdpSocket> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "OS sockets are unavailable on wasm32",
    ))
}

/// Raises the calling thread to `THREAD_PRIORITY_ABOVE_NORMAL`: the node's receive loop and
/// each media forwarder must wake and drain their sockets ahead of ordinary client work, or
/// a busy scheduler turns a received datagram into tunnel latency.
#[cfg(windows)]
pub(crate) fn raise_thread_priority() {
    const THREAD_PRIORITY_ABOVE_NORMAL: i32 = 1;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> isize;
        fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    }

    // SAFETY: `GetCurrentThread` returns a pseudo-handle valid on the calling thread, and
    // the priority is a Win32 thread priority value. Failure leaves the default priority.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
}

#[derive(Clone)]
pub struct Node {
    shared: Arc<Shared>,
}

#[cfg(test)]
pub(crate) struct NodeProbe(std::sync::Weak<Shared>);

#[cfg(test)]
impl NodeProbe {
    pub(crate) fn is_alive(&self) -> bool {
        self.0.upgrade().is_some()
    }
}

struct Shared {
    socket: UdpSocket,
    /// The bound socket's family after any IPv4 fallback: an IPv6 socket takes an IPv4
    /// destination only in its mapped form (`::ffff:a.b.c.d`, see [`outgoing`]).
    ipv6: bool,
    /// True when `socket` is an unspecified IPv6 socket with `IPV6_V6ONLY=false`: its name
    /// resolution offers both families.
    dual_stack: bool,
    clock: Instant,
    stop: AtomicBool,
    id: Id,
    bootstrap: Vec<String>,
    state: Mutex<State>,
    /// Counts [`Node::set_handler`] calls, so the receive thread takes `state`'s lock for the
    /// handler only when it changed.
    handler_version: AtomicU64,
    /// Number of in-flight DHT queries in `state.dht`; when zero, unsolicited MessagePack map
    /// datagrams are dropped on the receive thread without locking or decoding.
    dht_pending: AtomicUsize,
    /// The bootstrap names' addresses and when they were resolved ([`Node::seeds`]).
    resolved: Mutex<Option<(Millis, Vec<SocketAddr>)>>,
    /// Outgoing datagrams dropped because the nonblocking send hit a full queue.
    congestion_drops: AtomicU64,
    /// How many times the bootstrap names were resolved.
    #[cfg(test)]
    resolutions: AtomicU64,
    /// What this node sent and got from the DHT and STUN servers.
    #[cfg(test)]
    pub(crate) traffic: crate::dht_sim::Traffic,
    /// The simulated internet this node is on instead of its socket.
    #[cfg(test)]
    net: Option<Arc<crate::dht_sim::Net>>,
    /// How many poll waits the receive thread went through, for idle-spin tests.
    #[cfg(test)]
    receive_polls: AtomicU64,
}

type DhtAnswer = (Tid, SocketAddr, Message);

#[derive(Default)]
struct State {
    stun: HashMap<[u8; 12], mpsc::Sender<([u8; 12], SocketAddr)>>,
    dht: HashMap<(Tid, SocketAddr), mpsc::Sender<DhtAnswer>>,
    next_tid: Tid,
    directory: Directory,
    handler: Option<Arc<Handler>>,
}

impl Node {
    /// Binds one socket at `address` (port 0: any) and starts receiving. An unspecified
    /// IPv6 address ([`any_dual_stack`]) binds a dual-stack socket carrying both families;
    /// on a machine without IPv6 it falls back to binding any IPv4 address, so a network
    /// that only ever speaks IPv4 behaves exactly as before.
    pub fn bind(address: SocketAddr, bootstrap: Vec<String>) -> io::Result<Self> {
        let socket = match bind_udp(address) {
            Ok(socket) => socket,
            Err(error) => {
                if !(address.is_ipv6() && address.ip().is_unspecified()) {
                    return Err(error);
                }
                match bind_udp(SocketAddr::new(
                    IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                    address.port(),
                )) {
                    Ok(socket) => socket,
                    Err(_) => return Err(error),
                }
            }
        };
        socket.set_nonblocking(true)?;
        let local = socket.local_addr()?;
        let ipv6 = local.is_ipv6();
        #[cfg(not(target_arch = "wasm32"))]
        let dual_stack = ipv6
            && local.ip().is_unspecified()
            && socket2::SockRef::from(&socket)
                .only_v6()
                .is_ok_and(|only| !only);
        #[cfg(target_arch = "wasm32")]
        let dual_stack = false;
        #[cfg(test)]
        let net = crate::dht_sim::Net::of(&bootstrap);
        let shared = Arc::new(Shared {
            socket,
            ipv6,
            dual_stack,
            clock: Instant::now(),
            stop: AtomicBool::new(false),
            id: crate::crypto::random(),
            bootstrap,
            state: Mutex::new(State {
                next_tid: u32::from_be_bytes(crate::crypto::random()),
                ..State::default()
            }),
            handler_version: AtomicU64::new(0),
            dht_pending: AtomicUsize::new(0),
            resolved: Mutex::new(None),
            congestion_drops: AtomicU64::new(0),
            #[cfg(test)]
            resolutions: AtomicU64::new(0),
            #[cfg(test)]
            traffic: Default::default(),
            #[cfg(test)]
            net,
            #[cfg(test)]
            receive_polls: AtomicU64::new(0),
        });
        let receiver = shared.clone();
        thread::Builder::new()
            .name("internet play receive".into())
            .spawn(move || receive(receiver))?;
        Ok(Self { shared })
    }

    /// Milliseconds since the node started.
    pub fn now(&self) -> Millis {
        #[cfg(test)]
        if let Some(net) = &self.shared.net {
            return net.now();
        }
        self.shared.clock.elapsed().as_millis() as Millis
    }

    /// Unix time in seconds, as this node's records and windows take it.
    pub(crate) fn unix(&self) -> u64 {
        #[cfg(test)]
        if let Some(net) = &self.shared.net {
            return net.unix();
        }
        unix_now()
    }

    /// How long to wait for `millis` of this node's clock, which runs faster in the simulation.
    pub(crate) fn wait(&self, millis: Millis) -> Duration {
        #[cfg(test)]
        if let Some(net) = &self.shared.net {
            return net.real(millis);
        }
        Duration::from_millis(millis)
    }

    #[cfg(test)]
    pub(crate) fn traffic(&self) -> &crate::dht_sim::Traffic {
        &self.shared.traffic
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.shared.socket.local_addr()
    }

    pub fn send(&self, to: SocketAddr, datagram: &[u8]) {
        // A lost datagram is like one lost on the way; the protocols above resend.
        let _ = self.try_send(to, datagram);
    }

    /// Outgoing datagrams dropped because the nonblocking socket reported congestion
    /// (`WouldBlock`/`ENOBUFS`) instead of stalling the caller.
    pub fn congestion_drops(&self) -> u64 {
        self.shared.congestion_drops.load(Ordering::Relaxed)
    }

    /// Maps IPv4 destinations to IPv4-mapped IPv6 on an IPv6 socket ([`outgoing`]).
    fn map_destination(&self, to: SocketAddr) -> SocketAddr {
        outgoing(self.shared.ipv6, to)
    }

    fn note_send_error(&self, error: &io::Error) {
        if udp::is_congestion_send_error(error) {
            self.shared.congestion_drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn try_send(&self, to: SocketAddr, datagram: &[u8]) -> io::Result<usize> {
        if crate::overlay::is_virtual(to) {
            return crate::overlay::send(to, datagram);
        }
        #[cfg(test)]
        {
            self.shared.traffic.sent(self.now(), to, datagram);
            if let Some(net) = &self.shared.net {
                net.send(self.shared.id, to, datagram);
                return Ok(datagram.len());
            }
        }
        let to = self.map_destination(to);
        let result = self.shared.socket.send_to(datagram, to);
        if let Err(error) = &result {
            self.note_send_error(error);
        }
        result
    }

    /// Sends already-sealed datagrams nonblocking, batching with `sendmmsg` where available.
    /// Congestion drops never wait for room or retry already-sent datagrams.
    pub(crate) fn send_batch(&self, to: SocketAddr, datagrams: &[&[u8]]) {
        if datagrams.is_empty() {
            return;
        }
        if crate::overlay::is_virtual(to) {
            for data in datagrams {
                if let Err(e) = crate::overlay::send(to, data) {
                    self.note_send_error(&e)
                }
            }
            return;
        }
        let to = self.map_destination(to);
        let stats = udp::send_batch(&self.shared.socket, to, datagrams);
        if stats.congestion_dropped > 0 {
            self.shared
                .congestion_drops
                .fetch_add(stats.congestion_dropped as u64, Ordering::Relaxed);
        }
    }

    pub(crate) fn overlay_receiver(&self) -> crate::overlay::Receiver {
        let shared = Arc::downgrade(&self.shared);
        Arc::new(move |data, from| {
            let Some(shared) = shared.upgrade() else {
                return false;
            };
            if shared.stop.load(Ordering::Acquire) {
                return false;
            }
            if !data.is_empty() {
                let handler = shared.state.lock().unwrap().handler.clone();
                if let Some(handler) = handler {
                    handler(data, from);
                }
            }
            true
        })
    }

    pub fn set_handler(&self, handler: Handler) {
        let old = {
            let mut state = self.shared.state.lock().unwrap();
            // Check stop under `state` so a concurrent `Node::stop()` (which sets `stop = true`
            // before taking `state` in `clear_handler`) cannot leave a leaked handler `Arc` cycle.
            if self.shared.stop.load(Ordering::Acquire) {
                return;
            }
            let old = state.handler.replace(Arc::new(handler));
            self.shared.handler_version.fetch_add(1, Ordering::Release);
            old
        };
        drop(old);
    }

    pub fn clear_handler(&self) {
        let old = {
            let mut state = self.shared.state.lock().unwrap();
            let old = state.handler.take();
            self.shared.handler_version.fetch_add(1, Ordering::Release);
            old
        };
        drop(old);
    }

    pub fn is_stopped(&self) -> bool {
        self.shared.stop.load(Ordering::Acquire)
    }

    /// Stops receiving and releases any installed handler; the socket closes once the last clone
    /// is gone.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Release);
        self.clear_handler();
    }

    #[cfg(test)]
    pub(crate) fn alive_probe(&self) -> NodeProbe {
        NodeProbe(Arc::downgrade(&self.shared))
    }

    fn resolve(&self, entry: &str) -> Vec<SocketAddr> {
        #[cfg(test)]
        if self
            .shared
            .net
            .as_ref()
            .is_some_and(|net| net.is_nameless())
        {
            return Vec::new();
        }
        // A dual-stack socket is bound at the unspecified IPv6 address with `IPV6_V6ONLY=0`:
        // it resolves both families (two per family, so one dead address never hides the other).
        // Any other socket resolves only its own family, as before; an IPv4-mapped IPv6 bind
        // resolves as IPv4.
        let dual = self.shared.dual_stack;
        let v4 = self
            .local_addr()
            .map_or(true, |local| unmap_ipv4(local).is_ipv4());
        entry
            .to_socket_addrs()
            .map(|addresses| {
                // Canonicalize IPv4-mapped IPv6 addresses before filtering and caching so mapped
                // literals resolve on mapped binds and replies unmapped on receipt always match
                // cached DHT peer addresses.
                let mut normalized = Vec::new();
                for address in addresses.map(unmap_ipv4) {
                    if !normalized.contains(&address) {
                        normalized.push(address);
                    }
                }
                if dual {
                    let mut out: Vec<SocketAddr> = normalized
                        .iter()
                        .filter(|a| a.is_ipv4())
                        .take(2)
                        .copied()
                        .collect();
                    out.extend(normalized.iter().filter(|a| a.is_ipv6()).take(2).copied());
                    out
                } else {
                    normalized
                        .into_iter()
                        .filter(|address| address.is_ipv4() == v4)
                        .take(2)
                        .collect()
                }
            })
            .unwrap_or_default()
    }

    /// The public address each STUN server reports for this socket, in the servers' order;
    /// servers that don't answer are left out.
    pub fn stun(&self, servers: &[String]) -> Vec<SocketAddr> {
        self.stun_with(servers, |to, datagram| self.try_send(to, datagram))
    }

    fn stun_with(
        &self,
        servers: &[String],
        mut send: impl FnMut(SocketAddr, &[u8]) -> io::Result<usize>,
    ) -> Vec<SocketAddr> {
        let (sender, answers) = mpsc::channel();
        let mut asked = Vec::new();
        let mut all_transactions = Vec::new();
        for server in servers {
            let addresses = self.resolve(server);
            // One transaction per family: on a dual-stack socket a server with both an A
            // and an AAAA record is asked over each, and the answers are never mixed into
            // one mapping judgement (see `stun::mapping`).
            for family_is_v6 in [false, true] {
                let group: Vec<SocketAddr> = addresses
                    .iter()
                    .filter(|address| address.is_ipv6() == family_is_v6)
                    .copied()
                    .collect();
                if group.is_empty() {
                    continue;
                }
                let transaction: [u8; 12] = crate::crypto::random();
                self.shared
                    .state
                    .lock()
                    .unwrap()
                    .stun
                    .insert(transaction, sender.clone());
                all_transactions.push(transaction);
                asked.push((transaction, family_is_v6, group));
            }
        }
        drop(sender);
        let mut deadline = Instant::now() + self.wait(STUN_WAIT);
        let mut grace_applied = false;
        let mut found: HashMap<[u8; 12], SocketAddr> = HashMap::new();
        let mut next_send = Instant::now();
        while Instant::now() < deadline && found.len() < asked.len() && !self.is_stopped() {
            if Instant::now() >= next_send {
                for (transaction, _, addresses) in &mut asked {
                    if !found.contains_key(transaction) {
                        let request = stun::binding_request(transaction);
                        addresses.retain(|&address| {
                            !matches!(
                                send(address, &request),
                                Err(error) if is_unreachable_send_error(&error)
                            )
                        });
                    }
                }
                asked.retain(|(transaction, _, addresses)| {
                    found.contains_key(transaction) || !addresses.is_empty()
                });
                if found.len() >= asked.len() {
                    break;
                }
                next_send = Instant::now() + self.wait(500);
            }
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .min(self.wait(100));
            if let Ok((transaction, address)) = answers.recv_timeout(wait) {
                found.insert(transaction, address);
                if !grace_applied && found.len() < asked.len() {
                    let family_complete = |is_v6: bool| {
                        let mut total = 0usize;
                        let mut answered = 0usize;
                        for (tx, tx_v6, _) in &asked {
                            if *tx_v6 == is_v6 {
                                total += 1;
                                if found.contains_key(tx) {
                                    answered += 1;
                                }
                            }
                        }
                        total > 0 && answered == total
                    };
                    if family_complete(false) || family_complete(true) {
                        deadline = deadline.min(Instant::now() + self.wait(STUN_FAMILY_GRACE));
                        grace_applied = true;
                    }
                }
            }
        }
        let mut state = self.shared.state.lock().unwrap();
        for transaction in &all_transactions {
            state.stun.remove(transaction);
        }
        drop(state);
        asked
            .iter()
            .filter_map(|(transaction, _, _)| found.get(transaction).copied())
            .collect()
    }

    /// Whether a service that runs for days may look `targets` up now ([`Directory::may_ask`]).
    pub(crate) fn may_ask(&self, targets: &[Id], spare: u64) -> bool {
        let now = self.now();
        let mut state = self.shared.state.lock().unwrap();
        state.directory.may_ask(targets, spare, now)
    }

    /// Whether nobody on the internet answered the last lookup, nor since.
    pub(crate) fn is_quiet(&self) -> bool {
        self.shared.state.lock().unwrap().directory.is_quiet()
    }

    /// The bootstrap names' addresses, which a lookup asks once too few nodes that answered
    /// before do. The names resolve once and are kept ([`BOOTSTRAP_KEPT`]): resolving them for
    /// every lookup put a DNS query on every poll of every device, which cannot help a lookup
    /// that the known nodes serve.
    fn bootstrap_at(&self, now: Millis) -> Vec<SocketAddr> {
        let kept = {
            let resolved = self.shared.resolved.lock().unwrap();
            resolved.as_ref().and_then(|(at, addresses)| {
                let age = now.saturating_sub(*at);
                let keep = if addresses.is_empty() {
                    BOOTSTRAP_RETRY
                } else {
                    BOOTSTRAP_KEPT
                };
                (age < keep).then(|| addresses.clone())
            })
        };
        kept.unwrap_or_else(|| {
            // Resolved with no lock held: a slow DNS answer holds no other lookup back.
            #[cfg(test)]
            self.shared.resolutions.fetch_add(1, Ordering::Relaxed);
            let mut addresses = Vec::new();
            for entry in &self.shared.bootstrap {
                for address in self.resolve(entry) {
                    if !addresses.contains(&address) {
                        addresses.push(address);
                    }
                }
            }
            *self.shared.resolved.lock().unwrap() = Some((now, addresses.clone()));
            addresses
        })
    }

    /// Runs one lookup towards `target`, sending `make(tid)` to each node, and hands every
    /// decoded value (inline or reassembled from `ValueData` fragments) to `on_value`, until
    /// `deadline` at the latest, stopping early if `should_stop` returns `true`.
    fn lookup_until(
        &self,
        target: Id,
        deadline: Millis,
        make: impl Fn(Tid) -> Vec<u8>,
        mut on_value: impl FnMut(StoredValue),
        should_stop: impl Fn() -> bool,
    ) -> Lookup {
        if self.is_stopped() || should_stop() {
            return Lookup::new(target, &[], 0);
        }
        let (sender, answers) = mpsc::channel::<DhtAnswer>();
        let start = self.now();
        let bootstrap = self.bootstrap_at(start);
        let mut lookup = {
            let mut state = self.shared.state.lock().unwrap();
            let mut lookup = state.directory.lookup(target, &bootstrap, start);
            lookup.set_first_tid(state.next_tid);
            state.next_tid = state.next_tid.wrapping_add(dht::MAX_LOOKUP_QUERIES as u32);
            lookup
        };
        let mut assembler = FragmentAssembler::default();
        let mut parts_deadline: Option<Millis> = None;
        let mut registered: Vec<(Tid, SocketAddr)> = Vec::new();
        let mut cancelled = false;
        loop {
            if self.is_stopped() || should_stop() {
                cancelled = true;
                break;
            }
            let now = self.now();
            let queries = lookup.poll(now);
            if !queries.is_empty() {
                let mut state = self.shared.state.lock().unwrap();
                for (to, tid) in &queries {
                    let key = (*tid, unmap_ipv4(*to));
                    state.dht.insert(key, sender.clone());
                    registered.push(key);
                }
                self.shared
                    .dht_pending
                    .store(state.dht.len(), Ordering::Release);
            }
            for (to, tid) in queries {
                self.send(to, &make(tid));
            }
            if now > deadline {
                break;
            }
            if lookup.done() {
                if !assembler.has_pending() {
                    break;
                }
                let deadline = *parts_deadline.get_or_insert(now + dht::QUERY_TIMEOUT);
                if now >= deadline {
                    break;
                }
            }
            if self.is_stopped() || should_stop() {
                cancelled = true;
                break;
            }
            match answers.recv_timeout(self.wait(100)) {
                Ok((tid, from, Message::Reply { reply, .. }))
                    if lookup.on_reply(tid, from, &reply) =>
                {
                    let assembled = assembler.on_reply_parts(tid, from, &reply.value_parts);
                    if !assembler.is_pending(tid, from) {
                        let mut state = self.shared.state.lock().unwrap();
                        state.dht.remove(&(tid, from));
                        self.shared
                            .dht_pending
                            .store(state.dht.len(), Ordering::Release);
                    }
                    for value in reply.values {
                        on_value(value);
                    }
                    for value in assembled {
                        on_value(value);
                    }
                }
                Ok((tid, from, Message::ValueData { fragments, .. })) => {
                    let was_pending = assembler.is_pending(tid, from);
                    let assembled = assembler.on_value_data(tid, from, fragments);
                    if was_pending && !assembler.is_pending(tid, from) {
                        let mut state = self.shared.state.lock().unwrap();
                        state.dht.remove(&(tid, from));
                        self.shared
                            .dht_pending
                            .store(state.dht.len(), Ordering::Release);
                    }
                    for value in assembled {
                        on_value(value);
                    }
                }
                Ok((tid, from, Message::Error { .. })) if lookup.on_error(tid, from) => {
                    let mut state = self.shared.state.lock().unwrap();
                    state.dht.remove(&(tid, from));
                    self.shared
                        .dht_pending
                        .store(state.dht.len(), Ordering::Release);
                }
                _ => {}
            }
        }
        let mut state = self.shared.state.lock().unwrap();
        for key in registered {
            state.dht.remove(&key);
        }
        self.shared
            .dht_pending
            .store(state.dht.len(), Ordering::Release);
        cancelled |= self.is_stopped() || should_stop();
        state.directory.learn(&mut lookup, cancelled, self.now());
        drop(state);
        if lookup.answered().is_empty() && !cancelled {
            // Nothing answered: the kept addresses may be stale, so the next lookup resolves
            // the names again.
            *self.shared.resolved.lock().unwrap() = None;
        }
        lookup
    }

    /// All values stored at `target` in OpenDHT, and the closest writable nodes for a put.
    pub fn get(&self, target: &Id) -> (Vec<StoredValue>, Vec<(SocketAddr, Vec<u8>)>) {
        self.get_until(target, || false)
    }

    /// Like [`Self::get`], stopping early once `should_stop` returns `true`.
    pub fn get_until(
        &self,
        target: &Id,
        should_stop: impl Fn() -> bool,
    ) -> (Vec<StoredValue>, Vec<(SocketAddr, Vec<u8>)>) {
        let id = self.shared.id;
        let mut values: Vec<StoredValue> = Vec::new();
        let mut lookup = self.lookup_until(
            *target,
            self.now() + LOOKUP_DEADLINE,
            |tid| dht::get(tid, &id, target),
            |value| {
                if !values.iter().any(|known| known.id == value.id) {
                    values.push(value);
                }
            },
            should_stop,
        );
        (values, lookup.writable())
    }

    /// Looks up multiple `InfoHash` targets concurrently via [`Self::get_until`], cancelling
    /// remaining lookups once `cancel` becomes `true` or `cancels_others(index, &value)` returns
    /// `true`. Results are returned in the same slot order as `targets`.
    pub(crate) fn get_concurrent<T: Send>(
        &self,
        targets: &[Id],
        cancel: Option<&AtomicBool>,
        parse: impl Fn(usize, &[StoredValue]) -> Option<T> + Sync,
        cancels_others: impl Fn(usize, &T) -> bool + Sync,
    ) -> Vec<Option<T>> {
        if targets.is_empty() {
            return Vec::new();
        }
        let found_stop = AtomicBool::new(false);
        let should_stop = || {
            found_stop.load(Ordering::Acquire)
                || cancel.is_some_and(|flag| flag.load(Ordering::Acquire))
        };
        let run_one = |index: usize, target: Id| -> Option<T> {
            let (values, _) = self.get_until(&target, should_stop);
            let parsed = parse(index, &values);
            if let Some(value) = parsed.as_ref()
                && cancels_others(index, value)
            {
                found_stop.store(true, Ordering::Release);
            }
            parsed
        };
        let mut results: Vec<Option<T>> = (0..targets.len()).map(|_| None).collect();
        thread::scope(|scope| {
            let mut handles = Vec::with_capacity(targets.len().saturating_sub(1));
            let mut fallback = Vec::new();
            for (index, &target) in targets.iter().enumerate().skip(1) {
                let run = &run_one;
                match thread::Builder::new()
                    .name("dht lookup".into())
                    .spawn_scoped(scope, move || run(index, target))
                {
                    Ok(handle) => handles.push((index, handle)),
                    Err(_) => fallback.push(index),
                }
            }
            results[0] = run_one(0, targets[0]);
            for index in fallback {
                if !should_stop() {
                    results[index] = run_one(index, targets[index]);
                }
            }
            for (index, handle) in handles {
                if let Ok(value) = handle.join() {
                    results[index] = value;
                }
            }
        });
        results
    }

    /// Stores `value` under `target` on the closest OpenDHT nodes; returns how many confirmed.
    pub fn put(&self, target: &Id, value: &StoredValue) -> usize {
        if self.is_stopped() {
            return 0;
        }
        let deadline = self.now() + LOOKUP_DEADLINE;
        let id = self.shared.id;
        let get = |tid| dht::get(tid, &id, target);
        let mut lookup = self.lookup_until(*target, deadline, get, |_| {}, || false);
        let mut writable = lookup.writable();
        if lookup.interrupted() {
            // Whoever looks for the value asks the closest nodes, not those that happened to
            // answer once the connection was back.
            let mut again = self.lookup_until(*target, deadline, get, |_| {}, || false);
            let closest = again.writable();
            if !closest.is_empty() {
                writable = closest;
            }
        }
        if self.is_stopped() || writable.is_empty() {
            return 0;
        }
        let (sender, answers) = mpsc::channel::<DhtAnswer>();
        let mut expected: std::collections::HashMap<Tid, SocketAddr> =
            std::collections::HashMap::new();
        let mut registered: Vec<(Tid, SocketAddr)> = Vec::new();
        {
            let mut state = self.shared.state.lock().unwrap();
            for (address, _) in &writable {
                let peer = unmap_ipv4(*address);
                let mut tid = state.next_tid;
                state.next_tid = state.next_tid.wrapping_add(1);
                for _ in 0..64 {
                    if !state.dht.contains_key(&(tid, peer)) {
                        break;
                    }
                    tid = state.next_tid;
                    state.next_tid = state.next_tid.wrapping_add(1);
                }
                state.dht.insert((tid, peer), sender.clone());
                expected.insert(tid, peer);
                registered.push((tid, peer));
            }
            self.shared
                .dht_pending
                .store(state.dht.len(), Ordering::Release);
        }
        for ((address, token), (tid, _)) in writable.iter().zip(&registered) {
            self.send(
                *address,
                &dht::put(*tid, &self.shared.id, target, token, value),
            );
        }
        let deadline = Instant::now() + self.wait(PUT_WAIT);
        let mut confirmed = 0;
        while confirmed < registered.len() && Instant::now() < deadline && !self.is_stopped() {
            match answers.recv_timeout(self.wait(100)) {
                Ok((tid, from, Message::Reply { reply, .. }))
                    if expected.get(&tid) == Some(&from) && reply.value_id == Some(value.id) =>
                {
                    expected.remove(&tid);
                    let mut state = self.shared.state.lock().unwrap();
                    state.dht.remove(&(tid, from));
                    self.shared
                        .dht_pending
                        .store(state.dht.len(), Ordering::Release);
                    confirmed += 1;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let mut state = self.shared.state.lock().unwrap();
        for key in registered {
            state.dht.remove(&key);
        }
        self.shared
            .dht_pending
            .store(state.dht.len(), Ordering::Release);
        confirmed
    }
}

/// Whether a `send_to` error means the target address family or route is unusable right now
/// (`ENETUNREACH`, `EHOSTUNREACH`, `EAFNOSUPPORT`, `EADDRNOTAVAIL`, `ENETDOWN`, `EINVAL`).
fn is_unreachable_send_error(error: &io::Error) -> bool {
    #[cfg(windows)]
    const UNREACHABLE_OS_ERRORS: &[i32] = &[
        10022, // WSAEINVAL
        10047, // WSAEAFNOSUPPORT
        10049, // WSAEADDRNOTAVAIL
        10050, // WSAENETDOWN
        10051, // WSAENETUNREACH
        10065, // WSAEHOSTUNREACH
    ];
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const UNREACHABLE_OS_ERRORS: &[i32] = &[
        22,  // EINVAL
        97,  // EAFNOSUPPORT
        99,  // EADDRNOTAVAIL
        100, // ENETDOWN
        101, // ENETUNREACH
        113, // EHOSTUNREACH
    ];
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    const UNREACHABLE_OS_ERRORS: &[i32] = &[
        22, // EINVAL
        47, // EAFNOSUPPORT
        49, // EADDRNOTAVAIL
        50, // ENETDOWN
        51, // ENETUNREACH
        65, // EHOSTUNREACH
    ];
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos"
    )))]
    const UNREACHABLE_OS_ERRORS: &[i32] = &[];

    matches!(
        error.kind(),
        io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
            | io::ErrorKind::NetworkDown
            | io::ErrorKind::AddrNotAvailable
            | io::ErrorKind::Unsupported
            | io::ErrorKind::InvalidInput
    ) || error
        .raw_os_error()
        .is_some_and(|code| UNREACHABLE_OS_ERRORS.contains(&code))
}

/// Maximum consecutive non-timeout transient receive errors allowed without backing off.
/// Keeps brief per-datagram ICMP/oversize bursts zero-latency while guaranteeing that a
/// persistent interface-down or kernel buffer error can never spin a CPU core at 100%.
const MAX_IMMEDIATE_RECV_ERRORS: u32 = 16;
const TRANSIENT_ERROR_BACKOFF: Duration = Duration::from_millis(20);
const PERSISTENT_ERROR_BACKOFF: Duration = Duration::from_millis(50);

/// Transient per-datagram receive errors that may immediately continue without sleeping up to
/// [`MAX_IMMEDIATE_RECV_ERRORS`] consecutive times: timeouts, interrupts, ICMP
/// unreachable/reset from NAT punches, oversized datagrams (`WSAEMSGSIZE`/`EMSGSIZE`), and
/// transient kernel buffer/route blips. Interface-down errors (`NetworkDown`/`ENETDOWN`/
/// `WSAENETDOWN`) are excluded so a downed interface backs off immediately.
pub(crate) fn is_transient_recv_error(error: &io::Error) -> bool {
    #[cfg(windows)]
    const TRANSIENT_OS_ERRORS: &[i32] = &[
        10040, // WSAEMSGSIZE
        10051, // WSAENETUNREACH
        10052, // WSAENETRESET
        10055, // WSAENOBUFS
        10064, // WSAEHOSTDOWN
        10065, // WSAEHOSTUNREACH
    ];
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const TRANSIENT_OS_ERRORS: &[i32] = &[
        90,  // EMSGSIZE
        101, // ENETUNREACH
        102, // ENETRESET
        105, // ENOBUFS
        112, // EHOSTDOWN
        113, // EHOSTUNREACH
    ];
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
    const TRANSIENT_OS_ERRORS: &[i32] = &[
        40, // EMSGSIZE
        51, // ENETUNREACH
        52, // ENETRESET
        55, // ENOBUFS
        64, // EHOSTDOWN
        65, // EHOSTUNREACH
    ];
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos"
    )))]
    const TRANSIENT_OS_ERRORS: &[i32] = &[];

    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock
            | io::ErrorKind::TimedOut
            | io::ErrorKind::Interrupted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::NetworkUnreachable
            | io::ErrorKind::HostUnreachable
    ) || error
        .raw_os_error()
        .is_some_and(|code| TRANSIENT_OS_ERRORS.contains(&code))
}

/// Returns how long [`receive`] should sleep after a `recv_from` error and updates
/// `consecutive_errors`.
pub(crate) fn recv_error_backoff(
    error: &io::Error,
    consecutive_errors: &mut u32,
) -> Option<Duration> {
    if matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    ) {
        *consecutive_errors = 0;
        return None;
    }
    if is_transient_recv_error(error) {
        *consecutive_errors = consecutive_errors.saturating_add(1);
        if *consecutive_errors >= MAX_IMMEDIATE_RECV_ERRORS {
            return Some(TRANSIENT_ERROR_BACKOFF);
        }
        return None;
    }
    *consecutive_errors = consecutive_errors.saturating_add(1);
    Some(PERSISTENT_ERROR_BACKOFF)
}

/// Where `send_to` sends a datagram for `to`. An IPv6 socket takes an IPv4 destination only
/// in its mapped form (`::ffff:a.b.c.d`): macOS refuses a plain one with EINVAL and Windows
/// with WSAEFAULT, so an IPv6 node would send IPv4 nothing at all.
fn outgoing(socket_ipv6: bool, to: SocketAddr) -> SocketAddr {
    match to {
        SocketAddr::V4(v4) if socket_ipv6 => {
            SocketAddr::V6(SocketAddrV6::new(v4.ip().to_ipv6_mapped(), v4.port(), 0, 0))
        }
        _ => to,
    }
}

/// A sender as the DHT, STUN and the punched paths compare it: an IPv4 peer reached through an
/// IPv6 socket arrives as `::ffff:a.b.c.d` and is named by its IPv4 address. Native IPv6
/// addresses keep their scope ids.
pub(crate) fn unmap_ipv4(address: SocketAddr) -> SocketAddr {
    match address {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::new(IpAddr::V4(v4), v6.port()),
            None => SocketAddr::V6(v6),
        },
        SocketAddr::V4(_) => address,
    }
}

fn receive(shared: Arc<Shared>) {
    #[cfg(windows)]
    raise_thread_priority();
    let mut batch = udp::RecvBatch::new(udp::RECV_BATCH, UDP_BUFFER_SIZE);
    let mut handler: Option<Arc<Handler>> = None;
    let mut version = 0;
    let mut consecutive_errors: u32 = 0;
    // Checked after every poll wake, timeouts included: a replaced handler (and the path it
    // holds) goes within the 250 ms wake, and one set during a wait takes what ended it.
    let mut refresh = |handler: &mut Option<Arc<Handler>>| {
        let current = shared.handler_version.load(Ordering::Acquire);
        if current != version {
            *handler = shared.state.lock().unwrap().handler.clone();
            version = current;
        }
    };
    #[cfg(test)]
    if let Some(net) = &shared.net {
        while !shared.stop.load(Ordering::Acquire) {
            refresh(&mut handler);
            for (from, mut datagram) in net.receive(shared.id) {
                shared.traffic.received(datagram.len());
                dispatch(&shared, handler.as_ref(), &mut datagram, from);
            }
            thread::sleep(Duration::from_millis(1));
        }
        return;
    }
    while !shared.stop.load(Ordering::Acquire) {
        #[cfg(test)]
        shared.receive_polls.fetch_add(1, Ordering::Relaxed);
        match udp::wait_readable(&shared.socket, NODE_POLL_TIMEOUT) {
            Ok(false) => {
                consecutive_errors = 0;
                refresh(&mut handler);
                continue;
            }
            Ok(true) => {}
            Err(error) => {
                refresh(&mut handler);
                if let Some(delay) = recv_error_backoff(&error, &mut consecutive_errors) {
                    thread::sleep(delay);
                }
                continue;
            }
        }
        refresh(&mut handler);
        let count = match batch.recv(&shared.socket) {
            Ok(count) => {
                if count > 0 {
                    consecutive_errors = 0;
                }
                count
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                // A datagram raced another reader or was consumed between poll readiness and
                // the nonblocking drain: never spin or back off, just wait again.
                consecutive_errors = 0;
                continue;
            }
            Err(error) => {
                if let Some(delay) = recv_error_backoff(&error, &mut consecutive_errors) {
                    thread::sleep(delay);
                }
                continue;
            }
        };
        for index in 0..count {
            let from = unmap_ipv4(batch.from(index));
            if crate::overlay::is_virtual(from) {
                continue;
            }
            dispatch(&shared, handler.as_ref(), batch.datagram_mut(index), from);
        }
    }
}

/// Sorts one datagram by its first bytes, for whoever waits for it.
fn dispatch(
    shared: &Shared,
    handler: Option<&Arc<Handler>>,
    datagram: &mut [u8],
    from: SocketAddr,
) {
    if crate::wire::is_wire(datagram) {
        if let Some(handler) = handler {
            handler(datagram, from);
        }
    } else if stun::is_stun(datagram) {
        let Some(transaction) = stun::transaction(datagram) else {
            return;
        };
        let Some(address) = stun::mapped_address(datagram, &transaction) else {
            return;
        };
        let mut state = shared.state.lock().unwrap();
        if let Some(sender) = state.stun.remove(&transaction) {
            state.directory.heard();
            let _ = sender.send((transaction, address));
        }
    } else if dht::is_krpc(datagram) {
        if shared.dht_pending.load(Ordering::Acquire) == 0 {
            return;
        }
        let message = match dht::parse(datagram) {
            Some(
                message @ (Message::Reply { .. }
                | Message::ValueData { .. }
                | Message::Error { .. }),
            ) => message,
            _ => return,
        };
        let tid = match &message {
            Message::Reply { tid, .. }
            | Message::ValueData { tid, .. }
            | Message::Error { tid, .. } => *tid,
            Message::Query => return,
        };
        let mut state = shared.state.lock().unwrap();
        if let Some(sender) = state.dht.get(&(tid, from)).cloned() {
            state.directory.heard();
            let _ = sender.send((tid, from, message));
        }
    }
}

/// The unspecified IPv4 address and any port: where a node binds by default.
pub fn any_ipv4() -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
}

/// The unspecified IPv6 address and any port: where a dual-stack node binds by default,
/// carrying both families on one socket (with an IPv4 fallback where IPv6 is unavailable,
/// at [`Node::bind`]).
pub fn any_dual_stack() -> SocketAddr {
    SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), 0)
}

/// Unix time in seconds.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sockets_get_a_larger_receive_buffer_than_the_default() {
        let plain = UdpSocket::bind("127.0.0.1:0").unwrap();
        let sized = bind_udp("127.0.0.1:0".parse().unwrap()).unwrap();
        let recv_size =
            |socket: &UdpSocket| socket2::SockRef::from(socket).recv_buffer_size().unwrap();
        let send_size =
            |socket: &UdpSocket| socket2::SockRef::from(socket).send_buffer_size().unwrap();
        assert!(
            recv_size(&sized) > recv_size(&plain),
            "{} <= {}",
            recv_size(&sized),
            recv_size(&plain)
        );
        assert!(recv_size(&sized) >= RECEIVE_BUFFER_MIN);
        assert!(
            send_size(&sized) >= send_size(&plain) && send_size(&sized) >= RECEIVE_BUFFER_MIN,
            "SO_SNDBUF {} vs default {}",
            send_size(&sized),
            send_size(&plain)
        );
        #[cfg(windows)]
        assert!(
            send_size(&sized) > send_size(&plain),
            "Windows SO_SNDBUF {} should exceed default {}",
            send_size(&sized),
            send_size(&plain)
        );
    }

    #[test]
    fn media_ends_use_a_smaller_receive_queue_than_the_node() {
        assert_eq!(MEDIA_RECEIVE_BUFFER, 512 << 10);
        // The node socket keeps the 8 MiB target; each media end must not, or a stalled
        // forwarder would bank hundreds of milliseconds of video instead of dropping it.
        #[cfg(windows)]
        {
            let recv_size =
                |socket: &UdpSocket| socket2::SockRef::from(socket).recv_buffer_size().unwrap();
            let node = bind_udp("127.0.0.1:0".parse().unwrap()).unwrap();
            let media = bind_media_udp("127.0.0.1:0".parse().unwrap()).unwrap();
            assert!(
                recv_size(&media) < recv_size(&node),
                "media SO_RCVBUF {} vs node {}",
                recv_size(&media),
                recv_size(&node)
            );
        }
    }

    #[test]
    fn buffer_binary_search_converges_near_cap_in_few_syscalls() {
        for cap in [SEND_BUFFER, 2_500_000, 212_992, RECEIVE_BUFFER_MIN] {
            let mut calls = 0usize;
            let mut granted = 0usize;
            set_buffer_stepped(
                |size| {
                    calls += 1;
                    if size <= cap {
                        granted = size;
                        Ok(())
                    } else {
                        Err(io::Error::from_raw_os_error(12))
                    }
                },
                RECEIVE_BUFFER,
                RECEIVE_BUFFER_MIN,
                RECEIVE_BUFFER_STEP,
            );
            assert!(calls <= 18, "cap {cap}: expected <= 18 calls, got {calls}");
            assert!(
                granted <= cap && cap - granted <= RECEIVE_BUFFER_STEP,
                "cap {cap}: granted {granted} outside 16 KiB tolerance"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn bind_udp_suppresses_windows_udp_connreset_on_unbound_loopback_port() {
        let dead = UdpSocket::bind("127.0.0.1:0").unwrap();
        let dead_addr = dead.local_addr().unwrap();
        drop(dead);

        let sock = bind_udp("127.0.0.1:0".parse().unwrap()).unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        sock.send_to(b"probe", dead_addr).unwrap();
        let mut buf = [0u8; 64];
        let err = sock.recv_from(&mut buf).unwrap_err();
        assert_ne!(
            err.kind(),
            io::ErrorKind::ConnectionReset,
            "SIO_UDP_CONNRESET should suppress WSAECONNRESET: {err:?}"
        );
        assert!(
            matches!(
                err.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ),
            "expected read timeout, got {err:?}"
        );
    }

    /// The bootstrap names resolve once, not for every lookup: again after a long time, or
    /// once a lookup reached no node; a name that resolved to nothing is retried sooner.
    #[test]
    fn bootstrap_names_resolve_once_and_again_after_a_failure_or_a_long_time() {
        let resolutions = |node: &Node| node.shared.resolutions.load(Ordering::Relaxed);
        let dead: SocketAddr = "127.0.0.1:9".parse().unwrap();
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), vec![dead.to_string()]).unwrap();
        assert_eq!(node.bootstrap_at(0), vec![dead]);
        assert_eq!(node.bootstrap_at(1_000), vec![dead]);
        assert_eq!(node.bootstrap_at(BOOTSTRAP_KEPT - 1), vec![dead]);
        assert_eq!(resolutions(&node), 1);
        assert_eq!(node.bootstrap_at(BOOTSTRAP_KEPT), vec![dead]);
        assert_eq!(resolutions(&node), 2);
        // A lookup that reached nobody (nothing listens there) makes the next one resolve again,
        // while one that is served by the kept addresses does not resolve at all.
        let before = resolutions(&node);
        let (values, _) = node.get(&[1; 20]);
        assert!(values.is_empty());
        assert_eq!(resolutions(&node), before);
        node.bootstrap_at(node.now());
        assert_eq!(resolutions(&node), before + 1);
        node.stop();

        // A name that gave nothing is asked again after a short wait, not for every lookup.
        let node = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            vec!["no port in this name".into()],
        )
        .unwrap();
        assert!(node.bootstrap_at(0).is_empty());
        assert!(node.bootstrap_at(BOOTSTRAP_RETRY - 1).is_empty());
        assert_eq!(resolutions(&node), 1);
        assert!(node.bootstrap_at(BOOTSTRAP_RETRY).is_empty());
        assert_eq!(resolutions(&node), 2);
        node.stop();
    }

    /// A STUN server on loopback answers the node's query with the address it saw.
    #[test]
    fn stun_reports_the_address_a_server_sees() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let server_address = server.local_addr().unwrap();
        thread::spawn(move || {
            let mut buffer = [0u8; 512];
            for _ in 0..4 {
                let Ok((length, from)) = server.recv_from(&mut buffer) else {
                    return;
                };
                let transaction: [u8; 12] = buffer[8..20].try_into().unwrap();
                let _ = length;
                let mut reply = vec![0x01, 0x01, 0, 12];
                reply.extend_from_slice(&stun::COOKIE.to_be_bytes());
                reply.extend_from_slice(&transaction);
                reply.extend_from_slice(&[0, 0x20, 0, 8, 0, 1]);
                let SocketAddr::V4(from4) = from else { return };
                reply.extend_from_slice(&(from4.port() ^ 0x2112).to_be_bytes());
                let cookie = stun::COOKIE.to_be_bytes();
                reply.extend(from4.ip().octets().iter().zip(cookie).map(|(a, b)| a ^ b));
                server.send_to(&reply, from).unwrap();
            }
        });
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
        let answers = node.stun(&[server_address.to_string()]);
        assert_eq!(answers, vec![node.local_addr().unwrap()]);
        node.stop();
    }

    /// An unspecified IPv6 bind is dual-stack where the platform allows it: the socket is
    /// IPv6 and its name resolution offers both families. Where IPv6 is unavailable the
    /// bind falls back to IPv4 and this test has nothing dual-stack to check.
    #[test]
    fn unspecified_v6_bind_resolves_both_families_when_dual_stack() {
        let node = Node::bind(any_dual_stack(), Vec::new()).unwrap();
        let local = node.local_addr().unwrap();
        if local.is_ipv6() {
            assert!(
                node.resolve("127.0.0.1:9")
                    .iter()
                    .any(|address| address.is_ipv4()),
                "dual-stack socket resolves IPv4 names: {:?}",
                node.resolve("127.0.0.1:9")
            );
            assert!(
                node.resolve("[::1]:9")
                    .iter()
                    .any(|address| address.is_ipv6()),
                "dual-stack socket resolves IPv6 names: {:?}",
                node.resolve("[::1]:9")
            );
        }
        node.stop();
    }

    /// A STUN server on IPv6 loopback answers a node bound there with the IPv6 address it
    /// saw. Skipped where IPv6 loopback is unavailable.
    #[test]
    fn stun_over_ipv6_reports_the_address_a_server_sees() {
        let Ok(server) = UdpSocket::bind("[::1]:0") else {
            return;
        };
        let server_address = server.local_addr().unwrap();
        thread::spawn(move || {
            let mut buffer = [0u8; 512];
            for _ in 0..4 {
                let Ok((length, from)) = server.recv_from(&mut buffer) else {
                    return;
                };
                let transaction: [u8; 12] = buffer[8..20].try_into().unwrap();
                let _ = length;
                let mut reply = vec![0x01, 0x01, 0, 24];
                reply.extend_from_slice(&stun::COOKIE.to_be_bytes());
                reply.extend_from_slice(&transaction);
                reply.extend_from_slice(&[0, 0x20, 0, 20, 0, 2]);
                let SocketAddr::V6(from6) = from else { return };
                reply.extend_from_slice(&(from6.port() ^ 0x2112).to_be_bytes());
                let mut mask = stun::COOKIE.to_be_bytes().to_vec();
                mask.extend_from_slice(&transaction);
                reply.extend(from6.ip().octets().iter().zip(&mask).map(|(a, b)| a ^ b));
                server.send_to(&reply, from).unwrap();
            }
        });
        let Ok(node) = Node::bind("[::1]:0".parse().unwrap(), Vec::new()) else {
            return;
        };
        let answers = node.stun(&[server_address.to_string()]);
        assert_eq!(answers, vec![node.local_addr().unwrap()]);
        node.stop();
    }

    #[test]
    fn put_exits_promptly_when_node_is_stopped() {
        let target = [3u8; 20];
        let value = StoredValue::from_payload(b"value".to_vec());
        // Pre-stopped node returns immediately without touching the network.
        let stopped = Node::bind(
            "127.0.0.1:0".parse().unwrap(),
            vec!["127.0.0.1:9".to_owned()],
        )
        .unwrap();
        stopped.stop();
        let started = Instant::now();
        assert_eq!(stopped.put(&target, &value), 0);
        assert!(started.elapsed() < Duration::from_millis(500));

        // Stopping during PUT_WAIT exits promptly instead of waiting the full PUT_WAIT.
        let dht = UdpSocket::bind("127.0.0.1:0").unwrap();
        dht.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let dht_addr = dht.local_addr().unwrap();
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), vec![dht_addr.to_string()]).unwrap();
        let stopper = node.clone();
        let server = thread::spawn(move || {
            let mut buf = [0u8; 2048];
            let mut got_put = false;
            for _ in 0..8 {
                let Ok((len, from)) = dht.recv_from(&mut buf) else {
                    break;
                };
                let Some(msg) = crate::msgpack::decode(&buf[..len]) else {
                    continue;
                };
                let Some(tid) = msg.get("t").and_then(crate::msgpack::Value::as_u64) else {
                    continue;
                };
                match msg.get("q").and_then(crate::msgpack::Value::as_str) {
                    Some("get") => {
                        let reply = crate::msgpack::Value::map([
                            ("t", crate::msgpack::Value::Uint(tid)),
                            ("y", crate::msgpack::Value::str("r")),
                            (
                                "r",
                                crate::msgpack::Value::map([
                                    ("id", crate::msgpack::Value::bin([7u8; 20])),
                                    ("token", crate::msgpack::Value::bin(*b"tok")),
                                ]),
                            ),
                        ])
                        .encode();
                        let _ = dht.send_to(&reply, from);
                    }
                    Some("put") => {
                        got_put = true;
                        thread::sleep(Duration::from_millis(50));
                        stopper.stop();
                        break;
                    }
                    _ => {}
                }
            }
            got_put
        });
        let started = Instant::now();
        let confirmed = node.put(&target, &value);
        let elapsed = started.elapsed();
        assert_eq!(confirmed, 0);
        assert!(server.join().unwrap(), "mock DHT node received put");
        assert!(
            elapsed < Duration::from_millis(1_500),
            "put waited {elapsed:?} after stop"
        );
    }

    #[test]
    fn large_wire_datagrams_are_received_without_truncation() {
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
        let target = node.local_addr().unwrap();
        let (tx, rx) = mpsc::channel();
        node.set_handler(Box::new(move |datagram, _from| {
            let _ = tx.send(datagram.to_vec());
        }));
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        for size in [4200usize, 9000usize] {
            let mut packet = vec![0u8; size];
            packet[..3].copy_from_slice(&crate::wire::MAGIC);
            packet[3] = crate::wire::VERSION;
            for (i, b) in packet[4..].iter_mut().enumerate() {
                *b = (i as u8).wrapping_mul(31).wrapping_add(7);
            }
            sender.send_to(&packet, target).unwrap();
            let got = rx
                .recv_timeout(Duration::from_secs(2))
                .expect("large datagram received");
            assert_eq!(got.len(), size);
            assert_eq!(got, packet);
        }
        node.stop();
    }

    #[test]
    fn transient_recv_errors_skip_sleep() {
        #[cfg(windows)]
        let transient_codes = [10040, 10051, 10052, 10055, 10065];
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let transient_codes = [90, 101, 102, 105, 113];
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        let transient_codes = [40, 51, 52, 55, 65];
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "android",
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )))]
        let transient_codes: [i32; 0] = [];

        for code in transient_codes {
            let err = io::Error::from_raw_os_error(code);
            assert!(
                is_transient_recv_error(&err),
                "raw OS error {code} must be classified as transient (no 50 ms sleep)"
            );
        }
        assert!(is_transient_recv_error(&io::Error::from(
            io::ErrorKind::ConnectionReset
        )));
        assert!(is_transient_recv_error(&io::Error::from(
            io::ErrorKind::WouldBlock
        )));
        assert!(!is_transient_recv_error(&io::Error::new(
            io::ErrorKind::PermissionDenied,
            "fatal"
        )));
    }

    #[test]
    fn recv_error_backoff_prevents_spin_on_netdown_and_repeated_enobufs() {
        #[cfg(windows)]
        let (netdown_code, enobufs_code) = (10050, 10055);
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let (netdown_code, enobufs_code) = (100, 105);
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        let (netdown_code, enobufs_code) = (50, 55);
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "android",
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )))]
        let (netdown_code, enobufs_code) = (0, 0);

        // NetworkDown / ENETDOWN must back off immediately from the very first error.
        let mut consecutive = 0;
        let kind_netdown = io::Error::new(io::ErrorKind::NetworkDown, "interface down");
        assert!(!is_transient_recv_error(&kind_netdown));
        assert_eq!(
            recv_error_backoff(&kind_netdown, &mut consecutive),
            Some(PERSISTENT_ERROR_BACKOFF)
        );
        if netdown_code != 0 {
            let mut c = 0;
            let os_netdown = io::Error::from_raw_os_error(netdown_code);
            assert!(!is_transient_recv_error(&os_netdown));
            assert_eq!(
                recv_error_backoff(&os_netdown, &mut c),
                Some(PERSISTENT_ERROR_BACKOFF)
            );
        }

        // Transient errors like ENOBUFS / ConnectionReset skip sleep for brief bursts, then
        // back off once consecutive errors reach MAX_IMMEDIATE_RECV_ERRORS.
        let repeated = if enobufs_code != 0 {
            io::Error::from_raw_os_error(enobufs_code)
        } else {
            io::Error::from(io::ErrorKind::ConnectionReset)
        };
        let mut c = 0;
        for i in 1..MAX_IMMEDIATE_RECV_ERRORS {
            assert_eq!(
                recv_error_backoff(&repeated, &mut c),
                None,
                "burst error #{i} should continue without sleep"
            );
        }
        assert_eq!(
            recv_error_backoff(&repeated, &mut c),
            Some(TRANSIENT_ERROR_BACKOFF),
            "sustained transient errors must back off to avoid 100% CPU spin"
        );
        assert_eq!(
            recv_error_backoff(&repeated, &mut c),
            Some(TRANSIENT_ERROR_BACKOFF)
        );

        // A read timeout resets the consecutive error streak.
        assert_eq!(
            recv_error_backoff(&io::Error::from(io::ErrorKind::TimedOut), &mut c),
            None
        );
        assert_eq!(c, 0);
        assert_eq!(recv_error_backoff(&repeated, &mut c), None);
    }

    #[test]
    fn stop_clears_handler_and_breaks_self_reference() {
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
        let probe = node.alive_probe();
        // Capture a strong clone of `node` inside its own handler: without `clear_handler()` in
        // `Node::stop()`, this would form a permanent `Arc` cycle.
        let captured = node.clone();
        node.set_handler(Box::new(move |_datagram, _from| {
            let _ = captured.now();
        }));
        node.stop();
        drop(node);

        let deadline = Instant::now() + Duration::from_secs(2);
        while probe.is_alive() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !probe.is_alive(),
            "Node::stop() must clear handler so Node::shared drops without an Arc cycle"
        );
    }

    #[test]
    fn unreachable_send_errors_classify_route_and_family_failures() {
        for kind in [
            io::ErrorKind::NetworkUnreachable,
            io::ErrorKind::HostUnreachable,
            io::ErrorKind::NetworkDown,
            io::ErrorKind::AddrNotAvailable,
            io::ErrorKind::Unsupported,
            io::ErrorKind::InvalidInput,
        ] {
            assert!(
                is_unreachable_send_error(&io::Error::from(kind)),
                "{kind:?} must prune unreachable STUN target"
            );
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        for code in [22, 97, 99, 100, 101, 113] {
            assert!(is_unreachable_send_error(&io::Error::from_raw_os_error(
                code
            )));
        }
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        for code in [22, 47, 49, 50, 51, 65] {
            assert!(is_unreachable_send_error(&io::Error::from_raw_os_error(
                code
            )));
        }
        #[cfg(windows)]
        for code in [10022, 10047, 10049, 10050, 10051, 10065] {
            assert!(is_unreachable_send_error(&io::Error::from_raw_os_error(
                code
            )));
        }
        for kind in [
            io::ErrorKind::WouldBlock,
            io::ErrorKind::TimedOut,
            io::ErrorKind::ConnectionReset,
            io::ErrorKind::Interrupted,
            io::ErrorKind::PermissionDenied,
        ] {
            assert!(
                !is_unreachable_send_error(&io::Error::from(kind)),
                "{kind:?} must not be pruned as permanent family unreachability"
            );
        }
    }

    fn spawn_v4_stun_server() -> SocketAddr {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = server.local_addr().unwrap();
        thread::spawn(move || {
            let mut buffer = [0u8; 512];
            for _ in 0..8 {
                let Ok((length, from)) = server.recv_from(&mut buffer) else {
                    return;
                };
                if length < 20 {
                    continue;
                }
                let transaction: [u8; 12] = buffer[8..20].try_into().unwrap();
                let mut reply = vec![0x01, 0x01, 0, 12];
                reply.extend_from_slice(&stun::COOKIE.to_be_bytes());
                reply.extend_from_slice(&transaction);
                reply.extend_from_slice(&[0, 0x20, 0, 8, 0, 1]);
                let ip4 = match from {
                    SocketAddr::V4(v4) => v4,
                    SocketAddr::V6(v6) => {
                        let Some(mapped) = v6.ip().to_ipv4_mapped() else {
                            return;
                        };
                        std::net::SocketAddrV4::new(mapped, v6.port())
                    }
                };
                reply.extend_from_slice(&(ip4.port() ^ 0x2112).to_be_bytes());
                let cookie = stun::COOKIE.to_be_bytes();
                reply.extend(ip4.ip().octets().iter().zip(cookie).map(|(a, b)| a ^ b));
                let _ = server.send_to(&reply, from);
            }
        });
        addr
    }

    #[test]
    fn stun_prunes_unreachable_family_and_caps_blackholed_family_wait() {
        let v4_server = spawn_v4_stun_server();
        let node = Node::bind(any_dual_stack(), Vec::new()).unwrap();
        let local = node.local_addr().unwrap();

        // All unreachable: exits immediately without waiting STUN_WAIT.
        let started = Instant::now();
        let none = node.stun_with(&[v4_server.to_string()], |_, _| {
            Err(io::Error::from(io::ErrorKind::NetworkUnreachable))
        });
        assert!(none.is_empty());
        assert!(
            started.elapsed() < Duration::from_millis(300),
            "all-unreachable stun took {:?}",
            started.elapsed()
        );

        if local.is_ipv6() {
            // Dual-stack socket on IPv4-only network where IPv6 fails with ENETUNREACH:
            // prunes IPv6 immediately and returns as soon as IPv4 answers.
            let v6_dead: SocketAddr = "[::1]:9".parse().unwrap();
            let started = Instant::now();
            let answers = node.stun_with(
                &[v4_server.to_string(), v6_dead.to_string()],
                |to, bytes| {
                    if to.is_ipv6() {
                        Err(io::Error::from(io::ErrorKind::NetworkUnreachable))
                    } else {
                        node.try_send(to, bytes)
                    }
                },
            );
            let elapsed = started.elapsed();
            assert_eq!(answers.len(), 1);
            assert_eq!(answers[0].port(), local.port());
            assert!(
                elapsed < Duration::from_millis(500),
                "ENETUNREACH IPv6 prune waited {elapsed:?}"
            );

            // Dual-stack socket where IPv6 is silently blackholed (no ENETUNREACH):
            // once IPv4 completes, wait is capped to STUN_FAMILY_GRACE instead of 3,000 ms.
            let started = Instant::now();
            let answers = node.stun_with(
                &[v4_server.to_string(), v6_dead.to_string()],
                |to, bytes| {
                    if to.is_ipv6() {
                        Ok(bytes.len())
                    } else {
                        node.try_send(to, bytes)
                    }
                },
            );
            let elapsed = started.elapsed();
            assert_eq!(answers.len(), 1);
            assert_eq!(answers[0].port(), local.port());
            assert!(
                elapsed < Duration::from_millis(1_200),
                "blackholed IPv6 waited {elapsed:?} instead of STUN_FAMILY_GRACE"
            );

            // Dual-stack socket where IPv6 answers slightly after IPv4 (within grace):
            // both families' answers are preserved in server order.
            if let Ok(v6_server) = UdpSocket::bind("[::1]:0") {
                let v6_addr = v6_server.local_addr().unwrap();
                thread::spawn(move || {
                    let mut buffer = [0u8; 512];
                    if let Ok((length, from)) = v6_server.recv_from(&mut buffer)
                        && length >= 20
                    {
                        thread::sleep(Duration::from_millis(80));
                        let transaction: [u8; 12] = buffer[8..20].try_into().unwrap();
                        let mut reply = vec![0x01, 0x01, 0, 24];
                        reply.extend_from_slice(&stun::COOKIE.to_be_bytes());
                        reply.extend_from_slice(&transaction);
                        reply.extend_from_slice(&[0, 0x20, 0, 20, 0, 2]);
                        let SocketAddr::V6(from6) = from else { return };
                        reply.extend_from_slice(&(from6.port() ^ 0x2112).to_be_bytes());
                        let mut mask = stun::COOKIE.to_be_bytes().to_vec();
                        mask.extend_from_slice(&transaction);
                        reply.extend(from6.ip().octets().iter().zip(&mask).map(|(a, b)| a ^ b));
                        let _ = v6_server.send_to(&reply, from);
                    }
                });
                let answers = node.stun(&[v4_server.to_string(), v6_addr.to_string()]);
                assert_eq!(
                    answers.len(),
                    2,
                    "expected both IPv4 and IPv6 answers: {answers:?}"
                );
                assert!(answers[0].is_ipv4());
                assert!(answers[1].is_ipv6());
            }
        }
        node.stop();
    }

    #[test]
    fn dual_stack_node_sends_ipv4_and_unmaps_received_peer_addresses() {
        assert_eq!(
            unmap_ipv4("[::ffff:192.0.2.1]:47989".parse().unwrap()),
            "192.0.2.1:47989".parse().unwrap()
        );
        assert_eq!(
            unmap_ipv4("[::1]:47989".parse().unwrap()),
            "[::1]:47989".parse().unwrap()
        );
        assert_eq!(
            unmap_ipv4("[2001:db8::1]:47989".parse().unwrap()),
            "[2001:db8::1]:47989".parse().unwrap()
        );
        assert_eq!(
            unmap_ipv4("192.0.2.1:47989".parse().unwrap()),
            "192.0.2.1:47989".parse().unwrap()
        );

        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let peer_addr = peer.local_addr().unwrap();

        let node = Node::bind(any_dual_stack(), vec![peer_addr.to_string()]).unwrap();
        let (tx, rx) = mpsc::channel();
        node.set_handler(Box::new(move |datagram, from| {
            let _ = tx.send((datagram.to_vec(), from));
        }));

        // Outbound IPv4 wire packet + inbound reply must work via dual-stack socket and report
        // a canonical `SocketAddr::V4` source.
        let mut wire_ping = vec![0u8; crate::wire::OVERHEAD];
        wire_ping[..3].copy_from_slice(&crate::wire::MAGIC);
        wire_ping[3] = crate::wire::VERSION;
        node.try_send(peer_addr, &wire_ping).unwrap();

        let mut buf = [0u8; 512];
        let (len, seen_from) = peer.recv_from(&mut buf).unwrap();
        assert_eq!(&buf[..len], &wire_ping[..]);
        assert!(seen_from.is_ipv4(), "expected IPv4 source, got {seen_from}");
        peer.send_to(&wire_ping, seen_from).unwrap();

        let (got_bytes, got_from) = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(got_bytes, wire_ping);
        assert_eq!(got_from, peer_addr);

        // IPv4 DHT `get` over a dual-stack socket must also match `candidate.address == from`.
        let dht_peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        dht_peer
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let dht_addr = dht_peer.local_addr().unwrap();
        let dht_node = Node::bind(any_dual_stack(), vec![dht_addr.to_string()]).unwrap();
        let target = [9u8; 20];
        let expected_value = StoredValue::from_payload(b"dual-stack-dht".to_vec());
        let reply_value = expected_value.clone();
        let responder = thread::spawn(move || {
            let mut buf = [0u8; 2048];
            let (len, from) = dht_peer.recv_from(&mut buf).unwrap();
            let msg = crate::msgpack::decode(&buf[..len]).unwrap();
            let tid = msg
                .get("t")
                .and_then(crate::msgpack::Value::as_u64)
                .unwrap();
            let reply = crate::msgpack::Value::map([
                ("t", crate::msgpack::Value::Uint(tid)),
                ("y", crate::msgpack::Value::str("r")),
                (
                    "r",
                    crate::msgpack::Value::map([
                        ("id", crate::msgpack::Value::bin([3u8; 20])),
                        ("token", crate::msgpack::Value::bin(*b"tok")),
                        (
                            "values",
                            crate::msgpack::Value::Array(vec![reply_value.to_msgpack()]),
                        ),
                    ]),
                ),
            ])
            .encode();
            dht_peer.send_to(&reply, from).unwrap();
        });
        let (found_values, writable) = dht_node.get(&target);
        responder.join().unwrap();
        assert_eq!(found_values, vec![expected_value]);
        assert_eq!(writable, vec![(dht_addr, b"tok".to_vec())]);

        dht_node.stop();
        node.stop();
    }

    #[test]
    fn get_concurrent_cancels_slow_sibling_without_clearing_dns_and_reassembles_fragments() {
        let dht_peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        dht_peer
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let dht_addr = dht_peer.local_addr().unwrap();
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), vec![dht_addr.to_string()]).unwrap();
        // Pre-populate DNS resolution cache and verify early cancellation leaves it intact.
        *node.shared.resolved.lock().unwrap() = Some((node.now(), vec![dht_addr]));

        let target_a = [11u8; 20];
        let target_b = [22u8; 20];
        let expected_b = StoredValue::from_payload(vec![0x5b; 320]);
        let encoded_b = expected_b.to_msgpack().encode();

        let responder = thread::spawn(move || {
            let mut buf = [0u8; 2048];
            let mut seen_queries = 0usize;
            while seen_queries < 6 {
                let Ok((len, from)) = dht_peer.recv_from(&mut buf) else {
                    break;
                };
                let Some(msg) = crate::msgpack::decode(&buf[..len]) else {
                    continue;
                };
                let Some(tid) = msg.get("t").and_then(crate::msgpack::Value::as_u64) else {
                    continue;
                };
                let Some(a) = msg.get("a") else {
                    continue;
                };
                let Some(target) = a.get("h").and_then(crate::msgpack::Value::as_bytes) else {
                    continue;
                };
                seen_queries += 1;
                if target == target_b {
                    // Deliver target_b as a fragmented OpenDHT Reply + two ValueData packets.
                    let reply = crate::msgpack::Value::map([
                        ("t", crate::msgpack::Value::Uint(tid)),
                        ("y", crate::msgpack::Value::str("r")),
                        (
                            "r",
                            crate::msgpack::Value::map([
                                ("id", crate::msgpack::Value::bin([4u8; 20])),
                                ("token", crate::msgpack::Value::bin(*b"tok")),
                                (
                                    "values",
                                    crate::msgpack::Value::Array(vec![
                                        crate::msgpack::Value::Uint(encoded_b.len() as u64),
                                    ]),
                                ),
                            ]),
                        ),
                    ])
                    .encode();
                    let mid = encoded_b.len() / 2;
                    let part1 = crate::msgpack::Value::map([
                        ("t", crate::msgpack::Value::Uint(tid)),
                        ("y", crate::msgpack::Value::str("p")),
                        (
                            "p",
                            crate::msgpack::Value::Map(vec![(
                                crate::msgpack::Value::Uint(0),
                                crate::msgpack::Value::map([
                                    ("o", crate::msgpack::Value::Uint(0)),
                                    ("d", crate::msgpack::Value::bin(encoded_b[..mid].to_vec())),
                                ]),
                            )]),
                        ),
                    ])
                    .encode();
                    let part2 = crate::msgpack::Value::map([
                        ("t", crate::msgpack::Value::Uint(tid)),
                        ("y", crate::msgpack::Value::str("p")),
                        (
                            "p",
                            crate::msgpack::Value::Map(vec![(
                                crate::msgpack::Value::Uint(0),
                                crate::msgpack::Value::map([
                                    ("o", crate::msgpack::Value::Uint(mid as u64)),
                                    ("d", crate::msgpack::Value::bin(encoded_b[mid..].to_vec())),
                                ]),
                            )]),
                        ),
                    ])
                    .encode();
                    let _ = dht_peer.send_to(&reply, from);
                    let _ = dht_peer.send_to(&part1, from);
                    let _ = dht_peer.send_to(&part2, from);
                    break;
                }
                // Deliberately drop target A to simulate an unreachable/slow lookup.
            }
        });

        let started = Instant::now();
        let targets = [target_a, target_b];
        let results = node.get_concurrent(
            &targets,
            None,
            |_, values| values.first().cloned(),
            |idx, _| idx == 1,
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(2),
            "get_concurrent waited for cancelled sibling: {elapsed:?}"
        );
        assert!(results[0].is_none());
        assert_eq!(results[1], Some(expected_b));
        assert!(
            node.shared.resolved.lock().unwrap().is_some(),
            "cancelled sibling lookup must not clear cached DNS seeds"
        );
        node.stop();
        responder.join().unwrap();
    }

    #[test]
    fn idle_node_waits_in_poll_without_spinning_on_would_block() {
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
        thread::sleep(Duration::from_millis(50));
        let before = node.shared.receive_polls.load(Ordering::Relaxed);
        thread::sleep(Duration::from_millis(700));
        let polls = node.shared.receive_polls.load(Ordering::Relaxed) - before;
        assert!(polls >= 1, "receive thread did not tick its 250 ms wake");
        assert!(
            polls <= 5,
            "idle node polled {polls} times in 700 ms (WouldBlock spin)"
        );

        // WouldBlock resets a streak of errors and never asks for a backoff sleep.
        let mut consecutive = MAX_IMMEDIATE_RECV_ERRORS;
        assert_eq!(
            recv_error_backoff(
                &io::Error::from(io::ErrorKind::WouldBlock),
                &mut consecutive
            ),
            None
        );
        assert_eq!(consecutive, 0);

        // A handler installed while idle is refreshed on the next wake and sees traffic.
        let (tx, rx) = mpsc::channel();
        node.set_handler(Box::new(move |datagram, _from| {
            let _ = tx.send(datagram.to_vec());
        }));
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut packet = vec![0u8; crate::wire::OVERHEAD];
        packet[..3].copy_from_slice(&crate::wire::MAGIC);
        packet[3] = crate::wire::VERSION;
        sender.send_to(&packet, node.local_addr().unwrap()).unwrap();
        let got = rx
            .recv_timeout(Duration::from_millis(750))
            .expect("handler refreshed and received the datagram");
        assert_eq!(got, packet);
        node.stop();
    }

    #[test]
    fn nonblocking_send_to_unread_peer_is_bounded_and_counts_congestion_drops() {
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
        let _ = socket2::SockRef::from(&node.shared.socket).set_send_buffer_size(4096);
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        let peer_addr = peer.local_addr().unwrap();
        let payload = vec![0x5a; 8192];
        let started = Instant::now();
        for _ in 0..2000 {
            let _ = node.try_send(peer_addr, &payload);
        }
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(2),
            "nonblocking sends to an unread peer stalled for {elapsed:?}"
        );

        // Congestion errors increment the dedicated counter; route errors stay separate.
        let before = node.congestion_drops();
        node.note_send_error(&io::Error::from(io::ErrorKind::WouldBlock));
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let enobufs = 105;
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos"))]
        let enobufs = 55;
        #[cfg(windows)]
        let enobufs = 10055;
        #[cfg(not(any(
            windows,
            target_os = "linux",
            target_os = "android",
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos"
        )))]
        let enobufs = 0;
        if enobufs != 0 {
            node.note_send_error(&io::Error::from_raw_os_error(enobufs));
        }
        let after = node.congestion_drops();
        assert!(
            after >= before + if enobufs != 0 { 2 } else { 1 },
            "congestion drops did not increment: {before} -> {after}"
        );
        node.note_send_error(&io::Error::from(io::ErrorKind::NetworkUnreachable));
        assert_eq!(node.congestion_drops(), after);
        drop(peer);
        node.stop();
    }

    fn wire_datagram(fill: u8) -> Vec<u8> {
        let mut datagram = vec![fill; crate::wire::OVERHEAD];
        datagram[..3].copy_from_slice(&crate::wire::MAGIC);
        datagram[3] = crate::wire::VERSION;
        datagram
    }

    /// A node bound to IPv4 loopback in its IPv6 form (`[::ffff:127.0.0.1]`): an IPv6 socket
    /// that carries IPv4, as [`any_dual_stack`] binds one, without a wildcard listen. None
    /// where the platform will not bind it.
    fn mapped_loopback_node(bootstrap: Vec<String>) -> Option<Node> {
        let node = Node::bind("[::ffff:127.0.0.1]:0".parse().unwrap(), bootstrap).ok()?;
        node.local_addr()
            .is_ok_and(|local| local.is_ipv6())
            .then_some(node)
    }

    #[test]
    fn ipv4_destinations_are_mapped_only_on_an_ipv6_socket_and_unmapped_on_receipt() {
        let v4: SocketAddr = "203.0.113.5:40000".parse().unwrap();
        let mapped: SocketAddr = "[::ffff:203.0.113.5]:40000".parse().unwrap();
        let v6: SocketAddr = "[2001:db8::5]:40000".parse().unwrap();
        let link_local: SocketAddr = "[fe80::5%3]:40000".parse().unwrap();
        assert_eq!(outgoing(true, v4), mapped);
        assert_eq!(outgoing(false, v4), v4);
        assert_eq!(outgoing(true, v6), v6);
        assert_eq!(outgoing(false, v6), v6);
        assert_eq!(outgoing(true, link_local), link_local);
        assert_eq!(unmap_ipv4(mapped), v4);
        assert_eq!(unmap_ipv4(v4), v4);
        assert_eq!(unmap_ipv4(v6), v6);
        assert_eq!(unmap_ipv4(link_local), link_local, "a scope id is kept");
    }

    /// macOS (EINVAL) and Windows (WSAEFAULT) refuse a plain IPv4 destination on an IPv6
    /// socket: the node sends IPv4 peers their mapped address (scalar and batched), and names
    /// a peer that answers from `::ffff:a.b.c.d` by its IPv4 address.
    #[test]
    fn dual_stack_node_reaches_ipv4_peers_and_names_them_by_ipv4() {
        let Some(node) = mapped_loopback_node(Vec::new()) else {
            return;
        };
        assert!(node.shared.ipv6, "a mapped bind is an IPv6 socket");
        assert!(
            !node.shared.dual_stack,
            "a mapped loopback bind is not a wildcard dual-stack socket"
        );
        let (tx, rx) = mpsc::channel();
        node.set_handler(Box::new(move |_datagram, from| {
            let _ = tx.send(from);
        }));
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let peer_address = peer.local_addr().unwrap();
        assert!(peer_address.is_ipv4());

        let first = wire_datagram(1);
        node.send(peer_address, &first);
        let mut buffer = [0u8; 64];
        let (length, _) = peer
            .recv_from(&mut buffer)
            .expect("an IPv4 peer receives what a dual-stack node sends it");
        assert_eq!(&buffer[..length], &first[..]);

        let second = wire_datagram(2);
        let third = wire_datagram(3);
        node.send_batch(peer_address, &[&second, &third]);
        let mut received = Vec::new();
        for _ in 0..2 {
            let (length, _) = peer
                .recv_from(&mut buffer)
                .expect("an IPv4 peer receives every datagram of a batch");
            received.push(buffer[..length].to_vec());
        }
        let mut expected = vec![second.clone(), third.clone()];
        received.sort();
        expected.sort();
        assert_eq!(received, expected);

        let node_port = node.local_addr().unwrap().port();
        let reply = wire_datagram(4);
        peer.send_to(&reply, ("127.0.0.1", node_port)).unwrap();
        let from = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the node receives the IPv4 peer");
        assert_eq!(
            from, peer_address,
            "an IPv4 peer is named by its IPv4 address"
        );
        node.stop();
    }

    /// A put through a dual-stack node to an IPv4 DHT node is confirmed using the bootstrap
    /// name alone: its literal IPv4 address is resolved for the mapped bind, and the answers
    /// count although they arrive from `::ffff:127.0.0.1`.
    #[test]
    fn dual_stack_node_stores_an_item_on_an_ipv4_dht_node() {
        let dht = UdpSocket::bind("127.0.0.1:0").unwrap();
        dht.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let dht_address = dht.local_addr().unwrap();
        let Some(node) = mapped_loopback_node(vec![dht_address.to_string()]) else {
            return;
        };
        assert_eq!(
            node.resolve(&dht_address.to_string()),
            vec![dht_address],
            "an IPv4-mapped IPv6 bind resolves IPv4 bootstrap addresses"
        );
        let value = StoredValue::from_payload(b"value".to_vec());
        let expected_vid = value.id;
        let server = thread::spawn(move || {
            let mut buffer = [0u8; 2048];
            for _ in 0..8 {
                let Ok((length, from)) = dht.recv_from(&mut buffer) else {
                    return false;
                };
                let Some(message) = crate::msgpack::decode(&buffer[..length]) else {
                    continue;
                };
                let Some(tid) = message.get("t").and_then(crate::msgpack::Value::as_u64) else {
                    continue;
                };
                let query = message.get("q").and_then(crate::msgpack::Value::as_str);
                let mut answer = vec![("id", crate::msgpack::Value::bin([7u8; 20]))];
                if query == Some("get") {
                    answer.push(("token", crate::msgpack::Value::bin(*b"tok")));
                } else if query == Some("put") {
                    answer.push(("vid", crate::msgpack::Value::Uint(expected_vid)));
                }
                let reply = crate::msgpack::Value::map([
                    ("t", crate::msgpack::Value::Uint(tid)),
                    ("y", crate::msgpack::Value::str("r")),
                    ("r", crate::msgpack::Value::map(answer)),
                ])
                .encode();
                let _ = dht.send_to(&reply, from);
                if query == Some("put") {
                    return true;
                }
            }
            false
        });
        let target = [3u8; 20];
        let confirmed = node.put(&target, &value);
        assert!(server.join().unwrap(), "the IPv4 DHT node received the put");
        assert_eq!(confirmed, 1, "the IPv4 DHT node's confirmation counts");
        node.stop();
    }

    /// A native IPv6 bind is not dual-stack: it sends and receives IPv6 peers without mapping
    /// and resolves only its own family.
    #[test]
    fn native_ipv6_socket_sends_and_receives_ipv6_without_mapping() {
        let Ok(peer) = UdpSocket::bind("[::1]:0") else {
            return;
        };
        let Ok(node) = Node::bind("[::1]:0".parse().unwrap(), Vec::new()) else {
            return;
        };
        let local = node.local_addr().unwrap();
        assert!(local.is_ipv6());
        assert!(node.shared.ipv6);
        assert!(!node.shared.dual_stack);
        assert!(
            node.resolve("127.0.0.1:9").is_empty(),
            "a non-dual-stack IPv6 socket resolves only IPv6 names"
        );
        let peer_address = peer.local_addr().unwrap();
        assert_eq!(node.resolve(&peer_address.to_string()), vec![peer_address]);

        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let (tx, rx) = mpsc::channel();
        node.set_handler(Box::new(move |_datagram, from| {
            let _ = tx.send(from);
        }));
        let datagram = wire_datagram(5);
        node.send(peer_address, &datagram);
        let mut buffer = [0u8; 64];
        let (length, from) = peer
            .recv_from(&mut buffer)
            .expect("an IPv6 peer receives the datagram");
        assert_eq!(&buffer[..length], &datagram[..]);
        assert_eq!(from, local, "an IPv6 destination is not mapped");
        peer.send_to(&datagram, local).unwrap();
        let seen_from = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the node receives the IPv6 peer");
        assert_eq!(seen_from, peer_address);
        node.stop();
    }

    /// Mapped IPv6 bootstrap literals normalize to IPv4 before filtering and caching on both
    /// mapped IPv6 binds and dual-stack sockets, so DHT replies (which unmap on receipt) match.
    #[test]
    fn resolve_normalizes_mapped_ipv6_literals_on_mapped_and_dual_stack_sockets() {
        let expected: SocketAddr = "203.0.113.5:40000".parse().unwrap();
        if let Some(node) = mapped_loopback_node(Vec::new()) {
            assert_eq!(node.resolve("[::ffff:203.0.113.5]:40000"), vec![expected]);
            node.stop();
        }
        if let Ok(dual) = Node::bind(any_dual_stack(), Vec::new()) {
            assert_eq!(dual.resolve("[::ffff:203.0.113.5]:40000"), vec![expected]);
            dual.stop();
        }
    }

    #[test]
    fn set_handler_after_stop_does_not_leak_node() {
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
        let probe = node.alive_probe();
        node.stop();
        let cycle_clone = node.clone();
        node.set_handler(Box::new(move |_, _| {
            let _ = &cycle_clone;
        }));
        drop(node);
        let deadline = Instant::now() + Duration::from_secs(2);
        while probe.is_alive() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !probe.is_alive(),
            "set_handler after stop() leaked a handler Arc cycle"
        );
    }

    #[test]
    fn unsolicited_dht_packets_skip_parse_and_dht_map_keys_by_tid_and_peer() {
        let node = Node::bind("127.0.0.1:0".parse().unwrap(), Vec::new()).unwrap();
        let target = node.local_addr().unwrap();
        assert_eq!(node.shared.dht_pending.load(Ordering::Acquire), 0);

        // Send an unsolicited KRPC datagram while no DHT queries are pending; verify the node
        // stays healthy and immediately delivers a subsequent wire datagram.
        let (wire_tx, wire_rx) = mpsc::channel();
        node.set_handler(Box::new(move |_, from| {
            let _ = wire_tx.send(from);
        }));
        let peer_a = UdpSocket::bind("127.0.0.1:0").unwrap();
        let peer_b = UdpSocket::bind("127.0.0.1:0").unwrap();
        let unsolicited = crate::msgpack::Value::map([
            ("t", crate::msgpack::Value::Uint(1)),
            ("y", crate::msgpack::Value::str("r")),
            (
                "r",
                crate::msgpack::Value::map([("id", crate::msgpack::Value::bin([1u8; 20]))]),
            ),
        ])
        .encode();
        peer_a.send_to(&unsolicited, target).unwrap();
        peer_a.send_to(&wire_datagram(11), target).unwrap();
        assert_eq!(
            wire_rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            peer_a.local_addr().unwrap()
        );
        assert_eq!(node.shared.dht_pending.load(Ordering::Acquire), 0);

        // Two distinct peers sharing the same TID dispatch independently when pending.
        let (tx_a, rx_a) = mpsc::channel();
        let (tx_b, rx_b) = mpsc::channel();
        let addr_a = peer_a.local_addr().unwrap();
        let addr_b = peer_b.local_addr().unwrap();
        let tid: Tid = 0x1234_5678;
        {
            let mut state = node.shared.state.lock().unwrap();
            state.dht.insert((tid, addr_a), tx_a);
            state.dht.insert((tid, addr_b), tx_b);
            node.shared
                .dht_pending
                .store(state.dht.len(), Ordering::Release);
        }
        let reply = crate::msgpack::Value::map([
            ("t", crate::msgpack::Value::Uint(u64::from(tid))),
            ("y", crate::msgpack::Value::str("r")),
            (
                "r",
                crate::msgpack::Value::map([("id", crate::msgpack::Value::bin([1u8; 20]))]),
            ),
        ])
        .encode();
        peer_a.send_to(&reply, target).unwrap();
        peer_b.send_to(&reply, target).unwrap();
        let (_, from_a, _) = rx_a.recv_timeout(Duration::from_secs(2)).unwrap();
        let (_, from_b, _) = rx_b.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(from_a, addr_a);
        assert_eq!(from_b, addr_b);
        node.stop();
    }
}
