//! The Control Center over a live stream: one solid row low over the game ([`row`]) with Return to stream in
//! its middle, a pill over it that says how the stream stands, a line that tunes the picture while the game
//! shows what it does ([`line`]), and at the right a panel with everything else under More ([`page`]).
//! Opened with the round button over the stream, all of it drops down from that button ([`State::drop_from`]),
//! but on a phone, where it stands where it always does.
//!
//! The game stays as bright as it is: nothing dims it, so every surface is solid and carries its own
//! contrast. Up, Down, Left and Right walk every surface; LT/RT and Ctrl+Tab go from group to group. What is
//! on is ruby.
//!
//! Night in every theme and **zero stream-time blur**: never installs a blur boundary or samples
//! `LIVE_BACKDROP`; closed, it costs the stream nothing.

use egui::{
    Color32, Context, Id, Key, Modifiers, Order, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, pos2, vec2,
};
use nightjar_policy::control_center::{Dock, Module, Surface};
use nightjar_policy::split_screen::Side;
use nightjar_policy::ui_feedback_contract::Event;
use nightjar_policy::viewport_scale::FormFactor;

use super::control_center_cards::{inks, line as one_line, lines};
use super::design_tokens as tokens;
use super::{feedback_hook, glass, safe_area, spring, transition};
use crate::glyphs::{self, Piece};
use crate::input_source::InputSource;
use crate::strings::tr;
use crate::theme::{bold, high_contrast, obsidian_ruby as ob, regular, text};

mod geometry;
mod line;
mod modules;
mod pill;
mod row;
mod side;
mod steer;
mod tile;

pub use geometry::{Geometry, geometry, geometry_for};
pub use line::{Scale, Tuning, Value, line, scale, values};
pub use modules::{Opened, SETTINGS, grid, tab_id, tab_label};
pub use pill::Vitals;
pub use row::{Answer, Ask, Row, question, row};
pub use side::{SideSwitch, side_id};
pub use tile::{Item, item_id};

/// The corners of the row and of a page's panel.
pub const RADIUS: f32 = tokens::RADIUS_SHEET;
/// The header's words stand this far in from the page's edges.
const HEADER_INSET: f32 = super::space::XS;
/// Between the page and the footer under it.
const FOOTER_GAP: f32 = super::space::L;
/// The least a page shows over a footer that stays put. With less (a big interface in a low window) the
/// footer scrolls with the page, at its end.
const LEAST_PAGE: f32 = 72.0;
/// How far under its place a surface starts when it comes up.
const RISE: f32 = super::space::M;

/// What the Control Center shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Row,
    /// The picture's settings in the row's place.
    Tune,
    /// Everything else, by module.
    More,
    /// The page of [`State::tab`].
    Module,
}

/// What the Control Center keeps while a stream runs.
#[derive(Clone, Debug)]
pub struct State {
    /// The module whose page shows, or showed last.
    pub tab: Module,
    view: View,
    /// More led to the module's page: Back returns there, else to the row.
    from_more: bool,
    /// The setting the tuning line shows.
    setting: usize,
    /// The control that had the focus on each [`View`].
    focus: [Option<Id>; 4],
    open: bool,
    /// A trigger (`LT`/`RT`) asked for the next group, setting or module (`true`) or the one before.
    step: Option<bool>,
    /// A button asked the tuning line to take back what it changed.
    undo: bool,
    /// Horizontal arrow started from this page widget; it stays in its row if egui's pick leaves it.
    horiz_from: Option<Id>,
    /// Where the scrolling page showed last frame, for the arrows.
    page_area: Option<Rect>,
    /// Split screen: the left stick's click asked for the other side ([`SideSwitch`]).
    other_side: bool,
    /// The surfaces are still coming up.
    arriving: bool,
    /// The round button over the stream that opened it, while it is open.
    button: Option<Rect>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            tab: Module::Quick,
            view: View::Row,
            from_more: false,
            setting: 0,
            focus: [None; 4],
            open: false,
            step: None,
            undo: false,
            horiz_from: None,
            page_area: None,
            other_side: false,
            arriving: false,
            button: None,
        }
    }
}

