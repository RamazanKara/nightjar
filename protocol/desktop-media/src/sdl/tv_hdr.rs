//! Apple TV's display mode (`AVDisplayCriteria`) for HDR and frame-rate matching.
//!
//! tvOS has no extended-range layer: an HDR renderer presents HDR10 (PQ)
//! (`vendor/sdl3-src/patches/tvos-pq-present.patch`) and asks the TV for that mode
//! (`AVDisplayManager`). Stream playback passes the actual negotiated dimensions, fractional
//! refresh rate (`fps_millihz`), and SDR (Rec.709) vs HDR10 (BT.2020/PQ) dynamic range
//! independently, deduplicating identical requests so no redundant HDMI blackout occurs and
//! restoring cleanly on stream exit.
//!
//! A stream at 120 fps asks [`super::tv_mode`] first, which has modes tvOS doesn't match itself.

#[cfg(target_os = "tvos")]
use sdl3_sys::everything::*;

/// The patched SDL's window property: the next Metal renderer presents linear output as PQ.
const PQ_PRESENT: &std::ffi::CStr = c"SDL.window.metal.pq_present";

/// The renderer's headroom: PQ's whole range over its 203-nit white, so SDL passes HDR through
/// and the TV tone maps.
#[cfg(target_os = "tvos")]
const HEADROOM: f32 = 10_000.0 / 203.0;

/// Default dimensions used when preparing HDR before a stream's negotiated size is known (or for
/// HDR calibration).
const DEFAULT_WIDTH: i32 = 3840;
const DEFAULT_HEIGHT: i32 = 2160;

/// Tolerance in Hz when comparing two `AVDisplayCriteria` refresh rates so minor float rounding
/// (e.g. `59.94` vs `59.940002`) never triggers a redundant HDMI mode switch.
const REFRESH_EPSILON_HZ: f32 = 0.005;

/// What tvOS says of the TV.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Tv {
    /// The TV and its connection take HDR.
    eligible: bool,
    /// Match Content is on. tvOS reports the same flag for frame rate matching alone.
    matching: bool,
    /// Above 1 with the output already in HDR; 1 proves nothing.
    headroom: f32,
    /// The screen's current maximum refresh rate in Hz (used to normalize `0.0` fallback rates).
    max_fps: f32,
}

/// A resolved `AVDisplayCriteria` request applied to `UIWindow.avDisplayManager`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayCriteria {
    pub width: i32,
    pub height: i32,
    /// Exact refresh rate in Hz (supporting fractional rates such as 23.976, 29.97, 59.94).
    pub refresh_hz: f32,
    pub hdr: bool,
}

impl DisplayCriteria {
    /// Builds a normalized criteria entry from negotiated stream parameters (`fps_millihz` in
    /// millihertz, falling back to `screen_max_fps` when zero/invalid).
    pub fn for_stream(
        width: i32,
        height: i32,
        fps_millihz: u32,
        hdr: bool,
        screen_max_fps: f32,
    ) -> Self {
        let fallback = if screen_max_fps.is_finite() && screen_max_fps >= 1.0 {
            screen_max_fps
        } else {
            60.0
        };
        let refresh_hz = if fps_millihz >= 1000 {
            fps_millihz as f32 / 1000.0
        } else {
            fallback
        };
        Self {
            width: if width > 0 { width } else { DEFAULT_WIDTH },
            height: if height > 0 { height } else { DEFAULT_HEIGHT },
            refresh_hz,
            hdr,
        }
    }

    /// Criteria used for renderer-level HDR preparation (before a stream negotiates, or during
    /// HDR calibration).
    pub fn default_hdr(screen_max_fps: f32) -> Self {
        Self::for_stream(DEFAULT_WIDTH, DEFAULT_HEIGHT, 0, true, screen_max_fps)
    }

    /// True when both requests produce the same TV mode (avoiding redundant HDMI blackouts).
    pub fn matches(self, other: Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.hdr == other.hdr
            && (self.refresh_hz - other.refresh_hz).abs() < REFRESH_EPSILON_HZ
    }
}

