//! The PCs the TV knows, on the engine's shared [`HostManager`] (the same `hosts.json`, polling
//! and pairing Android uses), with mDNS discovery and the slow requests (pairing, app lists,
//! quitting, waking) on worker threads that report back as [`Event`]s.

use std::collections::{HashMap, HashSet};
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use nightjar_core::connect::launch::is_retryable_http_error;
use nightjar_core::hosts::client_pool::PooledHostClient;
use nightjar_core::hosts::manager::{HostManager, HostSnapshot, LinkAddOutcome};
use nightjar_core::hosts::pairing::{PairSecret, execute_pair_for_entry};
use nightjar_core::hosts::{EndpointSlot, HostEntry};
use nightjar_core::http::{Error as HttpError, HostClient};
use nightjar_desktop_config::config::HostRecord;
use nightjar_desktop_config::failure_text;
use nightjar_desktop_config::strings::{en, tr};
use nightjar_desktop_ui::cover_queue::CoverQueue;
use nightjar_desktop_ui::hosts as words;
use nightjar_policy::hosts::pairing::{PairFailureKind, UnpairFailureKind};
use nightjar_policy::hosts::{DEFAULT_HTTP_PORT, HostReachState};
use nightjar_policy::http::{App, ServerInfo};

use crate::app::{AddedPc, Event, send_event};
use crate::logf;
use crate::pairing::Attempts;

/// Disk budget for cached covers and wide art under `<data_dir>/covers/` (40 MiB). Covers come first:
/// wide art, many times a cover's size, only has what they leave ([`prune_cover_disk_cache`]).
const COVER_DISK_BUDGET: u64 = 40 * 1024 * 1024;
/// High-water mark above [`COVER_DISK_BUDGET`] before scanning the disk cache to prune.
const COVER_DISK_HIGH_WATER: u64 = COVER_DISK_BUDGET + 4 * 1024 * 1024;

/// What the cache holds for a game whose PC has no cover. Never an empty file: a power cut leaves
/// those where a cover was being written.
const NO_COVER: &[u8] = b"no cover";
/// What the file of the cover of an entry that is no game has before its ".png". Up to 8.1.0 the picture
/// a PC brings itself for its desktop was kept as a cover, shrunk, so nothing tells it from one: under
/// this name the PC is asked once more, and the old file goes ([`remove_stale_cover_versions`]). With a
/// dot, which no version keeps ([`safe_name`]).
const NO_GAME_MARK: &str = ".2";
/// The most memory a decoded cover may take: a TV gives an app little, and draws the cover at
/// 360x480.
const COVER_DECODE_BYTES: u64 = 96 * 1024 * 1024;
/// The most pixels a cover may have on a side. A progressive JPEG's coefficients take about twice
/// the decoded picture's memory on top, which the limit above does not count.
const COVER_MOST_SIDE: u32 = 4096;

const MDNS_SERVICE: &str = "_nvstream._tcp.local.";

/// Build the request from the same snapshot used for identity and pairing checks.
fn request_client(manager: &HostManager, selected: &HostSnapshot) -> Result<HostClient, String> {
    let endpoint = selected.request_endpoint();
    manager
        .pool()
        .take(
            &endpoint.address,
            endpoint.port,
            selected.request_https_port(),
            selected.entry.server_certificate_der().as_deref(),
        )
        .map(|(client, _)| client)
        .map_err(|e| e.to_string())
}

/// As [`request_client`], and back to the pool once dropped: what it keeps of the PC, the list of
/// games above all, is there for the next read, which then costs a few bytes while nothing changed.
fn lent_client(manager: &HostManager, selected: &HostSnapshot) -> Result<PooledHostClient, String> {
    let endpoint = selected.request_endpoint();
    manager
        .pool()
        .borrow(
            &endpoint.address,
            endpoint.port,
            selected.request_https_port(),
            selected.entry.server_certificate_der().as_deref(),
        )
        .map_err(|e| e.to_string())
}

/// Keep the expected server ID and TLS pin from one registry snapshot.
pub struct SelectedClient {
    client: HostClient,
    server_id: String,
}

impl SelectedClient {
    pub fn verify(&self) -> Result<(HostClient, ServerInfo), Refusal> {
        let info = self
            .client
            .server_info_https()
            .map_err(|e| Refusal::of(&e))?;
        verify_identity(&self.server_id, &info)?;
        Ok((self.client.detached(), info))
    }
}

/// Why a request to the PC failed, for the player, and whether asking again can help.
pub struct Refusal {
    pub text: String,
    /// The connection failed, not the PC's answer: a recovery tries again.
    pub retry: bool,
}

impl Refusal {
    pub fn of(error: &HttpError) -> Self {
        Self {
            text: request_text(error),
            retry: is_retryable_http_error(error),
        }
    }
}

impl From<String> for Refusal {
    fn from(text: String) -> Self {
        Self { text, retry: false }
    }
}

impl From<Refusal> for String {
    fn from(refusal: Refusal) -> Self {
        refusal.text
    }
}

const NOT_PAIRED: &str = en("This PC is not paired.");

/// A request to the PC that failed, for the player; the error itself goes to the log.
pub fn request_text(error: &HttpError) -> String {
    logf!("the request to the PC failed: {error}");
    match error {
        HttpError::CertificateMismatch => tr(failure_text::ANOTHER_PC_ANSWERS).into(),
        HttpError::NotPaired => tr(NOT_PAIRED).into(),
        HttpError::Status { code, message } => failure_text::refused_text(*code, message),
        _ => failure_text::unreachable_text().into(),
    }
}

fn verify_identity(server_id: &str, info: &ServerInfo) -> Result<(), String> {
    if server_id.is_empty() || info.unique_id != server_id {
        return Err(tr("A different PC answered at this address.").into());
    }
    if info.access_ended() {
        return Err(tr(failure_text::ACCESS_ENDED).into());
    }
    if !info.paired {
        return Err(tr(NOT_PAIRED).into());
    }
    Ok(())
}

/// How often the network is asked again while no PC is known, as on the desktop
/// (`SEARCH_AGAIN_AFTER` in `desktop/src/hosts/poll.rs`): the search itself asks ever more rarely,
/// and a PC whose streaming app started a minute later would wait for nothing.
const SEARCH_AGAIN_AFTER: Duration = Duration::from_secs(20);

/// The search for PCs on the network.
#[derive(Default)]
struct Search {
    daemon: Option<mdns_sd::ServiceDaemon>,
    /// When the network was last asked; None while no search runs.
    asked: Option<Instant>,
    /// When it last could not be asked: Wi-Fi comes back a moment after the TV wakes.
    failed: Option<Instant>,
    /// A PC was known since the player last searched: one the player then removes doesn't come
    /// back by itself.
    answered: bool,
    /// Where the PCs the player removed were. A search that begins anew hears of every PC again.
    removed: Arc<Mutex<HashSet<EndpointSlot>>>,
}

impl Search {
    fn stop(&mut self) {
        (self.asked, self.failed) = (None, None);
        if let Some(daemon) = self.daemon.take() {
            let _ = daemon.shutdown();
        }
    }

    /// Whether to ask the network again at `now`, with the list of PCs `empty` or not.
    fn due(&mut self, empty: bool, now: Instant) -> bool {
        self.answered |= !empty;
        let waited = |at: Instant| now.saturating_duration_since(at) >= SEARCH_AGAIN_AFTER;
        self.failed.is_some_and(waited) || !self.answered && self.asked.is_some_and(waited)
    }

    /// The network was asked at `now`, or could not be (`started` false): no search runs then.
    fn asked(&mut self, started: bool, now: Instant) {
        self.asked = started.then_some(now);
        self.failed = (!started).then_some(now);
    }
}

pub struct Hosts {
    libraries: Mutex<HashMap<String, nightjar_core::hosts::library::Library>>,
    manager: HostManager,
    events: Sender<Event>,
    search: Search,
    adding: Arc<Mutex<HashSet<EndpointSlot>>>,
    /// The PCs being read again on a worker, and whether another read was asked for meanwhile.
    refreshing: Arc<Mutex<HashMap<String, bool>>>,
    /// The pairing the player waits for; Cancel ends it.
    pub pairing: Attempts,
    covers: Sender<CoverJob>,
}

/// What a host's native API said (Rubylight and hosts like it): read on a worker, put into the
/// interface's model as the desktop does (`desktop/src/hosts/native.rs`, `events.rs`).
pub struct NativeRead {
    pub capabilities: nightjar_core::http::NativeCapabilities,
    pub library: Option<nightjar_core::http::NativeLibrary>,
    pub session: Result<rubylight_native_api::session::Session, String>,
    pub update: Option<nightjar_core::http::HostUpdate>,
    pub pairing_requests: Vec<nightjar_core::http::PairingRequest>,
}

/// What a picture is for: a cover, a stage's wide art, or the small copy of that in a wide card.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Cover,
    Wide,
    Card,
}

/// One cover, or a game's wide art, the interface asked for.
struct CoverJob {
    /// The interface's frame that asked.
    frame: u64,
    uuid: String,
    app_id: i32,
    version: String,
    wide: bool,
    /// Only the small copy of the wide art that a card shows.
    card: bool,
    /// An entry of the PC that is no game (`nightjar_policy::game_info::names::is_no_game`).
    no_game: bool,
    client: Result<HostClient, String>,
}

mod pictures;

