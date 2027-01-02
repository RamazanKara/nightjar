//! Pure UI host-list models, URI entry parsers, pairing/power UI messages and fixture helpers
//! shared by `nightjar-desktop-ui` without mDNS discovery, TLS (`ClientIdentity`) or background
//! networking threads (`nightjar-core`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nightjar_policy::away::{Advice, PathFailure, Readiness};
use nightjar_policy::console::pictures::{self, Chosen, PcApp};
use nightjar_policy::game_info::cache::Facts;
use nightjar_policy::game_info::job::Game as FactsGame;
use nightjar_policy::game_info::names;
use nightjar_policy::hosts::{PairFailureKind, invite_pc_reason, pc_pairing_reason};
use nightjar_policy::http::native_api::launch_monitor::LaunchMonitors;
use nightjar_policy::http::native_api::library::Library;
use nightjar_policy::http::native_api::session::Session;
use nightjar_policy::http::{
    App, AppControl, Feature, HostUpdate, NativeCapabilities, PairingRequest, PcPower, ServerInfo,
};
use nightjar_policy::hub_sync::{ProfileConflict, SyncStatus};
use nightjar_policy::internet_path::InternetPath;
use rubylight_native_api::hub::{HostOverrideSummary, InputDeckSummary, SyncProfile};
use rubylight_protocol::invite_uri::ParsedInvite;
use rubylight_protocol::pairing_uri::PairingUri;

use crate::config::{self, HostRecord};
use crate::strings::{en, tr, trf};

pub use crate::hosts_types::Waker;

/// The largest a cover is drawn, in points: the game page's. Every card, Home's hero and a PC's
/// screen are smaller.
pub const COVER_POINTS: [f32; 2] = [420.0, 630.0];

/// Notes that the cover `texture` is on screen (or needed off it) in this frame, so it is not one
/// given up for room.
#[derive(Clone, Default)]
struct CoversUsed {
    textures: std::collections::HashSet<egui::TextureId>,
    card_width: f32,
    wide_goes: bool,
}

/// The widest card actually visible in this frame, in points before display scaling.
pub fn card_shown(ctx: &egui::Context, width: f32) {
    ctx.data_mut(|d| {
        let covers = d.get_temp_mut_or_default::<CoversUsed>(egui::Id::NULL);
        covers.card_width = covers.card_width.max(width);
    });
}

pub fn cover_used(ctx: &egui::Context, texture: &egui::TextureHandle) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<CoversUsed>(egui::Id::NULL)
            .textures
            .insert(texture.id())
    });
}

/// Stamp visible textures and return the widest visible card in points.
pub fn stamp_covers(
    ctx: &egui::Context,
    used: &mut HashMap<egui::TextureId, u64>,
    frame: u64,
) -> f32 {
    ctx.data_mut(|d| {
        let covers = d.get_temp_mut_or_default::<CoversUsed>(egui::Id::NULL);
        for id in covers.textures.drain() {
            used.insert(id, frame);
        }
        std::mem::take(&mut covers.card_width)
    })
}

/// The look that keeps wide art on its stage is gone: what of it no other page shows can go too.
pub fn let_wide_go(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<CoversUsed>(egui::Id::NULL)
            .wide_goes = true
    });
}

/// Whether [`let_wide_go`] was asked since the last call.
pub fn wide_goes(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| {
        let covers = d.get_temp_mut_or_default::<CoversUsed>(egui::Id::NULL);
        std::mem::take(&mut covers.wide_goes)
    })
}