/// Decides what `AVDisplayCriteria` (if any) a stream should request on `tv`.
///
/// - HDR streams request HDR10 (`BT.2020` / `PQ`) at the negotiated dimensions and fractional
///   refresh rate whenever the TV can reach HDR (`reachable`).
/// - SDR streams request SDR (`Rec.709`) at the negotiated dimensions and fractional refresh rate
///   whenever Match Content is enabled (`tv.matching`) and the stream has a valid frame rate, so
///   Apple TV's **Match Frame Rate** works independently of HDR without forcing HDR output.
/// - Without Match Content on an SDR stream, `None` leaves the TV's mode untouched.
fn criteria_for_stream(
    tv: Tv,
    fixed_hdr_mode: bool,
    width: i32,
    height: i32,
    fps_millihz: u32,
    hdr: bool,
) -> Option<DisplayCriteria> {
    if hdr {
        reachable(tv, fixed_hdr_mode)
            .then(|| DisplayCriteria::for_stream(width, height, fps_millihz, true, tv.max_fps))
    } else if tv.matching && fps_millihz >= 1000 {
        Some(DisplayCriteria::for_stream(
            width,
            height,
            fps_millihz,
            false,
            tv.max_fps,
        ))
    } else {
        None
    }
}

/// Action to take on `UIWindow.avDisplayManager.preferredDisplayCriteria`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum CriteriaAction {
    /// No change needed — avoids redundant HDMI mode switches / blackouts.
    Keep,
    /// Set `preferredDisplayCriteria` to this exact mode.
    Set(DisplayCriteria),
    /// Clear `preferredDisplayCriteria = nil` to return to Apple TV's default mode.
    Clear,
}

/// Tracks the last `AVDisplayCriteria` applied to the window so identical requests never cause a
/// redundant HDMI blackout and exit/background transitions restore cleanly once.
#[derive(Default)]
struct CriteriaTracker {
    active: Option<DisplayCriteria>,
    /// The app was in the background since: the window still has `active`, the TV may not.
    unsure: bool,
}

impl CriteriaTracker {
    const fn new() -> Self {
        Self {
            active: None,
            unsure: false,
        }
    }

    fn plan(&self, wanted: Option<DisplayCriteria>) -> CriteriaAction {
        match (self.active, wanted) {
            (None, None) => CriteriaAction::Keep,
            (Some(cur), Some(next)) if !self.unsure && cur.matches(next) => CriteriaAction::Keep,
            (_, Some(next)) => CriteriaAction::Set(next),
            (Some(_), None) => CriteriaAction::Clear,
        }
    }

    fn note_applied(&mut self, applied: Option<DisplayCriteria>) {
        self.active = applied;
        self.unsure = false;
    }

    /// The next request is applied even if it is the same one, and leaving still clears it.
    fn forget(&mut self) {
        self.unsure = true;
    }
}

/// Whether the output is fixed to HDR, as far as is known. The headroom can stop saying so while
/// HDR shows, so it is remembered until [`forget`]; with Match Content on it may be only a mode
/// an app asked for, so nothing is.
const fn fixed_hdr(tv: Tv, was: bool) -> bool {
    tv.eligible && !tv.matching && (was || tv.headroom > 1.0)
}

/// Whether to request HDR. Match Content permits a request but does not confirm a mode switch.
const fn reachable(tv: Tv, fixed: bool) -> bool {
    tv.eligible && (tv.matching || fixed)
}

#[cfg(target_os = "tvos")]
static FIXED_HDR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "tvos")]
static CRITERIA: std::sync::Mutex<CriteriaTracker> = std::sync::Mutex::new(CriteriaTracker::new());

/// The app left the foreground, where the TV's video settings can be changed.
#[cfg(target_os = "tvos")]
pub(super) fn forget() {
    FIXED_HDR.store(false, std::sync::atomic::Ordering::Relaxed);
    CRITERIA
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .forget();
}

#[cfg(target_os = "tvos")]
unsafe extern "C" {
    fn nj_tv_display(
        ui_window: *mut std::ffi::c_void,
        eligible: *mut bool,
        matching: *mut bool,
        headroom: *mut f32,
        max_fps: *mut f32,
    );
    fn nj_tv_set_display_criteria(
        ui_window: *mut std::ffi::c_void,
        active: bool,
        width: i32,
        height: i32,
        refresh_hz: f32,
        hdr: bool,
    ) -> bool;
}

#[cfg(target_os = "tvos")]
fn read(window: *mut SDL_Window) -> Tv {
    let ui_window = crate::ios_bridge::uikit_window(window);
    let mut tv = Tv::default();
    if !ui_window.is_null() {
        // SAFETY: the app's live UIWindow, on the main thread; the four places are written.
        unsafe {
            nj_tv_display(
                ui_window,
                &mut tv.eligible,
                &mut tv.matching,
                &mut tv.headroom,
                &mut tv.max_fps,
            )
        };
    }
    tv
}

