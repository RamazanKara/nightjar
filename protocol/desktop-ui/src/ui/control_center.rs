//! The Control Center over a live stream: a panel that floats at the right of the video (a sheet at
//! the bottom of a tall phone) with the game and one line of facts, the modules as a grid, the page
//! of the chosen module, and Return to stream and the ways out under every page.
//!
//! LB/RB, LT/RT and Ctrl+Tab step through the modules; the arrows walk the grid. What is on is ruby;
//! the chosen module is neutral, since choosing one turns nothing on.
//!
//! Night in every theme and **zero stream-time blur**: never installs a blur boundary or samples
//! `LIVE_BACKDROP`; closed, it costs the stream nothing.

use egui::{
    Color32, Context, FontId, Id, Key, Modifiers, Order, Rect, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, pos2, vec2,
};
use nightjar_policy::control_center::{self as model, Dock, Module, Placement, Surface};
use nightjar_policy::split_screen::Side;
use nightjar_policy::ui_feedback_contract::Event;
use nightjar_policy::viewport_scale::FormFactor;

use super::control_center_cards::{inks, line};
use super::design_tokens as tokens;
use super::{feedback_hook, glass, spring, transition};
use crate::glyphs::{self, Piece};
use crate::input_source::InputSource;
use crate::strings::{en, tr};
use crate::theme::{bold, high_contrast, obsidian_ruby as ob, radius, regular, semibold, text};

/// The panel's corners.
pub const RADIUS: f32 = tokens::RADIUS_SHEET;
/// Around the page inside the panel.
pub const MARGIN: f32 = super::space::L;
/// The panel is at its narrowest on the 960 × 540 TV canvas, a 1080p window at 200% included.
pub const COMPACT_BELOW: f32 = tokens::LAYOUT_TV_CANVAS_W;
/// Between the panel and the edges of the window.
const FLOAT: f32 = super::space::M;
/// The same at the bottom of a phone, whose own bar is there.
const FLOAT_BOTTOM_SHEET: f32 = super::space::XXL;
/// A window lower than this takes the compact measures: TVs and handhelds.
const COMPACT_HEIGHT: f32 = 600.0;
/// The height of a dock that stands [`close`](set_close) until its page has been drawn once and is known
/// to need more or less.
const CLOSE_HEIGHT: f32 = 640.0;
/// How much of the window the sheet takes, where `placement` gives the sheet.
const SHEET_PART: f32 = tokens::SHEET_DETENT_MEDIUM;
/// The header's words and the modules' neighbours stand this far in from the page's edges.
const HEADER_INSET: f32 = super::space::XS;
/// The modules' track: its padding, and the space between two modules.
const TRACK_PAD: f32 = super::space::XS;
const CELL_GAP: f32 = 2.0;
/// Between the page and the footer under it.
const FOOTER_GAP: f32 = super::space::L;
/// The least a page shows over a footer that stays put. With less (a big interface in a low window) the
/// footer scrolls with the page, at its end.
const LEAST_PAGE: f32 = 72.0;
/// How far from its place the panel starts when it opens.
const SLIDE: f32 = super::space::L;
/// The least room a module's name keeps at each side.
const CELL_AIR: f32 = 5.0;

/// The module's name in the chosen language.
pub fn tab_label(tab: Module) -> &'static str {
    let key = match tab {
        Module::Quick => en("Quick"),
        Module::Picture => en("Picture"),
        Module::Audio => en("Audio"),
        Module::Clips => en("Clips"),
        Module::Pc => en("PC"),
        Module::Controller => en("Controller"),
        Module::Guests => en("Guests"),
        Module::Power => en("Power"),
        Module::Split => en("Split screen"),
    };
    debug_assert_eq!(key, tab.label().en);
    tr(key)
}

/// What the Control Center keeps while a stream runs, so opening it again lands where it was left.
#[derive(Clone, Debug)]
pub struct State {
    /// The module shown.
    pub tab: Module,
    /// The control that had the focus on a module's page.
    focus: Option<Id>,
    /// The short first page and More each remember their own opener.
    primary: bool,
    other_focus: Option<Id>,
    open: bool,
    /// Focus was on the modules last frame: moving along them turns the page at once.
    on_tabs: bool,
    /// A bumper (`LB`/`RB`) or trigger (`LT`/`RT`) requested stepping forward (`true`) or back.
    step: Option<bool>,
    /// Horizontal arrow started from this page widget; keep it inside the page if focus strays
    /// into the footer on an odd-card row.
    horiz_from: Option<Id>,
    /// Where the scrolling page showed last frame, for Up and Down ([`vertical_target`]).
    page_area: Option<Rect>,
    /// Split screen: the left stick's click asked for the other side ([`SideSwitch`]).
    other_side: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tab: Module::Quick,
            focus: None,
            primary: false,
            other_focus: None,
            open: false,
            on_tabs: false,
            step: None,
            horiz_from: None,
            page_area: None,
            other_side: false,
        }
    }
}

