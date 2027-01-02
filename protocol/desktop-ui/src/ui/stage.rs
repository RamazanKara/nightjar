//! The stage: a game's art from edge to edge, up behind the bar, with the words that name the game at its
//! start side and what can be done with it right under them. Home and a game's page stand under the same one.

use super::design_tokens as t;
use super::frame::{self, Form};
use super::glass;
use super::*;

mod art;
mod buttons;
mod foot;
mod movement;
mod plugins;
pub use art::release_art;
#[cfg(test)]
pub(super) use art::words_scrim;
use art::{Above, FOCUS_UPRIGHT, Fade, fill_uv};
pub(super) use art::{Picture, Sharp};
pub(super) use buttons::{Fit, Offer, Round, action_gap, icon_row};
pub(super) use movement::selected;
#[cfg(test)]
pub(super) use plugins::sharp_size;
pub(super) use plugins::{Ask, cells, docks, fronts, grid_cells, slims, strip};

/// Between a stage's buttons: the ring around one stays clear of the next.
pub(super) const ACTION_GAP: f32 = 12.0;
/// The widest the words get beside the art, and their share of the page: a narrow window gives them more.
const WORDS_MOST: f32 = 600.0;
const WORDS_SHARE: f32 = 0.4;
const WORDS_SHARE_NARROW: f32 = 0.62;
/// A low screen lets its title out a little further than the other words: it is one line there.
const TITLE_SHARE_LOW: f32 = 0.5;
/// And so does a line that may take several rows.
const NOTE_SHARE: f32 = 0.5;
/// How far an upright stage's actions stand under its art's end.
const UPRIGHT_FOOT: f32 = 74.0;
/// The widest an upright stage's cover gets at the end side, over the words, and the air around it.
const UPRIGHT_COVER: f32 = 148.0;
const UPRIGHT_AIR: f32 = 12.0;
/// The highest any cover is drawn: what covers are kept for.
pub(super) const COVER_MOST: f32 = crate::hosts::COVER_POINTS[1];
/// A launch's cover: its share of the window's height, and on an upright screen the most it gets.
const LAUNCH_COVER: f32 = 0.6;
const LAUNCH_COVER_UPRIGHT: f32 = 360.0;
/// Under the bar and over a page's cover.
const COVER_AIR: f32 = 8.0;

/// The least air between the bar and a wide stage's first line, whose own line height is air too. A handheld
/// gives the rest to its covers.
fn words_air(form: Form) -> f32 {
    if form == Form::Handheld { 1.0 } else { 4.0 }
}

/// One line of a stage's words.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    pub dot: Option<Color32>,
    pub words: String,
    pub ink: Color32,
    /// How many rows it may take: the state and the facts keep to one, what the player has to know is whole.
    pub rows: usize,
}

impl Line {
    pub(super) fn new(words: impl Into<String>, ink: Color32) -> Self {
        Self {
            dot: None,
            words: words.into(),
            ink,
            rows: 1,
        }
    }

    pub(super) fn dot(mut self, dot: Color32) -> Self {
        self.dot = Some(dot);
        self
    }

    pub(super) fn rows(mut self, rows: usize) -> Self {
        self.rows = rows;
        self
    }
}

/// What a stage shows.
#[derive(Clone)]
pub(super) struct Stage<'a> {
    /// Home's stage or one game's page: each fades for itself.
    pub id: Id,
    /// The game it is about.
    pub game: Id,
    pub picture: Picture,
    /// Over the title: where it runs, or where it is from and how long it was played.
    pub status: Option<Line>,
    pub title: &'a str,
    /// Under the title: its facts, then what the player has to know.
    pub lines: Vec<Line>,
    /// What a page keeps free over the words, under the bar: its way back.
    pub over: f32,
}

/// Where the sharp cover goes on a stage, by its foot in window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum CoverAt {
    /// On a page: at the end side beside the words, on an upright screen over them.
    Page(f32),
    /// On a launch, which has the window to itself: larger, on an upright screen in the middle of the room over
    /// the words.
    Launch(f32),
}

