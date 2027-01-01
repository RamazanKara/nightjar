//! How the stream stands, on its own small surface over the row: a mark and a word, then the frame rate, the
//! delay, the codec and the battery. Pressing it opens the diagnostics. While the stream struggles, the one
//! thing that helps at once stands beside it.

use std::sync::Arc;

use egui::{Color32, Galley, Id, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind};
use egui::{Ui, pos2, vec2};
use nightjar_policy::overlay::Health;
use nightjar_policy::stream_problems;
use rubylight_native_api::doctor::HostProblem;

use super::super::control_center_cards::{inks, line, lines};
use super::super::icons::{self, Icon};
use super::super::{design_tokens as tokens, focus_ring, glass, lift_shapes, space};
use super::geometry::Room;
use super::tile::narrowest;
use super::{Frame, Press, surface};
use crate::strings::tr;
use crate::theme::{high_contrast, obsidian_ruby as ob, radius, regular, semibold, text};

/// What the pill says. Its facts are the [`Frame`]'s line.
#[derive(Clone, Copy, Debug)]
pub struct Vitals {
    pub health: Health,
    /// What is left of this device's battery, in percent.
    pub battery: Option<u8>,
    /// What is left of the first controller's, where it says so.
    pub pad_battery: Option<u8>,
    /// The bitrate can be left to Nightjar, which is not choosing it now.
    pub can_ease: bool,
}

impl Default for Vitals {
    fn default() -> Self {
        Self {
            health: Health::Unknown,
            battery: None,
            pad_battery: None,
            can_ease: false,
        }
    }
}

impl Vitals {
    /// The light of a stream `measured` so while the PC says `problems` of it. `can_ease` as the
    /// field: no bitrate brings a missing picture back.
    pub fn new(
        measured: Health,
        problems: &[HostProblem],
        battery: Option<u8>,
        can_ease: bool,
    ) -> Self {
        Self {
            health: stream_problems::light(measured, problems),
            battery,
            pad_battery: None,
            can_ease: can_ease && !stream_problems::picture_gone(problems),
        }
    }

    pub(super) fn relief(&self) -> bool {
        self.can_ease && self.health == Health::Poor
    }

    pub(super) fn word(&self) -> &'static str {
        match self.health {
            Health::Unknown => tr("Streaming"),
            Health::Good => tr("Stream good"),
            Health::Fair => tr("Stream fair"),
            Health::Poor => tr("Stream struggling"),
        }
    }
}

pub(super) fn pill_id() -> Id {
    Id::unique("control-center-health")
}

const MARK: f32 = 10.0;
/// Between the mark and its word, and between two facts.
const MARK_GAP: f32 = 9.0;
const FACT_GAP: f32 = 14.0;
const PAD: f32 = space::L;
/// The battery: its body, the knob at its end and the room before its number.
const BATTERY: egui::Vec2 = vec2(20.0, 11.0);
const BATTERY_GAP: f32 = 8.0;
/// The controller that stands for its battery.
const PAD_ICON: f32 = 18.0;

/// The pill's height.
pub(super) fn height(room: &Room) -> f32 {
    room.target()
}

/// What fits of the pill in a width.
struct Words {
    word: Option<Arc<Galley>>,
    facts: Vec<Arc<Galley>>,
    pad_battery: Option<Arc<Galley>>,
    battery: Option<(u8, Arc<Galley>)>,
    width: f32,
}

/// The parts of the line of facts, the most telling first.
fn facts<'a>(frame: &Frame<'a>) -> impl Iterator<Item = &'a str> {
    frame.line.split(" · ").filter(|fact| !fact.is_empty())
}

