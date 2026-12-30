//! What Work's sections are made of: a heading with its quiet actions, and rows on one surface. A row is a
//! name, muted lines about it, and what can be done with it at its end. Where both have no room side by
//! side, the actions go below the words. It holds no text of its own.

use std::sync::Arc;

use egui::{
    Align, Color32, Context, Frame, Galley, Id, Label, Layout, Margin, Pos2, Rect, Response, Sense,
    Shape, Ui, UiBuilder, Vec2, pos2, vec2,
};

use crate::theme::{
    self, ACCENT_TEXT, ERROR, OK, ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE, WARN, bold,
    high_contrast, radius, regular, semibold, shade, space, text,
};
use crate::ui::design_tokens as t;
use crate::ui::popover::{self, PopoverItem, PopoverLeading};
use crate::ui::widgets::{
    self, Combo, DIALOG_MARGIN, Face, Size, Tone, button_in, focus_ring, group_row,
};
use crate::ui::{Icon, glass, icons};

/// A page this wide has its sections in two columns.
const COLUMNS_FROM: f32 = 840.0;
/// The least a row's words keep beside its actions, as a share of the row and in points.
const WORDS_SHARE: f32 = 0.38;
const WORDS_LEAST: f32 = 132.0;
/// A row's content without its margins, so a single line stands in the middle.
const ROW_LEAST: f32 = t::SIZE_ROW_HEIGHT - 20.0;
/// Between a name and its lines, and between the lines.
const LINE_GAP: f32 = 2.0;
/// The dot before a state, and where its words start.
const DOT: f32 = space::S;
const DOT_ROOM: f32 = DOT + 6.0;
const BUTTON_GAP: f32 = space::S;
/// A slider with its typed value, and a drop-down.
const SLIDER_W: f32 = 344.0;
const PICK_W: f32 = 200.0;

/// One muted line under a row's name.
#[derive(Clone, Debug)]
pub(crate) struct Line {
    words: String,
    ink: Color32,
    dot: Option<Color32>,
    /// Every character is told apart: a code to type.
    code: bool,
}

impl Line {
    /// Facts: what something is, in secondary ink.
    pub(crate) fn facts(words: impl Into<String>) -> Self {
        Self {
            words: words.into(),
            ink: *ON_SURFACE_VARIANT,
            dot: None,
            code: false,
        }
    }

    /// Something to know before going on.
    pub(crate) fn warn(words: impl Into<String>) -> Self {
        Self {
            ink: *WARN,
            ..Self::facts(words)
        }
    }

    /// Something that went wrong.
    pub(crate) fn bad(words: impl Into<String>) -> Self {
        Self {
            ink: *ERROR,
            ..Self::facts(words)
        }
    }

    /// Plain words in full ink.
    pub(crate) fn plain(words: impl Into<String>) -> Self {
        Self {
            ink: *ON_SURFACE,
            ..Self::facts(words)
        }
    }

    pub(crate) fn code(words: impl Into<String>) -> Self {
        Self {
            code: true,
            ..Self::plain(words)
        }
    }

    pub(crate) fn dot(mut self, dot: Color32) -> Self {
        self.dot = Some(dot);
        self
    }

    /// A state: its words with a dot that is green while it is good.
    pub(crate) fn state(good: bool, words: impl Into<String>) -> Self {
        Self::facts(words).dot(if good { *OK } else { *WARN })
    }

    fn set(&self, ui: &Ui, font: egui::FontId, width: f32) -> (Arc<Galley>, f32) {
        let indent = if self.dot.is_some() { DOT_ROOM } else { 0.0 };
        let font = if self.code {
            egui::FontId::monospace(font.size)
        } else {
            font
        };
        let galley = ui.painter().layout(
            self.words.clone(),
            font,
            self.ink,
            (width - indent).max(1.0),
        );
        (galley, indent)
    }

    fn show(&self, ui: &mut Ui, at: Pos2, galley: Arc<Galley>, indent: f32) -> Response {
        if let Some(dot) = self.dot {
            let middle = galley.rows.first().map_or(0.0, |row| row.rect().center().y);
            ui.painter()
                .circle_filled(at + vec2(DOT / 2.0, middle), DOT / 2.0, dot);
        }
        words_at(ui, at + vec2(indent, 0.0), galley)
    }
}

/// Words that are laid out already, readable for a screen reader.
fn words_at(ui: &mut Ui, at: Pos2, galley: Arc<Galley>) -> Response {
    let rect = Rect::from_min_size(at, galley.size());
    ui.put(rect, Label::new(galley).selectable(false))
}

/// A line of words on the page itself.
pub(crate) fn line(ui: &mut Ui, line: &Line) -> Response {
    line_in(ui, line, regular(text::LABEL))
}

