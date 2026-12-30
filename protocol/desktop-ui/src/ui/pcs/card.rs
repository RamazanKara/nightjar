//! A PC's card: the running game's cover or the PC's mark, its name, one line of how it stands, and
//! under them the one action that fits it. The PCs page and the first run show the same card.

use super::super::*;
use super::{PcAction, PcLine};
use crate::ui::design_tokens as t;
use crate::ui::frame::Form;
use egui::{Galley, Shape};
use std::sync::Arc;

/// The narrowest a card gets while two or more share a row.
const LEAST_W: f32 = 340.0;
const PAD: f32 = 20.0;
/// The cover or the PC's mark at the card's start, and the room between it and the words.
const PICTURE: f32 = 56.0;
const PICTURE_GAP: f32 = 16.0;
/// Each line of the head stands in the middle of this much room.
const LINE_H: f32 = t::TYPE_SECTION_LINE;
/// Between the head and the actions, and in a low window, where two rows of cards have to fit.
const HEAD_TO_ACTIONS: f32 = 20.0;
const HEAD_TO_ACTIONS_LOW: f32 = 12.0;
/// The actions, and the square of a quiet icon beside them.
pub(super) const ACTION_H: f32 = t::SIZE_TOUCH_MIN;
/// The quiet icons end this far from the card's edge, so what they draw lines up with its padding.
const ICONS_INSET: f32 = 6.0;
const ICONS_GAP: f32 = 4.0;
const DOT: f32 = 8.0;
const LOCK: f32 = 15.0;
const LEAD_GAP: f32 = 8.0;
const GLYPH: f32 = 24.0;

/// The most rows a status takes that is a sentence: what became of a PC that is no longer itself.
const STATUS_ROWS: usize = 4;

/// How many cards share a row `width` wide and how wide each is: they fill the row together.
pub(in crate::ui) fn grid(width: f32) -> (usize, f32) {
    let columns = ((width + CARD_GAP) / (LEAST_W + CARD_GAP)).floor().max(1.0);
    (
        columns as usize,
        ((width - CARD_GAP * (columns - 1.0)) / columns).floor(),
    )
}

/// The words of a card, set for its width.
pub(in crate::ui) struct Head {
    name: Arc<Galley>,
    status: Arc<Galley>,
    /// Where the PC is, when that does not fit beside its status.
    place: Option<Arc<Galley>>,
    line: PcLine,
    /// The room under it to the actions.
    under: f32,
}

impl Head {
    /// `host`'s words in a card `width` wide. The name takes two lines before it is cut, so two
    /// similar names stay apart. `place` is the address of a PC that was only just found.
    pub(in crate::ui) fn new(
        ui: &Ui,
        host: &Host,
        line: PcLine,
        status: &str,
        place: Option<&str>,
        width: f32,
    ) -> Self {
        let room = (width - 2.0 * PAD - PICTURE - PICTURE_GAP).max(1.0);
        let set = |words: String, font: egui::FontId, ink: Color32, room: f32, rows: usize| {
            let mut job = egui::text::LayoutJob::simple(words, font, ink, room);
            job.wrap.max_rows = rows;
            ui.painter().layout_job(job)
        };
        let name = set(
            host.display_name().to_owned(),
            bold(t::TYPE_SECTION_SIZE),
            *ON_SURFACE,
            room,
            2,
        );
        // The game that runs is what the card is opened for, any other state is said quietly.
        let ink = if matches!(line, PcLine::Running(_)) {
            *ON_SURFACE
        } else {
            *ON_SURFACE_VARIANT
        };
        let quiet_in = |words: String, room: f32, rows: usize| {
            set(words, regular(t::TYPE_BODY_SIZE), ink, room, rows)
        };
        let quiet = |words: String, room: f32| quiet_in(words, room, 1);
        let status_rows = if super::replaced(host) {
            STATUS_ROWS
        } else {
            1
        };
        let beside_lead = room - lead_width(&line) - LEAD_GAP;
        let (status, place) = match place {
            Some(place) => {
                let both = quiet(format!("{status} · {place}"), beside_lead);
                if both.elided {
                    let status = quiet(status.to_owned(), beside_lead);
                    (status, Some(quiet(place.to_owned(), room)))
                } else {
                    (both, None)
                }
            }
            None => (quiet_in(status.to_owned(), beside_lead, status_rows), None),
        };
        Self {
            name,
            status,
            place,
            line,
            under: if Form::of(ui.ctx()).is_low() {
                HEAD_TO_ACTIONS_LOW
            } else {
                HEAD_TO_ACTIONS
            },
        }
    }

    fn lines(&self) -> f32 {
        (self.name.rows.len() + self.status.rows.len() + usize::from(self.place.is_some())) as f32
    }

    fn height(&self) -> f32 {
        PICTURE.max(self.lines() * LINE_H)
    }

