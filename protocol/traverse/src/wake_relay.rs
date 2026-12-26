//! Away wake relay (`docs/designs/15-away-wake-relay.md`): a device away from home asks an
//! always-on device on the PC's network, one the PC enrolled as its relay, to send Wake-on-LAN
//! to that PC, over a punched path like internet play's. This is the part both ends share, and
//! it decides without a socket:
//!
//! - the keys: when a relay enrolls, the PC gives it a secret of its own; every paired device
//!   gets, per relay, a secret derived from it and bound to the PC, the device and the PC's key
//!   epoch ([`device_secret`]). The relay derives the same for each device the PC lists, so a
//!   device the PC no longer lists, or a secret of an older epoch, opens nothing. Each device's
//!   secret keys its records ([`crate::record::Role::WakeRelay`] and
//!   [`crate::record::Role::WakeRequester`]) and the punched path, as a paired device's secret
//!   does for internet play.
//! - the request a device sends ([`WakeRequest`], 148 bytes, signed) and the status a relay
//!   answers ([`WakeStatus`], at most 88 bytes: shorter than any request, so a relay amplifies
//!   nothing it is sent).
//! - the relay's checks, in order ([`Relay::handle`]): the device is listed, the signature, the
//!   device, the PC and the epoch the request names, the clock (within two minutes), the nonce
//!   (never seen in that time), and the rate (one burst per ten seconds). Then exactly one
//!   bounded burst of magic packets, only to the MACs the PC registered, and only to broadcast
//!   addresses of private subnets this relay is on itself ([`lan_destinations`]), to the PC's
//!   own registered LAN address (`Enrollment::address`, unicast, either family) when the
//!   relay shares that subnet, and over IPv6 to that address and to the scoped `ff02::1`
//!   where the relay's IPv6 interfaces are known ([`lan_destinations_v6`]).
//!
//! A datagram that fails the path's authentication never gets here: the path drops it without
//! a byte in answer ([`crate::wire::Opener`], [`crate::wake_relay_node`]).

use crate::crypto::{self, Key};
use std::{
    collections::{HashMap, VecDeque},
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6},
};

pub const VERSION: u8 = 1;
pub const REQUEST_BYTES: usize = 148;
/// A status without its optional detail; this version sends none.
pub const STATUS_BYTES: usize = 24;
pub const DETAIL_MAX_BYTES: usize = 64;
pub const STATUS_MAX_BYTES: usize = STATUS_BYTES + DETAIL_MAX_BYTES;
const _: () = assert!(STATUS_MAX_BYTES < REQUEST_BYTES);
/// How far a request's clock may be from the relay's.
pub const CLOCK_SKEW_SECONDS: u64 = 120;
/// The most nonces a relay remembers; when all are still fresh, it takes no new request.
pub const REPLAY_ENTRIES: usize = 512;
/// The most of them one device's requests take: a device that keeps asking waits on its own,
/// and the others still get through.
pub const REPLAY_ENTRIES_PER_DEVICE: usize = 16;
const _: () = assert!(REPLAY_ENTRIES_PER_DEVICE < REPLAY_ENTRIES);
/// At most one burst per device and PC this often, and per PC from any device.
pub const BURST_GAP_SECONDS: u64 = 10;
pub const BURST_WINDOW_SECONDS: u64 = 600;
/// At most this many bursts per device and PC in [`BURST_WINDOW_SECONDS`],
pub const BURSTS_PER_WINDOW: usize = 10;
/// and per PC from all its devices together.
pub const TARGET_BURSTS_PER_WINDOW: usize = 20;
pub const MAX_MACS: usize = 4;
pub const MAX_BROADCASTS: usize = 4;
/// Most devices one enrollment lists.
pub const MAX_DEVICES: usize = 64;
/// A burst repeats each magic packet this often, as Nightjar's own LAN wake does.
pub const BURST_REPEATS: usize = 3;
pub const WOL_PORT: u16 = 9;
pub const MAGIC_BYTES: usize = 102;
/// The most destinations of one family one burst sends per MAC: the registered directed
/// broadcasts, the limited broadcast, and the PC's own address as a unicast.
pub const MAX_BURST_DESTINATIONS: usize = MAX_BROADCASTS + 2;
/// The most datagrams one burst sends in all (both families together).
pub const MAX_BURST_PACKETS: usize = MAX_MACS * MAX_BURST_DESTINATIONS * BURST_REPEATS;
/// How long a relay watches for the PC to come up after a burst.
pub const BOOT_WAIT_SECONDS: u64 = 45;
/// How often one request's status is sent again when the device repeats it (a lost answer).
pub const MAX_RESENDS: u8 = 3;
const SIGNED: &[u8] = b"rl-wake-v1";

