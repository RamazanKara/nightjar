//! The Nightjar 7.0 "Obsidian Ruby" Control Center drawer over a live stream.
//!
//! Replaces the narrow vertical 8-icon rail with a focused **4-pill top tab bar** (`Quick`,
//! `Picture`, `Audio`, `Controls & PC`) switchable via `LB`/`RB`, `LT`/`RT`, `Ctrl+Tab`, or
//! pointer/D-pad, paired with a compact live telemetry header (`FPS · ms · codec/HDR`), spacious
//! 2-column Obsidian Ruby cards, and a pinned footer (`Return to stream` Ruby | smoked obsidian
//! `Disconnect` | outlined soft-danger `Quit game`).
//!
//! Night-locked and **zero stream-time blur**: never installs a blur boundary or samples
//! `LIVE_BACKDROP`; closed, it costs the stream nothing.

use egui::{pos2, vec2, Color32, Context, CornerRadius, Id, Key, Modifiers, Order, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder};
use nightjar_policy::control_center::{self as model, Dock, Module, Placement, Surface};
use nightjar_policy::ui_feedback_contract::Event;
use nightjar_policy::viewport_scale::FormFactor;

use super::control_center_cards::{inks, line, ruby_fill};
use super::design_tokens as tokens;
use super::{feedback_hook, glass};
use crate::glyphs::{self, Piece};
use crate::input_source::InputSource;
use crate::strings::{en, tr};
use crate::theme::{bold, obsidian_ruby as ob, regular, semibold, text};

/// The round of the dock's corners that face the video.
pub const RADIUS: f32 = 24.0;
/// Around the page inside the dock.
pub const MARGIN: f32 = 16.0;
/// A window narrower than this takes the dock's compact width.
pub const COMPACT_BELOW: f32 = 960.0;
/// How much of the window the sheet takes, where `placement` gives the sheet.
const SHEET_PART: f32 = 0.72;
/// Height of the 4-pill top tab bar.
pub const TAB_BAR_H: f32 = 38.0;
const TAB_BAR_PAD: f32 = 3.0;
const TAB_GAP: f32 = 3.0;
const TAB_RADIUS: u8 = 10;
const TAB_BAR_RADIUS: u8 = 12;

/// The four focused tabs of the Obsidian Ruby Control Center drawer, shared with Android via
/// `nightjar_policy::control_center::DrawerTab`.
pub use nightjar_policy::control_center::DrawerTab;

/// Localized tab title for `tab`.
pub fn tab_label(tab: DrawerTab) -> &'static str {
    let key = match tab {
        DrawerTab::Quick => en("Quick"),
        DrawerTab::Picture => en("Picture"),
        DrawerTab::Audio => en("Audio"),
        DrawerTab::ControlsPc => en("Controls & PC"),
    };
    debug_assert_eq!(key, tab.label().en);
    tr(key)
}

/// What the Control Center keeps while a stream runs, so opening it again lands where it was left.
#[derive(Clone, Debug)]
pub struct State {
    /// The active tab in the 4-pill top bar.
    pub tab: DrawerTab,
    /// The control that had the focus on a tab's page.
    focus: Option<Id>,
    open: bool,
    /// Focus was on the tab bar last frame: moving Left/Right along it switches tabs immediately.
    on_tabs: bool,
    /// A bumper (`LB`/`RB`) or trigger (`LT`/`RT`) requested stepping forward (`true`) or back.
    step: Option<bool>,
    /// Horizontal arrow started from this page widget; keep it inside the page if focus strays
    /// into the footer on an odd-card row.
    horiz_from: Option<Id>,
}

impl Default for State {
    fn default() -> Self {
        Self { tab: DrawerTab::Quick, focus: None, open: false, on_tabs: false, step: None, horiz_from: None }
    }
}

