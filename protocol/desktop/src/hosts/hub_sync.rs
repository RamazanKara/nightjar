//! Host Hub Sync worker driver (`Lane::Asked`), outbox reconciliation, conflict auto-merge
//! and manual resolution, and SHA-256 ETag cover download handoff to `hosts/covers.rs`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use nightjar_core::http::native_api::error::ErrorCode;
use nightjar_core::http::native_api::hub::ProfileWrite;
use nightjar_core::http::{
    ClientIdentity, Error as HttpError, Feature, HostClient, HubCoverResult, HubDeleteResult,
    HubPutResult, HubSnapshotResult,
};
use nightjar_desktop_ui::hosts_model::HubStateView;
use nightjar_desktop_ui::ui::HubConflictChoice;
use nightjar_policy::hub_sync::{
    ConflictChoice, OutboxOp, SyncEngine, SyncStatus, covers_to_fetch, stale_local_cover_ids,
};

use super::hub_cache;
use super::{Event, Host, Hosts, Lane, Waker, client_for};
use crate::config::{HostRecord, Store};

const COVER_EVENT_BATCH_SIZE: usize = 8;

struct CoverJob {
    identity: Arc<ClientIdentity>,
    record: HostRecord,
    addr: String,
    unique_id: String,
    store_dir: Option<PathBuf>,
    epoch: u64,
    persist_epoch: Arc<AtomicU64>,
    expected_epoch: u64,
    cover_versions: HashMap<u32, String>,
    missing: Vec<u32>,
    local_etags: BTreeMap<u32, String>,
}

#[derive(Default)]
struct CoverEtagState {
    epoch: u64,
    etags: BTreeMap<u32, String>,
}

type CoverCacheKey = (PathBuf, String);

fn active_cover_hosts() -> &'static Mutex<HashMap<usize, Option<CoverJob>>> {
    static ACTIVE: OnceLock<Mutex<HashMap<usize, Option<CoverJob>>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cover_etag_states() -> &'static Mutex<HashMap<CoverCacheKey, CoverEtagState>> {
    static STATES: OnceLock<Mutex<HashMap<CoverCacheKey, CoverEtagState>>> = OnceLock::new();
    STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

struct ActiveCoverGuard {
    key: usize,
    armed: bool,
}

impl ActiveCoverGuard {
    fn new(key: usize) -> Self {
        Self { key, armed: true }
    }
}

impl Drop for ActiveCoverGuard {
    fn drop(&mut self) {
        if self.armed {
            let mut map = active_cover_hosts()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.remove(&self.key);
        }
    }
}

fn enqueue_cover_job(key: usize, job: CoverJob) -> Option<CoverJob> {
    let mut active = active_cover_hosts()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(pending_slot) = active.get_mut(&key) {
        *pending_slot = Some(job);
        return None;
    }
    active.insert(key, None);
    Some(job)
}

fn next_cover_job(key: usize, guard: &mut ActiveCoverGuard) -> Option<CoverJob> {
    let mut active = active_cover_hosts()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    match active.get_mut(&key) {
        Some(slot) if slot.is_some() => slot.take(),
        _ => {
            active.remove(&key);
            guard.armed = false;
            None
        }
    }
}

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

pub(super) fn hub_view_from_engine(engine: &SyncEngine) -> HubStateView {
    HubStateView {
        status: engine.status,
        snapshot_revision: engine.snapshot.as_ref().map_or(0, |s| s.snapshot_revision),
        profiles: engine.effective_profiles(),
        input_decks: engine.input_decks().to_vec(),
        host_overrides: engine.host_overrides().to_vec(),
        pending_outbox_count: engine.outbox.len(),
        conflict: engine.conflict.clone().map(Box::new),
        error: engine.last_error.clone(),
    }
}

impl Host {
    pub(super) fn refresh_native_hub_view(&mut self) {
        self.native.hub = hub_view_from_engine(&self.hub_engine);
    }

    pub(super) fn app_cover_versions(&self) -> HashMap<u32, String> {
        let mut out = HashMap::new();
        if let Some(lib) = &self.native.library {
            for game in &lib.games {
                out.insert(game.app_id, game.artwork.version.clone());
            }
        }
        out
    }
}