/// A paired device: the SHA-256 of its certificate, as the host names devices.
pub type DeviceId = [u8; 32];
/// A PC: the first 16 bytes of the SHA-256 of its unique id.
pub type TargetHash = [u8; 16];

/// The id the host gives a paired device: the SHA-256 of its PEM certificate, trimmed.
pub fn device_id(certificate: &str) -> DeviceId {
    crypto::sha256(&[certificate.trim().as_bytes()])
}

pub fn target_hash(target_id: &str) -> TargetHash {
    let digest = crypto::sha256(&[target_id.trim().as_bytes()]);
    let mut hash = [0; 16];
    hash.copy_from_slice(&digest[..16]);
    hash
}

/// The wake secret of `device` for the relay holding `relay_secret`, for the PC `target_id` in
/// key epoch `epoch`. The PC hands it to the device; the relay derives it again.
pub fn device_secret(relay_secret: &Key, target_id: &str, device: &DeviceId, epoch: u64) -> Key {
    let target = target_id.trim().as_bytes();
    let length = u16::try_from(target.len()).unwrap_or(u16::MAX);
    let mut context = Vec::with_capacity(2 + target.len() + 32 + 8);
    context.extend_from_slice(&length.to_be_bytes());
    context.extend_from_slice(&target[..usize::from(length)]);
    context.extend_from_slice(device);
    context.extend_from_slice(&epoch.to_be_bytes());
    crypto::derive_key(relay_secret, b"wake relay device secret", &context)
}

fn signing_seed(secret: &Key) -> Key {
    crypto::derive_key(secret, b"wake request signing", &[])
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn parse_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.trim().as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = [0; N];
    for (index, [high, low]) in text.as_chunks::<2>().0.iter().enumerate() {
        out[index] = digit(*high)? << 4 | digit(*low)?;
    }
    Some(out)
}

/// A request to wake a PC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WakeRequest {
    pub epoch: u64,
    /// The device's clock, unix seconds.
    pub time: u64,
    /// Fresh per request; repeating one asks again for its status, never for another burst.
    pub nonce: [u8; 16],
    pub device: DeviceId,
    pub target: TargetHash,
}

const BODY_BYTES: usize = 84;

impl WakeRequest {
    pub fn new(target_id: &str, device: DeviceId, epoch: u64, time: u64) -> Self {
        Self {
            epoch,
            time,
            nonce: crypto::random(),
            device,
            target: target_hash(target_id),
        }
    }

    fn body(&self) -> [u8; BODY_BYTES] {
        let mut body = [0; BODY_BYTES];
        body[0] = VERSION;
        // body[1] flags and body[2..4] reserved stay 0 in this version.
        body[4..12].copy_from_slice(&self.epoch.to_le_bytes());
        body[12..20].copy_from_slice(&self.time.to_le_bytes());
        body[20..36].copy_from_slice(&self.nonce);
        body[36..68].copy_from_slice(&self.device);
        body[68..84].copy_from_slice(&self.target);
        body
    }

    /// The request signed with the device's wake secret for this relay.
    pub fn encode(&self, secret: &Key) -> [u8; REQUEST_BYTES] {
        let body = self.body();
        let signature = crypto::sign(&signing_seed(secret), &[SIGNED, &body].concat());
        let mut out = [0; REQUEST_BYTES];
        out[..BODY_BYTES].copy_from_slice(&body);
        out[BODY_BYTES..].copy_from_slice(&signature);
        out
    }

