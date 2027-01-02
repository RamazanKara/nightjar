//! Game covers: the art, the tile of an app without any, the placeholder while art is on its way, and
//! a cover in a shelf or grid with its name under it.

use super::design_tokens as t;
use super::frame::Form;
use super::*;
use egui::Shape;
use nightjar_policy::plugin::{Names, name_lines};
use std::borrow::Cow;

/// The gap between covers in a row, and between the rows of a grid.
pub(super) const POSTER_GAP: f32 = 16.0;
const GRID_ROW_GAP: f32 = 24.0;
/// Room above and below a cover for the ring of the focus and a gap: a grid at the top of a scroll
/// area leaves this much above itself, so the ring is not cut.
pub(super) const LIFT: f32 = 16.0;
/// Between a cover and its name, and the height of each line under the cover.
const CAPTION_GAP: f32 = 8.0;
const CAPTION_LINE: f32 = t::TYPE_SUB_LINE;
/// The dot of a running game, and the room between it and its word.
const DOT: f32 = 7.0;
const DOT_GAP: f32 = 6.0;
/// The ground of a favourite's star, and how far it is from the picture's corner.
const STAR_SIZE: f32 = 24.0;
const STAR_INSET: f32 = 7.0;

/// A cover's height at `width`: 2:3, the same whatever it shows, so nothing moves as art arrives.
pub(super) fn cover_height(width: f32) -> f32 {
    use nightjar_policy::plugin::Covers;
    match crate::theme::plugin::active().map(|p| p.covers) {
        Some(Covers::Wide) => (width * 9. / 16.).floor().max(64.),
        Some(Covers::Square) => width,
        _ => (width / t::COVER_ASPECT).floor(),
    }
}

/// Whether a look's cards are wide: they show a game's wide art, where it has some.
pub(super) fn wide_cards() -> bool {
    use nightjar_policy::plugin::Covers;
    crate::theme::plugin::active().is_some_and(|p| p.covers == Covers::Wide)
}

/// Between two covers beside each other. A look has one distance for its shelves and its grids.
pub(super) fn cover_gap(form: Form) -> f32 {
    match crate::theme::plugin::active() {
        Some(look) => (POSTER_GAP * look.spacing).round(),
        None if form == Form::Phone => 12.0,
        None => POSTER_GAP,
    }
}

/// How covers stand in a grid: as many side by side as fit at their least width, from one edge of the page
/// to the other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CoverGrid {
    pub columns: usize,
    /// How wide each cover is.
    pub width: f32,
    /// Between the covers of a row.
    pub gap: f32,
    pub row_gap: f32,
}

impl CoverGrid {
    /// The grid of the page `ui` stands on, with covers at least `least` wide.
    pub(super) fn on(ui: &Ui, least: f32) -> Self {
        Self::of(Form::of(ui.ctx()), ui.available_width(), least)
    }

    pub(super) fn of(form: Form, room: f32, least: f32) -> Self {
        let gap = cover_gap(form);
        let row_gap = match form {
            Form::Phone | Form::Tv => POSTER_GAP,
            Form::Handheld | Form::Desktop => GRID_ROW_GAP,
        };
        let columns = ((room + gap) / (least + gap)).floor().max(1.0);
        let width = ((room - gap * (columns - 1.0)) / columns).floor().max(1.0);
        // What the rounding leaves goes between them: the last cover ends where the page does.
        let gap = if columns > 1.0 {
            (room - width * columns) / (columns - 1.0)
        } else {
            gap
        };
        Self {
            columns: columns as usize,
            width,
            gap,
            row_gap,
        }
    }

    /// How many rows `count` covers take.
    pub(super) fn rows(self, count: usize) -> usize {
        count.div_ceil(self.columns)
    }

    /// Which of `count` covers stand in `row`.
    pub(super) fn row(self, row: usize, count: usize) -> std::ops::Range<usize> {
        let start = row * self.columns;
        start.min(count)..(start + self.columns).min(count)
    }
}

/// The part of art of size `art` that fills a box of size `box_size` without stretching it: the
/// middle of it, cut at the sides or at top and bottom (CSS's `object-fit: cover`).
pub(super) fn cover_uv(art: Vec2, box_size: Vec2) -> Rect {
    if art.x <= 0.0 || art.y <= 0.0 || box_size.x <= 0.0 || box_size.y <= 0.0 {
        return Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    }
    let (art_aspect, box_aspect) = (art.x / art.y, box_size.x / box_size.y);
    if art_aspect > box_aspect {
        let w = box_aspect / art_aspect;
        Rect::from_min_max(
            Pos2::new((1.0 - w) / 2.0, 0.0),
            Pos2::new((1.0 + w) / 2.0, 1.0),
        )
    } else {
        let h = art_aspect / box_aspect;
        Rect::from_min_max(
            Pos2::new(0.0, (1.0 - h) / 2.0),
            Pos2::new(1.0, (1.0 + h) / 2.0),
        )
    }
}

