//! Thin UI adapter over `nightjar_policy::console`: binds Desktop's `Host`, `Settings`, and
//! localized UI strings (`tr`/`trf`) while keeping all cross-host merge, filter, group, sort,
//! hidden, and detail rules in `nightjar-policy`.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use nightjar_policy::console as policy;
use nightjar_policy::http::native_api::library::{Game, Library};
use nightjar_policy::http::native_api::session::Session;
#[cfg(test)]
use nightjar_policy::http::native_api::session::State;

use crate::config::{Favourite, HomeGroup, HomeOrder, HomeSort, Recent, Settings};
use crate::hosts_model::{Host, Reach};
use crate::strings::{tr, trf};

pub use policy::{
    CLASSIC_REVISION, Copy, Detail, EndAction, Entry, FilterChip, GameState, LibraryFilter,
    Playing, Recently, RowKind, Running, Starred, UpdateLine, classic_app, classic_library,
    effective_sort_for_filter, entry_key_of, fit_row, library_filters, neighbour, offered_groups,
    offered_sorts, recheck_quit, recheck_running, same_collection, saved_classic_app, shown_group,
    store_name, stream_summary,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Continue {
    pub host: u64,
    pub host_name: String,
    pub app_id: u32,
    pub title: String,
    pub playing: Playing,
}

pub type LibraryRow<'a> = policy::HomeRow<'a>;

#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub id: u64,
    pub unique_id: &'a str,
    pub name: &'a str,
    pub online: bool,
    pub paired: bool,
    pub library: Option<&'a Library>,
    pub(crate) shared_library: Option<&'a Arc<Library>>,
    pub classic: bool,
    pub last_played: Option<&'a BTreeMap<String, u64>>,
    pub(crate) shared_last_played: Option<&'a Arc<BTreeMap<String, u64>>>,
    pub playtime_minutes: Option<&'a BTreeMap<String, u64>>,
    pub(crate) shared_playtime_minutes: Option<&'a Arc<BTreeMap<String, u64>>>,
    pub collections: Option<&'a BTreeMap<String, Vec<String>>>,
    pub(crate) shared_collections: Option<&'a Arc<BTreeMap<String, Vec<String>>>>,
    pub session: Option<&'a Session>,
    pub host_control: bool,
    pub resume_only: bool,
}

impl<'a> Source<'a> {
    pub fn of(host: &'a Host) -> Self {
        let library_arc = host.library_arc();
        let library = library_arc.map(Arc::as_ref);
        let classic = host.native.library.is_none() && host.classic.is_some();
        Self {
            id: host.id,
            unique_id: &host.record.unique_id,
            name: host.display_name(),
            online: host.reach == Reach::Online,
            paired: host.paired(),
            library,
            shared_library: library_arc,
            classic,
            last_played: (!host.native.last_played.is_empty())
                .then_some(host.native.last_played.as_ref()),
            shared_last_played: (!host.native.last_played.is_empty())
                .then_some(&host.native.last_played),
            shared_playtime_minutes: (!host.native.playtime_minutes.is_empty())
                .then_some(&host.native.playtime_minutes),
            shared_collections: (!host.native.collections.is_empty())
                .then_some(&host.native.collections),
            playtime_minutes: (!host.native.playtime_minutes.is_empty())
                .then_some(host.native.playtime_minutes.as_ref()),
            collections: (!host.native.collections.is_empty())
                .then_some(host.native.collections.as_ref()),
            session: host.native.session.as_ref(),
            resume_only: false,
            host_control: host
                .native
                .capabilities
                .as_ref()
                .is_some_and(|c| c.capabilities.permissions.host_control),
        }
    }

    fn as_policy(&self) -> policy::Source<'a> {
        policy::Source {
            id: self.id,
            unique_id: self.unique_id,
            name: self.name,
            online: self.online,
            paired: self.paired,
            library: self.library,
            classic: self.classic,
            last_played: self.last_played,
            playtime_minutes: self.playtime_minutes,
            collections: self.collections,
            session: self.session,
            host_control: self.host_control,
            resume_only: self.resume_only,
        }
    }
}

fn to_policy<'a>(sources: &[Source<'a>]) -> Vec<policy::Source<'a>> {
    sources.iter().map(Source::as_policy).collect()
}

