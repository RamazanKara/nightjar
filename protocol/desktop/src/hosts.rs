//! The PCs Nightjar knows: discovery on the local network (mDNS `_nvstream._tcp`), hosts
//! added by address, their online state, pairing, the app list with box art, and quitting
//! the running app. Every host request runs on a worker thread and comes back as an
//! [`Event`]; the UI thread owns the list.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use nightjar_core::hosts::IdentityStore;
use nightjar_core::hosts::client_pool::PooledHostClient;
use nightjar_core::hosts::pairing::PairSecret as Secret;
#[cfg(test)]
use nightjar_core::http::App;
use nightjar_core::http::native_api::feature;
#[cfg(test)]
use nightjar_core::http::native_api::library::Library;
use nightjar_core::http::native_api::session::ActionId;
#[cfg(test)]
use nightjar_core::http::native_api::session::Session;
use nightjar_core::http::{
    AppControl, Availability, ClientIdentity, DEFAULT_HTTP_PORT, Feature, HostClient, HostUpdate,
    InfoPath, LateRefusal, NativeCapabilities, NativeLibrary, PcPower, ServerInfo,
    pem_decode_certificate,
};
#[cfg(test)]
use nightjar_core::http::{PairResult, PcPowerOffer, PowerError, PowerReply};
use nightjar_core::internet::InternetPath;
use nightjar_desktop_ui::hosts_model::{IgdbLookup, StoreLookup};
use nightjar_policy::console::pictures::{Chosen, OWN_TILE, is_chosen};

use rubylight_protocol::invite_uri::ParsedInvite;
use rubylight_protocol::pairing_uri::PairingUri;

use crate::config::{HostRecord, Store};
use crate::strings::{en, tr, trf};

mod away;
mod beside;
mod chosen;
mod covers;
mod events;
mod found;
mod from_moonlight;
mod game_info;
mod host;
pub(crate) mod hub_cache;
mod hub_sync;
mod native;
mod pairing;
mod poll;
mod power;
pub(crate) mod wake_relay;
pub(crate) mod wake_relay_worker;

use chosen::AutomaticArt;
pub use covers::*;
use events::move_to;
pub use host::{Host, NativeRead};
#[cfg(test)]
pub(crate) use native::workstation_describe;
pub use native::*;
pub use pairing::*;
pub(crate) use poll::poll_addresses;
#[cfg(test)]
pub(crate) use poll::poll_addresses_for;
pub use poll::{Event, WorkstationEvent};
use poll::{Stranger, away_address, internet_reply, public_ipv4};
pub(crate) use power::sleep_both_local_step;
pub use power::*;

pub use nightjar_desktop_config::hosts_types::{Waker, device_name, merge_native};
#[cfg(test)]
pub use nightjar_desktop_ui::hosts_model::{ADDRESS_INVALID, PORT_INVALID};
pub use nightjar_desktop_ui::hosts_model::{
    ANOTHER_PC_ANSWERS, Apps, Art, CAMERA_NOT_ALLOWED, CLIPBOARD_NO_LINK, Entry, INVITE_INVALID,
    INVITE_KNOWN_PC, INVITE_NEWER, LINK_INVALID, NO_CAMERA, Native, PAIR_DECLINED, PAIR_IN_GAME,
    PAIR_IN_PROGRESS, PAIR_LINK_MISMATCH, PAIR_NETWORK, PAIR_OFFLINE, PAIR_OLDER_WAY,
    PAIR_OTP_PIN_WRONG, PAIR_PIN_WRONG, PAIR_UNVERIFIED, PC_POWER_BUSY, QUIT_OTHER_DEVICE, Reach,
    SLEEP_BUSY, SLEEP_NOT_ALLOWED, SLEEP_UNSUPPORTED, UNPAIR_FAILED, UNPAIR_HERE_ONLY,
    UNPAIR_NOT_PAIRED, chosen_art, invite_error, pair_failure_text, parse_entry, quit_failure,
    scanned_code_refusal,
};

/// A request a PC's own worker runs; what it returns is queued for the UI thread.
type PcJob = Box<dyn FnOnce() -> Option<Event> + Send>;

/// One serialized outbound `POST /api/native/v1/workstation/agent` mutation job.
type WorkstationAgentJob = Box<dyn FnOnce() + Send>;

#[cfg(test)]
pub(crate) type AwayWakeRunner = Arc<
    dyn Fn(
            &nightjar_core::http::native_api::wake_relay::WakeRelayBundle,
            &str,
            &std::sync::atomic::AtomicBool,
            &mut dyn FnMut(String),
        ) -> (wake_relay::Outcome, Vec<String>)
        + Send
        + Sync,
>;

/// Which of a PC's two workers runs a request. The timed background polls have their own, so a
/// slow one (an away PC is tried over the internet too, for up to about 50 s) never holds up a
/// check the user asked for or a native read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Lane {
    /// Checks something asked for (Try again, a quit, a wake, pairing) and native reads.
    Asked,
    /// The timed polls of [`Hosts::poll`].
    Background,
}

const POLL_INTERVAL: Duration = Duration::from_secs(4);
/// After a quit, a closed game or a stream's end the PC changes its state a moment later, so it is
/// asked every second for this long (`Host::recheck_until`).
const RECHECK_INTERVAL: Duration = Duration::from_secs(1);
/// How often a PC's internet play reply is read again while it is reached on its network.
const INTERNET_READ_INTERVAL: Duration =
    Duration::from_millis(nightjar_policy::hosts::INTERNET_PLAY_READ_INTERVAL_MS);
/// How soon it is read again while the PC says its joined networks are still coming online.
const INTERNET_RETRY_INTERVAL: Duration =
    Duration::from_millis(nightjar_policy::hosts::INTERNET_PLAY_RETRY_INTERVAL_MS);
/// A listed PC can be met elsewhere while another one still starts at the address that was
/// announced, or answers slowly there. mDNS doesn't repeat itself, so that many more polls look.
const ANNOUNCED_POLLS: u8 = 3;
const RECHECK_WINDOW: Duration = Duration::from_secs(15);
const RECHECK_LIBRARY_INTERVAL: Duration = Duration::from_secs(3);
/// The native library and permissions are read this often; the session on every poll.
const NATIVE_FULL_INTERVAL: Duration = Duration::from_secs(30);
/// A cover whose download failed (no answer in time, the PC busy) shows the title this long, then
/// is asked for again while it is on screen. One the PC has none of stays a title.
const ART_RETRY_INTERVAL: Duration = Duration::from_secs(30);
const MDNS_SERVICE: &str = "_nvstream._tcp.local.";
#[cfg(test)]
const SLEEP_TOKEN_REFRESH: Duration =
    Duration::from_millis(nightjar_policy::hosts::SLEEP_TOKEN_REFRESH_MS);

