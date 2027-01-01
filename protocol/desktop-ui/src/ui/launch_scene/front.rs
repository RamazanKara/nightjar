//! A start on a look with a round Play: the stage it was pressed on stays where it is, and a ring turns around Play until the
//! first picture. What happens stands in Play's own line, its steps under it, and the one way out at the foot of the window.

use super::super::*;
use crate::glyphs::{self, Piece};
use crate::ui::stage::{Ask, Fit, Line, Picture, Placed, Stage};
use crate::ui::{design_tokens as t, frame, transition};
use nightjar_policy::plugin::{Look as Recipe, Stage as Kind};

/// The ring around Play: its air and line, how long a turn takes, and how much of it is drawn.
const RING_AIR: f32 = 3.0;
const RING_LINE: f32 = 4.0;
const TURN_SECONDS: f64 = 1.1;
const RING_PART: f32 = 0.35;
/// The word in Play's line and its height, and how much of the page the lines under it may take.
const WORD_LINE: f32 = 20.0;
const LINES_GAP: f32 = 4.0;
const LINES_SHARE: f32 = 0.84;
/// The keys stand here, as a share of the window's height, and at least this far under the lines.
const KEYS_AT: f32 = 0.864;
const KEYS_GAP: f32 = 10.0;
const KEYS_H: f32 = t::SIZE_TOUCH_MIN;
const KEYS_PAD: f32 = 20.0;
const KEYS_BETWEEN: f32 = 12.0;
const CAP_GAP: f32 = 8.0;

/// The stage with a round Play that was drawn last: a start keeps its places.
#[derive(Clone, Debug)]
pub(in crate::ui) struct Before {
    pub host: u64,
    pub app: u32,
    /// A game's own page, not Home.
    pub page: bool,
    /// [`Before::room`].
    pub room: Rect,
    pub window: Vec2,
    pub over: f32,
    pub cover: f32,
    pub dock: bool,
    /// The facts under the name.
    pub facts: Vec<Line>,
    /// How many buttons stood beside Play or under it.
    pub rest: usize,
}

impl Before {
    /// The `last` one in this window, else Home's.
    pub fn of(ctx: &egui::Context, last: Option<&Self>) -> Self {
        let window = ctx.content_rect().size();
        let last = last.filter(|last| last.window == window);
        last.cloned().unwrap_or_else(|| Self::home(ctx))
    }

    /// The room a stage was given, as a start takes it: where it is while the name and Play show whole, else as if its page had
    /// not `scrolled`.
    pub fn room(ctx: &egui::Context, room: Rect, placed: &Placed, scrolled: f32) -> Rect {
        let shown = frame::page_rect(ctx).y_range();
        let parts = placed.title.union(placed.actions).y_range();
        if shown.contains(parts.min) && shown.contains(parts.max) {
            room
        } else {
            room.translate(vec2(0.0, scrolled))
        }
    }

    /// The id its art is kept under, so that it does not fade in again.
    pub fn stage_id(&self) -> Id {
        Id::unique(if self.page {
            "game-stage"
        } else {
            "home-stage"
        })
    }

    /// Puts `stage` in `room` the way this one stood in its own.
    pub fn place(&self, ui: &mut Ui, look: &Recipe, stage: Stage<'_>, room: Rect) -> Placed {
        let fit = |_: &Ui, _| Fit {
            rest: vec![Size::STAGE.height; self.rest],
            ..Fit::default()
        };
        let ask = Ask {
            recipe: Some(look),
            game: self.page,
            cover: self.cover,
            dock: self.dock,
            details: None,
            fit: &fit,
        };
        ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
            stage.on_page(ui, None, &ask)
        })
        .inner
    }

    fn home(ctx: &egui::Context) -> Self {
        let (left, right) = frame::margins(ctx);
        let page = frame::page_rect(ctx);
        Self {
            host: 0,
            app: 0,
            page: false,
            room: page
                .with_min_x(page.left() + left)
                .with_max_x(page.right() - right),
            window: ctx.content_rect().size(),
            over: 0.0,
            cover: 1.0,
            dock: false,
            facts: Vec::new(),
            rest: 1,
        }
    }
}

/// What the launch curtain needs to go on as the launcher began: its look, and the stage.
#[derive(Clone)]
pub struct Kept {
    pub(in crate::ui) look: Box<Recipe>,
    prepared: Option<crate::theme::plugin::Prepared>,
    pub(in crate::ui) before: Option<Before>,
}

impl Kept {
    #[cfg(test)]
    pub(in crate::ui) fn showcase() -> Self {
        use nightjar_policy::plugin::{Options, bundled};
        let look = bundled("showcase").unwrap();
        let look = look.resolve("", &Options::default()).unwrap();
        Self {
            prepared: Some(crate::theme::plugin::Prepared::new(&look, look.colors)),
            look: Box::new(look),
            before: None,
        }
    }

