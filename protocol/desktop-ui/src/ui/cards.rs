//! PC cards, game covers and Home's continue cards: their painting, state lines and menus.

use super::design_tokens as t;
use super::*;
use egui::Shape;

/// The narrowest a PC or continue card gets; cards share a row's width up to [`CARD_MAX_W`].
pub(super) const CARD_W: f32 = 300.0;
pub(super) const CARD_MAX_W: f32 = 420.0;
/// The gap between cards.
pub(super) const CARD_GAP: f32 = 16.0;
/// Home's cards: a game to continue, or a PC with one line of state.
pub(super) const COMPACT_CARD_H: f32 = 84.0;
/// The card's inner margin left and right of its status and detail lines.
pub(super) const CARD_PAD: f32 = 20.0;
/// The widest a cover in a grid gets: past it a row takes one more.
pub(super) const POSTER_MAX_W: f32 = 170.0;
/// The gap between covers in a grid.
pub(super) const POSTER_GAP: f32 = 16.0;
/// The gap between the rows of a grid of bare covers.
pub(super) const GRID_ROW_GAP: f32 = 18.0;
/// Room under a cover for its title: the gap and one line.
pub(super) const POSTER_CAPTION: f32 = 27.0;
/// How far above its slot a focused cover's ring reaches. A grid at the top of a scroll leaves this
/// much room above it, so the risen cover's ring is not cut.
pub(super) const LIFT: f32 = 16.0;

/// A cover's height at `width`: 2:3, the same whatever it shows, so nothing moves as art arrives.
pub(super) fn cover_height(width: f32) -> f32 {
    (width / t::COVER_ASPECT).floor()
}