impl State {
    /// The Control Center closed: the next frame it draws is an opening.
    pub fn closed(&mut self) {
        self.open = false;
        self.on_tabs = false;
        self.step = None;
        self.horiz_from = None;
        self.other_side = false;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Keep a separate size and scroll position for each page and input density.
    fn page_id(&self, sub_page: bool, close: bool) -> Id {
        close_id().with((self.tab.key(), sub_page, self.primary, close))
    }

    /// The first page has the same side switch and footer as More, without the module rail.
    pub fn set_primary(&mut self, ctx: &Context, primary: bool) {
        if self.primary != primary {
            self.primary = primary;
            self.on_tabs = false;
            self.horiz_from = None;
            std::mem::swap(&mut self.focus, &mut self.other_focus);
            self.restore_focus(ctx);
        }
    }

    /// A bumper (`LB`/`RB`) or trigger (`LT`/`RT`) steps to the next (`forward`) or previous module.
    pub fn request_step(&mut self, forward: bool) {
        self.step = Some(forward);
    }

    /// Split screen: a controller's left stick click shows the other side ([`SideSwitch`]).
    pub fn request_other_side(&mut self) {
        self.other_side = true;
    }

    /// Shows `module` (a hotkey, a guest who joins) and clears stale focus from the one left behind.
    pub fn select(&mut self, ctx: &Context, module: Module) {
        // An explicit shortcut starts at its action even if More last showed this module.
        self.tab = module;
        self.focus = None;
        surrender(ctx);
    }

    /// A sub-page opened by a card was left: restore focus to that card.
    pub fn restore_focus(&self, ctx: &Context) {
        surrender(ctx);
        if let Some(id) = self.focus {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }
}

fn surrender(ctx: &Context) {
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

/// A module's own focus and interaction id in the grid.
pub fn tab_id(tab: Module) -> Id {
    Id::unique(("control-center-tab", tab.key()))
}

/// Split screen's switch in the one Control Center both sides share: the sides, and which one the
/// page acts on. A click, A on it, the left stick's click or F6 changes the side in place.
#[derive(Clone, Copy, Debug)]
pub struct SideSwitch<'a> {
    /// Each side's name for the layout and what plays there (`Left`, `Racing`).
    pub sides: [(&'a str, &'a str); 2],
    /// The side the page acts on.
    pub current: Side,
}

/// A side's own focus and interaction id in the [`SideSwitch`].
pub fn side_id(side: Side) -> Id {
    Id::unique(("control-center-side", side.index()))
}

/// Where the Control Center's parts are in a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub placement: Placement,
    /// The whole panel, clear of the window's edges.
    pub panel: Rect,
    /// Header, modules, scrolling page and pinned footer, inside the panel's margin.
    pub content: Rect,
    /// Lower modules and less air, for a TV or a handheld.
    pub compact: bool,
}

/// The panel at the right edge, narrower in a narrow window; a sheet at the bottom of a tall narrow
/// one.
pub fn geometry(screen: Rect) -> Geometry {
    geometry_for(
        screen,
        FormFactor::Desktop,
        super::safe_area::SafeAreaInsets::ZERO,
        None,
    )
}

/// Draws the Control Center close or roomy from now on
/// ([`Center::close`](nightjar_policy::overlay::Center)).
pub fn set_close(ctx: &Context, close: bool) {
    ctx.data_mut(|d| d.insert_temp(close_id(), close));
}

/// Whether its rows, tiles and modules stand closer, for a mouse or a controller on a computer.
pub(crate) fn is_close(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(close_id())).unwrap_or(false)
}

fn close_id() -> Id {
    Id::unique("control-center-close")
}

/// The current page's height, also used to hit-test the video beside the dock.
fn close_height(ctx: &Context) -> Option<f32> {
    ctx.data(|d| d.get_temp(close_id().with("height")))
}

/// Fit the dock around the short first page even on a TV or a touch screen. Only a
/// [`close`](set_close) dock also shrinks the targets and fits each page inside More.
fn close_for_page(ctx: &Context, of: Id, fit: bool) {
    ctx.data_mut(|d| {
        let height = close_id().with("height");
        if fit {
            // A new page takes over the last one's height for its first frame.
            let needed = d.get_temp::<f32>(of).or_else(|| d.get_temp(height));
            d.insert_temp(height, needed.unwrap_or(CLOSE_HEIGHT));
        } else {
            d.remove::<f32>(height);
        }
    });
}

/// The panel in `area`, and its content, clear of the edges and of what the device keeps there.
fn floating(
    placement: Placement,
    area: Rect,
    width: Option<f32>,
    compact: bool,
    safe: super::safe_area::SafeAreaInsets,
) -> Geometry {
    let bottom = if placement == Placement::Sheet {
        FLOAT_BOTTOM_SHEET
    } else {
        FLOAT
    };
    let right = area.right() - FLOAT.max(safe.right);
    let left = area.left() + FLOAT.max(safe.left);
    let panel = Rect::from_min_max(
        pos2(
            width.map_or(left, |width| (right - width).max(left)),
            area.top() + FLOAT.max(safe.top),
        ),
        pos2(right, area.bottom() - bottom.max(safe.bottom)),
    );
    let (top, side) = if compact {
        (14.0, super::space::M)
    } else {
        (20.0, MARGIN)
    };
    let content = Rect::from_min_max(panel.min + vec2(side, top), panel.max - vec2(side, side));
    Geometry {
        placement,
        panel,
        content,
        compact,
    }
}

/// [`geometry`] with explicit [`FormFactor`] and [`SafeAreaInsets`] so portrait iPhones use a
/// bottom sheet and landscape iPhones/iPads keep content clear of notches and home indicators.
/// `close` ([`set_close`]): the dock is this high, as its page needs, instead of ending at the window's
/// bottom, where most pages would leave it empty. A page longer than the window scrolls.
pub fn geometry_for(
    screen: Rect,
    form: FormFactor,
    safe: super::safe_area::SafeAreaInsets,
    close: Option<f32>,
) -> Geometry {
    let placement = model::placement(form, screen.width(), screen.height());
    let compact = close.is_some() || screen.height() < COMPACT_HEIGHT;
    match placement {
        Placement::Dock => {
            // Grow smoothly from the TV width. A single pixel of rounding at 200% zoom
            // mustn't make the panel jump from 352 to 408 points over the video.
            let narrow = tokens::SIZE_CONTROL_CENTER_WIDTH_COMPACT;
            let width = (screen.width() * narrow / COMPACT_BELOW)
                .round()
                .clamp(narrow, tokens::SIZE_CONTROL_CENTER_WIDTH);
            let mut area = screen;
            if let Some(height) = close {
                let bottom = screen.top() + FLOAT.max(safe.top) + height;
                area.max.y = area.max.y.min(bottom + FLOAT.max(safe.bottom));
            }
            floating(placement, area, Some(width), compact, safe)
        }
        Placement::Sheet => {
            let height = (screen.height() * SHEET_PART).round();
            let below = FLOAT_BOTTOM_SHEET.max(safe.bottom);
            let top = screen.bottom() - below - height - FLOAT;
            floating(
                placement,
                screen.with_min_y(top.max(screen.top())),
                None,
                false,
                super::safe_area::SafeAreaInsets { top: 0.0, ..safe },
            )
        }
    }
}

