//! `ConsoleRepository`: merges cached + live host libraries across PCs via
//! `nightjar_policy::console`, coordinates parallel `std::thread::scope` host refreshes with a
//! 5-minute capability retry cooldown, tracks active host `Session`s, and repairs renumbered
//! classic favourite `app_id`s.

use super::store::{FavouritesStore, HiddenStore, LibraryCacheStore, RecentsStore};
pub use super::transport::HostClientTransport;
use nightjar_policy::console::{
    classic_library, continue_playing, merge_rich_library, split_hidden, ClassicApps, Continue,
    Entry, Favourite, HomeProjection, LibraryFilter, Recent, RichSource, Sort, Source,
};
use nightjar_policy::http::native_api::library::Library;
use nightjar_policy::http::native_api::session::Session;
use nightjar_policy::http::{
    AddedGame, NativeCapabilities, NativeLibrary, FEATURE_LIBRARY_UNADDED,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// Minimum wait before retrying a failed `GET /capabilities` probe on an online host.
pub const FEATURES_RETRY_COOLDOWN: Duration = Duration::from_secs(300);
/// Refresh cached capabilities periodically without requiring a process restart.
const CAPS_REFRESH_TTL: Duration = Duration::from_secs(300);

/// Metadata describing one paired/known host supplied by the platform host registry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostDescriptor {
    pub uuid: String,
    pub name: String,
    pub online: bool,
    pub paired: bool,
    pub is_native: bool,
    pub address: String,
    pub http_port: u16,
    pub https_port: u16,
    pub server_cert_pem: Option<String>,
    pub classic_apps: Option<ClassicApps>,
    pub running_app_id: Option<i32>,
    pub running_app_uuid: Option<String>,
    #[serde(default)]
    pub resume_only: bool,
}

/// Network transport used by [`ConsoleRepository::refresh`] and [`ConsoleRepository::add_to_library`].
pub trait NativeTransport: Send + Sync {
    fn capabilities(&self, host: &HostDescriptor) -> Result<NativeCapabilities, String>;
    fn library(
        &self,
        host: &HostDescriptor,
        include_unadded: bool,
    ) -> Result<NativeLibrary, String>;
    fn session(&self, host: &HostDescriptor) -> Result<Session, String>;
    fn add_to_library(
        &self,
        host: &HostDescriptor,
        game_id: &str,
    ) -> Result<Option<AddedGame>, String>;
}

/// Per-host status tracked across refreshes for `ConsoleSnapshot::host_states`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostSnapshotState {
    pub uuid: String,
    pub name: String,
    pub status: String,
    pub fetched_at_ms: u64,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_kind: Option<String>,
    pub features: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub capabilities_fetched: bool,
}

/// Complete snapshot exposed by [`ConsoleRepository::cached`] and [`ConsoleRepository::refresh`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConsoleSnapshot {
    pub titles: Vec<Entry>,
    pub hidden_titles: Vec<Entry>,
    pub continue_playing: Vec<Continue>,
    pub recents: Vec<Recent>,
    pub starred: Vec<Favourite>,
    pub sessions: BTreeMap<String, Session>,
    pub host_states: Vec<HostSnapshotState>,
    pub library_revision: String,
    pub has_any_library: bool,
}

#[derive(Default)]
struct RepoState {
    capabilities: HashMap<String, NativeCapabilities>,
    capabilities_fetched_at: HashMap<String, Instant>,
    cached_features: HashMap<String, Vec<String>>,
    features_retry_at: HashMap<String, Instant>,
    libraries: HashMap<String, Arc<NativeLibrary>>,
    /// The library and features each PC's file holds, as loaded or last written: a read that
    /// brings the same is not written again.
    saved: HashMap<String, (Arc<NativeLibrary>, Vec<String>)>,
    fetched_at_ms: HashMap<String, u64>,
    errors: HashMap<String, String>,
    live: HashMap<String, bool>,
    sessions: HashMap<String, Session>,
    clear_gen: u64,
    forget_gen: HashMap<String, u64>,
}

/// Unified console repository coordinating disk stores, parallel host refreshes, and pure merge logic.
pub struct ConsoleRepository {
    base_dir: std::path::PathBuf,
    libraries: LibraryCacheStore,
    recents: RecentsStore,
    favourites: FavouritesStore,
    hidden: HiddenStore,
    state: RwLock<RepoState>,
}

