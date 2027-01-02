//! Buttons: flat fills without an outline, one ruby for the main action, neutral for everything else,
//! and the segmented control. All of them share one lift, one press and one focus ring.

use super::*;

/// What a button is filled with, and so how it reacts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    /// The one main action: ruby.
    Primary,
    /// Every other action.
    Quiet,
    /// No fill until pointed at, in quieter ink: a link back, a choice that is not the current one.
    Plain,
    /// No fill until pointed at, in full ink: an icon on its own.
    Bare,
    /// The current choice among several: a stronger neutral with full ink.
    Selected,
    /// The action that can't be taken back (Remove PC, Quit game).
    Danger,
}

impl Tone {
    /// The words' colour, `lit` under the pointer, on focus or while held.
    pub(crate) fn ink(self, lit: bool) -> Color32 {
        match self {
            Tone::Primary => glass::on_play(),
            Tone::Quiet | Tone::Bare | Tone::Selected => *ON_SURFACE,
            Tone::Plain if lit => *ON_SURFACE,
            Tone::Plain => *ON_SURFACE_VARIANT,
            Tone::Danger => *ON_ERROR_CONTAINER,
        }
    }

    /// The fill at rest. High contrast draws an edge instead of a step in the ramp.
    pub(crate) fn paint(self, out: &mut Vec<egui::Shape>, ctx: &egui::Context, rect: Rect, r: f32) {
        let high = high_contrast();
        match self {
            Tone::Primary => glass::play(out, ctx, rect, r),
            Tone::Quiet => glass::control(out, ctx, rect, r),
            Tone::Plain | Tone::Bare => {}
            Tone::Selected if high => {
                glass::solid(out, ctx, rect, r, *SURFACE_LOWEST);
                glass::rim(out, ctx, rect, r, 2.0, &|_| *ON_SURFACE);
            }
            Tone::Selected => {
                glass::solid(out, ctx, rect, r, shade::TINT_SELECTED_FILL.get());
            }
            Tone::Danger => {
                glass::solid(out, ctx, rect, r, *ERROR_CONTAINER);
                if high {
                    glass::rim(out, ctx, rect, r, 2.0, &|_| *ERROR);
                }
            }
        }
    }
}

/// A button's size: its height, side padding and type. Its corner is every control's.
#[derive(Clone, Copy)]
pub(crate) struct Size {
    pub height: f32,
    pub pad: f32,
    pub font: f32,
}

impl Size {
    pub(crate) const CONTROL: Size = Size {
        height: CONTROL_HEIGHT,
        pad: 18.0,
        font: text::CONTROL,
    };
    /// The buttons of a stage.
    pub(crate) const STAGE: Size = Size {
        height: 52.0,
        pad: 18.0,
        font: text::BODY,
    };
    /// Play or Resume on a stage.
    pub(crate) const PLAY: Size = Size {
        pad: 26.0,
        ..Size::STAGE
    };
    /// A button inside a row, or one of several choices in a line.
    pub(crate) const COMPACT: Size = Size {
        height: 40.0,
        pad: 14.0,
        font: text::LABEL,
    };

    fn icon(self) -> f32 {
        if self.height < CONTROL_HEIGHT {
            18.0
        } else if self.font > text::BODY {
            self.font * 1.25
        } else {
            20.0
        }
    }

    /// How wide a button with `words` is, for a row that has to know before it draws.
    pub(crate) fn width(self, ui: &Ui, icon: bool, words: &str) -> f32 {
        let icon = icon.then_some(Icon::Play);
        Face::new(icon, words, Tone::Quiet, self).width(ui)
    }
}

/// Between a button's icon and its words, and how much closer to the edge an icon stands than words:
/// its glyph has air of its own.
const ICON_GAP: f32 = 9.0;
const ICON_INSET: f32 = 3.0;
const COUNT_GAP: f32 = 7.0;

/// What a button shows and how it stands.
#[derive(Clone, Copy)]
pub(crate) struct Face<'a> {
    icon: Option<Icon>,
    trailing: bool,
    /// As given: translate them first.
    words: &'a str,
    /// A count after the words, in a quieter colour (a filter's games).
    count: Option<usize>,
    tone: Tone,
    size: Size,
    /// What a screen reader says where the words are missing or say too little.
    said: Option<&'a str>,
    /// What it started still runs: a spinner stands for its icon.
    working: bool,
    /// It stands over a game's art, where the usual neutral fill would drown by day.
    on_art: bool,
}

