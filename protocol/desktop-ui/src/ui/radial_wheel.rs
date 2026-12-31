//! Nightjar 8.0 "Hold Start" 8-sector Radial Quick Wheel HUD overlay for Desktop.
//!
//! Renders a zero-blur Smoked Obsidian annular quick wheel (`SURFACE_HUD_FILL` / `SURFACE_HUD_RIM`)
//! driven by [`nightjar_policy::radial_wheel::RadialWheelState`], with High-Contrast (`>= 7:1`
//! WCAG AAA) support, dynamic controller/keyboard/remote glyphs via
//! [`nightjar_policy::input_glyphs`], and a 2-second cancelable Disconnect countdown ring.
//!
//! Inspired by Moonlight V+'s Start-hold wheel overlay (qiin2333/moonlight-vplus, GPL-3.0).

use std::f32::consts::{FRAC_PI_2, TAU};
use std::sync::LazyLock;

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{
    Color32, Context, Id, Order, Pos2, Rect, Sense, Shape, Stroke, Ui, UiBuilder, Vec2, pos2, vec2,
};
use nightjar_policy::input_glyphs::{self, Glyph, Hint, Source, Style};
use nightjar_policy::launch::Leaving;
use nightjar_policy::radial_wheel::{
    DISCONNECT_COUNTDOWN_MS, Phase, Place, RadialWheelState, SECTOR_COUNT, Sector,
    place_from_vector,
};
use nightjar_policy::wheel_slots::Seat;

use super::control_center_cards::{line, lines};
use super::design_tokens as tokens;
use super::safe_area;
use super::widgets::longest_word;
use crate::glyphs::{self, Icon};
use crate::input_source::InputSource;
use crate::strings::{en, tr, trf};
use crate::theme::{bold, high_contrast, obsidian_ruby as ob, regular, semibold};

/// Angular sweep of each of the 8 sectors (45 degrees).
const SECTOR_SWEEP_DEG: f32 = 360.0 / (SECTOR_COUNT as f32);
/// Angular gap between adjacent wedges in degrees.
const SECTOR_GAP_DEG: f32 = 2.6;
/// The settings' wheel: its largest side, the room around it, and the width of the focus ring.
const EDITOR_SIZE: f32 = 380.0;
const EDITOR_MARGIN: f32 = 6.0;
const EDITOR_FOCUS: f32 = 3.0;
/// Between a place's icon and its name, and around the name inside its place.
const ICON_GAP: f32 = 4.0;
const NAME_AIR: f32 = 3.0;
/// How far out a place's icon and name stand, in parts of the ring's two radii together: a little nearer
/// the rim or the middle where the name has more room there.
const STANDS: [f32; 3] = [0.53, 0.57, 0.49];
/// The size of a name, and the smaller one that keeps a long word whole.
const NAME_SIZES: [f32; 2] = [1.0, 0.9];
const NAME_ROWS: usize = 3;
/// Tessellation subdivisions along each wedge's inner and outer arcs.
const WEDGE_ARC_STEPS: usize = 16;

/// Precomputed unit-circle directions for one place (eliminates ~430 `sincosf` calls/frame).
struct SectorUnitGeom {
    arc: [Vec2; WEDGE_ARC_STEPS + 1],
    mid: Vec2,
}

static WHEEL_UNIT_GEOM: LazyLock<[SectorUnitGeom; SECTOR_COUNT]> = LazyLock::new(|| {
    std::array::from_fn(|idx| {
        let center_deg = -90.0 + Place::ALL[idx].angle_deg();
        let start_deg = center_deg - SECTOR_SWEEP_DEG * 0.5 + SECTOR_GAP_DEG * 0.5;
        let end_deg = center_deg + SECTOR_SWEEP_DEG * 0.5 - SECTOR_GAP_DEG * 0.5;
        let start_rad = start_deg.to_radians();
        let end_rad = end_deg.to_radians();
        let arc = std::array::from_fn(|i| {
            let t = i as f32 / WEDGE_ARC_STEPS as f32;
            let (s, c) = (start_rad + (end_rad - start_rad) * t).sin_cos();
            vec2(c, s)
        });
        let (ms, mc) = center_deg.to_radians().sin_cos();
        SectorUnitGeom {
            arc,
            mid: vec2(mc, ms),
        }
    })
});

/// Live feature states reflected as subtle indicators / labels on the 8 radial wheel sectors.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WheelToggles {
    pub controller_mouse_active: bool,
    pub controller_mouse_available: bool,
    pub screenshot_available: bool,
    pub leaving: Leaving,
    pub virtual_keyboard_visible: bool,
    pub stats_overlay_visible: bool,
    pub dvr_available: bool,
    pub mic_available: bool,
    pub mic_muted: bool,
}

/// What one place of the wheel shows on this frame.
#[derive(Clone, Copy, Debug)]
pub struct Shown<'a> {
    pub label: &'a str,
    /// None: nothing sits here.
    pub icon: Option<Icon>,
    pub active: bool,
    pub available: bool,
    /// What the countdown says for a way out; None for all that runs at once.
    pub leaving: Option<&'a str>,
}

/// How `seat` shows. `offered`: whether the stream has this Control Center tile now.
pub fn shown<'a>(
    seat: Seat<'a>,
    toggles: WheelToggles,
    offered: impl Fn(&str) -> bool,
) -> Shown<'a> {
    let chord = |label, available| Shown {
        label,
        icon: Some(Icon::Keyboard),
        active: false,
        available,
        leaving: None,
    };
    match seat {
        Seat::Action(sector) => Shown {
            label: sector_label(sector, toggles),
            icon: Some(sector_icon(sector)),
            active: sector_active(sector, toggles),
            available: sector_available(sector, toggles),
            leaving: sector
                .requires_countdown()
                .then(|| sector_label(sector, toggles)),
        },
        Seat::Tile(id) => {
            let label = tile_label(id);
            Shown {
                label,
                icon: Some(crate::stream_menu::icon(id)),
                active: false,
                available: offered(id),
                leaving: (id == "quit_game").then_some(label),
            }
        }
        Seat::BuiltIn { id, keys } => chord(crate::stream_menu::built_in_label(id), keys.is_some()),
        Seat::Shortcut(shortcut) => chord(&shortcut.name, true),
        Seat::Empty => Shown {
            label: tr(en("Nothing")),
            icon: None,
            active: false,
            available: false,
            leaving: None,
        },
    }
}

/// A Control Center tile's short name, whether or not this device's Control Center has the tile.
pub fn tile_label(id: &'static str) -> &'static str {
    nightjar_policy::stream_menu::label(id).map_or(id, |label| tr(label.en))
}

/// Snapshot handed to [`draw`] for one frame of the radial quick wheel overlay.
#[derive(Clone, Copy, Debug)]
pub struct View<'a> {
    pub state: RadialWheelState,
    pub now_ms: u64,
    /// What sits in each place, clockwise from the top ([`shown`]).
    pub places: [Shown<'a>; SECTOR_COUNT],
    pub input: InputSource,
    /// Style of the controller holding the wheel button (if known), used for button glyph names.
    pub pad_style: Option<Style>,
    /// Which button is held to open the radial wheel (`Start` or `Guide`).
    pub hold_button: nightjar_policy::radial_wheel::HoldButton,
    pub swap_face_buttons: bool,
}

/// Pointer/touch interaction emitted by [`draw`] on the current frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Hover(Option<Place>),
    Select(Place),
    Cancel,
}

