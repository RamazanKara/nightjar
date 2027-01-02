//! A resolved launcher palette. Rendering only reads the current thread's prepared roles.

use super::*;
use nightjar_policy::plugin::{Colors, Face, Faces, Look as Recipe, Rgb, Shape};
use std::cell::Cell;

type Palette = [Color32; COUNT];

#[derive(Clone, Copy)]
pub(crate) struct Prepared {
    palette: Option<&'static Palette>,
    menu_palette: Option<&'static Palette>,
    ring: Option<Color32>,
    pub shape: Shape,
    pub faces: Faces,
    pub grow: f32,
    pub covers: nightjar_policy::plugin::Covers,
    pub over: bool,
    pub spacing: f32,
    pub row_height: f32,
    pub motion_rate: f32,
    sounds: nightjar_policy::plugin::Sounds,
    /// The artwork is the page: the bar has no fields, and what is pressed is white and grey.
    pub art_page: bool,
    menu: bool,
}

thread_local! {
    static ACTIVE: Cell<Option<Prepared>> = const { Cell::new(None) };
    static LAUNCHER: Cell<Option<Prepared>> = const { Cell::new(None) };
}

pub(crate) fn rgb(Rgb(value): Rgb) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

fn roles(c: Colors) -> Palette {
    let mut p = NORMAL;
    for (role, color) in [
        (NIGHT, c.canvas),
        (SURFACE_LOWEST, c.canvas),
        (SURFACE_LOW, c.surface),
        (SURFACE, c.surface),
        (SURFACE_HIGH, c.control),
        (SURFACE_HIGHEST, c.selected),
        (SURFACE_BRIGHT, c.selected),
        (ON_SURFACE, c.text),
        (ON_SURFACE_VARIANT, c.quiet),
        (OUTLINE, c.faint),
        (OUTLINE_VARIANT, c.line),
        (MOON, c.accent),
        (ON_MOON, c.on_accent),
        (ACCENT_TEXT, c.accent_ink),
        (MOON_CONTAINER, c.accent_soft),
        (ON_MOON_CONTAINER, c.accent_ink),
        (ERROR, c.danger),
        (ERROR_CONTAINER, c.danger_soft),
        (ON_ERROR_CONTAINER, c.danger),
        (OK, c.ok),
        (WARN, c.accent_ink),
        (PAPER, c.text),
    ] {
        p[usize::from(role.0)] = rgb(color);
    }
    p
}

// Role::deref lends out immutable references. Intern once per distinct set of colours, never
// per frame, window or selection. Bound even an author's constantly rewritten preview file.
fn intern(palette: Palette) -> Option<&'static Palette> {
    static PALETTES: [OnceLock<Palette>; 1024] = [const { OnceLock::new() }; 1024];
    PALETTES
        .iter()
        .map(|slot| slot.get_or_init(|| palette))
        .find(|p| **p == palette)
}

/// Only accent roles come from the night swatch. Warning, error and status
/// colours and the dark surfaces remain Nightjar's, even over a daytime launcher.
fn video_roles(c: Colors) -> Palette {
    let mut p = NORMAL;
    for (role, colour) in [
        (MOON, c.accent),
        (ON_MOON, c.on_accent),
        (ACCENT_TEXT, c.accent_ink),
        (MOON_CONTAINER, c.accent_soft),
        (ON_MOON_CONTAINER, c.accent_ink),
    ] {
        p[usize::from(role.0)] = rgb(colour);
    }
    p
}

impl Prepared {
    /// The corner of a control. A round one is a pill up to twice this high; a taller field or card
    /// keeps the corner, so its words stay clear of it. Only a button is round at any height.
    pub(crate) fn control_corner(&self) -> f32 {
        const ROUND: u16 = 32;
        f32::from(self.shape.control.min(ROUND))
    }

    pub(crate) fn new(look: &Recipe, night: Option<Colors>) -> Self {
        Self {
            palette: look.colors.and_then(|c| intern(roles(c))),
            menu_palette: night.and_then(|c| intern(video_roles(c))),
            ring: look.colors.map(|c| rgb(c.ring)),
            shape: look.parts.shape,
            faces: look.parts.faces,
            grow: look.parts.focus.grow,
            covers: look.parts.home.covers,
            over: look.parts.home.names == nightjar_policy::plugin::Names::Over,
            spacing: look.spacing,
            row_height: f32::from(look.row_height),
            motion_rate: match look.parts.motion {
                nightjar_policy::plugin::Motion::Calm => 0.82,
                nightjar_policy::plugin::Motion::Quick => 1.3,
                _ => 1.,
            },
            sounds: look.parts.sounds,
            art_page: look.parts.art_is_page(),
            menu: false,
        }
    }
}