impl<'a> Face<'a> {
    pub(crate) const fn new(icon: Option<Icon>, words: &'a str, tone: Tone, size: Size) -> Self {
        Self {
            icon,
            trailing: false,
            words,
            count: None,
            tone,
            size,
            said: None,
            working: false,
            on_art: false,
        }
    }

    pub(crate) const fn trailing(mut self) -> Self {
        self.trailing = true;
        self.size.pad = 6.;
        self
    }

    pub(crate) const fn said(mut self, said: &'a str) -> Self {
        self.said = Some(said);
        self
    }

    pub(crate) const fn working(mut self, working: bool) -> Self {
        self.working = working;
        self
    }

    pub(crate) const fn on_art(mut self, over: bool) -> Self {
        self.on_art = over;
        self
    }

    pub(crate) const fn count(mut self, count: Option<usize>) -> Self {
        self.count = count;
        self
    }

    fn glyph(&self) -> f32 {
        if self.words.is_empty() && self.size.height >= 80. {
            return self.size.height * 0.44;
        }
        if self.words.is_empty() {
            self.size.icon().max(LONE_ICON.min(self.size.height * 0.5))
        } else {
            self.size.icon()
        }
    }

    /// Keep a short default label whole in the space beside Play on a phone.
    /// Returns false if even the smallest step needs its own row.
    pub(crate) fn fit_label(&mut self, ui: &Ui, width: f32) -> bool {
        let fixed = self.glyph() + ICON_GAP - ICON_INSET;
        let words = self.width(ui) - 2. * self.size.pad - fixed;
        let available = width - 2. * self.size.pad.min(10.) - fixed;
        let scale = available / words;
        self.size.font *= scale.clamp(0.7, 1.);
        scale >= 0.7
    }

    /// The width it asks for: a square without words.
    pub(crate) fn width(&self, ui: &Ui) -> f32 {
        if self.words.is_empty() {
            return self.size.height;
        }
        let measure = |text: &str, font: egui::FontId| {
            ui.painter()
                .layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER)
                .size()
                .x
        };
        let icon = if self.icon.is_some() {
            self.glyph() + ICON_GAP - ICON_INSET
        } else {
            0.0
        };
        let count = self.count.map_or(0.0, |n| {
            COUNT_GAP + measure(&n.to_string(), regular(self.size.font))
        });
        self.size.pad * 2.0 + icon + measure(self.words, semibold(self.size.font)) + count
    }
}

/// An icon without words, on a control of the usual height.
const LONE_ICON: f32 = 21.0;

/// Says while the page is drawn whether something stands over it. That dims all of the page alike, so its
/// controls take no press but keep their look.
pub(in crate::ui) fn cover_page(ctx: &egui::Context, covered: bool) {
    ctx.data_mut(|d| d.insert_temp(covered_id(), covered));
}

fn covered_id() -> Id {
    Id::unique("page-covered")
}

fn page_is_covered(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp(covered_id())).unwrap_or(false)
}

/// A button at `rect`, known by `id` wherever it stands. One that is not `enabled` keeps its place and
/// says so.
pub(crate) fn button_in(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    face: Face<'_>,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui.interact(rect, id, sense);
    finish_button(ui, rect, response, face, enabled)
}

/// What a button at `rect` looks like, for a press that belongs to what it stands on.
pub(crate) fn face_in(ui: &Ui, rect: Rect, id: Id, face: Face<'_>, enabled: bool) {
    let response = ui.interact(rect, id, Sense::hover());
    paint_button(ui, rect, &response, face, enabled);
}

/// [`button_in`] as a picture of it: nothing presses it, and the focus passes it by.
pub(crate) fn still_button(ui: &Ui, rect: Rect, id: Id, face: Face<'_>) {
    let response = ui.interact(rect, id, Sense::empty());
    paint_button(ui, rect, &response, face, true);
}