impl CoverJob {
    /// The name of its file in its PC's folder.
    fn file_name(&self) -> String {
        let prefix = self.prefix();
        let mark = if self.no_game && !self.wide {
            NO_GAME_MARK
        } else {
            ""
        };
        let extension = if self.card { "jpg" } else { "png" };
        format!("{prefix}{}{mark}.{extension}", safe_name(&self.version))
    }
}

/// The saved PCs, without those only ever discovered that are long gone.
fn open_list(dir: &Path) -> std::io::Result<HostManager> {
    // A list that can't be written stays as it is.
    let _ = HostManager::drop_stale_discoveries(dir, &[]);
    HostManager::open(dir, None)
}

// Explicit polls bypass the host manager's pause, even on a worker that was already running.
fn refresh_if_visible(manager: &HostManager, uuid: &str) {
    if !crate::app::in_background() {
        manager.poll_host(uuid, true);
    }
}

impl Hosts {
    pub fn open(events: Sender<Event>) -> Result<Self, String> {
        let dir = crate::paths::data_dir();
        let manager = open_list(&dir).map_err(|e| e.to_string())?;
        manager.pool().set_device_name(crate::DEVICE_NAME);
        let tx = events.clone();
        manager.set_listener(Some(Arc::new(move |_snapshot: &HostSnapshot| {
            send_event(&tx, Event::HostsChanged);
        })));
        // Each poll is a fresh TLS handshake on a weak TV CPU: stretch the steady-state
        // cadence, and pause polling entirely while streaming (see `App::sync_host_polling`).
        manager.set_poll_cadence(5_000, 12_000);
        manager.start_polling();
        let covers = start_cover_worker(events.clone());
        let mut hosts = Self {
            manager,
            events,
            libraries: Default::default(),
            search: Search::default(),
            adding: Arc::new(Mutex::new(HashSet::new())),
            refreshing: Arc::new(Mutex::new(HashMap::new())),
            pairing: Attempts::default(),
            covers,
        };
        hosts.search_again();
        Ok(hosts)
    }

    /// A client for one request to `uuid`, pinned to its certificate once paired.
    pub fn client(&self, uuid: &str) -> Result<HostClient, String> {
        self.selected_client(uuid).map(|selected| selected.client)
    }

    pub fn selected_client(&self, uuid: &str) -> Result<SelectedClient, String> {
        let reach = self
            .manager
            .get_snapshot(uuid)
            .ok_or(tr("This PC is no longer in your list."))?;
        Ok(SelectedClient {
            client: request_client(&self.manager, &reach)?,
            server_id: reach.entry.server_id().to_owned(),
        })
    }

    pub fn endpoint(&self, uuid: &str) -> Option<EndpointSlot> {
        self.manager
            .get_snapshot(uuid)
            .map(|s| s.request_endpoint())
    }

    /// Parks or resumes the background serverinfo polls. Paused while a stream is
    /// connecting or running; resuming forces one immediate pass per PC.
    pub fn set_polling_paused(&self, paused: bool) {
        self.manager.set_polling_paused(paused);
    }

    /// Reads a PC again on a worker: one that is off waits out its connection timeouts there,
    /// not on the interface, which reads every PC when the app comes back to the foreground. A
    /// read asked for while one runs follows it once.
    pub fn refresh(&self, uuid: &str) {
        if crate::app::in_background() {
            return;
        }
        {
            let mut busy = self.refreshing.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(again) = busy.get_mut(uuid) {
                *again = true;
                return;
            }
            busy.insert(uuid.to_owned(), false);
        }
        let manager = self.manager.clone();
        let refreshing = Arc::clone(&self.refreshing);
        let uuid = uuid.to_owned();
        std::thread::spawn(move || {
            loop {
                refresh_if_visible(&manager, &uuid);
                let mut busy = refreshing.lock().unwrap_or_else(|e| e.into_inner());
                if busy.get(&uuid) == Some(&true) {
                    busy.insert(uuid.clone(), false);
                    continue;
                }
                busy.remove(&uuid);
                break;
            }
        });
    }

    /// The mDNS daemon keeps browsing even when the main loop stops asking.
    pub fn pause_search(&mut self, paused: bool) {
        if paused {
            self.search.stop();
        } else {
            self.ask_network();
        }
    }

    /// Whether the network is being searched for PCs.
    pub fn searching(&self) -> bool {
        self.search.asked.is_some()
    }

    /// Looks for PCs on the network from the start: also when a search runs that found nothing, or
    /// none could start (the network was not up yet). True when it runs now.
    pub fn search_again(&mut self) -> bool {
        self.search.answered = false;
        self.removed().clear();
        self.ask_network()
    }

    /// While no PC is known (`empty`), asks the network again every [`SEARCH_AGAIN_AFTER`].
    pub fn keep_searching(&mut self, empty: bool, now: Instant) {
        if self.search.due(empty, now) {
            self.ask_network();
        }
    }