impl State {
    /// The Control Center closed: the next frame it draws is an opening, with the row and Return to stream.
    pub fn closed(&mut self) {
        *self = Self {
            tab: self.tab,
            setting: self.setting,
            ..Self::default()
        };
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn view(&self) -> View {
        self.view
    }

    /// The round button at `button` opened it: until it closes, everything drops down from there. Called
    /// again when the button's place changes. A phone leaves everything in its usual place.
    pub fn drop_from(&mut self, button: Rect) {
        self.button = Some(button);
    }

    /// Whether the round button opened it.
    pub fn dropped(&self) -> bool {
        self.button.is_some()
    }

    /// Shows `view` from the next frame on, with the focus where it was left there.
    pub fn go(&mut self, ctx: &Context, view: View) {
        if self.view != view {
            if view == View::Module {
                self.from_more = self.view == View::More;
            }
            self.view = view;
            self.horiz_from = None;
            self.restore_focus(ctx);
        }
    }

    /// One step back: from a module's page to what led there, from anything else to the row. False on the
    /// row, where Back returns to the stream.
    pub fn back(&mut self, ctx: &Context) -> bool {
        let to = match self.view {
            View::Row => return false,
            View::Module if self.from_more => View::More,
            _ => View::Row,
        };
        self.focus[self.view as usize] = None;
        self.go(ctx, to);
        true
    }

    /// Keep a separate size and scroll position for each page and input density.
    fn page_id(&self, sub_page: bool, close: bool) -> Id {
        close_id().with((self.tab.key(), sub_page, self.view == View::More, close))
    }

    /// A trigger (`LT`/`RT`) goes to the next (`forward`) or previous group, setting or module.
    pub fn request_step(&mut self, forward: bool) {
        self.step = Some(forward);
    }

    /// The button at the controller's left takes back what the tuning line changed.
    pub fn request_undo(&mut self) {
        self.undo = true;
    }

    /// Split screen: a controller's left stick click shows the other side ([`SideSwitch`]).
    pub fn request_other_side(&mut self) {
        self.other_side = true;
    }

    /// Shows the page of `module` (a hotkey, a guest who joins) and clears stale focus from the one left
    /// behind.
    pub fn select(&mut self, ctx: &Context, module: Module) {
        self.tab = module;
        // An explicit shortcut starts at its action even if More last showed this module.
        self.focus[View::Module as usize] = None;
        self.go(ctx, View::Module);
        surrender(ctx);
    }

    /// A sub-page opened by a card was left: restore focus to that card.
    pub fn restore_focus(&self, ctx: &Context) {
        surrender(ctx);
        if let Some(id) = self.focus[self.view as usize] {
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

/// Draws the Control Center close or roomy from now on
/// ([`Center::close`](nightjar_policy::overlay::Center)).
pub fn set_close(ctx: &Context, close: bool) {
    ctx.data_mut(|d| d.insert_temp(close_id(), close));
}

/// Whether its rows and cards stand closer, for a mouse or a controller on a computer.
pub(crate) fn is_close(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(close_id())).unwrap_or(false)
}

fn close_id() -> Id {
    Id::unique("control-center-close")
}

/// How high the panel of the page `of` was when it was drawn last. A new page takes over the last one's
/// height for its first frame.
fn page_height(ctx: &Context, of: Id) -> Option<f32> {
    ctx.data(|d| {
        d.get_temp(of)
            .or_else(|| d.get_temp(close_id().with("height")))
    })
}

fn keep_page_height(ctx: &Context, of: Id, height: f32) {
    if ctx.data(|d| d.get_temp::<f32>(of)) != Some(height) {
        ctx.data_mut(|d| {
            d.insert_temp(of, height);
            d.insert_temp(close_id().with("height"), height);
        });
        ctx.request_repaint();
    }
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
    /// A sub-page or confirmation is up: the triggers and the switch between the sides wait until it is left.
    pub sub_page: bool,
    /// Split screen: the half of the window whose stream this Control Center acts on. It is outlined, so it
    /// is plain which side the page is for.
    pub side: Option<Rect>,
    /// Split screen: the switch between the sides.
    pub sides: Option<SideSwitch<'a>>,
}

/// What was pressed around a page, on the row or on the tuning line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    /// Return to stream.
    Resume,
    /// One step back: Back over a page, Done on the tuning line.
    Back,
    /// A tile of the row, by its id.
    Item(&'static str),
    /// The pill: the diagnostics.
    Health,
    /// Leave the bitrate to Nightjar.
    AutoBitrate,
    /// The notice over the row: where it can be answered.
    Notice,
    /// Take back what the tuning line changed.
    Undo,
}

/// What the user did in one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    /// A click on the video beside the surfaces: back to the stream.
    pub scrim_clicked: bool,
    /// Split screen: the side the switch was moved to.
    pub side: Option<Side>,
    pub press: Option<Press>,
}

impl Shown {
    fn note(&mut self, press: Option<Press>) {
        self.press = press.or(self.press);
    }
}

/// The shoulder triggers that step through the groups, as the controller in hand names them.
fn triggers(style: glyphs::Style) -> (&'static str, &'static str) {
    if style == glyphs::Style::PlayStation {
        ("L2", "R2")
    } else if style == glyphs::Style::Nintendo {
        ("ZL", "ZR")
    } else {
        ("LT", "RT")
    }
}

/// The layer everything of the Control Center is on.
fn area_id() -> Id {
    Id::unique("control-center")
}

fn covered_id() -> Id {
    area_id().with("covered")
}

/// A solid surface over the game: whatever is under it, its words read the same. It takes the clicks that
/// miss its controls.
fn surface(ui: &Ui, rect: Rect, corner: f32) {
    cover(ui, rect);
    paint_surface(ui, rect, corner);
}

/// `rect` is the Control Center's, not the stream's.
fn cover(ui: &Ui, rect: Rect) {
    let ctx = ui.ctx();
    ui.interact(
        rect,
        area_id().with(("surface", rect.min.x as i32, rect.min.y as i32)),
        Sense::CLICK,
    );
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Rect>>(covered_id())
            .push(rect);
    });
}

