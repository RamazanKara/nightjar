//! One line of controls over a stream. It says as much as the window has room for: first the shortcut
//! goes, then the words beside the icons, and in a small window what is needed least moves into More.
//! An icon alone keeps its words for a screen reader and on hover. Nothing here is blurred.

use egui::{Color32, Id, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::theme::{
    ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE_VARIANT, high_contrast, radius, semibold, shade, space,
    text,
};
use crate::ui::design_tokens as t;
use crate::ui::widgets::{Size, Tone, focus_ring, paint_lift};
use crate::ui::{Icon, glass, icons};

use super::rows::Act;

/// What a control over the stream does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Do {
    Reveal,
    Release,
    Desktop,
    Apps,
    Display(u64),
    Mic,
    Files,
    Clipboard,
    Audience,
    Handoff,
    Restart,
    Pin,
    More,
    Disconnect,
    End,
}

/// The steps in which the line gets shorter. A part names the step that takes its words, and the one
/// that moves it into More.
pub(super) mod step {
    /// The long form goes: a shortcut, a state behind the name.
    pub const SHORT: u8 = 1;
    /// What is used all the time is known by its icon.
    pub const QUICK: u8 = 2;
    /// A state is its dot.
    pub const STATES: u8 = 3;
    /// The two ways to leave are icons.
    pub const LEAVE: u8 = 4;
    /// Nothing has words any more, and no lines stand between the groups.
    pub const ICONS: u8 = 5;
    pub const AUDIENCE: u8 = 6;
    pub const FILES: u8 = 7;
    pub const SWITCH: u8 = 8;
    pub const END: u8 = 9;
    pub const LAST: u8 = 10;
    /// It never leaves the line.
    pub const STAYS: u8 = u8::MAX;
}

const HEIGHT: f32 = t::SIZE_TOUCH_MIN;
const PAD: f32 = 10.0;
const ICON: f32 = 20.0;
const ICON_GAP: f32 = 6.0;
const GAP: f32 = space::XS;
const DOT: f32 = 8.0;
/// Around a segment, in the switch.
const INSET: f32 = 4.0;

/// The icons of the shared set, and two that only this line needs.
#[derive(Clone, Copy)]
pub(super) enum Mark {
    Icon(Icon),
    Clipboard,
    MicOff,
}

impl Mark {
    fn paint(self, painter: &Painter, rect: Rect, ink: Color32) {
        let s = rect.width() / 24.0;
        let at = |x: f32, y: f32| rect.min + vec2(x, y) * s;
        let stroke = Stroke::new((1.75 * s).max(1.2), ink);
        match self {
            Self::Icon(icon) => icons::paint(painter, icon, rect, ink),
            Self::Clipboard => {
                let board = Rect::from_min_max(at(5.2, 5.4), at(18.8, 20.6));
                painter.rect_stroke(board, 2.4 * s, stroke, StrokeKind::Middle);
                let clip = Rect::from_min_max(at(8.6, 3.2), at(15.4, 7.4));
                painter.rect_filled(clip, 1.3 * s, ink);
            }
            Self::MicOff => {
                icons::paint(painter, Icon::Mic, rect, ink);
                painter.line_segment([at(4.4, 4.0), at(19.6, 20.0)], stroke);
            }
        }
    }
}

pub(super) struct Button<'a> {
    pub what: Do,
    pub id: Id,
    pub mark: Mark,
    pub words: &'a str,
    /// Its words while there is all the room it wants, and always for a screen reader.
    pub long: Option<&'a str>,
    /// Stays beside the icon when the words are gone. Nothing while it is 0.
    pub count: usize,
    /// More about it, on hover.
    pub hint: Option<&'a str>,
    pub tone: Tone,
    /// The step that takes its words, and the one that takes it off the line.
    pub words_to: u8,
    pub stays_to: u8,
}