/// Where a tall cover stands whole in a look's square or wide `frame`, over a soft copy of itself. Games print their
/// names at a cover's top or foot, and a cut would go through them. None where it is cropped by a few points at most.
pub(super) fn whole_in(art: Vec2, frame: Rect) -> Option<Rect> {
    let tall = art.y * frame.width() > 1.15 * art.x * frame.height();
    (tall && art.x > 0.0 && crate::theme::plugin::active().is_some()).then(|| {
        let width = (frame.height() * art.x / art.y).round();
        Rect::from_center_size(frame.center(), vec2(width, frame.height()))
    })
}

/// The whole cover in `rect`, its two sides fading into what is behind it. It stays inside the round corners of `frame`.
pub(super) fn soft_sides(
    texture: egui::TextureId,
    rect: Rect,
    frame: Rect,
    r: f32,
    tint: Color32,
) -> egui::epaint::Mesh {
    const FADE: f32 = 0.07;
    // Steps along a corner's arc.
    const STEPS: usize = 8;
    let mut mesh = egui::epaint::Mesh::with_texture(texture);
    let r = r.min(frame.width() * 0.5).min(frame.height() * 0.5);
    let arc = (0..=STEPS)
        .map(|n| (frame.left() + r * n as f32 / STEPS as f32 - rect.left()) / rect.width());
    let mut left: Vec<f32> = arc
        .filter(|x| *x > 0.0 && *x < 0.5)
        .chain([0.0, FADE])
        .collect();
    left.sort_by(f32::total_cmp);
    let right: Vec<f32> = left.iter().rev().map(|x| 1.0 - x).collect();
    for x in left.into_iter().chain(right) {
        let at = rect.left() + rect.width() * x;
        let into = (r - (at - frame.left()).min(frame.right() - at)).clamp(0.0, r);
        let cut = (r - (r * r - into * into).sqrt()) / rect.height();
        let ink = tint.gamma_multiply((x.min(1.0 - x) / FADE).min(1.0));
        for y in [cut, 1.0 - cut] {
            mesh.vertices.push(egui::epaint::Vertex {
                pos: rect.min + rect.size() * vec2(x, y),
                uv: pos2(x, y),
                color: ink,
            });
        }
    }
    for i in (0..mesh.vertices.len() as u32 - 2).step_by(2) {
        mesh.add_triangle(i, i + 1, i + 2);
        mesh.add_triangle(i + 1, i + 2, i + 3);
    }
    mesh
}

/// The two ends of the tile's gradient for one of its hues.
pub(super) fn tile_colors(hue: usize) -> (Color32, Color32) {
    const HUES: [(Color32, Color32); nightjar_policy::tile::TILE_HUES as usize] = [
        (t::TILE_PAIR0_TOP, t::TILE_PAIR0_BOTTOM),
        (t::TILE_PAIR1_TOP, t::TILE_PAIR1_BOTTOM),
        (t::TILE_PAIR2_TOP, t::TILE_PAIR2_BOTTOM),
        (t::TILE_PAIR3_TOP, t::TILE_PAIR3_BOTTOM),
        (t::TILE_PAIR4_TOP, t::TILE_PAIR4_BOTTOM),
        (t::TILE_PAIR5_TOP, t::TILE_PAIR5_BOTTOM),
        (t::TILE_PAIR6_TOP, t::TILE_PAIR6_BOTTOM),
        (t::TILE_PAIR7_TOP, t::TILE_PAIR7_BOTTOM),
    ];
    HUES[hue % HUES.len()]
}

/// The two ends of the gradient on the tile of `title`, for a picture of it outside the app.
pub fn tile_ends(title: &str) -> (Color32, Color32) {
    use nightjar_policy::tile::{tile_pair, title_hash};
    tile_colors(tile_pair(title_hash(title)))
}

/// Whether an app is no game but the PC's desktop or a launcher.
pub fn is_no_game(title: &str) -> bool {
    tile_icon(title).is_some()
}

/// What stands on the tile of an app that is no game, over its name.
fn tile_icon(title: &str) -> Option<Icon> {
    let title = title.trim().to_lowercase();
    match title.as_str() {
        "desktop" => Some(Icon::Monitor),
        "big picture" | "steam big picture" => Some(Icon::Gamepad),
        "playnite (fullscreen)" | "playnite fullscreen" | "playnite big picture" => {
            Some(Icon::Grid)
        }
        _ => None,
    }
}