/// iPhone Duo half open: the Control Center keeps to one side of the fold, the pane below it while the
/// phone stands with the picture above, else the pane at its right. `None` when flat or closed.
fn duo_geometry(
    screen: Rect,
    safe: super::safe_area::SafeAreaInsets,
    duo: super::safe_area::Duo,
) -> Option<Geometry> {
    let compact = |pane: Rect| pane.height() < COMPACT_HEIGHT;
    Some(match duo.lower_pane(screen) {
        Some(pane) => floating(
            Placement::Sheet,
            pane,
            None,
            compact(pane),
            super::safe_area::SafeAreaInsets { top: 0.0, ..safe },
        ),
        None => {
            let pane = duo.right_pane(screen)?;
            floating(
                Placement::Dock,
                pane,
                None,
                compact(pane),
                super::safe_area::SafeAreaInsets { left: 0.0, ..safe },
            )
        }
    })
}

/// What one frame of the Control Center shows around its page.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    /// The game, or the sub-page a card opened.
    pub title: &'a str,
    /// Live compact telemetry (`fps · ms · codec/HDR`), or where the sub-page belongs.
    pub line: &'a str,
    /// Optional live health indicator dot color (`[r, g, b]`) beside the telemetry line.
    pub telemetry_dot: Option<[u8; 3]>,
    /// What `nightjar_policy::control_center::surface` gave for the open dock (zero blur enforced).
    pub surface: Surface,
    /// What was used last: hints the triggers (`LT`/`RT`) or `Ctrl+Tab`.
    pub input: InputSource,
    /// A sub-page or confirmation is up: the modules make room for it until it is left.
    pub sub_page: bool,
    /// Split screen: the half of the window whose stream this Control Center acts on. It stays
    /// clear of the scrim, outlined, so it is plain which side the page is for.
    pub side: Option<Rect>,
    /// Split screen: the switch between the sides, over the modules.
    pub sides: Option<SideSwitch<'a>>,
}

/// What the user did around the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    /// A click on the video beside the panel: back to the stream.
    pub scrim_clicked: bool,
    /// Split screen: the side the switch was moved to.
    pub side: Option<Side>,
}

/// The shoulder triggers that step through the modules, as the controller in hand names them.
fn triggers(style: glyphs::Style) -> (&'static str, &'static str) {
    if style == glyphs::Style::PlayStation {
        ("L2", "R2")
    } else if style == glyphs::Style::Nintendo {
        ("ZL", "ZR")
    } else {
        ("LT", "RT")
    }
}

/// The dimmed video and the panel on it: flat, an edge only in high contrast. In split screen the
/// half the panel acts on (`side`) stays clear, outlined.
fn paint_scrim(ui: &Ui, side: Option<Rect>) {
    let screen = ui.ctx().content_rect();
    match side {
        Some(side) => {
            for rect in scrim_around(screen, side) {
                ui.painter().rect_filled(rect, 0, ob::DRAWER_SCRIM);
            }
            ui.painter().rect_stroke(
                side.shrink(1.5),
                0,
                Stroke::new(3.0, ob::RUBY_FILL),
                StrokeKind::Inside,
            );
        }
        None => {
            ui.painter().rect_filled(screen, 0, ob::DRAWER_SCRIM);
        }
    }
}

fn paint_panel(ui: &Ui, panel: Rect) {
    let ctx = ui.ctx();
    let mut shapes = Vec::new();
    if high_contrast() {
        glass::solid(&mut shapes, ctx, panel, RADIUS, ob::GLASS_SOLID_FILL);
        glass::rim(&mut shapes, ctx, panel, RADIUS, 2.0, &|_| {
            ob::GLASS_SOLID_RIM
        });
    } else {
        glass::solid(&mut shapes, ctx, panel, RADIUS, ob::DRAWER_PANEL_FILL);
    }
    ui.painter().extend(shapes);
}

/// The scrim's rectangles around `side`: the screen less the side the Control Center acts on.
fn scrim_around(screen: Rect, side: Rect) -> Vec<Rect> {
    let side = side.intersect(screen);
    [
        Rect::from_min_max(screen.min, pos2(screen.max.x, side.min.y)),
        Rect::from_min_max(pos2(screen.min.x, side.max.y), screen.max),
        Rect::from_min_max(pos2(screen.min.x, side.min.y), pos2(side.min.x, side.max.y)),
        Rect::from_min_max(pos2(side.max.x, side.min.y), pos2(screen.max.x, side.max.y)),
    ]
    .into_iter()
    .filter(|r| r.width() > 0.0 && r.height() > 0.0)
    .collect()
}

