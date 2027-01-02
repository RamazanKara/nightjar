//! A game's page puts the artwork, time played and game information first. Stream controls
//! stay together under a single disclosure.

use super::design_tokens as t;
use super::dialogs::{open_game_of, picture_of};
use super::frame::Form;
use super::glass;
use super::home::{Known, MainAction, game_lines, live_running};
use super::stage::{Ask, Fit, Line, Offer, Picture, Placed, Stage, action_gap, icon_row};
use super::*;
use crate::ui::launch_scene::front::Before;
use egui::Shape;

mod about;
mod blocks;
pub(super) mod front;
#[cfg(test)]
pub(super) use blocks::table as table_of;
pub(super) mod monitor;
mod rows;

/// What a row of the page does when chosen.
enum RowAct {
    Streams {
        panel: Id,
        open: bool,
    },
    Store(u32),
    Igdb(nightjar_policy::game_info::job::Game),
    Settings(nightjar_policy::http::App),
    GameProfile(nightjar_policy::http::App),
    QuitOnLeave {
        uuid: String,
        id: i32,
        on: bool,
    },
    Hide {
        games: Vec<crate::config::Favourite>,
        on: bool,
    },
    InputOnly {
        app: i32,
        resume: bool,
    },
    Copy {
        host: u64,
        app: u32,
    },
    /// Another cover for the game on this device.
    Picture(Box<crate::cover_choice::PictureOf>),
    /// A link that opens this page.
    CopyLink(crate::config::OpenGame),
    /// A shortcut on this device that starts the game.
    Shortcut(nightjar_policy::http::App),
    /// The profile the next stream uses: a list of the profiles, or, when the network's rule picks
    /// the profile (`decided`), the Profiles page where the rules are.
    Profile {
        decided: bool,
    },
    /// Asks the game's store on the PC to update it.
    Update {
        app: u32,
    },
    /// The Controller section of the game's settings.
    ControllerEditor(nightjar_policy::http::App),
    Nothing,
}

/// One row of how the game streams. A row with a switch has it from its `act`.
struct GameRow {
    key: String,
    label: String,
    /// The line under the label, with its ink. It wraps rather than being cut.
    sub: Option<(String, Color32)>,
    /// The part of that line that matters most, shown alone where all of it would wrap.
    brief: Option<String>,
    /// What a screen reader gets instead of that line, where it says more.
    said: Option<String>,
    enabled: bool,
    act: RowAct,
}

impl GameRow {
    fn switch(&self) -> Option<bool> {
        match self.act {
            RowAct::QuitOnLeave { on, .. } | RowAct::Hide { on, .. } => Some(on),
            _ => None,
        }
    }

    /// The mark at the row's end: an act done on the spot has its own, any other leads on.
    fn mark(&self) -> Option<Icon> {
        match self.act {
            RowAct::Nothing => None,
            RowAct::Streams { open: true, .. } => Some(Icon::Up),
            RowAct::Streams { open: false, .. } => Some(Icon::Down),
            RowAct::Store(_) | RowAct::Igdb(_) => Some(Icon::Download),
            RowAct::CopyLink(_) => Some(Icon::Link),
            RowAct::Picture(_) => Some(Icon::Picture),
            RowAct::Shortcut(_) => Some(Icon::Plus),
            RowAct::Update { .. } => Some(Icon::Download),
            _ => Some(Icon::Right),
        }
    }
}

/// The focus key of Quit game beside a round Play.
pub(super) const QUIT: &str = "game-quit";

/// Under this width the two columns stand under each other.
const COLUMNS_FROM: f32 = 680.0;
/// The widest the rows get when nothing stands beside them.
const ROWS_MOST: f32 = t::LAYOUT_SETTINGS_MAX_WIDTH;

/// Between the two columns under a stage, where `width` has room for two.
pub(super) fn aside(ctx: &egui::Context, width: f32) -> Option<f32> {
    let gap = if Form::of(ctx) == Form::Desktop {
        space::XXXL
    } else {
        space::XXL
    };
    (width >= COLUMNS_FROM && !frame::is_narrow(ctx))
        .then(|| crate::theme::plugin_metrics::gap(gap))
}

