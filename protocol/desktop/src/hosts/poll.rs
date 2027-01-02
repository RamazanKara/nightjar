//! Host worker events (`Event`), per-PC background worker lanes, mDNS discovery, STUN lookup and polling.

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Instant;

use nightjar_core::http::native_api::session::{ActionId, Session};
use nightjar_core::http::{
    App, ClientIdentity, InfoPath, InternetPlay, PcPower, ServerInfo, StreamMove,
    certificate_sha256,
};
use nightjar_core::internet;

use super::{
    ANOTHER_PC_ANSWERS, Art, Hosts, Lane, MDNS_SERVICE, NativeRead, PcJob, PcPowerStep,
    PollFailure, RECHECK_WINDOW, Reach, SleepStep, UpdateStep, client_for, poll_error,
};
use crate::config::HostRecord;

use super::host::Target;
use nightjar_core::hosts::manager::LinkAddOutcome;
use nightjar_core::hosts::poll::{PollCancel, PollIpError, PollIpSuccess, try_poll_ip};
use nightjar_core::hosts::siblings::{Service, same_address};
use nightjar_policy::hosts::{CandidateSlot, HostReachState, ProbeCandidate, path_plan};

/// The worker cannot know a new sighting's server ID before serverinfo. Keep
/// potential owners until then, and compare only the relevant group on return.
pub struct Selection {
    identity: Option<Arc<nightjar_core::http::ClientIdentity>>,
    pub(super) source: Option<Target>,
    pub(super) peers: Vec<Target>,
    pub(super) server: String,
    pub(super) link: Option<[u8; 32]>,
    pub(super) key: Option<String>,
    pub(super) migrate: bool,
    /// Who answered a check of an announced address in this PC's place.
    pub(super) strangers: Vec<Stranger>,
    /// The newest answer each PC had when the worker began.
    answers: Vec<(u64, u64)>,
}

/// Another PC at an address where this one was thought to have announced itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stranger {
    pub(super) address: String,
    pub(super) server: String,
    pub(super) name: String,
}

impl Hosts {
    pub(super) fn selection(&self, source: Option<&super::Host>, server: &str) -> Selection {
        let peers = self
            .list
            .iter()
            .filter(|h| source.is_none_or(|s| s.id != h.id) && !h.record.unique_id.is_empty())
            .filter(|h| {
                server.is_empty() || h.record.server_id() == server || h.record.unique_id == server
            })
            .map(super::Host::target)
            .collect();
        Selection {
            identity: self.identity.clone(),
            source: source.map(super::Host::target),
            peers,
            server: server.to_owned(),
            link: source.and_then(|h| self.link_claims.get(&h.id).copied()),
            key: None,
            migrate: false,
            strangers: Vec::new(),
            answers: self.list.iter().map(|h| (h.id, h.info_seq)).collect(),
        }
    }
}

impl Selection {
    pub(super) fn checked(self, event: Event) -> Event {
        Event::Checked(Box::new(self), Box::new(event))
    }

    pub(super) fn current(&mut self, hosts: &Hosts, event: &Event) -> bool {
        let source = self.source.as_ref().and_then(|s| hosts.get(s.id));
        let mut current = hosts.selection(source, &self.server);
        if matches!(
            event,
            Event::Paired { .. } | Event::Unpaired { .. } | Event::Invited { .. }
        ) {
            fn paired(target: &Target) -> bool {
                target.entry.shared.server_certificate.is_some()
            }
            // A PIN and an invite for the same PC can both be under way. Whichever ends second
            // brings the certificate the first one saved, which is no other PC's.
            let brought = match event {
                Event::Paired {
                    result: Ok(pem), ..
                } => Some(pem),
                Event::Invited { result: Ok(r), .. } => Some(&r.server_certificate_pem),
                _ => None,
            };
            let brought = brought.and_then(|pem| certificate_sha256(pem).ok());
            let agrees = |target: &Target| {
                let pin = target.entry.shared.server_certificate.as_deref();
                brought.is_some() && pin.and_then(|pem| certificate_sha256(pem).ok()) == brought
            };
            // A card that has just identified itself holds nothing an accepted invite could
            // replace. `apply_invite` looks for other services with its ID once more.
            if matches!(event, Event::Invited { .. }) {
                current.peers.retain(|now| {
                    (paired(now) && !agrees(now)) || self.peers.iter().any(|old| old.id == now.id)
                });
            }
            // An old pairing that a poll found to be gone meanwhile is what this one replaces.
            for old in self.source.iter_mut().chain(&mut self.peers) {
                let mut cards = current.source.iter().chain(&current.peers);
                if let Some(now) = cards.find(|now| now.id == old.id)
                    && (!paired(now) || agrees(now))
                {
                    old.paired_as(now);
                }
            }
            let by_port = [&*self, &current].iter().all(|s| {
                let mut seen = std::collections::HashSet::new();
                let mut cards = s.source.iter().chain(&s.peers);
                cards.all(|card| seen.insert(card.entry.shared.http_port))
            });
            for snapshot in [&mut *self, &mut current] {
                for target in snapshot.source.iter_mut().chain(&mut snapshot.peers) {
                    target.pairing_route(by_port);
                }
            }
        }
        // A poll can find the PC while another address that refuses this device is checked.
        let refused = self.link.is_none()
            && matches!(event, Event::Info { path, result: Ok(info), .. }
                if *path != InfoPath::Plain && !info.paired);
        let found_meanwhile = refused
            && self.key.as_ref().is_some_and(|key| {
                hosts.list.iter().any(|h| {
                    h.record.unique_id == *key
                        && h.reach == Reach::Online
                        && h.paired()
                        && !self.answers.contains(&(h.id, h.info_seq))
                })
            });
        !found_meanwhile
            && self.identity.as_ref().map(Arc::as_ptr) == current.identity.as_ref().map(Arc::as_ptr)
            && self.source == current.source
            && self.link == current.link
            && self.peers == current.peers
            && self.key.as_ref().is_none_or(|key| {
                !hosts
                    .list
                    .iter()
                    .any(|h| h.record.unique_id == *key && h.record.server_id() != self.server)
            })
    }

    pub(super) fn accepts(&self, address: &str, port: u16) -> bool {
        self.server.is_empty()
            || !self
                .peers
                .iter()
                .any(|p| p.server == self.server && p.owns(address, port))
    }

