//! Home: the cinematic full-bleed hero stage (`hero_stage.rs`), followed directly by clean
//! edge-to-edge cover shelves (Recently played / Continue, Favourites, library rows, and PCs).

use super::backdrop::Want;
use super::design_tokens as t;
use super::hero_stage::{RailLine, Under};
use super::*;

/// Above a shelf's heading, and under the hero before the first one.
const SHELF_GAP: f32 = 16.0;

/// The game Home is about: running, else the last played, else the library's first.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Hero {
    pub host: u64,
    pub app: u32,
    pub title: String,
}

/// What Home shows, gathered once a frame: the chrome and the ambient need the hero before the page
/// is drawn.
pub(super) struct HomeData {
    /// The merged library: Home shows what of it is not hidden.
    pub library: std::rc::Rc<console::Merged>,
    pub playing: Vec<console::Continue>,
    pub recent: Vec<console::Recently>,
    pub starred: Vec<console::Starred>,
    pub hero: Option<Hero>,
}

impl HomeData {
    pub(super) fn gather(launcher: &Launcher, sources: &[Source<'_>]) -> Self {
        let library = launcher.library.get(sources, &launcher.hidden_games);
        let entries = library.shown();
        let playing = console::continue_playing(sources);
        // A running game stays under Continue: hiding must not lose the way back to it.
        let recent = console::recently_shown(
            sources,
            &launcher.recents,
            &playing,
            &launcher.hidden_games,
            6,
        );
        let starred: Vec<_> = console::favourite_games(sources, &launcher.favourites)
            .into_iter()
            .filter(|s| console::not_hidden(sources, s.host, s.app_id, &launcher.hidden_games))
            .collect();
        let hero = playing
            .first()
            .map(|p| Hero {
                host: p.host,
                app: p.app_id,
                title: p.title.clone(),
            })
            .or_else(|| {
                recent.first().map(|r| Hero {
                    host: r.host,
                    app: r.app_id,
                    title: r.title.clone(),
                })
            })
            .or_else(|| {
                entries
                    .iter()
                    .find(|e| e.installed())
                    .or(entries.first())
                    .map(|e| {
                        let best = e.best();
                        Hero {
                            host: best.host,
                            app: best.app_id,
                            title: e.title.clone(),
                        }
                    })
            });
        Self {
            library,
            playing,
            recent,
            starred,
            hero,
        }
    }
}

/// What a page about game `app` wants behind it.
pub(super) fn ambient_for(view: &View<'_>, host: u64, app: u32, title: &str) -> Want {
    let Some(pc) = view.hosts.get(host) else {
        return Want::Keep;
    };
    match pc.art.get(&(app as i32)) {
        // A cover comes with its ambient, baked off this thread and handed over together; until
        // then, and while it is on its way, what shows stays.
        // One whose cover was given up for room kept its ambient.
        Some(Art::Ready(_) | Art::Dropped) => match pc.ambient.get(&(app as i32)) {
            Some(texture) => Want::Art {
                key: format!("{host}:{app}"),
                texture: texture.clone(),
                glow: pc
                    .ambient_glow
                    .get(&(app as i32))
                    .copied()
                    .unwrap_or(Color32::TRANSPARENT),
            },
            None => Want::Keep,
        },
        Some(Art::Loading) => Want::Keep,
        Some(Art::Missing) => Want::Tile {
            title: title.to_owned(),
        },
        None if pc.reach == Reach::Online => Want::Keep,
        None => Want::Tile {
            title: title.to_owned(),
        },
    }
}

/// Memoized Home shelf projection keyed on library generation, view settings, and recents.
struct CachedHomeRow {
    kind: console::RowKind,
    filter: console::LibraryFilter,
    key: String,
    /// Indices into `library.shown()`.
    game_indices: Vec<usize>,
}

struct HomeRowsCache {
    library_gen: u64,
    home_group: HomeGroup,
    home_sort: crate::config::HomeSort,
    home_order: HomeOrder,
    recents: Vec<crate::config::Recent>,
    shown_group: HomeGroup,
    rows: Vec<CachedHomeRow>,
}

fn cached_home_rows(
    ctx: &egui::Context,
    library: &console::Merged,
    sources: &[Source<'_>],
    settings: &Settings,
    recents: &[crate::config::Recent],
) -> std::sync::Arc<HomeRowsCache> {
    let cache_id = Id::unique("home-rows-cache");
    let lib_gen = library.generation();
    if let Some(hit) = ctx.data(|d| d.get_temp::<std::sync::Arc<HomeRowsCache>>(cache_id))
        && hit.library_gen == lib_gen
        && hit.home_group == settings.home_group
        && hit.home_sort == settings.home_sort
        && hit.home_order == settings.home_order
        && hit.recents.as_slice() == recents
    {
        return hit;
    }
    let entries = library.shown();
    let shown_group = console::shown_group(settings.home_group, entries);
    let played = console::Played { sources, recents };
    let built = console::home_rows(entries, shown_group, console::Sort::shown(settings, entries), played);
    let rows = built
        .into_iter()
        .map(|row| {
            let key = row.key();
            let game_indices = row
                .games
                .iter()
                .map(|entry| entry_index_in(entries, entry))
                .collect();
            CachedHomeRow {
                kind: row.kind,
                filter: row.filter,
                key,
                game_indices,
            }
        })
        .collect();
    let fresh = std::sync::Arc::new(HomeRowsCache {
        library_gen: lib_gen,
        home_group: settings.home_group,
        home_sort: settings.home_sort,
        home_order: settings.home_order,
        recents: recents.to_vec(),
        shown_group,
        rows,
    });
    ctx.data_mut(|d| d.insert_temp(cache_id, std::sync::Arc::clone(&fresh)));
    fresh
}

impl Launcher {
    pub(super) fn home(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        data: HomeData,
        commands: &mut Vec<Command>,
    ) {
        let HomeData {
            library,
            playing,
            recent,
            starred,
            hero,
        } = data;
        let entries = library.shown();
        let home_rows = cached_home_rows(ui.ctx(), &library, sources, &self.settings, &self.recents);
        let group = home_rows.shown_group;
        let rows = &home_rows.rows;
        let loading = library_loading(view);
        // All non-hero running and recent games flow cleanly into the leading cover shelf directly
        // beneath the cinematic hero stage (no opaque boxed side rail competing with the hero art).
        let entry_for = |host: u64, app: u32| library.shown_entry_for(host, app);
        let has_cover = |host: u64, app: u32| entry_for(host, app).is_some_and(|e| e.cover().is_some());
        let is_hero = |host: u64, app: u32| {
            hero.as_ref()
                .is_some_and(|h| h.host == host && h.app == app)
        };
        let mut recent_shelf: Vec<RailLine> = Vec::new();
        for item in playing.iter().filter(|p| !is_hero(p.host, p.app_id)) {
            recent_shelf.push(RailLine {
                key: format!("continue:{}:{}", item.host, item.app_id),
                game: None,
                host: item.host,
                app: item.app_id,
                title: item.title.clone(),
                running: true,
                has_cover: has_cover(item.host, item.app_id),
            });
        }
        for item in recent.iter().filter(|r| !is_hero(r.host, r.app_id)) {
            let entry = entry_for(item.host, item.app_id);
            let key = format!("recent:{}:{}", item.host, item.app_id);
            let game = entry.map(|e| e.key.clone());
            recent_shelf.push(RailLine {
                key,
                game,
                host: item.host,
                app: item.app_id,
                title: item.title.clone(),
                running: false,
                has_cover: entry.is_some_and(|e| e.cover().is_some()),
            });
        }

        let to_top = self.chrome_to_top();
        let this = &mut *self;
        // The whole window scrolls, beneath the chrome; only the words and covers keep the margin.
        let scrolled = page_scroll(ui, "home", to_top, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let mut first = true;
                    // The hero's art lies under everything on the page, from its top.
                    let under = Under { slot: ui.painter().add(egui::Shape::Noop), page_top: ui.cursor().top() - chrome::PAGE_TOP };
                    // A failed read stays on screen beside the last good data.
                    for host in &view.hosts.list {
                        if let Some(error) = &host.native.error {
                            ui.label(RichText::new(format!("{}: {}", host.display_name(), tr(error))).color(ERROR));
                            ui.add_space(space::XS);
                        }
                    }
                    this.pairing_banner(ui, view);
                    if this.setup_card(ui, view) {
                        commands.push(Command::SaveSettings);
                    }
                    let width = ui.available_width();
                    match &hero {
                        Some(hero) => {
                            let entry = entry_for(hero.host, hero.app);
                            this.hero_stage(ui, view, sources, hero, entry, under, &mut first, commands);
                        }
                        // No games at all: the dark stage and its one line, once the library has been read.
                        None if entries.is_empty() && !loading => this.empty_stage(ui, view, commands),
                        None => {}
                    }
                    let (columns, cover_w) = grid_up_to(width, POSTER_MAX_W * this.settings.home_card_size.scale());
                    let (_, card_w) = card_grid(width, CARD_GAP);
                    let mut actions_shown = false;
                    if !recent_shelf.is_empty() {
                        this.shelf_head(ui, tr("Recently played"), None, &mut actions_shown);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(POSTER_GAP, GRID_ROW_GAP);
                            for item in &recent_shelf {
                                let art = shown_cover_art(view, item.host, item.app, item.has_cover);
                                let store_key = entry_for(item.host, item.app).and_then(|e| e.best().store.as_deref());
                                let badge = if item.running { Badge::Running } else { Badge::None };
                                let response = poster_with_store(
                                    ui,
                                    Id::unique(("cover-in", item.host, item.app)),
                                    &item.title,
                                    art,
                                    badge,
                                    store_key,
                                    cover_w,
                                );
                                if item.has_cover {
                                    request_cover(ui, view, item.host, item.app, &response, commands);
                                }
                                match &item.game {
                                    Some(game) => this.focus_card(&response, &item.key, game, std::mem::take(&mut first)),
                                    None => this.focus_item(&response, &item.key, std::mem::take(&mut first)),
                                }
                                if response.clicked() {
                                    this.open(Screen::Game { host: item.host, app: item.app });
                                }
                                let dots = cover_dots(ui, &response, shelf_image(&response), badge);
                                if let Some(anchor) = menu_request(ui, &response, dots.as_ref()) {
                                    this.open_menu(Dialog::GameMenu { host: item.host, game: GameTarget::Library { app: item.app, favourite: false } }, anchor, item.key.clone());
                                }
                            }
                        });
                    }
                    if !starred.is_empty() {
                        this.shelf_head(ui, tr("Favourites"), None, &mut actions_shown);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(POSTER_GAP, GRID_ROW_GAP);
                            for (index, item) in starred.iter().enumerate() {
                                let covered = has_cover(item.host, item.app_id);
                                let art = shown_cover_art(view, item.host, item.app_id, covered);
                                let store_key = entry_for(item.host, item.app_id).and_then(|e| e.best().store.as_deref());
                                let response = poster_with_store(
                                    ui,
                                    Id::unique(("cover-in", item.host, item.app_id)),
                                    &item.title,
                                    art,
                                    Badge::None,
                                    store_key,
                                    cover_w,
                                );
                                if covered {
                                    request_cover(ui, view, item.host, item.app_id, &response, commands);
                                }
                                let key = favourite_key(item);
                                let game = entry_for(item.host, item.app_id).map_or(key.as_str(), |e| e.key.as_str());
                                this.focus_card(&response, &key, game, std::mem::take(&mut first));
                                if response.clicked() {
                                    this.open(Screen::Game { host: item.host, app: item.app_id });
                                }
                                if response.has_focus() && unstar_pressed(ui) {
                                    commands.push(Command::ToggleFavourite(item.favourite.clone()));
                                    // The focus moves to the next favourite (else the previous), not back to the top.
                                    match favourite_neighbour(&starred, index) {
                                        Some(near) => this.restore_key = Some(near),
                                        None => this.focus_screen = true,
                                    }
                                }
                                let dots = cover_dots(ui, &response, shelf_image(&response), Badge::None);
                                if let Some(anchor) = menu_request(ui, &response, dots.as_ref()) {
                                    this.open_menu(Dialog::GameMenu { host: item.host, game: GameTarget::Library { app: item.app_id, favourite: true } }, anchor, key);
                                }
                            }
                        });
                    }
                    if entries.is_empty() && (loading || hero.is_some()) {
                        this.shelf_head(ui, tr("Library"), None, &mut actions_shown);
                        if loading {
                            ui.add_space(space::S);
                            loading_covers(ui, tr("Loading the games…"), 1, true, this.cover_widest());
                        } else {
                            ui.label(RichText::new(tr("No games to show yet. They appear here once a PC that shares its game library is online.")).color(ON_SURFACE_VARIANT));
                            this.empty_library_way(ui, view, commands);
                        }
                    }
                    // One row per store (or one for the library), as many covers as fit and an All tile for
                    // the rest. The Grid view shows each row whole, as does a library of one kind by store.
                    let whole = this.settings.home_layout == HomeLayout::Grid || (rows.len() == 1 && group == HomeGroup::Store);
                    for row in rows {
                        let name = match &row.kind {
                            console::RowKind::Store { name, .. } => name.as_str(),
                            console::RowKind::Games => tr("Games"),
                            console::RowKind::Other => tr("Other apps"),
                            console::RowKind::Library => tr("Library"),
                            console::RowKind::Collection { name } => name.as_str(),
                            console::RowKind::NoCollection => tr("No collection"),
                            console::RowKind::Installed => tr("Installed"),
                            console::RowKind::NotInstalled => tr("Not installed"),
                        };
                        this.shelf_head(ui, name, Some(row.game_indices.len()), &mut actions_shown);
                        // The List layout: every game of the row as a line, under each other.
                        if this.settings.home_layout == HomeLayout::List {
                            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                            let row_key = row.key.as_str();
                            let want_first = std::mem::take(&mut first);
                            let mut pinned = Vec::with_capacity(3);
                            if want_first && this.focus_screen && this.restore_key.is_none() && !row.game_indices.is_empty() {
                                push_pinned_row(&mut pinned, Some(0));
                            }
                            for wanted in [&this.restore_key, &this.focused_key].into_iter().flatten() {
                                if let Some(rest) = wanted.strip_prefix(row_key)
                                    && let Some(game_key) = rest.strip_prefix(":game:")
                                    && let Some(pos) = row.game_indices.iter().position(|&idx| entries[idx].key == game_key)
                                {
                                    push_pinned_row(&mut pinned, Some(pos));
                                }
                            }
                            ui.push_id(row_key, |ui| {
                                draw_culled_rows(ui, row.game_indices.len(), LIST_ROW_H + space::XS, &pinned, |ui, idx| {
                                    let entry = &entries[row.game_indices[idx]];
                                    let line = console::list_line(entry, console::last_played(entry, sources, &this.recents), now);
                                    this.library_line(ui, view, row_key, entry, &line, width.min(LIST_MAX_W), want_first && idx == 0, commands);
                                    ui.add_space(space::XS);
                                });
                            });
                            continue;
                        }
                        // The hero stands above its own shelf (unless Grid shows every game whole); the count and All still hold it.
                        let games: Vec<&console::Entry> = if this.settings.home_layout == HomeLayout::Grid {
                            row.game_indices.iter().map(|&idx| &entries[idx]).collect()
                        } else {
                            row.game_indices
                                .iter()
                                .map(|&idx| &entries[idx])
                                .filter(|e| !e.copies.iter().any(|c| is_hero(c.host, c.app_id)))
                                .collect()
                        };
                        let (shown, more) = if whole { (games.len(), false) } else { console::fit_row(games.len(), columns) };
                        // What a screen reader says for the tile: whose games it opens, and how many.
                        let total_in_row = row.game_indices.len();
                        let said = match &row.kind {
                            console::RowKind::Store { name, .. } | console::RowKind::Collection { name } => trf("All {} games, {}", &[name, &total_in_row]),
                            console::RowKind::Other => trf("All other apps, {}", &[&total_in_row]),
                            console::RowKind::Games
                            | console::RowKind::Library
                            | console::RowKind::NoCollection
                            | console::RowKind::Installed
                            | console::RowKind::NotInstalled => trf("All games, {}", &[&total_in_row]),
                        };
                        let games = &games[..shown];
                        // At one column no cover fits beside the tile: the tile is the row.
                        let lines: Vec<&[&console::Entry]> = if games.is_empty() && more { vec![games] } else { games.chunks(columns).collect() };
                        let row_key = row.key.as_str();
                        let want_first = std::mem::take(&mut first);
                        let mut pinned = Vec::with_capacity(3);
                        if want_first && this.focus_screen && this.restore_key.is_none() && !lines.is_empty() {
                            push_pinned_row(&mut pinned, Some(0));
                        }
                        for wanted in [&this.restore_key, &this.focused_key].into_iter().flatten() {
                            if let Some(rest) = wanted.strip_prefix(row_key)
                                && let Some(game_key) = rest.strip_prefix(":game:")
                                && let Some(pos) = games.iter().position(|e| e.key == game_key)
                            {
                                push_pinned_row(&mut pinned, Some(pos / columns));
                            } else if wanted.strip_prefix("all:").is_some_and(|k| k == row_key)
                                && more
                                && !lines.is_empty()
                            {
                                push_pinned_row(&mut pinned, Some(lines.len() - 1));
                            }
                        }
                        ui.push_id(row_key, |ui| {
                            draw_culled_rows(ui, lines.len(), cover_height(cover_w) + GRID_ROW_GAP, &pinned, |ui, line_idx| {
                                let line = lines[line_idx];
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = POSTER_GAP;
                                    for (col_idx, entry) in line.iter().enumerate() {
                                        this.library_cover(ui, view, Some(row_key), entry, cover_w, want_first && line_idx == 0 && col_idx == 0, commands);
                                    }
                                    if more && line.len() < columns {
                                        let tile = all_tile(ui, total_in_row, &said, cover_w);
                                        this.focus_item(&tile, &format!("all:{row_key}"), want_first && line_idx == 0 && line.is_empty());
                                        if tile.clicked() {
                                            this.library_filter = row.filter.clone();
                                            this.open(Screen::AllGames);
                                        }
                                    }
                                });
                                ui.add_space(GRID_ROW_GAP);
                            });
                        });
                    }
                    this.shelf_head(ui, tr("PCs"), None, &mut actions_shown);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(CARD_GAP);
                        for (host, source) in view.hosts.list.iter().zip(sources) {
                            // A PC to pair has no games to speak of yet: its state alone fits the card.
                            let line = if host.paired() { console::host_line(source).text() } else { String::new() };
                            let response = host_card(ui, host, &line, card_w);
                            let key = format!("host:{}", host.id);
                            this.focus_item(&response, &key, std::mem::take(&mut first));
                            if response.clicked() {
                                host_clicked(host, this.settings.quick_resume, commands);
                            }
                            if let Some(anchor) = menu_request(ui, &response, None) {
                                this.open_menu(Dialog::HostOptions { host: host.id }, anchor, key);
                            }
                        }
                    });
        });
        self.page_scrolled = scrolled;
    }

    /// A shelf's heading. The first one on the page also holds Home's own actions at its right.
    fn shelf_head(
        &mut self,
        ui: &mut Ui,
        name: &str,
        count: Option<usize>,
        actions_shown: &mut bool,
    ) {
        let with_actions = !std::mem::replace(actions_shown, true) && self.home_ready;
        ui.add_space(SHELF_GAP);
        ui.horizontal(|ui| {
            ui.set_min_height(26.0);
            ui.spacing_mut().item_spacing.x = space::S;
            ui.label(
                RichText::new(name)
                    .font(bold(t::TYPE_SECTION_SIZE))
                    .color(ON_SURFACE),
            );
            if let Some(count) = count {
                ui.label(
                    RichText::new(count.to_string())
                        .font(regular(t::TYPE_BODY_SIZE))
                        .color(ON_SURFACE_VARIANT),
                );
            }
            if with_actions {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let view = text_button(ui, "View");
                    self.focus_item(&view, "home-view", false);
                    if view.clicked() {
                        self.open_menu(
                            Dialog::HomeView,
                            Anchor::Below(view.rect),
                            "home-view".into(),
                        );
                    }
                    let all = text_button(ui, "All games");
                    if all.clicked() {
                        self.library_filter = console::LibraryFilter::All;
                        self.open(Screen::AllGames);
                    }
                });
            }
        });
        ui.add_space(space::M);
    }
}

/// The picture of a shelf's cover, without the caption under it.
fn shelf_image(cover: &Response) -> Rect {
    Rect::from_min_size(cover.rect.min, vec2(cover.rect.width(), cover_height(cover.rect.width())))
}

mod actions;
#[cfg(test)]
pub(super) use actions::setup_line;
