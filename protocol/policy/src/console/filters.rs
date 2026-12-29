//! Library filter chips, Home row grouping, sorting, search narrowing, and Android Home projection.

use super::merge::{Copy, Entry, Merged, Source};
use super::projections::last_played;
use super::{Favourite, HomeGroup, HomeOrder, HomeSort, Recent};
use crate::library_order;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

fn collection_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// Case-insensitive, whitespace-trimmed comparison for collection names.
pub fn same_collection(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if a.is_ascii() && b.is_ascii() {
        a.eq_ignore_ascii_case(b)
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

/// Active filter selection for Library / All games / Android Home.
#[derive(Clone, Debug, Eq, Serialize, Deserialize)]
pub enum LibraryFilter {
    All,
    Installed,
    NotInstalled,
    Store(String),
    Collection(String),
    NoCollection,
    Games,
    Other,
    Unadded,
    Hidden,
}

impl PartialEq for LibraryFilter {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::All, Self::All)
            | (Self::Installed, Self::Installed)
            | (Self::NotInstalled, Self::NotInstalled)
            | (Self::NoCollection, Self::NoCollection)
            | (Self::Games, Self::Games)
            | (Self::Other, Self::Other)
            | (Self::Unadded, Self::Unadded)
            | (Self::Hidden, Self::Hidden) => true,
            (Self::Store(a), Self::Store(b)) => a == b,
            (Self::Collection(a), Self::Collection(b)) => same_collection(a, b),
            _ => false,
        }
    }
}

impl Hash for LibraryFilter {
    fn hash<H: Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Store(s) => s.hash(state),
            Self::Collection(c) => collection_key(c).hash(state),
            _ => {}
        }
    }
}

impl LibraryFilter {
    pub fn key(&self) -> String {
        match self {
            Self::All => "filter:all".into(),
            Self::Installed => "filter:installed".into(),
            Self::NotInstalled => "filter:not_installed".into(),
            Self::Store(s) => format!("filter:store:{s}"),
            Self::Collection(c) => format!("filter:collection:{}", collection_key(c)),
            Self::NoCollection => "filter:no_collection".into(),
            Self::Games => "filter:games".into(),
            Self::Other => "filter:other".into(),
            Self::Unadded => "filter:unadded".into(),
            Self::Hidden => "filter:hidden".into(),
        }
    }

    pub fn matches(&self, entry: &Entry) -> bool {
        match self {
            Self::Hidden => true,
            Self::Unadded => !entry.added(),
            Self::All => entry.added(),
            Self::Installed => entry.added() && entry.installed(),
            Self::NotInstalled => entry.added() && !entry.installed(),
            Self::Store(s) => entry.added() && entry.store().is_some_and(|st| st == s),
            Self::Collection(c) => {
                entry.added()
                    && entry
                        .collection_names()
                        .any(|name| same_collection(name, c))
            }
            Self::NoCollection => entry.added() && entry.collection_names().next().is_none(),
            Self::Games => entry.added() && entry.store().is_some(),
            Self::Other => entry.added() && entry.store().is_none(),
        }
    }
}

/// Wire key representation used by Android `HomeModel` JNI calls.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HomeFilterKey {
    All,
    Installed,
    NotInstalled,
    Store { id: String },
    Collection { name: String },
    Unadded,
    Hidden,
}

