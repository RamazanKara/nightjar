//! Nightjar 7.0 "Obsidian Ruby" look on the desktop: restrained Smoked Obsidian surfaces and
//! Rubylight Ruby accents (plus Alabaster Mineral day, OLED black, and high contrast; Android's
//! `AppTheme.Look`), Figtree type, and the brand mark drawn from its vector path.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

use egui::{Color32, FontFamily, FontId, Stroke, TextStyle};

use crate::ui::design_tokens as t;
#[cfg(test)]
use crate::strings::Lang;

pub mod obsidian_ruby;
use obsidian_ruby as ob;

/// A colour role. The palette behind it is the one of the [`Look`] in use (night, day, OLED black
/// or high contrast), so drawing code names a role and never a colour. It derefs to the current
/// `Color32` (`*MOON`) and converts into one where egui takes `impl Into<Color32>`.
#[derive(Clone, Copy, Debug)]
pub struct Role(u8);

impl std::ops::Deref for Role {
    type Target = Color32;
    fn deref(&self) -> &Color32 {
        &palette(look())[usize::from(self.0)]
    }
}

impl From<Role> for Color32 {
    fn from(role: Role) -> Self {
        *role
    }
}

macro_rules! roles {
    ($($name:ident: $normal:expr, $high:expr, $day:expr;)*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        enum Index { $($name),* }
        const COUNT: usize = [$(Index::$name),*].len();
        const NORMAL: [Color32; COUNT] = [$($normal),*];
        const HIGH: [Color32; COUNT] = [$($high),*];
        const DAY: [Color32; COUNT] = [$($day),*];
        // The whole Android and console role set; a role no page draws yet still has its
        // contrast checked by the tests.
        $(#[allow(dead_code)] pub const $name: Role = Role(Index::$name as u8);)*
    };
}


// Obsidian Ruby role set across Night, High Contrast, and Day; OLED is Night on true black.
// `MOON` is the Rubylight Ruby action/fill accent (Play CTA, active toggles, sliders, selected
// tabs); `ACCENT_TEXT` is the accessible text-on-surface ruby accent (>= 4.5:1 AA, >= 7:1 HC).
roles! {
    NIGHT: ob::NIGHT_CANVAS, ob::HC_CANVAS, ob::DAY_CANVAS;
    SURFACE_LOWEST: ob::NIGHT_SURFACE_LOWEST, ob::HC_SURFACE_LOWEST, ob::DAY_SURFACE_LOWEST;
    SURFACE_LOW: ob::NIGHT_SURFACE_LOW, ob::HC_SURFACE_LOW, ob::DAY_SURFACE_LOW;
    SURFACE: ob::NIGHT_SURFACE, ob::HC_SURFACE, ob::DAY_SURFACE;
    SURFACE_HIGH: ob::NIGHT_SURFACE_HIGH, ob::HC_SURFACE_HIGH, ob::DAY_SURFACE_HIGH;
    SURFACE_HIGHEST: ob::NIGHT_SURFACE_HIGHEST, ob::HC_SURFACE_HIGHEST, ob::DAY_SURFACE_HIGHEST;
    // One step past the highest: a hovered or pressed control that already sits on SURFACE_HIGHEST.
    // By day the ladder climbs toward grey, so a hover darkens a surface a little.
    SURFACE_BRIGHT: ob::NIGHT_SURFACE_BRIGHT, ob::HC_SURFACE_BRIGHT, ob::DAY_SURFACE_BRIGHT;
    ON_SURFACE: ob::NIGHT_ON_SURFACE, ob::HC_ON_SURFACE, ob::DAY_ON_SURFACE;
    ON_SURFACE_VARIANT: ob::NIGHT_ON_SURFACE_VARIANT, ob::HC_ON_SURFACE, ob::DAY_ON_SURFACE_VARIANT;
    // Text on hovered cards and buttons too (4.5:1 on SURFACE_HIGHEST).
    OUTLINE: ob::NIGHT_OUTLINE, ob::HC_ON_SURFACE, ob::DAY_OUTLINE;
    OUTLINE_VARIANT: ob::NIGHT_OUTLINE_VARIANT, ob::HC_RIM, ob::DAY_OUTLINE_VARIANT;
    MOON: ob::RUBY_FILL, ob::HC_RUBY_FILL, ob::DAY_RUBY_FILL;
    ON_MOON: ob::RUBY_ON_FILL, ob::HC_ON_SURFACE, ob::DAY_RUBY_ON_FILL;
    ACCENT_TEXT: ob::RUBY_TEXT, ob::HC_RUBY_TEXT, ob::DAY_RUBY_TEXT;
    MOON_CONTAINER: ob::RUBY_SOFT, ob::HC_RUBY_SOFT, ob::DAY_RUBY_SOFT;
    ON_MOON_CONTAINER: ob::RUBY_TEXT, ob::HC_ON_SURFACE, ob::DAY_RUBY_FILL_STRONG;
    ERROR: ob::NIGHT_ERROR, ob::HC_ERROR, ob::DAY_ERROR;
    // Outlined soft-danger fill and its text.
    ERROR_CONTAINER: ob::NIGHT_DANGER_SOFT, ob::HC_SURFACE_LOWEST, ob::DAY_DANGER_SOFT;
    ON_ERROR_CONTAINER: ob::NIGHT_ERROR, ob::HC_ERROR, ob::DAY_ERROR;
    // Status: up, ready, running; and something to look at.
    OK: ob::NIGHT_OK, ob::HC_OK, ob::DAY_OK;
    WARN: ob::NIGHT_WARN, ob::HC_WARN, ob::DAY_WARN;
    // Paper white of the wordmark; its ink by day.
    PAPER: ob::NIGHT_PAPER, ob::HC_ON_SURFACE, ob::DAY_PAPER;
}

/// OLED black: the night palette on black, as Android's `OledBlackTheme` makes every surface
/// black. The steps a hover and a press climb to stay grey enough to see.
const OLED: [Color32; COUNT] = {
    let mut p = NORMAL;
    p[Index::NIGHT as usize] = ob::OLED_CANVAS;
    p[Index::SURFACE_LOWEST as usize] = ob::OLED_CANVAS;
    p[Index::SURFACE_LOW as usize] = ob::OLED_CANVAS;
    p[Index::SURFACE as usize] = ob::OLED_CANVAS;
    p[Index::SURFACE_HIGH as usize] = ob::OLED_SURFACE_HIGH;
    p[Index::SURFACE_HIGHEST as usize] = ob::OLED_SURFACE_HIGHEST;
    p[Index::SURFACE_BRIGHT as usize] = ob::OLED_SURFACE_BRIGHT;
    p
};

/// What text over game art sits on (the console's --media-bg, Android's `tv_chip_scrim`), the same
/// in every palette: white on it over a white frame is still 9:1.
pub const SCRIM: Color32 = t::COLOR_SCRIM;

/// The design's 4-based spacing scale, in points.
#[allow(dead_code, reason = "the whole scale, so a new page picks a step instead of a literal")]
pub mod space {
    use crate::ui::design_tokens as t;
    pub const XS: f32 = t::SPACE_XS;
    pub const S: f32 = t::SPACE_S;
    pub const M: f32 = t::SPACE_M;
    pub const L: f32 = t::SPACE_L;
    pub const XL: f32 = t::SPACE_XL;
    pub const XXL: f32 = t::SPACE_XXL;
    pub const XXXL: f32 = t::SPACE_XXXL;
}

/// The design's type scale, in points.
pub mod text {
    use crate::ui::design_tokens as t;
    pub const LARGE_TITLE: f32 = t::TYPE_LARGE_TITLE_SIZE;
    pub const TITLE: f32 = t::TYPE_TITLE_SIZE;
    pub const SECTION: f32 = t::TYPE_SECTION_SIZE;
    pub const CARD_TITLE: f32 = t::TYPE_HEADLINE_SIZE;
    pub const BODY: f32 = t::TYPE_BODY_SIZE;
    pub const LABEL: f32 = t::TYPE_SUB_SIZE;
    pub const CAPTION: f32 = t::TYPE_CAPTION_SIZE;
}

/// The design's corners: small tags and tiles, then buttons, fields and menus, then groups, cards
/// and dialogs.
#[allow(dead_code, reason = "the whole scale, so a new page picks a step instead of a literal")]
pub mod radius {
    use crate::ui::design_tokens as t;
    pub const SMALL: u8 = t::RADIUS_TILE as u8;
    pub const CONTROL: u8 = t::RADIUS_CONTROL as u8;
    pub const PANEL: u8 = t::RADIUS_GROUP as u8;
}

/// Height of primary actions and list rows (the console's --control-height); dense inline controls
/// keep `interact_size.y`.
pub const CONTROL_HEIGHT: f32 = 44.0;

fn palette(look: Look) -> &'static [Color32; COUNT] {
    match look {
        Look::Night => &NORMAL,
        Look::Day => &DAY,
        Look::Oled => &OLED,
        Look::HighContrast => &HIGH,
    }
}

