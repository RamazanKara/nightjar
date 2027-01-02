//! A game's page whose look opens it on its stage alone, see [`stage::fronts`]: one line of facts under the buttons, and the
//! moves between that first screen and About and Options, which are a screen lower.

use nightjar_policy::game_info::{cache::Facts, library::hours};

use super::*;
use crate::input_source::InputSource;

/// From the buttons to the facts, and how high those are at least.
const OVER: f32 = 22.0;
const HIGH: f32 = 44.0;
/// The air at each side of a fact: the most, and the least of it where they need the width.
const PAD: f32 = 22.0;
const PAD_LEAST: f32 = 6.0;
/// The mark at the foot that says there is more.
const MORE: f32 = 24.0;
const MORE_HIT: f32 = t::SIZE_TOUCH_MIN;
/// How far into a column its first row may start: a line of words can stand over it. No row is that low.
const FIRST: f32 = 40.0;

/// What the page keeps for the moves between its two screens.
#[derive(Debug)]
pub(in crate::ui) struct Front {
    /// Where the second one starts.
    pub(super) second: f32,
    /// Where the lowest row of the buttons on the first one starts.
    pub(super) lowest: f32,
    /// Its first option, by its focus key.
    pub(super) option: Option<String>,
    /// Where its columns start.
    pub(super) columns: Vec<Pos2>,
    /// The cards in one row that come first in a column.
    pub(super) cards: Option<Rect>,
    /// The focus is there, and the player moves it with keys.
    pub(super) down: bool,
}

/// What a player asks first of a game. What nobody knows is left out.
pub(super) fn short_facts(
    minutes: Option<u64>,
    last_played: Option<u64>,
    facts: Option<&Facts>,
) -> Vec<(&'static str, String)> {
    let day = crate::platform_hooks::hooks().local_day;
    let played = last_played.and_then(|at| console::played_day(at, home::unix_now(), day));
    let beat = facts.and_then(|f| {
        [f.hastily, f.normally, f.completely]
            .into_iter()
            .find_map(hours)
    });
    let score = facts.and_then(|f| f.aggregated_rating);
    let year = facts.and_then(|f| f.release_year);
    [
        (tr("Play time"), minutes.and_then(stage::format_playtime)),
        (tr("Last played"), played),
        (tr("Time to beat"), beat.map(|h| trf("{} h", &[&h]))),
        (tr("Critic rating"), score.map(|score| score.to_string())),
        (tr("Released"), year.map(|year| year.to_string())),
    ]
    .into_iter()
    .filter_map(|(name, value)| Some((name, value?)))
    .collect()
}

