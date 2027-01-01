//! Per-PC state (`Host`), native-read payloads (`NativeRead`), address selection and UI snapshot conversion.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nightjar_core::http::native_api::library::Library;
use nightjar_core::http::native_api::session::Session;
use nightjar_core::http::{
    Feature, HostUpdate, NativeCapabilities, NativeLibrary, PairingRequest, ServerInfo,
};

use super::{
    Apps, Art, Native, PAIR_IN_GAME, PAIR_OFFLINE, POLL_INTERVAL, RECHECK_INTERVAL,
    RECHECK_LIBRARY_INTERVAL, Reach, internet_reply,
};
use crate::config::HostRecord;

/// One successful native read.
pub struct NativeRead {
    pub(super) capabilities: Option<NativeCapabilities>,
    pub(super) library: Option<NativeLibrary>,
    pub(super) session: Result<Session, String>,
    /// The PC's wake targets (`wol::targets`) to keep in place of the stored ones: empty for a
    /// PC without `wake`; None when they were not read, or the read failed (those adapters
    /// still belong to the PC).
    pub(super) wake: Option<(Vec<String>, Vec<String>)>,
    /// `GET /wake/relay` where the PC offers away wake relay; `None` when not read this pass.
    pub(super) wake_relay: Option<super::wake_relay::WakeRelaySync>,
    /// `GET /update` where the PC lists `update`; None when it does not, or the read failed.
    pub(super) update: Option<HostUpdate>,
    /// `GET /pairing/requests` where this device may approve; empty otherwise, or when the read failed.
    pub(super) pairing_requests: Vec<PairingRequest>,
    /// `GET /workstation/status` where the PC lists `workstation.control.v1`; `None` when not offered.
    pub(super) workstation_status:
        Option<Result<nightjar_core::http::native_api::workstation::Status, String>>,
}

