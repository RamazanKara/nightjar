//! The desktop's look: the design tokens as colour roles for night, day, OLED black and high contrast
//! (Android's `AppTheme.Look`), Figtree type, egui's own style, and the brand mark drawn from its
//! vector path. `design/README.md` says what each role is for.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::Instant;

use egui::{Color32, FontFamily, FontId, Stroke, TextStyle};

#[cfg(test)]
use crate::strings::Lang;
use crate::ui::design_tokens as t;

pub mod obsidian_ruby;
pub(crate) mod plugin;
pub(crate) mod plugin_metrics;
pub use plugin::sound_set;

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

// Night, high contrast and day. OLED black is night on black, below. `MOON` is the ruby: the primary
// action and whatever is on or live. `ACCENT_TEXT` is the ruby that reads as text. High contrast
// starts from black and stays one step under the night ramp, so ruby text keeps 7:1 on all of it.
roles! {
    NIGHT: t::COLOR_CANVAS, t::HC_COLOR_NIGHT, t::DAY_COLOR_CANVAS;
    SURFACE_LOWEST: t::COLOR_SURFACE_LOWEST, t::HC_COLOR_NIGHT, t::DAY_COLOR_SURFACE;
    SURFACE_LOW: t::COLOR_SURFACE_LOW, t::COLOR_SURFACE_LOWEST, t::DAY_COLOR_SURFACE_LOW;
    SURFACE: t::COLOR_SURFACE, t::COLOR_SURFACE_LOW, t::DAY_COLOR_SURFACE;
    SURFACE_HIGH: t::COLOR_SURFACE_HIGH, t::COLOR_SURFACE, t::DAY_COLOR_SURFACE_HIGH;
    SURFACE_HIGHEST: t::COLOR_SURFACE_HIGHEST, t::COLOR_SURFACE_HIGH, t::DAY_COLOR_SURFACE_HIGHEST;
    // One step past the highest: a hovered or pressed control that already sits on SURFACE_HIGHEST.
    // By day the ladder climbs toward grey, so a hover darkens a surface a little.
    SURFACE_BRIGHT: t::COLOR_SURFACE_BRIGHT, t::COLOR_SURFACE_HIGHEST, t::DAY_COLOR_SURFACE_BRIGHT;
    ON_SURFACE: t::COLOR_LABEL, t::HC_COLOR_LABEL, t::DAY_COLOR_LABEL;
    ON_SURFACE_VARIANT: t::COLOR_LABEL_SECONDARY, t::HC_COLOR_LABEL_SECONDARY, t::DAY_COLOR_LABEL_SECONDARY;
    // The quietest ink, and a dot that is off (4.5:1 on SURFACE_HIGHEST).
    OUTLINE: t::COLOR_OFFLINE, t::HC_COLOR_LABEL, t::DAY_COLOR_OFFLINE;
    // A hairline; high contrast's edge around everything.
    OUTLINE_VARIANT: t::TINT_SEPARATOR, t::HC_COLOR_RIM, t::DAY_TINT_SEPARATOR;
    MOON: t::COLOR_MOON, t::HC_COLOR_MOON, t::COLOR_MOON;
    ON_MOON: t::COLOR_ON_MOON, t::HC_COLOR_ON_MOON, t::COLOR_ON_MOON;
    ACCENT_TEXT: t::COLOR_MOON_INK, t::HC_COLOR_MOON, t::DAY_COLOR_MOON_INK;
    // Something that is on, or live: a soft ruby ground and its ink.
    MOON_CONTAINER: t::COLOR_RUBY_SOFT, t::HC_COLOR_NIGHT, t::DAY_COLOR_RUBY_SOFT;
    ON_MOON_CONTAINER: t::COLOR_MOON_INK, t::HC_COLOR_MOON, t::DAY_COLOR_MOON_INK;
    ERROR: t::COLOR_DANGER_TEXT, t::HC_COLOR_DANGER_TEXT, t::DAY_COLOR_DANGER_TEXT;
    // What can't be taken back: a soft ground and its text.
    ERROR_CONTAINER: t::COLOR_DANGER_SOFT_FILL, t::HC_COLOR_NIGHT, t::DAY_COLOR_DANGER_SOFT_FILL;
    ON_ERROR_CONTAINER: t::COLOR_DANGER_TEXT, t::HC_COLOR_DANGER_TEXT, t::DAY_COLOR_DANGER_TEXT;
    // Status: up, ready, running; and something to look at.
    OK: t::COLOR_OK, t::HC_COLOR_OK, t::DAY_COLOR_OK;
    WARN: t::COLOR_WARN, t::HC_COLOR_WARN, t::DAY_COLOR_WARN;
    // Paper white of the wordmark; its ink by day.
    PAPER: t::COLOR_PAPER, t::HC_COLOR_LABEL, t::DAY_COLOR_PAPER;
}