    /// Runs on the PC worker. Re-use HostManager's resolver, including its
    /// previous-endpoint probe. A live alias keeps the user's original port.
    fn resolve(
        &mut self,
        mut discovery: PollIpSuccess,
        check: impl Fn(&ProbeCandidate, Option<&[u8]>) -> Result<PollIpSuccess, PollIpError>,
    ) -> Result<PollIpSuccess, LinkAddOutcome> {
        let id = &self.server;
        if id.is_empty()
            || self
                .peers
                .iter()
                .any(|p| p.entry.shared.unique_id == *id && p.server != *id)
        {
            return Err(LinkAddOutcome::CertificateMismatch);
        }
        let mut group: Vec<_> = self.peers.iter().filter(|p| p.server == *id).collect();
        group.sort_unstable_by_key(|p| &p.entry.shared.unique_id);
        // The fastest mDNS address may be IPv6 while the existing PC is
        // saved under IPv4. An announcement alone cannot prove co-location.
        let source = &self.source.as_ref().unwrap().entry.shared;
        if !source.other_addresses.is_empty()
            && source.pinned_address.is_none()
            && !nightjar_policy::hosts::is_wan_candidate(&discovery.candidate)
            && !nightjar_policy::hosts::is_tunnel_address(&discovery.candidate.address)
        {
            let announced = |address: &str| {
                std::iter::once(&source.address)
                    .chain(&source.other_addresses)
                    .any(|a| same_address(a, address))
            };
            let shared = group.iter().filter_map(|p| p.primary()).find(|ep| {
                ep.port != discovery.candidate.port
                    && announced(&ep.address)
                    && !nightjar_policy::hosts::is_tunnel_address(&ep.address)
            });
            if let Some(ep) = shared
                && !same_address(&ep.address, &discovery.candidate.address)
            {
                let other = ProbeCandidate {
                    address: ep.address,
                    https_port: 0,
                    ..discovery.candidate.clone()
                };
                let verified = check(&other, None).map_err(|_| LinkAddOutcome::Unreachable)?;
                if verified.info.unique_id != *id
                    || verified.info.https_port != discovery.info.https_port
                {
                    return Err(LinkAddOutcome::CertificateMismatch);
                }
                discovery = verified;
            }
        }
        let probe = &discovery.candidate;
        let services = group
            .iter()
            .map(|p| {
                // A former port is only a hint. It may now serve a second PC.
                let service = if p.entry.shared.server_certificate.is_none()
                    && p.primary().is_some_and(|ep| {
                        ep.port != probe.port && same_address(&ep.address, &probe.address)
                    }) {
                    let mut primary = nightjar_core::hosts::HostEntry::default();
                    primary
                        .shared
                        .unique_id
                        .clone_from(&p.entry.shared.unique_id);
                    Service::from_entry(&primary, p.primary(), probe)
                } else {
                    Service::from_entry(&p.entry, p.primary(), probe)
                };
                service.map(|s| s.connected_at(p.connected()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let aliases = std::cell::RefCell::new(Vec::new());
        let (key, mut win) = Service::resolve(
            &services,
            &discovery,
            self.link,
            &format!("{id}#{}", probe.port),
            |candidate, cert| {
                let win = check(candidate, cert)?;
                if candidate.port != probe.port
                    && win.info.https_port == discovery.info.https_port
                    && (cert.is_none() || win.path == InfoPath::Pinned)
                {
                    aliases.borrow_mut().push(win.clone());
                }
                Ok(win)
            },
            |key| self.peers.iter().any(|p| p.entry.shared.unique_id == key),
            |pin| {
                self.peers.iter().any(|p| {
                    p.server != *id && p.entry.server_certificate_der().as_deref() == Some(pin)
                })
            },
        )?;
        if let Some(target) = group.iter().find(|p| p.entry.shared.unique_id == key) {
            let r = &target.entry.shared;
            // Return the entire live endpoint. Combining the alias's IPv6 address
            // with the saved IPv4 HTTP port would invent an unverified route.
            if let Some(primary) = aliases
                .into_inner()
                .into_iter()
                .find(|p| target.owns(&p.candidate.address, p.candidate.port))
            {
                win = primary;
            }
            self.migrate = r.http_port != win.candidate.port
                && r.pinned_address.is_none()
                && !nightjar_policy::hosts::is_wan_candidate(probe)
                && !nightjar_policy::hosts::is_tunnel_address(&probe.address);
        }
        self.key = Some(key);
        Ok(win)
    }

    pub(super) fn finish(
        mut self,
        mut event: Event,
        manual: bool,
        check: impl Fn(&str, &ProbeCandidate, Option<&[u8]>) -> Result<PollIpSuccess, PollIpError>,
    ) -> Event {
        if let Event::Info {
            address,
            path,
            result,
            ..
        } = &mut event
            && let Ok(info) = result
        {
            // HTTP PairStatus, including the fallback after a pinned 401,
            // can never prove a pairing.
            info.paired &= *path == InfoPath::Pinned;
            let source = self.source.as_ref().unwrap();
            let port = source.entry.shared.http_port;
            if self.server.is_empty() {
                self.server.clone_from(&info.unique_id);
                let discovery = PollIpSuccess {
                    info: (**info).clone(),
                    path: *path,
                    candidate: ProbeCandidate {
                        address: address.clone(),
                        port,
                        https_port: info.https_port,
                        slot: if manual {
                            CandidateSlot::Manual
                        } else {
                            CandidateSlot::Local
                        },
                    },
                    should_clear_cert: false,
                };
                let resolved =
                    self.resolve(discovery, |probe, cert| check(&info.unique_id, probe, cert));
                self.peers
                    .retain(|p| p.server == self.server || p.entry.shared.unique_id == self.server);
                match resolved {
                    Ok(mut win) => {
                        win.info.paired &= win.path == InfoPath::Pinned;
                        *address = win.candidate.address;
                        *path = win.path;
                        **info = win.info;
                    }
                    Err(reason) => {
                        *result = Err(match reason {
                            LinkAddOutcome::CertificateMismatch => ANOTHER_PC_ANSWERS.into(),
                            _ => super::PAIR_NETWORK.into(),
                        });
                    }
                }
            } else if info.unique_id != self.server
                || !self.accepts(address, port)
                || (!self.peers.is_empty()
                    && source.entry.shared.server_certificate.is_some()
                    && (*path == InfoPath::Refused || !info.paired)
                    && !source.owns(address, port))
            {
                *result = Err(ANOTHER_PC_ANSWERS.into());
            } else if *path != InfoPath::Plain
                && !info.paired
                && let Some(cert) = source.entry.server_certificate_der()
            {
                // A copy of the PC can hold one of its former addresses, or its own one in
                // another network. It ends the pairing only once neither the address the PC is
                // connected at nor its own accepts this device.
                let connected = source
                    .connected()
                    .map(|(ep, https)| (CandidateSlot::Remote, ep, https));
                let own = source.primary().map(|ep| (CandidateSlot::Local, ep, 0));
                let accepted = connected
                    .into_iter()
                    .chain(own)
                    .filter(|(_, ep, _)| ep.port != port || !same_address(&ep.address, address))
                    .find_map(|(slot, ep, https_port)| {
                        let known = ProbeCandidate {
                            slot,
                            address: ep.address,
                            port: ep.port,
                            https_port,
                        };
                        check(&self.server, &known, Some(&cert))
                            .ok()
                            .filter(|win| win.path == InfoPath::Pinned && win.info.paired)
                    });
                if let Some(win) = accepted {
                    *address = win.candidate.address;
                    *path = win.path;
                    **info = win.info;
                }
            }
        }
        self.checked(event)
    }
}

pub enum Event {
    Checked(Box<Selection>, Box<Event>),
    /// A supplementary LAN check has no answer. A concurrent full poll
    /// (possibly via the internet) can still find the PC.
    LanMiss {
        id: u64,
        seq: u64,
    },
    Info {
        id: u64,
        seq: u64,
        address: String,
        /// How the answer was reached: what its pairing status is worth.
        path: InfoPath,
        result: Result<Box<ServerInfo>, String>,
    },
    Discovered {
        name: String,
        addresses: Vec<String>,
        port: u16,
    },
    /// A Rubylight answered on a port beside the typed address's usual one; None once all of
    /// those were asked.
    Beside {
        id: u64,
        port: Option<u16>,
    },
    /// Whether the PC `unique_id` has Foundation Sunshine's bandwidth test; None when the
    /// question did not get through.
    FoundationProbe {
        id: u64,
        epoch: u64,
        unique_id: String,
        found: Option<bool>,
    },
    /// The PC's `/internet-play/v1` reply as it came, read on its network.
    InternetPlay {
        id: u64,
        epoch: u64,
        unique_id: String,
        result: Result<String, String>,
    },
    /// This device's WAN address from STUN, the remote address of a PC found on the LAN.
    Remote {
        id: u64,
        result: std::io::Result<Option<Ipv4Addr>>,
    },
    Paired {
        id: u64,
        request: u64,
        result: Result<String, String>,
    },
    /// The 6-digit visual confirmation code for an in-flight v2 invite, once `PAKE_START` replies.
    InviteCode(String),
    /// An invite opened: the PC reached and paired over the internet, or why not. `id` is the
    /// PC in the list once the answer was taken in.
    Invited {
        result: Result<Box<nightjar_core::invite::Redeemed>, String>,
        id: Option<u64>,
    },
    Library {
        selection: Box<Selection>,
        cancel: nightjar_core::hosts::poll::PollCancel,
        moved: Option<(String, Box<ServerInfo>)>,
        id: u64,
        epoch: u64,
        result: Result<Vec<App>, String>,
    },
    Apps {
        id: u64,
        epoch: u64,
        result: Result<Vec<App>, String>,
    },
    Art {
        id: u64,
        app: i32,
        version: String,
        image: Option<egui::ColorImage>,
        /// What a stage and an app's card draw beside it, made on the worker.
        prepared: Option<crate::ambient::PreparedCover>,
        /// The pixels per point `image` was made smaller for, None when it is at its own size.
        sized: Option<f32>,
    },
    /// A cover that was given up for room has no file to come back from, and its PC is away: it
    /// is asked for again when the PC is back.
    ArtAway {
        id: u64,
        app: i32,
        version: String,
    },
    /// A cover's download failed other than with "not found": a title for now, and asked for
    /// again after [`ART_RETRY_INTERVAL`].
    ArtFailed {
        id: u64,
        app: i32,
        version: String,
    },
    /// A cover that was made smaller, loaded again for a screen that shows more of it.
    ArtSharper {
        id: u64,
        app: i32,
        version: String,
        image: egui::ColorImage,
        sized: Option<f32>,
    },
    /// What an app with a chosen picture would show without it; None when that is a title.
    AutomaticArt {
        id: u64,
        app: i32,
        image: Option<egui::ColorImage>,
    },
    /// Wide hero key art fetched from SteamGridDB cache or the host's hero asset endpoint.
    HeroArt {
        retry: bool,
        id: u64,
        app: i32,
        version: String,
        image: Option<egui::ColorImage>,
        /// Its file is wider: a larger window has it read again.
        cut: bool,
        /// What a stage draws beside it, made on the worker.
        prepared: Option<crate::ambient::PreparedCover>,
    },
    /// The small copy of a game's wide art for a wide card; no image when there is none.
    CardArt {
        retry: bool,
        id: u64,
        app: i32,
        version: String,
        image: Option<egui::ColorImage>,
        /// Its file has more to show in a larger window.
        cut: bool,
    },
    /// Wide hero key art was not on disk while the PC was away; clear loading without a retry penalty.
    HeroArtAway {
        /// It was asked for as the small copy in a card.
        card: bool,
        id: u64,
        app: i32,
        version: String,
    },
    /// Hero key art fetch failed with a transient error; retried after [`ART_RETRY_INTERVAL`].
    HeroArtFailed {
        card: bool,
        id: u64,
        app: i32,
        version: String,
    },
    Native {
        id: u64,
        epoch: u64,
        seq: u64,
        result: Result<Box<NativeRead>, String>,
    },
    /// Who plays the running game, read for selecting `app`; None when the PC did not say in time.
    SelectRead {
        token: u64,
        id: u64,
        app: i32,
        resume: bool,
        /// The user pressed Stream here too on "did not move".
        too: bool,
        read: Option<StreamMove>,
    },
    StreamMoved {
        id: u64,
        app: i32,
        /// The device the stream moved to; None when it did not, or the PC could not say.
        device: Option<String>,
    },
    MoveWatched {
        /// The prompt that asked: see [`crate::move_watch`].
        token: u64,
        id: u64,
        app: i32,
        read: Result<StreamMove, String>,
    },
    ContinueHere {
        id: u64,
        app: i32,
        result: Result<(), String>,
    },
    Session {
        id: u64,
        action: ActionId,
        result: Result<Box<Session>, String>,
    },
    /// The monitors a stream may start on ([`Hosts::read_launch_monitors`]).
    LaunchMonitors {
        id: u64,
        epoch: u64,
        result: Result<nightjar_core::http::native_api::launch_monitor::LaunchMonitors, String>,
    },
    Quit {
        id: u64,
        result: Result<(), String>,
    },
    /// Update now was sent for the game `title`; true when its `store` was asked.
    GameUpdate {
        id: u64,
        store: String,
        title: String,
        result: Result<bool, String>,
    },
    Wake {
        id: u64,
        run: u64,
        result: Result<(), String>,
    },
    WakeProgress {
        id: u64,
        run: u64,
        status: String,
    },
    WakeRelayDone {
        id: u64,
        run: u64,
        name: String,
        outcome: super::wake_relay::Outcome,
        relays: Vec<String>,
    },
    /// A Sleep PC step: the offer to confirm, or (`confirmed`) the answer to the request. `ask`
    /// is the number the UI gave the request, so an answer to an earlier ask is told apart.
    Sleep {
        id: u64,
        ask: u64,
        /// The PC's name when it was asked, for the message about the answer.
        name: String,
        confirmed: bool,
        both: bool,
        result: Result<SleepStep, String>,
    },
    /// A Restart PC or Shut down PC step, as [`Event::Sleep`].
    PcPower {
        id: u64,
        ask: u64,
        name: String,
        action: PcPower,
        confirmed: bool,
        result: Result<PcPowerStep, String>,
    },
    /// The PC answered an approval or a denial of a device waiting to pair.
    PairingAnswer {
        id: u64,
        request: String,
        name: String,
        denied: bool,
        result: Result<(), String>,
    },
    /// The PC's host update: `Started` once the PC took the request, then `Back` once it
    /// answers with the new version, or why either failed.
    HostUpdate {
        id: u64,
        name: String,
        result: Result<UpdateStep, String>,
    },
    /// Set up for USB devices: `SettingUp` while the PC installs its driver, then how it ended.
    UsbSetup {
        id: u64,
        name: String,
        result: Result<nightjar_core::http::native_api::usb::UsbHostState, String>,
    },
    /// The PC answered (or not) to being asked to drop this device. The pin is gone either way.
    Unpaired {
        id: u64,
        result: Result<(), String>,
    },
    Action {
        id: u64,
        result: Result<(), String>,
    },
    /// A game's artwork and facts record, looked up or read from disk ([`crate::game_info`]).
    GameInfo(Box<nightjar_policy::game_info::cache::Record>),
    StoreFacts {
        id: u32,
        fetch: bool,
        facts: Option<Box<nightjar_policy::game_info::cache::Facts>>,
    },
    /// IGDB was asked after a press; the error says whether it refused the keys.
    IgdbFacts {
        key: String,
        result: Result<(), bool>,
    },
    /// Host Hub Sync pass completed (`hub/snapshot`, outbox replay, and ETag covers).
    HubSync {
        id: u64,
        epoch: u64,
        seq: u64,
        engine: Box<nightjar_policy::hub_sync::SyncEngine>,
        cover_etags: std::collections::BTreeMap<u32, String>,
        updated_covers: Vec<u32>,
    },
    /// Paired Work native API response (`GET/POST /api/native/v1/workstation/*`).
    Workstation {
        id: u64,
        epoch: u64,
        reply: WorkstationEvent,
    },
}

/// Typed reply carried by [`Event::Workstation`].
pub enum WorkstationEvent {
    Status(Result<nightjar_core::http::native_api::workstation::Status, String>),
    Session {
        request_id: u64,
        action: nightjar_core::http::native_api::workstation::SessionAction,
        result: Result<nightjar_core::http::native_api::workstation::SessionReply, String>,
    },
    Viewers(Result<nightjar_core::http::native_api::workstation::Viewers, String>),
    Displays(Result<nightjar_core::http::native_api::workstation::Displays, String>),
    /// The answer to the size this device asked for by itself.
    ScreenMatched(Result<nightjar_core::http::native_api::workstation::Displays, ()>),
    Apps(Result<nightjar_core::http::native_api::workstation::Apps, String>),
    Manage(Result<nightjar_core::http::native_api::workstation::Manage, String>),
    Browser {
        request_id: u64,
        result: Option<nightjar_core::http::native_api::workstation::Browser>,
    },
}

/// The mDNS browse currently running, for the unicast probe below: each
/// `start_discovery` supersedes the last probe.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
static MDNS_PROBE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Whether the current browse found anything: while true the unicast probe
/// stays silent, so a normal network sees no extra traffic at all.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
static MDNS_FOUND: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How long the browse may stay empty before the unicast probe runs.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
const MDNS_SETTLE: std::time::Duration = std::time::Duration::from_secs(3);

/// A STUN answer is good for every PC found this soon after it. Later this device may be on
/// another network.
pub(super) const WAN_ADDRESS_KEPT: std::time::Duration = std::time::Duration::from_secs(10);

#[cfg(any(target_os = "ios", target_os = "tvos"))]
static IOS_BONJOUR_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(any(target_os = "ios", target_os = "tvos"))]
static IOS_BONJOUR_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

impl Hosts {
    /// False when no reply can come. A launch waiting on a read must not wait forever.
    pub(super) fn spawn(
        &self,
        name: &str,
        work: impl FnOnce() -> Option<Event> + Send + 'static,
    ) -> bool {
        // The demo library never reaches for a network, even by accident.
        if cfg!(feature = "demo-library") {
            return false;
        }
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        if let Err(e) = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                if let Some(event) = work() {
                    let _ = sender.send(event);
                    waker();
                }
            })
        {
            eprintln!("nightjar: cannot start {name} worker: {e}");
            return false;
        }
        true
    }

    /// Runs `work` on PC `id`'s worker for `lane`, started on its first request: the lane's
    /// requests wait for each other rather than each starting a thread. False when no worker
    /// could take it.
    pub(super) fn run_on(
        &mut self,
        id: u64,
        lane: Lane,
        work: impl FnOnce() -> Option<Event> + Send + 'static,
    ) -> bool {
        // The demo library never reaches for a network, even by accident.
        if cfg!(feature = "demo-library") {
            return true;
        }
        let mut job: PcJob = Box::new(work);
        if let Some(worker) = self.pc_workers.get(&(id, lane)) {
            match worker.send(job) {
                Ok(()) => return true,
                // Its thread ended (a request panicked): a new one takes the job.
                Err(std::sync::mpsc::SendError(back)) => job = back,
            }
        }
        let (jobs, queue) = channel::<PcJob>();
        let (sender, waker) = (self.sender.clone(), self.waker.clone());
        let name = match lane {
            Lane::Asked => "pc-worker",
            Lane::Background => "pc-poller",
        };
        let started = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                for job in queue {
                    if let Some(event) = job() {
                        if sender.send(event).is_err() {
                            return;
                        }
                        waker();
                    }
                }
            });
        let accepted = started.is_ok() && jobs.send(job).is_ok();
        if accepted {
            self.pc_workers.insert((id, lane), jobs);
        }
        accepted
    }

    /// Ends PC `id`'s workers, once the requests they hold are done.
    pub(super) fn drop_workers(&mut self, id: u64) {
        self.pc_workers.retain(|(pc, _), _| *pc != id);
        self.cancel_workstation_sessions(id);
    }

    /// Looks for PCs on the network from the start again: a search that could not start (a network
    /// not up yet, or its port held), and one that runs but found nothing. True when it runs now.
    pub fn search_again(&mut self) -> bool {
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            self._mdns = self.start_discovery();
            self.discovering = IOS_BONJOUR_ACTIVE.load(std::sync::atomic::Ordering::Acquire);
            return self.discovering;
        }
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        {
            if let Some(daemon) = self._mdns.clone() {
                if MDNS_FOUND.load(std::sync::atomic::Ordering::Acquire) {
                    self.ask_network(&daemon);
                } else if self.browse(&daemon).is_none() {
                    eprintln!("nightjar: the search for PCs could not be started over");
                }
            } else {
                self._mdns = self.start_discovery();
                self.discovering = self._mdns.is_some();
            }
            self.discovering
        }
    }

    /// While no PC is known, asks the network again every [`SEARCH_AGAIN_AFTER`]. The search
    /// itself asks ever more rarely, up to an hour apart, and an answer that a firewall or a
    /// missing Local Network permission held back never comes later: without this a player who
    /// allowed Nightjar, or started the streaming app, a minute into the search waited for nothing.
    /// Once a PC has answered it stops, so one the player then removes doesn't come back by itself.
    pub(super) fn keep_searching(&mut self, now: Instant) {
        if !search_again_due(
            self.discovering && self.identity.is_some(),
            self.list.is_empty(),
            self.searched_at,
            now,
        ) {
            return;
        }
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        self.search_again();
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        if let Some(daemon) = self._mdns.clone() {
            self.ask_network(&daemon);
            // Where multicast is blocked only the sweep finds a PC, one started since included.
            if sweep_again_due(
                MDNS_FOUND.load(std::sync::atomic::Ordering::Acquire),
                self.swept_at,
                now,
            ) {
                self.sweep(now);
            }
        }
        self.searched_at = Some(now);
    }

    pub(super) fn maybe_start_unicast_probe(&mut self) {
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        if let Some(generation) = should_launch_unicast_probe(
            self.discovering,
            self._mdns.is_some(),
            self.identity.is_some(),
            MDNS_FOUND.load(std::sync::atomic::Ordering::Acquire),
            self.mdns_discovery_gen,
            self.mdns_probe_spawned_gen,
        ) {
            self.mdns_probe_spawned_gen = Some(generation);
            self.spawn_unicast_probe(generation);
        }
    }

    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    fn spawn_unicast_probe(&self, generation: u64) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        let _ = std::thread::Builder::new()
            .name("mdns-probe".into())
            .spawn(move || {
                std::thread::sleep(MDNS_SETTLE);
                let stale = || {
                    MDNS_PROBE_GEN.load(std::sync::atomic::Ordering::Acquire) != generation
                        || MDNS_FOUND.load(std::sync::atomic::Ordering::Acquire)
                };
                if stale() {
                    return;
                }
                for (local, prefix) in probe_subnets() {
                    if stale() {
                        return;
                    }
                    let candidates =
                        nightjar_core::hosts::poll::subnet_probe_addresses(local, prefix);
                    'batches: for batch in candidates.chunks(32) {
                        if stale() {
                            return;
                        }
                        let found = probe_batch(&identity, batch);
                        if let Some((ip, name)) = found {
                            // Only break `'batches` for this subnet; leave global `MDNS_FOUND`
                            // unset so remaining subnets still finish if multicast is blocked.
                            if sender
                                .send(Event::Discovered {
                                    name,
                                    addresses: vec![ip.to_string()],
                                    port: 47989,
                                })
                                .is_err()
                            {
                                return;
                            }
                            waker();
                            break 'batches;
                        }
                    }
                }
            });
    }

    pub(super) fn start_discovery(&mut self) -> Option<mdns_sd::ServiceDaemon> {
        self.searched_at = Some(Instant::now());
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            let _ = MDNS_SERVICE;
            if !crate::ios_bridge::start_bonjour_browser() {
                return None;
            }
            let generation = IOS_BONJOUR_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            IOS_BONJOUR_ACTIVE.store(true, std::sync::atomic::Ordering::Release);
            let sender = self.sender.clone();
            let waker = self.waker.clone();
            let started = std::thread::Builder::new()
                .name("ios-bonjour".into())
                .spawn(move || {
                    while IOS_BONJOUR_GEN.load(std::sync::atomic::Ordering::Acquire) == generation {
                        let hosts = crate::ios_bridge::poll_bonjour_hosts();
                        for (name, addresses, port) in hosts {
                            if sender
                                .send(Event::Discovered {
                                    name,
                                    addresses,
                                    port,
                                })
                                .is_err()
                            {
                                if IOS_BONJOUR_GEN.load(std::sync::atomic::Ordering::Acquire)
                                    == generation
                                {
                                    IOS_BONJOUR_ACTIVE
                                        .store(false, std::sync::atomic::Ordering::Release);
                                    crate::ios_bridge::stop_bonjour_browser();
                                }
                                return;
                            }
                            waker();
                        }
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                });
            if started.is_err() {
                IOS_BONJOUR_ACTIVE.store(false, std::sync::atomic::Ordering::Release);
                crate::ios_bridge::stop_bonjour_browser();
            }
            None
        }
        #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
        {
            let daemon = mdns_sd::ServiceDaemon::new().ok()?;
            self.browse(&daemon)?;
            Some(daemon)
        }
    }

    /// A search from the start on `daemon`: multicast, and the unicast sweep if that stays empty.
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    fn browse(&mut self, daemon: &mdns_sd::ServiceDaemon) -> Option<()> {
        MDNS_FOUND.store(false, std::sync::atomic::Ordering::Release);
        self.ask_network(daemon)?;
        self.sweep(Instant::now());
        Some(())
    }

    /// Tries this device's own subnets address by address once multicast had its time to answer.
    /// A sweep still running gives way to the new one.
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    fn sweep(&mut self, now: Instant) {
        self.swept_at = Some(now);
        let generation = MDNS_PROBE_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        // Multicast-blocked networks lose new hosts silently: when this
        // browse found nothing in its settle window, sweep our own IPv4
        // subnets, unicast, for a serverinfo answer (bounded in
        // `subnet_probe_addresses`: /24 or smaller, first success per
        // subnet, batches of 32). Nothing is probed while mDNS works.
        // If `Hosts::new` runs before `set_identity`, `maybe_start_unicast_probe`
        // spawns the probe as soon as the identity arrives.
        self.mdns_discovery_gen = Some(generation);
        self.mdns_probe_spawned_gen = None;
        if self.identity.is_some() {
            self.mdns_probe_spawned_gen = Some(generation);
            self.spawn_unicast_probe(generation);
        }
    }

    /// Asks the network for its PCs now. A browse for the same service takes the place of the one
    /// before it in `daemon`, whose thread then ends, and starts over at one query a second.
    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    fn ask_network(&mut self, daemon: &mdns_sd::ServiceDaemon) -> Option<()> {
        let receiver = daemon.browse(MDNS_SERVICE).ok()?;
        self.searched_at = Some(Instant::now());
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        std::thread::Builder::new()
            .name("mdns".into())
            .spawn(move || {
                while let Ok(event) = receiver.recv() {
                    if let mdns_sd::ServiceEvent::ServiceResolved(service) = event {
                        MDNS_FOUND.store(true, std::sync::atomic::Ordering::Release);
                        let addresses = nightjar_policy::hosts::announced_addresses(
                            service.addresses.iter().map(ToString::to_string),
                        );
                        let name = service
                            .fullname
                            .split("._nvstream")
                            .next()
                            .unwrap_or_default()
                            .to_owned();
                        if sender
                            .send(Event::Discovered {
                                name,
                                addresses,
                                port: service.port,
                            })
                            .is_err()
                        {
                            break;
                        }
                        waker();
                    }
                }
            })
            .ok()?;
        Some(())
    }

    /// Asks STUN for this device's WAN address, which reaches a PC on its LAN from outside it
    /// once the router forwards the PC's ports (`LiFindExternalAddressIP4`, as Moonlight V+ PC
    /// does for a PC found by mDNS or added by a private IPv4 address).
    /// True when the saved address changed.
    pub(super) fn find_remote_address(&mut self, id: u64) -> bool {
        // Legacy STUN for a LAN PC's remote address only while Play over the internet is on:
        // with it off, no public-network contact at all (the PC may then simply have no
        // remote address; LAN and manual addresses are unaffected).
        if !self.stun || !nightjar_core::internet::enabled() {
            return false;
        }
        self.wan_address_for(id, |hosts| {
            hosts.spawn("stun", move || {
                let result = nightjar_core::stun::find_external_ipv4(
                    nightjar_core::stun::MOONLIGHT_STUN_SERVER,
                    nightjar_core::stun::MOONLIGHT_STUN_PORT,
                    nightjar_core::stun::STUN_TIMEOUT,
                );
                Some(Event::Remote { id, result })
            })
        })
    }

    /// Every PC here has the same WAN address, so PC `id` takes the last answer or waits for the
    /// request that is out. `ask` sends one.
    pub(super) fn wan_address_for(&mut self, id: u64, ask: impl FnOnce(&Self) -> bool) -> bool {
        if let Some((_, address)) = self.wan.filter(|(at, _)| at.elapsed() < WAN_ADDRESS_KEPT) {
            return address.is_some_and(|address| self.apply_remote_address(id, address));
        }
        if let Some(waiting) = &mut self.wan_waiting {
            waiting.push(id);
        } else if ask(self) {
            self.wan_waiting = Some(Vec::new());
        }
        false
    }

    /// Checks every host that is due. While the window is away (`shown` false) only the PC being
    /// woken (`waking`) and those in their recheck window are: a wake waits for its PC's answer,
    /// and a quit or a stream's end for the PC's new state. The others wait for the window.
    pub fn poll(&mut self, shown: bool, waking: Option<u64>) {
        self.poll_tracked(shown, waking);
    }

    #[cfg(any(target_os = "ios", target_os = "tvos"))]
    pub(super) fn update_discovery_state(&mut self) {
        self.discovering = IOS_BONJOUR_ACTIVE.load(std::sync::atomic::Ordering::Acquire);
    }

    /// A background poll can spend most of a wake waiting for the internet
    /// path. Check locally on the interactive worker in the meantime, with
    /// only one check outstanding and no second tunnel attempt.
    pub(super) fn check_waking_lan(&mut self, now: Instant, waking: Option<u64>) -> bool {
        let Some(id) = waking else { return false };
        if self.get(id).is_some_and(|host| {
            host.reach != Reach::Online
                && host.background_poll.is_some()
                && host.asked_poll.is_none()
                && host
                    .last_poll
                    .is_none_or(|t| now.saturating_duration_since(t) >= super::POLL_INTERVAL)
        }) {
            self.check_lan(id);
            return true;
        }
        false
    }

    /// The hosts [`Self::poll`] asks at `now`.
    pub(super) fn due(&self, now: Instant, shown: bool, waking: Option<u64>) -> Vec<u64> {
        let mut due: Vec<&super::Host> = self
            .list
            .iter()
            .filter(|h| {
                shown || Some(h.id) == waking || h.recheck_until.is_some_and(|until| now < until)
            })
            .filter(|h| !h.polling && h.background_poll.is_none())
            .filter(|h| {
                h.last_poll
                    .is_none_or(|t| now.saturating_duration_since(t) >= h.poll_interval(now))
            })
            .collect();
        // Of the found PCs those that waited the longest, as many as there is room for.
        due.sort_by_key(|h| h.last_poll);
        let mut room = self.room_for_checks();
        due.retain(|h| {
            if !h.only_found() || Some(h.id) == waking {
                return true;
            }
            let fits = room > 0;
            room = room.saturating_sub(1);
            fits
        });
        due.into_iter().map(|h| h.id).collect()
    }

    /// A quit, a closed game or a stream has ended: ask the PC what runs now, and keep asking
    /// every second for a while, since the PC changes its state after it has answered. Reads the
    /// native session and library too, because Home shows the running game from those.
    pub fn refresh_after_exit(&mut self, id: u64) {
        let Some(host) = self.get_mut(id) else { return };
        host.recheck_until = Some(Instant::now() + RECHECK_WINDOW);
        self.poll_one(id);
        self.refresh_native(id, true);
    }

    /// [`Self::poll_one`] for a check the user asked for, which the card shows as Checking….
    pub fn check_now(&mut self, id: u64) {
        self.poll_one(id);
        if let Some(host) = self.get_mut(id) {
            host.checking = host.polling;
            // Work checks need current permissions. Make the next native read full
            // now, even if a background poll answers before this check does.
            if host.native.work_offered && host.record.last_home_work {
                host.native.full_at = None;
            }
        }
    }

    /// Asks the PC now, beside a background poll still out rather than behind it. While another
    /// asked poll is out, this one starts once that answers: they never queue up, and only the
    /// answer to the newest ends the PC's Checking….
    pub fn poll_one(&mut self, id: u64) {
        if self.identity.is_none() {
            return;
        }
        let Some(host) = self.get_mut(id) else {
            return;
        };
        if host.asked_poll.is_some() {
            host.polling = true;
            host.last_poll = Some(Instant::now());
            host.poll_seq += 1;
            host.asked_again = true;
            return;
        }
        self.start_poll(id, Lane::Asked);
    }

    /// Poll `seq` of PC `id` answered, and its lane is free again. True when a poll was asked for
    /// meanwhile and starts now.
    pub(super) fn poll_landed(&mut self, id: u64, seq: u64) -> bool {
        let Some(host) = self.get_mut(id) else {
            return false;
        };
        if host.background_poll == Some(seq) {
            host.background_poll = None;
        }
        if host.asked_poll != Some(seq) {
            return false;
        }
        host.asked_poll = None;
        std::mem::take(&mut host.asked_again)
    }

    pub(super) fn start_poll(&mut self, id: u64, lane: Lane) {
        self.poll_worker(id, lane, false);
    }

    pub(super) fn check_lan(&mut self, id: u64) {
        self.poll_worker(id, Lane::Asked, true);
    }

    fn poll_worker(&mut self, id: u64, lane: Lane, lan_only: bool) {
        self.sync_overlay_epoch();
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get_mut(id) else {
            return;
        };
        host.polling = true;
        host.last_poll = Some(Instant::now());
        host.poll_seq += 1;
        let seq = host.poll_seq;
        match lane {
            Lane::Asked => host.asked_poll = Some(seq),
            Lane::Background => host.background_poll = Some(seq),
        }
        let record = host.record.clone();
        let internet_polls = host.internet_polls.clone();
        let announced = host.announced.clone();
        let strangers = Arc::clone(&host.strangers);
        let likely_online = host.reach == Reach::Online;
        let state = match host.reach {
            Reach::Online => HostReachState::Online,
            Reach::Offline => HostReachState::Offline,
            Reach::Unknown => HostReachState::Unknown,
        };
        let mut selected = self.selection(self.get(id), record.server_id());
        let blocked: Vec<_> = selected.peers.iter().filter_map(Target::primary).collect();
        let manual = record.manual;
        let probe_identity = identity.clone();
        let met = Arc::clone(&strangers);
        let sighted = announced.clone();
        let poll = move || {
            let internet_enabled = !lan_only && internet_enabled_for(&record);
            let mut failure = PollFailure::default();
            let reply = internet_reply(&record)
                .filter(|_| internet_enabled && record.pinned_address.is_none());
            let plan = path_plan(
                state,
                0,
                nightjar_policy::hosts::is_tunnel_address(&record.address),
                || super::away::whereabouts(&record, &super::wake_relay::own_subnets()),
            );
            let answered = |(address, (info, path)): (String, (ServerInfo, InfoPath))| {
                Some(Event::Info {
                    id,
                    seq,
                    address,
                    path,
                    result: Ok(Box::new(info)),
                })
            };
            let through_the_path = |reply: &InternetPlay, tried| {
                poll_through_the_path(&identity, &record, reply, tried, &internet_polls)
            };
            let mut path_silent = false;
            if let Some(reply) = &reply {
                if plan.beside {
                    internet::start_beside(&record.unique_id, reply, &internet_polls);
                }
                // It came through since the last poll, whose addresses were all silent.
                if !likely_online && internet::came_through_beside(&record.unique_id) {
                    match through_the_path(reply, internet::Tried::default()) {
                        Ok(answer) => return answered(answer),
                        Err(fail) => {
                            path_silent = true;
                            failure.another_pc |= fail.another_pc;
                        }
                    }
                }
            }
            if !lan_only && reply.is_none() {
                // Switched off for this PC, or one address chosen, since the path started.
                internet::end_beside(&record.unique_id);
            }
            let mut addresses = if lan_only {
                lan_check_addresses(&record, &announced)
            } else {
                let mut addresses = poll_addresses_for(&record, internet_enabled);
                if record.pinned_address.is_none() && !announced.is_empty() {
                    addresses.retain(|a| !announced.contains(a));
                    addresses.splice(..0, announced.iter().cloned());
                }
                link_local_last(&mut addresses);
                addresses
            };
            if !record.unique_id.is_empty() {
                addresses.retain(|address| {
                    !blocked.iter().any(|ep| {
                        ep.port == super::http_port(record.http_port)
                            && same_address(&ep.address, address)
                    })
                });
            }
            let probe_identity = Arc::clone(&identity);
            let probe_record = record.clone();
            let probe_announced = announced.clone();

            let tried =
                match poll_addresses_staggered(addresses, POLL_STAGGER_DELAY, move |address| {
                    let result =
                        client_for(&probe_identity, &probe_record, address).and_then(|c| {
                            let checked = c.server_info_polled(likely_online);
                            if probe_announced.iter().any(|a| a == address)
                                && let Some(info) = stranger_at(&c, &checked, &probe_record)
                            {
                                met.lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .push(Stranger {
                                        address: address.to_owned(),
                                        server: info.unique_id,
                                        name: info.hostname,
                                    });
                            }
                            checked.map_err(|e| poll_error(&e))
                        });
                    match result {
                        Ok((info, _))
                            if !probe_record.unique_id.is_empty()
                                && info.unique_id != probe_record.server_id() =>
                        {
                            Err(ANOTHER_PC_ANSWERS.into())
                        }
                        Ok(ok) => Ok(ok),
                        Err(e) => Err(e),
                    }
                }) {
                    Ok((address, answer)) => {
                        // Whatever still looks for the PC over the internet can end.
                        internet::end_beside(&record.unique_id);
                        return answered((address, answer));
                    }
                    Err((failed_addresses, errors)) => {
                        for error in errors {
                            failure.failed(error);
                        }
                        failed_addresses
                    }
                };
            if lan_only {
                return Some(Event::LanMiss { id, seq });
            }
            // Every direct path failed. The punched one is waited for once the PC reads as away, or
            // where somebody already does (right after redeeming a punched invite). Until then it
            // only says how it stands, and answers if it came through during this poll.
            if let Some(reply) = &reply {
                let asked = |address: String| tried.contains(&address);
                let tried = internet::Tried {
                    lan: asked(record.address.clone()),
                    ipv6: reply.ipv6.iter().any(|ip| asked(ip.to_string())),
                    mapped: reply.external_ipv4.is_some_and(|ip| asked(ip.to_string())),
                };
                let uid = &record.unique_id;
                if !path_silent
                    && (plan.waits
                        || internet::waited_for(uid)
                        || internet::connected(uid).is_some())
                {
                    match through_the_path(reply, tried) {
                        Ok(answer) => return answered(answer),
                        Err(fail) => {
                            failure.another_pc |= fail.another_pc;
                            failure.failed(fail.words);
                        }
                    }
                } else {
                    failure.failed(internet::unreachable(reply, tried, internet::so_far(uid)));
                }
            }
            Some(Event::Info {
                id,
                seq,
                address: record.address.clone(),
                path: InfoPath::Plain,
                result: Err(failure.reason()),
            })
        };
        let accepted = self.run_on(id, lane, move || {
            poll().map(|event| {
                let met = std::mem::take(&mut *strangers.lock().unwrap_or_else(|e| e.into_inner()));
                // As announced, not in the order they answered: IPv4 comes first.
                selected.strangers = sighted
                    .iter()
                    .filter_map(|a| met.iter().rfind(|s| s.address == *a).cloned())
                    .collect();
                selected.finish(event, manual, |server, probe, cert| {
                    try_poll_ip(
                        &super::shared_pool_for(&probe_identity),
                        probe,
                        Some(server),
                        cert,
                        true,
                    )
                })
            })
        });
        if !accepted {
            self.fail_pending_pair(id, super::PAIR_NETWORK);
            // No worker could take it (no thread to be had): the lane is free for the next poll, or
            // the PC would read Checking… and take none until Nightjar is started again.
            if let Some(host) = self.get_mut(id) {
                match lane {
                    Lane::Asked => host.asked_poll = None,
                    Lane::Background => host.background_poll = None,
                }
                host.polling = false;
                host.checking = false;
            }
        }
    }

    /// A new renderer (Linux's switch to the GPU renderer): the covers went with the old
    /// one and load again from the art cache as they are asked for ([`Self::request_art`]).
    pub fn renderer_changed(&mut self) {
        for host in &mut self.list {
            Arc::make_mut(&mut host.art).retain(|_, art| !matches!(art, Art::Ready(_)));
            // The files can still be read offline. Absence means we already tried without success.
            for pictures in [&mut host.hero_art, &mut host.card_art.art] {
                for art in Arc::make_mut(pictures).values_mut() {
                    if matches!(art, Art::Ready(_)) {
                        *art = Art::Dropped;
                    }
                }
            }
            Arc::make_mut(&mut host.art_sized).clear();
        }
        self.art_used.clear();
        self.automatic = None;
    }

    #[cfg(test)]
    pub(crate) fn insert_test_cover(&mut self, app: i32, ctx: &egui::Context) {
        let id = self.list[0].id;
        Arc::make_mut(&mut self.list[0].art_versions).insert(app, "v1".into());
        self.sender
            .send(Event::Art {
                id,
                app,
                version: "v1".into(),
                image: Some(egui::ColorImage::filled(
                    [30, 40],
                    egui::Color32::from_rgb(20, 200, 20),
                )),
                prepared: None,
                sized: Some(1.0),
            })
            .expect("art channel");
        self.drain(ctx);
    }

    #[cfg(test)]
    pub(crate) fn has_cover_version(&self, app: i32) -> bool {
        self.list[0].art_versions.contains_key(&app)
    }
}