/// WCAG relative luminance of an opaque colour.
fn tile_luminance(color: Color32) -> f32 {
    let linear = |c: u8| {
        let v = f32::from(c) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(color.r()) + 0.7152 * linear(color.g()) + 0.0722 * linear(color.b())
}

/// The least contrast against the night canvas a tile stop may sink to: below it the darkest
/// pairs melt into the canvas and an empty tile stops reading as a tile.
const TILE_CANVAS_CONTRAST: f32 = 1.5;

/// `color` lifted toward `toward` (its pair's other stop, hue kept) until it clears the night
/// canvas by [`TILE_CANVAS_CONTRAST`]; unchanged when it already does.
fn lift_off_canvas(color: Color32, toward: Color32) -> Color32 {
    let canvas = tile_luminance(crate::theme::obsidian_ruby::NIGHT_CANVAS);
    let goal = TILE_CANVAS_CONTRAST * (canvas + 0.05) - 0.05;
    if tile_luminance(color) >= goal {
        return color;
    }
    let blend = |t: f32| {
        let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
        Color32::from_rgb(mix(color.r(), toward.r()), mix(color.g(), toward.g()), mix(color.b(), toward.b()))
    };
    for step in 1..=20 {
        let lifted = blend(step as f32 / 20.0);
        if tile_luminance(lifted) >= goal {
            return lifted;
        }
    }
    toward
}

/// The two colours of no-art gradient `pair`, top and bottom: the darkest stops lifted off the
/// night canvas toward their pair's other stop, so every pair reads on the page it sits on.
pub(super) fn tile_colors(pair: usize) -> (Color32, Color32) {
    const PAIRS: [(Color32, Color32); 12] = [
        (t::TILE_PAIR0_TOP, t::TILE_PAIR0_BOTTOM),
        (t::TILE_PAIR1_TOP, t::TILE_PAIR1_BOTTOM),
        (t::TILE_PAIR2_TOP, t::TILE_PAIR2_BOTTOM),
        (t::TILE_PAIR3_TOP, t::TILE_PAIR3_BOTTOM),
        (t::TILE_PAIR4_TOP, t::TILE_PAIR4_BOTTOM),
        (t::TILE_PAIR5_TOP, t::TILE_PAIR5_BOTTOM),
        (t::TILE_PAIR6_TOP, t::TILE_PAIR6_BOTTOM),
        (t::TILE_PAIR7_TOP, t::TILE_PAIR7_BOTTOM),
        (t::TILE_PAIR8_TOP, t::TILE_PAIR8_BOTTOM),
        (t::TILE_PAIR9_TOP, t::TILE_PAIR9_BOTTOM),
        (t::TILE_PAIR10_TOP, t::TILE_PAIR10_BOTTOM),
        (t::TILE_PAIR11_TOP, t::TILE_PAIR11_BOTTOM),
    ];
    let (top, bottom) = PAIRS[pair % PAIRS.len()];
    (lift_off_canvas(top, bottom), lift_off_canvas(bottom, top))
}

/// How many covers fit a row `width` wide, and how wide each is: as many as fit at
/// [`POSTER_MAX_W`] or less, filling the row exactly. The pages use [`grid_up_to`] at the card
/// size; this is the medium size's.
#[cfg(test)]
pub(super) fn grid(width: f32) -> (usize, f32) {
    grid_up_to(width, POSTER_MAX_W)
}

/// [`grid`] with covers at most `widest` wide: Home's covers at its View's card size.
pub(super) fn grid_up_to(width: f32, widest: f32) -> (usize, f32) {
    let columns = ((width + POSTER_GAP) / (widest + POSTER_GAP)).ceil().max(1.0);
    (columns as usize, ((width - POSTER_GAP * (columns - 1.0)) / columns).floor())
}

/// How many cards fit a row `width` wide and how wide each is: at least [`CARD_W`], sharing the
/// row up to [`CARD_MAX_W`].
pub(super) fn card_grid(width: f32, gap: f32) -> (usize, f32) {
    let columns = ((width + gap) / (CARD_W + gap)).floor().max(1.0);
    (columns as usize, ((width - gap * (columns - 1.0)) / columns).floor().clamp(CARD_W.min(width), CARD_MAX_W))
}

/// Where a cover's ⋮ goes on `shown`, the cover as it stands this frame. Logotypes sit at the top or
/// the bottom left, so it takes the bottom right; only a running cover has its dot there, and that one
/// takes the bottom left.
pub(super) fn dots_rect(shown: Rect, badge: Badge) -> Rect {
    const SIZE: f32 = 30.0;
    const INSET: f32 = 8.0;
    let y = shown.bottom() - INSET - SIZE;
    let x = match badge {
        Badge::Running => shown.left() + INSET,
        Badge::None | Badge::NotInstalled => shown.right() - INSET - SIZE,
    };
    Rect::from_min_size(pos2(x, y), Vec2::splat(SIZE))
}

/// The ⋮ over a cover while it is pointed at or focused: for the pointer only (the keyboard and
/// controller open the menu with F2, Y or X), so it adds no stop for focus. It stays on the risen cover.
pub(super) fn cover_dots(ui: &mut Ui, cover: &Response, image: Rect, badge: Badge) -> Option<Response> {
    let id = cover.id.with("options");
    let shown = ui.ctx().data(|d| d.get_temp::<Rect>(cover.id.with("shown"))).unwrap_or(image);
    let rect = dots_rect(shown, badge);
    let shown = cover.has_focus()
        || cover.contains_pointer()
        || super::safe_area::is_touch_device(ui.ctx());
    if !shown {
        return None;
    }
    let response = ui.interact(rect, id, Sense::CLICK).on_hover_text(tr("Options"));
    let fill = if response.is_pointer_button_down_on() {
        Color32::from_black_alpha(230)
    } else if response.hovered() {
        Color32::from_black_alpha(200)
    } else {
        SCRIM
    };
    // Over the raised cover, which paints after the page.
    let mut shapes = vec![Shape::circle_filled(rect.center(), 15.0, fill)];
    shapes.extend(icons::shapes(Icon::Dots, Rect::from_center_size(rect.center(), Vec2::splat(18.0)), Color32::WHITE));
    glass::defer(ui, shapes);
    Some(response)
}

/// Where a menu asked for on a card opens, if one was: under its ⋮ when that was clicked, at the
/// pointer for a right-click, beside the card for F2, Shift+F10 or the controller's Y or X.
pub(super) fn menu_request(ui: &Ui, card: &Response, dots: Option<&Response>) -> Option<Anchor> {
    menu_request_going(ui, card, dots, en("Open"))
}

/// [`menu_request`] for a control that does `go` rather than open something: the hints name that.
pub(super) fn menu_request_going(ui: &Ui, card: &Response, dots: Option<&Response>, go: &'static str) -> Option<Anchor> {
    if let Some(dots) = dots.filter(|d| d.clicked()) {
        return Some(Anchor::Below(dots.rect));
    }
    if card.secondary_clicked() || dots.is_some_and(Response::secondary_clicked) {
        let at = ui.input(|i| i.pointer.interact_pos()).unwrap_or(card.rect.center());
        return Some(Anchor::Point(at));
    }
    let focused = card.has_focus() || dots.is_some_and(Response::has_focus);
    if focused {
        hint_here(ui.ctx(), go);
    }
    let keys = focused && ui.input(|i| {
        crate::shortcuts_ui::pressed(i, crate::shortcuts::Action::Options, false) && !(i.modifiers.ctrl || i.modifiers.alt || i.modifiers.command)
    });
    keys.then_some(Anchor::Beside(card.rect))
}

/// What has focus has options, and Go does `go`: the button hints speak of it this pass.
pub(super) fn hint_here(ctx: &egui::Context, go: &'static str) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(Id::unique("hint-focus"), (pass, go)));
}

/// What [`hint_here`] said this pass.
pub(super) fn hint_said(ctx: &egui::Context) -> Option<&'static str> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(u64, &'static str)>(Id::unique("hint-focus"))).filter(|said| said.0 == pass).map(|said| said.1)
}