fn line_in(ui: &mut Ui, line: &Line, font: egui::FontId) -> Response {
    let (galley, indent) = line.set(ui, font, ui.available_width());
    let size = galley.size() + vec2(indent, 0.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
    line.show(&mut inner, rect.min, galley, indent)
}

/// Something a row, a heading or the page's head offers.
#[derive(Clone, Copy)]
pub(crate) struct Act<'a> {
    id: Id,
    icon: Option<Icon>,
    words: &'a str,
    said: Option<&'a str>,
    tone: Tone,
    size: Size,
    enabled: bool,
    hint: Option<&'a str>,
    /// The least width, so other words in the same place move nothing.
    least: f32,
}

impl<'a> Act<'a> {
    pub(crate) fn new(id: Id, words: &'a str) -> Self {
        Self {
            id,
            icon: None,
            words,
            said: None,
            tone: Tone::Quiet,
            size: Size::CONTROL,
            enabled: true,
            hint: None,
            least: 0.0,
        }
    }

    /// An icon on its own. `said` names it for a screen reader and on hover.
    pub(crate) fn lone(id: Id, icon: Icon, said: &'a str) -> Self {
        Self {
            icon: Some(icon),
            said: Some(said),
            hint: Some(said),
            tone: Tone::Bare,
            ..Self::new(id, "")
        }
    }

    pub(crate) fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub(crate) fn said(mut self, said: &'a str) -> Self {
        self.said = Some(said);
        self
    }

    /// More about it, on hover.
    pub(crate) fn hint(mut self, hint: &'a str) -> Self {
        self.hint = Some(hint);
        self
    }

    pub(crate) fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    pub(crate) fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    pub(crate) fn least(mut self, least: f32) -> Self {
        self.least = least;
        self
    }

    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    fn face(&self) -> Face<'a> {
        let face = Face::new(self.icon, self.words, self.tone, self.size);
        match self.said {
            Some(said) => face.said(said),
            None => face,
        }
    }

    pub(crate) fn width(&self, ui: &Ui) -> f32 {
        self.face().width(ui).max(self.least)
    }

    pub(crate) fn show(&self, ui: &mut Ui, rect: Rect) -> bool {
        let mut place = ui.new_child(UiBuilder::new().max_rect(rect));
        if !self.enabled {
            place.disable();
        }
        let response = button_in(&mut place, rect, self.id, self.face(), true);
        let clicked = response.clicked();
        if let Some(hint) = self.hint {
            let _ = response.on_hover_text(hint);
        }
        clicked && self.enabled
    }
}