pub struct Hosts {
    pub list: Vec<Host>,
    identity: Option<Arc<ClientIdentity>>,
    /// Where the key is saved, for [`Self::use_saved_identity`].
    identity_store: Option<IdentityStore>,
    events: Receiver<Event>,
    sender: Sender<Event>,
    /// What the PCs answered while a stream covered the launcher, kept for its next look, and
    /// whether the stored hosts changed meanwhile ([`Self::drain_behind_stream`]).
    kept: (Vec<Event>, bool),
    waker: Waker,
    next_id: u64,
    pairing: Option<(u64, Arc<PooledHostClient>)>,
    pairing_generation: u64,
    /// A link or PIN entered before the discovery worker identified its service.
    pending_pair: Option<(Box<host::Target>, Secret)>,
    /// The certificate a pairing link named, for each record it was opened on.
    link_claims: HashMap<u64, [u8; 32]>,
    /// Hosts whose live library changed since the last `take_library_saves`.
    library_saves: Vec<u64>,
    /// Hosts whose app list as Home keeps it changed since the last `take_classic_saves`.
    classic_saves: Vec<u64>,
    /// Client persistent config/cache folder for offline Hub Sync caches.
    store_dir: Option<std::path::PathBuf>,
    /// The threads covers load on.
    art_pool: ArtPool,
    /// The cover files on disk, for the workers that save one.
    art_files: Arc<Mutex<crate::config::ArtFiles>>,
    /// The pixels per point covers are sized for: the window's, as of the last frame.
    art_scale: f32,
    /// How many pixels wide a game's wide art is kept: the window's longer side, as of the last frame.
    hero_width: usize,
    /// The wide art made smaller for that than its file is, by PC and app.
    hero_cut: std::collections::HashSet<(u64, i32)>,
    /// As `hero_width` and `hero_cut`, for the small copies in wide cards.
    card_width: usize,
    card_cut: std::collections::HashSet<(u64, i32)>,
    /// The frame each cover texture was last drawn or asked for in, counted in `art_frame`.
    art_used: HashMap<egui::TextureId, u64>,
    art_frame: u64,
    /// A cover landed since the textures were last added up.
    art_landed: bool,
    /// The pictures chosen on this device, which a cover shows before anything its PC has.
    chosen: Arc<Vec<Chosen>>,
    /// What an app with a chosen picture would show without it, for the dialog that offers both.
    automatic: Option<AutomaticArt>,
    /// STUN for the remote address of PCs found on the LAN; off in tests, which stay offline.
    stun: bool,
    /// What STUN said last and when; None in it for no answer.
    wan: Option<(Instant, Option<Ipv4Addr>)>,
    /// The other PCs that wait for the STUN request which is out, None while none is.
    wan_waiting: Option<Vec<u64>>,
    /// The log says that there are more found PCs than are listed.
    found_full: bool,
    /// The address typed last, while the ports beside it are asked.
    beside: Option<beside::Typed>,
    /// Those ports; a test puts its own.
    beside_ports: Vec<u16>,
    _mdns: Option<mdns_sd::ServiceDaemon>,
    /// Generation of the active mDNS browse (`MDNS_PROBE_GEN`), recorded even before `identity` lands.
    #[cfg_attr(any(target_os = "ios", target_os = "tvos"), allow(dead_code))]
    mdns_discovery_gen: Option<u64>,
    /// Latest discovery generation for which the unicast fallback probe (`mdns-probe`) was spawned.
    #[cfg_attr(any(target_os = "ios", target_os = "tvos"), allow(dead_code))]
    mdns_probe_spawned_gen: Option<u64>,
    /// When this network was last asked for its PCs without one answering yet
    /// (`Hosts::keep_searching`).
    searched_at: Option<Instant>,
    /// When the addresses of this device's subnets were last tried one by one (`Hosts::sweep`).
    #[cfg_attr(any(target_os = "ios", target_os = "tvos"), allow(dead_code))]
    swept_at: Option<Instant>,
    /// Whether this network is being searched for PCs: the first run's orbit runs on it.
    pub(crate) discovering: bool,
    /// Each PC's workers, one per [`Lane`]: a thread that lives as long as the PC is listed runs
    /// its lane's requests in turn, instead of a new thread for each. Dropping the sender ends it.
    pc_workers: HashMap<(u64, Lane), Sender<PcJob>>,
    /// Dedicated serialized FIFO dispatcher for outbound `POST /api/native/v1/workstation/agent`
    /// mutations so rapid control actions (e.g. Reset/Approve followed by panic TakeOver) cannot
    /// race or reorder across parallel TLS threads and never block behind slow library lanes.
    workstation_agent_action_tx: Mutex<Option<Sender<WorkstationAgentJob>>>,
    /// In-flight `POST /workstation/session` cancellers keyed by `(host_id, request_id)` so
    /// Cancel or leaving the page aborts the socket immediately without waiting for the host.
    workstation_session_cancels:
        Arc<Mutex<HashMap<(u64, u64), nightjar_core::http::HostClientCanceller>>>,
    /// Artwork and facts from SteamGridDB and IGDB with the player's keys; None in tests and the
    /// demo, which stay offline.
    game_info: Option<crate::game_info::Shared>,
    /// The facts known for each game, by its lookup key ([`crate::game_info::entry_key`]).
    facts: Arc<HashMap<String, nightjar_policy::game_info::cache::Facts>>,
    /// The games whose facts were asked for since the keys last changed.
    facts_asked: Arc<std::collections::HashSet<String>>,
    /// The worker that looks facts up, one game at a time.
    facts_worker: Option<Sender<nightjar_policy::game_info::job::Game>>,
    store_lookup: StoreLookup,
    igdb_lookup: IgdbLookup,
    /// The games a finished lookup got nothing for from IGDB.
    igdb_missing: Arc<std::collections::HashSet<String>>,
    /// The worker that fetches SteamGridDB covers for the gaps the cover workers found, so a
    /// lookup waiting on the services never holds a cover worker.
    cover_worker: Option<Sender<game_info::CoverJob>>,
    /// Old host IDs replaced by a `unique_id` merge, mapped to the surviving host ID.
    merged_into: HashMap<u64, u64>,
    /// In-flight `/cancel` requests so shutdown can wait for quit-on-leave to finish.
    pending_quits: Vec<Arc<(Mutex<bool>, Condvar)>>,
    /// Per-host away wake relay bundles (`wake-relay-keys.json`).
    wake_relay_keys: wake_relay::KeysStore,
    /// Global/profile Wake-on-LAN gate; per-PC overrides in `HostRecord::settings` take precedence.
    wake_on_lan: bool,
    /// Active away-wake request cancel flag (`(host_id, run, cancel)`).
    wake_cancel: Option<(u64, u64, Arc<std::sync::atomic::AtomicBool>)>,
    /// The PC whose next wake is sent from another network without asking, and since when.
    wake_anyway: Option<(u64, Instant)>,
    /// Optional test override for `run_away_wake` so unit tests never bind `0.0.0.0:0` or send live STUN/DHT packets.
    #[cfg(test)]
    away_wake_runner: Option<AwayWakeRunner>,
    /// Last provider-membership online counter observed by this host list.
    overlay_epoch: u64,
    /// The demo's PCs while a first-run page shows a shorter list.
    #[cfg(feature = "demo-library")]
    pub(crate) demo_shelf: Vec<Host>,
}