/// The covers noted as in use since they were last taken, for a test of the pages that note them.
pub fn covers_noted(ctx: &egui::Context) -> std::collections::HashSet<egui::TextureId> {
    ctx.data_mut(|d| {
        std::mem::take(
            &mut d
                .get_temp_mut_or_default::<CoversUsed>(egui::Id::NULL)
                .textures,
        )
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    Unknown,
    Online,
    Offline,
}

#[derive(Clone, Debug)]
pub enum Apps {
    NotLoaded,
    Loading,
    Loaded(Arc<Vec<App>>),
    Failed(String),
}

#[derive(Clone)]
pub enum Art {
    Loading,
    Ready(egui::TextureHandle),
    Missing,
    /// It was loaded and its texture given up for room. Its file is on disk, so it loads again
    /// when it is next on screen, whether its PC is up or not.
    Dropped,
}

impl Art {
    /// A failed download holds its place until its retry time. Only the desktop worker
    /// retries an already visible fallback banner when the PC is online again.
    fn held(
        app: i32,
        images: &HashMap<i32, Self>,
        retry: &HashMap<i32, Instant>,
        retry_ready: bool,
    ) -> bool {
        match images.get(&app) {
            Some(Self::Loading) => true,
            Some(Self::Ready(_)) if !retry_ready => true,
            Some(Self::Ready(_) | Self::Missing) => {
                retry.get(&app).is_none_or(|&at| Instant::now() < at)
            }
            Some(Self::Dropped) | None => false,
        }
    }

    /// Mark a cover or banner as loading once, returning the version to read from disk.
    /// Only covers track their rendered size. An empty request keeps the last known
    /// version, for example when a renderer drops its textures before the app list arrives.
    pub fn begin(
        app: i32,
        version: &str,
        images: &mut Arc<HashMap<i32, Self>>,
        versions: &mut Arc<HashMap<i32, String>>,
        retry: &mut Arc<HashMap<i32, Instant>>,
        sizes: Option<&mut Arc<HashMap<i32, f32>>>,
        retry_ready: bool,
    ) -> Option<String> {
        let known = versions.get(&app);
        let replaced = !version.is_empty() && known.is_some_and(|old| old != version);
        if !replaced && Self::held(app, images, retry, retry_ready) {
            return None;
        }
        if replaced
            && let Some(sizes) = sizes
            && sizes.contains_key(&app)
        {
            Arc::make_mut(sizes).remove(&app);
        }
        if retry.contains_key(&app) {
            Arc::make_mut(retry).remove(&app);
        }
        Arc::make_mut(images).insert(app, Self::Loading);
        if let Some(known) = known
            && !replaced
        {
            return Some(known.clone());
        }
        Arc::make_mut(versions).insert(app, version.to_owned());
        Some(version.to_owned())
    }
}

/// Small copies of games' wide art for wide cards, apart from the full size, of which only a few are kept.
#[derive(Clone, Default)]
pub struct CardArt {
    pub art: Arc<HashMap<i32, Art>>,
    /// The artwork version each was asked for.
    versions: Arc<HashMap<i32, String>>,
    /// When each whose download failed may be asked for again.
    retry: Arc<HashMap<i32, Instant>>,
    /// Those whose last download failed: their covers stay in the cards while they are asked for again.
    failed: Arc<HashSet<i32>>,
}

impl CardArt {
    /// As [`Art::begin`].
    pub fn begin(&mut self, app: i32, version: &str, retry_ready: bool) -> Option<String> {
        let (art, versions) = (&mut self.art, &mut self.versions);
        let retry = &mut self.retry;
        Art::begin(app, version, art, versions, retry, None, retry_ready)
    }

    /// Whether `version` is the one asked for last.
    pub fn awaits(&self, app: i32, version: &str) -> bool {
        self.versions
            .get(&app)
            .is_some_and(|known| known == version)
    }

    /// The version of a picture that is here, to make it again.
    pub fn version(&self, app: i32) -> Option<&str> {
        matches!(self.art.get(&app), Some(Art::Ready(_)))
            .then(|| self.versions.get(&app).map(String::as_str))?
    }

    /// What was asked for is here, or there is none. `retry` when a better one may be asked for from then on.
    pub fn land(&mut self, app: i32, texture: Option<egui::TextureHandle>, retry: Option<Instant>) {
        let art = texture.map_or(Art::Missing, Art::Ready);
        Arc::make_mut(&mut self.art).insert(app, art);
        if self.failed.contains(&app) {
            Arc::make_mut(&mut self.failed).remove(&app);
        }
        match retry {
            Some(at) => {
                Arc::make_mut(&mut self.retry).insert(app, at);
            }
            None if self.retry.contains_key(&app) => {
                Arc::make_mut(&mut self.retry).remove(&app);
            }
            None => {}
        }
    }

    /// The download failed; it may be asked for again from `retry` on.
    pub fn fail(&mut self, app: i32, version: &str, retry: Instant) {
        if self.awaits(app, version) && matches!(self.art.get(&app), Some(Art::Loading)) {
            Arc::make_mut(&mut self.art).insert(app, Art::Missing);
            Arc::make_mut(&mut self.retry).insert(app, retry);
            Arc::make_mut(&mut self.failed).insert(app);
        }
    }

    /// It is not on this device, and its PC is away.
    pub fn away(&mut self, app: i32, version: &str) {
        if self.awaits(app, version) && matches!(self.art.get(&app), Some(Art::Loading)) {
            Arc::make_mut(&mut self.art).remove(&app);
        }
    }

    pub fn forget(&mut self, app: i32) {
        Arc::make_mut(&mut self.art).remove(&app);
        Arc::make_mut(&mut self.versions).remove(&app);
        Arc::make_mut(&mut self.retry).remove(&app);
        Arc::make_mut(&mut self.failed).remove(&app);
    }

    /// Reconnect wakes failed requests. A permanent absence stays cached.
    pub fn retry_now(&mut self, now: Instant) {
        if !self.retry.is_empty() {
            Arc::make_mut(&mut self.retry)
                .values_mut()
                .for_each(|at| *at = now);
        }
    }

    /// Games without any are asked for again.
    pub fn look_again(&mut self) {
        Arc::make_mut(&mut self.art).retain(|_, art| !matches!(art, Art::Missing));
        Arc::make_mut(&mut self.retry).clear();
    }
}

/// The part of a picture of `size` pixels that a wide card shows, its middle in 16:9: left, top, width and height.
pub fn card_part([w, h]: [u32; 2]) -> [u32; 4] {
    let wide = (h * 16).div_ceil(9).clamp(1, w.max(1));
    let high = (w * 9).div_ceil(16).clamp(1, h.max(1));
    [
        (w.max(wide) - wide) / 2,
        (h.max(high) - high) / 2,
        wide,
        high,
    ]
}

/// The time a sleep or PC power token was handed out by the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handed(pub Instant);

impl Handed {
    pub fn now() -> Self {
        Self(Instant::now())
    }
}

pub enum SleepStep {
    /// The PC offers to sleep: confirm, then spend `token`, which the PC handed out at `at`.
    Offer { token: String, at: Handed },
    /// The PC took the request (202). It does not confirm that the PC suspended.
    Accepted,
}

pub enum PcPowerStep {
    /// The PC offers it: confirm, then spend `token`. `wake_from_off`: a wired wake target is
    /// ready, so the PC can likely be woken after a shutdown.
    Offer {
        token: String,
        at: Handed,
        wake_from_off: bool,
    },
    /// The PC took the request (202).
    Accepted,
    /// After the 202, Windows did not confirm it in time: the PC may still go down. The host's words.
    Unconfirmed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateStep {
    /// The host is installing `version`.
    Started(String),
    /// The install waits for another device's stream, in the host's words.
    Waiting(String),
    /// The PC answers with `version` again.
    Back(String),
}

/// What the Rubylight native API told us about a PC, cached per PC.
#[derive(Clone, Default)]
pub struct Native {
    /// Set on a successful, current native capability read. Cleared on disconnect or error.
    pub work_offered: bool,
    /// Only the Work session for this PC can supply the live workspace controller.
    pub workspace: Option<Arc<dyn nightjar_policy::workstation::panel::WorkspaceUi + Send + Sync>>,
    /// Live host-verified Work control projection. `None` keeps the truthful placeholder.
    pub work: Option<crate::ui::work::WorkHostState>,
    /// Its features and this device's permissions; `Host::info` carries them merged in.
    pub capabilities: Option<NativeCapabilities>,
    pub library: Option<Arc<Library>>,
    /// When the library's games were last played, by install id (`NativeLibrary::last_played`).
    pub last_played: Arc<BTreeMap<String, u64>>,
    /// How long the library's games were played, by install id (`NativeLibrary::playtime_minutes`).
    pub playtime_minutes: Arc<BTreeMap<String, u64>>,
    /// The collections the library's games are in, by install id (`NativeLibrary::collections`).
    pub collections: Arc<BTreeMap<String, Vec<String>>>,
    /// The library was read from the PC in this run (not loaded from disk).
    pub library_live: bool,
    pub session: Option<Session>,
    /// Why the last read failed; the data above is then the last good one.
    pub error: Option<String>,
    /// The monitors a stream may start on, where the PC lets this device choose.
    pub launch_monitors: MonitorsRead,
    /// The PC's host update, where it lists `update`.
    pub update: Option<HostUpdate>,
    /// Devices waiting to pair, as last read, where this device may approve them.
    pub pairing_requests: Vec<PairingRequest>,
    /// Synced profiles, input decks, cover ETag state, and host override visibility.
    pub hub: HubStateView,
    /// A session action (Close game) is running.
    pub acting: bool,
    pub loading: bool,
    pub full_at: Option<Instant>,
}

/// The PC's monitors to start a stream on, read when a game's page or menu opens and never on a
/// timer.
#[derive(Clone, Debug, Default)]
pub struct MonitorsRead {
    pub list: Option<Arc<LaunchMonitors>>,
    /// When they were last asked for, answered or not.
    pub at: Option<Instant>,
    pub loading: bool,
}

impl MonitorsRead {
    /// How long an answer stands in for a page or menu that opens again.
    pub const FRESH: Duration = Duration::from_secs(10);

    /// Whether to ask now. A page that stays open asks once; `opened` says it opened just now.
    pub fn due(&self, opened: bool, now: Instant) -> bool {
        !self.loading
            && self
                .at
                .is_none_or(|at| opened && now.saturating_duration_since(at) >= Self::FRESH)
    }

    pub fn asked(&mut self, now: Instant) {
        self.at = Some(now);
        self.loading = true;
    }

    /// A PC that did not answer, or no longer lets this device choose, offers no monitor: the
    /// streams start where they did.
    pub fn answered(&mut self, result: Result<LaunchMonitors, String>) {
        self.loading = false;
        self.list = match result {
            Ok(list) => Some(Arc::new(list)),
            Err(error) => {
                eprintln!("nightjar: could not read the PC's monitors: {error}");
                None
            }
        };
    }
}

/// UI summary of Host Hub Sync state for one paired PC.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HubStateView {
    pub status: SyncStatus,
    pub snapshot_revision: u64,
    pub profiles: Vec<SyncProfile>,
    pub input_decks: Vec<InputDeckSummary>,
    pub host_overrides: Vec<HostOverrideSummary>,
    pub pending_outbox_count: usize,
    pub conflict: Option<Box<ProfileConflict>>,
    pub error: Option<String>,
}

impl Native {
    /// The PC's live library says a game runs, also another device's: serverinfo names that one to
    /// its owner alone.
    pub fn library_running(&self) -> bool {
        self.library_live
            && self.error.is_none()
            && self
                .library
                .as_ref()
                .is_some_and(|library| library.games.iter().any(|game| game.running))
    }

    /// Whether this device may end games on the PC (the host's `host_control` permission);
    /// unknown counts as no.
    pub fn host_control(&self) -> bool {
        self.capabilities
            .as_ref()
            .is_some_and(|c| c.capabilities.permissions.host_control)
    }

    /// This device's permissions for a stream as last read: the stream menu's ways out and the
    /// Session and graphics page start from them. Unknown counts as no.
    pub fn session_hints(&self, info: Option<&ServerInfo>) -> crate::session_page::Hints {
        let permissions = self
            .capabilities
            .as_ref()
            .map(|c| &c.capabilities.permissions);
        crate::session_page::Hints {
            launch: permissions.is_some_and(|p| p.launch),
            host_control: self.host_control(),
            targeted_end: info.is_some_and(|i| i.capabilities.has(Feature::TargetedEnd)),
        }
    }
}

/// Takes what the native API said into serverinfo's capabilities, so every gate on them
/// (shared folders, co-op, the image clipboard) sees it.
pub fn merge_native(info: &mut ServerInfo, native: Option<&NativeCapabilities>) {
    if let Some(native) = native {
        info.capabilities = info.capabilities.with_native(native);
    }
}

/// What somebody chose to show for `app` of the PC `unique_id`, by its artwork version: the app is
/// looked for by every name the PC's lists have for it.
pub fn chosen_art<'a>(
    chosen: &'a [Chosen],
    unique_id: &str,
    apps: &Apps,
    library: Option<&Library>,
    app: i32,
) -> Option<&'a str> {
    if unique_id.is_empty() || chosen.iter().all(|entry| entry.app.host != unique_id) {
        return None;
    }
    let game = library.and_then(|l| l.games.iter().find(|g| g.app_id == app as u32));
    let listed = match apps {
        Apps::Loaded(apps) => apps.iter().find(|a| a.id == app),
        _ => None,
    };
    let title = game.map(|g| &g.title).or(listed.map(|a| &a.name));
    let app = PcApp {
        host: unique_id.to_owned(),
        install_id: game.map(|g| g.install_id.clone()).unwrap_or_default(),
        app_uuid: listed.map(|a| a.uuid.clone()).unwrap_or_default(),
        app_id: app as u32,
        title: title.cloned().unwrap_or_default(),
    };
    pictures::chosen(chosen, &app).map(Chosen::version)
}

