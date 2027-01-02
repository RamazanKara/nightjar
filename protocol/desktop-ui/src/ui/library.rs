//! The games of every PC: what their filters and sorts show, All games, a PC's own list, and what playing one
//! does.

use super::dialogs::{approve_dialog, short_device_name};
use super::pcs::{PcAction, pc_line_of};
use super::*;

/// Which inverted dropdown popover is currently open on the All games library screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LibraryPopover {
    Platform,
    Sort,
    Genre,
    Length,
}

/// How wide a List line grows: past it, the store and the date sit too far from the title.
pub(super) const LIST_MAX_W: f32 = 760.0;
/// The places a PC's list holds open while it loads.
const LOADING_ROWS: usize = 2;

/// Memoized base filter chips for All games, rebuilt only when `library` changes.
struct AllGamesBaseChips {
    library_gen: u64,
    chips: Vec<console::FilterChip>,
}

/// Memoized search-narrowed filter chips for All games.
struct AllGamesCountedChips {
    library_gen: u64,
    raw_query: String,
    active_filter: console::LibraryFilter,
    words: String,
    chips: Vec<console::FilterChip>,
}

/// Memoized Genre/Length chip lists for All games, holding a clone of `Hosts::facts` so
/// `Arc::make_mut` forces a new pointer whenever facts update.
struct AllGamesFactsChips {
    library_gen: u64,
    facts:
        std::sync::Arc<std::collections::HashMap<String, nightjar_policy::game_info::cache::Facts>>,
    genres: Vec<nightjar_policy::game_info::library::Choice<String>>,
    lengths: Vec<
        nightjar_policy::game_info::library::Choice<nightjar_policy::game_info::library::Length>,
    >,
}

/// Memoized All games filtered/sorted entry indices into `entries` (or `hidden` when Hidden).
struct AllGamesShown {
    library_gen: u64,
    filter: console::LibraryFilter,
    raw_query: String,
    home_sort: crate::config::HomeSort,
    home_order: HomeOrder,
    recents: Vec<crate::config::Recent>,
    genre: Option<String>,
    length: Option<nightjar_policy::game_info::library::Length>,
    facts:
        std::sync::Arc<std::collections::HashMap<String, nightjar_policy::game_info::cache::Facts>>,
    indices: Vec<usize>,
}

/// Remembers that every game in `library_gen` is already present in `facts_asked`.
struct AllGamesFactsAsked {
    library_gen: u64,
    facts_asked: std::sync::Arc<std::collections::HashSet<String>>,
}

fn cached_base_chips(
    ctx: &egui::Context,
    library: &console::Merged,
) -> std::sync::Arc<AllGamesBaseChips> {
    let id = Id::unique("all-games-base-chips");
    let lib_gen = library.generation();
    if let Some(hit) = ctx.data(|d| d.get_temp::<std::sync::Arc<AllGamesBaseChips>>(id))
        && hit.library_gen == lib_gen
    {
        return hit;
    }
    let mut chips = console::library_filters(library.shown());
    if !library.hidden().is_empty() {
        chips.push(console::FilterChip {
            filter: console::LibraryFilter::Hidden,
            store_name: None,
            count: library.hidden().len(),
        });
    }
    let fresh = std::sync::Arc::new(AllGamesBaseChips {
        library_gen: lib_gen,
        chips,
    });
    ctx.data_mut(|d| d.insert_temp(id, std::sync::Arc::clone(&fresh)));
    fresh
}

fn cached_counted_chips(
    ctx: &egui::Context,
    library: &console::Merged,
    base_chips: &[console::FilterChip],
    raw_query: &str,
    active_filter: &console::LibraryFilter,
) -> std::sync::Arc<AllGamesCountedChips> {
    let id = Id::unique("all-games-counted-chips");
    let lib_gen = library.generation();
    if let Some(hit) = ctx.data(|d| d.get_temp::<std::sync::Arc<AllGamesCountedChips>>(id))
        && hit.library_gen == lib_gen
        && hit.raw_query == raw_query
        && hit.active_filter == *active_filter
    {
        return hit;
    }
    let words = raw_query.trim().to_lowercase();
    let mut chips = base_chips.to_vec();
    if !words.is_empty() {
        count_chips(
            &mut chips,
            library.shown(),
            library.shown_meta(),
            library.hidden(),
            library.hidden_meta(),
            &words,
        );
        chips.retain(|c| {
            c.count > 0 || c.filter == console::LibraryFilter::All || c.filter == *active_filter
        });
    }
    let fresh = std::sync::Arc::new(AllGamesCountedChips {
        library_gen: lib_gen,
        raw_query: raw_query.to_owned(),
        active_filter: active_filter.clone(),
        words,
        chips,
    });
    ctx.data_mut(|d| d.insert_temp(id, std::sync::Arc::clone(&fresh)));
    fresh
}