    fn removed(&self) -> std::sync::MutexGuard<'_, HashSet<EndpointSlot>> {
        let removed = self.search.removed.lock();
        removed.unwrap_or_else(|p| p.into_inner())
    }

    fn ask_network(&mut self) -> bool {
        let started = self.browse().is_some();
        self.search.asked(started, Instant::now());
        started
    }

    /// Asks the network for its PCs now. A browse for the same service takes the place of the one
    /// before it in the daemon, whose thread then ends, and starts over at one query a second.
    fn browse(&mut self) -> Option<()> {
        let daemon = match self.search.daemon.take() {
            Some(daemon) => daemon,
            None => mdns_sd::ServiceDaemon::new()
                .map_err(|e| logf!("mdns: {e}"))
                .ok()?,
        };
        let receiver = match daemon.browse(MDNS_SERVICE) {
            Ok(receiver) => receiver,
            Err(e) => {
                logf!("mdns browse: {e}");
                // The next search starts with a daemon of its own.
                let _ = daemon.shutdown();
                return None;
            }
        };
        self.search.daemon = Some(daemon);
        let manager = self.manager.clone();
        let adding = self.adding.clone();
        let removed = self.search.removed.clone();
        let events = self.events.clone();
        std::thread::Builder::new()
            .name("mdns".into())
            .spawn(move || {
                while let Ok(event) = receiver.recv() {
                    if crate::app::in_background() {
                        break;
                    }
                    let mdns_sd::ServiceEvent::ServiceResolved(service) = event else {
                        continue;
                    };
                    let addresses = nightjar_policy::hosts::announced_addresses(
                        service.addresses.iter().map(ToString::to_string),
                    );
                    let port = service.port;
                    if removed
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .iter()
                        .any(|at| at.port == port && addresses.contains(&at.address))
                    {
                        continue;
                    }
                    discover_in_background(&manager, &adding, &events, addresses, port);
                }
            })
            .map(drop)
            .ok()
    }

    /// Adds a PC by the address the person typed.
    pub fn add_manual(&self, address: String) {
        let no_port = names_no_port(&address);
        let (address, port) = split_port(&address);
        add_in_background(
            &self.manager,
            &self.adding,
            &self.events,
            address,
            port,
            no_port,
        );
    }

    /// Opens a v2 or legacy v1 invite link on a worker thread and saves the paired PC.
    pub fn redeem_invite(&self, link: rubylight_protocol::invite_uri::ParsedInvite) {
        if self
            .manager
            .invite_claims_known_pc(link.unique_id(), link.cert_sha256())
        {
            send_event(
                &self.events,
                Event::Invited {
                    result: Err(tr(words::INVITE_KNOWN_PC).to_owned()),
                },
            );
            return;
        }
        let manager = self.manager.clone();
        let events = self.events.clone();
        let identity = manager.pool().identity();
        let dev_name = manager.pool().device_name();
        let mut extra_lan = Vec::new();
        let mut direct = Vec::new();
        if let Some(snap) = manager.get_snapshot(link.unique_id()) {
            let port = snap.entry.shared.http_port;
            for raw in [
                snap.entry
                    .local_endpoint
                    .as_ref()
                    .map(|e| e.address.as_str()),
                snap.entry
                    .manual_endpoint
                    .as_ref()
                    .map(|e| e.address.as_str()),
                Some(snap.entry.shared.address.as_str()),
            ]
            .into_iter()
            .flatten()
            {
                if let Ok(ip) = raw.parse::<std::net::IpAddr>() {
                    if !extra_lan.contains(&ip) {
                        extra_lan.push(ip);
                    }
                    let sock = std::net::SocketAddr::new(
                        ip,
                        if port == 0 { DEFAULT_HTTP_PORT } else { port },
                    );
                    if !direct.contains(&sock) {
                        direct.push(sock);
                    }
                }
            }
        }
        std::thread::Builder::new()
            .name("invite".into())
            .spawn(move || {
                let now = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs());
                let code_tx = events.clone();
                let redeemed = nightjar_core::invite::redeem_pending_with_code(
                    &link,
                    &extra_lan,
                    &direct,
                    identity,
                    &dev_name,
                    now,
                    move |code| {
                        send_event(&code_tx, Event::InviteCode(code.to_owned()));
                    },
                );
                let result = redeemed.and_then(|r| {
                    let mut entry = HostEntry::default();
                    entry.shared.unique_id = r.unique_id.clone();
                    entry.shared.name = r.name.clone();
                    entry.shared.address = r.address.ip().to_string();
                    entry.shared.http_port = r.address.port();
                    entry.shared.https_port = r.https_port;
                    entry.shared.server_certificate = Some(r.server_certificate_pem.clone());
                    let slot = EndpointSlot {
                        address: r.address.ip().to_string(),
                        port: r.address.port(),
                    };
                    if !nightjar_policy::hosts::is_tunnel_address(&slot.address) {
                        entry.manual_endpoint = Some(slot.clone());
                    }
                    if r.path == nightjar_core::internet::InternetPath::Lan {
                        entry.local_endpoint = Some(slot);
                    }
                    match manager.add_invited_computer(entry, &r.reply) {
                        Ok(true) => Ok((r.unique_id, r.name)),
                        Ok(false) => Err(tr(words::INVITE_KNOWN_PC).to_owned()),
                        Err(e) => Err(e.to_string()),
                    }
                });
                send_event(&events, Event::Invited { result });
            })
            .ok();
    }

    pub fn remove(&self, uuid: &str) {
        if let Some(pc) = self.manager.get_snapshot(uuid) {
            let mut removed = self.removed();
            removed.insert(pc.request_endpoint());
            removed.extend(pc.entry.local_endpoint);
            removed.extend(pc.entry.ipv6_endpoint);
        }
        if let Err(e) = self.manager.remove_computer(uuid) {
            save_failed(&self.events, "the removed PC", e);
        }
        send_event(&self.events, Event::HostsChanged);
    }

    /// Pairs with a PIN the person types into the PC (Sunshine's PIN page), or with the one-time PIN
    /// and passphrase the PC's web page made. Ends the pairing before.
    pub fn pair(&self, uuid: &str, secret: PairSecret) {
        self.begin_pairing(uuid, secret, false);
    }

    /// [`Self::pair`] with a PC that has a new certificate ([`Self::pair_again`] found it): it is
    /// asked without the saved one, which stays until the PIN was right.
    pub fn pair_renewed(&self, uuid: &str, secret: PairSecret) {
        self.begin_pairing(uuid, secret, true);
    }

    fn begin_pairing(&self, uuid: &str, secret: PairSecret, renewed: bool) {
        let manager = self.manager.clone();
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let reach = manager.get_snapshot(&uuid);
        let pairing = self.pairing.clone();
        let attempt = pairing.begin();
        std::thread::spawn(move || {
            let result = reach
                .ok_or_else(|| tr("This PC is no longer in your list.").to_owned())
                .and_then(|reach| {
                    let asked = if renewed {
                        without_pin(&reach)
                    } else {
                        reach.clone()
                    };
                    pair_selected(&manager, &pairing, attempt, (&reach, &asked), |client| {
                        execute_pair_for_entry(client, &secret, &asked.entry, false)
                            .map_err(|kind| pair_failure(kind, client.take_pairing_refusal()))
                    })
                });
            match &result {
                Ok(()) => refresh_if_visible(&manager, &uuid),
                Err(e) => logf!("pairing failed: {e}"),
            }
            send_event(
                &events,
                Event::Paired {
                    uuid,
                    attempt,
                    result,
                },
            );
        });
    }

    /// Asks who answers at the PC's address now that its certificate does not match any more: the PC
    /// itself is paired again (`Event::PairAgain`), another one is added beside it.
    pub fn pair_again(&self, uuid: &str) {
        let Some(pc) = self.manager.get_snapshot(uuid) else {
            return;
        };
        let manager = self.manager.clone();
        let adding = self.adding.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let answer = request_client(&manager, &without_pin(&pc))
                .and_then(|client| client.server_info_http(true).map_err(|e| request_text(&e)));
            match answer {
                Ok(info) if info.unique_id == pc.entry.server_id() => {
                    let uuid = pc.entry.shared.unique_id;
                    send_event(&events, Event::PairAgain { uuid });
                }
                Ok(_) => {
                    let EndpointSlot { address, port } = pc.request_endpoint();
                    add_in_background(&manager, &adding, &events, address, port, false);
                }
                Err(text) => {
                    send_event(&events, Event::Toast(text));
                }
            }
        });
    }

    pub fn close_library(&self, uuid: &str) {
        self.libraries.lock().unwrap().remove(uuid);
    }

    pub fn load_apps(&self, uuid: &str) {
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let read = self
            .libraries
            .lock()
            .unwrap()
            .entry(uuid.clone())
            .or_default()
            .begin();
        let manager = self.manager.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<(Vec<App>, Box<ServerInfo>), String> {
                let reply = manager
                    .load_library(&uuid, &read, true)
                    .map_err(|e| request_text(&e))?;
                let info = reply
                    .info
                    .ok_or_else(|| request_text(&HttpError::NotPaired))?;
                let mut apps = nightjar_core::http::parse_app_list(&reply.xml, &info.capabilities)
                    .map_err(|e| request_text(&e))?;
                apps.retain(|a| a.id > 0 || !a.uuid.is_empty());
                Ok((apps, Box::new(info)))
            })();
            if !read.cancel.is_cancelled() {
                send_event(
                    &events,
                    Event::Apps {
                        uuid,
                        result,
                        cancel: read.cancel,
                    },
                );
            }
        });
    }

    /// Asks for one game's cover in the interface's frame number `frame`; it arrives as `Event::Cover`, `Event::CoverMissing`, or
    /// `Event::CoverFailed`. `no_game` says that the entry is the PC's desktop or the like.
    pub fn load_cover(&self, frame: u64, uuid: &str, app_id: i32, version: &str, no_game: bool) {
        self.load_picture(frame, uuid, app_id, version, Shape::Cover, no_game);
    }

    /// As [`Self::load_cover`] for one game's wide art; it arrives as `Event::WideArt` or `Event::WideArtFailed`.
    pub fn load_wide_art(&self, frame: u64, uuid: &str, app_id: i32, version: &str) {
        self.load_picture(frame, uuid, app_id, version, Shape::Wide, false);
    }

    /// As [`Self::load_wide_art`] for the small copy of it in a wide card.
    pub fn load_card_art(&self, frame: u64, uuid: &str, app_id: i32, version: &str) {
        self.load_picture(frame, uuid, app_id, version, Shape::Card, false);
    }

    fn load_picture(
        &self,
        frame: u64,
        uuid: &str,
        app_id: i32,
        version: &str,
        shape: Shape,
        no_game: bool,
    ) {
        let _ = self.covers.send(CoverJob {
            frame,
            uuid: uuid.to_owned(),
            app_id,
            version: version.to_owned(),
            wide: shape != Shape::Cover,
            card: shape == Shape::Card,
            no_game,
            client: self.client(uuid),
        });
    }

    /// Reads `uuid`'s native API on a worker; the answer arrives as `Event::Native`.
    pub fn load_native(&self, uuid: &str) {
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let client = self
            .manager
            .get_snapshot(&uuid)
            .ok_or_else(|| tr("This PC is no longer in your list.").to_owned())
            .and_then(|reach| lent_client(&self.manager, &reach));
        std::thread::Builder::new()
            .name("native".into())
            .spawn(move || {
                let result = (|| -> Result<Box<NativeRead>, String> {
                    let client = client?;
                    let capabilities = client
                        .native_capabilities_with_files()
                        .map_err(|e| e.to_string())?;
                    let library = client
                        .library()
                        .map_err(|e| logf!("native library of {uuid} not read: {e}"))
                        .ok();
                    let update = capabilities
                        .capabilities
                        .features
                        .iter()
                        .any(|f| f == nightjar_core::http::FEATURE_UPDATE)
                        .then(|| client.host_update().ok())
                        .flatten();
                    let pairing_requests = if capabilities.may_approve_pairing() {
                        client
                            .pairing_requests()
                            .map(|r| r.requests)
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    let session = client.session().map_err(|e| e.to_string());
                    Ok(Box::new(NativeRead {
                        capabilities,
                        library,
                        session,
                        update,
                        pairing_requests,
                    }))
                })();
                if let Err(e) = &result {
                    logf!("native API of {uuid} not read: {e}");
                }
                send_event(&events, Event::Native { uuid, result });
            })
            .ok();
    }

    /// The engine's view of every PC, for the interface's model.
    pub fn snapshots(&self) -> Vec<HostSnapshot> {
        self.manager.snapshots()
    }

    /// Runs `save`, the interface's change to `hosts.json` (per-PC settings), and takes it in. No
    /// poll writes the file in between.
    pub fn save_and_reload(
        &self,
        save: impl FnOnce() -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        self.manager.save_and_reload(save)
    }

    /// Keeps the interface's change for this run when it could not be saved: the next poll would
    /// bring back what the engine knew before.
    pub fn keep_unsaved(&self, records: &[HostRecord]) {
        for pc in records {
            self.manager
                .keep_unsaved(&pc.unique_id, &pc.quit_on_leave, &pc.own_wake_macs);
        }
    }

    pub fn rename(&self, uuid: &str, alias: &str) {
        let alias = alias.trim();
        if let Err(e) = self
            .manager
            .rename_computer(uuid, (!alias.is_empty()).then_some(alias))
        {
            not_changed(&self.events, NAME_KEPT, &e);
        }
        send_event(&self.events, Event::HostsChanged);
    }

    /// Keeps to one of the PC's addresses, or with `None` to whichever answers. The host manager
    /// keeps the choice: `hosts.json` alone would lose it at the next poll.
    pub fn pin_address(&self, uuid: &str, address: Option<&str>) {
        let Some(pc) = self.manager.get_snapshot(uuid) else {
            return;
        };
        let endpoint = address.and_then(|address| pinned_slot(&pc.entry, address));
        match self.manager.pin_address(uuid, endpoint) {
            Ok(true) => self.refresh(uuid),
            Ok(false) => {
                let text = tr("Another PC uses this address now, so it was not chosen.");
                send_event(&self.events, Event::Toast(text.into()));
            }
            Err(e) => not_changed(&self.events, ADDRESS_KEPT, &e),
        }
        send_event(&self.events, Event::HostsChanged);
    }

    /// Unpairs on the PC where it answers, and forgets its certificate here either way. Says so
    /// when the PC could not be told.
    pub fn unpair(&self, uuid: &str) {
        let manager = self.manager.clone();
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let client = self.client(&uuid);
        std::thread::spawn(move || {
            let told = client.is_ok_and(|client| {
                match nightjar_core::hosts::pairing::execute_unpair_verified(&client) {
                    Ok(()) | Err(UnpairFailureKind::NotPaired) => true,
                    Err(e) => {
                        logf!("unpair {uuid}: {e:?}");
                        false
                    }
                }
            });
            if !told {
                send_event(&events, Event::Toast(tr(words::UNPAIR_HERE_ONLY).into()));
            }
            if let Err(e) = manager.forget_certificate(&uuid) {
                save_failed(&events, "the unpaired PC", e);
            }
            refresh_if_visible(&manager, &uuid);
            send_event(&events, Event::HostsChanged);
        });
    }

    /// Closing from the PC list must also finish before a reconnect starts.
    pub fn quit_app(&self, uuid: &str, shown: &ServerInfo) {
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let target = shown.capabilities.confirmed_quit(shown.current_game as u32);
        let client = self.client(&uuid);
        crate::stream::spawn_host_teardown(move || {
            let result = target
                .map_err(|e| request_text(&e))
                .and_then(|game| crate::quit::quit_app(client?, game));
            send_event(&events, Event::Quit { uuid, result });
        });
    }

    /// Asks the game's store on the PC to update it. No stream starts.
    pub fn update_game(&self, uuid: &str, install_id: String, store: String, title: String) {
        let events = self.events.clone();
        let uuid = uuid.to_owned();
        let client = self.client(&uuid);
        std::thread::spawn(move || {
            let result = client
                .and_then(|client| client.update_game(&install_id).map_err(|e| e.to_string()))
                .map(|reply| reply.asked);
            send_event(
                &events,
                Event::GameUpdate {
                    uuid,
                    store,
                    title,
                    result,
                },
            );
        });
    }

    /// Sends the PC's wake packets on a worker, for wake `run` of the interface's PC `host`.
    pub fn wake(&self, uuid: &str, host: u64, run: u64) {
        let Some(s) = self.manager.get_snapshot(uuid) else {
            return;
        };
        let shared = s.entry.shared.clone();
        let events = self.events.clone();
        std::thread::spawn(move || {
            let endpoints = vec![(shared.address.clone(), shared.http_port)];
            let target = nightjar_core::wol::WakeHost {
                mac: shared.mac.as_deref(),
                endpoints: &endpoints,
                wake_macs: &shared.wake_macs,
                wake_broadcasts: &shared.wake_broadcasts,
                own_wake_macs: &shared.own_wake_macs,
                fallback_http_port: DEFAULT_HTTP_PORT,
            };
            let links = nightjar_core::wol::Links {
                broadcasts: local_broadcasts(),
                ..Default::default()
            };
            let result = nightjar_core::wol::plan(&target, &links)
                .and_then(|plan| nightjar_core::wol::send_udp(&plan));
            send_event(&events, Event::Woke { host, run, result });
        });
    }

    pub fn shutdown(&self) {
        self.manager.shutdown();
    }
}