/// A consistent view of one host. Immutable native libraries outlive the state lock
/// and remain usable if a parallel refresh replaces the cache entry.
struct HostSource<'a> {
    id: u64,
    host: &'a HostDescriptor,
    native: Option<Arc<NativeLibrary>>,
    classic: Option<Library>,
    session: Option<Session>,
    host_control: bool,
}

impl HostDescriptor {
    fn uses_native_library(&self) -> bool {
        self.paired && self.is_native && !self.uuid.is_empty()
    }
}

impl ConsoleRepository {
    pub fn new(base_dir: impl AsRef<Path>) -> Self {
        let base_dir = base_dir.as_ref().to_path_buf();
        Self {
            libraries: LibraryCacheStore::new(&base_dir),
            recents: RecentsStore::new(&base_dir),
            favourites: FavouritesStore::new(&base_dir),
            hidden: HiddenStore::new(&base_dir),
            base_dir,
            state: RwLock::new(RepoState::default()),
        }
    }

    pub fn base_dir(&self) -> &Path {
        &self.base_dir
    }

    pub fn library_store(&self) -> &LibraryCacheStore {
        &self.libraries
    }

    pub fn recents_store(&self) -> &RecentsStore {
        &self.recents
    }

    pub fn favourites_store(&self) -> &FavouritesStore {
        &self.favourites
    }

    pub fn hidden_store(&self) -> &HiddenStore {
        &self.hidden
    }

    /// Clears transient in-memory host/session state (used in tests or host teardown).
    pub fn clear_in_memory_cache(&self) {
        if let Ok(mut guard) = self.state.write() {
            let next_gen = guard.clear_gen.wrapping_add(1);
            *guard = RepoState {
                clear_gen: next_gen,
                ..RepoState::default()
            };
        }
    }

    pub fn host_control_for(&self, host_id: &str) -> bool {
        self.state
            .read()
            .unwrap()
            .capabilities
            .get(host_id)
            .is_some_and(|c| c.capabilities.permissions.host_control)
    }

    /// Loads the current snapshot from disk + in-memory session state with zero network I/O.
    pub fn cached(&self, hosts: &[HostDescriptor]) -> ConsoleSnapshot {
        self.build_snapshot(hosts, false, &HashSet::new())
    }

    /// Refreshes online native hosts in parallel via `std::thread::scope`, persists updated
    /// libraries to `LibraryCacheStore`, updates active `sessions`, and returns the merged snapshot.
    pub fn refresh(
        &self,
        hosts: &[HostDescriptor],
        transport: &dyn NativeTransport,
    ) -> ConsoleSnapshot {
        let now_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        self.refresh_at(hosts, transport, now_unix_ms)
    }