impl HomeFilterKey {
    pub fn to_filter(&self) -> LibraryFilter {
        match self {
            Self::All => LibraryFilter::All,
            Self::Installed => LibraryFilter::Installed,
            Self::NotInstalled => LibraryFilter::NotInstalled,
            Self::Store { id } => LibraryFilter::Store(id.clone()),
            Self::Collection { name } => LibraryFilter::Collection(name.clone()),
            Self::Unadded => LibraryFilter::Unadded,
            Self::Hidden => LibraryFilter::Hidden,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterChip {
    pub filter: LibraryFilter,
    pub store_name: Option<String>,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowKind {
    Store { id: String, name: String },
    Collection { name: String },
    NoCollection,
    Games,
    Other,
    Installed,
    NotInstalled,
    Library,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeRow<'a> {
    pub kind: RowKind,
    pub filter: LibraryFilter,
    pub games: Vec<&'a Entry>,
}

impl HomeRow<'_> {
    pub fn key(&self) -> String {
        match &self.kind {
            RowKind::Store { id, .. } => format!("row:store:{id}"),
            RowKind::Collection { name } => format!("row:collection:{}", collection_key(name)),
            RowKind::NoCollection => "row:no-collection".into(),
            RowKind::Games => "row:games".into(),
            RowKind::Other => "row:other".into(),
            RowKind::Installed => "row:installed".into(),
            RowKind::NotInstalled => "row:not-installed".into(),
            RowKind::Library => "row:library".into(),
        }
    }
}

/// Active sort pair for Home rows and All games.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sort {
    pub by: HomeSort,
    pub order: HomeOrder,
}

/// References used to compute each entry's latest played time during sorting.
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

/// Display name for a store slug: uses `name` if non-empty, else known product name,
/// else `key` with its first character capitalized.
pub fn store_name(key: &str, name: &str) -> String {
    let trimmed = name.trim();
    if !trimmed.is_empty() {
        return trimmed.to_owned();
    }
    match key.trim().to_ascii_lowercase().as_str() {
        "steam" => "Steam".into(),
        "epic" => "Epic Games".into(),
        "gog" => "GOG".into(),
        "ea" => "EA".into(),
        "ubisoft" => "Ubisoft Connect".into(),
        "microsoft" | "xbox" => "Xbox".into(),
        "battlenet" => "Battle.net".into(),
        "playnite" => "Playnite".into(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            }
        }
    }
}

#[derive(Default)]
struct FilterCounts<'a> {
    added: usize,
    unadded: usize,
    installed: usize,
    no_store: usize,
    no_collection: usize,
    stores: BTreeMap<&'a str, (Option<&'a str>, usize)>,
    collections: BTreeMap<String, (&'a str, usize, Option<usize>)>,
}

impl<'a> FilterCounts<'a> {
    fn of(entries: impl IntoIterator<Item = &'a Entry>) -> Self {
        let mut counts = Self::default();
        for (index, entry) in entries.into_iter().enumerate() {
            if !entry.added() {
                counts.unadded += 1;
                continue;
            }
            counts.added += 1;
            counts.installed += usize::from(entry.installed());
            if let Some(id) = entry.store() {
                let (_, count) = counts
                    .stores
                    .entry(id)
                    .or_insert_with(|| (entry.store_name(), 0));
                *count += 1;
            } else {
                counts.no_store += 1;
            }
            let mut names = entry.collection_names().peekable();
            counts.no_collection += usize::from(names.peek().is_none());
            for name in names {
                // Copies on several PCs can name the same collection. Count the title once.
                let (_, count, last) = counts
                    .collections
                    .entry(collection_key(name))
                    .or_insert((name, 0, None));
                if *last != Some(index) {
                    *count += 1;
                    *last = Some(index);
                }
            }
        }
        counts
    }
}

/// Update counts for an existing set of chips after a search. Keep the order and names
/// of the original chips even when the results contain only one store or collection.
pub fn recount_filters<'a>(
    chips: &mut [FilterChip],
    matching: impl IntoIterator<Item = &'a Entry>,
    hidden_count: usize,
) {
    let counts = FilterCounts::of(matching);
    for chip in chips {
        chip.count = match &chip.filter {
            LibraryFilter::All => counts.added,
            LibraryFilter::Unadded => counts.unadded,
            LibraryFilter::Installed => counts.installed,
            LibraryFilter::NotInstalled => counts.added - counts.installed,
            LibraryFilter::Games => counts.added - counts.no_store,
            LibraryFilter::Other => counts.no_store,
            LibraryFilter::Store(id) => counts.stores.get(id.as_str()).map_or(0, |v| v.1),
            LibraryFilter::Collection(name) => counts
                .collections
                .get(&collection_key(name))
                .map_or(0, |v| v.1),
            LibraryFilter::NoCollection => counts.no_collection,
            LibraryFilter::Hidden => hidden_count,
        };
    }
}