/// An app without a cover: a stone in its own hue with four flat faces, the same on every client, and
/// its name at the bottom start when `named`. `text_w` is the width the name is set for, so a tile
/// that is held or springs does not set its words again every frame.
fn tile_shapes(
    ui: &Ui,
    out: &mut Vec<Shape>,
    rect: Rect,
    text_w: f32,
    r: f32,
    title: &str,
    named: bool,
) {
    use nightjar_policy::tile::{tile_facets, tile_pair, title_hash};
    let ctx = ui.ctx();
    let hash = title_hash(title);
    let (top, bottom) = tile_colors(tile_pair(hash));
    let fill = glass::gradient(rect, 145.0, &[(0.0, top), (1.0, bottom)]);
    glass::shaded(out, ctx, rect, r, &[], &fill);
    for facet in tile_facets(hash) {
        let corners = facet
            .corners
            .map(|[x, y]| rect.min + vec2(x * rect.width(), y * rect.height()));
        let light = if facet.light > 0.0 {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        glass::facet(
            out,
            ctx,
            rect,
            r,
            &corners,
            light.gamma_multiply(facet.light.abs()),
        );
    }
    if let Some(icon) = tile_icon(title) {
        let side = rect.width().min(rect.height()) * if named { 0.46 } else { 0.5 };
        let y = if named {
            rect.top() + rect.height() * 0.22 + side / 2.0
        } else {
            rect.center().y
        };
        let at = Rect::from_center_size(pos2(rect.center().x, y), Vec2::splat(side));
        out.extend(icons::shapes_at(icon, at, Color32::WHITE, 1.2));
    }
    if !named {
        return;
    }
    let inset = text_w * t::TILE_INSET_SCALE;
    let galley = tile_name(ui, title, text_w, text_w - 2.0 * inset);
    // The name stands in the tile's own middle column when the tile is held smaller.
    let shift = (rect.width() - text_w) / 2.0;
    let at = pos2(
        rect.left() + inset + shift,
        rect.bottom() - inset - shift - galley.size().y,
    );
    out.push(Shape::galley(at, galley, Color32::WHITE));
}

/// The tile's name in up to three lines `room` wide, one step smaller before anything is cut. A word
/// is never cut in two: the longest sets the size when it would not fit a line.
fn tile_name(ui: &Ui, title: &str, text_w: f32, room: f32) -> std::sync::Arc<egui::Galley> {
    let set = |scale: f32| {
        let size = (text_w * scale).max(8.0);
        let format = egui::TextFormat {
            font_id: bold(size),
            color: Color32::WHITE,
            line_height: Some(size * 1.08),
            extra_letter_spacing: -0.01 * size,
            ..Default::default()
        };
        let mut job = egui::text::LayoutJob::single_section(title.to_owned(), format);
        job.wrap = egui::text::TextWrapping {
            max_width: room,
            max_rows: 3,
            break_anywhere: false,
            overflow_character: Some('\u{2026}'),
        };
        ui.painter().layout_job(job)
    };
    let measured = (text_w * t::TILE_TITLE_SCALE).max(8.0);
    let longest = title
        .split_whitespace()
        .map(|word| {
            ui.painter()
                .layout_no_wrap(word.to_owned(), bold(measured), Color32::WHITE)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    if longest <= room {
        let galley = set(t::TILE_TITLE_SCALE);
        if !galley.elided {
            return galley;
        }
    }
    let fits = t::TILE_TITLE_SCALE * room / longest.max(1.0) * 0.98;
    set(fits.min(t::TILE_TITLE_MIN_SCALE))
}

/// [`cover_art`], whose tile says its name.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn cover_shapes(
    ui: &Ui,
    out: &mut Vec<Shape>,
    rect: Rect,
    text_w: f32,
    r: f32,
    cover_id: Id,
    title: &str,
    art: Option<&Art>,
    _rim: f32,
) {
    cover_art(ui, out, rect, text_w, r, cover_id, title, art, true);
}

/// A cover that shapes itself: the art, or the placeholder while art is on its way, or the tile, and
/// its hairline. The tile says its name only when `named`: a small one says nothing.
#[allow(clippy::too_many_arguments)]
pub(super) fn cover_art(
    ui: &Ui,
    out: &mut Vec<Shape>,
    rect: Rect,
    text_w: f32,
    r: f32,
    cover_id: Id,
    title: &str,
    art: Option<&Art>,
    named: bool,
) {
    let ctx = ui.ctx();
    let anim_id = Id::unique(("cover-in", cover_id));
    match art {
        Some(Art::Ready(texture)) => {
            // Over its placeholder when it arrives while the cover is on screen; a cover that was
            // ready when it first showed is there at once.
            let seconds = if ui.style().animation_time > 0.0 && !crate::gui::unseen(ctx) {
                t::MOTION_COVER_IN_MS as f32 / 1000.0
            } else {
                0.0
            };
            let reveal = ctx.animate_bool_with_time(anim_id, true, seconds);
            let tint = Color32::WHITE.gamma_multiply(reveal);
            let whole = whole_in(texture.size_vec2(), rect);
            let soft = whole.and_then(|_| crate::ambient::soft_in_turn(ctx, texture.id()));
            if reveal < 1.0 || whole.is_some() && soft.is_none() {
                glass::solid(out, ctx, rect, r, shade::COVER_PLACEHOLDER.get());
            }
            if let Some(whole) = whole {
                if let Some(soft) = soft {
                    let uv = cover_uv(soft.size_vec2(), rect.size());
                    glass::image(out, ctx, rect, r, soft.id(), uv, tint);
                }
                out.push(Shape::mesh(soft_sides(texture.id(), whole, rect, r, tint)));
            } else {
                let uv = cover_uv(texture.size_vec2(), rect.size());
                glass::image(out, ctx, rect, r, texture.id(), uv, tint);
            }
            crate::hosts::cover_used(ctx, texture);
        }
        // One given up for room shows as one on its way: it is, from its file.
        Some(Art::Loading | Art::Dropped) => {
            ctx.animate_bool_with_time(anim_id, false, 0.0);
            glass::solid(out, ctx, rect, r, shade::COVER_PLACEHOLDER.get());
        }
        Some(Art::Missing) | None => tile_shapes(ui, out, rect, text_w, r, title, named),
    }
    glass::cover_finish(out, ctx, rect, r);
}

/// A running game's mark where no words can say it: a green dot on a dark disc at the cover's bottom
/// start, clear of the ⋮ at the other end. `low` is false where a tile has its name there.
pub(super) fn running_dot(out: &mut Vec<Shape>, cover: Rect, low: bool) {
    let center = if low {
        cover.left_bottom() + vec2(16.0, -16.0)
    } else {
        cover.left_top() + vec2(16.0, 16.0)
    };
    out.push(Shape::circle_filled(center, 9.0, SCRIM));
    // The disc is dark in every look, so by day too the dot keeps the night's light green.
    let green = if high_contrast() { *OK } else { t::COLOR_OK };
    out.push(Shape::circle_filled(center, 4.5, green));
}

/// A favourite's star on a dark disc at the cover's bottom end.
fn star_mark(out: &mut Vec<Shape>, cover: Rect) {
    let center = cover.right_bottom() - Vec2::splat(STAR_INSET + STAR_SIZE / 2.0);
    out.push(Shape::circle_filled(center, STAR_SIZE / 2.0, SCRIM));
    let glyph = Rect::from_center_size(center, Vec2::splat(14.0));
    out.extend(icons::shapes(Icon::StarOn, glyph, Color32::WHITE));
}

/// A cover outside a grid: a line's thumbnail or a PC's running game. It takes no focus of its own.
pub(super) fn paint_cover(
    ui: &Ui,
    image: Rect,
    cover_id: Id,
    name: &str,
    art: Option<&Art>,
    running: bool,
) {
    let mut shapes = Vec::new();
    // A tile this small cannot hold its name in a size anyone reads.
    let named = image.width() >= 80.0;
    let r = crate::theme::plugin_metrics::cover(t::RADIUS_COVER).min(image.width() / 5.0);
    let width = image.width();
    cover_art(ui, &mut shapes, image, width, r, cover_id, name, art, named);
    if running {
        running_dot(&mut shapes, image, true);
    }
    ui.painter().extend(shapes);
}

/// How a game stands on its PC, which its cover says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Badge {
    None,
    Running,
    /// Its PC put it to sleep: it goes on where it was.
    Suspended,
    /// In the PC's library but not installed: the art steps back.
    NotInstalled,
    /// Its store has an update to finish first. It can be played, so the art stays bright.
    Update(console::UpdateLine),
    /// A word of its own: what a control of the PC does ("View only"), or that a game is hidden.
    Says(&'static str),
}

impl Badge {
    /// The word for it under a cover or in a line.
    pub(super) fn words(self) -> Option<Cow<'static, str>> {
        let words = match self {
            Badge::None => return None,
            Badge::Running => tr("Running"),
            Badge::Suspended => tr("Suspended"),
            Badge::NotInstalled => tr("Not installed"),
            Badge::Update(line) => return Some(update_words(line).into()),
            Badge::Says(words) => words,
        };
        Some(words.into())
    }

    /// The dot before that word, for a game that is on.
    pub(super) fn dot(self) -> Option<Color32> {
        match self {
            Badge::Running => Some(*OK),
            Badge::Suspended => Some(*WARN),
            Badge::None | Badge::NotInstalled | Badge::Update(_) | Badge::Says(_) => None,
        }
    }

    /// The game `name` as a screen reader says it.
    pub(super) fn said(self, name: &str) -> String {
        match self {
            Badge::None => name.to_owned(),
            Badge::Running => trf("{}, running", &[&name]),
            Badge::Suspended => format!("{name}, {}", tr("Suspended")),
            Badge::NotInstalled => trf("{}, not installed", &[&name]),
            Badge::Update(line) => format!("{name}, {}", update_words(line)),
            Badge::Says(words) => format!("{name}, {words}"),
        }
    }
}

/// "Update waiting, 12 GB", "Updating, 40 %".
pub(super) fn update_words(line: console::UpdateLine) -> String {
    use console::UpdateLine::{Paused, Updating, Waiting};
    let percent = |value: u8| trf("{} %", &[&value]);
    match line {
        Waiting { bytes: Some(bytes) } => {
            // "12 GB", not "12.0 GB".
            let size = super::files::size(bytes).replace(".0 ", " ");
            trf("Update waiting, {}", &[&size])
        }
        Updating {
            percent: Some(done),
        } => trf("Updating, {}", &[&percent(done)]),
        Paused {
            percent: Some(done),
        } => trf("Update paused, {}", &[&percent(done)]),
        _ => update_state(line).to_owned(),
    }
}

/// [`update_words`] without its number, for a cover too narrow for both.
fn update_state(line: console::UpdateLine) -> &'static str {
    match line {
        console::UpdateLine::Waiting { .. } => tr("Update waiting"),
        console::UpdateLine::Updating { .. } => tr("Updating…"),
        console::UpdateLine::Paused { .. } => tr("Update paused"),
    }
}

