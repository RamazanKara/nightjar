//! Arrow keys, a controller's and a remote's moves on Home: from the games up to Play, down again to the game the player came
//! from, and sideways never out of a row. What egui finds nearest is a button of the bar for most games of a wide window, which
//! misses Play, or a game of another row.
use super::*;
use crate::ui::chrome::Place;

/// What Home keeps for the moves between its stage and its games.
#[derive(Debug, Default)]
pub(in crate::ui) struct Walk {
    /// The stage stands over the first row, with nothing else between them.
    pub(super) staged: bool,
    /// A row was drawn in this frame, so the next is not the one under the stage.
    pub(super) led: bool,
    /// The game the player left for the stage, by its focus key.
    pub(super) came: Option<String>,
    /// The game the player left for the grid of all games under its row, by its focus key.
    pub(super) left: Option<String>,
    /// What the focus was sent to in the last frame, by its key: it has the focus, but was not drawn with it yet. It must be in
    /// the next frame too, however far off, and the next arrow counts from there.
    pub(in crate::ui) sent: Option<String>,
}

impl Walk {
    /// The key of what has the focus, also in the frame after it was sent there.
    pub(in crate::ui) fn at<'a>(&'a self, focused: &'a Option<String>) -> Option<&'a str> {
        self.sent.as_deref().or(focused.as_deref())
    }

    /// The game the player left for the grid, while it still is in the `row` over it.
    pub(super) fn left_in(&mut self, row: &[CoverItem<'_>]) -> Option<String> {
        let there = |key: &String| row.iter().any(|item| item.key == *key);
        self.left = self.left.take().filter(there);
        self.left.clone()
    }
}

/// What stands over the first row.
pub(super) const PLAY: &str = "hero-play";

/// The games under one heading, as many beside each other as `columns`.
pub(super) struct Line<'a> {
    pub heading: &'a str,
    /// What Up from the first line goes to, by its focus key. None where the page finds it.
    pub up: Option<&'a str>,
    pub count: usize,
    pub columns: usize,
}

