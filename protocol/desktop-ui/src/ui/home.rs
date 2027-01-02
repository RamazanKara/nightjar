//! Home: the stage of the game to continue, then shelves of covers: recently played, favourites and the
//! library.

use super::design_tokens as t;
use super::frame::{self, Form};
use super::stage::{Picture, Sharp};
use super::*;
use egui::TextureHandle;

pub(super) mod cover_play;
mod hero;
mod shelves;
mod strip;
pub mod tip;
pub mod tip_flow;
mod walk;
mod yours;
#[cfg(test)]
pub(super) use hero::placed;
pub(super) use hero::{Follow, Known, MainAction, game_lines, live_running, unix_now};
use shelves::Heading;
pub(super) use shelves::cover_width;
use strip::items::Items;
pub(super) use walk::{HeroActions, Walk};

/// How many games Recently played holds.
const RECENTS: usize = 12;

/// The game Home is about: running, else the last played, else the library's first.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Hero {
    pub host: u64,
    pub app: u32,
    pub title: String,
}

/// What Home shows, gathered once a frame: the chrome needs the hero before the page
/// is drawn.
pub(super) struct HomeData {
    /// The merged library: Home shows what of it is not hidden.
    pub library: std::rc::Rc<console::Merged>,
    pub slices: std::rc::Rc<console::HomeSlices>,
    pub hero: Option<Hero>,
}

impl Launcher {
    /// Only a visible, unambiguous target may start an idle check.
    pub fn rate_check_target(&self) -> Option<(u64, Option<i32>)> {
        match self.screen {
            Screen::Apps(host) if self.work_host != Some(host) => Some((host, self.focused_app())),
            Screen::HostDetails(host) => Some((host, None)),
            Screen::Game { host, app } => Some((host, Some(app.try_into().ok()?))),
            Screen::Home => {
                if let Some(key) = self.focused_key.as_deref() {
                    let mut parts = key.split(':');
                    if matches!(parts.next(), Some("continue" | "recent" | "favourite")) {
                        return Some((
                            parts.next()?.parse().ok()?,
                            Some(parts.next()?.parse().ok()?),
                        ));
                    }
                    // A shelf of merged copies may not have a single known PC yet.
                    if key.contains(":game:") {
                        return None;
                    }
                }
                let game = self.hero.as_ref()?;
                Some((game.host, Some(game.app.try_into().ok()?)))
            }
            _ => None,
        }
    }
}