/// Only Ok(None) permits an unscoped quit. An unavailable target stays an error through the worker.
pub(crate) use nightjar_desktop_ui::session_page::QuitTarget;

struct QuitGuard(Arc<(Mutex<bool>, Condvar)>);

impl Drop for QuitGuard {
    fn drop(&mut self) {
        let (lock, cvar) = &*self.0;
        let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
        *done = true;
        cvar.notify_all();
    }
}

/// The HTTP port a saved or sighted `port` means: 0 is the default one.
fn http_port(port: u16) -> u16 {
    if port == 0 { DEFAULT_HTTP_PORT } else { port }
}

pub fn client_for(
    identity: &Arc<ClientIdentity>,
    record: &HostRecord,
    address: &str,
) -> Result<PooledHostClient, String> {
    client_at_ports(
        identity,
        record,
        address,
        http_port(record.http_port),
        record.https_port,
    )
}

fn client_at_ports(
    identity: &Arc<ClientIdentity>,
    record: &HostRecord,
    address: &str,
    http: u16,
    https: u16,
) -> Result<PooledHostClient, String> {
    let der = record
        .server_certificate
        .as_deref()
        .map(pem_decode_certificate)
        .transpose()
        .map_err(|e| e.to_string())?;
    let pool = pairing::shared_pool_for(identity);
    pool.set_device_name(device_name());
    pool.borrow_with_options(
        address,
        http,
        https,
        der.as_deref(),
        crate::second_screen::this_process(),
    )
    .map_err(|e| e.to_string())
}

fn unpooled_client_for(
    identity: &Arc<ClientIdentity>,
    record: &HostRecord,
    address: &str,
) -> Result<nightjar_core::http::HostClient, String> {
    let der = record
        .server_certificate
        .as_deref()
        .map(pem_decode_certificate)
        .transpose()
        .map_err(|e| e.to_string())?;
    let client = nightjar_core::http::HostClient::new(
        address,
        http_port(record.http_port),
        Arc::clone(identity),
    )
    .map_err(|e| e.to_string())?
    .with_https_port(record.https_port)
    .with_device_name(device_name());
    client.pin_server_certificate_der(der);
    Ok(if crate::second_screen::this_process() {
        client.with_second_screen()
    } else {
        client
    })
}

/// A poll's failure at one address. Another certificate there, or a bare 401 (a web console with
/// the PC's certificate, `HostClient::server_info_polled`), is another PC or program answering in this one's place (a new DHCP lease, a second streaming app on the same ports):
/// the pairing is kept, and the PC reads as away until it answers again.
fn poll_error(error: &nightjar_core::http::Error) -> String {
    match error {
        nightjar_core::http::Error::CertificateMismatch
        | nightjar_core::http::Error::Status { code: 401, .. } => ANOTHER_PC_ANSWERS.into(),
        other => describe(other),
    }
}

/// The failures of one poll's paths and what the PC reads as when none answered. Another
/// certificate on any of them is told over a later path's failure (an IPv6 or remote address that
/// timed out): it is the one the user can act on.
#[derive(Default)]
struct PollFailure {
    last: Option<String>,
    another_pc: bool,
}

impl PollFailure {
    fn failed(&mut self, error: String) {
        self.another_pc |= error == ANOTHER_PC_ANSWERS;
        self.last = Some(error);
    }

    fn reason(self) -> String {
        if self.another_pc {
            ANOTHER_PC_ANSWERS.into()
        } else {
            self.last.unwrap_or_else(|| en("No address").into())
        }
    }
}

pub(crate) fn describe(error: &nightjar_core::http::Error) -> String {
    use nightjar_core::http::Error;
    match error {
        Error::Io(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            en("The PC did not answer.").into()
        }
        Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
            en("The PC refused the connection. Is its streaming app running?").into()
        }
        Error::Status { code: 401, .. } | Error::NotPaired => en("This PC is not paired.").into(),
        Error::CertificateMismatch => ANOTHER_PC_ANSWERS.into(),
        other => {
            let text = other.to_string();
            let mut chars = text.chars();
            let text: String = match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => text,
            };
            // The PC's title, next step and technical detail, when it sent them.
            match other.api_error() {
                Some(api) => nightjar_desktop_config::host_error::compose(
                    api.title.as_deref(),
                    &text,
                    api.next_step.as_deref(),
                    api.technical_detail.as_deref(),
                ),
                None => text,
            }
        }
    }
}

impl Drop for Hosts {
    fn drop(&mut self) {
        self.cancel_all_workstation_sessions();
    }
}

impl Hosts {
    pub fn new(records: Vec<HostRecord>, waker: Waker) -> Self {
        let mut hosts = Self::without_discovery(records, waker);
        hosts._mdns = hosts.start_discovery();
        hosts.discovering = hosts._mdns.is_some();
        hosts.stun = true;
        hosts
    }