/// Builds a host-valid copy profile ID (`^[a-z0-9][a-z0-9_-]{0,62}$`) from `base_id` and `now_ms`
/// without slicing mid-codepoint on non-ASCII inputs.
pub(crate) fn copy_profile_id(base_id: &str, now_ms: u64) -> String {
    let suffix = (now_ms % 100_000).to_string();
    let max_prefix = 63usize.saturating_sub(suffix.len() + 1);
    let sanitized: String = base_id
        .chars()
        .filter_map(|c| {
            let lower = c.to_ascii_lowercase();
            (lower.is_ascii_lowercase() || lower.is_ascii_digit() || matches!(lower, '_' | '-'))
                .then_some(lower)
        })
        .skip_while(|c| matches!(c, '_' | '-'))
        .take(max_prefix)
        .collect();
    let prefix = if sanitized.is_empty() {
        "profile"
    } else {
        sanitized.as_str()
    };
    format!("{prefix}-{suffix}")
}

fn status_after_local_mutation(host: &Host) -> SyncStatus {
    if host.hub_engine.outbox.is_empty() {
        if host.hub_engine.conflict.is_some() {
            SyncStatus::ConflictPending
        } else if host.reach == super::Reach::Online && host.hub_engine.snapshot.is_some() {
            SyncStatus::Synced
        } else {
            SyncStatus::OfflineDegraded
        }
    } else if host.reach == super::Reach::Online {
        SyncStatus::ReconcilingOutbox
    } else {
        SyncStatus::OfflineDegraded
    }
}