/// Filter chips offered for the non-hidden entries, ordered by group, store size and collection name.
pub fn library_filters(entries: &[Entry]) -> Vec<FilterChip> {
    let counts = FilterCounts::of(entries);
    let mut chips = Vec::new();
    let mut push = |filter, store_name, count| {
        if count > 0 {
            chips.push(FilterChip {
                filter,
                store_name,
                count,
            });
        }
    };
    push(LibraryFilter::All, None, counts.added);
    if counts.installed < counts.added {
        push(LibraryFilter::Installed, None, counts.installed);
        push(
            LibraryFilter::NotInstalled,
            None,
            counts.added - counts.installed,
        );
    }
    if counts.stores.len() > 1 || (!counts.stores.is_empty() && counts.no_store > 0) {
        if counts.stores.len() > 1 {
            push(LibraryFilter::Games, None, counts.added - counts.no_store);
        }
        let mut stores: Vec<_> = counts
            .stores
            .into_iter()
            .map(|(id, (name, count))| {
                (
                    id,
                    name.map_or_else(|| store_name(id, ""), str::to_owned),
                    count,
                )
            })
            .collect();
        stores.sort_by_cached_key(|(_, name, count)| {
            (std::cmp::Reverse(*count), name.to_lowercase())
        });
        for (id, name, count) in stores {
            push(LibraryFilter::Store(id.to_owned()), Some(name), count);
        }
        push(LibraryFilter::Other, None, counts.no_store);
    }
    if !counts.collections.is_empty() {
        for (name, count, _) in counts.collections.into_values() {
            push(
                LibraryFilter::Collection(name.to_owned()),
                Some(name.to_owned()),
                count,
            );
        }
        push(LibraryFilter::NoCollection, None, counts.no_collection);
    }
    push(LibraryFilter::Unadded, None, counts.unadded);
    chips
}

/// Which `HomeGroup` options make sense for `entries`.
pub fn offered_groups(entries: &[Entry]) -> Vec<HomeGroup> {
    let has_collections = entries
        .iter()
        .any(|e| e.collection_names().next().is_some());
    let installed_count = entries.iter().filter(|e| e.installed()).count();
    let has_both_install = installed_count > 0 && installed_count < entries.len();
    let mut out = vec![HomeGroup::Store, HomeGroup::Type];
    if has_collections {
        out.push(HomeGroup::Collection);
    }
    if has_both_install {
        out.push(HomeGroup::Installation);
    }
    out.push(HomeGroup::None);
    out
}

/// Effective `HomeGroup` after falling back when `group` has no basis in `entries`.
pub fn shown_group(group: HomeGroup, entries: &[Entry]) -> HomeGroup {
    if offered_groups(entries).contains(&group) {
        group
    } else {
        HomeGroup::Store
    }
}

/// Which `HomeSort` options are offered for `entries`: Title, LastPlayed, and HostOrder always;
/// Playtime only when some PC reports playtime.
pub fn offered_sorts(entries: &[Entry]) -> Vec<HomeSort> {
    let mut out = vec![HomeSort::Title, HomeSort::LastPlayed];
    if entries.iter().any(|e| e.playtime_minutes().is_some()) {
        out.push(HomeSort::Playtime);
    }
    out.push(HomeSort::HostOrder);
    out
}

/// Effective sort for a library filter: `"Not added"` defaults to [`HomeSort::HostOrder`]
/// ascending (preserving the host's fit ranking) whenever the active sort is the default Title A-Z
/// or a play-history sort that unadded games lack; an explicit override or explicit Title
/// descending / HostOrder choice is preserved.
pub fn effective_sort_for_filter(
    filter: &LibraryFilter,
    sort: Sort,
    explicit_override: Option<Sort>,
) -> Sort {
    if let Some(chosen) = explicit_override {
        return chosen;
    }
    if *filter == LibraryFilter::Unadded
        && (sort == Sort::default() || matches!(sort.by, HomeSort::LastPlayed | HomeSort::Playtime))
    {
        return Sort {
            by: HomeSort::HostOrder,
            order: HomeOrder::Ascending,
        };
    }
    sort
}