/// The wheel's colours, at night (it stands over a stream) and in high contrast.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Palette {
    scrim: Color32,
    wedge_fill: Color32,
    wedge_unavailable_fill: Color32,
    wedge_selected_fill: Color32,
    wedge_selected_unavailable_fill: Color32,
    wedge_danger_fill: Color32,
    wedge_rim: Color32,
    wedge_unavailable_rim: Color32,
    wedge_rim_width: f32,
    label_ink: Color32,
    icon_ink: Color32,
    unavailable_ink: Color32,
    selected_ink: Color32,
    danger_ink: Color32,
    active_dot: Color32,
    hub_fill: Color32,
    hub_rim_neutral: Color32,
    hub_rim_selected: Color32,
    hub_rim_width: f32,
    hub_title_ink: Color32,
    hub_sub_ink: Color32,
    countdown_track: Color32,
    countdown_arc: Color32,
    countdown_width: f32,
}

/// The wheel over a stream: the HUD's fill, one ruby for the sector that is picked, no blur.
fn palette(hc: bool) -> Palette {
    if hc {
        Palette {
            scrim: tokens::COLOR_SCRIM,
            wedge_fill: ob::HC_CANVAS,
            wedge_unavailable_fill: ob::HC_CANVAS,
            wedge_selected_fill: ob::HC_RUBY_FILL,
            wedge_selected_unavailable_fill: ob::HC_CANVAS,
            wedge_danger_fill: ob::HC_ERROR,
            wedge_rim: ob::HC_ON_SURFACE,
            wedge_unavailable_rim: ob::HC_RIM,
            wedge_rim_width: 2.0,
            label_ink: ob::HC_ON_SURFACE,
            icon_ink: ob::HC_ON_SURFACE,
            unavailable_ink: ob::HC_RIM,
            selected_ink: ob::HC_RUBY_ON_FILL,
            danger_ink: ob::HC_RUBY_ON_FILL,
            active_dot: ob::HC_RUBY_TEXT,
            hub_fill: ob::HC_CANVAS,
            hub_rim_neutral: ob::HC_ON_SURFACE,
            hub_rim_selected: ob::HC_RIM,
            hub_rim_width: 2.5,
            hub_title_ink: ob::HC_ON_SURFACE,
            hub_sub_ink: ob::HC_RUBY_TEXT,
            countdown_track: tokens::TINT_SEG_ON_FILL,
            countdown_arc: ob::HC_RUBY_TEXT,
            countdown_width: 4.5,
        }
    } else {
        Palette {
            scrim: ob::DRAWER_SCRIM,
            wedge_fill: ob::SURFACE_HUD_FILL,
            wedge_unavailable_fill: ob::SURFACE_HUD_FILL,
            wedge_selected_fill: ob::RUBY_FILL,
            wedge_selected_unavailable_fill: ob::DRAWER_CARD_FILL,
            wedge_danger_fill: tokens::COLOR_DANGER_SOFT_FILL,
            wedge_rim: ob::SURFACE_HUD_RIM,
            wedge_unavailable_rim: ob::SURFACE_HUD_RIM,
            wedge_rim_width: 1.0,
            label_ink: ob::SURFACE_HUD_LABEL,
            icon_ink: ob::DRAWER_LABEL_SECONDARY,
            unavailable_ink: ob::NIGHT_OUTLINE,
            selected_ink: ob::RUBY_ON_FILL,
            danger_ink: tokens::COLOR_DANGER_TEXT,
            active_dot: ob::RUBY_TEXT,
            hub_fill: ob::DRAWER_PANEL_FILL,
            hub_rim_neutral: ob::SURFACE_HUD_RIM,
            hub_rim_selected: ob::SURFACE_HUD_RIM,
            hub_rim_width: 1.0,
            hub_title_ink: ob::SURFACE_HUD_LABEL,
            hub_sub_ink: ob::DRAWER_LABEL_SECONDARY,
            countdown_track: tokens::TINT_TRACK_FILL,
            countdown_arc: ob::RUBY_TEXT,
            countdown_width: 4.5,
        }
    }
}

/// Geometry of the 8-sector annular wheel centered in `usable`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub center: Pos2,
    pub outer_r: f32,
    pub inner_r: f32,
    pub hub_r: f32,
}

impl Geometry {
    pub fn fit(usable: Rect) -> Self {
        let min_dim = usable.width().min(usable.height()).max(160.0);
        let outer_r = (min_dim * 0.34).clamp(132.0, 212.0);
        let inner_r = outer_r * 0.44;
        let hub_r = inner_r * 0.86;
        Self {
            center: usable.center(),
            outer_r,
            inner_r,
            hub_r,
        }
    }

    fn icon_size(self) -> f32 {
        (self.outer_r * 0.115).clamp(16.0, 22.0)
    }

    fn name_size(self) -> f32 {
        (self.outer_r * 0.068).clamp(11.0, 14.0)
    }

    /// Hit-tests `pos` against the wheel: `Some(Some(place))` inside a wedge, `Some(None)` on
    /// the center cancel hub, or `None` outside the wheel ring.
    pub fn hit_test(self, pos: Pos2) -> Option<Option<Place>> {
        let delta = pos - self.center;
        let dist = delta.length();
        if dist <= self.hub_r {
            return Some(None);
        }
        if dist >= self.inner_r * 0.96 && dist <= self.outer_r * 1.12 {
            return Some(Some(place_from_vector(delta.x, delta.y)));
        }
        None
    }
}

/// Localized short label for one radial quick-wheel sector.
pub fn sector_label(sector: Sector, toggles: WheelToggles) -> &'static str {
    match sector {
        Sector::ControlCenter => tr(en("Control Center")),
        Sector::ControllerMouse => tr(en("Mouse")),
        Sector::VirtualKeyboard => tr(en("Keyboard")),
        Sector::StatsOverlay => tr(en("Overlay")),
        Sector::Screenshot => tr(en("Screenshot")),
        Sector::SaveClip => tr(en("Save clip")),
        Sector::MicMute => {
            if toggles.mic_muted {
                tr(en("Unmute mic"))
            } else {
                tr(en("Mute mic"))
            }
        }
        Sector::Disconnect if toggles.leaving == Leaving::QuitsGame => tr(en("Quit game")),
        Sector::Disconnect => tr(en("Leave")),
    }
}

/// Icon for one radial quick-wheel sector.
pub const fn sector_icon(sector: Sector) -> Icon {
    match sector {
        Sector::ControlCenter => Icon::Sliders,
        Sector::ControllerMouse => Icon::Mouse,
        Sector::VirtualKeyboard => Icon::Keyboard,
        Sector::StatsOverlay => Icon::Overlay,
        Sector::Screenshot => Icon::Image,
        Sector::SaveClip => Icon::Download,
        Sector::MicMute => Icon::Microphone,
        Sector::Disconnect => Icon::Leave,
    }
}