/// A PC's card on Home: as compact as Home's game cards, its state and what it knows of the games on
/// one line.
pub(super) fn host_card(ui: &mut Ui, host: &Host, line: &str, width: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, COMPACT_CARD_H), Sense::click());
    let painter = ui.painter_at(rect.expand(6.0));
    card_fill(&painter, rect, &response);
    let (status, color, ring) = host_status(host);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{}, {status}", host.display_name())));
    // The status dot: full and green when the PC is up and paired, a ring otherwise. Amber stays the
    // action's colour, so it never stands for a state.
    let top = 28.0;
    let dot = Pos2::new(rect.left() + 26.0, rect.top() + top);
    if host.reach == Reach::Online && host.paired() {
        painter.circle_filled(dot, 7.0, OK);
    } else {
        painter.circle_stroke(dot, 6.0, Stroke::new(2.0, ring));
    }
    // A long name ends in "\u{2026}" before the three dots.
    let mut name = egui::text::LayoutJob::simple_singleline(host.display_name().to_owned(), semibold(text::CARD_TITLE), *ON_SURFACE);
    name.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 44.0 - 46.0);
    let name = painter.layout_job(name);
    painter.galley(Pos2::new(rect.left() + 44.0, rect.top() + top - name.size().y / 2.0), name, *ON_SURFACE);
    // "Offline" twice said nothing more.
    let both = if line.is_empty() {
        status.clone()
    } else if line.starts_with(&status[..]) {
        line.to_owned()
    } else {
        format!("{status}  \u{b7}  {line}")
    };
    let cut = card_line(&painter, rect, 58.0, &both, regular(text::LABEL), *color);
    if response.has_focus() {
        // Past the scroll area's edge when the card sits at it, as every focused thing does.
        let mut halo = Vec::new();
        glass::focus(&mut halo, ui.ctx(), rect, f32::from(radius::PANEL), false);
        glass::defer_focused(ui, halo);
    }
    if cut {
        response.on_hover_text(both)
    } else {
        response
    }
}

/// A card's surface: one step lighter while pointed at or focused, two while pressed, the outline
/// high contrast gives every control.
pub(super) fn card_fill(painter: &egui::Painter, rect: Rect, response: &Response) {
    let ctx = painter.ctx();
    let r = f32::from(radius::PANEL);
    let mut shapes = Vec::new();
    glass::group(&mut shapes, ctx, rect, r, group_fill());
    lift_shapes(&mut shapes, ctx, rect, r, response.hovered(), response.is_pointer_button_down_on());
    painter.extend(shapes);
}

/// One line of a card at `y` from its top, cut with "…" at the card's padding. True when it was cut.
pub(super) fn card_line(painter: &egui::Painter, card: Rect, y: f32, text: &str, font: egui::FontId, color: Color32) -> bool {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(card.width() - 2.0 * CARD_PAD);
    let galley = painter.layout_job(job);
    let cut = galley.elided;
    painter.galley(Pos2::new(card.left() + CARD_PAD, card.top() + y - galley.size().y / 2.0), galley, color);
    cut
}

/// What a PC's card says of it: the words, their colour, and the colour of the dot's ring. The words
/// are the PCs page's own ([`super::pcs::pc_line_of`]), so a PC reads the same on Home.
pub(super) fn host_status(host: &Host) -> (String, Role, Role) {
    let words = super::pcs::pc_line_of(host).words().to_owned();
    match (host.reach, host.paired()) {
        (Reach::Offline, _) => (words, OUTLINE, OUTLINE),
        (Reach::Unknown, _) => (words, ON_SURFACE_VARIANT, ON_SURFACE_VARIANT),
        (Reach::Online, false) => (words, ON_SURFACE_VARIANT, ON_SURFACE_VARIANT),
        (Reach::Online, true) => (words, OK, OK),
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
        Rect::from_min_max(Pos2::new((1.0 - w) / 2.0, 0.0), Pos2::new((1.0 + w) / 2.0, 1.0))
    } else {
        let h = art_aspect / box_aspect;
        Rect::from_min_max(Pos2::new(0.0, (1.0 - h) / 2.0), Pos2::new(1.0, (1.0 + h) / 2.0))
    }
}

/// A cover that shapes itself: the shadow, then the art, or the placeholder while art is on its way,
/// or the no-art tile; then the sheen and the rim. `text_w` is the width its tile's title is set for,
/// so a cover springing bigger does not re-set its words every frame.
#[allow(clippy::too_many_arguments)]
pub(super) fn cover_shapes(ui: &Ui, out: &mut Vec<Shape>, rect: Rect, text_w: f32, r: f32, cover_id: Id, title: &str, art: Option<&Art>, rim_boost: f32) {
    cover_shapes_with_title(ui, out, rect, text_w, r, cover_id, title, art, rim_boost, true);
}

#[allow(clippy::too_many_arguments)]
fn cover_shapes_with_title(
    ui: &Ui,
    out: &mut Vec<Shape>,
    rect: Rect,
    text_w: f32,
    r: f32,
    cover_id: Id,
    title: &str,
    art: Option<&Art>,
    rim_boost: f32,
    tile_title: bool,
) {
    let ctx = ui.ctx();
    let anim_id = Id::unique(("cover-in", cover_id));
    if !high_contrast() {
        glass::soft(out, ctx, rect.translate(vec2(0.0, t::COVER_SHADOW_Y)), r, t::COVER_SHADOW_BLUR, shade::COVER_SHADOW.get());
    }
    match art {
        Some(Art::Ready(texture)) => {
            // Over its placeholder when it arrives while the cover is on screen; a cover that was
            // ready when it first showed is there at once.
            let seconds = if ui.style().animation_time > 0.0 { t::MOTION_COVER_IN_MS as f32 / 1000.0 } else { 0.0 };
            let reveal = ctx.animate_bool_with_time(anim_id, true, seconds);
            if reveal < 1.0 {
                glass::solid(out, ctx, rect, r, shade::COVER_PLACEHOLDER.get());
            }
            let tint = Color32::WHITE.gamma_multiply(reveal);
            glass::image(out, ctx, rect, r, texture.id(), cover_uv(texture.size_vec2(), rect.size()), tint);
            crate::hosts::cover_used(ctx, texture);
        }
        // One given up for room shows as one on its way: it is, from its file.
        Some(Art::Loading | Art::Dropped) => {
            ctx.animate_bool_with_time(anim_id, false, 0.0);
            glass::solid(out, ctx, rect, r, shade::COVER_PLACEHOLDER.get());
        }
        Some(Art::Missing) | None => tile_shapes(ui, out, rect, text_w, r, title, tile_title),
    }
    glass::cover_finish(out, ctx, rect, r, rim_boost);
}