/// Pure UI view of one PC.
pub struct Host {
    pub id: u64,
    pub record: HostRecord,
    pub reach: Reach,
    pub info: Option<ServerInfo>,
    pub apps: Apps,
    pub art: Arc<HashMap<i32, Art>>,
    /// The cover worker can check this PC's disk cache without a network request.
    pub offline_covers: bool,
    pub hero_art: Arc<HashMap<i32, Art>>,
    pub card_art: CardArt,
    pub art_versions: Arc<HashMap<i32, String>>,
    pub hero_art_versions: Arc<HashMap<i32, String>>,
    pub art_sized: Arc<HashMap<i32, f32>>,
    pub art_retry: Arc<HashMap<i32, Instant>>,
    pub hero_art_retry: Arc<HashMap<i32, Instant>>,
    /// The pictures chosen on this device, for every PC's apps ([`Self::chosen_art`]).
    pub chosen: Arc<Vec<Chosen>>,
    pub native: Native,
    pub classic_apps: Option<Arc<config::ClassicApps>>,
    pub classic: Option<Arc<Library>>,
    pub error: Option<String>,
    /// What to do about the PC while it is offline and this device is on another network.
    pub away_advice: Option<Advice>,
    /// Whether the paired PC is set up for playing away from home, once something is known of it.
    pub away_readiness: Option<Readiness>,
    pub private_network_hint: Option<nightjar_policy::away::PrivateNetworkHint>,
    pub checking: bool,
    pub via_remote: Option<String>,
    pub path_override: Option<InternetPath>,
}

impl Host {
    pub fn new(id: u64, record: HostRecord) -> Self {
        Self {
            id,
            record,
            reach: Reach::Unknown,
            info: None,
            apps: Apps::NotLoaded,
            art: Arc::new(HashMap::new()),
            offline_covers: false,
            hero_art: Arc::new(HashMap::new()),
            card_art: CardArt::default(),
            art_versions: Arc::new(HashMap::new()),
            hero_art_versions: Arc::new(HashMap::new()),
            art_sized: Arc::new(HashMap::new()),
            art_retry: Arc::new(HashMap::new()),
            hero_art_retry: Arc::new(HashMap::new()),
            chosen: Arc::default(),
            native: Native::default(),
            classic_apps: None,
            classic: None,
            error: None,
            away_advice: None,
            away_readiness: None,
            private_network_hint: None,
            checking: false,
            via_remote: None,
            path_override: None,
        }
    }

    pub fn connect_address(&self) -> &str {
        match self.via_remote.as_deref() {
            Some(remote) if self.record.pinned_address.is_none() => remote,
            _ => &self.record.address,
        }
    }

    pub fn path(&self) -> Option<InternetPath> {
        if self.reach != Reach::Online {
            return None;
        }
        if let Some(path) = self.path_override {
            return Some(path);
        }
        Some(if self.via_remote.is_some() {
            InternetPath::MappedIpv4
        } else {
            InternetPath::Lan
        })
    }

    pub fn art_dropped(&self, app: i32) -> bool {
        matches!(self.art.get(&app), Some(Art::Dropped))
    }

    /// What somebody chose to show for `app`, by its artwork version. None leaves its cover to the PC
    /// and the lookup.
    pub fn chosen_art(&self, app: i32) -> Option<&str> {
        let id = &self.record.unique_id;
        chosen_art(&self.chosen, id, &self.apps, self.library(), app)
    }

    /// A visible tile in a saved library gets one disk lookup before the PC is reached.
    /// An offline miss leaves its version behind, so later frames wait for the PC. A chosen picture
    /// is this device's own and waits for nobody.
    pub fn cover_request(&self, app: i32) -> Option<&str> {
        if let Some(chosen) = self.chosen_art(app) {
            return self.art_wanted(app, chosen).then_some(chosen);
        }
        if self.reach != Reach::Online && !self.art_dropped(app) {
            if !self.offline_covers
                || self.art_versions.contains_key(&app)
                || self.art.contains_key(&app)
            {
                return None;
            }
            return self.library_cover_version(app);
        }
        let version = self.cover_version(app);
        self.art_wanted(app, version).then_some(version)
    }