    pub(crate) fn without_discovery(records: Vec<HostRecord>, waker: Waker) -> Self {
        let (sender, events) = channel();
        let mut hosts = Self {
            list: Vec::new(),
            identity: None,
            identity_store: None,
            events,
            sender,
            kept: (Vec::new(), false),
            waker,
            next_id: 1,
            pairing: None,
            pairing_generation: 0,
            pending_pair: None,
            link_claims: HashMap::new(),
            library_saves: Vec::new(),
            classic_saves: Vec::new(),
            store_dir: None,
            art_pool: ArtPool::default(),
            art_files: Arc::default(),
            art_scale: 1.0,
            hero_width: covers::HERO_WIDTHS.0,
            hero_cut: Default::default(),
            card_width: covers::CARD_MOST,
            card_cut: Default::default(),
            art_used: HashMap::new(),
            art_frame: 0,
            art_landed: false,
            chosen: Arc::default(),
            automatic: None,
            stun: false,
            wan: None,
            wan_waiting: None,
            found_full: false,
            beside: None,
            beside_ports: nightjar_core::hosts::beside::PORTS.to_vec(),
            _mdns: None,
            mdns_discovery_gen: None,
            mdns_probe_spawned_gen: None,
            searched_at: None,
            swept_at: None,
            discovering: false,
            pc_workers: HashMap::new(),
            workstation_agent_action_tx: Mutex::new(None),
            workstation_session_cancels: Arc::default(),
            game_info: None,
            facts: Arc::new(HashMap::new()),
            facts_asked: Arc::new(std::collections::HashSet::new()),
            facts_worker: None,
            store_lookup: StoreLookup::Unavailable,
            igdb_lookup: IgdbLookup::Ready,
            igdb_missing: Arc::new(std::collections::HashSet::new()),
            cover_worker: None,
            merged_into: HashMap::new(),
            pending_quits: Vec::new(),
            wake_relay_keys: wake_relay::KeysStore::default(),
            wake_on_lan: true,
            overlay_epoch: rubylight_traverse::overlay::online_epoch(),
            wake_cancel: None,
            wake_anyway: None,
            #[cfg(test)]
            away_wake_runner: None,
            #[cfg(feature = "demo-library")]
            demo_shelf: Vec::new(),
        };
        for record in records {
            hosts.insert(record);
        }
        hosts
    }

    pub fn set_identity(&mut self, identity: Arc<ClientIdentity>) {
        self.identity = Some(identity);
        self.maybe_start_unicast_probe();
    }

    /// Updates the global/profile Wake-on-LAN gate enforced by [`Self::start_wake`] and
    /// [`Self::wake`] (per-PC overrides in `HostRecord::settings` still take precedence).
    pub fn set_wake_on_lan(&mut self, enabled: bool) {
        self.wake_on_lan = enabled;
    }

    pub fn identity(&self) -> Option<&Arc<ClientIdentity>> {
        self.identity.as_ref()
    }

    /// Every pairing from here on uses the key `store` has then.
    pub fn pair_with_key_of(&mut self, store: IdentityStore) {
        self.identity_store = Some(store);
    }

    /// Before a pairing: another window may have taken over Moonlight's key since this one started,
    /// or a backup brought one, and the PC has to know the key the next start will use.
    fn use_saved_identity(&mut self) {
        let (Some(store), Some(own)) = (&self.identity_store, &self.identity) else {
            return;
        };
        if let Ok(Some(saved)) = store.load_existing_client()
            && saved.certificate_pem() != own.certificate_pem()
        {
            eprintln!("nightjar: another window changed the pairing key; this one uses it too");
            self.set_identity(Arc::new(saved));
        }
    }

    fn insert(&mut self, record: HostRecord) -> u64 {
        crate::logfile::add_secrets(&record);
        let id = self.next_id;
        self.next_id += 1;
        self.list.push(Host {
            id,
            record,
            reach: Reach::Unknown,
            info: None,
            apps: Apps::NotLoaded,
            art: Arc::new(HashMap::new()),
            hero_art: Arc::new(HashMap::new()),
            card_art: Default::default(),
            art_versions: Arc::new(HashMap::new()),
            hero_art_versions: Arc::new(HashMap::new()),
            art_sized: Arc::new(HashMap::new()),
            art_retry: Arc::new(HashMap::new()),
            hero_art_retry: Arc::new(HashMap::new()),
            native: Native::default(),
            hub_engine: nightjar_policy::hub_sync::SyncEngine::default(),
            hub_cover_etags: std::collections::BTreeMap::new(),
            hub_inflight: false,
            hub_resync_pending: false,
            hub_seq: 0,
            hub_persist_epoch: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            classic_apps: None,
            classic: None,
            native_epoch: 0,
            library_reads: Default::default(),
            library_jobs: Default::default(),
            internet_polls: Default::default(),
            native_seq: 0,
            interrupted_native_seq: 0,
            action_seq: 0,
            session_seq: 0,
            error: None,
            away_advice: None,
            checking: false,
            polling: false,
            last_poll: None,
            poll_seq: 0,
            info_seq: 0,
            paired_poll_seq: 0,
            background_poll: None,
            asked_poll: None,
            asked_again: false,
            announced: Vec::new(),
            announced_left: 0,
            passed_on: false,
            strangers: Arc::default(),
            instead_of: None,
            renewed: false,
            recheck_until: None,
            pinned_check: false,
            via_remote: None,
            internet_read: None,
            networks_epoch: 0,
            foundation_probe: None,
            probing_foundation: false,
        });
        id
    }

    /// Clears the last addresses read when a provider membership on this device came online, so
    /// the next poll on the PC's network reads its reply again.
    fn sync_overlay_epoch(&mut self) {
        let now = rubylight_traverse::overlay::online_epoch();
        if now == self.overlay_epoch {
            return;
        }
        self.overlay_epoch = now;
        for host in &mut self.list {
            host.internet_read = None;
        }
    }

    /// Starts polling every due host; returns `true` when at least one host started polling.
    pub fn poll_tracked(&mut self, shown: bool, waking: Option<u64>) -> bool {
        self.sync_overlay_epoch();
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        self.update_discovery_state();
        if self.identity.is_none() {
            return false;
        }
        let now = Instant::now();
        let due = self.due(now, shown, waking);
        let mut started = self.check_waking_lan(now, waking);
        if shown {
            self.keep_searching(now);
        }
        for id in due {
            if self.get(id).is_some() {
                self.start_poll(id, Lane::Background);
                started = true;
            }
        }
        started
    }

    pub fn get(&self, id: u64) -> Option<&Host> {
        self.list.iter().find(|h| h.id == id)
    }

    /// How many PCs are paired now that `id` has just paired: its last answer may still be the one
    /// from before the pairing, which said it was not.
    pub fn paired_with(&self, id: u64) -> usize {
        self.list
            .iter()
            .filter(|h| h.id == id || h.paired())
            .count()
    }

    /// The poll of the PC in flight, if one is.
    pub fn polling_seq(&self, id: u64) -> Option<u64> {
        self.get(id)
            .filter(|host| host.polling)
            .map(|host| host.poll_seq)
    }