/// Why the punched path gave no answer.
struct PathSilent {
    another_pc: bool,
    words: String,
}

/// Asks the PC through the punched path, waiting for it where it is not through yet: this device's
/// end of it, and the PC's answer there.
fn poll_through_the_path(
    identity: &Arc<ClientIdentity>,
    record: &HostRecord,
    reply: &InternetPlay,
    tried: internet::Tried,
    polls: &PollCancel,
) -> Result<(String, (ServerInfo, InfoPath)), PathSilent> {
    let at = internet::punch_for_poll(&record.unique_id, reply, tried, Some(polls));
    let (http, https) = at.map_err(|words| PathSilent {
        another_pc: false,
        words,
    })?;
    let address = http.ip().to_string();
    super::client_at_ports(identity, record, &address, http.port(), https)
        .and_then(|c| c.server_info_polled(true).map_err(|e| poll_error(&e)))
        .map(|answer| (address, answer))
        .map_err(|e| PathSilent {
            another_pc: e == ANOTHER_PC_ANSWERS,
            words: internet::unreachable(reply, tried, Some(e)),
        })
}

/// Who answered instead of the saved PC. Its certificate is all a paired PC's check learns, so
/// the other one is asked once more, over HTTP: the answer is only a hint where to look next.
pub(super) fn stranger_at(
    client: &nightjar_core::http::HostClient,
    checked: &Result<(ServerInfo, InfoPath), nightjar_core::http::Error>,
    record: &HostRecord,
) -> Option<ServerInfo> {
    let info = match checked {
        Ok((info, _)) => info.clone(),
        Err(nightjar_core::http::Error::CertificateMismatch) => {
            client.server_info_http(true).ok()?
        }
        Err(_) => return None,
    };
    let known = record.server_id();
    (!known.is_empty() && !info.unique_id.is_empty() && info.unique_id != known).then_some(info)
}