/// OLED black: the night palette on black, as Android's `OledBlackTheme` makes every surface
/// black. The steps a hover and a press climb to stay grey enough to see, and a group of rows keeps
/// night's own surface (`shade::TINT_GROUP_FILL`): black on black, only its hairline showed.
const OLED: [Color32; COUNT] = {
    let mut p = NORMAL;
    p[Index::NIGHT as usize] = t::OLED_COLOR_CANVAS;
    p[Index::SURFACE_LOWEST as usize] = t::OLED_COLOR_CANVAS;
    p[Index::SURFACE_LOW as usize] = t::OLED_COLOR_CANVAS;
    p[Index::SURFACE as usize] = t::OLED_COLOR_CANVAS;
    p
};

/// What text over game art sits on (the console's --media-bg, Android's `card_chip_scrim`), the same
/// in every palette: white on it over a white frame is still 9:1.
pub const SCRIM: Color32 = t::COLOR_SCRIM;

/// The design's 4-based spacing scale, in points.
#[allow(
    dead_code,
    reason = "the whole scale, so a new page picks a step instead of a literal"
)]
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
    /// The stage's title on a wide screen, and on a phone.
    pub const DISPLAY: f32 = t::TYPE_DISPLAY_SIZE;
    pub const HERO: f32 = t::TYPE_HERO_SIZE;
    pub const LARGE_TITLE: f32 = t::TYPE_LARGE_TITLE_SIZE;
    pub const TITLE: f32 = t::TYPE_TITLE_SIZE;
    pub const SECTION: f32 = t::TYPE_SECTION_SIZE;
    pub const CARD_TITLE: f32 = t::TYPE_HEADLINE_SIZE;
    pub const BODY: f32 = t::TYPE_BODY_SIZE;
    /// A control's words: a button, a destination, a field, a drop-down.
    pub const CONTROL: f32 = t::TYPE_CONTROL_SIZE;
    pub const LABEL: f32 = t::TYPE_SUB_SIZE;
    pub const CAPTION: f32 = t::TYPE_CAPTION_SIZE;
}

/// The design's corners: a segment inside a control, then controls, covers and tiles, then surfaces
/// and menus, then sheets and floating panels.
#[allow(
    dead_code,
    reason = "the whole scale, so a new page picks a step instead of a literal"
)]
pub mod radius {
    use crate::ui::design_tokens as t;
    pub const SMALL: u8 = t::RADIUS_TAB_INSET as u8;
    pub const CONTROL: u8 = t::RADIUS_CONTROL as u8;
    pub const PANEL: u8 = t::RADIUS_GROUP as u8;
    pub const SHEET: u8 = t::RADIUS_SHEET as u8;
}

/// Height of buttons and of anything a finger or a remote aims at; dense inline controls keep
/// `interact_size.y`.
pub const CONTROL_HEIGHT: f32 = t::SIZE_TOUCH_MIN;

fn palette(look: Look) -> &'static [Color32; COUNT] {
    if look != Look::HighContrast
        && let Some(p) = plugin::palette()
    {
        return p;
    }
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
    let look = if look == Look::HighContrast {
        Look::Night
    } else {
        look
    };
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
        return TEST_OVER
            .with(|o| o.replace(Some(over_video)))
            .unwrap_or(false);
    }
    OVER_VIDEO.swap(over_video, Ordering::Relaxed)
}

