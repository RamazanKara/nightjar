//! The upright tiles of the row and of More: an icon, its name under it and how it stands. On the row they
//! have no fill of their own until something is on; what ends the game stands in danger's tone.

use std::borrow::Cow;
use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{Align, Color32, FontId, Galley, Id, Rect, Response, Sense, Ui, Vec2, pos2, vec2};

use super::super::control_center_cards::{self as cards, inks, ruby_ink};
use super::super::{Tone, design_tokens as tokens, focus_ring, glass, lift_shapes, space};
use crate::glyphs::{self, Icon};
use crate::theme::{high_contrast, obsidian_ruby as ob, regular, semibold, text};

/// The corners of a tile.
pub(super) const RADIUS: u8 = tokens::RADIUS_TILE as u8;
const ICON: f32 = 22.0;
/// What a tile's words keep to each of its edges.
pub(super) const AIR: f32 = 4.0;
/// The same for a name, and for one that would not fit else.
const NAME_AIR: f32 = 6.0;
const NAME_AIR_LEAST: f32 = 2.0;
/// The height of a controller button's name in a tile's corner.
const CAP_H: f32 = 20.0;

/// One thing the Control Center's row can do.
#[derive(Clone, Debug)]
pub struct Item<'a> {
    pub id: &'static str,
    pub icon: Icon,
    pub label: &'a str,
    /// How it stands, under its name.
    pub state: Option<Cow<'a, str>>,
    /// Some for a switch, and how it stands.
    pub on: Option<bool>,
    /// The controller button that does it too, in its corner.
    pub cap: Option<&'a str>,
    /// The keys that do it too: shown while pointed at, and read out.
    pub keys: Option<String>,
    /// It ends something on the PC.
    pub danger: bool,
    pub enabled: bool,
    /// Where the row is short of room, the highest goes first; 0 always stays.
    pub yields: u8,
}

impl<'a> Item<'a> {
    pub fn new(id: &'static str, icon: Icon, label: &'a str) -> Self {
        Self {
            id,
            icon,
            label,
            state: None,
            on: None,
            cap: None,
            keys: None,
            danger: false,
            enabled: true,
            yields: 0,
        }
    }

    /// The name and all that is said about it, for a screen reader.
    fn said(&self) -> String {
        let state = self
            .state
            .as_deref()
            .filter(|_| self.on.is_none() || self.id == "privacy_curtain");
        let more = [state, self.keys.as_deref()];
        let mut said = self.label.to_owned();
        for part in more.into_iter().flatten() {
            said.push_str(", ");
            said.push_str(part);
        }
        said
    }
}

/// A tile's own focus and interaction id, by what it does.
pub fn item_id(id: &str) -> Id {
    Id::unique(("control-center-item", id))
}

/// How a tile is drawn.
#[derive(Clone, Copy, Debug)]
pub(super) struct Look {
    /// The size of its name.
    pub font: f32,
    /// On a fill of its own at rest, as in More's grid.
    pub filled: bool,
}

/// `text` in the middle of `width` points, in at most `rows` lines.
pub(super) fn centred(
    ui: &Ui,
    text: &str,
    font: FontId,
    color: Color32,
    width: f32,
    rows: usize,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    job.wrap.max_rows = rows;
    job.halign = Align::Center;
    ui.painter().layout_job(job)
}

/// Han, kana or hangul, whose words break between any two signs.
fn is_sign(c: char) -> bool {
    c >= '\u{2e80}'
}

/// One word of such signs in two lines, broken as near its middle as it reads well: no line starts with a small
/// kana or a mark that belongs to the sign before it.
fn halved(word: &str) -> Option<String> {
    const TIED: &str = "ァィゥェォッャュョヮぁぃぅぇぉっゃゅょゎーン々、。";
    if word.contains(char::is_whitespace) || !word.contains(is_sign) {
        return None;
    }
    let middle = word.chars().count() as f32 / 2.0;
    let (_, at) = word
        .char_indices()
        .enumerate()
        .filter(|(place, (_, c))| *place > 0 && !TIED.contains(*c))
        .map(|(place, (at, _))| ((place as f32 - middle).abs(), at))
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    let (first, second) = word.split_at(at);
    Some(format!("{first}\n{second}"))
}