/// The game with the keys that step through the modules at its right, and the line of facts under it.
/// Answers where it ends.
fn header(ui: &mut Ui, g: &Geometry, frame: &Frame<'_>, rail: bool) -> f32 {
    /// Between the two triggers, and between them and the title.
    const HINT_GAP: f32 = 8.0;
    const DOT: f32 = 3.5;
    let (ink, quiet) = inks();
    let rect = g.content.shrink2(vec2(HEADER_INSET, 0.0));
    let title_h = if g.compact { 26.0 } else { 28.0 };
    let middle = rect.top() + title_h / 2.0;
    let hint: Vec<Vec<Piece>> = match frame.input {
        _ if !rail => Vec::new(),
        InputSource::Pad(style) => {
            let (left, right) = triggers(style);
            vec![vec![Piece::Pill(left)], vec![Piece::Pill(right)]]
        }
        InputSource::Keyboard => {
            let chord = crate::shortcuts::Chord::ctrl(crate::shortcuts::Key::Tab);
            vec![glyphs::chord(chord, false)]
        }
        InputSource::None | InputSource::Remote => Vec::new(),
    };
    let mut right = rect.right();
    for pieces in hint.iter().rev() {
        let left = right - glyphs::width(ui, pieces);
        glyphs::paint(ui, pos2(left, middle), pieces);
        right = left - HINT_GAP;
    }
    let room = (right - rect.left()).max(80.0);
    let title = line(ui, frame.title, bold(text::TITLE), ink, room);
    let at = pos2(rect.left(), middle - title.size().y / 2.0);
    ui.painter().galley(at, title, ink);

    let mut left = rect.left();
    let top = rect.top() + title_h;
    if let Some([r, g, b]) = frame.telemetry_dot {
        left += 2.0 * DOT + 6.0;
        ui.painter().circle_filled(
            pos2(rect.left() + DOT, top + 9.5),
            DOT,
            Color32::from_rgb(r, g, b),
        );
    }
    let facts = line(
        ui,
        frame.line,
        regular(text::LABEL),
        quiet,
        rect.right() - left,
    );
    let at = pos2(left, top + 9.5 - facts.size().y / 2.0);
    ui.painter().galley(at, facts, quiet);
    top + 19.0
}

/// How many modules stand in a row.
fn columns(count: usize) -> usize {
    match count {
        0..=4 => count.max(1),
        5 | 6 | 9 => 3,
        _ => 4,
    }
}

/// The height of a module.
fn cell_height(compact: bool) -> f32 {
    if compact {
        40.0
    } else {
        tokens::LAYOUT_TOUCH_MIN
    }
}

/// How high the modules' track is.
fn track_height(count: usize, compact: bool) -> f32 {
    let rows = count.div_ceil(columns(count)).max(1) as f32;
    rows * cell_height(compact) + (rows - 1.0) * CELL_GAP + 2.0 * TRACK_PAD
}

/// How high split screen's [`side_switch`] is: one row of the modules' own track.
fn side_switch_height(compact: bool) -> f32 {
    cell_height(compact) + 2.0 * TRACK_PAD
}

/// Split screen's [`SideSwitch`]: a track like the modules' with a cell for each side, the shown one
/// outlined as its half of the screen is, and the button that changes sides at the end. Returns the
/// side chosen.
fn side_switch(
    ui: &mut Ui,
    frame: &Frame<'_>,
    switch: &SideSwitch<'_>,
    bar: Rect,
    allow_focus: bool,
    asked: bool,
) -> Option<Side> {
    let ctx = ui.ctx().clone();
    let (ink, quiet) = inks();
    let high = high_contrast();
    let enabled = !frame.sub_page;
    let mut chosen = (asked && enabled).then(|| switch.current.other());
    let hint = match frame.input {
        InputSource::Pad(style) => Some(vec![Piece::Pill(left_stick_click(style))]),
        InputSource::Keyboard => Some(vec![Piece::Key("F6".to_owned())]),
        InputSource::None | InputSource::Remote => None,
    }
    .filter(|_| enabled);
    let hint_w = hint.as_ref().map_or(0.0, |pieces| {
        let w = glyphs::width(ui, pieces);
        glyphs::paint(
            ui,
            pos2(bar.right() - HEADER_INSET - w, bar.center().y),
            pieces,
        );
        w + HEADER_INSET + 8.0
    });
    let track = bar.with_max_x(bar.right() - hint_w);
    let inner = track.shrink(TRACK_PAD);
    let w = (inner.width() - CELL_GAP) / 2.0;
    let r = f32::from(radius::SMALL);
    let mut shapes = Vec::new();
    if !high {
        glass::solid(
            &mut shapes,
            &ctx,
            track,
            f32::from(radius::CONTROL),
            ob::DRAWER_RAIL_FILL,
        );
    }
    let sense = if enabled && allow_focus {
        Sense::click()
    } else {
        Sense::hover()
    };
    let mut cells = Vec::with_capacity(2);
    for side in Side::BOTH {
        let left = inner.left() + side.index() as f32 * (w + CELL_GAP);
        let cell = Rect::from_min_size(pos2(left, inner.top()), vec2(w, inner.height()));
        // A finger gets 48 points: a compact row takes what it lacks from outside the track.
        let spare = (tokens::LAYOUT_TOUCH_MIN - cell.height()).max(0.0) / 2.0;
        let hit = cell.expand2(vec2(CELL_GAP / 2.0, spare));
        let selected = side == switch.current;
        let mut response = ui
            .interact(hit, side_id(side), sense)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() && !selected {
            chosen = Some(side);
        }
        if selected {
            super::Tone::Selected.paint(&mut shapes, &ctx, cell, r);
        }
        super::lift_shapes(
            &mut shapes,
            &ctx,
            cell,
            r,
            enabled && response.hovered(),
            response.is_pointer_button_down_on(),
        );
        if selected && !high {
            // The outline its half of the screen has.
            shapes.push(egui::Shape::Rect(egui::epaint::RectShape::stroke(
                cell,
                radius::SMALL,
                Stroke::new(2.0, ob::RUBY_FILL),
                StrokeKind::Inside,
            )));
        }
        let (name, plays) = switch.sides[side.index()];
        let label = format!("{name} · {plays}");
        let lit = selected || (enabled && response.hovered()) || response.has_focus();
        let font = if high && selected { bold } else { semibold };
        let words = line(
            ui,
            &label,
            font(text::CAPTION),
            if lit { ink } else { quiet },
            (cell.width() - 16.0).max(16.0),
        );
        if words.elided {
            response = response.on_hover_text(&label);
        }
        shapes.push(egui::Shape::galley(
            cell.center() - words.size() / 2.0,
            words,
            ink,
        ));
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, selected, &label)
        });
        cells.push((cell, response));
    }
    ui.painter().extend(shapes);
    for (cell, response) in &cells {
        super::focus_ring(ui, *cell, response, radius::SMALL);
    }
    chosen
}