    /// The fields of a request of this version, before its signature is checked.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != REQUEST_BYTES || bytes[0] != VERSION {
            return None;
        }
        let field = |range: std::ops::Range<usize>| &bytes[range];
        Some(Self {
            epoch: u64::from_le_bytes(field(4..12).try_into().unwrap()),
            time: u64::from_le_bytes(field(12..20).try_into().unwrap()),
            nonce: field(20..36).try_into().unwrap(),
            device: field(36..68).try_into().unwrap(),
            target: field(68..84).try_into().unwrap(),
        })
    }

    /// Whether `bytes` carry a valid signature by the holder of `secret`.
    pub fn signed_by(bytes: &[u8], secret: &Key) -> bool {
        if bytes.len() != REQUEST_BYTES {
            return false;
        }
        let public = crypto::public_key(&signing_seed(secret));
        let message = [SIGNED, &bytes[..BODY_BYTES]].concat();
        crypto::verify(&public, &message, &bytes[BODY_BYTES..])
    }
}

/// What a relay did with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// The magic packets went out on the PC's network.
    PacketSent = 1,
    /// The relay watches for the PC to come up.
    WaitingForBoot = 2,
    /// The PC answers on its network.
    HostAwake = 3,
    /// The PC did not answer within [`BOOT_WAIT_SECONDS`].
    TimedOut = 4,
    /// Too many wakes lately; try again after `retry_after` seconds.
    RateLimited = 5,
    /// The relay does not take this device's request: it is not (or no longer) allowed to wake
    /// the PC, or its wake access is from an older key epoch.
    RejectedAuth = 6,
    /// A request seen before, or a clock more than two minutes off.
    RejectedReplay = 7,
    /// The relay is not on the PC's network.
    TargetNotOnLan = 8,
}

impl Status {
    pub fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Status::PacketSent,
            2 => Status::WaitingForBoot,
            3 => Status::HostAwake,
            4 => Status::TimedOut,
            5 => Status::RateLimited,
            6 => Status::RejectedAuth,
            7 => Status::RejectedReplay,
            8 => Status::TargetNotOnLan,
            _ => return None,
        })
    }

    /// Whether the relay sends nothing more for the request after this.
    pub fn is_final(self) -> bool {
        !matches!(self, Status::PacketSent | Status::WaitingForBoot)
    }

    /// Its name in JSON and across JNI.
    pub fn key(self) -> &'static str {
        match self {
            Status::PacketSent => "packet_sent",
            Status::WaitingForBoot => "waiting_for_boot",
            Status::HostAwake => "host_awake",
            Status::TimedOut => "timed_out",
            Status::RateLimited => "rate_limited",
            Status::RejectedAuth => "rejected_auth",
            Status::RejectedReplay => "rejected_replay",
            Status::TargetNotOnLan => "target_not_on_lan",
        }
    }
}

/// A relay's answer to a request, naming its nonce.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WakeStatus {
    pub status: Status,
    pub retry_after: u16,
    pub nonce: [u8; 16],
    /// Since the magic packets went out.
    pub elapsed_ms: u32,
}

impl WakeStatus {
    pub fn new(status: Status, nonce: [u8; 16]) -> Self {
        Self {
            status,
            retry_after: 0,
            nonce,
            elapsed_ms: 0,
        }
    }

    pub fn encode(&self) -> [u8; STATUS_BYTES] {
        let mut out = [0; STATUS_BYTES];
        out[0] = VERSION;
        out[1] = self.status as u8;
        out[2..4].copy_from_slice(&self.retry_after.to_le_bytes());
        out[4..20].copy_from_slice(&self.nonce);
        out[20..24].copy_from_slice(&self.elapsed_ms.to_le_bytes());
        out
    }

    /// A status of this version; a detail after it, which later versions may send, is skipped.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if !(STATUS_BYTES..=STATUS_MAX_BYTES).contains(&bytes.len()) || bytes[0] != VERSION {
            return None;
        }
        Some(Self {
            status: Status::from_byte(bytes[1])?,
            retry_after: u16::from_le_bytes([bytes[2], bytes[3]]),
            nonce: bytes[4..20].try_into().unwrap(),
            elapsed_ms: u32::from_le_bytes(bytes[20..24].try_into().unwrap()),
        })
    }
}

/// One of the relay's own IPv4 interfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interface {
    pub ip: Ipv4Addr,
    pub prefix: u8,
}