/// How narrow `text` can stand in two lines without a word that is broken.
pub(super) fn narrowest(ui: &Ui, text: &str, font: &FontId) -> f32 {
    let width = |text: String| {
        let laid = ui
            .painter()
            .layout_no_wrap(text, font.clone(), Color32::WHITE);
        laid.size().x
    };
    let words: Vec<&str> = text.split_whitespace().collect();
    // The space at the end of the first line needs its room too.
    let in_two = (1..words.len())
        .map(|at| width(words[..at].join(" ") + " ").max(width(words[at..].join(" "))))
        .min_by(f32::total_cmp);
    let narrow = in_two.unwrap_or_else(|| {
        // Han, kana and hangul can break between two of their signs: only a longer word has to.
        let most = if text.contains(is_sign) {
            6.0 * font.size
        } else {
            f32::INFINITY
        };
        width(text.to_owned()).min(most)
    });
    narrow.ceil()
}

/// How wide a tile has to be for its name at this size, and how it stands.
pub(super) fn need(ui: &Ui, item: &Item<'_>, size: f32) -> f32 {
    let state = item.state.as_deref().map_or(0.0, |state| {
        let font = regular(text::CAPTION);
        let laid = ui
            .painter()
            .layout_no_wrap(state.to_owned(), font, Color32::WHITE);
        laid.size().x
    });
    narrowest(ui, item.label, &semibold(size)).max(state) + 2.0 * AIR
}

/// The sizes a name may take below the one that is asked for.
const SMALLER: [f32; 3] = [11.5, 11.0, 10.5];

/// The room a name has on a tile `width` points wide.
fn name_room(width: f32) -> f32 {
    width - 2.0 * NAME_AIR_LEAST
}

/// Whether `name` stands on a tile `width` points wide without a word that is broken, however small.
pub(super) fn fits(ui: &Ui, name: &str, width: f32) -> bool {
    narrowest(ui, name, &semibold(SMALLER[2])) <= name_room(width)
}

/// A tile at `rect`, known by `id`.
pub(super) fn tile(ui: &Ui, rect: Rect, id: Id, item: &Item<'_>, look: Look) -> Response {
    let enabled = item.enabled && ui.is_enabled();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let mut response = ui.interact(rect, id, sense);
    if enabled {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let on = item.on == Some(true);
    let (ink, quiet) = inks();
    let (ink, quiet) = if item.danger {
        (Tone::Danger.ink(false), Tone::Danger.ink(false))
    } else if on {
        (ink, ruby_ink())
    } else {
        (ink, quiet)
    };
    let mark = if on { ruby_ink() } else { ink };
    surface(ui, rect, item, look, &response, enabled);

    let room = rect.width() - 2.0 * AIR;
    let state = item
        .state
        .as_deref()
        .map(|state| centred(ui, state, regular(text::CAPTION), quiet, room, 1));
    let state_h = state.as_ref().map_or(0.0, |state| state.size().y);
    // A word that is too long for the tile is written smaller, never broken.
    let most = name_room(rect.width());
    let font = [look.font]
        .into_iter()
        .chain(SMALLER)
        .find(|font| *font <= look.font && narrowest(ui, item.label, &semibold(*font)) <= most)
        .unwrap_or(SMALLER[2]);
    let room =
        (rect.width() - 2.0 * NAME_AIR).max(narrowest(ui, item.label, &semibold(font)).min(most));
    let mut name = centred(ui, item.label, semibold(font), ink, room, 2);
    if name.rows.len() > 1
        && let Some(two) = halved(item.label)
    {
        let even = centred(ui, &two, semibold(font), ink, most, 2);
        if !even.elided && even.rows.len() == 2 {
            name = even;
        }
    }
    let gap = space::XS;
    let mut high = ICON + gap + name.size().y + state_h;
    if high > rect.height() - 2.0 {
        name = centred(ui, item.label, semibold(font), ink, most, 1);
        high = ICON + gap + name.size().y + state_h;
    }
    let cut = name.elided || state.as_ref().is_some_and(|state| state.elided);
    let (x, top) = (rect.center().x, rect.center().y - high / 2.0);
    let mut painter = ui.painter().clone();
    if !enabled {
        painter.multiply_opacity(DISABLED);
    }
    let icon = Rect::from_center_size(pos2(x, top + ICON / 2.0), Vec2::splat(ICON));
    glyphs::icon(&painter, icon, item.icon, mark);
    let under = top + ICON + gap;
    let state_top = under + name.size().y;
    painter.galley(pos2(x, under), name, ink);
    if let Some(state) = state {
        painter.galley(pos2(x, state_top), state, quiet);
    }
    if let Some(cap) = item.cap {
        corner_cap(ui, rect, cap, false);
    }
    focus_ring(
        ui,
        rect,
        &response,
        crate::theme::plugin_metrics::surface_u8(RADIUS),
    );
    let (said, switch) = (item.said(), item.on);
    response.widget_info(|| match switch {
        Some(on) => egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, &said),
        None => egui::WidgetInfo::labeled(egui::Role::Button, enabled, &said),
    });
    match &item.keys {
        Some(keys) => response.on_hover_text(keys),
        None if cut => response.on_hover_text(item.said()),
        None => response,
    }
}

