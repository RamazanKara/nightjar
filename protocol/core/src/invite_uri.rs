//! The link a host hands out to invite a friend over the internet:
//! `rubylight://invite#v=1&k=&id=&fp=&name=&exp=&perm=&ports=` and optional path hints.
//!
//! Everything is in the fragment, so no web server ever receives the link, and the custom scheme
//! never leaves the device that opens it. `k` is the invite's 32-byte secret: the client derives
//! the rendezvous secret and the pairing PIN from it (`rubylight_traverse::invite`). `fp` is the
//! SHA-256 of the host certificate's DER: a client must refuse to pair when the certificate the
//! host presents does not hash to it. `name`, `exp` and `perm` are shown in the confirmation only;
//! the host keeps and enforces its own copy. The optional `s`, `e`, `nat`, `v6`, `ip4` and
//! `mapped` let the first path start before the DHT lookup ends.
//!
//! A link can come from any web page or message, so whatever opens one asks first, showing
//! [`InviteUri::shown_name`].

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::{self, Write};
use core::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::pairing_uri::{decode, encode, fingerprint, hex_digit, shown_text};

/// Scheme and path of every invite link; the rest is the fragment.
pub const PREFIX: &str = "rubylight://invite#";
/// The same link as Windows' shell hands it to its handler: it adds the empty path's slash.
const SHELL_PREFIX: &str = "rubylight://invite/#";
/// Static HTTPS wrapper whose fragment carries the same payload without ever hitting the server.
pub const WEB_PREFIX: &str = "https://rubylight.de/invite#";
/// The same static HTTPS wrapper with the trailing slash Astro serves (`/invite/`).
pub const WEB_SLASH_PREFIX: &str = "https://rubylight.de/invite/#";
/// The v1 link version this module still reads for older hosts.
pub const VERSION: u32 = 1;
/// The v2 compact, IP-free invite link version.
pub const VERSION_V2: u32 = 2;
/// Length of an introduction server's invite identifier, in bytes (14 base64url chars).
pub const INVITE_ID_LEN: usize = 10;
/// The longest link read, in bytes.
pub const MAX_LEN: usize = crate::pairing_uri::MAX_LEN;
/// What a guest may do, as the link and the host's API spell it.
pub const PERMISSIONS: [&str; 3] = ["view", "controller", "controller-keyboard-mouse"];
/// At most this many public endpoints, IPv6 addresses and LAN IPv4 addresses are read.
const MAX_ENDPOINTS: usize = 4;
const MAX_IPV6: usize = 2;
const MAX_LAN: usize = 4;
/// The longest host ID read.
const MAX_ID_LEN: usize = 64;
/// The longest host display name read in a v2 link.
const MAX_NAME_LEN: usize = 256;
/// The longest introduction server `host[:port]` string read in a v2 link.
const MAX_SERVER_LEN: usize = 255;

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn push_b64url(out: &mut String, bytes: &[u8]) {
    let mut i = 0;
    while i < bytes.len() {
        let b0 = u32::from(bytes[i]);
        let b1 = if i + 1 < bytes.len() {
            u32::from(bytes[i + 1])
        } else {
            0
        };
        let b2 = if i + 2 < bytes.len() {
            u32::from(bytes[i + 2])
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64URL[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64URL[((n >> 12) & 0x3f) as usize] as char);
        if i + 1 < bytes.len() {
            out.push(B64URL[((n >> 6) & 0x3f) as usize] as char);
        }
        if i + 2 < bytes.len() {
            out.push(B64URL[(n & 0x3f) as usize] as char);
        }
        i += 3;
    }
}

fn b64url_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

/// Decodes exact canonical unpadded base64url of `N` bytes (rejecting non-zero trailing pad bits).
fn decode_b64url_exact<const N: usize>(text: &str) -> Option<[u8; N]> {
    let expected_chars = (N * 8).div_ceil(6);
    let src = text.as_bytes();
    if src.len() != expected_chars {
        return None;
    }
    let mut out = [0u8; N];
    let mut pos = 0usize;
    let mut i = 0usize;
    while i < src.len() {
        let rem = src.len() - i;
        let v0 = u32::from(b64url_val(src[i])?);
        let v1 = u32::from(b64url_val(*src.get(i + 1)?)?);
        match rem {
            2 => {
                // 12 bits -> 1 byte + 4 trailing bits that MUST be zero.
                if (v1 & 0x0f) != 0 {
                    return None;
                }
                out[pos] = ((v0 << 2) | (v1 >> 4)) as u8;
                pos += 1;
                i += 2;
            }
            3 => {
                // 18 bits -> 2 bytes + 2 trailing bits that MUST be zero.
                let v2 = u32::from(b64url_val(src[i + 2])?);
                if (v2 & 0x03) != 0 {
                    return None;
                }
                let n = (v0 << 10) | (v1 << 4) | (v2 >> 2);
                out[pos] = (n >> 8) as u8;
                out[pos + 1] = n as u8;
                pos += 2;
                i += 3;
            }
            _ => {
                let v2 = u32::from(b64url_val(src[i + 2])?);
                let v3 = u32::from(b64url_val(src[i + 3])?);
                let n = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
                out[pos] = (n >> 16) as u8;
                out[pos + 1] = (n >> 8) as u8;
                out[pos + 2] = n as u8;
                pos += 3;
                i += 4;
            }
        }
    }
    (pos == N).then_some(out)
}

fn short_perm(perm: &str) -> Option<&'static str> {
    match perm {
        "view" => Some("v"),
        "controller" => Some("c"),
        "controller-keyboard-mouse" => Some("ckm"),
        _ => None,
    }
}