fn sort_value(entry: &Entry, sort: HomeSort, played: Played<'_>) -> Option<u64> {
    match sort {
        HomeSort::LastPlayed => played.last(entry),
        HomeSort::Playtime => entry.playtime_minutes(),
        HomeSort::HostOrder => entry.host_order(),
        HomeSort::Title => None,
    }
}

pub fn sort_entries(entries: &mut [&Entry], sort: Sort, played: Played<'_>) {
    library_order::sort_items(
        entries,
        sort.by.key(),
        sort.order.direction(),
        |entry| entry.title.to_lowercase(),
        |entry| sort_value(entry, sort.by, played),
    );
}

/// Filter before sorting when a caller has cached title keys. Return the original
/// positions. The callback supplies a lowercase title, or None to exclude a search miss.
pub fn filtered_indices<'a>(
    pool: &[Entry],
    filter: &LibraryFilter,
    sort: Sort,
    played: Played<'_>,
    matching_title: impl Fn(usize) -> Option<&'a str>,
) -> Vec<usize> {
    let sort = effective_sort_for_filter(filter, sort, None);
    let mut matched: Vec<_> = pool
        .iter()
        .enumerate()
        .filter(|(_, entry)| filter.matches(entry))
        .filter_map(|(i, _)| Some((i, matching_title(i)?)))
        .collect();
    library_order::sort_items(
        &mut matched,
        sort.by.key(),
        sort.order.direction(),
        |(_, title)| title,
        |(i, _)| sort_value(&pool[i], sort.by, played),
    );
    matched.into_iter().map(|(i, _)| i).collect()
}

/// Filters `pool` by `filter` and sorts using `sort` + `played` (applying
/// [`effective_sort_for_filter`] so `"Not added"` keeps host order by default).
pub fn filtered<'a>(
    pool: &'a [Entry],
    filter: &LibraryFilter,
    sort: Sort,
    played: Played<'_>,
) -> Vec<&'a Entry> {
    let effective = effective_sort_for_filter(filter, sort, None);
    let mut out: Vec<&'a Entry> = pool.iter().filter(|e| filter.matches(e)).collect();
    sort_entries(&mut out, effective, played);
    out
}