/// The look of the launcher's pages, Android's `AppTheme.Look`: the design's tokens come in these
/// sets. High contrast wins over the others.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Look {
    /// The night palette and stage: the look Nightjar always had.
    #[default]
    Night,
    /// Light glass on a light page, its stage lit faintly from the top.
    Day,
    /// The night look on black: black canvas, stage and surfaces.
    Oled,
    /// Black surfaces, white text, solid glass and thick focus rings.
    HighContrast,
}

impl Look {
    /// The look for the Theme setting: System follows the system's light or dark setting
    /// (`system_light`), Light stays the day look whatever the system says, as Android's
    /// `AppTheme.look`; high contrast wins over every theme.
    pub fn of(theme: crate::config::Theme, system_light: bool, high: bool) -> Self {
        use crate::config::Theme;
        match theme {
            _ if high => Self::HighContrast,
            Theme::System if system_light => Self::Day,
            Theme::System | Theme::Dark => Self::Night,
            Theme::Oled => Self::Oled,
            Theme::Light => Self::Day,
        }
    }

    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Day,
            2 => Self::Oled,
            3 => Self::HighContrast,
            _ => Self::Night,
        }
    }
}

static HIGH_CONTRAST: AtomicBool = AtomicBool::new(false);
/// The theme's look under high contrast: night, day or OLED black.
static BASE_LOOK: AtomicU8 = AtomicU8::new(Look::Night as u8);
/// The coming frames draw over a stream's video ([`set_over_video`]).
static OVER_VIDEO: AtomicBool = AtomicBool::new(false);
/// Whether reduced motion was asked for at the last [`set_look`], for the style a change of
/// [`set_over_video`] sets again.
static STILL: AtomicBool = AtomicBool::new(false);

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// A test's own palette, so a test looking at high contrast does not recolour the others.
    static TEST_HIGH: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
    /// The same for the theme's look.
    static TEST_BASE: std::cell::Cell<Option<Look>> = const { std::cell::Cell::new(None) };
    /// And for drawing over video.
    static TEST_OVER: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