    /// Whether a cover is here for `app`, which has none of its own: one looked up on SteamGridDB.
    pub fn found_cover(&self, app: i32) -> bool {
        matches!(self.art.get(&app), Some(Art::Ready(_) | Art::Dropped))
            && self.library_cover_version(app) == self.art_versions.get(&app).map(String::as_str)
    }

    pub fn art_wanted(&self, app: i32, version: &str) -> bool {
        !Art::held(app, &self.art, &self.art_retry, false)
            || self
                .art_versions
                .get(&app)
                .is_none_or(|known| known != version && !version.is_empty())
    }

    pub fn begin_art(&mut self, app: i32, version: &str) -> Option<String> {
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

    /// The version of a game's wide art to ask for; None while it is here, on its way or known to be
    /// missing. `offered` when an art service may have it where the PC has none.
    pub fn wide_request(&self, app: i32, offered: bool) -> Option<String> {
        let version = self.wide_version(app, offered)?;
        self.wide_wanted(
            app,
            version,
            &self.hero_art,
            &self.hero_art_versions,
            &self.hero_art_retry,
        )
        .map(str::to_owned)
    }

    /// The small wide picture to show (None for the cover) and the version to request if visible.
    /// A removed source invalidates even a ready texture. A dropped one needs a way to load again.
    pub fn card_picture(&self, app: i32, offered: bool) -> (Option<&Art>, Option<&str>) {
        let Some(version) = self.wide_version(app, offered) else {
            return (None, None);
        };
        let card = &self.card_art;
        let request = self.wide_wanted(app, version, &card.art, &card.versions, &card.retry);
        let picture = match card.art.get(&app) {
            Some(art @ (Art::Ready(_) | Art::Loading)) if !card.failed.contains(&app) => Some(art),
            None | Some(Art::Dropped) if request.is_some() && !card.failed.contains(&app) => {
                Some(&Art::Loading)
            }
            _ => None,
        };
        (picture, request)
    }

    fn wide_version(&self, app: i32, offered: bool) -> Option<&str> {
        let game = self
            .library()?
            .games
            .iter()
            .find(|g| g.app_id as i32 == app)?;
        (offered || game.artwork.hero.is_some()).then_some(game.artwork.version.as_str())
    }

    fn wide_wanted<'a>(
        &self,
        app: i32,
        version: &'a str,
        art: &HashMap<i32, Art>,
        versions: &HashMap<i32, String>,
        retry: &HashMap<i32, Instant>,
    ) -> Option<&'a str> {
        let known = versions.get(&app);
        if known.is_some_and(|known| known != version && !version.is_empty()) {
            return Some(version);
        }
        // Away, one look at the disk is enough. An evicted texture can still be on disk.
        let looked = known.is_some() && !matches!(art.get(&app), Some(Art::Dropped));
        if Art::held(app, art, retry, false) || (self.reach != Reach::Online && looked) {
            return None;
        }
        Some(version)
    }

    pub fn begin_hero_art(&mut self, app: i32, version: &str) -> Option<String> {
        Art::begin(
            app,
            version,
            &mut self.hero_art,
            &mut self.hero_art_versions,
            &mut self.hero_art_retry,
            None,
            false,
        )
    }

    pub fn bandwidth_test(&self) -> bool {
        self.info
            .as_ref()
            .is_some_and(|i| i.capabilities.has(Feature::PyroWaveBandwidthProbe))
    }

    pub fn paired(&self) -> bool {
        self.record.server_certificate.is_some() && self.info.as_ref().is_none_or(|i| i.paired)
    }

    /// Recheck live state even if the underlying snapshot previously offered Work.
    /// Idle 8.0+ hosts advertise `workstation.control.v1` before a session activates
    /// `workstation.workspaces.v1`, so either feature unlocks the Work destination.
    pub fn work_available(&self) -> bool {
        let workspaces = self
            .native
            .capabilities
            .as_ref()
            .is_some_and(NativeCapabilities::offers_workstation_workspaces)
            && self
                .info
                .as_ref()
                .is_some_and(|info| info.capabilities.has(Feature::WorkstationWorkspaces));
        let control = self
            .native
            .capabilities
            .as_ref()
            .is_some_and(NativeCapabilities::offers_workstation_control)
            && self
                .info
                .as_ref()
                .is_some_and(|info| info.capabilities.has(Feature::WorkstationControl));
        self.native.work_offered
            && self.reach == Reach::Online
            && self.paired()
            && self.native.error.is_none()
            && (workspaces || control)
    }

    pub fn confirms_replacement(&self) -> bool {
        self.info
            .as_ref()
            .is_some_and(|i| i.capabilities.has(Feature::HostConfirmsReplacement))
    }

    pub fn native_api(&self) -> bool {
        self.info
            .as_ref()
            .is_some_and(|i| i.capabilities.has(Feature::NativeApi))
            || (self.info.is_none() && self.native.library.is_some())
    }

    pub fn library_arc(&self) -> Option<&Arc<Library>> {
        self.native.library.as_ref().or(self.classic.as_ref())
    }

    pub fn library(&self) -> Option<&Library> {
        self.library_arc().map(Arc::as_ref)
    }

    pub fn set_classic_apps(&mut self, apps: Option<config::ClassicApps>) -> bool {
        let changed = self.classic_apps.as_deref() != apps.as_ref();
        self.classic_apps = apps.map(Arc::new);
        self.sync_classic();
        changed
    }

    pub fn sync_classic(&mut self) {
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

    fn library_cover_version(&self, app: i32) -> Option<&str> {
        self.library()?
            .games
            .iter()
            .find(|g| g.app_id == app as u32)
            .map(|g| g.artwork.version.as_str())
    }

    /// The version of the cover the PC gives `app`, whatever was chosen here.
    pub fn cover_version(&self, app: i32) -> &str {
        match (self.library_cover_version(app), &self.apps) {
            (Some(version), _) => version,
            (None, Apps::Loaded(apps)) => apps
                .iter()
                .find(|a| a.id == app)
                .map_or("", |a| &a.art_version),
            (None, _) => "",
        }
    }

    /// The name of `app`: its entry in the PC's list, else its game in the PC's library.
    pub fn app_name(&self, app: i32) -> Option<&str> {
        if let Apps::Loaded(apps) = &self.apps
            && let Some(entry) = apps.iter().find(|a| a.id == app)
        {
            return Some(&entry.name);
        }
        let games = &self.library()?.games;
        let game = games.iter().find(|g| g.app_id as i32 == app)?;
        Some(&game.title)
    }

    pub fn display_name(&self) -> &str {
        if let Some(alias) = self.record.alias.as_deref().filter(|a| !a.is_empty()) {
            alias
        } else if !self.record.name.is_empty() {
            &self.record.name
        } else {
            &self.record.address
        }
    }

    pub fn rename_prefill(&self) -> &str {
        self.record
            .alias
            .as_deref()
            .filter(|a| !a.is_empty())
            .unwrap_or(&self.record.name)
    }

    pub fn running_app(&self) -> Option<i32> {
        self.info
            .as_ref()
            .filter(|i| i.current_game != 0)
            .map(|i| i.current_game)
    }

    /// Whether Quit game from here reaches what the PC runs. A PC that names its game for Quit names
    /// it only to the device that may quit it; an older PC decides when it is asked.
    pub fn can_quit_running(&self) -> bool {
        self.info.as_ref().is_none_or(|info| {
            info.capabilities
                .confirmed_quit(info.current_game as u32)
                .is_ok()
        })
    }

    /// Whether the PC says that what it runs is its desktop: quitting it only ends the session.
    pub fn runs_desktop(&self) -> bool {
        self.running_app().is_some()
            && self
                .info
                .as_ref()
                .is_some_and(|info| info.capabilities.runs_desktop())
    }

    /// The words for quitting what the PC runs: no game closes when that is its desktop.
    pub fn quit_label(&self) -> &'static str {
        if self.runs_desktop() {
            en("End session")
        } else {
            en("Quit game")
        }
    }

    pub fn sleep_option(&self) -> Option<Result<(), &'static str>> {
        match nightjar_policy::hosts::sleep_option(
            self.reach == Reach::Online,
            self.paired(),
            self.info.as_ref().map(|i| &i.capabilities),
        ) {
            nightjar_policy::hosts::SleepOfferState::Offered => Some(Ok(())),
            nightjar_policy::hosts::SleepOfferState::PermissionDenied => {
                Some(Err(SLEEP_NOT_ALLOWED))
            }
            nightjar_policy::hosts::SleepOfferState::Hidden => None,
        }
    }

    pub fn pc_power_option(&self, action: PcPower) -> Option<Result<(), &'static str>> {
        if self.reach != Reach::Online || !self.paired() {
            return None;
        }
        let native = self.native.capabilities.as_ref()?;
        if !native
            .capabilities
            .features
            .iter()
            .any(|f| f == action.feature())
        {
            return None;
        }
        match action {
            PcPower::Hibernate => Some(if native.files.sleep {
                Ok(())
            } else {
                Err(SLEEP_NOT_ALLOWED)
            }),
            PcPower::Restart | PcPower::ShutDown => Some(if native.files.restart_shutdown {
                Ok(())
            } else {
                Err(PC_POWER_NOT_ALLOWED)
            }),
        }
    }

    pub fn pair_another_option(&self) -> Option<Result<(), &'static str>> {
        if self.reach != Reach::Online || !self.paired() {
            return None;
        }
        let native = self.native.capabilities.as_ref()?;
        if !native.offers_pairing_approve() {
            return None;
        }
        Some(if native.may_approve_pairing() {
            Ok(())
        } else {
            Err(PAIRING_NOT_ALLOWED)
        })
    }

    pub fn may_approve_pairing(&self) -> bool {
        self.reach == Reach::Online
            && self.paired()
            && self
                .native
                .capabilities
                .as_ref()
                .is_some_and(NativeCapabilities::may_approve_pairing)
    }

    pub fn waiting_to_pair(&self) -> &[PairingRequest] {
        if self.may_approve_pairing() {
            &self.native.pairing_requests
        } else {
            &[]
        }
    }

    /// Where the PC stands with USB devices. None while it is away, and from one that has nothing to
    /// say about them.
    pub fn usb_state(&self) -> Option<rubylight_native_api::usb::UsbHostState> {
        if self.reach != Reach::Online || !self.paired() {
            return None;
        }
        let native = self.native.capabilities.as_ref()?;
        Some(native.capabilities.usb.as_ref()?.state)
    }

    pub fn update_offer(&self) -> Option<&str> {
        if self.reach != Reach::Online || !self.paired() || !self.native.host_control() {
            return None;
        }
        let update = self.native.update.as_ref()?;
        if update.installing_now() {
            return None;
        }
        update.offered()
    }
}