/// Where a tile's disc sits in `rect`: centre and radius. The radius scales by the rect's
/// smaller side and the centre stays far enough from the top and bottom for the whole disc to
/// fit between them, so on a landscape thumb the motif is a deliberate circle instead of a
/// shape flattened by the rect's edges; on a portrait tile nothing moves, and the disc is
/// still cut off only at the sides.
pub(super) fn tile_disc(rect: Rect, hash: u32) -> (Pos2, f32) {
    use nightjar_policy::tile::tile_disc_center;
    let [cx, cy] = tile_disc_center(hash);
    let radius = rect.width().min(rect.height()) * t::TILE_DISC_SCALE / 2.0;
    let center = pos2(
        rect.left() + rect.width() * cx,
        (rect.top() + rect.height() * cy).clamp(rect.top() + radius, rect.bottom() - radius),
    );
    (center, radius)
}

/// A game without a cover: its own gradient and disc, the same on every client; renders its title
/// inside when `show_title` is true (uncaptioned surfaces such as hero/app grids).
fn tile_shapes(ui: &Ui, out: &mut Vec<Shape>, rect: Rect, text_w: f32, r: f32, title: &str, show_title: bool) {
    use nightjar_policy::tile::{tile_pair, title_hash};
    let ctx = ui.ctx();
    let hash = title_hash(title);
    let (top, bottom) = tile_colors(tile_pair(hash));
    let fill = glass::gradient(rect, 165.0, &[(0.0, top), (1.0, bottom)]);
    glass::shaded(out, ctx, rect, r, &[], &fill);
    // The disc is cut off at the tile's sides, never near its round corners.
    let (center, radius) = tile_disc(rect, hash);
    let edge: Vec<Pos2> = (0..64)
        .map(|i| {
            let a = i as f32 / 64.0 * std::f32::consts::TAU;
            pos2((center.x + radius * a.cos()).clamp(rect.left(), rect.right()), center.y + radius * a.sin())
        })
        .collect();
    out.push(Shape::convex_polygon(edge, Color32::WHITE.gamma_multiply(t::TILE_DISC_ALPHA), Stroke::NONE));
    if !show_title {
        return;
    }
    let inset = text_w * t::TILE_INSET_SCALE;
    let room = text_w - 2.0 * inset;
    // The title in up to three lines, one step smaller before anything is cut.
    let set = |scale: f32| {
        let size = (text_w * scale).max(8.0);
        let format = egui::TextFormat {
            font_id: semibold(size),
            color: Color32::WHITE,
            line_height: Some(size * 1.08),
            extra_letter_spacing: -0.01 * size,
            ..Default::default()
        };
        let mut job = egui::text::LayoutJob::single_section(title.to_owned(), format);
        job.wrap = egui::text::TextWrapping { max_width: room, max_rows: 3, break_anywhere: false, overflow_character: Some('\u{2026}') };
        ui.painter().layout_job(job)
    };
    // A word is never cut in two: the longest sets the size when it would not fit a line.
    let measured = (text_w * t::TILE_TITLE_SCALE).max(8.0);
    let longest = title.split_whitespace().map(|word| ui.painter().layout_no_wrap(word.to_owned(), semibold(measured), Color32::WHITE).size().x).fold(0.0, f32::max);
    let fits = if longest > room { t::TILE_TITLE_SCALE * room / longest * 0.98 } else { t::TILE_TITLE_SCALE };
    let mut galley = set(fits);
    if galley.elided {
        galley = set(fits.min(t::TILE_TITLE_MIN_SCALE));
    }
    let shift = (rect.width() - text_w) / 2.0;
    out.push(Shape::galley(rect.left_top() + vec2(inset + shift, inset + shift), galley, Color32::WHITE));
}

/// A running game's mark on its cover: a green dot on a dark disc at the bottom right.
pub(super) fn running_dot(out: &mut Vec<Shape>, cover: Rect) {
    let center = cover.right_bottom() - Vec2::splat(18.0);
    out.push(Shape::circle_filled(center, 10.0, SCRIM));
    // The disc is dark in every look, so by day too the dot keeps the night's light green.
    out.push(Shape::circle_filled(center, 5.0, if look() == Look::Day { crate::theme::obsidian_ruby::NIGHT_OK } else { *OK }));
}

/// A cover outside a grid: the game page's and a List line's. It takes no focus of its own.
pub(super) fn paint_cover(ui: &Ui, image: Rect, cover_id: Id, name: &str, art: Option<&Art>, running: bool) {
    let r = if image.width() < 80.0 { t::RADIUS_TILE } else { t::RADIUS_COVER };
    let mut shapes = Vec::new();
    cover_shapes(ui, &mut shapes, image, image.width(), r, cover_id, name, art, 1.0);
    if running {
        running_dot(&mut shapes, image);
    }
    ui.painter().extend(shapes);
}

