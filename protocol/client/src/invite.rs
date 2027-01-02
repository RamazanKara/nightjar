//! Opening a friend's invite (`rubylight://invite#...`, `rubylight_protocol::invite_uri`), shared
//! by desktop and Android: reach the PC over the internet with the rendezvous secret the link
//! carries, pair with the one-time PIN it carries while the PC's certificate must hash to the
//! link's fingerprint, then fetch this device's own internet play details over the pinned
//! HTTPS, so the PC is saved like any paired PC and reached again after the link is spent.
//!
//! The PC pairs an invited device as a guest only: it may join the game being played when the
//! player lets it in, and nothing else, until the invite's time ends.

use crate::http::{
    ClientIdentity, Error, HostClient, InternetPlay, PairFailure, PairResult, PairStep, ServerInfo,
};
use crate::internet::{self, InternetPath};
use nightjar_policy::hosts::{
    DECLINED, NEWER_VERSION, PairFailureKind, invite_refused_because, pc_pairing_reason,
};
use rubylight_protocol::{
    invite_uri::{InviteUri, ParsedInvite},
    pairing_uri::PairingUri,
};
use rubylight_traverse::invite::{
    PASSPHRASE, code_key_v2, confirmation_code, format_code, pairing_pin, pairing_pin_v2,
    rendezvous_secret, rendezvous_secret_v2,
};
use serde_json::json;
use std::{
    net::{IpAddr, SocketAddr},
    sync::{Arc, mpsc},
};

/// The words for a link that is no invite.
pub const NOT_AN_INVITE: &str = "This is not a Nightjar invite link";
/// The words for an invite whose time has passed.
pub const EXPIRED: &str = "This invite has expired. Ask for a new one.";
/// The words for an invite the PC refused: used, revoked or past its time.
pub const REFUSED: &str = "The PC did not accept this invite: it was already used, taken back or has expired. Ask for a new one.";
/// The words for an invite the PC owner declined or let time out.
pub const INVITE_DECLINED: &str = DECLINED;
/// The words for an invite link from a newer Nightjar version.
pub const INVITE_NEWER: &str = NEWER_VERSION;
/// The words for this device's own internet setting being off.
pub const INTERNET_OFF: &str =
    "Turn on Play over the internet in Nightjar's settings, then open the invite again.";

/// The words for a PC that paired and then said it is another PC than the link names.
pub const ANOTHER_PC: &str =
    "The PC that answered is not the one this invite names, so Nightjar did not keep it.";

/// How often the device's own internet details are asked for after pairing.
const DETAILS_TRIES: usize = 3;

/// A PC reached and paired through an invite.
#[derive(Clone, PartialEq, Eq)]
pub struct Redeemed {
    /// The PC's `uniqueid`.
    pub unique_id: String,
    /// The PC's name as it answered.
    pub name: String,
    /// Where the PC answered: its IPv6 address, its forwarded IPv4 address, or this device's
    /// loopback end of a punched path.
    pub address: SocketAddr,
    pub path: InternetPath,
    pub https_port: u16,
    /// The PC's certificate (PEM), checked against the link and pinned.
    pub server_certificate_pem: String,
    /// This device's own internet play reply, as `/internet-play/v1` answered it: keep it as a
    /// paired PC's reply is kept.
    pub reply: String,
}

/// Leaves out the reply, which holds this device's secret.
impl std::fmt::Debug for Redeemed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Redeemed")
            .field("unique_id", &self.unique_id)
            .field("name", &self.name)
            .field("address", &self.address)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

/// Reads a v2 or legacy v1 invite link the user opened or pasted (extracting it from a multi-line
/// invite message too). Reports [`INVITE_NEWER`] for unknown future versions (`v > 2`).
pub fn parse(text: &str) -> Result<ParsedInvite, &'static str> {
    if let Some(found) = ParsedInvite::extract(text)
        && let Some(parsed) = ParsedInvite::parse(found)
    {
        return Ok(parsed);
    }
    if ParsedInvite::is_newer(text) {
        return Err(INVITE_NEWER);
    }
    Err(NOT_AN_INVITE)
}

