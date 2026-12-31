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
}

/// A round Play in the middle of a stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Round {
    pub play: f32,
    /// The others stand in a row under its word instead of beside it.
    pub below: bool,
}

/// Between Play and its word, and between that and the buttons under it.
const WORD_GAP: f32 = 12.0;
const WORD_LINE: f32 = 20.0;

/// Between a stage's buttons. A look's ring may be wider than Nightjar's own.
pub(in crate::ui) fn action_gap() -> f32 {
    if crate::theme::plugin::active().is_some() {
        18.0
    } else {
        ACTION_GAP
    }
}

impl Fit {
    /// What the buttons take in rows.
    pub(super) fn size(&self) -> Vec2 {
        let (gap, height) = (action_gap(), Size::STAGE.height);
        let row = |widths: &[f32]| widths.iter().map(|width| width + gap).sum::<f32>();
        match self.under {
            Some(from) => {
                let (beside, below) = self.rest.split_at(from);
                let width = (self.main + row(beside)).max(row(below) - gap);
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
        let side = count.div_ceil(2) as f32 * step;
        Self {
            play,
            below: count > 0 && (below || play + 2.0 * side > width),
        }
    }

    pub(super) fn height(self) -> f32 {
        let word = self.play + WORD_GAP + WORD_LINE;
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

    /// Where the word under a round Play starts.
    pub(in crate::ui) fn word_top(&self) -> f32 {
        self.actions.top() + self.round.map_or(0.0, |round| round.play) + WORD_GAP
    }

    /// Where Play stands, and each of the others.
    pub(in crate::ui) fn buttons(&self, fit: &Fit) -> (Rect, Vec<Rect>) {
        let (room, gap, height) = (self.actions, action_gap(), Size::STAGE.height);
        let step = height + gap;
        if let Some(round) = self.round {
            let play = Rect::from_min_size(
                pos2(room.center().x - round.play * 0.5, room.top()),
                Vec2::splat(round.play),
            );
            let count = fit.rest.len();
            let before = count / 2;
            let place = |n: usize| {
                let at = if round.below {
                    let left = room.center().x - (count as f32 * step - gap) * 0.5;
                    pos2(left + n as f32 * step, room.bottom() - height)
                } else if n < before {
                    let x = play.left() - (before - n) as f32 * step;
                    pos2(x, play.center().y - height * 0.5)
                } else {
                    let x = play.right() + gap + (n - before) as f32 * step;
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
            next.x = rect.right() + gap;
            rect
        };
        (main, fit.rest.iter().enumerate().map(place).collect())
    }
}