impl Hosts {
    /// Loads cached `hub/<unique_id>/{snapshot,outbox,cover_etags}.json` for offline startup.
    pub fn load_cached_hubs(&mut self, store: &Store) {
        self.store_dir = Some(store.dir().to_path_buf());
        hub_cache::migrate_host_caches(store, self.list.iter_mut().map(|host| &mut host.record));
        for host in &mut self.list {
            if host.record.server_certificate.is_some() && !host.record.unique_id.is_empty() {
                let cached = hub_cache::load_host_cache(store.dir(), &host.record.unique_id);
                // Older clients folded punctuation into underscores. Never replay another
                // PC's pending profile changes from a colliding directory.
                if cached
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.host_unique_id != host.record.server_id())
                {
                    continue;
                }
                let mut engine = SyncEngine::from_cached(cached.snapshot, cached.outbox);
                if engine.snapshot.is_none() && engine.outbox.is_empty() {
                    engine.status = SyncStatus::Unsupported;
                }
                host.hub_engine = engine;
                host.hub_cover_etags = cached.cover_etags;
                host.refresh_native_hub_view();
            }
        }
    }

    /// Starts one Hub Sync cycle on `Lane::Asked` if the PC offers `Feature::HubSync`.
    pub fn sync_hub(&mut self, id: u64) {
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let store_dir = self.store_dir.clone();
        let Some(host) = self.get_mut(id) else {
            return;
        };
        let supported = host
            .info
            .as_ref()
            .is_some_and(|info| info.capabilities.has(Feature::HubSync));
        if !supported || host.record.server_certificate.is_none() {
            return;
        }
        if host.hub_inflight {
            host.hub_resync_pending = true;
            return;
        }
        host.hub_inflight = true;
        host.hub_resync_pending = false;
        let epoch = host.native_epoch;
        let seq = host.hub_seq;
        let persist_epoch = Arc::clone(&host.hub_persist_epoch);
        let expected_epoch = persist_epoch.load(Ordering::Acquire);
        let record = host.connect_record();
        let addr = host.connect_address().to_owned();
        let mut engine = host.hub_engine.clone();
        let mut etags = host.hub_cover_etags.clone();
        let cover_versions = host.app_cover_versions();

        if !self.run_on(id, Lane::Asked, move || {
            let Ok(client) = client_for(&identity, &record, &addr) else {
                engine.on_offline(Some("PC client connection unavailable.".into()));
                return Some(Event::HubSync {
                    id,
                    epoch,
                    seq,
                    engine: Box::new(engine),
                    cover_etags: etags,
                    updated_covers: Vec::new(),
                });
            };
            let updated_covers = sync_hub_cycle(
                &client,
                &mut engine,
                &mut etags,
                store_dir.as_deref(),
                &record,
                &cover_versions,
                now_unix_ms(),
                &persist_epoch,
                expected_epoch,
            );
            Some(Event::HubSync {
                id,
                epoch,
                seq,
                engine: Box::new(engine),
                cover_etags: etags,
                updated_covers,
            })
        }) && let Some(host) = self.get_mut(id)
        {
            host.hub_inflight = false;
        }
    }

    /// Downloads missing Hub covers onto [`Hosts::art_pool`] without blocking `Lane::Asked`.
    /// Deduplicated per host; newer snapshots replace any pending queue for the running worker.
    pub(super) fn sync_hub_covers(&mut self, id: u64) {
        if cfg!(feature = "demo-library") {
            return;
        }
        let Some(identity) = self.identity.clone() else {
            return;
        };
        let store_dir = self.store_dir.clone();
        let Some(host) = self.get(id) else {
            return;
        };
        let supported = host
            .info
            .as_ref()
            .is_some_and(|info| info.capabilities.has(Feature::HubSync));
        if !supported
            || host.record.server_certificate.is_none()
            || matches!(
                host.hub_engine.status,
                SyncStatus::OfflineDegraded | SyncStatus::PermissionDenied
            )
        {
            return;
        }
        let Some(snap) = host.hub_engine.snapshot.as_ref() else {
            return;
        };
        let missing: Vec<u32> = covers_to_fetch(&snap.covers, &host.hub_cover_etags)
            .into_iter()
            .map(|c| c.app_id)
            .collect();
        if missing.is_empty() {
            return;
        }
        let persist_epoch = Arc::clone(&host.hub_persist_epoch);
        let key = Arc::as_ptr(&persist_epoch) as usize;
        let expected_epoch = persist_epoch.load(Ordering::Acquire);
        let job = CoverJob {
            identity,
            record: host.connect_record(),
            addr: host.connect_address().to_owned(),
            unique_id: host.record.unique_id.clone(),
            store_dir,
            epoch: host.native_epoch,
            persist_epoch,
            expected_epoch,
            cover_versions: host.app_cover_versions(),
            missing,
            local_etags: host.hub_cover_etags.clone(),
        };
        let Some(job) = enqueue_cover_job(key, job) else {
            return;
        };
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        let covers = host.library_jobs.clone();
        // Behind every cover the launcher asks for.
        self.art_pool.run(0, move || {
            let _covers = covers;
            let mut current = job;
            let mut guard = ActiveCoverGuard::new(key);
            loop {
                run_cover_sync_job(id, &current, &sender, &waker);
                match next_cover_job(key, &mut guard) {
                    Some(next_job) => current = next_job,
                    None => break,
                }
            }
        });
    }

    /// Queues a local profile write (`PUT`) to disk immediately and syncs if online.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn queue_hub_put(&mut self, id: u64, profile_id: String, write: ProfileWrite) {
        let store_dir = self.store_dir.clone();
        let now = now_unix_ms();
        let Some(host) = self.get_mut(id) else {
            return;
        };
        host.hub_seq = host.hub_seq.wrapping_add(1);
        host.hub_persist_epoch.fetch_add(1, Ordering::AcqRel);
        host.hub_engine.queue_put(profile_id, write, now);
        host.hub_engine.status = status_after_local_mutation(host);
        if let Some(ref dir) = store_dir
            && !host.record.unique_id.is_empty()
        {
            let _ = hub_cache::save_outbox(dir, &host.record.unique_id, &host.hub_engine.outbox);
        }
        host.refresh_native_hub_view();
        self.sync_hub(id);
    }

    /// Queues a local profile delete (`DELETE`) to disk immediately and syncs if online.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn queue_hub_delete(&mut self, id: u64, profile_id: &str) {
        let store_dir = self.store_dir.clone();
        let now = now_unix_ms();
        let Some(host) = self.get_mut(id) else {
            return;
        };
        host.hub_seq = host.hub_seq.wrapping_add(1);
        host.hub_persist_epoch.fetch_add(1, Ordering::AcqRel);
        host.hub_engine.queue_delete(profile_id, now);
        host.hub_engine.status = status_after_local_mutation(host);
        if let Some(ref dir) = store_dir
            && !host.record.unique_id.is_empty()
        {
            let _ = hub_cache::save_outbox(dir, &host.record.unique_id, &host.hub_engine.outbox);
        }
        host.refresh_native_hub_view();
        self.sync_hub(id);
    }

    /// Applies the user's conflict choice (`KeepMine` / `UseHost` / `SaveAsCopy`) and resumes sync.
    pub fn resolve_hub_conflict(&mut self, id: u64, choice: HubConflictChoice) {
        let store_dir = self.store_dir.clone();
        let now = now_unix_ms();
        let Some(host) = self.get_mut(id) else {
            return;
        };
        host.hub_seq = host.hub_seq.wrapping_add(1);
        host.hub_persist_epoch.fetch_add(1, Ordering::AcqRel);
        let policy_choice = match choice {
            HubConflictChoice::KeepMine => ConflictChoice::KeepMine,
            HubConflictChoice::UseHost => ConflictChoice::UseHost,
            HubConflictChoice::SaveAsCopy => {
                let conflict = host.hub_engine.conflict.as_ref();
                let base_id = conflict.map_or("profile", |c| c.id.as_str());
                let new_id = copy_profile_id(base_id, now);
                let base_name = conflict.map_or("Profile", |c| c.local.name.as_str());
                let new_name = capped_copy_name(base_name);
                ConflictChoice::SaveAsCopy { new_id, new_name }
            }
        };
        host.hub_engine.resolve_conflict(policy_choice, now);
        if let Some(ref dir) = store_dir
            && !host.record.unique_id.is_empty()
        {
            let _ = hub_cache::save_snapshot(
                dir,
                &host.record.unique_id,
                host.hub_engine.snapshot.as_ref(),
            );
            let _ = hub_cache::save_outbox(dir, &host.record.unique_id, &host.hub_engine.outbox);
        }
        host.refresh_native_hub_view();
        if !host.hub_engine.outbox.is_empty() {
            self.sync_hub(id);
        }
    }
}