    /// Draws in the look: over a stream Nightjar's own is on.
    pub(in crate::ui) fn draw<R>(&self, add: impl FnOnce() -> R) -> R {
        use crate::theme::plugin;
        let was = plugin::active();
        plugin::set(self.prepared);
        let drawn = add();
        plugin::set(was);
        drawn
    }
}

impl Launcher {
    /// [`Kept`], where a start keeps its stage.
    pub fn kept_start(&self) -> Option<Kept> {
        let look = self.plugins.look.as_ref();
        look.filter(|look| keeps_stage(Some(look)))
            .map(|look| Kept {
                look: look.clone(),
                prepared: self.plugins.prepared,
                before: self.before_start.clone(),
            })
    }
}

/// Whether a start of this look keeps its stage.
pub(in crate::ui) fn keeps_stage(look: Option<&Recipe>) -> bool {
    look.is_some_and(|look| look.parts.home.stage == Kind::Center)
}

/// What the ring says.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::ui) enum Ring {
    /// The start is under way. Without motion the ring is as long as the start has come, where that is known.
    Turning(Option<f32>),
    /// It waits for the player.
    Waits,
}

/// What can be done, with the key that does it. A pointer, a finger or a screen reader presses it here.
pub(in crate::ui) struct KeyHint<'a> {
    pub id: Id,
    pub pieces: &'a [Piece],
    pub does: &'a str,
}

/// A line under the word. It is left out where there is no room for it.
pub(in crate::ui) struct Under<'a> {
    pub words: &'a str,
    pub ink: Color32,
    pub rows: usize,
}

pub(in crate::ui) struct Start<'a> {
    pub look: &'a Recipe,
    pub before: Option<&'a Before>,
    pub host: u64,
    pub app: u32,
    pub picture: Picture,
    pub status: Line,
    pub title: &'a str,
    /// What happens now, in the place of Play's word.
    pub word: &'a str,
    pub lines: Vec<Under<'a>>,
    pub ring: Ring,
    pub keys: &'a [KeyHint<'a>],
}

impl Start<'_> {
    /// Draws the start over the whole window. The key that was pressed on the screen.
    pub(in crate::ui) fn show(self, ui: &mut Ui) -> Option<Id> {
        let ctx = ui.ctx().clone();
        let window = ctx.content_rect();
        let shown = Id::unique(("start", self.host, self.app));
        let come = transition::turned(&ctx, Id::unique("launcher-page"), shown);
        transition::set_arriving(&ctx, false);
        let before = Before::of(&ctx, self.before);
        let own = (before.host, before.app) == (self.host, self.app);
        let stage = Stage {
            id: before.stage_id(),
            game: Id::unique(("stage", self.host, self.app)),
            picture: self.picture,
            status: Some(self.status),
            title: self.title,
            lines: if own {
                before.facts.clone()
            } else {
                Vec::new()
            },
            over: before.over,
        };
        let placed = before.place(ui, self.look, stage, before.room);
        let (play, _) = placed.buttons(&Fit::default());
        let size = Size {
            height: play.height(),
            ..Size::PLAY
        };
        let face = Face::new(Some(Icon::Play), "", Tone::Primary, size);
        still_button(ui, play, Id::unique("launch-play"), face);
        ui.multiply_opacity(come);
        ring(ui, play, self.ring);

        let safe = safe_area::safe_area(&ctx);
        let lowest = window.bottom() - safe.bottom - space::S - KEYS_H / 2.0;
        let rows = key_rows(ui, self.keys, window.width() - 2.0 * space::L);
        let above = (rows.len().saturating_sub(1)) as f32 * (KEYS_H + KEYS_BETWEEN);
        let most = lowest - above - KEYS_H / 2.0 - KEYS_GAP;
        let mut y = word(ui, &placed, self.word) + LINES_GAP;
        for line in &self.lines {
            let format = egui::TextFormat {
                font_id: regular(text::BODY),
                color: line.ink,
                line_height: Some(t::TYPE_BODY_LINE),
                ..Default::default()
            };
            let mut job = egui::text::LayoutJob::single_section(line.words.to_owned(), format);
            job.wrap.max_width = before.room.width() * LINES_SHARE;
            job.wrap.max_rows = line.rows;
            job.halign = Align::Center;
            let galley = ui.painter().layout_job(job);
            let h = galley.size().y;
            if y + h > most {
                break;
            }
            let at = pos2(play.center().x, y);
            ui.painter().galley(at, galley, line.ink);
            y += h;
        }
        let keys = (window.top() + window.height() * KEYS_AT)
            .max(y + KEYS_GAP + KEYS_H / 2.0 + above)
            .min(lowest);
        let mut pressed = None;
        for (n, row) in rows.into_iter().enumerate() {
            let y = keys - above + n as f32 * (KEYS_H + KEYS_BETWEEN);
            pressed = key_line(ui, pos2(play.center().x, y), row).or(pressed);
        }
        pressed
    }
}

