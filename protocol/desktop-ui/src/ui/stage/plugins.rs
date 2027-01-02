//! A look's stage. Where its parts go comes from `nightjar_policy::plugin::place`, the rules Android's looks follow too.
//! All words and buttons are measured before anything is painted: a longer language makes the picture smaller, never the
//! button.

use super::buttons::{Fit, Offer, Round};
use super::*;
use nightjar_policy::game_info::cache::Facts as Details;
use nightjar_policy::plugin::{
    At, Bar, Cells, Covers, Facts, Library, Look as Recipe, Names, Order, Page, Part,
    Picture as Format, Place, Room, Stage as Kind, Strip, cells as page_cells, place as places,
};
use std::sync::Arc;

/// What a look's stage is asked to show beside its own words.
pub(in crate::ui) struct Ask<'a> {
    pub recipe: Option<&'a Recipe>,
    /// Its own page, not Home.
    pub game: bool,
    /// The player's size for covers: the stage and the games under it use the same columns.
    pub cover: f32,
    /// It stands right over a phone's destinations, not under the bar.
    pub dock: bool,
    /// Where the way back on a game's page ends.
    pub back: Option<f32>,
    /// What words in the middle go under where they would run into it.
    pub clear: Option<Rect>,
    /// How much of a TV's hidden bar is there: it comes over the words of a stage in the middle.
    pub bar: f32,
    pub details: Option<&'a Details>,
    /// What the choice of the games takes beside Play, and what else the page shows between its stage and the first row.
    pub choice: f32,
    pub between: f32,
    /// The games are one row, which ends the page. Else a grid, a list or more rows go on below.
    pub one_row: bool,
    /// How the page's buttons would use the width they are offered.
    pub fit: &'a dyn Fn(&Ui, Offer) -> Fit,
    /// What the line of facts takes under the buttons of a game's page that opens on its stage alone, see [`fronts`], and the
    /// lines over and under the name that stand in for it where it has no room.
    pub facts: f32,
    pub usual: Option<&'a (Option<Line>, Option<Line>)>,
}

/// The least a word needs beside what stands next to it.
const COLUMN: f32 = 48.0;
/// How far the picture of a stage in the middle goes on under its end.
const ART_FOOT: f32 = 68.0;
/// The fill under a chip's words, and between two chips.
const CHIP_PAD: Vec2 = vec2(11.0, 6.0);
const CHIP_GAP: f32 = 8.0;

/// The page between its margins, its bar and what is always at its foot. The trial bar and a controller's hints that
/// come and go do not count: a page may not move for them.
fn room(ctx: &egui::Context, page: &Page, over: f32, cover: f32, game: bool, part: Part) -> Room {
    let screen = ctx.content_rect();
    let (left, right) = frame::margins(ctx);
    let fold = safe_area::duo_fold_across(ctx);
    let foot = screen.bottom() - frame::planned_foot(ctx);
    let tv = Form::of(ctx) == Form::Tv;
    // While a TV's bar is hidden, Home's stage in the middle has its place.
    let taken = if tv && !game && page.stage == Kind::Center && page.bar == Bar::Hidden {
        frame::bar_end(ctx) - frame::bar_band(ctx).min
    } else {
        0.0
    };
    let top = screen.top() + frame::bar_end(ctx) - taken + over;
    let (top, end) = match (fold, part) {
        (Some(fold), Part::Stage) => (top, fold.top()),
        (Some(fold), Part::Games) => (fold.bottom(), foot),
        _ => (top, foot),
    };
    let mut room = Room {
        width: (screen.width() - left - right).max(1.0),
        height: (end - top).max(1.0),
        text: 1.0,
        cover,
        gap: covers::cover_gap(Form::of(ctx)),
        aside: 0.0,
        hints: 0.0,
        over: taken,
        beside: true,
        touch: Form::of(ctx) == Form::Handheld
            && safe_area::is_touch_device(ctx)
            && safe_area::duo(ctx).is_none(),
        tv,
        game,
        part,
    };
    if room.slim(page) {
        // The line over the name may stand between the two ends of the bar.
        room.over = SLIM_RISE;
        room.height += SLIM_RISE;
    }
    room
}

/// How far the words of a phone held sideways stand up towards the bar, and how far down in their first line its words start: they
/// stay under what the bar has.
const SLIM_RISE: f32 = 14.0;
const SLIM_LOWER: f32 = 2.0;

/// Whether Home is a phone's that is held sideways: its stage in the middle stands over a whole row, and its bar has icons alone.
pub(in crate::ui) fn slims(ctx: &egui::Context, look: &Recipe) -> bool {
    let page = &look.parts.home;
    room(ctx, page, 0.0, 1.0, false, Part::Whole).slim(page)
}

/// Half open like a laptop the stage has the half that stands, and the games the one that lies.
fn parted(ctx: &egui::Context, half: Part) -> Part {
    if safe_area::duo_fold_across(ctx).is_some() {
        half
    } else {
        Part::Whole
    }
}

/// The one column grid of a look's pages, at the player's size for `cover`s.
pub(in crate::ui) fn cells(ctx: &egui::Context, look: &Recipe, cover: f32) -> Cells {
    let page = &look.parts.home;
    let room = room(ctx, page, 0.0, cover, false, parted(ctx, Part::Games));
    page_cells(page, look.spacing, &room)
}

