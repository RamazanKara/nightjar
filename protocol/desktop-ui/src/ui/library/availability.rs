//! What stands in the way of a PC's own library. Reachability, pairing and app-list access take priority over
//! a previous list or a read still in flight. Opening this page never starts a stream or a wake.

use std::borrow::Cow;

use super::*;
use crate::ui::stage::{ACTION_GAP, Line, Picture, Placed, Stage};
use nightjar_policy::http::{PERMISSION_LAUNCH, PERMISSION_LIST, PERMISSION_VIEW};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Availability {
    Checking,
    Offline,
    Pair,
    Permission,
    Unread,
    Loading,
    Failed,
    Empty,
    Ready,
}

impl Availability {
    pub(super) fn of(host: &Host, refreshing_empty: Option<u64>) -> Self {
        match host.reach {
            Reach::Unknown => return Self::Checking,
            Reach::Offline => {
                return if host.checking {
                    Self::Checking
                } else {
                    Self::Offline
                };
            }
            Reach::Online => {}
        }
        if !host.paired() {
            return Self::Pair;
        }
        if !has_list_access(host) {
            return Self::Permission;
        }
        match &host.apps {
            Apps::NotLoaded => Self::Unread,
            Apps::Loading if refreshing_empty == Some(host.id) => Self::Empty,
            Apps::Loading => Self::Loading,
            Apps::Failed(_) => Self::Failed,
            Apps::Loaded(apps) if apps.is_empty() => Self::Empty,
            Apps::Loaded(_) => Self::Ready,
        }
    }

    fn checking(self, host: &Host) -> bool {
        !matches!(self, Self::Ready | Self::Loading | Self::Pair)
            && (host.checking || (self == Self::Empty && matches!(host.apps, Apps::Loading)))
    }

    fn may_show_saved(self, host: &Host) -> bool {
        matches!(
            self,
            Self::Offline | Self::Checking | Self::Unread | Self::Failed | Self::Loading
        ) && host.paired()
            && has_list_access(host)
    }

    /// Whether the page shows covers under its head: the list, or its places while it is on its way.
    /// Everything else is a stage that says what stands in the way.
    pub(super) fn has_covers(self) -> bool {
        matches!(self, Self::Ready | Self::Loading)
    }

    /// What is the matter, and what to do about it.
    fn message(self, host: &Host) -> (Cow<'static, str>, Cow<'static, str>) {
        match self {
            Self::Checking => (Cow::Borrowed(tr("Connecting")), Cow::Borrowed("")),
            Self::Offline => (
                Cow::Borrowed(tr("PC unreachable")),
                Cow::Borrowed(crate::ui::pcs::offline_guidance(host).unwrap_or("")),
            ),
            Self::Pair => (
                Cow::Borrowed(tr("Pair with this PC first")),
                Cow::Borrowed(""),
            ),
            Self::Permission => (
                Cow::Borrowed(tr("Library access required")),
                Cow::Borrowed(tr(
                    "In the PC’s streaming app, allow this device to list apps, then refresh here.",
                )),
            ),
            Self::Failed => (
                Cow::Borrowed(tr("Library unavailable")),
                Cow::Borrowed(tr(
                    "Couldn’t load the library. Check the PC’s streaming app and connection, then try again.",
                )),
            ),
            Self::Empty if is_join_only_guest(host) => (
                Cow::Borrowed(tr("Nobody is playing right now")),
                Cow::Owned(trf(
                    "When {} starts a game, it shows up here and you can join.",
                    &[&host.display_name()],
                )),
            ),
            Self::Empty => (
                Cow::Borrowed(tr("No apps shared yet")),
                Cow::Borrowed(tr(
                    "On the PC, add a game or app in the streaming app, then refresh here.",
                )),
            ),
            Self::Unread | Self::Loading | Self::Ready => (Cow::Borrowed(""), Cow::Borrowed("")),
        }
    }
}

/// Hosts that omit Permission allow the usual app-list request.
pub(in crate::ui) fn has_list_access(host: &Host) -> bool {
    host.info
        .as_ref()
        .is_none_or(|info| info.capabilities.has_permission(PERMISSION_LIST))
}

