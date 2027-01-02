//! What Home's stage says of the game at hand, and the buttons under it.

use super::*;
use crate::ui::launch_scene::front::Before;
use crate::ui::pcs::PcAction;
use crate::ui::stage::{Ask, Fit, Line, Offer, Placed, Stage, action_gap, icon_row, played_words};

/// How long the focus rests on a cover before a TV's stage turns to that game.
const REST: f64 = 0.3;

/// The same for a stage whose artwork is the ground of the whole page.
const GROUND_REST: f64 = 0.15;
/// A pointer faster than this, in points a second, is on its way across a game, not at it.
const PASSING: f32 = 400.0;

/// The game a stage follows the player to: a TV's, and one whose artwork is the ground of the whole page.
#[derive(Clone, Debug, Default)]
pub(in crate::ui) struct Follow {
    /// The game the player is at, and since when.
    next: Option<(Hero, f64)>,
    pub shown: Option<Hero>,
    /// The first whole cover of the shelf a finger moved last, by its focus key.
    pub swiped: Option<String>,
    /// The row under a stage at the foot of its artwork shows the favourites.
    pub favourites: bool,
    /// The player is at a game in this frame.
    here: bool,
}

/// What is known of a game beyond its name.
#[derive(Default)]
pub(in crate::ui) struct Known {
    pub store: String,
    pub genres: Vec<String>,
    pub year: Option<String>,
    pub minutes: Option<u64>,
    /// What its store has to finish first: the game's page says so.
    pub update: Option<console::UpdateLine>,
}

impl Known {
    pub(in crate::ui) fn of(
        game: &rubylight_native_api::library::Game,
        minutes: Option<u64>,
        hosts: &crate::hosts_model::Hosts,
    ) -> Self {
        let facts = Self::details(game, hosts);
        Self::with_facts(game, minutes, facts)
    }
    fn details<'a>(
        game: &rubylight_native_api::library::Game,
        hosts: &'a crate::hosts_model::Hosts,
    ) -> Option<&'a nightjar_policy::game_info::cache::Facts> {
        let store_ref = game
            .store
            .as_ref()
            .map(|s| (s.source.as_str(), s.id.as_str()));
        let looked_up = crate::hosts::game_of(&game.title, game.game_id.as_deref(), store_ref);
        let key = nightjar_policy::game_info::names::key(&looked_up.name, looked_up.steam);
        hosts.facts(&key)
    }
    fn with_facts(
        game: &rubylight_native_api::library::Game,
        minutes: Option<u64>,
        facts: Option<&nightjar_policy::game_info::cache::Facts>,
    ) -> Self {
        Self {
            store: game
                .store
                .as_ref()
                .map(|s| console::store_name(&s.source, &s.name))
                .unwrap_or_default(),
            genres: facts.map_or_else(Vec::new, |f| {
                let named = f.genres.iter().filter(|g| !g.is_empty());
                named.take(2).cloned().collect()
            }),
            year: facts.and_then(|f| f.release_year).map(|y| y.to_string()),
            minutes: minutes.or(game.playtime_minutes).filter(|&m| m > 0),
            update: None,
        }
    }
}

/// The parts of a line that say something, with a dot between them.
fn joined(parts: impl IntoIterator<Item = String>) -> Option<Line> {
    let said: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
    (!said.is_empty()).then(|| Line::new(said.join(" \u{b7} "), *ON_SURFACE_VARIANT))
}

