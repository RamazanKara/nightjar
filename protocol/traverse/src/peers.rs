//! The host's own view of tunnelled connections: every socket the host side of a tunnel opens
//! towards the host's ports is registered here, by the address the host's servers see as the
//! peer, before it sends anything. The host asks [`is_tunnelled`] wherever it would trust a
//! loopback or local peer, so a device on the internet never gets what a program on this PC
//! gets, whatever address the tunnel had to connect from. A connection stays registered for
//! [`KEPT_AFTER_CLOSE`]: the host may still read what it sent just before it ended.
//!
//! Addresses in 127.77.0.0/16 (the host side's per-device sources) and 127.78.0.0/16 (the device
//! side's loopback ends) count as tunnelled even without a registration: nothing else uses them.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{
        LazyLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

/// How long a tunnelled connection stays registered once both its directions have ended.
const KEPT_AFTER_CLOSE: Duration = Duration::from_secs(5);

struct Entry {
    id: u64,
    device: String,
    /// When it stops to count; None while its [`Mark`] is held.
    until: Option<Instant>,
}

fn counts(until: Option<Instant>) -> bool {
    until.is_none_or(|until| Instant::now() < until)
}

struct PeerTable {
    /// TCP and UDP sockets may have one address at once, so there can be several, the latest last.
    entries: HashMap<SocketAddr, Vec<Entry>>,
    /// Sorted unique canonical IPs of `entries`' peers and how long each counts, kept for
    /// allocation-free `is_tunnelled_ip` lookups without scanning the whole map on every call.
    ips: Vec<(IpAddr, Option<Instant>)>,
}

impl PeerTable {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            ips: Vec::new(),
        }
    }

    /// Forgets what no longer counts and rebuilds the compact sorted IP snapshot, after a rare
    /// register/drop mutation.
    fn rebuild_ips(&mut self) {
        self.entries.retain(|_, entries| {
            entries.retain(|entry| counts(entry.until));
            !entries.is_empty()
        });
        self.ips.clear();
        self.ips.extend(self.entries.iter().flat_map(|(peer, entries)| {
            let ip = peer.ip().to_canonical();
            entries.iter().map(move |entry| (ip, entry.until))
        }));
        // The one that counts longest first, and only that one stays.
        self.ips
            .sort_unstable_by_key(|&(ip, until)| (ip, until.is_some(), std::cmp::Reverse(until)));
        self.ips.dedup_by_key(|(ip, _)| *ip);
    }
}

static PEERS: LazyLock<RwLock<PeerTable>> = LazyLock::new(|| RwLock::new(PeerTable::new()));
static NEXT: AtomicU64 = AtomicU64::new(1);

fn canonical(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip().to_canonical(), address.port())
}

/// A registration; dropping it removes it, at once or after `kept`.
#[derive(Debug)]
pub struct Mark {
    address: SocketAddr,
    id: u64,
    kept: Duration,
}

impl Mark {
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// For a connection: it still counts for [`KEPT_AFTER_CLOSE`] after this mark is dropped.
    pub fn kept_after_close(mut self) -> Self {
        self.kept = KEPT_AFTER_CLOSE;
        self
    }
}

impl Drop for Mark {
    fn drop(&mut self) {
        let mut peers = PEERS.write().unwrap();
        // Only this mark's own entry: another socket may have the address too.
        let Some(entries) = peers.entries.get_mut(&self.address) else {
            return;
        };
        if let Some(entry) = entries.iter_mut().find(|entry| entry.id == self.id) {
            entry.until = Some(Instant::now() + self.kept);
        }
        peers.rebuild_ips();
    }
}

/// Registers `address`, the peer address the host's servers will see, for `device`.
pub fn register(address: SocketAddr, device: &str) -> Mark {
    let address = canonical(address);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    {
        let mut peers = PEERS.write().unwrap();
        peers.entries.entry(address).or_default().push(Entry {
            id,
            device: device.to_owned(),
            until: None,
        });
        peers.rebuild_ips();
    }
    Mark {
        address,
        id,
        kept: Duration::ZERO,
    }
}

/// Whether an address is in the ranges only tunnels use (127.77.0.0/16, 127.78.0.0/16).
pub fn tunnel_range(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            a == 127 && (b == 77 || b == 78)
        }
        IpAddr::V6(_) => false,
    }
}

/// Whether a connection or datagram from `peer` came through an internet play tunnel.
pub fn is_tunnelled(peer: SocketAddr) -> bool {
    let peer = canonical(peer);
    tunnel_range(peer.ip())
        || PEERS
            .read()
            .unwrap()
            .entries
            .get(&peer)
            .is_some_and(|entries| entries.iter().any(|entry| counts(entry.until)))
}

/// Whether any registered peer uses `ip`, whatever its port: in bind-address
/// (shared-address) mode the tunnel source registers the service address with
/// an ephemeral port, so an exact `ip:port` lookup misses it.
pub fn is_tunnelled_ip(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    if tunnel_range(ip) {
        return true;
    }
    let peers = PEERS.read().unwrap();
    peers
        .ips
        .binary_search_by_key(&ip, |&(ip, _)| ip)
        .is_ok_and(|at| counts(peers.ips[at].1))
}

/// Whether `ip` stands for a device that came through this PC's built-in Tailscale without a
/// tunnel (tsnet/streaming.go). Its launch has this address on every host, also on one that
/// listens on one address. No punched path has such a source: those are 127.77.x.y.
pub fn on_tailnet(ip: IpAddr) -> bool {
    matches!(ip.to_canonical(), IpAddr::V4(ip) if ip.octets()[..2] == [127, 78])
}

