//! The rendezvous records and every key internet play derives from a paired device's secret.
//!
//! The host makes one 32-byte secret per paired device and gives it to that device over the
//! paired HTTPS connection (`/internet-play/v1`). Both derive from it, with HKDF:
//!
//! - per hour ([`WINDOW_SECONDS`]) a 20-byte OpenDHT `InfoHash` target per role
//!   ([`Keys::target`]): the DHT never sees the same target for long, nor one target for two
//!   devices, and a node observing publishes cannot link two hours without the secret;
//! - the key that seals and authenticates the records with ChaCha20-Poly1305, so OpenDHT nodes
//!   see neither address, port, nor timestamp — only opaque encrypted bytes;
//! - per connection, from both sides' session nonces, the punched path's tag and keys.
//!
//! The host publishes its record (public endpoints, its ports, a session nonce) for every device;
//! a device that wants in publishes its own (endpoints, a fresh nonce, and the host session it
//! read), and both punch at once.

use crate::{
    crypto::{self, Aead, Key},
    dht::{Id, StoredValue},
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

pub const VERSION: u8 = 1;
/// An OpenDHT target rotates every hour; readers also try the previous window when relevant.
pub const WINDOW_SECONDS: u64 = 3600;
/// How old a device's record may be for the host to answer it.
pub const CLIENT_FRESH_SECONDS: u64 = 120;
/// The most endpoints a record carries.
pub const MAX_ENDPOINTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Host = 1,
    Client = 2,
    /// An away wake relay's record ([`crate::wake_relay`]): its endpoints and session, under a
    /// device's wake secret, never a host's internet play one.
    WakeRelay = 3,
    /// A device asking a wake relay for a wake: its endpoints, and the relay session it read.
    WakeRequester = 4,
}

impl Role {
    fn from_byte(byte: u8) -> Option<Self> {
        Some(match byte {
            1 => Role::Host,
            2 => Role::Client,
            3 => Role::WakeRelay,
            4 => Role::WakeRequester,
            _ => return None,
        })
    }
}

pub fn window(unix_seconds: u64) -> u64 {
    unix_seconds / WINDOW_SECONDS
}

/// The keys of one paired device.
#[derive(Clone)]
pub struct Keys {
    secret: Key,
}

/// The tag and keys of one punched path.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PathKeys {
    pub tag: [u8; 8],
    pub host_to_client: Key,
    pub client_to_host: Key,
}

impl std::fmt::Debug for PathKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PathKeys")
            .field("tag", &self.tag)
            .finish_non_exhaustive()
    }
}

impl Keys {
    pub fn new(secret: Key) -> Self {
        Self { secret }
    }

    /// The 20-byte OpenDHT `InfoHash` for `role` in `window`: derived via HKDF-SHA256 from the
    /// paired device secret, rotating every hour so publishes in different hours are unlinkable.
    pub fn target(&self, role: Role, window: u64) -> Id {
        let mut context = [0u8; 9];
        context[0] = role as u8;
        context[1..].copy_from_slice(&window.to_be_bytes());
        let mut id = [0u8; 20];
        crypto::derive(&self.secret, b"opendht target", &context, &mut id);
        id
    }

    /// Returns `(window, target)` pairs for concurrent lookup of `role`: current window followed
    /// by the previous window when included.
    pub(crate) fn lookup_targets(
        &self,
        role: Role,
        unix: u64,
        previous_only_when_fresh: bool,
    ) -> Vec<(u64, Id)> {
        let current = window(unix);
        let mut out = vec![(current, self.target(role, current))];
        let previous = current.saturating_sub(1);
        let include_previous = previous != current
            && (!previous_only_when_fresh || unix % WINDOW_SECONDS <= CLIENT_FRESH_SECONDS);
        if include_previous {
            out.push((previous, self.target(role, previous)));
        }
        out
    }

    fn record_key(&self) -> Key {
        crypto::derive_key(&self.secret, b"record", &[])
    }

    /// The tag a device's punches carry for a host session: how the host finds the device.
    pub fn device_tag(&self, host_session: &[u8; 16]) -> [u8; 8] {
        let mut tag = [0; 8];
        crypto::derive(&self.secret, b"path tag", host_session, &mut tag);
        tag
    }