/// How much of its strength something keeps that can't be pressed now.
const DISABLED: f32 = 0.55;

fn surface(ui: &Ui, rect: Rect, item: &Item<'_>, look: Look, response: &Response, enabled: bool) {
    let (ctx, r) = (ui.ctx(), crate::theme::plugin::corner(f32::from(RADIUS)));
    let mut shapes = Vec::new();
    let on = item.on == Some(true);
    if item.danger {
        Tone::Danger.paint(&mut shapes, ctx, rect, r);
    } else if high_contrast() {
        // Black on black: an edge says where it ends, a wider ruby one that it is on.
        let (width, edge) = if on {
            (3.0, ob::HC_RUBY_TEXT)
        } else {
            (1.0, ob::GLASS_SOLID_RIM)
        };
        glass::rim(&mut shapes, ctx, rect, r, width, &|_| edge);
    } else if on {
        glass::solid(
            &mut shapes,
            ctx,
            rect,
            r,
            crate::theme::plugin::ink(ob::DRAWER_CARD_ACTIVE_FILL, crate::theme::MOON_CONTAINER),
        );
    } else if look.filled {
        glass::solid(
            &mut shapes,
            ctx,
            rect,
            r,
            crate::theme::plugin::ink(ob::DRAWER_CARD_FILL, crate::theme::SURFACE_HIGH),
        );
    }
    lift_shapes(
        &mut shapes,
        ctx,
        rect,
        r,
        enabled && response.hovered(),
        enabled && response.is_pointer_button_down_on(),
    );
    ui.painter().extend(shapes);
}

/// The name of the button that does it too, in the top corner of `rect`, where the icon in the middle leaves
/// it room.
fn corner_cap(ui: &Ui, rect: Rect, name: &str, on_ruby: bool) {
    let ink = if on_ruby { glass::on_play() } else { inks().1 };
    let words = cards::line(ui, name, semibold(text::CAPTION), ink, 48.0);
    let width = cap_width(&words);
    if rect.width() / 2.0 < ICON / 2.0 + 2.0 * AIR + width {
        return;
    }
    let min = rect.right_top() + vec2(-AIR - width, AIR);
    let cap = Rect::from_min_size(min, vec2(width, CAP_H));
    let fill = if on_ruby {
        crate::theme::plugin::ink(ob::RUBY_FILL_STRONG, crate::theme::MOON)
    } else {
        crate::theme::plugin::ink(ob::DRAWER_CARD_FILL, crate::theme::SURFACE_HIGH)
    };
    paint_cap(ui, cap, words, ink, fill);
}

/// A key's or a button's name on its own small surface.
fn paint_cap(ui: &Ui, cap: Rect, words: Arc<Galley>, ink: Color32, fill: Color32) {
    const R: f32 = 6.0;
    let mut shapes = Vec::new();
    if high_contrast() {
        glass::rim(&mut shapes, ui.ctx(), cap, R, 1.0, &|_| ink);
    } else {
        glass::solid(&mut shapes, ui.ctx(), cap, R, fill);
    }
    ui.painter().extend(shapes);
    ui.painter()
        .galley(glyphs::centred_on_ink(&words, cap.center()), words, ink);
}

