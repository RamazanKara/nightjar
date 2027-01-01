//! A PC's own list of apps: a cover for each, over them the game the PC runs with Resume and Quit game, and
//! the list's tools at the end of the page's head.

use super::availability::Availability;
use super::*;
use crate::ui::stage::{ACTION_GAP, Line, line_galley, line_width, paint_line};
use nightjar_policy::http::{App, AppControl, AppRole, PERMISSION_LAUNCH};
use std::sync::Arc;

impl Launcher {
    pub(in crate::ui) fn apps(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        id: u64,
        commands: &mut Vec<Command>,
    ) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let Some(host) = view.hosts.get(id) else {
            self.go(Screen::Hosts);
            return;
        };
        let state = Availability::of(host, self.refreshing_empty);
        if state != Availability::Empty || !matches!(host.apps, Apps::Loading) {
            self.refreshing_empty = None;
        }
        self.library_focus(ui, host, state);
        if !state.has_covers() {
            self.library_stage(ui, view, host, state, commands);
            return;
        }
        if self.tools_below {
            self.running_row(ui, host, commands);
        }
        match &host.apps {
            Apps::Loaded(apps) => self.app_covers(ui, view, host, apps, commands),
            _ => self.apps_on_their_way(ui, view, host, commands),
        }
    }

    /// The PC's apps as the page shows them. The sort chosen for Home orders them too; by title A to Z they
    /// stay as the PC arranged them. Hidden games are left out as off Home, unless asked for.
    fn pc_list(
        &self,
        view: &View<'_>,
        host: &Host,
        apps: &Arc<Vec<App>>,
    ) -> std::rc::Rc<console::PcAppsSlice> {
        let sources: Vec<Source> = view.hosts.list.iter().map(Source::of).collect();
        let library = self.library.get(&sources, &self.hidden_games);
        self.library.pc_apps(
            &Source::of(host),
            apps,
            &library,
            self.show_hidden_apps,
            self.home_sort(),
            &self.hidden_games,
        )
    }

    fn is_hidden_app(&self, host: &Host, app: &App) -> bool {
        self.show_hidden_apps
            && console::is_hidden(
                &Source::of(host),
                &app.uuid,
                app.id as u32,
                &self.hidden_games,
            )
    }

    pub(in crate::ui) fn focused_app(&self) -> Option<i32> {
        self.focused_key
            .as_deref()?
            .strip_prefix("app:")?
            .parse()
            .ok()
    }

    /// What a TV's head says of a PC's list: how many covers it has, and the one that has the focus with the
    /// word that would stand under it.
    pub(in crate::ui) fn apps_named(&self, view: &View<'_>, id: u64) -> (usize, Option<Named>) {
        let Some(host) = view.hosts.get(id) else {
            return (0, None);
        };
        let Apps::Loaded(apps) = &host.apps else {
            return (0, None);
        };
        let count = self.pc_list(view, host, apps).indices.len();
        let focused = self
            .focused_app()
            .and_then(|id| apps.iter().find(|app| app.id == id))
            .map(|app| {
                let running = running_app_id(host) == Some(app.id);
                let (badge, _) = standing(host, app, running, self.is_hidden_app(host, app));
                Named {
                    name: app.name.clone(),
                    says: badge.words(),
                }
            });
        (count, focused)
    }

    /// A cover for each app, and under them the way to the hidden ones.
    fn app_covers(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        host: &Host,
        apps: &Arc<Vec<App>>,
        commands: &mut Vec<Command>,
    ) {
        // A TV keeps captions even when the heading scrolls away. If the heading and a full
        // row would no longer fit together, try one more column before scrolling the page.
        // Measure from the start of the page, independent of scrolling and the pairing card.
        let mut grid = CoverGrid::on(ui, self.grid_cover(ui.ctx()));
        if self.tv {
            let above = ui.cursor().top() - ui.max_rect().top();
            let caption = Caption { lines: 2 };
            // The temporary trial bar shortens the scroll area, never the grid.
            let height = (ui.ctx().content_rect().height() - frame::foot(ui.ctx())).max(1.);
            let room =
                height - above - caption.height() - crate::theme::plugin_metrics::gap(space::S);
            if cover_height(grid.width) > room {
                let width = (ui.available_width() - POSTER_GAP * grid.columns as f32)
                    / (grid.columns + 1) as f32;
                let next = CoverGrid::on(ui, width.floor().max(1.0));
                if next.columns == grid.columns + 1 && cover_height(next.width) <= room {
                    grid = next;
                }
            }
        }
        // The first pairing opens this page: here is where its player reads that they can start.
        if self.settings.setup_card_host == Some(host.id) && self.setup_card(ui, view) {
            commands.push(Command::SaveSettings);
        }
        let list = self.pc_list(view, host, apps);
        let shown: Vec<&App> = list.indices.iter().map(|&idx| &apps[idx]).collect();
        let running = running_app_id(host);
        let standings: Vec<(Badge, &'static str)> = shown
            .iter()
            .map(|app| {
                let hidden = list.any_hidden && self.is_hidden_app(host, app);
                standing(host, app, running == Some(app.id), hidden)
            })
            .collect();
        let default = self.focus_screen.then(|| {
            running
                .and_then(|id| shown.iter().position(|app| app.id == id))
                .unwrap_or(0)
        });
        let mut pinned = Vec::with_capacity(3);
        if !shown.is_empty() {
            push_pinned_row(&mut pinned, default.map(|at| at / grid.columns));
        }
        for wanted in [&self.restore_key, &self.focused_key].into_iter().flatten() {
            let at = wanted
                .strip_prefix("app:")
                .and_then(|id| id.parse::<i32>().ok())
                .and_then(|id| shown.iter().position(|app| app.id == id));
            push_pinned_row(&mut pinned, at.map(|at| at / grid.columns));
        }
        let caption = |row: usize| {
            let badges = standings[grid.row(row, shown.len())].iter();
            Caption::for_row(badges.map(|(badge, _)| *badge), grid.width)
        };
        ui.spacing_mut().item_spacing.y = grid.row_gap;
        draw_culled_rows(
            ui,
            grid.rows(shown.len()),
            |row| cover_height(grid.width) + caption(row).height(),
            &pinned,
            |ui, row| {
                let before = self.focused_key.clone();
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = grid.gap;
                    for at in grid.row(row, shown.len()) {
                        let first = default == Some(at);
                        self.app_cover(
                            ui,
                            view,
                            host,
                            shown[at],
                            standings[at],
                            caption(row),
                            grid.width,
                            first,
                            commands,
                        );
                    }
                });
                self.centre_page_line(ui, before.as_deref(), row == 0);
            },
        );
        if list.any_hidden {
            let words = if self.show_hidden_apps {
                en("Hide hidden games")
            } else {
                en("Show hidden games")
            };
            let r = quiet_button(ui, words);
            self.focus_item(&r, "show-hidden", shown.is_empty());
            if r.clicked() {
                self.show_hidden_apps = !self.show_hidden_apps;
            }
        }
    }

    /// An app's cover: pressing it starts it, its menu offers the rest.
    #[allow(clippy::too_many_arguments)]
    fn app_cover(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        host: &Host,
        app: &App,
        (badge, go): (Badge, &'static str),
        caption: Caption,
        width: f32,
        first: bool,
        commands: &mut Vec<Command>,
    ) {
        let id = Id::unique(("cover-in", host.id, app.id));
        let art = shown_art(view, host.id, app.id as u32);
        let key = format!("app:{}", app.id);
        let response = poster(ui, &key, id, &app.name, art, badge, false, caption, width);
        request_cover(ui, view, host.id, app.id as u32, &response, commands);
        self.focus_card(&response, &key, &key, first);
        let image = Rect::from_min_size(response.rect.min, vec2(width, cover_height(width)));
        let dots = cover_dots(ui, &response, image);
        let target = (
            &host.record.unique_id,
            &app.name,
            &app.uuid,
            app.control,
            badge == Badge::Running,
        );
        if clicked_for(&response, target)
            && let Some(ask) = self.start_app(host, app, commands)
        {
            self.ask(ask);
        }
        if let Some(anchor) = menu_request_going(ui, &response, dots.as_ref(), go) {
            let menu = Dialog::GameMenu {
                host: host.id,
                game: GameTarget::Classic { app: app.id },
            };
            self.open_menu(menu, anchor, key);
        }
    }

    /// While the PC sends its list: the covers as they were last saved, else the places they will take.
    fn apps_on_their_way(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        host: &Host,
        commands: &mut Vec<Command>,
    ) {
        let saved = self.saved_apps(view, host);
        if saved.is_empty() {
            let words = tr("Loading the library…");
            let least = self.grid_cover(ui.ctx());
            loading_covers(ui, words, LOADING_ROWS, least);
        } else {
            self.saved_list(ui, view, host.id, &saved, commands);
        }
    }

    /// The end of the PC page's head: what the PC runs, where there is room, so nothing below moves when a game
    /// starts, then Refresh and View, which come and go together so neither moves while the list is read again.
    /// Returns the width they take from the title.
    pub(in crate::ui) fn apps_head(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        commands: &mut Vec<Command>,
    ) -> f32 {
        const TITLE_LEAST: f32 = 200.0;
        self.tools_below = false;
        let Some(working) = head_refresh(host, self.refreshing_empty) else {
            return 0.0;
        };
        let refresh = tr("Refresh");
        let face = |words: &'static str| {
            Face::new(Some(Icon::Refresh), words, Tone::Quiet, Size::CONTROL)
                .said(refresh)
                .working(working)
        };
        let height = Size::CONTROL.height;
        let row = ui.min_rect();
        let end = ui.available_rect_before_wrap().right();
        let whole = end - row.left();
        let beside = ACTION_GAP + height;
        let words = whole >= TITLE_LEAST + face(refresh).width(ui) + beside;
        let face = if words { face(refresh) } else { face("") };
        let tools = face.width(ui) + beside;
        let mut width = tools;
        if let Some(running) = RunningGame::of(ui, host) {
            // The whole title with a count comes first. It is measured rather than read off what is drawn, which
            // is cut to what this took from it last time. A TV's title is any app's name.
            let title = chrome::measure(ui, host.display_name(), bold(text::LARGE_TITLE))
                + chrome::measure(ui, " 000", regular(text::LARGE_TITLE));
            let title = title.max(if self.tv { 300.0 } else { 0.0 });
            let wanted = running.width(ui) + crate::theme::plugin_metrics::gap(space::XL);
            self.tools_below =
                title + crate::theme::plugin_metrics::gap(space::L) + wanted + tools > whole;
            if !self.tools_below {
                width += wanted;
                let at = pos2(end - width, row.center().y - height / 2.0);
                self.running_game(ui, host, &running, at, f32::INFINITY, commands);
            }
        }
        let top = row.center().y - height / 2.0;
        let rect = Rect::from_min_size(pos2(end - tools, top), vec2(face.width(ui), height));
        let r = button_in(ui, rect, Id::unique(("apps-refresh", host.id)), face, true);
        let r = if words { r } else { r.on_hover_text(refresh) };
        self.focus_item(&r, "apps-refresh", false);
        if r.clicked() && !working {
            commands.push(Command::Refresh(host.id));
        }
        let view = tr("View");
        let face = Face::new(Some(Icon::Sliders), "", Tone::Quiet, Size::CONTROL).said(view);
        let rect = Rect::from_min_size(pos2(end - height, top), Vec2::splat(height));
        let r =
            button_in(ui, rect, Id::unique(("apps-view", host.id)), face, true).on_hover_text(view);
        self.focus_item(&r, "apps-view", false);
        if r.clicked() {
            let menu = Dialog::ListView {
                host: Some(host.id),
            };
            self.open_menu(menu, Anchor::Below(rect), "apps-view".into());
        }
        width
    }

    /// What the PC runs in a row of its own over the covers. Nothing where nothing runs.
    pub(super) fn running_row(&mut self, ui: &mut Ui, host: &Host, commands: &mut Vec<Command>) {
        let Some(running) = RunningGame::of(ui, host) else {
            return;
        };
        let page = ui.available_rect_before_wrap();
        let bottom = self.running_game(ui, host, &running, page.min, page.width(), commands);
        ui.advance_cursor_after_rect(Rect::from_min_max(
            page.min,
            pos2(
                page.right(),
                bottom + crate::theme::plugin_metrics::gap(space::XL),
            ),
        ));
    }

    /// The name of the running game from `at` on, with Resume and Quit game after it where this device
    /// may. With less `room` than that takes the buttons go under the name. Returns where it ends.
    fn running_game(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        running: &RunningGame,
        at: Pos2,
        room: f32,
        commands: &mut Vec<Command>,
    ) -> f32 {
        let height = Size::CONTROL.height;
        let target = egui::util::hash(running_target(host));
        let go_w = running.resume_width(ui);
        let size = vec2(
            line_width(&running.line, &running.words),
            running.words.size().y,
        );
        let under = running.width(ui) > room;
        // The icon alone says Quit game where its words do not fit.
        let said = running.quit;
        let quit = quit_face(
            said,
            !under || go_w + quit_face(said, true).width(ui) <= room,
        );
        let quit_w = quit.width(ui);
        let (words, buttons) = if under {
            (
                at,
                at + vec2(0.0, size.y + crate::theme::plugin_metrics::gap(space::M)),
            )
        } else {
            (
                at + vec2(0.0, (height - size.y) / 2.0),
                at + vec2(size.x + NAME_GAP, 0.0),
            )
        };
        let id = Id::unique(("apps-running", host.id));
        ui.interact(Rect::from_min_size(words, size), id, Sense::hover())
            .widget_info(|| {
                let said = Badge::Running.said(&running.name);
                egui::WidgetInfo::labeled(egui::Role::Label, true, said)
            });
        paint_line(ui.painter(), words, &running.line, running.words.clone());
        let mut left = buttons.x;
        if let Some(app) = running.resume {
            // A phone's buttons share its width.
            let shares = under && frame::Form::of(ui.ctx()) == frame::Form::Phone;
            let width = match (shares, running.quits) {
                (true, true) => room - quit_w - ACTION_GAP,
                (true, false) => room,
                (false, _) => go_w - ACTION_GAP,
            };
            let rect = Rect::from_min_size(pos2(left, buttons.y), vec2(width, height));
            let said = trf("Resume {}", &[&running.name]);
            let face = resume_face().said(&said);
            let r = button_in(ui, rect, Id::unique(("apps-resume", host.id)), face, true);
            self.focus_item(&r, "apps-resume", false);
            if clicked_for(&r, (target, app)) {
                commands.push(PcAction::Resume(app).command(host.id));
            }
            left = rect.right() + ACTION_GAP;
        }
        if !running.quits {
            return if under && running.resume.is_none() {
                words.y + size.y
            } else {
                buttons.y + height
            };
        }
        let rect = Rect::from_min_size(pos2(left, buttons.y), vec2(quit_w, height));
        let r = button_in(ui, rect, Id::unique(("apps-quit", host.id)), quit, true);
        self.focus_item(&r, "apps-quit", false);
        if clicked_for(&r, target) {
            self.dialog = Dialog::ConfirmQuit {
                host: host.id,
                start: None,
                running: running_name(host),
                resume: None,
                named: host.running_app(),
            };
            self.focus_dialog = true;
        }
        rect.bottom()
    }
}