pub struct Host {
    pub id: u64,
    pub record: HostRecord,
    pub reach: Reach,
    pub info: Option<ServerInfo>,
    pub apps: Apps,
    pub(crate) library_reads: nightjar_core::hosts::library::Library,
    /// Each queued or running library or cover job holds a clone until it finishes or is dropped.
    pub(super) library_jobs: Arc<()>,
    pub art: Arc<HashMap<i32, Art>>,
    /// Wide hero key art fetched when `artwork.hero.is_some()` (or cached from SteamGridDB).
    pub hero_art: Arc<HashMap<i32, Art>>,
    /// Small copies of it for wide cards.
    pub card_art: nightjar_desktop_ui::hosts_model::CardArt,
    /// The cover version each `art` entry was asked for (empty for classic box art).
    pub(super) art_versions: Arc<HashMap<i32, String>>,
    /// The artwork version each `hero_art` entry was asked for.
    pub(super) hero_art_versions: Arc<HashMap<i32, String>>,
    /// The pixels per point each cover that was made smaller was sized for; a cover kept at its
    /// own size is not in it.
    pub(super) art_sized: Arc<HashMap<i32, f32>>,
    /// When each cover whose download failed may be asked for again; its `art` is `Missing` till then.
    pub(super) art_retry: Arc<HashMap<i32, Instant>>,
    /// When each hero art whose download failed may be asked for again.
    pub(super) hero_art_retry: Arc<HashMap<i32, Instant>>,
    pub native: Native,
    pub(super) hub_engine: nightjar_policy::hub_sync::SyncEngine,
    pub(super) hub_cover_etags: BTreeMap<u32, String>,
    pub(super) hub_inflight: bool,
    pub(super) hub_resync_pending: bool,
    pub(super) hub_seq: u64,
    pub(super) hub_persist_epoch: Arc<AtomicU64>,
    /// The last app list of a PC without the native library, as saved for Home (live or from an
    /// earlier run), and the same as a library with the running app marked ([`Host::library`]).
    pub classic_apps: Option<Arc<crate::config::ClassicApps>>,
    pub classic: Option<Arc<Library>>,
    /// Unpairing or changing PCs invalidates both native reads and app lists in flight.
    pub(super) native_epoch: u64,
    /// Direct probes can outlive the credentials they would use for a tunnel.
    pub(super) internet_polls: nightjar_core::hosts::poll::PollCancel,
    /// Counts native reads and actions, in the order they started or landed.
    pub(super) native_seq: u64,
    /// Reads started through this number belong to a connection the PC has since lost.
    pub(super) interrupted_native_seq: u64,
    /// `native_seq` when the last session action landed: older reads carry an older session.
    pub(super) action_seq: u64,
    /// The newest read whose session was taken in.
    pub(super) session_seq: u64,
    pub error: Option<String>,
    /// What to do about the PC while it is offline and this device is on another network.
    pub(super) away_advice: Option<nightjar_policy::away::Advice>,
    /// A check the user asked for (Try again, Check again) runs: the card says Checking… until
    /// the PC answers or the check fails.
    pub checking: bool,
    pub(super) polling: bool,
    pub(super) last_poll: Option<Instant>,
    /// Polls started, and the newest one whose answer was taken in: an older answer that lands
    /// later (two polls overlap after a quit) must not bring back a state the PC has left.
    pub(super) poll_seq: u64,
    pub(super) info_seq: u64,
    /// The last poll of this card that confirmed the pairing. A merged sighting can advance
    /// `info_seq` without any poll of this card having answered.
    pub(super) paired_poll_seq: u64,
    /// The background poll out, if one is: a second one never queues behind it.
    pub(super) background_poll: Option<u64>,
    /// The asked poll out, if one is; `asked_again` when another was asked for meanwhile, which
    /// starts once it answers instead of queueing behind it.
    pub(super) asked_poll: Option<u64>,
    pub(super) asked_again: bool,
    /// Latest mDNS hints, accumulated across partial replies until the first
    /// serverinfo identifies this PC. Never saved as a group.
    pub(super) announced: Vec<String>,
    /// How many more answers from other addresses leave [`Self::announced`] as it is.
    pub(super) announced_left: u8,
    /// Another PC's check sent the hints here, which then go no further.
    pub(super) passed_on: bool,
    /// Who was met at announced addresses. A check ends with the first good answer, so the next
    /// one takes in who came too late for it.
    pub(super) strangers: Arc<Mutex<Vec<super::Stranger>>>,
    /// The listed PC that was known by the address this one was added by. Nobody knows yet whether
    /// it is that PC or another one, so it is not saved, and it goes if nothing answers.
    pub(super) instead_of: Option<u64>,
    /// "Pair again" found this very PC at its address, with another certificate than the saved
    /// one. The next pairing asks it without that pin, which stays until the PIN was right.
    pub(super) renewed: bool,
    /// Until then the PC is polled every second (see `RECHECK_WINDOW`).
    pub(super) recheck_until: Option<Instant>,
    /// A plain HTTP answer for this paired PC was taken in for its address only: ask it again over
    /// pinned HTTPS (`Hosts::drain` starts that poll).
    pub(super) pinned_check: bool,
    /// The remote address, when the last poll reached the PC only there (this device is away
    /// from the PC's network), or a link-local one. Never saved: the address the PC is stored under stays its own.
    pub(super) via_remote: Option<String>,
    /// Whether a paired Sunshine-family PC has Foundation Sunshine's bandwidth test, asked once
    /// (`/api/network/capabilities`); None until it answered.
    pub(super) foundation_probe: Option<bool>,
    pub(super) probing_foundation: bool,
    /// When the PC's internet play reply was last asked for on its network; None until then.
    pub(super) internet_read: Option<Instant>,
    /// The PC's last private-networks online counter, so a change asks for its addresses again.
    pub(super) networks_epoch: u64,
}

impl Host {
    pub(crate) fn library_busy(&self) -> bool {
        matches!(self.apps, Apps::Loading)
            || self.hub_inflight
            || Arc::strong_count(&self.library_jobs) > 1
    }

    pub(super) fn invalidate_identity(&mut self) {
        self.paired_poll_seq = 0;
        self.native_epoch += 1;
        self.library_reads.cancel();
        std::mem::take(&mut self.internet_polls).cancel();
        nightjar_core::internet::end_beside(&self.record.unique_id);
    }