fn cached_facts_chips(
    ctx: &egui::Context,
    library: &console::Merged,
    hosts: &Hosts,
) -> std::sync::Arc<AllGamesFactsChips> {
    let id = Id::unique("all-games-facts-chips");
    let lib_gen = library.generation();
    if let Some(hit) = ctx.data(|d| d.get_temp::<std::sync::Arc<AllGamesFactsChips>>(id))
        && hit.library_gen == lib_gen
        && std::sync::Arc::ptr_eq(&hit.facts, &hosts.facts)
    {
        return hit;
    }
    let pool_facts: Vec<_> = library
        .shown_meta()
        .iter()
        .map(|meta| hosts.facts(&meta.facts_key))
        .collect();
    let genres = nightjar_policy::game_info::library::genres(&pool_facts);
    let lengths = nightjar_policy::game_info::library::lengths(&pool_facts);
    let fresh = std::sync::Arc::new(AllGamesFactsChips {
        library_gen: lib_gen,
        facts: std::sync::Arc::clone(&hosts.facts),
        genres,
        lengths,
    });
    ctx.data_mut(|d| d.insert_temp(id, std::sync::Arc::clone(&fresh)));
    fresh
}

#[allow(clippy::too_many_arguments)]
fn cached_all_games_shown(
    ctx: &egui::Context,
    library: &console::Merged,
    sources: &[Source<'_>],
    hosts: &Hosts,
    sort: console::Sort,
    recents: &[crate::config::Recent],
    filter: &console::LibraryFilter,
    raw_query: &str,
    words: &str,
    genre: Option<&str>,
    length: Option<nightjar_policy::game_info::library::Length>,
) -> std::sync::Arc<AllGamesShown> {
    let id = Id::unique("all-games-shown");
    let lib_gen = library.generation();
    if let Some(hit) = ctx.data(|d| d.get_temp::<std::sync::Arc<AllGamesShown>>(id))
        && hit.library_gen == lib_gen
        && hit.filter == *filter
        && hit.raw_query == raw_query
        && hit.home_sort == sort.by
        && hit.home_order == sort.order
        && hit.recents.as_slice() == recents
        && hit.genre.as_deref() == genre
        && hit.length == length
        && std::sync::Arc::ptr_eq(&hit.facts, &hosts.facts)
    {
        return hit;
    }
    let entries = library.shown();
    let (pool, pool_meta) = if *filter == console::LibraryFilter::Hidden {
        (library.hidden(), library.hidden_meta())
    } else {
        (entries, library.shown_meta())
    };
    let played = console::Played { sources, recents };
    let has_facts_filter = genre.is_some() || length.is_some();
    let indices = console::filtered_indices(pool, filter, sort.available(entries), played, |idx| {
        let meta = &pool_meta[idx];
        if !words.is_empty() && !meta.title_lower.contains(words) {
            return None;
        }
        if has_facts_filter
            && !nightjar_policy::game_info::library::shows(
                hosts.facts(&meta.facts_key),
                genre,
                length,
            )
        {
            return None;
        }
        Some(&meta.title_lower)
    });
    let fresh = std::sync::Arc::new(AllGamesShown {
        library_gen: lib_gen,
        filter: filter.clone(),
        raw_query: raw_query.to_owned(),
        home_sort: sort.by,
        home_order: sort.order,
        recents: recents.to_vec(),
        genre: genre.map(str::to_owned),
        length,
        facts: std::sync::Arc::clone(&hosts.facts),
        indices,
    });
    ctx.data_mut(|d| d.insert_temp(id, std::sync::Arc::clone(&fresh)));
    fresh
}

impl Launcher {
    pub(super) fn add_host_dialog(&mut self) {
        self.dialog = Dialog::AddHost {
            text: String::new(),
            error: None,
        };
        self.focus_dialog = true;
    }

    /// "TV wants to pair" while a PC this device may approve for has a device waiting.
    pub(super) fn pairing_banner(&mut self, ui: &mut Ui, view: &View<'_>) {
        let mut waiting = view
            .hosts
            .list
            .iter()
            .flat_map(|h| h.waiting_to_pair().iter().map(move |r| (h, r)));
        let Some((host, request)) = waiting.next() else {
            return;
        };
        let more = waiting.count();
        let words = if more == 0 {
            trf("{} wants to pair", &[&short_device_name(&request.name)])
        } else {
            trf("{} devices want to pair", &[&(more + 1)])
        };
        let banner = button(ui, Some(Icon::Key), &words, Tone::Quiet, Size::CONTROL);
        self.focus_item(&banner, "pairing-banner", false);
        if clicked_for(&banner, (host.id, &request.id, more == 0)) {
            self.dialog = if more == 0 {
                approve_dialog(host, request)
            } else {
                Dialog::PairRequests { only: None }
            };
            self.focus_dialog = true;
        }
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    }

    /// A game of the merged library as a line of the List layout; it opens and offers as its cover does.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn library_line(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        row: &str,
        entry: &console::Entry,
        line: &str,
        first: bool,
        commands: &mut Vec<Command>,
    ) {
        let cover = home::cover_of(view.hosts, entry);
        let art = cover.and_then(|c| shown_art(view, c.host, c.app));
        let badge = home::badge_of(entry);
        let best = entry.best();
        let (host, app) = cover.map_or((best.host, best.app_id), |c| (c.host, c.app));
        let cover_id = Id::unique(("cover-in", host, app));
        let key = format!("{row}:game:{}", entry.key);
        let response = list_row(ui, &key, cover_id, &entry.title, line, art, badge);
        if ui.is_rect_visible(response.rect) {
            let own = cover.is_some_and(|c| c.own);
            request_listed_cover(ui, view, host, app, own, commands);
        }
        self.focus_card(&response, &key, &entry.key, first);
        if response.clicked() {
            self.open(Screen::Game {
                host: best.host,
                app: best.app_id,
            });
        }
        if let Some(anchor) = menu_request(ui, &response, None) {
            self.open_menu(
                Dialog::GameMenu {
                    host: best.host,
                    game: GameTarget::Library {
                        app: best.app_id,
                        favourite: false,
                    },
                },
                anchor,
                key,
            );
        }
    }

    /// Leaves the current screen for the one it was opened from.
    pub(super) fn leave(&mut self) {
        let root = self.root();
        self.pop(root);
    }

    /// The least a cover in a grid is wide, at Home's card size, which Settings' Use small box art sets
    /// (Android's `checkbox_small_icon_mode`): what it is on a shelf. At the default size three stand side by
    /// side on a phone and seven on a TV.
    pub(super) fn grid_cover(&self, ctx: &egui::Context) -> f32 {
        if crate::theme::plugin::active().is_some()
            && let Some(look) = self.plugins.look.as_deref()
        {
            let size = self.home_view().size.scale();
            return stage::grid_cells(ctx, look, size).width.floor();
        }
        let shelf = home::cover_width(ctx);
        let least = match frame::Form::of(ctx) {
            frame::Form::Phone => 100.0,
            frame::Form::Tv => shelf - 2.0,
            frame::Form::Handheld | frame::Form::Desktop => shelf,
        };
        least * self.home_view().size.scale()
    }
}