/// Where a stage put its parts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed {
    /// Everything it covers, from the window's top to where the page goes on.
    pub stage: Rect,
    /// The title as drawn.
    pub title: Rect,
    /// With the lines around it. In the title's place alone where no page asks for more.
    pub words: Rect,
    /// The room of the actions: from the start side to as far as they may go.
    pub actions: Rect,
    /// The sharp cover.
    pub cover: Option<Rect>,
    /// The words are over the art's foot and the primary action takes the width that is left.
    pub upright: bool,
    /// The actions stand over a picture: a neutral one needs the fill that shows on it by day. A phone's
    /// stand under it.
    pub over_art: bool,
    /// The width the buttons were fitted to. In a line they take less of it.
    pub offer: f32,
    /// Play takes what its row has left.
    pub wide: bool,
    /// Play is round, in the middle or at the end of a strip.
    pub round: Option<Round>,
    /// The row of games under a stage at the foot of its artwork, and where the choice of it stands.
    pub strip: Option<(nightjar_policy::plugin::Strip, Rect)>,
}

/// One size of a title: its font, line and track.
type Type = (f32, f32, f32);

const DISPLAY: Type = (
    t::TYPE_DISPLAY_SIZE,
    t::TYPE_DISPLAY_LINE,
    t::TYPE_DISPLAY_TRACK,
);
const DISPLAY_LOW: Type = (40.0, 44.0, t::TYPE_DISPLAY_TRACK);
const HERO: Type = (t::TYPE_HERO_SIZE, t::TYPE_HERO_LINE, t::TYPE_HERO_TRACK);
const LARGE: Type = (
    t::TYPE_LARGE_TITLE_SIZE,
    t::TYPE_LARGE_TITLE_LINE,
    t::TYPE_LARGE_TITLE_TRACK,
);

/// How a stage sets its title: the sizes it may take, largest first, how many rows it may run to before the
/// next one is taken, and how many rows the last may have before it is cut.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Title {
    sizes: &'static [Type],
    wraps: usize,
    rows: usize,
}

/// The sizes of a stage on one screen, in points from the window's top.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan {
    upright: bool,
    /// How far down the art goes, and where the actions end.
    art: f32,
    actions: f32,
    /// Where the page goes on.
    end: f32,
    title: Title,
    /// Over the title, the facts and the actions.
    gaps: (f32, f32, f32),
}

/// Where a desktop window's stage ends: low enough for the art, high enough that the first shelf stands whole
/// with its names under it and the heading of the next one shows that there is more.
pub(super) fn desktop_end(height: f32) -> f32 {
    (height * 0.525).clamp(384.0, 740.0)
}

/// Whether words fit beside the art: a phone and a tablet held upright have them over its foot.
pub(super) fn is_upright(ctx: &egui::Context) -> bool {
    let size = ctx.content_rect().size();
    match Form::of(ctx) {
        Form::Phone => true,
        Form::Desktop => size.x < size.y,
        Form::Handheld | Form::Tv => false,
    }
}

fn plan(ctx: &egui::Context) -> Plan {
    let height = ctx.content_rect().height();
    let safe = safe_area::safe_area(ctx).top;
    let form = Form::of(ctx);
    if is_upright(ctx) {
        let phone = Title {
            sizes: &[HERO],
            wraps: 3,
            rows: 3,
        };
        // The half of an iPhone Duo that stands up is the stage, down to the fold.
        if let Some(fold) = safe_area::duo_fold_across(ctx) {
            let top = ctx.content_rect().top();
            return Plan {
                upright: true,
                art: fold.top() - top,
                actions: fold.top() - top - 16.0,
                end: fold.bottom() - top,
                title: phone,
                gaps: (2.0, 4.0, 16.0),
            };
        }
        let art = (height * 0.45).clamp(300.0, 460.0) + (safe - 44.0).max(0.0);
        return Plan {
            upright: true,
            art,
            actions: art + UPRIGHT_FOOT,
            end: art + UPRIGHT_FOOT,
            title: if form == Form::Phone {
                phone
            } else {
                Title {
                    sizes: &[DISPLAY_LOW, HERO],
                    ..phone
                }
            },
            gaps: (2.0, 4.0, 16.0),
        };
    }
    let low = |sizes: &'static [Type]| Title {
        sizes,
        wraps: 1,
        rows: 2,
    };
    let (end, foot, title, gaps) = match form {
        Form::Desktop | Form::Phone => (
            desktop_end(height),
            24.0,
            Title {
                sizes: &[DISPLAY, HERO],
                wraps: 2,
                rows: 3,
            },
            (6.0, 8.0, 24.0),
        ),
        Form::Tv => (
            height * 0.511,
            12.0,
            low(&[DISPLAY, HERO, LARGE]),
            // The focus ring round the title stays clear of the lines over and under it.
            (8.0, 8.0, 16.0),
        ),
        Form::Handheld => (
            (height * 0.474).clamp(230.0, 420.0),
            12.0,
            low(&[DISPLAY_LOW, HERO, LARGE]),
            (2.0, 4.0, 16.0),
        ),
    };
    let end = end + safe;
    Plan {
        upright: false,
        art: end + 64.0,
        actions: end - foot,
        end,
        title,
        gaps,
    }
}

