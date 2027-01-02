//! One-shot automatic PC discovery for Samsung Tizen TVs.
//!
//! Runs two complementary discovery paths at the same time in a single bounded pass
//! (never polling repeatedly in the background):
//!
//! 1. **mDNS (`_nvstream._tcp.local.`)** over UDP (`224.0.0.251:5353`) when the TV's
//!    `tizentvwasm.SocketsManager` allows IPv4 multicast (`so_reuseaddr` + `ip_add_membership`),
//!    falling back to an ephemeral UDP socket with RFC 6762 §5.4 `QU=1` (unicast reply)
//!    when port 5353 or multicast join is blocked on a TV model.
//! 2. **Small-group `/24` subnet `/serverinfo` scan** on port `47989` derived from the TV's
//!    own IPv4 address (`webapis.network.getIp()`), stepped in small non-blocking batches
//!    with short connect/read timeouts and strictly capped at [`MAX_SUBNET_HOSTS`] (254).

use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, Read};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use nightjar_policy::http::ServerInfo;
use serde::{Deserialize, Serialize};

use crate::net_http::{csprng_fill, csprng_uuid_v4, read_http_response};
use crate::platform::{
    POLL_ERR, POLL_HUP, POLL_IN, POLL_OUT, SocketFamily, SocketHandle, SocketKind, TizenSockets,
};

/// Hard upper bound on subnet addresses probed in a single discovery pass.
pub const MAX_SUBNET_HOSTS: usize = 254;
/// Standard GameStream / Rubylight HTTP port for `/serverinfo`.
pub const DEFAULT_DISCOVERY_PORT: u16 = 47989;
/// Default number of concurrent non-blocking TCP connects per step.
pub const DEFAULT_BATCH_SIZE: usize = 16;
/// Short connect timeout per small group (ms).
pub const DEFAULT_CONNECT_TIMEOUT_MS: u32 = 250;
/// Short HTTP `/serverinfo` read timeout after TCP connect succeeds (ms).
pub const DEFAULT_HTTP_TIMEOUT_MS: u32 = 300;
/// IPv4 mDNS multicast group (`224.0.0.251`).
pub const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// Standard mDNS UDP port.
pub const MDNS_PORT: u16 = 5353;

const MDNS_SERVICE_LOWER: &str = "_nvstream._tcp.local";

/// Generates a fresh 16-hex-char probe unique ID from the system CSPRNG.
fn csprng_probe_unique_id() -> Option<String> {
    let mut b = [0u8; 8];
    csprng_fill(&mut b).ok()?;
    Some(format!(
        "{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]
    ))
}

/// Configuration passed from JS to `nj_discover_start`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct DiscoveryConfig {
    pub local_ip: Option<String>,
    pub http_port: Option<u16>,
    pub batch_size: Option<usize>,
    pub connect_timeout_ms: Option<u32>,
    pub mdns_enabled: Option<bool>,
    /// Q7 switch (`tizen-tv-quirks.js`): try binding UDP :5353 + multicast before ephemeral QU=1.
    pub mdns_bind_5353: Option<bool>,
    pub mdns_port: Option<u16>,
    pub max_hosts: Option<usize>,
    /// Explicit test-only opt-in to scan loopback (`127.0.0.0/24`). Always `false` in production.
    pub allow_loopback: Option<bool>,
}

/// One discovered Rubylight / GameStream PC verified via `/serverinfo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiscoveredHost {
    pub host: String,
    pub hostname: String,
    pub http_port: u16,
    pub https_port: u16,
    pub current_game: i32,
    pub source: String,
}

/// Incremental result returned by each `nj_discover_step` call.
#[derive(Debug, Clone, Serialize)]
pub struct DiscoveryStepResult {
    pub done: bool,
    pub scanned: usize,
    pub total: usize,
    pub mdns_mode: String,
    pub newly_found: Vec<DiscoveredHost>,
}

/// Candidate parsed from an mDNS response packet before `/serverinfo` confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdnsCandidate {
    pub instance_name: String,
    pub ip: Ipv4Addr,
    pub http_port: u16,
}

/// Generates the bounded `/24` peer address list for `local_ip`, skipping `local_ip`
/// itself and never returning more than [`MAX_SUBNET_HOSTS`] (254) entries.
///
/// Strictly refuses public/routable IPv4 addresses (RFC 1918 private networks only:
/// `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`). Loopback (`127.0.0.0/8`) is allowed
/// ONLY when `allow_loopback` is explicitly `true` for isolated local tests.
pub fn subnet_candidates(
    local_ip: Ipv4Addr,
    max_hosts: usize,
    allow_loopback: bool,
) -> Vec<Ipv4Addr> {
    let allowed = local_ip.is_private() || (allow_loopback && local_ip.is_loopback());
    if !allowed {
        return Vec::new();
    }
    let [a, b, c, self_last] = local_ip.octets();
    let limit = max_hosts.min(MAX_SUBNET_HOSTS);
    let mut out = Vec::with_capacity(limit);
    for last in 1u8..=254u8 {
        if last == self_last {
            continue;
        }
        if out.len() >= limit {
            break;
        }
        out.push(Ipv4Addr::new(a, b, c, last));
    }
    out
}

