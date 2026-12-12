//! PCs, Home and a PC's library: the pages that list PCs and games, a game's page, and what
//! selecting a PC or game does.

use super::chrome::{capsule_width, control_capsule, info_chip, info_chip_width};
use super::design_tokens as t;
use super::pcs::pc_line_of;
use super::dialogs::{approve_dialog, short_device_name};
use super::pcs::{action_button, action_width, PcAction};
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
/// The capsules at the right of a PC's page.
const ACTION_H: f32 = 48.0;
const ACTIONS_GAP: f32 = 14.0;
/// A PC's page with no list: the words' widest, and the room it holds under its header.
const BARE_WORDS_W: f32 = 520.0;
const BARE_FOOT: f32 = 120.0;
const BARE_LEAST: f32 = 200.0;
/// What a page's title keeps before the name of the running game gives way.
const MIN_TITLE_ROOM: f32 = 160.0;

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
    facts: std::sync::Arc<std::collections::HashMap<String, nightjar_policy::game_info::cache::Facts>>,
    genres: Vec<nightjar_policy::game_info::library::Choice<String>>,
    lengths: Vec<nightjar_policy::game_info::library::Choice<nightjar_policy::game_info::library::Length>>,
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
    facts: std::sync::Arc<std::collections::HashMap<String, nightjar_policy::game_info::cache::Facts>>,
    indices: Vec<usize>,
}

/// Remembers that every game in `library_gen` is already present in `facts_asked`.
struct AllGamesFactsAsked {
    library_gen: u64,
    facts_asked: std::sync::Arc<std::collections::HashSet<String>>,
}