/// A private or link-local address: one a home network uses, never one on the internet.
pub fn is_lan(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

/// A unique-local (`fc00::/7`) or link-local (`fe80::/10`) IPv6 address: one a home
/// network uses, never one on the internet.
pub fn is_lan_v6(ip: Ipv6Addr) -> bool {
    ip.is_unique_local() || ip.is_unicast_link_local()
}

/// One of the relay's own IPv6 interfaces, with the scope id scoped sends leave by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ipv6Interface {
    pub ip: Ipv6Addr,
    pub prefix: u8,
    pub scope_id: u32,
}

impl Ipv6Interface {
    pub fn contains(&self, other: Ipv6Addr) -> bool {
        if !(1..=128).contains(&self.prefix) {
            return false;
        }
        let mask = u128::MAX
            .checked_shl(128 - u32::from(self.prefix))
            .unwrap_or(0);
        u128::from(self.ip) & mask == u128::from(other) & mask
    }
}

impl Interface {
    /// The subnet's directed broadcast, for a private subnet of a home network's size.
    pub fn broadcast(&self) -> Option<Ipv4Addr> {
        if !(8..=30).contains(&self.prefix) || !is_lan(self.ip) {
            return None;
        }
        let host_bits = u32::MAX >> self.prefix;
        Some(Ipv4Addr::from(u32::from(self.ip) | host_bits))
    }

    pub fn contains(&self, other: Ipv4Addr) -> bool {
        (1..=32).contains(&self.prefix) && {
            let mask = u32::MAX << (32 - u32::from(self.prefix));
            u32::from(self.ip) & mask == u32::from(other) & mask
        }
    }
}

/// Where an IPv4 burst may go: each broadcast address the PC registered that is the broadcast of a
/// private subnet this relay is on itself, and then the limited broadcast, which never leaves
/// the link. Nothing when the relay shares no such subnet with the PC: never a public address,
/// and never an address the request named. (The unicast to the PC's own registered address is
/// added by the relay itself, only on a subnet it shares; see [`Relay::handle_at_with_v6`].)
pub fn lan_destinations(registered: &[Ipv4Addr], interfaces: &[Interface]) -> Vec<SocketAddrV4> {
    let mut out: Vec<SocketAddrV4> = Vec::new();
    for broadcast in interfaces.iter().filter_map(Interface::broadcast) {
        let destination = SocketAddrV4::new(broadcast, WOL_PORT);
        if registered
            .iter()
            .take(MAX_BROADCASTS)
            .any(|r| *r == broadcast)
            && !out.contains(&destination)
            && out.len() < MAX_BROADCASTS
        {
            out.push(destination);
        }
    }
    if !out.is_empty() {
        out.push(SocketAddrV4::new(Ipv4Addr::BROADCAST, WOL_PORT));
    }
    out
}

fn scoped_v6_addrs(ip: Ipv6Addr, port: u16, interfaces: &[Ipv6Interface]) -> Vec<SocketAddrV6> {
    let mut out = Vec::new();
    for interface in interfaces {
        if !is_lan_v6(interface.ip)
            || !interface.contains(ip)
            || (ip.is_unicast_link_local() && interface.scope_id == 0)
        {
            continue;
        }
        let addr = SocketAddrV6::new(ip, port, 0, interface.scope_id);
        if !out.contains(&addr) {
            out.push(addr);
        }
    }
    // Only fall back to OS-routed unscoped ULA when no IPv6 interface list was supplied.
    if out.is_empty() && interfaces.is_empty() && ip.is_unique_local() {
        out.push(SocketAddrV6::new(ip, port, 0, 0));
    }
    out
}

/// TCP boot-probe targets for `address`: link-local IPv6 addresses require each matching
/// interface's `scope_id` because `connect()` with `sin6_scope_id == 0` fails with `EINVAL`.
pub fn probe_targets(
    address: IpAddr,
    port: u16,
    interfaces_v6: &[Ipv6Interface],
) -> Vec<SocketAddr> {
    match address {
        IpAddr::V4(ip) => vec![SocketAddr::V4(SocketAddrV4::new(ip, port))],
        IpAddr::V6(ip) if ip.is_unicast_link_local() => scoped_v6_addrs(ip, port, interfaces_v6)
            .into_iter()
            .map(SocketAddr::V6)
            .collect(),
        IpAddr::V6(ip) => {
            let scoped = if is_lan_v6(ip) {
                scoped_v6_addrs(ip, port, interfaces_v6)
            } else {
                vec![SocketAddrV6::new(ip, port, 0, 0)]
            };
            scoped.into_iter().map(SocketAddr::V6).collect()
        }
    }
}