/// A title `width` wide. A long one gets smaller before it runs to many rows, and only then is cut; its rows
/// come out about as long as each other.
fn title_galley(ui: &Ui, title: &str, plan: Title, width: f32) -> std::sync::Arc<egui::Galley> {
    let job = |(size, line, track): Type, rows: usize, width: f32, anywhere: bool| {
        let format = egui::TextFormat {
            font_id: bold(size),
            color: *ON_SURFACE,
            extra_letter_spacing: track,
            line_height: Some(line),
            ..Default::default()
        };
        let mut job = egui::text::LayoutJob::single_section(title.to_owned(), format);
        job.wrap = egui::text::TextWrapping {
            max_width: width,
            max_rows: rows,
            break_anywhere: anywhere,
            overflow_character: Some('\u{2026}'),
        };
        job
    };
    let set = |size: Type, rows: usize, width: f32, anywhere: bool| {
        ui.painter().layout_job(job(size, rows, width, anywhere))
    };
    // egui lets a word that is wider than the row stand out of it.
    let overruns = |galley: &egui::Galley| galley.size().x > width + 0.5;
    for (n, &size) in plan.sizes.iter().enumerate() {
        let last = n + 1 == plan.sizes.len();
        let rows = if last { plan.rows } else { plan.wraps };
        let galley = set(size, rows, width, false);
        if overruns(&galley) {
            if last {
                return set(size, rows, width, true);
            }
            continue;
        }
        if galley.elided {
            if last {
                return cut_after_a_word(ui, job(size, rows, width, false));
            }
            continue;
        }
        let what = (title, size.0.to_bits());
        return balanced(ui, what, galley.rows.len(), width, |rows, width| {
            set(size, rows, width, false)
        });
    }
    set(HERO, plan.rows, width, true)
}

/// The widths [`balanced`] found last, each under what it was found for. A few: a stage's title and lines.
#[derive(Clone, Copy, Default)]
struct Widths {
    kept: [(u64, f32); 6],
    next: usize,
}

/// The words that `set` lays out in so many rows and so wide, at most `rows` and `width`, with their rows
/// about as long as each other: no last word stands on a row of its own. The width that takes is kept under
/// `what` they are, so words that stay lay out once a frame and not once for every width tried.
pub(super) fn balanced(
    ui: &Ui,
    what: impl std::hash::Hash,
    rows: usize,
    width: f32,
    set: impl Fn(usize, f32) -> std::sync::Arc<egui::Galley>,
) -> std::sync::Arc<egui::Galley> {
    let id = Id::unique("stage-balanced");
    let key = egui::util::hash((what, rows, width.to_bits(), ui.pixels_per_point().to_bits()));
    let known = ui
        .data(|d| d.get_temp::<Widths>(id))
        .and_then(|widths| widths.kept.into_iter().find(|kept| kept.0 == key));
    if let Some((_, known)) = known {
        let galley = set(rows, known);
        // A font that came in since can be wider.
        if galley.rows.len() < 2 || known == width || !galley.elided {
            return galley;
        }
    }
    let galley = set(rows, width);
    let rows = galley.rows.len();
    let (mut least, mut most) = (width / rows.max(1) as f32, width);
    if rows > 1 && !galley.elided {
        for _ in 0..6 {
            let middle = (least + most) / 2.0;
            let tried = set(rows, middle);
            if tried.elided || tried.size().x > middle + 0.5 || breaks_a_word(&tried) {
                least = middle;
            } else {
                most = middle;
            }
        }
    }
    ui.data_mut(|d| {
        let widths = d.get_temp_mut_or_default::<Widths>(id);
        let at = widths.kept.iter().position(|kept| kept.0 == key);
        let at = at.unwrap_or_else(|| {
            widths.next = (widths.next + 1) % widths.kept.len();
            widths.next
        });
        widths.kept[at] = (key, most);
    });
    if most < width {
        set(rows, most)
    } else {
        galley
    }
}