    /// Once poll `seq` (or a later one) ended: the reason the PC gave for this device's latest
    /// failed stream, empty when nothing went wrong there, `Some(None)` when it could not be asked.
    /// `None` while the poll is still out.
    pub fn failure_after(&self, id: u64, seq: u64) -> Option<Option<String>> {
        let Some(host) = self.get(id) else {
            return Some(None);
        };
        (host.info_seq >= seq).then(|| {
            host.info
                .as_ref()
                .filter(|_| host.error.is_none())
                .map(|info| info.last_failure.clone().unwrap_or_default())
        })
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Host> {
        self.list.iter_mut().find(|h| h.id == id)
    }

    pub fn records(&self) -> Vec<HostRecord> {
        self.list
            .iter()
            .filter(|h| h.record.manual || h.record.server_certificate.is_some())
            .filter(|h| h.instead_of.is_none())
            .map(|h| h.record.clone())
            .collect()
    }

    /// Opens an invite on a thread: the PC is reached over the internet (or local network), paired
    /// as a guest and added (or updated) once [`Event::Invited`] comes back. For v2 invites,
    /// [`Event::InviteCode`] carries the 6-digit visual code while the PC owner confirms.
    pub fn redeem_invite(&mut self, link: ParsedInvite) {
        // Anyone can write a link that names a PC of this list: one paired with another
        // certificate than the link's is not what the link leads to, and is neither asked nor
        // changed. Nothing is sent, so the invite is not spent either.
        if self.invite_claims_known_pc(link.unique_id(), &link.cert_sha256()) {
            eprintln!("nightjar: an invite names a known PC with another certificate; not opened");
            let _ = self.sender.send(Event::Invited {
                result: Err(tr(INVITE_KNOWN_PC).to_owned()),
                id: None,
            });
            (self.waker)();
            return;
        }
        self.use_saved_identity();
        let Some(identity) = self.identity.clone() else {
            let _ = self.sender.send(Event::Invited {
                result: Err(tr(
                    "Nightjar has no client identity yet. Restart Nightjar and try again.",
                )
                .to_owned()),
                id: None,
            });
            (self.waker)();
            return;
        };
        let mut known_lan: Vec<IpAddr> = Vec::new();
        let mut direct: Vec<std::net::SocketAddr> = Vec::new();
        for h in self
            .list
            .iter()
            .filter(|h| h.record.unique_id == link.unique_id())
        {
            let port = if h.record.http_port == 0 {
                DEFAULT_HTTP_PORT
            } else {
                h.record.http_port
            };
            for raw in std::iter::once(h.record.address.as_str())
                .chain(h.record.other_addresses.iter().map(String::as_str))
            {
                if let Ok(ip) = raw.parse::<IpAddr>() {
                    if !known_lan.contains(&ip) {
                        known_lan.push(ip);
                    }
                    let sock = std::net::SocketAddr::new(ip, port);
                    if !direct.contains(&sock) {
                        direct.push(sock);
                    }
                }
            }
        }
        let selected = self.selection(None, link.unique_id());
        let code_tx = self.sender.clone();
        let code_wake = self.waker.clone();
        self.spawn("invite", move || {
            let now = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let result = nightjar_core::invite::redeem_pending_with_code(
                &link,
                &known_lan,
                &direct,
                identity,
                &device_name(),
                now,
                move |code| {
                    let _ = code_tx.send(Event::InviteCode(code.to_owned()));
                    (code_wake)();
                },
            )
            .map(Box::new);
            Some(selected.checked(Event::Invited { result, id: None }))
        });
    }

    /// Whether a PC of the list has `unique_id` and is paired with a certificate other than the
    /// one that hashes to `certificate`.
    fn invite_claims_known_pc(&self, unique_id: &str, certificate: &[u8; 32]) -> bool {
        // Invites carry no selected local service. A shared ID or a literal
        // ID colliding with a sibling key cannot choose a recipient.
        self.list.iter().any(|h| {
            let r = &h.record;
            (r.unique_id == unique_id && r.server_id() != unique_id)
                || (r.server_id() == unique_id
                    && (r.unique_id != unique_id || pins_another(r, certificate)))
        })
    }

    /// A PC paired from an invite: updates the PC with that ID, or adds it. Its address is where
    /// it answered; a punched path's loopback end finds the PC through the tunnel again. A PC of
    /// the list that is paired with another certificate stays as it is: the invite proved its own
    /// certificate, not that it is that PC.
    fn apply_invite(&mut self, redeemed: &nightjar_core::invite::Redeemed) -> Result<u64, String> {
        let proved = nightjar_core::http::certificate_sha256(&redeemed.server_certificate_pem).ok();
        if proved.is_none_or(|certificate| {
            self.invite_claims_known_pc(&redeemed.unique_id, &certificate)
        }) {
            eprintln!(
                "nightjar: an invite paired a PC that a known PC with another certificate already is; not kept"
            );
            return Err(tr(INVITE_KNOWN_PC).to_owned());
        }
        let known = self
            .list
            .iter()
            .position(|h| h.record.unique_id == redeemed.unique_id);
        let id = match known {
            Some(at) => {
                let host = &mut self.list[at];
                let (address, port) = (redeemed.address.ip().to_string(), redeemed.address.port());
                let record = &mut host.record;
                // An earlier invite may have saved no address at the PC's home.
                let home = !record.address.is_empty() && !away_address(record, &record.address);
                if redeemed.address.ip().is_loopback() {
                    if record.address.is_empty() {
                        record.address = address;
                        record.http_port = port;
                    } else if record.pinned_address.is_none() {
                        // The poll uses this port even for the tunnel, while
                        // the saved LAN address remains the first candidate.
                        record.http_port = port;
                    }
                } else {
                    record.http_port = port;
                    if redeemed.path == InternetPath::Lan {
                        move_to(record, &address);
                    } else if !home {
                        record.set_primary_endpoint(&address, port);
                        record.address = address;
                    } else if record.pinned_address.is_none() {
                        // Both are kept, and polls ask at home first. Until the next one requests
                        // go where the PC has just answered.
                        if redeemed.path == InternetPath::MappedIpv4 {
                            record.set_remote_endpoint(address.clone(), port);
                        } else if !record.other_addresses.contains(&address) {
                            record.other_addresses.push(address.clone());
                            nightjar_policy::hosts::drop_former_addresses(
                                &mut record.other_addresses,
                                |_| false,
                            );
                        }
                        host.via_remote = Some(address);
                    }
                }
                // Ignore older reads, including the previous internet-play
                // reply. Their completions can no longer release the busy
                // flags. Retain the Hub outbox for the next full refresh.
                host.invalidate_identity();
                host.native.loading = false;
                host.native.full_at = None;
                host.hub_inflight = false;
                host.hub_persist_epoch
                    .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                host.record.server_certificate = Some(redeemed.server_certificate_pem.clone());
                host.record.internet_play = Some(redeemed.reply.clone());
                host.record.https_port = redeemed.https_port;
                host.apps = Apps::NotLoaded;
                crate::logfile::add_secrets(&host.record);
                host.id
            }
            None => self.insert(HostRecord {
                unique_id: redeemed.unique_id.clone(),
                name: redeemed.name.clone(),
                address: redeemed.address.ip().to_string(),
                http_port: redeemed.address.port(),
                https_port: redeemed.https_port,
                server_certificate: Some(redeemed.server_certificate_pem.clone()),
                internet_play: Some(redeemed.reply.clone()),
                manual: true,
                ..Default::default()
            }),
        };
        // A LAN renewal also replaces the old device credentials. Retire
        // only after acceptance and never wait for listener shutdown here.
        if let Some(old) = nightjar_core::internet::retire_for_invite(&redeemed.unique_id) {
            self.run_on(id, Lane::Asked, move || {
                old.stop();
                None
            });
        }
        // The temporary path has closed. Try this device's own punched
        // path on the first poll, including when renewing a saved LAN PC.
        if redeemed.path == InternetPath::Punched
            && let Some(host) = self.get_mut(id)
        {
            host.reach = Reach::Offline;
        }
        // The library opens on this PC next: it is being checked, not found to be unreachable.
        self.check_now(id);
        Ok(id)
    }

    /// Adds a host by address and checks it at once. Returns its ID. No port is the default one,
    /// as a PC is an address and a port: a PC listed there under another port is another PC. A PC
    /// that was not asked yet since Nightjar started is taken to be there.
    pub fn add_manual(&mut self, address: &str, port: Option<u16>) -> u64 {
        self.add_at(address, port, |h, answers| {
            answers || h.reach == Reach::Unknown
        })
    }

    /// [`Self::add_manual`] for an address typed just now: only a PC that answers there claims it.
    /// Without a port, the ports a Rubylight takes beside another host are asked too.
    pub fn add_typed(&mut self, address: &str, port: Option<u16>) -> u64 {
        match port {
            None => self.add_typed_beside(address, None),
            port => self.add_at(address, port, |_, answers| answers),
        }
    }

    /// [`Self::add_manual`] at the address of a pairing link, which names its PC's certificate and
    /// ID. A PC listed there with others was set up again or has left, so the link's PC gets a card
    /// of its own, unless the paired one has just answered there.
    pub fn add_linked(&mut self, link: &PairingUri) -> u64 {
        self.add_at(&link.host, Some(link.port), |h, answers| {
            if h.record.server_certificate.is_some() {
                answers
                    || (h.reach == Reach::Unknown && !pins_another(&h.record, &link.cert_sha256))
            } else {
                (link.unique_id.is_empty() || h.record.server_id() == link.unique_id)
                    && (answers || h.reach == Reach::Unknown)
            }
        })
    }

    /// `claims`: whether a listed PC of this address is the one that is added, by itself and by
    /// whether it answered there last.
    fn add_at(
        &mut self,
        address: &str,
        port: Option<u16>,
        claims: impl Fn(&Host, bool) -> bool,
    ) -> u64 {
        let wanted = http_port(port.unwrap_or(DEFAULT_HTTP_PORT));
        let here = |h: &Host| {
            h.record.address.eq_ignore_ascii_case(address)
                || h.record
                    .other_addresses
                    .iter()
                    .any(|a| a.eq_ignore_ascii_case(address))
                || h.record
                    .pinned_address
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(address))
                || h.record
                    .remote_address
                    .as_deref()
                    .is_some_and(|a| a.eq_ignore_ascii_case(address))
        };
        // A known PC may have left the address: the router gave it to another PC, or this is
        // another network with the same addresses. Then the answer says which PC was added.
        let there = |h: &Host| {
            let answers =
                h.reach == Reach::Online && h.connect_address().eq_ignore_ascii_case(address);
            h.record.unique_id.is_empty() || claims(h, answers)
        };
        let listed = self
            .list
            .iter()
            .filter(|h| here(h) && http_port(h.record.http_port) == wanted)
            .min_by_key(|h| !there(h))
            .map(|h| (h.id, there(h)));
        if let Some((id, true)) = listed {
            if let Some(host) = self.get_mut(id) {
                host.record.manual = true;
            }
            self.poll_one(id);
            return id;
        }
        let id = self.insert(HostRecord {
            address: address.to_owned(),
            http_port: port.unwrap_or(DEFAULT_HTTP_PORT),
            manual: true,
            ..Default::default()
        });
        if let Some(host) = self.get_mut(id) {
            host.instead_of = listed.map(|(known, _)| known);
        }
        // A PC added by its LAN address gets this network's WAN address too (Moonlight V+ PC).
        if address.parse::<Ipv4Addr>().is_ok_and(|a| a.is_private()) {
            self.find_remote_address(id);
        }
        self.poll_one(id);
        id
    }