/// Encodes a standard RFC 6762 mDNS PTR query for `_nvstream._tcp.local.`.
pub fn build_mdns_ptr_query(unicast_reply: bool) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(48);
    // Header: ID=0, Flags=0 (standard query), QDCOUNT=1, AN/NS/AR=0.
    pkt.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in ["_nvstream", "_tcp", "local"] {
        pkt.push(label.len() as u8);
        pkt.extend_from_slice(label.as_bytes());
    }
    pkt.push(0); // Root label
    pkt.extend_from_slice(&12u16.to_be_bytes()); // QTYPE = PTR
    let qclass: u16 = if unicast_reply { 0x8001 } else { 0x0001 }; // IN | QU
    pkt.extend_from_slice(&qclass.to_be_bytes());
    pkt
}

/// Decodes a DNS name at `offset` (handling RFC 1035 compression pointers safely).
fn decode_dns_name(packet: &[u8], mut offset: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut end_offset = None;
    let mut jumps = 0u8;

    loop {
        let &len = packet.get(offset)?;
        if len == 0 {
            if end_offset.is_none() {
                end_offset = Some(offset + 1);
            }
            break;
        }
        if (len & 0xC0) == 0xC0 {
            let &lo = packet.get(offset + 1)?;
            let ptr = (usize::from(len & 0x3F) << 8) | usize::from(lo);
            if ptr >= packet.len() || jumps >= 16 {
                return None;
            }
            if end_offset.is_none() {
                end_offset = Some(offset + 2);
            }
            offset = ptr;
            jumps += 1;
            continue;
        }
        if (len & 0xC0) != 0 {
            return None;
        }
        let n = usize::from(len);
        let start = offset + 1;
        let end = start.checked_add(n)?;
        let slice = packet.get(start..end)?;
        labels.push(String::from_utf8_lossy(slice).into_owned());
        offset = end;
    }

    Some((labels.join("."), end_offset.unwrap_or(offset)))
}

/// Parses an mDNS response packet and extracts any `_nvstream._tcp.local.` hosts.
pub fn parse_mdns_response(packet: &[u8], default_port: u16) -> Vec<MdnsCandidate> {
    if packet.len() < 12 {
        return Vec::new();
    }
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    // Must be a DNS response (QR bit set).
    if (flags & 0x8000) == 0 {
        return Vec::new();
    }
    let qdcount = usize::from(u16::from_be_bytes([packet[4], packet[5]]));
    let ancount = usize::from(u16::from_be_bytes([packet[6], packet[7]]));
    let nscount = usize::from(u16::from_be_bytes([packet[8], packet[9]]));
    let arcount = usize::from(u16::from_be_bytes([packet[10], packet[11]]));
    let total_rrs = ancount.saturating_add(nscount).saturating_add(arcount);

    let mut offset = 12usize;
    for _ in 0..qdcount {
        let Some((_, next)) = decode_dns_name(packet, offset) else {
            return Vec::new();
        };
        if next + 4 > packet.len() {
            return Vec::new();
        }
        offset = next + 4;
    }

    let mut ptr_instances: Vec<String> = Vec::new();
    let mut srv_records: HashMap<String, (String, u16)> = HashMap::new();
    let mut a_records: HashMap<String, Ipv4Addr> = HashMap::new();

    for _ in 0..total_rrs {
        let Some((rr_name, next)) = decode_dns_name(packet, offset) else {
            break;
        };
        if next + 10 > packet.len() {
            break;
        }
        let rtype = u16::from_be_bytes([packet[next], packet[next + 1]]);
        let rdlength = usize::from(u16::from_be_bytes([packet[next + 8], packet[next + 9]]));
        let rdata_start = next + 10;
        let Some(rdata_end) = rdata_start.checked_add(rdlength) else {
            break;
        };
        if rdata_end > packet.len() {
            break;
        }
        let rr_lower = rr_name.to_ascii_lowercase();
        match rtype {
            // PTR
            12 if rr_lower == MDNS_SERVICE_LOWER => {
                if let Some((target, _)) = decode_dns_name(packet, rdata_start) {
                    ptr_instances.push(target);
                }
            }
            // SRV
            33 if rdlength >= 6 => {
                let port = u16::from_be_bytes([packet[rdata_start + 4], packet[rdata_start + 5]]);
                if let Some((target, _)) = decode_dns_name(packet, rdata_start + 6) {
                    srv_records.insert(rr_lower, (target.to_ascii_lowercase(), port));
                }
            }
            // A
            1 if rdlength == 4 => {
                let ip = Ipv4Addr::new(
                    packet[rdata_start],
                    packet[rdata_start + 1],
                    packet[rdata_start + 2],
                    packet[rdata_start + 3],
                );
                if !ip.is_unspecified() && !ip.is_multicast() {
                    a_records.insert(rr_lower, ip);
                }
            }
            _ => {}
        }
        offset = rdata_end;
    }

    let mut out = Vec::new();
    let mut seen_ips = HashSet::new();
    // Match PTR -> SRV -> A first, then any standalone `_nvstream._tcp.local` SRV -> A.
    let mut instances: Vec<String> = ptr_instances;
    for key in srv_records.keys() {
        if key.ends_with(MDNS_SERVICE_LOWER) && !instances.iter().any(|x| x.eq_ignore_ascii_case(key)) {
            instances.push(key.clone());
        }
    }
    for inst in instances {
        let key = inst.to_ascii_lowercase();
        if let Some((target, port)) = srv_records.get(&key) {
            if let Some(&ip) = a_records.get(target) {
                let resolved_port = if *port == 0 { default_port } else { *port };
                if seen_ips.insert((ip, resolved_port)) {
                    out.push(MdnsCandidate {
                        instance_name: inst,
                        ip,
                        http_port: resolved_port,
                    });
                }
            }
        }
    }
    out
}

