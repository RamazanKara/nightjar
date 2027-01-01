//! Mobile safe-area insets, form-factor classification, and soft-keyboard inset tracking for
//! responsive iOS/iPadOS and narrow-window UI layout.

use egui::{Context, Id, Rect, Vec2, pos2};
use nightjar_policy::viewport_scale::FormFactor;

/// Logical-point safe-area insets (notch, Dynamic Island, status bar, home indicator).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SafeAreaInsets {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub right: f32,
}

impl SafeAreaInsets {
    pub const ZERO: Self = Self {
        top: 0.0,
        bottom: 0.0,
        left: 0.0,
        right: 0.0,
    };

    /// Shrinks `rect` by the safe-area insets, clamping width and height to at least 1 pt.
    pub fn inset_rect(self, rect: Rect) -> Rect {
        let min_x = (rect.left() + self.left).min(rect.right() - 1.0);
        let max_x = (rect.right() - self.right).max(min_x + 1.0);
        let min_y = (rect.top() + self.top).min(rect.bottom() - 1.0);
        let max_y = (rect.bottom() - self.bottom).max(min_y + 1.0);
        Rect::from_min_max(pos2(min_x, min_y), pos2(max_x, max_y))
    }
}

/// Platform viewport metadata stored in `egui::Context` each frame so every overlay and launcher
/// surface respects notches, keyboard occlusion, touch targets, and phone/tablet layouts without
/// breaking desktop tests or golden signatures.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MobileContext {
    pub safe: SafeAreaInsets,
    pub keyboard_bottom: f32,
    pub form: FormFactor,
    pub touch_device: bool,
    /// The launcher on a touch device was last used with a finger, not with a controller or keys.
    pub finger: bool,
    /// The launcher was last used with a mouse's button, not with a controller or keys.
    pub clicked: bool,
    /// Set on iPhone Duo only: every layout made for it asks this, so other devices keep theirs.
    pub duo: Option<Duo>,
}

/// iPhone Duo: what its layouts need to know beyond the safe area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Duo {
    /// How much larger than iOS's own points the launcher or the stream's overlay draws: Interface
    /// scale, or on Auto the system text size. Larger text leaves fewer points on the same screen,
    /// so what the phone itself fixes (which screen is lit, the camera's strip) goes by iOS's points.
    pub zoom: f32,
    /// The fold's strip while the phone is half open; `None` when it is flat or closed.
    pub fold: Option<Rect>,
    /// The player wants the launcher's rail at the right edge of the inner screen.
    pub rail_right: bool,
    /// The launcher's window is as narrow as the outer screen but has no camera strip: it shares the
    /// inner screen with another app. Its rail needs room of its own, on the side the player chose.
    pub shares_screen: bool,
}

impl Default for Duo {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            fold: None,
            rail_right: false,
            shares_screen: false,
        }
    }
}

impl Duo {
    /// `length` in iOS's points as one of ours: the same size on the glass at every text size.
    pub fn fixed(self, length: f32) -> f32 {
        length / self.zoom.max(0.1)
    }

    /// Whether `screen` is the outer one, at any text size: 466 points wide, where the inner has 669.
    /// So is half of the inner one, about 475 wide beside another app: its pages take the same narrow
    /// layouts, but there is no camera strip ([`Duo::shares_screen`]).
    pub fn on_outer_screen(self, screen: Rect) -> bool {
        screen.width().min(screen.height()) < self.fixed(600.0)
    }

    /// Whether `safe` leaves the camera's strip free at a side of `screen`, as iOS does on the outer one.
    fn has_camera_strip(self, screen: Rect, safe: SafeAreaInsets) -> bool {
        self.on_outer_screen(screen) && safe.left.max(safe.right) >= self.fixed(CAMERA_STRIP)
    }

    /// The pane below the fold while the phone stands half open with the fold across `screen`.
    pub fn lower_pane(self, screen: Rect) -> Option<Rect> {
        let fold = self.fold.filter(|fold| fold.width() > fold.height())?;
        Some(screen.with_min_y(fold.bottom()))
    }

    /// The pane right of the fold while the phone is half open with the fold upright on `screen`.
    pub fn right_pane(self, screen: Rect) -> Option<Rect> {
        let fold = self.fold.filter(|fold| fold.width() <= fold.height())?;
        Some(screen.with_min_x(fold.right()))
    }
}