impl<'a> Button<'a> {
    pub(super) fn new(what: Do, id: &str, mark: Mark, words: &'a str) -> Self {
        Self {
            what,
            id: Id::unique(id),
            mark,
            words,
            long: None,
            count: 0,
            hint: None,
            tone: Tone::Bare,
            words_to: step::QUICK,
            stays_to: step::STAYS,
        }
    }

    fn name(&self) -> &'a str {
        self.long.unwrap_or(self.words)
    }

    fn shown(&self, at: u8) -> String {
        if at < self.words_to {
            let words = if at < step::SHORT {
                self.name()
            } else {
                self.words
            };
            words.to_owned()
        } else if self.count > 0 {
            self.count.to_string()
        } else {
            String::new()
        }
    }

    fn width(&self, ui: &Ui, at: u8) -> f32 {
        let shown = self.shown(at);
        if shown.is_empty() {
            HEIGHT
        } else {
            2.0 * PAD + ICON + ICON_GAP + words_width(ui, &shown)
        }
    }

    /// What it says on hover: its name where that is not to be read, and what comes of it.
    fn hover(&self, at: u8) -> Option<String> {
        let named = at < self.words_to && (at < step::SHORT || self.long.is_none());
        match (named, self.hint) {
            (true, None) => None,
            (true, Some(hint)) => Some(hint.to_owned()),
            (false, None) => Some(self.name().to_owned()),
            (false, Some(hint)) => Some(format!("{}\n{hint}", self.name())),
        }
    }

    fn show(&self, ui: &mut Ui, rect: Rect, at: u8) -> bool {
        let hover = self.hover(at);
        let mut act = Act::new(self.id, "")
            .said(self.name())
            .tone(self.tone)
            .least(rect.width())
            .size(Size {
                height: HEIGHT,
                pad: PAD,
                font: text::LABEL,
            });
        if let Some(hover) = &hover {
            act = act.hint(hover);
        }
        let used = act.show(ui, rect);
        let ink = self.tone.ink(false);
        let shown = self.shown(at);
        let middle = rect.center().y;
        if shown.is_empty() {
            let icon = Rect::from_center_size(rect.center(), vec2(ICON, ICON));
            self.mark.paint(ui.painter(), icon, ink);
            return used;
        }
        let words = set(ui, &shown, ink);
        let width = ICON + ICON_GAP + words.size().x;
        let left = rect.center().x - width / 2.0;
        let icon = Rect::from_min_size(pos2(left, middle - ICON / 2.0), vec2(ICON, ICON));
        self.mark.paint(ui.painter(), icon, ink);
        let from = pos2(icon.right() + ICON_GAP, middle - words.size().y / 2.0);
        ui.painter().galley(from, words, ink);
        used
    }
}

/// One of the views a workstation can be seen in.
pub(super) struct Choice<'a> {
    pub what: Do,
    pub id: Id,
    pub icon: Icon,
    pub words: &'a str,
    pub current: bool,
}

/// Something that is so at the moment. It takes no press.
pub(super) struct State<'a> {
    pub dot: Color32,
    pub words: &'a str,
    pub words_to: u8,
}