#[cfg(target_os = "tvos")]
fn update_fixed_hdr(tv: Tv) -> bool {
    let fixed = fixed_hdr(tv, FIXED_HDR.load(std::sync::atomic::Ordering::Relaxed));
    FIXED_HDR.store(fixed, std::sync::atomic::Ordering::Relaxed);
    fixed
}

#[cfg(target_os = "tvos")]
fn criteria_ask() -> bool {
    CRITERIA
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .active
        .is_some()
}

/// Applies `wanted` to `ui_window`'s `AVDisplayManager` only when it differs from the currently
/// active criteria, returning `true` when the requested mode is now active (or kept).
#[cfg(target_os = "tvos")]
fn apply_criteria(ui_window: *mut std::ffi::c_void, wanted: Option<DisplayCriteria>) -> bool {
    let mut tracker = CRITERIA.lock().unwrap_or_else(|p| p.into_inner());
    match tracker.plan(wanted) {
        CriteriaAction::Keep => true,
        CriteriaAction::Set(c) => {
            if tracker.active.is_none() {
                super::tv_mode::before_criteria();
            }
            // SAFETY: live UIWindow on the main thread.
            let ok = unsafe {
                nj_tv_set_display_criteria(ui_window, true, c.width, c.height, c.refresh_hz, c.hdr)
            };
            if ok {
                tracker.note_applied(Some(c));
                super::tv_mode::criteria(true);
            }
            ok
        }
        CriteriaAction::Clear => {
            // SAFETY: live UIWindow on the main thread.
            let ok = unsafe { nj_tv_set_display_criteria(ui_window, false, 0, 0, 0.0, false) };
            if ok {
                tracker.note_applied(None);
                super::tv_mode::criteria(false);
            }
            ok
        }
    }
}

/// [`reachable`] for the TV `window` is on. Main thread only.
#[cfg(target_os = "tvos")]
pub(super) fn can_show_hdr(window: *mut SDL_Window) -> bool {
    let tv = read(window);
    let fixed = update_fixed_hdr(tv);
    reachable(tv, fixed)
}

/// Sets the window and the TV's mode up for the renderer about to be made: HDR when `hdr` and the
/// TV can show it, else SDR. Returns whether it is HDR. Main thread only.
#[cfg(target_os = "tvos")]
pub(super) fn prepare(window: *mut SDL_Window, hdr: bool) -> bool {
    let tv = read(window);
    let fixed = update_fixed_hdr(tv);
    let request = hdr && reachable(tv, fixed);
    // SAFETY: a live window on the main thread; SDL's property names are constants.
    unsafe {
        let props = SDL_GetWindowProperties(window);
        // Leave an ordinary SDR launch alone. Only undo a request this window made.
        if !request && !SDL_GetBooleanProperty(props, PQ_PRESENT.as_ptr(), false) {
            return false;
        }
        let ui_window = crate::ios_bridge::uikit_window(window);
        // SDL reads the headroom for its linear renderer. Don't advertise the request as a
        // compositor report (SDL_PROP_WINDOW_HDR_ENABLED_BOOLEAN) to the next Auto decision.
        if request
            && SDL_SetBooleanProperty(props, PQ_PRESENT.as_ptr(), true)
            && SDL_SetFloatProperty(props, SDL_PROP_WINDOW_HDR_HEADROOM_FLOAT, HEADROOM)
            // A second HDR stream right after one at 120 Hz finds the TV in HDR10 already.
            && (super::tv_mode::holds_hdr()
                || apply_criteria(ui_window, Some(DisplayCriteria::default_hdr(tv.max_fps))))
        {
            return true;
        }
        apply_criteria(ui_window, None);
        super::tv_mode::follow(None, || {});
        SDL_ClearProperty(props, PQ_PRESENT.as_ptr());
        SDL_ClearProperty(props, SDL_PROP_WINDOW_HDR_HEADROOM_FLOAT);
    }
    false
}