    /// Refreshes online native hosts using caller-provided `now_unix_ms` for persisted timestamps.
    pub fn refresh_at(
        &self,
        hosts: &[HostDescriptor],
        transport: &dyn NativeTransport,
        now_unix_ms: u64,
    ) -> ConsoleSnapshot {
        let now = Instant::now();
        struct RefreshResult {
            uuid: String,
            forget_gen: u64,
            capabilities: Option<Result<NativeCapabilities, String>>,
            features: Vec<String>,
            library: Result<NativeLibrary, String>,
            session: Option<Session>,
        }

        // Snapshot only the hosts we'll contact. The worker needs feature names,
        // not another copy of a fresh capabilities response or a cached library.
        let (start_clear_gen, jobs) = {
            let state = self.state.read().unwrap();
            let jobs: Vec<_> = hosts.iter()
                .filter(|host| host.online && host.uses_native_library())
                .map(|host| {
                    let id = &host.uuid;
                    let known = state.capabilities.get(id);
                    let fresh = known.is_some() && state.capabilities_fetched_at.get(id)
                        .is_some_and(|&at| now.saturating_duration_since(at) < CAPS_REFRESH_TTL);
                    let probe = !fresh && state.features_retry_at.get(id).is_none_or(|&until| now >= until);
                    let fallback = known.map(|c| &c.capabilities.features)
                        .or_else(|| state.cached_features.get(id)).cloned();
                    let generation = state.forget_gen.get(id).copied().unwrap_or(0);
                    (host, generation, probe, fallback)
                })
                .collect();
            (state.clear_gen, jobs)
        };

        let results = Mutex::new(Vec::with_capacity(jobs.len()));
        std::thread::scope(|scope| {
            for (host, forget_gen, probe, fallback) in jobs {
                let results = &results;
                scope.spawn(move || {
                    let capabilities = probe.then(|| transport.capabilities(host));
                    // A successful live probe supersedes disk. Read cached features
                    // only if both the host and memory have no answer.
                    let features = capabilities.as_ref().and_then(|result| result.as_ref().ok())
                        .map(|caps| caps.capabilities.features.clone())
                        .or(fallback)
                        .or_else(|| self.libraries.load_entry(&host.uuid).map(|(_, _, features)| features))
                        .unwrap_or_default();
                    let include_unadded = features.iter().any(|f| f == FEATURE_LIBRARY_UNADDED);
                    let library = transport.library(host, include_unadded);
                    let session = transport.session(host).ok();
                    results.lock().unwrap().push(RefreshResult {
                        uuid: host.uuid.clone(), forget_gen, capabilities, features, library, session,
                    });
                });
            }
        });

        let collected = results.into_inner().unwrap();
        let mut newly_fetched_caps = HashSet::new();
        {
            let mut guard = self.state.write().unwrap();
            if guard.clear_gen == start_clear_gen {
                for result in collected {
                    let uuid = result.uuid;
                    if guard.forget_gen.get(&uuid).copied().unwrap_or(0) != result.forget_gen {
                        continue;
                    }
                    match result.capabilities {
                        Some(Ok(caps)) => {
                            newly_fetched_caps.insert(uuid.clone());
                            guard.cached_features.insert(uuid.clone(), result.features.clone());
                            guard.capabilities.insert(uuid.clone(), caps);
                            guard.capabilities_fetched_at.insert(uuid.clone(), Instant::now());
                            guard.features_retry_at.remove(&uuid);
                        }
                        failure_or_cached => {
                            if !result.features.is_empty() && !guard.cached_features.contains_key(&uuid) {
                                guard.cached_features.insert(uuid.clone(), result.features.clone());
                            }
                            if failure_or_cached.is_some() {
                                guard.features_retry_at.insert(uuid.clone(), Instant::now() + FEATURES_RETRY_COOLDOWN);
                            }
                        }
                    }
                    match result.library {
                        Ok(l) => {
                            let library = Arc::new(l);
                            let same = guard.saved.get(&uuid).is_some_and(|(saved, features)| {
                                *saved == library && *features == result.features
                            });
                            // The file is looked for as well: forgetting the PC elsewhere in the
                            // app removes it.
                            if !(same && self.libraries.has_host(&uuid)) {
                                let written = self.libraries.save_entry(
                                    &uuid,
                                    &library,
                                    now_unix_ms,
                                    &result.features,
                                );
                                if written.is_ok() {
                                    let entry = (library.clone(), result.features);
                                    guard.saved.insert(uuid.clone(), entry);
                                } else {
                                    guard.saved.remove(&uuid);
                                }
                            }
                            guard.libraries.insert(uuid.clone(), library);
                            guard.fetched_at_ms.insert(uuid.clone(), now_unix_ms);
                            guard.errors.remove(&uuid);
                            guard.live.insert(uuid.clone(), true);
                        }
                        Err(err) => {
                            guard.errors.insert(uuid.clone(), err);
                            guard.live.insert(uuid.clone(), false);
                        }
                    }
                    if let Some(s) = result.session {
                        guard.sessions.insert(uuid, s);
                    } else {
                        guard.sessions.remove(&uuid);
                    }
                }
            }
        }

        self.build_snapshot(hosts, true, &newly_fetched_caps)
    }

    /// Adds an unadded game to `host`'s library (`POST /api/native/v1/library/add`).
    /// Does not mutate the cached library snapshot; callers refresh the host when ready.
    pub fn add_to_library(
        &self,
        host: &HostDescriptor,
        game_id: &str,
        transport: &dyn NativeTransport,
    ) -> Result<Option<AddedGame>, String> {
        transport.add_to_library(host, game_id)
    }

    pub fn set_favourite(&self, entry: Favourite) -> Result<bool, String> {
        self.favourites.toggle(entry)
    }

    pub fn set_favourite_explicit(&self, entry: Favourite, starred: bool) -> Result<(), String> {
        self.favourites.set_explicit(entry, starred)
    }

    pub fn is_favourite(&self, host_id: &str, install_id: &str, app_id: u32) -> bool {
        self.favourites.is_favourite(host_id, install_id, app_id)
    }

    pub fn set_hidden(&self, keys: Vec<Favourite>, hidden: bool) -> Result<bool, String> {
        self.hidden.set_hidden(keys, hidden)
    }