/// The launcher's side rail on iPhone Duo: its width, its gap to the window's edge, and a tab's height.
/// All in iOS's points ([`Duo::fixed`]): the camera's strip, which it fills, does not grow with the text,
/// and neither do the tab bars of iOS.
const RAIL_W: f32 = 64.0;
const RAIL_GAP: f32 = 12.0;
/// Room beside the rail for a focused cover, which grows over its edges.
const RAIL_CLEAR: f32 = 6.0;
/// Between the rail and Back under it.
const RAIL_BACK_GAP: f32 = 6.0;
const RAIL_TAB_H: f32 = 62.0;
/// A side inset at least this wide is the outer screen's camera strip, which the rail takes.
const CAMERA_STRIP: f32 = 60.0;

/// Where the rail of `tabs` destinations stands on iPhone Duo. On the outer screen it takes the strip
/// the camera leaves empty at one side, halfway down and so clear of the camera in its corner. The
/// inner screen has no strip, nor has a half of it beside another app: the rail stands at the left edge
/// by the thumb, or the right one when the player chose it (`Settings::duo_rail_right`), and below the
/// fold while the phone stands half open.
pub fn nav_rail_rect(screen: Rect, safe: SafeAreaInsets, duo: Duo, tabs: usize) -> Rect {
    let outer = duo.on_outer_screen(screen) && !duo.shares_screen;
    let (strip, width) = (duo.fixed(CAMERA_STRIP), duo.fixed(RAIL_W));
    let inside = duo.fixed(RAIL_GAP) + width / 2.0;
    let x = if !outer && duo.rail_right {
        screen.right() - inside
    } else if outer && safe.right >= strip {
        screen.right() - safe.right / 2.0
    } else if outer && safe.left >= strip {
        screen.left() + safe.left / 2.0
    } else {
        screen.left() + inside
    };
    let pane = duo.lower_pane(screen).unwrap_or(screen);
    let height = duo.fixed(RAIL_TAB_H * tabs as f32 + 8.0);
    // Folded and held sideways the camera is above the rail or, turned around, below Back: a little
    // higher than the middle leaves both about the same room.
    let sideways = outer && screen.width() > screen.height();
    let raised = if sideways { duo.fixed(4.0) } else { 0.0 };
    let y = (pane.top() + pane.bottom() - safe.bottom) / 2.0 - raised;
    Rect::from_center_size(pos2(x, y), egui::vec2(width, height))
}

/// Where Back stands on iPhone Duo: a button as wide as the rail and `height` of iOS's points high right
/// under it, so the rail's own tabs keep their places whether or not a page has a Back, and no page's header row
/// has to hold it. Not as high as it is wide: folded sideways, the camera can be right below it.
pub fn rail_back_rect(rail: Rect, duo: Duo, height: f32) -> Rect {
    Rect::from_min_size(
        pos2(rail.left(), rail.bottom() + duo.fixed(RAIL_BACK_GAP)),
        egui::vec2(rail.width(), duo.fixed(height)),
    )
}

/// The strip outside `tab` up to the window's edge, which counts as the tab: the rail stands that
/// close to the edge, and a thumb reaching for it lands there as often as on the rail.
pub fn rail_touch_rect(screen: Rect, rail: Rect, tab: Rect) -> Rect {
    if rail.center().x > screen.center().x {
        tab.with_max_x(screen.right())
    } else {
        tab.with_min_x(screen.left())
    }
}

/// How far a page's scroll bar stands from the window's right edge on iPhone Duo: just outside the
/// page's `right` margin where the rail or the camera strip takes that side, else at the edge.
pub fn page_bar_margin(ctx: &Context, right: f32) -> f32 {
    if safe_area(ctx).right >= duo(ctx).unwrap_or_default().fixed(CAMERA_STRIP) {
        (right - 10.0).max(0.0)
    } else {
        0.0
    }
}

/// iPhone Duo's outer screen: the corner with the camera, at one end of the strip iOS keeps free
/// beside it. Upright and held sideways the camera is at the top; turned around, at the bottom.
pub fn outer_camera(ctx: &Context, screen: Rect) -> Option<Rect> {
    let duo = duo(ctx)?;
    let safe = safe_area(ctx);
    let strip = safe.left.max(safe.right);
    if duo.shares_screen || !duo.has_camera_strip(screen, safe) {
        return None;
    }
    let right = safe.right > safe.left;
    let x = if right {
        screen.right() - strip
    } else {
        screen.left()
    };
    let y = if right && screen.width() > screen.height() {
        screen.bottom() - strip
    } else {
        screen.top()
    };
    Some(Rect::from_min_size(pos2(x, y), Vec2::splat(strip)))
}