/// A button drawn the launcher's way, with an optional icon before the words. The words are shown as
/// given (translate them first).
pub(crate) fn button(
    ui: &mut Ui,
    icon: Option<Icon>,
    words: &str,
    tone: Tone,
    size: Size,
) -> Response {
    button_with(ui, None, icon, words, None, tone, size)
}

/// [`button`] with a count after the words. With an `id` the button is that one wherever it lands in its
/// row, so the focus stays on it when the buttons before it change; without, it is known by its place.
pub(crate) fn button_with(
    ui: &mut Ui,
    id: Option<egui::Id>,
    icon: Option<Icon>,
    words: &str,
    count: Option<usize>,
    tone: Tone,
    size: Size,
) -> Response {
    button_at_least(ui, id, icon, words, count, tone, size, 0.0)
}

/// [`button_with`] at least `min_width` wide, its content in the middle: the keys of a pad line up.
#[allow(clippy::too_many_arguments)]
pub(crate) fn button_at_least(
    ui: &mut Ui,
    id: Option<egui::Id>,
    icon: Option<Icon>,
    words: &str,
    count: Option<usize>,
    tone: Tone,
    size: Size,
    min_width: f32,
) -> Response {
    let face = Face::new(icon, words, tone, size).count(count);
    let space = vec2(face.width(ui).max(min_width), size.height);
    let (slot, response) = match id {
        Some(id) => {
            let (_, rect) = ui.allocate_space(space);
            (rect, ui.interact(rect, id, Sense::click()))
        }
        None => ui.allocate_exact_size(space, Sense::click()),
    };
    finish_button(ui, slot, response, face, true)
}

/// Says, draws and reports a button whose place and press are known. `works` is false where what it does is
/// off, whatever stands over the page.
fn finish_button(ui: &Ui, slot: Rect, response: Response, face: Face<'_>, works: bool) -> Response {
    let enabled = works && ui.is_enabled();
    let response = if enabled {
        response.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        response
    };
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, enabled, face.said.unwrap_or(face.words))
    });
    if ui.is_rect_visible(slot) {
        let lit = enabled || works && page_is_covered(ui.ctx());
        paint_button(ui, slot, &response, face, lit);
    }
    if response.clicked() {
        super::super::feedback_hook::report(
            ui.ctx(),
            nightjar_policy::ui_feedback_contract::Event::Confirm,
        );
    }
    response
}

