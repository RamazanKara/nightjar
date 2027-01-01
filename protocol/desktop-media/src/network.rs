//! Per-host route, link medium, speed, and VPN heuristics for stream network classification.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

pub use crate::network_types::{UnmeteredPath, Fallback, Kind, Medium, Network, Pace, Toward, SSID_SUPPORTED};

/// The interface the system routes traffic for `host` over, not the one with the internet
/// connection: a PC on the same Ethernet segment is wired even when Wi-Fi is the default route.
/// Blocks on name lookup. Errs with why the caller must fall back to the internet connection.
pub fn toward(host: &str) -> Result<Toward, Fallback> {
    route(host).toward
}

pub use nightjar_core::route::has_route;

/// A positive OS report for this specific connection, checked on the idle worker.
pub(crate) fn still_unmetered(network: &Network) -> bool {
    network.unmetered_path.is_some() && read().is_ok_and(|now| {
        !now.data_saver && !now.metered && !now.cellular && now.unmetered_path == network.unmetered_path
    })
}

/// The route to one host, from one lookup: [`toward`]'s answer, and whether its interface is a
/// VPN ([`vpn_of_if_row`], [`vpn_of_sysfs`]). False when the route could not be read.
pub struct Route {
    pub adapter: String,
    pub toward: Result<Toward, Fallback>,
    pub vpn: bool,
}

/// Blocks on name lookup, as [`toward`] does.
pub fn route(host: &str) -> Route {
    let Some(addr) = (host, 0).to_socket_addrs().ok().and_then(|mut found| found.next()) else {
        return Route { adapter: String::new(), toward: Err(Fallback::Resolve), vpn: false };
    };
    match interface_toward(addr) {
        Some(interface) => Route {
            adapter: interface.adapter,
            toward: Toward::of(interface.medium, interface.link_mbps).ok_or(Fallback::NotTelling),
            vpn: interface.vpn,
        },
        None => Route { adapter: String::new(), toward: Err(Fallback::Route), vpn: false },
    }
}

/// What one lookup of the interface toward a host found.
struct Interface {
    adapter: String,
    medium: Medium,
    link_mbps: u32,
    vpn: bool,
}

/// Windows interface types (IANA ifType): IEEE 802.11 and the two WWAN types are wireless;
/// Ethernet in its several spellings is wired. Virtual adapters (TAP-Windows, ZeroTier, Hamachi)
/// also report Ethernet with made-up speeds, so only a hardware interface counts.
#[cfg_attr(not(windows), allow(dead_code))]
fn medium_of_if_type(if_type: u32, hardware: bool) -> Medium {
    if !hardware { return Medium::Other; }
    match if_type {
        71 | 243 | 244 => Medium::Wireless,
        6 | 26 | 62 | 69 | 117 => Medium::Wired,
        _ => Medium::Other,
    }
}

/// Linux: a `wireless` directory or a wlan/wwan `DEVTYPE` in sysfs is wireless, an Ethernet-type
/// (ARPHRD_ETHER, 1) interface without them is wired. Interfaces without a `device` link (tap,
/// zerotier, dummy) are virtual, with a made-up speed, and say nothing.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn medium_of_sysfs(has_device: bool, has_wireless_dir: bool, devtype: Option<&str>, arphrd: Option<u32>) -> Medium {
    if !has_device {
        Medium::Other
    } else if has_wireless_dir || matches!(devtype, Some("wlan" | "wwan")) {
        Medium::Wireless
    } else if arphrd == Some(1) && !matches!(devtype, Some("bridge" | "vlan" | "veth")) {
        Medium::Wired
    } else {
        Medium::Other
    }
}

/// Moonlight's VPN heuristics for the interface toward the PC (moonlight-qt's
/// `NvComputer::getActiveAddressReachability`, as Moonlight V+ PC keeps them): a virtual, tunnel
/// or PPP interface, an MTU under 1500, an OpenVPN TAP address (00:FF:...), a ZeroTier adapter or
/// "VPN" in the name. A route over one streams as remote with 1024 byte packets, as Android does
/// for a VPN network: a WireGuard or Tailscale tunnel (MTU 1420 or 1280) would fragment every
/// 1392 byte packet. Unlike Moonlight's, the MTU rule leaves Ethernet and Wi-Fi out: a PPPoE
/// LAN (MTU 1492) is still local, and its packets fit.
///
/// Windows: `if_type` is the IANA ifType, 53 (IF_TYPE_PROP_VIRTUAL: WireGuardNT, Wintun-based
/// VPNs such as Tailscale, OpenVPN's tap-windows6), 131 (IF_TYPE_TUNNEL) or 23 (IF_TYPE_PPP);
/// `alias` is the name the user sees.
#[cfg_attr(not(windows), allow(dead_code))]
fn vpn_of_if_row(if_type: u32, mtu: u32, mac: &[u8], alias: &str) -> bool {
    matches!(if_type, 23 | 53 | 131)
        || (!matches!(if_type, 6 | 71) && mtu != 0 && mtu < 1500)
        || mac.starts_with(&[0x00, 0xFF])
        || alias.starts_with("ZeroTier")
        || alias.contains("VPN")
}

/// Linux, the same heuristics from sysfs: `arphrd` 65534 (ARPHRD_NONE: tun, WireGuard), 512
/// (PPP) or a tunnel type (768 IPIP, 769 IP6 tunnel, 776 SIT, 778 GRE); IFF_POINTOPOINT (0x10)
/// in `flags`, which catches OpenVPN; `mac` as sysfs writes it (`00:ff:...`). The MTU rule skips
/// ARPHRD_ETHER (1), which is Ethernet and Wi-Fi.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn vpn_of_sysfs(arphrd: Option<u32>, mtu: Option<u32>, flags: Option<u32>, mac: Option<&str>, name: &str) -> bool {
    matches!(arphrd, Some(512 | 768 | 769 | 776 | 778 | 65534))
        || (arphrd != Some(1) && mtu.is_some_and(|mtu| mtu != 0 && mtu < 1500))
        || flags.is_some_and(|flags| flags & 0x10 != 0)
        || mac.is_some_and(|mac| mac.to_ascii_lowercase().starts_with("00:ff"))
        || name.contains("VPN")
}