/// Whether Play over the internet is allowed for `record`, combining the global setting
/// (`nightjar_core::internet::enabled()`) with any per-PC override on `record.settings`.
pub(super) fn internet_enabled_for(record: &HostRecord) -> bool {
    let base = crate::config::Settings {
        internet_play: nightjar_core::internet::enabled(),
        ..crate::config::Settings::default()
    };
    record.settings(&base).internet_play
}

/// The addresses a poll tries in turn.
pub(crate) fn poll_addresses(record: &HostRecord) -> Vec<String> {
    poll_addresses_for(record, true)
}

/// The addresses a poll tries in turn, omitting cached `internet_play` WAN endpoints when
/// `internet_enabled` is false.
pub(crate) fn poll_addresses_for(record: &HostRecord, internet_enabled: bool) -> Vec<String> {
    let reply = internet_enabled.then(|| internet_reply(record)).flatten();
    nightjar_core::hosts::poll::desktop_poll_addresses(&record.to_shared_fields(), reply.as_ref())
}

/// Keep the interactive worker free of DDNS and internet timeouts while the full
/// poll is out. A partial mDNS update can omit a working interface, so check the
/// announcement first and then the remaining saved LAN addresses.
pub(super) fn lan_check_addresses(record: &HostRecord, announced: &[String]) -> Vec<String> {
    let mut addresses = Vec::new();
    let hints = announced.iter().filter(|_| record.pinned_address.is_none());
    for address in hints.cloned().chain(poll_addresses_for(record, false)) {
        if !addresses.contains(&address)
            && !nightjar_policy::hosts::poll::is_wan_address(&address)
            && !away_address(record, &address)
        {
            addresses.push(address);
        }
    }
    link_local_last(&mut addresses);
    addresses
}

