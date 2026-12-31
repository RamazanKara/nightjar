//! All games: every game of every PC under its filters, and the search over them.

use std::rc::Rc;
use std::sync::Arc;

use super::*;
use crate::ui::popover::{self, PopoverItem, PopoverLeading};
use crate::ui::stage::ACTION_GAP;

/// One of the drop-downs in the page's head.
struct Tool {
    opens: LibraryPopover,
    /// Its focus key.
    key: &'static str,
    leading: PopoverLeading,
    label: String,
    /// It hides some games.
    chosen: bool,
}

fn popover_id(of: LibraryPopover) -> Id {
    match of {
        LibraryPopover::Platform => Id::unique("all-games-platform-popover"),
        LibraryPopover::Sort => Id::unique("all-games-sort-popover"),
        LibraryPopover::Genre => Id::unique(("all-games", "genre")),
        LibraryPopover::Length => Id::unique(("all-games", "length")),
    }
}

/// Where the button that opens a menu was drawn this frame.
fn anchor_of(ctx: &egui::Context, of: LibraryPopover) -> Option<Rect> {
    let frame = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<(u64, Rect)>(popover_id(of).with("anchor")))
        .filter(|(drawn, _)| *drawn == frame)
        .map(|(_, rect)| rect)
}

/// A filter's name.
fn filter_name(chip: &console::FilterChip) -> String {
    let own = || chip.store_name.clone();
    match &chip.filter {
        console::LibraryFilter::All => tr("All").to_owned(),
        console::LibraryFilter::Installed => tr("Installed").to_owned(),
        console::LibraryFilter::NotInstalled => tr("Not installed").to_owned(),
        console::LibraryFilter::Store(key) => own().unwrap_or_else(|| console::store_name(key, "")),
        console::LibraryFilter::Games => tr("Games").to_owned(),
        console::LibraryFilter::Other => tr("Other apps").to_owned(),
        console::LibraryFilter::Collection(name) => own().unwrap_or_else(|| name.clone()),
        console::LibraryFilter::NoCollection => tr("No collection").to_owned(),
        console::LibraryFilter::Unadded => tr("Not added").to_owned(),
        console::LibraryFilter::Hidden => tr("Hidden").to_owned(),
    }
}

/// What the page lists: the games its filters and the words of a search leave.
struct Listed {
    library: Rc<console::Merged>,
    /// The platforms and collections, each with how many it would show.
    chips: Arc<AllGamesCountedChips>,
    /// The genres and lengths some games have.
    facts: Arc<AllGamesFactsChips>,
    shown: Arc<AllGamesShown>,
}

impl Listed {
    /// Every game the places in `shown` count from: the hidden ones have a filter of their own.
    fn pool(&self) -> &[console::Entry] {
        if self.shown.filter == console::LibraryFilter::Hidden {
            self.library.hidden()
        } else {
            self.library.shown()
        }
    }

    fn len(&self) -> usize {
        self.shown.indices.len()
    }

    fn games(&self) -> impl Iterator<Item = &console::Entry> {
        let pool = self.pool();
        self.shown.indices.iter().map(move |&n| &pool[n])
    }
}

/// Between the page's drop-downs: a ring around one stays clear of the next.
const TOOL_GAP: f32 = ACTION_GAP;
/// The view's button, a square one.
const VIEW_W: f32 = design_tokens::SIZE_TOUCH_MIN;
/// What the drop-downs leave of the head's row at least: for the title, or for the search's field.
const TITLE_LEAST: f32 = 200.0;
const FIELD_LEAST: f32 = 260.0;

