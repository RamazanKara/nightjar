//! OpenDHT (MessagePack KRPC over UDP) as a read-only client (`"s": true`), storing opaque
//! AEAD-sealed records under 20-byte `InfoHash` keys. [`Lookup`] is the iterative Kademlia
//! search towards a target without IO, and [`FragmentAssembler`] reassembles OpenDHT
//! multi-packet `ValueData` replies when a key carries more than ~600 bytes of values.

use crate::{Millis, msgpack::Value as MsgValue};
use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};

pub type Id = [u8; 20];
pub type Tid = u32;

/// The nodes a lookup ends at, and stores a value on (Kademlia K).
pub const K: usize = 8;
/// Queries in flight at once.
pub const ALPHA: usize = 4;
/// How long a node has to answer.
pub const QUERY_TIMEOUT: Millis = 2_000;
/// Maximum payload bytes we store per record value (well below OpenDHT's 64 KiB `MAX_VALUE_SIZE`
/// and 1280 B MTU so a single record always fits in one UDP datagram).
pub const MAX_VALUE: usize = 1024;
/// Largest OpenDHT UDP datagram we parse.
const MAX_KRPC_BYTES: usize = 4096;
/// Maximum compact `n4`/`n6` entries parsed per reply (OpenDHT sends `SEND_NODES = 8`).
const MAX_REPLY_NODES: usize = K * 4;
/// Maximum values accepted or tracked per reply.
const MAX_REPLY_VALUES: usize = 32;
/// Maximum size of one MessagePack-encoded `Value` we accept or reassemble.
const MAX_ASSEMBLED_VALUE: usize = 2048;
/// Maximum fragments accepted per partial value.
const MAX_VALUE_FRAGMENTS: usize = 16;
/// Maximum concurrent peers tracked by [`FragmentAssembler`] during one lookup.
const MAX_PARTIAL_PEERS: usize = 32;
/// Maximum candidates allowed per IP address in a single [`Lookup`] (anti-eclipse/reflection).
const MAX_CANDIDATES_PER_IP: usize = 2;
/// Maximum total outbound queries per [`Lookup`] (bounds reflection/amplification).
pub(crate) const MAX_LOOKUP_QUERIES: usize = 128;
/// OpenDHT user agent string (`OPENDHT_UA`).
const OPENDHT_UA: &str = "o2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: Id,
    pub address: SocketAddr,
}

/// An opaque value stored under an OpenDHT `InfoHash`.
///
/// Serialized on the wire as `{"id": u64, "dat": <bin>}` (OpenDHT's `cypher` / `USER_DATA`
/// `type = 0` shape). Record confidentiality and authenticity are enforced by [`crate::record`]
/// using ChaCha20-Poly1305 AEAD, so no OpenDHT-native X.509/GnuTLS signature is needed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredValue {
    /// Non-zero value identifier (`0` is OpenDHT's `INVALID_ID` and rejected by nodes).
    pub id: u64,
    /// Opaque payload bytes (`dat`).
    pub data: Vec<u8>,
}

impl StoredValue {
    /// Creates a value with a guaranteed non-zero `id`.
    pub fn new(id: u64, data: Vec<u8>) -> Self {
        Self {
            id: if id == 0 { 1 } else { id },
            data,
        }
    }

    /// Creates a value whose non-zero `id` is deterministically derived from `data`.
    /// Resending the exact same payload reuses the same `id` so OpenDHT refreshes the entry in
    /// place (`storageRefresh`), while any updated payload receives a distinct `id` so it is
    /// never rejected by `USER_DATA`'s non-editable policy (`DEFAULT_EDIT_POLICY`).
    pub fn from_payload(data: Vec<u8>) -> Self {
        let digest = crate::crypto::sha256(&[&data]);
        let id = u64::from_be_bytes(digest[..8].try_into().unwrap()) | 1;
        Self { id, data }
    }

    pub fn to_msgpack(&self) -> MsgValue {
        MsgValue::map([
            ("id", MsgValue::Uint(self.id)),
            ("dat", MsgValue::bin(self.data.clone())),
        ])
    }

    pub fn from_msgpack(value: &MsgValue) -> Option<Self> {
        let id = value.get("id")?.as_u64()?;
        if id == 0 {
            return None;
        }
        let dat = value.get("dat")?;
        let data = if let Some(bytes) = dat.as_bytes() {
            bytes.to_vec()
        } else {
            dat.get("body")?.get("data")?.to_blob()?
        };
        if data.len() > MAX_ASSEMBLED_VALUE {
            return None;
        }
        Some(Self { id, data })
    }
}

fn query(tid: Tid, name: &str, arguments: MsgValue) -> Vec<u8> {
    MsgValue::map([
        ("a", arguments),
        ("q", MsgValue::str(name)),
        ("t", MsgValue::Uint(u64::from(tid))),
        ("y", MsgValue::str("q")),
        ("v", MsgValue::str(OPENDHT_UA)),
        // OpenDHT client/read-only mode: peers exclude us from their routing tables.
        ("s", MsgValue::Bool(true)),
    ])
    .encode()
}

pub fn ping(tid: Tid, id: &Id) -> Vec<u8> {
    query(tid, "ping", MsgValue::map([("id", MsgValue::bin(*id))]))
}

/// An OpenDHT `find` query. Omits `"w"` (`want`) so peers default to the caller's address family
/// without OS-specific `AF_INET6` constant mismatches (Linux 10 vs Windows 23 vs macOS 30).
pub fn find_node(tid: Tid, id: &Id, target: &Id) -> Vec<u8> {
    query(
        tid,
        "find",
        MsgValue::map([
            ("id", MsgValue::bin(*id)),
            ("target", MsgValue::bin(*target)),
        ]),
    )
}

/// An OpenDHT `get` query for all values stored at `info_hash`. Omits `"w"` (`want`) for
/// cross-OS IPv4/IPv6 compatibility.
pub fn get(tid: Tid, id: &Id, info_hash: &Id) -> Vec<u8> {
    query(
        tid,
        "get",
        MsgValue::map([("id", MsgValue::bin(*id)), ("h", MsgValue::bin(*info_hash))]),
    )
}