impl MobileContext {
    /// The context the launcher lays its pages out in: where iPhone Duo has no camera strip for the rail
    /// (the inner screen, or half of it beside another app) the rail's room counts as the inset of the
    /// side it stands on, so the top bar and every page stand beside it.
    pub fn with_rail_room(mut self, screen: egui::Vec2, right: bool) -> Self {
        if let Some(duo) = &mut self.duo {
            duo.rail_right = right;
            let screen = Rect::from_min_size(egui::Pos2::ZERO, screen);
            if !duo.has_camera_strip(screen, self.safe) {
                duo.shares_screen = duo.on_outer_screen(screen);
                let side = if right {
                    &mut self.safe.right
                } else {
                    &mut self.safe.left
                };
                *side += duo.fixed(RAIL_GAP + RAIL_W + RAIL_CLEAR);
            }
        }
        self
    }
}

fn tv_id() -> Id {
    Id::unique("nightjar-on-a-tv")
}

/// Says that the launcher is on a TV (webOS, Apple TV): its layouts and its focus ring are for a couch.
pub fn set_tv(ctx: &Context, tv: bool) {
    ctx.data_mut(|d| d.insert_temp(tv_id(), tv));
}

/// Whether the launcher is on a TV.
pub fn is_tv(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(tv_id()))
        .unwrap_or(cfg!(target_os = "tvos"))
}

/// iPhone Duo's layout facts; `None` on every other device.
pub fn duo(ctx: &Context) -> Option<Duo> {
    mobile_context(ctx).duo
}

/// Whether a page is iPhone Duo's closed screen held upright, too narrow for words beside a control:
/// there the control goes under its words, as the settings rows do.
pub fn duo_narrow(ctx: &Context) -> bool {
    duo(ctx).is_some() && ctx.content_rect().width() < 520.0
}

/// Whether a control under the pointer shows its hover look. Never on iPhone Duo: a finger has no
/// hover, yet the frame it lifts in still counts as hovered, so every tap flashed that look once.
pub fn shows_hover(ctx: &Context, hovered: bool) -> bool {
    hovered && duo(ctx).is_none()
}

/// Keep pages clear of the iPhone Duo rail, camera cutouts and TV overscan.
pub fn page_sides(ctx: &Context, margin: f32) -> (f32, f32) {
    let safe = safe_area(ctx);
    (
        margin.max(super::frame::side_clear(ctx, safe.left)),
        margin.max(super::frame::side_clear(ctx, safe.right)),
    )
}

/// iPhone Duo's inner screen held sideways: the x range the fold takes, half open or flat, which a
/// page in two columns leaves as the gap between them.
pub fn duo_column_gap(ctx: &Context, screen: Rect) -> Option<egui::Rangef> {
    let duo = duo(ctx)?;
    let half = duo.fixed(20.0);
    (!duo.on_outer_screen(screen) && screen.width() > screen.height())
        .then(|| egui::Rangef::new(screen.center().x - half, screen.center().x + half))
}

/// On iPhone Duo's inner screen held sideways, the two columns of a row from `left` to `right`: one
/// at each side of the fold. Elsewhere `None`, and a row divides its width as it likes.
pub fn duo_columns(ctx: &Context, left: f32, right: f32) -> Option<[egui::Rangef; 2]> {
    let gap = duo_column_gap(ctx, ctx.content_rect())?;
    (left < gap.min && gap.max < right).then(|| {
        [
            egui::Rangef::new(left, gap.min),
            egui::Rangef::new(gap.max, right),
        ]
    })
}

/// The fold across iPhone Duo's inner screen while it stands half open like a laptop. A page with a
/// game's art fills the upper half with it, down to the fold, and starts its lists below.
pub fn duo_fold_across(ctx: &Context) -> Option<Rect> {
    duo(ctx)?.fold.filter(|fold| fold.width() > fold.height())
}

/// Where a mobile dialog of `size` stands: in the middle of what the keyboard leaves free, and
/// while the phone is half open in one pane of it, above the fold or right of it, if it fits there.
pub fn mobile_dialog_room(ctx: &Context, size: Vec2) -> Rect {
    let mobile = mobile_context(ctx);
    let screen = ctx.content_rect();
    // The keyboard covers the home indicator. Count that space only once.
    let room = SafeAreaInsets {
        bottom: mobile.safe.bottom.max(mobile.keyboard_bottom),
        ..mobile.safe
    }
    .inset_rect(screen);
    let Some(fold) = mobile.duo.and_then(|duo| duo.fold) else {
        return room;
    };
    let pane = if fold.width() > fold.height() {
        room.with_max_y(room.bottom().min(fold.top()))
    } else {
        room.with_min_x(room.left().max(fold.right()))
    };
    if size.x <= pane.width() && size.y <= pane.height() {
        pane
    } else {
        room
    }
}