/// Test only: gives this thread its own palette setting, night, not high contrast and not over
/// video at first.
#[cfg(any(test, feature = "test-support"))]
pub fn own_palette() {
    plugin::set(None);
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
    if swap_over_video(over_video) != over_video {
        let custom = plugin::active().is_some();
        plugin::video(over_video);
        if custom || plugin::active().is_some() || look() != before {
            apply_style(ctx, look(), STILL.load(Ordering::Relaxed));
        }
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
        Self {
            night,
            day,
            oled: night,
        }
    }

    /// A token with an OLED value of its own.
    pub const fn with_oled(night: Color32, day: Color32, oled: Color32) -> Self {
        Self { night, day, oled }
    }

    pub fn get(self) -> Color32 {
        plugin::shade(self).unwrap_or_else(|| self.of(look()))
    }

    pub const fn of(self, look: Look) -> Color32 {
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

/// The design tokens that change with the look, across night, day and OLED.
#[allow(
    dead_code,
    reason = "the whole set of tokens that change by day, so a page picks one up"
)]
pub mod shade {
    use super::Shade;
    use crate::ui::design_tokens as t;

    pub const COLOR_CANVAS: Shade =
        Shade::with_oled(t::COLOR_CANVAS, t::DAY_COLOR_CANVAS, t::OLED_COLOR_CANVAS);
    pub const COLOR_OK: Shade = Shade::new(t::COLOR_OK, t::DAY_COLOR_OK);
    pub const COLOR_OFFLINE: Shade = Shade::new(t::COLOR_OFFLINE, t::DAY_COLOR_OFFLINE);
    /// What a dialog dims the page behind it with.
    pub const COLOR_PAGE_DIM: Shade = Shade::new(t::COLOR_PAGE_DIM, t::DAY_COLOR_PAGE_DIM);
    pub const FOCUS_RING_COLOR: Shade = Shade::new(t::FOCUS_RING_COLOR, t::DAY_FOCUS_RING_COLOR);
    pub const FOCUS_RING_COLOR_ON_MOON: Shade =
        Shade::new(t::FOCUS_RING_COLOR_ON_MOON, t::DAY_FOCUS_RING_COLOR_ON_MOON);
    pub const FOCUS_GAP_COLOR: Shade = Shade::new(t::FOCUS_GAP_COLOR, t::DAY_FOCUS_GAP_COLOR);
    pub const HOVER_FILL_LIFT: Shade = Shade::new(t::HOVER_FILL_LIFT, t::DAY_HOVER_FILL_LIFT);
    pub const PRESS_FILL_LIFT: Shade = Shade::new(t::PRESS_FILL_LIFT, t::DAY_PRESS_FILL_LIFT);
    /// A surface: a group of rows, a PC's card.
    pub const TINT_GROUP_FILL: Shade = Shade::with_oled(
        t::TINT_GROUP_FILL,
        t::DAY_TINT_GROUP_FILL,
        t::OLED_TINT_GROUP_FILL,
    );
    pub const TINT_GROUP_RIM: Shade = Shade::new(t::TINT_GROUP_RIM_TOP, t::DAY_TINT_GROUP_RIM_TOP);
    /// A button, a field, a drop-down.
    pub const TINT_CONTROL_FILL: Shade = Shade::new(t::TINT_CONTROL_FILL, t::DAY_TINT_CONTROL_FILL);
    /// The current destination, segment, category or row.
    pub const TINT_SELECTED_FILL: Shade =
        Shade::new(t::TINT_SELECTED_FILL, t::DAY_TINT_SELECTED_FILL);
    pub const TINT_SEPARATOR: Shade = Shade::new(t::TINT_SEPARATOR, t::DAY_TINT_SEPARATOR);
    pub const TINT_TRACK_FILL: Shade = Shade::new(t::TINT_TRACK_FILL, t::DAY_TINT_TRACK_FILL);
    pub const TINT_SEG_ON_FILL: Shade = Shade::new(t::TINT_SEG_ON_FILL, t::DAY_TINT_SEG_ON_FILL);
    /// What a list or the stage's art fades into.
    pub const TINT_FADE: Shade =
        Shade::with_oled(t::TINT_FADE, t::DAY_TINT_FADE, t::OLED_TINT_FADE);
    pub const COVER_RIM: Shade = Shade::new(t::COVER_RIM_TOP, t::DAY_COVER_RIM_TOP);
    pub const COVER_PLACEHOLDER: Shade = Shade::with_oled(
        t::COVER_PLACEHOLDER,
        t::DAY_COVER_PLACEHOLDER,
        t::OLED_COVER_PLACEHOLDER,
    );
    /// What floats over a page: a dialog, a menu, a drop-down's list.
    pub const POPOVER_FILL: Shade = Shade::new(t::POPOVER_FILL, t::DAY_POPOVER_FILL);
    pub const POPOVER_SEPARATOR: Shade = Shade::new(t::POPOVER_SEPARATOR, t::DAY_POPOVER_SEPARATOR);
    pub const POPOVER_SELECTED_FILL: Shade =
        Shade::new(t::POPOVER_SELECTED_FILL, t::DAY_POPOVER_SELECTED_FILL);
}