/// The words under a cover: its name, then how it stands on its PC. A whole row keeps the same room for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Caption {
    /// At least the name, even on a TV where the heading can scroll out of sight.
    pub lines: u8,
}

impl Caption {
    /// A cover without words, square where the look's covers are not tall: the page names the game the player is at, and a game without art says its name itself.
    pub(super) const NONE: Caption = Caption { lines: 0 };

    /// The height of a cover `width` wide that has these words.
    pub(super) fn cover(self, width: f32) -> f32 {
        use nightjar_policy::plugin::Covers;
        let tall = crate::theme::plugin::active().is_some_and(|p| p.covers == Covers::Poster);
        if self.lines == 0 && !tall {
            width
        } else {
            cover_height(width)
        }
    }

    /// The name alone, under covers `width` wide: a look's small ones have two lines for it.
    pub(super) fn name(width: f32) -> Caption {
        let small = crate::theme::plugin::active()
            .is_some_and(|p| !p.over && name_lines(Names::Under, width, 1.0) > 1);
        Caption {
            lines: 1 + u8::from(small),
        }
    }

    /// Under a row of covers: a second line where some of them run or are missing (`badges`) and say so.
    pub(super) fn for_row(badges: impl IntoIterator<Item = Badge>, width: f32) -> Caption {
        let said = badges.into_iter().any(|badge| badge != Badge::None);
        Caption {
            lines: Self::name(width).lines.max(1 + u8::from(said)),
        }
    }