fn paint_button(ui: &Ui, slot: Rect, response: &Response, face: Face<'_>, enabled: bool) {
    let ctx = ui.ctx();
    let size = face.size;
    // A primary action that is off (Play for a game the PC lacks) goes neutral, so a faded ruby never
    // reads as something to press. Danger the same.
    let tone = if enabled || !matches!(face.tone, Tone::Primary | Tone::Danger) {
        face.tone
    } else {
        Tone::Quiet
    };
    let feel = glass::feel(ctx, response, 1.0, 1.0);
    // A wide, focused action must leave room for the ring and the next button.
    let scale = feel.scale.min(1. + 10. / slot.width().max(1.));
    let rect = glass::scaled_rect(slot, scale);
    let ink = if enabled {
        tone.ink(feel.hovered || feel.focused || feel.pressed)
    } else {
        *OUTLINE
    };
    let font = if tone == Tone::Selected && high_contrast() {
        bold(size.font)
    } else {
        semibold(size.font)
    };
    let glyph = face.glyph();
    let has_icon = face.icon.is_some() || face.working;
    let icon_w = match has_icon {
        true if face.words.is_empty() => glyph,
        true => glyph + ICON_GAP - ICON_INSET,
        false => 0.0,
    };
    let count = face.count.map(|n| {
        ui.painter()
            .layout_no_wrap(n.to_string(), regular(size.font), Color32::PLACEHOLDER)
    });
    let count_w = count.as_ref().map_or(0.0, |c| COUNT_GAP + c.size().x);
    // Words with less room than they need end in an ellipsis and keep some air at the sides.
    let mut job =
        egui::text::LayoutJob::simple_singleline(face.words.to_owned(), font, Color32::PLACEHOLDER);
    let air = size.pad.min(10.0);
    job.wrap = egui::text::TextWrapping::truncate_at_width(
        (slot.width() - 2.0 * air - icon_w - count_w).max(1.0) + 0.5,
    );
    let label = ui.painter().layout_job(job);
    let content = icon_w + label.size().x + count_w;
    let r = crate::theme::plugin::active().map_or(f32::from(radius::CONTROL), |p| {
        f32::from(p.shape.control).min(rect.height() * 0.5)
    });
    let mut shapes = Vec::new();
    if face.on_art && tone == Tone::Quiet && look() == Look::Day {
        let fill = design_tokens::DAY_TINT_GROUP_ON_ART_FILL;
        glass::solid(&mut shapes, ctx, rect, r, fill);
    } else {
        tone.paint(&mut shapes, ctx, rect, r);
    }
    paint_lift(&mut shapes, ctx, rect, r, feel.lift);
    let mut x = rect.center().x - content / 2.0;
    if has_icon {
        let inset = if face.words.is_empty() {
            0.0
        } else {
            ICON_INSET
        };
        let at = Rect::from_center_size(
            Pos2::new(
                if face.trailing {
                    x + content - glyph / 2.
                } else {
                    x - inset + glyph / 2.0
                },
                rect.center().y,
            ),
            Vec2::splat(glyph),
        );
        if face.working {
            shapes.push(ink_spinner(ctx, at.center(), glyph / 2.0 - 1.0, ink));
        } else if let Some(icon) = face.icon {
            shapes.extend(icons::shapes(icon, at, ink));
        }
        if !face.trailing {
            x += icon_w;
        }
    }
    let mut line = |galley: Arc<egui::Galley>, ink: Color32| {
        let at = Pos2::new(x, rect.center().y - galley.size().y / 2.0);
        x += galley.size().x + COUNT_GAP;
        shapes.push(egui::Shape::galley(at, galley, ink));
    };
    line(label, ink);
    if let Some(count) = count {
        let quiet = if tone == Tone::Primary {
            ink
        } else {
            *ON_SURFACE_VARIANT
        };
        line(count, quiet);
    }
    ui.painter().extend(shapes);
    if let Some(bounds) = focus_bounds(ctx, rect, response) {
        let mut ring = Vec::new();
        glass::focus(&mut ring, ctx, bounds, r, tone == Tone::Primary);
        ui.painter().extend(ring);
    }
}

/// A spinner in the ink of what it stands on; still under reduced motion.
fn ink_spinner(ctx: &egui::Context, center: Pos2, radius: f32, ink: Color32) -> egui::Shape {
    const POINTS: usize = 24;
    const TURN_SECONDS: f64 = 0.9;
    let motion = spring::motion(ctx);
    let time = if motion { ctx.input(|i| i.time) } else { 0.0 };
    let start = (time / TURN_SECONDS).fract() as f32 * std::f32::consts::TAU;
    let line: Vec<Pos2> = (0..=POINTS)
        .map(|n| {
            let a = start + n as f32 / POINTS as f32 * std::f32::consts::PI * 1.5;
            center + radius * vec2(a.cos(), a.sin())
        })
        .collect();
    if motion {
        ctx.request_repaint();
    }
    egui::Shape::line(line, Stroke::new(2.0, ink))
}

pub(crate) fn primary_button(ui: &mut Ui, text: &str) -> Response {
    button(ui, None, tr(text), Tone::Primary, Size::CONTROL)
}

/// A fixed button can change targets when a poll arrives in the same frame as Enter
/// or between pointer down and release. Keep focus, but accept only the action shown.
pub(crate) fn clicked_for(response: &Response, target: impl std::hash::Hash) -> bool {
    let target = egui::util::hash(target);
    let held = response.is_pointer_button_down_on();
    let unchanged = response.ctx.data_mut(|data| {
        let last = data.get_temp_mut_or_insert_with(response.id.with("action-target"), || target);
        let same = *last == target;
        if !held {
            *last = target;
        }
        same
    });
    response.clicked() && unchanged
}

pub(crate) fn quiet_button(ui: &mut Ui, text: &str) -> Response {
    button(ui, None, tr(text), Tone::Quiet, Size::CONTROL)
}

