//! The Control Center's row: one solid strip low over the game with Return to stream in the middle, what is
//! switched while playing at its left, and the picture, the clipboard, More and the ways out at its right. An
//! upright phone has the same tiles on a sheet across its bottom, a phone on its side has them in reach of
//! both thumbs. Opened from the round button over the stream, the sheet drops down from the button. The
//! question before a way out takes the row's place.

use egui::{Context, Id, Rect, Ui, pos2, vec2};
use nightjar_policy::control_center::Placement;
use nightjar_policy::ui_feedback_contract::Event;
use nightjar_policy::viewport_scale::FormFactor;

use super::super::control_center_cards::inks;
use super::super::{design_tokens as tokens, feedback_hook, space};
use super::geometry::{self, Room};
use super::pill::{self, Vitals};
use super::tile::{self, Item, Look, centred, item_id};
use super::{Frame, Press, RADIUS, Shown, State, ctrl_tab, side, stage, steer, surface};
use crate::glyphs::Icon;
use crate::strings::tr;
use crate::theme::{regular, text};

/// Between two tiles, and between two surfaces.
pub(super) const GAP: f32 = space::S;
/// The strip is as wide as five tiles at each side need at most.
const STRIP_W: f32 = 1200.0;
pub(super) const TILE_H: f32 = 76.0;
/// The widest the tiles of the fuller side become.
const TILE_MOST: f32 = 104.0;
/// The least a tile measures with a pointer or a finger. A TV asks for more ([`Room::target`]).
const TILE_LEAST: f32 = 56.0;
const RESUME_W: f32 = 176.0;
const RESUME_W_COMPACT: f32 = 136.0;
/// The same in a window narrower than this, where every tile counts.
const RESUME_W_NARROW: f32 = 128.0;
const NARROW: f32 = 800.0;
/// The sheet of an upright phone: its width at most, the height of a tile and of its last row.
const SHEET_W: f32 = 480.0;
/// The same for a player who chose the compact layout.
const COMPACT_SHEET_W: f32 = 388.0;
const SHEET_TILE_H: f32 = 68.0;
/// The tiles beside each other on it, and where a name is too long for that.
const SHEET_COLUMNS: usize = 4;
const SHEET_COLUMNS_WIDE: usize = 3;
const BASE_H: f32 = 60.0;
/// The two rails of a phone on its side.
const RAIL_W: f32 = 88.0;
const RAIL_PAD: f32 = 6.0;
const RAIL_TILE_LEAST: f32 = 56.0;
const CAPSULE_H: f32 = 64.0;
/// The sizes a tile's name may take, the first that fits.
const FONTS: [f32; 2] = [13.0, 12.0];

/// What the row holds.
#[derive(Clone, Debug, Default)]
pub struct Row<'a> {
    pub compact: bool,
    pub custom: bool,
    /// At the left of Return to stream, the outermost first.
    pub left: Vec<Item<'a>>,
    /// At its right, the innermost first and the ways out last.
    pub right: Vec<Item<'a>>,
    /// The key or button that returns to the stream too.
    pub back: Option<&'a str>,
    /// Something the stream or the PC has to say that still holds.
    pub notice: Option<&'a str>,
    pub vitals: Vitals,
}

/// Where the row's parts stand.
struct Layout {
    surfaces: Vec<Rect>,
    /// The items shown, by their place in the row's own lists, and where.
    left: Vec<(usize, Rect)>,
    right: Vec<(usize, Rect)>,
    resume: Rect,
    font: f32,
    /// Where the pill stands inside a surface. `None` has it on its own, over the strip.
    pill: Option<Rect>,
}

/// The strip's padding, and the width of Return to stream on it.
fn strip_parts(room: &Room) -> (f32, f32) {
    if room.compact && room.rect.width() < NARROW {
        (space::S, RESUME_W_NARROW)
    } else if room.compact {
        (space::S, RESUME_W_COMPACT)
    } else {
        (space::M, RESUME_W)
    }
}