/// The device a registered peer belongs to.
pub fn device(peer: SocketAddr) -> Option<String> {
    PEERS
        .read()
        .unwrap()
        .entries
        .get(&canonical(peer))
        .and_then(|entries| entries.iter().rfind(|entry| counts(entry.until)))
        .map(|entry| entry.device.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_registered_peer_is_tunnelled_until_its_mark_goes() {
        let address: SocketAddr = "192.0.2.10:50001".parse().unwrap();
        assert!(!is_tunnelled(address));
        let mark = register(address, "phone");
        assert!(is_tunnelled(address));
        assert!(is_tunnelled("[::ffff:192.0.2.10]:50001".parse().unwrap()));
        assert_eq!(device(address).as_deref(), Some("phone"));
        // Another port of the same address is not.
        assert!(!is_tunnelled("192.0.2.10:50002".parse().unwrap()));
        // A newer registration of the port outlives the older mark.
        let newer = register(address, "tablet");
        drop(mark);
        assert_eq!(device(address).as_deref(), Some("tablet"));
        drop(newer);
        assert!(!is_tunnelled(address));
    }

    #[test]
    fn a_connection_counts_a_little_longer_than_it_lasts() {
        let address: SocketAddr = "192.0.2.20:50021".parse().unwrap();
        let mut mark = register(address, "phone").kept_after_close();
        assert_eq!(mark.kept, KEPT_AFTER_CLOSE);
        mark.kept = Duration::from_millis(300);
        drop(mark);
        // Another connection that comes and goes in between changes nothing.
        drop(register("192.0.2.21:50022".parse().unwrap(), "tablet"));
        assert!(is_tunnelled(address));
        assert!(is_tunnelled_ip(address.ip()));
        assert_eq!(device(address).as_deref(), Some("phone"));
        std::thread::sleep(Duration::from_millis(350));
        assert!(!is_tunnelled(address));
        assert!(!is_tunnelled_ip(address.ip()));
        assert_eq!(device(address), None);
    }

    #[test]
    fn a_registered_ip_is_tunnelled_whatever_its_port() {
        let ip: IpAddr = "198.51.100.20".parse().unwrap();
        assert!(!is_tunnelled_ip(ip));
        let mark = register(SocketAddr::new(ip, 50011), "phone");
        assert!(is_tunnelled_ip(ip));
        assert!(is_tunnelled_ip("127.77.1.2".parse().unwrap()));
        assert!(!is_tunnelled("198.51.100.20:0".parse().unwrap()));
        drop(mark);
        assert!(!is_tunnelled_ip(ip));
    }

    #[test]
    fn the_tunnel_ranges_count_without_a_registration() {
        assert!(is_tunnelled("127.77.1.2:1".parse().unwrap()));
        assert!(is_tunnelled("127.78.200.9:1".parse().unwrap()));
        assert!(!is_tunnelled("127.0.0.1:1".parse().unwrap()));
        assert!(!is_tunnelled("127.79.0.1:1".parse().unwrap()));
        assert!(!is_tunnelled("[::1]:1".parse().unwrap()));
    }

    /// The sorted IP snapshot preserves multi-port registrations, shared-address mode and
    /// IPv4-mapped canonicalization exactly across register/drop ordering.
    #[test]
    fn ip_snapshot_matches_registration_lifetime_and_shared_address_mode() {
        let service: IpAddr = "198.51.100.30".parse().unwrap();
        let mapped_service: IpAddr = "::ffff:198.51.100.30".parse().unwrap();
        let mapped_v6: SocketAddr = "[::ffff:198.51.100.30]:60001".parse().unwrap();
        assert!(!is_tunnelled_ip(service));
        assert!(!is_tunnelled_ip(mapped_service));

        let first = register(SocketAddr::new(service, 50001), "phone");
        let second = register(SocketAddr::new(service, 50002), "tablet");
        let mapped = register(mapped_v6, "fold");
        assert!(is_tunnelled_ip(service));
        assert!(is_tunnelled_ip(mapped_service));
        assert!(is_tunnelled(SocketAddr::new(service, 60001)));
        assert!(is_tunnelled(mapped_v6));

        // Dropping one of several registrations of the IP keeps it tunnelled; the last clears it.
        drop(first);
        assert!(is_tunnelled_ip(service));
        assert!(is_tunnelled(SocketAddr::new(service, 60001)));
        drop(second);
        assert!(
            is_tunnelled_ip(service),
            "mapped registration still covers the IP"
        );
        drop(mapped);
        assert!(!is_tunnelled_ip(service));
        assert!(!is_tunnelled_ip(mapped_service));
        assert!(!is_tunnelled(mapped_v6));

        // Shared-address (bind-address) mode registers the service IP with an ephemeral port.
        let shared = register(SocketAddr::new(service, 0), "shared");
        assert!(is_tunnelled_ip(service));
        assert_eq!(
            device(SocketAddr::new(service, 0)).as_deref(),
            Some("shared")
        );
        drop(shared);
        assert!(!is_tunnelled_ip(service));
    }

    #[test]
    fn newer_registration_for_same_mapped_peer_outlives_old_mark() {
        let old_addr: SocketAddr = "192.0.2.44:40000".parse().unwrap();
        let mapped_addr: SocketAddr = "[::ffff:192.0.2.44]:40000".parse().unwrap();
        let old = register(old_addr, "phone");
        let newer = register(mapped_addr, "tablet");
        assert_eq!(device(old_addr).as_deref(), Some("tablet"));
        drop(old);
        assert_eq!(device(old_addr).as_deref(), Some("tablet"));
        assert!(is_tunnelled_ip("::ffff:192.0.2.44".parse().unwrap()));
        drop(newer);
        assert!(!is_tunnelled(old_addr));
        assert!(!is_tunnelled_ip("192.0.2.44".parse().unwrap()));
    }
}