pub(super) enum Part<'a> {
    Button(Button<'a>),
    /// Views side by side, of which one is current.
    Switch(Vec<Choice<'a>>),
    States(Vec<State<'a>>),
}

impl Part<'_> {
    fn stays(&self, at: u8) -> bool {
        match self {
            Self::Button(button) => at < button.stays_to,
            Self::Switch(choices) => at < step::SWITCH && !choices.is_empty(),
            Self::States(states) => !states.is_empty(),
        }
    }

    fn width(&self, ui: &Ui, at: u8) -> f32 {
        match self {
            Self::Button(button) => button.width(ui, at),
            Self::Switch(choices) => {
                choices.iter().map(|c| choice_width(ui, c, at)).sum::<f32>()
                    + 2.0 * INSET * choices.len() as f32
            }
            Self::States(states) => {
                states.iter().map(|s| state_width(ui, s, at)).sum::<f32>()
                    + space::M * states.len().saturating_sub(1) as f32
                    + 2.0 * GAP
            }
        }
    }

    fn show(&self, ui: &mut Ui, rect: Rect, at: u8) -> Option<Do> {
        match self {
            Self::Button(button) => button.show(ui, rect, at).then_some(button.what),
            Self::Switch(choices) => show_switch(ui, rect, choices, at),
            Self::States(states) => {
                show_states(ui, rect, states, at);
                None
            }
        }
    }
}

fn set(ui: &Ui, words: &str, ink: Color32) -> std::sync::Arc<egui::Galley> {
    ui.painter()
        .layout_no_wrap(words.to_owned(), semibold(text::LABEL), ink)
}

fn words_width(ui: &Ui, words: &str) -> f32 {
    set(ui, words, Color32::PLACEHOLDER).size().x
}

fn choice_width(ui: &Ui, choice: &Choice<'_>, at: u8) -> f32 {
    if at < step::ICONS {
        words_width(ui, choice.words) + 2.0 * space::M
    } else {
        HEIGHT - 2.0 * INSET
    }
}

fn show_switch(ui: &mut Ui, rect: Rect, choices: &[Choice<'_>], at: u8) -> Option<Do> {
    let ctx = ui.ctx().clone();
    let r = f32::from(crate::theme::plugin_metrics::inset_u8(radius::SMALL));
    let mut shapes = Vec::new();
    glass::control(
        &mut shapes,
        &ctx,
        rect,
        f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
    );
    let mut x = rect.left() + INSET;
    let mut used = None;
    let mut drawn = Vec::with_capacity(choices.len());
    for choice in choices {
        let size = vec2(choice_width(ui, choice, at), rect.height() - 2.0 * INSET);
        let slot = Rect::from_min_size(pos2(x, rect.top() + INSET), size);
        x = slot.right() + 2.0 * INSET;
        // The whole height of the switch takes the press.
        let mut response = ui
            .interact(slot.expand(INSET), choice.id, Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, choice.current, choice.words)
        });
        let feel = glass::feel(&ctx, &response, 1.0, 1.0);
        if choice.current && high_contrast() {
            glass::rim(&mut shapes, &ctx, slot, r, 2.0, &|_| *ON_SURFACE);
        } else if choice.current {
            glass::solid(&mut shapes, &ctx, slot, r, shade::TINT_SEG_ON_FILL.get());
        }
        paint_lift(&mut shapes, &ctx, slot, r, feel.lift);
        let ink = if choice.current || feel.hovered || feel.focused {
            *ON_SURFACE
        } else {
            *ON_SURFACE_VARIANT
        };
        if at < step::ICONS {
            let words = set(ui, choice.words, ink);
            let from = slot.center() - words.size() / 2.0;
            shapes.push(Shape::galley(from, words, ink));
        } else {
            let icon = Rect::from_center_size(slot.center(), vec2(ICON, ICON));
            shapes.extend(icons::shapes(choice.icon, icon, ink));
            response = response.on_hover_text(choice.words);
        }
        if response.clicked() {
            used = Some(choice.what);
            crate::ui::feedback_hook::report(
                &ctx,
                nightjar_policy::ui_feedback_contract::Event::Confirm,
            );
        }
        drawn.push((slot, response));
    }
    ui.painter().extend(shapes);
    // Over its neighbour: the ring reaches past the segment.
    for (slot, response) in &drawn {
        focus_ring(
            ui,
            *slot,
            response,
            crate::theme::plugin_metrics::inset_u8(radius::SMALL),
        );
    }
    used
}

fn state_width(ui: &Ui, state: &State<'_>, at: u8) -> f32 {
    if at < state.words_to {
        DOT + ICON_GAP + words_width(ui, state.words)
    } else {
        DOT
    }
}