pub fn high_contrast() -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(high) = TEST_HIGH.with(std::cell::Cell::get) {
        return high;
    }
    HIGH_CONTRAST.load(Ordering::Relaxed)
}

pub fn set_high_contrast(on: bool) {
    // A test with its own palette changes only that, never what the other tests see.
    #[cfg(any(test, feature = "test-support"))]
    if TEST_HIGH.with(|h| h.get().is_some()) {
        TEST_HIGH.with(|h| h.set(Some(on)));
        return;
    }
    HIGH_CONTRAST.store(on, Ordering::Relaxed);
}

/// The theme's look, high contrast aside.
fn base_look() -> Look {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(look) = TEST_BASE.with(std::cell::Cell::get) {
        return look;
    }
    Look::from_u8(BASE_LOOK.load(Ordering::Relaxed))
}

fn set_base_look(look: Look) {
    let look = if look == Look::HighContrast { Look::Night } else { look };
    #[cfg(any(test, feature = "test-support"))]
    if TEST_BASE.with(|b| b.get().is_some()) {
        TEST_BASE.with(|b| b.set(Some(look)));
        return;
    }
    BASE_LOOK.store(look as u8, Ordering::Relaxed);
}

/// The look drawing uses now. Over a stream's video the stream menu and overlay keep the night
/// look whatever the theme (Android's stream is always dark); high contrast stays high contrast.
pub fn look() -> Look {
    if high_contrast() {
        Look::HighContrast
    } else if over_video() {
        Look::Night
    } else {
        base_look()
    }
}