    pub fn forget_host(&self, host_id: &str) {
        if host_id.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.state.write() {
            guard
                .forget_gen
                .entry(host_id.to_owned())
                .and_modify(|g| *g = g.wrapping_add(1))
                .or_insert(1);
            guard.capabilities.remove(host_id);
            guard.capabilities_fetched_at.remove(host_id);
            guard.cached_features.remove(host_id);
            guard.features_retry_at.remove(host_id);
            guard.libraries.remove(host_id);
            guard.saved.remove(host_id);
            guard.fetched_at_ms.remove(host_id);
            guard.errors.remove(host_id);
            guard.live.remove(host_id);
            guard.sessions.remove(host_id);
            self.libraries.forget(host_id);
        } else {
            self.libraries.forget(host_id);
        }
        let _ = self.recents.forget_host(host_id);
        let _ = self.favourites.forget_host(host_id);
        let _ = self.hidden.forget_host(host_id);
        let _ = super::pictures::ChosenPictures::open(&self.base_dir).forget_host(host_id);
        let _ = crate::hosts::HostMetaStore::open(&self.base_dir).forget(host_id);
    }

    pub fn project_home(
        &self,
        hosts: &[HostDescriptor],
        filter: &LibraryFilter,
        query: &str,
        sort: Sort,
    ) -> HomeProjection {
        let owned = self.prepare_sources(hosts);
        let sources: Vec<Source<'_>> = owned.iter().map(HostSource::as_source).collect();
        let rich: Vec<RichSource<'_>> = owned.iter().map(HostSource::as_rich).collect();
        let hidden_keys = self.hidden.list();
        let recents = self.recents.list();
        let all = merge_rich_library(&rich);
        let (shown, hidden_entries) = split_hidden(all, &sources, &hidden_keys);
        nightjar_policy::console::filters::project_home(
            &shown,
            &hidden_entries,
            &sources,
            &recents,
            filter,
            query,
            sort,
        )
    }

    fn load_missing_libraries(&self, hosts: &[HostDescriptor]) {
        let mut state = self.state.write().unwrap();
        for host in hosts {
            let id = &host.uuid;
            if !host.uses_native_library() || state.libraries.contains_key(id) {
                continue;
            }
            if let Some((library, fetched_ms, features)) = self.libraries.load_entry(id) {
                let library = Arc::new(library);
                state.saved.insert(id.clone(), (library.clone(), features.clone()));
                state.libraries.insert(id.clone(), library);
                if fetched_ms > 0 {
                    state.fetched_at_ms.entry(id.clone()).or_insert(fetched_ms);
                }
                if !features.is_empty() {
                    state.cached_features.entry(id.clone()).or_insert(features);
                }
            }
        }
    }