/// The interface name from one line of `ip -o route get`: `... dev eth0 src ...`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_route_dev(output: &str) -> Option<&str> {
    let mut words = output.split_whitespace();
    words.find(|word| *word == "dev")?;
    words.next().filter(|name| {
        (1..=15).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    })
}

#[cfg(windows)]
fn interface_toward(addr: SocketAddr) -> Option<Interface> {
    use windows::Win32::NetworkManagement::IpHelper::{GetBestInterfaceEx, GetIfEntry2, MIB_IF_ROW2};
    use windows::Win32::Networking::WinSock::{AF_INET, AF_INET6, SOCKADDR, SOCKADDR_IN, SOCKADDR_IN6};
    let mut index = 0u32;
    // SAFETY: `SOCKADDR_IN`/`SOCKADDR_IN6` are POD structs zero-initialized before populating
    // family and address fields; `GetBestInterfaceEx` inspects `sa_family` and writes `&mut index`.
    let status = unsafe {
        match addr {
            SocketAddr::V4(v4) => {
                let mut address: SOCKADDR_IN = std::mem::zeroed();
                address.sin_family = AF_INET;
                address.sin_addr.S_un.S_addr = u32::from_ne_bytes(v4.ip().octets());
                GetBestInterfaceEx(&address as *const SOCKADDR_IN as *const SOCKADDR, &mut index)
            }
            SocketAddr::V6(v6) => {
                let mut address: SOCKADDR_IN6 = std::mem::zeroed();
                address.sin6_family = AF_INET6;
                address.sin6_addr.u.Byte = v6.ip().octets();
                address.Anonymous.sin6_scope_id = v6.scope_id();
                GetBestInterfaceEx(&address as *const SOCKADDR_IN6 as *const SOCKADDR, &mut index)
            }
        }
    };
    if status != 0 { return None; }
    // SAFETY: `MIB_IF_ROW2` is a plain-old-data Win32 struct where all-zeros is valid.
    let mut row: MIB_IF_ROW2 = unsafe { std::mem::zeroed() };
    row.InterfaceIndex = index;
    // SAFETY: `row` is initialized with `InterfaceIndex` for `GetIfEntry2` to populate.
    if unsafe { GetIfEntry2(&mut row) }.0 != 0 { return None; }
    // All ones means the adapter does not report a speed.
    let mbps = if row.ReceiveLinkSpeed == u64::MAX { 0 } else { (row.ReceiveLinkSpeed / 1_000_000).min(u32::MAX as u64) as u32 };
    // Bit 0 of InterfaceAndOperStatusFlags is HardwareInterface.
    let hardware = row.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
    let mac = &row.PhysicalAddress[..(row.PhysicalAddressLength as usize).min(row.PhysicalAddress.len())];
    let alias_len = row.Alias.iter().position(|c| *c == 0).unwrap_or(row.Alias.len());
    let alias = String::from_utf16_lossy(&row.Alias[..alias_len]);
    Some(Interface {
        adapter: format!("{:?}", row.InterfaceGuid),
        medium: medium_of_if_type(row.Type, hardware),
        link_mbps: mbps,
        vpn: vpn_of_if_row(row.Type, row.Mtu, mac, &alias),
    })
}

/// The interface among `(name, address)` pairs that holds `local`. An IPv4 address and its
/// v4-mapped IPv6 form (`::ffff:a.b.c.d`) are the same address either way round.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn interface_of_address<'a>(local: IpAddr, addresses: impl IntoIterator<Item = (&'a str, IpAddr)>) -> Option<&'a str> {
    let canonical = |ip: IpAddr| match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    };
    let local = canonical(local);
    addresses.into_iter().find(|(_, address)| canonical(*address) == local).map(|(name, _)| name)
}

/// Every interface address, from `getifaddrs`.
#[cfg(not(windows))]
fn interface_addresses() -> Result<Vec<(String, IpAddr)>, String> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `&mut head` is a valid out-pointer populated by `getifaddrs` and freed below.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Err(format!("getifaddrs failed: {}", std::io::Error::last_os_error()));
    }
    let mut found = Vec::new();
    let mut entry = head;
    while !entry.is_null() {
        // SAFETY: getifaddrs returned a list that stays valid until freeifaddrs below.
        let ifa = unsafe { &*entry };
        entry = ifa.ifa_next;
        if ifa.ifa_addr.is_null() || ifa.ifa_name.is_null() {
            continue;
        }
        // SAFETY: `ifa.ifa_addr` was checked non-null and stays valid until `freeifaddrs`.
        let address = match i32::from(unsafe { (*ifa.ifa_addr).sa_family }) {
            libc::AF_INET => {
                // SAFETY: `sa_family == AF_INET`, so `ifa.ifa_addr` points to a `sockaddr_in`.
                let sin = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in) };
                IpAddr::V4(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)))
            }
            libc::AF_INET6 => {
                // SAFETY: `sa_family == AF_INET6`, so `ifa.ifa_addr` points to a `sockaddr_in6`.
                let sin6 = unsafe { &*(ifa.ifa_addr as *const libc::sockaddr_in6) };
                IpAddr::V6(Ipv6Addr::from(sin6.sin6_addr.s6_addr))
            }
            _ => continue,
        };
        // SAFETY: `ifa.ifa_name` was checked non-null and is a NUL-terminated string valid until `freeifaddrs`.
        let name = unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }.to_string_lossy().into_owned();
        found.push((name, address));
    }
    // SAFETY: `head` was returned by a successful `getifaddrs` call above and is freed once.
    unsafe { libc::freeifaddrs(head) };
    Ok(found)
}