fn over_video() -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(over) = TEST_OVER.with(std::cell::Cell::get) {
        return over;
    }
    OVER_VIDEO.load(Ordering::Relaxed)
}

/// Sets whether frames draw over video; answers whether they did.
fn swap_over_video(over_video: bool) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if TEST_OVER.with(|o| o.get().is_some()) {
        return TEST_OVER.with(|o| o.replace(Some(over_video))).unwrap_or(false);
    }
    OVER_VIDEO.swap(over_video, Ordering::Relaxed)
}

/// Test only: gives this thread its own palette setting, night, not high contrast and not over
/// video at first.
#[cfg(any(test, feature = "test-support"))]
pub fn own_palette() {
    TEST_HIGH.with(|h| h.set(Some(false)));
    TEST_BASE.with(|b| b.set(Some(Look::Night)));
    TEST_OVER.with(|o| o.set(Some(false)));
}

/// Test only: this thread's palette (see [`own_palette`]) in `look`.
#[cfg(any(test, feature = "test-support"))]
pub fn own_look(look: Look) {
    own_palette();
    set_high_contrast(look == Look::HighContrast);
    set_base_look(look);
}

/// Whether the coming frames draw over a stream's video (`Gui::set_over_video`): they take the
/// night look, and the launcher's comes back with its frames. The style egui draws its own widgets
/// with is set again only when the colours change.
pub fn set_over_video(ctx: &egui::Context, over_video: bool) {
    let before = look();
    if swap_over_video(over_video) != over_video && look() != before {
        apply_style(ctx, look(), STILL.load(Ordering::Relaxed));
    }
}

/// A design token with its own value by day and on OLED black (`DAY_*` and `OLED_*` in
/// `tokens.json`): [`Shade::get`] gives the one of the look in use. High contrast, which draws its
/// own solid look where it differs, and frames over video get the night value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shade {
    night: Color32,
    day: Color32,
    oled: Color32,
}

impl Shade {
    /// A token whose OLED value is the night one.
    pub const fn new(night: Color32, day: Color32) -> Self {
        Self { night, day, oled: night }
    }

    /// A token with an OLED value of its own.
    pub const fn with_oled(night: Color32, day: Color32, oled: Color32) -> Self {
        Self { night, day, oled }
    }

    pub fn get(self) -> Color32 {
        self.of(look())
    }

    pub fn of(self, look: Look) -> Color32 {
        match look {
            Look::Day => self.day,
            Look::Oled => self.oled,
            Look::Night | Look::HighContrast => self.night,
        }
    }
}

impl From<Shade> for Color32 {
    fn from(shade: Shade) -> Self {
        shade.get()
    }
}

/// The design tokens that change with the look, in Obsidian Ruby across Night, Day, and OLED.
#[allow(dead_code, reason = "the whole set of tokens that change by day, so a page picks one up")]
pub mod shade {
    use super::obsidian_ruby as ob;
    use super::Shade;