/// Groups `entries` into ordered Home shelves according to `group`, sorting each shelf with
/// installed games first and each partition in `sort` order.
pub fn home_rows<'a>(
    entries: &'a [Entry],
    group: HomeGroup,
    sort: Sort,
    played: Played<'_>,
) -> Vec<HomeRow<'a>> {
    let sort_vec = |refs: Vec<&'a Entry>| -> Vec<&'a Entry> {
        let (mut installed, mut not_installed): (Vec<_>, Vec<_>) =
            refs.into_iter().partition(|e| e.installed());
        sort_entries(&mut installed, sort, played);
        sort_entries(&mut not_installed, sort, played);
        installed.extend(not_installed);
        installed
    };
    match shown_group(group, entries) {
        HomeGroup::None => {
            if entries.is_empty() {
                Vec::new()
            } else {
                vec![HomeRow {
                    kind: RowKind::Library,
                    filter: LibraryFilter::All,
                    games: sort_vec(entries.iter().collect()),
                }]
            }
        }
        HomeGroup::Type => {
            let mut games = Vec::new();
            let mut other = Vec::new();
            for entry in entries {
                if entry.store().is_some() {
                    games.push(entry);
                } else {
                    other.push(entry);
                }
            }
            let mut rows = Vec::new();
            if !games.is_empty() {
                rows.push(HomeRow {
                    kind: RowKind::Games,
                    filter: LibraryFilter::Games,
                    games: sort_vec(games),
                });
                if !other.is_empty() {
                    rows.push(HomeRow {
                        kind: RowKind::Other,
                        filter: LibraryFilter::Other,
                        games: sort_vec(other),
                    });
                }
            } else if !other.is_empty() {
                rows.push(HomeRow {
                    kind: RowKind::Library,
                    filter: LibraryFilter::All,
                    games: sort_vec(other),
                });
            }
            rows
        }
        HomeGroup::Installation => {
            let mut installed = Vec::new();
            let mut not_installed = Vec::new();
            for entry in entries {
                if entry.installed() {
                    installed.push(entry);
                } else {
                    not_installed.push(entry);
                }
            }
            let mut rows = Vec::new();
            if !installed.is_empty() {
                rows.push(HomeRow {
                    kind: RowKind::Installed,
                    filter: LibraryFilter::Installed,
                    games: sort_vec(installed),
                });
            }
            if !not_installed.is_empty() {
                rows.push(HomeRow {
                    kind: RowKind::NotInstalled,
                    filter: LibraryFilter::NotInstalled,
                    games: sort_vec(not_installed),
                });
            }
            rows
        }
        HomeGroup::Collection => {
            let mut cols = BTreeMap::new();
            let mut none = Vec::new();
            for (index, entry) in entries.iter().enumerate() {
                let mut names = entry.collection_names().peekable();
                if names.peek().is_none() {
                    none.push(entry);
                }
                for name in names {
                    let (_, list, last) = cols
                        .entry(collection_key(name))
                        .or_insert_with(|| (name, Vec::new(), None));
                    if *last != Some(index) {
                        list.push(entry);
                        *last = Some(index);
                    }
                }
            }
            let mut rows: Vec<HomeRow> = cols
                .into_values()
                .map(|(name, list, _)| HomeRow {
                    filter: LibraryFilter::Collection(name.to_owned()),
                    kind: RowKind::Collection {
                        name: name.to_owned(),
                    },
                    games: sort_vec(list),
                })
                .collect();
            if !none.is_empty() {
                rows.push(HomeRow {
                    kind: RowKind::NoCollection,
                    filter: LibraryFilter::NoCollection,
                    games: sort_vec(none),
                });
            }
            rows
        }
        HomeGroup::Store => {
            let mut stores: BTreeMap<&str, (String, Vec<&Entry>)> = BTreeMap::new();
            let mut other = Vec::new();
            for entry in entries {
                if let Some(id) = entry.store() {
                    let (_, list) = stores.entry(id).or_insert_with(|| {
                        let name = entry
                            .store_name()
                            .map_or_else(|| store_name(id, ""), str::to_owned);
                        (name, Vec::new())
                    });
                    list.push(entry);
                } else {
                    other.push(entry);
                }
            }
            let mut store_rows: Vec<HomeRow<'a>> = stores
                .into_iter()
                .map(|(id, (name, list))| HomeRow {
                    filter: LibraryFilter::Store(id.to_owned()),
                    kind: RowKind::Store {
                        id: id.to_owned(),
                        name,
                    },
                    games: sort_vec(list),
                })
                .collect();
            store_rows.sort_by_key(|a| std::cmp::Reverse(a.games.len()));
            if !other.is_empty() {
                store_rows.push(HomeRow {
                    kind: RowKind::Other,
                    filter: LibraryFilter::Other,
                    games: sort_vec(other),
                });
            }
            if store_rows.len() == 1
                && matches!(store_rows[0].kind, RowKind::Other)
                && let Some(only) = store_rows.first_mut()
            {
                only.kind = RowKind::Library;
                only.filter = LibraryFilter::All;
            }
            store_rows
        }
    }
}

/// How many items of a row fit before an "All" tile, given `columns`.
pub fn fit_row(total: usize, columns: usize) -> (usize, bool) {
    if total <= columns {
        (total, false)
    } else {
        (columns.saturating_sub(1), true)
    }
}