fn expand_perm(short: &str) -> Option<&'static str> {
    match short {
        "v" => Some("view"),
        "c" => Some("controller"),
        "ckm" => Some("controller-keyboard-mouse"),
        _ => None,
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, _, _] = ip.octets();
    let is_cgnat = a == 100 && (b & 0xc0) == 64;
    !ip.is_loopback()
        && !ip.is_private()
        && !ip.is_link_local()
        && !ip.is_unspecified()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && !is_cgnat
}

fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_ipv4(v4);
    }
    let seg0 = ip.segments()[0];
    let is_ula = (seg0 & 0xfe00) == 0xfc00;
    let is_link_local = (seg0 & 0xffc0) == 0xfe80;
    !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast() && !is_ula && !is_link_local
}

fn valid_server_addr(text: &str) -> bool {
    if text.is_empty() || text.len() > MAX_SERVER_LEN {
        return false;
    }
    if !text
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'))
    {
        return false;
    }
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        let Some((ipv6, after)) = rest.split_once(']') else {
            return false;
        };
        let Ok(ip) = ipv6.parse::<Ipv6Addr>() else {
            return false;
        };
        if !is_public_ipv6(ip) {
            return false;
        }
        if after.is_empty() {
            (ipv6, None)
        } else if let Some(p) = after.strip_prefix(':') {
            (ipv6, Some(p))
        } else {
            return false;
        }
    } else if let Some((h, p)) = text.rsplit_once(':') {
        if h.contains(':') {
            return false;
        }
        (h, Some(p))
    } else {
        (text, None)
    };
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        if !is_public_ipv4(ip) {
            return false;
        }
    } else if let Ok(ip) = host.parse::<Ipv6Addr>() {
        if !is_public_ipv6(ip) {
            return false;
        }
    } else {
        let lower = host.to_ascii_lowercase();
        if lower == "localhost" || lower.ends_with(".localhost") || lower.ends_with(".local") {
            return false;
        }
    }
    if let Some(p) = port
        && number::<u16>(p).is_none_or(|n| n == 0)
    {
        return false;
    }
    true
}

/// Compact, IP-free invite link (version 2):
/// `rubylight://invite#v=2&k=<43b64>&fp=<43b64>&id=<uid>&name=<pct>&exp=<u64>&perm=<v|c|ckm>[&srv=<host[:port]>&i=<14b64>]`
/// or the static HTTPS wrapper `https://rubylight.de/invite#<same fragment>`.
///
/// Carries zero host IP addresses or port lists. The secret `k` is redacted from [`fmt::Debug`].
#[derive(Clone, PartialEq, Eq)]
pub struct InviteUriV2 {
    /// 256-bit root secret.
    pub secret: [u8; 32],
    /// SHA-256 of the host leaf TLS certificate DER.
    pub cert_sha256: [u8; 32],
    /// The host's `uniqueid`.
    pub unique_id: String,
    /// Untrusted host display name hint (sanitized via [`Self::shown_name`]).
    pub name: String,
    /// Untrusted expiry hint in unix seconds; host enforces its own deadline.
    pub expires: u64,
    /// Untrusted permission hint (`"view"`, `"controller"`, or `"controller-keyboard-mouse"`).
    pub permission: String,
    /// Optional introduction server `host[:port]` and its 10-byte `invite_id`.
    pub server: Option<(String, [u8; INVITE_ID_LEN])>,
}

/// Leaves out the secret so no log can carry it.
impl fmt::Debug for InviteUriV2 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteUriV2")
            .field("unique_id", &self.unique_id)
            .field("name", &self.name)
            .field("expires", &self.expires)
            .field("permission", &self.permission)
            .field("has_server", &self.server.is_some())
            .finish_non_exhaustive()
    }
}

impl InviteUriV2 {
    fn fragment(&self) -> Option<String> {
        let perm = short_perm(&self.permission)?;
        if self.unique_id.is_empty()
            || self.unique_id.len() > MAX_ID_LEN
            || !self
                .unique_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || self.name.len() > MAX_NAME_LEN
        {
            return None;
        }
        if let Some((srv, _)) = &self.server
            && !valid_server_addr(srv)
        {
            return None;
        }
        let mut out = String::from("v=2&k=");
        push_b64url(&mut out, &self.secret);
        out.push_str("&fp=");
        push_b64url(&mut out, &self.cert_sha256);
        out.push_str("&id=");
        encode(&mut out, &self.unique_id);
        out.push_str("&name=");
        encode(&mut out, &self.name);
        let _ = write!(out, "&exp={}&perm={perm}", self.expires);
        if let Some((srv, invite_id)) = &self.server {
            out.push_str("&srv=");
            encode(&mut out, srv);
            out.push_str("&i=");
            push_b64url(&mut out, invite_id);
        }
        (PREFIX.len() + out.len() <= MAX_LEN && WEB_PREFIX.len() + out.len() <= MAX_LEN)
            .then_some(out)
    }

    /// Canonical `rubylight://invite#v=2&...` link. Returns `None` if fields violate v2 bounds.
    pub fn try_to_uri(&self) -> Option<String> {
        let frag = self.fragment()?;
        let mut out = String::with_capacity(PREFIX.len() + frag.len());
        out.push_str(PREFIX);
        out.push_str(&frag);
        Some(out)
    }

    /// Canonical `rubylight://invite#v=2&...` link.
    pub fn to_uri(&self) -> String {
        self.try_to_uri()
            .expect("InviteUriV2 fields must satisfy v2 invariants")
    }