impl Launcher {
    /// Up on a game's page: from the buttons on its stage to the way back, and on to the bar. For egui neither is over a button
    /// in the middle of a wide page, nor is the bar over the way back at its edge.
    pub(in crate::ui) fn walk_game_page(&mut self, ctx: &egui::Context) {
        if !matches!(self.screen, Screen::Game { .. })
            || !matches!(self.dialog, Dialog::None)
            || !ctx.input(|i| i.modifiers.is_none() && i.key_pressed(Key::ArrowUp))
        {
            return;
        }
        let Some(focused) = ctx.memory(|m| m.focused()) else {
            return;
        };
        let back = Id::unique("back");
        let rect = |id: Id| ctx.read_response(id).map(|button| button.rect);
        let next = if focused == back {
            Place::Games.focus_key()
        } else {
            // The buttons under Play have it over them, and Nightjar's own stage has its way back near them.
            let stage = [
                "game-play",
                "game-retry",
                "game-monitor",
                "game-star",
                "game-options",
            ];
            let over = rect(focused).zip(rect(Id::unique("game-play")));
            if self.plugins.look.is_none()
                || !stage.iter().any(|id| focused == Id::unique(*id))
                || over.is_some_and(|(button, play)| button.top() >= play.bottom())
            {
                return;
            }
            match rect(back) {
                Some(_) => "back".to_owned(),
                None => Place::Games.focus_key(),
            }
        };
        ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowUp));
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        self.restore_key = Some(next);
        self.page_to_top = ToTop::Glide;
    }

    /// Whether the next row is the one under the stage.
    pub(super) fn leads(&mut self) -> bool {
        !std::mem::replace(&mut self.walk.led, true)
    }

    /// Down to the grid of all games and through it. From a game of the `row` over it to the one under that, past the heading, and
    /// Up comes back to where they were. From a line to the next one, which a phone's destinations may cover.
    pub(super) fn walk_down_grid(
        &mut self,
        ui: &Ui,
        row: &[CoverItem<'_>],
        grid: CoverGrid,
        count: usize,
        key: impl Fn(usize) -> String,
    ) {
        let down = ui.input(|i| i.modifiers.is_none() && i.key_pressed(Key::ArrowDown));
        if !down || count == 0 || !matches!(self.dialog, Dialog::None) {
            return;
        }
        let Some(from) = self.walk.at(&self.focused_key).map(str::to_owned) else {
            return;
        };
        let Some(focus) = ui.memory(|m| m.focused()) else {
            return;
        };
        let next = if row.iter().any(|item| item.key == from) {
            let Some(card) = ui.ctx().read_response(focus) else {
                return;
            };
            let along = card.rect.center().x - ui.max_rect().left();
            let column = (along / (grid.width + grid.gap)).max(0.0) as usize;
            self.walk.left = Some(from);
            column.min(grid.columns.min(count) - 1)
        } else {
            let Some(at) = (0..count).find(|n| key(*n) == from) else {
                return;
            };
            if at / grid.columns + 1 == grid.rows(count) {
                return;
            }
            (at + grid.columns).min(count - 1)
        };
        self.walk(ui, Key::ArrowDown, Some(key(next)));
    }

    /// The arrow pressed while something on the page has the focus.
    fn arrow(&self, ui: &Ui) -> Option<Key> {
        let keys = [Key::ArrowUp, Key::ArrowLeft, Key::ArrowRight];
        let key = ui.input(|i| {
            keys.into_iter()
                .find(|key| i.modifiers.is_none() && i.key_pressed(*key))
        })?;
        (matches!(self.dialog, Dialog::None) && ui.memory(|m| m.focused()).is_some()).then_some(key)
    }

    /// Takes the arrow: the focus goes to `next`, or stays.
    fn walk(&mut self, ui: &Ui, arrow: Key, next: Option<String>) {
        ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, arrow));
        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        if next.is_some() {
            self.restore_key = next;
        }
    }

    /// From a game: beside it its neighbour, over the first row Play. What stands on the way there, the row's heading or its View
    /// button, comes first. `key` tells a game's focus key.
    pub(super) fn walk_games(&mut self, ui: &Ui, line: &Line<'_>, key: impl Fn(usize) -> String) {
        let Some(arrow) = self.arrow(ui) else {
            return;
        };
        let focused = self.walk.at(&self.focused_key);
        let Some(at) = focused.and_then(|focused| (0..line.count).find(|n| key(*n) == focused))
        else {
            return;
        };
        let shelf = line.columns >= line.count;
        let next = match arrow {
            Key::ArrowLeft if at.is_multiple_of(line.columns) => None,
            Key::ArrowLeft if shelf => Some(key(at - 1)),
            Key::ArrowRight if at + 1 == line.count || (at + 1).is_multiple_of(line.columns) => {
                None
            }
            Key::ArrowRight if shelf => Some(key(at + 1)),
            Key::ArrowUp if line.up.is_some() && at < line.columns => {
                if line.up == Some(PLAY) {
                    self.walk.came = Some(key(at));
                }
                let from = ui
                    .memory(|m| m.focused())
                    .and_then(|id| ui.ctx().read_response(id))
                    .map(|game| game.rect.x_range());
                let over = [format!("heading:{}", line.heading), "home-view".to_owned()]
                    .into_iter()
                    .find(|key| {
                        let button = ui.ctx().read_response(Id::unique(key.as_str()));
                        button.zip(from).is_some_and(|(button, from)| {
                            button.rect.x_range().intersects(from)
                                && (ui.cursor().top() - button.rect.bottom()).abs() < 1.0
                        })
                    });
                over.or(line.up.map(str::to_owned))
            }
            _ => return,
        };
        self.walk(ui, arrow, next);
    }

    /// From a heading and the View button at its end, which stand in one row: Up goes to `up`, over the first Play.
    pub(super) fn walk_heading(&mut self, ui: &Ui, heading: &str, view: bool, up: Option<&str>) {
        let Some(arrow) = self.arrow(ui) else {
            return;
        };
        let focused = self.walk.at(&self.focused_key);
        let at_view = view && focused == Some("home-view");
        let at_name = focused.and_then(|key| key.strip_prefix("heading:")) == Some(heading);
        if !at_view && !at_name {
            return;
        }
        let next = match arrow {
            Key::ArrowUp if up.is_some() => up.map(str::to_owned),
            Key::ArrowRight if at_name && view => Some("home-view".to_owned()),
            Key::ArrowLeft if at_view => Some(format!("heading:{heading}")),
            Key::ArrowLeft | Key::ArrowRight => None,
            _ => return,
        };
        self.walk(ui, arrow, next);
    }
}