#[derive(PartialEq, Eq)]
struct MemoSourceSig {
    id: u64,
    unique_id: String,
    name: String,
    online: bool,
    paired: bool,
    classic: bool,
    host_control: bool,
    resume_only: bool,
    library: Option<crate::http::native_api::library::Library>,
    last_played: Option<BTreeMap<String, u64>>,
    playtime_minutes: Option<BTreeMap<String, u64>>,
    collections: Option<BTreeMap<String, Vec<String>>>,
    session: Option<crate::http::native_api::session::Session>,
}

impl MemoSourceSig {
    fn matches(&self, source: &Source<'_>) -> bool {
        self.id == source.id
            && self.unique_id == source.unique_id
            && self.name == source.name
            && self.online == source.online
            && self.paired == source.paired
            && self.classic == source.classic
            && self.host_control == source.host_control
            && self.resume_only == source.resume_only
            && self.session.as_ref() == source.session
            && self.library.as_ref() == source.library
            && self.last_played.as_ref() == source.last_played
            && self.playtime_minutes.as_ref() == source.playtime_minutes
            && self.collections.as_ref() == source.collections
    }
}

type LibraryMemoEntry = (Vec<MemoSourceSig>, Vec<Favourite>, Merged);

/// Simple frame-level memo cache for merged + hidden-split library on Desktop UI.
#[derive(Default)]
pub struct LibraryMemo {
    cached: RefCell<Option<LibraryMemoEntry>>,
    merges: RefCell<u64>,
}

impl LibraryMemo {
    pub fn get(&self, sources: &[Source<'_>], hidden: &[Favourite]) -> Merged {
        if let Some((prev_sig, prev_hidden, prev_merged)) = self.cached.borrow().as_ref()
            && prev_hidden == hidden
            && prev_sig.len() == sources.len()
            && prev_sig
                .iter()
                .zip(sources)
                .all(|(sig, source)| sig.matches(source))
        {
            return prev_merged.clone();
        }
        let sig: Vec<MemoSourceSig> = sources
            .iter()
            .map(|s| MemoSourceSig {
                id: s.id,
                unique_id: s.unique_id.to_owned(),
                name: s.name.to_owned(),
                online: s.online,
                paired: s.paired,
                classic: s.classic,
                host_control: s.host_control,
                resume_only: s.resume_only,
                library: s.library.cloned(),
                last_played: s.last_played.cloned(),
                playtime_minutes: s.playtime_minutes.cloned(),
                collections: s.collections.cloned(),
                session: s.session.cloned(),
            })
            .collect();
        let merged = Merged::of(sources, hidden);
        *self.merges.borrow_mut() += 1;
        *self.cached.borrow_mut() = Some((sig, hidden.to_vec(), merged.clone()));
        merged
    }

    pub fn merges(&self) -> u64 {
        *self.merges.borrow()
    }
}

/// Serialized filter chip DTO for Android `HomeModel`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectedChip {
    pub key: String,
    pub label: String,
    pub count: usize,
    pub selected: bool,
}

/// Serialized library card DTO for Android `HomeModel`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectedCard {
    pub key: String,
    pub title: String,
    pub host_id: String,
    pub host_name: String,
    pub host_online: bool,
    pub install_id: String,
    pub app_id: u32,
    pub added: bool,
    pub installed: bool,
    pub running: bool,
    pub host_count: usize,
    pub store_source: Option<String>,
    pub store_name: Option<String>,
    pub cover_path: Option<String>,
    pub cover_version: String,
    pub last_played: Option<u64>,
    pub playtime_minutes: Option<u64>,
    pub copies: Vec<Copy>,
}

/// Complete Home projection produced in Rust for Android `HomeModel`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeProjection {
    pub active_filter_key: String,
    pub chips: Vec<ProjectedChip>,
    pub cards: Vec<ProjectedCard>,
    pub hidden_count: usize,
    pub available_sorts: Vec<HomeSort>,
}