pub(crate) fn active() -> Option<Prepared> {
    ACTIVE.get()
}

pub(crate) fn palette() -> Option<&'static Palette> {
    active().and_then(|p| p.palette)
}

/// One switch for every launcher surface, including temporary returns to Nightjar's own
/// controls. theme::plugin_metrics follows it, including menu spacing.
pub(crate) fn set(value: Option<Prepared>) {
    ACTIVE.set(value);
    super::plugin_metrics::set(value.as_ref());
}

/// Restores the active plugin state even if the closure panics.
struct Restore {
    was: Option<Prepared>,
    metrics: bool,
}

impl Drop for Restore {
    fn drop(&mut self) {
        if self.metrics {
            set(self.was);
        } else {
            ACTIVE.set(self.was);
        }
    }
}

/// Runs `draw` with `value` active (including metrics), restoring the previous look on return or unwind.
pub(crate) fn with<R>(value: Option<Prepared>, draw: impl FnOnce() -> R) -> R {
    let _restore = Restore {
        was: active(),
        metrics: true,
    };
    set(value);
    draw()
}

/// A look's wide cards are for its rows: a grid that `draw`s here has whole covers with their names under them.
pub(crate) fn in_grid<R>(draw: impl FnOnce() -> R) -> R {
    use nightjar_policy::plugin::Covers;
    let Some(rows) = active().filter(|look| look.covers == Covers::Wide) else {
        return draw();
    };
    let _restore = Restore {
        was: Some(rows),
        metrics: false,
    };
    ACTIVE.set(Some(Prepared {
        covers: Covers::Poster,
        over: false,
        ..rows
    }));
    draw()
}

/// Dialogs, pairing and the first run: Nightjar's own look in the launcher's roles and sizes and in
/// egui's style, which new windows take from `ctx`.
pub(crate) fn original<R>(ctx: &egui::Context, draw: impl FnOnce() -> R) -> R {
    let Some(previous) = active() else {
        return draw();
    };
    set(None);
    let style = ctx.global_style();
    apply_style(ctx, look(), STILL.load(Ordering::Relaxed));
    ctx.global_style_mut(|own| own.animation_time = style.animation_time);
    let result = draw();
    ctx.set_global_style(style);
    set(Some(previous));
    result
}

/// [`original`] for what draws straight into the page, whose `ui` already has the look's style.
pub(crate) fn original_in<R>(ui: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui) -> R) -> R {
    if active().is_none() {
        return draw(ui);
    }
    let (ctx, style) = (ui.ctx().clone(), ui.style().clone());
    original(&ctx, || {
        ui.set_style(ctx.global_style());
        let result = draw(ui);
        ui.set_style(style);
        result
    })
}

pub(super) fn shade(token: Shade) -> Option<Color32> {
    let prepared = active()?;
    let p = prepared.palette?;
    let role = match token {
        shade::COLOR_CANVAS | shade::FOCUS_GAP_COLOR => NIGHT,
        shade::TINT_GROUP_FILL | shade::POPOVER_FILL | shade::COVER_PLACEHOLDER => SURFACE,
        shade::TINT_CONTROL_FILL | shade::TINT_TRACK_FILL => SURFACE_HIGH,
        shade::TINT_SELECTED_FILL | shade::TINT_SEG_ON_FILL | shade::POPOVER_SELECTED_FILL => {
            SURFACE_HIGHEST
        }
        shade::TINT_SEPARATOR | shade::POPOVER_SEPARATOR => OUTLINE_VARIANT,
        shade::FOCUS_RING_COLOR => return prepared.ring,
        shade::COLOR_OK => OK,
        shade::COLOR_OFFLINE => OUTLINE,
        _ => return None,
    };
    Some(p[usize::from(role.0)])
}