/// The thumb of a switch or slider: paper white, white by day too, where the paper role is the
/// wordmark's dark ink.
pub fn knob() -> Color32 {
    if look() == Look::Day {
        Color32::WHITE
    } else {
        *PAPER
    }
}

/// The stroke of the focus ring: thick enough to find from across a room, 4 px in high contrast.
pub fn focus_ring_width() -> f32 {
    if high_contrast() {
        t::HC_FOCUS_RING_WIDTH
    } else {
        t::FOCUS_RING_WIDTH
    }
}

/// The surface ladder, darkest first. Hover lifts a surface one step, pressing two.
const LADDER: [Role; 6] = [
    SURFACE_LOWEST,
    SURFACE_LOW,
    SURFACE,
    SURFACE_HIGH,
    SURFACE_HIGHEST,
    SURFACE_BRIGHT,
];

/// One step lighter on the surface ladder (the brightest stays): what a hovered surface fills with.
/// A role off the ladder (the night background) steps to the lowest card surface.
pub fn lighter(role: Role) -> Role {
    match LADDER.iter().position(|r| r.0 == role.0) {
        Some(at) => LADDER[(at + 1).min(LADDER.len() - 1)],
        None => SURFACE,
    }
}

/// `color` moved `t` of the way toward `toward`.
pub fn tint(color: Color32, toward: Color32, t: f32) -> Color32 {
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(color.r(), toward.r()),
        mix(color.g(), toward.g()),
        mix(color.b(), toward.b()),
        color.a(),
    )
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

/// Gives a context beside the launcher's (the Work toolbar's) the fonts, the look and the language
/// the launcher has now, with the faces for `scripts`. Runs before every pass and costs nothing
/// while all of it stays the same. Without this, every letter is an empty box.
pub fn follow(ctx: &egui::Context, scripts: ScriptSet) {
    let key = egui::Id::unique("nightjar-followed-look");
    let now = (look(), STILL.load(Ordering::Relaxed));
    let before = ctx.data(|d| d.get_temp::<(Look, bool)>(key));
    if before.is_none() {
        ctx.set_fonts(definitions(SystemFonts::default()));
    }
    if before != Some(now) {
        apply_style(ctx, now.0, now.1);
        ctx.data_mut(|d| d.insert_temp(key, now));
    }
    fonts_before_pass(ctx, crate::strings::current(), scripts);
}

