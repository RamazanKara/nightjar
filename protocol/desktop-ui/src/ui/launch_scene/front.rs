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
/// The least of it: a start that has come nowhere yet is under way too.
const RING_LEAST: f32 = 0.06;
/// Between the word in Play's line and the lines under it, and how much of the page they may take.
const LINES_GAP: f32 = 4.0;
const LINES_SHARE: f32 = 0.84;
const WORD_ROWS: usize = 2;
/// In a window lower than this the lines can need more room than there is between Play and the keys.
const LOW: f32 = 600.0;
/// The keys stand here, as a share of the window's height, and at least this far under the lines.
const KEYS_AT: f32 = 0.864;
const KEYS_GAP: f32 = 10.0;
const KEYS_H: f32 = t::SIZE_TOUCH_MIN;
const KEYS_PAD: f32 = 20.0;
const KEYS_AIR: f32 = 8.0;
const KEYS_BETWEEN: f32 = 12.0;
const CAP_GAP: f32 = 8.0;
/// For this many seconds a second press of Play does not press what has the focus by then.
const GRACE: f64 = 1.0;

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
    /// [`Ask::back`].
    pub back: Option<f32>,
    /// Name and Play stood in one slim line, which has no room for why a start failed.
    pub strip: bool,
    /// The facts under the name.
    pub facts: Vec<Line>,
    /// [`Ask::facts`].
    pub under: f32,
    /// How wide the buttons beside Play or under it were.
    pub rest: Vec<f32>,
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

    /// Puts `stage` in `room` the way this one stood in its own, its words [`Ask::clear`] of something.
    pub fn place(
        &self,
        ui: &mut Ui,
        look: &Recipe,
        stage: Stage<'_>,
        room: Rect,
        clear: Option<Rect>,
    ) -> Placed {
        let fit = |_: &Ui, _| Fit {
            rest: self.rest.clone(),
            ..Fit::default()
        };
        let ask = Ask {
            recipe: Some(look),
            game: self.page,
            cover: self.cover,
            dock: self.dock,
            back: self.back,
            bar: 0.0,
            details: None,
            choice: 0.0,
            between: 0.0,
            one_row: false,
            clear,
            facts: self.under,
            usual: None,
            fit: &fit,
        };
        ui.scope_builder(UiBuilder::new().max_rect(room), |ui| {
            stage.on_page(ui, None, &ask)
        })
        .inner
    }

    /// Where [`Self::place`] would put it, without a trace on the screen.
    fn measure(&self, ui: &mut Ui, look: &Recipe, stage: Stage<'_>, room: Rect) -> Placed {
        let mut hidden = ui.new_child(UiBuilder::new().max_rect(room).invisible());
        self.place(&mut hidden, look, stage, room, None)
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
            back: None,
            strip: false,
            facts: Vec::new(),
            under: 0.0,
            rest: vec![Size::STAGE.height],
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

/// A line under the word. Where there is no room for all, the `spare` ones are left out first, then the last.
pub(in crate::ui) struct Under<'a> {
    pub words: &'a str,
    pub ink: Color32,
    pub rows: usize,
    pub spare: bool,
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
        let safe = safe_area::safe_area(&ctx);
        let lowest = window.bottom() - safe.bottom - space::S;
        let rows = key_rows(ui, self.keys, window.width() - 2.0 * space::L);
        let gaps = rows.len().saturating_sub(1) as f32 * KEYS_BETWEEN;
        let high = rows.iter().map(|row| row.1).sum::<f32>() + gaps;
        let most = lowest - high - KEYS_GAP;
        let set = |line: &Under<'_>| {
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
            ctx.fonts_mut(|f| f.layout_job(job))
        };
        let mut lines: Vec<_> = self.lines.iter().map(|line| (line, set(line))).collect();
        let mut room = before.room;
        if window.height() < LOW {
            // The bar is gone: the stage goes up into its place as far as the lines need that.
            let placed = before.measure(ui, self.look, stage.clone(), room);
            let hidden = ui.new_child(UiBuilder::new().invisible());
            let (play, _) = placed.buttons(&Fit::default());
            let needed = lines.iter().filter(|(line, _)| !line.spare);
            let needed: f32 = needed.map(|(_, galley)| galley.size().y).sum();
            let end = placed.say_anyway(&hidden, play, self.word, WORD_ROWS) + LINES_GAP;
            let free = placed.words.top() - window.top() - safe.top - space::S;
            let up = (end + needed - most).ceil().clamp(0.0, free.max(0.0));
            room = room.translate(vec2(0.0, -up));
        }
        let placed = before.place(ui, self.look, stage, room, None);
        let (play, _) = placed.buttons(&Fit::default());
        // A strip has Play at its end, and the words in the middle under it.
        let middle = placed.actions.center().x;
        let size = Size {
            height: play.height(),
            ..Size::PLAY
        };
        let face = Face::new(Some(Icon::Play), "", Tone::Primary, size);
        still_button(ui, play, Id::unique("launch-play"), face);
        ui.multiply_opacity(come);
        ring(ui, play, self.ring);

        let under = Rect::from_center_size(pos2(middle, play.center().y), play.size());
        let mut y = placed.say_anyway(ui, under, self.word, WORD_ROWS) + LINES_GAP;
        while lines.iter().map(|(_, galley)| galley.size().y).sum::<f32>() > most - y {
            let spare = lines.iter().rposition(|(line, _)| line.spare);
            let Some(last) = spare.or(lines.len().checked_sub(1)) else {
                break;
            };
            lines.remove(last);
        }
        for (line, galley) in lines {
            let h = galley.size().y;
            ui.painter().galley(pos2(middle, y), galley, line.ink);
            y += h;
        }
        let foot = (window.top() + window.height() * KEYS_AT + KEYS_H / 2.0)
            .max(y + KEYS_GAP + high)
            .min(lowest);
        let mut pressed = None;
        let mut top = foot - high;
        for (row, high) in rows {
            pressed = key_line(ui, pos2(middle, top), high, row).or(pressed);
            top += high + KEYS_BETWEEN;
        }
        pressed
    }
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
        (0.0, done.map_or(RING_PART, |done| done.max(RING_LEAST)))
    };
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