/// The one row of games under Home's stage, where its artwork is the page (`art_is_page`).
pub(in crate::ui) fn strip(ctx: &egui::Context, look: &Recipe, cover: f32) -> Strip {
    let room = room(
        ctx,
        &look.parts.home,
        0.0,
        cover,
        false,
        parted(ctx, Part::Games),
    );
    nightjar_policy::plugin::strip(look.parts.home.covers, &room)
}

/// [`cells`] of its grids. Where the rows have wide cards, a grid has whole covers, in columns of their own.
pub(in crate::ui) fn grid_cells(ctx: &egui::Context, look: &Recipe, cover: f32) -> Cells {
    if look.parts.home.covers != Covers::Wide {
        return cells(ctx, look, cover);
    }
    let page = Page {
        library: Library::Grid,
        covers: Covers::Poster,
        names: Names::Under,
        ..look.parts.home.clone()
    };
    let room = Room {
        // The row under the stage is not one of these, so they need not be small enough for it.
        part: Part::Games,
        ..room(ctx, &page, 0.0, cover, false, parted(ctx, Part::Games))
    };
    page_cells(&page, look.spacing, &room)
}

/// Whether Home's stage stands over a phone's destinations.
pub(in crate::ui) fn docks(ctx: &egui::Context, look: &Recipe) -> bool {
    let page = &look.parts.home;
    let room = room(ctx, page, 0.0, 1.0, false, parted(ctx, Part::Stage));
    frame::has_bottom_bar(ctx) && places(page, look.spacing, &room).dock
}

/// Whether a game's page opens on its stage alone: where Home's is in the middle too, one that has its facts as tiles has them
/// in one line under its buttons, and the rest of the page a screen lower. Half open like a laptop, the page is on the half that
/// lies.
pub(in crate::ui) fn fronts(ctx: &egui::Context, look: &Recipe) -> bool {
    let page = &look.parts.game;
    look.parts.home.stage == Kind::Center
        && page.stage == Kind::Center
        && page.facts == Facts::Tiles
        && safe_area::duo_fold_across(ctx).is_none()
}

/// The words of a stage, laid out but not painted.
#[derive(Default)]
pub(super) struct Words {
    parts: Vec<(Rect, Said)>,
    pub(super) size: Vec2,
    /// In the middle of a page each row of a longer text is, too.
    rows_in_middle: bool,
}

pub(super) enum Said {
    Title(Arc<egui::Galley>),
    Line(Line, Arc<egui::Galley>),
    Chip(Arc<egui::Galley>),
    Text(Arc<egui::Galley>),
}

impl Said {
    fn size(&self) -> Vec2 {
        match self {
            Said::Title(galley) | Said::Text(galley) => galley.size(),
            Said::Line(line, galley) => vec2(line_width(line, galley), galley.size().y),
            Said::Chip(galley) => galley.size() + 2.0 * CHIP_PAD,
        }
    }
}

impl Words {
    /// `said` under what is there, `gap` down.
    pub(super) fn say(&mut self, gap: f32, said: Said) {
        let y = self.size.y + if self.parts.is_empty() { 0.0 } else { gap };
        self.put(pos2(0.0, y), said);
    }

    fn put(&mut self, at: Pos2, said: Said) {
        let rect = Rect::from_min_size(at, said.size());
        self.size = self.size.max(rect.max.to_vec2());
        self.parts.push((rect, said));
    }

    /// Moves what is there `by` down.
    fn lower(&mut self, by: f32) {
        for (rect, _) in &mut self.parts {
            *rect = rect.translate(vec2(0.0, by));
        }
        self.size.y += by;
    }

    /// How far down the words go, each line in the middle of `width` from `at` on, to have none in `taken`.
    fn under(&self, at: Pos2, width: f32, taken: Rect) -> f32 {
        let mut by = 0.0;
        loop {
            let hit = self.parts.iter().find_map(|(rect, _)| {
                let x = at.x + (width - rect.width()) * 0.5;
                let rect = Rect::from_min_size(pos2(x, at.y + rect.top() + by), rect.size());
                rect.intersects(taken).then_some(rect.top())
            });
            let Some(top) = hit else {
                return by;
            };
            by += (taken.bottom() - top).ceil().max(1.0);
        }
    }

    /// Each of `text`'s facts on a fill of its own, as many beside each other as `width` holds.
    fn chips(&mut self, ui: &Ui, text: &str, width: f32) {
        let mut at = pos2(0.0, self.size.y + 10.0);
        for fact in text.split(" \u{b7} ") {
            let room = (width - 2.0 * CHIP_PAD.x).max(1.0);
            let mut job = egui::text::LayoutJob::simple_singleline(
                fact.to_owned(),
                semibold(13.0),
                *ON_SURFACE_VARIANT,
            );
            job.wrap = egui::text::TextWrapping::truncate_at_width(room);
            let chip = Said::Chip(ui.painter().layout_job(job));
            let size = chip.size();
            if at.x > 0.0 && at.x + size.x > width + 0.5 {
                at = pos2(0.0, self.size.y + CHIP_GAP);
            }
            self.put(at, chip);
            at.x += size.x + CHIP_GAP;
        }
    }