    pub const COLOR_CANVAS: Shade = Shade::with_oled(ob::NIGHT_CANVAS, ob::DAY_CANVAS, ob::OLED_CANVAS);
    pub const COLOR_OK: Shade = Shade::new(ob::NIGHT_OK, ob::DAY_OK);
    pub const COLOR_OFFLINE: Shade = Shade::new(ob::NIGHT_OFFLINE, ob::DAY_OFFLINE);
    pub const COLOR_DANGER_FILL: Shade = Shade::new(ob::NIGHT_DANGER_SOFT, ob::DAY_DANGER_SOFT);
    pub const COLOR_DANGER_LINE: Shade = Shade::new(ob::NIGHT_DANGER_LINE, ob::DAY_DANGER_LINE);
    pub const COLOR_ON_DANGER_FILL: Shade = Shade::new(ob::NIGHT_ERROR, ob::DAY_ERROR);
    /// The rows' ground, Android's `surface_container_low`: black on OLED.
    pub const COLOR_SURFACE_LOW: Shade = Shade::with_oled(ob::NIGHT_SURFACE_LOW, ob::DAY_SURFACE_LOW, ob::OLED_CANVAS);
    pub const SKY_TOP: Shade = Shade::with_oled(ob::NIGHT_SKY_TOP, ob::DAY_SKY_TOP, ob::OLED_SKY_TOP);
    pub const SKY_MID: Shade = Shade::with_oled(ob::NIGHT_SKY_MID, ob::DAY_SKY_MID, ob::OLED_SKY_MID);
    pub const SKY_BOTTOM: Shade = Shade::with_oled(ob::NIGHT_SKY_BOTTOM, ob::DAY_SKY_BOTTOM, ob::OLED_SKY_BOTTOM);
    pub const SKY_GLOW: Shade = Shade::new(ob::NIGHT_SKY_GLOW, ob::DAY_SKY_GLOW);
    pub const SKY_RING: Shade = Shade::new(ob::NIGHT_SKY_RING, ob::DAY_SKY_RING);
    pub const FOCUS_RING_COLOR: Shade = Shade::new(ob::NIGHT_FOCUS_RING, ob::DAY_FOCUS_RING);
    pub const FOCUS_RING_COLOR_ON_MOON: Shade = Shade::new(ob::NIGHT_FOCUS_RING_ON_PLAY, ob::DAY_FOCUS_RING_ON_PLAY);
    pub const FOCUS_GAP_COLOR: Shade = Shade::new(ob::NIGHT_FOCUS_GAP, ob::DAY_FOCUS_GAP);
    pub const FOCUS_HALO_COLOR: Shade = Shade::new(ob::NIGHT_FOCUS_HALO, ob::DAY_FOCUS_HALO);
    pub const HOVER_FILL_LIFT: Shade = Shade::new(ob::NIGHT_HOVER_LIFT, ob::DAY_HOVER_LIFT);
    pub const PRESS_FILL_LIFT: Shade = Shade::new(ob::NIGHT_PRESS_LIFT, ob::DAY_PRESS_LIFT);
    pub const TINT_GROUP_FILL: Shade = Shade::with_oled(ob::NIGHT_TINT_GROUP_FILL, ob::DAY_TINT_GROUP_FILL, ob::OLED_TINT_GROUP_FILL);
    pub const TINT_GROUP_RIM_TOP: Shade = Shade::new(ob::NIGHT_TINT_RIM_TOP, ob::DAY_TINT_RIM);
    pub const TINT_GROUP_RIM_MID: Shade = Shade::new(ob::NIGHT_TINT_RIM_MID, ob::DAY_TINT_RIM);
    pub const TINT_GROUP_RIM_BOTTOM: Shade = Shade::new(ob::NIGHT_TINT_RIM_BOTTOM, ob::DAY_TINT_RIM_STRONG);
    pub const TINT_CONTROL_FILL: Shade = Shade::new(ob::NIGHT_TINT_CONTROL_FILL, ob::DAY_TINT_CONTROL_FILL);
    pub const TINT_CONTROL_RIM_TOP: Shade = Shade::new(ob::NIGHT_TINT_RIM_TOP, ob::DAY_TINT_RIM);
    pub const TINT_CONTROL_RIM_MID: Shade = Shade::new(ob::NIGHT_TINT_RIM_MID, ob::DAY_TINT_RIM);
    pub const TINT_CONTROL_RIM_BOTTOM: Shade = Shade::new(ob::NIGHT_TINT_RIM_BOTTOM, ob::DAY_TINT_RIM_STRONG);
    pub const TINT_SELECTED_FILL: Shade = Shade::new(ob::RUBY_SOFT, ob::DAY_RUBY_SOFT);
    pub const TINT_SELECTED_RIM_TOP: Shade = Shade::new(ob::RUBY_HAIRLINE, ob::DAY_RUBY_HAIRLINE);
    pub const TINT_GROUP_ON_ART_FILL: Shade = Shade::new(ob::NIGHT_TINT_GROUP_ON_ART, ob::DAY_TINT_GROUP_ON_ART);
    pub const TINT_GROUP_ON_SKY_FILL: Shade = Shade::with_oled(ob::NIGHT_TINT_GROUP_ON_SKY, ob::DAY_TINT_GROUP_ON_SKY, ob::OLED_TINT_GROUP_ON_SKY);
    pub const TINT_SEPARATOR: Shade = Shade::new(ob::NIGHT_SEPARATOR, ob::DAY_SEPARATOR);
    pub const TINT_TRACK_FILL: Shade = Shade::new(ob::NIGHT_TRACK_FILL, ob::DAY_TRACK_FILL);
    pub const TINT_SEG_ON_FILL: Shade = Shade::new(ob::NIGHT_TINT_SEG_ON, ob::DAY_TINT_SEG_ON);
    pub const TINT_FADE: Shade = Shade::with_oled(ob::NIGHT_FADE, ob::DAY_FADE, ob::OLED_FADE);
    pub const PLAY_FILL_TOP: Shade = Shade::new(ob::RUBY_FILL, ob::DAY_RUBY_FILL);
    pub const PLAY_FILL_BOTTOM: Shade = Shade::new(ob::RUBY_FILL_STRONG, ob::DAY_RUBY_FILL_STRONG);
    pub const PLAY_GLOW: Shade = Shade::new(ob::RUBY_GLOW, ob::DAY_RUBY_GLOW);
    pub const PLAY_RIM_BOTTOM: Shade = Shade::new(ob::NIGHT_PLAY_RIM_BOTTOM, ob::DAY_PLAY_RIM_BOTTOM);
    pub const COVER_RIM_TOP: Shade = Shade::new(ob::NIGHT_COVER_RIM_TOP, ob::DAY_COVER_RIM_TOP);
    pub const COVER_RIM_BOTTOM: Shade = Shade::new(ob::NIGHT_COVER_RIM_BOTTOM, ob::DAY_COVER_RIM_BOTTOM);
    pub const COVER_SHADOW: Shade = Shade::new(ob::NIGHT_COVER_SHADOW, ob::DAY_COVER_SHADOW);
    pub const COVER_PLACEHOLDER: Shade = Shade::with_oled(ob::NIGHT_COVER_PLACEHOLDER, ob::DAY_COVER_PLACEHOLDER, ob::OLED_COVER_PLACEHOLDER);
}