    /// Whether some of the words did not fit.
    pub(in crate::ui) fn cut(&self) -> bool {
        self.name.elided || self.status.elided || self.place.as_ref().is_some_and(|p| p.elided)
    }
}

/// The height of a row of cards with these heads.
pub(in crate::ui) fn height(heads: &[Head]) -> f32 {
    let head = heads.iter().map(Head::height).fold(PICTURE, f32::max);
    let under = heads.first().map_or(HEAD_TO_ACTIONS, |head| head.under);
    PAD + head + under + ACTION_H + PAD
}

fn lead_width(line: &PcLine) -> f32 {
    if *line == PcLine::NotPaired {
        LOCK
    } else {
        DOT
    }
}

/// The dot or lock before a PC's status, its middle left at `at`.
fn lead(out: &mut Vec<Shape>, at: Pos2, line: &PcLine) {
    let ink: Color32 = match line {
        PcLine::NotPaired => {
            let rect = Rect::from_center_size(at + vec2(LOCK / 2.0, 0.0), Vec2::splat(LOCK));
            out.extend(icons::shapes(Icon::Lock, rect, *ON_SURFACE_VARIANT));
            return;
        }
        PcLine::Running(_) | PcLine::Online | PcLine::Away(_) => *OK,
        PcLine::Offline | PcLine::Looking | PcLine::Checking => shade::COLOR_OFFLINE.get(),
    };
    let middle = at + vec2(DOT / 2.0, 0.0);
    out.push(Shape::circle_filled(middle, DOT / 2.0, ink));
}

/// A PC without a game to show: its mark on a control's fill, brighter the closer it is to a game, so the PC
/// to pick stands out before a word is read.
fn mark(out: &mut Vec<Shape>, ctx: &egui::Context, rect: Rect, line: &PcLine) {
    glass::control(
        out,
        ctx,
        rect,
        crate::theme::plugin_metrics::control(t::RADIUS_CONTROL),
    );
    let at = Rect::from_center_size(rect.center(), Vec2::splat(GLYPH));
    let ink = match line {
        PcLine::Running(_) | PcLine::Online | PcLine::Away(_) => *ON_SURFACE,
        PcLine::NotPaired | PcLine::Looking | PcLine::Checking => *ON_SURFACE_VARIANT,
        PcLine::Offline => *OUTLINE,
    };
    out.extend(icons::shapes(Icon::Monitor, at, ink));
}

/// The running game: its wide art when that is here, else its cover, cut to the square lower down, where
/// a cover rarely has its title. An app's own picture (Desktop, Steam) has its label in the middle and is
/// cut there.
fn picture_of(ui: &Ui, out: &mut Vec<Shape>, rect: Rect, host: &Host, app: i32) {
    const LOWER: f32 = 0.85;
    let ctx = ui.ctx();
    let cover = host.art.get(&app);
    let texture = match (host.hero_art.get(&app), cover) {
        (Some(Art::Ready(texture)), _) | (_, Some(Art::Ready(texture))) => texture,
        _ => {
            let (id, name) = (Id::unique(("pc-card-cover", host.id)), running_name(host));
            return cover_art(
                ui,
                out,
                rect,
                PICTURE,
                crate::theme::plugin_metrics::cover(t::RADIUS_COVER),
                id,
                &name,
                cover,
                false,
            );
        }
    };
    let uv = cover_uv(texture.size_vec2(), rect.size());
    let along = if crate::ambient::is_app_cover(ctx, texture) {
        0.5
    } else {
        LOWER
    };
    let uv = uv.translate(vec2(0.0, (1.0 - uv.height()) * along - uv.top()));
    glass::image(
        out,
        ctx,
        rect,
        crate::theme::plugin_metrics::cover(t::RADIUS_COVER),
        texture.id(),
        uv,
        Color32::WHITE,
    );
    glass::cover_finish(
        out,
        ctx,
        rect,
        crate::theme::plugin_metrics::cover(t::RADIUS_COVER),
    );
    crate::hosts::cover_used(ctx, texture);
}