/// Where an IPv6 burst may go, for a relay that knows its IPv6 interfaces ([`Ipv6Interface`]):
/// the PC's registered unique-local address as a unicast when the relay is on that site (or
/// lists no IPv6 interfaces, leaving the route to the OS), its link-local address as a unicast
/// scoped by each relay interface that contains it, and `ff02::1` scoped by each matching LAN
/// IPv6 interface (`scope_id != 0`). Nothing when no IPv6 LAN address matches, nothing public,
/// and never an address the request named.
pub fn lan_destinations_v6(
    unicast: Option<Ipv6Addr>,
    interfaces: &[Ipv6Interface],
) -> Vec<SocketAddrV6> {
    let mut out: Vec<SocketAddrV6> = Vec::new();
    let Some(ip) = unicast.filter(|ip| is_lan_v6(*ip)) else {
        return out;
    };
    let matched = scoped_v6_addrs(ip, WOL_PORT, interfaces);
    if matched.is_empty() {
        return out;
    }
    for destination in &matched {
        if out.len() >= MAX_BURST_DESTINATIONS {
            break;
        }
        if !out.contains(destination) {
            out.push(*destination);
        }
    }
    for destination in &matched {
        if out.len() >= MAX_BURST_DESTINATIONS {
            break;
        }
        let scope_id = destination.scope_id();
        if scope_id == 0 {
            continue;
        }
        let multicast = SocketAddrV6::new(
            Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1),
            WOL_PORT,
            0,
            scope_id,
        );
        if !out.contains(&multicast) {
            out.push(multicast);
        }
    }
    out
}

/// A MAC as the host and Nightjar write it: six hex pairs, with `:` or `-` or nothing between.
pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let digits: String = text
        .trim()
        .chars()
        .filter(|c| *c != ':' && *c != '-')
        .collect();
    parse_hex::<6>(&digits)
}

/// A network card's own address: not zero, not a group (multicast or broadcast) address.
pub fn is_unicast_mac(mac: &[u8; 6]) -> bool {
    *mac != [0; 6] && mac[0] & 1 == 0
}

pub fn magic_packet(mac: &[u8; 6]) -> [u8; MAGIC_BYTES] {
    let mut packet = [0xff; MAGIC_BYTES];
    for copy in packet[6..].as_chunks_mut::<6>().0 {
        *copy = *mac;
    }
    packet
}

/// The datagrams of one wake, at most [`MAX_BURST_PACKETS`] in both families together:
/// `packets` over IPv4, `packets_v6` over IPv6.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Burst {
    pub packets: Vec<(SocketAddrV4, [u8; MAGIC_BYTES])>,
    pub packets_v6: Vec<(SocketAddrV6, [u8; MAGIC_BYTES])>,
}

impl Burst {
    pub fn is_empty(&self) -> bool {
        self.packets.is_empty() && self.packets_v6.is_empty()
    }
}

fn burst_for<Destination: Copy>(
    macs: &[&[u8; 6]],
    destinations: &[Destination],
) -> Vec<(Destination, [u8; MAGIC_BYTES])> {
    let mut packets = Vec::new();
    for _ in 0..BURST_REPEATS {
        for mac in macs {
            for destination in destinations.iter().take(MAX_BURST_DESTINATIONS) {
                packets.push((*destination, magic_packet(mac)));
            }
        }
    }
    packets
}

pub fn burst(macs: &[[u8; 6]], destinations: &[SocketAddrV4]) -> Burst {
    burst_with_v6(macs, destinations, &[])
}