    /// Clickable `https://rubylight.de/invite#v=2&...` wrapper (fragment stays client-side).
    pub fn to_web_uri(&self) -> String {
        let frag = self
            .fragment()
            .expect("InviteUriV2 fields must satisfy v2 invariants");
        let mut out = String::with_capacity(WEB_PREFIX.len() + frag.len());
        out.push_str(WEB_PREFIX);
        out.push_str(&frag);
        out
    }

    /// Whether `text` begins with a v2-capable invite link prefix (app scheme or static web URL).
    pub fn is_link(text: &str) -> bool {
        let text = text.trim();
        text.starts_with(PREFIX)
            || text.starts_with(SHELL_PREFIX)
            || text.starts_with(WEB_PREFIX)
            || text.starts_with(WEB_SLASH_PREFIX)
    }

    /// Extracts a valid v2 invite link (app scheme or `https://rubylight.de/invite#...` / `/#...`)
    /// from pasted chat text.
    pub fn extract(text: &str) -> Option<&str> {
        Self::extract_valid(text).or_else(|| Self::extract_fallback(text))
    }

    fn extract_valid(text: &str) -> Option<&str> {
        Self::scan_tokens(text, |tok| Self::parse(tok).is_some())
    }

    fn extract_fallback(text: &str) -> Option<&str> {
        Self::scan_tokens(text, Self::is_link)
    }

    fn scan_tokens<'a>(text: &'a str, mut accept: impl FnMut(&str) -> bool) -> Option<&'a str> {
        for stem in ["https://rubylight.de/invite", "rubylight://invite"] {
            let mut offset = 0;
            let mut ws_end = 0;
            while offset < text.len() {
                let Some(rel) = text[offset..].find(stem) else {
                    break;
                };
                let start = offset + rel;
                let rest = &text[start..];
                if rest.starts_with(PREFIX)
                    || rest.starts_with(SHELL_PREFIX)
                    || rest.starts_with(WEB_PREFIX)
                    || rest.starts_with(WEB_SLASH_PREFIX)
                {
                    if ws_end <= start {
                        ws_end = rest
                            .find(char::is_whitespace)
                            .map_or(text.len(), |w| start + w);
                    }
                    let token = text[start..ws_end].trim_end_matches(|c| {
                        matches!(
                            c,
                            '>' | '"' | '\'' | ')' | ']' | '}' | '.' | ',' | ';' | '`' | '*' | '!'
                        )
                    });
                    if accept(token) {
                        return Some(token);
                    }
                }
                offset = start + stem.len();
            }
        }
        None
    }

    /// Strictly parses a v2 invite link. Closed key set `{v, k, fp, id, name, exp, perm, srv, i}`:
    /// rejects `v != 2`, unknown or IP/port keys (`e`, `v6`, `lan`, `ip4`, `ports`, `nat`, `s`,
    /// `mapped`, `u`), duplicates, non-canonical base64url, oversized links, or `?` before `#`.
    pub fn parse(uri: &str) -> Option<Self> {
        let uri = uri.trim();
        if uri.len() > MAX_LEN {
            return None;
        }
        let fragment = uri
            .strip_prefix(PREFIX)
            .or_else(|| uri.strip_prefix(SHELL_PREFIX))
            .or_else(|| uri.strip_prefix(WEB_PREFIX))
            .or_else(|| uri.strip_prefix(WEB_SLASH_PREFIX))?;
        let mut pairs: Vec<(&str, String)> = Vec::new();
        for part in fragment.split('&') {
            let (key, value) = part.split_once('=')?;
            if !matches!(
                key,
                "v" | "k" | "fp" | "id" | "name" | "exp" | "perm" | "srv" | "i"
            ) {
                return None;
            }
            if pairs.iter().any(|(seen, _)| *seen == key) {
                return None;
            }
            pairs.push((key, decode(value)?));
        }
        let take = |key: &str| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.clone())
        };
        let required = |key: &str| take(key).filter(|value| !value.is_empty());
        if required("v")? != "2" {
            return None;
        }
        let secret = decode_b64url_exact::<32>(&required("k")?)?;
        let cert_sha256 = decode_b64url_exact::<32>(&required("fp")?)?;
        let unique_id = required("id").filter(|id| {
            id.len() <= MAX_ID_LEN
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })?;
        let name = take("name").unwrap_or_default();
        if name.len() > MAX_NAME_LEN {
            return None;
        }
        let expires = number::<u64>(&required("exp")?)?;
        let permission = expand_perm(&required("perm")?)?.into();
        let server = match (take("srv"), take("i")) {
            (None, None) => None,
            (Some(srv), Some(id_text)) => {
                if !valid_server_addr(&srv) {
                    return None;
                }
                let invite_id = decode_b64url_exact::<INVITE_ID_LEN>(&id_text)?;
                Some((srv, invite_id))
            }
            _ => return None,
        };
        Some(Self {
            secret,
            cert_sha256,
            unique_id,
            name,
            expires,
            permission,
            server,
        })
    }

    pub fn shown_name(&self) -> String {
        shown_text(&self.name)
    }

    pub fn expired(&self, now: u64) -> bool {
        now >= self.expires
    }
}

/// Either a compact v2 invite link or a legacy v1 invite link from an older host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedInvite {
    V2(InviteUriV2),
    V1(InviteUri),
}

impl ParsedInvite {
    pub fn parse(uri: &str) -> Option<Self> {
        InviteUriV2::parse(uri)
            .map(Self::V2)
            .or_else(|| InviteUri::parse(uri).map(Self::V1))
    }