/// Delete takes the star off the focused favourite.
pub(super) fn unstar_pressed(ui: &Ui) -> bool {
    ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
}

/// What a cover says over its art.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Badge {
    None,
    Running,
    /// In the PC's library but not installed: the art dims under a "Not installed" pill.
    NotInstalled,
}

/// A game's cover, `width` wide at 2:3, its title on one line under it. Pointed at it rises a
/// little and its rim brightens; focus springs it bigger, over its neighbours, with the ring. Its
/// slot never changes size.
#[cfg(test)]
pub(super) fn poster(ui: &mut Ui, cover_id: Id, name: &str, art: Option<&Art>, badge: Badge, width: f32) -> Response {
    cover_slot(ui, cover_id, name, art, badge, None, width, true)
}

/// Like [`poster`], painting a clean edge-to-edge 2:3 cover with a vivid circular store badge
/// (`ui/store_badges.rs`), zero unfocused gray caption text below art posters, and a focus/hover
/// bottom gradient scrim revealing bold white title + Ruby play cue.
pub(super) fn poster_with_store(
    ui: &mut Ui,
    cover_id: Id,
    name: &str,
    art: Option<&Art>,
    badge: Badge,
    store_key: Option<&str>,
    width: f32,
) -> Response {
    cover_slot(ui, cover_id, name, art, badge, Some(store_key), width, false)
}

/// A cover of an app grid: no label, as its art carries its title and so does a tile. Until the art
/// comes the placeholder holds the name; a screen reader always hears it.
pub(super) fn bare_poster(ui: &mut Ui, cover_id: Id, name: &str, art: Option<&Art>, badge: Badge, width: f32) -> Response {
    cover_slot(ui, cover_id, name, art, badge, None, width, false)
}

/// A place in a grid while the list is on its way: where a cover will land, so nothing moves. Its
/// glass is the cover's own placeholder, with a soft light running down it while motion is on; a
/// `captioned` one keeps the room of the name under it, a short bar there.
pub(super) fn cover_placeholder(ui: &mut Ui, width: f32, captioned: bool) {
    let height = cover_height(width);
    let caption = if captioned { POSTER_CAPTION } else { 0.0 };
    let (slot, _) = ui.allocate_exact_size(vec2(width, height + caption), Sense::hover());
    if !ui.is_rect_visible(slot) {
        return;
    }
    let rect = Rect::from_min_size(slot.min, vec2(width, height));
    let mut shapes = Vec::new();
    cover_shapes(ui, &mut shapes, rect, width, t::RADIUS_COVER, Id::unique("cover-placeholder"), "", Some(&Art::Loading), 1.0);
    shimmer(&mut shapes, ui.ctx(), rect, t::RADIUS_COVER);
    if captioned {
        let bar = Rect::from_min_size(pos2(rect.left() + 2.0, rect.bottom() + space::S + 3.0), vec2(width * CAPTION_BAR_SHARE, CAPTION_BAR_H));
        glass::solid(&mut shapes, ui.ctx(), bar, CAPTION_BAR_H / 2.0, shade::COVER_PLACEHOLDER.get());
    }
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
    if !super::spring::motion(ctx) || high_contrast() {
        return;
    }
    let along = (ctx.input(|i| i.time) / SHIMMER_SECONDS + f64::from(rect.left() / SHIMMER_LAG_POINTS)).fract() as f32;
    let middle = shimmer_middle(along);
    let stops: Vec<f32> = [-1.0, -0.5, 0.0, 0.5, 1.0].map(|n| middle + n * SHIMMER_BAND).into_iter().filter(|s| *s > 0.0 && *s < 1.0).collect();
    let light = |p: Pos2| {
        let off = (((p.y - rect.top()) / rect.height() - middle).abs() / SHIMMER_BAND).min(1.0);
        Color32::WHITE.gamma_multiply(SHIMMER_ALPHA * (1.0 - off * off))
    };
    glass::shaded(out, ctx, rect, r, &stops, &light);
    ctx.request_repaint_after(std::time::Duration::from_secs_f32(SHIMMER_FRAME_SECONDS));
}

/// Where the light's middle is, as a share of the placeholder's height, `along` its run: from above
/// its top to below its foot, so it comes in and leaves whole.
pub(super) fn shimmer_middle(along: f32) -> f32 {
    -SHIMMER_BAND + along.clamp(0.0, 1.0) * (1.0 + 2.0 * SHIMMER_BAND)
}

/// The placeholder's words: a game's name until its art says it.
fn placeholder_title(ui: &Ui, out: &mut Vec<Shape>, rect: Rect, name: &str) {
    let inset = rect.width() * t::TILE_INSET_SCALE;
    let mut job = egui::text::LayoutJob::simple(name.to_owned(), semibold(text::LABEL), *ON_SURFACE_VARIANT, rect.width() - 2.0 * inset);
    job.wrap.max_rows = 3;
    job.wrap.overflow_character = Some('\u{2026}');
    let galley = ui.painter().layout_job(job);
    out.push(Shape::galley(rect.left_top() + Vec2::splat(inset), galley, *ON_SURFACE_VARIANT));
}