/// Whether `sector` represents an active toggle state right now.
pub const fn sector_active(sector: Sector, toggles: WheelToggles) -> bool {
    match sector {
        Sector::ControllerMouse => toggles.controller_mouse_active,
        Sector::VirtualKeyboard => toggles.virtual_keyboard_visible,
        Sector::StatsOverlay => toggles.stats_overlay_visible,
        Sector::MicMute => toggles.mic_available && toggles.mic_muted,
        _ => false,
    }
}

/// Whether `sector` is currently available on this stream (e.g. `SaveClip` requires Stream DVR).
pub const fn sector_available(sector: Sector, toggles: WheelToggles) -> bool {
    match sector {
        Sector::ControllerMouse => toggles.controller_mouse_available,
        Sector::Screenshot => toggles.screenshot_available,
        Sector::MicMute => toggles.mic_available,
        Sector::SaveClip => toggles.dvr_available,
        _ => true,
    }
}

/// Dynamic button name for the Start button from the active controller style.
pub fn start_button_label(input: InputSource, pad_style: Option<Style>) -> &'static str {
    hold_button_label(
        input,
        pad_style,
        nightjar_policy::radial_wheel::HoldButton::Start,
    )
}

/// Dynamic button name for the active radial wheel hold button (`Start` or `Guide`).
pub fn hold_button_label(
    input: InputSource,
    pad_style: Option<Style>,
    hold_button: nightjar_policy::radial_wheel::HoldButton,
) -> &'static str {
    let style = match input {
        InputSource::Pad(style) => style.0,
        _ => pad_style.unwrap_or(Style::Xbox),
    };
    match hold_button {
        nightjar_policy::radial_wheel::HoldButton::Start => style.start(),
        nightjar_policy::radial_wheel::HoldButton::Guide => style.guide(),
    }
}

/// Dynamic cancel/back glyph for the active input device; returns `None` for mouse/touch so no
/// controller or keyboard hint is shown when using a pointer or finger.
pub fn cancel_glyph_label(
    input: InputSource,
    pad_style: Option<Style>,
    swap_face_buttons: bool,
) -> Option<String> {
    let source = match input {
        InputSource::None => match pad_style {
            Some(style) => Source::Pad(style),
            None => Source::Mouse,
        },
        other => other.shared(),
    };
    let glyph = input_glyphs::glyph(source, Hint::Back, swap_face_buttons)?;
    Some(match glyph {
        Glyph::Button(text) | Glyph::Key(text) => text.to_owned(),
        Glyph::Enter => tr("Enter").to_owned(),
        Glyph::Escape => crate::shortcuts::Key::Escape.cap().into_owned(),
        Glyph::RemoteOk => tr("OK").to_owned(),
        Glyph::RemoteHoldOk => format!("{} {}", tr("Hold"), tr("OK")),
        Glyph::RemoteBack => tr("Back").to_owned(),
    })
}

/// Appends one smooth annular sector wedge into a shared [`Mesh`] using precomputed unit vectors.
fn push_annular_wedge(
    mesh: &mut Mesh,
    center: Pos2,
    inner_r: f32,
    outer_r: f32,
    dirs: &[Vec2; WEDGE_ARC_STEPS + 1],
    fill: Color32,
) {
    let base = mesh.vertices.len() as u32;
    for &dir in dirs {
        mesh.vertices.push(Vertex {
            pos: center + dir * outer_r,
            uv: WHITE_UV,
            color: fill,
        });
        mesh.vertices.push(Vertex {
            pos: center + dir * inner_r,
            uv: WHITE_UV,
            color: fill,
        });
    }
    for i in 0..WEDGE_ARC_STEPS as u32 {
        let o0 = base + i * 2;
        let i0 = o0 + 1;
        let o1 = o0 + 2;
        let i1 = o0 + 3;
        mesh.indices.extend_from_slice(&[o0, i0, o1, o1, i0, i1]);
    }
}

/// Builds a closed polyline outline for one annular sector wedge from precomputed unit vectors.
fn annular_wedge_outline(
    center: Pos2,
    inner_r: f32,
    outer_r: f32,
    dirs: &[Vec2; WEDGE_ARC_STEPS + 1],
    stroke: Stroke,
) -> Shape {
    let mut pts = Vec::with_capacity((WEDGE_ARC_STEPS + 1) * 2 + 1);
    for &dir in dirs {
        pts.push(center + dir * outer_r);
    }
    for &dir in dirs.iter().rev() {
        pts.push(center + dir * inner_r);
    }
    if let Some(&first) = pts.first() {
        pts.push(first);
    }
    Shape::line(pts, stroke)
}

/// Builds an open circular arc polyline from `start_rad` across `sweep_rad` using rotation
/// recurrence (2 `sin_cos` calls total instead of `steps + 1`).
fn arc_polyline(
    center: Pos2,
    radius: f32,
    start_rad: f32,
    sweep_rad: f32,
    steps: usize,
    stroke: Stroke,
) -> Shape {
    let steps = steps.max(4);
    let mut pts = Vec::with_capacity(steps + 1);
    let (s0, c0) = start_rad.sin_cos();
    let (sd, cd) = (sweep_rad / steps as f32).sin_cos();
    let mut rx = c0 * radius;
    let mut ry = s0 * radius;
    pts.push(pos2(center.x + rx, center.y + ry));
    for _ in 0..steps {
        let nx = rx * cd - ry * sd;
        let ny = rx * sd + ry * cd;
        rx = nx;
        ry = ny;
        pts.push(pos2(center.x + rx, center.y + ry));
    }
    Shape::line(pts, stroke)
}

/// From where to where a line of text between `top` and `bottom`, both under the wheel's middle, stays in
/// a place: inside the rim, beside the hub and clear of the neighbours.
fn room(geom: Geometry, place: &SectorUnitGeom, top: f32, bottom: f32) -> (f32, f32) {
    let (mut left, mut right) = (f32::NEG_INFINITY, f32::INFINITY);
    for y in [top, bottom] {
        let rim = (geom.outer_r.powi(2) - y * y).max(0.0).sqrt();
        (left, right) = (left.max(-rim), right.min(rim));
        // The place's two sides, straight from the middle: which way of each lies its own middle?
        for side in [place.arc[0], place.arc[WEDGE_ARC_STEPS]] {
            let at = side.x * y / side.y;
            if place.mid.x > side.x * place.mid.y / side.y {
                left = left.max(at);
            } else {
                right = right.min(at);
            }
        }
    }
    // The hub's edge is the furthest out where the line passes its middle the closest.
    let nearest = if top <= 0.0 && bottom >= 0.0 {
        0.0
    } else {
        top.abs().min(bottom.abs())
    };
    let hub = (geom.inner_r.powi(2) - nearest * nearest).max(0.0).sqrt();
    if place.mid.x.abs() > 0.1 && hub > 0.0 {
        if place.mid.x > 0.0 {
            left = left.max(hub);
        } else {
            right = right.min(-hub);
        }
    }
    (left + NAME_AIR, right - NAME_AIR)
}

/// A place's name with the icon over it, laid out inside the place.
struct Name {
    /// Its lines are centered on their own zero.
    galley: std::sync::Arc<egui::Galley>,
    /// The middle of the icon and the name, and the top of the icon.
    x: f32,
    top: f32,
}