/// Runs one blocking Hub Sync pass: conditional snapshot, outbox replay + 3-way merge, ETag covers.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_hub_cycle(
    client: &HostClient,
    engine: &mut SyncEngine,
    cover_etags: &mut BTreeMap<u32, String>,
    store_dir: Option<&Path>,
    record: &HostRecord,
    _cover_versions: &HashMap<u32, String>,
    _now_ms: u64,
    persist_epoch: &AtomicU64,
    expected_epoch: u64,
) -> Vec<u32> {
    let updated_covers = Vec::new();
    let unique_id = &record.unique_id;
    // A revision alone cannot identify the respondent before replaying local writes.
    let etag = if engine.outbox.is_empty() {
        engine.snapshot_etag.as_deref()
    } else {
        None
    };
    match checked_snapshot(client, record.server_id(), etag) {
        Ok(HubSnapshotResult::Modified { snapshot, etag }) => {
            engine.apply_snapshot_200(snapshot, etag);
        }
        Ok(HubSnapshotResult::NotModified) => {
            engine.apply_snapshot_304();
        }
        Err(err) if is_permission_error(&err) => {
            engine.on_forbidden(err.to_string());
            persist_engine(
                store_dir,
                unique_id,
                engine,
                cover_etags,
                persist_epoch,
                expected_epoch,
            );
            return updated_covers;
        }
        Err(err) => {
            engine.on_offline(Some(err.to_string()));
            persist_engine(
                store_dir,
                unique_id,
                engine,
                cover_etags,
                persist_epoch,
                expected_epoch,
            );
            return updated_covers;
        }
    }

    // Reconcile pending outbox mutations in order while no user conflict decision is pending.
    while engine.conflict.is_none()
        && let Some(op) = engine.outbox.first().cloned()
    {
        match op {
            OutboxOp::Put {
                id,
                base_revision,
                write,
                ..
            } => {
                if !replay_put(client, engine, &id, base_revision, &write) {
                    break;
                }
            }
            OutboxOp::Delete {
                id, base_revision, ..
            } => {
                if !replay_delete(client, engine, &id, base_revision) {
                    break;
                }
            }
        }
    }

    // Prune stale local cover ETags; missing covers themselves are fetched asynchronously on
    // `art_pool` by `Hosts::sync_hub_covers` so `Lane::Asked` never head-of-line blocks.
    if !matches!(
        engine.status,
        SyncStatus::OfflineDegraded | SyncStatus::PermissionDenied
    ) && let Some(snap) = engine.snapshot.as_ref()
    {
        for stale in stale_local_cover_ids(&snap.covers, cover_etags) {
            cover_etags.remove(&stale);
        }
    }

    persist_engine(
        store_dir,
        unique_id,
        engine,
        cover_etags,
        persist_epoch,
        expected_epoch,
    );
    Vec::new()
}

fn checked_snapshot(
    client: &HostClient,
    id: &str,
    etag: Option<&str>,
) -> Result<HubSnapshotResult, HttpError> {
    let result = client.hub_snapshot(etag, false)?;
    match &result {
        HubSnapshotResult::Modified { snapshot, .. } => {
            crate::config::verify_server_id(id, &snapshot.host_unique_id)?;
        }
        HubSnapshotResult::NotModified if etag.is_none() => {
            return Err(HttpError::Malformed("Missing Hub snapshot".into()));
        }
        HubSnapshotResult::NotModified => {}
    }
    Ok(result)
}