impl State {
    /// The Control Center closed: the next frame it draws is an opening.
    pub fn closed(&mut self) {
        self.open = false;
        self.on_tabs = false;
        self.step = None;
        self.horiz_from = None;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// A bumper (`LB`/`RB`) or trigger (`LT`/`RT`) steps to the next (`forward`) or previous tab.
    pub fn request_step(&mut self, forward: bool) {
        self.step = Some(forward);
    }

    /// Shows the drawer tab that owns `module` (used by hotkeys and guest join notifications).
    pub fn select(&mut self, ctx: &Context, module: Module) {
        self.select_tab(ctx, DrawerTab::from_module(module));
    }

    /// Shows `tab` and clears stale focus from the tab left behind.
    pub fn select_tab(&mut self, ctx: &Context, tab: DrawerTab) {
        if self.tab != tab {
            self.tab = tab;
            self.focus = None;
            surrender(ctx);
        }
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

/// A tab pill's own focus/interaction id in the 4-pill top tab bar.
pub fn tab_id(tab: DrawerTab) -> Id {
    Id::unique(("control-center-tab", tab.key()))
}

/// Where the Control Center's parts are in a window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub placement: Placement,
    /// The whole dock (or sheet).
    pub panel: Rect,
    /// Header, 4-pill tab bar, scrolling page and pinned footer, inside the panel margin.
    pub content: Rect,
}

/// The dock at the right edge over the window's whole height (full width for content — no narrow
/// vertical left rail), compact in a narrow window; bottom sheet only on tall narrow portrait.
pub fn geometry(screen: Rect) -> Geometry {
    geometry_for(screen, FormFactor::Desktop, super::safe_area::SafeAreaInsets::ZERO)
}

/// [`geometry`] with explicit [`FormFactor`] and [`SafeAreaInsets`] so portrait iPhones use a
/// bottom sheet and landscape iPhones/iPads keep content clear of notches and home indicators.
pub fn geometry_for(screen: Rect, form: FormFactor, safe: super::safe_area::SafeAreaInsets) -> Geometry {
    let placement = model::placement(form, screen.width(), screen.height());
    match placement {
        Placement::Dock => {
            let width = if screen.width() < COMPACT_BELOW {
                tokens::SIZE_CONTROL_CENTER_WIDTH_COMPACT
            } else {
                tokens::SIZE_CONTROL_CENTER_WIDTH
            };
            let panel_w = (width + safe.right).min(screen.width());
            let panel = Rect::from_min_max(pos2(screen.right() - panel_w, screen.top()), screen.max);
            let content = Rect::from_min_max(
                pos2(panel.left() + MARGIN, panel.top() + MARGIN + safe.top),
                pos2(panel.right() - MARGIN - safe.right, panel.bottom() - MARGIN - safe.bottom),
            );
            Geometry { placement, panel, content }
        }
        Placement::Sheet => {
            let panel = Rect::from_min_max(pos2(screen.left(), screen.bottom() - (screen.height() * SHEET_PART).round()), screen.max);
            let content = Rect::from_min_max(
                pos2(panel.left() + MARGIN + safe.left, panel.top() + MARGIN),
                pos2(panel.right() - MARGIN - safe.right, panel.bottom() - MARGIN - safe.bottom),
            );
            Geometry { placement, panel, content }
        }
    }
}

/// What one frame of the Control Center shows around its page.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    /// The game, or the sub-page a card opened.
    pub title: &'a str,
    /// Live compact telemetry (`FPS · ms · codec/HDR`), or where the sub-page belongs.
    pub line: &'a str,
    /// Optional live health indicator dot color (`[r, g, b]`) beside the telemetry line.
    pub telemetry_dot: Option<[u8; 3]>,
    /// What `nightjar_policy::control_center::surface` gave for the open dock (zero blur enforced).
    pub surface: Surface,
    /// What was used last: hints shoulder triggers (`LT`/`RT`) or `Ctrl+Tab`.
    pub input: InputSource,
    /// A sub-page or confirmation is up: the 4-pill tab bar rests until it is left.
    pub sub_page: bool,
}

/// What the user did around the page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    /// A click on the video beside the dock: back to the stream.
    pub scrim_clicked: bool,
}