/// An OpenDHT `put` query storing `value` under `info_hash` using the node's write `token`.
pub fn put(tid: Tid, id: &Id, info_hash: &Id, token: &[u8], value: &StoredValue) -> Vec<u8> {
    query(
        tid,
        "put",
        MsgValue::map([
            ("id", MsgValue::bin(*id)),
            ("h", MsgValue::bin(*info_hash)),
            ("values", MsgValue::Array(vec![value.to_msgpack()])),
            ("token", MsgValue::bin(token)),
        ]),
    )
}

/// An OpenDHT KRPC message this client cares about: a reply, a fragmented value chunk, or an
/// error to one of its queries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    Reply {
        tid: Tid,
        reply: Reply,
    },
    /// Multi-packet value fragment (`"y": "p"`, `"p": {idx: {"o": offset, "d": bytes}}`).
    ValueData {
        tid: Tid,
        fragments: Vec<(u32, usize, Vec<u8>)>,
    },
    Error {
        tid: Tid,
        code: i64,
    },
    /// A query or update from another node: a read-only client answers none.
    Query,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub id: Option<Id>,
    pub nodes: Vec<Node>,
    pub token: Option<Vec<u8>>,
    /// Value identifier echoed by a node confirming a `put` (`"vid"`).
    pub value_id: Option<u64>,
    /// Complete values delivered inline in the reply's `"values"` array.
    pub values: Vec<StoredValue>,
    /// Fragmented value sizes `(index, total_size)` announced in `"values"` when total bytes
    /// exceed OpenDHT's single-packet threshold (`MAX_PACKET_VALUE_SIZE = 600`).
    pub value_parts: Vec<(u32, usize)>,
}

/// Whether a datagram can be OpenDHT KRPC: a MessagePack map.
pub fn is_krpc(datagram: &[u8]) -> bool {
    crate::msgpack::is_map(datagram)
}

fn unpack_tid(value: &MsgValue) -> Option<Tid> {
    if let Some(n) = value.as_u64() {
        return u32::try_from(n).ok();
    }
    let bytes = value.as_bytes()?;
    let arr: [u8; 4] = bytes.try_into().ok()?;
    Some(u32::from_be_bytes(arr))
}

/// Whether `ip` is routable on the public internet (rejects loopback, private, CGNAT,
/// link-local, multicast, broadcast, unspecified, reserved, and documentation/benchmark ranges).
fn is_public_dht_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            let this_network = octets[0] == 0;
            let cgnat = octets[0] == 100 && (octets[1] & 0xc0) == 64;
            let ietf_protocol = octets[0] == 192 && octets[1] == 0 && octets[2] == 0;
            let benchmarking = octets[0] == 198 && (octets[1] & 0xfe) == 18;
            let reserved = octets[0] >= 240;
            !this_network
                && !v4.is_unspecified()
                && !v4.is_loopback()
                && !v4.is_private()
                && !cgnat
                && !ietf_protocol
                && !benchmarking
                && !reserved
                && !v4.is_link_local()
                && !v4.is_multicast()
                && !v4.is_broadcast()
                && !v4.is_documentation()
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_public_dht_ip(IpAddr::V4(mapped));
            }
            let seg = v6.segments();
            let unique_local = (seg[0] & 0xfe00) == 0xfc00;
            let link_local = (seg[0] & 0xffc0) == 0xfe80;
            let site_local = (seg[0] & 0xffc0) == 0xfec0;
            let documentation = seg[0] == 0x2001 && seg[1] == 0x0db8;
            let discard_only = seg[0] == 0x0100 && seg[1] == 0 && seg[2] == 0 && seg[3] == 0;
            let nat64_well_known = seg[0] == 0x0064
                && seg[1] == 0xff9b
                && seg[2] == 0
                && seg[3] == 0
                && seg[4] == 0
                && seg[5] == 0;
            let nat64_local = seg[0] == 0x0064 && seg[1] == 0xff9b && seg[2] == 0x0001;
            !v6.is_unspecified()
                && !v6.is_loopback()
                && !v6.is_multicast()
                && !unique_local
                && !link_local
                && !site_local
                && !documentation
                && !discard_only
                && !nat64_well_known
                && !nat64_local
        }
    }
}

pub fn parse(datagram: &[u8]) -> Option<Message> {
    if datagram.len() > MAX_KRPC_BYTES {
        return None;
    }
    let message = crate::msgpack::decode(datagram)?;
    let tid = unpack_tid(message.get("t")?)?;

    if let Some(err) = message.get("e") {
        let code = err
            .as_array()
            .and_then(|items| items.first())
            .and_then(MsgValue::as_i64)
            .unwrap_or(0);
        return Some(Message::Error { tid, code });
    }

    if let Some(r) = message.get("r") {
        r.as_map()?;
        let mut nodes = Vec::new();
        if let Some(compact) = r.get("n4").and_then(MsgValue::as_bytes) {
            nodes.extend(
                compact
                    .as_chunks::<26>()
                    .0
                    .iter()
                    .take(MAX_REPLY_NODES)
                    .map(|chunk| Node {
                        id: chunk[..20].try_into().unwrap(),
                        address: SocketAddr::new(
                            IpAddr::V4(Ipv4Addr::new(chunk[20], chunk[21], chunk[22], chunk[23])),
                            u16::from_be_bytes([chunk[24], chunk[25]]),
                        ),
                    }),
            );
        }
        if let Some(compact) = r.get("n6").and_then(MsgValue::as_bytes) {
            nodes.extend(
                compact
                    .as_chunks::<38>()
                    .0
                    .iter()
                    .take(MAX_REPLY_NODES)
                    .map(|chunk| Node {
                        id: chunk[..20].try_into().unwrap(),
                        address: SocketAddr::new(
                            IpAddr::V6(Ipv6Addr::from(
                                <[u8; 16]>::try_from(&chunk[20..36]).unwrap(),
                            )),
                            u16::from_be_bytes([chunk[36], chunk[37]]),
                        ),
                    }),
            );
        }
        nodes.retain(|node| node.address.port() != 0 && is_public_dht_ip(node.address.ip()));

        let mut values = Vec::new();
        let mut value_parts = Vec::new();
        if let Some(items) = r.get("values").and_then(MsgValue::as_array) {
            for (index, item) in items.iter().enumerate().take(MAX_REPLY_VALUES) {
                if let Some(total_size) = item.as_u64() {
                    if total_size > 0 && total_size <= MAX_ASSEMBLED_VALUE as u64 {
                        value_parts.push((index as u32, total_size as usize));
                    }
                } else if let Some(value) = StoredValue::from_msgpack(item) {
                    values.push(value);
                }
            }
        }

        return Some(Message::Reply {
            tid,
            reply: Reply {
                id: r
                    .get("id")
                    .and_then(MsgValue::as_bytes)
                    .and_then(|id| id.try_into().ok()),
                nodes,
                token: r.get("token").and_then(MsgValue::to_blob),
                value_id: r.get("vid").and_then(MsgValue::as_u64),
                values,
                value_parts,
            },
        });
    }

    if let Some(parts) = message.get("p") {
        let entries = parts.as_map()?;
        let mut fragments = Vec::new();
        for (k, v) in entries.iter().take(MAX_REPLY_VALUES) {
            let Some(index) = k.as_u64().and_then(|n| u32::try_from(n).ok()) else {
                continue;
            };
            let Some(offset) = v
                .get("o")
                .and_then(MsgValue::as_u64)
                .and_then(|n| usize::try_from(n).ok())
            else {
                continue;
            };
            let Some(data) = v.get("d").and_then(MsgValue::to_blob) else {
                continue;
            };
            if data.is_empty() || data.len() > MAX_ASSEMBLED_VALUE || offset > MAX_ASSEMBLED_VALUE {
                continue;
            }
            fragments.push((index, offset, data));
        }
        return Some(Message::ValueData { tid, fragments });
    }

    if message.get("q").is_some()
        || message.get("u").is_some()
        || message.get("y").and_then(MsgValue::as_str) == Some("q")
    {
        return Some(Message::Query);
    }

    None
}