/// Whether a row ends inside a word, or starts with the space after one, which moves it in: egui does both in
/// a width that is a little too small for the first row's word. Between ideographs any row may end.
fn breaks_a_word(galley: &egui::Galley) -> bool {
    let letter = |glyph: &egui::epaint::text::Glyph| {
        glyph.chr.is_alphanumeric() && (glyph.chr as u32) < 0x1100
    };
    galley.rows.windows(2).any(|two| {
        two[1].glyphs.first().is_some_and(|first| {
            first.chr.is_whitespace() || letter(first) && two[0].glyphs.last().is_some_and(letter)
        })
    })
}

const DOT: f32 = 8.0;
const DOT_GAP: f32 = 8.0;

/// A line of a stage's words, `width` wide with its dot. One that takes several rows has them about as long as
/// each other.
pub(super) fn line_galley(ui: &Ui, line: &Line, width: f32) -> std::sync::Arc<egui::Galley> {
    line_galley_aligned(ui, line, width, Align::LEFT)
}

pub(super) fn line_galley_aligned(
    ui: &Ui,
    line: &Line,
    width: f32,
    halign: Align,
) -> std::sync::Arc<egui::Galley> {
    let indent = if line.dot.is_some() {
        DOT + DOT_GAP
    } else {
        0.0
    };
    let set = |rows: usize, width: f32| {
        let format = egui::TextFormat {
            font_id: regular(text::BODY),
            color: line.ink,
            line_height: Some(t::TYPE_BODY_LINE),
            ..Default::default()
        };
        let mut job = egui::text::LayoutJob::single_section(line.words.clone(), format);
        job.halign = halign;
        job.wrap = egui::text::TextWrapping {
            max_width: width,
            max_rows: rows,
            break_anywhere: line.rows == 1,
            overflow_character: Some('\u{2026}'),
        };
        ui.painter().layout_job(job)
    };
    let room = (width - indent).max(1.0);
    if line.rows == 1 {
        return set(1, room);
    }
    balanced(ui, &line.words, line.rows, room, set)
}

/// How wide a line that [`line_galley`] set is with its dot.
pub(super) fn line_width(line: &Line, galley: &egui::Galley) -> f32 {
    let indent = line.dot.map_or(0.0, |_| DOT + DOT_GAP);
    indent + galley.size().x
}

/// What a stage's words under `id`, set in `galley` at `y`, are painted with. They show while their letters stand
/// below `from`, see [`chrome::words_from`]. Over it they go: at rest none is cut in half or half faded there.
fn words_painter(ui: &Ui, id: Id, y: f32, from: f32, galley: &egui::Galley) -> egui::Painter {
    let shown = f32::from(y + galley.mesh_bounds.top() >= from);
    let mut painter = ui.painter().clone();
    painter.multiply_opacity(super::spring::glide(ui.ctx(), id.with("shown"), shown));
    painter
}

/// [`paint_line`] for words that nothing else on the page says: a screen reader finds them under `id`. They
/// show down to `from`.
fn say_line(
    ui: &Ui,
    id: Id,
    at: Pos2,
    from: f32,
    line: &Line,
    galley: std::sync::Arc<egui::Galley>,
) {
    let size = vec2(line_width(line, &galley), galley.size().y);
    ui.interact(Rect::from_min_size(at, size), id, Sense::hover())
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &line.words));
    paint_line(
        &words_painter(ui, id, at.y, from, &galley),
        at,
        line,
        galley,
    );
}

/// Paints what [`line_galley`] set, with its dot.
pub(super) fn paint_line(
    painter: &egui::Painter,
    at: Pos2,
    line: &Line,
    galley: std::sync::Arc<egui::Galley>,
) {
    let mut left = at.x;
    if let Some(dot) = line.dot {
        let center = pos2(left + DOT / 2.0, at.y + t::TYPE_BODY_LINE / 2.0);
        painter.circle_filled(center, DOT / 2.0, dot);
        left += DOT + DOT_GAP;
    }
    painter.galley(pos2(left, at.y), galley, line.ink);
}