/// The interface the system routes traffic for `ip` over, in-process: the local address of a UDP
/// socket connected toward it (which sends nothing) and the interface holding that address. Needs
/// no `ip` binary, which the Flatpak runtime does not ship, and no system bus.
#[cfg(not(windows))]
fn interface_name_toward(addr: SocketAddr) -> Result<String, String> {
    let mut dst = addr;
    dst.set_port(9);
    let local = local_toward(dst).ok_or("no local address toward it")?;
    let addresses = interface_addresses()?;
    interface_of_address(local, addresses.iter().map(|(name, address)| (name.as_str(), *address)))
        .map(str::to_owned)
        .ok_or_else(|| format!("no interface holds {local}"))
}

/// The interface toward `ip` from `ip -o route get`, for when the in-process lookup failed.
#[cfg(target_os = "linux")]
fn route_dev_from_ip_command(ip: IpAddr) -> Result<String, String> {
    let output = std::process::Command::new("ip")
        .args(["-o", "route", "get", &ip.to_string()])
        .output()
        .map_err(|e| format!("`ip` did not run: {e}"))?;
    if !output.status.success() {
        return Err(format!("`ip route get` failed: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_route_dev(&text).map(str::to_owned).ok_or_else(|| format!("`ip route get` named no interface: {}", text.trim()))
}

#[cfg(target_os = "linux")]
fn interface_toward(addr: SocketAddr) -> Option<Interface> {
    let ip = addr.ip();
    let name = match interface_name_toward(addr) {
        Ok(name) => {
            eprintln!("nightjar: route found from the socket's local address");
            name
        }
        Err(_) => match route_dev_from_ip_command(ip) {
            Ok(name) => {
                eprintln!("nightjar: route found from `ip route get`");
                name
            }
            Err(_) => {
                eprintln!("nightjar: route unknown after socket and `ip route get` lookups");
                return None;
            }
        },
    };
    Some(interface_of_sysfs(&name))
}

/// The interface `name` as sysfs describes it.
#[cfg(target_os = "linux")]
fn sysfs_details(name: &str) -> (Interface, bool) {
    let base = format!("/sys/class/net/{name}");
    let read = |file: &str| std::fs::read_to_string(format!("{base}/{file}")).ok();
    let devtype = read("uevent").and_then(|uevent| {
        uevent.lines().find_map(|line| line.strip_prefix("DEVTYPE=").map(str::to_owned))
    });
    let arphrd = read("type").and_then(|t| t.trim().parse::<u32>().ok());
    let exists = |entry: &str| std::path::Path::new(&format!("{base}/{entry}")).exists();
    let medium = medium_of_sysfs(exists("device"), exists("wireless"), devtype.as_deref(), arphrd);
    // "-1" is what a port without a speed reports.
    let mbps = read("speed").and_then(|t| t.trim().parse::<i64>().ok()).filter(|n| *n > 0).map_or(0, |n| n.min(u32::MAX as i64) as u32);
    let mtu = read("mtu").and_then(|t| t.trim().parse::<u32>().ok());
    let flags = read("flags").and_then(|t| u32::from_str_radix(t.trim().trim_start_matches("0x"), 16).ok());
    let mac = read("address");
    let vpn = vpn_of_sysfs(arphrd, mtu, flags, mac.as_deref().map(str::trim), name);
    let cellular = devtype.as_deref() == Some("wwan");
    (Interface { adapter: name.to_owned(), medium, link_mbps: mbps, vpn }, cellular)
}

/// The interface `name` as sysfs describes it.
#[cfg(target_os = "linux")]
fn interface_of_sysfs(name: &str) -> Interface {
    sysfs_details(name).0
}

/// Client roaming: one look at the network the stream runs on. The route toward the host (the
/// local address) and the connection carrying it say which network it is; `metered` is whether
/// it bills by data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub local: IpAddr,
    pub wifi: bool,
    pub cellular: bool,
    pub ssid: Option<String>,
    pub metered: bool,
}

impl Link {
    fn same_network(&self, other: &Link) -> bool {
        (self.local, self.wifi, self.cellular, &self.ssid) == (other.local, other.wifi, other.cellular, &other.ssid)
    }
}

/// Turns looks at the link into `Session::network_changed` hints. The network the stream started
/// on is no change; a different one is, and so is the same one coming back after the route was
/// gone. A change of the metered flag alone is not: each hint starts a roaming attempt.
pub struct LinkWatch {
    current: Link,
    lost: bool,
}

impl LinkWatch {
    pub fn new(start: Link) -> Self {
        Self { current: start, lost: false }
    }

    /// `None`: no route toward the host. Returns whether the new network is metered when the
    /// network changed since the last look.
    #[cfg(test)]
    pub fn observe(&mut self, link: Option<Link>) -> Option<bool> {
        match self.event(link)? {
            LinkEvent::Changed { metered, .. } => Some(metered),
            LinkEvent::Lost => None,
        }
    }

    /// The same look as an event: the route going away once, or a change (after a loss or not).
    pub fn event(&mut self, link: Option<Link>) -> Option<LinkEvent> {
        let Some(link) = link else {
            return (!std::mem::replace(&mut self.lost, true)).then_some(LinkEvent::Lost);
        };
        if !self.lost && link.same_network(&self.current) {
            self.current.metered = link.metered;
            return None;
        }
        let after_loss = std::mem::take(&mut self.lost);
        let metered = link.metered;
        self.current = link;
        Some(LinkEvent::Changed { metered, after_loss })
    }
}

/// What the network watcher saw toward the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkEvent {
    /// The route toward the host went away: the stream cannot reach the PC.
    Lost,
    /// A different network, or one back after the route was gone (`after_loss`).
    Changed { metered: bool, after_loss: bool },
}

/// Use the pinned connection, or just a literal entry before its first reply.
/// The host's advertised LocalIP can belong to a different LAN entirely.
pub fn controller_address(address: &str, peer: Option<SocketAddr>) -> Option<SocketAddr> {
    controller_destination(address, peer, nightjar_core::internet::is_tunnel)
}

fn controller_destination(
    address: &str,
    peer: Option<SocketAddr>,
    is_tunnel: impl Fn(IpAddr) -> bool,
) -> Option<SocketAddr> {
    let entry = nightjar_core::wol::resolve_endpoint_literal(address, 47989);
    let tunnel = |addr: SocketAddr| {
        let ip = addr.ip().to_canonical();
        ip.is_loopback() && is_tunnel(ip)
    };
    if entry.is_some_and(tunnel) || peer.is_some_and(tunnel) {
        return None;
    }
    // Preserve the interface of a link-local IPv6 destination all the way
    // through the launcher's route cache and UDP route lookup.
    let addr = peer.or(entry)?;
    Some(match addr.ip().to_canonical() {
        IpAddr::V4(ip) => (ip, addr.port()).into(),
        IpAddr::V6(_) => addr,
    })
}

pub fn this_pc(addr: SocketAddr) -> bool {
    let ip = addr.ip();
    ip.is_loopback()
        || (!ip.is_unspecified()
            && local_toward(addr).is_some_and(|local| local.to_canonical() == ip))
}

/// The local address the system routes traffic for `remote` from. Connecting a UDP socket
/// sends nothing.
fn local_toward(remote: SocketAddr) -> Option<IpAddr> {
    let any: SocketAddr = if remote.is_ipv4() { (Ipv4Addr::UNSPECIFIED, 0).into() } else { (Ipv6Addr::UNSPECIFIED, 0).into() };
    let socket = UdpSocket::bind(any).ok()?;
    socket.connect(remote).ok()?;
    socket.local_addr().ok().map(|address| address.ip())
}

/// One look: `Ok(None)` without a route toward the host, Err when the connection could not be
/// read (then nothing is known about it).
fn link(remote: SocketAddr) -> Result<Option<Link>, String> {
    let Some(local) = local_toward(remote) else { return Ok(None) };
    #[cfg(target_os = "linux")]
    let network = match read_nm() {
        Ok(Some(network)) => network,
        Ok(None) => read_sysfs_toward(remote).unwrap_or_default(),
        Err(nm_err) => read_sysfs_toward(remote).map_err(|_| nm_err)?,
    };
    #[cfg(not(target_os = "linux"))]
    let network = read()?;
    Ok(Some(Link { local, wifi: network.wifi, cellular: network.cellular, ssid: network.ssid, metered: network.metered }))
}

/// How often the watcher looks, as often as the engine's own route poll.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// The stream's network watcher: looks at the link toward the host once a second on its own
/// thread, off the frame path, and hands each event to `on_change` (a change says whether the new
/// network is metered). It stops when dropped, or when `on_change` returns false.
pub struct RoamWatch {
    _stop: Sender<()>,
}

impl RoamWatch {
    /// Errs with why when the network cannot be read now, so the caller does not wait for hints
    /// that never come.
    pub fn start(remote: SocketAddr, on_change: impl Fn(LinkEvent) -> bool + Send + 'static) -> Result<RoamWatch, String> {
        let start = link(remote)?.ok_or("no route toward the PC")?;
        Self::spawn(start, move || link(remote), on_change)
    }

    /// The watcher's thread from the first link on, taking each look from `look`.
    fn spawn(
        start: Link,
        mut look: impl FnMut() -> Result<Option<Link>, String> + Send + 'static,
        on_change: impl Fn(LinkEvent) -> bool + Send + 'static,
    ) -> Result<RoamWatch, String> {
        let (stop, stopped) = channel::<()>();
        std::thread::Builder::new()
            .name("RoamWatch".into())
            .spawn(move || {
                let mut watch = LinkWatch::new(start);
                let mut unreadable = false;
                while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(LOOK_EVERY) {
                    let look = match look() {
                        Ok(look) => look,
                        Err(error) => {
                            if !unreadable {
                                eprintln!("nightjar: roaming: could not read the network, no hints until it can: {error}");
                            }
                            unreadable = true;
                            continue;
                        }
                    };
                    unreadable = false;
                    if let Some(event) = watch.event(look)
                        && !on_change(event) { return; }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(RoamWatch { _stop: stop })
    }

    /// A watcher that never sees a change, and a receiver that disconnects once its thread ends.
    #[cfg(test)]
    pub fn idle() -> (RoamWatch, Receiver<()>) {
        let (alive, ended) = channel::<()>();
        let start = Link { local: IpAddr::from([127, 0, 0, 1]), wifi: false, cellular: false, ssid: None, metered: false };
        let link = start.clone();
        let watch = Self::spawn(start, move || { let _ = &alive; Ok(Some(link.clone())) }, |_| true).unwrap();
        (watch, ended)
    }
}

/// The network as the system tells of it, and whether there is one.
fn look() -> Network {
    let mut network = read().unwrap_or_else(|error| Network { error: Some(error), ..Default::default() });
    network.offline = !nightjar_core::route::on_a_network();
    network
}

pub fn query(waker: crate::hosts::Waker) -> Receiver<Network> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(look());
        waker();
    });
    rx
}

/// The launcher always read the network this often, with a new thread each time.
const LIVE_EVERY: Duration = Duration::from_secs(5);
/// Between the system's notices the network is still read this often, in case one was missed.
const IDLE_EVERY: Duration = Duration::from_secs(60);
/// A change comes as several notices at once; they are read as one, this long after the first.
const GATHER: Duration = Duration::from_millis(200);
/// A notice can come before the new connection has its name and cost, so it is read once more.
const SETTLE: Duration = Duration::from_secs(2);

enum Ask {
    Pace(Pace),
    /// The system told of a change.
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
    Changed,
    Stop,
}

/// When the watcher reads next, kept apart from its thread so the rules are tested without one.
struct Plan {
    /// Whether the system tells of changes.
    told: bool,
    pace: Pace,
    /// When the next read is due; None while paused.
    due: Option<std::time::Instant>,
    /// The read that is due follows a notice, and is done once more a little later.
    settle: bool,
    last: Option<Network>,
}

impl Plan {
    fn new(told: bool, now: std::time::Instant) -> Self {
        Self { told, pace: Pace::Idle, due: Some(now), settle: false, last: None }
    }

    fn every(&self) -> Duration {
        if self.pace == Pace::Idle && self.told { IDLE_EVERY } else { LIVE_EVERY }
    }

    fn ask(&mut self, ask: &Ask, now: std::time::Instant) {
        match *ask {
            Ask::Pace(pace) if pace == self.pace => {}
            Ask::Pace(pace) => {
                self.due = match pace {
                    Pace::Paused => None,
                    // A page that shows the speed opened: it shows what is so now.
                    Pace::Live => Some(now),
                    // Back from a stream the network may be another; else the read that was due
                    // is still due, and the longer wait starts after it.
                    Pace::Idle => Some(self.due.unwrap_or(now)),
                };
                self.pace = pace;
            }
            // While paused nothing is read; the return from the pause reads at once.
            Ask::Changed => {
                if let Some(due) = self.due {
                    self.due = Some(due.min(now + GATHER));
                    self.settle = true;
                }
            }
            Ask::Stop => {}
        }
    }

    /// Takes in what a read at `now` gave and plans the next. Whether it differs from the last.
    fn read(&mut self, network: &Network, now: std::time::Instant) -> bool {
        let wait = if std::mem::take(&mut self.settle) { SETTLE.min(self.every()) } else { self.every() };
        self.due = Some(now + wait);
        let changed = self.last.as_ref() != Some(network);
        if changed {
            self.last = Some(network.clone());
        }
        changed
    }
}

/// The launcher's view of the network, read on one thread that lives as long as the launcher.
///
/// The launcher used to start a thread every five seconds for as long as it ran, each one
/// entering a WinRT apartment, asking the system a dozen questions and waking the UI with the
/// answer. Now one thread asks, at the pace the open page needs ([`Pace`]), and wakes the UI only
/// when the answer is another one. Every answer is still handed over, so [`Watch::latest`] is
/// never older than the pace.
pub struct Watch {
    asks: Sender<Ask>,
    news: Receiver<Network>,
    pace: Pace,
}

impl Watch {
    pub fn start(waker: crate::hosts::Waker) -> Self {
        Self::spawn(|| Ok(look()), told, waker)
    }

    /// The watcher with its reads taken from `read` and the system's notices asked for by `tell`,
    /// which gives what keeps them coming, or None when there are none to have.
    fn spawn(
        mut read: impl FnMut() -> Result<Network, String> + Send + 'static,
        tell: impl FnOnce(Sender<Ask>) -> Option<Box<dyn std::any::Any>> + Send + 'static,
        waker: crate::hosts::Waker,
    ) -> Self {
        let (asks, asked) = channel();
        let (tell_news, news) = channel();
        let notices = asks.clone();
        // Without its thread nothing is read; a start still reads for itself (`query`).
        let _ = std::thread::Builder::new().name("NetworkWatch".into()).spawn(move || {
            let told = tell(notices);
            let mut plan = Plan::new(told.is_some(), std::time::Instant::now());
            loop {
                let ask = match plan.due {
                    Some(due) => match asked.recv_timeout(due.saturating_duration_since(std::time::Instant::now())) {
                        Ok(ask) => Some(ask),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => return,
                    },
                    None => match asked.recv() {
                        Ok(ask) => Some(ask),
                        Err(_) => return,
                    },
                };
                match ask {
                    Some(Ask::Stop) => return,
                    Some(ask) => plan.ask(&ask, std::time::Instant::now()),
                    None => {
                        let network = read().unwrap_or_else(|error| Network { error: Some(error), ..Default::default() });
                        let changed = plan.read(&network, std::time::Instant::now());
                        if tell_news.send(network).is_err() {
                            return;
                        }
                        if changed {
                            waker();
                        }
                    }
                }
            }
        });
        Self { asks, news, pace: Pace::Idle }
    }

    /// Sets how often the network is read from here on.
    pub fn pace(&mut self, pace: Pace) {
        if pace != self.pace {
            self.pace = pace;
            let _ = self.asks.send(Ask::Pace(pace));
        }
    }

    /// The newest answer since the last call, if there was one.
    pub fn latest(&self) -> Option<Network> {
        self.news.try_iter().last()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // The system's notices hold a sender too, so the thread is told rather than left to
        // find the channel closed.
        let _ = self.asks.send(Ask::Stop);
    }
}

/// Asks Windows to tell of network changes (`NetworkInformation.NetworkStatusChanged`) for as long
/// as what it gives lives. Called on the watcher's thread, whose apartment it holds until then.
#[cfg(windows)]
fn told(asks: Sender<Ask>) -> Option<Box<dyn std::any::Any>> {
    use windows::Networking::Connectivity::{NetworkInformation, NetworkStatusChangedEventHandler};
    use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
    struct Told(i64);
    impl Drop for Told {
        fn drop(&mut self) {
            let _ = NetworkInformation::RemoveNetworkStatusChanged(self.0);
            // SAFETY: balances the `RoInitialize` below, on the thread that made it.
            unsafe { RoUninitialize() };
        }
    }
    // SAFETY: the watcher's own thread, which enters no other apartment.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
    let handler = NetworkStatusChangedEventHandler::new(move |_| {
        let _ = asks.send(Ask::Changed);
        Ok(())
    });
    match NetworkInformation::NetworkStatusChanged(&handler) {
        Ok(token) => Some(Box::new(Told(token))),
        Err(_) => {
            // SAFETY: balances the `RoInitialize` above.
            unsafe { RoUninitialize() };
            None
        }
    }
}

/// Listens to Linux `NETLINK_ROUTE` link, address, and route multicast groups so network
/// changes wake the watcher immediately instead of polling every five seconds.
#[cfg(target_os = "linux")]
fn told(asks: Sender<Ask>) -> Option<Box<dyn std::any::Any>> {
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    struct NetlinkWatch {
        wake_write: Option<OwnedFd>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Drop for NetlinkWatch {
        fn drop(&mut self) {
            if let Some(fd) = self.wake_write.take() {
                let mut file = std::fs::File::from(fd);
                let _ = file.write_all(&[1]);
                drop(file);
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    // SAFETY: SOCK_RAW netlink socket with CLOEXEC/NONBLOCK; fd is wrapped in OwnedFd immediately on success.
    let sock_raw = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            libc::NETLINK_ROUTE,
        )
    };
    if sock_raw < 0 {
        return None;
    }
    // SAFETY: valid newly opened file descriptor from socket().
    let sock = unsafe { OwnedFd::from_raw_fd(sock_raw) };

    let groups = (libc::RTMGRP_LINK
        | libc::RTMGRP_IPV4_IFADDR
        | libc::RTMGRP_IPV6_IFADDR
        | libc::RTMGRP_IPV4_ROUTE
        | libc::RTMGRP_IPV6_ROUTE) as u32;
    // SAFETY: sockaddr_nl is plain-old-data and zeroed leaves reserved nl_pad bytes at 0.
    let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    addr.nl_groups = groups;
    // SAFETY: sock is a valid AF_NETLINK fd and addr points to an initialized sockaddr_nl of matching length.
    if unsafe {
        libc::bind(
            sock.as_raw_fd(),
            (&raw const addr).cast::<libc::sockaddr>(),
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        )
    } != 0
    {
        return None;
    }

    let mut pipe_fds = [-1; 2];
    // SAFETY: pipe_fds points to two valid i32 slots populated atomically by pipe2.
    if unsafe { libc::pipe2(pipe_fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) } != 0 {
        return None;
    }
    // SAFETY: both descriptors were freshly created by pipe2().
    let wake_read = unsafe { OwnedFd::from_raw_fd(pipe_fds[0]) };
    // SAFETY: second descriptor created by pipe2().
    let wake_write = unsafe { OwnedFd::from_raw_fd(pipe_fds[1]) };

    let thread = std::thread::Builder::new()
        .name("NetworkNetlink".into())
        .spawn(move || {
            let mut fds = [
                libc::pollfd { fd: sock.as_raw_fd(), events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: wake_read.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            ];
            let mut buf = [0u8; 4096];
            loop {
                fds[0].revents = 0;
                fds[1].revents = 0;
                // SAFETY: fds has two live, owned pollfd descriptors for the lifetime of this loop.
                let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
                if rc < 0 {
                    if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    break;
                }
                if fds[1].revents != 0 {
                    break;
                }
                if fds[0].revents & (libc::POLLIN | libc::POLLERR) != 0 {
                    let mut saw_change = false;
                    loop {
                        // SAFETY: buf is a valid writable byte slice; MSG_DONTWAIT prevents blocking while draining.
                        let n = unsafe {
                            libc::recv(
                                sock.as_raw_fd(),
                                buf.as_mut_ptr().cast(),
                                buf.len(),
                                libc::MSG_DONTWAIT,
                            )
                        };
                        if n > 0 {
                            saw_change = true;
                            continue;
                        }
                        if n == 0 {
                            break;
                        }
                        let err = std::io::Error::last_os_error().raw_os_error();
                        if err == Some(libc::EINTR) {
                            continue;
                        }
                        if err == Some(libc::ENOBUFS) {
                            saw_change = true;
                            continue;
                        }
                        break;
                    }
                    if saw_change && asks.send(Ask::Changed).is_err() {
                        break;
                    }
                }
                if fds[0].revents & (libc::POLLHUP | libc::POLLNVAL) != 0 {
                    break;
                }
            }
        })
        .ok()?;

    Some(Box::new(NetlinkWatch { wake_write: Some(wake_write), thread: Some(thread) }))
}

/// Other Unix targets do not listen for OS signals yet: the network is read at the launcher's old pace.
#[cfg(all(not(windows), not(target_os = "linux")))]
fn told(_asks: Sender<Ask>) -> Option<Box<dyn std::any::Any>> {
    None
}

#[cfg(windows)]
fn read() -> Result<Network, String> {
    use windows::Networking::Connectivity::{NetworkInformation, NetworkCostType};
    use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
    // SAFETY: Each `read()` call balances its own successful `RoInitialize` with a matching
    // `RoUninitialize` before returning, including nested calls on the persistent watcher thread.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|e| e.to_string())?;
    let result = (|| -> windows::core::Result<Network> {
        let profile = NetworkInformation::GetInternetConnectionProfile().or_else(|_| {
            let profiles = NetworkInformation::GetConnectionProfiles()?;
            for profile in profiles {
                if profile.GetNetworkConnectivityLevel()?.0 > 0 { return Ok(profile); }
            }
            Err(windows::core::Error::empty())
        })?;
        let wifi = profile.IsWlanConnectionProfile()?;
        let cellular = profile.IsWwanConnectionProfile()?;
        let adapter = profile.NetworkAdapter().ok();
        let cost = profile.GetConnectionCost()?;
        let data_saver = cost.BackgroundDataUsageRestricted().unwrap_or(true);
        let kind = cost.NetworkCostType()?;
        let metered = matches!(kind, NetworkCostType::Fixed | NetworkCostType::Variable)
            || cost.Roaming()? || cost.OverDataLimit()?;
        Ok(Network {
            offline: false,
            wifi,
            cellular,
            unmetered_path: if !metered && !data_saver && !cellular && kind == NetworkCostType::Unrestricted {
                adapter.as_ref().and_then(|a| Some(UnmeteredPath {
                    adapter: format!("{:?}", a.NetworkAdapterId().ok()?),
                    connection: format!("{:?}", a.NetworkItem().ok()?.NetworkId().ok()?),
                }))
            } else { None },
            data_saver,
            metered,
            ssid: wifi.then(|| profile.WlanConnectionProfileDetails().and_then(|w| w.GetConnectedSsid()).ok())
                .flatten().map(|s| s.to_string()).filter(|s| !s.is_empty()),
            link_mbps: adapter.and_then(|a| a.InboundMaxBitsPerSecond().ok()).map_or(0, |n| (n / 1_000_000).min(u32::MAX as u64) as u32),
            error: None,
        })
    })();
    // SAFETY: balances the `RoInitialize` call above on the same worker thread.
    unsafe { RoUninitialize(); }
    result.map_err(|e| e.to_string())
}

#[cfg(target_os = "linux")]
fn linux_dbus_slot() -> &'static std::sync::Mutex<Option<zbus::blocking::Connection>> {
    static DBUS: std::sync::Mutex<Option<zbus::blocking::Connection>> = std::sync::Mutex::new(None);
    &DBUS
}

#[cfg(target_os = "linux")]
fn is_dbus_transport_error(err: &zbus::Error) -> bool {
    matches!(
        err,
        zbus::Error::InputOutput(_)
            | zbus::Error::Address(_)
            | zbus::Error::Connection(_, _)
            | zbus::Error::Handshake(_)
    )
}

#[cfg(target_os = "linux")]
fn read_sysfs_toward(addr: SocketAddr) -> Result<Network, String> {
    let name = interface_name_toward(addr)?;
    let (iface, cellular) = sysfs_details(&name);
    Ok(Network {
        wifi: iface.medium == Medium::Wireless && !cellular,
        cellular,
        link_mbps: iface.link_mbps,
        ..Default::default()
    })
}

#[cfg(target_os = "linux")]
fn read_sysfs_default() -> Result<Network, String> {
    let v4 = SocketAddr::from((Ipv4Addr::new(192, 0, 2, 1), 9));
    let v6 = SocketAddr::from(("2001:db8::1".parse::<Ipv6Addr>().unwrap(), 9));
    read_sysfs_toward(v4).or_else(|_| read_sysfs_toward(v6))
}

#[cfg(target_os = "linux")]
fn read_nm() -> Result<Option<Network>, String> {
    use zbus::{
        blocking::{connection::Builder, proxy, Proxy},
        proxy::CacheProperties,
        zvariant::OwnedObjectPath,
    };
    let connection = {
        let mut guard = linux_dbus_slot().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(conn) = guard.as_ref() {
            conn.clone()
        } else {
            let conn = Builder::system()
                .map_err(|e| e.to_string())?
                .method_timeout(std::time::Duration::from_secs(2))
                .build()
                .map_err(|e| e.to_string())?;
            *guard = Some(conn.clone());
            conn
        }
    };
    let query = || -> zbus::Result<Option<Network>> {
        let proxy = |path: &str, interface: &str| -> zbus::Result<Proxy<'static>> {
            proxy::Builder::<Proxy<'static>>::new(&connection)
                .destination("org.freedesktop.NetworkManager")?
                .path(path.to_owned())?
                .interface(interface.to_owned())?
                .cache_properties(CacheProperties::No)
                .build()
        };
        let manager = proxy("/org/freedesktop/NetworkManager", "org.freedesktop.NetworkManager")?;
        let primary: OwnedObjectPath = manager.get_property("PrimaryConnection")?;
        if primary.as_str() == "/" {
            return Ok(None);
        }
        let active = proxy(primary.as_str(), "org.freedesktop.NetworkManager.Connection.Active")?;
        let kind: String = active.get_property("Type")?;
        let metered: u32 = manager.get_property("Metered")?;
        let mut network = Network {
            wifi: kind == "802-11-wireless",
            cellular: matches!(kind.as_str(), "gsm" | "cdma"),
            metered: matches!(metered, 1 | 3),
            ..Default::default()
        };
        let devices: Vec<OwnedObjectPath> = active.get_property("Devices")?;
        if let Some(path) = devices.first() {
            // NM_METERED_NO and NM_METERED_GUESS_NO. UNKNOWN must not opt in.
            if matches!(metered, 2 | 4) && (network.wifi || kind == "802-3-ethernet") {
                network.unmetered_path = proxy(path.as_str(), "org.freedesktop.NetworkManager.Device")
                    .and_then(|d| d.get_property("Interface")).ok()
                    .map(|adapter| UnmeteredPath { adapter, connection: primary.to_string() });
            }
            if network.wifi {
                let device = proxy(path.as_str(), "org.freedesktop.NetworkManager.Device.Wireless")?;
                network.link_mbps = device.get_property::<u32>("Bitrate").unwrap_or(0) / 1000;
                network.ssid = (|| -> zbus::Result<Option<String>> {
                    let ap: OwnedObjectPath = device.get_property("ActiveAccessPoint")?;
                    if ap.as_str() == "/" {
                        return Ok(None);
                    }
                    let access = proxy(ap.as_str(), "org.freedesktop.NetworkManager.AccessPoint")?;
                    let bytes: Vec<u8> = access.get_property("Ssid")?;
                    Ok(String::from_utf8(bytes).ok().filter(|s| !s.is_empty()))
                })().ok().flatten();
            } else if kind == "802-3-ethernet" {
                network.link_mbps = proxy(path.as_str(), "org.freedesktop.NetworkManager.Device.Wired")?
                    .get_property("Speed").unwrap_or(0);
            }
        }
        Ok(Some(network))
    };
    query().map_err(|e| {
        if is_dbus_transport_error(&e) {
            // Drop the cached bus connection so a daemon restart or closed socket reconnects next poll.
            *linux_dbus_slot().lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
        e.to_string()
    })
}

#[cfg(target_os = "linux")]
fn read() -> Result<Network, String> {
    match read_nm() {
        Ok(Some(network)) => Ok(network),
        Ok(None) => Ok(read_sysfs_default().unwrap_or_default()),
        Err(nm_err) => read_sysfs_default().map_err(|_| nm_err),
    }
}

#[cfg(target_os = "macos")]
fn mac_interface(name: &str) -> (Interface, bool) {
    use system_configuration::network_configuration::{get_interfaces, SCNetworkInterfaceType as Type};
    let kind = get_interfaces().iter().find_map(|interface| {
        (interface.bsd_name()? == name).then(|| interface.interface_type()).flatten()
    });
    let cellular = matches!(kind, Some(Type::WWAN));
    let medium = match kind {
        Some(Type::IEEE80211 | Type::WWAN) => Medium::Wireless,
        Some(Type::Ethernet) => Medium::Wired,
        _ => Medium::Other,
    };
    let vpn = name.starts_with("utun") || matches!(kind, Some(Type::IPSec | Type::L2TP | Type::PPP));
    (Interface { adapter: name.to_owned(), medium, link_mbps: 0, vpn }, cellular)
}

#[cfg(target_os = "macos")]
fn interface_toward(addr: SocketAddr) -> Option<Interface> {
    Some(mac_interface(&interface_name_toward(addr).ok()?).0)
}

#[cfg(target_os = "macos")]
fn read() -> Result<Network, String> {
    // Connecting a UDP socket selects the current route without sending traffic.
    let v4 = SocketAddr::from((Ipv4Addr::new(192, 0, 2, 1), 9));
    let v6 = SocketAddr::from(("2001:db8::1".parse::<Ipv6Addr>().unwrap(), 9));
    let name = interface_name_toward(v4).or_else(|_| interface_name_toward(v6))?;
    let (interface, cellular) = mac_interface(&name);
    let mut network = Network { wifi: interface.medium == Medium::Wireless && !cellular, cellular, ..Default::default() };
    if let Some(info) = crate::ios_bridge::read_network_info() {
        apple_cost(&mut network, info);
    }
    Ok(network)
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn ios_interface(name: &str) -> (Interface, bool) {
    let vpn = name.starts_with("utun") || name.starts_with("ipsec") || name.starts_with("ppp");
    let cellular = name.starts_with("pdp_ip");
    let (wired, wifi, mobile) = crate::ios_bridge::read_network_info()
        .map(|n| (n.wired, n.wifi, n.cellular))
        .unwrap_or_default();
    let medium = Medium::apple_mobile(name, wired, wifi, mobile);
    (Interface { adapter: name.to_owned(), medium, link_mbps: 0, vpn }, cellular)
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn interface_toward(addr: SocketAddr) -> Option<Interface> {
    let name = interface_name_toward(addr).ok()?;
    Some(ios_interface(&name).0)
}

#[cfg(any(target_os = "ios", target_os = "tvos"))]
fn read() -> Result<Network, String> {
    if let Some(info) = crate::ios_bridge::read_network_info() {
        let mut network = Network {
            wifi: info.wifi && !info.wired,
            cellular: info.cellular && !info.wifi && !info.wired,
            metered: info.expensive || info.constrained,
            ..Default::default()
        };
        apple_cost(&mut network, info);
        return Ok(network);
    }
    let v4 = SocketAddr::from((Ipv4Addr::new(192, 0, 2, 1), 9));
    let v6 = SocketAddr::from(("2001:db8::1".parse::<Ipv6Addr>().unwrap(), 9));
    let name = interface_name_toward(v4).or_else(|_| interface_name_toward(v6))?;
    let (interface, cellular) = ios_interface(&name);
    Ok(Network {
        wifi: interface.medium == Medium::Wireless && !cellular,
        cellular,
        ..Default::default()
    })
}

#[cfg(target_vendor = "apple")]
fn apple_cost(network: &mut Network, info: crate::ios_bridge::NetworkInfo) {
    network.data_saver = info.constrained;
    let end = info.adapter.iter().position(|b| *b == 0).unwrap_or_default();
    if !info.expensive && !info.constrained && !info.cellular && info.wifi != info.wired && end > 0
        && let Ok(adapter) = std::str::from_utf8(&info.adapter[..end])
    {
        network.unmetered_path = Some(UnmeteredPath {
            adapter: adapter.to_owned(), connection: info.generation.to_string(),
        });
    }
}

#[cfg(test)]
mod tests;