/// `address` with the port the PC answers on there.
fn pinned_slot(entry: &HostEntry, address: &str) -> Option<EndpointSlot> {
    let slots = entry.slots();
    [slots.local, slots.manual, slots.remote, slots.ipv6]
        .into_iter()
        .flatten()
        .find(|slot| slot.address == address)
        .or_else(|| {
            let port = match entry.shared.http_port {
                0 => DEFAULT_HTTP_PORT,
                port => port,
            };
            EndpointSlot::new(address, port)
        })
}

/// The host manager takes a new name or address only once it is saved, so the old one stays.
const NAME_KEPT: &str =
    en("The PC’s name was not changed: it could not be saved. The storage may be full.");
const ADDRESS_KEPT: &str =
    en("The PC’s address was not changed: it could not be saved. The storage may be full.");

/// Says every time that a change was not made; [`save_failed`] is for ones that apply unsaved.
fn not_changed(events: &Sender<Event>, text: &'static str, error: &std::io::Error) {
    logf!("{text} {error}");
    send_event(events, Event::Toast(tr(text).into()));
}

fn save_failed(events: &Sender<Event>, what: &'static str, error: std::io::Error) {
    send_event(events, Event::SaveFailed { what, error });
}

/// Which of the endpoints a PC announced are asked, in this order. `known`: where the PCs of the
/// list are, and whether they answer there. None while one is online at any of them; one that a PC
/// has now is asked by its polls.
fn endpoints_to_ask(
    known: &[(EndpointSlot, bool)],
    announced: Vec<EndpointSlot>,
) -> Vec<EndpointSlot> {
    if known
        .iter()
        .any(|(at, online)| *online && announced.contains(at))
    {
        return Vec::new();
    }
    announced
        .into_iter()
        .filter(|slot| !known.iter().any(|(at, _)| at == slot))
        .collect()
}

/// Adds a PC that announced itself, at the first of its addresses that answers: a network adapter
/// this TV can't reach must not hide the PC.
fn discover_in_background(
    manager: &HostManager,
    adding: &Arc<Mutex<HashSet<EndpointSlot>>>,
    events: &Sender<Event>,
    addresses: Vec<String>,
    port: u16,
) {
    let port = if port == 0 { DEFAULT_HTTP_PORT } else { port };
    let known: Vec<_> = manager
        .snapshots()
        .iter()
        .map(|pc| (pc.request_endpoint(), pc.state == HostReachState::Online))
        .collect();
    let announced = addresses
        .into_iter()
        .map(|address| EndpointSlot { address, port })
        .collect();
    let asked: Vec<EndpointSlot> = endpoints_to_ask(&known, announced)
        .into_iter()
        .filter_map(|at| reserve_add(adding, at.address, at.port))
        .collect();
    if asked.is_empty() {
        return;
    }
    let manager = manager.clone();
    let adding = adding.clone();
    let events = events.clone();
    std::thread::spawn(move || {
        let found = asked.iter().any(|at| {
            let mut entry = HostEntry::default();
            entry.shared.address = at.address.clone();
            entry.shared.http_port = at.port;
            let found = !crate::app::in_background() && manager.discover_computer(entry).is_some();
            logf!(
                "found {}: {}",
                at.address,
                if found { "answers" } else { "no answer" }
            );
            found
        });
        let mut adding = adding.lock().unwrap_or_else(|p| p.into_inner());
        adding.retain(|at| !asked.contains(at));
        drop(adding);
        if found {
            send_event(&events, Event::HostsChanged);
        }
    });
}

/// The endpoint to ask, unless it is being asked already.
fn reserve_add(
    adding: &Mutex<HashSet<EndpointSlot>>,
    address: String,
    port: u16,
) -> Option<EndpointSlot> {
    let endpoint = EndpointSlot {
        address,
        port: if port == 0 { DEFAULT_HTTP_PORT } else { port },
    };
    adding
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(endpoint.clone())
        .then_some(endpoint)
}

/// A typed address that a saved PC cannot be matched with still answered.
fn add_failure_text(why: LinkAddOutcome) -> String {
    match why {
        LinkAddOutcome::CertificateMismatch => tr(words::ANOTHER_PC_ANSWERS).to_owned(),
        LinkAddOutcome::Added | LinkAddOutcome::Unreachable => {
            failure_text::no_pc_there_text().to_owned()
        }
    }
}

fn add_in_background(
    manager: &HostManager,
    adding: &Arc<Mutex<HashSet<EndpointSlot>>>,
    events: &Sender<Event>,
    address: String,
    port: u16,
    no_port: bool,
) {
    let Some(endpoint) = reserve_add(adding, address, port) else {
        return;
    };
    let manager = manager.clone();
    let adding = adding.clone();
    let events = events.clone();
    std::thread::spawn(move || {
        let mut entry = HostEntry::default();
        let address = &endpoint.address;
        entry.shared.address = address.clone();
        entry.shared.http_port = endpoint.port;
        entry.shared.manual = true;
        let added = if no_port {
            manager.add_typed_computer_beside(entry)
        } else {
            manager.add_typed_computer(entry)
        };
        adding
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&endpoint);
        logf!(
            "add {address}: {}",
            match &added {
                Ok(_) => "found",
                Err(LinkAddOutcome::CertificateMismatch) => "answers as another PC",
                Err(_) => "no answer",
            }
        );
        let result = added
            .map(|s| AddedPc {
                uuid: s.entry.shared.unique_id,
                name: s.entry.shared.name,
            })
            .map_err(add_failure_text);
        let address = typed_address(&endpoint);
        send_event(&events, Event::Added { address, result });
        send_event(&events, Event::HostsChanged);
    });
}

/// The picture to fetch next: with nothing waiting it waits for one, and takes up all that were asked
/// for meanwhile. None when the interface is gone.
fn next_cover(asked: &Receiver<CoverJob>, waiting: &mut CoverQueue<CoverJob>) -> Option<CoverJob> {
    if waiting.is_empty() {
        let job = asked.recv().ok()?;
        waiting.push(job.frame, job);
    }
    for job in asked.try_iter() {
        waiting.push(job.frame, job);
    }
    waiting.pop()
}

