//! Home where a game's artwork is the page: one row of small covers at its foot, and the line that says which games it holds and in
//! what order. The page names the game the player is at, so nothing under the covers does.

use super::*;
pub(super) mod items;
use crate::ui::chrome::ICON_OVERHANG;
use nightjar_policy::plugin::Strip;

const ALL: &str = "home-all";
const FAVOURITES: &str = "home-favourites";
const EVERYTHING: &str = "home-everything";
const VIEW: &str = "home-view";

/// The room a word of the choice takes at each side.
const WORD_PAD: f32 = 12.0;
const SIDE: f32 = t::SIZE_TOUCH_MIN;

fn font() -> egui::FontId {
    semibold(text::CONTROL)
}

impl Launcher {
    /// Whether the look's page is the artwork of a game.
    pub(super) fn art_is_page(&self) -> bool {
        self.plugins
            .look
            .as_ref()
            .is_some_and(|look| look.parts.art_is_page())
    }

    /// Whether Home's games are one row, which ends the page. The player can choose a grid, a list or groups instead.
    pub(super) fn one_row(&self) -> bool {
        let view = self.home_view();
        view.layout == HomeLayout::Rows && view.group == HomeGroup::None
    }

    pub(super) fn strip(&self, ctx: &egui::Context) -> Option<Strip> {
        let look = self
            .plugins
            .look
            .as_deref()
            .filter(|_| self.art_is_page())?;
        Some(stage::strip(ctx, look, self.home_view().size.scale()))
    }

    fn shows_favourites(&self, data: &HomeData) -> bool {
        self.one_row() && self.follow.favourites && !data.slices.starred.is_empty()
    }