/// The line over a game's title and the one under it. A game that runs says where, and its facts say the
/// rest; any other says where it is from and how long it was played. `recency` stands in for a play time
/// nobody counted.
pub(in crate::ui) fn game_lines(
    host: &Host,
    state: &PlayState,
    running: bool,
    known: Known,
    recency: String,
) -> (Option<Line>, Option<Line>) {
    let pc = host.display_name();
    let ink = *ON_SURFACE;
    let played = played_words(known.minutes);
    let says_state = if let Some(device) = &state.other_device {
        let words = if device.is_empty() {
            tr("Now playing on another device").to_owned()
        } else {
            trf("Playing on {}", &[device])
        };
        Some(Line::new(words, ink).dot(*OK))
    } else if running {
        Some(Line::new(trf("Running on {}", &[&pc]), ink).dot(*OK))
    } else {
        match super::super::pcs::pc_line_of(host) {
            line @ (pcs::PcLine::Offline
            | pcs::PcLine::Looking
            | pcs::PcLine::NotPaired
            | pcs::PcLine::Checking) => {
                let words = format!("{pc} \u{b7} {}", line.words());
                Some(Line::new(words, ink).dot(shade::COLOR_OFFLINE.get()))
            }
            _ if state.detail.state == GameState::Suspended => {
                let words = format!("{} \u{b7} {pc}", tr("Suspended"));
                Some(Line::new(words, ink).dot(*WARN))
            }
            _ if !state.detail.installed => {
                let words = format!("{} \u{b7} {pc}", tr("Not installed"));
                Some(Line::new(words, ink).dot(shade::COLOR_OFFLINE.get()))
            }
            _ => known.update.map(|update| {
                let words = format!("{} \u{b7} {pc}", update_words(update));
                Line::new(words, ink).dot(shade::COLOR_OFFLINE.get())
            }),
        }
    };
    let genres = known.genres.into_iter();
    let year = known.year.unwrap_or_default();
    match says_state {
        Some(line) => {
            let played = played.unwrap_or_default();
            let facts = std::iter::once(known.store).chain(genres).chain([played]);
            (Some(line), joined(facts))
        }
        None => {
            let time = played.unwrap_or(recency);
            let from = joined([known.store, time]).map(|line| Line { ink, ..line });
            (from, joined(genres.chain([year])))
        }
    }
}

/// Whether the PC says the game runs right now. A cached library may still carry a running flag: only the
/// live library, the session or a matching current app counts.
pub(in crate::ui) fn live_running(host: &Host, state: &PlayState) -> bool {
    if host.reach != Reach::Online || !host.paired() || state.detail.state == GameState::Suspended {
        return false;
    }
    let matched = state
        .classic
        .as_ref()
        .is_some_and(|app| library::is_running_entry(host, app));
    matched
        || (state.detail.state == GameState::Running
            && host.native.error.is_none()
            && (host.native.library_live
                || host.native.session.as_ref().is_some_and(|s| s.game_running)))
}

impl Follow {
    /// Shows `game` at once.
    pub(super) fn show(&mut self, game: Hero) {
        self.next = None;
        self.shown = Some(game);
    }
}

impl Launcher {
    /// Whether the stage turns to the game the player is at. A TV's does, and one whose artwork is the ground of the whole
    /// page; elsewhere it stays with the game to continue.
    pub(super) fn stage_follows(&self) -> bool {
        self.tv || self.stage_is_ground()
    }

    /// Whether Home is a game in the middle of its artwork with rows under it, as Showcase's.
    pub(super) fn stage_is_center(&self) -> bool {
        self.plugins
            .look
            .as_ref()
            .is_some_and(|look| look.parts.home.stage == nightjar_policy::plugin::Stage::Center)
    }

    pub(super) fn stage_is_ground(&self) -> bool {
        self.stage_is_center() || self.art_is_page()
    }