/// The art of a stage without its words: `picture` of `game` over `rect`, faded from the last one shown under
/// `id`, the scrim that makes words readable on it, and the sharp cover, whose place it returns. A page's art
/// is darker under the bar; [`CoverAt::Launch`] has none and leaves its top as it is. The words of an upright
/// screen start [`UPRIGHT_AIR`] under the cover's foot, those of a wide one end at `words_end`.
pub(super) fn backdrop(
    ui: &Ui,
    id: Id,
    game: Id,
    picture: Picture,
    rect: Rect,
    cover: CoverAt,
    words_end: f32,
) -> Option<Rect> {
    let ctx = ui.ctx();
    let upright = is_upright(ctx);
    let fade = Fade::step(ctx, id, game, picture);
    let place = cover_place(ctx, rect, cover);
    let shown = movement::place(
        ctx,
        game,
        cover,
        movement::Bounds {
            cover: place,
            art: rect,
        },
    );
    let painted = !matches!((&fade.now, &fade.was), (Picture::Plain, None));
    if painted && ui.is_rect_visible(rect) {
        let safe = safe_area::safe_area(ctx).top;
        let (above, foot) = match cover {
            CoverAt::Launch(foot) => (Above::Nothing, foot),
            CoverAt::Page(foot) if Form::of(ctx) == Form::Phone => (Above::Buttons, foot),
            CoverAt::Page(foot) => (Above::Bar, foot),
        };
        fade.paint(ui, rect, upright, shown.art);
        if upright {
            art::paint_scrim_upright(ui, rect, safe, above, foot + UPRIGHT_AIR);
        } else {
            art::paint_scrim(ui, rect, safe, above, words_end);
        }
    }
    paint_covers(ui, &fade, shown.cover);
    fade.now.sharp().map(|_| place)
}

/// Where a cover stands on the art `rect`. A wide page has it from under the bar to the actions' foot. On an
/// upright one it takes the room the words leave, so a long title makes it smaller and never meets it.
fn cover_place(ctx: &egui::Context, rect: Rect, cover: CoverAt) -> Rect {
    let screen = ctx.content_rect();
    let end = screen.right() - frame::margins(ctx).1;
    let upright = is_upright(ctx);
    let sized = |height: f32| {
        let height = height.clamp(1.0, COVER_MOST);
        vec2((height * t::COVER_ASPECT).round(), height)
    };
    match cover {
        CoverAt::Page(foot) if upright => {
            let under = if Form::of(ctx) == Form::Phone {
                frame::bar_band(ctx).max
            } else {
                frame::bar_end(ctx)
            };
            let room = foot - (rect.top() + under + UPRIGHT_AIR);
            let size = sized(cover_height(UPRIGHT_COVER).min(room));
            Rect::from_min_size(pos2(end - size.x, foot - size.y), size)
        }
        CoverAt::Page(foot) => {
            // As high as on a stage whose words need no more than it has, and never up into the bar where
            // Home gave some of that to its shelf.
            let under = frame::bar_end(ctx) + COVER_AIR;
            let size = sized(plan(ctx).actions.min(foot - rect.top()) - under);
            Rect::from_min_size(pos2(end - size.x, foot - size.y), size)
        }
        CoverAt::Launch(foot) if upright => {
            let top = rect.top() + safe_area::safe_area(ctx).top.max(UPRIGHT_AIR) + UPRIGHT_AIR;
            let size = sized(LAUNCH_COVER_UPRIGHT.min(foot - top));
            Rect::from_center_size(pos2(screen.center().x, (top + foot) / 2.0), size)
        }
        CoverAt::Launch(foot) => {
            let size = sized((LAUNCH_COVER * screen.height()).round());
            Rect::from_min_size(pos2(end - size.x, foot - size.y), size)
        }
    }
}

/// A title set as every stage sets one on this screen, `width` wide.
pub(super) fn title(ui: &Ui, words: &str, width: f32) -> std::sync::Arc<egui::Galley> {
    title_galley(ui, words, plan(ui.ctx()).title, width)
}

/// The same in the smallest size a stage has, for a window without the height for more.
pub(super) fn small_title(ui: &Ui, words: &str, width: f32) -> std::sync::Arc<egui::Galley> {
    let small = Title {
        sizes: &[LARGE],
        wraps: 1,
        rows: 2,
    };
    title_galley(ui, words, small, width)
}