pub fn opens_on_home(enabled: bool, sources: &[Source<'_>]) -> bool {
    policy::opens_on_home(enabled, &to_policy(sources))
}

pub fn has_library(sources: &[Source<'_>]) -> bool {
    policy::has_library(&to_policy(sources))
}

pub fn has_native_library(sources: &[Source<'_>]) -> bool {
    policy::has_native_library(&to_policy(sources))
}

pub fn merge_library(sources: &[Source<'_>]) -> Vec<Entry> {
    policy::merge_library(&to_policy(sources))
}

pub fn continue_playing(sources: &[Source<'_>]) -> Vec<Continue> {
    policy::continue_playing(&to_policy(sources))
        .into_iter()
        .map(|c| Continue {
            host: c.host,
            host_name: c.host_name,
            app_id: c.app_id,
            title: c.title,
            playing: c.playing,
        })
        .collect()
}

pub fn recently_shown(
    sources: &[Source<'_>],
    recents: &[Recent],
    playing: &[Continue],
    hidden: &[Favourite],
    limit: usize,
) -> Vec<Recently> {
    let p: Vec<policy::Continue> = playing
        .iter()
        .map(|c| policy::Continue {
            host: c.host,
            host_uid: String::new(),
            host_name: c.host_name.clone(),
            app_id: c.app_id,
            install_id: String::new(),
            title: c.title.clone(),
            playing: c.playing,
            suspended: c.playing == Playing::Suspended,
            other_device: None,
            cover_path: None,
            cover_version: String::new(),
        })
        .collect();
    policy::recently_shown(&to_policy(sources), recents, &p, hidden, limit)
}

#[cfg(test)]
pub fn recently_played(
    sources: &[Source<'_>],
    recents: &[Recent],
    playing: &[Continue],
    limit: usize,
) -> Vec<Recently> {
    recently_shown(sources, recents, playing, &[], limit)
}

pub fn favourite_games(sources: &[Source<'_>], favourites: &[Favourite]) -> Vec<Starred> {
    policy::favourite_games(&to_policy(sources), favourites)
}

pub fn is_starred(source: &Source<'_>, game: &Game, favourites: &[Favourite]) -> bool {
    policy::is_starred(&source.as_policy(), game, favourites)
}

pub fn favourite_of(source: &Source<'_>, game: &Game) -> Option<Favourite> {
    policy::favourite_of(&source.as_policy(), game)
}

pub fn favourite_for(sources: &[Source<'_>], host: u64, app_id: u32) -> Option<Favourite> {
    policy::favourite_for(&to_policy(sources), host, app_id)
}

pub fn detail(source: &Source<'_>, app_id: u32, native: bool) -> Detail {
    policy::detail(&source.as_policy(), app_id, native)
}

/// [`policy::update_line`].
pub fn update_line(source: &Source<'_>, game: &Game) -> Option<UpdateLine> {
    policy::update_line(&source.as_policy(), game)
}

/// What Update now did: the store has the request, and the game's line says when it acts on it.
pub fn update_asked(store: &str, title: &str) -> String {
    trf("{} was asked to update {}", &[&store, &title])
}

/// [`policy::runs_for_another_device`]: `serverinfo_running` is None before serverinfo was read.
pub fn runs_for_another_device(
    source: &Source<'_>,
    app_id: u32,
    serverinfo_running: Option<Option<i32>>,
) -> bool {
    policy::runs_for_another_device(&source.as_policy(), app_id, serverinfo_running)
}

pub fn active(source: &Source<'_>) -> bool {
    policy::active(&source.as_policy())
}

pub fn live(session: &Session) -> bool {
    policy::live(session)
}

pub fn is_hidden(source: &Source<'_>, install_id: &str, app_id: u32, hidden: &[Favourite]) -> bool {
    policy::is_hidden(&source.as_policy(), install_id, app_id, hidden)
}

pub fn split_hidden(
    entries: Vec<Entry>,
    sources: &[Source<'_>],
    hidden: &[Favourite],
) -> (Vec<Entry>, Vec<Entry>) {
    policy::split_hidden(entries, &to_policy(sources), hidden)
}

pub fn hide_keys(sources: &[Source<'_>], host: u64, app_id: u32) -> Vec<Favourite> {
    policy::hide_keys(&to_policy(sources), host, app_id)
}

pub fn last_played(entry: &Entry, sources: &[Source<'_>], recents: &[Recent]) -> Option<u64> {
    policy::last_played(entry, &to_policy(sources), recents)
}

/// Precomputed lowercase title and game-facts lookup metadata for one [`Entry`], built once when
/// [`Merged`] is constructed instead of per frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryMeta {
    pub title_lower: String,
    pub steam_id: Option<u64>,
    pub facts_key: String,
}

impl EntryMeta {
    pub fn of(entry: &Entry) -> Self {
        let steam_id = nightjar_policy::game_info::names::steam_id(entry.key.strip_prefix("game:"));
        let facts_key = nightjar_policy::game_info::names::key(&entry.title, steam_id);
        Self {
            title_lower: entry.title.to_lowercase(),
            steam_id,
            facts_key,
        }
    }
}

fn next_merged_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn build_copy_index(entries: &[Entry]) -> HashMap<(u64, u32), usize> {
    let mut index = HashMap::with_capacity(entries.len());
    for (idx, entry) in entries.iter().enumerate() {
        for copy in &entry.copies {
            index.entry((copy.host, copy.app_id)).or_insert(idx);
        }
    }
    index
}

#[derive(Clone, Debug, Default)]
pub struct Merged {
    inner: policy::Merged,
    generation: u64,
    shown_meta: Vec<EntryMeta>,
    hidden_meta: Vec<EntryMeta>,
    shown_by_copy: HashMap<(u64, u32), usize>,
}

impl PartialEq for Merged {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl Eq for Merged {}

impl Merged {
    pub fn of(sources: &[Source<'_>], hidden: &[Favourite]) -> Self {
        let p = to_policy(sources);
        let inner = policy::Merged::of(&p, hidden);
        let shown_meta = inner.shown().iter().map(EntryMeta::of).collect();
        let hidden_meta = inner.hidden().iter().map(EntryMeta::of).collect();
        let shown_by_copy = build_copy_index(inner.shown());
        Self {
            inner,
            generation: next_merged_generation(),
            shown_meta,
            hidden_meta,
            shown_by_copy,
        }
    }

    /// Monotonic generation assigned when this snapshot was built; safe cache key without ABA.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn all(&self) -> &[Entry] {
        self.inner.all()
    }

    pub fn shown(&self) -> &[Entry] {
        self.inner.shown()
    }

    pub fn hidden(&self) -> &[Entry] {
        self.inner.hidden()
    }

    /// Precomputed search and facts metadata aligned 1:1 with [`Self::shown`].
    pub fn shown_meta(&self) -> &[EntryMeta] {
        &self.shown_meta
    }

    /// Precomputed search and facts metadata aligned 1:1 with [`Self::hidden`].
    pub fn hidden_meta(&self) -> &[EntryMeta] {
        &self.hidden_meta
    }

    /// O(1) lookup of the first shown entry owning `(host, app_id)`.
    pub fn shown_entry_for(&self, host: u64, app_id: u32) -> Option<&Entry> {
        let &idx = self.shown_by_copy.get(&(host, app_id))?;
        self.inner.shown().get(idx)
    }
}

#[derive(Clone, Debug)]
struct MemoKey {
    sources: Vec<SourceSig>,
    hidden: Vec<Favourite>,
}

#[derive(Clone, Debug)]
struct SourceSig {
    id: u64,
    unique_id: String,
    name: String,
    online: bool,
    paired: bool,
    classic: bool,
    host_control: bool,
    resume_only: bool,
    library: Option<Arc<Library>>,
    last_played: Option<Arc<BTreeMap<String, u64>>>,
    playtime_minutes: Option<Arc<BTreeMap<String, u64>>>,
    collections: Option<Arc<BTreeMap<String, Vec<String>>>>,
    session: Option<nightjar_policy::http::native_api::session::Session>,
}

fn arc_opt_eq<T: PartialEq>(
    cached: &Option<Arc<T>>,
    shared: Option<&Arc<T>>,
    borrowed: Option<&T>,
) -> bool {
    match (cached, shared, borrowed) {
        (Some(a), Some(b), _) => Arc::ptr_eq(a, b) || a.as_ref() == b.as_ref(),
        (a, None, b) => a.as_deref() == b,
        (None, Some(_), _) => false,
    }
}

impl SourceSig {
    fn from_source(s: &Source<'_>) -> Self {
        Self {
            id: s.id,
            unique_id: s.unique_id.to_owned(),
            name: s.name.to_owned(),
            online: s.online,
            paired: s.paired,
            classic: s.classic,
            host_control: s.host_control,
            resume_only: s.resume_only,
            library: s
                .shared_library
                .cloned()
                .or_else(|| s.library.cloned().map(Arc::new)),
            last_played: s
                .shared_last_played
                .cloned()
                .or_else(|| s.last_played.cloned().map(Arc::new)),
            playtime_minutes: s
                .shared_playtime_minutes
                .cloned()
                .or_else(|| s.playtime_minutes.cloned().map(Arc::new)),
            collections: s
                .shared_collections
                .cloned()
                .or_else(|| s.collections.cloned().map(Arc::new)),
            session: s.session.cloned(),
        }
    }

    fn matches(&self, s: &Source<'_>) -> bool {
        self.id == s.id
            && self.unique_id == s.unique_id
            && self.name == s.name
            && self.online == s.online
            && self.paired == s.paired
            && self.classic == s.classic
            && self.host_control == s.host_control
            && self.resume_only == s.resume_only
            && self.session.as_ref() == s.session
            && arc_opt_eq(&self.library, s.shared_library, s.library)
            && arc_opt_eq(&self.last_played, s.shared_last_played, s.last_played)
            && arc_opt_eq(
                &self.playtime_minutes,
                s.shared_playtime_minutes,
                s.playtime_minutes,
            )
            && arc_opt_eq(&self.collections, s.shared_collections, s.collections)
    }
}

impl MemoKey {
    fn from_sources(sources: &[Source<'_>], hidden: &[Favourite]) -> Self {
        Self {
            sources: sources.iter().map(SourceSig::from_source).collect(),
            hidden: hidden.to_vec(),
        }
    }

    fn matches(&self, sources: &[Source<'_>], hidden: &[Favourite]) -> bool {
        self.hidden == hidden
            && self.sources.len() == sources.len()
            && self
                .sources
                .iter()
                .zip(sources)
                .all(|(sig, s)| sig.matches(s))
    }
}

/// Memoized Home shelf projections (`Continue playing`, `Recently played`, `Favourites`).
#[derive(Clone, Debug)]
pub struct HomeSlices {
    pub playing: Vec<Continue>,
    pub recent: Vec<Recently>,
    pub starred: Vec<Starred>,
}

#[derive(Clone, Debug)]
struct HomeKey {
    memo: MemoKey,
    recents: Vec<Recent>,
    favourites: Vec<Favourite>,
    recent_limit: usize,
}

/// Memoized per-PC app list indices (filtered & sorted) and whether any apps are hidden.
#[derive(Clone, Debug)]
pub struct PcAppsSlice {
    pub indices: Vec<usize>,
    pub any_hidden: bool,
}

#[derive(Clone, Debug)]
struct PcAppsKey {
    host_id: u64,
    unique_id: String,
    classic: bool,
    apps: Arc<Vec<nightjar_policy::http::App>>,
    library_gen: u64,
    show_hidden_apps: bool,
    sort: Sort,
    hidden: Vec<Favourite>,
}

/// The open game page and its menu need every copy, even on PCs where the game is hidden.
pub(crate) struct GameCopies {
    target: (u64, u32),
    pub copies: Vec<Copy>,
    pub keys: Vec<Favourite>,
}

#[derive(Default)]
pub struct LibraryMemo {
    cached: std::cell::RefCell<Option<(MemoKey, Rc<Merged>)>>,
    game: std::cell::RefCell<Option<Rc<GameCopies>>>,
    merges: std::cell::RefCell<u64>,
    home_cached: std::cell::RefCell<Option<(HomeKey, Rc<HomeSlices>)>>,
    home_computes: std::cell::RefCell<u64>,
    pc_cached: std::cell::RefCell<Option<(PcAppsKey, Rc<PcAppsSlice>)>>,
    pc_computes: std::cell::RefCell<u64>,
}

impl LibraryMemo {
    pub fn get(&self, sources: &[Source<'_>], hidden: &[Favourite]) -> Rc<Merged> {
        if let Some((prev_key, prev)) = self.cached.borrow().as_ref()
            && prev_key.matches(sources, hidden)
        {
            return Rc::clone(prev);
        }
        let key = MemoKey::from_sources(sources, hidden);
        let merged = Rc::new(Merged::of(sources, hidden));
        self.game.take();
        *self.merges.borrow_mut() += 1;
        *self.cached.borrow_mut() = Some((key, Rc::clone(&merged)));
        merged
    }

    pub(crate) fn game_copies(
        &self,
        sources: &[Source<'_>],
        hidden: &[Favourite],
        host: u64,
        app_id: u32,
    ) -> Rc<GameCopies> {
        // Refresh the snapshot first. Rebuilding it also discards the previous game's keys.
        let merged = self.get(sources, hidden);
        if let Some(game) = self.game.borrow().as_ref()
            && game.target == (host, app_id)
        {
            return Rc::clone(game);
        }
        let entry = if merged.hidden().is_empty() {
            merged.shown_entry_for(host, app_id)
        } else {
            merged.all().iter().find(|e| {
                e.copies
                    .iter()
                    .any(|c| c.host == host && c.app_id == app_id)
            })
        };
        let game = Rc::new(GameCopies {
            target: (host, app_id),
            copies: entry.map_or_else(Vec::new, |e| e.copies.clone()),
            keys: policy::hidden::hide_keys_in(
                entry.map_or(&[], std::slice::from_ref),
                &to_policy(sources),
                host,
                app_id,
            ),
        });
        *self.game.borrow_mut() = Some(Rc::clone(&game));
        game
    }

    pub fn merges(&self) -> u64 {
        *self.merges.borrow()
    }

    pub fn home_slices(
        &self,
        sources: &[Source<'_>],
        recents: &[Recent],
        favourites: &[Favourite],
        hidden: &[Favourite],
        recent_limit: usize,
    ) -> Rc<HomeSlices> {
        if let Some((prev_key, prev)) = self.home_cached.borrow().as_ref()
            && prev_key.memo.matches(sources, hidden)
            && prev_key.recents == recents
            && prev_key.favourites == favourites
            && prev_key.recent_limit == recent_limit
        {
            return Rc::clone(prev);
        }
        let playing = continue_playing(sources);
        let recent = recently_shown(sources, recents, &playing, hidden, recent_limit);
        let starred =
            policy::projections::favourites_shown(&to_policy(sources), favourites, hidden);
        let slices = Rc::new(HomeSlices {
            playing,
            recent,
            starred,
        });
        let key = HomeKey {
            memo: MemoKey::from_sources(sources, hidden),
            recents: recents.to_vec(),
            favourites: favourites.to_vec(),
            recent_limit,
        };
        *self.home_computes.borrow_mut() += 1;
        *self.home_cached.borrow_mut() = Some((key, Rc::clone(&slices)));
        slices
    }

    pub fn home_computes(&self) -> u64 {
        *self.home_computes.borrow()
    }

    pub fn pc_apps(
        &self,
        source: &Source<'_>,
        apps: &Arc<Vec<nightjar_policy::http::App>>,
        library: &Merged,
        show_hidden_apps: bool,
        sort: Sort,
        hidden: &[Favourite],
    ) -> Rc<PcAppsSlice> {
        let lib_gen = library.generation();
        if let Some((prev_key, prev)) = self.pc_cached.borrow().as_ref()
            && prev_key.host_id == source.id
            && prev_key.unique_id == source.unique_id
            && prev_key.classic == source.classic
            && Arc::ptr_eq(&prev_key.apps, apps)
            && prev_key.library_gen == lib_gen
            && prev_key.show_hidden_apps == show_hidden_apps
            && prev_key.sort == sort
            && prev_key.hidden.as_slice() == hidden
        {
            return Rc::clone(prev);
        }
        let mut shown: Vec<usize> = (0..apps.len()).collect();
        let keys = policy::hidden::HiddenGames::new(&source.as_policy(), hidden);
        let any_hidden = if hidden.is_empty() {
            false
        } else if show_hidden_apps {
            apps.iter()
                .any(|app| keys.contains(&app.uuid, app.id as u32))
        } else {
            shown.retain(|&idx| {
                let app = &apps[idx];
                !keys.contains(&app.uuid, app.id as u32)
            });
            shown.len() != apps.len()
        };
        let indices = if sort == Sort::default() {
            shown
        } else {
            let refs: Vec<&nightjar_policy::http::App> =
                shown.iter().map(|&idx| &apps[idx]).collect();
            pc_order_indices(
                &refs,
                source.id,
                library.shown().iter().chain(library.hidden()),
                sort,
            )
            .into_iter()
            .map(|at| shown[at])
            .collect()
        };
        let slice = Rc::new(PcAppsSlice {
            indices,
            any_hidden,
        });
        let key = PcAppsKey {
            host_id: source.id,
            unique_id: source.unique_id.to_owned(),
            classic: source.classic,
            apps: Arc::clone(apps),
            library_gen: lib_gen,
            show_hidden_apps,
            sort,
            hidden: hidden.to_vec(),
        };
        *self.pc_computes.borrow_mut() += 1;
        *self.pc_cached.borrow_mut() = Some((key, Rc::clone(&slice)));
        slice
    }

    pub fn pc_computes(&self) -> u64 {
        *self.pc_computes.borrow()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sort {
    pub by: HomeSort,
    pub order: HomeOrder,
}

impl Sort {
    pub fn of(settings: &Settings) -> Self {
        Self {
            by: settings.home_sort,
            order: settings.home_order,
        }
    }

    pub fn shown(settings: &Settings, entries: &[Entry]) -> Self {
        Self::of(settings).available(entries)
    }

    pub(crate) fn available(mut self, entries: &[Entry]) -> Self {
        if !offered_sorts(entries).contains(&self.by) {
            self.by = HomeSort::Title;
        }
        self
    }

    fn as_policy(self) -> policy::Sort {
        policy::Sort {
            by: self.by,
            order: self.order,
        }
    }
}

/// When and how long one PC says its apps were played, by app id, read from its copies in the
/// merged library's `entries`.
fn pc_played<'e>(
    host: u64,
    entries: impl IntoIterator<Item = &'e Entry>,
) -> std::collections::HashMap<u32, (Option<u64>, Option<u64>)> {
    entries
        .into_iter()
        .flat_map(|entry| entry.copies.iter())
        .filter(|copy| copy.host == host)
        .map(|copy| (copy.app_id, (copy.last_played, copy.playtime_minutes)))
        .collect()
}

/// One PC's apps in the order its own page lists them, under the sort chosen for Home
/// (`nightjar_policy::library_order::pc_order`, the rule Android's list uses too): as the PC
/// arranged them by title A to Z, sorted otherwise. An app none of the PC's copies in `entries`
/// matches says nothing of when or how long it was played.
fn pc_order_indices<'a, 'e>(
    apps: &[&'a nightjar_policy::http::App],
    host: u64,
    entries: impl IntoIterator<Item = &'e Entry>,
    sort: Sort,
) -> Vec<usize> {
    let played = pc_played(host, entries);
    let facts: Vec<nightjar_policy::library_order::Facts> = apps
        .iter()
        .map(|app| {
            let (last_played, playtime_minutes) =
                played.get(&(app.id as u32)).copied().unwrap_or_default();
            nightjar_policy::library_order::Facts {
                title: app.name.clone(),
                last_played,
                playtime_minutes,
                host_order: None,
            }
        })
        .collect();
    nightjar_policy::library_order::pc_order(&facts, sort.by.key(), sort.order.direction())
}

pub fn pc_list<'a, 'e>(
    apps: Vec<&'a nightjar_policy::http::App>,
    host: u64,
    entries: impl IntoIterator<Item = &'e Entry>,
    sort: Sort,
) -> Vec<&'a nightjar_policy::http::App> {
    if sort == Sort::default() {
        return apps;
    }
    pc_order_indices(&apps, host, entries, sort)
        .into_iter()
        .map(|at| apps[at])
        .collect()
}

/// The sorts a PC's own page offers: Play time only while the PC says how long any of its games
/// was played, as [`offered_sorts`] does for Home.
pub fn pc_offered_sorts<'e>(
    host: u64,
    entries: impl IntoIterator<Item = &'e Entry>,
) -> Vec<HomeSort> {
    let timed = pc_played(host, entries)
        .values()
        .any(|(_, minutes)| minutes.is_some());
    HomeSort::ALL
        .into_iter()
        .filter(|sort| *sort != HomeSort::Playtime || timed)
        .collect()
}

#[derive(Clone, Copy, Default)]
pub struct Played<'a> {
    pub sources: &'a [Source<'a>],
    pub recents: &'a [Recent],
}

impl<'a> Played<'a> {
    pub fn last(self, entry: &Entry) -> Option<u64> {
        last_played(entry, self.sources, self.recents)
    }
}

pub(crate) fn filtered_indices<'a>(
    pool: &[Entry],
    filter: &LibraryFilter,
    sort: Sort,
    played: Played<'_>,
    matching_title: impl Fn(usize) -> Option<&'a str>,
) -> Vec<usize> {
    let sources = to_policy(played.sources);
    policy::filters::filtered_indices(
        pool,
        filter,
        sort.as_policy(),
        policy::Played {
            sources: &sources,
            recents: played.recents,
        },
        matching_title,
    )
}

pub fn filtered<'a>(
    pool: &'a [Entry],
    filter: &LibraryFilter,
    sort: Sort,
    played: Played<'_>,
) -> Vec<&'a Entry> {
    let p = to_policy(played.sources);
    policy::filtered(
        pool,
        filter,
        sort.as_policy(),
        policy::Played {
            sources: &p,
            recents: played.recents,
        },
    )
}

pub fn home_rows<'a>(
    entries: &'a [Entry],
    group: HomeGroup,
    sort: Sort,
    played: Played<'_>,
) -> Vec<LibraryRow<'a>> {
    let p = to_policy(played.sources);
    policy::home_rows(
        entries,
        group,
        sort.as_policy(),
        policy::Played {
            sources: &p,
            recents: played.recents,
        },
    )
}

#[cfg(test)]
pub fn library_rows<'a>(
    entries: &'a [Entry],
    sort: Sort,
    played: Played<'_>,
) -> Vec<LibraryRow<'a>> {
    home_rows(entries, HomeGroup::Store, sort, played)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostLine {
    Games(usize),
    SavedGames(usize),
    Offline,
    NoLibrary,
}

impl HostLine {
    pub fn text(self) -> String {
        match self {
            Self::Games(n) => trf("Games: {}", &[&n.to_string()]),
            Self::SavedGames(n) => trf("Offline. Saved games: {}", &[&n.to_string()]),
            Self::Offline => tr("Offline").to_owned(),
            Self::NoLibrary => tr("Games not loaded yet").to_owned(),
        }
    }
}

pub fn host_line(source: &Source<'_>) -> HostLine {
    match policy::host_line(&source.as_policy()) {
        policy::HostLine::Games(n) => HostLine::Games(n),
        policy::HostLine::SavedGames(n) => HostLine::SavedGames(n),
        policy::HostLine::Offline => HostLine::Offline,
        policy::HostLine::NoLibrary => HostLine::NoLibrary,
    }
}

pub fn list_line(entry: &Entry, played: Option<u64>, now: u64) -> String {
    list_line_with_day(entry, played, now, crate::platform_hooks::hooks().local_day)
}

pub(crate) fn list_line_with_day(
    entry: &Entry,
    played: Option<u64>,
    now: u64,
    local_day: fn(u64) -> i64,
) -> String {
    let when = played.map(|at| played_when(at, now, local_day));
    match (entry.store_name(), when) {
        (Some(s), Some(w)) => format!("{s} · {w}"),
        (Some(s), None) => s.to_owned(),
        (None, Some(w)) => w,
        (None, None) => String::new(),
    }
}

pub(crate) fn played_when(at: u64, now: u64, local_day: fn(u64) -> i64) -> String {
    if at == 0 {
        return tr("Not played yet").to_owned();
    }
    match (local_day(now) - local_day(at)).max(0) {
        0 => tr("Played today").to_owned(),
        1 => tr("Played yesterday").to_owned(),
        n => trf("Played {} days ago", &[&n.to_string()]),
    }
}

/// [`played_when`] under a name that says what it is. None for a game that was never played.
pub(crate) fn played_day(at: u64, now: u64, local_day: fn(u64) -> i64) -> Option<String> {
    (at > 0).then(|| match (local_day(now) - local_day(at)).max(0) {
        0 => tr("Today").to_owned(),
        1 => tr("Yesterday").to_owned(),
        n => trf("{} days ago", &[&n.to_string()]),
    })
}

#[cfg(test)]
mod tests;