pub(super) fn family(weight: usize, original: FontFamily) -> FontFamily {
    let Some(p) = active() else { return original };
    let weight = if weight == 2 && (p.menu || p.faces.titles == Face::Pixel) {
        1
    } else {
        weight
    };
    let face = if weight == 2 {
        p.faces.titles
    } else {
        p.faces.text
    };
    if matches!(face, Face::Figtree | Face::System) {
        return original;
    }
    FontFamily::Name(["plugin-body", "plugin-semi", "plugin-title"][weight].into())
}

/// Added to the normal system-script fallback chain only on a change of face. Keep the
/// original families too, for dialogs, pairing and recovery in the same frame.
pub(super) fn add_fonts(fonts: &mut egui::FontDefinitions) {
    let Some(p) = active().or_else(|| LAUNCHER.get()) else {
        return;
    };
    for (i, own) in [
        FontFamily::Proportional,
        FontFamily::Name("semibold".into()),
        FontFamily::Name("bold".into()),
    ]
    .into_iter()
    .enumerate()
    {
        let face = if i == 2 { p.faces.titles } else { p.faces.text };
        let Some(bytes) = font(face, i) else { continue };
        let name = ["plugin-body", "plugin-semi", "plugin-title"][i];
        let mut chain = fonts.families[&own].clone();
        chain.insert(0, name.into());
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_static(bytes).into());
        fonts.families.insert(FontFamily::Name(name.into()), chain);
    }
}

fn font(face: Face, weight: usize) -> Option<&'static [u8]> {
    macro_rules! file {
        ($name:literal,$suffix:literal) => {
            include_bytes!(concat!(
                "../../../../app/src/main/res/font/plugin_",
                $name,
                "_",
                $suffix,
                ".ttf"
            )) as &[u8]
        };
    }
    macro_rules! styles {
        ($name:literal) => {
            [
                file!($name, "400"),
                file!($name, "600"),
                file!($name, "700"),
            ][weight]
        };
    }
    Some(match face {
        Face::Serif => styles!("serif"),
        Face::Rounded => styles!("rounded"),
        Face::Mono => styles!("mono"),
        Face::Pixel => file!("pixel", "600"),
        Face::Figtree | Face::System => return None,
    })
}

/// Only a change of video state moves the prepared launcher drawing resources. The
/// stats and video controls use their normal palette even with a custom launcher.
pub(super) fn video(enabled: bool) {
    if enabled {
        LAUNCHER.set(active());
        set(None);
    } else {
        set(LAUNCHER.take());
    }
}

pub(crate) struct Menu(Option<Prepared>);
impl Drop for Menu {
    fn drop(&mut self) {
        set(self.0);
    }
}

pub(crate) fn control_center() -> Menu {
    let before = active();
    if let Some(mut style) = LAUNCHER.get().or(before) {
        style.menu = true;
        style.palette = style.menu_palette;
        style.ring = style.palette.map(|p| p[usize::from(ACCENT_TEXT.0)]);
        style.spacing = 1.;
        style.motion_rate = 1.;
        style.grow = 1.;
        set(Some(style));
    }
    Menu(before)
}

pub(crate) fn ink(original: Color32, role: Role) -> Color32 {
    if let Some(style) = active()
        && style.palette.is_some()
        && (!style.menu
            || [
                MOON,
                ON_MOON,
                ACCENT_TEXT,
                MOON_CONTAINER,
                ON_MOON_CONTAINER,
            ]
            .iter()
            .any(|r| r.0 == role.0))
    {
        *role
    } else {
        original
    }
}
pub(crate) fn game_title(size: f32) -> egui::FontId {
    if active().is_some_and(|p| p.faces.titles == Face::Pixel) {
        egui::FontId::new(size, FontFamily::Name("plugin-title".into()))
    } else {
        super::bold(size)
    }
}

pub(crate) fn control(original: f32, height: f32) -> f32 {
    active().map_or(original, |p| p.control_corner().min(height * 0.5))
}

pub(crate) fn corner(original: f32) -> f32 {
    active().map_or(original, |p| f32::from(p.shape.surface))
}

/// Whether the look's page is the game's artwork (`stage: "foot"`).
pub(crate) fn art_page() -> bool {
    active().is_some_and(|p| p.art_page && !p.menu)
}

/// The launcher selects a clip before handing PCM to an audio callback.
pub fn sound_set() -> nightjar_policy::plugin::Sounds {
    active().map(|p| p.sounds).unwrap_or_default()
}