/// Where buttons stand in `room`, one after another and on in the next line, and the size of it all.
fn flow(ui: &Ui, acts: &[Act<'_>], room: f32) -> (Vec<Rect>, Vec2) {
    let (mut x, mut y, mut line, mut wide) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let mut places = Vec::with_capacity(acts.len());
    for act in acts {
        let width = act.width(ui).min(room);
        if x > 0.0 && x + width > room + 0.5 {
            x = 0.0;
            y += line + BUTTON_GAP;
            line = 0.0;
        }
        places.push(Rect::from_min_size(
            pos2(x, y),
            vec2(width, act.size.height),
        ));
        x += width + BUTTON_GAP;
        line = line.max(act.size.height);
        wide = wide.max(x - BUTTON_GAP);
    }
    (places, vec2(wide, y + line))
}

fn show_acts(ui: &mut Ui, at: Pos2, places: &[Rect], acts: &[Act<'_>]) -> Option<usize> {
    let mut picked = None;
    for (n, (act, place)) in acts.iter().zip(places).enumerate() {
        if act.show(ui, place.translate(at.to_vec2())) {
            picked = Some(n);
        }
    }
    picked
}

/// Buttons on the page itself. `fill` gives every line the whole width, for a narrow window: a primary
/// action then has a line of its own.
pub(crate) fn acts(ui: &mut Ui, acts: &[Act<'_>], fill: bool) -> Option<usize> {
    let room = ui.available_width();
    let (mut places, mut size) = flow(ui, acts, room);
    if fill && !acts.is_empty() {
        let lead = usize::from(acts[0].tone == Tone::Primary);
        let (rest, rest_size) = flow(ui, &acts[lead..], room);
        let down = if lead == 1 && acts.len() > 1 {
            acts[0].size.height + BUTTON_GAP
        } else {
            0.0
        };
        places = Vec::with_capacity(acts.len());
        if lead == 1 {
            places.push(Rect::from_min_size(
                Pos2::ZERO,
                vec2(room, acts[0].size.height),
            ));
        }
        places.extend(
            fill_lines(&rest, room)
                .into_iter()
                .map(|r| r.translate(vec2(0.0, down))),
        );
        let height = if acts.len() == lead {
            acts[0].size.height
        } else {
            down + rest_size.y
        };
        size = vec2(room, height);
    }
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
    show_acts(&mut inner, rect.min, &places, acts)
}

/// Shares what is left of every line among its buttons. An icon on its own stays square.
fn fill_lines(places: &[Rect], room: f32) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::with_capacity(places.len());
    let mut from = 0;
    while from < places.len() {
        let top = places[from].top();
        let to = places[from..]
            .iter()
            .position(|r| r.top() > top)
            .map_or(places.len(), |n| from + n);
        let line = &places[from..to];
        let used = line.last().map_or(0.0, |r| r.right());
        let square = |r: &Rect| r.width() <= r.height() + 0.5;
        let grows = line.iter().filter(|r| !square(r)).count().max(1) as f32;
        let more = (room - used).max(0.0) / grows;
        let mut moved = 0.0;
        for place in line {
            let grown = if square(place) { 0.0 } else { more };
            let at = place.translate(vec2(moved, 0.0));
            out.push(at.with_max_x(at.right() + grown));
            moved += grown;
        }
        from = to;
    }
    out
}

/// A section's name with its quiet actions at the end. Answers which one was used.
pub(crate) fn heading(ui: &mut Ui, title: &str, acts: &[Act<'_>]) -> Option<usize> {
    // The last action's words end where the rows end, as far as the window reaches past them.
    const PAD: f32 = space::M;
    let room = ui.available_width();
    let window = ui.ctx().content_rect();
    let start = ui.cursor().left();
    let past_end = (window.right() - start - room).clamp(0.0, PAD);
    let past_start = (start - window.left()).clamp(0.0, PAD);
    let acts: Vec<Act<'_>> = acts
        .iter()
        .map(|act| Act {
            tone: Tone::Bare,
            size: Size {
                pad: PAD,
                ..Size::CONTROL
            },
            ..*act
        })
        .collect();
    let widths: Vec<f32> = acts.iter().map(|act| act.width(ui)).collect();
    let acts_w = (widths.iter().sum::<f32>() - past_end).max(0.0);
    let set = |ui: &Ui, width: f32| {
        ui.painter()
            .layout(title.to_owned(), bold(text::SECTION), *ON_SURFACE, width)
    };
    let beside = acts.is_empty()
        || set(ui, f32::INFINITY).size().x + crate::theme::plugin_metrics::gap(space::L) + acts_w
            <= room;
    let words = set(ui, room);
    let line = words.size().y.max(t::SIZE_TOUCH_MIN);
    let height = if beside {
        line
    } else {
        line + t::SIZE_TOUCH_MIN
    };
    let (rect, _) = ui.allocate_exact_size(vec2(room, height), Sense::hover());
    let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
    let at = pos2(rect.left(), rect.top() + (line - words.size().y) / 2.0);
    words_at(&mut inner, at, words)
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Heading, true, title));
    let (mut x, y) = if beside {
        (rect.right() - acts_w, rect.top())
    } else {
        (rect.left() - past_start, rect.bottom() - t::SIZE_TOUCH_MIN)
    };
    let mut picked = None;
    for (n, (act, width)) in acts.iter().zip(widths).enumerate() {
        let place = Rect::from_min_size(pos2(x, y), vec2(width, t::SIZE_TOUCH_MIN));
        if act.show(&mut inner, place) {
            picked = Some(n);
        }
        x += width;
    }
    ui.add_space(crate::theme::plugin_metrics::gap(space::XS));
    picked
}

/// Between two sections.
pub(crate) fn section_gap(ui: &mut Ui) {
    widgets::flush_group_run(ui.ctx());
    ui.add_space(crate::theme::plugin_metrics::gap(space::XXL));
}

fn column_gap(room: f32) -> f32 {
    // A TV's page is only just wide enough for two.
    if room < 900.0 {
        crate::theme::plugin_metrics::gap(space::XXL)
    } else {
        crate::theme::plugin_metrics::gap(space::XXXL)
    }
}

/// How wide a section is that stands alone on a page: as wide as beside another one.
pub(crate) fn section_width(room: f32) -> f32 {
    if room < COLUMNS_FROM {
        room
    } else {
        (room - column_gap(room)) / 2.0
    }
}

/// Draws a page's two halves: side by side on a wide page, the second under the first on a narrow one.
pub(crate) fn columns(ui: &mut Ui, mut add: impl FnMut(&mut Ui, usize)) {
    let room = ui.available_width();
    if room < COLUMNS_FROM {
        add(ui, 0);
        section_gap(ui);
        add(ui, 1);
        return;
    }
    let gap = column_gap(room);
    let width = (room - gap) / 2.0;
    let top = ui.cursor().min;
    let foot = ui.max_rect().bottom().max(top.y);
    let mut bottom = top.y;
    for side in 0..2 {
        let left = top.x + side as f32 * (width + gap);
        let rect = Rect::from_min_max(pos2(left, top.y), pos2(left + width, foot));
        let mut column = ui.new_child(
            UiBuilder::new()
                .id_salt(("work-column", side))
                .max_rect(rect),
        );
        column.set_width(width);
        add(&mut column, side);
        widgets::flush_group_run(column.ctx());
        bottom = bottom.max(column.min_rect().bottom());
    }
    let both = Rect::from_min_max(top, pos2(top.x + room, bottom));
    ui.expand_to_include_rect(both);
    ui.advance_cursor_after_rect(both);
}

/// A row's words, laid out.
struct Words {
    name: Option<Arc<Galley>>,
    lines: Vec<(Arc<Galley>, f32)>,
    size: Vec2,
}

impl Words {
    fn set(ui: &Ui, name: &str, ink: Color32, lines: &[Line], width: f32) -> Self {
        let name = (!name.is_empty()).then(|| {
            ui.painter()
                .layout(name.to_owned(), semibold(text::BODY), ink, width.max(1.0))
        });
        let lines: Vec<_> = lines
            .iter()
            .map(|line| line.set(ui, regular(text::LABEL), width))
            .collect();
        let mut size = name.as_ref().map_or(Vec2::ZERO, |g| g.size());
        for (galley, indent) in &lines {
            if size.y > 0.0 {
                size.y += LINE_GAP;
            }
            size = vec2(
                size.x.max(galley.size().x + indent),
                size.y + galley.size().y,
            );
        }
        Self { name, lines, size }
    }

    fn show(self, ui: &mut Ui, at: Pos2, lines: &[Line]) {
        let mut y = at.y;
        if let Some(name) = self.name {
            let height = name.size().y;
            words_at(ui, at, name);
            y += height + LINE_GAP;
        }
        for (line, (galley, indent)) in lines.iter().zip(self.lines) {
            let height = galley.size().y;
            line.show(ui, pos2(at.x, y), galley, indent);
            y += height + LINE_GAP;
        }
    }
}

/// What stands at a row's end: its size beside the words, and below them in a room this wide.
struct End<'a> {
    beside: Vec2,
    below: &'a dyn Fn(f32) -> Vec2,
}