/// Short-timeout reader over a single connected [`TizenSockets`] TCP handle.
struct BoundedSocketReader<'a, S: TizenSockets> {
    sockets: &'a mut S,
    handle: SocketHandle,
    timeout_ms: i32,
}

impl<S: TizenSockets> Read for BoundedSocketReader<'_, S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.sockets.recv(self.handle, buf) {
            Ok(n) => Ok(n),
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                if !self.sockets.poll_readable(self.handle, self.timeout_ms)? {
                    return Err(ErrorKind::TimedOut.into());
                }
                self.sockets.recv(self.handle, buf)
            }
            Err(err) => Err(err),
        }
    }
}

/// Queries `GET /serverinfo` on an already-connected non-blocking TCP handle.
fn query_serverinfo_on_handle<S: TizenSockets>(
    sockets: &mut S,
    handle: SocketHandle,
    ip: Ipv4Addr,
    http_port: u16,
    source: &str,
) -> Option<DiscoveredHost> {
    let unique_id = csprng_probe_unique_id()?;
    let uuid = csprng_uuid_v4().ok()?;
    let req = format!(
        "GET /serverinfo?uniqueid={unique_id}&uuid={uuid} HTTP/1.1\r\n\
         Host: {ip}:{http_port}\r\nUser-Agent: Nightjar\r\nConnection: close\r\n\r\n"
    );
    let bytes = req.as_bytes();
    let mut written = 0usize;
    while written < bytes.len() {
        match sockets.send(handle, &bytes[written..]) {
            Ok(0) => return None,
            Ok(n) => written += n,
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                let revents = sockets
                    .poll_many(&[(handle, POLL_OUT)], DEFAULT_HTTP_TIMEOUT_MS as i32)
                    .ok()?;
                if (revents.first().copied().unwrap_or(0) & POLL_OUT) == 0 {
                    return None;
                }
            }
            Err(_) => return None,
        }
    }

    let mut reader = BoundedSocketReader {
        sockets,
        handle,
        timeout_ms: DEFAULT_HTTP_TIMEOUT_MS as i32,
    };
    let resp = read_http_response(&mut reader, 64 * 1024).ok()?;
    if !(200..=299).contains(&resp.status) {
        return None;
    }
    let xml = String::from_utf8(resp.body).ok()?;
    let info = ServerInfo::parse(&xml, http_port).ok()?;
    let hostname = info.hostname.trim();
    Some(DiscoveredHost {
        host: ip.to_string(),
        hostname: if hostname.is_empty() {
            ip.to_string()
        } else {
            hostname.to_owned()
        },
        http_port,
        https_port: info.https_port,
        current_game: info.current_game,
        source: source.to_owned(),
    })
}

/// Probes one specific IP:port via TCP + `/serverinfo` with a short connect timeout.
fn probe_single_host<S: TizenSockets>(
    sockets: &mut S,
    ip: Ipv4Addr,
    http_port: u16,
    connect_timeout_ms: u32,
    source: &str,
) -> Option<DiscoveredHost> {
    let handle = sockets
        .create(SocketFamily::Ipv4, SocketKind::Tcp, true)
        .ok()?;
    let addr = SocketAddr::new(IpAddr::V4(ip), http_port);
    let connected = match sockets.connect(handle, addr) {
        Ok(()) => true,
        Err(err) if err.kind() == ErrorKind::WouldBlock => {
            match sockets.poll_many(&[(handle, POLL_OUT)], connect_timeout_ms as i32) {
                Ok(rev) => {
                    let ev = rev.first().copied().unwrap_or(0);
                    (ev & POLL_OUT) != 0
                        && (ev & (POLL_ERR | POLL_HUP)) == 0
                        && sockets.socket_error(handle).unwrap_or(1) == 0
                }
                Err(_) => false,
            }
        }
        Err(_) => false,
    };
    let found = if connected {
        query_serverinfo_on_handle(sockets, handle, ip, http_port, source)
    } else {
        None
    };
    let _ = sockets.close(handle);
    found
}