/// Optional game-facts provider (backed by `crate::game_info::GameInfo` in `nightjar-desktop` or
/// test fixtures in `nightjar-desktop-ui`).
pub trait FactsSource: Send + Sync {
    fn offers_facts(&self) -> bool;
    fn offers_art(&self) -> bool {
        false
    }
    fn cached(&self, key: &str) -> Option<Facts>;
}

/// A cache read or a player-requested lookup of one Steam app id on the facts worker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StoreLookup {
    #[default]
    Unavailable,
    Ready,
    Pending(u32),
    Failed(u32),
}

/// A player-requested lookup of one game at IGDB, by its lookup key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum IgdbLookup {
    #[default]
    Ready,
    Pending(String),
    /// Nothing came; `refused` when IGDB did not accept the client ID or secret.
    Failed {
        key: String,
        refused: bool,
    },
}

/// The UI-level hosts list and cached game facts.
pub struct Hosts {
    pub list: Vec<Host>,
    pub discovering: bool,
    pub has_identity: bool,
    facts_source: Option<Arc<dyn FactsSource>>,
    pub facts: Arc<HashMap<String, Facts>>,
    pub facts_asked: Arc<std::collections::HashSet<String>>,
    pub store_lookup: StoreLookup,
    pub igdb_lookup: IgdbLookup,
    /// The games a finished lookup got nothing for from IGDB.
    pub igdb_missing: Arc<std::collections::HashSet<String>>,
    /// The picture an app (its PC, its id) would show without the one chosen for it, while a page
    /// offers both.
    pub automatic_art: Option<(u64, i32, Art)>,
    _waker: Waker,
}

impl Hosts {
    pub fn without_discovery(records: Vec<HostRecord>, waker: Waker) -> Self {
        let list = records
            .into_iter()
            .enumerate()
            .map(|(i, record)| Host::new(i as u64 + 1, record))
            .collect();
        Self {
            list,
            discovering: false,
            has_identity: false,
            facts_source: None,
            facts: Arc::new(HashMap::new()),
            facts_asked: Arc::new(std::collections::HashSet::new()),
            store_lookup: StoreLookup::Unavailable,
            igdb_lookup: IgdbLookup::Ready,
            igdb_missing: Arc::new(std::collections::HashSet::new()),
            automatic_art: None,
            _waker: waker,
        }
    }

    /// What `app` of PC `host` shows without a choice made here: its cover as it stands while there
    /// is none, else the one asked for beside it ([`Self::automatic_art`]), once it is.
    pub fn automatic_cover(&self, host: u64, app: i32) -> Option<&Art> {
        let pc = self.get(host)?;
        if pc.chosen_art(app).is_none() {
            return pc.art.get(&app);
        }
        self.automatic_art
            .as_ref()
            .filter(|(h, a, _)| (*h, *a) == (host, app))
            .map(|(.., art)| art)
    }