    pub fn path(&self, host_session: &[u8; 16], client_session: &[u8; 16]) -> PathKeys {
        let mut context = host_session.to_vec();
        context.extend_from_slice(client_session);
        PathKeys {
            tag: self.device_tag(host_session),
            host_to_client: crypto::derive_key(&self.secret, b"path host to client", &context),
            client_to_host: crypto::derive_key(&self.secret, b"path client to host", &context),
        }
    }
}

/// The host's ports, which a device binds on loopback for the tunnel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ports {
    pub http: u16,
    pub https: u16,
    pub rtsp: u16,
    pub video: u16,
    pub audio: u16,
    pub control: u16,
    pub mic: u16,
}

impl Ports {
    fn list(&self) -> [u16; 7] {
        [
            self.http,
            self.https,
            self.rtsp,
            self.video,
            self.audio,
            self.control,
            self.mic,
        ]
    }
    fn from_list(list: [u16; 7]) -> Self {
        let [http, https, rtsp, video, audio, control, mic] = list;
        Self {
            http,
            https,
            rtsp,
            video,
            audio,
            control,
            mic,
        }
    }
}

/// What the NAT in front of a side does, as far as it knows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Nat {
    #[default]
    Unknown = 0,
    /// The address is public: no NAT.
    None = 1,
    /// Endpoint-independent mapping: the STUN address is the one peers see.
    Cone = 2,
    /// Endpoint-dependent mapping: peers see other ports.
    Symmetric = 3,
}