/// The word and the facts that fit `room`, on one line, or the facts under the word.
fn words(ui: &Ui, frame: &Frame<'_>, vitals: &Vitals, room: f32, word: bool, two: bool) -> Words {
    let (ink, quiet) = inks();
    let laid = |text: &str| {
        let font = regular(text::LABEL);
        ui.painter().layout_no_wrap(text.to_owned(), font, quiet)
    };
    let word = word.then(|| {
        let font = semibold(text::CONTROL);
        line(ui, vitals.word(), font, ink, room - MARK - MARK_GAP)
    });
    let head = MARK + word.as_ref().map_or(0.0, |word| MARK_GAP + word.size().x);
    let mut left = if two { room } else { room - head };
    let mut under = 0.0;
    let mut take = |width: f32, first: bool| {
        // Under the word nothing stands before the first fact.
        let width = width + if first { 0.0 } else { FACT_GAP };
        let fits = width <= left;
        if fits {
            left -= width;
            under += width;
        }
        fits
    };
    let mut facts = facts(frame).map(laid);
    let mut shown: Vec<Arc<Galley>> = Vec::new();
    let mut next = facts.next();
    // The rate and the delay come before the batteries, and those before the rest.
    while let Some(fact) = next.take_if(|_| shown.len() < 2) {
        if !take(fact.size().x, two && shown.is_empty()) {
            break;
        }
        shown.push(fact);
        next = facts.next();
    }
    // The device's own battery first: where there is room for one, it is that.
    let battery = vitals.battery.map(|left| (left, laid(&format!("{left}%"))));
    let battery = battery.filter(|(_, words)| {
        let width = BATTERY.x + 2.0 + BATTERY_GAP + words.size().x;
        take(width, two && shown.is_empty())
    });
    let pad_battery = vitals.pad_battery.map(|left| laid(&format!("{left}%")));
    let pad_battery = pad_battery.filter(|words| {
        let width = PAD_ICON + BATTERY_GAP + words.size().x;
        take(width, two && shown.is_empty() && battery.is_none())
    });
    while let Some(fact) = next {
        if !take(fact.size().x, two && shown.is_empty()) {
            break;
        }
        shown.push(fact);
        next = facts.next();
    }
    let width = if two { head.max(under) } else { head + under };
    Words {
        word,
        facts: shown,
        pad_battery,
        battery,
        width,
    }
}

impl Words {
    fn paint(&self, ui: &Ui, rect: Rect, frame: &Frame<'_>, vitals: &Vitals, two: bool) {
        let (ink, quiet) = inks();
        let painter = ui.painter();
        let word_h = self.word.as_ref().map_or(0.0, |word| word.size().y);
        let fact_h = self.facts.first().map_or(0.0, |fact| fact.size().y);
        let (top, below) = if two && !self.facts.is_empty() {
            let from = rect.center().y - (word_h + 2.0 + fact_h) / 2.0;
            (from + word_h / 2.0, from + word_h + 2.0 + fact_h / 2.0)
        } else {
            (rect.center().y, rect.center().y)
        };
        let color = frame
            .telemetry_dot
            .map_or(quiet, |[r, g, b]| Color32::from_rgb(r, g, b));
        mark(
            painter,
            pos2(rect.left() + MARK / 2.0, top),
            vitals.health,
            color,
        );
        let mut x = rect.left() + MARK;
        if let Some(word) = &self.word {
            x += MARK_GAP;
            painter.galley(pos2(x, top - word_h / 2.0), word.clone(), ink);
            x += word.size().x;
        }
        let mut before = FACT_GAP;
        if two {
            (x, before) = (rect.left(), 0.0);
        }
        for fact in &self.facts {
            x += before;
            painter.galley(pos2(x, below - fact.size().y / 2.0), fact.clone(), quiet);
            x += fact.size().x;
            before = FACT_GAP;
        }
        if let Some(words) = &self.pad_battery {
            x += before;
            let at = pos2(x + PAD_ICON / 2.0, below);
            let icon = Rect::from_center_size(at, egui::Vec2::splat(PAD_ICON));
            icons::paint(painter, Icon::Controller, icon, quiet);
            x += PAD_ICON + BATTERY_GAP;
            painter.galley(pos2(x, below - words.size().y / 2.0), words.clone(), quiet);
            x += words.size().x;
            before = FACT_GAP;
        }
        if let Some((left, words)) = &self.battery {
            x += before;
            let body = Rect::from_center_size(pos2(x + BATTERY.x / 2.0, below), BATTERY);
            battery(painter, body, *left, quiet);
            x += BATTERY.x + 2.0 + BATTERY_GAP;
            painter.galley(pos2(x, below - words.size().y / 2.0), words.clone(), quiet);
        }
    }
}