    /// Whether the player is at the game of `response`: with the focus, with a pointer that rests there, or because it is the
    /// first whole one of the shelf they swiped. Under a stage in the middle a finger that moves a shelf only looks: its tap puts a
    /// game on the stage.
    fn is_at(&self, response: &Response, key: &str) -> bool {
        let ctx = &response.ctx;
        if self.tv || self.input_source != crate::input_source::InputSource::None {
            return response.has_focus();
        }
        if safe_area::is_touch_device(ctx) {
            return !self.stage_is_center() && self.follow.swiped.as_deref() == Some(key);
        }
        if !response.hovered() || ctx.input(|i| i.any_touches()) {
            return false;
        }
        let passing = ctx.input(|i| i.pointer.velocity().length() > PASSING);
        if passing {
            // It may stop here without another word from the mouse.
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(GROUND_REST));
        }
        !passing
    }

    /// The stage turns to the game the player rests at.
    pub(super) fn follow(
        &mut self,
        response: &Response,
        key: &str,
        host: u64,
        app: u32,
        title: &str,
    ) {
        if !self.stage_follows() || !self.is_at(response, key) {
            return;
        }
        self.follow.here = true;
        let ctx = &response.ctx;
        let rest = if self.stage_is_ground() {
            GROUND_REST
        } else {
            REST
        };
        let game = Hero {
            host,
            app,
            title: title.to_owned(),
        };
        if self.follow.shown.as_ref() == Some(&game) {
            self.follow.next = None;
            return;
        }
        let now = ctx.input(|i| i.time);
        match &self.follow.next {
            Some((next, since)) if *next == game => {
                if now - since >= rest {
                    self.follow.shown = Some(game);
                    self.follow.next = None;
                    ctx.request_repaint();
                } else {
                    let left = (rest - (now - since)).max(0.0);
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
                }
            }
            _ => {
                self.follow.next = Some((game, now));
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(rest));
            }
        }
    }

    /// After all games of the page. One the player left early does not come later, except on the way to the stage: Play is for
    /// the game they came from.
    pub(super) fn followed(&mut self, ctx: &egui::Context) {
        if std::mem::take(&mut self.follow.here) {
            return;
        }
        let Some((game, _)) = self.follow.next.take() else {
            return;
        };
        let on_stage = HeroActions::focused(ctx).is_some()
            || ctx.memory(|m| m.has_focus(Id::unique("hero-cover")));
        if on_stage {
            self.follow.shown = Some(game);
            ctx.request_repaint();
        }
    }

    /// What fills a game's stage: the wide art the PC or the art service has, else the cover's colours with
    /// the cover, else the title's tile. Asks for what is missing.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::ui) fn stage_picture(
        &self,
        ui: &Ui,
        view: &View<'_>,
        host: &Host,
        app: u32,
        title: &str,
        game: Option<&rubylight_native_api::library::Game>,
        commands: &mut Vec<Command>,
    ) -> Picture {
        let ctx = ui.ctx();
        // Its PC's, or a picture chosen on this device.
        let has_cover = host.chosen_art(app as i32).is_some()
            || game.is_some_and(|g| g.artwork.cover.is_some());
        // Whether one was found earlier shows once it is here: until then the title stands.
        let cover = shown_cover_art(view, host.id, app, has_cover)
            .filter(|art| has_cover || !matches!(art, Art::Loading));
        request_listed_cover(ui, view, host.id, app, has_cover, commands);
        let hue = {
            use nightjar_policy::tile::{tile_pair, title_hash};
            tile_pair(title_hash(title))
        };
        let prefer_cover = self.plugins.look.as_ref().is_some_and(|look| {
            use nightjar_policy::plugin::{Picture, Stage};
            let page = if self.screen == Screen::Home {
                &look.parts.home
            } else {
                &look.parts.game
            };
            page.stage == Stage::Line
                || page.stage == Stage::Beside && page.picture == Picture::Cover
        });
        if !prefer_cover
            && let Some(version) = host.wide_request(app as i32, view.hosts.art_offered())
        {
            commands.push(Command::RequestHeroArt {
                host: host.id,
                app: app as i32,
                version,
            });
        }
        let soft = |texture: &TextureHandle| crate::ambient::soft_texture(ctx, texture.id());
        let cover_soft = match cover {
            Some(Art::Ready(texture)) => {
                crate::hosts::cover_used(ctx, texture);
                soft(texture)
            }
            _ => None,
        };
        if !prefer_cover && let Some(Art::Ready(art)) = host.hero_art.get(&(app as i32)) {
            crate::hosts::cover_used(ctx, art);
            return Picture::Wide {
                art: art.clone(),
                soft: soft(art).or(cover_soft),
            };
        }
        let sharp = Sharp {
            id: Id::unique(("cover-in", host.id, app)),
            title: title.to_owned(),
            art: cover.cloned(),
        };
        match cover {
            Some(Art::Ready(_) | Art::Loading | Art::Dropped) => Picture::Cover {
                soft: cover_soft,
                sharp,
            },
            Some(Art::Missing) | None => Picture::Tile { hue, sharp },
        }
    }

    /// The stage of Home: the game to continue, with Resume or Play and what else can be done with it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn home_stage(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        sources: &[Source<'_>],
        home: &HomeData,
        dock: bool,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) -> Option<Placed> {
        let hero = home.hero.as_ref()?;
        let host = view.hosts.get(hero.host)?;
        let source = sources.iter().find(|s| s.id == hero.host)?;
        let entry = home.library.shown_entry_for(hero.host, hero.app);
        let games = &source.library?.games;
        let game = entry
            .and_then(|e| {
                e.copies
                    .iter()
                    .find(|c| c.host == hero.host && c.app_id == hero.app)
            })
            .and_then(|copy| games.get(copy.index))
            .filter(|game| game.app_id == hero.app)
            .or_else(|| games.iter().find(|g| g.app_id == hero.app))?;
        let state = self.play_state(host, source, game);
        let running = live_running(host, &state);
        let details = Known::details(game, view.hosts);
        let known = Known::with_facts(game, played_minutes(entry, sources, source, game), details);
        let recency = entry.map_or_else(String::new, |e| {
            let played = console::last_played(e, sources, &self.recents);
            console::list_line(e, played, unix_now())
        });
        // The line of a game nobody counted names its launcher itself.
        let known = Known {
            store: if known.minutes.is_none() && recency.starts_with(&known.store) && !running {
                String::new()
            } else {
                known.store
            },
            ..known
        };
        let (status, facts) = game_lines(host, &state, running, known, recency);
        let problem = state.list_problem(host);
        let on_art = self.art_is_page();
        let fact = if on_art && status.is_none() {
            facts.clone()
        } else {
            None
        };
        let mut lines: Vec<Line> = facts.into_iter().collect();
        if let Some(why) = &problem {
            lines.push(Line::new(why.clone(), *ERROR).rows(3));
        }
        let picture = if self.settings.home_artwork {
            self.stage_picture(ui, view, host, hero.app, &hero.title, Some(game), commands)
        } else {
            Picture::Plain
        };
        let limit =
            shelves::low_room(ui.ctx()).map(|room| room - cover_height(self.shelf_cover(ui.ctx())));
        let choice = self.choice_width(ui, home);
        let bar = f32::from(self.walk.bar);
        let facts = lines.iter().filter(|l| l.rows == 1).cloned().collect();
        let room = ui.available_rect_before_wrap();
        let rest = std::cell::RefCell::default();
        let placed = Stage {
            id: Id::unique("home-stage"),
            game: Id::unique(("stage", hero.host, hero.app)),
            picture,
            status: status.clone(),
            title: &hero.title,
            lines,
            over: 0.0,
        }
        .on_page(
            ui,
            limit,
            &Ask {
                recipe: self.plugins.look.as_deref(),
                game: false,
                cover: self.home_view().size.scale(),
                dock,
                back: None,
                bar: spring::glide(ui.ctx(), Id::unique("bar-over"), bar),
                details,
                choice,
                between: self.walk.cards,
                one_row: self.one_row(),
                clear: None,
                facts: 0.0,
                usual: None,
                fit: &|ui, offer| {
                    let fit = self
                        .home_buttons(ui, host, game, &state, problem.is_some(), offer)
                        .1;
                    rest.replace(fit.rest.clone());
                    fit
                },
            },
        );
        let scrolled = if dock { 0.0 } else { self.page_scrolled };
        self.before_start = placed.round.map(|_| Before {
            strip: placed.is_strip(),
            host: hero.host,
            app: hero.app,
            page: false,
            room: Before::room(ui.ctx(), room, &placed, scrolled),
            window: ui.ctx().content_rect().size(),
            over: 0.0,
            cover: self.home_view().size.scale(),
            dock,
            back: None,
            facts,
            under: 0.0,
            rest: rest.take(),
        });

        if on_art {
            self.stage_title(ui, hero, status.as_ref().or(fact.as_ref()), &placed);
        }
        self.stage_actions(
            ui,
            host,
            source,
            game,
            &state,
            problem.is_some(),
            &placed,
            first,
            commands,
        );
        if let Some((_, place)) = placed.strip.filter(|(strip, _)| strip.line == 0.0) {
            self.choice(ui, place, home);
        }
        if !on_art {
            self.stage_title(ui, hero, status.as_ref(), &placed);
        }
        #[cfg(test)]
        ui.ctx().data_mut(|d| d.insert_temp(placed_id(), placed));
        Some(placed)
    }

    /// Whether the focus passes the title by. Over a round Play under a hidden bar Up goes to the bar, and Options lead to the
    /// game's page.
    fn passes_title(&self, placed: &Placed) -> bool {
        let hidden = self
            .plugins
            .look
            .as_ref()
            .is_some_and(|p| p.parts.home.bar == nightjar_policy::plugin::Bar::Hidden);
        hidden && placed.round.is_some()
    }

    /// The title and the sharp cover open the game's page; a right-click opens its menu.
    fn stage_title(&mut self, ui: &mut Ui, hero: &Hero, status: Option<&Line>, placed: &Placed) {
        let mut room = placed.title.expand2(vec2(8.0, 2.0));
        if crate::theme::plugin::active().is_some() {
            // A look's title is as high as its letters: a finger gets the room of a button around it.
            room =
                Rect::from_center_size(room.center(), vec2(room.width(), room.height().max(48.0)));
        }
        let passed = self.passes_title(placed);
        let sense = if passed { Sense::CLICK } else { Sense::click() };
        let title = ui
            .interact(room, Id::unique("hero-cover"), sense)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        title.widget_info(|| {
            let said = status.map_or_else(
                || hero.title.clone(),
                |line| format!("{}, {}", hero.title, line.words),
            );
            egui::WidgetInfo::labeled(egui::Role::Button, true, said)
        });
        focus_ring(
            ui,
            placed
                .title
                .expand2(vec2(8.0, if self.tv { 0.0 } else { 2.0 })),
            &title,
            crate::theme::plugin_metrics::control_u8(radius::CONTROL),
        );
        if !passed {
            self.focus_item(&title, "hero-cover", false);
        }
        let mut press = title;
        if let Some(cover) = placed.cover {
            let cover = ui
                .interact(cover, Id::unique("hero-art"), Sense::CLICK)
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            press = press.union(cover);
        }
        if press.clicked() {
            self.open(Screen::Game {
                host: hero.host,
                app: hero.app,
            });
        }
        if let Some(anchor) = menu_request(ui, &press, None) {
            let back = if passed { "hero-play" } else { "hero-cover" };
            self.open_menu(hero.menu(), anchor, back.into());
        }
    }

    /// Resume or Play, or what the PC needs first, then Options. A round Play also has Favourite, on its other side.
    #[allow(clippy::too_many_arguments)]
    fn stage_actions(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        source: &Source<'_>,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        problem: bool,
        placed: &Placed,
        first: &mut bool,
        commands: &mut Vec<Command>,
    ) {
        // Play starts from the PC's app list: read it while the player is here, not on the press.
        if state.detail.can_start && matches!(host.apps, Apps::NotLoaded) {
            commands.push(Command::LoadApps(host.id));
        }
        let retry_word = Self::retry_word(ui, placed.offer());
        let retry_face = Face::new(Some(Icon::Refresh), retry_word, Tone::Quiet, Size::STAGE)
            .said(tr("Try again"))
            .on_art(placed.over_art);
        let (main, fit) = self.home_buttons(ui, host, game, state, problem, placed.offer());
        let (play_rect, rest) = placed.buttons(&fit);
        let mut rest = rest.into_iter();
        let id = Id::unique("hero-play");
        let round = placed.round.is_some();
        let star = console::favourite_of(source, game).filter(|_| round);
        if placed.is_strip() {
            let line = [
                ("hero-cover", true),
                ("hero-retry", problem),
                ("hero-star", star.is_some()),
                ("hero-profile", self.game_profile(host, state).is_some()),
                ("hero-options", true),
                ("hero-play", main.enabled),
            ];
            let line: Vec<_> = line
                .iter()
                .filter(|part| part.1)
                .map(|part| part.0)
                .collect();
            self.walk_strip(ui, &line);
        }
        if self.plugins.look.is_some()
            && !placed.is_strip()
            && matches!(self.dialog, Dialog::None)
            && !self.plugin_modal()
            && !self.plugins.focused_trial_bar()
        {
            let at_play = ui.memory(|m| {
                m.has_focus(id)
                    || (!main.enabled
                        && m.has_focus(Id::unique(if problem {
                            "hero-retry"
                        } else {
                            "hero-options"
                        })))
            });
            let at_title = ui.memory(|m| m.has_focus(Id::unique("hero-cover")));
            let hidden = self
                .plugins
                .look
                .as_ref()
                .is_some_and(|p| p.parts.home.bar == nightjar_policy::plugin::Bar::Hidden);
            // Up is for the hidden bar: the title is past the first button.
            let at_first = if hidden && star.is_some() {
                ui.memory(|m| m.has_focus(Id::unique("hero-star")))
            } else {
                at_play
            };
            let key = if at_first && (hidden || self.art_is_page()) {
                Key::ArrowLeft
            } else if at_first {
                Key::ArrowUp
            } else {
                Key::ArrowDown
            };
            if (at_first || at_title) && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key))
            {
                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                if !(at_first && self.passes_title(placed)) {
                    self.restore_key =
                        Some(if at_first { "hero-cover" } else { "hero-play" }.into());
                }
            }
        }
        if !main.enabled && self.restore_key.as_deref() == Some("hero-play") {
            self.restore_key = Some(
                if problem {
                    "hero-retry"
                } else {
                    "hero-options"
                }
                .into(),
            );
        }
        let face = main.stage_face(placed, play_rect);
        self.pressed.stage_seen = ui.clip_rect().contains_rect(play_rect);
        let mut play = button_in(ui, play_rect, id, face, main.enabled);
        if placed.is_strip() {
            play = play.on_hover_text(main.label);
        }
        let takes = *first && main.enabled;
        if takes {
            *first = false;
        }
        self.focus_item(&play, "hero-play", takes);
        let options = Id::unique("hero-options");
        let last = if round && problem {
            Id::unique("hero-retry")
        } else {
            options
        };
        let left = star.as_ref().map(|_| Id::unique("hero-star"));
        placed.sideways(&play, left, last);
        if game_action_clicked(&play, host, game, main.label, main.working) {
            self.press_main(ui.ctx(), host, game, state, &main, commands);
        }
        let menu = || Dialog::GameMenu {
            host: host.id,
            game: GameTarget::Library {
                app: game.app_id,
                favourite: false,
            },
        };
        if main.needs.is_none()
            && let Some(anchor) = menu_request_going(ui, &play, None, main.said)
        {
            self.open_menu(menu(), anchor, "hero-play".into());
        }
        let star_rect = round.then(|| rest.next().expect("the place of Favourite"));
        if let Some((app, name)) = self.game_profile(host, state) {
            let rect = if fit.under == Some(1) {
                rest.next_back()
            } else {
                rest.next()
            }
            .expect("the place of the profile");
            let said = format!("{}, {}", tr("Profiles"), name);
            let mut face = Face::new(Some(Icon::Down), name, Tone::Quiet, Size::STAGE).trailing();
            if name == tr("Automatic") {
                face.fit_label(ui, rect.width());
            }
            let face = face.said(&said).on_art(placed.over_art);
            let response = button_in(ui, rect, Id::unique("hero-profile"), face, true);
            self.focus_item(&response, "hero-profile", false);
            if round && rect.top() >= play_rect.bottom() {
                Fit::down_to(&play, response.id);
            } else if fit.under.is_some() && play.has_focus() {
                fit.down(&play, Id::unique(HeroActions::read(ui.ctx()).entry()));
            }
            if response.clicked() {
                self.open_menu(
                    Dialog::GameProfile {
                        host: host.id,
                        app: app.clone(),
                    },
                    Anchor::Below(rect),
                    "hero-play".into(),
                );
            }
        } else {
            fit.down(&play, options);
        }
        let mut said = (play_rect, main.label);
        let mut name = |r: &Response, words: &'static str| {
            if placed.names_sides() && safe_area::is_at(r) {
                said = (r.rect, words);
            }
        };
        if let Some(rect) = star_rect {
            let starred = console::is_starred(source, game, &self.favourites);
            let (icon, does) = if starred {
                (Icon::StarOn, en("Remove from favourites"))
            } else {
                (Icon::Star, en("Add to favourites"))
            };
            let face = Face::new(Some(icon), "", Tone::Quiet, Size::STAGE)
                .said(tr(does))
                .on_art(placed.over_art);
            let mut r = button_in(ui, rect, Id::unique("hero-star"), face, star.is_some());
            if placed.is_strip() {
                r = r.on_hover_text(tr(does));
            }
            self.focus_item(&r, "hero-star", false);
            name(&r, tr(does));
            if r.clicked()
                && let Some(star) = star
            {
                commands.push(Command::ToggleFavourite(star));
            }
            if let Some(anchor) = menu_request_going(ui, &r, None, does) {
                self.open_menu(menu(), anchor, "hero-star".into());
            }
        }
        // Beside a round Play it is the last one: Favourite and Options keep their places.
        let options_rect = round.then(|| rest.next().expect("the place of Options"));
        if problem {
            let rect = rest.next().expect("the place of Try again");
            let r = button_in(ui, rect, Id::unique("hero-retry"), retry_face, true);
            self.focus_item(&r, "hero-retry", std::mem::take(first));
            name(&r, tr("Try again"));
            if r.clicked() {
                commands.push(Command::ReadAppsAgain(host.id));
            }
        }
        let rect = options_rect.unwrap_or_else(|| rest.next().expect("the place of Options"));
        let tone = if placed.strip.is_some() {
            Tone::Bare
        } else {
            Tone::Quiet
        };
        let icon = if round { Icon::Sliders } else { Icon::Dots };
        let face = Face::new(Some(icon), "", tone, Size::STAGE)
            .said(tr("Options"))
            .on_art(placed.over_art);
        let mut options = button_in(ui, rect, Id::unique("hero-options"), face, true);
        if !placed.names_sides() {
            options = options.on_hover_text(tr("Options"));
        }
        name(&options, tr("Options"));
        self.focus_item(&options, "hero-options", std::mem::take(first));
        let asked = menu_request_going(ui, &options, None, en("Options"));
        let pressed = options.clicked().then_some(Anchor::Below(rect));
        if let Some(anchor) = asked.or(pressed) {
            self.open_menu(menu(), anchor, "hero-options".into());
        }
        placed.say(ui, said.0, said.1);
    }

    /// The same game identity the stream starts with. Until the PC supplies it there is no safe choice to save.
    pub(in crate::ui) fn game_profile<'a, 'b>(
        &'a self,
        host: &Host,
        state: &'b PlayState,
    ) -> Option<(&'b nightjar_policy::http::App, &'a str)> {
        if self.profiles.entries.len() < 2 || !self.stage_is_ground() {
            return None;
        }
        let app = state.classic.as_ref()?;
        let choice = self
            .profiles
            .game_choice(host.record.app_profile(&app.uuid, app.id, &app.name));
        Some((
            app,
            choice.map_or_else(|| tr("Automatic"), |p| p.name.as_str()),
        ))
    }

    /// The word of Try again where it and Options have room in one row.
    fn retry_word(ui: &Ui, offer: Offer) -> &'static str {
        let words = tr("Try again");
        let face = Face::new(Some(Icon::Refresh), words, Tone::Quiet, Size::STAGE);
        let icon = action_gap() + Size::STAGE.height;
        if offer.round || face.width(ui) + icon > offer.width {
            ""
        } else {
            words
        }
    }

    /// How Home's buttons use what the stage offers them: Play, Try again after a failed read, and Options. Beside a round Play
    /// they are icons, with Favourite first.
    fn home_buttons(
        &self,
        ui: &Ui,
        host: &Host,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        problem: bool,
        offer: Offer,
    ) -> (MainAction, Fit) {
        let profile = self.game_profile(host, state);
        let gap = if profile.is_some() && offer.wide {
            crate::ui::stage::ACTION_GAP
        } else {
            action_gap()
        };
        let height = Size::STAGE.height;
        let mut rest = vec![height];
        let mut between = gap;
        if problem {
            let words = Self::retry_word(ui, offer);
            if words.is_empty() && !offer.round {
                (rest[0], between) = icon_row(offer.width, 2);
            }
            let retry = Face::new(Some(Icon::Refresh), words, Tone::Quiet, Size::STAGE);
            rest.insert(
                0,
                if words.is_empty() {
                    rest[0]
                } else {
                    retry.width(ui)
                },
            );
        }
        if offer.round {
            rest.push(height);
            if profile.is_some() {
                // Leave the same room for a saved name as for Automatic. The list always shows it in full.
                let auto = Face::new(Some(Icon::Down), tr("Automatic"), Tone::Quiet, Size::STAGE);
                let width = auto.width(ui).max(168.);
                rest.insert(1, width);
            }
        } else if let Some((_, name)) = profile {
            let face = Face::new(Some(Icon::Down), name, Tone::Quiet, Size::STAGE);
            let free = offer.width - rest.iter().map(|w| w + gap).sum::<f32>() - gap;
            let main = self.main_action(ui, host, game, state, free);
            // Give up the spare padding of Play before shortening a profile name.
            let keep = if offer.wide {
                140.
            } else {
                MainAction::least_width(ui, main.label)
            };
            let room = (free - keep).max(height);
            // At high zoom keep Play and More on top. Give the profile the full row below,
            // even after a selection, so changing back to Automatic never moves the button.
            if offer.wide
                && !problem
                && !Face::new(Some(Icon::Down), tr("Automatic"), Tone::Quiet, Size::STAGE)
                    .trailing()
                    .fit_label(ui, room)
            {
                let width = offer.width - height - action_gap();
                let main = self.main_action(ui, host, game, state, width);
                return (
                    main,
                    Fit {
                        main: width,
                        rest: vec![height, offer.width],
                        under: Some(1),
                        between,
                    },
                );
            }
            rest.insert(0, face.width(ui).min(room));
        }
        let left = offer.width - rest.iter().map(|width| width + gap).sum::<f32>();
        let main = self.main_action(ui, host, game, state, left);
        // A look measures its stage with the buttons, so they may take a second row where a word needs it.
        let under = self.plugins.look.is_some()
            && !offer.round
            && MainAction::least_width(ui, main.label) > left;
        if under && profile.is_some() {
            let other = rest[1..].iter().map(|w| w + between).sum::<f32>();
            rest[0] = (offer.width - other).max(1.);
        }
        let width = match (under, offer.wide) {
            (true, true) => offer.width,
            (true, false) => main.face().width(ui).min(offer.width),
            (false, true) => left,
            (false, false) => main.face().width(ui).min(left),
        };
        let fit = Fit {
            main: width,
            rest,
            under: under.then_some(0),
            between,
        };
        (main, fit)
    }

    /// The ruby button of a game's stage, at most `room` wide: Resume or Play, or what its PC needs before it
    /// can.
    pub(in crate::ui) fn main_action(
        &self,
        ui: &Ui,
        host: &Host,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        room: f32,
    ) -> MainAction {
        let waits = self.playing_soon(host.id, game.app_id);
        let away = host.reach == Reach::Offline || (host.reach == Reach::Online && !host.paired());
        if away {
            let action = self.pc_action(host);
            let checking = action.checking(host);
            // Waking the PC goes on into a game it has. The button does what it says, so where the words for
            // both do not fit it only wakes.
            let both = tr("Wake up the PC and play");
            let plays = action == PcAction::Wake
                && host.paired()
                && state.detail.installed
                && MainAction::least_width(ui, both) <= room;
            let label = match (checking, plays) {
                (true, _) => tr("Checking…"),
                (_, true) => both,
                _ => action.words(),
            };
            return MainAction {
                label,
                said: "",
                icon: match action {
                    PcAction::Pair | PcAction::PairAgain => Icon::Lock,
                    other => other.icon().unwrap_or(Icon::Refresh),
                },
                enabled: !checking,
                working: checking || waits,
                needs: Some(action),
                plays,
            };
        }
        let said = if state.other_device.is_some() {
            en("Continue here")
        } else if state.resumes {
            en("Resume")
        } else {
            en("Play")
        };
        MainAction {
            label: tr(said),
            said,
            icon: Icon::Play,
            enabled: state.could_play(host),
            working: waits,
            needs: None,
            plays: true,
        }
    }

    /// The press of that button.
    pub(in crate::ui) fn press_main(
        &mut self,
        ctx: &egui::Context,
        host: &Host,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        main: &MainAction,
        commands: &mut Vec<Command>,
    ) {
        match main.needs {
            None => self.press_play(host, game, state, commands),
            Some(_) if main.plays => self.wake_and_play(ctx, host, game, commands),
            Some(action) => commands.push(action.command(host.id)),
        }
    }
}

