//! Console-grade Interactive Visual Controller Studio for Desktop `Controls` and `Controller`
//! settings. Renders an interactive studio-hardware vector controller diagram adapting its
//! silhouette and face-button glyphs (`Xbox`, `PlayStation` DualSense + interactive touchpad &
//! lightbar, `Nintendo` swapped layout, `Steam Deck` + dual interactive trackpads) alongside a
//! scrubbable Stick Deadzone & Response Curve plot, spring-back stick physics, press ripples,
//! live numeric telemetry, and an interactive Rumble / Haptics visual pulse test.

mod card;
mod dial;
mod feel;
mod holds;
mod input;
mod parts;
mod remap;
mod test_mode;

use std::sync::{Arc, LazyLock};

use crate::config::Settings;
use crate::gamepad_types::{BUTTON_MAP, DeadZones, Mapping, PadSettings};
use crate::glyphs::Style;
use crate::pads_view::{PadBrand, PadEntry, PadsView};
use crate::strings::tr;
use crate::theme::{
    ACCENT_TEXT, MOON, NIGHT, ON_MOON, ON_SURFACE, ON_SURFACE_VARIANT, OUTLINE, OUTLINE_VARIANT,
    SURFACE_LOWEST, high_contrast, radius, regular, semibold, shade, space, text,
};
use crate::ui::settings_previews::Ink;
use crate::ui::widgets::{Face, Size, Tone, button_in, group_fill, segments};
use crate::ui::{glass, spring};
pub(in crate::ui) use card::{Card, Hand};
pub(in crate::ui) use dial::{Change, pick, sticks, triggers};
use egui::{
    Align2, CornerRadius, Id, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder,
    Vec2, pos2, vec2,
};
pub(in crate::ui) use feel::{
    arrow, buttons, motion, paddle_names, paddles, play, playing, touch, touchpad, vibration,
};
pub(in crate::ui) use holds::holds;
use input::{ControlTarget, Geometry, Reading};
pub(in crate::ui) use parts::{Chosen, Part};
pub(in crate::ui) use remap::{Point, picture};
pub(in crate::ui) use test_mode::{ControllerTest, page_line};

const CARD_PAD: f32 = 18.0;
const PANEL_H: f32 = 272.0;
/// The height of the vibration test under the controller, and of the layouts above it.
const BUTTON_H: f32 = crate::theme::CONTROL_HEIGHT;
const RUMBLE_SECS: f64 = 0.55;
const RIPPLE_SECS: f64 = 0.26;
const GLOW_DECAY_SECS: f32 = 0.16;
const TRAIL_SECS: f64 = 0.28;
const TRAIL_CAP: usize = 10;

/// Snappy damped spring used for stick thumb-cap rebound after release.
const STICK_SPRING: spring::Tune = spring::Tune {
    stiffness: 520.0,
    ratio: 0.78,
};

/// Pre-translated strings supplied by `controller_section.rs` (scanned by `strings/tests`).
#[derive(Clone, Copy)]
pub(in crate::ui) struct Labels<'a> {
    pub title: &'a str,
    pub stick_response: &'a str,
    pub stick_deadzone: &'a str,
    pub trigger_deadzone: &'a str,
    pub motion: &'a str,
    pub touchpad: &'a str,
    pub vibration: &'a str,
}

/// Controller hardware silhouette and face-button layout shown in the studio diagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::ui) enum StudioLayout {
    Xbox,
    PlayStation,
    Nintendo,
    SteamDeck,
}

impl StudioLayout {
    pub const ALL: [Self; 4] = [
        Self::Xbox,
        Self::PlayStation,
        Self::Nintendo,
        Self::SteamDeck,
    ];

    /// The layouts the preview offers: no Steam Deck connects to an Apple TV.
    pub fn offered() -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .filter(|layout| !(cfg!(target_os = "tvos") && *layout == Self::SteamDeck))
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Xbox => tr("Xbox"),
            Self::PlayStation => tr("PlayStation"),
            Self::Nintendo => tr("Nintendo"),
            Self::SteamDeck => "Steam Deck",
        }
    }

    /// `(south, east, west, north)` button labels for this layout and `swap_face_buttons`.
    pub fn face_labels(self, swapped: bool) -> [&'static str; 4] {
        match (self, swapped) {
            (Self::PlayStation, false) => ["×", "○", "□", "△"],
            (Self::PlayStation, true) => ["○", "×", "△", "□"],
            (Self::Nintendo, _) | (_, true) => ["B", "A", "Y", "X"],
            (Self::Xbox | Self::SteamDeck, false) => ["A", "B", "X", "Y"],
        }
    }

    pub(in crate::ui) fn detect(pad: Option<&PadEntry>, style: Style) -> Self {
        if pad.is_some_and(|p| {
            let lower = p.name.to_ascii_lowercase();
            lower.contains("steam") || lower.contains("deck")
        }) {
            return Self::SteamDeck;
        }
        match pad.map(|p| p.brand) {
            Some(PadBrand::PlayStation) => Self::PlayStation,
            Some(PadBrand::Nintendo) => Self::Nintendo,
            Some(PadBrand::Xbox) => Self::Xbox,
            None => match style {
                Style::PlayStation => Self::PlayStation,
                Style::Nintendo => Self::Nintendo,
                Style::Xbox => Self::Xbox,
            },
        }
    }
}

/// Per-studio transient visual state (press glows, ripples, stick trails, rumble pulse).
#[derive(Clone, Debug)]
struct StudioAnim {
    rumble_start: f64,
    rumble_until: f64,
    last_buttons: u32,
    press_at: [f64; 21],
    release_at: [f64; 21],
    glow: [f32; 21],
    trail: [[(f32, f32, f64); TRAIL_CAP]; 2],
    trail_len: [usize; 2],
    last_stick: [(f32, f32); 2],
}

impl Default for StudioAnim {
    fn default() -> Self {
        Self {
            rumble_start: -10.0,
            rumble_until: -10.0,
            last_buttons: 0,
            press_at: [-10.0; 21],
            release_at: [-10.0; 21],
            glow: [0.0; 21],
            trail: [[(0.0, 0.0, -10.0); TRAIL_CAP]; 2],
            trail_len: [0; 2],
            last_stick: [(0.0, 0.0); 2],
        }
    }
}

impl StudioAnim {
    fn trigger_rumble(&mut self, now: f64) {
        self.rumble_start = now;
        self.rumble_until = now + RUMBLE_SECS;
    }

    fn rumble_progress(&self, now: f64) -> Option<f32> {
        if now >= self.rumble_start && now < self.rumble_until {
            let p = ((now - self.rumble_start) / RUMBLE_SECS).clamp(0.0, 1.0) as f32;
            Some(p)
        } else {
            None
        }
    }

    /// Updates press glows, ripples, and stick motion trails for the current frame.
    /// Returns `true` when another frame should be scheduled for smooth motion.
    fn step(&mut self, now: f64, reading: &Reading, motion: bool) -> bool {
        let mut active = false;
        let current_mask = reading.report.buttons;
        for (i, flag) in BUTTON_MAP.into_iter().enumerate() {
            let down = current_mask & flag != 0;
            let was = self.last_buttons & flag != 0;
            if down {
                if !was {
                    self.press_at[i] = now;
                }
                self.release_at[i] = -10.0;
                self.glow[i] = 1.0;
            } else {
                if was {
                    self.release_at[i] = now;
                }
                if motion && self.release_at[i] >= 0.0 && now >= self.release_at[i] {
                    let elapsed = (now - self.release_at[i]) as f32;
                    let level = (1.0 - elapsed / GLOW_DECAY_SECS).clamp(0.0, 1.0);
                    self.glow[i] = level;
                    if level > 0.0 {
                        active = true;
                    } else {
                        self.release_at[i] = -10.0;
                    }
                } else {
                    self.glow[i] = 0.0;
                    self.release_at[i] = -10.0;
                }
            }
            if motion && now >= self.press_at[i] && now - self.press_at[i] < RIPPLE_SECS {
                active = true;
            }
        }
        self.last_buttons = current_mask;

        for stick_idx in 0..2 {
            let (sx, sy) = reading.raw_sticks[stick_idx];
            let moved = sx * sx + sy * sy > 0.0025;
            if motion && moved {
                let len = self.trail_len[stick_idx];
                let anchor = if len == 0 {
                    self.last_stick[stick_idx]
                } else {
                    let prev = self.trail[stick_idx][len - 1];
                    (prev.0, prev.1)
                };
                if (anchor.0 - sx).hypot(anchor.1 - sy) > 0.04 {
                    if len < TRAIL_CAP {
                        self.trail[stick_idx][len] = (sx, sy, now);
                        self.trail_len[stick_idx] = len + 1;
                    } else {
                        self.trail[stick_idx].copy_within(1.., 0);
                        self.trail[stick_idx][TRAIL_CAP - 1] = (sx, sy, now);
                    }
                    self.last_stick[stick_idx] = (sx, sy);
                }
            } else if !moved {
                self.last_stick[stick_idx] = (0.0, 0.0);
            }
            if !motion {
                self.trail_len[stick_idx] = 0;
            } else if self.trail_len[stick_idx] > 0 {
                // Prune expired samples so an idle controller never requests repaints.
                let mut write = 0;
                for read in 0..self.trail_len[stick_idx] {
                    let pt = self.trail[stick_idx][read];
                    if now >= pt.2 && now - pt.2 < TRAIL_SECS {
                        self.trail[stick_idx][write] = pt;
                        write += 1;
                    }
                }
                self.trail_len[stick_idx] = write;
                if write > 0 {
                    active = true;
                }
            }
        }

        if self.rumble_progress(now).is_some() {
            active = true;
        }
        active
    }
}

/// Normalized stick response `(0.0..=1.0)` for input deflection `x` (`0.0..=1.0`),
/// inner `deadzone_pct`, and outer saturation `outer_deadzone_pct`.
pub(in crate::ui) fn stick_response(x: f32, deadzone_pct: u32, outer_deadzone_pct: u32) -> f32 {
    let dz = (deadzone_pct as f32 / 100.0).clamp(0.0, 0.95);
    let outer_limit = (1.0 - (outer_deadzone_pct as f32 / 100.0).clamp(0.0, 0.5)).clamp(0.5, 1.0);
    let x = x.clamp(0.0, 1.0);
    if x <= dz {
        0.0
    } else if outer_limit <= dz {
        1.0
    } else {
        ((x - dz) / (outer_limit - dz)).clamp(0.0, 1.0)
    }
}