/// A burst over both families, bounded to [`MAX_BURST_PACKETS`] datagrams in all: the IPv6
/// packets give way first, so an IPv4-only burst is exactly what [`burst`] built before.
pub fn burst_with_v6(
    macs: &[[u8; 6]],
    destinations: &[SocketAddrV4],
    destinations_v6: &[SocketAddrV6],
) -> Burst {
    let macs: Vec<&[u8; 6]> = macs
        .iter()
        .filter(|mac| is_unicast_mac(mac))
        .take(MAX_MACS)
        .collect();
    let mut packets = burst_for(&macs, destinations);
    let mut packets_v6 = burst_for(&macs, destinations_v6);
    let total = packets.len() + packets_v6.len();
    if total > MAX_BURST_PACKETS {
        let excess = total - MAX_BURST_PACKETS;
        let trim_v6 = excess.min(packets_v6.len());
        packets_v6.truncate(packets_v6.len() - trim_v6);
        let trim_v4 = excess - trim_v6;
        if trim_v4 > 0 {
            packets.truncate(packets.len() - trim_v4);
        }
    }
    Burst {
        packets,
        packets_v6,
    }
}

/// What a relay keeps of a PC that enrolled it.
#[derive(Clone, PartialEq, Eq)]
pub struct Enrollment {
    pub target_id: String,
    pub target_name: String,
    pub epoch: u64,
    /// This relay's secret for the PC.
    pub secret: Key,
    pub macs: Vec<[u8; 6]>,
    /// The broadcast addresses of the PC's own subnets.
    pub broadcasts: Vec<Ipv4Addr>,
    /// The PC's address on its network, to see it come up and to wake it by unicast:
    /// a private/link-local IPv4, or a unique-local/link-local IPv6.
    pub address: Option<IpAddr>,
    pub http_port: u16,
    /// The devices the PC lets wake it.
    pub devices: Vec<DeviceId>,
}

impl fmt::Debug for Enrollment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Enrollment")
            .field("target_id", &self.target_id)
            .field("target_name", &self.target_name)
            .field("epoch", &self.epoch)
            .field("macs", &self.macs.len())
            .field("broadcasts", &self.broadcasts)
            .field("address", &self.address)
            .field("devices", &self.devices.len())
            .finish_non_exhaustive()
    }
}

impl Enrollment {
    pub fn device_secret(&self, device: &DeviceId) -> Key {
        device_secret(&self.secret, &self.target_id, device, self.epoch)
    }

    pub fn target_hash(&self) -> TargetHash {
        target_hash(&self.target_id)
    }

    /// Only what a relay may act on: unicast MACs, private broadcast and PC addresses, each
    /// list bounded.
    pub fn sanitized(mut self) -> Self {
        self.macs.retain(is_unicast_mac);
        self.macs.dedup();
        self.macs.truncate(MAX_MACS);
        self.broadcasts.retain(|ip| is_lan(*ip));
        self.broadcasts.dedup();
        self.broadcasts.truncate(MAX_BROADCASTS);
        self.address = self.address.filter(|ip| match ip {
            IpAddr::V4(ip) => is_lan(*ip),
            IpAddr::V6(ip) => is_lan_v6(*ip),
        });
        self.devices.dedup();
        self.devices.truncate(MAX_DEVICES);
        self
    }
}

/// What a relay does with an authenticated datagram.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Nothing, not even an answer.
    Silent,
    Reply(WakeStatus),
    /// Send the burst once, then the reply.
    Wake {
        reply: WakeStatus,
        burst: Burst,
    },
}

struct Seen {
    nonce: [u8; 16],
    device: DeviceId,
    from: SocketAddr,
    /// Monotonic time (ms) after which the request could no longer pass the clock check.
    until_ms: crate::Millis,
    status: WakeStatus,
    resends: u8,
}

const BURST_GAP_MS: crate::Millis = BURST_GAP_SECONDS * 1_000;
const BURST_WINDOW_MS: crate::Millis = BURST_WINDOW_SECONDS * 1_000;

/// A relay's memory of requests and bursts.
#[derive(Default)]
pub struct Relay {
    seen: VecDeque<Seen>,
    bursts: HashMap<(DeviceId, TargetHash), VecDeque<crate::Millis>>,
    target_bursts: HashMap<TargetHash, VecDeque<crate::Millis>>,
}

impl Relay {
    pub fn new() -> Self {
        Self::default()
    }