/// A fact and its name, as [`facts_line`] sets them.
fn set(ui: &Ui, (name, value): &(&'static str, String)) -> [std::sync::Arc<egui::Galley>; 2] {
    let set = |text: &str, font, ink| ui.painter().layout_no_wrap(text.into(), font, ink);
    [
        set(value, bold(20.0), Color32::WHITE),
        set(name, regular(t::TYPE_SUB_SIZE), Color32::from_gray(230)),
    ]
}

/// What a stage keeps for the facts. Some languages have taller letters.
pub(in crate::ui) fn room(ui: &Ui, facts: &[(&'static str, String)]) -> f32 {
    let high = facts.iter().map(|fact| {
        let [value, name] = set(ui, fact);
        value.size().y + name.size().y
    });
    OVER + high.fold(HIGH, f32::max).ceil()
}

/// Whether the facts stand on the first screen, which kept `room` for them.
pub(super) fn fits(ctx: &egui::Context, placed: &Placed, room: f32) -> bool {
    placed.actions.bottom() + room <= placed.stage.bottom() - frame::planned_foot(ctx)
}

/// The facts under the buttons and the mark at the foot of the first screen, each where there is room for it. Whether the mark
/// was pressed.
pub(super) fn show(ui: &Ui, placed: &Placed, facts: &[(&'static str, String)], room: f32) -> bool {
    let foot = placed.stage.bottom() - frame::planned_foot(ui.ctx());
    let mut end = placed.actions.bottom();
    if fits(ui.ctx(), placed, room) {
        facts_line(ui, placed.actions.with_min_y(end + OVER), facts);
        end += room;
    }
    let middle = pos2(placed.actions.center().x, foot - MORE / 2.0);
    let mark = Rect::from_center_size(middle, Vec2::splat(MORE));
    if end <= mark.top() {
        let ink = Color32::from_gray(230);
        ui.painter().extend(icons::shapes(Icon::Down, mark, ink));
        let hit = Rect::from_center_size(middle, Vec2::splat(MORE_HIT));
        let hit = hit.with_min_y(hit.top().max(end));
        // Keys go down by themselves.
        let more = ui.interact(hit, Id::unique("game-more"), Sense::CLICK);
        more.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("More")));
        return more.clicked();
    }
    false
}

/// Slides the screen that starts at `top` in whole.
pub(super) fn slide(ui: &Ui, top: f32) {
    // egui stops this much short of what it scrolls to.
    let air = ui.ctx().global_style().spacing.item_spacing.y;
    let to = Rect::from_min_size(pos2(ui.max_rect().left(), top + air), Vec2::splat(1.0));
    ui.scroll_to_rect(to, Some(Align::TOP));
}

/// The facts side by side in the middle of `room`, each over its name. Where not all fit, the last ones are left out.
fn facts_line(ui: &Ui, room: Rect, facts: &[(&'static str, String)]) {
    let (ink, quiet) = (Color32::WHITE, Color32::from_gray(230));
    let mut words = 0.0;
    let set: Vec<_> = facts
        .iter()
        .map(|fact| {
            let [value, name] = set(ui, fact);
            let width = value.size().x.max(name.size().x);
            (value, name, width)
        })
        .enumerate()
        .take_while(|(n, (.., width))| {
            words += width;
            words + 2.0 * PAD_LEAST * (n + 1) as f32 <= room.width()
        })
        .map(|(_, fact)| fact)
        .collect();
    let words: f32 = set.iter().map(|(.., width)| width).sum();
    let sides = 2.0 * set.len().max(1) as f32;
    let pad = ((room.width() - words) / sides).min(PAD);
    let mut x = room.center().x - words / 2.0 - sides / 2.0 * pad;
    for (n, ((value, name, width), fact)) in set.into_iter().zip(facts).enumerate() {
        let size = vec2(width + 2.0 * pad, value.size().y + name.size().y);
        let rect = Rect::from_min_size(pos2(x, room.top()), size);
        let said = format!("{}: {}", fact.0, fact.1);
        ui.interact(rect, Id::unique(("game-fact", n)), Sense::hover())
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
        if n > 0 {
            let line = Stroke::new(1.0, quiet.gamma_multiply(0.3));
            ui.painter().vline(x, rect.y_range(), line);
        }
        let middle = rect.center().x;
        let under = rect.top() + value.size().y;
        let at = pos2(middle - value.size().x / 2.0, rect.top());
        ui.painter().galley(at, value, ink);
        let at = pos2(middle - name.size().x / 2.0, under);
        ui.painter().galley(at, name, quiet);
        x = rect.right();
    }
}

impl Launcher {
    /// Down from the first screen of a game's page to its first option, and Up from the first row of a column there to Play.
    pub(in crate::ui) fn walk_front(&mut self, ctx: &egui::Context) {
        if !matches!(self.screen, Screen::Game { .. })
            || !matches!(self.dialog, Dialog::None)
            // Under the way back are the buttons.
            || self.focused_key.as_deref() == Some("back")
            || egui::Popup::is_any_open(ctx)
        {
            return;
        }
        let Some((front, at)) = self.walk.front.as_ref().zip(focused(ctx)) else {
            return;
        };
        let first = |column: &Pos2| {
            let down = at.top() - column.y;
            (at.left() - column.x).abs() < FIRST && down > -1.0 && down < FIRST
        };
        let card = front.cards.is_some_and(|row| row.contains(at.center()));
        let (key, next) = if at.top() < front.second {
            if at.bottom() <= front.lowest || front.option.is_none() {
                // The others stand under Play, or no option below can take the focus.
                return;
            }
            (Key::ArrowDown, front.option.clone())
        } else if card || front.columns.iter().any(first) {
            (Key::ArrowUp, Some("play".to_owned()))
        } else {
            return;
        };
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
            ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            self.restore_key = next;
        }
    }

    /// Back from the second screen to Play. False on the first one, and for a pointer, which has no focus to bring back.
    pub(in crate::ui) fn back_to_front(&mut self) -> bool {
        // The next Back must leave even when it arrives on the very next frame.
        let front = self.walk.front.take();
        let down =
            front.is_some_and(|front| front.down) && matches!(self.screen, Screen::Game { .. });
        if down {
            self.restore_key = Some("play".into());
        }
        down
    }

    /// The page is drawn: where the focus came to another button since `before`, the screen it is on slides in whole, unless
    /// that leaves the button out of sight.
    pub(super) fn follow_front(
        &mut self,
        ui: &Ui,
        placed: &Placed,
        mut front: Front,
        before: Option<&str>,
    ) {
        let ctx = ui.ctx();
        let keys = self.tv || self.input_source != InputSource::None;
        let at = focused(ctx).filter(|_| keys);
        let second = front.second;
        front.down = at.is_some_and(|at| at.top() >= second);
        if let Some(at) = at {
            let room = frame::page_rect(ctx).height() - frame::focus_foot(ctx);
            // The first one can be higher than the window.
            let to = if front.down {
                second
            } else {
                placed.stage.top()
            };
            if self.focused_key.as_deref() != before && at.bottom() - to <= room {
                slide(ui, to);
            }
        }
        self.walk.front = Some(front);
    }
}

/// Where what has the focus stands on the page. None for the bar over it.
fn focused(ctx: &egui::Context) -> Option<Rect> {
    let at = ctx.read_response(ctx.memory(|m| m.focused())?)?;
    (at.layer_id.order == egui::Order::Background).then_some(at.rect)
}