    /// Paints everything from `at`, or each line in the middle of `width`. Returns where the title is.
    pub(super) fn paint(self, ui: &Ui, at: Pos2, width: f32, center: bool, corner: f32) -> Rect {
        let mut title = Rect::from_min_size(at, Vec2::ZERO);
        let middle = center && self.rows_in_middle;
        for (rect, said) in self.parts {
            let shift = if center {
                (width - rect.width()) * 0.5
            } else {
                0.0
            };
            let rect = rect.translate(at.to_vec2() + vec2(shift, 0.0));
            match said {
                Said::Title(galley) => {
                    let (at, galley) = in_rows(ui, rect, galley, middle);
                    ui.painter().galley(at, galley, *ON_SURFACE);
                    title = rect;
                }
                Said::Line(line, galley) if middle && line.dot.is_none() => {
                    let (at, galley) = in_rows(ui, rect, galley, middle);
                    ui.painter().galley(at, galley, line.ink);
                }
                Said::Line(line, galley) => paint_line(ui.painter(), rect.min, &line, galley),
                Said::Chip(galley) => {
                    let r = corner.min(rect.height() * 0.5);
                    ui.painter().rect_filled(rect, r, *SURFACE_HIGH);
                    let at = rect.min + CHIP_PAD;
                    ui.painter().galley(at, galley, *ON_SURFACE_VARIANT);
                }
                Said::Text(galley) => {
                    ui.painter().galley(rect.min, galley, *ON_SURFACE);
                }
            }
        }
        title
    }
}

/// `galley` and where it goes in `rect`, in whose `middle` each of its rows can be.
fn in_rows(
    ui: &Ui,
    rect: Rect,
    galley: Arc<egui::Galley>,
    middle: bool,
) -> (Pos2, Arc<egui::Galley>) {
    if galley.job.halign == Align::Center {
        return (rect.center_top(), galley);
    }
    if !middle || galley.rows.len() < 2 {
        return (rect.min, galley);
    }
    let mut job = (*galley.job).clone();
    job.halign = Align::Center;
    (rect.center_top(), ui.painter().layout_job(job))
}

/// `words` in the title's face: as large as leaves them two lines, else as small as the look allows, and then cut after
/// a word. A stage with room to spare has a third line for it.
pub(super) fn title(
    ui: &Ui,
    words: &str,
    sizes: [f32; 2],
    width: f32,
    rows: usize,
    ink: Color32,
) -> Arc<egui::Galley> {
    title_aligned(ui, words, sizes, width, rows, ink, Align::LEFT)
}

fn title_aligned(
    ui: &Ui,
    words: &str,
    [large, small]: [f32; 2],
    width: f32,
    rows: usize,
    ink: Color32,
    halign: Align,
) -> Arc<egui::Galley> {
    let job = |size: f32, rows: usize| {
        let font = crate::theme::plugin::game_title(size);
        let mut job = egui::text::LayoutJob::simple(words.to_owned(), font, ink, width);
        job.halign = halign;
        job.wrap.max_rows = rows;
        job.wrap.overflow_character = Some('\u{2026}');
        job
    };
    // egui lets a word that is wider than the row stand out of it.
    let fits = |galley: &egui::Galley| galley.size().x <= width + 0.5;
    for size in [large, (large + small) * 0.5, small] {
        let galley = ui.painter().layout_job(job(size, rows.min(2)));
        if !galley.elided && fits(&galley) {
            return galley;
        }
    }
    let galley = cut_after_a_word(ui, job(small, rows));
    if fits(&galley) {
        return galley;
    }
    let mut anywhere = job(small, rows);
    anywhere.wrap.break_anywhere = true;
    ui.painter().layout_job(anywhere)
}

/// How large wide art of `art` pixels stands behind a stage of `room` points: over all of it, unless that would enlarge it
/// until its pixels show. Then it is as wide as the page, at most twice its own size.
pub(in crate::ui) fn sharp_size(art: Vec2, room: Vec2, density: f32) -> Vec2 {
    let across = room.x * density / art.x;
    let fill = across.max(room.y * density / art.y);
    // No pixel of the art gets larger than a point: a phone's screen is so fine that nobody sees one there.
    let most = across.min(2.0).max(density).max(1.5);
    art * fill.min(most) / density
}

/// Art at the top of `rect`, `size` large in its middle: it fades into the ground at its foot, and at its sides where the
/// page goes on there.
pub(super) fn fading(art: &TextureHandle, size: Vec2, rect: Rect, strength: f32) -> egui::Shape {
    let at = Rect::from_min_size(pos2(rect.center().x - size.x * 0.5, rect.top()), size);
    let shown = at.intersect(rect);
    let sides = at.left() > rect.left() + 0.5;
    let steps = || (0..=6).map(|n| n as f32 / 6.0);
    let ease = |share: f32| share * share * (3.0 - 2.0 * share);
    let mut columns = vec![(0.0, 1.0), (1.0, 1.0)];
    if sides {
        let out = steps().map(|n| (n * 0.18, ease(n)));
        let back = steps().map(|n| (0.82 + n * 0.18, ease(1.0 - n)));
        columns = out.chain(back).collect();
    }
    let rows: Vec<_> = std::iter::once((0.0, 1.0))
        .chain(steps().map(|n| (0.5 + n * 0.5, ease(1.0 - n))))
        .collect();
    let mut mesh = egui::epaint::Mesh::with_texture(art.id());
    for &(down, solid) in &rows {
        for &(along, whole) in &columns {
            let pos = pos2(
                egui::lerp(shown.x_range(), along),
                egui::lerp(shown.y_range(), down),
            );
            let uv = ((pos - at.min) / at.size()).to_pos2();
            let alpha = (255.0 * solid * whole * strength).round() as u8;
            let color = Color32::from_white_alpha(alpha);
            mesh.vertices.push(egui::epaint::Vertex { pos, uv, color });
        }
    }
    let wide = columns.len() as u32;
    for row in 0..rows.len() as u32 - 1 {
        for column in 0..wide - 1 {
            let i = row * wide + column;
            mesh.add_triangle(i, i + 1, i + wide);
            mesh.add_triangle(i + 1, i + wide, i + wide + 1);
        }
    }
    egui::Shape::mesh(mesh)
}

