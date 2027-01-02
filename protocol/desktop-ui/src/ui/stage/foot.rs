//! A stage whose artwork is the whole page: the name, Play and one line of facts stand at its foot, over the row of games.
//! Everything is measured from there up, so a long name takes some of the artwork and never moves Play.

use super::art::{Fade, fill_uv, veil};
use super::buttons::Offer;
use super::plugins::{Ask, Said, Words, fading, sharp_size, title};
use super::*;
use nightjar_policy::plugin::{Part, Place, Room};

/// Where the part of the artwork stands that matters most, as shares of it.
const FOCUS: Vec2 = vec2(0.5, 0.35);
/// The name and the facts are a column beside the artwork, not a line across all of it.
const WORDS_MOST: f32 = 760.0;
/// The least a line of facts needs beside Play. With less it stands under the name.
const FACTS_LEAST: f32 = 140.0;
/// How many times its own size artwork may get to reach from one side of the page to the other.
const WIDEST: f32 = 3.2;
const EASE: usize = 8;

impl Stage<'_> {
    pub(super) fn at_foot(self, ui: &mut Ui, place: &Place, room: &Room, ask: &Ask<'_>) -> Placed {
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let body = ui.available_rect_before_wrap();
        let strip = place.strip.expect("a stage at the foot of its artwork");
        let bar = frame::bar_end(&ctx) + self.over;
        let end = body.top() + bar + place.most;
        let gap = place.gap;
        // Nothing lies on the fold of a half open phone that stands like a book: the words keep to the half they begin in.
        let fold = safe_area::duo(&ctx).and_then(|duo| duo.fold);
        let inner = match fold.filter(|fold| fold.width() <= fold.height()) {
            Some(fold) if body.left() < fold.left() && fold.right() < body.right() => {
                fold.left() - gap - body.left()
            }
            _ => body.width(),
        };

        // The choice of the games has its place at the end of Play's line before Play gets the rest.
        let beside = strip.line == 0.0 && ask.choice > 0.0;
        let taken = if beside && inner == body.width() {
            ask.choice + gap
        } else {
            0.0
        };
        let offer = Offer {
            width: (inner - taken).max(1.0),
            wide: place.wide_play,
            round: false,
        };
        let buttons = (ask.fit)(ui, offer).size();
        let quiet = |line: &Line| Line {
            ink: *ON_SURFACE_VARIANT,
            ..line.clone()
        };
        // The state of the game comes first: what its PC or its store says of it. Problems are whole, and never beside Play.
        let (facts, problems): (Vec<_>, Vec<_>) = self.lines.iter().partition(|l| l.rows == 1);
        let fact = self.status.as_ref().or(facts.first().copied()).map(quiet);
        let left = offer.width - buttons.x - gap;
        let facts_beside = strip.facts && left >= FACTS_LEAST;
        let width = inner.min(WORDS_MOST);
        let highest = place.most - place.top - place.foot - buttons.y - place.after;
        let words = |sizes: [f32; 2], rows: usize| {
            let mut words = Words::default();
            let name = title(ui, self.title, sizes, width, rows, *ON_SURFACE);
            words.say(0.0, Said::Title(name));
            let mut say = |line: Line| {
                let galley = line_galley(ui, &line, width);
                words.say(4.0, Said::Line(line, galley));
            };
            if !facts_beside && let Some(line) = &fact {
                say(line.clone());
            }
            for line in &problems {
                say((*line).clone());
            }
            words
        };
        let mut said = words(place.title, 2);
        if said.size.y > highest {
            said = words([place.title[1]; 2], 1);
        }
        // A very short split window can scroll the row. Its title must still clear the bar.
        let end = if room.part == Part::Whole {
            end + (said.size.y - highest).max(0.0)
        } else {
            end
        };
        let play = end - place.foot - buttons.y;
        let actions = Rect::from_min_size(pos2(body.left(), play), vec2(offer.width, buttons.y));
        let choice = Rect::from_min_size(
            pos2(
                body.right() - ask.choice,
                end - place.foot - Size::STAGE.height,
            ),
            vec2(ask.choice, Size::STAGE.height),
        );

        let words_at = pos2(body.left(), play - place.after - said.size.y);

        let page_end = match room.part {
            Part::Whole => body.top() + screen.height(),
            _ => end,
        };
        let page = Rect::from_x_y_ranges(screen.x_range(), body.top()..=page_end);
        let fade = Fade::step(&ctx, self.id.with("art"), self.game, self.picture);
        if let Some(was) = &fade.was {
            ground(ui, page, was, fade.leaving());
        }
        ground(ui, page, &fade.now, fade.along);
        shade(
            ui,
            page,
            bar,
            words_at.y - page.top(),
            play - page.top(),
            end - page.top(),
        );

        let title = said.paint(ui, words_at, width, false, 0.0);
        if facts_beside && let Some(line) = fact {
            let galley = line_galley(ui, &line, left);
            let x = actions.left() + buttons.x + gap;
            let y = play + (Size::STAGE.height - galley.size().y) * 0.5;
            paint_line(ui.painter(), pos2(x, y), &line, galley);
        }
        let end = match (room.part, safe_area::duo_fold_across(&ctx)) {
            (Part::Stage, Some(fold)) => end.max(body.top() + fold.bottom() - screen.top()),
            _ => end,
        };
        ui.advance_cursor_after_rect(body.with_max_y(end));
        Placed {
            stage: Rect::from_x_y_ranges(screen.x_range(), body.top()..=end),
            title,
            words: title,
            actions,
            cover: None,
            upright: false,
            over_art: true,
            offer: offer.width,
            wide: place.wide_play,
            round: None,
            strip: Some((strip, choice)),
        }
    }
}