/// Hosts paired from an invite (or otherwise restricted to joining a running game without launch
/// access) grant list+view without launch and report an empty app list while nobody is playing.
pub(in crate::ui) fn is_join_only_guest(host: &Host) -> bool {
    host.info.as_ref().is_some_and(|info| {
        info.capabilities.has_permission(PERMISSION_LIST)
            && info.capabilities.has_permission(PERMISSION_VIEW)
            && !info.capabilities.has_permission(PERMISSION_LAUNCH)
    }) || host.native.capabilities.as_ref().is_some_and(|caps| {
        caps.capabilities.permissions.list
            && caps.capabilities.permissions.view
            && !caps.capabilities.permissions.launch
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Wake,
    Pair,
    Check,
    Retry,
    Refresh,
    Checking,
    Pcs,
}

impl Action {
    fn parts(self) -> (&'static str, Icon, &'static str) {
        match self {
            Self::Wake => ("library-wake", Icon::Power, tr("Wake up")),
            Self::Pair => ("library-pair", Icon::Key, tr("Pair")),
            Self::Check => ("library-check", Icon::Refresh, tr("Check again")),
            Self::Retry => ("library-check", Icon::Refresh, tr("Try again")),
            Self::Refresh => ("library-check", Icon::Refresh, tr("Refresh")),
            Self::Checking => ("library-check", Icon::Refresh, tr("Checking…")),
            Self::Pcs => ("library-pcs", Icon::Monitor, tr("Go to PCs")),
        }
    }
}

impl Launcher {
    /// Resolve Wake-on-LAN for the launcher and its command handler. Without a
    /// PC this gives the active profile's default. Most frames have no override.
    pub fn wake_enabled_for(&self, record: Option<&crate::config::HostRecord>) -> bool {
        let profile = self
            .active_profile()
            .filter(|p| p.settings.has(&["wake_on_lan"]))
            .map(|p| p.settings.apply(&self.settings));
        let base = profile.as_ref().unwrap_or(&self.settings);
        record
            .and_then(|r| r.settings.as_ref())
            .filter(|pc| pc.has(&["wake_on_lan"]))
            .map_or(base.wake_on_lan, |pc| pc.apply(base).wake_on_lan)
    }

    pub fn wake_availability(&self, record: &crate::config::HostRecord) -> WakeAvailability {
        if !self.wake_enabled_for(Some(record)) {
            WakeAvailability::Disabled
        } else if record.can_wake() {
            WakeAvailability::Ready
        } else {
            WakeAvailability::NoAddress
        }
    }

    /// A saved MAC alone does not mean this PC can be offered Wake up.
    pub(in crate::ui) fn can_wake(&self, host: &Host) -> bool {
        self.wake_availability(&host.record) == WakeAvailability::Ready
    }

    /// A check, wake or refresh may replace the focused button or a whole grid. Hand focus to
    /// the new content only when the user has not moved to a persistent control in the meantime.
    pub(super) fn library_focus(&mut self, ui: &Ui, host: &Host, state: Availability) {
        use Availability::*;
        if !ui.is_enabled() {
            return;
        }
        let next = (state, state.checking(host));
        let last = ui.ctx().data_mut(|data| {
            let previous =
                data.get_temp_mut_or_insert_with(Id::unique(("apps-state", host.id)), || next);
            std::mem::replace(previous, next)
        });
        if last == next || self.restore_key.is_some() {
            return;
        }
        let Some(key) = self.focused_key.as_deref() else {
            return;
        };
        let grid = matches!(state, Ready | Loading);
        let gone = match key {
            "library-pcs" => grid,
            "apps-refresh" | "apps-view" => !grid,
            "apps-resume" | "apps-quit" => matches!(state, Offline | Permission | Pair | Checking),
            "library-check" if !grid && state != Pair && !next.1 => {
                // A failed check must never leave a repeated button press aimed at Wake up.
                self.restore_key = Some(key.to_owned());
                true
            }
            _ if key.starts_with("saved:") => {
                if state == Ready {
                    self.restore_key = Some(key.replacen("saved:", "app:", 1));
                }
                matches!(state, Ready | Empty | Permission | Pair)
            }
            _ if key.starts_with("app:") => {
                if state.may_show_saved(host) && host.library().is_some() {
                    self.restore_key = Some(key.replacen("app:", "saved:", 1));
                }
                state != Ready
            }
            _ => key.starts_with("library-") || key == "show-hidden",
        };
        if gone {
            self.focus_screen = true;
        }
    }

    /// Whether a PC's page is a stage: its list is not here and not on its way.
    pub(in crate::ui) fn library_staged(&self, view: &View<'_>, id: u64) -> bool {
        view.hosts
            .get(id)
            .is_some_and(|host| !Availability::of(host, self.refreshing_empty).has_covers())
    }

    /// A PC whose covers are not here: its name, what stands in the way and what helps, then the list as it
    /// was last saved.
    pub(super) fn library_stage(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        host: &Host,
        state: Availability,
        commands: &mut Vec<Command>,
    ) {
        use Availability::*;
        let (matter, guidance) = state.message(host);
        let mut lines = Vec::new();
        if !matter.is_empty() {
            let line = Line::new(matter, *ON_SURFACE).rows(2);
            lines.push(match state {
                Offline => line.dot(*OUTLINE),
                _ => line,
            });
        }
        if !guidance.is_empty() {
            lines.push(Line::new(guidance, *ON_SURFACE_VARIANT).rows(6));
        }
        if state == Failed
            && let Apps::Failed(why) = &host.apps
            && !why.trim().is_empty()
        {
            lines.push(Line::new(tr(why), *ERROR).rows(4));
        }
        let placed = Stage {
            id: Id::unique("library-stage"),
            game: Id::unique(("no-library", host.id)),
            picture: Picture::Plain,
            status: None,
            title: host.display_name(),
            lines,
            over: self.over_stage(ui.ctx()),
        }
        .show(ui);
        let heading = ui.interact(placed.title, Id::unique("library-title"), Sense::hover());
        heading.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Heading, true, host.display_name())
        });
        self.way_back(ui, view, placed.stage.top());

        let wake = state == Offline && self.can_wake(host);
        let actions: &[Action] = match state {
            Pair => &[Action::Pair, Action::Pcs],
            Offline if wake => &[Action::Wake, Action::Check, Action::Pcs],
            _ if state.checking(host) => &[Action::Checking, Action::Pcs],
            Offline | Checking => &[Action::Check, Action::Pcs],
            Failed => &[Action::Retry, Action::Pcs],
            _ => &[Action::Refresh, Action::Pcs],
        };
        // Resume is what a PC that runs a game is about, whatever became of its list.
        let runs = matches!(state, Unread | Failed | Empty) && host.running_app().is_some();
        let tone = if runs { Tone::Quiet } else { Tone::Primary };
        self.library_actions(ui, host, state, actions, tone, &placed, commands);
        if runs {
            ui.add_space(crate::theme::plugin_metrics::gap(space::S));
            self.running_row(ui, host, commands);
        }
        if state.may_show_saved(host) {
            let saved = self.saved_apps(view, host);
            if !saved.is_empty() {
                self.saved_list(ui, view, host.id, &saved, commands);
            }
        }
    }

    /// The ways on, the one that helps most first. Where there is no room for the words of the others they
    /// are icons.
    #[allow(clippy::too_many_arguments)]
    fn library_actions(
        &mut self,
        ui: &mut Ui,
        host: &Host,
        state: Availability,
        actions: &[Action],
        tone: Tone,
        placed: &Placed,
        commands: &mut Vec<Command>,
    ) {
        let id = host.id;
        let room = placed.actions;
        let height = Size::STAGE.height;
        let main = |action: Action| {
            let (_, icon, words) = action.parts();
            Face::new(Some(icon), words, tone, Size::PLAY).working(action == Action::Checking)
        };
        let other = |action: Action, words: bool| {
            let (_, icon, said) = action.parts();
            let shown = if words { said } else { "" };
            Face::new(Some(icon), shown, Tone::Quiet, Size::STAGE).said(said)
        };
        // Checking takes the place of Check again: the first keeps the room of either.
        let wanted = main(actions[0])
            .width(ui)
            .max(main(Action::Checking).width(ui));
        let rest = |words: bool| -> f32 {
            let width = |action: &Action| other(*action, words).width(ui) + ACTION_GAP;
            actions[1..].iter().map(width).sum()
        };
        let phone = frame::Form::of(ui.ctx()) == frame::Form::Phone;
        let words = !phone && wanted + rest(true) <= room.width();
        let left = room.width() - rest(words);
        let first_w = if phone { left } else { wanted.min(left) };
        let mut x = room.left();
        for (index, &action) in actions.iter().enumerate() {
            let (key, _, said) = action.parts();
            let face = if index == 0 {
                main(action)
            } else {
                other(action, words)
            };
            let width = if index == 0 { first_w } else { face.width(ui) };
            let rect = Rect::from_min_size(pos2(x, room.top()), vec2(width, height));
            x = rect.right() + ACTION_GAP;
            let enabled = action != Action::Checking;
            let mut button = button_in(ui, rect, Id::unique((key, id)), face, enabled);
            if index > 0 && !words {
                button = button.on_hover_text(said);
            }
            if action != Action::Pcs {
                ui.ctx().accesskit_node_builder(button.id, |node| {
                    node.set_description(host.display_name())
                });
            }
            self.focus_item(&button, key, index == 0);
            if index > 0 && button.has_focus() {
                self.focus_screen = false;
            }
            if button.clicked() {
                match action {
                    Action::Pcs => self.go_destination(Screen::Hosts, commands),
                    Action::Wake | Action::Pair => {
                        // Their modal temporarily owns input. Restore the page on cancel.
                        self.focus_screen = true;
                        commands.push(if action == Action::Wake {
                            Command::Wake(id)
                        } else {
                            Command::Pair(id)
                        });
                    }
                    Action::Check | Action::Retry | Action::Refresh => {
                        self.refreshing_empty = (state == Availability::Empty).then_some(id);
                        commands.push(Command::Refresh(id));
                    }
                    Action::Checking => {}
                }
            }
        }
    }
}