/// Normalized `(inner, outer)` deadzone ring radii in `0.0..=1.0` on a consistent radial scale so
/// the inner deadzone ring never renders outside the outer saturation ring.
fn stick_ring_fractions(deadzone_pct: u32, outer_deadzone_pct: u32) -> (f32, f32) {
    let outer = (1.0 - (outer_deadzone_pct as f32 / 100.0).clamp(0.0, 0.5)).clamp(0.5, 1.0);
    let inner = (deadzone_pct as f32 / 100.0).clamp(0.0, 0.95).min(outer);
    (inner, outer)
}

/// Precomputed unit-coordinate Bezier grip profile (30 vertices for the right grip; left is
/// mirrored and reversed) so chassis silhouettes never run de Casteljau per frame.
static GRIP_UNIT_POINTS: LazyLock<[(f32, f32); 30]> = LazyLock::new(|| {
    let mut pts = [(0.0_f32, 0.0_f32); 30];
    pts[0] = (42.0, -32.0);
    pts[1] = (58.0, -32.0);
    let mut idx = 2usize;
    let mut start = pos2(58.0, -32.0);
    for (bend, end) in [
        (pos2(81.0, -32.0), pos2(88.0, -5.0)),
        (pos2(99.0, 33.0), pos2(90.0, 42.0)),
        (pos2(78.0, 54.0), pos2(64.0, 42.0)),
        (pos2(53.0, 32.0), pos2(42.0, 22.0)),
    ] {
        for j in 1..=7 {
            let t = j as f32 / 7.0;
            let p = start.lerp(bend, t).lerp(bend.lerp(end, t), t);
            pts[idx] = (p.x, p.y);
            idx += 1;
        }
        start = end;
    }
    debug_assert_eq!(idx, 30);
    pts
});

fn paint_grips(
    painter: &Painter,
    p: impl Fn(f32, f32) -> Pos2,
    body_fill: egui::Color32,
    rim: Stroke,
) {
    // Two convex grips and the bridge share one continuous outline. Round the
    // bends in the shoulder and the heel while keeping the stick wells clear.
    painter.rect_filled(
        Rect::from_min_max(p(-42.0, -32.0), p(42.0, 22.0)),
        0,
        body_fill,
    );
    let unit_grip = &*GRIP_UNIT_POINTS;
    let mut outline = Vec::with_capacity(60);
    for side in [1.0_f32, -1.0] {
        let mut handle = Vec::with_capacity(30);
        if side > 0.0 {
            for &(gx, gy) in unit_grip {
                handle.push(p(gx, gy));
            }
        } else {
            for &(gx, gy) in unit_grip.iter().rev() {
                handle.push(p(-gx, gy));
            }
        }
        outline.extend_from_slice(&handle);
        painter.add(Shape::convex_polygon(handle, body_fill, Stroke::NONE));
    }
    painter.add(Shape::closed_line(outline, rim));
}

/// Precomputed unit circle for the 24-segment dashed outer deadzone ring (zero `sincosf`/frame).
static OUTER_RING_UNIT: LazyLock<[Vec2; 25]> = LazyLock::new(|| {
    std::array::from_fn(|step| {
        let (s, c) = (step as f32 * std::f32::consts::TAU / 24.0).sin_cos();
        vec2(c, s)
    })
});

fn response_curve_points_stack(dz_anim: f32, outer_anim: f32) -> ([(f32, f32); 5], usize) {
    let dz_anim = dz_anim.clamp(0.0, 0.95);
    let outer_anim = outer_anim.clamp(0.0, 0.5);
    let outer_limit = (1.0 - outer_anim).max(dz_anim);
    let dz_pct = (dz_anim * 100.0).round() as u32;
    let outer_pct = (outer_anim * 100.0).round() as u32;
    if outer_limit <= dz_anim + 1e-4 || 100u32.saturating_sub(outer_pct) <= dz_pct {
        (
            [
                (0.0, 0.0),
                (dz_anim, 0.0),
                (dz_anim, 1.0),
                (1.0, 1.0),
                (0.0, 0.0),
            ],
            4,
        )
    } else {
        let mid_x = (dz_anim + outer_limit) * 0.5;
        let xs = [0.0_f32, dz_anim, mid_x, outer_limit, 1.0];
        (
            std::array::from_fn(|i| (xs[i], stick_response(xs[i], dz_pct, outer_pct))),
            5,
        )
    }
}

/// Sample points `(x, y)` in `0.0..=1.0` for the stick response curve plot, handling the
/// degenerate `outer_limit <= dz` case as a clean vertical step at `dz`.
#[cfg_attr(not(test), allow(dead_code))]
fn response_curve_points(dz_anim: f32, outer_anim: f32) -> Vec<(f32, f32)> {
    let (pts, len) = response_curve_points_stack(dz_anim, outer_anim);
    pts[..len].to_vec()
}

/// The test page previews unsaved changes for the selected controller, including saved
/// mappings whose device is currently disconnected.
/// Returns `Some(pad_key)` when the user triggers the Rumble Test button for a rumble-capable pad.
pub(in crate::ui) fn test_pad(
    ui: &mut Ui,
    s: &Settings,
    pad: Option<&PadEntry>,
    map: &Mapping,
    pad_rumble_support: &std::collections::BTreeMap<String, bool>,
) -> Option<Option<String>> {
    let layout = StudioLayout::detect(pad, Style::Xbox);
    let rumble_supported = pad.map(|p| pad_rumble_support.get(&p.key).copied().unwrap_or(true));
    studio(
        ui,
        s,
        pad,
        map,
        layout,
        rumble_supported,
        &super::settings::controller_section::studio_labels(),
    )
}

/// Pre-measured layout metrics and reusable text galleys for the response curve panel so each
/// string is shaped once per frame instead of twice.
struct CurveLayout {
    plot: Rect,
    head_h: f32,
    foot_h: f32,
    two_line_foot: bool,
    heading: Arc<egui::Galley>,
    single_foot: Option<Arc<egui::Galley>>,
}

/// Computes the response curve plot rectangle inside `curve_rect` so pointer hit-testing and
/// painting share exact pixel geometry, wrapping the deadzone footer onto two clean lines when
/// needed so no label is ever truncated on wide side-by-side layouts.
fn curve_plot_rect(ui: &Ui, rect: Rect, zones: DeadZones, labels: &Labels<'_>) -> CurveLayout {
    let painter = ui.painter();
    let inner = rect;
    let heading = painter.layout_no_wrap(
        labels.stick_response.to_owned(),
        semibold(text::LABEL),
        *ON_SURFACE,
    );
    let sample_numbers =
        painter.layout_no_wrap("100% → 100%".to_owned(), semibold(text::LABEL), *ON_SURFACE);
    let below = heading.size().x + sample_numbers.size().x + 8.0 > inner.width();
    let head_h = heading.size().y + if below { sample_numbers.size().y } else { 0.0 };
    let single_foot_galley = painter.layout_no_wrap(
        format_curve_footer_single(zones, labels),
        regular(text::CAPTION),
        *ON_SURFACE_VARIANT,
    );
    let line_h = single_foot_galley.size().y;
    let two_line_foot = single_foot_galley.size().x > inner.width();
    let foot_h = if two_line_foot {
        line_h * 2.0 + 2.0
    } else {
        line_h
    };
    // Leave clean breathing room for the compact axis ticks (`0% · 50% · 100%`) above the footer.
    let axis_h = 16.0;
    let plot = Rect::from_min_max(
        pos2(
            inner.left(),
            inner.top() + head_h + crate::theme::plugin_metrics::gap(space::S),
        ),
        pos2(
            inner.right(),
            inner.bottom() - foot_h - axis_h - crate::theme::plugin_metrics::gap(space::S),
        ),
    );
    CurveLayout {
        plot,
        head_h,
        foot_h,
        two_line_foot,
        heading,
        single_foot: (!two_line_foot).then_some(single_foot_galley),
    }
}

fn format_curve_footer_single(zones: DeadZones, labels: &Labels<'_>) -> String {
    if zones.stick_outer > 0 {
        format!(
            "{}: {}% / {}%  ·  {}: {}%",
            labels.stick_deadzone,
            zones.stick,
            zones.stick_outer,
            labels.trigger_deadzone,
            zones.trigger
        )
    } else {
        format!(
            "{}: {}%  ·  {}: {}%",
            labels.stick_deadzone, zones.stick, labels.trigger_deadzone, zones.trigger
        )
    }
}

/// The picture chosen for a controller: its own until the player looks at another one.
fn layout_id(ui: &Ui, pad: Option<&PadEntry>) -> Id {
    pad.map_or_else(
        || Id::unique("controller-studio-layout"),
        |p| ui.scope_id().with(("controller-studio-layout", &p.key)),
    )
}