#[derive(Default)]
struct PartialValue {
    total_size: Option<usize>,
    received_bytes: usize,
    chunks: BTreeMap<usize, Vec<u8>>,
    completed: bool,
}

impl PartialValue {
    fn insert(&mut self, offset: usize, data: Vec<u8>) {
        if self.completed || data.is_empty() || self.chunks.len() >= MAX_VALUE_FRAGMENTS {
            return;
        }
        let max_size = self.total_size.unwrap_or(MAX_ASSEMBLED_VALUE);
        if offset > max_size || data.len() > max_size - offset {
            return;
        }
        // Reject overlaps with neighbouring chunks.
        if let Some((&next_off, _)) = self.chunks.range(offset..).next()
            && next_off - offset < data.len()
        {
            return;
        }
        if let Some((&prev_off, prev_data)) = self.chunks.range(..offset).next_back()
            && prev_data.len() > offset - prev_off
        {
            return;
        }
        self.received_bytes += data.len();
        self.chunks.insert(offset, data);
    }

    fn set_total_size(&mut self, total: usize) {
        self.total_size = Some(total);
        // Drop any early chunks that exceed the announced size.
        self.chunks
            .retain(|&off, data| off <= total && data.len() <= total - off);
        self.received_bytes = self.chunks.values().map(Vec::len).sum();
    }

    fn try_complete(&mut self) -> Option<StoredValue> {
        let total = self.total_size?;
        if self.completed || self.received_bytes != total {
            return None;
        }
        let mut assembled = vec![0u8; total];
        for (offset, data) in std::mem::take(&mut self.chunks) {
            assembled[offset..offset + data.len()].copy_from_slice(&data);
        }
        self.completed = true;
        let decoded = crate::msgpack::decode(&assembled)?;
        StoredValue::from_msgpack(&decoded)
    }
}

#[derive(Default)]
struct PartialMessage {
    header_seen: bool,
    parts: HashMap<u32, PartialValue>,
}

impl PartialMessage {
    fn is_done(&self) -> bool {
        self.header_seen && self.parts.values().all(|part| part.completed)
    }
}

/// Bounded reassembler for OpenDHT multi-packet `ValueData` replies within a single lookup.
/// Handles both normal (`Reply` then `ValueData`) and reordered (`ValueData` then `Reply`)
/// UDP delivery without allowing unbounded memory growth.
#[derive(Default)]
pub struct FragmentAssembler {
    entries: HashMap<(Tid, SocketAddr), PartialMessage>,
}

impl FragmentAssembler {
    /// Registers the `(index, total_size)` headers from a `Reply` and returns any values whose
    /// early `ValueData` packets had already completed them.
    pub fn on_reply_parts(
        &mut self,
        tid: Tid,
        from: SocketAddr,
        value_parts: &[(u32, usize)],
    ) -> Vec<StoredValue> {
        if value_parts.is_empty() {
            self.entries.remove(&(tid, from));
            return Vec::new();
        }
        if !self.entries.contains_key(&(tid, from)) && self.entries.len() >= MAX_PARTIAL_PEERS {
            return Vec::new();
        }
        let entry = self.entries.entry((tid, from)).or_default();
        entry.header_seen = true;
        // Discard early fragments for indices not announced in the reply header.
        entry
            .parts
            .retain(|idx, _| value_parts.iter().any(|(i, _)| i == idx));
        let mut completed = Vec::new();
        for &(index, total_size) in value_parts.iter().take(MAX_REPLY_VALUES) {
            if total_size == 0 || total_size > MAX_ASSEMBLED_VALUE {
                continue;
            }
            let part = entry.parts.entry(index).or_default();
            part.set_total_size(total_size);
            if let Some(value) = part.try_complete() {
                completed.push(value);
            }
        }
        if entry.is_done() {
            self.entries.remove(&(tid, from));
        }
        completed
    }

    /// Feeds chunks from a `ValueData` datagram and returns any values that just completed.
    pub fn on_value_data(
        &mut self,
        tid: Tid,
        from: SocketAddr,
        fragments: Vec<(u32, usize, Vec<u8>)>,
    ) -> Vec<StoredValue> {
        if fragments.is_empty() {
            return Vec::new();
        }
        if !self.entries.contains_key(&(tid, from)) && self.entries.len() >= MAX_PARTIAL_PEERS {
            return Vec::new();
        }
        let entry = self.entries.entry((tid, from)).or_default();
        let mut completed = Vec::new();
        for (index, offset, data) in fragments {
            if entry.header_seen {
                let Some(part) = entry.parts.get_mut(&index) else {
                    continue;
                };
                part.insert(offset, data);
                if let Some(value) = part.try_complete() {
                    completed.push(value);
                }
            } else {
                if !entry.parts.contains_key(&index) && entry.parts.len() >= MAX_REPLY_VALUES {
                    continue;
                }
                entry.parts.entry(index).or_default().insert(offset, data);
            }
        }
        if entry.is_done() {
            self.entries.remove(&(tid, from));
        }
        completed
    }