/// The shoulder triggers that switch tabs, as the controller in hand names them.
fn triggers(style: glyphs::Style) -> (&'static str, &'static str) {
    if style == glyphs::Style::PlayStation {
        ("L2", "R2")
    } else if style == glyphs::Style::Nintendo {
        ("ZL", "ZR")
    } else {
        ("LT", "RT")
    }
}

/// Paints the restrained Smoked Obsidian drawer panel (zero stream-time blur, zero `LIVE_BACKDROP`).
fn paint_panel(ui: &Ui, g: &Geometry, _surface: Surface) {
    let ctx = ui.ctx();
    let screen = ctx.content_rect();
    ui.painter().rect_filled(screen, 0, ob::DRAWER_SCRIM);
    let high = crate::theme::high_contrast();
    let dock = g.placement == Placement::Dock;
    let outer = if dock {
        g.panel.with_max_x(g.panel.right() + RADIUS)
    } else {
        g.panel.with_max_y(g.panel.bottom() + RADIUS)
    };
    let r = RADIUS as u8;
    let corners = if dock {
        CornerRadius { nw: r, sw: r, ne: 0, se: 0 }
    } else {
        CornerRadius { nw: r, ne: r, sw: 0, se: 0 }
    };
    let fill = if high { ob::GLASS_SOLID_FILL } else { ob::DRAWER_PANEL_FILL };
    ui.painter().rect_filled(g.panel, corners, fill);
    let mut shapes = Vec::new();
    if high {
        glass::rim(&mut shapes, ctx, outer, RADIUS, 2.0, &|_| ob::GLASS_SOLID_RIM);
    } else {
        // Luminous 1 px top-to-bottom specular rim over Smoked Obsidian (zero stream-time blur).
        let top_y = outer.top();
        let h = outer.height().max(1.0);
        let rim_top = ob::DRAWER_PANEL_RIM_TOP;
        let rim_bot = ob::DRAWER_PANEL_RIM;
        glass::rim(&mut shapes, ctx, outer, RADIUS, 1.0, &|p| {
            let t = ((p.y - top_y) / h).clamp(0.0, 1.0);
            rim_top.lerp_to_gamma(rim_bot, t)
        });
    }
    ui.painter().extend(shapes);
}

/// Compact live telemetry header: title + right-aligned trigger/key hint, live telemetry line below.
fn header(ui: &mut Ui, rect: Rect, frame: &Frame<'_>) -> f32 {
    let (ink, quiet) = inks();
    let hint_w = if frame.sub_page {
        0.0
    } else {
        match frame.input {
            InputSource::Pad(style) => {
                let (left, right) = triggers(style);
                let pieces = [Piece::Pill(left), Piece::Pill(right)];
                let w = glyphs::width(ui, &pieces);
                let at = pos2(rect.right() - w, rect.top() + 11.0);
                glyphs::paint(ui, at, &pieces);
                w + 10.0
            }
            InputSource::Keyboard => {
                let keys = crate::shortcuts::Chord::ctrl(crate::shortcuts::Key::Tab).text();
                let g = line(ui, &keys, regular(11.0), quiet, 96.0);
                let w = g.size().x;
                ui.painter().galley(pos2(rect.right() - w, rect.top() + 4.0), g, quiet);
                w + 10.0
            }
            InputSource::None => 0.0,
        }
    };
    let title = line(ui, frame.title, bold(text::CARD_TITLE), ink, (rect.width() - hint_w).max(80.0));
    let top = rect.top() + 1.0;
    let mode_top = top + title.size().y + 3.0;
    ui.painter().galley(pos2(rect.left(), top), title, ink);

    let (dot_offset, dot_color) = match frame.telemetry_dot {
        Some([r, g, b]) => (13.0, Some(Color32::from_rgb(r, g, b))),
        None => (0.0, None),
    };
    let mode = line(ui, frame.line, regular(text::CAPTION), quiet, (rect.width() - dot_offset).max(60.0));
    if let Some(color) = dot_color {
        ui.painter().circle_filled(pos2(rect.left() + 3.5, mode_top + mode.size().y / 2.0), 3.5, color);
    }
    let bottom = mode_top + mode.size().y;
    ui.painter().galley(pos2(rect.left() + dot_offset, mode_top), mode, quiet);
    bottom
}