fn studio(
    ui: &mut Ui,
    s: &Settings,
    pad: Option<&PadEntry>,
    map: &Mapping,
    default_layout: StudioLayout,
    rumble_supported: Option<bool>,
    labels: &Labels<'_>,
) -> Option<Option<String>> {
    let pick_id = layout_id(ui, pad);
    let anim_id = pick_id.with("studio-anim");
    let curve_id = pick_id.with("studio-curve-scrub");
    let active_layout = ui.data(|d| d.get_temp(pick_id)).unwrap_or(default_layout);

    let avail = ui.available_width().clamp(200.0, crate::ui::SETTINGS_W);
    let inner_w = (avail - CARD_PAD * 2.0).max(1.0);
    let title =
        ui.painter()
            .layout_no_wrap(labels.title.to_owned(), semibold(text::BODY), *ON_SURFACE);
    let (title_w, title_h) = title.size().into();
    let layouts: Vec<StudioLayout> = StudioLayout::offered().collect();
    // As wide as the layouts were drawn last; before that, a guess that fits them.
    let picker_id = pick_id.with("picker-width");
    let picker_w = ui
        .data(|d| d.get_temp::<f32>(picker_id))
        .unwrap_or(layouts.len() as f32 * 92.0);
    let side_by_side = avail >= 560.0;
    let header_stacked = title_w + crate::theme::plugin_metrics::gap(space::L) + picker_w > inner_w;
    let header_h = if header_stacked {
        title_h + crate::theme::plugin_metrics::gap(space::S) + BUTTON_H
    } else {
        title_h.max(BUTTON_H)
    };
    let body_h = if side_by_side {
        PANEL_H
    } else {
        PANEL_H * 2.0 + crate::theme::plugin_metrics::gap(space::XL)
    };
    let card_h = CARD_PAD * 2.0 + header_h + crate::theme::plugin_metrics::gap(space::M) + body_h;
    let (card_rect, _) = ui.allocate_exact_size(vec2(avail, card_h), Sense::hover());

    if ui.is_rect_visible(card_rect) {
        let mut bg = Vec::new();
        glass::group(
            &mut bg,
            ui.ctx(),
            card_rect,
            f32::from(crate::theme::plugin_metrics::surface_u8(radius::PANEL)),
            group_fill(),
        );
        ui.painter().extend(bg);
    }

    let inner = card_rect.shrink(CARD_PAD);
    let words_top = if header_stacked {
        inner.top()
    } else {
        inner.top() + (header_h - title_h) / 2.0
    };
    ui.painter()
        .galley(pos2(inner.left(), words_top), title, *ON_SURFACE);
    let picker = if header_stacked {
        Rect::from_min_size(
            pos2(
                inner.left(),
                words_top + title_h + crate::theme::plugin_metrics::gap(space::S),
            ),
            vec2(inner.width(), BUTTON_H),
        )
    } else {
        Rect::from_min_size(
            pos2(
                inner.right() - picker_w,
                inner.top() + (header_h - BUTTON_H) / 2.0,
            ),
            vec2(picker_w, BUTTON_H),
        )
    };
    // Not a scope: that would leave the next row at the picker's edge, over the rest of the card.
    {
        let ui = &mut ui.new_child(UiBuilder::new().max_rect(picker));
        let words: Vec<&str> = layouts.iter().map(|l| l.label()).collect();
        let current = layouts.iter().position(|l| *l == active_layout);
        // A window too narrow for the words shares its width between them.
        let fill = (picker_w > inner_w).then_some(inner_w);
        let (picked, _) = segments(ui, pick_id, &words, current, fill);
        if let Some(layout) = picked.and_then(|n| layouts.get(n)) {
            ui.data_mut(|d| d.insert_temp(pick_id, *layout));
        }
        let drawn = ui.min_rect().width();
        if fill.is_none() && (drawn - picker_w).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(picker_id, drawn));
            ui.ctx().request_repaint();
        }
    }

    let body_top = inner.top() + header_h + crate::theme::plugin_metrics::gap(space::M);
    let (pad_rect, curve_rect) = if side_by_side {
        let gap = crate::theme::plugin_metrics::gap(space::XL);
        let pad_w = ((inner.width() - gap) * 0.58).round();
        let curve_w = (inner.width() - gap - pad_w).max(120.0);
        (
            Rect::from_min_size(pos2(inner.left(), body_top), vec2(pad_w, PANEL_H)),
            Rect::from_min_size(
                pos2(inner.left() + pad_w + gap, body_top),
                vec2(curve_w, PANEL_H),
            ),
        )
    } else {
        (
            Rect::from_min_size(pos2(inner.left(), body_top), vec2(inner.width(), PANEL_H)),
            Rect::from_min_size(
                pos2(
                    inner.left(),
                    body_top + PANEL_H + crate::theme::plugin_metrics::gap(space::XL),
                ),
                vec2(inner.width(), PANEL_H),
            ),
        )
    };

    let mut rumble_hardware_request: Option<Option<String>> = None;
    if ui.is_rect_visible(card_rect) {
        let pad_settings = PadSettings::from(s);
        let zones = map.dead_zones(pad_settings.dead_zones);
        let curve_layout = curve_plot_rect(ui, curve_rect, zones, labels);
        let (curve_scrub, curve_hover) =
            Geometry::interact_curve_plot(ui, curve_layout.plot, curve_id);

        let geom = Geometry::new(pad_rect, active_layout);
        let reading = geom.read(ui, pad, map, pad_settings, curve_scrub, curve_hover);

        let now = ui.input(|i| i.time);
        let motion = spring::motion(ui.ctx());
        let mut anim = ui
            .data(|d| d.get_temp::<StudioAnim>(anim_id))
            .unwrap_or_default();
        let mut keep_animating = anim.step(now, &reading, motion);

        paint_telemetry_strip(
            ui.painter(),
            pad_rect,
            s,
            active_layout,
            labels,
            &reading,
            anim.rumble_progress(now),
            rumble_supported,
        );
        paint_picture(ui, s, active_layout, &geom, &reading, &anim, pick_id, true);
        // Under it, what the controller can do and the vibration test.
        let rumble_clicked = footer(
            ui,
            pad_rect,
            s,
            active_layout,
            labels,
            pick_id,
            rumble_supported,
        );
        if rumble_clicked {
            anim.trigger_rumble(now);
            keep_animating = true;
            if rumble_supported == Some(true) {
                rumble_hardware_request = Some(pad.map(|p| p.key.clone()));
            }
        }
        ui.data_mut(|d| d.insert_temp(anim_id, anim));
        if keep_animating {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(16));
        }

        paint_curve_panel(ui, curve_rect, curve_layout, &reading, labels);
    }
    rumble_hardware_request
}

/// What is pressed or pointed at, in words, and its value.
struct Telemetry {
    words: String,
    value: String,
    /// Something on the controller is pressed or moved, not only pointed at.
    live: bool,
    lit: bool,
}

/// The line over the controller: what is pressed or pointed at, and its value at the end.
#[allow(clippy::too_many_arguments)]
fn paint_telemetry_strip(
    painter: &Painter,
    rect: Rect,
    s: &Settings,
    layout: StudioLayout,
    labels: &Labels<'_>,
    reading: &Reading,
    rumble_progress: Option<f32>,
    rumble_supported: Option<bool>,
) {
    let telemetry = telemetry(
        s,
        layout,
        labels,
        reading,
        rumble_progress,
        rumble_supported,
    );
    let value_w = paint_value(painter, rect, &telemetry);
    paint_words(painter, rect.with_max_x(rect.right() - value_w), &telemetry);
}

/// The value at the right end of `rect`; the width it takes with its gap.
fn paint_value(painter: &Painter, rect: Rect, telemetry: &Telemetry) -> f32 {
    if telemetry.value.is_empty() {
        return 0.0;
    }
    let ink = telemetry.ink();
    let g = painter.layout_no_wrap(telemetry.value.clone(), semibold(text::LABEL), ink);
    let width = g.size().x + crate::theme::plugin_metrics::gap(space::M);
    painter.galley(pos2(rect.right() - g.size().x, rect.top()), g, ink);
    width
}