    /// Decides on `payload`, a [`crate::wire::Kind::WakeRequest`] that came over the path of
    /// `device` from `from`, for `enrollment`, at unix time `now`, on a relay with `interfaces`.
    pub fn handle(
        &mut self,
        enrollment: &Enrollment,
        device: &DeviceId,
        from: SocketAddr,
        payload: &[u8],
        now: u64,
        interfaces: &[Interface],
    ) -> Decision {
        self.handle_at(
            enrollment,
            device,
            from,
            payload,
            now,
            now.saturating_mul(1_000),
            interfaces,
        )
    }

    /// Like [`Self::handle`], separating wall-clock `unix_now` (used strictly for
    /// [`WakeRequest::time`] skew checks) from monotonic `mono_now_ms` (used for replay expiry
    /// and burst rate-limit windows so backward NTP/wall-clock jumps never wedge or panic).
    #[allow(clippy::too_many_arguments)]
    pub fn handle_at(
        &mut self,
        enrollment: &Enrollment,
        device: &DeviceId,
        from: SocketAddr,
        payload: &[u8],
        unix_now: u64,
        mono_now_ms: crate::Millis,
        interfaces: &[Interface],
    ) -> Decision {
        self.handle_at_with_v6(
            enrollment,
            device,
            from,
            payload,
            unix_now,
            mono_now_ms,
            interfaces,
            &[],
        )
    }

    /// Like [`Self::handle_at`], with the relay's IPv6 interfaces ([`Ipv6Interface`]) for the
    /// IPv6 unicast and scoped `ff02::1` destinations; empty means none are known, and the
    /// IPv6 unicast to a unique-local PC address still goes by OS routing.
    #[allow(clippy::too_many_arguments)]
    pub fn handle_at_with_v6(
        &mut self,
        enrollment: &Enrollment,
        device: &DeviceId,
        from: SocketAddr,
        payload: &[u8],
        unix_now: u64,
        mono_now_ms: crate::Millis,
        interfaces: &[Interface],
        interfaces_v6: &[Ipv6Interface],
    ) -> Decision {
        let Some(request) = WakeRequest::parse(payload) else {
            return Decision::Silent;
        };
        let reply = |status| WakeStatus::new(status, request.nonce);
        let authentic = enrollment.devices.contains(device)
            && WakeRequest::signed_by(payload, &enrollment.device_secret(device))
            && request.device == *device
            && request.target == enrollment.target_hash()
            && request.epoch == enrollment.epoch;
        if !authentic {
            return Decision::Reply(reply(Status::RejectedAuth));
        }
        if unix_now.abs_diff(request.time) > CLOCK_SKEW_SECONDS {
            return Decision::Reply(reply(Status::RejectedReplay));
        }
        self.forget(mono_now_ms);
        if let Some(seen) = self
            .seen
            .iter_mut()
            .find(|seen| seen.nonce == request.nonce)
        {
            // The same device asking again from where it asked: its answer was lost. Anyone or
            // anywhere else: a replay.
            if seen.device != *device || seen.from != from {
                return Decision::Reply(reply(Status::RejectedReplay));
            }
            if seen.resends >= MAX_RESENDS {
                return Decision::Silent;
            }
            seen.resends += 1;
            return Decision::Reply(seen.status);
        }
        // Forgetting a fresh nonce would let its request through again, so a full memory refuses:
        // the device's own share first, then the whole.
        let own = self.seen.iter().filter(|seen| seen.device == *device);
        let full = if own.clone().count() >= REPLAY_ENTRIES_PER_DEVICE {
            own.map(|seen| seen.until_ms).min()
        } else if self.seen.len() >= REPLAY_ENTRIES {
            self.seen.iter().map(|seen| seen.until_ms).min()
        } else {
            None
        };
        if let Some(wait_ms) = full {
            let mut status = reply(Status::RateLimited);
            status.retry_after = retry(wait_ms.saturating_sub(mono_now_ms).div_ceil(1_000));
            return Decision::Reply(status);
        }
        let key = (*device, request.target);
        let mut destinations = lan_destinations(&enrollment.broadcasts, interfaces);
        // The PC's own registered address as a unicast, in addition to the broadcasts: the
        // address is the PC's, never the requester's, and only on a LAN subnet this relay is on.
        if let Some(IpAddr::V4(addr)) = enrollment.address
            && is_lan(addr)
            && interfaces
                .iter()
                .any(|interface| is_lan(interface.ip) && interface.contains(addr))
        {
            let unicast = SocketAddrV4::new(addr, WOL_PORT);
            if !destinations.contains(&unicast) {
                destinations.push(unicast);
            }
            let limited = SocketAddrV4::new(Ipv4Addr::BROADCAST, WOL_PORT);
            if !destinations.contains(&limited) {
                destinations.push(limited);
            }
        }
        let destinations_v6 = lan_destinations_v6(
            match enrollment.address {
                Some(IpAddr::V6(ip)) => Some(ip),
                _ => None,
            },
            interfaces_v6,
        );
        let burst = burst_with_v6(&enrollment.macs, &destinations, &destinations_v6);
        let decision = if let Some(wait) = self.limited(&key, mono_now_ms) {
            let mut status = reply(Status::RateLimited);
            status.retry_after = wait;
            Decision::Reply(status)
        } else if burst.is_empty() {
            Decision::Reply(reply(Status::TargetNotOnLan))
        } else {
            self.take(&key, mono_now_ms);
            Decision::Wake {
                reply: reply(Status::PacketSent),
                burst,
            }
        };
        let status = match &decision {
            Decision::Reply(status) | Decision::Wake { reply: status, .. } => *status,
            Decision::Silent => unreachable!("a decision above always answers"),
        };
        let ttl_secs = request
            .time
            .saturating_add(CLOCK_SKEW_SECONDS + 1)
            .saturating_sub(unix_now)
            .max(1);
        self.seen.push_back(Seen {
            nonce: request.nonce,
            device: *device,
            from,
            until_ms: mono_now_ms.saturating_add(ttl_secs.saturating_mul(1_000)),
            status,
            resends: 0,
        });
        decision
    }