    /// The choice's buttons, first to last. All games and Favourites are there once there is a favourite, and the way to all
    /// games as a page once the row is longer than the page is wide.
    fn choices(&self, ctx: &egui::Context, data: &HomeData) -> Vec<&'static str> {
        let Some(strip) = self.strip(ctx) else {
            return Vec::new();
        };
        let (left, right) = frame::margins(ctx);
        let width = ctx.content_rect().width() - left - right;
        let gap = shelves::gap();
        let fits = ((width + gap) / (strip.cover + gap) + 0.01).floor() * f32::from(strip.lines);
        let mut keys = Vec::new();
        if self.one_row() && !data.slices.starred.is_empty() {
            keys.extend([ALL, FAVOURITES]);
        }
        if data.library.shown().len() as f32 > fits {
            keys.push(EVERYTHING);
        }
        keys.push(VIEW);
        keys
    }

    fn choice_word(key: &str) -> Option<&'static str> {
        match key {
            ALL => Some(tr("All games")),
            FAVOURITES => Some(tr("Favourites")),
            _ => None,
        }
    }

    /// What the choice takes at the end of Play's line, where its last glyph ends with the page.
    pub(super) fn choice_width(&self, ui: &Ui, data: &HomeData) -> f32 {
        let keys = self.choices(ui.ctx(), data);
        let width = |key: &&str| {
            Self::choice_word(key).map_or(SIDE, |word| {
                (chrome::measure(ui, word, font()) + 2.0 * WORD_PAD).max(SIDE)
            })
        };
        (keys.iter().map(width).sum::<f32>() - ICON_OVERHANG).max(0.0)
    }

    /// The choice in `place`: its words first, its icons at the end. Where it has a line of its own the words start with the page.
    pub(super) fn choice(&mut self, ui: &mut Ui, place: Rect, data: &HomeData) {
        let keys = self.choices(ui.ctx(), data);
        let starred = self.shows_favourites(data);
        let own_line = self.strip(ui.ctx()).is_some_and(|strip| strip.line > 0.0);
        let icons = keys.iter().filter(|key| Self::choice_word(key).is_none());
        let mut icon = place.right() + ICON_OVERHANG - icons.count() as f32 * SIDE;
        let mut x = place.left() - if own_line { WORD_PAD } else { 0.0 };
        let mid = place.center().y;
        for key in keys {
            let Some(word) = Self::choice_word(key) else {
                let rect = Rect::from_min_size(pos2(icon, mid - SIDE / 2.0), Vec2::splat(SIDE));
                icon += SIDE;
                self.choice_icon(ui, rect, key);
                continue;
            };
            let on = (key == FAVOURITES) == starred;
            let room = if key == ALL {
                (icon - x - SIDE).max((icon - x) / 2.0)
            } else {
                icon - x
            };
            let width = (chrome::measure(ui, word, font()) + 2.0 * WORD_PAD)
                .max(SIDE)
                .min(room);
            let rect = Rect::from_min_size(pos2(x, mid - SIDE / 2.0), vec2(width, SIDE));
            x += width;
            if self.choice_button(ui, rect, key, word, on) && !on {
                self.follow.favourites = key == FAVOURITES;
                // The page turns to the first game of the row that comes.
                self.follow.shown = data
                    .slices
                    .starred
                    .first()
                    .filter(|_| !starred)
                    .map(|game| Hero {
                        host: game.host,
                        app: game.app_id,
                        title: game.title.clone(),
                    });
                self.walk.came = None;
                ui.ctx().request_repaint();
            }
        }
    }

    fn choice_button(&mut self, ui: &mut Ui, rect: Rect, key: &str, word: &str, on: bool) -> bool {
        let response = ui
            .interact(rect, Id::unique(key), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, word));
        let feel = glass::feel(ui.ctx(), &response, 1.0, 1.0);
        let lit = on || feel.hovered || feel.focused;
        let ink = if lit {
            *ON_SURFACE
        } else {
            *ON_SURFACE_VARIANT
        };
        let mut face = font();
        let available = rect.width() - 8.0;
        let width = chrome::measure(ui, word, face.clone());
        if width > available {
            face.size *= available.max(1.0) / width;
        }
        let word = ui.painter().layout_no_wrap(word.to_owned(), face, ink);
        let at = rect.center() - word.size() / 2.0;
        let size = word.size();
        ui.painter().galley(at, word, ink);
        if on {
            chrome::underline(ui, at, size, ink);
        }
        let inset = vec2(2.0, 5.0);
        let r = crate::theme::plugin_metrics::control_u8(radius::CONTROL);
        focus_ring(ui, rect.shrink2(inset), &response, r);
        self.focus_item(&response, key, false);
        response.clicked()
    }

    fn choice_icon(&mut self, ui: &mut Ui, rect: Rect, key: &str) {
        let (icon, said) = if key == VIEW {
            (Icon::Sliders, tr("View"))
        } else {
            (Icon::Grid, tr("Open library"))
        };
        let response = quiet_icon_inset(ui, rect, 4.0, Id::unique(key), icon, said, true);
        self.focus_item(&response, key, false);
        if !response.clicked() {
            return;
        }
        if key == VIEW {
            self.open_menu(Dialog::HomeView, Anchor::Below(rect), key.into());
        } else {
            self.library_filter = console::LibraryFilter::All;
            self.open(Screen::AllGames);
        }
    }

    /// What is over Play: the bar, and on a phone the row on top of the page.
    pub(super) fn over_play(&self, ctx: &egui::Context) -> String {
        if Form::of(ctx) == Form::Phone {
            "top-pc".into()
        } else {
            chrome::Place::Games.focus_key()
        }
    }

    /// The arrows between Play, the choice and the games, `below` being the game Down goes to. What egui finds nearest is another
    /// button for each width.
    fn walk_choice(&mut self, ui: &Ui, strip: &Strip, data: &HomeData, below: Option<String>) {
        let arrows = [
            Key::ArrowUp,
            Key::ArrowDown,
            Key::ArrowLeft,
            Key::ArrowRight,
        ];
        let Some(arrow) = ui.input(|i| {
            let pressed = |key: &Key| i.modifiers.is_none() && i.key_pressed(*key);
            arrows.into_iter().find(pressed)
        }) else {
            return;
        };
        if !matches!(self.dialog, Dialog::None) || ui.memory(|m| m.focused()).is_none() {
            return;
        }
        let Some(focused) = self.walk.at(&self.focused_key).map(str::to_owned) else {
            return;
        };
        let keys = self.choices(ui.ctx(), data);
        let own_line = strip.line > 0.0;
        let chosen = || self.chosen_key(&keys, data);
        let next = if let Some(at) = keys.iter().position(|key| *key == focused) {
            match arrow {
                Key::ArrowLeft if at > 0 => Some(keys[at - 1].to_owned()),
                Key::ArrowLeft if !own_line => Some("hero-options".into()),
                Key::ArrowRight => keys.get(at + 1).map(|key| (*key).to_owned()),
                Key::ArrowUp if own_line => Some("hero-play".into()),
                Key::ArrowUp => Some(self.over_play(ui.ctx())),
                Key::ArrowDown if below.is_none() => return,
                Key::ArrowDown => below,
                _ => None,
            }
        } else if matches!(
            focused.as_str(),
            "hero-play" | "hero-profile" | "hero-retry" | "hero-options"
        ) {
            match arrow {
                Key::ArrowRight
                    if focused == "hero-play"
                        && ui.ctx().read_response(Id::unique("hero-profile")).is_some() =>
                {
                    Some("hero-profile".into())
                }
                Key::ArrowLeft if focused == "hero-profile" => Some("hero-play".into()),
                Key::ArrowRight if focused == "hero-play" || focused == "hero-profile" => {
                    let retry = ui.ctx().read_response(Id::unique("hero-retry"));
                    Some(
                        if retry.is_some() {
                            "hero-retry"
                        } else {
                            "hero-options"
                        }
                        .into(),
                    )
                }
                Key::ArrowRight if focused == "hero-retry" => Some("hero-options".into()),
                Key::ArrowRight if focused == "hero-options" => {
                    (!own_line).then(|| keys[0].to_owned())
                }
                Key::ArrowDown if self.walk.staged && own_line => Some(chosen()),
                Key::ArrowDown if self.walk.staged && below.is_some() => below,
                Key::ArrowUp => Some(self.over_play(ui.ctx())),
                _ => return,
            }
        } else {
            return;
        };
        self.walk(ui, arrow, next);
    }

    fn chosen_key(&self, keys: &[&'static str], data: &HomeData) -> String {
        let wanted = if self.shows_favourites(data) {
            FAVOURITES
        } else {
            ALL
        };
        let key = keys.iter().find(|key| **key == wanted);
        (*key.unwrap_or(&keys[0])).to_owned()
    }

    /// Whether the page names the game of `item`.
    pub(super) fn is_named(&self, item: &CoverItem<'_>) -> bool {
        let Some(hero) = &self.hero else {
            return false;
        };
        let same = |host: u64, app: u32| host == hero.host && app == hero.app;
        same(item.host, item.app)
            || item
                .entry
                .is_some_and(|entry| entry.copies.iter().any(|c| same(c.host, c.app_id)))
    }

    /// The games of the page under its stage.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn art_page_rows(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        data: &HomeData,
        rows: &std::sync::Arc<HomeRowsCache>,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) {
        let ctx = ui.ctx().clone();
        let Some(strip) = self.strip(&ctx) else {
            return;
        };
        if data.library.shown().is_empty() && data.slices.playing.is_empty() {
            if library_loading(self, view) {
                loading_covers(ui, tr("Loading the games…"), 1, self.shelf_cover(&ctx));
            }
            return;
        }
        if strip.line > 0.0 {
            let width = ui.available_width();
            let (line, _) = ui.allocate_exact_size(vec2(width, strip.line), Sense::hover());
            self.choice(ui, line, data);
        }
        if !self.one_row() {
            self.art_page_groups(ui, view, sources, data, &rows.rows, &strip, first, commands);
            return;
        }
        let starred = self.shows_favourites(data);
        let index = items::Index::for_page(&mut self.walk.strip, rows, data, starred);
        let items = Items::Strip(&index, data);
        let key = if starred { "favourites" } else { "library" };
        let below = self
            .walk
            .came
            .as_deref()
            .and_then(|key| items.position(key))
            .or_else(|| self.hero.as_ref().and_then(|game| index.named(game)))
            .or_else(|| (items.len() > 0).then_some(0))
            .map(|n| items.key(n).to_owned());
        self.walk_choice(ui, &strip, data, below);
        self.walk.led = false;
        let heading = Heading {
            key,
            name: "",
            count: items.len(),
            filter: console::LibraryFilter::All,
            said: String::new(),
            view: false,
        };
        self.shelf(ui, view, sources, heading, items, 0.0, first, commands);
    }

    /// The player's own grid, list or groups: they go on below the first screen, under their headings.
    #[allow(clippy::too_many_arguments)]
    fn art_page_groups(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        data: &HomeData,
        rows: &[CachedHomeRow],
        strip: &Strip,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) {
        let entries = data.library.shown();
        let next = rows.first().and_then(|row| {
            let entry = &entries[*row.game_indices.first()?];
            Some(format!("{}:game:{}", row.key, entry.key))
        });
        let below = self.walk.came.clone().or(next);
        self.walk_choice(ui, strip, data, below);
        self.walk.led = false;
        let mut gap = 0.0;
        for row in rows {
            self.library_row(ui, view, sources, entries, row, false, gap, first, commands);
            gap = shelves::shelf_gap(ui.ctx(), false);
        }
    }

    /// The key of what stands right over the first row.
    pub(super) fn over_row(&self, ctx: &egui::Context, data: &HomeData) -> Option<String> {
        let strip = self.strip(ctx)?;
        Some(if strip.line > 0.0 {
            self.chosen_key(&self.choices(ctx, data), data)
        } else {
            "hero-play".into()
        })
    }
}