    pub fn get(&self, id: u64) -> Option<&Host> {
        self.list.iter().find(|h| h.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Host> {
        self.list.iter_mut().find(|h| h.id == id)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Host> {
        self.list.iter()
    }

    pub fn set_facts_source(&mut self, source: Option<Arc<dyn FactsSource>>) {
        self.facts_source = source;
    }

    pub fn facts_offered(&self) -> bool {
        self.facts_source.as_ref().is_some_and(|s| s.offers_facts())
    }

    pub fn art_offered(&self) -> bool {
        self.facts_source.as_ref().is_some_and(|s| s.offers_art())
    }

    pub fn facts_asked(&self, key: &str) -> bool {
        self.facts_asked.contains(key)
    }

    pub fn facts(&self, key: &str) -> Option<&Facts> {
        self.facts.get(key)
    }

    #[cfg(test)]
    pub fn put_facts(&mut self, key: &str, facts: Facts) {
        Arc::make_mut(&mut self.facts).insert(key.to_owned(), facts);
        Arc::make_mut(&mut self.facts_asked).insert(key.to_owned());
    }

    pub fn want_facts(&mut self, games: Vec<FactsGame>) {
        if games.is_empty() {
            return;
        }
        let facts_asked = Arc::make_mut(&mut self.facts_asked);
        let facts = Arc::make_mut(&mut self.facts);
        for game in games {
            let key = names::key(&game.name, game.steam);
            if !facts_asked.insert(key.clone()) {
                continue;
            }
            if let Some(cached) = self.facts_source.as_ref().and_then(|s| s.cached(&key)) {
                facts.insert(key, cached);
            }
        }
    }

    /// How many PCs are paired now that `id` has just paired: its last answer may still be the one
    /// from before the pairing, which said it was not.
    pub fn paired_with(&self, id: u64) -> usize {
        self.list
            .iter()
            .filter(|h| h.id == id || h.paired())
            .count()
    }

    pub fn set_own_wake_macs(&mut self, id: u64, macs: Vec<String>) -> bool {
        let Some(host) = self.get_mut(id) else {
            return false;
        };
        if host.record.own_wake_macs == macs {
            return false;
        }
        host.record.own_wake_macs = macs;
        true
    }

    pub fn rename(&mut self, id: u64, alias: &str) -> bool {
        let Some(host) = self.get_mut(id) else {
            return false;
        };
        let given = alias.trim();
        let own = given == host.record.name || given == host.record.address;
        host.record.set_alias(if own { "" } else { alias });
        true
    }
}

/// The game a host lists, as a facts/artwork lookup takes it.
pub fn game_of(title: &str, game_id: Option<&str>, store: Option<(&str, &str)>) -> FactsGame {
    let steam = names::steam_of(game_id, store);
    FactsGame {
        name: title.to_owned(),
        steam,
    }
}

/// What a launch can do with a PC's app list as it is now.
pub enum LaunchApp {
    Ready(App),
    /// The list is being read; the launch waits for it.
    Wait,
    /// No list was read yet.
    Gone,
    /// The list could not be read; the reason is shown.
    Failed(String),
    /// The list has no such app.
    Missing,
}

pub fn launch_app(apps: &Apps, app_id: i32) -> LaunchApp {
    match apps {
        Apps::Loading => LaunchApp::Wait,
        Apps::Loaded(apps) => apps
            .iter()
            .find(|app| app.id == app_id)
            .cloned()
            .map_or(LaunchApp::Missing, LaunchApp::Ready),
        Apps::NotLoaded => LaunchApp::Gone,
        Apps::Failed(why) => LaunchApp::Failed(why.clone()),
    }
}

/// What a launch starts on this PC. A resume names the running session and needs no entry of the
/// list: the stream start asks for the id and UUID the PC reports, and checks them against a fresh
/// read. A tile that happens to carry the running id is never its action.
pub fn launch_target(host: &Host, app_id: i32, resume: bool) -> LaunchApp {
    let listed = launch_app(&host.apps, app_id);
    if !resume {
        return listed;
    }
    let running = host.running_app() == Some(app_id);
    match listed {
        LaunchApp::Wait => LaunchApp::Wait,
        LaunchApp::Ready(app) if !app.is_control_action() => LaunchApp::Ready(app),
        _ if running => LaunchApp::Ready(running_app_unlisted(host, app_id)),
        LaunchApp::Ready(_) => LaunchApp::Missing,
        other => other,
    }
}

/// The game the PC runs, as its answer names it, where its list does not have it.
pub fn running_app_unlisted(host: &Host, app_id: i32) -> App {
    App {
        name: crate::ui::at_sentence_start(&crate::ui::running_name(host)),
        id: app_id,
        hdr_supported: false,
        uuid: host
            .info
            .as_ref()
            .and_then(|info| info.current_game_uuid.clone())
            .unwrap_or_default(),
        host_index: None,
        art_version: String::new(),
        desktop: false,
        control: AppControl::None,
        monitor_resume: false,
    }
}

// The pairing and unpairing errors, worded like Nightjar Android's.
pub const PAIR_OFFLINE: &str =
    en("Wake the PC and start its streaming app. Use the same network, then retry.");
pub const PAIR_IN_GAME: &str = en("Stop the stream on the PC, then pair again.");
pub const PAIR_PIN_WRONG: &str =
    en("PIN rejected. Start pairing again and enter the new PIN on the PC.");
pub const PAIR_OTP_PIN_WRONG: &str = en(
    "PIN rejected. Get a new one-time PIN from this PC, then enter it with the matching passphrase.",
);
pub const PAIR_IN_PROGRESS: &str = en(
    "Another pairing request is pending. Finish it on the PC or wait for it to expire, then try again.",
);
pub const PAIR_DECLINED: &str = en(
    "The PC ended the pairing, for example because the PIN was not entered in time. Start pairing again and enter the new PIN on the PC.",
);
/// `advice`, one of the texts here, for a pairing that ended as `kind`, with the PC's own `words`
/// (`HostClient::take_pairing_refusal`): quoted instead of the advice when they say what to do,
/// after it when they don't, like another host's "pairing is disabled".
pub fn pair_failure_text(advice: &str, kind: PairFailureKind, words: Option<String>) -> String {
    let Some(reason) = words.and_then(|words| pc_pairing_reason(kind, &words)) else {
        return advice.into();
    };
    let says = trf("The PC says: “{}”", &[&reason.text]);
    if reason.complete {
        says
    } else {
        format!("{}\n\n{says}", tr(advice))
    }
}
pub const PAIR_UNVERIFIED: &str = en(
    "The PC failed its identity check, so nothing was paired. Another device on this network may be posing as your PC: pair only on a network you trust.",
);
pub const PAIR_OLDER_WAY: &str =
    en("Update Rubylight on this PC. It no longer offers the safe way to pair.");
pub const PAIR_NETWORK: &str =
    en("Use the same network and start the PC’s streaming app. Check its firewall, then retry.");
pub const PAIR_LINK_MISMATCH: &str = en(
    "This PC’s certificate does not match the pairing link, so Nightjar did not pair. Pair only with a link or QR code from your own PC.",
);
pub const LINK_INVALID: &str =
    en("That pairing link is not valid. Show a new QR code on the PC and copy its link again.");
pub const ADDRESS_INVALID: &str = en("That address is not valid");
pub const PORT_INVALID: &str =
    en("Use a port from 1 to 65535, or remove the port to use the default.");
pub const CLIPBOARD_NO_LINK: &str = en("Copy a pairing link from the PC, then paste it here.");
pub const INVITE_INVALID: &str = en("This is not a Nightjar invite link");
pub const INVITE_NEWER: &str = en("Update Nightjar to open this invite.");
pub const CODE_INVALID: &str =
    en("This is not a valid pairing code. Show a new QR code on the PC and scan it again.");
pub const NOT_A_PAIRING_CODE: &str = en("This QR code is not a pairing code from a PC.");
pub const NO_CAMERA: &str = en("The camera could not start. Type the PC’s address instead.");
pub const CAMERA_NOT_ALLOWED: &str = en(
    "Scanning needs the camera. Allow it for Nightjar in Settings › Privacy & Security › Camera, or type the PC’s address.",
);

/// `failure` is what `error` says about the way to the PC. An invite whose PC was not reached is
/// not spent, so these say what to do before opening it again.
pub fn invite_error(error: &str, failure: PathFailure) -> String {
    if let Some(reason) = invite_pc_reason(error) {
        return trf("The PC says: “{}”", &[&reason]);
    }
    const KNOWN: [&str; 6] = [
        en("This is not a Nightjar invite link"),
        en("This invite has expired. Ask for a new one."),
        en(
            "The PC did not accept this invite: it was already used, taken back or has expired. Ask for a new one.",
        ),
        en(
            "The PC owner didn’t let this device in, or the request timed out. Ask them to try again.",
        ),
        en("Update Nightjar to open this invite."),
        en("Turn on Play over the internet in Nightjar's settings, then open the invite again."),
    ];
    KNOWN
        .iter()
        .find(|known| **known == error)
        .copied()
        .or(match failure {
            PathFailure::PcSilent => Some(en(
                "The PC this invite is for didn’t answer. Ask your friend to check that it’s on, awake and online, then open the invite again. It hasn’t been used up.",
            )),
            PathFailure::NetworkBlocks => Some(en(
                "No direct connection to your friend’s PC is possible from this network. Try another network or a phone’s hotspot, then open the invite again. It hasn’t been used up.",
            )),
            PathFailure::Unknown | PathFailure::Looking => None,
        })
        .map_or_else(|| error.to_owned(), |known| tr(known).to_owned())
}

pub const INVITE_KNOWN_PC: &str = en(
    "This invite is for a PC that is already on your list with another certificate, so Nightjar did not join it and changed nothing. If that PC was set up again, remove it from the list and open the invite again.",
);
pub const UNPAIR_FAILED: &str = en("Failed to unpair. The PC may still list this device.");
/// Only this device's side of the pairing could be ended: the PC has another certificate now, or
/// another one has its address.
pub const UNPAIR_HERE_ONLY: &str = en(
    "This device forgot the pairing. The PC could not be told, so it may still list this device: remove it there too.",
);
pub const UNPAIR_NOT_PAIRED: &str = en("Device was not paired.");
pub const QUIT_OTHER_DEVICE: &str =
    en("Another device started this game, so it can only be quit from that device or on the PC.");

pub fn quit_failure(error: &str, name: &str) -> String {
    if error == QUIT_OTHER_DEVICE {
        return tr(QUIT_OTHER_DEVICE).to_owned();
    }
    eprintln!("nightjar: quitting {name} failed: {error}");
    trf(
        "Couldn’t quit {}. Check that the PC is on and on this network, then try again.",
        &[&name],
    )
}

pub const SLEEP_NOT_ALLOWED: &str =
    en("The PC does not let this device put it to sleep. Allow it in the PC’s device settings.");
pub const SLEEP_UNSUPPORTED: &str = en("The PC cannot sleep.");
pub const SLEEP_BUSY: &str =
    en("The PC cannot sleep right now. Close games and streams on it, then try again.");
pub const PC_POWER_NOT_ALLOWED: &str = en(
    "The PC does not let this device restart or shut it down. Allow it in the PC’s device settings.",
);
pub const PC_POWER_BUSY: &str =
    en("The PC cannot do this right now. Close games and streams on it, then try again.");
pub const PAIRING_NOT_ALLOWED: &str = en("Needs Approve new devices on the PC’s Devices page.");
pub use nightjar_desktop_config::failure_text::ANOTHER_PC_ANSWERS;

/// What was typed or pasted in Add PC.
#[derive(Debug, PartialEq)]
pub enum Entry {
    Address(String, Option<u16>),
    Link(Box<PairingUri>),
    Invite(Box<ParsedInvite>),
}

pub fn parse_entry(text: &str) -> Result<Entry, &'static str> {
    let text = text.trim();
    if let Some(link) = ParsedInvite::extract(text) {
        return parse_invite(link).map(Entry::Invite);
    }
    if ParsedInvite::is_newer(text) {
        return Err(INVITE_NEWER);
    }
    if let Some(link) = PairingUri::extract(text) {
        return parse_link(link).map(Entry::Link);
    }
    let cleaned = nightjar_policy::hosts::clean_manual_address(text);
    config::parse_manual_address(&cleaned)
        .map(|(address, port)| Entry::Address(address, port))
        .map_err(|error| match error {
            config::AddressError::Host => ADDRESS_INVALID,
            config::AddressError::Port => PORT_INVALID,
        })
}

/// Why a scanned QR code is none Add PC can use, `None` for a pairing or invite link. Unlike typed
/// text, the code of a poster or a Wi-Fi network is never taken for a PC's name.
pub fn scanned_code_refusal(text: &str) -> Option<&'static str> {
    match parse_entry(text) {
        Ok(Entry::Link(_) | Entry::Invite(_)) => None,
        Err(INVITE_NEWER) => Some(INVITE_NEWER),
        Err(LINK_INVALID | INVITE_INVALID) => Some(CODE_INVALID),
        _ => Some(NOT_A_PAIRING_CODE),
    }
}

pub fn parse_link(text: &str) -> Result<Box<PairingUri>, &'static str> {
    let mut link = PairingUri::parse(text.trim()).ok_or(LINK_INVALID)?;
    if let Some(bare) = link
        .host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
    {
        link.host = bare.to_owned();
    }
    Ok(Box::new(link))
}