fn refresh_snapshot_for_conflict(client: &HostClient, engine: &mut SyncEngine) -> bool {
    let Some(previous) = &engine.snapshot else {
        return false;
    };
    match checked_snapshot(client, &previous.host_unique_id, None) {
        Ok(HubSnapshotResult::Modified { snapshot, etag }) => {
            engine.apply_snapshot_200(snapshot, etag);
            true
        }
        Ok(HubSnapshotResult::NotModified) => true,
        Err(err) => {
            if is_permission_error(&err) {
                engine.on_forbidden(err.to_string());
            } else {
                engine.on_offline(Some(err.to_string()));
            }
            false
        }
    }
}

fn replay_put(
    client: &HostClient,
    engine: &mut SyncEngine,
    id: &str,
    base_revision: u64,
    write: &ProfileWrite,
) -> bool {
    match client.put_hub_profile(id, &base_revision.to_string(), write) {
        Ok(HubPutResult::Saved { profile, .. }) => {
            engine.on_put_succeeded(profile);
            true
        }
        Ok(HubPutResult::Conflict { .. }) => {
            if !refresh_snapshot_for_conflict(client, engine) {
                return false;
            }
            let remote = engine
                .snapshot
                .as_ref()
                .and_then(|s| s.profiles.iter().find(|p| p.id == id))
                .cloned();
            if let Some(OutboxOp::Put {
                base_revision: new_rev,
                write: merged,
                ..
            }) = engine.reconcile_conflict(id, remote.as_ref())
            {
                match client.put_hub_profile(id, &new_rev.to_string(), &merged) {
                    Ok(HubPutResult::Saved { profile, .. }) => {
                        engine.on_put_succeeded(profile);
                        return true;
                    }
                    Ok(HubPutResult::Conflict { .. }) => {
                        if !refresh_snapshot_for_conflict(client, engine) {
                            return false;
                        }
                        let fresh_remote = engine
                            .snapshot
                            .as_ref()
                            .and_then(|s| s.profiles.iter().find(|p| p.id == id))
                            .cloned();
                        if engine
                            .reconcile_conflict(id, fresh_remote.as_ref())
                            .is_some()
                        {
                            engine.on_offline(Some("Profile changed again during sync.".into()));
                        }
                        return false;
                    }
                    Err(err) => {
                        return classify_replay_error(engine, &err);
                    }
                }
            }
            false
        }
        Err(err) => classify_replay_error(engine, &err),
    }
}

fn replay_delete(
    client: &HostClient,
    engine: &mut SyncEngine,
    id: &str,
    base_revision: u64,
) -> bool {
    match client.delete_hub_profile(id, &base_revision.to_string()) {
        Ok(HubDeleteResult::Deleted(res)) => {
            engine.on_delete_succeeded(id, res.snapshot_revision);
            true
        }
        Err(ref err) if is_not_found_error(err) => {
            let rev = engine.snapshot.as_ref().map_or(0, |s| s.snapshot_revision);
            engine.on_delete_succeeded(id, rev);
            true
        }
        Ok(HubDeleteResult::Conflict { .. }) => {
            if !refresh_snapshot_for_conflict(client, engine) {
                return false;
            }
            let remote = engine
                .snapshot
                .as_ref()
                .and_then(|s| s.profiles.iter().find(|p| p.id == id))
                .cloned();
            if let Some(OutboxOp::Delete {
                base_revision: new_rev,
                ..
            }) = engine.reconcile_conflict(id, remote.as_ref())
            {
                match client.delete_hub_profile(id, &new_rev.to_string()) {
                    Ok(HubDeleteResult::Deleted(res)) => {
                        engine.on_delete_succeeded(id, res.snapshot_revision);
                        return true;
                    }
                    Err(ref err) if is_not_found_error(err) => {
                        let rev = engine.snapshot.as_ref().map_or(0, |s| s.snapshot_revision);
                        engine.on_delete_succeeded(id, rev);
                        return true;
                    }
                    Ok(HubDeleteResult::Conflict { .. }) => {
                        engine.on_offline(Some("Profile changed again during delete.".into()));
                        return false;
                    }
                    Err(err) => {
                        return classify_replay_error(engine, &err);
                    }
                }
            }
            engine.conflict.is_none()
        }
        Err(err) => classify_replay_error(engine, &err),
    }
}

fn is_not_found_error(err: &HttpError) -> bool {
    match err {
        HttpError::Api { status: 404, .. } => true,
        HttpError::Api { error, .. } => error.code == ErrorCode::NotFound,
        _ => false,
    }
}