/// The thumb of a switch or slider: paper white, white by day too (where the paper role is the
/// wordmark's dark ink).
pub fn knob() -> Color32 {
    if look() == Look::Day { Color32::WHITE } else { *PAPER }
}

/// The stroke of the focus ring: thick enough to find from across a room, 4 px in high contrast.
pub fn focus_ring_width() -> f32 {
    if high_contrast() { ob::HC_FOCUS_RING_WIDTH } else { ob::FOCUS_RING_WIDTH }
}


/// The surface ladder, darkest first. Hover lifts a surface one step, pressing two.
const LADDER: [Role; 6] = [SURFACE_LOWEST, SURFACE_LOW, SURFACE, SURFACE_HIGH, SURFACE_HIGHEST, SURFACE_BRIGHT];

/// One step lighter on the surface ladder (the brightest stays): what a hovered surface fills with.
/// A role off the ladder (the night background) steps to the lowest card surface.
pub fn lighter(role: Role) -> Role {
    match LADDER.iter().position(|r| r.0 == role.0) {
        Some(at) => LADDER[(at + 1).min(LADDER.len() - 1)],
        None => SURFACE,
    }
}

/// `color` moved `t` of the way toward `toward`: how an accent fill (the amber of a primary button)
/// lightens on hover, as the surfaces step up their ladder.
pub fn tint(color: Color32, toward: Color32, t: f32) -> Color32 {
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgba_unmultiplied(mix(color.r(), toward.r()), mix(color.g(), toward.g()), mix(color.b(), toward.b()), color.a())
}