/// One-shot incremental discovery session (mDNS + bounded `/24` subnet scan).
pub struct DiscoverySession<S: TizenSockets> {
    sockets: S,
    http_port: u16,
    batch_size: usize,
    connect_timeout_ms: u32,
    candidates: Vec<Ipv4Addr>,
    cursor: usize,
    mdns_sock: Option<SocketHandle>,
    mdns_mode: String,
    mdns_final_drain_done: bool,
    seen: HashSet<(Ipv4Addr, u16)>,
    done: bool,
}

impl<S: TizenSockets> DiscoverySession<S> {
    pub fn start(mut sockets: S, cfg: &DiscoveryConfig) -> Self {
        let http_port = cfg.http_port.unwrap_or(DEFAULT_DISCOVERY_PORT);
        let batch_size = cfg.batch_size.unwrap_or(DEFAULT_BATCH_SIZE).clamp(1, 32);
        let connect_timeout_ms = cfg
            .connect_timeout_ms
            .unwrap_or(DEFAULT_CONNECT_TIMEOUT_MS)
            .clamp(50, 1000);
        let max_hosts = cfg.max_hosts.unwrap_or(MAX_SUBNET_HOSTS).min(MAX_SUBNET_HOSTS);
        let allow_loopback = cfg.allow_loopback.unwrap_or(false);
        let candidates = cfg
            .local_ip
            .as_deref()
            .and_then(|s| s.trim().parse::<Ipv4Addr>().ok())
            .map(|ip| subnet_candidates(ip, max_hosts, allow_loopback))
            .unwrap_or_default();

        let (mdns_sock, mdns_mode) = if cfg.mdns_enabled.unwrap_or(true) {
            let mdns_port = cfg.mdns_port.unwrap_or(MDNS_PORT);
            let try_bind_5353 = cfg.mdns_bind_5353.unwrap_or(true);
            open_mdns_socket(&mut sockets, mdns_port, try_bind_5353)
        } else {
            (None, "disabled".to_owned())
        };

        let done = candidates.is_empty() && mdns_sock.is_none();
        Self {
            sockets,
            http_port,
            batch_size,
            connect_timeout_ms,
            candidates,
            cursor: 0,
            mdns_sock,
            mdns_mode,
            mdns_final_drain_done: false,
            seen: HashSet::new(),
            done,
        }
    }

    /// Runs one small batch of subnet probes alongside mDNS packet draining.
    /// `now_ms` is a monotonic millisecond timestamp from JS (`performance.now()`).
    pub fn step(&mut self, now_ms: u64) -> DiscoveryStepResult {
        if self.done {
            return DiscoveryStepResult {
                done: true,
                scanned: self.cursor,
                total: self.candidates.len(),
                mdns_mode: self.mdns_mode.clone(),
                newly_found: Vec::new(),
            };
        }

        let mut newly_found = Vec::new();

        // 1. Drain any mDNS answers that arrived since the previous step.
        self.drain_mdns(&mut newly_found);

        // 2. Probe the next small group of `/24` addresses concurrently.
        if self.cursor < self.candidates.len() {
            let end = (self.cursor + self.batch_size).min(self.candidates.len());
            let batch: Vec<Ipv4Addr> = self.candidates[self.cursor..end].to_vec();
            self.cursor = end;
            self.probe_batch(&batch, now_ms, &mut newly_found);
            self.drain_mdns(&mut newly_found);
        } else if let Some(msock) = self.mdns_sock {
            // One short final mDNS wait after all subnet batches finish, then stop.
            if !self.mdns_final_drain_done {
                self.mdns_final_drain_done = true;
                let _ = self.sockets.poll_readable(msock, 120);
                self.drain_mdns(&mut newly_found);
            }
            self.stop();
        }

        if self.cursor >= self.candidates.len() && (self.mdns_sock.is_none() || self.mdns_final_drain_done) {
            self.stop();
        }

        DiscoveryStepResult {
            done: self.done,
            scanned: self.cursor,
            total: self.candidates.len(),
            mdns_mode: self.mdns_mode.clone(),
            newly_found,
        }
    }

    /// Cancels discovery immediately and closes any open mDNS socket.
    pub fn stop(&mut self) {
        if let Some(msock) = self.mdns_sock.take() {
            let _ = self.sockets.close(msock);
        }
        self.done = true;
    }

    fn drain_mdns(&mut self, out: &mut Vec<DiscoveredHost>) {
        let Some(msock) = self.mdns_sock else {
            return;
        };
        let mut buf = [0u8; 2048];
        let mut candidates = Vec::new();
        for _ in 0..16 {
            match self.sockets.recv_from(msock, &mut buf) {
                Ok((n, _peer)) if n > 0 => {
                    candidates.extend(parse_mdns_response(&buf[..n], self.http_port));
                }
                _ => break,
            }
        }
        for cand in candidates {
            if self.seen.contains(&(cand.ip, cand.http_port)) {
                continue;
            }
            if let Some(found) = probe_single_host(
                &mut self.sockets,
                cand.ip,
                cand.http_port,
                self.connect_timeout_ms,
                "mdns",
            ) {
                self.seen.insert((cand.ip, cand.http_port));
                out.push(found);
            }
        }
    }