/// The left stick's click, as the controller in hand names it.
fn left_stick_click(style: glyphs::Style) -> &'static str {
    if style == glyphs::Style::PlayStation {
        "L3"
    } else {
        "LS"
    }
}

/// The columns' widths for names this wide (row by row, `per_row` to a row): the same for all while
/// every name fits its place, else each takes what its longest name needs of `room` and shares the
/// rest.
fn cell_widths(names: &[f32], per_row: usize, room: f32) -> Vec<f32> {
    let even = room / per_row as f32;
    let mut needs = vec![0.0f32; per_row];
    for (index, name) in names.iter().enumerate() {
        let need = &mut needs[index % per_row];
        *need = need.max(name + 2.0 * CELL_AIR);
    }
    let total: f32 = needs.iter().sum();
    if needs.iter().all(|need| *need <= even) {
        vec![even; per_row]
    } else if total <= room {
        let share = (room - total) / per_row as f32;
        needs.iter().map(|need| need + share).collect()
    } else {
        needs.iter().map(|need| need * room / total).collect()
    }
}

/// The modules in a grid of up to four to a row, on one track. The chosen one stands on a lighter
/// fill.
fn module_grid(
    ui: &mut Ui,
    state: &mut State,
    modules: &[Module],
    track: Rect,
    compact: bool,
    allow_focus: bool,
) {
    let ctx = ui.ctx().clone();
    let (ink, quiet) = inks();
    let high = high_contrast();
    let focused = ctx.memory(|m| m.focused());
    let on = modules
        .iter()
        .copied()
        .find(|tab| Some(tab_id(*tab)) == focused);
    if let Some(tab) = on.filter(|tab| *tab != state.tab) {
        if state.on_tabs {
            // Moving along the modules turns the page at once.
            state.tab = tab;
            feedback_hook::report(&ctx, Event::FocusTick);
            ctx.request_repaint();
        } else {
            // Arriving from the page lands on the chosen module and turns nothing.
            ctx.memory_mut(|m| m.request_focus(tab_id(state.tab)));
        }
    }
    state.on_tabs = on.is_some();
    if modules.is_empty() {
        return;
    }

    let per_row = columns(modules.len());
    let rows = modules.len().div_ceil(per_row);
    let height = cell_height(compact);
    let inner = track.shrink(TRACK_PAD);
    let room = inner.width() - CELL_GAP * (per_row as f32 - 1.0);
    let shown = state.tab;
    let font = |tab: Module, size: f32| -> FontId {
        if high && tab == shown {
            bold(size)
        } else {
            semibold(size)
        }
    };
    let measured = |size: f32| -> Vec<f32> {
        modules
            .iter()
            .map(|tab| {
                ui.painter()
                    .layout_no_wrap(tab_label(*tab).to_owned(), font(*tab, size), ink)
                    .size()
                    .x
            })
            .collect()
    };
    let mut size = text::LABEL;
    let mut names = measured(size);
    let fits = |names: &[f32], widths: &[f32]| {
        names
            .iter()
            .enumerate()
            .all(|(n, name)| *name <= widths[n % per_row] - 2.0 * CELL_AIR + 0.5)
    };
    let mut widths = cell_widths(&names, per_row, room);
    if !fits(&names, &widths) {
        size = text::CAPTION;
        names = measured(size);
        widths = cell_widths(&names, per_row, room);
    }

    let r = f32::from(radius::SMALL);
    let mut shapes = Vec::new();
    if !high {
        glass::solid(
            &mut shapes,
            &ctx,
            track,
            f32::from(radius::CONTROL),
            ob::DRAWER_RAIL_FILL,
        );
    }
    let mut cells = Vec::with_capacity(modules.len());
    for (index, &tab) in modules.iter().enumerate() {
        let (row, column) = (index / per_row, index % per_row);
        let left = inner.left() + widths[..column].iter().map(|w| w + CELL_GAP).sum::<f32>();
        let top = inner.top() + row as f32 * (height + CELL_GAP);
        let cell = Rect::from_min_size(pos2(left, top), vec2(widths[column], height));
        // A finger gets 48 points: a compact row takes what it lacks from outside the track.
        let spare = (tokens::LAYOUT_TOUCH_MIN - height).max(0.0);
        let up = if row == 0 { spare } else { CELL_GAP / 2.0 };
        let down = if row + 1 == rows {
            spare
        } else {
            CELL_GAP / 2.0
        };
        let hit = Rect::from_min_max(
            cell.min - vec2(CELL_GAP / 2.0, up),
            cell.max + vec2(CELL_GAP / 2.0, down),
        );
        let sense = if allow_focus {
            Sense::click()
        } else {
            Sense::hover()
        };
        let mut response = ui
            .interact(hit, tab_id(tab), sense)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() && tab != state.tab {
            state.tab = tab;
            state.focus = None;
            feedback_hook::report(&ctx, Event::Confirm);
        }
        let chosen = tab == state.tab;
        if chosen {
            super::Tone::Selected.paint(&mut shapes, &ctx, cell, r);
        }
        super::lift_shapes(
            &mut shapes,
            &ctx,
            cell,
            r,
            response.hovered(),
            response.is_pointer_button_down_on(),
        );
        let lit = chosen || response.hovered() || response.has_focus();
        let words = line(
            ui,
            tab_label(tab),
            font(tab, size),
            if lit { ink } else { quiet },
            cell.width() - 4.0,
        );
        if words.elided {
            response = response.on_hover_text(tab_label(tab));
        }
        shapes.push(egui::Shape::galley(
            cell.center() - words.size() / 2.0,
            words,
            ink,
        ));
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, tab_label(tab))
        });
        cells.push((cell, response));
    }
    ui.painter().extend(shapes);
    // Over its neighbours: the ring reaches past the module.
    for (cell, response) in &cells {
        super::focus_ring(ui, *cell, response, radius::SMALL);
    }

    // Nothing on the page took focus: the chosen module takes it so a controller always has a handle.
    if ctx.memory(|m| m.focused().is_none()) {
        ctx.memory_mut(|m| m.request_focus(tab_id(state.tab)));
        state.on_tabs = true;
    }
}