pub fn parse_invite(text: &str) -> Result<Box<ParsedInvite>, &'static str> {
    let trimmed = text.trim();
    if let Some(parsed) = ParsedInvite::parse(trimmed) {
        return Ok(Box::new(parsed));
    }
    if ParsedInvite::is_newer(trimmed) {
        return Err(INVITE_NEWER);
    }
    Err(INVITE_INVALID)
}

#[cfg(test)]
pub mod tests {
    use nightjar_policy::http::NativeCapabilities;

    pub const NATIVE_EXTRAS: &[&str] = &["folders", "coop", "clipboard.image"];

    pub fn stock_info() -> nightjar_policy::http::ServerInfo {
        let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state></root>";
        nightjar_policy::http::ServerInfo::parse(xml, 47989).unwrap()
    }

    pub fn native_info() -> nightjar_policy::http::ServerInfo {
        native_info_with("")
    }

    /// [`native_info`] with more elements in its answer.
    pub fn native_info_with(more: &str) -> nightjar_policy::http::ServerInfo {
        let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?><root status_code=\"200\"><hostname>PC</hostname><uniqueid>uid</uniqueid><HttpsPort>47984</HttpsPort><ExternalPort>47989</ExternalPort><PairStatus>1</PairStatus><currentgame>0</currentgame><state>SUNSHINE_SERVER_FREE</state><RustHostVersion>3.0.0</RustHostVersion><NativeApiVersion>1</NativeApiVersion><Permission>100859904</Permission></root>";
        let xml = xml.replace("</root>", &format!("{more}</root>"));
        nightjar_policy::http::ServerInfo::parse(&xml, 47989).unwrap()
    }

    pub fn info_lands(
        hosts: &mut super::Hosts,
        id: u64,
        mut info: nightjar_policy::http::ServerInfo,
    ) {
        if let Some(host) = hosts.get_mut(id) {
            super::merge_native(&mut info, host.native.capabilities.as_ref());
            host.info = Some(info);
            host.reach = super::Reach::Online;
            host.sync_classic();
        }
    }