    /// The LAN disappeared between planning and sending. A retry of the request
    /// must receive the same failure even if the first answer was lost.
    pub(crate) fn burst_failed(&mut self, nonce: [u8; 16]) -> WakeStatus {
        let reply = WakeStatus::new(Status::TargetNotOnLan, nonce);
        if let Some(seen) = self.seen.iter_mut().find(|seen| seen.nonce == nonce) {
            seen.status = reply;
        }
        reply
    }

    fn forget(&mut self, mono_now_ms: crate::Millis) {
        self.seen.retain(|seen| mono_now_ms < seen.until_ms);
        let recent = |times: &mut VecDeque<crate::Millis>| {
            times.retain(|at| mono_now_ms.saturating_sub(*at) < BURST_WINDOW_MS);
            !times.is_empty()
        };
        self.bursts.retain(|_, times| recent(times));
        self.target_bursts.retain(|_, times| recent(times));
    }

    /// Seconds until another burst for `key` may go, when one may not now.
    fn limited(&self, key: &(DeviceId, TargetHash), mono_now_ms: crate::Millis) -> Option<u16> {
        let wait = |times: Option<&VecDeque<crate::Millis>>, most: usize| -> Option<u64> {
            let times = times?;
            let last = *times.back()?;
            // A non-monotonic caller counts as no time passed.
            let since = mono_now_ms.saturating_sub(last);
            if since < BURST_GAP_MS || mono_now_ms < last {
                return Some(BURST_GAP_MS.saturating_sub(since).div_ceil(1_000));
            }
            let recent: Vec<crate::Millis> = times
                .iter()
                .copied()
                .filter(|at| mono_now_ms.saturating_sub(*at) < BURST_WINDOW_MS)
                .collect();
            (recent.len() >= most).then(|| {
                BURST_WINDOW_MS
                    .saturating_sub(mono_now_ms.saturating_sub(recent[0]))
                    .div_ceil(1_000)
            })
        };
        wait(self.bursts.get(key), BURSTS_PER_WINDOW)
            .or_else(|| wait(self.target_bursts.get(&key.1), TARGET_BURSTS_PER_WINDOW))
            .map(retry)
    }

    fn take(&mut self, key: &(DeviceId, TargetHash), mono_now_ms: crate::Millis) {
        self.bursts.entry(*key).or_default().push_back(mono_now_ms);
        self.target_bursts
            .entry(key.1)
            .or_default()
            .push_back(mono_now_ms);
    }
}

fn retry(seconds: u64) -> u16 {
    u16::try_from(seconds.max(1)).unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod sim_tests;