impl Nat {
    fn from_byte(byte: u8) -> Self {
        match byte {
            1 => Nat::None,
            2 => Nat::Cone,
            3 => Nat::Symmetric,
            _ => Nat::Unknown,
        }
    }
    pub fn from_mapping(mapping: crate::stun::Mapping) -> Self {
        match mapping {
            crate::stun::Mapping::None => Nat::None,
            crate::stun::Mapping::Independent => Nat::Cone,
            crate::stun::Mapping::Dependent => Nat::Symmetric,
            crate::stun::Mapping::Unknown => Nat::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub role: Role,
    /// Unix seconds when it was written.
    pub time: u64,
    /// This side's session nonce.
    pub session: [u8; 16],
    /// A device's record: the host session it answers. Zero in the host's.
    pub peer_session: [u8; 16],
    pub nat: Nat,
    pub endpoints: Vec<SocketAddr>,
    /// The host's ports; None in a device's record.
    pub ports: Option<Ports>,
}

impl Record {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![VERSION, self.role as u8];
        out.extend_from_slice(&self.time.to_be_bytes());
        out.extend_from_slice(&self.session);
        out.extend_from_slice(&self.peer_session);
        out.push(self.nat as u8);
        let endpoints = &self.endpoints[..self.endpoints.len().min(MAX_ENDPOINTS)];
        out.push(endpoints.len() as u8);
        for endpoint in endpoints {
            match endpoint.ip() {
                IpAddr::V4(ip) => {
                    out.push(4);
                    out.extend_from_slice(&ip.octets());
                }
                IpAddr::V6(ip) => {
                    out.push(6);
                    out.extend_from_slice(&ip.octets());
                }
            }
            out.extend_from_slice(&endpoint.port().to_be_bytes());
        }
        match self.ports {
            Some(ports) => {
                out.push(1);
                ports
                    .list()
                    .iter()
                    .for_each(|port| out.extend_from_slice(&port.to_be_bytes()));
            }
            None => out.push(0),
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let mut reader = Reader { bytes, at: 0 };
        if reader.byte()? != VERSION {
            return None;
        }
        let role = Role::from_byte(reader.byte()?)?;
        let time = u64::from_be_bytes(reader.take(8)?.try_into().unwrap());
        let session = reader.take(16)?.try_into().unwrap();
        let peer_session = reader.take(16)?.try_into().unwrap();
        let nat = Nat::from_byte(reader.byte()?);
        let count = reader.byte()? as usize;
        if count > MAX_ENDPOINTS {
            return None;
        }
        let mut endpoints = Vec::with_capacity(count);
        for _ in 0..count {
            let ip = match reader.byte()? {
                4 => IpAddr::V4(Ipv4Addr::from(
                    <[u8; 4]>::try_from(reader.take(4)?).unwrap(),
                )),
                6 => IpAddr::V6(Ipv6Addr::from(
                    <[u8; 16]>::try_from(reader.take(16)?).unwrap(),
                )),
                _ => return None,
            };
            let port = u16::from_be_bytes(reader.take(2)?.try_into().unwrap());
            let endpoint = SocketAddr::new(ip, port);
            if crate::overlay::is_virtual(endpoint) {
                return None;
            }
            endpoints.push(endpoint);
        }
        let ports = match reader.byte()? {
            0 => None,
            1 => {
                let mut list = [0u16; 7];
                for port in &mut list {
                    *port = u16::from_be_bytes(reader.take(2)?.try_into().unwrap());
                }
                Some(Ports::from_list(list))
            }
            _ => return None,
        };
        // Later versions may append fields; this one reads what it knows.
        Some(Self {
            role,
            time,
            session,
            peer_session,
            nat,
            endpoints,
            ports,
        })
    }

    /// The sealed form stored in the DHT: a random nonce, then the encrypted record.
    pub fn seal(&self, keys: &Keys, nonce: [u8; 12]) -> Vec<u8> {
        let mut body = self.encode();
        Aead::new(&keys.record_key()).seal(nonce, &aad(self.role), &mut body);
        let mut out = nonce.to_vec();
        out.extend_from_slice(&body);
        out
    }

    /// Opens a sealed record of `role`; None when it is not one, or not this device's.
    pub fn open(keys: &Keys, role: Role, sealed: &[u8]) -> Option<Self> {
        if sealed.len() < 12 + crypto::TAG_BYTES {
            return None;
        }
        let nonce: [u8; 12] = sealed[..12].try_into().unwrap();
        let mut body = sealed[12..].to_vec();
        if !Aead::new(&keys.record_key()).open(nonce, &aad(role), &mut body) {
            return None;
        }
        Self::decode(&body).filter(|record| record.role == role)
    }

    /// Wraps this sealed record as an OpenDHT [`StoredValue`] with a deterministic non-zero ID.
    pub fn stored_value(&self, keys: &Keys, nonce: [u8; 12]) -> StoredValue {
        StoredValue::from_payload(self.seal(keys, nonce))
    }

    /// Opens an OpenDHT [`StoredValue`] for `role` in `expected_window`, verifying both the
    /// AEAD seal and that the record's timestamp belongs to `expected_window`.
    pub fn from_value(
        keys: &Keys,
        role: Role,
        expected_window: u64,
        value: &StoredValue,
    ) -> Option<Self> {
        Self::open(keys, role, &value.data).filter(|record| window(record.time) == expected_window)
    }
}

fn aad(role: Role) -> [u8; 13] {
    let mut aad = *b"rl-ip-record\0";
    aad[12] = role as u8;
    aad
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let slice = self.bytes.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(slice)
    }
    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|slice| slice[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_record() -> Record {
        Record {
            role: Role::Host,
            time: 1_800_000_000,
            session: [1; 16],
            peer_session: [0; 16],
            nat: Nat::Cone,
            endpoints: vec![
                "203.0.113.5:40000".parse().unwrap(),
                "[2001:db8::5]:40000".parse().unwrap(),
            ],
            ports: Some(Ports {
                http: 47989,
                https: 47984,
                rtsp: 48010,
                video: 47998,
                audio: 48000,
                control: 47999,
                mic: 48001,
            }),
        }
    }

    #[test]
    fn ipv6_only_records_round_trip() {
        let mut record = host_record();
        record.endpoints = vec![
            "[2606:4700:4700::1111]:40000".parse().unwrap(),
            "[2001:4860:4860::8888]:40001".parse().unwrap(),
        ];
        assert_eq!(Record::decode(&record.encode()), Some(record));
    }

    #[test]
    fn records_round_trip() {
        let record = host_record();
        assert_eq!(Record::decode(&record.encode()), Some(record));
        assert_eq!(Record::decode(&[2, 1]), None);
        assert_eq!(Record::decode(&host_record().encode()[..20]), None);
    }

    #[test]
    fn only_the_paired_device_opens_records_and_window_is_checked() {
        let keys = Keys::new([9; 32]);
        let other = Keys::new([10; 32]);
        let record = host_record();
        let sealed = record.seal(&keys, [3; 12]);
        assert_eq!(
            Record::open(&keys, Role::Host, &sealed),
            Some(record.clone())
        );
        assert_eq!(Record::open(&other, Role::Host, &sealed), None);
        assert_eq!(Record::open(&keys, Role::Client, &sealed), None);
        assert_eq!(Record::open(&keys, Role::WakeRelay, &sealed), None);

        let mut relay = record.clone();
        relay.role = Role::WakeRelay;
        relay.ports = None;
        let sealed_relay = relay.seal(&keys, [5; 12]);
        assert_eq!(
            Record::open(&keys, Role::WakeRelay, &sealed_relay),
            Some(relay)
        );
        assert_eq!(Record::open(&keys, Role::Host, &sealed_relay), None);
        assert_eq!(
            Record::open(&keys, Role::WakeRequester, &sealed_relay),
            None
        );

        let win = window(record.time);
        let value = record.stored_value(&keys, [4; 12]);
        assert_ne!(value.id, 0);
        assert_eq!(
            Record::from_value(&keys, Role::Host, win, &value),
            Some(record.clone())
        );
        // Cross-window replay is refused.
        assert_eq!(Record::from_value(&keys, Role::Host, win + 1, &value), None);
        assert_eq!(Record::from_value(&other, Role::Host, win, &value), None);
        assert_eq!(Record::from_value(&keys, Role::Client, win, &value), None);
    }

    #[test]
    fn names_and_paths_differ_per_device_window_and_session() {
        let a = Keys::new([1; 32]);
        let b = Keys::new([2; 32]);
        assert_ne!(a.target(Role::Host, 5), b.target(Role::Host, 5));
        assert_ne!(a.target(Role::Host, 5), a.target(Role::Host, 6));
        assert_ne!(a.target(Role::Host, 5), a.target(Role::Client, 5));
        // The wake relay's roles name other targets than internet play's, under the same secret.
        for wake in [Role::WakeRelay, Role::WakeRequester] {
            assert_ne!(a.target(wake, 5), a.target(Role::Host, 5));
            assert_ne!(a.target(wake, 5), a.target(Role::Client, 5));
        }
        assert_ne!(
            a.target(Role::WakeRelay, 5),
            a.target(Role::WakeRequester, 5)
        );
        let path = a.path(&[1; 16], &[2; 16]);
        assert_eq!(path, a.path(&[1; 16], &[2; 16]));
        assert_ne!(path.host_to_client, path.client_to_host);
        assert_ne!(
            path.host_to_client,
            a.path(&[1; 16], &[3; 16]).host_to_client
        );
        assert_eq!(path.tag, a.path(&[1; 16], &[3; 16]).tag);
        assert_ne!(path.tag, b.path(&[1; 16], &[2; 16]).tag);
        // A worst-case record fits well below OpenDHT's single-packet value limit (600 B).
        let mut big = host_record();
        big.endpoints = vec!["[2001:db8::1]:1".parse().unwrap(); MAX_ENDPOINTS];
        let packed = big.stored_value(&a, [0; 12]).to_msgpack().encode();
        assert!(
            packed.len() < 600,
            "packed value {} B >= 600 B",
            packed.len()
        );
        assert!(packed.len() < crate::dht::MAX_VALUE);
    }

    #[test]
    fn path_keys_debug_redacts_secrets() {
        let keys = Keys::new([0x7b; 32]);
        let path = keys.path(&[1; 16], &[2; 16]);
        let debug = format!("{path:?}");
        assert!(!debug.contains("host_to_client"), "{debug}");
        assert!(!debug.contains("client_to_host"), "{debug}");
        assert!(!debug.contains(&format!("{:?}", path.host_to_client)));
        assert!(!debug.contains(&format!("{:?}", path.client_to_host)));
    }
}
