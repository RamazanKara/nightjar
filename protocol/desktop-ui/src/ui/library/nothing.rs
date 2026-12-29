//! Home and All games without a single game: whose are missing, and the one thing that brings some.

use super::*;
use crate::ui::stage::{Line, Picture, Placed, Stage};

/// What brings games.
#[derive(Clone, Copy)]
enum Help<'a> {
    /// This PC is up and shares its library, which is empty.
    Refresh(&'a Host),
    /// No PC is up that shares one, and this one can be woken.
    Wake(&'a Host),
    GoToPcs,
    AddPc,
}

impl Launcher {
    fn help_without_games<'a>(&self, view: &'a View<'_>) -> Help<'a> {
        let hosts = &view.hosts.list;
        let shares = |host: &&Host| {
            self.in_library(host)
                && host.reach == Reach::Online
                && host.paired()
                && host.library().is_some()
        };
        let named = self.capsule_host(view).filter(shares);
        if let Some(host) = named.or_else(|| hosts.iter().find(shares)) {
            return Help::Refresh(host);
        }
        let asleep = |host: &&Host| {
            self.in_library(host)
                && host.paired()
                && host.reach == Reach::Offline
                && self.can_wake(host)
        };
        match hosts.iter().find(asleep) {
            Some(host) => Help::Wake(host),
            None if hosts.is_empty() => Help::AddPc,
            None => Help::GoToPcs,
        }
    }

    /// Whether All games has none to list, not even hidden ones, and none is on its way.
    pub(in crate::ui) fn all_games_empty(&self, view: &View<'_>) -> bool {
        let sources = self.library_sources(view.hosts);
        let library = self.library.get(&sources, &self.hidden_games);
        library.shown().is_empty() && library.hidden().is_empty() && !library_loading(self, view)
    }

    /// The stage of a page that lists games and has none: one sentence and the one way to some, under the
    /// page's `title` with its way back, or on Home under the name of the PC.
    pub(in crate::ui) fn no_games(
        &mut self,
        ui: &mut Ui,
        view: &View<'_>,
        title: Option<&str>,
        commands: &mut Vec<Command>,
    ) -> Placed {
        ui.spacing_mut().item_spacing.y = 0.0;
        let help = self.help_without_games(view);
        let words = match help {
            Help::Refresh(_) => tr("No games here yet. Add them on the PC, then refresh."),
            Help::Wake(_) | Help::GoToPcs | Help::AddPc => tr(
                "No games to show yet. They appear here once a PC that shares its game library is online.",
            ),
        };
        let pc = match help {
            Help::Refresh(host) | Help::Wake(host) => Some(host),
            Help::GoToPcs | Help::AddPc => self.capsule_host(view),
        };
        let name = title
            .or_else(|| pc.map(|host| host.display_name()))
            .unwrap_or_else(|| tr("Library"));
        let over = match title {
            Some(_) => self.over_stage(ui.ctx()),
            None => 0.0,
        };
        let placed = Stage {
            id: Id::unique("home-stage"),
            game: Id::unique("no-games"),
            picture: Picture::Plain,
            status: None,
            title: name,
            lines: vec![Line::new(words, *ON_SURFACE_VARIANT).rows(4)],
            over,
        }
        .show(ui);
        let heading = ui.interact(placed.title, Id::unique("no-games-title"), Sense::hover());
        heading.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, name));
        if title.is_some() {
            self.way_back(ui, view, placed.stage.top());
        }
        // A search with nothing to look through leaves the focus to what helps.
        if std::mem::take(&mut self.search_focus) {
            self.focus_screen = true;
        }

        let busy = matches!(help, Help::Refresh(host)
            if host.checking || matches!(host.apps, Apps::Loading));
        let (key, icon, words) = match help {
            Help::Refresh(_) if busy => (
                "empty-library-refresh",
                Icon::Refresh,
                tr("Checking…").to_owned(),
            ),
            Help::Refresh(_) => (
                "empty-library-refresh",
                Icon::Refresh,
                tr("Refresh").to_owned(),
            ),
            Help::Wake(host) => (
                "empty-library-wake",
                Icon::Power,
                trf("Wake {}", &[&host.display_name()]),
            ),
            Help::GoToPcs => (
                "empty-library-pcs",
                Icon::Monitor,
                tr("Go to PCs").to_owned(),
            ),
            Help::AddPc => ("empty-library-add", Icon::Plus, tr("Add PC").to_owned()),
        };
        let face = Face::new(Some(icon), &words, Tone::Primary, Size::PLAY).working(busy);
        let room = placed.actions;
        let width = if frame::Form::of(ui.ctx()) == frame::Form::Phone {
            room.width()
        } else {
            face.width(ui).min(room.width())
        };
        let rect = Rect::from_min_size(room.min, vec2(width, Size::PLAY.height));
        let button = button_in(ui, rect, Id::unique(key), face, true);
        self.focus_item(&button, key, true);
        if clicked_for(&button, (key, pc.map(|h| (h.id, &h.record.unique_id)))) {
            match help {
                Help::Refresh(_) if busy => {}
                Help::Refresh(host) => commands.push(Command::Refresh(host.id)),
                Help::Wake(host) => commands.push(Command::Wake(host.id)),
                Help::GoToPcs => self.go(Screen::Hosts),
                Help::AddPc => self.add_host_dialog(),
            }
        }
        placed
    }
}