    /// The height of the words and the air over them.
    pub(super) fn height(self) -> f32 {
        if self.lines == 0 || crate::theme::plugin::active().is_some_and(|p| p.over) {
            0.
        } else {
            CAPTION_GAP + f32::from(self.lines) * CAPTION_LINE
        }
    }
}

/// A game's cover, `width` wide at 2:3, with its words under it. The pointer lights it, focus rings
/// the art, and its slot never changes size. The response's rectangle is the whole slot.
///
/// `key` is its focus key on the page, and what egui knows it by. Its cover may come later or be another
/// copy's: were it known by that, the focus would be gone with the old one.
#[allow(clippy::too_many_arguments)]
pub(super) fn poster(
    ui: &mut Ui,
    key: &str,
    cover_id: Id,
    name: &str,
    art: Option<&Art>,
    badge: Badge,
    starred: bool,
    caption: Caption,
    width: f32,
) -> Response {
    let height = caption.cover(width);
    let size = vec2(width, height + caption.height());
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(("slot", key)), Sense::click());
    response.widget_info(|| {
        let said = badge.said(name);
        let said = if starred {
            format!("{said}, {}", tr("Favourite"))
        } else {
            said
        };
        egui::WidgetInfo::labeled(egui::Role::Button, true, said)
    });
    if !ui.is_rect_visible(rect.expand(glass::focus_reach(ui.ctx()))) {
        return response;
    }
    let ctx = ui.ctx().clone();
    let feel = glass::feel(&ctx, &response, 1.0, 1.0);
    let recipe = crate::theme::plugin::active();
    let over = recipe.is_some_and(|p| p.over) && caption.lines > 0;
    let r = recipe.map_or(t::RADIUS_COVER, |p| {
        f32::from(p.shape.cover).min(height * 0.5).min(width * 0.5)
    });
    let shown = glass::scaled_rect(
        Rect::from_min_size(rect.min, vec2(width, height)),
        feel.scale,
    );
    ctx.data_mut(|d| d.insert_temp(response.id.with("shown"), shown));
    let mut shapes = Vec::new();
    cover_art(ui, &mut shapes, shown, width, r, cover_id, name, art, !over);
    let lines = if over && badge == Badge::None {
        1
    } else {
        caption.lines
    };
    if over {
        // Even a pure white cover is at most #494949 under the text. Leave
        // the top of a short tile bright when the row has a two-line sibling.
        let edge = (1. - (8. + CAPTION_LINE * f32::from(lines)) / shown.height()).max(0.);
        // Full-page artwork looks use this caption instead of the name on the poster. A title
        // printed near the bottom of the artwork must not show through the label.
        let opaque = crate::theme::plugin::art_page();
        let edge = if opaque { edge.min(0.80) } else { edge };
        let start = (edge - 0.32).max(0.);
        glass::shaded(&mut shapes, &ctx, shown, r, &[start, edge], &|p| {
            let y = (p.y - shown.top()) / shown.height();
            let strength = if y >= edge {
                1.
            } else {
                ((y - start) / (edge - start)).max(0.)
            };
            let alpha = if opaque {
                255. * strength
            } else {
                182. * strength + 32. * y.clamp(0., 1.)
            };
            Color32::from_black_alpha(alpha as u8)
        });
    }
    if badge == Badge::NotInstalled {
        glass::solid(&mut shapes, &ctx, shown, r, NIGHT.gamma_multiply(0.55));
    } else if badge == Badge::Running && caption.lines < 2 {
        let named = caption.lines == 0 && matches!(art, None | Some(Art::Missing));
        running_dot(&mut shapes, shown, !named);
    }
    if starred {
        star_mark(&mut shapes, shown);
    }
    pointed_at(&mut shapes, &ctx, shown, r, &feel);
    ui.painter().extend(shapes);
    if let Some(bounds) = focus_bounds(&ctx, shown, &response) {
        let mut ring = Vec::new();
        glass::focus(&mut ring, &ctx, bounds, r, false);
        glass::defer_focused(ui, ring);
    }
    if caption.lines == 0 {
        return response;
    }
    let star = if starred { STAR_SIZE } else { 0. };
    let (at, width) = if over {
        (
            pos2(
                shown.left() + 10.,
                shown.bottom() - 8. - CAPTION_LINE * f32::from(lines),
            ),
            shown.width() - 20. - star,
        )
    } else {
        (pos2(rect.left(), rect.top() + height + CAPTION_GAP), width)
    };
    if !frame::shows_words(&ctx, at.y + CAPTION_LINE) {
        return response;
    }
    // Under a look's cover a name alone has the free line too.
    let rows = if recipe.is_some() && !over && badge == Badge::None {
        lines
    } else {
        1
    };
    caption_name(ui, &response, at, name, width, rows);
    if lines > 1
        && let Some(words) = badge.words()
        && frame::shows_words(&ctx, at.y + 2.0 * CAPTION_LINE)
    {
        let words = match badge {
            Badge::Update(line) if chrome::measure(ui, &words, regular(text::LABEL)) > width => {
                update_state(line).into()
            }
            _ => words,
        };
        caption_about(ui, at + vec2(0.0, CAPTION_LINE), &words, badge.dot(), width);
    }
    response
}