/// The word under a round Play, and where its line ends.
pub(in crate::ui) fn word(ui: &Ui, placed: &Placed, words: &str) -> f32 {
    let mut job =
        egui::text::LayoutJob::simple_singleline(words.to_owned(), semibold(16.0), Color32::WHITE);
    job.wrap = egui::text::TextWrapping::truncate_at_width(placed.actions.width());
    let word = ui.painter().layout_job(job);
    let top = placed.word_top();
    let at = pos2(placed.actions.center().x - word.size().x / 2.0, top);
    ui.painter().galley(at, word, Color32::WHITE);
    top + WORD_LINE
}

fn ring(ui: &Ui, play: Rect, ring: Ring) {
    const POINTS: usize = 48;
    const FRAME: std::time::Duration = std::time::Duration::from_nanos(1_000_000_000 / 60);
    use std::f32::consts::{FRAC_PI_2, TAU};
    let ctx = ui.ctx();
    let center = play.center();
    let radius = play.width() / 2.0 + RING_AIR + RING_LINE / 2.0;
    let painter = ui.painter();
    let done = match ring {
        Ring::Waits => {
            painter.circle_stroke(center, radius, Stroke::new(RING_LINE, *WARN));
            return;
        }
        Ring::Turning(done) => done,
    };
    let ink = Color32::WHITE;
    let track = Stroke::new(RING_LINE, ink.gamma_multiply(0.19));
    painter.circle_stroke(center, radius, track);
    let (from, part) = if spring::motion(ctx) {
        ctx.request_repaint_after(FRAME);
        let time = ctx.input(|i| i.time);
        ((time / TURN_SECONDS).fract() as f32, RING_PART)
    } else {
        (0.0, done.unwrap_or(RING_PART))
    };
    if part <= 0.0 {
        return;
    }
    let arc: Vec<Pos2> = (0..=POINTS)
        .map(|n| {
            let turn = from + part * n as f32 / POINTS as f32;
            center + radius * Vec2::angled(turn * TAU - FRAC_PI_2)
        })
        .collect();
    for end in [arc[0], arc[POINTS]] {
        painter.circle_filled(end, RING_LINE / 2.0, ink);
    }
    painter.add(egui::Shape::line(arc, Stroke::new(RING_LINE, ink)));
}

/// A key's words, what its cap takes before them, and how wide it is.
fn key_size(ui: &Ui, key: &KeyHint<'_>) -> (std::sync::Arc<egui::Galley>, f32, f32) {
    let font = semibold(t::TYPE_SUB_SIZE);
    let does = ui
        .painter()
        .layout_no_wrap(key.does.to_owned(), font, *ON_SURFACE);
    let cap = if key.pieces.is_empty() {
        0.0
    } else {
        glyphs::width(ui, key.pieces) + CAP_GAP
    };
    let width = cap + does.size().x + 2.0 * KEYS_PAD;
    (does, cap, width)
}

/// The keys in one row, or one under the other where `room` is too narrow for that.
fn key_rows<'a, 'k>(ui: &Ui, keys: &'a [KeyHint<'k>], room: f32) -> Vec<&'a [KeyHint<'k>]> {
    let all: f32 = keys
        .iter()
        .map(|key| key_size(ui, key).2 + KEYS_BETWEEN)
        .sum();
    if all - KEYS_BETWEEN <= room {
        vec![keys]
    } else {
        keys.chunks(1).collect()
    }
}

/// The keys side by side with their middle `at`. Without a key to show, each is a button for a finger or a mouse.
fn key_line(ui: &Ui, at: Pos2, keys: &[KeyHint<'_>]) -> Option<Id> {
    let ink = *ON_SURFACE;
    let set: Vec<_> = keys
        .iter()
        .map(|key| {
            let (does, cap, width) = key_size(ui, key);
            (key, does, cap, width)
        })
        .collect();
    let all: f32 = set.iter().map(|(.., width)| width).sum();
    let gaps = KEYS_BETWEEN * set.len().saturating_sub(1) as f32;
    let mut x = at.x - (all + gaps) / 2.0;
    let mut pressed = None;
    for (key, does, cap, width) in set {
        let rect = Rect::from_min_size(pos2(x, at.y - KEYS_H / 2.0), vec2(width, KEYS_H));
        let response = ui.interact(rect, key.id, Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, key.does));
        if key.pieces.is_empty() {
            ui.painter().rect_filled(rect, KEYS_H / 2.0, *SURFACE_HIGH);
        } else {
            glyphs::paint(ui, pos2(x + KEYS_PAD, at.y), key.pieces);
        }
        let words = pos2(x + KEYS_PAD + cap, at.y - does.size().y / 2.0);
        ui.painter().galley(words, does, ink);
        if response.clicked() {
            pressed = Some(key.id);
        }
        x = rect.right() + KEYS_BETWEEN;
    }
    pressed
}

/// Takes OK away: only Back ends a start here, so a second press of Play does not. A screen reader's press of what has the
/// focus still counts.
pub(super) fn drop_ok(ctx: &egui::Context) {
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            !matches!(
                e,
                egui::Event::Key {
                    key: Key::Enter | Key::Space,
                    pressed: true,
                    ..
                }
            )
        });
    });
}