/// Maps a [`console::LibraryFilter`] to its leading popover/trigger icon or store mark.
fn filter_leading(filter: &console::LibraryFilter) -> super::popover::PopoverLeading {
    use super::popover::PopoverLeading;
    use super::store_badges::StoreKind;
    match filter {
        console::LibraryFilter::All => PopoverLeading::Icon(Icon::Grid),
        console::LibraryFilter::Installed => PopoverLeading::Icon(Icon::Check),
        console::LibraryFilter::NotInstalled => PopoverLeading::Icon(Icon::Download),
        console::LibraryFilter::Store(key) => PopoverLeading::Store(StoreKind::from_key(Some(key))),
        console::LibraryFilter::Games => PopoverLeading::Icon(Icon::Gamepad),
        console::LibraryFilter::Other => PopoverLeading::Icon(Icon::App),
        console::LibraryFilter::Collection(_) | console::LibraryFilter::NoCollection => {
            PopoverLeading::Icon(Icon::Folder)
        }
        console::LibraryFilter::Unadded => PopoverLeading::Icon(Icon::Plus),
        console::LibraryFilter::Hidden => PopoverLeading::Icon(Icon::EyeOff),
    }
}

mod all_games;
mod availability;
mod helpers;
mod nothing;
mod pc;
mod play;
pub use play::{quit_question, replacement_text};

pub(super) use availability::has_list_access;
use helpers::count_chips;
#[cfg(test)]
pub(super) use helpers::plays_this_game;
pub use helpers::{
    asked_start, at_sentence_start, join_target, playing_elsewhere, policy_role, running_name,
};
pub(super) use helpers::{
    card_neighbour, entry_index_in, favourite_key, favourite_neighbour, head_refresh, host_clicked,
    is_running_entry, length_name, library_loading, loading_covers, pc_card_clicked,
    policy_control, resume_target, running_app_id, running_entry, running_target, shown_art,
    shown_cover_art, small_stream_offer, summary_sources,
};
pub(super) use pc::Named;
pub(super) use play::{PendingPlay, PlayState, game_action_clicked};