    pub fn is_pending(&self, tid: Tid, from: SocketAddr) -> bool {
        self.entries
            .get(&(tid, from))
            .is_some_and(|entry| entry.header_seen && !entry.is_done())
    }

    pub fn has_pending(&self) -> bool {
        self.entries
            .values()
            .any(|entry| entry.header_seen && !entry.is_done())
    }
}

pub(crate) fn closer(target: &Id, a: &Id, b: &Id) -> Ordering {
    for i in 0..20 {
        let (x, y) = (a[i] ^ target[i], b[i] ^ target[i]);
        if x != y {
            return x.cmp(&y);
        }
    }
    Ordering::Equal
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Fresh,
    /// `heard`: how many answers the lookup had by then.
    Asked {
        tid: Tid,
        at: Millis,
        heard: usize,
    },
    Answered {
        token: Option<Vec<u8>>,
    },
    Failed,
}

#[derive(Clone, Debug)]
struct Candidate {
    /// None for a bootstrap address, whose id is unknown until it answers.
    id: Option<Id>,
    address: SocketAddr,
    state: State,
    /// It answered an earlier lookup.
    known: bool,
    /// Its query timed out while no answer to any came: the connection may be at fault.
    lost: bool,
}

/// An iterative lookup towards `target`: query the closest nodes known, learn closer ones from
/// their answers, and stop once the [`K`] closest that answer have all answered.
pub struct Lookup {
    target: Id,
    candidates: Vec<Candidate>,
    next_tid: Tid,
    queries_sent: usize,
    /// Addresses not to ask: they did not answer lately.
    avoid: HashSet<SocketAddr>,
    /// How many queries to send while nobody answers.
    unanswered: usize,
    /// When it set out, for whoever learns from it.
    pub(crate) began: Millis,
    /// How many answers came.
    heard: usize,
}

impl Lookup {
    /// Starts from `seeds`, bootstrap routers. `first_tid` keeps transaction ids apart between
    /// lookups sharing a socket.
    pub fn new(target: Id, seeds: &[SocketAddr], first_tid: Tid) -> Self {
        Self {
            next_tid: first_tid,
            ..Self::from_nodes(target, [], seeds, HashSet::new(), MAX_LOOKUP_QUERIES)
        }
    }

    /// Starts from `nodes` known from earlier lookups and, once too few of those answer, from
    /// `seeds`. It never asks the addresses in `avoid`, unless they are seeds, and gives up
    /// after `unanswered` queries that nobody answered.
    pub(crate) fn from_nodes(
        target: Id,
        nodes: impl IntoIterator<Item = Node>,
        seeds: &[SocketAddr],
        avoid: HashSet<SocketAddr>,
        unanswered: usize,
    ) -> Self {
        let mut candidates: Vec<Candidate> = nodes
            .into_iter()
            .map(|node| Candidate {
                id: Some(node.id),
                address: node.address,
                state: State::Fresh,
                known: true,
                lost: false,
            })
            .collect();
        for &address in seeds {
            if !candidates
                .iter()
                .any(|candidate| candidate.address == address)
            {
                candidates.push(Candidate {
                    id: None,
                    address,
                    state: State::Fresh,
                    known: false,
                    lost: false,
                });
            }
        }
        Self {
            target,
            candidates,
            next_tid: 0,
            queries_sent: 0,
            avoid,
            unanswered,
            began: 0,
            heard: 0,
        }
    }

    pub(crate) fn set_first_tid(&mut self, tid: Tid) {
        self.next_tid = tid;
    }

    /// Whether as many queries went out as may.
    fn spent(&self) -> bool {
        self.queries_sent >= MAX_LOOKUP_QUERIES
            || self.queries_sent >= self.unanswered
                && !self
                    .candidates
                    .iter()
                    .any(|c| matches!(c.state, State::Answered { .. }))
    }

    pub fn target(&self) -> &Id {
        &self.target
    }

    fn sort(&mut self) {
        let target = self.target;
        // Unknown ids (bootstrap routers) after every known node.
        self.candidates.sort_by(|a, b| match (&a.id, &b.id) {
            (Some(x), Some(y)) => closer(&target, x, y),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        });
    }

    /// The queries to send now: (address, transaction id). Queries past [`QUERY_TIMEOUT`] fail.
    pub fn poll(&mut self, now: Millis) -> Vec<(SocketAddr, Tid)> {
        for candidate in &mut self.candidates {
            if let State::Asked { at, heard, .. } = candidate.state
                && now.saturating_sub(at) >= QUERY_TIMEOUT
            {
                candidate.lost = self.heard == heard;
                candidate.state = State::Failed;
            }
        }
        self.sort();
        let mut in_flight = self
            .candidates
            .iter()
            .filter(|c| matches!(c.state, State::Asked { .. }))
            .count();
        let mut out = Vec::new();
        // Only the K closest that have not failed are worth asking.
        let mut considered = 0;
        for index in 0..self.candidates.len() {
            if in_flight >= ALPHA || considered >= K || self.spent() {
                break;
            }
            match self.candidates[index].state {
                State::Failed => continue,
                State::Fresh => {
                    let tid = self.next_tid;
                    self.next_tid = self.next_tid.wrapping_add(1);
                    self.candidates[index].state = State::Asked {
                        tid,
                        at: now,
                        heard: self.heard,
                    };
                    out.push((self.candidates[index].address, tid));
                    in_flight += 1;
                    self.queries_sent += 1;
                }
                _ => {}
            }
            considered += 1;
        }
        out
    }