/// Whether what has the focus shows it. Not on iPhone and iPad while a finger works the launcher:
/// each page gives its first control the focus for a controller to start from, and a closed menu
/// gives it back to its button, which drew a ring nobody asked for around it. The first press of a controller or a key brings the ring back.
pub fn shows_focus(ctx: &Context) -> bool {
    !mobile_context(ctx).finger
}

/// Whether the focus has its ring: as [`shows_focus`], and not after a click either, which moves no
/// focus but leaves it on the button of a menu it closed. A text field keeps the ring: a click puts
/// the focus there to type.
pub fn shows_ring(ctx: &Context) -> bool {
    shows_focus(ctx) && (!mobile_context(ctx).clicked || ctx.text_edit_focused())
}

/// Whether a button that says its name only while the player is at it does: not for the focus a finger or a click left there.
pub fn is_at(response: &egui::Response) -> bool {
    let ctx = &response.ctx;
    response.has_focus() && shows_ring(ctx) || response.hovered() && shows_focus(ctx)
}

impl Default for MobileContext {
    fn default() -> Self {
        Self {
            safe: SafeAreaInsets::ZERO,
            keyboard_bottom: 0.0,
            form: FormFactor::Desktop,
            touch_device: false,
            finger: false,
            clicked: false,
            duo: None,
        }
    }
}

fn mobile_context_id() -> Id {
    Id::unique("nightjar-mobile-context")
}

/// How far a finger may move on iPhone Duo and still tap, in points. egui's own 6 is a mouse's: a
/// fingertip that rolled a little further pressed a button and nothing happened. Pages follow the
/// finger from its first move either way.
const DUO_TAP_SLOP: f32 = 10.0;

impl super::Launcher {
    /// A click hides the ring until the next key or controller press. Merely
    /// moving the pointer changes the hints but leaves the ring alone.
    pub fn set_pointer_context(&mut self, ctx: &Context, mut mobile: MobileContext) {
        let pointer = self.input_source == crate::input_source::InputSource::None;
        self.clicked &= pointer;
        mobile.finger = mobile.touch_device && pointer;
        mobile.clicked = self.clicked;
        set_mobile_context(ctx, mobile);
    }
}

/// Stores `ctx_meta` in `ctx`'s temporary per-frame data.
pub fn set_mobile_context(ctx: &Context, meta: MobileContext) {
    if meta.duo.is_some() {
        ctx.options_mut(|options| options.input_options.max_click_dist = DUO_TAP_SLOP);
    }
    ctx.data_mut(|d| d.insert_temp(mobile_context_id(), meta));
}

/// Reads the current [`MobileContext`] from `ctx` (defaults to Desktop with zero insets).
pub fn mobile_context(ctx: &Context) -> MobileContext {
    ctx.data(|d| d.get_temp::<MobileContext>(mobile_context_id()))
        .unwrap_or_default()
}

/// Current safe-area insets in egui logical points.
pub fn safe_area(ctx: &Context) -> SafeAreaInsets {
    mobile_context(ctx).safe
}

/// Current viewport [`FormFactor`] (`Phone`, `Tablet`, or `Desktop`).
pub fn form_factor(ctx: &Context) -> FormFactor {
    mobile_context(ctx).form
}

/// Whether the host device is a touch-first mobile device (iOS/iPadOS).
pub fn is_touch_device(ctx: &Context) -> bool {
    mobile_context(ctx).touch_device
}

/// Current on-screen soft keyboard height in egui logical points (0 when hidden).
pub fn keyboard_inset_bottom(ctx: &Context) -> f32 {
    mobile_context(ctx).keyboard_bottom.max(0.0)
}