fn paint_words(painter: &Painter, rect: Rect, telemetry: &Telemetry) {
    let font = if telemetry.live {
        semibold(text::LABEL)
    } else {
        regular(text::LABEL)
    };
    let ink = telemetry.ink();
    let mut job = egui::text::LayoutJob::simple_singleline(telemetry.words.clone(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width().max(40.0));
    painter.galley(rect.min, painter.layout_job(job), ink);
}

impl Telemetry {
    fn ink(&self) -> egui::Color32 {
        if self.lit {
            *ON_SURFACE
        } else {
            *ON_SURFACE_VARIANT
        }
    }
}

fn telemetry(
    s: &Settings,
    layout: StudioLayout,
    labels: &Labels<'_>,
    reading: &Reading,
    rumble_progress: Option<f32>,
    rumble_supported: Option<bool>,
) -> Telemetry {
    // Collect currently pressed short button glyphs on the stack (zero heap allocation).
    let face = layout.face_labels(s.swap_face_buttons);
    let mut pressed_buf = [""; BUTTON_MAP.len()];
    let mut pressed_len = 0usize;
    // The back buttons carry their own names on a Steam Deck.
    let paddles = if layout == StudioLayout::SteamDeck {
        ["R4", "L4", "R5", "L5"]
    } else {
        ["P1", "P2", "P3", "P4"]
    };
    let badge_map: [(usize, &str); 20] = [
        (0, face[0]),
        (1, face[1]),
        (2, face[2]),
        (3, face[3]),
        (9, "LB"),
        (10, "RB"),
        (7, "L3"),
        (8, "R3"),
        (11, "↑"),
        (12, "↓"),
        (13, "←"),
        (14, "→"),
        (4, "VIEW"),
        (5, "HOME"),
        (6, "MENU"),
        (15, "SHARE"),
        (16, paddles[0]),
        (17, paddles[1]),
        (18, paddles[2]),
        (19, paddles[3]),
    ];
    for (idx, tag) in badge_map {
        if reading.down(idx) {
            pressed_buf[pressed_len] = tag;
            pressed_len += 1;
        }
    }
    if reading.down(20) {
        pressed_buf[pressed_len] = "PAD";
        pressed_len += 1;
    }
    let pressed_badges = &pressed_buf[..pressed_len];

    let stick_active = reading.stick.0 > 0.01;
    let trig_active = reading.raw_triggers[0] > 0.01
        || reading.raw_triggers[1] > 0.01
        || reading.report.lt > 0
        || reading.report.rt > 0;
    let any_live =
        rumble_progress.is_some() || !pressed_badges.is_empty() || stick_active || trig_active;

    // Right-hand numeric readout / short badge.
    let right_text = if let Some((_tp_idx, (nx, ny))) = reading.touchpad_point
        && (reading.active_control.is_some() || reading.down(20))
    {
        format!("{:.0}%, {:.0}%", nx * 100.0, ny * 100.0)
    } else if stick_active {
        let (rx, ry) = reading.raw_sticks[reading.active_stick];
        let tag = if reading.active_stick == 0 { "L" } else { "R" };
        format!("{tag} {:+.2}, {:+.2}", rx, ry)
    } else if trig_active {
        let lt_pct = (f32::from(reading.report.lt) * 100.0 / 255.0).round() as u32;
        let rt_pct = (f32::from(reading.report.rt) * 100.0 / 255.0).round() as u32;
        if reading.raw_triggers[0] >= reading.raw_triggers[1] {
            format!("LT {lt_pct}%")
        } else {
            format!("RT {rt_pct}%")
        }
    } else if let Some(target) = reading.hovered {
        target.short_badge(layout, s.swap_face_buttons).to_owned()
    } else {
        String::new()
    };

    // Left-hand live callout text.
    let words = if rumble_progress.is_some() {
        if rumble_supported == Some(false) {
            format!("{} · {}", labels.vibration, tr("Not supported"))
        } else {
            format!("{} · {}", labels.vibration, tr("Test"))
        }
    } else if !pressed_badges.is_empty() {
        pressed_badges.join(" · ")
    } else if let Some(target) = reading.active_control.or(reading.hovered) {
        target.label(layout, s.swap_face_buttons)
    } else if stick_active {
        ControlTarget::Stick(reading.active_stick).label(layout, s.swap_face_buttons)
    } else if trig_active {
        let idx = usize::from(reading.raw_triggers[1] > reading.raw_triggers[0]);
        ControlTarget::Trigger(idx).label(layout, s.swap_face_buttons)
    } else {
        layout.label().to_owned()
    };

    Telemetry {
        words,
        value: right_text,
        live: any_live,
        lit: any_live || reading.hovered.is_some(),
    }
}

/// The controller itself, live. `travel` writes how far the triggers are pulled beside them.
#[allow(clippy::too_many_arguments)]
fn paint_picture(
    ui: &Ui,
    s: &Settings,
    layout: StudioLayout,
    geom: &Geometry,
    reading: &Reading,
    anim: &StudioAnim,
    pick_id: Id,
    travel_words: bool,
) {
    let painter = ui.painter();
    let hc = high_contrast();
    let now = ui.input(|i| i.time);
    let motion = spring::motion(ui.ctx());
    let rumble_p = anim.rumble_progress(now);

    // Damped harmonic vibration offset during Rumble Test (disabled in Reduced Motion).
    let shake = match (rumble_p, motion) {
        (Some(p), true) => {
            let env = (1.0 - p) * (1.0 - p);
            let t = p * RUMBLE_SECS as f32;
            vec2(
                (t * 72.0).sin() * 2.6 * env * geom.unit,
                (t * 58.0).cos() * 1.1 * env * geom.unit,
            )
        }
        _ => Vec2::ZERO,
    };

    let c = geom.center + shake;
    let u = geom.unit;
    let p = |dx: f32, dy: f32| c + vec2(dx * u, dy * u);

    // Neutral at rest: ruby is what is pressed or moved right now.
    let (body_fill, well_fill) = if hc {
        (*SURFACE_LOWEST, *SURFACE_LOWEST)
    } else {
        (shade::TINT_SELECTED_FILL.get(), group_fill())
    };
    let rim = Stroke::new(1.5, *OUTLINE);
    let quiet_rim = Stroke::new(1.1, *OUTLINE);
    let pointed = Stroke::new(1.5, *ON_SURFACE);

    // Acoustic vibration wave arcs outside both outer grip flanks during Rumble Test.
    if let Some(rp) = rumble_p {
        let flank_x = if layout == StudioLayout::SteamDeck {
            105.0
        } else {
            98.0
        };
        let flank_y = if layout == StudioLayout::SteamDeck {
            2.0
        } else {
            14.0
        };
        for side in [-1.0_f32, 1.0] {
            let origin = p(side * flank_x, flank_y);
            let wave_count = if motion { 3 } else { 2 };
            for wave in 0..wave_count {
                let phase = if motion {
                    ((rp * 2.4 + wave as f32 * 0.33) % 1.0).clamp(0.0, 1.0)
                } else {
                    0.35 + wave as f32 * 0.35
                };
                let spread = (4.0 + phase * 14.0) * u;
                let arc_h = (12.0 + phase * 12.0) * u;
                let alpha = (1.0 - phase * 0.7) * (1.0 - rp * 0.45) * if hc { 1.0 } else { 0.85 };
                let stroke = Stroke::new(
                    (1.9 - phase * 0.6).max(1.0),
                    ACCENT_TEXT.gamma_multiply(alpha),
                );
                let mut pts = Vec::with_capacity(9);
                for k in 0..=8 {
                    let frac = (k as f32 / 8.0) * 2.0 - 1.0;
                    let curve = (1.0 - frac * frac) * 4.5 * u;
                    pts.push(pos2(
                        origin.x + side * (spread + curve),
                        origin.y + frac * arc_h,
                    ));
                }
                painter.add(Shape::line(pts, stroke));
            }
        }
    }

    // Triggers (LT/RT) with deadzone notch and shoulders (LB/RB) with hover & press glow.
    let trig_dz_frac = (f32::from(reading.zones.trigger) / 100.0).clamp(0.0, 0.9);
    for (i, travel) in [reading.report.lt, reading.report.rt]
        .into_iter()
        .enumerate()
    {
        let trig = geom.triggers[i].translate(shake);
        let trig_hovered = reading.hovered == Some(ControlTarget::Trigger(i));
        let raw_t = reading.raw_triggers[i];
        let trig_stroke = if trig_hovered { pointed } else { quiet_rim };
        painter.rect(
            trig,
            CornerRadius::same(4),
            body_fill,
            trig_stroke,
            StrokeKind::Inside,
        );
        let inner_bar = trig.shrink(1.6);
        // Raw partial fill while inside the trigger dead zone so players see filtering live.
        if raw_t > 0.01 && travel == 0 && !hc {
            let mut raw_bar = inner_bar;
            let raw_w = raw_bar.width() * raw_t;
            if i == 0 {
                raw_bar.min.x = raw_bar.right() - raw_w;
            } else {
                raw_bar.max.x = raw_bar.left() + raw_w;
            }
            painter.rect_filled(
                raw_bar,
                CornerRadius::same(2),
                ON_SURFACE_VARIANT.gamma_multiply(0.35),
            );
        }
        if travel > 0 {
            let mut bar = inner_bar;
            let fill_w = bar.width() * f32::from(travel) / 255.0;
            if i == 0 {
                bar.min.x = bar.right() - fill_w;
            } else {
                bar.max.x = bar.left() + fill_w;
            }
            painter.rect_filled(bar, CornerRadius::same(2), *ACCENT_TEXT);
        }
        // Trigger deadzone threshold tick mark on the bar.
        if trig_dz_frac > 0.005 {
            let notch_x = if i == 0 {
                inner_bar.right() - inner_bar.width() * trig_dz_frac
            } else {
                inner_bar.left() + inner_bar.width() * trig_dz_frac
            };
            painter.line_segment(
                [
                    pos2(notch_x, trig.top() + 1.0),
                    pos2(notch_x, trig.bottom() - 1.0),
                ],
                Stroke::new(1.2, *ON_SURFACE),
            );
        }

        let bump = geom.shoulders[i].translate(shake);
        let sh_idx = 9 + i;
        let sh_down = reading.down(sh_idx);
        let sh_glow = anim.glow[sh_idx];
        let sh_hovered = reading.hovered == Some(ControlTarget::Shoulder(i));
        let bump_rect = if sh_down {
            bump.translate(vec2(0.0, 1.0 * u))
        } else {
            bump
        };
        let bump_fill = if sh_down {
            *MOON
        } else if sh_glow > 0.01 && !hc {
            body_fill.lerp_to_gamma(*MOON, sh_glow)
        } else {
            body_fill
        };
        let bump_stroke = if sh_hovered { pointed } else { rim };
        painter.rect(
            bump_rect,
            CornerRadius::same(3),
            bump_fill,
            bump_stroke,
            StrokeKind::Inside,
        );
        if !travel_words {
            continue;
        }
        let value_buf;
        let value: &str = if travel == 0 {
            "0%"
        } else {
            value_buf = format!("{}%", (f32::from(travel) * 100.0 / 255.0).round());
            &value_buf
        };
        painter.text(
            if i == 0 {
                trig.left_center() - vec2(5.0, 0.0)
            } else {
                trig.right_center() + vec2(5.0, 0.0)
            },
            if i == 0 {
                Align2::RIGHT_CENTER
            } else {
                Align2::LEFT_CENTER
            },
            value,
            if travel > 0 {
                semibold(text::CAPTION)
            } else {
                regular(text::CAPTION)
            },
            if travel > 0 || trig_hovered {
                *ON_SURFACE
            } else {
                *ON_SURFACE_VARIANT
            },
        );
    }

    // Controller chassis silhouette.
    if layout == StudioLayout::SteamDeck {
        let deck = Rect::from_center_size(p(0.0, 2.0), vec2(204.0 * u, 84.0 * u));
        painter.rect(
            deck,
            CornerRadius::same((18.0 * u) as u8),
            body_fill,
            rim,
            StrokeKind::Inside,
        );
        let screen = Rect::from_center_size(p(0.0, 2.0), vec2(88.0 * u, 54.0 * u));
        let screen_active = reading.stick.0 > 0.01
            || reading.report.buttons != 0
            || reading.report.lt > 0
            || reading.report.rt > 0
            || rumble_p.is_some();
        painter.rect(
            screen,
            CornerRadius::same(5),
            well_fill,
            quiet_rim,
            StrokeKind::Inside,
        );
        // The stick's place on the Steam Deck's screen.
        let mid_y = screen.center().y;
        let line_stroke = Stroke::new(
            1.2,
            if screen_active {
                *ACCENT_TEXT
            } else {
                *OUTLINE_VARIANT
            },
        );
        if rumble_p.is_some() && motion {
            let mut wave = Vec::with_capacity(17);
            for step in 0..=16 {
                let frac = step as f32 / 16.0;
                let wx = egui::lerp((screen.left() + 6.0 * u)..=(screen.right() - 6.0 * u), frac);
                let amp = (1.0 - (frac * 2.0 - 1.0).abs()) * 7.0 * u;
                let wy = mid_y + (frac * 18.0 + now as f32 * 40.0).sin() * amp;
                wave.push(pos2(wx, wy));
            }
            painter.add(Shape::line(wave, line_stroke));
        } else {
            let (rx, ry) = reading.raw_sticks[reading.active_stick];
            let dot = pos2(
                screen.center().x + rx * screen.width() * 0.34,
                screen.center().y - ry * screen.height() * 0.32,
            );
            painter.line_segment(
                [
                    pos2(screen.left() + 8.0 * u, mid_y),
                    pos2(screen.right() - 8.0 * u, mid_y),
                ],
                Stroke::new(1.0, *OUTLINE_VARIANT),
            );
            painter.circle_filled(
                dot,
                if screen_active { 3.0 * u } else { 2.0 * u },
                if screen_active {
                    *ACCENT_TEXT
                } else {
                    *ON_SURFACE_VARIANT
                },
            );
        }
    } else {
        paint_grips(painter, p, body_fill, rim);
    }

    // Interactive PlayStation DualSense touchpad (+ lightbar) or Steam Deck haptic trackpads.
    for (tp_idx, maybe_tp) in geom.touchpads.into_iter().enumerate() {
        let Some(tp_raw) = maybe_tp else { continue };
        let tp = tp_raw.translate(shake);
        let hovered = reading.hovered == Some(ControlTarget::Touchpad(tp_idx));
        let active = reading.active_control == Some(ControlTarget::Touchpad(tp_idx))
            || (tp_idx == 0 && reading.down(20));
        let tp_glow = anim.glow[20];
        let enabled_accent = layout == StudioLayout::PlayStation && s.gamepad_touchpad_as_mouse;
        let tp_stroke = if hovered || active {
            pointed
        } else if enabled_accent {
            Stroke::new(1.4, *ON_SURFACE_VARIANT)
        } else {
            quiet_rim
        };
        let tp_fill = if active && !hc {
            well_fill.lerp_to_gamma(*MOON, 0.24)
        } else if tp_glow > 0.01 && !hc {
            well_fill.lerp_to_gamma(*MOON, 0.24 * tp_glow)
        } else {
            well_fill
        };
        painter.rect(
            tp,
            CornerRadius::same(4),
            tp_fill,
            tp_stroke,
            StrokeKind::Inside,
        );

        // DualSense signature flanking lightbar strips.
        if layout == StudioLayout::PlayStation {
            let bar_color = if active || rumble_p.is_some() {
                *ACCENT_TEXT
            } else {
                *OUTLINE
            };
            let bar_w = if active || rumble_p.is_some() {
                2.2
            } else {
                1.5
            };
            for edge_x in [tp.left() - 2.4 * u, tp.right() + 2.4 * u] {
                painter.line_segment(
                    [
                        pos2(edge_x, tp.top() + 3.0 * u),
                        pos2(edge_x, tp.bottom() - 3.0 * u),
                    ],
                    Stroke::new(bar_w, bar_color),
                );
            }
        }

        // Live finger crosshair inside the touchpad/trackpad when hovered or pressed.
        if let Some((pt_idx, (nx, ny))) = reading.touchpad_point
            && pt_idx == tp_idx
        {
            let fp = pos2(
                egui::lerp((tp.left() + 3.0)..=(tp.right() - 3.0), nx),
                egui::lerp((tp.top() + 3.0)..=(tp.bottom() - 3.0), ny),
            );
            painter.line_segment(
                [pos2(tp.left() + 2.0, fp.y), pos2(tp.right() - 2.0, fp.y)],
                Stroke::new(1.0, *OUTLINE),
            );
            painter.line_segment(
                [pos2(fp.x, tp.top() + 2.0), pos2(fp.x, tp.bottom() - 2.0)],
                Stroke::new(1.0, *OUTLINE),
            );
            painter.circle_filled(fp, if active { 3.2 * u } else { 2.3 * u }, *ACCENT_TEXT);
        }
    }

    // Center menu buttons (View / Guide / Menu) with hover, glow, and press ripple.
    for (i, raw_center) in geom.menu.into_iter().enumerate() {
        let center = raw_center + shake;
        let btn_idx = 4 + i;
        let pressed = reading.down(btn_idx);
        let glow = anim.glow[btn_idx];
        let hovered = reading.hovered == Some(ControlTarget::Menu(i));
        let r = if i == 1 {
            if layout == StudioLayout::SteamDeck {
                4.2 * u
            } else {
                5.4 * u
            }
        } else {
            3.1 * u
        };
        paint_press_ripple(
            painter,
            center,
            r,
            anim.press_at[btn_idx],
            now,
            motion,
            hc,
            u,
        );
        let fill = if pressed {
            *MOON
        } else if glow > 0.01 && !hc {
            well_fill.lerp_to_gamma(*MOON, glow)
        } else {
            well_fill
        };
        painter.circle(center, r, fill, if hovered { pointed } else { quiet_rim });
    }

    // Analog Sticks (LS / RS) with deadzone rings, outer saturation ring, spring-back physics,
    // fading motion trail, and dual raw-vs-output indicators.
    let stick_r = 12.5 * u;
    let DeadZones {
        stick, stick_outer, ..
    } = reading.zones;
    let (dz_frac, outer_frac) = stick_ring_fractions(stick.into(), stick_outer.into());
    for (index, axes) in [reading.report.ls, reading.report.rs]
        .into_iter()
        .enumerate()
    {
        let center = geom.sticks[index] + shake;
        let hovered = reading.hovered == Some(ControlTarget::Stick(index));
        let click_idx = 7 + index;
        let clicked = reading.down(click_idx);
        let click_glow = anim.glow[click_idx];

        let target_out = vec2(f32::from(axes.0), -f32::from(axes.1)) / 32767.0;
        let (raw_x, raw_y) = reading.raw_sticks[index];
        let raw_vec = vec2(raw_x, -raw_y);
        let raw_active = raw_vec.length_sq() > 0.0004;

        // Track pointer/gamepad instantaneously while deflected; spring smoothly back on release.
        let sx_id = pick_id.with(("stick-x", index));
        let sy_id = pick_id.with(("stick-y", index));
        let vis_x = if raw_active {
            spring::animate(
                ui.ctx(),
                sx_id,
                target_out.x,
                spring::Tune {
                    stiffness: 2200.0,
                    ratio: 1.0,
                },
            )
        } else {
            spring::animate(ui.ctx(), sx_id, 0.0, STICK_SPRING)
        };
        let vis_y = if raw_active {
            spring::animate(
                ui.ctx(),
                sy_id,
                target_out.y,
                spring::Tune {
                    stiffness: 2200.0,
                    ratio: 1.0,
                },
            )
        } else {
            spring::animate(ui.ctx(), sy_id, 0.0, STICK_SPRING)
        };
        let vis_offset = vec2(vis_x, vis_y);

        let well = if hc {
            well_fill
        } else {
            well_fill.lerp_to_gamma(*MOON, 0.24 * click_glow)
        };
        painter.circle(
            center,
            stick_r,
            well,
            if hovered { pointed } else { quiet_rim },
        );
        // Subtle 4-way cardinal compass ticks inside the stick well rim.
        let tick_col = *OUTLINE_VARIANT;
        for dir in [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y] {
            painter.line_segment(
                [
                    center + dir * (stick_r * 0.78),
                    center + dir * (stick_r * 0.94),
                ],
                Stroke::new(1.0, tick_col),
            );
        }

        if dz_frac > 0.0 {
            if !hc {
                painter.circle_filled(center, stick_r * dz_frac, *OUTLINE_VARIANT);
            }
            painter.circle_stroke(center, stick_r * dz_frac, Stroke::new(1.1, *OUTLINE));
        }
        if stick_outer > 0 {
            let outer_r = stick_r * outer_frac;
            let ring_pts: [Pos2; 25] =
                std::array::from_fn(|step| center + OUTER_RING_UNIT[step] * outer_r);
            painter.extend(Shape::dashed_line(
                &ring_pts,
                Stroke::new(1.1, *OUTLINE),
                2.5 * u,
                2.2 * u,
            ));
        }

        // Where the stick just was, fading.
        if motion && !hc && anim.trail_len[index] > 1 {
            let max_travel = stick_r - 3.0 * u;
            for t_idx in 0..anim.trail_len[index] {
                let (tx, ty, ts) = anim.trail[index][t_idx];
                let age = ((now - ts) / TRAIL_SECS).clamp(0.0, 1.0) as f32;
                let alpha = (1.0 - age) * 0.36;
                let tv = vec2(tx, -ty);
                let tp = center + tv / tv.length().max(1.0) * max_travel;
                painter.circle_filled(
                    tp,
                    (1.5 + (1.0 - age) * 1.3) * u,
                    ON_SURFACE_VARIANT.gamma_multiply(alpha),
                );
            }
        }

        let max_travel = stick_r - 3.0 * u;
        let puck = center + vis_offset / vis_offset.length().max(1.0) * max_travel;
        let lit = vis_offset.length_sq() > 0.0004 || raw_active || clicked;

        // Deflection vector line from well center to stick puck.
        if vis_offset.length_sq() > 0.001 {
            painter.line_segment([center, puck], Stroke::new(1.6, *ACCENT_TEXT));
        }

        // Raw pre-deadzone crosshair dot when raw differs meaningfully from post-deadzone output
        // (e.g., nudging inside the dead zone ring or saturating past outer dead zone).
        if raw_active {
            let raw_pos = center + raw_vec / raw_vec.length().max(1.0) * max_travel;
            if (raw_pos - puck).length() > 1.8 * u {
                painter.circle_stroke(raw_pos, 2.2 * u, Stroke::new(1.1, *ON_SURFACE_VARIANT));
            }
        }

        let puck_r = if clicked {
            4.2 * u
        } else if lit {
            3.5 * u
        } else {
            2.6 * u
        };
        painter.circle(
            puck,
            puck_r,
            if lit {
                *ACCENT_TEXT
            } else {
                *ON_SURFACE_VARIANT
            },
            if lit {
                Stroke::new(1.0, *ON_MOON)
            } else {
                Stroke::NONE
            },
        );
        paint_press_ripple(
            painter,
            center,
            stick_r,
            anim.press_at[click_idx],
            now,
            motion,
            hc,
            u,
        );
        if clicked {
            painter.circle_stroke(center, stick_r, Stroke::new(2.0, *ACCENT_TEXT));
        }
    }

    // D-pad cross with per-direction hover, glow, and press highlight.
    let dpad = geom.dpad + shake;
    let (arm, thick) = (7.8 * u, 4.8 * u);
    painter.rect_filled(
        Rect::from_center_size(dpad, vec2(arm * 2.0, thick)),
        CornerRadius::same(2),
        *OUTLINE,
    );
    painter.rect_filled(
        Rect::from_center_size(dpad, vec2(thick, arm * 2.0)),
        CornerRadius::same(2),
        *OUTLINE,
    );
    if !hc {
        painter.circle_filled(dpad, 1.8 * u, well_fill);
    }

    for (index, dir) in [-Vec2::Y, Vec2::Y, -Vec2::X, Vec2::X]
        .into_iter()
        .enumerate()
    {
        let tip = dpad + dir * (arm * 0.72);
        let btn_idx = 11 + index;
        let down = reading.down(btn_idx);
        let glow = anim.glow[btn_idx];
        let hovered = reading.hovered == Some(ControlTarget::Dpad(index));
        paint_press_ripple(
            painter,
            tip,
            thick * 0.72,
            anim.press_at[btn_idx],
            now,
            motion,
            hc,
            u,
        );
        if down || glow > 0.05 {
            painter.circle_filled(
                tip,
                thick * 0.72,
                if down {
                    *ACCENT_TEXT
                } else {
                    ACCENT_TEXT.gamma_multiply(glow)
                },
            );
        } else if hovered {
            painter.circle_stroke(tip, thick * 0.72, pointed);
        }
    }

    // Face buttons (A/B/X/Y or PlayStation symbols) with hover ring, glow, ripple, and micro-sink.
    let btn_r = if layout == StudioLayout::SteamDeck {
        4.7 * u
    } else {
        6.4 * u
    };
    // The thin ring follows the physical press. The solid button is the mapped output.
    for (idx, glyph) in layout.face_labels(false).into_iter().enumerate() {
        let bc = geom.face[idx] + shake;
        let accent = reading.down(idx);
        let glow = anim.glow[idx];
        let hovered = reading.hovered == Some(ControlTarget::Face(idx));
        paint_press_ripple(painter, bc, btn_r, anim.press_at[idx], now, motion, hc, u);
        if reading.raw_buttons & (1 << idx) != 0 {
            painter.circle_stroke(bc, btn_r + 2.2, Stroke::new(1.1, *ON_SURFACE));
        }
        let draw_r = if accent { btn_r * 0.94 } else { btn_r };
        let fill = if accent {
            *MOON
        } else if glow > 0.05 && !hc {
            well_fill.lerp_to_gamma(*MOON, glow)
        } else {
            well_fill
        };
        let stroke = if hovered { pointed } else { quiet_rim };
        painter.circle(bc, draw_r, fill, stroke);
        let ink = if accent { *ON_MOON } else { *ON_SURFACE };
        painter.text(
            bc,
            Align2::CENTER_CENTER,
            glyph,
            semibold((9.5 * u).clamp(8.0, if travel_words { 11.5 } else { 15.0 })),
            ink,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_press_ripple(
    painter: &Painter,
    center: Pos2,
    base_r: f32,
    press_at: f64,
    now: f64,
    motion: bool,
    hc: bool,
    unit: f32,
) {
    if !motion || now < press_at {
        return;
    }
    let elapsed = now - press_at;
    if elapsed >= RIPPLE_SECS {
        return;
    }
    let t = (elapsed / RIPPLE_SECS) as f32;
    let eased = 1.0 - (1.0 - t) * (1.0 - t);
    let r = base_r + eased * 5.0 * unit;
    let alpha = (1.0 - t) * if hc { 0.9 } else { 0.5 };
    painter.circle_stroke(
        center,
        r,
        Stroke::new(1.3, ON_SURFACE_VARIANT.gamma_multiply(alpha)),
    );
}

/// Under the controller: which extras are on, as one line, and the button that lets it vibrate.
/// True when the test was asked for.
fn footer(
    ui: &mut Ui,
    rect: Rect,
    s: &Settings,
    layout: StudioLayout,
    labels: &Labels<'_>,
    pick_id: Id,
    rumble_supported: Option<bool>,
) -> bool {
    let unsupported = rumble_supported == Some(false);
    let not_supported = format!("{} · {}", labels.vibration, tr("Not supported"));
    let test = format!("{} · {}", labels.vibration, tr("Test"));
    let (words, said) = if unsupported {
        (not_supported.as_str(), not_supported.as_str())
    } else {
        (labels.vibration, test.as_str())
    };
    let face = Face::new(None, words, Tone::Quiet, Size::CONTROL).said(said);
    let width = face.width(ui).min(rect.width());
    let at = Rect::from_min_size(
        pos2(rect.right() - width, rect.bottom() - BUTTON_H),
        vec2(width, BUTTON_H),
    );
    let button = button_in(ui, at, pick_id.with("rumble-test"), face, true);

    let extras = [
        (labels.motion, s.controller_motion),
        (
            labels.touchpad,
            s.gamepad_touchpad_as_mouse || layout == StudioLayout::PlayStation,
        ),
    ];
    let on: Vec<&str> = extras
        .into_iter()
        .filter_map(|(word, on)| on.then_some(word))
        .collect();
    let room = at.left() - rect.left() - crate::theme::plugin_metrics::gap(space::M);
    if !on.is_empty() && room > 40.0 {
        let mut job = egui::text::LayoutJob::simple_singleline(
            on.join(" · "),
            regular(text::LABEL),
            *ON_SURFACE_VARIANT,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let line = ui.painter().layout_job(job);
        let at = pos2(rect.left(), at.center().y - line.size().y / 2.0);
        ui.painter().galley(at, line, *ON_SURFACE_VARIANT);
    }
    button.clicked()
}

fn paint_curve_panel(
    ui: &mut Ui,
    rect: Rect,
    layout: CurveLayout,
    reading: &Reading,
    labels: &Labels<'_>,
) {
    let CurveLayout {
        plot,
        head_h,
        foot_h,
        two_line_foot,
        heading,
        single_foot,
    } = layout;
    let DeadZones {
        stick,
        stick_outer,
        trigger,
    } = reading.zones;
    let painter = ui.painter();
    let inner = rect;

    // Show live stick reading, or live curve hover preview when idle.
    let (live_raw, live_output) = reading.stick;
    let preview_hover = (live_raw <= 0.0)
        .then_some(reading.curve_hover)
        .flatten()
        .map(|hx| (hx, stick_response(hx, stick.into(), stick_outer.into())));
    let (disp_raw, disp_output) = preview_hover.unwrap_or((live_raw, live_output));

    let readout = format!("{:.0}% → {:.0}%", disp_raw * 100.0, disp_output * 100.0);
    let numbers = painter.layout_no_wrap(readout, semibold(text::LABEL), *ON_SURFACE);
    painter.galley(
        pos2(
            inner.right() - numbers.size().x,
            inner.top() + head_h - numbers.size().y,
        ),
        numbers,
        *ON_SURFACE,
    );
    painter.galley(inner.min, heading, *ON_SURFACE);

    let dz_anim = spring::animate(
        ui.ctx(),
        Id::unique("studio-dz"),
        (stick as f32 / 100.0).clamp(0.0, 0.95),
        spring::FOCUS,
    )
    .clamp(0.0, 0.95);
    let outer_anim = spring::animate(
        ui.ctx(),
        Id::unique("studio-outer-dz"),
        (stick_outer as f32 / 100.0).clamp(0.0, 0.5),
        spring::FOCUS,
    )
    .clamp(0.0, 0.5);

    if two_line_foot {
        let line1 = if stick_outer > 0 {
            format!("{}: {}% / {}%", labels.stick_deadzone, stick, stick_outer)
        } else {
            format!("{}: {}%", labels.stick_deadzone, stick)
        };
        let line2 = format!("{}: {}%", labels.trigger_deadzone, trigger);
        let mut job1 = egui::text::LayoutJob::simple_singleline(
            line1,
            regular(text::CAPTION),
            *ON_SURFACE_VARIANT,
        );
        job1.wrap = egui::text::TextWrapping::truncate_at_width(inner.width().max(40.0));
        let g1 = painter.layout_job(job1);
        let mut job2 = egui::text::LayoutJob::simple_singleline(
            line2,
            regular(text::CAPTION),
            *ON_SURFACE_VARIANT,
        );
        job2.wrap = egui::text::TextWrapping::truncate_at_width(inner.width().max(40.0));
        let g2 = painter.layout_job(job2);
        let top_y = inner.bottom() - foot_h;
        painter.galley(pos2(inner.left(), top_y), g1, *ON_SURFACE_VARIANT);
        painter.galley(
            pos2(inner.left(), inner.bottom() - g2.size().y),
            g2,
            *ON_SURFACE_VARIANT,
        );
    } else if let Some(foot) = single_foot {
        painter.galley(
            pos2(inner.left(), inner.bottom() - foot_h),
            foot,
            *ON_SURFACE_VARIANT,
        );
    }

    if plot.width() < 24.0 || plot.height() < 24.0 {
        return;
    }

    let ink = Ink::now();
    // The plot stands on the page's own colour, as the previews' pictures do.
    painter.rect_filled(plot, CornerRadius::ZERO, *NIGHT);
    if reading.curve_hover.is_some() || reading.curve_dragging {
        painter.rect_stroke(
            plot.expand(1.5),
            CornerRadius::same(4),
            Stroke::new(1.0, *ON_SURFACE_VARIANT),
            StrokeKind::Inside,
        );
    }

    for step in 0..=4 {
        let t = step as f32 / 4.0;
        let gx = egui::lerp(plot.left()..=plot.right(), t);
        let gy = egui::lerp(plot.top()..=plot.bottom(), t);
        painter.line_segment(
            [pos2(gx, plot.top()), pos2(gx, plot.bottom())],
            Stroke::new(1.0, ink.quiet),
        );
        painter.line_segment(
            [pos2(plot.left(), gy), pos2(plot.right(), gy)],
            Stroke::new(1.0, ink.quiet),
        );
    }

    // Compact X-axis scale ticks (`0%`, `50%`, `100%`) directly under the plot.
    let tick_y = plot.bottom() + 2.0;
    for (frac, align, label) in [
        (0.0_f32, Align2::LEFT_TOP, "0%"),
        (0.5_f32, Align2::CENTER_TOP, "50%"),
        (1.0_f32, Align2::RIGHT_TOP, "100%"),
    ] {
        painter.text(
            pos2(egui::lerp(plot.left()..=plot.right(), frac), tick_y),
            align,
            label,
            regular(text::CAPTION),
            *ON_SURFACE_VARIANT,
        );
    }

    painter.extend(Shape::dashed_line(
        &[plot.left_bottom(), plot.right_top()],
        Stroke::new(1.1, ink.reference.gamma_multiply(0.55)),
        4.0,
        3.0,
    ));

    let knee_x = egui::lerp(plot.left()..=plot.right(), dz_anim);
    let outer_limit = (1.0 - outer_anim).max(dz_anim);
    let outer_x = egui::lerp(plot.left()..=plot.right(), outer_limit);
    if dz_anim > 0.005 && !ink.high {
        painter.rect_filled(
            Rect::from_min_max(pos2(plot.left(), plot.top()), pos2(knee_x, plot.bottom())),
            CornerRadius::ZERO,
            *OUTLINE_VARIANT,
        );
    }
    if outer_anim > 0.005 && !ink.high {
        painter.rect_filled(
            Rect::from_min_max(pos2(outer_x, plot.top()), pos2(plot.right(), plot.bottom())),
            CornerRadius::ZERO,
            *OUTLINE_VARIANT,
        );
    }
    if dz_anim > 0.005 {
        painter.extend(Shape::dashed_line(
            &[pos2(knee_x, plot.top()), pos2(knee_x, plot.bottom())],
            Stroke::new(1.1, *OUTLINE),
            3.0,
            3.0,
        ));
    }
    if outer_anim > 0.005 {
        painter.extend(Shape::dashed_line(
            &[pos2(outer_x, plot.top()), pos2(outer_x, plot.bottom())],
            Stroke::new(1.1, *OUTLINE),
            3.0,
            3.0,
        ));
    }
    if !ink.high {
        painter.add(Shape::convex_polygon(
            vec![
                pos2(knee_x, plot.bottom()),
                pos2(outer_x, plot.top()),
                plot.right_top(),
                plot.right_bottom(),
            ],
            ink.wash,
            Stroke::NONE,
        ));
    }
    let (raw_pts, raw_len) = response_curve_points_stack(dz_anim, outer_anim);
    let mut pts = Vec::with_capacity(raw_len);
    for &(x, y) in &raw_pts[..raw_len] {
        pts.push(pos2(
            egui::lerp(plot.left()..=plot.right(), x),
            egui::lerp(plot.bottom()..=plot.top(), y),
        ));
    }
    painter.add(Shape::line(pts, Stroke::new(2.4, ink.get)));
    painter.circle_filled(pos2(knee_x, plot.bottom()), 3.2, ink.get);
    if outer_anim > 0.005 {
        painter.circle_filled(pos2(outer_x, plot.top()), 3.2, ink.get);
    }

    // Dual-dot live marker (raw reference on 1:1 diagonal vs remapped output on curve).
    let show_live = live_raw > 0.0;
    if show_live || preview_hover.is_some() {
        let marker_x = plot.left() + plot.width() * disp_raw;
        let out_y = plot.bottom() - plot.height() * disp_output;
        let ref_y = plot.bottom() - plot.height() * disp_raw;
        let marker = pos2(marker_x, out_y);
        let ref_pt = pos2(marker_x, ref_y);

        // Crosshairs to X and Y axes.
        let guide_alpha = if show_live { 0.85 } else { 0.45 };
        painter.line_segment(
            [pos2(marker_x, plot.bottom()), marker],
            Stroke::new(1.0, ON_SURFACE_VARIANT.gamma_multiply(guide_alpha)),
        );
        painter.line_segment(
            [pos2(plot.left(), out_y), marker],
            Stroke::new(1.0, ON_SURFACE_VARIANT.gamma_multiply(guide_alpha)),
        );

        // Delta segment connecting raw 1:1 diagonal point to remapped output point.
        if (ref_y - out_y).abs() > 2.5 {
            painter.line_segment(
                [ref_pt, marker],
                Stroke::new(1.3, ON_SURFACE_VARIANT.gamma_multiply(0.75)),
            );
            painter.circle(ref_pt, 3.0, *NIGHT, Stroke::new(1.2, *ON_SURFACE_VARIANT));
        }

        if show_live {
            painter.circle(marker, 5.2, *MOON, Stroke::new(1.8, *ON_SURFACE));
        } else {
            painter.circle(marker, 4.2, *NIGHT, Stroke::new(1.6, *ACCENT_TEXT));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Look;

    fn test_labels() -> Labels<'static> {
        Labels {
            title: "Controller Studio",
            stick_response: "Stick response",
            stick_deadzone: "Stick dead zone",
            trigger_deadzone: "Trigger dead zone",
            motion: "Motion",
            touchpad: "Touchpad input",
            vibration: "Vibration",
        }
    }

    /// The picture as the test page shows it for the first controller.
    fn page(
        ui: &mut Ui,
        s: &Settings,
        style: Style,
        pads: &PadsView,
        support: &std::collections::BTreeMap<String, bool>,
    ) -> Option<Option<String>> {
        let pad = pads.pads.first();
        let layout = StudioLayout::detect(pad, style);
        let supported = pad.map(|p| support.get(&p.key).copied().unwrap_or(true));
        let labels = test_labels();
        studio(ui, s, pad, &Mapping::default(), layout, supported, &labels)
    }

    #[test]
    fn layouts_adapt_face_labels_and_nintendo_swap() {
        assert_eq!(StudioLayout::Xbox.face_labels(false), ["A", "B", "X", "Y"]);
        assert_eq!(StudioLayout::Xbox.face_labels(true), ["B", "A", "Y", "X"]);
        assert_eq!(
            StudioLayout::PlayStation.face_labels(false),
            ["×", "○", "□", "△"]
        );
        assert_eq!(
            StudioLayout::Nintendo.face_labels(false),
            ["B", "A", "Y", "X"]
        );
        assert_eq!(
            StudioLayout::SteamDeck.face_labels(false),
            ["A", "B", "X", "Y"]
        );
    }

    #[test]
    fn stick_response_holds_zero_in_deadzone_and_ramps_to_one() {
        assert_eq!(stick_response(0.0, 15, 0), 0.0);
        assert_eq!(stick_response(0.15, 15, 0), 0.0);
        assert!((stick_response(0.575, 15, 0) - 0.5).abs() < 1e-4);
        assert!((stick_response(1.0, 15, 0) - 1.0).abs() < 1e-4);
        // Inner 10% + outer 20%: [0.10, 0.80] -> [0.0, 1.0], saturating at 0.80.
        assert_eq!(stick_response(0.10, 10, 20), 0.0);
        assert!((stick_response(0.45, 10, 20) - 0.5).abs() < 1e-4);
        assert!((stick_response(0.80, 10, 20) - 1.0).abs() < 1e-4);
        assert!((stick_response(1.0, 10, 20) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn deadzone_rings_share_scale_and_degenerate_curve_steps_cleanly() {
        // Consistent [0..=1] radial scaling: inner never renders outside outer.
        for dz in [0, 10, 35, 50, 70, 95] {
            for outer in [0, 15, 35, 50] {
                let (inner_r, outer_r) = stick_ring_fractions(dz, outer);
                assert!(
                    inner_r <= outer_r,
                    "inner ring {inner_r} exceeded outer ring {outer_r} for dz={dz}%, outer={outer}%"
                );
            }
        }
        assert_eq!(stick_ring_fractions(35, 35), (0.35, 0.65));
        assert_eq!(stick_ring_fractions(70, 50), (0.50, 0.50));

        // Degenerate `outer_limit <= dz`: vertical step from (dz, 0) to (dz, 1), not a ramp to (1, 1).
        assert_eq!(
            response_curve_points(0.60, 0.50),
            vec![(0.0, 0.0), (0.60, 0.0), (0.60, 1.0), (1.0, 1.0)]
        );
        assert_eq!(
            response_curve_points(0.50, 0.50),
            vec![(0.0, 0.0), (0.50, 0.0), (0.50, 1.0), (1.0, 1.0)]
        );
        // Normal curve ramps linearly from dz to 1 - outer.
        let normal = response_curve_points(0.10, 0.20);
        assert_eq!(normal.len(), 5);
        assert_eq!(normal[1], (0.10, 0.0));
        assert!((normal[2].0 - 0.45).abs() < 1e-5 && (normal[2].1 - 0.5).abs() < 1e-5);
        assert!((normal[3].0 - 0.80).abs() < 1e-5 && (normal[3].1 - 1.0).abs() < 1e-5);
    }

    #[test]
    fn studio_anim_triggers_rumble_decays_glow_and_goes_idle_after_settling() {
        let mut anim = StudioAnim::default();
        let idle = Reading::sample((0, [0; 6]), &Mapping::default(), PadSettings::default());
        assert!(
            !anim.step(1.0, &idle, true),
            "idle studio requests no repaints"
        );

        anim.trigger_rumble(1.0);
        assert!(anim.rumble_progress(1.1).is_some());
        assert!(
            anim.step(1.1, &idle, true),
            "active rumble requests repaints"
        );
        assert!(anim.rumble_progress(2.0).is_none());
        assert!(
            !anim.step(2.0, &idle, true),
            "finished rumble settles cleanly"
        );

        let pressed = Reading::sample((1, [0; 6]), &Mapping::default(), PadSettings::default());
        assert!(anim.step(2.1, &pressed, true));
        assert_eq!(anim.glow[0], 1.0);
        assert!(
            anim.step(2.15, &idle, true),
            "releasing button starts glow decay"
        );
        assert!(
            anim.step(2.22, &idle, true),
            "mid-decay glow is strictly between 0 and 1"
        );
        assert!(anim.glow[0] > 0.0 && anim.glow[0] < 1.0);
        assert!(
            !anim.step(3.0, &idle, true),
            "fully decayed studio is idle again"
        );
        assert_eq!(anim.glow[0], 0.0);

        // Reduced motion snaps glow immediately without extra frames.
        anim.step(4.0, &pressed, false);
        assert_eq!(anim.glow[0], 1.0);
        assert!(!anim.step(4.02, &idle, false));
        assert_eq!(anim.glow[0], 0.0);

        // A slightly drifting or steadily held stick must NOT spin idle repaints once its
        // initial trail expires (regression for `now - prev.2 > 0.025`).
        let mut drift_anim = StudioAnim::default();
        let drifted = Reading::sample(
            (0, [3000, 0, 0, 0, 0, 0]),
            &Mapping::default(),
            PadSettings::default(),
        );
        assert!(drift_anim.step(1.0, &drifted, true));
        assert!(drift_anim.step(1.05, &drifted, true));
        assert_eq!(drift_anim.trail_len[0], 1);
        assert!(!drift_anim.step(1.6, &drifted, true));
        assert!(!drift_anim.step(1.7, &drifted, true));
        assert_eq!(drift_anim.trail_len[0], 0);
        let moved = Reading::sample(
            (0, [16000, 0, 0, 0, 0, 0]),
            &Mapping::default(),
            PadSettings::default(),
        );
        assert!(drift_anim.step(1.8, &moved, true));
        assert_eq!(drift_anim.trail_len[0], 1);
    }

    #[test]
    fn rumble_test_emits_hardware_request_for_supported_pad_and_labels_unsupported() {
        crate::theme::own_palette();
        let labels = test_labels();
        let settings = Settings::default();
        let make_pads = |key: &str| PadsView {
            pads: vec![PadEntry {
                id: 1,
                index: 0,
                key: key.to_owned(),
                name: "Test Pad".to_owned(),
                brand: crate::pads_view::PadBrand::Xbox,
                read_raw: None,
            }],
            ..PadsView::default()
        };

        let click_rumble = |supported: bool| -> (Option<Option<String>>, Vec<String>) {
            let ctx = egui::Context::default();
            let pads = make_pads("pad-1");
            let mut support = std::collections::BTreeMap::new();
            support.insert("pad-1".to_owned(), supported);
            let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(680.0, 420.0));
            let mut rumble_pos = None;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    let _ = page(ui, &settings, Style::Xbox, &pads, &support);
                },
            );
            out.textures_delta.clear();
            for s in &out.shapes {
                if let egui::Shape::Text(t) = &s.shape
                    && t.galley.text().starts_with(labels.vibration)
                {
                    rumble_pos = Some(t.pos + t.galley.size() * 0.5);
                }
            }
            let pos = rumble_pos.expect("rumble pill present");
            let mut req = None;
            let mut last_texts = Vec::new();
            for pressed in [true, false] {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        events: vec![
                            egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton {
                                pos,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                        ..Default::default()
                    },
                    |ui| {
                        if let Some(r) = page(ui, &settings, Style::Xbox, &pads, &support) {
                            req = Some(r);
                        }
                    },
                );
                out.textures_delta.clear();
                last_texts = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                        _ => None,
                    })
                    .collect();
            }
            (req, last_texts)
        };

        let (supported_req, supported_texts) = click_rumble(true);
        assert_eq!(supported_req, Some(Some("pad-1".to_owned())));
        assert!(!supported_texts.iter().any(|t| t.contains("Not supported")));

        let (unsupported_req, unsupported_texts) = click_rumble(false);
        assert_eq!(
            unsupported_req, None,
            "unsupported controller must not send hardware rumble command"
        );
        assert!(
            unsupported_texts
                .iter()
                .any(|t| t.contains("Not supported")),
            "unsupported controller must be clearly labeled: {unsupported_texts:?}"
        );
    }

    #[test]
    fn what_follows_the_card_stands_below_it_at_its_left_edge() {
        crate::theme::own_palette();
        for width in [680.0_f32, 420.0_f32] {
            let ctx = egui::Context::default();
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, 900.0));
            let mut card = Rect::NOTHING;
            let mut next = Rect::NOTHING;
            for _ in 0..3 {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        let drawn = ui.vertical(|ui| {
                            let _ = page(
                                ui,
                                &Settings::default(),
                                Style::Xbox,
                                &PadsView::default(),
                                &std::collections::BTreeMap::new(),
                            );
                            next = ui.label("the next row").rect;
                        });
                        card = drawn.response.rect;
                    },
                );
                out.textures_delta.clear();
            }
            assert_eq!(next.left(), card.left(), "{width} wide");
            assert!(
                next.top() >= card.top() + PANEL_H,
                "{width} wide: the next row at {next:?} lies over the card"
            );
        }
    }

    #[test]
    fn layout_pills_tab_left_to_right_in_wide_and_stacked_headers() {
        crate::theme::own_palette();
        let settings = Settings::default();
        let pads = PadsView::default();
        for width in [680.0_f32, 420.0_f32] {
            let ctx = egui::Context::default();
            let pick_id = Id::unique("controller-studio-layout");
            let ids: Vec<Id> = StudioLayout::ALL
                .into_iter()
                .enumerate()
                .map(|(n, _)| pick_id.with(n))
                .collect();
            let run_frame = |events: Vec<egui::Event>| {
                let mut raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 600.0))),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw.take(), |ui| {
                    let _ = page(
                        ui,
                        &settings,
                        Style::Xbox,
                        &pads,
                        &std::collections::BTreeMap::new(),
                    );
                });
                out.textures_delta.clear();
            };
            run_frame(Vec::new());
            ctx.memory_mut(|m| m.request_focus(ids[0]));
            run_frame(Vec::new());
            assert_eq!(
                ctx.memory(|m| m.focused()),
                Some(ids[0]),
                "width={width}: starts on Xbox"
            );
            for expected in &ids[1..] {
                run_frame(vec![egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }]);
                assert_eq!(
                    ctx.memory(|m| m.focused()),
                    Some(*expected),
                    "width={width}: Tab advances left-to-right"
                );
            }
        }
    }

    /// Deterministic visual review renderer for Desktop Controller Studio across themes,
    /// layouts, German localization, and live interactive states:
    /// `NIGHTJAR_STUDIO_SHOTS=/tmp/controller-studio-review cargo test -p nightjar-desktop-ui --lib controller_studio_review_shots -- --ignored`.
    #[test]
    #[ignore = "writes PNGs; set NIGHTJAR_STUDIO_SHOTS"]
    fn controller_studio_review_shots() {
        use crate::shot::Canvas;
        use crate::strings::Lang;
        use std::sync::Arc;

        let Some(dir) = std::env::var_os("NIGHTJAR_STUDIO_SHOTS").map(std::path::PathBuf::from)
        else {
            return;
        };
        std::fs::create_dir_all(&dir).expect("create studio shots dir");

        let render = |name: &str,
                      width: f32,
                      height: f32,
                      look_val: Look,
                      lang: Lang,
                      layout_style: Style,
                      settings: Settings,
                      pads: PadsView,
                      rumble: bool,
                      hover_curve: bool| {
            // Under a name that ends in "-test" the test runs, with Back held for part of its second.
            let testing = name.ends_with("-test");
            let mut test = ControllerTest::default();
            crate::theme::own_look(look_val);
            let ctx = egui::Context::default();
            crate::theme::apply(&ctx);
            crate::strings::set(lang);

            let ppp = 1.5_f32;
            let mut canvas = Canvas::new((width * ppp) as usize, (height * ppp) as usize);
            let screen = Rect::from_min_size(Pos2::ZERO, vec2(width, height));
            let labels = crate::ui::settings::controller_section::studio_labels();

            let mut t = 1.0_f64;
            for frame_idx in 0..8 {
                let mut events = Vec::new();
                if hover_curve && frame_idx >= 4 {
                    events.push(egui::Event::PointerMoved(pos2(width * 0.78, height * 0.56)));
                }
                if rumble && frame_idx == 5 {
                    // Click the Rumble Test pill near bottom-right of the left panel.
                    let rx = width * 0.50;
                    let ry = height - 58.0;
                    events.push(egui::Event::PointerMoved(pos2(rx, ry)));
                    events.push(egui::Event::PointerButton {
                        pos: pos2(rx, ry),
                        pressed: true,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    });
                    events.push(egui::Event::PointerButton {
                        pos: pos2(rx, ry),
                        pressed: false,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(t),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        if testing && frame_idx == 0 {
                            test.start();
                        }
                        test.step(ui.ctx(), &pads, settings.swap_face_buttons, false);
                        egui::CentralPanel::default()
                            .frame(
                                egui::Frame::NONE
                                    .fill(*crate::theme::NIGHT)
                                    .inner_margin(16.0),
                            )
                            .show(ui, |ui| {
                                if !testing {
                                    let none = std::collections::BTreeMap::new();
                                    let _ = page(ui, &settings, layout_style, &pads, &none);
                                    return;
                                }
                                let card = Card {
                                    s: &settings,
                                    style: layout_style,
                                    pads: &pads,
                                    layers: &Default::default(),
                                    rumble: &Default::default(),
                                    labels: &labels,
                                    tv: false,
                                    device_motion: false,
                                    value: &|_, _| "10%".to_owned(),
                                };
                                card.show(ui, &mut Chosen::default(), &mut test);
                            });
                    },
                );
                canvas.update_textures(&out.textures_delta);
                out.textures_delta.clear();
                if frame_idx == 7 {
                    let prims = ctx.tessellate(out.shapes, ppp);
                    canvas.paint(&prims, ppp);
                }
                t += if testing { 0.1 } else { 0.032 };
            }
            canvas.save(&dir.join(format!("{name}.png")));
            crate::strings::set(Lang::En);
            crate::theme::own_palette();
        };

        let base_s = Settings {
            deadzone: 15,
            stick_outer_deadzone: 10,
            trigger_deadzone: 8,
            controller_motion: true,
            gamepad_touchpad_as_mouse: true,
            ..Settings::default()
        };

        // 1. Night — Idle Xbox with curve hover preview.
        render(
            "desktop-night-idle",
            720.0,
            400.0,
            Look::Night,
            Lang::En,
            Style::Xbox,
            base_s.clone(),
            PadsView::default(),
            false,
            true,
        );

        // 2. Night — Active DualSense (stick deflected + A/RB/LT/RT pressed + touchpad).
        let active_ps = PadsView {
            pads: vec![PadEntry {
                id: 1,
                index: 0,
                key: "ps5".into(),
                name: "DualSense".into(),
                brand: PadBrand::PlayStation,
                read_raw: Some(Arc::new(|| {
                    (
                        (1 << 0) | (1 << 10) | (1 << 11) | (1 << 20),
                        [21500, -15200, -11000, 9500, 19500, 29800],
                    )
                })),
            }],
            ..PadsView::default()
        };
        render(
            "desktop-night-active-dualsense",
            720.0,
            400.0,
            Look::Night,
            Lang::En,
            Style::PlayStation,
            base_s.clone(),
            active_ps.clone(),
            false,
            false,
        );

        // 3. Night — Live Rumble Test pulse on Xbox.
        render(
            "desktop-night-rumble",
            720.0,
            400.0,
            Look::Night,
            Lang::En,
            Style::Xbox,
            base_s.clone(),
            PadsView::default(),
            true,
            false,
        );

        // 4. Day — Active Nintendo layout (swapped face buttons).
        let mut day_s = base_s.clone();
        day_s.swap_face_buttons = true;
        let active_nin = PadsView {
            pads: vec![PadEntry {
                id: 1,
                index: 0,
                key: "switch".into(),
                name: "Switch Pro".into(),
                brand: PadBrand::Nintendo,
                read_raw: Some(Arc::new(|| {
                    (
                        (1 << 1) | (1 << 9),
                        [-18000, -14000, 12000, 8000, 25000, 9000],
                    )
                })),
            }],
            ..PadsView::default()
        };
        render(
            "desktop-day-active-nintendo",
            720.0,
            400.0,
            Look::Day,
            Lang::En,
            Style::Nintendo,
            day_s,
            active_nin,
            false,
            false,
        );

        // 5. OLED — Steam Deck active handheld layout.
        let active_deck = PadsView {
            pads: vec![PadEntry {
                id: 1,
                index: 0,
                key: "deck".into(),
                name: "Steam Deck".into(),
                brand: PadBrand::Xbox,
                read_raw: Some(Arc::new(|| {
                    ((1 << 0) | (1 << 3), [17000, -11000, 0, 0, 14000, 26000])
                })),
            }],
            ..PadsView::default()
        };
        render(
            "desktop-oled-steamdeck",
            720.0,
            400.0,
            Look::Oled,
            Lang::En,
            Style::Xbox,
            base_s.clone(),
            active_deck,
            false,
            false,
        );

        // 6. High-Contrast — Active DualSense.
        render(
            "desktop-hc-active",
            720.0,
            400.0,
            Look::HighContrast,
            Lang::En,
            Style::PlayStation,
            base_s.clone(),
            active_ps,
            false,
            false,
        );

        // 7. German narrow stacked layout stress test.
        render(
            "desktop-de-stacked",
            440.0,
            760.0,
            Look::Night,
            Lang::De,
            Style::Xbox,
            base_s.clone(),
            PadsView::default(),
            false,
            false,
        );

        // 8. The controller test, with Back held.
        let sizes = [("wide", 720.0, 480.0), ("narrow", 400.0, 860.0)];
        for (shape, width, height) in sizes {
            for (look, looks, lang) in [
                ("night", Look::Night, Lang::En),
                ("day-de", Look::Day, Lang::De),
                ("hc", Look::HighContrast, Lang::En),
            ] {
                let calls = std::sync::atomic::AtomicU32::new(0);
                let raw = move || match calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) {
                    0..8 => (0, [0; 6]),
                    _ => ((1 << 1) | (1 << 10), [21_000, -14_000, 0, 0, 0, 24_000]),
                };
                let pads = PadsView {
                    pads: vec![PadEntry {
                        id: 1,
                        index: 0,
                        key: "ps5".into(),
                        name: "DualSense".into(),
                        brand: PadBrand::PlayStation,
                        read_raw: Some(Arc::new(raw)),
                    }],
                    ..PadsView::default()
                };
                render(
                    &format!("{shape}-{look}-test"),
                    width,
                    height,
                    looks,
                    lang,
                    Style::PlayStation,
                    base_s.clone(),
                    pads,
                    false,
                    false,
                );
            }
        }
    }
}