fn cached_base_chips(ctx: &egui::Context, library: &console::Merged) -> std::sync::Arc<AllGamesBaseChips> {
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
    let fresh = std::sync::Arc::new(AllGamesBaseChips { library_gen: lib_gen, chips });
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
        chips.retain(|c| c.count > 0 || c.filter == console::LibraryFilter::All || c.filter == *active_filter);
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
    settings: &Settings,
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
        && hit.home_sort == settings.home_sort
        && hit.home_order == settings.home_order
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
    let sorted = console::filtered(pool, filter, console::Sort::shown(settings, entries), played);
    let has_facts_filter = genre.is_some() || length.is_some();
    let mut indices = Vec::with_capacity(sorted.len());
    for entry in sorted {
        let idx = entry_index_in(pool, entry);
        let meta = &pool_meta[idx];
        if !words.is_empty() && !meta.title_lower.contains(words) {
            continue;
        }
        if has_facts_filter && !nightjar_policy::game_info::library::shows(hosts.facts(&meta.facts_key), genre, length) {
            continue;
        }
        indices.push(idx);
    }
    let fresh = std::sync::Arc::new(AllGamesShown {
        library_gen: lib_gen,
        filter: filter.clone(),
        raw_query: raw_query.to_owned(),
        home_sort: settings.home_sort,
        home_order: settings.home_order,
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
    /// Under an empty library, the way to games: wake a paired PC that can be woken, else go to the
    /// PCs, else add one.
    pub(super) fn empty_library_way(&mut self, ui: &mut Ui, view: &View<'_>, commands: &mut Vec<Command>) {
        let asleep = view.hosts.list.iter().find(|h| h.paired() && h.reach == Reach::Offline && h.record.can_wake());
        ui.add_space(space::S);
        let (words, key) = match asleep {
            Some(host) => (trf("Wake {}", &[&host.display_name()]), "empty-library-wake"),
            None if !view.hosts.list.is_empty() => (en("Go to PCs").to_owned(), "empty-library-pcs"),
            None => (en("Add PC").to_owned(), "empty-library-add"),
        };
        // Alone, so a centred page (Home's empty stage) centres it and a column keeps it at its start.
        let r = quiet_button(ui, &words);
        self.focus_item(&r, key, true);
        if r.clicked() {
            match asleep {
                Some(host) => commands.push(Command::Wake(host.id)),
                None if !view.hosts.list.is_empty() => self.go(Screen::Hosts),
                None => self.add_host_dialog(),
            }
        }
    }

    pub(super) fn add_host_dialog(&mut self) {
        self.dialog = Dialog::AddHost {
            text: String::new(),
            error: None,
        };
        self.focus_dialog = true;
    }

    pub(super) fn apps(&mut self, ui: &mut Ui, view: &View<'_>, id: u64, commands: &mut Vec<Command>) {
        let Some(host) = view.hosts.get(id) else {
            self.go(Screen::Hosts);
            return;
        };
        let running = host.running_app();
        let (columns, width) = grid_up_to(ui.available_width(), self.cover_widest());
        ui.spacing_mut().item_spacing.y = GRID_ROW_GAP;
        match &host.apps {
            // Read again from an empty list: the same place, its button at work.
            Apps::NotLoaded | Apps::Loading if self.refreshing_empty == Some(id) => {
                self.bare_list(ui, id, tr("This PC lists no apps."), None, tr("Refresh"), true, false, commands);
            }
            Apps::NotLoaded | Apps::Loading => {
                // The covers' own places, so the list lands without a jump, under one word of what is
                // going on.
                loading_covers(ui, tr("Loading the library…"), LOADING_ROWS, false, self.cover_widest());
            }
            Apps::Failed(e) => {
                self.refreshing_empty = None;
                self.bare_list(ui, id, tr("The library could not be loaded."), Some(e), tr("Try again"), false, false, commands);
            }
            Apps::Loaded(apps) => {
                self.refreshing_empty = None;
                if apps.is_empty() {
                    // Nothing listed is nothing to start, so no tile: the way on is to read it again.
                    self.bare_list(ui, id, tr("This PC lists no apps."), None, tr("Refresh"), false, true, commands);
                    return;
                }
                // Hidden games stay out of the PC's list as off Home, unless asked for.
                let source = Source::of(host);
                let hides = |app: &nightjar_policy::http::App| console::is_hidden(&source, &app.uuid, app.id as u32, &self.hidden_games);
                let mut shown: Vec<_> = apps.iter().collect();
                let any_hidden = if self.hidden_games.is_empty() {
                    false
                } else if self.show_hidden_apps {
                    apps.iter().any(hides)
                } else {
                    shown.retain(|app| !hides(app));
                    shown.len() != apps.len()
                };
                // The sort chosen for Home orders this list too; by title A to Z it stays as the PC arranged it.
                let sources: Vec<Source> = view.hosts.list.iter().map(Source::of).collect();
                let library = self.library.get(&sources, &self.hidden_games);
                let shown = console::pc_list(shown, id, library.shown().iter().chain(library.hidden()), console::Sort::of(&self.settings));
                // The running game lights the page from its cover, on screen or not (`page_backdrop`).
                if let Some(app) = running_app_id(host) {
                    request_cover_unseen(ui, view, id, app as u32, commands);
                }
                let total_rows = shown.len().div_ceil(columns);
                let mut pinned = Vec::with_capacity(3);
                if self.focus_screen {
                    let target = running
                        .and_then(|r| shown.iter().position(|app| app.matches_running_app(r, None)))
                        .unwrap_or(0);
                    push_pinned_row(&mut pinned, (!shown.is_empty()).then_some(target / columns));
                }
                for wanted in [&self.restore_key, &self.focused_key].into_iter().flatten() {
                    if let Some(raw) = wanted.strip_prefix("app:")
                        && let Ok(app_id) = raw.parse::<i32>()
                        && let Some(pos) = shown.iter().position(|app| app.id == app_id)
                    {
                        push_pinned_row(&mut pinned, Some(pos / columns));
                    }
                }
                draw_culled_rows(ui, total_rows, cover_height(width), &pinned, |ui, row| {
                    let start = row * columns;
                    let chunk = &shown[start..(start + columns).min(shown.len())];
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = POSTER_GAP;
                        for (i, app) in chunk.iter().enumerate() {
                            let is_running = running.is_some_and(|r| app.matches_running_app(r, None));
                            let art = shown_art(view, id, app.id as u32);
                            let response = bare_poster(ui, Id::unique(("cover-in", id, app.id)), &app.name, art, if is_running { Badge::Running } else { Badge::None }, width);
                            request_cover(ui, view, id, app.id as u32, &response, commands);
                            let first = if running.is_some() { is_running } else { row == 0 && i == 0 };
                            let key = format!("app:{}", app.id);
                            self.focus_card(&response, &key, &key, first);
                            let dots = cover_dots(ui, &response, response.rect, if is_running { Badge::Running } else { Badge::None });
                            if response.clicked()
                                && let Some(ask) = self.start_app(host, app, commands) {
                                    self.ask(ask);
                                }
                            if let Some(anchor) = menu_request(ui, &response, dots.as_ref()) {
                                self.open_menu(Dialog::GameMenu { host: id, game: GameTarget::Classic { app: app.id } }, anchor, key);
                            }
                        }
                    });
                });
                // A focused-but-unloaded first poster still gets focus next frame.
                if self.focus_screen && running.is_some() {
                    self.focus_screen = false;
                }
                if any_hidden {
                    let r = quiet_button(ui, if self.show_hidden_apps { tr("Hide hidden games") } else { tr("Show hidden games") });
                    self.focus_item(&r, "show-hidden", shown.is_empty());
                    if r.clicked() {
                        self.show_hidden_apps = !self.show_hidden_apps;
                    }
                }
            }
        }
    }

    /// A PC's page with no list to show: one line (and what went wrong) and the action that reads the
    /// list again, in the middle of the room the covers would have had. A press holds the page as it
    /// is, its action at work, until the answer; only an empty list's (`empty`) stays that page.
    #[allow(clippy::too_many_arguments)]
    fn bare_list(&mut self, ui: &mut Ui, id: u64, line: &str, error: Option<&str>, action: &str, working: bool, empty: bool, commands: &mut Vec<Command>) {
        const GAP: f32 = 20.0;
        let top = ui.cursor().top();
        let room = (ui.ctx().content_rect().bottom() - top - BARE_FOOT).max(BARE_LEAST);
        let width = ui.available_width();
        let (area, _) = ui.allocate_exact_size(vec2(width, room), Sense::hover());
        let head = ui.painter().layout(line.to_owned(), semibold(t::TYPE_SECTION_SIZE), *ON_SURFACE, width.min(BARE_WORDS_W));
        let cause = error.map(|e| ui.painter().layout(e.to_owned(), regular(t::TYPE_BODY_SIZE), *ERROR, width.min(BARE_WORDS_W)));
        let words_h = head.size().y + cause.as_ref().map_or(0.0, |c| c.size().y + 6.0);
        let mut y = area.center().y - (words_h + GAP + ACTION_H) / 2.0;
        ui.painter().galley(pos2(area.center().x - head.size().x / 2.0, y), head.clone(), *ON_SURFACE);
        y += head.size().y;
        if let Some(cause) = cause {
            y += 6.0;
            ui.painter().galley(pos2(area.center().x - cause.size().x / 2.0, y), cause.clone(), *ERROR);
            y += cause.size().y;
        }
        y += GAP;
        let w = capsule_width(ui, action);
        let rect = Rect::from_min_size(pos2(area.center().x - w / 2.0, y), vec2(w, ACTION_H));
        let r = control_capsule(ui, rect, Id::unique(("bare-list", id)), Icon::Refresh, action, action, !working);
        if working {
            let spin = Rect::from_min_size(pos2(rect.left() + 20.0, rect.center().y - 9.5), Vec2::splat(19.0));
            ui.scope_builder(UiBuilder::new().max_rect(spin), |ui| spinner(ui, 9.0));
        }
        self.focus_item(&r, "bare-list", true);
        if r.clicked() {
            self.refreshing_empty = empty.then_some(id);
            commands.push(Command::Refresh(id));
        }
    }

    /// The right of a PC's page: what a running game offers, then the list's round View and Refresh,
    /// which come and go together so neither moves while the list is read again. Returns how wide
    /// they are.
    pub(super) fn apps_head(&mut self, ui: &mut Ui, host: &Host, commands: &mut Vec<Command>) -> f32 {
        let refresh = head_refresh(host, self.refreshing_empty);
        let sortable = refresh.is_some();
        let kept = refresh.map_or(0.0, |_| ACTION_H) + if sortable { ACTION_H + ACTIONS_GAP } else { 0.0 };
        let running = self.running_actions(ui, host, kept + ACTIONS_GAP, commands);
        let Some(working) = refresh else { return running };
        let slot = ui.available_rect_before_wrap();
        let top = ui.min_rect().center().y - ACTION_H / 2.0;
        if sortable {
            let rect = Rect::from_min_size(pos2(slot.right() - 2.0 * ACTION_H - ACTIONS_GAP, top), Vec2::splat(ACTION_H));
            let r = round_button(ui, rect, Icon::Sliders, tr("View"));
            self.focus_item(&r, "apps-view", false);
            if r.clicked() {
                self.open_menu(Dialog::ListView { host: Some(host.id) }, Anchor::Below(r.rect), "apps-view".into());
            }
        }
        let rect = Rect::from_min_size(pos2(slot.right() - ACTION_H, top), Vec2::splat(ACTION_H));
        let r = round_button_working(ui, rect, Icon::Refresh, tr("Refresh"), working);
        self.focus_item(&r, "apps-refresh", false);
        if r.clicked() && !working {
            commands.push(Command::Refresh(host.id));
        }
        running + kept + if running > 0.0 { ACTIONS_GAP } else { 0.0 }
    }

    /// The right of the All games page: crisp single-row dropdown triggers (`All platforms ▾`,
    /// optional `Genre ▾` / `Length ▾` when IGDB facts are present, `Sort ▾`) + compact `View`.
    pub(super) fn all_games_head(&mut self, ui: &mut Ui, view: &View<'_>) -> f32 {
        let slot = ui.available_rect_before_wrap();
        let center_y = ui.min_rect().center().y;
        let view_sz = 38.0;
        let top = center_y - view_sz / 2.0;
        let mut right = slot.right();

        let view_rect = Rect::from_min_size(pos2(right - view_sz, top), Vec2::splat(view_sz));
        let r = round_button(ui, view_rect, Icon::Sliders, tr("View"));
        self.focus_item(&r, "all-games-view", false);
        if r.clicked() {
            self.library_popover = None;
            self.open_menu(
                Dialog::ListView { host: None },
                Anchor::Below(r.rect),
                "all-games-view".into(),
            );
        }
        right = view_rect.left() - 10.0;

        if self.search_open {
            ui.ctx().data_mut(|d| {
                d.remove::<Rect>(Id::unique("all-games-platform-anchor"));
                d.remove::<Rect>(Id::unique("all-games-sort-anchor"));
                d.remove::<Rect>(Id::unique("all-games-genre-anchor"));
                d.remove::<Rect>(Id::unique("all-games-length-anchor"));
            });
            return view_sz;
        }

        let sources: Vec<Source> = view.hosts.list.iter().map(Source::of).collect();
        let library = self.library.get(&sources, &self.hidden_games);
        let entries = library.shown();
        let base_chips = cached_base_chips(ui.ctx(), &library);
        let counted = cached_counted_chips(
            ui.ctx(),
            &library,
            &base_chips.chips,
            &self.library_query,
            &self.library_filter,
        );
        let facts_chips = cached_facts_chips(ui.ctx(), &library, view.hosts);
        let active_chip = counted.chips.iter().find(|c| c.filter == self.library_filter);
        let chip_name = |chip: &console::FilterChip| -> String {
            match &chip.filter {
                console::LibraryFilter::All => tr("All platforms").to_owned(),
                console::LibraryFilter::Installed => tr("Installed").to_owned(),
                console::LibraryFilter::NotInstalled => tr("Not installed").to_owned(),
                console::LibraryFilter::Store(key) => chip
                    .store_name
                    .clone()
                    .unwrap_or_else(|| console::store_name(key, "")),
                console::LibraryFilter::Games => tr("Games").to_owned(),
                console::LibraryFilter::Other => tr("Other apps").to_owned(),
                console::LibraryFilter::Collection(name) => {
                    chip.store_name.clone().unwrap_or_else(|| name.clone())
                }
                console::LibraryFilter::NoCollection => tr("No collection").to_owned(),
                console::LibraryFilter::Unadded => tr("Not added").to_owned(),
                console::LibraryFilter::Hidden => tr("Hidden").to_owned(),
            }
        };
        let platform_label = active_chip
            .map(chip_name)
            .unwrap_or_else(|| tr("All platforms").to_owned());
        let platform_leading = filter_leading(&self.library_filter);
        let effective_sort = console::Sort::shown(&self.settings, entries);
        let sort_label = trf("Sort: {}", &[&tr(effective_sort.by.label())]);

        let trigger_y = center_y - 19.0;
        let sort_id = Id::unique("all-games-sort-popover");
        let length_id = Id::unique(("all-games", "length"));
        let genre_id = Id::unique(("all-games", "genre"));
        let platform_id = Id::unique("all-games-platform-popover");
        let sort_open = self.library_popover == Some(LibraryPopover::Sort);
        let length_open = self.library_popover == Some(LibraryPopover::Length);
        let genre_open = self.library_popover == Some(LibraryPopover::Genre);
        let plat_open = self.library_popover == Some(LibraryPopover::Platform);
        let plat_active = self.library_filter != console::LibraryFilter::All;

        // Place right-to-left: Sort, optional Length, optional Genre, Platform.
        let sort_w = super::popover::trigger_width(ui, super::popover::PopoverLeading::None, &sort_label);
        let sort_slot = Rect::from_min_size(pos2(right - sort_w, trigger_y), vec2(sort_w, 38.0));
        let sort_resp = ui
            .scope_builder(UiBuilder::new().max_rect(sort_slot), |ui| {
                super::popover::trigger(
                    ui,
                    sort_id,
                    super::popover::PopoverLeading::None,
                    &sort_label,
                    sort_open,
                    false,
                )
            })
            .inner;
        self.focus_item(&sort_resp, "sort-popover", false);
        if sort_resp.clicked() {
            self.library_popover = (!sort_open).then_some(LibraryPopover::Sort);
            super::popover::reset_focus_state(ui.ctx(), sort_id);
        }
        ui.ctx()
            .data_mut(|d| d.insert_temp(Id::unique("all-games-sort-anchor"), sort_resp.rect));
        right = sort_slot.left() - 10.0;

        if !facts_chips.lengths.is_empty() {
            let label = self
                .length_filter
                .map_or_else(|| tr("Length").to_owned(), |l| tr(length_name(l)).to_owned());
            let w = super::popover::trigger_width(ui, super::popover::PopoverLeading::None, &label);
            let slot_r = Rect::from_min_size(pos2(right - w, trigger_y), vec2(w, 38.0));
            let resp = ui
                .scope_builder(UiBuilder::new().max_rect(slot_r), |ui| {
                    super::popover::trigger(
                        ui,
                        length_id,
                        super::popover::PopoverLeading::None,
                        &label,
                        length_open,
                        self.length_filter.is_some(),
                    )
                })
                .inner;
            self.focus_item(&resp, "length", false);
            if resp.clicked() {
                self.library_popover = (!length_open).then_some(LibraryPopover::Length);
                super::popover::reset_focus_state(ui.ctx(), length_id);
            }
            ui.ctx()
                .data_mut(|d| d.insert_temp(Id::unique("all-games-length-anchor"), resp.rect));
            right = slot_r.left() - 10.0;
        } else {
            ui.ctx()
                .data_mut(|d| d.remove::<Rect>(Id::unique("all-games-length-anchor")));
        }

        if !facts_chips.genres.is_empty() {
            let label = self
                .genre_filter
                .clone()
                .unwrap_or_else(|| tr("Genre").to_owned());
            let w = super::popover::trigger_width(ui, super::popover::PopoverLeading::None, &label);
            let slot_r = Rect::from_min_size(pos2(right - w, trigger_y), vec2(w, 38.0));
            let resp = ui
                .scope_builder(UiBuilder::new().max_rect(slot_r), |ui| {
                    super::popover::trigger(
                        ui,
                        genre_id,
                        super::popover::PopoverLeading::None,
                        &label,
                        genre_open,
                        self.genre_filter.is_some(),
                    )
                })
                .inner;
            self.focus_item(&resp, "genre", false);
            if resp.clicked() {
                self.library_popover = (!genre_open).then_some(LibraryPopover::Genre);
                super::popover::reset_focus_state(ui.ctx(), genre_id);
            }
            ui.ctx()
                .data_mut(|d| d.insert_temp(Id::unique("all-games-genre-anchor"), resp.rect));
            right = slot_r.left() - 10.0;
        } else {
            ui.ctx()
                .data_mut(|d| d.remove::<Rect>(Id::unique("all-games-genre-anchor")));
        }

        let plat_w = super::popover::trigger_width(ui, platform_leading, &platform_label);
        let plat_slot = Rect::from_min_size(pos2(right - plat_w, trigger_y), vec2(plat_w, 38.0));
        let plat_resp = ui
            .scope_builder(UiBuilder::new().max_rect(plat_slot), |ui| {
                super::popover::trigger(
                    ui,
                    platform_id,
                    platform_leading,
                    &platform_label,
                    plat_open,
                    plat_active,
                )
            })
            .inner;
        self.focus_item(&plat_resp, "platform-popover", false);
        if plat_resp.clicked() {
            self.library_popover = (!plat_open).then_some(LibraryPopover::Platform);
            super::popover::reset_focus_state(ui.ctx(), platform_id);
        }
        ui.ctx()
            .data_mut(|d| d.insert_temp(Id::unique("all-games-platform-anchor"), plat_resp.rect));

        slot.right() - plat_slot.left()
    }

    /// What a running game offers at the right of its PC's page, `kept` from its edge: its name, Resume
    /// and Quit game. They hang on the row's centre, so the row keeps its height whether something runs
    /// or not. Returns how wide they are.
    fn running_actions(&mut self, ui: &mut Ui, host: &Host, kept: f32, commands: &mut Vec<Command>) -> f32 {
        if host.running_app().is_none() {
            return 0.0;
        }
        let mut slot = ui.available_rect_before_wrap();
        slot.max.x -= kept;
        let row = ui.min_rect();
        let mid = row.center().y;
        let name = at_sentence_start(&running_name(host));
        let quit_words = tr("Quit game");
        let quit_w = capsule_width(ui, quit_words);
        let resume = resume_target(host).map(|app| (app, action_width(ui, PcAction::Resume(app), f32::MAX)));
        let mut wide = quit_w + resume.map_or(0.0, |(_, w)| w + ACTIONS_GAP);
        let chip_w = info_chip_width(ui, Some(9.0), &name);
        // The title of the page comes first: a narrow window drops the chip, the dot on the cover and
        // Resume still say it.
        let chip = slot.right() - row.left() - chrome::BACK_SIZE - wide - chip_w - ACTIONS_GAP >= MIN_TITLE_ROOM;
        if chip {
            wide += chip_w + ACTIONS_GAP;
        }
        let mut x = slot.right() - wide;
        if chip {
            info_chip(ui, x, mid, Some(*OK), &name);
            x += chip_w + ACTIONS_GAP;
        }
        if let Some((app, w)) = resume {
            let rect = Rect::from_min_size(pos2(x, mid - ACTION_H / 2.0), vec2(w, ACTION_H));
            let said = trf("Resume {}", &[&name]);
            let r = action_button(ui, rect, Id::unique(("apps-resume", host.id)), PcAction::Resume(app), &said);
            self.focus_item(&r, "apps-resume", false);
            if r.clicked() {
                commands.push(PcAction::Resume(app).command(host.id));
            }
            x += w + ACTIONS_GAP;
        }
        let rect = Rect::from_min_size(pos2(x, mid - ACTION_H / 2.0), vec2(quit_w, ACTION_H));
        let r = control_capsule(ui, rect, Id::unique(("apps-quit", host.id)), Icon::Power, quit_words, quit_words, true);
        self.focus_item(&r, "apps-quit", false);
        if r.clicked() {
            self.dialog = Dialog::ConfirmQuit { host: host.id, start: None, running: running_name(host), resume: None, named: host.running_app() };
            self.focus_dialog = true;
        }
        wide
    }

    /// "TV wants to pair" while a PC this device may approve for has a device waiting.
    pub(super) fn pairing_banner(&mut self, ui: &mut Ui, view: &View<'_>) {
        let mut waiting = view.hosts.list.iter().flat_map(|h| h.waiting_to_pair().iter().map(move |r| (h, r)));
        let Some((host, request)) = waiting.next() else {
            return;
        };
        let more = waiting.count();
        let words = if more == 0 {
            trf("{} wants to pair", &[&short_device_name(&request.name)])
        } else {
            trf("{} devices want to pair", &[&(more + 1)])
        };
        let banner = button(ui, Some(Icon::Key), &words, Tone::Raised, Size::CONTROL);
        self.focus_item(&banner, "pairing-banner", false);
        if banner.clicked() {
            self.dialog = if more == 0 { approve_dialog(host, request) } else { Dialog::PairRequests { only: None } };
            self.focus_dialog = true;
        }
        ui.add_space(space::S);
    }

    /// Every game of every PC under its filter chips: All, Installed, each store, Other apps.
    pub(super) fn all_games(&mut self, ui: &mut Ui, view: &View<'_>, commands: &mut Vec<Command>) {
        let sources: Vec<Source> = view.hosts.list.iter().map(Source::of).collect();
        let library = self.library.get(&sources, &self.hidden_games);
        let (entries, hidden) = (library.shown(), library.hidden());
        let base_chips = cached_base_chips(ui.ctx(), &library);
        // A filter whose games went away falls back to all of them (with only hidden ones left, to those).
        if !base_chips.chips.iter().any(|c| c.filter == self.library_filter) {
            self.library_filter = base_chips.chips.first().map_or(console::LibraryFilter::All, |c| c.filter.clone());
        }
        // A chip exists only for games it shows: with none, the library itself is empty, or not
        // read yet.
        if base_chips.chips.is_empty() {
            if library_loading(view) {
                ui.add_space(space::L);
                loading_covers(ui, tr("Loading the games…"), LOADING_ROWS, true, self.cover_widest());
                return;
            }
            ui.label(RichText::new(tr("No games to show yet. They appear here once a PC that shares its game library is online.")).color(ON_SURFACE_VARIANT));
            self.empty_library_way(ui, view, commands);
            return;
        }
        // While words narrow them each chip counts what it would show, and one that would show
        // nothing goes; All stays, and so does the chip chosen.
        let counted = cached_counted_chips(
            ui.ctx(),
            &library,
            &base_chips.chips,
            &self.library_query,
            &self.library_filter,
        );
        let chips = &counted.chips;
        let words = counted.words.as_str();
        // IGDB's facts, with the player's keys: asked for once per game; the Genre and Length
        // chips come once some game has them.
        if view.hosts.facts_offered() {
            let asked_id = Id::unique("all-games-facts-asked");
            let already_asked = ui.ctx().data(|d| {
                d.get_temp::<std::sync::Arc<AllGamesFactsAsked>>(asked_id).is_some_and(|hit| {
                    hit.library_gen == library.generation()
                        && std::sync::Arc::ptr_eq(&hit.facts_asked, &view.hosts.facts_asked)
                })
            });
            if !already_asked {
                let wanted: Vec<_> = entries
                    .iter()
                    .zip(library.shown_meta())
                    .chain(hidden.iter().zip(library.hidden_meta()))
                    .filter(|(_, meta)| !view.hosts.facts_asked(&meta.facts_key))
                    .map(|(entry, meta)| nightjar_policy::game_info::job::Game {
                        name: entry.title.clone(),
                        steam: meta.steam_id,
                    })
                    .collect();
                if wanted.is_empty() {
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(
                            asked_id,
                            std::sync::Arc::new(AllGamesFactsAsked {
                                library_gen: library.generation(),
                                facts_asked: std::sync::Arc::clone(&view.hosts.facts_asked),
                            }),
                        );
                    });
                } else {
                    commands.push(Command::WantFacts(wanted));
                }
            }
        }
        let facts_chips = cached_facts_chips(ui.ctx(), &library, view.hosts);
        let genres = &facts_chips.genres;
        let lengths = &facts_chips.lengths;
        // A choice whose games went away is dropped.
        if self.genre_filter.as_ref().is_some_and(|g| !genres.iter().any(|c| c.value.eq_ignore_ascii_case(g))) {
            self.genre_filter = None;
        }
        if self.length_filter.is_some_and(|l| !lengths.iter().any(|c| c.value == l)) {
            self.length_filter = None;
        }
        let shown_cache = cached_all_games_shown(
            ui.ctx(),
            &library,
            &sources,
            view.hosts,
            &self.settings,
            &self.recents,
            &self.library_filter,
            &self.library_query,
            words,
            self.genre_filter.as_deref(),
            self.length_filter,
        );
        let pool = if self.library_filter == console::LibraryFilter::Hidden { hidden } else { entries };
        let shown = &shown_cache.indices;
        if self.search_open {
            let blocked = !ui.is_enabled();
            let count = if shown.len() == 1 {
                tr("1 game").to_owned()
            } else {
                trf("{} games", &[&shown.len()])
            };
            let labels = super::search::StageLabels {
                title: tr("Search"),
                count,
                hint: tr("Search your library…"),
            };
            let outcome = super::search::stage_bar(
                ui,
                &mut self.library_query,
                &mut self.search_focus,
                &labels,
                self.input_source,
                self.settings.swap_face_buttons,
                blocked,
            );
            if outcome.close_clicked {
                self.escape_library_search();
                return;
            }
            if outcome.close_empty_enter {
                self.close_search();
                return;
            }
            if outcome.step_to_results {
                self.focus_screen = true;
            }
            // The search's on-screen keys for a controller when no OS keyboard exists sit cleanly
            // beneath the magnified search capsule.
            if self.wants_text_pad() {
                let first = text_pad(ui, &mut self.library_query, None);
                self.focus_item(&first, "search-pad", true);
                ui.add_space(space::M);
            }
        }
        let chip_label = |chip: &console::FilterChip| -> String {
            match &chip.filter {
                console::LibraryFilter::All => tr("All").to_owned(),
                console::LibraryFilter::Installed => tr("Installed").to_owned(),
                console::LibraryFilter::NotInstalled => tr("Not installed").to_owned(),
                console::LibraryFilter::Store(key) => chip
                    .store_name
                    .clone()
                    .unwrap_or_else(|| console::store_name(key, "")),
                console::LibraryFilter::Games => tr("Games").to_owned(),
                console::LibraryFilter::Other => tr("Other apps").to_owned(),
                console::LibraryFilter::Collection(name) => {
                    chip.store_name.clone().unwrap_or_else(|| name.clone())
                }
                console::LibraryFilter::NoCollection => tr("No collection").to_owned(),
                console::LibraryFilter::Unadded => tr("Not added").to_owned(),
                console::LibraryFilter::Hidden => tr("Hidden").to_owned(),
            }
        };

        // Track popover menu anchors to paint crisp inverted popovers cleanly over the cover grid.
        let platform_anchor: Option<Rect> = ui.ctx().data(|d| d.get_temp(Id::unique("all-games-platform-anchor")));
        let sort_anchor: Option<Rect> = ui.ctx().data(|d| d.get_temp(Id::unique("all-games-sort-anchor")));
        let mut genre_anchor: Option<Rect> = ui.ctx().data(|d| d.get_temp(Id::unique("all-games-genre-anchor")));
        let mut length_anchor: Option<Rect> = ui.ctx().data(|d| d.get_temp(Id::unique("all-games-length-anchor")));
        let platform_id = Id::unique("all-games-platform-popover");
        let sort_id = Id::unique("all-games-sort-popover");
        let genre_id = Id::unique(("all-games", "genre"));
        let length_id = Id::unique(("all-games", "length"));

        let effective_sort = console::Sort::shown(&self.settings, entries);

        // On Search stage, show one crisp horizontal row of frosted quick-filter pills directly
        // beneath the magnified search capsule (omitting redundant Not installed / Games clutter
        // unless selected so Genre and Length sit cleanly on the same line without orphan wrapping).
        // On All games (not searching), the header dropdown triggers replace the redundant chip strip.
        if self.search_open {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);

                for chip in chips {
                    if chip.filter != self.library_filter
                        && matches!(
                            chip.filter,
                            console::LibraryFilter::NotInstalled | console::LibraryFilter::Games
                        )
                    {
                        continue;
                    }
                    let name = chip_label(chip);
                    let selected = chip.filter == self.library_filter;
                    let key = chip.filter.key();
                    let tone = if selected { Tone::Selected } else { Tone::Chip };
                    let icon = if chip.filter == console::LibraryFilter::All {
                        None
                    } else if selected {
                        Some(Icon::Check)
                    } else {
                        Some(Icon::Plus)
                    };
                    let r = button_with(
                        ui,
                        Some(Id::unique(("all-games", &key))),
                        icon,
                        &name,
                        Some(chip.count),
                        tone,
                        Size::CHIP,
                    );
                    r.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::Button,
                            true,
                            selected,
                            format!("{name}, {}", chip.count),
                        )
                    });
                    self.focus_item(&r, &key, false);
                    if r.clicked() {
                        self.library_filter = if selected && chip.filter != console::LibraryFilter::All {
                            console::LibraryFilter::All
                        } else {
                            chip.filter.clone()
                        };
                        self.library_popover = None;
                    }
                }
                if !genres.is_empty() {
                    let name = self.genre_filter.clone().unwrap_or_else(|| tr("Genre").to_owned());
                    let genre_open = self.library_popover == Some(LibraryPopover::Genre);
                    let r = super::popover::trigger(
                        ui,
                        genre_id,
                        super::popover::PopoverLeading::None,
                        &name,
                        genre_open,
                        self.genre_filter.is_some(),
                    );
                    self.focus_item(&r, "genre", false);
                    if r.clicked() {
                        self.library_popover = (!genre_open).then_some(LibraryPopover::Genre);
                        super::popover::reset_focus_state(ui.ctx(), genre_id);
                    }
                    genre_anchor = Some(r.rect);
                }
                if !lengths.is_empty() {
                    let name = self.length_filter.map_or_else(|| tr("Length").to_owned(), |l| tr(length_name(l)).to_owned());
                    let length_open = self.library_popover == Some(LibraryPopover::Length);
                    let r = super::popover::trigger(
                        ui,
                        length_id,
                        super::popover::PopoverLeading::None,
                        &name,
                        length_open,
                        self.length_filter.is_some(),
                    );
                    self.focus_item(&r, "length", false);
                    if r.clicked() {
                        self.library_popover = (!length_open).then_some(LibraryPopover::Length);
                        super::popover::reset_focus_state(ui.ctx(), length_id);
                    }
                    length_anchor = Some(r.rect);
                }
            });
            ui.add_space(space::M);
        }

        // Render active inverted crisp-white popover above the grid.
        if let Some(open_kind) = self.library_popover {
            let mut is_open = true;
            match open_kind {
                LibraryPopover::Platform => {
                    if let Some(anchor) = platform_anchor {
                        let items: Vec<super::popover::PopoverItem> = chips
                            .iter()
                            .map(|chip| {
                                let label = if chip.filter == console::LibraryFilter::All {
                                    tr("All platforms").to_owned()
                                } else {
                                    chip_label(chip)
                                };
                                super::popover::PopoverItem {
                                    id: chip.filter.key(),
                                    label,
                                    count: Some(chip.count),
                                    selected: chip.filter == self.library_filter,
                                    leading: filter_leading(&chip.filter),
                                }
                            })
                            .collect();
                        if let Some(idx) = super::popover::menu(ui.ctx(), platform_id, anchor, &items, &mut is_open)
                            && let Some(picked) = chips.get(idx)
                        {
                            self.library_filter = picked.filter.clone();
                        }
                    } else {
                        is_open = false;
                    }
                }
                LibraryPopover::Sort => {
                    if let Some(anchor) = sort_anchor {
                        let sorts = console::offered_sorts(entries);
                        let mut items: Vec<super::popover::PopoverItem> = sorts
                            .iter()
                            .map(|&sort| super::popover::PopoverItem {
                                id: format!("sort-{}", sort.label()),
                                label: tr(sort.label()).to_owned(),
                                count: None,
                                selected: effective_sort.by == sort,
                                leading: super::popover::PopoverLeading::Icon(Icon::Sliders),
                            })
                            .collect();
                        let next_order = if effective_sort.order == HomeOrder::Ascending {
                            HomeOrder::Descending
                        } else {
                            HomeOrder::Ascending
                        };
                        items.push(super::popover::PopoverItem {
                            id: "sort-order".into(),
                            label: trf("Order: {}", &[&tr(effective_sort.order.label())]),
                            count: None,
                            selected: false,
                            leading: super::popover::PopoverLeading::Icon(if effective_sort.order == HomeOrder::Ascending {
                                Icon::Up
                            } else {
                                Icon::Down
                            }),
                        });
                        if let Some(idx) = super::popover::menu(ui.ctx(), sort_id, anchor, &items, &mut is_open) {
                            if let Some(&picked_sort) = sorts.get(idx) {
                                self.settings.home_sort = picked_sort;
                            } else {
                                self.settings.home_sort = effective_sort.by;
                                self.settings.home_order = next_order;
                            }
                            commands.push(Command::SaveSettings);
                        }
                    } else {
                        is_open = false;
                    }
                }
                LibraryPopover::Genre => {
                    if let Some(anchor) = genre_anchor {
                        let mut items = vec![super::popover::PopoverItem {
                            id: "any-genre".into(),
                            label: tr("Any genre").to_owned(),
                            count: None,
                            selected: self.genre_filter.is_none(),
                            leading: super::popover::PopoverLeading::None,
                        }];
                        for choice in genres {
                            items.push(super::popover::PopoverItem {
                                id: choice.value.clone(),
                                label: choice.value.clone(),
                                count: Some(choice.count),
                                selected: self
                                    .genre_filter
                                    .as_ref()
                                    .is_some_and(|g| g.eq_ignore_ascii_case(&choice.value)),
                                leading: super::popover::PopoverLeading::None,
                            });
                        }
                        if let Some(idx) = super::popover::menu(ui.ctx(), genre_id, anchor, &items, &mut is_open) {
                            self.genre_filter = if idx == 0 {
                                None
                            } else {
                                genres.get(idx - 1).map(|c| c.value.clone())
                            };
                        }
                    } else {
                        is_open = false;
                    }
                }
                LibraryPopover::Length => {
                    if let Some(anchor) = length_anchor {
                        let mut items = vec![super::popover::PopoverItem {
                            id: "any-length".into(),
                            label: tr("Any length").to_owned(),
                            count: None,
                            selected: self.length_filter.is_none(),
                            leading: super::popover::PopoverLeading::None,
                        }];
                        for choice in lengths {
                            items.push(super::popover::PopoverItem {
                                id: length_name(choice.value).to_owned(),
                                label: tr(length_name(choice.value)).to_owned(),
                                count: Some(choice.count),
                                selected: self.length_filter == Some(choice.value),
                                leading: super::popover::PopoverLeading::None,
                            });
                        }
                        if let Some(idx) = super::popover::menu(ui.ctx(), length_id, anchor, &items, &mut is_open) {
                            self.length_filter = if idx == 0 {
                                None
                            } else {
                                lengths.get(idx - 1).map(|c| c.value)
                            };
                        }
                    } else {
                        is_open = false;
                    }
                }
            }
            if !is_open {
                self.library_popover = None;
            }
        }
        // The room a raised cover's ring needs at the top of the scroll comes out of the gap.
        ui.add_space(space::L - LIFT);
        // Installed is offered while anything is not, so with nothing installed it holds no game.
        if shown.is_empty() {
            ui.add_space(LIFT);
            ui.label(RichText::new(tr("No games match this filter.")).color(ON_SURFACE_VARIANT));
            return;
        }
        let (columns, width) = grid_up_to(ui.available_width(), self.cover_widest());
        // A focused cover rises from its foot with its ring around it: the first line keeps that
        // clear of the chips, with a gap.
        ui.add_space(ring_clearance(width).max(LIFT));
        ui.spacing_mut().item_spacing.y = GRID_ROW_GAP;
        let total_rows = shown.len().div_ceil(columns);
        let mut pinned = Vec::with_capacity(3);
        if self.focus_screen && self.restore_key.is_none() {
            push_pinned_row(&mut pinned, Some(0));
        }
        for wanted in [&self.restore_key, &self.focused_key].into_iter().flatten() {
            if let Some(game_key) = wanted.strip_prefix("game:")
                && let Some(pos) = shown.iter().position(|&idx| pool[idx].key == game_key)
            {
                push_pinned_row(&mut pinned, Some(pos / columns));
            }
        }
        let mut first = true;
        draw_culled_rows(ui, total_rows, cover_height(width), &pinned, |ui, row_idx| {
            let start = row_idx * columns;
            let line = &shown[start..(start + columns).min(shown.len())];
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = POSTER_GAP;
                for (col_idx, &entry_idx) in line.iter().enumerate() {
                    let is_first = row_idx == 0 && col_idx == 0 && std::mem::take(&mut first);
                    self.library_cover(ui, view, None, &pool[entry_idx], width, is_first, commands);
                }
            });
        });
        ui.add_space(space::L);
    }

    /// A game of the merged library as a line of the List layout; it opens and offers as its cover does.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn library_line(&mut self, ui: &mut Ui, view: &View<'_>, row: &str, entry: &console::Entry, line: &str, width: f32, first: bool, commands: &mut Vec<Command>) {
        let cover = entry.cover();
        let art = cover.and_then(|c| shown_art(view, c.host, c.app_id));
        let badge = if entry.running() {
            Badge::Running
        } else if !entry.installed() {
            Badge::NotInstalled
        } else {
            Badge::None
        };
        let cover_id = cover.map_or_else(|| Id::unique(("cover-in", &entry.key)), |c| Id::unique(("cover-in", c.host, c.app_id)));
        let response = list_row(ui, cover_id, &entry.title, line, art, badge, width);
        if let Some(c) = cover {
            request_cover(ui, view, c.host, c.app_id, &response, commands);
        }
        let key = format!("{row}:game:{}", entry.key);
        self.focus_card(&response, &key, &entry.key, first);
        let best = entry.best();
        if response.clicked() {
            self.open(Screen::Game { host: best.host, app: best.app_id });
        }
        if let Some(anchor) = menu_request(ui, &response, None) {
            self.open_menu(Dialog::GameMenu { host: best.host, game: GameTarget::Library { app: best.app_id, favourite: false } }, anchor, key);
        }
    }

    /// A game of the merged library as a cover: selecting it opens its page, its menu offers the rest.
    /// On Home a game can show in several rows: `row` tells its cards apart for focus.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn library_cover(&mut self, ui: &mut Ui, view: &View<'_>, row: Option<&str>, entry: &console::Entry, width: f32, first: bool, commands: &mut Vec<Command>) {
        let cover = entry.cover();
        let art = cover.and_then(|c| shown_art(view, c.host, c.app_id));
        let badge = if entry.running() {
            Badge::Running
        } else if !entry.installed() {
            Badge::NotInstalled
        } else {
            Badge::None
        };
        // Named under the cover, on Home's shelves and in the grid of all games alike.
        let cover_id = cover.map_or_else(|| Id::unique(("cover-in", &entry.key)), |c| Id::unique(("cover-in", c.host, c.app_id)));
        let response = poster_with_store(ui, cover_id, &entry.title, art, badge, entry.best().store.as_deref(), width);
        if let Some(c) = cover {
            request_cover(ui, view, c.host, c.app_id, &response, commands);
        }
        let key = match row {
            Some(row) => format!("{row}:game:{}", entry.key),
            None => format!("game:{}", entry.key),
        };
        self.focus_card(&response, &key, &entry.key, first);
        let image = Rect::from_min_size(response.rect.min, vec2(width, cover_height(width)));
        let dots = cover_dots(ui, &response, image, badge);
        let best = entry.best();
        if response.clicked() {
            self.open(Screen::Game { host: best.host, app: best.app_id });
        }
        if let Some(anchor) = menu_request(ui, &response, dots.as_ref()) {
            self.open_menu(Dialog::GameMenu { host: best.host, game: GameTarget::Library { app: best.app_id, favourite: false } }, anchor, key);
        }
    }

    /// Starts an entry of a PC's app list as selecting it does: a control tile asks first, the
    /// running game resumes, another game asks before it replaces the running one. A dialog to ask
    /// first is returned.
    pub fn start_app(&mut self, host: &Host, app: &nightjar_policy::http::App, commands: &mut Vec<Command>) -> Option<Dialog> {
        let id = host.id;
        let running = host.running_app();
        let is_running = running.is_some_and(|r| app.matches_running_app(r, None));
        if app.is_control_action() {
            return Some(Dialog::ConfirmAction { host: id, app: app.id, name: app.name.clone() });
        }
        if app.control != nightjar_policy::http::AppControl::None {
            commands.push(Command::Launch { host: id, app: app.id, resume: false });
        } else if is_running {
            commands.push(Command::Launch { host: id, app: app.id, resume: true });
        } else if running.is_some() && !host.confirms_replacement() {
            return Some(Dialog::ConfirmQuit {
                host: id,
                start: Some((app.id, app.name.clone())),
                running: running_name(host),
                resume: resume_target(host),
                named: host.running_app(),
            });
        } else {
            commands.push(Command::Launch { host: id, app: app.id, resume: false });
        }
        None
    }

    /// What a game can do on its PC now, for its Play, Favourite and Quit game. The game page and
    /// Home's hero read the same answer.
    pub(super) fn play_state(&self, host: &Host, source: &Source<'_>, game: &rubylight_native_api::library::Game) -> PlayState {
        let app_id = game.app_id;
        let detail = console::detail(source, app_id, host.native_api());
        let classic = match &host.apps {
            Apps::Loaded(apps) => {
                let pairs: Vec<(i32, &str)> = apps.iter().map(|a| (a.id, a.uuid.as_str())).collect();
                console::classic_app(&pairs, &game.install_id, app_id).and_then(|id| apps.iter().find(|a| a.id == id)).cloned()
            }
            _ => None,
        };
        let online = host.reach == Reach::Online;
        // The classic app list can know a run the native session does not.
        let classic_running = online
            && classic.as_ref().zip(host.running_app()).is_some_and(|(app, running)| app.matches_running_app(running, None));
        let resumes = detail.resumes() || classic_running;
        let other_running = if resumes {
            None
        } else {
            detail
                .other_running
                .clone()
                .or_else(|| if online { host.running_app().map(|_| running_name(host)) } else { None })
        };
        let can_play = detail.can_start && classic.is_some();
        PlayState { detail, classic, resumes, other_running, can_play }
    }

    /// Play or Resume: asks first when it would replace another running game.
    pub(super) fn press_play(&mut self, host: &Host, game: &rubylight_native_api::library::Game, state: &PlayState, commands: &mut Vec<Command>) {
        let Some(app) = &state.classic else {
            // The list starts a stream and is not here yet: Play holds until it lands.
            if state.could_play(host) {
                self.pending_play = Some(PendingPlay { host: host.id, app: game.app_id, screen: self.screen });
                commands.push(Command::LoadApps(host.id));
            }
            return;
        };
        self.pending_play = None;
        if state.resumes {
            commands.push(Command::Launch { host: host.id, app: app.id, resume: true });
        } else if let (Some(running), false) = (&state.other_running, host.confirms_replacement()) {
            self.dialog = Dialog::ConfirmQuit {
                host: host.id,
                start: Some((app.id, game.title.clone())),
                running: running.clone(),
                resume: resume_target(host),
                named: host.running_app(),
            };
            self.focus_dialog = true;
        } else {
            commands.push(Command::Launch { host: host.id, app: app.id, resume: false });
        }
    }

    /// Whether Play on this game is waiting for its PC's app list.
    pub(super) fn playing_soon(&self, host: u64, app: u32) -> bool {
        self.pending_play.is_some_and(|p| p.host == host && p.app == app)
    }

    /// A Play that waited for the list: starts once the entry is there, and says so out loud if it
    /// cannot be. Leaving the page where it was pressed lets it go; an open dialog holds it, so no
    /// stream starts under a menu and no typed text gets replaced.
    pub(super) fn settle_play(&mut self, view: &View<'_>, sources: &[Source<'_>], commands: &mut Vec<Command>) {
        let Some(pending) = self.pending_play else { return };
        if self.screen != pending.screen {
            self.pending_play = None;
            return;
        }
        if !matches!(self.dialog, Dialog::None) {
            return;
        }
        let host = view.hosts.get(pending.host);
        let source = sources.iter().find(|s| s.id == pending.host);
        let game = source.and_then(|s| s.library).and_then(|l| l.games.iter().find(|g| g.app_id == pending.app));
        let (Some(host), Some(source), Some(game)) = (host, source, game) else {
            self.pending_play = None;
            return;
        };
        let state = self.play_state(host, source, game);
        let why = if !state.detail.can_start {
            Some(pc_line_of(host).words().to_owned())
        } else if matches!(host.apps, Apps::NotLoaded | Apps::Loading) {
            return;
        } else {
            state.list_problem(host)
        };
        self.pending_play = None;
        match why {
            Some(why) => self.message(tr("The stream could not start"), why),
            None => self.press_play(host, game, &state, commands),
        }
    }

    /// Try again beside a Play the list stopped: reads the list again, whatever it last said.
    pub(super) fn list_retry(&mut self, ui: &mut Ui, rect: Rect, key: &'static str, first: bool, host: u64, commands: &mut Vec<Command>) {
        let words = tr("Try again");
        let r = control_capsule(ui, rect, Id::unique(key), Icon::Refresh, words, words, true);
        self.focus_item(&r, key, first);
        if r.clicked() {
            commands.push(Command::ReadAppsAgain(host));
        }
    }

    /// Quit game, through the native Close game where the PC allows it, else the classic quit.
    pub(super) fn press_end(&mut self, host: &Host, game: &rubylight_native_api::library::Game, state: &PlayState) {
        self.dialog = if state.detail.end == EndAction::CloseGame {
            Dialog::ConfirmClose { host: host.id, name: game.title.clone() }
        } else {
            Dialog::ConfirmQuit { host: host.id, start: None, running: game.title.clone(), resume: None, named: host.running_app() }
        };
        self.focus_dialog = true;
    }

    /// Leaves the current screen for the one it was opened from.
    pub(super) fn leave(&mut self) {
        let root = self.root();
        self.pop(root);
    }

    /// A cover's widest in a PC's library and All games: Home's card size, which Settings' Use
    /// small box art sets (Android's `checkbox_small_icon_mode`).
    pub(super) fn cover_widest(&self) -> f32 {
        POSTER_MAX_W * self.settings.home_card_size.scale()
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

mod helpers;

pub use helpers::{
    asked_start, at_sentence_start, join_target, playing_elsewhere, policy_role, running_name,
};
pub(super) use helpers::{
    card_neighbour, entry_index_in, favourite_key, favourite_neighbour, head_refresh, host_clicked,
    length_name, library_loading, loading_covers, policy_control,
    resume_target, ring_clearance, running_app_id, running_entry, shown_art, shown_cover_art,
    small_stream_offer, summary_sources, PendingPlay, PlayState,
};
#[cfg(test)]
pub(super) use helpers::plays_this_game;
use helpers::count_chips;