pub(crate) fn danger_button(ui: &mut Ui, text: &str) -> Response {
    button(ui, None, tr(text), Tone::Danger, Size::CONTROL)
}

/// A second thought beside other actions (Clear, Dismiss): words alone until pointed at.
pub(in crate::ui) fn text_button(ui: &mut Ui, text: &str) -> Response {
    button(
        ui,
        None,
        tr(text),
        Tone::Plain,
        Size {
            pad: 12.0,
            ..Size::COMPACT
        },
    )
}

/// A key of a PIN's pad: an icon or a digit in its middle, known to a screen reader by `said`.
pub(crate) fn pin_key(
    ui: &mut Ui,
    icon: Option<Icon>,
    words: &str,
    said: &str,
    tone: Tone,
    size: Vec2,
) -> Response {
    let look = Size {
        height: size.y,
        pad: 0.0,
        font: 24.0,
    };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let face = Face::new(icon, words, tone, look).said(said);
    finish_button(ui, rect, response, face, true)
}

/// An icon button in a corner of a surface (a sheet's close): `rect` is its place.
pub(crate) fn round_button(ui: &mut Ui, rect: Rect, icon: Icon, said: &str) -> Response {
    round_button_working(ui, rect, icon, said, false)
}

/// [`round_button`] with a spinner for its icon while what it does is `working`.
fn round_button_working(
    ui: &mut Ui,
    rect: Rect,
    icon: Icon,
    said: &str,
    working: bool,
) -> Response {
    let look = Size {
        height: rect.height(),
        ..Size::CONTROL
    };
    let face = Face::new(Some(icon), "", Tone::Quiet, look)
        .said(said)
        .working(working);
    let id = ui.scope_id().with(("corner", said));
    button_in(ui, rect, id, face, true).on_hover_text(said)
}

/// An icon that stands on the page or on art, with a fill only while pointed at.
pub(in crate::ui) fn quiet_icon(
    ui: &mut Ui,
    rect: Rect,
    id: Id,
    glyph: Icon,
    label: &str,
    enabled: bool,
) -> Response {
    quiet_icon_inset(ui, rect, 0.0, id, glyph, label, enabled)
}

/// [`quiet_icon`] with no room around it: its focus ring goes round `rect` less `inset`.
pub(in crate::ui) fn quiet_icon_inset(
    ui: &mut Ui,
    rect: Rect,
    inset: f32,
    id: Id,
    glyph: Icon,
    label: &str,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let response = ui
        .interact(rect, id, sense)
        .on_hover_text(label)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let feel = glass::feel(ui.ctx(), &response, 1.0, 1.0);
    let rect = glass::scaled_rect(rect, feel.scale);
    let mut shapes = Vec::new();
    paint_lift(
        &mut shapes,
        ui.ctx(),
        rect,
        f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
        feel.lift,
    );
    let ink = if enabled { *ON_SURFACE } else { *OUTLINE };
    let at = Rect::from_center_size(rect.center(), Vec2::splat(21.0));
    shapes.extend(icons::shapes(glyph, at, ink));
    ui.painter().extend(shapes);
    focus_ring(
        ui,
        rect.shrink(inset),
        &response,
        crate::theme::plugin_metrics::control_u8(radius::CONTROL),
    );
    response
}

/// A link in running text (How to connect): full ink on a line, neutral as every link.
pub(in crate::ui) fn link_button(ui: &mut Ui, text: &str) -> Response {
    let words = ui.painter().layout_no_wrap(
        tr(text).to_owned(),
        semibold(text::LABEL),
        Color32::PLACEHOLDER,
    );
    let (rect, response) = ui.allocate_exact_size(vec2(words.size().x, 32.0), Sense::click());
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tr(text)));
    if ui.is_rect_visible(rect) {
        let lit = super::super::safe_area::shows_hover(ui.ctx(), response.hovered());
        let at = Pos2::new(rect.left(), rect.center().y - words.size().y / 2.0);
        let line = at.y + words.size().y + 0.5;
        let width = words.size().x;
        ui.painter().galley(at, words, *ON_SURFACE);
        let ink = if lit { *ON_SURFACE } else { *OUTLINE };
        ui.painter().hline(
            rect.left()..=rect.left() + width,
            line,
            Stroke::new(1.0, ink),
        );
    }
    focus_ring(
        ui,
        rect,
        &response,
        crate::theme::plugin_metrics::inset_u8(radius::SMALL),
    );
    response
}