impl HomeData {
    pub(super) fn gather(launcher: &Launcher, sources: &[Source<'_>]) -> Self {
        let library = launcher.library.get(sources, &launcher.hidden_games);
        let entries = library.shown();
        let slices = launcher.library.home_slices(
            sources,
            &launcher.recents,
            &launcher.favourites,
            &launcher.hidden_games,
            RECENTS,
        );
        // A stage may turn to the game the player is at.
        let followed = launcher.follow.shown.clone().filter(|game| {
            library.shown_entry_for(game.host, game.app).is_some()
                || launcher.art_is_page()
                    && slices
                        .playing
                        .iter()
                        .any(|p| p.host == game.host && p.app_id == game.app)
        });
        let hero = followed.or_else(|| Self::to_continue(&slices, entries));
        Self {
            library,
            slices,
            hero,
        }
    }

    /// The game to go on with: what runs, else the last played, else the library's first.
    fn to_continue(slices: &console::HomeSlices, entries: &[console::Entry]) -> Option<Hero> {
        slices
            .playing
            .first()
            .map(|p| Hero {
                host: p.host,
                app: p.app_id,
                title: p.title.clone(),
            })
            .or_else(|| {
                slices.recent.first().map(|r| Hero {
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
            })
    }
}

/// The favourites that have their star in all games, by the key of the game.
type Stars<'a> = std::collections::HashMap<&'a str, &'a crate::config::Favourite>;

/// How a part of the library stands on Home.
struct Stands<'a> {
    stars: &'a Stars<'a>,
    /// A look's row of all games.
    all: bool,
    /// The games over a grid of all games.
    over: Option<&'a [CoverItem<'a>]>,
    /// The groups of that grid before and after this one.
    beside: [Option<&'a CachedHomeRow>; 2],
    /// It has the page's View button.
    view: bool,
    gap: f32,
}

/// Memoized Home shelf projection keyed on library generation, view settings, and recents.
struct CachedHomeRow {
    kind: console::RowKind,
    filter: console::LibraryFilter,
    key: String,
    /// Indices into `library.shown()`.
    game_indices: Vec<usize>,
}

impl CachedHomeRow {
    /// The focus key of its game `n`.
    fn cover(&self, entries: &[console::Entry], n: usize) -> String {
        format!("{}:game:{}", self.key, entries[self.game_indices[n]].key)
    }
}

struct HomeRowsCache {
    library_gen: u64,
    home_group: HomeGroup,
    home_sort: crate::config::HomeSort,
    home_order: HomeOrder,
    recents: Vec<crate::config::Recent>,
    rows: Vec<CachedHomeRow>,
}

fn cached_home_rows(
    ctx: &egui::Context,
    library: &console::Merged,
    sources: &[Source<'_>],
    sort: console::Sort,
    recents: &[crate::config::Recent],
    group: HomeGroup,
) -> std::sync::Arc<HomeRowsCache> {
    let cache_id = Id::unique("home-rows-cache");
    let lib_gen = library.generation();
    if let Some(hit) = ctx.data(|d| d.get_temp::<std::sync::Arc<HomeRowsCache>>(cache_id))
        && hit.library_gen == lib_gen
        && hit.home_group == group
        && hit.home_sort == sort.by
        && hit.home_order == sort.order
        && hit.recents.as_slice() == recents
    {
        return hit;
    }
    let entries = library.shown();
    let shown_group = console::shown_group(group, entries);
    let played = console::Played { sources, recents };
    let built = console::home_rows(entries, shown_group, sort.available(entries), played);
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
        home_group: group,
        home_sort: sort.by,
        home_order: sort.order,
        recents: recents.to_vec(),
        rows,
    });
    ctx.data_mut(|d| d.insert_temp(cache_id, std::sync::Arc::clone(&fresh)));
    fresh
}

fn list_grid(ui: &Ui, plugin: bool) -> CoverGrid {
    let room = ui.available_width();
    let two = plugin && ui.ctx().content_rect().width() >= 1100. && room >= 960.;
    CoverGrid {
        columns: if two { 2 } else { 1 },
        width: if two {
            (room - 24.) / 2.
        } else if plugin {
            room
        } else {
            room.min(LIST_MAX_W)
        },
        gap: if two { 24. } else { 0. },
        row_gap: 0.,
    }
}

/// Keep each line in its own column, including the last odd item.
fn list_pair(
    ui: &mut Ui,
    grid: CoverGrid,
    items: std::ops::Range<usize>,
    mut draw: impl FnMut(&mut Ui, usize),
) {
    if grid.columns == 1 {
        ui.set_max_width(grid.width);
        draw(ui, items.start);
        return;
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = grid.gap;
        for i in items {
            ui.allocate_ui_with_layout(
                vec2(grid.width, list_height()),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(grid.width);
                    draw(ui, i);
                },
            );
        }
    });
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
        let to_top = self.chrome_to_top();
        let mut first = true;
        self.back_to_cover();
        self.docked_stage(ui, view, sources, &data, &mut first, commands);
        self.page_scrolled = stage_scroll(ui, "home", to_top, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let before = self.focused_key.clone();
            let top = ui.cursor().min;
            self.home_top(ui, view, sources, &data, &mut first, commands);
            // On a TV the stage comes back whole with the focus, not just the button that has it.
            let on_stage = |key: &str| key.starts_with("hero-");
            if self.tv
                && self.focused_key != before
                && self.focused_key.as_deref().is_some_and(on_stage)
            {
                ui.scroll_to_rect(Rect::from_min_size(top, Vec2::splat(1.0)), Some(Align::TOP));
            }
            self.home_shelves(ui, view, sources, &data, &mut first, commands);
            self.followed(ui.ctx());
            self.cover_play(ui, view, sources, commands);
        });
    }

    /// A look's one line for the game to continue, right over a phone's destinations: a thumb reaches it there, and the
    /// games have the page over it.
    fn docked_stage(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        data: &HomeData,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) {
        let ctx = ui.ctx().clone();
        let look = self.plugins.look.as_deref();
        let docks = data.hero.is_some() && look.is_some_and(|look| stage::docks(&ctx, look));
        let mut height = 0.0;
        if docks {
            // As high as it was last. A look or a size that is new here draws the frame again.
            let before = frame::dock(&ctx).max(1.0);
            let page = frame::page_rect(&ctx);
            let (left, right) = frame::margins(&ctx);
            let place = Rect::from_min_max(
                pos2(page.left() + left, page.bottom()),
                pos2(page.right() - right, page.bottom() + before),
            );
            ui.scope_builder(UiBuilder::new().max_rect(place), |ui| {
                // The focus on Play asks for it to be in view: a scroll area of its own takes that, or the page would scroll.
                egui::ScrollArea::neither()
                    .id_salt("home-dock")
                    .show(ui, |ui| {
                        let placed =
                            self.home_stage(ui, view, sources, data, true, first, commands);
                        height = placed.map_or(0.0, |placed| placed.stage.height());
                    });
            });
        }
        frame::set_dock(&ctx, height);
    }

    /// The stage, and what a PC or another device has to say under it.
    fn home_top(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        data: &HomeData,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) {
        // Where the window starts on the page, which scrolls.
        let top = ui.cursor().top();
        let docked = frame::dock(ui.ctx()) > 0.0;
        let staged = !docked
            && self
                .home_stage(ui, view, sources, data, false, first, commands)
                .is_some();
        if !staged {
            if docked || library_loading(self, view) {
                // The shelves take the stage's place under the bar until the first game is known.
                ui.add_space(
                    frame::bar_end(ui.ctx()) + crate::theme::plugin_metrics::gap(space::S),
                );
            } else {
                let _placed = self.no_games(ui, view, None, commands);
                #[cfg(test)]
                ui.data_mut(|d| d.insert_temp(hero::placed_id(), _placed));
            }
        }
        self.phone_row(ui, view, top);
        // A failed read stays on screen beside the last good data.
        for host in &view.hosts.list {
            if self.in_library(host)
                && let Some(error) = &host.native.error
            {
                ui.add_space(crate::theme::plugin_metrics::gap(space::S));
                ui.label(
                    RichText::new(format!("{}: {}", host.display_name(), tr(error))).color(ERROR),
                );
            }
        }
        // Down from the stage stops on what stands under it before it goes on to the shelves.
        let waits = |host: &Host| !host.waiting_to_pair().is_empty();
        self.walk.staged = false;
        if view.hosts.list.iter().any(waits) {
            self.below_stage(ui, Some("pairing-banner".into()));
        } else if self.setup_card_words(view).is_some() {
            self.below_stage(ui, Some("setup-card-dismiss".into()));
        } else if self.tip_shows(view) {
            self.below_stage(ui, Some("tip-main".into()));
        } else {
            self.walk.staged = staged;
        }
        let cards = ui.cursor().top();
        self.pairing_banner(ui, view);
        if self.setup_card(ui, view) {
            commands.push(Command::SaveSettings);
        }
        let more_below = self.tip_card(ui, view, commands);
        let cards = cards..=ui.cursor().top();
        let taken = cards.end() - cards.start();
        if self.art_is_page() && (taken - self.walk.cards).abs() > 0.5 {
            // The stage leaves them their place from its next picture on.
            ui.ctx()
                .request_discard("the cards under the stage changed their height");
        }
        self.walk.cards = taken;
        let on_card = ["pairing-banner", "setup-card-dismiss"]
            .into_iter()
            .chain(tip::KEYS)
            .any(|key| self.focused_key.as_deref() == Some(key));
        self.leaves_card = on_card
            && !more_below
            && ui
                .memory(|m| m.focused())
                .and_then(|id| ui.ctx().read_response(id))
                .is_some_and(|at| {
                    cards.contains(&at.rect.top()) && cards.contains(&at.rect.bottom())
                });
    }

    /// The first thing Down from the stage, or from a card under it, goes to: what egui finds below may be a
    /// heading or, from a wide window's end side, nothing at all.
    fn below_stage(&mut self, ui: &Ui, next: Option<String>) {
        // Under a line at the foot are the destinations.
        let docked = frame::dock(ui.ctx()) > 0.0;
        let on_stage = !docked && HeroActions::focused(ui.ctx()).is_some();
        if (on_stage || std::mem::take(&mut self.leaves_card))
            && next.is_some()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown))
        {
            ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            self.restore_key = next;
        }
    }

    fn home_shelves(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        data: &HomeData,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) {
        let HomeData {
            library,
            slices,
            hero,
        } = data;
        let ctx = ui.ctx().clone();
        let entries = library.shown();
        use nightjar_policy::plugin::Row;
        let recipe = self
            .plugins
            .look
            .as_ref()
            .map(|l| l.parts.home.rows.as_slice())
            .unwrap_or_default();
        let group = self.home_view().group;
        let home_rows = cached_home_rows(
            &ctx,
            library,
            sources,
            self.home_sort(),
            &self.recents,
            group,
        );
        let combine = recipe.contains(&Row::Yours);
        // A shelf has one focus key. Keep its first occurrence, in the file's order.
        let original = [Row::Recent, Row::Favourites, Row::Stores];
        let mut order = [Row::Stores; 6];
        let mut len = 0;
        for &kind in recipe {
            if !order[..len].contains(&kind) {
                order[len] = kind;
                len += 1;
            }
        }
        let order = if len == 0 {
            &original[..]
        } else {
            &order[..len]
        };
        let rows = &home_rows.rows;
        let loading = library_loading(self, view);
        // Keep the original PC for each recent, even if another PC has the same game.
        let entry_for = |host: u64, app: u32| library.shown_entry_for(host, app);
        self.walk.over = self.over_row(&ctx, data);
        if self.art_is_page() {
            self.art_page_rows(ui, view, sources, data, &home_rows, first, commands);
            return;
        }
        let mut starred: Vec<_> = slices
            .starred
            .iter()
            .map(|item| CoverItem::starred(item, library))
            .collect();
        let mut recent: Vec<CoverItem<'_>> = slices
            .playing
            .iter()
            .map(|p| ("continue", p.host, p.app_id, &p.title, Some(p.playing)))
            .chain(
                slices
                    .recent
                    .iter()
                    .map(|r| ("recent", r.host, r.app_id, &r.title, None)),
            )
            .map(|(shelf, host, app, title, playing)| {
                let entry = entry_for(host, app);
                let key = format!("{shelf}:{host}:{app}");
                CoverItem {
                    host,
                    app,
                    title,
                    entry,
                    this_copy: true,
                    badge: match playing {
                        Some(console::Playing::Running) => Badge::Running,
                        Some(console::Playing::Suspended) => Badge::Suspended,
                        None => entry
                            .and_then(|e| copy_update(e, host, app))
                            .map_or(Badge::None, Badge::Update),
                    },
                    game: entry.map_or_else(|| key.clone(), |e| e.key.clone()),
                    key,
                    star: None,
                }
            })
            .collect();
        let mut stars = Stars::new();
        if combine {
            // They have no row of their own: their stars say which they are.
            stars.extend(
                starred
                    .iter()
                    .filter_map(|item| Some((item.entry?.key.as_str(), item.star?))),
            );
            let played = |item: &CoverItem<'_>| {
                let entry = item.entry?;
                console::last_played(entry, sources, &self.recents)
            };
            recent = yours::one_row(recent, std::mem::take(&mut starred), played);
            self.keep_row_focus(ui, &mut recent);
        }
        let first_library = || {
            let row = rows.first()?;
            let entry = &entries[*row.game_indices.first()?];
            Some(format!("{}:game:{}", row.key, entry.key))
        };
        let next = order.iter().find_map(|kind| match kind {
            Row::Recent | Row::Yours => recent.first().map(|item| item.key.clone()),
            Row::Favourites => starred.first().map(|item| item.key.clone()),
            _ => first_library(),
        });
        // Back to the game they came from, while it is still in the first row.
        let came = self.walk.came.clone().filter(|came| {
            ui.input(|i| i.key_pressed(Key::ArrowDown))
                && order
                    .iter()
                    .find_map(|kind| match kind {
                        Row::Recent | Row::Yours => {
                            (!recent.is_empty()).then(|| recent.iter().any(|i| i.key == *came))
                        }
                        Row::Favourites => {
                            (!starred.is_empty()).then(|| starred.iter().any(|i| i.key == *came))
                        }
                        _ => rows.first().map(|row| {
                            came.strip_prefix(row.key.as_str())
                                .and_then(|rest| rest.strip_prefix(":game:"))
                                .is_some_and(|game| {
                                    row.game_indices.iter().any(|&i| entries[i].key == game)
                                })
                        }),
                    })
                    .unwrap_or(false)
        });
        self.below_stage(ui, came.or(next));
        self.walk.led = false;
        let slim = self.slims(&ctx);
        let mut gap = shelves::shelf_gap(&ctx, hero.is_some() || !loading);
        let below = shelves::shelf_gap(&ctx, false);
        let mut view_placed = false;
        // The row that was drawn last.
        let mut over = None;
        for kind in order {
            let (key, name, items) = match kind {
                Row::Recent => ("recent", tr("Recently played"), &recent),
                Row::Yours => (
                    "recent",
                    tr(nightjar_desktop_config::plugin_text::YOURS),
                    &recent,
                ),
                Row::Favourites => ("favourites", tr("Favourites"), &starred),
                Row::Stores | Row::All | Row::Library => {
                    let grid = self.home_layout() == HomeLayout::Grid;
                    let all = *kind == Row::All;
                    for (n, row) in rows.iter().enumerate() {
                        let groups = if grid && all { &rows[..] } else { &[] };
                        let stands = Stands {
                            stars: &stars,
                            all,
                            over: over.take().filter(|_| grid && all),
                            beside: [groups.get(n.wrapping_sub(1)), groups.get(n + 1)],
                            view: !view_placed,
                            gap,
                        };
                        let draw = || {
                            self.library_row(
                                ui, view, sources, entries, row, stands, first, commands,
                            )
                        };
                        if grid {
                            in_grid(draw)
                        } else {
                            draw()
                        }
                        view_placed = true;
                        gap = below;
                    }
                    continue;
                }
            };
            if items.is_empty() {
                continue;
            }
            // On a TV and a phone held sideways all games stand right under it, with a heading that opens them and has View.
            let plain = (self.tv && self.stage_is_center() || slim) && *kind == Row::Yours;
            let heading = Heading {
                key,
                name,
                count: items.len(),
                filter: console::LibraryFilter::All,
                said: format!("{name}, {}", trf("All games, {}", &[&entries.len()])),
                view: self.plugins.look.is_some() && !view_placed && !plain,
                plain,
            };
            view_placed |= heading.view;
            self.shelf(
                ui,
                view,
                sources,
                heading,
                Items::Shelf(items),
                gap,
                first,
                commands,
            );
            over = Some(items.as_slice());
            gap = below;
        }
        if entries.is_empty() && loading {
            ui.add_space(gap + 12.0);
            loading_covers(ui, tr("Loading the games…"), 1, self.shelf_cover(&ctx));
        }
    }

    /// [`stage::slims`], of the look that is on.
    pub(super) fn slims(&self, ctx: &egui::Context) -> bool {
        let look = self.plugins.look.as_deref();
        look.is_some_and(|look| stage::slims(ctx, look))
    }

    /// The grid of a look's pages: its shelves, the library and a search stand in the same columns.
    pub(super) fn look_cells(&self, ctx: &egui::Context) -> Option<nightjar_policy::plugin::Cells> {
        crate::theme::plugin::active()?;
        let look = self.plugins.look.as_deref()?;
        Some(stage::cells(ctx, look, self.home_view().size.scale()))
    }

    /// The width of a cover on a shelf, at the player's size for covers.
    fn shelf_cover(&self, ctx: &egui::Context) -> f32 {
        if let Some(cells) = self.look_cells(ctx) {
            return cells.shelf.floor();
        }
        let width = shelves::cover_width(ctx);
        let scale = self.home_view().size.scale();
        let Some(room) = shelves::low_room(ctx) else {
            return (width * scale).round();
        };
        // Size every shelf alike, independent of which game's title the stage follows.
        let fits = ((room - stage::low_height(ctx)) * t::COVER_ASPECT).floor();
        if Form::of(ctx) == Form::Handheld {
            // A larger size is the player's choice, whose shelf scrolls into view.
            (width.min(fits.max(shelves::LOW_COVER)) * scale).round()
        } else {
            (width * scale).round().min(fits.max(72.0))
        }
    }

    /// Between a shelf's covers. Where a look's shelf has whole columns, the last one ends at the page's margin like a grid's.
    fn shelf_gap(&self, ui: &Ui, width: f32) -> f32 {
        let Some(cells) = self.look_cells(ui.ctx()) else {
            return shelves::gap();
        };
        let columns = f32::from(cells.columns);
        if columns < 2.0 || (cells.shelf - cells.width).abs() > 0.01 {
            return shelves::gap();
        }
        (ui.available_width() - width * columns) / (columns - 1.0)
    }

    /// Covers side by side under their heading.
    #[allow(clippy::too_many_arguments)]
    fn shelf(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        heading: Heading<'_>,
        items: Items<'_>,
        gap: f32,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) {
        let before = self.focused_key.clone();
        let id = Id::unique(("shelf", heading.key));
        let (name, leads) = (heading.key, self.leads());
        let under_stage = leads && self.walk.staged;
        self.walk_heading(ui, name, heading.view, leads, None);
        let named = !heading.name.is_empty();
        let (strip, ordinary) = match &items {
            Items::Shelf(games) => (None, *games),
            Items::Strip(..) => (self.strip(ui.ctx()), &[][..]),
        };
        if named {
            self.shelf_heading(ui, heading, gap);
        }
        let list = self.plugins.look.is_some()
            && self.home_layout() == HomeLayout::List
            && name == "favourites";
        let line = walk::Line {
            heading: name,
            leads,
            grid: false,
            back: None,
            next: None,
            count: items.len(),
            columns: if list {
                list_grid(ui, true).columns
            } else {
                items.len()
            },
        };
        let lines = match strip {
            Some(strip) if !named => usize::from(strip.lines.max(1)),
            _ => 1,
        };
        self.walk_games(
            ui,
            &line,
            lines,
            |key| items.position(key),
            |n| items.key(n).to_owned(),
        );
        let top = ui.cursor().top() - if named { shelves::HEAD_H } else { 0.0 };
        let (width, caption) = match strip.filter(|_| !list) {
            Some(strip) => (strip.cover, Caption::NONE),
            None => {
                let width = self.shelf_cover(ui.ctx());
                let caption = Caption::for_row(ordinary.iter().map(|item| item.badge), width);
                (width, caption)
            }
        };
        let wants_first = std::mem::take(first);
        let mut pinned = Vec::new();
        for key in [&self.restore_key, &self.walk.sent, &self.focused_key]
            .into_iter()
            .flatten()
        {
            push_pinned_row(&mut pinned, items.position(key));
        }
        let mut unstarred = None;
        if list {
            let grid = list_grid(ui, true);
            let now = hero::unix_now();
            for row in &mut pinned {
                *row /= grid.columns;
            }
            ui.push_id(id, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                draw_culled_rows(
                    ui,
                    grid.rows(items.len()),
                    |_| list_height(),
                    &pinned,
                    |ui, line| {
                        let was = self.focused_key.clone();
                        list_pair(ui, grid, grid.row(line, items.len()), |ui, n| {
                            let line = ordinary[n]
                                .entry
                                .map(|e| {
                                    let played = console::last_played(e, sources, &self.recents);
                                    console::list_line(e, played, now)
                                })
                                .unwrap_or_default();
                            if self.game_card(
                                ui,
                                view,
                                &ordinary[n],
                                caption,
                                grid.width,
                                Some(&line),
                                wants_first && n == 0,
                                commands,
                            ) {
                                unstarred = Some(n);
                            }
                        });
                        self.centre_line(ui, was.as_deref(), (line == 0).then_some(top));
                    },
                );
            });
        } else {
            let gap = if strip.is_some() {
                shelves::gap()
            } else {
                self.shelf_gap(ui, width)
            };
            let (row, whole) = shelves::row_of_covers(
                ui,
                id,
                (items.len(), lines),
                (width, caption),
                gap,
                &pinned,
                |ui, n| {
                    let takes = wants_first && n == 0;
                    if items.draw(n, |item| {
                        self.game_cover(ui, view, item, caption, width, takes, commands)
                    }) {
                        unstarred = Some(n);
                    }
                },
            );
            // A finger moves a shelf, not the focus: the game it brings to the start of the row is the one it is at.
            let swiped = id.with("whole");
            let last = ui.data_mut(|d| std::mem::replace(d.get_temp_mut_or(swiped, whole), whole));
            if ui.input(|i| i.pointer.is_decidedly_dragging()) {
                self.pressed.tapped = false;
            }
            if last != whole
                && !self.pressed.tapped
                && self.stage_follows()
                && safe_area::is_touch_device(ui.ctx())
            {
                self.follow.swiped = (whole < items.len()).then(|| items.key(whole).to_owned());
                ui.ctx().request_repaint();
            }
            self.follow_shelf(ui, before.as_deref(), row.with_min_y(top), under_stage);
        }
        // The focus moves to the next favourite (else the one before), not back to the top. In Your games the card may stay.
        if let Some(n) = unstarred.filter(|_| name == "favourites") {
            self.restore_key =
                console::neighbour(items.len(), n).map(|near| items.key(near).to_owned());
            self.focus_screen = true;
        }
        frame::ends_in_names(ui.ctx(), !list && strip.is_none());
    }

    /// A part of the library: a shelf, or with the player's own layout a grid or a list of all of it.
    #[allow(clippy::too_many_arguments)]
    fn library_row(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        entries: &[console::Entry],
        row: &CachedHomeRow,
        stands: Stands<'_>,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) {
        let count = row.game_indices.len();
        let name = match &row.kind {
            console::RowKind::Store { name, .. } => name.as_str(),
            console::RowKind::Games => tr("Games"),
            console::RowKind::Other => tr("Other apps"),
            console::RowKind::Library if stands.all => tr("All games"),
            console::RowKind::Library => tr("Library"),
            console::RowKind::Collection { name } => name.as_str(),
            console::RowKind::NoCollection => tr("No collection"),
            console::RowKind::Installed => tr("Installed"),
            console::RowKind::NotInstalled => tr("Not installed"),
        };
        let said = match &row.kind {
            console::RowKind::Store { name, .. } | console::RowKind::Collection { name } => {
                trf("All {} games, {}", &[name, &count])
            }
            console::RowKind::Other => trf("All other apps, {}", &[&count]),
            _ => trf("All games, {}", &[&count]),
        };
        let heading = Heading {
            key: &row.key,
            name,
            count,
            filter: row.filter.clone(),
            said,
            view: stands.view,
            plain: false,
        };
        let mut gap = stands.gap;
        if self.tv && stands.over.is_some() {
            gap = gap.max(shelves::below_the_window(ui));
        }
        let games = || row.game_indices.iter().map(move |&idx| &entries[idx]);
        if self.home_layout() == HomeLayout::Rows {
            let items: Vec<CoverItem<'_>> = games()
                .map(|entry| CoverItem {
                    star: stands.stars.get(entry.key.as_str()).copied(),
                    ..CoverItem::of(entry, format!("{}:game:{}", row.key, entry.key))
                })
                .collect();
            self.shelf(
                ui,
                view,
                sources,
                heading,
                Items::Shelf(&items),
                gap,
                first,
                commands,
            );
            return;
        }
        let before = self.focused_key.clone();
        let leads = self.leads();
        let list = self.home_layout() == HomeLayout::List;
        let grid = if list {
            list_grid(ui, self.plugins.look.is_some())
        } else {
            CoverGrid::on(ui, self.grid_cover(ui.ctx()))
        };
        let position = |key: &str| {
            let game = key.strip_prefix(row.key.as_str())?.strip_prefix(":game:")?;
            games().position(|entry| entry.key == game)
        };
        let walks = self.arrow(ui).is_some();
        let at = self.walk.at(&self.focused_key).filter(|_| walks);
        if let Some(at) = at.and_then(position) {
            self.walk.column = at % grid.columns;
        }
        let column = self.walk.column;
        // The same column in the last line of the group over this one, and in the first line of the next.
        let [above, below] = stands.beside.map(|group| group.filter(|_| walks));
        let above = above.and_then(|group| {
            let last = group.game_indices.len().checked_sub(1)?;
            let line = last / grid.columns * grid.columns;
            Some(group.cover(entries, (line + column).min(last)))
        });
        let below = below.and_then(|group| {
            let last = group.game_indices.len().checked_sub(1)?;
            Some(group.cover(entries, column.min(last)))
        });
        // The game they left for the grid may be gone from the row, and a pointer or a finger comes here without one.
        let back = match stands.over.filter(|_| walks) {
            Some(over) => self
                .walk
                .left_in(over)
                .or_else(|| over.first().map(|item| item.key.clone())),
            None => above,
        };
        self.walk_heading(ui, &row.key, heading.view, leads, back.as_deref());
        self.shelf_heading(ui, heading, gap);
        let head = ui.cursor().top() - shelves::HEAD_H;
        let line = walk::Line {
            heading: &row.key,
            leads,
            grid: stands.all && !list,
            back: back.as_deref(),
            next: below.as_deref(),
            count,
            columns: grid.columns,
        };
        let key = |n: usize| row.cover(entries, n);
        self.walk_games(ui, &line, 1, position, key);
        if let Some(over) = stands.over {
            self.walk_into_grid(ui, over, grid, count, key);
        }
        let caption = |line: usize| {
            let shown = &row.game_indices[grid.row(line, count)];
            Caption::for_row(shown.iter().map(|&idx| badge_of(&entries[idx])), grid.width)
        };
        let height = |line: usize| {
            if list {
                list_height()
            } else {
                cover_height(grid.width) + caption(line).height()
            }
        };
        let lines = grid.rows(count);
        let wants_first = std::mem::take(first);
        let mut pinned = Vec::with_capacity(3);
        if wants_first && self.focus_screen && self.restore_key.is_none() && lines > 0 {
            push_pinned_row(&mut pinned, Some(0));
        }
        for wanted in [&self.restore_key, &self.walk.sent, &self.focused_key]
            .into_iter()
            .flatten()
        {
            push_pinned_row(&mut pinned, position(wanted).map(|at| at / grid.columns));
        }
        let now = hero::unix_now();
        ui.push_id(&row.key, |ui| {
            if list && grid.columns == 1 {
                ui.set_max_width(grid.width);
            }
            ui.spacing_mut().item_spacing.y = grid.row_gap;
            draw_culled_rows(ui, lines, height, &pinned, |ui, line| {
                let shown = &row.game_indices[grid.row(line, count)];
                // The first line answers for the heading over it, too.
                let was = match line {
                    0 => before.clone(),
                    _ => self.focused_key.clone(),
                };
                if list {
                    list_pair(ui, grid, 0..shown.len(), |ui, n| {
                        let entry = &entries[shown[n]];
                        let played = console::last_played(entry, sources, &self.recents);
                        let words = console::list_line(entry, played, now);
                        let takes = wants_first && line == 0 && n == 0;
                        self.library_line(ui, view, &row.key, entry, &words, takes, commands);
                    });
                    self.centre_line(ui, was.as_deref(), (line == 0).then_some(head));
                    return;
                }
                let caption = caption(line);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = grid.gap;
                    for (n, &idx) in shown.iter().enumerate() {
                        let entry = &entries[idx];
                        let key = format!("{}:game:{}", row.key, entry.key);
                        let item = CoverItem {
                            star: stands.stars.get(entry.key.as_str()).copied(),
                            ..CoverItem::of(entry, key)
                        };
                        let takes = wants_first && line == 0 && n == 0;
                        let width = grid.width;
                        self.game_cover(ui, view, &item, caption, width, takes, commands);
                    }
                });
                if line == 0 && stands.over.is_some() {
                    self.lift_line(ui, was.as_deref(), head - stands.gap);
                } else {
                    self.centre_line(ui, was.as_deref(), (line == 0).then_some(head));
                }
            });
        });
        frame::ends_in_names(ui.ctx(), !list);
    }

    /// A game as a cover on a shelf or in a grid: pressing it opens its page, its menu offers the rest. True
    /// when Delete took its star off.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn game_cover(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        item: &CoverItem<'_>,
        caption: Caption,
        width: f32,
        first: bool,
        commands: &mut Vec<Command>,
    ) -> bool {
        self.game_card(ui, view, item, caption, width, None, first, commands)
    }

    #[allow(clippy::too_many_arguments)]
    fn game_card(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        item: &CoverItem<'_>,
        caption: Caption,
        width: f32,
        words: Option<&str>,
        first: bool,
        commands: &mut Vec<Command>,
    ) -> bool {
        // Every tile uses a small picture of its own: its cover, a wide one its wide art where the game has some.
        // Focusing a game only loads a large picture for the stage.
        let list = words.is_some();
        let offered = view.hosts.art_offered();
        let pc = view.hosts.get(item.host).filter(|_| !list && wide_cards());
        let (wide, request) = pc
            .map(|pc| pc.card_picture(item.app as i32, offered))
            .unwrap_or_default();
        let cover = item.cover(view.hosts).filter(|_| wide.is_none());
        let art = wide.or_else(|| shown_cover_art(view, cover?.host, cover?.app, true));
        let (host, app) = cover.map_or((item.host, item.app), |c| (c.host, c.app));
        let kind = if wide.is_some() {
            "card-in"
        } else {
            "cover-in"
        };
        let id = Id::unique((kind, host, app));
        let (key, badge) = (&item.key, item.badge);
        let response = if let Some(line) = words {
            list_row(ui, key, id, item.title, line, art, badge)
        } else {
            let starred = item.star.is_some() && !item.key.starts_with("favourite:");
            poster(ui, key, id, item.title, art, badge, starred, caption, width)
        };
        if ui.is_rect_visible(response.rect) {
            if pc.is_some() {
                crate::hosts_model::card_shown(ui.ctx(), width);
            }
            if wide.is_none() {
                let own = cover.is_some_and(|c| c.own);
                request_listed_cover(ui, view, host, app, own, commands);
            }
            if let Some(version) = request {
                commands.push(Command::RequestCardArt {
                    host: item.host,
                    app: item.app as i32,
                    version: version.to_owned(),
                });
            }
        }
        self.focus_card(&response, &item.key, &item.game, first);
        self.follow(&response, &item.key, item.host, item.app, item.title);
        let image = Rect::from_min_size(response.rect.min, vec2(width, caption.cover(width)));
        if caption.lines == 0 && !list && !response.has_focus() && self.is_named(item) {
            let r = f32::from(crate::theme::plugin::active().map_or(0, |look| look.shape.cover));
            let mut ring = Vec::new();
            let ink = *ON_SURFACE;
            glass::rim(&mut ring, ui.ctx(), image, r, 2.0, &|_| ink);
            ui.painter().extend(ring);
        }
        let dots = if list {
            None
        } else {
            cover_dots(ui, &response, image)
        };
        let plays = !list && self.press_plays();
        if plays {
            let shown = ui
                .data(|d| d.get_temp::<Rect>(response.id.with("shown")))
                .unwrap_or(image);
            self.drew_cover(&response, &item.key, shown);
            if response.clicked() {
                self.press_game(&response, ui, item, shown);
            }
        } else if response.clicked() {
            if !list {
                stage::selected(ui.ctx(), item.host, item.app, image);
            }
            self.open(Screen::Game {
                host: item.host,
                app: item.app,
            });
        }
        let star = item
            .star
            .filter(|_| response.has_focus() && unstar_pressed(ui));
        if let Some(star) = star {
            commands.push(Command::ToggleFavourite(star.clone()));
        }
        let does = if plays { en("Play") } else { en("Open") };
        if let Some(anchor) = menu_request_going(ui, &response, dots.as_ref(), does) {
            let game = GameTarget::Library {
                app: item.app,
                favourite: item.star.is_some(),
            };
            let menu = Dialog::GameMenu {
                host: item.host,
                game,
            };
            self.open_menu(menu, anchor, item.key.clone());
        }
        star.is_some()
    }
}