fn paint_surface(ui: &Ui, rect: Rect, corner: f32) {
    let corner = crate::theme::plugin::corner(corner).min(rect.height() * 0.5);
    let (ctx, mut shapes) = (ui.ctx(), Vec::new());
    if high_contrast() {
        glass::solid(&mut shapes, ctx, rect, corner, ob::GLASS_SOLID_FILL);
        glass::rim(&mut shapes, ctx, rect, corner, 2.0, &|_| {
            ob::GLASS_SOLID_RIM
        });
    } else {
        glass::solid(
            &mut shapes,
            ctx,
            rect,
            corner,
            crate::theme::plugin::ink(ob::DRAWER_PANEL_FILL, crate::theme::SURFACE),
        );
        // Nothing dims a dark scene around it: the edge says where it ends.
        glass::rim(&mut shapes, ctx, rect, corner, 1.0, &|_| {
            crate::theme::plugin::ink(ob::DRAWER_PANEL_RIM, crate::theme::OUTLINE_VARIANT)
        });
    }
    ui.painter().extend(shapes);
}

/// Whether the open Control Center covers the point `at`; the stream shows everywhere else.
pub fn covers(ctx: &Context, at: Pos2) -> bool {
    ctx.data(|d| d.get_temp::<Vec<Rect>>(covered_id()))
        .is_some_and(|rects| rects.iter().any(|rect| rect.contains(at)))
}