/// An arrow key pressed this frame without a pointer in play.
fn arrow(ctx: &Context) -> Option<Key> {
    ctx.input(|i| {
        if i.pointer.any_pressed() || i.pointer.any_released() {
            return None;
        }
        i.events.iter().rev().find_map(|e| match e {
            egui::Event::Key {
                key: key @ (Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight),
                pressed: true,
                modifiers,
                ..
            } if !modifiers.any() => Some(*key),
            _ => None,
        })
    })
}

/// Where its parts are in the window `ctx` draws.
fn placed(ctx: &Context) -> Geometry {
    let screen = ctx.content_rect();
    let safe = super::safe_area::safe_area(ctx);
    super::safe_area::duo(ctx)
        .and_then(|duo| duo_geometry(screen, safe, duo))
        .unwrap_or_else(|| {
            let form = super::safe_area::form_factor(ctx);
            geometry_for(screen, form, safe, close_height(ctx))
        })
}

/// What the open Control Center covers, in points; the stream shows beside it.
pub fn panel(ctx: &Context) -> Rect {
    placed(ctx).panel
}

/// One frame of the open Control Center: the dimmed video, the panel, its header and modules, the
/// scrolling page of the chosen one, and the pinned footer.
pub fn show(
    ctx: &Context,
    state: &mut State,
    dock: &Dock,
    frame: &Frame<'_>,
    page: impl FnOnce(&mut Ui, Module),
    footer: impl FnOnce(&mut Ui),
) -> Shown {
    let screen = ctx.content_rect();
    let (opening, turning) = (
        Id::unique("control-center-opening"),
        close_id().with("turn"),
    );
    if !state.open {
        state.open = true;
        transition::begin(ctx, opening);
        transition::forget(ctx, turning);
        if let Some(id) = state.focus {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }
    let mut modules: Vec<Module> = dock.pages.iter().map(|p| p.module).collect();
    if modules.is_empty() {
        modules.push(Module::Quick);
    }
    if !modules.contains(&state.tab) {
        state.tab = modules[0];
    }
    let mut step = state.step.take();
    let mut arrow = arrow(ctx);
    let mut other_side = std::mem::take(&mut state.other_side);
    if !frame.sub_page {
        if frame.sides.is_some() {
            other_side |= ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F6));
        }
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab) {
                step = Some(false);
            } else if i.consume_key(Modifiers::CTRL, Key::Tab) {
                step = Some(true);
            }
        });
        if let Some(forward) = step {
            let next = dock.step(state.tab, forward);
            if next != state.tab {
                state.tab = next;
                surrender(ctx);
                feedback_hook::report(ctx, Event::FocusTick);
            }
        }
        // Left and Right on the modules go through all of them in order, past the end of a row.
        if let Some(key @ (Key::ArrowLeft | Key::ArrowRight)) = arrow
            && ctx.memory(|m| m.focused()) == Some(tab_id(state.tab))
        {
            let next = dock.step(state.tab, key == Key::ArrowRight);
            if next != state.tab {
                state.tab = next;
                feedback_hook::report(ctx, Event::FocusTick);
            }
            ctx.memory_mut(|m| {
                m.request_focus(tab_id(next));
                // egui's own pick (end of the pass) would undo this one.
                m.move_focus(egui::FocusDirection::None);
            });
            state.on_tabs = true;
            arrow = None;
            ctx.request_repaint();
        }
    } else {
        state.on_tabs = false;
    }
    let active_tab = state.tab;
    let rail = !frame.sub_page && !state.primary;
    let close = is_close(ctx);
    let fit = close || (state.primary && !frame.sub_page);
    let this_page = state.page_id(frame.sub_page, close);
    close_for_page(ctx, this_page, fit);
    let g = placed(ctx);
    // High contrast lets nothing of the video through, not even while the panel comes in.
    let opened = if high_contrast() {
        1.0
    } else {
        transition::begun(ctx, opening)
    };
    let turned = transition::turned(ctx, turning, this_page.with(frame.title));
    // A dock that is as high as its page glides from one height to the next: only what is painted does.
    let foot = if opened < 1.0 {
        g.panel.bottom()
    } else {
        spring::glide(ctx, close_id().with("foot"), g.panel.bottom())
    };
    if opened < 1.0 {
        spring::place(ctx, close_id().with("foot"), foot);
    }
    let lift = foot - g.panel.bottom();
    let horiz_key = !frame.sub_page && matches!(arrow, Some(Key::ArrowLeft | Key::ArrowRight));
    // Up and Down go by the page's rows first, scrolled out of sight or not (`vertical_target`).
    let down = match arrow {
        Some(Key::ArrowUp) => Some(false),
        Some(Key::ArrowDown) => Some(true),
        _ => None,
    };
    if let Some(down) = down
        && let Some(page) = state.page_area
        && !ctx.text_edit_focused()
        && !egui::Popup::is_any_open(ctx)
        && let Some(focused) = ctx.memory(|m| m.focused())
        && let Some(target) = vertical_target(ctx, focused, down, page)
    {
        ctx.memory_mut(|m| {
            if let Some(id) = target {
                m.request_focus(id);
            }
            // egui's own pick (end of the pass) would undo this one.
            m.move_focus(egui::FocusDirection::None);
        });
        ctx.request_repaint();
    }
    let mut shown = Shown::default();
    let mut footer_area = Rect::NOTHING;
    let mut page_area = Rect::NOTHING;
    egui::Area::new(Id::unique("control-center"))
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_clip_rect(screen);
            shown.scrim_clicked = ui
                .interact(screen, Id::unique("control-center-scrim"), Sense::CLICK)
                .clicked();
            ui.interact(g.panel, Id::unique("control-center-panel"), Sense::CLICK);
            let slide = match g.placement {
                Placement::Dock => vec2(SLIDE, 0.0),
                Placement::Sheet => vec2(0.0, SLIDE),
            };
            let dimming = transition::Arrival::start(ui, opened, egui::Vec2::ZERO);
            paint_scrim(ui, frame.side);
            dimming.end(ui);
            let arrival = transition::Arrival::start(ui, opened, slide);
            paint_panel(ui, g.panel.with_max_y(foot));

            let mut header_bottom = header(ui, &g, frame, rail);
            let sides_rect = frame.sides.map(|_| {
                let rect = Rect::from_min_size(
                    pos2(g.content.left(), header_bottom + super::space::M),
                    vec2(g.content.width(), side_switch_height(g.compact)),
                );
                header_bottom = rect.bottom();
                rect
            });
            let track = Rect::from_min_size(
                pos2(g.content.left(), header_bottom + super::space::M),
                vec2(g.content.width(), track_height(modules.len(), g.compact)),
            );
            let page_top = super::space::M + if rail { track.bottom() } else { header_bottom };
            let footer_id = Id::unique("control-center-footer-height");
            // Until it has been drawn once: two rows of buttons.
            let two_rows = 2.0 * crate::menu_style::row_height(ui) + crate::menu_style::TILE_GAP;
            let footer_height: f32 = ctx.data(|d| d.get_temp(footer_id)).unwrap_or(two_rows);
            let footer_rect = Rect::from_min_max(
                pos2(g.content.left(), g.content.bottom() - footer_height),
                g.content.max,
            );
            // What the ring around a control at the page's edge needs.
            let ring = glass::focus_reach(ctx);
            let pinned = footer_rect.top() - FOOTER_GAP - page_top >= LEAST_PAGE;
            let page_bottom = if pinned {
                footer_rect.top() - FOOTER_GAP
            } else {
                g.content.bottom() + ring
            };
            let page_rect = Rect::from_min_max(
                pos2(g.content.left() - ring, page_top - ring),
                pos2(g.content.right() + ring, page_bottom),
            );
            let mut footer = Some(footer);
            let mut draw_footer = |ui: &mut Ui| {
                let drawn = footer.take().map(|footer| ui.scope(footer).response.rect);
                footer_area = drawn.unwrap_or(Rect::NOTHING);
            };
            page_area = page_rect;

            if let Some(from) = state.horiz_from.take()
                && pinned
                && let Some(focused) = ctx.memory(|m| m.focused())
                && focused != from
                && ctx
                    .read_response(focused)
                    .is_some_and(|r| footer_rect.intersects(r.rect))
            {
                ctx.memory_mut(|m| m.request_focus(from));
                ctx.request_repaint();
            }

            let mut page_height = None;
            let page_from = transition::Mark::here(ui);
            let turn = transition::Arrival::start(ui, turned, vec2(0.0, transition::PAGE));
            // Paint the page before the modules so the first card claims default focus on open.
            if page_rect.height() > 8.0 {
                ui.scope_builder(UiBuilder::new().max_rect(page_rect), |ui| {
                    // The bar stands in the ring's margin, so a page that scrolls is as wide as the
                    // footer under it.
                    ui.spacing_mut().scroll = egui::style::ScrollStyle {
                        foreground_color: true,
                        bar_width: ring,
                        floating_allocated_width: 0.0,
                        ..egui::style::ScrollStyle::thin()
                    };
                    let list = egui::ScrollArea::vertical()
                        .id_salt(("control-center-page", this_page))
                        // At high zoom even egui's 64-point minimum can cross into the footer.
                        .min_scrolled_height(0.0)
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            egui::Frame::new()
                                .inner_margin(egui::Margin::same(ring as i8))
                                .show(ui, |ui| {
                                    let w = ui.available_width().max(80.0);
                                    ui.set_width(w);
                                    ui.set_max_width(w);
                                    ui.spacing_mut().item_spacing.y = super::space::XS;
                                    page(ui, active_tab);
                                    if !pinned {
                                        ui.add_space(FOOTER_GAP);
                                        draw_footer(ui);
                                    }
                                    // The ordinary focus scroll brings the widget just inside
                                    // the viewport. Keep its outline and text out of the fades.
                                    if let Some(id) = ctx.memory(|m| m.focused())
                                        && let Some(r) = ctx.read_response(id)
                                        && r.gained_focus()
                                        && r.layer_id == ui.layer_id()
                                        && (!r.interact_rect.is_positive()
                                            || page_rect.contains(r.interact_rect.center()))
                                    {
                                        let room = (page_rect.height() - r.rect.height()) / 2.0;
                                        let pad = room.clamp(0.0, super::space::XL);
                                        ui.scroll_to_rect(r.rect.expand2(vec2(0.0, pad)), None);
                                    }
                                });
                        });
                    page_height = Some(list.content_size.y);
                    if !high_contrast() {
                        super::widgets::scroll_fades(ui, &list, ob::DRAWER_PANEL_FILL);
                    }
                });
            }
            turn.end(ui);
            if lift < 0.0 {
                let above = if pinned {
                    page_rect.bottom()
                } else {
                    g.panel.bottom()
                };
                page_from.to_here(ui).cut_below(ctx, above + lift);
            }
            if pinned {
                let footer_from = transition::Mark::here(ui);
                ui.scope_builder(UiBuilder::new().max_rect(footer_rect), draw_footer);
                footer_from.to_here(ui).shift(ctx, vec2(0.0, lift));
            }
            let used = footer_area.height().max(0.0);
            if (used - footer_height).abs() > 0.5 {
                ctx.data_mut(|d| d.insert_temp(footer_id, used));
                ctx.request_repaint();
            }
            if let Some(page) = page_height.filter(|_| fit) {
                // Up to the page, the page with the footer at its end or under it, and the margin.
                let page = if pinned {
                    page
                } else {
                    page - used - FOOTER_GAP
                };
                let needed = (page_rect.top() - g.panel.top())
                    + page.max(LEAST_PAGE + ring)
                    + (FOOTER_GAP + used)
                    + (g.panel.bottom() - g.content.bottom());
                let needed = needed.ceil();
                if ctx.data(|d| d.get_temp::<f32>(this_page)) != Some(needed) {
                    ctx.data_mut(|d| d.insert_temp(this_page, needed));
                    ctx.request_repaint();
                }
            }
            if rail {
                // Keep Left/Right inside the page cards from jumping diagonally up into the modules
                // (nightjar#256: on 960x540 TV viewports, a module scores closer than the next card).
                let allow_focus = state.on_tabs || !horiz_key;
                module_grid(ui, state, &modules, track, g.compact, allow_focus);
            }
            if let Some((switch, rect)) = frame.sides.as_ref().zip(sides_rect) {
                let on_switch = ctx.memory(|m| {
                    m.focused()
                        .is_some_and(|id| Side::BOTH.map(side_id).contains(&id))
                });
                let allow_focus = on_switch || !horiz_key;
                shown.side = side_switch(ui, frame, switch, rect, allow_focus, other_side);
            }
            arrival.end(ui);
            if high_contrast() {
                transition::gone(ctx);
            } else {
                transition::keep(ctx, ui.layer_id());
            }
        });

    if horiz_key
        && !state.on_tabs
        && let Some(id) = ctx.memory(|m| m.focused())
        && ctx
            .read_response(id)
            .is_some_and(|r| page_area.contains(r.rect.center()))
    {
        state.horiz_from = Some(id);
        ctx.request_repaint();
    }

    if !frame.sub_page
        && let Some(id) = ctx.memory(|m| m.focused())
    {
        let leaving = ctx
            .read_response(id)
            .is_some_and(|r| footer_area.intersects(r.rect));
        state.focus = (!leaving).then_some(id);
    }
    state.page_area = (page_area.height() > 8.0).then_some(page_area);
    shown
}