/// Between a running game's name and its buttons, and the most of the name that is shown.
const NAME_GAP: f32 = 16.0;
const NAME_MOST: f32 = 280.0;

/// The game a PC runs, as its page names it.
struct RunningGame {
    name: String,
    line: Line,
    words: Arc<egui::Galley>,
    /// The app Resume goes back into, unless the list contradicts it.
    resume: Option<i32>,
    /// Whether this device may quit it.
    quits: bool,
    /// The words for quitting it (`Host::quit_label`).
    quit: &'static str,
}

impl RunningGame {
    fn of(ui: &Ui, host: &Host) -> Option<Self> {
        host.running_app()?;
        let name = at_sentence_start(&running_name(host));
        let line = Line::new(name.clone(), *ON_SURFACE).dot(*OK);
        let words = line_galley(ui, &line, NAME_MOST.min(ui.max_rect().width()));
        Some(Self {
            name,
            line,
            words,
            resume: resume_target(host),
            quits: host.can_quit_running(),
            quit: tr(host.quit_label()),
        })
    }

    /// What Resume takes with the gap after it.
    fn resume_width(&self, ui: &Ui) -> f32 {
        self.resume
            .map_or(0.0, |_| resume_face().width(ui) + ACTION_GAP)
    }

    /// The name and the buttons side by side.
    fn width(&self, ui: &Ui) -> f32 {
        let name = line_width(&self.line, &self.words) + NAME_GAP;
        let quit = if self.quits {
            quit_face(self.quit, true).width(ui)
        } else {
            0.0
        };
        name + self.resume_width(ui) + quit
    }
}