/// A key's words in as many rows as `room` makes them take, what its cap takes before them, and how large it is.
fn key_size(ui: &Ui, key: &KeyHint<'_>, room: f32) -> (std::sync::Arc<egui::Galley>, f32, Vec2) {
    let cap = if key.pieces.is_empty() {
        0.0
    } else {
        glyphs::width(ui, key.pieces) + CAP_GAP
    };
    let sides = cap + 2.0 * KEYS_PAD;
    let mut job = egui::text::LayoutJob::simple(
        key.does.to_owned(),
        semibold(t::TYPE_SUB_SIZE),
        *ON_SURFACE,
        (room - sides).max(1.0),
    );
    job.halign = Align::Center;
    let does = ui.painter().layout_job(job);
    let size = vec2(
        sides + does.size().x,
        (does.size().y + 2.0 * KEYS_AIR).max(KEYS_H),
    );
    (does, cap, size)
}

/// The keys in one row, or one under the other where `room` is too narrow for that, each row with its height.
fn key_rows<'a, 'k>(ui: &Ui, keys: &'a [KeyHint<'k>], room: f32) -> Vec<(&'a [KeyHint<'k>], f32)> {
    let widths = keys
        .iter()
        .map(|key| key_size(ui, key, f32::INFINITY).2.x + KEYS_BETWEEN);
    if widths.sum::<f32>() - KEYS_BETWEEN <= room {
        return vec![(keys, KEYS_H)];
    }
    keys.chunks(1)
        .map(|row| (row, key_size(ui, &row[0], room).2.y))
        .collect()
}

/// The keys side by side, `high`, with the middle of their top `at`. Without a key to show, each is a button for a finger or a
/// mouse.
fn key_line(ui: &Ui, at: Pos2, high: f32, keys: &[KeyHint<'_>]) -> Option<Id> {
    let ink = *ON_SURFACE;
    let room = ui.ctx().content_rect().width() - 2.0 * space::L;
    let set: Vec<_> = keys
        .iter()
        .map(|key| (key, key_size(ui, key, room)))
        .collect();
    let all: f32 = set.iter().map(|(_, (.., size))| size.x).sum();
    let gaps = KEYS_BETWEEN * set.len().saturating_sub(1) as f32;
    let mut x = at.x - (all + gaps) / 2.0;
    let mut pressed = None;
    for (key, (does, cap, size)) in set {
        let rect = Rect::from_min_size(pos2(x, at.y), vec2(size.x, high));
        let response = ui.interact(rect, key.id, Sense::click());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, key.does));
        if key.pieces.is_empty() {
            ui.painter().rect_filled(rect, KEYS_H / 2.0, *SURFACE_HIGH);
        } else {
            glyphs::paint(ui, pos2(x + KEYS_PAD, rect.center().y), key.pieces);
        }
        let words = rect.center() + vec2(cap / 2.0, -does.size().y / 2.0);
        ui.painter().galley(words, does, ink);
        focus_ring(ui, rect, &response, (KEYS_H / 2.0) as u8);
        if response.clicked() {
            pressed = Some(key.id);
        }
        x = rect.right() + KEYS_BETWEEN;
    }
    pressed
}

/// Since when a start is on the screen.
#[derive(Clone, Copy)]
struct Since {
    start: Id,
    time: f64,
    drawn: u64,
}

/// Takes OK away while it may be a second press of Play, and as long as the press of Play itself is held. Whether the start is
/// new, and the focus goes to what ends it: a screen reader can move on from there.
pub(super) fn begin(ctx: &egui::Context, start: Id) -> bool {
    let (now, frame) = (ctx.input(|i| i.time), ctx.cumulative_frame_nr());
    let id = Id::unique("start-since");
    let before = ctx
        .data(|d| d.get_temp::<Since>(id))
        .filter(|since| since.start == start && since.drawn + 1 >= frame);
    let time = before.map_or(now, |since| since.time);
    ctx.data_mut(|d| {
        d.insert_temp(
            id,
            Since {
                start,
                time,
                drawn: frame,
            },
        )
    });
    let left = GRACE - (now - time);
    if left > 0.0 {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
    }
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            !matches!(
                e,
                egui::Event::Key {
                    key: Key::Enter | Key::Space,
                    pressed: true,
                    repeat,
                    ..
                } if *repeat || left > 0.0
            )
        });
    });
    before.is_none()
}