/// `words` as large and in as few lines as leaves every word whole. A name of the player's own can be too
/// long for that and ends in an ellipsis.
fn name_in(
    ui: &Ui,
    geom: Geometry,
    place: &SectorUnitGeom,
    words: &str,
    chosen: bool,
    ink: Color32,
) -> Name {
    let (icon, size) = (geom.icon_size(), geom.name_size());
    let ways = NAME_SIZES
        .into_iter()
        .flat_map(|size| (1..=NAME_ROWS).flat_map(move |rows| STANDS.map(|out| (size, rows, out))));
    let mut last = None;
    for (scale, rows, out) in ways {
        // Measured in bold, so that a name keeps its lines when its place is chosen.
        let bold = semibold(size * scale);
        let anchor = place.mid * ((geom.inner_r + geom.outer_r) * out);
        let row = ui.painter().layout_no_wrap("X".into(), bold.clone(), ink);
        let tall = row.size().y * rows as f32;
        let top = anchor.y - (icon + ICON_GAP + tall) / 2.0;
        let from = top + icon + ICON_GAP;
        let (left, right) = room(geom, place, from, from + tall);
        let width = right - left;
        let lay = |font: &egui::FontId, width: f32| {
            let width = width.max(1.0);
            let mut job = egui::text::LayoutJob::simple(words.to_owned(), font.clone(), ink, width);
            job.halign = egui::Align::Center;
            job.wrap.max_rows = rows;
            ui.painter().layout_job(job)
        };
        let whole = lay(&bold, width);
        let reads = !whole.elided && longest_word(ui, words, &bold) <= width;
        let kept = (scale, rows, out) == (NAME_SIZES[0], 2, STANDS[0]);
        if !reads && !kept {
            continue;
        }
        // Japanese breaks almost anywhere: wrap a little earlier where that reads better.
        let mut wrap = width;
        while reads && breaks_badly(&lay(&bold, wrap)) {
            let less = lay(&bold, wrap - size * scale * 0.5);
            if less.elided || less.rows.len() > whole.rows.len() {
                break;
            }
            wrap -= size * scale * 0.5;
        }
        let font = if chosen { bold } else { regular(size * scale) };
        let galley = lay(&font, wrap.max(longest_word(ui, words, &font).min(width)));
        let half = galley.size().x / 2.0;
        let x = anchor.x.clamp(left + half, (right - half).max(left + half));
        // The icon needs its room as well.
        let (left, right) = room(geom, place, top, top + icon);
        let fits = reads && left <= x - icon / 2.0 && x + icon / 2.0 <= right;
        if !fits && !kept {
            continue;
        }
        let name = Name {
            x: geom.center.x + x,
            top: geom.center.y + top,
            galley,
        };
        if fits {
            return name;
        }
        last = Some(name);
    }
    last.expect("one of the ways is kept")
}

/// Whether a character or two stand alone in the last line, or a line begins with a small kana or the
/// long mark, which belong to the character before them.
fn breaks_badly(galley: &egui::Galley) -> bool {
    let width = |row: &egui::epaint::text::PlacedRow| row.rect().width();
    let widest = galley.rows.iter().map(width).fold(0.0, f32::max);
    let mut below = galley.rows.iter().skip(1);
    let torn = below.any(|row| {
        let first = row.glyphs.first();
        first.is_some_and(|glyph| "ぁぃぅぇぉっゃゅょァィゥェォッャュョー".contains(glyph.chr))
    });
    let last = galley.rows.last().filter(|_| galley.rows.len() > 1);
    torn || last.is_some_and(|row| width(row) * 3.0 < widest)
}

/// Paints the 8 places of the wheel, clockwise from the top, with `selected` highlighted.
fn paint_places(
    ui: &Ui,
    geom: Geometry,
    pal: &Palette,
    places: &[Shown<'_>; SECTOR_COUNT],
    selected: Option<Place>,
) {
    let painter = ui.painter();
    // Paint all 8 annular sectors clockwise from North (-90 deg) with a single batched fill mesh.
    let unit_geom = &*WHEEL_UNIT_GEOM;
    let icon_size = geom.icon_size();

    let mut wedges_mesh = Mesh::default();
    wedges_mesh
        .vertices
        .reserve(SECTOR_COUNT * (WEDGE_ARC_STEPS + 1) * 2);
    wedges_mesh
        .indices
        .reserve(SECTOR_COUNT * WEDGE_ARC_STEPS * 6);
    for (idx, place) in Place::ALL.into_iter().enumerate() {
        let shown = &places[idx];
        let is_selected = selected == Some(place);
        let is_danger = shown.leaving.is_some();
        let is_available = shown.available;
        let fill = if !is_available {
            if is_selected {
                pal.wedge_selected_unavailable_fill
            } else {
                pal.wedge_unavailable_fill
            }
        } else if is_selected {
            if is_danger {
                pal.wedge_danger_fill
            } else {
                pal.wedge_selected_fill
            }
        } else {
            pal.wedge_fill
        };
        push_annular_wedge(
            &mut wedges_mesh,
            geom.center,
            geom.inner_r,
            geom.outer_r,
            &unit_geom[idx].arc,
            fill,
        );
    }
    painter.add(Shape::mesh(wedges_mesh));

    for (idx, place) in Place::ALL.into_iter().enumerate() {
        let shown = &places[idx];
        let ug = &unit_geom[idx];
        let is_selected = selected == Some(place);
        let is_danger = shown.leaving.is_some();
        let is_available = shown.available;
        let rim_color = if is_available {
            pal.wedge_rim
        } else {
            pal.wedge_unavailable_rim
        };

        painter.add(annular_wedge_outline(
            geom.center,
            geom.inner_r,
            geom.outer_r,
            &ug.arc,
            Stroke::new(pal.wedge_rim_width, rim_color),
        ));

        let Some(icon) = shown.icon else {
            continue;
        };
        let ink = if !is_available {
            pal.unavailable_ink
        } else if is_selected {
            if is_danger {
                pal.danger_ink
            } else {
                pal.selected_ink
            }
        } else {
            pal.label_ink
        };
        let icon_ink = if !is_available {
            pal.unavailable_ink
        } else if is_selected {
            ink
        } else {
            pal.icon_ink
        };
        // Icon and name stand one over the other inside the wedge.
        let name = name_in(ui, geom, ug, shown.label, is_selected, ink);
        let icon_rect = Rect::from_center_size(
            pos2(name.x, name.top + icon_size * 0.5),
            vec2(icon_size, icon_size),
        );
        glyphs::icon(painter, icon_rect, icon, icon_ink);
        painter.galley(
            pos2(name.x, icon_rect.bottom() + ICON_GAP),
            name.galley,
            ink,
        );

        // Subtle active dot when a toggle sector (Mouse, Keyboard, Stats, Mic muted) is active.
        if shown.active {
            let dot_color = if is_selected { ink } else { pal.active_dot };
            painter.circle_filled(
                pos2(icon_rect.right() + 4.0, icon_rect.top() + 3.0),
                3.0,
                dot_color,
            );
        }
    }
}

/// The wheel in the settings: `places` with a control of its own on each, so a controller, a
/// remote, a finger and a screen reader all reach them. `chosen` is the place being edited and
/// `names` says where each one is. Returns each place's response.
pub fn editor(
    ui: &mut Ui,
    places: &[Shown<'_>; SECTOR_COUNT],
    names: &[&str; SECTOR_COUNT],
    chosen: Place,
) -> [egui::Response; SECTOR_COUNT] {
    let side = ui.available_width().min(EDITOR_SIZE);
    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let outer_r = side * 0.5 - EDITOR_MARGIN;
    let inner_r = outer_r * 0.44;
    let geom = Geometry {
        center: rect.center(),
        outer_r,
        inner_r,
        hub_r: inner_r * 0.86,
    };
    let mid_r = (inner_r + outer_r) * 0.53;
    let responses = Place::ALL.map(|place| {
        let index = place.index();
        let hit = Rect::from_center_size(
            geom.center + WHEEL_UNIT_GEOM[index].mid * mid_r,
            Vec2::splat(outer_r * 0.46),
        );
        let response = ui.interact(hit, Id::unique(("wheel-place", index)), Sense::click());
        let spoken = format!("{}, {}", names[index], places[index].label);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &spoken));
        response
    });
    let pal = palette(high_contrast());
    let focused = Place::ALL
        .into_iter()
        .find(|place| responses[place.index()].has_focus());
    // Night behind it as over a stream, on a light page too.
    let night = geom.outer_r + EDITOR_MARGIN / 2.0;
    ui.painter()
        .circle_filled(geom.center, night, ob::NIGHT_CANVAS);
    paint_places(ui, geom, &pal, places, Some(focused.unwrap_or(chosen)));
    let painter = ui.painter();
    painter.circle_filled(geom.center, geom.hub_r, pal.hub_fill);
    painter.circle_stroke(
        geom.center,
        geom.hub_r,
        Stroke::new(pal.hub_rim_width, pal.hub_rim_selected),
    );
    if let Some(place) = focused {
        painter.add(annular_wedge_outline(
            geom.center,
            geom.inner_r,
            geom.outer_r,
            &WHEEL_UNIT_GEOM[place.index()].arc,
            Stroke::new(EDITOR_FOCUS, pal.selected_ink),
        ));
    }
    let shown = focused.unwrap_or(chosen).index();
    let title = lines(
        ui,
        names[shown],
        semibold((geom.hub_r * 0.23).clamp(13.0, 17.0)),
        pal.hub_title_ink,
        geom.hub_r * 1.62,
        2,
    );
    painter.galley(geom.center - title.size() * 0.5, title, pal.hub_title_ink);
    responses
}

