//! Where a stage's buttons stand. A page says how wide each has to be, and the stage gives them their room before it
//! paints anything, so a longer language never pushes one over an edge or over the words.

use super::*;

/// What a stage offers a page's buttons.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Offer {
    pub width: f32,
    /// Play takes what its row has left. Else it hugs its word.
    pub wide: bool,
    /// Play is round, with its word under it, and the others are icons.
    pub round: bool,
}

/// How a page's buttons use that room.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::ui) struct Fit {
    pub main: f32,
    /// The others, in the order the focus reaches them.
    pub rest: Vec<f32>,
    /// The first of them that goes in a row of its own under Play, if they take one.
    pub under: Option<usize>,
    /// What is between those in that row.
    pub between: f32,
}

/// A round Play in the middle of a stage, or at the end of a strip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Round {
    pub play: f32,
    /// The others stand in a row under its word instead of beside it.
    pub below: bool,
    /// It stands at the end of a strip, after the others, and its word has no place.
    pub last: bool,
    /// Its word has no place under it.
    pub bare: bool,
}

/// Between Play and its word, and between that and the buttons under it.
const WORD_GAP: f32 = 12.0;
const WORD_LINE: f32 = 20.0;

/// Between a round Play and the first button beside it.
const ROUND_GAP: f32 = 28.0;

/// The buttons before Play in a strip, and between them.
const STRIP_ICON: f32 = 44.0;
const STRIP_GAP: f32 = 12.0;

const LEAST_GAP: f32 = 4.0;

/// Between a stage's buttons. A look's ring may be wider than Nightjar's own.
pub(in crate::ui) fn action_gap() -> f32 {
    if crate::theme::plugin::active().is_some() {
        18.0
    } else {
        ACTION_GAP
    }
}

/// How wide each of `count` icons in one row is and what is between them. Where `width` has no room for that the gaps give way
/// first, then the icons: at 200 % they are still larger than usual.
pub(in crate::ui) fn icon_row(width: f32, count: usize) -> (f32, f32) {
    let (gap, icon) = (action_gap(), Size::STAGE.height);
    let (count, gaps) = (count.max(1) as f32, count.saturating_sub(1).max(1) as f32);
    let gap = gap.min((width - count * icon) / gaps).max(LEAST_GAP);
    (icon.min((width - gaps * gap) / count), gap)
}

impl Fit {
    /// Down from Play goes to `first` of the row under it, however near the page's foot and what stands there is.
    pub(in crate::ui) fn down(&self, play: &Response, first: Id) {
        let ctx = &play.ctx;
        if self.under.is_some()
            && play.has_focus()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::ArrowDown))
        {
            ctx.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                m.request_focus(first);
            });
        }
    }

    /// What the buttons take in rows.
    pub(super) fn size(&self) -> Vec2 {
        let (gap, height) = (action_gap(), Size::STAGE.height);
        let row = |widths: &[f32]| widths.iter().map(|width| width + gap).sum::<f32>();
        let spare = |widths: &[f32]| (gap - self.between) * widths.len().saturating_sub(1) as f32;
        match self.under {
            Some(from) => {
                let (beside, below) = self.rest.split_at(from);
                let width = (self.main + row(beside)).max(row(below) - gap - spare(below));
                vec2(width, 2.0 * height + gap)
            }
            None => vec2(self.main + row(&self.rest), height),
        }
    }
}

impl Round {
    /// Below it where a look asks for that, and where they would not fit beside it.
    pub(super) fn new(play: f32, below: bool, count: usize, width: f32) -> Self {
        let step = Size::STAGE.height + action_gap();
        // The side with more of them decides: Play stands in the middle.
        let side = count.div_ceil(2) as f32 * step + ROUND_GAP - action_gap();
        Self {
            play,
            below: count > 0 && (below || play + 2.0 * side > width),
            last: false,
            bare: false,
        }
    }

    pub(super) fn last(play: f32) -> Self {
        Self {
            play,
            below: false,
            last: true,
            bare: true,
        }
    }

    /// What Play at the end of a strip and `count` others before it take.
    pub(super) fn strip(self, count: usize) -> f32 {
        self.play + count as f32 * (STRIP_ICON + STRIP_GAP)
    }

    pub(super) fn height(self) -> f32 {
        let word = self.play + if self.bare { 0.0 } else { WORD_GAP + WORD_LINE };
        if self.below {
            word + 16.0 + Size::STAGE.height
        } else {
            word
        }
    }
}