/// The stream's health by shape as well as by colour, as the performance overlay marks it: a dot while it is
/// fine, a triangle and a cross when not.
fn mark(painter: &Painter, at: Pos2, health: Health, color: Color32) {
    let r = MARK / 2.0;
    match health {
        Health::Unknown | Health::Good => {
            painter.circle_filled(at, r, color);
        }
        Health::Fair => {
            let (x, y) = (r * 1.1, r);
            let corners = vec![at + vec2(0.0, -y), at + vec2(x, y), at + vec2(-x, y)];
            painter.add(Shape::convex_polygon(corners, color, Stroke::NONE));
        }
        Health::Poor => {
            let (arm, stroke) = (r * 0.85, Stroke::new(2.5, color));
            for way in [1.0, -1.0] {
                let end = vec2(arm, arm * way);
                painter.line_segment([at - end, at + end], stroke);
            }
        }
    }
}

fn battery(painter: &Painter, body: Rect, percent: u8, color: Color32) {
    painter.rect_stroke(body, 3, Stroke::new(1.5, color), StrokeKind::Inside);
    let knob = pos2(body.right() + 1.5, body.center().y);
    painter.rect_filled(Rect::from_center_size(knob, vec2(2.0, 5.0)), 1, color);
    let inner = body.shrink(3.0);
    let full = f32::from(percent.min(100)) / 100.0;
    let filled = inner.with_max_x(inner.left() + inner.width() * full);
    painter.rect_filled(filled, 1, color);
}

/// All that the pill says, for a screen reader: also what the row has no room for.
fn said(frame: &Frame<'_>, vitals: &Vitals) -> String {
    let mut said = format!("{}: {}", tr("Diagnostics"), vitals.word());
    for fact in facts(frame) {
        said.push_str(", ");
        said.push_str(fact);
    }
    if let Some(left) = vitals.pad_battery {
        said.push_str(&format!(", {} {left}%", tr("Controller")));
    }
    if let Some(left) = vitals.battery {
        said.push_str(&format!(", {left}%"));
    }
    said
}

fn pressable(ui: &Ui, rect: Rect, frame: &Frame<'_>, vitals: &Vitals) -> Response {
    let response = ui
        .interact(rect, pill_id(), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let mut shapes = Vec::new();
    let (hovered, held) = (response.hovered(), response.is_pointer_button_down_on());
    let r = f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    lift_shapes(&mut shapes, ui.ctx(), rect, r, hovered, held);
    ui.painter().extend(shapes);
    let enabled = ui.is_enabled();
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, enabled, said(frame, vitals))
    });
    response
}