/// Where a stage's parts stand on its page.
struct Parts {
    words: Words,
    words_at: Pos2,
    /// How wide the words may be, for the ones in the middle.
    width: f32,
    actions: Rect,
    offer: f32,
    round: Option<Round>,
    picture: Option<Rect>,
    bottom: f32,
}

/// What a stage's parts are measured with.
struct Setting<'a> {
    place: Place,
    page: &'a Page,
    ask: &'a Ask<'a>,
    /// What the words, the picture and Play may take of the first screen.
    screen: f32,
    /// [`fronts`], on a game's page.
    fronts: bool,
    /// The fold of a half open iPhone Duo that stands upright: nothing may lie on it.
    fold: Option<egui::Rangef>,
}

impl Stage<'_> {
    /// The stage of `ask`'s look at the top of its page, or Nightjar's own without one.
    pub(in crate::ui) fn on_page(self, ui: &mut Ui, limit: Option<f32>, ask: &Ask<'_>) -> Placed {
        let Some(recipe) = ask.recipe else {
            return self.show_above(ui, limit);
        };
        let page = if ask.game {
            &recipe.parts.game
        } else {
            &recipe.parts.home
        };
        if page.stage == Kind::Side {
            return self.show_above(ui, limit);
        }
        let ctx = ui.ctx().clone();
        let width = ui.available_width().max(1.0);
        let room = Room {
            width,
            aside: if ask.game {
                super::super::game::middle(&ctx, width)
            } else {
                0.0
            },
            ..room(
                &ctx,
                page,
                self.over,
                ask.cover,
                ask.game,
                parted(&ctx, Part::Stage),
            )
        };
        if page.stage == Kind::Foot {
            let room = Room {
                height: (room.height - ask.between).max(1.0),
                ..room
            };
            let mut page = page.clone();
            page.library = if ask.one_row {
                Library::Rows
            } else {
                Library::Grid
            };
            let place = places(&page, recipe.spacing, &room);
            return self.at_foot(ui, &place, &room, ask);
        }
        let upright = safe_area::duo(&ctx)
            .and_then(|duo| duo.fold)
            .filter(|fold| fold.width() <= fold.height());
        let place = places(page, recipe.spacing, &room);
        let setting = Setting {
            screen: room.height - place.top - place.foot - 2.0 * place.pad,
            fronts: ask.game && fronts(&ctx, recipe),
            place,
            page,
            ask,
            fold: upright.map(|fold| fold.x_range()),
        };
        self.arrange(ui, recipe, &room, &setting)
    }

    /// The words, `width` wide, and what they gave up. A description takes what they leave of `height`. They give up lines, one
    /// after the other, until they are at most `most` high: so Play stays on the first screen whatever a game is called.
    fn words(
        &self,
        ui: &Ui,
        setting: &Setting<'_>,
        width: f32,
        height: f32,
        most: f32,
    ) -> (Words, u8) {
        let turns = setting.place.order == Order::Center && !setting.ask.game;
        let mut given = 0;
        loop {
            let words = self.words_with(ui, setting, width, height, given);
            // Where the stage turns from game to game, a long name takes one line before it makes the stage higher.
            let room = if turns && given < 2 {
                height.min(most)
            } else {
                most
            };
            if given == 3 || words.size.y <= room {
                return (words, given);
            }
            given += 1;
        }
    }

    /// The words without what they gave up: 1 second lines, 2 the name's too, 3 the facts.
    fn words_with(
        &self,
        ui: &Ui,
        setting: &Setting<'_>,
        width: f32,
        height: f32,
        given: u8,
    ) -> Words {
        let (page, place) = (setting.page, &setting.place);
        let center = place.order == Order::Center;
        let middle = center
            && setting
                .ask
                .recipe
                .is_some_and(|recipe| recipe.parts.home.stage == Kind::Center);
        let line = page.stage == Kind::Line;
        let (ink, quiet) = if center {
            (Color32::WHITE, Color32::from_gray(230))
        } else {
            (*ON_SURFACE, *ON_SURFACE_VARIANT)
        };
        let set = |line: &Line, rows: usize, ink: Color32| {
            // A line may end after a dot, it does not start with one.
            let line = Line {
                words: line.words.replace(" \u{b7} ", "\u{a0}\u{b7} "),
                rows,
                ink,
                ..line.clone()
            };
            let halign = if middle && line.dot.is_none() {
                Align::Center
            } else {
                Align::LEFT
            };
            let galley = line_galley_aligned(ui, &line, width, halign);
            Said::Line(line, galley)
        };
        let rows = match given {
            0 | 1 if height > 200.0 => 3,
            0 | 1 => 2,
            _ => 1,
        };
        let sizes = if given > 1 {
            [place.title[1]; 2]
        } else {
            place.title
        };
        let title_align = if middle { Align::Center } else { Align::LEFT };
        let title = Said::Title(title_aligned(
            ui,
            self.title,
            sizes,
            width,
            rows,
            ink,
            title_align,
        ));
        let lines = if given > 0 { 1 } else { 2 };
        let status = self.status.as_ref().map(|line| set(line, lines, quiet));
        let gap = if center { 8.0 } else { 4.0 };
        let mut words = Words::default();
        if line {
            words.say(0.0, title);
            status.into_iter().for_each(|said| words.say(2.0, said));
        } else {
            if center && (!setting.ask.game || setting.fronts) && status.is_none() {
                // A game that was never played, without a store, leaves the line over its name empty, as the one under it below.
                // So does one that does not run on a page that opens on its stage alone: Play stays put when it starts or ends.
                words.size.y = set(&Line::new("A", quiet), 1, quiet).size().y + gap;
            }
            status.into_iter().for_each(|said| words.say(0.0, said));
            words.say(gap, title);
        }
        for l in &self.lines {
            if l.rows > 1 {
                words.say(gap, set(l, l.rows, l.ink));
            } else if given > 2 {
                continue;
            } else if page.facts == Facts::Chips && !center {
                words.chips(ui, &l.words, width);
            } else if page.facts != Facts::None && !(line && place.order == Order::Under) {
                words.say(gap, set(l, lines, quiet));
            }
        }
        if center
            && !setting.ask.game
            && self.lines.is_empty()
            && page.facts != Facts::None
            && given < 3
        {
            // A game without facts leaves a line empty, so what stands under the words keeps its place while the stage turns. It
            // is over them: the name stays close to Play.
            words.lower(gap + t::TYPE_BODY_LINE);
        }
        let summary = setting.ask.details.and_then(|d| d.summary.as_deref());
        if let Some(summary) = summary.filter(|_| page.about) {
            let low = Form::of(ui.ctx()).is_low();
            let font = regular(if low { 14.0 } else { 16.0 });
            let row = ui
                .painter()
                .layout_no_wrap("A".to_owned(), font.clone(), ink);
            let spare = height - words.size.y - 10.0;
            let rows = (spare / row.size().y.max(1.0)).floor().min(8.0);
            if rows >= 2.0 {
                let width = width.min(620.0);
                let mut job = egui::text::LayoutJob::simple(summary.to_owned(), font, ink, width);
                job.wrap.max_rows = rows as usize;
                job.wrap.overflow_character = Some('\u{2026}');
                words.say(10.0, Said::Text(cut_after_a_word(ui, job)));
            }
        }
        words
    }

    /// Words, a round Play and its word in the middle of what goes from `x` on, `inner` wide.
    fn center(&self, ui: &Ui, setting: &Setting<'_>, x: f32, inner: f32, top: f32) -> Parts {
        let p = &setting.place;
        let (x, inner) = match setting.fold {
            Some(fold) if x < fold.min && fold.max < x + inner => (fold.max, x + inner - fold.max),
            _ => (x, inner),
        };
        let offer = Offer {
            width: inner,
            wide: false,
            round: true,
        };
        let fit = (setting.ask.fit)(ui, offer);
        let mut round = Round::new(p.play, p.below, &fit.rest, inner);
        round.bare = p.slim;
        let height = round.height(setting.ask.game);
        let around = p.after + height;
        let free = p.most - p.top - p.foot - around;
        let words = if p.slim {
            self.slim_words(ui, p.title, inner, SLIM_LOWER)
        } else {
            self.words(ui, setting, inner, free, setting.screen - around)
                .0
        };
        let row = top + words.size.y + p.after;
        Parts {
            words,
            words_at: pos2(x, top),
            width: inner,
            actions: Rect::from_min_size(pos2(x, row), vec2(inner, height)),
            offer: inner,
            round: Some(round),
            picture: None,
            bottom: row + height,
        }
    }

    /// The name in one line, with one over it that is `lower` in its place. What went wrong may take two.
    fn slim_words(&self, ui: &Ui, sizes: [f32; 2], width: f32, lower: f32) -> Words {
        let mut words = Words::default();
        // What went wrong comes before what the game is doing.
        let wrong = self.lines.iter().find(|line| line.rows > 1);
        if let Some(line) = wrong.or(self.status.as_ref()).or(self.lines.first()) {
            let line = Line {
                rows: if wrong.is_some() { 2 } else { 1 },
                ink: wrong.map_or(Color32::from_gray(230), |line| line.ink),
                ..line.clone()
            };
            let galley = line_galley(ui, &line, width);
            let high = galley.size().y;
            words.put(pos2(0.0, lower), Said::Line(line, galley));
            words.size.y = high;
        } else {
            words.size.y = t::TYPE_BODY_LINE;
        }
        let title = title(ui, self.title, sizes, width, 1, Color32::WHITE);
        words.say(0.0, Said::Title(title));
        words
    }

    /// The name with one line over it, and the buttons at the end, in the middle of the strip's height.
    fn strip(&self, ui: &Ui, setting: &Setting<'_>, x: f32, inner: f32, top: f32) -> Parts {
        let p = &setting.place;
        let offer = Offer {
            width: inner,
            wide: false,
            round: true,
        };
        let fit = (setting.ask.fit)(ui, offer);
        let round = Round::last(p.play);
        let mut width = inner - round.strip(&fit.rest) - p.gap;
        if let Some(fold) = setting.fold.filter(|fold| x + COLUMN < fold.min) {
            width = width.min(fold.min - x);
        }
        let width = width.max(COLUMN);
        let words = self.slim_words(ui, p.title, width, 0.0);
        let height = (p.most - p.top - p.foot).max(words.size.y);
        Parts {
            words_at: pos2(x, top + ((height - words.size.y) * 0.5).round()),
            words,
            width,
            actions: Rect::from_min_size(pos2(x, top), vec2(inner, height)),
            offer: inner,
            round: Some(round),
            picture: None,
            bottom: top + height,
        }
    }

    /// A picture with words and buttons around it, in what goes from (`x`, `y`) on, `inner` wide.
    fn beside(&self, ui: &Ui, setting: &Setting<'_>, x: f32, inner: f32, y: f32) -> Parts {
        let (p, page) = (&setting.place, setting.page);
        let shown = !matches!(self.picture, Picture::Plain);
        let (above, under, row) = (
            p.order == Order::Above,
            p.order == Order::Under,
            p.order == Order::Line,
        );
        // Rounded down, as the covers and columns under it are: they begin in one line.
        let [mut pw, mut ph] = if shown {
            p.picture.map(f32::floor)
        } else {
            [0.0; 2]
        };
        let mut gap = if shown { p.gap } else { 0.0 };
        let mut fold = setting
            .fold
            .filter(|fold| x + COLUMN < fold.min && fold.max < x + inner);
        let mut inner = inner;
        if let Some(fold) = fold.take_if(|_| above || under || !shown && !row) {
            // Nothing stands beside the words that could have the other half: all of it keeps to this one.
            let half = fold.min - x;
            (pw, ph) = ((pw * half / inner).floor(), (ph * half / inner).floor());
            inner = half;
        }
        let start = page.at == At::Start || above || row;
        // The fold takes the place of the gap: the picture on one side of it, the words on the other. In a line it is between the
        // words and the buttons.
        if let Some(fold) = fold.filter(|_| !row) {
            let side = if start {
                fold.min - x
            } else {
                x + inner - fold.max
            };
            let fit = (side / pw).min(1.0);
            (pw, ph) = ((pw * fit).floor(), (ph * fit).floor());
            gap = if start {
                fold.max - x - pw
            } else {
                x + inner - pw - fold.min
            };
        }
        let highest = p.most - p.top - p.foot - 2.0 * p.pad;
        let mut w = if above { inner } else { inner - pw - gap }.max(COLUMN);
        let mut offer = Offer {
            width: if row {
                fold.map_or(w * 0.6, |fold| (w * 0.6).min(x + inner - fold.max))
            } else if above || under {
                inner
            } else {
                w
            },
            wide: p.wide_play && !row,
            round: false,
        };
        let mut size = (setting.ask.fit)(ui, offer).size();
        if row {
            w = (w - size.x - gap).max(COLUMN);
            if let Some(fold) = fold {
                w = w.min(fold.min - x - pw - gap);
            }
        }
        let least = if shown { p.least } else { 0.0 };
        let free = if above {
            highest - p.gap - p.after - size.y - least
        } else if under || row {
            ph
        } else {
            highest - p.after - size.y
        };
        let around = match p.order {
            Order::Line => 0.0,
            Order::Above => p.gap + p.after + size.y + least,
            _ => p.after + size.y,
        };
        let (mut words, given) = self.words(ui, setting, w, free.max(0.0), setting.screen - around);
        let all = words.size.y + p.after + size.y;
        if shown && fold.is_none() && p.order == Order::Beside && all > ph {
            // As high as the words and buttons next to it, unless they would need another line for that.
            let tall = all.min(p.grown[1]);
            let share = (tall - ph) / (p.grown[1] - ph).max(1.0);
            let grown = (pw + (p.grown[0] - pw) * share).floor();
            let narrower = w - (grown - pw);
            if tall > ph && narrower >= COLUMN {
                let less = Offer {
                    width: narrower,
                    ..offer
                };
                let buttons = (setting.ask.fit)(ui, less).size();
                let room = (highest - p.after - buttons.y).max(0.0);
                let beside = self.words_with(ui, setting, narrower, room, given);
                if beside.size.y + p.after + buttons.y <= all + 0.5 {
                    (pw, ph, w) = (grown, tall.round(), narrower);
                    (offer, size, words) = (less, buttons, beside);
                } else if page.picture == Format::Wide {
                    // Then it is only a little higher than its art.
                    ph = tall.min(ph * 1.2).round();
                }
            }
        }
        let wh = words.size.y;
        if above && shown {
            // The words keep what they need, the picture takes the rest.
            let fit = (highest - p.gap - wh - p.after - size.y)
                .min(ph)
                .max(p.least);
            if page.picture != Format::Wide {
                pw = (pw * fit / ph).round();
            }
            ph = fit.round();
        }
        let at = pos2(if start { x } else { x + inner - pw }, y);
        let words_x = if above || !start { x } else { x + pw + gap };
        let (at, words_y, actions, bottom) = if above {
            let words_y = y + if shown { ph + p.gap } else { 0.0 };
            let row = words_y + wh + p.after;
            (at, words_y, pos2(x, row), row + size.y)
        } else if under {
            let h = ph.max(wh);
            let row = y + h + p.after;
            let at = at + vec2(0.0, ((h - ph) * 0.5).round());
            (at, y + ((h - wh) * 0.5).round(), pos2(x, row), row + size.y)
        } else if row {
            let h = ph.max(wh).max(size.y);
            let at = at + vec2(0.0, ((h - ph) * 0.5).round());
            let row = pos2(x + inner - size.x, y + ((h - size.y) * 0.5).round());
            (at, y + ((h - wh) * 0.5).round(), row, y + h)
        } else {
            let all = wh + p.after + size.y;
            let h = ph.max(all);
            let at = at + vec2(0.0, ((h - ph) * 0.5).round());
            let words_y = y + ((h - all) * 0.5).round();
            (at, words_y, pos2(words_x, words_y + wh + p.after), y + h)
        };
        let width = if row { size.x } else { offer.width };
        Parts {
            words,
            words_at: pos2(words_x, words_y),
            width: w,
            actions: Rect::from_min_size(actions, vec2(width, size.y)),
            offer: offer.width,
            round: None,
            picture: shown.then(|| Rect::from_min_size(at, vec2(pw, ph))),
            bottom,
        }
    }

    fn arrange(
        mut self,
        ui: &mut Ui,
        recipe: &Recipe,
        room: &Room,
        setting: &Setting<'_>,
    ) -> Placed {
        let (p, page, dock) = (&setting.place, setting.page, setting.ask.dock);
        let ctx = ui.ctx().clone();
        let screen = ctx.content_rect();
        let body = ui.available_rect_before_wrap();
        let alone = room.part == Part::Stage;
        let center = p.order == Order::Center;
        let strip = p.order == Order::Strip;
        let over_art = center || strip;
        let bar = body.top()
            + if dock {
                0.0
            } else {
                frame::bar_end(&ctx) - room.over + self.over
            };
        let top = bar + p.top;
        let inner = (body.width() - 2.0 * p.pad).max(1.0);
        let left = body.left() + p.pad;
        let slot = ui.painter().add(egui::Shape::Noop);
        let fronts = setting.fronts;
        // The line of facts leaves the words and Play as they are. On a low page they make room for it where the words can stand
        // beside the way back, not under it.
        let lifted = |parts: &Parts| {
            let over = parts.bottom + setting.ask.facts + p.foot - bar - room.height;
            let over = over.max(0.0);
            let beside = setting
                .ask
                .back
                .is_some_and(|back| parts.words.size.x * 0.5 + p.gap <= body.center().x - back);
            (over == 0.0 || over <= self.over && beside).then_some(over)
        };
        let parts = if center {
            let parts = self.center(ui, setting, left, inner, top);
            match setting
                .ask
                .usual
                .filter(|_| fronts && lifted(&parts).is_none())
            {
                Some((status, line)) => {
                    self.status.clone_from(status);
                    self.lines.splice(0..0, line.clone());
                    self.center(ui, setting, left, inner, top)
                }
                None => parts,
            }
        } else if strip {
            self.strip(ui, setting, left, inner, top)
        } else {
            self.beside(ui, setting, left, inner, top + p.pad)
        };
        let mut bottom = parts.bottom + if over_art { 0.0 } else { p.pad };
        let mut up = 0.0;
        if fronts && let Some(over) = lifted(&parts) {
            (bottom, up) = (bottom + setting.ask.facts - over, over);
        }
        let mut end = bottom + p.foot;
        if center {
            end = end.max(bar + p.fill);
        }
        if alone || fronts {
            end = end.max(bar + room.height);
        }
        // A stage with room to spare stands in the middle of it, on a narrow page a little lower: nearer to the thumb. Home's
        // big Play stands right over its games.
        let spare = (end - p.foot - bottom).max(0.0);
        let share = match () {
            () if center && !setting.ask.game && !alone => 1.0,
            () if center && room.width < 560.0 => 0.6,
            () if center || alone => 0.5,
            () => 0.0,
        };
        let mut down = vec2(0.0, (spare * share - up).round());
        if let Some(taken) = setting.ask.clear.filter(|_| center) {
            down.y += parts.words.under(parts.words_at + down, parts.width, taken);
            end = end.max(bottom + down.y + p.foot);
        }
        if let Some(fold) = safe_area::duo_fold_across(&ctx).filter(|_| alone) {
            end = end.max(body.top() + fold.bottom() - screen.top());
        }
        if fronts {
            end = end.max(body.top() + screen.height());
        }

        let mut background = Vec::new();
        let edge = recipe.parts.shape;
        if !over_art && (page.panel || page.stage == Kind::Line) {
            let card = body.with_min_y(top).with_max_y(bottom).translate(down);
            let radius = f32::from(edge.surface);
            glass::solid(&mut background, &ctx, card, radius, *SURFACE);
            if edge.line > 0 {
                let line = f32::from(edge.line);
                let ink = *OUTLINE_VARIANT;
                glass::rim(&mut background, &ctx, card, radius, line, &|_| ink);
            }
        }
        let cover = if over_art {
            let foot = end + if alone || fronts { 0.0 } else { ART_FOOT };
            self.behind(
                ui,
                &mut background,
                screen.with_min_y(body.top()).with_max_y(foot),
                (!setting.ask.game).then_some(end),
                strip,
            );
            None
        } else {
            parts.picture.map(|rect| {
                let rect = rect.translate(down);
                self.framed(ui, &mut background, rect, page, f32::from(edge.cover))
            })
        };
        ui.painter().set(slot, egui::Shape::Vec(background));
        let corner = f32::from(edge.control);
        let words = Words {
            rows_in_middle: recipe.parts.home.stage == Kind::Center,
            ..parts.words
        };
        let size = vec2(words.size.x.min(parts.width), words.size.y);
        let mut said = Rect::from_min_size(parts.words_at + down, size);
        if center {
            said.set_center(pos2(parts.words_at.x + parts.width * 0.5, said.center().y));
        }
        let title = ui
            .scope(|ui| {
                ui.multiply_opacity(1.0 - setting.ask.bar);
                words.paint(ui, parts.words_at + down, parts.width, center, corner)
            })
            .inner;
        ui.advance_cursor_after_rect(body.with_max_y(end));
        Placed {
            stage: Rect::from_x_y_ranges(screen.x_range(), body.top()..=end),
            title,
            words: said,
            actions: parts.actions.translate(down),
            cover,
            upright: false,
            over_art,
            offer: parts.offer,
            wide: p.wide_play,
            round: parts.round,
            strip: None,
        }
    }

    /// The picture in its place, on High Score with a coloured edge that stays inside the page's margin too.
    fn framed(
        &self,
        ui: &Ui,
        shapes: &mut Vec<egui::Shape>,
        rect: Rect,
        page: &Page,
        corner: f32,
    ) -> Rect {
        let edge = match page.picture {
            Format::Wide if page.stage != Kind::Line => {
                if rect.width() < 300.0 {
                    4.0
                } else {
                    6.0
                }
            }
            _ => 0.0,
        };
        let rect = Rect::from_min_size(rect.min, rect.size() - Vec2::splat(edge));
        let r = corner.min(rect.width() * 0.5);
        if edge > 0.0 {
            glass::solid(
                shapes,
                ui.ctx(),
                rect.translate(Vec2::splat(edge)),
                r,
                *MOON,
            );
        }
        // Smaller than this a tile cannot hold a name, and the title stands beside it.
        self.art(ui, shapes, rect, r, rect.width() >= 96.0);
        rect
    }

    /// The picture over the whole width behind a stage's words, dark enough to read them and gone where the page goes on. That
    /// of Home, whose stage ends at `home`, is bright over the words. A `strip` has no room for that: it is dark all over.
    fn behind(
        &self,
        ui: &Ui,
        shapes: &mut Vec<egui::Shape>,
        rect: Rect,
        home: Option<f32>,
        strip: bool,
    ) {
        let ctx = ui.ctx();
        let ground = |shapes: &mut Vec<egui::Shape>, soft: &Option<TextureHandle>| {
            glass::solid(shapes, ctx, rect, 0.0, shade::COVER_PLACEHOLDER.get());
            if let Some(soft) = soft {
                let uv = cover_uv(soft.size_vec2(), rect.size());
                glass::image(shapes, ctx, rect, 0.0, soft.id(), uv, Color32::WHITE);
            }
        };
        match &self.picture {
            // A cover is no picture for a whole width: its colours are.
            Picture::Cover { soft, .. } => ground(shapes, soft),
            Picture::Wide { art, soft } => {
                let size = sharp_size(art.size_vec2(), rect.size(), ctx.pixels_per_point());
                if size.y >= rect.height() - 0.5 {
                    if home.is_some() && rect.height() > rect.width() {
                        let uv = fill_uv(art.size_vec2(), rect.size(), FOCUS_UPRIGHT);
                        glass::image(shapes, ctx, rect, 0.0, art.id(), uv, Color32::WHITE);
                    } else {
                        self.art(ui, shapes, rect, 0.0, false);
                    }
                } else {
                    ground(shapes, soft);
                    // A shop's small banner stays a colour, too.
                    if size.x >= rect.width() * 0.6 {
                        shapes.push(fading(art, size, rect, 1.0));
                    }
                }
            }
            _ => self.art(ui, shapes, rect, 0.0, false),
        }
        let stops = match home.filter(|_| look() != Look::HighContrast) {
            _ if strip => vec![(0.0, 190), (0.5, 210), (1.0, 255)],
            Some(end) => {
                let stage = (end - rect.top()) / rect.height().max(1.0);
                // Over a narrow page's words is art alone.
                let least = if rect.height() > rect.width() { 13 } else { 64 };
                vec![
                    (0.0, 220),
                    (0.13 * stage, 142),
                    (0.26 * stage, least),
                    (0.36 * stage, least),
                    (0.7 * stage, 221),
                    (stage, 250),
                    (1.0, 255),
                ]
            }
            None => vec![(0.0, 170), (0.22, 102), (0.58, 173), (1.0, 255)],
        };
        let mut mesh = egui::epaint::Mesh::default();
        for &(share, dark) in &stops {
            let color = if share == 1.0 {
                *NIGHT
            } else {
                Color32::from_black_alpha(dark)
            };
            for x in [rect.left(), rect.right()] {
                mesh.colored_vertex(pos2(x, rect.top() + rect.height() * share), color);
            }
        }
        for i in (0..2 * (stops.len() as u32 - 1)).step_by(2) {
            mesh.add_triangle(i, i + 1, i + 2);
            mesh.add_triangle(i + 1, i + 2, i + 3);
        }
        shapes.push(egui::Shape::mesh(mesh));
    }

    fn art(&self, ui: &Ui, shapes: &mut Vec<egui::Shape>, rect: Rect, r: f32, named: bool) {
        match &self.picture {
            Picture::Wide { art, .. } => glass::image(
                shapes,
                ui.ctx(),
                rect,
                r,
                art.id(),
                cover_uv(art.size_vec2(), rect.size()),
                Color32::WHITE,
            ),
            Picture::Cover { sharp, .. } | Picture::Tile { sharp, .. } => cover_art(
                ui,
                shapes,
                rect,
                rect.width(),
                r,
                sharp.id,
                self.title,
                sharp.art.as_ref(),
                named,
            ),
            Picture::Plain => {}
        }
    }
}