/// `picture` over the whole of `rect`. A shop's small banner or a game with a cover alone gives its colours.
fn ground(ui: &Ui, rect: Rect, picture: &Picture, alpha: f32) {
    let Picture::Wide { art, soft } = picture else {
        picture.paint(ui, rect, false, alpha, rect);
        return;
    };
    let (own, painter) = (art.size_vec2(), ui.painter());
    let tint = Color32::WHITE.gamma_multiply(alpha);
    let density = ui.ctx().pixels_per_point();
    let mut size = sharp_size(own, rect.size(), density);
    // A page that is its artwork has no sides without it: a little softness across a large screen is the smaller fault.
    let across = rect.width() / own.x;
    if size.x < rect.width() && across * density <= WIDEST {
        size = own * across;
    }
    if size.y >= rect.height() - 0.5 {
        painter.image(art.id(), rect, fill_uv(own, rect.size(), FOCUS), tint);
        return;
    }
    if let Some(soft) = soft {
        let uv = fill_uv(soft.size_vec2(), rect.size(), Vec2::splat(0.5));
        painter.image(soft.id(), rect, uv, tint);
    }
    if size.x >= rect.width() * 0.6 {
        painter.add(fading(art, size, rect, alpha));
    }
}

/// The page's own colour over its artwork: under the bar, and from a little over the name down to the games. All places count
/// from the top of `rect`. White words stay readable on snow, and the artwork between them is as it is.
fn shade(ui: &Ui, rect: Rect, bar: f32, name: f32, play: f32, end: f32) {
    let canvas = frame::canvas(ui.ctx());
    let eased = |from: (f32, f32), to: (f32, f32)| {
        (0..=EASE).map(move |n| {
            let t = n as f32 / EASE as f32;
            let share = t * t * (3.0 - 2.0 * t);
            (
                egui::lerp(from.0..=to.0, t),
                egui::lerp(from.1..=to.1, share),
            )
        })
    };
    let painter = ui.painter();
    // A low page has less artwork to give.
    let fade = (rect.height() * 0.08).clamp(28.0, 84.0);
    // Keep the whole bar over the scrim, including the status inset. Its quietest
    // words must still read against pure white at the very bottom of the bar.
    let (edge, under, title, action) = match crate::theme::look() {
        crate::theme::Look::HighContrast => (0.96, 0.92, 0.94, 0.96),
        crate::theme::Look::Day => (0.86, 0.80, 0.78, 0.90),
        _ => (0.80, 0.76, 0.72, 0.86),
    };
    let top = eased((bar, under), (bar + fade, 0.0));
    painter.add(veil(
        rect,
        true,
        std::iter::once((0.0, edge)).chain(top),
        canvas,
    ));
    // In a half of its own the artwork ends with the stage, without an edge.
    let last = if end >= rect.height() - 1.0 {
        1.0
    } else {
        0.94
    };
    let over = (name - ((name - bar) * 0.5).clamp(56.0, 120.0)).max(0.0);
    let low = eased((over, 0.0), (name, title))
        .chain(eased((name, title), (play.max(name + 1.0), action)).skip(1))
        .chain([(end.max(play + 1.0), last), (rect.height().max(end), 1.0)]);
    painter.add(veil(rect, true, low, canvas));
}

#[test]
fn panorama_shade_covers_the_last_letter_of_the_bar_even_in_a_low_window() {
    use crate::theme::{self, Look};
    theme::own_palette();
    let ctx = egui::Context::default();
    for (look, least, at_name) in [
        (Look::Night, 0.75, 0.72),
        (Look::Day, 0.79, 0.78),
        (Look::HighContrast, 0.92, 0.94),
    ] {
        theme::set_theme_look(&ctx, look, true);
        let mut frame = ctx.run_ui(Default::default(), |ui| {
            shade(
                ui,
                Rect::from_min_size(Pos2::ZERO, vec2(640., 300.)),
                96.,
                160.,
                200.,
                260.,
            );
        });
        frame.textures_delta.clear();
        let mut meshes = frame.shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Mesh(mesh) => Some(mesh),
            _ => None,
        });
        let at = |mesh: &egui::Mesh, y: f32| {
            let pair = mesh
                .vertices
                .windows(3)
                .find(|v| v[0].pos.y <= y && v[2].pos.y >= y && v[2].pos.y > v[0].pos.y)
                .unwrap();
            let t = (y - pair[0].pos.y) / (pair[2].pos.y - pair[0].pos.y);
            egui::lerp(
                f32::from(pair[0].color.a())..=f32::from(pair[2].color.a()),
                t,
            ) / 255.
        };
        assert!(at(meshes.next().unwrap(), 84.) + 0.003 >= least, "{look:?}");
        assert!(
            at(meshes.next().unwrap(), 160.) + 0.003 >= at_name,
            "{look:?}"
        );
    }
}