/// Applies stream-aware `AVDisplayCriteria` (exact negotiated dimensions, fractional refresh rate,
/// and SDR Rec.709 vs HDR10 BT.2020/PQ dynamic range independently). Deduplicated so repeated
/// calls with the same stream mode are zero-cost no-ops with no HDMI blackout. Main thread only.
///
/// `chosen` is the size and rate (millihertz) the stream was set to. At 120 fps it may get a mode
/// `AVDisplayCriteria` can't ask for ([`super::tv_mode`]), and keeps it while automatic quality
/// lowers the size or the rate: a TV goes dark at each change of its mode.
#[cfg(target_os = "tvos")]
pub(super) fn sync_stream(
    window: *mut SDL_Window,
    width: i32,
    height: i32,
    fps_millihz: u32,
    hdr: bool,
    chosen: (i32, i32, u32),
) {
    let ui_window = crate::ios_bridge::uikit_window(window);
    if ui_window.is_null() {
        return;
    }
    // SAFETY: live window on the main thread.
    let pq = unsafe {
        SDL_GetBooleanProperty(SDL_GetWindowProperties(window), PQ_PRESENT.as_ptr(), false)
    };
    // The renderer and the mode have to agree on HDR.
    let fast = super::tv_mode::target(chosen.0, chosen.1, chosen.2, hdr).filter(|_| pq == hdr);
    let release = || {
        let _ = apply_criteria(ui_window, None);
    };
    if super::tv_mode::follow(fast, release) != super::tv_mode::Turn::Criteria {
        return;
    }
    let tv = read(window);
    let fixed = update_fixed_hdr(tv);
    let wanted = criteria_for_stream(tv, fixed, width, height, fps_millihz, hdr);
    // Keep the PQ renderer's HDR mode if an HDR renderer is active on this window.
    if wanted.is_none() && pq {
        return;
    }
    let _ = apply_criteria(ui_window, wanted);
}

