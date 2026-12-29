//! One shared libzt node and an IPv4 UDP endpoint per membership. All socket calls enter libzt's
//! private lwIP stack. No native interface or OS route is installed.

use super::{Config, PacketSocket, Status};
use libloading::Library;
use std::fs;
use std::io::{self, Error, ErrorKind};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

const INET: u8 = 2;
const DGRAM: i32 = 2;
const DONTWAIT: i32 = 8;
const POLLIN: i16 = 1;
const NO_RESULT: i32 = -4;

// ZeroTierSockets.h uses a private BSD ABI on every platform, including
// Windows. zts_addr_get needs the full 28-byte zts_sockaddr_storage. Socket
// operations use just the first 16 bytes (zts_sockaddr_in).
#[derive(Default)]
#[repr(C)]
struct Address {
    len: u8,
    family: u8,
    port: u16,
    ip: u32,
    padding: [u32; 5],
}

impl Address {
    fn new(addr: SocketAddrV4) -> Self {
        Self {
            len: 16,
            family: INET,
            port: addr.port().to_be(),
            ip: u32::from_ne_bytes(addr.ip().octets()),
            ..Self::default()
        }
    }

    fn decode(&self) -> io::Result<SocketAddrV4> {
        if self.family != INET {
            return Err(ErrorKind::InvalidData.into());
        }
        Ok(SocketAddrV4::new(
            self.ip.to_ne_bytes().into(),
            u16::from_be(self.port),
        ))
    }
}

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

// Even GNU and GNU LLVM Windows clients use the MSVC-built DLL. Its
// ZeroTierSockets.h defines ssize_t as int, checked in the SDK patch.
#[cfg(target_os = "windows")]
type SSize = i32;
#[cfg(not(target_os = "windows"))]
type SSize = isize;

macro_rules! api {
    ($($name:ident($($arg:ty),*) -> $ret:ty;)*) => {
        struct Api {
            _library: Library,
            path: PathBuf,
            $($name: unsafe extern "C" fn($($arg),*) -> $ret,)*
        }

        impl Api {
            fn load(path: &Path) -> io::Result<Self> {
                if !path.is_absolute() && !(cfg!(target_os = "android") && path == Path::new("libzt.so")) {
                    return Err(Error::new(ErrorKind::InvalidInput, "Expected an absolute libzt path"));
                }
                // SAFETY: the application supplies the trusted SDK path. The signatures
                // match the pinned C API. The library outlives all of its symbols.
                unsafe {
                    let library = Library::new(path).map_err(Error::other)?;
                    Ok(Self {
                        $($name: *library.get(stringify!($name).as_bytes()).map_err(Error::other)?,)*
                        _library: library,
                        path: path.to_owned(),
                    })
                }
            }
        }
    }
}

api! {
    rubylight_zt_idle() -> i32;
    rubylight_zt_interface(u64) -> i32;
    rubylight_zt_bind(i32, u32) -> i32;
    rubylight_zt_prefix(u64, u32) -> i32;
    zts_id_new(*mut u8, *mut u32) -> i32;
    zts_id_pair_is_valid(*const u8, u32) -> i32;
    zts_init_from_memory(*const u8, u32) -> i32;
    zts_init_allow_net_cache(u32) -> i32;
    zts_init_allow_roots_cache(u32) -> i32;
    zts_init_allow_port_mapping(u32) -> i32;
    zts_init_set_roots(*const u8, u32) -> i32;
    zts_node_start() -> i32;
    zts_node_stop() -> i32;
    zts_node_get_id() -> u64;
    zts_node_is_online() -> i32;
    zts_net_join(u64) -> i32;
    zts_net_leave(u64) -> i32;
    zts_net_get_status(u64) -> i32;
    zts_addr_get(u64, u32, *mut Address) -> i32;
    zts_bsd_socket(i32, i32, i32) -> i32;
    zts_bsd_bind(i32, *const Address, u32) -> i32;
    zts_bsd_getsockname(i32, *mut Address, *mut u32) -> i32;
    zts_bsd_poll(*mut PollFd, u32, i32) -> i32;
    zts_bsd_sendto(i32, *const u8, usize, i32, *const Address, u32) -> SSize;
    zts_bsd_recvfrom(i32, *mut u8, usize, i32, *mut Address, *mut u32) -> SSize;
    zts_bsd_close(i32) -> i32;
}