    pub(super) fn reset_hub_state(&mut self) {
        self.hub_engine = nightjar_policy::hub_sync::SyncEngine::default();
        self.hub_cover_etags.clear();
        self.hub_inflight = false;
        self.hub_resync_pending = false;
        self.hub_seq = self.hub_seq.wrapping_add(1);
        self.hub_persist_epoch.fetch_add(1, Ordering::AcqRel);
        self.native.hub = Default::default();
    }

    /// Whether requests go to the PC's remote address, not to one in this network.
    pub(super) fn is_afar(&self) -> bool {
        let via = self.via_remote.as_deref();
        via.is_some_and(|a| !nightjar_policy::hosts::is_link_local(a))
    }

    /// The address requests and streams go to: the remote or link-local address while only it
    /// answers, else the PC's own.
    pub fn connect_address(&self) -> &str {
        match self.via_remote.as_deref() {
            Some(remote) if self.record.pinned_address.is_none() => remote,
            _ => &self.record.address,
        }
    }

    /// How this device reaches the PC right now, for the PC's page: the local network, IPv6, a
    /// forwarded port or a punched path. None while it is not reached.
    pub fn path(&self) -> Option<nightjar_core::internet::InternetPath> {
        if self.reach != Reach::Online {
            return None;
        }
        use nightjar_policy::hosts::literal_ip;
        let address = literal_ip(self.connect_address())?;
        let lan: Vec<IpAddr> = std::iter::once(&self.record.address)
            .chain(&self.record.other_addresses)
            .filter_map(|a| literal_ip(a))
            .collect();
        let info = internet_reply(&self.record);
        let path = nightjar_core::internet::path_for_host(
            Some(&self.record.unique_id),
            address,
            &lan,
            info.as_ref(),
        );
        // An address that is neither the PC's own nor from its reply is the remote one.
        if self.is_afar() && path == nightjar_core::internet::InternetPath::Lan {
            return Some(nightjar_core::internet::InternetPath::MappedIpv4);
        }
        Some(path)
    }

    /// Whether Test speed runs here: Rubylight's PyroWave test, or Foundation Sunshine's where
    /// the PC said it has one. Stock Sunshine, Apollo and Vibepollo have neither.
    pub fn bandwidth_test(&self) -> bool {
        self.info.as_ref().is_some_and(|i| {
            i.capabilities.has(Feature::PyroWaveBandwidthProbe)
                || (crate::network_test::has_foundation_probe(i)
                    && self.foundation_probe == Some(true))
        })
    }

    /// The record with [`Host::connect_address`] as its address, for a request or a stream.
    pub fn connect_record(&self) -> HostRecord {
        let mut record = self.record.clone();
        record.address = self.connect_address().to_owned();
        record
    }

    /// How long to leave the PC alone between polls at `now`.
    pub(super) fn poll_interval(&self, now: Instant) -> Duration {
        if self.recheck_until.is_some_and(|until| now < until) {
            RECHECK_INTERVAL
        } else {
            POLL_INTERVAL
        }
    }

    /// In the recheck window and the library was not read for `RECHECK_LIBRARY_INTERVAL`.
    pub(super) fn library_recheck_due(&self, now: Instant) -> bool {
        self.recheck_until.is_some_and(|until| now < until)
            && self
                .native
                .full_at
                .is_none_or(|t| now.saturating_duration_since(t) >= RECHECK_LIBRARY_INTERVAL)
    }

    pub fn paired(&self) -> bool {
        self.record.server_certificate.is_some() && self.info.as_ref().is_none_or(|i| i.paired)
    }

    pub(crate) fn answered_after(&self, seq: u64) -> bool {
        self.info_seq > seq
    }

    pub fn latest_poll(&self) -> crate::open_play::Poll {
        crate::open_play::Poll {
            seq: self.poll_seq,
            paired: self.poll_seq != 0
                && self.paired_poll_seq == self.poll_seq
                && self.reach == Reach::Online
                && self.paired(),
        }
    }

    /// Whether the PC asks the player itself before a start replaces the running app.
    pub fn confirms_replacement(&self) -> bool {
        self.info
            .as_ref()
            .is_some_and(|i| i.capabilities.has(Feature::HostConfirmsReplacement))
    }