/// Filters/searches/sorts `merged` entries for Android `HomeModel`.
pub fn project_home(
    shown: &[Entry],
    hidden: &[Entry],
    sources: &[Source<'_>],
    recents: &[Recent],
    requested_filter: &LibraryFilter,
    query: &str,
    sort: Sort,
) -> HomeProjection {
    let mut raw_chips = library_filters(shown);
    if !hidden.is_empty() {
        raw_chips.push(FilterChip {
            filter: LibraryFilter::Hidden,
            store_name: None,
            count: hidden.len(),
        });
    }
    let active_filter = if raw_chips.iter().any(|c| &c.filter == requested_filter) {
        requested_filter.clone()
    } else {
        raw_chips
            .first()
            .map_or(LibraryFilter::All, |c| c.filter.clone())
    };
    let words = query.trim().to_lowercase();
    let matches_query = |entry: &Entry| -> bool {
        if words.is_empty() {
            return true;
        }
        entry.title.to_lowercase().contains(&words)
            || entry
                .store_name()
                .is_some_and(|s| s.to_lowercase().contains(&words))
            || entry
                .copies
                .iter()
                .any(|c| c.host_name.to_lowercase().contains(&words))
            || entry
                .collection_names()
                .any(|c| c.to_lowercase().contains(&words))
    };

    let pool = if active_filter == LibraryFilter::Hidden {
        hidden
    } else {
        shown
    };
    let played = Played { sources, recents };
    let effective_sort = effective_sort_for_filter(&active_filter, sort, None);
    let mut visible: Vec<&Entry> = pool
        .iter()
        .filter(|e| active_filter.matches(e) && matches_query(e))
        .collect();
    sort_entries(&mut visible, effective_sort, played);

    let chips: Vec<ProjectedChip> = raw_chips
        .into_iter()
        .map(|c| {
            let label = match &c.filter {
                LibraryFilter::All => "All".into(),
                LibraryFilter::Installed => "Installed".into(),
                LibraryFilter::NotInstalled => "Not installed".into(),
                LibraryFilter::Hidden => "Hidden".into(),
                LibraryFilter::Unadded => "Not added".into(),
                LibraryFilter::Other => "Other".into(),
                LibraryFilter::NoCollection => "No collection".into(),
                LibraryFilter::Games => "Games".into(),
                LibraryFilter::Store(id) => c.store_name.unwrap_or_else(|| store_name(id, "")),
                LibraryFilter::Collection(name) => c.store_name.unwrap_or_else(|| name.clone()),
            };
            ProjectedChip {
                key: c.filter.key(),
                label,
                count: c.count,
                selected: c.filter == active_filter,
            }
        })
        .collect();

    let mut host_ids_seen = BTreeSet::new();
    let cards: Vec<ProjectedCard> = visible
        .into_iter()
        .map(|entry| {
            host_ids_seen.clear();
            for copy in &entry.copies {
                host_ids_seen.insert(copy.host_uid.as_str());
            }
            let best = entry.best();
            let lp = last_played(entry, sources, recents);
            let cover = entry.cover();
            ProjectedCard {
                key: entry.key.clone(),
                title: entry.title.clone(),
                host_id: best.host_uid.clone(),
                host_name: best.host_name.clone(),
                host_online: best.online,
                install_id: best.install_id.clone(),
                app_id: best.app_id,
                added: entry.added(),
                installed: entry.installed(),
                running: entry.running(),
                host_count: host_ids_seen.len().max(1),
                store_source: entry.store().map(str::to_owned),
                store_name: entry.store_name().map(str::to_owned),
                cover_path: cover.and_then(|c| c.cover_path.clone()),
                cover_version: cover.map_or_else(String::new, |c| c.cover_version.clone()),
                last_played: lp,
                playtime_minutes: entry.playtime_minutes(),
                copies: entry.copies.clone(),
            }
        })
        .collect();

    HomeProjection {
        active_filter_key: active_filter.key(),
        chips,
        cards,
        hidden_count: hidden.len(),
        available_sorts: offered_sorts(shown),
    }
}