#[allow(clippy::too_many_arguments)]
fn cover_slot(
    ui: &mut Ui,
    cover_id: Id,
    name: &str,
    art: Option<&Art>,
    badge: Badge,
    store_badge: Option<Option<&str>>,
    width: f32,
    captioned: bool,
) -> Response {
    let height = cover_height(width);
    let caption = if captioned { POSTER_CAPTION } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(width, height + caption), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(("slot", cover_id)), Sense::click());
    let said = match badge {
        Badge::Running => trf("{}, running", &[&name]),
        Badge::NotInstalled => trf("{}, not installed", &[&name]),
        Badge::None => name.to_owned(),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, said.clone()));
    if !ui.is_rect_visible(rect.expand(LIFT + 6.0)) {
        return response;
    }
    let ctx = ui.ctx().clone();
    let feel = glass::feel(&ctx, &response, t::FOCUS_SCALE_COVER, t::HOVER_SCALE_COVER);
    let image = Rect::from_min_size(rect.min, vec2(width, height));
    // It rises from its foot: the name under it stays clear.
    let shown = glass::risen_rect(image, feel.scale);
    ctx.data_mut(|d| d.insert_temp(response.id.with("shown"), shown));
    let boost = if feel.hovered || feel.focused { t::HOVER_RIM_BOOST } else { 1.0 };
    let mut shapes = Vec::new();
    cover_shapes_with_title(ui, &mut shapes, shown, width, t::RADIUS_COVER, cover_id, name, art, boost, !captioned);
    if !captioned && matches!(art, Some(Art::Loading | Art::Dropped)) {
        placeholder_title(ui, &mut shapes, shown, name);
    }
    let active = feel.hovered || feel.focused;
    let has_art = matches!(art, Some(Art::Ready(_)));
    if active && !high_contrast() {
        // Crisp bottom gradient scrim on focused/hovered covers revealing bold white title + Ruby play cue.
        let scrim_grad = glass::gradient(
            shown,
            180.0,
            &[
                (0.0, Color32::TRANSPARENT),
                (0.42, Color32::TRANSPARENT),
                (0.72, Color32::from_black_alpha(132)),
                (1.0, Color32::from_black_alpha(228)),
            ],
        );
        glass::shaded(&mut shapes, &ctx, shown, t::RADIUS_COVER, &[0.42, 0.72], &scrim_grad);
        if badge == Badge::None {
            let play_pill = Rect::from_min_size(
                pos2(shown.left() + 9.0, shown.bottom() - 9.0 - 26.0),
                Vec2::splat(26.0),
            );
            shapes.push(Shape::circle_filled(
                play_pill.center() + vec2(0.0, 1.5),
                13.5,
                Color32::from_black_alpha(110),
            ));
            shapes.push(Shape::circle_filled(
                play_pill.center(),
                13.0,
                crate::theme::obsidian_ruby::RUBY_FILL,
            ));
            shapes.push(Shape::circle_stroke(
                play_pill.center(),
                12.5,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 110)),
            ));
            shapes.extend(icons::shapes(
                Icon::Play,
                Rect::from_center_size(play_pill.center() + vec2(0.9, 0.0), Vec2::splat(12.0)),
                Color32::WHITE,
            ));
        }
        // Reveal bold white game title cleanly inside the bottom scrim on focused/hovered artwork covers.
        if !captioned && has_art {
            let inset_x = 10.0;
            let room = (shown.width() - 2.0 * inset_x).max(40.0);
            let mut job = egui::text::LayoutJob::simple(
                name.to_owned(),
                semibold(13.5),
                Color32::WHITE,
                room,
            );
            job.wrap.max_rows = 2;
            job.wrap.overflow_character = Some('\u{2026}');
            let galley = ui.painter().layout_job(job);
            let bottom_clearance = 42.0;
            let title_y = (shown.bottom() - bottom_clearance - galley.size().y).max(shown.center().y);
            shapes.push(Shape::galley(pos2(shown.left() + inset_x, title_y), galley, Color32::WHITE));
        }
    }
    match badge {
        Badge::None => {}
        Badge::Running => running_dot(&mut shapes, shown),
        Badge::NotInstalled => {
            glass::solid(&mut shapes, &ctx, shown, t::RADIUS_COVER, Color32::from_black_alpha(92));
            let words = ui.painter().layout_no_wrap(tr("Not installed").to_owned(), semibold(10.5), Color32::WHITE);
            let pill_h = 22.0;
            let pill_w = (words.size().x + 14.0).min(shown.width() - 44.0);
            // Bottom-left corner stays clear of cover logotypes across the upper poster area and
            // balances horizontally with the circular store badge at bottom-right.
            let pill_y = shown.bottom() - 8.0 - pill_h;
            let pill = Rect::from_min_size(pos2(shown.left() + 8.0, pill_y), vec2(pill_w, pill_h));
            glass::solid(&mut shapes, &ctx, pill, pill_h / 2.0, Color32::from_rgba_premultiplied(12, 14, 20, 214));
            glass::rim(&mut shapes, &ctx, pill, pill_h / 2.0, 1.0, &|_| Color32::from_rgba_unmultiplied(255, 255, 255, 62));
            shapes.push(Shape::galley(pill.center() - words.size() / 2.0, words, Color32::WHITE));
        }
    }
    if let Some(store_key) = store_badge {
        let badge_sz = super::store_badges::CORNER_BADGE_SIZE;
        let dots_here = (active || super::safe_area::is_touch_device(&ctx)) && badge != Badge::Running;
        if !dots_here {
            let badge_pos = match badge {
                // Keep clear of the bottom-right running status disc.
                Badge::Running => pos2(shown.right() - 8.0 - badge_sz, shown.top() + 8.0),
                Badge::None | Badge::NotInstalled => {
                    pos2(shown.right() - 8.0 - badge_sz, shown.bottom() - 8.0 - badge_sz)
                }
            };
            let badge_rect = Rect::from_min_size(badge_pos, Vec2::splat(badge_sz));
            shapes.extend(super::store_badges::corner_badge_shapes(badge_rect, store_key));
        }
    }
    if feel.focused {
        glass::focus(&mut shapes, &ctx, shown, t::RADIUS_COVER, false);
    }
    // A cover at rest paints in its place; a raised one goes over its neighbours.
    if feel.focused {
        glass::defer_focused(ui, shapes);
    } else if (feel.scale - 1.0).abs() > 0.001 {
        glass::defer(ui, shapes);
    } else {
        ui.painter().extend(shapes);
    }
    if captioned {
        let active = response.has_focus() || response.contains_pointer();
        let color = if active { ON_SURFACE } else { ON_SURFACE_VARIANT };
        let at = Pos2::new(rect.left() + 2.0, rect.top() + height + space::S);
        let room = width - 4.0;
        let full = ui.painter().layout_no_wrap(name.to_owned(), regular(text::LABEL), *color);
        // How long the cover has had the focus: the title runs from then, for two passes.
        let since_id = response.id.with("caption-since");
        let now = ui.input(|i| i.time);
        let focused = response.has_focus();
        let since = if focused {
            now - ui.ctx().data_mut(|d| *d.get_temp_mut_or_insert_with(since_id, || now))
        } else {
            ui.ctx().data_mut(|d| d.remove::<f64>(since_id));
            0.0
        };
        // Nothing runs where nobody watches: a window in the background.
        let motion = ui.style().animation_time > 0.0 && ui.input(|i| i.focused);
        match caption_offset(full.size().x, room, focused, motion, since) {
            // A focused cover's title that does not fit runs sideways on its line, the art kept.
            Some((offset, span)) => {
                let painter = ui.painter_at(Rect::from_min_size(at, vec2(room, full.size().y)));
                painter.galley(at - vec2(offset, 0.0), full.clone(), *color);
                painter.galley(at + vec2(span - offset, 0.0), full, *color);
                // Waiting at the start, a few frames a second do; while it runs, every one.
                if offset == 0.0 {
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
                } else {
                    ui.ctx().request_repaint();
                }
            }
            None => {
                let mut job = egui::text::LayoutJob::simple_singleline(name.to_owned(), regular(text::LABEL), *color);
                job.wrap = egui::text::TextWrapping::truncate_at_width(room);
                let galley = ui.painter().layout_job(job);
                ui.painter().galley(at, galley, *color);
            }
        }
    }
    response
}

