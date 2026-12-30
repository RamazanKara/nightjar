//! A game's page puts the artwork, time played and game information first. Stream controls
//! stay together under a single disclosure.

use super::design_tokens as t;
use super::dialogs::{open_game_of, picture_of};
use super::frame::Form;
use super::glass;
use super::home::{Known, MainAction, game_lines, live_running};
use super::stage::{ACTION_GAP, Line, Picture, Placed, Stage};
use super::*;
use egui::Shape;

mod about;
mod blocks;
pub(super) mod monitor;
mod rows;

/// What a row of the page does when chosen.
enum RowAct {
    Streams {
        panel: Id,
        open: bool,
    },
    Store(u32),
    Settings(nightjar_policy::http::App),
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
            RowAct::Store(_) => Some(Icon::Download),
            RowAct::CopyLink(_) => Some(Icon::Link),
            RowAct::Picture(_) => Some(Icon::Picture),
            RowAct::Shortcut(_) => Some(Icon::Plus),
            RowAct::Update { .. } => Some(Icon::Download),
            _ => Some(Icon::Right),
        }
    }
}

/// Under this width the two columns stand under each other.
const COLUMNS_FROM: f32 = 680.0;
/// The widest the rows get when nothing stands beside them.
const ROWS_MOST: f32 = t::LAYOUT_SETTINGS_MAX_WIDTH;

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
            commands.push(Command::WantFacts(vec![looked_up]));
        }

        let running = live_running(host, &state);
        let minutes = source
            .playtime_minutes
            .and_then(|minutes| minutes.get(&game.install_id).copied());
        let mut known = Known::of(game, minutes, view.hosts);
        let update = console::update_line(source, game)
            .filter(|_| state.detail.state == GameState::Idle && !game.running);
        known.update = update;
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
        let mut lines: Vec<Line> = note.or(facts_line).into_iter().collect();
        if let Some(why) = &problem {
            lines.push(Line::new(why.clone(), *ERROR).rows(3));
        }
        let picture = self.stage_picture(ui, view, host, app_id, &game.title, Some(game), commands);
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
            self.plugins.look.as_deref(),
            true,
            view.hosts.facts(&facts_key),
        );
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
            _ if placed.upright => crate::theme::plugin_metrics::gap(space::XXL),
            Form::Desktop => crate::theme::plugin_metrics::gap(space::L),
            _ => crate::theme::plugin_metrics::gap(space::XS),
        });
        let facts = view
            .hosts
            .facts(&facts_key)
            .filter(|f| about::says_something(f));
        use nightjar_policy::plugin::{Block, Facts as Style};
        let minutes = minutes.or(game.playtime_minutes);
        let personal = about::personal(source, game, steam);
        let recipe = self.plugins.look.as_ref().map(|l| &l.parts.game);
        let blocks = recipe
            .map(|p| p.blocks.as_slice())
            .filter(|b| !b.is_empty());
        let alike = blocks.is_some_and(|b| b.contains(&Block::Alike));
        let style = recipe.map_or(Style::Line, |p| p.facts);
        let blocks = blocks.map(|b| [b.contains(&Block::Ratings), b.contains(&Block::Time)]);
        let floor =
            self.plugins.look.as_ref().is_some_and(|l| {
                l.parts.background.kind == nightjar_policy::plugin::Background::Floor
            });
        if style == Style::Tiles
            && let Some(l) = &self.plugins.look
            && l.parts.game.stage != nightjar_policy::plugin::Stage::Center
        {
            blocks::tiles(ui, facts, minutes, l.parts.shape.surface);
        }
        let store = if facts.is_none_or(|f| f.steam_id.is_none())
            && host.paired()
            && library::has_list_access(host)
        {
            steam.and_then(|id| rows::store_lookup(view.hosts, id, &facts_key, commands))
        } else {
            None
        };
        let page = ui.available_rect_before_wrap();
        let gap = if form == Form::Desktop {
            crate::theme::plugin_metrics::gap(space::XXXL)
        } else {
            crate::theme::plugin_metrics::gap(space::XXL)
        };
        let clips = self.dvr_clips.state_for(host_id).is_some_and(|open| {
            open.clips.iter().any(|clip| {
                clip.app_title == game.title && rubylight_native_api::dvr::valid_clip_id(&clip.id)
            })
        });
        let info = facts.is_some() || !personal.is_empty() || store.is_some();
        let about = info || clips;
        let beside = about && page.width() >= COLUMNS_FROM && !frame::is_narrow(ui.ctx());
        // iPhone Duo open and held sideways: a column at each side of its fold.
        let columns = safe_area::duo_columns(ui.ctx(), page.left(), page.right());
        let (left, right) = match columns {
            Some([left, right]) if beside => (
                Rect::from_x_y_ranges(left, page.y_range()),
                Rect::from_x_y_ranges(right, page.y_range()),
            ),
            _ if beside => {
                let half = ((page.width() - gap) / 2.0).floor();
                (
                    page.with_max_x(page.left() + half),
                    page.with_min_x(page.left() + half + gap),
                )
            }
            _ => (page, page),
        };
        let mut bottom = page.top();
        let room = |rect: Rect| {
            UiBuilder::new()
                .max_rect(rect)
                .layout(Layout::top_down(Align::Min))
        };
        if about {
            ui.scope_builder(room(left), |ui| {
                ui.set_max_width(left.width().min(ROWS_MOST));
                let panel = floor.then(|| ui.painter().add(Shape::Noop));
                if clips {
                    column_heading(ui, tr("Clips"));
                    self.clip_rows(ui, host_id, |clip| clip.app_title == game.title);
                    ui.add_space(crate::theme::plugin_metrics::gap(space::XL));
                }
                if info {
                    about::show(ui, facts, personal, self.tv, blocks, style, minutes);
                }
                if alike {
                    self.alike(ui, view, &sources, &facts_key, commands);
                }
                if let Some(store) = store {
                    self.paint_rows(ui, &[store], host, commands);
                    flush_group_run(ui.ctx());
                }
                if let Some(slot) = panel {
                    ui.painter().set(
                        slot,
                        Shape::rect_filled(ui.min_rect().expand(10.), 0., *SURFACE),
                    );
                }
                bottom = ui.cursor().top();
            });
        }
        let controls = if about && !beside {
            right.with_min_y(bottom + crate::theme::plugin_metrics::gap(space::XXL))
        } else {
            right
        };
        ui.scope_builder(room(controls), |ui| {
            ui.set_max_width(controls.width().min(ROWS_MOST));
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
    /// choice, Favourite and Options. Where there is no room for their words these are icons, and on
    /// a phone they go under a main button that needs the width.
    #[allow(clippy::too_many_arguments)]
    fn game_actions(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        source: &Source<'_>,
        game: &rubylight_native_api::library::Game,
        state: &PlayState,
        problem: bool,
        placed: &Placed,
        commands: &mut Vec<Command>,
    ) {
        let room = placed.actions;
        let gap = if self.plugins.look.is_some() {
            18.
        } else {
            ACTION_GAP
        };
        let height = Size::STAGE.height;
        let star = console::favourite_of(source, game);
        let starred = console::is_starred(source, game, &self.favourites);
        let star_does = if starred {
            en("Remove from favourites")
        } else {
            en("Add to favourites")
        };
        let star_said = tr(star_does);
        let star_icon = if starred { Icon::StarOn } else { Icon::Star };
        let retry = quiet(Icon::Refresh, tr("Try again"), tr("Try again"), placed);
        let retry_w = if problem { retry.width(ui) + gap } else { 0.0 };
        let target = GameTarget::Library {
            app: game.app_id,
            favourite: false,
        };
        // Nothing to choose while Play is off.
        let monitors = if state.can_play {
            self.monitors_for(host, target)
        } else {
            &[]
        };
        let picked = host.record.launch_monitor.as_deref();
        let monitor = (!monitors.is_empty()).then(|| monitor::pill(ui, monitors, picked));
        let monitor_face = |worded: bool| {
            monitor.as_ref().map(|pill| {
                let words = if worded { pill.words.as_str() } else { "" };
                quiet(Icon::Monitor, words, &pill.said, placed)
            })
        };
        let words = [
            quiet(star_icon, tr("Favourite"), star_said, placed),
            quiet(Icon::Sliders, tr("Options"), tr("Options"), placed),
        ];
        let icons = [
            quiet(star_icon, "", star_said, placed),
            quiet(Icon::Sliders, "", tr("Options"), placed),
        ];
        // From the most words to none. The monitor keeps its name the longest: the others' icons
        // say what they do.
        let mut ways: Vec<Vec<Face<'_>>> = Vec::new();
        for (worded, rest) in [(true, words), (true, icons), (false, icons)] {
            ways.push(monitor_face(worded).into_iter().chain(rest).collect());
        }
        let center = room.height() > height && !problem && monitor.is_none();
        let count = ways[0].len() as f32;
        let phone = Form::of(ui.ctx()) == Form::Phone;
        let whole = room.width() - retry_w;
        let beside_icons = whole - count * (height + gap);
        let most = if phone { whole } else { beside_icons };
        let main: MainAction = self.main_action(ui, host, game, state, most);
        let main_w = main.face().width(ui);
        let under = !center && phone && MainAction::least_width(ui, main.label) > beside_icons;
        if under
            && self
                .plugins
                .look
                .as_ref()
                .is_some_and(|p| p.parts.game.stage != nightjar_policy::plugin::Stage::Side)
        {
            // The alternate stage reserves one row. At large text sizes a
            // phone can need the secondary controls on their own line.
            ui.add_space(height + gap);
        }
        let share = (room.width() - (count - 1.0) * gap) / count;
        let fits = |faces: &[Face<'_>]| {
            let mut widths = faces.iter().map(|face| face.width(ui));
            if under {
                widths.all(|width| width <= share)
            } else {
                !phone && main_w + widths.sum::<f32>() + count * gap <= whole
            }
        };
        let faces = ways
            .iter()
            .find(|faces| !center && fits(faces))
            .unwrap_or_else(|| ways.last().expect("the icons"));
        let widths: Vec<f32> = faces
            .iter()
            .map(|face| if under { share } else { face.width(ui) })
            .collect();
        let width = if under {
            whole
        } else {
            let left = (whole - widths.iter().sum::<f32>() - count * gap).max(height);
            if phone { left } else { main_w.min(left) }
        };
        let mut next = room.min;
        let mut index = 0;
        let mut place = |width: f32, on_next_row: bool| {
            if center {
                let x = 0.5 * (room.height() + height) + gap;
                let (offset, edge) = match index {
                    0 => (0., room.height()),
                    1 => (-x, height),
                    _ => (x, height),
                };
                index += 1;
                return Rect::from_center_size(room.center() + vec2(offset, 0.), Vec2::splat(edge));
            }
            if on_next_row {
                next = pos2(room.left(), room.top() + height + gap);
            }
            let rect = Rect::from_min_size(next, vec2(width, height));
            next.x = rect.right() + gap;
            rect
        };

        let play_rect = place(width, false);
        let play = button_in(
            ui,
            play_rect,
            Id::unique("game-play"),
            main.stage_face(ui, placed, center),
            main.enabled,
        );
        if !main.enabled && self.restore_key.as_deref() == Some("play") {
            self.restore_key = None;
            self.focus_screen = true;
        }
        self.focus_item(&play, "play", main.enabled);
        if game_action_clicked(&play, host, game, main.label, main.working) {
            self.press_main(ui.ctx(), host, game, state, &main, commands);
        }
        let options = || options_of(host.id, game.app_id);
        if main.needs.is_none()
            && let Some(anchor) = menu_request_going(ui, &play, None, main.said)
        {
            self.open_menu(options(), anchor, "play".into());
        }
        // With Play off, the first button that does something takes the focus: the D-pad has somewhere to
        // start.
        let mut first = !main.enabled;
        if problem {
            let rect = place(retry_w - gap, false);
            let r = button_in(ui, rect, Id::unique("game-retry"), retry, true);
            self.focus_item(&r, "game-retry", std::mem::take(&mut first));
            if r.clicked() {
                commands.push(Command::ReadAppsAgain(host.id));
            }
        }
        let mut buttons = faces.iter().zip(&widths);
        let mut next_row = under;
        if let Some(pill) = &monitor {
            let (face, width) = buttons.next().expect("the monitor's face");
            let rect = place(*width, std::mem::take(&mut next_row));
            let r = button_in(ui, rect, Id::unique("game-monitor"), *face, true)
                .on_hover_text(&pill.said);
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
        let (face, width) = buttons.next().expect("Favourite's face");
        let rect = place(*width, next_row);
        let r = button_in(ui, rect, Id::unique("game-star"), *face, star.is_some())
            .on_hover_text(star_said);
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
        let (face, width) = buttons.next().expect("Options' face");
        let rect = place(*width, false);
        let r = button_in(ui, rect, Id::unique("game-options"), *face, true);
        self.focus_item(&r, "options", std::mem::take(&mut first));
        if r.clicked() {
            self.open_menu(options(), Anchor::Below(rect), "options".into());
        }
        if under {
            ui.advance_cursor_after_rect(Rect::from_min_max(room.min, rect.max));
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