/// Stands a row's words at its start and answers where its end goes, with the `Ui` to draw it in.
fn place(ui: &mut Ui, name: &str, ink: Color32, lines: &[Line], end: &End<'_>) -> (Rect, Ui) {
    let room = ui.available_width();
    let natural = Words::set(ui, name, ink, lines, f32::INFINITY).size.x;
    let least = natural.min((room * WORDS_SHARE).max(WORDS_LEAST));
    let empty = end.beside.x <= 0.0;
    let beside =
        empty || end.beside.x + crate::theme::plugin_metrics::gap(space::L) + least <= room;
    let size = if beside {
        end.beside
    } else {
        (end.below)(room)
    };
    let width = if beside && !empty {
        room - size.x - crate::theme::plugin_metrics::gap(space::L)
    } else {
        room
    };
    let words = Words::set(ui, name, ink, lines, width);
    let height = if beside {
        words.size.y.max(size.y).max(ROW_LEAST)
    } else {
        words.size.y + crate::theme::plugin_metrics::gap(space::M) + size.y
    };
    let (block, _) = ui.allocate_exact_size(vec2(room, height), Sense::hover());
    let mut inner = ui.new_child(UiBuilder::new().max_rect(block));
    let (words_y, at) = if beside {
        (
            block.center().y - words.size.y / 2.0,
            pos2(block.right() - size.x, block.center().y - size.y / 2.0),
        )
    } else {
        (block.top(), pos2(block.left(), block.bottom() - size.y))
    };
    words.show(&mut inner, pos2(block.left(), words_y), lines);
    (Rect::from_min_size(at, size), inner)
}

/// A row's words and buttons, inside a row that holds more.
pub(crate) fn words_and_acts(
    ui: &mut Ui,
    name: &str,
    lines: &[Line],
    acts: &[Act<'_>],
) -> Option<usize> {
    let one_line = flow(ui, acts, f32::INFINITY).1;
    let measure = ui.new_child(UiBuilder::new());
    let below = |room: f32| flow(&measure, acts, room).1;
    let end = End {
        beside: one_line,
        below: &below,
    };
    let (at, mut inner) = place(ui, name, *ON_SURFACE, lines, &end);
    let (places, _) = flow(&inner, acts, at.width() + 0.5);
    show_acts(&mut inner, at.min, &places, acts)
}

/// A row with its buttons. Answers which one was used.
pub(crate) fn row(ui: &mut Ui, name: &str, lines: &[Line], acts: &[Act<'_>]) -> Option<usize> {
    let mut picked = None;
    group_row(ui, |ui| picked = words_and_acts(ui, name, lines, acts));
    picked
}

/// A row of words alone: what a list says while it is empty, or why something is not offered.
pub(crate) fn note_row(ui: &mut Ui, words: &str) {
    row(ui, "", &[Line::facts(words)], &[]);
}

/// A row for something that is still under way.
pub(crate) fn busy_row(ui: &mut Ui, words: &str) {
    group_row(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = crate::theme::plugin_metrics::gap(space::M);
            ui.set_min_height(ROW_LEAST);
            widgets::spinner(ui, 9.0);
            line_in(ui, &Line::plain(words), regular(text::BODY));
        });
    });
}