/// How far a cover's title has run sideways `time` seconds after the cover took the focus, and the
/// distance from one copy of it to the next: only while the cover has focus, motion is on and the
/// title is wider than its `room`. Each pass waits a moment at the start so the beginning can be
/// read; after two passes it stops. None draws the title cut short as usual.
pub(super) fn caption_offset(text_w: f32, room: f32, focused: bool, motion: bool, time: f64) -> Option<(f32, f32)> {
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

/// The last tile of a Home row with more games than fit: how many there are, and the way to see
/// them all.
pub(super) fn all_tile(ui: &mut Ui, count: usize, said: &str, width: f32) -> Response {
    let height = cover_height(width);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with("all-tile"), Sense::click());
    let label = trf("All {}", &[&count]);
    // "All 12" on the tile; a screen reader hears whose games: "All Steam games, 12".
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, said));
    let ctx = ui.ctx().clone();
    let feel = glass::feel(&ctx, &response, t::FOCUS_SCALE_COVER, t::HOVER_SCALE_COVER);
    let tile = glass::scaled_rect(Rect::from_min_size(rect.min, vec2(width, height)), feel.scale);
    let mut shapes = Vec::new();
    glass::group(&mut shapes, &ctx, tile, t::RADIUS_COVER, shade::TINT_GROUP_FILL.get());
    lift_shapes(&mut shapes, &ctx, tile, t::RADIUS_COVER, feel.hovered, feel.pressed);
    let ink = if feel.hovered || feel.focused { *ON_SURFACE } else { *ON_SURFACE_VARIANT };
    let words = ui.painter().layout_no_wrap(label, semibold(text::BODY), ink);
    let total = 28.0 + space::S + words.size().y;
    let top = tile.center().y - total / 2.0;
    shapes.extend(icons::shapes(Icon::Grid, Rect::from_center_size(pos2(tile.center().x, top + 14.0), Vec2::splat(28.0)), ink));
    shapes.push(Shape::galley(pos2(tile.center().x - words.size().x / 2.0, top + 28.0 + space::S), words, ink));
    if feel.focused {
        glass::focus(&mut shapes, &ctx, tile, t::RADIUS_COVER, false);
    }
    if feel.focused {
        glass::defer_focused(ui, shapes);
    } else if (feel.scale - 1.0).abs() > 0.001 {
        glass::defer(ui, shapes);
    } else {
        ui.painter().extend(shapes);
    }
    response
}