/// Whether a copy of a game has a cover to show: its PC's, or a picture chosen on this device.
fn has_cover(hosts: &Hosts, copy: &console::Copy) -> bool {
    let chosen = |pc: &Host| pc.chosen_art(copy.app_id as i32).is_some();
    copy.has_cover || hosts.get(copy.host).is_some_and(chosen)
}

/// The copy of a game whose cover stands for it.
#[derive(Clone, Copy)]
pub(super) struct CoverCopy {
    pub host: u64,
    pub app: u32,
    /// Whether the cover is its own ([`has_cover`]), not one that was looked up.
    pub own: bool,
}

/// The copy whose cover stands for a game, if one has a cover. One that was looked up only stands in where
/// no copy has its own.
pub(super) fn cover_of(hosts: &Hosts, entry: &console::Entry) -> Option<CoverCopy> {
    let found = |c: &console::Copy| {
        let pc = hosts.get(c.host);
        pc.is_some_and(|pc| pc.found_cover(c.app_id as i32))
    };
    let own = entry.cover_among(|copy| has_cover(hosts, copy));
    own.or_else(|| entry.cover_among(found)).map(|c| CoverCopy {
        host: c.host,
        app: c.app_id,
        own: own.is_some(),
    })
}

/// What the store of a game's copy on `host` has to finish first.
fn copy_update(entry: &console::Entry, host: u64, app: u32) -> Option<console::UpdateLine> {
    let own = |c: &&console::Copy| c.host == host && c.app_id == app;
    let copy = entry.copies.iter().find(own)?;
    copy.update.filter(|_| !entry.running())
}