/// Between the two halves of a look's page: its columns, the boxes over them and a wide picture all begin there.
pub(super) fn middle(ctx: &egui::Context, width: f32) -> f32 {
    aside(ctx, width).unwrap_or_else(|| covers::cover_gap(Form::of(ctx)))
}

impl Launcher {
    pub(super) fn game(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        host_id: u64,
        app_id: u32,
        commands: &mut Vec<Command>,
    ) {
        ui.spacing_mut().item_spacing.y = 0.0;
        self.walk.front = None;
        let before = self.focused_key.clone();
        let Some(host) = view.hosts.get(host_id) else {
            self.leave();
            return;
        };
        let sources = self.library_sources(view.hosts);
        let source = sources
            .iter()
            .find(|s| s.id == host_id)
            .expect("source of a listed host");
        let Some(game) = source
            .library
            .and_then(|l| l.games.iter().find(|g| g.app_id == app_id))
        else {
            self.game_gone(ui, view, host_id, app_id);
            return;
        };
        let state = self.play_state(host, source, game);
        // Play starts from the PC's app list: read it while the player is here, not on the press.
        if state.detail.can_start && matches!(host.apps, Apps::NotLoaded) {
            commands.push(Command::LoadApps(host_id));
        }
        let store_ref = game
            .store
            .as_ref()
            .map(|s| (s.source.as_str(), s.id.as_str()));
        let looked_up = crate::hosts::game_of(&game.title, game.game_id.as_deref(), store_ref);
        let facts_key = nightjar_policy::game_info::names::key(&looked_up.name, looked_up.steam);
        let steam = looked_up
            .steam
            .and_then(|id| u32::try_from(id).ok())
            .filter(|&id| id > 0);
        if view.hosts.facts_offered() && !view.hosts.facts_asked(&facts_key) {
            commands.push(Command::WantFacts(vec![looked_up.clone()]));
        }

        let running = live_running(host, &state);
        let minutes = source
            .playtime_minutes
            .and_then(|minutes| minutes.get(&game.install_id).copied());
        let mut known = Known::of(game, minutes, view.hosts);
        let update = console::update_line(source, game)
            .filter(|_| state.detail.state == GameState::Idle && !game.running);
        known.update = update;
        let look = self.plugins.look.as_deref();
        let fronts = look.is_some_and(|look| stage::fronts(ui.ctx(), look));
        let store = known.store.clone();
        let facts = view
            .hosts
            .facts(&facts_key)
            .filter(|f| about::says_something(f));
        let minutes = minutes.or(game.playtime_minutes);
        let (mut short, mut under, mut usual) = (Vec::new(), 0.0, None);
        if fronts {
            short = front::short_facts(minutes, about::last_played(source, game), facts);
            under = front::room(ui, &short);
            usual = Some(game_lines(host, &state, running, known, String::new()));
            // The line of facts and About say the rest.
            known = Known {
                update,
                ..Default::default()
            };
        }
        let (status, facts_line) = game_lines(host, &state, running, known, String::new());
        let problem = state.list_problem(host);
        let note = state
            .other_running
            .as_ref()
            .filter(|_| problem.is_none() && state.detail.can_start)
            .map(|other| {
                // Only the PC can tell us during launch whether it can keep this game open.
                let words = if host.info.as_ref().is_some_and(|info| {
                    info.capabilities
                        .has(nightjar_policy::http::Feature::PauseAndPlay)
                }) {
                    trf("{}, running", &[&at_sentence_start(other)])
                } else {
                    trf(
                        "{} is running. Playing this game quits it.",
                        &[&at_sentence_start(other)],
                    )
                };
                Line::new(words, *ON_SURFACE_VARIANT).dot(*WARN).rows(2)
            });
        // That it ends another game is the one fact that matters then.
        if let Some((_, line)) = usual.as_mut().filter(|_| note.is_some()) {
            *line = None;
        }
        let mut lines: Vec<Line> = note.or(facts_line).into_iter().collect();
        if let Some(why) = &problem {
            lines.push(Line::new(why.clone(), *ERROR).rows(3));
        }
        let picture = self.stage_picture(ui, view, host, app_id, &game.title, Some(game), commands);
        let monitor = self.monitor_pill(ui, host, game, &state);
        let monitor = monitor.as_ref();
        let target = GameTarget::Library {
            app: app_id,
            favourite: false,
        };
        let quit = self.end_game_prompt(host, target);
        let mut said: Vec<Line> = lines.iter().filter(|l| l.rows == 1).cloned().collect();
        let room = ui.available_rect_before_wrap();
        let back = ui.ctx().read_response(Id::unique("back"));
        let back = back.map(|back| back.rect.right());
        let rest = std::cell::RefCell::default();
        let placed = Stage {
            id: Id::unique("game-stage"),
            game: Id::unique(("stage", host_id, app_id)),
            picture,
            status,
            title: &game.title,
            lines,
            over: self.over_stage(ui.ctx()),
        }
        .on_page(
            ui,
            None,
            &Ask {
                recipe: self.plugins.look.as_deref(),
                game: true,
                cover: 1.0,
                dock: false,
                back,
                bar: 0.0,
                details: view.hosts.facts(&facts_key),
                choice: 0.0,
                between: 0.0,
                one_row: false,
                clear: None,
                facts: under,
                usual: usual.as_ref(),
                fit: &|ui, offer| {
                    // Decide whether the icons wrap with room for Quit, so Play stays
                    // put when the game starts or ends. Only draw the actions available now.
                    let fit = self
                        .game_buttons(
                            ui,
                            host,
                            source,
                            game,
                            &state,
                            problem.is_some(),
                            monitor,
                            offer.round,
                            offer,
                        )
                        .1;
                    rest.replace(fit.rest.clone());
                    fit
                },
            },
        );
        let rest = rest.take();
        let lowest = match placed.round {
            Some(round) if round.below => {
                let fit = stage::Fit {
                    rest: rest.clone(),
                    ..Default::default()
                };
                placed.buttons(&fit).1.first().map(Rect::top)
            }
            _ => None,
        };
        if let Some((_, line)) = usual.filter(|_| !front::fits(ui.ctx(), &placed, under)) {
            said.splice(0..0, line);
        }
        self.before_start = placed.round.map(|_| Before {
            strip: placed.is_strip(),
            host: host_id,
            app: app_id,
            page: true,
            room: Before::room(ui.ctx(), room, &placed, self.page_scrolled),
            window: ui.ctx().content_rect().size(),
            over: self.over_stage(ui.ctx()),
            cover: 1.0,
            dock: false,
            back,
            facts: said,
            under,
            rest,
        });
        let heading = ui.interact(placed.title, Id::unique("game-title"), Sense::hover());
        heading.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, &game.title));
        self.way_back(ui, view, placed.stage.top());
        self.read_monitors(ui.ctx(), host, "page", commands);
        self.game_actions(
            ui,
            host,
            source,
            game,
            &state,
            problem.is_some(),
            monitor,
            quit,
            &placed,
            commands,
        );
        if let Some(cover) = placed.cover {
            let cover = ui.interact(cover, Id::unique("game-cover"), Sense::CLICK);
            if let Some(anchor) = menu_request(ui, &cover, None) {
                let key = self.focused_key.clone().unwrap_or_default();
                self.open_menu(options_of(host_id, app_id), anchor, key);
            }
        }

        let form = Form::of(ui.ctx());
        ui.add_space(match form {
            _ if fronts => frame::page_top(ui.ctx()) + crate::theme::plugin_metrics::gap(space::S),
            _ if placed.upright => crate::theme::plugin_metrics::gap(space::XXL),
            Form::Desktop => crate::theme::plugin_metrics::gap(space::L),
            _ => crate::theme::plugin_metrics::gap(space::XS),
        });
        use nightjar_policy::plugin::{Block, Facts as Style};
        let mut personal = about::personal(source, game, steam);
        if fronts {
            if front::show(ui, &placed, &short, under) {
                front::slide(ui, placed.stage.bottom());
            }
            if !store.is_empty() {
                personal.insert(0, (tr("Store"), store));
            }
        }
        let recipe = self.plugins.look.as_ref().map(|l| &l.parts.game);
        let blocks = recipe
            .map(|p| p.blocks.as_slice())
            .filter(|b| !b.is_empty());
        let alike = blocks.is_some_and(|b| b.contains(&Block::Alike));
        // Under a first screen of its own, About has room for all of them.
        let style = recipe.map_or(Style::Line, |p| if fronts { Style::Line } else { p.facts });
        let blocks = blocks.map(|b| [b.contains(&Block::Ratings), b.contains(&Block::Time)]);
        if style == Style::Tiles
            && let Some(l) = &self.plugins.look
            && l.parts.game.stage != nightjar_policy::plugin::Stage::Center
        {
            blocks::tiles(ui, facts, minutes, l.parts.shape.surface);
        }
        let steam_first = facts.is_some_and(|f| f.steam_id.is_some());
        let mut online = Vec::new();
        if host.paired() && library::has_list_access(host) {
            if !steam_first {
                online.extend(
                    steam.and_then(|id| rows::store_lookup(view.hosts, id, &facts_key, commands)),
                );
            }
            online.extend(rows::igdb_lookup(
                view.hosts,
                looked_up,
                &facts_key,
                steam_first,
            ));
        }
        let page = ui.available_rect_before_wrap();
        let aside = aside(ui.ctx(), page.width());
        let clips = self.dvr_clips.state_for(host_id).is_some_and(|open| {
            open.clips.iter().any(|clip| {
                clip.app_title == game.title && rubylight_native_api::dvr::valid_clip_id(&clip.id)
            })
        });
        let info = facts.is_some() || !personal.is_empty() || !online.is_empty();
        let about = info || clips;
        let beside = about && aside.is_some();
        // iPhone Duo open and held sideways: a column at each side of its fold.
        let columns = safe_area::duo_columns(ui.ctx(), page.left(), page.right());
        let (left, right) = match columns {
            Some([left, right]) if beside => (
                Rect::from_x_y_ranges(left, page.y_range()),
                Rect::from_x_y_ranges(right, page.y_range()),
            ),
            _ if beside => {
                let gap = aside.unwrap_or_default();
                let half = ((page.width() - gap) / 2.0).floor();
                (
                    page.with_max_x(page.left() + half),
                    page.with_min_x(page.left() + half + gap),
                )
            }
            _ => (page, page),
        };
        // A look's columns end where its stage does. On a very wide page the lines stay short enough to follow.
        let most = match self.plugins.look {
            Some(_) => page.width(),
            None => ROWS_MOST,
        };
        let mut bottom = page.top();
        // Where the first row of each column may start.
        let mut columns = Vec::new();
        let mut cards = None;
        let room = |rect: Rect| {
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min))
        };
        if about {
            ui.scope_builder(room(left), |ui| {
                ui.set_max_width(left.width().min(most));
                if clips {
                    column_heading(ui, tr("Clips"));
                    columns.push(ui.cursor().min);
                    self.clip_rows(ui, host_id, |clip| clip.app_title == game.title);
                    ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
                }
                if info {
                    let low = self.tv && !fronts;
                    about::show(ui, facts, personal, low, blocks, style, minutes);
                }
                if alike {
                    let top = ui.cursor().top();
                    self.alike(ui, view, &sources, &facts_key, commands);
                    let row = Rect::from_x_y_ranges(left.x_range(), top..=ui.cursor().top());
                    cards = (!clips && row.height() > 0.0).then_some(row);
                }
                if !online.is_empty() {
                    if !clips && cards.is_none() {
                        columns.push(ui.cursor().min);
                    }
                    self.paint_rows(ui, &online, host, commands);
                    flush_group_run(ui.ctx());
                }
                bottom = ui.cursor().top();
            });
        }
        let controls = if about && !beside {
            right.with_min_y(bottom + crate::theme::plugin_metrics::gap(space::XXL))
        } else {
            right
        };
        let mut option = None;
        ui.scope_builder(room(controls), |ui| {
            ui.set_max_width(controls.width().min(most));
            column_heading(ui, tr("Options"));
            let mut rows = self.game_rows(host, source, game, &state, update, &sources);
            let panel = Id::unique(("game-streams", host_id, app_id, &game.install_id));
            let open = ui.data(|d| d.get_temp::<bool>(panel)).unwrap_or_default();
            let at = usize::from(
                rows.first()
                    .is_some_and(|row| matches!(row.act, RowAct::Update { .. })),
            );
            rows.insert(
                at,
                GameRow {
                    key: "stream".into(),
                    label: tr("Stream settings").to_owned(),
                    sub: None,
                    brief: None,
                    said: None,
                    enabled: true,
                    act: RowAct::Streams { panel, open },
                },
            );
            if open {
                rows.splice(at + 1..at + 1, self.stream_controls(host, &state));
            }
            // In one column with them the cards come before it.
            if beside || cards.is_none() {
                columns.push(ui.cursor().min);
            }
            option = rows.iter().find(|row| row.enabled).map(|r| r.key.clone());
            self.paint_rows(ui, &rows, host, commands);
            flush_group_run(ui.ctx());
            let end = ui.cursor().top();
            let notice = crate::ui::hub_conflict::draw_override_notice(
                ui,
                &host.native.hub,
                game.app_id,
                controls.left(),
                controls.left() + ui.available_width(),
                end,
            );
            bottom = bottom.max(notice.max(end));
        });
        if fronts {
            let second = placed.stage.bottom();
            let front = front::Front {
                second,
                lowest: lowest.unwrap_or(f32::NEG_INFINITY),
                option,
                columns,
                cards,
                down: false,
            };
            self.follow_front(ui, &placed, front, before.as_deref());
            // A few rows leave room for the page to go up whole.
            bottom = bottom.max(second + frame::page_rect(ui.ctx()).height());
        }
        ui.advance_cursor_after_rect(Rect::from_min_max(page.min, pos2(page.right(), bottom)));
    }

    /// The page of a game its PC no longer lists, opened from an old link or shortcut.
    fn game_gone(&mut self, ui: &mut Ui, view: &View<'_>, host: u64, app: u32) {
        let title = tr("This game is no longer in the PC’s library.");
        let placed = Stage {
            id: Id::unique("game-stage"),
            game: Id::unique(("stage", host, app)),
            picture: Picture::Plain,
            status: None,
            title,
            lines: Vec::new(),
            over: self.over_stage(ui.ctx()),
        }
        .show(ui);
        self.way_back(ui, view, placed.stage.top());
        let face = Face::new(None, tr("Back"), Tone::Quiet, Size::STAGE);
        let rect =
            Rect::from_min_size(placed.actions.min, vec2(face.width(ui), Size::STAGE.height));
        let back = button_in(ui, rect, Id::unique("game-gone-back"), face, true);
        self.focus_item(&back, "play", true);
        if back.clicked() {
            self.back_pressed = true;
        }
    }

    /// What the way back takes of a stage under the bar.
    pub(super) fn over_stage(&self, ctx: &egui::Context) -> f32 {
        if self.back_takes_a_line(ctx) {
            t::SIZE_TOUCH_MIN + crate::theme::plugin_metrics::gap(space::XS)
        } else {
            0.0
        }
    }

    /// Resume or Play, or what the PC needs first, then the monitor it starts on where there is a
    /// choice, Favourite and Options, and beside a round Play Quit game while it runs. Where there is
    /// no room for their words these are icons, and on a phone they go under a main button that needs
    /// the width.
    #[allow(clippy::too_many_arguments)]
    fn game_actions(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        source: &Source<'_>,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        problem: bool,
        monitor: Option<&monitor::Pill>,
        quit: Option<Dialog>,
        placed: &Placed,
        commands: &mut Vec<Command>,
    ) {
        let star = console::favourite_of(source, game);
        let starred = console::is_starred(source, game, &self.favourites);
        let star_does = if starred {
            en("Remove from favourites")
        } else {
            en("Add to favourites")
        };
        let star_said = tr(star_does);
        let star_icon = if starred { Icon::StarOn } else { Icon::Star };
        let target = GameTarget::Library {
            app: game.app_id,
            favourite: false,
        };
        let offer = placed.offer();
        let quit = quit.filter(|_| offer.round);
        let quits = quit.is_some();
        let (main, fit, way, retry_word) = self.game_buttons(
            ui, host, source, game, state, problem, monitor, quits, offer,
        );
        let (worded, star_word, options_word) = way.words();
        let retry = quiet(Icon::Refresh, retry_word, tr("Try again"), placed);
        let (play_rect, rest) = placed.buttons(&fit);
        let last = rest.last().copied().unwrap_or(play_rect);
        let mut rest = rest.into_iter();
        let mut place = || rest.next().expect("a place for each button");
        let play = button_in(
            ui,
            play_rect,
            Id::unique("game-play"),
            main.stage_face(placed, play_rect),
            main.enabled,
        );
        // A game that ended takes Quit game along: the focus goes to Play.
        let wanted = self.restore_key.as_ref().or(self.focused_key.as_ref());
        if !quits && matches!(self.dialog, Dialog::None) && wanted.is_some_and(|key| key == QUIT) {
            self.restore_key = Some("play".into());
        }
        if !main.enabled && self.restore_key.as_deref() == Some("play") {
            self.restore_key = None;
            self.focus_screen = true;
        }
        self.focus_item(&play, "play", main.enabled);
        let first_other = match monitor {
            _ if problem => "game-retry",
            Some(_) => "game-monitor",
            None if star.is_some() => "game-star",
            None => "game-options",
        };
        let first_other = Id::unique(first_other);
        let options_id = Id::unique("game-options");
        placed.sideways(&play, Some(first_other), options_id);
        fit.down(&play, first_other);
        if game_action_clicked(&play, host, game, main.label, main.working) {
            self.press_main(ui.ctx(), host, game, state, &main, commands);
        }
        let options = || options_of(host.id, game.app_id);
        if main.needs.is_none()
            && let Some(anchor) = menu_request_going(ui, &play, None, main.said)
        {
            self.open_menu(options(), anchor, "play".into());
        }
        // Beside a round Play a button says its name under it, not in a hint.
        let named = placed.round.is_some();
        let mut said = (play_rect, main.label.to_owned());
        let mut name = |r: Response, words: &str, hint: bool| {
            if named && safe_area::is_at(&r) {
                said = (r.rect, words.to_owned());
            }
            if hint && !named {
                r.on_hover_text(words)
            } else {
                r
            }
        };
        // With Play off, the first button that does something takes the focus: the D-pad has somewhere to
        // start.
        let mut first = !main.enabled;
        if problem {
            let rect = place();
            let r = button_in(ui, rect, Id::unique("game-retry"), retry, true);
            let r = name(r, tr("Try again"), false);
            self.focus_item(&r, "game-retry", std::mem::take(&mut first));
            if r.clicked() {
                commands.push(Command::ReadAppsAgain(host.id));
            }
        }
        if let Some(pill) = monitor {
            let words = if worded { pill.words.as_str() } else { "" };
            let face = quiet(Icon::Monitor, words, &pill.said, placed);
            let rect = place();
            let r = button_in(ui, rect, Id::unique("game-monitor"), face, true);
            let r = name(r, &pill.said, true);
            self.focus_item(&r, "monitor", std::mem::take(&mut first));
            if r.clicked() {
                let menu = Dialog::MonitorMenu {
                    host: host.id,
                    game: target,
                    play: false,
                };
                self.open_menu(menu, Anchor::Under(rect), "monitor".into());
            }
        }
        let face = quiet(star_icon, star_word, star_said, placed);
        let r = button_in(ui, place(), Id::unique("game-star"), face, star.is_some());
        let r = name(r, star_said, true);
        self.focus_item(
            &r,
            "favourite",
            star.is_some() && std::mem::take(&mut first),
        );
        if r.clicked()
            && let Some(star) = star
        {
            commands.push(Command::ToggleFavourite(star));
        }
        if let Some(anchor) = menu_request_going(ui, &r, None, star_does) {
            self.open_menu(options(), anchor, "favourite".into());
        }
        let face = quiet(Icon::Sliders, options_word, tr("Options"), placed);
        let rect = place();
        let r = button_in(ui, rect, Id::unique("game-options"), face, true);
        let r = name(r, tr("Options"), false);
        self.focus_item(&r, "options", std::mem::take(&mut first));
        if r.clicked() {
            self.open_menu(options(), Anchor::Below(rect), "options".into());
        }
        if let Some(asks) = quit {
            let face = Face::new(Some(Icon::Power), "", Tone::Danger, Size::STAGE)
                .said(tr("Quit game"))
                .on_art(placed.over_art);
            let r = button_in(ui, place(), Id::unique(QUIT), face, true);
            let r = name(r, tr("Quit game"), true);
            self.focus_item(&r, QUIT, false);
            if r.clicked() {
                self.focused_key = Some(QUIT.into());
                self.dialog = asks;
                self.focus_dialog = true;
            }
        }
        placed.say(ui, said.0, &said.1);
        if fit.under.is_some() {
            ui.advance_cursor_after_rect(play_rect.union(last));
        }
    }

    /// The monitor the game starts on, where there is a choice. Nothing to choose while Play is off.
    fn monitor_pill(
        &self,
        ui: &Ui,
        host: &Host,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
    ) -> Option<monitor::Pill> {
        let monitors = if state.can_play {
            let target = GameTarget::Library {
                app: game.app_id,
                favourite: false,
            };
            self.monitors_for(host, target)
        } else {
            &[]
        };
        let picked = host.record.launch_monitor.as_deref();
        (!monitors.is_empty()).then(|| monitor::pill(ui, monitors, picked))
    }

    /// How the page's buttons use what the stage offers them, and which of them say their word.
    #[allow(clippy::too_many_arguments)]
    fn game_buttons(
        &self,
        ui: &Ui,
        host: &Host,
        source: &Source<'_>,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        problem: bool,
        monitor: Option<&monitor::Pill>,
        quits: bool,
        offer: Offer,
    ) -> (MainAction, Fit, Way, &'static str) {
        let (gap, height) = (action_gap(), Size::STAGE.height);
        let width = |icon: Icon, words: &str| {
            Face::new(Some(icon), words, Tone::Quiet, Size::STAGE).width(ui)
        };
        let star = if console::is_starred(source, game, &self.favourites) {
            Icon::StarOn
        } else {
            Icon::Star
        };
        let widths = |way: Way| -> Vec<f32> {
            let (worded, star_word, options_word) = way.words();
            let pill = monitor.map(|pill| {
                let words = if worded { pill.words.as_str() } else { "" };
                width(Icon::Monitor, words)
            });
            let rest = [width(star, star_word), width(Icon::Sliders, options_word)];
            pill.into_iter().chain(rest).collect()
        };
        // Try again stands beside Play with its word, else as an icon there, else as one in the row under it.
        let icon = |words| problem.then(|| width(Icon::Refresh, words));
        let beside = |words| offer.width - icon(words).map_or(0.0, |width| width + gap);
        let play = self.main_action(ui, host, game, state, 0.0).label;
        let retry_word = [tr("Try again"), ""]
            .into_iter()
            .filter(|_| !offer.round)
            .find(|words| beside(words) >= MainAction::least_width(ui, play));
        let retry = icon(retry_word.unwrap_or_default());
        let below = usize::from(problem && !offer.round && retry_word.is_none());
        let whole = if below > 0 {
            offer.width
        } else {
            beside(retry_word.unwrap_or_default())
        };
        let count = 2.0 + f32::from(u8::from(monitor.is_some()));
        let beside_icons = whole - count * (height + gap);
        let most = if offer.wide { whole } else { beside_icons };
        let main = self.main_action(ui, host, game, state, most);
        let main_w = main.face().width(ui);
        let least = MainAction::least_width(ui, main.label);
        let under = !offer.round
            && (below > 0 || least > beside_icons)
            && (offer.wide || self.plugins.look.is_some());
        let row = count + below as f32;
        let share = (offer.width - (row - 1.0) * gap) / row;
        // Where the icons need all of the row, there is less between them.
        let (share, between) = if share < height {
            icon_row(offer.width, row as usize)
        } else {
            (share, gap)
        };
        let fits = |way: Way| {
            let widths = widths(way);
            if under {
                widths.iter().all(|&width| width <= share)
            } else {
                !offer.wide && main_w + widths.iter().sum::<f32>() + count * gap <= whole
            }
        };
        let way = [Way::Words, Way::Monitor, Way::Icons]
            .into_iter()
            .find(|&way| !offer.round && fits(way))
            .unwrap_or(Way::Icons);
        let mut rest = widths(way);
        if under {
            rest.fill(share);
        }
        let main_w = if under {
            whole
        } else {
            let left = (whole - rest.iter().sum::<f32>() - count * gap).max(height);
            if offer.wide { left } else { main_w.min(left) }
        };
        if let Some(retry) = retry {
            rest.insert(0, if below > 0 { share } else { retry });
        }
        if quits && offer.round {
            rest.push(height);
        }
        let fit = Fit {
            main: main_w,
            rest,
            // Try again stays beside Play.
            under: under.then_some(usize::from(problem) - below),
            between,
        };
        (main, fit, way, retry_word.unwrap_or_default())
    }
}