    fn probe_batch(&mut self, batch: &[Ipv4Addr], _now_ms: u64, out: &mut Vec<DiscoveredHost>) {
        let mut pending: Vec<(Ipv4Addr, SocketHandle)> = Vec::with_capacity(batch.len());
        let mut ready: Vec<(Ipv4Addr, SocketHandle)> = Vec::new();

        for &ip in batch {
            if self.seen.contains(&(ip, self.http_port)) {
                continue;
            }
            let Ok(handle) = self
                .sockets
                .create(SocketFamily::Ipv4, SocketKind::Tcp, true)
            else {
                continue;
            };
            match self
                .sockets
                .connect(handle, SocketAddr::new(IpAddr::V4(ip), self.http_port))
            {
                Ok(()) => ready.push((ip, handle)),
                Err(err) if err.kind() == ErrorKind::WouldBlock => pending.push((ip, handle)),
                Err(_) => {
                    let _ = self.sockets.close(handle);
                }
            }
        }

        // Poll all pending non-blocking connects (plus mDNS socket if open) together
        // within a bounded time budget.
        let mut remaining_ms = self.connect_timeout_ms as i32;
        let max_rounds = 4;
        for _ in 0..max_rounds {
            if pending.is_empty() || remaining_ms <= 0 {
                break;
            }
            let mut poll_list: Vec<(SocketHandle, u16)> =
                pending.iter().map(|&(_, h)| (h, POLL_OUT)).collect();
            let mdns_slot = if let Some(msock) = self.mdns_sock {
                poll_list.push((msock, POLL_IN));
                Some(poll_list.len() - 1)
            } else {
                None
            };
            let slice_ms = remaining_ms.min(80);
            let Ok(revents) = self.sockets.poll_many(&poll_list, slice_ms) else {
                break;
            };
            remaining_ms -= slice_ms;

            let mut still_pending = Vec::new();
            let mut any_settled = false;
            for (idx, (ip, handle)) in pending.into_iter().enumerate() {
                let ev = revents.get(idx).copied().unwrap_or(0);
                if ev == 0 {
                    still_pending.push((ip, handle));
                } else {
                    any_settled = true;
                    let ok = (ev & POLL_OUT) != 0
                        && (ev & (POLL_ERR | POLL_HUP)) == 0
                        && self.sockets.socket_error(handle).unwrap_or(1) == 0;
                    if ok {
                        ready.push((ip, handle));
                    } else {
                        let _ = self.sockets.close(handle);
                    }
                }
            }
            pending = still_pending;
            if let Some(m_idx) = mdns_slot {
                if (revents.get(m_idx).copied().unwrap_or(0) & POLL_IN) != 0 {
                    self.drain_mdns(out);
                }
            }
            if !any_settled && remaining_ms <= 0 {
                break;
            }
        }

        // Close any connects that timed out.
        for (_, handle) in pending {
            let _ = self.sockets.close(handle);
        }

        // Query `/serverinfo` on each connected peer and close the socket immediately.
        for (ip, handle) in ready {
            if !self.seen.contains(&(ip, self.http_port)) {
                if let Some(found) =
                    query_serverinfo_on_handle(&mut self.sockets, handle, ip, self.http_port, "subnet")
                {
                    self.seen.insert((ip, self.http_port));
                    out.push(found);
                }
            }
            let _ = self.sockets.close(handle);
        }
    }
}

impl<S: TizenSockets> Drop for DiscoverySession<S> {
    fn drop(&mut self) {
        self.stop();
    }
}