    pub fn extract(text: &str) -> Option<&str> {
        InviteUriV2::extract_valid(text)
            .or_else(|| InviteUri::extract_valid(text))
            .or_else(|| InviteUriV2::extract_fallback(text))
            .or_else(|| InviteUri::extract_fallback(text))
    }

    /// Whether `text` begins with any invite link prefix (app scheme or static web wrapper).
    pub fn is_link(text: &str) -> bool {
        InviteUriV2::is_link(text)
    }

    /// Whether `text` contains an invite link from a newer protocol version (`v > 2`).
    pub fn is_newer(text: &str) -> bool {
        let check = |candidate: &str| {
            let trimmed = candidate.trim();
            let Some(fragment) = trimmed
                .strip_prefix(PREFIX)
                .or_else(|| trimmed.strip_prefix(SHELL_PREFIX))
                .or_else(|| trimmed.strip_prefix(WEB_PREFIX))
                .or_else(|| trimmed.strip_prefix(WEB_SLASH_PREFIX))
            else {
                return false;
            };
            fragment
                .split('&')
                .find_map(|part| part.strip_prefix("v="))
                .and_then(|v| v.parse::<u32>().ok())
                .is_some_and(|v| v > VERSION_V2)
        };
        check(text) || InviteUriV2::scan_tokens(text, check).is_some()
    }

    pub fn is_v2(&self) -> bool {
        matches!(self, Self::V2(_))
    }

    pub fn version(&self) -> u32 {
        match self {
            Self::V2(_) => VERSION_V2,
            Self::V1(_) => VERSION,
        }
    }

    pub fn unique_id(&self) -> &str {
        match self {
            Self::V2(v2) => &v2.unique_id,
            Self::V1(v1) => &v1.unique_id,
        }
    }

    pub fn cert_sha256(&self) -> [u8; 32] {
        match self {
            Self::V2(v2) => v2.cert_sha256,
            Self::V1(v1) => v1.cert_sha256,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::V2(v2) => &v2.name,
            Self::V1(v1) => &v1.name,
        }
    }

    pub fn shown_name(&self) -> String {
        match self {
            Self::V2(v2) => v2.shown_name(),
            Self::V1(v1) => v1.shown_name(),
        }
    }

    pub fn expires(&self) -> u64 {
        match self {
            Self::V2(v2) => v2.expires,
            Self::V1(v1) => v1.expires,
        }
    }

    pub fn permission(&self) -> &str {
        match self {
            Self::V2(v2) => &v2.permission,
            Self::V1(v1) => &v1.permission,
        }
    }

    pub fn expired(&self, now: u64) -> bool {
        now >= self.expires()
    }

    pub fn to_uri(&self) -> String {
        match self {
            Self::V2(v2) => v2.to_uri(),
            Self::V1(v1) => v1.to_uri(),
        }
    }
}

/// The host's streaming ports, in the order of `ports=`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InvitePorts {
    pub http: u16,
    pub https: u16,
    pub rtsp: u16,
    pub video: u16,
    pub audio: u16,
    pub control: u16,
    /// 0 when the host takes no microphone.
    pub mic: u16,
}

/// A friend's invitation.
#[derive(Clone, PartialEq, Eq)]
pub struct InviteUri {
    /// The invite's secret.
    pub secret: [u8; 32],
    /// The host's `uniqueid`.
    pub unique_id: String,
    /// SHA-256 of the host certificate's DER.
    pub cert_sha256: [u8; 32],
    /// The host's name, for display.
    pub name: String,
    /// Unix seconds the link stops working, for display.
    pub expires: u64,
    /// One of [`PERMISSIONS`], for display.
    pub permission: String,
    pub ports: InvitePorts,
    /// The host's rendezvous session when the link was made.
    pub session: Option<[u8; 16]>,
    /// The host's public endpoints as STUN saw them.
    pub endpoints: Vec<SocketAddr>,
    /// `cone`, `symmetric` or empty when unknown.
    pub nat: String,
    /// The host's global IPv6 addresses.
    pub ipv6: Vec<Ipv6Addr>,
    /// The host's local-network IPv4 addresses, so a friend on the same network connects directly
    /// instead of punching through the router.
    pub lan: Vec<Ipv4Addr>,
    /// The router's public IPv4 address.
    pub external_ipv4: Option<Ipv4Addr>,
    /// Every streaming port is forwarded under its own number.
    pub mapped_ports: bool,
}

/// Leaves out the secret, so no log can carry it.
impl fmt::Debug for InviteUri {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InviteUri")
            .field("unique_id", &self.unique_id)
            .field("name", &self.name)
            .field("expires", &self.expires)
            .field("permission", &self.permission)
            .finish_non_exhaustive()
    }
}

fn push_hex(out: &mut String, bytes: &[u8]) {
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
}

fn hex16(text: &str) -> Option<[u8; 16]> {
    let bytes = text.as_bytes();
    if bytes.len() != 32 {
        return None;
    }
    let mut out = [0; 16];
    for (index, pair) in bytes.chunks(2).enumerate() {
        out[index] = (hex_digit(pair[0])? << 4) | hex_digit(pair[1])?;
    }
    Some(out)
}

fn number<T: core::str::FromStr>(text: &str) -> Option<T> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn list<T: core::str::FromStr>(text: &str, max: usize) -> Option<Vec<T>> {
    let mut out = Vec::new();
    for part in text.split(',').filter(|part| !part.is_empty()) {
        if out.len() == max {
            break;
        }
        out.push(part.parse().ok()?);
    }
    Some(out)
}