/// Classifies a logical viewport size into [`FormFactor`] when running on iOS/iPadOS (`is_ios`).
/// iPhones map to [`FormFactor::Phone`] (portrait bottom-sheet Control Center), while iPads and
/// desktops map to [`FormFactor::Desktop`] (right-edge dock).
pub fn classify_form_factor(
    is_ios: bool,
    is_pad: bool,
    width_pt: f32,
    height_pt: f32,
) -> FormFactor {
    if !is_ios {
        return FormFactor::Desktop;
    }
    if is_pad || !nightjar_policy::viewport_scale::is_phone(width_pt, height_pt) {
        FormFactor::Desktop
    } else {
        FormFactor::Phone
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    #[test]
    fn inset_rect_respects_safe_area_and_never_inverts() {
        let full = Rect::from_min_size(pos2(0.0, 0.0), vec2(393.0, 852.0));
        let safe = SafeAreaInsets {
            top: 59.0,
            bottom: 34.0,
            left: 0.0,
            right: 0.0,
        };
        let usable = safe.inset_rect(full);
        assert_eq!(usable.top(), 59.0);
        assert_eq!(usable.bottom(), 818.0);
        assert_eq!(usable.width(), 393.0);

        let tiny = Rect::from_min_size(pos2(0.0, 0.0), vec2(10.0, 10.0));
        let clamped = safe.inset_rect(tiny);
        assert!(clamped.width() >= 1.0 && clamped.height() >= 1.0);
    }

    const CAMERA: f32 = 84.0;

    fn window(w: f32, h: f32) -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(w, h))
    }

    /// iPhone Duo's windows and insets as its simulator reports them (iOS 27.1).
    #[test]
    fn the_duo_rail_keeps_to_the_camera_strip_and_clear_of_the_camera() {
        let safe = SafeAreaInsets {
            bottom: 34.0,
            ..SafeAreaInsets::ZERO
        };
        let upright = window(466.0, 678.0);
        let rail = nav_rail_rect(
            upright,
            SafeAreaInsets {
                right: CAMERA,
                ..safe
            },
            Duo::default(),
            4,
        );
        assert!(rail.left() >= 382.0 && rail.right() <= 466.0, "{rail:?}");
        assert!(
            rail.top() > 82.0 && rail.bottom() < 678.0 - 34.0,
            "{rail:?}"
        );
        let back = rail_back_rect(rail, Duo::default(), 44.0);
        assert_eq!(
            (back.left(), back.right()),
            (rail.left(), rail.right()),
            "Back lines up with the rail"
        );
        assert!(
            back.top() > rail.bottom() && back.bottom() < 678.0 - 34.0 && back.left() >= 382.0,
            "{back:?}"
        );
        let turned = window(678.0, 466.0);
        for (left, right) in [(CAMERA, 0.0), (0.0, CAMERA)] {
            let rail = nav_rail_rect(
                turned,
                SafeAreaInsets {
                    left,
                    right,
                    ..safe
                },
                Duo::default(),
                4,
            );
            assert!(rail.right() <= 84.0 || rail.left() >= 594.0, "{rail:?}");
            assert!(
                rail.top() > 82.0 && rail.bottom() < 466.0 - 34.0,
                "the camera's corner: {rail:?}"
            );
            // Turned around, the camera's hole starts 400 points down.
            assert!(
                rail_back_rect(rail, Duo::default(), 44.0).bottom() <= 392.0,
                "Back keeps clear of the camera too"
            );
        }
    }

    #[test]
    fn the_duo_rail_stands_by_the_thumb_inside_and_below_the_fold() {
        let safe = SafeAreaInsets {
            bottom: 34.0,
            left: RAIL_GAP + RAIL_W,
            ..SafeAreaInsets::ZERO
        };
        let screen = window(669.0, 951.0);
        let fold = Rect::from_min_size(pos2(0.0, 455.5), vec2(669.0, 40.0));
        let rail = nav_rail_rect(
            screen,
            safe,
            Duo {
                fold: Some(fold),
                ..Duo::default()
            },
            4,
        );
        assert!(rail.left() >= 0.0 && rail.right() <= safe.left, "{rail:?}");
        assert!(
            rail.top() > fold.bottom() && rail.bottom() < 951.0 - 34.0,
            "{rail:?}"
        );
        assert!(
            rail_back_rect(rail, Duo::default(), 44.0).bottom() < 951.0 - 34.0,
            "Back fits under it too"
        );
        // The same at the other edge when the player wants it there.
        let safe = SafeAreaInsets {
            bottom: 34.0,
            right: RAIL_GAP + RAIL_W,
            ..SafeAreaInsets::ZERO
        };
        let right = nav_rail_rect(
            screen,
            safe,
            Duo {
                fold: Some(fold),
                rail_right: true,
                ..Duo::default()
            },
            4,
        );
        assert!(
            right.right() <= screen.right() && right.left() >= screen.right() - safe.right,
            "{right:?}"
        );
        assert_eq!(
            (right.top(), screen.right() - right.right()),
            (rail.top(), rail.left())
        );
    }

    #[test]
    fn the_strip_outside_the_rail_is_the_rails_and_the_scroll_bar_stands_inside_it() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(466.0, 678.0));
        let safe = SafeAreaInsets {
            right: 84.0,
            ..SafeAreaInsets::ZERO
        };
        let rail = nav_rail_rect(screen, safe, Duo::default(), 4);
        let touch = rail_touch_rect(screen, rail, rail.shrink(4.0));
        assert_eq!(touch.right(), screen.right());
        assert_eq!(touch.left(), rail.left() + 4.0);
        let ctx = Context::default();
        set_mobile_context(
            &ctx,
            MobileContext {
                safe,
                duo: Some(Duo::default()),
                ..MobileContext::default()
            },
        );
        let (_, right) = page_sides(&ctx, 24.0);
        assert!(
            screen.right() - page_bar_margin(&ctx, right) <= rail.left(),
            "the bar is clear of the rail"
        );
        // A rail at the left leaves the right edge to the bar.
        set_mobile_context(
            &ctx,
            MobileContext {
                duo: Some(Duo::default()),
                ..MobileContext::default()
            },
        );
        assert_eq!(page_bar_margin(&ctx, 24.0), 0.0);
        let left = Rect::from_min_size(pos2(12.0, 200.0), rail.size());
        assert_eq!(
            rail_touch_rect(screen, left, left.shrink(4.0)).left(),
            screen.left()
        );
    }

    /// Rows stand at the two sides of an open Duo's fold; anywhere else a row divides itself.
    #[test]
    fn only_an_open_duo_held_sideways_puts_a_row_at_both_sides_of_the_fold() {
        let ctx = Context::default();
        let columns = |size: egui::Vec2, duo: Option<Duo>| {
            set_mobile_context(
                &ctx,
                MobileContext {
                    duo,
                    ..MobileContext::default()
                },
            );
            let mut found = None;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                found = duo_columns(ui.ctx(), 94.0, size.x - 36.0)
            });
            out.textures_delta.clear();
            found
        };
        let [left, right] = columns(vec2(951.0, 669.0), Some(Duo::default())).expect("two columns");
        assert_eq!(
            (left.min, left.max, right.min, right.max),
            (94.0, 455.5, 495.5, 915.0)
        );
        assert_eq!(
            columns(vec2(669.0, 951.0), Some(Duo::default())),
            None,
            "held upright"
        );
        assert_eq!(
            columns(vec2(466.0, 678.0), Some(Duo::default())),
            None,
            "closed"
        );
        assert_eq!(columns(vec2(951.0, 669.0), None), None, "another device");
    }

    #[test]
    fn a_duo_dialog_stands_clear_of_the_keyboard_and_of_the_fold_when_it_fits() {
        let ctx = Context::default();
        let room =
            |size: egui::Vec2, keyboard_bottom: f32, fold: Option<Rect>, dialog: egui::Vec2| {
                set_mobile_context(
                    &ctx,
                    MobileContext {
                        keyboard_bottom,
                        duo: Some(Duo {
                            fold,
                            ..Duo::default()
                        }),
                        ..MobileContext::default()
                    },
                );
                let mut found = Rect::NOTHING;
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), size)),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| found = mobile_dialog_room(ui.ctx(), dialog));
                out.textures_delta.clear();
                found
            };
        let (wide, tall) = (vec2(951.0, 669.0), vec2(669.0, 951.0));
        let dialog = vec2(400.0, 200.0);
        assert_eq!(
            room(wide, 264.0, None, dialog).bottom(),
            405.0,
            "above the keyboard"
        );
        let across = Rect::from_min_max(pos2(0.0, 455.0), pos2(669.0, 495.0));
        assert_eq!(
            room(tall, 0.0, Some(across), dialog).bottom(),
            455.0,
            "above the fold"
        );
        assert_eq!(
            room(tall, 0.0, Some(across), vec2(400.0, 600.0)).bottom(),
            951.0,
            "too tall for a pane"
        );
        let upright = Rect::from_min_max(pos2(455.0, 0.0), pos2(495.0, 669.0));
        assert_eq!(
            room(wide, 0.0, Some(upright), dialog).left(),
            495.0,
            "right of the fold"
        );
        assert_eq!(
            room(wide, 0.0, Some(upright), vec2(475.0, 200.0)).left(),
            0.0,
            "too wide for a pane"
        );
    }

    #[test]
    fn a_finger_draws_no_focus_ring_and_a_controller_does() {
        let ctx = Context::default();
        let rings = |finger: bool, duo: Option<Duo>| {
            set_mobile_context(
                &ctx,
                MobileContext {
                    touch_device: true,
                    finger,
                    duo,
                    ..MobileContext::default()
                },
            );
            let mut out = Vec::new();
            super::super::glass::focus(&mut out, &ctx, window(100.0, 40.0), 8.0, false);
            !out.is_empty()
        };
        for duo in [None, Some(Duo::default())] {
            assert!(!rings(true, duo), "{duo:?}");
            assert!(rings(false, duo), "{duo:?}");
        }
    }

    #[test]
    fn only_a_duo_gets_the_rail_and_its_room() {
        let ctx = Context::default();
        let phone = MobileContext {
            touch_device: true,
            form: FormFactor::Phone,
            ..MobileContext::default()
        };
        set_mobile_context(&ctx, phone);
        assert_eq!(page_sides(&ctx, 24.0), (24.0, 24.0));
        for (size, is_pad) in [
            (vec2(393.0, 852.0), false),
            (vec2(469.0, 669.0), true),
            (vec2(744.0, 1133.0), true),
        ] {
            let device = MobileContext {
                form: classify_form_factor(true, is_pad, size.x, size.y),
                ..phone
            };
            for right in [false, true] {
                assert_eq!(device.with_rail_room(size, right), device);
            }
        }
        assert_eq!(duo_column_gap(&ctx, window(1133.0, 744.0)), None);
        set_mobile_context(
            &ctx,
            MobileContext {
                duo: Some(Duo::default()),
                ..phone
            },
        );
    }

    /// The launcher follows the system text size, and Interface scale does the same by hand. Both leave
    /// fewer or more points on the same glass, which may not turn the open screen into the closed one:
    /// 8.1.6 drew the rail over the pages from 112 % on, at the left whatever the player had chosen.
    #[test]
    fn a_duo_keeps_its_screens_rail_and_camera_at_every_text_size() {
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        // The window and the camera's strip at its left and right, in iOS's points.
        for (w, h, left, right) in [
            (669.0_f32, 951.0_f32, 0.0, 0.0),
            (951.0, 669.0, 0.0, 0.0),
            (466.0, 678.0, 0.0, CAMERA),
            (678.0, 466.0, CAMERA, 0.0),
            (678.0, 466.0, 0.0, CAMERA),
        ] {
            let open = w.min(h) > 600.0;
            for zoom in [0.75, 0.85, 1.0, 1.12, 1.18, 1.35, 1.5, 1.8] {
                for rail_right in [false, true] {
                    let at = format!("{w}x{h} at {zoom}, right {rail_right}");
                    let duo = Duo {
                        zoom,
                        ..Duo::default()
                    };
                    let screen = window(w / zoom, h / zoom);
                    assert_eq!(duo.on_outer_screen(screen), !open, "{at}");
                    let context = MobileContext {
                        safe: SafeAreaInsets {
                            bottom: 34.0 / zoom,
                            left: left / zoom,
                            right: right / zoom,
                            ..SafeAreaInsets::ZERO
                        },
                        duo: Some(duo),
                        ..MobileContext::default()
                    }
                    .with_rail_room(screen.size(), rail_right);
                    let duo = context.duo.expect("still a Duo");
                    let ctx = Context::default();
                    set_mobile_context(&ctx, context);
                    let rail = nav_rail_rect(screen, context.safe, duo, 3);
                    let back = rail_back_rect(rail, duo, 48.0);
                    // The same place and size on the glass as with the usual text.
                    assert!(near(rail.width() * zoom, RAIL_W), "{at}: {rail:?}");
                    assert!(near(back.height() * zoom, 48.0), "{at}: {back:?}");
                    let on_the_right = if open { rail_right } else { right > 0.0 };
                    assert_eq!(rail.center().x > screen.center().x, on_the_right, "{at}");
                    assert!(
                        rail.left() >= 0.0
                            && rail.right() <= screen.right()
                            && rail.top() > 0.0
                            && back.bottom() < screen.bottom() - context.safe.bottom,
                        "{at}: {rail:?} {back:?}"
                    );
                    // A page ends before the rail starts, and its scroll bar does too.
                    let (page_left, page_right) = page_sides(&ctx, 0.0);
                    if on_the_right {
                        assert!(screen.right() - page_right <= rail.left(), "{at}");
                        let bar = screen.right() - page_bar_margin(&ctx, page_right);
                        assert!(bar <= rail.left(), "{at}: {bar}");
                    } else {
                        assert!(page_left >= rail.right(), "{at}");
                    }
                    let camera = outer_camera(&ctx, screen);
                    assert_eq!(camera.is_some(), !open, "{at}");
                    if let Some(camera) = camera {
                        assert!(!camera.intersects(rail), "{at}: {camera:?} {rail:?}");
                        assert!(!camera.intersects(back), "{at}: {camera:?} {back:?}");
                    }
                    let gap = duo_column_gap(&ctx, screen);
                    assert_eq!(gap.is_some(), open && w > h, "{at}");
                    if let Some(gap) = gap {
                        assert!(near(gap.span() * zoom, 40.0), "{at}: the fold's width");
                    }
                }
            }
        }
    }

    /// Beside another app the window is about as narrow as the outer screen, without its camera strip:
    /// 8.1.7 drew the rail over the pages there, at the left whatever the player had chosen.
    #[test]
    fn a_duo_beside_another_app_keeps_its_pages_clear_of_the_rail() {
        for (w, h) in [(469.0_f32, 669.0_f32), (669.0, 469.0)] {
            for zoom in [0.85, 1.0, 1.35] {
                for rail_right in [false, true] {
                    let at = format!("{w}x{h} at {zoom}, right {rail_right}");
                    let screen = window(w / zoom, h / zoom);
                    let context = MobileContext {
                        safe: SafeAreaInsets {
                            bottom: 21.0 / zoom,
                            ..SafeAreaInsets::ZERO
                        },
                        duo: Some(Duo {
                            zoom,
                            ..Duo::default()
                        }),
                        ..MobileContext::default()
                    }
                    .with_rail_room(screen.size(), rail_right);
                    let duo = context.duo.expect("still a Duo");
                    let ctx = Context::default();
                    set_mobile_context(&ctx, context);
                    let rail = nav_rail_rect(screen, context.safe, duo, 4);
                    let back = rail_back_rect(rail, duo, 48.0);
                    let edge = if rail_right {
                        screen.right() - rail.right()
                    } else {
                        rail.left()
                    };
                    assert!((edge * zoom - RAIL_GAP).abs() < 0.01, "{at}: {rail:?}");
                    assert!(
                        rail.top() > 0.0 && back.bottom() < screen.bottom() - context.safe.bottom,
                        "{at}: {rail:?} {back:?}"
                    );
                    let (left, right) = page_sides(&ctx, 0.0);
                    if rail_right {
                        assert!(screen.right() - right <= rail.left(), "{at}");
                        assert_eq!(left, 0.0, "{at}");
                    } else {
                        assert!(left >= rail.right(), "{at}");
                        assert_eq!(right, 0.0, "{at}");
                    }
                    assert_eq!(outer_camera(&ctx, screen), None, "{at}: no camera there");
                }
            }
        }
    }

    #[test]
    fn a_tap_on_a_duo_never_shows_the_hover_look() {
        let hovered_with = |duo: Option<Duo>| {
            let ctx = Context::default();
            set_mobile_context(
                &ctx,
                MobileContext {
                    touch_device: true,
                    form: FormFactor::Phone,
                    duo,
                    ..MobileContext::default()
                },
            );
            let mut seen = false;
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 400.0))),
                    events: vec![egui::Event::PointerMoved(egui::pos2(50.0, 50.0))],
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    let response = ui.interact(
                        Rect::from_min_size(egui::Pos2::ZERO, vec2(100.0, 100.0)),
                        egui::Id::unique("cover"),
                        egui::Sense::CLICK,
                    );
                    assert_eq!(
                        super::super::glass::feel(&ctx, &response, 1.06, 1.03).hovered,
                        shows_hover(&ctx, response.hovered())
                    );
                    seen = super::super::glass::feel(&ctx, &response, 1.06, 1.03).hovered;
                });
                output.textures_delta.clear();
            }
            seen
        };
        assert!(hovered_with(None), "a pointer still hovers elsewhere");
        assert!(!hovered_with(Some(Duo::default())));
    }

    #[test]
    fn classify_form_factor_separates_desktop_iphone_and_ipad() {
        assert_eq!(
            classify_form_factor(false, false, 390.0, 844.0),
            FormFactor::Desktop
        );
        assert_eq!(
            classify_form_factor(true, false, 393.0, 852.0),
            FormFactor::Phone
        );
        assert_eq!(
            classify_form_factor(true, false, 852.0, 393.0),
            FormFactor::Phone
        );
        assert_eq!(
            classify_form_factor(true, true, 1024.0, 768.0),
            FormFactor::Desktop
        );
        assert_eq!(
            classify_form_factor(true, false, 744.0, 1133.0),
            FormFactor::Desktop
        );
    }
}