/// See [`Launcher::main_action`].
pub(in crate::ui) struct MainAction {
    pub label: &'static str,
    /// The word in English, for the hint that names it.
    pub said: &'static str,
    pub icon: Icon,
    pub enabled: bool,
    pub working: bool,
    /// What the PC needs first.
    pub needs: Option<PcAction>,
    /// The press leads into the game, with what the PC needs on the way.
    pub plays: bool,
}

impl MainAction {
    /// The button for its place `rect` on a stage. A round one has its word under it, see [`Placed::say`].
    pub(in crate::ui) fn stage_face(&self, placed: &Placed, rect: Rect) -> Face<'static> {
        if placed.round.is_none() {
            return self.face().on_art(placed.over_art);
        }
        let size = Size {
            height: rect.height(),
            ..Size::PLAY
        };
        Face::new(Some(self.icon), "", Tone::Primary, size)
            .said(self.label)
            .working(self.working)
    }

    pub(in crate::ui) fn face(&self) -> Face<'static> {
        Face::new(Some(self.icon), self.label, Tone::Primary, Size::PLAY).working(self.working)
    }

    /// The narrowest the button is drawn with `words`: a phone gives it the width that is left.
    pub(in crate::ui) fn least_width(ui: &Ui, words: &str) -> f32 {
        let size = Size {
            pad: 14.0,
            ..Size::PLAY
        };
        size.width(ui, true, words)
    }
}