/// Choices side by side of which one is current, in one control: `current` stands on a lighter fill.
/// Returns the one picked this frame and every segment's response, in order. Segments share the
/// width `fill` gives them, or take what their words need.
pub(crate) fn segments(
    ui: &mut Ui,
    id: Id,
    labels: &[&str],
    current: Option<usize>,
    fill: Option<f32>,
) -> (Option<usize>, Vec<Response>) {
    // Every choice is as high as the control with 18 beside its words; the current one's fill keeps 4 to that.
    const PAD: f32 = 4.0;
    const GAP: f32 = 2.0 * PAD;
    const HEIGHT: f32 = CONTROL_HEIGHT - 2.0 * PAD;
    const SIDE: f32 = 14.0;
    let ctx = ui.ctx().clone();
    let galleys: Vec<Arc<egui::Galley>> = labels
        .iter()
        .enumerate()
        .map(|(n, words)| {
            let font = if high_contrast() && current == Some(n) {
                bold(text::LABEL)
            } else {
                semibold(text::LABEL)
            };
            ui.painter()
                .layout_no_wrap((*words).to_owned(), font, Color32::PLACEHOLDER)
        })
        .collect();
    let count = labels.len().max(1) as f32;
    let gaps = GAP * (count - 1.0);
    let natural: f32 = galleys.iter().map(|g| g.size().x + 2.0 * SIDE).sum();
    let width = fill.unwrap_or(natural + gaps + 2.0 * PAD);
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT + 2.0 * PAD), Sense::hover());
    let mut shapes = Vec::new();
    glass::control(
        &mut shapes,
        &ctx,
        rect,
        f32::from(crate::theme::plugin_metrics::control_u8(radius::CONTROL)),
    );
    // What is left over is shared, so every segment keeps the air around its own words.
    let extra = (width - 2.0 * PAD - gaps - natural) / count;
    let mut x = rect.left() + PAD;
    let mut picked = None;
    let mut responses = Vec::with_capacity(labels.len());
    let r = f32::from(crate::theme::plugin_metrics::inset_u8(radius::SMALL));
    for (n, galley) in galleys.into_iter().enumerate() {
        let on = current == Some(n);
        let size = vec2(galley.size().x + 2.0 * SIDE + extra, HEIGHT);
        let slot = Rect::from_min_size(Pos2::new(x, rect.top() + PAD), size);
        x += size.x + GAP;
        // The whole height of the control takes the press.
        let response = ui
            .interact(
                slot.expand2(vec2(GAP / 2.0, PAD)),
                id.with(n),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), on, labels[n])
        });
        let feel = glass::feel(&ctx, &response, 1.0, 1.0);
        if on && high_contrast() {
            glass::rim(&mut shapes, &ctx, slot, r, 2.0, &|_| *ON_SURFACE);
        } else if on {
            glass::solid(&mut shapes, &ctx, slot, r, shade::TINT_SEG_ON_FILL.get());
        }
        paint_lift(&mut shapes, &ctx, slot, r, feel.lift);
        let ink = if on || feel.hovered || feel.focused {
            *ON_SURFACE
        } else {
            *ON_SURFACE_VARIANT
        };
        shapes.push(egui::Shape::galley(
            slot.center() - galley.size() / 2.0,
            galley,
            ink,
        ));
        if response.clicked() {
            picked = Some(n);
            super::super::feedback_hook::report(
                &ctx,
                nightjar_policy::ui_feedback_contract::Event::Confirm,
            );
        }
        responses.push(response);
    }
    // Over its neighbours: the ring reaches past the segment.
    for response in &responses {
        if let Some(bounds) =
            focus_bounds(&ctx, response.rect.shrink2(vec2(GAP / 2.0, PAD)), response)
        {
            glass::focus(&mut shapes, &ctx, bounds, r, false);
        }
    }
    ui.painter().extend(shapes);
    (picked, responses)
}