fn capped_copy_name(base_name: &str) -> String {
    const SUFFIX: &str = " (copy)";
    let max_base = 120 - SUFFIX.chars().count();
    let prefix: String = base_name.chars().take(max_base).collect();
    format!("{prefix}{SUFFIX}")
}

fn is_permission_error(err: &HttpError) -> bool {
    match err {
        HttpError::Api { status: 403, .. } => true,
        HttpError::Api { error: e, .. } => matches!(
            e.code,
            ErrorCode::NotPaired | ErrorCode::PermissionRequired | ErrorCode::HostControlRequired
        ),
        _ => false,
    }
}

/// Handles a replay HTTP error; returns `true` when a permanent 4xx op was dropped so remaining ops proceed.
fn classify_replay_error(engine: &mut SyncEngine, err: &HttpError) -> bool {
    if is_permission_error(err) {
        engine.on_forbidden(err.to_string());
        false
    } else if !matches!(
        err,
        HttpError::Api {
            status: 400 | 413 | 422,
            ..
        }
    ) {
        engine.on_offline(Some(err.to_string()));
        false
    } else {
        engine.last_error = Some(err.to_string());
        if !engine.outbox.is_empty() {
            engine.outbox.remove(0);
        }
        if engine.outbox.is_empty() {
            engine.status = SyncStatus::Synced;
        }
        true
    }
}

fn persist_engine(
    store_dir: Option<&Path>,
    unique_id: &str,
    engine: &SyncEngine,
    cover_etags: &BTreeMap<u32, String>,
    persist_epoch: &AtomicU64,
    expected_epoch: u64,
) {
    if persist_epoch.load(Ordering::Acquire) != expected_epoch {
        return;
    }
    if let Some(dir) = store_dir.filter(|_| !unique_id.is_empty()) {
        let _ = hub_cache::save_snapshot(dir, unique_id, engine.snapshot.as_ref());
        let _ = hub_cache::save_outbox(dir, unique_id, &engine.outbox);
        let mut states = cover_etag_states()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if persist_epoch.load(Ordering::Acquire) != expected_epoch {
            return;
        }
        let key = (dir.to_path_buf(), unique_id.to_owned());
        let mut merged = cover_etags.clone();
        if let Some(prev) = states.get(&key)
            && prev.epoch == expected_epoch
            && let Some(snap) = engine.snapshot.as_ref()
        {
            for (&app_id, prev_etag) in &prev.etags {
                if snap
                    .covers
                    .iter()
                    .any(|c| c.app_id == app_id && c.etag == *prev_etag)
                {
                    merged.insert(app_id, prev_etag.clone());
                }
            }
        }
        states.insert(
            key,
            CoverEtagState {
                epoch: expected_epoch,
                etags: merged.clone(),
            },
        );
        let _ = hub_cache::save_cover_etags(dir, unique_id, &merged);
    }
}

fn persist_cover_etag_batch(
    store_dir: Option<&Path>,
    unique_id: &str,
    baseline_etags: &BTreeMap<u32, String>,
    batch_etags: &BTreeMap<u32, String>,
    persist_epoch: &AtomicU64,
    expected_epoch: u64,
) {
    if batch_etags.is_empty() || persist_epoch.load(Ordering::Acquire) != expected_epoch {
        return;
    }
    let Some(dir) = store_dir.filter(|_| !unique_id.is_empty()) else {
        return;
    };
    let mut states = cover_etag_states()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if persist_epoch.load(Ordering::Acquire) != expected_epoch {
        return;
    }
    let key = (dir.to_path_buf(), unique_id.to_owned());
    let state = states.entry(key).or_default();
    if state.epoch != expected_epoch {
        state.epoch = expected_epoch;
        state.etags = baseline_etags.clone();
    }
    for (&app_id, etag) in batch_etags {
        state.etags.insert(app_id, etag.clone());
    }
    let _ = hub_cache::save_cover_etags(dir, unique_id, &state.etags);
}