fn open_mdns_socket<S: TizenSockets>(
    sockets: &mut S,
    mdns_port: u16,
    try_bind_5353: bool,
) -> (Option<SocketHandle>, String) {
    let query = build_mdns_ptr_query(true);
    let target = SocketAddr::new(IpAddr::V4(MDNS_GROUP), mdns_port);

    // Path 1: bind UDP :5353 with SO_REUSEADDR + join IPv4 multicast 224.0.0.251.
    if try_bind_5353 {
        if let Ok(sock) = sockets.create(SocketFamily::Ipv4, SocketKind::Udp, true) {
            let bound = sockets.set_reuse_addr(sock).is_ok()
                && sockets
                    .bind(sock, SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), mdns_port))
                    .is_ok()
                && sockets
                    .join_multicast_v4(sock, MDNS_GROUP, Ipv4Addr::UNSPECIFIED)
                    .is_ok();
            if bound && sockets.send_to(sock, &query, target).is_ok() {
                return (Some(sock), "multicast".to_owned());
            }
            let _ = sockets.close(sock);
        }
    }

    // Path 2: ephemeral UDP port with QU=1 one-shot query (works even when port 5353
    // is held by system avahi/mdnsd without SO_REUSEPORT or multicast join is denied).
    if let Ok(sock) = sockets.create(SocketFamily::Ipv4, SocketKind::Udp, true) {
        let ok = sockets
            .bind(sock, SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0))
            .is_ok()
            && sockets.send_to(sock, &query, target).is_ok();
        if ok {
            return (Some(sock), "unicast-qu".to_owned());
        }
        let _ = sockets.close(sock);
    }

    (None, "unavailable".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io;

    #[test]
    fn subnet_candidates_private_only_and_capped_at_254() {
        let list = subnet_candidates(Ipv4Addr::new(192, 168, 1, 42), 500, false);
        assert_eq!(list.len(), 253);
        assert!(list.len() <= MAX_SUBNET_HOSTS);
        assert!(!list.contains(&Ipv4Addr::new(192, 168, 1, 42)));
        assert!(list.contains(&Ipv4Addr::new(192, 168, 1, 1)));
        assert!(list.contains(&Ipv4Addr::new(192, 168, 1, 254)));

        // Private 10.x and 172.16.x work.
        assert_eq!(subnet_candidates(Ipv4Addr::new(10, 0, 0, 5), 10, false).len(), 10);
        assert_eq!(subnet_candidates(Ipv4Addr::new(172, 20, 1, 5), 10, false).len(), 10);

        // Public routable IPv4, link-local, multicast, unspecified, and default loopback MUST return 0!
        assert!(subnet_candidates(Ipv4Addr::new(8, 8, 8, 8), 254, false).is_empty());
        assert!(subnet_candidates(Ipv4Addr::new(1, 1, 1, 1), 254, false).is_empty());
        assert!(subnet_candidates(Ipv4Addr::new(203, 0, 113, 10), 254, false).is_empty());
        assert!(subnet_candidates(Ipv4Addr::new(169, 254, 1, 10), 254, false).is_empty());
        assert!(subnet_candidates(Ipv4Addr::UNSPECIFIED, 254, false).is_empty());
        assert!(subnet_candidates(Ipv4Addr::new(224, 0, 0, 1), 254, false).is_empty());
        assert!(subnet_candidates(Ipv4Addr::new(127, 0, 0, 1), 254, false).is_empty());

        // Loopback is allowed ONLY when explicitly requested by local tests.
        assert_eq!(subnet_candidates(Ipv4Addr::new(127, 0, 0, 1), 50, true).len(), 50);
    }

    #[test]
    fn mdns_query_and_compressed_response_roundtrip() {
        let query = build_mdns_ptr_query(true);
        assert_eq!(query[5], 1); // QDCOUNT=1
        assert_eq!(&query[query.len() - 4..], &[0x00, 0x0C, 0x80, 0x01]);

        // Craft an mDNS response with PTR, SRV, and A records using DNS compression pointers.
        let mut resp = vec![
            0x00, 0x00, 0x84, 0x00, // QR=1, AA=1
            0x00, 0x00, // QDCOUNT=0
            0x00, 0x01, // ANCOUNT=1 (PTR)
            0x00, 0x00, // NSCOUNT=0
            0x00, 0x02, // ARCOUNT=2 (SRV + A)
        ];
        let service_off = resp.len(); // 12
        resp.extend_from_slice(b"\x09_nvstream\x04_tcp\x05local\x00");
        resp.extend_from_slice(&12u16.to_be_bytes()); // PTR
        resp.extend_from_slice(&1u16.to_be_bytes()); // IN
        resp.extend_from_slice(&120u32.to_be_bytes()); // TTL
        // RDATA: "Gaming-PC." + pointer to service_off
        let instance_off = resp.len() + 2;
        resp.extend_from_slice(&12u16.to_be_bytes()); // RDLENGTH
        resp.extend_from_slice(b"\x09Gaming-PC");
        resp.extend_from_slice(&[0xC0, service_off as u8]);

        // Additional 1: SRV for instance_off -> target "gaming.local" port 47989
        resp.extend_from_slice(&[0xC0, instance_off as u8]);
        resp.extend_from_slice(&33u16.to_be_bytes()); // SRV
        resp.extend_from_slice(&0x8001u16.to_be_bytes());
        resp.extend_from_slice(&120u32.to_be_bytes());
        let target_off = resp.len() + 2 + 6;
        resp.extend_from_slice(&20u16.to_be_bytes()); // 6 + 14 bytes
        resp.extend_from_slice(&[0, 0, 0, 0]); // prio, weight
        resp.extend_from_slice(&47989u16.to_be_bytes());
        resp.extend_from_slice(b"\x06gaming\x05local\x00");

        // Additional 2: A for target_off -> 192.168.1.77
        resp.extend_from_slice(&[0xC0, target_off as u8]);
        resp.extend_from_slice(&1u16.to_be_bytes()); // A
        resp.extend_from_slice(&0x8001u16.to_be_bytes());
        resp.extend_from_slice(&120u32.to_be_bytes());
        resp.extend_from_slice(&4u16.to_be_bytes());
        resp.extend_from_slice(&[192, 168, 1, 77]);

        let parsed = parse_mdns_response(&resp, 47989);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].ip, Ipv4Addr::new(192, 168, 1, 77));
        assert_eq!(parsed[0].http_port, 47989);
        assert!(parsed[0].instance_name.starts_with("Gaming-PC"));
    }

    struct MockSocket {
        _kind: SocketKind,
        peer: Option<SocketAddr>,
        connected: bool,
        rx: VecDeque<u8>,
        udp_rx: VecDeque<(Vec<u8>, SocketAddr)>,
    }

    struct MockDiscoverySockets {
        next_id: i32,
        allow_multicast: bool,
        responder_ip: Ipv4Addr,
        responder_xml: String,
        mdns_reply: Option<Vec<u8>>,
        sockets: HashMap<i32, MockSocket>,
        closed_count: usize,
    }

    impl MockDiscoverySockets {
        fn new(responder_ip: Ipv4Addr, allow_multicast: bool) -> Self {
            let body = "<root status_code=\"200\"><hostname>Living-Room PC</hostname><uniqueid>TEST-UUID-1234</uniqueid><state>SUNSHINE_SERVER_FREE</state><PairStatus>0</PairStatus><appversion>7.1.431.-1</appversion><HttpsPort>47984</HttpsPort><currentgame>0</currentgame></root>";
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            Self {
                next_id: 1,
                allow_multicast,
                responder_ip,
                responder_xml: http,
                mdns_reply: None,
                sockets: HashMap::new(),
                closed_count: 0,
            }
        }
    }

    impl TizenSockets for MockDiscoverySockets {
        fn create(&mut self, _f: SocketFamily, kind: SocketKind, _nb: bool) -> io::Result<SocketHandle> {
            let id = self.next_id;
            self.next_id += 1;
            self.sockets.insert(
                id,
                MockSocket {
                    _kind: kind,
                    peer: None,
                    connected: false,
                    rx: VecDeque::new(),
                    udp_rx: VecDeque::new(),
                },
            );
            Ok(SocketHandle(id))
        }
        fn connect(&mut self, handle: SocketHandle, addr: SocketAddr) -> io::Result<()> {
            let s = self.sockets.get_mut(&handle.0).unwrap();
            s.peer = Some(addr);
            if addr.ip() == IpAddr::V4(self.responder_ip) {
                s.connected = true;
                Err(io::Error::from(ErrorKind::WouldBlock))
            } else {
                Err(io::Error::from(ErrorKind::ConnectionRefused))
            }
        }
        fn bind(&mut self, _h: SocketHandle, _a: SocketAddr) -> io::Result<()> {
            Ok(())
        }
        fn send(&mut self, handle: SocketHandle, data: &[u8]) -> io::Result<usize> {
            let s = self.sockets.get_mut(&handle.0).unwrap();
            if s.connected && s.rx.is_empty() {
                s.rx.extend(self.responder_xml.as_bytes());
            }
            Ok(data.len())
        }
        fn send_to(&mut self, handle: SocketHandle, data: &[u8], _a: SocketAddr) -> io::Result<usize> {
            if let Some(pkt) = self.mdns_reply.take() {
                if let Some(s) = self.sockets.get_mut(&handle.0) {
                    s.udp_rx
                        .push_back((pkt, SocketAddr::new(IpAddr::V4(self.responder_ip), 5353)));
                }
            }
            Ok(data.len())
        }
        fn recv(&mut self, handle: SocketHandle, buf: &mut [u8]) -> io::Result<usize> {
            let s = self.sockets.get_mut(&handle.0).unwrap();
            let mut n = 0;
            while n < buf.len() {
                if let Some(b) = s.rx.pop_front() {
                    buf[n] = b;
                    n += 1;
                } else {
                    break;
                }
            }
            Ok(n)
        }
        fn recv_from(&mut self, handle: SocketHandle, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
            let s = self.sockets.get_mut(&handle.0).unwrap();
            if let Some((pkt, peer)) = s.udp_rx.pop_front() {
                let n = pkt.len().min(buf.len());
                buf[..n].copy_from_slice(&pkt[..n]);
                Ok((n, peer))
            } else {
                Err(io::Error::from(ErrorKind::WouldBlock))
            }
        }
        fn poll_readable(&mut self, handle: SocketHandle, _ms: i32) -> io::Result<bool> {
            let s = self.sockets.get(&handle.0).unwrap();
            Ok(!s.rx.is_empty() || !s.udp_rx.is_empty())
        }
        fn set_recv_buffer(&mut self, _h: SocketHandle, _b: usize) -> io::Result<()> {
            Ok(())
        }
        fn join_multicast_v4(&mut self, _h: SocketHandle, _g: Ipv4Addr, _i: Ipv4Addr) -> io::Result<()> {
            if self.allow_multicast {
                Ok(())
            } else {
                Err(io::Error::from(ErrorKind::Unsupported))
            }
        }
        fn poll_many(&mut self, handles: &[(SocketHandle, u16)], _ms: i32) -> io::Result<Vec<u16>> {
            Ok(handles
                .iter()
                .map(|(h, ev)| {
                    let s = &self.sockets[&h.0];
                    let mut r = 0;
                    if (*ev & POLL_OUT) != 0 && s.connected {
                        r |= POLL_OUT;
                    }
                    if (*ev & POLL_IN) != 0 && (!s.rx.is_empty() || !s.udp_rx.is_empty()) {
                        r |= POLL_IN;
                    }
                    r
                })
                .collect())
        }
        fn close(&mut self, handle: SocketHandle) -> io::Result<()> {
            self.sockets.remove(&handle.0);
            self.closed_count += 1;
            Ok(())
        }
    }

    #[test]
    fn one_shot_subnet_scan_finds_host_and_falls_back_when_multicast_blocked() {
        let mock = MockDiscoverySockets::new(Ipv4Addr::new(192, 168, 1, 20), false);
        let mut session = DiscoverySession::start(
            mock,
            &DiscoveryConfig {
                local_ip: Some("192.168.1.5".into()),
                http_port: Some(47989),
                batch_size: Some(16),
                connect_timeout_ms: Some(100),
                mdns_enabled: Some(true),
                mdns_port: Some(5353),
                max_hosts: Some(300), // verifies hard cap to 254
                ..DiscoveryConfig::default()
            },
        );
        let mut found = Vec::new();
        let mut steps = 0;
        loop {
            let res = session.step(steps * 10);
            steps += 1;
            assert_eq!(res.mdns_mode, "unicast-qu");
            assert!(res.total <= MAX_SUBNET_HOSTS);
            found.extend(res.newly_found);
            if res.done {
                break;
            }
            assert!(steps < 30, "one-shot discovery must terminate");
        }
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].host, "192.168.1.20");
        assert_eq!(found[0].hostname, "Living-Room PC");
        assert_eq!(found[0].https_port, 47984);
        assert_eq!(found[0].source, "subnet");
        // Calling step() again after completion is a strict no-op (never polls in background).
        let after = session.step(9999);
        assert!(after.done);
        assert!(after.newly_found.is_empty());
        assert!(session.sockets.sockets.is_empty(), "all sockets must be closed");
    }

    #[test]
    fn mdns_multicast_path_discovers_host_immediately() {
        let mut mock = MockDiscoverySockets::new(Ipv4Addr::new(192, 168, 1, 77), true);
        let mut resp = vec![
            0x00, 0x00, 0x84, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02,
        ];
        let service_off = resp.len();
        resp.extend_from_slice(b"\x09_nvstream\x04_tcp\x05local\x00");
        resp.extend_from_slice(&12u16.to_be_bytes());
        resp.extend_from_slice(&1u16.to_be_bytes());
        resp.extend_from_slice(&120u32.to_be_bytes());
        let instance_off = resp.len() + 2;
        resp.extend_from_slice(&12u16.to_be_bytes());
        resp.extend_from_slice(b"\x09Gaming-PC");
        resp.extend_from_slice(&[0xC0, service_off as u8]);
        resp.extend_from_slice(&[0xC0, instance_off as u8]);
        resp.extend_from_slice(&33u16.to_be_bytes());
        resp.extend_from_slice(&0x8001u16.to_be_bytes());
        resp.extend_from_slice(&120u32.to_be_bytes());
        let target_off = resp.len() + 2 + 6;
        resp.extend_from_slice(&20u16.to_be_bytes());
        resp.extend_from_slice(&[0, 0, 0, 0]);
        resp.extend_from_slice(&47989u16.to_be_bytes());
        resp.extend_from_slice(b"\x06gaming\x05local\x00");
        resp.extend_from_slice(&[0xC0, target_off as u8]);
        resp.extend_from_slice(&1u16.to_be_bytes());
        resp.extend_from_slice(&0x8001u16.to_be_bytes());
        resp.extend_from_slice(&120u32.to_be_bytes());
        resp.extend_from_slice(&4u16.to_be_bytes());
        resp.extend_from_slice(&[192, 168, 1, 77]);
        mock.mdns_reply = Some(resp);

        let mut session = DiscoverySession::start(
            mock,
            &DiscoveryConfig {
                local_ip: None,
                http_port: Some(47989),
                mdns_enabled: Some(true),
                ..Default::default()
            },
        );
        let res = session.step(0);
        assert_eq!(res.mdns_mode, "multicast");
        assert_eq!(res.newly_found.len(), 1);
        assert_eq!(res.newly_found[0].host, "192.168.1.77");
        assert_eq!(res.newly_found[0].hostname, "Living-Room PC");
        assert_eq!(res.newly_found[0].source, "mdns");
        assert!(res.done);
        assert!(session.sockets.sockets.is_empty());
    }
}