/// Back to the stream: the main action, in ruby. Its icon stands over its name, or beside it where `rect` is
/// low; without room for words it is the icon alone. `back` is the key or button that does it too.
pub(super) fn resume(ui: &Ui, rect: Rect, back: Option<&str>) -> Response {
    let label = crate::strings::tr("Return to stream");
    let response = ui
        .interact(rect, item_id("close"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let (ctx, r) = (ui.ctx(), crate::theme::plugin::corner(f32::from(RADIUS)));
    let mut shapes = Vec::new();
    Tone::Primary.paint(&mut shapes, ctx, rect, r);
    lift_shapes(
        &mut shapes,
        ctx,
        rect,
        r,
        response.hovered(),
        response.is_pointer_button_down_on(),
    );
    ui.painter().extend(shapes);
    let ink = glass::on_play();
    let said = match back {
        Some(back) => format!("{label}, {back}"),
        None => label.to_owned(),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &said));
    let icon = |at| Rect::from_center_size(at, Vec2::splat(ICON));
    let center = rect.center();
    let mut cut = false;
    if rect.height() >= OVER_FROM {
        let two = || {
            let (font, room) = (semibold(text::LABEL), rect.width() - 2.0 * AIR);
            let whole = narrowest(ui, label, &font) <= room;
            whole.then(|| centred(ui, label, font, ink, room, 2))
        };
        let words = [text::CONTROL, text::LABEL]
            .into_iter()
            .map(|size| centred(ui, label, semibold(size), ink, rect.width() - 16.0, 1))
            .find(|words| !words.elided)
            .or_else(two)
            .filter(|words| !words.elided);
        cut = words.is_none();
        let words_h = words
            .as_ref()
            .map_or(0.0, |words| space::XS + words.size().y);
        let top = center.y - (ICON + words_h) / 2.0;
        glyphs::icon(
            ui.painter(),
            icon(pos2(center.x, top + ICON / 2.0)),
            Icon::Play,
            ink,
        );
        if let Some(words) = words {
            let at = pos2(center.x, top + ICON + space::XS);
            ui.painter().galley(at, words, ink);
        }
        if let Some(back) = back {
            corner_cap(ui, rect, back, true);
        }
    } else if rect.width() < 2.0 * rect.height() {
        glyphs::icon(ui.painter(), icon(center), Icon::Play, ink);
        cut = true;
    } else {
        let room = rect.width() - ICON - space::S - 2.0 * space::M;
        let mut words = cards::line(ui, label, semibold(text::CONTROL), ink, room);
        if words.elided {
            words = cards::lines(ui, label, semibold(text::LABEL), ink, room, 2);
        }
        cut |= words.elided;
        let wide = ICON + space::S + words.size().x;
        let left = center.x - wide / 2.0;
        glyphs::icon(
            ui.painter(),
            icon(pos2(left + ICON / 2.0, center.y)),
            Icon::Play,
            ink,
        );
        let at = pos2(left + ICON + space::S, center.y - words.size().y / 2.0);
        ui.painter().galley(at, words, ink);
    }
    let mut ring = Vec::new();
    if response.has_focus() {
        glass::focus(&mut ring, ctx, rect, r, true);
        ui.painter().extend(ring);
    }
    if cut {
        response.on_hover_text(label)
    } else {
        response
    }
}

/// From this height on [`resume`] stands its icon over its name.
const OVER_FROM: f32 = 64.0;

/// How wide [`resume`] is with its words, `height` points high.
pub(super) fn resume_width(ui: &Ui, height: f32) -> f32 {
    let label = crate::strings::tr("Return to stream");
    let words =
        ui.painter()
            .layout_no_wrap(label.to_owned(), semibold(text::CONTROL), Color32::WHITE);
    let icon = if height >= OVER_FROM {
        0.0
    } else {
        ICON + space::S
    };
    (words.size().x + icon + 2.0 * space::M).ceil()
}

/// An icon alone that can be pressed, across `rect`; `said` names it.
pub(super) fn icon_button(ui: &Ui, rect: Rect, id: Id, icon: Icon, said: &str) -> Response {
    let response = button(ui, rect, id, "", None, Under::Fill, true);
    let at = Rect::from_center_size(rect.center(), Vec2::splat(ICON));
    glyphs::icon(ui.painter(), at, icon, inks().0);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, said));
    response.on_hover_text(said)
}

/// What stands under a [`button`]'s words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Under {
    /// An action's fill.
    Fill,
    /// One of several, and whether it is the current one.
    Choice(bool),
    /// A switch, ruby while it is on.
    Switch(bool),
}