fn resume_face<'a>() -> Face<'a> {
    Face::new(Some(Icon::Play), tr("Resume"), Tone::Primary, Size::CONTROL)
}

fn quit_face(said: &'static str, words: bool) -> Face<'static> {
    let shown = if words { said } else { "" };
    Face::new(Some(Icon::Power), shown, Tone::Quiet, Size::CONTROL).said(said)
}

/// A cover a TV's head names: what stands under it on other screens.
pub(in crate::ui) struct Named {
    pub name: String,
    pub says: Option<std::borrow::Cow<'static, str>>,
}

/// How an app of a PC's list stands: the word under its cover, and what pressing it does. A control can ask
/// first or join a session in another role, so Play is promised only for an ordinary app, with nothing
/// running, on a PC that lets this device start things.
fn standing(host: &Host, app: &App, running: bool, hidden: bool) -> (Badge, &'static str) {
    if running {
        return (Badge::Running, en("Resume"));
    }
    let says = |words: &'static str| (Badge::Says(words), en("Open"));
    if hidden {
        return says(tr("Hidden"));
    }
    match app.control {
        AppControl::DisconnectMonitor | AppControl::DisconnectInput => says(tr("Leave")),
        AppControl::Terminate => says(tr(host.quit_label())),
        _ if app.role(false) == AppRole::RemoteMonitor => says(tr("View only")),
        AppControl::Input => says(tr("Input-only")),
        AppControl::Resume | AppControl::RunningGame => (Badge::Says(tr("Resume")), en("Resume")),
        AppControl::None if host.running_app().is_none() && may_launch(host) => {
            (Badge::None, en("Play"))
        }
        _ => (Badge::None, en("Open")),
    }
}

/// Hosts that omit Permission let every paired device start apps.
fn may_launch(host: &Host) -> bool {
    host.info
        .as_ref()
        .is_none_or(|info| info.capabilities.has_permission(PERMISSION_LAUNCH))
}