    /// The PC speaks the native API now, or did when its library was saved.
    pub fn native_api(&self) -> bool {
        self.info
            .as_ref()
            .is_some_and(|i| i.capabilities.has(Feature::NativeApi))
            || (self.info.is_none() && self.native.library.is_some())
    }

    /// Whether the PC can still say which network adapters it has. Only its answer to a paired
    /// device tells: a Rubylight PC hides its native API from others.
    pub fn may_list_adapters(&self) -> bool {
        self.native_api() || !self.info.as_ref().is_some_and(|i| i.paired)
    }

    /// The games Home shows for the PC: its native library, else its app list as a library
    /// ([`crate::console::classic_library`]).
    pub fn library(&self) -> Option<&Library> {
        self.native.library.as_deref().or(self.classic.as_deref())
    }

    /// Takes in the PC's app list as Home keeps it: None drops it. True when it changed and is to
    /// be saved (or forgotten).
    pub(super) fn set_classic_apps(&mut self, apps: Option<crate::config::ClassicApps>) -> bool {
        let changed = self.classic_apps.as_deref() != apps.as_ref();
        self.classic_apps = apps.map(Arc::new);
        self.sync_classic();
        changed
    }

    /// Makes the app list's library again, with the app the PC reports running now (none while
    /// it is away).
    pub(super) fn sync_classic(&mut self) {
        let running = self
            .info
            .as_ref()
            .filter(|_| self.reach == Reach::Online)
            .map(|i| (i.current_game, i.current_game_uuid.as_deref()));
        self.classic = self
            .classic_apps
            .as_deref()
            .map(|apps| Arc::new(crate::console::classic_library(apps, running)));
    }

    pub fn session_reads(&self) -> crate::open_play::SessionReads {
        crate::open_play::SessionReads {
            asked: self.native_seq,
            answered: self.session_seq,
        }
    }

    /// Whether the cover of `app` at `version` has not been asked for yet.
    #[cfg(test)]
    pub fn art_wanted(&self, app: i32, version: &str) -> bool {
        self.ui_view().art_wanted(app, version)
    }

    /// Whether the cover of `app` was given up for room and loads again from its file.
    #[cfg(test)]
    pub fn art_dropped(&self, app: i32) -> bool {
        matches!(self.art.get(&app), Some(Art::Dropped))
    }

    /// Takes a cover asked for at `version` as loading and gives the version it loads at, or
    /// nothing when the cover there is, or the one on its way, is the one asked for.
    pub(crate) fn begin_art(&mut self, app: i32, version: &str) -> Option<String> {
        Art::begin(
            app,
            version,
            &mut self.art,
            &mut self.art_versions,
            &mut self.art_retry,
            Some(&mut self.art_sized),
            false,
        )
    }

    pub(crate) fn begin_hero_art(&mut self, app: i32, version: &str) -> Option<String> {
        Art::begin(
            app,
            version,
            &mut self.hero_art,
            &mut self.hero_art_versions,
            &mut self.hero_art_retry,
            None,
            self.reach == Reach::Online,
        )
    }

    /// The version the cover of `app` is asked for with, the same on every page: the native
    /// library's where it lists the app, else the app list's `ArtVersion`, else none. Pages that
    /// asked with versions of their own had each other's covers fetched again.
    #[cfg(test)]
    pub fn cover_version(&self, app: i32) -> &str {
        let listed = self
            .library()
            .and_then(|l| l.games.iter().find(|g| g.app_id == app as u32));
        match (listed, &self.apps) {
            (Some(game), _) => &game.artwork.version,
            (None, Apps::Loaded(apps)) => apps
                .iter()
                .find(|a| a.id == app)
                .map_or("", |a| &a.art_version),
            (None, _) => "",
        }
    }

    /// The name this device shows: the one chosen here, else the PC's own, else its address.
    pub fn display_name(&self) -> &str {
        if let Some(alias) = self.record.alias.as_deref().filter(|a| !a.is_empty()) {
            alias
        } else if !self.record.name.is_empty() {
            &self.record.name
        } else {
            &self.record.address
        }
    }