/// How much a game's buttons beside Play say, from the most words to none. The monitor keeps its name the longest: the
/// others' icons say what they do.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Words,
    Monitor,
    Icons,
}

impl Way {
    /// Whether the monitor has its name, and the words of Favourite and Options.
    fn words(self) -> (bool, &'static str, &'static str) {
        match self {
            Way::Words => (true, tr("Favourite"), tr("Options")),
            Way::Monitor => (true, "", ""),
            Way::Icons => (false, "", ""),
        }
    }
}

/// A button beside the main one.
fn quiet<'a>(icon: Icon, words: &'a str, said: &'a str, placed: &Placed) -> Face<'a> {
    Face::new(Some(icon), words, Tone::Quiet, Size::STAGE)
        .said(said)
        .on_art(placed.over_art)
}

/// The menu with everything else a game offers.
fn options_of(host: u64, app: u32) -> Dialog {
    Dialog::GameMenu {
        host,
        game: GameTarget::Library {
            app,
            favourite: false,
        },
    }
}

/// The heading of one of the page's columns, 12 over what it names, and 8 where the screen is low.
fn column_heading(ui: &mut Ui, words: &str) -> Rect {
    let font = if crate::theme::plugin::active().is_some() {
        semibold(t::TYPE_SECTION_SIZE)
    } else {
        bold(t::TYPE_SECTION_SIZE)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(words.to_owned(), font, *ON_SURFACE);
    let size = vec2(ui.available_width(), t::TYPE_SECTION_LINE);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, words));
    let at = pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, *ON_SURFACE);
    ui.add_space(if Form::of(ui.ctx()).is_low() {
        crate::theme::plugin_metrics::gap(space::S)
    } else {
        crate::theme::plugin_metrics::gap(space::M)
    });
    rect
}