/// Where Up (`down` false) or Down goes from `focused`, by last frame's layout: Some(None) to stay,
/// None when `focused` is not the Control Center's. egui's own pick weighs a page row scrolled out
/// of sight where it is laid out, beyond the page's visible part: from the last row in sight,
/// Return to stream scored nearer than the next row; and from Return to stream that row, laid
/// out under it, scored as the way down, so Down went back into the page. Here a page row goes to
/// the page's next row, in sight or not (the page scrolls to it), and leaves the page only past
/// its first or last row; from the modules or the footer only what shows counts. Down from a module
/// goes to its page, never to the module below: that would turn the page instead of entering it.
fn vertical_target(ctx: &Context, focused: Id, down: bool, page: Rect) -> Option<Option<Id>> {
    let (from, widgets) = ctx.viewport(|v| {
        let from = *v.prev_pass.widgets.get(focused)?;
        let widgets: Vec<egui::WidgetRect> = v
            .prev_pass
            .widgets
            .get_layer(from.layer_id)
            .copied()
            .collect();
        Some((from, widgets))
    })?;
    if from.layer_id.id != Id::unique("control-center") {
        return None;
    }
    let is_module = |id: Id| Module::ALL.iter().any(|m| tab_id(*m) == id);
    let into_page = down && is_module(focused);
    // A row the page's scroll hides entirely is clipped to nothing; only the page clips.
    let in_page = |w: &egui::WidgetRect| {
        !w.interact_rect.is_positive() || page.contains(w.interact_rect.center())
    };
    let candidates = || {
        widgets
            .iter()
            .filter(|w| w.id != focused && w.visible && w.enabled && w.sense.is_focusable())
            .filter(|w| !(into_page && is_module(w.id)))
    };
    let shown_outside = || {
        candidates()
            .filter(|w| w.interact_rect.is_positive() && !in_page(w))
            .map(|w| (w.id, w.interact_rect))
    };
    Some(if in_page(&from) {
        nearest(
            from.rect,
            down,
            candidates().filter(|w| in_page(w)).map(|w| (w.id, w.rect)),
        )
        .or_else(|| nearest(from.interact_rect, down, shown_outside()))
    } else {
        let shown_in_page = candidates()
            .filter(|w| w.interact_rect.is_positive() && in_page(w))
            .map(|w| (w.id, w.interact_rect));
        nearest(
            from.interact_rect,
            down,
            shown_in_page.chain(shown_outside()),
        )
    })
}