    /// Why pairing cannot start now, as text for the user.
    pub fn pairing_blocked(&self) -> Option<&'static str> {
        if self.reach == Reach::Offline {
            Some(PAIR_OFFLINE)
        } else if self.running_app().is_some() {
            Some(PAIR_IN_GAME)
        } else {
            None
        }
    }

    /// The running app's ID, when the host reports one.
    pub fn running_app(&self) -> Option<i32> {
        self.info
            .as_ref()
            .filter(|i| i.current_game != 0)
            .map(|i| i.current_game)
    }

    /// Capture the PC's currently displayed game before a PIN, confirmation or worker can wait.
    pub(crate) fn quit_target(&self) -> super::QuitTarget {
        let info = self
            .info
            .as_ref()
            .ok_or(nightjar_core::http::Error::NotPaired)?;
        info.capabilities.confirmed_quit(info.current_game as u32)
    }

    /// Sleep PC for a paired PC that answers: None when the PC does not offer it (stock hosts
    /// never do), `Some(Err(why))` when it does but not for this device.
    #[cfg(test)]
    pub fn sleep_option(&self) -> Option<Result<(), &'static str>> {
        self.ui_view().sleep_option()
    }
}

fn to_policy_path(
    path: nightjar_core::internet::InternetPath,
) -> nightjar_policy::internet_path::InternetPath {
    match path {
        nightjar_core::internet::InternetPath::Lan => {
            nightjar_policy::internet_path::InternetPath::Lan
        }
        nightjar_core::internet::InternetPath::Ipv6 => {
            nightjar_policy::internet_path::InternetPath::Ipv6
        }
        nightjar_core::internet::InternetPath::MappedIpv4 => {
            nightjar_policy::internet_path::InternetPath::MappedIpv4
        }
        nightjar_core::internet::InternetPath::Tailscale => {
            nightjar_policy::internet_path::InternetPath::Tailscale
        }
        nightjar_core::internet::InternetPath::ZeroTier => {
            nightjar_policy::internet_path::InternetPath::ZeroTier
        }
        nightjar_core::internet::InternetPath::Punched => {
            nightjar_policy::internet_path::InternetPath::Punched
        }
    }
}

impl Host {
    /// UI-crate snapshot of this host.
    pub fn ui_view(&self) -> nightjar_desktop_ui::hosts_model::Host {
        let (away_readiness, private_network_hint) = if self.paired() {
            super::away::summary(&self.record, self.info.as_ref())
        } else {
            Default::default()
        };
        nightjar_desktop_ui::hosts_model::Host {
            id: self.id,
            record: self.record.clone(),
            reach: self.reach,
            info: self.info.clone(),
            apps: self.apps.clone(),
            art: Arc::clone(&self.art),
            offline_covers: self.paired() && !self.record.unique_id.is_empty(),
            hero_art: Arc::clone(&self.hero_art),
            card_art: self.card_art.clone(),
            art_versions: Arc::clone(&self.art_versions),
            hero_art_versions: Arc::clone(&self.hero_art_versions),
            art_sized: Arc::clone(&self.art_sized),
            art_retry: Arc::clone(&self.art_retry),
            hero_art_retry: Arc::clone(&self.hero_art_retry),
            chosen: Arc::default(),
            native: self.native.clone(),
            classic_apps: self.classic_apps.clone(),
            classic: self.classic.clone(),
            error: self.error.clone(),
            away_advice: self.away_advice,
            away_readiness,
            private_network_hint,
            checking: self.checking,
            via_remote: self.via_remote.clone(),
            path_override: self.path().map(to_policy_path),
        }
    }
}

/// Snapshot only the fields that decide where a worker may read or save a pin.
/// The runtime ID distinguishes forgetting and re-adding the same registry key.
#[derive(PartialEq, Eq)]
pub struct Target {
    pub(super) id: u64,
    pub(super) server: String,
    pub(super) entry: nightjar_core::hosts::HostEntry,
    via_remote: Option<String>,
    epoch: u64,
}

impl Host {
    /// Takes in where a known PC was announced, or, `passed_on`, where another PC's check met it.
    /// True when that is news.
    pub(super) fn announce(&mut self, addresses: Vec<String>, passed_on: bool) -> bool {
        let fresh = self.announced != addresses;
        self.announced = addresses;
        self.announced_left = super::ANNOUNCED_POLLS;
        self.passed_on = passed_on;
        fresh
    }

