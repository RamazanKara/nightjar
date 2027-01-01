//! What a start says over its game's art: the PC, the game, the step, and how far it has come. The
//! launcher shows it from Play until the first picture, and the launch curtain over the stream after
//! that. Its buttons stay in the window whatever else has to give way.

use super::super::*;
use crate::ui::design_tokens as t;
use crate::ui::frame::{self, Form};
use crate::ui::stage::{self, CoverAt, Picture};
use egui::Galley;
use std::sync::Arc;

/// What stands before the first line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) enum Lead {
    /// The start is under way.
    Turning,
    /// It waits for the player, or has a problem.
    Dot(Color32),
}

/// One of the lines under the title.
pub(in crate::ui) struct Line<'a> {
    pub words: &'a str,
    pub ink: Color32,
    pub rows: usize,
}

pub(in crate::ui) struct Words<'a> {
    pub lead: Lead,
    /// Over the title: the PC, or what it wants.
    pub status: &'a str,
    pub title: &'a str,
    pub lines: Vec<Line<'a>>,
    /// How many of [`STEPS`] have begun.
    pub done: Option<usize>,
    /// A reported fraction of a Steam download in place of connection steps.
    pub download: Option<u16>,
}

/// The art under the words: the stage's own id, the game, and its picture.
pub(in crate::ui) struct Under {
    pub id: Id,
    pub game: Id,
    pub picture: Picture,
}

/// Where the words ended up.
pub(in crate::ui) struct Placed {
    pub words: Rect,
    /// The room for the buttons, `Size::STAGE` high.
    pub actions: Rect,
    /// The window is so low that some of the words gave way.
    pub tight: bool,
    /// The buttons stand over a picture, where a neutral one needs the fill that shows on it by day.
    pub over_art: bool,
}

/// The steps of a start: the app, the stream, its connection, video, audio and input.
pub(in crate::ui) const STEPS: usize = 6;
const STEP_H: f32 = 4.0;
const STEP_GAP: f32 = 6.0;
const STEPS_W: f32 = 320.0;
const RING: f32 = 8.0;
const DOT: f32 = 4.0;
const LEAD_GAP: f32 = 8.0;
/// Between a cover on an upright screen and the words under it.
const COVER_AIR: f32 = 12.0;
/// The widest the words get beside the art, and their share of the page.
const WORDS_MOST: f32 = 600.0;
const SHARE: f32 = 0.45;
const SHARE_NARROW: f32 = 0.62;

/// The gaps of the block: under the first line, over each line, over the steps, over the buttons.
#[derive(Clone, Copy)]
struct Gaps {
    title: f32,
    line: f32,
    steps: f32,
    actions: f32,
}

/// The column the words stand in, from side to side, and how far down the buttons go.
pub(in crate::ui) fn column(ctx: &egui::Context) -> (egui::Rangef, f32) {
    let screen = ctx.content_rect();
    let (left, right) = frame::margins(ctx);
    let page = screen.left() + left..=screen.right() - right;
    let room = page.end() - page.start();
    let share = if stage::is_upright(ctx) {
        room
    } else if frame::is_narrow(ctx) {
        room * SHARE_NARROW
    } else {
        room * SHARE
    };
    let width = share.min(WORDS_MOST);
    let air = (screen.height() * 0.06).clamp(space::M, space::XXXL);
    let foot = screen.bottom() - air.max(safe_area::safe_area(ctx).bottom + space::M);
    (egui::Rangef::new(*page.start(), page.start() + width), foot)
}

struct Laid {
    status: Arc<Galley>,
    title: Arc<Galley>,
    lines: Vec<(Arc<Galley>, Color32)>,
    steps: bool,
    gaps: Gaps,
}

impl Laid {
    fn height(&self) -> f32 {
        let lines = self.lines.iter().map(|(line, _)| line);
        let under: f32 = lines.map(|line| self.gaps.line + line.size().y).sum();
        let steps = if self.steps {
            self.gaps.steps + STEP_H
        } else {
            0.0
        };
        self.status.size().y + self.gaps.title + self.title.size().y + under + steps
    }
}