/// Words that can be pressed across `rect`, after the key or button that does it too (`cap`).
pub(super) fn button(
    ui: &Ui,
    rect: Rect,
    id: Id,
    label: &str,
    cap: Option<&str>,
    under: Under,
    enabled: bool,
) -> Response {
    let enabled = enabled && ui.is_enabled();
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let mut response = ui.interact(rect, id, sense);
    if enabled {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    let (ctx, r, high) = (
        ui.ctx(),
        crate::theme::plugin::corner(f32::from(RADIUS)),
        high_contrast(),
    );
    let (ink, quiet) = inks();
    let lit = response.hovered() || response.has_focus();
    let mut shapes = Vec::new();
    let color = match under {
        Under::Choice(chosen) => {
            if chosen {
                Tone::Selected.paint(&mut shapes, ctx, rect, r);
            }
            if chosen || lit { ink } else { quiet }
        }
        Under::Fill | Under::Switch(false) if high => {
            glass::rim(&mut shapes, ctx, rect, r, 1.0, &|_| ob::GLASS_SOLID_RIM);
            ink
        }
        Under::Switch(true) if high => {
            glass::rim(&mut shapes, ctx, rect, r, 3.0, &|_| ob::HC_RUBY_TEXT);
            ruby_ink()
        }
        Under::Switch(true) => {
            glass::solid(
                &mut shapes,
                ctx,
                rect,
                r,
                crate::theme::plugin::ink(
                    ob::DRAWER_CARD_ACTIVE_FILL,
                    crate::theme::MOON_CONTAINER,
                ),
            );
            ruby_ink()
        }
        Under::Fill | Under::Switch(false) => {
            glass::solid(
                &mut shapes,
                ctx,
                rect,
                r,
                crate::theme::plugin::ink(ob::DRAWER_CARD_FILL, crate::theme::SURFACE_HIGH),
            );
            ink
        }
    };
    let held = enabled && response.is_pointer_button_down_on();
    lift_shapes(
        &mut shapes,
        ctx,
        rect,
        r,
        enabled && response.hovered(),
        held,
    );
    ui.painter().extend(shapes);
    let mut painter = ui.painter().clone();
    if !enabled {
        painter.multiply_opacity(DISABLED);
    }
    let cap = cap.map(|name| cards::line(ui, name, semibold(text::CAPTION), quiet, 64.0));
    let cap_w = cap.as_ref().map_or(0.0, |cap| cap_width(cap) + space::S);
    let words = BUTTON_FONTS.into_iter().find_map(|(size, air)| {
        let (font, room) = (semibold(size), rect.width() - 2.0 * air - cap_w);
        let whole = narrowest(ui, label, &font) <= room;
        let words = whole.then(|| centred(ui, label, font, color, room, 2));
        words.filter(|words| !words.elided)
    });
    let words = words.unwrap_or_else(|| {
        let (size, air) = BUTTON_FONTS[BUTTON_FONTS.len() - 1];
        let room = rect.width() - 2.0 * air - cap_w;
        centred(ui, label, semibold(size), color, room, 2)
    });
    let left = rect.center().x - (cap_w + words.size().x) / 2.0;
    if let Some(cap) = cap {
        let size = vec2(cap_width(&cap), CAP_H);
        let at = Rect::from_min_size(pos2(left, rect.center().y - CAP_H / 2.0), size);
        paint_cap(
            ui,
            at,
            cap,
            quiet,
            crate::theme::plugin::ink(ob::DRAWER_PANEL_FILL, crate::theme::SURFACE),
        );
    }
    let x = left + cap_w + words.size().x / 2.0;
    let cut = words.elided;
    painter.galley(
        pos2(x, rect.center().y - words.size().y / 2.0),
        words,
        color,
    );
    focus_ring(
        ui,
        rect,
        &response,
        crate::theme::plugin_metrics::surface_u8(RADIUS),
    );
    response.widget_info(|| match under {
        Under::Fill => egui::WidgetInfo::labeled(egui::Role::Button, enabled, label),
        Under::Choice(on) => {
            egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, on, label)
        }
        Under::Switch(on) => egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, on, label),
    });
    if cut {
        response.on_hover_text(label)
    } else {
        response
    }
}

fn cap_width(words: &Galley) -> f32 {
    (words.size().x + 2.0 * 6.0).max(CAP_H)
}

/// The sizes a [`button`]'s words may take and what they keep to its edges then, the first that fits.
const BUTTON_FONTS: [(f32, f32); 6] = [
    (text::LABEL, space::S),
    (13.0, space::S),
    (text::CAPTION, space::S),
    (11.0, space::S),
    (11.0, space::XS),
    (10.5, space::XS),
];

/// How narrow a [`button`] can be without a word that is cut or broken.
pub(super) fn button_least(ui: &Ui, label: &str) -> f32 {
    let (size, air) = BUTTON_FONTS[BUTTON_FONTS.len() - 1];
    narrowest(ui, label, &semibold(size)) + 2.0 * air
}

/// How wide a [`button`] is with all its words on one line.
pub(super) fn button_width(ui: &Ui, label: &str, cap: Option<&str>) -> f32 {
    let words = |text: &str, size: f32| {
        let font = semibold(size);
        ui.painter()
            .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
    };
    let cap = cap.map_or(0.0, |cap| cap_width(&words(cap, text::CAPTION)) + space::S);
    (words(label, text::LABEL).size().x + cap + 2.0 * 14.0).ceil()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_word_of_signs_breaks_near_its_middle_where_it_reads_well() {
        for (word, two) in [
            ("スクリーンショット", Some("スクリーン\nショット")),
            ("クリップボード送信", Some("クリップ\nボード送信")),
            ("オーバーレイ", Some("オー\nバーレイ")),
            ("Bildschirmfoto", None),
            ("Send clipboard", None),
        ] {
            assert_eq!(super::halved(word).as_deref(), two, "{word}");
        }
    }
}