/// Releases any stream-level SDR display criteria on stream exit so Apple TV restores its menu
/// refresh rate. When the PQ HDR renderer is still active, `leave_hdr_after_stream` -> [`prepare`]
/// releases both `PQ_PRESENT` and `preferredDisplayCriteria` together without a premature PQ/SDR
/// mismatch frame or double HDMI switch. Between streams this is called at every turn of the loop, so
/// a start that failed leaves nothing behind. A 120 Hz mode is taken back in any case. A page that
/// stays in HDR (`keeps_hdr`) gets the mode an HDR renderer asks for instead. Main thread only.
#[cfg(target_os = "tvos")]
pub(super) fn clear_stream(window: *mut SDL_Window, keeps_hdr: bool) {
    let ui_window = crate::ios_bridge::uikit_window(window);
    if ui_window.is_null() {
        return;
    }
    // SAFETY: live window on the main thread.
    let pq = unsafe {
        SDL_GetBooleanProperty(SDL_GetWindowProperties(window), PQ_PRESENT.as_ptr(), false)
    };
    if !pq {
        let _ = apply_criteria(ui_window, None);
    }
    let turn = super::tv_mode::follow(None, || {});
    if pq && keeps_hdr && turn == super::tv_mode::Turn::Criteria && !criteria_ask() {
        let hdr = DisplayCriteria::default_hdr(read(window).max_fps);
        let _ = apply_criteria(ui_window, Some(hdr));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tv(eligible: bool, matching: bool, headroom: f32, max_fps: f32) -> Tv {
        Tv {
            eligible,
            matching,
            headroom,
            max_fps,
        }
    }

    #[test]
    fn hdr_needs_a_tv_that_takes_it_and_a_way_into_the_mode() {
        let shows = |t, was| reachable(t, fixed_hdr(t, was));
        assert!(shows(tv(true, true, 1.0, 60.0), false), "a mode switch");
        assert!(
            shows(tv(true, false, 1.2, 60.0), false),
            "the output is HDR already"
        );
        assert!(shows(tv(true, false, 1.0, 60.0), true), "it was HDR before");
        assert!(!shows(tv(true, false, 1.0, 60.0), false));
        assert!(!shows(tv(false, true, 1.2, 60.0), true));
        assert!(!fixed_hdr(tv(false, false, 1.0, 60.0), true), "the TV changed");
        assert!(!shows(tv(false, true, 1.0, 60.0), false), "SDR TV with matching on");
        assert!(
            !fixed_hdr(tv(true, true, 1.2, 60.0), true),
            "a mode asked for is not the output's own"
        );
    }

    #[test]
    fn sdr_and_hdr_streams_match_negotiated_dimensions_and_fractional_rates_independently() {
        let matching_sdr_tv = tv(false, true, 1.0, 60.0);
        let matching_hdr_tv = tv(true, true, 1.0, 60.0);
        let static_sdr_tv = tv(false, false, 1.0, 60.0);

        // SDR with Match Frame Rate enabled gets exact fractional Rec.709 criteria (never HDR).
        let sdr_23976 = criteria_for_stream(matching_sdr_tv, false, 1920, 1080, 23_976, false)
            .expect("SDR refresh matching active");
        assert_eq!(sdr_23976.width, 1920);
        assert_eq!(sdr_23976.height, 1080);
        assert!((sdr_23976.refresh_hz - 23.976).abs() < 0.0005);
        assert!(!sdr_23976.hdr);

        let sdr_50 = criteria_for_stream(matching_hdr_tv, false, 3840, 2160, 50_000, false)
            .expect("SDR stream on HDR TV stays SDR while matching 50 Hz");
        assert_eq!(sdr_50.width, 3840);
        assert_eq!(sdr_50.height, 2160);
        assert!((sdr_50.refresh_hz - 50.0).abs() < 0.0005);
        assert!(!sdr_50.hdr);

        // SDR without Match Content leaves the TV untouched.
        assert_eq!(
            criteria_for_stream(static_sdr_tv, false, 1920, 1080, 59_940, false),
            None
        );

        // HDR requests HDR10 at exact negotiated dimensions and fractional refresh rate.
        let hdr_5994 = criteria_for_stream(matching_hdr_tv, false, 2560, 1440, 59_940, true)
            .expect("HDR stream requests HDR10 at 59.94 Hz");
        assert_eq!(hdr_5994.width, 2560);
        assert_eq!(hdr_5994.height, 1440);
        assert!((hdr_5994.refresh_hz - 59.94).abs() < 0.0005);
        assert!(hdr_5994.hdr);
    }

    #[test]
    fn criteria_tracker_deduplicates_identical_modes_and_clears_once() {
        let mut tracker = CriteriaTracker::new();
        assert_eq!(tracker.plan(None), CriteriaAction::Keep);

        // Renderer prepare sets default 4K60 HDR.
        let initial = DisplayCriteria::default_hdr(60.0);
        assert_eq!(tracker.plan(Some(initial)), CriteriaAction::Set(initial));
        tracker.note_applied(Some(initial));

        // Negotiated 4K 60.000 Hz HDR matches default_hdr -> zero redundant HDMI switch.
        let stream_4k60 = DisplayCriteria::for_stream(3840, 2160, 60_000, true, 60.0);
        assert_eq!(tracker.plan(Some(stream_4k60)), CriteriaAction::Keep);

        // Live switch to 59.94 Hz triggers exactly one update.
        let stream_5994 = DisplayCriteria::for_stream(3840, 2160, 59_940, true, 60.0);
        assert_eq!(tracker.plan(Some(stream_5994)), CriteriaAction::Set(stream_5994));
        tracker.note_applied(Some(stream_5994));
        assert_eq!(tracker.plan(Some(stream_5994)), CriteriaAction::Keep);

        // Exit clears once; a second clear is a no-op.
        assert_eq!(tracker.plan(None), CriteriaAction::Clear);
        tracker.note_applied(None);
        assert_eq!(tracker.plan(None), CriteriaAction::Keep);

        // Foreground resume after background `forget()` re-applies cleanly.
        tracker.note_applied(Some(stream_5994));
        tracker.forget();
        assert_eq!(tracker.plan(Some(stream_5994)), CriteriaAction::Set(stream_5994));

        // What ended while the app was in the background still gives the TV its own mode back.
        assert_eq!(tracker.plan(None), CriteriaAction::Clear);
        tracker.note_applied(None);
        tracker.forget();
        assert_eq!(tracker.plan(None), CriteriaAction::Keep, "nothing was asked for");
    }

    #[test]
    fn the_patch_has_the_property_asked_for_and_is_built_for_apple_tv() {
        let patch = include_str!("../../../vendor/sdl3-src/patches/tvos-pq-present.patch");
        assert!(patch.contains(&format!("\"{}\"", PQ_PRESENT.to_str().unwrap())));
        assert!(include_str!("../../ios-deps.sh").contains("tvos-pq-present.patch"));
        assert!(!include_str!("../../macos-deps.sh").contains("tvos-pq-present.patch"));
    }

    #[test]
    fn ios_bridge_defines_stream_aware_tv_display_criteria_for_sdr_and_hdr() {
        let bridge = include_str!("../ios_bridge.m").replace("\r\n", "\n");
        assert!(bridge.contains("nj_tv_set_display_criteria("));
        assert!(bridge.contains("kCMFormatDescriptionColorPrimaries_ITU_R_709_2"));
        assert!(bridge.contains("kCMFormatDescriptionTransferFunction_ITU_R_709_2"));
        assert!(bridge.contains("kCMFormatDescriptionColorPrimaries_ITU_R_2020"));
        assert!(bridge.contains("kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ"));
    }
}