/// A cover the pointer is on: a line around it, which bright and dark art show the same and leave as it is.
/// A tint lies on the art only while it is held. The focus has its own ring there.
fn pointed_at(out: &mut Vec<Shape>, ctx: &egui::Context, rect: Rect, r: f32, feel: &glass::Feel) {
    const LINE: f32 = 2.0;
    if feel.lift <= 0.0 {
        return;
    }
    if !feel.focused {
        let ink = OUTLINE.gamma_multiply(feel.lift.min(1.0));
        glass::rim(out, ctx, rect.expand(LINE), r + LINE, LINE, &|_| ink);
    }
    if feel.lift > 1.0 {
        let held = shade::PRESS_FILL_LIFT.get().gamma_multiply(feel.lift - 1.0);
        glass::solid(out, ctx, rect, r, held);
    }
}

/// The second line under a cover: a dot when the game runs or sleeps, and a word or two in the quieter ink.
fn caption_about(ui: &Ui, at: Pos2, words: &str, dot: Option<Color32>, width: f32) {
    let ink = if crate::theme::plugin::active().is_some_and(|p| p.over) {
        Color32::from_gray(230)
    } else {
        *ON_SURFACE_VARIANT
    };
    let mut x = at.x;
    if let Some(dot) = dot {
        let center = pos2(x + DOT / 2.0, at.y + CAPTION_LINE / 2.0 + 0.5);
        ui.painter().circle_filled(center, DOT / 2.0, dot);
        x += DOT + DOT_GAP;
    }
    let mut job =
        egui::text::LayoutJob::simple_singleline(words.to_owned(), regular(text::LABEL), ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(at.x + width - x);
    let galley = ui.painter().layout_job(job);
    let y = at.y + (CAPTION_LINE - galley.size().y) / 2.0;
    ui.painter().galley(pos2(x, y), galley, ink);
}

/// The name under a cover, cut with "…" after `rows` lines. While the cover has the focus one that does not fit
/// runs sideways on its line instead, for two passes.
fn caption_name(ui: &Ui, cover: &Response, at: Pos2, name: &str, room: f32, rows: u8) {
    let ink = if crate::theme::plugin::active().is_some_and(|p| p.over) {
        Color32::WHITE
    } else {
        *ON_SURFACE
    };
    let font = semibold(text::LABEL);
    if rows > 1 {
        let mut job = egui::text::LayoutJob::simple(name.to_owned(), font.clone(), ink, room);
        job.wrap.max_rows = usize::from(rows);
        for section in &mut job.sections {
            section.format.line_height = Some(CAPTION_LINE);
        }
        let galley = super::widgets::cut_after_a_word(ui, job);
        ui.painter().galley(at, galley, ink);
        return;
    }
    let since_id = cover.id.with("caption-since");
    let (now, window_focused) = ui.input(|i| (i.time, i.focused));
    let since = if cover.has_focus() {
        now - ui
            .ctx()
            .data_mut(|d| *d.get_temp_mut_or_insert_with(since_id, || now))
    } else {
        ui.ctx().data_mut(|d| d.remove::<f64>(since_id));
        0.0
    };
    let line = |height: f32| at + vec2(0.0, (CAPTION_LINE - height) / 2.0);
    // Nothing runs where nobody watches: a window in the background.
    if cover.has_focus() && ui.style().animation_time > 0.0 && window_focused {
        let full = ui
            .painter()
            .layout_no_wrap(name.to_owned(), font.clone(), ink);
        let size = full.size();
        if let Some((offset, span)) = caption_offset(size.x, room, true, true, since) {
            let at = line(size.y);
            let painter = ui.painter_at(Rect::from_min_size(at, vec2(room, size.y)));
            painter.galley(at - vec2(offset, 0.0), full.clone(), ink);
            painter.galley(at + vec2(span - offset, 0.0), full, ink);
            // Waiting at the start, a few frames a second do; while it runs, every one.
            if offset == 0.0 {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
            } else {
                ui.ctx().request_repaint();
            }
            return;
        }
    }
    let mut job = egui::text::LayoutJob::simple_singleline(name.to_owned(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(room);
    let galley = if crate::theme::plugin::active().is_some() {
        super::widgets::cut_after_a_word(ui, job)
    } else {
        ui.painter().layout_job(job)
    };
    ui.painter().galley(line(galley.size().y), galley, ink);
}

/// How far a cover's title has run sideways `time` seconds after the cover took the focus, and the
/// distance from one copy of it to the next: only while the cover has focus, motion is on and the
/// title is wider than its `room`. Each pass waits a moment at the start so the beginning can be
/// read; after two passes it stops. None draws the title cut short as usual.
pub(super) fn caption_offset(
    text_w: f32,
    room: f32,
    focused: bool,
    motion: bool,
    time: f64,
) -> Option<(f32, f32)> {
    const SPEED: f32 = 36.0;
    const PAUSE: f32 = 1.2;
    const GAP: f32 = 32.0;
    const PASSES: f32 = 2.0;
    if !focused || !motion || text_w <= room {
        return None;
    }
    let span = text_w + GAP;
    let pass = PAUSE + span / SPEED;
    if time as f32 >= PASSES * pass {
        return None;
    }
    let phase = (time as f32).rem_euclid(pass);
    Some((((phase - PAUSE).max(0.0) * SPEED).min(span), span))
}

/// Where a cover's ⋮ goes on `shown`, the cover as it stands this frame.
pub(super) fn dots_rect(shown: Rect) -> Rect {
    const SIZE: f32 = 32.0;
    const INSET: f32 = 8.0;
    let corner = shown.right_bottom() - Vec2::splat(INSET + SIZE);
    Rect::from_min_size(corner, Vec2::splat(SIZE))
}

/// The options of a cover for the pointer, on the art while it is pointed at. The keyboard and
/// controller open them with F2, Y or X and touch by holding, so it adds no stop for focus; a screen
/// reader finds it on the focused cover.
pub(super) fn cover_dots(ui: &mut Ui, cover: &Response, image: Rect) -> Option<Response> {
    if super::safe_area::is_touch_device(ui.ctx()) {
        return None;
    }
    let pointed = cover.contains_pointer();
    if !pointed && !cover.has_focus() {
        return None;
    }
    let shown = ui
        .ctx()
        .data(|d| d.get_temp::<Rect>(cover.id.with("shown")))
        .unwrap_or(image);
    let rect = dots_rect(shown);
    let response = ui
        .interact(rect, cover.id.with("options"), Sense::CLICK)
        .on_hover_text(tr("Options"));
    if !pointed && !response.contains_pointer() {
        return Some(response);
    }
    paint_dots(
        ui,
        rect,
        response.is_pointer_button_down_on(),
        response.hovered(),
    );
    Some(response)
}

/// What [`cover_dots`] shows at `rect`.
pub(super) fn paint_dots(ui: &Ui, rect: Rect, held: bool, hovered: bool) {
    let fill = if held {
        Color32::from_black_alpha(235)
    } else if hovered {
        Color32::from_black_alpha(215)
    } else {
        SCRIM
    };
    let mut shapes = Vec::new();
    let r = f32::from(crate::theme::plugin_metrics::inset_u8(radius::SMALL));
    glass::solid(&mut shapes, ui.ctx(), rect, r, fill);
    if high_contrast() {
        glass::rim(&mut shapes, ui.ctx(), rect, r, 1.5, &|_| t::HC_COLOR_RIM);
    }
    let glyph = Rect::from_center_size(rect.center(), Vec2::splat(18.0));
    shapes.extend(icons::shapes(Icon::Dots, glyph, Color32::WHITE));
    ui.painter().extend(shapes);
}

/// A place in a grid while the list is on its way: where a cover will land, so nothing moves. Its
/// fill shows a soft light while motion is on. A short bar holds the place of the name below.
pub(super) fn cover_placeholder(ui: &mut Ui, width: f32) {
    let height = cover_height(width);
    let size = vec2(width, height + Caption::name(width).height());
    let (slot, _) = ui.allocate_exact_size(size, Sense::hover());
    if !ui.is_rect_visible(slot) {
        return;
    }
    let rect = Rect::from_min_size(slot.min, vec2(width, height));
    let r = crate::theme::plugin_metrics::cover(t::RADIUS_COVER);
    let mut shapes = Vec::new();
    glass::solid(
        &mut shapes,
        ui.ctx(),
        rect,
        r,
        shade::COVER_PLACEHOLDER.get(),
    );
    glass::cover_finish(&mut shapes, ui.ctx(), rect, r);
    shimmer(&mut shapes, ui.ctx(), rect, r);
    let bar = Rect::from_min_size(
        pos2(rect.left(), rect.bottom() + CAPTION_GAP + 4.0),
        vec2(width * CAPTION_BAR_SHARE, CAPTION_BAR_H),
    );
    glass::solid(
        &mut shapes,
        ui.ctx(),
        bar,
        CAPTION_BAR_H / 2.0,
        shade::COVER_PLACEHOLDER.get(),
    );
    ui.painter().extend(shapes);
}

/// A placeholder's name bar: its share of the cover's width and its height.
const CAPTION_BAR_SHARE: f32 = 0.62;
const CAPTION_BAR_H: f32 = 10.0;
/// The light that runs down a placeholder: once in this many seconds, this tall a share of it, this
/// bright at its middle; the next column's runs a little after.
const SHIMMER_SECONDS: f64 = 1.6;
const SHIMMER_BAND: f32 = 0.35;
const SHIMMER_ALPHA: f32 = 0.07;
const SHIMMER_LAG_POINTS: f32 = 1600.0;
const SHIMMER_FRAME_SECONDS: f32 = 1.0 / 30.0;

/// The placeholder's running light: none with reduced motion or in high contrast.
fn shimmer(out: &mut Vec<Shape>, ctx: &egui::Context, rect: Rect, r: f32) {
    let (focused, time) = ctx.input(|i| (i.focused, i.time));
    if !focused || !super::spring::motion(ctx) || high_contrast() {
        return;
    }
    let along =
        (time / SHIMMER_SECONDS + f64::from(rect.left() / SHIMMER_LAG_POINTS)).fract() as f32;
    let middle = shimmer_middle(along);
    let mut stops = [0.0f32; 5];
    let mut count = 0usize;
    for n in [-1.0, -0.5, 0.0, 0.5, 1.0] {
        let s = middle + n * SHIMMER_BAND;
        if s > 0.0 && s < 1.0 {
            stops[count] = s;
            count += 1;
        }
    }
    let light = |p: Pos2| {
        let off = (((p.y - rect.top()) / rect.height() - middle).abs() / SHIMMER_BAND).min(1.0);
        Color32::WHITE.gamma_multiply(SHIMMER_ALPHA * (1.0 - off * off))
    };
    glass::shaded(out, ctx, rect, r, &stops[..count], &light);
    ctx.request_repaint_after(std::time::Duration::from_secs_f32(SHIMMER_FRAME_SECONDS));
}

/// Where the light's middle is, as a share of the placeholder's height, `along` its run: from above
/// its top to below its foot, so it comes in and leaves whole.
pub(super) fn shimmer_middle(along: f32) -> f32 {
    -SHIMMER_BAND + along.clamp(0.0, 1.0) * (1.0 + 2.0 * SHIMMER_BAND)
}

/// Asks for a cover when it is on screen and the PC can send it.
pub(super) fn request_cover(
    ui: &Ui,
    view: &View<'_>,
    host: u64,
    app: u32,
    response: &Response,
    commands: &mut Vec<Command>,
) {
    if ui.is_rect_visible(response.rect) {
        request_cover_unseen(ui, view, host, app, commands);
    }
}

/// Asks for a cover the page needs wherever its card is, from disk or its PC. Every page asks
/// for an app's cover at the one version its PC gives it ([`Host::cover_version`]).
///
/// A cover that is here is noted as in use, so it is not given up for room while a page needs
/// it; one that was given up is asked for whether its PC is up or not, as it loads from its file.
pub(super) fn request_cover_unseen(
    ui: &Ui,
    view: &View<'_>,
    host: u64,
    app: u32,
    commands: &mut Vec<Command>,
) {
    let Some(pc) = view.hosts.get(host) else {
        return;
    };
    if let Some(Art::Ready(texture)) = pc.art.get(&(app as i32)) {
        crate::hosts::cover_used(ui.ctx(), texture);
    }
    if let Some(version) = pc.cover_request(app as i32) {
        commands.push(Command::RequestArt {
            host,
            app: app as i32,
            version: version.to_owned(),
        });
    }
}

/// As [`request_cover_unseen`], for a page that shows the games of every PC. An app without a cover of its
/// `own`, its PC's or one chosen here, is asked for only with a SteamGridDB key, which looks one up as the
/// PC's own page does.
pub(super) fn request_listed_cover(
    ui: &Ui,
    view: &View<'_>,
    host: u64,
    app: u32,
    own: bool,
    commands: &mut Vec<Command>,
) {
    if own || view.hosts.art_offered() {
        request_cover_unseen(ui, view, host, app, commands);
    }
}