/// The fill of a surface `base` in its interaction state: one step lighter while hovered or
/// focused, two while pressed. Focus adds the ring on top ([`crate::ui::focus_ring`]).
pub fn state_fill(base: Role, hovered: bool, pressed: bool) -> Role {
    if pressed {
        lighter(lighter(base))
    } else if hovered {
        lighter(base)
    } else {
        base
    }
}

/// Whether the operating system asks for less motion. Windows: "Show animations in Windows" is
/// off (`SPI_GETCLIENTAREAANIMATION`); macOS: Reduce motion is on. Linux exposes no setting we
/// read, so motion stays. Asked again at most every two seconds; the answer is cheap but frames
/// are many. Tests draw the same frames whatever the machine's setting (macOS runners reduce motion).
pub fn system_reduces_motion() -> bool {
    if cfg!(test) {
        return false;
    }
    static CHECKED: OnceLock<Instant> = OnceLock::new();
    static LAST_MS: AtomicU64 = AtomicU64::new(u64::MAX);
    static ANSWER: AtomicBool = AtomicBool::new(false);
    let now = CHECKED.get_or_init(Instant::now).elapsed().as_millis() as u64;
    let last = LAST_MS.load(Ordering::Relaxed);
    if last == u64::MAX || now.saturating_sub(last) >= 2000 {
        ANSWER.store(os_reduces_motion(), Ordering::Relaxed);
        LAST_MS.store(now, Ordering::Relaxed);
    }
    ANSWER.load(Ordering::Relaxed)
}

fn os_reduces_motion() -> bool {
    (crate::platform_hooks::hooks().reduces_motion)()
}


pub const FIGTREE: &[u8] = include_bytes!("../../desktop/assets/Figtree-400.ttf");
pub const FIGTREE_SEMIBOLD: &[u8] = include_bytes!("../../desktop/assets/Figtree-600.ttf");
pub const FIGTREE_BOLD: &[u8] = include_bytes!("../../desktop/assets/Figtree-700.ttf");

/// `still` turns egui's animations off (reduced motion): focus and hover fades, collapsing and
/// scrolling jump instead of glide.
pub fn set_look(ctx: &egui::Context, high: bool, still: bool) {
    set_high_contrast(high);
    STILL.store(still, Ordering::Relaxed);
    apply_style(ctx, look(), still);
}

/// Sets the look ([`Look::of`] the Theme setting) and the style that goes with it. A change of
/// look is a cut, never a fade, so it needs nothing for reduced motion.
pub fn set_theme_look(ctx: &egui::Context, look: Look, still: bool) {
    set_high_contrast(look == Look::HighContrast);
    if look != Look::HighContrast {
        set_base_look(look);
    }
    STILL.store(still, Ordering::Relaxed);
    apply_style(ctx, self::look(), still);
}