/// egui's style for `look`, which the roles already have.
fn apply_style(ctx: &egui::Context, look: Look, still: bool) {
    let high = look == Look::HighContrast;
    let day = look == Look::Day;
    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Heading, bold(text::TITLE)),
        (TextStyle::Body, regular(text::BODY)),
        (TextStyle::Button, semibold(text::CONTROL)),
        (TextStyle::Small, regular(text::CAPTION)),
        (
            TextStyle::Monospace,
            FontId::new(text::CAPTION, FontFamily::Monospace),
        ),
    ]
    .into();
    // Within a group; pages put `space::XXL` between groups.
    style.spacing.item_spacing = egui::vec2(
        crate::theme::plugin_metrics::gap(space::S),
        crate::theme::plugin_metrics::gap(space::S),
    );
    style.spacing.button_padding = egui::vec2(crate::theme::plugin_metrics::gap(space::L), 9.0);
    style.spacing.interact_size.y = 36.0;
    style.spacing.combo_width = 220.0;
    // The scroll bar is a quiet neutral, and an area that wants soft edges draws them itself.
    style.spacing.scroll.foreground_color = high;
    style.spacing.scroll.fade.strength = 0.0;
    style.animation_time = if still {
        0.0
    } else {
        egui::Style::default().animation_time
    };
    style.scroll_animation = if still {
        egui::style::ScrollAnimation::none()
    } else {
        egui::style::ScrollAnimation::default()
    };
    let v = &mut style.visuals;
    // egui's own defaults (text cursor, scroll bars, code) for a light page by day.
    *v = if day {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    v.panel_fill = *NIGHT;
    // A window and a menu are what floats: their own step of the ramp and one hairline, so they
    // part from the surface under them without a shadow.
    v.window_fill = if high {
        *SURFACE_LOWEST
    } else {
        shade::POPOVER_FILL.of(look)
    };
    v.window_stroke = if high {
        Stroke::new(2.0, *OUTLINE_VARIANT)
    } else {
        Stroke::new(1.0, shade::POPOVER_SEPARATOR.of(look))
    };
    v.extreme_bg_color = *SURFACE_LOWEST;
    // A field is a control: filled, no outline.
    v.text_edit_bg_color = Some(*SURFACE_HIGHEST);
    v.faint_bg_color = *SURFACE_LOW;
    v.override_text_color = Some(*ON_SURFACE);
    // egui's own weak text (half-faded) and disabled controls would fall below the contrast of
    // the rest; weak text is the secondary text role, and disabled fades less.
    v.weak_text_color = Some(*ON_SURFACE_VARIANT);
    v.disabled_alpha = if high { 0.75 } else { 0.62 };
    v.hyperlink_color = *ACCENT_TEXT;
    // Marked text in a field. Rows and segments mark their choice in the neutral selected fill.
    v.selection.bg_fill = if high {
        *SURFACE_BRIGHT
    } else {
        *MOON_CONTAINER
    };
    v.selection.stroke = Stroke::new(1.0, *ON_SURFACE);
    v.window_corner_radius = crate::theme::plugin_metrics::surface_u8(radius::SHEET).into();
    v.menu_corner_radius = crate::theme::plugin_metrics::surface_u8(radius::PANEL).into();
    v.window_shadow = egui::Shadow::NONE;
    v.popup_shadow = egui::Shadow::NONE;
    let radius =
        egui::CornerRadius::same(crate::theme::plugin_metrics::control_u8(radius::CONTROL));
    let control = if high {
        *SURFACE_LOWEST
    } else {
        *SURFACE_HIGHEST
    };
    for (w, fill) in [
        (&mut v.widgets.noninteractive, *SURFACE),
        (&mut v.widgets.inactive, control),
        (&mut v.widgets.hovered, *SURFACE_BRIGHT),
        (&mut v.widgets.active, *SURFACE_BRIGHT),
        (&mut v.widgets.open, *SURFACE_BRIGHT),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.corner_radius = radius;
        w.fg_stroke = Stroke::new(1.0, *ON_SURFACE);
        // High contrast outlines every control, so a button reads as one without its fill.
        w.bg_stroke = if high {
            Stroke::new(1.5, *OUTLINE_VARIANT)
        } else {
            Stroke::NONE
        };
        w.expansion = 0.0;
    }
    // A check box or radio draws its box in `bg_fill` (buttons use `weak_bg_fill`): an empty one
    // stands a step clearer than a button's fill, so it does not melt into a window. High contrast
    // outlines it.
    if !high {
        v.widgets.inactive.bg_fill = tint(*SURFACE_BRIGHT, *OUTLINE, 0.3);
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, *OUTLINE_VARIANT);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, *ON_SURFACE_VARIANT);
    // Focus, which egui draws with the active look, is the ring.
    let ring = if high {
        t::HC_FOCUS_RING_COLOR
    } else {
        shade::FOCUS_RING_COLOR.of(look)
    };
    v.widgets.active.bg_stroke = Stroke::new(focus_ring_width(), ring);
    ctx.set_global_style(style);
}

mod controls;
mod fonts;

pub use controls::{
    VALUE_AFTER_KEY, bare_slider, column_slider, log_slider, logo_image, logo_rgba, mbps_text,
    paint_logo, percent, slider, step_value,
};
pub use fonts::{
    FontLoaderFn, FontValidateFn, LOADED, LOADING, Loading, ScriptSet, SystemFonts, apply, bold,
    definitions, fallback_ahead, fonts_before_pass, fonts_for, fonts_for_scripts, fonts_key,
    needs_fallback, regular, scripts_for_text, semibold,
};

#[cfg(test)]
use controls::{filled_rail, rail_position, value_floats, value_rect};
#[cfg(test)]
use std::sync::PoisonError;

#[cfg(test)]
mod tests;