fn show_states(ui: &mut Ui, rect: Rect, states: &[State<'_>], at: u8) {
    let mut x = rect.left() + GAP;
    for state in states {
        let width = state_width(ui, state, at);
        let slot = Rect::from_min_size(pos2(x, rect.top()), vec2(width, rect.height()));
        x = slot.right() + space::M;
        let id = ui.scope_id().with(("work-bar-state", state.words));
        let reach = slot.expand2(vec2(space::M / 2.0, 0.0));
        let response = ui.interact(reach, id, Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, state.words));
        let middle = slot.center().y;
        let dot = Pos2::new(slot.left() + DOT / 2.0, middle);
        ui.painter().circle_filled(dot, DOT / 2.0, state.dot);
        if at < state.words_to {
            let words = set(ui, state.words, *ON_SURFACE);
            let from = pos2(slot.left() + DOT + ICON_GAP, middle - words.size().y / 2.0);
            ui.painter().galley(from, words, *ON_SURFACE);
        } else {
            let _ = response.on_hover_text(state.words);
        }
    }
}

/// The groups that have something at step `at`, with their parts.
fn on_line<'p, 'a>(groups: &'p [Vec<Part<'a>>], at: u8) -> Vec<Vec<&'p Part<'a>>> {
    groups
        .iter()
        .map(|group| {
            group
                .iter()
                .filter(|part| part.stays(at))
                .collect::<Vec<_>>()
        })
        .filter(|group| !group.is_empty())
        .collect()
}

/// Between two groups: a hairline with air, or only the usual gap where every point counts.
fn between(at: u8) -> f32 {
    if at < step::ICONS {
        2.0 * space::S + 1.0
    } else {
        GAP
    }
}

fn line_width(ui: &Ui, groups: &[Vec<Part<'_>>], at: u8) -> f32 {
    let groups = on_line(groups, at);
    let parts: f32 = groups
        .iter()
        .map(|group| {
            group.iter().map(|part| part.width(ui, at)).sum::<f32>()
                + GAP * (group.len() - 1) as f32
        })
        .sum();
    parts + between(at) * groups.len().saturating_sub(1) as f32
}

/// What was used on the line, how wide it is, and what had no room on it.
pub(super) struct Drawn {
    pub used: Option<Do>,
    pub width: f32,
    pub left_out: Vec<Do>,
}

/// Draws `groups` in one line no wider than `room`.
pub(super) fn show(ui: &mut Ui, room: f32, groups: &[Vec<Part<'_>>]) -> Drawn {
    let at = (0..step::LAST)
        .find(|&at| line_width(ui, groups, at) <= room)
        .unwrap_or(step::LAST);
    let width = line_width(ui, groups, at);
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
    let mut x = rect.left();
    let mut used = None;
    for (n, group) in on_line(groups, at).iter().enumerate() {
        if n > 0 {
            if at < step::ICONS {
                let middle = rect.center().y;
                ui.painter().vline(
                    x + between(at) / 2.0,
                    (middle - 12.0)..=(middle + 12.0),
                    Stroke::new(1.0, *OUTLINE_VARIANT),
                );
            }
            x += between(at);
        }
        for (n, part) in group.iter().enumerate() {
            if n > 0 {
                x += GAP;
            }
            let size = vec2(part.width(ui, at), HEIGHT);
            let place = Rect::from_min_size(pos2(x, rect.top()), size);
            used = part.show(ui, place, at).or(used);
            x = place.right();
        }
    }
    let mut left_out = Vec::new();
    for part in groups.iter().flatten().filter(|part| !part.stays(at)) {
        match part {
            Part::Button(button) => left_out.push(button.what),
            Part::Switch(choices) => left_out.extend(choices.iter().map(|c| c.what)),
            Part::States(_) => {}
        }
    }
    Drawn {
        used,
        width,
        left_out,
    }
}