/// The lowest Home's stage gets on a low screen: the bar, the air under it, the words with their gaps, the
/// actions and the stage's foot. A short TV keeps one line for game information above a smaller title.
pub(super) fn low_height(ctx: &egui::Context) -> f32 {
    let form = Form::of(ctx);
    let words = if form == Form::Tv {
        t::TYPE_BODY_LINE + 8.0 + HERO.1
    } else {
        t::TYPE_BODY_LINE + 2.0 + DISPLAY_LOW.1 + 4.0 + t::TYPE_BODY_LINE
    };
    frame::bar_end(ctx) + words_air(form) + words + 16.0 + Size::STAGE.height + 12.0
}

impl Stage<'_> {
    /// Paints the stage at the top of a page that starts at the window's top, and leaves the page where it
    /// goes on. The caller puts the actions in their room.
    pub(super) fn show(self, ui: &mut Ui) -> Placed {
        self.show_above(ui, None)
    }

    /// Give up spare art above the actions when Home needs space for a shelf.
    pub(super) fn show_above(mut self, ui: &mut Ui, limit: Option<f32>) -> Placed {
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let page = ui.available_rect_before_wrap();
        let top = page.top();
        let form = Form::of(&ctx);
        let mut plan = plan(&ctx);
        let compact = form == Form::Tv
            && limit.is_some_and(|end| {
                end < low_height(&ctx) + DISPLAY.1 - HERO.1 + t::TYPE_BODY_LINE + plan.gaps.1
            });
        if compact {
            plan.title.sizes = &[HERO, LARGE];
            if let Some(status) = &mut self.status
                && self.lines.first().is_some_and(|line| line.rows == 1)
            {
                status.words.push_str(" · ");
                status.words.push_str(&self.lines.remove(0).words);
            }
        }
        let share = |share: f32| (page.width() * share).min(WORDS_MOST);
        let width = if plan.upright {
            share(1.0)
        } else if compact || frame::is_narrow(&ctx) {
            share(WORDS_SHARE_NARROW)
        } else {
            share(WORDS_SHARE)
        };
        let title_width = if form.is_low() {
            share(TITLE_SHARE_LOW)
        } else {
            width
        };
        // What the player has to know gets more room before it takes another row.
        let line_room = |line: &Line| {
            if line.rows > 1 {
                width.max(share(NOTE_SHARE))
            } else {
                width
            }
        };
        // Without art a stage is only as high as its words.
        let bare = matches!(self.picture, Picture::Plain);

        let status = self
            .status
            .as_ref()
            .map(|line| line_galley(ui, line, width));
        let title = title_galley(ui, self.title, plan.title, title_width);
        let lines: Vec<_> = self
            .lines
            .iter()
            .map(|line| line_galley(ui, line, line_room(line)))
            .collect();
        let (over_title, over_facts, over_actions) = plan.gaps;
        // The title keeps the air over it where no line stands there.
        let mut height = over_title + title.size().y + over_actions + Size::STAGE.height;
        if let Some(status) = &status {
            height += status.size().y;
        }
        for line in &lines {
            height += line.size().y + over_facts;
        }
        // Words that need more than the stage has make it taller, so they never reach the bar or the way back.
        let under = if form == Form::Phone {
            frame::bar_band(&ctx).max
        } else {
            frame::bar_end(&ctx)
        };
        let (air, foot) = match form {
            _ if !bare => (
                if plan.upright { 12.0 } else { words_air(form) },
                plan.end - plan.actions,
            ),
            Form::Desktop => (32.0, 32.0),
            Form::Phone => (24.0, 24.0),
            Form::Handheld | Form::Tv => (16.0, 24.0),
        };
        let least = under + self.over.max(air) + height;
        let end = limit.map_or(plan.end, |limit| limit.min(plan.end));
        let actions = if bare { least } else { (end - foot).max(least) };
        plan.art += actions - plan.actions;
        plan.actions = actions;
        plan.end = actions + foot;

        let mut y = top + plan.actions - height;
        let words_top = y;
        let art = Rect::from_min_max(
            pos2(screen.left(), top),
            pos2(screen.right(), top + plan.art),
        );
        let foot = if plan.upright {
            words_top - UPRIGHT_AIR
        } else {
            top + plan.actions
        };
        let at = CoverAt::Page(foot);
        let widest = self
            .lines
            .iter()
            .zip(&lines)
            .map(|(line, galley)| line_width(line, galley))
            .fold(title.size().x, f32::max);
        let words_end = page.left() + widest;
        let cover = super::transition::standing(ui, |ui| {
            backdrop(ui, self.id, self.game, self.picture, art, at, words_end)
        });

        let from = chrome::words_from(&ctx, screen.top() - top);
        if let (Some(line), Some(galley)) = (&self.status, status) {
            let h = galley.size().y;
            let id = self.id.with("status");
            say_line(ui, id, pos2(page.left(), y), from, line, galley);
            y += h;
        }
        y += over_title;
        let title_rect = Rect::from_min_size(pos2(page.left(), y), title.size());
        words_painter(ui, self.id.with("title"), y, from, &title).galley(
            title_rect.min,
            title,
            *ON_SURFACE,
        );
        y = title_rect.bottom();
        for (n, (line, galley)) in self.lines.iter().zip(lines).enumerate() {
            y += over_facts;
            let h = galley.size().y;
            let id = self.id.with(("line", n));
            say_line(ui, id, pos2(page.left(), y), from, line, galley);
            y += h;
        }
        let row = top + plan.actions - Size::STAGE.height;
        let end = match cover.filter(|_| !plan.upright) {
            Some(cover) => cover.left() - 24.0,
            None => page.right(),
        };
        let actions =
            Rect::from_min_max(pos2(page.left(), row), pos2(end, row + Size::STAGE.height));
        let stage = Rect::from_min_max(
            pos2(screen.left(), top),
            pos2(screen.right(), top + plan.end),
        );
        ui.advance_cursor_after_rect(Rect::from_min_max(
            page.min,
            pos2(page.right(), stage.bottom()),
        ));
        Placed {
            stage,
            title: title_rect,
            words: title_rect,
            actions,
            cover,
            upright: plan.upright,
            over_art: !bare && form != Form::Phone,
            offer: actions.width(),
            wide: form == Form::Phone,
            round: None,
            strip: None,
        }
    }
}