fn check(operation: &str, code: i32) -> io::Result<i32> {
    if code < 0 {
        return Err(Error::other(format!(
            "ZeroTier {operation} failed ({code})"
        )));
    }
    Ok(code)
}

// libzt owns process-global service state and a persistent lwIP thread. Keep
// its code mapped, and lease the service exclusively until the last socket drops.
pub(super) fn available(path: &Path) -> bool {
    load(path, false).is_ok()
}

pub(super) fn probe(path: &Path) -> bool {
    // Acquiring the idle service calls rubylight_zt_idle without creating a node.
    acquire(path).is_ok()
}

#[cfg(target_os = "windows")]
pub(super) fn check_socket_abi(path: &Path) -> io::Result<()> {
    const SERVICE_ERROR: SSize = -2;
    let api = acquire(path)?;
    let mut address = Address::new(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1234));
    let mut len = 16;
    let mut buf = [0; 1];
    // SAFETY: the exclusive lease guarantees that the service is idle. Both
    // calls must return ZTS_ERR_SERVICE before reaching lwIP. Buffers are live.
    let (sent, received) = unsafe {
        (
            (api.zts_bsd_sendto)(-1, buf.as_ptr(), 1, DONTWAIT, &address, len),
            (api.zts_bsd_recvfrom)(-1, buf.as_mut_ptr(), 1, DONTWAIT, &mut address, &mut len),
        )
    };
    if (sent, received) != (SERVICE_ERROR, SERVICE_ERROR) {
        return Err(Error::other("Unexpected ZeroTier socket ABI"));
    }
    Ok(())
}

fn acquire(path: &Path) -> io::Result<Arc<Api>> {
    load(path, true)
}

static SDK: Mutex<Option<Arc<Api>>> = Mutex::new(None);

fn load(path: &Path, exclusive: bool) -> io::Result<Arc<Api>> {
    let mut slot = SDK.lock().unwrap();
    let api = match slot.as_ref() {
        Some(api) if api.path == path => api,
        Some(_) => return Err(Error::other("Restart before switching ZeroTier libraries")),
        None => slot.insert(Arc::new(Api::load(path)?)),
    };
    if !exclusive {
        return Ok(api.clone());
    }
    if Arc::strong_count(api) != 1 {
        return Err(Error::other("ZeroTier is already running"));
    }
    // SAFETY: the pinned helper reads the service pointer under libzt's lock.
    if unsafe { (api.rubylight_zt_idle)() } == 0 {
        return Err(Error::other("ZeroTier is still stopping"));
    }
    Ok(api.clone())
}

// One libzt service and one local node identity. Keep a copy with each
// membership so removing the original does not revoke a sibling or strand
// the key after the last removal. The SDK never owns a profile directory.
static SERVICE: Mutex<Weak<Service>> = Mutex::new(Weak::new());

struct Service {
    api: Arc<Api>,
    key: [u8; 384],
    planet: Vec<u8>,
    _lease: fs::File,
}

struct Node {
    service: Arc<Service>,
    joined: Option<u64>,
}

