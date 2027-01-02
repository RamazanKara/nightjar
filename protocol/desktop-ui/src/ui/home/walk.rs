//! Arrow keys, a controller's and a remote's moves on Home: from the games up to Play, down again to the game the player came
//! from, and sideways never out of a row. What egui finds nearest is a button of the bar for most games of a wide window, which
//! misses Play, or a game of another row.
use super::*;
use crate::ui::chrome::Place;

/// The actual action rows. The title, the strip and the covers can be laid out before
/// the buttons, in which case egui has their last completed layout.
pub(in crate::ui) struct HeroActions([Option<bool>; 5]);

impl HeroActions {
    const KEYS: [&'static str; 5] = [
        "hero-play",
        "hero-profile",
        "hero-retry",
        "hero-options",
        "hero-star",
    ];

    pub(in crate::ui) fn read(ctx: &egui::Context) -> Self {
        let rects = Self::KEYS.map(|key| ctx.read_response(Id::unique(key)).map(|r| r.rect));
        Self(rects.map(|r| r.zip(rects[0]).map(|(r, play)| r.top() >= play.bottom())))
    }

    pub(in crate::ui) fn focused(ctx: &egui::Context) -> Option<&'static str> {
        let id = ctx.memory(|m| m.focused())?;
        Self::KEYS.into_iter().find(|key| Id::unique(*key) == id)
    }

    pub(in crate::ui) fn below(&self, key: &str) -> Option<bool> {
        self.0[Self::KEYS.iter().position(|k| *k == key)?]
    }

    pub(super) fn entry(&self) -> &'static str {
        if self.below("hero-profile") == Some(true) {
            "hero-profile"
        } else {
            "hero-play"
        }
    }

    pub(super) fn beside(&self, key: &str, right: bool) -> Option<String> {
        let at = Self::KEYS.iter().position(|k| *k == key)?;
        let same = |i: &usize| self.0[*i] == self.0[at];
        let index = if right {
            (at + 1..Self::KEYS.len()).find(same)
        } else {
            (0..at).rev().find(same)
        }?;
        Some(Self::KEYS[index].into())
    }
}

/// What Home keeps for the moves between its stage and its games.
#[derive(Debug, Default)]
pub(in crate::ui) struct Walk {
    pub(super) strip: Option<std::rc::Rc<strip::items::Index>>,
    /// The stage stands over the first row, with nothing else between them.
    pub(super) staged: bool,
    /// How high what stands between them is: a PC to pair, the first steps, a tip.
    pub(super) cards: f32,
    /// What stands right over the first row instead of Play, by its focus key.
    pub(super) over: Option<String>,
    /// A row was drawn in this frame, so the next is not the one under the stage.
    pub(super) led: bool,
    /// The game the player left for the stage, by its focus key.
    pub(super) came: Option<String>,
    /// The cards of Your games as they were drawn last, each with its game.
    pub(in crate::ui) yours: Vec<(String, String)>,
    pub(super) stars: usize,
    /// The game the player left for the grid of all games under its row, by its focus key.
    pub(super) left: Option<String>,
    /// The column of all games the player was in last, for the way from a heading to the line over it.
    pub(super) column: usize,
    /// What the focus was sent to in the last frame, by its key: it has the focus, but was not drawn with it yet. It must be in
    /// the next frame too, however far off, and the next arrow counts from there.
    pub(in crate::ui) sent: Option<String>,
    /// When Up was pressed last, in the time of the context.
    up: Option<f64>,
    /// A TV's hidden bar was drawn over the page.
    pub(in crate::ui) bar: bool,
    /// A game's page that opens on its stage alone, as it was drawn last.
    pub(in crate::ui) front: Option<crate::ui::game::front::Front>,
}

/// Presses of Up closer than this are one swipe or a held button.
const ONE_SWIPE: f64 = 0.25;

impl Walk {
    #[cfg(test)]
    pub(in crate::ui) fn forget(&mut self, left: Option<&str>) {
        self.left = left.map(str::to_owned);
    }