/// The card's surface, `lift`ed while it is pointed at or held, with its picture and words.
pub(in crate::ui) fn paint(ui: &Ui, rect: Rect, host: &Host, head: &Head, lift: (bool, bool)) {
    let ctx = ui.ctx();
    let mut out = Vec::new();
    glass::group(
        &mut out,
        ctx,
        rect,
        crate::theme::plugin_metrics::surface(t::RADIUS_PANEL),
        group_fill(),
    );
    lift_shapes(
        &mut out,
        ctx,
        rect,
        crate::theme::plugin_metrics::surface(t::RADIUS_PANEL),
        lift.0,
        lift.1,
    );
    let picture = Rect::from_min_size(rect.min + Vec2::splat(PAD), Vec2::splat(PICTURE));
    match super::card_game(host) {
        Some(app) => picture_of(ui, &mut out, picture, host, app),
        None => mark(&mut out, ctx, picture, &head.line),
    }
    let left = picture.right() + PICTURE_GAP;
    // In the middle beside the picture; a longer head starts level with it.
    let mut y = picture.top() + ((PICTURE - head.lines() * LINE_H) / 2.0).max(0.0);
    let name_h = head.name.rows.len() as f32 * LINE_H;
    out.push(Shape::galley(
        pos2(left, y + (name_h - head.name.size().y) / 2.0),
        head.name.clone(),
        *ON_SURFACE,
    ));
    y += name_h;
    // Level with the first row of the status.
    let rows = head.status.rows.len() as f32;
    let first = (rows * LINE_H - head.status.size().y * (rows - 1.0) / rows) / 2.0;
    lead(&mut out, pos2(left, y + first), &head.line);
    let beside = left + lead_width(&head.line) + LEAD_GAP;
    for (x, words) in [(beside, Some(&head.status)), (left, head.place.as_ref())] {
        let Some(words) = words else { continue };
        let height = words.rows.len() as f32 * LINE_H;
        let at = pos2(x, y + (height - words.size().y) / 2.0);
        out.push(Shape::galley(at, words.clone(), *ON_SURFACE_VARIANT));
        y += height;
    }
    ui.painter().extend(out);
}

/// Where a card's controls go: its action from the start, More at the end and the settings beside it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) struct Foot {
    pub(in crate::ui) start: Pos2,
    pub(in crate::ui) more: Rect,
    pub(in crate::ui) settings: Rect,
}

impl Foot {
    pub(in crate::ui) fn of(card: Rect) -> Self {
        let top = card.bottom() - PAD - ACTION_H;
        let more = Rect::from_min_size(
            pos2(card.right() - ICONS_INSET - ACTION_H, top),
            Vec2::splat(ACTION_H),
        );
        Self {
            start: pos2(card.left() + PAD, top),
            more,
            settings: more.translate(vec2(-ACTION_H - ICONS_GAP, 0.0)),
        }
    }

    /// The room for buttons before More.
    pub(in crate::ui) fn room(&self) -> f32 {
        self.more.left() - crate::theme::plugin_metrics::gap(space::S) - self.start.x
    }
}

fn face(action: PcAction, tone: Tone) -> Face<'static> {
    // Open and Pair say it all: an icon stands only where it tells one action from another.
    Face::new(action.icon(), action.words(), tone, Size::CONTROL)
}

/// How wide a PC's action is, `most` at the widest.
pub(in crate::ui) fn action_width(ui: &Ui, action: PcAction, most: f32) -> f32 {
    face(action, Tone::Quiet).width(ui).min(most)
}

/// A PC's action. While the PC is `checking` it turns and does nothing, but keeps the focus.
pub(in crate::ui) fn action_button(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    action: PcAction,
    said: &str,
    checking: bool,
) -> Response {
    let tone = if matches!(action, PcAction::Resume(_)) {
        Tone::Primary
    } else {
        Tone::Quiet
    };
    action_button_as(ui, rect, id, action, tone, said, checking)
}

/// [`action_button`] in the `tone` its page gives it: the first PC found is the one to pair.
pub(in crate::ui) fn action_button_as(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    action: PcAction,
    tone: Tone,
    said: &str,
    checking: bool,
) -> Response {
    let face = face(action, tone).said(said).working(checking);
    let response = button_in(ui, rect, id, face, true);
    if checking {
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, false, said));
        // It keeps the focus, so it is no disabled widget to egui, which offered a click for it.
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_disabled();
            node.remove_action(egui::accesskit::Action::Click);
        });
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_fill_their_row_and_never_get_narrower_than_their_least_width() {
        for width in [288.0, 360.0, 696.0, 864.0, 1200.0, 1840.0, 2480.0] {
            let (columns, w) = grid(width);
            let row = columns as f32 * (w + CARD_GAP) - CARD_GAP;
            assert!(
                row <= width && row > width - columns as f32,
                "{width}: {row}"
            );
            assert!(columns == 1 || w >= LEAST_W, "{width}: {w}");
        }
        assert_eq!(grid(1200.0).0, 3, "a window 1280 wide");
        assert_eq!(grid(864.0).0, 2, "a TV");
    }

    #[test]
    fn the_quiet_icons_stand_apart_in_the_card() {
        for width in [288.0, 389.0] {
            let card = Rect::from_min_size(pos2(40.0, 60.0), vec2(width, 164.0));
            let foot = Foot::of(card);
            assert!(card.contains_rect(foot.more) && card.contains_rect(foot.settings));
            assert!(foot.settings.right() < foot.more.left());
            assert!(foot.start.x + foot.room() < foot.more.left());
        }
    }
}