/// An app of a PC's last saved list. Only one of its native library has a page to open.
pub(super) struct SavedGame<'a> {
    app: u32,
    title: &'a str,
    details: bool,
}

impl Launcher {
    /// Prefer the PC's own saved titles. The merged library is useful for hidden-game filtering
    /// but its preferred copy can belong to a different PC.
    pub(super) fn saved_apps<'a>(&self, view: &View<'_>, host: &'a Host) -> Vec<SavedGame<'a>> {
        let cached = host.library().filter(|l| !l.games.is_empty());
        if cached.is_none() && !matches!(&host.apps, Apps::Loaded(apps) if !apps.is_empty()) {
            return Vec::new();
        }
        let sources: Vec<_> = view.hosts.list.iter().map(Source::of).collect();
        let library = self.library.get(&sources, &self.hidden_games);
        if let Some(saved) = cached {
            return saved
                .games
                .iter()
                .filter(|game| library.shown_entry_for(host.id, game.app_id).is_some())
                .map(|game| SavedGame {
                    app: game.app_id,
                    title: &game.title,
                    details: true,
                })
                .collect();
        }
        // A PC can drop out after /applist arrived but before its native library did.
        // These names have no corresponding detail page yet. Keep them read-only.
        let Apps::Loaded(apps) = &host.apps else {
            return Vec::new();
        };
        let list = self.library.pc_apps(
            &Source::of(host),
            apps,
            &library,
            false,
            self.home_sort(),
            &self.hidden_games,
        );
        list.indices
            .iter()
            .map(|&index| &apps[index])
            .filter(|app| app.control == nightjar_policy::http::AppControl::None)
            .map(|app| SavedGame {
                app: app.id as u32,
                title: &app.name,
                details: false,
            })
            .collect()
    }