impl Placed {
    /// What the stage gave its buttons: the same answer as when it measured them.
    pub(in crate::ui) fn offer(&self) -> Offer {
        Offer {
            width: self.offer,
            wide: self.wide,
            round: self.round.is_some(),
        }
    }

    /// The others can stand under a round Play. A search sideways would pass them by for a game further down: Left goes to the
    /// `first` of them where Left has nothing else to do, Right to the `last`.
    pub(in crate::ui) fn sideways(&self, play: &Response, first: Option<Id>, last: Id) {
        if !self.round.is_some_and(|round| round.below) || !play.has_focus() {
            return;
        }
        let ctx = &play.ctx;
        let pressed = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        let next = match first {
            Some(first) if pressed(Key::ArrowLeft) => first,
            _ if pressed(Key::ArrowRight) => last,
            _ => return,
        };
        ctx.memory_mut(|m| {
            m.move_focus(egui::FocusDirection::None);
            m.request_focus(next);
        });
    }

    /// Whether the buttons beside a round Play say their names under them, as Play does.
    pub(in crate::ui) fn names_sides(&self) -> bool {
        self.round.is_some_and(|round| !round.below && !round.bare)
    }

    /// Whether the words and the buttons stand in one slim line.
    pub(in crate::ui) fn is_strip(&self) -> bool {
        self.round.is_some_and(|round| round.last)
    }

    /// `words` under `button`, in the line under a round Play.
    pub(in crate::ui) fn say(&self, ui: &Ui, button: Rect, words: &str) {
        let Some(round) = self.round.filter(|round| !round.bare) else {
            return;
        };
        let mut job = egui::text::LayoutJob::simple_singleline(
            words.to_owned(),
            semibold(16.0),
            Color32::WHITE,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(self.actions.width());
        let word = ui.painter().layout_job(job);
        let most = (self.actions.right() - word.size().x).max(self.actions.left());
        let x = (button.center().x - word.size().x / 2.0).clamp(self.actions.left(), most);
        let y = self.actions.top() + round.play + WORD_GAP;
        ui.painter().galley(pos2(x, y), word, Color32::WHITE);
    }

    /// Where Play stands, and each of the others.
    pub(in crate::ui) fn buttons(&self, fit: &Fit) -> (Rect, Vec<Rect>) {
        let (room, gap, height) = (self.actions, action_gap(), Size::STAGE.height);
        let step = height + gap;
        if let Some(round) = self.round.filter(|round| round.last) {
            let end = room.right_center();
            let play = end - vec2(round.play * 0.5, 0.0);
            // The first two, Favourite and Options, keep their places next to Play.
            let place = |n: usize| {
                let from_play = if n < 2 { 1 - n } else { n };
                let x = end.x - round.strip(from_play + 1) + STRIP_ICON * 0.5;
                Rect::from_center_size(pos2(x, end.y), Vec2::splat(STRIP_ICON))
            };
            return (
                Rect::from_center_size(play, Vec2::splat(round.play)),
                (0..fit.rest.len()).map(place).collect(),
            );
        }
        if let Some(round) = self.round {
            let play = Rect::from_min_size(
                pos2(room.center().x - round.play * 0.5, room.top()),
                Vec2::splat(round.play),
            );
            let count = fit.rest.len();
            let before = count / 2;
            let (icon, between) = icon_row(room.width(), count);
            let place = |n: usize| {
                let at = if round.below {
                    let step = icon + between;
                    let left = room.center().x - (count as f32 * step - between) * 0.5;
                    let at = pos2(left + n as f32 * step, room.bottom() - height);
                    return Rect::from_min_size(at, vec2(icon, height));
                } else if n < before {
                    let x = play.left() - ROUND_GAP + gap - (before - n) as f32 * step;
                    pos2(x, play.center().y - height * 0.5)
                } else {
                    let x = play.right() + ROUND_GAP + (n - before) as f32 * step;
                    pos2(x, play.center().y - height * 0.5)
                };
                Rect::from_min_size(at, Vec2::splat(height))
            };
            return (play, (0..count).map(place).collect());
        }
        let main = Rect::from_min_size(room.min, vec2(fit.main, height));
        let mut next = pos2(main.right() + gap, room.top());
        let place = |(n, &width): (usize, &f32)| {
            if fit.under == Some(n) {
                next = pos2(room.left(), room.top() + step);
            }
            let rect = Rect::from_min_size(next, vec2(width, height));
            let under = fit.under.is_some_and(|from| n >= from);
            next.x = rect.right() + if under { fit.between } else { gap };
            rect
        };
        (main, fit.rest.iter().enumerate().map(place).collect())
    }
}