/// One frame of the open Control Center: `draw` puts its surfaces over the game. `key` tells apart what takes
/// each other's place.
fn stage(
    ctx: &Context,
    state: &mut State,
    frame: &Frame<'_>,
    key: Id,
    draw: impl FnOnce(&mut Ui, &mut State, &mut Shown),
) -> Shown {
    let _appearance = crate::theme::plugin::control_center();
    let screen = ctx.content_rect();
    let (opening, turning) = (area_id().with("opening"), area_id().with("turn"));
    if !state.open {
        state.open = true;
        // Whatever had the focus before is not on it.
        if state.focus[state.view as usize].is_none() {
            surrender(ctx);
        }
        transition::begin(ctx, opening);
        transition::forget(ctx, turning);
    }
    if frame.sides.is_some() && !frame.sub_page {
        state.other_side |= ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F6));
    } else {
        state.other_side = false;
    }
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Rect>>(covered_id()).clear();
    });
    if safe_area::form_factor(ctx) == FormFactor::Phone {
        state.button = None;
    }
    geometry::drop_from(ctx, state.button);
    let rise = if geometry::room(ctx).hangs() {
        -RISE
    } else {
        RISE
    };
    let turned = transition::turned(ctx, turning, key);
    let along = if high_contrast() {
        // High contrast lets nothing of the video through, not even while something comes in.
        1.0
    } else {
        transition::begun(ctx, opening).min(turned)
    };
    state.arriving = along < 1.0;
    let mut shown = Shown::default();
    egui::Area::new(area_id())
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_clip_rect(screen);
            shown.scrim_clicked = ui
                .interact(screen, area_id().with("beside"), Sense::CLICK)
                .clicked();
            if let Some(side) = frame.side {
                let stroke = Stroke::new(
                    3.0,
                    crate::theme::plugin::ink(ob::RUBY_FILL, crate::theme::MOON),
                );
                let edge = side.shrink(1.5);
                ui.painter()
                    .rect_stroke(edge, 0, stroke, StrokeKind::Inside);
            }
            // Beside the surfaces as everything else: a press on it closes them again.
            if let Some(button) = state.button {
                super::stream_hud::paint_orb(ui.painter(), button, true);
            }
            let arrival = transition::Arrival::start(ui, along, vec2(0.0, rise));
            draw(ui, state, &mut shown);
            arrival.end(ui);
            if high_contrast() {
                transition::gone(ctx);
            } else {
                transition::keep(ctx, ui.layer_id());
            }
        });
    if !frame.sub_page
        && let Some(id) = ctx.memory(|m| m.focused())
    {
        state.focus[state.view as usize] = Some(id);
    }
    shown
}