/// A fact with its name: the value stands at the end in quieter ink.
pub(crate) fn value_row(ui: &mut Ui, name: &str, value: &Line) {
    group_row(ui, |ui| {
        let most = ui.available_width() * (1.0 - WORDS_SHARE)
            - crate::theme::plugin_metrics::gap(space::L);
        let (galley, indent) = value.set(ui, regular(text::BODY), most);
        let size = galley.size() + vec2(indent, 0.0);
        let below = |_: f32| size;
        let end = End {
            beside: size,
            below: &below,
        };
        let (at, mut inner) = place(ui, name, *ON_SURFACE, &[], &end);
        value.show(&mut inner, at.min, galley, indent);
    });
}

/// A row with a switch at its end. Answers whether it was used.
pub(crate) fn switch_row(
    ui: &mut Ui,
    id: Id,
    name: &str,
    lines: &[Line],
    on: bool,
    enabled: bool,
) -> bool {
    let mut used = false;
    group_row(ui, |ui| {
        let size = vec2(t::SIZE_SWITCH_W, t::SIZE_TOUCH_MIN);
        let below = |_: f32| size;
        let end = End {
            beside: size,
            below: &below,
        };
        let (at, mut inner) = place(ui, name, *ON_SURFACE, lines, &end);
        if !enabled {
            inner.disable();
        }
        let response = inner
            .interact(at, id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Switch, inner.is_enabled(), on, name)
        });
        let track = Rect::from_center_size(at.center(), vec2(size.x, t::SIZE_SWITCH_H));
        let along = widgets::switch_along(inner.ctx(), id, on);
        let mut shapes = Vec::new();
        widgets::switch_shapes(&mut shapes, inner.ctx(), track, along);
        inner.painter().extend(shapes);
        focus_ring(&inner, track, &response, (track.height() / 2.0) as u8);
        used = enabled && response.clicked();
        if used {
            crate::ui::feedback_hook::report(
                inner.ctx(),
                nightjar_policy::ui_feedback_contract::Event::Toggle,
            );
        }
    });
    used
}

/// One of several choices as a row of its own, for choices that need a line of explanation. The whole
/// row takes the press. Answers whether it was used.
pub(crate) fn choice_row(
    ui: &mut Ui,
    id: Id,
    name: &str,
    lines: &[Line],
    selected: bool,
    enabled: bool,
) -> bool {
    let mut under = None;
    let row = group_row(ui, |ui| {
        under = Some(ui.painter().add(Shape::Noop));
        let ink = if enabled || selected {
            *ON_SURFACE
        } else {
            *OUTLINE
        };
        let size = Vec2::splat(20.0);
        let below = |_: f32| size;
        let end = End {
            beside: size,
            below: &below,
        };
        let (at, inner) = place(ui, name, ink, lines, &end);
        if selected {
            icons::paint(inner.painter(), Icon::Check, at, *ON_SURFACE);
        }
    });
    let mut over = ui.new_child(UiBuilder::new().max_rect(row));
    if !enabled {
        over.disable();
    }
    let response = over
        .interact(row, id, Sense::click())
        .on_hover_cursor(if enabled {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Default
        });
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, selected, name)
    });
    let inset = row.shrink(crate::theme::plugin_metrics::gap(space::XS));
    let mut shapes = Vec::new();
    if selected {
        Tone::Selected.paint(
            &mut shapes,
            ui.ctx(),
            inset,
            f32::from(crate::theme::plugin_metrics::surface_u8(radius::PANEL))
                - crate::theme::plugin_metrics::gap(space::XS),
        );
    }
    widgets::lift_shapes(
        &mut shapes,
        ui.ctx(),
        inset,
        f32::from(crate::theme::plugin_metrics::surface_u8(radius::PANEL))
            - crate::theme::plugin_metrics::gap(space::XS),
        enabled && response.hovered(),
        enabled && response.is_pointer_button_down_on(),
    );
    if let Some(under) = under {
        ui.painter().set(under, Shape::Vec(shapes));
    }
    if response.has_focus() {
        widgets::focus_ring_inside(
            ui.painter(),
            row,
            crate::theme::plugin_metrics::surface_u8(radius::PANEL),
        );
    }
    let used = enabled && response.clicked();
    if used {
        crate::ui::feedback_hook::report(
            ui.ctx(),
            nightjar_policy::ui_feedback_contract::Event::Confirm,
        );
    }
    used
}

/// How wide the shared segments are around `labels`.
fn segments_width(ui: &Ui, labels: &[&str]) -> f32 {
    let words: f32 = labels
        .iter()
        .map(|words| {
            ui.painter()
                .layout_no_wrap((*words).to_owned(), bold(text::LABEL), Color32::PLACEHOLDER)
                .size()
                .x
                + 2.0 * space::L
        })
        .sum();
    words + 2.0 * labels.len() as f32 + space::S
}

/// The choice `n` of a [`choices`] or [`choices_row`] known by `id`.
pub(crate) fn choice_id(id: Id, n: usize) -> Id {
    id.with(n)
}