/// A game on a shelf or in a grid.
pub(super) struct CoverItem<'a> {
    /// The copy it opens.
    pub host: u64,
    pub app: u32,
    pub title: &'a str,
    /// The game in the library, whose cover it shows, if it is still there.
    pub entry: Option<&'a console::Entry>,
    /// Whether it stands for the very copy it opens, whose cover then comes first.
    pub this_copy: bool,
    pub badge: Badge,
    /// Its focus key on this page.
    pub key: String,
    /// The game it is, on every shelf the same: the focus moves on when Hide takes it.
    pub game: String,
    /// The favourite it stands for on the favourites' shelf and in Your games, where Delete takes the star off.
    pub star: Option<&'a crate::config::Favourite>,
}

impl<'a> CoverItem<'a> {
    fn starred(item: &'a console::Starred, library: &'a console::Merged) -> Self {
        let key = favourite_key(item);
        let entry = library.shown_entry_for(item.host, item.app_id);
        CoverItem {
            host: item.host,
            app: item.app_id,
            title: &item.title,
            entry,
            this_copy: true,
            badge: entry.map_or(Badge::None, badge_of),
            game: entry.map_or_else(|| key.clone(), |e| e.key.clone()),
            key,
            star: Some(&item.favourite),
        }
    }

    pub(super) fn of(entry: &'a console::Entry, key: String) -> Self {
        let best = entry.best();
        Self {
            host: best.host,
            app: best.app_id,
            title: &entry.title,
            entry: Some(entry),
            this_copy: false,
            badge: badge_of(entry),
            key,
            game: entry.key.clone(),
            star: None,
        }
    }

    /// The copy its art is from, if one has any. Worked out for a card that is drawn: a shelf can hold
    /// thousands of games.
    fn cover(&self, hosts: &Hosts) -> Option<CoverCopy> {
        let entry = self.entry?;
        let (host, app) = (self.host, self.app);
        let is_own = |c: &console::Copy| (c.host, c.app_id) == (host, app) && has_cover(hosts, c);
        if self.this_copy && entry.copies.iter().any(is_own) {
            let own = true;
            return Some(CoverCopy { host, app, own });
        }
        cover_of(hosts, entry)
    }
}

/// How a game of the merged library stands on its PCs.
pub(super) fn badge_of(entry: &console::Entry) -> Badge {
    if entry.running() {
        Badge::Running
    } else if entry.installed() {
        entry.update().map_or(Badge::None, Badge::Update)
    } else {
        Badge::NotInstalled
    }
}

mod actions;