impl InviteUri {
    pub fn to_uri(&self) -> String {
        let mut out = String::from(PREFIX);
        let _ = write!(out, "v={VERSION}&k=");
        push_hex(&mut out, &self.secret);
        out.push_str("&id=");
        encode(&mut out, &self.unique_id);
        out.push_str("&fp=");
        push_hex(&mut out, &self.cert_sha256);
        out.push_str("&name=");
        encode(&mut out, &self.name);
        let _ = write!(out, "&exp={}&perm=", self.expires);
        encode(&mut out, &self.permission);
        let p = self.ports;
        let _ = write!(
            out,
            "&ports={},{},{},{},{},{},{}",
            p.http, p.https, p.rtsp, p.video, p.audio, p.control, p.mic
        );
        if let Some(session) = self.session {
            out.push_str("&s=");
            push_hex(&mut out, &session);
        }
        let joined = |out: &mut String, key: &str, items: &mut dyn Iterator<Item = String>| {
            let mut first = true;
            for item in items {
                out.push_str(if first { key } else { "," });
                first = false;
                encode(out, &item);
            }
        };
        joined(
            &mut out,
            "&e=",
            &mut self
                .endpoints
                .iter()
                .take(MAX_ENDPOINTS)
                .map(|e| alloc::format!("{e}")),
        );
        if !self.nat.is_empty() {
            out.push_str("&nat=");
            encode(&mut out, &self.nat);
        }
        joined(
            &mut out,
            "&v6=",
            &mut self
                .ipv6
                .iter()
                .take(MAX_IPV6)
                .map(|a| alloc::format!("{a}")),
        );
        joined(
            &mut out,
            "&lan=",
            &mut self.lan.iter().take(MAX_LAN).map(|a| alloc::format!("{a}")),
        );
        if let Some(ip) = self.external_ipv4 {
            let _ = write!(out, "&ip4={ip}");
        }
        if self.mapped_ports {
            out.push_str("&mapped=1");
        }
        out
    }

    /// Whether `text` begins with the Rubylight invite link scheme.
    pub fn is_link(text: &str) -> bool {
        let text = text.trim();
        text.starts_with(PREFIX) || text.starts_with(SHELL_PREFIX)
    }

    /// Finds a Rubylight invite link inside pasted text (such as the two-line message
    /// "Copy invite" copies, or a chat message containing the link), returning the URI slice.
    /// Scans past malformed prefix occurrences until a valid invite link is found.
    pub fn extract(text: &str) -> Option<&str> {
        Self::extract_valid(text).or_else(|| Self::extract_fallback(text))
    }

    fn extract_valid(text: &str) -> Option<&str> {
        Self::scan_tokens(text, |tok| Self::parse(tok).is_some())
    }

    fn extract_fallback(text: &str) -> Option<&str> {
        Self::scan_tokens(text, Self::is_link)
    }