/// One thread fetches covers and wide art, the ones asked for last first ([`CoverQueue`]), from the
/// cache in the data folder or the PC. A picture is cached shrunk under its art version, and a PC's
/// placeholder as an empty file.
fn start_cover_worker(events: Sender<Event>) -> Sender<CoverJob> {
    let (tx, rx) = std::sync::mpsc::channel::<CoverJob>();
    let root = crate::paths::data_dir().join("covers");
    let _ = std::thread::Builder::new()
        .name("covers".into())
        .spawn(move || {
            let mut disk = pictures::Disk::open(root);
            let mut pictures = pictures::Pictures::default();
            let mut waiting = CoverQueue::default();
            while let Some(job) = next_cover(&rx, &mut waiting) {
                use pictures::Picture as CoverOutcome;
                let cover = pictures.load(&mut disk, &job);
                let colour = |cover: &image::RgbaImage| {
                    let size = [cover.width() as usize, cover.height() as usize];
                    egui::ColorImage::from_rgba_unmultiplied(size, cover.as_raw())
                };
                let event = match cover {
                    CoverOutcome::Transient if job.wide => Event::WideArtFailed {
                        uuid: job.uuid,
                        app_id: job.app_id,
                        version: job.version,
                        card: job.card,
                    },
                    outcome if job.card => Event::CardArt {
                        uuid: job.uuid,
                        app_id: job.app_id,
                        version: job.version,
                        image: match outcome {
                            CoverOutcome::Ready(art) => Some(colour(&art)),
                            _ => None,
                        },
                    },
                    outcome if job.wide => {
                        let art = match outcome {
                            CoverOutcome::Ready(art) => {
                                let image = colour(&art);
                                let prepared =
                                    nightjar_desktop_ui::ambient::PreparedCover::from_wide(&image);
                                Some((image, prepared))
                            }
                            _ => None,
                        };
                        Event::WideArt {
                            uuid: job.uuid,
                            app_id: job.app_id,
                            version: job.version,
                            art,
                        }
                    }
                    CoverOutcome::Ready(cover) => {
                        let image = colour(&cover);
                        let prepared =
                            nightjar_desktop_ui::ambient::PreparedCover::from_cover(&image);
                        Event::Cover {
                            uuid: job.uuid,
                            app_id: job.app_id,
                            version: job.version,
                            image,
                            prepared,
                        }
                    }
                    CoverOutcome::Missing => Event::CoverMissing {
                        uuid: job.uuid,
                        app_id: job.app_id,
                        version: job.version,
                    },
                    CoverOutcome::Transient => Event::CoverFailed {
                        uuid: job.uuid,
                        app_id: job.app_id,
                        version: job.version,
                    },
                };
                if !send_event(&events, event) {
                    return;
                }
            }
        });
    tx
}

/// What sets the files of wide art apart from those of covers, which start with the app's number.
const WIDE_PREFIX: &str = "w";

/// What the files of an app's cover, or of its wide art, start with.
fn picture_prefix(app_id: i32, wide: bool) -> String {
    let kind = if wide { WIDE_PREFIX } else { "" };
    format!("{kind}{app_id}-")
}

/// Removes stale cached `{prefix}*.png` files in `dir` other than `keep`, returning the total bytes
/// removed.
fn remove_stale_cover_versions(dir: &Path, prefix: &str, keep: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut freed = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with(prefix) && (name.ends_with(".png") || name.ends_with(".jpg")) {
            let size = entry.metadata().map_or(0, |m| m.len());
            if std::fs::remove_file(&path).is_ok() {
                freed = freed.saturating_add(size);
            }
        }
    }
    freed
}

/// Prunes cached pictures under `root` until total disk usage fits within `budget` bytes, returning the
/// remaining bytes on disk: wide art first, then covers, each oldest mtime first.
fn prune_cover_disk_cache(root: &Path, budget: u64) -> u64 {
    let Ok(hosts) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut files: Vec<(bool, SystemTime, u64, std::path::PathBuf)> = Vec::new();
    let mut total: u64 = 0;
    let mut collect_file = |path: std::path::PathBuf, meta: std::fs::Metadata| {
        if meta.is_file() {
            let size = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total = total.saturating_add(size);
            let cover = !path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(WIDE_PREFIX));
            files.push((cover, modified, size, path));
        }
    };
    for entry in hosts.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(inner) = std::fs::read_dir(&path) {
                for item in inner.flatten() {
                    if let Ok(m) = item.metadata() {
                        collect_file(item.path(), m);
                    }
                }
            }
        } else {
            collect_file(path, meta);
        }
    }
    if total <= budget {
        return total;
    }
    files.sort_unstable();
    for (.., size, path) in files {
        if total <= budget {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(size);
        }
    }
    total
}

/// The part of wide art that a wide card shows, at a little over the size it has there.
fn card_sized(art: &image::RgbaImage) -> image::RgbaImage {
    const MOST: (u32, u32) = (480, 270);
    let [left, top, wide, high] =
        nightjar_desktop_ui::hosts_model::card_part([art.width(), art.height()]);
    let part = image::imageops::crop_imm(art, left, top, wide, high).to_image();
    if wide <= MOST.0 {
        return part;
    }
    image::imageops::thumbnail(&part, MOST.0, MOST.1)
}

/// A picture from the PC (PNG or JPEG) at a little over the size it is drawn, `most` wide and high. One that
/// is smaller stays as it is.
fn thumbnail(bytes: &[u8], most: (u32, u32)) -> Option<image::RgbaImage> {
    thumbnail_within(bytes, most, COVER_DECODE_BYTES)
}

fn thumbnail_within(
    bytes: &[u8],
    (width, height): (u32, u32),
    memory: u64,
) -> Option<image::RgbaImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(memory);
    limits.max_image_width = Some(COVER_MOST_SIDE);
    limits.max_image_height = Some(COVER_MOST_SIDE);
    reader.limits(limits);
    let picture = reader
        .decode()
        .map_err(|e| logf!("a cover could not be decoded: {e}"))
        .ok()?;
    if picture.width() <= width && picture.height() <= height {
        return Some(picture.to_rgba8());
    }
    Some(picture.thumbnail(width, height).to_rgba8())
}

/// A file name from a PC's id or an art version.
fn safe_name(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Whether a typed address leaves the port open.
fn names_no_port(text: &str) -> bool {
    let typed = text.trim();
    split_port(typed).0 == typed && !typed.contains("]:")
}

/// "192.168.1.5:48989" → (address, port); IPv6 literals keep their colons.
fn split_port(text: &str) -> (String, u16) {
    let text = text.trim();
    if text.matches(':').count() == 1
        && let Some((host, port)) = text.rsplit_once(':')
        && let Ok(port) = port.parse()
    {
        return (host.to_owned(), port);
    }
    (text.to_owned(), DEFAULT_HTTP_PORT)
}

/// The address as it was typed, for the field it goes back to.
fn typed_address(endpoint: &EndpointSlot) -> String {
    if endpoint.port == DEFAULT_HTTP_PORT {
        endpoint.address.clone()
    } else {
        format!("{}:{}", endpoint.address, endpoint.port)
    }
}

/// The PC as if it was never paired, to ask one that has a new certificate.
fn without_pin(pc: &HostSnapshot) -> HostSnapshot {
    let mut pc = pc.clone();
    pc.entry.shared.server_certificate = None;
    pc
}

/// Runs `handshake` with the PC `asked` and saves the certificate it proved for `selected`, unless
/// `attempt` was cancelled before. Both are one PC, `asked` without its pin if that changed.
fn pair_selected(
    manager: &HostManager,
    pairing: &Attempts,
    attempt: u64,
    (selected, asked): (&HostSnapshot, &HostSnapshot),
    handshake: impl FnOnce(&HostClient) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    // Nobody reads this one: the answer of a cancelled attempt is dropped.
    let cancelled = || "Cancelled.".to_owned();
    let client = request_client(manager, asked)?;
    if !pairing.asks_with(attempt, client.canceller()) {
        return Err(cancelled());
    }
    let der = handshake(&client)?;
    pairing
        .save(attempt, || manager.save_pairing(selected, &der))
        .ok_or_else(cancelled)?
        .map_err(|e| e.to_string())
}

/// Why the pairing failed, with the PC's own `said` reason where it gives a better one.
fn pair_failure(kind: PairFailureKind, said: Option<String>) -> String {
    words::pair_failure_text(pair_failure_advice(kind), kind, said)
}

/// The desktop's words for a failed pairing. The TV shows a PIN and never reads a link, so a PC
/// with another certificate is one that failed its identity check.
fn pair_failure_advice(kind: PairFailureKind) -> &'static str {
    tr(match kind {
        PairFailureKind::PinWrong | PairFailureKind::LinkPinWrong => words::PAIR_PIN_WRONG,
        PairFailureKind::OneTimePinWrong => words::PAIR_OTP_PIN_WRONG,
        PairFailureKind::AlreadyInProgress => words::PAIR_IN_PROGRESS,
        PairFailureKind::InGame => words::PAIR_IN_GAME,
        PairFailureKind::Network => words::PAIR_NETWORK,
        PairFailureKind::OlderWay => words::PAIR_OLDER_WAY,
        PairFailureKind::ServerUnverified | PairFailureKind::LinkCertMismatch => {
            words::PAIR_UNVERIFIED
        }
        PairFailureKind::Declined | PairFailureKind::Refused | PairFailureKind::Failed => {
            words::PAIR_DECLINED
        }
    })
}