    fn prepare_sources<'a>(&self, hosts: &'a [HostDescriptor]) -> Vec<HostSource<'a>> {
        let mut state = self.state.read().unwrap();
        if hosts.iter().any(|h| h.uses_native_library() && !state.libraries.contains_key(&h.uuid)) {
            drop(state);
            self.load_missing_libraries(hosts);
            state = self.state.read().unwrap();
        }
        let mut out: Vec<_> = hosts.iter().enumerate().map(|(index, host)| HostSource {
            id: index as u64 + 1,
            host,
            native: state.libraries.get(&host.uuid).filter(|_| host.uses_native_library()).cloned(),
            classic: None,
            session: state.sessions.get(&host.uuid).filter(|_| host.online).cloned(),
            host_control: state.capabilities.get(&host.uuid)
                .is_some_and(|c| c.capabilities.permissions.host_control),
        }).collect();
        drop(state);
        for source in &mut out {
            let host = source.host;
            if source.native.is_none() && host.paired && let Some(apps) = &host.classic_apps {
                let running = host.running_app_id.map(|id| (id, host.running_app_uuid.as_deref()));
                source.classic = Some(classic_library(apps, running));
            }
        }
        out
    }

    fn build_snapshot(
        &self,
        hosts: &[HostDescriptor],
        is_refresh: bool,
        newly_fetched_caps: &HashSet<String>,
    ) -> ConsoleSnapshot {
        let owned = self.prepare_sources(hosts);
        let sources: Vec<Source<'_>> = owned.iter().map(HostSource::as_source).collect();
        let rich: Vec<RichSource<'_>> = owned.iter().map(HostSource::as_rich).collect();
        let hidden_keys = self.hidden.for_sources(&sources);
        let recents = self.recents.list();
        let favs = self.favourites.for_sources(&sources);

        let all = merge_rich_library(&rich);
        let (titles, hidden_titles) = split_hidden(all, &sources, &hidden_keys);
        let continue_list = continue_playing(&sources);

        let rev_parts: Vec<String> = sources.iter().filter_map(|s| {
            s.library.map(|l| format!("{}:{}", s.unique_id, l.revision))
        }).collect();
        let library_revision = rev_parts.join("|");
        let has_any_library = sources.iter().any(|s| {
            s.paired && s.library.is_some_and(|l| !l.games.is_empty())
        }) || self.libraries.has_any();

        let (sessions, host_states): (BTreeMap<String, Session>, Vec<HostSnapshotState>) = {
            let guard = self.state.read().unwrap();
            let sessions = hosts
                .iter()
                .filter(|h| h.paired && h.online)
                .filter_map(|h| {
                    guard
                        .sessions
                        .get(&h.uuid)
                        .map(|s| (h.uuid.clone(), s.clone()))
                })
                .collect();
            let host_states = hosts
                .iter()
                .zip(&sources)
                .filter(|(h, _)| h.paired && !h.resume_only)
                .map(|(h, source)| {
                    let has_lib = source.library.is_some();
                    let is_classic = source.classic;
                    let is_live = is_refresh && guard.live.get(&h.uuid).copied().unwrap_or(false);
                    let (error_kind, err) = match guard.errors.get(&h.uuid) {
                        Some(raw) => split_error_kind(raw),
                        None => (None, None),
                    };
                    let status = if !has_lib {
                        "UNAVAILABLE"
                    } else if is_classic {
                        "CLASSIC"
                    } else if h.online && is_live {
                        "LIVE"
                    } else {
                        "CACHED"
                    };
                    let fetched_at_ms = guard.fetched_at_ms.get(&h.uuid).copied().unwrap_or(0);
                    let features = guard
                        .capabilities
                        .get(&h.uuid)
                        .map(|c| c.capabilities.features.clone())
                        .or_else(|| guard.cached_features.get(&h.uuid).cloned())
                        .unwrap_or_default();
                    HostSnapshotState {
                        uuid: h.uuid.clone(),
                        name: h.name.clone(),
                        status: status.to_owned(),
                        fetched_at_ms,
                        error: err,
                        error_kind,
                        features,
                        capabilities_fetched: newly_fetched_caps.contains(&h.uuid),
                    }
                })
                .collect();
            (sessions, host_states)
        };

        ConsoleSnapshot {
            titles,
            hidden_titles,
            continue_playing: continue_list,
            recents,
            starred: favs,
            sessions,
            host_states,
            library_revision,
            has_any_library,
        }
    }

    #[cfg(test)]
    pub(crate) fn expire_capabilities_for_test(&self, uuid: &str) {
        let ts = Instant::now() - (CAPS_REFRESH_TTL + Duration::from_secs(1));
        self.state.write().unwrap().capabilities_fetched_at.insert(uuid.to_owned(), ts);
    }
}

fn split_error_kind(raw: &str) -> (Option<String>, Option<String>) {
    if let Some(rest) = raw.strip_prefix("__nj_kind:")
        && let Some((kind, msg)) = rest.split_once("__")
    {
        return (Some(kind.to_owned()), Some(msg.to_owned()));
    }
    (None, Some(raw.to_owned()))
}

impl HostSource<'_> {
    fn as_source(&self) -> Source<'_> {
        let native = self.native.as_deref();
        Source {
            id: self.id,
            unique_id: &self.host.uuid,
            name: &self.host.name,
            online: self.host.online,
            paired: self.host.paired,
            library: native.map(|n| &n.library).or(self.classic.as_ref()),
            classic: self.classic.is_some() || !self.host.is_native,
            last_played: native.map(|n| &n.last_played).filter(|map| !map.is_empty()),
            playtime_minutes: native.map(|n| &n.playtime_minutes).filter(|map| !map.is_empty()),
            collections: native.map(|n| &n.collections).filter(|map| !map.is_empty()),
            session: self.session.as_ref(),
            host_control: self.host_control,
            resume_only: self.host.resume_only,
        }
    }

    fn as_rich(&self) -> RichSource<'_> {
        RichSource {
            source: self.as_source(),
            extra: self.native.as_ref().map(|n| n.extra.as_slice()),
        }
    }
}