/// The page's name with the line of facts under it. With `ways` it stands between Back and Return to stream.
/// Answers where it ends.
fn header(
    ui: &Ui,
    g: &Geometry,
    frame: &Frame<'_>,
    ways: Option<Option<&str>>,
    shown: &mut Shown,
) -> f32 {
    /// Between the parts of the header, and between the two triggers.
    const GAP: f32 = super::space::S;
    const KEYS_GAP: f32 = 3.0;
    const DOT: f32 = 3.5;
    const DOT_ROOM: f32 = 13.0;
    let (ink, quiet) = inks();
    let room = geometry::room(ui.ctx());
    let mut rect = g.content.shrink2(vec2(HEADER_INSET, 0.0));
    let high = if ways.is_some() { room.target() } else { 47.0 };
    rect.max.y = rect.top() + high;
    let title = |width: f32| one_line(ui, frame.title, bold(text::TITLE), ink, width);
    if let Some(back) = ways {
        rect = rect.expand2(vec2(HEADER_INSET, 0.0));
        let at = rect.with_max_x(rect.left() + high);
        let said = match back {
            Some(back) => format!("{}, {back}", tr("Back")),
            None => tr("Back").to_owned(),
        };
        if tile::icon_button(ui, at, back_id(), glyphs::Icon::Back, &said).clicked() {
            shown.press = Some(Press::Back);
        }
        // The ring around Back stays clear of the name.
        rect.min.x = at.right() + super::space::M;
        let wanted = title(f32::INFINITY).size().x;
        let words = tile::resume_width(ui, high).max(high);
        let beside = rect.width() - GAP - words;
        // A long name is written smaller, in two lines, before Return to stream loses its own.
        let smaller = || {
            let font = bold(text::CONTROL);
            tile::narrowest(ui, frame.title, &font) <= beside
                && !lines(ui, frame.title, font, ink, beside, 2).elided
        };
        let wide = beside >= wanted || smaller();
        let width = if wide { words } else { high };
        let resume = rect.with_min_x(rect.right() - width);
        rect.max.x = resume.left() - GAP;
        if tile::resume(ui, resume, None).clicked() {
            shown.press = Some(Press::Resume);
        }
        let hint = match frame.input {
            _ if frame.sub_page => Vec::new(),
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
        if !hint.is_empty() {
            let widths = hint.iter().map(|keys| glyphs::width(ui, keys));
            let width = widths.map(|keys| keys + KEYS_GAP).sum::<f32>() - KEYS_GAP;
            // The first fact stays beside them, whole.
            let fact = frame.line.split(" · ").next().unwrap_or_default();
            let fact = one_line(ui, fact, regular(text::LABEL), quiet, f32::INFINITY);
            let least = wanted.max(DOT_ROOM + fact.size().x);
            if rect.width() >= least + GAP + width {
                let mut at = pos2(rect.right() - width, rect.center().y);
                rect.max.x = at.x - GAP;
                for keys in &hint {
                    glyphs::paint(ui, at, keys);
                    at.x += glyphs::width(ui, keys) + KEYS_GAP;
                }
            }
        }
    }
    let mut name = title(rect.width());
    let mut facts_left = rect.left()
        + if frame.telemetry_dot.is_some() {
            DOT_ROOM
        } else {
            0.0
        };
    let mut facts = Some(frame.line)
        .filter(|line| !line.is_empty())
        .and_then(|line| {
            // What has no room is left out as a whole, the last fact first.
            let (width, mut line) = (rect.right() - facts_left, line);
            loop {
                let facts = one_line(ui, line, regular(text::LABEL), quiet, width);
                match line.rfind(" · ") {
                    _ if !facts.elided => break Some(facts),
                    Some(at) => line = &line[..at],
                    // A number that is cut says something else; a game's name does not.
                    None => break frame.telemetry_dot.is_none().then_some(facts),
                }
            }
        });
    if name.elided {
        name = lines(ui, frame.title, bold(text::CONTROL), ink, rect.width(), 2);
        if name.rows.len() > 1 {
            facts = None;
        }
    }
    let facts_h = facts.as_ref().map_or(0.0, |facts| facts.size().y);
    let top = rect.center().y - (name.size().y + facts_h) / 2.0;
    let under = top + name.size().y;
    ui.painter().galley(pos2(rect.left(), top), name, ink);
    if let Some(facts) = facts {
        if let Some([r, g, b]) = frame.telemetry_dot {
            let at = pos2(rect.left() + DOT, under + facts_h / 2.0);
            let color = Color32::from_rgb(r, g, b);
            ui.painter().circle_filled(at, DOT, color);
        } else {
            facts_left = rect.left();
        }
        ui.painter().galley(pos2(facts_left, under), facts, quiet);
    }
    g.content.top() + high
}

fn back_id() -> Id {
    Id::unique("control-center-back")
}

/// One frame of a page's panel: More's grid, the page of a module, or one a card opened. Its header has Back
/// (`back` is the key or button for it) and Return to stream.
pub fn page(
    ctx: &Context,
    state: &mut State,
    dock: &Dock,
    frame: &Frame<'_>,
    back: Option<&str>,
    page: impl FnOnce(&mut Ui, Module),
) -> Shown {
    panel(ctx, state, dock, frame, Some(back), page, |_| {})
}

/// One frame of a page that brings its own way back, or has it in the `footer` pinned under it.
pub fn show(
    ctx: &Context,
    state: &mut State,
    dock: &Dock,
    frame: &Frame<'_>,
    page: impl FnOnce(&mut Ui, Module),
    footer: impl FnOnce(&mut Ui),
) -> Shown {
    panel(ctx, state, dock, frame, None, page, footer)
}

/// Ctrl+Tab asks for the next group (`true`), Ctrl+Shift+Tab for the one before.
fn ctrl_tab(ctx: &Context) -> Option<bool> {
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab) {
            Some(false)
        } else {
            i.consume_key(Modifiers::CTRL, Key::Tab).then_some(true)
        }
    })
}

/// LT, RT and Ctrl+Tab: through the tiles of More, or from module to module.
fn step_page(ctx: &Context, state: &mut State, modules: &[Module]) {
    let Some(forward) = ctrl_tab(ctx).or(state.step.take()) else {
        return;
    };
    let shown = if state.view == View::More {
        let focused = ctx.memory(|m| m.focused());
        modules.iter().position(|tab| Some(tab_id(*tab)) == focused)
    } else {
        modules.iter().position(|tab| *tab == state.tab)
    };
    let next = match shown {
        None => 0,
        Some(at) if forward => (at + 1).min(modules.len() - 1),
        Some(at) => at.saturating_sub(1),
    };
    if shown == Some(next) {
        return;
    }
    if state.view == View::More {
        steer::go(ctx, Some(tab_id(modules[next])));
    } else {
        state.tab = modules[next];
        state.focus[View::Module as usize] = None;
        surrender(ctx);
    }
    feedback_hook::report(ctx, Event::FocusTick);
}