    /// Names a PC on this device only. The PC's own name (or nothing) brings its name back.
    pub fn rename(&mut self, id: u64, alias: &str) -> bool {
        let Some(host) = self.get_mut(id) else {
            return false;
        };
        let given = alias.trim();
        let own = given == host.record.name || given == host.record.address;
        host.record.set_alias(if own { "" } else { alias });
        crate::logfile::add_secrets(&host.record);
        true
    }

    /// Keeps the MACs the user added to wake the PC by. False for an unknown PC.
    pub fn set_own_wake_macs(&mut self, id: u64, macs: Vec<String>) -> bool {
        let Some(host) = self.get_mut(id) else {
            return false;
        };
        host.record.own_wake_macs = macs;
        true
    }

    /// Pins the PC to one of its known addresses (`Some`), which then is the only one polled and
    /// streamed to, or brings back the automatic pick (`None`), as Moonlight V+ PC's
    /// `pinAddress` and `resetToAutomaticAddress`. False for an unknown PC or address.
    pub fn pin_address(&mut self, id: u64, address: Option<&str>) -> bool {
        let Some(index) = self.list.iter().position(|h| h.id == id) else {
            return false;
        };
        let mut record = self.list[index].record.clone();
        let previous = http_port(record.http_port);
        record.set_pinned_endpoint(address, previous);
        if let Some(ep) = &record.pinned_endpoint {
            if !record.unique_id.is_empty()
                && self.list.iter().any(|other| {
                    other.id != id
                        && other.record.server_id() == record.server_id()
                        && other.target().owns(&ep.address, ep.port)
                })
            {
                return false;
            }
            if record.address != ep.address {
                let Some(at) = record.other_addresses.iter().position(|a| a == &ep.address) else {
                    return false;
                };
                std::mem::swap(&mut record.address, &mut record.other_addresses[at]);
            }
            if ep.port != previous {
                record.http_port = ep.port;
                record.https_port = 0;
            }
            self.list[index].announced.clear();
        }
        self.list[index].record = record;
        true
    }