/// One network card of this device alone reaches a link-local address: asked early, it would win
/// against an address that works from every network.
fn link_local_last(addresses: &mut [String]) {
    addresses.sort_by_key(|a| nightjar_policy::hosts::is_link_local(a));
}

/// The PC's stored internet play reply, read again.
pub(super) fn internet_reply(record: &HostRecord) -> Option<nightjar_core::http::InternetPlay> {
    nightjar_core::hosts::poll::parse_internet_reply(record.internet_play.as_deref())
}

/// Whether `address` reaches the PC from outside its network.
pub(super) fn away_address(record: &HostRecord, address: &str) -> bool {
    nightjar_core::hosts::poll::away_address(
        &record.to_shared_fields(),
        internet_reply(record).as_ref(),
        address,
    )
}

/// `text` as an IPv4 address that a PC outside this network can be reached at.
pub(super) fn public_ipv4(text: &str) -> Option<String> {
    nightjar_policy::hosts::public_ipv4(text).map(|ip| ip.to_string())
}

/// This device's own IPv4 subnets worth a unicast probe: up, non-loopback
/// interfaces (tunnel addresses are /32s and sweep nothing anyway), one entry
/// per subnet.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
fn probe_subnets() -> Vec<(Ipv4Addr, u8)> {
    let Ok(interfaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut subnets: Vec<(Ipv4Addr, u8)> = Vec::new();
    for interface in &interfaces {
        if !interface.is_oper_up() || interface.is_loopback() {
            continue;
        }
        if let if_addrs::IfAddr::V4(v4) = &interface.addr {
            let prefix = u32::from(v4.netmask).count_ones() as u8;
            // Only a sweepable subnet (the sweep itself re-checks): this also
            // keeps the mask shift inside 2..=8.
            if !(24..=30).contains(&prefix) {
                continue;
            }
            let mask = u32::MAX << (32 - prefix);
            let network = u32::from(v4.ip) & mask;
            if !subnets
                .iter()
                .any(|&(ip, p)| p == prefix && u32::from(ip) & mask == network)
            {
                subnets.push((v4.ip, prefix));
            }
        }
    }
    subnets
}

/// How often the network is asked again while no PC is known: longer than the first answers take,
/// and short enough to follow a permission or a streaming app that came late.
pub(super) const SEARCH_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(20);

/// Whether [`Hosts::keep_searching`] asks now. `running`: a search runs and could pair.
pub(super) fn search_again_due(
    running: bool,
    empty: bool,
    searched_at: Option<Instant>,
    now: Instant,
) -> bool {
    running
        && empty
        && searched_at.is_some_and(|at| now.saturating_duration_since(at) >= SEARCH_AGAIN_AFTER)
}

/// How often the subnets are swept again while no PC is known. A sweep is one connection attempt to
/// each of at most 254 addresses: every two minutes that is two a second on average, and only while
/// the player looks at an empty list.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
pub(super) const SWEEP_AGAIN_AFTER: std::time::Duration = std::time::Duration::from_secs(120);

/// Whether a search that is due sweeps the subnets too: not while multicast finds PCs.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
pub(super) fn sweep_again_due(mdns_found: bool, swept_at: Option<Instant>, now: Instant) -> bool {
    !mdns_found && swept_at.is_none_or(|at| now.saturating_duration_since(at) >= SWEEP_AGAIN_AFTER)
}

/// Whether `set_identity` should launch the unicast fallback probe for the current discovery
/// generation.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
pub(super) fn should_launch_unicast_probe(
    discovering: bool,
    has_daemon: bool,
    has_identity: bool,
    mdns_found: bool,
    discovery_gen: Option<u64>,
    spawned_gen: Option<u64>,
) -> Option<u64> {
    if !discovering || !has_daemon || !has_identity || mdns_found {
        return None;
    }
    let generation = discovery_gen?;
    (spawned_gen != Some(generation)).then_some(generation)
}

/// How long address 0 gets a head start before racing remaining addresses in parallel
/// (matching `session/net.rs`'s 250 ms Happy-Eyeballs preference window).
const POLL_STAGGER_DELAY: std::time::Duration = std::time::Duration::from_millis(250);

/// Races `addresses` with a Happy-Eyeballs stagger: address 0 runs first and gets up to `stagger`
/// to answer before the remaining addresses race in parallel. Single-address polls run inline
/// without spawning a thread. Returns the first `Ok((address, value))`, or `(tried, errors)` in
/// original address order when every address fails.
fn poll_addresses_staggered<T, F>(
    addresses: Vec<String>,
    stagger: std::time::Duration,
    probe: F,
) -> Result<(String, T), (Vec<String>, Vec<String>)>
where
    T: Send + 'static,
    F: Fn(&str) -> Result<T, String> + Send + Sync + 'static,
{
    if addresses.is_empty() {
        return Err((Vec::new(), Vec::new()));
    }
    if addresses.len() == 1 {
        let address = addresses.into_iter().next().unwrap();
        return match probe(&address) {
            Ok(value) => Ok((address, value)),
            Err(error) => Err((vec![address], vec![error])),
        };
    }
    let probe = Arc::new(probe);
    let total = addresses.len();
    let mut errors: Vec<Option<String>> = vec![None; total];
    let (tx, rx) = channel::<(usize, String, Result<T, String>)>();
    let mut in_flight = 0usize;

    let spawn_probe =
        |index: usize, address: String, in_flight: &mut usize, errors: &mut [Option<String>]| {
            let tx = tx.clone();
            let probe = Arc::clone(&probe);
            if std::thread::Builder::new()
                .name("poll-addr".into())
                .spawn(move || {
                    let result = probe(&address);
                    let _ = tx.send((index, address, result));
                })
                .is_ok()
            {
                *in_flight += 1;
            } else {
                errors[index] = Some("could not start poll worker".into());
            }
        };

    let mut iter = addresses.iter().cloned().enumerate();
    if let Some((index, first)) = iter.next() {
        spawn_probe(index, first, &mut in_flight, &mut errors);
    }

    // Give address 0 up to `stagger` to answer before racing the remaining addresses.
    if in_flight > 0 {
        match rx.recv_timeout(stagger) {
            Ok((_index, address, Ok(value))) => return Ok((address, value)),
            Ok((index, _address, Err(error))) => {
                in_flight -= 1;
                errors[index] = Some(error);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                in_flight = 0;
            }
        }
    }

    for (index, address) in iter {
        spawn_probe(index, address, &mut in_flight, &mut errors);
    }
    drop(tx);

    while in_flight > 0 {
        match rx.recv() {
            Ok((_index, address, Ok(value))) => return Ok((address, value)),
            Ok((index, _address, Err(error))) => {
                in_flight -= 1;
                errors[index] = Some(error);
            }
            Err(_) => break,
        }
    }

    let mut tried = Vec::with_capacity(total);
    let mut ordered_errors = Vec::with_capacity(total);
    for (address, error) in addresses.into_iter().zip(errors) {
        if let Some(error) = error {
            tried.push(address);
            ordered_errors.push(error);
        }
    }
    Err((tried, ordered_errors))
}

/// One probe batch: the first address (in batch order) whose serverinfo
/// answers, with the name it gave. A bare TCP answer is not enough: only a
/// `/serverinfo` success becomes a candidate, exactly like a poll.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
fn probe_batch(
    identity: &Arc<nightjar_core::http::ClientIdentity>,
    batch: &[Ipv4Addr],
) -> Option<(Ipv4Addr, String)> {
    probe_batch_cancellable(batch, |ip, cancel| probe_one(identity, ip, cancel))
}

/// Runs `probe` across every address in `batch` on scoped worker threads and joins all workers
/// before returning the first success in batch order (no detached worker threads on early match).
#[cfg(all(test, not(any(target_os = "ios", target_os = "tvos"))))]
pub(super) fn probe_batch_with<F>(batch: &[Ipv4Addr], probe: F) -> Option<(Ipv4Addr, String)>
where
    F: Fn(Ipv4Addr) -> Option<String> + Sync,
{
    probe_batch_scoped(batch, false, |ip, _cancel| probe(ip))
}

/// Runs `probe` across `batch` on scoped worker threads with a shared `AtomicBool` early-cancel
/// signal set once any worker finds a host, skipping unstarted workers and letting in-flight
/// probes stop before issuing HTTP requests while still joining every spawned worker cleanly.
#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
pub(super) fn probe_batch_cancellable<F>(batch: &[Ipv4Addr], probe: F) -> Option<(Ipv4Addr, String)>
where
    F: Fn(Ipv4Addr, &std::sync::atomic::AtomicBool) -> Option<String> + Sync,
{
    probe_batch_scoped(batch, true, probe)
}

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
fn probe_batch_scoped<F>(
    batch: &[Ipv4Addr],
    skip_on_cancel: bool,
    probe: F,
) -> Option<(Ipv4Addr, String)>
where
    F: Fn(Ipv4Addr, &std::sync::atomic::AtomicBool) -> Option<String> + Sync,
{
    let cancel = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(batch.len());
        for &ip in batch {
            if skip_on_cancel && cancel.load(std::sync::atomic::Ordering::Acquire) {
                break;
            }
            let probe = &probe;
            let cancel = &cancel;
            let spawned = std::thread::Builder::new()
                .name("mdns-probe-ip".into())
                .spawn_scoped(scope, move || {
                    if skip_on_cancel && cancel.load(std::sync::atomic::Ordering::Acquire) {
                        return None;
                    }
                    let found = probe(ip, cancel);
                    if found.is_some() {
                        cancel.store(true, std::sync::atomic::Ordering::Release);
                    }
                    found
                });
            handles.push((ip, spawned.ok()));
        }
        let mut first = None;
        for (ip, handle) in handles {
            if let Some(Ok(Some(name))) = handle.map(std::thread::ScopedJoinHandle::join)
                && first.is_none()
            {
                first = Some((ip, name));
            }
        }
        first
    })
}