/// Choices in one control, or as buttons on several lines where that is too wide.
fn choices_in(
    ui: &mut Ui,
    at: Rect,
    id: Id,
    labels: &[&str],
    current: Option<usize>,
) -> Option<usize> {
    let mut inner = ui.new_child(UiBuilder::new().max_rect(at));
    let picked = if segments_width(ui, labels) <= at.width() + 0.5 {
        widgets::segments(&mut inner, id, labels, current, Some(at.width())).0
    } else {
        let buttons = choice_acts(id, labels, current);
        let (places, _) = flow(&inner, &buttons, at.width());
        show_acts(&mut inner, at.min, &places, &buttons)
    };
    // One of them is always chosen: a screen reader says which.
    for (n, words) in labels.iter().enumerate() {
        inner
            .ctx()
            .accesskit_node_builder(choice_id(id, n), |node| {
                node.set_role(egui::Role::RadioButton);
                node.set_label(*words);
                node.set_toggled((current == Some(n)).into());
            });
    }
    picked
}

fn choice_acts<'a>(id: Id, labels: &[&'a str], current: Option<usize>) -> Vec<Act<'a>> {
    labels
        .iter()
        .enumerate()
        .map(|(n, words)| {
            Act::new(choice_id(id, n), words).tone(if current == Some(n) {
                Tone::Selected
            } else {
                Tone::Quiet
            })
        })
        .collect()
}

fn choices_size(ui: &Ui, id: Id, labels: &[&str], room: f32) -> Vec2 {
    let width = segments_width(ui, labels);
    if width <= room {
        vec2(width, t::SIZE_TOUCH_MIN)
    } else {
        vec2(room, flow(ui, &choice_acts(id, labels, None), room).1.y)
    }
}

/// Choices side by side of which one is current, on the page itself.
pub(crate) fn choices(
    ui: &mut Ui,
    id: Id,
    labels: &[&str],
    current: Option<usize>,
) -> Option<usize> {
    let size = choices_size(ui, id, labels, ui.available_width());
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    choices_in(ui, rect, id, labels, current)
}

/// A row whose end is a choice among a few.
pub(crate) fn choices_row(
    ui: &mut Ui,
    id: Id,
    name: &str,
    lines: &[Line],
    labels: &[&str],
    current: Option<usize>,
) -> Option<usize> {
    let mut picked = None;
    group_row(ui, |ui| {
        let measure = ui.new_child(UiBuilder::new());
        let below = |room: f32| choices_size(&measure, id, labels, room);
        let end = End {
            beside: vec2(segments_width(ui, labels), t::SIZE_TOUCH_MIN),
            below: &below,
        };
        let (at, mut inner) = place(ui, name, *ON_SURFACE, lines, &end);
        picked = choices_in(&mut inner, at, id, labels, current);
    });
    picked
}

