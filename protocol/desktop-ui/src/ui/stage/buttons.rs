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
    /// Space between buttons in the last (or only) row.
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

/// How wide a button that takes `width` on a stage is in a strip: icons are smaller there, a name keeps its room.
fn strip_width(width: f32) -> f32 {
    if width > Size::STAGE.height {
        width
    } else {
        STRIP_ICON
    }
}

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
        if self.under.is_some() {
            Self::down_to(play, first);
        }
    }

    pub(in crate::ui) fn down_to(play: &Response, first: Id) {
        let ctx = &play.ctx;
        if play.has_focus()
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
            None => vec2(
                self.main + self.rest.iter().map(|w| w + self.between).sum::<f32>(),
                height,
            ),
        }
    }
}

impl Round {
    /// Below it where a look asks for that, and where they would not fit beside it.
    pub(super) fn new(play: f32, below: bool, widths: &[f32], width: f32) -> Self {
        // The wider side decides. Play stays centered, even with a named profile on its right.
        let (left, right) = widths.split_at(widths.len() / 2);
        let side = |buttons: &[f32]| {
            ROUND_GAP
                + buttons.iter().sum::<f32>()
                + buttons.len().saturating_sub(1) as f32 * action_gap()
        };
        Self {
            play,
            below: !widths.is_empty()
                && (below || play + 2.0 * side(left).max(side(right)) > width),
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

    /// What Play at the end of a strip and the others before it, `widths` wide on a stage, take.
    pub(super) fn strip(self, widths: &[f32]) -> f32 {
        let others = widths.iter().map(|width| strip_width(*width) + STRIP_GAP);
        self.play + others.sum::<f32>()
    }

    pub(super) fn height(self, game: bool) -> f32 {
        let word = self.play + if self.bare { 0.0 } else { WORD_GAP + WORD_LINE };
        if self.below {
            word + 16.0 + Size::STAGE.height + if game { WORD_GAP + WORD_LINE } else { 0.0 }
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

    /// `words` under `button`, in the line under a round Play, where that line has a place.
    pub(in crate::ui) fn say(&self, ui: &Ui, button: Rect, words: &str) {
        if self.round.is_some_and(|round| !round.bare) {
            self.say_anyway(ui, button, words, 1);
        }
    }

    /// [`Self::say`] for a start, which has the page to itself, in at most so many `rows`. Returns where the last one ends.
    pub(in crate::ui) fn say_anyway(&self, ui: &Ui, button: Rect, words: &str, rows: usize) -> f32 {
        let Some(round) = self.round else {
            return self.actions.bottom();
        };
        let mut job = egui::text::LayoutJob::simple_singleline(
            words.to_owned(),
            semibold(16.0),
            Color32::WHITE,
        );
        job.wrap = egui::text::TextWrapping {
            max_rows: rows,
            break_anywhere: rows == 1,
            ..egui::text::TextWrapping::wrap_at_width(self.actions.width())
        };
        job.halign = Align::Center;
        let word = ui.painter().layout_job(job);
        let most = (self.actions.right() - word.size().x).max(self.actions.left());
        let x = (button.center().x - word.size().x / 2.0).clamp(self.actions.left(), most)
            + word.size().x / 2.0;
        let y = (self.actions.top() + round.play).max(button.bottom()) + WORD_GAP;
        let more = word.size().y * (1.0 - 1.0 / word.rows.len().max(1) as f32);
        ui.painter().galley(pos2(x, y), word, Color32::WHITE);
        y + WORD_LINE + more
    }

    /// Where Play stands, and each of the others.
    pub(in crate::ui) fn buttons(&self, fit: &Fit) -> (Rect, Vec<Rect>) {
        let (room, gap, height) = (self.actions, action_gap(), Size::STAGE.height);
        let step = height + gap;
        if let Some(round) = self.round.filter(|round| round.last) {
            let end = room.right_center();
            let play = end - vec2(round.play * 0.5, 0.0);
            // Favourite and Options, with the profile between them, keep their places next to Play. Try again comes before them.
            let count = fit.rest.len();
            let named = fit.rest.get(1).is_some_and(|w| *w > height);
            let own = count.min(if named { 3 } else { 2 });
            let mut x = end.x - round.strip(&fit.rest);
            let mut places = vec![Rect::NOTHING; count];
            for n in (own..count).chain(0..own) {
                let size = vec2(strip_width(fit.rest[n]), STRIP_ICON);
                places[n] = Rect::from_min_size(pos2(x, end.y - STRIP_ICON * 0.5), size);
                x = places[n].right() + STRIP_GAP;
            }
            return (
                Rect::from_center_size(play, Vec2::splat(round.play)),
                places,
            );
        }
        if let Some(round) = self.round {
            let play = Rect::from_min_size(
                pos2(room.center().x - round.play * 0.5, room.top()),
                Vec2::splat(round.play),
            );
            let count = fit.rest.len();
            let before = count / 2;
            let mut widths = fit.rest.clone();
            let mut between = gap;
            let (mut x, y) = if round.below {
                // Leave room for every icon, then give the profile what is left in the row.
                let gaps = count.saturating_sub(1) as f32;
                let wanted = widths.iter().sum::<f32>();
                between = ((room.width() - wanted) / gaps.max(1.0)).clamp(LEAST_GAP, gap);
                let icon = icon_row(room.width(), count).0;
                let spare = (room.width() - gaps * between - count as f32 * icon).max(0.0);
                for w in &mut widths {
                    *w = w.min(icon + spare);
                }
                let row = widths.iter().sum::<f32>() + gaps * between;
                (
                    room.center().x - row * 0.5,
                    room.top() + round.height(false) - height,
                )
            } else {
                let left =
                    widths[..before].iter().sum::<f32>() + before.saturating_sub(1) as f32 * gap;
                (
                    play.left() - ROUND_GAP - left,
                    play.center().y - height * 0.5,
                )
            };
            let place = |(n, width)| {
                if !round.below && n == before {
                    x = play.right() + ROUND_GAP;
                }
                let rect = Rect::from_min_size(pos2(x, y), vec2(width, height));
                x = rect.right() + between;
                rect
            };
            return (play, widths.into_iter().enumerate().map(place).collect());
        }
        let main = Rect::from_min_size(room.min, vec2(fit.main, height));
        let gap = if fit.under.is_none() {
            fit.between
        } else {
            gap
        };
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