    fn scan_tokens<'a>(text: &'a str, mut accept: impl FnMut(&str) -> bool) -> Option<&'a str> {
        const STEM: &str = "rubylight://invite";
        let mut offset = 0;
        let mut ws_end = 0;
        while offset < text.len() {
            let Some(rel) = text[offset..].find(STEM) else {
                break;
            };
            let start = offset + rel;
            let rest = &text[start..];
            if rest.starts_with(PREFIX) || rest.starts_with(SHELL_PREFIX) {
                if ws_end <= start {
                    ws_end = rest
                        .find(char::is_whitespace)
                        .map_or(text.len(), |w| start + w);
                }
                let token = text[start..ws_end].trim_end_matches(|c| {
                    matches!(
                        c,
                        '>' | '"' | '\'' | ')' | ']' | '}' | '.' | ',' | ';' | '`' | '*' | '!'
                    )
                });
                if accept(token) {
                    return Some(token);
                }
            }
            offset = start + STEM.len();
        }
        None
    }

    /// Parses a link. Another scheme, more than [`MAX_LEN`] bytes, a version other than 1, a
    /// missing `k`, `id`, `fp`, `exp`, `perm` or `ports`, a secret or fingerprint that is not 64
    /// hex digits, an ID with anything but letters, digits, `-` and `_`, a permission not in
    /// [`PERMISSIONS`], ports that are not seven numbers with nonzero HTTP and HTTPS, a bad
    /// percent escape or address, text that is not UTF-8 and a repeated key reject it. Unknown
    /// keys are ignored.
    pub fn parse(uri: &str) -> Option<Self> {
        let uri = uri.trim();
        if uri.len() > MAX_LEN {
            return None;
        }
        let fragment = uri
            .strip_prefix(PREFIX)
            .or_else(|| uri.strip_prefix(SHELL_PREFIX))?;
        let mut pairs: Vec<(&str, String)> = Vec::new();
        for part in fragment.split('&') {
            let (key, value) = part.split_once('=')?;
            if pairs.iter().any(|(seen, _)| *seen == key) {
                return None;
            }
            pairs.push((key, decode(value)?));
        }
        let take = |key: &str| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.clone())
        };
        let required = |key: &str| take(key).filter(|value| !value.is_empty());
        if required("v")? != "1" {
            return None;
        }
        let unique_id = required("id").filter(|id| {
            id.len() <= MAX_ID_LEN
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })?;
        let permission = required("perm").filter(|perm| PERMISSIONS.contains(&perm.as_str()))?;
        let ports: Vec<u16> = required("ports")?
            .split(',')
            .map(number::<u16>)
            .collect::<Option<_>>()?;
        let [http, https, rtsp, video, audio, control, mic] = ports[..] else {
            return None;
        };
        if http == 0 || https == 0 {
            return None;
        }
        let session = match take("s") {
            Some(text) => Some(hex16(&text)?),
            None => None,
        };
        let endpoints = list::<SocketAddr>(&take("e").unwrap_or_default(), MAX_ENDPOINTS)?;
        let ipv6 = list::<Ipv6Addr>(&take("v6").unwrap_or_default(), MAX_IPV6)?;
        let lan = list::<Ipv4Addr>(&take("lan").unwrap_or_default(), MAX_LAN)?;
        let external_ipv4 = match take("ip4") {
            Some(text) => Some(text.parse().ok()?),
            None => None,
        };
        let nat = take("nat").unwrap_or_default();
        if !matches!(nat.as_str(), "" | "cone" | "symmetric" | "unknown" | "none") {
            return None;
        }
        Some(Self {
            secret: fingerprint(&required("k")?)?,
            unique_id,
            cert_sha256: fingerprint(&required("fp")?)?,
            name: take("name").unwrap_or_default(),
            expires: number(&required("exp")?)?,
            permission,
            ports: InvitePorts {
                http,
                https,
                rtsp,
                video,
                audio,
                control,
                mic,
            },
            session,
            endpoints,
            nat,
            ipv6,
            lan,
            external_ipv4,
            mapped_ports: take("mapped").is_some_and(|value| value == "1"),
        })
    }

    /// The link's PC name for a confirmation, as [`crate::pairing_uri::PairingUri::shown_name`]
    /// cleans it. Empty when none is left.
    pub fn shown_name(&self) -> String {
        shown_text(&self.name)
    }

    /// Whether the link's own end has passed at `now` (unix seconds). The host decides; this only
    /// spares the friend a lookup that cannot succeed.
    pub fn expired(&self, now: u64) -> bool {
        now >= self.expires
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;
    use alloc::vec;

    fn invite() -> InviteUri {
        let mut secret = [0; 32];
        let mut cert_sha256 = [0; 32];
        for index in 0..32 {
            secret[index] = index as u8;
            cert_sha256[index] = 255 - index as u8;
        }
        InviteUri {
            secret,
            unique_id: "0123ABCD-ef".into(),
            cert_sha256,
            name: "Wohnzimmer-PC ä".into(),
            expires: 1_800_000_000,
            permission: "controller".into(),
            ports: InvitePorts {
                http: 47989,
                https: 47984,
                rtsp: 48010,
                video: 47998,
                audio: 48000,
                control: 47999,
                mic: 0,
            },
            session: Some([7; 16]),
            endpoints: vec![
                "203.0.113.5:40000".parse().unwrap(),
                "[2001:db8::5]:40001".parse().unwrap(),
            ],
            nat: "cone".into(),
            ipv6: vec!["2001:db8::2".parse().unwrap()],
            lan: vec!["192.168.1.50".parse().unwrap()],
            external_ipv4: Some("203.0.113.5".parse().unwrap()),
            mapped_ports: true,
        }
    }

    #[test]
    fn links_round_trip_and_keep_everything_in_the_fragment() {
        let uri = invite().to_uri();
        assert!(uri.starts_with("rubylight://invite#v=1&k=000102"));
        assert!(!uri.contains('?'), "nothing before the fragment: {uri}");
        assert!(uri.contains("&name=Wohnzimmer-PC%20%C3%A4"));
        assert!(uri.contains("&ports=47989,47984,48010,47998,48000,47999,0"));
        assert!(uri.contains("&lan=192.168.1.50"));
        assert_eq!(InviteUri::parse(&uri), Some(invite()));
        let bare = InviteUri {
            session: None,
            endpoints: Vec::new(),
            nat: String::new(),
            ipv6: Vec::new(),
            lan: Vec::new(),
            external_ipv4: None,
            mapped_ports: false,
            ..invite()
        };
        assert_eq!(InviteUri::parse(&bare.to_uri()), Some(bare));
    }

    #[test]
    fn extract_finds_invite_inside_copied_message_and_chat_text() {
        let uri = invite().to_uri();
        let message = format!(
            "Join my game with Nightjar: open this link in Nightjar, or copy it and paste it under Add PC.\n{uri}"
        );
        assert_eq!(InviteUri::extract(&message), Some(uri.as_str()));
        let flattened = format!("Paste under Add PC.{uri}");
        assert_eq!(InviteUri::extract(&flattened), Some(uri.as_str()));
        let bracketed = format!("Here: <{uri}>.");
        assert_eq!(InviteUri::extract(&bracketed), Some(uri.as_str()));
        let markdown = format!("Code `{uri}` and **{uri}** and {{{uri}}}!");
        assert_eq!(InviteUri::extract(&markdown), Some(uri.as_str()));
        let after_bad = format!("Not a link: rubylight://invite#bad then real: `{uri}`!");
        assert_eq!(InviteUri::extract(&after_bad), Some(uri.as_str()));
        assert_eq!(InviteUri::extract("192.168.1.50:47989"), None);
    }

    #[test]
    fn a_link_reads_the_same_after_the_windows_shell_added_its_slash() {
        let uri = invite().to_uri();
        let from_shell = uri.replacen(PREFIX, SHELL_PREFIX, 1);
        assert_eq!(InviteUri::parse(&from_shell), Some(invite()));
        assert!(InviteUri::is_link(&uri) && InviteUri::is_link(&from_shell));
        assert!(InviteUri::is_link(&format!("  {uri}\n")));
        assert!(!InviteUri::is_link("rubylight://pair?v=1"));
        assert_eq!(InviteUri::parse(&uri.replacen('#', "?", 1)), None);
    }

    #[test]
    fn bad_links_are_refused() {
        let good = invite().to_uri();
        let k = "k=0001";
        let cases = [
            good.replacen("v=1", "v=2", 1),
            good.replacen("&id=0123ABCD-ef", "&id=a%2Fb", 1),
            good.replacen("&id=0123ABCD-ef", "", 1),
            good.replacen("&perm=controller", "&perm=admin", 1),
            good.replacen(",0&", ",0,1&", 1),
            good.replacen("ports=47989", "ports=0", 1),
            good.replacen("ports=47989", "ports=x", 1),
            good.replacen("&exp=1800000000", "&exp=-1", 1),
            good.replacen("&nat=cone", "&nat=open", 1),
            good.replacen("&ip4=203.0.113.5", "&ip4=host.example", 1),
            good.replacen("&s=", "&s=0", 1),
            format!("{good}&k=00"),
            format!("{good}&x"),
            good.replacen("k=0001", "k=zz01", 1),
            good.replacen("&k=", "&k=00", 1),
            good.replacen(&k[..4], "k=", 1).replacen("k=0001", "k=", 1),
        ];
        for case in &cases {
            assert_eq!(InviteUri::parse(case), None, "{case}");
        }
        assert_eq!(
            InviteUri::parse(&format!("{good}&{}", "a".repeat(MAX_LEN))),
            None
        );
        let unknown = format!("{good}&future=1");
        assert_eq!(InviteUri::parse(&unknown), Some(invite()));
    }

    #[test]
    fn debug_never_shows_the_secret() {
        let shown = format!("{:?}", invite());
        assert!(!shown.contains("000102"), "{shown}");
        assert!(!shown.contains("secret"), "{shown}");
    }

    #[test]
    fn the_shown_name_is_plain_and_expiry_is_read() {
        let named = InviteUri {
            name: "Living\u{202e}room \n PC".into(),
            ..invite()
        };
        assert_eq!(named.shown_name(), "Livingroom PC");
        assert!(!invite().expired(1_799_999_999));
        assert!(invite().expired(1_800_000_000));
    }

    #[test]
    fn extract_runs_linearly_on_many_malformed_prefixes() {
        let valid = invite().to_uri();
        let mut hostile = "rubylight://invite#bad ".repeat(5_000);
        hostile.push_str(&valid);
        assert_eq!(InviteUri::extract(&hostile), Some(valid.as_str()));

        let no_ws = "rubylight://invite#".repeat(5_000);
        assert!(InviteUri::extract(&no_ws).is_some());
    }

    fn invite_v2() -> InviteUriV2 {
        let mut secret = [0u8; 32];
        let mut cert_sha256 = [0u8; 32];
        for i in 0..32 {
            secret[i] = i as u8;
            cert_sha256[i] = 255 - i as u8;
        }
        InviteUriV2 {
            secret,
            cert_sha256,
            unique_id: "0123ABCD-ef".into(),
            name: "Living Room PC".into(),
            expires: 1_800_000_000,
            permission: "controller".into(),
            server: None,
        }
    }

    #[test]
    fn v2_links_round_trip_compact_without_ips_and_support_web_wrapper() {
        let v2 = invite_v2();
        let uri = v2.to_uri();
        assert!(uri.starts_with("rubylight://invite#v=2&k="));
        assert!(!uri.contains('?'));
        assert!(uri.len() < 180, "compact v2 link: {uri} ({})", uri.len());
        assert_eq!(InviteUriV2::parse(&uri), Some(v2.clone()));
        assert_eq!(
            InviteUriV2::parse(&uri.replacen(PREFIX, SHELL_PREFIX, 1)),
            Some(v2.clone())
        );

        let web = v2.to_web_uri();
        assert!(web.starts_with("https://rubylight.de/invite#v=2&"));
        assert_eq!(InviteUriV2::parse(&web), Some(v2.clone()));
        assert_eq!(
            InviteUriV2::extract(&format!("Play with me! <{web}>.")),
            Some(web.as_str())
        );

        // With optional introduction server & 10-byte invite id.
        let with_srv = InviteUriV2 {
            server: Some(("invite.rubylight.de:9770".into(), [0x5a; INVITE_ID_LEN])),
            ..v2.clone()
        };
        let srv_uri = with_srv.to_uri();
        assert!(srv_uri.contains("&srv=invite.rubylight.de%3A9770&i="));
        assert_eq!(InviteUriV2::parse(&srv_uri), Some(with_srv));

        // Strict v2/v1 separation: v1 parser refuses v2, v2 parser refuses v1.
        assert_eq!(InviteUri::parse(&uri), None);
        assert_eq!(InviteUriV2::parse(&invite().to_uri()), None);
        assert_eq!(ParsedInvite::parse(&uri), Some(ParsedInvite::V2(v2)));
        assert_eq!(
            ParsedInvite::parse(&invite().to_uri()),
            Some(ParsedInvite::V1(invite()))
        );
    }

    #[test]
    fn v2_parser_rejects_ips_unknown_keys_duplicates_oversized_and_bad_base64url() {
        let good = invite_v2().to_uri();
        for forbidden in [
            format!("{good}&e=203.0.113.5:40000"),
            format!("{good}&v6=2001:db8::2"),
            format!("{good}&lan=192.168.1.50"),
            format!("{good}&ip4=203.0.113.5"),
            format!("{good}&ports=47989,47984,48010,47998,48000,47999,0"),
            format!("{good}&nat=cone"),
            format!("{good}&mapped=1"),
            format!("{good}&s=0102030405060708090a0b0c0d0e0f10"),
            format!("{good}&u=4"),
            format!("{good}&unknown=1"),
            format!("{good}&k=AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"),
            format!("{good}&srv=invite.rubylight.de"),
            format!("{good}&i=AAAAAAAAAAAAAA"),
            format!("{good}&srv=bad/host&i=AAAAAAAAAAAAAA"),
            format!("{good}&srv=invite.rubylight.de:0&i=AAAAAAAAAAAAAA"),
            good.replacen('#', "?", 1),
            good.replacen("v=2", "v=1", 1),
            good.replacen("v=2", "v=3", 1),
            good.replacen("perm=c", "perm=admin", 1),
            // Non-canonical base64url trailing pad bits (last char of 43-char 32-byte value
            // has 2 low bits that must be 0; 'B' = 1 violates canonical encoding).
            format!(
                "rubylight://invite#v=2&k={}B&fp={}&id=h1&name=PC&exp=10&perm=c",
                "A".repeat(42),
                "A".repeat(43)
            ),
            format!("{good}&name={}", "a".repeat(MAX_NAME_LEN + 1)),
            format!("{good}{}", "a".repeat(MAX_LEN)),
        ] {
            assert_eq!(InviteUriV2::parse(&forbidden), None, "{forbidden}");
        }
    }

    #[test]
    fn v2_server_addr_rejects_loopback_private_link_local_and_port_zero() {
        let base = invite_v2().to_uri();
        let mut id_enc = String::new();
        push_b64url(&mut id_enc, &[0x5a; INVITE_ID_LEN]);
        for bad in [
            "127.0.0.1:9770",
            "127.0.0.1:53",
            "[::1]:9770",
            "0.0.0.0:9770",
            "[::]:9770",
            "192.168.1.1:53",
            "10.0.0.1:9770",
            "172.16.0.5:9770",
            "100.64.0.1:9770",
            "169.254.169.254:80",
            "[fe80::1]:9770",
            "[fc00::1]:9770",
            "[::ffff:127.0.0.1]:9770",
            "[::ffff:192.168.1.1]:9770",
            "localhost:9770",
            "foo.localhost:9770",
            "printer.local:9770",
            "invite.rubylight.de:0",
        ] {
            let mut v2_bad = invite_v2();
            v2_bad.server = Some((bad.into(), [0x5a; INVITE_ID_LEN]));
            assert_eq!(
                v2_bad.try_to_uri(),
                None,
                "try_to_uri must refuse server addr {bad}"
            );
            let srv_enc = bad
                .replace(':', "%3A")
                .replace('[', "%5B")
                .replace(']', "%5D");
            let crafted = format!("{base}&srv={srv_enc}&i={id_enc}");
            assert_eq!(
                InviteUriV2::parse(&crafted),
                None,
                "server addr {bad} must be rejected"
            );
        }
        let mut v2 = invite_v2();
        for good in [
            "invite.rubylight.de:9770",
            "203.0.113.5:9770",
            "[2001:db8::5]:9770",
        ] {
            v2.server = Some((good.into(), [0x5a; INVITE_ID_LEN]));
            assert_eq!(
                InviteUriV2::parse(&v2.to_uri()),
                Some(v2.clone()),
                "public server addr {good} must be accepted"
            );
        }
    }

    #[test]
    fn v2_debug_redacts_secret() {
        let v2 = invite_v2();
        let mut encoded = String::new();
        push_b64url(&mut encoded, &v2.secret);
        let shown = format!("{v2:?}");
        assert!(!shown.contains(&encoded), "{shown}");
        assert!(!shown.contains("secret"), "{shown}");
        assert!(!shown.contains("000102"), "{shown}");
    }

    #[test]
    fn parsed_invite_helpers_and_newer_version_detection() {
        let v2 = ParsedInvite::parse(&invite_v2().to_web_uri()).unwrap();
        assert!(v2.is_v2());
        assert_eq!(v2.version(), VERSION_V2);
        assert_eq!(v2.unique_id(), invite_v2().unique_id);
        assert_eq!(v2.cert_sha256(), invite_v2().cert_sha256);
        assert_eq!(v2.permission(), "controller");
        assert!(ParsedInvite::is_link(&invite_v2().to_web_uri()));
        assert!(!ParsedInvite::is_newer(&invite_v2().to_uri()));
        assert!(ParsedInvite::is_newer("rubylight://invite#v=3&k=abc"));
        assert!(ParsedInvite::is_newer(
            "https://rubylight.de/invite#v=99&k=abc"
        ));
        assert!(ParsedInvite::is_newer(
            "https://rubylight.de/invite/#v=3&k=abc"
        ));
        assert!(ParsedInvite::is_newer(
            "Join me: https://rubylight.de/invite#v=3&k=abc!"
        ));
        assert!(!ParsedInvite::is_newer("rubylight://invite#v=1&k=abc"));

        let app = invite_v2().to_uri();
        let web = invite_v2().to_web_uri();
        let web_slash = web.replacen("invite#", "invite/#", 1);
        for pasted in [
            format!("Hey! Open this in Nightjar:\n{app}\nSee you soon!"),
            format!("Come play: <{web}>."),
            format!("Join my game: ({web_slash})!"),
        ] {
            let extracted = ParsedInvite::extract(&pasted).expect("extracted from chat");
            assert_eq!(
                ParsedInvite::parse(extracted),
                Some(ParsedInvite::V2(invite_v2()))
            );
        }
    }
}