/// The sharp cover, fading from the one before it in the same place.
fn paint_covers(ui: &Ui, fade: &Fade, rect: Rect) {
    let paint = |sharp: &Sharp, alpha: f32| {
        if alpha <= 0.0 {
            return;
        }
        let mut shapes = Vec::new();
        let (r, art) = (
            crate::theme::plugin_metrics::cover(t::RADIUS_COVER),
            sharp.art.as_ref(),
        );
        let width = rect.width();
        cover_art(
            ui,
            &mut shapes,
            rect,
            width,
            r,
            sharp.id,
            &sharp.title,
            art,
            true,
        );
        let mut painter = ui.painter().clone();
        painter.multiply_opacity(alpha);
        painter.extend(shapes);
    };
    let now = fade.now.sharp();
    if let Some(was) = fade.was.as_ref().and_then(Picture::sharp) {
        let stays = if now.is_some() { 1.0 } else { fade.leaving() };
        paint(was, stays);
    }
    if let Some(now) = now {
        paint(now, fade.along);
    }
}

/// A play time in the words the launcher uses for one: "45 min", "2.5 h", "42 h".
pub(super) fn format_playtime(minutes: u64) -> Option<String> {
    if minutes == 0 {
        return None;
    }
    if minutes < 60 {
        return Some(trf("{} min", &[&minutes.to_string()]));
    }
    let hours = if minutes >= 600 || minutes.is_multiple_of(60) {
        ((minutes + 30) / 60).to_string()
    } else {
        let rounded = ((minutes as f64 / 60.0) * 10.0).round() / 10.0;
        if (rounded - rounded.round()).abs() < 0.05 {
            (rounded.round() as u64).to_string()
        } else {
            format!("{rounded:.1}")
        }
    };
    Some(trf("{} h", &[&hours]))
}

/// Whether `minutes` of play are worth a line, and that line: "24 h played".
pub(super) fn played_words(minutes: Option<u64>) -> Option<String> {
    minutes
        .and_then(format_playtime)
        .map(|time| trf("{} played", &[&time]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_playtime_covers_minutes_tenths_and_whole_hours() {
        assert_eq!(format_playtime(0), None);
        assert_eq!(format_playtime(45).as_deref(), Some("45 min"));
        assert_eq!(format_playtime(60).as_deref(), Some("1 h"));
        assert_eq!(format_playtime(90).as_deref(), Some("1.5 h"));
        assert_eq!(format_playtime(150).as_deref(), Some("2.5 h"));
        assert_eq!(format_playtime(600).as_deref(), Some("10 h"));
        assert_eq!(format_playtime(2520).as_deref(), Some("42 h"));
    }
}