/// A row with a drop-down at its end. Answers the option that was picked.
pub(crate) fn pick_row(
    ui: &mut Ui,
    key: (&'static str, u64),
    name: &str,
    shown: &str,
    options: &[String],
    current: Option<usize>,
    enabled: bool,
) -> Option<usize> {
    let mut picked = None;
    group_row(ui, |ui| {
        let size = vec2(PICK_W, 40.0);
        let below = |room: f32| vec2(size.x.min(room), size.y);
        let end = End {
            beside: size,
            below: &below,
        };
        let (at, inner) = place(ui, name, *ON_SURFACE, &[], &end);
        let mut inner = end_ui(inner, at, enabled);
        let shown = Combo::from_id_salt(key)
            .selected_text(shown)
            .width(at.width())
            .show_ui(&mut inner, |ui| {
                for (n, option) in options.iter().enumerate() {
                    if ui
                        .selectable_label(current == Some(n), option.as_str())
                        .clicked()
                    {
                        picked = Some(n);
                    }
                }
            });
        widgets::name_for_readers(ui, &shown.response, name, "");
    });
    picked.filter(|_| enabled)
}

/// A row with a slider and its typed value at its end. Answers whether the value changed.
pub(crate) fn slider_row<N: egui::emath::Numeric>(
    ui: &mut Ui,
    name: &str,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
    step: f64,
    unit: &str,
    enabled: bool,
) -> bool {
    let mut changed = false;
    group_row(ui, |ui| {
        let size = vec2(SLIDER_W, t::SIZE_TOUCH_MIN);
        let below = |room: f32| vec2(size.x.min(room), size.y);
        let end = End {
            beside: size,
            below: &below,
        };
        let (at, inner) = place(ui, name, *ON_SURFACE, &[], &end);
        let mut inner = end_ui(inner, at, enabled);
        let response = theme::slider(
            &mut inner,
            value,
            range,
            step,
            |v| format!("{v:.0}{unit}"),
            // A step rounds what is there already unless only edits count.
            |rail| rail.step_by(step).clamping(egui::SliderClamping::Edits),
            |field| field.suffix(unit.to_owned()),
        );
        widgets::name_for_readers(ui, &response, name, "");
        changed = response.changed();
    });
    changed
}

/// A row with a number that is typed or stepped. Answers whether it changed.
pub(crate) fn number_row(
    ui: &mut Ui,
    name: &str,
    value: &mut i32,
    range: std::ops::RangeInclusive<i32>,
    step: f64,
    enabled: bool,
) -> bool {
    let mut changed = false;
    group_row(ui, |ui| {
        let size = vec2(96.0, t::SIZE_TOUCH_MIN);
        let below = |_: f32| size;
        let end = End {
            beside: size,
            below: &below,
        };
        let (at, inner) = place(ui, name, *ON_SURFACE, &[], &end);
        let mut inner = end_ui(inner, at, enabled);
        inner.spacing_mut().interact_size = size;
        let response = theme::step_value(&mut inner, value, range, step, |field| field);
        focus_ring(
            &inner,
            response.rect,
            &response,
            crate::theme::plugin_metrics::control_u8(radius::CONTROL),
        );
        widgets::name_for_readers(ui, &response, name, "");
        changed = response.changed();
    });
    changed
}

/// A `Ui` for a control at a row's end, which lines up from the start side in the row's middle.
fn end_ui(mut inner: Ui, at: Rect, enabled: bool) -> Ui {
    let mut out = inner.new_child(
        UiBuilder::new()
            .max_rect(at)
            .layout(Layout::left_to_right(Align::Center)),
    );
    if !enabled {
        out.disable();
    }
    out
}

/// A field for a line of text as wide as the room it has.
pub(crate) fn field(ui: &mut Ui, id: Id, value: &mut String, hint: &str, limit: usize) -> Response {
    let edit = egui::TextEdit::singleline(value)
        .id(id)
        .char_limit(limit)
        .hint_text(widgets::hint(hint, regular(text::BODY)))
        .font(regular(text::BODY))
        .text_color(*ON_SURFACE)
        .desired_width(f32::INFINITY)
        .align(egui::Align2::LEFT_CENTER)
        .min_size(vec2(0.0, t::SIZE_TOUCH_MIN))
        .margin(Margin::symmetric(14, 12))
        .event_filter(egui::EventFilter {
            horizontal_arrows: true,
            ..Default::default()
        });
    let response = ui.add(edit);
    focus_ring(
        ui,
        response.rect,
        &response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
    response
}

/// How far something has come. The words that say so stand beside it, never on it.
pub(crate) fn progress(ui: &mut Ui, along: f32, said: &str) {
    let (track, fill) = progress_colors();
    let size = vec2(ui.available_width(), t::SIZE_SLIDER_TRACK);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, said));
    let round = size.y / 2.0;
    let mut shapes = Vec::new();
    glass::solid(&mut shapes, ui.ctx(), rect, round, track);
    if high_contrast() {
        glass::rim(&mut shapes, ui.ctx(), rect, round, 1.0, &|_| {
            t::HC_COLOR_RIM
        });
    }
    let done = rect.width() * along.clamp(0.0, 1.0);
    if done > 0.0 {
        let bar = Rect::from_min_size(rect.min, vec2(done.max(size.y), size.y));
        glass::solid(&mut shapes, ui.ctx(), bar, round, fill);
    }
    ui.painter().extend(shapes);
}

/// A progress line's empty track and what is done of it.
pub(crate) fn progress_colors() -> (Color32, Color32) {
    if high_contrast() {
        (t::HC_COLOR_NIGHT, *ON_SURFACE)
    } else {
        // The ruby of the buttons is too dark on this track to show how far it is.
        (shade::TINT_TRACK_FILL.get(), *ACCENT_TEXT)
    }
}

/// One entry of a row's menu.
pub(crate) struct Item<'a> {
    pub key: &'static str,
    pub icon: Icon,
    pub words: &'a str,
}

/// The menu that is open: what opened it, and the pass it was drawn in last.
type OpenMenu = (Id, u64);

fn open_menu_key() -> Id {
    Id::unique("work-open-menu")
}

/// Whether a menu of a row is open. Escape then closes the menu and not the page.
pub(crate) fn menu_is_open(ctx: &Context) -> bool {
    let now = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<OpenMenu>(open_menu_key()))
        .is_some_and(|(_, drawn)| drawn + 1 >= now)
}

/// The entry `n` of the menu that `trigger` opens.
#[cfg(test)]
pub(crate) fn menu_entry(trigger: Id, n: usize, key: &str) -> Id {
    trigger.with(("row", n, &key.to_owned()))
}