/// The pill inside another surface, across `rect`. `word` leaves the mark's word out where the facts need the
/// room.
pub(super) fn within(
    ui: &Ui,
    rect: Rect,
    frame: &Frame<'_>,
    vitals: &Vitals,
    word: bool,
) -> Option<Press> {
    let response = pressable(ui, rect, frame, vitals);
    let inside = rect.shrink2(vec2(space::S, 0.0));
    let words = words(ui, frame, vitals, inside.width(), word, false);
    words.paint(ui, inside, frame, vitals, false);
    focus_ring(
        ui,
        rect,
        &response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
    response.clicked().then_some(Press::Health)
}

/// The pill on its own surface, its lower left corner at `at`, no wider than `room` points. Answers where it
/// stands.
pub(super) fn own(
    ui: &Ui,
    place: &Room,
    at: Pos2,
    room: f32,
    frame: &Frame<'_>,
    vitals: &Vitals,
) -> (Rect, Option<Press>) {
    let two = place.tv();
    let words = words(ui, frame, vitals, room - 2.0 * PAD, true, two);
    let size = vec2((words.width + 2.0 * PAD).ceil(), height(place));
    let rect = Rect::from_min_size(at - vec2(0.0, size.y), size);
    surface(ui, rect, corner());
    let response = pressable(ui, rect, frame, vitals);
    let inside = rect.shrink2(vec2(PAD, 0.0));
    words.paint(ui, inside, frame, vitals, two);
    focus_ring(ui, rect, &response, corner() as u8);
    (rect, response.clicked().then_some(Press::Health))
}

/// The corners of the small surfaces beside the row.
fn corner() -> f32 {
    crate::theme::plugin_metrics::surface(tokens::RADIUS_TILE)
}

/// How wide the pill is with its word alone.
pub(super) fn least_width(ui: &Ui, vitals: &Vitals) -> f32 {
    let font = semibold(text::CONTROL);
    let word = vitals.word().to_owned();
    let word = ui.painter().layout_no_wrap(word, font, Color32::WHITE);
    (MARK + MARK_GAP + word.size().x + 2.0 * PAD).ceil()
}

/// How wide [`relief`] is with all its words on one line.
pub(super) fn relief_width(ui: &Ui) -> f32 {
    let words = ui.painter().layout_no_wrap(
        tr("Use Auto bitrate").to_owned(),
        semibold(text::CONTROL),
        Color32::WHITE,
    );
    (words.size().x + 2.0 * PAD).ceil()
}

/// How narrow it can be, in two lines.
pub(super) fn relief_least(ui: &Ui) -> f32 {
    narrowest(ui, tr("Use Auto bitrate"), &semibold(text::LABEL)) + 2.0 * space::S
}

/// Leaves the bitrate to Nightjar: the one press that helps a stream that struggles. On its `own` surface over
/// the row, else a button on the sheet.
pub(super) fn relief(ui: &Ui, rect: Rect, own: bool) -> Option<Press> {
    let label = tr("Use Auto bitrate");
    if own {
        surface(ui, rect, corner());
    } else {
        let mut shapes = Vec::new();
        if high_contrast() {
            glass::rim(&mut shapes, ui.ctx(), rect, corner(), 1.0, &|_| {
                ob::GLASS_SOLID_RIM
            });
        } else {
            glass::solid(
                &mut shapes,
                ui.ctx(),
                rect,
                corner(),
                crate::theme::plugin::ink(ob::DRAWER_CARD_FILL, crate::theme::SURFACE_HIGH),
            );
        }
        ui.painter().extend(shapes);
    }
    let id = Id::unique("control-center-ease");
    // A long name stands in two lines where the room is short.
    let fonts = [(text::CONTROL, 1), (text::LABEL, 2)];
    words_button(ui, rect, id, label, &fonts).then_some(Press::AutoBitrate)
}

/// Something the stream or the PC has to say that still holds, at the bottom of `over`, `align`ed
/// there from left to right. Pressing it leads to where it can be answered.
pub(super) fn notice(
    ui: &Ui,
    place: &Room,
    over: Rect,
    align: egui::Align,
    notice: &str,
) -> Option<Press> {
    // A size of a picture stays in one line.
    let notice = &notice.replace(" × ", "\u{a0}×\u{a0}");
    let size = notice_size(ui, place, over.width(), notice);
    let aside = (over.width() - size.x) * align.to_factor();
    let rect = Rect::from_min_size(over.left_bottom() + vec2(aside, -size.y), size);
    surface(ui, rect, corner());
    let id = Id::unique("control-center-notice");
    let fonts = [(text::LABEL, NOTICE_ROWS)];
    words_button(ui, rect, id, notice, &fonts).then_some(Press::Notice)
}

/// The lines a notice has at most.
const NOTICE_ROWS: usize = 3;

/// How large [`notice`] gets in `width`.
pub(super) fn notice_size(ui: &Ui, place: &Room, width: f32, notice: &str) -> egui::Vec2 {
    const MOST: f32 = 560.0;
    let wide = width.min(MOST) - 2.0 * PAD;
    let font = semibold(text::LABEL);
    let words = lines(ui, notice, font, inks().0, wide, NOTICE_ROWS);
    let high = height(place).max(words.size().y + 2.0 * space::S);
    vec2(words.size().x + 2.0 * PAD, high).ceil()
}

/// Words across `rect` that can be pressed, in the first of `fonts`, each a size and its lines, that has room
/// for them.
fn words_button(ui: &Ui, rect: Rect, id: Id, label: &str, fonts: &[(f32, usize)]) -> bool {
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let (hovered, held) = (response.hovered(), response.is_pointer_button_down_on());
    let mut shapes = Vec::new();
    lift_shapes(&mut shapes, ui.ctx(), rect, corner(), hovered, held);
    ui.painter().extend(shapes);
    let (ink, _) = inks();
    let room = rect.width() - 2.0 * space::S;
    let laid = |(size, rows): (f32, usize)| lines(ui, label, semibold(size), ink, room, rows);
    let mut words = laid(fonts[0]);
    for font in &fonts[1..] {
        if words.elided {
            words = laid(*font);
        }
    }
    let at = rect.center() - words.size() / 2.0;
    ui.painter().galley(at, words, ink);
    let enabled = ui.is_enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    focus_ring(ui, rect, &response, corner() as u8);
    response.clicked()
}