/// egui's style for `look`, which the roles already have.
fn apply_style(ctx: &egui::Context, look: Look, still: bool) {
    let high = look == Look::HighContrast;
    let day = look == Look::Day;
    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Heading, bold(text::TITLE)),
        (TextStyle::Body, regular(text::BODY)),
        (TextStyle::Button, semibold(text::LABEL)),
        (TextStyle::Small, regular(text::CAPTION)),
        (TextStyle::Monospace, FontId::new(text::CAPTION, FontFamily::Monospace)),
    ]
    .into();
    // Within a group; pages put `space::L` between groups.
    style.spacing.item_spacing = egui::vec2(space::S, space::S);
    style.spacing.button_padding = egui::vec2(space::L, 9.0);
    style.spacing.interact_size.y = 34.0;
    style.spacing.combo_width = 220.0;
    style.animation_time = if still { 0.0 } else { egui::Style::default().animation_time };
    style.scroll_animation = if still { egui::style::ScrollAnimation::none() } else { egui::style::ScrollAnimation::default() };
    let v = &mut style.visuals;
    // egui's own defaults (text cursor, scroll bars, code) for a light page by day.
    *v = if day { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = *NIGHT;
    // By day a window is white over the pale page, Android's dialogs on `surface_container_lowest`;
    // on OLED black it is black with its outline, as Android's `outlineOnBlack`.
    v.window_fill = match look {
        Look::Day | Look::Oled => *SURFACE_LOWEST,
        Look::Night | Look::HighContrast => *SURFACE_HIGH,
    };
    v.window_stroke = Stroke::new(if high { 2.0 } else { 1.0 }, *OUTLINE_VARIANT);
    v.extreme_bg_color = *SURFACE_LOWEST;
    v.faint_bg_color = *SURFACE_LOW;
    v.override_text_color = Some(*ON_SURFACE);
    // egui's own weak text (half-faded) and disabled controls would fall below the contrast of
    // the rest; weak text is the secondary text role, and disabled fades less.
    v.weak_text_color = Some(*ON_SURFACE_VARIANT);
    v.disabled_alpha = if high { 0.75 } else { 0.62 };
    v.hyperlink_color = *ACCENT_TEXT;
    v.selection.bg_fill = *MOON_CONTAINER;
    v.selection.stroke = Stroke::new(1.0, *ON_MOON_CONTAINER);
    v.window_corner_radius = radius::PANEL.into();
    v.menu_corner_radius = radius::CONTROL.into();
    v.window_shadow = egui::Shadow::NONE;
    // Menus float over the page: a soft shadow lifts them off it (none in high contrast, where
    // their outline does it); a lighter one by day, as the day glass's.
    v.popup_shadow = if high {
        egui::Shadow::NONE
    } else {
        egui::Shadow { offset: [0, 10], blur: 28, spread: 0, color: Color32::from_black_alpha(if day { 46 } else { 120 }) }
    };
    let radius = egui::CornerRadius::same(radius::CONTROL);
    for (w, fill) in [
        (&mut v.widgets.noninteractive, *SURFACE),
        (&mut v.widgets.inactive, *SURFACE_HIGH),
        (&mut v.widgets.hovered, *SURFACE_HIGHEST),
        (&mut v.widgets.active, *SURFACE_HIGHEST),
        (&mut v.widgets.open, *SURFACE_HIGHEST),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.corner_radius = radius;
        w.fg_stroke = Stroke::new(1.0, *ON_SURFACE);
        // High contrast outlines every control, so a button reads as one without its fill.
        w.bg_stroke = if high { Stroke::new(1.5, *OUTLINE_VARIANT) } else { Stroke::NONE };
        w.expansion = 0.0;
    }
    // A check box or radio draws its box in `bg_fill` (buttons use `weak_bg_fill`): on a window,
    // whose fill is SURFACE_HIGH too, an unchecked box would vanish. High contrast outlines it.
    if !high {
        v.widgets.inactive.bg_fill = *OUTLINE_VARIANT;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, *OUTLINE_VARIANT);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, *ON_SURFACE_VARIANT);
    // Hover lightens the fill one step and draws no outline (high contrast keeps the outline every
    // control has). Focus, which egui draws with the active look, is the luminous white/ink ring.
    v.widgets.hovered.bg_stroke = if high { Stroke::new(1.5, *OUTLINE_VARIANT) } else { Stroke::NONE };
    let ring = if high { ob::HC_FOCUS_RING_COLOR } else { shade::FOCUS_RING_COLOR.of(look) };
    v.widgets.active.bg_stroke = Stroke::new(focus_ring_width(), ring);
    ctx.set_global_style(style);
}

mod controls;
mod fonts;

pub use controls::{
    log_slider, logo_image, logo_rgba, mbps_text, percent, slider, step_value, VALUE_AFTER_KEY,
};
pub use fonts::{
    apply, bold, definitions, fallback_ahead, fonts_for, fonts_for_scripts, fonts_key,
    needs_fallback, regular, scripts_for_text, semibold, FontLoaderFn,
    FontValidateFn, Loading, ScriptSet, SystemFonts, LOADED, LOADING,
};

#[cfg(test)]
use std::sync::PoisonError;
#[cfg(test)]
use controls::{bird_polygon, inside, rail_position, value_floats, value_rect};

#[cfg(test)]
mod tests;