    pub fn native_lands(hosts: &mut super::Hosts, id: u64, capabilities: NativeCapabilities) {
        if let Some(host) = hosts.get_mut(id) {
            host.native.capabilities = Some(capabilities);
            if let Some(info) = &mut host.info {
                super::merge_native(info, host.native.capabilities.as_ref());
            }
        }
    }

    pub fn native_caps(features: &[&str], shared_folders: bool) -> NativeCapabilities {
        let mut value: serde_json::Value = serde_json::from_str(include_str!(
            "../../native-api/tests/fixtures/capabilities.json"
        ))
        .unwrap();
        let listed = value["features"].as_array_mut().unwrap();
        listed.extend(features.iter().map(|f| serde_json::Value::from(*f)));
        value["permissions"]["shared_folders"] = shared_folders.into();
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn an_app_is_named_by_the_pcs_list_or_by_its_library() {
        let mut host = super::Host::new(1, super::HostRecord::default());
        let mut app = super::running_app_unlisted(&host, 7);
        assert_eq!(host.app_name(7), None);
        app.name = "Desktop".into();
        let saved = super::config::ClassicApps::of(&[app.clone()]);
        assert!(host.set_classic_apps(Some(saved)));
        assert_eq!(host.app_name(7), Some("Desktop"));
        app.name = "Low Res Desktop".into();
        host.apps = super::Apps::Loaded(super::Arc::new(vec![app]));
        assert_eq!(host.app_name(7), Some("Low Res Desktop"));
        assert_eq!(host.app_name(8), None);
    }

    #[test]
    fn a_chosen_picture_is_asked_for_in_place_of_the_pcs() {
        use super::pictures::{Chosen, OWN_TILE, PcApp};
        let picture = "3f0c5a52-9a1e-8c4d-a1b2-0123456789ab";
        let record = super::HostRecord {
            unique_id: "pc".into(),
            ..super::HostRecord::default()
        };
        let mut host = super::Host::new(1, record);
        let mut desktop = super::running_app_unlisted(&host, 7);
        desktop.name = "Desktop".into();
        desktop.art_version = "v1".into();
        let mut steam = desktop.clone();
        (steam.id, steam.name) = (8, "Steam".into());
        host.apps = super::Apps::Loaded(super::Arc::new(vec![desktop, steam]));
        assert_eq!(host.cover_request(7), None, "the PC is away");
        host.reach = super::Reach::Online;
        assert_eq!(host.cover_request(7), Some("v1"));

        let chosen = |app_id: u32, title: &str, picture: Option<&str>| Chosen {
            app: PcApp {
                host: "pc".into(),
                app_id,
                title: title.into(),
                ..PcApp::default()
            },
            picture: picture.map(str::to_owned),
        };
        host.chosen = super::Arc::new(vec![chosen(7, "Desktop", Some(picture))]);
        assert_eq!(host.cover_request(7), Some(picture));
        assert_eq!(host.cover_request(8), Some("v1"), "another app of it");
        assert_eq!(host.cover_version(7), "v1", "still the PC's own");
        host.reach = super::Reach::Offline;
        assert_eq!(host.cover_request(7), Some(picture), "it needs no PC");
        assert_eq!(host.begin_art(7, picture).as_deref(), Some(picture));
        assert_eq!(host.cover_request(7), None, "asked for once");

        // Sunshine gives an app a new number with its next cover.
        host.chosen = super::Arc::new(vec![chosen(70, "Desktop", None)]);
        assert_eq!(host.cover_request(7), Some(OWN_TILE));

        let mut hosts = super::Hosts::without_discovery(Vec::new(), super::Arc::new(|| {}));
        hosts.list.push(host);
        assert!(hosts.automatic_cover(1, 7).is_none(), "not what was chosen");
        hosts.automatic_art = Some((1, 7, super::Art::Missing));
        assert!(matches!(
            hosts.automatic_cover(1, 7),
            Some(super::Art::Missing)
        ));
        assert!(hosts.automatic_cover(1, 8).is_none());
        hosts.list[0].chosen = super::Arc::default();
        assert!(matches!(
            hosts.automatic_cover(1, 7),
            Some(super::Art::Loading)
        ));
    }

    #[test]
    fn empty_version_cover_art_is_replaced_when_versioned_cover_arrives() {
        let mut host = super::Host::new(1, super::HostRecord::default());
        assert!(host.art_wanted(7, ""));
        assert_eq!(host.begin_art(7, ""), Some(String::new()));
        assert!(
            !host.art_wanted(7, ""),
            "same empty version does not re-fetch"
        );
        assert!(
            host.art_wanted(7, "v1"),
            "non-empty version must replace initial empty-version art"
        );
        assert_eq!(host.begin_art(7, "v1"), Some("v1".to_owned()));
        assert!(!host.art_wanted(7, "v1"));
        assert!(
            !host.art_wanted(7, ""),
            "empty version never replaces a known versioned cover"
        );
        assert!(
            host.art_wanted(7, "v2"),
            "newer version replaces earlier version"
        );
        assert_eq!(host.begin_art(7, "v2"), Some("v2".to_owned()));
    }

    #[test]
    fn a_card_shows_the_middle_of_a_picture_in_its_own_shape() {
        use super::card_part;
        assert_eq!(card_part([1920, 620]), [408, 0, 1103, 620]);
        assert_eq!(card_part([1600, 900]), [0, 0, 1600, 900]);
        assert_eq!(card_part([600, 900]), [0, 281, 600, 338]);
        for size in [[1, 1], [1, 500], [500, 1]] {
            let [left, top, wide, high] = card_part(size);
            assert!(left + wide <= size[0] && top + high <= size[1] && wide * high > 0);
        }
    }

    #[test]
    fn add_pc_parses_v2_app_and_web_invites_inside_chat_messages() {
        let k = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
        let fp = "qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqo";
        let app = format!(
            "rubylight://invite#v=2&k={k}&fp={fp}&id=0123ABCD-ef&name=Living%20Room%20PC&exp=1900000000&perm=c"
        );
        let web = format!(
            "https://rubylight.de/invite#v=2&k={k}&fp={fp}&id=0123ABCD-ef&name=Living%20Room%20PC&exp=1900000000&perm=c"
        );
        let web_slash = format!(
            "https://rubylight.de/invite/#v=2&k={k}&fp={fp}&id=0123ABCD-ef&name=Living%20Room%20PC&exp=1900000000&perm=c"
        );
        for pasted in [
            app.clone(),
            web.clone(),
            web_slash.clone(),
            format!("Hey! Hop in my game:\n{app}\nSee you there!"),
            format!("Play with me on Rubylight! <{web}> (paste under Add PC)"),
            format!("Come join: {web_slash}."),
        ] {
            let entry = super::parse_entry(&pasted).unwrap_or_else(|e| panic!("{pasted}: {e}"));
            match entry {
                super::Entry::Invite(inv) => {
                    assert!(inv.is_v2());
                    assert_eq!(inv.shown_name(), "Living Room PC");
                    assert_eq!(inv.permission(), "controller");
                }
                other => panic!("expected Invite for {pasted}, got {other:?}"),
            }
        }
        assert_eq!(
            super::parse_entry(&format!("Try this: https://rubylight.de/invite#v=3&k={k}")),
            Err(super::INVITE_NEWER)
        );
    }
}