impl Hero {
    fn menu(&self) -> Dialog {
        Dialog::GameMenu {
            host: self.host,
            game: GameTarget::Library {
                app: self.app,
                favourite: false,
            },
        }
    }
}

/// How long a game was played, on its own PC or on the one that counted most.
fn played_minutes(
    entry: Option<&console::Entry>,
    sources: &[Source<'_>],
    source: &Source<'_>,
    game: &rubylight_native_api::library::Game,
) -> Option<u64> {
    let on = |source: &Source<'_>, install: &str| {
        source
            .playtime_minutes
            .and_then(|minutes| minutes.get(install).copied())
            .filter(|&minutes| minutes > 0)
    };
    on(source, &game.install_id).or_else(|| {
        entry?
            .copies
            .iter()
            .filter_map(|copy| {
                let source = sources.iter().find(|s| s.id == copy.host)?;
                on(source, &copy.install_id)
            })
            .max()
    })
}

pub(in crate::ui) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
pub(super) fn placed_id() -> Id {
    Id::unique("home-stage-placed")
}

/// Where the last frame placed Home's stage, for a test.
#[cfg(test)]
pub(in crate::ui) fn placed(ctx: &egui::Context) -> Option<Placed> {
    ctx.data(|d| d.get_temp(placed_id()))
}