    pub(super) fn target(&self) -> Target {
        let r = &self.record;
        let mut entry = nightjar_core::hosts::HostEntry {
            shared: nightjar_policy::hosts::SharedHostFields {
                unique_id: r.unique_id.clone(),
                address: r.address.clone(),
                http_port: super::http_port(r.http_port),
                https_port: r.https_port,
                pinned_address: r.pinned_address.clone(),
                server_certificate: r.server_certificate.clone(),
                other_http_ports: r.other_http_ports.clone(),
                ..Default::default()
            },
            ..Default::default()
        };
        entry.set_slots(&r.slots());
        if r.unique_id.is_empty() {
            // New hints invalidate a worker that could have missed a
            // common address. Repeated announcements leave this list alone.
            entry.shared.other_addresses.clone_from(&r.other_addresses);
            entry
                .shared
                .other_addresses
                .extend_from_slice(&self.announced);
        }
        Target {
            id: self.id,
            server: r.server_id().to_owned(),
            entry,
            via_remote: self.via_remote.clone(),
            epoch: self.native_epoch,
        }
    }
}

impl Target {
    /// Leaves what a finished pairing depends on. A PC whose server ID and port no other card has
    /// (`by_port`) proved itself in that exchange: a poll that meanwhile found it at another of
    /// its addresses changes nothing. Only the route tells two PCs with a copied ID apart, so
    /// theirs stays.
    ///
    /// STUN can update an unrelated WAN slot while the user is entering a PIN.
    /// Keep a WAN endpoint if it is the one selected for this connection.
    pub(super) fn pairing_route(&mut self, by_port: bool) {
        if by_port {
            let r = std::mem::take(&mut self.entry).shared;
            self.entry.shared = nightjar_policy::hosts::SharedHostFields {
                unique_id: r.unique_id,
                http_port: r.http_port,
                pinned_address: r.pinned_address,
                server_certificate: r.server_certificate,
                ..Default::default()
            };
            self.via_remote = None;
            return;
        }
        let r = &self.entry.shared;
        if self.via_remote.is_none()
            && self.entry.remote_endpoint.as_ref().is_some_and(|ep| {
                ep.address != r.address && r.pinned_address.as_ref() != Some(&ep.address)
            })
        {
            self.entry.remote_endpoint = None;
        }
    }

    /// The PC forgot or paired this device after the snapshot was taken: nothing else about it
    /// changed.
    pub(super) fn paired_as(&mut self, now: &Self) {
        let pin = &now.entry.shared.server_certificate;
        self.entry.shared.server_certificate.clone_from(pin);
        self.epoch = now.epoch;
    }

    pub(super) fn primary(&self) -> Option<nightjar_core::hosts::EndpointSlot> {
        let r = &self.entry.shared;
        nightjar_core::hosts::EndpointSlot::new(
            r.pinned_address.as_deref().unwrap_or(&r.address),
            r.http_port,
        )
    }

    /// Where requests go while only an address other than the PC's own answers, and its HTTPS port.
    pub(super) fn connected(&self) -> Option<(nightjar_core::hosts::EndpointSlot, u16)> {
        let r = &self.entry.shared;
        let remote = self.via_remote.as_deref();
        let address = remote.filter(|_| r.pinned_address.is_none())?;
        nightjar_core::hosts::EndpointSlot::new(address, r.http_port).map(|ep| (ep, r.https_port))
    }

    pub(super) fn owns(&self, address: &str, port: u16) -> bool {
        self.primary().is_some_and(|ep| {
            ep.port == port && nightjar_core::hosts::siblings::same_address(&ep.address, address)
        })
    }

    /// Whether the card the user picked had this address, as its own or, before the PC was
    /// identified, as another one its announcement named.
    pub(super) fn listed(&self, address: &str, port: u16) -> bool {
        let r = &self.entry.shared;
        self.owns(address, port)
            || (r.pinned_address.is_none()
                && r.http_port == port
                && r.other_addresses
                    .iter()
                    .any(|a| nightjar_core::hosts::siblings::same_address(a, address)))
    }
}