    /// Whether PC `new` has yet to say which network adapters it has, which [`Self::take_over`]
    /// compares with those of `old`. It says so in the first full read after pairing.
    pub fn adapters_unread(&self, old: u64, new: u64) -> bool {
        let known = |id| self.get(id).is_some_and(|h| !h.record.wake_macs.is_empty());
        // One that answered without offering them never will.
        let offered = self
            .get(new)
            .and_then(|h| h.native.capabilities.as_ref())
            .is_none_or(|c| c.capabilities.features.iter().any(|f| f == feature::WAKE));
        known(old) && !known(new) && offered
    }

    /// Whether PC `id` answers right now where `old` was. A card added there that nobody answered
    /// for can stand for a PC that only used the address once.
    pub fn answers_at_address_of(&self, id: u64, old: u64) -> bool {
        let (Some(pc), Some(old)) = (self.get(id), self.get(old)) else {
            return false;
        };
        pc.reach == Reach::Online
            && pc
                .connect_address()
                .eq_ignore_ascii_case(&old.record.address)
    }

    /// Gives PC `new` what the user chose for `old`, when both have one name and something else
    /// answers where `old` was: it is that PC, set up again. Their keys in the saved lists, or None
    /// when it may be another PC, as one with other network adapters is.
    pub fn take_over(&mut self, old: u64, new: u64) -> Option<(String, String)> {
        let gone = self.get(old).filter(|h| {
            h.id != new
                && h.reach == Reach::Offline
                && h.error.as_deref() == Some(ANOTHER_PC_ANSWERS)
        })?;
        let before = gone.record.clone();
        let host = self
            .get_mut(new)
            .filter(|h| !before.name.is_empty() && h.record.name == before.name)
            .filter(|h| {
                let (was, is) = (&before.wake_macs, &h.record.wake_macs);
                was.is_empty()
                    || is.is_empty()
                    || is
                        .iter()
                        .any(|mac| was.iter().any(|w| w.eq_ignore_ascii_case(mac)))
            })?;
        let now = &mut host.record;
        now.alias = now.alias.take().or(before.alias);
        now.launch_monitor = now.launch_monitor.take().or(before.launch_monitor);
        now.pace = now.pace.take().or(before.pace);
        now.settings = now.settings.take().or(before.settings);
        for (key, settings) in before.app_settings {
            now.app_settings.entry(key).or_insert(settings);
        }
        now.merge_controller_maps(before.controller_maps);
        for (key, profile) in before.app_profiles {
            now.app_profiles.entry(key).or_insert(profile);
        }
        now.quit_on_leave.extend(before.quit_on_leave);
        if now.own_wake_macs.is_empty() {
            now.own_wake_macs = before.own_wake_macs;
        }
        crate::logfile::add_secrets(now);
        Some((before.unique_id, now.unique_id.clone()))
    }

    pub fn load_wake_relay_keys(&mut self, dir: &std::path::Path) {
        self.wake_relay_keys = wake_relay::KeysStore::open(dir);
    }

    pub fn remove(&mut self, id: u64) {
        if self
            .wake_cancel
            .as_ref()
            .is_some_and(|(hid, ..)| *hid == id)
        {
            self.cancel_wake();
        }
        let uid = self.get(id).map(|h| h.record.unique_id.clone());
        for host in self.list.iter().filter(|h| h.id == id) {
            host.internet_polls.cancel();
            nightjar_core::internet::end_beside(&host.record.unique_id);
            host.hub_persist_epoch
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            if let Some(dir) = self.store_dir.as_deref()
                && !host.record.unique_id.is_empty()
            {
                hub_cache::clear_host_cache(dir, &host.record.unique_id);
            }
        }
        self.fail_pending_pair(id, PAIR_UNVERIFIED);
        self.list.retain(|h| h.id != id);
        self.link_claims.remove(&id);
        self.merged_into.retain(|&k, &mut v| k != id && v != id);
        self.drop_workers(id);
        if let Some(uid) =
            uid.filter(|u| !u.is_empty() && !self.list.iter().any(|h| h.record.unique_id == *u))
        {
            self.wake_relay_keys.forget(&uid);
        }
    }

    /// Follows any `unique_id` merges so an old host ID resolves to the surviving PC record.
    pub fn canonical_id(&self, mut id: u64) -> u64 {
        for _ in 0..8 {
            let Some(&next) = self.merged_into.get(&id) else {
                break;
            };
            id = next;
        }
        id
    }

    /// The poll of a PC added by a listed one's address is over. One that answered is a PC of its
    /// own by now, or was merged into its record. With no answer it can only mean the listed PC.
    /// `met` is the server ID that was read there, if any. True when the saved hosts changed.
    pub(super) fn settle_added(&mut self, id: u64, answered: bool, met: &str) -> bool {
        let Some(known) = self.get_mut(id).and_then(|h| h.instead_of.take()) else {
            return false;
        };
        if answered || self.get(known).is_none() {
            return true;
        }
        let another = self.get(id).and_then(|h| h.error.as_deref()) == Some(ANOTHER_PC_ANSWERS);
        self.remove(id);
        self.record_merge(id, known);
        if let Some(host) = self.get_mut(known) {
            host.record.manual = true;
            host.renewed = another && !met.is_empty() && host.record.server_id() == met;
        }
        self.poll_one(known);
        true
    }

    /// Whether PC `id` answers with a new certificate, so that only a new pairing brings it back.
    pub fn renewed(&self, id: u64) -> bool {
        self.get(id)
            .is_some_and(|h| h.renewed && h.reach == Reach::Offline)
    }

    /// Records that `gone` was merged into `keep`, updating any transitive chain.
    pub(super) fn record_merge(&mut self, gone: u64, keep: u64) {
        for target in self.merged_into.values_mut() {
            if *target == gone {
                *target = keep;
            }
        }
        self.merged_into.insert(gone, keep);
    }
}

struct HostFactsSource {
    facts: bool,
    art: bool,
}

impl nightjar_desktop_ui::hosts_model::FactsSource for HostFactsSource {
    fn offers_facts(&self) -> bool {
        self.facts
    }
    fn offers_art(&self) -> bool {
        self.art
    }
    fn cached(&self, _key: &str) -> Option<nightjar_policy::game_info::cache::Facts> {
        None
    }
}