    /// The covers of a PC's last saved list, and that they are.
    pub(super) fn saved_list(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        host: u64,
        games: &[SavedGame<'_>],
        commands: &mut Vec<Command>,
    ) {
        ui.label(
            RichText::new(tr("Showing the last saved list."))
                .font(regular(text::BODY))
                .color(ON_SURFACE_VARIANT),
        );
        ui.add_space(crate::theme::plugin_metrics::gap(space::M));
        let grid = CoverGrid::on(ui, self.grid_cover(ui.ctx()));
        let mut pinned = Vec::new();
        for key in [&self.restore_key, &self.focused_key].into_iter().flatten() {
            let at = key
                .strip_prefix("saved:")
                .and_then(|id| id.parse::<u32>().ok())
                .and_then(|id| games.iter().position(|game| game.app == id));
            push_pinned_row(&mut pinned, at.map(|at| at / grid.columns));
        }
        ui.spacing_mut().item_spacing.y = grid.row_gap;
        draw_culled_rows(
            ui,
            grid.rows(games.len()),
            |_| cover_height(grid.width) + Caption::name(grid.width).height(),
            &pinned,
            |ui, row| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = grid.gap;
                    for game in &games[grid.row(row, games.len())] {
                        let app = game.app;
                        let art = shown_art(view, host, app);
                        let key = format!("saved:{app}");
                        let response = ui.add_enabled(game.details, |ui: &mut Ui| {
                            let cover = Id::unique(("saved-cover", host, app));
                            let (badge, caption) = (Badge::None, Caption::name(grid.width));
                            let width = grid.width;
                            poster(
                                ui, &key, cover, game.title, art, badge, false, caption, width,
                            )
                        });
                        request_cover(ui, view, host, app, &response, commands);
                        self.focus_card(&response, &key, &key, false);
                        if response.clicked() {
                            self.open(Screen::Game { host, app });
                        }
                    }
                });
            },
        );
    }
}