/// The menu of the button `trigger`, which was `used` in this pass.
pub(crate) fn menu(ctx: &Context, trigger: Id, used: bool, items: &[Item<'_>]) -> Option<usize> {
    let entries: Vec<PopoverItem> = items
        .iter()
        .map(|item| PopoverItem {
            id: item.key.to_owned(),
            label: item.words.to_owned(),
            count: None,
            selected: false,
            leading: PopoverLeading::Icon(item.icon),
        })
        .collect();
    menu_of(ctx, trigger, used, &entries)
}

/// [`menu`] with entries of which one may be the current one. It draws from the next pass on, so the
/// key that opened it does not pick its first entry too.
pub(crate) fn menu_of(
    ctx: &Context,
    trigger: Id,
    used: bool,
    items: &[PopoverItem],
) -> Option<usize> {
    let now = ctx.cumulative_pass_nr();
    if used && !items.is_empty() {
        popover::reset_focus_state(ctx, trigger);
        ctx.data_mut(|d| d.insert_temp::<OpenMenu>(open_menu_key(), (trigger, now)));
        ctx.request_repaint();
        return None;
    }
    let (open, drawn) = ctx.data(|d| d.get_temp::<OpenMenu>(open_menu_key()))?;
    if open != trigger {
        return None;
    }
    let mut stays = drawn + 1 >= now && !items.is_empty();
    let anchor = ctx.read_response(trigger).map(|r| r.rect);
    let picked = anchor
        .filter(|_| stays)
        .and_then(|anchor| popover::menu(ctx, trigger, anchor, items, &mut stays));
    ctx.data_mut(|d| {
        if stays {
            d.insert_temp::<OpenMenu>(open_menu_key(), (trigger, now));
        } else {
            d.remove::<OpenMenu>(open_menu_key());
        }
    });
    picked
}

/// Forgets the menu of `trigger`, if it is the open one.
pub(crate) fn close_menu(ctx: &Context, trigger: Id) {
    ctx.data_mut(|d| {
        let open = d.get_temp::<OpenMenu>(open_menu_key());
        if open.is_some_and(|(of, _)| of == trigger) {
            d.remove::<OpenMenu>(open_menu_key());
        }
    });
}

/// A question over the page. Answers whether Escape or a press beside it closes it.
pub(crate) fn question(ctx: &Context, id: &str, add: impl FnOnce(&mut Ui)) -> bool {
    const MOST: f32 = 460.0;
    let room = ctx.content_rect().width() - 2.0 * (DIALOG_MARGIN + space::M);
    let width = room.clamp(80.0, MOST);
    egui::Modal::new(Id::unique(id))
        .backdrop_color(widgets::dialog_scrim())
        .frame(Frame::new().inner_margin(Margin::same(DIALOG_MARGIN as i8)))
        .show(ctx, |ui| {
            widgets::glass_behind(
                ui,
                glass::Material::Panel,
                crate::theme::plugin_metrics::surface(t::RADIUS_SHEET),
                DIALOG_MARGIN,
                |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = crate::theme::plugin_metrics::gap(space::S);
                    add(ui);
                },
            );
        })
        .should_close()
}

/// What a question asks.
pub(crate) fn asks(ui: &mut Ui, title: &str) {
    ui.add(
        Label::new(
            egui::RichText::new(title)
                .font(bold(text::TITLE))
                .color(*ON_SURFACE),
        )
        .wrap(),
    );
}

pub(crate) fn body(ui: &mut Ui, words: &str, ink: Color32) {
    ui.add(
        Label::new(
            egui::RichText::new(words)
                .font(regular(text::BODY))
                .color(ink),
        )
        .wrap(),
    );
}

/// A question's answers: at the end in one line, or one under the other where they have no room. The
/// first one, which leaves everything as it is, takes the focus when asked to.
pub(crate) fn answers(ui: &mut Ui, acts: &[Act<'_>], focus_first: bool) -> Option<usize> {
    ui.add_space(crate::theme::plugin_metrics::gap(space::S));
    let room = ui.available_width();
    let line: f32 = acts.iter().map(|a| a.width(ui) + BUTTON_GAP).sum::<f32>() - BUTTON_GAP;
    let height = t::SIZE_TOUCH_MIN;
    let count = acts.len() as f32;
    let (size, places): (Vec2, Vec<Rect>) = if line <= room {
        let mut x = room - line;
        let places = acts
            .iter()
            .map(|act| {
                let place = Rect::from_min_size(pos2(x, 0.0), vec2(act.width(ui), height));
                x = place.right() + BUTTON_GAP;
                place
            })
            .collect();
        (vec2(room, height), places)
    } else {
        // The answer that does something first, the way back last, as on a phone.
        let places = (0..acts.len())
            .map(|n| {
                let from_top = (acts.len() - 1 - n) as f32 * (height + BUTTON_GAP);
                Rect::from_min_size(pos2(0.0, from_top), vec2(room, height))
            })
            .collect();
        (
            vec2(room, count * height + (count - 1.0) * BUTTON_GAP),
            places,
        )
    };
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
    let picked = show_acts(&mut inner, rect.min, &places, acts);
    if let (true, Some(first)) = (focus_first, acts.first()) {
        ui.ctx().memory_mut(|m| m.request_focus(first.id));
    }
    picked
}