impl Hosts {
    /// Applies mutations written by `ui::demo::{fill, covers}` onto `self`.
    #[cfg(feature = "demo-library")]
    pub fn apply_ui_demo(&mut self, view: nightjar_desktop_ui::hosts_model::Hosts) {
        self.facts = view.facts;
        for model in view.list {
            if let Some(host) = self.get_mut(model.id) {
                host.record = model.record;
                host.reach = model.reach;
                host.info = model.info;
                host.apps = model.apps;
                host.art = model.art;
                host.hero_art = model.hero_art;
                host.card_art = model.card_art;
                host.art_versions = model.art_versions;
                host.hero_art_versions = model.hero_art_versions;
                host.art_sized = model.art_sized;
                host.art_retry = model.art_retry;
                host.hero_art_retry = model.hero_art_retry;
                host.native = model.native;
                host.classic_apps = model.classic_apps;
                host.classic = model.classic;
                host.error = model.error;
                host.checking = model.checking;
                host.via_remote = model.via_remote;
            }
        }
    }

    /// UI-crate view of the hosts list and cached game facts.
    pub fn ui_view(&self) -> nightjar_desktop_ui::hosts_model::Hosts {
        let mut out = nightjar_desktop_ui::hosts_model::Hosts::without_discovery(
            Vec::new(),
            self.waker.clone(),
        );
        out.discovering = self.discovering;
        out.has_identity = self.identity.is_some();
        out.facts = Arc::clone(&self.facts);
        out.facts_asked = Arc::clone(&self.facts_asked);
        out.store_lookup = self.store_lookup;
        out.igdb_lookup = self.igdb_lookup.clone();
        out.igdb_missing = Arc::clone(&self.igdb_missing);
        out.automatic_art = self
            .automatic
            .as_ref()
            .map(|a| (a.host, a.app, a.art.clone()));
        out.set_facts_source(Some(Arc::new(HostFactsSource {
            facts: self.facts_offered(),
            art: self.art_offered(),
        })));
        out.list = self
            .list
            .iter()
            .map(|host| {
                let mut view = host.ui_view();
                view.chosen = Arc::clone(&self.chosen);
                let workspaces = self.offers_workstation_workspaces(host.id);
                view.native.work_offered = workspaces || self.offers_workstation_control(host.id);
                if !workspaces {
                    view.native.workspace = None;
                }
                view
            })
            .collect();
        out
    }

    pub fn load_apps(&mut self, id: u64) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get_mut(id) else {
            return;
        };
        if matches!(host.apps, Apps::Loading) {
            return;
        }
        host.apps = Apps::Loading;
        let epoch = host.native_epoch;
        let record = host.record.clone();
        let address = host.connect_address().to_owned();
        let read = host.library_reads.begin();
        let capabilities = host
            .info
            .as_ref()
            .map(|i| i.capabilities.clone())
            .unwrap_or(nightjar_core::http::HostCapabilities::UNKNOWN);
        let selection = self.selection(self.get(id), record.server_id());
        let others: Vec<_> = self
            .list
            .iter()
            .filter(|h| h.id != id)
            .map(Host::target)
            .collect();
        self.spawn("applist", move || {
            use nightjar_core::hosts::library::LibraryTarget;
            use nightjar_policy::hosts::{CandidateSlot, ProbeCandidate};
            let mut moved = None;
            let result = (|| {
                let cert = record
                    .server_certificate
                    .as_deref()
                    .ok_or(nightjar_core::http::Error::NotPaired)
                    .and_then(pem_decode_certificate)?;
                let pool = pairing::shared_pool_for(&identity);
                pool.set_device_name(device_name());
                let port = http_port(record.http_port);
                let reply = read.load(
                    LibraryTarget {
                        pool: &pool,
                        server: record.server_id(),
                        cert: &cert,
                        current: ProbeCandidate {
                            slot: CandidateSlot::Local,
                            address,
                            port,
                            https_port: record.https_port,
                        },
                        pinned: record.pinned_address.is_some(),
                        second_screen: crate::second_screen::this_process(),
                        verify_current: false,
                    },
                    || {
                        poll::poll_addresses_for(&record, poll::internet_enabled_for(&record))
                            .into_iter()
                            .filter(|a| !others.iter().any(|other| other.owns(a, port)))
                            .map(|address| ProbeCandidate {
                                slot: CandidateSlot::Local,
                                address,
                                port,
                                https_port: record.https_port,
                            })
                            .collect()
                    },
                )?;
                let apps = nightjar_core::http::parse_app_list(
                    &reply.xml,
                    reply
                        .info
                        .as_ref()
                        .map_or(&capabilities, |i| &i.capabilities),
                )?;
                moved = reply
                    .moved
                    .zip(reply.info)
                    .map(|(ep, i)| (ep.address, Box::new(i)));
                Ok(apps)
            })()
            .map_err(|e| describe(&e));
            Some(Event::Library {
                selection: Box::new(selection),
                cancel: read.cancel,
                moved,
                id,
                epoch,
                result,
            })
        });
    }

    pub fn quit_app(&mut self, id: u64, target: QuitTarget) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let Some(host) = self.get(id) else {
            return;
        };
        let record = host.connect_record();
        let pending = Arc::new((Mutex::new(false), Condvar::new()));
        self.pending_quits.push(Arc::clone(&pending));
        let guard = QuitGuard(pending);
        self.spawn("cancel", move || {
            let _guard = guard;
            let result = target.map_err(|e| describe(&e)).and_then(|game| {
                let client = client_for(&identity, &record, &record.address)?;
                match client.cancel_game(game.as_ref()) {
                    Ok(true) => Ok(()),
                    Ok(false) => Err(en("The PC declined to quit the app.").into()),
                    Err(nightjar_core::http::Error::Status { code: 599, .. }) => {
                        Err(QUIT_OTHER_DEVICE.into())
                    }
                    Err(e) => Err(describe(&e)),
                }
            });
            Some(Event::Quit { id, result })
        });
    }

    /// Whether any `/cancel` quit request is still in flight.
    pub(crate) fn has_pending_quits(&mut self) -> bool {
        self.pending_quits
            .retain(|p| !*p.0.lock().unwrap_or_else(|e| e.into_inner()));
        !self.pending_quits.is_empty()
    }

    /// Waits up to `timeout` for any in-flight `/cancel` quit requests to finish before exit.
    pub(crate) fn wait_quits(&mut self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        for pending in self.pending_quits.drain(..) {
            let (lock, cvar) = &*pending;
            let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
            while !*done {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let (guard, result) = cvar
                    .wait_timeout(done, remaining)
                    .unwrap_or_else(|e| e.into_inner());
                done = guard;
                if result.timed_out() && !*done {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