    /// Whether Up is pressed in this frame as part of the swipe or the hold before it.
    pub(in crate::ui) fn up_goes_on(&mut self, ctx: &egui::Context) -> bool {
        let (up, now) = ctx.input(|i| (i.key_pressed(Key::ArrowUp), i.time));
        up && self
            .up
            .replace(now)
            .is_some_and(|last| now - last < ONE_SWIPE)
    }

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

/// The games under one heading, as many beside each other as `columns`.
pub(super) struct Line<'a> {
    pub heading: &'a str,
    /// The first row of the page.
    pub leads: bool,
    /// A grid of a look's all games.
    pub grid: bool,
    /// The games over its first line and under its last one where Up and Down go, by their focus keys.
    pub back: Option<&'a str>,
    pub next: Option<&'a str>,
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
                crate::ui::game::QUIT,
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

    /// Down from a game of the `row` over the grid of all games to the one under it, past the heading. Up comes back to where
    /// they were.
    pub(super) fn walk_into_grid(
        &mut self,
        ui: &Ui,
        row: &[CoverItem<'_>],
        grid: CoverGrid,
        count: usize,
        key: impl Fn(usize) -> String,
    ) {
        if count == 0 || self.arrow(ui) != Some(Key::ArrowDown) {
            return;
        }
        let from = self.walk.at(&self.focused_key).map(str::to_owned);
        let Some(from) = from.filter(|from| row.iter().any(|item| item.key == *from)) else {
            return;
        };
        let card = ui
            .memory(|m| m.focused())
            .and_then(|id| ui.ctx().read_response(id));
        let Some(card) = card else {
            return;
        };
        let along = card.rect.center().x - ui.max_rect().left();
        let column = (along / (grid.width + grid.gap)).max(0.0) as usize;
        self.walk.left = Some(from);
        let next = key(column.min(grid.columns.min(count) - 1));
        self.walk(ui, Key::ArrowDown, Some(next));
    }

    /// The arrow pressed while something on the page has the focus.
    pub(super) fn arrow(&self, ui: &Ui) -> Option<Key> {
        let keys = [
            Key::ArrowUp,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::ArrowDown,
        ];
        let key = ui.input(|i| {
            keys.into_iter()
                .find(|key| i.modifiers.is_none() && i.key_pressed(*key))
        })?;
        (matches!(self.dialog, Dialog::None) && ui.memory(|m| m.focused()).is_some()).then_some(key)
    }

    /// Takes the arrow: the focus goes to `next`, or stays.
    pub(super) fn walk(&mut self, ui: &Ui, arrow: Key, next: Option<String>) {
        ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, arrow));
        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        if next.is_some() {
            self.restore_key = next;
        }
    }

    /// Left and Right along the `line` of a strip, which are the focus keys from its name to Play, and no further.
    pub(super) fn walk_strip(&mut self, ui: &Ui, line: &[&str]) {
        let sideways = |key: &Key| matches!(key, Key::ArrowLeft | Key::ArrowRight);
        let Some(arrow) = self.arrow(ui).filter(sideways) else {
            return;
        };
        let focused = self.walk.at(&self.focused_key);
        let Some(at) = line.iter().position(|key| focused == Some(*key)) else {
            return;
        };
        let next = match arrow {
            Key::ArrowLeft => at.checked_sub(1),
            _ => Some(at + 1),
        };
        let next = next.and_then(|n| line.get(n)).map(|key| (*key).to_owned());
        self.walk(ui, arrow, next);
    }

    /// From a game: beside it its neighbour, over the first row Play. What stands on the way there, the row's heading or its View
    /// button, comes first. `key` tells a game's focus key.
    pub(super) fn walk_games(
        &mut self,
        ui: &Ui,
        line: &Line<'_>,
        lines: usize,
        position: impl Fn(&str) -> Option<usize>,
        key: impl Fn(usize) -> String,
    ) {
        let Some(arrow) = self.arrow(ui) else {
            return;
        };
        let focused = self.walk.at(&self.focused_key);
        let Some(at) = focused.and_then(position) else {
            return;
        };
        let shelf = line.columns >= line.count;
        let staged = line.leads && self.walk.staged;
        let rows = line.count.div_ceil(line.columns.max(1));
        let next = match arrow {
            // A shelf on the lower half of a fold fills each column from top to bottom.
            Key::ArrowDown
                if lines > 1 && at + 1 < line.count && !(at + 1).is_multiple_of(lines) =>
            {
                Some(key(at + 1))
            }
            Key::ArrowUp if !at.is_multiple_of(lines) => Some(key(at - 1)),
            Key::ArrowLeft if lines > 1 => at.checked_sub(lines).map(key),
            Key::ArrowRight if lines > 1 => (at + lines < line.count).then(|| key(at + lines)),
            Key::ArrowLeft if at.is_multiple_of(line.columns) => None,
            Key::ArrowLeft if shelf => Some(key(at - 1)),
            Key::ArrowRight if at + 1 == line.count || (at + 1).is_multiple_of(line.columns) => {
                None
            }
            Key::ArrowRight if shelf => Some(key(at + 1)),
            // A phone's destinations may cover the next line.
            Key::ArrowDown if line.grid && at / line.columns + 1 < rows => {
                Some(key((at + line.columns).min(line.count - 1)))
            }
            Key::ArrowDown if line.next.is_some() => line.next.map(str::to_owned),
            Key::ArrowUp if at < line.columns && (staged || line.back.is_some()) => {
                if staged {
                    self.walk.came = Some(key(at));
                    if let Some(over) = self.walk.over.clone() {
                        self.walk(ui, arrow, Some(over));
                        return;
                    }
                }
                let from = ui
                    .memory(|m| m.focused())
                    .and_then(|id| ui.ctx().read_response(id))
                    .map(|game| game.rect.x_range());
                let over = [format!("heading:{}", line.heading), "home-view".to_owned()]
                    .into_iter()
                    // On a TV Showcase has View beside the heading alone: a swipe up does not end on it.
                    .filter(|key| !(self.tv && self.stage_is_center()) || key != "home-view")
                    .find(|key| {
                        let button = ui.ctx().read_response(Id::unique(key.as_str()));
                        button.zip(from).is_some_and(|(button, from)| {
                            button.rect.x_range().intersects(from)
                                && (ui.cursor().top() - button.rect.bottom()).abs() < 1.0
                        })
                    });
                over.or_else(|| {
                    if staged {
                        Some(HeroActions::read(ui.ctx()).entry().to_owned())
                    } else {
                        line.back.map(str::to_owned)
                    }
                })
            }
            _ => return,
        };
        self.walk(ui, arrow, next);
    }

    /// From a heading and the View button at its end, which stand in one row: over the first is Play, and over the ones of
    /// all games the game Up goes `back` to.
    pub(super) fn walk_heading(
        &mut self,
        ui: &Ui,
        heading: &str,
        view: bool,
        leads: bool,
        back: Option<&str>,
    ) {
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
            Key::ArrowUp if leads && self.walk.staged => {
                Some(HeroActions::read(ui.ctx()).entry().to_owned())
            }
            Key::ArrowUp if back.is_some() => back.map(str::to_owned),
            Key::ArrowRight if at_name && view => Some("home-view".to_owned()),
            Key::ArrowLeft if at_view => Some(format!("heading:{heading}")),
            Key::ArrowLeft | Key::ArrowRight => None,
            _ => return,
        };
        self.walk(ui, arrow, next);
    }
}

#[test]
fn panorama_down_from_the_last_row_is_left_for_the_bar() {
    let mut launcher = Launcher::new(
        Default::default(),
        Default::default(),
        Default::default(),
        Display {
            width: 750,
            height: 1000,
            refresh_hz: 60.,
            refresh_reported: true,
        },
    );
    launcher.focused_key = Some("last".into());
    let ctx = egui::Context::default();
    let input = egui::RawInput {
        events: vec![egui::Event::Key {
            key: Key::ArrowDown,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }],
        ..Default::default()
    };
    let mut frame = ctx.run_ui(input, |ui| {
        ui.memory_mut(|m| m.request_focus(Id::unique("last")));
        let line = Line {
            heading: "",
            leads: true,
            grid: false,
            back: None,
            next: None,
            columns: 4,
            count: 4,
        };
        launcher.walk_games(ui, &line, 2, |_| Some(1), |i| i.to_string());
        assert!(ui.input(|i| i.key_pressed(Key::ArrowDown)));
    });
    frame.textures_delta.clear();
}