/// The internet play reply a link stands for until the PC gives this device its own: the PC's
/// ports and addresses from the link (v1) or empty hints with the v2 rendezvous secret (v2).
pub fn reply_of(link: &ParsedInvite) -> String {
    match link {
        ParsedInvite::V2(v2) => json!({
            "version": 1,
            "enabled": true,
            "portMapping": false,
            "externalIpv4": serde_json::Value::Null,
            "mappedPorts": false,
            "ipv6": [],
            "ports": {
                "http": 47989, "https": 47984, "rtsp": 48010, "video": 47998,
                "audio": 48000, "control": 47999, "mic": 0,
            },
            "secret": hex(&rendezvous_secret_v2(&v2.secret)),
            "endpoints": [],
            "nat": "unknown",
        })
        .to_string(),
        ParsedInvite::V1(v1) => reply_of_v1(v1),
    }
}

fn reply_of_v1(link: &InviteUri) -> String {
    let p = link.ports;
    let mut reply = json!({
        "version": 1,
        "enabled": true,
        "portMapping": link.mapped_ports,
        "externalIpv4": link.external_ipv4.map(|ip| ip.to_string()),
        "mappedPorts": link.mapped_ports,
        "ipv6": link.ipv6.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "ports": {
            "http": p.http, "https": p.https, "rtsp": p.rtsp, "video": p.video,
            "audio": p.audio, "control": p.control, "mic": p.mic,
        },
        "secret": hex(&rendezvous_secret(&link.secret)),
        "endpoints": link.endpoints.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "nat": if link.nat.is_empty() { "unknown" } else { link.nat.as_str() },
    });
    if let Some(session) = link.session {
        reply["session"] = json!(hex(&session));
    }
    reply.to_string()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The pairing a v1 link stands for: its one-time PIN and the PC certificate's fingerprint, at
/// `address`.
fn pairing_v1(link: &InviteUri, address: SocketAddr) -> PairingUri {
    PairingUri {
        host: address.ip().to_string(),
        port: address.port(),
        otp: pairing_pin(&link.secret),
        passphrase: PASSPHRASE.to_owned(),
        unique_id: link.unique_id.clone(),
        cert_sha256: link.cert_sha256,
        name: link.name.clone(),
    }
}

/// Why the pairing for an invite ended as `result`, with the PC's own `words`
/// ([`HostClient::take_pairing_refusal`]). They count when they say what to do, as when pairing is
/// turned off there. "No one-time code is live" is about the invite, and [`REFUSED`] says it better.
fn not_paired(result: &Result<PairResult, Error>, words: Option<String>) -> String {
    if matches!(
        result,
        Ok(PairResult::Failed(PairFailure::Declined(
            PairStep::ClientChallenge
        )))
    ) {
        return INVITE_DECLINED.to_owned();
    }
    let reason = words.and_then(|words| pc_pairing_reason(PairFailureKind::Declined, &words));
    if let Some(reason) = reason.filter(|reason| reason.complete) {
        return invite_refused_because(&reason.text);
    }
    match result {
        Ok(PairResult::AlreadyInProgress) => {
            "Another device is pairing with this PC. Try the invite again in a minute.".to_owned()
        }
        Ok(PairResult::Failed(PairFailure::ServerSignature)) | Err(Error::CertificateMismatch) => {
            "The PC that answered is not the one that made this invite".to_owned()
        }
        Err(Error::NotFound(_)) => INVITE_NEWER.to_owned(),
        Ok(_) | Err(Error::Status { code: 400, .. }) => REFUSED.to_owned(),
        Err(other) => format!("Pairing over the internet failed: {other}"),
    }
}

/// Opens `link` (blocking, up to the punched path's wait and a pairing): the PC answers on the
/// first path that works (local network first when known, then IPv6, forwarded IPv4, or punched),
/// pairs this device as an invited guest and gives it its own internet play details. `now` is the
/// time in unix seconds.
pub fn redeem(
    link: &ParsedInvite,
    identity: Arc<ClientIdentity>,
    device_name: &str,
    now: u64,
) -> Result<Redeemed, String> {
    redeem_with_lan(link, &[], identity, device_name, now)
}

/// Like [`redeem`], also trying `extra_lan` addresses (e.g. already discovered via mDNS on this
/// network) before falling back to internet paths.
pub fn redeem_with_lan(
    link: &ParsedInvite,
    extra_lan: &[IpAddr],
    identity: Arc<ClientIdentity>,
    device_name: &str,
    now: u64,
) -> Result<Redeemed, String> {
    redeem_in_slot(
        link,
        extra_lan,
        &[],
        identity,
        device_name,
        now,
        link.unique_id(),
        |_| {},
    )
}

/// Like [`redeem_with_lan`], notifying `on_code` with the formatted 6-digit confirmation code
/// (`"482-917"`) for v2 invites as soon as the host answers `PAKE_START`.
pub fn redeem_with_lan_and_code(
    link: &ParsedInvite,
    extra_lan: &[IpAddr],
    identity: Arc<ClientIdentity>,
    device_name: &str,
    now: u64,
    on_code: impl Fn(&str) + Send + Sync + 'static,
) -> Result<Redeemed, String> {
    redeem_in_slot(
        link,
        extra_lan,
        &[],
        identity,
        device_name,
        now,
        link.unique_id(),
        on_code,
    )
}

/// Redeem on a worker without publishing any tunnel to the host registry.
/// The caller starts its own path only after committing the verified reply.
pub fn redeem_pending(
    link: &ParsedInvite,
    extra_lan: &[IpAddr],
    identity: Arc<ClientIdentity>,
    device_name: &str,
    now: u64,
) -> Result<Redeemed, String> {
    redeem_pending_with_code(link, extra_lan, &[], identity, device_name, now, |_| {})
}

/// Like [`redeem_pending`], also trying explicit `(ip, http_port)` `direct` candidates (for
/// mDNS-discovered hosts on custom ports or local integration tests) and reporting the v2
/// 6-digit confirmation code through `on_code` while waiting for owner approval.
pub fn redeem_pending_with_code(
    link: &ParsedInvite,
    extra_lan: &[IpAddr],
    direct: &[SocketAddr],
    identity: Arc<ClientIdentity>,
    device_name: &str,
    now: u64,
    on_code: impl Fn(&str) + Send + Sync + 'static,
) -> Result<Redeemed, String> {
    internet::with_invite_slot(link.unique_id(), |slot| {
        redeem_in_slot(
            link,
            extra_lan,
            direct,
            identity,
            device_name,
            now,
            slot,
            on_code,
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn redeem_in_slot(
    link: &ParsedInvite,
    extra_lan: &[IpAddr],
    direct: &[SocketAddr],
    identity: Arc<ClientIdentity>,
    device_name: &str,
    now: u64,
    slot: &str,
    on_code: impl Fn(&str) + Send + Sync + 'static,
) -> Result<Redeemed, String> {
    if link.expired(now) {
        return Err(EXPIRED.to_owned());
    }
    let lan = lan_candidates(link, extra_lan);
    let allow_internet = internet::enabled();
    if !allow_internet && lan.is_empty() && direct.is_empty() {
        return Err(INTERNET_OFF.to_owned());
    }
    // A tunnel this device already has to that PC is the PC's own, and stays. One this redeem
    // starts is made from the link's details, which anyone can write, and is kept under the ID
    // the link names: unless the invite works, it must not stay there, where a PC of the list
    // with that ID would be looked for through it until Nightjar restarts.
    let own_tunnel = internet::active(slot);
    let redeemed = redeem_over(
        link,
        &lan,
        direct,
        allow_internet,
        identity,
        device_name,
        slot,
        on_code,
    );
    if redeemed.is_err() && !own_tunnel {
        internet::stop(slot);
    }
    redeemed
}

/// Builds the [`InternetPlay`] details passed to [`internet::reach`]: when `allow_internet` is
/// false, strips all non-LAN addresses (`ipv6`, `external_ipv4`, `mapped_ports`, `endpoints`,
/// `secret`) so only local-network probes run.
fn reach_info(link: &ParsedInvite, allow_internet: bool) -> Result<InternetPlay, String> {
    let mut info = InternetPlay::parse(&reply_of(link)).map_err(|e| e.to_string())?;
    if !allow_internet {
        info.ipv6.clear();
        info.external_ipv4 = None;
        info.mapped_ports = false;
        info.endpoints.clear();
    }
    Ok(info)
}

fn lan_candidates(link: &ParsedInvite, extra_lan: &[IpAddr]) -> Vec<IpAddr> {
    let mut out = Vec::new();
    for &ip in extra_lan {
        if !ip.is_loopback() && !internet::is_tunnel(ip) && !out.contains(&ip) {
            out.push(ip);
        }
    }
    if let ParsedInvite::V1(v1) = link {
        for &ip in &v1.lan {
            let addr = IpAddr::V4(ip);
            if !addr.is_loopback() && !out.contains(&addr) {
                out.push(addr);
            }
        }
    }
    out
}

/// What the PC with `unique_id` says at `at`. Another PC at that address is no answer.
fn answer_at(
    at: SocketAddr,
    identity: &Arc<ClientIdentity>,
    unique_id: &str,
) -> Option<ServerInfo> {
    HostClient::new(&at.ip().to_string(), at.port(), identity.clone())
        .and_then(|client| client.server_info_http(true))
        .ok()
        .filter(|server| server.unique_id == unique_id)
}

/// Asks all `addresses` at once and gives the first answer with its address, None once every one
/// of them failed. The others end by themselves, within one request's time limits.
fn first_answer<T: Send + 'static>(
    addresses: &[SocketAddr],
    ask: impl Fn(SocketAddr) -> Option<T> + Clone + Send + 'static,
) -> Option<(SocketAddr, T)> {
    let (answers, first) = mpsc::channel();
    for &at in addresses {
        let (sender, asking) = (answers.clone(), ask.clone());
        let spawned = std::thread::Builder::new()
            .name("invite-lan".into())
            .spawn(move || {
                if let Some(answer) = asking(at) {
                    let _ = sender.send((at, answer));
                }
            });
        if spawned.is_err()
            && let Some(answer) = ask(at)
        {
            return Some((at, answer));
        }
    }
    drop(answers);
    first.recv().ok()
}

/// [`redeem`] once the link may be tried: reaches the PC, pairs and fetches this device's own
/// internet play details.
#[allow(clippy::too_many_arguments)]
fn redeem_over(
    link: &ParsedInvite,
    lan: &[IpAddr],
    direct: &[SocketAddr],
    allow_internet: bool,
    identity: Arc<ClientIdentity>,
    device_name: &str,
    slot: &str,
    on_code: impl Fn(&str) + Send + Sync + 'static,
) -> Result<Redeemed, String> {
    let unique_id = link.unique_id();
    let (path, mut address, server) = if let Some((at, server)) = first_answer(direct, {
        let (identity, unique_id) = (identity.clone(), unique_id.to_owned());
        move |at| answer_at(at, &identity, &unique_id)
    }) {
        (InternetPath::Lan, at, server)
    } else {
        let info = reach_info(link, allow_internet)?;
        // Away from the PC's network none of its private addresses answers, and each takes the whole
        // connect timeout to say so. They are asked together, before the paths take their turns.
        let private: Vec<SocketAddr> = lan
            .iter()
            .map(|&ip| SocketAddr::new(ip, info.ports.http))
            .collect();
        let mut local = first_answer(&private, {
            let (identity, unique_id) = (identity.clone(), unique_id.to_owned());
            move |at| answer_at(at, &identity, &unique_id)
        });
        let mut answered = None;
        let (path, address) = internet::reach(slot, lan, Some(&info), allow_internet, |at| {
            answered = if private.contains(&at) {
                local
                    .take_if(|(won, _)| *won == at)
                    .map(|(_, server)| server)
            } else {
                answer_at(at, &identity, unique_id)
            };
            answered.is_some()
        })
        .map_err(|err| {
            if !allow_internet {
                INTERNET_OFF.to_owned()
            } else {
                err
            }
        })?;
        let server = answered.ok_or("the PC did not answer")?;
        (path, address, server)
    };
    let client = HostClient::new(&address.ip().to_string(), address.port(), identity.clone())
        .map_err(|e| e.to_string())?
        .with_device_name(device_name);
    let pair_result = match link {
        ParsedInvite::V2(v2) => {
            let pin = pairing_pin_v2(&v2.secret);
            let code_key = code_key_v2(&v2.secret);
            client.pair_invite_v2(
                &server,
                &pin,
                PASSPHRASE,
                v2.cert_sha256,
                move |host_fp, client_fp, host_nonce| {
                    let digits = confirmation_code(&code_key, &host_fp, &client_fp, &host_nonce);
                    on_code(&format_code(&digits));
                },
            )
        }
        ParsedInvite::V1(v1) => client.pair_with_link(&server, &pairing_v1(v1, address)),
    };
    let certificate = match pair_result {
        Ok(PairResult::Paired {
            server_certificate_pem,
        }) => server_certificate_pem,
        failed => return Err(not_paired(&failed, client.take_pairing_refusal())),
    };
    let paired = HostClient::new(&address.ip().to_string(), address.port(), identity)
        .map_err(|e| e.to_string())?
        .with_https_port(server.https_port)
        .with_server_certificate_pem(&certificate)
        .map_err(|e| e.to_string())?;
    let mut last = String::new();
    let mut details = None;
    for attempt in 0..DETAILS_TRIES {
        let result = paired
            .server_info_https()
            .map_err(|e| e.to_string())
            .and_then(|info| {
                paired
                    .internet_play(&info.capabilities)
                    .map_err(|e| e.to_string())
                    .map(|(text, own)| (info, text, own))
            });
        match result {
            Ok(found) => {
                details = Some(found);
                break;
            }
            Err(error) => {
                last = error;
                if attempt + 1 < DETAILS_TRIES {
                    std::thread::sleep(std::time::Duration::from_millis(
                        200 * (attempt as u64 + 1),
                    ));
                }
            }
        }
    }
    let (info, reply, own) = details.ok_or_else(|| {
        format!("The PC paired this device but did not give it its internet details: {last}")
    })?;
    // What answers with the paired certificate is the PC the link names and nothing else: the
    // apps keep a PC under this ID, and one that names another PC here would be kept as that PC.
    if !names_the_links_pc(&info.unique_id, link) {
        return Err(ANOTHER_PC.to_owned());
    }
    // The link's rendezvous ends soon after it is spent: carry on with this device's own.
    if path == InternetPath::Punched {
        if slot == unique_id {
            internet::stop(unique_id);
            let _ = internet::tunnel(unique_id, &own);
        } else {
            // The desktop starts its own path after accepting the result.
            // Never save the temporary invite listener as the PC's address.
            let local = rubylight_traverse::client::ClientConfig::loopback_for(unique_id);
            address = SocketAddr::new(
                rubylight_traverse::tunnel::bindable_loopback(local),
                own.ports.http,
            );
        }
    }
    Ok(Redeemed {
        unique_id: unique_id.to_owned(),
        name: info.hostname.clone(),
        address,
        path,
        https_port: info.https_port,
        server_certificate_pem: certificate,
        reply,
    })
}

/// Whether the ID a paired PC gives over its pinned connection is the link's. The link's ID is the
/// one the player was shown the PC under and the one the lookup asked for; the paired answer's
/// is whatever that PC says.
fn names_the_links_pc(answered: &str, link: &ParsedInvite) -> bool {
    answered == link.unique_id()
}

/// What a confirmation shows before anything is sent: `{name, expires, permission, expired}`.
pub fn summary(link: &ParsedInvite, now: u64) -> serde_json::Value {
    json!({
        "name": link.shown_name(),
        "uniqueId": link.unique_id(),
        "expires": link.expires(),
        "permission": link.permission(),
        "expired": link.expired(now),
        "version": link.version(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rubylight_protocol::invite_uri::{InvitePorts, InviteUriV2};

    fn link_v1() -> InviteUri {
        InviteUri {
            secret: [3; 32],
            unique_id: "HOST-1".into(),
            cert_sha256: [9; 32],
            name: "Den PC".into(),
            expires: 2_000_000_000,
            permission: "controller".into(),
            ports: InvitePorts {
                http: 47989,
                https: 47984,
                rtsp: 48010,
                video: 47998,
                audio: 48000,
                control: 47999,
                mic: 48002,
            },
            session: Some([4; 16]),
            endpoints: vec!["203.0.113.5:40000".parse().unwrap()],
            nat: "cone".into(),
            ipv6: vec!["2001:db8::2".parse().unwrap()],
            lan: Vec::new(),
            external_ipv4: None,
            mapped_ports: false,
        }
    }

    fn link() -> ParsedInvite {
        ParsedInvite::V1(link_v1())
    }

    fn link_v2() -> ParsedInvite {
        ParsedInvite::V2(InviteUriV2 {
            secret: [7; 32],
            cert_sha256: [9; 32],
            unique_id: "HOST-1".into(),
            name: "Living Room PC".into(),
            expires: 2_000_000_000,
            permission: "controller".into(),
            server: None,
        })
    }

    #[test]
    fn the_link_reads_as_an_internet_play_reply_with_the_derived_secret() {
        let reply = InternetPlay::parse(&reply_of(&link())).unwrap();
        assert!(reply.enabled);
        assert_eq!(reply.secret, Some(rendezvous_secret(&[3; 32])));
        assert_ne!(reply.secret, Some([3; 32]), "never the link's own secret");
        assert_eq!(reply.session, Some([4; 16]));
        assert_eq!(reply.ports.http, 47989);
        assert_eq!(reply.ports.mic, 48002);
        assert_eq!(reply.ipv6, link_v1().ipv6);
        assert_eq!(reply.endpoints, link_v1().endpoints);
        assert!(!reply.mapped_ports);
        let bare = ParsedInvite::V1(InviteUri {
            session: None,
            nat: String::new(),
            endpoints: Vec::new(),
            ..link_v1()
        });
        let reply = InternetPlay::parse(&reply_of(&bare)).unwrap();
        assert_eq!(reply.session, None);
        assert!(reply.endpoints.is_empty());

        let v2_reply = InternetPlay::parse(&reply_of(&link_v2())).unwrap();
        assert!(v2_reply.enabled);
        assert_eq!(v2_reply.secret, Some(rendezvous_secret_v2(&[7; 32])));
        assert_ne!(v2_reply.secret, Some(rendezvous_secret(&[7; 32])));
        assert!(v2_reply.ipv6.is_empty());
        assert!(v2_reply.endpoints.is_empty());
        assert!(v2_reply.external_ipv4.is_none());
        assert!(!v2_reply.mapped_ports);
    }

    #[test]
    fn the_pairing_carries_the_derived_pin_and_the_link_fingerprint() {
        let at: SocketAddr = "127.78.1.2:47989".parse().unwrap();
        let pairing = pairing_v1(&link_v1(), at);
        assert_eq!(pairing.otp, pairing_pin(&[3; 32]));
        assert_eq!(pairing.otp.len(), 32);
        assert_eq!(pairing.passphrase, PASSPHRASE);
        assert_eq!(pairing.cert_sha256, [9; 32]);
        assert_eq!(pairing.host, "127.78.1.2");
        assert_eq!(pairing.port, 47989);
    }

    #[test]
    fn an_expired_link_or_the_setting_off_stops_before_any_network() {
        let identity = Arc::new(crate::http::identity::tests::fixture());
        let error = redeem(&link(), identity.clone(), "Phone", 2_000_000_000).unwrap_err();
        assert_eq!(error, EXPIRED);
        let error_v2 = redeem(&link_v2(), identity.clone(), "Phone", 2_000_000_000).unwrap_err();
        assert_eq!(error_v2, EXPIRED);
        // The setting is off until an app turns it on; no test here turns it on.
        if !internet::enabled() {
            let error = redeem(&link(), identity, "Phone", 1_000).unwrap_err();
            assert_eq!(error, INTERNET_OFF);
        }
    }

    #[test]
    fn parse_handles_v2_web_v1_and_newer_versions() {
        let v2 = link_v2();
        let ParsedInvite::V2(raw_v2) = &v2 else {
            unreachable!()
        };
        assert_eq!(parse(&raw_v2.to_uri()).unwrap(), v2);
        assert_eq!(parse(&raw_v2.to_web_uri()).unwrap(), v2);
        let chat = format!("Come play: {} !", raw_v2.to_web_uri());
        assert_eq!(parse(&chat).unwrap(), v2);
        assert_eq!(parse(&link_v1().to_uri()).unwrap(), link());
        assert_eq!(
            parse("rubylight://invite#v=3&k=abc").unwrap_err(),
            INVITE_NEWER
        );
        assert_eq!(
            parse("https://rubylight.de/invite#v=4&k=abc").unwrap_err(),
            INVITE_NEWER
        );
        assert_eq!(parse("rubylight://pair?v=1").unwrap_err(), NOT_AN_INVITE);
    }

    #[test]
    fn silent_private_addresses_cost_one_wait_together() {
        use std::time::{Duration, Instant};
        let at = |n: u8| SocketAddr::from(([192, 168, n, 20], 47989));
        let private = [at(1), at(2), at(3), at(4), at(5)];
        let silence = Duration::from_secs(1);

        // Away from the PC's network: one silence, not five in a row.
        let started = Instant::now();
        let nobody = first_answer(&private, move |_| {
            std::thread::sleep(silence);
            None::<u8>
        });
        assert_eq!(nobody, None);
        assert!(started.elapsed() < silence * 3, "{:?}", started.elapsed());

        // On it: the PC's answer, with the address it came from, without waiting for the others.
        let silence = Duration::from_secs(20);
        let started = Instant::now();
        let found = first_answer(&private, move |asked| {
            if asked != at(4) {
                std::thread::sleep(silence);
            }
            Some(asked)
        });
        assert_eq!(found, Some((at(4), at(4))));
        assert!(started.elapsed() < silence / 2, "{:?}", started.elapsed());

        assert_eq!(first_answer(&[], Some), None);
    }

    #[test]
    fn another_pc_at_a_private_address_is_no_answer() {
        use std::io::{Read, Write};
        let identity = Arc::new(crate::http::identity::tests::fixture());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && matches!(stream.read(&mut byte), Ok(1)) {
                    head.push(byte[0]);
                }
                let body = crate::http::serverinfo::tests::RUBYLIGHT;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let own = answer_at(at, &identity, "0123-ABCD").expect("the link's PC");
        assert_eq!(own.unique_id, "0123-ABCD");
        assert!(answer_at(at, &identity, "HOST-1").is_none());
    }

    #[test]
    fn a_pc_without_a_tunnel_has_none_to_keep() {
        // What decides whether a failed redeem ends the tunnel under the link's ID.
        assert!(!internet::active("HOST-1"));
        internet::stop("HOST-1");
        assert!(!internet::active("HOST-1"));
    }

    #[test]
    fn a_paired_pc_that_names_another_pc_is_not_the_links() {
        assert!(names_the_links_pc("HOST-1", &link()));
        assert!(names_the_links_pc("HOST-1", &link_v2()));
        // An invite's PC that answers, once paired, with the ID of a PC the player already has.
        assert!(!names_the_links_pc("HOME-PC", &link()));
        assert!(!names_the_links_pc("host-1", &link()));
        assert!(!names_the_links_pc("", &link()));
    }

    #[test]
    fn refusals_read_in_plain_words() {
        let spent = "no one-time pairing code is live: it was used or has expired; show a new one on the PC";
        let off = "Pairing is turned off on this PC. In the Rubylight console, open Devices and choose Allow pairing.";
        let declined = PairFailure::Declined(PairStep::ServerCertificate);
        // The two handshakes refuse in their own way, with the same words.
        for refused in [
            Ok(PairResult::Failed(declined)),
            Err(Error::Status {
                code: 400,
                message: "Bad Request".into(),
            }),
        ] {
            for words in [None, Some(spent), Some("invalid one-time PIN")] {
                assert_eq!(not_paired(&refused, words.map(Into::into)), REFUSED);
            }
            assert_eq!(
                not_paired(&refused, Some(off.into())),
                format!("The PC says: “{off}”")
            );
        }
        assert_eq!(
            not_paired(
                &Ok(PairResult::Failed(PairFailure::Declined(
                    PairStep::ClientChallenge
                ))),
                None,
            ),
            INVITE_DECLINED
        );
        assert_eq!(not_paired(&Ok(PairResult::PinWrong), None), REFUSED);
        for impostor in [
            Ok(PairResult::Failed(PairFailure::ServerSignature)),
            Err(Error::CertificateMismatch),
        ] {
            assert!(not_paired(&impostor, None).contains("not the one"));
        }
        let summary = summary(&link(), 2_000_000_001);
        assert_eq!(summary["name"], "Den PC");
        assert_eq!(summary["expired"], true);
        let copied = format!(
            "Join my game with Nightjar: open this link in Nightjar, or copy it and paste it under Add PC.\n{}",
            link_v1().to_uri()
        );
        assert_eq!(parse(&copied).unwrap(), link());
        let with_lan = ParsedInvite::V1(InviteUri {
            lan: vec!["192.168.1.50".parse().unwrap()],
            ..link_v1()
        });
        let extra: Vec<IpAddr> = vec![
            "192.168.1.50".parse().unwrap(),
            "10.0.0.5".parse().unwrap(),
            "127.0.0.1".parse().unwrap(),
        ];
        assert_eq!(
            lan_candidates(&with_lan, &extra),
            vec![
                "192.168.1.50".parse::<IpAddr>().unwrap(),
                "10.0.0.5".parse::<IpAddr>().unwrap(),
            ]
        );
    }

    #[test]
    fn reach_info_strips_internet_candidates_when_internet_is_off() {
        let with_internet = ParsedInvite::V1(InviteUri {
            external_ipv4: Some("203.0.113.5".parse().unwrap()),
            mapped_ports: true,
            ..link_v1()
        });
        let lan_only = reach_info(&with_internet, false).expect("valid invite info");
        assert!(lan_only.ipv6.is_empty());
        assert!(lan_only.external_ipv4.is_none());
        assert!(!lan_only.mapped_ports);
        assert!(lan_only.endpoints.is_empty());
        assert_eq!(lan_only.ports.http, link_v1().ports.http);

        let full = reach_info(&with_internet, true).expect("valid invite info");
        assert!(!full.ipv6.is_empty());
        assert!(full.external_ipv4.is_some());
        assert!(full.mapped_ports);
        assert!(!full.endpoints.is_empty());
    }
}