/// Each IPv4 adapter's broadcast address, for Wake-on-LAN.
fn local_broadcasts() -> std::collections::BTreeSet<Ipv4Addr> {
    let mut out = std::collections::BTreeSet::new();
    // SAFETY: getifaddrs fills a list freed with freeifaddrs; each entry is read before that.
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut at = list;
        while !at.is_null() {
            let ifa = &*at;
            if !ifa.ifa_addr.is_null()
                && i32::from((*ifa.ifa_addr).sa_family) == libc::AF_INET
                && ifa.ifa_flags & libc::IFF_BROADCAST as u32 != 0
                && ifa.ifa_flags & libc::IFF_LOOPBACK as u32 == 0
            {
                let broad = ifa.ifa_ifu;
                if !broad.is_null() && i32::from((*broad).sa_family) == libc::AF_INET {
                    let sin = &*(broad as *const libc::sockaddr_in);
                    out.insert(Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr)));
                }
            }
            at = ifa.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_address_of_a_pc_that_no_longer_matches_does_not_read_as_no_answer() {
        assert_eq!(
            add_failure_text(LinkAddOutcome::CertificateMismatch),
            tr(words::ANOTHER_PC_ANSWERS)
        );
        assert_eq!(
            add_failure_text(LinkAddOutcome::Unreachable),
            failure_text::no_pc_there_text()
        );
    }

    #[test]
    fn a_pc_that_refuses_to_pair_says_why() {
        let quote = |reason: &str| format!("The PC says: “{reason}”");
        let refused = PairFailureKind::Refused;
        // What happened and what to do: the PC's reason stands alone.
        let whole = "Pairing is turned off on this PC. Turn it on under Devices, then try again.";
        assert_eq!(pair_failure(refused, Some(whole.into())), quote(whole));
        // Only what happened: Nightjar's advice comes first.
        let short = "Pairing is disabled";
        assert_eq!(
            pair_failure(refused, Some(short.into())),
            format!("{}\n\n{}", words::PAIR_DECLINED, quote(short))
        );
        // No reason, or one for something Nightjar knows better.
        assert_eq!(pair_failure(refused, None), words::PAIR_DECLINED);
        assert_eq!(
            pair_failure(PairFailureKind::PinWrong, Some(whole.into())),
            words::PAIR_PIN_WRONG
        );
        assert_eq!(
            pair_failure(PairFailureKind::OneTimePinWrong, None),
            words::PAIR_OTP_PIN_WRONG
        );
        // The TV reads no link: another certificate is a PC that failed its identity check.
        assert_eq!(
            pair_failure(PairFailureKind::LinkCertMismatch, Some(whole.into())),
            words::PAIR_UNVERIFIED
        );
    }

    #[test]
    fn apps_and_launch_require_the_exact_server_id_and_pair_status() {
        let mut info = ServerInfo::parse(
            r#"<root status_code="200"><uniqueid>pc</uniqueid><PairStatus>1</PairStatus><state>SUNSHINE_SERVER_FREE</state></root>"#,
            DEFAULT_HTTP_PORT,
        ).unwrap();
        assert!(verify_identity("pc", &info).is_ok());
        assert!(verify_identity("pc#48989", &info).is_err());
        assert!(verify_identity("PC", &info).is_err());
        info.paired = false;
        // The failure card reads these words and offers Pair.
        assert_eq!(
            verify_identity("pc", &info).unwrap_err(),
            "This PC is not paired."
        );
    }

    #[test]
    fn the_network_is_asked_again_only_until_a_first_pc_is_known() {
        let start = Instant::now();
        let due = start + SEARCH_AGAIN_AFTER;
        let early = due - Duration::from_millis(1);
        let mut search = Search::default();
        assert!(!search.due(true, due), "no search runs");
        search.asked(true, start);
        assert!(!search.due(true, early));
        assert!(search.due(true, due));
        search.stop();
        assert!(!search.due(true, due));
        // Asked again: the next one waits as long.
        search.asked(true, due);
        assert!(!search.due(true, due));
        // One that cannot start is not running: the pages offer Search again.
        search.asked(false, due);
        assert!(search.asked.is_none());
        // It is tried again by itself, also with a PC in the list: Wi-Fi comes back late after
        // the TV woke, and nothing else would ever ask.
        let again = due + SEARCH_AGAIN_AFTER;
        assert!(!search.due(true, again - Duration::from_millis(1)));
        assert!(search.due(true, again) && search.due(false, again));
        search.asked(true, again);
        assert!(!search.due(false, again + SEARCH_AGAIN_AFTER));
        search.stop();
        search.answered = false;
        // A PC came, and the player removed it: it stays removed.
        search.asked(true, start);
        assert!(!search.due(false, early));
        assert!(!search.due(true, due));
    }

    #[test]
    fn a_removed_pc_stays_away_after_the_tv_slept() {
        let dir = std::env::temp_dir().join(format!("nightjar-webos-gone-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let mut hosts = Hosts {
            manager: HostManager::open(&dir, None).expect("open"),
            events: std::sync::mpsc::channel().0,
            libraries: Default::default(),
            search: Search::default(),
            adding: Arc::default(),
            refreshing: Arc::default(),
            pairing: Attempts::default(),
            covers: std::sync::mpsc::channel().0,
        };
        let at = EndpointSlot::new("192.0.2.5", 47989);
        let mut entry = HostEntry::default();
        entry.shared.unique_id = "pc".into();
        entry.local_endpoint = at.clone();
        entry.sync_shared_from_slots();
        hosts.manager.upsert_tuple(entry);
        hosts.remove("pc");
        // The TV sleeps, and the next search starts from nothing.
        hosts.search.stop();
        assert!(at.is_some_and(|at| hosts.removed().contains(&at)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_read_gives_its_client_back_with_what_it_keeps_of_the_pc() {
        let dir = std::env::temp_dir().join(format!("nightjar-webos-lent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let manager = HostManager::open(&dir, None).expect("open");
        let mut entry = HostEntry::default();
        entry.shared.unique_id = "pc".into();
        entry.local_endpoint = EndpointSlot::new("192.0.2.5", 47989);
        entry.sync_shared_from_slots();
        manager.upsert_tuple(entry);
        let reach = manager.get_snapshot("pc").expect("known");
        for _ in 0..2 {
            let lent = lent_client(&manager, &reach).expect("a client");
            assert_eq!(manager.pool().idle_len(), 0, "the one from before is used");
            drop(lent);
            assert_eq!(manager.pool().idle_len(), 1);
        }
        // One whose requests may be cancelled stays its user's own.
        drop(request_client(&manager, &reach).expect("a client"));
        assert_eq!(manager.pool().idle_len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_name_or_address_that_was_not_saved_is_said_every_time() {
        let dir = std::env::temp_dir().join(format!("nightjar-webos-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let (events, said) = std::sync::mpsc::channel();
        let hosts = Hosts {
            manager: HostManager::open(&dir, None).expect("open"),
            events,
            libraries: Default::default(),
            search: Search::default(),
            adding: Arc::default(),
            refreshing: Arc::default(),
            pairing: Attempts::default(),
            covers: std::sync::mpsc::channel().0,
        };
        let mut entry = HostEntry::default();
        entry.shared.unique_id = "pc".into();
        entry.shared.name = "Gaming PC".into();
        entry.local_endpoint = EndpointSlot::new("192.0.2.5", 47989);
        entry.sync_shared_from_slots();
        hosts.manager.upsert_tuple(entry);
        // A folder in the file's place: writing it fails.
        std::fs::create_dir(dir.join("host_meta.json")).expect("block the file");
        for _ in 0..2 {
            hosts.rename("pc", "Den");
            hosts.pin_address("pc", Some("192.0.2.5"));
        }
        let toasts: Vec<String> = said
            .try_iter()
            .filter_map(|event| match event {
                Event::Toast(text) => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(toasts, [NAME_KEPT, ADDRESS_KEPT, NAME_KEPT, ADDRESS_KEPT]);
        let pc = hosts.manager.get_snapshot("pc").expect("known");
        assert_eq!((pc.alias, pc.pinned_endpoint), (None, None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_pairing_ends_its_requests_and_saves_no_certificate() {
        let dir = std::env::temp_dir().join(format!("nightjar-webos-pair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let manager = HostManager::open(&dir, None).expect("open");
        let mut entry = HostEntry::default();
        entry.shared.unique_id = "pc".into();
        entry.local_endpoint = EndpointSlot::new("192.0.2.5", 47989);
        entry.sync_shared_from_slots();
        manager.upsert_tuple(entry);
        let selected = manager.get_snapshot("pc").expect("known");
        let saved = || {
            let pc = manager.get_snapshot("pc").expect("known");
            pc.entry.server_certificate_der()
        };
        let pairing = Attempts::default();

        // Cancelled while the PC waits for the PIN, which somebody then types all the same.
        let first = pairing.begin();
        let ended = pair_selected(
            &manager,
            &pairing,
            first,
            (&selected, &selected),
            |client| {
                assert!(!client.is_cancelled());
                pairing.cancel();
                assert!(client.is_cancelled(), "the PC is no longer asked");
                Ok(vec![1, 2, 3])
            },
        );
        assert!(ended.is_err());
        assert_eq!(saved(), None);

        // Cancelled before the worker got to it: the PC is not asked at all.
        let second = pairing.begin();
        let third = pairing.begin();
        let ended = pair_selected(&manager, &pairing, second, (&selected, &selected), |_| {
            panic!("a cancelled pairing asked the PC")
        });
        assert!(ended.is_err());
        assert_eq!(saved(), None);

        // The one that counts is saved.
        pair_selected(
            &manager,
            &pairing,
            third,
            (&selected, &selected),
            |client| {
                assert!(!client.is_cancelled());
                Ok(vec![1, 2, 3])
            },
        )
        .expect("paired");
        assert_eq!(saved(), Some(vec![1, 2, 3]));

        manager
            .import_internet_play("pc", Some(r#"{"version":1}"#))
            .expect("saved");

        // A new certificate: asked without the old one, which stays until the new one is proved.
        let paired = manager.get_snapshot("pc").expect("known");
        let asked = without_pin(&paired);
        let fourth = pairing.begin();
        let ended = pair_selected(&manager, &pairing, fourth, (&paired, &asked), |client| {
            assert_eq!(client.server_certificate_der(), None);
            Err("wrong PIN".into())
        });
        assert!(ended.is_err());
        assert_eq!(saved(), Some(vec![1, 2, 3]));
        let fifth = pairing.begin();
        pair_selected(&manager, &pairing, fifth, (&paired, &asked), |_| {
            Ok(vec![4, 5, 6])
        })
        .expect("paired again");
        assert_eq!(saved(), Some(vec![4, 5, 6]));
        let again = manager.get_snapshot("pc").expect("known");
        assert_eq!(again.entry.shared.internet_play, None, "the old one's");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A PC on this computer that answers as `server`. Returns its port.
    fn answers_as(server: &'static str) -> u16 {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = listener.local_addr().expect("address").port();
        std::thread::spawn(move || {
            let body = format!(
                r#"<root status_code="200"><hostname>PC</hostname><uniqueid>{server}</uniqueid><PairStatus>0</PairStatus><state>MJ_SERVER_FREE</state></root>"#
            );
            for client in listener.incoming() {
                let mut client = client.expect("a client");
                let _ = client.read(&mut [0; 4096]);
                let _ = write!(
                    client,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        port
    }

    /// Who answers where the PC was decides: the PC itself is paired again on its own card, and
    /// another one gets a card of its own.
    #[test]
    fn pair_again_pairs_the_pc_itself_or_adds_the_other_one() {
        for (server, own) in [("pc", true), ("other", false)] {
            let dir = std::env::temp_dir().join(format!(
                "nightjar-webos-again-{server}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create dir");
            let port = answers_as(server);
            let (events, said) = std::sync::mpsc::channel();
            let hosts = Hosts {
                manager: HostManager::open(&dir, None).expect("open"),
                events,
                libraries: Default::default(),
                search: Search::default(),
                adding: Arc::default(),
                refreshing: Arc::default(),
                pairing: Attempts::default(),
                covers: std::sync::mpsc::channel().0,
            };
            let mut entry = HostEntry::default();
            entry.shared.unique_id = "pc".into();
            entry.local_endpoint = EndpointSlot::new("127.0.0.1", port);
            entry.set_server_certificate_der(Some(&[1, 2, 3]));
            entry.sync_shared_from_slots();
            hosts.manager.upsert_tuple(entry);
            hosts.pair_again("pc");
            let said = std::iter::from_fn(|| said.recv_timeout(Duration::from_secs(20)).ok())
                .find_map(|event| match event {
                    Event::PairAgain { uuid } => Some((uuid, true)),
                    Event::Added { result, .. } => Some((result.expect("added").uuid, false)),
                    _ => None,
                });
            assert_eq!(said, Some((server.to_owned(), own)));
            let pc = hosts.manager.get_snapshot("pc").expect("known");
            assert_eq!(pc.entry.server_certificate_der(), Some(vec![1, 2, 3]));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_choice_that_could_not_be_saved_outlives_the_next_poll() {
        let dir =
            std::env::temp_dir().join(format!("nightjar-webos-unsaved-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let hosts = Hosts {
            manager: HostManager::open(&dir, None).expect("open"),
            events: std::sync::mpsc::channel().0,
            libraries: Default::default(),
            search: Search::default(),
            adding: Arc::default(),
            refreshing: Arc::default(),
            pairing: Attempts::default(),
            covers: std::sync::mpsc::channel().0,
        };
        let mut entry = HostEntry::default();
        entry.shared.unique_id = "pc".into();
        entry.local_endpoint = EndpointSlot::new("192.0.2.5", 47989);
        entry.sync_shared_from_slots();
        hosts.manager.upsert_tuple(entry.clone());

        // The interface takes the PC from the engine after each poll (`App::sync_model`).
        let shown = |mut pc: HostRecord| {
            pc.apply_shared_fields(&hosts.snapshots()[0].entry.shared);
            pc
        };
        let mut pc = shown(HostRecord::default());
        for on in [true, false] {
            pc.set_quit_on_leave("game", 7, on);
            pc.own_wake_macs = if on {
                vec!["aa:bb:cc:dd:ee:ff".into()]
            } else {
                Vec::new()
            };
            let full = || Err(std::io::Error::from_raw_os_error(libc::ENOSPC));
            assert!(hosts.save_and_reload(full).is_err());
            hosts.keep_unsaved(std::slice::from_ref(&pc));
            // Finding the PC again changes neither.
            hosts.manager.upsert_tuple(entry.clone());
            let later = shown(pc.clone());
            assert_eq!(later.quits_on_leave("game", 7), on);
            assert_eq!(later.own_wake_macs, pc.own_wake_macs);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The TV writes every PC with its settings, also those that have none.
    #[test]
    fn the_list_opens_without_long_gone_discoveries_but_keeps_typed_pcs() {
        let dir = std::env::temp_dir().join(format!("nightjar-tv-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let saved = nightjar_core::hosts::HostStore::open(&dir);
        for id in ["found", "set up", "typed", "typed, then found"] {
            let mut entry = HostEntry::default();
            entry.shared.unique_id = id.into();
            entry.shared.address = "192.168.1.10".into();
            entry.shared.http_port = 47989;
            entry.shared.manual = id.starts_with("typed");
            entry.sync_slots_from_shared();
            if id == "typed, then found" {
                entry.local_endpoint = EndpointSlot::new("192.168.1.11", 47989);
                entry.sync_shared_from_slots();
            }
            entry.shared.missed_days = 30;
            saved.replace_entry(entry).expect("save");
        }
        let store = nightjar_desktop_config::config::Store::at(dir.clone()).expect("store");
        let mut records = store.hosts();
        for pc in records.iter_mut().filter(|pc| pc.unique_id == "set up") {
            pc.settings = Some(serde_json::from_str(r#"{"fps":60}"#).expect("settings"));
        }
        store.save_hosts(&records).expect("save");
        let manager = open_list(&dir).expect("open");
        let mut ids: Vec<_> = manager
            .snapshots()
            .into_iter()
            .map(|pc| pc.entry.shared.unique_id)
            .collect();
        ids.sort();
        assert_eq!(ids, ["set up", "typed", "typed, then found"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_covers_on_screen_are_fetched_before_the_ones_scrolled_past() {
        let (asked, jobs) = std::sync::mpsc::channel();
        let ask = |app_id: i32| {
            let _ = asked.send(CoverJob {
                frame: app_id as u64 / 12,
                uuid: "pc".into(),
                app_id,
                version: "v".into(),
                wide: false,
                card: false,
                no_game: false,
                client: Err("not asked".into()),
            });
        };
        let mut waiting = CoverQueue::default();
        // The first screen's first cover loads while the list is scrolled through 3,000 games.
        ask(0);
        let mut next = || next_cover(&jobs, &mut waiting).map(|job| job.app_id);
        assert_eq!(next(), Some(0));
        (1..3000).for_each(ask);
        let screen: Vec<_> = (0..12).filter_map(|_| next()).collect();
        assert!(screen.into_iter().eq(2988..3000));
        assert_eq!((0..2987).filter_map(|_| next()).count(), 2987);
        drop(asked);
        assert_eq!(next(), None);
    }

    #[test]
    fn a_cover_is_decoded_only_within_its_memory_limit() {
        let tile = (360, 480);
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(600, 800)
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("encode");
        let png = png.into_inner();
        let size = thumbnail(&png, tile).expect("a usual cover").dimensions();
        assert_eq!(size, (360, 480));
        assert!(thumbnail_within(&png, tile, 600 * 800 * 4 - 1).is_none());
        let wide = |width| {
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbaImage::new(width, 16)
                .write_to(&mut png, image::ImageFormat::Png)
                .expect("encode");
            png.into_inner()
        };
        assert!(thumbnail(&wide(COVER_MOST_SIDE), tile).is_some());
        assert!(thumbnail(&wide(COVER_MOST_SIDE + 1), tile).is_none());
        // What a power cut leaves is no cover, and not the mark for a game without one either.
        assert!(thumbnail(b"", tile).is_none());
        assert!(!NO_COVER.is_empty() && thumbnail(NO_COVER, tile).is_none());
    }

    #[test]
    fn a_chosen_address_keeps_the_port_the_pc_answers_on_there() {
        let mut entry = HostEntry {
            local_endpoint: EndpointSlot::new("192.0.2.5", 47989),
            remote_endpoint: EndpointSlot::new("198.51.100.7", 48989),
            ..Default::default()
        };
        entry.sync_shared_from_slots();
        for (address, port) in [
            ("192.0.2.5", 47989),
            ("198.51.100.7", 48989),
            // Only listed as another address: the PC's usual port.
            ("192.0.2.9", 47989),
        ] {
            assert_eq!(
                pinned_slot(&entry, address),
                EndpointSlot::new(address, port)
            );
        }
    }

    #[test]
    fn an_address_that_nobody_answered_goes_back_as_it_was_typed() {
        for typed in ["192.168.1.5", "192.168.1.5:48989", "gaming-pc", "fe80::1"] {
            let (address, port) = split_port(typed);
            assert_eq!(typed_address(&EndpointSlot { address, port }), typed);
        }
    }

    #[test]
    fn only_an_address_without_a_port_is_asked_beside() {
        for typed in ["192.0.2.10", "gaming-pc", "fe80::1", " 192.0.2.10 "] {
            assert!(names_no_port(typed), "{typed}");
        }
        for typed in ["192.0.2.10:47989", "gaming-pc:48989", "[fe80::1]:47989"] {
            assert!(!names_no_port(typed), "{typed}");
        }
    }

    #[test]
    fn discovery_rechecks_stale_manual_ports_but_deduplicates_current_and_pending() {
        let address = "192.0.2.1";
        let at = |port| EndpointSlot::new(address, port).unwrap();
        let (local, manual) = (at(DEFAULT_HTTP_PORT), at(48989));
        // A retained alternate can now belong to another service. Let the manager probe it.
        let ask = |port, active: &EndpointSlot| {
            endpoints_to_ask(&[(active.clone(), true)], vec![at(port)]).len()
        };
        assert_eq!(ask(DEFAULT_HTTP_PORT, &local), 0);
        assert_eq!(ask(48989, &manual), 0);
        assert_eq!(ask(48989, &local), 1);

        let pending = Mutex::new(HashSet::new());
        let first = reserve_add(&pending, address.into(), 48989).unwrap();
        assert_eq!(reserve_add(&pending, address.into(), 48989), None);
        assert!(reserve_add(&pending, address.into(), 49989).is_some());
        pending.lock().unwrap().remove(&first);
        assert!(reserve_add(&pending, address.into(), 48989).is_some());
    }

    #[test]
    fn an_announced_pc_is_asked_at_all_its_addresses_unless_it_is_online_at_one() {
        let at = |address: &str| EndpointSlot::new(address, DEFAULT_HTTP_PORT).unwrap();
        let (cable, wifi) = (at("192.0.2.1"), at("198.51.100.1"));
        let both = vec![cable.clone(), wifi.clone()];
        assert_eq!(endpoints_to_ask(&[], both.clone()), both);
        let away = [(cable.clone(), false)];
        assert_eq!(endpoints_to_ask(&away, both.clone()), [wifi]);
        assert_eq!(endpoints_to_ask(&[(cable, true)], both), []);
    }

    /// The first address is of an adapter the TV cannot reach, as one for virtual machines.
    #[test]
    fn a_pc_is_found_at_the_address_that_answers() {
        let dir = std::env::temp_dir().join(format!("nightjar-webos-found-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let port = answers_as("pc");
        let manager = HostManager::open(&dir, None).expect("open");
        let (events, said) = std::sync::mpsc::channel();
        let adding = Arc::default();
        let addresses = vec!["127.0.0.2".to_owned(), "127.0.0.1".to_owned()];
        discover_in_background(&manager, &adding, &events, addresses, port);
        assert!(matches!(
            said.recv_timeout(Duration::from_secs(20)),
            Ok(Event::HostsChanged)
        ));
        let pc = manager.get_snapshot("pc").expect("found");
        assert_eq!(pc.entry.shared.address, "127.0.0.1");
        assert!(adding.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wide_card_and_stage_do_not_overwrite_each_other() {
        let mut job = CoverJob {
            frame: 1,
            uuid: "pc".into(),
            app_id: 7,
            version: "one".into(),
            wide: true,
            card: true,
            no_game: false,
            client: Err("offline".into()),
        };
        let card = job.file_name();
        job.card = false;
        assert_ne!(card, job.file_name());
    }

    #[test]
    fn a_wide_card_gets_the_middle_of_wide_art_no_larger_than_it_shows() {
        let art = |w, h| card_sized(&image::RgbaImage::new(w, h)).dimensions();
        assert_eq!(art(1280, 413), (480, 270));
        assert_eq!(art(320, 180), (320, 180));
        assert_eq!(art(1, 1), (1, 1));
    }

    #[test]
    fn a_desktops_picture_from_before_is_not_taken_for_its_cover() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-webos-no-game-covers-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let job = |version: &str, wide, no_game| CoverJob {
            frame: 0,
            uuid: "pc".into(),
            app_id: 42,
            version: version.into(),
            wide,
            card: false,
            no_game,
            client: Err("not asked".into()),
        };
        // Sunshine and Apollo name no version, Rubylight does: 8.1.0's file under either.
        for (version, stored) in [("", "42-.png"), ("v1", "42-v1.png")] {
            let old = dir.join(stored);
            std::fs::write(&old, b"the PC's own picture, shrunk").expect("write cover");
            // A game keeps its cover, and wide art its file: a PC brings neither of its own.
            assert_eq!(job(version, false, false).file_name(), stored);
            let wide = format!("w{stored}");
            assert_eq!(job(version, true, true).file_name(), wide);

            let asked = dir.join(job(version, false, true).file_name());
            assert!(!asked.exists(), "the PC is asked once more");
            std::fs::write(&asked, NO_COVER).expect("write cover");
            remove_stale_cover_versions(&dir, &picture_prefix(42, false), &asked);
            assert!(asked.exists() && !old.exists(), "{stored}");
            // Even a version with the mark's own sign is another file.
            let like = job(&format!("{version}{NO_GAME_MARK}"), false, false).file_name();
            assert_ne!(asked, dir.join(like));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_stale_cover_versions_keeps_current_and_other_apps() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-webos-stale-covers-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");

        let old_v1 = dir.join("42-v1.png");
        let old_v2 = dir.join("42-v2.png");
        let current = dir.join("42-v3.png");
        let other_app = dir.join("420-v1.png");
        for p in [&old_v1, &old_v2, &current, &other_app] {
            std::fs::write(p, b"png").expect("write cover");
        }

        remove_stale_cover_versions(&dir, &picture_prefix(42, false), &current);

        assert!(!old_v1.exists(), "stale v1 should be removed");
        assert!(!old_v2.exists(), "stale v2 should be removed");
        assert!(current.exists(), "current version must remain");
        assert!(
            other_app.exists(),
            "other app_id with shared prefix must remain"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_cover_disk_cache_evicts_oldest_until_within_budget() {
        let root = std::env::temp_dir().join(format!(
            "nightjar-webos-prune-covers-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let host_a = root.join("host-a");
        let host_b = root.join("host-b");
        std::fs::create_dir_all(&host_a).expect("host a");
        std::fs::create_dir_all(&host_b).expect("host b");

        let f1 = host_a.join("1-v1.png");
        let f2 = host_b.join("2-v1.png");
        let f3 = host_a.join("3-v1.png");
        std::fs::write(&f1, vec![1u8; 40]).expect("write f1");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&f2, vec![2u8; 40]).expect("write f2");
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&f3, vec![3u8; 40]).expect("write f3");

        // Total is 120 bytes; budget 80 bytes must evict the oldest file (f1).
        let remaining = prune_cover_disk_cache(&root, 80);
        assert_eq!(remaining, 80);

        assert!(!f1.exists(), "oldest cover should be evicted");
        assert!(f2.exists(), "newer cover f2 should stay");
        assert!(f3.exists(), "newest cover f3 should stay");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// Wide art is many times a cover's size: however new it is, it never costs the library a cover.
    #[test]
    fn wide_art_goes_before_any_cover() {
        let root =
            std::env::temp_dir().join(format!("nightjar-webos-prune-wide-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let host = root.join("host");
        std::fs::create_dir_all(&host).expect("host");
        // Oldest first: two covers, then three wide pictures.
        let names = [
            (1, false, 10),
            (2, false, 10),
            (1, true, 40),
            (2, true, 40),
            (3, true, 40),
        ];
        let files = names.map(|(app, wide, size)| {
            let file = host.join(format!("{}v1.png", picture_prefix(app, wide)));
            std::fs::write(&file, vec![0u8; size]).expect("write a picture");
            std::thread::sleep(std::time::Duration::from_millis(20));
            file
        });
        let left = |files: &[std::path::PathBuf]| -> Vec<bool> {
            files.iter().map(|file| file.exists()).collect()
        };
        assert_eq!(prune_cover_disk_cache(&root, 70), 60);
        assert_eq!(left(&files), [true, true, false, false, true]);
        assert_eq!(prune_cover_disk_cache(&root, 20), 20);
        assert_eq!(left(&files), [true, true, false, false, false]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_stale_cover_versions_reports_freed_bytes() {
        let dir = std::env::temp_dir().join(format!(
            "nightjar-webos-freed-covers-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create dir");
        let old = dir.join("7-v1.png");
        let keep = dir.join("7-v2.png");
        std::fs::write(&old, vec![0u8; 32]).expect("write old");
        std::fs::write(&keep, vec![0u8; 48]).expect("write keep");
        assert_eq!(
            remove_stale_cover_versions(&dir, &picture_prefix(7, false), &keep),
            32
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