/// Draws the Hold-Start 8-sector Radial Quick Wheel (or its 2-second Disconnect countdown ring)
/// over the live stream with zero blur and returns any pointer/touch interaction.
pub fn draw(ctx: &Context, view: &View<'_>) -> Action {
    if !view.state.is_overlay_visible() {
        return Action::None;
    }
    let screen = ctx.content_rect();
    let usable = safe_area::safe_area(ctx).inset_rect(screen);
    let geom = Geometry::fit(usable);
    let pal = palette(high_contrast());
    let countdown = view.state.phase() == Phase::DisconnectCountdown;
    let selected = view.state.selected_place();
    let chosen = selected.map(|place| view.places[place.index()]);
    let mut action = Action::None;

    egui::Area::new(Id::unique("radial-quick-wheel"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.set_clip_rect(screen);
            let resp = ui.interact(screen, Id::unique("radial-quick-wheel-hit"), Sense::click());
            let hover_mem_id = Id::unique("radial-quick-wheel-last-hover-pos");
            let last_hover_pos = ui.ctx().data(|d| d.get_temp::<Pos2>(hover_mem_id));
            let pointer_moved = ui.ctx().input(|i| {
                i.pointer.delta() != egui::Vec2::ZERO
                    || i.events
                        .iter()
                        .any(|ev| matches!(ev, egui::Event::PointerMoved(_)))
            });
            if !countdown && let Some(pointer_pos) = resp.hover_pos() {
                if pointer_moved && last_hover_pos != Some(pointer_pos) {
                    if let Some(hit) = geom.hit_test(pointer_pos)
                        && hit != selected
                    {
                        action = Action::Hover(hit);
                    }
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(hover_mem_id, pointer_pos));
                } else if last_hover_pos.is_none() {
                    // Record the stationary cursor position on open so it never steals stick/D-pad selection.
                    ui.ctx()
                        .data_mut(|d| d.insert_temp(hover_mem_id, pointer_pos));
                }
            }
            if resp.clicked() {
                if countdown {
                    action = Action::Cancel;
                } else if let Some(pos) = resp.interact_pointer_pos() {
                    action = match geom.hit_test(pos) {
                        Some(Some(place)) => Action::Select(place),
                        Some(None) | None => Action::Cancel,
                    };
                } else {
                    action = Action::Cancel;
                }
            }

            let painter = ui.painter();
            painter.rect_filled(screen, 0, pal.scrim);

            paint_places(ui, geom, &pal, &view.places, selected);

            // Center hub (cancel target or 2-second Disconnect countdown ring).
            painter.circle_filled(geom.center, geom.hub_r, pal.hub_fill);
            let hub_text_w = (geom.hub_r * 1.62).max(60.0);
            let title_size = (geom.hub_r * 0.23).clamp(13.0, 17.0);
            let sub_size = (geom.hub_r * 0.165).clamp(10.5, 13.0);

            if countdown {
                let remaining_ms = view.state.disconnect_remaining_ms(view.now_ms);
                let progress = view.state.disconnect_progress(view.now_ms);
                let ring_r = geom.hub_r - pal.countdown_width * 0.5;
                painter.circle_stroke(
                    geom.center,
                    ring_r,
                    Stroke::new(pal.countdown_width, pal.countdown_track),
                );
                let remaining_sweep = TAU * (1.0 - progress).clamp(0.0, 1.0);
                if remaining_sweep > 0.02 {
                    painter.add(arc_polyline(
                        geom.center,
                        ring_r,
                        -FRAC_PI_2,
                        remaining_sweep,
                        48,
                        Stroke::new(pal.countdown_width, pal.countdown_arc),
                    ));
                }

                let secs = format!("{:.1}s", remaining_ms as f32 / 1000.0);
                let secs_g = line(
                    ui,
                    &secs,
                    bold((title_size * 1.35).clamp(18.0, 24.0)),
                    pal.hub_title_ink,
                    hub_text_w,
                );
                let heading_g = line(
                    ui,
                    chosen
                        .and_then(|shown| shown.leaving)
                        .unwrap_or_else(|| tr(en("Leave"))),
                    semibold(sub_size),
                    pal.hub_title_ink,
                    hub_text_w,
                );
                let cancel_text =
                    match cancel_glyph_label(view.input, view.pad_style, view.swap_face_buttons) {
                        Some(glyph) => trf(en("Press {} to cancel"), &[&glyph]),
                        None => tr(en("Click to cancel")).to_owned(),
                    };
                let cancel_g = line(
                    ui,
                    &cancel_text,
                    regular(sub_size),
                    pal.hub_sub_ink,
                    hub_text_w,
                );

                let secs_sz = secs_g.size();
                let heading_sz = heading_g.size();
                let cancel_sz = cancel_g.size();
                let total_h = secs_sz.y + 2.0 + heading_sz.y + 4.0 + cancel_sz.y;
                let mut y = geom.center.y - total_h * 0.5;
                painter.galley(
                    pos2(geom.center.x - secs_sz.x * 0.5, y),
                    secs_g,
                    pal.hub_title_ink,
                );
                y += secs_sz.y + 2.0;
                painter.galley(
                    pos2(geom.center.x - heading_sz.x * 0.5, y),
                    heading_g,
                    pal.hub_title_ink,
                );
                y += heading_sz.y + 4.0;
                painter.galley(
                    pos2(geom.center.x - cancel_sz.x * 0.5, y),
                    cancel_g,
                    pal.hub_sub_ink,
                );
            } else {
                let rim_color = if selected.is_none() {
                    pal.hub_rim_neutral
                } else {
                    pal.hub_rim_selected
                };
                painter.circle_stroke(
                    geom.center,
                    geom.hub_r,
                    Stroke::new(pal.hub_rim_width, rim_color),
                );
                let title_text = chosen.map_or_else(|| tr("Cancel"), |shown| shown.label);
                let sub_text = match chosen {
                    Some(shown) if shown.icon.is_none() => String::new(),
                    Some(shown) if !shown.available => tr("Unavailable").to_owned(),
                    Some(_) => {
                        let button =
                            hold_button_label(view.input, view.pad_style, view.hold_button);
                        trf(en("Release {}"), &[&button])
                    }
                    None => tr(en("Stick or D-pad")).to_owned(),
                };
                let title_g = line(
                    ui,
                    title_text,
                    bold(title_size),
                    pal.hub_title_ink,
                    hub_text_w,
                );
                let sub_g = line(
                    ui,
                    &sub_text,
                    regular(sub_size),
                    pal.hub_sub_ink,
                    hub_text_w,
                );
                let title_sz = title_g.size();
                let sub_sz = sub_g.size();
                let total_h = title_sz.y + 4.0 + sub_sz.y;
                let top_y = geom.center.y - total_h * 0.5;
                painter.galley(
                    pos2(geom.center.x - title_sz.x * 0.5, top_y),
                    title_g,
                    pal.hub_title_ink,
                );
                painter.galley(
                    pos2(geom.center.x - sub_sz.x * 0.5, top_y + title_sz.y + 4.0),
                    sub_g,
                    pal.hub_sub_ink,
                );
            }

            // Accessible widget description for screen readers (formatted lazily only when queried).
            let state_copy = view.state;
            let now_ms = view.now_ms;
            resp.widget_info(move || {
                let a11y_label = if countdown {
                    let secs = format!(
                        "{:.1}s",
                        state_copy
                            .disconnect_remaining_ms(now_ms)
                            .min(DISCONNECT_COUNTDOWN_MS) as f32
                            / 1000.0
                    );
                    let leaving = chosen.and_then(|shown| shown.leaving);
                    let leaving = leaving.unwrap_or_else(|| tr(en("Leave")));
                    format!("{leaving}, {secs}")
                } else if let Some(shown) = chosen {
                    shown.label.to_owned()
                } else {
                    tr("Cancel").to_owned()
                };
                egui::WidgetInfo::labeled(egui::Role::Dialog, true, a11y_label)
            });
            ui.scope_builder(UiBuilder::new().max_rect(screen), |_| {});
        });

    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glyphs::Style as UiStyle;

    /// The wheel of someone who never changed it.
    fn usual(toggles: WheelToggles) -> [Shown<'static>; SECTOR_COUNT] {
        Sector::ALL.map(|sector| shown(Seat::Action(sector), toggles, |_| true))
    }

    fn rel_luminance(c: Color32) -> f64 {
        let to_lin = |u: u8| {
            let s = f64::from(u) / 255.0;
            if s <= 0.03928 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        let [r, g, b, _] = c.to_srgba_unmultiplied();
        0.2126 * to_lin(r) + 0.7152 * to_lin(g) + 0.0722 * to_lin(b)
    }

    fn contrast(fg: Color32, bg: Color32) -> f64 {
        let (l1, l2) = (rel_luminance(fg), rel_luminance(bg));
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn wcag_contrast_meets_night_4_5_and_high_contrast_7_0() {
        let night = palette(false);
        // Composite wedge over worst-case white background to verify readability over bright game frames.
        let composite_on = |fg: Color32, bg: Color32| {
            let [fr, fg_, fb, fa] = fg.to_srgba_unmultiplied();
            let [br, bg_, bb, _] = bg.to_srgba_unmultiplied();
            let a = f32::from(fa) / 255.0;
            let mix = |f: u8, b: u8| (f32::from(f) * a + f32::from(b) * (1.0 - a)).round() as u8;
            Color32::from_rgb(mix(fr, br), mix(fg_, bg_), mix(fb, bb))
        };
        let night_wedge_on_white = composite_on(night.wedge_fill, Color32::WHITE);
        assert!(
            contrast(night.label_ink, night_wedge_on_white) >= 4.5,
            "Night wedge label contrast over white must be >= 4.5"
        );
        assert!(
            contrast(
                night.selected_ink,
                composite_on(night.wedge_selected_fill, Color32::BLACK)
            ) >= 4.5,
            "Night selected wedge label contrast must be >= 4.5"
        );
        assert!(
            contrast(
                night.danger_ink,
                composite_on(night.wedge_danger_fill, Color32::BLACK)
            ) >= 4.5,
            "Night danger wedge label contrast must be >= 4.5"
        );
        assert!(
            contrast(
                night.hub_title_ink,
                composite_on(night.hub_fill, Color32::WHITE)
            ) >= 4.5,
            "Night hub title contrast over white must be >= 4.5"
        );

        let hc = palette(true);
        assert!(
            contrast(hc.label_ink, hc.wedge_fill) >= 7.0,
            "HC wedge label contrast must be >= 7.0"
        );
        assert!(
            contrast(hc.selected_ink, hc.wedge_selected_fill) >= 7.0,
            "HC selected wedge contrast must be >= 7.0"
        );
        assert!(
            contrast(hc.danger_ink, hc.wedge_danger_fill) >= 7.0,
            "HC danger wedge contrast must be >= 7.0"
        );
        assert!(
            contrast(hc.hub_title_ink, hc.hub_fill) >= 7.0,
            "HC hub title contrast must be >= 7.0"
        );
        assert!(
            contrast(hc.hub_sub_ink, hc.hub_fill) >= 7.0,
            "HC hub subtitle contrast must be >= 7.0"
        );
    }

    #[test]
    fn zero_blur_hud_tokens_remain_blur_free() {
        assert_eq!(tokens::SURFACE_HUD_BLUR, 0.0);
        assert_eq!(tokens::SURFACE_HUD_SHADOW_BLUR, 0.0);
    }

    #[test]
    fn dynamic_input_glyphs_follow_device_and_hide_for_mouse() {
        assert_eq!(
            start_button_label(InputSource::Pad(UiStyle::Xbox), None),
            "Start"
        );
        assert_eq!(
            start_button_label(InputSource::Pad(UiStyle::PlayStation), None),
            "Options"
        );
        assert_eq!(
            start_button_label(InputSource::Pad(UiStyle::Nintendo), None),
            "+"
        );

        assert_eq!(
            cancel_glyph_label(InputSource::Pad(UiStyle::Xbox), None, false).as_deref(),
            Some("B")
        );
        assert_eq!(
            cancel_glyph_label(InputSource::Pad(UiStyle::PlayStation), None, false).as_deref(),
            Some("○")
        );
        assert_eq!(
            cancel_glyph_label(InputSource::Pad(UiStyle::Nintendo), None, false).as_deref(),
            Some("A")
        );
        assert_eq!(
            cancel_glyph_label(InputSource::Pad(UiStyle::Nintendo), None, true).as_deref(),
            Some("B")
        );
        assert_eq!(
            cancel_glyph_label(InputSource::Keyboard, None, false).as_deref(),
            Some("Esc")
        );
        // Mouse / touch with no owning controller gets NO button hint.
        assert_eq!(cancel_glyph_label(InputSource::None, None, false), None);
    }

    /// Over a stream the wheel is smaller or larger than in the settings, and a player's own name can be
    /// anything: no icon and no line leaves its place, and a name with room for its words has them all.
    #[test]
    fn a_name_and_its_icon_stay_in_their_place_at_every_size() {
        crate::theme::own_palette();
        let ctx = Context::default();
        crate::theme::apply(&ctx);
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 800.0))),
            ..Default::default()
        };
        let own = "Donaudampfschifffahrtsgesellschaftskapitän and everything else on this PC";
        let mut output = ctx.run_ui(raw, |ui| {
            for outer_r in [132.0, 150.0, 166.0, 184.0, 212.0] {
                let geom = Geometry {
                    center: pos2(400.0, 400.0),
                    outer_r,
                    inner_r: outer_r * 0.44,
                    hub_r: outer_r * 0.44 * 0.86,
                };
                for (index, place) in Place::ALL.into_iter().enumerate() {
                    for words in [
                        "Maus",
                        "Kontrollzentrum",
                        "Mikrofon stummschalten",
                        "マイクをミュート",
                        own,
                    ] {
                        for chosen in [false, true] {
                            let unit = &WHEEL_UNIT_GEOM[index];
                            let name = name_in(ui, geom, unit, words, chosen, Color32::WHITE);
                            let icon = geom.icon_size();
                            let icon_at = Rect::from_min_size(
                                pos2(name.x - icon / 2.0, name.top),
                                Vec2::splat(icon),
                            );
                            let origin = vec2(name.x, icon_at.bottom() + ICON_GAP);
                            for row in &name.galley.rows {
                                let middle = row.rect().center().x;
                                assert!(middle.abs() < 2.5, "{words}: under its icon");
                            }
                            let rows = name.galley.rows.iter().map(|r| r.rect().translate(origin));
                            for at in rows.chain([icon_at]) {
                                for corner in [
                                    at.left_top(),
                                    at.right_top(),
                                    at.left_bottom(),
                                    at.right_bottom(),
                                ] {
                                    let to = corner - geom.center;
                                    assert!(
                                        (geom.inner_r..=outer_r).contains(&to.length())
                                            && place_from_vector(to.x, to.y) == place,
                                        "{words} on {place:?} of {outer_r}: {at:?}"
                                    );
                                }
                            }
                            // As small as on a phone in the settings, and larger.
                            assert!(
                                words == own || outer_r < 166.0 || !name.galley.elided,
                                "{words} on {place:?} of {outer_r} is cut"
                            );
                            assert!(
                                outer_r < 166.0 || !breaks_badly(&name.galley),
                                "{words} on {place:?} of {outer_r} breaks badly"
                            );
                        }
                    }
                }
            }
        });
        output.textures_delta.clear();
    }

    #[test]
    fn hit_test_maps_all_8_sectors_and_center_hub() {
        let g = Geometry::fit(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0)));
        assert_eq!(g.hit_test(g.center), Some(None));
        let mid_r = (g.inner_r + g.outer_r) * 0.5;
        for place in Place::ALL {
            let rad = (-90.0 + place.angle_deg()).to_radians();
            let pt = g.center + vec2(rad.cos(), rad.sin()) * mid_r;
            assert_eq!(g.hit_test(pt), Some(Some(place)), "{place:?}");
        }
        assert_eq!(g.hit_test(pos2(4.0, 4.0)), None);
    }

    #[test]
    fn stationary_pointer_does_not_override_gamepad_selection_and_dvr_dims_save_clip() {
        crate::theme::own_palette();
        assert!(!sector_available(
            Sector::SaveClip,
            WheelToggles {
                dvr_available: false,
                ..WheelToggles::default()
            }
        ));
        assert!(sector_available(
            Sector::SaveClip,
            WheelToggles {
                dvr_available: true,
                ..WheelToggles::default()
            }
        ));

        let ctx = Context::default();
        crate::theme::apply(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
        let g = Geometry::fit(screen);
        let mid_r = (g.inner_r + g.outer_r) * 0.5;
        let south_rad = (-90.0 + Sector::Screenshot.place().angle_deg()).to_radians();
        let screenshot_pt = g.center + vec2(south_rad.cos(), south_rad.sin()) * mid_r;
        let east_rad = (-90.0 + Sector::VirtualKeyboard.place().angle_deg()).to_radians();
        let kb_pt = g.center + vec2(east_rad.cos(), east_rad.sin()) * mid_r;

        // Place pointer over Screenshot before the wheel opens.
        let mut init_out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerMoved(screenshot_pt)],
                ..Default::default()
            },
            |_| {},
        );
        init_out.textures_delta.clear();

        let mut state = RadialWheelState::new();
        state.on_start_down(true, 1, false, 0);
        state.poll(true, 500);
        state.set_selected_place(Some(Sector::SaveClip.place()));

        let view = View {
            state,
            now_ms: 500,
            places: usual(WheelToggles {
                dvr_available: false,
                ..WheelToggles::default()
            }),
            input: InputSource::Pad(UiStyle::Xbox),
            pad_style: Some(Style::Xbox),
            hold_button: nightjar_policy::radial_wheel::HoldButton::Start,
            swap_face_buttons: false,
        };

        // Stationary pointer frames (no PointerMoved): must NOT emit Action::Hover and once
        // the Area finishes its initial sizing pass must show "Unavailable" in the hub when
        // SaveClip is selected without DVR.
        fn collect_texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => {
                    for child in v {
                        collect_texts(child, out);
                    }
                }
                _ => {}
            }
        }
        let mut action = Action::None;
        let mut texts = Vec::new();
        for _ in 0..2 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                },
                |ui| {
                    action = draw(ui.ctx(), &view);
                },
            );
            out.textures_delta.clear();
            assert_eq!(
                action,
                Action::None,
                "stationary cursor over another sector must not override gamepad selection"
            );
            texts.clear();
            for clipped in &out.shapes {
                collect_texts(&clipped.shape, &mut texts);
            }
        }
        assert!(
            texts.iter().any(|t| t == "Unavailable"),
            "SaveClip selected without DVR must display Unavailable: {texts:?}"
        );

        // Actual pointer motion to VirtualKeyboard DOES update hover selection.
        let mut move_out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(screen),
                events: vec![egui::Event::PointerMoved(kb_pt)],
                ..Default::default()
            },
            |ui| {
                action = draw(ui.ctx(), &view);
            },
        );
        move_out.textures_delta.clear();
        assert_eq!(action, Action::Hover(Some(Sector::VirtualKeyboard.place())));
    }

    /// The usual eight look as before: the same words, icons and dots, on one line each.
    #[test]
    fn a_quit_on_leave_countdown_names_the_game_and_unavailable_actions_are_dimmed() {
        let toggles = WheelToggles {
            leaving: Leaving::QuitsGame,
            ..WheelToggles::default()
        };
        let exit = shown(Seat::Action(Sector::Disconnect), toggles, |_| true);
        assert_eq!(exit.label, tr("Quit game"));
        assert_eq!(exit.leaving, Some(exit.label));
        for sector in [
            Sector::ControllerMouse,
            Sector::Screenshot,
            Sector::SaveClip,
            Sector::MicMute,
        ] {
            assert!(!sector_available(sector, toggles));
        }
    }

    #[test]
    fn the_usual_places_show_the_wheels_own_actions() {
        crate::theme::own_palette();
        let toggles = WheelToggles {
            stats_overlay_visible: true,
            mic_available: true,
            mic_muted: true,
            ..WheelToggles::default()
        };
        for (sector, shown) in Sector::ALL.into_iter().zip(usual(toggles)) {
            assert_eq!(shown.label, sector_label(sector, toggles));
            assert_eq!(shown.icon, Some(sector_icon(sector)));
            assert_eq!(shown.active, sector_active(sector, toggles));
            assert_eq!(shown.available, sector_available(sector, toggles));
            assert_eq!(shown.leaving.is_some(), sector == Sector::Disconnect);
        }
    }

    #[test]
    fn tiles_and_chords_dim_when_the_stream_lacks_them() {
        use nightjar_policy::http::HostPlatform;
        use nightjar_policy::wheel_slots::{Slot, Wheel, tiles};
        crate::theme::own_palette();
        for tile in tiles() {
            let shown = |offered| shown(Seat::Tile(tile.id), WheelToggles::default(), |_| offered);
            assert!(shown(true).available && !shown(false).available);
            assert!(!shown(true).label.is_empty() && shown(true).icon.is_some());
            assert_eq!(shown(true).leaving.is_some(), tile.id == "quit_game");
        }
        let wheel = Wheel::windows();
        for (platform, there) in [(HostPlatform::Windows, true), (HostPlatform::Linux, false)] {
            let seat = wheel.seat(Place::ALL[3], &[], platform);
            let shown = shown(seat, WheelToggles::default(), |_| true);
            assert_eq!((shown.label, shown.available), ("Task Manager", there));
        }
        let mut wheel = Wheel::default();
        assert!(wheel.set(Place::ALL[1], Slot::Empty).is_ok());
        let seat = wheel.seat(Place::ALL[1], &[], HostPlatform::Windows);
        let empty = shown(seat, WheelToggles::default(), |_| true);
        assert!(empty.icon.is_none() && !empty.available);
    }

    /// Visual review screenshots of the 8-sector Desktop Radial Quick Wheel:
    /// `NIGHTJAR_SHOTS=/tmp/desktop-features-review cargo test -p nightjar-desktop-ui --lib radial_wheel_screenshots -- --ignored`.
    #[test]
    #[ignore = "writes screenshots to NIGHTJAR_SHOTS"]
    fn radial_wheel_screenshots() {
        let dir =
            std::path::PathBuf::from(std::env::var("NIGHTJAR_SHOTS").expect("NIGHTJAR_SHOTS"));
        std::fs::create_dir_all(&dir).expect("create screenshot dir");

        let cases = [
            (
                "radial-wheel-night-selected.png",
                false,
                false,
                UiStyle::Xbox,
            ),
            (
                "radial-wheel-night-countdown.png",
                false,
                true,
                UiStyle::PlayStation,
            ),
            (
                "radial-wheel-hc-selected.png",
                true,
                false,
                UiStyle::Nintendo,
            ),
            ("radial-wheel-hc-countdown.png", true, true, UiStyle::Xbox),
        ];

        for (file, hc, countdown, style) in cases {
            crate::theme::own_look(if hc {
                crate::theme::Look::HighContrast
            } else {
                crate::theme::Look::Night
            });
            let ctx = Context::default();
            crate::theme::apply(&ctx);
            crate::theme::set_over_video(&ctx, true);

            let mut wheel = RadialWheelState::new();
            wheel.on_start_down(true, 1, false, 0);
            wheel.on_hold_expired(1);
            if countdown {
                wheel.start_disconnect_countdown(Sector::Disconnect.place(), 1_000);
            } else {
                wheel.set_selected_place(Some(Sector::Screenshot.place()));
            }
            let view = View {
                state: wheel,
                now_ms: 1_650,
                places: usual(WheelToggles {
                    controller_mouse_active: false,
                    controller_mouse_available: true,
                    screenshot_available: true,
                    leaving: Leaving::Game,
                    virtual_keyboard_visible: false,
                    stats_overlay_visible: true,
                    dvr_available: true,
                    mic_available: true,
                    mic_muted: true,
                }),
                input: InputSource::Pad(style),
                pad_style: Some(style.0),
                hold_button: nightjar_policy::radial_wheel::HoldButton::Start,
                swap_face_buttons: false,
            };

            let size = vec2(1280.0, 720.0);
            const SCALE: f32 = 1.5;
            let still = crate::ui::demo::video_still(&ctx);
            let mut textures = egui::TexturesDelta::default();
            let mut shapes = Vec::new();
            for _ in 0..3 {
                let mut raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                    ..Default::default()
                };
                raw.viewports
                    .entry(egui::ViewportId::ROOT)
                    .or_default()
                    .native_pixels_per_point = Some(SCALE);
                let output = ctx.run_ui(raw, |ui| {
                    crate::ui::demo::paint_still(ui.ctx(), ui.painter(), &still);
                    let _ = draw(ui.ctx(), &view);
                });
                textures.append(output.textures_delta);
                shapes = output.shapes;
            }
            let primitives = ctx.tessellate(shapes, SCALE);
            let mut canvas = crate::shot::Canvas::new(1920, 1080);
            canvas.update_textures(&textures);
            textures.clear();
            canvas.paint(&primitives, SCALE);
            canvas.save(&dir.join(file));
        }
        crate::theme::own_palette();
    }

    #[test]
    fn hold_button_label_tracks_start_and_guide_across_brands() {
        use nightjar_policy::radial_wheel::HoldButton;
        assert_eq!(
            hold_button_label(InputSource::Pad(UiStyle::Xbox), None, HoldButton::Start),
            "Start"
        );
        assert_eq!(
            hold_button_label(
                InputSource::Pad(UiStyle::PlayStation),
                None,
                HoldButton::Start
            ),
            "Options"
        );
        assert_eq!(
            hold_button_label(InputSource::Pad(UiStyle::Nintendo), None, HoldButton::Start),
            "+"
        );
        assert_eq!(
            hold_button_label(InputSource::Pad(UiStyle::Xbox), None, HoldButton::Guide),
            "Guide"
        );
        assert_eq!(
            hold_button_label(
                InputSource::Pad(UiStyle::PlayStation),
                None,
                HoldButton::Guide
            ),
            "PS"
        );
        assert_eq!(
            hold_button_label(InputSource::Pad(UiStyle::Nintendo), None, HoldButton::Guide),
            "Home"
        );
    }
}