impl Launcher {
    fn listed(&mut self, ctx: &egui::Context, view: &View<'_>) -> Listed {
        let sources = self.library_sources(view.hosts);
        let library = self.library.get(&sources, &self.hidden_games);
        let facts = cached_facts_chips(ctx, &library, view.hosts);
        // A choice whose games went away is dropped. With only hidden ones left those show.
        let base = cached_base_chips(ctx, &library);
        if !base.chips.iter().any(|c| c.filter == self.library_filter) {
            let first = base.chips.first();
            self.library_filter =
                first.map_or(console::LibraryFilter::All, |chip| chip.filter.clone());
        }
        self.genre_filter.take_if(|own| {
            !facts
                .genres
                .iter()
                .any(|c| c.value.eq_ignore_ascii_case(own))
        });
        self.length_filter
            .take_if(|own| !facts.lengths.iter().any(|c| c.value == *own));
        let chips = cached_counted_chips(
            ctx,
            &library,
            &base.chips,
            &self.library_query,
            &self.library_filter,
        );
        let shown = cached_all_games_shown(
            ctx,
            &library,
            &sources,
            view.hosts,
            self.home_sort(),
            &self.recents,
            &self.library_filter,
            &self.library_query,
            &chips.words,
            self.genre_filter.as_deref(),
            self.length_filter,
        );
        Listed {
            library,
            chips,
            facts,
            shown,
        }
    }

    /// The page's drop-downs, first to last.
    fn library_tools(&self, listed: &Listed) -> Vec<Tool> {
        let platform = listed
            .chips
            .chips
            .iter()
            .find(|chip| chip.filter == self.library_filter)
            .filter(|chip| chip.filter != console::LibraryFilter::All)
            .map_or_else(|| tr("All platforms").to_owned(), filter_name);
        let mut tools = vec![Tool {
            opens: LibraryPopover::Platform,
            key: "platform-popover",
            leading: filter_leading(&self.library_filter),
            label: platform,
            chosen: self.library_filter != console::LibraryFilter::All,
        }];
        if !listed.facts.genres.is_empty() {
            let own = self.genre_filter.clone();
            tools.push(Tool {
                opens: LibraryPopover::Genre,
                key: "genre",
                leading: PopoverLeading::None,
                chosen: own.is_some(),
                label: own.unwrap_or_else(|| tr("Genre").to_owned()),
            });
        }
        if !listed.facts.lengths.is_empty() {
            let own = self.length_filter.map(|length| tr(length_name(length)));
            tools.push(Tool {
                opens: LibraryPopover::Length,
                key: "length",
                leading: PopoverLeading::None,
                chosen: own.is_some(),
                label: own.unwrap_or_else(|| tr("Length")).to_owned(),
            });
        }
        let sort = self.home_sort().available(listed.library.shown());
        tools.push(Tool {
            opens: LibraryPopover::Sort,
            key: "sort-popover",
            leading: PopoverLeading::None,
            label: trf("Sort: {}", &[&tr(sort.by.label())]),
            chosen: false,
        });
        tools
    }

    /// A drop-down's button where the layout puts it next.
    fn library_tool(&mut self, ui: &mut Ui, tool: &Tool) {
        let id = popover_id(tool.opens);
        let open = self.library_popover == Some(tool.opens);
        let response = popover::trigger(ui, id, tool.leading, &tool.label, open, tool.chosen);
        self.focus_item(&response, tool.key, false);
        if response.clicked() {
            self.library_popover = (!open).then_some(tool.opens);
            popover::reset_focus_state(ui.ctx(), id);
        }
        let frame = ui.ctx().cumulative_frame_nr();
        ui.data_mut(|d| d.insert_temp(id.with("anchor"), (frame, response.rect)));
    }