/// The nearest of `candidates` below `from` (above it unless `down`), scored as egui scores its
/// own moves; of two equally near, the one more in line, then the left one (Disconnect before Quit
/// game under Return to stream).
fn nearest(from: Rect, down: bool, candidates: impl Iterator<Item = (Id, Rect)>) -> Option<Id> {
    // As egui: ranges that overlap by half the shorter are level.
    fn range_diff(a: egui::Rangef, b: egui::Rangef) -> f32 {
        if a.intersection(b).span() >= 0.5 * b.span().min(a.span()) {
            0.0
        } else {
            a.center() - b.center()
        }
    }
    let way = if down { 1.0 } else { -1.0 };
    candidates
        .filter_map(|(id, rect)| {
            let to = vec2(
                range_diff(rect.x_range(), from.x_range()),
                range_diff(rect.y_range(), from.y_range()),
            );
            let cos = to.normalized().y * way;
            // Within 45° of straight up or down (a NaN, for a candidate level both ways, is not).
            (cos >= std::f32::consts::FRAC_1_SQRT_2).then(|| {
                (
                    to.length() / (cos * cos),
                    (rect.center().x - from.center().x).abs(),
                    rect.left(),
                    id,
                )
            })
        })
        .min_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then(a.1.total_cmp(&b.1))
                .then(a.2.total_cmp(&b.2))
        })
        .map(|(.., id)| id)
}

#[cfg(test)]
mod tests;