/// Distributes `avail` across tab pills proportionally to `measured` without letting a minimum
/// width floor starve the final pill when `measured` exceeds `avail`.
fn tab_widths(measured: &[f32], avail: f32) -> Vec<f32> {
    if measured.is_empty() {
        return Vec::new();
    }
    let sum: f32 = measured.iter().sum();
    if sum <= avail {
        let extra = (avail - sum) / measured.len() as f32;
        return measured.iter().map(|w| w + extra).collect();
    }
    let floor = (avail / measured.len() as f32).min(36.0);
    let mut locked = vec![false; measured.len()];
    let mut widths = vec![0.0; measured.len()];
    loop {
        let locked_count = locked.iter().filter(|&&l| l).count();
        let remaining_avail = (avail - floor * locked_count as f32).max(0.0);
        let remaining_sum: f32 = measured.iter().zip(&locked).filter(|(_, l)| !**l).map(|(w, _)| *w).sum();
        if remaining_sum <= 0.0 {
            for (i, is_locked) in locked.iter().enumerate() {
                if !*is_locked {
                    widths[i] = floor;
                }
            }
            break;
        }
        let scale = remaining_avail / remaining_sum;
        let mut newly_locked = false;
        for (i, (&w, is_locked)) in measured.iter().zip(locked.iter_mut()).enumerate() {
            if *is_locked {
                continue;
            }
            let scaled = w * scale;
            if scaled < floor {
                widths[i] = floor;
                *is_locked = true;
                newly_locked = true;
            } else {
                widths[i] = scaled;
            }
        }
        if !newly_locked {
            break;
        }
    }
    widths
}