/// The arrows on a page: rows first, scrolled out of sight or not, then the header over them.
fn steer_page(ctx: &Context, state: &mut State) {
    let Some(page) = state.page_area else {
        return;
    };
    if let Some(from) = state.horiz_from.take()
        && let Some(focused) = ctx.memory(|m| m.focused())
        && focused != from
        && !steer::kept_on_page(ctx, from, focused, page)
    {
        steer::go(ctx, Some(from));
        return;
    }
    let Some(key) = steer::arrow(ctx) else {
        return;
    };
    if ctx.text_edit_focused() || egui::Popup::is_any_open(ctx) {
        return;
    }
    let Some(focused) = ctx.memory(|m| m.focused()) else {
        return;
    };
    let forward = matches!(key, Key::ArrowDown | Key::ArrowRight);
    let to = match key {
        Key::ArrowUp | Key::ArrowDown => steer::vertical(ctx, focused, forward, Some(page)),
        _ => steer::across(ctx, focused, forward, Some(page)),
    };
    match to {
        Some(to) => steer::go(ctx, to),
        None => state.horiz_from = Some(focused),
    }
}

fn panel(
    ctx: &Context,
    state: &mut State,
    dock: &Dock,
    frame: &Frame<'_>,
    ways: Option<Option<&str>>,
    page: impl FnOnce(&mut Ui, Module),
    footer: impl FnOnce(&mut Ui),
) -> Shown {
    let mut modules: Vec<Module> = dock.pages.iter().map(|p| p.module).collect();
    if modules.is_empty() {
        modules.push(Module::Quick);
    }
    if !modules.contains(&state.tab) {
        state.tab = modules[0];
    }
    if frame.sub_page {
        state.step = None;
    } else {
        step_page(ctx, state, &modules);
    }
    steer_page(ctx, state);
    let tab = state.tab;
    let this_page = state.page_id(frame.sub_page, is_close(ctx));
    let turned = transition::turned(ctx, close_id().with("turn"), this_page.with(frame.title));
    stage(
        ctx,
        state,
        frame,
        Id::unique("panel"),
        |ui, state, shown| {
            let g = geometry::placed(ctx, page_height(ctx, this_page));
            // From one page's height to the next the panel glides: only what is painted does.
            let (top_id, foot) = (close_id().with("top"), g.panel.bottom());
            if state.arriving {
                spring::place(ctx, top_id, g.panel.height());
            }
            let glided = spring::glide(ctx, top_id, g.panel.height());
            let lift = g.panel.height() - glided;
            // Under the round button the top stays and the foot glides; elsewhere it is the other way round.
            let room = geometry::room(ctx);
            let hangs = room.hangs() && foot < room.rect.bottom() - 0.5;
            let glided_foot = g.panel.top() + glided;
            cover(ui, g.panel);
            let painted = if hangs {
                g.panel.with_max_y(glided_foot)
            } else {
                g.panel.with_min_y(foot - glided)
            };
            paint_surface(ui, painted, RADIUS);
            let from = transition::Mark::here(ui);
            let mut header_bottom = header(ui, &g, frame, ways, shown);
            if let Some(switch) = &frame.sides {
                let asked = std::mem::take(&mut state.other_side);
                let rect = Rect::from_min_size(
                    pos2(g.content.left(), header_bottom + super::space::M),
                    vec2(g.content.width(), geometry::room(ctx).target()),
                );
                header_bottom = rect.bottom();
                shown.side = side::side_switch(ui, frame, switch, rect, asked);
            }
            let page_top = header_bottom + super::space::M;
            let footer_id = close_id().with("footer");
            // Until it has been drawn once: a page of the Control Center's own has none.
            let guess = if ways.is_some() {
                0.0
            } else {
                crate::menu_style::row_height(ui)
            };
            let footer_id = footer_id.with(ways.is_some());
            let footer_height: f32 = ctx.data(|d| d.get_temp(footer_id)).unwrap_or(guess);
            let gap = if footer_height > 0.0 { FOOTER_GAP } else { 0.0 };
            let footer_rect = g.content.with_min_y(g.content.bottom() - footer_height);
            // What the ring around a control at the page's edge needs.
            let ring = glass::focus_reach(ctx);
            let pinned = footer_height > 0.0 && footer_rect.top() - gap - page_top >= LEAST_PAGE;
            let page_bottom = if pinned {
                footer_rect.top() - gap
            } else {
                g.content.bottom() + ring
            };
            let page_rect = Rect::from_min_max(
                pos2(g.content.left() - ring, page_top - ring),
                pos2(g.content.right() + ring, page_bottom),
            );
            let mut footer = Some(footer);
            let mut used = 0.0;
            let mut draw_footer = |ui: &mut Ui| {
                if let Some(footer) = footer.take() {
                    used = ui.scope(footer).response.rect.height().max(0.0);
                }
            };
            let free = ctx.memory(|m| m.focused().is_none());
            let turn = transition::Arrival::start(ui, turned, vec2(0.0, transition::PAGE));
            let mut content = 0.0;
            ui.scope_builder(UiBuilder::new().max_rect(page_rect), |ui| {
                // The bar stands in the ring's margin, so a page that scrolls is as wide as the header over it.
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
                                page(ui, tab);
                                if !pinned {
                                    ui.add_space(gap);
                                    draw_footer(ui);
                                }
                                keep_in_sight(ui, page_rect);
                            });
                    });
                content = list.content_size.y;
                if !high_contrast() {
                    super::widgets::scroll_fades(
                        ui,
                        &list,
                        crate::theme::plugin::ink(ob::DRAWER_PANEL_FILL, crate::theme::SURFACE),
                    );
                }
            });
            turn.end(ui);
            if lift != 0.0 {
                let painted = from.to_here(ui);
                if hangs {
                    painted.cut_below(ctx, page_rect.bottom().min(glided_foot));
                } else {
                    painted.shift(ctx, vec2(0.0, lift));
                    painted.cut_below(ctx, page_rect.bottom());
                }
            }
            if pinned {
                ui.scope_builder(UiBuilder::new().max_rect(footer_rect), draw_footer);
            }
            if (used - footer_height).abs() > 0.5 {
                ctx.data_mut(|d| d.insert_temp(footer_id, used));
                ctx.request_repaint();
            }
            // Up to the page, the page with the footer at its end or under it, and the margin.
            let page = if pinned {
                content
            } else {
                content - used - gap
            };
            let under = if used > 0.0 { FOOTER_GAP + used } else { -ring };
            let around =
                (page_rect.top() - g.panel.top()) + (g.panel.bottom() - g.content.bottom());
            let needed = around + page.max(LEAST_PAGE + ring) + under;
            keep_page_height(ctx, this_page, needed.ceil());
            state.page_area = (page_rect.height() > 8.0).then_some(page_rect);
            // Nothing on the page took the focus: a controller always has a handle. A page that gave it up just
            // now has another control for it in the next frame.
            if ways.is_some() && free && ctx.memory(|m| m.focused().is_none()) {
                ctx.memory_mut(|m| m.request_focus(back_id()));
            }
        },
    )
}

/// The ordinary focus scroll brings a control just inside the page's visible part. Its outline and its words
/// stay out of the fades too.
fn keep_in_sight(ui: &Ui, page: Rect) {
    let ctx = ui.ctx();
    if let Some(id) = ctx.memory(|m| m.focused())
        && let Some(r) = ctx.read_response(id)
        && r.gained_focus()
        && r.layer_id == ui.layer_id()
        && (!r.interact_rect.is_positive() || page.contains(r.interact_rect.center()))
    {
        let room = (page.height() - r.rect.height()) / 2.0;
        let pad = room.clamp(0.0, super::space::XL);
        ui.scroll_to_rect(r.rect.expand2(vec2(0.0, pad)), None);
    }
}

#[cfg(test)]
mod tests;

/// TV controls have a larger minimum target even on the first page.
pub fn tv(ctx: &Context) -> bool {
    geometry::room(ctx).tv()
}