impl Words<'_> {
    fn lay(&self, ui: &Ui, width: f32, low: bool, tight: bool) -> Laid {
        let line = |words: &str, ink: Color32, rows: usize, width: f32| {
            let format = egui::TextFormat {
                font_id: regular(text::BODY),
                color: ink,
                line_height: Some(t::TYPE_BODY_LINE),
                ..Default::default()
            };
            let mut job = egui::text::LayoutJob::single_section(words.to_owned(), format);
            job.wrap.max_width = width.max(1.0);
            job.wrap.max_rows = rows;
            ui.painter().layout_job(job)
        };
        let beside = width - 2.0 * RING - LEAD_GAP;
        let status = line(self.status, *ON_SURFACE, if tight { 1 } else { 2 }, beside);
        let title = if tight {
            let mut job = egui::text::LayoutJob::simple_singleline(
                self.title.to_owned(),
                bold(text::TITLE),
                *ON_SURFACE,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
            ui.painter().layout_job(job)
        } else {
            stage::title(ui, self.title, width)
        };
        let rows = |rows: usize| if tight { rows.min(2) } else { rows };
        let gaps = if low || tight {
            Gaps {
                title: 2.0,
                line: 4.0,
                steps: crate::theme::plugin_metrics::gap(space::M),
                actions: crate::theme::plugin_metrics::gap(space::L),
            }
        } else {
            Gaps {
                title: 6.0,
                line: crate::theme::plugin_metrics::gap(space::S),
                steps: crate::theme::plugin_metrics::gap(space::XL),
                actions: crate::theme::plugin_metrics::gap(space::XL),
            }
        };
        Laid {
            status,
            title,
            lines: self
                .lines
                .iter()
                .map(|l| (line(l.words, l.ink, rows(l.rows), width), l.ink))
                .collect(),
            steps: self.done.is_some() || self.download.is_some(),
            gaps,
        }
    }

    /// Draws the words over the art `under` them, so that buttons `actions_h` high end at the foot of
    /// the window.
    pub(in crate::ui) fn show(&self, ui: &Ui, under: Under, actions_h: f32) -> Placed {
        let ctx = ui.ctx();
        let screen = ctx.content_rect();
        let (across, foot) = column(ctx);
        let width = across.span();
        let top = screen.top() + safe_area::safe_area(ctx).top + space::S;
        let low = Form::of(ctx).is_low();
        let room = foot - actions_h - top;
        // What a low window has no room for goes in this order: the steps, the large type.
        let mut laid = self.lay(ui, width, low, false);
        let over = |laid: &Laid| laid.height() + laid.gaps.actions > room;
        let tight = over(&laid);
        if tight {
            laid.steps = false;
        }
        if over(&laid) {
            laid = self.lay(ui, width, low, true);
            laid.steps = false;
        }
        let actions = Rect::from_x_y_ranges(across, foot - actions_h..=foot);
        let mut y = (actions.top() - laid.gaps.actions - laid.height()).max(top);
        let words_top = y;
        // A cover stands beside the words down to the buttons' foot, or on an upright screen over them.
        let cover = if stage::is_upright(ctx) {
            CoverAt::Launch(words_top - COVER_AIR)
        } else {
            CoverAt::Launch(foot)
        };
        let over_art = !matches!(under.picture, Picture::Plain) && Form::of(ctx) != Form::Phone;
        stage::backdrop(
            ui,
            under.id,
            under.game,
            under.picture,
            screen,
            cover,
            across.min + laid.title.size().x,
        );
        let left = across.min;
        let painter = ui.painter();
        let row = laid.status.rows.first().map_or(0.0, |r| r.rect().height());
        let middle = y + row / 2.0;
        let lead = match self.lead {
            Lead::Turning => {
                let mut out = Vec::new();
                let center = pos2(left + RING, middle);
                dialogs::ring_shapes(&mut out, ctx, center, RING);
                painter.extend(out);
                2.0 * RING
            }
            Lead::Dot(ink) => {
                painter.circle_filled(pos2(left + DOT, middle), DOT, ink);
                2.0 * DOT
            }
        };
        let status_h = laid.status.size().y;
        painter.galley(pos2(left + lead + LEAD_GAP, y), laid.status, *ON_SURFACE);
        y += status_h + laid.gaps.title;
        let title_h = laid.title.size().y;
        painter.galley(pos2(left, y), laid.title, *ON_SURFACE);
        y += title_h;
        for (line, ink) in laid.lines {
            y += laid.gaps.line;
            let h = line.size().y;
            painter.galley(pos2(left, y), line, ink);
            y += h;
        }
        if laid.steps {
            y += laid.gaps.steps;
            let whole = if stage::is_upright(ctx) {
                width
            } else {
                width.min(STEPS_W)
            };
            let track = Rect::from_min_size(pos2(left, y), vec2(whole, STEP_H));
            if let Some(per_mille) = self.download {
                painter.rect_filled(track, STEP_H / 2.0, shade::TINT_TRACK_FILL.get());
                let mut fill = track;
                fill.set_width(whole * f32::from(per_mille) / 1000.0);
                painter.rect_filled(fill, STEP_H / 2.0, *MOON);
            } else if let Some(done) = self.done {
                steps(ui, track, done);
            }
            y += STEP_H;
        }
        Placed {
            words: Rect::from_x_y_ranges(across, words_top..=y),
            actions,
            tight,
            over_art,
        }
    }
}

/// The steps of the start, `done` of them in ruby.
fn steps(ui: &Ui, rect: Rect, done: usize) {
    let width = (rect.width() - STEP_GAP * (STEPS - 1) as f32) / STEPS as f32;
    for n in 0..STEPS {
        let left = rect.left() + n as f32 * (width + STEP_GAP);
        let step = Rect::from_min_size(pos2(left, rect.top()), vec2(width, rect.height()));
        let ink = if n < done {
            *MOON
        } else {
            shade::TINT_TRACK_FILL.get()
        };
        ui.painter().rect_filled(step, STEP_H / 2.0, ink);
    }
}

/// A quiet line in the room beside the last button: it comes a moment after the page, and nothing moves
/// for it. None when it does not fit there.
pub(in crate::ui) fn beside(ui: &Ui, words: &str, room: Rect) -> Option<Arc<Galley>> {
    const LEAST: f32 = 120.0;
    const ROWS: usize = 3;
    let mut job = egui::text::LayoutJob::simple(
        words.to_owned(),
        regular(text::LABEL),
        *ON_SURFACE_VARIANT,
        room.width().max(1.0),
    );
    job.wrap.max_rows = ROWS;
    let line = ui.painter().layout_job(job);
    (room.width() >= LEAST && !line.elided).then_some(line)
}

/// How many steps have begun, by the English words the worker says. None for words that are no step
/// (a check before the start).
pub(in crate::ui) fn begun(stage: &str) -> usize {
    match stage {
        "Starting the app on the PC" | "Finding the PC" | "Starting the game…" => 1,
        "Setting up the stream" | "Negotiating the stream…" => 2,
        "Starting the stream" | "Connecting to the PC…" => 3,
        "Starting video" | "Starting video…" => 4,
        "Starting audio" | "Starting audio…" => 5,
        "Connecting input" | "Starting input…" => 6,
        _ => 0,
    }
}