impl std::ops::Deref for Node {
    type Target = Service;
    fn deref(&self) -> &Service {
        &self.service
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        if let Some(network) = self.joined {
            // SAFETY: this membership's socket has closed. Siblings retain the service.
            unsafe {
                (self.api.zts_net_leave)(network);
            }
        }
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        // SAFETY: the last membership owns the SDK lease until asynchronous
        // shutdown completes. A cancellation can precede worker startup.
        unsafe {
            let mut stopping = false;
            while (self.api.rubylight_zt_idle)() == 0 {
                if !stopping {
                    stopping = (self.api.zts_node_stop)() == 0;
                }
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

fn saved_key(state: &Path) -> io::Result<Option<Vec<u8>>> {
    let path = state.join("identity.secret");
    match path.symlink_metadata() {
        Ok(meta) if meta.is_file() && meta.len() < 384 => {}
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        _ => return Err(ErrorKind::InvalidData.into()),
    }
    let bytes = fs::read(path)?;
    if bytes.len() >= 384 || bytes.contains(&0) {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

fn provision(config: &Config, planet: Vec<u8>) -> io::Result<Arc<Service>> {
    let mut slot = SERVICE.lock().unwrap();
    let saved = saved_key(&config.state)?;
    let service = if let Some(service) = slot.upgrade() {
        if service.planet != planet || service.api.path != config.library {
            return Err(ErrorKind::InvalidInput.into());
        }
        service
    } else {
        let root = config
            .state
            .parent()
            .and_then(Path::parent)
            .ok_or(ErrorKind::InvalidInput)?;
        let lease = super::lifecycle::lease(root, "zerotier").map_err(Error::other)?;
        let api = acquire(&config.library)?;
        let mut existing = saved.clone();
        if existing.is_none() {
            for p in super::profiles() {
                if p.provider == "zerotier"
                    && p.ready
                    && p.check_lease().is_ok()
                    && !p.removing.load(Ordering::Acquire)
                    && let Some(bytes) = saved_key(&p.config.state)?
                {
                    existing = Some(bytes);
                    break;
                }
            }
        }
        let mut key = [0; 384];
        if let Some(existing) = existing {
            key[..existing.len()].copy_from_slice(&existing);
        } else {
            let mut size = key.len() as u32;
            // SAFETY: libzt requires a writable ZT_IDENTITY_STRING_BUFFER_LENGTH.
            check("identity", unsafe {
                (api.zts_id_new)(key.as_mut_ptr(), &mut size)
            })?;
        }
        // SAFETY: the validated buffer has the fixed SDK size and a NUL terminator.
        if key[383] != 0 || unsafe { (api.zts_id_pair_is_valid)(key.as_ptr(), 384) } != 1 {
            return Err(ErrorKind::InvalidData.into());
        }
        // SAFETY: the SDK copies the key and roots. No cached joins or OS port mapping.
        unsafe {
            check("identity", (api.zts_init_from_memory)(key.as_ptr(), 384))?;
            check("membership cache", (api.zts_init_allow_net_cache)(0))?;
            check("port mapping", (api.zts_init_allow_port_mapping)(0))?;
            #[cfg(all(test, target_os = "windows"))]
            offline::disable_tcp_relay(&api)?;
            if !planet.is_empty() {
                check("roots cache", (api.zts_init_allow_roots_cache)(0))?;
                check(
                    "planet",
                    (api.zts_init_set_roots)(planet.as_ptr(), planet.len() as u32),
                )?;
            }
            check("start", (api.zts_node_start)())?;
        }
        let service = Arc::new(Service {
            api,
            key,
            planet,
            _lease: lease,
        });
        *slot = Arc::downgrade(&service);
        service
    };
    let key = service.key.split(|b| *b == 0).next().unwrap();
    if let Some(existing) = saved {
        if existing != key {
            return Err(ErrorKind::InvalidData.into());
        }
    } else {
        super::publish_new(
            &config.state,
            &config.state.join("identity.secret"),
            |file| file.write_all(key),
        )?;
    }
    Ok(service)
}

pub(super) fn network_id(value: &str) -> io::Result<u64> {
    if value.len() == 16 && value.bytes().all(|c| c.is_ascii_hexdigit()) {
        let id = u64::from_str_radix(value, 16).unwrap();
        if id != 0 && id >> 56 != 0xff {
            return Ok(id);
        }
    }
    Err(Error::new(
        ErrorKind::InvalidInput,
        "Expected a managed ZeroTier network ID",
    ))
}

fn start(config: &Config) -> io::Result<(Node, u64)> {
    if config.stop.load(Ordering::Acquire) {
        return Err(ErrorKind::Interrupted.into());
    }
    let mut planet = Vec::new();
    if let Some(path) = &config.planet {
        std::fs::File::open(path)?
            .take(4097)
            .read_to_end(&mut planet)?;
        if !(1..=4096).contains(&planet.len()) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "Invalid ZeroTier planet size",
            ));
        }
    }
    let node = Node {
        service: provision(config, planet)?,
        joined: None,
    };
    let api = &node.api;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if config.stop.load(Ordering::Acquire) {
            return Err(ErrorKind::Interrupted.into());
        }
        // Wait for the worker to construct its node before joining.
        // SAFETY: this getter checks service and node presence under lock.
        let id = unsafe { (api.zts_node_get_id)() };
        if (1..=0xff_ffff_ffff).contains(&id) {
            return Ok((node, id));
        }
        // SAFETY: this helper takes the SDK service lock. A null service
        // here means the worker failed before provisioning its identity.
        if unsafe { (api.rubylight_zt_idle)() } != 0 {
            return Err(Error::other("ZeroTier failed to initialize its node"));
        }
        if Instant::now() >= deadline {
            return Err(Error::new(
                ErrorKind::TimedOut,
                "ZeroTier node failed to start",
            ));
        }
        thread::sleep(Duration::from_millis(25));
    }
}

pub(super) fn open(config: &Config, report: &dyn Fn(Status)) -> io::Result<Arc<dyn PacketSocket>> {
    let network = network_id(&config.network)?;
    let (mut node, id) = start(config)?;
    if config.stop.load(Ordering::Acquire) {
        return Err(ErrorKind::Interrupted.into());
    }
    node.join(network)?;
    report(Status::Approve(format!("{id:010x}")));
    while !config.stop.load(Ordering::Acquire) {
        if let Some(assignment) = node.assignment()? {
            // SAFETY: query this active membership under the SDK core lock.
            let index = check("interface", unsafe {
                (node.api.rubylight_zt_interface)(network)
            })?;
            return Socket::bind(
                node,
                assignment,
                config.port,
                config.accept_routes.clone(),
                Some(index as u32),
            );
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(ErrorKind::Interrupted.into())
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Assignment {
    ip: Ipv4Addr,
    prefix: u16,
}

impl Node {
    fn join(&mut self, network: u64) -> io::Result<()> {
        // SAFETY: start returned an initialized node with an exclusive service lease.
        check("join", unsafe { (self.api.zts_net_join)(network) })?;
        self.joined = Some(network);
        Ok(())
    }

    // Read the SDK's local configuration once. No connection attempt, wait
    // for controller replies, or lock on the media socket is needed here.
    fn assignment(&self) -> io::Result<Option<Assignment>> {
        let Some(network) = self.joined else {
            return Ok(None);
        };
        let api = &self.api;
        // SAFETY: this node owns the service lease. zts_addr_get writes to
        // a caller-owned, aligned zts_sockaddr_storage for the joined network.
        unsafe {
            read_assignment(
                (api.zts_net_get_status)(network),
                (api.zts_node_is_online)(),
                |addr| (api.zts_addr_get)(network, INET.into(), addr),
            )
        }
    }
}

fn read_assignment(
    status: i32,
    online: i32,
    query: impl FnOnce(&mut Address) -> i32,
) -> io::Result<Option<Assignment>> {
    match status {
        NO_RESULT | 0 | 2 => return Ok(None), // pending or awaiting authorization
        1 if online != 1 => return Ok(None),
        1 => {}
        3 => {
            return Err(Error::new(
                ErrorKind::NotFound,
                "ZeroTier network not found",
            ));
        }
        4 => return Err(Error::other("ZeroTier virtual port error")),
        5 => return Err(Error::other("ZeroTier SDK update required")),
        _ => {
            return Err(Error::other(format!(
                "ZeroTier membership failed ({status})"
            )));
        }
    }
    let mut address = Address::default();
    let result = query(&mut address);
    if result == NO_RESULT {
        return Ok(None);
    }
    check("IPv4 address", result)?;
    let assigned = address.decode()?;
    // libzt stores the assignment prefix length in the port field.
    let prefix = assigned.port();
    let ip = *assigned.ip();
    if !(1..=32).contains(&prefix) || ip.is_unspecified() {
        return Err(Error::other("Invalid ZeroTier IPv4 assignment"));
    }
    Ok(Some(Assignment { ip, prefix }))
}

impl Assignment {
    fn still_valid(self, current: io::Result<Option<Self>>) -> bool {
        current.is_ok_and(|value| value == Some(self))
    }
}

struct Socket {
    node: Node,
    fd: i32,
    local: SocketAddrV4,
    assignment: Assignment,
    accept_routes: Arc<AtomicBool>,
    // libzt builds lwIP without LWIP_NETCONN_FULLDUPLEX. Serialize operations
    // on the netconn, leaving its independently synchronized poll outside.
    io: Mutex<()>,
}

impl Socket {
    fn bind(
        node: Node,
        assignment: Assignment,
        port: u16,
        accept_routes: Arc<AtomicBool>,
        interface: Option<u32>,
    ) -> io::Result<Arc<dyn PacketSocket>> {
        let local = SocketAddrV4::new(assignment.ip, port);
        // SAFETY: use only the SDK's IPv4 ABI. Socket owns the descriptor
        // immediately, including when bind or getsockname fails.
        unsafe {
            let fd = check("socket", (node.api.zts_bsd_socket)(INET.into(), DGRAM, 0))?;
            let mut socket = Self {
                node,
                fd,
                local,
                assignment,
                accept_routes,
                io: Mutex::new(()),
            };
            let api = &socket.node.api;
            if let Some(index) = interface {
                check("bind interface", (api.rubylight_zt_bind)(fd, index))?;
            }
            let mut address = Address::new(local);
            check("bind", (api.zts_bsd_bind)(fd, &address, 16))?;
            let mut len = 16;
            check(
                "getsockname",
                (api.zts_bsd_getsockname)(fd, &mut address, &mut len),
            )?;
            socket.local = address.decode()?;
            if socket.local.ip() != local.ip() || socket.local.port() == 0 {
                return Err(Error::other("ZeroTier failed to bind assigned address"));
            }
            Ok(Arc::new(socket))
        }
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        // SAFETY: this descriptor is closed exactly once before node shutdown.
        unsafe { (self.node.api.zts_bsd_close)(self.fd) };
    }
}

impl Socket {
    fn allowed(&self, remote: Ipv4Addr) -> bool {
        allowed(
            self.assignment,
            remote,
            self.accept_routes.load(Ordering::Acquire),
            || {
                // SAFETY: query this membership only, under the SDK core lock.
                unsafe {
                    (self.node.api.rubylight_zt_prefix)(
                        self.node.joined.unwrap(),
                        u32::from_ne_bytes(remote.octets()),
                    )
                }
            },
        )
    }
}

fn allowed(
    local: Assignment,
    remote: Ipv4Addr,
    routes: bool,
    advertised: impl FnOnce() -> i32,
) -> bool {
    if remote.is_unspecified()
        || remote.is_multicast()
        || remote.is_broadcast()
        || remote.is_loopback()
    {
        return false;
    }
    let mask = u32::MAX << (32 - local.prefix);
    (u32::from(local.ip) ^ u32::from(remote)) & mask == 0
        || (routes && (1..=32).contains(&advertised()))
}

impl PacketSocket for Socket {
    fn healthy(&self) -> bool {
        self.assignment.still_valid(self.node.assignment())
    }

    // A managed IPv4 address does not identify a ZeroTier node or its active
    // physical paths. Keep PacketSocket's "unknown" path for this provider.
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local.into())
    }

    fn send_to(&self, data: &[u8], to: SocketAddr) -> io::Result<usize> {
        let SocketAddr::V4(to) = to else {
            return Err(ErrorKind::InvalidInput.into());
        };
        if !self.allowed(*to.ip()) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let _io = self.io.lock().unwrap();
        // SAFETY: data and destination remain live for this synchronous UDP send.
        let n = unsafe {
            (self.node.api.zts_bsd_sendto)(
                self.fd,
                data.as_ptr(),
                data.len(),
                DONTWAIT,
                &Address::new(to),
                16,
            )
        };
        usize::try_from(n).map_err(|_| Error::other(format!("ZeroTier send failed ({n})")))
    }

    fn recv_from(&self, data: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        let api = &self.node.api;
        let mut poll = PollFd {
            fd: self.fd,
            events: POLLIN,
            revents: 0,
        };
        // SAFETY: poll references a single live descriptor. recvfrom gets only
        // the writable lengths of the supplied buffers and cannot retain them.
        let mut address = Address::default();
        let mut len = 16;
        let n = unsafe {
            if check("poll", (api.zts_bsd_poll)(&mut poll, 1, 200))? == 0 {
                return Err(ErrorKind::TimedOut.into());
            }
            let _io = self.io.lock().unwrap();
            (api.zts_bsd_recvfrom)(
                self.fd,
                data.as_mut_ptr(),
                data.len(),
                DONTWAIT,
                &mut address,
                &mut len,
            )
        };
        let n = usize::try_from(n)
            .map_err(|_| Error::other(format!("ZeroTier receive failed ({n})")))?;
        let from = address.decode()?;
        if !self.allowed(*from.ip()) || n > data.len() {
            return Err(ErrorKind::WouldBlock.into());
        }
        Ok((n, from.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn managed_network_ids_only() {
        assert_eq!(network_id("112233445566aAbB").unwrap(), 0x112233445566aabb);
        for id in [
            "",
            "+123456789012345",
            "0000000000000000",
            "ff00000000000000",
            "not a network id",
        ] {
            assert!(network_id(id).is_err());
        }
    }

    #[test]
    fn membership_loss_rejects_cached_addresses() {
        let assigned = Assignment {
            ip: Ipv4Addr::new(192, 0, 2, 1),
            prefix: 24,
        };
        for (status, online) in [
            (2, 1),
            (0, 1),
            (NO_RESULT, 1),
            (-2, 0),
            (1, 0),
            (3, 1),
            (4, 1),
            (5, 1),
        ] {
            let current =
                read_assignment(status, online, |_| panic!("must not use a stale address"));
            assert!(!assigned.still_valid(current));
        }
        for error in [NO_RESULT, -2] {
            assert!(!assigned.still_valid(read_assignment(1, 1, |_| error)));
        }
    }

    #[test]
    fn changed_address_or_prefix_requires_a_new_socket() {
        let assigned = Assignment {
            ip: Ipv4Addr::new(192, 0, 2, 1),
            prefix: 24,
        };
        let refresh = |ip, prefix| {
            read_assignment(1, 1, |addr| {
                *addr = Address::new(SocketAddrV4::new(ip, prefix));
                0
            })
        };
        assert!(assigned.still_valid(refresh(assigned.ip, 24)));
        assert!(!assigned.still_valid(refresh(Ipv4Addr::new(192, 0, 2, 2), 24)));
        assert!(!assigned.still_valid(refresh(assigned.ip, 25)));
        assert!(!assigned.still_valid(refresh(assigned.ip, 0)));
        assert!(!assigned.still_valid(refresh(Ipv4Addr::UNSPECIFIED, 24)));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_socket_results_are_signed_ints() {
        // The DLL returns a C int even for GNU and GNU LLVM callers.
        let results: [SSize; 3] = [-1_i32, 0, 42];
        assert!(usize::try_from(results[0]).is_err());
        assert_eq!(usize::try_from(results[1]), Ok(0));
        assert_eq!(usize::try_from(results[2]), Ok(42));
    }

    #[test]
    fn libzt_abi_and_route_boundaries() {
        let local = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 0x1234);
        let addr = Address::new(local);
        assert_eq!(size_of::<Address>(), 28);
        assert_eq!(size_of::<PollFd>(), 8);
        assert_eq!(addr.ip.to_ne_bytes(), [192, 0, 2, 1]);
        assert_eq!(addr.port.to_ne_bytes(), [0x12, 0x34]);
        assert_eq!(addr.decode().unwrap(), local);
        let a = Assignment {
            ip: *local.ip(),
            prefix: 25,
        };
        let b = Assignment {
            ip: Ipv4Addr::new(198, 51, 100, 1),
            prefix: 24,
        };
        let subnet = Ipv4Addr::new(203, 0, 113, 7);
        assert!(allowed(
            a,
            Ipv4Addr::new(192, 0, 2, 126),
            false,
            || unreachable!()
        ));
        assert!(!allowed(
            a,
            Ipv4Addr::new(192, 0, 2, 128),
            false,
            || unreachable!()
        ));
        assert!(allowed(a, subnet, true, || 24));
        assert!(!allowed(b, subnet, false, || 24));
        for prefix in [-1, 0, 33, 128] {
            assert!(!allowed(a, subnet, true, || prefix));
        }
        assert!(!allowed(a, Ipv4Addr::BROADCAST, true, || 24));
        assert!(!allowed(a, Ipv4Addr::UNSPECIFIED, true, || 24));
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "windows")))]
#[path = "../../libzt/offline.rs"]
mod offline;