/// 4-pill top tab bar (`Quick` | `Picture` | `Audio` | `Controls & PC`) directly under the header.
fn tab_bar(ui: &mut Ui, state: &mut State, tabs: &[DrawerTab], frame: &Frame<'_>, bar: Rect, allow_focus: bool) {
    let ctx = ui.ctx().clone();
    let (ink, quiet) = inks();
    let high = crate::theme::high_contrast();

    if !frame.sub_page {
        let focused = ctx.memory(|m| m.focused());
        let on = tabs.iter().copied().find(|tab| Some(tab_id(*tab)) == focused);
        if let Some(tab) = on.filter(|tab| *tab != state.tab) {
            if state.on_tabs {
                // Moving Left/Right along the 4-pill tab bar turns the pages immediately.
                state.tab = tab;
                feedback_hook::report(&ctx, Event::FocusTick);
                ctx.request_repaint();
            } else {
                // Arriving from the page below lands on the active tab without switching it.
                ctx.memory_mut(|m| m.request_focus(tab_id(state.tab)));
            }
        }
        state.on_tabs = on.is_some();
    }

    // Smoked Obsidian track container.
    let (track_fill, track_rim, track_w) = if high {
        (Color32::BLACK, ob::GLASS_SOLID_RIM, 1.5)
    } else {
        (ob::DRAWER_TAB_BAR_FILL, ob::DRAWER_PANEL_RIM, 1.0)
    };
    ui.painter().rect_filled(bar, TAB_BAR_RADIUS, track_fill);
    ui.painter().rect_stroke(bar, TAB_BAR_RADIUS, Stroke::new(track_w, track_rim), StrokeKind::Inside);

    if tabs.is_empty() {
        return;
    }

    // Proportional widths based on measured labels + equal slack so "Controls & PC" / Spanish /
    // German fits cleanly without starving the final pill when labels exceed `avail`.
    let inner = bar.shrink(TAB_BAR_PAD);
    let total_gaps = TAB_GAP * tabs.len().saturating_sub(1) as f32;
    let avail = (inner.width() - total_gaps).max(40.0);
    let measured: Vec<f32> = tabs
        .iter()
        .map(|tab| ui.painter().layout_no_wrap(tab_label(*tab).to_owned(), semibold(text::CAPTION), ink).size().x + 16.0)
        .collect();
    let widths = tab_widths(&measured, avail);

    let mut x = inner.left();
    for (i, &tab) in tabs.iter().enumerate() {
        let w = if i + 1 == tabs.len() {
            (inner.right() - x).max(16.0)
        } else {
            widths[i]
        };
        let pill = Rect::from_min_size(pos2(x, inner.top()), vec2(w, inner.height()));
        x += w + TAB_GAP;

        let selected = tab == state.tab;
        let label = tab_label(tab);
        let sense = if !frame.sub_page && allow_focus { Sense::click() } else { Sense::hover() };
        let mut response = ui.interact(pill, tab_id(tab), sense);
        if response.clicked() && !selected {
            state.tab = tab;
            state.focus = None;
            feedback_hook::report(&ctx, Event::Confirm);
        }

        if selected {
            let fill = ruby_fill();
            ui.painter().rect_filled(pill, TAB_RADIUS, fill);
            if high {
                ui.painter().rect_stroke(pill, TAB_RADIUS, Stroke::new(1.5, ob::HC_RIM), StrokeKind::Inside);
            }
        } else if response.hovered() && !frame.sub_page {
            ui.painter().rect_filled(pill, TAB_RADIUS, ob::DRAWER_CARD_FILL);
        }

        super::focus_ring(ui, pill, &response, TAB_RADIUS);
        let dim = if frame.sub_page && !selected { 0.45 } else { 1.0 };
        let label_ink = if selected {
            ob::RUBY_ON_FILL
        } else if response.hovered() && !frame.sub_page {
            ink
        } else {
            quiet.gamma_multiply(dim)
        };
        let galley = line(ui, label, semibold(text::CAPTION), label_ink, (pill.width() - 8.0).max(16.0));
        let elided = galley.elided;
        ui.painter().galley(pill.center() - galley.size() / 2.0, galley, label_ink);
        if elided {
            response = response.on_hover_text(label);
        }
        let (enabled, said) = (!frame.sub_page, label.to_owned());
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, selected, &said));
    }

    // Nothing on the page took focus: the active tab pill takes it so a controller always has a handle.
    if !frame.sub_page && ctx.memory(|m| m.focused().is_none()) {
        ctx.memory_mut(|m| m.request_focus(tab_id(state.tab)));
        state.on_tabs = true;
    }
}