fn flush_cover_batch(
    host_id: u64,
    job: &CoverJob,
    local_etags: &mut BTreeMap<u32, String>,
    batch_etags: &mut BTreeMap<u32, String>,
    batch_updated: &mut Vec<u32>,
    sender: &std::sync::mpsc::Sender<Event>,
    waker: &Waker,
) {
    if batch_updated.is_empty() {
        return;
    }
    persist_cover_etag_batch(
        job.store_dir.as_deref(),
        &job.unique_id,
        local_etags,
        batch_etags,
        &job.persist_epoch,
        job.expected_epoch,
    );
    for (&app_id, etag) in batch_etags.iter() {
        local_etags.insert(app_id, etag.clone());
    }
    let sent = sender.send(Event::HubSync {
        id: host_id,
        epoch: job.epoch,
        seq: 0,
        engine: Box::new(SyncEngine::default()),
        cover_etags: std::mem::take(batch_etags),
        updated_covers: std::mem::take(batch_updated),
    });
    if sent.is_ok() {
        (waker)();
    }
}

fn run_cover_sync_job(
    host_id: u64,
    job: &CoverJob,
    sender: &std::sync::mpsc::Sender<Event>,
    waker: &Waker,
) {
    if job.persist_epoch.load(Ordering::Acquire) != job.expected_epoch {
        return;
    }
    let Ok(client) = client_for(&job.identity, &job.record, &job.addr) else {
        return;
    };
    let mut local_etags = job.local_etags.clone();
    let mut batch_etags = BTreeMap::new();
    let mut batch_updated = Vec::new();
    for &app_id in &job.missing {
        if job.persist_epoch.load(Ordering::Acquire) != job.expected_epoch {
            return;
        }
        let local_etag = local_etags.get(&app_id).map(String::as_str);
        match client.hub_cover(app_id, local_etag) {
            Ok(HubCoverResult::Image { etag, bytes, .. }) => {
                let version = job
                    .cover_versions
                    .get(&app_id)
                    .map(String::as_str)
                    .unwrap_or("");
                let written = if let Some(dir) = job.store_dir.as_deref().filter(|_| {
                    !job.unique_id.is_empty()
                        && job.persist_epoch.load(Ordering::Acquire) == job.expected_epoch
                }) {
                    hub_cache::save_cover_to_art(dir, &job.unique_id, app_id, version, &bytes)
                        .unwrap_or(false)
                } else {
                    true
                };
                if written {
                    if let Some(new_etag) = etag {
                        let clean = nightjar_policy::hub_sync::normalize_etag(&new_etag);
                        if !clean.is_empty() {
                            batch_etags.insert(app_id, clean.to_owned());
                        }
                    }
                    batch_updated.push(app_id);
                    if batch_updated.len() >= COVER_EVENT_BATCH_SIZE {
                        flush_cover_batch(
                            host_id,
                            job,
                            &mut local_etags,
                            &mut batch_etags,
                            &mut batch_updated,
                            sender,
                            waker,
                        );
                    }
                }
            }
            Ok(HubCoverResult::NotModified) => {}
            Err(_) => break,
        }
    }
    flush_cover_batch(
        host_id,
        job,
        &mut local_etags,
        &mut batch_etags,
        &mut batch_updated,
        sender,
        waker,
    );
}

#[cfg(test)]
#[path = "hub_sync/tests.rs"]
mod tests;

#[cfg(test)]
mod copy_id_tests {
    use super::copy_profile_id;

    fn valid_profile_id(id: &str) -> bool {
        let bytes = id.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 63
            && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
            && bytes
                .iter()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
    }

    #[test]
    fn copy_profile_id_sanitizes_unicode_symbols_and_length() {
        for base in [
            "Wohnzimmer-PC_Übergröße_日本語_テスト_非常に長いプロファイル名_1234567890",
            "---___!!!",
            "",
            "UPPER_Case-123",
            &"a".repeat(80),
        ] {
            let id = copy_profile_id(base, 123_456);
            assert!(valid_profile_id(&id), "invalid id {id:?} for base {base:?}");
        }
        assert_eq!(copy_profile_id("---!!!", 42), "profile-42");
        assert_eq!(copy_profile_id("My_Profile", 42), "my_profile-42");
    }
}

#[cfg(test)]
mod cover_handoff_tests {
    use super::*;
    use nightjar_core::http::native_api::hub::{CoverEntry, HubSnapshot};

    fn cover_entry(app_id: u32, etag: &str) -> CoverEntry {
        CoverEntry {
            app_id,
            app_uuid: format!("app-{app_id}"),
            etag: etag.into(),
            bytes: 128,
            width: 600,
            height: 900,
            mime: "image/png".into(),
            updated_unix_ms: 0,
        }
    }