#[cfg(not(any(target_os = "ios", target_os = "tvos")))]
fn probe_one(
    identity: &Arc<nightjar_core::http::ClientIdentity>,
    ip: Ipv4Addr,
    cancel: &std::sync::atomic::AtomicBool,
) -> Option<String> {
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    let address = (ip, 47989).into();
    std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(350)).ok()?;
    if cancel.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    let record = HostRecord {
        address: ip.to_string(),
        ..Default::default()
    };
    let (info, _) = client_for(identity, &record, &ip.to_string())
        .ok()?
        .server_info_checked(false)
        .ok()?;
    Some(if info.hostname.is_empty() {
        ip.to_string()
    } else {
        info.hostname
    })
}

#[cfg(test)]
mod poll_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[test]
    fn poll_addresses_staggered_prefers_fast_first_address_without_probing_fallbacks() {
        let called = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&called);
        let res = poll_addresses_staggered(
            vec!["192.0.2.1".into(), "192.0.2.2".into(), "192.0.2.3".into()],
            Duration::from_millis(250),
            move |addr| {
                c.fetch_add(1, Ordering::SeqCst);
                if addr == "192.0.2.1" {
                    Ok(addr.to_owned())
                } else {
                    Err("should not be probed".into())
                }
            },
        );
        assert_eq!(res, Ok(("192.0.2.1".into(), "192.0.2.1".into())));
        assert_eq!(called.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn poll_addresses_staggered_races_fallbacks_after_stagger_when_first_hangs() {
        let release = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let released = Arc::clone(&release);
        let timed_out = Arc::new(AtomicUsize::new(0));
        let hung = Arc::clone(&timed_out);
        let res = poll_addresses_staggered(
            vec!["192.0.2.1".into(), "192.0.2.2".into(), "192.0.2.3".into()],
            Duration::from_millis(40),
            move |addr| match addr {
                "192.0.2.2" => Ok("fallback-ok"),
                _ => {
                    let give_up = Instant::now() + Duration::from_secs(30);
                    while !released.load(Ordering::SeqCst) && Instant::now() < give_up {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    hung.fetch_add(1, Ordering::SeqCst);
                    Err("timed out".into())
                }
            },
        );
        assert_eq!(res, Ok(("192.0.2.2".into(), "fallback-ok")));
        assert_eq!(
            timed_out.load(Ordering::SeqCst),
            0,
            "the fallback should win while addr 0 still hangs"
        );
        release.store(true, Ordering::SeqCst);
    }

    #[test]
    fn poll_addresses_staggered_launches_fallbacks_immediately_on_fast_first_failure() {
        let stagger = Duration::from_secs(30);
        let start = Instant::now();
        let res = poll_addresses_staggered(
            vec!["192.0.2.1".into(), "192.0.2.2".into()],
            stagger,
            move |addr| match addr {
                "192.0.2.1" => Err("connection refused".into()),
                "192.0.2.2" => Ok("fast-fallback"),
                _ => unreachable!(),
            },
        );
        let elapsed = start.elapsed();
        assert_eq!(res, Ok(("192.0.2.2".into(), "fast-fallback")));
        assert!(
            elapsed < stagger,
            "fast failure on addr 0 must not wait out stagger ({elapsed:?})"
        );
    }

    #[test]
    fn poll_addresses_staggered_preserves_address_order_when_all_fail() {
        let res: Result<(String, ()), _> = poll_addresses_staggered(
            vec!["192.0.2.1".into(), "192.0.2.2".into(), "192.0.2.3".into()],
            Duration::from_millis(10),
            move |addr| {
                if addr == "192.0.2.2" {
                    std::thread::sleep(Duration::from_millis(30));
                }
                Err(format!("err:{addr}"))
            },
        );
        assert_eq!(
            res,
            Err((
                vec!["192.0.2.1".into(), "192.0.2.2".into(), "192.0.2.3".into()],
                vec![
                    "err:192.0.2.1".into(),
                    "err:192.0.2.2".into(),
                    "err:192.0.2.3".into(),
                ]
            ))
        );
    }

    #[cfg(not(any(target_os = "ios", target_os = "tvos")))]
    #[test]
    fn probe_batch_cancellable_signals_early_cancel_to_siblings() {
        let batch = [
            Ipv4Addr::new(192, 0, 2, 10),
            Ipv4Addr::new(192, 0, 2, 11),
            Ipv4Addr::new(192, 0, 2, 12),
            Ipv4Addr::new(192, 0, 2, 13),
        ];
        let saw_cancel = AtomicUsize::new(0);
        let started = AtomicUsize::new(0);
        let found = probe_batch_cancellable(&batch, |ip, cancel| {
            started.fetch_add(1, Ordering::SeqCst);
            if ip == Ipv4Addr::new(192, 0, 2, 10) {
                return Some("MatchedHost".into());
            }
            // 10 s: a sibling that runs them all out was never told to stop.
            for _ in 0..2_000 {
                if cancel.load(Ordering::Acquire) {
                    saw_cancel.fetch_add(1, Ordering::SeqCst);
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            None
        });
        assert_eq!(
            found,
            Some((Ipv4Addr::new(192, 0, 2, 10), "MatchedHost".into()))
        );
        // Every non-matching IP was either skipped before start or aborted upon seeing `cancel`.
        let non_matching_started = started.load(Ordering::SeqCst).saturating_sub(1);
        assert_eq!(saw_cancel.load(Ordering::SeqCst), non_matching_started);
    }
}