    fn library_view_button(&mut self, ui: &mut Ui) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(VIEW_W), Sense::hover());
        let r = round_button(ui, rect, Icon::Sliders, tr("View"));
        self.focus_item(&r, "all-games-view", false);
        if r.clicked() {
            self.library_popover = None;
            let menu = Dialog::ListView { host: None };
            self.open_menu(menu, Anchor::Below(r.rect), "all-games-view".into());
        }
    }

    /// The page's drop-downs and its view at the end of its head. Where the title leaves no room for them
    /// they go on a line of their own under it. Returns the width they take from the title.
    pub(in crate::ui) fn all_games_head(&mut self, ui: &mut Ui, view: &View<'_>) -> f32 {
        let listed = self.listed(ui.ctx(), view);
        let tools = self.library_tools(&listed);
        let width: f32 = tools
            .iter()
            .map(|tool| popover::trigger_width(ui, tool.leading, &tool.label) + TOOL_GAP)
            .sum::<f32>()
            + VIEW_W;
        let row = ui.min_rect().left()..=ui.max_rect().right();
        let least = if self.search_in_head() {
            FIELD_LEAST
        } else {
            TITLE_LEAST
        };
        self.tools_below = row.end() - row.start() < width + least;
        if self.tools_below {
            return 0.0;
        }
        let slot = ui.available_rect_before_wrap();
        let place = Rect::from_min_max(pos2(slot.right() - width, slot.top()), slot.right_bottom());
        let row = UiBuilder::new()
            .max_rect(place)
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(row, |ui| {
            ui.spacing_mut().item_spacing.x = TOOL_GAP;
            for tool in &tools {
                self.library_tool(ui, tool);
            }
            self.library_view_button(ui);
        });
        width
    }

    /// The drop-downs on their own line, which scrolls sideways when it is longer than the page.
    fn library_tools_line(&mut self, ui: &mut Ui, listed: &Listed) {
        let tools = self.library_tools(listed);
        let line = egui::ScrollArea::horizontal()
            .id_salt("all-games-tools")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = TOOL_GAP;
                    for tool in &tools {
                        self.library_tool(ui, tool);
                    }
                    self.library_view_button(ui);
                });
            });
        crate::ui::coast::note_row(ui, &line);
        scroll_right_fade(ui, &line);
        // The rest is egui's own space.
        ui.add_space(crate::theme::plugin_metrics::gap(space::L) - ui.spacing().item_spacing.y);
    }

    /// What the head says of the games: how many are listed, and the one that has the focus with the word that
    /// stands under it elsewhere.
    pub(in crate::ui) fn all_games_named(
        &mut self,
        ctx: &egui::Context,
        view: &View<'_>,
    ) -> (usize, Option<Named>) {
        let listed = self.listed(ctx, view);
        let focused = self
            .focused_key
            .as_deref()
            .and_then(|key| key.strip_prefix("game:"))
            .and_then(|key| listed.games().find(|game| game.key == key))
            .map(|game| Named {
                name: game.title.clone(),
                says: home::badge_of(game).words(),
            });
        (listed.len(), focused)
    }

    /// Every game of every PC under the page's filters. With no game at all the page is
    /// [`Self::no_games`].
    pub(in crate::ui) fn all_games(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        commands: &mut Vec<Command>,
    ) {
        let listed = self.listed(ui.ctx(), view);
        // There is a platform for every game the library has.
        if listed.chips.chips.is_empty() {
            let words = tr("Loading the games…");
            let least = self.grid_cover(ui.ctx());
            loading_covers(ui, words, LOADING_ROWS, least);
            return;
        }
        want_facts(ui.ctx(), &listed.library, view, commands);
        // On-screen keys for a controller where the system has none, right under the field.
        if self.search_open && self.wants_text_pad() {
            let first = text_pad(ui, &mut self.library_query, None);
            self.focus_item(&first, "search-pad", true);
            ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        }
        if self.tools_below {
            self.library_tools_line(ui, &listed);
        }
        self.library_menu(ui.ctx(), &listed, commands);
        if listed.len() == 0 {
            self.nothing_listed(ui);
            return;
        }

        let grid = CoverGrid::on(ui, self.grid_cover(ui.ctx()));
        let width = grid.width;
        ui.spacing_mut().item_spacing.y = 0.0;
        let (pool, shown) = (listed.pool(), &listed.shown.indices);
        let mut pinned = Vec::with_capacity(3);
        if self.focus_screen && self.restore_key.is_none() {
            push_pinned_row(&mut pinned, Some(0));
        }
        for wanted in [&self.restore_key, &self.focused_key].into_iter().flatten() {
            if let Some(key) = wanted.strip_prefix("game:")
                && let Some(at) = shown.iter().position(|&n| pool[n].key == key)
            {
                push_pinned_row(&mut pinned, Some(at / grid.columns));
            }
        }
        let line_of = |row: usize| &shown[grid.row(row, shown.len())];
        // The page heading scrolls away, so every cover needs its own name.
        let caption = |row: usize| {
            let badges = line_of(row).iter().map(|&n| home::badge_of(&pool[n]));
            Caption::for_row(badges, grid.width)
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = grid.row_gap;
            draw_culled_rows(
                ui,
                grid.rows(shown.len()),
                |row| cover_height(width) + caption(row).height(),
                &pinned,
                |ui, row| {
                    let caption = caption(row);
                    let before = self.focused_key.clone();
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = grid.gap;
                        for (column, &n) in line_of(row).iter().enumerate() {
                            let entry = &pool[n];
                            let first = row == 0 && column == 0;
                            let item = home::CoverItem::of(entry, format!("game:{}", entry.key));
                            self.game_cover(ui, view, &item, caption, width, first, commands);
                        }
                    });
                    self.centre_page_line(ui, before.as_deref(), row == 0);
                },
            );
        });
        if self.tv {
            frame::ends_in_names(ui.ctx(), true);
        } else {
            ui.add_space(grid.row_gap + crate::theme::plugin_metrics::gap(space::L));
        }
    }

    /// No game is left under the words and the filters: what takes either away.
    fn nothing_listed(&mut self, ui: &mut Ui) {
        let searching = self.search_open && !self.library_query.trim().is_empty();
        let filtered = self.library_filter != console::LibraryFilter::All
            || self.genre_filter.is_some()
            || self.length_filter.is_some();
        let words = if searching {
            tr("No games match your search.")
        } else {
            tr("No games match this filter.")
        };
        ui.label(
            RichText::new(words)
                .font(bold(text::SECTION))
                .color(*ON_SURFACE),
        );
        ui.add_space(crate::theme::plugin_metrics::gap(space::S));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(ACTION_GAP);
            if searching {
                let clear = quiet_button(ui, "Clear search");
                self.focus_item(&clear, "clear-library-search", true);
                if clear.clicked() {
                    self.library_query.clear();
                    self.search_focus = true;
                    self.focus_screen = false;
                }
            }
            if filtered {
                let reset = quiet_button(ui, "Clear filters");
                self.focus_item(&reset, "clear-library-filters", !searching);
                if reset.clicked() {
                    self.library_filter = console::LibraryFilter::All;
                    self.genre_filter = None;
                    self.length_filter = None;
                    self.focus_screen = true;
                }
            }
        });
    }

    /// The menu of the drop-down that is open, over the covers.
    fn library_menu(&mut self, ctx: &egui::Context, listed: &Listed, commands: &mut Vec<Command>) {
        let Some(of) = self.library_popover else {
            return;
        };
        let mut open = false;
        if let Some(anchor) = anchor_of(ctx, of) {
            open = true;
            let items = self.menu_items(of, listed);
            if let Some(n) = popover::menu(ctx, popover_id(of), anchor, &items, &mut open) {
                self.pick_from_menu(of, n, listed, commands);
            }
        }
        if !open {
            self.library_popover = None;
        }
    }

    fn menu_items(&self, of: LibraryPopover, listed: &Listed) -> Vec<PopoverItem> {
        let plain = |id: &str, label: &str, count: Option<usize>, selected: bool| PopoverItem {
            id: id.to_owned(),
            label: label.to_owned(),
            count,
            selected,
            leading: PopoverLeading::None,
        };
        match of {
            LibraryPopover::Platform => listed
                .chips
                .chips
                .iter()
                .map(|chip| PopoverItem {
                    id: chip.filter.key(),
                    label: if chip.filter == console::LibraryFilter::All {
                        tr("All platforms").to_owned()
                    } else {
                        filter_name(chip)
                    },
                    count: Some(chip.count),
                    selected: chip.filter == self.library_filter,
                    leading: filter_leading(&chip.filter),
                })
                .collect(),
            LibraryPopover::Sort => {
                let entries = listed.library.shown();
                let now = self.home_sort().available(entries);
                let by = console::offered_sorts(entries).into_iter().map(|sort| {
                    let id = format!("sort-{}", sort.label());
                    plain(&id, tr(sort.label()), None, now.by == sort)
                });
                let order = trf("Order: {}", &[&tr(now.order.label())]);
                by.chain([plain("sort-order", &order, None, false)])
                    .collect()
            }
            LibraryPopover::Genre => {
                let own = self.genre_filter.as_deref();
                let any = plain("any-genre", tr("Any genre"), None, own.is_none());
                let genres = listed.facts.genres.iter().map(|genre| {
                    let on = own.is_some_and(|own| own.eq_ignore_ascii_case(&genre.value));
                    plain(&genre.value, &genre.value, Some(genre.count), on)
                });
                [any].into_iter().chain(genres).collect()
            }
            LibraryPopover::Length => {
                let own = self.length_filter;
                let any = plain("any-length", tr("Any length"), None, own.is_none());
                let lengths = listed.facts.lengths.iter().map(|length| {
                    let name = length_name(length.value);
                    let on = own == Some(length.value);
                    plain(name, tr(name), Some(length.count), on)
                });
                [any].into_iter().chain(lengths).collect()
            }
        }
    }

    /// The `n`th entry of [`Self::menu_items`] was picked.
    fn pick_from_menu(
        &mut self,
        of: LibraryPopover,
        n: usize,
        listed: &Listed,
        commands: &mut Vec<Command>,
    ) {
        // The first of the genres and lengths is any of them.
        let nth = n.checked_sub(1);
        match of {
            LibraryPopover::Platform => {
                if let Some(chip) = listed.chips.chips.get(n) {
                    self.library_filter = chip.filter.clone();
                }
            }
            LibraryPopover::Genre => {
                let genre = nth.and_then(|n| listed.facts.genres.get(n));
                self.genre_filter = genre.map(|genre| genre.value.clone());
            }
            LibraryPopover::Length => {
                let length = nth.and_then(|n| listed.facts.lengths.get(n));
                self.length_filter = length.map(|length| length.value);
            }
            LibraryPopover::Sort => {
                let entries = listed.library.shown();
                let now = self.home_sort().available(entries);
                let mut view = self.home_view();
                if let Some(&by) = console::offered_sorts(entries).get(n) {
                    view.sort = by;
                } else {
                    view.sort = now.by;
                    view.order = if now.order == HomeOrder::Ascending {
                        HomeOrder::Descending
                    } else {
                        HomeOrder::Ascending
                    };
                }
                self.change_view(view, commands);
            }
        }
    }
}