    #[test]
    fn persist_engine_and_cover_batches_merge_without_clobbering_or_stale_resurrection() {
        let dir =
            std::env::temp_dir().join(format!("nightjar-hub-cover-merge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let epoch = AtomicU64::new(7);
        let mut engine = SyncEngine::default();
        engine.apply_snapshot_200(
            HubSnapshot {
                snapshot_revision: 1,
                covers: vec![
                    cover_entry(10, "sha256:ten"),
                    cover_entry(20, "sha256:twenty"),
                ],
                ..Default::default()
            },
            Some("\"r1\"".into()),
        );

        let mut base = BTreeMap::new();
        base.insert(20, "sha256:twenty".into());
        let mut batch = BTreeMap::new();
        batch.insert(10, "sha256:ten".into());
        persist_cover_etag_batch(Some(&dir), "pc-1", &base, &batch, &epoch, 7);

        // `persist_engine` from Lane::Asked with only `[20]` in its clone preserves `10` because
        // `10`'s cached ETag matches `snap.covers[10]`.
        persist_engine(Some(&dir), "pc-1", &engine, &base, &epoch, 7);
        let disk = hub_cache::load_host_cache(&dir, "pc-1").cover_etags;
        assert_eq!(disk.get(&10).map(String::as_str), Some("sha256:ten"));
        assert_eq!(disk.get(&20).map(String::as_str), Some("sha256:twenty"));

        // Advancing persist_epoch (e.g. unpair) prevents stale cover batches from writing disk.
        epoch.fetch_add(1, Ordering::AcqRel);
        let mut stale = BTreeMap::new();
        stale.insert(30, "sha256:stale".into());
        persist_cover_etag_batch(Some(&dir), "pc-1", &base, &stale, &epoch, 7);
        let disk_after = hub_cache::load_host_cache(&dir, "pc-1").cover_etags;
        assert!(!disk_after.contains_key(&30));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn dummy_cover_job(
        identity: &Arc<ClientIdentity>,
        persist_epoch: &Arc<AtomicU64>,
        missing: Vec<u32>,
    ) -> CoverJob {
        CoverJob {
            identity: Arc::clone(identity),
            record: HostRecord {
                unique_id: "host-cover-race".into(),
                name: "PC".into(),
                address: "127.0.0.1".into(),
                ..Default::default()
            },
            addr: "127.0.0.1".into(),
            unique_id: "host-cover-race".into(),
            store_dir: None,
            epoch: 1,
            persist_epoch: Arc::clone(persist_epoch),
            expected_epoch: 1,
            cover_versions: HashMap::new(),
            missing,
            local_etags: BTreeMap::new(),
        }
    }

    #[test]
    fn disarmed_cover_guard_drop_does_not_evict_newer_worker_or_queued_job() {
        let identity = Arc::new(ClientIdentity::generate().expect("test identity"));
        let epoch = Arc::new(AtomicU64::new(1));
        let key = Arc::as_ptr(&epoch) as usize;

        // Worker 1 claims the host slot and finishes its first job with no queued follow-up.
        assert!(enqueue_cover_job(key, dummy_cover_job(&identity, &epoch, vec![1])).is_some());
        let mut guard1 = ActiveCoverGuard::new(key);
        assert!(next_cover_job(key, &mut guard1).is_none());
        assert!(!guard1.armed);

        // Before `guard1` drops, main thread registers Worker 2 and queues `job3` onto it.
        assert!(enqueue_cover_job(key, dummy_cover_job(&identity, &epoch, vec![2])).is_some());
        let mut guard2 = ActiveCoverGuard::new(key);
        assert!(enqueue_cover_job(key, dummy_cover_job(&identity, &epoch, vec![3])).is_none());

        // Worker 1's disarmed guard dropping must NOT remove Worker 2's registration or `job3`.
        drop(guard1);
        {
            let active = active_cover_hosts()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            assert!(active.get(&key).is_some_and(|slot| slot.is_some()));
        }

        // Worker 2 pops `job3`, finishes, and cleans up cleanly.
        let job3 = next_cover_job(key, &mut guard2).expect("queued job3 must survive guard1 drop");
        assert_eq!(job3.missing, vec![3]);
        assert!(guard2.armed);
        assert!(next_cover_job(key, &mut guard2).is_none());
        assert!(!guard2.armed);
        drop(guard2);
        assert!(
            !active_cover_hosts()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&key)
        );

        // An armed guard (e.g. early exit / unwind before `next_cover_job` disarms) still removes `key`.
        assert!(enqueue_cover_job(key, dummy_cover_job(&identity, &epoch, vec![4])).is_some());
        let guard3 = ActiveCoverGuard::new(key);
        assert!(guard3.armed);
        drop(guard3);
        assert!(
            !active_cover_hosts()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&key)
        );
    }
}