/// The widths of tiles that need `needs` of `room`: the same for all while every one fits, else each takes
/// what it needs and shares the rest. `None` when they do not fit.
fn widths(needs: &[f32], room: f32) -> Option<Vec<f32>> {
    if needs.is_empty() {
        return Some(Vec::new());
    }
    let count = needs.len() as f32;
    let room = room - GAP * (count - 1.0);
    let even = room / count;
    if needs.iter().all(|need| *need <= even) {
        return Some(vec![even; needs.len()]);
    }
    let spare = room - needs.iter().sum::<f32>();
    (spare >= 0.0).then(|| needs.iter().map(|need| need + spare / count).collect())
}

/// Which of `items` fit `room` points beside each other, with their widths, their names at `font`. The first
/// to yield goes first; `None` when even the ones that stay do not fit.
fn fitting(
    ui: &Ui,
    items: &[Item<'_>],
    least: f32,
    room: f32,
    font: f32,
    may_yield: bool,
) -> Option<Vec<(usize, f32)>> {
    let mut kept: Vec<usize> = (0..items.len()).collect();
    loop {
        let needs: Vec<f32> = kept
            .iter()
            .map(|at| tile::need(ui, &items[*at], font).max(least))
            .collect();
        if let Some(widths) = widths(&needs, room) {
            return Some(kept.into_iter().zip(widths).collect());
        }
        drop_one(items, &mut kept, may_yield)?;
    }
}

/// Takes out the item that yields first; `None` when none does.
fn drop_one(items: &[Item<'_>], kept: &mut Vec<usize>, may_yield: bool) -> Option<()> {
    let (place, _) = kept
        .iter()
        .enumerate()
        .filter(|(_, at)| may_yield && items[**at].yields > 0)
        .max_by_key(|(_, at)| items[**at].yields)?;
    kept.remove(place);
    Some(())
}

/// The strip, both its sides equally wide, so that Return to stream is in the middle of the window.
fn strip(ui: &Ui, room: &Room, row: &Row<'_>) -> Option<Layout> {
    let (pad, resume_w) = strip_parts(room);
    let least = if room.tv() { room.target() } else { TILE_LEAST };
    let fuller = row.left.len().max(row.right.len()) as f32;
    let fixed = 2.0 * pad + resume_w + 2.0 * GAP;
    let most = fixed + 2.0 * (fuller * TILE_MOST + (fuller - 1.0) * GAP);
    let width = room.rect.width().min(STRIP_W).min(most).floor();
    let side = (width - fixed) / 2.0;
    // Smaller names before fewer tiles.
    let (font, left, right) = [false, true].into_iter().find_map(|may_yield| {
        FONTS.into_iter().find_map(|font| {
            let fit = |items: &[Item<'_>]| fitting(ui, items, least, side, font, may_yield);
            Some((font, fit(&row.left)?, fit(&row.right)?))
        })
    })?;
    // When no pin is available, omit the empty half beside Return.
    let width = if row.custom && left.is_empty() {
        width - side - GAP
    } else {
        width
    };
    let bar = room.stand(vec2(width, TILE_H + 2.0 * pad));
    let inside = bar.shrink(pad);
    let place = |tiles: Vec<(usize, f32)>, mut x: f32| -> Vec<(usize, Rect)> {
        tiles
            .into_iter()
            .map(|(at, width)| {
                let rect = Rect::from_min_size(pos2(x, inside.top()), vec2(width, TILE_H));
                x += width + GAP;
                (at, rect)
            })
            .collect()
    };
    let resume = if row.custom && left.is_empty() {
        Rect::from_min_size(inside.min, vec2(resume_w, TILE_H))
    } else {
        Rect::from_center_size(bar.center(), vec2(resume_w, TILE_H))
    };
    Some(Layout {
        surfaces: vec![bar],
        left: place(left, inside.left()),
        right: place(right, resume.right() + GAP),
        resume,
        font,
        pill: None,
    })
}

/// The largest name size at which each of `items` fits its place.
fn font_for(ui: &Ui, items: &[&Item<'_>], width: f32) -> f32 {
    let fits = |font: &f32| {
        items
            .iter()
            .all(|item| tile::need(ui, item, *font) <= width)
    };
    FONTS.into_iter().find(fits).unwrap_or(11.0)
}

/// The sheet of an upright phone or a narrow window: how the stream stands, the tiles four to a row or three,
/// then Return to stream between the ways out.
fn sheet(ui: &Ui, room: &Room, row: &Row<'_>) -> Layout {
    let pad = space::M;
    let width = room
        .rect
        .width()
        .min(if row.compact && !room.tv() {
            COMPACT_SHEET_W
        } else {
            room.sheet_width(SHEET_W)
        })
        .floor();
    let inner = width - 2.0 * pad;
    // The ways out stand beside Return to stream; everything else is in the grid, the nearest to the thumb
    // last.
    let out = |item: &Item<'_>| matches!(item.id, "disconnect" | "close_game" | "quit_game");
    let mut grid: Vec<(bool, usize)> = (0..row.left.len())
        .rev()
        .map(|at| (true, at))
        .chain((0..row.right.len()).map(|at| (false, at)))
        .filter(|(left, at)| *left || !out(&row.right[*at]))
        .collect();
    if row.custom {
        grid[..row.left.len()].reverse();
    }
    let cell = |columns: usize| (inner - GAP * (columns as f32 - 1.0)) / columns as f32;
    let narrow = cell(SHEET_COLUMNS);
    let whole = grid.iter().all(|(left, at)| {
        let side = if *left { &row.left } else { &row.right };
        tile::fits(ui, side[*at].label, narrow)
    });
    let columns = if row.custom || row.compact {
        // Balance the two lines, as on Android. A shorter last line shares the full width.
        if grid.len() <= SHEET_COLUMNS {
            grid.len().max(1)
        } else {
            grid.len().div_ceil(2)
        }
    } else if whole {
        SHEET_COLUMNS
    } else {
        SHEET_COLUMNS_WIDE
    };
    let (rows, cell) = (grid.len().div_ceil(columns) as f32, cell(columns));
    let head = room.target();
    let base_h = BASE_H.max(head);
    let tile_h = SHEET_TILE_H
        .max(head)
        .min(((room.rect.height() - 2.0 * pad - head - GAP - base_h) / rows - GAP).max(head));
    let high = 2.0 * pad + head + rows * (tile_h + GAP) + GAP + base_h;
    let bar = room.stand(vec2(width, high.min(room.rect.height())));
    let inside = bar.shrink(pad);
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let first = inside.top() + head + GAP;
    for (place, each) in grid.iter().enumerate() {
        let (column, line) = (place % columns, place / columns);
        let cell = if row.custom || row.compact {
            let count = (grid.len() - line * columns).min(columns) as f32;
            (inner - GAP * (count - 1.0)) / count
        } else {
            cell
        };
        let min = pos2(
            inside.left() + column as f32 * (cell + GAP),
            first + line as f32 * (tile_h + GAP),
        );
        let rect = Rect::from_min_size(min, vec2(cell, tile_h));
        if each.0 { &mut left } else { &mut right }.push((each.1, rect));
    }
    let base = inside.with_min_y(inside.bottom() - base_h);
    let ways: Vec<usize> = (0..row.right.len())
        .filter(|at| out(&row.right[*at]))
        .collect();
    let mut resume = base;
    if let Some(leave) = ways.first() {
        right.push((*leave, base.with_max_x(base.left() + narrow)));
        resume.min.x += narrow + GAP;
    }
    if let Some(quit) = ways.get(1) {
        right.push((*quit, base.with_min_x(base.right() - narrow)));
        resume.max.x -= narrow + GAP;
    }
    let all: Vec<&Item<'_>> = row.left.iter().chain(&row.right).collect();
    Layout {
        surfaces: vec![bar],
        left,
        right,
        resume,
        font: font_for(ui, &all, narrow),
        pill: Some(inside.with_max_y(inside.top() + head)),
    }
}

/// Two rails at the edges of a phone on its side and Return to stream low in the middle. What is used most
/// is at the bottom, under the thumbs.
fn rails(ui: &Ui, room: &Room, row: &Row<'_>) -> Option<Layout> {
    let high = room.rect.height();
    let most = |count: usize| (high - 2.0 * RAIL_PAD + RAIL_PAD) / count as f32 - RAIL_PAD;
    let kept = |items: &[Item<'_>]| {
        let mut kept: Vec<usize> = (0..items.len()).collect();
        while most(kept.len()) < RAIL_TILE_LEAST {
            drop_one(items, &mut kept, true)?;
        }
        Some(kept)
    };
    let (left, mut right) = (kept(&row.left)?, kept(&row.right)?);
    // The ways out are out of the thumb's way, at the top.
    right.reverse();
    if row.custom {
        let count = right
            .iter()
            .take_while(|at| row.right[**at].yields == 0)
            .count();
        right[count..].reverse();
    }
    let tile_h = most(left.len().max(right.len())).min(SHEET_TILE_H);
    let rail = |kept: Vec<usize>, x: f32| {
        let count = kept.len() as f32;
        let height = count * (tile_h + RAIL_PAD) + RAIL_PAD;
        let min = pos2(x, room.rect.bottom() - height);
        let rail = Rect::from_min_size(min, vec2(RAIL_W, height));
        let tiles: Vec<(usize, Rect)> = kept
            .into_iter()
            .enumerate()
            .map(|(place, at)| {
                let y = min.y + RAIL_PAD + place as f32 * (tile_h + RAIL_PAD);
                let size = vec2(RAIL_W - 2.0 * RAIL_PAD, tile_h);
                (at, Rect::from_min_size(pos2(x + RAIL_PAD, y), size))
            })
            .collect();
        (rail, tiles)
    };
    let (left_rail, left) = rail(left, room.rect.left());
    let (right_rail, right) = rail(right, room.rect.right() - RAIL_W);
    let between = right_rail.left() - left_rail.right() - 2.0 * GAP;
    let resume_w = tile::resume_width(ui, CAPSULE_H - 2.0 * RAIL_PAD);
    let width = (resume_w + PILL_BESIDE + 3.0 * RAIL_PAD).min(between);
    let capsule = room.stand(vec2(width, CAPSULE_H));
    let inside = capsule.shrink(RAIL_PAD);
    let resume = inside.with_min_x(inside.right() - resume_w.min(inside.width()));
    let pill = inside.with_max_x(resume.left() - RAIL_PAD);
    let all: Vec<&Item<'_>> = row.left.iter().chain(&row.right).collect();
    Some(Layout {
        surfaces: vec![left_rail, right_rail, capsule],
        left,
        right,
        resume,
        font: font_for(ui, &all, RAIL_W - 2.0 * RAIL_PAD),
        pill: (pill.width() >= tokens::LAYOUT_TOUCH_MIN).then_some(pill),
    })
}

/// The room for the facts beside Return to stream on a phone on its side.
const PILL_BESIDE: f32 = 200.0;

fn layout(ui: &Ui, room: &Room, row: &Row<'_>) -> Layout {
    if room.placement == Placement::Sheet
        || room.dropped.is_some()
        || (row.compact && room.rect.height() >= 5.0 * (room.target() + GAP) + 2.0 * space::M)
    {
        return sheet(ui, room, row);
    }
    let thumbs = (room.form == FormFactor::Phone).then(|| rails(ui, room, row));
    thumbs
        .flatten()
        .or_else(|| strip(ui, room, row))
        .unwrap_or_else(|| sheet(ui, room, row))
}

/// One frame of the row over the game.
pub fn row(ctx: &Context, state: &mut State, frame: &Frame<'_>, row: &Row<'_>) -> Shown {
    if let Some(key) = steer::arrow(ctx) {
        steer::walk(ctx, key);
    }
    let step = state.step.take();
    let shown = stage(ctx, state, frame, Id::unique("row"), |ui, state, shown| {
        let room = geometry::room(ctx);
        let menu = room.keeping(notes(ui, frame, &room, row.notice));
        let plan = layout(ui, &menu, row);
        for rect in &plan.surfaces {
            surface(ui, *rect, RADIUS);
        }
        if let Some(forward) = step {
            jump(ctx, &plan, row, forward);
        }
        above(
            ui,
            state,
            frame,
            &room,
            plan.surfaces[0],
            plan.pill,
            row,
            shown,
        );
        let look = Look {
            font: plan.font,
            filled: false,
        };
        for (at, rect) in &plan.left {
            press(ui, *rect, &row.left[*at], look, shown);
        }
        let resume = tile::resume(ui, plan.resume, row.back);
        // Whoever opened the menu by mistake is one press from the game.
        if ctx.memory(|m| m.focused().is_none()) {
            resume.request_focus();
        }
        if resume.clicked() {
            shown.press = Some(Press::Resume);
        }
        for (at, rect) in &plan.right {
            press(ui, *rect, &row.right[*at], look, shown);
        }
    });
    // The keyboard's way past More: to the page that showed last.
    if ctrl_tab(ctx).is_some() {
        state.select(ctx, state.tab);
    }
    shown
}

fn press(ui: &Ui, rect: Rect, item: &Item<'_>, look: Look, shown: &mut Shown) {
    let response = tile::tile(ui, rect, item_id(item.id), item, look);
    if response.clicked() {
        response.request_focus();
        shown.press = Some(Press::Item(item.id));
    }
}

/// LT and RT on the row go from group to group: its left end, Return to stream, the picture, the ways out.
fn jump(ctx: &Context, plan: &Layout, row: &Row<'_>, forward: bool) {
    let ids: Vec<Id> = plan
        .left
        .iter()
        .map(|(at, _)| item_id(row.left[*at].id))
        .chain([item_id("close")])
        .chain(plan.right.iter().map(|(at, _)| item_id(row.right[*at].id)))
        .collect();
    let middle = plan.left.len();
    let stops = [0, middle, middle + 1, ids.len() - 1];
    let now = ctx
        .memory(|m| m.focused())
        .and_then(|id| ids.iter().position(|each| *each == id))
        .unwrap_or(middle);
    let next = if forward {
        stops.into_iter().find(|stop| *stop > now)
    } else {
        stops.into_iter().rev().find(|stop| *stop < now)
    };
    if let Some(next) = next.filter(|next| *next < ids.len()) {
        steer::go(ctx, Some(ids[next]));
        feedback_hook::report(ctx, Event::FocusTick);
    }
}

/// The height of split screen's switch over the row.
fn switch_height(room: &Room) -> f32 {
    room.target() + 2.0 * space::XS
}

/// What the switch and the `notice` need under a menu at the round button, with the gaps before them.
pub(super) fn notes(ui: &Ui, frame: &Frame<'_>, room: &Room, notice: Option<&str>) -> f32 {
    let width = room.rect.width().min(COMPACT_SHEET_W);
    let switch = frame.sides.map_or(0.0, |_| switch_height(room) + GAP);
    let notice = notice.map_or(0.0, |notice| {
        pill::notice_size(ui, room, width, notice).y + GAP
    });
    switch + notice
}

/// What stands over the row at `bar`: the pill and what helps a stream that struggles at the left, split
/// screen's switch at the right, a notice over both. With a `pill` place inside a surface it is drawn there.
/// Under a row that hangs from the round button the switch and the notice stand below it, in a low window
/// beside it.
#[allow(clippy::too_many_arguments)]
pub(super) fn above(
    ui: &Ui,
    state: &mut State,
    frame: &Frame<'_>,
    room: &Room,
    bar: Rect,
    pill: Option<Rect>,
    row: &Row<'_>,
    shown: &mut Shown,
) {
    let vitals = &row.vitals;
    let high = pill::height(room);
    let relief_w = vitals.relief().then(|| pill::relief_width(ui));
    // A phone on its side has the notes in the middle, between its rails.
    let thumbs = room.form == FormFactor::Phone
        && room.placement == Placement::Dock
        && !pill.is_some_and(|place| bar.contains_rect(place));
    // A window too low for the notes under the menu at the round button has them beside it, where there is more room.
    let at_left = bar.left() - room.rect.left() > room.rect.right() - bar.right();
    let free = if room.hangs() {
        room.rect.bottom() - bar.bottom()
    } else {
        bar.top() - room.rect.top()
    };
    let beside_menu =
        room.dropped.is_some() && notes(ui, frame, room, row.notice) > free.max(0.0) + 0.5;
    let area = if thumbs && pill.is_some() {
        let beside = RAIL_W + GAP;
        let between = room.rect.shrink2(vec2(beside, 0.0));
        between.with_max_y(room.rect.bottom() - CAPSULE_H - GAP)
    } else if beside_menu {
        let area = bar.with_max_y(room.rect.bottom());
        if at_left {
            area.with_min_x(room.rect.left()).with_max_x(bar.left() - GAP)
        } else {
            area.with_min_x(bar.right() + GAP).with_max_x(room.rect.right())
        }
    } else if room.hangs() {
        bar.with_min_y(bar.bottom() + GAP)
            .with_max_y(room.rect.bottom())
    } else {
        bar.with_min_y(room.rect.top()).with_max_y(bar.top() - GAP)
    };
    let down = beside_menu || room.hangs();
    let mut line = if down {
        area.top()
    } else {
        area.bottom()
    };
    let mut used = area.left();
    match pill {
        Some(place) if !thumbs && relief_w.is_some() => {
            // The sheet gives the help the room of the facts, and of the word where it has to.
            let word_w = pill::least_width(ui, vitals);
            let most = place.width() - GAP - word_w;
            let width = relief_w
                .unwrap_or(0.0)
                .min(most.max(pill::relief_least(ui)));
            let help = place.with_min_x(place.right() - width);
            let rest = place.with_max_x(help.left() - GAP);
            let word = rest.width() >= word_w;
            shown.note(pill::within(ui, rest, frame, vitals, word));
            shown.note(pill::relief(ui, help, false));
        }
        Some(place) => {
            let word = !thumbs;
            shown.note(pill::within(ui, place, frame, vitals, word));
            if let Some(width) = relief_w {
                let left = area.center().x - width / 2.0;
                let help = Rect::from_min_size(pos2(left, line - high), vec2(width, high));
                shown.note(pill::relief(ui, help, true));
                line = help.top() - GAP;
            }
        }
        None => {
            // The pill keeps its word beside the help.
            let most = area.width() - GAP - pill::least_width(ui, vitals);
            let relief_w = relief_w.map(|width| width.min(most));
            let help = relief_w.map_or(0.0, |width| width + GAP);
            let at = pos2(area.left(), line);
            let (rect, pressed) = pill::own(ui, room, at, area.width() - help, frame, vitals);
            shown.note(pressed);
            used = rect.right() + GAP;
            if let Some(width) = relief_w {
                let help = Rect::from_min_size(pos2(used, rect.top()), vec2(width, high));
                shown.note(pill::relief(ui, help, true));
                used = help.right() + GAP;
            }
            line = rect.top() - GAP;
        }
    }
    if let Some(switch) = &frame.sides {
        let asked = std::mem::take(&mut state.other_side);
        let width = SWITCH_W.min(area.width());
        let beside = pill.is_none() && area.right() - used >= width;
        let bottom = if beside { area.bottom() } else { line };
        let size = vec2(width, switch_height(room));
        let top = if down { line } else { bottom - size.y };
        let rect = Rect::from_min_size(pos2(area.right() - width, top), size);
        surface(
            ui,
            rect,
            crate::theme::plugin_metrics::surface(tokens::RADIUS_TILE),
        );
        let track = rect.shrink(space::XS);
        if let Some(side) = side::side_switch(ui, frame, switch, track, asked) {
            shown.side = Some(side);
        }
        line = if down {
            rect.bottom() + GAP
        } else {
            line.min(rect.top() - GAP)
        };
    }
    if let Some(notice) = row.notice {
        let over = if down {
            // As high as it is, so that its top is there.
            let high = pill::notice_size(ui, room, area.width(), notice).y;
            area.with_min_y(line).with_max_y(line + high)
        } else {
            area.with_max_y(line)
        };
        let align = if thumbs {
            egui::Align::Center
        } else if beside_menu && at_left {
            egui::Align::Max
        } else {
            egui::Align::Min
        };
        shown.note(pill::notice(ui, room, over, align, notice));
    }
}

/// How wide split screen's switch is over the row.
const SWITCH_W: f32 = 380.0;

/// A question before something that ends the stream or the game.
#[derive(Clone, Copy, Debug)]
pub struct Ask<'a> {
    pub question: &'a str,
    /// What goes on.
    pub yes: &'a str,
    pub icon: Icon,
    /// The key or button that goes back without doing it.
    pub back: Option<&'a str>,
}

/// What was answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    /// Back to where it was asked.
    No,
    /// Back to the game, which nothing happened to.
    Resume,
}

/// The question in the row's place. Return to stream has the focus, so that a button pressed twice never ends
/// the game.
pub fn question(
    ctx: &Context,
    state: &mut State,
    frame: &Frame<'_>,
    ask: &Ask<'_>,
) -> (Shown, Option<Answer>) {
    if let Some(key) = steer::arrow(ctx) {
        steer::walk(ctx, key);
    }
    state.step = None;
    let mut answer = None;
    let frame = Frame {
        sub_page: true,
        ..*frame
    };
    let shown = stage(ctx, state, &frame, Id::unique("question"), |ui, _, _| {
        let room = geometry::room(ctx);
        let most = room.sheet_width(920.0);
        const WORDS_LEAST: f32 = 200.0;
        let (pad, resume_w) = strip_parts(&room);
        let cell = 92.0f32.max(room.target());
        let width = room.rect.width().min(most).floor();
        let inner = width - 2.0 * pad;
        let (ink, _) = inks();
        let beside = inner - 2.0 * cell - resume_w - 5.0 * GAP - space::M;
        let one = beside >= WORDS_LEAST;
        let words = centred(
            ui,
            ask.question,
            regular(text::CONTROL),
            ink,
            if one { beside } else { inner - 2.0 * space::S },
            8,
        );
        let high = if one {
            TILE_H.max(words.size().y)
        } else {
            TILE_H + space::L + words.size().y
        };
        let bar = room.stand(vec2(width, (high + 2.0 * pad).ceil()));
        surface(ui, bar, RADIUS);
        let inside = bar.shrink(pad);
        let last = inside.with_min_y(inside.bottom() - TILE_H);
        let last = if one {
            Rect::from_center_size(inside.center(), vec2(inner, TILE_H))
        } else {
            last
        };
        let back = last.with_max_x(last.left() + cell);
        let yes = last.with_min_x(last.right() - cell);
        let resume = if one {
            // What ends the game keeps its distance from what has the focus.
            let right = yes.left() - 2.0 * GAP;
            last.with_max_x(right).with_min_x(right - resume_w)
        } else {
            last.with_min_x(back.right() + GAP)
                .with_max_x(yes.left() - GAP)
        };
        let middle = if one {
            let between = back.right()..=resume.left();
            let x = (between.start() + between.end()) / 2.0;
            pos2(x, inside.center().y - words.size().y / 2.0)
        } else {
            pos2(inside.center().x, inside.top())
        };
        ui.painter().galley(middle, words, ink);
        let cancel = Item {
            cap: ask.back,
            ..Item::new("cancel", Icon::Back, tr("Cancel"))
        };
        let go = Item {
            danger: true,
            ..Item::new("confirm", ask.icon, ask.yes)
        };
        let look = Look {
            font: font_for(ui, &[&cancel, &go], cell),
            filled: true,
        };
        if tile::tile(ui, back, item_id(cancel.id), &cancel, look).clicked() {
            answer = Some(Answer::No);
        }
        // Asked for before it is drawn, so the question's first frame shows where the focus is.
        if ctx.memory(|m| m.focused().is_none()) {
            ctx.memory_mut(|m| m.request_focus(item_id("close")));
        }
        if tile::resume(ui, resume, None).clicked() {
            answer = Some(Answer::Resume);
        }
        if tile::tile(ui, yes, item_id(go.id), &go, look).clicked() {
            answer = Some(Answer::Yes);
        }
    });
    if shown.scrim_clicked {
        answer = Some(Answer::Resume);
    }
    (shown, answer)
}