/// Asks for what IGDB knows of the games, with the player's keys, once for each. The genres and lengths to
/// filter by come once some game has them.
fn want_facts(
    ctx: &egui::Context,
    library: &console::Merged,
    view: &View<'_>,
    commands: &mut Vec<Command>,
) {
    if !view.hosts.facts_offered() {
        return;
    }
    let asked_id = Id::unique("all-games-facts-asked");
    let asked = ctx.data(|d| {
        d.get_temp::<Arc<AllGamesFactsAsked>>(asked_id)
            .is_some_and(|hit| {
                hit.library_gen == library.generation()
                    && Arc::ptr_eq(&hit.facts_asked, &view.hosts.facts_asked)
            })
    });
    if asked {
        return;
    }
    let wanted: Vec<_> = library
        .shown()
        .iter()
        .zip(library.shown_meta())
        .chain(library.hidden().iter().zip(library.hidden_meta()))
        .filter(|(_, meta)| !view.hosts.facts_asked(&meta.facts_key))
        .map(|(entry, meta)| nightjar_policy::game_info::job::Game {
            name: entry.title.clone(),
            steam: meta.steam_id,
        })
        .collect();
    if !wanted.is_empty() {
        commands.push(Command::WantFacts(wanted));
        return;
    }
    let all = Arc::new(AllGamesFactsAsked {
        library_gen: library.generation(),
        facts_asked: Arc::clone(&view.hosts.facts_asked),
    });
    ctx.data_mut(|d| d.insert_temp(asked_id, all));
}