/// A card's title and subtitle: centred in `rect`, or flush left under it.
/// Draws only the rows whose vertical band intersects `ui.clip_rect()` (plus a one-row buffer and
/// sorted `pinned` row indices such as row 0 or a focused/restored off-screen row), advancing the
/// cursor accurately across skipped blocks so total height and scrollbar metrics never shift.
pub(super) fn draw_culled_rows(
    ui: &mut Ui,
    total: usize,
    row_h: f32,
    pinned: &[usize],
    mut draw: impl FnMut(&mut Ui, usize),
) {
    if total == 0 {
        return;
    }
    let gap = ui.spacing().item_spacing.y;
    let stride = (row_h + gap).max(1.0);
    let top_y = ui.cursor().top();
    let clip = ui.clip_rect().expand2(vec2(0.0, stride + LIFT));
    let first_vis = (((clip.top() - top_y) / stride).floor().max(0.0) as usize).min(total);
    let end_vis = (((clip.bottom() - top_y) / stride).ceil().max(0.0) as usize).min(total);

    let skip_rows = |ui: &mut Ui, count: usize| {
        if count > 0 {
            let height = (count as f32 * stride - gap).max(0.0);
            ui.allocate_space(vec2(1.0, height));
        }
    };

    let mut cursor = 0usize;
    for &p in pinned {
        if p < first_vis && p >= cursor && p < total {
            skip_rows(ui, p - cursor);
            ui.push_id(p, |ui| draw(ui, p));
            cursor = p + 1;
        }
    }
    if first_vis > cursor {
        skip_rows(ui, first_vis - cursor);
        cursor = first_vis;
    }
    for row in cursor..end_vis {
        ui.push_id(row, |ui| draw(ui, row));
    }
    cursor = end_vis;
    for &p in pinned {
        if p >= cursor && p < total {
            skip_rows(ui, p - cursor);
            ui.push_id(p, |ui| draw(ui, p));
            cursor = p + 1;
        }
    }
    skip_rows(ui, total.saturating_sub(cursor));
}

/// Inserts `row` into a tiny sorted pinned-row list without heap allocation.
pub(super) fn push_pinned_row(pinned: &mut Vec<usize>, row: Option<usize>) {
    let Some(row) = row else { return };
    if let Err(pos) = pinned.binary_search(&row) {
        pinned.insert(pos, row);
    }
}

/// A line of Home's List layout.
pub(super) const LIST_ROW_H: f32 = 88.0;

/// A game as a line of Home's List layout: a small cover, the title, and under it `line` (its
/// store and when it was last played).
pub(super) fn list_row(ui: &mut Ui, cover_id: Id, name: &str, line: &str, art: Option<&Art>, badge: Badge, width: f32) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(width, LIST_ROW_H), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(("list-slot", cover_id)), Sense::click());
    let said = match badge {
        Badge::Running => trf("{}, running", &[&name]),
        Badge::NotInstalled => trf("{}, not installed", &[&name]),
        Badge::None => name.to_owned(),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{said}, {line}")));
    if !ui.is_rect_visible(rect.expand(6.0)) {
        return response;
    }
    let painter = ui.painter_at(rect.expand(6.0));
    card_fill(&painter, rect, &response);
    let cover_h = LIST_ROW_H - 2.0 * space::S;
    let image = Rect::from_min_size(rect.min + vec2(space::S, space::S), vec2((cover_h * t::COVER_ASPECT).round(), cover_h));
    paint_cover(ui, image, cover_id, name, art, badge == Badge::Running);
    if badge == Badge::NotInstalled {
        ui.painter_at(image).rect_filled(image, CornerRadius::same(t::RADIUS_TILE as u8), Color32::from_black_alpha(120));
    }
    let words = Rect::from_min_max(Pos2::new(image.right() + space::M - CARD_PAD, rect.top()), rect.max);
    let inside = ui.painter_at(rect);
    card_line(&inside, words, LIST_ROW_H / 2.0 - 12.0, name, semibold(text::CARD_TITLE), *ON_SURFACE);
    let below = if badge == Badge::NotInstalled { format!("{line} · {}", tr("Not installed")) } else { line.to_owned() };
    card_line(&inside, words, LIST_ROW_H / 2.0 + 14.0, &below, regular(text::LABEL), *ON_SURFACE_VARIANT);
    if response.has_focus() {
        let mut halo = Vec::new();
        glass::focus(&mut halo, ui.ctx(), rect, f32::from(radius::PANEL), false);
        glass::defer_focused(ui, halo);
    }
    response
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

/// Asks for a cover the page needs wherever its card is, when the PC can send it. Every page asks
/// for an app's cover at the one version its PC gives it ([`Host::cover_version`]).
///
/// A cover that is here is noted as in use, so it is not given up for room while a page needs
/// it; one that was given up is asked for whether its PC is up or not, as it loads from its file.
pub(super) fn request_cover_unseen(ui: &Ui, view: &View<'_>, host: u64, app: u32, commands: &mut Vec<Command>) {
    let Some(pc) = view.hosts.get(host) else {
        return;
    };
    if let Some(Art::Ready(texture)) = pc.art.get(&(app as i32)) {
        crate::hosts::cover_used(ui.ctx(), texture);
    }
    if pc.reach != Reach::Online && !pc.art_dropped(app as i32) {
        return;
    }
    let version = pc.cover_version(app as i32);
    if pc.art_wanted(app as i32, version) {
        commands.push(Command::RequestArt { host, app: app as i32, version: version.to_owned() });
    }
}