    /// Takes a reply; false when it answers none of this lookup's queries.
    pub fn on_reply(&mut self, tid: Tid, from: SocketAddr, reply: &Reply) -> bool {
        let Some(index) = self.candidates.iter().position(|candidate| {
            candidate.address == from
                && matches!(candidate.state, State::Asked { tid: asked, .. } if asked == tid)
        }) else {
            return false;
        };
        self.heard += 1;
        let candidate = &mut self.candidates[index];
        candidate.state = State::Answered {
            token: reply.token.clone(),
        };
        // A node known from before may have started again under another id.
        candidate.id = reply.id.or(candidate.id);
        for node in reply.nodes.iter().take(MAX_REPLY_NODES) {
            if node.address.is_ipv4() != from.is_ipv4() || self.avoid.contains(&node.address) {
                continue;
            }
            if self
                .candidates
                .iter()
                .any(|known| known.address == node.address || known.id == Some(node.id))
            {
                continue;
            }
            let same_ip = self
                .candidates
                .iter()
                .filter(|known| known.address.ip() == node.address.ip())
                .count();
            if same_ip >= MAX_CANDIDATES_PER_IP {
                continue;
            }
            self.candidates.push(Candidate {
                id: Some(node.id),
                address: node.address,
                state: State::Fresh,
                known: false,
                lost: false,
            });
        }
        // Bounded memory: never let unverified `Fresh` entries from a hostile reply evict
        // already `Answered` (token-holding) or in-flight `Asked` nodes.
        if self.candidates.len() > 256 {
            let target = self.target;
            let state_rank = |state: &State| match state {
                State::Answered { .. } | State::Asked { .. } => 0u8,
                State::Fresh => 1u8,
                State::Failed => 2u8,
            };
            self.candidates.sort_by(|a, b| {
                state_rank(&a.state)
                    .cmp(&state_rank(&b.state))
                    .then_with(|| match (&a.id, &b.id) {
                        (Some(x), Some(y)) => closer(&target, x, y),
                        (Some(_), None) => Ordering::Less,
                        (None, Some(_)) => Ordering::Greater,
                        (None, None) => Ordering::Equal,
                    })
            });
            self.candidates.truncate(256);
        }
        true
    }

    /// Marks a query failed early (an error reply).
    pub fn on_error(&mut self, tid: Tid, from: SocketAddr) -> bool {
        match self.candidates.iter_mut().find(|candidate| {
            candidate.address == from
                && matches!(candidate.state, State::Asked { tid: asked, .. } if asked == tid)
        }) {
            Some(candidate) => {
                candidate.state = State::Failed;
                self.heard += 1;
                true
            }
            None => false,
        }
    }

    /// Done when nothing is in flight and either the K closest live nodes have answered or
    /// the total query budget has been exhausted.
    pub fn done(&mut self) -> bool {
        if self
            .candidates
            .iter()
            .any(|c| matches!(c.state, State::Asked { .. }))
        {
            return false;
        }
        if self.spent() {
            return true;
        }
        self.sort();
        let mut live = self
            .candidates
            .iter()
            .filter(|c| c.state != State::Failed)
            .take(K);
        live.all(|c| matches!(c.state, State::Answered { .. }))
    }

    /// The closest nodes that answered with a write token, for a put.
    pub fn writable(&mut self) -> Vec<(SocketAddr, Vec<u8>)> {
        self.sort();
        self.candidates
            .iter()
            .filter_map(|c| match &c.state {
                State::Answered { token: Some(token) } if c.id.is_some() => {
                    Some((c.address, token.clone()))
                }
                _ => None,
            })
            .take(K)
            .collect()
    }

    /// Nodes that answered, to seed later lookups.
    pub(crate) fn answered(&self) -> Vec<Node> {
        self.candidates
            .iter()
            .filter(|c| matches!(c.state, State::Answered { .. }))
            .filter_map(|c| {
                Some(Node {
                    id: c.id?,
                    address: c.address,
                })
            })
            .collect()
    }

    /// The addresses that did not answer in time, or with an error, and whether they answered
    /// before. Those that timed out while no answer to any came are left out when others did
    /// answer: the connection may have been gone, and that says nothing about them.
    pub(crate) fn failed(&self) -> impl Iterator<Item = (SocketAddr, bool)> {
        self.candidates
            .iter()
            .filter(|c| c.state == State::Failed && !(c.lost && self.heard > 0))
            .map(|c| (c.address, c.known))
    }

    /// Whether the connection seems to have been gone for a part of it: as many nodes as are
    /// ever asked at once answered before but not now, while no answer came at all, and yet
    /// others did answer. The nodes closest to the target may be missing then.
    pub(crate) fn interrupted(&self) -> bool {
        let lost = self.candidates.iter().filter(|c| c.known && c.lost);
        self.heard > 0 && lost.count() >= ALPHA
    }

    /// How many queries it sent.
    pub(crate) fn asked(&self) -> usize {
        self.queries_sent
    }