/// One frame of the open Control Center: scrim over video, restrained Smoked Obsidian panel,
/// compact live telemetry header, 4-pill top tab bar, scrollable tab page, and pinned footer.
pub fn show(
    ctx: &Context,
    state: &mut State,
    dock: &Dock,
    frame: &Frame<'_>,
    page: impl FnOnce(&mut Ui, DrawerTab),
    footer: impl FnOnce(&mut Ui),
) -> Shown {
    let screen = ctx.content_rect();
    let g = geometry_for(screen, super::safe_area::form_factor(ctx), super::safe_area::safe_area(ctx));
    if !state.open {
        state.open = true;
        if let Some(id) = state.focus {
            ctx.memory_mut(|m| m.request_focus(id));
        }
    }
    let available = dock.tabs();
    if !available.contains(&state.tab) {
        state.tab = available.first().copied().unwrap_or(DrawerTab::Quick);
    }
    let mut step = state.step.take();
    if !frame.sub_page {
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab) {
                step = Some(false);
            } else if i.consume_key(Modifiers::CTRL, Key::Tab) {
                step = Some(true);
            }
        });
        if let Some(forward) = step {
            let next = dock.step_tab(state.tab, forward);
            if next != state.tab {
                state.tab = next;
                surrender(ctx);
                feedback_hook::report(ctx, Event::FocusTick);
            }
        }
    }
    let active_tab = state.tab;
    let horiz_key = !frame.sub_page
        && ctx.input(|i| {
            !i.pointer.any_pressed()
                && !i.pointer.any_released()
                && i.events.iter().any(|e| {
                    matches!(
                        e,
                        egui::Event::Key {
                            key: Key::ArrowLeft | Key::ArrowRight,
                            pressed: true,
                            modifiers,
                            ..
                        } if !modifiers.any()
                    )
                })
        });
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
            let beside = if g.placement == Placement::Dock {
                screen.with_max_x(g.panel.left())
            } else {
                screen.with_max_y(g.panel.top())
            };
            shown.scrim_clicked = ui.interact(beside, Id::unique("control-center-scrim"), Sense::CLICK).clicked();
            ui.interact(g.panel, Id::unique("control-center-panel"), Sense::CLICK);
            paint_panel(ui, &g, frame.surface);

            let header_bottom = header(ui, g.content, frame);
            let tabs_rect = Rect::from_min_size(
                pos2(g.content.left(), header_bottom + 12.0),
                vec2(g.content.width(), TAB_BAR_H),
            );
            let footer_id = Id::unique("control-center-footer-height");
            let footer_height: f32 = ctx.data(|d| d.get_temp(footer_id)).unwrap_or(108.0);
            let footer_rect = Rect::from_min_max(pos2(g.content.left(), g.content.bottom() - footer_height), g.content.max);
            let ring = 6.0;
            let page_rect = Rect::from_min_max(
                pos2(g.content.left() - ring, tabs_rect.bottom() + 12.0 - ring),
                pos2(g.content.right() + ring, footer_rect.top() - 16.0),
            );
            page_area = page_rect;

            if let Some(from) = state.horiz_from.take()
                && let Some(focused) = ctx.memory(|m| m.focused())
                && focused != from
                && ctx.read_response(focused).is_some_and(|r| footer_rect.intersects(r.rect))
            {
                ctx.memory_mut(|m| m.request_focus(from));
                ctx.request_repaint();
            }

            // Paint the page before the tab bar so the first card claims default focus on open.
            if page_rect.height() > 8.0 {
                let fade_fill = if crate::theme::high_contrast() {
                    ob::GLASS_SOLID_FILL
                } else {
                    ob::DRAWER_PANEL_FILL
                };
                ui.scope_builder(UiBuilder::new().max_rect(page_rect), |ui| {
                    ui.spacing_mut().scroll = egui::style::ScrollStyle {
                        foreground_color: true,
                        ..egui::style::ScrollStyle::thin()
                    };
                    let list = egui::ScrollArea::vertical()
                        .id_salt(("control-center-page", active_tab.key(), frame.sub_page))
                        .auto_shrink(false)
                        .show(ui, |ui| {
                            egui::Frame::new().inner_margin(egui::Margin::same(ring as i8)).show(ui, |ui| {
                                let w = ui.available_width().max(80.0);
                                ui.set_width(w);
                                ui.set_max_width(w);
                                page(ui, active_tab);
                                ui.add_space(super::space::M);
                            });
                        });
                    super::widgets::scroll_fades(ui, &list, fade_fill);
                });
            }
            footer_area = footer_rect;
            let used = ui.scope_builder(UiBuilder::new().max_rect(footer_rect), footer).response.rect.height();
            if (used - footer_height).abs() > 0.5 {
                ctx.data_mut(|d| d.insert_temp(footer_id, used));
                ctx.request_repaint();
            }
            // Keep Left/Right inside the page cards from jumping diagonally up into the tab pills
            // (nightjar#256: on 960x540 TV viewports, the Audio tab pill scores closer than Card 1).
            let allow_tab_focus = state.on_tabs || !horiz_key;
            tab_bar(ui, state, &available, frame, tabs_rect, allow_tab_focus);
        });

    if horiz_key
        && !state.on_tabs
        && let Some(id) = ctx.memory(|m| m.focused())
        && ctx.read_response(id).is_some_and(|r| page_area.contains(r.rect.center()))
    {
        state.horiz_from = Some(id);
        ctx.request_repaint();
    }

    if !frame.sub_page && let Some(id) = ctx.memory(|m| m.focused()) {
        let leaving = ctx.read_response(id).is_some_and(|r| footer_area.intersects(r.rect));
        state.focus = (!leaving).then_some(id);
    }
    shown
}

#[cfg(test)]
mod tests;