    pub fn next_tid(&self) -> Tid {
        self.next_tid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(byte: u8) -> Id {
        let mut id = [0; 20];
        id[0] = byte;
        id
    }

    fn address(n: u8) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, n)), 4222)
    }

    fn compact(nodes: &[(Id, SocketAddr)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (id, address) in nodes {
            out.extend_from_slice(id);
            if let SocketAddr::V4(v4) = address {
                out.extend_from_slice(&v4.ip().octets());
                out.extend_from_slice(&v4.port().to_be_bytes());
            }
        }
        out
    }

    #[test]
    fn queries_follow_opendht_read_only_client_wire_format() {
        let get_pkt = get(42, &id(1), &id(2));
        assert!(is_krpc(&get_pkt));
        let msg = crate::msgpack::decode(&get_pkt).unwrap();
        assert_eq!(msg.get("y").and_then(MsgValue::as_str), Some("q"));
        assert_eq!(msg.get("q").and_then(MsgValue::as_str), Some("get"));
        assert_eq!(msg.get("t").and_then(MsgValue::as_u64), Some(42));
        assert_eq!(msg.get("v").and_then(MsgValue::as_str), Some(OPENDHT_UA));
        assert_eq!(msg.get("s").and_then(MsgValue::as_bool), Some(true));
        let a = msg.get("a").unwrap();
        assert_eq!(a.get("id").and_then(MsgValue::as_bytes), Some(&id(1)[..]));
        assert_eq!(a.get("h").and_then(MsgValue::as_bytes), Some(&id(2)[..]));
        // `w` is intentionally omitted so OpenDHT defaults to the caller's address family.
        assert!(a.get("w").is_none());

        let find_pkt = find_node(7, &id(1), &id(9));
        let find_msg = crate::msgpack::decode(&find_pkt).unwrap();
        assert_eq!(find_msg.get("q").and_then(MsgValue::as_str), Some("find"));
        assert_eq!(
            find_msg
                .get("a")
                .unwrap()
                .get("target")
                .and_then(MsgValue::as_bytes),
            Some(&id(9)[..])
        );

        let ping_pkt = ping(1, &id(1));
        assert!(is_krpc(&ping_pkt));
        assert_eq!(parse(&ping_pkt), Some(Message::Query));
    }

    #[test]
    fn stored_values_round_trip_in_put_and_get_replies() {
        let value = StoredValue::from_payload(b"sealed-record-bytes".to_vec());
        assert_ne!(value.id, 0);
        // Deterministic ID for identical payloads enables OpenDHT in-place refresh.
        assert_eq!(
            value,
            StoredValue::from_payload(b"sealed-record-bytes".to_vec())
        );
        assert_ne!(
            value.id,
            StoredValue::from_payload(b"updated-record-bytes".to_vec()).id
        );

        let put_pkt = put(99, &id(1), &id(2), b"write-tok", &value);
        let put_msg = crate::msgpack::decode(&put_pkt).unwrap();
        assert_eq!(put_msg.get("q").and_then(MsgValue::as_str), Some("put"));
        let a = put_msg.get("a").unwrap();
        assert_eq!(a.get("h").and_then(MsgValue::as_bytes), Some(&id(2)[..]));
        assert_eq!(
            a.get("token").and_then(MsgValue::as_bytes),
            Some(&b"write-tok"[..])
        );
        let vals = a.get("values").and_then(MsgValue::as_array).unwrap();
        assert_eq!(vals.len(), 1);
        assert_eq!(StoredValue::from_msgpack(&vals[0]), Some(value.clone()));

        // OpenDHT USER_DATA unsigned map shape also unpacks cleanly.
        let unsigned_user_data = MsgValue::map([
            ("id", MsgValue::Uint(55)),
            (
                "dat",
                MsgValue::map([(
                    "body",
                    MsgValue::map([
                        ("type", MsgValue::Uint(0)),
                        ("data", MsgValue::bin(*b"hello")),
                    ]),
                )]),
            ),
        ]);
        assert_eq!(
            StoredValue::from_msgpack(&unsigned_user_data),
            Some(StoredValue::new(55, b"hello".to_vec()))
        );
        // Value ID 0 (INVALID_ID) is rejected.
        assert_eq!(
            StoredValue::from_msgpack(&MsgValue::map([
                ("id", MsgValue::Uint(0)),
                ("dat", MsgValue::bin(*b"bad")),
            ])),
            None
        );

        // Reply with inline value, compact n4 nodes, token and vid.
        let reply = MsgValue::map([
            ("t", MsgValue::Uint(99)),
            ("y", MsgValue::str("r")),
            (
                "r",
                MsgValue::map([
                    ("id", MsgValue::bin(id(3))),
                    ("token", MsgValue::bin(*b"tok")),
                    ("vid", MsgValue::Uint(value.id)),
                    ("n4", MsgValue::bin(compact(&[(id(4), address(4))]))),
                    ("values", MsgValue::Array(vec![value.to_msgpack()])),
                ]),
            ),
        ])
        .encode();
        let Some(Message::Reply { tid, reply }) = parse(&reply) else {
            panic!("not a reply");
        };
        assert_eq!(tid, 99);
        assert_eq!(reply.value_id, Some(value.id));
        assert_eq!(reply.token, Some(b"tok".to_vec()));
        assert_eq!(reply.values, vec![value]);
        assert_eq!(
            reply.nodes,
            vec![Node {
                id: id(4),
                address: address(4),
            }]
        );
    }

    #[test]
    fn errors_binary_tids_and_queries_parse() {
        let error = MsgValue::map([
            ("t", MsgValue::bin([0, 0, 1, 2])),
            ("y", MsgValue::str("e")),
            (
                "e",
                MsgValue::Array(vec![MsgValue::Uint(401), MsgValue::str("Unauthorized")]),
            ),
        ])
        .encode();
        assert_eq!(
            parse(&error),
            Some(Message::Error {
                tid: 0x0000_0102,
                code: 401,
            })
        );
        assert_eq!(parse(&ping(1, &id(1))), Some(Message::Query));
        assert_eq!(parse(b"garbage"), None);
    }

    #[test]
    fn fragment_assembler_reassembles_normal_and_reordered_value_data() {
        let v0 = StoredValue::from_payload(vec![0xab; 400]);
        let v1 = StoredValue::from_payload(vec![0xcd; 350]);
        let b0 = v0.to_msgpack().encode();
        let b1 = v1.to_msgpack().encode();
        let peer = address(9);
        let tid = 77;

        // Parse a header reply announcing fragmented value sizes.
        let header_pkt = MsgValue::map([
            ("t", MsgValue::Uint(u64::from(tid))),
            ("y", MsgValue::str("r")),
            (
                "r",
                MsgValue::map([
                    ("id", MsgValue::bin(id(9))),
                    (
                        "values",
                        MsgValue::Array(vec![
                            MsgValue::Uint(b0.len() as u64),
                            MsgValue::Uint(b1.len() as u64),
                        ]),
                    ),
                ]),
            ),
        ])
        .encode();
        let Some(Message::Reply { reply, .. }) = parse(&header_pkt) else {
            panic!("expected reply");
        };
        assert_eq!(reply.value_parts, vec![(0, b0.len()), (1, b1.len())]);

        // ValueData arrives partially BEFORE the reply header (UDP reordering).
        let mut assembler = FragmentAssembler::default();
        let part0_second = MsgValue::map([
            ("t", MsgValue::Uint(u64::from(tid))),
            ("y", MsgValue::str("p")),
            (
                "p",
                MsgValue::Map(vec![(
                    MsgValue::Uint(0),
                    MsgValue::map([
                        ("o", MsgValue::Uint(200)),
                        ("d", MsgValue::bin(b0[200..].to_vec())),
                    ]),
                )]),
            ),
        ])
        .encode();
        let Some(Message::ValueData { fragments, .. }) = parse(&part0_second) else {
            panic!("expected ValueData");
        };
        assert!(assembler.on_value_data(tid, peer, fragments).is_empty());

        // Header arrives, still incomplete.
        assert!(
            assembler
                .on_reply_parts(tid, peer, &reply.value_parts)
                .is_empty()
        );
        assert!(assembler.is_pending(tid, peer));

        // Overlapping duplicate fragment is ignored safely.
        assert!(
            assembler
                .on_value_data(tid, peer, vec![(0, 190, b0[190..210].to_vec())])
                .is_empty()
        );

        // First half of v0 completes v0.
        let done0 = assembler.on_value_data(tid, peer, vec![(0, 0, b0[..200].to_vec())]);
        assert_eq!(done0, vec![v0]);
        assert!(assembler.is_pending(tid, peer));

        // Single chunk completes v1 and clears pending state.
        let done1 = assembler.on_value_data(tid, peer, vec![(1, 0, b1)]);
        assert_eq!(done1, vec![v1]);
        assert!(!assembler.is_pending(tid, peer));
        assert!(!assembler.has_pending());
    }

    /// A small simulated DHT: node n (1..=40) knows the nodes n-2..n+2, and the value lives on
    /// the nodes closest to the target. The lookup has to walk there from one router.
    #[test]
    fn a_lookup_walks_to_the_closest_nodes_and_stops() {
        let target = id(30);
        let router = address(200);
        let mut lookup = Lookup::new(target, &[router], 0);
        let neighbours = |n: u8| -> Vec<Node> {
            (n.saturating_sub(2).max(1)..=(n + 2).min(40))
                .filter(|&m| m != n)
                .map(|m| Node {
                    id: id(m),
                    address: address(m),
                })
                .collect()
        };
        let mut now = 0;
        let mut rounds = 0;
        while !lookup.done() {
            rounds += 1;
            assert!(rounds < 100, "the lookup does not end");
            let queries = lookup.poll(now);
            for (to, tid) in queries {
                let n = if to == router {
                    1
                } else {
                    to.ip()
                        .to_string()
                        .rsplit('.')
                        .next()
                        .unwrap()
                        .parse()
                        .unwrap()
                };
                // Node 20 never answers: the lookup must step around it.
                if n == 20 {
                    continue;
                }
                let reply = Reply {
                    id: Some(id(n)),
                    nodes: if to == router {
                        vec![Node {
                            id: id(10),
                            address: address(10),
                        }]
                    } else {
                        neighbours(n)
                    },
                    token: Some(vec![n]),
                    ..Reply::default()
                };
                assert!(lookup.on_reply(tid, to, &reply));
            }
            now += QUERY_TIMEOUT;
        }
        let writable: Vec<SocketAddr> = lookup
            .writable()
            .into_iter()
            .map(|(address, _)| address)
            .collect();
        assert!(writable.contains(&address(30)), "{writable:?}");
        assert!(!writable.contains(&address(20)));
        // A reply to no query of this lookup is not taken.
        assert!(!lookup.on_reply(999_999, address(30), &Reply::default()));
    }

    #[test]
    fn parse_rejects_non_public_node_addresses() {
        let mut raw_nodes = Vec::new();
        for addr in [
            SocketAddr::from(([127, 0, 0, 1], 4222)),
            SocketAddr::from(([10, 0, 0, 1], 4222)),
            SocketAddr::from(([192, 168, 1, 1], 4222)),
            SocketAddr::from(([224, 0, 0, 1], 4222)),
            SocketAddr::from(([169, 254, 1, 1], 4222)),
            SocketAddr::from(([93, 184, 216, 34], 4222)),
        ] {
            raw_nodes.extend(compact(&[(id(1), addr)]));
        }
        let datagram = MsgValue::map([
            ("t", MsgValue::Uint(1)),
            ("y", MsgValue::str("r")),
            (
                "r",
                MsgValue::map([
                    ("id", MsgValue::bin(id(2))),
                    ("n4", MsgValue::bin(raw_nodes)),
                ]),
            ),
        ])
        .encode();
        let Some(Message::Reply { reply, .. }) = parse(&datagram) else {
            panic!("expected reply");
        };
        assert_eq!(reply.nodes.len(), 1);
        assert_eq!(
            reply.nodes[0].address,
            SocketAddr::from(([93, 184, 216, 34], 4222))
        );
    }

    #[test]
    fn parse_rejects_special_use_ips_oversized_datagrams_and_excess_nodes() {
        let mut raw_v4 = Vec::new();
        for addr in [
            SocketAddr::from(([0, 1, 2, 3], 4222)),
            SocketAddr::from(([100, 64, 0, 1], 4222)),
            SocketAddr::from(([100, 127, 255, 254], 4222)),
            SocketAddr::from(([198, 18, 0, 1], 4222)),
            SocketAddr::from(([192, 0, 0, 1], 4222)),
            SocketAddr::from(([240, 0, 0, 1], 4222)),
            SocketAddr::from(([93, 184, 216, 34], 4222)),
        ] {
            raw_v4.extend(compact(&[(id(1), addr)]));
        }
        let mut raw_v6 = Vec::new();
        for ip in [
            "2001:db8::1",
            "fec0::1",
            "100::1",
            "64:ff9b::1",
            "64:ff9b:1::1",
            "2606:4700:4700::1111",
        ] {
            let v6: Ipv6Addr = ip.parse().unwrap();
            raw_v6.extend_from_slice(&id(2));
            raw_v6.extend_from_slice(&v6.octets());
            raw_v6.extend_from_slice(&4222u16.to_be_bytes());
        }
        let datagram = MsgValue::map([
            ("t", MsgValue::Uint(2)),
            ("y", MsgValue::str("r")),
            (
                "r",
                MsgValue::map([
                    ("id", MsgValue::bin(id(3))),
                    ("n4", MsgValue::bin(raw_v4)),
                    ("n6", MsgValue::bin(raw_v6)),
                ]),
            ),
        ])
        .encode();
        let Some(Message::Reply { reply, .. }) = parse(&datagram) else {
            panic!("expected reply");
        };
        assert_eq!(
            reply.nodes,
            vec![
                Node {
                    id: id(1),
                    address: SocketAddr::from(([93, 184, 216, 34], 4222)),
                },
                Node {
                    id: id(2),
                    address: "[2606:4700:4700::1111]:4222".parse().unwrap(),
                },
            ]
        );

        // Oversized KRPC datagrams are rejected before MessagePack decoding.
        let huge = vec![0x80; MAX_KRPC_BYTES + 1];
        assert_eq!(parse(&huge), None);

        // Excess nodes in a single reply are bounded to MAX_REPLY_NODES.
        let mut many_nodes = Vec::new();
        for i in 1..=(MAX_REPLY_NODES + 20) {
            let mut node_id = [0u8; 20];
            node_id[0] = i as u8;
            let addr = SocketAddr::from(([93, 184, 216, i as u8], 4222));
            many_nodes.extend(compact(&[(node_id, addr)]));
        }
        let capped = MsgValue::map([
            ("t", MsgValue::Uint(3)),
            ("y", MsgValue::str("r")),
            (
                "r",
                MsgValue::map([
                    ("id", MsgValue::bin(id(4))),
                    ("n4", MsgValue::bin(many_nodes)),
                ]),
            ),
        ])
        .encode();
        let Some(Message::Reply { reply, .. }) = parse(&capped) else {
            panic!("expected reply");
        };
        assert_eq!(reply.nodes.len(), MAX_REPLY_NODES);
    }

    #[test]
    fn lookup_caps_per_ip_preserves_answered_nodes_and_enforces_query_budget() {
        let target = [0u8; 20];
        let router = SocketAddr::from(([93, 184, 216, 200], 4222));
        let mut lookup = Lookup::new(target, &[router], 0);
        let queries = lookup.poll(0);
        assert_eq!(queries.len(), 1);
        let (to, tid) = queries[0];
        assert_eq!(to, router);

        // One IP pretending to be 10 distinct nodes is capped to MAX_CANDIDATES_PER_IP.
        let flood_ip = Ipv4Addr::new(93, 184, 216, 50);
        let same_ip_nodes: Vec<Node> = (0..10u16)
            .map(|p| {
                let mut nid = [0x80; 20];
                nid[19] = p as u8;
                Node {
                    id: nid,
                    address: SocketAddr::new(IpAddr::V4(flood_ip), 7000 + p),
                }
            })
            .collect();
        let reply = Reply {
            id: Some([0xff; 20]),
            nodes: same_ip_nodes,
            token: Some(b"router-tok".to_vec()),
            ..Reply::default()
        };
        assert!(lookup.on_reply(tid, to, &reply));
        assert_eq!(
            lookup
                .candidates
                .iter()
                .filter(|c| c.address.ip() == IpAddr::V4(flood_ip))
                .count(),
            MAX_CANDIDATES_PER_IP
        );

        // Now flood replies with >256 distinct IPs carrying fabricated IDs closer to target
        // than `router` ([0xff; 20]): `router` (Answered with token) must NOT be evicted,
        // and the lookup must terminate once MAX_LOOKUP_QUERIES is reached.
        let mut next_ip = 1u32;
        let mut now = 100u64;
        let mut total_queries = 1usize;
        while !lookup.done() {
            let batch = lookup.poll(now);
            total_queries += batch.len();
            assert!(
                total_queries <= MAX_LOOKUP_QUERIES,
                "exceeded MAX_LOOKUP_QUERIES: {total_queries}"
            );
            for (peer, qtid) in batch {
                let mut fabricated = Vec::new();
                for _ in 0..MAX_REPLY_NODES {
                    let ip_idx = next_ip;
                    next_ip += 1;
                    // Strictly decreasing XOR distance toward `target = [0; 20]` simulates an
                    // adversarial infinite-descent Sybil chain.
                    let mut nid = [0u8; 20];
                    nid[16..20].copy_from_slice(&(u32::MAX - ip_idx).to_be_bytes());
                    let ip = Ipv4Addr::new(
                        93,
                        ((ip_idx >> 16) & 0xff) as u8,
                        ((ip_idx >> 8) & 0xff) as u8,
                        (ip_idx & 0xff).max(1) as u8,
                    );
                    fabricated.push(Node {
                        id: nid,
                        address: SocketAddr::new(IpAddr::V4(ip), 4222),
                    });
                }
                let mut peer_id = [0x40; 20];
                peer_id[16..20].copy_from_slice(&(total_queries as u32).to_be_bytes());
                let rep = Reply {
                    id: Some(peer_id),
                    nodes: fabricated,
                    token: None,
                    ..Reply::default()
                };
                assert!(lookup.on_reply(qtid, peer, &rep));
            }
            now += 10;
        }
        assert_eq!(total_queries, MAX_LOOKUP_QUERIES);
        assert!(
            lookup.writable().iter().any(|(addr, _)| *addr == router),
            "answered router with token was evicted by unverified fresh nodes"
        );
    }

    /// Live smoke test against public OpenDHT (`bootstrap.jami.net:4222`). Ignored by default so
    /// offline unit tests stay hermetic; run explicitly with `--ignored` to verify real wire
    /// compatibility against live OpenDHT peers.
    #[test]
    #[ignore]
    fn live_opendht_put_and_get_roundtrip_against_bootstrap() {
        let bootstrap: Vec<String> = crate::DHT_BOOTSTRAP
            .iter()
            .map(|entry| (*entry).to_owned())
            .collect();
        let node = crate::node::Node::bind(crate::node::any_dual_stack(), bootstrap).unwrap();
        let secret: crate::crypto::Key = crate::crypto::random();
        let keys = crate::record::Keys::new(secret);
        let now = crate::node::unix_now();
        let win = crate::record::window(now);
        let record = crate::record::Record {
            role: crate::record::Role::Host,
            time: now,
            session: crate::crypto::random(),
            peer_session: [0; 16],
            nat: crate::record::Nat::Cone,
            endpoints: vec!["203.0.113.42:40000".parse().unwrap()],
            ports: Some(crate::record::Ports {
                http: 47989,
                https: 47984,
                rtsp: 48010,
                video: 47998,
                audio: 48000,
                control: 47999,
                mic: 48001,
            }),
        };
        let target = keys.target(crate::record::Role::Host, win);
        let stored = record.stored_value(&keys, crate::crypto::random());
        let confirmed = node.put(&target, &stored);
        assert!(
            confirmed > 0,
            "expected at least one live OpenDHT node to confirm put"
        );
        let (values, _) = node.get(&target);
        let decoded = values
            .iter()
            .filter_map(|v| {
                crate::record::Record::from_value(&keys, crate::record::Role::Host, win, v)
            })
            .max_by_key(|r| r.time);
        node.stop();
        assert_eq!(decoded, Some(record));
    }
}
